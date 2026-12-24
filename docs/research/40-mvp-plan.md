# R40: the MVP plan (the owner definition of 2026-12-16)

Date 2026-12-16. ep9 at `origin/m3/m17` = cce026f8. Read only: nothing was built or run, and no VM job ran. This is a plan. It is written once (owner rule of 2026-12-13: a plan is not reviewed).

**Marks.** M = read in the named line, file or row in this round (by the writer or by a scout). D = derived from M by the stated arithmetic or logic. G = guess, not checked. A mark in a table head or at a row end covers that column or row. **Every size, seat, aim date and forecast is G. An aim is no gate.** Every speed number is from a VM, a GitHub runner or the shared Mac: provisional, no gate host (M: P10:151-157).
**Sources.** The 5 scout reports of this round (scratch now; the repo copy goes to [`docs/research/artifacts/40-mvp/`](artifacts/40-mvp/README.md)): [SB] [`scout-bench.md`](artifacts/40-mvp/scout-bench.md) (the tracked benchmarks), [SH] [`scout-hono.md`](artifacts/40-mvp/scout-hono.md) (hono readiness), [ST] [`scout-http.md`](artifacts/40-mvp/scout-http.md) (the HTTP server and the method), [SA] [`scout-aotjit.md`](artifacts/40-mvp/scout-aotjit.md) (basic AOT + JIT), [SR] [`scout-road.md`](artifacts/40-mvp/scout-road.md) (roadmap impact). R35, R37, R39 = `docs/research/35-*.md`, `37-*.md`, `39-*.md` at cce026f8. This plan amends R37 section 6 (seats) and R39 section 6 (the ARCH tickets). It changes no line of P09.
**Short names.** DL n = line n of `docs/decisions-log.md` at cce026f8; a DL row is also named by its id. Pnn = `docs/plan/nn-*.md`. Hnn = `docs/adr/Hnn-*.md`. OL n = entry M6-ORCH-n of the orchestrator log (scratch). T1D = `docs/plan/notes/t1-s4-design.md`. A1D = `docs/plan/notes/a1-design.md`. hono file:line = hono 5.0.3 `dist/` (npm tarball, shasum c183433d, M: [SH] section 1).

**Labels (once).**
- T0 = the bytecode interpreter; it runs every ep9 number of today. T1 = the baseline tier (H38). A1 = bytecode units and the code cache. A3 = baseline-AOT (native units).
- **Score ratio** = ep9 score / comparator score; above 1.00 = ep9 is faster. **Need xN** = the factor that ep9 must gain on one row to tie. (The scouts use time ratios; this plan turns them over, D.)
- **MVP build** = the release `ep9` binary with default features (the `jit` preset) and T1 on (section 1, MD-5). **MVP head** = the one head that the MVP read reads (tag `mvp-rc<n>`).
- New id sets: MVP-1 to MVP-4 (the done lines), MD-1 to MD-14 (the decisions here), W1-n to W4-n (work items of line n), F1 to F8 (server fast paths), HR1 to HR5 (HTTP routes), CP-0 to CP-3 (checkpoints), OM-1 to OM-7 (owner items), MR-1 to MR-10 (risks).
- Class H0, E, C = the merge classes of FWD-MERGE (M: DL 7029). GR-n = a gate read after a merged speed head. M3H = the head of the M3 exit read.

**The owner's words (M: OL 3183, verbatim):** "the MVP level: - Faster than node --jitless in all kinds of major benchmark we are tracking - Not necessary to have all kinds of Node ports; be able to run hono, do some kinds of basic AOT optimization/JIT optimization, faster than node in http benchmark".

## 0. The answer in one screen

```text
 LINE (owner words)           TODAY                                     DONE LINE (number; how it is read)                          AIM (G)
 ---------------------------  ----------------------------------------  ----------------------------------------------------------  ----------------
 MVP-1 faster than            Octane-7 1.17, V8 v7 (7 kernels) 1.17,    each of 5 tracked suites: score ratio > 1.00, the whole     4 suites: 01-26
   node --jitless in every    TS 1.04-1.06 (M, x64)                     interval, MVP build, on ep9-x64 AND ep9-arm64, against      JetStream: 03-26
   tracked benchmark          JetStream list 0.614: 25 of 34 rows       node 24.22.1 --jitless = 10 cells. The table of all rows
                              slower (M, D). URL loop about 0.87        is printed beside (not a line).
                              (x64, G). RegExp kernel 0.19 (M, stale)
 MVP-2 hono runs              no Request, Response, Headers; no socket  HONO-SET (>= 60 programs) gives node's output in 4 configs;  01-12  [the count is no condition: row MVP-1216-A1]
                              (M)                                       routes HR1-HR5 + 20 more over HTTP byte-equal to node
 MVP-3 basic AOT + JIT        no binary runs T1 code; no binary opens   T1 on in `ep9 run`: forced-tier test262 equal; T1 on / off  02-02
                              a unit (M)                                > 1.00 on Octane-7. Units: `compiles 0` for the app chunks;
                                                                        start to first response with units < without
 MVP-4 hono req/s above node  no server, no load tool, no number (M)    HR1-HR5 x 2 cpuset rows x 2 VMs = 20 cells: ep9 / node      02-09
                                                                        req/s > 1.00, the whole interval, 10 paired rounds, oha
```

**The MVP date: 2027-03-26 (aim, G).** MVP-2, MVP-3, MVP-4 and 4 of the 5 suites of MVP-1 have the aim 2027-02-09. The last cell is the JetStream list.

```text
 THE CRITICAL PATH (aims, G)
 M3 gate   12-22 last class E/C slot -> 12-29 tag M3H -> 01-06 the M3 exit read row      (fixed; it opens "class E ON" and "T1 ON")
 T0 levers    +-> 01-08 eval lazy ON -> 01-12 RX switch -> 01-15 E8 -> 01-19 CP-1: the first table of all rows on both VMs
 T1        12-18 #98 + #110 -> PRODUCER PR (12-25 or 01-05) -> CALL car -> S6 inline ICs (01-15 .. 02-05) -> 02-16 CP-2: JetStream with T1
 HTTP      12-17 reactor, fetch classes, ep9_http, bench kit -> 12-25 CP-0 (B0 + N0) -> 01-12 hono over HTTP -> 01-15 first req/s read (T0)
              +-> the S6 join `ep9 run` (01-05 or 01-12) -> T1 on the request path -> 02-09 the MVP-4 read
 THE END   02-16 CP-2 -> lever sets, T1 for async code, the RX2 reserve -> 03-16 CP-3 -> 03-26 the MVP read (one head, one row)
```

**The weakest link is the JetStream list (MVP-1).** It needs x1.63 on the list (D: 1 / 0.614). All 74 sized levers of R35 give about x1.37 (G, M: R37:404). The rest must come from T1: about x1.4 on each of the 23 rows that run mostly JS (D from G, section 4.2). T1 has no measured gain today (M: [SA] 1.3). The forecast for 03-26 is 0.85 to 1.02 (G): the line is inside the band, not at its middle. CP-1 and CP-2 replace this guess with numbers. Second link: the M3 exit read. One fuzz crash moves eval lazy, the RX switch and T1 ON by weeks (M: R37 section 4). Third link: read slots (2 a slot day, Tue + Fri).

| Checkpoint | Aim (G) | What is read | What it decides |
|---|---|---|---|
| CP-0 | 12-25 | B0 (ep9's JS cost of one hono request, T0) and N0 (node's req/s on both VMs) | is MVP-4 near (the plan as written) or far (the JS levers of 3.5 go first) |
| CP-1 | 01-19 | the first table of all rows on both VMs with 7 JetStream repetitions, after eval lazy, the RX switch and E8; the first T1 share report | the JetStream forecast from measured numbers; W1-16 yes or no |
| CP-2 | 02-16 | JetStream with T1 (the CALL car, the first S6 head); the T1 factor on the 23 JS rows | the 03-26 aim holds, or a statement to the owner (OM-7); W1-17 yes or no |
| CP-3 | 03-16 | the same table with S6 complete and the lever sets | the MVP read on 03-26, or a new aim in a statement |

**What changes now.**
1. A new HTTP lane starts on 12-17 with 3 seats: the M4 seat (reactor, then the join), the ARCH seat (fetch classes, bridge, serve) and the lane L9 seat on loan (the new crate `ep9_http`) (section 5).
2. The M4 seat changes its order: the tokio reactor and the S6 join (`ep9 run`) come before the S5 hooks. Without the join no runtime binary can run T1 code (M: T1D:429, row O-8).
3. One lane L3 seat writes the T1 PRODUCER PR now. It is in no car list, and without it no binary runs T1 code (M: [SA] 2.2).
4. MVP-1 is read by suite. The orchestrator reading was "every workload". The reason and the owner's strike are in MD-1 and OM-1.
5. By 12-21: ep9's JS cost of one hono request (B0). By 12-25: the bench kit with node's numbers on both VMs (N0). These 2 numbers say if MVP-4 is near or far (CP-0).
6. Paused: the S5 hooks with no MVP user, the other Node ports, the M4 exit items 3 to 6, tickets A-5 and A-6, A3-thin. The M4 exit aim moves to 2027-05 (G; OM-5).

## 1. The decisions

Each decision has a default. The owner can strike a default with one word. Only the rows in section 8.2 are real owner choices.

| ID | Decision (the default) | Reason | Mark |
|---|---|---|---|
| MD-1 | **MVP-1 is read by suite.** Each tracked suite must have a score ratio above 1.00 with its whole interval. The table of all workloads (49 rows + 3) is printed at every read with the count of slower rows. That table is not a done line; a per-row no-fall rule applies to it (section 4.4) | The owner's words are "all kinds of major benchmark". Each suite has its own score (JetStream: the list geomean). The every-workload rule has no date: 25 rows are slower, 2 need x11, 11 have no known cause, and with all 74 R35 levers 22 of the 25 stay slower (M, D, G: [SB] section 0, 4, 5) | D |
| MD-2 | **The tracked suites are 5:** (a) Octane-7, (b) the V8 Benchmark Suite v7 with all 8 kernels (the 7 gate kernels + RegExp), (c) the TS workload, (d) the JetStream 3 M2 list (34 workloads), (e) the URL loop S-B. Printed beside, not a line: start-up `-e 0`, TL-138, the jitless build, the rows of the 5 suites | They are the suites with a node `--jitless` column in the plan and on the owner data page (M: [SB] section 1). Not in: the JetStream M7 list (29 more rows, no ep9 number; 4 use WebAssembly, which node `--jitless` does not have), BENCH-SET (no node column), HINT-SET, TYPED-KERNELS, SHORT-RUN (other comparators by design) (M: [SB] section 1, 5) | M, D |
| MD-3 | **Comparators.** MVP-1: node 24.22.1 `--jitless` (V8 13.6.233.17). MVP-4: node 24.22.1 with default flags and `NODE_ENV=production`, `@hono/node-server` 2.1.13 with default options, hono 5.0.3 on both sides. Printed beside: d8 13.8.258.54 `--jitless` (TL-138) and the newest node 26 LTS | node 24.22.1 is the one reference node of the repo and is on both VMs (M: DL 7056 M4-PINS; [ST] 4.1). RM-4 and RM-5 stay: no gate comparator moves, and TL-138 is not a gate (M: R37:40-41). The MVP lines are new lines, not P09 gate lines | M, D |
| MD-4 | **Hosts and the read form.** Every MVP cell is read on ep9-x64 (32 Zen 5 cores) and ep9-arm64 (16 Cobalt 100 cores), one timed job alone on its VM. Counts: 31 paired rounds for a kernel (the box protocol), 7 repetitions for JetStream, 10 paired rounds for an HTTP cell, N = 20 for a start time. Pass = the whole order-statistic interval on the pass side (the P10 verdict). One MVP head, one prereg row before the data, one read row MVP-READ. The word is "MVP-n MET (VM, provisional)" | The owner rule puts heavy runs on the VMs, never on the Mac (memory rule). P10 calls a VM read provisional; the MVP lines are owner lines, so no P09 gate word changes (RD-12, M: DL 6962). The Mac gate window is not used | D |
| MD-5 | **The MVP build** is the release `ep9` binary with default features. T1 is on by the flag of the producer PR until the M5a read row, and by default after it. The jitless build is printed beside and is not a done line | FWD-MAIN item (5) allows "hooks by a flag only" before the M5a read row (M: DL 7028). The owner puts "JIT optimization" in the MVP and names node `--jitless` as the bar. If the jitless build had to pass too, only A3 native units could add speed to it (M: [SA] 5.1); that is M8 scope | D |
| MD-6 | **"Basic JIT" = T1 (H38):** the producer, the CALL car, the S6 inline ICs (named load, int32 paths). A resume entry for async and generator functions is built only if the T1 share report shows the need (W1-16). No T2 | T1 is the built path (S1-S4a merged; #98 and #110 in the 12-18 batch, M: [SA] 1.1). T1 refuses async functions today, and hono's `compose` is an async function (M: `crates/ep9_vm/src/native.rs:670-673`; hono `compose.js:7`) | M, D |
| MD-7 | **"Basic AOT" = A1 bytecode units** of the app and its packages: a Rolldown build with the TC-5 plugin, `ep9c build --bytecode`, then `ep9 run --unit-dir`. Not in the MVP: native units (A3), the startup snapshot (C1-b), type hints | It is the known basic class (Hermes `.hbc`, bun `--bytecode`; M: [SA] section 4). `ep9c` and the code cache are merged; the plugin is in flight (M: OL 3181). It gives start time only: 0 req/s and about 0 on MVP-1 (D: [SA] section 5). The plan says this in plain words so that no one expects a speed-up from it | M, D |
| MD-8 | **hono runs on ep9's own server (path A).** One app file for both sides; only the serve line differs: node uses `serve({ fetch: app.fetch, port })` of `@hono/node-server`, ep9 uses `export default app`. ep9 does not run `@hono/node-server` in the MVP | The owner: "Not necessary to have all kinds of Node ports". `@hono/node-server` on ep9 needs `node:http`, `node:stream`, Buffer and full streams = the M6 scope, months (G, M: [SH] section 6). hono on Bun, Deno and Workers runs the same way | D |
| MD-9 | **The server is own HTTP/1.1 code on `httparse` 1.10.1 in a new crate `ep9_http`, on a tokio current-thread reactor in `ep9_rt`.** No `node:http`, no streams, no TLS, no HTTP/2, no upgrade. Fall-back: hyper 1.x, if `ep9_http` does not pass its vector and fuzz bar by 01-08 | Flat header slices map to lazy JS headers with 0 allocations; this is Deno's direction, and Deno and Bun serve hono at about 1.9 times node (M: [ST] 2.2, section 3). tokio is the plan's loop crate (M: P07:18; H40 Decision row 2). P07:22 (hyper for `node:http` in M6) does not change | M, D |
| MD-10 | **The MVP API:** a default export with a `fetch` function is served by `ep9 run` (port from `--port`, else `PORT`, else 3000); `Ep9.serve({ fetch, port, hostname })` returns `{ port, hostname, stop() }`. Both are MVP API, not stable | hono apps already export `fetch`. N1: no stable embedding API (M: H40 Context) | D |
| MD-11 | **The HTTP method** is section 3.7: loopback on one VM, oha 1.17.0, keep-alive, no pipelining, 100 connections, a 1-core server row and a 4-core server row, routes HR1 to HR5 | The public hono numbers use localhost and bombardier; oha has an exact pin and JSON output; 2 cpuset rows answer "you starved V8" and "ep9 had more threads" (M, D: [ST] section 4) | M, D |
| MD-12 | **The runtime entry is `ep9 run` by the S6 join.** Until the join, hono and the server run on `ep9rt` in T0. Fall-back: if the join has no read slot by 01-19, a host binary outside the root workspace links `ep9_rt` and `ep9_tier` (an H40 row; deleted at the join) | `ep9_rt` reads no mode name and has no `ep9_tier` edge (H40 rule 6; rt-guards DEPS). The caller builds the `ExecOptions` (M: T1D:333-334). One product binary is the plan's form (M: `crates/ep9_rt/README.md` stage 6) | M, D |
| MD-13 | **Read order when a slot is short:** (1) the M3 exit forms, (2) eval lazy, (3) the RX switch, (4) the join, (5) the T1 cars, (6) E8, (7) A-3, (8) lever sets. A lever set may hold up to 8 levers with one amend row and one read | The first 3 are fixed by R37. The join opens MVP-3 and MVP-4. 8 levers in one set is the W8-LEVERS-BATCH precedent (M: DL 7091 via R37 lanes.md section 1) | D |
| MD-14 | **No softer word.** "MVP MET" is written only when all 4 lines are met at one head. A line that is not met reads OPEN with its number. If the JetStream forecast is below 1.00 at CP-2 or CP-3, the owner gets a statement with a default (OM-7); no line changes without the owner's words | DL lines 5-6; RD-12 | D |

## 2. The gap table for each done line

State is M unless marked. Size is in agent-days (G). Seats are those of section 5. "Slot" = a Tue or Fri batch slot of FWD-MERGE.

### 2.1 MVP-1: every tracked suite above node `--jitless`

| Suite | State on x64 (score ratio) | State on arm64 | Gap |
|---|---|---|---|
| (a) Octane-7 | 1.171 jit / 1.193 jitless (D: DL 7099). 7 of 7 kernels above 1.00 by the median; Octane raytrace jit is a tie: 1.004 [0.998-1.012] (M: GR10, [SB] 2.2) | Mac 12-03: 1.18 to 1.85 by kernel (D). No Linux arm64 read (M) | a Linux arm64 read; a margin on raytrace (T1) |
| (b) V8 v7, 8 kernels | 7-kernel geomean 1.167 / 1.161 (D: 1 / 0.857, 1 / 0.861 of [SB] 2.2, the GR-10 cells). RegExp kernel: 0.194 on the Mac at 2026-11-02, before RX1: stale (M: DL 4004). With that cell the 8-kernel geomean is about 0.93 (G: it mixes hosts and dates) | 7-kernel 1.379 (Mac, M) | the RX switch, then a RegExp read on both VMs. The suite passes if RegExp is above about 0.34 (D) |
| (c) TS workload | 1.0375 [1.0315-1.0452] and 1.0583 jit; 1.077 and 1.082 jitless (M: DL 7124) | Mac: 2.20 s against the 2.8 s line (M) | a Linux arm64 read |
| (d) JetStream M2 list | **0.614** jit / 0.620 jitless at m17-p7, 3 repetitions; 25 of 34 rows slower (M: DL 7099; D: [SB] 2.1) | 0.565 on 2026-12-01, before PR #66 (M); now about 0.70 (G) | **x1.63 on x64, about x1.43 on arm64** (D, G) = section 4 |
| (e) URL loop S-B | the line at fcac3a08: 1 / 1.4803 = 0.676 (M: URL-SPEED-READ-2). A-2 merged after it; the line is now about 1 / 1.146 = 0.87 (G: [SB] 2.3) | 1 / 1.1826 = 0.846 (M); now about 1.08 (G) | x1.15 on x64 (G): A-3, E8, route ARCH-INTERACT-I |

| Item | Work | Size (G) | Seat | Order and date (aim, G) |
|---|---|---|---|---|
| W1-1 | **The MVP-1 read kit:** one job that reads the 5 suites on one VM, MVP build + jitless build + node `--jitless` (+ d8 13.8), JetStream with 7 repetitions and a min-max interval for each row, the count of slower rows, the per-row compare with the last read. Row MVP1-PREREG | 3 | L2 writes and runs | kit 12-23 (dry run, 3 repetitions); first full read = CP-1, 01-16 .. 01-19 |
| W1-2 | Step 0a read; the step 0b note. Add to 0b: for each of the 34 rows the time share of T0 handlers and IC paths (what T1 can reach) against built-ins, GC, compile and RegExp | in flight | L2, lane L1 | 0a 12-17; 0b 12-19 |
| W1-3 | A1 EVAL-LAZY: the PR after the prototype read; class E, alone | in flight (10-16) | L1-A | read 12-17; slot 01-08 (after the M3 exit read row) |
| W1-4 | UNICODE18-MOVE, then the RX switch (class E, alone) + the RegExp kernel read on both VMs | in flight | L9 | 01-08; 01-12 |
| W1-5 | E8 PRIVATE-NAME-IC. It is also on hono's request path (section 3.5) | 3-5 | L1-B | 01-15 |
| W1-6 | Batch 1 (B1, B2; D2 after the 0a read); F5 GC-PHASE-STATS | in flight | L1-A (lent), L1-B | 12-22 if a read is free, else 01-12 |
| W1-7 | **The T1 PRODUCER PR** "T1 by flag": `ep9_tier::exec_options`, the TierHooks table, `on_hot` = request, translate, `finalize_jit`, publish; the `ep9_cli` edge (dep-guards check 29 changes; route MC-w72-1 is due); the plain T1 flag and `--force-tier=baseline`; the test262 dirs under the forced tier; the share report. Default OFF, R-C 0 | 3-5 | L3-b | READY by 12-23 for the 12-25 H0 slot; else 01-05 |
| W1-8 | The T1 CALL car (class C, GUARD form) | in flight | L3-a | 12-22 read 2, else the T1 slot of 01-05 |
| W1-9 | T1 S6: inline named-load IC on the data register, int32 paths (class C, 2 to 3 heads, one in flight at a time) | 7-10 | L3-a | 01-15 .. 02-05 |
| W1-10 | The T1 share report on the 34 + 15 rows and on HR1-HR5: T1 time share and T1 on / off for each row | 1 (with W1-7) | L3-b | first numbers 01-12 .. 01-19 (CP-1) |
| W1-11 | A2 PREPARSE part 1 (design note, then class E); the A8 measure (build only on the owner's yes, OW-3 of R37) | 5-8; 1 | L1-A | after 01-15; merge about 02-05 |
| W1-12 | **MVP lever sets**, each up to 8 levers, by group: D-set (JSON: D1, D4, D5, D6-D9), B-set (promise: B3, B4, B6, B8, F10), C-set (RegExp after the switch: C1, C10, C5, C2, C3, C6), A-set (A4, A5, A6, A7), E-set (from the 0b note: E1, E3, E10 and the new ones) | 8-15 a set | L1-B, L9 after the switch, L1-A after A2 | D-set 01-22; B-set 01-26; C-set 02-02; A-set 02-05; E-set 02-09 .. 03-05 |
| W1-13 | A-3 HH-10 (form B-1) and route ARCH-INTERACT-I for the URL loop | in flight (close-out done, M: OL 3182) | orchestrator records; ARCH | first free class E slot after the M3 exit read row: 01-19 |
| W1-14 | A fresh arm64 table: JetStream rows and the 15 rows on ep9-arm64 (3 repetitions, information) | with W1-1 | L2 | 12-23 |
| W1-15 | Lazy compile for scripts (OW-15 of R37): its class E read prints Babylon, cdjs, mobx-startup eager against lazy | R37 size | L1-A | after W1-3 is merged |
| W1-16 | Conditional: a T1 resume entry for async and generator functions. Trigger: the share report shows that refused functions hold 25% or more (G) of JS time on doxbee-async or on HR4, HR5 | design 3; build 8-12 | L3-b | decide at CP-1 (01-19); build to 02-12 |
| W1-17 | Reserve: RX2 (RegExp to native code, M5 scope) for the RegExp rows. Sized after the RX switch read | not sized | L9 | decide at CP-2 (02-16) |

### 2.2 MVP-2: hono runs

State (M: [SH] section 3, 5): the engine is not the block (private fields, `??=`, RegExp forms, async: no failure in the test262 expectation lists for them). ESM, `node_modules` and `exports` resolution are built. Missing: `Request`, `Response`, `Headers`, a body object, `performance`, `global`, any socket. hono 5.0.3 was never run on ep9 (D).

| Item | Work | Size (G) | Seat | Date (aim, G) |
|---|---|---|---|---|
| W2-1 | **The fetch classes** in `crates/ep9_rt/src/web/fetch/` + `lib/fetch.js`: `Headers`, `Request`, `Response`, the body handle, `text()`, `json()`, `arrayBuffer()` (the list of section 3.3). `blob()`, `formData()` and stream reads throw a clear "not in the MVP" error | 8-10 | ARCH | first cut 12-24 (in-process); done 01-05 |
| W2-2 | Small globals: `performance.now`, `global`, `atob`, `btoa` | 2 | ARCH | 12-24 |
| W2-3 | **HONO-SET:** at least 60 [2026-12-17: no condition, row MVP-1216-A1] e2e twin programs (the `.out` form of `ep9_rt`: expected output from node 24.22.1): the 3 routers, params, query, headers, JSON, bodies, HEAD, 404, errors, middleware order, `cors`, `secure-headers`, `pretty-json`, `logger`, `timing`, `timeout`. Pin file `third_party/npm-pins.txt` | 4 | ARCH, then L1-B | first 20 programs 12-23; all 01-08 |
| W2-4 | hono over HTTP: the bench app (HR1-HR5 + 20 routes) answers on `ep9rt` with status, body bytes and Content-Type equal to node (`curl -si`) | with W4-4 | ARCH | 01-12 |

Done line: HONO-SET passes 100% in release and debug, jit and jitless, plain and with GC stress, on linux-x64 and linux-arm64, and W2-4 holds. [2026-12-17, row MVP-1216-A1, the owner's words: "No, a subset of hono App can run in optimized path is fine for MVP". So the done line is now: the subset app of W2-4 (HR1-HR5 + the 20 routes) gives node's answers, and counters show that its routes take the optimized path. The count of 60 programs is no condition; HONO-SET stays as a regression set.] Not in MVP-2 (a ledger file `docs/plan/notes/mvp-fetch-gaps.md` names each): `crypto` (etag, basic-auth, jwt, signed cookies, request-id), streams (streaming, SSE, jsx streaming, compress), `FormData`, `Blob`, `File`, `AbortController`, `AsyncLocalStorage`, the `fetch()` client, `caches`, WebSocket, TS source files (the app is built to JS by Rolldown).

### 2.3 MVP-3: basic AOT + JIT on in the MVP build

State (M: [SA] section 1, 3): `ep9_baseline` is empty on the line; PR #98 (the translator) and #110 are open for the 12-18 batch; the producer is not written; `ep9` has no `--force-tier` and no `--unit`; "No binary opens a cache yet"; `ep9rt` builds its isolate with `ExecOptions::default()`, which has `tier: TierSeat::NONE` (M: `crates/ep9_rt/src/options.rs:38`; `crates/ep9_vm/src/exec.rs:142`).

| Item | Work | Size (G) | Seat | Date (aim, G) |
|---|---|---|---|---|
| W3-1 | = W1-7 the producer, W1-8 the CALL car, W1-9 S6 | above | L3 | above |
| W3-2 | **The S6 join:** `ep9_rt` (with `ep9_url`, `ep9_http`) becomes a root member; `ep9 run <file>`; `RuntimeOptions.exec` comes from `ep9_tier::exec_options`; the lock merge; rt-guards LOCK and EXCLUDE end. Class by the R-C job; planned as class E (1 read) | 5-7 | M4 seat | READY 01-04; read 2 of 01-05 if the CALL car took 12-22, else read 2 of 01-12 |
| W3-3 | PR-C (`ep9 --unit`, `--load-stats`), PR-C2 (isolate first; class E), then `ep9 run --unit-dir` (the run half of A-4) | 2 + 0.5 + 2 | ARCH | PR-C 01-15; PR-C2 read 01-19 or 01-22; `--unit-dir` 01-26 |
| W3-4 | A-4 build half: the Rolldown plugin `tools/rolldown-plugin-ep9/` + `units.json` | in flight | ARCH | 12-19 |
| W3-5 | The forced-tier test262 read at the MVP head; a tier-differential fuzz run in the month-18 end window (the 1,000 CPU-h line stays the M5 exit line) | 1 + VM hours | L2 | from 01-29 |

Done line. JIT: (1) the test262 pass set under `--force-tier=baseline` equals the jitless build's on linux-x64 and linux-arm64 (the M5 exit 2 form); (2) Octane-7 geomean, T1 on / T1 off, above 1.00 with the whole interval on both VMs (the value is reported; aim 1.3 or more, G); (3) the month-end tier-differential run has 0 open mismatches. AOT: for the bench app built by Rolldown, (4) `--load-stats` prints `compiles 0` for the chunk files and each unit by outcome `load`, the program output is equal with and without units, and a changed chunk gives 1 warning line; (5) the time from process start to the first 200 on HR1, N = 20, with units below without units, the whole interval, both VMs. Default ON for T1 stays behind the M5a read row (aim 01-23 .. 02-20, G; M: R37:263).

### 2.4 MVP-4: hono req/s above node

State (M: [ST] section 1; [SR] section 4): no socket code in any crate; no load tool on the VMs; no item, route or plan row names hono speed or an HTTP benchmark. Public numbers, other hosts: one node process serves hono "ping" at 143,860 req/s = 6.95 us a request; Bun 3.68 us, Deno 3.70 us on the same host (M, D: [ST] section 3).

| Item | Work | Size (G) | Seat | Date (aim, G) |
|---|---|---|---|---|
| W4-0 | **B0:** the 5 hono cases in-process (`await app.fetch(req)`), us for each call, on node, node `--jitless` and `ep9rt` (T0). First with a JS shim of the 3 classes (B0-shim), again with the native classes | 2 + 1 | L1-B | B0-shim 12-21; CP-0 12-25; native 12-29 |
| W4-1 | **N0: the bench kit** `tools/bench/http/` (the app file, the run script, the summary, the pins) and node's numbers: HR1-HR5, 2 cpuset rows, both VMs, an A/A run, the client headroom check against a small Rust hello server | 4 | L1-B writes, L2 runs | kit and headroom check 12-23; node numbers 12-24 .. 12-25 |
| W4-2 | **The reactor:** tokio current-thread in `loop_/reactor.rs`, made at the first listen; TCP accept, read, write; the dependency row RT-NET-DEPS (section 3.6) | 5 | M4 seat | merged by the 12-25 slot |
| W4-3 | **`ep9_http`:** the HTTP/1.1 state machine with no IO (section 3.2), the test vectors, the cargo-fuzz target | 8-10 | L9 seat (on loan) | parser 12-25; done 01-05 (the hyper fall-back date is 01-08) |
| W4-4 | **The bridge and the serve API:** the request turn, fast paths F1 to F8, `Ep9.serve`, the default-export rule | 9-11 | ARCH (the M4 seat helps on the Rust side) | 01-12 |
| W4-5 | **H1, the first req/s read** (T0, `ep9rt`), with a profile of each route | 1 + VM hours | L2 | 01-15 |
| W4-6 | Tuning rounds from the profiles; T1 on the request path after the join (W3-2); the levers E8, B1, B2, the D-set and W1-16 as they merge | 8-12 | ARCH, M4 seat | 01-15 .. 02-05 |
| W4-7 | Row HTTP-PREREG, then the MVP-4 read | VM hours | L2 | 02-09 |

Done line: section 3.7.

## 3. The HTTP server architecture

### 3.1 Where it lives

```text
 crates/ep9_http   NEW. Own workspace, as ep9_url. #![forbid(unsafe_code)]. 1 dependency: httparse (exact pin). No socket, no JS, no tokio.
                   bytes in -> events out:  Conn::feed(&[u8]) -> Head { method, target, version, headers as ranges } | NeedMore | Reject(400|413|431|505)
                   body: none | Content-Length(n) | chunked.   Out: write_head(status, headers, length, date line) into a Vec<u8>
 crates/ep9_rt
   loop_/reactor.rs   ParkReactor today. NEW: the tokio reactor, made at the FIRST listen (the one file that H40-Q5 names)
   net/        NEW    listener + connections on the reactor: readable -> try_read -> ep9_http -> a request id into the ready queue;
                      an out buffer for each connection + try_write. No ep9_vm type here (the LOOP guard form)
   web/fetch/  NEW    headers.rs, request.rs, response.rs + lib/fetch.js (the lib/url.js form: JS classes on host functions)
   serve.rs    NEW    Ep9.serve, the default-export rule, the request turn, the response fast path; request slots in a slab (Shared)
 crates/ep9_cli       after the join (W3-2):  ep9 run app.js [--port N] [the T1 flag] [--unit-dir D]
 tools/bench/http/    NEW. The bench kit (W4-1).      crates/ep9_http/fuzz/   NEW. The cargo-fuzz target.
```

- `node:http`, `node:net`, `node:stream` stay known ids with no body (M: `crates/ep9_rt/src/node/mod.rs:419-428`). They stay M6 (P07:22).
- The fetch classes are the first cut of the M6 classes, not a throw-away: the same files grow to the WPT line of M6 exit 2.

### 3.2 `ep9_http`: the HTTP/1.1 scope

| In | Out of the MVP |
|---|---|
| HTTP/1.1 keep-alive; pipelined requests in one buffer, answered in order; `Connection: close`; HTTP/1.0 = answer and close | TLS, HTTP/2, upgrade and WebSocket, `Expect: 100-continue` beyond a plain `100 Continue` line, trailers |
| Request bodies with Content-Length or chunked | response streaming; a chunked response body |
| Limits: the header block at most 16 KiB, at most 100 headers, a body cap (default 1 MiB, an option), a header read timer and an idle timer (the loop's own timer heap) | multi-process listen (`SO_REUSEPORT`), worker threads |
| Refusals (request smuggling): both Content-Length and Transfer-Encoding; 2 different Content-Length values; a bad chunk size; a line fold; a space before the colon. Each gives 400 and a close | |

Tests: the request vectors of llhttp and of node's parser tests, ported as data files; 1 cargo-fuzz target (`feed` with split points; no panic, no accept of a refused form). The fuzz run goes in a month-end window on a VM (owner rule: fuzz only at the month end): month 17 on ep9-arm64 if the target is ready, else month 18.

### 3.3 The API that hono uses (M: [SH] 2.1; hono `hono-base.js:140-175`, `context.js`, `request.js`)

| Class | Needed by hono core | Not in the MVP |
|---|---|---|
| `Request` | `method`, `url` (always read), `headers` (`get`, `forEach`), `text()`, `json()`, `arrayBuffer()`, `bodyUsed`, `clone()`, the constructor (`app.request`, tests), `body` as an opaque handle | `blob()`, `formData()`, `signal`, a readable `body` stream |
| `Response` | the constructor with a body of `null`, a string, an `ArrayBuffer`, a typed array or another response's body handle, and an init of `{ status, headers }` or a Response; `status`, `ok`, `headers`, `body`, `bodyUsed`, `text()`, `json()`, `arrayBuffer()`; the default `text/plain;charset=UTF-8` for a string | `blob()`, `formData()`, `Response.redirect`, `Response.error`, a stream body |
| `Headers` | the constructor from nothing, a Headers, a record or pairs; `get`, `set`, `append`, `delete`, `has`, `entries`, `keys`, `values`, the iterator, `forEach`, `getSetCookie` | the guard modes that only `fetch()` needs |

### 3.4 One request, one turn

```text
 POLL phase (the JS thread; no other thread)
   socket readable -> try_read into the connection buffer -> ep9_http: Head (ranges into the buffer; 0 allocations)
   a body with Content-Length <= the cap: wait until all of it is in the buffer (F7)
   request slot from a pool: { connection, method index, target, header ranges, body range }      -> id
 ONE TURN (turn.rs: the callback, then the drain; H40 Decision row 3)
   Rust -> JS, 1 call:   K.serve.dispatch(id, method index, url string)                            (F2, F6)
        JS:  req = new Request(...)    method and url are fields; headers and body are host calls on the id, on first use (F1)
             res = fetch(req)          hono: getPath, router.match, new Context, the handler
             res is a Response  -> JS -> Rust, 1 call:  n.respond(id, status, body, header list)   (F3)
             res is a promise   -> it goes back to Rust
   the drain (the nextTick list, the microtask checkpoint): the 1 checkpoint call site stays in turn.rs (H40 rule 1)
   after the drain: the promise is fulfilled -> respond in this turn (F4); pending -> then-callbacks; rejected -> 500
 WRITE  the status line from a table, the headers, Content-Length, the Date line of this second (F5), the body bytes
        -> the out buffer -> 1 try_write; N pipelined answers -> 1 write (F8). A short write: keep the rest, wait for writable,
        and read no next request of that connection until the buffer is empty.
```

- Rust state holds no `Local` and no `Value` (H40 rule 3). The fetch function, the method strings and a pending promise live in the keep table; Rust holds `u32` ids. Request data is plain bytes in the slab.
- One turn for each request is node's form (one callback, then the drain) (M: [ST] a5).

### 3.5 The fast paths that beat node

node's cost on this path (M: [ST] 2.2): llhttp makes a JS string for every header; each request makes an `IncomingMessage` and a `ServerResponse` (2 stream objects) plus the adapter's objects and listeners. `@hono/node-server` 2.x already has a light Request and a cached string Response in JS (M: its `dist/index.mjs:489-547`, `:647-700`), so ep9 must do at least the same in Rust.

| ID | Fast path | What it removes | Mark |
|---|---|---|---|
| F1 | Lazy headers: a header becomes a JS string only when the handler reads it. hono reads `method` and `url` on every route, and no header on a plain route | all header strings on HR1, HR2 | M: [ST] 2.1; D |
| F2 | A pooled request slot; 0 Rust allocations in the steady state; 1 call into JS and 1 call out for a sync handler. A bare host call costs 20.3 ns (x64) and 44.8 ns (arm64) | per-request objects on the Rust side | M: DL 7157 (step 1); D |
| F3 | The response path reads a string, bytes or null body and a record or flat header list directly. No `Headers` object is made until JS reads `res.headers`. No stream object | node's 2 stream objects and their events | D |
| F4 | A handler result that is ready after the drain is sent in the same turn (Bun's form, M: [ST] 2.2). hono returns a plain Response for a sync single handler (`hono-base.js:151-160`) | 1 closure, 1 reaction job, 1 loop tick for async chains | M, D |
| F5 | The Date line is made once a second; the status lines are a table; Content-Length is written as digits into the buffer | format work | M: node does the same (`lib/internal/http.js:27-45`) |
| F6 | The URL string = a cached `http://host` prefix of the connection + the target, made once; the method is an index into kept strings | a URL parse (hono parses none on the plain path, `url.js:79-100`) | M, D |
| F7 | A small body is complete before the turn, so `text()`, `json()` and `arrayBuffer()` settle with no IO | a read loop and a wake for HR4 | D |
| F8 | Pipelined requests of one read give one write | syscalls (not used by the bench: it does not pipeline) | D |

Engine levers on the same path (D): hono's `Context` has 12 private fields (M: `context.js:13-28`), and ep9 has no IC for private names: a class with 3 private fields and 1 private method costs 76 ns (x64) and 137 ns (arm64) more than its public twin, against 14 and 35 ns on node `--jitless` (M: DL 7157, j1-j2). So E8 is on the request path. The others: B1, B2 and the B-set (`compose` is a promise chain), the JSON.stringify levers (`c.json`), the RX switch (RegExpRouter matches one large RegExp, `matcher.js:10-12`; its speed on ep9 is not read), T1 for the sync handler path, W1-16 for the async path. Rule for the new JS classes, from the A-2 read (M: DL BOUNDARY-JS-READ): at most 1 private-name operation in an accessor until E8 is merged; the state of an object is one plain record.

```text
 THE BUDGET for one request (G until N0 and B0 give the numbers)
 node:  n = 6.95 us on the public host (D)             on our VMs: N0 reads it, in the 1-core row and the 4-core row
 ep9:   k = the kernel part + the server part          the headroom server of N0 gives a floor for k (G: about 3 us)
        j = Request + hono + Response in JS            B0 reads it, in T0
 CP-0 (12-25, when B0 and N0 are both read):
                j + k < n on HR1, HR2, HR3  -> the plan as written
                else                        -> the JS levers above go before more server work; the size of the miss names them
```

### 3.6 What it must not break

| Rule | What the HTTP work does |
|---|---|
| **The default build** | The root lock and the `ep9` binary do not change before the join: `ep9_rt` and `ep9_http` are their own workspaces (root `Cargo.toml` `exclude`). tokio is linked into `ep9rt` and is started only at the first listen: `ep9rt -e 0` must read equal to today within the A/A band (the M4 start gate, P09:129). The jitless build (`--no-default-features`) has the full server |
| **rt-guards DEPS, LOCK** | One row RT-NET-DEPS in the URL-CRATE form (M: DL 7112): DEPS adds the path `ep9_http` and the exact pin `tokio = "=1.54.2"` with one fixed feature list (`rt`, `net`, `time`); the words "no feature list" become "the feature list of the row". `lock-extra.txt` adds the tokio graph and httparse. A new check HTTPCRATE keeps the `ep9_http` manifest at 1 dependency. FORBID, CHECKPOINT, HOST, LOOP, MODE, VALUE, VEC stay as written and cover the new files |
| **dep-guards** | Twin checks of 31 and 32 for `ep9_http` (its dependencies within httparse; reached only from `ep9_rt`). Check 16 (the patch tables) covers the new workspace. Check 29 changes only in the producer PR (W1-7), not here. `deny.toml`: tokio, mio, socket2, httparse are MIT or Apache-2.0 (G until `cargo deny` runs) |
| **H40** | Decision row 2 is now met as written (tokio at the first async I/O source). Rule A-2 gets the RT-NET-DEPS words (H40 is Draft: an author change, G8 0). Rules 1, 3, 5, 6, 9, 10 hold (section 3.4). **No new VM hook** is needed for W4-2 to W4-4: the bridge uses `Cx::call`, `new_string`, `promise_state`, `promise_result`, `perform_promise_then`, `allocate_array_buffer`, all built (M: [ST] a14). A later fast form in `ep9_vm` is an HH row: 0 changed handlers, class E, its own read (H40 rules 7, 8) |
| **SIMD rule** | `ep9_http` and `ep9_rt` write no SIMD code in the MVP (`forbid(unsafe_code)`); httparse has its own run-time detection. Own SIMD later follows the owner rule (run-time detect, x86 + aarch64 + wasm) |
| **4 targets** | The `rt` CI job builds and tests the server on all 4 targets (tokio covers Windows). The benchmark is Linux only |
| **The quiet head** | No merge under `crates` from the end of the 12-25 slot to the M3H tag (aim 12-29) (M: R37 section 4). Branch work goes on |
| **Safety** | The default bind is 127.0.0.1; `hostname` opens it. The limits of 3.2 are on by default |

### 3.7 The benchmark method and the MVP-4 rule

| Item | Value | Mark |
|---|---|---|
| Hosts | ep9-x64, then ep9-arm64. Server and client on the same VM, loopback. The VM runs nothing else; never inside a gate window; ep9-x64 is closed from the 12-29 night to about 01-02 | M: [ST] 4.1; R37 lanes.md section 5 |
| Server CPU | row 1: `taskset -c 2` (1 core: node's helper threads share it, as ep9's one thread). Row 2: `taskset -c 2-5` (4 cores: node's helper threads run free). Client: `taskset -c 8-15` | D: [ST] 4.1 |
| Tool | oha 1.17.0 (`cargo install --locked`), `--no-tui --output-format json`, keep-alive, no pipelining, `-c 100`. Headroom: the tool against a small Rust hello server on 1 core must reach 2 times the best server number, else the tool changes to wrk 4.1.0 before any read. One bombardier 2.0.2 `--fasthttp -c 500` run on HR1 for each host places node beside the public rows (information) [2026-12-17, a note in the cell, HTTP-N0-PREREG-4: the client check is now its own run, oha against the hello server with 6 workers on cpus 2-7, and must reach 2 times the best server number; the 1-core hello server is full before the tool is, so that run is only the k floor of 3.5] | M, D: [ST] 4.2 |
| Routes | HR1 `GET /` `c.text('Hi')`. HR2 `GET /json` `c.json({ message })`. HR3 `GET /id/:id?name=x` param + query + 1 set header. HR4 `POST /json` `c.json(await c.req.json())`. HR5 `GET /mw/user/:id`: 3 `use` middlewares with `await next()`, `cors()`, `secureHeaders()` with no nonce, then `c.json`. 20 more routes are registered so that the router has work | M: [ST] 4.4 |
| One round | start the server in its cpuset; wait for `/health`; check status, body bytes and Content-Type of each route against the other server; warm-up 10 s (dropped); measure 15 s; read `VmHWM`, `VmRSS`, CPU seconds; stop | M: [ST] 4.3 |
| Rounds | 10 paired rounds for each route and row, order A B, turned over each round (A = node, B = ep9). The statistic is the per-round ratio ep9 / node req/s. Interval: ranks 2 and 9 (P10). One A/A run (node against node) for each host is printed | D on P10 |
| **Pass** | In each of the 20 cells (5 routes x 2 rows x 2 VMs): the whole interval above 1.00, 0 non-2xx answers, 0 socket errors. Reported beside: p50, p99, peak RSS, CPU seconds for each 1,000 requests, bytes of each response, node `--jitless`, the ep9 jitless build, node 26 | D |

## 4. The speed plan for MVP-1

### 4.1 Where the JetStream gap is

```text
 34 rows (x64, 12-09, M: [SB] 2.1)           need to tie            log share of the gap (D)
 first-inspector-code-load                   x11.4                  |
 multi-inspector-code-load                   x10.9                  |  these 4 rows hold 48% of the log gap
 doxbee-promise                              x6.3                   |  (7.95 of 16.59)
 octane-code-load                            x3.6                   |
 4 RegExp rows, doxbee-async, 2 JSON rows    x1.01 .. x2.7
 14 rows that run mostly JS                  x1.17 .. x1.83         11 of them have no known cause (R35:83)
 9 rows already faster                       x0.68 .. x0.95
```

### 4.2 The ladder (score ratio of the list on x64; every step after the first is G)

| Read (aim) | What is in | List (G) |
|---|---|---|
| 12-09 (M) | m17-p7 | 0.614 |
| CP-1, 01-19 | eval lazy, the RX switch, E8 (x1.129, D from G: R37:402), batch 1 | 0.69 - 0.72 |
| CP-2, 02-16 | + T1 by flag with the CALL car and the first S6 head; the D-set and B-set; PREPARSE part 1 | 0.76 - 0.88 |
| CP-3, 03-16 | + S6 complete; the C-set, A-set and E-set; W1-16 if built | 0.83 - 0.98 |
| The MVP read, 03-26 | + what CP-3 names | 0.85 - 1.02 |

The arithmetic behind the last line (D from G; R35's middle factors, Mac profiles from before PR #66):
- The sized T0 levers give at most x1.37 (0.614 to 0.84) with all 74 merged. By 03-26 the plan can merge the top ones and 4 or 5 sets: about x1.26 to x1.29, so 0.77 to 0.79 before T1.
- T1 cannot help 11 rows: the 3 code-load rows (the time is compile), 2 promise rows (async functions are refused; the jobs are Rust code), 4 RegExp rows and 2 JSON rows (built-in code) (M, D: [SA] 5.1). It can help 23 rows: 14 slower rows and the 9 faster rows.
- With every sized lever in and the 9 worst rows left at their rest factor, the list reads 0.95 if T1 gives x1.3 on the 23 rows, 1.00 at x1.4, and 1.07 at x1.56 (D from G). So **the JetStream line needs T1 at about x1.4 over T0 on the rows that run JS.** The reference: Sparkplug over Ignition is 1.56x on Octane, JSC Baseline over LLInt 2.64x (M: P04:21-24). T1 in its S4b form is below that until S6 (G: [SA] 1.3).

### 4.3 Every slower workload (x64 need; arm64 = the estimate of [SB] 2.1, G)

Lever factors are R35's middle factors (G). "Rest" = the need after the levers named in the row (D from G). T1: Y = the row runs mostly JS, N = T1 cannot reach the cost, P = in part; the 0b note (12-19) confirms each. Aim dates are those of section 2.1.

| # | Workload | Need x64 / arm64 | Levers in the plan (factor, aim) | Rest (G) | T1 | Forecast at the MVP read (G) |
|---|---|---|---|---|---|---|
| 1 | first-inspector-code-load | 11.4 / 10.2 | A1 x3.41 (01-08); A2 part 1 at most x1.29 (02-05); A-set x1.3 (02-05); A8 x1.38 only on the owner's yes | 2.0; with A8 1.45 | N | slower |
| 2 | multi-inspector-code-load | 10.9 / 10.1 | A1 x3.85; A2 part 1 about x1.27; A-set x1.29; A8 x1.35 on a yes | 1.7; with A8 1.3 | N | slower |
| 3 | doxbee-promise | 6.3 / 4.6 | B1 x1.18, B2 x1.087 (batch 1); B-set about x1.25 (01-26). All R35 levers: x2.15 | 2.9 or more | N | slower; new levers from the 0b doxbee profiles |
| 4 | octane-code-load | 3.6 / 3.5 | A1 x1.4; A2 part 1; A-set. All R35 levers: x2.01 | 1.8 - 2.0 | N | slower |
| 5 | regexp-octane | 2.7 / 2.65 | C11 x1.36 (01-12); C-set x1.2 (02-02) | 1.5 - 1.6 | N | slower; reserve W1-17 (RX2) |
| 6 | doxbee-async | 2.4 / 1.7 | B-set x1.3; F2, F6 after F5 | 1.4 - 1.5 | only with W1-16 | slower, or a tie with W1-16 |
| 7 | OfflineAssembler | 2.1 / 1.8 | C11 x1.18; C1 x1.15; C2, C3 | 1.3 - 1.35 | N | slower; reserve W1-17 |
| 8 | validatorjs | 2.0 / 2.2 | C11 x1.05; C-set x1.05 | 1.8 | N | slower |
| 9 | js-tokens | 2.0 / 1.8 | C11 x1.24; C10 x1.10 | 1.3 - 1.4 | N | slower |
| 10 | Basic | 1.8 / 1.5 | 0b note; E-set x1.06 | 1.7 | Y | open: T1 decides |
| 11 | mobx-startup | 1.7 / 1.6 | W1-15 (lazy scripts; its read prints this row); 0b note | 1.7 | P | open |
| 12 | UniPoker | 1.7 / 1.4 | C11 x1.08; E-set x1.07 | 1.4 | Y | open: T1 decides |
| 13 | raytrace-private-class-fields | 1.6 / 1.5 | E8 x1.5 (bound x1.79) (01-15) | 1.1 | Y | faster (E8 + T1) |
| 14 | Sunspider | 1.6 / 1.5 | 0b note | 1.6 | Y | open: T1 decides |
| 15 | Air | 1.6 / 1.5 | E-set x1.08 | 1.45 | Y | open: T1 decides |
| 16 | ai-astar | 1.6 / 1.1 | E1 x1.10 (the narrow no-elements fuse, after 0b) | 1.4 | Y | open: T1 decides |
| 17 | json-stringify-inspector | 1.55 / 1.5 | D-set: D1 x1.15, D4 x1.10, D2 x1.08, D5 x1.08 (01-22) | 1.0 (a tie) | N | a tie against node 24.22; slower against the 13.8 pin (x2.4 - x4.3, G: R35:75) |
| 18 | proxy-mobx | 1.5 / 1.4 | E10 x1.065; E-set | 1.4 | P | open |
| 19 | FlightPlanner | 1.5 / 1.2 | 0b note | 1.5 | Y | open: T1 decides |
| 20 | hash-map | 1.4 / 1.3 | E3 x1.05, E1 x1.025 | 1.3 | Y | faster at T1 x1.4 |
| 21 | proxy-vue | 1.4 / 1.2 | E10 x1.065, E11 x1.04 | 1.2 | P | open |
| 22 | cdjs | 1.35 / 1.3 | none in R35; 0b note; W1-15 prints it | 1.35 | Y | faster at T1 x1.4 |
| 23 | ML | 1.3 / 1.0 | small levers x1.08 | 1.2 | Y | faster at T1 x1.4 |
| 24 | Babylon | 1.2 / 1.0 | W1-15 prints it | 1.15 | Y | faster |
| 25 | json-parse-inspector | 1.01 (a tie) / 1.1 | D-set: D6 x1.10, D7 x1.07 | 0.8 | N | faster |
| + | V8 v7 RegExp kernel | 5.15 (Mac, 11-02, stale) | the RX switch (01-12), then its first read on both VMs | not known | N | the 8-kernel suite passes if this kernel reads above about 0.34 (D) |
| + | URL loop S-B | about 1.15 / faster (G) | A-3 form B-1 (01-19); E8 (01-15); route ARCH-INTERACT-I | not known | P | open on x64 |
| tie | Octane raytrace, V8 v7 raytrace (jit) | 0.996 [0.988-1.003]; 0.988 | T1 | - | Y | faster with T1 |

Count (G): of the 25 slower JetStream rows, 9 stay slower at the MVP read with the levers of today (rows 1-9); 2 are closed or tied by sized levers alone (rows 17, 25); 14 are decided by T1. At T1 x1.4 about 8 of the 14 become faster or tie, and about 6 stay slower by x1.05 to x1.2. So the forecast at the MVP read is about 15 of 34 rows slower (25 today), with the list near 1.00: the 9 rows that are faster today gain from T1 too, and they pay for rows 1-9 (4.2).

### 4.4 If a workload or a suite stays slower

| Case | Rule |
|---|---|
| A row stays slower, its suite passes | The row stays in the printed table with its cause (a profile) and its next lever. It does not hold the MVP (MD-1). The count of slower rows and the worst row are in the read row. Forecast, not a line (G): at the MVP read about 15 of 34 rows are slower, and the worst row is doxbee-promise at about x2.9 |
| A merge makes a row slower | Rule 100 in its row form: a fall of more than 2% of one tracked row on both VMs, in 2 reads in a row, is named in the read row and gets a profile before the next lever set. The gate lines of GR-n do not change |
| The JetStream suite is below 1.00 at CP-2 (02-16) | The measured T1 factor on the 23 rows replaces the guess. Below x1.25: a statement to the owner with the options of OM-7 and the default "keep the line; the new aim date is in the statement". W1-16 and W1-17 start if their triggers hold |
| A suite is below 1.00 at the MVP read | The read row says "MVP-1 OPEN" with the 10 cells. The other lines keep their words. No softer form (MD-14) |
| An HTTP route cell is below 1.00 at the MVP-4 read | The same: "MVP-4 OPEN" with the 20 cells and the profile of that route. The most likely cells are HR5 and HR4 (async code in T0) (G) |

## 5. The seat plan

At most 6 implementers and the ARCH seat (M: R37 6.2; DL 7135). No new seat.

| Seat (R37 name) | In flight on 12-16 (M: OL 3181) | The MVP cut | Then |
|---|---|---|---|
| S1 = L3-a (T1) | the CALL car | **keeps:** the CALL car | W1-9 S6 inline ICs |
| S2 = L3-b (T1) | the 12-18 batch of #98 and #110; #117 | **new:** W1-7 the PRODUCER PR, W1-10 the share report | W1-16 (measure, then build if its trigger holds) |
| S3 = L1-A | batch 1 (B1, B2) on loan; the A1 PR after the prototype read 12-17 | **keeps:** batch 1 to its PR, then W1-3 eval lazy for 01-08 | W1-15, W1-11 (PREPARSE part 1), the A-set |
| S4 = L1-B | F5 GC-PHASE-STATS | F5 to its end (1 day), then **new:** W4-0 B0 and W4-1 the bench kit | W1-5 E8 for 01-15; the D-set, B-set, E-set |
| S5 = L9 (RX) | the RX switch PR + the read kit (stacked on u18-move) | **keeps** the switch PR and kit. **On loan** from the day they are READY to 01-08: W4-3 `ep9_http`. RX work comes first when it has work | the switch read 01-12; the C-set; W1-17 if decided |
| S6 = the M4 seat (L5 RT) | RT S5 (the hooks), then S6 | **changed order:** W4-2 the reactor first, then W3-2 the join. An S5 hook is built only when an MVP item names it; none is named today | the Rust side of W4-4 and W4-6 |
| ARCH (+1) | A-4 build half (the Rolldown plugin + the H37-Q7 text) | **keeps** A-4 build half to its end. **New:** W2-1 to W2-3 (fetch classes, globals, HONO-SET), W4-4 (the bridge and serve) | W3-3 (PR-C, PR-C2, `--unit-dir`), W4-6 |

```text
 seat     12-17 ---- 12-22 ---- 12-29 ---- 01-05 ---- 01-12 ---- 01-19 ---- 01-26 ---- 02-02 ---- 02-09 ...
 S1       CALL car ------------> S6 inline ICs (class C heads, one at a time) -------------------->
 S2       PRODUCER PR ---> share report ---------> W1-16 measure -> (build) ---------------------->
 S3       batch 1 > A1 eval-lazy PR ----------- slot 01-08 > lazy scripts, PREPARSE part 1 > A-set >
 S4       F5 > B0 > bench kit ---> E8 ---------------- slot 01-15 > D-set > B-set > E-set --------->
 S5       RX PR + kit > ep9_http ------------------> RX switch 01-12 > C-set ---------------------->
 S6       reactor ------> the S6 join -----> read 01-05 or 01-12 > server tuning (Rust side) ------>
 ARCH     A-4 > fetch classes, HONO-SET ----> bridge + serve ---> PR-C, PR-C2, --unit-dir > tuning ->
 L0, L2   never pause: the M3 exit read; GR-n; the bench reads; the MVP-1 kit; rows; the owner status
```

**What keeps going (each named in-flight item).** The A-4 Rolldown units (it is the build half of MVP-3). F5 (1 day; it sizes the GC levers of the promise rows). Batch 1 B1 and B2 (promise levers: MVP-1 rows 3 and 6, and hono's `compose`). The RX switch (5 JetStream rows, the RegExp kernel, hono's RegExpRouter). The T1 CALL car. DEPS-BUMP-4 at 12-22 (the 14-day rule; the new pins of RT-NET-DEPS arrive by their own row, not by a bump). The A1 eval-lazy PR after its prototype read of 12-17 (the top MVP-1 lever). The URL bar read of 12-17 (a read; the owner's URL bar stands). Steps 0a and 0b. The weekly modes check, the data pack page, the G8 cap rows.

**What pauses (until the MVP read; a statement in OM-5).**
- RT S5 hooks HH-1 to HH-9 with no MVP user, and RT stage 4 beyond the reactor (`node:buffer`, async `fs`).
- M4 exit items 3 to 6 (the tsc and prettier gates, node/test 80%, the CDP session, 100k recursion), TS lowering (H3), workers, and with them CF-7. The M4 exit aim moves from 2027-03 to about 2027-05 (G).
- ARCH tickets A-5 (CF-1; its last day is the K-A3 pre-check) and A-6 (the closed-world seat; it stays a v1 item, M: R39 O-2). TC-9, TC-10.
- A3-thin (lane L6), S2b (lane L8), the conformance batches (lane L7).
- R35 levers with no row in section 4.3, and F14 (the copying nursery; its R37 trigger stays).
- Not paused by this plan: route URL-PARSE-SPEED (the owner's bar of 12-15). Its PR G is pushed (M: OL 3179); it has no seat after that read.

**The gates the MVP cannot skip.**

| Gate | Why it is fixed | Source (M) |
|---|---|---|
| The M3 exit read of one quiet head: 12-22 the last class E or C slot, 12-29 the tag, about 63 h of counted fuzz, 4 columns, the form rows | "class E ON (S2b, L1 lazy) and T1 ON wait for the M3 exit read". Eval lazy and the RX switch sit behind it | DL 7029; R37 section 4 |
| Class E = 1 merge = 1 gate read; class C only in the GUARD form, at most 1 head in flight; no car 4; slots Tue + Fri | FWD-MERGE, FWD-MAIN | DL 7028, 7029 |
| The M5a read row before T1 is on by default | FWD-MAIN item (5). The MVP uses the flag form until then | DL 7028 |
| No gate line and no gate comparator moves; TL-138 is not a gate | RD-12; RM-4, RM-5 | DL 6962; R37:40-41 |
| A G8 cap row before each 7-day cycle; the Frozen rewrites of H04 (eval lazy) and H26 (Unicode 18); the H16 fill (E8); the H20 and H40 rows (A-3) | DL 7032; R37 7.3. The HTTP work adds no Frozen line (H40 is Draft) | R37:529-540 |
| H40 rules 1 to 11, rt-guards, dep-guards, the R-C job, the release-profile test check for each new VM test | the host contract and the build guards | H40; `.github/scripts/` |
| The month-end fuzz, DEPS-BUMP every 14 days, a prereg row before each timed read, a timed job alone on its VM | owner rules; RD-8 | memory rules; DL 6958 |
| Only the owner posts upstream | governance | P12 section 5 |

## 6. The first dispatch list (2026-12-17 to 2026-12-23)

| # | Item | Seat | Inputs | Done line (by) |
|---|---|---|---|---|
| 1 | Row MVP-1216 (section 7), the routes of section 2, row RT-NET-DEPS (3.6), the owner status with OM-1 to OM-7 | L0 | this plan; DL 7112 as the form | the rows are on the line (12-18) |
| 2 | Re-cut of the M4 seat: stop the S5 workflow at its next phase end; start **W4-2 the reactor** | S6 | H40 Decision row 2, H40-Q5; `loop_/reactor.rs`, `loop_/mod.rs`; [ST] section 1 | a TCP echo e2e test passes in the `rt` job on 4 targets; `ep9rt -e 0` equal within A/A; READY for the 12-25 slot |
| 3 | **W1-7 the T1 PRODUCER PR** | S2 | T1D sections 5, 10, 12, 16; the heads of #98 and #110; [SA] section 2 | a JS function runs in T1 code from `ep9` by the flag; the forced-tier test262 dirs equal; R-C 0; default OFF; READY by 12-23 |
| 4 | **W4-0 B0-shim** | S4 (after F5) | hono 5.0.3 `benchmarks/fetch` cases; [ST] 5.3; node 24.22.1 on the VM | a table: us for each `app.fetch` on HR1-HR5 for node, node `--jitless`, `ep9rt` (12-21); the CP-0 words follow N0 (12-25) |
| 5 | **W4-1 N0 the bench kit** | S4 writes, L2 runs | [ST] section 4; the pins of MD-3 | the kit in `tools/bench/http/` and a passed headroom check (12-23); node's HR1-HR5 numbers in 2 rows on both VMs follow on 12-24 .. 12-25 |
| 6 | **W2-1, W2-2 the fetch classes, first cut** + the first 20 HONO-SET programs | ARCH (after A-4 build half) | [SH] sections 2, 5; section 3.3, 3.5; DL BOUNDARY-JS-READ | `Headers`, `Response`, `Request` pass their unit tests; 20 HONO-SET programs equal node's output on `ep9rt` (12-23) |
| 7 | **W4-3 `ep9_http`**, the parser half | S5 (when the RX PR and kit are READY) | section 3.2; [ST] 2.2, 5.2; the URL-CRATE row as the crate form | `Conn::feed` passes the first vector file; the fuzz target builds (12-23) |
| 8 | **W1-1 the MVP-1 read kit** + W1-14 the fresh arm64 table | L2 | [SB] section 1, 5; the PERF2 kit; P10:147-157 | a dry run at the line head; the arm64 table (3 repetitions, information) (12-23) |
| 9 | Step 0a read; the step 0b note with the T1-reach column (W1-2) | L2, lane L1 | the 0a prereg row DL 7143; the 0b kit | rows V8-138-2X2-READ (12-17) and the 0b note (12-19) |
| 10 | The A1 prototype read, then the A1 PR (W1-3) | S3 | `a1-proto/` (head bf391124); R37 5.6 | first-inspector at 0.176 or more (the R37 line); the PR is open for the 01-08 slot |
| 11 | The T1 CALL car (W1-8); the 12-18 H0 batch of #98 and #110 | S1; L0 | T1D section 5, 16 | #98 and #110 merged 12-18; the car READY for read 2 of 12-22 |
| 12 | The RX switch PR and kit (W1-4); batch 1 (W1-6); A-4 build half (W3-4); F5 | S5; S3; ARCH; S4 | as dispatched (OL 3181) | each to its own done line; A-4 build half by 12-19 |
| 13 | DEPS-BUMP-4; G8-CAP-C4 by 12-21; MODES-W73 by 12-21; the URL bar read 12-17 | timers; L0 | R37 section 11 | as R37 |

## 7. The draft decisions-log row (form v2; no evidence sha256 yet)

```text
| MVP-1216 | (2026-12-16; form v2; owner words, quoted exactly: "the MVP level: - Faster than node --jitless in all kinds of major benchmark we are tracking - Not necessary to have all kinds of Node ports; be able to run hono, do some kinds of basic AOT optimization/JIT optimization, faster than node in http benchmark"; R40; amends R37 6.2, R39 6; D M6-ORCH-3183) **The MVP has 4 done lines, read at one head on ep9-x64 and ep9-arm64.** MVP-1: each tracked suite (Octane-7, V8 v7 with RegExp, TS, the JetStream M2 list, URL loop S-B) above node 24.22.1 `--jitless`, whole interval, MVP build; all rows are printed, not a line. MVP-2: hono 5.0.3 runs (HONO-SET = node's output). MVP-3: T1 by flag (default ON stays at the M5a row) + A1 units by `ep9 run --unit-dir`. MVP-4: hono req/s above node 24.22.1 + `@hono/node-server` 2.1.13 on 5 routes, 1-core and 4-core rows, oha, loopback; ep9 serves `app.fetch` by its own HTTP/1.1 server (`ep9_http` + tokio in `ep9_rt`; no `node:http`). Seats: M4 = reactor + the S6 join first; ARCH = fetch classes; L3 = the T1 producer. Aims (G): 01-12, 02-02, 02-09; MVP-1 03-26. No P09 gate line moves (RD-12). | JetStream is 0.614; the sized levers reach 0.84 (G): T1 must give about x1.4 on 23 rows. No hono item existed. **Risk:** the M4 exit moves (G: 2027-05); about 9 more gate reads. | `docs/research/40-mvp-plan.md` sha256 <at the records step> |
```

The row is 1,390 B as drafted (counted with `wc -c`); with a 64-character sha256 it is about 1,433 B (the limit is 1,500 B, RD-9). The row writer adds the sha256 and may shorten; the owner's words stay exact.

## 8. Risks, owner items, limits

### 8.1 Risks

| ID | Risk | Size | What holds it |
|---|---|---|---|
| MR-1 | The JetStream list does not reach 1.00 by 03-26. It needs T1 at about x1.4 on 23 rows and most sized levers; no T1 number exists | high | CP-1 (01-19) and CP-2 (02-16) put numbers in place of the guess; W1-16, W1-17 as reserves; OM-7 |
| MR-2 | ep9's JS cost of one hono request in T0 is above the budget, so HR4 and HR5 stay below node | medium | B0 by 12-21 and CP-0 by 12-25, before most server work; the JS levers of 3.5 |
| MR-3 | The M3 exit read slips (a fuzz crash, no Mac window). Eval lazy, the Unicode 18 move, the RX switch and every later slot move by weeks | medium | R37's slip rule; form (a) of R37-EVAL-LAZY-ORDER; the HTTP lane does not depend on the read |
| MR-4 | Read slots: the MVP adds about 9 reads (the join, PR-C2, A-3, 2-3 S6 heads, lever sets) to a full calendar up to 01-15 | medium | MD-13 (the order; sets of up to 8); from 01-19 the calendar has room (D: 2 reads a slot day) |
| MR-5 | The join is late (a large lock change, class E). T1 then has no path to the request path | medium | W3-2 starts on 12-24; the fall-back binary of MD-12 at 01-19 |
| MR-6 | Own HTTP framing code: request smuggling, a hang, a crash | medium | httparse for the header block; the refusals and limits of 3.2; the vectors; the fuzz target; bind 127.0.0.1; the hyper fall-back date 01-08 |
| MR-7 | T1 refuses async functions and hono's middleware chain is async, so T1 gives little on HR5 | high for HR5 | F4; the promise levers; W1-16 by its trigger |
| MR-8 | VM noise and node's helper threads make a cell marginal | low | 2 cpuset rows; 10 paired rounds; the A/A run; "marginal" = one more run with 2 times the rounds (P10) |
| MR-9 | Scope drift into Node ports (`node:http`, streams, crypto) | medium | MD-8, MD-9; the gap ledger of 2.2; a new API needs a named MVP user |
| MR-10 | The seats: ARCH and the M4 seat carry the HTTP lane; the M4 exit moves about 2 months | sure | OM-5 |

### 8.2 Owner items (real choices; each has a default; no work waits)

| ID | The choice | Default (this plan) | If struck | When it matters |
|---|---|---|---|---|
| OM-1 | MVP-1 by suite, or by every workload | **by suite**; every row is printed | by workload: 25 rows must pass; rows 1-9 of 4.3 have no lever to 1.00; the plan can give no date before CP-2 | now |
| OM-2 | hono on ep9's own server, or `@hono/node-server` on ep9 | **own server** (`export default app`); node uses `@hono/node-server` | `node:http`, `node:stream`, Buffer, full streams first: the M6 scope, months (G) | now |
| OM-3 | Which build must pass MVP-1 | **the MVP build** (T1 on); the jitless build is printed | both builds: A3 native units come into the MVP (M8 scope; CF-1, CF-4, CF-5 first) | 01-19 |
| OM-4 | The node of MVP-4 | **node 24.22.1**; node 26 LTS is printed beside | node 26 becomes the line; both VMs get it; no other change | before row HTTP-PREREG |
| OM-5 | The pauses of section 5 and the M4 exit aim of about 2027-05 | **accept** | the item that the owner names keeps its seat; the HTTP lane or the lever lane loses that seat | now |
| OM-6 | The HTTP header parser: the `httparse` crate, or own Rust code in `ep9_http` (the form of the ada port) | **httparse** now, behind one function, so own code can replace it after the MVP | own parser first: +5 to 8 agent-days (G) on W4-3 | 12-19 |
| OM-7 | If the JetStream forecast is below 1.00 at CP-2 (02-16) or CP-3 (03-16) | **keep the line**; the statement gives the new aim date | (b) JetStream becomes a tracked line and the MVP closes on the other cells; or (c) T2 work starts early | 02-16 |

Decided here, not owner items (each has its reason in section 1): the 5 suites, the VM read form, the flag form of T1 until the M5a row, A1 units as "basic AOT", the server crates, the API names, the method, the join first, the read order.

### 8.3 Limits

1. **Nothing was built or run.** Every design is D or G. No ep9 number exists for hono, for an HTTP request, for T1 or for a unit load.
2. Every gain is R35's middle factor from Mac profiles taken before PR #66 (M: R35:469). The rest factors, the ladder and the x1.4 for T1 are D from those G numbers. Overlaps are not removed.
3. The arm64 JetStream rows are from 2026-12-01 on a GitHub runner; "now" is an estimate. No Linux arm64 read of the 15 rows exists. The RegExp kernel cell is from 2026-11-02. No read of the line exists after A-2 merged. Steps 0a and 0b have no result at this write (M: [SB] section 6).
4. The public hono numbers are from other hosts (one with no CPU name). The 6.95 us is D from one table. The split of a request into kernel, server and JS is G.
5. hono 5.0.3 was not run on ep9: "the engine is not the block" is D from the test262 expectation lists ([SH] 2.2). The speed of ep9's RegExp on the RegExpRouter pattern is not read.
6. What the running RT S5 workflow has done since 12-16 16:15 was not read. Its work dir was empty at this write (M).
7. The class of the join (W3-2) and of the producer PR (W1-7) is set by the R-C job and the orchestrator, not here. The dep-guards unlock words for the first `ep9_tier` edge were not read in full.
8. tokio's cost for each event on this path is not measured; mio alone is the fall-back if a profile shows it (G: [ST] 5.2). The licence check of the new crates is G until `cargo deny` runs.
9. The M5a aim (01-23 .. 02-20) and the M3 exit aim (01-06) are R37's aims (G). A slip of either moves the dates here.
10. MD-1 changes the orchestrator reading of MVP-1 ("every workload") to "every suite". It is the largest call of this plan. It is OM-1.
11. Sizes do not include review and fix rounds, CI waits or VM queue time.
12. The scratch scout files can be wiped. The records step copies them to `docs/research/artifacts/40-mvp/` with this report as `docs/research/40-mvp-plan.md` and an index row in `docs/research/README.md`.
