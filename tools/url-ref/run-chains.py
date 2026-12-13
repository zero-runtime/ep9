#!/usr/bin/env python3
# ep9 code, not ported from ada-url (R38 section 9.4: differential run (b) on setter chains and
# run (a) level 1).
"""Differential run (b) of research 38 section 9.4 on setter chains (the done line of phase U3):
the port (crates/ep9_url, examples/urldiff.rs, setters mode) against ada C++ v4.1.1 (ada_ref.c,
setters mode), line for line; with --node also run (a) level 1: the port against node's
`new URL` (node_ref.mjs) on the URL corpus of run-b.py and on these chains, classified by
compare.mjs. Never run in CI (the ada reference build is outside the repo tree; README.md).

    python3 -I tools/url-ref/run-chains.py --urldiff <urldiff binary> --ada-ref <ada_ref binary> \\
        --repo <repo root> --ucd <Unicode 17.0.0 dir> --out <dir> [--chains N] \\
        [--chain-seed S] [--seeded M] [--seed S2] [--node <node binary>]
    python3 -I tools/url-ref/run-chains.py ... --self-test

The chains (each a line of urldiff's setters mode: {"input", "base", "limit", "setters"}):
  wpt      every case of setters_tests.json and ada_extra_setters_tests.json of the ada
           checkout: its href, then its one setter with its new_value
  seeded   N chains (default 200,000) from random.Random(S) (S default 0x38B0003): a start
           (a WPT setter href, a urltestdata case with its base, or "https://" + a domain of
           run-b.py's corpus + "/x"), then 1 to 6 setters (host, hostname and href weighted
           up), each value from the WPT values of that setter, the domains (host, hostname,
           with a port at times), the URL inputs (href) and the schemes (protocol), 1 in 4
           with 1 or 2 of run-b.py's FRAGMENTS put in; 1 in 10 chains has a length limit
           (16 to 512)
Run (b): one urldiff and one ada_ref process (the same bytes on both sides, through urldiff
setters --hex); a line that differs is a mismatch. It is explained (rule R-UCD, R38 section
6.3) only by the replay of run-b.py, both directions, over every IDNA input of the chain:
  the host of the input and of the base (url_host_span: a special scheme with no base or
  another base scheme takes any number of slashes; file: 2 slashes, and '@' and ':' are host
  code points), the host of each href value, and the host part of each host and hostname value
  while the URL is special (the scheme of the start, then of each href or protocol value that
  the side took): cut at '#', then at '/', '?', '\\' or (not for file) a ':' outside brackets,
  tabs and newlines out, percent-decoded.
  Each changed code point of these is swapped for its twin in all of them (the same twin
  everywhere; run-b.py's twin rule, its text, escape and ACE label swap); the port runs with
  ada's twins, ada with the port's twins; the answer gets the twins back in the host of the
  final href only (the offsets after it move; the setter results stay as they are) and must
  equal the other side's answer. Every other mismatch is unexplained.
  A step drop: a changed code point with no twin (a code point that the other table set maps
  to a letter, such as U+058B) that only setter values hold. Both sides run the chain again
  without those setters; when each side gives its answer without the results of those setters
  (so on both sides they left the URL as it was), the replay runs on that shorter chain.
Run (a) level 1 (--node): the cases are run-b.py's url corpus (its domains as "https://" + d +
"/x", then the urltestdata cases; --seeded and --seed as there) and the chains that have no
limit (node has none). Each goes through urldiff, ada_ref and node_ref.mjs; the port/ada
mismatches get run-b.py's replay (url mode) or the chain replay above, and the ones it explains
are the --rucd lines of compare.mjs (rule 1). The chains also go through urldiff and ada_ref
in node's form (setters --reparse: compare.mjs --port-node-form, --ada-node-form). compare.mjs
then classifies each case (R-UCD, node form, K rows, "unexplained"); its output goes into
report.txt.

Before the inputs, CHAIN_SELF_TEST runs through the same code with both tools (--self-test runs
only that): port answers changed on purpose (a setter result, an offset after the host, a
changed code point only in a path or in an opaque host, a step drop that changes an answer)
must stay unexplained, true R-UCD chains (one with a step drop) must be explained.
Writes <out>/chains.jsonl, chains.port, chains.ada, the drop and replay files, <out>/a-*.{jsonl,
port,ada,node,rucd} and a-chains.{port,ada}-node-form (with --node), <out>/self-test/ and
<out>/report.txt; prints the summary. Exit 0
when the self-test passes, no mismatch of (b) is unexplained and (with --node) compare.mjs finds
no unexplained case; 1 otherwise; 2 for a usage error.
"""

import argparse
import importlib.util
import json
import os
import random
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.dont_write_bytecode = True  # no __pycache__ in the tree
_spec = importlib.util.spec_from_file_location("run_b", os.path.join(HERE, "run-b.py"))
rb = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(rb)

SETTERS = ("href", "protocol", "username", "password", "host", "hostname", "port", "pathname",
           "search", "hash")
WEIGHTS = (2, 1, 1, 1, 3, 3, 1, 1, 1, 1)  # host, hostname and href weighted up
SCHEMES = ("http", "https:", "ws", "wss", "ftp", "file", "foo", "data", "javascript", "blob",
           "HTTP", "sc", "hé", "")
LIMITS = (16, 24, 32, 48, 64, 96, 128, 192, 256, 512)
HOST_SPECIAL = ("ftp", "http", "https", "ws", "wss", "file")  # a host setter value goes to IDNA

# The chain classifier self-test: (chain, the port answer, explained?). The port answer is
# "real" (the port's), "path+1" (the port's, pathname_start + 1), "flip" (the port's, its first
# setter result t <-> f) or a literal answer line.
CHAIN_SELF_TEST = [
    # A host setter value with a code point of Unicode 18 (U+3E8AC): the port refuses it.
    ({"input": "https://a.example/x", "setters": [["hostname", "\U0003e8ac.example"]]},
     "real", True),
    ({"input": "https://a.example/x", "setters": [["hostname", "\U0003e8ac.example"]]},
     "flip", False),
    # The same code point in the start's host; a host setter after it.
    ({"input": "https://\U0003e8ac.example/", "setters": [["host", "b.example"]]}, "real", True),
    # In an href value, and in a host value with a port after it.
    ({"input": "https://a/", "setters": [["href", "https://\U0003e8ac.example/p"]]},
     "real", True),
    ({"input": "https://a/", "setters": [["host", "אᭂ.example:8080"]]}, "real", True),
    # U+1B42 (NSM in Unicode 17, L in ada's data) after a Hebrew letter: ada refuses it. Then an
    # offset after the host off by one.
    ({"input": "https://a/", "setters": [["host", "אᭂ"]]}, "real", True),
    ({"input": "https://a/", "setters": [["host", "אᭂ"]]}, "path+1", False),
    # A changed code point only in a path, and only in an opaque host: no IDNA input holds it.
    ({"input": "https://a.example/x", "setters": [["pathname", "\U0003e8ac"]]}, "path+1", False),
    ({"input": "foo://a/", "setters": [["host", "\U0003e8ac"]]}, "path+1", False),
    # A port answer that changes the path too, with a real R-UCD cause.
    ({"input": "https://a.example/x", "setters": [["hostname", "\U0003e8ac.example"]]},
     "ok https://xn--t92s.example/y 6 8 8 24 4294967295 24 4294967295 4294967295 2 [t]", False),
    # A step drop: U+058B (in ada's data a letter mapped to U+056B, with no twin) is only in an
    # ACE label of a host that both sides refuse ('@'); without that step the replay explains
    # U+3E8AC. Then U+058B in a host that ada takes and the port refuses: no drop.
    ({"input": "https://a/", "setters": [["hostname", "xn--s@s--qjf"], ["host", "\U0003e8ac"]]},
     "real", True),
    ({"input": "https://a/", "setters": [["host", "\u058b"], ["search", "q"]]}, "real", False),
]


def scheme_of(text):
    """The scheme of a URL text (lower case), or None."""
    m = re.match(r"[\x00- ]*([A-Za-z][A-Za-z0-9+.\-]*):", text.replace("\t", "").replace("\n", "")
                 .replace("\r", ""))
    return m.group(1).lower() if m else None


def url_host_span(text, base):
    """The host of a URL text (an input, a base or an href value) as the URL parser cuts it
    out, in the form of run-b.py's host_span, or None. With no base, or a base of another
    scheme, a special scheme is followed by its host after any number of slashes (the special
    authority ignore slashes state: "https:/h", "wss:h"); against a base of the same scheme a
    host needs 2 slashes (run-b.py's host_span); with no scheme, 2 slashes against a special
    base start a host ("//h/p")."""
    lo, hi = 0, len(text)
    while lo < hi and text[lo] <= " ":
        lo += 1
    while hi > lo and text[hi - 1] <= " ":
        hi -= 1
    where = [i for i in range(lo, hi) if text[i] not in "\t\n\r"]
    clean = "".join(text[i] for i in where)
    m = re.match(r"([A-Za-z][A-Za-z0-9+.\-]*):", clean)
    base_scheme = scheme_of(base) if base is not None else None
    if m and m.group(1).lower() == "file":
        # file state, file slash state, file host state: 2 slashes, then the host up to / \ ? #
        # (no credentials, no port: '@' and ':' are host code points there).
        at = m.end() + 2
        if len(clean) < at or any(ch not in "/\\" for ch in clean[m.end():at]):
            return None
        end = at
        while end < len(clean) and clean[end] not in "/\\?#":
            end += 1
        return None if end == at else (clean, at, end, where)
    if m:
        scheme = m.group(1).lower()
        if scheme not in rb.SPECIAL:
            return None
        if scheme == base_scheme:
            return rb.host_span(text)
        at = m.end()
        while at < len(clean) and clean[at] in "/\\":
            at += 1
    elif base_scheme in rb.SPECIAL and re.match(r"[/\\]{2}", clean):
        at = 2
    else:
        return None
    end = at
    while end < len(clean) and clean[end] not in "/\\?#":
        end += 1
    start = clean.rfind("@", at, end) + 1 or at  # after the last '@'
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
    return None if stop == start else (clean, start, stop, where)


def value_host_span(text, file):
    """The host part of a host or hostname setter value (module docs) in the form of
    run-b.py's host_span: (clean text, start, stop, the index in text of each character of
    clean), or None when it is empty. On a file URL (file host state) ':' and brackets are host
    code points."""
    where = [i for i, ch in enumerate(text) if ch not in "\t\n\r"]
    clean = "".join(text[i] for i in where)
    end = clean.find("#")
    end = len(clean) if end < 0 else end
    stop, inside = 0, False
    while stop < end:
        ch = clean[stop]
        if ch in "/?\\":
            break
        if file:
            pass
        elif ch == "[":
            inside = True
        elif ch == "]":
            inside = False
        elif ch == ":" and not inside:
            break
        stop += 1
    return None if stop == 0 else (clean, 0, stop, where)


def results_of(answer):
    """The setter results word of an answer ("tf-"), or None for "fail"."""
    if not answer.startswith("ok "):
        return None
    return answer.rsplit(" ", 1)[1][1:-1]


def pieces(item, port, ada):
    """The IDNA inputs of a chain: [(key, span)], key = "input", "base" or the step index; span
    in the form of run-b.py's host_span. port and ada are the 2 answers (for the results of the
    href steps)."""
    out = []
    text = rb.utf8_lossy(item["input"]).decode("utf-8")
    base = None if item.get("base") is None else rb.utf8_lossy(item["base"]).decode("utf-8")
    span = url_host_span(text, base)
    start_scheme = scheme_of(text)
    if span is not None:
        out.append(("input", text, span))
    bspan = None if base is None else url_host_span(base, None)
    if bspan is not None:
        out.append(("base", base, bspan))
    if start_scheme is None and base is not None:
        start_scheme = scheme_of(base)
    scheme = start_scheme
    took = results_of(port) or results_of(ada) or ""
    for i, (name, value) in enumerate(item["setters"]):
        value = rb.utf8_lossy(value).decode("utf-8")
        if name == "href":
            vspan = url_host_span(value, None)
            if vspan is not None:
                out.append((i, value, vspan))
            if took[i:i + 1] == "t":
                scheme = scheme_of(value)
        elif name == "protocol" and took[i:i + 1] == "t" and scheme in HOST_SPECIAL:
            new_scheme = scheme_of(value + ":")
            if new_scheme in HOST_SPECIAL:
                scheme = new_scheme  # a special scheme changes only to another special one
        elif name in ("host", "hostname") and scheme in HOST_SPECIAL:
            vspan = value_host_span(value, scheme == "file")
            if vspan is not None:
                out.append((i, value, vspan))
    return out


def all_texts(item):
    texts = [item["input"]] + ([item["base"]] if item.get("base") is not None else [])
    return [rb.utf8_lossy(t).decode("utf-8") for t in texts + [v for _, v in item["setters"]]]


def plan_chain(sets, item, port, ada, allow_drop=True):
    """The 2 replay chains of one mismatch with their swap-back maps, or the reason it cannot
    be explained (module docs), or ("drop", the setter steps, the reason) when a changed code
    point has no twin and only setter values hold it (classify_chains tries the chain without
    those steps)."""
    found = pieces(item, port, ada)
    seen, labels, holds = set(), [], []
    for _, _, (clean, start, stop, _) in found:
        idna_input = rb.idna_host(clean[start:stop])
        part = sets.labels(idna_input)
        labels += part
        holds.append(set(map(ord, idna_input)).union(*part))
        seen |= holds[-1]
    cause = seen & sets.differ
    if not cause:
        return "no changed code point in an IDNA input of the chain"
    avoid = set(seen)
    for t in all_texts(item):
        avoid |= sets.involved(t) | sets.involved(t, True) | set(map(ord, rb.idna_host(t)))
    plan = {"cause": cause}
    for runner, side in (("port", "ada"), ("ada", "port")):
        swap = {}
        for cp in sorted(cause):
            zwnj = any(cp in label and 0x200C in label for label in labels)
            t = sets.twin(side, cp, seen, avoid | set(map(ord, swap.values())), zwnj)
            if t is None:
                why = f"no twin with the {side} data of U+{cp:04X}"
                steps = {key for (key, _, _), h in zip(found, holds) if cp in h}
                if allow_drop and all(isinstance(k, int) for k in steps):
                    return ("drop", sorted(steps), why)
                return why
            swap[chr(cp)] = chr(t)
        back_label = {}
        new = dict(item)
        new["input"] = rb.utf8_lossy(item["input"]).decode("utf-8")
        if item.get("base") is not None:
            new["base"] = rb.utf8_lossy(item["base"]).decode("utf-8")
        steps = [[n, rb.utf8_lossy(v).decode("utf-8")] for n, v in item["setters"]]
        for key, text, (clean, start, stop, where) in found:
            new_host = rb.swap_host(sets, clean[start:stop], swap, back_label)
            if new_host is None or sets.involved(rb.idna_host(new_host)) & sets.differ:
                return "a changed code point in a form the replay cannot swap"
            spliced = text[:where[start]] + new_host + text[where[stop - 1] + 1:]
            if key in ("input", "base"):
                new[key] = spliced
            else:
                steps[key][1] = spliced
        new["setters"] = steps
        plan[runner] = (new, {b: a for a, b in swap.items()}, back_label)
    return plan


def unswap_chain(answer, back_cp, back_label):
    """A setters-mode answer with the twins swapped back in the host of its href (run-b.py's
    url mode); the results word stays."""
    if not answer.startswith("ok "):
        return answer
    head, word = answer.rsplit(" ", 1)
    return rb.unswap_answer("url", head, back_cp, back_label) + " " + word


def drop_steps(item, steps):
    """The chain without the setter steps of the list."""
    new = dict(item)
    new["setters"] = [step for i, step in enumerate(item["setters"]) if i not in steps]
    return new


def drop_results(answer, steps):
    """An answer without the results of the setter steps of the list ("fail" stays)."""
    if not answer.startswith("ok "):
        return answer
    head, word = answer.rsplit(" ", 1)
    return head + " [" + "".join(ch for i, ch in enumerate(word[1:-1]) if i not in steps) + "]"


def classify_chains(sets, run, rows, stem):
    """The verdict of each mismatch (chain, port answer, ada answer): (the changed code points,
    why) for an explained one, (None, why) for an unexplained one. run is the run function of
    tools (setters mode; the files are <stem>-drop-<side> and <stem>-replay-<side>).

    A step drop: when a changed code point has no twin and only setter values hold it, the
    chain runs again on both sides without those steps. When each side then gives its answer
    without the results of those steps (so each of them left the URL as it was, or the start
    failed), the replay runs on that shorter chain. A step that leaves both URLs as they were
    has no part in the difference."""
    plans = [plan_chain(sets, item, port, ada) for item, port, ada in rows]
    against = [(port, ada) for _, port, ada in rows]
    drops = [k for k, p in enumerate(plans) if isinstance(p, tuple)]
    if drops:
        shorter = [drop_steps(rows[k][0], plans[k][1]) for k in drops]
        port_s = run("port", "setters", shorter, f"{stem}-drop-port")
        ada_s = run("ada", "setters", shorter, f"{stem}-drop-ada")
        for k, item, x, y in zip(drops, shorter, port_s, ada_s):
            steps, why = plans[k][1], plans[k][2]
            if x != drop_results(rows[k][1], steps) or y != drop_results(rows[k][2], steps):
                plans[k] = why + f" (without steps {steps} an answer changes)"
                continue
            sub = plan_chain(sets, item, x, y, allow_drop=False)
            if isinstance(sub, dict):
                sub["dropped"] = steps
                against[k] = (x, y)
            plans[k] = sub if isinstance(sub, dict) else why + f"; without steps {steps}: {sub}"
    answers = {}
    for side in ("port", "ada"):
        items = [p[side][0] for p in plans if isinstance(p, dict)]
        answers[side] = iter(run(side, "setters", items, f"{stem}-replay-{side}")
                             if items else [])
    out = []
    for (port, ada), plan in zip(against, plans):
        if not isinstance(plan, dict):
            out.append((None, "unexplained: " + plan))
            continue
        port_with_ada_data = unswap_chain(next(answers["port"]), *plan["port"][1:])
        ada_with_port_data = unswap_chain(next(answers["ada"]), *plan["ada"][1:])
        cps = " ".join(f"U+{cp:04X}" for cp in sorted(plan["cause"]))
        if port_with_ada_data != ada:
            out.append((None, f"unexplained: {cps}: with ada's twins the port gives "
                              f"{port_with_ada_data}"))
        elif ada_with_port_data != port:
            out.append((None, f"unexplained: {cps}: with the port's twins ada gives "
                              f"{ada_with_port_data}"))
        else:
            dropped = f" (steps {plan['dropped']} dropped: no change on either side)" \
                if "dropped" in plan else ""
            out.append((plan["cause"], "R-UCD: " + cps + dropped))
    return out


def tools(args, out_dir):
    """run(side, mode, items, stem, raw, form): one tool (port, ada or node) on JSON lines (the
    items as JSON, or with raw the items are the lines); writes <stem>.jsonl and <stem>.<side>
    in out_dir and gives the answer lines. form: the port or ada in node's form (setters
    --reparse), written to <stem>.<side>-node-form."""
    os.makedirs(out_dir, exist_ok=True)

    def run(side, mode, items, stem, raw=False, form=False):
        reparse = ["--reparse"] if form else []
        jsonl = os.path.join(out_dir, stem + ".jsonl")
        with open(jsonl, "w", encoding="ascii") as f:
            for item in items:
                f.write((item if raw else json.dumps(item)) + "\n")
        with open(jsonl, "rb") as f:
            if side == "port":
                res = subprocess.run([args.urldiff, mode] + reparse, stdin=f,
                                     capture_output=True, check=True)
            elif side == "ada":
                hexed = subprocess.run([args.urldiff, mode, "--hex"], stdin=f,
                                       capture_output=True, check=True)
                res = subprocess.run([args.ada_ref, mode] + reparse, input=hexed.stdout,
                                     capture_output=True, check=True)
            else:
                res = subprocess.run([args.node, os.path.join(HERE, "node_ref.mjs"), mode],
                                     stdin=f, capture_output=True, check=True)
        name = side + ("-node-form" if form else "")
        with open(os.path.join(out_dir, stem + "." + name), "wb") as f:
            f.write(res.stdout)
        lines = res.stdout.decode("ascii").split("\n")[:-1]
        if len(lines) != len(items):
            sys.exit(f"{stem}: {len(items)} inputs, {len(lines)} {side} answers")
        return lines

    return run


def self_test(args, sets):
    """Runs CHAIN_SELF_TEST; returns the report lines and the count of cases that failed."""
    run = tools(args, os.path.join(args.out, "self-test"))
    items = [c[0] for c in CHAIN_SELF_TEST]
    real_port = run("port", "setters", items, "chains")
    real_ada = run("ada", "setters", items, "chains")
    rows = []
    for (item, how, _), port, ada in zip(CHAIN_SELF_TEST, real_port, real_ada):
        if how == "path+1" and port.startswith("ok "):
            head, word = port.rsplit(" ", 1)
            fields = head[3:].rsplit(" ", 9)
            fields[6] = str(int(fields[6]) + 1)
            port = "ok " + " ".join(fields) + " " + word
        elif how == "flip" and port.startswith("ok "):
            head, word = port.rsplit(" ", 1)
            port = head + " [" + {"t": "f", "f": "t"}.get(word[1], word[1]) + word[2:]
        elif how not in ("real", "path+1", "flip"):
            port = how
        rows.append((item, port, ada))
    lines, failed = [], 0
    verdicts = classify_chains(sets, run, rows, "chains")
    for case, row, (cause, why) in zip(CHAIN_SELF_TEST, rows, verdicts):
        good = row[1] != row[2] and (cause is not None) == case[2]
        failed += not good
        lines.append(f"  {'ok  ' if good else 'FAIL'} {json.dumps(case[0])} port {row[1]} "
                     f"ada {row[2]}: {why}")
    lines.insert(0, f"chain classifier self-test: {len(CHAIN_SELF_TEST) - failed} of "
                    f"{len(CHAIN_SELF_TEST)} cases as expected")
    return lines, failed


def setter_cases(wpt):
    """(category, href, new_value) of each case of the 2 setter files."""
    out = []
    for name in ("setters_tests.json", "ada_extra_setters_tests.json"):
        for category, cases in rb.load_json(os.path.join(wpt, name)).items():
            if category == "comment":
                continue
            for case in cases:
                out.append((category, case["href"], case["new_value"]))
    return out


def sprinkle(rng, s):
    """1 or 2 of run-b.py's FRAGMENTS put into s."""
    for _ in range(rng.randint(1, 2)):
        pos = rng.randint(0, len(s))
        s = s[:pos] + rng.choice(rb.FRAGMENTS) + s[pos:]
    return s


def build_chains(args, run, domains, url_cases, wpt):
    """The chains of the module docs, as JSON lines: (lines, the count of WPT chains, the
    count of starts)."""
    cases = setter_cases(wpt)
    lines = [json.dumps({"input": href, "setters": [[cat, value]]}) for cat, href, value in cases]
    wpt_count = len(lines)
    rng = random.Random(args.chain_seed)
    pool = list(domains)
    hrefs = sorted({href for _, href, _ in cases})
    candidates = hrefs + list(url_cases) + ["https://" + rng.choice(pool) + "/x"
                                            for _ in range(4000)]
    # A start that neither side parses tests no setter (the url corpus has those inputs).
    port = run("port", "url", candidates, "starts")
    ada = run("ada", "url", candidates, "starts")
    starts = [c for c, x, y in zip(candidates, port, ada) if x != "fail" or y != "fail"]
    values = {name: sorted({v for cat, _, v in cases if cat == name}) for name in SETTERS}
    url_inputs = [c for c in url_cases if isinstance(c, str)]

    def value(name):
        roll = rng.random()
        if name in ("host", "hostname") and roll < 0.6:
            v = rng.choice(pool)
            if name == "host" and rng.random() < 0.2:
                v += ":" + str(rng.choice((0, 1, 80, 443, 8080, 65535, 65536)))
        elif name == "href" and roll < 0.6:
            v = rng.choice(url_inputs) if rng.random() < 0.5 else \
                "https://" + rng.choice(pool) + "/x"
        elif name == "protocol" and roll < 0.4:
            v = rng.choice(SCHEMES)
        else:
            v = rng.choice(values[name]) if values[name] else ""
        return sprinkle(rng, v) if rng.random() < 0.25 else v

    for _ in range(args.chains):
        start = rng.choice(starts)
        chain = {"input": start[0], "base": start[1]} if isinstance(start, list) else \
            {"input": start}
        if rng.random() < 0.1:
            chain["limit"] = rng.choice(LIMITS)
        names = rng.choices(SETTERS, WEIGHTS, k=rng.randint(1, 6))
        chain["setters"] = [[name, value(name)] for name in names]
        lines.append(json.dumps(chain))
    return lines, wpt_count, len(starts)


def compare_run(args, run, stem, mode, items, rucd, raw=False, form=False):
    """Run (a) on one corpus: writes the node answers and the --rucd file (the port and ada
    answers are there; with form also their answers in node's form), runs compare.mjs; gives
    (its output lines, its exit status)."""
    run("node", mode, items, stem, raw)
    out_dir = args.out
    with open(os.path.join(out_dir, stem + ".rucd"), "w", encoding="ascii") as f:
        f.write("".join(f"{n}\n" for n in sorted(rucd)))
    files = {side: os.path.join(out_dir, f"{stem}.{side}") for side in ("port", "node", "ada")}
    command = [args.node, os.path.join(HERE, "compare.mjs"),
               "--cases", os.path.join(out_dir, stem + ".jsonl"),
               "--port", files["port"], "--node", files["node"], "--ada", files["ada"],
               "--ucd", args.ucd, "--rucd", os.path.join(out_dir, stem + ".rucd")]
    if form:
        for side in ("port", "ada"):
            run(side, mode, items, stem, raw, form=True)
            command += [f"--{side}-node-form", os.path.join(out_dir, f"{stem}.{side}-node-form")]
    res = subprocess.run(command, capture_output=True, text=True)
    if res.returncode == 2:
        sys.exit(f"compare.mjs on {stem}: {res.stderr.strip()}")
    return res.stdout.splitlines(), res.returncode


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--urldiff", required=True)
    p.add_argument("--ada-ref", required=True)
    p.add_argument("--repo", required=True)
    p.add_argument("--ucd")
    p.add_argument("--out", required=True)
    p.add_argument("--chains", type=int, default=200_000)
    p.add_argument("--chain-seed", type=lambda s: int(s, 0), default=0x38B0003)
    p.add_argument("--seeded", type=int, default=1_000_000)
    p.add_argument("--seed", type=lambda s: int(s, 0), default=0x38B0002)
    p.add_argument("--node", help="node binary: also run (a) level 1")
    p.add_argument("--self-test", action="store_true", help="run only the classifier self-test")
    args = p.parse_args()
    if not args.self_test and not args.ucd:
        p.error("--ucd is needed for the run")
    os.makedirs(args.out, exist_ok=True)

    sets = rb.TableSets(args.repo)
    tested, failed = self_test(args, sets)
    print("\n".join(tested))
    if args.self_test or failed:
        return 1 if failed else 0

    wpt = os.path.join(args.repo, "third_party/ada-url/tests/wpt")
    domains, url_cases, data_count = rb.corpus(args)
    run = tools(args, args.out)
    chains, wpt_count, start_count = build_chains(args, run, domains, url_cases, wpt)
    report = [
        "Differential run (b), setter chains: crates/ep9_url (examples/urldiff.rs) against ada "
        "C++ v4.1.1 (tools/url-ref/ada_ref.c)",
        f"chains: {len(chains)} ({wpt_count} WPT setter cases, {len(chains) - wpt_count} seeded "
        f"from {start_count} starts that a side parses, seed {args.chain_seed:#x}); domains for "
        f"the values: {len(domains)} ({data_count} from the data files, seed {args.seed:#x})",
        f"code points whose IDNA data differ between the port's tables (Unicode {sets.version}) "
        f"and ada v4.1.1's: {len(sets.differ)}",
    ] + tested + [""]

    port = run("port", "setters", chains, "chains", True)
    ada = run("ada", "setters", chains, "chains", True)
    steps = sum(len(json.loads(c)["setters"]) for c in chains)
    rows = [(json.loads(c), a, b, i) for i, (c, a, b) in enumerate(zip(chains, port, ada))
            if a != b]
    verdicts = classify_chains(sets, run, [r[:3] for r in rows], "chains")
    unexplained = sum(cause is None for cause, _ in verdicts)
    limited = sum('"limit"' in c for c in chains)
    fails = sum(a == "fail" for a in port)
    report += [
        f"chains: {len(chains)}, {steps} setter calls, {limited} with a limit; the port fails "
        f"the start of {fails}",
        f"mismatches: {len(rows)} ({len(rows) - unexplained} explained by R-UCD, {unexplained} "
        "unexplained)",
    ]
    explaining = set()
    for cause, _ in verdicts:
        explaining |= cause or set()
    report.append(f"code points that explain a mismatch ({len(explaining)}): "
                  + " ".join(f"U+{cp:04X}" for cp in sorted(explaining)))
    status = 1 if unexplained else 0
    details = [f"chains\t#{r[3] + 1}\t{json.dumps(r[0])}\tport {r[1]}\tada {r[2]}\t{why}"
               for r, (_, why) in zip(rows, verdicts)]

    if args.node:
        version = subprocess.run([args.node, "-p", "process.version + ' (ada ' + "
                                  "process.versions.ada + ')'"],
                                 capture_output=True, text=True, check=True).stdout.strip()
        report += ["", f"Differential run (a) level 1: the port against node {version} "
                   "(tools/url-ref/node_ref.mjs), classified by tools/url-ref/compare.mjs"]
        # The url corpus of run-b.py, with run (b)'s url replay for its port/ada mismatches.
        url_items = ["https://" + d + "/x" for d in domains] + url_cases
        a_port = run("port", "url", url_items, "a-url")
        a_ada = run("ada", "url", url_items, "a-url")
        url_rows = [(item, x, y, i) for i, (item, x, y) in
                    enumerate(zip(url_items, a_port, a_ada)) if x != y]
        url_verdicts = rb.classify(sets, rb.replays(lambda side, mode, items, stem: run(
            side, mode, items, "a-" + stem)), "url", [r[:3] for r in url_rows])
        url_rucd = {r[3] + 1 for r, (cause, _) in zip(url_rows, url_verdicts) if cause}
        url_bad = len(url_rows) - len(url_rucd)
        report.append(f"url corpus: {len(url_items)} cases; port != ada: {len(url_rows)} "
                      f"({len(url_rucd)} explained by R-UCD, {url_bad} unexplained)")
        details += [f"a-url\t#{r[3] + 1}\t{json.dumps(r[0])}\tport {r[1]}\tada {r[2]}\t{why}"
                    for r, (cause, why) in zip(url_rows, url_verdicts) if cause is None]
        out, code = compare_run(args, run, "a-url", "url", url_items, url_rucd)
        report += ["compare.mjs, url corpus:"] + ["  " + line for line in out]
        status |= int(code != 0 or url_bad != 0)
        # The chains without a limit, with the verdicts of (b).
        keep = [i for i, c in enumerate(chains) if '"limit"' not in c]
        index = {i: n + 1 for n, i in enumerate(keep)}
        chain_rucd = {index[r[3]] for r, (cause, _) in zip(rows, verdicts)
                      if cause and r[3] in index}
        kept = [chains[i] for i in keep]
        run("port", "setters", kept, "a-chains", True)
        run("ada", "setters", kept, "a-chains", True)
        out, code = compare_run(args, run, "a-chains", "setters", kept, chain_rucd, True, True)
        report.append(f"chain corpus: {len(keep)} chains (no limit); port != ada explained by "
                      f"R-UCD: {len(chain_rucd)}")
        report += ["compare.mjs, chain corpus:"] + ["  " + line for line in out]
        status |= int(code != 0)

    report += ["", "mismatches of (b), and unexplained port/ada mismatches of the (a) url corpus "
               "(corpus, line, case, port, ada, why):"] + details
    with open(os.path.join(args.out, "report.txt"), "w", encoding="utf-8") as f:
        f.write("\n".join(report) + "\n")
    summary = report[:3] + report[3 + len(tested):]
    cut = summary.index("mismatches of (b), and unexplained port/ada mismatches of the (a) url "
                        "corpus (corpus, line, case, port, ada, why):")
    print("\n".join(line for line in summary[:cut] if not line.startswith("  #")))
    return status


if __name__ == "__main__":
    sys.exit(main())
