//! Does what the user writes from the phone, and answers. [`Butler`] decides what a
//! message means; [`PhoneService`] keeps the connections and hands messages on.
//!
//! From afar less is possible than at the computer: Bolo tells how things are, opens
//! and searches, and closes programs after a question. It types nothing, because
//! nobody sees where the cursor is.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant};

use bolo_core::assistant::{self, Plan, Step};
use bolo_core::commands::{self, Inquiry, THIS};
use bolo_core::config::{Config, PhoneConfig};
use bolo_core::hardware::{self, Load};
use bolo_core::history::{Entry, EntryKind, History};
use bolo_core::phone::{
    self, discord::Account, random_digits, random_name, Discord, Event, Letter, Line, Ntfy, Question, Reply,
    Secrets, Trouble,
};
use bolo_core::Paths;
use bolo_platform::{AppInfo, Desktop};
use serde::Serialize;

use crate::assistant::{decide, Hand};
use crate::condition::{open_apps, Observer};
use crate::dictation::title;
use crate::language::LanguageService;

/// A question from Bolo can be answered for so long.
const ANSWER_TIME: Duration = Duration::from_secs(10 * 60);
/// The language model gets this long to understand a command or to answer.
const MODEL_TIME: Duration = Duration::from_secs(90);
/// How often watched apps are looked at. …
const LOOK: Duration = Duration::from_secs(12);
/// … and how long one has to be calm before it counts as done.
const CALM: Duration = Duration::from_secs(45);
const MOST_WATCHED: usize = 5;
/// An app that is ended gets this long to disappear.
const ENDING: Duration = Duration::from_secs(5);
/// The first pause before a lost connection is tried again, and the longest one.
const PAUSES: (Duration, Duration) = (Duration::from_secs(1), Duration::from_secs(60));
/// More messages than this in five minutes are not from a person.
const MOST_LETTERS: usize = 40;

const HELP: &str = "This is what I can do:\n\
\u{2022} tell you how things are: \u{201c}update\u{201d}, \u{201c}what is open\u{201d}, \u{201c}is Blender still running\u{201d}\n\
\u{2022} tell you later: \u{201c}tell me when Blender is done\u{201d}\n\
\u{2022} close a program, after asking you: \u{201c}close Blender\u{201d}\n\
\u{2022} open an app, a folder or a page, or search: \u{201c}open Chrome\u{201d}\n\
\u{2022} answer a short question, with the small language model on your computer\n\
Roman Urdu works too.";
const NOT_HERE: &str =
    "I only write when you sit at the computer: from here nobody sees where the cursor is. I can open, \
                        close and search, and tell you how things are.";
/// Said when a question to close something is open.
const AGREED: &[&str] = &[
    "close it",
    "yes close it",
    "end it",
    "yes end it",
    "close it anyway",
    "end it anyway",
    "close anyway",
    "band kar do",
    "band karo",
    "haan band kar do",
    "haan band karo",
];
const GREETINGS: &[&str] = &[
    "hi",
    "hello",
    "hey",
    "salam",
    "salaam",
    "aoa",
    "assalam o alaikum",
    "assalamualaikum",
    "bolo",
    "hi bolo",
    "hello bolo",
    "hey bolo",
    "test",
    "start",
    "/start",
];

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ---- What a message means ----------------------------------------------------

/// What happens if the user says yes.
enum Wish {
    Plan(Plan),
    /// The app asks something on the screen, where nobody is.
    End(String),
}

struct Pending {
    code: String,
    wish: Wish,
    asked: Instant,
}

/// An app that the user wants to hear of when it is done.
struct Watch {
    channel: Channel,
    name: String,
    executable: String,
    was_busy: bool,
    calm_since: Option<Instant>,
}

type AskModel = Box<dyn Fn(&str) -> Result<Plan, String> + Send>;
type Talk = Box<dyn Fn(&str, &str) -> Result<String, String> + Send>;

struct Butler {
    desktop: Arc<dyn Desktop>,
    config: Arc<RwLock<Config>>,
    own_work: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
    /// Turns a command into steps, if no rule understands it.
    plan: AskModel,
    /// Answers a question, with what is known about the computer.
    talk: Talk,
    pending: Option<Pending>,
    watches: Vec<Watch>,
}

impl Butler {
    fn answer(&mut self, channel: Channel, said: &str) -> Reply {
        let said = said.trim();
        if let Some(reply) = self.settle(said) {
            return reply;
        }
        let plain = said
            .to_lowercase()
            .trim_matches(|sign: char| !sign.is_alphanumeric() && sign != '/')
            .to_owned();
        if GREETINGS.contains(&plain.as_str()) {
            return Reply::text(format!(
                "Hello! This is Bolo on {}. {HELP}",
                hardware::computer_name()
            ));
        }
        if commands::asks_for_help(said) {
            return Reply::text(HELP);
        }
        let front = self.desktop.foreground_app();
        if let Some(inquiry) = commands::inquiry(said) {
            return Reply::text(self.inform(channel, &inquiry, front.as_ref()));
        }
        let is_question = commands::is_question(said);
        let mut is_talk = false;
        let planned = decide(self.desktop.as_ref(), front.as_ref(), said, || {
            if is_question {
                is_talk = true;
                return Ok(Plan::default());
            }
            (self.plan)(said)
        });
        if is_talk {
            return Reply::text(self.converse(said, front.as_ref()));
        }
        match planned {
            Err(problem) => Reply::text(problem),
            Ok(Plan {
                answer: Some(answer), ..
            }) => Reply::text(answer),
            Ok(plan) if plan.steps.is_empty() => Reply::text(format!(
                "{} Send \u{201c}help\u{201d} to see what I can do.",
                plan.refusal.unwrap_or_default()
            )),
            Ok(plan) if plan.steps.iter().any(|step| matches!(step, Step::Write { .. })) => {
                Reply::text(NOT_HERE)
            }
            Ok(plan) if assistant::asks_first(&plan, false) => self.ask(Wish::Plan(plan)),
            Ok(plan) => self.carry_out(&plan),
        }
    }

    /// A yes or no to the question that is open.
    fn settle(&mut self, said: &str) -> Option<Reply> {
        // The buttons send the number of their question along.
        let (word, code) = match said.rsplit_once(' ') {
            Some((word, code)) if code.len() == 4 && code.bytes().all(|digit| digit.is_ascii_digit()) => {
                (word, Some(code))
            }
            _ => (said, None),
        };
        let is_open = |pending: &mut Pending| {
            pending.asked.elapsed() < ANSWER_TIME && code.is_none_or(|code| code == pending.code)
        };
        let plain = word.to_lowercase().trim_end_matches(['.', '!']).to_owned();
        let is_agreed = self.pending.is_some() && AGREED.contains(&plain.as_str());
        let yes = if is_agreed { true } else { commands::answer(word)? };
        let Some(pending) = self.pending.take_if(is_open) else {
            return Some(Reply::text(if yes {
                "There is no open question any more. Send the command again."
            } else {
                "All right."
            }));
        };
        Some(match pending.wish {
            _ if !yes => Reply::text("All right, nothing was done."),
            Wish::Plan(plan) => self.carry_out(&plan),
            Wish::End(app) => Reply::text(self.end(&app)),
        })
    }

    fn ask(&mut self, wish: Wish) -> Reply {
        let code = random_digits();
        let (text, yes, no) = match &wish {
            Wish::Plan(plan) => {
                let what = assistant::describe(plan);
                let closes = plan.steps.iter().any(|step| matches!(step, Step::CloseApp { .. }));
                let mut text = format!("{}?", what.trim_end_matches('.'));
                if !plan.doubts.is_empty() {
                    text = format!("{text}\n{}", plan.doubts.join(" "));
                }
                let (yes, no) = if closes {
                    ("Close it", "Leave it open")
                } else {
                    ("Yes", "No")
                };
                (text, yes, no)
            }
            Wish::End(app) => (
                format!(
                    "{app} is still open. It probably asks whether to save your work, and nobody is there to answer. \
                     Should I end it anyway? What is not saved is then lost."
                ),
                "End it without saving",
                "Leave it open",
            ),
        };
        self.pending = Some(Pending {
            code: code.clone(),
            wish,
            asked: Instant::now(),
        });
        Reply {
            text,
            question: Some(Question {
                code,
                yes: yes.into(),
                no: no.into(),
            }),
        }
    }

    fn carry_out(&mut self, plan: &Plan) -> Reply {
        let config = self
            .config
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let hand = Hand {
            desktop: self.desktop.as_ref(),
            config: &config,
            report: &|_| {},
            is_stopped: &|| false,
            is_awaited: &|| true,
        };
        let result = hand.carry_out(plan);
        let is_still_open = |step: &Step| match step {
            Step::CloseApp { app, window } => self
                .windows_of(app)
                .iter()
                .any(|left| window.is_none_or(|window| window == left.window)),
            _ => false,
        };
        match result {
            Ok(_) => Reply::text(done(plan)),
            Err(problem) => match plan.steps.iter().find(|step| is_still_open(step)) {
                Some(Step::CloseApp { app, .. }) => self.ask(Wish::End(app.clone())),
                _ => Reply::text(problem),
            },
        }
    }

    fn windows_of(&self, app: &str) -> Vec<AppInfo> {
        let mut windows = self.desktop.windows();
        windows.retain(|window| {
            let is_bolo = window.is_bolo || window.executable.eq_ignore_ascii_case("bolo.exe");
            !is_bolo
                && !assistant::is_part_of_windows(&window.executable, &window.title)
                && assistant::is_own_window(app, &window.executable, &window.title)
        });
        windows
    }

    fn end(&self, app: &str) -> String {
        for window in self.windows_of(app) {
            // The first one may take the others along.
            if let Err(problem) = self.desktop.end(&window) {
                if self.windows_of(app).is_empty() {
                    break;
                }
                return problem.to_string();
            }
        }
        let begun = Instant::now();
        while begun.elapsed() < ENDING {
            if self.windows_of(app).is_empty() {
                return format!("{app} was ended.");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        format!("{app} is still there. Windows did not end it.")
    }

    fn inform(&mut self, channel: Channel, inquiry: &Inquiry, front: Option<&AppInfo>) -> String {
        let own_work = Arc::clone(&self.own_work);
        let observer = Observer {
            desktop: self.desktop.as_ref(),
            front,
            own_work: &*own_work,
        };
        let Inquiry::Watch(name) = inquiry else {
            return observer.answer(inquiry).unwrap_or_default();
        };
        let load = hardware::load(Duration::from_millis(700));
        let Some(app) = observer.find(name, load.as_ref()) else {
            return if name == THIS {
                "No app is open that I could watch.".into()
            } else {
                format!(
                    "{} is not open.",
                    crate::condition::known_name(self.desktop.as_ref(), name)
                )
            };
        };
        if self.watches.len() >= MOST_WATCHED {
            return "I am watching enough already.".into();
        }
        let is_busy = load.as_ref().is_some_and(|load| is_busy(load, &app.executable));
        self.watches.retain(|watch| watch.executable != app.executable);
        let answer = if is_busy {
            format!("{} is at work. I will tell you when it is done.", app.name)
        } else {
            format!(
                "{} has nothing to do right now. I will tell you when it has worked and is done, or when it closes.",
                app.name
            )
        };
        self.watches.push(Watch {
            channel,
            name: app.name,
            executable: app.executable,
            was_busy: is_busy,
            calm_since: None,
        });
        answer
    }

    /// Look at the apps that are watched. Returns what there is to say.
    fn look_after(&mut self, load: Option<&Load>, now: Instant) -> Vec<(Channel, String)> {
        if self.watches.is_empty() {
            return Vec::new();
        }
        let open = open_apps(self.desktop.as_ref());
        let mut news = Vec::new();
        self.watches.retain_mut(|watch| {
            let is_open = open
                .iter()
                .any(|app| app.executable.eq_ignore_ascii_case(&watch.executable));
            if !is_open {
                news.push((watch.channel, format!("{} is closed.", watch.name)));
                return false;
            }
            let Some(load) = load else {
                return true;
            };
            if is_busy(load, &watch.executable) {
                watch.was_busy = true;
                watch.calm_since = None;
            } else if watch.was_busy {
                let since = *watch.calm_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= CALM {
                    news.push((
                        watch.channel,
                        format!(
                            "{} looks finished: it has had nothing to do for a while.",
                            watch.name
                        ),
                    ));
                    return false;
                }
            }
            true
        });
        news
    }

    fn converse(&self, question: &str, front: Option<&AppInfo>) -> String {
        let observer = Observer {
            desktop: self.desktop.as_ref(),
            front,
            own_work: &*self.own_work,
        };
        let mut facts = observer.answer(&Inquiry::Status).unwrap_or_default();
        for clock in ["what time is it", "what is the date today"] {
            let answer = commands::plan(clock, &[]).and_then(|plan| plan.answer);
            facts.push('\n');
            facts += &answer.unwrap_or_default();
        }
        match (self.talk)(question, &facts) {
            Ok(answer) => {
                format!("{answer}\n(From the small model on your computer, so check what matters.)")
            }
            Err(problem) => problem,
        }
    }
}

/// Whether a program keeps half a processor busy. A picture that is calculated on the
/// graphics card needs one as well.
fn is_busy(load: &Load, executable: &str) -> bool {
    let one = 100.0 / load.processors.max(1) as f32;
    load.of(executable)
        .is_some_and(|usage| usage.processor >= one / 2.0)
}

/// What has just happened, in the past tense.
fn done(plan: &Plan) -> String {
    let parts: Vec<String> = plan
        .steps
        .iter()
        .map(|step| match step {
            Step::OpenApp { app } => format!("{app} is open."),
            Step::OpenFolder { folder } => format!("The {} folder is open.", folder.name()),
            Step::OpenWebsite { url } => format!("{} is open in your browser.", assistant::host(url)),
            Step::SearchWeb { query } => {
                format!("The search for \u{201c}{query}\u{201d} is open in your browser.")
            }
            Step::CloseApp { app, .. } => format!("{app} is closed."),
            Step::Write { .. } => String::new(),
        })
        .collect();
    parts.join(" ")
}

// ---- The connections ---------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    Ntfy,
    Discord,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LineStatus {
    #[default]
    Off,
    Connecting,
    Connected,
    Trouble {
        message: String,
        /// Bolo tries again by itself.
        tries_again: bool,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PhoneStatus {
    pub ntfy: LineStatus,
    pub discord: LineStatus,
}

/// What the app may want to know.
pub enum PhoneUpdate {
    Status(PhoneStatus),
    /// The user wrote this.
    Heard(String),
}

enum Message {
    Letter(Channel, Letter),
    /// Something to say without being asked.
    Tell(String),
    Quit,
}

struct Running {
    line: Arc<dyn Line>,
    /// What it was made of. If that changes, there has to be a new one.
    made_of: String,
    is_over: Arc<AtomicBool>,
}

#[derive(Default)]
struct Lines {
    ntfy: Option<Running>,
    discord: Option<Running>,
}

impl Lines {
    fn of(&mut self, channel: Channel) -> &mut Option<Running> {
        match channel {
            Channel::Ntfy => &mut self.ntfy,
            Channel::Discord => &mut self.discord,
        }
    }
}

type Observe = Box<dyn Fn(PhoneUpdate) + Send + Sync>;

struct Shared {
    paths: Paths,
    desktop: Arc<dyn Desktop>,
    history: Arc<Mutex<History>>,
    config: Arc<RwLock<Config>>,
    secrets: Mutex<Secrets>,
    lines: Mutex<Lines>,
    status: Mutex<PhoneStatus>,
    observe: Observe,
    inbox: Mutex<Sender<Message>>,
}

/// Handle to the connections and to the thread that answers.
#[derive(Clone)]
pub struct PhoneService {
    shared: Arc<Shared>,
}

pub struct PhoneServices {
    pub paths: Paths,
    pub desktop: Arc<dyn Desktop>,
    pub config: Arc<RwLock<Config>>,
    pub language: LanguageService,
    pub history: Arc<Mutex<History>>,
    /// What Bolo is working on, in whole sentences.
    pub own_work: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
}

impl PhoneService {
    /// Nothing is connected before [`Self::configure`].
    pub fn new(services: PhoneServices, observe: impl Fn(PhoneUpdate) + Send + Sync + 'static) -> Self {
        let (inbox, letters) = mpsc::channel();
        let secrets = Secrets::load(&services.paths, |content| services.desktop.unprotect(content));
        let shared = Arc::new(Shared {
            paths: services.paths,
            desktop: Arc::clone(&services.desktop),
            history: services.history,
            config: Arc::clone(&services.config),
            secrets: Mutex::new(secrets),
            lines: Mutex::default(),
            status: Mutex::default(),
            observe: Box::new(observe),
            inbox: Mutex::new(inbox),
        });
        let (planner, talker) = (services.language.clone(), services.language);
        let butler = Butler {
            desktop: services.desktop,
            config: services.config,
            own_work: services.own_work,
            plan: Box::new(move |said| {
                planner.prepare(assistant::preamble());
                let _hold = planner.hold(true);
                let client = planner.client(MODEL_TIME).map_err(|problem| {
                    format!("I did not understand that, and the language model does not help: {problem}.")
                })?;
                assistant::plan(&client, said, MODEL_TIME)
            }),
            talk: Box::new(move |question, facts| {
                let _hold = talker.hold(true);
                let client = talker
                    .start(MODEL_TIME)
                    .map_err(|problem| format!("I cannot answer that right now: {problem}."))?;
                phone::answer(&client, question, facts, MODEL_TIME)
            }),
            pending: None,
            watches: Vec::new(),
        };
        let worker = Arc::clone(&shared);
        let _ = std::thread::Builder::new()
            .name("bolo-phone".into())
            .spawn(move || worker.serve(butler, &letters));
        Self { shared }
    }

    pub fn status(&self) -> PhoneStatus {
        lock(&self.shared.status).clone()
    }

    /// Whether anything is to be connected with these settings.
    pub fn is_wanted(&self, config: &PhoneConfig) -> bool {
        config.ntfy || (config.discord && !lock(&self.shared.secrets).discord_token.is_empty())
    }

    /// Connect and disconnect what the settings say.
    pub fn configure(&self, config: &PhoneConfig) {
        if config.ntfy && lock(&self.shared.secrets).ntfy_topic.is_empty() {
            let _ = self.renew_topic();
        }
        let secrets = lock(&self.shared.secrets).clone();
        let ntfy = config.ntfy.then(|| {
            let made_of = format!(
                "{} {} {}",
                config.ntfy_server, secrets.ntfy_topic, secrets.ntfy_token
            );
            let line = Ntfy::new(&config.ntfy_server, &secrets.ntfy_topic, &secrets.ntfy_token);
            (made_of, line.map(|line| Arc::new(line) as Arc<dyn Line>))
        });
        let is_connected = config.discord && !secrets.discord_token.is_empty();
        let discord = is_connected.then(|| {
            let line = Discord::new(&secrets.discord_token, &secrets.discord_owner);
            (secrets.discord_token.clone(), Ok(Arc::new(line) as Arc<dyn Line>))
        });
        self.set_line(Channel::Ntfy, ntfy);
        self.set_line(Channel::Discord, discord);
    }

    fn set_line(&self, channel: Channel, wanted: Option<(String, Result<Arc<dyn Line>, String>)>) {
        let mut lines = lock(&self.shared.lines);
        let place = lines.of(channel);
        let is_same = match (&place, &wanted) {
            (Some(running), Some((made_of, _))) => running.made_of == *made_of,
            (None, None) => true,
            _ => false,
        };
        if is_same {
            return;
        }
        if let Some(old) = place.take() {
            old.is_over.store(true, Ordering::SeqCst);
        }
        let (made_of, line) = match wanted {
            None => return self.shared.set_status(channel, LineStatus::Off),
            Some((_, Err(message))) => {
                let trouble = LineStatus::Trouble {
                    message,
                    tries_again: false,
                };
                return self.shared.set_status(channel, trouble);
            }
            Some((made_of, Ok(line))) => (made_of, line),
        };
        let is_over = Arc::new(AtomicBool::new(false));
        *place = Some(Running {
            line: Arc::clone(&line),
            made_of,
            is_over: Arc::clone(&is_over),
        });
        self.shared.set_status(channel, LineStatus::Connecting);
        let shared = Arc::clone(&self.shared);
        let _ = std::thread::Builder::new()
            .name("bolo-line".into())
            .spawn(move || shared.listen(channel, line.as_ref(), &is_over));
    }

    /// The topic of ntfy, as a page and as a link for the app.
    pub fn ntfy_links(&self, server: &str) -> Option<(String, String)> {
        let secrets = lock(&self.shared.secrets);
        let ntfy = Ntfy::new(server, &secrets.ntfy_topic, "").ok()?;
        Some((ntfy.page(), ntfy.app_link()))
    }

    /// Whoever knew the old name of the topic is shut out.
    pub fn renew_topic(&self) -> Result<(), String> {
        self.shared.change(|secrets| {
            secrets.ntfy_topic = random_name();
            secrets.ntfy_heard = phone::Heard::default();
        })
    }

    pub fn set_ntfy_token(&self, token: &str) -> Result<(), String> {
        self.shared
            .change(|secrets| token.trim().clone_into(&mut secrets.ntfy_token))
    }

    pub fn has_ntfy_token(&self) -> bool {
        !lock(&self.shared.secrets).ntfy_token.is_empty()
    }

    pub fn knows_discord(&self) -> bool {
        !lock(&self.shared.secrets).discord_token.is_empty()
    }

    /// Check the token of a bot and remember to whom it belongs. The network has to be
    /// open for that.
    pub fn meet_discord(&self, token: &str) -> Result<Account, String> {
        let account = Discord::new(token, "").look_up()?;
        self.shared.change(|secrets| {
            token
                .trim()
                .trim_start_matches("Bot ")
                .clone_into(&mut secrets.discord_token);
            secrets.discord_owner.clone_from(&account.owner);
            secrets.discord_heard = phone::Heard::default();
        })?;
        Ok(account)
    }

    pub fn forget_discord(&self) -> Result<(), String> {
        self.shared.change(|secrets| {
            secrets.discord_token.clear();
            secrets.discord_owner.clear();
            secrets.discord_heard = phone::Heard::default();
        })
    }

    /// Say hello, so that the user sees on the phone that it works.
    pub fn greet(&self, channel: Channel) -> Result<(), String> {
        let line = lock(&self.shared.lines)
            .of(channel)
            .as_ref()
            .map(|running| Arc::clone(&running.line))
            .ok_or("This is not connected.")?;
        line.send(&Reply::text(format!(
            "Hello! This is Bolo on {}. Write to me here, for example \u{201c}update\u{201d} or \u{201c}what is \
             open\u{201d}. Send \u{201c}help\u{201d} to see what I can do.",
            hardware::computer_name()
        )))
    }

    /// Tell the user something without being asked, wherever they are connected.
    pub fn tell(&self, text: impl Into<String>) {
        let _ = lock(&self.shared.inbox).send(Message::Tell(text.into()));
    }

    pub fn shutdown(&self) {
        let mut lines = lock(&self.shared.lines);
        for channel in [Channel::Ntfy, Channel::Discord] {
            if let Some(running) = lines.of(channel).take() {
                running.is_over.store(true, Ordering::SeqCst);
            }
        }
        let _ = lock(&self.shared.inbox).send(Message::Quit);
    }
}

impl Shared {
    fn change(&self, change: impl FnOnce(&mut Secrets)) -> Result<(), String> {
        let mut secrets = lock(&self.secrets);
        change(&mut secrets);
        secrets
            .save(&self.paths, |text| self.desktop.protect(text))
            .map_err(|problem| format!("This could not be saved: {problem}."))
    }

    fn set_status(&self, channel: Channel, status: LineStatus) {
        let whole = {
            let mut whole = lock(&self.status);
            let place = match channel {
                Channel::Ntfy => &mut whole.ntfy,
                Channel::Discord => &mut whole.discord,
            };
            if *place == status {
                return;
            }
            *place = status;
            whole.clone()
        };
        (self.observe)(PhoneUpdate::Status(whole));
    }

    fn heard_until(&self, channel: Channel) -> Option<u64> {
        let secrets = lock(&self.secrets);
        let heard = match channel {
            Channel::Ntfy => &secrets.ntfy_heard,
            Channel::Discord => &secrets.discord_heard,
        };
        // Whatever was in a topic before Bolo knew it was not meant for Bolo.
        (heard.until_ms > 0).then_some(heard.until_ms)
    }

    /// Keep a line open until it is not wanted any more.
    fn listen(&self, channel: Channel, line: &dyn Line, is_over: &AtomicBool) {
        let is_over = || is_over.load(Ordering::SeqCst);
        let (first, longest) = PAUSES;
        let mut pause = first;
        let mut failures = 0;
        while !is_over() {
            let mut is_connected = false;
            let mut hear = |event| match event {
                Event::Connected => {
                    is_connected = true;
                    self.set_status(channel, LineStatus::Connected);
                }
                Event::Letter(letter) => {
                    let _ = lock(&self.inbox).send(Message::Letter(channel, letter));
                }
            };
            let result = line.listen(self.heard_until(channel), &mut hear, &is_over);
            if is_over() {
                return;
            }
            if is_connected {
                (pause, failures) = (first, 0);
            }
            match result {
                Ok(()) => return,
                Err(Trouble::Final(message)) => {
                    let trouble = LineStatus::Trouble {
                        message,
                        tries_again: false,
                    };
                    self.set_status(channel, trouble);
                    return;
                }
                Err(Trouble::Passing(message)) => {
                    failures += 1;
                    // Short breaks are normal, and nobody has to know.
                    self.set_status(
                        channel,
                        if failures > 1 {
                            LineStatus::Trouble {
                                message,
                                tries_again: true,
                            }
                        } else {
                            LineStatus::Connecting
                        },
                    );
                }
            }
            let until = Instant::now() + pause;
            while Instant::now() < until && !is_over() {
                std::thread::sleep(Duration::from_millis(100));
            }
            pause = (pause * 2).min(longest);
        }
    }

    /// The thread that answers, one message after the other.
    fn serve(&self, mut butler: Butler, letters: &Receiver<Message>) {
        let mut looked = Instant::now();
        let mut recent: Vec<Instant> = Vec::new();
        loop {
            match letters.recv_timeout(Duration::from_secs(2)) {
                Ok(Message::Quit) | Err(RecvTimeoutError::Disconnected) => return,
                Ok(Message::Tell(text)) => {
                    for channel in [Channel::Ntfy, Channel::Discord] {
                        self.send(channel, &Reply::text(text.clone()));
                    }
                }
                Ok(Message::Letter(channel, letter)) => {
                    recent.retain(|when| when.elapsed() < Duration::from_secs(300));
                    if self.is_new(channel, &letter) && recent.len() < MOST_LETTERS {
                        recent.push(Instant::now());
                        self.reply_to(&mut butler, channel, &letter);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            if !butler.watches.is_empty() && looked.elapsed() >= LOOK {
                let load = hardware::load(Duration::from_millis(700));
                looked = Instant::now();
                for (channel, news) in butler.look_after(load.as_ref(), looked) {
                    self.send(channel, &Reply::text(news));
                }
            }
        }
    }

    fn is_new(&self, channel: Channel, letter: &Letter) -> bool {
        let mut is_new = false;
        let _ = self.change(|secrets| {
            let heard = match channel {
                Channel::Ntfy => &mut secrets.ntfy_heard,
                Channel::Discord => &mut secrets.discord_heard,
            };
            is_new = heard.is_new(&letter.id, letter.sent_ms);
        });
        is_new
    }

    fn reply_to(&self, butler: &mut Butler, channel: Channel, letter: &Letter) {
        let said = letter.text.trim();
        let reply = if letter.is_late {
            Reply::text(format!(
                "Your computer could not be reached when you wrote \u{201c}{}\u{201d}. Send it again if you still want \
                 it.",
                title(said)
            ))
        } else {
            (self.observe)(PhoneUpdate::Heard(said.to_owned()));
            if let Some(running) = lock(&self.lines).of(channel) {
                let line = Arc::clone(&running.line);
                std::thread::spawn(move || line.show_that_it_works());
            }
            butler.answer(channel, said)
        };
        self.note(said, &reply.text);
        self.send(channel, &reply);
    }

    /// Everything that came from afar can be read in the history.
    fn note(&self, said: &str, answered: &str) {
        let config = self
            .config
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !config.history.enabled {
            return;
        }
        let mut entry = Entry::new(EntryKind::Dictation);
        entry.mode = "Phone".into();
        entry.title = title(said);
        entry.raw_text = said.to_owned();
        entry.final_text = said.to_owned();
        entry.notice = answered.to_owned();
        let _ = lock(&self.history).add(&entry, &[]);
    }

    fn send(&self, channel: Channel, reply: &Reply) {
        let Some(line) = lock(&self.lines)
            .of(channel)
            .as_ref()
            .map(|running| Arc::clone(&running.line))
        else {
            return;
        };
        for attempt in 1..=3u32 {
            match line.send(reply) {
                Ok(()) => return,
                Err(_) if attempt < 3 => std::thread::sleep(Duration::from_secs(2) * attempt),
                Err(problem) => {
                    let trouble = LineStatus::Trouble {
                        message: problem,
                        tries_again: true,
                    };
                    self.set_status(channel, trouble);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bolo_core::hardware::Usage;
    use bolo_platform::{Connection, InsertOptions, InstalledApp, Permission};

    /// A computer on which nothing real happens.
    #[derive(Default)]
    struct Desk {
        windows: Mutex<Vec<AppInfo>>,
        /// They ask whether to save, and nobody answers.
        asks_to_save: bool,
        done: Mutex<Vec<String>>,
    }

    fn window(number: isize, executable: &str, title: &str) -> AppInfo {
        AppInfo {
            window: number,
            executable: executable.into(),
            title: title.into(),
            ..AppInfo::default()
        }
    }

    impl Desk {
        fn at_work() -> Self {
            Self {
                windows: Mutex::new(vec![
                    window(1, "blender.exe", "* The Small Gate - Blender 5.3.1"),
                    window(2, "chrome.exe", "News - Google Chrome"),
                ]),
                ..Self::default()
            }
        }

        fn note(&self, what: String) {
            lock(&self.done).push(what);
        }

        fn remove(&self, window: &AppInfo) {
            lock(&self.windows).retain(|other| other.window != window.window);
        }
    }

    impl Desktop for Desk {
        fn foreground_app(&self) -> Option<AppInfo> {
            lock(&self.windows).first().cloned()
        }
        fn windows(&self) -> Vec<AppInfo> {
            lock(&self.windows).clone()
        }
        fn close(&self, window: &AppInfo) -> bolo_platform::Result<()> {
            self.note(format!("close {}", window.executable));
            if !self.asks_to_save {
                self.remove(window);
            }
            Ok(())
        }
        fn end(&self, window: &AppInfo) -> bolo_platform::Result<()> {
            self.note(format!("end {}", window.executable));
            self.remove(window);
            Ok(())
        }
        fn launch(&self, app: &InstalledApp, _for_text: bool) -> bolo_platform::Result<()> {
            self.note(format!("launch {}", app.name));
            Ok(())
        }
        fn open_page(&self, address: &str) {
            self.note(format!("page {address}"));
        }
        fn insert(&self, text: &str, _options: &InsertOptions) -> bolo_platform::Result<()> {
            self.note(format!("insert {text}"));
            Ok(())
        }
        fn selected_text(&self) -> bolo_platform::Result<Option<String>> {
            Ok(None)
        }
        fn clipboard_text(&self) -> Option<String> {
            None
        }
        fn copy(&self, _text: &str) -> bolo_platform::Result<()> {
            Ok(())
        }
        fn installed_apps(&self) -> Vec<InstalledApp> {
            ["Blender 5.3", "Google Chrome", "WhatsApp", "Notepad"]
                .map(|name| InstalledApp {
                    name: name.into(),
                    id: name.into(),
                })
                .to_vec()
        }
        fn permissions(&self) -> Vec<Permission> {
            Vec::new()
        }
        fn open_permission_settings(&self, _id: &str) {}
        fn adopt(&self, _process_id: u32) {}
        fn set_start_with_system(&self, _enabled: bool) -> bolo_platform::Result<()> {
            Ok(())
        }
        fn reveal(&self, _path: &std::path::Path) {}
        fn connections(&self) -> Option<Vec<Connection>> {
            None
        }
    }

    fn butler(desk: &Arc<Desk>) -> Butler {
        Butler {
            desktop: Arc::clone(desk) as Arc<dyn Desktop>,
            config: Arc::default(),
            own_work: Arc::new(Vec::new),
            plan: Box::new(|_| {
                Ok(Plan {
                    refusal: Some("Bolo cannot do that.".into()),
                    ..Plan::default()
                })
            }),
            talk: Box::new(|question, facts| {
                assert!(facts.contains("Blender") && facts.contains("It is "), "{facts}");
                Ok(format!("You asked: {question}"))
            }),
            pending: None,
            watches: Vec::new(),
        }
    }

    fn done_on(desk: &Desk) -> Vec<String> {
        lock(&desk.done).clone()
    }

    #[test]
    fn a_program_is_closed_only_after_a_yes() {
        let desk = Arc::new(Desk::at_work());
        let mut butler = butler(&desk);
        let asked = butler.answer(Channel::Ntfy, "close blender");
        assert_eq!(
            asked.text,
            "Close Blender 5.3?\n\u{201c}The Small Gate\u{201d} has unsaved changes!"
        );
        let question = asked.question.unwrap();
        assert!(done_on(&desk).is_empty());
        // The button of an older question is no answer to this one.
        let code = if question.code == "1111" { "2222" } else { "1111" };
        let old = butler.answer(Channel::Ntfy, &format!("yes {code}"));
        assert!(old.text.contains("no open question"), "{}", old.text);
        assert!(done_on(&desk).is_empty());
        let answer = butler.answer(Channel::Ntfy, &format!("yes {}", question.code));
        assert_eq!(answer.text, "Blender 5.3 is closed.");
        assert_eq!(done_on(&desk), ["close blender.exe"]);
        // And not twice.
        let again = butler.answer(Channel::Ntfy, "yes");
        assert!(again.text.contains("no open question"));
    }

    #[test]
    fn a_no_leaves_everything_as_it_is() {
        let desk = Arc::new(Desk::at_work());
        let mut butler = butler(&desk);
        for no in ["no", "nahi", "cancel"] {
            butler.answer(Channel::Discord, "chrome band karo");
            let answer = butler.answer(Channel::Discord, no);
            assert_eq!(answer.text, "All right, nothing was done.");
        }
        assert!(done_on(&desk).is_empty());
    }

    #[test]
    fn unsaved_work_is_lost_only_after_a_second_yes() {
        let desk = Arc::new(Desk {
            asks_to_save: true,
            ..Desk::at_work()
        });
        let mut butler = butler(&desk);
        butler.answer(Channel::Ntfy, "stop this program");
        let second = butler.answer(Channel::Ntfy, "close it");
        assert!(
            second.text.contains("still open") && second.text.contains("lost"),
            "{}",
            second.text
        );
        assert_eq!(second.question.as_ref().unwrap().yes, "End it without saving");
        assert_eq!(done_on(&desk), ["close blender.exe"]);
        let answer = butler.answer(Channel::Ntfy, "haan");
        assert_eq!(answer.text, "Blender 5.3.1 was ended.");
        assert_eq!(done_on(&desk).last().unwrap(), "end blender.exe");
    }

    #[test]
    fn nothing_is_typed_from_afar() {
        let desk = Arc::new(Desk::at_work());
        let mut butler = butler(&desk);
        for said in ["type hello", "notepad kholo aur likho ke main aa raha hoon"] {
            assert_eq!(butler.answer(Channel::Ntfy, said).text, NOT_HERE);
        }
        assert!(done_on(&desk).is_empty());
    }

    #[test]
    fn questions_are_answered_and_not_searched_for() {
        let desk = Arc::new(Desk::at_work());
        let mut butler = butler(&desk);
        let answer = butler.answer(Channel::Ntfy, "what is the capital of France?");
        assert!(
            answer.text.starts_with("You asked: what is the capital"),
            "{}",
            answer.text
        );
        assert!(answer.text.contains("small model"));
        assert!(butler
            .answer(Channel::Ntfy, "what time is it?")
            .text
            .starts_with("It is "));
        assert!(butler.answer(Channel::Ntfy, "help").text.contains("Roman Urdu"));
        assert!(butler.answer(Channel::Ntfy, "Hello").text.starts_with("Hello!"));
        let unknown = butler.answer(Channel::Ntfy, "make me a sandwich");
        assert!(unknown.text.contains("help"), "{}", unknown.text);
        // A search is one.
        let search = butler.answer(Channel::Ntfy, "search for flights to dubai");
        assert!(search.text.contains("open in your browser"), "{}", search.text);
        assert_eq!(done_on(&desk).len(), 1);
    }

    #[test]
    fn an_app_that_was_busy_and_is_calm_is_done() {
        let desk = Arc::new(Desk::at_work());
        let mut butler = butler(&desk);
        butler.watches.push(Watch {
            channel: Channel::Discord,
            name: "Blender 5.3.1".into(),
            executable: "blender.exe".into(),
            was_busy: false,
            calm_since: None,
        });
        let load = |processor: f32| Load {
            processors: 16,
            programs: vec![Usage {
                executable: "blender.exe".into(),
                processor,
                memory: 1,
            }],
            ..Load::default()
        };
        let begun = Instant::now();
        let at = |seconds: u64| begun + Duration::from_secs(seconds);
        assert!(
            butler.look_after(Some(&load(0.1)), at(0)).is_empty(),
            "it has not begun"
        );
        assert!(butler.look_after(Some(&load(55.0)), at(12)).is_empty());
        assert!(
            butler.look_after(Some(&load(0.1)), at(24)).is_empty(),
            "a short break"
        );
        assert!(butler.look_after(Some(&load(40.0)), at(36)).is_empty());
        assert!(butler.look_after(Some(&load(0.1)), at(48)).is_empty());
        let news = butler.look_after(Some(&load(0.1)), at(100));
        assert_eq!(news.len(), 1);
        assert_eq!(news[0].0, Channel::Discord);
        assert!(news[0].1.contains("looks finished"), "{}", news[0].1);
        assert!(butler.watches.is_empty());

        butler.watches.push(Watch {
            channel: Channel::Ntfy,
            name: "Google Chrome".into(),
            executable: "chrome.exe".into(),
            was_busy: false,
            calm_since: None,
        });
        lock(&desk.windows).retain(|window| window.executable != "chrome.exe");
        let news = butler.look_after(None, at(200));
        assert_eq!(news, [(Channel::Ntfy, "Google Chrome is closed.".to_owned())]);
    }

    /// A line on which one letter comes, and that breaks once.
    struct Pretend {
        attempts: Mutex<u32>,
        sent: Mutex<Vec<Reply>>,
    }

    impl Line for Pretend {
        fn listen(
            &self,
            _since: Option<u64>,
            hear: &mut dyn FnMut(Event),
            is_over: &dyn Fn() -> bool,
        ) -> Result<(), Trouble> {
            let attempt = {
                let mut attempts = lock(&self.attempts);
                *attempts += 1;
                *attempts
            };
            hear(Event::Connected);
            let letter = |id: &str, text: &str, is_late: bool| {
                Event::Letter(Letter {
                    id: id.into(),
                    text: text.into(),
                    sent_ms: 5_000,
                    is_late,
                })
            };
            // After the break the first one comes again.
            hear(letter("a", "what time is it", false));
            if attempt == 1 {
                return Err(Trouble::Passing("The connection was lost.".into()));
            }
            hear(letter("b", "close chrome", true));
            while !is_over() {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(())
        }

        fn send(&self, reply: &Reply) -> Result<(), String> {
            lock(&self.sent).push(reply.clone());
            Ok(())
        }
    }

    #[test]
    fn a_letter_is_answered_once_and_a_late_one_not_carried_out() {
        let folder = std::env::temp_dir().join(format!("bolo-phone-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let desk = Arc::new(Desk::at_work());
        let (inbox, letters) = mpsc::channel();
        let shared = Arc::new(Shared {
            paths: Paths::at(&folder),
            desktop: Arc::clone(&desk) as Arc<dyn Desktop>,
            history: Arc::new(Mutex::new(History::in_memory().unwrap())),
            config: Arc::default(),
            secrets: Mutex::default(),
            lines: Mutex::default(),
            status: Mutex::default(),
            observe: Box::new(|_| {}),
            inbox: Mutex::new(inbox),
        });
        let butler = butler(&desk);
        let worker = Arc::clone(&shared);
        let answers = std::thread::spawn(move || worker.serve(butler, &letters));
        let service = PhoneService {
            shared: Arc::clone(&shared),
        };
        let line = Arc::new(Pretend {
            attempts: Mutex::new(0),
            sent: Mutex::default(),
        });
        let made: Arc<dyn Line> = Arc::clone(&line) as Arc<dyn Line>;
        service.set_line(Channel::Ntfy, Some(("one".into(), Ok(made))));
        let begun = Instant::now();
        while lock(&line.sent).len() < 2 && begun.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(service.status().ntfy, LineStatus::Connected);
        service.tell("Your file is ready.");
        while lock(&line.sent).len() < 3 && begun.elapsed() < Duration::from_secs(12) {
            std::thread::sleep(Duration::from_millis(20));
        }
        service.shutdown();
        answers.join().unwrap();
        let sent = lock(&line.sent).clone();
        assert_eq!(sent.len(), 3, "{sent:?}");
        assert!(sent[0].text.starts_with("It is "));
        assert!(sent[1].text.contains("could not be reached") && sent[1].text.contains("close chrome"));
        assert_eq!(sent[2].text, "Your file is ready.");
        assert!(done_on(&desk).is_empty(), "nothing was closed");
        let entries = lock(&shared.history).list("", None, 10, 0).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|entry| entry.mode == "Phone"));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
