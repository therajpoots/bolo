# How Bolo is built

Bolo is one Rust workspace that produces two programs: `bolo` (the desktop app) and `bolo-cli` (the
same features without a window, plus diagnostics).

## Processes

```
bolo                     window, tray, shortcut, overlay, dictation, history
├── bolo --speech-worker     live dictation          (transcribe.cpp, GPU or CPU)
├── bolo --speech-worker     files and meetings      (low priority, only while needed)
├── llama-server             rewriting and notes     (llama.cpp, own port and key, 127.0.0.1)
└── WebView2 / WKWebView     draws the window and the orb   (only while there is one)
```

Speech recognition and the language model never run inside the app itself. If a model crashes or
runs out of memory, the app survives, says so and tries again on the CPU. Unloading a model means
ending its process, which returns every byte.

Files and meetings use their own worker at low priority and pause while you dictate, so a two-hour
recording never delays a sentence.

## One dictation

1. The key goes down. After 160 ms it counts as *held*; a tap or a key combination never opens the
   microphone. If the microphone is still open from the last dictation, sound is kept from the very
   first moment.
2. The bar, the orb or the mini appears at the top of the screen. Audio goes to the speech worker every
   100 ms, where a small voice detector marks speech.
3. In every pause the worker transcribes ahead ("draft"). If nothing more is said, the draft is
   already the answer when the key is released. Long speech is finalised at pauses on the way.
4. Key up: the last piece is transcribed.
5. Unless the mode is Raw, the text goes to the language model. The reply is compared with what was
   said (see below). Model missing, slow or wrong: the exact words are used.
6. The text is pasted at the cursor. It stays on the clipboard, or what was there before is put back,
   as the settings say.
7. The result is stored in SQLite.

One thread owns the state of a dictation and reacts to messages, so there are no locks to get wrong.

### Quiet inputs and meetings

`bolo-audio::boost` tracks the louder syllables of speech above a rolling noise floor. It targets
−20 dBFS, leaves normally levelled speech alone, limits software gain to 30 dB and rounds off
peaks. A short buffer lets the first dictation use the measured gain too. The optional Windows
endpoint adjustment in `bolo-runtime::boost` is separate: it never unmutes an input, applies only
to dictation, and remembers the previous setting for restoration. The microphone test and
meeting recorder use software gain only.

The meeting recorder stores separate WAV tracks and, beside them, a small `about.json` with the
title and marks. Completion writes the segments and marks into SQLite. Live waveforms reflect
levels; the final speaker strip is calculated from transcript times. For playback, the main
window requests byte ranges from a local `recording:` protocol addressed by history ID. It mixes
the two tracks on demand rather than creating another large audio file. No web server is needed.

## Not making things up

Small models answer questions instead of writing them down, translate, or add facts. Three layers
prevent that (`crates/bolo-core/src/guard.rs`):

- Transcripts are passed as data between tags, with worked examples, at temperature 0.
- In *fix* modes such as *Clean*, the model's answer is only a proposal
  (`crates/bolo-core/src/repair.rs`). It is lined up with the speech word by word. Punctuation,
  capitals, spelling, joined words, digits with the right value, and dropped fillers and repeats are
  accepted. Every other word is put back, because small models turn *dus tareekh* (the 10th) into
  *dusri tareekh* (the 2nd). Roman Urdu has no fixed spelling, so words are compared by consonants
  and endings: `waqt` equals `vakt`, but `gaya` is not `gayi`.
- *Rewrite* modes such as *Email* and *To English* may change the wording. Urdu number words become
  digits before the model sees them (`numbers.rs`), because small models translate *dhai lakh*
  (250,000) as 100,000. The result may not invent or lose a number, lose a "not", contain dates or
  addresses nobody said, copy from the prompt's examples, or switch the language where it should
  stay. If it does, the model is asked once more without the examples.

If a check fails, you get your exact words and a short explanation.

## The assistant

A second key to hold turns speech into a command (`hotkeys.assistant`; there is none until the user
chooses one). It goes the way of a dictation until there is a transcript. Then:

1. **Plan.** The usual commands, such as "open Chrome" and "chrome band karo", are understood by rules
   (`crates/bolo-core/src/commands.rs`): at once, and the same every time. For all others the language model
   answers with JSON (`crates/bolo-core/src/assistant.rs`), and the server is given a schema that allows
   nothing else. It has five steps: open an app of the Start menu, write, open a web page, search the web,
   close an app. Urdu numbers and days become digits and English names first.
2. **Check.** Bolo reads the plan strictly. A step that is not one of the five, a command line, or an
   address that is not of the web spoils the whole plan. If the model repeats one of its examples, opens
   what should be closed, or closes what nobody wanted closed, it is asked again without the examples.
   Numbers, days, apps and sites that nobody said are noted as doubts. A day or a time that the model does not
   leave out becomes a blank.
3. **Ask.** Whatever the model wrote is shown before it is typed, and so is every doubt that is left after
   the model had a second try. Closing an app is always asked about, with the unsaved work that its title
   gives away. A tap of the same key or a spoken "yes" says yes, Esc says no; another command, or 25 seconds
   without an answer, mean no too. If the key is held but nothing is said, the question comes again. The
   user's own words after "type" need no question, and new Notepad drafts without a doubt can skip it if the
   user allows that.
4. **Do.** `crates/bolo-runtime/src/assistant.rs` starts the app outside Bolo's own network lock, helps
   its window to the front if Windows holds it back, and writes only when it has stayed there. It never
   writes into a terminal, into Bolo or into a web page. An editor has to show a new document first: Word
   and PowerPoint are started with one, the others get Ctrl+N, and the title of the window tells whether
   that worked. If something is not as expected, it stops, and the text is on the clipboard. An app is closed
   as its X does it, so it can still ask whether to save. Escape stops it at any time.

The model never chooses keys, programs by path, or commands. Whoever wants another step has to add it in
Rust, with its own checks. `bolo-cli assist` shows a plan without doing it, and `bolo-cli smoke assistant`
rehearses all four stages with the real models.

## Crates

| Crate | What it does |
|---|---|
| `bolo-core` | Settings, modes, vocabulary, prompts, the guard, language-model client, history (SQLite with full-text search), exports, model catalogue, downloads, network policy. No operating-system code. |
| `bolo-audio` | Microphone and system sound, resampling, decoding files, crash-safe recordings |
| `bolo-engine` | Loads the transcribe.cpp library at run time, cuts speech into pieces, worker protocol |
| `bolo-platform` | Everything that differs between systems, behind one trait (`Desktop`) |
| `bolo-runtime` | Puts it together: dictation, language service, file queue, meetings, setup |
| `bolo-app` | Windows, tray, commands for the pages in `ui/` |
| `bolo-cli` | Command line and smoke tests |

The interface in `ui/` is plain HTML, CSS and JavaScript without a build step. Serve the folder with
any static web server to work on it with sample data; see the first lines of
`ui/scripts/preview.js`.

## Platform adapters

| | Windows 10/11 | macOS (Apple Silicon) | Linux (X11) |
|---|---|---|---|
| Key to hold | any modifier, combination, Caps Lock or function key | function key or combination | function key or combination |
| Insert text | clipboard + `SendInput`, or typing | clipboard + Cmd+V, or typing | clipboard + Ctrl+V, or typing |
| Clipboard restore, if wanted | all formats | text | text |
| Selected text | UI Automation, then Ctrl+Insert | Cmd+C | Ctrl+C |
| System sound in meetings | WASAPI loopback | Core Audio tap (14.6+) | PulseAudio/PipeWire monitor |
| Speech and language engine | CPU, Vulkan | Metal | CPU, Vulkan |
| Network lock by the system | job object | no | no |
| Goes first on a busy graphics card, makes way on a full one | yes | no | no |
| Tested on a real desktop | yes | **no**, compiled only | **no**, compiled only |

## Choices worth explaining

- **transcribe.cpp instead of whisper.cpp or faster-whisper.** One 18 MB library runs Whisper,
  Parakeet, voice detection and speaker detection on any GPU. The CUDA build of whisper.cpp is
  735 MB, and faster-whisper needs Python.
- **A shorter window for Whisper.** Whisper always computes 30 seconds, even for three words.
  Dictation uses a 15-second window by changing eight bytes in the model's header
  (`crates/bolo-engine/src/gguf.rs`). That halves the wait at no loss for clean speech; see
  [BENCHMARKS.md](BENCHMARKS.md).
- **Cuts at pauses.** Whisper tends to stop at a long pause and leave out what follows. Pieces end at
  long pauses, and a file's transcript is checked against the voice detector: if the model stopped
  early, the rest is transcribed again.
- **Meetings in small steps.** Speakers are told apart first, so that a piece of speech ends where
  another person takes over and no line has the words of two people. The notes are written from eight
  turns at a time, in English; see [BENCHMARKS.md](BENCHMARKS.md#meeting-notes).
- **First in line on the graphics card.** While another program keeps the card busy, Windows shares
  it out, and a dictation took up to seven times longer. So Bolo asks Windows to do the live speech
  worker's work first, and the language model's while somebody waits for a sentence. Files, meetings
  and notes wait their turn. A card that also draws a screen is left alone, because everything on
  that screen would stutter. *Settings → Speech → Go first on the graphics card* turns it off.
- **A full graphics card.** When programs want more memory than a card has, Windows moves some of it
  to normal memory, and a model that lost its place is ten times slower. So the speech model loads
  first and is marked as important. The language model only goes to the card if there is room by
  Windows' own count, because the graphics driver also promises memory that others will not give up.
  Bolo keeps looking: if other programs fill the card later, the language model moves to the
  processor within seconds, and back when there is room.
- **Keys held together.** `RegisterHotKey` reports Ctrl+Space only if Ctrl goes down first. Fingers are
  not that orderly, and with Right Ctrl as the key for dictating, the wrong thing began. So a keyboard hook
  looks at both keys (`crates/bolo-platform/src/windows/keys.rs`): the order does not matter, nor which one
  is let go first, and a dictation that has just begun turns into a command without losing a word. Windows
  silently removes the hook of a program that was once too slow, so it is renewed every 15 seconds and its
  thread goes before others.
- **Never at random.** When Whisper is unsure, the usual second try picks words more and more by chance. That
  put Korean and Chinese into the middle of English sentences. Bolo always takes the likeliest word. If a
  transcript goes round in circles or has letters the model was never meant to write, it listens again without
  the hints, then a little less strictly, and keeps the best (`listen` in `crates/bolo-engine/src/worker.rs`).
- **Two seconds of patience.** By default Windows keeps about 20 ms of sound for a program. While Blender
  renders with every processor, that is not enough, and pieces of a sentence are gone. Bolo asks for two
  seconds. In a test with stalls of 300 ms, 98 % of the sound arrived instead of 59 %.
- **Programs that run as administrator.** Windows hides every key from Bolo while one of them is in
  front, so holding the key would silently do nothing. Bolo notices such a program, says so once, and
  offers to restart itself as administrator. A combination such as Ctrl+Space still works there.
- **The bar and the mini are drawn without a browser.** As a page, seven moving bars took half a
  processor core and kept a browser engine with 270 MB in memory all day. On Windows Bolo now calculates
  the pictures itself (`crates/bolo-app/src/bar` and `crates/bolo-app/src/mini`), in a window that exists
  only while there is something to see. `cargo test -p bolo-app -- --ignored pictures` writes pictures of
  the bar in all its states. Optional clear glass samples colours beside the mini. The main window and the
  bar do not sample the screen.
- **A closed window is let go.** After a minute Bolo gives up its page and with it the browser engine.
  Opening it again takes about a second. The orb is a page too: whoever chooses it keeps the engine. On
  other systems all three designs are pages.
