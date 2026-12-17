# The hono note: run tables, derived tables, patches and scripts

- These are the files behind [R42](../../42-hono-hot-note.md), lane HONO-HOT, 2026-12-17.
- **Every number here is provisional (no gate host).** No file here is a registered read. `data/inputs.tsv` quotes one (the B0 read of HTTP-B0-PREREG-3) and 2 smokes.
- Boxes: Linux arm64, Neoverse-N2, 16 cpus, shared with other jobs; valgrind 3.22.0; node 24.22.1. No x64 run.
- `SHA256SUMS` holds the sha256 of every other file here (`sha256sum -c SHA256SUMS` in this directory).
- Not here: the run logs, the callgrind files, the scratch branch. Symbol names have `#` for the at sign.

## Files

| File | Holds |
|---|---|
| `data/ir.tsv` | cachegrind: instructions of 2 run lengths and per request. Labels: `srv.HRn` = the server over sockets; `b0.native.HRn` = `b0.mjs`; `e.MODE.HRn.STEP` = a ladder step on ep9rt; `n.MODE...` = on `node --jitless`. MODE serve = the server path, native = the engine's own classes, lib = ep9's `fetch.js` text |
| `data/server.tsv` | `oha` + `perf stat`: one row for each round, route and server |
| `data/inproc.tsv` | `perf stat` in one process, 2 run lengths |
| `data/pmu.tsv` | raw Neoverse N2 events: r03 L1D refill, r10 branch miss, r23 front-end stall, r24 back-end stall. r01, r02, r05 and r17 read 0 on this VM: not usable |
| `data/times.tsv` | `b0.mjs`: us per call, 8 rounds in pairs, 100,000 warm calls |
| `data/checks.tsv` | the 5 check scripts and the answer texts against node, for each build |
| `data/counters.tsv`, `data/reductions.txt` | engine counters of the B0 loop (run hhe-pr2); the small scripts and unit costs (hhj-red3, hhj-red4, hhe-un1) |
| `data/areas.tsv`, `data/cg-hr1-base.tsv`, `data/cg-hr1-all.tsv` | callgrind by area (hhr-cg1, hhr-cg2) and by function for HR1 (hhn-cg1, hhn-cg2) |
| `data/inputs.tsv` | numbers of other runs that the sums of R42 section 5.2 use, each with its source |
| `derived/*.tsv` | made by `scripts/derive.py` from `data/` only: gains on the server path and the B0 loop, the 2 ladders, the server part, the race on arm64, PMU counts for each 1,000 instructions, times, the simple sums, the B0 shim gap |
| `patches/*.patch` | the prototypes. **Never merge them.** Trailing spaces are taken out, and in `privfast` one empty context line |
| `scripts/extract.py`, `cg-table.py`, `cg-areas.py` | made `data/` from the logs |
| `scripts/job.sh`, `cpu.sh`, `pmu.sh`, `ipc.sh`, `cg-delta.mjs` | the job of the runs `hhn-*` (the older jobs `hhr-*` and `hhc-*` are the same with fewer tasks). Copies: file names and folders inside them are those of the scratch branch, and the loopback address is written `localhost` |
| `scripts/lad.mjs`, `lib.mjs`, `client.mjs` | the ladder, ep9's `fetch.js` on any engine, the client of the server runs |
| `scripts/chk-fin.mjs`, `chk-hdr.mjs`, `fin2.mjs`, `hdr2.mjs`, `glob2.mjs` | the 5 check scripts: run each on node and on ep9rt, the output must be equal |

## Patches

Apply order for the first 3 levers: hook, undef, gdict, jstext, lset, copyok, finok.

| Lever | Patches | State |
|---|---|---|
| (needed by the ladder) | `hook` | gives the server's Request and Response steps to JS |
| L1 | `jstext`, `lset`, `copyok` | equal to node on all 5 check scripts; the `ep9_rt` tests pass |
| L2 | `finok` | equal to node; test262 0 new; 2 hit-count tests and the goldens of the new slot and method move |
| L3 | `undef`, `gdict` | equal to node; test262 0 new |
| L4 | `privfast` | form S-F; x86-64 not run |
| L5 | `iter` | wrong with 2 realms |
| L6 | `streq`, `stalit`, `hname` | only the check scripts |
| L7 | `bound` | only the check scripts |
| old, wrong | `copy` (L1), `finrs` (L2) | kept as the proof: they differ from node (`hdr2.mjs`, `fin2.mjs`; `finrs` has 2 new test262 failures) |

## Runs

Base "start" = c21723ae + serve 506bd084 + E8 20bd3734 + B1 1112ccd9.

| Run | Base | What |
|---|---|---|
| hhr-t1, hhr-t2, hhr-d1, hhr-d2, hhr-d4, hhr-d5 | c21723ae (d2: + E8) | the B0 ladder, node's sides, single levers on the B0 loop |
| hhr-s1, hhr-q5, hhr-k3, hhr-u2 | c21723ae + serve | the server ladder, L3 alone, the race |
| hhr-s3, hhr-c6, hhr-g3, hhr-k4, hhr-i3, hhr-j3, hhr-f3c, hhr-d6, hhr-l1, hhr-l2, hhr-k1, hhr-k2, hhr-q1 to hhr-q4 | start | single levers, all levers, the order of the levers |
| hhr-n1, hhr-n2 | start | the server ladder on `node --jitless` |
| hhr-u3, hhr-u4 | start | the race, first pass |
| hhr-w1 to hhr-w3 | c21723ae, then start | times in one process, first pass |
| hhr-cg1, hhr-cg2 | start | callgrind of the server |
| hhc-co1, hhc-co2, hhc-fo1, hhc-pf1 to hhc-pf3, hhc-chk1, hhc-chk2 | start | the corrected L1 and L2, L4 form S-F, the checks |
| hhc-ipc1, hhc-ipc2 | start | cycles in one process and in the server, the hello server |
| hhc-t262-b, hhc-t262-t, hhc-t262-2, hhc-vm-b, hhc-vm-t, hhc-rt-4, hhc-bt-fo | start | test262 and cargo tests: no levers; old prototypes; corrected ones |
| hhn-ir1, hhn-lad1 | start | L1 + L2 + L3 in one build; the ladder with 2 more HR5 steps |
| hhn-cg1, hhn-cg2, hhn-pmu1, hhn-pmu2 | start | HR1 by function; hardware counters |
| hhn-cpu1, hhn-cpu2, hhn-tm1 | start | the race (2 boxes) and the times, 3 builds |
| hhe-cg1, hhe-un1, hhe-pr2, hhj-red3, hhj-red4, hhj-lv-base, hhj-lv-e1 | c21723ae (hhj-lv-e1: + E1) | the B0 loop: instructions, unit costs, counters, small scripts |
