"""Holds the keys, speaks, and presses Escape at every moment, as a user would.

    python test_overlay.py <folder with bolo.exe and bolo-cli.exe>
    python test_overlay.py <folder> count    only counts how often Ctrl+Space works

For a computer that nobody uses: it takes the keyboard and the mouse for a few
minutes. A recording stands in for the voice, and a small server for a slow
language model. .github/workflows/release-test.yml runs it.
"""

import ctypes
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from ctypes import wintypes
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from devtools import ENVIRONMENT, find_page

user32 = ctypes.WinDLL("user32")
user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))

RECORDING = Path(__file__).resolve().parents[1] / "audio" / "roman-urdu.flac"
KEY_UP, EXTENDED = 2, 1
RIGHT_CTRL = (0xA3, EXTENDED)
F8 = (0x77, 0)
SPACE = (0x20, 0)
CTRL, SHIFT, M, ESCAPE = (0xA2, 0), (0xA0, 0), (0x4D, 0), (0x1B, 0)
SLOW = 6
PORT = 8099


def check(what, condition, detail=""):
    if not condition:
        raise SystemExit(f"FAILED  {what} {detail}")
    print(f"ok      {what}", flush=True)


def wait_for(what, condition, seconds=10.0, detail=lambda: ""):
    begun = time.monotonic()
    while time.monotonic() - begun < seconds:
        if condition():
            check(f"{what} ({time.monotonic() - begun:.1f} s)", True)
            return
        time.sleep(0.02)
    check(f"{what} within {seconds:.0f} s", False, detail())


# ---- The keyboard, the mouse and other windows ------------------------------


def press(key):
    user32.keybd_event(key[0], user32.MapVirtualKeyW(key[0], 0), key[1], 0)


def let_go(key):
    user32.keybd_event(key[0], user32.MapVirtualKeyW(key[0], 0), key[1] | KEY_UP, 0)


def tap(*keys):
    for key in keys:
        press(key)
    time.sleep(0.05)
    for key in reversed(keys):
        let_go(key)


def click(x, y):
    user32.SetCursorPos(x, y)
    user32.mouse_event(2, 0, 0, 0, 0)
    user32.mouse_event(4, 0, 0, 0, 0)


def hold(first, second, gap, seconds, slip=0.0, first_up=None):
    """Hold two keys together. `slip` is how much sooner one finger is up."""
    first_up = first_up or second
    press(first)
    time.sleep(gap)
    press(second)
    time.sleep(seconds)
    let_go(first_up)
    time.sleep(slip)
    let_go(first if first_up is second else second)


def clipboard():
    """The text on the clipboard."""
    script = "Get-Clipboard -Raw"
    done = subprocess.run(["powershell", "-NoProfile", "-Command", script], capture_output=True, text=True, encoding="utf-8")
    return done.stdout.strip()


def set_clipboard(text):
    subprocess.run(["powershell", "-NoProfile", "-Command", f"Set-Clipboard '{text}'"], check=True)


def windows_called(title):
    """Whether they are visible, and left, top, width and height."""
    found = []

    def look(window, _):
        name = ctypes.create_unicode_buffer(200)
        user32.GetWindowTextW(window, name, 200)
        if name.value == title:
            area = wintypes.RECT()
            user32.GetWindowRect(window, ctypes.byref(area))
            place = (area.left, area.top, area.right - area.left, area.bottom - area.top)
            found.append((bool(user32.IsWindowVisible(window)), place))
        return True

    kind = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    user32.EnumWindows(kind(look), 0)
    return found


def texts_in_notepad():
    """What stands in each window of the real Notepad, by its title."""
    LENGTH, TEXT = 0x000E, 0x000D
    found = {}

    def look(window, _):
        title = ctypes.create_unicode_buffer(200)
        user32.GetWindowTextW(window, title, 200)
        if title.value.endswith("Notepad") and user32.IsWindowVisible(window):
            parts = []

            def look_inside(part, _):
                size = user32.SendMessageW(part, LENGTH, 0, 0)
                content = ctypes.create_unicode_buffer(size + 1)
                user32.SendMessageW(part, TEXT, size + 1, content)
                parts.append(content.value.replace("\r\n", "\n").replace("\r", "\n"))
                return True

            user32.EnumChildWindows(window, kind(look_inside), 0)
            found[title.value] = "\n".join(parts)
        return True

    kind = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    user32.EnumWindows(kind(look), 0)
    return found


def overlays():
    """What Bolo shows above the other windows right now."""
    shown = [place for is_visible, place in windows_called("Bolo status") if is_visible]
    if len(shown) > 1:
        raise SystemExit(f"FAILED  only one of the designs is ever seen: {shown}")
    return shown


def photograph(name):
    """For whoever reads the result; the tests do not need it."""
    try:
        from PIL import ImageGrab
    except ImportError:
        return
    folder = Path("pictures") / "overlay"
    folder.mkdir(parents=True, exist_ok=True)
    width = user32.GetSystemMetrics(0)
    area = (width // 2 - 260, 0, width // 2 + 260, 200)
    ImageGrab.grab(area, include_layered_windows=True).save(folder / f"{name}.png")


class Notepad:
    """A window to dictate into. It notes what it gets, also Escape."""

    def __init__(self, folder):
        self.file = folder / "notepad.json"
        self.process = subprocess.Popen([sys.executable, __file__, "--notepad", str(self.file)])
        is_open = lambda: self.file.exists() and any(visible for visible, _ in windows_called("Dictate here"))
        wait_for("there is a window to write in", is_open, 20)
        time.sleep(0.5)
        self.focus()

    def focus(self):
        [(_, (left, top, width, height))] = windows_called("Dictate here")
        click(left + width // 2, top + height // 2)
        time.sleep(0.3)

    def read(self):
        for _ in range(50):
            try:
                return json.loads(self.file.read_text(encoding="utf-8"))
            except (ValueError, OSError):
                time.sleep(0.01)
        raise RuntimeError("The window does not answer.")

    def text(self):
        return self.read()["text"].strip()

    def spaces(self):
        return self.read()["text"].count(" ")

    def escapes(self):
        return self.read()["escapes"]


def be_notepad(file):
    import tkinter

    window = tkinter.Tk()
    window.title("Dictate here")
    window.geometry("520x240+240+420")
    window.attributes("-topmost", True)
    field = tkinter.Text(window, font=("Segoe UI", 12))
    field.pack(fill="both", expand=True)
    escapes = 0

    def on_escape(_):
        nonlocal escapes
        escapes += 1

    field.bind("<Escape>", on_escape)

    def report():
        state = json.dumps({"text": field.get("1.0", "end"), "escapes": escapes})
        fresh = Path(f"{file}.new")
        fresh.write_text(state, encoding="utf-8")
        try:
            fresh.replace(file)
        except OSError:
            pass
        window.after(50, report)

    report()
    window.mainloop()


# ---- The language model -----------------------------------------------------


class SlowModel(BaseHTTPRequestHandler):
    """Answers like llama.cpp's server, but takes its time."""

    asked = threading.Event()
    delay = SLOW
    reply = "Too late."
    # When somebody hung up before the answer was ready.
    left_alone = threading.Event()

    @classmethod
    def start(cls):
        server = ThreadingHTTPServer(("127.0.0.1", PORT), cls)
        threading.Thread(target=server.serve_forever, daemon=True).start()

    def answer(self, content):
        body = json.dumps(content).encode()
        try:
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        except OSError:
            pass

    def do_GET(self):
        self.answer({"status": "ok", "data": [{"id": "slow"}]})

    def do_POST(self):
        request = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        # Getting ready asks for no more than ten.
        if json.loads(request).get("max_tokens", 0) > 10:
            self.asked.set()
            end = time.monotonic() + self.delay
            self.connection.settimeout(0.05)
            while time.monotonic() < end:
                try:
                    if self.connection.recv(1) == b"":
                        self.left_alone.set()
                        return
                except TimeoutError:
                    pass
                except OSError:
                    self.left_alone.set()
                    return
            self.connection.settimeout(None)
        self.answer({"choices": [{"message": {"content": self.reply}, "finish_reason": "stop"}]})

    def log_message(self, *_):
        pass


# ---- Bolo -------------------------------------------------------------------


class Bolo:
    def __init__(self, folder):
        self.folder = folder
        self.process = None

    def start(self, *arguments, **changes):
        self.stop()
        settings = {
            "version": 3,
            "hotkeys": {"dictate": "RightCtrl", "behavior": "hold", "next_mode": "Ctrl+Shift+M"},
            "audio": {"microphone": f"file:{RECORDING}", "sounds": False},
            "speech": {"model": "hinglish-swift", "device": "cpu"},
            "llm": {"provider": "off"},
            "interface": {"overlay_design": "mini"},
            "updates": {"automatic": False},
            "active_mode": "raw",
        }
        for section, change in changes.items():
            settings[section] = {**settings.get(section, {}), **change} if isinstance(change, dict) else change
        (self.folder / "data" / "config.json").write_text(json.dumps(settings), encoding="utf-8")
        self.process = subprocess.Popen(
            [self.folder / "bolo.exe", *arguments], cwd=self.folder, env={**os.environ, **ENVIRONMENT}
        )

    def stop(self):
        if self.process:
            subprocess.run(["taskkill", "/PID", str(self.process.pid), "/T", "/F"], capture_output=True)
            self.process.wait()
            time.sleep(1)

    def helpers(self):
        """Names of all processes that belong to it."""
        script = (
            "$all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId, Name;"
            f"$family = @({self.process.pid});"
            "do { $before = $family.Count;"
            " $family = @($all | Where-Object { $family -contains $_.ParentProcessId -or $family -contains $_.ProcessId }"
            " | ForEach-Object ProcessId) } while ($family.Count -gt $before);"
            "$all | Where-Object { $family -contains $_.ProcessId } | ForEach-Object Name"
        )
        done = subprocess.run(["powershell", "-NoProfile", "-Command", script], capture_output=True, text=True)
        return done.stdout.split()

    def has_browser(self):
        return any("webview" in name.lower() for name in self.helpers())

    def history(self):
        with sqlite3.connect(self.folder / "data" / "history.db") as database:
            return database.execute("SELECT raw_text, final_text, notice FROM entries ORDER BY id").fetchall()

    def modes(self):
        with sqlite3.connect(self.folder / "data" / "history.db") as database:
            return [mode for (mode,) in database.execute("SELECT mode FROM entries ORDER BY id")]


def speak(seconds, key=RIGHT_CTRL):
    """Hold the key so long. The overlay has to be there soon."""
    press(key)
    wait_for("the overlay appears", overlays, 3)
    time.sleep(seconds)


def goes_away(when):
    tap(ESCAPE)
    wait_for(f"Escape sends it away {when}", lambda: not overlays(), 1.5)


def nothing_follows(notepad, before, seconds):
    """Nothing is inserted, and nothing is shown again."""
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if overlays() or notepad.text() != before:
            check("and nothing follows", False, f"{overlays()} {notepad.text()!r}")
        time.sleep(0.05)
    check("and nothing follows", True)


def test_dictation(bolo, notepad):
    bolo.start("--hidden")
    # The first time, the model has to be loaded.
    time.sleep(8)
    notepad.focus()
    speak(2.5)
    photograph("speaking")
    [(_, _, width, height)] = overlays()
    check("it is small", width < 330 and height < 160, f"{width} x {height}")
    let_go(RIGHT_CTRL)
    wait_for("the words arrive", notepad.text, 60)
    print(f"        {notepad.text()!r}")
    wait_for("and it leaves by itself", lambda: not overlays(), 3)
    check("no browser is needed for all that", not bolo.has_browser(), " ".join(bolo.helpers()))


def test_bar(bolo, notepad):
    # Before version 4 of the settings there was no bar.
    bolo.start("--hidden", version=4, interface={"overlay_design": "bar"})
    time.sleep(8)
    notepad.focus()
    before = notepad.text()
    speak(3.0)
    photograph("bar")
    [(_, _, width, height)] = overlays()
    check("the bar is wide and low", 400 < width < 480 and height < 130, f"{width} x {height}")
    let_go(RIGHT_CTRL)
    wait_for("the words arrive with the bar too", lambda: notepad.text() != before, 60)
    wait_for("and the bar leaves by itself", lambda: not overlays(), 3)
    check("no browser is needed for the bar", not bolo.has_browser(), " ".join(bolo.helpers()))


def test_escape(bolo, notepad):
    bolo.start("--hidden")
    time.sleep(8)
    notepad.focus()
    before, entries, escapes = notepad.text(), len(bolo.history()), notepad.escapes()

    speak(1.5)
    goes_away("while the key is still held")
    nothing_follows(notepad, before, 0.6)
    let_go(RIGHT_CTRL)
    nothing_follows(notepad, before, 3)

    speak(2.0)
    let_go(RIGHT_CTRL)
    time.sleep(0.08)
    goes_away("while it listens to the end")
    nothing_follows(notepad, before, 6)
    check("the program in front did not get these", notepad.escapes() == escapes)
    check("a dictation that was stopped early leaves no trace", len(bolo.history()) == entries)

    tap(ESCAPE)
    wait_for("afterwards Escape belongs to the program in front", lambda: notepad.escapes() == escapes + 1, 2)

    tap(CTRL, SHIFT, M)
    wait_for("another mode says its name", overlays, 3)
    time.sleep(0.4)
    photograph("mode")
    goes_away("with words in it")


def test_rewriting(bolo, notepad):
    bolo.start(
        "--hidden",
        llm={"provider": "llama_cpp", "llama_cpp_url": f"http://127.0.0.1:{PORT}", "timeout_ms": 20000},
        active_mode="email",
    )
    time.sleep(8)
    notepad.focus()
    before, entries = notepad.text(), len(bolo.history())
    SlowModel.asked.clear()
    speak(3.0)
    let_go(RIGHT_CTRL)
    wait_for("the language model is asked", SlowModel.asked.is_set, 60)
    check("it is still there", bool(overlays()))
    photograph("writing")
    goes_away("while it writes")
    wait_for("the words are in the history", lambda: len(bolo.history()) == entries + 1, SLOW + 20)
    heard, _, notice = bolo.history()[-1]
    print(f"        {heard!r}: {notice}")
    check("with the reason", bool(heard) and "Esc" in notice, notice)
    nothing_follows(notepad, before, 2)


def ask_the_assistant(what):
    """Hold its key and speak, until it shows what it will do."""
    SlowModel.asked.clear()
    speak(2.5, F8)
    let_go(F8)
    wait_for(what, SlowModel.asked.is_set, 60)
    # It may ask the model a second time.
    time.sleep(1.5)
    check("it shows what it will do", bool(overlays()))


def test_assistant(bolo, notepad, folder):
    """What is said becomes a plan, and only a tap of the key lets it happen."""
    draft = "Agenda\n\n- Budget\n- Next steps"
    write = {"action": "write", "text": draft}
    SlowModel.delay = 0.2
    SlowModel.reply = json.dumps({"steps": [write]})
    bolo.start(
        "--hidden",
        version=4,
        hotkeys={"assistant": "F8"},
        llm={"provider": "llama_cpp", "llama_cpp_url": f"http://127.0.0.1:{PORT}", "timeout_ms": 20000},
        interface={"overlay_design": "bar"},
    )
    time.sleep(8)
    notepad.focus()
    before = notepad.text()

    ask_the_assistant("the assistant makes a plan")
    photograph("assistant-question")
    check("and waits for an answer", notepad.text() == before)
    goes_away("with a question in it")
    nothing_follows(notepad, before, 2)
    check("the draft is in the history", draft in bolo.history()[-1][1], bolo.history()[-1])

    ask_the_assistant("it can be asked again")
    ask_the_assistant("held, the key takes another command instead of a yes")
    check("so nothing is written", notepad.text() == before)
    tap(F8)
    wait_for("a tap lets it write", lambda: draft in notepad.text(), 5, notepad.text)
    wait_for("and the bar leaves by itself", lambda: not overlays(), 5)

    # Now with the real Notepad, in which a file is open already.
    diary = folder / "diary.txt"
    diary.write_text("Old words", encoding="utf-8")
    subprocess.Popen(["notepad.exe", str(diary)])
    is_open = lambda: any("Old words" in text for text in texts_in_notepad().values())
    wait_for("a file is open in Notepad", is_open, 20, lambda: str(texts_in_notepad()))
    notepad.focus()
    before = notepad.text()
    SlowModel.reply = json.dumps({"steps": [{"action": "open_app", "app": "Notepad"}, write]})
    ask_the_assistant("it plans to open Notepad")
    photograph("assistant-notepad")
    check("Notepad is not opened yet", len(texts_in_notepad()) == 1, texts_in_notepad())
    tap(F8)
    is_there = lambda: any(draft in text for text in texts_in_notepad().values())
    wait_for("Notepad opens with the draft", is_there, 25, lambda: f"{texts_in_notepad()} {bolo.history()[-1]}")
    time.sleep(1)
    pages = texts_in_notepad()
    kept = [text for text in pages.values() if "Old words" in text]
    check("in a page of its own", len(pages) == 2 and len(kept) == 1 and draft not in kept[0], pages)
    check("and nowhere else", notepad.text() == before)
    subprocess.run(["taskkill", "/IM", "notepad.exe", "/F"], capture_output=True)


COMBINATION = {"dictate": "RightCtrl", "assistant": "Ctrl+Space"}
WITH_MODEL = {"provider": "llama_cpp", "llama_cpp_url": f"http://127.0.0.1:{PORT}", "timeout_ms": 20000}


def count_combinations(bolo, notepad):
    """Hold Ctrl+Space in every way in which two fingers come down and go up. Returns
    how often it was a command, and what went wrong."""
    SlowModel.delay = 0.1
    SlowModel.reply = json.dumps({"steps": [], "unsupported": "Bolo does not delete files."})
    bolo.start("--hidden", version=4, hotkeys=COMBINATION, llm=WITH_MODEL, interface={"overlay_design": "bar"})
    time.sleep(8)
    notepad.focus()
    ways = [
        (first, second, gap, first_up)
        for ctrl in (RIGHT_CTRL, CTRL)
        for first, second in ((ctrl, SPACE), (SPACE, ctrl))
        for gap, first_up in ((0.0, ctrl), (0.03, SPACE), (0.12, ctrl), (0.4, SPACE))
    ]
    names = {RIGHT_CTRL: "Right Ctrl", CTRL: "Left Ctrl", SPACE: "Space"}
    problems = []
    for first, second, gap, first_up in ways:
        before, spaces, text = len(bolo.modes()), notepad.spaces(), notepad.text()
        hold(first, second, gap, 2.3, 0.15, first_up)
        end = time.monotonic() + 25
        while len(bolo.modes()) == before and time.monotonic() < end:
            time.sleep(0.05)
        time.sleep(0.4)
        came = bolo.modes()[before:]
        typed = notepad.spaces() - spaces
        # Nobody can take back a space that came before Ctrl.
        expected = 1 if first is SPACE else 0
        what = f"{names[first]}, {gap * 1000:.0f} ms, {names[second]}; {names[first_up]} up first"
        fine = came == ["Assistant"] and typed <= expected and notepad.text() == text
        print(f"        {'works ' if fine else 'FAILS '} {what}: {came or 'nothing'}, {typed} spaces typed", flush=True)
        if not fine:
            problems.append(what)
    return len(ways), problems


def test_combination(bolo, notepad):
    count, problems = count_combinations(bolo, notepad)
    check(f"Ctrl+Space works {count} times out of {count}", not problems, problems)
    photograph("combination")
    # Right Ctrl alone still dictates.
    before = notepad.text()
    speak(2.5)
    let_go(RIGHT_CTRL)
    wait_for("and Right Ctrl alone still dictates", lambda: notepad.text() != before, 60)
    check("as a dictation", bolo.modes()[-1] != "Assistant", bolo.modes()[-1])


def test_answers(bolo, notepad):
    """A slow tap of two keys is a yes, and thinking can be stopped."""
    draft = "Two keys said yes"
    SlowModel.delay = 0.2
    SlowModel.reply = json.dumps({"steps": [{"action": "write", "text": draft}]})
    bolo.start("--hidden", version=4, hotkeys=COMBINATION, llm=WITH_MODEL, interface={"overlay_design": "bar"})
    time.sleep(8)
    notepad.focus()
    before = notepad.text()

    SlowModel.asked.clear()
    hold(SPACE, RIGHT_CTRL, 0.02, 2.5, 0.05)
    wait_for("Space and Ctrl together ask the assistant", SlowModel.asked.is_set, 60)
    time.sleep(1.5)
    check("it asks before it writes", bool(overlays()) and draft not in notepad.text())
    hold(RIGHT_CTRL, SPACE, 0.08, 0.3, 0.05)
    wait_for("a slow tap is a yes", lambda: draft in notepad.text(), 6, lambda: f"{notepad.text()!r} {bolo.history()[-1]}")
    wait_for("and the bar leaves", lambda: not overlays(), 6)

    # Escape while it thinks: the model is free again at once.
    SlowModel.delay = 20
    SlowModel.asked.clear()
    SlowModel.left_alone.clear()
    hold(RIGHT_CTRL, SPACE, 0.03, 2.5, 0.05)
    wait_for("it thinks about the next command", SlowModel.asked.is_set, 60)
    goes_away("while it thinks")
    wait_for("the model does not go on for nobody", SlowModel.left_alone.is_set, 3)
    before = notepad.text()
    begun = time.monotonic()
    speak(2.5)
    let_go(RIGHT_CTRL)
    wait_for("the next dictation does not wait for it", lambda: notepad.text() != before, 15)
    print(f"        {time.monotonic() - begun:.1f} s with the speaking", flush=True)
    SlowModel.delay = 0.2


def test_clipboard(bolo, notepad):
    """The words stay on the clipboard, unless that is switched off."""
    for keeps in (True, False):
        bolo.start("--hidden", version=4, output={"keep_copy": keeps})
        time.sleep(8)
        set_clipboard("copied before")
        notepad.focus()
        before = notepad.text()
        speak(2.5)
        let_go(RIGHT_CTRL)
        wait_for("the words arrive", lambda: notepad.text() != before, 60)
        time.sleep(2)
        words = notepad.text()[len(before):].strip()
        expected = words if keeps else "copied before"
        what = "can be pasted once more" if keeps else "leave the clipboard alone if that is wanted"
        check(f"and {what}", clipboard() == expected, f"{clipboard()!r} instead of {expected!r}")


def say(words, file):
    """The computer's own voice, written to a file."""
    script = (
        "Add-Type -AssemblyName System.Speech;"
        "$voice = New-Object System.Speech.Synthesis.SpeechSynthesizer;"
        f"$voice.SetOutputToWaveFile('{file}'); $voice.Speak('{words}'); $voice.Dispose()"
    )
    subprocess.run(["powershell", "-NoProfile", "-Command", script], check=True)


def test_closing(bolo, notepad, folder):
    """An app is closed only after a yes, which can be a tap or a word."""
    letter = folder / "letter.txt"
    letter.write_text("Dear Sir", encoding="utf-8")
    voice, answer = folder / "voice.wav", folder / "yes.wav"
    say("Yes.", answer)
    is_open = lambda: any("Dear Sir" in text for text in texts_in_notepad().values())

    def open_letter():
        subprocess.Popen(["notepad.exe", str(letter)])
        wait_for("a letter is open in Notepad", is_open, 20)

    def ask():
        say("Close Notepad.", voice)
        bolo.start(
            "--hidden",
            version=4,
            hotkeys=COMBINATION,
            audio={"microphone": f"file:{voice}"},
            interface={"overlay_design": "bar"},
        )
        time.sleep(8)
        hold(CTRL, SPACE, 0.03, 2.5, 0.05)
        # Its question stays for 25 seconds.
        time.sleep(10)
        check("it asks before it closes anything", bool(overlays()) and is_open(), str(bolo.history()[-1:]))
        return time.monotonic()

    open_letter()
    ask()
    photograph("assistant-closing")
    goes_away("when nothing should be closed")
    time.sleep(1)
    check("and Notepad stays", is_open())
    ask()
    hold(CTRL, SPACE, 0.03, 0.1, 0.03)
    wait_for("after a tap it is closed", lambda: not texts_in_notepad(), 10, lambda: str(bolo.history()[-1]))

    open_letter()
    asked = ask()
    shutil.copy(answer, voice)
    # The microphone, or the file that stands for it, is opened anew after 20 seconds.
    time.sleep(max(0, asked + 12 - time.monotonic()))
    hold(CTRL, SPACE, 0.03, 2.0, 0.05)
    wait_for("after a spoken yes as well", lambda: not texts_in_notepad(), 20, lambda: str(bolo.history()[-1]))
    notepad.focus()


def test_problem(bolo, notepad):
    bolo.start("--hidden", audio={"microphone": "file:nothing.flac"})
    time.sleep(8)
    notepad.focus()
    press(RIGHT_CTRL)
    wait_for("a problem is explained", lambda: any(width > 330 for _, _, width, _ in overlays()), 5, overlays)
    let_go(RIGHT_CTRL)
    time.sleep(0.4)
    photograph("problem")
    goes_away("with a problem in it")
    nothing_follows(notepad, notepad.text(), 2)


def test_designs(bolo):
    """The settings in the window: only the chosen design is ever seen."""
    bolo.start()
    main = find_page("Bolo")
    choose = (
        "window.__TAURI__.core.invoke('snapshot').then(({ config }) => {"
        " config.interface.overlay_design = %r;"
        " return window.__TAURI__.core.invoke('save_config', { config }).then(() => true); })"
    )
    demonstrate = "window.__TAURI__.core.invoke('demonstrate_overlay').then(() => true)"
    for design in ("bar", "orb", "mini", "bar", "mini"):
        main.run(choose % design)
        main.run(demonstrate)
        wait_for(f"the {design} shows itself", overlays, 15)
        time.sleep(1.2)
        [(_, _, width, _)] = overlays()
        # The bar and the orb are wide. Bolo draws the bar and the mini itself.
        check(f"and it is the {design}", (width > 400) == (design != "mini"), str(width))
        photograph(f"settings-{design}")
        goes_away("in the settings too")
    check("nothing of the designs is left", not windows_called("Bolo status"))

    main.run("window.__TAURI__.core.invoke('window_action', { action: 'hide' }).then(() => true)")
    check("a closed window is kept for a moment", bolo.has_browser())
    wait_for("then its browser ends", lambda: not bolo.has_browser(), 100)
    check("and Bolo stays", bolo.process.poll() is None)
    subprocess.run([bolo.folder / "bolo.exe"], cwd=bolo.folder, env={**os.environ, **ENVIRONMENT}, timeout=30)
    drawn = "document.querySelectorAll('#navigation button').length"
    wait_for("the window comes back", lambda: find_page("Bolo").run(drawn) == 6, 30)


def main(source, only_count=False):
    folder = Path(tempfile.mkdtemp(prefix="bolo-overlay-"))
    program = folder / "Bolo"
    shutil.copytree(source, program)
    (program / "data").mkdir(exist_ok=True)
    subprocess.run([program / "bolo-cli.exe", "models", "--install", "hinglish-swift"], check=True)
    SlowModel.start()
    notepad = Notepad(folder)
    bolo = Bolo(program)
    try:
        if only_count:
            count, problems = count_combinations(bolo, notepad)
            print(f"Ctrl+Space works {count - len(problems)} times out of {count}.")
            return
        test_dictation(bolo, notepad)
        test_combination(bolo, notepad)
        test_answers(bolo, notepad)
        test_clipboard(bolo, notepad)
        test_closing(bolo, notepad, folder)
        test_bar(bolo, notepad)
        test_escape(bolo, notepad)
        test_rewriting(bolo, notepad)
        test_assistant(bolo, notepad, folder)
        test_problem(bolo, notepad)
        test_designs(bolo)
    finally:
        for key in (RIGHT_CTRL, CTRL, SPACE, F8):
            let_go(key)
        photograph("last")
        bolo.stop()
        notepad.process.kill()
    print("Only one design is seen, and Escape always works.")


if __name__ == "__main__":
    if sys.argv[1] == "--notepad":
        be_notepad(sys.argv[2])
    else:
        main(Path(sys.argv[1]).resolve(), "count" in sys.argv[2:])
