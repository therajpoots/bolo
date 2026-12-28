//! Discord: the user makes a bot of their own, which costs nothing, and writes to it
//! like to a friend. Bolo is that bot. It hears only the person to whom it belongs,
//! and only direct messages. <https://docs.discord.com/developers>

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};

use super::{shortened, Event, Letter, Line, Reply, Trouble, LATE_MS, SILENCE};
use crate::net::{self, Reach};
use crate::socket::{self, Socket, SocketError};

const API: &str = "https://discord.com/api/v10";
const GATEWAY: &str = "wss://gateway.discord.gg";
/// Discord asks bots to say who they are in this form.
const AGENT: &str = concat!(
    "DiscordBot (https://github.com/therajpoots/bolo, ",
    env!("CARGO_PKG_VERSION"),
    ")"
);
/// Direct messages, and nothing else.
const INTENTS: u64 = 1 << 12;
/// Discord takes no longer messages.
const LONGEST: usize = 1_900;
const PATIENCE: Duration = Duration::from_secs(20);
/// Discord's calendar begins with the year 2015.
const EPOCH_MS: u64 = 1_420_070_400_000;
/// More missed letters than this are not worth an answer.
const MOST_MISSED: usize = 10;

/// To whom a bot belongs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// The number of the app, which is also that of its bot.
    pub app: String,
    pub bot_name: String,
    pub owner: String,
    pub owner_name: String,
}

impl Account {
    /// Where the user lets the bot write to them.
    pub fn invitation(&self) -> String {
        format!(
            "https://discord.com/oauth2/authorize?client_id={}&integration_type=1&scope=applications.commands",
            self.app
        )
    }

    /// The other way: the bot joins a server of the user.
    pub fn server_invitation(&self) -> String {
        format!(
            "https://discord.com/oauth2/authorize?client_id={}&scope=bot&permissions=0",
            self.app
        )
    }
}

/// What Discord needs to go on after a short break.
#[derive(Debug, Clone)]
struct Session {
    id: String,
    /// Where to go on.
    gateway: String,
    /// The number of the last event.
    last: u64,
}

pub struct Discord {
    token: String,
    owner: String,
    api: String,
    gateway: String,
    reach: Reach,
    /// The conversation with the owner.
    channel: Mutex<Option<String>>,
    session: Mutex<Option<Session>>,
}

#[derive(Deserialize)]
struct Packet {
    op: u8,
    #[serde(default)]
    d: Value,
    #[serde(default)]
    s: Option<u64>,
    #[serde(default)]
    t: Option<String>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn text_of(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

impl Discord {
    pub fn new(token: &str, owner: &str) -> Self {
        Self::at(API, GATEWAY, Reach::Discord, token, owner)
    }

    fn at(api: &str, gateway: &str, reach: Reach, token: &str, owner: &str) -> Self {
        Self {
            token: token.trim().trim_start_matches("Bot ").to_owned(),
            owner: owner.to_owned(),
            api: api.to_owned(),
            gateway: gateway.to_owned(),
            reach,
            channel: Mutex::default(),
            session: Mutex::default(),
        }
    }

    /// Whose bot this is. Also lets the owner add it to their account, for which it does
    /// not have to be on a server.
    pub fn look_up(&self) -> Result<Account, String> {
        let app = self.call("GET", "/applications/@me", None)?;
        // A team stands for its owner.
        let (owner, owner_name) = match &app["team"] {
            Value::Object(team) => (text_of(&team["owner_user_id"]), String::new()),
            _ => (text_of(&app["owner"]["id"]), text_of(&app["owner"]["username"])),
        };
        let account = Account {
            app: text_of(&app["id"]),
            bot_name: text_of(&app["bot"]["username"]),
            owner,
            owner_name,
        };
        if account.app.is_empty() || account.owner.is_empty() {
            return Err("Discord does not say to whom this bot belongs.".into());
        }
        let contexts = json!({
            "integration_types_config": {
                "0": { "oauth2_install_params": { "scopes": ["applications.commands", "bot"], "permissions": "0" } },
                "1": { "oauth2_install_params": { "scopes": ["applications.commands"], "permissions": "0" } },
            }
        });
        // Without this, the bot has to join a server first.
        let _ = self.call("PATCH", "/applications/@me", Some(&contexts));
        Ok(account)
    }

    /// Call one of Discord's functions. If there were too many calls, wait as long as it
    /// asks for, once.
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let mut is_second_try = false;
        loop {
            let (status, answer) = self.call_once(method, path, body)?;
            let wait = answer["retry_after"].as_f64().filter(|_| status == 429);
            match (status, wait) {
                (200..=299, _) => return Ok(answer),
                (_, Some(wait)) if wait <= 10.0 && !is_second_try => {
                    is_second_try = true;
                    std::thread::sleep(Duration::from_secs_f64(wait.max(0.1)));
                }
                _ => return Err(explain(status, &answer)),
            }
        }
    }

    fn call_once(&self, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Value), String> {
        let client = net::client(self.reach, Some(PATIENCE));
        let request = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.api))
            .header("Authorization", format!("Bot {}", self.token))
            .header("User-Agent", AGENT)
            .header("Content-Type", "application/json");
        let body = body.map_or(String::new(), Value::to_string);
        let request = request
            .body(body)
            .map_err(|_| "This is not a token of a Discord bot.".to_owned())?;
        let mut answer = client
            .run(request)
            .map_err(|_| "Discord cannot be reached.".to_owned())?;
        let status = answer.status().as_u16();
        let content = answer.body_mut().read_to_string().unwrap_or_default();
        Ok((status, serde_json::from_str(&content).unwrap_or_default()))
    }

    /// The conversation with the owner. It exists only when the owner lets the bot write.
    fn channel(&self) -> Result<String, String> {
        if let Some(channel) = lock(&self.channel).clone() {
            return Ok(channel);
        }
        let answer = self.call(
            "POST",
            "/users/@me/channels",
            Some(&json!({ "recipient_id": self.owner })),
        )?;
        let channel = text_of(&answer["id"]);
        if channel.is_empty() {
            return Err("Discord opened no conversation.".into());
        }
        *lock(&self.channel) = Some(channel.clone());
        Ok(channel)
    }

    /// What the owner wrote while Bolo did not listen.
    fn missed(&self, since: u64) -> Vec<Letter> {
        let Ok(channel) = self.channel() else {
            return Vec::new();
        };
        let after = since.saturating_sub(EPOCH_MS) << 22;
        let path = format!("/channels/{channel}/messages?after={after}&limit={MOST_MISSED}");
        let Ok(Value::Array(messages)) = self.call("GET", &path, None) else {
            return Vec::new();
        };
        let now = crate::update::now_ms();
        // The newest comes first.
        messages
            .iter()
            .rev()
            .filter_map(|message| self.letter(message))
            .map(|letter| Letter {
                is_late: letter.sent_ms + LATE_MS < now,
                ..letter
            })
            .collect()
    }

    fn letter(&self, message: &Value) -> Option<Letter> {
        let is_private = message["guild_id"].is_null();
        let is_owner = message["author"]["id"].as_str() == Some(&self.owner);
        let text = message["content"].as_str()?.trim();
        if !is_private || !is_owner || text.is_empty() {
            return None;
        }
        let id = text_of(&message["id"]);
        Some(Letter {
            sent_ms: sent_ms(&id),
            text: text.to_owned(),
            id,
            is_late: false,
        })
    }

    /// Somebody pressed a button below a question. Discord wants to hear within three
    /// seconds that this was noticed; the buttons go away with that.
    fn pressed(&self, press: &Value) -> Option<Letter> {
        let person = [&press["user"]["id"], &press["member"]["user"]["id"]];
        let is_owner = person.iter().any(|id| id.as_str() == Some(&self.owner));
        let answer = press["data"]["custom_id"].as_str()?;
        if !is_owner {
            return None;
        }
        let (id, token) = (text_of(&press["id"]), text_of(&press["token"]));
        let question = press["message"]["content"].as_str().unwrap_or_default();
        let taken = json!({ "type": 7, "data": { "content": question, "components": [] } });
        let _ = self.call(
            "POST",
            &format!("/interactions/{id}/{token}/callback"),
            Some(&taken),
        );
        Some(Letter {
            sent_ms: sent_ms(&id),
            text: answer.to_owned(),
            id,
            is_late: false,
        })
    }

    fn hello(&self) -> Value {
        match &*lock(&self.session) {
            Some(session) => json!({
                "op": 6,
                "d": { "token": self.token, "session_id": session.id, "seq": session.last },
            }),
            None => json!({
                "op": 2,
                "d": {
                    "token": self.token,
                    "intents": INTENTS,
                    "properties": { "os": std::env::consts::OS, "browser": "bolo", "device": "bolo" },
                    "presence": {
                        "activities": [], "status": "online", "since": null, "afk": false,
                    },
                },
            }),
        }
    }

    fn remember(&self, number: Option<u64>) {
        if let (Some(session), Some(number)) = (lock(&self.session).as_mut(), number) {
            session.last = number;
        }
    }

    /// One event of the gateway.
    fn hear(&self, packet: &Packet, since: Option<u64>, hear: &mut dyn FnMut(Event)) {
        match packet.t.as_deref() {
            Some("READY") => {
                *lock(&self.session) = Some(Session {
                    id: text_of(&packet.d["session_id"]),
                    gateway: packet.d["resume_gateway_url"]
                        .as_str()
                        .filter(|address| address.starts_with("wss://"))
                        .unwrap_or(&self.gateway)
                        .to_owned(),
                    last: packet.s.unwrap_or(0),
                });
                hear(Event::Connected);
                for letter in since.map_or(Vec::new(), |since| self.missed(since)) {
                    hear(Event::Letter(letter));
                }
            }
            // What was missed comes by itself.
            Some("RESUMED") => hear(Event::Connected),
            Some("MESSAGE_CREATE") => {
                if let Some(letter) = self.letter(&packet.d) {
                    hear(Event::Letter(letter));
                }
            }
            Some("INTERACTION_CREATE") => {
                if let Some(letter) = self.pressed(&packet.d) {
                    hear(Event::Letter(letter));
                }
            }
            _ => {}
        }
    }

    fn explain_break(&self, error: SocketError) -> Trouble {
        match error {
            SocketError::Closed(4004, _) => {
                Trouble::Final("Discord does not accept the token. Make a new one and connect again.".into())
            }
            SocketError::Closed(code @ (4010..=4014), reason) => {
                Trouble::Final(format!("Discord does not let Bolo listen ({code} {reason})."))
            }
            // The session is over, but a new one may work.
            SocketError::Closed(4007 | 4009, _) => {
                *lock(&self.session) = None;
                Trouble::Passing("Discord began anew.".into())
            }
            error @ SocketError::Blocked(_) => Trouble::Final(socket::sentence(&error)),
            error => Trouble::Passing(socket::sentence(&error)),
        }
    }
}

impl Line for Discord {
    fn listen(
        &self,
        since: Option<u64>,
        hear: &mut dyn FnMut(Event),
        is_over: &dyn Fn() -> bool,
    ) -> Result<(), Trouble> {
        let gateway = lock(&self.session)
            .as_ref()
            .map_or_else(|| self.gateway.clone(), |session| session.gateway.clone());
        let address = format!("{}/?v=10&encoding=json", gateway.trim_end_matches('/'));
        let broken = |error| self.explain_break(error);
        let mut socket = Socket::open(self.reach, &address, &[]).map_err(broken)?;

        let mut heard = Instant::now();
        // How often Discord wants a sign, and when the next one is due.
        let mut rhythm: Option<(Duration, Instant)> = None;
        let mut is_answered = true;
        while !is_over() {
            if let Some((pause, due)) = &mut rhythm {
                if Instant::now() >= *due {
                    if !is_answered {
                        return Err(Trouble::Passing("The connection was lost.".into()));
                    }
                    let last = lock(&self.session).as_ref().map(|session| session.last);
                    let sign = json!({ "op": 1, "d": last });
                    socket.send(sign.to_string()).map_err(broken)?;
                    is_answered = false;
                    *due = Instant::now() + *pause;
                }
            }
            let line = match socket.read().map_err(broken)? {
                socket::Heard::Text(line) => line,
                socket::Heard::Nothing if heard.elapsed() > SILENCE => {
                    return Err(Trouble::Passing("The connection was lost.".into()));
                }
                _ => continue,
            };
            heard = Instant::now();
            let Ok(packet) = serde_json::from_str::<Packet>(&line) else {
                continue;
            };
            self.remember(packet.s);
            match packet.op {
                0 => self.hear(&packet, since, hear),
                // It wants a sign at once.
                1 => {
                    if let Some((_, due)) = &mut rhythm {
                        *due = Instant::now();
                        is_answered = true;
                    }
                }
                7 => return Err(Trouble::Passing("Discord wants a new connection.".into())),
                9 => {
                    if packet.d != json!(true) {
                        *lock(&self.session) = None;
                    }
                    return Err(Trouble::Passing("Discord began anew.".into()));
                }
                10 => {
                    let pause = packet.d["heartbeat_interval"].as_u64().unwrap_or(41_250);
                    let pause = Duration::from_millis(pause.clamp(1_000, 120_000));
                    // Not all bots of the world at the same moment.
                    rhythm = Some((pause, Instant::now() + pause / 2));
                    socket.send(self.hello().to_string()).map_err(broken)?;
                }
                11 => is_answered = true,
                _ => {}
            }
        }
        socket.close();
        Ok(())
    }

    fn send(&self, reply: &Reply) -> Result<(), String> {
        let channel = self.channel()?;
        self.call(
            "POST",
            &format!("/channels/{channel}/messages"),
            Some(&message(reply)),
        )
        .map(|_| ())
    }

    fn show_that_it_works(&self) {
        if let Ok(channel) = self.channel() {
            let _ = self.call_once("POST", &format!("/channels/{channel}/typing"), None);
        }
    }
}

/// Every number of Discord says when it was given.
fn sent_ms(id: &str) -> u64 {
    id.parse::<u64>().map_or(0, |id| (id >> 22) + EPOCH_MS)
}

fn message(reply: &Reply) -> Value {
    let mut message = json!({
        "content": shortened(&plain(&reply.text), LONGEST),
        "allowed_mentions": { "parse": [] },
    });
    if let Some(question) = &reply.question {
        let button = |label: &str, answer: &str, style: u8| {
            json!({
                "type": 2, "style": style, "label": label, "custom_id": format!("{answer} {}", question.code),
            })
        };
        // Red for what cannot be undone, grey for the other one.
        message["components"] = json!([{
            "type": 1,
            "components": [button(&question.yes, "yes", 4), button(&question.no, "no", 2)],
        }]);
    }
    message
}

/// Names of files are full of signs that Discord would make bold or italic.
fn plain(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    for sign in text.chars() {
        if matches!(sign, '\\' | '*' | '_' | '~' | '`' | '|' | '>') {
            plain.push('\\');
        }
        plain.push(sign);
    }
    plain
}

fn explain(status: u16, answer: &Value) -> String {
    // The numbers are from Discord's list of errors.
    match (status, answer["code"].as_u64()) {
        (401, _) => "Discord does not accept the token. Make a new one and connect again.".into(),
        (_, Some(50_007 | 50_278)) => {
            "Discord does not let the bot write to you yet. Add it to your account first.".into()
        }
        (429, _) => "Discord takes no more messages from Bolo for a while.".into(),
        (status, _) => {
            let reason = answer["message"].as_str().unwrap_or("no reason given");
            format!("Discord refused that ({status}: {reason}).")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phone::Question;
    use std::net::TcpListener;
    use tungstenite::Message;

    const OWNER: &str = "80351110224678912";

    fn silent(gateway: &str, api: &str) -> Discord {
        Discord::at(api, gateway, Reach::Loopback, "token", OWNER)
    }

    #[test]
    fn only_the_owner_is_heard() {
        let discord = silent("", "");
        let message = |author: &str, guild: Value, text: &str| {
            json!({
                "id": "175928847299117063", "content": text, "author": { "id": author }, "guild_id": guild,
            })
        };
        let letter = discord
            .letter(&message(OWNER, Value::Null, " close chrome "))
            .unwrap();
        assert_eq!(letter.text, "close chrome");
        assert_eq!(
            letter.sent_ms, 1_462_015_105_796,
            "the example of Discord's documentation"
        );
        assert_eq!(discord.letter(&message("1", Value::Null, "close chrome")), None);
        assert_eq!(discord.letter(&message(OWNER, json!("5"), "close chrome")), None);
        assert_eq!(discord.letter(&message(OWNER, Value::Null, "")), None);
        let press = json!({
            "id": "175928847299117063", "token": "t", "user": { "id": "1" }, "data": { "custom_id": "yes 0042" },
        });
        assert_eq!(discord.pressed(&press), None, "somebody else pressed it");
    }

    #[test]
    fn a_question_has_two_buttons_and_names_stay_as_they_are() {
        let reply = Reply {
            text: "Close *Untitled_2*?".into(),
            question: Some(Question {
                code: "0042".into(),
                yes: "Close it".into(),
                no: "Leave it".into(),
            }),
        };
        let message = message(&reply);
        assert_eq!(message["content"], r"Close \*Untitled\_2\*?");
        let buttons = &message["components"][0]["components"];
        assert_eq!(buttons[0]["custom_id"], "yes 0042");
        assert_eq!(buttons[1]["custom_id"], "no 0042");
    }

    #[test]
    fn problems_are_told_in_words() {
        assert!(explain(401, &Value::Null).contains("token"));
        assert!(explain(403, &json!({ "code": 50_007 })).contains("Add it"));
        assert!(explain(500, &json!({ "message": "oops" })).contains("oops"));
    }

    #[test]
    fn the_owner_of_a_bot_is_found() {
        let app = json!({
            "id": "123", "bot": { "username": "Bolo" }, "owner": { "id": OWNER, "username": "talha" }, "team": null,
        });
        let api = crate::testing::serve("200 OK", app.to_string(), Duration::ZERO);
        let account = silent("", &api).look_up().unwrap();
        assert_eq!(
            (account.owner.as_str(), account.owner_name.as_str()),
            (OWNER, "talha")
        );
        assert!(account.invitation().contains("client_id=123&integration_type=1"));
        let api = crate::testing::serve("401 Unauthorized", "{}", Duration::ZERO);
        assert!(silent("", &api).look_up().unwrap_err().contains("token"));
    }

    /// Says what Discord's gateway says, and returns what it heard.
    fn gateway(after_ready: Vec<Value>) -> (String, std::thread::JoinHandle<Vec<Value>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("ws://{}", listener.local_addr().unwrap());
        let thread = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut other = tungstenite::accept(stream).unwrap();
            let say = |other: &mut tungstenite::WebSocket<_>, what: Value| {
                other.send(Message::text(what.to_string())).unwrap();
            };
            say(
                &mut other,
                json!({ "op": 10, "d": { "heartbeat_interval": 1_000 } }),
            );
            let mut heard = Vec::new();
            let read = |other: &mut tungstenite::WebSocket<_>| -> Option<Value> {
                loop {
                    match other.read().ok()? {
                        Message::Text(text) => return serde_json::from_str(text.as_str()).ok(),
                        Message::Close(_) => return None,
                        _ => {}
                    }
                }
            };
            heard.extend(read(&mut other));
            say(
                &mut other,
                json!({ "op": 0, "t": "READY", "s": 1, "d": { "session_id": "abc", "resume_gateway_url": "wss://x" } }),
            );
            for event in after_ready {
                say(&mut other, event);
            }
            while let Some(sign) = read(&mut other) {
                say(&mut other, json!({ "op": 11 }));
                heard.push(sign);
            }
            heard
        });
        (address, thread)
    }

    #[test]
    fn letters_arrive_and_the_heart_beats() {
        let letter = json!({
            "op": 0, "t": "MESSAGE_CREATE", "s": 2,
            "d": { "id": "175928847299117063", "content": "status", "author": { "id": OWNER } },
        });
        let stranger = json!({
            "op": 0, "t": "MESSAGE_CREATE", "s": 3,
            "d": { "id": "175928847299117064", "content": "close all", "author": { "id": "1" } },
        });
        let (address, thread) = gateway(vec![letter, stranger]);
        let discord = silent(&address, "");
        let mut events = Vec::new();
        let begun = Instant::now();
        let result = discord.listen(None, &mut |event| events.push(event), &|| {
            begun.elapsed() > Duration::from_millis(1_900)
        });
        assert_eq!(result, Ok(()));
        assert_eq!(events.len(), 2, "{events:?}");
        assert_eq!(events[0], Event::Connected);
        assert!(matches!(&events[1], Event::Letter(letter) if letter.text == "status"));
        let heard = thread.join().unwrap();
        assert_eq!(heard[0]["op"], 2);
        assert_eq!(heard[0]["d"]["intents"], INTENTS);
        assert_eq!(heard[1], json!({ "op": 1, "d": 3 }), "the last event it knows");
        // After a break it goes on where it was.
        assert_eq!(discord.hello()["op"], 6);
        assert_eq!(discord.hello()["d"]["seq"], 3);
    }

    #[test]
    fn a_wrong_token_is_not_tried_again() {
        let discord = silent("", "");
        let wrong = discord.explain_break(SocketError::Closed(4004, "Authentication failed.".into()));
        assert!(matches!(wrong, Trouble::Final(_)));
        let lost = discord.explain_break(SocketError::Lost);
        assert!(matches!(lost, Trouble::Passing(_)));
    }
}
