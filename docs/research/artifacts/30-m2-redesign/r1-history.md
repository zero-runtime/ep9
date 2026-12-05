# R1: the M2 history and where the time went (months 7-16)

Date: 2026-11-30 (+0800). Project start 2026-10-20. M2 started 2026-11-06 (tag `m1-exit`).
Scope: read only. Sources were read by `git show origin/m2/m16:<path>`, `git log` on origin refs, and the scratch files named in the task. No box data except `kit-r3/reads/read-1.txt` and `reads/null-ledger-read-1.tsv`.

## Marks and short forms

| Mark | Meaning |
|---|---|
| **M** | measured: a file and line, or a command |
| **D** | derived: the math is shown |
| **G** | guess |

| Short form | File |
|---|---|
| MRn | `docs/measurements/2026-11-*-m2-month{n}.md` on `origin/m2/m16` |
| Rnn | `docs/research/nn-*.md` on `origin/m2/m16` |
| DL | `docs/decisions-log.md` on `origin/m2/m16` (row ids) |
| OL | `S/m1m6/decisions.md` (row ids M6-ORCH-n) |
| UL | `S/m2/usage.tsv` |
| RD1 | `S/m2/m16/kit-r3/reads/read-1.txt` |
| PVn | `S/m2/plan-v{n}.md` |
| scripts | `scratchpad/r1/{usage,ucls2,loops,permonth,gitstat,gitcrate,gitbytes,dlrows}.py` (python3 -I, stdlib) |

"The open cell" = M2 exit item 3 on linux-x64: octane-typescript (TS) wall time against `node --jitless`, ratio node / ep9, both builds (jit, jitless), 2 boxes. It passes when all 4 interval low ends are >= 1.000.

---

## 0. Verdict

```
 binding low end of the open cell (min of 4: jit/jitless x box 1/2), linux-x64 Path B; 1 char = 1 point
 m7  end 11-11  0.740 |##########################  gap 26.0
 m8  end 11-16  0.863 |##############              gap 13.7   <- 9 merged levers (Ir-gated)
 m9  end 11-19  0.873 |#############               gap 12.7   <- ~12 merged levers (Ir-gated)
 m10 end 11-21  0.875 |#############               gap 12.5   <- 4 merges, 1 placement draw (jit -2 to -3%)
 m11 end 11-24  0.954 |#####                       gap  4.6   <- 3 merges, each with a 2-box time A/B
 m12 end 11-25  0.960 |####                        gap  4.0   <- 0 speed merges (read-to-read drift)
 m13 end 11-26  0.983 |##                          gap  1.7   <- 1 merge (GC-BUDGET)
 m14-m16        0.983 |##   (no read)              gap  1.7   <- 0 merges in 104.6 h; same ~6% set read twice
```

1. **The cell moved 24.3 points in 2 bursts, then stopped (M, D).** m7 end -> m8 end: +12.3 points. m10 end -> m13 end: +10.8 points. Since the m13 end read (2026-11-26 07:23) the cell has not moved: 104.6 h of wall, 0 speed merges on the main line (D: 11-26 07:23 -> 11-30 15:57).
2. **Only 3 of the 10 months were fast: months 8, 11 and 13 (D).** Wall-h per point: month 8 9.0, month 11 6.4, month 13 8.1. Month 10: 361 wall-h per point. Months 14-16: no point in 103 wall-h (§6.3).
3. **The month 11 method worked and later months lost it to the instrument (M).** Month 11 had 4 lever time A/Bs with a word: 3 MERGE, 1 KILL, 0 VOID. Months 12-16 had 6 lever box reads: 1 merged (GC-BUDGET), 2 GUARD-FAIL, 1 ONE MORE BOX, 1 VOID, 1 MERGE that did not merge. In months 12-16, 6 lever picks or sets read NOT RUN (§4).
4. **The same ~6% TS gain was measured twice and is not merged (M).** SET-15 read 2: TS jitless S/0 0.9390 (MERGE, 11-29 09:56). SET-16 read 1 on the same code (CODE_HEAD 294e55eb): 0.9417, but GUARD-FAIL on 2 guard cells at 1.0100 and 1.0127 (RD1:43, :65, :74, :240). SET-15 stopped on a merge-head clause and on the words of a carry row, not on an engine fact (MR15:117 "Why it did not merge"). Plan v21 expected, if SET-16 repeats read 2, jit 1.027 / 1.029 and jitless 1.035 / 1.038: above 1.0 by 2.7-3.8 points (PV21:60; G).
5. **Records grew; engine code shrank to zero (M, D).** Added bytes on origin branches, code (crates/, tools/) against docs/: month 8 56% code, month 15 16% code, month 16 0% code (§6.3). DL rows grew from 1,925 B (month 7) to 6,558 B (month 16) per row (§6.4). Since tag `m13-p1` the DL grew by 1,073,185 B; crates/ and tools/ changed by +1,682 / -234 lines, none on the open cell (§6.4).
6. **About 39% of all logged tokens (122.6 M of 317 M, months 8-16) went to records, rows and checks; 19% to plans, research and design; 13% to speed code (D, a keyword classifier, ±10 points G)** (§6.2).
7. **R22 (the first "why stuck" research, 2026-11-21) fixed the meter and C2, and month 11 proves it. R22 did not fix the template cost (C5), the gate host (C6, rec 11) or the guard power (§8).**
8. **The cell depends on the host (M).** On GitHub EPYC 7763 legs (the owner-named gate host model, PV17:65) TS read above 1.0 from `m11-p0` on: 1.015 / 1.012 (11-22), 1.020 / 1.037 (11-24), 1.033 / 1.041 (11-25). On EPYC 9V45 legs (the CPU of the Azure VM ep9-x64) it read 0.945-0.959 (MR11:131, MR12:149). No bare-metal gate host exists (owner action since V12-D8, 2026-11-06).

---

## 1. The M2 time line in one diagram

```
 date (+0800)  11-06      11-11      11-16      11-19   11-22  11-24 11-25 11-26 11-26 11-29     11-30
 month         |---m7-----|---m8-----|---m9-----|--m10--|-m11--|-m12-|m13-|m14-|---m15---|--m16--|
 plan          v12        v13        v14        v15     v16    v17   v18  v19  v20       v21
 wall h        135.2      110.4      67.9       72.2    50.5   31.5  18.7 11.4 69.8      21.8 (open)
 tokens M      (not       37.3       46.3       50.1    46.2   33.9  25.1 16.1 38.1      24.0 (low bound)
               logged)    (46.8 R22)
 meter         Ir + month-end Path B ---------------------> | 2-box pooled time A/B (rule 93) ------------------->
 box host      Cloudflare EPYC 9684X (Zen 4) ----------------------------------------> | Azure ep9-x64 9V45 (Zen 5)
 merges (speed) ~16 roles  9          ~12        4       3      0     1    0    0         0
 cell moves                +12.3      +1.0       +0.2    +7.9   +0.6  +2.3 -    -         -    (points, binding low end)
 user asks     -                                  "why stuck" (R22) 11-21 ...................... "stuck too long" 11-30
```

Sources: wall h = plan-accept to plan-accept (OL M6-ORCH-116, -126, -462, -757, -1025, -1292, -1445, -1544, -1637, -1689, -1876, -1944; D). Tokens: UL by phase prefix (scripts/usage.py; D). Moves: §3 (D).

---

## 2. The months, one table each

### 2.1 Month 7 (M2 month 1)

| Item | Value | Mark, source |
|---|---|---|
| Wall | 11-06 02:33 (tag `m1-exit`) -> 11-11 17:47 (plan v13 done): 135.2 h | M OL M6-ORCH-116, -462; D |
| Plan | v12 (1,144 lines, max rule 73) | M PV12 (`wc -l`, `grep rule`) |
| Phases | 6 phases; tags `m7-p0`..`m7-p5` | M `git tag -l` |
| Levers tried | REGOPT, OBJ1, NAMEDLOAD, GCPAR1/2, GLOBALS, RECCOST, ELEMKINDS, CONSTRUCT, X86SHAPE, CALLHOST, LEVER-1..LEVER-5 (TSPASS2, ICWIDE, DISPATCH ...); plus INTL, SPEC, A2, RX1 lanes | M DL §17 rows M7-P0..M7-P5 |
| Reads | No x86 time A/B. GW9c Mac window PROVISIONAL (the load guard failed after the runs, 9.45 after the jit run). First Path B (2 Cloudflare boxes) | M MR7:15, :50 |
| Merged | all roles merged on Ir and spike rows | M DL §17 |
| Gate after | Mac TS 2.884 s jit (fails 2.8 s; PROVISIONAL). linux-x64 TS jit 0.766 [0.740-0.791] / 0.756 [0.742-0.765]; jitless 0.775 [0.745-0.786] / 0.763 [0.743-0.776] | M MR7:50, :140, :144 |
| Ended | by the 6-phase calendar; first x86 reading shows TS 23-26% behind node | M MR7 Summary |

### 2.2 Month 8

| Item | Value | Mark, source |
|---|---|---|
| Wall | 11-11 17:47 -> 11-16 08:11: 110.4 h (R22 gives 112.8 h on another time base) | D; M R22:373 |
| Plan | v13 (1,197 lines, max rule 81) | M PV13 |
| Levers tried | X86-CALL-FWD, TS-STORE, RECCOST2, X86-SHAPE2, TS-HOSTCALL, CONSTRUCT-ARMS, LEVER-6 (X86-SHAPE3), LEVER-7 (TS-GC), LEVER-8 (RECPAIR-C5); side lanes INTL, TA | M DL §18 phase table, M8-P3-D2, M8-P4-D2, M8-P5-D1 |
| Reads | Ir bench rows only (rule 13, rule 81 X86IR). S0 cause box. GW10b Mac: all blocks VALID (first time) | M MR8 "VALID: the GW10b blocks" |
| Merged | 9 speed roles (x64 TS Ir 67.96 G -> 60.53 G = -10.9%) | M R22:263-264 |
| Gate after | Mac TS PASS 2.570 s / 2.518 s. linux-x64 jit 0.884 [0.877-0.888] / 0.881 [0.869-0.896]; jitless 0.872 [0.863-0.882] / 0.874 [0.863-0.885] | M MR8:52-53, :152, :156 |
| Ended | calendar. Best month in Ir terms: 1% of x64 TS Ir bought 1.26% of box-neutral time (jit) | M R22:264 |
| Note | runner pin moved to CPU 0 between month 7 and 8: part of the move can be the harness | M MR8 "The trend" note |

### 2.3 Month 9

| Item | Value | Mark, source |
|---|---|---|
| Wall | 11-16 08:11 -> 11-19 04:06: 67.9 h | D |
| Plan | v14 (725 lines, max rule 84) | M PV14 |
| Levers tried | STAR-FUSE (merged, then REVERTED by the bench floor), X86-KEEPCALL, X86-WIDE-FAST, LEVER-9 ARGS-CREATE, LEVER-10 SWEEP-NOFNPTR, LEVER-11 KEYED-NAVIER, X86-STORE-R1, HEAP-DRAIN, OXC-PERF (CHARCODE-FAST, FORIN-DEDUPE, HOSTCALL, STR-SEARCH-SIMD, JSON-QUOTE); LDAR-ELIDE refused twice by the static count gate V7 | M DL M9-P0-D4, M9-P2-WPRE-1, M9-P3-WPRE-1, §19 phase table |
| Reads | X86-JITLESS-READ (1 box, 11-16 09:36): 64 B handler alignment gives jitless TS 0.975 [0.958-0.984] at equal instructions | M OL M6-ORCH-766, -767; R21:49, :125 |
| Merged | ~12 speed changes (G); x64 TS Ir 60.53 G -> 56.75 G (-6.2%) | M R22:264-265 |
| Gate after | linux-x64 jit 0.902 [0.898-0.911] / 0.914 [0.899-0.920]; jitless 0.888 [0.874-0.898] / 0.893 [0.873-0.911]; Windows jit 0.881 / 0.880, jitless 0.898 / 0.903; Mac jit 2.628 s marginal | M MR9:59, :127, :155, :159 |
| Ended | calendar. 1% of x64 TS Ir bought only 0.46% (jit) / 0.31% (jitless) of x86 time | M R21:46, :99-100 |
| User orders in month | learn from oxc perf commits, SIMD rules, "more tokens", Roslyn/Dart/Kotlin AOT/JIT research, "don't worry the tokens budget", best-fit data structures | M OL M6-ORCH-826, -827, -842, -993, -997, -1013 |

### 2.4 Month 10

| Item | Value | Mark, source |
|---|---|---|
| Wall | 11-19 04:06 -> 11-22 04:18: 72.2 h | D |
| Plan | v15 (826 lines, max rule 92) | M PV15 |
| Levers tried | PREALLOC + BESTFIT, PGO-PROBE, DEAD-LDAR, LEVER-12 NAMED-MISS, X86-ALIGN, STAR-LA2, NAMED-STORE-MEGA, LEVER-13 CALL-FILL, LEVER-14 REG-SLOT probe, LEVER-15 | M R22:286-296 |
| Reads (one box, X86T form) | PGO-PROBE: jit 1.4% slower, jitless 1.2% faster: not taken. LEVER-12: jit 1.000 [0.982-1.014], jitless 0.995 [0.969-1.029]: KEEP. X86-ALIGN: X86T FAIL (P1 box 0.995 / 0.987 [0.943-1.006]). STAR-LA2: X86T FAIL (jit 0.994 [0.983-1.007]; t0-branchy +5.4% / +6.5%). LEVER-13: no read. DEAD-LDAR: Ir kill line not met (-0.67% against -1.0%). LEVER-14: put off (count cap 3 of 3; K2 to month 11). LEVER-15: NOT RUN | M R22:286-296 |
| Merged | PREALLOC+BESTFIT, LEVER-12, NAMED-STORE-MEGA, LEVER-13 (3 of 4 with no time read) | M R22:286-296 |
| Gate after | mid (2856a698): jit 0.925 / 0.926, jitless 0.922 / 0.919. End: jit **0.882** [0.875-0.893] / 0.885 [0.879-0.905], jitless 0.942 [0.923-0.955] / 0.942 [0.922-0.960]. The jit cell FELL 4.4-4.6% from the mid read after LEVER-13 (R22 C2: the jit binary 5.5-6.1% slower than jitless in the same rounds; placement) | M MR10:146, :150, :182; R22:51 |
| Ended | calendar; then the owner asked "Research again why we stucked at this phase" (R22, 2.3 M + 1.1 M tokens) | M OL M6-ORCH-1260, -1261 |
| Waste signs | M10-P4 and M10-P5 merged 0 code. Tokens per 1% of box-neutral time: 3.8 M (m8) -> 17 M (m9) -> 24 M (m10). Records and plans took 45-50% of month-10 tokens | M R22:54 |

### 2.5 Month 11 (the one fast month after month 8)

| Item | Value | Mark, source |
|---|---|---|
| Wall | 11-22 04:18 -> 11-24 06:48: 50.5 h | D |
| Plan | v16 (1,100 lines, max rule 100; 227 KB) + delta 1 | M PV16; OL M6-ORCH-1292 |
| Levers tried | LAYOUT-PIN (cause), LAYOUT-2 (cause), TD-2 (cycle map), LDAR-ELIDE, X86-ALIGN-RULE, REG-SLOT K2, STAR-DST | M MR11:116-119 |
| Reads (2-box pooled, rule 93) | LDAR-ELIDE **MERGE** 0.9587 [0.9518-0.9687] = x1.043. X86-ALIGN-RULE **MERGE** jit 0.959 [0.950-0.971]. K2 **KILL** + GUARD-FAIL (1.010; -8.0% instructions, +1.0% time). STAR-DST read 1 **ONE MORE BOX**, read 2 (3 boxes, 93 pairs) **MERGE** 0.9876 = x1.0126. LAYOUT-PIN MIXED; LAYOUT-2 DRAW (C2 = placement) | M MR11:18-22, :116-119; DL M11-P0-LDAR-VERDICT, M11-P1-RULE-VERDICT, M11-P2-K2-VERDICT, M11-P3-L16-VERDICT |
| Merged | 3 (LDAR-ELIDE, the alignment rule, STAR-DST) | M MR11 Summary |
| Gate after | mid (`m11-p0`): jit 0.936 / 0.924, jitless 0.974 / 0.973. End (`m11-p3`): jit 0.970 [0.954-0.977] / 0.974 [0.971-0.985], jitless 0.972 [0.966-0.982] / 0.980 [0.968-0.990]. Mac TS PASS 2.432 s / 2.385 s. EPYC 7763 Linux leg 1.020 / 1.037 (above 1.0) | M R23:192-194; MR11:41, :64, :129 |
| Ended | switch DOES NOT FIRE (4 TS intervals below 1.0) | M R23:194 |
| Box-h | 15.04 of 15.9 (17 box runs) | M MR11:230 |

### 2.6 Month 12

| Item | Value | Mark, source |
|---|---|---|
| Wall | 11-24 06:48 -> 11-25 14:16: 31.5 h | D |
| Plan | v17 (874 lines, max rule 103) | M PV17 |
| Levers tried | WIDE-SET, GC-BUDGET, LEVER-19; TD-3 (cause); STACK-FORMS and L1-STACK-CHECK (parser safety, not speed) | M R24:39, :184 |
| Reads | WIDE-SET: decision 0.9775 [0.9712-0.9895] = x1.023 (model x1.007 / x1.013 / x1.020), all 6 MERGE lines pass, **GUARD-FAIL** on t0-loop jit 1.0155 [1.0016-1.0245]. GC-BUDGET **NOT RUN** (its guard line would most likely false-fail: 59-81%). LEVER-19 **NOT RUN**. TD-3 box 1 VOID for line N | M R24:39, :184, :196 |
| Merged | 0 speed | M MR12 Summary |
| Gate after | jit 0.968 [0.961-0.982] / 0.980 [0.960-0.998]; jitless 0.985 [0.978-1.001] / 0.988 [0.981-0.998]. Same VM code as month 11: the move (up to +1.3 points on TS) is read-to-read drift | M MR12:64; R24:55, :259 |
| Ended | switch DOES NOT FIRE | M MR12; R24 |
| Finding | "the generic guard line is the month's limit, not the levers": 2 of 3 lever sets lost on the instrument | M R24:374 |

### 2.7 Month 13

| Item | Value | Mark, source |
|---|---|---|
| Wall | 11-25 14:16 -> 11-26 09:00: 18.7 h (R27: 15 h 52 min to the TD-4 read; box lane idle 77%) | D; M R27:49, :218 |
| Plan | v18 (768 lines, max rule 109) | M PV18 |
| Levers tried | GC-BUDGET (carried), WIDE-FIX (WIDE-SET rebased + shape F-a), LEVER-20; TD-4; PATCH-PREP, FUZZ-SMALL-STACK | M R27 |
| Reads | GC-BUDGET **MERGE** 0.9782 [0.9711-0.9865] = x1.0223 (jit x1.0260). WIDE-FIX **ONE MORE BOX** 0.9930 [0.9783-1.0012] (box 1 0.9842, box 2 1.0009, box 3 not bought; WIDE closed for M2). LEVER-20 **NOT RUN** | M R27:73-74 |
| Merged | 1 (GC-BUDGET) | M MR13 Summary |
| Gate after | jit 0.986 [0.983-0.992] / 0.993 [0.985-1.005]; jitless 1.003 [0.993-1.012] / 1.000 [0.996-1.006]. Need at low ends: jit x1.0173 / x1.0152, jitless x1.0070 / x1.0040 | M MR13:87; PV21 §0.3 |
| Ended | switch DOES NOT FIRE (NO AGREEMENT: straddles) | M MR13 Summary |
| Cost | 7.68 of 15.9 box-h; 18.13 M tokens on work rows (25.1 M all UL rows); WIDE-FIX (no merge) 4.84 M tokens + 2.29 box-h | M R27:50 |

### 2.8 Month 14

| Item | Value | Mark, source |
|---|---|---|
| Wall | 11-26 09:00 -> 11-26 20:22: 11.4 h (10 h 7 min to the NOT RUN read) | D; M MR15:31 |
| Plan | v19 (683 lines, max rule 117) | M PV19 |
| Levers tried | ALLOC-SET = CTOR-FIT, SHAPE-CACHE, SRC-HASH (+ JIT-LEAN, SWEEP-LEAN); LEVER-21 | M MR14 Summary |
| Reads | ALLOC-SET **NOT RUN**: model set line x1.014675 < floor x1.015 (short by 0.0325 point; no box). JIT-LEAN out at the cut (57.1 M of 100 M). SWEEP-LEAN x86 line **NOT READ** (box script pinned the job to 1 CPU). LEVER-21 **NOT RUN**. SIMD box PASS | M MR14:264-266; DL M14-P1-ALLOC-VERDICT, M14-P1-SWEEP-BOX-READ, M14-P2-PICK |
| Merged | 0 | M MR14 |
| Gate after | no read; `m13-p1` cells stand | M MR14:266 |
| Ended | branch N by one DL row (no merge -> no Path B) | M MR14 Summary |

### 2.9 Month 15

| Item | Value | Mark, source |
|---|---|---|
| Wall | 11-26 20:22 -> 11-29 18:08: 69.8 h (61 h 34 min to read 2; a weekly usage stop on 11-28, reset 11-29 00:00) | M MR15:31, :283 |
| Plan | v20 (690 lines, max rule 121) | M PV20 |
| Levers tried | SET-15 = CTOR-FIT, SHAPE-CACHE, SRC-HASH, CHARCODE, TO-BOOL (model line x1.032560); SWEEP-LEAN out; LEVER-22 | M MR15 "The month-15 set" |
| Host change | owner direction 11-27 15:09: Azure VMs, no Cloudflare. Box kit port to azbox before box 1 | M OL M6-ORCH-1772, -1786 |
| Reads | read 1 **VOID** (box 1 VOID (3) at a kit check: a random hash seed against an exact check; box 2 at first did not start: an untested start path). Read 2 **MERGE**: 0.9390 [0.9360-0.9409], 0 STRONG, 0 WEAK guard cells. Merge-head clause line (1) **FAIL** (one 88 B conservative-stack root, x64 only). Carry condition (i) fails by its words (an orchestrator error: "MY FAULT") -> **NOT MERGED**. LEVER-22 **NOT RUN**. SWEEP-X86 (hosted CI) **NOT READ** | M MR15:67-149; OL M6-ORCH-1816, -1819, -1823, -1827, -1873 |
| Merged | 0 speed | M MR15 Summary |
| Gate after | no read; `m13-p1` cells stand | M MR15:292 |
| Cost | 2.46 box-h (151 box-min); 30.996 M tokens (40.08 M with log values) against a plan of 14-19 M | M MR15 "Boxes and usage" |

### 2.10 Month 16 (open)

| Item | Value | Mark, source |
|---|---|---|
| Wall | 11-29 18:08 -> 11-30 15:57: 21.8 h so far | D |
| Plan | v21 (995 lines, 163 KB, max rule 125; 2 rounds) | M PV21 |
| Levers tried | SET-16 = the SET-15 code (CODE_HEAD 294e55eb) in a new set; LEVER-23 | M PV21 §0; RD1:2 |
| Reads | clause row PASS (11-30 12:16) after a clause tool rebuild (oracle, pair fix r1-r3). SET-16 read 1 **GUARD-FAIL**: decision cell 0.9417 [0.9376-0.9446]; M1-M6 pass; M3-IR 0.9355; guard t0-branchy jitless 1.0100 [1.0061-1.0181], raytrace jit 1.0127 [1.0016-1.0259] STRONG. LEVER-23 **NOT RUN**. SWEEP-X86 **NOT READ** again | M RD1:39-74, :240; DL M16-P0-SET16-VERDICT, M16-P2-PICK, M16-P1-SWEEP-X86-READ |
| Merged | 0 | M git (`origin/m2/m15..origin/m2/m16`: 8 commits, all docs) |
| Gate after | no gate read. HOST-TIE session 1 on `m15-p0` (ep9-x64): VALID, not read yet | M OL M6-ORCH-1941 |
| Box time | SET-16 boxes 78 + 73 min = 2.52 box-h (start to done row); HOST-TIE s1 0.71 box-h | D from OL M6-ORCH-1934..-1937; M OL M6-ORCH-1941 |

---

## 3. The open cell over time

### 3.1 The series (linux-x64 Path B, 2 boxes, 31 rounds; box 1 / box 2)

| Read | Date | TS jit | TS jitless | Binding low end | Gap (points) | Host |
|---|---|---|---|---|---|---|
| m7 end | 11-11 | 0.766 [0.740-0.791] / 0.756 [0.742-0.765] | 0.775 [0.745-0.786] / 0.763 [0.743-0.776] | 0.740 | 26.0 | CF 9684X |
| m8 end | 11-16 | 0.884 [0.877-0.888] / 0.881 [0.869-0.896] | 0.872 [0.863-0.882] / 0.874 [0.863-0.885] | 0.863 | 13.7 | CF 9684X |
| m9 end | 11-19 | 0.902 [0.898-0.911] / 0.914 [0.899-0.920] | 0.888 [0.874-0.898] / 0.893 [0.873-0.911] | 0.873 | 12.7 | CF 9684X |
| m10 mid | 11-20 | 0.925 / 0.926 | 0.922 / 0.919 | (not read here) | - | CF 9684X |
| m10 end | 11-21 | 0.882 [0.875-0.893] / 0.885 [0.879-0.905] | 0.942 [0.923-0.955] / 0.942 [0.922-0.960] | 0.875 | 12.5 | CF 9684X |
| m11 mid | 11-22 | 0.936 [0.908-0.952] / 0.924 [0.918-0.939] | 0.974 [0.956-0.988] / 0.973 [0.957-0.985] | 0.908 | 9.2 | CF 9684X |
| m11 end | 11-24 | 0.970 [0.954-0.977] / 0.974 [0.971-0.985] | 0.972 [0.966-0.982] / 0.980 [0.968-0.990] | 0.954 | 4.6 | CF 9684X |
| m12 end | 11-25 | 0.968 [0.961-0.982] / 0.980 [0.960-0.998] | 0.985 [0.978-1.001] / 0.988 [0.981-0.998] | 0.960 | 4.0 | CF 9684X |
| m13 end | 11-26 | 0.986 [0.983-0.992] / 0.993 [0.985-1.005] | 1.003 [0.993-1.012] / 1.000 [0.996-1.006] | 0.983 | 1.7 | CF 9684X |
| m14-m16 | - | no read | no read | 0.983 (stands) | 1.7 | - |

Sources (M): MR7:140, :144; MR8:152, :156; MR9:155, :159; MR10:146, :150, :182; R23:192-194; MR12:64; MR13:87; PV21 §0.3. Binding low end and gap: D (min of the 4 low ends; gap = 100 x (1 - low end)).

```
 binding low end vs calendar (each '.' = 0.5 day; '*' = a read)
 1.00 |..........................................................PASS LINE.........
 0.98 |                                                    *(m13)-------------------  flat 104.6 h
 0.96 |                                              *  *(m11,m12)
 0.94 |
 0.92 |
 0.90 |                                        *(m11 mid)
 0.88 |                         *     *(m9) *(m10)
 0.86 |                         (m8)
 0.74 |          *(m7)
      +----------+---------------+-----+-----+-----+--+--+-------+--------
       11-06     11-11           11-16 11-19 11-21    11-24/26  11-29  11-30
```

### 3.2 The same cell on other x86 models (single CI legs, a report; M)

| Leg | Tree | TS jit | TS jitless | Source |
|---|---|---|---|---|
| Linux EPYC 7763 (owner-named gate host model) | `m11-p0` | 1.015 [1.013-1.020] | 1.012 [1.008-1.016] | PV17:65; R23:498 |
| Linux EPYC 7763 | `m11-p3` | 1.020 [1.017-1.031] | 1.037 [1.029-1.044] | MR11:129 |
| Linux EPYC 7763 | `m12-p1` | 1.033 [1.028-1.036] | 1.041 [1.036-1.045] | MR12:149 |
| Windows EPYC 7763 pair | `m11-p3` | 1.032 / 1.033 | 1.048 / 1.045 | MR11:133-134 |
| Linux EPYC 9V45 (the Azure ep9-x64 CPU) | `m11-p3` | 0.952 [0.936-0.957] | 0.952 [0.945-0.979] | MR11:131 |
| Linux EPYC 9V45 | `m12-p1` | 0.945 [0.935-0.953] | 0.959 [0.949-0.961] | MR12:148 |

- D: on the named gate host model the cell has read above 1.0 since 2026-11-22. On the model of the new box host it reads 4-5.5 points lower than the Cloudflare boxes. G: the first gate read on ep9-x64 can read lower than the `m13-p1` Cloudflare cells.

---

## 4. The reads by word

### 4.1 Lever reads with a box (months 10-16)

| Word | Count | Which (DL row) |
|---|---|---|
| MERGE, then merged | 5 | LEVER-12 (1-box KEEP, m10), LDAR-ELIDE, X86-ALIGN-RULE, STAR-DST (read 2), GC-BUDGET |
| MERGE, not merged | 1 | SET-15 read 2 (clause FAIL, carry words) |
| ONE MORE BOX | 2 | STAR-DST read 1 (box 3 bought -> MERGE); WIDE-FIX (box 3 not bought -> closed) |
| GUARD-FAIL | 2 | WIDE-SET (m12); SET-16 (m16). (K2 also printed GUARD-FAIL beside its KILL) |
| KILL | 1 | REG-SLOT K2 (m11) |
| FAIL (one-box X86T form, m10) | 3 | PGO-PROBE, X86-ALIGN, STAR-LA2 |
| VOID | 1 | SET-15 read 1 (box 1 VOID (3), a kit defect) |
| **Total** | **15** | 6 merges came from 15 box reads (D) |

### 4.2 Reads with no box

| Word | Count | Which |
|---|---|---|
| NOT RUN (lever, set or pick) | 8 | LEVER-15 (m10), GC-BUDGET (m12), LEVER-19 (m12), LEVER-20 (m13), ALLOC-SET (m14), LEVER-21 (m14), LEVER-22 (m15), LEVER-23 (m16) |
| NOT READ (an x86 line) | 3 | SWEEP-LEAN x86 line: m14 box (1-CPU pin), m15 hosted CI (timeouts), m16 VM job |
| deferred | 1 | LEVER-14 REG-SLOT K2 (m10 count cap -> m11, then KILL) |

Sources (M): MR10-MR15 lever tables; DL M12-P1-GC-NOT-RUN, M12-P3-PICK, M13-P3-PICK, M14-P1-ALLOC-VERDICT, M14-P2-PICK, M15-P2-PICK, M16-P2-PICK, M14-P1-SWEEP-BOX-READ, M15-P0-SWEEP-X86-READ, M16-P1-SWEEP-X86-READ.

### 4.3 Other reads

| Kind | Count | Words |
|---|---|---|
| x86 cause reads | 8 | S0 (m8), X86-JITLESS-READ (m9), X86-TOPDOWN (m10), LAYOUT-PIN MIXED, LAYOUT-2 DRAW, TD-2, TD-3 (box 1 VOID line N), TD-4 |
| Path B gate reads | 9 | m7 end .. m13 end; the switch read DOES NOT FIRE at m11, m12, m13 end. 0 Path B in m14-m16 (no merge -> no read) |
| Mac gate windows | 1 of 9 fully VALID to 11-21 (GW10b); none in the branch-N months from plan v18 on (V18-D21) | R22; MR13 |

```
 15 lever box reads ─┬─ 6 MERGE words ── 5 merged ── 4 moved the cell > 1% (LDAR, RULE, STAR-DST, GC)
                     ├─ 2 GUARD-FAIL (measured gains x1.023 and x1.062 lost)
                     ├─ 2 ONE MORE BOX
                     ├─ 1 KILL (the only lever that was really bad: +1.0% time)
                     ├─ 3 X86T FAIL (one box, m10; X86-ALIGN came back as the rule and merged)
                     └─ 1 VOID
 + 8 NOT RUN, 3 NOT READ: no box, no word on the engine
```

---

## 5. Merged changes that moved the open cell

### 5.1 By month (Path B median move, box 1 / box 2; D from §3.1)

| Month | Merged speed changes | jit | jitless | Time A/B before merge? |
|---|---|---|---|---|
| m8 | 9 | +15.4% / +16.5% | +12.5% / +14.5% | no (Ir) |
| m9 | ~12 | +2.0% / +3.7% | +1.8% / +2.2% | no (Ir) |
| m10 | 4 | -2.2% / -3.2% | +6.1% / +5.5% | 1 of 4 (LEVER-12, 1 box) |
| m11 | 3 | +10.0% / +10.1% | +3.2% / +4.0% | 3 of 3 (2-box) |
| m12 | 0 | -0.2% / +0.6% | +1.3% / +0.8% | - (drift) |
| m13 | 1 | +1.9% / +1.3% | +1.8% / +1.2% | 1 of 1 |
| m14-m16 | 0 | - | - | - |

### 5.2 The levers with a time read that merged (M; D for the sums)

| Lever | A/B jitless | A/B jit | Source |
|---|---|---|---|
| LDAR-ELIDE | 0.9587 (x1.043) | 0.9602 | DL M11-P0-LDAR-VERDICT |
| X86-ALIGN-RULE | 1.001 (x0.999) | 0.959 (x1.043) | DL M11-P1-RULE-VERDICT |
| STAR-DST | 0.9876 (x1.0126) | 0.9850 | DL M11-P3-L16-VERDICT |
| GC-BUDGET | 0.9782 (x1.0223) | 0.9747 (x1.026) | DL M13-P1-GC-VERDICT |
| **product** | **x1.0786** | **x1.1311** | D: exp(-sum ln) |
| Path B m10 end -> m13 end | x1.0648 / x1.0616 | x1.1179 / x1.1220 | D from §3.1 |
| transfer t = ln(PB) / ln(A/B) | 0.83 / 0.79 | 0.90 / 0.93 | D |

- D: 4 levers with a 2-box time A/B carried 79-93% of their A/B gain to the gate cell. Months 8-10 merged about 25 speed changes on Ir (G count) and moved the binding cell 13.5 points (0.740 -> 0.875); 1 of them (LEVER-13) cost the jit cell 4.4-4.6% by placement (R22 C2).
- D: the measured TS gains that did NOT merge: WIDE-SET x1.023 (m12), WIDE-FIX x1.007 (m13), SET-15 x1.065 jitless / x1.072 jit (m15), SET-16 x1.062 jitless / x1.065 jit (m16; 1/0.9417, 1/0.9391, RD1:43-45). Each of the last two alone is larger than the whole remaining need (jit x1.0173).

---

## 6. Where the time and tokens went

### 6.1 Wall and tokens per month

| Month | Wall h (D) | UL start rows | Agents | Tokens M (UL, D) | Tokens per wall h | Binding move (points) | Wall h per point (D) | Box-h (M) |
|---|---|---|---|---|---|---|---|---|
| m7 | 135.2 | ~123 workflows (no log) | - | not logged | - | (first read) | - | 2 Path B + fuzz (not summed) |
| m8 | 110.4 | 110 | 275 | 37.3 (46.83 with outcome text, R22:373) | 0.34 | +12.3 | 9.0 | - |
| m9 | 67.9 | 86 | 236 | 46.3 | 0.68 | +1.0 | 67.9 | >= 10.6 (Path B 2.07, fuzz 8.19, read 0.38) |
| m10 | 72.2 | 111 | 328 | 50.1 | 0.69 | +0.2 | 361 | 15.78 |
| m11 | 50.5 | 88 | 217 | 46.2 | 0.91 | +7.9 | 6.4 | 15.04 |
| m12 | 31.5 | 71 | 163 | 33.9 | 1.08 | +0.6 | 52.5 | 6.48 |
| m13 | 18.7 | 65 | 149 | 25.1 | 1.34 | +2.3 | 8.1 | 7.68 |
| m14 | 11.4 | 41 | 88 | 16.1 | 1.42 | 0 | - | 1.99 |
| m15 | 69.8 | 83 | 225 | 38.1 | 0.55 | 0 | - | 2.46 (+16.39 VM-h fuzz) |
| m16 | 21.8 (open) | 8 (35 rows in all) | >= 39 | 24.0 (low bound) | 1.10 | 0 | - | 3.23 (D) |
| **m8-m16** | **454.2** | **697 rows in all** | **1,720** | **317.0** | **0.70** | **+24.3 (m7->m13)** | - | - |

Sources: wall from plan-accept rows (OL); UL by phase prefix (scripts/usage.py, ucls2.py); box-h from MR9:142, :411, OL M6-ORCH-766 (m9), R22 (m10), MR11:230, R24 (m12), R27 §2.3, MR14, MR15:174. Start rows and agents: UL rows that are not "done:" rows (scripts/permonth.py form). Rows with no token cell: 117 of 697 (D), so tokens are a low bound.

### 6.2 What the tokens bought (D; keyword classifier on the UL kind text; ±10 points, G)

| Month | Speed code (roles, fixes, reviews of levers) | Other code | Records, rows, checks | Plan, research, design | Box kit, tools | Side lanes (INTL, TA, fuzz, deps, oxc) |
|---|---|---|---|---|---|---|
| m8 | 10% | 16% | 19% | 15% | 0% | 41% |
| m9 | 12% | 7% | 38% | 11% | 0% | 31% |
| m10 | 17% | 12% | 33% | 31% | 2% | 4% |
| m11 | 14% | 2% | 44% | 24% | 10% | 6% |
| m12 | 12% | 28% | 48% | 8% | 2% | 3% |
| m13 | 11% | 3% | 37% | 37% | 4% | 7% |
| m14 | 16% | 12% | 31% | 20% | 13% | 5% |
| m15 | 17% | 5% | 43% | 17% | 10% | 7% |
| m16 | **0%** | 0% | **60%** | 9% | 21% | 5% |
| **all** | **13% (39.9 M)** | 10% (30.1 M) | **39% (122.6 M)** | 19% (61.5 M) | 6% (18.7 M) | 13% (42.1 M) |

Cross-checks by other readers (M): month 10: records and plans 45-50% of tokens (R22:54); month 11: records 31% + plan and design 21% of 41.52 M (R23:484); month 12 round: engine roles 30%, design and research 25%, rule-96 rows and box sets 20%, integration and records 16% (R25:255). The classifiers differ. This file: records + plans 34% (m8), then 49-74% (m9-m16).

Overhead kinds by month (M, UL rows by kind text; D sums; scripts/permonth.py):

| Kind | m8 | m9 | m10 | m11 | m12 | m13 | m14 | m15 | m16 | total |
|---|---|---|---|---|---|---|---|---|---|---|
| W-pre (phase briefs) | 4.6 | 5.4 | 7.2 | 4.9 | 2.3 | 1.0 | 0 | 0 | 0 | 25.4 M |
| MODES-CHECK | 3.6 | 6.6 | 6.2 | 3.5 | 1.9 | 1.3 | 0 | 0 | 0 | 23.1 M |
| plan writing + plan research | 0 | 2.9 | 6.0 | 8.3 | 5.3 | 5.9 | 2.2 | 3.2 | 2.1 | 42.6 M |
| DL writer + fact check | 2.0 | 11.0 | 12.6 | 12.8 | 9.4 | 2.1 | 0.4 | 1.9 | 0 | 52.2 M |

- D: W-pre and MODES-CHECK fell to 0 after month 13 (R22 D5 and rec 8 worked for these). The cost moved into PREREG, FILL, VERDICT, clause and carry rows: the records class went 33% (m10) -> 43% (m15) -> 60% (m16).

### 6.3 Commits and added bytes on origin branches (D; scripts/gitstat.py, gitbytes.py)

Commit set of month n = `origin/m2/mn` + `origin/m2mn/*`, minus every earlier month ref, `m6-p5` and `origin/main`; no merges.

| Month | Commits | code-only / docs-only / both | Added bytes code (crates/, tools/) | Added bytes docs/ | Code share | Main-line engine crate lines changed (no INTL etc.) |
|---|---|---|---|---|---|---|
| m7 | 578 | 292 / 157 / 66 | 4,889,510 | 6,235,586 | 44% | 84,141 |
| m8 | 482 | 235 / 180 / 30 | 4,132,324 | 3,268,253 | 56% | 48,026 |
| m9 | 212 | 95 / 81 / 12 | 1,311,578 | 2,177,634 | 38% | 12,270 |
| m10 | 175 | 109 / 46 / 8 | 880,215 | 862,953 | 50% | 8,514 |
| m11 | 127 | 55 / 61 / 4 | 719,083 | 1,434,016 | 33% | 17,717 |
| m12 | 115 | 49 / 47 / 7 | 479,025 | 969,425 | 33% | 5,653 |
| m13 | 73 | 39 / 22 / 3 | 322,892 | 901,888 | 26% | 1,691 |
| m14 | 49 | 20 / 19 / 8 | 336,563 | 481,041 | 41% | 0 (all on side branches) |
| m15 | 61 | 25 / 33 / 1 | 198,859 | 1,061,373 | 16% | 22 |
| m16 | 8 | 0 / 7 / 0 | 0 | 283,915 | **0%** | 0 |

- M: `git diff --shortstat m13-p1 origin/m2/m16 -- crates/ tools/` = 9 files, +1,682 -234 (SIMD-DISPATCH, not on the TS cell). `-- docs/` = 37 files, +8,426. DL bytes: `m10-p5` 3,189,422; `m13-p1` 4,022,051; `origin/m2/m16` 5,095,236 (`git show <ref>:docs/decisions-log.md | wc -c`).
- D: since the last cell move the DL grew 1,073,185 B; the run-time engine changed by 0 bytes on the cell.

### 6.4 DL rows per month (D; section 17 = month 7 ... section 26 = month 16; scripts in §0 short forms)

| Month | Rows | Bytes | Bytes per row | Largest row | Plan rows (bytes) | Pre-registration rows (bytes) | Verdict/read rows (bytes) |
|---|---|---|---|---|---|---|---|
| m7 | 183 | 352,354 | 1,925 | 7,532 | 66 (32,380) | 0 | 0 |
| m8 | 182 | 311,893 | 1,713 | 5,333 | 54 (32,379) | 0 | 0 |
| m9 | 225 | 475,194 | 2,111 | 7,533 | 60 (30,095) | 43 (87,317) | 0 |
| m10 | 198 | 368,168 | 1,859 | 11,277 | 53 (12,834) | 52 (98,781) | 1 (3,384) |
| m11 | 129 | 358,056 | 2,775 | 13,234 | 64 (39,620) | 17 (109,394) | 6 (31,423) |
| m12 | 66 | 225,339 | 3,414 | 21,775 | 30 (32,705) | 9 (75,332) | 2 (14,507) |
| m13 | 62 | 272,995 | 4,403 | 18,383 | 28 (33,936) | 7 (70,303) | 4 (26,953) |
| m14 | 61 | 207,680 | 3,404 | 17,125 | 28 (31,325) | 5 (36,826) | 8 (46,116) |
| m15 | 62 | 388,792 | 6,270 | 37,814 | 24 (31,412) | 5 (38,084) | 5 (54,770) |
| m16 | 42 | 275,465 | 6,558 | 47,711 | 29 (60,280) | 6 (120,539) | 3 (45,371) |

Method (D, scripts/dlrows.py on DL.md = `git show origin/m2/m16:docs/decisions-log.md`): section 17 = month 7 ... section 26 = month 16; a row = a table line whose first cell is an id `M<n>...-...`; kind by the id (PLAN; PREREG, -PRE, WPRE; VERDICT, READ). A wider row form (any id-led line) gives 204 rows / 423,018 B for month 7 and 65 / 405,795 B for month 15; the trend is the same.

- D: rows per month fell 4.4x (183 -> 42); bytes per row rose 3.4x (1,925 -> 6,558). The SET-16 VERDICT row alone is 18,385 B and holds the word sha256 29 times (DL M16-P0-SET16-VERDICT; one row of 47,711 B in month 16 holds it 41 times).
- M: plan rules grew from 73 (v12) to 125 (v21): +52 rules in 24.6 days (`grep -o 'rule N'` max per PVn). OL rows: 344 (m7), 297, 262, 272, 153, 99, 94, 51, 187, 69 (m16) (D; by row time).
- M: routes.tsv holds 831 routes: 565 done, 266 open; 80 open routes are due at M2-exit.

---

## 7. Loops that cost time with no progress

| # | Loop | What happened | Wall | Tokens | Result | Mark, source |
|---|---|---|---|---|---|---|
| L1 | **SET-15 -> SET-16 on the same code** | cut 11-27 06:38 -> Azure port -> box 1 VOID (kit) -> box 2 start fail (kit) -> weekly usage stop -> read 2 MERGE 0.9390 (11-29 09:56) -> clause FAIL (10:27) -> carry -> NOT MERGED by its own words (17:15) -> new set, clause tool rebuilt (oracle + 3 pair-fix rounds) -> 2 boxes -> GUARD-FAIL 0.9417 (11-30 14:52) | 80.9 h cut -> verdict; 29.6 h after read 2 | 41.3 M cut -> verdict; 25.6 M after read 2 (clause tooling alone 6.5 M) | 0 merges; 0 code change; the ~6% TS gain is still out | D from UL (scripts/loops.py); M OL M6-ORCH-1816..-1938 |
| L2 | **The 3 month-14 members** (CTOR-FIT, SHAPE-CACHE, SRC-HASH) | built in month 14 (11-26); ALLOC-SET NOT RUN by 0.0325 point of a model price (no box); then SET-15, SET-16 | about 4 days so far | 5.1 M (m14 builds) + L1 | not merged; the P/0 part reads 0.9651 jitless with no STRONG guard cell (RD1:118, :199, :202) | M MR14:264; RD1 |
| L3 | **WIDE** | WIDE-SET x1.023 GUARD-FAIL on t0-loop (m12) -> WIDE-FIX rebased + shape F-a (m13): ONE MORE BOX, box 3 not bought -> closed for M2 | 2 months | 10.5 M; 4.91 box-h (2.62 + 2.29) | 0 merges | M R24:184; R27:50, :73-74; D |
| L4 | **LDAR (dead Ldar elision)** | refused in m9 by the static count gate V7 (twice); DEAD-LDAR in m10 killed by the -1.0% Ir line; measured on time in m11: x1.043, the largest lever of M2 | month 9 -> 11-22 11:31 (about 6 days, 2 plan months) | - | merged late | M DL M9-P2-WPRE-1, M9-P3-WPRE-1, M10-P0-DEADLDAR, M11-P0-LDAR-VERDICT; MR11:18 |
| L5 | **Alignment** | X86-JITLESS-READ found jitless TS 0.975 at 64 B alignment (11-16); X86-ALIGN X86T FAIL on 1 box (m10); merged as a build rule in m11 (11-23) after LAYOUT-PIN + LAYOUT-2 | ~7 days | - | merged late; meanwhile LEVER-13 hit the jit cell by a placement draw (-4.6%) | M OL M6-ORCH-766; R22:291; MR11:21 |
| L6 | **STAR fusion** | STAR-FUSE merged then reverted on Ir (m9); STAR-LA2 X86T FAIL (m10); STAR-DST MERGE x1.0126 (m11, 3 boxes) | 3 months | - | merged on the third form | M DL M9-P0-D4; R22:292; MR11:119 |
| L7 | **GC-BUDGET** | NOT RUN in m12 (fear of a false guard fail); MERGE x1.022 in m13 | 1 month | - | merged late | M DL M12-P1-GC-NOT-RUN, M13-P1-GC-VERDICT |
| L8 | **SWEEP-LEAN x86 line** | NOT READ 3 times (box pinned to 1 CPU; hosted CI timeouts; VM job) | 3 months | - | never READY | M DL M14-P1-SWEEP-BOX-READ, M15-P0-SWEEP-X86-READ, M16-P1-SWEEP-X86-READ |
| L9 | **Plans** | 10 plan versions in 24.6 days; plan research + writing 42.6 M; W-pre 25.4 M; each plan re-states the need table and the owner items (K, H, R) with the same default K (G count) | - | ~68 M (21%) | each month opens with a 4-9 agent plan workflow (OL M6-ORCH-1025, -1292, -1445, -1876); months 13-14 ran 11-19 h | D UL |
| L10 | **The gate host** | "bare-metal gate host = owner action" stated in every month report since 11-06; never chosen; the cell passes on the named model (§3.2) | 24.6 days | - | every pass would read "MARGINAL (no gate host)" anyway | M MR7-MR15 owner sections; 10-quality.md:158 |
| L11 | **Fuzz item 8** | 0 of 500 counted CPU-h by design (month batches count false; health runs since m11); the arm64 Fuzzilli lane failed at its build in m15 | - | - | the counted 500 CPU-h batch has not run | M MR13 item 8 "OPEN (0 of 500 counted)"; OL M6-ORCH-1868 |

```
 L1 in one line (the SET loop, 2026-11-27 06:38 -> 2026-11-30 14:52, 80.9 h)
 cut ─► port ─► VOID ─► no-start ─► usage stop ─► VOID read ─► MERGE 0.939 ─► clause FAIL ─► carry ─► NOT MERGED
      ─► new set ─► clause tools x4 ─► clause PASS ─► 2 boxes (151 min) ─► GUARD-FAIL 0.942 ─► end row
 box time 151 + 151 + 8 min = 5.2 h of 80.9 h (6%); the rest was rows, kits, checks, waits
```

---

## 8. Did the fixes of R22 work?

R22 (2026-11-21, after month 10) named causes C1-C6, decisions D1-D7 and 12 recommendations (R22:442-487). Status at 2026-11-30:

### 8.1 Decisions D1-D7

| R22 | What it said | What happened | Worked? |
|---|---|---|---|
| D1 | keep the gate as written (option K); options to the owner as information | K kept in every plan v16-v21; owner never chose H, R or k | **No effect** (a hold, not a fix). The cell stays open; the owner items are re-stated each month (M MR11-MR15 owner sections) |
| D2 | change the meter: x86 time A/B before merge, 2 boxes pooled, no count cap | rule 93 from month 11; pooled widths 0.015-0.017 (R23:483) | **Yes in month 11** (3 MERGE, 1 KILL, 0 VOID; transfer 0.79-0.93, §5.2). **Then no**: from month 12 the guard family killed or blocked sets (false GUARD-FAIL 46-81% for 10-14 null cells in m12, 36.6% on Cloudflare, 5.2% model on ep9-x64; R24:196, R25:44, :129, DL M16-PRE-AB96) |
| D3 | settle C2 (the jit fall) before new levers | LAYOUT-PIN, LAYOUT-2, X86-ALIGN-RULE merged; same-round jit/jitless 0.997 / 0.995 | **Yes** (C2 closed; MR11:105; R23:481) |
| D4 | open the frozen parts: REG-SLOT, H24 R4 (statement Ldar), Wide | REG-SLOT K2 KILL; LDAR-ELIDE MERGE x1.043; Wide: WIDE-SET GUARD-FAIL, WIDE-FIX closed | **1 of 3** (LDAR, the largest lever of M2) |
| D5 | template: a phase = one lever set; no docs-only tags; W-pre 1 round | tags per month 6, 6, 6, 6 -> 3, 2, 2, 0, 1, 0; W-pre and MODES-CHECK tokens -> 0 after m13 | **Partly**. The records share did not fall: 33% (m10) -> 44% (m11) -> 60% (m16) (§6.2); bytes per DL row x3.4 |
| D6 | month-end fuzz batch -> short health run | health runs of about 1.07 box-h (R23) | **Yes** for box-h; item 8 still 0 of 500 by design |
| D7 | generated-interpreter design study (paper) | handler-ABI option paper done; no build in M2 (V16-D8) | **Done as paper; no effect on the cell** (R23 §9.1) |

### 8.2 Causes C1-C6

| Cause | R22 | Now | Status |
|---|---|---|---|
| C1 x86 IPC gap at equal instructions | +9.4% / +10.6% cycles (m9-p5; R22:50) | loop near node in cycles (TD-3: ep9 0.9% fewer all-thread cycles); jitless cell 1.003 / 1.000 at m13 | **Mostly closed** (R24:32; R23:480; MR13:87) |
| C2 jit binary 5.8% slower | placement | closed by the rule | **Closed** (R23:481) |
| C3 the Ir meter | wrong meter | time A/B (rule 93); "Ir is never a merge reason" (RD1:236) | **Closed** |
| C4 coarse, rationed time meter | 1.9-6.3% one-box width, 3 A/B per month | 2-box pooled width ~1.5%; no count cap; box-h no longer a cost (owner, OL M6-ORCH-1842) | **Closed for the decision cell; open for the guard cells** (the 1.010 guard line has 50% power at a +1.0% cost, whatever the n; R25:44) |
| C5 template takes 45-50% of tokens | 45-50% | 51-74% records + plans in months 11-16 (§6.2) | **Worse** |
| C6 procedure tail (Mac windows, 66 h fuzz batch) | 3.5-4.5 days | Mac windows dropped in branch-N months; the counted 500 CPU-h fuzz batch has not run; fuzz now on 2 VMs | **Open, smaller** |

### 8.3 Recommendations 1-12 (R22:448-459)

| # | Rec | Status | Worked? |
|---|---|---|---|
| 1 | layout-pin row first | done m11 (MIXED -> LAYOUT-2 DRAW) | yes |
| 2 | fix hot-handler placement | X86-ALIGN-RULE merged | yes (jit x1.043) |
| 3 | REG-SLOT K2 read | KILL | yes as a read (it stopped a bad merge) |
| 4 | elide dead statement Ldar | LDAR-ELIDE merged x1.043 | yes |
| 5 | time A/B before merge, 2 boxes | rule 93 | yes (m11), then blocked by the guard family |
| 6 | G8 product call to open frozen parts | G8 +1 (LDAR) and +1 (the rule) used in m11 (MR11:18-21); G8 0 at SET-16 (OL M6-ORCH-1938) | partly |
| 7 | read item 3 on the gate host model 7763 | read as CI legs only: above 1.0 since m11-p0 | **read, not acted on** (no owner call taken; PV17:100) |
| 8 | cut the template | W-pre, MODES-CHECK, tags cut | partly; rows grew |
| 9 | shorten the post-engine tail | Azure VMs; fuzz on 2 VMs | partly (arm64 Fuzzilli failed m15, fixed m16) |
| 10 | generated interpreter (product call) | paper only | no |
| 11 | bare-metal gate host (owner action) | not done | no |
| 12 | decide how item 3 / item 10 is formed (W, R, M) | option R registered, not adopted | no |

```
 R22 fixes:  engine/meter fixes (D2, D3, D4-LDAR, rec 1-5) ──► month 11: +7.9 points in 50.5 h   WORKED
             process fixes (D5, rec 8)                      ──► W-pre/MODES gone, rows x3.4 bigger  MOVED, NOT CUT
             host / gate form (D1, rec 7, 11, 12)           ──► unchanged; the cell is host-bound   NOT DONE
             new since R22: guard family + model floor + clause/carry words ──► 0 merges m14-m16
```

---

## 9. The 5 largest time sinks (with numbers)

| Rank | Sink | Wall | Tokens | Box/VM | Progress bought | Mark |
|---|---|---|---|---|---|---|
| 1 | **The no-merge stretch m14-m16 (instrument + words, not engine)**: ALLOC-SET NOT RUN by 0.0325 point; SET-15 MERGE stopped by a clause and by its carry words; SET-16 GUARD-FAIL at 1.0100 / 1.0127 on the same code that read 0 STRONG cells 1 day before | 104.6 h since the last cell move (11-26 07:23 -> 11-30 15:57) | 78.2 M (m14 16.1 + m15 38.1 + m16 24.0) | 7.7 box-h (1.99 + 2.46 + 3.23) + 16.4 VM-h fuzz | 0 points; 0 main-line engine bytes; the measured ~6% gain is still out | D (§6.1, §7 L1-L2); M RD1:43-74 |
| 2 | **Records, rows and checks**: DL writer + fact checks, PREREG / FILL / VERDICT / clause / carry rows, records sets, tag lists, routes | spread over all months | 122.6 M (39% of 317 M); DL writer + fact check alone 52.2 M | - | DL +3.57 MB in 24.6 days (1,524,537 -> 5,095,236 B); row size x3.4; rules 73 -> 125 | D (§6.2-§6.4) |
| 3 | **Plans and phase briefs**: 10 plan versions, plan research, W-pre rounds, owner-item restatements, user-order research | each month opens with a 4-9 agent plan workflow; months 13-14 ran only 11-19 h each | ~80 M (plan 42.6 + W-pre 25.4 + user-order research 12.1) = ~25% | - | the need table and the K/H/R items re-stated in each plan with the same default K (G count) | D (scripts/loops.py, permonth.py) |
| 4 | **The Ir meter era, months 9-10**: levers merged by Ir and static counts; LDAR refused twice; alignment found then failed on 1 box; a blind merge (LEVER-13) cost the jit cell 4.4-4.6% | 140.1 h (67.9 + 72.2) | 96.4 M | >= 26 box-h | +1.2 points (0.863 -> 0.875); month 11 then made +7.9 points in 50.5 h with the right meter | D (§6.1, §7 L4-L6) |
| 5 | **No gate host / box host churn**: every x86 pass reads "MARGINAL (no gate host)"; Cloudflare -> Azure port in m15 (kit port, VOID box 1, box 2 no-start); Path B kit port in m16; the cell reads > 1.0 on the named 7763 model since 11-22 and 4-5 points lower on 9V45 (the new box CPU) | 24.6 days of exposure; kit work in m15-m16 | box kit class 18.7 M (6%); Path B port + fixes 2.98 M (m16) | - | 0 points; the first ep9-x64 gate read is still pending (HOST-TIE s2 running) | M §3.2; D UL |

```
 where 317 M tokens (m8-m16) went                 1 char = 2%
 records, rows, checks        |####################  39%
 plans, research, design      |##########            19%
 side lanes (INTL, TA, fuzz)  |#######               13%
 speed code (the open cell)   |#######               13%
 other code (parser, tools)   |#####                 10%
 box kits, tools              |###                    6%
```

---

## 10. Limits and not verified

- The month boundaries are plan-accept times from OL rows. R22 used another time base (month 10: the union of agent intervals), so its month-8 to month-10 hours differ (112.8, 56.2, 53.5 h; R22:373-390). M.
- The token classes (§6.2) come from a keyword map of the UL kind text. A row can hold mixed work (for example "design fix + row draft"). Shares are ±10 points (G). 117 of 697 UL rows have no token cell, so all token sums are low bounds. Month 7 has no UL rows.
- The month-9 and month-7 lever counts ("~12", "~16") come from DL phase tables, not from a per-commit audit (G on the exact count).
- The month-7 to month-8 move includes a harness change (runner pin) (MR8 note). M.
- The read-to-read drift of the same VM code reaches 1.3 points on TS (R24:55); single-month moves under ~1.3 points (m9, m10 jitless parts, m12) are inside it. M.
- The 7763 and 9V45 values are single CI legs on shared runners: a report, not a gate reading (MR11:138). M.
- Attribution of the 2 STRONG guard cells of SET-16 (G, for the engine research file): the P/0 arm (the month-14 members) reads 1.0017 (raytrace jit) and 1.0011 (t0-branchy jitless) (RD1:199, :202); the S/0 arm reads 1.0127 and 1.0100. So the extra cost sits in the S/P part (CHARCODE, TO-BOOL): about x1.011 and x1.009 (D, ratio of medians, not paired). The A/A null cells of t0-branchy jitless reach 1.0124 / 1.0123 at the upper end (RD1:128, :144).
- Not read: `out-1/`, `out-2/` box files, `pooled.mjs`, any fuzz crash dir. HOST-TIE values are not read.
