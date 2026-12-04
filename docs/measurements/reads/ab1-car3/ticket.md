# AB1-CAR3 ticket: the lines of the THP probe and of the car 3 read

Form AB-STD-1, kit K3. This file and `ticket.json` (same dir) are ONE ticket for the read head R_K. They are public
on branch `m2m16/car3-ticket` before box 0 (the probe) and before any box data (rule 96). The kit reads
`ticket.json` at TICKET_REF; this file holds the lines that the kit form has no key for. Every line below is fixed
now: no line is written after the probe data or the box data, and no code changes after this print (rule 111).
The read is read once.

## 1. Heads (full sha)

| role | sha | branch / note |
|---|---|---|
| base B3 | ecf9374777280e411a40415f9c8656e695f6d09f | m2/m16 after GR2-READ |
| read head R_K | 344549683b00a1813f5c1433bbca85e275f37624 | `m2m16/car3` (reads `EP9_SET_ARM`) |
| MH_K (merge head of arm K, DROP pair) | 45a1b2aeb4c7623ec861cacfd2e952b7d1db778c | `m2m16/car3-mhk` = R_K + 1 commit: switch out; MEGA-LEAN, NL-1, LIST-FIT always on; THP out |
| MH_L (merge head of arm L, DROP pair) | 9dc6a314abfb9b3b179832057a8fa3efbf867578 | `m2m16/car3-mhl` = R_K + 1 commit: switch out; MEGA-LEAN, LIST-FIT always on; NL-1 and THP out |
| MH_KT (merge head of arm K, KEEP pair) | 9e5e02f9ea7ec7d2675eb877dacb7da20c275095 | `m2m16/car3-mhkt` = R_K + 1 commit: the MH_K tree + THP in its merge form (section 4) |
| MH_LT (merge head of arm L, KEEP pair) | d53e2a4716ae6eb8e4c0ba9fb43194f3e187f52c | `m2m16/car3-mhlt` = R_K + 1 commit: the MH_L tree + the same THP patch |

Members (each head an ancestor of R_K; each head once):

| member | bit | head | note |
|---|---|---|---|
| MEGA-LEAN | 0x01 | f567d6a37f320dd16dc1b0db561339dfc5ba4073 | the F1 fix head (x86-64 entry saves = B3) |
| NL-1 | 0x02 | 7fc584abf9c25e920c986d08c1f90dde67bc6050 | the last NL-1 commit; the NL-1 line e91d6dbf -> d3de1b82 -> 0a68f1d7 -> 7fc584ab -> 08b55ae5 holds NL-1 and THP commits |
| LIST-FIT | 0x04 | 4d5412d92e0b244acaf7bb8599ed4d0137a4a49f | READY at the cut (LINE1 538,939 host calls removed, LINE2 TS Ir -0.1448 % jit, -0.1409 % jitless) |
| THP | 0x10 | 08b55ae53622e6f05e1a0fdbab56f11c8e059c09 | the probe member (Linux only) |
| C1 (not a member) | none | ef78cc7a48d723eed4defef384d15814b0adaea3 | CTORFIT-LEAVE-C1 R1: unit tests only, no bit, no arm |

Side CI, all green 72/72: R_K run 47259889122, MH_K run 47259893213, MH_L run 47269954998, MH_KT run 47312376957,
MH_LT run 47312592448.

## 2. The switch

`EP9_SET_ARM` in R_K is not set or `0` (arm 0 = the base code), or exactly 2 hex digits (upper case in the kit). Bits:
01 MEGA-LEAN, 02 NL-1, 04 LIST-FIT, 10 THP (built mask 0x1F; bit 0x08 has no code). Any other value ends the process
at start with an exit code that is not 0. A merge head has no switch. The kit runs arm 0 and arm 0' as `00` (M6-ORCH-2240
(2): every arm of a box has a 2-byte value, one env block size; R_K reads `00` as arm 0).

## 3. Outcome table (hex pairs) and the row of this ticket

| outcome | THP word | K (decision arm) | L (fallback arm) | timed arms |
|---|---|---|---|---|
| **A: MEGA-LEAN and NL-1 READY, B1 and B2 hold, LIST-FIT READY (this ticket)** | **DROP** | **0x07** | **0x05** | a0 aK aL a0p |
| **A (this ticket)** | **KEEP** | **0x17** | **0x15** | a0 aK aL a0p |
| B: NL-1 not READY (with LIST-FIT) | DROP / KEEP | 0x05 / 0x15 | none | a0 aK a0p |
| C: MEGA-LEAN fails B1 or B2 (with LIST-FIT) | DROP | 0x06 | 0x04 | a0 aK aL a0p |
| C (with LIST-FIT) | KEEP | 0x16 | 0x14 | a0 aK aL a0p |

- This ticket is outcome A: B1 HOLD and B2 HOLD (TD-5c, section 9), NL-1 READY, LIST-FIT READY. Rows B and C are
  printed for the record only; they are not arms of this ticket.
- K = MEGA-LEAN + NL-1 + LIST-FIT (0x07); L = K without NL-1 (0x05). KEEP adds THP (0x10) to each: K 0x17, L 0x15.
- The THP probe word (section 4) picks the pair. Nothing else picks it.

## 4. The THP probe (box 0)

- Binary: R_K, the same binary as the car read. Session arms: `0`, `H` = 0x10 (THP only), `0'` (kit labels a0 aH a0p).
- Builds jit and jitless; the 8 rows of the car read; 31 rounds; one session; box id ep9-x64-ab1-0; kit timer 85 min;
  O16 kept (8 cells: deltablue, earley-boyer, raytrace, richards x jit, jitless; G-3 drops O16 only above 100 min).
- Pre-check (before this ticket): TD-5c C1 HOLD (arm 10 TS jitless: AnonHugePages max 208896 kB; THP mode madvise).
- **Kill line 1:** TS (octane-typescript) jitless aligned wall, arm H / arm 0, median **above 0.990** -> DROP.
- **Kill line 2:** any peak RSS ratio arm H / arm 0 **above 1.40** -> DROP. The ratios: the 7 MEMREAD rows (richards,
  deltablue, crypto, raytrace, earley-boyer, splay, navier-stokes) x the 2 ep9 builds (median of 5), and the TS peak
  RSS report runs x the 2 builds (median of 3): 16 ratios. 1.40 is under both G7 rooms (1.598 to node --jitless,
  1.477 to d8 --jitless).
- "Above" is strict: a median of exactly 0.990 and a ratio of exactly 1.40 do not fire.
- DROP also when: box 0 is VOID (a box check or a lost box), its A/A cell (TS jitless aligned wall arm 0' / arm 0)
  does not hold 1.000, or a kill-line cell has no reading. No rerun of the probe.
- Else **KEEP**.
- The word is read once (`pooled.mjs --probe out-0`; it writes `reads/probe.json`) and before box 1. Boxes 1-4 do
  not start before the word.
- **Word -> pair:** DROP -> K 0x07, L 0x05 (merge heads MH_K, MH_L). KEEP -> K 0x17, L 0x15 (merge heads MH_KT, MH_LT,
  section 1). Arm H is not a merge arm and has no verdict.
- **KEEP merge form:** MH_KT and MH_LT hold THP in its merge form (KS 7.3: default on for Linux with a config switch):
  the field `HeapConfig::huge_pages`, default on for Linux (not Miri), off on every other target; an embedder sets it
  to false to turn THP off. No switch, no process flag. A KEEP MERGE merges this form: on Linux it runs as R_K in the
  KEEP value (0 of 580 handlers changed against MH_K / MH_L, both forms, aarch64).
- The true G7 read is MEMREAD at GR-3, not the probe.

## 5. The car read (boxes 1, 2; +1 per VOID)

- The pair of the probe word; timed arms a0, aK, aL, a0p; builds jit and jitless; 31 rounds per box; kit timer 96 min
  per box (O16 dropped: 0 cells). Box ids ep9-x64-ab1-1, -2 (box 3 = the rerun box or confirm session 3; box 4 =
  confirm session 4).
- Fallback order: **K -> L**. Then the members ride the next car (RD-1).
- Report arms: none. Switch arm: none (VOID cause 2 is not read). Memory: report.

## 6. Verdict rule (AB-STD-1)

- Stage 1: 2 sessions x 31 rounds = 62 pairs per cell.
- Decision cell: octane-typescript jitless aligned wall, arm / arm 0.
- M1: the decision-cell median <= **0.990**. M2: its interval wholly below 1.000. M3: the cycles cell median <= 0.990
  (on ep9-x64, M3-IR: the instructions cell median <= 0.990). M4: each box alone has a decision-cell median below
  1.000. M5: the jit TS wall cell median arm / 0 <= 1.000. M6: the default-form TS jitless median <= 1.000.
- KILL: the decision-cell median above 0.990 and its interval wholly above 0.980, in both layout forms.
- Guard cells: k = 14 (the 7 guard rows t0-branchy, deltablue, raytrace, richards, splay, octane-splay, earley-boyer
  x jit, jitless). STRONG: median above **1.010** and the sorted pair R above 1.000 (R 20 at 62 pairs, R 46 at 124).
  WEAK: median above 1.010 and the 95 % interval wholly above 1.000.
- Memory lines (report, print only): <= 1.20 x node --jitless, <= 1.80 x d8 --jitless.
- Stage 1 word of one arm: a memory line fails (mode line only) -> GUARD-FAIL; M1-M6 met + a guard cell STRONG or
  WEAK -> CONFIRM; M1-M6 met, every line reads -> MERGE; M1-M6 met + a NO READ line -> CLOSED AS MEASURED; a cell STRONG
  (M not met) -> GUARD-FAIL; KILL in both forms -> KILL; else CLOSED AS MEASURED.
- Confirm stage (CONFIRM arms only): 2 more sessions (boxes 3, 4), read once on all 124 pairs: a guard cell STRONG or
  WEAK -> GUARD-FAIL; M1-M6 met, every line reads -> MERGE; KILL in both forms -> KILL; else CLOSED AS MEASURED.
- The fallback walk: the first arm in the order K -> L with MERGE merges (with CONFIRM: after its confirm read); none:
  the word of K. The merge takes the merge head of that arm in the pair of the probe word.
- A member that does not reach M1 alone rides with the next car (RD-1). So: L MERGE with K not MERGE -> NL-1 rides the
  next car; no MERGE -> all members ride the next car.
- Rule 13 (a cap, print only): an arm's Ir on a row rises by at most +1.0 % (section 8).
- Read once. A head is read once.

## 7. VOID rule

- VOID causes: (1) the A/A interval (arm 0' / arm 0) does not hold 1.000; (3) a box check fails or a box is lost.
  (Cause 2, the switch line, is not read: switch arm none.)
- **+1 box per VOID:** the VOID box is replaced by box 3 (the rerun box), read with the kept box.
- **A second VOID = NO READ:** the ticket closes NO READ (verdict row); no merge, no tag.
- A CONFIRM after a VOID rerun gives NO READ (box 3 is used; only box 4 is left). A VOID at the confirm read: the
  CONFIRM arms get NO READ; the walk goes on over the stage-1 words.

## 8. R-C member list (RD-11; KS 2.3; record `rc-c.tsv`, same dir)

| changed base handler (sib and ics unless named) | MH_K (K) | MH_L (L) | MH_KT (K KEEP) | MH_LT (L KEEP) | member |
|---|---|---|---|---|---|
| GetNamedProperty, GetNamedPropertyStar, SetNamedProperty, DefineNamedOwnProperty (fast; 8) | changed | changed | changed | changed | MEGA-LEAN (all 4); NL-1 (MH_K, MH_KT only) |
| sib SetNamedProperty_cold, sib DefineNamedOwnProperty_cold (2) | changed | changed | changed | changed | MEGA-LEAN |
| any other of the 580 | 0 | 0 | 0 | 0 | - |

- Line 1 base vs R_K (sib + ics = arm 0 code): 0 changed of 580 per form, aarch64 and x86-64.
- Line 2 R_K side MN vs MH_K and vs MH_KT: 0 changed (both targets); R_K side M vs MH_L and vs MH_LT: 0 changed on
  x86-64; on aarch64 2 sib `_cold` rows per form in byte order only (same 3 words, same size): the shape line holds.
- Line 3 base vs MH_K, MH_L, MH_KT and MH_LT: 10 changed per form each, all on the list above, both targets.
- Line 4: base, MH_K, MH_L, MH_KT, MH_LT 580 `ep9h__` symbols; R_K 608. Line 5: R_K 10 `set_arm_init::on(` sites,
  0 in an `inline(always)` fn; MH_K, MH_L, MH_KT, MH_LT 0. Line 6: lines 1-4 on both targets.
- THP adds 0: MH_K vs MH_KT and MH_L vs MH_LT 0 changed of 580 per form (aarch64 bytes); the KEEP line-3 rows are the
  DROP rows, same sizes, on both targets. KEEP jobs: aarch64 DL M6-ORCH-2243, x86-64 DL M6-ORCH-2245.
- LIST-FIT, THP and C1 change no handler. **Every changed handler is on a ticket member.** R-C lines 1-6 PASS.

## 9. Kind words of the ADR notes (W3 #7; before this print)

| note | member | ADR part (status) | kind | G8 | member in the arms |
|---|---|---|---|---|---|
| N1 | NL-1 | H14 "frames core" (Frozen) | fill (call O-1: M6-ORCH-2240) | 0 | yes |
| N2 | MEGA-LEAN | H16 "recording policy (gated)" (not Frozen) | rewrite, pre-freeze | 0 | yes |
| N3 | THP | H28 whole (Frozen) | fill | 0 | yes (probe) |
| N4 | THP | H09 whole (Frozen) | fill | 0 | yes (probe) |
| N5 | THP | H23 "rules" (Frozen) | fill | 0 | yes (probe) |
| none | C1 | H17:145 | no row (R1, tests only) | 0 | no arm |

- No note is a rewrite of a Frozen part; G8 total 0. NL-1 stays in arm K only on the O-1 call above (the W4a
  Change-log line proposes fill). If that call reads rewrite, NL-1 leaves every arm: this ticket is not used and an
  outcome-B ticket is printed instead.

## 10. Rule 13 (Ir % of the arm's binary vs base B3; the worst BENCH-SET row, and octane-typescript)

| arm | x64 jit | x64 jitless | arm64 jit | arm64 jitless | TS x64 jit | TS x64 jitless |
|---|---|---|---|---|---|---|
| K (07) | +0.0459 | +0.0075 | +0.0006 | +0.0018 | -1.9026 | -1.9278 |
| L (05) | +0.4608 | +0.0916 | +0.1862 | +0.0014 | -1.0583 | -1.0769 |
| K KEEP (17) | +0.0453 | +0.0075 | +0.0007 | +0.0005 | -1.9072 | -1.9345 |
| L KEEP (15) | +0.4616 | +0.0921 | +0.1858 | +0.0034 | -1.0633 | -1.0731 |
| 0 (information) | +0.4617 | +0.0514 | - | - | +0.2458 | +0.2494 |

- x64 worst rows: K jit octane-earley-boyer, jitless t0-call; L jit octane-earley-boyer, jitless raytrace; K KEEP
  jit octane-earley-boyer, jitless t0-call; L KEEP jit octane-earley-boyer, jitless raytrace; arm 0 jit
  octane-earley-boyer, jitless deltablue. Cap +1.0 %: every value is under it.
- The arm64 columns: the arm64 legs of the D2 CI set runs, B3 -> R_K in the arm (D2K-set 47260008836, D2L-set
  47260051393, D2KT-set 47312444035, D2LT-set 47312471677; DL M6-ORCH-2246, -2249).
- DROP rows (07, 05): job J-IR13 on R_K (DL M6-ORCH-2228). KEEP rows (17, 15): job J-IR13-KEEP on R_K (DL
  M6-ORCH-2241); THP adds under 0.01 pt Ir against 07 / 05 (THP moves TLB, not Ir). The probe word picks the pair, and
  the rule 13 line of an arm is the line of that pair: DROP -> K (07), L (05); KEEP -> K KEEP (17), L KEEP (15).
- `ticket.json` "rule13" holds one entry per arm id (K, L) with 6 keys (the K3 kit form; a 7th key is refused): the
  DROP values. The KEEP values are the 2 KEEP lines above (the print checks them against the J-IR13-KEEP file).

## 11. TD-5c (KS 6.3, 6.4; information job + count lines; ep9-x64 untimed, R_K)

- B1 MEGA-LEAN HOLD: TS Ir arm 01 vs 00 jit -1.1735 %, jitless -1.1798 %; guard rows t0-prop, raytrace, deltablue,
  splay at most +0.0822 % (under the rule 13 cap).
- B2 MEGA-LEAN HOLD: stub-cache misses, sum of 5 rows: load 37,802 -> 4,494; store 148,878 -> 3,387.
- B3 (information): model A total D1mr(01) / D1mr(00) = 0.9629.
- N1 (information): arm 07 (K) vs 05 (L) Ir TS jit -0.8510 %, jitless -0.8594 %; guard rows -0.29 % to -1.09 %;
  D1mr K vs L model A TS +3.01 %, deltablue +8.38 % (model B +1.83 %, +6.08 %).
- N2 (information): arm 02 (NL-1) vs 00 Ir -0.29 % to -1.09 %.
- F (information): arm 04 (LIST-FIT) vs 00 Ir TS -0.15 %, deltablue -0.26 %.
- C1 THP pre-check HOLD: AnonHugePages max 208896 kB.
- Host model A from sysfs (I1 32768, 8, 64; D1 49152, 12, 64; LL 1048576, 16, 64). td5c.txt sha256
  32b23beb444cbd17a44e9f8e90ae2857f162a64e9f5b879fad9c777372c87c85.

## 12. The ep9-arm64 line (RD-8)

ep9-arm64: non-fuzz jobs beside the probe and A/B boxes only (RD-8; the runner session form
`--session begin <label> beside` with the BESIDE-AA PASS flag). F1C-NULL, the clause job and GR-3 keep ep9-arm64
idle (rule 124 (4)). This line replaces the kit line "ep9-arm64 idle" for the boxes of this ticket.

## 13. Clause and D1 tables

- Clause (DL row AB1-CAR3-CLAUSE; public before the clause data), 4 pairs: pair K (R_K arm 07 vs MH_K): job
  PASS; pair L (R_K arm 05 vs MH_L): job PASS; pair KT (R_K arm 17 vs MH_KT): job
  PASS; pair LT (R_K arm 15 vs MH_LT): job PASS.
- Lines (2), (3) of the clause: `lines23.py` on the D1 tables of this commit, after this push; CLAUSE WORD PASS of all
  4 pairs before box 1. The word rule of row AB1-CAR3-CLAUSE holds, word for word: Pair K, L, KT or LT FAIL, NO
  READING, STOP, DISAGREE or no word: no box 1 (the ticket fallback stays K, L).
- D1 tables in this dir: `d1-k.tsv` (pair K; its sha256 is the ticket key `d1_table`: ba63e929dc124db4e8f9515415a47874601d4145e9c3f379c67e9e678284b356),
  `d1-l.tsv` (pair L), `d1-kt.tsv` (pair KT) and `d1-lt.tsv` (pair LT). The KEEP tables use the D2 runs of the DROP
  arm (R_K arm 07 / 05). The D2 set runs in arm 17 / 15 (D2KT-set 47312444035, D2LT-set 47312471677) give only the
  arm64 rule 13 values of section 10.
