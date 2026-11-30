# R2. The M2 gate and the read method (research for the M2 redesign, 2026-11-30)

Read only. Branch read: `origin/m2/m16` at 7a1b72cc (the SET-16 end row, `git log -1`). One research agent of workflow M2-REDESIGN (D M6-ORCH-1944).

**Marks.** **M** = measured (the source follows). **D** = derived (the math follows). **G** = guess.

**Short names.** PLAN = `docs/PLAN.md`; 09 = `docs/plan/09-milestones.md`; 10 = `docs/plan/10-quality.md`; 11 = `docs/plan/11-decisions.md`; DL = `docs/decisions-log.md` (row id, and the line at `origin/m2/m16`); LED = `docs/measurements/ab-null-ledger.tsv`; MR13 / MR15 = `docs/measurements/2026-11-26-m2-month13.md` / `2026-11-29-m2-month15.md`; R22 = `docs/research/22-m2-stuck-causes.md` (all files at `origin/m2/m16`). S = the orchestrator scratch root (not in the repo). RD1 = `S/m2/m16/kit-r3/reads/read-1.txt`; NL1 = `S/m2/m16/kit-r3/reads/null-ledger-read-1.tsv`; P21 = `S/m2/plan-v21.md`; GOF = `S/m2/gate-options-final.md`; U = `S/m2/usage.tsv`; OL = `S/m1m6/decisions.md`; FGF = `S/m2/m16/rec1/odds/fgf.py` + `fgf.out` (the registered odds run). APP = the script in the appendix (python3 -I, stdlib, fixed seeds; it reproduces every number of §3).

---

## 0. The answer in short

```
 THE GATE                                   THE READ METHOD                             THE RESULT
 item 3 linux-x64: TS >= 1.0x node --jitless   2 sessions, 62 pairs, read once             SET-15: MERGE word, stopped by the
 low ends jit 0.983/0.985, jitless 0.993/0.996 decision cell + M1-M6 + KILL + VOID          clause and the carry words
 (need x1.0040 .. x1.0173)                     + 14 guard cells (STRONG / WEAK)            SET-16: GUARD-FAIL (2 STRONG)
 not parity debt by the rules (§1.5)           + the merge-head clause F1c + 125 rules     same code, x1.06 on TS, 0 merged
        │                                              │                                          │
        └─ one merge of the x1.06 code very likely closes it on the old host (P21 §0.3)            │
                                                       └─ the guard is calibrated on A/A cells ────┘
                                                          A/A cells cannot show a one-off lever-cell jump
```

1. **Item 3 on linux-x64 cannot be parity debt under the rules as written** (M: 09:262-267 §5 is the "escape valve for M2 gate 2" only; 09:265 names the TS gate as a must-pass before M5; PLAN:244 says "one slow kernel"). It needs an owner product call, a plan edit, a root-cause ADR and a debt line (§1.5).
2. **The decision cell of the x1.06 code is solid.** Two reads of the same 10 binaries read 0.9390 [0.9360-0.9409] and 0.9417 [0.9376-0.9446]; Ir -6.4% (M: DL M15-P1-SET-VERDICT, DL:6819; RD1:43, :51, :160-161).
3. **Under A/A noise on ep9-x64 the guard almost never fails a null set.** 168 pooled null guard cells (12 pseudo-reads x 14) read 0.9921-1.0079: 0 above 1.010, 0 STRONG, 0 WEAK (D, APP §4). The registered odds (5.2% false GUARD-FAIL, 90.7% MERGE; DL M16-PRE-AB96, DL:6926) come from this kind of noise.
4. **A lever cell can jump; an A/A cell does not.** On the same binaries, raytrace jit read 0.9992 (SET-15) and 1.0127 (SET-16): z = +8.3 against A/A noise. The other 13 cells moved inside A/A noise (|z| <= 1.55) (D, APP §5). With 1 jump in 28 cell-reads, a set with no true cost reads GUARD-FAIL in about **22%** of reads (range 6-73%) (D on G, APP §6 model C).
5. **The 2 SET-16 cells.** t0-branchy jitless: likely a real small cost, about +0.66% (two-read estimate; under the 1.010 line), read high by +1.5 SE. raytrace jit: likely not a stable cost (not seen in SET-15; P / 0 1.0017; Ir of every BENCH-SET row moved +0.04% or less); the cause is not known (§3.5).
6. **Cost of one read** (SET-16): 2.33 box-h; 2 h 33 min of VM sessions inside 21 h 43 min of wall time (12%); 79 agents and 17.3 M tokens, of which the clause took 35 agents and 7.5 M tokens; 9 DL rows with 170 k characters (§4.1).
7. **The plan's own GUARD-FAIL line does not fit the failure.** Line (4) of M16-PRE-MONTH17 puts k and H first. k 8 keeps both STRONG cells (they are in the 8 F1 cells); H changes the host, not the lever-cell jump (D, §5.4).
8. **Options** (§5): a pre-registered confirm stage cuts the false GUARD-FAIL from about 22% to about 2% and keeps the power for a +1.5% cost (86-100%). The gate options R, W, M, C, H each trade a part of the claim for time.

---

## 1. The gate as written

### 1.1 The text

| Source | Words (short) | Mark |
|---|---|---|
| PLAN:8, :80 | Speed order: contracts (M0) -> T0 parity (M2 hard gate) -> T1 (M5) -> T2 (M7) -> v1 (M8) | M |
| PLAN:217 | M2: Octane-7 >= 1.33x QuickJS; v8-v7 >= 1.0x node --jitless; TS <= 2.8 s | M |
| 09:101-113 | 10 exit items. Item 3 (V12-D5): `octane/typescript`, 5 iterations, process wall time, class M. Mac: the high end of the interval of the gross time <= 2.8 s. Linux x64 gate host: >= 1.0x node --jitless | M |
| 09:66 | All exit items must hold. Speed gates hold on macOS arm64 and Linux x64; Windows x64 within 10% of Linux x64 | M |
| 10:154 | Verdict: median of paired ratios, order-statistic interval; pass = the whole interval on the pass side. V12-D6: both builds (jit, jitless) must pass | M |
| 10:157-158 (V12-D8, V13-D37) | No gate host exists, so a Linux x64 cell can only read "MARGINAL (no gate host): AGREE above" (both session intervals above the line, both builds). "AGREE below" and "NO AGREEMENT" block the M2 exit | M |
| P21 §10.1 (DL M16-PRE-SWITCH) | Month 16 moves the gate read to the Azure VM ep9-x64: 2 sessions in series, 31 rounds each; the switch fires when all 16 linux-x64 speed intervals read AGREE above | M |

### 1.2 The exit items per host, newest read

| # | Item | linux-x64: end Path B on `m13-p1`, 2 Cloudflare EPYC 9684X boxes, jit b1/b2, jitless b1/b2 (MR13:36-62) | mac-a64 (GW12c on `m10-p5`; DL M10-END-GW12C, DL:6206) | win-x64 (same) | linux-a64 (same) |
|---|---|---|---|---|---|
| 1 | Octane-7 >= 1.33x QuickJS | AGREE above: 1.895, 1.911 / 1.933, 1.938 | PASS | NO AGREEMENT | N/A |
| 2 | v8-v7 geomean >= 1.0x node --jitless | AGREE above: 1.155, 1.159 / 1.178, 1.183 | PASS | NO AGREEMENT | N/A |
| 3 | TS (x86 >= 1.0x node --jitless) | **NO AGREEMENT: jit 0.986 [0.983-0.992], 0.993 [0.985-1.005]; jitless 1.003 [0.993-1.012], 1.000 [0.996-1.006]** | PASS | NO AGREEMENT | N/A |
| 4 | G7 memory caps | holds: splay 0.798, 0.800 vs node cap 1.2; 1.279, 1.280 vs d8 cap 1.8 | PASS | PASS | PASS |
| 5 | test262 dirs, fast paths 0 mismatches | not read at this commit (exit-inputs run 46239005669 green, values not read; MR15:7) | PASS | PASS | PASS |
| 6 | splay >= 1.0x node --jitless | AGREE above: 1.115, 1.128 / 1.121, 1.132 | PASS | AGREE above | N/A |
| 7 | JetStream 3 M2 list runs | not read | NOT-RUN | PASS | PASS |
| 8 | Fuzzilli 500 CPU-h, 0 crashes | OPEN, 0 of 500 counted (MR15:46) | OPEN | OPEN | OPEN |
| 9 | P1, P2, P4 | not read | PASS | PASS | PASS |
| 10 | items 1-3, profiling on (jit) | NO AGREEMENT (= the jit item-3 cells) | PASS | NO AGREEMENT | N/A |
| D11 | items 1-3, jitless build | NO AGREEMENT (= the jitless item-3 cells) | PASS | NO AGREEMENT | N/A |

All M. No gate cell was read in months 14, 15 or 16: no set merged, so no end Path B ran (MR15:36-50; DL M16-P0-SET16-VERDICT). The mac, win-x64 and linux-a64 columns are older (`m10-p5`) and get re-read at the exit.

### 1.3 Item 3, the one engine cell

```
 TS vs node --jitless, x86 Path B (median [interval]; the line is the LOW END >= 1.000)      need (D: 1 / low end)
                    m10-p5   m11-p3   m12-p1                 m13-p1 (newest)
 jit     box 1      0.882    0.970    0.968 [0.961-0.982]    0.986 [0.983-0.992]  below       x1.0173
         box 2      0.885    0.974    0.980 [0.960-0.998]    0.993 [0.985-1.005]  straddles   x1.0152
 jitless box 1      0.942    0.972    0.985 [0.978-1.001]    1.003 [0.993-1.012]  straddles   x1.0070
         box 2      0.942    0.980    0.988 [0.981-0.998]    1.000 [0.996-1.006]  straddles   x1.0040
 source: MR13:69-87 (M). Since 11-26: no merge, no read.
 the x1.06 code: SET-16 read 0.9417 jitless, 0.9391 jit (RD1:43, :45); at the planning transfer t 0.63-0.66
 the low ends would read jit 1.027 / 1.029, jitless 1.035 / 1.038 on the OLD host (P21 §0.3, D on G)
```

**The host risk (G).** The gate read moved to ep9-x64, an AMD EPYC 9V45 (MR15:9). At `m12-p1` a GitHub Linux leg on the same CPU model read TS jit 0.945, jitless 0.959, while the Cloudflare 9684X boxes read 0.968-0.988 (M: GOF §1, from DL M12-END-D4; one run on a shared VM). If that gap of about 2-3 points still holds, the x1.06 code may not be enough for the jit cells on ep9-x64 (G). HOST-TIE (running now; OL M6-ORCH-1941) gives the ep9-x64 base.

**CPU time beside wall time (M: MR13:98).** At `m13-p1` TS against node --jitless in process CPU time read jit 1.013 / 1.019, jitless 1.032 / 1.025: AGREE above in both builds. "The wall gap is node's helper CPU": task-clock / wall is 1.040 for node and 1.011-1.012 for ep9.

### 1.4 What the gate protects (why T0 parity comes first)

```
 T0 + the compiler are linked in every build and mode (PLAN:76, :137; H5)
   ├─ JIT mode: T0 runs all cold code and records feedback for T1/T2
   │     slow T0 ─► every program starts slow; "the JIT sits on a slow base" (RK1, 10:218)
   │     item 10 checks T0 with profiling on (09:113)
   ├─ jitless mode ships in v1 (D11, 11:97): its top tier = baseline-AOT if K-A3, else M5c, else T0
   │     slow T0 ─► a slow shipped product when A3 and M5c fail
   └─ the AOT gates are set against T0: K-A3 baseline-AOT >= 1.3x T0 (PLAN:233); FV1 >= 1.6x T0 (PLAN:43)
 the evidence the plan gives: LibJS removed its JIT; Brimstone 0.89x (10:218-219, [R07])
 the rule: "No JIT tier that runs JS starts before T0 reaches V8-jitless parity" (09:4)
```

Where T0 stands now on x86 (M, §1.2): Octane-7 1.90-1.94x QuickJS (need 1.33x); v8-v7 1.16-1.18x node --jitless; splay 1.12-1.13x; memory 0.80x of node. TS: medians 0.986-1.003, low ends 0.983-0.996. **So T0 is past parity on 5 of 6 x86 speed items, and within about 1-2% on the TS workload** (D). R22 §0 (C1) puts the TS gap in x86 IPC at equal instructions, not in a missing mechanism. A gap of 1-2% on one workload on one host class is not the "slow base" of RK1, whose trigger was "Octane-7 < 1.0x QuickJS" (10:218) (G). The plan still made the gate hard by design; a change is an owner call.

### 1.5 The parity-debt rule and item 3

| Rule text | What it says about item 3 | Mark |
|---|---|---|
| PLAN:244 "one slow kernel becomes parity debt, cleared by M5 exit" | "kernel" = one of the 7 v8-v7 kernels; TS is a workload, not a kernel | M |
| 09:105 (item 2) "Each of the 7 >= 0.8x, or it becomes parity debt (§5)" | debt is the exit for the per-kernel floor of item 2 only | M |
| 09:262 §5 title "Parity-debt rule (escape valve for M2 gate 2)" | gate 2 only | M |
| 09:265 §5.2 "M5 may start only if the 7-kernel geomean, Octane-7, TS-workload and memory gates all pass" | **names the TS gate as a must-pass**: debt cannot cover it | M |
| 09:266 §5.3 "The owner may override" | about debt not cleared by M5 exit; it does not create debt for another item | M |
| 10:219 RK2 "One kernel blocks M2 forever" -> parity-debt rule | kernel only | M |
| DL M7-PLAN-D35 (DL:4487) | parity-debt ADRs come only at M2 exit | M |
| DL M9-PLAN-D14 (DL:5237) | the one applied case: raytrace (an item-2 kernel near 0.8) | M |
| 10:157 (V13-D37) | NO AGREEMENT and AGREE below block the M2 exit | M |
| DL M11-PRE-OPTION-R (DL:6099) | a registered text for the jit half of item 10, "NOT adopted"; the owner can adopt it by one DL row | M |
| R22 §7.1, GOF §2 | option W ("waiver + parity debt, 09 §5 form") and M ("move the x86 TS half to M5 exit") are owner product calls | M |

**Answer: no.** By the existing rules item 3 on linux-x64 cannot be carried as parity debt (D from the rows above). To carry it, all of these are needed:

```
 1 owner DL row (product call)  ─► extends 09 §5 to item 3 on x86 hosts; edits 09:265 and PLAN:244
 2 a root-cause ADR             ─► names the mechanism: x86 IPC at equal instructions (R22 C1), the jit layout draw (R22 C2),
                                    node helper-thread CPU in wall time (MR13:98)
 3 a debt line, before data     ─► e.g. "low ends >= 0.98 in both builds and sessions" (G), so the debt has a floor
 4 a due point                  ─► M5 exit, read in the jitless build (09 §5.3 form)
 5 the status words             ─► "M2 exit with x86 TS parity debt", never "PASS"; items 8, 5, 7, 9 and the mac cells still hold
```

---

## 2. The A/B read method

### 2.1 One read, as a flow

```
 month plan row (rule 93 form)  ─► AB96 (tau, odds)  ─► BOX (counts, kit)  ─► PREREG (all lines, before data)
                                                                                   │
 F1C-NULL (base, 42 row-builds) ─► CLAUSE F1c (R vs M, 2 readers, before session 1) ─┤ FAIL: no session
                                                                                   ▼ PASS
 session 1 (ep9-x64, 1 warm + 31 rounds, arms 0 S P 0', 2 builds) ─► session 2 (same) ─► pooled read ONCE (62 pairs)
                                                                                   │
   word order:  VOID ──► GUARD-FAIL ──► MERGE ──► KILL ──► ONE MORE BOX
                 │          │             │          │         └─ 1 more session, read on 93 pairs (rule 117: not when M4 is dead)
                 │          │             │          └─ TS > 0.990 and low end > 0.980 in both layout forms
                 │          │             └─ M1-M6 hold and no LEVER cell WEAK ─► merge, tag, G8, gate read (switch)
                 │          └─ any STRONG guard cell (2 sessions) ─► END ROW: no merge, no re-read this month
                 └─ A/A interval misses 1.000 / switch line / box check ─► 1 rerun; 2nd VOID = NO READ
   then: the null cells (A/A, IDENTITY) go to the ledger at the month close
```

### 2.2 The lines

| Part | Line | Source (M) |
|---|---|---|
| Arms | arm 0, S (the set), P (a part), 0' (A/A) in one binary; switch `EP9_SET_ARM`; every arm sets the variable, so the environment size is equal | DL M13-PRE-AB93 (DL:6487); RD1:9 |
| Pair | arm X / arm 0 in one session, row, build, form, round; O16: the mean of 2 runs per arm on LEVER rows | AB93 |
| Interval | order statistics: sorted pairs 23 and 40 of 62; 10 and 22 of 31 | AB93 |
| Decision cell | octane-typescript, jitless, aligned, wall, S / 0 | AB93; RD1:42 |
| MERGE | M1 median <= 0.990; M2 interval wholly below 1.000; M3 (on ep9-x64: M3-IR, cachegrind Ir <= 0.990); M4 each session < 1.000; M5 jit TS <= 1.000; M6 default-form TS jitless <= 1.000; and no LEVER cell WEAK | AB93; RD1:48-55 |
| KILL | TS jitless median > 0.990 and low end > 0.980, in both layout forms | AB93; RD1:56-58 |
| VOID | (1) A/A TS jitless 0' / 0 of session 1 (n 31): the interval misses 1.000; (2) the switch line (TS allocated bytes S < 0); (3) a box check fails | AB93; RD1:38-40 |
| Guard cells | k 14 = 7 rows x 2 builds: t0-branchy, deltablue, raytrace, richards, splay, octane-splay, earley-boyer; **all LEVER** (O4: the cache lookup and the source hash run on every row, so no IDENTITY proof exists) | DL M15-PRE-AB95 (DL:6750); RD1:7, :60 |
| Levels | **STRONG**: median > 1.010 and sorted pair R > 1.000, R = largest r with P(Bin(n,1/2) <= r-1) <= 0.025 / k (R 20 of 62 at k 14). **WEAK**: median > 1.010 and low end > 1.000, not STRONG | AB93; RD1:60 |
| Guard words | 2 sessions: any STRONG = GUARD-FAIL; a WEAK LEVER cell = ONE MORE BOX. 3 sessions: STRONG or WEAK LEVER = GUARD-FAIL | AB93 |
| Clause F1c | before session 1, merge head M vs read code R: (1a) exact bytecode, facts, GC count, kinds; (1b) P-sig exact; (1c) a conservative-stack root class <= C = max(96 B, 3x null); (1d) counts within b; (2) abs(dIr - d) <= B = 1e-4 on 33 cells; (3) GC counts +-1. Two independent readers; PASS only if both say PASS | DL M16-PRE-AB96 (DL:6926) |
| Null ledger | each A/A and IDENTITY cell, with its sorted pairs, goes to LED at the month close; 92 + 32 = 124 cells | AB93 (G-7); DL M16-P0-SET16-VERDICT (DL:6938) |
| tau | the Q-form spread of null medians beyond their own noise; record 0.0031 (92 cells). **It feeds only the odds prints (rules 104, 105), never a word line** | DL M14-PRE-AB94 (DL:6622); AB96 |
| Rules 104, 105 | each line prints its false-word rate on null data; a rate above 20% is an open "plan finding", and the line stays | AB93; AB96 |
| Rule 13 | Ir cap: no BENCH-SET row above +1.0%; Ir is never a merge reason | AB93; RD1:236 |
| Rule 96, read once | all lines fixed before data; no text after data releases a merge; "a read that is made again until it passes is not a read" | AB93; P21 §4.6 |

### 2.3 The guard line over time: odds said, words read

| Month | Guard form | Odds of a false GUARD-FAIL for a lever with no cost (as registered) | Read | Guard result (M) |
|---|---|---|---|---|
| 12 | pooled median > 1.010 on any guard row | 59-80% (k 14) (DL M13-PRE-AB93, computed after month 12) | WIDE-SET | GUARD-FAIL: t0-loop jit 1.0155 [1.0016-1.0245]; Ir +0.382% on that row, so likely a real cost (DL M12-P2-WIDE-VERDICT, DL:6370) |
| 12 | same | 59-81% | GC-BUDGET | NOT RUN because of these odds (DL M12-P1-GC-NOT-RUN, DL:6371) |
| 13 | F1: classes + STRONG / WEAK | 24-26% at tau 0.0057 | GC-BUDGET | MERGE; richards jit 1.0179 and octane-splay jitless 1.0118 were above 1.010 but not STRONG (DL:6521) |
| 13 | F1 | same | WIDE-FIX | ONE MORE BOX: WEAK raytrace jit 1.0113 [1.0008-1.0224] (and M1 failed); session 3 not bought (DL:6525) |
| 14 | F1b | 36.6% (all LEVER, k 14, Cloudflare spreads) | ALLOC-SET | NOT RUN by the price floor (DL:6660) |
| 15 | F1b | 36.6% (not computed for ep9-x64) | SET-15 read 2 | 0 STRONG, 0 WEAK (DL:6819) |
| 16 | F1b | **5.2%** (ep9-x64 spreads, tau 0.0031); MERGE odds 90.7% | SET-16 | **GUARD-FAIL: t0-branchy jitless 1.0100, raytrace jit 1.0127 STRONG** (RD1:65, :74) |

Lever reads with a guard cell above 1.010 (all forms, 2-session pooled): WIDE-SET 1 (t0-loop jit), GC-BUDGET 2 (richards jit, octane-splay jitless), WIDE-FIX 1 (raytrace jit), SET-15 0, SET-16 2 = **6 of 62 lever guard cells** (M, the rows above; k 10 + 14 + 10 + 14 + 14 = 62, D). Null pooled cells on ep9-x64: 0 of 168 (§3.3). Lever cells cross the line far more often than null cells (D). Some of those are real costs (WIDE-SET t0-loop); the null data cannot tell which.

---

## 3. Calibration with numbers

### 3.1 The null ledger: 124 cells

Inputs (M): LED lines 2-93 (92 cells) + NL1 (32 cells, SET-16, sessions ep9-x64-m16-set-1 and -2). Cloudflare 9684X: 60 cells (50 one-session A/A, n 29-31; 10 two-session IDENTITY, n 60-62). ep9-x64: 64 one-session A/A cells (n 31), 4 sessions on 2 days.

| Set of null cells | N | sd of ln median | range of medians | above 1.010 | interval misses 1.000 | tau (Q form) |
|---|---|---|---|---|---|---|
| all | 124 | 0.0068 | 0.9773-1.0302 | 6 | 5 | **0.0022** (Q 184.2) |
| Cloudflare | 60 | 0.0093 | 0.9773-1.0302 | 6 | 2 | 0.0051 (Q 95.9; registered 0.0051) |
| ep9-x64 | 64 | **0.0027** | 0.9913-1.0050 | **0** | 3 | **0.0011** (Q 88.4) |
| (check) the 92 repo cells | 92 | - | - | - | - | 0.0031 (Q 143.3; registered 0.0031, Q 142.7) |

D, APP §1-§2. My Q-form code gives the registered values to 4 places (tau) and within 0.6 (Q), so the method matches. Line (7) of DL M16-PRE-MONTH17 (P21 §10.2) says tau of record moves to the host value when the ledger holds 60 or more ep9-x64 cells from 2 reads on 2 days. It now holds 64 from 2 reads on 2 days, so tau of record becomes **0.0011** for plan v22 (D). The ep9-x64 noise is about 3.5x smaller than the Cloudflare noise (0.0027 against 0.0093, D).

### 3.2 The pair-R statistic

For a one-session cell (n 31) at k 14, R = 8 (D: binomial, APP §3). The 8th sorted pair:

| Host | cells with pairs | pair 8 range | median | sd ln | above 1.000 |
|---|---|---|---|---|---|
| Cloudflare (month 13) | 16 | 0.9574-0.9944 | 0.9732 | 0.0117 | 0 |
| ep9-x64 | 64 | 0.9765-0.9983 | 0.9920 | 0.0042 | 0 |

D, APP §3. The 42 oldest cells have no pairs ("not kept"). The two 2-session IDENTITY cells of month 13 (n 62) have pair 20 at 0.9824 and 0.9879 (M: LED:60-61).

### 3.3 Pooled null guard cells on ep9-x64 (no model)

The 4 ep9-x64 A/A sessions give 6 session pairs; each pair, in both directions (0'/0 and 0/0'), is one null read of 14 guard cells with n 62: **168 null guard cells** (D, APP §4).

```
 bin of the pooled median   168 null cells (A/A, both directions)   the 14 SET-16 S/0 guard cells (RD1:62-101)
 0.990-0.995                  2                                      4  splay jit, splay jitless, octane-splay jit, octane-splay jitless
 0.995-1.000                 82                                      3  raytrace jitless, richards jitless, earley-boyer jitless
 1.000-1.005                 82                                      4  deltablue jit, deltablue jitless, richards jit, earley-boyer jit
 1.005-1.010                  2                                      1  t0-branchy jit 1.0056
 above 1.010                  0  (the largest is 1.0079)             2  t0-branchy jitless 1.0100 STRONG, raytrace jit 1.0127 STRONG
 sd ln 0.0021; STRONG 0; WEAK 0                                      (the 4 low splay cells are a real gain: they repeat in SET-15)
```

D, APP §4 (the null bins are symmetric by the 2 directions). **No null read on this host comes near the guard line.** The largest of 14 medians per null read is 1.0020-1.0079.

### 3.4 The chance of at least one STRONG cell in a set with no true cost

The model, stated: a read = 14 guard cells x 2 sessions x 31 pairs; the levels of §2.2 (R 20, interval rank 23). The pairs of a session come from one of 3 noise forms:

- **A (A/A physics):** each session draws 31 values from the ep9-x64 A/A residuals of that row-build (124 values: the 4 sessions, each centred on its own median), plus one session offset N(0, tau).
- **B (the registered ksim form, FGF):** normal pairs with the sd from the A/A interval widths, plus **one offset per cell and read** N(0, tau), shared by both sessions.
- **C (lever-cell jump):** form A with tau 0.0011, plus a jump of +-1.34% that hits a cell in a read with chance p (or +-2.6% in one session with chance p per session). p is fitted to the one jump of §3.5: 1 of 28 cell-reads (95% range 0.0009-0.183, D: Clopper-Pearson), or 1 of 56 cell-sessions (0.0005-0.096).

| Form | tau or p | P(>= 1 STRONG of 14), F1b | with the confirm stage of §5.1 |
|---|---|---|---|
| A | tau 0.0011 (host value) | 0.00% | 0.00% |
| A | tau 0.0022 (all 124) | 0.23% | 0.00% |
| A | tau 0.0031 (record) | 0.63% | 0.03% |
| B | tau 0.0011 | 0.07% | 0.00% |
| B | tau 0.0031 | 3.5% (registered: 4.8% on 2 sessions, 5.2% final; FGF) | 1.4% |
| B | tau 0.0051 | 35.1% (registered 36.6-38.5%) | 27.5% |
| **C, per read** | **p 1/28** | **21.8%** | **1.7%** |
| C, per read | p 0.010 / 0.183 | 6.5% / 72.8% | 0.3% / 13.8% |
| C, per session | p 1/56 | 14.4% | 0.2% |
| C, per session | p 0.095 | 56.0% | 8.6% |

D, APP §6 (3,000 reads each; seed 11). Form B with my 4-session widths reads a little lower than FGF, which used the 2 month-15 sessions only. **Forms A and B cannot reach the SET-16 result: at tau 0.0011 both give well under 1%.** Only form C, a jump that the A/A cells never show, gives odds near what the 2 reads of the same code showed (1 GUARD-FAIL in 2 reads).

**Power (D, APP §7; form A, tau 0.0011).** One guard cell with a true cost; % of reads with GUARD-FAIL, F1b / confirm stage:

| Cell | +0.5% | +1.0% | +1.5% | +2.0% |
|---|---|---|---|---|
| t0-branchy jitless (the noisiest) | 6.1 / 2.3 | 40.7 / 34.3 | 85.7 / 85.5 | 99.1 / 99.1 |
| raytrace jit | 0.1 / 0.0 | 38.4 / 24.3 | 100 / 100 | 100 / 100 |
| deltablue jit | 0.1 / 0.0 | 55.4 / 43.3 | 100 / 100 | 100 / 100 |

The guard is a "+1.5% or more" detector. It catches +1.0% in about half the reads and +0.5% almost never (D).

### 3.5 The 2 STRONG cells of SET-16: likely real?

**The replicate.** SET-15 read 2 and SET-16 read 1 ran **the same 10 binaries** on the same VM type ("10 of 10 lines equal", DL M16-P0-SET16-VERDICT). So the 14 guard cells were read twice (M: DL:6819 for SET-15; RD1:62-101 for SET-16). SE = the sd of a pooled 2-session median under form A (D, APP §5).

| Cell | S/0 SET-15 | S/0 SET-16 | d (ln) | SE | z = d / (sqrt 2 x SE) |
|---|---|---|---|---|---|
| t0-branchy jit | 1.0033 | 1.0056 | +0.0023 | 0.0018 | +0.89 |
| **t0-branchy jitless** | 1.0032 | **1.0100** | +0.0068 | 0.0033 | **+1.46** |
| deltablue jit / jitless | 1.0020 / 1.0001 | 1.0025 / 1.0002 | +0.0005 / +0.0001 | 0.0012 / 0.0011 | +0.29 / +0.07 |
| **raytrace jit** | 0.9992 | **1.0127** | +0.0134 | 0.0012 | **+8.25** |
| raytrace jitless | 0.9989 | 0.9971 | -0.0018 | 0.0015 | -0.83 |
| richards jit / jitless | 1.0017 / 1.0010 | 1.0009 / 0.9994 | -0.0008 / -0.0016 | 0.0016 / 0.0019 | -0.36 / -0.59 |
| splay jit / jitless | 0.9877 / 0.9883 | 0.9905 / 0.9907 | +0.0028 / +0.0024 | 0.0015 / 0.0021 | +1.38 / +0.83 |
| octane-splay jit / jitless | 0.9911 / 0.9886 | 0.9913 / 0.9902 | +0.0002 / +0.0016 | 0.0016 / 0.0018 | +0.09 / +0.63 |
| earley-boyer jit / jitless | 0.9996 / 1.0015 | 1.0038 / 0.9994 | +0.0042 / -0.0021 | 0.0019 / 0.0014 | +1.55 / -1.04 |

D: 13 of 14 cells move inside A/A noise; the extra lever sd of those 13 is 0.0006 (method of moments). raytrace jit alone adds an sd of 0.0026 to the family. The splay gain (0.988-0.991) repeats in both reads, so a real effect does repeat on this host.

**Attribution (M: RD1:198-211).** P / 0 (the 3 month-14 members) reads t0-branchy jitless 1.0011 [0.9954-1.0132] and raytrace jit 1.0017 [0.9998-1.0049]. So any cost on these 2 cells comes from the 2 new members, CHARCODE and TO-BOOL (S minus P) (D: 1.0100 / 1.0011 = 1.0089; 1.0127 / 1.0017 = 1.0110). TO-BOOL changes the ToBoolean handler, which a branchy kernel runs a lot (G).

**Instructions (M: RD1:236).** Rule 13: the worst BENCH-SET row Ir change is +0.0373% (jit) and +0.0388% (jitless) on x64. BENCH-SET has the t0-* rows and the 7 v8-v7 kernels (10:82). So neither cell has an instruction cost above +0.04% (D). A real wall cost there must be a micro-architecture cost (branches, cache, layout of the hot path), the class of R22 C1 (G).

```
 t0-branchy jitless   SET-15 1.0032 ──┐ two-read geomean 1.0066 (D); both reads above 1.000, both builds above 1.000
                      SET-16 1.0100 ──┘ form A: P(STRONG) is 0.01% at a true 0, 4.4% at +0.45%, 10.3% at +0.66% (D, APP §8)
                      ─► likely REAL and SMALL (about +0.4 to +0.9%, G), under the 1.010 line; read high by +1.5 SE
 raytrace jit         SET-15 0.9992 ──┐ two-read geomean 1.0059 (D); no constant true cost fits both reads (z +8.3)
                      SET-16 1.0127 ──┘ the S/0 interval 1.0016-1.0259 is about 2-3x the width of an A/A cell (RD1:74; NL1)
                      ─► likely NOT a stable cost; a one-off jump in one read (one session, or a two-mode arm S)
                         the read prints no per-session guard value, so the cause cannot be seen (§6)
```

Note: raytrace jit was also the WEAK cell of WIDE-FIX (1.0113, DL:6525) and read 1.0090 in WIDE-SET (DL:6370), with other levers (M). It may be a row with a jump-prone arm effect (G).

### 3.6 Why the registered odds missed

The registered model (FGF) took its noise from A/A cells. An A/A cell compares 2 arms that run the same code paths. A lever arm runs other code paths, other allocation and other GC timing (TS allocated bytes S / 0 = 0.88; raytrace jit arm S allocated bytes +75 KB over arm 0; RD1:213, :219). So A/A noise is a **lower bound** for lever-cell noise (D). The odds print (5.2%, MERGE 90.7%) was right for form A/B noise and wrong for this read. The jump class has 1 event in 28 cell-reads on this host: too few for a firm rate, enough to say the lower bound is not the rate (D).

---

## 4. The cost of the method, and what it blocked

### 4.1 Cost per read

| Measure | SET-16 read (2026-11-29 18:08 to 11-30 15:51 +0800) | SET-15 read 2 | Cloudflare reads (months 11-13) |
|---|---|---|---|
| box-h | **2.33** (M: DL:6938) | 2.46 for 3 sessions (one VOID) (M: MR15:264) | 1.43-2.62 per 2-box read (M: DL:6109, :6119, :6370, :6521; MR13:110) |
| VM session time | 76 + 72 min (M: DL:6938) | 72 + 71 min + a VOID (M: DL M16-PRE-BOX) | boxes ran in parallel |
| wall, the 2 sessions | 2 h 33 min, 12:19 to 14:52 (M: OL M6-ORCH-1934, -1938) | - | about 1-1.5 h (G) |
| wall, plan accept to end row public | **21 h 43 min** (D) | 51 h 18 min, cut 11-27 06:38 to read 11-29 09:56 (D; a usage stop of about 6 h inside, MR15:31) | - |
| share of wall in timed sessions | **12%** (D: 2.55 / 21.7) | - | - |
| agents, tokens | **79 agents, 17.3 M tokens** in 18 workflows (D: U, the labels STEP0-PREP, MH18, PREP-FIX-R1, CLAUSE-*, PRE16-*, ROW0-RECORDS, SET16-REC1-PRE, REC1-FILL, REC1-COMMIT, BOX1-READY, VERDICT-*) | M15-P1: 117 agents, 23.4 M tokens, incl. 2 member roles (M: MR15:279) | month 13: 147 agents, 24.6 M tokens for 2 reads + work (M: MR13:241) |
| of which the merge-head clause | **35 agents, 7.5 M tokens** (D: U, 8 workflows) | the clause stop + the carry: about 3 M (G) | none (a 1-line Ir check) |
| plan rows for the read | plan v21: 9 agents, 2.35 M tokens (D: U) | plan v20 | - |
| DL rows | **9 rows, 169,786 characters** (D: AB96, G8, SWITCH, MONTH17, BOX, PREREG, MH-CLAUSE, VERDICT, PICK; DL:6926-6939) + 29 plan rows | 6 rows + the carry rows | 2-3 rows per read |
| read text | 240 lines + 32 null lines (M: RD1, NL1) | 240 lines | about 150 lines |

### 4.2 Every A/B read of months 11-16, and what stopped it

| Month | Set | Host | Decision cell (TS jitless S / 0) | Word | What stopped it | Gain lost |
|---|---|---|---|---|---|---|
| 11 | LDAR-ELIDE | CF | arm 2: 0.9587 [0.9518-0.9687] | MERGE | - | merged x1.043 |
| 11 | K2 REG-SLOT | CF | 1.010 [1.003-1.023] | KILL | a real slowdown (correct) | - |
| 11 | STAR-DST | CF | 0.9876 (3 sessions) | MERGE on read 2 | read 1 ONE MORE BOX (cycles 0.9890 vs 0.988) | merged x1.013 |
| 12 | WIDE-SET | CF | 0.9775 [0.9712-0.9895] | GUARD-FAIL | guard: t0-loop jit 1.0155, Ir +0.382% (likely real) | x1.023 |
| 12 | GC-BUDGET | - | - | NOT RUN | the odds of the guard (59-81%) | x1.022 for 1 month |
| 13 | GC-BUDGET | CF | 0.9782 [0.9711-0.9865] | MERGE | the merge-head line read FAIL on noise; merged by a call | merged x1.022 |
| 13 | WIDE-FIX | CF | 0.9930 [0.9783-1.0012] | ONE MORE BOX | M1 failed + WEAK raytrace jit; session 3 not bought | x1.007 |
| 14 | ALLOC-SET | - | model x1.0147 | NOT RUN | the price floor x1.015 | x1.015 (est.) |
| 15 | SET-15 | ep9-x64 | 0.9390 [0.9360-0.9409] | MERGE, then NOT MERGED | the clause line (1) (a stale stack word, C1 class) and the carry words (an orchestrator row error, MR15:117-147) | **x1.065** |
| 16 | SET-16 | ep9-x64 | 0.9417 [0.9376-0.9446] | GUARD-FAIL | guard: 2 STRONG cells (§3.5) | **x1.062** |

All M (DL rows of §2.3 and §4.1; MR13:107-110; MR15:1-117). Counts (D):

- **5 reads had a decision-cell gain of x1.015 or more**: LDAR, WIDE-SET, GC-BUDGET (m13), SET-15, SET-16. **2 merged; 3 were stopped by the method**, not by a proven engine cost on TS: the guard 2 times (WIDE-SET likely right, SET-16 likely wrong) and the clause and carry words 1 time.
- 2 more sets never got a box: GC-BUDGET m12 (by the guard odds; it later merged at x1.022) and ALLOC-SET (by the floor).
- **The same x1.06 code has waited since the SET-15 cut, 2026-11-27 06:38**: 2 reads, both with a MERGE-level decision cell, 0 merges (M).
- What worked (R22 D2: a 2-box pooled time read before a merge): 3 merges in months 11-13, an A/B product of x1.080 (D: 1.043 x 1.013 x 1.022), and the x86 jitless TS cell moved from 0.942 to 1.000-1.003 (M: MR13:84-87). What did not hold: R22 D5 (cut the template). Months 14-16 took 16-37 M tokens each (D: U) and merged no speed lever; the rule numbers reach 125 (M: DL:6926).

---

## 5. Options

Each option says what it risks: a **false parity claim** (the status says parity, a user sees slower), or a **hidden regression** (a real cost passes the guard). Who decides: "owner" = a product call (R22 §7.1, rule 104 for a weaker guard); "orchestrator" = a month-plan row before data (rule 93: the form changes only in a month plan, from the null ledger).

### 5.1 The read method

| ID | Option | Saves | Risk | Who |
|---|---|---|---|---|
| **M-1** | **Confirm stage**, registered for the next set: if 2 sessions give GUARD-FAIL by STRONG cells only and M1-M6 hold, run 2 more sessions; read once on 124 pairs; GUARD-FAIL only if a cell is STRONG at R 46 of 124 (k 14); else read the MERGE lines on 124 pairs | false GUARD-FAIL from a jump 21.8% -> 1.7% (form C, p 1/28); 72.8% -> 13.8% at p 0.183 (D, §3.4) | hidden regression: a true +1.0% is caught in 24-43% of reads, not 38-55%; +1.5% unchanged (86-100%) (D, §3.4). Cost +2.33 box-h and about 2.6 h, only on a trigger | orchestrator |
| **M-2** | **Print per-session guard values** and a two-mode check for each guard cell (kit change only) | tells a session jump from a cost; no more guessing as in §3.5 | none | orchestrator |
| M-3 | **Pool the 2 reads of the same code** (SET-15 read 2 + SET-16 read 1) as one 4-session read, one time. Estimate: t0-branchy jitless 1.0066, raytrace jit 1.0059 (D: geomean of 2 medians; the true pooled cell needs the pair files) -> no cell above 1.010; TS 0.939-0.942 | the merge now; the gate read can start this month | breaks "read once" and rule 96 (P21 §4.6): a choice after data, so a moved goal post unless the owner says so; hidden regression: t0-branchy about +0.4-0.9% (G), raytrace jit unexplained | **owner only** |
| M-4 | Net guard: geomean of the 14 guard cells <= 1.003, and each cell STRONG only above 1.020. SET-16: geomean 0.9996 -> pass (D) | false fails from one cell | hidden regression: a 1.0-2.0% cost on one row passes | owner (a weaker guard) |
| M-5 | k 8 (the owner item of AB95 / P21 §10.2) | nothing for SET-16: both STRONG cells are in the 8 F1 cells, and R stays 20 (D, §5.4) | drops the splay and earley-boyer guard rows | owner |
| M-6 | tau of record -> 0.0011 (due by M16-PRE-MONTH17 line (7), D §3.1) | a correct odds print | none; it changes no word line | orchestrator (already ordered) |
| M-7 | The clause F1c as a CI job (the 2 readers as code, no agent reads) | about 40% of the tokens of a read (7.5 of 17.3 M, D) | a reader bug passes a bad head; keep the 2-reader pair | orchestrator |
| M-8 | One PREREG row and one VERDICT row per set, from a fixed template | most of the 21.7 h wall that is not timed sessions (G) | a missed record defect | orchestrator |
| M-9 | Read SET-17 = the same code again under F1b (the current path) | no rule change | a false GUARD-FAIL again in about 22% (G; range 6-73%); at least 1 more month | orchestrator |

### 5.2 The gate

| ID | Option | Saves | Risk | Who |
|---|---|---|---|---|
| G-K | Keep as written (the default of P21) | the hard gate stays true | no date: it needs a merged x1.03-x1.06 and a pass on the new host; on 9V45 the need may be larger (G, §1.3) | - |
| G-R | Adopt the registered option R (DL:6099; one DL row): the jit half reads t(jit) / t(jitless) <= 1.03 in the same rounds, after jitless passes; `m13-p1` pair 1.016 / 1.009 (P21 §10.2) | the binding jit cells (1.5-1.7 points of need) | the jit build claim becomes "within 3% of jitless", not ">= node --jitless"; low product risk, because JIT mode runs T1/T2 above T0 (G). Must answer the 2 open points of GOF §2 (jit half of item 3 too? median or interval?) | owner |
| G-W | x86 TS parity debt (the 5 steps of §1.5) | the M2 engine gate now; the tail stays (item 8: 16-43 h on ep9-x64, P21 §0.4 item 6) | **false parity claim** in wall time on x86: low ends 0.983-0.996 on 9684X (M), maybe 0.95-0.97 on 9V45 (G); RK1 small (other x86 speed items 1.12-1.94x, M) | owner |
| G-M | Move the x86 TS half to M5 exit (R22 §7.1 M) | same as W | same as W for the M2-M5 time; at M5 only the jitless half keeps a meaning | owner |
| G-C | Read item 3 in process CPU time (or both, pass on CPU) | passes today on 9684X: CPU jit 1.013 / 1.019, jitless 1.032 / 1.025 (M: MR13:98) | **false parity claim** for wall time: users see wall time, and node's helper threads are real; a change after data is a moved goal post | owner |
| G-H | A bare-metal gate host | removes "MARGINAL (no gate host)"; lower noise | may read lower or higher; does **not** fix the lever-cell jump (the A/B runs on ep9-x64 anyway); money and 1-2 agent-days (GOF §2) | owner |

### 5.3 How the options fit together

```
 the x1.06 code (2 reads, TS 0.939 / 0.942, 12-13 of 14 guard cells repeat)
   ├─ owner says "M-3"  ─────────► merge now ─► switch read on ep9-x64 (base = HOST-TIE) ──┐
   ├─ orchestrator: M-1 + M-2 (+ M-6, M-7, M-8) in plan v22 ─► SET-17 = same code ─────────┤ false GF about 2% (G)
   └─ nothing new (M-9) ─► SET-17 under F1b ─► false GF about 22% (G; 6-73%) ──────────────┤
                                                                                           ▼
 the gate read on ep9-x64:  all 16 intervals AGREE above ─► branch E: counted fuzz (16-43 h), exit tail
                            jit cells below, jitless above ─► G-R closes it (owner)
                            jitless below too           ─► more levers (K), or G-W / G-M / G-C (owner), or G-H
```

### 5.4 What does not help with this failure

- **k 8** (M-5): t0-branchy and raytrace are 2 of the 4 F1 rows, so k 8 keeps both cells. R at k 8 is also 20 (D: binomial, 0.025 / 8), and pair 20 reads 1.0055 and 1.0005 (M: RD1:65, :74), so both cells read STRONG at k 8 too (D).
- **tau to the host value** (M-6): tau feeds only the odds print; no word line reads it (§2.2).
- **H** (G-H): a new host for the gate read does not change the A/B guard, and the A/A noise on ep9-x64 is already small (tau 0.0011).
- So line (4) of DL M16-PRE-MONTH17 ("GUARD-FAIL -> the status puts k and H first") does not match the measured cause (D).

---

## 6. Limits, not verified

1. **Per-session guard values and the S/0 pairs were not read** (the rules of this task: box data only RD1 and NL1). So a session jump and a two-mode arm S cannot be told apart for raytrace jit. M-2 fixes this for later reads; the orchestrator can read `out-1/`, `out-2/` now.
2. **The jump rate rests on 1 event in 28 cell-reads.** Its 95% range is 0.0009-0.183, so form C gives 0.6%-73% (D). The point value is a guess at the order of size, not a rate.
3. **The 4-session values of M-3 are geomeans of 2 medians**, not the median of 124 pairs (D, G for closeness).
4. **The 9V45 item-3 numbers** come from one GitHub leg at `m12-p1` (GOF §1), not from ep9-x64. HOST-TIE gives the real base.
5. **Arm order:** "random per round with a recorded seed" is in the Cloudflare-era PREREG rows (DL month 11-13); I did not check kit R3 code (not box data, but not needed for the numbers).
6. **Cost labels:** the token sums depend on my list of workflow labels in U (D, the list in §4.1).
7. **Form B** with my sd input reads 3.5% where FGF reads 4.8-5.2% at tau 0.0031 (other width input: 4 sessions against 2). The ordering of the forms does not change.
8. **"Likely real / not real"** in §3.5 are judgments on 2 reads (G); a third read of the same binaries, or the pair files, would settle them.

---

## Appendix. The script (python3 -I, stdlib only)

Run: `python3 -I r2-calib.py` (save the block first; it reads LED by `git show` and NL1 by path; about 10 s). Its output is the source of every D number in §3.

```python
# r2-gate calibration (stdlib only; python3 -I). Reads the repo ledger by git and the SET-16 null file.
import subprocess, random, statistics as st, itertools
from math import comb, log, exp, sqrt
REPO="<the ep9 checkout>"
NL1="S/m2/m16/kit-r3/reads/null-ledger-read-1.tsv"
led=subprocess.run(["git","-C",REPO,"show","origin/m2/m16:docs/measurements/ab-null-ledger.tsv"],capture_output=True,text=True,check=True).stdout.splitlines()
r1=open(NL1).read().splitlines()
def parse(lines):
    out=[]
    for l in lines[1:]:
        p=l.split("\t"); w=p[4].split()
        out.append(dict(month=p[0],kind=p[3],boxes=p[5],n=int(p[6]),med=float(p[7]),lo=float(p[8]),hi=float(p[9]),
            pairs=None if p[11]=="not kept" else [log(float(x)) for x in p[11].split(",")],row=w[0],build="jitless" if "jitless" in w else "jit",
            host="ep9-x64" if "ep9-x64" in p[5] else "cloudflare"))
    return out
C=parse(led)+parse(r1); assert len(C)==124
def med(v):
    v=sorted(v); n=len(v); return v[n//2] if n%2 else (v[n//2-1]+v[n//2])/2
def binrank(n,a):  # largest r with P(Bin(n,1/2) <= r-1) <= a
    best=0
    for r in range(1,n+1):
        if sum(comb(n,i) for i in range(r))/2**n<=a: best=r
    return best
L10=log(1.010)
# 1. tau, the Q form (M14-PRE-AB94 method, re-implemented)
rk={29:(9,21),31:(10,22),60:(22,39),62:(23,40)}; rng=random.Random(21); WS={}
for n,(a,b) in rk.items():
    W=[];M=[]
    for _ in range(20000):
        x=sorted(rng.gauss(0,1) for _ in range(n)); W.append(x[b-1]-x[a-1]); M.append(med(x))
    WS[n]=(st.mean(W),st.pstdev(M))
def tau_q(cs):
    y=[log(c["med"]) for c in cs]; se=[log(c["hi"]/c["lo"])/WS[c["n"]][0]*WS[c["n"]][1] for c in cs]; N=len(cs)
    Q=sum(a*a/(s*s) for a,s in zip(y,se)); f=lambda t: sum(a*a/(s*s+t*t) for a,s in zip(y,se))-N
    if f(0)<=0: return 0.0,Q
    lo,hi=0.0,0.1
    for _ in range(80):
        m=(lo+hi)/2; lo,hi=(m,hi) if f(m)>0 else (lo,m)
    return lo,Q
print("1. tau (Q form)")
for name,cs in (("repo 92",C[:92]),("old 60 cloudflare",C[:60]),("m15 32 ep9",C[60:92]),("all 124",C),("ep9 64",C[60:]),("m16 32 ep9",C[92:])):
    t,Q=tau_q(cs); print(f"   {name:18s} tau {t:.4f}  Q {Q:.1f}")
# 2. spreads of A/A medians
print("2. spread of null medians")
for name,cs in (("all 124",C),("cloudflare 60",C[:60]),("ep9-x64 64",C[60:])):
    y=[log(c["med"]) for c in cs]
    print(f"   {name:14s} sd ln {st.pstdev(y):.4f} mean ln {st.mean(y):+.4f} range {min(c['med'] for c in cs):.4f}-{max(c['med'] for c in cs):.4f} >1.010 {sum(c['med']>1.010 for c in cs)} interval misses 1.000 {sum(not(c['lo']<=1<=c['hi']) for c in cs)}")
# 3. pair-R of the one-session cells (n 31, k 14)
R31=binrank(31,0.025/14); R62=binrank(62,0.025/14); R124=binrank(124,0.025/14); LO62=binrank(62,0.025); LO124=binrank(124,0.025)
pr=[(c["host"],sorted(c["pairs"])[R31-1]) for c in C if c["pairs"] and c["n"]==31]
print(f"3. ranks: R(31,k14) {R31}, R(62,k14) {R62}, R(124,k14) {R124}, LO62 {LO62}, LO124 {LO124}")
for h in ("cloudflare","ep9-x64"):
    v=[x for hh,x in pr if hh==h]; print(f"   {h}: {len(v)} cells, pair {R31}: {exp(min(v)):.4f}-{exp(max(v)):.4f}, median {exp(med(v)):.4f}, sd ln {st.pstdev(v):.4f}, above 1.000: {sum(x>0 for x in v)}")
# 4. pooled pseudo-reads from the 4 ep9 A/A sessions
G=["t0-branchy","deltablue","raytrace","richards","splay","octane-splay","earley-boyer"]; RB=[(r,b) for r in G for b in ("jit","jitless")]
BX=["ep9-x64-m15-set-2","ep9-x64-m15-set-3","ep9-x64-m16-set-1","ep9-x64-m16-set-2"]
P={(c["boxes"],c["row"],c["build"]):c["pairs"] for c in C if c["boxes"] in BX}
def level(v,R,LO):
    v=sorted(v); m=med(v)
    return 2 if (m>L10 and v[R-1]>0) else (1 if (m>L10 and v[LO-1]>0) else 0)
ms=[];lv=[];mx=[]
for a,b in itertools.combinations(BX,2):
    for s in (1,-1):
        mm=[]
        for rb in RB:
            v=[s*x for x in P[(a,)+rb]+P[(b,)+rb]]; mm.append(med(v)); lv.append(level(v,R62,LO62))
        ms+=mm; mx.append(max(mm))
print(f"4. pseudo-reads: {len(mx)} reads x 14 = {len(ms)} null guard cells (n 62): medians {exp(min(ms)):.4f}-{exp(max(ms)):.4f}, sd ln {st.pstdev(ms):.4f}, above 1.010 {sum(m>L10 for m in ms)}, STRONG {lv.count(2)}, WEAK {lv.count(1)}; largest per read {exp(min(mx)):.4f}-{exp(max(mx)):.4f}")
# 5. the same-binary replicate: S/0 guard medians, SET-15 read 2 (DL M15-P1-SET-VERDICT) and SET-16 read 1 (read-1.txt:62-101)
m15={"t0-branchy":(1.0033,1.0032),"deltablue":(1.0020,1.0001),"raytrace":(0.9992,0.9989),"richards":(1.0017,1.0010),"splay":(0.9877,0.9883),"octane-splay":(0.9911,0.9886),"earley-boyer":(0.9996,1.0015)}
m16={"t0-branchy":(1.0056,1.0100),"deltablue":(1.0025,1.0002),"raytrace":(1.0127,0.9971),"richards":(1.0009,0.9994),"splay":(0.9905,0.9907),"octane-splay":(0.9913,0.9902),"earley-boyer":(1.0038,0.9994)}
RES={rb:[x-med(P[(bx,)+rb]) for bx in BX for x in P[(bx,)+rb]] for rb in RB}
rng=random.Random(5); SE={}
for rb in RB:
    mm=[]
    for _ in range(3000):
        v=[]
        for b in range(2):
            o=rng.gauss(0,0.0011); v+=[o+x for x in rng.choices(RES[rb],k=31)]
        mm.append(med(v))
    SE[rb]=st.pstdev(mm)
print("5. replicate (same 10 binaries): cell, S/0 SET-15, S/0 SET-16, d ln, SE of a pooled cell, z")
D=[]
for r in G:
    for i,b in enumerate(("jit","jitless")):
        d=log(m16[r][i])-log(m15[r][i]); z=d/(sqrt(2)*SE[(r,b)]); D.append((r,b,d,SE[(r,b)],z))
        print(f"   {r:12s} {b:7s} {m15[r][i]:.4f} {m16[r][i]:.4f} {d:+.4f} {SE[(r,b)]:.4f} {z:+.2f}")
sx=lambda rows: sqrt(max(0,sum(d*d-2*s*s for _,_,d,s,_ in rows)/len(rows)/2))
print(f"   extra lever sd: 14 cells {sx(D):.4f}; 13 cells (no raytrace jit) {sx([x for x in D if (x[0],x[1])!=('raytrace','jit')]):.4f}; |z|>3: {sum(abs(x[4])>3 for x in D)} of 14")
print(f"   2-read geomean: t0-branchy jitless {exp((log(1.0032)+log(1.0100))/2):.4f}, t0-branchy jit {exp((log(1.0033)+log(1.0056))/2):.4f}, raytrace jit {exp((log(0.9992)+log(1.0127))/2):.4f}")
print(f"   SET-16 geomean of the 14 guard medians {exp(st.mean(log(m16[r][i]) for r in G for i in (0,1))):.4f}; SET-15 {exp(st.mean(log(m15[r][i]) for r in G for i in (0,1))):.4f}")
# 6. simulations
SIG={rb: st.mean([log(c["hi"]/c["lo"]) for c in C if c["boxes"] in BX and (c["row"],c["build"])==rb])/1.0052 for rb in RB}
def sim(model,tau_box=0.0,tau_cell=0.0,pj=0.0,jkind="read",jsize=0.0,true=None,nread=3000,seed=1):
    rng=random.Random(seed); f1=f2=0
    for _ in range(nread):
        S=False; F=False
        for rb in RB:
            base=(true or {}).get(rb,0.0)+(rng.gauss(0,tau_cell) if tau_cell else 0.0)
            def sess(j):
                o=rng.gauss(0,tau_box)+base+j
                if model=="normal": return [o+rng.gauss(0,SIG[rb]) for _ in range(31)]
                return [o+x for x in rng.choices(RES[rb],k=31)]
            def J(): return ((1 if rng.random()<0.5 else -1)*jsize) if (pj and rng.random()<pj) else 0.0
            if jkind=="read": j=J(); a=sess(j)+sess(j)
            else: a=sess(J())+sess(J())
            if level(a,R62,LO62)==2:
                S=True
                if jkind=="read": j=J(); b=a+sess(j)+sess(j)
                else: b=a+sess(J())+sess(J())
                if level(b,R124,LO124)==2: F=True
        f1+=S; f2+=F
    return 100*f1/nread,100*f2/nread
print("6. P(>=1 STRONG of 14 | no true cost) and the confirm rule (fail only if the 4-session cell is STRONG), %")
for lab,kw in (("A per-session offset, bootstrap, tau 0.0011",dict(model="boot",tau_box=0.0011)),
               ("A per-session offset, bootstrap, tau 0.0022",dict(model="boot",tau_box=0.0022)),
               ("A per-session offset, bootstrap, tau 0.0031",dict(model="boot",tau_box=0.0031)),
               ("B ksim form (one offset per cell), normal, tau 0.0011",dict(model="normal",tau_cell=0.0011)),
               ("B ksim form (one offset per cell), normal, tau 0.0031",dict(model="normal",tau_cell=0.0031)),
               ("B ksim form (one offset per cell), normal, tau 0.0051",dict(model="normal",tau_cell=0.0051)),
               ("C jump per read 1.34%, p 1/28",dict(model="boot",tau_box=0.0011,pj=1/28,jkind="read",jsize=log(1.0134))),
               ("C jump per read 1.34%, p 0.010",dict(model="boot",tau_box=0.0011,pj=0.010,jkind="read",jsize=log(1.0134))),
               ("C jump per read 1.34%, p 0.183",dict(model="boot",tau_box=0.0011,pj=0.183,jkind="read",jsize=log(1.0134))),
               ("C jump per session 2.6%, p 1/56",dict(model="boot",tau_box=0.0011,pj=1/56,jkind="session",jsize=log(1.026))),
               ("C jump per session 2.6%, p 0.095",dict(model="boot",tau_box=0.0011,pj=0.095,jkind="session",jsize=log(1.026)))):
    a,b=sim(nread=3000,seed=11,**kw); print(f"   {lab:55s} F1b {a:5.2f}   confirm {b:5.2f}")
print("7. power: one cell with a true cost (bootstrap, tau 0.0011), % GUARD-FAIL: F1b / confirm rule")
for rb in (("t0-branchy","jitless"),("raytrace","jit"),("deltablue","jit")):
    out=[]
    for d in (0.005,0.010,0.015,0.020):
        a,b=sim(model="boot",tau_box=0.0011,true={rb:log(1+d)},nread=1500,seed=14); out.append(f"+{d*100:.1f}%: {a:5.1f}/{b:5.1f}")
    print(f"   {rb[0]}/{rb[1]:7s} "+"  ".join(out))
print("8. tail check: P(STRONG) and P(median >= obs and pair 20 >= obs) for the 2 SET-16 cells, form A, tau 0.0011, %")
rng=random.Random(7)
for rb,om,orr in ((("t0-branchy","jitless"),1.0100,1.0055),(("raytrace","jit"),1.0127,1.0005)):
    for tc in (0.0,0.0045,0.0066):
        hit=hs=0; N=20000
        for _ in range(N):
            v=[]
            for b in range(2):
                o=rng.gauss(0,0.0011)+log(1+tc); v+=[o+x for x in rng.choices(RES[rb],k=31)]
            v.sort(); m=(v[30]+v[31])/2
            hit+=(m>=log(om) and v[19]>=log(orr)); hs+=(m>L10 and v[19]>0)
        print(f"   {rb[0]}/{rb[1]:7s} true +{tc*100:.2f}%: P(STRONG) {100*hs/N:6.2f}   P(as seen or worse) {100*hit/N:6.3f}")
```
