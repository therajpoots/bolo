"""Updates an old Bolo to the newest release, the way a user would.

    python test_update.py files <folder with an older bolo.exe>
    python test_update.py msix <older package> <certificate>
    python test_update.py automatic <folder with an older bolo.exe>

For a computer that nobody uses: it starts Bolo, presses "Install now", and with
`msix` it installs the package and trusts its certificate, which needs
administrator rights. `automatic` presses nothing and waits until the new version
has installed itself and shows what is new. .github/workflows/release-test.yml
does all of it.
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

from devtools import ENVIRONMENT, find_page, pages

NAME = "therajpoots.Bolo"
NEWEST = "https://api.github.com/repos/therajpoots/bolo/releases/latest"


def powershell(script):
    # Windows PowerShell, because the commands for packages belong to it. Started
    # from PowerShell 7, it must not look for modules where that has its own.
    environment = {name: value for name, value in os.environ.items() if name.upper() != "PSMODULEPATH"}
    done = subprocess.run(
        ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", script],
        capture_output=True,
        text=True,
        env=environment,
    )
    if done.returncode != 0:
        raise RuntimeError(done.stderr or done.stdout)
    return done.stdout.strip()


def check(what, condition):
    if not condition:
        raise SystemExit(f"FAILED  {what}")
    print(f"ok      {what}", flush=True)


def wait_for(what, condition, seconds=120):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if condition():
            check(what, True)
            return
        time.sleep(1)
    check(what, False)


def write_settings(data, install_by_itself):
    """Settings for the old version, before it starts."""
    data.mkdir(parents=True, exist_ok=True)
    settings = {"version": 4, "updates": {"automatic": True, "install_by_itself": install_by_itself}}
    (data / "config.json").write_text(json.dumps(settings), encoding="utf-8")


def newest_version():
    with urllib.request.urlopen(NEWEST, timeout=30) as answer:
        return json.load(answer)["tag_name"].lstrip("v")


def running():
    """Command lines of all windows of Bolo, without its helpers."""
    lines = powershell(
        "Get-CimInstance Win32_Process -Filter \"Name='bolo.exe'\" | ForEach-Object { $_.CommandLine }"
    ).splitlines()
    return [line for line in lines if "--speech-worker" not in line and "--list-devices" not in line]


def press_install(pictures):
    """Look for a new version, wait for the question and say yes."""
    main = find_page("Bolo")
    old = main.run("window.__TAURI__.core.invoke('snapshot').then((snapshot) => snapshot.version)")
    print(f"        {old} is running", flush=True)
    main.run("window.__TAURI__.core.invoke('look_for_update')")
    offer = find_page("New version of Bolo", seconds=180)
    wait_for("the question is drawn", lambda: offer.run("Boolean(document.querySelector('.offer .primary'))"))
    text = offer.run("document.getElementById('offer').innerText")
    newest = newest_version()
    check(f"it offers {newest}", f"Bolo {newest} is ready" in text and f"You have {old}" in text)
    check("it says what is new", len(offer.run("document.querySelector('.offer .offer-news').innerText")) > 40)
    pictures.mkdir(parents=True, exist_ok=True)
    (pictures / "question.png").write_bytes(offer.picture())
    closed = "window.__TAURI__.core.invoke('network_report').then((report) => report.enforced && !report.errands.length)"
    check("the network is closed again", main.run(closed))
    # The answer never comes: Bolo ends on the way.
    offer.call("Runtime.evaluate", expression="document.querySelector('.offer .primary').click()")
    return newest


def test_files(source, pictures):
    folder = Path(tempfile.mkdtemp(prefix="bolo-update-"))
    program = folder / "Bolo"
    shutil.copytree(source, program)
    # The question is tested here; installing by itself further down.
    write_settings(program / "data", install_by_itself=False)
    subprocess.Popen([program / "bolo.exe"], cwd=program, env={**os.environ, **ENVIRONMENT})
    try:
        newest = press_install(pictures)
        wait_for("the new version is started", lambda: any("--updated" in line for line in running()))
        after = find_page("Bolo")
        version = after.run("window.__TAURI__.core.invoke('snapshot').then((snapshot) => snapshot.version)")
        check(f"it is {newest}", version == newest)
        stated = subprocess.run([program / "bolo-cli.exe", "--version"], capture_output=True, text=True).stdout
        check("the command line is new as well", newest in stated)
        wait_for("the old files are gone", lambda: not list(program.glob("*.old")) and not list(program.glob("*.new")))
        reachable = after.run("window.__TAURI__.core.invoke('look_for_update').then(() => true)")
        wait_for(
            "the new one can reach GitHub too",
            lambda: reachable
            and after.run("window.__TAURI__.core.invoke('update_status').then((status) => status.state)") == "newest",
        )
    finally:
        subprocess.run(["taskkill", "/IM", "bolo.exe", "/T", "/F"], capture_output=True)


def test_automatic(source, pictures):
    """Nobody presses anything: the new version installs itself and says what is new."""
    folder = Path(tempfile.mkdtemp(prefix="bolo-automatic-"))
    program = folder / "Bolo"
    shutil.copytree(source, program)
    write_settings(program / "data", install_by_itself=True)
    old = subprocess.run([program / "bolo-cli.exe", "--version"], capture_output=True, text=True).stdout.split()[-1]
    print(f"        {old} is running", flush=True)
    subprocess.Popen([program / "bolo.exe", "--hidden"], cwd=program, env={**os.environ, **ENVIRONMENT})
    try:
        newest = newest_version()
        # A look after half a minute, the download, and two minutes without anybody at the computer.
        wait_for(
            f"{newest} has installed itself",
            lambda: any("--updated" in line for line in running()),
            seconds=420,
        )
        news = find_page("What is new in Bolo", seconds=120)
        wait_for("it says what is new", lambda: news.run("document.querySelectorAll('.offer-news li').length") > 0)
        text = news.run("document.getElementById('news').innerText")
        check(f"it says that it is {newest} now", f"Bolo is now version {newest}" in text)
        pictures.mkdir(parents=True, exist_ok=True)
        (pictures / "news.png").write_bytes(news.picture())
        stated = subprocess.run([program / "bolo-cli.exe", "--version"], capture_output=True, text=True).stdout
        check("the command line is new as well", newest in stated)
        offline = subprocess.run([program / "bolo-cli.exe", "news"], capture_output=True, text=True).stdout
        check("what is new can be read without internet", offline.startswith(f"Bolo {newest}") and len(offline) > 60)
        news.call("Runtime.evaluate", expression="document.querySelector('.offer-buttons .primary').click()")
        wait_for("OK closes it", lambda: not any(page.get("title") == "What is new in Bolo" for page in pages()))
    finally:
        subprocess.run(["taskkill", "/IM", "bolo.exe", "/T", "/F"], capture_output=True)


def starts_with_windows(family):
    """The switch in the settings, which works differently for a package."""
    main = find_page("Bolo")
    key = (
        "HKCU:\\Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\CurrentVersion\\AppModel"
        f"\\SystemAppData\\{family}\\BoloStartup"
    )
    for wanted, state in ((True, "2"), (False, "0")):
        main.run(
            "window.__TAURI__.core.invoke('snapshot').then(({ config }) => {"
            f" config.interface.start_with_system = {str(wanted).lower()};"
            " return window.__TAURI__.core.invoke('save_config', { config }).then(() => true); })"
        )
        found = powershell(f"(Get-ItemProperty '{key}').State")
        check(f"Start with Windows can be switched {'on' if wanted else 'off'}", found == state)


def test_msix(package, certificate, pictures):
    powershell(f"Import-Certificate '{certificate}' -CertStoreLocation Cert:\\LocalMachine\\TrustedPeople | Out-Null")
    powershell(f"Add-AppxPackage '{package}'")
    installed = lambda: powershell(f"(Get-AppxPackage {NAME}).Version")
    family = powershell(f"(Get-AppxPackage {NAME}).PackageFamilyName")
    print(f"        {family} {installed()}", flush=True)
    write_settings(Path(os.environ["LOCALAPPDATA"]) / "Packages" / family / "LocalState", install_by_itself=False)
    entrance = Path(os.environ["LOCALAPPDATA"]) / "Microsoft/WindowsApps" / family / "bolo.exe"
    subprocess.Popen([str(entrance)], env={**os.environ, **ENVIRONMENT})
    try:
        starts_with_windows(family)
        newest = press_install(pictures)
        wait_for("Windows has replaced the package", lambda: installed() == f"{newest}.0", seconds=240)
        wait_for("the new version is started", lambda: any("--updated" in line for line in running()))
        version = find_page("Bolo").run("window.__TAURI__.core.invoke('snapshot').then((snapshot) => snapshot.version)")
        check(f"it is {newest}", version == newest)
        data = Path(os.environ["LOCALAPPDATA"]) / "Packages" / family / "LocalState"
        check("the data is still there", (data / "history.db").exists() and (data / "memory.json").exists())
    finally:
        subprocess.run(["taskkill", "/IM", "bolo.exe", "/T", "/F"], capture_output=True)
        time.sleep(2)
        powershell(f"Get-AppxPackage {NAME} | Remove-AppxPackage")


if __name__ == "__main__":
    kind, *arguments = sys.argv[1:]
    places = [Path(argument).resolve() for argument in arguments]
    target = Path("pictures").resolve() / kind
    {"files": test_files, "msix": test_msix, "automatic": test_automatic}[kind](*places, target)
    print(f"Updated by {kind}.")
