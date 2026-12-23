"""Windows only: opens the real app from its real tray icon, over and over, and
checks by screenshot that something is painted in the window each time.

The app is not modified or told about the test: this posts the same messages
Windows sends the tray icon for a hover and a click. Run on a desktop session:

    pip install pillow
    python e2e/windows-blank.py path\\to\\wuxiaworld-checkin.exe [open|reopen|crash|fault|restart|busy|all]

It replaces the app's saved state, so don't run it on a PC that uses the app.
"""
import base64, ctypes, io, json, os, subprocess, sys, time
from ctypes import wintypes as wt
from pathlib import Path
from PIL import ImageGrab

EXE = Path(sys.argv[1]).resolve()
PART = sys.argv[2] if len(sys.argv) > 2 else "all"
APP_ID = "com.deadoblivion78.wuxiaworld-checkin"
DATA = Path(os.environ["APPDATA"]) / APP_ID
WINDOW, MENU = "Wuxiaworld Check-In", "Wuxiaworld stories"
u = ctypes.WinDLL("user32", use_last_error=True)
u.SetProcessDPIAware()
u.PostMessageW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]
u.FindWindowW.restype = wt.HWND
ENUM = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
TRAY, MOVE, LDOWN, LUP, RDOWN, RUP, CLOSE = 6002, 0x200, 0x201, 0x202, 0x204, 0x205, 0x10


def text(h, f):
    b = ctypes.create_unicode_buffer(256)
    f(h, b, 256)
    return b.value


def find(title):
    pids, out = pids_of(EXE.name), []

    def cb(h, _):
        pid = wt.DWORD()
        u.GetWindowThreadProcessId(h, ctypes.byref(pid))
        if pid.value in pids and text(h, u.GetWindowTextW) == title:
            out.append(h)
        return True
    u.EnumWindows(ENUM(cb), 0)
    return out[0] if out else None


def children(h):
    out = []
    u.EnumChildWindows(h, ENUM(lambda c, _: out.append(text(c, u.GetClassNameW)) or True), 0)
    return out


_pids = set()


def pids_of(_):
    return _pids


def webviews(kind=None):
    """This app's WebView2 processes: [(pid, type)]; no type is the browser."""
    ps = ("Get-CimInstance Win32_Process -Filter \"Name='msedgewebview2.exe'\" | "
          f"? {{ $_.CommandLine -like '*{APP_ID}*' }} | % {{ \"$($_.ProcessId)|$($_.CommandLine)\" }}")
    out = subprocess.run(["powershell", "-NoProfile", "-Command", ps], capture_output=True, text=True).stdout
    res = []
    for line in filter(None, out.splitlines()):
        pid, _, cmd = line.partition("|")
        t = cmd.split("--type=")[1].split()[0] if "--type=" in cmd else "browser"
        res.append((int(pid), t))
    return [r for r in res if kind in (None, r[1])]


def kill(pid):
    subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)


def start(mode, minimized=True, fresh=True):
    global _pids
    stories = [{"slug": f"novel-{i}", "title": f"Novel number {i}", "enabled": True} for i in range(20)]
    DATA.mkdir(parents=True, exist_ok=True)
    if fresh:
        (DATA / "state.json").write_text(json.dumps({
            "settings": {"appMode": mode, "startMinimized": minimized, "paused": True, "notifications": False,
                         "manualUpdates": True, "refreshOnStart": False},
            "stories": stories, "status": {"loggedIn": True}}))
    p = subprocess.Popen([str(EXE)])
    _pids = {p.pid}
    for _ in range(100):
        if tray():
            break
        time.sleep(0.1)
    time.sleep(1.5)
    return p


def stop(p):
    p.kill()
    p.wait()
    for _ in range(40):
        if not webviews():
            return
        time.sleep(0.25)
    for pid, _ in webviews("browser"):
        kill(pid)


def tray():
    out = []

    def cb(h, _):
        pid = wt.DWORD()
        u.GetWindowThreadProcessId(h, ctypes.byref(pid))
        if pid.value in _pids and text(h, u.GetClassNameW) == "tray_icon_app":
            out.append(h)
        return True
    u.EnumWindows(ENUM(cb), 0)
    return out[0] if out else None


def click(hover_ms=None, right=False):
    h = tray()
    if hover_ms is not None:
        u.PostMessageW(h, TRAY, 0, MOVE)
        time.sleep(hover_ms / 1000)
    u.PostMessageW(h, TRAY, 0, RDOWN if right else LDOWN)
    u.PostMessageW(h, TRAY, 0, RUP if right else LUP)


def look(title):
    """(colors on screen inside the window, image). A drawn page has hundreds
    of colors more than an empty one, which shows the desktop's blur."""
    h = find(title)
    if not h or not u.IsWindowVisible(h) or u.IsIconic(h):
        return -1, None
    r, o = wt.RECT(), wt.POINT(0, 0)
    u.GetClientRect(h, ctypes.byref(r))
    u.ClientToScreen(h, ctypes.byref(o))
    box = (max(o.x, 0), max(o.y, 0), o.x + r.right, o.y + r.bottom)
    img = ImageGrab.grab(all_screens=True).crop(box).convert("RGB")
    c = img.resize((max(img.width // 2, 1), max(img.height // 2, 1)), 0).getcolors(1 << 20)
    return len(c), img


SHOTS = 0
DRAWN = 1500 # drawn: 2,500 to 5,400; empty: 1 to about 700
results = {}


def check(name, title=WINDOW, wait=6.0):
    """Waits for the window to be drawn, then that it stays so. The first
    WebView2 start on a new machine takes 7 to 12 s before any window shows,
    so the first check waits longer."""
    global SHOTS
    if not results:
        wait = 40
    t0, first, n, img = time.time(), None, -1, None
    while time.time() - t0 < wait:
        n, img = look(title)
        if n >= DRAWN:
            first = first or time.time() - t0
            if time.time() - t0 > first + 1.5:
                break
        time.sleep(0.1)
    ok = n >= DRAWN
    results.setdefault(name, []).append((ok, first))
    h = find(title)
    print(f"{'ok   ' if ok else 'BLANK' if n >= 0 else 'NOT OPEN'} {name}: colors={n} drawn after={first and round(first, 2)}s", flush=True)
    if not ok:
        print("      children:", children(h) if h else "no window", "processes:", [t for _, t in webviews()], flush=True)
        if img and SHOTS < 6:
            SHOTS += 1
            img.thumbnail((420, 420))
            b = io.BytesIO()
            img.save(b, "JPEG", quality=45)
            print(f"SHOT {SHOTS} {name} {base64.b64encode(b.getvalue()).decode()}", flush=True)
    return ok


def app_log():
    d = json.loads((DATA / "state.json").read_text(encoding="utf-8"))
    for e in d.get("status", {}).get("log", [])[-12:]:
        print("      app:", e.get("level"), e.get("msg"), flush=True)


def close(title=WINDOW):
    h = find(title)
    if h:
        u.PostMessageW(h, CLOSE, 0, 0)
    for _ in range(40):
        if not find(title):
            return
        time.sleep(0.1)


def part_open():
    """A click right after the pointer reaches the icon: the right-click menu
    is being built in the background as the window opens."""
    for mode in ("window", "tray"):
        for d in (0, 30, 100, 250, 600):
            p = start(mode)
            click(hover_ms=d)
            check(f"{mode}: first click, {d} ms after hover", wait=10)
            if mode == "window":
                close()
                click(hover_ms=50)
                check("window: closed, clicked again")
                u.ShowWindow(find(WINDOW), 6)
                time.sleep(1.5)
                click(hover_ms=50)
                check("window: minimized, clicked")
            stop(p)
    p = start("window")
    click(hover_ms=1500, right=True)
    check("menu: first right-click", MENU)
    for _ in range(6):
        click(right=True)
        time.sleep(1)
        click(right=True)
        check("menu: right-click again", MENU)
    stop(p)


def part_reopen():
    """The only window closes, so WebView2 shuts its browser down. Clicking
    while it's on its way out."""
    p = start("window")
    click()
    check("reopen: first click", wait=10)
    for _ in range(3):
        for ms in (0, 50, 100, 200, 300, 450, 700, 1000, 2000):
            close()
            time.sleep(ms / 1000)
            click()
            if not check(f"reopen: {ms} ms after closing"):
                app_log()
                close()
                click()
                check("reopen: closed and clicked once more")
    stop(p)


def crash(kind, when, mode="window", title=WINDOW):
    """One WebView2 process dies (crash, out of memory, sleep). How long is
    the window empty?"""
    p = start(mode)
    click(hover_ms=50, right=title == MENU)
    check(f"crash: before {kind} dies", title, wait=12)
    if when.startswith("minimized"):
        u.ShowWindow(find(WINDOW), 6)
    elif when.startswith("closed"):
        close()
    time.sleep(1)
    for pid, _ in webviews(kind):
        kill(pid)
    if when != "open":
        time.sleep(3)
    if when == "minimized, taskbar":
        u.ShowWindow(find(WINDOW), 9)
        u.SetForegroundWindow(find(WINDOW))
    elif when != "open":
        click()
    check(f"crash: {kind} died, {'menu' if title == MENU else mode} {when}", title, wait=16)
    app_log()
    stop(p)


def part_crash():
    for kind in ("renderer", "browser"):
        for when in ("open", "minimized", "minimized, taskbar", "closed, menu hidden"):
            crash(kind, when)
        crash(kind, "open", mode="tray")
        crash(kind, "open", title=MENU)
    for when in ("open", "minimized"):
        crash("gpu-process", when)


def make_fault(pid, foreign):
    """A real access violation inside the process, in ntdll or in a .dll of
    another program that was loaded into it first."""
    k = ctypes.WinDLL("kernel32", use_last_error=True)
    for f in ("OpenProcess", "VirtualAllocEx", "GetModuleHandleW", "GetProcAddress", "CreateRemoteThread"):
        getattr(k, f).restype = ctypes.c_void_p
    k.GetProcAddress.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    k.VirtualAllocEx.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_size_t, wt.DWORD, wt.DWORD]
    k.WriteProcessMemory.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_char_p, ctypes.c_size_t, ctypes.c_void_p]
    k.CreateRemoteThread.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_size_t, ctypes.c_void_p, ctypes.c_void_p, wt.DWORD, ctypes.c_void_p]
    k.WaitForSingleObject.argtypes = [ctypes.c_void_p, wt.DWORD]
    proc = k.OpenProcess(0x1FFFFF, False, pid)
    if foreign:
        dll = next(Path(sys.base_prefix, "DLLs").glob("libffi*.dll"))
        ctypes.WinDLL(str(dll))
        name = str(dll).encode("utf-16-le") + b"\0\0"
        mem = k.VirtualAllocEx(proc, None, len(name), 0x3000, 4)
        k.WriteProcessMemory(proc, mem, name, len(name), None)
        load = k.GetProcAddress(k.GetModuleHandleW("kernel32.dll"), b"LoadLibraryW")
        k.WaitForSingleObject(k.CreateRemoteThread(proc, None, 0, load, mem, 0, None), 5000)
        # Its first bytes aren't code: running them faults inside the .dll.
        # Windows loads a .dll at the same address in every process.
        at = k.GetModuleHandleW(dll.name)
    else:
        at = k.GetProcAddress(k.GetModuleHandleW("ntdll.dll"), b"strlen")
    k.CreateRemoteThread(proc, None, 0, at, 0x10, 0, None)


def messages():
    log = json.loads((DATA / "state.json").read_text(encoding="utf-8"))["status"].get("log", [])
    return [e["msg"] for e in log]


def dumps():
    return list(Path(os.environ["LOCALAPPDATA"], APP_ID, "EBWebView").glob("Crashpad/reports/*.dmp"))


def part_fault():
    """The browser process crashes for real: Activity must name whose code it
    was, and a restarted app must not report it again."""
    for foreign, module in ((False, "ntdll.dll"), (True, "libffi")):
        for d in dumps():
            d.unlink()
        p = start("window")
        click()
        check("fault: before", wait=12)
        make_fault(webviews("browser")[0][0], foreign)
        time.sleep(1)
        check(f"fault: crashed in {module}", wait=16)
        time.sleep(8)
        app_log()
        named = [m for m in messages() if m.startswith("WebView2 crashed")]
        ok = len(named) == 1 and module in named[0].split(", code 0xC0000005")[0] and ("libffi" in named[0]) == foreign
        results.setdefault(f"fault: Activity names {module}", []).append((ok, 0))
        stop(p)
        p = start("window", fresh=False)
        time.sleep(3)
        again = [m for m in messages() if m.startswith("WebView2 crashed")]
        results.setdefault("fault: reported once", []).append((again == named, 0))
        stop(p)


def part_restart():
    """Quit and start again right away, as after an update, with the window
    opening by itself. Nothing may crash."""
    p = start("window", minimized=False)
    for i in range(12):
        check("restart: window opens by itself", wait=15)
        if i % 2:
            click(right=True)
            time.sleep(0.5)
        n = u.GetWindowThreadProcessId(tray(), None)
        u.PostThreadMessageW(n, 0x12, 0, 0)
        try:
            p.wait(10)
        except subprocess.TimeoutExpired:
            stop(p)
        p = start("window", fresh=False)
    app_log()
    stop(p)


def part_busy():
    """Every core busy, so pages are slow to answer."""
    hogs = [subprocess.Popen([sys.executable, "-c", "while 1: pass"]) for _ in range((os.cpu_count() or 4) * 3)]
    try:
        p = start("window")
        click(hover_ms=50)
        check("busy: first click", wait=20)
        for _ in range(4):
            u.ShowWindow(find(WINDOW), 6)
            time.sleep(21)  # past the app's 20 s between checks
            click()
            check("busy: minimized, clicked", wait=15)
            close()
            click()
            check("busy: closed, clicked", wait=15)
        app_log()
        stop(p)
    finally:
        for h in hogs:
            h.kill()


for name, part in [("open", part_open), ("reopen", part_reopen), ("crash", part_crash),
                   ("fault", part_fault), ("restart", part_restart), ("busy", part_busy)]:
    if PART in ("all", name):
        part()
# Crashes this test didn't cause itself (it kills processes, except in "fault").
print("crash files:", [d.stat().st_size for d in dumps()])
if PART != "fault":
    results["no crash files"] = [(not dumps(), 0)]
print("\nSummary (drawn / tries, slowest first paint)")
bad = 0
for k, v in results.items():
    good = [f for ok, f in v if ok]
    bad += len(v) - len(good)
    print(f"  {len(good)}/{len(v)}  {max(good, default=0):.2f}s  {k}")
sys.exit(1 if bad else 0)
