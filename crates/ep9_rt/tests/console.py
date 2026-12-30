"""Runs programs in a console of their own, for tests/stdio.rs (Windows; std can type no keys there).

  python console.py <ep9rt> <folder>

Prints one line for each program: its name and what happened. A program writes what it sees to a file,
because the console takes its output.
"""
import ctypes
import os
import subprocess
import sys
import time
from ctypes import wintypes as w

EP9RT, FOLDER = sys.argv[-2:]
RESULT, LOG, OTHER, PROGRAM = (os.path.join(FOLDER, n) for n in ("result", "log", "other", "program.js"))
if len(sys.argv) == 3:
    new = subprocess.CREATE_NEW_CONSOLE
    subprocess.run([sys.executable, __file__, "inside", EP9RT, FOLDER], creationflags=new, timeout=100)
    print(open(RESULT, encoding="utf8").read())
    sys.exit()

k = ctypes.WinDLL("kernel32", use_last_error=True)


class Key(ctypes.Structure):
    _fields_ = [("down", w.BOOL), ("repeat", w.WORD), ("key", w.WORD), ("scan", w.WORD), ("unit", w.WCHAR), ("state", w.DWORD)]


class Event(ctypes.Structure):
    _fields_ = [("type", w.WORD), ("key", Key)]


class Place(ctypes.Structure):
    _fields_ = [("x", w.SHORT), ("y", w.SHORT)]


k.CreateFileW.restype = w.HANDLE
k.CreateFileW.argtypes = [w.LPCWSTR, w.DWORD, w.DWORD, ctypes.c_void_p, w.DWORD, w.DWORD, w.HANDLE]
k.WriteConsoleInputW.argtypes = [w.HANDLE, ctypes.POINTER(Event), w.DWORD, ctypes.POINTER(w.DWORD)]
k.ReadConsoleOutputCharacterW.argtypes = [w.HANDLE, w.LPWSTR, w.DWORD, Place, ctypes.POINTER(w.DWORD)]
k.SetConsoleScreenBufferSize.argtypes = [w.HANDLE, Place]
k.SetConsoleCtrlHandler.argtypes = [ctypes.c_void_p, w.BOOL]
k.GetConsoleMode.argtypes = [w.HANDLE, ctypes.POINTER(w.DWORD)]
keys, screen = (k.CreateFileW(n, 0xC0000000, 3, None, 3, 0, None) for n in ("CONIN$", "CONOUT$"))


def type_keys(text):
    """Each key goes down and up, as from a keyboard."""
    for c in text:
        for down in (1, 0):
            e, n = Event(1, Key(down, 1, 13 if c == "\r" else ord(c.upper()), 0, c, 0)), w.DWORD()
            k.WriteConsoleInputW(keys, ctypes.byref(e), 1, ctypes.byref(n))


def mode():
    m = w.DWORD()
    k.GetConsoleMode(keys, ctypes.byref(m))
    return m.value


def row(y):
    text, n = ctypes.create_unicode_buffer(81), w.DWORD()
    k.ReadConsoleOutputCharacterW(screen, text, 80, Place(0, y), ctypes.byref(n))
    return text.value.rstrip()


def log(path=LOG):
    return open(path, encoding="utf8").read() if os.path.exists(path) else ""


def wait(what, path=LOG):
    end = time.time() + 20
    while what not in log(path) and time.time() < end:
        time.sleep(0.02)


def run(name, program, acts=lambda: None, show=log):
    for path in (LOG, OTHER):
        if os.path.exists(path):
            os.remove(path)
    with open(PROGRAM, "w", encoding="utf8") as f:
        f.write("const log = (t) => require('fs').appendFileSync(process.argv[2], t + ' ');\n" + program)
    os.system("cls")
    first = mode()
    p = subprocess.Popen([EP9RT, PROGRAM, LOG])
    acts()
    status = p.wait(30)
    with open(RESULT, "a", encoding="utf8") as f:
        f.write(f"{name}: status {status & 0xffffffff}, mode {'same' if mode() == first else 'changed'}, {show().strip()}\n")


def another_program():
    """The first one has paused its stdin after a line: the next line is not its own."""
    wait("ready")
    type_keys("one\r")
    wait("paused")
    text = "import sys; f = open(sys.argv[1], 'a'); print('ready', file=f, flush=True); print(sys.stdin.readline().strip(), file=f)"
    other = subprocess.Popen([sys.executable, "-c", text, OTHER])
    wait("ready", OTHER)
    type_keys("two\r")
    try:
        other.wait(10)
    except subprocess.TimeoutExpired:
        other.kill()
    open(LOG + ".end", "w").close()


run("raw, exit", "process.stdin.setRawMode(true); log('raw'); process.exit(3)")
run("raw on and off", "process.stdin.setRawMode(true); process.stdin.setRawMode(false); log('off')")
run(
    "parts of a character",
    "const b = Buffer.from('a\\u4e00\\u00e9b\\n'); for (const x of b) process.stdout.write(Buffer.of(x)); process.stdout.write(b)",
    show=lambda: f"{row(0) == row(1)} {row(0)[0]}{row(0)[-1]} {chr(0xFFFD) in row(0)}",
)
# (std before Rust 1.101 gave an error for the first byte, and for all output after it)
page = k.GetConsoleOutputCP()
k.SetConsoleOutputCP(437)
run(
    "bytes that are no text",
    "for (const b of [[0xff], [97, 0xff, 98], [10]]) log(require('fs').writeSync(1, Buffer.from(b))); console.log('c')",
    show=lambda: f"{log().strip()}, {row(0)} {row(1)}",
)
k.SetConsoleOutputCP(page)
run(
    "the numbers of a console",
    # (one that is open only for writes has none, as in node)
    r"""const fs = require('fs'); const of = (f) => fs.fstatSync(fs.openSync('\\\\.\\CONOUT$', f)).isCharacterDevice();
       log(of('r+')); try { log(of('w')); } catch (e) { log(e.code); }""",
)
run(
    "a paused program",
    # (it still reads for a while after the line: the Return of the line goes up then)
    """process.stdin.on('data', (d) => { log(String(d).trim()); setTimeout(() => process.stdin.pause(), 100); setTimeout(() => log('paused'), 300); });
       log('ready'); const t = setInterval(() => { if (require('fs').existsSync(process.argv[2] + '.end')) clearInterval(t); }, 20);""",
    another_program,
    lambda: f"{log().strip()}, the other: {' '.join(log(OTHER).split())}",
)


def ctrl_c():
    """All programs of the console get it; this one takes it and does nothing."""
    wait("ready")
    k.GenerateConsoleCtrlEvent(0, 0)


def wider():
    wait("ready")
    k.SetConsoleScreenBufferSize(screen, Place(133, 300))


ALIVE = "setInterval(() => {}, 1e6); log('ready');"
# (the parent may have switched ctrl+c off for its children: on again, for this program and its own)
k.SetConsoleCtrlHandler(None, 0)
ignore = ctypes.WINFUNCTYPE(w.BOOL, w.DWORD)(lambda event: 1)
k.SetConsoleCtrlHandler(ignore, 1)
run("ctrl+c, a listener", "process.on('SIGINT', (s, n) => { log(s + n); process.exit(4); });" + ALIVE, ctrl_c)
run("ctrl+c, a listener that is gone", "process.once('SIGINT', () => {}); process.removeAllListeners('SIGINT');" + ALIVE, ctrl_c)
run("another size", "process.stdout.on('resize', () => { log(process.stdout.columns); process.exit(); });" + ALIVE, wider)
