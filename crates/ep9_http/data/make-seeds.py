#!/usr/bin/env python3
"""Writes the seeds of the fuzz target http_feed from the vector files of ep9_http (R40 W4-3,
plan section 4.2).

    python3 -I crates/ep9_http/data/make-seeds.py            # writes fuzz/seeds/http_feed/
    python3 -I crates/ep9_http/data/make-seeds.py --check    # compares with the commit HEAD

One seed per case of crates/ep9_http/tests/data/*.vec: the name is <file>-<case>, the bytes
are the fuzz input form of fuzz/fuzz_targets/http_feed.rs: the flags byte of the case options
(bit 0: the TINY limits head=256 headers=8 body=512; bit 1: host=off, from @file-opt or
@opt), no cut (a zero byte), then the input of the case, cut to its first 4,094 bytes, so a
seed is at most 4,096 bytes (the -max_len of fuzz/scripts/run.sh). A case with other limits
gets no seed (the input form has no way to give them); the tool prints how many. A seed with
the bytes of an earlier one is not written. The reader takes only the lines it needs
(@file-opt, @case, @opt, @in, @in-repeat, @end); the Rust reader (tests/support/vecfile.rs)
checks the rest of the form.

--check reads each seed with `git show HEAD:<path>` (the committed blob, so an end-of-line
change in the index shows), compares the bytes and the file list, and exits 1 on a
difference. Python stdlib only.
"""

import os
import subprocess
import sys

ROOT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
DATA = os.path.join(ROOT, "crates", "ep9_http", "tests", "data")
OUT = "fuzz/seeds/http_feed"
MAX_DATA = 4096 - 2
DEFAULT = {"head": 16384, "headers": 100, "body": 1 << 20}
TINY = {"head": 256, "headers": 8, "body": 512}
FILES = ["node-parser.vec", "node-reject.vec", "ep9-extra.vec"] + [
    "llhttp-%s.vec" % n
    for n in [
        "connection",
        "content-length",
        "invalid",
        "lenient-header-value-relaxed",
        "lenient-headers",
        "method",
        "pipelining",
        "sample",
        "transfer-encoding",
        "uri",
    ]
]


def unescape(s):
    out = bytearray()
    i = 0
    while i < len(s):
        c = s[i]
        if c != "\\":
            if not " " <= c <= "~":
                raise ValueError("a raw byte that is not printable ASCII: %r" % s)
            out.append(ord(c))
            i += 1
            continue
        n = s[i + 1 : i + 2]
        if n == "x":
            out.append(int(s[i + 2 : i + 4], 16))
            i += 4
            continue
        out += {"r": b"\r", "n": b"\n", "t": b"\t", "\\": b"\\"}[n]
        i += 2
    return bytes(out)


def read_opts(text, into):
    for kv in text.split(" "):
        k, _, v = kv.partition("=")
        if k == "host":
            into["host"] = {"on": True, "off": False}[v]
        elif k in DEFAULT:
            into[k] = int(v)
        else:
            raise ValueError("an unknown option: %r" % kv)


def flags(opts):
    """The flags byte of a case, or None when its limits are neither the default nor TINY."""
    limits = {k: opts[k] for k in DEFAULT}
    if limits == DEFAULT:
        f = 0
    elif limits == TINY:
        f = 1
    else:
        return None
    return f | (0 if opts["host"] else 2)


def cases(name):
    with open(os.path.join(DATA, name), encoding="utf-8") as f:
        lines = f.read().split("\n")
    file_opts = dict(DEFAULT, host=True)
    cur = None
    for line in lines:
        tag, _, rest = line.partition(" ")
        if tag == "@file-opt" and cur is None:
            read_opts(rest, file_opts)
        elif tag == "@case":
            cur = (rest, bytearray(), dict(file_opts))
        elif tag == "@opt" and cur is not None:
            read_opts(rest, cur[2])
        elif tag == "@in" and cur is not None:
            cur[1].extend(unescape(rest))
        elif tag == "@in-repeat" and cur is not None:
            k, _, b = rest.partition(" ")
            cur[1].extend(unescape(b) * int(k))
        elif tag == "@end" and cur is not None:
            yield cur[0], bytes(cur[1]), cur[2]
            cur = None


SKIPPED = []


def seeds():
    out = {}
    seen = set()
    for name in FILES:
        stem = name[: -len(".vec")]
        for case, data, opts in cases(name):
            f = flags(opts)
            if f is None:
                SKIPPED.append("%s %s" % (name, case))
                continue
            blob = bytes([f, 0]) + data[:MAX_DATA]
            if blob in seen:
                continue
            seen.add(blob)
            file = "%s-%s" % (stem, case)
            if not all(c.isalnum() or c in "-._" for c in file) or file in out:
                raise ValueError("a bad or repeated seed name: %s" % file)
            out[file] = blob
    return out


def check(want):
    listed = subprocess.run(
        ["git", "-C", ROOT, "ls-tree", "--name-only", "HEAD", OUT + "/"],
        check=True,
        capture_output=True,
    ).stdout.decode()
    have = sorted(p.rsplit("/", 1)[-1] for p in listed.split("\n") if p)
    bad = 0
    if have != sorted(want):
        print("make-seeds: the file list of %s at HEAD differs: %d files, want %d" % (OUT, len(have), len(want)))
        bad += 1
    for file in sorted(set(have) & set(want)):
        blob = subprocess.run(
            ["git", "-C", ROOT, "show", "HEAD:%s/%s" % (OUT, file)],
            check=True,
            capture_output=True,
        ).stdout
        if blob != want[file]:
            print("make-seeds: %s/%s differs at HEAD" % (OUT, file))
            bad += 1
    print("make-seeds: %d seeds, %d differences, %d cases with other limits (no seed)" % (len(want), bad, len(SKIPPED)))
    return 1 if bad else 0


def main():
    want = seeds()
    if sys.argv[1:] == ["--check"]:
        return check(want)
    if sys.argv[1:]:
        print(__doc__, file=sys.stderr)
        return 2
    out = os.path.join(ROOT, OUT)
    os.makedirs(out, exist_ok=True)
    for old in os.listdir(out):
        if old not in want:
            os.remove(os.path.join(out, old))
    for file, blob in want.items():
        with open(os.path.join(out, file), "wb") as f:
            f.write(blob)
    print("make-seeds: wrote %d seeds to %s, %d cases with other limits (no seed)" % (len(want), OUT, len(SKIPPED)))
    for case in SKIPPED:
        print("  no seed: %s" % case)
    return 0


if __name__ == "__main__":
    sys.exit(main())
