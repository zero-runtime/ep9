#!/usr/bin/env python3
# ep9 code, not ported from ada-url (R38 section 9.4: differential run (b) on IDNA inputs).
"""Differential run (b) of research 38 section 9.4 on the IDNA inputs (the done line of phase
U2): the port (crates/ep9_url, examples/urldiff.rs) against ada C++ v4.1.1 (ada_ref.c), line
for line. Never run in CI (the ada reference build is outside the repo tree; README.md).

    python3 -I tools/url-ref/run-b.py --urldiff <urldiff binary> --ada-ref <ada_ref binary> \\
        --repo <repo root> --ucd <Unicode 17.0.0 dir> --out <dir> [--seeded N] [--seed S]
    python3 -I tools/url-ref/run-b.py --urldiff ... --ada-ref ... --repo ... --out <dir> \\
        --self-test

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

A mismatch is explained (rule R-UCD, R38 section 6.3) only when a replay shows that the table
data cause all of it:
  1. The IDNA input holds a changed code point: one whose IDNA data differ between the port's
     tables (crates/ep9_url/src/idna/tables.rs, Unicode 17.0.0) and ada v4.1.1's (the table
     blob of third_party/ada-url/src/ada_idna.cpp, Unicode 18): the mapping (status and
     string), Bidi_Class, combining mark, CCC, decomposition, composition pairs or
     Joining_Type, read with the readers of crates/ep9_url/data/check-against-ada.py (the U2
     table check). The IDNA input is the domain in the to-ascii and to-unicode modes; in url
     mode it is the host as the URL parser cuts it out of the input, percent-decoded (a
     special scheme and 2 or more slashes; other inputs have no host here). "Holds" counts
     the code points of the input, of its map step (both table sets; not in to-unicode, which
     maps nothing), of its ACE labels (decoded as ada's decoder reads them) and of their
     decompositions. The answers never count, and neither does the rest of a URL.
  2. The replay. Each changed code point of the IDNA input is swapped for a twin: a code
     point whose IDNA data are the same in both table sets and equal to the data that one
     side gives the changed one. A twin has no decomposition and is never the second code
     point of a composition pair; the composition pairs of the changed code point may be
     left out only when none of its partners is in the input, and its Joining_Type only when
     no label holds it with U+200C (ContextJ reads Joining_Type for U+200C only). The port
     runs on the input with ada's twins and must give ada's answer; ada runs on the input
     with the port's twins and must give the port's answer. The swap is made in the text, in
     the percent-escapes of a URL host, and in each ACE label (as the IDNA step reads it:
     after the map step in to-ascii and url mode) by decode, swap and encode (Python's
     punycode codec); a label that was not ASCII gets U+00AD after it (ignored by the map
     step in both table sets), so the input takes the same path. Before the compare, the
     twins are swapped back: in the text, in a swapped label of the input (back to that
     label as the IDNA step read it), in another ACE label by decode, swap and encode (it
     must be in the encoder's own form), and in url mode only in the host of the href, the
     offsets after the host moved by the change in its length. So a port answer that ada
     does not give with the port's data (a broken ACE label, a wrong offset, a change
     outside the host) stays unexplained.
Every other mismatch is unexplained; report.txt gives the reason.

Before the inputs, the classifier runs SELF_TEST through the same code with both tools (and
--self-test runs only that): cases whose port answer is changed on purpose must stay
unexplained (a changed code point only in the path, with an offset off by one; an ACE label
that decodes to a changed code point that is not in the input; a broken ACE label for an input
that holds a changed code point), and true R-UCD cases must be explained.
Writes <out>/<mode>.jsonl, <mode>.port, <mode>.ada, the replay files <mode>-replay-<side>.*,
<out>/self-test/ and <out>/report.txt; prints the summary. Exit 0 when the self-test passes
and no mismatch is unexplained, 1 otherwise, 2 for a usage error.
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

# The full stops that the map step makes "." (to-ascii and URL hosts; to-unicode splits on "."
# only).
DOTS = "[.\u3002\uff0e\uff61]"
SPECIAL = ("ftp", "http", "https", "ws", "wss")
OMITTED = 4294967295  # an omitted offset of ada's url_components
SIMPLE = ("valid", "disallowed")  # the map statuses that keep the code point
IGNORED = "\u00ad"  # a code point the map step drops in both table sets (checked)

# The classifier self-test: (mode, input, the port answer, explained?). The port answer is
# "real" (the port's), "path+1" (the port's, pathname_start + 1) or a literal answer line.
SELF_TEST = [
    # A changed code point only in the path (percent-encoded, then raw) and an offset-only
    # mismatch: IDNA sees only example.com.
    ("url", "https://example.com/%F0%BE%A2%AC", "path+1", False),
    ("url", "https://example.com/\U0003e8ac", "path+1", False),
    # An ACE label that decodes to a changed code point (U+3F02B), not from the input.
    ("to-ascii", "example.com", '"xn--nu4s.com"', False),
    # The input holds a changed code point (U+1B42: NSM in Unicode 17, L in ada's data).
    ("to-ascii", "\u05d0\u1b42", "real", True),
    ("to-ascii", "\u05d0\u1b42", '"xn--4db490j"', False),
    # A changed code point in the host; then a port answer that also changes the path.
    ("url", "https://\U0003e8ac.example/x", "real", True),
    ("url", "https://\U0003e8ac.example/x",
     "ok https://xn--t92s.example/y 6 8 8 24 4294967295 24 4294967295 4294967295 2", False),
    ("to-unicode", "xn--nu4s.example", "real", True),
    ("to-unicode", "xn--nu4s.example", '"xn--nu4s.exampl"', False),
    # The port accepts, ada rejects (U+1B42 after Arabic letters); then an offset off by one.
    ("url", "https://\u0636\u064a4\u0647\u1b42\\.xn--s5a/x", "real", True),
    ("url", "https://\u0636\u064a4\u0647\u1b42\\.xn--s5a/x", "path+1", False),
    # Credentials and a port: the host starts after the '@'; the offsets after it move.
    ("url", "https://user:pw@\u05d0\u1b42.example:8080/p?q#f", "real", True),
]


def data(table, cp):
    """The IDNA data of cp in one table set, in the order of the compare."""
    return (table.mapping(cp), table.bidi(cp), table.combining(cp), table.ccc(cp),
            table.decomposition(cp), tuple(sorted(table.compositions(cp).items())),
            table.joining(cp))


def utf8_len(cp):
    return len(chr(cp).encode("utf-8"))


def puny_decode(body):
    """A Punycode body decoded as ada's decoder reads it (digits in lower case only), or None."""
    if not body.isascii() or not re.fullmatch(r"[a-z0-9]*", body.rpartition("-")[2]):
        return None
    try:
        return body.encode("ascii").decode("punycode")
    except (UnicodeError, ValueError, IndexError, OverflowError):
        return None


def puny_encode(text):
    try:
        return text.encode("punycode").decode("ascii")
    except (UnicodeError, ValueError, OverflowError):
        return None


class TableSets:
    """The port's tables and ada v4.1.1's, with the readers of
    crates/ep9_url/data/check-against-ada.py (loaded from the repo): the changed code points
    and the twins of the replay."""

    def __init__(self, repo):
        path = os.path.join(repo, "crates/ep9_url/data/check-against-ada.py")
        sys.dont_write_bytecode = True  # no __pycache__ in the tree
        spec = importlib.util.spec_from_file_location("check_against_ada", path)
        check = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(check)
        ada, _ = check.ada_tables(pathlib.Path(repo, "third_party/ada-url/src/ada_idna.cpp"))
        ours, self.version, _ = check.rust_tables(
            pathlib.Path(repo, "crates/ep9_url/src/idna/tables.rs"))
        self.sides = {"port": ours, "ada": ada}
        self.differ = set()
        self.firsts = {}  # second code point of a composition pair -> its starters
        found = {}  # (data, UTF-8 length) -> code points with these data in both sets
        loose = {}  # the same without Joining_Type
        for cp in range(0x110000):
            if 0xD800 <= cp <= 0xDFFF:
                continue
            mine, theirs = data(ours, cp), data(ada, cp)
            if mine != theirs:
                self.differ.add(cp)
            for d in (mine, theirs):
                for second, _ in d[5]:
                    self.firsts.setdefault(second, set()).add(cp)
            if mine == theirs and mine[0] in SIMPLE and mine[4] == (0, ()) and not mine[5]:
                for table, key in ((found, mine), (loose, mine[:6])):
                    some = table.setdefault((key, utf8_len(cp)), [])
                    if len(some) < 256:
                        some.append(cp)
        # A twin is never the second code point of a composition pair (it would compose).
        self.twins = {k: [cp for cp in v if cp not in self.firsts] for k, v in found.items()}
        self.loose = {k: [cp for cp in v if cp not in self.firsts] for k, v in loose.items()}
        if data(ours, ord(IGNORED))[0] != "ignored" or ord(IGNORED) in self.differ:
            sys.exit("run-b: IGNORED is not ignored in both table sets")

    def mapped(self, side, text):
        """text after the map step of one table set."""
        table = self.sides[side]
        out = []
        for ch in text:
            m = table.mapping(ord(ch))
            out.append(ch if m in SIMPLE else "" if m == "ignored" else m)
        return "".join(out)

    def labels(self, text, unicode_mode=False):
        """Per label of text (split on the full stops; to-ascii form: after the map step of
        each table set), the code points the IDNA step may look up for it: the label's own,
        those of its ACE form decoded and of their map step, and the decompositions of all
        of these."""
        out = []
        views = [text] if unicode_mode else [self.mapped(side, text) for side in self.sides]
        for view in views:
            for label in re.split(r"\." if unicode_mode else DOTS, view):
                cps = set(map(ord, label))
                decoded = puny_decode(label[4:]) if label.startswith("xn--") else None
                if decoded:
                    cps.update(map(ord, decoded))
                    for side in self.sides:
                        cps.update(map(ord, self.mapped(side, decoded)))
                for cp in list(cps):
                    for table in self.sides.values():
                        cps.update(table.decomposition(cp)[1])
                out.append(cps)
        return out

    def involved(self, text, unicode_mode=False):
        """Every code point the IDNA step may look up for text: those of each label (labels)
        and the input's own."""
        return set(map(ord, text)).union(*self.labels(text, unicode_mode))

    def twin(self, side, cp, seen, avoid, zwnj):
        """A code point outside avoid whose data are the same in both table sets and equal to
        the data side gives cp (the same UTF-8 length first), or None. Composition pairs of cp
        are dropped only when no partner of cp is in seen; Joining_Type may differ only when
        no label holds both cp and U+200C (zwnj false: ContextJ reads it for U+200C only)."""
        want = list(data(self.sides[side], cp))
        if want[0] not in SIMPLE or want[4] != (0, ()) or self.firsts.get(cp, set()) & seen:
            return None
        if want[5]:
            if {second for second, _ in want[5]} & seen:
                return None
            want[5] = ()
        size = utf8_len(cp)
        tries = [(self.twins, tuple(want))] + ([] if zwnj else [(self.loose, tuple(want[:6]))])
        for table, key in tries:
            for n in [size] + [n for n in (1, 2, 3, 4) if n != size]:
                for t in table.get((key, n), ()):
                    if t not in avoid:
                        return t
        return None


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


def host_span(text):
    """The host of a URL input as the URL parser cuts it out: (the input with C0 controls and
    spaces trimmed and tabs and newlines removed, the start and end of the host in it, the
    index in text of each of its characters), or None when the scheme is not special or fewer
    than 2 slashes follow it (then the host may come from a base)."""
    lo, hi = 0, len(text)
    while lo < hi and text[lo] <= " ":
        lo += 1
    while hi > lo and text[hi - 1] <= " ":
        hi -= 1
    where = [i for i in range(lo, hi) if text[i] not in "\t\n\r"]
    clean = "".join(text[i] for i in where)
    m = re.match(r"([A-Za-z][A-Za-z0-9+.\-]*):[/\\]{2,}", clean)
    if not m or m.group(1).lower() not in SPECIAL:
        return None
    end = m.end()
    while end < len(clean) and clean[end] not in "/\\?#":
        end += 1
    start = clean.rfind("@", m.end(), end) + 1 or m.end()  # after the last '@'
    stop, inside = start, False
    while stop < end:
        ch = clean[stop]
        if ch == "[":
            inside = True
        elif ch == "]":
            inside = False
        elif ch == ":" and not inside:
            break
        stop += 1
    if stop == start:
        return None
    return clean, start, stop, where


def idna_host(host):
    """The IDNA input of a URL host: its percent-decode, as UTF-8 (U+FFFD for a bad byte)."""
    return urllib.parse.unquote_to_bytes(host).decode("utf-8", "replace")


def swap_labels(sets, text, swap, mode, back):
    """text with each ACE label whose decode holds a key of swap encoded again with the swap.
    In to-ascii and url mode a label is read after the map step (both table sets agree on
    it); one that was not ASCII gets IGNORED after it, so the input stays non-ASCII and takes
    the same path (the map step drops IGNORED). In url mode a label with '%' (the host is
    percent-decoded first) or with a character outside [a-z0-9-] stays. back gets the new
    label -> the label as the IDNA step reads it."""
    unicode_mode = mode == "to-unicode"
    parts = re.split(r"(\.)" if unicode_mode else "(" + DOTS + ")", text)
    for i in range(0, len(parts), 2):
        piece = parts[i]
        view = piece if unicode_mode else sets.mapped("port", piece)
        if not view.startswith("xn--") or not (unicode_mode or view == sets.mapped("ada", piece)):
            continue
        decoded = puny_decode(view[4:])
        if decoded is None or not any(ch in swap for ch in decoded):
            continue
        new = puny_encode("".join(swap.get(ch, ch) for ch in decoded))
        if new is None:
            return None
        label = "xn--" + new
        if mode == "url" and ("%" in piece or not re.fullmatch(r"[a-z0-9-]+", label + view)):
            continue
        back[label] = view
        parts[i] = label if piece.isascii() else label + IGNORED
    return "".join(parts)


def swap_domain(sets, text, swap, mode, back):
    """A domain with the swap in its text and in its ACE labels."""
    return swap_labels(sets, "".join(swap.get(ch, ch) for ch in text), swap, mode, back)


def swap_host(sets, host, swap, back):
    """A URL host with the swap in its text, in its percent-escapes (UTF-8 bytes) and in its
    ACE labels."""
    raw = "".join(swap.get(ch, ch) for ch in host)

    def escapes(m):
        old = bytes.fromhex(m.group(0).replace("%", ""))
        new = old
        for a, b in swap.items():
            new = new.replace(a.encode("utf-8"), b.encode("utf-8"))
        return m.group(0) if new == old else "".join(f"%{x:02X}" for x in new)

    raw = re.sub(r"(?:%[0-9A-Fa-f]{2})+", escapes, raw)
    return swap_labels(sets, raw, swap, "url", back)


def unswap_domain(text, back_cp, back_label):
    """A domain answer with the twins swapped back (module docs)."""
    labels = "".join(back_cp.get(ch, ch) for ch in text).split(".")
    for i, label in enumerate(labels):
        if label in back_label:
            labels[i] = back_label[label]
        elif label.startswith("xn--"):
            decoded = puny_decode(label[4:])
            if decoded and any(ch in back_cp for ch in decoded) and \
                    puny_encode(decoded) == label[4:]:
                labels[i] = "xn--" + puny_encode("".join(back_cp.get(ch, ch) for ch in decoded))
    return ".".join(labels)


def unquote_answer(answer):
    body = answer[1:-1].encode("ascii", "replace")
    body = re.sub(rb"\\x([0-9A-F]{2})", lambda m: bytes([int(m.group(1), 16)]), body)
    return body.decode("utf-8", "surrogateescape")


def quote_answer(text):
    """The quoted form of urldiff and ada_ref."""
    out = ['"']
    for b in text.encode("utf-8", "surrogateescape"):
        out.append(chr(b) if 0x21 <= b <= 0x7E and b not in b'"\\' else f"\\x{b:02X}")
    out.append('"')
    return "".join(out)


def unswap_answer(mode, answer, back_cp, back_label):
    """An answer line of the replay with the twins swapped back; in url mode only the host of
    the href changes, and the offsets after it move by the change in its length."""
    if mode == "url":
        if not answer.startswith("ok "):
            return answer
        fields = answer[3:].rsplit(" ", 9)
        href, nums = fields[0], [int(x) for x in fields[1:]]
        start, end = nums[2], nums[3]
        if href[start:start + 1] == "@":
            start += 1
        host = unswap_domain(href[start:end], back_cp, back_label)
        moved = len(host) - (end - start)
        href = href[:start] + host + href[end:]
        for k in (3, 5, 6, 7):  # host_end, pathname_start, search_start, hash_start
            if nums[k] != OMITTED:
                nums[k] += moved
        return "ok " + " ".join([href] + [str(n) for n in nums])
    if len(answer) < 2 or answer[0] != '"' or answer[-1] != '"':
        return answer
    return quote_answer(unswap_domain(unquote_answer(answer), back_cp, back_label))


def plan_replay(sets, mode, item):
    """The 2 replay inputs of one mismatch (rule 2 of the module docs) with their swap-back
    maps, or the reason it cannot be explained."""
    text, base = (item[0], item[1]) if isinstance(item, list) else (item, None)
    text = utf8_lossy(text).decode("utf-8")
    unicode_mode = mode == "to-unicode"
    if mode == "url":
        span = host_span(text)
        if span is None:
            return "no host that the replay reads (a special scheme and 2 slashes)"
        clean, start, stop, where = span
        host = clean[start:stop]
        idna_input = idna_host(host)
    else:
        idna_input = text
    labels = sets.labels(idna_input, unicode_mode)
    seen = set(map(ord, idna_input)).union(*labels)
    cause = seen & sets.differ
    if not cause:
        return "no changed code point in the IDNA input" + (" (the host)" if mode == "url" else "")
    avoid = seen | sets.involved(text) | sets.involved(text, True) | set(map(ord, idna_host(text)))
    plan = {"cause": cause}
    # The port runs with ada's twins; ada runs with the port's twins.
    for runner, side in (("port", "ada"), ("ada", "port")):
        swap = {}
        for cp in sorted(cause):
            zwnj = any(cp in label and 0x200C in label for label in labels)
            t = sets.twin(side, cp, seen, avoid | set(map(ord, swap.values())), zwnj)
            if t is None:
                return f"no twin with the {side} data of U+{cp:04X}"
            swap[chr(cp)] = chr(t)
        back_label = {}
        if mode == "url":
            new_host = swap_host(sets, host, swap, back_label)
            new = None if new_host is None else \
                text[:where[start]] + new_host + text[where[stop - 1] + 1:]
            left = None if new_host is None else sets.involved(idna_host(new_host)) & sets.differ
        else:
            new = swap_domain(sets, text, swap, mode, back_label)
            left = None if new is None else sets.involved(new, unicode_mode) & sets.differ
        if new is None or left:
            return "a changed code point in a form the replay cannot swap"
        plan[runner] = ([new, base] if base is not None else new,
                        {b: a for a, b in swap.items()}, back_label)
    return plan


def classify(sets, run, mode, rows):
    """The verdict of each mismatch (item, port answer, ada answer) of mode: (the changed code
    points, why) for an explained one, (None, why) for an unexplained one. run(side, mode,
    items) gives one tool's answers."""
    plans = [plan_replay(sets, mode, item) for item, _, _ in rows]
    answers = {}
    for side in ("port", "ada"):
        items = [p[side][0] for p in plans if isinstance(p, dict)]
        answers[side] = iter(run(side, mode, items) if items else [])
    out = []
    for (_, port, ada), plan in zip(rows, plans):
        if not isinstance(plan, dict):
            out.append((None, "unexplained: " + plan))
            continue
        port_with_ada_data = unswap_answer(mode, next(answers["port"]), *plan["port"][1:])
        ada_with_port_data = unswap_answer(mode, next(answers["ada"]), *plan["ada"][1:])
        cps = " ".join(f"U+{cp:04X}" for cp in sorted(plan["cause"]))
        if port_with_ada_data != ada:
            out.append((None, f"unexplained: {cps}: with ada's twins the port gives "
                              f"{port_with_ada_data}"))
        elif ada_with_port_data != port:
            out.append((None, f"unexplained: {cps}: with the port's twins ada gives "
                              f"{ada_with_port_data}"))
        else:
            out.append((plan["cause"], "R-UCD: " + cps))
    return out


def tools(args, out_dir):
    """run(side, mode, items, stem): one tool on JSON lines; writes <stem>.jsonl and
    <stem>.<side> in out_dir."""
    os.makedirs(out_dir, exist_ok=True)

    def run(side, mode, items, stem):
        jsonl = os.path.join(out_dir, stem + ".jsonl")
        with open(jsonl, "w", encoding="ascii") as f:
            for item in items:
                f.write(json.dumps(item) + "\n")
        with open(jsonl, "rb") as f:
            if side == "port":
                res = subprocess.run([args.urldiff, mode], stdin=f, capture_output=True,
                                     check=True)
            else:
                hexed = subprocess.run([args.urldiff, "--hex"], stdin=f, capture_output=True,
                                       check=True)
                res = subprocess.run([args.ada_ref, mode], input=hexed.stdout,
                                     capture_output=True, check=True)
        with open(os.path.join(out_dir, stem + "." + side), "wb") as f:
            f.write(res.stdout)
        lines = res.stdout.decode("ascii").split("\n")[:-1]
        if len(lines) != len(items):
            sys.exit(f"{stem}: {len(items)} inputs, {len(lines)} {side} answers")
        return lines

    return run


def replays(run):
    """The run function of classify: the replay files of each mode and side."""
    return lambda side, mode, items: run(side, mode, items, f"{mode}-replay-{side}")


def self_test(args, sets):
    """Runs SELF_TEST; returns the report lines and the count of cases that failed."""
    run = tools(args, os.path.join(args.out, "self-test"))
    lines, failed = [], 0
    for mode in ("to-ascii", "to-unicode", "url"):
        cases = [c for c in SELF_TEST if c[0] == mode]
        items = [c[1] for c in cases]
        real_port = run("port", mode, items, mode)
        real_ada = run("ada", mode, items, mode)
        rows = []
        for (_, item, how, _), port, ada in zip(cases, real_port, real_ada):
            if how == "path+1" and port.startswith("ok "):
                fields = port[3:].rsplit(" ", 9)
                fields[6] = str(int(fields[6]) + 1)
                port = "ok " + " ".join(fields)
            elif how not in ("real", "path+1"):
                port = how
            rows.append((item, port, ada))
        for case, row, (cause, why) in zip(cases, rows, classify(sets, replays(run), mode, rows)):
            ok = row[1] != row[2] and (cause is not None) == case[3]
            failed += not ok
            lines.append(f"  {'ok  ' if ok else 'FAIL'} {mode:<10} {json.dumps(case[1])} "
                         f"port {row[1]} ada {row[2]}: {why}")
    lines.insert(0, f"classifier self-test: {len(SELF_TEST) - failed} of {len(SELF_TEST)} "
                    "cases as expected")
    return lines, failed


def corpus(args):
    """The inputs of the module docs: (domains, a dict of each domain to its first source, in
    order; the urltestdata cases, each an input or [input, base]; the count of domains from
    the data files)."""
    wpt = os.path.join(args.repo, "third_party/ada-url/tests/wpt")
    node_file = os.path.join(args.repo,
                             "third_party/node-test/test/fixtures/wpt/url/resources/IdnaTestV2.json")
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
    return domains, url_cases, data_count


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--urldiff", required=True)
    p.add_argument("--ada-ref", required=True)
    p.add_argument("--repo", required=True)
    p.add_argument("--ucd")
    p.add_argument("--out", required=True)
    p.add_argument("--seeded", type=int, default=1_000_000)
    p.add_argument("--seed", type=lambda s: int(s, 0), default=0x38B0002)
    p.add_argument("--self-test", action="store_true", help="run only the classifier self-test")
    args = p.parse_args()
    if not args.self_test and not args.ucd:
        p.error("--ucd is needed for the run")
    os.makedirs(args.out, exist_ok=True)

    sets = TableSets(args.repo)
    tested, failed = self_test(args, sets)
    print("\n".join(tested))
    if args.self_test or failed:
        return 1 if failed else 0

    domains, url_cases, data_count = corpus(args)
    keys = list(domains)
    plans = [
        ("to-ascii", keys, [domains[d] for d in keys]),
        ("to-unicode", keys, [domains[d] for d in keys]),
        ("url", ["https://" + d + "/x" for d in keys] + url_cases,
         [domains[d] for d in keys] + ["urltestdata"] * len(url_cases)),
    ]

    report = [
        "Differential run (b), IDNA inputs: crates/ep9_url (examples/urldiff.rs) against ada C++ "
        "v4.1.1 (tools/url-ref/ada_ref.c)",
        f"domains: {len(keys)} ({data_count} from the data files, {len(keys) - data_count} new "
        f"of {args.seeded} seeded, seed {args.seed:#x}); urltestdata cases: {len(url_cases)}",
        f"code points whose IDNA data differ between the port's tables (Unicode {sets.version}) "
        f"and ada v4.1.1's: {len(sets.differ)}",
    ] + tested + [""]
    run = tools(args, args.out)
    unexplained_total = 0
    details = []
    explaining = set()
    port_kept = set()  # changed code points that explain a row alone the port does not disallow
    reasons = {}
    for mode, lines, tags in plans:
        port = run("port", mode, lines, mode)
        ada = run("ada", mode, lines, mode)
        rows = [(item, tag, a, b) for item, tag, a, b in zip(lines, tags, port, ada) if a != b]
        verdicts = classify(sets, replays(run), mode, [(r[0], r[2], r[3]) for r in rows])
        per_source = {}
        for tag in tags:
            per_source.setdefault(tag, [0, 0, 0])[0] += 1
        for (item, tag, a, b), (cause, why) in zip(rows, verdicts):
            if cause:
                per_source[tag][1] += 1
                explaining |= cause
                if all(sets.sides["port"].mapping(cp) != "disallowed" for cp in cause):
                    port_kept.add(len(details))
            else:
                per_source[tag][2] += 1
                unexplained_total += 1
                reason = re.sub(r"U\+[0-9A-F]+(?: U\+[0-9A-F]+)*: ", "", why.split(" gives ")[0])
                reasons[(mode, reason)] = reasons.get((mode, reason), 0) + 1
            details.append(f"{mode}\t{tag}\t{json.dumps(item)}\tport {a}\tada {b}\t{why}")
        report.append(f"{mode}: {len(lines)} inputs")
        for tag, (n, explained, unexplained) in per_source.items():
            report.append(f"  {tag:<12} {n:>8} inputs, {explained + unexplained} mismatches "
                          f"({explained} explained, {unexplained} unexplained)")
    report.append("")
    report.append(f"code points that explain a mismatch ({len(explaining)}): "
                  + " ".join(f"U+{cp:04X}" for cp in sorted(explaining)))
    report.append("explained mismatches whose changed code points the port's tables all accept "
                  f"(assigned in UCD 17): {len(port_kept)}")
    report.append(f"unexplained mismatches: {unexplained_total}")
    for (mode, reason), n in sorted(reasons.items()):
        report.append(f"  {mode:<10} {n:>6}  {reason}")
    report.append("")
    report.append("mismatches (mode, source, input, port, ada, why):")
    report.extend(details)
    with open(os.path.join(args.out, "report.txt"), "w", encoding="utf-8") as f:
        f.write("\n".join(report) + "\n")
    summary = report[:3] + report[3 + len(tested):]
    print("\n".join(summary[:summary.index("mismatches (mode, source, input, port, ada, why):")]))
    return 1 if unexplained_total else 0


if __name__ == "__main__":
    sys.exit(main())
