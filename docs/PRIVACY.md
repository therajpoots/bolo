# Privacy

Everything happens on your computer: speech, rewriting, meeting notes, history. There is no account,
no telemetry and no crash report. Nothing you say or write ever leaves it.

## What can use the network

| What | When | Where |
|---|---|---|
| Downloading models and engines | only when you press Download or run `bolo-cli setup` | `huggingface.co` and `github.com` and their download servers |
| Looking for a new version of Bolo, and downloading it | after the start, then every half hour and when you open the window, unless you switch it off under *Settings → About* | `github.com` and its download servers; `api.github.com` if that does not work |
| Your own Ollama or llama.cpp server | only if you choose it | this computer; the local network only after *Settings → Privacy → Allow local network* |

Nothing else, and three independent locks enforce it.

1. **Bolo's own code.** Every connection goes through `crates/bolo-core/src/net.rs`, which decides by
   the address that is really connected to, after name resolution and redirects. Public addresses are
   refused even if a local name points to them. Downloads are pinned to one revision and checked
   against SHA-256.
2. **Windows.** Bolo, its engines and the browser engine that draws the window all run in a job object
   whose outgoing traffic to other computers is limited to one byte per second, which is not enough
   for a single packet. It opens only while something in the table above is being fetched or while you
   allow the local network, and then only for the app itself. No administrator rights are needed.
3. **The browser engine.** WebView2 likes to talk to Microsoft on its own, including with the account
   Windows is signed in with. Those parts are switched off, and the pages may load nothing from
   outside.

On macOS and Linux the first and third lock apply, not the second.

One thing is outside Bolo's control: *names* are looked up by Windows' own DNS service, so a lookup
could still happen where a connection cannot.

When you tell the assistant to open a page or to search, it hands the address to your browser, as if you
had typed it there. Your browser then talks to that site, and a search goes to Google unless you change
`assistant.search` in `config.json`. Bolo itself sends nothing, and the plan is made on your computer.

## New versions

The question to GitHub is "what is the newest release of Bolo?" and nothing else. It contains the
version you have, and GitHub sees your internet address, as with every web page. If there is a newer
one, Bolo downloads it (about 12 MB), compares it with the SHA-256 checksum published with it, and
shows you what is new. It is installed only when you press *Install now*. If the newer version needs
a newer speech or language engine, Bolo downloads that after the update.

## Check it yourself

- *Settings → Privacy* shows the connections of Bolo and all its helpers right now.
- `bolo-cli smoke privacy` runs both models, lists every socket and tries a real connection to the
  internet, which must fail.
- Pull the network cable. Nothing changes.

## What is stored

All of it is in one folder (*Settings → About → Your data → Open folder*). It is usually `%LOCALAPPDATA%\Bolo`;
if you installed the MSIX package, Windows chooses the folder and removes it together with Bolo.

| File | Content |
|---|---|
| `history.db` | Dictations, transcripts, meeting marks and notes. Can be switched off, deleted, or cleared after some days. |
| `config.json` | Settings, modes and words |
| `recordings` | Meeting tracks and `about.json` (title and marks). If keeping audio is off, the tracks are removed after processing. Deleting a completed meeting or clearing history from the app removes its kept tracks too. Dictations are not kept unless you ask for it. If recognition fails, the audio is saved here so nothing is lost. |
| `input-volume.json` | Only while Bolo has raised Windows input volume: the device and levels needed to restore it, including after a crash. |
| `models`, `engines` | Downloads |
| `logs` | Messages of the language engine about loading and speed, not your text |
| `updates`, `memory.json` | A new version that waits for your answer, and what you answered |

What you dictate is also copied to the clipboard, so that you can paste it again if it went to the
wrong place. Windows then keeps it in the clipboard history (`Win+V`) and, if you use that, syncs it to your
other devices, like everything you copy. *Settings → Inserting text → Also copy it to the clipboard*
switches this off. Then the text is on the clipboard for about a second while it is pasted, marked so that
Windows does neither, and what you had copied before is put back.

## The keyboard

To notice a held key such as Right Ctrl, or keys that are held together such as Ctrl+Space, Bolo has to use a
Windows keyboard hook. It compares key codes with those keys and keeps nothing. For a function key there is
no hook, and Windows itself reports only that key, except while the bar, the orb or the mini is on the screen:
then the hook is there for *Esc*, which sends them away.

## The screen

The optional clear glass of the *Mini* takes on the colours next to it. For that, Bolo looks at the strip of screen on
both sides of the oval about three times a second while it is shown, and keeps eight average colours of
each side, in memory only and only until the next look. Nothing can be read in them. *Settings →
General → Clear glass* switches it off.

The *Test* button in *Settings → Microphone* measures up to 15 seconds of audio in memory. It does
not transcribe, save audio, or change system input volume.

## Recording other people

Meetings record everything your computer plays. Tell the others, and check the law where you live.
