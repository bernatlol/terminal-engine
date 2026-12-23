"""Run a program inside a real Windows pseudo console of a given size and capture what it writes.

Usage: python conpty.py COLS ROWS OUTFILE CWD TIMEOUT_S -- command [args...]
"""

import ctypes
import subprocess
import sys
import threading
import time
from ctypes import wintypes

k = ctypes.WinDLL("kernel32", use_last_error=True)


class COORD(ctypes.Structure):
    _fields_ = [("X", wintypes.SHORT), ("Y", wintypes.SHORT)]


class STARTUPINFOW(ctypes.Structure):
    _fields_ = [
        ("cb", wintypes.DWORD),
        ("lpReserved", wintypes.LPWSTR),
        ("lpDesktop", wintypes.LPWSTR),
        ("lpTitle", wintypes.LPWSTR),
        ("dwX", wintypes.DWORD),
        ("dwY", wintypes.DWORD),
        ("dwXSize", wintypes.DWORD),
        ("dwYSize", wintypes.DWORD),
        ("dwXCountChars", wintypes.DWORD),
        ("dwYCountChars", wintypes.DWORD),
        ("dwFillAttribute", wintypes.DWORD),
        ("dwFlags", wintypes.DWORD),
        ("wShowWindow", wintypes.WORD),
        ("cbReserved2", wintypes.WORD),
        ("lpReserved2", ctypes.c_void_p),
        ("hStdInput", wintypes.HANDLE),
        ("hStdOutput", wintypes.HANDLE),
        ("hStdError", wintypes.HANDLE),
    ]


class STARTUPINFOEXW(ctypes.Structure):
    _fields_ = [("StartupInfo", STARTUPINFOW), ("lpAttributeList", ctypes.c_void_p)]


class PROCESS_INFORMATION(ctypes.Structure):
    _fields_ = [
        ("hProcess", wintypes.HANDLE),
        ("hThread", wintypes.HANDLE),
        ("dwProcessId", wintypes.DWORD),
        ("dwThreadId", wintypes.DWORD),
    ]


def check(ok, what):
    if not ok:
        raise OSError(ctypes.get_last_error(), what)


def run(cols, rows, cwd, command, timeout, send=()):
    """Returns (exit_code, output_bytes, seconds). `send` is a list of (delay_s, bytes) typed into the console."""
    k.CreatePipe.argtypes = [ctypes.POINTER(wintypes.HANDLE), ctypes.POINTER(wintypes.HANDLE), ctypes.c_void_p, wintypes.DWORD]
    in_read, in_write = wintypes.HANDLE(), wintypes.HANDLE()
    out_read, out_write = wintypes.HANDLE(), wintypes.HANDLE()
    check(k.CreatePipe(ctypes.byref(in_read), ctypes.byref(in_write), None, 0), "CreatePipe in")
    check(k.CreatePipe(ctypes.byref(out_read), ctypes.byref(out_write), None, 1 << 20), "CreatePipe out")

    hpc = ctypes.c_void_p()
    k.CreatePseudoConsole.argtypes = [COORD, wintypes.HANDLE, wintypes.HANDLE, wintypes.DWORD, ctypes.POINTER(ctypes.c_void_p)]
    k.CreatePseudoConsole.restype = ctypes.c_long
    hr = k.CreatePseudoConsole(COORD(cols, rows), in_read, out_write, 0, ctypes.byref(hpc))
    if hr != 0:
        raise OSError(f"CreatePseudoConsole failed: 0x{hr & 0xFFFFFFFF:08x}")

    size = ctypes.c_size_t()
    k.InitializeProcThreadAttributeList(None, 1, 0, ctypes.byref(size))
    attrs = ctypes.create_string_buffer(size.value)
    check(k.InitializeProcThreadAttributeList(attrs, 1, 0, ctypes.byref(size)), "InitializeProcThreadAttributeList")
    k.UpdateProcThreadAttribute.argtypes = [ctypes.c_void_p, wintypes.DWORD, ctypes.c_size_t, ctypes.c_void_p, ctypes.c_size_t, ctypes.c_void_p, ctypes.c_void_p]
    check(k.UpdateProcThreadAttribute(attrs, 0, 0x00020016, hpc, ctypes.sizeof(hpc), None, None), "UpdateProcThreadAttribute")

    si = STARTUPINFOEXW()
    si.StartupInfo.cb = ctypes.sizeof(si)
    # Without this flag the child would inherit this process's redirected std handles.
    si.StartupInfo.dwFlags = 0x00000100
    si.lpAttributeList = ctypes.cast(attrs, ctypes.c_void_p)
    pi = PROCESS_INFORMATION()
    cmdline = ctypes.create_unicode_buffer(subprocess.list2cmdline(command))
    start = time.perf_counter()
    check(
        k.CreateProcessW(None, cmdline, None, None, False, 0x00080000, None, cwd, ctypes.byref(si.StartupInfo), ctypes.byref(pi)),
        "CreateProcessW",
    )

    chunks = []
    k.ReadFile.argtypes = [wintypes.HANDLE, ctypes.c_void_p, wintypes.DWORD, ctypes.POINTER(wintypes.DWORD), ctypes.c_void_p]

    def reader():
        buf = ctypes.create_string_buffer(1 << 16)
        got = wintypes.DWORD()
        while k.ReadFile(out_read, buf, len(buf), ctypes.byref(got), None) and got.value:
            chunks.append(buf.raw[: got.value])

    t = threading.Thread(target=reader, daemon=True)
    t.start()

    def writer():
        for delay, data in send:
            time.sleep(delay)
            written = wintypes.DWORD()
            k.WriteFile(in_write, data, len(data), ctypes.byref(written), None)

    threading.Thread(target=writer, daemon=True).start()

    wait = k.WaitForSingleObject(pi.hProcess, int(timeout * 1000))
    elapsed = time.perf_counter() - start
    if wait != 0:
        k.TerminateProcess(pi.hProcess, 99)
    code = wintypes.DWORD()
    k.GetExitCodeProcess(pi.hProcess, ctypes.byref(code))
    time.sleep(0.3)
    k.ClosePseudoConsole.argtypes = [ctypes.c_void_p]
    k.ClosePseudoConsole(hpc)
    k.CloseHandle(out_write)
    k.CloseHandle(in_read)
    t.join(5)
    for h in (pi.hThread, pi.hProcess, in_write):
        k.CloseHandle(h)
    return code.value, b"".join(chunks), elapsed


if __name__ == "__main__":
    split = sys.argv.index("--")
    cols, rows, outfile, cwd, timeout = sys.argv[1:split]
    code, output, secs = run(int(cols), int(rows), cwd, sys.argv[split + 1 :], float(timeout))
    with open(outfile, "wb") as f:
        f.write(output)
    print(f"exit={code} seconds={secs:.2f} console_output_bytes={len(output)}")
