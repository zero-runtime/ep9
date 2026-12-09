# r4: the full goal, and what the M2 gate blocks (2026-11-30)

Research file 4 of the redesign run (OL M6-ORCH-1944). Read only. No decision is made here. The synthesis decides.

**Marks.** **M** = measured (a file:line, a row id or a command). **D** = derived (the math is shown). **G** = a guess or a judged value. "D on G" = arithmetic on a guessed input.

**Short names.** Repo files are read at `origin/m2/m16` = 7a1b72cc8ea55d3a679bd44641ec4e9ca485fcd8 (M: `git rev-parse origin/m2/m16`).
PLAN = `docs/PLAN.md`. 09 = `docs/plan/09-milestones.md`. 10Q = `docs/plan/10-quality.md`. 11D = `docs/plan/11-decisions.md`. DL = `docs/decisions-log.md`. MR7..MR15 = `docs/measurements/2026-11-*-m2-month7..15.md`. R22 = `docs/research/22-m2-stuck-causes.md`.
S = the orchestrator scratch root (not in the repo). OL = `S/m1m6/decisions.md` (rows M6-ORCH-n). U = `S/m2/usage.tsv`. RT = `S/m2/routes.tsv`. P12..P21 = `S/m2/plan-v12.md`..`plan-v21.md`. RD = `S/m2/m16/kit-r3/reads/read-1.txt`.
MEM = the owner's standing rule notes (not in the repo; names and lines left out of this copy).

---

## 0. The answer in one page

```
 THE GOAL (size in PM, PLAN §9)          M0 ─ M1 ─ M2 ─ M4i ─ M5 ─ M7 ─ M8 = v1      285-524 PM total
 WHERE WE ARE                            done done OPEN  ·     ·    ·    ·
 M2 SIZE                                 14-28 PM = 2.7%-9.8% of the total             (D: 14/524, 28/285)
 M2 CALENDAR SHARE                       24.6 of 41.7 project days = 59%               (D)
 WHAT HOLDS M2 (engine)                  1 cell: TS on linux-x64 vs node --jitless, need x1.004-x1.017 (M, P21 §0.3)
 ENGINE GAIN IN HAND, NOT MERGED         x1.062-x1.065 on the decision cell, read twice (M: SET-15 read 2, SET-16 read 1)
 WHY NOT MERGED                          SET-15: a word in a carry row (pins file). SET-16: 2 guard cells at 1.0100 / 1.0127 (M)
 WHAT PLAN BLOCKS BEHIND M2              T1 (M5), S2b, RX2, A3, T2 (M7), A4, M8, M3 close
 WHAT PLAN DOES NOT BLOCK, BUT IDLES     RT lane (M4 runtime alpha -> M6), A1, M4 CORE items, A1H-JOIN, T1 prep, M3 tail
 COST                                    every M2 week = 1 week on v1 (D); slip so far 0.8-2.7 weeks (D on G)
```

Seven findings:

1. **The engine nearly passes.** The Mac M2 cells passed (MR8:52 first, MR11:39-49 rehearsal 2). On x86, items 1, 2 and 6 agree above (MR13:38-43). Only item 3 (and its copies 10 and D11) on linux-x64 is open: jit low ends 0.983 / 0.985, jitless 0.993 / 0.996 (M: P21 §0.2).
2. **A fix that is large enough was measured twice.** SET-15 read 2: TS jitless S/0 = 0.9390 (M: DL M15-P1-SET-VERDICT). SET-16 read 1: 0.9417 [0.9376-0.9446], n 62 (M: RD:43). The need table says a repeat of read 2 passes all 4 low ends by 2.7-3.8 points (D on G: P21 §0.3).
3. **The block is now the method, not the engine.** SET-16 is GUARD-FAIL on t0-branchy jitless 1.0100 and raytrace jit 1.0127 (M: RD:65, :74). The 32 null A/A cells of the same read have medians 0.9955-1.0050 (M: DL M16-P0-SET16-VERDICT). The month-16 pre-registered line (4) says: on GUARD-FAIL "the A/B form is the block" (M: P21 §10.2).
4. **Compliance is ahead of its plan.** test262 53,069 / 53,616 = 98.98% files (M: DL:6242). This is above the M3 line 97.5% and the v1 line 98.5% (PLAN:75). But M3 "closes after M2" (09:27).
5. **Work that PLAN allows now does not run.** The RT lane has run 0 roles since M1 exit (G: no RT role in P12-P21; M: the RT lane is in no plan after v16, `grep -c` = 0 in P17-P21). The cause is an orchestrator row, V12-D3 (DL:4455), not PLAN.
6. **Throughput fell.** Engine commits per week on all origin refs: 388, 253, 327, 321, 178, 136 (M: git, §2.3). No engine commit reached the month line after 2026-11-26 23:01 (M). Roles per phase fell from 7 (P12) to 1-3 (P18-P21) (M).
7. **The serial gate costs v1 time 1:1.** No T1 code may start before M2 (09:36, 09:265). So each week M2 stays open moves v1 by one week (D). The plan's own exit estimates slid from "month 9-12" (P12) to "about 40%, month 16" (P21 §0.4), and month 16 then failed (M).

---

## 1. The goal

### 1.1 The user goal (MEM)

| What the user decided | Source | Mark |
|---|---|---|
| A new production JS engine in Rust, for embedding and a Node/Deno-like runtime | MEM | M |
| Full ECMAScript, judged by test262 | MEM | M |
| Execution for speed: interpreter + JIT tiers | MEM | M |
| One engine for both modes: JIT mode (small, V8-class speed) and AOT mode (more speed from a TS-typed optimizer) | MEM | M |
| JIT / AOT-jitless / hybrid modes, with room to optimize AOT and hybrid later | MEM | M |
| Temporal on temporal_rs with BigInt | MEM | M |
| Intl on ICU4X (own SPEC side branch) | MEM | M |
| TypedArray family after the INTL merge | MEM | M |
| Out of scope: stable embedding API, WASM target, no_std | MEM | M |
| "Don't ask me questions. Deepresearch and descide yourself" | MEM | M |

### 1.2 The milestone map and the speed order (PLAN)

```
 speed order (PLAN:8):  Contracts M0 ─► T0 parity M2 (HARD GATE) ─► T1 M5 ─► T2 M7 ─► v1 M8

        M0          M1           M2             M4            M5           M7            M8         optional
 CORE  [M0]──────►[M1]───────►[M2]══gate══►(M4 items)──►[M5 T1+S2b]──►[M7 T2]──────►[M8 v1]──► [M9 T3]
 SPEC             [M1a]───────────────────────►[M3 compliance] (closes after M2)
 RT               [M1]──►[M4 runtime alpha + A1]───────────►[M6 runtime beta]─────────► [M8 share]
 AOT   A0(1) ─► A0(2) ─► A1h + A2 ──► A1 ──► A3 (with M5) ──► A4 (with M7) ──► A3/A4 gates at M8 ──► [A5 = M10]
 (PLAN:198-211; 09:20-33)
```

| M | Name | Key exit gate | PM (est.) | Source |
|---|---|---|---|---|
| M0 | Contracts, spikes, skeleton | spikes green; identical bytecode hashes | 12.5-19 | PLAN:215 |
| M1 | Perf vertical slice (M1a checkpoint) | Octane-7 ≥ 1.0x QuickJS; H29-H34 frozen | 12.5-22 | PLAN:216 |
| **M2** | **Interpreter parity (hard gate)** | Octane-7 ≥ 1.33x QuickJS; v8-v7 ≥ 1.0x node --jitless; TS ≤ 2.8 s | **14-28** | PLAN:217 |
| M3 | Compliance complete | test262 ≥ 97.5% per file | 22-42 | PLAN:218 |
| M4 | Runtime alpha (+A1) | unit load ≥ 2x; `ep9 -e 0` ≤ 1.0x node | 18-36 (+AOT 2-4) | PLAN:219 |
| M5 | Baseline JIT T1 + GC S2b | Octane-7 ≥ 3.5x QuickJS; TS ≤ 1.1 s | 26-52 | PLAN:220 |
| M6 | Runtime beta | node/test ≥ 90% | 14-28 | PLAN:221 |
| M7 | Speculative mid tier T2 (+A4) | Octane-7 ≥ 10x QuickJS; TS ≤ 0.6 s | 120-200 (+A4 16-32) | PLAN:222 |
| M8 | v1 hardening and release | test262 ≥ 98.5% in every mode | 18-40 | PLAN:223 |
| M9, M10 | T3; sound typed code (optional) | ≥ 20x QuickJS; FV3 | 120-360+; 12-33 | PLAN:224-225 |

### 1.3 The lanes and their rules

| Lane | Scope | Rule (quote) | Source |
|---|---|---|---|
| CORE | M1 → M2 → M4 items → M5 → M7 → M8 share; the critical path | "M2 stays the hard gate. No JIT tier that runs JS starts before T0 reaches V8-jitless parity." | 09:4 |
| CORE | after M1 exit | "two kinds of work may start: tier-agnostic JIT infra behind `jit`, and unit machinery (A2) behind `aot`" | 09:37 |
| CORE | M5 start | "M5 may start only if the 7-kernel geomean, Octane-7, TS-workload and memory gates all pass." | 09:265 |
| SPEC | M3, agents + test262 | "closes after M2; M2 gates stay green"; "SPEC counts as done only while every M2 gate stays green." | 09:27, 09:42 |
| RT | M4 → M6 | M4 "Depends on: M1; parts of M3; D5 decided" | 09:56 |
| AOT | A1h, A2, A1, A3, A4 | "The AOT lane never gates M2, M5 or M7." A3 "is built with T1 in M5". | 09:39, 09:41 |
| all | team | "AI agents led by an orchestrator agent ... Effort is in PM as a size of work. Calendar months do not apply." | PLAN:10 |

---

## 2. What is done now

### 2.1 Milestone and lane state

| Item | State | Evidence | Mark |
|---|---|---|---|
| M0 | exit 2026-10-26, one named exception (SP-Dispatch condition 2 on EPYC 7763) | M0 report §1; tag m0-exit 2026-10-26 10:48 | M |
| M1a | holds 2026-11-02 (H17, H18, H19 cores Frozen) | M1a report §1; tag m1a | M |
| M1 | exit holds 2026-11-05; one named OPEN cell (item 2, linux x86-64) | M1 exit report §1; tag m1-exit 2026-11-06 02:33 | M |
| **M2** | **open** (§3.1) | MR15:37-49; P21 §0.2 | M |
| M3 numbers | test262 53,069 / 53,616 = 98.98% files; runs 102,086 / 102,994 | DL:6242 | M |
| intl402 | 3,380 / 3,382 (line: 3,377 = the SpiderMonkey rate) | DL:5459, DL:4539 | M |
| Temporal | merged at B0 after m1-exit; built-ins/Temporal 4,605 / 4,605 | DL:4405, DL:5369 | M |
| Intl | W1 merged M7-P5; merges A-D by M9-P3 | DL:4784, DL:5459 | M |
| TypedArray | TA merge in M8-P5 | DL:5135 | M |
| M3 close | not allowed before M2 (09:27); 57 open routes due M3 | 09:27; RT (see "Commands") | M |
| A0 | done: SP-Unit GO (M0), SP-Facts at M1 exit | 09:251; M1 exit report | M |
| A2 | built months 7-8 (A2-RW, A2-CUT, A2-OBJ, A2-CONSTRUCT, A2-GATE, A2-REPORT); gate read as a report, 5 of 6 rows | DL:5086, DL:5172; RT row MC-w41-9 | M |
| A1h | H37 v0, `ep9_hints` v0, `tools/ep9-typecheck` built; A1H-JOIN READY at 7d8df702, not merged; join gate, SP-HintPrecision, SP-RegionCoverage open | RT rows A1H-SCHEMA, A1H-TYPECHECK, A1H-JOIN, A1H-ITEM4..6; DL:6838 | M |
| A1 | not started (7 routes due A1) | RT | M |
| M4 CORE items (snapshot serializer, debugger hooks, L1) | not started (4 routes due M4) | RT; 09:126 | M |
| RT lane (M4, M6) | not started | DL:4455 (V12-D3), DL:5241 (V14-D18) | M |
| T1 / M5, A3, T2 / M7, A4 | not started (blocked, §3.2) | 09:36, 09:265 | M |

### 2.2 The open M2 cell: x86 TS against node --jitless (Path B, 2 boxes, median per box)

```
 build    m7 11-11   m8 11-16   m9 11-19   m10 11-22   m11 11-24   m12 11-25   m13 11-26 │ m14-m16
 jit      0.761      0.882      0.908      0.883       0.972       0.974       0.990     │ no read
 jitless  0.769      0.873      0.890      0.942       0.976       0.987       1.002     │ no read
          ─────────── x1.30 in 15 days = about 1.8% a day (D) ────────────────────────────┘ flat 4.4 days
 line 1.000 at the interval LOW END. Need now (D, 1 / low end): jit x1.0173 / x1.0152, jitless x1.0070 / x1.0040
```

Sources: MR8:236-237 (m7, m8); MR9:155, :159; MR10:146, :150; MR11:64; MR12:64; MR13:60 (each value = the mean of box 1 and box 2, D). Rate: (0.9895 / 0.761) over 15.0 days (D). Last move: m13-p1 2026-11-26 06:27 (M: tag date).

### 2.3 Throughput over time

```
 engine commits (crates/) per week, all origin refs (M)     on the month line m2/m16 (M)
 10-20  ████████████████████████████████████████ 388         388
 10-27  █████████████████████████ 253                       249
 11-03  █████████████████████████████████ 327                326
 11-10  ████████████████████████████████ 321                 319
 11-17  ██████████████████ 178                               135
 11-24  ██████████████ 136                                    53  (7 after 11-26; 0 after 11-26 23:01)
```

Command (M): `git log --remotes=origin --no-merges --format='%cI %H' -- crates/ | sort -u -k2,2`, counted per day; the line count uses `origin/m2/m16`. The last engine commit on the line is 7e29f284 at 2026-11-26 23:01; `git diff --stat 7e29f284 origin/m2/m16 -- . ':!docs'` prints nothing (M).

| Measure | Month 7 | Months 13-16 | Source | Mark |
|---|---|---|---|---|
| Roles per phase | 7 (4 CORE + 2 SPEC + 1 AOT) | 1 lever or set + 0-2 ride roles | P12:246-562, :819; P18:35-38; P19:37-40; P20:39-42; P21:43-46 | M |
| Plan size | P13: 1,197 lines | P21: 995 lines, rules up to 125 | `wc -l`; P21 §2 | M |
| Longest DL row | - | 47,711 characters (M16-P0-SET16-PREREG) | `awk length` on DL:6931 | M |
| Tokens, months 8-16 | 287.2 M in 697 workflow rows (151 rows have no count) | - | U | M |
| Token split by kind | process (plans, rows, records, closes) 48%, code 32%, review 6%, research 6%, runs 4%, other 4% | - | keyword sort of the U "kind" column | D (rough) |
| Weekly token-limit stops | 3 (11-22, 11-24, 11-28) | - | OL M6-ORCH-1295, -1451; MR15:31 | M |

### 2.4 Did the fixes of the first stuck study (R22, 2026-11-21) work?

| R22 decision (R22 §8) | Done? | Result | Mark |
|---|---|---|---|
| D1 keep the gate as written (option K) | yes | still K in month 16 (P21 §0); gate still open 9 days later | M |
| D2 time A/B on x86 before a merge | yes | engine moved: jitless 0.942 → 1.002, jit 0.883 → 0.990 (m10 → m13) | M |
| D2 (side effect) | - | the A/B form then stopped 2 sets with about 6% gain (SET-15 clause, SET-16 guards) | M |
| D4 open frozen parts by G8 | in part | month 11 merged LDAR-ELIDE x1.043 (H24 part, G8 +1) and STAR-DST x1.0126 (ABI 6 → 7); REG-SLOT K2 read KILL (it lost time) | M (MR11:116-119, :203, :312) |
| D5 lighter template ("a phase = one lever set") | form yes, cost no | process share of tokens 47-56% in months 11-14, 32% in month 15 (D, rough) | D |
| D6 smaller month-end fuzz | yes | health runs only | M |
| R22 §0 item 10 forecast: "jitless passes in about 1.45 plan months; the jit cell never passes" | - | jitless reached 1.002 at month 13 (3 months); jit 0.990 | M |

So R22 fixed the meter, and the engine moved fast (§2.2). The process cost did not fall, and the new A/B form became the next block (M, D).

---

## 3. What the M2 gate blocks now

### 3.1 The gate itself: what is open, and by which rule

The M2 exit rule (10Q:158, V13-D37): "The M2 exit holds when every macOS arm64 cell passes in valid blocks of both builds, items 5, 8 and 9 pass, and each Linux x64 and Windows x64 speed cell reads PASS on a gate host or 'MARGINAL (no gate host): AGREE above'." And: "Until it exists, every Linux x64 class M cell reads 'marginal (no gate host)'." (10Q:158, V12-D8).

| Cell | State | Kind | Source | Mark |
|---|---|---|---|---|
| mac items 1, 2, 3, 6, 10, D11 | PASS at rehearsal 2 (TS 2.432 s / 2.385 s ≤ 2.8 s); needs a new valid read on the exit candidate | procedure | MR11:39-49 | M |
| linux-x64 items 1, 2, 6 | AGREE above | done (until exit read) | MR13:38-43 | M |
| **linux-x64 item 3 (+10, D11)** | **NO AGREEMENT**: jit 0.986 [0.983-0.992] / 0.993 [0.985-1.005]; jitless 1.003 [0.993-1.012] / 1.000 [0.996-1.006] | **engine (1-2%)** | P21 §0.2; MR15:58-61 | M |
| win-x64 speed cells | NO AGREEMENT at the last read; "the V16-D27 count rule" | procedure | MR11:39-49; MR13:266; P19:48 | M |
| item 8 Fuzzilli 500 CPU-h | 0 of 500 counted, by design only in the exit month | procedure, serial | MR15:46; P21 §0.4 item 6 | M |
| items 5, 7, 9 | PASS at rehearsal 3; need the exit-inputs read | procedure | MR11:43-47 | M |
| a bare-metal Linux x64 gate host | does not exist; owner action "H", not chosen | owner | 10Q:158; P21 §10.2 | M |

The tail after the engine passes is serial: the counted batch needs 16.0-42.7 h on ep9-x64 (D: 512 CPU-h / 32 to / 12 workers; P21 §0.4 item 6), then the Mac exit run and the reads. P20 sized the whole tail at "est. 3.5-4.5 days (DL M13-PRE-SWITCH)" (P20 §0.4 item 5; G); R22 gave the same range on the old hosts (R22 §0 item 6).

### 3.2 Blocked by a PLAN rule

| Work | Size (PM, est.) | Rule that blocks it (quote) | Source |
|---|---|---|---|
| **T1 baseline JIT (M5)** | 18-36 | "No JIT tier code runs JS before the M2 gate." "M5 may start only if ... gates all pass." | 09:36; 09:265 |
| GC S2b, RX2 (M5 scope) | 6-12; 2-4 | the same M5 start rule | 09:57; 09:265 |
| D13 re-check (build T1) | - | "M2 exit: if D11 = yes, build T1" | 11D:99 |
| A3 baseline-AOT, K-A3 pre-check | 6-12 | "A3 is built with T1 in M5" | 09:41; 09:214 |
| M5c fallback (only if K-A3 trips) | 3-6 | after the K-A3 pre-check at M5 exit | 09:224-227 |
| T2 (M7), A4, SP-TypedBound, SP-RegionBound | 120-200; 16-32 | M7 "Depends on M5 exit" | 09:59 |
| M3 close | - | "closes after M2; M2 gates stay green" | 09:27; 09:55 |
| M8 = v1 | 18-40 | "Depends on M3, M6, M7" | 09:60 |
| PLAN summary rule | - | "M2 hard gate. No JIT tier code before T0 parity" | PLAN:244 |

### 3.3 PLAN allows it now, but it does not run

| Work | PLAN says (quote) | Runs now? | What holds it | Kind | Mark |
|---|---|---|---|---|---|
| **RT lane: M4 runtime alpha** (event loop, ESM + CJS, `node:*`, web APIs, workers, CDP, `ep9 check`), then M6 | M4 "Depends on: M1; parts of M3; D5 decided" (09:56) | no | V12-D3: "The RT lane ... starts the month after the M2 gate passes on the mac" with the reason "the 7-role cap is full" (DL:4455); V14-D18 (DL:5241). The Mac cells passed (MR11:39-49), but no plan after v16 names the RT lane (`grep -c` 0 in P17-P21) | orchestrator rule; role slots | M |
| A1: code cache, startup snapshot, `ep9c build --bytecode` | A1 is in M4 (09:212, 09:127) | no | follows the RT lane and M4 (V12-D3) | orchestrator rule | M |
| M4 CORE items: snapshot serializer, interpreter debugger hooks, L1 lazy compile | in the M4 scope (09:126); the lane diagram puts them after M2 (09:22), but no rule text gates them | no | the CORE line order; no plan role | order, not a rule (D) | M / D |
| A1H-JOIN (H37 A1h item 3; 3-4 agent-days, DL:6398) | A1h "after M1 exit" (09:211) | READY 7d8df702, not merged | moved 10 times from M10-P4 to M16-P1 (RT row A1H-JOIN); month 16 rule 1: "Before the SET-16 merge or its end row, the tree of `m2/m16` outside `docs/` is the tree of 7e29f284" (P21 §2 rule 1; DL M16-PLAN-D12) | set tree freeze | M |
| T1 prep: tier-agnostic JIT infra (masm, unwind, dispatch, OSR frames) | "tier-agnostic JIT infra behind `jit`" may start after M1 exit (09:37); "This shortens M5's calendar" (09:296) | only A2 parts | V12-D14: "No `ep9_baseline`, no translator of JS bytecode and no T0 hotness counter in M2" (DL:4466) | orchestrator rule (narrower than PLAN) | M |
| M3 tail: 57 routes due M3 (BigInt poll, Intl items, Array density) | the SPEC lane runs to M3 | no SPEC role in P18-P21 | slots go to the M2 set | role slots | M |
| Fuzz toward the M3 and M2 budgets | M3 needs Fuzzilli 2,000 CPU-h (09:122) | uncounted health runs only | "fuzz only at month end" (MEM); counted batch only in the exit month (V12-D22) | user rule + orchestrator rule | M |

### 3.4 The resource limits that act today

| Limit | Text | Source | Mark |
|---|---|---|---|
| Compiling agents | "At most 2 compiling agents at once on the Mac" | MEM; P21 §7.1 | M |
| Agents per workflow | "each at most 9 agents" | P21 §7.1 | M |
| Mac | "light tasks only"; no suite over about 1 min | MEM | M |
| One timed job per VM | "A timed A/B box, a Path B session and a clause job each run alone on their VM"; arm64 idle beside a clause job and every Path B session | P21 §2 rule 124 (2), (4) | M |
| x64 VM queue | "The x64 VM takes one timed or clause job at a time. ep9-arm64 is idle from F1C-NULL to the SET-16 verdict." | P21 §0.1 | M |
| azbox | "Only the orchestrator runs azbox" | P21 §2 rule 124 (1) | M |
| One set per month | "a set merges whole"; a non-MERGE word ends the set; "No third A/B read of this code runs in month 16" | DL M16-P0-SET16-VERDICT; P21 §4.6 | M |
| Role cap (month 7 form) | 7 roles per phase | P12:819 (V12-D2) | M |
| Tokens | weekly limit; 3 stops in 9 days | OL M6-ORCH-1295, -1451; MR15:31 | M |
| GitHub CI | 114-162 min per full run | MEM | M |

Which limit binds now (G): not the 7-role cap (months 13-16 run 1-3 roles, §2.3). The binding limits are the set rules (one set, whole or nothing, tree freeze), the single timed queue on ep9-x64, and the orchestrator as the one writer and the one azbox user.

---

## 4. The calendar estimate against the real time

### 4.1 What PLAN says

- PLAN gives M2 as **14-28 PM**, not weeks (PLAN:217). PM is "a size of work. Calendar months do not apply" (PLAN:10; 09:14).
- The human-team reference: CORE has 3.5 FTE (09:280). So M2 = 14/3.5 to 28/3.5 = **4-8 months** for humans (D). v1 = about 57-100 months (09:284).
- The calibration: "Interpreter at V8-jitless speed: 2-4 PY. Here M1 + M2 = 26-49 PM" (09:315).

### 4.2 The real time

```
 2026-10-20 ─M0 6.4 d─► 10-26 ─M1 10.7 d─► 11-06 02:33 ════════ M2: 24.6 days and open ════════► 11-30 16:00
                                             │ m7  m8   m9  m10  m11 m12 m13 m14 m15 m16  (10 plan months, 2.46 d each, D)
                                             │     ▲ 11-16 first Mac PASS of item 3 (MR8:52)
                                             │                         ▲ 11-26 last move of the x86 cell (m13-p1)
                                             │                              ▲ 11-29 SET-15 read 2 MERGE, merge stopped
                                             │                                 ▲ 11-30 SET-16 GUARD-FAIL
```

| Measure | Value | Mark |
|---|---|---|
| M0 + M1 | 17.1 days (tags m0-exit, m1-exit) | M / D |
| M2 so far | 24.6 days = 3.5 weeks | D |
| M2 share of the project calendar | 24.6 / 41.7 = 59% | D |
| M2 share of the total size | 14-28 of 285-524 PM = 2.7%-9.8% | D on G |
| Agent rate from M0 + M1 | (12.5 + 12.5) / 17.1 to (19 + 22) / 17.1 = 1.46-2.40 PM a day | D on G (PM sizes are est.) |
| M2 at that rate | 14 / 2.40 to 28 / 1.46 = 5.8-19.2 days | D on G |
| **M2 overrun** | 24.6 - 19.2 to 24.6 - 5.8 = **5.4-18.7 days = 0.8-2.7 weeks** | D on G |
| Since the first Mac pass | 14.7 days = 2.1 weeks | D |
| Since the last move of the gate cell | 4.4 days | D |
| Since a measured fix ≥ the need existed (SET-15 cut 11-27 06:38) | 3.4 days | D |

### 4.3 The plan's own exit estimates slid every month

| Plan (month) | Exit estimate | Source | Mark |
|---|---|---|---|
| v12 (7) | "the M2 exit is in month 9-12 (est.)" | P12 §0 | M |
| v13 (8) | "est. month 10-12" | P13 §0 | M |
| v14 (9) | "est. month 10 (earliest) to month 11" | P14 §0 | M |
| v15 (10) | "month 11 is" the planned exit month | P15 V15-D1 | M |
| v16 (11) | month 11: "about 5%" | P16 | M |
| v17 (12) | month 12: "about 3%" | P17 V17-D1 | M |
| v18 (13) | month 13: "about 1% or less" | P18 | M |
| v19 (14) | month 14: "about 10%" | P19 V19-D1 | M |
| v20 (15) | month 15: "about 11% (G; range 4-20%)"; and a cap on the A/B form: "any true gain of x1.020 or more: 63.0-63.5%, with a false GUARD-FAIL of 36.5%" | P20 §0.4 items 1, 2 | M |
| v21 (16) | month 16: "about 40% (G; range 20-60%)" | P21 §0.4 item 1 | M |
| result | month 16: SET-16 GUARD-FAIL, no merge | DL M16-P0-SET16-VERDICT | M |

### 4.4 The critical path to v1 (M8)

```
 NOW ─► [M2 rest] ─► [M4 CORE items 4-8] ─► [M5: T1 18-36, S2b 6-12, RX2 2-4] ─► [M7: T2 120-200] ─► [M8 CORE 12-30] ─► v1
        engine x1.004-x1.017              │                                       │
        + serial exit tail                 │  A3 6-12 (on T1) ──────────────────────┤  A4 16-32 (on T2) ─► A3/A4 gates at M8
                                           │
 RT:    [M4 runtime alpha + A1] ──► [M6 runtime beta]  28-58 PM: fits inside the CORE window (D)
 SPEC:  [M3 tail] ──────────────────────────► M3 close (after M2)
```

| Path | PM (est.) | At 1.46-2.40 PM a day | Mark |
|---|---|---|---|
| CORE after M2: M4 items + M5 + M7 + M8 share | 4+26+120+12 = 162 to 8+52+200+30 = 290 | 68-198 days = **9.7-28.3 weeks** | D on G |
| RT: M4 runtime part + M6, + A1 | 28-56 (+1-2) | 12-40 days = 1.7-5.7 weeks | D on G |
| AOT A1h..A4 | 28-57 | 12-39 days, but A3 waits for T1 and A4 for T2 | D on G |

Two cautions. (1) "AI agents shrink M3 and the oracle-backed ports most. They shrink JIT and GC work little." (09:319). So the M0/M1 rate likely overstates the T1/T2 rate (G). (2) The human-team reference for CORE is 54-97 months (09:280); the agent figure above is a floor, not a forecast (G).

So: **v1 ≈ M2 exit + 10-28 weeks at the best agent rate** (D on G). The CORE line is the only path that sets the date. RT and AOT fit inside it if they start before M5 ends (D on G).

---

## 5. The map, and the cost of the serial gate

### 5.1 Blocked against unblocked work

```
                         ┌─────────────────────────── BLOCKED BY A PLAN RULE (09:36, 09:265) ──────────────────────────┐
 M2 gate ══ OPEN ══►     │  T1 (M5) ─► A3 ─► K-A3 ─► [M5c]        S2b, RX2        T2 (M7) ─► A4        M3 close     M8 │
 (1 cell, 1-2%)          └──────────────────────────────────────────────────────────────────────────────────────────┘

                         ┌───────── ALLOWED BY PLAN, NOT RUNNING ─────────┬──── what holds it ─────────────────────────┐
                         │  RT: M4 runtime alpha ─► M6                     │ V12-D3 (DL:4455), not in P17-P21            │
                         │  A1: code cache, snapshot, ep9c --bytecode      │ follows V12-D3                              │
                         │  M4 CORE items: snapshot ser., debug hooks, L1  │ CORE line order (09:22); no role            │
                         │  A1H-JOIN (READY), A1h items 4-6                │ set tree freeze (rule 1); 10 re-dues        │
                         │  T1 prep: tier-agnostic JIT infra               │ V12-D14 (DL:4466) narrows 09:37             │
                         │  M3 tail: 57 routes; fuzz budgets               │ slots to the set; fuzz at month end         │
                         └─────────────────────────────────────────────────┴─────────────────────────────────────────────┘

                         ┌───────── RUNNING NOW (M16, OL M6-ORCH-1941..1944) ──────────────────────────────────────────┐
                         │  HOST-TIE Path B (x64), A1H-JOIN + TEST-SPLIT prep, the arm64 fuzz link row, this redesign    │
                         └──────────────────────────────────────────────────────────────────────────────────────────────┘
```

### 5.2 The cost of the serial gate, in weeks

| Cost item | Weeks | Basis | Mark |
|---|---|---|---|
| v1 slip per extra week of M2 | **1.0 per week** | T1 cannot start (09:265); CORE is the only date-setting path (§4.4) | D |
| v1 slip so far (M2 against the agent-rate size) | **0.8-2.7** | 24.6 days real - 5.8-19.2 days at 1.46-2.40 PM a day | D on G |
| Time with only the x86 cell and procedure left | 2.1 | 11-16 (first Mac pass) to now | D |
| Time with a measured fix ≥ the need not merged | 0.5 | 11-27 06:38 (SET-15 cut) to now; read 2 MERGE 11-29 09:56 | D on M |
| M4 CORE items that could leave the critical path if run now | 0.2-0.8 saved | 4-8 PM at 1.46-2.40 PM a day = 1.7-5.5 days | D on G |
| RT lane idle while allowed | 3.5 weeks idle; 1.7-5.7 weeks of work waiting | M1 exit to now; 28-58 PM at the agent rate | D on G |
| RT effect on the v1 date | 0 while CORE after M2 (9.7-28.3 weeks) is longer than RT (1.7-5.7) | it only matters if RT starts late in the M5-M7 window, or if M4 gates (`ep9 -e 0`, node/test 80%) find a contract problem late | D on G |
| A1H-JOIN wait (3-4 agent-days of work) | 1.7 | route added 2026-11-19, moved 10 times | D on M |
| Serial exit tail after the engine passes | 0.5-0.65 (3.5-4.5 days); the fuzz part alone 0.1-0.25 (16.0-42.7 h) | P20 §0.4 item 5; P21 §0.4 item 6; R22 C6 | D on M / G |
| Tokens spent in M2 (months 8-16) | 287.2 M, about 15.2 M a day | U; 287.2 / 18.9 days | M / D |

### 5.3 What the numbers say (inputs for the synthesis, not decisions)

1. The M2 gate is a 2.7%-9.8% item (by size) that has used 59% of the calendar (D). Its remaining engine gap (1-2%) is smaller than one measured set (about 6%), measured twice (M).
2. Each week of M2 moves v1 by a week, because the CORE line is serial by 09:265 (D). The parallel lanes (RT, A1, M4 CORE items, A1H-JOIN, M3 tail) are not gated by PLAN, and they sit idle by orchestrator rows (M).
3. Moving the M4 CORE items in front of the M2 exit shortens the critical path by 0.2-0.8 weeks (D on G). Starting the RT lane now does not move v1 in the base case, but it removes later risk and uses idle capacity (G).
4. The gate host is the other open structural item: no Linux x64 cell can ever read "PASS" without the owner action H; the best is "MARGINAL (no gate host): AGREE above" (10Q:158; M).
5. The A/B form has a known cap. P20 computed it on the Cloudflare null data: with 14 guard cells, MERGE odds of 63.0-63.5% for any true gain of x1.020 or more, and a false GUARD-FAIL of 36.5%; "A larger set does not lift this"; with 8 guard cells, 77.8% (P20 §0.4 item 2; D on G). SET-16 then read GUARD-FAIL on a x1.062 decision cell (M). The ep9-x64 noise is smaller (tau 0.0011 against 0.0051; P21 §0.4 item 4, D on M), but P21 did not compute the false rate there.
6. The forward guess (G): with the months 14-16 form kept (one set a month, whole or nothing, guard level 1.010 near the null spread), each month has about the P21 chance of 20-60% to exit, and v1 slips week for week until it does.

---

## Commands and files used

- `git -C <repo> rev-parse origin/m2/m16`; `git show origin/m2/m16:<path>` for PLAN, 09, 10Q, 11D, 13, DL, MR7-MR15, R21-R29, the null ledger.
- `git for-each-ref --sort=creatordate refs/tags` (milestone and phase tag dates).
- `git log --remotes=origin --no-merges --format='%cI %H' -- crates/ | sort -u -k2,2` per day (§2.3); the same on `origin/m2/m16`.
- `python3 -I` (stdlib) on U (token sums, keyword sort), RT (open routes by due: M2-exit 80, M3 57, A3 32, M5 23, M7 14, A1 7, A4 7, M4 4, A1h 4, M8 1; 266 open of 831), and the date math of §4 and §5.
- Read: RD (lines 7, 42-101, 124-144), MEM files, OL rows M6-ORCH-1260, -1261, -1295, -1451, -1772, -1781, -1787, -1873, -1940 to -1944, P12-P21 (§0 and phase tables).
- Not read: box `out-1/`, `out-2/`, `pooled.mjs`, any key, sealed, plain, triage or crash dir.
