#!/usr/bin/env python3
# ep9 code, not ported from ada-url (R38 section 9.4: differential run (b) on IDNA inputs).
"""Differential run (b) of research 38 section 9.4 on the IDNA inputs (the done line of phase
U2): the port (crates/ep9_url, examples/urldiff.rs) against ada C++ v4.1.1 (ada_ref.c), line
for line. Never run in CI (the ada reference build is outside the repo tree; README.md).

    python3 -I tools/url-ref/run-b.py --urldiff <urldiff binary> --ada-ref <ada_ref binary> \\
        --repo <repo root> --ucd <Unicode 17.0.0 dir> --out <dir> [--seeded N] [--seed S]

Inputs (the domains, each kept once, in this order, with the source it came from first):
  idna17     IdnaTestV2.json of the node-test pin (Unicode 17; when the checkout is there):
             input and output of each case
  idna18     IdnaTestV2.json of the ada checkout (Unicode 18): the same
  removed    IdnaTestV2-removed.json of the ada checkout: the inputs
  toascii    toascii.json of the ada checkout: input and output
  txt        IdnaTestV2.txt of --ucd: source, toUnicode and toAsciiN of each line
  urlhost    the 4 urltestdata files of the ada checkout: each expected hostname, and the
             host text of each input with "//" (after the last '@', before ':', '/', '?', '#')
  seeded     N mutations (default 1,000,000; R38 section 9.4) of the ones above, with a fixed
             seed (Python's random.Random(S), S default 0x38B0002); a repeat is kept once
Runs (one urldiff and one ada_ref process per mode; the same bytes on both sides, through
urldiff --hex):
  to-ascii, to-unicode   every domain
  url                    "https://" + domain + "/x" (the WPT form) for every domain, then each
                         urltestdata case (input, with its base)
A mismatch is explained (rule R-UCD, R38 section 6.3) when the input, its percent-decode,
either answer, or an ACE label of one of these (decoded) holds a code point whose IDNA data
differ between the port's tables (crates/ep9_url/src/idna/tables.rs, Unicode 17.0.0) and ada
v4.1.1's (the table blob of third_party/ada-url/src/ada_idna.cpp, Unicode 18): the mapping
(status and string), Bidi_Class, combining mark, CCC, decomposition, composition pairs or
Joining_Type, read with the readers of crates/ep9_url/data/check-against-ada.py (the U2 table
check), for every code point. Every other mismatch is unexplained.
Writes <out>/<mode>.jsonl, <mode>.port, <mode>.ada and <out>/report.txt; prints the summary.
Exit 0 when there is no unexplained mismatch, 1 when there is one, 2 for a usage error.
"""

import argparse
import importlib.util
import json
import os
import pathlib
import random
import re
import subprocess
import sys
import urllib.parse

# Fragments the mutator inserts: ASCII and label syntax, the joiners and 2 viramas, Bidi
# classes (R, AL, AN, EN, NSM), combining marks, deviation and upper case characters, mapped,
# ignored and disallowed code points, 2 code points that Unicode 18 assigns, Balinese (Bidi
# changed in 18), astral code points, lone surrogates, URL delimiters and escapes.
FRAGMENTS = [
    "a", "b", "x", "z", "A", "Z", "0", "1", "9", "-", ".", "_", "xn--", "XN--", "xn--a",
    "‌", "‍", "्", "්", "क", "ශ",
    "א", "ב", "ا", "ب", "١", "۱", "ְ", "ل",
    "́", "̣", "̸", "ͅ",
    "ß", "ς", "É", "İ", "ẞ", "Σ",
    "Ａ", "。", "．", "⩴", " ", "％", "⒈", "㏿",
    "­", "​", "﻿", "᠎",
    "�", "͸", "", "\U000e0001", " ",
    "\U0003e8ac", "\U0003f8cd",
    "ᬺ", "ᬅ", "ᬼ", "ᭂ",
    "\U0001f600", "一", "\U00020000",
    "\ud800", "\udc00",
    "%", "%41", "%C3%A9", "%2E", "/", "?", "#", "\\", ":", "@", " ", "\t",
]


def table_differences(repo):
    """The code points whose IDNA data differ between the port's tables and ada v4.1.1's, with
    the readers of crates/ep9_url/data/check-against-ada.py (loaded from the repo)."""
    path = os.path.join(repo, "crates/ep9_url/data/check-against-ada.py")
    sys.dont_write_bytecode = True  # no __pycache__ in the tree
    spec = importlib.util.spec_from_file_location("check_against_ada", path)
    check = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(check)
    ada, _ = check.ada_tables(pathlib.Path(repo, "third_party/ada-url/src/ada_idna.cpp"))
    ours, version, _ = check.rust_tables(pathlib.Path(repo, "crates/ep9_url/src/idna/tables.rs"))
    diff = set()
    for cp in range(0x110000):
        if 0xD800 <= cp <= 0xDFFF:
            continue
        if (ours.mapping(cp) != ada.mapping(cp) or ours.bidi(cp) != ada.bidi(cp)
                or ours.combining(cp) != ada.combining(cp) or ours.ccc(cp) != ada.ccc(cp)
                or ours.decomposition(cp) != ada.decomposition(cp)
                or ours.compositions(cp) != ada.compositions(cp)
                or ours.joining(cp) != ada.joining(cp)):
            diff.add(cp)
    return diff, version


def load_json(path):
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def unescape_txt(field):
    r"""A field of IdnaTestV2.txt: \uXXXX and \x{X...} escapes."""
    def one(m):
        return chr(int(m.group(1) or m.group(2), 16))
    return re.sub(r"\\u([0-9A-Fa-f]{4})|\\x\{([0-9A-Fa-f]+)\}", one, field)


def txt_domains(path):
    out = []
    with open(path, encoding="utf-8") as f:
        for line in f:
            line = line.split("#", 1)[0].strip()
            if not line:
                continue
            cols = [c.strip() for c in line.split(";")]
            source = unescape_txt(cols[0])
            to_unicode = source if cols[1] == "" else unescape_txt(cols[1])
            to_ascii_n = to_unicode if cols[3] == "" else unescape_txt(cols[3])
            for value in (source, to_unicode, to_ascii_n):
                out.append("" if value == '""' else value)
    return out


def url_host(text):
    """The host text of a URL input with "//", or None."""
    m = re.match(r"^[^:/?#]*:[/\\]{2}([^/\\?#]*)", text)
    if not m:
        return None
    authority = m.group(1).rsplit("@", 1)[-1]
    if authority.startswith("["):
        return None
    return authority.split(":", 1)[0]


def mutate(rng, pool):
    """One seeded domain: a pool domain (sometimes 2 joined by '.'), then 1 to 4 edits."""
    s = rng.choice(pool)
    if rng.random() < 0.25:
        s = s + "." + rng.choice(pool)
    for _ in range(rng.randint(1, 4)):
        kind = rng.randrange(7)
        pos = rng.randint(0, len(s))
        if kind == 0:  # insert a fragment
            s = s[:pos] + rng.choice(FRAGMENTS) + s[pos:]
        elif kind == 1 and s:  # replace a code point
            i = rng.randrange(len(s))
            s = s[:i] + rng.choice(FRAGMENTS) + s[i + 1:]
        elif kind == 2 and s:  # cut a range
            end = min(len(s), pos + rng.randint(1, 4))
            s = s[:pos] + s[end:]
        elif kind == 3:  # a label of another domain
            labels = rng.choice(pool).split(".")
            s = s[:pos] + "." + rng.choice(labels) + s[pos:]
        elif kind == 4:  # a label to its Punycode form
            labels = s.split(".")
            i = rng.randrange(len(labels))
            try:
                if labels[i] and not labels[i].isascii():
                    labels[i] = "xn--" + labels[i].encode("punycode").decode("ascii")
            except (UnicodeError, ValueError):
                pass
            s = ".".join(labels)
        elif kind == 5:  # upper or lower case a range
            end = min(len(s), pos + rng.randint(1, 8))
            part = s[pos:end]
            s = s[:pos] + (part.upper() if rng.random() < 0.5 else part.lower()) + s[end:]
        elif kind == 6 and len(s) > 1:  # swap 2 code points
            i = rng.randrange(len(s) - 1)
            s = s[:i] + s[i + 1] + s[i] + s[i + 2:]
    return s[:300]


def utf8_lossy(s):
    """The bytes of urldiff's input: a lone surrogate becomes U+FFFD."""
    return s.encode("utf-16-le", "surrogatepass").decode("utf-16-le", "replace").encode("utf-8")


def ace_code_points(text):
    """The code points of the ACE labels ("xn--" + ASCII) of text, decoded. The labels are
    split 2 ways: on the label separators only (a domain), and on the URL delimiters and white
    space too (an href)."""
    seen = set()
    for pattern in (r"[.\u3002\uff0e\uff61]", r"[.\u3002\uff0e\uff61/?#@:\s]"):
        for label in re.split(pattern, text.lower()):
            if label.startswith("xn--") and label.isascii():
                try:
                    seen.update(map(ord, label[4:].encode("ascii").decode("punycode")))
                except (UnicodeError, ValueError, IndexError, OverflowError):
                    pass
    return seen


def code_points_seen(text, answers):
    """Every code point of the input, of its percent-decode and of the 2 answers (each in the
    quoted form of the protocol), and of the ACE labels of each of them, decoded."""
    texts = []
    raw = utf8_lossy(text)
    for b in (raw, urllib.parse.unquote_to_bytes(raw)):
        texts.append(b.decode("utf-8", "replace"))
    for answer in answers:
        if len(answer) >= 2 and answer[0] == answer[-1] == '"':
            answer = answer[1:-1]
        body = re.sub(rb"\\x([0-9A-F]{2})", lambda m: bytes([int(m.group(1), 16)]),
                      answer.encode("ascii", "replace"))
        texts.append(body.decode("utf-8", "replace"))
    seen = set()
    for t in texts:
        seen.update(map(ord, t))
        seen |= ace_code_points(t)
    return seen


def run_mode(args, mode, lines, out_dir):
    """Writes <mode>.jsonl, runs both sides, returns (port lines, ada lines)."""
    jsonl = os.path.join(out_dir, mode + ".jsonl")
    with open(jsonl, "w", encoding="ascii") as f:
        for item in lines:
            f.write(json.dumps(item) + "\n")
    with open(jsonl, "rb") as f:
        port = subprocess.run([args.urldiff, mode], stdin=f, capture_output=True, check=True)
    with open(jsonl, "rb") as f:
        hexed = subprocess.run([args.urldiff, "--hex"], stdin=f, capture_output=True, check=True)
    ada = subprocess.run([args.ada_ref, mode], input=hexed.stdout, capture_output=True,
                         check=True)
    for side, res in (("port", port), ("ada", ada)):
        with open(os.path.join(out_dir, mode + "." + side), "wb") as f:
            f.write(res.stdout)
    port_lines = port.stdout.decode("ascii").split("\n")[:-1]
    ada_lines = ada.stdout.decode("ascii").split("\n")[:-1]
    if len(port_lines) != len(lines) or len(ada_lines) != len(lines):
        sys.exit(f"{mode}: {len(lines)} inputs, {len(port_lines)} port and {len(ada_lines)} "
                 "ada answers")
    return port_lines, ada_lines


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--urldiff", required=True)
    p.add_argument("--ada-ref", required=True)
    p.add_argument("--repo", required=True)
    p.add_argument("--ucd", required=True)
    p.add_argument("--out", required=True)
    p.add_argument("--seeded", type=int, default=1_000_000)
    p.add_argument("--seed", type=lambda s: int(s, 0), default=0x38B0002)
    args = p.parse_args()
    wpt = os.path.join(args.repo, "third_party/ada-url/tests/wpt")
    node_file = os.path.join(args.repo,
                             "third_party/node-test/test/fixtures/wpt/url/resources/IdnaTestV2.json")
    os.makedirs(args.out, exist_ok=True)

    domains = {}  # domain -> its first source

    def add(source, value):
        if isinstance(value, str) and value not in domains:
            domains[value] = source

    sources = []
    if os.path.exists(node_file):
        sources.append(("idna17", node_file, ("input", "output")))
    sources += [
        ("idna18", os.path.join(wpt, "IdnaTestV2.json"), ("input", "output")),
        ("removed", os.path.join(wpt, "IdnaTestV2-removed.json"), ("input",)),
        ("toascii", os.path.join(wpt, "toascii.json"), ("input", "output")),
    ]
    for source, path, keys in sources:
        for case in load_json(path):
            if isinstance(case, dict):
                for key in keys:
                    add(source, case.get(key))
    for value in txt_domains(os.path.join(args.ucd, "IdnaTestV2.txt")):
        add("txt", value)
    url_cases = []
    for name in ("urltestdata.json", "urltestdata-javascript-only.json",
                 "ada_extra_urltestdata.json", "ada_long_urltestdata.json"):
        for case in load_json(os.path.join(wpt, name)):
            if not isinstance(case, dict):
                continue
            add("urlhost", case.get("hostname"))
            add("urlhost", url_host(case["input"]))
            base = case.get("base")
            url_cases.append([case["input"], base] if isinstance(base, str) else case["input"])
    data_count = len(domains)
    pool = list(domains)
    rng = random.Random(args.seed)
    made = 0
    while made < args.seeded:
        d = mutate(rng, pool)
        made += 1
        add("seeded", d)
    keys = list(domains)
    plans = [
        ("to-ascii", keys, [domains[d] for d in keys]),
        ("to-unicode", keys, [domains[d] for d in keys]),
        ("url", ["https://" + d + "/x" for d in keys] + url_cases,
         [domains[d] for d in keys] + ["urltestdata"] * len(url_cases)),
    ]

    differ, version = table_differences(args.repo)
    report = [
        "Differential run (b), IDNA inputs: crates/ep9_url (examples/urldiff.rs) against ada C++ "
        "v4.1.1 (tools/url-ref/ada_ref.c)",
        f"domains: {len(keys)} ({data_count} from the data files, {len(keys) - data_count} new "
        f"of {args.seeded} seeded, seed {args.seed:#x}); urltestdata cases: {len(url_cases)}",
        f"code points whose IDNA data differ between the port's tables (Unicode {version}) "
        f"and ada v4.1.1's: {len(differ)}",
        "",
    ]
    unexplained_total = 0
    details = []
    explaining = set()
    for mode, lines, tags in plans:
        port, ada = run_mode(args, mode, lines, args.out)
        per_source = {}
        for item, tag, a, b in zip(lines, tags, port, ada):
            counts = per_source.setdefault(tag, [0, 0, 0])
            counts[0] += 1
            if a == b:
                continue
            text = item if isinstance(item, str) else item[0]
            cause = sorted(code_points_seen(text, (a, b)) & differ)
            if cause:
                why = "R-UCD: " + " ".join(f"U+{cp:04X}" for cp in cause)
                counts[1] += 1
                explaining.update(cause)
            else:
                why = "unexplained"
                counts[2] += 1
                unexplained_total += 1
            details.append(f"{mode}\t{tag}\t{json.dumps(item)}\tport {a}\tada {b}\t{why}")
        report.append(f"{mode}: {len(lines)} inputs")
        for tag, (n, explained, unexplained) in per_source.items():
            report.append(f"  {tag:<12} {n:>8} inputs, {explained + unexplained} mismatches "
                          f"({explained} explained, {unexplained} unexplained)")
    report.append("")
    report.append(f"code points that explain a mismatch ({len(explaining)}): "
                  + " ".join(f"U+{cp:04X}" for cp in sorted(explaining)))
    report.append(f"unexplained mismatches: {unexplained_total}")
    report.append("")
    report.append("mismatches (mode, source, input, port, ada, why):")
    report.extend(details)
    with open(os.path.join(args.out, "report.txt"), "w", encoding="utf-8") as f:
        f.write("\n".join(report) + "\n")
    print("\n".join(report[: report.index("mismatches (mode, source, input, port, ada, why):")]))
    return 1 if unexplained_total else 0


if __name__ == "__main__":
    sys.exit(main())
