#!/usr/bin/env python3
"""extract.py <dir of the run logs> <out dir>: makes data/*.tsv of R42 from the logs of the VM queue.
The logs are not in the repo. One log = one run; its id is the first column of every table.
  ir.tsv      IR lines (cachegrind): instructions of 2 run lengths, and per call = (b - a) / (nb - na)
  server.tsv  CPU lines (oha, perf stat): one row per round, route and server
  inproc.tsv  IPC lines (perf stat): one row per round, route and run length
  pmu.tsv     PMU lines (perf stat, raw Neoverse N2 events), one row per event
  times.tsv   TM lines (b0.mjs): us per call, one row per round
  checks.tsv  CHK and TEXT lines: the check scripts and the answer texts against node
"""
import glob
import os
import re
import sys

src, out = sys.argv[1:3]


def rows(name, head):
    f = open(os.path.join(out, name), "w")
    f.write("\t".join(head) + "\n")
    return lambda *r: f.write("\t".join(str(x) for x in r) + "\n")


ir = rows("ir.tsv", ["run", "variant", "label", "calls_a", "ir_a", "calls_b", "ir_b", "ir_per_call"])
srv = rows("server.tsv", ["run", "variant", "round", "server", "route", "user_us", "sys_us", "requests", "req_per_s",
                          "instr_u_per_s", "instr_k_per_s", "cycles_u_per_s", "cycles_k_per_s"])
inp = rows("inproc.tsv", ["run", "variant", "round", "loop", "route", "calls", "instr_u", "cycles_u", "instr_k", "cycles_k", "task_ms"])
pmu = rows("pmu.tsv", ["run", "variant", "where", "route", "conns", "mode", "event", "count", "counted_percent"])
tm = rows("times.tsv", ["run", "variant", "round", "route", "engine", "calls", "us_per_call"])
chk = rows("checks.tsv", ["run", "variant", "check", "result"])

for path in sorted(glob.glob(os.path.join(src, "hh[jerchn]*-*.log"))):
    if path.endswith(".put.log"):
        continue
    run = os.path.basename(path)[:-4]
    if not re.match(r"hh[rcn]-", run):
        continue
    pairs, seen, ips = {}, {}, {}
    for line in open(path, errors="replace"):
        if m := re.match(r"IR (\S+) (\S+) (\d+) rc=(\d+) ir=(\d*)", line):
            if m[4] == "0" and m[5]:
                pairs.setdefault((m[1], m[2]), []).append((int(m[3]), int(m[5])))
        elif m := re.match(r"CPU (\S+) (\S+) (HR\d) user_us=(\S+) sys_us=(\S+) n=(\d+) rps=(\d+) status=(\S+) (.*)", line):
            k = (m[1], m[2], m[3])
            seen[k] = seen.get(k, 0) + 1
            e = {x[2]: int(x[1]) / int(x[3]) * 1e9 for x in re.finditer(r"(\d+),,([a-z]+:[uk]),(\d+)", m[9])}
            srv(run, m[1], seen[k], m[2], m[3], m[4], m[5], m[6], m[7], *(round(e.get(n, 0)) for n in
                ("instructions:u", "instructions:k", "cycles:u", "cycles:k")))
        elif m := re.match(r"IPC (\S+) (\S+)\.(HR\d) (\d+) (.*)", line):
            k = (m[1], m[2], m[3], m[4])
            ips[k] = ips.get(k, 0) + 1
            e = dict(x.split("=") for x in m[5].split())
            inp(run, m[1], ips[k], m[2], m[3], m[4], *(e.get(n, "") for n in
                ("instructions:u", "cycles:u", "instructions:k", "cycles:k", "task-clock")))
        elif m := re.match(r"PMU (\S+) (\S+) (HR\d) (\d+) ([uk]) (.*)", line):
            for x in re.finditer(r"(\S+?):[uk]=(\S+?)\((\S*?)\)", m[6]):
                pmu(run, m[1], m[2], m[3], m[4], m[5], x[1], x[2], x[3])
        elif m := re.match(r"PMUR (\S+) (\S+) (HR\d) (\d+) (\S+)", line):
            pmu(run, m[1], m[2], m[3], m[4], "-", "req_per_s", m[5], "")
        elif m := re.match(r"TM (\S+) (\d+) (HR\d) (\S+) b0 ns=(\d+) iters=(\d+)", line):
            tm(run, m[1], m[2], m[3], m[4], m[6], round(int(m[5]) / int(m[6]) / 1000, 3))
        elif m := re.match(r"CHK (\S+) (\S+) (\d+ lines.*)", line):
            chk(run, m[1], m[2], m[3].strip())
        elif m := re.match(r"TEXT (\S+) (HR\d) (\S+) (.*)", line):
            chk(run, m[1], "text." + m[2] + "." + m[3], m[4].strip())
    for (v, label), x in pairs.items():
        if len(x) == 2:
            (na, a), (nb, b) = sorted(x)
            ir(run, v, label, na, a, nb, b, round((b - a) / (nb - na), 1))

# The lines that other scripts of this folder do not parse again: copied as they are.
with open(os.path.join(out, "reductions.txt"), "w") as f:
    for run, pat in (("hhj-red3", "RED "), ("hhj-red4", "RED "), ("hhe-un1", "UNIT ")):
        for line in open(os.path.join(src, run + ".log"), errors="replace"):
            if line.startswith(pat):
                f.write(run + "\t" + line)
cnt = rows("counters.tsv", ["run", "route", "counter", "per_call"])
for run in ("hhe-pr2",):
    for line in open(os.path.join(src, run + ".log"), errors="replace"):
        if m := re.match(r"PROBE (HR\d)-native: per call: (.*)", line):
            for x in m[2].split():
                if x.count("=") == 1:
                    cnt(run, m[1], *x.split("="))
        elif m := re.match(r"PROBE (HR\d)-native\s+(-?[\d.]+)\tic-stats\t(load-global|load|store) hit=#.*\t(hit|miss|mega)$", line):
            cnt(run, m[1], "ic " + m[3] + " " + m[4], m[2])
