#!/usr/bin/env python3
# ep9 code, not ported from ada-url (R38 section 9.4: differential run (a) level 2).
"""Differential run (a) level 2 of research 38 section 9.4 (the done line of phase U4b): one
script, tools/url-ref/level2.js, on ep9rt and on node, on the corpora of run (a) level 1;
every case where the 2 answers differ must be explained. Never run in CI (the ada reference
build is outside the repo tree; README.md).

    python3 -I tools/url-ref/run-level2.py --ep9rt <ep9rt> --node <node> --urldiff <urldiff> \\
        --ada-ref <ada_ref> --repo <repo root> --level1 <dir> --out <dir> [--self-test]

--level1 is the --out dir of run-chains.py --node (run (a) level 1); its a-url.jsonl and
a-chains.jsonl are the inputs here (no other file of it is read).
Corpora (the modes of level2.js):
  url      a-url.jsonl: `new URL(input[, base])`, `URL.canParse` and the 11 getters
  setters  a-chains.jsonl (no limit): the chain; the href after each step and the getters after
           the chain
  domains  the domains of a-url.jsonl (its leading "https://" + d + "/x" lines):
           domainToASCII(d) and domainToUnicode(d)
The port (urldiff) and ada C++ v4.1.1 (ada_ref) run on the same inputs, in the forms of node's
binding: url mode; setters mode (for the replay) and setters --reparse (node's form, which
lib/url.js ports); for a domain the chain {"input": "ws://x", "setters": [["hostname", d]]}
(node_url.cc DomainToASCII: the hostname after the setter, "" when it gives false), and
to-unicode of a domainToASCII result (DomainToUnicode).

Rule 1, the JS layer (every case): ep9rt gives the port's answer (url: the href or a failure;
setters: the href of each step; domains: the hostname of the chain and to-unicode of it), the
last href of a chain is the href getter, and canParse is true exactly when `new URL` gives a
URL, on both runtimes. The getters of a runtime's URL (url: of the URL; setters: after the
chain) are those that node's URL class slices from the href and the 9 numbers of its reference
line (getters_of; ep9rt: the port, node: ada; the url line, or the last state of the chain in
node's form), on each case where its href is the reference's (the rules on the href cover the
other cases). A case that breaks it is unexplained, equal or not.
Rule 2: a case where ep9rt and node differ is explained (R-UCD, R38 section 6.3) only when
  - node gives ada's answer (url: the href or a failure; setters: each href in node's form;
    domains: the hostname of ada's chain and ada's to-unicode of node's domainToASCII),
  - the port and ada differ on it (url mode; raw setters mode; for a domain the chain, or
    to-unicode of a domainToASCII result of either side), and run-b.py's replay (url,
    to-unicode) or run-chains.py's chain replay explains each such difference (both
    directions; their module docs).
  A case where the hrefs (or the domainToASCII results and the domainToUnicode results of the
  hostname) are the same and something else differs (a getter, canParse, the exception of
  `new URL`, the exception of a setter) is unexplained.
Before the corpora, SELF_TEST runs the same code with ep9rt, node and both tools, on answers
planted on purpose (--self-test runs only that): a changed getter, a changed canParse, a
changed href on an R-UCD case, a changed step of an R-UCD chain, a changed getter after a chain,
a changed getter of either runtime on an R-UCD case or after an R-UCD chain, a changed exception
of `new URL`, a changed exception of an href setter, a changed domainToUnicode and a changed
node answer must stay unexplained; the true R-UCD cases must be explained and the equal ones
equal.
Writes <out>/{url,chains,domains}.* (the inputs, the tool and runtime answers, the replay
files), <out>/self-test/ and <out>/report.txt; prints the summary. Exit 0 when the self-test
passes and no case is unexplained, 1 otherwise, 2 for a usage error.
"""

import argparse
import importlib.util
import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.dont_write_bytecode = True  # no __pycache__ in the tree
_spec = importlib.util.spec_from_file_location("run_chains", os.path.join(HERE, "run-chains.py"))
rc = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(rc)
rb = rc.rb

EQUAL = "equal"


def js(args, runtime, mode, jsonl):
    """level2.js on one runtime (ep9rt or node): the answer lines, also in <stem>.<runtime>."""
    binary = args.ep9rt if runtime == "ep9rt" else args.node
    res = subprocess.run([binary, os.path.join(HERE, "level2.js"), mode, jsonl],
                         capture_output=True, check=False)
    if res.returncode != 0:
        sys.exit(f"level2.js {mode} on {runtime}: exit {res.returncode}: "
                 f"{res.stderr.decode('utf-8', 'replace')[:400]}")
    with open(jsonl[:-len(".jsonl")] + "." + runtime, "wb") as f:
        f.write(res.stdout)
    return res.stdout.decode("utf-8").split("\n")[:-1]


def href_of(line):
    """The href of a url line of urldiff or ada_ref ("ok <href> <9 numbers>"), or None."""
    return line[3:].rsplit(" ", 9)[0] if line.startswith("ok ") else None


OMITTED = 4294967295  # an omitted port, search or hash in the 9 numbers (node's 0xffffffff)
GETTERS = ["href", "origin", "protocol", "username", "password", "host", "hostname", "port",
           "pathname", "search", "hash"]


def getters_of(line):
    """The 11 getters (level2.js's order) of a url line of urldiff or ada_ref ("ok <href> <9
    numbers>"), as node's URL class (lib/internal/url.js) slices them from the href and the 9
    numbers of its binding; origin None (not checked) unless the scheme is special and not file
    (scheme types 0 and 2-5: the protocol, "//" and the host). None when the line is no URL."""
    if not line.startswith("ok "):
        return None
    fields = line[3:].rsplit(" ", 9)
    href = fields[0]
    pe, ue, hs, he, port, ps, ss, hh, kind = (int(x) for x in fields[1:])
    start = hs + 1 if href[hs:hs + 1] == "@" else hs
    host = "" if start == he else href[start:ps]
    path_end = ss if ss != OMITTED else hh if hh != OMITTED else len(href)
    search_end = hh if hh != OMITTED else len(href)
    return [
        href,
        href[:pe] + "//" + host if kind in (0, 2, 3, 4, 5) else None,
        href[:pe],
        href[pe + 2:ue] if pe + 2 < ue else "",
        href[ue + 1:hs] if hs - ue > 0 else "",
        host,
        href[start:he],
        str(port) if port != OMITTED else "",
        href[ps:path_end],
        "" if ss == OMITTED or search_end - ss <= 1 else href[ss:search_end],
        "" if hh == OMITTED or len(href) - hh <= 1 else href[hh:],
    ]


def getters_differ(name, got, line, ref):
    """Rule 1's getter check of one runtime: got = its 11 getters, line = its reference's url
    line (ref names it). A reason when a getter is not the one of getters_of(line); None when
    each is, or when the href is not the reference's (the rules on the href cover that)."""
    want = getters_of(line)
    if want is None or got[0] != want[0]:
        return None
    names = [GETTERS[k] for k, (a, b) in enumerate(zip(got, want)) if b is not None and a != b]
    return f"{name}: getters {names} differ from {ref}" if names else None


def steps_of(answer):
    """The href of each state of a setters answer, or None for "fail"."""
    states = rc.states_of(answer)
    return [href_of(line) for _, line in states] if states else None


def host_of(answer):
    """The hostname after the one setter of a domain chain, "" when it gave false."""
    states = rc.states_of(answer)
    if len(states) != 2 or states[1][0] != "t":
        return ""
    fields = states[1][1][3:].rsplit(" ", 9)
    href, start, end = fields[0], int(fields[3]), int(fields[4])
    if href[start:start + 1] == "@":
        start += 1
    return href[start:end]


def verdict(cause_why):
    cause, why = cause_why
    return (True, why) if cause else (False, why)


def judge_url(sets, run, items, ep, nd, port, ada):
    """The verdict of each case: EQUAL, (True, why) or (False, why). run(side, mode, items,
    stem): one tool (the replay files get their own stems)."""
    out = [None] * len(items)
    rows, where = [], []
    for i, (e_line, n_line) in enumerate(zip(ep, nd)):
        e, n = json.loads(e_line), json.loads(n_line)
        bad = [f"{name}: canParse {a[0]} but new URL {'fails' if a[1] == 'fail' else 'works'}"
               for name, a in (("ep9rt", e), ("node", n)) if a[0] != (a[1] != "fail")]
        e_href = None if e[1] == "fail" else e[1]
        n_href = None if n[1] == "fail" else n[1]
        if e_href != href_of(port[i]):
            bad.append(f"rule 1: ep9rt {json.dumps(e_href)}, the port {json.dumps(port[i])}")
        for name, a, line, ref in (("ep9rt", e, port[i], "the port"), ("node", n, ada[i], "ada")):
            why = None if a[1] == "fail" else getters_differ(name, a[1:], line, ref)
            if why:
                bad.append(f"rule 1: {why}")
        if bad:
            out[i] = (False, "; ".join(bad))
        elif e == n:
            out[i] = EQUAL
        elif e_href == n_href:
            fields = [k for k, (x, y) in enumerate(zip(e, n)) if x != y]
            out[i] = (False, f"the same href; fields {fields} differ")
        elif n_href != href_of(ada[i]):
            out[i] = (False, f"node {json.dumps(n_href)} != ada {json.dumps(ada[i])}")
        else:
            rows.append((items[i], port[i], ada[i]))
            where.append(i)
    if rows:
        verdicts = rb.classify(sets, rb.replays(run), "url", rows)
        for i, v in zip(where, verdicts):
            out[i] = verdict(v)
    return out


def judge_chains(sets, run, items, ep, nd, port, ada, port_form, ada_form, stem):
    out = [None] * len(items)
    rows, where = [], []
    for i, (e_line, n_line) in enumerate(zip(ep, nd)):
        e, n = json.loads(e_line), json.loads(n_line)
        e_steps = None if e == "fail" else e["steps"]
        n_steps = None if n == "fail" else n["steps"]
        bad = [f"{name}: the href getter is not the last step" for name, a in
               (("ep9rt", e), ("node", n)) if a != "fail" and a["getters"][0] != a["steps"][-1]]
        if e_steps != steps_of(port_form[i]):
            bad.append(f"rule 1: ep9rt {json.dumps(e_steps)}, the port in node's form "
                       f"{json.dumps(port_form[i])}")
        for name, a, form, ref in (("ep9rt", e, port_form[i], "the port"),
                                   ("node", n, ada_form[i], "ada")):
            states = rc.states_of(form)
            why = (getters_differ(name, a["getters"], states[-1][1], f"{ref} in node's form")
                   if a != "fail" and states else None)
            if why:
                bad.append(f"rule 1: {why}")
        if bad:
            out[i] = (False, "; ".join(bad))
        elif e == n:
            out[i] = EQUAL
        elif e_steps == n_steps:
            out[i] = (False, "the same hrefs; a getter or a setter exception differs")
        elif n_steps != steps_of(ada_form[i]):
            out[i] = (False, f"node {json.dumps(n_steps)} != ada in node's form "
                             f"{json.dumps(ada_form[i])}")
        elif port[i] == ada[i]:
            out[i] = (False, "the port and ada give the same raw answer")
        else:
            rows.append((items[i], port[i], ada[i]))
            where.append(i)
    if rows:
        for i, v in zip(where, rc.classify_chains(sets, run, rows, stem)):
            out[i] = verdict(v)
    return out


def judge_domains(sets, run, domains, ep, nd, port_chain, ada_chain, port_tu, stem):
    """port_tu: the port's to-unicode answer of each ep9rt domainToASCII result."""
    out = [None] * len(domains)
    pending = []  # (i, e, n): differ, rule 1 holds
    for i, (e_line, n_line) in enumerate(zip(ep, nd)):
        e, n = json.loads(e_line), json.loads(n_line)
        bad = []
        if e[0] != host_of(port_chain[i]):
            bad.append(f"rule 1: ep9rt {json.dumps(e[0])}, the port's chain "
                       f"{json.dumps(port_chain[i])}")
        elif e[1] != rb.unquote_answer(port_tu[i]):
            bad.append(f"rule 1: ep9rt {json.dumps(e[1])}, the port's to-unicode {port_tu[i]}")
        if bad:
            out[i] = (False, "; ".join(bad))
        elif e == n:
            out[i] = EQUAL
        elif n[0] != host_of(ada_chain[i]):
            out[i] = (False, f"node {json.dumps(n[0])} != ada's chain {json.dumps(ada_chain[i])}")
        else:
            pending.append((i, e, n))
    if not pending:
        return out
    # to-unicode of both domainToASCII results on both sides.
    texts = sorted({s for _, e, n in pending for s in (e[0], n[0])})
    tu = {side: dict(zip(texts, run(side, "to-unicode", texts, f"{stem}-unicode-{side}")))
          for side in ("port", "ada")}
    chain_rows, chain_at, tu_rows, tu_at = [], {}, [], {}
    for i, e, n in pending:
        if n[1] != rb.unquote_answer(tu["ada"][n[0]]):
            out[i] = (False, f"node {json.dumps(n[1])} != ada's to-unicode {tu['ada'][n[0]]}")
            continue
        if e[0] != n[0]:
            if port_chain[i] == ada_chain[i]:
                out[i] = (False, "the port and ada give the same chain answer")
                continue
            chain_at[i] = len(chain_rows)
            chain_rows.append(({"input": "ws://x", "setters": [["hostname", domains[i]]]},
                               port_chain[i], ada_chain[i]))
        for s in {e[0], n[0]}:
            if tu["port"][s] != tu["ada"][s] and s not in tu_at:
                tu_at[s] = len(tu_rows)
                tu_rows.append((s, tu["port"][s], tu["ada"][s]))
        if e[0] == n[0] and e[0] not in tu_at:
            out[i] = (False, "the same domainToASCII; the port and ada give the same to-unicode")
    chain_v = rc.classify_chains(sets, run, chain_rows, stem) if chain_rows else []
    tu_v = rb.classify(sets, rb.replays(run), "to-unicode", tu_rows) if tu_rows else []
    for i, e, n in pending:
        if out[i] is not None:
            continue
        parts = []
        if i in chain_at:
            parts.append(("domainToASCII", chain_v[chain_at[i]]))
        for s in sorted({e[0], n[0]}):
            if s in tu_at:
                parts.append((f"to-unicode of {json.dumps(s)}", tu_v[tu_at[s]]))
        ok = all(cause for _, (cause, _) in parts)
        out[i] = (ok, "; ".join(f"{what}: {why}" for what, (_, why) in parts))
    return out


def domain_corpus(lines):
    """The domains of a-url.jsonl: the d of its leading "https://" + d + "/x" lines."""
    domains = []
    for line in lines:
        v = json.loads(line)
        if not (isinstance(v, str) and v.startswith("https://") and v.endswith("/x")):
            break
        domains.append(v[len("https://"):-len("/x")])
    return domains


def run_url(args, sets, run, lines, stem):
    port = run("port", "url", lines, stem, True)
    ada = run("ada", "url", lines, stem, True)
    jsonl = os.path.join(run.out_dir, stem + ".jsonl")
    ep, nd = js(args, "ep9rt", "url", jsonl), js(args, "node", "url", jsonl)
    items = [json.loads(line) for line in lines]
    prefixed = lambda side, mode, its, st: run(side, mode, its, f"{stem}-{st}")  # noqa: E731
    return items, ep, nd, judge_url(sets, prefixed, items, ep, nd, port, ada)


def run_chains_corpus(args, sets, run, lines, stem):
    port = run("port", "setters", lines, stem, True)
    ada = run("ada", "setters", lines, stem, True)
    port_form = run("port", "setters", lines, stem, True, True)
    ada_form = run("ada", "setters", lines, stem, True, True)
    jsonl = os.path.join(run.out_dir, stem + ".jsonl")
    ep, nd = js(args, "ep9rt", "setters", jsonl), js(args, "node", "setters", jsonl)
    items = [json.loads(line) for line in lines]
    return items, ep, nd, judge_chains(sets, run, items, ep, nd, port, ada, port_form,
                                       ada_form, stem)


def run_domains(args, sets, run, domains, stem):
    chains = [{"input": "ws://x", "setters": [["hostname", d]]} for d in domains]
    port_chain = run("port", "setters", chains, f"{stem}-chain")
    ada_chain = run("ada", "setters", chains, f"{stem}-chain")
    jsonl = os.path.join(run.out_dir, stem + ".jsonl")
    with open(jsonl, "w", encoding="ascii") as f:
        f.write("".join(json.dumps(d) + "\n" for d in domains))
    ep, nd = js(args, "ep9rt", "domains", jsonl), js(args, "node", "domains", jsonl)
    port_tu = run("port", "to-unicode", [json.loads(line)[0] for line in ep], f"{stem}-tu")
    return domains, ep, nd, judge_domains(sets, run, domains, ep, nd, port_chain, ada_chain,
                                          port_tu, stem)


def tools(args, out_dir):
    run = rc.tools(args, out_dir)
    run.out_dir = out_dir
    return run


# (corpus, input, what is planted in an answer, expected: EQUAL, True (explained) or False).
SELF_TEST = [
    ("url", "https://a.example/x?q#h", None, EQUAL),
    ("url", "https://\U0003e8ac.example/x", None, True),
    ("url", "https://a.example/x?q#h", ("ep9rt", 11, "#z"), False),  # the hash getter
    ("url", "https://a.example/x?q#h", ("ep9rt", 0, False), False),  # canParse
    ("url", "https://\U0003e8ac.example/x", ("both", 1, "https://xn--t92s.example/y"), False),
    ("url", "https://\u05d0\u1b42/a", None, True),
    ("url", "https://\u05d0\u1b42/a", ("ep9rt", 11, "#z"), False),  # getters on an R-UCD case
    ("url", "https://\u05d0\u1b42/a", ("ep9rt", 9, "/zz"), False),
    ("url", "https://\U0003e8ac.example/x", ("node", 10, "?q"), False),
    ("url", "https://a b/", ("ep9rt", 3, "ERR_X"), False),  # the code of new URL's exception
    ("setters", {"input": "https://a/", "setters": [["host", "\u05d0\u1b42"]]}, None, True),
    ("setters", {"input": "https://a/", "setters": [["host", "\u05d0\u1b42"]]},
     ("ep9rt", "step", "https://xn--4db490j/"), False),
    ("setters", {"input": "https://a/", "setters": [["host", "\u05d0\u1b42"]]},
     ("ep9rt", "getter", "/q"), False),  # a getter after an R-UCD chain
    ("setters", {"input": "https://a/", "setters": [["pathname", "p"]]}, None, EQUAL),
    ("setters", {"input": "https://a/", "setters": [["pathname", "p"]]},
     ("ep9rt", "getter", "/q"), False),
    ("setters", {"input": "https://a/", "setters": [["href", "x"]]},
     ("ep9rt", "throw", None), False),  # the href setter does not throw, the URL stays
    ("domains", "\U0003e8ac.example", None, True),
    ("domains", "\u05d0\u1b42", None, True),
    ("domains", "Example.ORG", None, EQUAL),
    ("domains", "xn--zca", ("ep9rt", 1, "ss"), False),
    ("domains", "\U0003e8ac.example", ("node", 0, "xn--t92s.example."), False),
]


def plant(line, how):
    """An answer line with one value changed (SELF_TEST's form)."""
    v = json.loads(line)
    _, where, value = how
    if where == "step":
        v["steps"][-1] = value
        v["getters"][0] = value
    elif where == "getter":
        v["getters"][9] = value  # search
    elif where == "throw":
        v["throws"][-1] = value
    else:
        v[where] = value
    return json.dumps(v)


def self_test(args, sets):
    """Runs SELF_TEST; gives the report lines and the count of cases that failed."""
    out_dir = os.path.join(args.out, "self-test")
    run = tools(args, out_dir)
    lines, failed = [], 0
    for corpus in ("url", "setters", "domains"):
        cases = [c for c in SELF_TEST if c[0] == corpus]
        texts = [json.dumps(c[1]) for c in cases]
        if corpus == "url":
            items, ep, nd, _ = run_url(args, sets, run, texts, "url")
        elif corpus == "setters":
            items, ep, nd, _ = run_chains_corpus(args, sets, run, texts, "chains")
        else:
            items, ep, nd, _ = run_domains(args, sets, run, [c[1] for c in cases], "domains")
        for k, (_, _, how, _) in enumerate(cases):
            if how is not None:
                if how[0] in ("ep9rt", "both"):
                    ep[k] = plant(ep[k], how)
                if how[0] in ("node", "both"):
                    nd[k] = plant(nd[k], how)
        stem = {"url": "url", "setters": "chains", "domains": "domains"}[corpus]
        # The judges again, on the planted answers (the tool answers are in the files).
        def answers(side, suffix=""):
            with open(os.path.join(out_dir, f"{stem}{suffix}.{side}"), encoding="ascii") as f:
                return f.read().split("\n")[:-1]
        if corpus == "url":
            prefixed = lambda side, mode, its, st: run(side, mode, its, f"url-{st}")  # noqa: E731
            got = judge_url(sets, prefixed, items, ep, nd, answers("port"), answers("ada"))
        elif corpus == "setters":
            got = judge_chains(sets, run, items, ep, nd, answers("port"), answers("ada"),
                               answers("port-node-form"), answers("ada-node-form"), "chains")
        else:
            got = judge_domains(sets, run, items, ep, nd, answers("port", "-chain"),
                                answers("ada", "-chain"), answers("port", "-tu"), "domains")
        for (_, item, how, want), g in zip(cases, got):
            ok = (g == EQUAL) if want == EQUAL else (g != EQUAL and g[0] == want)
            failed += not ok
            shown = g if g == EQUAL else ("explained" if g[0] else "unexplained") + ": " + g[1]
            lines.append(f"  {'ok  ' if ok else 'FAIL'} {corpus} {json.dumps(item)}"
                         f"{' planted ' + json.dumps(how) if how else ''}: {shown}")
    lines.insert(0, f"level 2 self-test: {len(SELF_TEST) - failed} of {len(SELF_TEST)} cases as "
                    "expected")
    return lines, failed


def summary(name, items, ep, nd, got):
    differ = [i for i, g in enumerate(got) if g != EQUAL]
    explained = [i for i in differ if got[i][0]]
    head = (f"{name}: {len(items)} cases; {len(items) - len(differ)} equal and rule 1 holds, "
            f"{len(differ)} differ or break rule 1 ({len(explained)} explained by R-UCD, "
            f"{len(differ) - len(explained)} unexplained)")
    rows = [f"{name}\t#{i + 1}\t{json.dumps(items[i])}\tep9rt {ep[i]}\tnode {nd[i]}\t"
            f"{'R-UCD' if got[i][0] else 'unexplained'}: {got[i][1]}" for i in differ]
    return head, rows, len(differ) - len(explained)


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    for name in ("--ep9rt", "--node", "--urldiff", "--ada-ref", "--repo", "--out"):
        p.add_argument(name, required=True)
    p.add_argument("--level1", help="the --out dir of run-chains.py --node")
    p.add_argument("--self-test", action="store_true", help="run only the self-test")
    args = p.parse_args()
    if not args.self_test and not args.level1:
        p.error("--level1 is needed for the run")
    os.makedirs(args.out, exist_ok=True)
    sets = rb.TableSets(args.repo)
    tested, failed = self_test(args, sets)
    print("\n".join(tested))
    if args.self_test or failed:
        return 1 if failed else 0

    def read(name):
        with open(os.path.join(args.level1, name), encoding="ascii") as f:
            return f.read().split("\n")[:-1]

    versions = {}
    for runtime in ("ep9rt", "node"):
        binary = args.ep9rt if runtime == "ep9rt" else args.node
        versions[runtime] = subprocess.run(
            [binary, "-e", "print(process.version + ' ' + process.platform + ' ' + "
             "process.arch)"] if runtime == "ep9rt" else
            [binary, "-p", "process.version + ' (ada ' + process.versions.ada + ') ' + "
             "process.platform + ' ' + process.arch"],
            capture_output=True, text=True, check=True).stdout.strip()
    run = tools(args, args.out)
    url_lines = read("a-url.jsonl")
    report = [
        "Differential run (a) level 2: tools/url-ref/level2.js on ep9rt "
        f"({versions['ep9rt']}) and on node {versions['node']}",
        f"corpora: {args.level1} (a-url.jsonl, a-chains.jsonl: run (a) level 1)",
    ] + tested + [""]
    status, details = 0, []
    for name, result in (
            ("url", run_url(args, sets, run, url_lines, "url")),
            ("setters", run_chains_corpus(args, sets, run, read("a-chains.jsonl"), "chains")),
            ("domains", run_domains(args, sets, run, domain_corpus(url_lines), "domains"))):
        head, rows, bad = summary(name, *result)
        report.append(head)
        details += rows
        status |= int(bad != 0)
    report += ["", "cases that differ or break rule 1 (corpus, line, case, ep9rt, node, why):"]
    report += details
    with open(os.path.join(args.out, "report.txt"), "w", encoding="utf-8") as f:
        f.write("\n".join(report) + "\n")
    print("\n".join(report[:2] + report[2 + len(tested):report.index(
        "cases that differ or break rule 1 (corpus, line, case, ep9rt, node, why):")]))
    return status


if __name__ == "__main__":
    sys.exit(main())
