"""Check that Ctrl+Break leaves the console as it was. Runs inside a hidden pseudo console.

Usage, from the project root, after `cargo build --release -p te-examples --example noise`:

    python scripts\\conpty.py 100 30 out\\ctrl_break.out . 30 -- python scripts\\ctrl_break.py engine\\target\\release\\examples\\noise.exe out\\ctrl_break.txt

The report must show `during` different from `before` (the engine took the console over) and `after`
equal to `before` (code page and input mode are back).
"""

import ctypes
import subprocess
import sys
import time
from ctypes import wintypes

k = ctypes.WinDLL("kernel32", use_last_error=True)
k.CreateFileW.restype = wintypes.HANDLE
k.GetConsoleMode.argtypes = [wintypes.HANDLE, ctypes.POINTER(wintypes.DWORD)]
conin = k.CreateFileW("CONIN$", 0xC0000000, 3, None, 3, 0, None)


def state():
    mode = wintypes.DWORD()
    k.GetConsoleMode(conin, ctypes.byref(mode))
    return (k.GetConsoleOutputCP(), hex(mode.value))


exe, report = sys.argv[1], sys.argv[2]
k.SetConsoleOutputCP(850)
before = state()
p = subprocess.Popen([exe, "--seconds", "30"], creationflags=subprocess.CREATE_NEW_PROCESS_GROUP)
time.sleep(2)
during = state()
k.GenerateConsoleCtrlEvent(1, p.pid)  # 1 = CTRL_BREAK_EVENT
code = p.wait(10)
time.sleep(0.3)
with open(report, "w") as f:
    f.write(f"before={before} during={during} after={state()} exit=0x{code & 0xffffffff:x}\n")
