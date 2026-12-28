//! A connection that stays open, so that Bolo hears at once when the user writes to
//! it from the phone. Like every other one it only goes to where [`Reach`] allows.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

use native_tls::{HandshakeError as TlsHandshake, TlsConnector, TlsStream};
use tungstenite::client::{client_with_config, IntoClientRequest};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Error, HandshakeError, Message, WebSocket};
use ureq::http::{HeaderName, HeaderValue, Uri};

use crate::net::{Blocked, Reach};

/// Connecting takes no longer than this.
const PATIENCE: Duration = Duration::from_secs(15);
/// How long [`Socket::read`] waits before it says that nothing came.
const LOOK: Duration = Duration::from_millis(250);
/// Messages are a few sentences.
const LARGEST: usize = 4 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum SocketError {
    #[error("{0}")]
    Blocked(#[from] Blocked),
    #[error("\"{0}\" is not a valid address")]
    BadAddress(String),
    #[error("{0} cannot be reached")]
    Unreachable(String),
    /// With the status of the answer, such as 401.
    #[error("the server refused the connection ({0})")]
    Refused(u16),
    /// With the number and the reason that the server gave.
    #[error("the server closed the connection ({0} {1})")]
    Closed(u16, String),
    #[error("the connection was lost")]
    Lost,
}

enum Stream {
    Plain(TcpStream),
    Secure(Box<TlsStream<TcpStream>>),
}

impl Stream {
    fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(stream) => stream,
            Self::Secure(stream) => stream.get_ref(),
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.read(buffer),
            Self::Secure(stream) => stream.read(buffer),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.write(buffer),
            Self::Secure(stream) => stream.write(buffer),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(stream) => stream.flush(),
            Self::Secure(stream) => stream.flush(),
        }
    }
}

/// What came in.
#[derive(Debug, PartialEq, Eq)]
pub enum Heard {
    Text(String),
    /// Only a sign that the other side is still there.
    Sign,
    /// Nothing within a moment.
    Nothing,
}

pub struct Socket {
    inner: WebSocket<Stream>,
}

impl Socket {
    /// `url` begins with `wss://`, or with `ws://` where nobody could listen in.
    pub fn open(reach: Reach, url: &str, headers: &[(&'static str, String)]) -> Result<Self, SocketError> {
        let bad = || SocketError::BadAddress(url.to_owned());
        let address: Uri = url.parse().map_err(|_| bad())?;
        let host = address.host().ok_or_else(bad)?.to_owned();
        let is_secure = match address.scheme_str() {
            Some("wss") => true,
            Some("ws") => false,
            _ => return Err(bad()),
        };
        let port = address.port_u16().unwrap_or(if is_secure { 443 } else { 80 });
        let tcp = connect(reach, &host, port)?;
        let stream = if is_secure {
            Stream::Secure(Box::new(secure(&host, tcp)?))
        } else {
            Stream::Plain(tcp)
        };
        let mut request = url.into_client_request().map_err(|_| bad())?;
        for (name, value) in headers {
            let value = HeaderValue::from_str(value).map_err(|_| bad())?;
            request.headers_mut().insert(HeaderName::from_static(name), value);
        }
        let config = WebSocketConfig::default()
            .read_buffer_size(16 * 1024)
            .max_message_size(Some(LARGEST))
            .max_frame_size(Some(LARGEST));
        let (inner, _) = client_with_config(request, stream, Some(config)).map_err(|error| match error {
            HandshakeError::Failure(error) => explain(error, &host),
            HandshakeError::Interrupted(_) => SocketError::Unreachable(host.clone()),
        })?;
        let lost = |_| SocketError::Lost;
        inner.get_ref().tcp().set_read_timeout(Some(LOOK)).map_err(lost)?;
        Ok(Self { inner })
    }

    pub fn read(&mut self) -> Result<Heard, SocketError> {
        match self.inner.read() {
            Ok(Message::Text(text)) => Ok(Heard::Text(text.as_str().to_owned())),
            Ok(Message::Close(frame)) => {
                // Answering it is all that is left to do.
                let _ = self.inner.flush();
                let (code, reason) = frame.map_or((1000, String::new()), |frame| {
                    (u16::from(frame.code), frame.reason.as_str().to_owned())
                });
                Err(SocketError::Closed(code, reason))
            }
            Ok(_) => {
                // The answer to a ping waits until something is sent.
                let _ = self.inner.flush();
                Ok(Heard::Sign)
            }
            Err(Error::Io(error)) if is_only_late(&error) => Ok(Heard::Nothing),
            Err(error) => Err(explain(error, "")),
        }
    }

    pub fn send(&mut self, text: String) -> Result<(), SocketError> {
        self.inner
            .send(Message::text(text))
            .map_err(|error| explain(error, ""))
    }

    /// Say goodbye.
    pub fn close(mut self) {
        let _ = self.inner.close(None);
        let _ = self.inner.flush();
    }
}

/// For the user.
pub fn sentence(error: &SocketError) -> String {
    let text = error.to_string();
    let mut letters = text.chars();
    let start = letters
        .next()
        .map(|first| first.to_uppercase().collect::<String>());
    format!(
        "{}{}.",
        start.unwrap_or_default(),
        letters.as_str().trim_end_matches('.')
    )
}

fn is_only_late(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
}

fn explain(error: Error, host: &str) -> SocketError {
    match error {
        Error::Http(response) => SocketError::Refused(response.status().as_u16()),
        Error::Io(_) if !host.is_empty() => SocketError::Unreachable(host.to_owned()),
        _ => SocketError::Lost,
    }
}

/// The name is looked up here, and every address that it stands for has to be allowed.
fn connect(reach: Reach, host: &str, port: u16) -> Result<TcpStream, SocketError> {
    reach.check_host(host)?;
    let unreachable = || SocketError::Unreachable(host.to_owned());
    let bare = host.trim_matches(['[', ']']);
    let addresses: Vec<SocketAddr> = (bare, port)
        .to_socket_addrs()
        .map_err(|_| unreachable())?
        .collect();
    if addresses.iter().any(|address| !reach.allows(address.ip())) {
        return Err(Blocked {
            host: host.to_owned(),
            reach,
        }
        .into());
    }
    let stream = addresses
        .iter()
        .find_map(|address| TcpStream::connect_timeout(address, PATIENCE / 2).ok())
        .ok_or_else(unreachable)?;
    let ready = stream
        .set_read_timeout(Some(PATIENCE))
        .and_then(|()| stream.set_write_timeout(Some(PATIENCE)))
        .and_then(|()| stream.set_nodelay(true));
    ready.map_err(|_| unreachable())?;
    Ok(stream)
}

fn secure(host: &str, stream: TcpStream) -> Result<TlsStream<TcpStream>, SocketError> {
    let unreachable = || SocketError::Unreachable(host.to_owned());
    let connector = TlsConnector::new().map_err(|_| unreachable())?;
    connector.connect(host, stream).map_err(|error| match error {
        TlsHandshake::Failure(_) | TlsHandshake::WouldBlock(_) => unreachable(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::Instant;

    /// Accepts one connection and lets `talk` have it.
    fn serve(talk: impl FnOnce(WebSocket<TcpStream>) + Send + 'static) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            talk(tungstenite::accept(stream).unwrap());
        });
        format!("ws://{address}/")
    }

    fn until_something(socket: &mut Socket) -> Result<Heard, SocketError> {
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_secs(5) {
            match socket.read() {
                Ok(Heard::Nothing | Heard::Sign) => {}
                other => return other,
            }
        }
        panic!("nothing came");
    }

    #[test]
    fn both_sides_can_speak_at_any_time() {
        let url = serve(|mut other| {
            std::thread::sleep(Duration::from_millis(400));
            other.send(Message::text("first")).unwrap();
            let answer = other.read().unwrap();
            other.send(Message::text(format!("heard {answer}"))).unwrap();
            other.close(None).unwrap();
            while other.read().is_ok() {}
        });
        let mut socket = Socket::open(Reach::Loopback, &url, &[]).unwrap();
        assert_eq!(
            socket.read().unwrap(),
            Heard::Nothing,
            "it does not wait for long"
        );
        assert_eq!(until_something(&mut socket).unwrap(), Heard::Text("first".into()));
        socket.send("second".into()).unwrap();
        assert_eq!(
            until_something(&mut socket).unwrap(),
            Heard::Text("heard second".into())
        );
        assert!(matches!(
            until_something(&mut socket),
            Err(SocketError::Closed(..) | SocketError::Lost)
        ));
    }

    #[test]
    fn it_only_goes_where_it_may() {
        for url in ["wss://example.com/", "ws://8.8.8.8/"] {
            let result = Socket::open(Reach::Loopback, url, &[]);
            assert!(matches!(result, Err(SocketError::Blocked(_))), "{url}");
        }
        let elsewhere = Socket::open(Reach::Discord, "wss://discord.com.evil.example/", &[]);
        assert!(matches!(elsewhere, Err(SocketError::Blocked(_))));
        assert!(matches!(
            Socket::open(Reach::Loopback, "https://127.0.0.1/", &[]),
            Err(SocketError::BadAddress(_))
        ));
    }
}
