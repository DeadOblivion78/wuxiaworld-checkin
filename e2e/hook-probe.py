"""Experiment, not for main: can the app keep other programs' hooks (RivaTuner) out?"""
import subprocess, sys, time, ctypes, os
from pathlib import Path
src = Path(__file__).with_name("windows-blank.py").read_text(encoding="utf-8").split("\nfor name, part in [")[0]
exec(compile(src, "windows-blank.py", "exec"))
HOOK = r'''
import ctypes, time
from ctypes import wintypes as wt
k=ctypes.WinDLL("kernel32"); u=ctypes.WinDLL("user32",use_last_error=True)
k.LoadLibraryW.restype=ctypes.c_void_p; k.GetProcAddress.restype=ctypes.c_void_p
k.GetProcAddress.argtypes=[ctypes.c_void_p,ctypes.c_char_p]
u.SetWindowsHookExW.argtypes=[ctypes.c_int,ctypes.c_void_p,ctypes.c_void_p,wt.DWORD]; u.SetWindowsHookExW.restype=ctypes.c_void_p
h=k.LoadLibraryW(r"%s"); f=k.GetProcAddress(h,b"proc")
for t in (3,5): print("hook",t,bool(u.SetWindowsHookExW(t,f,h,0)),ctypes.get_last_error(),flush=True)
m=wt.MSG()
while u.GetMessageW(ctypes.byref(m),None,0,0): pass
'''
def sh(c):
    r = subprocess.run(c, shell=True, capture_output=True, text=True, errors="replace"); return (r.stdout + r.stderr).strip()
def loaded(tag):
    ids = {pid: t for pid, t in webviews()}
    ids.update({p: "APP" for p in _pids})
    for dll in ("myhook.dll", "RTSSHooks64.dll"):
        out = sh(f'tasklist /m {dll} /fo csv /nh')
        got = sorted(t for pid, t in ids.items() if f'"{pid}"' in out)
        print(f"RESULT {tag}: {dll} in {got} | anywhere: {out.count(chr(10))+1 if dll.lower() in out.lower() else 0}", flush=True)
    print(f"RESULT {tag}: processes {sorted(ids.values())}", flush=True)
def round_(tag, n):
    p = start("window")
    for i in range(n):
        click(hover_ms=50); check(f"{tag}: open"); 
        if i == 0: loaded(tag)
        close()
    app_log(); stop(p)
    print(f"RESULT {tag}: crash files {len(dumps())}", flush=True)
dll = Path("myhook.dll").resolve()
Path("h.c").write_text('#include <windows.h>\n__declspec(dllexport) LRESULT CALLBACK proc(int c,WPARAM w,LPARAM l){return CallNextHookEx(0,c,w,l);}\n')
print(sh(f'gcc -shared -o "{dll}" h.c -luser32'), dll.exists())
hp = subprocess.Popen([sys.executable, "-c", HOOK % dll])
exe = next((q for q in Path(r"C:\Program Files (x86)").glob("RivaTuner*/RTSS.exe")), None)
print("RESULT rtss exe:", exe)
if exe:
    os.startfile(str(exe)); time.sleep(10)
    print(sh('tasklist /fi "imagename eq RTSS*"'))
    print(sh('powershell -c "(Get-Item \'%s\').VersionInfo.FileVersion"' % exe))
round_("policy off", 8)
k = ctypes.WinDLL("kernel32", use_last_error=True)
flag = ctypes.c_uint32(1)
print("RESULT set policy:", k.SetProcessMitigationPolicy(6, ctypes.byref(flag), 4), ctypes.get_last_error())
round_("policy on", 8)
hp.kill()
