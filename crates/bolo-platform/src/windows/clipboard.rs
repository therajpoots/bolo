//! Pasting, with the user's clipboard put back or the text left on it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardSequenceNumber,
    GetOpenClipboardWindow, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};

use super::input;
use crate::{InsertOptions, PlatformError, Result};

const CF_BITMAP: u32 = 2;
const CF_METAFILEPICT: u32 = 3;
const CF_PALETTE: u32 = 9;
const CF_UNICODETEXT: u32 = 13;
const CF_ENHMETAFILE: u32 = 14;

/// Beyond this a clipboard is not copied; the text is typed instead.
const MAX_BACKUP_BYTES: usize = 64 << 20;
/// Some programs render clipboard data on request and can be slow about it.
const MAX_BACKUP_TIME: Duration = Duration::from_millis(400);

/// A restore from the previous paste is still to come.
static RESTORE_PENDING: AtomicBool = AtomicBool::new(false);

/// Holds the clipboard open; other programs cannot touch it meanwhile.
struct Clipboard;

impl Clipboard {
    fn open() -> Result<Self> {
        let started = Instant::now();
        loop {
            // SAFETY: closed again in `drop`.
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(Self);
            }
            if started.elapsed() > Duration::from_millis(600) {
                return Err(PlatformError::ClipboardBusy);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn get(&self, format: u32) -> Option<Vec<u8>> {
        // SAFETY: the clipboard is open, the handle stays valid until it is
        // closed, and `GlobalSize` bounds the copy.
        unsafe {
            let handle = GetClipboardData(format).ok()?;
            let memory = HGLOBAL(handle.0);
            let size = GlobalSize(memory);
            let source = GlobalLock(memory);
            if source.is_null() {
                return None;
            }
            let bytes = std::slice::from_raw_parts(source.cast::<u8>(), size).to_vec();
            let _ = GlobalUnlock(memory);
            Some(bytes)
        }
    }

    fn set(&self, format: u32, bytes: &[u8]) -> Option<()> {
        // SAFETY: the allocation is as large as the copy; on success the system
        // takes ownership of it.
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)).ok()?;
            let target = GlobalLock(memory);
            if target.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast::<u8>(), bytes.len());
            let _ = GlobalUnlock(memory);
            SetClipboardData(format, Some(HANDLE(memory.0))).ok()?;
        }
        Some(())
    }

    fn clear(&self) -> Result<()> {
        // SAFETY: the clipboard is open.
        unsafe { EmptyClipboard() }.map_err(|_| PlatformError::ClipboardBusy)
    }

    /// Keep an entry out of the Win+V history, cloud sync and clipboard tools.
    fn mark_private(&self) {
        for name in [
            w!("ExcludeClipboardContentFromMonitorProcessing"),
            w!("CanIncludeInClipboardHistory"),
            w!("CanUploadToCloudClipboard"),
            w!("Clipboard Viewer Ignore"),
        ] {
            self.set(register(name), &0u32.to_le_bytes());
        }
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: opened in `open`.
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn register(name: PCWSTR) -> u32 {
    // SAFETY: `name` is a static string.
    unsafe { RegisterClipboardFormatW(name) }
}

fn sequence_number() -> u32 {
    // SAFETY: a plain query.
    unsafe { GetClipboardSequenceNumber() }
}

/// Everything on the clipboard: text, formatted text, images, files…
struct Backup {
    formats: Vec<(u32, Vec<u8>)>,
    complete: bool,
}

impl Backup {
    fn take() -> Result<Self> {
        let clipboard = Clipboard::open()?;
        let started = Instant::now();
        let mut backup = Self {
            formats: Vec::new(),
            complete: true,
        };
        let mut size = 0;
        let mut format = 0;
        loop {
            // SAFETY: the clipboard is open for the whole loop.
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                return Ok(backup);
            }
            if !is_plain_memory(format) {
                continue;
            }
            if started.elapsed() > MAX_BACKUP_TIME || size > MAX_BACKUP_BYTES {
                backup.complete = false;
                return Ok(backup);
            }
            if let Some(bytes) = clipboard.get(format) {
                size += bytes.len();
                backup.formats.push((format, bytes));
            }
        }
    }

    fn restore(&self) -> Result<()> {
        let clipboard = Clipboard::open()?;
        clipboard.clear()?;
        for (format, bytes) in &self.formats {
            clipboard.set(*format, bytes);
        }
        if !self.formats.is_empty() {
            // It is already in the history from when the user copied it.
            clipboard.set(register(w!("CanIncludeInClipboardHistory")), &0u32.to_le_bytes());
        }
        Ok(())
    }
}

/// Formats whose handle is a block of memory. The others are drawing objects,
/// and Windows recreates those from the bitmap data that is copied.
fn is_plain_memory(format: u32) -> bool {
    !matches!(
        format,
        CF_BITMAP | CF_METAFILEPICT | CF_PALETTE | CF_ENHMETAFILE | 0x80..=0x8E | 0x200..=0x3FF
    )
}

pub fn text() -> Option<String> {
    let bytes = Clipboard::open().ok()?.get(CF_UNICODETEXT)?;
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|unit| *unit != 0)
        .collect();
    Some(String::from_utf16_lossy(&units).replace("\r\n", "\n"))
}

pub fn set_text(text: &str, private: bool) -> Result<()> {
    // Windows programs expect CR LF line ends on the clipboard.
    let bytes: Vec<u8> = text
        .replace("\r\n", "\n")
        .replace('\n', "\r\n")
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    let clipboard = Clipboard::open()?;
    clipboard.clear()?;
    clipboard
        .set(CF_UNICODETEXT, &bytes)
        .ok_or(PlatformError::ClipboardBusy)?;
    if private {
        clipboard.mark_private();
    }
    Ok(())
}

/// What the clipboard has in it once the text is pasted.
enum Afterwards {
    /// What the user had copied before.
    PutBack(Backup),
    /// The text, without the space that keeps two dictations apart.
    Keep(String),
    Nothing,
}

/// Paste `text` into the focused app. Afterwards the clipboard has in it what the
/// options say.
pub fn paste(text: &str, options: &InsertOptions) -> Result<()> {
    wait_for_pending_restore();
    let afterwards = if options.keep_copy {
        Afterwards::Keep(text.trim_end().to_owned())
    } else if options.restore_clipboard {
        Afterwards::PutBack(Backup::take()?)
    } else {
        Afterwards::Nothing
    };
    // Rather type than destroy a clipboard that could not be saved in full.
    if matches!(&afterwards, Afterwards::PutBack(backup) if !backup.complete) && !text.contains('\n') {
        return input::type_text(text);
    }

    set_text(text, !matches!(afterwards, Afterwards::Nothing))?;
    let ours = sequence_number();
    wait_until_free();
    let pasted = input::press_paste(options.keys);
    if matches!(afterwards, Afterwards::Nothing) {
        return pasted;
    }
    let delay = options.restore_delay;
    RESTORE_PENDING.store(true, Ordering::SeqCst);
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        // If anything else was copied since, that is what the user wants.
        if sequence_number() == ours {
            let _ = match afterwards {
                Afterwards::PutBack(backup) => backup.restore(),
                // Now it also gets into the clipboard history, once.
                Afterwards::Keep(text) => set_text(&text, false),
                Afterwards::Nothing => Ok(()),
            };
        }
        RESTORE_PENDING.store(false, Ordering::SeqCst);
    });
    pasted
}

/// Clipboard tools, browsers and Windows itself look at every change right
/// away. An app that is told to paste in that moment finds the clipboard locked
/// and silently does nothing, so let them finish first.
fn wait_until_free() {
    const QUIET: Duration = Duration::from_millis(40);
    let started = Instant::now();
    let mut free_since = started;
    while free_since.elapsed() < QUIET && started.elapsed() < Duration::from_millis(500) {
        std::thread::sleep(Duration::from_millis(2));
        // SAFETY: a plain query. It is an error when nobody has it open.
        if unsafe { GetOpenClipboardWindow() }.is_ok() {
            free_since = Instant::now();
        }
    }
}

/// Otherwise a quick second paste would save our own text as "the user's".
fn wait_for_pending_restore() {
    let started = Instant::now();
    while RESTORE_PENDING.load(Ordering::SeqCst) && started.elapsed() < Duration::from_secs(6) {
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// Copy the selection of the focused app and return it. The clipboard ends up
/// as it was.
pub fn copy_selection() -> Result<Option<String>> {
    wait_for_pending_restore();
    let backup = Backup::take()?;
    if !backup.complete {
        return Ok(None);
    }
    let before = sequence_number();
    input::press_copy()?;
    let started = Instant::now();
    while sequence_number() == before {
        if started.elapsed() > Duration::from_millis(300) {
            // Nothing was selected; the clipboard was never touched.
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let selected = text().filter(|text| !text.is_empty());
    backup.restore()?;
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawing_objects_are_not_treated_as_memory() {
        for format in [CF_BITMAP, CF_ENHMETAFILE, 0x0301, 0x0210] {
            assert!(!is_plain_memory(format));
        }
        // Text, bitmaps as data, file lists and registered formats.
        for format in [1, 8, CF_UNICODETEXT, 15, 17, 0xC0A1] {
            assert!(is_plain_memory(format));
        }
    }
}
