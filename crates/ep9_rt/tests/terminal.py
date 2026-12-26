"""Runs a program in a terminal of its own, for tests/stdio.rs (std has no way to make one).

  python3 terminal.py '<steps>' <program> <args>...

`steps` is a JSON list of [what, value]; each step waits until the program has written the line "ready"
once more, so no step depends on the speed of the machine:
  ["type", "text"]   the text comes from the keyboard
  ["size", [c, r]]   the window gets another size
  ["eof", 0]         ctrl+d
The window has 80 columns and 24 rows at the start. Prints what the program wrote, then a line with its
exit status and whether the terminal has its first mode again.
"""
import fcntl
import json
import os
import pty
import select
import struct
import subprocess
import sys
import termios

steps, command = json.loads(sys.argv[1]), sys.argv[2:]
sys.stdout.reconfigure(newline="\n")


def resize(columns, rows):
    fcntl.ioctl(master, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0))


master, slave = pty.openpty()
resize(80, 24)
first = termios.tcgetattr(master)


def session():
    os.setsid()
    fcntl.ioctl(slave, termios.TIOCSCTTY, 0)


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
same = termios.tcgetattr(master)[:4] == first[:4]
print(out.decode().replace("\r\n", "\n") + f"status {p.wait()} mode {'same' if same else 'changed'}")
