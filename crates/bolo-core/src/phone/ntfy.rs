//! ntfy: whoever knows the name of a topic can read it and write to it. The phone and
//! Bolo share one that nobody can guess, like a chat for two. <https://docs.ntfy.sh>

use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};
use ureq::http::Uri;

use super::{shortened, Event, Letter, Line, Reply, Trouble, LATE_MS, SILENCE};
use crate::net::{self, Reach};
use crate::socket::{self, Socket, SocketError};

/// The server of the people who make ntfy.
pub const PUBLIC: &str = "https://ntfy.sh";
/// Also how Bolo knows its own messages, which come back from the topic.
const TITLE: &str = "Bolo";
/// The server turns longer ones into files.
const LONGEST: usize = 3_900;
const PATIENCE: Duration = Duration::from_secs(20);

pub struct Ntfy {
    /// Without a slash at the end.
    server: String,
    topic: String,
    token: String,
    reach: Reach,
}

/// One line of the stream. The server also sends other fields and events.
#[derive(Deserialize)]
struct Item {
    #[serde(default)]
    id: String,
    /// Seconds since 1970.
    #[serde(default)]
    time: u64,
    event: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    message: String,
}

impl Ntfy {
    /// An empty `server` means the public one. Without encryption, Bolo talks only to a
    /// server in the user's own network.
    pub fn new(server: &str, topic: &str, token: &str) -> Result<Self, String> {
        let server = match server.trim().trim_end_matches('/') {
            "" => PUBLIC,
            server => server,
        };
        let bad = || format!("\"{server}\" is not the address of an ntfy server. It looks like {PUBLIC}.");
        let address: Uri = server.parse().map_err(|_| bad())?;
        let host = address.host().filter(|host| !host.is_empty()).ok_or_else(bad)?;
        let has_path = !matches!(address.path(), "" | "/") || address.query().is_some();
        if has_path || !matches!(address.scheme_str(), Some("https" | "http")) {
            return Err(bad());
        }
        if address.scheme_str() == Some("http") && !net::is_at_home(host) {
            return Err(format!(
                "{host} is on the internet, so its address has to begin with https://."
            ));
        }
        let is_name = |sign: char| sign.is_ascii_alphanumeric() || matches!(sign, '-' | '_');
        if topic.is_empty() || topic.len() > 64 || !topic.chars().all(is_name) {
            return Err("The name of a topic has only letters, digits, - and _.".into());
        }
        Ok(Self {
            reach: Reach::site(host),
            server: server.to_owned(),
            topic: topic.to_owned(),
            token: token.trim().to_owned(),
        })
    }

    /// Where the topic can be read and written to in a browser.
    pub fn page(&self) -> String {
        format!("{}/{}", self.server, self.topic)
    }

    /// Opens the topic in the app for Android.
    pub fn app_link(&self) -> String {
        let (scheme, place) = self.server.split_once("://").unwrap_or(("https", &self.server));
        let secure = if scheme == "http" { "&secure=false" } else { "" };
        format!("ntfy://{place}/{}?display=Bolo{secure}", self.topic)
    }

    fn headers(&self) -> Vec<(&'static str, String)> {
        if self.token.is_empty() {
            Vec::new()
        } else {
            vec![("authorization", format!("Bearer {}", self.token))]
        }
    }

    fn explain(&self, error: SocketError) -> Trouble {
        match error {
            SocketError::Refused(401 | 403) if self.token.is_empty() => {
                Trouble::Final("The ntfy server asks for an access token.".into())
            }
            SocketError::Refused(401 | 403) => {
                Trouble::Final("The ntfy server does not accept the access token.".into())
            }
            SocketError::Refused(404 | 405) => {
                Trouble::Final(format!("There is no ntfy server at {}.", self.server))
            }
            SocketError::Refused(429) => {
                Trouble::Passing("The ntfy server is busy with too many requests from here.".into())
            }
            error @ (SocketError::Blocked(_) | SocketError::BadAddress(_)) => {
                Trouble::Final(socket::sentence(&error))
            }
            error => Trouble::Passing(socket::sentence(&error)),
        }
    }

    fn publish(&self, message: &Value) -> Result<(), String> {
        let mut request = net::client(self.reach, Some(PATIENCE)).post(&self.server);
        for (name, value) in self.headers() {
            request = request.header(name, value);
        }
        let answer = request
            .send_json(message)
            .map_err(|_| format!("{} cannot be reached.", self.server))?;
        match answer.status().as_u16() {
            200..=299 => Ok(()),
            401 | 403 => Err("The ntfy server does not accept the access token.".into()),
            429 => Err("The ntfy server takes no more messages from here today.".into()),
            status => Err(format!("The ntfy server did not take the message ({status}).")),
        }
    }
}

impl Line for Ntfy {
    fn listen(
        &self,
        since: Option<u64>,
        hear: &mut dyn FnMut(Event),
        is_over: &dyn Fn() -> bool,
    ) -> Result<(), Trouble> {
        let since = since.map_or(String::new(), |since| format!("?since={}", since / 1_000));
        let address = format!(
            "{}/{}/ws{since}",
            self.server.replacen("http", "ws", 1),
            self.topic
        );
        let mut socket =
            Socket::open(self.reach, &address, &self.headers()).map_err(|error| self.explain(error))?;
        let mut heard = Instant::now();
        // By the clock of the server, because that of the computer can be wrong.
        let mut connected_ms = 0;
        while !is_over() {
            match socket.read().map_err(|error| self.explain(error))? {
                socket::Heard::Nothing if heard.elapsed() > SILENCE => {
                    return Err(Trouble::Passing("The connection was lost.".into()));
                }
                socket::Heard::Nothing => {}
                socket::Heard::Sign => heard = Instant::now(),
                socket::Heard::Text(line) => {
                    heard = Instant::now();
                    if let Some(event) = understand(&line, &mut connected_ms) {
                        hear(event);
                    }
                }
            }
        }
        socket.close();
        Ok(())
    }

    fn send(&self, reply: &Reply) -> Result<(), String> {
        self.publish(&message(reply, &self.topic, &self.page(), &self.token))
    }
}

/// `connected_ms` is when the connection began, once that is known.
fn understand(line: &str, connected_ms: &mut u64) -> Option<Event> {
    let item: Item = serde_json::from_str(line).ok()?;
    let sent_ms = item.time * 1_000;
    match item.event.as_str() {
        "open" => {
            *connected_ms = sent_ms;
            Some(Event::Connected)
        }
        "message" if item.title != TITLE && !item.message.trim().is_empty() => Some(Event::Letter(Letter {
            id: item.id,
            text: item.message,
            sent_ms,
            is_late: sent_ms + LATE_MS < *connected_ms,
        })),
        _ => None,
    }
}

fn message(reply: &Reply, topic: &str, page: &str, token: &str) -> Value {
    let mut message = json!({
        "topic": topic,
        "title": TITLE,
        "message": shortened(&reply.text, LONGEST),
    });
    if let Some(question) = &reply.question {
        let button = |label: &str, answer: &str| {
            let mut button = json!({
                "action": "http",
                "label": label,
                "url": page,
                "method": "POST",
                "body": format!("{answer} {}", question.code),
                "clear": true,
            });
            if !token.is_empty() {
                button["headers"] = json!({ "Authorization": format!("Bearer {token}") });
            }
            button
        };
        message["actions"] = json!([button(&question.yes, "yes"), button(&question.no, "no")]);
        // It is worth a sound even if other messages are not.
        message["priority"] = json!(4);
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phone::Question;

    #[test]
    fn only_real_servers_are_taken() {
        for (server, fine) in [
            ("", true),
            ("https://ntfy.sh/", true),
            ("https://ntfy.example.org", true),
            ("http://192.168.1.5:8080", true),
            ("http://nas.local", true),
            ("http://ntfy.example.org", false),
            ("https://ntfy.sh/mytopic", false),
            ("ftp://ntfy.sh", false),
            ("ntfy", false),
        ] {
            let result = Ntfy::new(server, "bolo-abc", "");
            assert_eq!(result.is_ok(), fine, "{server}");
        }
        assert!(Ntfy::new("", "with space", "").is_err());
        assert!(Ntfy::new("", "", "").is_err());
    }

    #[test]
    fn the_phone_gets_a_link() {
        let public = Ntfy::new("", "bolo-abc", "").unwrap();
        assert_eq!(public.page(), "https://ntfy.sh/bolo-abc");
        assert_eq!(public.app_link(), "ntfy://ntfy.sh/bolo-abc?display=Bolo");
        let own = Ntfy::new("http://192.168.1.5:8080", "bolo-abc", "").unwrap();
        assert_eq!(
            own.app_link(),
            "ntfy://192.168.1.5:8080/bolo-abc?display=Bolo&secure=false"
        );
    }

    #[test]
    fn bolo_does_not_answer_itself() {
        let mut connected = 0;
        let mut understand = |line: &str| super::understand(line, &mut connected);
        let own = r#"{"id":"a","time":5,"event":"message","topic":"t","title":"Bolo","message":"Chrome is closed."}"#;
        assert_eq!(understand(own), None);
        let letter =
            r#"{"id":"b","time":5,"expires":9,"event":"message","topic":"t","message":"close chrome"}"#;
        assert_eq!(
            understand(letter),
            Some(Event::Letter(Letter {
                id: "b".into(),
                text: "close chrome".into(),
                sent_ms: 5_000,
                is_late: false
            }))
        );
        assert_eq!(
            understand(r#"{"id":"c","time":500,"event":"open","topic":"t"}"#),
            Some(Event::Connected)
        );
        for (time, late) in [(300, true), (450, false), (501, false)] {
            let line = format!(r#"{{"id":"f","time":{time},"event":"message","message":"close chrome"}}"#);
            assert!(
                matches!(understand(&line), Some(Event::Letter(letter)) if letter.is_late == late),
                "{time}"
            );
        }
        for other in [
            r#"{"id":"d","time":5,"event":"keepalive","topic":"t"}"#,
            r#"{"id":"e","time":5,"event":"message_delete","topic":"t"}"#,
            "not json",
        ] {
            assert_eq!(understand(other), None, "{other}");
        }
    }

    #[test]
    fn a_question_has_two_buttons() {
        let reply = Reply {
            text: "Close Blender?".into(),
            question: Some(Question {
                code: "0042".into(),
                yes: "Close it".into(),
                no: "Leave it".into(),
            }),
        };
        let message = message(&reply, "t", "https://ntfy.sh/t", "tk_1");
        assert_eq!(message["title"], "Bolo");
        let actions = message["actions"].as_array().unwrap();
        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0]["body"], "yes 0042");
        assert_eq!(actions[1]["body"], "no 0042");
        assert_eq!(actions[0]["url"], "https://ntfy.sh/t");
        assert_eq!(actions[0]["headers"]["Authorization"], "Bearer tk_1");
        assert!(message["message"].as_str().unwrap().len() < LONGEST);
    }

    #[test]
    fn letters_arrive_and_the_answer_goes_out() {
        use std::net::TcpListener;
        use tungstenite::Message;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut asked = String::new();
            let mut other =
                tungstenite::accept_hdr(stream, |request: &tungstenite::http::Request<()>, response| {
                    asked = request.uri().to_string();
                    Ok(response)
                })
                .unwrap();
            assert_eq!(asked, "/bolo-abc/ws?since=7");
            other.send(Message::text(r#"{"event":"open"}"#)).unwrap();
            other
                .send(Message::text(
                    r#"{"id":"x","time":8,"event":"message","message":"status"}"#,
                ))
                .unwrap();
            while other.read().is_ok() {}
        });
        let ntfy = Ntfy::new(&server, "bolo-abc", "").unwrap();
        let mut events = Vec::new();
        let is_done = std::cell::Cell::new(false);
        let result = ntfy.listen(
            Some(7_900),
            &mut |event| {
                is_done.set(matches!(event, Event::Letter(_)));
                events.push(event);
            },
            &|| is_done.get(),
        );
        assert_eq!(result, Ok(()));
        assert_eq!(events.len(), 2);
        assert_eq!(events[0], Event::Connected);

        let server = crate::testing::serve("200 OK", "{}", Duration::ZERO);
        let ntfy = Ntfy::new(&server, "bolo-abc", "").unwrap();
        assert_eq!(ntfy.send(&Reply::text("All is well.")), Ok(()));
        let server = crate::testing::serve("429 Too Many Requests", "{}", Duration::ZERO);
        let ntfy = Ntfy::new(&server, "bolo-abc", "").unwrap();
        assert!(ntfy.send(&Reply::text("Again.")).unwrap_err().contains("today"));
    }
}
