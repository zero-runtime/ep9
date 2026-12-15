# D1. Redesign with the lens "the gate and the method" (2026-11-30)

Design file 1 of 3 of workflow M2-REDESIGN (OL M6-ORCH-1944, -1946). Read only: no repo write, no build, no VM, no network.
First priority of this file: the gate reads the true state fast and fair, with no false parity claim. The rest of the plan follows from that.

**Marks.** **M** = measured (source follows). **D** = derived (math or script follows). **G** = guess or judged value.

**Short names.** R1H, R2G, R3E, R4R = the 4 research files `r1-history.md`, `r2-gate.md`, `r3-engine.md`, `r4-roadmap.md` in this folder (§ = their section). TIE = `S/m2/m16/pathb-port/tie/compare.txt` (:line). RD1 = `S/m2/m16/kit-r3/reads/read-1.txt`. OL = `S/m1m6/decisions.md` (row M6-ORCH-n). P21 = `S/m2/plan-v21.md`. PLAN, 09, 10Q = `docs/PLAN.md`, `docs/plan/09-milestones.md`, `docs/plan/10-quality.md` at `origin/m2/m16` (7a1b72cc, M: `git rev-parse`). DL = `docs/decisions-log.md` at that head. MEM = the owner's standing rule notes (not in the repo; names and lines left out of this copy). S = the orchestrator scratch root (not in the repo). CALC = the script in the appendix (`python3 -I`, stdlib, fixed seeds; §n = its output block).

**Words.** "Session" = one timed job on ep9-x64 (1 warm round + 31 rounds). The kit deallocates the VM after each session (M: OL M6-ORCH-1941, -1946), so each session has its own VM start. "pt" = 0.01 of a ratio. "D-10" = the decision point of 2026-12-10 24:00 (§5.4). Gate ratio = node time / ep9 time (above 1.000 = ep9 is faster). A/B ratio = t(new) / t(base) (below 1.000 = the new code is faster).

---

## 0. The answer on one page

```
 WHY STUCK (3 layers)                                    THE REDESIGN
 1 the engine gain exists and is not merged              merge it in 3 days: SET-17 = the same members as 2 heads
   x1.062-1.065 on TS, read twice, 0 merges in 105 h       (P, then S' on top); the largest head that passes merges
 2 the read form kills sets by its own noise             READ-2: head against base as 2 binaries in the gate rounds,
   2 sessions, read once, whole set or nothing,            4 sessions, a session vote, FLAG / STOP levels,
   guard cells calibrated on A/A cells                     no arm switch, no merge-head clause, 2 short DL rows
 3 the gate was planned on another host                  the gate cell is read with each merge, on the gate host:
   need on ep9-x64 is x1.033 (jitless), x1.062 (jit),      "one binary, one read"; 4 sessions; every session median
   not x1.007 / x1.017; session noise is 0.6-1.8 pt        on the pass side (false pass at exact parity <= 6.25%)
 + everything else waits for one cell                    RT, A1, A1H-JOIN, M4 items, T1 prep, M3 tail start 12-01
                                                           (PLAN allows them now; only orchestrator rows held them)

 THE GATE DECISION
   M2 stays the hard gate. No waiver. No CPU-time form. No host change. The jitless build reads item 3 as written.
   The jit build reads the registered option R (profiling cost <= 3% of the jitless build). Words stay "MARGINAL (no gate host)".
   A dated fallback is registered now: on 2026-12-10, if the jitless cell is still below, M5 may start under a named
   debt (floor 0.980, due M5 exit). M2 then still reads OPEN. No status line ever says "parity" for a cell that is below.
```

| Date (+0800) | Target | Number |
|---|---|---|
| 12-03 | first speed merge since 11-26; first gate cells of a merged head on ep9-x64 | TS jitless A/B about 0.965 (head P; read 0.9651 in SET-16) or about 0.946 (head S', G) |
| 12-06 | jitless TS cell on the pass side in all 4 sessions | each session median >= 1.000 |
| 12-10 | M2 exit row, or the exit tail runs with a date, or the debt fallback fires | - |
| each read | cost | <= 8 h wall, <= 8 agents, <= 2 M tokens, <= 2 DL rows of <= 1,500 characters |

---

## 1. The goal in 5 lines

1. ep9 is one production JS engine in Rust for embedding and for a Node-like runtime, with full ECMAScript by test262 (M: MEM).
2. It has 3 modes on one engine: JIT mode (small, V8-class speed), AOT-jitless mode, and hybrid mode with TypeScript types as guarded hints (M: MEM).
3. The speed order is fixed: contracts (M0), T0 at V8-jitless parity (M2, the hard gate), T1 (M5), T2 (M7), v1 (M8) (M: PLAN:8; 09:4).
4. v1 is 285-524 PM of work. M2 is 14-28 PM of it, and M2 has used 59% of the calendar (M, D: R4R §0).
5. The user rule is "decide yourself and log it". So this file decides, states each risk, and asks nothing (M: MEM).

---

## 2. The diagnosis: why we are stuck

### 2.1 The state today

| Fact | Value | Mark, source |
|---|---|---|
| Open M2 engine cell | item 3 on linux-x64 (TS against `node --jitless`), and its copies 10 and D11 | M: TIE:140-143 |
| The cell on the gate host ep9-x64, tag `m15-p0` (HOST-TIE, 2 VALID sessions) | jit 0.951 [0.942-0.962] / 0.975 [0.972-0.978]; jitless 0.977 [0.968-0.986] / 0.985 [0.980-0.990]; AGREE below | M: TIE:29, :85 |
| Need at the low ends on ep9-x64 | jit x1.0616 / x1.0288; jitless x1.0331 / x1.0204 | D: CALC §1 |
| Need that plan v21 used (Cloudflare boxes, `m13-p1`) | jit x1.0173 / x1.0152; jitless x1.0070 / x1.0040 | M: P21 §0.3 |
| The real need against the planned need (worst low end, in ln) | 3.5 times (jit), 4.7 times (jitless) | D: ln(1/0.942) / ln(1.0173); ln(1/0.968) / ln(1.0070) |
| Other x86 speed items on ep9-x64 | Octane-7 1.92-1.99x QuickJS (line 1.33); v8-v7 1.14-1.19x (line 1.0); splay 1.19-1.22x; memory 0.75 of node (cap 1.2) | M: TIE:27-30, :83-86, :148 |
| Gain in hand, same host, not merged | SET-16 arm S: TS jit 0.9391, jitless 0.9417 (x1.065 / x1.062); arm P alone: 0.9632 / 0.9651 | M: RD1 decision cell and information lines |
| Time since the cell last moved | 105 h (11-26 07:23 to 11-30 16:30); 0 speed merges; 78.2 M tokens | D; M: R1H §9 |
| Engine code in month 16 | 0 bytes of 283,915 added bytes | M: R1H §6.3 |

### 2.2 The causes, in order of weight

```
 C-A  THE READ FORM KILLS SETS BY ITS OWN NOISE                                              (method)
      one set a month, whole or nothing, 2 sessions, read once, 14 guard cells at 1.010, any STRONG cell = the set is dead
      ├─ the guard levels come from A/A cells (tau 0.0011; 168 null cells, largest 1.0079)            M: R2G §3.1, §3.3
      ├─ a lever cell can jump between sessions on the same binaries: raytrace jit 0.9992 -> 1.0127    M: R2G §3.5 (z +8.3)
      ├─ so a set with no true cost dies in about 21% of reads (range 6-74%), not in 5.2%              D: CALC §6; R2G §3.4
      └─ months 11-16: 5 reads with a TS gain >= x1.015; 2 merged, 3 stopped by the method            M: R2G §4.2

 C-B  THE READ CODE IS NOT THE MERGE CODE                                                    (method)
      the arm switch adds code that never ships: 6 side handler copies (TO-BOOL), one extra hop (CHARCODE)   D: R3E §2.3, §2.4
      ├─ both STRONG cells of SET-16 come from that part (P / 0 is at most 1.0031 on all 14 cells)    M, D: R3E §2.2
      └─ a clause must then prove "merge head = read code": 35 agents, 7.5 M tokens in one read      D: R2G §4.1
         the same clause and one carry row stopped SET-15 after its MERGE word                        M: R1H §7 L1

 C-C  THE GATE CELL WAS NOT READ ON THE GATE HOST                                            (gate)
      no gate read for 4.4 days; the need table used another CPU model                                M: R1H §3.1
      ├─ on ep9-x64 the medians are 1.5-4.9% below and the low ends 2.0-5.8% below, not 0.4-1.7%      M: TIE:29, :85
      ├─ 2 sessions of the same binaries disagree: 16 of 60 ratio cells have intervals that do not overlap   D: CALC §4 on TIE group D
      ├─ session spread of the TS cell: 1.8 pt (jit), 0.6 pt (jitless); the A/A null spread is 0.21 pt   D: CALC §1; R2G §3.3
      └─ the pass rule (2 session intervals above) gives a false pass in 12.9% of reads at exact parity
         under the jit-cell noise                                                                     D: CALC §5

 C-D  A MODEL GATE STANDS IN FRONT OF THE METER                                              (method)
      ALLOC-SET: NOT RUN at a model price x1.014675 against a floor x1.015; the same 3 members then read x1.036   M: R1H §2.8; RD1 (P / 0)
      8 lever picks read NOT RUN with no box (months 10-16)                                           M: R1H §4.2

 C-E  RECORDS GROW AND CODE STOPS                                                            (process)
      one read: 21 h 43 min of wall, 12% of it in timed sessions; 79 agents; 17.3 M tokens; 9 DL rows, 170 k characters   D: R2G §4.1
      tokens of months 8-16: records 39%, plans 19%, speed code 13%; 125 rules; 10 plans in 24.6 days     D: R1H §6.2, §6.4
      a 60 s fuzz smoke needed an 18 KB row, 4 agents and 38 min                                      M: OL M6-ORCH-1945

 C-F  ONE CELL HOLDS THE WHOLE PROJECT                                                       (plan)
      PLAN blocks only T1 code that runs JS, and what follows it (09:36, 09:265)                      M: R4R §3.2
      RT lane, A1, M4 CORE items, A1H-JOIN, T1 prep and the M3 tail are held by orchestrator rows (V12-D3, V12-D14,
      the set tree freeze), not by PLAN. RT has been idle 3.5 weeks. A1H-JOIN moved 10 times           M: R4R §3.3
      the open choices (H from month 7; R and k later) were stated in each month report with the default "keep";
      the user rule is "decide"                                                                      M: R1H §8.1, §7 L10
```

### 2.3 What the HOST-TIE fact changes

```
 the 4 low ends, gate ratio, ep9-x64 (D: CALC §2; value after = value x gain^t; t = the share of the A/B gain that reaches the gate cell, G)
                         today    + P (t 0.8)   + S as read (t 0.8 / 1.0)   + S' est. (t 0.8 / 1.0)   + S' + K set (t 0.8 / 1.0)
 jit      session 1      0.942    0.971         0.991 / 1.003               0.986 / 0.997             0.997 / 1.012
 jit      session 2      0.972    1.002         1.022 / 1.035               1.017 / 1.029             1.029 / 1.044
 jitless  session 1      0.968    0.996         1.016 / 1.028               1.012 / 1.023             1.023 / 1.038
 jitless  session 2      0.980    1.008         1.028 / 1.041               1.024 / 1.035             1.036 / 1.051
```

- The SET-16 gain is the size of the gap, not 3 times the gap. The jitless cell clears with margin after S or S' (M input, D). The jit cell against node is a coin flip after S, and it needs the K set too (D on G).
- The jit build is 1.1-2.6% slower than the jitless build in the same rounds: t(jitless) / t(jit) = 0.975 [0.967-0.982] / 0.989 [0.986-0.997] (M: TIE:363). So the binding cell measures the profiling cost of the jit build plus the session noise.
- In CPU time the cells do not pass on this host: jit 0.979 / 1.000, jitless 1.000 / 1.007 (M: TIE:286, :316). So the CPU-time form is no way out here.
- On the same VM the A/B cell and the gate cell use the same workload and the same clock. So t should be near 1 (G). The first gate read after a merge measures it.

### 2.4 What is not the cause

| Not the cause | Evidence |
|---|---|
| A missing engine mechanism | ep9 runs 10.6% fewer instructions than node on TS; the gap is IPC (M: R3E §1.3). T0 is 14-49% above the other x86 speed lines (D on M: TIE:27-30, :83-86) |
| The guard level against A/A noise | 1.010 is 4.7 sd of the pooled null (0.0021) on ep9-x64 (D: R2G §3.3). The level is not too tight for A/A noise. The noise model is wrong (C-A) |
| Box time | 2.33 box-h per read; the user removed the box limit (M: MEM) |
| The 7-role cap | months 13-16 ran 1-3 roles (M: R4R §2.3) |

---

## 3. STOP / KEEP / START

| STOP (by a logged decision; the reason is in §2) | KEEP | START |
|---|---|---|
| One set a month; "a set merges whole"; "no new read this month" (C-A) | The user rules: secrets and public-repo rules, GitHub CI is the gate, the Codex review form, VMs for heavy work, Mac for light work, model tiers, orchestrator writes no code, append-only DL, no force-push, no push to main, fuzz at the month end, research into the repo, weekly MODES-CHECK, DEPS-BUMP every 14 days | READ-2: head against base as 2 binaries in the gate rounds, 4 sessions (§5.5) |
| The arm switch `EP9_SET_ARM` for new sets, and the merge-head clause F1c (C-B) | M2 as the hard gate for T1 code that runs JS (09:4, 09:36) | "One binary, one read": the read of a head is also its gate read (§5.2) |
| The model price floor x1.015, the PICK rows, the words NOT RUN for a built lever (C-D) | Item 3 in the jitless build as written: wall time, `node --jitless`, same rounds | Option R for the jit build, by one DL row (§5.3) |
| "2 session intervals above" as the pass rule on ep9-x64 (C-C) | The words "MARGINAL (no gate host)" until a gate host exists (10Q:158) | The session vote: every session median on the pass side (§5.2) |
| Plans of 700-1,200 lines, one per 1-3 days; a new rule number for each lesson (C-E) | Before-data registration of every line of a read (rule 96), in a short form | A 14-day board (one file, <= 200 lines), changed by dated lines |
| DL rows above 1,500 characters; hash lists inside rows; 4-6 agent rounds per row (C-E) | The null ledger (it now gets session medians too) | 2 rows per read: PREREG and VERDICT, both made by the reader script from a fixed template |
| A pre-registration row for a smoke or a build check (C-E) | KILL for a lever that loses time; VOID for a broken session | The parallel lanes from 12-01: RT, A1, A1H, M4 items, T1 prep, M3 tail (§4) |
| Orchestrator rows V12-D3 (RT waits), V12-D14 (no T1 prep), the set tree freeze (C-F) | The strict host: ep9-x64 (EPYC 9V45), the x86 model that reads lowest | A VM job queue file per VM; arm64 works while x64 runs a timed job |
| ep9-arm64 idle beside each x64 timed job (rule 124 (4)) | Rule 13: the instruction cap +1.0% on BENCH-SET in CI | The dated debt fallback DEBT-5b (§5.4) |
| Restating H, R, k as owner items each month (C-F) | Read once: no second read of a binary, no re-word of an old read | A one-page review of this redesign on 12-07 and 12-14 (§9) |

---

## 4. The shape of the next 14 days (month 17 = 2026-12-01 to the M2 exit row, or 12-14)

### 4.1 The board (clock +0800; every date is G)

```
 date        11-30 Mon     12-01 Tue        12-02 Wed          12-03 Thu        12-04 Fri     12-05 Sat      12-06 Sun       12-07 Mon   12-08 Tue      12-09 Wed   12-10 Thu      12-11 .. 12-14
 ─────────── ───────────── ──────────────── ────────────────── ──────────────── ───────────── ────────────── ─────────────── ─────────── ────────────── ─────────── ────────────── ───────────────
 GATE lane   rows G-1..G-8 heads P and S'   SET-17 READ-2      ff merge, tag    K set PRs,    K READ-2       ff merge, tag   review 1    DEPS-BUMP-3    tail or     D-10: exit,    K2 levers or
 (CORE)      (before data) + 0-box checks   (4 sessions)       m17-p0           CI            (4 sessions)   m17-p1          (1 page)    dispatch       2nd tail    tail, or       M5 under debt;
             S' fix starts PR CI (GitHub)   VERDICT row        gate cells known               VERDICT row    gate cells                  (side branch)              DEBT-5b fires  review 2 (12-14)
                                                               │ all 16 cells pass side? ─► exit candidate ─► TAIL (about 2 days): counted fuzz 500 CPU-h on both VMs
                                                               │                                              ‖ Mac exit window ‖ Windows cells ‖ exit inputs ─► row M2-EXIT
                                                               └ no ─► the K set read is the next gate read (a new binary)
 KIT         READ-2 form   run.mjs base     (in use)           fixes only
             file (design) subjects, t0
                           rows, reader
 x64 VM      M16-FUZZ-H    builds, tests ─► NULL-1 read        SET-17 sessions  lane tests    K sessions     lane tests,     (tail: counted fuzz)        READ-2 of the bump head
 (32 vCPU)   8 h (night)   (4 sessions, night 12-01)           (4, night 12-02) uncounted fuzz (4)            uncounted fuzz
 arm64 VM    link smoke,   lane build + test queue (K set, SPEC, RT), arm64 CI-form shards ─────────────────────────────► (tail: counted fuzz) ─► lane queue
 (16 cores)  FUZZ-H lane   Fuzzilli arm64 lane proof by 12-04
 AOT lane    A1H-JOIN and TEST-SPLIT merge (side CI green) ─► A1h items 4-6 ─────────────────────────► A1 design (code cache, snapshot, ep9c --bytecode)
 RT lane     design (event loop, modules, node:* list, D5) ──────────► 2 impl roles on lane/rt ─────────────────────────────────────────────────────────►
 T1 prep     design (T1 ADR drafts, infra list) ─────────────────────► masm, code memory, unwind behind `jit` on lane/t1prep (no tier that runs JS) ──────►
 SPEC lane   M3 tail: 57 routes, 2 roles; test262 on a VM ───────────────────────────────────────────────────────────────────────────────────────────────►
 M4C lane                                     design: snapshot serializer, L1, debugger hooks ─► 1 impl role on lane/m4c ──────────────────────────────────►
 fixed dates fuzz link gate 12-04 | usage reset 12-06 00:00 | MODES-CHECK w62 by 12-06 13:45 | DEPS-BUMP-3 dispatch 12-08 | D-10 decision 12-10 24:00
```

### 4.2 What runs on each VM

| VM | First claim | Fills the free time | Rule |
|---|---|---|---|
| ep9-x64 (32 vCPU, EPYC 9V45) | timed reads: NULL-1, SET-17, the K read, the bump read. A timed job runs alone on this VM | heavy builds and tests of the GATE lane, test262 and GC stress for the lanes, uncounted fuzz when no timed job is ready within 2 h | a timed job that is ready starts within 1 h; the VM stops when its queue is empty |
| ep9-arm64 (16 cores) | the build and test queue of all lanes (agents write the job scripts; the orchestrator runs them) | the arm64 Fuzzilli lane (after the link proof), arm64 CI-form shards | it works beside every x64 timed job (2 VMs; G: they share no core); rule 124 (4) is retired |
| both, in the exit tail | the counted 500 CPU-h batch on the exit candidate (the counted campaign stays at the month end: MEM): 48 workers give 10.7 h if every worker runs (D: 512 / 48); 16-18 h on x64 alone (D: 512 / 32, 512 / 28) | - | the worker count (12 of 24 ran in month 15, M: P21 §0.4 item 6) is fixed before the tail: one job script check by 12-04 |

One queue file per VM (`S/m2/m17/queue-x64.tsv`, `queue-arm64.tsv`): job, owner lane, timed or not, state. OL M6-ORCH-1940 notes that no queue file exists today (M).

### 4.3 Roles and agents (every `agent()` names its model; MEM)

| Lane | Role | Agents (model) | Branch | Review |
|---|---|---|---|---|
| GATE | G-FIX: head P (CTOR-FIT, SHAPE-CACHE, SRC-HASH in merge form) and head S' (CHARCODE', TO-BOOL' on top), a 2-PR stack | 2 impl (opus), 1 checker (opus) | `m2m17/p`, `m2m17/s1` (`gh stack`) | `/codex:adversarial-review --model gpt-6.2-sol`, background, diff slices under 1 MB |
| GATE | G-KIT: the READ-2 carrier and reader | 1 form design (fable), 2 impl (opus), 1 checker (opus) | `m2m17/kit` | Codex, as above |
| GATE | G-K: MEGA-LEAN, NL-1, LIST-FIT, JIT-LEAN-V2 on a stack above S' | 1 design (fable), 4 impl (opus), 1 count reader for TD-5c (sonnet) | `m2m17/k-*` | Codex, as above |
| AOT | A1H: join merge follow-up, items 4-6; then the A1 design | 1 impl (opus); 1 design (fable) from 12-04 | `lane/a1` | Codex |
| RT | RT-ARCH, then RT-1, RT-2 | 1 architect (fable), 2 list research (sonnet), 2 impl (opus) from 12-03 | `lane/rt` | Codex |
| T1 prep | T1-ARCH, then T1P-1, T1P-2 | 1 architect (fable), 2 impl (opus) | `lane/t1prep` | a Claude reviewer (opus) for JIT code (MEM) |
| SPEC | M3 tail | 1 route sort (sonnet), 2 impl (opus) | `lane/spec` | Codex |
| M4C | snapshot serializer, L1, debugger hooks | 1 design (fable), 1 impl (opus) from 12-04 | `lane/m4c` | Codex |
| OPS | orchestrator: queues, pushes, tags, reads, rows from scripts, status | 1 records agent (sonnet) for the month report and the R30 index | `m2m17/prereg` | - |

Limits that stay (user rules): at most 2 compiling agents on the Mac, and only light checks there. So the build queue on ep9-arm64 and GitHub CI carry the lanes. This is the real limit of the parallel lanes (G). The GATE lane has the first claim on every limit.

Lane rule: a lane branch that changes a path of the switch list (`crates/ep9_vm`, `ep9_bytecode`, `ep9_frontend/src/bytecodegen`, `ep9_heap`, `ep9_platform`, `Cargo.lock`, the toolchain and oxc pins; M: TIE:392) merges into the month line only (a) as a READ-2 head, or (b) after the M2 exit row or the D-10 decision. Other paths (new crates, docs, tools, tests) merge when their CI is green. This replaces the set tree freeze.

### 4.4 Records and budget

| Item | Month 16 (M) | Month 17 rule |
|---|---|---|
| Plan | 995 lines, 2 audit rounds (R1H §2.10) | the board of §4.1 as one file, <= 200 lines; a change is a dated line |
| DL row | 6,558 B mean; 47,711 B max (R1H §6.4) | <= 1,500 characters; one fact per row; no hash lists (the read text holds them) |
| Rows per read | 9 rows, 170 k characters (R2G §4.1) | 2 rows (PREREG, VERDICT), made by the reader script; 1 reader check (opus), 1 round |
| Smoke or build check | an 18 KB row first (OL M6-ORCH-1945) | one line in a run table; registration only for timed reads and counted fuzz |
| Tokens | records 60%, speed code 0% (R1H §6.2) | records + plans <= 20%; if 70% of the week is used before day 5, lanes pause in this order: SPEC, M4C, RT, T1 prep; never GATE |

---

## 5. The gate decision

### 5.1 What ends M2

M2 ends by one DL row `M2-EXIT` on one tagged commit X when all lines hold:

| # | Line | Form | Change |
|---|---|---|---|
| 1 | linux-x64 items 1, 2, 6 in both builds; memory caps | as written, read by GC-4 (§5.2) on ep9-x64 | the cell rule only |
| 2 | linux-x64 item 3, **jitless build**: TS >= 1.0x `node --jitless`, wall time | **as written**, read by GC-4 | the cell rule only |
| 3 | linux-x64 item 10 and the jit-build half of item 3 (V12-D6), TS | option R: t(jit) / t(jitless) <= 1.03 in the same rounds, read only after line 2 passes (the text of DL M11-PRE-OPTION-R, with the 2 named additions of §5.3) | **G-2: R adopted** |
| 4 | macOS arm64 cells PASS in a valid window on X; Windows x64 cells by their rule | as written | none |
| 5 | items 4, 5, 7, 9; item 8: 500 counted CPU-h on X, 0 unique crashes | as written; the batch runs on both VMs | none |
| - | words of lines 1-3 | "MARGINAL (no gate host): AGREE above" (10Q:158) | none |

Not taken: a waiver (W), a move of the cell to M5 (M), the CPU-time form (C), a host change (H as a way to pass). Reasons are in §5.8.

### 5.2 Decision G-1: the gate cell rule GC-4, and "one binary, one read"

```
 GC-4 (for each linux-x64 speed cell; registered before any new session)
   read      4 VALID sessions of one binary set on ep9-x64, each with its own VM start; read once
   AGREE above   every one of the 4 session medians is on the pass side, AND the pooled interval is wholly on the pass side
                 (124 paired ratios, sorted pairs 51 and 74; D: CALC §5)
   AGREE below   the same on the fail side.   Else: NO AGREEMENT
   one binary, one read   the READ-2 read of a head (§5.5) holds node and QuickJS in the same rounds, so it is the gate read
                 of that head. A binary gets no second gate read. A cell that is not AGREE above needs a new binary (the next merge)
   printed beside it, as information, in every read: the old V13-D37 words on sessions 1-2, and the jit cell against node
```

Why (D: CALC §5; session spread from the one HOST-TIE pair, so G for its size):

| Chance of "AGREE above" (%) at a true ratio of | 0.990 | 1.000 | 1.010 | 1.020 | 1.030 |
|---|---|---|---|---|---|
| old rule, 2 sessions, jit-cell noise (session sd 1.76 pt) | 3.3 | **12.9** | 33.8 | 60.1 | 81.6 |
| GC-4, jit-cell noise | 0.7 | **6.1** | 25.6 | 56.5 | 81.7 |
| old rule, jitless-cell noise (session sd 0.58 pt) | 0.0 | 2.3 | 46.1 | 94.8 | 99.9 |
| GC-4, jitless-cell noise | 0.0 | 5.1 | 76.2 | 99.5 | 100 |

- GC-4 has a hard bound: at exact parity all 4 session medians are above with a chance of at most 1 in 16 = 6.25% (D: sign test). The old rule has no bound: its false pass grows with the session noise.
- GC-4 is not a weaker claim. It is stricter where the noise is large and it has more power where the noise is small.
- Cost: 4 sessions of about 38-51 min of rounds each (D: 25.4 min for 4 engines at HOST-TIE, TIE:12; 6-8 engines in READ-2) = about 5 h of wall with builds and VM starts (G).

Risk: the rule changes after the HOST-TIE data were seen. Held by: the registration before any new session; the old words printed beside the new ones; the bound above.

### 5.3 Decision G-2: option R for the jit build

| Point | Text |
|---|---|
| What | The jit-build TS cell of items 3 and 10 on linux-x64 reads t(jit) / t(jitless) <= 1.03 by GC-4 (every session median <= 1.03 and the pooled interval wholly <= 1.03). It is read only after the jitless cell passes as written |
| Against the registered text | The text of DL:6099 names item 10 and "both boxes". G-2 adds 2 things and says so in its row: (a) the same form for the jit-build half of item 3 (the both-builds rule V12-D6), because it is the same cell; (b) "both boxes" becomes the 4 sessions of GC-4. These answer the 2 open points of R2G §5.2 (G-R) |
| Today | 1.026 [1.018-1.034] / 1.011 [1.003-1.014] (D: CALC §3 from TIE:363). The medians are on the pass side; the session-1 interval is not |
| Why | (1) The jit build is T0 with profiling on. Item 10 protects one thing: profiling must not make T0 slow. R reads that thing directly. (2) The cell against node mixes that cost with 1.76 pt of session noise. (3) No lever in the list acts on the jit build alone, except JIT-LEAN-V2 at x1.0018 (G: R3E §3). (4) The text is from 2026-11-22, 8 days before the data that make it needed (M: DL:6099) |
| What it gives up | The claim "the jit build is >= `node --jitless` on TS, x86". The status line reads "jit build: within 3% of the jitless build (option R)", never "parity". The cell against node stays in every read text |
| Risk | T1 and T2 sit on a T0 that can be up to 3% under node --jitless on one workload on one CPU model. The RK1 trigger is Octane-7 below 1.0x QuickJS; it reads 1.92x (M: TIE:27). One DL row takes R back |
| Chance | The R cell passes GC-4 at 47% with 1.0 pt of room and at 89% with 2.0 pt (D: CALC §5, R-cell noise). After S' the room is about 1.5 pt (G). JIT-LEAN-V2 adds about 0.2 pt (G) |

### 5.4 Decision G-3: the open cell is not parity debt now; a dated fallback is registered

**By the existing rule the answer is no** (M: R2G §1.5). 09 §5 is the escape valve of gate 2 (the 0.8 floor of the 7 kernels) only, and 09:265 names the TS gate as a must-pass before M5. I do not stretch that rule. The jitless cell is expected to pass after S' (§2.3), and the lanes of §4 remove most of the cost of waiting.

**DEBT-5b (registered now, before any new data; it fires only by its date):**

```
 fires    2026-12-10 24:00, if the jitless TS cell is not AGREE above (GC-4) on a merged head
 floor    all 4 session medians of that cell >= 0.980; items 1, 2, 6 and the memory caps AGREE above on ep9-x64;
          the Mac cells PASS at the newest valid window.   Floor not met: it does not fire; the GATE lane goes on
 effect   one dated exception to 09:265: M5 work (T1 code that runs JS, S2b, RX2, A3) may start
 M2       stays OPEN in every status: "M2 OPEN: x86 TS jitless 0.9xx on EPYC 9V45; M5 started under DEBT-5b"
 needs    a root-cause ADR (named load: 4 dependent loads against 1; IPC on Zen 5; R3E §1.3), written before it fires
 due      M5 exit, read in the jitless build by GC-4 (the 09 §5.3 form); 1 GATE role stays on the cell until then
 owner    the status of 11-30 states the row and its date; the owner can stop it with one word before 12-10
```

Risk: a JIT tier on a base that is 0-2% under parity on one workload. This is not the "slow base" of RK1 (G). The row makes no parity claim, so it cannot make a false one.

### 5.5 Decision G-4: the merge read form READ-2

```
 carrier   the gate runner (tools/bench/cross/run.mjs). It already runs 2 ep9 subjects in the same paired rounds
           (M: run.mjs:116-119, :248). READ-2 adds base subjects and 2 watch rows (t0-branchy, t0-loop).
 engines   head H (and a second head H2), base B, each in both builds; node --jitless; QuickJS
 sessions  4, each with its own VM start; 31 rounds; read once
 heads     H is the tip commit of a PR stack with green GitHub CI. A MERGE word fast-forwards the month line to that
           commit and tags it. So the read binary is the merged binary: no arm switch, no merge-head clause, no transfer model

 words (per head; the largest registered head that reads MERGE merges)
   VOID      a session check fails (check.mjs). At most 1 replacement session per read
   KILL      TS jitless H / B: pooled median > 0.995
   STOP      a guard cell is FLAG and its pooled median is above 1.020.   Or a net line fails
   MERGE     D1 TS jitless H / B: pooled median <= 0.990, pooled interval wholly below 1.000, every session median below 1.000
             D2 TS jit H / B: pooled median <= 1.000
             and no STOP
   FLAG      a guard cell (14 kernel rows + 2 watch rows, 2 builds): pooled median > L, AND sorted pair R above 1.000
             (R = the F1 rank for 124 pairs at the cell count), AND at least 3 of 4 session medians above 1.005.
             A FLAG does not stop the merge. It opens a fix route with a due date (the next read)
   net lines N1 the gate cells of H for items 1, 2, 6 and the memory caps do not leave the pass side
             N2 the geomean of H / B over all guard cells <= 1.003
             N3 no row of H / first base (tag m15-p0) above 1.030 (the sum cap of FLAG costs)
   L         1.010, or 1 + 3 x (the pooled sd of the null cells of NULL-1), if that is larger
 gate      the cells of H against node and QuickJS in the same 4 sessions are the gate read of H (GC-4)
 fallback carrier (if the new subjects are not VALID by 12-02 18:00): the proven Path B kit with no code change,
           head in the --ep9 slot and base in the --ep9-jitless slot, one build kind per run (G)
```

What the levels do (D: CALC §6; A/A pair noise of the 4 ep9-x64 null sessions; 14 cells; a 2-binary read can be noisier, so NULL-1 reads it):

| Case | Old F1b: set dead | READ-2: FLAG (a route) | READ-2: STOP |
|---|---|---|---|
| no true cost, A/A noise only | 0.0% | 0.0% | 0.0% |
| no true cost, a jump of 1.34% in 2 sessions, 1 in 28 cells | **21.4%** | 0.9% | 0.0% |
| no true cost, a jump of 2.6% in 1 session, 1 in 56 | **14.8%** | 0.1% | 0.0% |
| true cost +1.0% on t0-branchy jitless / raytrace jit | 42% / 38% | 57% / 32% | 0% |
| true cost +1.5% | 87% / 100% | 99% / 100% | 5% / 0% |
| true cost +2.0% | 98% / 100% | 100% | 59% / 32% |
| true cost +2.5% | 100% | 100% | 99% / 100% |

Risk: a true cost of 1.0-2.0% on one row can merge. It is not hidden: it is a FLAG with a route, the gate cell of that row is read in the same sessions, and N2 and N3 cap the sum. Every kernel row is 5% or more above parity with node, except raytrace (jit 0.986 / 0.991, jitless 1.007 / 1.011). The line of a single kernel is the 0.8 floor; the geomean line reads 1.14-1.19 (M: TIE:28, :40-46, :84, :96-102).

### 5.6 Decision G-5: the guard levels and tau

- **Do not move the level by tau.** tau on ep9-x64 is 0.0011 and the pooled null sd is 0.0021 (D: R2G §3.1, §3.3). A level from tau would be tighter than 1.010 (3 sd = 1.006). It would fail more good sets.
- **The missing noise term is the session.** A/A cells (one binary, two arms on the same paths) cannot show it. Cells between 2 binaries or 2 arms on other paths can: 16 of 60 HOST-TIE cells, and raytrace jit in SET-16 (D: CALC §4; R2G §3.5).
- **So the fix is the session count and the vote** (4 sessions, 3 of 4), and **what a guard word does** (a route or a smaller head, not the death of the set).
- tau of record moves to the host value 0.0011 (line (7) of DL M16-PRE-MONTH17; D: R2G §3.1). It feeds no word.
- The ledger gets a new column from month 17: the 4 session medians of each null cell. NULL-1 gives the first lines.

### 5.7 Decisions G-6 to G-8

| ID | Decision | Why | Risk, and how it is held |
|---|---|---|---|
| G-6 | No model price gate before a read. A built lever joins the next stack. The read decides | ALLOC-SET: model x1.0147, read x1.036 (M) | more reads of small levers; held by the stack form (one read per stack) and KILL |
| G-7 | The lanes start now: V12-D3, V12-D14 and the set tree freeze are retired by one row. T1 code that runs JS stays blocked (09:36) | PLAN allows the lanes (M: R4R §3.3) | tokens and compile slots; held by the pause order of §4.4 and the lane rule of §4.3 |
| G-8 | The record form of §4.4; rules 93-125 of the read forms are replaced by the READ-2 form file (one page). The row lists the replaced rules by number | C-E | a missed record defect; held by one reader check per row and by the read text in the repo |

### 5.8 Options not taken, and why

| Option | Why not |
|---|---|
| Carry the cell as parity debt now (W, M) | not allowed by 09 §5; and a pass of the jitless cell is likely within days (§2.3). Kept as the dated fallback only |
| CPU-time form (C) | users see wall time; node helper threads are real work; and the CPU cells do not pass on ep9-x64 either (M: TIE:286, :316) |
| Gate host EPYC 7763 (H) | it reads about 5 pt higher (M: R1H §3.2). A host picked for its result is a false claim. A bare-metal host stays an owner purchase; it would turn "MARGINAL" into "PASS", and READ-2 does not need it |
| Pool SET-15 read 2 and SET-16 read 1 and merge now (M-3) | a choice after data on an old read; it breaks "read once". SET-17 is a new binary with a registered form, and it costs 2 days |
| k 8 | both STRONG cells are in the 8 cells (D: R2G §5.4) |
| Read SET-17 under F1b again | about 21% false death again, and no P fallback |

---

## 6. The first 10 actions, in order

| # | When | Action | Owner (model) |
|---|---|---|---|
| 1 | 11-30 | Write and push DL rows G-1 to G-8 and DEBT-5b on `m2m17/prereg`, before any new session. Each row <= 1,500 characters. The rows say that the HOST-TIE and SET-16 data were seen | workflow: 1 writer (opus), 1 checker (opus), 1 round; the orchestrator pushes |
| 2 | 11-30 | Close month 16 in the short form: the HOST-TIE row (information), the month-16 report (<= 150 lines), the status to the owner (the decisions and the 12-10 date; no question) | orchestrator; 1 records agent (sonnet) |
| 3 | 11-30 night | VMs: the fuzz link smoke on ep9-arm64, then M16-FUZZ-H on both VMs for 8 h (one line per run in the run table) | orchestrator |
| 4 | 11-30 to 12-01 | Merge A1H-JOIN (8d5b7fd9) and TEST-SPLIT (7f93cb72) into the line when their side CI is green (M: OL M6-ORCH-1947). The new line head L is the base B of SET-17 | orchestrator |
| 5 | 11-30 to 12-02 | G-FIX: the stack P, then S' (CHARCODE' with the test after the host test; TO-BOOL' with the cell test in the cold body; R3E §2.5), in merge form with no arm switch. 0-box checks: the disasm diff of the handlers, the ic-stats counts, release-profile tests. Then GitHub CI on both tips | workflow G-FIX: 2 impl + 1 checker (opus); Codex review in the background |
| 6 | 11-30 to 12-01 | G-KIT: the READ-2 form file (one page, from §5.2 and §5.5), the base subjects and 2 watch rows in `run.mjs`, the reader (session cells, pooled cells, words, the 2 DL rows), tests with the fake engines, the base+pad build | workflow G-KIT: 1 design (fable), 2 impl + 1 checker (opus) |
| 7 | 12-01 night | NULL-1 on ep9-x64: L, L+pad and the `m15-p0` binary, both builds, node, QuickJS; 4 sessions. Sessions 1-2 share one VM start and sessions 3-4 have their own, so the read splits the VM-start effect from the session effect. It proves the kit, sets L of §5.5, reads the session spread from 6 sessions with HOST-TIE, and checks that A1H-JOIN costs nothing | orchestrator (the job); reader script |
| 8 | 12-01 | Start the lanes: RT-ARCH, T1-ARCH and the M4C design (fable); the SPEC route sort (sonnet) and 2 SPEC roles (opus); the K set stack above S' (MEGA-LEAN, NL-1, LIST-FIT, JIT-LEAN-V2) with TD-5c | workflows per §4.3 |
| 9 | 12-02 | SET-17 READ-2: PREREG row from the script, 4 sessions, the read once, VERDICT row. MERGE: fast-forward the line to the head, tag `m17-p0`, run the tag CI | orchestrator; 1 reader check (opus) |
| 10 | 12-03 | Read the gate cells of the merged head. All 16 on the pass side: tag the exit candidate and start the tail (counted fuzz on both VMs, Mac window, Windows cells, exit inputs). Else: the K read on 12-05 is the next gate read | orchestrator |

---

## 7. The running items

| Item | State (M: OL M6-ORCH-1941 to -1947) | What happens |
|---|---|---|
| HOST-TIE s2 | done; both sessions VALID; box-h 0.71 + 0.69 | one short DL row (information). Its cells are the ep9-x64 base of every later move. Its 2 sessions join NULL-1 for the session spread |
| The fz-arm64 link gate | the row draft is 18 KB and is held (-1945); gate date 12-04 | the 60 s smoke is a build check: one line in the run table, no pre-registration row. Run it tonight. The draft is not committed. The lane proof by 12-04 stays; the counted batch of the exit tail needs this lane |
| A1H-JOIN and TEST-SPLIT prep | both heads pushed; one side CI each runs (-1947) | merge both when CI is green (action 4), before the SET-17 base is cut. Then A1h items 4-6 start in the AOT lane. NULL-1 checks the join against `m15-p0` |
| DEPS-BUMP-3 on 12-08 | a user cadence; dispatch 12-08 | dispatch on 12-08 on its side branch (oxc first). It merges as a READ-2 head (no gain is asked; STOP and the net lines apply). It never merges between an exit-candidate tag and the M2 exit row, because a pin change reopens the exit inputs (route FORK-HASH-EXIT-INPUTS). JUMP-INVERT opens after its merge |
| M16-FUZZ-H | not run yet | tonight, 8 h, both VMs, uncounted (action 3). The month tasks ended with the SET-16 end row, so the user rule holds |
| R30 | not written | R30 = this redesign round: r1 to r4, the 3 designs, the judge file and the synthesis as `docs/research/30-*` with the scripts as artifacts and one index row (the user rule "research into repo") |
| Plan v22 | not written | not written as a plan. The board of §4.1 is plan v22 (<= 200 lines). The lines of DL M16-PRE-MONTH17 are answered in one row: line (4) "k and H first" is overridden by the new facts of R2G §5.4 and HOST-TIE; line (7) applies (tau 0.0011) |
| The month-16 end | the end row is public (7a1b72cc) | the short close of action 2. No `m16` tag exists, so no exit-inputs dispatch |
| MEGA-LEAN design start | waits for the redesign (-1944) | starts 12-01 in the K set (action 8) |
| SWEEP-LEAN x86 line | NOT READ 3 times (R1H §7 L8) | closed as "not pursued in M2"; it is not in the K set |
| The 2 product items of SET-15 (the CHARCODE stack-limit word, the CTOR-FIT leave rule) | open (P21 §10.2) | they stay open as stated. They do not block the merge. The VERDICT row names them |

---

## 8. Risks, and how each is held

| # | Risk | Size | Held by |
|---|---|---|---|
| 1 | A false parity claim | the main risk of any gate change | the jitless cell as written, wall time; GC-4 bound 6.25% at exact parity; the strict host kept; the words "MARGINAL (no gate host)"; R words "within 3% of the jitless build"; DEBT-5b keeps M2 OPEN |
| 2 | A moved goal post: G-1, G-2 and G-4 come after the HOST-TIE and SET-16 data | real | all rows before any new session; R's text is from 11-22 and its 2 additions are named; the old words are printed in every read; no old read is re-worded; one binary, one read |
| 3 | The 2-binary form adds layout noise to the guard cells | not measured (G) | NULL-1 (L against L+pad) sets L; a FLAG is a route, not a stop; STOP needs 2.0% and 3 of 4 sessions |
| 4 | A kit defect makes a VOID read (as in month 15) | 1-2 days | fake-engine tests; NULL-1 runs the kit before SET-17; the fallback carrier with no code change |
| 5 | S' gives less than S, or t is low | the jit cell against node may stay below | head P as the floor of the read; the K set; R does not depend on t for the jit build; D-10 |
| 6 | The session spread is larger than the one HOST-TIE pair shows | G | GC-4 does not assume a size; NULL-1 gives 4 more sessions; target medians are 1.02 or more, not 1.000 |
| 7 | A small real cost merges and adds up | 1-2% per row | FLAG routes with a due read; N2 and N3; the gate cell of each row in each read; rule 13 in CI |
| 8 | The lanes take tokens, compile slots and CI time from the GATE lane | 3 usage stops in 9 days before (M: R4R §2.3) | GATE has the first claim; the pause order of §4.4; lane branches; the arm64 build queue |
| 9 | The orchestrator is the only azbox user and the only pusher | a queue | queue files; rows from scripts; the 1 h start rule for timed jobs |
| 10 | DEBT-5b starts T1 on a base under parity | 0-2% on one workload (G) | the floor 0.980; the due point; 1 GATE role stays; the owner can stop it |
| 11 | The counted fuzz batch runs with half its workers, or arm64 does not link | tail +1 day | the worker check and the link proof by 12-04 |
| 12 | DEPS-BUMP-3 changes every binary in the middle of the tail | reopens the exit inputs | the merge rule of §7 |

---

## 9. The measures of success, and the kill rule of this redesign

| Measure | Was (M) | Target | By |
|---|---|---|---|
| Speed merges on the line | 0 since 11-26 | >= 1 (head P or S') | 12-03 24:00 |
| Gate cells of a merged head on ep9-x64 | none | first GC-4 read | 12-03 |
| TS jitless cell | 0.977 / 0.985, AGREE below | 4 session medians >= 1.000 (aim: >= 1.020) | 12-06 |
| TS jit cell in the R form | 1.026 / 1.011 | 4 session medians <= 1.030 | 12-06 |
| M2 | open 24.6 days | the M2-EXIT row; or the tail runs with a date; or DEBT-5b fires | 12-10 |
| Wall time of a read, from green CI to the VERDICT row | 21 h 43 min | <= 8 h | each read |
| Agents and tokens per read | 79; 17.3 M | <= 8; <= 2 M | each read |
| DL characters per read | 170 k in 9 rows | <= 3 k in 2 rows | each read |
| Records + plans share of tokens | 60% + 9% (month 16) | <= 20% | review 1, review 2 |
| Engine share of added bytes | 0% (month 16) | >= 50% | 12-14 |
| Lanes | 0 lanes beside the gate | A1H-JOIN merged by 12-02; first merged PR of RT and of T1 prep by 12-07; 15 of 57 M3 routes closed by 12-14 | as named |
| A timed job that is ready waits | up to 19 h | <= 1 h | always |

**The kill rule of this redesign.**

| ID | Line | Then |
|---|---|---|
| K1 | no speed merge on the line by 12-04 24:00 | READ-2 has failed like F1b. Stop new read forms. DEBT-5b is read at once, not on 12-10; the speed work goes on as debt work beside M5 |
| K2 | the gate cells of the merged S' head show the jitless cell with 2 or more session medians below 1.000, and the K read (12-05) does not lift it | the same as K1 on 12-06 |
| K3 | a merged head moves a gate cell of items 1, 2, 6 or a memory cap off the pass side | revert that merge by a revert commit (no force-push); the head comes back only with a fix |
| K4 | a usage stop before 12-05, or records + plans above 35% at review 1 | pause the lanes in the order of §4.4; cut the row form again |
| K5 | NULL-1 shows a null 2-binary cell (L+pad against L) with a pooled median above 1.010 | the 2-binary guard is coarse: L and the STOP level rise by the rule of §5.5. If L is above 1.020, each head is built with 2 pads and both builds run, so the layout draw is inside the cell; SET-17 moves by at most 1 day |
| review | 12-07 and 12-14: one page each, the table above with the measured values | 12-14: keep, change or end this redesign by one DL row |

---

## 10. Limits and not verified

1. The session spread (1.76 pt jit, 0.58 pt jitless, 1.01 pt for the R cell) comes from one pair of sessions (D on M: CALC §1). It is a size guess, not a rate.
2. t on ep9-x64 is a guess (0.8-1.0). No gate read after a merge exists on this host.
3. The S' gain (x1.058 / x1.057) is the estimate of R3E §4.1 (G). The K set values are G.
4. The guard table of §5.5 uses A/A residuals of the arm form. The 2-binary form can be noisier (risk 3).
5. I did not read the Path B kit scripts on the scratch disk, only `run.mjs` in the repo. The cost of the base subjects (1 agent-day) is G.
6. I did not check whether the release build embeds the commit sha. The fast-forward merge keeps the commit, so the read binary and the tagged binary come from the same commit in both cases.
7. The weekly token limit is not a known number here. The pause order holds for any value.
8. Every date of §4.1 is G. The chance of an M2 exit row by 12-10 is about 50% (G): a merge by 12-03 (85%), the jitless cell AGREE above by 12-06 (75%), the R cell and the tail in time (75%).

---

## Appendix. The script (python3 -I, stdlib only)

Run: `python3 -I d1calc.py` (about 1 min). It reads TIE, the null ledger by `git show`, and `null-ledger-read-1.tsv`. Its output is the source of every "CALC" number.

```python
# d1-gate calc (python3 -I, stdlib only). Inputs: compare.txt (HOST-TIE), the null ledger (git show), null-ledger-read-1.tsv.
import subprocess, random, statistics as st, re
from math import comb, log, exp, sqrt
REPO="<the ep9 checkout>"
S="<the scratch root>"
CMP=S+"/m2/m16/pathb-port/tie/compare.txt"
NL1=S+"/m2/m16/kit-r3/reads/null-ledger-read-1.tsv"
def med(v):
    v=sorted(v); n=len(v); return v[n//2] if n%2 else (v[n//2-1]+v[n//2])/2
def binrank(n,a):
    best=0
    for r in range(1,n+1):
        if sum(comb(n,i) for i in range(r))/2**n<=a: best=r
    return best
# ---- 1. HOST-TIE cells (compare.txt:29, :85, H2 :363)
tie={"jit":((0.951,0.942,0.962),(0.975,0.972,0.978)),"jitless":((0.977,0.968,0.986),(0.985,0.980,0.990))}
print("1. HOST-TIE need (1 / value), ep9-x64, tag m15-p0")
for b,(s1,s2) in tie.items():
    print(f"   {b:7s} low ends {s1[1]:.3f} / {s2[1]:.3f} -> need x{1/s1[1]:.4f} / x{1/s2[1]:.4f}; medians {s1[0]:.3f} / {s2[0]:.3f} -> x{1/s1[0]:.4f} / x{1/s2[0]:.4f}; mean median {exp((log(s1[0])+log(s2[0]))/2):.4f}; session sd (ln diff / sqrt 2) {abs(log(s2[0]/s1[0]))/sqrt(2):.4f}")
# ---- 2. projections: value after = value x gain^t
gains={"P only (M)":(1/0.9632,1/0.9651),"S as read (M)":(1/0.9391,1/0.9417),"S' est. (G)":(1.0583,1.0566),"S' + K set (G)":(1.0738,1.0720),"S' + K anchored (G)":(1.0583*1.022,1.0566*1.022)}
print("2. after a merge: session 1 / session 2, low end and (median); t = share of the A/B gain that reaches the gate cell")
for name,(gj,gl) in gains.items():
    for t in (0.66,0.8,1.0):
        out=[]
        for b,g in (("jit",gj),("jitless",gl)):
            s1,s2=tie[b]; f=exp(t*log(g))
            out.append(f"{b} low {s1[1]*f:.3f}/{s2[1]*f:.3f} med {s1[0]*f:.3f}/{s2[0]*f:.3f}")
        print(f"   {name:20s} t {t:.2f}: "+"; ".join(out))
print("   t needed for the worst jitless MEDIAN (0.977) to reach 1.000 / 1.010:")
for name,(gj,gl) in gains.items():
    print(f"   {name:20s} {log(1/0.977)/log(gl):.2f} / {log(1.010/0.977)/log(gl):.2f};  worst jit median (0.951) to 1.000: {log(1/0.951)/log(gj):.2f}")
# ---- 3. option R cell from H2 (compare.txt:363): t(jitless)/t(jit) TS
for nm,(m,lo,hi) in (("s1",(0.975,0.967,0.982)),("s2",(0.989,0.986,0.997))):
    print(f"3. option R cell {nm}: t(jit)/t(jitless) = {1/m:.3f} [{1/hi:.3f}-{1/lo:.3f}] (line <= 1.030)")
# ---- 4. count the cells with disjoint session intervals (overlap NO) in compare.txt
txt=open(CMP).read().splitlines()
sec=None; cnt={}
for l in txt:
    if l.startswith("## "): sec=l[3:5]
    p=[x.strip() for x in l.split("|")]
    if sec in ("A.","D.","C.") and len(p)==7 and p[0] in ("jit","jitless") and p[6] in ("yes","NO"):
        k=(sec,p[0]); c=cnt.setdefault(k,[0,0]); c[0]+=1; c[1]+=(p[6]=="NO")
print("4. cells whose 2 session intervals do not overlap (same binaries, same VM):")
for k,(n,no) in sorted(cnt.items()): print(f"   group {k[0]} {k[1]:7s}: {no} of {n}")
dn=sum(v[1] for k,v in cnt.items() if k[0]=="D."); dt=sum(v[0] for k,v in cnt.items() if k[0]=="D.")
print(f"   group D total: {dn} of {dt} = {100*dn/dt:.0f}%")
# ---- 5. gate read forms under session noise
def widthfac(n,a,b,N=20000,seed=3):
    r=random.Random(seed); W=[]
    for _ in range(N):
        x=sorted(r.gauss(0,1) for _ in range(n)); W.append(x[b-1]-x[a-1])
    return st.mean(W)
wf=widthfac(31,10,22)
LO124=binrank(124,0.025)
print(f"5. gate read forms. width factor n31 ranks 10-22 = {wf:.3f} sigma; n124 interval ranks {LO124} and {125-LO124}")
def gate(true,sb,sw,N=20000,seed=9):
    r=random.Random(seed); old=new=new5=0
    for _ in range(N):
        ss=[]
        for s in range(5):
            o=r.gauss(0,sb); ss.append(sorted(true+o+r.gauss(0,sw) for _ in range(31)))
        # V13-D37: 2 sessions, each interval low end (rank 10) >= 0
        if ss[0][9]>=0 and ss[1][9]>=0: old+=1
        # GC-4: 4 sessions, each session median >= 0 and pooled rank-LO124 >= 0
        pool=sorted(x for s in ss[:4] for x in s)
        if all(s[15]>=0 for s in ss[:4]) and pool[LO124-1]>=0: new+=1
    return 100*old/N,100*new/N
for lab,sb,width in (("jit cell (session sd 0.0176, mean width 0.013)",0.0176,0.013),("jitless cell (session sd 0.0058, mean width 0.014)",0.0058,0.014),("R cell jit/jitless (session sd 0.0101, mean width 0.012)",0.0101,0.012),("no session noise (width 0.013)",0.0,0.013)):
    sw=width/wf; print(f"   {lab}: pair sd {sw:.4f}")
    print("      true ratio      "+"  ".join(f"{t:5.3f}" for t in (0.99,1.00,1.01,1.02,1.03,1.04,1.05)))
    a=[gate(log(t),sb,sw) for t in (0.99,1.00,1.01,1.02,1.03,1.04,1.05)]
    print("      V13-D37 2 sess  "+"  ".join(f"{x[0]:5.1f}" for x in a))
    print("      GC-4    4 sess  "+"  ".join(f"{x[1]:5.1f}" for x in a))
# ---- 6. guard forms on the ep9-x64 A/A residuals (the r2 method)
led=subprocess.run(["git","-C",REPO,"show","origin/m2/m16:docs/measurements/ab-null-ledger.tsv"],capture_output=True,text=True,check=True).stdout.splitlines()
r1=open(NL1).read().splitlines()
def parse(lines):
    out=[]
    for l in lines[1:]:
        p=l.split("\t"); w=p[4].split()
        out.append(dict(boxes=p[5],n=int(p[6]),pairs=None if p[11]=="not kept" else [log(float(x)) for x in p[11].split(",")],row=w[0],build="jitless" if "jitless" in w else "jit"))
    return out
C=parse(led)+parse(r1); assert len(C)==124
G=["t0-branchy","deltablue","raytrace","richards","splay","octane-splay","earley-boyer"]; RB=[(r,b) for r in G for b in ("jit","jitless")]
BX=["ep9-x64-m15-set-2","ep9-x64-m15-set-3","ep9-x64-m16-set-1","ep9-x64-m16-set-2"]
P={(c["boxes"],c["row"],c["build"]):c["pairs"] for c in C if c["boxes"] in BX}
RES={rb:[x-med(P[(bx,)+rb]) for bx in BX for x in P[(bx,)+rb]] for rb in RB}
R62=binrank(62,0.025/14); R124=binrank(124,0.025/14)
L10=log(1.010); L05=log(1.005); L20=log(1.020)
print(f"6. guard forms. R(62,k14) {R62}; R(124,k14) {R124}")
def guard(pj=0.0,jsize=0.0,jkind="alloc",true=None,N=3000,seed=11,tau=0.0011):
    r=random.Random(seed); f1=fl=sp=0
    for _ in range(N):
        a1=a2=a3=False
        for rb in RB:
            base=(true or {}).get(rb,0.0)
            def J(): return ((1 if r.random()<0.5 else -1)*jsize) if (pj and r.random()<pj) else 0.0
            ss=[]
            if jkind=="alloc":
                for al in range(2):
                    j=J()
                    for s in range(2):
                        o=base+j+r.gauss(0,tau); ss.append([o+x for x in r.choices(RES[rb],k=31)])
            else:
                for s in range(4):
                    o=base+J()+r.gauss(0,tau); ss.append([o+x for x in r.choices(RES[rb],k=31)])
            two=sorted(ss[0]+ss[1])
            if med(two)>L10 and two[R62-1]>0: a1=True           # F1b STRONG on the first 2 sessions
            four=sorted(x for s in ss for x in s); m=med(four)
            votes=sum(med(s)>L05 for s in ss)
            if m>L10 and four[R124-1]>0 and votes>=3:
                a2=True
                if m>L20: a3=True
        f1+=a1; fl+=a2; sp+=a3
    return 100*f1/N,100*fl/N,100*sp/N
print("   no true cost: P(>=1 of 14 cells), %:   F1b STRONG (set dies) | READ-2 FLAG (cost noted) | READ-2 STOP (head not merged)")
for lab,kw in (("A/A noise only, tau 0.0011",dict()),
               ("jump 1.34% per block of 2 sessions, p 1/28",dict(pj=1/28,jsize=log(1.0134),jkind="alloc")),
               ("jump 1.34% per block of 2 sessions, p 0.183",dict(pj=0.183,jsize=log(1.0134),jkind="alloc")),
               ("jump 2.6% per session, p 1/56",dict(pj=1/56,jsize=log(1.026),jkind="session")),
               ("jump 2.6% per session, p 0.095",dict(pj=0.095,jsize=log(1.026),jkind="session"))):
    a,b,c=guard(**kw); print(f"   {lab:38s} {a:5.1f} | {b:5.1f} | {c:5.1f}")
print("   one cell with a true cost (A/A noise, tau 0.0011): F1b STRONG | READ-2 FLAG | READ-2 STOP, %")
for rb in (("t0-branchy","jitless"),("raytrace","jit")):
    for d in (0.0066,0.010,0.015,0.020,0.025,0.030):
        a,b,c=guard(true={rb:log(1+d)},N=1500,seed=14); print(f"   {rb[0]:10s} {rb[1]:7s} +{100*d:.2f}%: {a:5.1f} | {b:5.1f} | {c:5.1f}")
```

Output (2026-11-30):

```
1. HOST-TIE need (1 / value), ep9-x64, tag m15-p0
   jit     low ends 0.942 / 0.972 -> need x1.0616 / x1.0288; medians 0.951 / 0.975 -> x1.0515 / x1.0256; mean median 0.9629; session sd (ln diff / sqrt 2) 0.0176
   jitless low ends 0.968 / 0.980 -> need x1.0331 / x1.0204; medians 0.977 / 0.985 -> x1.0235 / x1.0152; mean median 0.9810; session sd (ln diff / sqrt 2) 0.0058
2. after a merge: session 1 / session 2, low end and (median); t = share of the A/B gain that reaches the gate cell
   P only (M)           t 0.66: jit low 0.966/0.996 med 0.975/0.999; jitless low 0.991/1.003 med 1.000/1.008
   P only (M)           t 0.80: jit low 0.971/1.002 med 0.980/1.005; jitless low 0.996/1.008 med 1.005/1.013
   P only (M)           t 1.00: jit low 0.978/1.009 med 0.987/1.012; jitless low 1.003/1.015 med 1.012/1.021
   S as read (M)        t 0.66: jit low 0.982/1.013 med 0.991/1.016; jitless low 1.007/1.020 med 1.017/1.025
   S as read (M)        t 0.80: jit low 0.991/1.022 med 1.000/1.025; jitless low 1.016/1.028 med 1.025/1.033
   S as read (M)        t 1.00: jit low 1.003/1.035 med 1.013/1.038; jitless low 1.028/1.041 med 1.037/1.046
   S' est. (G)          t 0.66: jit low 0.978/1.009 med 0.987/1.012; jitless low 1.004/1.016 med 1.013/1.021
   S' est. (G)          t 0.80: jit low 0.986/1.017 med 0.995/1.020; jitless low 1.012/1.024 med 1.021/1.029
   S' est. (G)          t 1.00: jit low 0.997/1.029 med 1.006/1.032; jitless low 1.023/1.035 med 1.032/1.041
   S' + K set (G)       t 0.66: jit low 0.987/1.019 med 0.997/1.022; jitless low 1.013/1.026 med 1.023/1.031
   S' + K set (G)       t 0.80: jit low 0.997/1.029 med 1.007/1.032; jitless low 1.023/1.036 med 1.033/1.041
   S' + K set (G)       t 1.00: jit low 1.012/1.044 med 1.021/1.047; jitless low 1.038/1.051 med 1.047/1.056
   S' + K anchored (G)  t 0.66: jit low 0.992/1.024 med 1.002/1.027; jitless low 1.018/1.031 med 1.028/1.036
   S' + K anchored (G)  t 0.80: jit low 1.003/1.035 med 1.013/1.038; jitless low 1.029/1.042 med 1.039/1.047
   S' + K anchored (G)  t 1.00: jit low 1.019/1.051 med 1.029/1.055; jitless low 1.045/1.058 med 1.055/1.064
   t needed for the worst jitless MEDIAN (0.977) to reach 1.000 / 1.010:
   P only (M)           0.66 / 0.94;  worst jit median (0.951) to 1.000: 1.34
   S as read (M)        0.39 / 0.55;  worst jit median (0.951) to 1.000: 0.80
   S' est. (G)          0.42 / 0.60;  worst jit median (0.951) to 1.000: 0.89
   S' + K set (G)       0.33 / 0.48;  worst jit median (0.951) to 1.000: 0.71
   S' + K anchored (G)  0.30 / 0.43;  worst jit median (0.951) to 1.000: 0.64
3. option R cell s1: t(jit)/t(jitless) = 1.026 [1.018-1.034] (line <= 1.030)
3. option R cell s2: t(jit)/t(jitless) = 1.011 [1.003-1.014] (line <= 1.030)
4. cells whose 2 session intervals do not overlap (same binaries, same VM):
   group A. jit    : 3 of 4
   group A. jitless: 1 of 4
   group C. jit    : 2 of 7
   group C. jitless: 1 of 7
   group D. jit    : 12 of 30
   group D. jitless: 4 of 30
   group D total: 16 of 60 = 27%
5. gate read forms. width factor n31 ranks 10-22 = 1.010 sigma; n124 interval ranks 51 and 74
   jit cell (session sd 0.0176, mean width 0.013): pair sd 0.0129
      true ratio      0.990  1.000  1.010  1.020  1.030  1.040  1.050
      V13-D37 2 sess    3.3   12.9   33.8   60.1   81.6   93.5   98.2
      GC-4    4 sess    0.7    6.1   25.6   56.5   81.7   94.4   98.7
   jitless cell (session sd 0.0058, mean width 0.014): pair sd 0.0139
      true ratio      0.990  1.000  1.010  1.020  1.030  1.040  1.050
      V13-D37 2 sess    0.0    2.3   46.1   94.8   99.9  100.0  100.0
      GC-4    4 sess    0.0    5.1   76.2   99.5  100.0  100.0  100.0
   R cell jit/jitless (session sd 0.0101, mean width 0.012): pair sd 0.0119
      true ratio      0.990  1.000  1.010  1.020  1.030  1.040  1.050
      V13-D37 2 sess    0.5    8.2   42.4   82.4   97.6   99.8  100.0
      GC-4    4 sess    0.1    6.0   47.2   88.7   99.1   99.9  100.0
   no session noise (width 0.013): pair sd 0.0129
      true ratio      0.990  1.000  1.010  1.020  1.030  1.040  1.050
      V13-D37 2 sess    0.0    0.0   76.3  100.0  100.0  100.0  100.0
      GC-4    4 sess    0.0    1.3   99.9  100.0  100.0  100.0  100.0
6. guard forms. R(62,k14) 20; R(124,k14) 46
   no true cost: P(>=1 of 14 cells), %:   F1b STRONG (set dies) | READ-2 FLAG (cost noted) | READ-2 STOP (head not merged)
   A/A noise only, tau 0.0011               0.0 |   0.0 |   0.0
   jump 1.34% per block of 2 sessions, p 1/28  21.4 |   0.9 |   0.0
   jump 1.34% per block of 2 sessions, p 0.183  74.1 |  14.0 |   0.0
   jump 2.6% per session, p 1/56           14.8 |   0.1 |   0.0
   jump 2.6% per session, p 0.095          55.9 |   2.0 |   0.5
   one cell with a true cost (A/A noise, tau 0.0011): F1b STRONG | READ-2 FLAG | READ-2 STOP, %
   t0-branchy jitless +0.66%:  10.3 |   8.4 |   0.0
   t0-branchy jitless +1.00%:  41.8 |  57.1 |   0.0
   t0-branchy jitless +1.50%:  86.7 |  99.1 |   5.3
   t0-branchy jitless +2.00%:  97.8 | 100.0 |  59.3
   t0-branchy jitless +2.50%:  99.9 | 100.0 |  99.0
   t0-branchy jitless +3.00%: 100.0 | 100.0 | 100.0
   raytrace   jit     +0.66%:   0.1 |   0.0 |   0.0
   raytrace   jit     +1.00%:  38.1 |  32.0 |   0.0
   raytrace   jit     +1.50%: 100.0 | 100.0 |   0.0
   raytrace   jit     +2.00%: 100.0 | 100.0 |  32.0
   raytrace   jit     +2.50%: 100.0 | 100.0 | 100.0
   raytrace   jit     +3.00%: 100.0 | 100.0 | 100.0
```
