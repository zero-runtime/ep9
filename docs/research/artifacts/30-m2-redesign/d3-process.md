# d3-process: the redesign of how ep9 moves forward (lens: the process and the throughput)

Date: 2026-11-30 (+0800), after HOST-TIE (OL M6-ORCH-1946, 16:24). Design file 3 of the redesign run (OL M6-ORCH-1944). Read only; no decision is in force until the orchestrator logs it.

**Marks.** **M** = measured (the source follows). **D** = derived (the math follows, or the script in the appendix). **G** = a guess or a judged value.

**Short names.** r1, r2, r3, r4 = the 4 research files of this run (`r1-history.md`, `r2-gate.md`, `r3-engine.md`, `r4-roadmap.md` in this dir; "r2 §3.4" = its section). TIE = `m2/m16/pathb-port/tie/compare.txt` (line). RD1 = `m2/m16/kit-r3/reads/read-1.txt`. P21 = `m2/plan-v21.md`. OL = `m1m6/decisions.md` (row M6-ORCH-n). DL = `docs/decisions-log.md` at `origin/m2/m16`. 09, 10, PLAN = `docs/plan/09-milestones.md`, `10-quality.md`, `docs/PLAN.md` at `origin/m2/m16`. MEM = the owner's standing rule notes (not in the repo; names and lines left out of this copy). Ratio for the gate = node time / ep9 time (above 1.000 = ep9 is faster). Ratio for an A/B = t(arm) / t(arm 0) (below 1.000 = the arm is faster). pt = 100 x a ratio difference. T0 = the time of the accept row of this redesign (est. 2026-11-30 19:00, G).

---

## 0. The redesign on one page

```
 WHY STUCK        the engine holds x1.06 on TS (read 2 times, M); the READ FORM and the MONTH FORM do not let it merge
                  one read = 21.7 h of wall, 12% of it in VM sessions, 79 agents, 17.3 M tokens, 9 DL rows (M, r2 §4.1)
                  one non-MERGE word = one month lost; all other lanes wait by orchestrator rows, not by PLAN (M, r4 §3.3)

 WHAT CHANGES     MONTH PLAN (v22, 995 lines)   ─►  one operating sheet + one board; fixed 7-day cycles
                  9 ROWS PER READ               ─►  1 ticket file before the data + 1 verdict row after (both printed by a script)
                  SET MERGES WHOLE OR NOTHING   ─►  arms with a pre-registered fallback order; a confirm stage for a guard jump
                  CLAUSE BY 35 AGENTS           ─►  one CI job (the 2 readers that exist, as code)
                  1 LEVER LANE, 1-3 ROLES       ─►  7 lanes at once; a lever train on the x64 VM; remote checks on both VMs
                  OWNER OPTIONS RESTATED        ─►  3 gate doors with dates, fixed today, before the next gate data

 WHAT STAYS       every user rule (§3.2); "all lines fixed before the data"; a time A/B before each speed merge;
                  the gate line itself (TS >= 1.0x node --jitless, low ends) as door A

 DATES (G)        12-01 first speed merge since 11-26 ─► 12-03 first read that can open a door ─► 12-10 00:00 the dated door
                  ─► M2 exit tag by 12-14 at about 75% (G); T1 work starts at the first open door
```

---

## 1. The goal in 5 lines

1. ep9 is a production JavaScript engine in Rust, for embedding and for a Node-like runtime, with full ECMAScript (M: MEM).
2. One engine has 2 modes: JIT mode (small, V8-class speed) and AOT mode (more speed from TypeScript types); the mode design is fixed (M: MEM).
3. The path to v1 is M0 ─► M1 ─► M2 (T0 parity) ─► M5 (T1) ─► M7 (T2) ─► M8, with the SPEC, RT and AOT lanes beside it; the total is 285-524 PM (M: PLAN:8, 09:1-8; r4 §1.2).
4. M0 and M1 are done; test262 is at 98.98%; M2 is open on one cell: TS against `node --jitless` on linux-x64 (M: r4 §2.1; TIE:140).
5. The date of v1 is set by the CORE line after M2 (162-290 PM, D on G: r4 §4.4). So each week that M2 stays open, and each week that T1 does not start, moves v1 by one week (D: r4 §5.2).

---

## 2. The diagnosis: why we are stuck

### 2.1 The causal chain

```
 (a) the engine is not the block        SET-15 read 2: TS jitless 0.9390; SET-16: 0.9417, jit 0.9391 (M: RD1:43, :45; r2 §0)
        │                               0 engine bytes on the month line since 2026-11-26 23:01 (M: r4 §2.3)
        ▼
 (b) the read form blocks               SET-15: stopped by a clause line and by the words of a carry row (M: r1 §7 L1)
        │                               SET-16: 2 guard cells at 1.0100 and 1.0127; the same binaries read 1.0032 and 0.9992
        │                               one day before (M: r2 §3.5). False GUARD-FAIL of a null set: about 22% (6-73%) with a
        │                               lever-cell jump, against the registered 5.2% (D on G: r2 §3.4)
        ▼
 (c) the set and month rules            "a set merges whole"; "no third read this month"; the tree freeze outside docs/
     turn 1 word into 1 month           (M: P21 §2 rule 1, §4.6; r4 §3.4). 15 lever box reads gave 5 merges; 8 picks read
        │                               NOT RUN with no box (M: r1 §4)
        ▼
 (d) the other lanes wait               RT lane idle 3.5 weeks; A1H-JOIN moved 10 times; T1 prep narrowed; M4 CORE items and the
     by orchestrator rows               M3 tail have no role. PLAN allows all of them now (M: r4 §3.3). Roles per phase 7 ─► 1-3
        │                               (M: r4 §2.3). Engine commits per week 388 ─► 136 (M: r4 §2.3)
        ▼
 (e) records fill the space             records, rows and checks = 39% of 317 M tokens; 60% in month 16; speed code 13%, and 0% in
                                        month 16 (D: r1 §6.2). Bytes per DL row x3.4; rules 73 ─► 125; 10 plan versions in 24.6
                                        days (M, D: r1 §6.4)
 (f) the host moved the line            on ep9-x64 (Zen 5) the TS low ends are jit 0.942 / 0.972, jitless 0.968 / 0.980 (M: TIE:398,
                                        :402), not 0.983 / 0.985 and 0.993 / 0.996. The need at the worst low end is x1.062, not
                                        x1.017 (D: 1 / 0.942)
```

### 2.2 The numbers that the redesign uses

| # | Fact | Value | Mark, source |
|---|---|---|---|
| 1 | Time with no move of the gate cell | 105.0 h (11-26 07:23 to 11-30 16:23); 78.2 M tokens; 7.7 box-h; 0 points | D; r1 §9 row 1 |
| 2 | One read, SET-16 | 21.7 h wall; VM sessions 12% of it; 79 agents; 17.3 M tokens; the clause 35 agents and 7.5 M (43%); 9 DL rows, 170 k characters | M, D: r2 §4.1 |
| 3 | One smoke run of 60 s | a row of 18 KB, 4 agents, 38 min, and not yet accepted | M: OL M6-ORCH-1945 |
| 4 | Measured merges reach the gate | the 4 merges with a time A/B carried 79-93% of their A/B gain to the gate cell | D: r1 §5.2 |
| 5 | The month-11 form was fast | +7.9 points in 50.5 h (3 MERGE, 1 KILL, 0 VOID) | M: r1 §2.5 |
| 6 | Guard power | the guard is a "+1.5% or more" detector; a confirm stage keeps 86-100% power there and cuts the false fail from about 22% to about 2% | D on G: r2 §3.4 |
| 7 | P alone is clean | P / 0: TS x1.036-1.038; all 14 guard cells at or under 1.0031 | M: r3 §2.2 |
| 8 | The 2 STRONG cells | both sit in S / P (CHARCODE, TO-BOOL). Arm S ran 6 side handler copies that the merge head does not ship, and an extra hop on each 1-argument host call that the merge head keeps | D on M: r3 §2.2-§2.4 |
| 9 | Session noise of the gate read on one VM | TS ratio session 2 / session 1 on the same binaries: jit 1.025, jitless 1.008 | D: TIE:29, :85 (0.975 / 0.951; 0.985 / 0.977) |
| 10 | The jit and jitless pair on ep9-x64 | t(jit) / t(jitless) on TS: 1.026 and 1.011 (medians) | D: TIE:363 (1 / 0.975; 1 / 0.989) |
| 11 | VM use | a timed session uses 3 of 32 cores (runner CPU 0, engines CPUs 2-3); ep9-arm64 was idle by rule from F1C-NULL to the verdict | M: TIE:11; P21 §0.1 |
| 12 | M2 size against time | 2.7-9.8% of the PM; 59% of the project days | D: r4 §0 |
| 13 | R22 result | the meter fixes worked (month 11); the template cut moved the cost into rows; the gate form and host were not acted on | M: r1 §8 |

### 2.3 What the HOST-TIE read changes (D; the script in the appendix)

Low end after a merge = low end x exp(t x ln(gain)). t = the share of an A/B gain that reaches the gate cell (0.63-0.93 on the old host, r1 §5.2; not read on ep9-x64).

| Merged | A/B gain jit / jitless | t 0.626 / 0.662: jit s1, s2; jitless s1, s2 | t 1.0: jit s1, s2; jitless s1, s2 |
|---|---|---|---|
| nothing (TIE) | - | 0.942, 0.972; 0.968, 0.980 | same |
| P only (M) | x1.0382 / x1.0362 | 0.964, 0.995; 0.991, 1.003 | 0.978, 1.009; 1.003, 1.015 |
| S as read (M) | x1.0648 / x1.0619 | 0.980, 1.011; **1.007, 1.020** | 1.003, 1.035; 1.028, 1.041 |
| S' (G: r3 §4.1) | x1.0583 / x1.0566 | 0.976, 1.007; **1.004, 1.016** | 0.997, 1.029; 1.023, 1.035 |
| S' + K set, center (G) | x1.0738 / x1.0720 | 0.985, 1.016; 1.014, 1.026 | 1.012, 1.044; 1.038, 1.051 |

- D: the jitless half passes as written after S or S' at every t in the range. The margin is thin at the low t (0.4-0.7 pt on a session like session 1).
- D: the jit half on a session like session 1 passes only near t = 1 and with the K set. The jit build is 1.1-2.6% slower than the jitless build on TS in the same rounds (fact 10). That part is the price of profiling, not of T0.
- G: so "all 16 intervals as written" on ep9-x64 is about 25% by 12-07. A plan that waits only for that line repeats months 14-16.

---

## 3. STOP, KEEP, START

### 3.1 STOP (each line: what, the cost it had, what it risks to stop it)

| # | Stop | Cost so far | Risk of the stop, and what holds it |
|---|---|---|---|
| S1 | The plan month: a new plan version, audits, fix rounds, a month report, a month-end research round (plan v22 is not written) | about 80 M tokens for plans and briefs; 10 versions in 24.6 days (D: r1 §9 row 3) | less written context per step. Held by the operating sheet (§4.6) and the board |
| S2 | The row family of a read (AB9x, G8, SWITCH, MONTH+1, BOX, PREREG, CLAUSE, VERDICT, PICK) | 9 rows, 170 k characters, per read (M: r2 §4.1) | a missed record. Held by a ticket file and a verdict row that a script prints (§4.4) |
| S3 | DL rows above 1,500 B; a sha256 typed many times in a row; prose evidence in a table cell | 6,558 B per row in month 16; one row holds "sha256" 41 times (M: r1 §6.4) | none: the evidence moves to files with one sum |
| S4 | The loop draft ─► check ─► fix ─► check ─► fill ─► check ─► commit ─► check for a row | 52.2 M tokens for DL writing and fact checks (D: r1 §6.2) | a wrong value in a row. Held by "values are printed, never typed" (rule 21, kept) and a row lint |
| S5 | The model price floor x1.015 and the PICK rows | 8 NOT RUN with no box; ALLOC-SET lost by 0.0325 pt of a model that reads low by 1.4-2.4 in ln (M: r1 §4.2; r3 §2.1) | a box for a lever with no gain. Cost: 2.3 box-h; VM time is not a limit (M: MEM) |
| S6 | "A set merges whole, else nothing this month"; "no third read this month"; the tree freeze of the month line outside `docs/` | SET-15, SET-16: 80.9 h, 41.3 M tokens, 0 merges (D: r1 §7 L1) | a choice after the data. Held by the fallback order in the ticket, before the data (§4.4) |
| S7 | The merge-head clause as agent work | 35 agents, 7.5 M tokens for one clause (D: r2 §4.1) | a reader bug. Held by the 2 readers that exist (`oracle.py`, `lines23.py`, with self-tests and mutants; M: OL M6-ORCH-1920, -1932) run as one CI job |
| S8 | ep9-arm64 idle beside a timed job on ep9-x64 (rule 124 (4)) | 16 cores idle in each read (M: P21 §0.1) | noise in a timed session. The 2 VMs have CPUs of 2 architectures (M: TIE:9 names the AMD EPYC 9V45; the ep9-azure skill text names Cobalt 100 for arm64), so they share no host. Held by the A/A VOID line of each session and the null ledger |
| S9 | The owner option paper in each month with the default K | 6 months with the same default (M: r1 §8.1 D1) | none: §5 decides, with dates |
| S10 | The orchestrator rows that hold lanes: V12-D3 (RT waits), V12-D14 (T1 prep narrower than 09:37), the CORE order for the M4 items | RT idle 3.5 weeks (D: r4 §5.2) | more work at once. Held by the lane map and the limits of §4.3 |
| S11 | A DL row before each uncounted fuzz or smoke run | fact 3 | none for an uncounted run: it decides nothing. The counted batch keeps a ticket |
| S12 | A Codex docs slice for record commits that a script printed | part of S4 | Held: Codex stays for code PRs and for the method files (the user rule is for code review) |
| S13 | A cause read (TD) or a model line as a gate for a build (the TD-5c line for MEGA-LEAN) | LDAR, alignment, GC-BUDGET each merged 1-2 months late (M: r1 §7 L4, L5, L7) | a build with no gain: the A/B says so in one day |

### 3.2 KEEP

| # | Keep | Why |
|---|---|---|
| K1 | **Every user rule**: secrets and the public-text rules; GitHub CI is the gate; the Codex adversarial review for code (background, sliced under 1 MB, findings verified, sorted (a) (b) (c)); the VMs for heavy work and the Mac for light work; at most 2 compiling agents on the Mac; only the orchestrator runs azbox; a timed run alone on its VM; model tiers (sonnet, opus, fable); the orchestrator writes no code; the DL is append-only; no force-push; no push to main; `gh stack`; research into the repo; MODES-CHECK each week; DEPS-BUMP each 14 days; fuzz campaigns at a month end; SIMD rules; the release-profile test check; disk cleanup after a merge; no SendMessage to workflow agents; early-exit watchers | held fixed by the task; M: MEM |
| K2 | **All lines are fixed before the data. A head is read once.** No text after the data releases a merge | the core of rule 96; it is the reason the reads can be trusted |
| K3 | A time A/B on x86 before each merge on the switch path list; arms in one binary; 2 sessions x 31 rounds; the decision cell; M1-M6, KILL, VOID; 14 guard cells at 1.010 | R22 D2: the one change that moved the cell (fact 5) |
| K4 | The gate line as written (16 intervals, low ends) as door A; the Path B kit; "MARGINAL (no gate host)" | the claim does not get weaker without a named door (§5) |
| K5 | The null ledger; rule 13 (Ir cap); the alignment rule; M, D, G marks; values printed by a script | cheap and useful |
| K6 | The routes table (831 routes, 266 open) as the backlog | it holds the open work of every lane |
| K7 | A tag by `tag.sh` on each speed merge; a PR to main per cycle | no tool change |

### 3.3 START

| # | Start | Detail |
|---|---|---|
| T1 | A standing method file, **AB-STD-1**, adopted by one DL row | §4.4 |
| T2 | **The lever train** on ep9-x64: each READY lever gets its box in 24 h; a gate read runs after each speed merge | §4.2 |
| T3 | **Seven lanes**, with a path owner map and work limits | §4.3 |
| T4 | **A VM queue with a runner** for both VMs; remote check jobs for agents | §4.5 |
| T5 | **Gate doors with dates**, fixed today | §5 |
| T6 | Row form v2 with a lint in the push gate; one board; a 10-line status each day | §4.6 |
| T7 | The exit tail is prepared now, not after the door | §5.4 |
| T8 | A token meter per lane, each day | §8 R5 |
| T9 | Decision rights: the orchestrator decides every item that it can undo and reports it; the one owner item is hardware (a gate host), stated once | MEM |

---

## 4. The new shape of the work, 2026-11-30 to 2026-12-14

### 4.1 Lanes and dates

```
 date     11-30 Mon   12-01 Tue    12-02 Wed    12-03 Thu    12-04 Fri   12-05 Sat   12-06 Sun     12-07 Mon   12-08 Tue   12-10 Thu     12-13 Sun   12-14 Mon
 fixed    T0 accept                                          fz link                 usage reset   review 1    DEPS-BUMP-3  DOOR W 00:00  w63, fuzz   review 2
                                                             gate date               w62 by 13:45  24:00       dispatch                              (kill rule)
 ───────  ─────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
 L1 SPEED  kit R4, MH_P │ P read ► merge │ S' checks ► S' read ► merge │ K builds ► K read ► merge │ JIT-LEAN-V2 │ JUMP-INVERT (after the bump) │ debt work
 L2 GATE   TIE row      │ GR-1 (P)       │ GR-2 (S'): doors A, R can open ───────► GR-3 (K) ───────► ... each merge │ door W │ exit tail ► tag m2-exit
           exit-tail prep: fuzz worker line, fz-arm64 link, Mac unit form, win-x64 cells, `m2-exit` dry run ─────────►│
 L3 T1PREP ADR (fable) ► check ► tier-agnostic JIT infra behind `jit`, no JS runs in it ─────────────────────────────► T1 code at the first open door
 L4 M4CORE scout ► snapshot serializer ► debugger hooks ► L1 lazy compile (parts on the switch path ride the train)
 L5 RT     scout ► runtime skeleton: event loop, ESM + CJS, resolver ► first `node:*` set ► `ep9 -e 0` measure
 L6 AOT    A1H-JOIN + TEST-SPLIT merge (after GR-1; 12-02 12:00 at the latest) ► A1h items 4-6 ► A1 (code cache, `ep9c build --bytecode`)
 L7 SPEC   the M3 tail: 57 routes, in batches of about 10
 L0 OPS    DL section 27, tools │ R30 │ status each day ─────────────────────────────► w62, report 1 │ bump │ ─────────► w63, report 2
 ───────  ─────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
 x64 VM    M16-FUZZ-H (night) │ P read, GR-1 │ S' read, GR-2 │ untimed pack; K read; GR-3 ...  │ health fuzz (Sun night) │ ... │ counted batch at a door
 arm64 VM  fz link + smoke       │ remote checks, kit suites, aarch64 jobs: all day, also beside a timed x64 job ──────────────► counted batch (counted false)
```

Dates after 12-01 are G. Fixed inputs: fuzz link gate 2026-12-04, usage reset 2026-12-06 00:00, w62 by 2026-12-06 13:45, DEPS-BUMP-3 dispatch 2026-12-08 (M: P21 §0.1).

### 4.2 Lane L1, the lever train (the first priority)

```
 BUILD ─► 0-BOX CHECKS ─► MH + CI ─► TICKET (pushed) ─► 2 SESSIONS ─► VERDICT (script) ─► MERGE ─► TAG ─► GATE READ ─► next car
          disasm diff of the     clause job   before        2.6-3.2 h     1 row            --no-ff    tag.sh    2 sessions, 1.5 h
          596 handlers (R-C),    + side CI    session 1                   + 1 file                              doors of §5 read
          Ir, unit tests         (2-2.7 h)                  a STRONG or WEAK cell ─► 2 more sessions, read once on 124 pairs (confirm stage)
```

| Car | Content | Source of the gain | Earliest read (G) | Notes |
|---|---|---|---|---|
| 1 | **P** = CTOR-FIT, SHAPE-CACHE, SRC-HASH (no code change; the SET-16 binaries have arm P) | x1.036-1.038 (M: r3 §2.2) | 12-01 | the pilot of the new form on a set with almost no engine risk; a new set with a new read (K2 holds) |
| 2 | **S'** = CHARCODE' + TO-BOOL' on the P base. Arms: 0, C', T', S', 0'. Fallback order S', C', T' | x1.02 over P (G: r3 §2.5) | 12-02 to 12-03 | seam rules R-A, R-B, R-C of r3 §2.5 hold for every member from now on |
| 3 | **K set** = MEGA-LEAN, NL-1, LIST-FIT, each its own arm | x1.015 center, x1.022 with the anchor (G: r3 §3) | 12-04 to 12-06 | no model floor (S5); TD-5c is an untimed information job |
| 4 | JIT-LEAN-V2 (jit only) | jit x1.002 (G) | with car 3 | helps the pair of door R |
| 5 | JUMP-INVERT | x1.001-1.006 (G) | after the bump merge | DL M16-PRE-MONTH17 line (6), kept |
| - | NL-2 (named-load redesign) | bound x1.018-1.032 (D on M: r3 §3) | design paper only in this window (fable) | it needs a T1 contract row; it is the debt path if door W opens |

Time of one car from READY to "merged and gate read": about 9 h (G: CI 2.7 h, sessions 3.2 h, merge and tag 0.5 h, gate read 1.5 h, slack 1 h). Sessions are then about 50% of the wall, against 12% (fact 2).

### 4.3 Lanes, roles, models and limits

| Lane | First items | PLAN basis | Roles at once (model) | Builds where |
|---|---|---|---|---|
| L1 SPEED | cars 1-5 | CORE, M2 | 2 builders (opus) + 1 MH and ticket role (opus); NL-2 design (fable) | the 2 Mac compile slots first; else the VM check job |
| L2 GATE + EXIT | gate reads; the exit-tail prep list of §5.4 | 09:101-113 | the orchestrator + 1 kit role (opus) + 1 lookup role (sonnet) | no engine build |
| L3 T1-PREP | ADR for the tier-agnostic JIT infra (code memory, masm, unwind, dispatch slot, OSR frame form); then the code behind `jit` | 09:37; 09:296 | 1 design (fable), 1 adversarial check (opus), then 1-2 impl (opus) | VM check job. Review: 2 Claude reviewers + a verifier for JIT-memory code (M: MEM) |
| L4 M4-CORE | snapshot serializer, interpreter debugger hooks, L1 lazy compile | 09 M4 scope ("CORE-owned engine items") | 1 scout (sonnet), 1 impl (opus) | VM check job |
| L5 RT | runtime skeleton: event loop, ESM + CJS, resolver, first `node:*` set | 09: M4 depends on "M1; parts of M3; D5 decided"; D5 is decided (M: 11-decisions.md:91) | 1 design (fable, 1 day), 2 impl (opus) | VM check job; new crates, off the switch path |
| L6 AOT | A1H-JOIN merge; A1h items 4-6; A1 | 09: "A1h and A2 after M1 exit, A1 in M4" | 1 impl (opus) | VM check job |
| L7 SPEC | the M3 tail (57 routes) | 09:27 (SPEC runs; M3 closes after M2) | 1 impl (opus) per batch | VM check job; test262 on ep9-x64 (18 s, M: MEM) |
| L0 OPS | tools, records, the bump, MODES-CHECK, R30 | user rules | 1 tools role (opus) on day 0-1; 1 records role (sonnet) each day | scripts only |

Limits (each is a line of the operating sheet):

1. At most 2 compiling agents on the Mac (user rule). L1 has them first. Every other lane builds and tests by a VM check job (§4.5).
2. At most 2 full GitHub CI runs in flight; L1 and L2 first. The inner loop of a lane is the VM job (the VM gives the CI result: M, MEM). A full CI runs once per PR head at READY.
3. A change on the switch path list (the list of DL M16-PRE-SWITCH) merges only as a car of the train. A change off the list merges on CI and review alone.
4. One writer per worktree; grants by the owner map MAP17 and a DL row (user rule).
5. Token budget per day (G): L1 3.5 M, L3 2.5 M, L4 2.0 M, L5 2.0 M, L6 1.0 M, L7 1.0 M, L2 0.8 M, L0 1.2 M = 14.0 M (the mean of months 8-16 was 16.8 M a day, D: 317.0 / 18.9). If the meter shows a weekly stop ahead, lanes pause in this order: L7, L5, L6, L4, L3. L1 and L2 do not pause.
6. Review: one Codex round per code PR; a second round only for (a) and (b) fixes; then stop (M: the user rule in CLAUDE.md).

### 4.4 The read form (AB-STD-1) and what a read writes

AB-STD-1 = form F1b (r2 §2.2: decision cell, M1-M6, KILL, VOID, 14 guard cells, STRONG and WEAK at 1.010) with 5 changes. It is one file in the repo (`docs/method/ab-std-1.md`), adopted by one DL row before the next data. A later change makes AB-STD-2, in a cycle review, from the null ledger (the sense of rule 93, kept).

| # | Change | Why | Risk |
|---|---|---|---|
| C1 | **Confirm stage.** If the 2-session read has a STRONG or WEAK guard cell and M1-M6 hold, 2 more sessions run. The read is then made once on 124 pairs: GUARD-FAIL only if a cell is STRONG at R 46 of 124; else the MERGE lines are read on 124 pairs. It takes the place of ONE MORE BOX | false GUARD-FAIL 21.8% ─► 1.7% (D on G: r2 §3.4, §5.1 M-1) | a true +1.0% cost is caught in 24-43% of reads, not 38-55%; +1.5% is unchanged at 86-100% (D: r2 §3.4). Held by the gate read after each merge (C5) |
| C2 | **Arms with a fallback order.** The ticket names the arms and the order. Each arm gets its own word by the same lines. The first arm in the order with the word MERGE merges | S6 | more arms, more guard families. A null arm cannot read MERGE by this (M1, M2 hold per arm) |
| C3 | **Per-session guard values** and a two-mode check in the read text | r2 §5.1 M-2: a session jump is then seen | none |
| C4 | **Seam rules** R-A, R-B, R-C (r3 §2.5): a seam sits after the member's own trigger test; no new bytes on a hot handler path that the member does not take; a disasm diff of the 596 handlers before any box | the 2 STRONG cells came from the arm form | none |
| C5 | **A gate read after each speed merge**, with a revert line: a gate cell whose low end falls by more than 1.5 pt against the last gate read, in both sessions, starts a revert commit of that merge | the guard is a +1.5% detector (fact 6) | session noise of 2.5 pt on the jit TS ratio (fact 9): the line needs both sessions, so one session draw does not revert |

What a read writes:

```
 BEFORE THE DATA   reads/<set>/ticket.txt   about 40 lines, printed by a script: set, member heads, arms, fallback order, M (full sha),
                                            R, kit sums, method version. One commit, pushed before session 1 (the push time is the proof)
 AFTER THE DATA    reads/<set>/read.txt     the pooled read text, as today
                   1 DL row (v2 form)       id | date | word | decision cell | worst guard cell | file + one sha256.  At most 1,500 B
 ON MERGE          1 DL row (v2 form)       merge commit, tag, tag CI
 NOT WRITTEN       AB9x, G8 (unless G8 is used), BOX, SWITCH, MONTH+1, PICK, CLAUSE rows; odds prints per read (they go once into the method file)
```

Target per read: 2-3 rows and 4 KB (from 9 rows and 170 KB); at most 12 agents and 3 M tokens (from 79 and 17.3 M); at most 9 h from READY to the gate read (from 21.7 h to the end row).

### 4.5 What runs on each VM

```
 ep9-x64 (32 cores)                                         ep9-arm64 (16 cores)
 ─ timed, alone on the VM (user rule):                      ─ never idle by rule (S8):
     an A/B read: 2 sessions, 2.6-3.2 h                         VM check jobs of the lanes (build, filtered tests, clippy)
     a confirm stage: +2 sessions, only on a trigger            kit self-test suites; aarch64 SIMD bodies
     a gate read: 2 sessions, 1.4 h (M: TIE, 0.71 + 0.69)       the fuzz link job; uncounted aarch64 Fuzzilli when no job waits
 ─ untimed, packed to 32 cores, in every other hour:        ─ at a door: the counted batch (counted false, as P21 §8.3)
     VM check jobs; test262 + GC shards; cachegrind (TD-5c,
     Ir); forced SIMD bodies; the SWEEP-X86 line
 ─ Sunday night: the health fuzz of the cycle (8 h)         ─ Sunday night: the health fuzz of the cycle
 ─ at a door: the counted batch, 512 CPU-h
 timed work per day: about 4 h of 24 (17%, D); the rest is for the lanes
```

- **The queue.** One dir, one job file per job (VM, kind, cores, minutes, script sha256). Agents write job files into an inbox. The orchestrator accepts a job by a move into the queue. A runner script of the orchestrator (detached, with the hard timer form that the kits have) runs azbox for each job in order: start, put, run, get, next; stop when the queue is empty. So "only the orchestrator runs azbox" holds, and no job waits for an orchestrator turn (rule 6 (i) of P21, made real: OL M6-ORCH-1932 records that no queue file existed).
- **The VM check job.** Input: a pushed sha, crates, a test filter. It syncs by git archive (verified V2, M: MEM), builds on a warm target and returns one result file. It is the build loop of every lane without a Mac slot. A VM stays up while its queue has jobs (M: MEM, "may stay up between jobs when the next job is near").
- **The counted batch** at a door: 512 CPU-h need 16.0 h on 32 children, and 42.7 h on the 12 children that the month-15 log showed (D on M: P21 §0.4 item 6). The worker-line fix is item 1 of the exit-tail prep.

### 4.6 The orchestrator loop

```
 OLD   plan month ─► row drafts ─► checks ─► "MY CALL" per step ─► one job ─► wait ─► row ─► checks ─► next step     (serial, hand-driven)
 NEW   event (a job result file, a CI word, a review end) ─► the standing table gives the next step ─► board line ─► next event
       a decision row only for a case that the tables do not hold
```

| Part | Form |
|---|---|
| The operating sheet | one scratch file, at most 300 lines: the lanes, the limits of §4.3, the method names (AB-STD-1, the gate doors), the standing tables "word ─► next step". Its decisions are DL rows of one new section (27), at most 12 rows of at most 1,500 B |
| The board | one TSV: lane, item, state (BUILD, CHECK, CI, READY, QUEUED, READ, MERGED, KILLED), owner, next event. The status of each day is 10 lines printed from it |
| Row form v2 | id, date, word or decision, 1-3 numbers, one evidence file with one sha256. A lint in the push gate refuses a new row above 1,500 B or with a number that its file does not hold |
| Records | 1 records role (sonnet) each day turns the board and the result files into rows. Docs pushes: at most 3 a day, plus a ticket push before each read |
| Cycles | 7 calendar days, Monday to Sunday. At the end of a cycle: MODES-CHECK (user rule), the health fuzz (user rule: "a month" of the fuzz rule = one cycle), a 1-page report printed from the board and the reads, a PR to main |
| Workflows | one template per item kind. CODE: impl (opus) ─► VM check ─► Codex review in the background + 1 verifier (opus) ─► fixer (opus) ─► CI. READ: scripts; 1 role for the MH. DESIGN: 1 fable + 1 opus check + 1 fixer. At most 9 agents each (kept) |

---

## 5. The gate decision: what ends M2, and how it is read

### 5.1 Three doors, fixed today, before the next gate data

```
 every gate read (ep9-x64, the ported Path B kit, 2 sessions x 31 rounds, both builds; read once per head) prints 3 lines:

 DOOR A  as written     all 16 intervals AGREE above (the 4 TS low ends >= 1.000)                       opens at any gate read
 DOOR R  option R       the 8 jitless intervals AGREE above (TS jitless low ends >= 1.000, as written),  opens at any gate read
                        the jit intervals of items 1, 2, 6 AGREE above, and on TS the session median
                        of t(jit) / t(jitless) is <= 1.03 in both sessions (DL M11-PRE-OPTION-R)
 DOOR W  dated debt     not before 2026-12-10 00:00. Every item but TS as written; TS jitless low ends   opens on the newest gate
                        >= 0.98 and TS jit low ends >= 0.95 in both sessions; every arm with the word     read at that hour, or
                        MERGE is merged. Words: "M2 exit with x86 TS parity debt"                         on a later one
 NO DOOR at 12-10       the floors of door W fail ─► the hard gate holds; T1 code does not start; §9 kill rule
```

| Door | What it changes in the claim | Docs edit | Risk | What holds the risk |
|---|---|---|---|---|
| A | nothing | none | a pass by a session draw (fact 9) | "MARGINAL (no gate host)" stays; the exit read is on the candidate tag |
| R | the jit build claims "profiling costs at most 3% over the jitless build", not ">= node --jitless", on TS on linux-x64 | 09 item 10 and 10:157, by one docs PR | a user of the jit build on Zen 5 sees TS up to about 3% behind node --jitless until T1 exists | the text was registered on 2026-11-22, before the data of months 12-16 (M: DL M11-PRE-OPTION-R). JIT mode runs T1 and T2 above T0; M5 has its own TS gate (PLAN:220). The status says "jit TS by option R" |
| W | M2 exits with a named debt on TS wall time on linux-x64 | 09 §5 (the debt rule covers item 3 on x86), 09 rule "M5 may start only if ...", PLAN:244; a root-cause ADR | a false parity claim of up to 2-5% on TS on Zen 5 | never the word PASS; the debt line is "TS on the linux-x64 gate host >= 1.0x node --jitless, low ends, in the jitless build", due at M5 exit (the 09 §5.3 form); the cell is read at each tag; lane L1 goes on (K set, NL-2) |

Notes on door R (plain statement of what is and is not after the data):

- The adoption is a logged decision of the orchestrator under the standing order "decide yourself" and the owner order of 2026-11-30 (OL M6-ORCH-1944). The registered text says that the owner takes the option. So the status names it in its first line, and the owner can strike it with one word until the tag `m2-exit`.
- The text leaves open if the bound reads a median or an interval (r2 §5.2). This design takes the session median, because the pair is read as a median in DL M13-END-PATHB and in line (1) of DL M16-PRE-MONTH17, both written before the HOST-TIE data. The HOST-TIE medians are 1.026 and 1.011; the high end of session 1 is 1.034 (D: TIE:363). So the choice is made with these data seen, and in the interval form session 1 would not hold. The judge of this run can take the interval form; door W then carries the jit half.
- Door R covers the jit TS cell where it is counted (item 3 in the jit build; item 10). It is read only after the jitless cells pass as written.

Notes on door W:

- The floors are far from the noise by design: with P alone merged the low ends are 0.964-0.978 (jit) and 0.991-1.003 (jitless) (D, §2.3). 0.95 is the x86 TS target of plan v14 §0.2 row 3 (M: TIE:35). A floor near the cells would repeat the stuck form.
- The date stands whatever the data. No door text is re-worded after T0.
- Overridden line: DL M16-PRE-MONTH17 (5c) ("the status restates the option paper with K as the default"). New facts: the owner order (OL M6-ORCH-1944) and the HOST-TIE cells (OL M6-ORCH-1946). Line (4) of that row ("the A/B form is the block, not the engine") agrees with §4.4.

### 5.2 What a door starts

```
 a door opens on tag X ─► X is the exit candidate; no change on the switch path merges until the exit tag
     ├─ T1 code may start (JS in a JIT tier), on side branches, the same hour       (09: "M5 may start only if ..." is met, or met with debt)
     ├─ the counted batch: 512 CPU-h on ep9-x64 (+ ep9-arm64, counted false)         16 h with 32 children (D)
     ├─ the exit-inputs CI on X; the Mac units on X; the win-x64 cells               in parallel
     └─ `cargo xtask m2-exit` per column ─► the M2 report ─► tag m2-exit ─► PR to main ─► M3 close can follow (09:27)
 tail time: about 1.5-2.5 days (G), against est. 3.5-4.5 days (P20 §0.4): the parts run at once and the prep is done before
```

### 5.3 The odds (all G)

| Event | By 12-07 24:00 | By 12-10 | By 12-14 |
|---|---|---|---|
| Door A | about 25% | 30% | 35% |
| Door A or R | about 60% (range 40-75%) | 70% | 75% |
| Any door | - | about 90% | 90% |
| Tag `m2-exit` | 35% | 55% | about 75% |

Basis: P merges at about 90% (fact 7, and C1). S' or one of its fallback arms merges at about 75%. With S' merged the jitless low ends read 1.004-1.035 (D, §2.3); the session move of the jitless ratio is 0.8 pt (fact 9).

### 5.4 The exit-tail prep (lane L2, starts on day 1)

| # | Item | Why now | Owner |
|---|---|---|---|
| 1 | The Fuzzilli worker line: 12 children under JOBS=24 | 42.7 h against 16.0 h for the counted batch (D on M) | kit role (opus) |
| 2 | FUZZ-AARCH64-LINK (gate date 2026-12-04) | the arm64 half of the batch | `fz-arm64` role (opus) |
| 3 | The Mac units of the exit under the Mac light rule: confirm the form (quiet slot, how many minutes) | a gate unit is the only timed Mac job; it must not be a new design step at the exit (G: the form is P21 by reference to DL M13-PRE-SWITCH) | lookup (sonnet) + the orchestrator |
| 4 | The win-x64 cells (09:66 form, the count rule) | NO AGREEMENT at the last read (M: r4 §3.1) | lookup (sonnet), then a CI leg |
| 5 | A dry run of `cargo xtask m2-exit` on the HOST-TIE files | finds tool gaps before the door | kit role (opus) |

---

## 6. The first 10 actions, in order

| # | When (G) | Action | Owner (model) |
|---|---|---|---|
| 1 | 11-30 evening | Accept the redesign: DL section 27 with at most 12 rows in form v2 (accept; row form v2; AB-STD-1 by file; the 3 doors; the lanes and the retired rows V12-D3, V12-D14, rule 1 freeze, rule 124 (4), the floor of rule 118; the cycle form; the HOST-TIE read as information; the month-16 end). One Codex review of the method file and the door rows runs in the background | the orchestrator; 1 writer (opus), 1 quote and id check (sonnet) |
| 2 | 11-30 evening | Start the tools item (scripts and CI text only: no compile slot): kit R4 (confirm stage, per-session guard print, arm list from the ticket; self-tests and mutants as kit R3), the ticket and verdict printers on `fill.py`, the row lint, the clause as one CI job from `oracle.py` + `lines23.py`, the VM queue runner, the VM check job | workflow TOOLS: 3 impl (opus), 1 check (opus) |
| 3 | 11-30 night | VMs: M16-FUZZ-H on ep9-x64 for 8 h (free by about 05:00). On ep9-arm64: the fz-arm64 link job with its 60 s smoke (a ticket, no 18 KB row), then the kit R4 suites and the first VM check jobs; uncounted aarch64 Fuzzilli only while its queue is empty | the orchestrator (azbox) |
| 4 | 11-30 night | Car 1: build MH_P (CODE_HEAD without CHARCODE, TO-BOOL and the switch) on `m2/m16`; run the clause job (R = arm P) and the side CI; print the ticket. It takes the first free Mac compile slot | workflow P-PILOT: 1 impl (opus), 1 check (opus) |
| 5 | 11-30 night | Car 2 starts: TO-BOOL' and CHARCODE' by r3 §2.5, with the 0-box checks (disasm diff, ic-stats counts on raytrace, unit and truth-table tests, the release-profile run). The open owner item of CHARCODE takes its safe option in the same change (the stack test; M: P21 §4.2 names the item). The CTOR-FIT item (leave rule R-C1) stays as built in car 1 and is settled by one DL row | workflow S-PRIME: 2 impl (opus; one Mac compile slot at once, the second when MH_P is done), 1 check (opus) |
| 6 | 12-01 morning | Open lanes L3, L4, L5 with a design or scout step (no compile on day 1): the T1-prep ADR; the M4 CORE scout; the RT skeleton design. MAP17 gives the path owners | the orchestrator; L3 and L5 design (fable); scouts (sonnet) |
| 7 | 12-01 | Car 1 read on ep9-x64: ticket push ─► 2 sessions ─► verdict row. On MERGE: merge, tag, then GR-1 the same night. It gives t on ep9-x64 for the first time (rule 101) | the orchestrator; the scripts |
| 8 | 12-02 | The base merges A1H-JOIN and TEST-SPLIT go into the line after GR-1, and at 12-02 12:00 at the latest, whatever car 1 did. R30 = this redesign round goes into `docs/research/` with its 4 research files and the designs as artifacts | L6 role (opus); 1 writer (opus) + 1 check (sonnet) |
| 9 | 12-02 to 12-03 | Car 2 read (arms 0, C', T', S', 0') ─► merge the first arm with MERGE ─► GR-2. Doors A and R are read. On a door: §5.2 starts in the same hour | the orchestrator; the scripts |
| 10 | 12-03 to 12-07 | Car 3 (K set) and car 4 as they get READY; lanes L3-L7 on VM check jobs; the status each day; on 12-06 w62 (by 13:45) and the health fuzz of the cycle; on 12-07 24:00 review 1 with the measures of §9 | lane roles (opus); MODES-CHECK workflow (opus, fable for the synthesis); the orchestrator |

---

## 7. The running items

| Item | State (M) | What happens |
|---|---|---|
| HOST-TIE session 2 | done; both sessions VALID; base cells READY (OL M6-ORCH-1946; TIE:405-406) | one information row in form v2; a cleaned copy of the compare text (no scratch paths) goes into `docs/measurements/`. Its cells are the base of t and of the revert line C5 |
| The fz-arm64 link gate (FUZZ-AARCH64-LINK, 2026-12-04) | the row M16-P1-FZLINK is drafted (18 KB) and held at check finding F6 (OL M6-ORCH-1945) | no third check round. The row is cut to form v2 with the job script as its file. The job runs tonight on ep9-arm64 (action 3). The gate date holds |
| A1H-JOIN and TEST-SPLIT prep | workflow wf_88a9702d runs (2 impl, the 2 compile slots; OL M6-ORCH-1942) | it goes on. Both merge into the line after GR-1, and at 12-02 12:00 at the latest (A1H-JOIN moves `Cargo.lock`, which is on the switch path list, M: DL M13-PRE-SWITCH; so it does not merge between the P ticket and the P merge). No more re-due |
| DEPS-BUMP-3 | due 2026-12-08, not before (P21 §0.1; the user rule of 14 days) | dispatch on 12-08 on a side branch. No open door: it merges as a car (a gate read before and after; the oxc pin is on the switch path list). An exit candidate exists: it builds and waits for the exit tag (P21 §9 form). JUMP-INVERT comes after it |
| M16-FUZZ-H | not run yet; month 16 ends with the accept of this redesign | it runs tonight on ep9-x64, 8 h; ep9-arm64 runs the link job and its smoke, then check jobs (action 3). One read row in form v2 |
| R30 | planned as the month-16 research record | it becomes the record of this redesign run (r1-r4, the 3 designs, the judge text, the synthesis), action 8. The user rule "research into the repo" holds |
| Plan v22 | not started | not written. The operating sheet and DL section 27 take its place (§4.6). The MEGA-LEAN design start that waited for this redesign (OL M6-ORCH-1944) starts as car 3 |
| The month-16 end | SET-16 end row is public; LEVER-23 NOT RUN (OL M6-ORCH-1943) | one end row in form v2. No month report of the long form: the 1-page report of review 1 covers month 16 and cycle 1 |
| MODES-CHECK w62 | by 2026-12-06 13:45 (P21 rule 29) | kept. From now on it runs each cycle, and for each ADR of lane L3. It does not run at each train tag (a logged change of how the weekly user rule is applied) |

---

## 8. The risks, and how each is held

| # | Risk | Held by |
|---|---|---|
| R1 | A slow lever merges (lighter guard, C1) | +1.5% is caught in 86-100% of reads (D: r2 §3.4); a gate read after each merge with the revert line (C5); rule 13 in CI; seam rules R-A to R-C |
| R2 | A wrong record (fewer checks) | values printed by a script; the row lint; evidence files with a sum; the DL stays append-only with correction rows; each cycle 1 audit of 10 rows (sonnet) |
| R3 | A false parity claim (doors R, W) | the words of each door; the debt line due at M5 exit; the TS cell is printed at each tag; the owner can strike a door until the exit tag |
| R4 | Lanes collide (conflicts; CI of 114-162 min; 2 Mac compile slots) | MAP17 path owners; switch-path changes only as train cars; at most 2 full CI runs, L1 and L2 first; the VM check job as the inner loop |
| R5 | A weekly token stop (3 in 9 days, M: r4 §2.3) | the budget and the pause order of §4.3 item 5; the meter each day; the reset of 2026-12-06 00:00 is in the schedule |
| R6 | The orchestrator is the limit (the one azbox user, the one row writer) | the runner; the standing tables; the records role; no "MY CALL" for a step that a table holds |
| R7 | T1-prep work is lost if no door opens | the infra is tier-agnostic and PLAN wants it before M5 (09:37, 09:296) |
| R8 | The gate read moves by session (fact 9) | door R reads a same-round pair, where the session move cancels; doors A and W need both sessions; the floors of W are 2-4 pt from the expected cells |
| R9 | Public text holds a private fact (scratch paths, host facts, a privately reported item) | the push scan and the public rules do not change; evidence files go through the clean step before a commit |
| R10 | The Mac gets heavy work again | lanes build on the VMs; briefs carry the light rule; the Mac units of the exit are item 3 of §5.4 |
| R11 | Codex stops on JIT-memory code (lane L3) | 2 Claude reviewers and a verifier from the start, logged (M: MEM) |
| R12 | The merge head is not the read code (clause as a CI job) | 2 readers as code, with mutants; C4; the gate read after the merge |
| R13 | The P read has a kit or form defect (a new form on day 1) | car 1 has no new engine code, so a defect costs one session pair; the confirm stage is only added code in the read script, with self-tests on ep9-arm64 before session 1 |
| R14 | A door opens and a later read falls under it | the exit candidate is frozen on the switch path; the exit read is the read of record |

---

## 9. The measures of success, and the kill rule of this redesign

### 9.1 Measures

| # | Measure | Before (M or D) | Target | Read at |
|---|---|---|---|---|
| 1 | A verdict for car 1, with at most 3 rows, 12 agents, 3 M tokens | 9 rows, 79 agents, 17.3 M (r2 §4.1) | by 12-01 24:00 | the board |
| 2 | Speed merges on the line | 0 since 2026-11-26 | at least 1 by 12-02 24:00; at least x1.05 on TS jitless (A/B product) by 12-04 24:00 | git; the verdict rows |
| 3 | Gate reads on ep9-x64 after HOST-TIE | 0 | 1 by 12-02; 3 by 12-07 | the reads |
| 4 | Wall from READY to the gate read of a car | 21.7 h to the end row | at most 9 h | the board |
| 5 | A gate door | none | A or R by 12-07 24:00 at about 60% (G); a door by 12-10 | §5 |
| 6 | Tag `m2-exit` | none | by 12-14 at about 75% (G) | git |
| 7 | T1 code (JS in a JIT tier) started | blocked | on the day of the first door; 12-10 at the latest | the board |
| 8 | Records share of the tokens | 39% (months 8-16); 60% (month 16) (r1 §6.2) | at most 20% in each cycle | the meter (the r1 classifier) |
| 9 | DL growth | 1.07 MB since `m13-p1` (r1 §6.3) | at most 150 KB per cycle; new rows at most 1,500 B | `wc -c`; the lint |
| 10 | Engine commits per week, all origin refs | 136 (r4 §2.3) | at least 250 in cycle 1; at least 300 in cycle 2 | the r4 command |
| 11 | Lanes with a merged PR | 1 | at least 4 of 7 by 12-07; 6 of 7 by 12-14 | git |
| 12 | VM hours with a job | x64 timed 12% of a read day; arm64 idle by rule | each VM at least 50% of the hours of a cycle | the queue log |

### 9.2 The kill rule

```
 REVIEW 1, 2026-12-07 24:00.  The redesign is KILLED if one of these holds:
   K-a  no speed merge is on the line (measure 2 fails in full)
   K-b  the records share of cycle 1 is above 30%
   K-c  fewer than 3 lanes have a merged PR
   then: no new lane item starts; L1 and L2 go on in the smallest form (one car at a time, script records only);
         2 agents (opus) write a 1-page cause note in 4 h; the status tells the owner that the redesign failed, with the note.
         The doors of §5 do not move: they are gate lines, not process lines.

 REVIEW 2, 2026-12-14.  The redesign is KILLED if no door is open (the floors of door W failed at 12-10 and after).
   then: the engine is short on this host by more than the levers in hand; the hard gate holds; the 2 paths left are NL-2 (a product
         call on the handler ABI) and a gate host of another CPU model (hardware: the one owner item). The status says so in line 1.

 AT ANY HOUR.  The train stops, and the last merge is reverted by a revert commit, if:
   the revert line C5 fires; or the line is red in CI for more than 6 h; or a record is found wrong in a way that changed a merge word.
   The agent-read clause (2 readers) comes back for the next 2 cars.
```

---

## 10. Not verified, and limits

| # | Item | Mark |
|---|---|---|
| 1 | t on ep9-x64 is not read; every low end "after a merge" in §2.3 is D on G | GR-1 gives the first value |
| 2 | The session move of the gate ratio (fact 9) rests on 2 sessions | G for its size |
| 3 | The gain of S' and of the K set | G (r3) |
| 4 | The time of the VM check job and of the runner | G: not built |
| 5 | The token budget per lane and the records share target | G; the classifier of r1 is good to about 10 points |
| 6 | That A1H-JOIN, TEST-SPLIT and the lanes L4-L7 need no rule beyond those named here; the texts of the 2 owner items of the set (CHARCODE stack test, CTOR-FIT R-C1) | not checked file by file; MAP17 must check each path against the switch path list; the 2 item texts were not read |
| 7 | The Mac unit form of the exit under the Mac light rule | not read; item 3 of §5.4 |
| 8 | The odds of §5.3 | G |
| 9 | Rules 1-125: this file names the rules that it changes by the texts in P21 §2 and r2 §2.2 (rules 1, 6, 21, 29, 93, 96, 101, 104, 105, 111, 115, 117, 118, 122, 123, 124). The other rules were not read one by one; the operating sheet must list each as kept, changed or retired | limit |

## Appendix: the script of §2.3 and §4.5 (python3 -I, stdlib)

```python
from math import log, exp
lo = {"jit s1": 0.942, "jit s2": 0.972, "jitless s1": 0.968, "jitless s2": 0.980}   # TIE:398, :402
opts = [("P only", 1.0382, 1.0362), ("S as read", 1.0648, 1.0619), ("S'", 1.0583, 1.0566), ("S' + K", 1.0738, 1.0720)]
for t in (0.626, 1.0):
    for name, gj, gl in opts:
        tl = 0.662 if t == 0.626 else t
        r = {k: lo[k] * exp((t if k.startswith("jit ") else tl) * log(gj if k.startswith("jit ") else gl)) for k in lo}
        print(t, name, " ".join("%s %.3f" % kv for kv in r.items()))
print("need at the worst low end: %.4f" % (1 / 0.942))                        # 1.0616
print("session move: jit %.3f jitless %.3f" % (0.975 / 0.951, 0.985 / 0.977)) # 1.025, 1.008 (TIE:29, :85)
print("pair: %.3f %.3f; high end s1 %.3f" % (1 / 0.975, 1 / 0.989, 1 / 0.967)) # 1.026, 1.011, 1.034 (TIE:363)
print("batch h: %.1f %.1f" % (512 / 32, 512 / 12))                             # 16.0, 42.7
print("timed share of a day: %.0f%%" % (100 * (2.55 + 1.5) / 24))              # 17
print("tokens a day, months 8-16: %.1f M" % (317.0 / 18.9))                    # 16.8
```
