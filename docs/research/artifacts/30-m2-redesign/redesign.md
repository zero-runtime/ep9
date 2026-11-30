# Redesign: one plan to move ep9 forward (2026-11-30)

Synthesis of workflow M2-REDESIGN (OL M6-ORCH-1944, -1946). Written 2026-11-30, about 17:10 +0800 (after OL M6-ORCH-1948). Read only: 0 repo writes, 0 builds, 0 VM jobs, 0 network.
This file is a plan for the orchestrator. No decision is in force until the orchestrator logs it (DL section 27). The owner can strike each item.

**Inputs read in full:** r1-history, r2-gate, r3-engine, r4-roadmap, d1-gate, d2-engine, d3-process, judge (this folder) and the HOST-TIE compare text (all 417 lines).
**Checked by me (Appendix B):** the quoted PLAN lines, the option R row, the M16-PRE-MONTH17 row, the SET-16 read text, the merge-head draft code at the CHARCODE hop, OL rows -1930 to -1948, the user rule files, plan v21 on fuzz and MODES-CHECK. I ran 2 scripts (Appendix A).

**Marks.** **M** = measured (file:line, row id or command). **D** = derived (the math or the script is shown). **G** = guess or judgment.

**Short names.** S = the orchestrator scratch root (not in the repo). TIE = `S/m2/m16/pathb-port/tie/compare.txt`. RD1 = `S/m2/m16/kit-r3/reads/read-1.txt`. DL = `docs/decisions-log.md` at `origin/m2/m16` = 7a1b72cc (M: `git rev-parse`). 09, 10Q, PLAN = `docs/plan/09-milestones.md`, `docs/plan/10-quality.md`, `docs/PLAN.md` at that head. OL = `S/m1m6/decisions.md`. P21 = `S/m2/plan-v21.md`. MEM = the owner's standing rule notes (not in the repo; names and lines left out of this copy). r1..r4, d1..d3, J = the files of this folder (J = judge.md; J1..J22 = its findings). CALC = Appendix A. pt = 0.01 of a ratio.
Gate ratio = node time / ep9 time (above 1.000 = ep9 is faster). A/B ratio = t(new) / t(base) (below 1.000 = the new code is faster). t = the share of an A/B gain that reaches the gate cell.
P = CTOR-FIT + SHAPE-CACHE + SRC-HASH. C' = CHARCODE with its seam after the host test. T' = TO-BOOL with its cell test in the cold body. K set = MEGA-LEAN + NL-1 + LIST-FIT.

---

## 1. One screen for the owner

```
 WHERE WE ARE          M0 ── M1 ── M2 ══ OPEN on 1 cell ══► T1 (M5) ─► T2 (M7) ─► v1 (M8)        M2 = 3-10% of the work, 59% of the days (D: r4 §0)
 THE CELL              TypeScript workload against node --jitless, Linux x64, gate host ep9-x64 (M: TIE:29, :85)
                       jitless build 0.977 / 0.985     jit build 0.951 / 0.975     (pass = low ends >= 1.000)
 WHAT WE HOLD          a measured gain of x1.062-1.065 on that workload on that host, read 2 times, merged 0 times (M: RD1:43, :45; DL:6819)

 WHY STUCK             1 the read form stops good code: 1 set a month, whole or nothing; a clause read by 35 agents; a guard that 1 session jump can trip
                       2 the gate host changed: the gap is 2-6 pt on ep9-x64, not 0.4-1.7 pt. The plan need table was 3.5-4.7 times too small (D)
                       3 all other work waits for this cell by orchestrator rows, not by PLAN. Records took 60% of the month-16 tokens, engine code 0%

 THE PLAN              MERGE IN PARTS ── 12-01 car 1 = P (x1.036) ─► 12-02 car 2 = C' + T' (2 seam fixes) ─► 12-05 car 3 = K set + small levers
                       READ THE GATE AFTER EACH MERGE on ep9-x64; a pass must hold 2 times (gate read + exit read) before any exit word
                       OPEN THE LANES NOW ── T1 design + JIT infra, runtime (RT), AOT, later M4 items and the M3 tail
                       ONE DATE ── 2026-12-10 24:00: if the cell is still open and the floors hold, T1 work starts under a named debt. M2 stays OPEN
```

1. **The engine is not the block.** The gain in hand is about the size of the gap on the gate host (D: §2.3).
2. **First merge tomorrow.** Car 1 is the 3 clean members (P). Their 14 guard cells read at most 1.0031 in SET-16 (M: RD1:198-211). It is a new head and a new read.
3. **Two small code fixes.** Both STRONG guard cells point at CHARCODE and TO-BOOL (D). The fix moves each seam off the hot path. Est. 1.5-2.5 agent-days (G: r3 §2.5).
4. **The gate stays true.** The jitless build passes only as written. The jit build is read by option R in its registered words. No status says "parity" for a cell that is below.
5. **One dated door.** DEBT-5b on 2026-12-10: T1 work may start under a named debt. No exit word, no `m2-exit` tag, M3 does not close.
6. **Records are cut.** One ticket and one verdict row per read, each at most 1,500 B. The clause is a CI job. No plan v22.
7. **Odds (G).** A speed merge by 12-02: about 85%. The engine line by 12-10: about 30-40%. T1 code that runs JS by 12-11: about 85-90%.
8. **Four owner items, each with a default that runs if the owner says nothing** (§3.2): the debt date, option R, no gate-host purchase, MODES-CHECK at each merge tag.

---

## 2. The diagnosis, with numbers

### 2.1 The state

| Fact | Value | Mark, source |
|---|---|---|
| Open M2 engine cell | item 3 on linux-x64 (TS against `node --jitless`), with its copies 10 and D11 | M: TIE:140-143 |
| The cell on ep9-x64 (EPYC 9V45), tag `m15-p0`, 2 VALID sessions | jit 0.951 [0.942-0.962] / 0.975 [0.972-0.978]; jitless 0.977 [0.968-0.986] / 0.985 [0.980-0.990]; AGREE below | M: TIE:29, :85 |
| Need at the 4 low ends | jit x1.0616 / x1.0288; jitless x1.0331 / x1.0204 | D: CALC 1 |
| Need that plan v21 used (other host) | jit x1.0173 / x1.0152; jitless x1.0070 / x1.0040 | M: P21 §0.3 |
| Other x86 speed items on ep9-x64 | Octane-7 1.92-1.99x QuickJS (line 1.33); v8-v7 1.14-1.19x; splay 1.19-1.22x; memory 0.75 of node (cap 1.2): all AGREE above | M: TIE:27-30, :83-86, :148 |
| Profiling cost of the jit build, t(jit) / t(jitless) on TS, same rounds | 1.026 [1.018-1.034] / 1.011 [1.003-1.014] | D: inverse of TIE:363 |
| CPU-time cells (information) | jit 0.979 / 1.000; jitless 1.000 / 1.007. The CPU form does not pass on this host | M: TIE:286, :316 |
| Session move on the same binaries | TS gate median: 2.4 pt (jit), 0.8 pt (jitless). 16 of 60 ratio cells have session intervals that do not overlap | D: TIE:29, :85; M: TIE:50-79, :106-135 |
| Gain in hand, same host | S / 0: jit 0.9391, jitless 0.9417. P / 0: 0.9632, 0.9651. S / P: 0.9763, 0.9759 | M: RD1:43, :45, :116-119 |
| The 2 STRONG guard cells of SET-16 | t0-branchy jitless 1.0100; raytrace jit 1.0127. The same binaries read 1.0032 and 0.9992 one day before | M: RD1:240; DL:6819 |
| Time with no move of the cell | 105 h since 2026-11-26 07:23; 0 speed merges; 78.2 M tokens; 7.7 box-h | D, M: r1 §9 |
| One read (SET-16) | 21 h 43 min wall, 12% in VM sessions; 79 agents; 17.3 M tokens (the clause: 35 agents, 7.5 M); 9 DL rows, 170 k characters | M, D: r2 §4.1 |
| Month-16 output | 0 engine bytes of 283,915 added bytes; records 60% of tokens | M, D: r1 §6.2, §6.3 |
| Tokens, months 8-16 | 287-317 M (low bounds; 2 counts of one file); 15.2-16.8 M a day; 3 weekly stops in 9 days | M: r1 §6.1; r4 §2.3 |

### 2.2 The cause chain

```
 (a) THE ENGINE HOLDS THE GAIN      x1.062-1.065 on TS, 2 reads of the same 10 binaries (M)              0 engine bytes merged since 11-26 23:01 (M: r4 §2.3)
        │
 (b) THE READ FORM DID NOT          SET-15: MERGE word, then stopped by a clause line and by the words of a carry row (M: r1 §7 L1)
     LET IT MERGE                   SET-16: GUARD-FAIL on 2 cells. 13 of 14 guard cells repeat within A/A noise between the 2 reads;
        │                           raytrace jit moved +1.35 pt (z +8.3) on the same binaries (D: r2 §3.5)
        │                           t0-branchy jitless: likely a real small cost from TO-BOOL, about +0.7% (D by code, G for the size)
        │                           raytrace jit: cause NOT KNOWN (3 candidates: the CHARCODE hop, the TO-BOOL copies, a session draw) (r3 §2.4)
        │                           With 1 jump in 28 cell-reads, a set with no true cost stops in about 22% of reads (range 6-73%; 1 event) (D on G)
        │
 (c) ONE WORD = ONE MONTH           "a set merges whole"; "no third read"; tree freeze; price floor (8 picks NOT RUN with no box) (M: r1 §4.2)
        │                           P alone was clean in SET-16 and did not merge in months 14, 15, 16 (M: r1 §7 L2)
        │
 (d) THE GATE HOST CHANGED          Cloudflare low ends jit 0.983 / 0.985, jitless 0.993 / 0.996  ─►  ep9-x64: 0.942 / 0.972, 0.968 / 0.980 (M)
        │                           need 3.5 times (jit) and 4.7 times (jitless) the planned need, in ln (D: d1 §2.1)
        │
 (e) THE OTHER LANES WAIT           RT idle 3.5 weeks, A1H-JOIN moved 10 times, T1 prep narrowed: by rows V12-D3, V12-D14 and the tree freeze,
        │                           not by PLAN (M: r4 §3.3; DL:4455, :4466)
        │
 (f) RECORDS FILL THE SPACE         39% of the tokens of months 8-16, 60% in month 16; bytes per DL row x3.4; 10 plans in 24.6 days (D: r1 §6)
```

What is **not** the cause (M): a missing engine mechanism (ep9 runs 10.6% fewer instructions than node on TS; the gap is IPC: r3 §1.3), box time (2.33 box-h per read; no VM limit: MEM), the A/A noise on ep9-x64 (0 of 168 null guard cells above 1.010: r2 §3.3), the 7-role cap (1-3 roles ran: r4 §2.3).

### 2.3 What each car does to the 4 gate cells (D on G: CALC 2; cell after = cell x gain^t)

| Merged (A/B gain jit / jitless) | t 0.66: low ends s1 / s2 | t 0.80 | t 1.00 |
|---|---|---|---|
| today | jit 0.942 / 0.972; jitless 0.968 / 0.980 | same | same |
| car 1 = P (x1.038 / x1.036, M) | jit 0.966 / 0.996; jitless 0.991 / 1.003 | 0.971 / 1.002; 0.996 / 1.008 | 0.978 / 1.009; 1.003 / 1.015 |
| + car 2 = C' with the stack test (x1.052 / x1.050, G) | jit 0.974 / 1.005; jitless 0.999 / 1.012 | 0.981 / 1.012; **1.006 / 1.019** | 0.991 / 1.022; 1.016 / 1.029 |
| + T' (x1.056 / x1.054, G) | jit 0.977 / 1.008; jitless 1.002 / 1.015 | 0.984 / 1.015; **1.010 / 1.022** | 0.995 / 1.026; 1.021 / 1.033 |
| + car 3 = K set + JIT-LEAN-V2 (x1.073 / x1.070, G) | jit 0.987 / 1.019; jitless **1.012 / 1.025** | 0.997 / 1.029; 1.022 / 1.034 | 1.011 / 1.043; 1.035 / 1.048 |
| S as read, for scale (x1.065 / x1.062, M) | jit 0.982 / 1.013; jitless 1.007 / 1.020 | 0.991 / 1.022; 1.016 / 1.028 | 1.003 / 1.035; 1.028 / 1.041 |

```
 A/B gain that the worst low end needs for 1.000 (D: CALC 3)      t 0.66      t 0.80      t 1.00
   jitless build                                                 x1.051      x1.041      x1.033      <- in reach after car 2 (t >= 0.8) or car 3
   jit build against node                                        x1.095      x1.078      x1.062      <- not in reach before car 3 at t near 1
   the jit build in the option R form: 1.026 [1.018-1.034] / 1.011 [1.003-1.014] today; about 1.024 [1.016-1.032] / 1.009 [1.001-1.013] after the cars (D on G: CALC 4)
```

1. **The jitless cell is in reach of code that exists** (D on G). It needs car 2 at t of 0.8 or more, or car 3.
2. **The jit cell against node is not in reach in 14 days** (D on G). It reads the profiling cost of the jit build (1.1-2.6%) plus the session move.
3. **The option R cell is near its line.** A session like session 1 misses 1.030 at the high end by 0.1-0.4 pt; a session like session 2 passes with 1.6 pt (D). So the R result depends on the session draw.
4. **t on ep9-x64 is not read** (M: TIE:408-409). The old host gave 0.63-0.93 (D: r1 §5.2). The first gate read after car 1 gives it.

### 2.4 Claims of the 3 designs that this plan does not carry (from J, and 3 checks of mine)

| Claim | Status | What this plan says |
|---|---|---|
| "the merge head drops the CHARCODE hop" (d1, d2) | false (J1, J2). I read 527728ad `slow/call.rs`: `call_property::<1>` returns `char_code_arm(...)` first, and `call_property_host1_from` "reads the FunctionInfo and the host function again (2 loads)" (M: Appendix B) | The merge form keeps the hop and drops the 6 side copies. C' removes the hop in both forms |
| "both STRONG cells come from harness code" | overstated (J3) | t0-branchy jitless: likely TO-BOOL. raytrace jit: cause not known |
| "the read form kills sets by noise" as the main cause | rests on 1 read (J4). WIDE-SET was likely a real cost; SET-15 stopped on words | The confirm stage is cheap, so it is in. It is not sold as the main fix |
| GC-4 "is not a weaker claim" (d1) | false for the jitless cell: 2.3% against 5.1% false pass at parity (J5) | No GC-4. The registered 2-session rule stays, and a pass must hold 2 times |
| H "is a host picked for its result" (d1) | not supported (J7): the owner named the EPYC 7763 before M2 | H stays an owner purchase; the reason text is corrected (D-10) |
| R "word for word" with a 1.040 high end (d2); R by the session median (d3) | tuned after the data (J11, J18) | R in its registered words, with the whole interval (D-4) |
| Date box with a floor of 0.90 (d2) | tests nothing: 4.2 pt under today (J13) | DEBT-5b with floors near the cells; today the jitless floor is NOT met (D: CALC 7) |
| Item 8 counted on older trees (d2) | a gate change not named as one (J15) | No change of the count rule |
| Door W = "M2 exit with debt" + tag `m2-exit` (d3) | against 09:265, 10Q:158 and "prefer the reversible option" (J17) | Under debt M2 stays OPEN; no exit word and no exit tag |
| MODES-CHECK not at each train tag (d3) | against the user rule (J20) | MODES-CHECK at every phase tag |
| "both VMs give 10.7 h" for the counted fuzz batch (d1, and J15) | **mine:** P21 §8.3 counts ep9-x64 only; "arm64 runs the same campaign counted false" (M: plan-v21.md:773) | 16.0 h on ep9-x64 with 32 children; 42.7 h with the 12 children of the month-15 log (D: CALC 6) |
| "ep9-arm64 works beside a timed x64 job from day 1" (d3) | **mine:** the Path B session check has the line "ep9-arm64 idle" (M: TIE:404), and the registered proof route BESIDE-AA is not read (M: routes.tsv) | BESIDE-AA runs once first. arm64 works beside timed x64 jobs after its PASS and a kit change (D-8) |
| Confirm stage "fail only on STRONG at 124 pairs" (r2 M-1, d2, d3) | **mine:** a stricter form has the same false stop and more power (D: CALC 8) | The arm stops on STRONG or WEAK at 124 pairs (D-2) |

---

## 3. The decisions

### 3.1 D-1 to D-12 (each becomes one DL row of section 27, at most 1,500 B, public before any new timed session)

| ID | Decision | Reason | Risk, and what holds it | Rule or plan text that it changes |
|---|---|---|---|---|
| **D-1** | **The speed train.** A lever or a small set is a "car". A car is read when it is READY; nothing waits for a month. Car 1 = P on a fresh head. Car 2 = C' (and T' if it is READY at the same time). Car 3 = K set + JIT-LEAN-V2 (+ T' if late; + a huge-page probe with a kill line) | P read x1.036-1.038 with 14 clean guard cells, and it did not merge for 3 months (M). 8 picks read NOT RUN with no box (M) | A box for a car with no gain: 2.3 box-h, no VM limit (M: MEM). P is chosen with the SET-16 P cells seen: the new read has a new binary and new sessions, and all lines are fixed before it ("a narrowed set is a new set with its own rule-96 row", M: RD1:238). A thin car can miss line M1 (0.990): a member whose arm does not reach M1 alone rides with the next car | Ends "one set a month", "a set merges whole" (rule 115), "no third read", the price floor (rule 118), the PICK rows. Overrides line (4) and line (5c) of DL M16-PRE-MONTH17 (new facts: HOST-TIE, OL M6-ORCH-1946; the owner order, OL -1944). Line (7) applies: tau of record 0.0011; it feeds no word line |
| **D-2** | **The read form AB-STD-1** = form F1b as it is (arms in one binary, 2 sessions x 31 rounds, decision cell, M1-M6, KILL, VOID, 14 guard cells at 1.010) with 6 changes: (1) **confirm stage**: a STRONG or WEAK guard cell with M1-M6 met starts 2 more sessions; the read is made once on 124 pairs; the arm stops if a cell is STRONG or WEAK there. (2) **arms with a fallback order** named in the ticket; the first arm in the order with the word MERGE merges. (3) guard values **per session** in the read text. (4) **seam rules** R-A, R-B, R-C. (5) the **clause as one script job** in CI (`oracle.py` + `lines23.py`, both with self-tests and mutants; M: OL -1920, -1932). (6) **one ticket file** pushed before session 1 and **one verdict row** printed by a script | The 2-session time A/B gave every real merge since month 11 (M: r1 §5.2). False stop of a set with no cost: 21.9% ─► 1.2% (D on G: CALC 8). The clause cost 7.5 M tokens for one read (M) | A true +1.0% cost on one row is caught in 24-44% of reads; +1.5% in 94-100% (D: CALC 8). Held by R-C before the box, rule 13, and the gate read after each merge with its revert line. A reader bug in the clause job: the 2 readers stay as a pair | Replaces the F1b word ONE MORE BOX, the agent-read form of clause F1c, and the row family AB9x, BOX, SWITCH, MONTH+1, PICK, CLAUSE of a read (P21 §2, §3). One file `docs/method/ab-std-1.md`; a later change is AB-STD-2 at a cycle end, from the null ledger (the sense of rule 93) |
| **D-3** | **A gate read after each merged speed head** (GR-n): 2 Path B sessions on the tag on ep9-x64, read once per head. **A pass must hold 2 times:** when GR-n holds line A or line R (§6), the head is frozen and the **exit read of record** (2 more sessions, registered now, never run again) must hold the same line. **Revert line:** a cell of items 1, 2, 6 or a memory cap that leaves the pass side in both sessions starts a revert commit of that merge | No gate read ran for 4.4 days; the plan used the cells of another host (M). With a look after each merge, false passes add up: 6.7% after 3 looks, 11% after 5 for a cell at exact parity; with a second pass 0.05% (jitless) and 0.67% (R cell) (D: J §1.4; CALC 5) | A true 1.010 passes 2 reads in only 21% (D: CALC 5). So the aim is a median of 1.02 or more, not 1.000. The second read costs 1.4 box-h | P21 §10.1 (DL M16-PRE-SWITCH): the month switch read becomes GR-n; the exit read is new and stricter. Rule 101 (t) is read at GR-1 |
| **D-4** | **What ends the M2 engine line.** Jitless build: as written. Jit build: items 1, 2, 6 as written; TS by **option R in its registered words** (DL M11-PRE-OPTION-R, DL:6099): t(jit) / t(jitless) <= 1.03 in the same rounds, read only after the jitless cell passes, with the **whole interval** on the pass side in both sessions. The jit cell against node is printed in every read | The jit build is T0 with profiling on. Item 10 guards the cost of profiling; R reads that cost with no node term. The text is from 2026-11-22, before the data of months 12-16 (M) | The jit claim on x86 TS becomes "profiling costs at most 3% over the jitless build", not ">= node --jitless". Held by the status words, by the printed cell, and by M5's own TS gate (PLAN:220). R may still fail on a session draw (§2.3 item 3); then D-5 carries it | Adopts DL:6099 ("if the owner ever takes option R"): **owner item Q2**. Two readings are named, not hidden: (a) "both boxes" = both sessions on ep9-x64, the host form of DL M16-PRE-SWITCH; (b) the jit-build reading of item 3 (V12-D6, 10Q:154) is the same cell as item 10 on TS, so it takes the same form. One docs PR for 09 item 10 |
| **D-5** | **DEBT-5b, one dated door** (§6.3): on **2026-12-10 24:00**, if the engine line does not hold and the floors hold, T1 work that runs JS may start under a named x86 TS debt. **M2 stays OPEN.** No exit word, no tag `m2-exit`, M3 does not close | Each week without T1 moves v1 by one week (D: r4 §5.2). Every line near the data became a borderline read (0.0325 pt, 1.0100, 0.951 against 0.95). A date cannot be borderline | A JIT tier on a T0 that is 0-3% under node on one workload on one CPU model. The RK1 trigger was Octane-7 below 1.0x QuickJS; it reads 1.92-1.99x (M: 10Q:218; TIE:27, :83). Held by the floors, the root-cause ADR, 1 GATE role, the due point at M5 exit | A dated exception to 09:265, 09:4, 09:36 and PLAN:244, and it extends 09 §5 (written for gate 2 only) to item 3 on x86, by one plan PR: **owner item Q1** |
| **D-6** | **When T1 code that runs JS may start (pass path):** when the engine line holds on a frozen candidate (GR-n + the exit read) and the Mac cells read PASS at their newest valid window. The code stays on lane branches until the tag `m2-exit` | 09:265 names 4 gate families for the M5 start (7-kernel geomean, Octane-7, TS, memory). Item 8 (fuzz) is not in that list (M: 09:265) | My reading of 09:265 against 09:36 ("before the M2 gate") can be too wide (G). Held: no T1 JS merge into the line before the exit tag | A reading of 09:36 and 09:265, logged as a reading |
| **D-7** | **The lanes open now** (§5): T1 design + tier-agnostic JIT infra, RT, AOT; M4-CORE and SPEC after the usage reset. **Merge rule:** a lane PR off the switch path list merges on green CI and review. A lane PR on the list merges only in the window after a gate read and before the next car's base is cut, with a proof of no engine effect (0 changed handlers in the R-C job); else it is a car. No switch-path merge while a candidate is frozen | PLAN allows all of them today (M: 09:37, 09:56; r4 §3.3). RT has been idle 3.5 weeks (D) | Tokens and compile slots (3 weekly stops in 9 days, M). Held by staged starts, the pause order and the compile lease (§5.3, §5.4) | Retires V12-D3 (DL:4455), V12-D14 (DL:4466) and the tree freeze (P21 §2 rule 1). 09:36 stays: no tier that runs JS |
| **D-8** | **The VMs.** One queue file per VM. Agents write job scripts; the orchestrator (later its runner script) runs them with azbox. Lanes without a Mac compile slot build and test by a **VM check job**. **BESIDE-AA runs once** on 12-01; after its PASS, ep9-arm64 runs non-fuzz jobs beside timed x64 jobs | "don't let the cores waste" (M: MEM azure). A timed session uses 3 of 32 cores; arm64 was idle through every read (M: TIE:11; P21 §0.1) | Noise in a timed session. Held: a timed job stays alone on its VM (user rule); the A/A VOID line; the BESIDE-AA proof before the change | Changes rule 124 (4) only after BESIDE-AA reads PASS; then the kit check line "ep9-arm64 idle" (TIE:404) is changed in the same row |
| **D-9** | **Records.** DL row form v2: at most 1,500 B, one evidence file with one sha256; a lint in the push gate. A read writes 1 ticket + 1 verdict row (+ 1 merge row). An uncounted fuzz or smoke run gets one v2 row that names its job script. **No plan v22:** one board (TSV) and one operating sheet (at most 300 lines). Cycles of 7 days with a 1-page report | Records took 39% of the tokens and 60% in month 16; one 60 s smoke got an 18 KB row, 4 agents, 38 min (M: OL -1945) | A wrong value or a private fact in the public repo. Held: values are printed by scripts; the secret scan and the push gate do not change; 1 checker per batch, 1 round | P21 §8.3 keeps "every fuzz run has its DL row first" in the short form. Ends the monthly plan, the month report in its long form, and row check loops of more than 1 round |
| **D-10** | **The host.** ep9-x64 (EPYC 9V45) stays the protocol host. No purchase now. The words stay "MARGINAL (no gate host)". The 7763 CI legs are printed in each cycle report as information | No cloud VM is a gate host (M: 10Q:158). The 9V45 reads lowest of the 3 x86 models (M: r1 §3.2), so it is the strict host | No Linux x64 cell can read PASS without the purchase (M). The owner action names an EPYC 7763 gate host (M: R22:239). TS reads above 1.0 on every 7763 leg and below 1.0 on every other model (M: DL:6243; 1.012-1.041 since 11-22, single CI legs on shared runners: a report, not a gate reading) | None: **owner item Q3** |
| **D-11** | **The 2 open product items of the set.** C' is built **with the stack test** (the safe option: behaviour equal to the base). The CTOR-FIT leave rule stays as built; its route stays open and the merge row says so | C' is rebuilt in any case; the test costs about 0.26 pt (G: plan-v21.md:825) and removes one owner item | 0.26 pt of gain. The owner can drop the test later by one word | Settles the CHARCODE item of DL M15-P1-SET-CUT by the safe side; the CTOR-FIT item is not settled (text not read by me: §10) |
| **D-12** | **The guard on this redesign.** The kill rule of §9.2. After section 27, no gate line changes again before M5 exit without the owner's own words. MODES-CHECK runs at every phase tag (each car tag) and at least every 7 days | A gate that moves 2 times is no gate. The user rule is "at every phase tag" (M: MEM) | MODES-CHECK cost: 0.24-1.1 M tokens per run in months 12-13 (M: usage.tsv). It runs in the background; drift of kind (b) is fixed before the next tag | P21 rule 29 (w62) stays; the car tags are phase tags: **owner item Q4** |

Seam rules (from r3 §2.5): **R-A** a seam sits after the trigger test of its member. **R-B** a member adds no bytes to a hot handler on a path that it does not take. **R-C** before any box, a disasm diff of the 596 `ep9h__` handlers (base, read code in arm 0, each merge head) runs as one CI job; each changed handler must be on the member list of the ticket.

### 3.2 The owner items, each with its default

The standing order is "Don't ask me questions ... decide yourself" (M: MEM). So each default runs, and the status states it once in its first lines.

| # | Item | Default that runs | Why it is the owner's |
|---|---|---|---|
| Q1 | May T1 code that runs JS start under a named x86 TS debt on 2026-12-10 24:00 if the engine line does not hold? | **Yes, by DEBT-5b** (§6.3). M2 stays OPEN in every status | It changes the hard-gate rule 09:4, 09:36, 09:265 (M) |
| Q2 | Option R for the jit build? | **Yes, in its registered words, with the whole interval.** The status says "jit TS by option R", never "parity" | The text says "if the owner ever takes option R" (M: DL:6099). "Gate interpretation" is on the list of things the orchestrator decides (M: MEM) |
| Q3 | Buy or rent a bare-metal EPYC 7763 gate host? | **No purchase now** | Money; an owner action by 10Q:158 (M) |
| Q4 | Is the tag of each merged car a "phase tag" for MODES-CHECK? | **Yes; MODES-CHECK runs at each** | The wording of a user rule; the orchestrator may not narrow it |

---

## 4. STOP / KEEP / START

| STOP | KEEP | START |
|---|---|---|
| One set a month; "a set merges whole"; "no third read" | **Every user rule** (MEM): secrets and public-repo rules; GitHub CI is the gate; Codex adversarial review for code (a Claude reviewer for JIT code); VMs for heavy work, Mac for light work, at most 2 compiling agents; only the orchestrator runs azbox; a timed run alone on its VM; model tiers; append-only DL; no force-push, no push to main; fuzz at a cycle end; MODES-CHECK; DEPS-BUMP each 14 days; research into the repo; no SendMessage to workflow agents | The speed train: car 1 (P), car 2 (C', T'), car 3 (K set) |
| The price floor x1.015, the PICK rows, a model line or a cause read as a gate for a build | "All lines are fixed before the data. A head is read once" (rule 96) | AB-STD-1: confirm stage, fallback order, per-session guard values, seam rules, clause as a script job |
| The clause read by agents (35 agents, 7.5 M) | A time A/B on ep9-x64 before each speed merge; the decision cell, M1-M6, KILL, VOID; 14 guard cells at 1.010 | A gate read after each merge; the exit read of record; the revert line |
| The row family of a read (9 rows, 170 k characters); rows above 1,500 B; row check loops | The gate line as written for the jitless build; "MARGINAL (no gate host)" | Option R (registered words); DEBT-5b with its date and floors |
| Plan v22 and each later month plan; the long month report; the owner option paper with the default K | The null ledger; rule 13 (Ir cap); the 64-byte handler alignment; M, D, G marks; values printed by scripts | One board, one operating sheet, row form v2 with a lint, 7-day cycles |
| The rows that hold lanes: V12-D3, V12-D14, the tree freeze | The routes table as the backlog (266 open; M: r1 §6.4) | The lanes: T1 design + infra, RT, AOT now; M4-CORE and SPEC from 12-06 |
| ep9-arm64 idle beside a timed x64 job (after BESIDE-AA PASS) | The strict host ep9-x64 | VM queue files, the runner, VM check jobs, the compile lease |
| An 18 KB row before a 60 s smoke | Crash files stay sealed (rule 41) | The exit-tail prep now (§5.5) |

---

## 5. The 14 days, 2026-11-30 to 2026-12-14 (clock +0800; every date after today is G)

### 5.1 Lanes by date

```
 date      11-30 Mon eve   12-01 Tue         12-02 Wed         12-03 Thu        12-04 Fri      12-05 Sat       12-06 Sun        12-07 Mon      ║ 12-08 Tue      12-10 Thu        12-14 Mon
 fixed     accept (T0)                                                          fz link gate                   usage reset      cycle 1 end    ║ DEPS-BUMP-3    DEBT-5b read     cycle 2 end
                                                                                K1 24:00                       00:00; w62       review 1       ║ dispatch       24:00            review 2
                                                                                                               by 13:45         24:00          ║
 ───────── ─────────────── ───────────────── ───────────────── ──────────────── ────────────── ─────────────── ──────────────── ───────────────╫────────────────────────────────────────────
 L1 SPEED  car 1 build     car 1 READ ─►     car 2 READ ─►     confirm stage    car 3 build    car 3 READ ─►   merge, tag       next car, or   ║ NL-2 build if the T1 ADR holds; JUMP-INVERT
           (fresh head +   MERGE ─► tag      MERGE ─► tag      or 1 slip day    (K set, JIT-   MERGE ─► tag    m17-p2           debt levers    ║ after the bump merge; 1 GATE role stays
           MH_P); car 2    m17-p0            m17-p1            car 3 designs    LEAN-V2, THP                                                   ║
           build (C', T')                                      checked          probe patch)
 L2 GATE   section 27;     GR-1 ─► t on      GR-2 ─► lines     exit read of record + TAIL if a line holds      GR-3 ─► lines    tail, or       ║ a gate read after each merge ─► DEBT-5b row
 + EXIT    tools; fuzz     ep9-x64           A and R are read                                                  A and R          next car       ║ ─► tail and tag m2-exit only by the engine line
           exit-tail prep: fuzz worker line ─ fz-arm64 link ─ Mac unit form ─ win-x64 cells ─ m2-exit dry run on the HOST-TIE files ─ root-cause ADR (by 12-09)
 L3 T1     -               ADR (fable): frame form, IC + feedback address (NL-2), stack maps, OSR entry ─► check = MODES-CHECK ─► accept 12-03
                                             infra behind `jit`: masm, code memory, stack maps, `ep9_baseline` stub runner (no JS) ──────────►║ T1 JS code at the engine line, or 12-11 by debt
 L5 RT     -               design (fable)    `ep9_rt` skeleton: event loop, ESM + CJS resolver (2 impl after car 1 merges) ───────────────────►║ first `node:*` set; `ep9 -e 0` measure
 L6 AOT    A1H-JOIN + TEST-SPLIT merge (action 4) ─► A1h items 4-6 (1 impl) ──────────────────────────────────────────────────────────────────►║ A1 design: code cache, snapshot, `ep9c build --bytecode`
 L4 M4C    -               scout (sonnet)                                                                      1 impl: snapshot serializer, debugger hooks, lazy compile ─────────────────►
 L7 SPEC   -               -                                                                                   route sort (sonnet) ─► M3 tail in batches of about 10 routes (from 12-08) ─►
 L0 OPS    section 27, R30, the board; the status each day (10 lines) ─ MODES-CHECK at each tag ─ cycle report 12-07 ─ the bump 12-08 ─ cycle report 12-14
```

Time of one car from READY to its gate read: about 9 h (G: CI 2.7 h, sessions 3.2 h, merge and tag 0.5 h, gate read 1.5 h, slack 1 h). SET-16 took 21 h 43 min to its end row (M).

### 5.2 The VMs

| When | ep9-x64 (32 cores, EPYC 9V45) | ep9-arm64 (16 cores) |
|---|---|---|
| 11-30 night | M16-FUZZ-H health run, 8 h, counted false (the month-16 end; user rule) | fz-arm64: link build + 60 s smoke; on PASS the arm64 Fuzzilli lane joins the health run; then the kit R4 self-test suites |
| 12-01 | timed, alone: car 1 sessions 1-2 (about 2.6-3.2 h); GR-1 (1.4 box-h; M: TIE, 0.71 + 0.69); BESIDE-AA once | idle beside the timed x64 jobs until BESIDE-AA reads PASS; VM check jobs in the other hours |
| 12-02 to 12-06 | timed, alone: car 2, confirm stage on a trigger, GR-2, car 3, GR-3, the exit read if a line holds. Untimed, packed to 32 cores in every other hour: VM check jobs, test262 + GC shards, cachegrind (TD-5c as information), Ir | VM check jobs of the lanes all day; aarch64 tests of T1 infra and RT; kit suites |
| 12-07 night, 12-14 night | the health fuzz of the cycle, 8 h | the same |
| at a frozen candidate | the exit read first; then the counted batch: 512 CPU-h, 16.0 h with 32 children (D: CALC 6) | the same campaign, counted false (M: plan-v21.md:773) |

Rules: a timed job that is READY starts within 1 h. No fuzz beside a timed job on the same VM. `azbox get` before `azbox stop`; a VM with an empty queue is stopped (M: MEM azure). Timed work is about 4-6 h of 24 on ep9-x64 (D: sessions of §5.1); the rest is for the lanes.

### 5.3 Workflows, models, and the 2 compile slots (every `agent()` call sets its model; at most 9 agents per workflow)

| Workflow | Agents (model) | Mac compile slot | Output |
|---|---|---|---|
| P-PILOT (car 1) | 1 impl + 1 checker (opus) | slot 1 on 11-30 night | the fresh read head (arms 0, P, 0'), MH_P, the ticket |
| S-PRIME (car 2) | 2 impl + 1 checker (opus) | slot 2 on 11-30 night; both slots by turns on 12-01 | C' with the stack test, T', the 0-box checks (R-C, ic-stats counts on raytrace, release-profile tests) |
| TOOLS | 3 impl + 1 checker (opus) | none (scripts and CI text) | kit R4 (confirm stage, per-session guard print, arms from the ticket), ticket and verdict printers, row lint, clause job, R-C job, queue files, the runner, the VM check job |
| K-SET (car 3) | 1 design (fable) for MEGA-LEAN and NL-1; 2 impl + 1 checker (opus) | 1 slot from 12-02 | K set members, JIT-LEAN-V2, the huge-page probe patch |
| T1-DESIGN | 1 architect (fable), 2 researchers (opus; the local V8, JSC, SpiderMonkey clones), 1 adversarial checker (opus) | none | the T1 ADR with the NL-2 address form; due 12-03 |
| T1-INFRA (after car 1 merges) | 2 impl (opus); 2 Claude reviewers + 1 verifier (opus) for JIT-memory code | the lease by turns with RT; else VM check jobs | masm, code memory, stack maps, `ep9_baseline` stub runner |
| RT | 1 architect (fable); 2 impl + 1 checker (opus) after car 1 merges | VM check jobs | `ep9_rt` skeleton |
| AOT | 1 impl + 1 checker (opus) | VM check jobs | A1H-JOIN follow-up, A1h items 4-6 |
| M4-CORE, SPEC (from 12-06) | 1 scout (sonnet) + 1 impl (opus); 1 route sort (sonnet) + 1-2 impl (opus) | VM check jobs | M4 CORE items; M3 tail routes |
| EXIT-PREP | 1 kit role (opus), 1 lookup (sonnet), 1 ADR writer (opus) | none | §5.5 |
| RECORDS | 1 writer (sonnet for lists, opus for a gate or verdict row), 1 checker (opus), 1 round | none | section 27, v2 rows, R30, the cycle report |
| MODES-CHECK | checker + verifier (opus) | none | a verdict at each phase tag; w62 by 12-06 13:45 |
| DEPS-BUMP-3 (12-08) | impl + checker (opus) | 1 slot by lease | the bump branch, test262 diff, Ir diff |

**The compile lease.** One lease file names the 2 agents that may run cargo on the Mac (user rule: at most 2 compiling agents; `CARGO_BUILD_JOBS=4`; light checks only). L1 has the first call on both slots. Every other implementer sends a VM check job (a pushed sha, the crates, a test filter) and reads its result file. GitHub side CI runs once per PR head at READY; at most 2 full CI runs are in flight, L1 and L2 first. Code review: one Codex adversarial round per code PR in the background; then only fixes of kind (a) and (b).

### 5.4 Token budget and the pause order (G)

Budget per day: L1 3.5 M, L2 + tools 1.5 M, L3 2.5 M, L5 2.0 M, L6 1.0 M, L4 1.0 M, L7 1.0 M, L0 1.5 M = 14.0 M (history: 15.2-16.8 M a day). The weekly limit is not a known number here; a meter per lane is read each day. Before the reset of 12-06 00:00 the lanes start in steps (design and scout on day 1; coders after car 1 merges). If the meter shows a stop ahead, lanes pause in this order: L7, L4, L5, L6, L3. L1 and L2 never pause.

### 5.5 The exit-tail prep (lane L2, starts on day 1)

| # | Item | Why now |
|---|---|---|
| 1 | The Fuzzilli worker line (12 children ran under JOBS=24) | the counted batch takes 42.7 h in place of 16.0 h (D on M) |
| 2 | fz-arm64 link (gate date 2026-12-04) | the arm64 lane of every fuzz run |
| 3 | The Mac units of the exit under the Mac light rule: confirm the form and the minutes | the only timed Mac job; not read by me (§10) |
| 4 | The win-x64 cells (the 09:66 form) | NO AGREEMENT at the last read (M: r4 §3.1) |
| 5 | A dry run of `cargo xtask m2-exit` on the HOST-TIE files | finds tool gaps before a line holds |
| 6 | The root-cause ADR of the x86 TS gap | DEBT-5b needs it before 12-10 (§6.3) |

---

## 6. The gate: what ends M2, and how it is read

### 6.1 The flow

```
 a merged speed head with a tag ─► GR-n: 2 Path B sessions on ep9-x64 (31 rounds each, each with its own VM start, both builds); read once per head
   │
   ├─ LINE A (as written)   all 16 intervals on the pass side (items 1, 2, 3, 6 x 2 builds x 2 sessions)
   ├─ LINE R (D-4)          the 8 jitless intervals on the pass side (TS jitless low ends >= 1.000, as written)
   │                        + the jit intervals of items 1, 2, 6 on the pass side
   │                        + TS: the whole interval of t(jit) / t(jitless) <= 1.030 in both sessions
   │
   ├─ no line holds ─► the cells are printed; the next car goes on. A revert line is read (D-3)
   └─ A or R holds  ─► the head is the EXIT CANDIDATE: no switch-path merge
                        ─► EXIT READ OF RECORD at once: 2 more sessions, the same line, never run again
                             ├─ it holds ─► THE ENGINE LINE HOLDS ─► T1 JS code may start on lane branches (D-6) ─► the TAIL ─► tag `m2-exit`
                             └─ it does not ─► no candidate; the freeze ends; the next car goes on

 the TAIL (in parallel, about 1-1.5 days, G): counted fuzz 512 CPU-h on ep9-x64 (16.0 h; arm64 counted false) ‖ the Mac exit window on the candidate
                                              ‖ the win-x64 cells ‖ the exit-inputs CI (items 4, 5, 7, 9) ─► `cargo xtask m2-exit` ─► the M2 report ─► tag `m2-exit`
 2026-12-10 24:00 and no engine line ─► DEBT-5b is read (§6.3)
```

### 6.2 The lines of the M2 exit

| # | Line | Form | Change against today |
|---|---|---|---|
| 1 | linux-x64 items 1, 2, 6, both builds; the memory caps | as written (V13-D37: both session intervals on the pass side) | none, but it must hold in GR-n and in the exit read |
| 2 | linux-x64 item 3, **jitless build** | **as written**: TS >= 1.0x `node --jitless`, wall time, low ends | none, but 2 reads |
| 3 | linux-x64 item 10 and the jit-build reading of item 3, TS | option R (D-4), after line 2 holds | **R adopted** (Q2) |
| 4 | macOS arm64 cells in a valid window on the candidate; Windows x64 within 10% | as written | none |
| 5 | items 4, 5, 7, 9; item 8: Fuzzilli 500 counted CPU-h on the candidate (the batch is 512 CPU-h on ep9-x64), 0 unique crashes | as written (P21 §8.3) | none |
| - | the words of lines 1-3 | "MARGINAL (no gate host): AGREE above"; for the jit TS cell "by option R: profiling cost within 3% of the jitless build" | none; never "parity" for a cell that is below |

Not taken (with the reason): a waiver or a move of the cell to M5 as an **exit** (it would be a false parity claim; debt keeps M2 OPEN). The CPU-time form (users see wall time; it does not pass on this host either: TIE:286, :316). GC-4 (weaker on the jitless cell). A tuned or median form of R. The "marginal, run again with 2x rounds, the median decides" part of 10Q:154 for host cells (the V13-D37 form is the stricter one, and it stays). A pooled read of SET-15 and SET-16 (a choice after data on old reads).

### 6.3 DEBT-5b (registered in section 27 before any new session; it fires only by its date)

```
 read       2026-12-10 24:00, on the newest gate read of the newest merged speed head, only if the engine line does not hold
 fires if   F1  1 or more speed heads merged after HOST-TIE, and every arm with the word MERGE is merged
            F2  TS jitless: both session medians >= 0.980.   TS jit: both session medians >= 0.950
            F3  items 1, 2, 6 and the memory caps AGREE above in both builds
            F4  the Mac cells PASS at their newest valid window
            F5  the root-cause ADR is merged (the named-load load chain 4 against 1; the profiling cost of the jit build; node helper
                threads in wall time; the CPU model spread; no cycle profile on Zen 5 because ep9-x64 has no vPMU)
 effect     one dated exception to 09:265: T1 code that runs JS, S2b, RX2 and A3 may start
 status     "M2 OPEN: x86 TS <the cells> on EPYC 9V45; M5 work started under DEBT-5b".  Never PASS, never "exit"; no tag `m2-exit`; M3 does not close
 the debt   each open cell in its line-R form (jitless TS low ends >= 1.000; jit TS interval of t(jit)/t(jitless) <= 1.030),
            read at each gate read; 1 GATE role stays on it; due at M5 exit, read with the JIT tiers off (the 09 §5.3 form)
 no fire    the hard gate holds; L1 goes on; review 2 decides (§9.2)
 owner      can strike it before 2026-12-10 24:00 with one word, and can end it at any later time
```

Today the floors are not met: the jitless median of session 1 is 0.977 (D: CALC 7). After car 1 at t 0.66 the medians are 1.000 / 1.008 (jitless) and 0.975 / 0.999 (jit) (D on G). So the debt cannot stand in for a merge.

### 6.4 The odds (all G; the pass exit and the debt start are counted apart)

| Event | Chance | Basis |
|---|---|---|
| A speed merge on the line by 12-02 24:00 | about 85% | P read clean once; the confirm stage; a new form on day 1 |
| The jitless TS cell holds as written in a gate read by 12-06 | about 70% | §2.3 at t of 0.8 or more after car 2, or car 3 |
| The engine line (A or R; gate read + exit read) by 12-10 | about 30-40% | the R cell has about 1.4-1.6 pt of room: 58-66% for one read, 34-44% for two (D on G: CALC 5); line A about 10% |
| T1 code that runs JS started by 12-11 (engine line, or DEBT-5b) | about 85-90% | a merge + the floors |
| Tag `m2-exit` by 12-14 | about 25-35% | the engine line by 12-12 + the tail |

My engine-line chance is lower than J §3.4 (45-55%), because the exit read of record squares the pass chance of the R cell.

---

## 7. The first 10 actions, in order (actions 1-4 can start today)

| # | When | Action | Owner (model) |
|---|---|---|---|
| 1 | 11-30 evening | **Accept.** Write DL section 27: 12 rows in form v2 (D-1 to D-12, with the HOST-TIE information row and the month-16 end inside D-1 and D-9). The rows say that the HOST-TIE and SET-16 data were seen. Push them before any new timed session. The plan PR for D-5 and the docs PR for D-4 go with their rows | the orchestrator decides and pushes; workflow RECORDS: 1 writer + 1 checker (opus), 1 round |
| 2 | 11-30 evening | **Car 1 build.** A fresh read head on the line: arms 0, P, 0' (CHARCODE, TO-BOOL and arm S removed) and the merge head MH_P. Run the clause job and the R-C job; start side CI on both heads; print the ticket (F1b lines, the confirm stage, MEMREAD and peak RSS as report lines) | workflow P-PILOT: 1 impl + 1 checker (opus); compile slot 1 |
| 3 | 11-30 night | **The VMs.** ep9-x64: M16-FUZZ-H, 8 h, counted false, one v2 row first. ep9-arm64: fix F6 **in the job script** (it is a `sealed/` handling gap), 1 check of the script diff, then the link build and the 60 s smoke by one v2 row; the 18 KB draft is not committed | the orchestrator (azbox); 1 fixer + 1 checker (opus) |
| 4 | 11-30 evening | **The base merges.** If both side CI runs (46384413211, 46384419266; M: OL -1948) are green by 22:00, merge A1H-JOIN (8d5b7fd9), then TEST-SPLIT (7f93cb72), and cut the car 1 base from that head. If not, cut the base at the present head; the 2 merges go into the window after GR-1, at 12-02 12:00 at the latest | the orchestrator |
| 5 | 11-30 evening to 12-01 | **Tools** (scripts and CI text only): kit R4 with the confirm stage and the per-session guard print (self-tests and mutants on ep9-arm64 before session 1), ticket and verdict printers, the row lint, the queue files. If kit R4 is not checked when car 1 is READY, car 1 runs on kit R3 and its ticket names the 93-pair form of the kit as the confirm form | workflow TOOLS: 3 impl + 1 checker (opus) |
| 6 | 11-30 night to 12-01 | **Car 2 build.** C' (the host test first; the seam only when the callee is `charCodeAt`; with the stack test) and T' (the cell test in the cold body; the hot handler bytes stay the base bytes), stacked on MH_P. 0-box checks: R-C, the ic-stats counts on raytrace in both builds, truth-table tests, the release-profile run. Car 2 does not wait for T' | workflow S-PRIME: 2 impl + 1 checker (opus); compile slot 2 |
| 7 | 12-01 morning | **Open the design steps** (no compile): the T1 ADR with the NL-2 address form; the RT skeleton design; the MEGA-LEAN and NL-1 designs; the M4-CORE scout; the exit-tail prep items 1-6 | T1-DESIGN and RT architects (fable); K-SET designer (fable); scouts (sonnet); EXIT-PREP (opus, sonnet) |
| 8 | 12-01 | **Car 1 read.** Ticket push ─► 2 sessions ─► the verdict row. On MERGE: merge, tag `m17-p0`, tag CI and MODES-CHECK in the background, then **GR-1** the same day. It gives t on ep9-x64 for the first time. Then BESIDE-AA once. Then the coders of T1-INFRA, RT and AOT start | the orchestrator; the scripts; 1 reader check (opus) |
| 9 | 12-02 to 12-03 | **Car 2 read** (arms 0, S' = C' + T', C', T', 0'; fallback order S', C'; T' alone is a report arm) ─► merge the first arm with MERGE ─► tag `m17-p1` ─► **GR-2**. Lines A and R are read. If a line holds: the exit read at once, then §6.1. R30 (this redesign round) goes into `docs/research/` with clean paths | the orchestrator; RECORDS for R30 (1 writer opus, 1 checker sonnet) |
| 10 | 12-03 to 12-07 | **Car 3** (K set + JIT-LEAN-V2; the huge-page probe as 1 session with its kill line: TS A/B above 0.990, or a G7 memory cap fails ─► drop) ─► GR-3. On 12-04 24:00 read K1. On 12-06 w62 by 13:45. On 12-07 the health fuzz of the cycle and review 1 at 24:00 | lane roles (opus); MODES-CHECK (opus); the orchestrator |

---

## 8. The running items

| Item | State (M: OL M6-ORCH-1941 to -1948) | Keep, change or stop |
|---|---|---|
| **HOST-TIE session 2** | done; both sessions VALID; base cells READY | **Keep, and close.** One information row (v2) and a clean copy of the compare text in `docs/measurements/` (no scratch paths, no host names). Its cells are the base of t, of the revert line and of every later move. No more HOST-TIE session |
| **The fz-arm64 gate** (FUZZ-AARCH64-LINK, 2026-12-04) | row M16-P1-FZLINK drafted (18,092 B), held at check finding F6 | **Change.** No third check round of the row. F6 is fixed in the job script and checked there. The record is one v2 row. The job runs tonight. The gate date holds |
| **A1H-JOIN** | merge 8d5b7fd9 pushed; side CI runs | **Keep; merge by the rule of action 4.** No more re-due. It changes `Cargo.lock` (1 line; M: J Appendix A), so it merges outside an open read. Then A1h items 4-6 start |
| **TEST-SPLIT** | 7f93cb72 pushed (2 test files); side CI runs | **Keep; merge with A1H-JOIN** |
| **DEPS-BUMP-3** | due 2026-12-08, not before (M: plan-v21.md:37) | **Keep the date.** Dispatch on 12-08 on a side branch, oxc first. It merges by its own rule (test262 diff, Ir diff under rule 13) in a merge window, with a gate read after it and the revert line. If a candidate is frozen, it waits for the exit tag. JUMP-INVERT comes after its merge |
| **The month-16 end** | the SET-16 end row is public (7a1b72cc); LEVER-23 NOT RUN | **Change.** Month 16 ends with the accept. One end row (v2). No long month report: the cycle report of 12-07 covers it. M16-FUZZ-H runs tonight |
| MEGA-LEAN design start | waits for this file | **Start** on 12-01 in car 3. TD-5c is an untimed information job; it does not gate the build |
| R30 | not written | **Change.** R30 = this redesign round (r1-r4, d1-d3, the judge, this file) with its scripts as artifacts and one index row (user rule) |
| Plan v22 | not written | **Stop.** The board, the operating sheet and section 27 take its place |
| BESIDE-AA | open route | **Keep; run once on 12-01** (D-8) |
| MODES-CHECK w62 | by 2026-12-06 13:45 | **Keep**; it also runs at each car tag (D-12). The check of the T1 ADR is a MODES-CHECK input |
| SWEEP-LEAN x86 line | NOT READ 3 times | **Stop** for M2 |

---

## 9. Success measures, and the kill rule of this redesign

### 9.1 Measures

| By | Measure | Was (M) | Target |
|---|---|---|---|
| 11-30 24:00 | Section 27 public before any new timed session | - | 12 rows, each at most 1,500 B |
| 12-01 24:00 | Car 1 verdict; GR-1 read; t on ep9-x64 printed | 0 gate reads of a merged head on ep9-x64 | at most 3 rows, 12 agents, 3 M tokens for the read (aim: 8 agents, 2 M) |
| 12-02 24:00 | Speed merges on the line | 0 since 11-26 | 1 or more |
| 12-03 24:00 | The T1 ADR is accepted | no T1 design | 1 ADR with the NL-2 address form |
| 12-04 24:00 | A/B product merged on TS jitless; gate reads | x1.000; 0 | x1.05 or more; 2 reads |
| 12-05 | `ep9_baseline` runs a hand-written stub in CI on x64 and arm64; `ep9_rt` has a merged commit | none | 2 lanes with merged code |
| 12-06 13:45 | MODES-CHECK w62 | due | done, with a verdict |
| 12-07 24:00 | Records + plans share of the cycle tokens | 60% + 9% in month 16 | at most 20% |
| 12-07 24:00 | DL growth; engine share of added bytes | 1.07 MB since `m13-p1`; 0% | at most 150 KB; 50% or more |
| 12-07 24:00 | Lanes with a merged PR | 1 | 4 or more |
| each read | Wall from READY to the gate read; wait of a READY timed job | 21 h 43 min to the end row; not measured | at most 9 h; at most 1 h |
| 12-10 24:00 | The engine line holds, or the DEBT-5b row is written | M2 open 24.6 days with no date | one of the two; T1 JS code by 12-11 |
| 12-14 | Tag `m2-exit` (only if the engine line held) or the T1 translator in work under debt; RT runs a 3-module ESM graph | none | as named |

### 9.2 The kill rule

```
 K1  2026-12-04 24:00   no speed merge is on the line
        ─► the read form failed again. No new read form and no new lane item. L1 goes on, one car at a time, with script records only.
           2 agents (opus) write a 1-page cause note in 4 h. The status tells the owner in line 1. DEBT-5b cannot fire (F1 fails).

 REVIEW 1  2026-12-07 24:00 (1 page, printed from the board and the reads).  The redesign is KILLED if one of these holds:
        (a) no speed merge is on the line   (b) records + plans took more than 30% of the cycle tokens   (c) fewer than 3 lanes have a merged PR
        ─► as K1. The gate lines of §6 do not move: they are gate lines, not process lines.

 REVIEW 2  2026-12-14.  The redesign is KILLED if the engine line does not hold and DEBT-5b did not fire.
        ─► the engine is short on this host by more than the levers in hand. The hard gate holds. The 2 paths left are NL-2
           (a product call on the handler ABI, with the T1 design) and the gate host (owner item Q3). The status says so in line 1.

 AT ANY HOUR   the revert line of D-3 fires; or the line is red in CI for more than 6 h; or a record is found wrong in a way that changed a merge word
        ─► the train stops; the last merge is reverted by a revert commit (no force-push); the 2 clause readers are read by agents for the next 2 cars.
 AT ANY HOUR   a second change of a gate line is proposed before M5 exit ─► not without the owner's own words (D-12).
```

---

## 10. Limits, and not verified

1. **t on ep9-x64 is not read** (M: TIE:408-409). Every cell "after a car" in §2.3 is D on G. GR-1 gives the first value.
2. **The gains of C', T', the K set, JIT-LEAN-V2 and the huge-page probe are G.** Only S, P and S / P are measured. The member split of S / P (0.64 to CHARCODE in ln) comes from the price model, and that model read low by 1.4-2.4 in ln (D: r3 §2.1).
3. **The session move of the gate cells rests on 1 pair of sessions** (M: TIE). The odds of §6.4 depend on it.
   **Car 2 is a thin car:** est. A/B 0.983 (C' + T') or 0.987 (C' alone) against the M1 line 0.990 (D on G: 1 / (1.0157 / 1.0026 x 1.0044), 1 / (1.0157 / 1.0026)). If it misses M1, its members ride with car 3 (D-1).
4. **The jump rate behind "22%" rests on 1 event in 28 cell-reads** (range 6-73%; D: r2 §3.4). The cause of the raytrace jit jump is not known.
5. **CALC 8 uses the A/A residuals of 4 ep9-x64 sessions.** A lever arm can be noisier than an A/A arm (r2 §3.6).
6. **Not read by me:** the cut row text of the CTOR-FIT leave rule; the Mac unit form of the exit under the Mac light rule; rules 1-125 one by one (the operating sheet must list each as kept, changed or retired); `docs/plan/13-execution-modes.md` in full; whether the release binary holds a commit stamp (D-7 then uses the R-C handler diff as the proof). Not read by rule: `out-1/`, `out-2/`, `pooled.mjs`, any key, sealed, plain, triage or crash dir.
7. **The 12 rows of section 27 are not drafted here.** The row texts of D-4 and D-5 must quote DL:6099 and 09:262-267 from the files, not from this file.
8. **The token shares** come from keyword classifiers (plus or minus 10 pt, G); the totals are low bounds.
9. **Every date after 2026-11-30 is G.** The largest schedule risk is the tools of day 0-1 (action 5 has the fallback).

---

## Appendix A. CALC: the scripts and their output (python3 -I, stdlib, from stdin)

Script 1 (blocks 1-7): inputs TIE:29, :85, :363; RD1:43, :45, :116-119; the model terms x1.011214 (CHARCODE) and x1.006341 (TO-BOOL) of r3 §2.1; the stack test 0.26 pt (plan-v21.md:825); the K set x1.0146 and JIT-LEAN-V2 x1.0018 (r3 §3); the 2-session pass chances of the d1 calc block 5.

```python
from math import log, exp
tie = {"jit": ((0.951,0.942,0.962),(0.975,0.972,0.978)), "jitless": ((0.977,0.968,0.986),(0.985,0.980,0.990))}
P  = {"jit": 1/0.9632, "jitless": 1/0.9651}; S = {"jit": 1/0.9391, "jitless": 1/0.9417}; SP = {"jit": 1/0.9763, "jitless": 1/0.9759}
wc = log(1.011214)/(log(1.011214)+log(1.006341))            # CHARCODE share of the S/P model term in ln (G)
cars = {}
for b in ("jit","jitless"):
    c1 = P[b]; cst = exp(wc*log(SP[b]))/1.0026; tp = exp(0.5*(1-wc)*log(SP[b])); k = 1.0146*(1.0018 if b=="jit" else 1.0)
    cars[b] = [("today",1.0),("car 1 P",c1),("+ C' with stack test",c1*cst),("+ T'",c1*cst*tp),("+ K set",c1*cst*tp*k),("S as read",S[b])]
for i in range(6):
    for b in ("jit","jitless"):
        name,g = cars[b][i]
        print(name, b, "x%.4f" % g, " | ".join("%.3f/%.3f (%.3f/%.3f)" % tuple(x*exp(t*log(g)) for x in (tie[b][0][1],tie[b][1][1],tie[b][0][0],tie[b][1][0])) for t in (0.66,0.80,1.00)))
for b in ("jit","jitless"): print("need", b, " / ".join("x%.3f" % exp(log(1/tie[b][0][1])/t) for t in (0.66,0.80,1.00)))
r = ((0.975,0.967,0.982),(0.989,0.986,0.997))
for i in (1,3,4):
    sh = cars["jitless"][i][1]/cars["jit"][i][1]; print("R after", cars["jit"][i][0], ", ".join("%.3f [%.3f-%.3f]" % (sh/m, sh/hi, sh/lo) for m,lo,hi in r))
for lab,row in (("jitless true 1.010/1.020/1.030",(46.1,94.8,99.9)),("R cell room 1.0/2.0/3.0 pt",(42.4,82.4,97.6))): print(lab, row, tuple(round(p*p/100,1) for p in row))
print("parity:", 2.3*2.3/100, 8.2*8.2/100, "; batch h:", 512/32, 512/12)
```

```
1. need (1 / low end): jit x1.0616 / x1.0288; jitless x1.0331 / x1.0204.  gains: P x1.0382 / x1.0362; S x1.0648 / x1.0619; S/P x1.0243 / x1.0247; CHARCODE share 0.64
2. gain stack; low ends s1/s2 (medians s1/s2) at t 0.66 | 0.80 | 1.00
   today                  jit     x1.0000 | 0.942/0.972 (0.951/0.975)
   today                  jitless x1.0000 | 0.968/0.980 (0.977/0.985)
   car 1 P (M)            jit     x1.0382 | 0.966/0.996 (0.975/0.999) | 0.971/1.002 (0.980/1.005) | 0.978/1.009 (0.987/1.012)
   car 1 P (M)            jitless x1.0362 | 0.991/1.003 (1.000/1.008) | 0.996/1.008 (1.005/1.013) | 1.003/1.015 (1.012/1.021)
   + C' with stack test   jit     x1.0515 | 0.974/1.005 (0.983/1.008) | 0.981/1.012 (0.990/1.015) | 0.991/1.022 (1.000/1.025)
   + C' with stack test   jitless x1.0497 | 0.999/1.012 (1.009/1.017) | 1.006/1.019 (1.016/1.024) | 1.016/1.029 (1.026/1.034)
   + T'                   jit     x1.0561 | 0.977/1.008 (0.986/1.011) | 0.984/1.015 (0.993/1.018) | 0.995/1.026 (1.004/1.030)
   + T'                   jitless x1.0543 | 1.002/1.015 (1.012/1.020) | 1.010/1.022 (1.019/1.028) | 1.021/1.033 (1.030/1.039)
   + K set, JIT-LEAN-V2   jit     x1.0734 | 0.987/1.019 (0.997/1.022) | 0.997/1.029 (1.006/1.032) | 1.011/1.043 (1.021/1.047)
   + K set                jitless x1.0697 | 1.012/1.025 (1.021/1.030) | 1.022/1.034 (1.031/1.040) | 1.035/1.048 (1.045/1.054)
   S as read (M)          jit     x1.0648 | 0.982/1.013 (0.991/1.016) | 0.991/1.022 (1.000/1.025) | 1.003/1.035 (1.013/1.038)
   S as read (M)          jitless x1.0619 | 1.007/1.020 (1.017/1.025) | 1.016/1.028 (1.025/1.033) | 1.028/1.041 (1.037/1.046)
3. A/B gain that the worst low end needs for 1.000 at t 0.66 / 0.80 / 1.00: jit x1.095 / x1.078 / x1.062; jitless x1.051 / x1.041 / x1.033
4. R cell t(jit)/t(jitless): 1.026 [1.018-1.034], 1.011 [1.003-1.014]; line: whole interval <= 1.030
   after car 1: 1.024 [1.016-1.032], 1.009 [1.001-1.012];  after + T': 1.024 [1.017-1.032], 1.009 [1.001-1.013];  after + K set: 1.022 [1.015-1.031], 1.008 [1.000-1.011]
5. 2 passes in 2 reads (p x p): jitless cell, true 1.010 / 1.020 / 1.030: one read 46.1 / 94.8 / 99.9%; two reads 21.3 / 89.9 / 99.8%
   R cell, room 1.0 / 2.0 / 3.0 pt: one read 42.4 / 82.4 / 97.6%; two reads 18.0 / 67.9 / 95.3%.  False pass at exact parity: jitless 2.3% -> 0.05%; R cell 8.2% -> 0.67%
6. counted fuzz batch on ep9-x64: 16.0 h at 32 children, 42.7 h at 12
7. DEBT-5b floors today: jitless medians 0.977 / 0.985 against 0.980 (session 1 is below); jit medians 0.951 / 0.975 against 0.950.  After car 1 at t 0.66: 1.000 / 1.008 and 0.975 / 0.999
```

Script 2 (block 8): the r2 appendix method with no change of its parse, its residual bootstrap or its seeds (11, 14): the null ledger by `git show origin/m2/m16:docs/measurements/ab-null-ledger.tsv` and `null-ledger-read-1.tsv`; 124 cells; tau 0.0011; ranks R 20 of 62, R 46 of 124, interval ranks 23 and 51. New: confirm rule B = a STRONG or WEAK cell at 62 pairs starts 2 more sessions; the arm stops if the cell is STRONG or WEAK at 124 pairs. Confirm rule A = the r2 option M-1 (STRONG only).

```
8. % of reads with a guard stop:                 F1b (STRONG at 62) | confirm A | confirm B (taken)
   no true cost, A/A noise only                          0.1 |   0.0 |   0.0
   no true cost, a jump of 1.34% per read, p 1/28       21.9 |   1.2 |   1.2
   no true cost, the same jump, p 0.183                 72.3 |  13.8 |  14.1
   t0-branchy jitless, true cost +1.0% / +1.5% / +2.0%  40.7 / 85.7 / 98.4 | 34.7 / 85.3 / 98.4 | 43.7 / 94.3 / 99.7
   raytrace jit, true cost +1.0% / +1.5% / +2.0%        38.3 / 100 / 100   | 24.3 / 100 / 100   | 24.3 / 100 / 100
   deltablue jit, true cost +1.0% / +1.5% / +2.0%       55.3 / 100 / 100   | 43.3 / 100 / 100   | 43.3 / 100 / 100
```

## Appendix B. The checks that I ran

```
git rev-parse origin/m2/m16                                   -> 7a1b72cc8ea55d3a679bd44641ec4e9ca485fcd8
git show origin/m2/m16:docs/decisions-log.md | sed -n 6099p   -> M11-PRE-OPTION-R: "... item 10 on linux-x64 reads the same-round bound t(jit)/t(jitless) <= 1.03 on both boxes
                                                                 (TS, the Path B rounds), and it is read only after the jitless cell passes item 3 as written." ...
                                                                 "only if the owner takes option R by a later DL row; then this text is the rule, with no word changed"
git show origin/m2/m16:docs/decisions-log.md | sed -n 6929p   -> M16-PRE-MONTH17: line (4) "the status puts k and H first"; line (5c) "restates the option paper with K";
                                                                 line (7) tau of record moves to the host value
git show origin/m2/m16:docs/plan/09-milestones.md             -> :4, :36, :37, :56, :66, :262-267, :296, :319 as quoted in this file
git show origin/m2/m16:docs/plan/10-quality.md                -> :154 (verdict rule), :157, :158 (owner action; V12-D8; V13-D37), :218 (RK1)
git show origin/m2/m16:docs/PLAN.md                           -> :8, :10, :220, :244
git show 527728ad:crates/ep9_vm/src/interp/slow/call.rs       -> :1297-1299 `if N == 1 { ... return unsafe { char_code_arm(cx, fp, pc, this, acc) }; }`;
                                                                 :1601 "this function reads the FunctionInfo and the host function again (2 loads)"; :1610 `call_property_host1_from`
RD1 lines 1-2, 7, 38-58, 60-62, 65, 74, 116-119, 196-213, 228-240  -> the decision cell, M1-M6, the 2 STRONG cells, P / 0, S / P, peak RSS (S / 0 jitless 1.0451), rule 13
TIE lines 1-417                                               -> all cells of §2.1; :404 "ep9-arm64 idle, vm alone" in the session check; :408-409 rule 101 NOT READ
OL rows M6-ORCH-1930 to -1948                                 -> the running items of §8; the newest row is -1948 (16:46 +0800)
plan-v21.md :37, :74, :114, :764-773, :825-826, :849-857      -> the fixed dates, the fuzz rules (arm64 counted false), rule 124, the 2 owner items of the set, w62
usage.tsv, rows with MODES                                    -> w57-w60: 0.24-1.10 M tokens per run
MEM files                                                     -> the owner's standing rule notes: 11 files (names left out of this copy)
                                                                 ...
                                                                 ...
```
