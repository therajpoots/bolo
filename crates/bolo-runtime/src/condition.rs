//! Says how the computer is doing: which apps are open, what is not saved, and what
//! keeps it busy. For the phone, and for whoever asks the assistant.

use std::time::Duration;

use bolo_core::assistant;
use bolo_core::commands::{Inquiry, THIS};
use bolo_core::hardware::{self, Load};
use bolo_platform::{AppInfo, Desktop};

/// The computer is watched for so long before anything is said about it.
const SPAN: Duration = Duration::from_millis(700);
const GIB: f64 = 1_073_741_824.0;
/// Below this share of the processor, an app has nothing to do.
const IDLE: f32 = 1.0;
/// Shorter breaks are not worth mentioning.
const AWAY: Duration = Duration::from_secs(5 * 60);

/// Their titles say what somebody reads or to whom they write, which is nobody's
/// business, not even when the message only goes to the user's own phone.
const PRIVATE: &[&str] = &[
    "chrome",
    "msedge",
    "firefox",
    "brave",
    "opera",
    "vivaldi",
    "arc",
    "whatsapp",
    "telegram",
    "discord",
    "slack",
    "teams",
    "ms-teams",
    "signal",
    "outlook",
    "olk",
    "thunderbird",
    "skype",
    "zoom",
    "keepass",
    "1password",
    "bitwarden",
];

/// An app with all its windows.
pub struct OpenApp {
    pub name: String,
    pub executable: String,
    pub windows: Vec<AppInfo>,
}

impl OpenApp {
    fn is_private(&self) -> bool {
        let program = self.executable.to_lowercase();
        PRIVATE.iter().any(|name| program.starts_with(name))
    }

    fn is_unsaved(&self) -> bool {
        self.windows
            .iter()
            .any(|window| assistant::has_unsaved_changes(&window.title))
    }

    /// What it shows, as far as that may be said.
    fn documents(&self) -> Vec<String> {
        if self.is_private() {
            return Vec::new();
        }
        let shown = self.windows.iter().filter(|window| window.title.contains(" - "));
        shown
            .map(|window| assistant::document_of(&window.title))
            .collect()
    }

    /// "Blender 5.3.1 (The Small Gate, not saved)"
    fn in_short(&self) -> String {
        let mut remarks = self.documents();
        remarks.truncate(2);
        if remarks.is_empty() && self.windows.len() > 1 {
            remarks.push(format!("{} windows", self.windows.len()));
        }
        if self.is_unsaved() {
            remarks.push("not saved".into());
        }
        if remarks.is_empty() {
            self.name.clone()
        } else {
            format!("{} ({})", self.name, remarks.join(", "))
        }
    }
}

/// The apps with a window, the one in front first. Bolo itself does not count.
pub fn open_apps(desktop: &dyn Desktop) -> Vec<OpenApp> {
    let mut apps: Vec<OpenApp> = Vec::new();
    for window in desktop.windows() {
        let is_bolo = window.is_bolo || window.executable.eq_ignore_ascii_case("bolo.exe");
        if is_bolo || assistant::is_part_of_windows(&window.executable, &window.title) {
            continue;
        }
        // Every Store app has a window of the same program, but its own name.
        let is_shared = window.executable.eq_ignore_ascii_case("applicationframehost.exe");
        let known = apps.iter_mut().find(|app| {
            app.executable.eq_ignore_ascii_case(&window.executable)
                && (!is_shared || app.name == window.title)
        });
        match known {
            Some(app) => app.windows.push(window),
            None => apps.push(OpenApp {
                name: if window.executable.eq_ignore_ascii_case("explorer.exe") {
                    "File Explorer".into()
                } else {
                    assistant::app_of(&window.executable, &window.title)
                },
                executable: window.executable.clone(),
                windows: vec![window],
            }),
        }
    }
    apps
}

pub struct Observer<'a> {
    pub desktop: &'a dyn Desktop,
    /// The window that "this" means.
    pub front: Option<&'a AppInfo>,
    /// What Bolo itself is working on, in whole sentences.
    pub own_work: &'a dyn Fn() -> Vec<String>,
}

impl Observer<'_> {
    /// The answer to a question about the computer. `None` if it is not a question but a
    /// wish to be told later.
    pub fn answer(&self, inquiry: &Inquiry) -> Option<String> {
        self.answer_with(inquiry, &|| hardware::load(SPAN))
    }

    fn answer_with(&self, inquiry: &Inquiry, measure: &dyn Fn() -> Option<Load>) -> Option<String> {
        match inquiry {
            Inquiry::Status => Some(self.status(measure().as_ref())),
            Inquiry::Open => Some(self.open()),
            Inquiry::App(name) => Some(self.app(name, measure().as_ref())),
            Inquiry::Watch(_) => None,
        }
    }

    fn open(&self) -> String {
        let apps = open_apps(self.desktop);
        if apps.is_empty() {
            return "No app is open.".into();
        }
        let names: Vec<String> = apps.iter().map(OpenApp::in_short).collect();
        format!("Open: {}.", names.join(", "))
    }

    fn status(&self, load: Option<&Load>) -> String {
        let mut lines = vec![self.open()];
        let mut facts = Vec::new();
        if let Some(load) = load {
            let busiest = load.programs.first().filter(|first| first.processor >= 5.0);
            let mostly = busiest.map_or(String::new(), |usage| {
                format!(" (mostly {})", self.name_of(&usage.executable))
            });
            facts.push(format!("processor {:.0} %{mostly}", load.processor));
            facts.push(format!(
                "memory {:.0} of {:.0} GB",
                load.memory_used as f64 / GIB,
                load.memory_total as f64 / GIB
            ));
        }
        if let Some(battery) = self.desktop.battery() {
            let cable = if battery.is_plugged_in {
                "plugged in"
            } else {
                "without the cable"
            };
            facts.push(format!("battery {} %, {cable}", battery.percent));
        }
        if !facts.is_empty() {
            lines.push(capitalized(&format!("{}.", facts.join(", "))));
        }
        if let Some(time) = self.desktop.unused_for().filter(|time| *time >= AWAY) {
            lines.push(format!("Nobody has used it for {}.", in_words(time)));
        }
        lines.extend((self.own_work)());
        lines.join("\n")
    }

    /// The name that people know for a program, if it has a window.
    fn name_of(&self, executable: &str) -> String {
        let apps = open_apps(self.desktop);
        let known = apps
            .iter()
            .find(|app| app.executable.eq_ignore_ascii_case(executable));
        known.map_or_else(
            || {
                let name = executable.rsplit_once('.').map_or(executable, |(name, _)| name);
                capitalized(name)
            },
            |app| app.name.clone(),
        )
    }

    fn app(&self, name: &str, load: Option<&Load>) -> String {
        let Some(app) = self.find(name, load) else {
            return if name == THIS {
                "No app is open.".into()
            } else {
                format!("{} is not open.", known_name(self.desktop, name))
            };
        };
        let documents = app.documents();
        let shown = if documents.is_empty() {
            String::new()
        } else {
            format!(": {}", documents.join(", "))
        };
        let mut text = format!("{} is open{shown}.", app.name);
        if app.is_unsaved() {
            text += " It has unsaved changes.";
        }
        if app.windows.iter().any(|window| self.desktop.is_frozen(window)) {
            text += " It does not react at the moment.";
        }
        if let Some(usage) = load.and_then(|load| load.of(&app.executable)) {
            let memory = usage.memory as f64 / GIB;
            text += &if usage.processor < IDLE {
                format!(" It has nothing to do and holds {memory:.1} GB of memory.")
            } else {
                format!(
                    " It takes {:.0} % of the processor and {memory:.1} GB of memory.",
                    usage.processor
                )
            };
        }
        text
    }

    /// The open app with this name. "It" is the one in front, or the one that works most
    /// if nobody sits there.
    pub fn find(&self, name: &str, load: Option<&Load>) -> Option<OpenApp> {
        let mut apps = open_apps(self.desktop);
        let place = if name == THIS {
            let busiest = load.and_then(|load| {
                load.programs
                    .iter()
                    .filter(|usage| usage.processor >= 5.0)
                    .find_map(|usage| position(&apps, &usage.executable))
            });
            let front = self.front.and_then(|front| position(&apps, &front.executable));
            busiest.or(front).or((!apps.is_empty()).then_some(0))?
        } else {
            apps.iter().position(|app| {
                app.windows
                    .iter()
                    .any(|window| assistant::is_own_window(name, &window.executable, &window.title))
            })?
        };
        Some(apps.swap_remove(place))
    }
}

fn position(apps: &[OpenApp], executable: &str) -> Option<usize> {
    apps.iter()
        .position(|app| app.executable.eq_ignore_ascii_case(executable))
}

/// As the Start menu writes it.
pub fn known_name(desktop: &dyn Desktop, name: &str) -> String {
    let apps = desktop.installed_apps();
    assistant::best_match(name, apps.iter().map(|app| app.name.as_str()))
        .map_or_else(|| capitalized(name), |index| apps[index].name.clone())
}

fn in_words(time: Duration) -> String {
    let minutes = time.as_secs() / 60;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} minutes"),
        (1, _) if minutes < 90 => "an hour".into(),
        (hours, _) if minutes % 60 < 30 => format!("{hours} hours"),
        (hours, _) => format!("{} hours", hours + 1),
    }
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or(String::new(), |first| {
        first.to_uppercase().collect::<String>() + letters.as_str()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use bolo_core::hardware::Usage;
    use bolo_platform::{Battery, Connection, InsertOptions, InstalledApp, Permission};

    struct Desk {
        windows: Vec<AppInfo>,
        unused: Duration,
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
                windows: vec![
                    window(1, "Vector.exe", "Vector"),
                    window(2, "chrome.exe", "My bank account - Google Chrome"),
                    window(
                        3,
                        "blender.exe",
                        "* The Small Gate [D:\\gate.blend] - Blender 5.3.1",
                    ),
                    window(4, "chrome.exe", "News - Google Chrome"),
                    window(5, "ApplicationFrameHost.exe", "Calculator"),
                    window(6, "ApplicationFrameHost.exe", "Settings"),
                    window(7, "explorer.exe", "Program Manager"),
                    window(8, "bolo.exe", "Bolo"),
                ],
                unused: Duration::from_secs(26 * 60),
            }
        }
    }

    impl Desktop for Desk {
        fn foreground_app(&self) -> Option<AppInfo> {
            self.windows.first().cloned()
        }
        fn windows(&self) -> Vec<AppInfo> {
            self.windows.clone()
        }
        fn insert(&self, _text: &str, _options: &InsertOptions) -> bolo_platform::Result<()> {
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
            ["Blender 5.3", "WhatsApp"]
                .map(|name| InstalledApp {
                    name: name.into(),
                    id: name.into(),
                })
                .to_vec()
        }
        fn battery(&self) -> Option<Battery> {
            Some(Battery {
                percent: 84,
                is_plugged_in: true,
            })
        }
        fn unused_for(&self) -> Option<Duration> {
            Some(self.unused)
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
        fn open_page(&self, _address: &str) {}
        fn connections(&self) -> Option<Vec<Connection>> {
            None
        }
    }

    fn load() -> Load {
        let usage = |executable: &str, processor: f32, gigabytes: f64| Usage {
            executable: executable.into(),
            processor,
            memory: (gigabytes * GIB) as u64,
        };
        Load {
            processor: 71.4,
            processors: 16,
            memory_used: (26.2 * GIB) as u64,
            memory_total: (31.7 * GIB) as u64,
            programs: vec![
                usage("blender.exe", 58.0, 9.2),
                usage("chrome.exe", 0.3, 1.4),
                usage("vector.exe", 0.2, 0.6),
            ],
        }
    }

    fn ask(desk: &Desk, inquiry: &Inquiry) -> String {
        let observer = Observer {
            desktop: desk,
            front: desk.windows.first(),
            own_work: &|| vec!["Bolo is transcribing interview.mp3 (40 %).".into()],
        };
        observer.answer_with(inquiry, &|| Some(load())).unwrap()
    }

    #[test]
    fn the_state_fits_into_one_message() {
        assert_eq!(
            ask(&Desk::at_work(), &Inquiry::Status),
            "Open: Vector, Google Chrome (2 windows), Blender 5.3.1 (The Small Gate, not saved), Calculator, \
             Settings.\n\
             Processor 71 % (mostly Blender 5.3.1), memory 26 of 32 GB, battery 84 %, plugged in.\n\
             Nobody has used it for 26 minutes.\n\
             Bolo is transcribing interview.mp3 (40 %)."
        );
    }

    #[test]
    fn nobody_learns_what_is_open_in_the_browser() {
        let desk = Desk::at_work();
        for inquiry in [Inquiry::Status, Inquiry::Open, Inquiry::App("chrome".into())] {
            let answer = ask(&desk, &inquiry);
            assert!(answer.contains("Chrome") && !answer.contains("bank"), "{answer}");
        }
    }

    #[test]
    fn one_app_is_described() {
        let desk = Desk::at_work();
        assert_eq!(
            ask(&desk, &Inquiry::App("blender".into())),
            "Blender 5.3.1 is open: The Small Gate. It has unsaved changes. It takes 58 % of the processor and 9.2 \
             GB of memory."
        );
        assert_eq!(
            ask(&desk, &Inquiry::App("chrome".into())),
            "Google Chrome is open. It has nothing to do and holds 1.4 GB of memory."
        );
        assert_eq!(
            ask(&desk, &Inquiry::App("whatsapp".into())),
            "WhatsApp is not open."
        );
        // "Is it done?" is about what works, not about what happens to be in front.
        assert!(ask(&desk, &Inquiry::App(THIS.into())).starts_with("Blender"));
    }

    #[test]
    fn times_are_said_in_words() {
        for (minutes, words) in [
            (7, "7 minutes"),
            (61, "an hour"),
            (100, "2 hours"),
            (185, "3 hours"),
        ] {
            assert_eq!(in_words(Duration::from_secs(minutes * 60)), words);
        }
    }
}
