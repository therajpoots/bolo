//! The only place in Bolo that opens network connections.
//!
//! The rule is enforced where a socket is about to be opened, not where a URL
//! is written down: the host name is resolved here and every resulting address
//! must be allowed. A name that points somewhere else, a redirect or a proxy
//! variable in the environment therefore cannot get around it.

use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ureq::config::Config as HttpConfig;
use ureq::http::Uri;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{
    time, Buffers, ConnectionDetails, Connector, DefaultConnector, NextTimeout, Transport,
};
use ureq::Agent;

/// How far a connection may go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// This computer. The default for everything.
    Loopback,
    /// Private address ranges as well, once the user has allowed it.
    LocalNetwork,
    /// The hosts of models, engines and new versions, only while something is
    /// being fetched.
    Downloads,
    /// Discord, once the user has connected it.
    Discord,
    /// One server that the user has chosen, for messages from the phone.
    Site(&'static str),
}

/// Hosts a download may use, including the storage they redirect to.
const DOWNLOAD_HOSTS: &[&str] = &[
    "huggingface.co",
    ".huggingface.co",
    ".hf.co",
    "github.com",
    "api.github.com",
    ".githubusercontent.com",
];
const DISCORD_HOSTS: &[&str] = &["discord.com", "gateway.discord.gg", ".discord.gg"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocked {
    pub host: String,
    pub reach: Reach,
}

impl fmt::Display for Blocked {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let host = &self.host;
        match self.reach {
            Reach::Loopback => write!(
                formatter,
                "Blocked a connection to {host}. Bolo only talks to this computer. To use a server \
                 on your own network, turn on \"Allow local network\" in Settings."
            ),
            Reach::LocalNetwork => write!(
                formatter,
                "Blocked a connection to {host}. Only private network addresses are allowed, never \
                 the internet."
            ),
            Reach::Downloads => write!(
                formatter,
                "Blocked a download from {host}. Models come from huggingface.co, engines and new \
                 versions from github.com only."
            ),
            Reach::Discord => write!(
                formatter,
                "Blocked a connection to {host}, which does not belong to Discord."
            ),
            Reach::Site(site) => write!(
                formatter,
                "Blocked a connection to {host}. Only {site} was allowed."
            ),
        }
    }
}

impl std::error::Error for Blocked {}

/// Whether one of `known` is meant. Those that begin with a dot stand for every name
/// that ends like this.
fn is_one_of(host: &str, known: &[&str]) -> bool {
    known.iter().any(|known| {
        if known.starts_with('.') {
            host.ends_with(known)
        } else {
            host == *known
        }
    })
}

/// Whether a computer with this name is in the user's own network, by the name alone.
pub fn is_at_home(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    match host.parse::<IpAddr>() {
        Ok(address) => address.to_canonical().is_loopback() || is_private(address.to_canonical()),
        Err(_) => {
            !host.contains('.') || is_one_of(&host, &[".local", ".lan", ".home", ".home.arpa", ".internal"])
        }
    }
}

impl Reach {
    /// This one server.
    pub fn site(host: &str) -> Self {
        // There are only as many as the user tries, and each is kept once.
        static KNOWN: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
        let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
        let mut known = KNOWN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(kept) = known.iter().find(|kept| **kept == host) {
            return Self::Site(kept);
        }
        let kept: &'static str = Box::leak(host.into_boxed_str());
        known.push(kept);
        Self::Site(kept)
    }

    /// Checked before the name is looked up, so a blocked name never even
    /// reaches a DNS server.
    pub(crate) fn check_host(self, host: &str) -> Result<(), Blocked> {
        let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
        let allowed = match self {
            Self::Loopback => host == "localhost" || host.parse::<IpAddr>().is_ok_and(|ip| self.allows(ip)),
            Self::LocalNetwork => host.parse::<IpAddr>().map_or(true, |ip| self.allows(ip)),
            Self::Downloads => is_one_of(&host, DOWNLOAD_HOSTS),
            Self::Discord => is_one_of(&host, DISCORD_HOSTS),
            Self::Site(site) => host == site,
        };
        if allowed {
            Ok(())
        } else {
            Err(Blocked { host, reach: self })
        }
    }

    pub(crate) fn allows(self, address: IpAddr) -> bool {
        // An IPv4 address can be written as IPv6; judge what it really is.
        let address = address.to_canonical();
        match self {
            Self::Loopback => address.is_loopback(),
            Self::LocalNetwork => address.is_loopback() || is_private(address),
            // The host list decides; a public host must not lead back inside.
            Self::Downloads | Self::Discord => !address.is_loopback() && !is_private(address),
            // A server of the user's own can have a public name and still be at home.
            Self::Site("ntfy.sh") => !address.is_loopback() && !is_private(address),
            Self::Site(_) => true,
        }
    }

    /// Whether this is somewhere on the internet, where answers take longer.
    fn is_far(self) -> bool {
        matches!(self, Self::Downloads | Self::Discord | Self::Site(_))
    }
}

fn is_private(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => is_unique_local(v6) || (v6.segments()[0] & 0xffc0) == 0xfe80,
    }
}

fn is_unique_local(address: Ipv6Addr) -> bool {
    (address.segments()[0] & 0xfe00) == 0xfc00
}

#[derive(Debug)]
struct GuardedResolver {
    reach: Reach,
    system: DefaultResolver,
}

impl GuardedResolver {
    fn new(reach: Reach) -> Self {
        Self {
            reach,
            system: DefaultResolver::default(),
        }
    }
}

impl Resolver for GuardedResolver {
    fn resolve(
        &self,
        uri: &Uri,
        config: &HttpConfig,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let host = uri.host().unwrap_or_default();
        self.reach
            .check_host(host)
            .map_err(|blocked| ureq::Error::Other(Box::new(blocked)))?;
        let addresses = self.system.resolve(uri, config, timeout)?;
        if addresses.iter().all(|address| self.reach.allows(address.ip())) {
            Ok(addresses)
        } else {
            Err(ureq::Error::Other(Box::new(Blocked {
                host: host.to_owned(),
                reach: self.reach,
            })))
        }
    }
}

/// Says whether nobody wants the answer to a request any more. Then the connection
/// is closed, which is how a server learns that it can stop working on it.
#[derive(Clone)]
pub struct Interrupt(Arc<dyn Fn() -> bool + Send + Sync>);

impl Interrupt {
    pub fn when(is_over: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(is_over))
    }

    pub fn never() -> Self {
        Self::when(|| false)
    }

    pub fn is_over(&self) -> bool {
        (self.0)()
    }
}

impl fmt::Debug for Interrupt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Interrupt({})", self.is_over())
    }
}

/// How often it is looked at while an answer is awaited.
const LOOK: Duration = Duration::from_millis(60);

impl<In: Transport> Connector<In> for Interrupt {
    type Out = Interruptible<In>;

    fn connect(
        &self,
        _details: &ConnectionDetails,
        chained: Option<In>,
    ) -> Result<Option<Self::Out>, ureq::Error> {
        Ok(chained.map(|inner| Interruptible {
            inner,
            interrupt: self.clone(),
        }))
    }
}

#[derive(Debug)]
pub struct Interruptible<T> {
    inner: T,
    interrupt: Interrupt,
}

impl<T: Transport> Transport for Interruptible<T> {
    fn buffers(&mut self) -> &mut dyn Buffers {
        self.inner.buffers()
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), ureq::Error> {
        self.inner.transmit_output(amount, timeout)
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        let whole = timeout.for_read();
        let begun = Instant::now();
        loop {
            if self.interrupt.is_over() {
                return Err(ureq::Error::Io(io::ErrorKind::ConnectionAborted.into()));
            }
            let left = whole.after.saturating_sub(begun.elapsed());
            let short = NextTimeout {
                after: time::Duration::Exact(left.min(LOOK)),
                per_read: None,
                ..whole
            };
            match self.inner.await_input(short) {
                Err(ureq::Error::Timeout(_)) if left > LOOK => {}
                result => return result,
            }
        }
    }

    fn is_open(&mut self) -> bool {
        self.inner.is_open()
    }

    fn is_tls(&self) -> bool {
        self.inner.is_tls()
    }
}

/// An HTTP client that can only reach what `reach` allows.
pub fn client(reach: Reach, total_timeout: Option<Duration>) -> Agent {
    Agent::with_parts(
        configuration(reach, total_timeout),
        DefaultConnector::default(),
        GuardedResolver::new(reach),
    )
}

/// The same, for a request that may become unnecessary while it is answered.
pub fn interruptible_client(reach: Reach, total_timeout: Option<Duration>, interrupt: Interrupt) -> Agent {
    Agent::with_parts(
        configuration(reach, total_timeout),
        DefaultConnector::default().chain(interrupt),
        GuardedResolver::new(reach),
    )
}

fn configuration(reach: Reach, total_timeout: Option<Duration>) -> HttpConfig {
    let downloading = reach == Reach::Downloads;
    Agent::config_builder()
        // HTTP_PROXY would send local requests to another machine.
        .proxy(None)
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .https_only(downloading || reach == Reach::Discord)
        .max_redirects(if downloading { 6 } else { 0 })
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(match reach {
            Reach::Downloads => 30,
            _ if reach.is_far() => 12,
            _ => 3,
        })))
        .timeout_global(total_timeout)
        // A stalled download is retried instead of hanging forever.
        .timeout_per_read(downloading.then_some(Duration::from_secs(45)))
        .user_agent(concat!("bolo/", env!("CARGO_PKG_VERSION")))
        .build()
}

/// The policy's own message when that is why a request failed.
pub fn blocked_reason(error: &ureq::Error) -> Option<&Blocked> {
    match error {
        ureq::Error::Other(inner) => inner.downcast_ref::<Blocked>(),
        _ => None,
    }
}

/// Check an endpoint before it is saved, without connecting to it.
pub fn check_url(url: &str, reach: Reach) -> Result<(), String> {
    let uri: Uri = url
        .parse()
        .map_err(|_| format!("\"{url}\" is not a valid address."))?;
    if !matches!(uri.scheme_str(), Some("http" | "https")) {
        return Err(format!("\"{url}\" must start with http:// or https://."));
    }
    let host = uri.host().ok_or_else(|| format!("\"{url}\" has no host name."))?;
    reach.check_host(host).map_err(|blocked| blocked.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn get(reach: Reach, url: &str) -> Result<u16, ureq::Error> {
        client(reach, Some(Duration::from_secs(5)))
            .get(url)
            .call()
            .map(|response| response.status().as_u16())
    }

    /// Answers one request with `response` and returns its address.
    fn serve_once(response: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.read(&mut [0u8; 2048]);
                let _ = stream.write_all(response.as_bytes());
            }
        });
        format!("http://{address}/")
    }

    #[test]
    fn addresses_are_classified() {
        for address in ["127.0.0.1", "127.8.8.8", "::1", "::ffff:127.0.0.1"] {
            assert!(Reach::Loopback.allows(ip(address)), "{address}");
        }
        for address in ["8.8.8.8", "192.168.1.5", "0.0.0.0", "::", "::ffff:8.8.8.8"] {
            assert!(!Reach::Loopback.allows(ip(address)), "{address}");
        }
        for address in [
            "10.0.0.2",
            "172.16.4.4",
            "192.168.1.5",
            "169.254.1.1",
            "fd00::1",
            "fe80::1",
        ] {
            assert!(Reach::LocalNetwork.allows(ip(address)), "{address}");
        }
        for address in ["8.8.8.8", "172.32.0.1", "2606:4700::1111", "::ffff:1.1.1.1"] {
            assert!(!Reach::LocalNetwork.allows(ip(address)), "{address}");
        }
    }

    #[test]
    fn public_hosts_are_refused_before_any_lookup() {
        for url in [
            "https://api.openai.com/v1",
            "http://example.com/",
            "http://8.8.8.8/",
        ] {
            let error = get(Reach::Loopback, url).unwrap_err();
            let blocked = blocked_reason(&error).unwrap_or_else(|| panic!("{url}: {error}"));
            assert!(blocked.to_string().contains("only talks to this computer"));
        }
        assert!(blocked_reason(&get(Reach::LocalNetwork, "http://8.8.8.8/").unwrap_err()).is_some());
    }

    #[test]
    fn lookalike_download_hosts_are_refused() {
        for host in [
            "huggingface.co.evil.example",
            "evilhuggingface.co",
            "raw.githubusercontent.com.evil.example",
            "notapi.github.com",
        ] {
            assert!(Reach::Downloads.check_host(host).is_err(), "{host}");
        }
        for host in [
            "huggingface.co",
            "cdn-lfs.hf.co",
            "release-assets.githubusercontent.com",
            "api.github.com",
        ] {
            assert!(Reach::Downloads.check_host(host).is_ok(), "{host}");
        }
    }

    #[test]
    fn the_phone_is_reached_through_one_server_only() {
        let ntfy = Reach::site("ntfy.sh");
        assert_eq!(ntfy, Reach::site("NTFY.sh"), "kept once");
        assert!(ntfy.check_host("ntfy.sh").is_ok());
        for host in [
            "evil.ntfy.sh",
            "ntfy.sh.evil.example",
            "discord.com",
            "github.com",
        ] {
            assert!(ntfy.check_host(host).is_err(), "{host}");
        }
        assert!(ntfy.allows(ip("8.8.8.8")) && !ntfy.allows(ip("192.168.1.5")));
        assert!(Reach::site("nas.local").allows(ip("192.168.1.5")));
        for host in [
            "discord.com",
            "gateway.discord.gg",
            "gateway-us-east1-b.discord.gg",
        ] {
            assert!(Reach::Discord.check_host(host).is_ok(), "{host}");
        }
        for host in ["discord.com.evil.example", "evildiscord.gg", "discordapp.example"] {
            assert!(Reach::Discord.check_host(host).is_err(), "{host}");
        }
        for (host, at_home) in [
            ("192.168.1.5", true),
            ("[::1]", true),
            ("nas", true),
            ("nas.local", true),
            ("ntfy.example.org", false),
            ("8.8.8.8", false),
        ] {
            assert_eq!(is_at_home(host), at_home, "{host}");
        }
    }

    #[test]
    fn local_servers_work() {
        let url = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        assert_eq!(get(Reach::Loopback, &url).unwrap(), 200);
    }

    #[test]
    fn a_request_ends_when_nobody_wants_the_answer() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let (tell, hears) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0u8; 2048]);
            // It thinks for as long as somebody is there.
            let begun = Instant::now();
            let is_gone = matches!(stream.read(&mut [0u8; 16]), Ok(0) | Err(_));
            let _ = tell.send((is_gone, begun.elapsed()));
        });
        let begun = Instant::now();
        let interrupt = Interrupt::when(move || begun.elapsed() > Duration::from_millis(300));
        let result = interruptible_client(Reach::Loopback, Some(Duration::from_secs(20)), interrupt)
            .get(&url)
            .call();
        assert!(result.is_err());
        assert!(begun.elapsed() < Duration::from_secs(3), "{:?}", begun.elapsed());
        let (is_gone, waited) = hears.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(is_gone && waited < Duration::from_secs(3), "the server can stop");
    }

    #[test]
    fn a_local_server_cannot_redirect_to_the_internet() {
        let url = serve_once(
            "HTTP/1.1 302 Found\r\nLocation: http://example.com/\r\nContent-Length: 0\r\n\
             Connection: close\r\n\r\n",
        );
        assert_eq!(
            get(Reach::Loopback, &url).unwrap(),
            302,
            "the redirect is not followed"
        );
    }

    #[test]
    fn endpoints_are_checked_when_saved() {
        assert!(check_url("http://localhost:11434", Reach::Loopback).is_ok());
        assert!(check_url("http://[::1]:8080", Reach::Loopback).is_ok());
        assert!(check_url("http://192.168.1.20:11434", Reach::Loopback).is_err());
        assert!(check_url("http://192.168.1.20:11434", Reach::LocalNetwork).is_ok());
        assert!(check_url("https://api.openai.com", Reach::Loopback).is_err());
        assert!(check_url("ftp://localhost", Reach::Loopback).is_err());
        assert!(check_url("not a url", Reach::Loopback).is_err());
    }
}
