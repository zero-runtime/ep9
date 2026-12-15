# d2-engine: the redesign, engine and code lens (2026-11-30)

Design file 2 of the M2 redesign round (OL M6-ORCH-1944, -1946). Lens: **the engine and the code first**, then the full shape of the work.
Read only. 0 builds, 0 boxes, 0 network. One compute script: `python3 -I proj2.py` (stdlib; in the session scratchpad, folder `d2`; its print is the source of every D number in §2.2 and §4.2).

**Marks.** **M** = measured (file:line, row id or command). **D** = derived (the math is shown or printed by proj2.py). **G** = guess.

**Short names.** R1..R4 = the 4 research files `r1-history.md`, `r2-gate.md`, `r3-engine.md`, `r4-roadmap.md` in this folder. TIE = `S/m2/m16/pathb-port/tie/compare.txt` (HOST-TIE, tag `m15-p0`, ep9-x64, 2 sessions). RD1 = `S/m2/m16/kit-r3/reads/read-1.txt` (the SET-16 read). DL = `docs/decisions-log.md` at `origin/m2/m16` = 7a1b72cc (M: `git rev-parse origin/m2/m16`). OL = `S/m1m6/decisions.md`. 09 = `docs/plan/09-milestones.md`; 10Q = `docs/plan/10-quality.md`; 11D = `docs/plan/11-decisions.md`. MEM = the owner's standing rule notes (not in the repo; names and lines left out of this copy). S = the orchestrator scratch root (not in the repo). pt = 100 x a ratio difference. Gate ratio = node --jitless time / ep9 time (above 1.000 = ep9 is faster). A/B ratio = t(arm) / t(arm 0) (below 1.000 = the arm is faster). Times are +0800.

**What is held fixed (not changed here).** The owner's standing rule notes (MEM) and the CLAUDE.md files: the security and secret rules, GitHub CI is the gate, the Codex review form (a Claude reviewer for JIT code), the VMs for heavy work and the Mac for light work (at most 2 compiling agents), the model tiers, the orchestrator writes no code, only the orchestrator runs azbox, append-only DL, no force-push, no push to main, fuzz at a month end, MODES-CHECK each week, the deps bump each 14 days, research into the repo, no question to the user.

---

## 0. The redesign on one page

```
 TODAY                                              FROM 2026-12-01
 one lane: one set a month, whole or nothing        5 lanes at the same time; the gate is one lane of 5
 the gate cell on ep9-x64 is 2-6 pt below           T0 lane: S17 (4 members, 1 seam fix) ─► K17 ─► NL-2
 the x1.06 gain is read twice, merged 0 times       a set has a ladder (S, then P) and a confirm stage
 the guard cells read harness code, not ship code   seam rules R-A, R-B, R-C: a member adds no bytes to a hot path that it does not own
 T1, RT, A1, M4 items wait for the gate             T1 design + infra start now (09:37 allows it); RT and A1 start now
 no date on the gate                                DATE BOX 2026-12-07 24:00: gate not fired ─► T1 unlock by parity debt
 60% of month-16 tokens are records, 0% code        records <= 20% of tokens; a DL row <= 2 KB; numbers come from script prints
```

Five decisions (each is a DL row before any new data; §5, §6):

| # | Decision | Kind | Main risk |
|---|---|---|---|
| D-1 | **SET-17 = S17**: CTOR-FIT, SHAPE-CACHE, SRC-HASH, CHARCODE' (seam after the host test). TO-BOOL leaves the set and comes back as TO-BOOL' in K17 | engine | CHARCODE' loses a part of the gain (G) |
| D-2 | **Ladder + confirm**: the read has 2 rungs (S, then P) and a confirm stage of 2 more sessions when only STRONG guard cells stop it | read method | a true +1.0% cost passes more often (24-43% caught, was 38-55%; D, R2 §3.4) |
| D-3 | **Gate form**: jitless build as written; jit build in the registered R form (DL M11-PRE-OPTION-R, DL:6099) | gate | the jit-build claim becomes "within 3% of the jitless build" |
| D-4 | **Date box**: if the engine line has not fired by 2026-12-07 24:00, T1 starts under x86 TS parity debt; M2 stays OPEN, never PASS | plan rule 09:36, 09:265 | a JIT on a base that is 0-3% slow on one workload on one host |
| D-5 | **Lanes open now**: T1 prep, RT (M4), A1, A1h, M3 tail; the set tree freeze, the price floor, "one set a month" and V12-D3, V12-D14 end | orchestrator rows | tokens and compile slots split over 5 lanes |

---

## 1. The goal in 5 lines

1. ep9 is a production JavaScript engine in Rust for embedding and for a Node-like runtime, with full ECMAScript by test262 (M: MEM).
2. One engine has 3 modes: JIT (V8-class speed), AOT-jitless and hybrid; the AOT optimizer uses TypeScript types (M: MEM).
3. The speed order is M0 contracts, M2 interpreter parity, M5 baseline JIT T1, M7 mid tier T2, M8 = v1; the size is 285-524 PM, and M2 is 14-28 PM of it (M: 09 §2.1).
4. M2 has one open engine cell: octane-typescript (TS) wall time against `node --jitless` on linux-x64, both builds, both sessions (M: 09 exit item 3; TIE:140).
5. The project wins when v1 ships; each week of M2 moves v1 by one week, because the CORE line is serial (D: R4 §5.2).

---

## 2. The diagnosis

### 2.1 The chain

```
 (1) THE HOST MOVED            Cloudflare 9684X low ends   jit 0.983 / 0.985   jitless 0.993 / 0.996   (M, m13-p1)
                               ep9-x64 9V45 low ends       jit 0.942 / 0.972   jitless 0.968 / 0.980   (M, TIE:405)
                               the same engine code reads 1.3-4.1 pt lower on the gate host (D: low end ratios 0.958, 0.987, 0.975, 0.984;
                               m15-p0 = the m13-p1 engine code + SIMD-DISPATCH, R3 §1.2)
 (2) THE GAIN EXISTS           SET-15 0.9390, SET-16 0.9417 on TS jitless = x1.062-1.065, read twice (M, RD1:43; DL:6819)
     AND IS NOT MERGED         SET-15: the clause and the carry words. SET-16: 2 guard cells at 1.0100 and 1.0127 (M, RD1:240)
 (3) THE GUARD READ            arm S swaps 6 handler table entries for second copies and adds a hop on each 1-argument
     HARNESS CODE              host call; the merge head deletes both (M: 294e55eb ops.rs `cx_table`, slow/call.rs `call_property`)
 (4) WHOLE OR NOTHING          arm P (3 members) read x1.036-1.038 with all 14 guard medians <= 1.0031 in SET-16 (M, RD1:196-211); these 3 members
                               did not merge in months 14, 15 and 16 (M, R1 §7 L2). The SET-15 P cells are not read here
 (5) ONE LANE                  T1, RT, A1, M4 items idle; 3 of them by orchestrator rows V12-D3, V12-D14, not by PLAN (M, R4 §3.3)
 (6) RECORDS                   39% of 317 M tokens; month 16: 60% records, 0% code; DL row 1.9 KB ─► 6.6 KB (D, R1 §6)
 (7) NO DATE                   the plan exit estimate moved each month from "month 9-12" to "40% in month 16" (M, R4 §4.3)
```

### 2.2 The numbers that set the engine plan (new with HOST-TIE)

| Fact | Value | Mark, source |
|---|---|---|
| Item 3 on ep9-x64, `m15-p0`, session 1 / session 2 | jit 0.951 [0.942-0.962] / 0.975 [0.972-0.978]; jitless 0.977 [0.968-0.986] / 0.985 [0.980-0.990]; AGREE below | M TIE:29, :85 |
| Need at the 4 low ends (1 / low end) | jit x1.0616 / x1.0288; jitless x1.0331 / x1.0204 | D |
| Session term at fixed binaries | gate median moves 2.4 pt (jit), 0.8 pt (jitless); ep9 gross time s2 / s1 = 0.953, 0.967; node moves 0.977, 0.975 | M TIE:22-23; D |
| Profiling cost, t(jit) / t(jitless) on TS, same rounds | 1.026 [1.018-1.034] / 1.011 [1.003-1.014] | D from TIE:363 |
| CPU time cells (information) | jit 0.979 / 1.000; jitless 1.000 / 1.007 | M TIE:286, :316 |
| The other x86 items on ep9-x64 | Octane-7 1.92-1.99x QuickJS; v8-v7 1.14-1.19x; splay 1.19-1.22x; memory 0.75 of node: all AGREE above | M TIE:27-30, :83-86, :148 |
| SET-16 gain on the same host | S / 0: jit 0.9391, jitless 0.9417; P / 0: 0.9632, 0.9651; S / P: 0.9763, 0.9759 | M RD1:43, :45, :228-232 |
| Instructions of the 2 STRONG rows | worst BENCH-SET row +0.0373% (jit), +0.0388% (jitless): no work was added | M RD1:236 |
| The gap is IPC, not work | ep9 runs 10.6% fewer instructions than node at IPC 2.441 against 2.685 (Zen 4) | M R3 §1.3 |
| Named load | 34.3% of TS cycles; 4 dependent loads before the shape compare, node has 1 | M R3 §1.3 |
| THP on the gate host | mode `madvise`; ep9 has no `MADV_HUGEPAGE` call; TS peak RSS 282,324-295,118 KiB (276-288 MiB) = 71,000-74,000 pages of 4 KiB | M TIE:9; `git grep -i hugepage origin/m2/m16 -- crates/` (0 lines); RD1 "TS peak RSS"; D |

Low ends after a merge (D on G; low end x exp(t x ln gain); t = the part of an A/B gain that reaches the gate cell; proj2.py):

| Merged | A/B gain jit / jitless | worst **jitless** low end at t 0.65 / 0.80 / 1.00 | worst **jit** low end at t 0.65 / 0.80 / 1.00 |
|---|---|---|---|
| nothing | - | 0.968 | 0.942 |
| P only (M) | x1.038 / x1.036 | 0.991 / 0.996 / 1.003 | 0.965 / 0.971 / 0.978 |
| S as read (M) | x1.065 / x1.062 | 1.007 / 1.016 / 1.028 | 0.981 / 0.991 / 1.003 |
| S' = P x 80% of S/P (G) | x1.058 / x1.057 | 1.003 / 1.012 / 1.023 | 0.977 / 0.986 / 0.997 |
| S' + K set x1.0146 (G) | x1.074 / x1.072 | **1.013 / 1.023 / 1.038** | 0.987 / 0.997 / 1.011 |
| S' + K + x1.04 more (G) | x1.117 / x1.115 | 1.039 / 1.056 / 1.079 | **1.012 / 1.029 / 1.052** |

```
 A/B gain that the worst low end needs (D)        to reach 1.000            to reach 1.010 (margin)
   jitless build     t 0.65 / 0.80 / 1.00         x1.051 / 1.042 / 1.033    x1.068 / 1.055 / 1.043
   jit build         t 0.65 / 0.80 / 1.00         x1.096 / 1.078 / 1.062    x1.113 / 1.091 / 1.072
```

What the table says:

1. **The jitless cell is in reach of code that exists.** An S-class gain (x1.057-1.062) passes at each t from 0.65 up. With the K set it passes with 1.3-3.8 pt (D on G).
2. **The jit cell as written is not in reach in 14 days.** It needs x1.08-1.11 for a margin. S' + K gives x1.074 (G). The last x1.02-1.04 needs a new mechanism (NL-2, huge pages, layout) (D on G).
3. **The transfer t on ep9-x64 is not known** (rule 101 NOT READ; TIE:408). The 4 merges of months 11-13 carried 0.79-0.93 (D: R1 §5.2). The first Path B after a merge reads it.
4. **The session term (0.8-2.4 pt) is as large as the margin.** A plan that aims at 1.000 fails in a slow session. The aim is a median of 1.03 or more.

### 2.3 Why the earlier fix (R22) did not hold

R22 fixed the meter and the placement (month 11: +7.9 pt in 50.5 h; M: R1 §8). It did not fix the template cost, the host or the gate form. Three new stops came after it: the guard family, the price floor and the clause words (M: R1 §8.3, R2 §4.2). So this redesign changes the stops, not the meter.

---

## 3. STOP / KEEP / START

| STOP | Why (number) |
|---|---|
| "A set merges whole or not at all" (rule 115) | P (x1.037, clean in SET-16) did not merge with S in SET-15 and in SET-16 (M, RD1:196-211; R1 §7 L2) |
| "A non-MERGE word ends the set for the month"; "no third read of this code" | the same x1.06 has waited since 2026-11-27 06:38 (M, R2 §4.2) |
| GUARD-FAIL on the first 2 sessions with no confirm | about 22% false fail from one-off jumps (D on G, R2 §3.4) |
| The price floor x1.015 before a box | ALLOC-SET was NOT RUN by 0.0325 pt of a model price; VM time is not a limit (M, R1 §2.8; MEM azure-vms) |
| The set tree freeze (plan v21 rule 1) | A1H-JOIN moved 10 times (M, R4 §3.3) |
| V12-D3 (RT waits) and V12-D14 (T1 prep cut to A2 parts) | both are narrower than PLAN 09:37, 09:56 (M, DL:4455, DL:4466) |
| A member seam that adds code to a hot path of another row | both STRONG cells (D on M, R3 §2) |
| Agent-read clause rows; rows of 18-48 KB; 2-3 check rounds per row | the clause took 35 agents and 7.5 M tokens; a 60 s smoke got an 18 KB row and 4 agents (M, R2 §4.1; OL M6-ORCH-1945) |
| A new plan of about 1,000 lines each "month" | 10 plans in 24.6 days, about 80 M tokens (D, R1 §9) |
| "Owner item" lists in the status for K, R, k | the standing order is "decide yourself" (M, MEM) |

| KEEP | Why |
|---|---|
| The 2-session pooled time A/B in one binary on ep9-x64 (form F1b: decision cell, M1-M6, KILL, VOID) | it gave every real merge since month 11; A/A noise on ep9-x64 is small (tau 0.0011; 0 of 168 null cells above 1.010) (D, R2 §3) |
| Pre-registration: lines before data; a head is read once | it stops a moved goal post |
| The guard level 1.010 and k 14 | it is a "+1.5% or more" detector (D, R2 §3.4); only the confirm stage is added |
| Rule 13 (the Ir cap), the null ledger, the 64-byte handler alignment | cheap, and each caught a real fault |
| Path B on ep9-x64, 2 sessions, as the gate read; "MARGINAL (no gate host)" words | no gate host exists (M, 10Q:158) |
| GitHub CI, PR, review, the push scan, the secret rules | fixed user rules |

| START | First date |
|---|---|
| S17 and the seam rules R-A, R-B, R-C | 2026-11-30 |
| The ladder and the confirm stage | the S17 PREREG row |
| T1 design (with the named-load redesign NL-2) and T1 infra | 2026-12-01 |
| RT lane (M4 runtime alpha), A1, the M4 CORE items | 2026-12-01 (design), 2026-12-03 (code) |
| The date box | fixed now for 2026-12-07 24:00 |
| The counted fuzz before the engine passes (item 8 count rule, §5.4) | 2026-11-30 night |
| A VM check queue for agents that have no Mac compile slot | 2026-12-01 |
| A 14-day board (<= 300 lines) in place of a month plan | 2026-12-01 |

---

## 4. The new shape of the next 14 days

### 4.1 Lanes and dates

```
 date          11-30 Mon     12-01 Tue    12-02 Wed    12-03 Thu    12-04 Fri    12-05 Sat    12-06 Sun    12-07 Mon   ║ 12-08 Tue ......... 12-14 Mon
 plan month    16 close      ├──────────────────────── month 17 (7 days) ─────────────────────────────────────────────┤║├──── month 18 (7 days) ────┤
 ─────────────────────────────────────────────────────────────────────────────────────────────────────────────────────╫──────────────────────────────
 T0 GATE       rows D-1..D-5 S17 code     S17 read     Path B #1    K17 build    K17 build    K17 read     Path B #2   ║ NL-2 build with T1, or
 (first call   0-box counts  2 MH heads   ladder word  = ENGINE     THP probe    TD-5c        merge        DATE BOX    ║ the M2 exit tail;
  on slots)                  side CI      merge, tag   LINE read 1                                         row 24:00   ║ Path B #3 after each merge
 T1            -             design ADR (fable) + NL-2 ─► ADR accept ─► infra: masm, code memory, stack maps, ───────► ║ UNLOCK ─► translator; T1 runs
                                                                         stub runner (no JS)                           ║ JS behind `jit`; diff tests
 RT + M4       -             design (fable) ───────────► ep9_rt: loop, resolver, `ep9 -e 0` ─────────────────────────► ║ ESM + CJS graph; L1; snapshot
 AOT           A1H-JOIN +    A1h items 4-6 (SP-HintPrecision, SP-RegionCoverage) ────────────────────────────────────► ║ A1: code cache
               TEST-SPLIT merge
 SPEC          -             -                                                                                         ║ M3 tail (57 routes)
 EXIT TAIL     FZLINK row,   M16-FUZZ-H counted (x64 night, arm64) ─► items 5, 7, 9 on the S17 head ─► FUZZ-H 17       ║ Mac window + Windows cells
               arm64 smoke                                                                                             ║ when the engine line fires
 RECORDS       R30, month-16 report, board v22 ─► one records agent; a row <= 2 KB ───────────────────────────────────►║ the same
 fixed dates                                                        link gate                 usage reset  date box    ║ 12-08 DEPS-BUMP-3 dispatch
                                                                    12-04                     w62 13:45    24:00       ║ 12-14 month-18 end fuzz
```

Dates after 12-02 are G. A lane does not wait for another lane. Only the T0 lane waits for a timed VM slot.

### 4.2 The T0 lane: the shortest code path (the lens)

**Step 1. S17, a narrowed and fixed set (D-1).**

```
 SET-16 (5 members)                       S17 (4 members)                                   why
 CTOR-FIT, SHAPE-CACHE, SRC-HASH   ─►     the same code (arm P)                             P / 0 max 1.0031 on 14 guard cells (M)
 CHARCODE: seam = test 0 of every  ─►     CHARCODE': the host test first; the seam and      a Math call pays one compare of a value in a
   call_property::<1>, arm out of line    the arm only when the callee is charCodeAt        register; no hop, no reload (R3 §2.5)
 TO-BOOL: 6 side handler copies    ─►     OUT of the set. Arm S = P | CHARCODE. The side    t0-branchy has no call; its 2 jumps per step ran
   put into the dispatch table            table is never put in (or its code is cut)        the copies (D by code, R3 §2.3)
 merge head = code head minus switch ─►   2 merge heads named before data: MH-S17, MH-P     the ladder needs both
```

- M: `cx_table` puts the side entries in when the TO-BOOL bit is on (294e55eb `crates/ep9_vm/src/interp/ops.rs`, the function at about :3474; its doc says "The merge head deletes this function"). M: `call_property::<1>` tests the CHARCODE seam first and goes to `char_code_arm_out` (294e55eb `interp/slow/call.rs` :1292-1321). I read both by `git show`.
- D: with TO-BOOL out, each hot handler that t0-branchy runs has the base bytes in each arm. The cost of that cell has no code to come from. This is a proof by bytes, and the wall cell then checks it.
- G: gain of S17 = P x most of S/P = x1.050-1.060 on TS (TO-BOOL was the smaller term of S/P: model x1.0063 of x1.0176; R3 §2.1).
- G: cost 1.0-1.5 agent-days (CHARCODE' 0.5-1; MH-P 0.5; the arm value and the R-C check 0.25). Two implementers work at the same time: READY on 12-01 evening.

**The seam rules for every later member (from R3 §2.5; D-1 makes them rules).**

| Rule | Text | Check |
|---|---|---|
| R-A | A seam is after the trigger test of its member | code review |
| R-B | A member adds no bytes to a hot handler on a path that the member does not take | R-C |
| R-C | Before any box: a disasm diff of the `ep9h__` handlers, base against the read code in arm 0 and against each merge head. Each changed handler is on the member list of the PREREG row | one xtask job in CI; 0 agents read it |

R-C replaces the agent part of the merge-head clause F1c. Lines (1a), (2), (3) of F1c stay as one script job; its print is the row (R2 option M-7).

**Step 2. The read: ladder + confirm (D-2).**

```
 2 sessions (62 pairs), read once
   ├─ rung S passes (M1-M6, no STRONG, no WEAK)                 ─► MERGE MH-S17
   ├─ rung S stops ONLY on STRONG guard cells, M1-M6 hold       ─► CONFIRM: 2 more sessions; read once on 124 pairs;
   │                                                               GUARD-FAIL only if a cell is STRONG at pair 46 of 124 (k 14)
   │                                                               (if the 4-session read needs a kit change of more than 0.5 agent-day:
   │                                                                1 more session and the 93-pair form that the kit has)
   ├─ rung S fails after the confirm, or by KILL / M1-M6        ─► read rung P by the same lines on its own cells ─► MERGE MH-P
   └─ both rungs fail                                           ─► no merge; the T0 lane goes to K17 and NL-2; nothing else waits
 each read prints the guard value of each session (R2 option M-2)
 a code head gets one read and at most one confirm; a new read needs a code change that the PREREG names
```

- D on G (R2 §3.4): the confirm stage cuts the false GUARD-FAIL from about 22% to about 2%. A true +1.5% cost is still caught in 86-100% of reads.
- The ladder is fixed before data, so a P merge after an S fail is not a choice after data.
- After each merge: tag, then **Path B, 2 sessions** on the merged head. It is the engine-line read (§5) and the first read of t on ep9-x64.
- Revert line: a merged change is reverted the same day if a cell of items 1, 2 or 6 leaves "AGREE above" in that Path B.

**Step 3. K17 (starts 12-01 as 0-box design; builds after the S17 merge).**

| Member | What | Est. A/B (G unless M) | Agent-h (G) | Gate before the build |
|---|---|---|---|---|
| MEGA-LEAN | stub-cache hash with no multiply; a table that fits L1d; a store table | x1.004 / 1.008 / 1.012 | 15 | TD-5c (cachegrind cache model on ep9-x64, untimed) |
| NL-1 | fewer dependent loads before the named-load shape compare | x1.000 / 1.005 / 1.012 | 10 | a design with its count line |
| LIST-FIT | `new Array()` on the construct hit path (538,940 calls, M) | x1.0015 | 4 | none |
| TO-BOOL' | the cell test in the cold body; hot handler bytes = base bytes | x1.003 | 6 | R-C |
| JIT-LEAN-V2 | a cheaper record form, jit build only | jit x1.002 | 8 | none |
| THP (probe first) | `madvise(MADV_HUGEPAGE)` on the heap reservation on Linux | x1.00-1.03 | 4 + 1 session | probe kill line: TS A/B above 0.990, or a G7 memory cap fails ─► drop |

- D on G: the first 3 = x1.0146 at center (R3 §3). With TO-BOOL' and JIT-LEAN-V2: about x1.018-1.020.
- THP is new. No research file names it. It is cheap, and the gate host runs in a VM, where a TLB miss costs more (G). It is a product feature on Linux, not a harness change. If node also gains from THP on this host, the gate ratio moves less than the A/B (G).
- The price floor is gone (STOP list). K17 runs when 2 or more members are READY and the timed queue is free.

**Step 4. NL-2, the one large area left, built once for T0 and T1.**

- M: named load is 34.3% of TS cycles; ep9 does 4 dependent loads before the shape compare, V8 does 1 (R3 §1.3). D: the bound is x1.018-1.032 (R3 §3).
- NL-2 changes the H15 handler ABI and the place of the IC data. T1 code reads the same IC data. So the T1 design ADR (§4.3) fixes the address form of the feedback first, and NL-2 is its T0 half. One design, one G8 call, no second rewrite at M5.
- It builds in month 18: as the T0 lane work if the engine line has not fired, else as the first M5 item.

**Not on the path (and why).** BOLT layout: x1.00-1.03 (G), 2-3 agent-days, no vPMU on ep9-x64 for a profile; a backlog item for the jit cell. A 2-binary A/B (base against the merge head): it would end the clause, but the cross-binary null cells on Cloudflare crossed 1.010 in 6 of 60 (M, R2 §3.1), and no such null data exist on ep9-x64. The one-binary form with R-A, R-B, R-C is the lower risk.

### 4.3 The T1 lane: open the next tier now

```
 ALLOWED TODAY by PLAN 09:37 ("tier-agnostic JIT infra behind `jit`")           NEEDS THE UNLOCK (§5.2)
 ─ T1 design ADR (fable): frame and register form, IC and feedback address        ─ a translator that turns JS bytecode into machine code
   form (NL-2), stack maps, OSR entry, the A3 and M5c reuse (11D D13)             ─ T1 code that runs JS in a test or a build
 ─ ep9_masm: the arm64 and x64 instruction set that T1 needs (15 files today, M)  ─ a T0 hotness counter
 ─ code memory, unwind info, stack maps in ep9_platform
 ─ crate `ep9_baseline`: a runner for hand-written stubs (no JS)
 ─ the differential harness: T0 against a second executor on test262 dirs (VM job)
```

- M: `crates/ep9_masm` exists (15 files, 6,676 lines); `ep9_baseline` does not (`git ls-tree origin/m2/m16 crates/`).
- This lane needs only the end of V12-D14 (an orchestrator row). No PLAN rule changes before the unlock.
- The T1 ADR check is also MODES-CHECK w62 (due 2026-12-06 13:45): the T1 design must keep the mode branches in fact selection, guard creation and the finalizer (MEM).
- Review: T1 and code-memory code get 2 Claude reviewers and a verifier, not Codex (MEM).
- G: week 1 of M5 is design and infra in any case. So the date box costs T1 nothing, and T1 costs the gate nothing but tokens.

### 4.4 The other lanes

| Lane | Work in the 14 days | Rule that changes | PLAN basis |
|---|---|---|---|
| RT | M4 runtime alpha: design, crate `ep9_rt` (event loop, ESM + CJS resolver), `ep9 -e 0` cold start against node | V12-D3 ends. Its own condition ("after the M2 gate passes on the mac") has held since 2026-11-16, and its reason ("the 7-role cap is full") is false at 1-3 roles (M, R4 §2.3) | 09:56 "Depends on: M1; parts of M3; D5 decided" (D5 is a decided rule, M 11D:91) |
| CORE M4 items | L1 lazy compile; snapshot serializer design; debugger hooks | none (only the lane diagram order held them) | 09 M4 scope |
| AOT | A1H-JOIN merges now; A1h items 4-6; then A1 (code cache, `ep9c build --bytecode`) | the tree freeze ends | 09:211-212 |
| SPEC | M3 tail, 57 routes; test262 stays at or above 98.98% (M, DL:6242) | role slots | 09:27 (M3 still closes after M2) |
| EXIT TAIL | counted fuzz now; items 5, 7, 9 on each merged head; Mac window and Windows cells when the engine line fires | item 8 count rule (§5.4) | 09 exit 8 |

### 4.5 What runs on each VM

| When | ep9-x64 (32 cores) | ep9-arm64 (16 cores) |
|---|---|---|
| 11-30 night to 12-01 | M16-FUZZ-H counted batch (Fuzzilli, all cores); it stops when S17 is READY | FUZZ-AARCH64-LINK build + 60 s smoke, then arm64 Fuzzilli in M16-FUZZ-H; the ic-stats count job (raytrace, t0-branchy) |
| 12-01 evening to 12-02 | untimed: the F1c script job and R-C for S17. Timed, alone: S17 sessions 1-2 (2.33 box-h), confirm sessions 3-4 on a trigger | idle beside timed x64 jobs (rule 124 (4)), until BESIDE-AA reads PASS |
| 12-02 to 12-03 | timed: Path B #1 (2 sessions, about 1.4 box-h); then BESIDE-AA once (route BESIDE-AA; it frees arm64 beside A/B boxes) | idle in Path B; then the lane check queue |
| 12-03 to 12-06 | untimed, packed: TD-5c, the lane check queue (test262, GC stress, release suites), items 5, 7, 9. Timed: THP probe (1 session), K17 read | the lane check queue (aarch64 tests for T1 infra, RT, A1h); arm64 Fuzzilli at night |
| 12-06 to 12-07 | timed: Path B #2. Night: M17-FUZZ-H (the month-17 end) | idle in Path B; fuzz at night |
| 12-08 to 12-14 | the lane check queue by day; one timed read per T0 merge; DEPS-BUMP-3 test262 diff; the month-18 end fuzz on 12-14 | the lane check queue; T1 arm64 stub tests |

A VM with an empty queue is stopped after `azbox get` (MEM azure-vms). The timed queue has first call on ep9-x64. No fuzz runs beside a timed job on the same VM.

### 4.6 Roles, agents and models

| Workflow | Agents (model) | Mac compile slot | Output |
|---|---|---|---|
| T0-S17 | 2 implementers (opus), 1 checker (opus) | both slots on 12-01 | the S17 code head, MH-S17, MH-P, the R-C job, 2 side CI runs |
| T0-K17 | 1 designer (opus: MEGA-LEAN, NL-1, TD-5c), 2 implementers (opus), 1 checker (opus) | 1 slot from 12-02 | K17 members, the THP probe build |
| T1-DESIGN | 1 architect (fable), 2 researchers (opus; the local V8, JSC, SpiderMonkey clones), 1 adversarial checker (opus) | none | the T1 ADR with NL-2; doc 13 rows; MODES-CHECK w62 |
| T1-INFRA | 2 implementers (opus), 2 Claude reviewers + 1 verifier (opus) | 1 slot from 12-02, by turns with RT | masm, code memory, stack maps, `ep9_baseline` stub runner |
| RT-M4 | 1 architect (fable), 2 implementers (opus), 1 checker (opus) | VM check queue; the slot by turns | `ep9_rt`, the cold-start measure |
| AOT-A1H | 1 implementer (opus), 1 checker (opus) | VM check queue | A1h items 4-6 |
| EXIT-TAIL | 1 job-script writer (opus), 1 reader (sonnet) | none | fuzz jobs, item 5, 7, 9 reads |
| RECORDS | 1 writer (opus for a verdict row, sonnet for lists), 1 checker (opus) per batch | none | DL rows, the month report, R30, the board |
| SPEC-M3 (from 12-08) | 2 implementers (opus), 1 checker (opus) | VM check queue | M3 tail routes |

- Each workflow has at most 9 agents. Each `agent()` call sets its model (MEM).
- **The compile lease.** The Mac has 2 compile slots (user rule). A lease file names the 2 agents that may run cargo on the Mac. Each other implementer sends a check job (a script) to the VM check queue; the orchestrator runs it with azbox and returns the log. GitHub side CI is the full check, as today.
- Token aim per day (G; the history is 15.2 M a day, R4 §5.2): T0 3.5 M, T1 3.5 M, RT + M4 2.5 M, AOT + SPEC 1.5 M, exit tail 0.5 M, records + board 2.0 M, reserve 1.7 M.

### 4.7 The records form (short; the process lens has its own file)

1. A DL row has at most 2 KB. It gives the decision, the reason, the risk and one cite per fact.
2. A number comes from a script print that is a file in `docs/measurements/reads/`. The row cites the file and its sha256 one time.
3. The A/B form is one template file with a version. A set row holds only the members, the heads and the lines that differ.
4. One checker reads a batch of rows one time. A second round runs only for a fault in a number or a sha.
5. A plan is a board: this file's §4.1, §5 and §6 tables, at most 300 lines, changed in place every 7 days.
6. The secret scan, the push gate and the public-repo rules do not change.

---

## 5. The gate decision

### 5.1 What ends M2, and how it is read

```
 ENGINE LINE (read on ep9-x64: 2 Path B sessions in series, 31 rounds each, on a merged and tagged head; one read per head)
   jitless build   items 1, 2, 3, 6 as written: both session intervals on the pass side          (no change; item 3: low ends >= 1.000)
   jit build       items 1, 2, 6 as written
                   item 3 / item 10 on TS in the R form (DL M11-PRE-OPTION-R, word for word; read only after the jitless
                   cell passes): t(jit) / t(jitless) in the same rounds, session median <= 1.030 and interval high end <= 1.040,
                   in both sessions
   words           "MARGINAL (no gate host): AGREE above", and for the jit TS cell "R form"; the K-form jit cell is printed in each read
 M2 EXIT = the engine line + the Mac window on the exit head + the Windows cells (within 10% of Linux x64) + items 4, 5, 7, 8, 9
```

Why this form (D-3):

- **The jitless line does not move.** The jitless build is a shipped product mode (11D D11). Its T0 can be the top tier. Parity there is the claim that matters to a user.
- **The jit build takes R.** In JIT mode, T0 runs cold code and T1 and T2 run hot code. The thing that item 10 guards is the cost of profiling. R reads that cost in the same rounds, with no node term and no session term. R was written on 2026-11-22, before the data of months 12-16, so that a later choice "is not a moved goal post" (M, DL:6099).
- **Own reading, set before data:** the jit half of item 3 (V12-D6) is the same cell as item 10 on TS (R2 §1.2), so R covers both.
- **The median or interval point was open** (R2 §5.2). It is set here: median <= 1.030 and high end <= 1.040. Seen data, stated: HOST-TIE reads 1.026 [1.018-1.034] and 1.011 [1.003-1.014]; `m13-p1` read 1.016 and 1.009 (D: the inverse of TIE:363, and of 0.984, 0.991 in DL:6929). So the worst seen session passes by 0.4 pt at the median. With S17 the jit build gains a little more than the jitless build (0.9391 against 0.9417, M), so the pair moves to about 1.023 (D on G).
- **Who decides.** The R text says "if the owner ever takes option R". The standing order names "gate interpretation" as a thing that the orchestrator decides and logs (M, MEM). The choice can be undone by one row, and the K-form cell stays in every read.
- **Risk.** The jit-build claim on x86 TS becomes "at least 0.97 of node --jitless" in the worst case. The other x86 speed items (1, 2, 6) read 1.14-1.99 in both builds (M, TIE). Options C (CPU time) and W (a waiver of the jitless cell) are not taken: both weaken the claim that a user sees.
- **The host.** ep9-x64 is the reference host. A bare-metal gate host is still an owner action (10Q:158); it is not on the path. The EPYC 7763 CI legs stay as information (they read 4-10 pt higher; M, R1 §3.2).

### 5.2 The date box and the T1 unlock (D-4)

```
 the engine line fires at a Path B read ─► T1 UNLOCK at once ─► the M2 exit tail (est. 1.5-2.5 days, G; the fuzz is already counted)

 2026-12-07 24:00 and the engine line has not fired ─► T1 UNLOCK BY DEBT, if all of U1-U4 hold on the newest Path B:
   U1  items 1, 2, 6 and memory read AGREE above in both builds          (holds today: 12 of 16 intervals, M TIE:405)
   U2  the 4 TS low ends are >= 0.90                                     (today 0.942 / 0.972 / 0.968 / 0.980, M)
   U3  the Mac TS cell passed in its last valid window                   (2.432 s / 2.385 s <= 2.8 s, M R4 §3.1)
   U4  a root-cause ADR is merged: the named-load load chain, the stub-cache size, node helper threads in wall
       time (about 2.5 pt: CPU cells 0.979-1.007 against wall 0.951-0.985, M TIE), the host model spread
   status words: "M2 OPEN (x86 TS parity debt); T1 unlocked on <date>". Never "PASS".
   the debt: the T0 lane keeps 1 implementer or more until the engine line fires; due at M5 exit, read in the
   jitless build (the 09 §5.3 form); the engine line is read again after each T0 merge
```

- This changes PLAN 09:36, 09:265, the 09 §5 title and PLAN:244 by one plan PR with DL row D-4. The row is public **before** the S17 read, so no data can move it.
- U2 uses 0.90 because PLAN already uses "within 10%" for a host tolerance (09:66 for Windows). It is a stop for a real fall, not a pass line.
- Why a date and not a new line: every line near the data became a borderline read (0.0325 pt, 1.0100, 0.951 against 0.95). A date cannot be borderline.
- Risk (RK1, "the JIT sits on a slow base"): the trigger that PLAN gave for RK1 was Octane-7 below 1.0x QuickJS (10Q:218, as cited in R2 §1.4); ep9 reads 1.92-1.99x (M, TIE). The open gap is 0-6% on one workload on one CPU family, and T1 removes the dispatch that the gap comes from (G).

### 5.3 What the forecast is (all G)

| Read | Date | Chance that the engine line fires |
|---|---|---|
| Path B #1 on the S17 head | 2026-12-03 | about 45% (the jitless low end of a slow session is 1.003-1.023 at t 0.65-1.0 for S') |
| Path B #2 on the K17 head | 2026-12-07 | about 75% in total |
| Unlock by the date box | 2026-12-07 24:00 | 100% of the T1 start, if U1-U4 hold |

### 5.4 Item 8 (Fuzzilli 500 CPU-h): the count rule

Today the counted batch runs only in the exit month, after the engine passes (16-43 h in series; M, R4 §3.1). New rule: CPU-h count on any head whose tree is an ancestor of the exit head, from the month-16 end batch on. At least 100 CPU-h run on the exit head itself. Each crash has a fix, and its repro passes on the exit head. The user rule (fuzz at a month end) holds: the batches are M16-FUZZ-H (11-30), M17-FUZZ-H (12-07) and the month-18 end (12-14). Risk: a late change brings a bug that the early hours did not see; the 100 CPU-h on the exit head and the nightly T2 fuzz CI hold it.

---

## 6. The first 10 actions, in order

| # | When | Action | Owner (model) |
|---|---|---|---|
| 1 | 11-30 evening | Write DL section 27 with rows D-1 to D-5 (each <= 2 KB), the item-8 count rule and the ends of V12-D3, V12-D14, rule 1 (tree freeze), rule 115 (whole set), the floor. Push them before any new data. The plan PR for 09:36, 09:265, 09 §5 goes with row D-4 | orchestrator decides; workflow RECORDS: 1 writer (opus), 1 checker (opus) |
| 2 | 11-30 evening | Start T0-S17: CHARCODE' (seam after the host test), arm S = P and CHARCODE, MH-S17 and MH-P, the R-C disasm job, the ic-stats count job script. Light local checks; then side CI on the code head and both merge heads | workflow T0-S17: 2 implementers + 1 checker (opus) |
| 3 | 11-30 evening | Fix F6 of row M16-P1-FZLINK as text, one check, commit; run the arm64 link build and the 60 s smoke; start M16-FUZZ-H as the first counted batch on both VMs | orchestrator (azbox); 1 fixer (opus) |
| 4 | 11-30 evening | Merge A1H-JOIN (8d5b7fd9) and TEST-SPLIT (7f93cb72) into `m2/m16` by PR when their side CI is green (OL M6-ORCH-1947). No tag | orchestrator |
| 5 | 12-01 | Start T1-DESIGN: the T1 ADR with the feedback address form (NL-2), frame form, stack maps, the A3 reuse. Due 12-03. Its adversarial check is MODES-CHECK w62 | workflow T1-DESIGN: 1 architect (fable), 2 researchers (opus), 1 checker (opus) |
| 6 | 12-01 | Start RT-M4 design, and T0-K17 0-box designs (MEGA-LEAN, NL-1, TD-5c job, the THP probe patch) | RT-M4: 1 architect (fable), 1 checker (opus). T0-K17: 1 designer (opus) |
| 7 | 12-01 evening to 12-02 | S17 PREREG row from the template (ladder, confirm, the 2 merge heads, R-C print, F1c script print). Then sessions 1-2 on ep9-x64, the pooled read once, the confirm sessions on a trigger, the word, the merge by the ladder, tag `m17-p0` | orchestrator (azbox, the read, the merge PR); RECORDS for the row |
| 8 | 12-02 to 12-03 | Path B #1 on `m17-p0` (2 sessions): the engine-line read 1 and t on ep9-x64. Then BESIDE-AA once. One DL row for HOST-TIE + Path B #1 | orchestrator; 1 reader (sonnet) |
| 9 | 12-02 to 12-06 | Start the code lanes on the compile lease and the VM check queue: T1-INFRA, RT-M4 code, AOT-A1H; build K17 on `m17-p0`; run TD-5c and the THP probe session; K17 read and merge by 12-06 | workflows T1-INFRA, RT-M4, AOT-A1H, T0-K17 (opus implementers; reviewers as §4.6); orchestrator for VM jobs |
| 10 | 12-07 | Path B #2 on the K17 head. At 24:00 write the date-box row: the engine line fired (the exit tail starts), or the T1 unlock by debt (U1-U4). Run M17-FUZZ-H. Write the board for month 18. On 12-08 dispatch DEPS-BUMP-3 | orchestrator; RECORDS; workflow DEPS-BUMP-3 (opus) |

---

## 7. The running items

| Item | State (M, OL) | What happens |
|---|---|---|
| HOST-TIE session 2 | done; both sessions VALID; base cells READY (M6-ORCH-1946) | One short DL row (information). Its cells are the base for t and for each later Path B. No more HOST-TIE session |
| fz-arm64 link gate (FUZZ-AARCH64-LINK, gate date 2026-12-04) | row M16-P1-FZLINK drafted (18 KB), check 2 says "fix F6", held (M6-ORCH-1945) | Keep the drafted row; fix F6 (it is about a `sealed/` get, so it is a security item); one check; no third full round. Run the job on 11-30 night. Later fuzz rows use the short form |
| A1H-JOIN prep | merge 8d5b7fd9 ready, check ok, side CI running (M6-ORCH-1947) | Merge by PR when CI is green. Then the AOT lane goes on with A1h items 4-6. It does not wait for a set |
| TEST-SPLIT prep | 7f93cb72 ready, check ok, side CI running (M6-ORCH-1947) | Merge by PR when CI is green |
| MEGA-LEAN design start | waits for the redesign (M6-ORCH-1944) | Starts on 12-01 inside T0-K17 (action 6). Its TD-5c gate stays |
| DEPS-BUMP-3 (dispatch 2026-12-08, not before) | date rule (plan v21 §9) | Dispatch on 12-08 on a side branch (user rule: 14 days). It merges after the date-box row, so the gate base does not move inside month 17. One Path B after its merge sets the new base. JUMP-INVERT waits for that merge |
| M16-FUZZ-H | not run yet | Runs on 11-30 night as the first counted batch (§5.4), x64 until S17 is READY, arm64 after the link smoke |
| R30 | planned as the month-16 end research | R30 = this redesign round: the 4 research files, the designs and the synthesis go to `docs/research/30-m2-redesign.md` + artifacts + the index row (user rule). Scratch paths are removed; the push scan runs. 1 writer (opus), 1 checker (opus) |
| Plan v22 | planned as a month plan | It becomes the board (§4.7 item 5): at most 300 lines, from the synthesis. 1 writer (fable), 1 checker (opus). No audit rounds |
| Month-16 end row and report | the SET-16 end row is public (7a1b72cc) | One short report (at most 150 lines): no merge, HOST-TIE cells, the redesign rows. Month 17 starts on 12-01 with line `m2/m17` |
| MODES-CHECK w62 (by 2026-12-06 13:45) | due | Runs as the adversarial check of the T1 ADR (§4.3) |
| BESIDE-AA | open route | Runs once after Path B #1 (§4.5) |
| LEVER-23, SET-16 | closed (M6-ORCH-1943) | Stay closed. S17 is a new set with changed code |

---

## 8. The risks and how each is held

| # | Risk | Held by |
|---|---|---|
| 1 | S17 reads GUARD-FAIL again from a one-off jump (about 22% per read, D on G) | the confirm stage (about 2%); per-session guard prints; rung P |
| 2 | A real cost of about +1.0% passes the weaker guard | R-C byte check before the box; rule 13; the Path B revert line; the 1.010 level and k 14 stay |
| 3 | CHARCODE' loses much of the CHARCODE gain | the decision cell must be <= 0.990 with its interval below 1.000 (M1, M2); rung P holds x1.037; kill rule K1 |
| 4 | t on ep9-x64 is low (0.65), so the jitless low end is at 1.00 after S17 | K17 adds 1.0-1.5 pt; THP probe; NL-2; the date box means that nothing else waits |
| 5 | R is seen as a moved goal post | the R text is from 2026-11-22; the jitless line is as written; the K-form jit cell is printed in each read; one row undoes it; no second gate change without the user's own words |
| 6 | T1 under debt sits on a slow base (RK1) | U1, U2; the T0 lane stays staffed; the debt is due at M5 exit in the jitless build; NL-2 is designed with T1 |
| 7 | Five lanes use the tokens and the 2 Mac compile slots, and the T0 lane slows | T0 has first call on the slots, the timed queue and 25% of the tokens; the compile lease; the VM check queue; at 80% of the weekly token limit the order is T0, T1 design, exit tail, T1 infra, RT, AOT, SPEC |
| 8 | The T1 ADR or NL-2 changes a Frozen H row (G8, G11) | an ADR amendment with review records; one G8 call, logged; the ADR names each H row that it touches before any code |
| 9 | Short rows let a wrong number or a secret into the public repo | numbers only from script prints with a sha256; the secret scan and the push gate do not change; one checker per batch |
| 10 | The session term (0.8-2.4 pt) fails a good head | the aim is a median of 1.03 or more, not 1.000; one read per head; the next merge gives the next read |
| 11 | The item-8 count rule misses a late bug | 100 CPU-h on the exit head; each crash repro passes on the exit head; the T2 fuzz CI |
| 12 | THP gains only on hosts with THP on, and raises RSS | a probe with a kill line; the G7 caps are read in the probe (0.75 against 1.2 today, M); the feature has a switch |
| 13 | The gate host is a VM of one CPU model; another model reads 4-10 pt other | the words stay "MARGINAL (no gate host)"; the 7763 CI legs are printed as information; a bare-metal host stays an owner action |
| 14 | The VM check queue makes the orchestrator the bottleneck | jobs are scripts with a fixed form; 2 untimed jobs at once per VM when the cores fit (rule 6 (i)); GitHub side CI for the rest |

---

## 9. The measures of success, and the kill rule

### 9.1 Measures

| Date | Measure | Number |
|---|---|---|
| 2026-12-01 24:00 | rows D-1 to D-5 public; S17 READY with side CI | 5 rows, each <= 2 KB; 3 heads green |
| 2026-12-02 24:00 | the S17 word; a speed merge on the month line (the first since 2026-11-26) | TS jitless A/B <= 0.950 (rung S) or <= 0.970 (rung P) |
| 2026-12-03 24:00 | Path B #1 read; t on ep9-x64 known; T1 ADR accepted | jitless TS medians >= 1.000 in both sessions; t printed |
| 2026-12-05 | `ep9_baseline` runs a hand-written stub on x64 and arm64 in CI; `ep9_rt` has a merged commit | 2 lanes with merged code |
| 2026-12-07 24:00 | the date-box row; K17 merged or closed | the engine line fired, or the T1 unlock by debt |
| week of 12-01 | engine commits on the month line | >= 40 (it was 53, then 0 after 11-26 23:01; M, R4 §2.3) |
| week of 12-01 | code share of added bytes | >= 50% (month 16: 0%; M, R1 §6.3) |
| week of 12-01 | records + plan share of tokens | <= 20% (month 16: about 69%; D, R1 §6.2) |
| each read | wall from READY to the word | <= 8 h (SET-16: 21 h 43 min; M, R2 §4.1) |
| each read | agents and tokens for the read rows | <= 12 agents, <= 2.5 M (SET-16: 79 agents, 17.3 M; M, R2 §4.1) |
| 2026-12-14 | T1 runs one v8-v7 kernel end to end behind `jit` on one target (if unlocked by 12-08) | 1 kernel; test output equal to T0 |
| 2026-12-14 | RT: a 3-module ESM graph runs; `ep9 -e 0` is measured against node | 1 run, 1 number |
| 2026-12-14 | lanes with 1 or more merged PR in the week | >= 4 of 5 |

### 9.2 The kill rule of this redesign

```
 K1  2026-12-03 24:00: no speed merge on the month line (no rung merged)
       ─► the set method failed again. Stop set reads. Apply the date box on 12-04 (U1-U4).
          The T0 lane goes down to NL-2 with the T1 design and 1 implementer.
 K2  2026-12-07 24:00: 2 of these 3 hold: (a) no T0 merge since 2026-11-26; (b) the T1 and RT lanes have 0 merged PRs;
     (c) records + plan took more than 30% of the week's tokens
       ─► the lane form failed. Freeze RT, AOT and SPEC. Keep T1 and 1 T0 role. One research file (at most 1 M tokens)
          finds the cause before any new form.
 K3  2026-12-14 24:00: the engine line has not fired AND T1 has not run JS
       ─► this redesign is dead. The status says so in one page with the numbers of §9.1. The next form starts from the
          CORE critical path only (T1), with the T0 debt due at M5 exit.
 K4  at any time: a merged T0 change makes a cell of items 1, 2 or 6 leave "AGREE above" ─► revert the same day.
 K5  at any time: a second change of a gate line is proposed before M5 exit ─► not allowed without the user's own words.
```

---

## 10. Not verified, limits

| # | Item | Mark |
|---|---|---|
| 1 | The gain of S17 (x1.050-1.060), of TO-BOOL' and of each K17 member | G; only S, P and S/P are measured |
| 2 | t on ep9-x64 | not read (TIE:408); the range 0.65-1.0 is G on the month 11-13 history |
| 3 | The cause of the raytrace jit jump (1.0127 in SET-16, 0.9992 on the same binaries in SET-15) | not known (R2 §3.5); S17 removes both code candidates; the confirm stage holds a random jump |
| 4 | THP: the gain, and what node does with THP `madvise` | G; no measurement exists |
| 5 | The cost figures of §4.2 and §4.6 (agent-days, tokens per day) | G |
| 6 | The chances of §5.3 | G |
| 7 | Whether the 4-session confirm read needs a kit change | not read; the 3-session form exists in the kit (R2 §2.2) |
| 8 | The T1 work list of §4.3 against doc 13 | I read 09 and 11D D13, not all of `docs/plan/13-execution-modes.md` |
| 9 | Not read by rule: `out-1/`, `out-2/` box files, `pooled.mjs`, any key, sealed, plain, triage or crash dir | - |

## Sources

- Research: `r1-history.md`, `r2-gate.md`, `r3-engine.md`, `r4-roadmap.md` (this folder), read in full.
- Box data: `S/m2/m16/kit-r3/reads/read-1.txt` (lines 1-120, 156-165, 194-240); `S/m2/m16/pathb-port/tie/compare.txt` (all 417 lines).
- Repo at `origin/m2/m16` (7a1b72cc) by `git show`: `docs/plan/09-milestones.md` (§1, §2.1, M2 and M4 exit lists, §5, §6), `docs/plan/10-quality.md` :154-158, `docs/plan/11-decisions.md` (D5, D11, D13), `docs/decisions-log.md` lines 4455, 4466, 5241, 6099, 6929; `git ls-tree origin/m2/m16 crates/`; `git grep -i hugepage origin/m2/m16 -- crates/`; `tools/bench/workloads/t0-branchy.js`.
- Code at 294e55eb by `git show`: `crates/ep9_vm/src/interp/ops.rs` (`cx_table`), `crates/ep9_vm/src/interp/slow/call.rs` :1288-1322, `crates/ep9_platform/src/set_arm.rs` :55-75.
- Orchestrator: OL rows M6-ORCH-1932 to -1947; `S/m2/plan-v21.md` §0-§2; `S/m2/routes.tsv` (rows A1H-JOIN, TEST-SPLIT, FUZZ-AARCH64-LINK, BESIDE-AA, HOST-TIE, NAMED-SET, MEGA-LEAN-DESIGN, LIST-FIT, JIT-LEAN-V2, TD-5, DEPS-BUMP).
- User rules: MEM, the owner's standing rule notes (14 files; names left out of this copy).
- Compute: `proj2.py` (python3 -I, stdlib) in the session scratchpad folder `d2`.
