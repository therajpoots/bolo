//! User settings, stored as one readable JSON file.
//!
//! `bolo-cli schema` prints the JSON Schema generated from these types, and
//! the copy in `config/bolo.schema.json` is checked against it by a test.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::modes::{self, Mode};
use crate::vocabulary::Vocabulary;

pub const CONFIG_VERSION: u32 = 4;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config {
    pub version: u32,
    pub hotkeys: Hotkeys,
    pub audio: AudioConfig,
    pub assistant: AssistantConfig,
    pub speech: SpeechConfig,
    pub llm: LlmConfig,
    pub network: NetworkConfig,
    pub output: OutputConfig,
    pub history: HistoryConfig,
    pub meetings: MeetingConfig,
    pub phone: PhoneConfig,
    pub interface: InterfaceConfig,
    pub updates: UpdateConfig,
    /// Id of the mode used for the next dictation.
    pub active_mode: String,
    pub modes: Vec<Mode>,
    pub vocabulary: Vocabulary,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            hotkeys: Hotkeys::default(),
            audio: AudioConfig::default(),
            assistant: AssistantConfig::default(),
            speech: SpeechConfig::default(),
            llm: LlmConfig::default(),
            network: NetworkConfig::default(),
            output: OutputConfig::default(),
            history: HistoryConfig::default(),
            meetings: MeetingConfig::default(),
            phone: PhoneConfig::default(),
            interface: InterfaceConfig::default(),
            updates: UpdateConfig::default(),
            active_mode: modes::CLEAN.into(),
            modes: modes::built_in(),
            vocabulary: Vocabulary::default(),
        }
    }
}

/// Commands instead of dictation, with the key in `hotkeys.assistant`. Bolo opens
/// apps and web pages and writes text; it shows what it will write before it does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct AssistantConfig {
    /// Open Notepad and write a draft there without asking first.
    pub quick_drafts: bool,
    /// Where a search goes. `{query}` stands for what is searched.
    pub search: String,
}

impl Default for AssistantConfig {
    fn default() -> Self {
        Self {
            quick_drafts: false,
            search: crate::assistant::DEFAULT_SEARCH.into(),
        }
    }
}

/// How the dictation key behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum HotkeyBehavior {
    /// Record only while the key is held. A tap does nothing.
    #[default]
    Hold,
    /// Hold to talk, or tap once to start and once more to stop.
    Smart,
    /// Press to start, press again to stop.
    Toggle,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Hotkeys {
    /// A single key such as `RightCtrl` or `F8`, or a combination such as
    /// `Ctrl+Shift+Space`.
    pub dictate: String,
    pub behavior: HotkeyBehavior,
    /// Switches to the next mode. Empty disables it.
    pub next_mode: String,
    /// Pastes the last result again. Empty disables it.
    pub paste_last: String,
    /// Hold it to give Bolo a command instead of dictating. Empty: no assistant.
    pub assistant: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            // Only the Windows adapter can watch a modifier key by itself.
            dictate: if cfg!(windows) { "RightCtrl" } else { "F9" }.into(),
            behavior: HotkeyBehavior::Hold,
            next_mode: "Ctrl+Shift+M".into(),
            paste_last: String::new(),
            assistant: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct AudioConfig {
    /// Microphone id, or null for the system default.
    pub microphone: Option<String>,
    /// Make a quiet voice louder before it is written down. One that is loud
    /// enough is left alone.
    pub boost: bool,
    /// For the boost, also raise the microphone's input volume in the system while
    /// it records a dictation. Afterwards it goes back.
    pub raise_input_volume: bool,
    /// Recording stops by itself after this long.
    pub max_seconds: u32,
    /// In tap-to-talk, stop after this much silence. 0 waits for the key.
    pub auto_stop_silence_ms: u32,
    /// Short start and stop tones.
    pub sounds: bool,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            microphone: None,
            boost: true,
            raise_input_volume: false,
            max_seconds: 600,
            auto_stop_silence_ms: 0,
            sounds: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ComputeDevice {
    /// A discrete GPU when one has room, otherwise the CPU.
    #[default]
    Auto,
    Cpu,
    Gpu,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct SpeechConfig {
    /// Catalog id of the speech model, or empty to use the recommended one.
    pub model: String,
    /// What is spoken, such as `ur` or `en`, for models that know many languages.
    /// `auto` lets the model find out. Models made for one language ignore it.
    pub language: String,
    pub device: ComputeDevice,
    /// Dictation goes before other programs on a graphics card, which makes it
    /// several times faster while they keep the card busy. A card that also
    /// draws a screen is left alone.
    pub go_first: bool,
    /// 0 picks a value for this CPU.
    pub threads: u32,
    /// Encoder window for live dictation, 10 to 30 seconds. Shorter is faster;
    /// 30 is more accurate in noisy rooms.
    pub window_seconds: u32,
    /// Start transcribing during pauses so the result is ready sooner.
    pub transcribe_during_pauses: bool,
    /// Give vocabulary terms to the speech model as spelling hints.
    pub hint_vocabulary: bool,
    /// Free the model after this many idle minutes. 0 keeps it loaded.
    pub unload_after_minutes: u32,
}

impl Default for SpeechConfig {
    fn default() -> Self {
        Self {
            model: String::new(),
            language: "auto".into(),
            device: ComputeDevice::Auto,
            go_first: true,
            threads: 0,
            window_seconds: 15,
            transcribe_during_pauses: true,
            hint_vocabulary: false,
            unload_after_minutes: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LlmProvider {
    /// Bolo runs its own llama.cpp server with a downloaded model.
    #[default]
    BuiltIn,
    /// An Ollama server that is already running.
    Ollama,
    /// Any llama.cpp `llama-server`, or another OpenAI-compatible local server.
    LlamaCpp,
    /// Never rewrite; every mode behaves like Raw.
    Off,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct LlmConfig {
    pub provider: LlmProvider,
    /// Catalog id for the built-in server, or empty to use the recommended one.
    pub model: String,
    pub ollama_url: String,
    pub ollama_model: String,
    pub llama_cpp_url: String,
    pub device: ComputeDevice,
    /// After this long the raw transcript is used instead. Texts longer than a
    /// few sentences get more time, up to three times as much.
    pub timeout_ms: u32,
    /// Reject rewrites that add, drop or translate content.
    pub strict: bool,
    pub unload_after_minutes: u32,
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            provider: LlmProvider::BuiltIn,
            model: String::new(),
            ollama_url: "http://127.0.0.1:11434".into(),
            ollama_model: String::new(),
            llama_cpp_url: "http://127.0.0.1:8080".into(),
            device: ComputeDevice::Auto,
            timeout_ms: 12_000,
            strict: true,
            unload_after_minutes: 20,
        }
    }
}

/// Bolo talks to this computer only. These settings widen that on purpose.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct NetworkConfig {
    /// Allow an LLM endpoint on the local network (private address ranges only).
    pub allow_lan: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InsertMethod {
    /// Put the text on the clipboard, press paste, then restore the clipboard.
    #[default]
    Paste,
    /// Send the text as keystrokes. Slower, never touches the clipboard.
    Type,
    /// Only copy; you paste it yourself.
    CopyOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PasteKeys {
    #[default]
    CtrlV,
    CtrlShiftV,
    ShiftInsert,
}

/// An app that needs its own way of receiving text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AppRule {
    /// Executable name, for example `mintty.exe`.
    pub app: String,
    #[serde(default)]
    pub method: InsertMethod,
    #[serde(default)]
    pub keys: PasteKeys,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct OutputConfig {
    pub method: InsertMethod,
    /// Leave the text on the clipboard as well. If it went to the wrong place, it can
    /// be pasted again. What was copied before is then not put back.
    pub keep_copy: bool,
    pub restore_clipboard: bool,
    /// How long the target app gets to read the clipboard before it is restored.
    /// A busy computer can need most of this. If you copy something else in the
    /// meantime, that stays.
    pub restore_delay_ms: u32,
    /// Add a space after the text so consecutive dictations do not run together.
    pub trailing_space: bool,
    pub apps: Vec<AppRule>,
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            method: InsertMethod::Paste,
            keep_copy: true,
            restore_clipboard: true,
            restore_delay_ms: 900,
            trailing_space: true,
            apps: vec![AppRule {
                app: "mintty.exe".into(),
                method: InsertMethod::Paste,
                keys: PasteKeys::ShiftInsert,
            }],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct HistoryConfig {
    pub enabled: bool,
    /// Delete dictations older than this. 0 keeps them.
    pub keep_days: u32,
    /// Keep the recorded audio of dictations next to the history.
    pub keep_audio: bool,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            keep_days: 0,
            keep_audio: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct MeetingConfig {
    /// Record what the computer plays (the other participants) as well.
    pub capture_system_audio: bool,
    /// Tell remote speakers apart. Needs the optional speaker model.
    pub detect_speakers: bool,
    pub summarize: bool,
    /// What you are called in the notes. Empty: the name of your account on this
    /// computer.
    pub my_name: String,
    pub notes_prompt: String,
    /// Keep the recordings after they are transcribed.
    pub keep_audio: bool,
}

impl Default for MeetingConfig {
    fn default() -> Self {
        Self {
            capture_system_audio: true,
            detect_speakers: false,
            summarize: true,
            my_name: String::new(),
            notes_prompt: modes::MEETING_NOTES_PROMPT.into(),
            keep_audio: true,
        }
    }
}

/// Writing to Bolo from a phone. Off until the user connects something, because then
/// the names of open programs and documents leave this computer. The secrets for it
/// are not here but in a file of their own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct PhoneConfig {
    pub ntfy: bool,
    /// The public server, or one of the user's own.
    pub ntfy_server: String,
    pub discord: bool,
    /// Also write to the phone when a file or a meeting is finished.
    pub tell_when_done: bool,
}

impl Default for PhoneConfig {
    fn default() -> Self {
        Self {
            ntfy: false,
            ntfy_server: crate::phone::ntfy::PUBLIC.into(),
            discord: false,
            tell_when_done: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

/// What shows that Bolo listens and works.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum OverlayDesign {
    /// A bar at the edge of the screen with the voice, the mode, the time and the
    /// words so far.
    #[default]
    Bar,
    /// The original glowing ball with a caption below it.
    Orb,
    /// A small oval of dark glass with a few bars: green while you speak, blue
    /// while it works, red when something went wrong.
    Mini,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum OverlayPosition {
    /// Drops from the top edge, below a laptop's camera.
    #[default]
    Top,
    Bottom,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct InterfaceConfig {
    pub theme: Theme,
    pub overlay_design: OverlayDesign,
    pub overlay: OverlayPosition,
    /// Show the words so far while recording. Available with Bar and Orb.
    pub live_preview: bool,
    /// Let the colours of the screen shine through the mini.
    pub glass: bool,
    pub start_hidden: bool,
    pub start_with_system: bool,
}

impl Default for InterfaceConfig {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            overlay_design: OverlayDesign::Bar,
            overlay: OverlayPosition::Top,
            live_preview: true,
            glass: true,
            start_hidden: false,
            start_with_system: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct UpdateConfig {
    /// Look for a new version of Bolo on GitHub once a day, download it and ask
    /// whether to install it. Nothing is ever installed without asking.
    pub automatic: bool,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self { automatic: true }
    }
}

/// A config that could not be read is set aside, never overwritten.
#[derive(Debug)]
pub struct LoadedConfig {
    pub config: Config,
    pub problem: Option<String>,
}

impl Config {
    pub fn load(path: &Path) -> LoadedConfig {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return LoadedConfig {
                    config: Self::default(),
                    problem: None,
                }
            }
            Err(error) => {
                return LoadedConfig {
                    config: Self::default(),
                    problem: Some(format!("Settings could not be read: {error}")),
                }
            }
        };
        // Notepad and PowerShell 5 write a byte order mark.
        match serde_json::from_str::<Self>(text.trim_start_matches('\u{feff}')) {
            Ok(config) => LoadedConfig {
                config: config.normalized(),
                problem: None,
            },
            Err(error) => {
                let backup = set_aside(path);
                LoadedConfig {
                    config: Self::default(),
                    problem: Some(match backup {
                        Some(backup) => format!(
                            "Settings had an error ({error}) and were reset. \
                             The old file is kept at {}",
                            backup.display()
                        ),
                        None => format!("Settings had an error ({error}); defaults are in use."),
                    }),
                }
            }
        }
    }

    /// Write through a temporary file so a crash cannot leave half a config.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        // Bar is the default in version 4. Omit its new name on disk so 0.3 can
        // still open the file on rollback and use its own default, Orb. In the
        // live UI and schema the three design names are always distinct.
        let mut saved = serde_json::to_value(self).map_err(io::Error::other)?;
        if self.interface.overlay_design == OverlayDesign::Bar {
            if let Some(interface) = saved["interface"].as_object_mut() {
                interface.remove("overlay_design");
            }
        }
        let text = serde_json::to_string_pretty(&saved).map_err(io::Error::other)?;
        let temporary = path.with_extension("json.tmp");
        fs::write(&temporary, text + "\n")?;
        fs::rename(&temporary, path)
    }

    /// Bring hand-edited values into range and make sure a mode is selectable.
    pub fn normalized(mut self) -> Self {
        if self.version < 2 {
            // Both were written by version 1 without anybody choosing them.
            if self.speech.language == "ur" {
                self.speech.language = "auto".into();
            }
            self.interface.start_hidden = false;
        }
        // What came with Bolo is written down with all other settings. Nobody
        // chose it, so a better one takes its place.
        let first_line =
            "You write meeting notes from a transcript. The transcript may mix Roman Urdu and English.";
        if self.version < 3 && self.meetings.notes_prompt.starts_with(first_line) {
            self.meetings.notes_prompt = modes::MEETING_NOTES_PROMPT.into();
        }
        // Configs written before Bar existed used Orb when no design was named.
        if self.version < 4 && self.interface.overlay_design == OverlayDesign::Bar {
            self.interface.overlay_design = OverlayDesign::Orb;
        }
        // Modes are written down as well, so a new one has to be put there.
        if self.version < 4 && !self.modes.is_empty() && self.mode(modes::AGENT).is_none() {
            let place = self
                .modes
                .iter()
                .position(|mode| mode.id == modes::EDIT)
                .unwrap_or(self.modes.len());
            let added = modes::built_in().into_iter().find(|mode| mode.id == modes::AGENT);
            self.modes.splice(place..place, added);
        }
        self.version = CONFIG_VERSION;
        self.speech.window_seconds = self.speech.window_seconds.clamp(10, 30);
        self.audio.max_seconds = self.audio.max_seconds.clamp(5, 3_600);
        self.llm.timeout_ms = self.llm.timeout_ms.clamp(1_000, 120_000);
        self.output.restore_delay_ms = self.output.restore_delay_ms.clamp(50, 5_000);
        if self.modes.is_empty() {
            self.modes = modes::built_in();
        }
        if self.mode(&self.active_mode).is_none() {
            self.active_mode = self.modes[0].id.clone();
        }
        self
    }

    pub fn mode(&self, id: &str) -> Option<&Mode> {
        self.modes.iter().find(|mode| mode.id == id)
    }

    /// The mode for a dictation into `app`: a mode that lists the app wins over
    /// the selected one.
    pub fn mode_for_app(&self, app: Option<&str>) -> &Mode {
        app.and_then(|app| {
            self.modes
                .iter()
                .find(|mode| mode.apps.iter().any(|name| name.eq_ignore_ascii_case(app)))
        })
        .or_else(|| self.mode(&self.active_mode))
        .unwrap_or(&self.modes[0])
    }

    pub fn json_schema() -> serde_json::Value {
        serde_json::to_value(schemars::schema_for!(Config)).unwrap_or_default()
    }
}

fn set_aside(path: &Path) -> Option<PathBuf> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let backup = path.with_extension(format!("broken-{stamp}.json"));
    fs::rename(path, &backup).ok()?;
    Some(backup)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("bolo-config-{}-{name}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        folder.join("config.json")
    }

    // The defaults in the schema are those of Windows.
    #[cfg(windows)]
    #[test]
    fn the_published_schema_is_current() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/bolo.schema.json");
        let published: serde_json::Value = serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap();
        assert!(
            published == Config::json_schema(),
            "out of date; run: bolo-cli schema --out config/bolo.schema.json"
        );
    }

    #[test]
    fn settings_survive_a_round_trip() {
        let path = temporary("roundtrip");
        let mut config = Config::default();
        config.hotkeys.dictate = "RightCtrl".into();
        config.active_mode = modes::RAW.into();
        config.save(&path).unwrap();
        let loaded = Config::load(&path);
        assert!(loaded.problem.is_none());
        assert_eq!(loaded.config, config);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_partial_file_keeps_defaults_for_the_rest() {
        let path = temporary("partial");
        fs::write(&path, "\u{feff}{\"speech\": {\"window_seconds\": 99}}").unwrap();
        let config = Config::load(&path).config;
        assert_eq!(
            config.speech.window_seconds, 30,
            "out of range values are clamped"
        );
        assert_eq!(config.hotkeys, Hotkeys::default());
        assert!(!config.modes.is_empty());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_broken_file_is_kept_and_reported() {
        let path = temporary("broken");
        fs::write(&path, "{ not json").unwrap();
        let loaded = Config::load(&path);
        assert!(loaded.problem.unwrap().contains("kept at"));
        assert_eq!(loaded.config, Config::default());
        let kept = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|entry| fs::read_to_string(entry.unwrap().path()).ok())
            .any(|text| text == "{ not json");
        assert!(kept, "the original text must still exist");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn what_version_1_wrote_by_itself_is_corrected() {
        let path = temporary("version-1");
        fs::write(
            &path,
            r#"{"version": 1, "speech": {"language": "ur"}, "interface": {"start_hidden": true},
                "meetings": {"notes_prompt": "You write meeting notes from a transcript. The transcript may mix Roman Urdu and English.\\nAnd so on."}}"#,
        )
        .unwrap();
        let mut config = Config::load(&path).config;
        assert_eq!(config.speech.language, "auto");
        assert!(!config.interface.start_hidden);
        assert_eq!(config.meetings.notes_prompt, modes::MEETING_NOTES_PROMPT);
        // From now on it is what somebody chose.
        config.speech.language = "ur".into();
        config.interface.start_hidden = true;
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path).config, config);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn older_settings_get_the_new_mode_once() {
        let path = temporary("version-3");
        fs::write(
            &path,
            r#"{"version": 3, "active_mode": "email", "interface": {"overlay_design": "orb"},
                "modes": [{"id": "email", "name": "My email"}, {"id": "edit", "name": "Edit"}]}"#,
        )
        .unwrap();
        let mut config = Config::load(&path).config;
        let ids: Vec<&str> = config.modes.iter().map(|mode| mode.id.as_str()).collect();
        assert_eq!(ids, ["email", modes::AGENT, "edit"]);
        assert_eq!(config.modes[0].name, "My email");
        assert_eq!(config.active_mode, "email");
        assert_eq!(config.interface.overlay_design, OverlayDesign::Orb);
        assert!(config.audio.boost && !config.audio.raise_input_volume);
        // Who deletes it does not get it back.
        config.modes.remove(1);
        config.save(&path).unwrap();
        assert_eq!(Config::load(&path).config, config);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn version_0_3_can_still_read_the_settings() {
        let path = temporary("design-rollback");
        let mut config = Config::default();
        for (design, expected) in [
            (OverlayDesign::Bar, None),
            (OverlayDesign::Orb, Some("orb")),
            (OverlayDesign::Mini, Some("mini")),
        ] {
            config.interface.overlay_design = design;
            config.save(&path).unwrap();
            let disk: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(disk["interface"]["overlay_design"].as_str(), expected);
            assert_eq!(Config::load(&path).config.interface.overlay_design, design);
        }
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
        let text = serde_json::to_value(config).unwrap();
        // It knows no other kinds of modes.
        for mode in text["modes"].as_array().unwrap() {
            assert!(["raw", "fix", "rewrite"].contains(&mode["kind"].as_str().unwrap()));
        }
    }

    #[test]
    fn upgrading_preserves_the_old_design_including_the_implicit_default() {
        for (interface, expected) in [
            ("{}", OverlayDesign::Orb),
            (r#"{"overlay_design":"orb"}"#, OverlayDesign::Orb),
            (r#"{"overlay_design":"mini","glass":false}"#, OverlayDesign::Mini),
        ] {
            let old = format!(r#"{{"version":3,"interface":{interface}}}"#);
            let config = serde_json::from_str::<Config>(&old).unwrap().normalized();
            assert_eq!(config.interface.overlay_design, expected);
            if expected == OverlayDesign::Mini {
                assert!(!config.interface.glass);
            }
        }
        assert_eq!(Config::default().interface.overlay_design, OverlayDesign::Bar);
    }

    #[test]
    fn nothing_that_is_said_leaves_the_computer_by_default() {
        let config = Config::default();
        assert!(!config.network.allow_lan);
        assert!(config.llm.ollama_url.contains("127.0.0.1"));
        assert!(config.llm.llama_cpp_url.contains("127.0.0.1"));
    }

    #[test]
    fn an_app_can_have_its_own_mode() {
        let mut config = Config::default();
        assert_eq!(config.active_mode, modes::CLEAN);
        let slack = config
            .modes
            .iter_mut()
            .find(|mode| mode.id == modes::CHAT)
            .unwrap();
        slack.apps = vec!["slack.exe".into()];
        assert_eq!(config.mode_for_app(Some("Slack.exe")).id, modes::CHAT);
        assert_eq!(config.mode_for_app(Some("notepad.exe")).id, modes::CLEAN);
        assert_eq!(config.mode_for_app(None).id, modes::CLEAN);
    }
}
