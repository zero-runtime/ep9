#!/usr/bin/env python3
"""Writes the llhttp request vectors of ep9_http (R40 W4-3, plan section 6.6) from an llhttp
clone at v9.4.4.

    python3 -I crates/ep9_http/data/port-llhttp.py <llhttp clone>           # writes the files
    python3 -I crates/ep9_http/data/port-llhttp.py --check <llhttp clone>   # compares them

The clone must be at the v9.4.4 source tag (commit LLHTTP_COMMIT). For each file
test/request/<name>.md it writes crates/ep9_http/tests/data/llhttp-<name>.vec with the cases
of type "request" (a file with none is not written).

```text
md case:   ## <heading>  <!-- meta={...} -->  ```http <input>```  ```log <events>```
input:     the steps of llhttp's test/md-test.ts (trailing newline off, escaped newlines
           off, every newline -> CR LF, \\r \\n \\t \\f \\xHH \\NNN), then UTF-8 (the fixture
           passes the input as a process argument)
log ->     headers complete            @want head (method, url, version spans; the body kind
                                       from flags: 0x8 chunked, 0x20 len:<content_length>;
                                       keep and continue by ep9's rules, from the header bytes)
           header_field/value spans    @want hdr (spans joined; the value without leading and
           (before the head ends)      trailing SP/HTAB, as Conn::header gives it)
           span[body] .. message complete   @want body (the spans joined; also when empty)
           error code=N                @want reject any (llhttp gives no status)
           end of log                  @want needmore, or close after a keep=0 message
skipped:   SKIP_TYPES (each type with its reason), SKIP_META (meta keys with a reason)
DIFFERS:   the cases where ep9's rule differs: the reason (the row of the crate doc's rule
           table) and the wants that ep9 gives
```

Every file has "@file-opt host=off": these are parser tests, with no Host line in most. An
input with an e-mail-like text gets "%40" for its "@" (the push-scan rule; the target is
opaque, so the result is the same) and a comment line. Python stdlib only; --check exits 1
on a difference.
"""

import json
import os
import re
import subprocess
import sys

ROOT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", ".."))
OUT = os.path.join(ROOT, "crates", "ep9_http", "tests", "data")
LLHTTP_COMMIT = "82755cf32a23b88c87ac8ef9b8bec649fb06ddf5"
FILES = [
    "connection",
    "content-length",
    "finish",
    "invalid",
    "lenient-header-value-relaxed",
    "lenient-headers",
    "lenient-version",
    "method",
    "pausing",
    "pipelining",
    "sample",
    "transfer-encoding",
    "uri",
]

# Types that are not ported, each with its reason.
SKIP_TYPES = {
    "request-finish": "tests llhttp_finish() at the end of the stream; ep9_http has no finish call (the IO layer closes)",
    "request-lenient-all": "a lenient mode; ep9_http has no lenient mode (R40 3.2)",
    "request-lenient-headers": "a lenient mode; ep9_http has no lenient mode (R40 3.2)",
    "request-lenient-keep-alive": "a lenient mode; ep9_http has no lenient mode (R40 3.2)",
    "request-lenient-chunked-length": "a lenient mode; ep9_http has no lenient mode (R40 3.2)",
    "request-lenient-transfer-encoding": "a lenient mode; ep9_http has no lenient mode (R40 3.2)",
    "request-lenient-version": "a lenient mode; ep9_http has no lenient mode (R40 3.2)",
    "request-lenient-header-value-relaxed": "a lenient mode; ep9_http has no lenient mode (R40 3.2)",
    "request-lenient-optional-lf-after-cr": "a lenient mode; ep9_http has no lenient mode (R40 3.2)",
    "request-lenient-optional-crlf-after-chunk": "a lenient mode; ep9_http has no lenient mode (R40 3.2)",
    "request-lenient-spaces-after-chunk-size": "a lenient mode; ep9_http has no lenient mode (R40 3.2)",
}

# Meta keys whose cases are not ported, each with its reason.
SKIP_META = {
    "pause": "tests llhttp's pause and resume from a callback; ep9_http has no callbacks (its Busy state is tested in the crate)",
    "skipBody": "tests the callback that tells llhttp to skip a body; ep9_http has no callbacks",
    "skip": "llhttp skips this case itself",
}

# The cases where ep9's rule differs from llhttp: (file, case name) -> (reason, action, wants).
# The reason names the rule of the crate doc (src/lib.rs) or the plan line. action "tail": the
# last want that the llhttp log gives (its end: reject, needmore or close) is replaced by
# `wants`; "all": `wants` are all the wants.
AFTER_CLOSE = "state diagram: after a keep=0 message the Conn gives Close and drops the rest; llhttp refuses the bytes after it"
UPGRADE = "plan 1.3: Upgrade is a plain header with no effect; the bytes after the message parse as the next request (llhttp pauses on Upgrade)"
WAIT_HEAD = "order of decision: the head parse runs when the empty line has come; the input stops before it, so the Conn waits (llhttp refuses at the byte)"
ANY_TOKEN = "F20: any token is a method (llhttp knows a fixed list of methods)"
CONNECT = "F21: CONNECT gives 400 (llhttp pauses on CONNECT)"
NOT_HTTP = "F20: a protocol other than HTTP/<digit>.<digit> gives 400 (llhttp takes RTSP and ICE)"
TE_ONLY_CHUNKED = "F11: Transfer-Encoding must be exactly one field with the value chunked"
DIFFERS = {
    ("connection", "no-restart-when-keep-alive-is-off-1-0"): (AFTER_CLOSE, "tail", ["close"]),
    ("connection", "crlf-between-requests-explicit-close"): (AFTER_CLOSE, "tail", ["close"]),
    ("connection", "crlf-between-requests-explicit-close-followed-by-tab"): (AFTER_CLOSE, "tail", ["close"]),
    ("connection", "multiple-tokens-with-folding-and-lws"): (UPGRADE, "tail", ["needmore"]),
    ("connection", "setting-a-flag-and-pausing"): (UPGRADE, "tail", ["needmore"]),
    ("connection", "emitting-part-of-body-and-pausing"): (UPGRADE, "tail", ["needmore"]),
    ("connection", "upgrade-get-request"): (UPGRADE, "tail", ["needmore"]),
    ("connection", "upgrade-post-request"): (UPGRADE, "tail", ["needmore"]),
    ("content-length", "error-on-content-length-overflow"): (WAIT_HEAD, "all", ["needmore"]),
    ("content-length", "error-on-duplicate-content-length"): (WAIT_HEAD, "all", ["needmore"]),
    ("invalid", "http-protocol-and-announce-method"): (
        ANY_TOKEN,
        "all",
        ["head ANNOUNCE /music/sweet/music HTTP/1.0 body=none keep=0", "hdr Host: example.com", "close"],
    ),
    ("invalid", "invalid-method"): (ANY_TOKEN, "all", ["head MKCOLA / HTTP/1.1 body=none keep=1", "needmore"]),
    ("invalid", "invalid-http-version"): (WAIT_HEAD, "all", ["needmore"]),
    ("invalid", "invalid-space-after-start-line"): (WAIT_HEAD, "all", ["needmore"]),
    ("method", "connect-request"): (CONNECT, "all", ["reject 400"]),
    ("method", "connect-request-with-caps"): (CONNECT, "all", ["reject 400"]),
    ("method", "connect-with-body"): (CONNECT, "all", ["reject 400"]),
    ("method", "source-request-with-ice"): (NOT_HTTP, "all", ["reject 400"]),
    ("method", "options-request-with-rtsp"): (NOT_HTTP, "all", ["reject 400"]),
    ("method", "announce-request-with-rtsp"): (NOT_HTTP, "all", ["reject 400"]),
    ("method", "pri-request-http2"): (
        "F20: PRI is a plain token method (no HTTP/2 preface check); the next line SM is a bad request line",
        "all",
        ["head PRI * HTTP/1.1 body=none keep=1", "reject 400"],
    ),
    ("sample", "no-http-version"): ("F20: a request line with no version (HTTP/0.9) gives 400", "all", ["reject 400"]),
    ("transfer-encoding", "ignoring-pigeons"): (TE_ONLY_CHUNKED, "all", ["reject 400"]),
    ("transfer-encoding", "post-with-chunked-as-last-transfer-encoding"): (TE_ONLY_CHUNKED, "all", ["reject 400"]),
    ("transfer-encoding", "post-with-chunked-as-last-transfer-encoding-multiple-headers"): (
        TE_ONLY_CHUNKED,
        "all",
        ["reject 400"],
    ),
    ("transfer-encoding", "post-with-chunkedchunked-as-transfer-encoding"): (TE_ONLY_CHUNKED, "all", ["reject 400"]),
    ("uri", "disallow-utf-8-in-uri-path-in-strict-mode"): (
        "F20: target bytes 0x80-0xFF in valid UTF-8 are taken (httparse; the target is opaque)",
        "all",
        ["head GET /\\xce\\xb4\\xc2\\xb6/\\xce\\xb4t/pope?q=1#narf HTTP/1.1 body=none keep=1", "hdr Host: github.com", "needmore"],
    ),
    ("uri", "underscore-in-hostname"): (CONNECT, "all", ["reject 400"]),
}
USED_DIFFERS = set()

EMAIL = re.compile(rb"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}")
TCHAR = set(b"!#$%&'*+-.^_`|~0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz")


def md_input(text):
    """The input steps of llhttp's test/md-test.ts, then UTF-8."""
    if text.endswith("\n"):  # JS /\n$/ (no m flag): the last newline only
        text = text[:-1]
    text = re.sub(r"\\(\r\n|\r|\n)", "", text)
    text = re.sub(r"\r\n|\r|\n", "\r\n", text)
    text = text.replace("\\r", "\r").replace("\\n", "\n").replace("\\t", "\t").replace("\\f", "\f")
    text = re.sub(r"\\x([0-9a-fA-F]+)", lambda m: chr(int(m.group(1), 16)), text)
    text = re.sub(r"\\([0-7]{1,3})", lambda m: chr(int(m.group(1), 8)), text)
    if "${" in text:
        raise ValueError("an input with inline JavaScript")
    return text.encode("utf-8")


def parse_md(path):
    """The cases of an mdgator file: (heading, heading line, meta, http text, log text, log end
    line); lines count from 1."""
    with open(path, encoding="utf-8") as f:
        lines = f.read().split("\n")
    cases = []
    heading, hline, meta = None, 0, None
    cur = None
    i = 0
    while i < len(lines):
        line = lines[i]
        nxt = lines[i + 1] if i + 1 < len(lines) else ""
        m = re.match(r"^#+\s+(.*)$", line)
        if m:
            heading, hline, meta = m.group(1).strip(), i + 1, None
        elif line.strip() and re.match(r"^(=+|-+)$", nxt) and not line.startswith("```"):
            heading, hline, meta = line.strip(), i + 1, None
            i += 1
        m = re.match(r"^<!--\s*meta=(.*)\s*-->$", line)
        if m:
            meta = json.loads(m.group(1))
        if line.startswith("```http") or line.startswith("```log"):
            kind = line[3:].strip()
            body = []
            i += 1
            while not lines[i].startswith("```"):
                body.append(lines[i])
                i += 1
            text = "".join(b + "\n" for b in body)
            if kind == "http":
                cur = {"name": heading, "line": hline, "meta": meta, "http": text}
                cases.append(cur)
            else:
                if cur is None or "log" in cur:
                    raise ValueError("%s:%d: a log with no http block" % (path, i))
                cur["log"] = text
                cur["end"] = i + 1
        i += 1
    return cases


def trim(b):
    return b.strip(b" \t")


def tokens(v):
    return [trim(t).lower() for t in v.split(b",")]


def ep9_flags(version, headers):
    """keep-alive and expect-continue by ep9's rules (crate doc): 1.1 with no `close` token,
    and 1.1 with exactly one Expect field equal to 100-continue."""
    h11 = version == b"1.1"
    close = any(n.lower() == b"connection" and b"close" in tokens(v) for n, v in headers)
    expect = [v for n, v in headers if n.lower() == b"expect"]
    cont = h11 and len(expect) == 1 and trim(expect[0]).lower() == b"100-continue"
    return h11 and not close, cont


SPAN = re.compile(r'^off=(\d+) len=(\d+) span\[([a-z_]+)\]=')
HEAD = re.compile(r"^off=\d+ headers complete method=\d+ v=(\d+)/(\d+) flags=([0-9a-f]+) content_length=(\d+)$")


def wants(data, log):
    """The ep9 wants that llhttp's log gives (before the DIFFERS table)."""
    out = []
    msg = None
    for line in log.split("\n"):
        if not line:
            continue
        m = SPAN.match(line)
        if m:
            off, n, kind = int(m.group(1)), int(m.group(2)), m.group(3)
            piece = data[off : off + n]
            if msg is None:
                raise ValueError("a span before message begin: %s" % line)
            if msg["state"] == "body":
                if kind == "body":
                    msg["body"] += piece
                continue
            msg["spans"][kind] = msg["spans"].get(kind, b"") + piece
            continue
        rest = line.split(" ", 1)[1] if " " in line else line
        if rest == "message begin":
            msg = {"state": "head", "body": b"", "spans": {}, "headers": [], "name": None}
        elif rest == "header_field complete" and msg["state"] == "head":
            msg["name"] = msg["spans"].pop("header_field", b"")
        elif rest == "header_value complete" and msg["state"] == "head":
            msg["headers"].append((msg["name"], trim(msg["spans"].pop("header_value", b""))))
            msg["name"] = None
        elif rest.startswith("headers complete"):
            m = HEAD.match(line)
            if not m:
                raise ValueError("a headers complete line of another form: %s" % line)
            version = ("%s.%s" % (m.group(1), m.group(2))).encode()
            flags = int(m.group(3), 16)
            headers = msg["headers"]
            if msg["name"] is not None:
                headers.append((msg["name"], b""))
            keep, cont = ep9_flags(version, headers)
            if flags & 0x8:
                body = "chunked"
            elif flags & 0x20:
                body = "len:%d" % int(m.group(4))
            else:
                body = "none"
            msg.update(state="body", kind=body, keep=keep)
            sp = msg["spans"]
            out.append(
                "head %s %s %s/%s body=%s keep=%d%s"
                % (
                    esc(sp.get("method", b"")),
                    esc(sp.get("url", b"")),
                    esc(sp.get("protocol", b"HTTP")),
                    version.decode(),
                    body,
                    keep,
                    " continue" if cont else "",
                )
            )
            for name, value in headers:
                out.append("hdr %s:%s" % (esc(name), (" " + esc(value)) if value else ""))
        elif rest == "message complete":
            if msg["kind"] != "none":
                out.append("body %s" % esc(msg["body"]) if msg["body"] else "body")
            msg["state"] = "done"
        elif rest.startswith("error code="):
            out.append("reject any")
            return out
        elif rest in ("reset", "pause", "skip body") or rest.startswith("chunk") or re.match(r"^[a-z_]+ complete$", rest):
            continue
        else:
            raise ValueError("a log line of another form: %s" % line)
    if msg is not None and msg["state"] == "done" and not msg["keep"]:
        out.append("close")
    else:
        out.append("needmore")
    return out


def esc(b):
    s = []
    for c in b:
        if c == 0x0D:
            s.append("\\r")
        elif c == 0x0A:
            s.append("\\n")
        elif c == 0x09:
            s.append("\\t")
        elif c == 0x5C:
            s.append("\\\\")
        elif 0x20 <= c <= 0x7E:
            s.append(chr(c))
        else:
            s.append("\\x%02x" % c)
    t = "".join(s)
    if t.endswith(" "):
        t = t[:-1] + "\\x20"
    return t


def in_lines(data):
    """@in lines: one per input line (cut after each LF)."""
    out = []
    start = 0
    for i, c in enumerate(data):
        if c == 0x0A:
            out.append(data[start : i + 1])
            start = i + 1
    if start < len(data):
        out.append(data[start:])
    return ["@in " + esc(p) for p in out]


def slug(name):
    s = re.sub(r"[^a-z0-9]+", "-", name.lower()).strip("-")
    return s or "case"


def port(clone, name, skipped):
    path = os.path.join(clone, "test", "request", name + ".md")
    rel = "test/request/%s.md" % name
    body = []
    names = set()
    n = 0
    for case in parse_md(path):
        meta = case["meta"] or {}
        where = "%s:%d-%d" % (rel, case["line"], case["end"])
        ty = meta.get("type")
        if ty in SKIP_TYPES:
            skipped.append((where, case["name"], SKIP_TYPES[ty]))
            continue
        hit = [k for k in SKIP_META if meta.get(k)]
        if hit:
            skipped.append((where, case["name"], SKIP_META[hit[0]]))
            continue
        if ty != "request":
            raise ValueError("%s: a type with no rule: %r" % (where, ty))
        cname = slug(case["name"])
        k = 2
        while cname in names:
            cname = "%s-%d" % (slug(case["name"]), k)
            k += 1
        names.add(cname)
        data = md_input(case["http"])
        notes = []
        if EMAIL.search(data):
            data = EMAIL.sub(lambda m: m.group(0).replace(b"@", b"%40"), data)
            notes.append("# the input has %40 for the @ of an e-mail-like text (the push-scan rule)")
        want = wants(data, case["log"])
        differs = DIFFERS.get((name, cname))
        body += notes
        body.append("@case " + cname)
        body.append("@src " + where)
        body += in_lines(data)
        if differs:
            USED_DIFFERS.add((name, cname))
            reason, action, more = differs
            want = (want[:-1] + more) if action == "tail" else list(more)
            body.append("@differs " + reason)
        for w in want:
            if w.startswith("head ") and w.split(" ")[3] not in ("HTTP/1.0", "HTTP/1.1"):
                raise ValueError("%s: a head of another protocol with no DIFFERS line: %s" % (where, w))
        body += ["@want " + w for w in want]
        body.append("@end")
        body.append("")
        n += 1
    if n == 0:
        return None, 0
    head = [
        "# Copyright \u00a9 2018 Fedor Indutny. MIT License: the licence text is in THIRD-PARTY-LICENSE,",
        "# entry \"llhttp (MIT)\".",
        "# Ported for ep9 from llhttp %s at %s" % (rel, LLHTTP_COMMIT),
        "# Made by crates/ep9_http/data/port-llhttp.py from that file (do not edit by hand): the",
        "# request cases, as input bytes and the events that ep9_http must give.",
        "",
        "@file-opt host=off",
        "",
    ]
    return "\n".join(head + body).rstrip("\n") + "\n", n


def main():
    args = sys.argv[1:]
    check = bool(args) and args[0] == "--check"
    if check:
        args = args[1:]
    if len(args) != 1:
        print(__doc__, file=sys.stderr)
        return 2
    clone = args[0]
    head = subprocess.run(["git", "-C", clone, "rev-parse", "HEAD"], check=True, capture_output=True).stdout.decode().strip()
    if head != LLHTTP_COMMIT:
        print("port-llhttp: the clone is at %s, not %s" % (head, LLHTTP_COMMIT), file=sys.stderr)
        return 2
    skipped = []
    bad = 0
    total = 0
    used = set()
    for name in FILES:
        text, n = port(clone, name, skipped)
        total += n
        if text is None:
            continue
        out = os.path.join(OUT, "llhttp-%s.vec" % name)
        used.add(name)
        if check:
            try:
                with open(out, encoding="utf-8") as f:
                    old = f.read()
            except OSError:
                old = None
            if old != text:
                print("port-llhttp: %s differs" % os.path.relpath(out, ROOT))
                bad += 1
        else:
            with open(out, "w", encoding="utf-8", newline="\n") as f:
                f.write(text)
    for key in DIFFERS:
        if key not in USED_DIFFERS:
            print("port-llhttp: a DIFFERS key of no case: %r" % (key,))
            bad += 1
    print("port-llhttp: %d cases ported, %d skipped, %d differences" % (total, len(skipped), bad))
    for where, name, why in skipped:
        print("  skip %s (%s): %s" % (where, name, why))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
