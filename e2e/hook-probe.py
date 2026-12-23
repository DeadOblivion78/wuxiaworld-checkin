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

k = ctypes.WinDLL("kernel32", use_last_error=True)
k.OpenProcess.restype = ctypes.c_void_p
k.GetProcessMitigationPolicy.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_void_p, ctypes.c_size_t]
_loaded = loaded
def loaded(tag):
    _loaded(tag)
    ids = {pid: t for pid, t in webviews()}; ids.update({q: "APP" for q in _pids})
    for pid, t in ids.items():
        h = k.OpenProcess(0x400, False, pid); f = ctypes.c_uint32(99)
        ok = k.GetProcessMitigationPolicy(h, 6, ctypes.byref(f), 4)
        print(f"RESULT {tag}: {t} extension-point flag {f.value if ok else 'error %d' % ctypes.get_last_error()}", flush=True)
Path("l.c").write_text(r"""
#define _WIN32_WINNT 0x0A00
#include <windows.h>
#include <stdio.h>
int main(int c,char**v){STARTUPINFOEXA si={0};PROCESS_INFORMATION pi;SIZE_T n=0;DWORD64 m=1ULL<<32;
si.StartupInfo.cb=sizeof si;InitializeProcThreadAttributeList(0,1,0,&n);si.lpAttributeList=malloc(n);
InitializeProcThreadAttributeList(si.lpAttributeList,1,0,&n);
if(!UpdateProcThreadAttribute(si.lpAttributeList,0,0x20007,&m,sizeof m,0,0))printf("attr %lu\n",GetLastError());
if(!CreateProcessA(v[1],0,0,0,0,EXTENDED_STARTUPINFO_PRESENT,0,0,&si.StartupInfo,&pi)){printf("0\n");return 1;}
printf("%lu\n",pi.dwProcessId);fflush(stdout);WaitForSingleObject(pi.hProcess,INFINITE);return 0;}
""")
print(sh("gcc -include stdlib.h -o l.exe l.c"))
real = subprocess.Popen
class Launched:
    def __init__(self):
        self.l = real([str(Path("l.exe").resolve()), str(EXE)], stdout=subprocess.PIPE, text=True)
        self.pid = int(self.l.stdout.readline())
    def kill(self): kill(self.pid)
    def wait(self, t=None): return self.l.wait(t)
round_("no policy", 2)
subprocess.Popen = lambda a, *r, **kw: Launched() if a == [str(EXE)] else real(a, *r, **kw)
round_("policy at creation", 8)
subprocess.Popen = real
flag = ctypes.c_uint32(1)
print("RESULT set policy:", k.SetProcessMitigationPolicy(6, ctypes.byref(flag), 4))
round_("policy on parent", 2)
hp.kill()
