//! Carries out the steps of the assistant on the desktop. Bolo opens an app, waits
//! until its window is in front, and writes only there, in a new document if the
//! app has any. If anything is not as it expects, it stops, and what was not
//! written is on the clipboard.

use std::time::{Duration, Instant};

use bolo_core::assistant::{self, Plan, Step};
use bolo_core::config::Config;
use bolo_platform::{AppInfo, Desktop, InstalledApp, Shortcut};

use crate::dictation::insert_options;

/// Milliseconds in daily use, and in the tests of this file.
const fn time(real: u64, in_tests: u64) -> Duration {
    Duration::from_millis(if cfg!(test) { in_tests } else { real })
}

/// An app gets this long to come to the front, …
const APP_TIME: Duration = time(12_000, 1_500);
/// … and after this long Bolo helps, because Windows may have refused it.
const BY_ITSELF: Duration = time(1_500, 300);
/// It has to stay there this long, so that it is ready for text.
const SETTLE: Duration = time(600, 60);
/// If it was open already, a new window may take this long to come.
const NEW_WINDOW: Duration = time(1_800, 400);
/// An editor gets this long to show an empty document. …
const DOCUMENT_TIME: Duration = time(9_000, 1_500);
/// … While it is still starting, it does not listen to keys, …
const STARTING: Duration = time(1_500, 200);
/// … and one that did not hear Ctrl+N gets it again.
const AGAIN: Duration = time(2_500, 500);
const LOOK: Duration = time(80, 10);

/// Where the next text goes.
enum Target {
    /// Whatever is in front.
    Front,
    App {
        app: InstalledApp,
        /// This window was not there before.
        is_new: bool,
        /// Something of this plan is in it already, and the rest goes below.
        has_text: bool,
    },
    /// A page in the browser: nobody knows where its cursor is.
    Page,
}

pub struct Hand<'a> {
    pub desktop: &'a dyn Desktop,
    pub config: &'a Config,
    /// Hears what is being done, for the overlay.
    pub report: &'a dyn Fn(String),
    /// Whether the user pressed Escape meanwhile.
    pub is_stopped: &'a dyn Fn() -> bool,
}

impl Hand<'_> {
    /// Returns what the user should know when everything is done, or why it is not.
    pub fn carry_out(&self, plan: &Plan) -> Result<String, String> {
        let mut target = Target::Front;
        let mut remark = String::new();
        for (index, step) in plan.steps.iter().enumerate() {
            let left = &plan.steps[index..];
            if let Err(problem) = self.take(step, left.get(1), &mut target) {
                return Err(self.keep(left, problem));
            }
            if let (Step::Write { .. }, Target::App { app, .. }) = (step, &target) {
                if !assistant::has_documents(&app.name) {
                    remark = format!("The text went where the cursor is in {}.", app.name);
                }
            }
        }
        Ok(remark)
    }

    fn take(&self, step: &Step, next: Option<&Step>, target: &mut Target) -> Result<(), String> {
        self.go_on()?;
        match step {
            Step::OpenApp { app } => {
                (self.report)(format!("Opening {app}"));
                *target = self.open(app, matches!(next, Some(Step::Write { .. })))?;
            }
            Step::Write { text } => {
                (self.report)("Writing".into());
                self.write(text, target)?;
            }
            Step::OpenWebsite { url } => {
                (self.report)(format!("Opening {}", assistant::host(url)));
                self.desktop.open_page(url);
                *target = Target::Page;
            }
            Step::SearchWeb { query } => {
                (self.report)(format!("Searching for {query}"));
                self.desktop
                    .open_page(&assistant::search_address(&self.config.assistant.search, query));
                *target = Target::Page;
            }
        }
        Ok(())
    }

    fn go_on(&self) -> Result<(), String> {
        if (self.is_stopped)() {
            return Err("Stopped with Esc.".into());
        }
        Ok(())
    }

    /// What these steps would have written is not lost, whatever the problem is.
    fn keep(&self, left: &[Step], problem: String) -> String {
        if (self.is_stopped)() {
            return problem;
        }
        let is_kept = assistant::text_of(left).is_some_and(|text| self.desktop.copy(&text).is_ok());
        // Some problems say so already.
        if is_kept && !problem.contains("on the clipboard") {
            format!("{problem} The text is on the clipboard.")
        } else {
            problem
        }
    }

    fn find(&self, wanted: &str) -> Result<InstalledApp, String> {
        let apps = self.desktop.installed_apps();
        if apps.is_empty() {
            return Err("Bolo could not read the list of apps.".into());
        }
        let index = assistant::best_match(wanted, apps.iter().map(|app| app.name.as_str()))
            .ok_or_else(|| format!("There is no app called {wanted} in the Start menu."))?;
        Ok(apps[index].clone())
    }

    /// The window in front, if it is one of this app.
    fn in_front(&self, app: &InstalledApp) -> Option<AppInfo> {
        self.desktop
            .foreground_app()
            .filter(|window| belongs(app, window))
    }

    fn open(&self, wanted: &str, for_text: bool) -> Result<Target, String> {
        let app = match self.find(wanted) {
            Ok(app) => app,
            // "Gmail kholo" means its page where there is no such app.
            Err(problem) => {
                self.desktop.open_page(assistant::page_of(wanted).ok_or(problem)?);
                return Ok(Target::Page);
            }
        };
        let its_windows = || {
            let mut windows = self.desktop.windows();
            windows.retain(|window| belongs(&app, window));
            windows
        };
        let old: Vec<isize> = its_windows().iter().map(|window| window.window).collect();
        let is_new = |window: &AppInfo| !old.contains(&window.window);
        self.desktop
            .launch(&app, for_text)
            .map_err(|problem| problem.to_string())?;

        let begun = Instant::now();
        let mut steady: Option<Instant> = None;
        let mut helped = begun;
        let mut was_in_front = false;
        while begun.elapsed() < APP_TIME {
            self.go_on()?;
            let front = self.in_front(&app);
            was_in_front |= front.is_some();
            // An app with a single window shows the one it had.
            match front.filter(|front| is_new(front) || begun.elapsed() > NEW_WINDOW) {
                Some(front) if steady.get_or_insert_with(Instant::now).elapsed() >= SETTLE => {
                    return Ok(Target::App {
                        is_new: is_new(&front),
                        has_text: false,
                        app,
                    });
                }
                Some(_) => {}
                None => steady = None,
            }
            // Only until it was there once: the user may go on to another window.
            if !was_in_front && helped.elapsed() >= BY_ITSELF {
                helped = Instant::now();
                let windows = its_windows();
                let window = windows.iter().find(|window| is_new(window));
                if let Some(window) = window.or(windows.first()) {
                    self.desktop.bring_forward(window);
                }
            }
            std::thread::sleep(LOOK);
        }
        Err(format!("{} did not come to the front.", app.name))
    }

    fn write(&self, text: &str, target: &mut Target) -> Result<(), String> {
        let mut front = self
            .desktop
            .foreground_app()
            .ok_or("There is no window to write into.")?;
        match target {
            Target::Page => return Err("Bolo does not write into web pages.".into()),
            Target::App { app, .. } if !belongs(app, &front) => {
                return Err(format!(
                    "{} is no longer in front, so nothing was written.",
                    app.name
                ));
            }
            _ => {}
        }
        if front.is_bolo {
            return Err("Bolo's own window is in front.".into());
        }
        if assistant::is_command_line_program(&front.executable) {
            return Err("Bolo does not write into a command line.".into());
        }
        let mut text = text.to_owned();
        if let Target::App {
            app,
            is_new,
            has_text,
        } = target
        {
            if *has_text {
                text.insert_str(0, "\n\n");
            } else if assistant::has_documents(&app.name) {
                front = self.empty_document(app, *is_new)?;
            }
            *has_text = true;
        }
        self.desktop
            .insert(&text, &insert_options(self.config, Some(&front)))
            .map_err(|problem| problem.to_string())
    }

    /// Have an editor show an empty document, so that a draft never lands in a
    /// file that was open already.
    fn empty_document(&self, app: &InstalledApp, is_new: bool) -> Result<AppInfo, String> {
        let new_document = Shortcut::parse("Ctrl+N").map_err(|problem| problem.to_string())?;
        // Only Notepad has another title as soon as there is something in it.
        let may_be_empty = is_new || assistant::is_notepad(&app.name);
        let begun = Instant::now();
        // When Ctrl+N was pressed last, and what was in front.
        let mut pressed: Option<(Instant, AppInfo)> = None;
        while begun.elapsed() < DOCUMENT_TIME {
            self.go_on()?;
            let Some(front) = self.in_front(app) else {
                std::thread::sleep(LOOK);
                continue;
            };
            let shows_document = assistant::shows_document(&front.title);
            let may_press = match &pressed {
                None if may_be_empty && assistant::is_new_document(&front.title) => return Ok(front),
                None => shows_document || begun.elapsed() > STARTING,
                Some((when, before)) => {
                    let is_another = front.window != before.window || front.title != before.title;
                    if shows_document && is_another {
                        // It has just appeared, and the cursor comes with it.
                        std::thread::sleep(SETTLE);
                        if self.in_front(app).is_some_and(|now| now.window == front.window) {
                            return Ok(front);
                        }
                    }
                    when.elapsed() > AGAIN
                }
            };
            if may_press {
                self.desktop
                    .press(&new_document)
                    .map_err(|problem| problem.to_string())?;
                pressed = Some((Instant::now(), front));
            }
            std::thread::sleep(LOOK);
        }
        Err(format!(
            "{} did not show an empty document, so nothing was written.",
            app.name
        ))
    }
}

fn belongs(app: &InstalledApp, window: &AppInfo) -> bool {
    assistant::is_window_of(&app.name, &window.executable, &window.title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::sync::Mutex;

    use bolo_platform::{Connection, InsertOptions, Permission};

    /// A desktop on which apps open when they are started. Nothing real happens.
    #[derive(Default)]
    struct Pretend {
        /// The windows, the front one first.
        windows: Mutex<Vec<AppInfo>>,
        /// The title of the window with which an app opens, …
        opens_with: &'static str,
        /// … whether Windows keeps it behind the others, …
        stays_behind: bool,
        /// … and whether there is one at all.
        does_not_open: bool,
        /// What it shows after Ctrl+N; nothing if it does not listen.
        new_document: &'static str,
        done: Mutex<Vec<String>>,
    }

    impl Pretend {
        fn new(front: &str, title: &str) -> Self {
            Self {
                windows: Mutex::new(vec![window(1, front, title)]),
                opens_with: "Untitled - Notepad",
                new_document: "Untitled - Notepad",
                ..Self::default()
            }
        }

        fn note(&self, what: String) {
            self.done.lock().unwrap().push(what);
        }

        fn done(&self) -> Vec<String> {
            self.done.lock().unwrap().clone()
        }
    }

    fn window(number: isize, executable: &str, title: &str) -> AppInfo {
        AppInfo {
            window: number,
            executable: executable.into(),
            title: title.into(),
            ..AppInfo::default()
        }
    }

    impl Desktop for Pretend {
        fn foreground_app(&self) -> Option<AppInfo> {
            self.windows.lock().unwrap().first().cloned()
        }

        fn windows(&self) -> Vec<AppInfo> {
            self.windows.lock().unwrap().clone()
        }

        fn bring_forward(&self, window: &AppInfo) {
            self.note(format!("bring {}", window.title));
            let mut windows = self.windows.lock().unwrap();
            windows.retain(|other| other.window != window.window);
            windows.insert(0, window.clone());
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

        fn copy(&self, text: &str) -> bolo_platform::Result<()> {
            self.note(format!("copy {text}"));
            Ok(())
        }

        fn installed_apps(&self) -> Vec<InstalledApp> {
            [
                "Notepad",
                "Word",
                "Google Chrome",
                "Windows PowerShell",
                "Calculator",
                "WhatsApp",
            ]
            .into_iter()
            .map(|name| InstalledApp {
                name: name.into(),
                id: name.into(),
            })
            .collect()
        }

        fn launch(&self, app: &InstalledApp, for_text: bool) -> bolo_platform::Result<()> {
            let purpose = if for_text { " for text" } else { "" };
            self.note(format!("launch {}{purpose}", app.name));
            if !self.does_not_open {
                let opened = window(2, &format!("{}.exe", app.name.to_lowercase()), self.opens_with);
                let mut windows = self.windows.lock().unwrap();
                let place = usize::from(self.stays_behind);
                windows.insert(place, opened);
            }
            Ok(())
        }

        fn press(&self, shortcut: &Shortcut) -> bolo_platform::Result<()> {
            self.note(format!("press {shortcut}"));
            if !self.new_document.is_empty() {
                self.windows.lock().unwrap()[0].title = self.new_document.into();
            }
            Ok(())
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

        fn open_page(&self, address: &str) {
            self.note(format!("page {address}"));
        }

        fn connections(&self) -> Option<Vec<Connection>> {
            None
        }
    }

    fn open(app: &str) -> Step {
        Step::OpenApp { app: app.into() }
    }

    fn agenda() -> Step {
        Step::Write {
            text: "Agenda".into(),
        }
    }

    fn act_until(
        desktop: &Pretend,
        steps: Vec<Step>,
        is_stopped: &dyn Fn() -> bool,
    ) -> Result<String, String> {
        let hand = Hand {
            desktop,
            config: &Config::default(),
            report: &|_| {},
            is_stopped,
        };
        hand.carry_out(&Plan {
            steps,
            ..Plan::default()
        })
    }

    fn act(desktop: &Pretend, steps: Vec<Step>) -> Result<String, String> {
        act_until(desktop, steps, &|| false)
    }

    #[test]
    fn a_draft_goes_into_a_new_notepad() {
        let desktop = Pretend::new("blender.exe", "Blender");
        let remark = act(&desktop, vec![open("notepad"), agenda()]).unwrap();
        assert_eq!(desktop.done(), ["launch Notepad for text", "insert Agenda"]);
        assert_eq!(remark, "", "nothing to add");
    }

    #[test]
    fn a_draft_never_lands_in_a_file_that_is_open() {
        // Notepad brings back what was open last, …
        let mut desktop = Pretend::new("blender.exe", "Blender");
        desktop.opens_with = "passwords.txt - Notepad";
        act(&desktop, vec![open("notepad"), agenda()]).unwrap();
        assert_eq!(
            desktop.done(),
            ["launch Notepad for text", "press Ctrl+N", "insert Agenda"]
        );
        // … and Word may only show the letter that is open. Its "Document1" can
        // have something in it.
        for title in ["Thesis.docx - Word", "Document1 - Word"] {
            let mut desktop = Pretend::new("winword.exe", title);
            desktop.does_not_open = true;
            desktop.new_document = "Document2 - Word";
            act(&desktop, vec![open("word"), agenda()]).unwrap();
            assert_eq!(
                desktop.done(),
                ["launch Word for text", "press Ctrl+N", "insert Agenda"]
            );
        }
    }

    #[test]
    fn a_page_of_templates_is_no_place_for_a_draft() {
        let mut desktop = Pretend::new("blender.exe", "Blender");
        desktop.opens_with = "Word";
        desktop.new_document = "Document1 - Word";
        act(&desktop, vec![open("word"), agenda()]).unwrap();
        assert_eq!(
            desktop.done(),
            ["launch Word for text", "press Ctrl+N", "insert Agenda"]
        );
        desktop.opens_with = "Document1 - Word";
        desktop.windows.lock().unwrap().remove(0);
        desktop.done.lock().unwrap().clear();
        act(&desktop, vec![open("word"), agenda()]).unwrap();
        assert_eq!(
            desktop.done(),
            ["launch Word for text", "insert Agenda"],
            "it began with an empty document"
        );
        // It does not listen to Ctrl+N, so the draft is kept.
        let mut deaf = Pretend::new("blender.exe", "Blender");
        deaf.opens_with = "Word";
        deaf.new_document = "";
        let problem = act(&deaf, vec![open("word"), agenda()]).unwrap_err();
        assert!(
            problem.contains("empty document") && problem.contains("clipboard"),
            "{problem}"
        );
        let done = deaf.done();
        assert_eq!(done.last().map(String::as_str), Some("copy Agenda"));
        assert!(!done.contains(&"insert Agenda".to_owned()), "{done:?}");
    }

    #[test]
    fn two_texts_share_one_document() {
        let desktop = Pretend::new("blender.exe", "Blender");
        let more = Step::Write { text: "More".into() };
        act(&desktop, vec![open("notepad"), agenda(), more]).unwrap();
        assert_eq!(
            desktop.done(),
            ["launch Notepad for text", "insert Agenda", "insert \n\nMore"]
        );
    }

    #[test]
    fn an_app_without_documents_gets_the_text_at_its_cursor() {
        let mut desktop = Pretend::new("blender.exe", "Blender");
        desktop.opens_with = "WhatsApp";
        let remark = act(&desktop, vec![open("whatsapp"), agenda()]).unwrap();
        assert_eq!(desktop.done(), ["launch WhatsApp for text", "insert Agenda"]);
        assert_eq!(remark, "The text went where the cursor is in WhatsApp.");
    }

    #[test]
    fn a_window_that_windows_holds_back_is_brought_forward() {
        let mut desktop = Pretend::new("blender.exe", "Blender");
        desktop.stays_behind = true;
        act(&desktop, vec![open("notepad"), agenda()]).unwrap();
        assert_eq!(
            desktop.done(),
            [
                "launch Notepad for text",
                "bring Untitled - Notepad",
                "insert Agenda"
            ]
        );
    }

    #[test]
    fn nothing_is_written_where_commands_could_run() {
        for (program, title) in [
            ("WindowsTerminal.exe", "PowerShell"),
            ("cmd.exe", "Command Prompt"),
        ] {
            let desktop = Pretend::new(program, title);
            let problem = act(&desktop, vec![agenda()]).unwrap_err();
            assert!(problem.contains("command line"), "{problem}");
            assert_eq!(desktop.done(), ["copy Agenda"], "kept, not written");
        }
        let desktop = Pretend::new("blender.exe", "Blender");
        assert!(act(&desktop, vec![open("powershell")]).is_err());
        assert!(desktop.done().is_empty());
    }

    #[test]
    fn unknown_apps_and_pages_are_said_so() {
        let desktop = Pretend::new("blender.exe", "Blender");
        let problem = act(&desktop, vec![open("Photoshop"), agenda()]).unwrap_err();
        assert!(problem.contains("Photoshop"), "{problem}");
        assert_eq!(desktop.done(), ["copy Agenda"], "the draft is not lost");
        let gmail = Pretend::new("blender.exe", "Blender");
        act(&gmail, vec![open("Gmail")]).unwrap();
        assert_eq!(gmail.done(), ["page https://mail.google.com"]);
        let web = Pretend::new("blender.exe", "Blender");
        let search = Step::SearchWeb {
            query: "Lahore weather".into(),
        };
        assert!(
            act(&web, vec![search, agenda()]).is_err(),
            "nobody knows where to type"
        );
        assert_eq!(
            web.done(),
            [
                "page https://www.google.com/search?q=Lahore+weather",
                "copy Agenda"
            ]
        );
    }

    #[test]
    fn an_app_that_does_not_come_is_not_written_into() {
        let mut desktop = Pretend::new("blender.exe", "Blender");
        desktop.does_not_open = true;
        let begun = Instant::now();
        let problem = act(&desktop, vec![open("Calculator"), agenda()]).unwrap_err();
        assert!(problem.contains("did not come"), "{problem}");
        assert!(begun.elapsed() >= APP_TIME);
        assert_eq!(
            desktop.done(),
            ["launch Calculator for text", "copy Agenda"],
            "nothing written into Blender"
        );
    }

    #[test]
    fn escape_stops_it_before_it_writes() {
        let mut desktop = Pretend::new("blender.exe", "Blender");
        desktop.stays_behind = true;
        let looks = Cell::new(0);
        let is_stopped = || {
            looks.set(looks.get() + 1);
            looks.get() > 5
        };
        let problem = act_until(&desktop, vec![open("notepad"), agenda()], &is_stopped).unwrap_err();
        assert!(problem.contains("Esc"), "{problem}");
        assert_eq!(
            desktop.done(),
            ["launch Notepad for text"],
            "and the clipboard stays"
        );
    }
}
