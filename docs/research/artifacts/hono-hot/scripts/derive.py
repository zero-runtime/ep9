#!/usr/bin/env python3
"""derive.py (no arguments; run it in this directory's parent): makes derived/*.tsv of R42 from data/*.tsv only.
Each table is printed too. 'all' = L1 L2 L3 L5 L6 L7 with the corrected L1 and L2. Every number is provisional."""
import csv
import os
import re
from statistics import median

os.chdir(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
os.makedirs("derived", exist_ok=True)
R = ["HR1", "HR2", "HR3", "HR4", "HR5"]
rd = lambda n: list(csv.DictReader(open("data/" + n), delimiter="\t", quoting=csv.QUOTE_NONE))


def table(name, head, rows):
    with open("derived/" + name, "w") as f:
        for r in [head] + rows:
            f.write("\t".join(str(x) for x in r) + "\n")
    print("==", name)
    for r in [head] + rows:
        print("  " + "  ".join("%-9s" % x for x in r))


# 1. gains: every variant against the run with no lever of the same tree, server path (srv) and B0 loop
ir = {}
for r in rd("ir.tsv"):
    ir.setdefault((r["run"], r["variant"]), {})[r["label"]] = float(r["ir_per_call"])
NAMES = {"undef+gdict": "L3", "undef": "L3 undefined only", "gdict": "L3 global object only", "jstext": "L1 text only",
         "lset": "L1 set only", "copy": "L1 copy, old", "jstext+lset": "L1 without the copy", "jstext+lset+copy": "L1 old",
         "jstext+lset+copyok": "L1", "finrs": "L2 old", "finok": "L2", "finnone": "L2 limit: no finally in hono", "iter": "L5",
         "streq+stalit+hname": "L6", "bound": "L7", "pub": "L4 limit: names made public", "privfast": "L4 form S-F",
         "undef+gdict+jstext+lset+copyok+finok": "L1 L2 L3", "jstext+bound": "L1 text only + L7", "": "base"}
ALL = {"undef", "gdict", "jstext", "bound", "iter", "streq", "stalit", "hname", "lset"}


def name(v):
    p = [x for x in v.split("+") if x != "hook"]
    s = set(p)
    if (k := "+".join(p)) in NAMES:
        return NAMES[k]
    if len(s) < 9:
        return k
    fin = "ok" if {"finok", "copyok"} <= s else "finok, old copy" if "finok" in s else "old"
    out = "all" if fin == "ok" else "all (%s)" % fin
    miss = [x for x in sorted(ALL - s)] + ([] if s & {"copy", "copyok"} else ["copy"]) + ([] if s & {"finrs", "finok"} else ["L2"])
    out += "".join(" - " + x for x in miss)
    return out + "".join(" + " + NAMES[x] for x in ("pub", "privfast") if x in s)


# The tree of a run: serve + E8 + B1 (its base is hhr-s3), serve alone (hhr-s1), or c21723ae alone or with E8 (hhr-t1)
TREE = {"hhr-s1": "hhr-s3", "hhr-k3": "hhr-s1", **{"hhr-" + x: "hhr-t1" for x in ("t1", "d1", "d2", "d4", "d5")}}
for kind, pre in (("srv", "srv."), ("b0", "b0.native.")):
    rows = []
    for (run, v), d in ir.items():
        x = [d.get(pre + r) for r in R]
        if any(x):
            t = TREE.get(run, "hhr-s3")
            b = [ir[(t, "base" if t == "hhr-t1" else "hook")][pre + r] for r in R]
            rows.append([run, name(v) if v != "base" else "base", t, v] + ["%.1f" % (a / 1e3) if a else "-" for a in x]
                        + ["%+.1f" % (100 * (a / c - 1)) if a else "-" for a, c in zip(x, b)])
    table("gains-%s.tsv" % kind, ["run", "name", "against", "variant"] + [r + "_kir" for r in R] + [r + "_pct" for r in R], rows)

# 2. the ladder: kIr of a step (cumulative) and of its part (step - step before)
STEP = {r: ["skel", "req", "route", "ctx", "hnd", "app", "take"] for r in R[:3]}
STEP["HR4"] = ["skel", "req", "route", "ctx", "body", "hnd", "app", "take"]
STEP["HR5"] = ["skel", "req", "route", "ctx", "hnd0", "app0", "lev5", "set", "hdr3", "cors0", "sec0", "cors", "sec", "take"]
PREV = {"cors0": "set", "sec0": "cors0", "cors": "cors0", "sec": "sec0"}
long = lambda run, n: next((v for (q, v) in ir if q == run and len(v) > 40), None) if n else "hook"
cols = [("serve", "hhr-s1", 0, "e"), ("+E8+B1", "hhn-lad1", 0, "e"), ("all", "hhn-lad1", 1, "e"), ("node --jitless", "hhr-n1", 0, "n")]
rows = []
for r in R:
    for s in STEP[r]:
        out = [r, s]
        for _, run, n, e in cols:
            v = long(run, n)
            if r == "HR4" and run == "hhr-s1":
                run, v = "hhr-q5", "hook"  # s1 had no content type on HR4
            d = ir.get((run, v), {})
            pr = PREV.get(s) or (STEP[r][STEP[r].index(s) - 1] if s != "skel" else None)
            x, y = d.get("%s.serve.%s.%s" % (e, r, s)), d.get("%s.serve.%s.%s" % (e, r, pr)) if pr else 0
            out += ["%.1f" % (x / 1e3) if x else "-", "%.1f" % ((x - y) / 1e3) if x and y is not None else "-"]
        rows.append(out)
table("ladder.tsv", ["route", "step"] + [c + t for c, *_ in cols for t in ("", " part")], rows)

# 2b. the same for the B0 loop on ep9rt's own classes, c21723ae, no lane merged (hhr-t1, hhr-t2)
STEP0 = {r: [x for x in STEP[r] if x not in ("take", "cors0", "sec0")] + ["hdr", "all"] for r in R}
rows = []
for r in R:
    for s in STEP0[r]:
        out = [r, s]
        for run, e in (("hhr-t1", "e.native"), ("hhr-t1", "n.lib"), ("hhr-t2", "n.native")):
            d = ir[(run, "base")]
            x = d.get("%s.%s.%s" % (e, r, s))
            y = d.get("%s.%s.%s" % (e, r, STEP0[r][STEP0[r].index(s) - 1])) if s != "skel" else 0
            out += ["%.1f" % (x / 1e3) if x else "-", "%.1f" % ((x - y) / 1e3) if x and y is not None else "-"]
        rows.append(out)
    b = ir[("hhr-t1", "base")]["b0.native." + r]
    rows.append([r, "b0.mjs", "%.1f" % (b / 1e3), "-", "-", "-", "-", "-"])
table("ladder-b0.tsv", ["route", "step"] + [c + t for c in ("ep9", "node --jitless same JS", "node --jitless own classes") for t in ("", " part")], rows)

# 3. the real server part = srv - (take - skel)
rows = []
for n, sr, lr, i in (("serve", "hhr-s1", "hhr-s1", 0), ("+E8+B1", "hhr-s3", "hhn-lad1", 0), ("all", "hhc-co1", "hhn-lad1", 1)):
    out, pc = [n], []
    for r in R:
        s = ir[(sr, long(sr, i))]["srv." + r]
        d = ir[("hhr-q5", "hook") if r == "HR4" and lr == "hhr-s1" else (lr, long(lr, i))]
        k = ir[(lr, long(lr, i))]["e.serve.%s.skel" % r]
        x = s - (d["e.serve.%s.take" % r] - k)
        out.append("%.1f" % (x / 1e3)); pc.append("%.0f" % (100 * x / s))
    rows.append(out + pc)
table("server-part.tsv", ["build"] + [r + "_kir" for r in R] + [r + "_pct" for r in R], rows)

# 4. the server part of HR1 by function group (callgrind)
G = [("server in Rust: ep9_http, httparse, ep9_rt, tokio", r"ep9_http|httparse|ep9_rt|tokio|mio|itoa"),
     ("interpreter handlers", r"^ep9h__|interp::dsl|interp::(ops|dispatch|run)"),
     ("libc: memory, time, read, write", r"^(_*(GI_)?_*(mem|str|libc|malloc|free|calloc|realloc|bcmp|clock|write|read|epoll|send|recv|int_|cfree)|syscall|0x|\?\?\?)|vdso|__|alloc::raw_vec|unlink_chunk|^main|std::"),
     ("VM: calls from Rust to JS", r"slow::call|call::call_with|abi::Cx>::call|interp::slow::runtime|arguments"),
     ("VM: property, global and shape lookups", r"ep9_vm::(props|property|ic|shape|exotic|accessor|realm|keyed_ic|stub)|slow::(property|private)"),
     ("VM: strings and atoms", r"string|atoms|strings|conv"), ("VM: the rest", r"ep9_|alloc|core|hash")]
cgs = {}
for n in ("base", "all"):
    g = {}
    for r in rd("cg-hr1-%s.tsv" % n):
        v = float(r["server"]) - float(r["take"]) + float(r["skel"])
        k = next((a for a, p in G if re.search(p, r["function"])), "other")
        g[k] = g.get(k, 0) + v
    cgs[n] = g
rows = [[k] + ["%.0f" % cgs[n].get(k, 0) for n in ("base", "all")] for k in [a for a, _ in G] + ["other"]]
table("server-part-hr1.tsv", ["group", "+E8+B1", "all"], rows + [["sum"] + ["%.0f" % sum(cgs[n].values()) for n in ("base", "all")]])

# 5. the race on arm64: ep9 against node, paired rounds, 1 core, 100 connections
srv = {}
for r in rd("server.tsv"):
    srv.setdefault((r["run"], r["variant"], r["server"], r["route"]), []).append(r)
RUNS = [("serve", ["hhr-u2"], lambda v: v == "hook"), ("+E8+B1", ["hhr-u4", "hhn-cpu1", "hhn-cpu2"], lambda v: v == "hook"),
        ("+L1 L2 L3", ["hhn-cpu1", "hhn-cpu2"], lambda v: name(v) == "L1 L2 L3"), ("all", ["hhn-cpu1", "hhn-cpu2"], lambda v: name(v) == "all"),
        ("all (old)", ["hhr-u3"], lambda v: len(v) > 4)]
rows, meas = [], {}
for r in R:
    meas[("node", r)] = 1e6 / median(float(y["req_per_s"]) for (q, v, s, c), x in srv.items() if s == "node" and c == r for y in x)
for n, runs, ok in RUNS:
    for r in R:
        e, d = [], []
        for run in runs:
            for (q, v, s, c), x in srv.items():
                if q == run and c == r and ok(v):
                    (e if s == "ep9" else d).extend(x)
        q = sorted(float(a["req_per_s"]) / float(b["req_per_s"]) for a, b in zip(e, d))
        m = lambda x, k: median(float(y[k]) for y in x)
        per = lambda x, k: median(float(y[k]) / float(y["req_per_s"]) for y in x)
        c = lambda x, a, b: median(float(y[a]) / float(y[b]) for y in x)
        meas[(n, r)] = 1e6 / m(e, "req_per_s")
        rows.append([n, r, len(q), "%.2f" % median(q), "%.2f-%.2f" % (q[0], q[-1])]
                    + ["%.1f" % m(x, k) for x in (e, d) for k in ("user_us", "sys_us")] + ["%.0f" % m(x, "req_per_s") for x in (e, d)]
                    + ["%.1f" % (per(e, "instr_u_per_s") / 1e3), "%.1f" % (per(e, "instr_k_per_s") / 1e3),
                       "%.2f" % c(e, "cycles_u_per_s", "instr_u_per_s"), "%.2f" % c(e, "cycles_k_per_s", "instr_k_per_s")])
table("race-arm64.tsv", ["build", "route", "rounds", "ep9/node", "range", "ep9_user_us", "ep9_kernel_us", "node_user_us", "node_kernel_us",
                         "ep9_rps", "node_rps", "ep9_kinstr_u", "ep9_kinstr_k", "ep9_cyc_per_instr_u", "ep9_cyc_per_instr_k"], rows)
h = [x for k, v in srv.items() if k[2] == "hello" for x in v]
hello = median(float(x["req_per_s"]) for x in h)
rows = [["arm64", len(h), "%.0f" % hello, "%.2f" % (1e6 / hello)] + ["%.2f" % median(float(x[k]) for x in h) for k in ("user_us", "sys_us")]
        + ["%.1f" % (median(float(x["instr_%s_per_s" % k]) / float(x["req_per_s"]) for x in h) / 1e3) for k in "uk"]]
table("hello-arm64.tsv", ["host", "runs", "req_per_s", "us", "user_us", "kernel_us", "kinstr_u", "kinstr_k"], rows)

# 6. us per call in process (b0.mjs, native classes, 100,000 warm calls, 8 paired rounds)
t = {}
for r in rd("times.tsv"):
    t.setdefault((r["run"], r["variant"], r["engine"], r["route"]), []).append(float(r["us_per_call"]))
rows = []
for run, v in dict.fromkeys((k[0], k[1]) for k in t):
    a, b = ([t[(run, v, e, r)] for r in R] for e in ("ep9", "node"))
    rows.append([run, name(v) if v != "base" else "no lane merged"] + ["%.2f" % median(x) for x in a + b]
                + ["%.2f" % median(p / q for p, q in zip(x, y)) for x, y in zip(a, b)])
table("times-arm64.tsv", ["run", "build"] + [e + "_" + r for e in ("ep9", "node", "ratio") for r in R], rows)

# 7. PMU counts per 1,000 instructions (arm64)
P = {}
for r in rd("pmu.tsv"):
    if r["count"].isdigit():
        P.setdefault((r["run"], name(r["variant"]), r["where"], r["route"], r["conns"], r["mode"]), {}).setdefault(r["event"], []).append(int(r["count"]))
rows = []
for k, e in P.items():
    if "instructions" in e:
        a = e["instructions"]
        f = lambda n, i: "%.1f" % (1000 * e[n][0] / a[i]) if n in e else "-"
        rows.append(list(k) + [f("cycles", 0), f("r23", 1), f("r24", 1), "%.2f" % (1000 * e["r10"][0] / a[0]), f("r03", 0)])
table("pmu-arm64.tsv", ["run", "build", "where", "route", "conns", "mode", "cycles", "stall_frontend", "stall_backend", "branch_miss", "l1d_refill"], rows)

# 8. the simple sum (JS in process + a hello server) against what was measured, and the x64 cases
I = {(r["name"], r["host"]): r for r in rd("inputs.tsv")}
num = lambda n, host: [float(I[(n, host)][r]) for r in R]
hus = {"arm64": 1e6 / hello, "x64": 1e6 / float(I[("n0-hello-rps", "x64")]["HR1"])}
nsir = {o: [1e3 * a / b for a, b in zip(num("b0-ep9-shim", o), num("shim-ir-ep9", "arm64"))] for o in hus}
rows = [["ns per instruction, B0 shim", o] + ["%.4f" % x for x in nsir[o]] for o in hus]
nodeus = {"arm64": [meas[("node", r)] for r in R], "x64": [1e6 / x for x in num("n0-node-rps", "x64")]}
for o in hus:
    s = [a + hus[o] for a in num("b0-node", o)]
    rows.append(["node: simple sum, us", o] + ["%.1f" % x for x in s])
    rows.append(["node: measured, us", o] + ["%.1f" % x for x in nodeus[o]])
    rows.append(["node: measured / sum", o] + ["%.2f" % (a / b) for a, b in zip(nodeus[o], s)])
for n, key in (("+E8+B1", ("hhr-s3", "hook")), ("+L1 L2 L3", ("hhn-ir1", None)), ("all", ("hhc-co1", None))):
    key = key if key[1] else (key[0], long(key[0], 1) if n == "all" else next(v for q, v in ir if q == key[0]))
    x = [ir[key]["srv." + r] for r in R]
    s = {o: [a * b / 1e3 + hus[o] for a, b in zip(x, nsir[o])] for o in hus}
    f = [meas[(n, r)] / a for r, a in zip(R, s["arm64"])]
    rows.append(["ep9 %s: simple sum, us" % n, "arm64"] + ["%.1f" % a for a in s["arm64"]])
    rows.append(["ep9 %s: measured / sum" % n, "arm64"] + ["%.2f" % a for a in f])
    rows.append(["ep9 %s: simple sum, us" % n, "x64"] + ["%.1f" % a for a in s["x64"]])
    rows.append(["ep9 %s: x node, sum holds" % n, "x64"] + ["%.2f" % (b / a) for a, b in zip(s["x64"], nodeus["x64"])])
    rows.append(["ep9 %s: x node, arm64 factor holds" % n, "x64"] + ["%.2f" % (b / a / c) for a, b, c in zip(s["x64"], nodeus["x64"], f)])
room = [(b - hus["x64"]) / a for a, b in zip(nsir["x64"], nodeus["x64"])]
rows.append(["kIr that fit (sum holds)", "x64"] + ["%.1f" % a for a in room])
for n, key in (("+E8+B1", "hhr-s3"), ("+L1 L2 L3", "hhn-ir1")):
    v = next(v for q, v in ir if q == key)
    rows.append(["ep9 %s: kIr / what fits" % n, "x64"] + ["%.2f" % (ir[(key, v)]["srv." + r] / 1e3 / a) for r, a in zip(R, room)])
table("simple-sum.tsv", ["what", "host"] + R, rows)

# 9. the B0 shim gap: time against instructions
rows = []
for o in ("x64", "arm64"):
    rows.append(["time, ep9 / node --jitless", o] + ["%.2f" % (a / b) for a, b in zip(num("b0-ep9-shim", o), num("b0-node-jitless-shim", o))])
rows.append(["instructions, ep9 / node --jitless", "arm64"] + ["%.2f" % (a / b) for a, b in zip(num("shim-ir-ep9", "arm64"), num("shim-ir-node-jitless", "arm64"))])
table("shim-gap.tsv", ["what", "host"] + R, rows)
