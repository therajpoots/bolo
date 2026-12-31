# What is new

The part about a version is also shown by Bolo before it installs that version, so it is written for people who use Bolo.

## 0.6.1

- *SpeakoFlow Mini* is no longer offered. It expects rules that Bolo does not have to add punctuation and capitals first, so on its own it wrote "so um i need to send the report by thursday". If you downloaded it, Bolo deletes it to give the space back.
- The models under *Cleanup only* know English, not Roman Urdu. There they may now only add punctuation, and capitals where a sentence begins. Some wrote "Kal Subah Das Baje" or joined words; then your words are inserted as you said them.

## 0.6.0

**New versions install themselves, and seven more language models to choose from.**

- Bolo now installs a new version by itself, once you have not touched the computer for two minutes and nothing is under way, and then shows what is new. Would you rather decide yourself? Switch off *Settings → About → Install them by themselves*.
- What is new in every version is now part of Bolo, so you can read it without internet: under *Settings → About*, with *What is new* in the menu of its icon next to the clock, or with `bolo-cli news`.
- *LFM3 1.7B* by Liquid AI is a new language model for every mode, quick on the processor.
- New under *Settings → Models → Cleanup only*: *S1-mini* by Superwhisper, *SpeakoFlow Mini*, *Quill 0.8B* and *2B*, *FlowScribe 350M* and *Mumble Cleanup*. They were made for one job, tidying up English dictation, and apply what you correct while you speak: "Friday, no, Thursday" becomes "Thursday". They are small and quick, but Roman Urdu only gets punctuation from them, and they cannot translate or write anew, nor plan for the assistant or write meeting notes. Bolo sends each the exact prompt it was trained with.

## 0.5.2

**Telegram's TinyASR: speech recognition in 33 MB.**

- Two new speech models under *Settings → Models*: *TinyASR English* and *TinyASR Urdu*, by Telegram. Each is a 33 MB download, needs about 150 MB of memory and is quick on any processor, with punctuation and capital letters. Two minutes of speech take a few seconds.
- *TinyASR Urdu* writes Urdu in Urdu script, not Roman Urdu. For Roman Urdu, keep *Roman Urdu Turbo*.
- Names and words in your *Vocabulary* help TinyASR as well.

## 0.5.1

**The assistant does what you say, and your words come out clean.**

- *Ctrl+Space* works every time. Before, it only counted if you pressed Ctrl first; the other way round nothing happened, or a dictation began. Now the order does not matter, a slow start does not cost your first word, and Bolo no longer loses the key on a busy computer or in front of programs that run as administrator.
- No more Chinese or Korean words in the middle of a sentence. When the speech model was unsure, it was allowed to guess at random. Bolo no longer lets it.
- Fewer missing words while Blender or a game keeps the computer busy: Windows threw away pieces of the sound before Bolo could take them.
- What you dictate is now also on the clipboard. If the cursor was in the wrong place, just press Ctrl+V where the text belongs. You can switch this off under *Settings → Inserting text*.
- The assistant closes apps: "close Chrome", "ye program band karo". It always asks first and tells you which work is not saved. Before, "chrome band karo" could open Chrome.
- The usual commands now work at once and without the language model: open, close, search, type, folders such as "open downloads", the time and the date. You can give several at once: "calculator band karo aur notepad kholo".
- Say "type" or "likho ke", and your own words are written, not an answer to them. Say "yes" or "haan" instead of tapping the key.
- The assistant no longer makes up days and times in a letter. It leaves a blank for you to fill in.
- *Esc* stops the assistant while it thinks, and the next dictation no longer waits for it.
- No more stray "and?" in the middle of long dictations.
- Bolo looks for a new version every half hour and when you open its window, not just once a day.

## 0.5.0

- *Assistant*: hold a second key and tell Bolo what to do, in Roman Urdu or English: "notepad kholo aur kal ki meeting ka agenda likho", "calculator kholo", "Lahore ka mausam search karo". It opens apps and web pages and writes text, and shows you what it will write before it does. Choose the key under *Settings → Assistant*. It uses the language model you already have, and works on Windows.
- The bar no longer needs a browser on Windows. Bolo draws it itself, as it does the mini.
- "Saadhe" is understood in every spelling: "saadhe teen hazaar" is 3,500, "saade nau baje" is 9:30.

## 0.4.1

- Windows Search now finds Bolo when you type its name, and it is listed under *All apps* in the Start menu. Its entry there carries Bolo's own app ID, which Windows needs to treat it as an app. Bolo keeps that entry in order whenever it starts: it makes it again if it is missing, and points it to Bolo if you moved its folder.
- If Bolo still does not show up, sign out of Windows and back in. Windows sometimes takes new apps into its search only then.

## 0.4.0

**A quieter workspace for dictation and meetings.**

- Quiet microphone? Bolo can boost your voice without changing your Windows input volume. Compare the levels under *Settings → Microphone*.
- See both sides of a meeting as it happens. Mark a moment, find it in the transcript, and play it back. Follow up from the *Action items* tab.
- Choose *Agent prompt* to turn a spoken request into instructions for a coding agent. It uses the language model you already have.
- A slim *Bar* shows your voice, the mode, the time and your words. New installations start with it; if you used the orb or the mini, you keep it. Choose under *Settings → General → Design*.
- Deleting a completed meeting also deletes its kept recording. Older settings and installed models are reused.

## 0.3.0

**A small, quiet design, and Bolo got much lighter.**

- The *Mini*: instead of the orb, a small oval of dark glass appears. Its bars are dark green while you speak, blue while Bolo writes, and red when something went wrong. Choose it under *Settings → Design*, where you also decide between the top and the bottom of the screen.
- *Esc* sends away whatever Bolo shows: while you speak, while it writes, or a message. Nothing is inserted then, and what Bolo had understood already is kept in *History*.
- With the Mini and a closed window, Bolo takes about 10 MB of memory instead of 280 MB, not counting the models. Before, a browser engine was always running for its windows.
- Switching the mode while you speak no longer hides that Bolo still listens.

## 0.2.3

- Bolo finds new versions also where many people share one internet address, as they do with many providers. GitHub allows such an address only 60 questions an hour, and Bolo had to try again later. It now asks in a way that has no such limit.

## 0.2.2

**Meeting notes you can rely on more.**

- Bolo now reads a meeting a few sentences at a time, puts them into English first, and collects decisions, tasks and open questions as it goes. Before, a task could end up with the wrong person or go missing, above all when Urdu was spoken.
- Tell Bolo your name under *Meetings*, and the notes say what you promised. Without it Bolo uses the name of your Windows account.
- *Write again* makes new notes for a meeting from before.
- The notes of a meeting are no longer written in orange.

## 0.2.1

- Hinglish Swift, the small speech model for old computers, works. Before, it only said "unsupported language".
- The Windows package starts again by itself after an update. Before, Windows closed Bolo to install the new version and left it closed.
- Meetings with *Tell the others apart*: everybody's words are on lines of their own, also when people answer each other quickly. Before, two of them could end up under one name.
- Meeting notes and *To English* know the days: "saumwar ko" is on Monday, "jumme tak" is by Friday. Below the notes Bolo points out a day or a number that nobody said.

## 0.2.0

**Bolo keeps itself up to date, comes as a Windows package, and lets you choose its models.**

- New versions: once a day Bolo asks GitHub whether there is one, gets it ready and shows you what is new. You choose: install it now, later, or skip that version. *Settings → Updates* switches this off.
- First start: choose the speech model, the language model (or none) and speaker detection yourself. Those that suit your computer are selected already. You can dictate as soon as the speech model is there, while the rest is still on its way.
- There is an MSIX installer. Bolo is then a normal Windows app that Windows installs, updates and removes completely.
- Closing the window leaves Bolo next to the clock, and the first time it says so. *Quit Bolo* in the menu of its icon ends it. With *Start with Windows* it waits there without opening a window.
- Whisper Large v3 Turbo finds out by itself which language you speak, or you name it in the settings. Before, it took everything for Urdu.

## 0.1.2

**Every word stays yours, and it stays fast while other programs use the graphics card.**

- *Clean* and *Slack / chat* accept punctuation, capitals and spelling from the language model and put every other word back as you said it. Before, "dus tareekh" (the 10th) could become "dusri tareekh" (the 2nd).
- *Email*, *To English* and the other rewriting modes may no longer lose or invent a number, lose a "not", or name a weekday or month nobody said. Bolo works out Urdu numbers such as "dhai lakh" itself.
- With other programs using the card at 100 %, a dictation takes 1.0 to 1.3 s instead of up to 5.5 s. If they fill its memory, the language model moves to the processor and back by itself.
- While a program that runs as administrator is in front, Windows hides the key from Bolo. Bolo now says so and can restart itself as administrator.
- Fixed: the first request to your own Ollama or llama.cpp server failed; notes of very long meetings could be cut off; long dictations ran into the time limit.

## 0.1.1

- Bolo says when a program that runs as administrator keeps the key from it.
- Dictation goes first on a graphics card that other programs keep busy.

## 0.1.0

The first version: hold a key and dictate Roman Urdu or English into any app, eight modes, files, meetings with notes, a searchable history. All of it offline.
