"""Runs a program in a terminal of its own, for tests/stdio.rs (std has no way to make one).

  python3 terminal.py '<steps>' <program> <args>...

`steps` is a JSON list of [what, value]; each step waits until the program has written the line "ready"
once more, so no step depends on the speed of the machine:
  ["type", "text"]   the text comes from the keyboard
  ["size", [c, r]]   the window gets another size
  ["eof", 0]         ctrl+d
  ["send", 15]       another process sends this signal
  ["background", 15] the only step: another program takes the terminal, then the signal comes
  ["raw", 15]        the only step: the signal comes as soon as the terminal is in another mode, with no "ready"; 30 times
  ["files", 40]      only as the first step: the program can have so many open files
The window has 80 columns and 24 rows at the start. Prints what the program wrote, then a line with its
exit status and whether the terminal has its first mode again. On Windows the only step is ["break", 0]:
ctrl+break for a program whose output is a pipe.
"""
import json
import os
import signal
import subprocess
import sys

steps, command = json.loads(sys.argv[1]), sys.argv[2:]
sys.stdout.reconfigure(newline="\n")

if os.name == "nt":
    p = subprocess.Popen(command, stdout=subprocess.PIPE, creationflags=subprocess.CREATE_NEW_PROCESS_GROUP)
    out = b""
    for i in range(len(steps)):
        while out.count(b"ready") <= i and (line := p.stdout.readline()):
            out += line
        p.send_signal(signal.CTRL_BREAK_EVENT)
    out += p.stdout.read()
    print(out.decode().replace("\r\n", "\n") + f"status {p.wait(30) & 0xffffffff}")
    sys.exit()

import fcntl
import pty
import resource
import select
import struct
import termios
import time


def resize(columns, rows):
    fcntl.ioctl(master, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0))


master, slave = pty.openpty()
resize(80, 24)
first = termios.tcgetattr(master)


files = steps.pop(0)[1] if steps[:1] and steps[0][0] == "files" else None


def session():
    os.setsid()
    fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
    if files:
        resource.setrlimit(resource.RLIMIT_NOFILE, (files, files))


def mode():
    now = termios.tcgetattr(master)[:4]
    if sys.platform == "darwin":
        now[3] &= ~0x20000000  # PENDIN: the system sets it with the new mode, for the next read
    return now


if steps[:1] and steps[0][0] == "background":
    # This process leads the session and takes the terminal back from the program, which has a group of its own.
    if os.fork():
        sys.exit(os.waitstatus_to_exitcode(os.wait()[1]))
    session()
    signal.signal(signal.SIGTTOU, signal.SIG_IGN)
    # (a child would keep the "ignore" of its parent)
    own = lambda: (os.setpgid(0, 0), signal.signal(signal.SIGTTOU, signal.SIG_DFL))
    behind = subprocess.Popen(command, stdin=slave, stdout=subprocess.PIPE, preexec_fn=own)
    os.tcsetpgrp(slave, behind.pid)
    behind.send_signal(signal.SIGCONT)
    behind.stdout.readline()
    raw = mode() != first[:4]
    os.tcsetpgrp(slave, os.getpgrp())
    behind.send_signal(steps[0][1])
    end, seen = time.time() + 20, 0
    while not seen and time.time() < end:
        seen, status = os.waitpid(behind.pid, os.WNOHANG | os.WUNTRACED)
        time.sleep(0.01)
    what = "no end" if not seen else "stopped" if os.WIFSTOPPED(status) else f"status {os.waitstatus_to_exitcode(status)}"
    same = mode() == first[:4]
    print(f"raw {raw}\n{what} mode {'same' if same else 'changed'}", flush=True)
    os.killpg(behind.pid, signal.SIGKILL) if what in ("no end", "stopped") else None
    os._exit(0)

if steps[:1] and steps[0][0] == "raw":
    ends = set()
    for _ in range(30):
        p = subprocess.Popen(command, stdin=slave)
        while mode() == first[:4] and p.poll() is None:
            pass
        p.send_signal(steps[0][1])
        ends.add(f"status {p.wait()} mode {'same' if mode() == first[:4] else 'changed'}")
        termios.tcsetattr(slave, termios.TCSANOW, first)
    print(", ".join(sorted(ends)))
    sys.exit()


p = subprocess.Popen(command, stdin=slave, stdout=slave, stderr=slave, preexec_fn=session)
out, seen = b"", 0
while True:
    ended = p.poll() is not None
    if select.select([master], [], [], 0 if ended else 0.05)[0]:
        # The end: an error on Linux, an empty part on macOS.
        try:
            part = os.read(master, 65536)
        except OSError:
            break
        if not part:
            break
        out += part
    elif ended:
        break
    if steps and out.count(b"ready") > seen:
        seen += 1
        what, value = steps.pop(0)
        if what == "type":
            os.write(master, value.encode())
        elif what == "size":
            resize(*value)
        elif what == "eof":
            os.write(master, b"\x04")
        elif what == "send":
            p.send_signal(value)
same = termios.tcgetattr(master)[:4] == first[:4]
print(out.decode().replace("\r\n", "\n") + f"status {p.wait()} mode {'same' if same else 'changed'}")
