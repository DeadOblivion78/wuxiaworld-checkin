"""Windows only: uses the real app through its real tray icon and checks by
screenshot that its windows are drawn, that they do what a click asks, and
that none of it starts WebView2 (except signing in).

The app is not modified or told about the test: this posts the same messages
Windows sends the tray icon for a hover and a click, and moves the real mouse
in the windows. Run on a desktop session:

    pip install pillow
    python e2e/windows-ui.py path\\to\\wuxiaworld-checkin.exe [open|use|fault|restart|busy|scroll|all]
    python e2e/windows-ui.py path\\to\\wuxiaworld-checkin.exe update path\\to\\setup.exe

It replaces the app's saved state, so don't run it on a PC that uses the app.
"""
import base64, ctypes, io, json, os, re, subprocess, sys, time, urllib.request
from ctypes import wintypes as wt
from pathlib import Path
from PIL import ImageGrab

EXE = Path(sys.argv[1]).resolve()
PART = sys.argv[2] if len(sys.argv) > 2 else "all"
APP_ID = "com.deadoblivion78.wuxiaworld-checkin"
DATA = Path(os.environ["APPDATA"]) / APP_ID
WINDOW, MENU, LOGIN = "Wuxiaworld Check-In", "Wuxiaworld stories", "Sign in to Wuxiaworld"
u = ctypes.WinDLL("user32", use_last_error=True)
u.SetProcessDPIAware()
u.PostMessageW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]
ENUM = ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
TRAY, MOVE, LDOWN, LUP, RDOWN, RUP, CLOSE = 6002, 0x200, 0x201, 0x202, 0x204, 0x205, 0x10


def text(h, f):
    b = ctypes.create_unicode_buffer(256)
    f(h, b, 256)
    return b.value


def windows(match):
    out = []
    u.EnumWindows(ENUM(lambda h, _: (match(h) and out.append(h)) or True), 0)
    return out


def find(title):
    """The window with that title, if it's on screen."""
    hs = windows(lambda h: u.IsWindowVisible(h) and text(h, u.GetWindowTextW) == title)
    return hs[0] if hs else None


def tray():
    hs = windows(lambda h: text(h, u.GetClassNameW) == "tray_icon_app")
    return hs[0] if hs else None


def processes(where):
    """[(pid, command line, private MB)] of the processes that match."""
    ps = (f"Get-CimInstance Win32_Process | ? {{ {where} }} | "
          "% { \"$($_.ProcessId)|$($_.PrivatePageCount)|$($_.CommandLine)\" }")
    out = subprocess.run(["powershell", "-NoProfile", "-Command", ps], capture_output=True, text=True).stdout
    rows = [line.split("|", 2) for line in out.splitlines() if line.count("|") >= 2]
    return [(int(pid), cmd, int(size) / 2**20) for pid, size, cmd in rows]


def webviews():
    return processes(f"$_.Name -eq 'msedgewebview2.exe' -and $_.CommandLine -like '*{APP_ID}*'")


def ui_process():
    ps = [p for p in processes(f"$_.Name -eq '{EXE.name}'") if p[1].strip().endswith("--ui")]
    return ps[0] if ps else None


def memory(name):
    ps = processes(f"$_.Name -eq '{EXE.name}'") + webviews()
    print(f"MEMORY {name}: {sum(p[2] for p in ps):.0f} MB private in {len(ps)} process(es):",
          ", ".join(f"{'window' if '--ui' in p[1] else 'webview' if 'webview' in p[1].lower() else 'app'} {p[2]:.0f}" for p in ps), flush=True)


def state():
    for _ in range(10):
        try:
            return json.loads((DATA / "state.json").read_text(encoding="utf-8"))
        except (ValueError, OSError):
            time.sleep(0.1)  # being saved right now


def start(mode, minimized=True, fresh=True, logged_in=True):
    stories = [{"slug": f"novel-{i}", "title": f"Novel number {i}", "enabled": True} for i in range(20)]
    DATA.mkdir(parents=True, exist_ok=True)
    if fresh:
        (DATA / "state.json").write_text(json.dumps({
            "settings": {"appMode": mode, "startMinimized": minimized, "paused": True, "notifications": False,
                         "manualUpdates": True, "refreshOnStart": False, "resetCheck": False},
            "stories": stories, "status": {"loggedIn": logged_in}}))
    p = subprocess.Popen([str(EXE)])
    for _ in range(100):
        if tray():
            break
        time.sleep(0.1)
    time.sleep(1.5)
    return p


def stop(p):
    p.kill()
    p.wait()
    # The window process notices that the app is gone.
    for _ in range(40):
        if not ui_process():
            break
    else:
        expect("the window process ends with the app", False)
    for pid, _, _ in webviews():
        subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)


def click(hover_ms=None, right=False):
    """The tray icon."""
    h = tray()
    if hover_ms is not None:
        u.PostMessageW(h, TRAY, 0, MOVE)
        time.sleep(hover_ms / 1000)
    u.PostMessageW(h, TRAY, 0, RDOWN if right else LDOWN)
    u.PostMessageW(h, TRAY, 0, RUP if right else LUP)


def mouse(x, y, title=WINDOW):
    """A real click in a window, from its top left; negative from the right
    or bottom."""
    h = find(title)
    r, o = wt.RECT(), wt.POINT(0, 0)
    u.GetClientRect(h, ctypes.byref(r))
    u.ClientToScreen(h, ctypes.byref(o))
    u.SetCursorPos(o.x + (x if x >= 0 else r.right + x), o.y + (y if y >= 0 else r.bottom + y))
    time.sleep(0.2)
    u.mouse_event(2, 0, 0, 0, 0)
    u.mouse_event(4, 0, 0, 0, 0)
    time.sleep(0.6)


def key(code):
    u.keybd_event(code, 0, 0, 0)
    u.keybd_event(code, 0, 2, 0)
    time.sleep(0.5)


def look(title):
    """(colors on screen inside the window, image)."""
    h = find(title)
    if not h or u.IsIconic(h):
        return -1, None
    r, o = wt.RECT(), wt.POINT(0, 0)
    u.GetClientRect(h, ctypes.byref(r))
    u.ClientToScreen(h, ctypes.byref(o))
    box = (max(o.x, 0), max(o.y, 0), o.x + r.right, o.y + r.bottom)
    img = ImageGrab.grab(all_screens=True).crop(box).convert("RGB")
    c = img.resize((max(img.width // 2, 1), max(img.height // 2, 1)), 0).getcolors(1 << 20)
    return len(c), img


SHOTS = 0
DRAWN = 1200  # an empty window has a handful of colors, or the desktop's
results = {}


def shot(name, img, size=900):
    """Job logs can be read where artifacts can't, so pictures go there."""
    global SHOTS
    if img is None or SHOTS >= 8:
        return
    SHOTS += 1
    img.thumbnail((size, size))
    b = io.BytesIO()
    img.save(b, "JPEG", quality=60)
    print(f"SHOT {SHOTS} {name} {base64.b64encode(b.getvalue()).decode()}", flush=True)


def expect(name, ok, note=""):
    results.setdefault(name, []).append((bool(ok), 0))
    print(f"{'ok   ' if ok else 'WRONG'} {name} {note}", flush=True)
    if not ok:
        shot(name, ImageGrab.grab(all_screens=True))


def check(name, title=WINDOW, wait=6.0, keep=False):
    """Waits for the window to be drawn, then that it stays so."""
    t0, first, n, img = time.time(), None, -1, None
    while time.time() - t0 < wait:
        n, img = look(title)
        if n >= DRAWN:
            first = first or time.time() - t0
            if time.time() - t0 > first + 0.7:
                break
        time.sleep(0.03)
    ok = n >= DRAWN
    results.setdefault(name, []).append((ok, first))
    print(f"{'ok   ' if ok else 'BLANK' if n >= 0 else 'NOT OPEN'} {name}: colors={n} drawn after={first and round(first, 2)}s", flush=True)
    if keep or not ok:
        shot(name, img if img is not None else ImageGrab.grab(all_screens=True))
    if not ok:
        app_log()
    return ok


def gone(name, title=WINDOW):
    for _ in range(30):
        if not find(title):
            return expect(name, True)
        time.sleep(0.1)
    expect(name, False)


def app_log():
    for e in state().get("status", {}).get("log", [])[-12:]:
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
    """Both app styles and the menu, from a cold start and again."""
    for mode in ("window", "tray"):
        for d in (None, 0, 100, 600):
            p = start(mode)
            if d is None:
                memory(f"{mode} style, in the background")
            click(hover_ms=d)
            check(f"{mode}: first click", keep=d is None)
            if d is None:
                memory(f"{mode} style, open")
            if mode == "window":
                for ms in (0, 100, 500):
                    close()
                    time.sleep(ms / 1000)
                    click()
                    check("window: closed, clicked again")
                u.ShowWindow(find(WINDOW), 6)
                time.sleep(1)
                click(hover_ms=50)
                check("window: minimized, clicked")
            else:
                # On screen, at the bottom right where the tray is.
                r = wt.RECT()
                u.GetWindowRect(find(WINDOW), ctypes.byref(r))
                w, h = u.GetSystemMetrics(0), u.GetSystemMetrics(1)
                expect("tray: the popup is all on screen", 0 <= r.left and 0 <= r.top and r.right <= w and r.bottom <= h,
                       f"{r.left},{r.top},{r.right},{r.bottom} of {w}x{h}")
                click()
                gone("tray: a second click closes the popup")
                click()
                check("tray: clicked again")
                key(0x1B)
                gone("tray: Escape closes the popup")
                click()
                check("tray: opened after Escape")
                u.SetCursorPos(5, 5)
                u.mouse_event(2, 0, 0, 0, 0)
                u.mouse_event(4, 0, 0, 0, 0)
                gone("tray: a click elsewhere closes the popup")
            stop(p)
    p = start("window")
    for i in range(4):
        click(hover_ms=300, right=True)
        check("menu: right-click", MENU, keep=i == 0)
        if i % 2:
            key(0x1B)
        else:
            click(right=True)
        gone("menu: closes again", MENU)
    click(right=True)
    check("menu: right-click", MENU)
    mouse(90, -25, MENU)
    check("menu: Open app")
    gone("menu: closes when the app opens", MENU)
    expect("no WebView2 process was started", not webviews())
    stop(p)


def part_use():
    """Clicks and typing reach the app and are saved; signing in still opens
    Wuxiaworld's own page."""
    p = start("window")
    click()
    check("use: open")
    mouse(500, 380)  # nothing there: only gives it the focus
    before = state()["settings"].get("paused")
    # Resume is the leftmost of the buttons at the top; its place depends on
    # the font, so find where a click changes it.
    for x in range(-420, -300, 20):
        mouse(x, 40)
        if state()["settings"].get("paused") != before:
            break
    expect("use: Resume is saved", state()["settings"].get("paused") != before, f"clicked at {x}")
    shot("use: after Resume", look(WINDOW)[1])
    # Ctrl+F, then a novel's name.
    u.keybd_event(0x11, 0, 0, 0)
    key(ord("F"))
    u.keybd_event(0x11, 0, 2, 0)
    for c in "NUMBER 17":
        key(ord(c))
    shot("use: searched", look(WINDOW)[1])
    # Moved and sized: it opens there again.
    u.MoveWindow(find(WINDOW), 40, 30, 960, 700, True)
    time.sleep(1.5)
    close()
    click()
    check("use: opened again")
    r = wt.RECT()
    u.GetWindowRect(find(WINDOW), ctypes.byref(r))
    expect("use: same size and place", abs(r.left - 40) < 3 and abs(r.top - 30) < 3 and abs(r.right - r.left - 960) < 3 and abs(r.bottom - r.top - 700) < 3,
           f"{r.left},{r.top} {r.right - r.left}x{r.bottom - r.top}")
    expect("use: no WebView2 process", not webviews())
    app_log()
    stop(p)
    p = start("tray", logged_in=False)
    click()
    check("sign-in: popup", keep=True)
    mouse(-55, 80)  # Sign in, at the right of the notice
    for _ in range(200):  # a new PC's first WebView2 start is slow
        if find(LOGIN):
            break
        time.sleep(0.1)
    expect("sign-in: Wuxiaworld's page opens in a window", find(LOGIN))
    time.sleep(6)
    memory("signing in")
    expect("sign-in: it's WebView2", webviews())
    shot("sign-in window", look(LOGIN)[1])
    app_log()
    stop(p)


def part_fault():
    """The window process dies: the app goes on and brings its window back."""
    p = start("window")
    click()
    check("fault: before")
    for _ in range(2):
        pid = ui_process()[0]
        subprocess.run(["taskkill", "/F", "/PID", str(pid)], capture_output=True)
        time.sleep(0.5)
        check("fault: the window comes back", wait=10)
    expect("fault: the app itself kept running", p.poll() is None)
    expect("fault: it's in Activity", any("stopped unexpectedly" in e["msg"] for e in state()["status"]["log"]))
    close()
    subprocess.run(["taskkill", "/F", "/PID", str(ui_process()[0])], capture_output=True)
    time.sleep(2)
    expect("fault: a closed window stays closed", not find(WINDOW))
    click()
    check("fault: clicked after that")
    app_log()
    stop(p)


def part_restart():
    """Quit and start again right away, as after an update, with the window
    opening by itself. Both processes must be gone, or the installer can't
    replace the exe."""
    p = start("window", minimized=False)
    for _ in range(6):
        check("restart: window opens by itself", wait=10)
        n = u.GetWindowThreadProcessId(tray(), None)
        u.PostThreadMessageW(n, 0x12, 0, 0)
        try:
            p.wait(10)
        except subprocess.TimeoutExpired:
            expect("restart: quits", False)
            stop(p)
        expect("restart: nothing left running", not processes(f"$_.Name -eq '{EXE.name}'"))
        p = start("window", fresh=False)
    app_log()
    stop(p)


def part_busy():
    """Every core busy."""
    hogs = [subprocess.Popen([sys.executable, "-c", "while 1: pass"]) for _ in range((os.cpu_count() or 4) * 3)]
    try:
        p = start("window")
        click(hover_ms=50)
        check("busy: first click", wait=20)
        for _ in range(4):
            u.ShowWindow(find(WINDOW), 6)
            time.sleep(2)
            click()
            check("busy: minimized, clicked", wait=15)
            close()
            click()
            check("busy: closed, clicked", wait=15)
        stop(p)
    finally:
        for h in hogs:
            h.kill()


def part_update():
    """The published version is installed and used, then this one goes over
    it the way the app updates itself (setup.exe /S once it has quit)."""
    global EXE
    feed = "https://github.com/DeadOblivion78/wuxiaworld-checkin-releases/releases/latest/download/latest.json"
    old = json.load(urllib.request.urlopen(feed))
    urllib.request.urlretrieve(old["windows"]["url"], "old-setup.exe")
    subprocess.run([str(Path("old-setup.exe").resolve()), "/S"], check=True)
    EXE = next(Path(os.environ["LOCALAPPDATA"]).glob("Wuxia*/wuxiaworld-checkin.exe"))
    print("installed", old["version"], EXE, flush=True)
    version = lambda: subprocess.run(["powershell", "-NoProfile", "-Command", f"(Get-Item '{EXE}').VersionInfo.ProductVersion"],
                                     capture_output=True, text=True).stdout.strip()
    p = start("window")
    click()
    check(f"update: v{old['version']} before", wait=40, keep=True)
    memory(f"v{old['version']} open")
    before, was = state(), version()
    n = u.GetWindowThreadProcessId(tray(), None)
    u.PostThreadMessageW(n, 0x12, 0, 0)
    p.wait(15)
    for _ in range(40):
        if not webviews():
            break
        time.sleep(0.5)
    subprocess.run([str(Path(sys.argv[3]).resolve()), "/S"], check=True)
    expect("update: the program was replaced", version() != was, f"{was} -> {version()}")
    p = start("window", fresh=False)
    click()
    check("update: the new window opens", keep=True)
    memory("after the update, open")
    after = state()
    expect("update: every novel is kept", [s["slug"] for s in after["stories"]] == [s["slug"] for s in before["stories"]])
    lost = {k: v for k, v in before["settings"].items() if after["settings"].get(k) != v}
    expect("update: every setting is kept", not lost, str(lost or ""))
    expect("update: still signed in", after["status"].get("loggedIn") == before["status"].get("loggedIn"))
    expect("update: no WebView2 process", not webviews())
    app_log()
    stop(p)


def part_scroll():
    """How smoothly the lists scroll on as big a screen as there is, with a
    real mouse wheel (native/examples/scroll.rs)."""
    class Mode(ctypes.Structure):
        _fields_ = [("name", wt.WCHAR * 32), ("spec", wt.WORD), ("driver", wt.WORD), ("size", wt.WORD), ("extra", wt.WORD),
                    ("fields", wt.DWORD), ("rest", ctypes.c_byte * 16), ("misc", ctypes.c_short * 5), ("form", wt.WCHAR * 32),
                    ("logpixels", wt.WORD), ("bits", wt.DWORD), ("w", wt.DWORD), ("h", wt.DWORD), ("flags", wt.DWORD),
                    ("hz", wt.DWORD), ("more", wt.DWORD * 8)]
    modes, i, m = [], 0, Mode(size=ctypes.sizeof(Mode))
    while u.EnumDisplaySettingsW(None, i, ctypes.byref(m)):
        modes.append((m.w * m.h, m.w, m.h, i))
        i += 1
    best = max([x for x in modes if x[0] <= 2560 * 1600], default=None)
    if best:
        u.EnumDisplaySettingsW(None, best[3], ctypes.byref(m))
        print("screen", m.w, m.h, m.hz, "Hz, changed:", u.ChangeDisplaySettingsW(ctypes.byref(m), 0) == 0, flush=True)
        time.sleep(2)
    # Windows Server has animations off; people's PCs have them on.
    on = wt.BOOL()
    u.SystemParametersInfoW(0x1042, 0, ctypes.byref(on), 0)
    print("animation effects were", "on" if on else "off", flush=True)
    u.SystemParametersInfoW(0x1043, 0, ctypes.c_void_p(1), 0)
    w, h = u.GetSystemMetrics(0), u.GetSystemMetrics(1) - 80
    # At the monitor's own rate, then as if it ran at 200 Hz, also at 1440p.
    for hz, args in (("", [f"{w}x{h}", "40"]), ("", ["380x600", "40"]), ("", [f"{w}x{h}", "40", "grid"]),
                     ("200", ["380x600", "40"]), ("200", [f"{w}x{h}", "40"]), ("200", ["2560x1400", "40"]), ("200", [f"{w}x{h}", "120"]),
                     # The header's animation, with the app's updates coming in.
                     ("200", ["2560x1400", "17", "scan"]), ("200", ["2560x1400", "17", "run"]),
                     # The grid in chains, and those cut.
                     ("200", ["2560x1400", "17", "locked"]), ("200", ["2560x1400", "17", "unlock"])):
        out = subprocess.run([str(EXE.with_name("scroll.exe")), *args], capture_output=True, text=True, timeout=60,
                             env={**os.environ, "WW_UI_HZ": hz})
        print(f"[{hz or 'monitor'} Hz]", out.stdout, out.stderr, flush=True)
        name = f"scroll: {' '.join(args)}{' at 200 Hz' if hz else ''}"
        slow = re.search(r"drawing: middle [\d.]+ ms, slowest 5% ([\d.]+) ms", out.stdout)
        expect(f"{name} keeps up", slow and float(slow[1]) < 33, slow and slow[0])
        if args[0] == "380x600":
            fps = re.search(r"(\d+) frames a second", out.stdout)
            expect(f"{name} isn't held to a slower rate", fps and int(fps[1]) > (150 if hz else 54), fps and fps[0])
    # How far a notch goes (native/src/wheel.rs), also with Windows set to 6 lines
    # and with its animations off.
    def notch(size, *more):
        out = subprocess.run([str(EXE.with_name("scroll.exe")), size, "17", "notch", *more], capture_output=True, text=True, timeout=60)
        print(out.stdout, out.stderr, flush=True)
        found = re.search(r"one goes (\d+) px in (\d+) ms and (\d+) steps; five quick ones (\d+) px in \d+ ms, (.*);", out.stdout)
        return (*map(int, found.groups()[:4]), found[5]) if found else (0, 0, 0, 0, "")
    lines = wt.UINT()
    u.SystemParametersInfoW(0x68, 0, ctypes.byref(lines), 0)
    print("lines per notch:", lines.value, flush=True)
    u.SystemParametersInfoW(0x69, 3, None, 0)
    far, ms, steps, five, way = notch("380x600")
    expect("scroll: a notch goes 100 px in the popup", far == 100, far)
    expect("scroll: a notch glides", steps > 5 and 100 < ms < 500, (ms, steps))
    expect("scroll: quick notches add up", five == 500 and way.startswith("always"), (five, way))
    for _ in range(3):
        u.SetCursorPos(5, 5)
        far = notch("2560x1400")[0]
        expect("scroll: a notch goes further in a big window", 140 <= far <= 180, far)
    # Only printed: the pointer arriving in the same instant as the notch.
    for _ in range(3):
        u.SetCursorPos(5, 5)
        print("jump:", notch("2560x1400", "jump")[0], flush=True)
    u.SystemParametersInfoW(0x69, 6, None, 0)
    far = notch("380x600")[0]
    expect("scroll: 6 lines go twice as far", far == 200, far)
    u.SystemParametersInfoW(0x69, 3, None, 0)
    u.SystemParametersInfoW(0x1043, 0, None, 0)
    far, _, steps, five, _ = notch("380x600")
    expect("scroll: no glide with animations off", steps <= 1 and far == 100, (far, steps))
    u.SystemParametersInfoW(0x1043, 0, ctypes.c_void_p(1), 0)
    u.SystemParametersInfoW(0x69, lines.value, None, 0)


for name, part in [("open", part_open), ("use", part_use), ("fault", part_fault), ("restart", part_restart), ("busy", part_busy), ("scroll", part_scroll)]:
    if PART in ("all", name):
        part()
if PART == "update":
    part_update()
print("\nSummary (good / tries, slowest first paint)")
bad = 0
for k, v in results.items():
    good = [f for ok, f in v if ok]
    bad += len(v) - len(good)
    print(f"  {len(good)}/{len(v)}  {max((g or 0 for g in good), default=0):.2f}s  {k}")
sys.exit(1 if bad else 0)
