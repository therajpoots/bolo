//! The apps of the Start menu, as Windows Search finds them, and starting one.
//!
//! The shell keeps them in a folder of its own, with programs and Store apps
//! side by side. An app is started through the shell, outside of Bolo's job:
//! inside, it would have no network and would end together with Bolo.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, SHGetKnownFolderItem, KF_FLAG_DEFAULT,
    SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};

use super::{front, jobs, registry_text, rights};
use crate::{InstalledApp, PlatformError, Result};

/// Word and PowerPoint begin with a page of templates, where text goes nowhere.
/// With these arguments they begin with an empty document:
/// <https://support.microsoft.com/office/079164cd-4ef5-4178-b235-441737deb3a6>
const WITH_EMPTY_DOCUMENT: &[(&str, &str, &str)] = &[
    ("Microsoft.Office.WINWORD.EXE", "Winword.exe", "/w"),
    ("Microsoft.Office.POWERPNT.EXE", "powerpnt.exe", "/B"),
];

/// Reading the list takes a few tenths of a second, and it seldom changes.
const FRESH: Duration = Duration::from_secs(120);

static KNOWN: Mutex<Option<(Instant, Vec<InstalledApp>)>> = Mutex::new(None);

pub fn installed() -> Vec<InstalledApp> {
    let mut known = KNOWN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, apps)) = known.as_ref().filter(|(when, _)| when.elapsed() < FRESH) {
        return apps.clone();
    }
    // COM belongs to a thread, so it gets one of its own.
    let apps = std::thread::spawn(list).join().unwrap_or_default();
    if !apps.is_empty() {
        *known = Some((Instant::now(), apps.clone()));
    }
    apps
}

fn list() -> Vec<InstalledApp> {
    // SAFETY: COM is started and ended on this thread, and everything made here
    // is let go before that.
    unsafe {
        let is_ready = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok();
        let apps = enumerate().unwrap_or_default();
        if is_ready {
            CoUninitialize();
        }
        apps
    }
}

unsafe fn enumerate() -> windows::core::Result<Vec<InstalledApp>> {
    let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
    let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
    let mut apps = Vec::new();
    loop {
        let mut next = [None];
        let mut count = 0;
        if items.Next(&mut next, Some(&mut count)).is_err() || count == 0 {
            return Ok(apps);
        }
        let Some(item) = next[0].take() else {
            return Ok(apps);
        };
        if let (Some(name), Some(id)) = (
            display_name(&item, SIGDN_NORMALDISPLAY),
            display_name(&item, SIGDN_PARENTRELATIVEPARSING),
        ) {
            apps.push(InstalledApp { name, id });
        }
    }
}

unsafe fn display_name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    let text = item.GetDisplayName(kind).ok()?;
    let name = text.to_string().ok().filter(|name| !name.is_empty());
    CoTaskMemFree(Some(text.0.cast_const().cast()));
    name
}

pub fn launch(app: &InstalledApp, for_text: bool) -> Result<()> {
    if app.id.is_empty()
        || app
            .id
            .chars()
            .any(|character| character == '"' || character.is_control())
    {
        return Err(PlatformError::Other(format!("{} cannot be started.", app.name)));
    }
    front::make_way();
    if for_text {
        if let Some((program, argument)) = with_empty_document(app) {
            if jobs::start_outside(&program, &[argument.to_owned()]).is_ok() {
                return Ok(());
            }
        }
    }
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let explorer = Path::new(&windows).join("explorer.exe");
    jobs::start_outside(&explorer, &[format!("shell:AppsFolder\\{}", app.id)])
        .map_err(|error| PlatformError::Other(format!("{} did not start: {error}", app.name)))
}

fn with_empty_document(app: &InstalledApp) -> Option<(PathBuf, &'static str)> {
    let (_, program, argument) = WITH_EMPTY_DOCUMENT
        .iter()
        .find(|(id, ..)| app.id.starts_with(id))?;
    // Not by way of the shell, it would get the rights that Bolo has.
    if rights::is_administrator() {
        return None;
    }
    let key = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{program}");
    let path = registry_text(HKEY_LOCAL_MACHINE, &key, "")?;
    let path = PathBuf::from(path.trim_matches('"'));
    path.is_file().then_some((path, *argument))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only reads the list. Nothing is started.
    #[test]
    #[ignore = "needs a desktop with a Start menu"]
    fn the_start_menu_can_be_read() {
        let apps = installed();
        println!("{} apps, such as {:?}", apps.len(), &apps[..apps.len().min(5)]);
        assert!(apps.iter().any(|app| app.name == "Notepad"), "{apps:?}");
        assert!(apps.iter().all(|app| !app.id.is_empty()));
        let begun = Instant::now();
        assert_eq!(installed(), apps, "from memory");
        assert!(begun.elapsed() < Duration::from_millis(50));
        for app in &apps {
            if let Some((program, argument)) = with_empty_document(app) {
                println!("{}: {} {argument}", app.name, program.display());
            }
        }
    }

    #[test]
    fn nothing_strange_is_handed_to_the_shell() {
        for id in ["", "a\"b", "a\nb"] {
            let app = InstalledApp {
                name: "Odd".into(),
                id: id.into(),
            };
            assert!(launch(&app, false).is_err());
        }
    }
}
