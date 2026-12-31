# Bolo بولو

Hold one key, speak Roman Urdu or English, let go. The text appears where your cursor is, in any app.

Bolo is a desktop app written in Rust. Speech recognition, punctuation, rewriting and meeting notes
all run on your own computer. No account, no subscription, no internet needed after the setup.

Upgrading from 0.3 reuses your existing models, settings and history. No new model is needed.

![Dictation workspace with audio controls and recent dictations](docs/images/dictate.jpg)

While you hold the key, a narrow bar shows the audio level, gain, active mode and words so far.
*Settings → General → Design* offers two more: the *Mini*, a small oval of dark glass whose bars are
green while you speak, blue while Bolo writes and red when something went wrong, and the original
glowing *Orb*. On Windows Bolo draws the bar and the mini itself, without a browser. Whoever used the orb
or the mini keeps it after an update.

![Recording a quiet dictation with the bar](docs/images/bar.jpg)
![The Mini while you speak, while it writes and when something is wrong](docs/images/mini.jpg)

## Install on Windows 10 or 11

Open PowerShell and run:

```powershell
irm https://raw.githubusercontent.com/therajpoots/bolo/main/install.ps1 | iex
```

It installs the program for your user, without administrator rights, puts it into the Start menu,
where Windows Search finds it, and starts it. Bolo then asks which models you want. Those that suit
your computer are selected already; they are downloaded once (about 2 GB).

![Choosing the models at the first start](docs/images/setup.jpg)

You need a 64-bit Intel or AMD processor and 8 GB of memory. A graphics card with 4 GB makes it
several times faster; without one, expect several seconds per sentence.

For a small and quick start, choose Telegram's *TinyASR* under *Settings → Models*: 33 MB, about
150 MB of memory, and fast on any processor. It knows English, or Urdu written in Urdu script, but
not Roman Urdu.

### As a Windows package (MSIX)

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/therajpoots/bolo/main/install.ps1))) -Msix
```

Bolo is then a normal Windows app: Windows keeps its files safe and removes everything, including
settings, history and models, when you uninstall it. Settings, history and models of the version
above are taken over.

Windows accepts packages only from publishers it knows. A certificate that every Windows knows costs
money each year, so Bolo has its own, and the command asks an administrator once to trust it. It is
good for packages of Bolo only, not for websites or other certificates. To do it by hand, download
`Bolo.cer` and `bolo-windows-x64.msix` from the [newest release](https://github.com/therajpoots/bolo/releases/latest):

1. Open `Bolo.cer`, press *Install Certificate*, choose *Local Machine*, then *Place all certificates in
   the following store* and *Trusted People*.
2. Open `bolo-windows-x64.msix` and press *Install*.

### New versions

Every half hour, and when you open its window, Bolo looks on GitHub for a new version and downloads
it. As soon as you have not touched the computer for two minutes and Bolo is not busy, the new version
installs itself, and a small window in the corner shows what is new. Your settings, history and models
stay. A dictation, a meeting or a file in progress is never interrupted.

Would you rather decide yourself? Switch off *Settings → About → Install them by themselves*. Then
the small window asks first: install it now, later, or skip that version. `bolo-cli update` does the
same in a terminal.

What is new in every version is part of Bolo, so it can be read without internet: under
*Settings → About*, with *What is new* in the menu of its icon next to the clock, or with
`bolo-cli news`.

<img src="docs/images/update.jpg" width="430" alt="The question whether to install a new version">

### Other ways

| Option of `install.ps1` | |
|---|---|
| `-Suggested` | download the suggested models right away instead of asking |
| `-Commercial` | the same, but only models that may be used for work |
| `-FromSource` | build a copy of this repository |
| `-NoShortcut` | no entry in the Start menu; Windows Search then does not find Bolo |
| `-Uninstall` | remove Bolo |

[macOS and Linux](#macos-and-linux) can be built from source, but are not tested on real desktops yet.

## Use it

1. Click into any text field.
2. Hold **Right Ctrl**. The recording indicator appears.
3. Speak, then let go.

A tap does nothing, so the key keeps working in shortcuts. To choose another key,
open *Settings → Shortcuts*, select the shortcut and press the key you want.

The cursor was somewhere else? What you said is on the clipboard too: click where it belongs and press
*Ctrl+V*. *Settings → Inserting text → Also copy it to the clipboard* switches that off, and then Bolo
puts back what you had copied before.

*Esc* sends away whatever Bolo shows, also while you still hold the key, and nothing is inserted. What
Bolo had understood already is kept in *History*.

No window has to stay open. When you close it, Bolo keeps working next to the clock; Windows may hide
its icon behind the **^** arrow, from where you can drag it out. Right-click it and choose *Quit Bolo* to
end it. *Settings → General → Start with Windows* starts it there every time. With the *Mini*, Bolo itself then
takes about 10 MB of memory, and the models what they need.

### Modes

| Mode | You say | You get |
|---|---|---|
| **Raw** | anything | your exact words, no language model |
| **Clean** (default) | um kal subah 10 baje client ke sath meeting hai to to laptop saath le aana | Kal subah 10 baje client ke sath meeting hai, to laptop saath le aana. |
| **Email**, **Slack / chat** | rough notes | a short message in the language you spoke |
| **Commit / PR note** | user table mein email column pe index add kiya query bohat slow thi | Add index to email column in user table to improve query performance |
| **Markdown** | spoken notes | headings, lists, code |
| **To English** | mujhe lagta hai hum ne galat server pe deploy kar diya hai foran rollback karo | I think we deployed it on the wrong server, please rollback immediately. |
| **Agent prompt** | a task in English or Roman Urdu, including what must not change | a ready-to-paste English instruction for a coding agent; Bolo does not run it |
| **Edit selection** | "is ko thora short kar do" | the selected text, changed |

Switch with *Ctrl+Shift+M*. Every prompt and example can be edited, and you can add your own modes and
tie them to apps. *Vocabulary* holds names to spell your way and replacements such as `pg` → `PostgreSQL`.

In *Clean* and *Slack / chat*, every word stays yours: Bolo takes over punctuation, capitals and
spelling from the language model and puts everything else back as you said it. The other modes may
change the wording, but not lose or invent a number or a "not". If the model is missing, too slow or
fails these checks, Bolo inserts your exact words and says why.

### Language models

*Qwen3.5 2B* is suggested. Under *Settings → Models* you can choose another one:

| Model | Download | Memory | Good at | Keep in mind |
|---|---|---|---|---|
| Qwen3.5 2B | 1.3 GB | 1.8 GB | every mode, Roman Urdu and English | |
| Qwen3.5 0.8B | 533 MB | 0.9 GB | computers with little memory | more of its rewrites are turned away |
| Qwen3.5 4B | 2.7 GB | 3.4 GB | translation and meeting notes | wants a GPU, or patience |
| LFM3 1.7B | 1.1 GB | 1.6 GB | every mode, quick on the processor | less careful with Roman Urdu ("Kal subah, Das baje"); free for companies under $10M a year |

The models under *Cleanup only* were trained for one job: tidying up English dictation, including
what you correct while you speak. Bolo sends each the exact prompt it was trained with. They are small
and quick, but *To English*, *Commit / PR note*, *Agent prompt* and *Edit selection* insert your words
as you said them, the assistant and meeting notes need one of the models above, and in Roman Urdu they
may only add punctuation and capitals where a sentence begins. Whatever else they change there, your
words are inserted as you said them.

What each made of the same two sentences in Bolo's test:

| Model | Download | Memory | "so um i need to send the the report by friday no wait thursday" | Roman Urdu |
|---|---|---|---|---|
| S1-mini by Superwhisper | 484 MB | 1.2 GB | I need to send the report by Thursday. | Title Case, so your words as said |
| Quill 0.8B | 529 MB | 0.8 GB | So I need to send the report by Thursday. | punctuated |
| Quill 2B | 1.3 GB | 1.6 GB | I need to send the report by Thursday. | punctuated as well as Qwen |
| FlowScribe 350M | 366 MB | 0.6 GB | I need to send the report by Thursday. | punctuated |
| Mumble Cleanup | 398 MB | 0.6 GB | I need to send the report by Friday, no wait. Thursday. | joined words, so your words as said |

For comparison, Qwen3.5 2B wrote "So I need to send the report by Friday. No wait, Thursday.": in
*Clean*, every word you say stays.

### Assistant

Choose a key under *Settings → Assistant*. *Ctrl+Space* works well: press both in any order and let go
when you are done. Then say what Bolo should do, in Roman Urdu or English:

| You say | Bolo |
|---|---|
| calculator kholo, open downloads | opens the app or the folder; an app that is open already comes to the front |
| Lahore ka mausam search karo | searches with your browser |
| close Chrome, ye program band karo | says what has unsaved changes, and closes it when you tap the key again |
| type see you at five, Ali ko message likho ke main raste mein hoon | writes your own words where the cursor is |
| notepad kholo aur kal ki meeting ka agenda likho | shows the agenda, and writes it into Notepad when you tap the key again |
| what time is it, aaj kya tareekh hai | tells you |

![The bar shows what Bolo will write and waits for a tap](docs/images/assistant.jpg)

To its questions, a tap of the key or a spoken "yes" or "haan" says yes; *Esc* says no.

The usual commands are understood by fixed rules, at once and the same every time. For everything else
Bolo asks the language model you already have. That model only proposes steps; Bolo decides what is
possible: opening apps, folders and web pages, closing apps as their X does, and writing text into the app
in front. It never opens command lines, runs commands, or deletes, sends or buys anything. What the model
wrote is always shown before it is typed. So is anything you did not say, such as a wrong number, a
different app or the address of a site Bolo does not know; a day or a time it made up becomes a blank
(`___`) for you to fill in. *Write Notepad drafts without asking* skips the question for plain drafts.
Notepad, Word, Excel and other editors get a new document, so a draft never lands in a file that is
open. Anywhere else Bolo writes where the app has its cursor: it cannot pick a chat or a form field for
you. A draft that could not be written is on the clipboard, and every draft is in the History. The
assistant works on Windows only.

### Quiet microphones

*Settings → Microphone → Test* compares the input level with what Bolo receives. The test stops
after 15 seconds and saves nothing. **Boost a quiet microphone** is on by default: the app looks
at speech rather than silence, adds up to 30 dB, and limits loud peaks. It only processes the
microphone, not files or the computer's audio. It cannot recover clipped speech or unmute a mic.

On Windows, **Also raise Windows input volume** is a separate opt-in. During dictation Bolo may
raise the chosen input by up to 12 dB, which other apps can hear. It restores the level afterwards
unless you moved the slider yourself. Meetings and the test never change Windows volume.

### Files and meetings

Drop audio or video files, including WhatsApp voice notes, on *Files*. In *Meetings*, ask the
participants before recording. During the call you can name the meeting, watch the microphone and
system tracks separately, see estimated talk share, and mark moments to return to later.

Afterwards, click the speaker timeline or a marked moment to jump to the words. Listen back if
you kept the recording; search the transcript, rename a remote speaker, edit the notes, or tick
an action item. The *Action items* tab gathers tasks across recent meetings. Export text,
Markdown, subtitles or JSON. Deleting a completed meeting from Bolo also deletes its kept audio;
export what you need first.

![Two live audio tracks with talk share and marked moments](docs/images/live-meeting.jpg)
![Speaker timeline, playback and action items for a completed meeting](docs/images/meeting.jpg)

## Permissions

**Windows**

1. *Settings → Privacy & security → Microphone*: turn on **Microphone access**, **Let apps access your
   microphone** and, at the bottom, **Let desktop apps access your microphone**.
2. If Bolo hears only silence, press the microphone mute key on your keyboard and check *Settings →
   System → Sound → Input*.
3. Other apps need no permission. The exception is programs that run as administrator, such as Task
   Manager: while one of them is in front, Windows hides the key from Bolo. Bolo tells you when that
   happens. To dictate there, press *Settings → Privacy → Permissions*.

**macOS**: *System Settings → Privacy & Security* → allow Bolo under **Microphone** and
**Accessibility** (for pasting), and under **Screen & System Audio Recording** for the other side of
meetings (macOS 14.6 or later).

**Linux**: use an X11 session. Wayland does not let apps listen for a key or type into other windows.
Your user must be able to record from PulseAudio or PipeWire.

`bolo-cli doctor` checks all of this and says what to do.

## Privacy

What you say never leaves your computer. Bolo closes its own network, and on Windows the system itself
enforces that for Bolo and all its helper processes. It opens only while you download a model, to look for
a new version (which you can switch off), or if you allow a language model on your local network.
*Settings → Privacy* shows every connection. Details and how to check it yourself:
[docs/PRIVACY.md](docs/PRIVACY.md).

## Command line

```
bolo-cli setup [--commercial]                  download what this computer needs
bolo-cli doctor                                check hardware, permissions, models
bolo-cli transcribe talk.mp4 --format srt,md   transcribe files
bolo-cli rewrite --mode email "sara ko likho ke invoice attached hai"
bolo-cli assist "calculator kholo"             show what the assistant would do, without doing it
bolo-cli models                                list, --install, --remove, --verify
bolo-cli update                                look for a new version and install it
bolo-cli news [--all]                          what is new in this version, without internet
bolo-cli smoke                                 test the real microphone, models and insertion
```

`smoke` runs eight tests: `mic`, `speech` (offline), `fallback` (Ollama not reachable), `insert`,
`dictation` (key to inserted text), `assistant` (key to a plan that is only rehearsed), `meeting` and
`privacy`. The insertion tests open a small window and use the keyboard for a few seconds.

Settings are one JSON file, described by [config/bolo.schema.json](config/bolo.schema.json). To use
[Ollama](https://ollama.com) or your own llama.cpp server instead of the built-in one, choose it under
*Settings → Rewriting*.

## Build it

```
cargo build --release --workspace
cargo test --workspace
```

Rust 1.95 or newer. On Windows with the GNU toolchain, run `. .\scripts\env.ps1` first.

```
crates/bolo-core      settings, modes, guard against invented text, history, downloads
crates/bolo-audio     microphone, system sound, file decoding
crates/bolo-engine    speech engine and its worker process
crates/bolo-platform  everything that differs between Windows, macOS and Linux
crates/bolo-runtime   dictation, language service, file queue, meetings
crates/bolo-app       the desktop app
crates/bolo-cli       the command line and smoke tests
ui/                   the pages, plain HTML, CSS and JavaScript
packaging/            the MSIX package
```

How it works and why: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Measurements:
[docs/BENCHMARKS.md](docs/BENCHMARKS.md).

To release a version, raise it in `Cargo.toml`, run `cargo check` so that `Cargo.lock` follows, and give
it a section in `CHANGELOG.md`. As soon as that is on `main`, GitHub builds, tests and publishes it. A
merge that leaves the version as it is releases nothing.

### macOS and Linux

```sh
git clone https://github.com/therajpoots/bolo.git
cd bolo
./install.sh --no-models
```

builds from source on Apple Silicon and x86-64 Linux with X11. The key is **F9** there. Use *Settings → Models* if you need a model. The redesign has not been tested on these desktops.

## Known limits

- Roman Urdu has no fixed spelling. The model writes the common Pakistani one; add names it gets
  wrong to *Vocabulary*.
- The language model is small. Read translations and meeting notes before you send them; *parson*
  ("the day after tomorrow" or "the day before yesterday"), for example, sometimes comes out wrong.
- The default speech model may not be used commercially. See [docs/LICENCES.md](docs/LICENCES.md).

## Licence

[MIT](LICENSE). Models and engines have [their own terms](docs/LICENCES.md).
