# The month-16 plan research: the SET-15 carry, the box time on the Azure VMs, the levers after a merge, and the month-16 calendar

## Run context

| Item | Value |
|---|---|
| Dates | The round: 2026-11-29 15:45-15:55 +0800 (OL M6-ORCH-1867 starts it; the 4 lens notes are written 15:50-15:55). This record: 2026-11-29 |
| Round | The plan-v21 research: 4 read-only lens notes (merge, box, levers, process and calendar), then this writer. The writer reads the 4 notes and checks the 3 facts that carry the most weight again (§9.1). It runs no box, no build, no VM job and no new measurement |
| What was known at the round | Every month-15 row of DL section 25 at 1851d9d8 (`m2m15/prereg`; tag `m15-p0`); OL M6-ORCH-1700..-1868; the C1 cause summaries (x64 and arm64), the box-time proof summary, the kit self-test summary on ep9-arm64, the Mac dry-form note; the MH16 and MH17 records. Not known: the SIDECI result of MH17 (run 46239058102, running), the M15-FUZZ-H result, the exit-inputs and T2 fuzz runs of the `m15-p0` tag, the month-15 end row M15-END-N, plan v21 |
| ep9 trees | DL rows and the base of this record: 1851d9d8 (tag `m15-p0`; PR #32; tag CI 68 of 68; rule 13 PASS, OL M6-ORCH-1864). The month-15 base code: 7e29f284 (`m2m15/base` = `m2/m15` code). SET-15: CODE_HEAD 294e55eb (`m2m15/p1-set15`), MH_DRAFT 527728ad (`m2m15/p1-set15-mh7`), MH16 40ef8891 and MH17 ec5a83da (both on `m2m15/p1-set15-mh16`; MH17 is the head there now). A1H-JOIN 7d8df702 (`m2m14/p2-a1h-join`). Each code cite is `git show <sha>:<path>` at the named sha |
| Hosts | Month 15 ran its boxes on the Azure VM ep9-x64 (AMD EPYC 9V45, 32 vCPU; no vPMU) and its ports and self-tests on ep9-arm64 (Neoverse-N2, 16 vCPU) (M: the box-time proof and kit summaries). The SET-15 read used 3 box sessions, 2.46 box-h (M; DL M15-P1-SET-VERDICT). The m13-p1 gate read is from Cloudflare standard-4 boxes (AMD EPYC 9684X; R28) |
| Upstream | `v8/v8@932ddd7ca4`, `WebKit/WebKit@f30433b25d`, `mozilla/firefox@ec287ddb04` (the engine clones of R25-R28) |
| Method | Read only. Every number has a cite. **M** = measured (a box, a CI run, a count file, a source read; the file is named). **D** = derived (the formula or the inputs are shown). **G** = a guess. **E** = an outside fact (the source is named). "D on G" = arithmetic on a guessed input. A forecast is never stated as a result |
| Limits | One SET-15 read (2 boxes on one VM). The C1 cause data came after the clause stop and is cause data, not clause data. Every month-16 gain is a model value. The lens notes are not in the repo; this record carries their numbers |

Short forms:
- DL = [docs/decisions-log.md](../decisions-log.md), by row id; DL:n = line n of it at 1851d9d8. OL = the orchestrator log, by row id M6-ORCH-n (not in the repo).
- P20 §n = a section of plan v20 (orchestrator copy, sha256 657bd4f7; not in the repo). V20-Dn = DL M15-PLAN-Dn.
- LM, LB, LL, LP = the R29 lens notes on the merge path, the box time, the levers and the process and calendar (not in the repo).
- RD2 = the read-2 text of the SET-15 A/B (240 lines; sha256 c4e2953d). C1X, C1A = the C1 cause summaries on x64 (sha256 bd85af7f) and arm64 (sha256 046a8cf4). PBTC = the box-time proof summary (job `pbtc`, CODE_HEAD only). KIT = the kit self-test summary on ep9-arm64. DC = the decision file of the merge path (sha256 9908a3ae). CK = the MH16 check note. TD4 = the TD-4 summary (one box on `m13-p1`; DL M13-TD4-READ).
- R27 = [27-m2-month14-plan-research.md](27-m2-month14-plan-research.md); R28 = [28-m2-month15-plan-research.md](28-m2-month15-plan-research.md).
- Arms of SET-15: 0 = every member off; S = {CTOR-FIT, SHAPE-CACHE, SRC-HASH, CHARCODE, TO-BOOL}; P = the 3 month-14 members. A/B ratio = t(arm) / t(arm 0); gain x1.0nn = 1 / ratio. pt = point = 100 x a ratio difference. agent-h = agent hours (G).
- R, M in the carry rows: R = CODE_HEAD in arm S (the read code); M = the merge head.

---

## 0. Verdict

```
 month 15 (DL M15-P1-SET-VERDICT, -MH-CLAUSE, -CARRY; OL M6-ORCH-1839)
   SET-15 read 2                 MERGE: TS jitless S/0 0.9390 [0.9360-0.9409], n 62; A/A 1.0003; M1-M6 pass
   merge-head clause             line (1) FAIL: TS H0 sig S a294aa81 vs MH 4839ddf5; (1)(b) 0 of 16 head ranges
   the stop                      final for month 15; carry to month 16 step 0 (P4-C); PICK NOT RUN; tag m15-p0
   C1 cause (x64, after the stop) one CSS-only root 16:88 at GC 2 in S only; precise roots equal; GC budgets
                                 differ GC 2-4; arm64: CLASS NOT SEEN
 month 16 (estimates, not results)
   Q1 merge   the carry is the top item: x1.0650 jitless / x1.0724 jit as read (M), 0 box-h, ~8 agent-h (G);
              head MH17 only after SIDECI 46239058102 = 68 of 68; time stop 2026-12-07 (LM)
   Q2 box     3 proof levers hold, 1 fails: a box falls 1.17 -> 1.01 box-h, a read 273 -> 144 min wall (D) (LB)
   Q3 levers  after a merge, at the R27 planning t, all 4 TS low ends pass (D on G); the levers left
              give 0.04-0.05 pt per agent-h; their set x1.0146 is under the floor (D on G) (LL)
   Q4 process 37 open routes are due in month 15; the bump dispatch is 2026-12-08; w62 by 12-06 (LP)
```

1. **The SET-15 read says MERGE, and the merge stopped at the clause (M).** Read 2 gives the TS jitless decision cell n 62, median 0.9390, interval 0.9360-0.9409 (RD2:43). Line (1) of the merge-head clause fails on the TS H0 trace sig and on the TS spread fields; by the registered words "A failed line stops the merge" (DL M15-P1-SET-MH-CLAUSE). The carry row makes the stop final for month 15 (DL M15-P1-SET-CARRY).
2. **The cause of the sig change is a stack-scan artifact on x64 (M, with a D reading).** At GC 2, arm S of CODE_HEAD marks 88 B more than MH_DRAFT. All 88 B are kept only by the conservative stack scan (one root of kind:size 16:88); the precise roots are equal at every GC (C1X:75, :81, :132). On arm64 the class is not seen (C1A). "A stale stack word in one S frame" is D, not M (§2.2).
3. **The carry is the largest month-16 item by far (D).** Its gain is measured (x1.0650 TS jitless, x1.0724 jit), and it costs 0 box-h. The levers left give at most 0.053 pt per agent-h (G inputs); the carry gives about 0.81 (§4.1).
4. **The head question is open (M).** The carry row words name MH16 with an empty non-docs diff. MH16 as pushed (40ef8891) and MH17 (ec5a83da) both change one non-docs file, the adr-lint pins file (+2 and +8 lines). Only xtask reads it. Plan v21 must disclose this before data (§2.3, §9.1).
5. **The box gets 14% shorter with no method change (D).** C1, C2 and C3 hold; 2 timed lanes fail by lane bias (TS L2/L1 1.0149). A box session falls from 70.0 to about 60.5 min (§3.2).
6. **Line (5c) of M15-PRE-MONTH16 applies at the month-15 end row (M).** With no merge, no end Path B and no TD-5, lines (1)-(4) read below (DL M15-P1-SET-CARRY). So plan v21 is a K plan with the carry as step 0. H, R and k are owner actions (§6.3).

---

## 1. The questions of the round

| # | Lens | Question | Answer in |
|---|---|---|---|
| Q1a | merge | What must be public before any month-16 data for the carry? | §2.3 |
| Q1b | merge | What runs, in what order, and what ends the carry? | §2.4 |
| Q1c | merge | What can make the new clause read fail? | §2.5 |
| Q1d | merge | Why did the ADR records cost a head (MH16 to MH17), and what rule stops it? | §2.6 |
| Q2a | box | Which box-time levers hold on data? | §3.1 |
| Q2b | box | What is the new box time and read time? | §3.2 |
| Q2c | box | What part of the 15.9 box-h cap stays as method? | §3.3 |
| Q2d | box | What may ep9-arm64 run while ep9-x64 runs a timed box? | §3.4 |
| Q3a | levers | Which items give the most est. gain per agent-hour? | §4.1 |
| Q3b | levers | What does a SET-15 merge do to the need and to the jit-only work? | §4.2 |
| Q3c | levers | Where is the TS jitless cost now, and what do other engines do there? | §4.3 |
| Q3d | levers | What do the parser dependency items need in month 16? | §4.4 |
| Q4a | process | Which month-15 errors need a rule? | §5.1 |
| Q4b | process | What is open for plan v21? | §5.2 |
| Q4c | calendar | What is the month-16 calendar? | §5.3 |

---

## 2. Merge lens: the SET-15 carry (LM)

### 2.1 What month 15 read (M: RD2; DL M15-P1-SET-VERDICT, -MH-CLAUSE)

| Item | Value | Source |
|---|---|---|
| Decision cell (TS, jitless, aligned, wall, S / 0, 2 boxes) | n 62, median 0.9390, interval 0.9360-0.9409 | RD2:43 |
| M1-M6 | all pass: M3-IR 0.9355; M4 per box 0.9372 / 0.9397; M5 jit 0.9325; M6 default form 0.9359 | RD2:48-54 |
| A/A (box 3, TS jitless) | n 31, median 1.0003, interval 0.9973-1.0053 | RD2:39 |
| Guard cells | 14 LEVER cells, 0 STRONG, 0 WEAK; splay 0.9877 / 0.9883 | DL M15-P1-SET-VERDICT |
| Information cells | P / 0 TS jitless 0.9630; S / P 0.9744 | DL M15-P1-SET-VERDICT |
| Allocated bytes (TS jitless, per run) | S 375.9 M against 0 427.3 M (-12.0%); 6 GCs in every arm | DL M15-P1-SET-VERDICT |
| Box-h | 0.12 (box 1, VOID) + 1.17 + 1.17 = 2.46 of 15.9 | DL M15-P1-SET-VERDICT |
| Clause line (1) | FAIL: (a) TS H0 sig S a294aa81, MH 4839ddf5, base a172393c; (b) 0 of 16 head ranges inside the widened base range on the 8 TS spread fields | DL M15-P1-SET-MH-CLAUSE |
| Clause line (2) | PASS on the D1 data, only for MH_DRAFT (dIr = d by form); cross-run max abs(dIr - d) 3.530e-05 against B 1.000e-04 | DL M15-P1-SET-MH-CLAUSE |
| Clause line (3) | PASS on the log medians; per run UNPROVEN | DL M15-P1-SET-MH-CLAUSE |

- D: the gain as read is 1 / 0.9390 = x1.0650 (TS jitless) and 1 / 0.9325 = x1.0724 (TS jit).
- D: the set line model was x1.032560 (DL M15-P1-SET-CUT). The measured gain is larger: ln(1 / 0.9390) / ln(1.032560) = 1.96. For P / 0 the ratio is 2.59 (model x1.014675); for S / P it is 1.48 (LL). So the price model of months 14 and 15 was low, not high (line (5b) reads below: no KILL, M1 met, P / 0 = x1.0384 is above x1.007).
- (1)(b) cannot pass for any merge head of this set (O6 of the clause row): arm S itself moves the TS counts against the base (freed cells -46.6%, allocated bytes -11.9%; D in DL M15-P1-SET-MH-CLAUSE).

### 2.2 The C1 cause data (M: C1X, C1A; DL M15-P1-SET-CARRY; seen after the stop)

```
 x64 TS, jit and jitless, S vs MH, 128 probe and 33 count layouts each
   GC 1            equal
   GC 2            marked +88   precise +0   css_only +88   eph 0   next_budget +88   root 16:88 in S only
   GC 3, GC 4      budgets differ (+88, then +440; GC 4 is the major GC)          (DL, by runs.jsonl)
   GC 5, GC 6      equal; GC count 6 and the kind list equal
   P-sig           S = MH = fcfc36dc in 128 of 128 per side
   knob            the stack pad moves the CSS words in 32 of 32 groups; no layout moves the sig
 arm64 TS           S = MH at every GC: CLASS NOT SEEN; knob 0 of 32; 1 of 33 jit MH count runs has a 2nd alloc stream form
 control rows       earley-boyer, raytrace, splay: S = MH on both hosts
```

- M: C1X:72, :75, :78 and :81 print the GC 2 lines (count and probe, jit and jitless); C1X:132 prints "CLASS ARTIFACT, FIXED". C1A prints "CLASS NOT SEEN".
- D: "a deterministic stale stack word in one S frame" rests on 3 facts: x64 only; the same P-sig on both hosts; no line of `crates/ep9_heap` in 294e55eb..527728ad. It is D, not M (DL M15-P1-SET-CARRY).
- M: the ground of the month-13 call form ("the merge head equals the read code in every deterministic GC decision"; DL M13-P1-GC-MERGE-CALL) does not hold on x64: the budgets of GC 2-4 differ.
- D on M: the resample of the C1 runs (20,000 draws): the old 3-run range form passes a null pair of S in only 0.61-0.71 of the draws; the new form (the median of 5 runs, band 1e-4) passes S against MH, S against S and arm 0 against the base in 20,000 of 20,000; the worst distance is 2.52e-05 (DL M15-P1-SET-CARRY). These are seen data: the new form is chosen on them.

### 2.3 Before any month-16 data (LM; DL M15-P1-SET-CARRY "THE CARRY PLAN" [2]; DC §5 step 5)

| Row | What it holds | Mark |
|---|---|---|
| M16-PRE-AB96 | form F1c: (1a) bytecode sha256, facts dump, GC count and GC kind list exact; (1b) P-sig exact on every row and build, with the twin check, eph printed; (1c) the plain sig may differ only on TS jit and jitless by the CSS-only root 16:88 at GC 2; (1d) 5 runs per side, the median within 1e-4, the 3-run range retired; its null false-word rates printed (rule 104) | M (the carry row words) |
| M16-PRE-G8 | SET-15 +1 / +3 under the month-16 cap; month 15 spent 0 | M |
| M16-P0-SET15-PREREG | R = 294e55eb arm S; M by its full sha; the base for information; the job sha256, `probe_patch.py` 1763eb87, `probe.diff` e19f7fba; ep9-x64 in the quiet form (EP9_HASH_SEED=1, EP9_GC_HELPERS=0, EP9_SET_ARM=S); 21 rows x 2 builds x 5 runs per side, count and probe builds; arm64 an information line; the K / U table; 0 box-h (PD4); the fail path; the time stop | M |

- The merge head: MH17 ec5a83da only if SIDECI 46239058102 reads 68 of 68 (M: running at the round; OL M6-ORCH-1865). D: the MH16 SIDECI took about 1 h 43 min, so the end is about 17:23 +0800.
- A docs red on MH17: one more docs commit (MH18) and a new SIDECI. A code red on a tree that was green at MH16: one rerun (G). A real code fix: NOT MERGED (the carry stop condition).
- The disclosure (M: `git diff --stat 527728ad ec5a83da -- . ':!docs'`): the carry condition (i) names "MH16 = MH_DRAFT + one docs/adr commit" with an empty non-docs diff. The diff shows `tools/xtask/src/exit/adrline-pins.tsv` +8 (40ef8891 +2, 1217ad95 +6). Only xtask reads that file at run time; no engine crate and no `include_str!` names it (CK, M). It is not on the M15-PRE-SWITCH path list (D: the list in DL:6752). OL M6-ORCH-1848 names the file when MH16 is pushed.

### 2.4 The runs and the ends (LM; DC §5-§6)

| Step | What | Time | Mark |
|---|---|---|---|
| 1 | plan v21 accepted; the 3 rows public (ls-remote) | before any data | M (the carry row) |
| 2 | the x64 clause job alone, after M15-FUZZ-H ends on x64 (est. 2026-11-30 00:00-00:40 +0800) | ~17 min | D on G: from the range job 511 s (runs 304 s x 5/3 x 3/2, builds 161 s x 3/2, rest 46 s) |
| 3 | the GitHub bench pair: bench_base 294e55eb `bench_set_arm=S`, bench_head = M, both builds, BENCH-SET and TS | ~1 h | G |
| 4 | M16-P0-SET15-MH-CLAUSE, read once | - | M (the words) |
| 5 | PASS: the MERGE row, one signed `--no-ff` merge of M as the first month-16 merge, the tag, the LEDGER row. FAIL: one NOT-MERGED row; no call, no second read, G8 0 | - | M |

- Line (2) passes when abs(dIr - d) <= 1e-4 on 33 cells, with d = the FILL D1 table (M; the cross-run max was 3.53e-05).
- Line (3): the medians within +-1, each run printed. The PREREG must name the R run: the CI count step runs the head only (M, LM).
- One rerun of the same job sha only for an infra fault before a summary is read. Then the VM stops (M, DC §5 step 6).
- The time stop: the merge by 2026-12-07 and before the first month-16 base merge is due. A1H-JOIN first would break condition (iii) (G).

### 2.5 The risks (LM)

1. 17 rows x 2 builds have no P-sig or twin data (M: the K / U table). A probe that moves one GC decision on such a row fails (1b).
2. The other CSS bytes are equal now (GC 1 880 B, GC 5 352 B; LM, not checked). A new MH binary that moves one makes a new class, and (1c) fails. The TS groups are 16 of 16 FIXED (C1X:8-23); 2 builds gave 4839ddf5 (M).
3. arm64: the class is not seen, and 1 of 33 jit MH count runs has a second allocation stream form (M, C1A:14). No PREREG line reads it (it is information only).
4. The words of condition (i) (§2.3): a strict reader can call the condition broken (G). Plan v21 must say which reading holds, before data.
- A cut (G; LM): a base-only null job on 7e29f284 (not a SET-15 head, so no stop condition; D): 10 runs; the twin and (1d) rates; 42 row-builds; to the null ledger before AB96. It gives the rule-104 false-word rates on real runs.
- On a fail: NOT MERGED; the members only in a new set with a new A/B. The new set writes F1c, the MH draft and the records before box 1, and runs the clause before box 1 (0 boxes). Est. 2.3-3.3 box-h + 1.65 (G).

### 2.6 The ADR record lesson (LM; M: the records prep note; OL M6-ORCH-1850, -1852, -1860, -1863)

- M: 15 clarify (ADRLINE) rows in 12 ADRs, dated 2026-11-26, were never lint-proven at `--base m0-exit`: no ADRLINE row is (`records.rs:444-487` at MH17: the whole body since m0-exit must be numbers only). They needed full record sets from 2026-11-26 on (OL M6-ORCH-1852).
- M: the CI step runs `adr-lint --base m0-exit` with no flag (`ci.yml:231`). The MH16 check brief asked only for the drift part, so the SIDECI of MH16 failed 67 of 68 on that step (OL M6-ORCH-1850, -1862).
- D: the 3 record rounds cost 415,105 + 558,689 + 596,822 = 1,570,616 tokens and one new head (MH16 to MH17).
- Proposed plan v21 merge steps (G):
  - at READY, at the set cut and at the MH draft: `adr-lint --base m0-exit`, 0 gaps; full record sets are part of READY;
  - the check: no approved row edited (V18-D13), a Codex docs slice, SIDECI, then PREREG;
  - no ADRLINE row that the lint does not need (`records.rs:45-47`);
  - OQ-1 (which drift rule holds for dated records): LM prefers (B) "move to HEAD" (the practice since M11-P3 4776dae3), because (A) "pins" puts a non-docs diff into each merge head (as at MH17) and would change the head now. It is a plan v21 call; route ADR-DRIFT-DATED-RECORDS holds it.

---

## 3. Box lens: box time on the Azure VMs (LB)

### 3.1 The proof results (M: PBTC:139-143; KIT; the Mac dry-form note)

| Lever | Verdict | Numbers |
|---|---|---|
| C1: 6 and 12 cachegrind runs at once | HOLDS | every count as one at a time; permutation p arm 0 0.84, arm S 0.059; slope p 0.71 / 0.031; end block 102.0 s against the row form 539.7 s: -437.7 s per box |
| C2: TS peak RSS in 12 lanes | HOLDS | equal to one at a time in 3 THP modes; worst never-lanes -1.68%, p 0.026 |
| C3: the bytecode dumps in the end block | HOLDS | idle start load1 0.27 without the dumps, 0.49 with them; 48 of 48 dumps equal |
| L: 2 timed A/B lanes | FAILS | noise holds (TS widths 0.0081 / 0.0097); bias fails: TS L2/L1 1.0149 [1.0113-1.0199], splay 1.0137. Keep 1 timed lane |
| C4: builds at once | NO DATA | the job ran no build at once, so it is not in v21 (D) |
| Mac S1: only the start path before box k >= 2 when the sums did not change | proven on a dry chain | box 3: 60 -> about 2 min (M: the Mac dry-form note) |
| Kit suites on ep9-arm64 | 3 of 4 OK in forms A and B | 1255 s total; the run suite 1222 s, 1 WRONG (KIT) |

- M (KIT; LB): the one Linux defect is the case "failed get box.txt" (`run.sh:1010`): a fake stop exits 94 at try 1, but box.txt reads "stop rc 0; status: VM running", and the case wants rc 94. Form B (changed path lines) fails the same, so a path line is not the cause. The cause is not read (G: the rc path at `run.sh:521-522` under bash 5.2).
- M (OL M6-ORCH-1833): plan v21 also needs a `--selftest <dir> [i/n]` shard argument.
- M: the arm S slope p 0.031 of C1 is above the 0.01 line of the job (OL M6-ORCH-1841). It is a weak sign; no count moved past the equal rule.

### 3.2 The new box time (D on M; LB)

```
 job      = 67.3 - (9.1 M3-IR + 1.65 RSS + 0.6 dumps) + 1.70 end block + gate 0..0.25 = 57.7-57.9 min
 gate     = 60 x ln(0.28 / 0.22) = 14.5 s   (the V8 load model; box 2 without dumps 0.42)
 session  = job + 2.7 (70.0 - 67.3)        = 60.5 min = 1.01 box-h          (now 1.17, M)
 read     = 2 boxes: 2.34 -> 2.02 box-h;   a set (2 + 1 more): 3.51 -> 3.03   (SET-15 used 2.46, M)
 hold     = HARD_MIN 97 - (630 - 132) / 60 = 88.7 min = 1.48 box-h per box   (no C5 cut: V14 fails)
 wall     = box 1: max(Mac 8.7, arm64 20.9) + 60.5 = 81.4 min; box k >= 2 (S1): 2 + 60.5 = 62.5 min
            read: about 144 min (now about 273); with a shard argument about 132 (G)
```

- The inputs: the job 67.3 min and the session 70.0 min are box 2 of SET-15 (M: the VM phase note; steps.txt). The parts 9.1, 1.65 and 0.6 min are M; the end block 1.70 min is M (PBTC).

### 3.3 The cap: the method part and the cost part (LB; OL M6-ORCH-1842 (4))

The 15.9 box-h cap came from a Cloudflare cost rule (DL M10-PLAN-D50: "Month-10 Cloudflare: ... <= 15.9 box-h est. outside an exit batch"). The user rule now says the Azure VMs have no usage limit (OL M6-ORCH-1842). The orchestrator call (OL M6-ORCH-1842 (4)): the SET-15 words stay; plan v21 splits the cap for the next set.

| Part | For each new set | Status in v21 (G, LB) |
|---|---|---|
| Method (counts reads and boxes; before data) | a read = 2 boxes pooled, read once; at most 1 more box (after VOID (3), a lost box, or ONE MORE BOX); a second VOID = NO READ; after a void by a fix: one new read only if no third box ran (the 14.84 sum as a count: 5 sessions or fewer); HARD_MIN <= 110 min (rule 102) as a lost-box guard | stays |
| Cost | the 15.9 sum, the 6.59 hold, the wave-start test, the box-h cut order | drops; box-h stays a log value (H4, PD4); arm64 hours are not box-h |
| SET-15 | the words of M15-PRE-G8 and the hold stay; the carry read is 0 boxes, so the cap has no effect (D) | stays |

### 3.4 ep9-arm64 while ep9-x64 runs a timed box (LB)

- G: the 2 VMs are likely on different hosts (Zen 5 against Neoverse-N2; one server has one CPU kind; not checked). G: the A/B loop reads no disk (the texts are in the page cache).
- May run on arm64: kit suites for new sums; aarch64 test rounds; test262 and GC shards; builds; C1 probes; dependency sweeps; uncounted fuzz (OL M6-ORCH-1842 (3)).
- Must not run:
  - any azbox call to x64 (sync, put, exec, bg): `vm_busy` fails closed and stops the box after the start (M: the kit self-test), so the box is lost;
  - a Mac process with the box script name and a box number: `box_count` (`run.sh:363-365`) counts it and refuses the start (D);
  - a timed job beside the box on x64. A timed arm64 job has no registered use. Limit of OL 1842 (3): uncounted fuzz runs "never beside a timed A/B box or a clause job".
- A proof first (0 box-h; G form): an x64 TS A/A in the P3 1-lane form (31 pairs, about 6 min), with arm64 idle, then with its 16 cores busy. Pass: abs(shift) <= 0.005 and both intervals hold 1.000.

---

## 4. Levers lens: the items left (LL)

### 4.1 The rank by est. pt per agent-hour (pt = 100 x (g - 1), TS jitless A/B)

| # | Item | Evidence | est. A/B (low / center / high) | agent-h (G) | pt per agent-h (D) |
|---|---|---|---|---|---|
| 0 | SET-15 carry | read 2 S / 0 0.9390 (M, RD2:43) | x1.0650 as read | ~8 | 0.81 |
| 1 | MEGA-LEAN (load + store) | store probe 0.82 D1 misses per probe (M, R28 §4.3) | x1.004 / 1.008 / 1.012 (G) | 15 | 0.053 |
| 2 | NL-1 stage 1 (named load) | gap to node --jitless +0.380 G cycles (D, R27:107); the line est. 0.37 G (G) | x1.000 / 1.005 / 1.012 (G) | 10 | 0.050 |
| 3 | LEVER-22 = 1 + 2 + 4 | 1.008 x 1.005 x 1.0015 = x1.0146 < floor x1.015 (D on G) | NOT RUN by the floor | 29 | 0.050 |
| 4 | LIST-FIT (a) | 538,940 `new Array()` calls x 92 Ir and more (M, R28 §4.2) | x1.0015 (G) | 4 | 0.038 |
| 5 | JIT-LEAN-V2 | 57.1 M against the 100 M line; a variant about 82 M (G) | jit x1.0018 (G) | 8 | 0.02 (jit) |
| - | A1H-JOIN 7d8df702 | SIDECI 68 of 68 (M; DL M14-P2-A1H-READY) | 0 | 3 | must; the month-16 base |
| - | DEPS-BUMP-3 | scout 60 of 68, fix list F1-F7 (M; DL M14-P2-SCOUT-READ) | 0 | 10 | must; dispatch 2026-12-08 |
| - | CTOR-X64-COUNT | - | 0 | 2-3 | information; it anchors rule 118 |

- D: the price was low (§2.1: ratios 1.96, 2.59, 1.48). So the G gains above can be low too (G).
- D (OL M6-ORCH-1729): the CHARCODE and TO-BOOL builds took at most 4 x 2.55 = 10.2 agent-h (upper bound; 2.55 h is the workflow wall time), against the R28 guess 11-16.
- MEGA-LEAN opens only by a TD-5 cycle line (line (3) of M15-PRE-MONTH16). ep9-x64 has no vPMU (M, RD2:47: the cycles cells read n 0). So plan v21 must name a cache-sim form or a PMU host for that line.

### 4.2 What a merge does to the need (D on G)

| Case | jit low ends | jitless low ends | Source |
|---|---|---|---|
| now (the m13-p1 end read; no later gate read) | 0.983 / 0.985 | 0.993 / 0.996 | M (R27 §0) |
| SET-15 merged, at the R27 planning t (0.626 jit, 0.662 jitless) | 1.027 / 1.029 | 1.035 / 1.038 | D on G: low end x exp(t x ln(gain)), gain 1/0.9325 and 1/0.9390 |

- D on G: after a merge, all 4 TS low ends pass at the planning t. The levers then add margin only. t is a planning number; rule 101 is NOT RESOLVED for months 13-15 (DL M15-PRE-MONTH16 line (2)).
- D on G: the end pair t(jitless) / t(jit) of the month-13 end read (0.984 / 0.991) x (0.9390 / 0.9325) = 0.991 / 0.998. Both are at or above 0.990, so line (1) would read above: "no more jit-only work in M2". JIT-LEAN-V2 then drops.
- If NOT MERGED (fallback P4a): S, with LIST-FIT priced, in a new A/B, before 2026-12-08 or after the bump merge (a lever A/B read never straddles the bump; P20 §9).

### 4.3 The costs left, TS jitless (M: TD4 on m13-p1; "after S" = share / 0.939, D on G)

| # | Cost | TD4 share (cycles) | After S (est.) | What other engines do (E) |
|---|---|---|---|---|
| 1 | named load (`GetNamedPropertyStar` + `GetNamedProperty`) | 34.32% (7.202 G) | ~36.5% | V8 reads the feedback vector from a fixed frame register, 1 load (`v8/v8@932ddd7ca4` `src/interpreter/interpreter-assembler.cc:822-824`); ep9 uses 4 loads (R27 §1.4) |
| 2 | calls (`CallProperty0/1/2` + `CallAnyReceiver`) | 11.51% (2.416 G) | ~12.3% | JSC LLInt keeps the callee, CodeBlock and target in the call metadata: 1 compare, 1 jump through a register (`m_monomorphicCallDestination`, `invokeCall` via `t5`); it builds the callee frame in place (`WebKit/WebKit@f30433b25d` `Source/JavaScriptCore/llint/LowLevelInterpreter64.asm:2520-2550`) |
| 3 | `SetNamedProperty` | 7.67% (1.610 G) | ~8.2% | SpiderMonkey has a separate `MegamorphicSetPropCache` of 1,024 entries with the old and new shape and the slot capacity (`mozilla/firefox@ec287ddb04` `js/src/vm/Caches.h:269-289`, `:337-343`) |

- M (RD2): allocated bytes per run S 375.9 M against arm 0 427.3 M (-12.0%), 6 GCs each. The GC share is 2.59% (TD4), under the 4% line, so GC-2 stays closed.

### 4.4 The parser dependency items (LL; upstream issues by number)

- Parser stack (oxc#21953; the upstream PR #28929 is open):
  - pin `=0.158.0` with patch 0002 (22 sites) until the bump merges (M: the patch README);
  - the port: 0.160.0 adds `check_cover_binding*` (M: the scout), so T-SITES must list it;
  - the guard: fix the release abort at `l1.rs:667` first (the D5 regex case, n 83360; M, DL M14-P2-SCOUT-READ). H01 allows 2 more source patches (D);
  - the tests: T-HOLES, l1 and depth in release, on the 4 targets. Drop 0002 only when upstream has the check.
- The CHARCODE stack limit (owner item 1 of DL M15-P1-SET-CUT): the arm skips the host stack check, so an arm hit makes no stack test (M: base 8 throws, head 0). It needs an owner word in the merge row and a test "RangeError at some depth". A check on the arm costs about 0.26 pt (G).
- The report on "an identifier-hash denial-of-service in the parser dependency, reported privately by the owner": ep9 keeps exact pins; each bump gets a check in scratch only; an ep9-side guard design exists (est. 6-8 agent-h, G) and does not close the item alone (LL, from OL M6-ORCH-1857); no public text holds its mechanism, inputs or numbers; ep9 sends nothing (the owner acts).

---

## 5. Process and calendar lens (LP)

### 5.1 Month-15 errors and the rule each needs (M: OL rows)

| OL rows | Error | Rule for v21 (G) |
|---|---|---|
| M6-ORCH-1703, -1714 | no SIDECI on side branches: a rustdoc red came late | one SIDECI before a read or a merge |
| M6-ORCH-1714 | a watcher field shift missed 2 fails for 1 h | split on the pipe character; test the watcher on a live run |
| M6-ORCH-1721, -1758, -1800 | values restated by hand or rounded | copy the public row; compute by script |
| M6-ORCH-1767 | a brief broke the D3 invariant | the brief cites the line |
| M6-ORCH-1795 | a 1e-6 word against a spread of 7.7e-05 | a tolerance comes only from A/A data |
| M6-ORCH-1810, -1811, -1816 | the dry form skipped the build and wl; an exact check on a random seed; box 1 VOID | stubs run every step; audit each exact check |
| M6-ORCH-1819, -1821 | a FAIL read as stale; the path N >= 2 never ran | a FAIL needs a cause; fake every box order |
| M6-ORCH-1822, -1824 | a wait on a sibling's file; a sha typed by hand | wait on the pid; paste shas |
| M6-ORCH-1787, -1826, -1828, -1829 | VM jobs in series, VMs idle, 50-min suites on the Mac | run in parallel; queue both VMs; a suite over 1 min goes to ep9-arm64 |
| M6-ORCH-1843, -1849 | a false JIT claim; a 24 h run against the dates | cite file:line; check the time |
| M6-ORCH-1850, -1852 | the MH16 check brief read only the drift part; SIDECI red | the checker runs the full CI step |
| M6-ORCH-1851 | an azbox put nested a dir | list the remote path |
| the carry q1-q3, mh-clause b1, fuzz-h A1-A3, vmq1 A1, kit F1 checks | quotes that the files did not hold | quote only bytes that grep finds |

### 5.2 Open for plan v21 (LP)

- The 10 open items O1-O10 of the clause row (DL:6820). The carry row answers O1 and O8 for month 15 (DL:6821). DC §7 gives a v21 item for each of the others (D).
- From the OL: the C1 cap of the CTOR-FIT fix R-C1 (M6-ORCH-1759); the frames golden file and the T1 rule (M6-ORCH-1753, C2, C5); the SHAPE-CACHE hash lever (M6-ORCH-1754); the CHARCODE stack limit (owner call; M6-ORCH-1755, -1806); the arm-test lesson (M6-ORCH-1807); the `to_boolean` callee (M6-ORCH-1800); the box time (M6-ORCH-1841).
- Tools: compare-v4.py and testcounts.py (M6-ORCH-1782); par-tests.sh (M6-ORCH-1791); the shard argument and the 1 Linux WRONG of the box script (M6-ORCH-1837); the substring token match at `job.sh:255` (M6-ORCH-1853).
- Routes (M: the routes file): ADR-DRIFT-DATED-RECORDS (c) medium; H15-212-BENCH-TREES, ADRLINE-IN-CODE-COMMIT, H15-UNUSED-PINS (c) low; all due M2-exit. MC-w61-1 (a) moves to the SET-15 merge tag; MC-w61-2 (c) closes 3 rows; neither is in the routes file yet.
- M: 37 open routes are due in month 15 (M15-P0 13, M15-P1 10, M15-P2 6, M15-P3 8); 0 are due in month 16. Each needs a close or a new due date.

### 5.3 The calendar (+0800)

| Date | Item | Source |
|---|---|---|
| 11-29 15:42 | M15-FUZZ-H, 8 h on both VMs; end est. 23:57-00:32 (D: t0 + 8 h 15 min to 8 h 50 min, the README form; OL M6-ORCH-1866 says about 00:00-00:40); the stop commands at +10 h 10 min with no end | M: the FUZZ-H README and start time, OL M6-ORCH-1866 |
| after FUZZ-H | M15-FUZZ-H-READ, the null ledger, M15-END-N (line (5c)), R29, plan v21 | DL M15-P1-SET-CARRY [1] |
| 11-29, about 17:23 | SIDECI 46239058102 on MH17 ends (D from MH16 1 h 43 min); 68 of 68 makes MH17 the named head | OL M6-ORCH-1865 |
| 12-01 to 12-07 | month-16 step 0: the rows public, the clause job alone, read once | DC §5 |
| by 12-06 | MODES-CHECK w62 (w61 + 7 days, G), or at the first m16 tag | P20 §11 |
| 12-07 | the carry stop (else NOT MERGED, P4a); the A1H-JOIN READY line | DL:6821 (iv); P20 §3, §5 |
| 12-08, then 12-22 | DEPS-BUMP-3 dispatch, not before; no A/B read across it; a MODES check at its merge | P20 §9, §11 |
| month end | counted fuzz, longer, both VMs; uncounted fuzz only on a VM with no timed or queued job | OL M6-ORCH-1842 |

- M (grep 0): no record names the month-16 phases or tags. The v20 form gives (G): P0 the base, P1 a set (`m16-p1`), P2 a lever (`m16-p2`), P3 the end (`m16-p0` if no merge); SET-15 is the first month-16 merge (P20:7, :40-42; DC §5).

### 5.4 Facts after the lens notes (M: OL M6-ORCH-1868)

- The arm64 Fuzzilli lane of M15-FUZZ-H failed at its build: the aarch64 link of `ep9_cli` with GNU ld 2.42 stops on a hidden symbol from 2 rlibs. The 6 cargo-fuzz lanes run on; x64 runs all 7 lanes. The orchestrator call: no patch in the run; a FAILED step in the read row ("the first Fuzzilli run of the aarch64 JIT" did not happen); the fix is a month-16 (a) item; an uncounted diagnostic job tests build-flag fixes on the idle arm64 cores.

---

## 6. The month-16 options

DL M15-PRE-MONTH16 line (5c) reads: "SET-15 NOT RUN, or all of (1)-(4) below ─► the status restates the option paper with K (keep the cell and go on) as the default; H and R are owner actions" (M; DL:6753). With the clause stop, no end Path B and no TD-5 run, so lines (1)-(4) read below and line (5c) applies (M; DL M15-P1-SET-CARRY "THE COSTS OF THE STOP"). The carry is not a new direction: it is the registered next step of the stop. So plan v21 is a K plan with the carry as step 0. This record states the owner actions; it does not choose them.

### 6.1 K: the ranked options (est.; ranked by readiness, then by est. gain per agent-hour)

| Rank | Option | est. value | Box-h | agent-h | What it needs first |
|---|---|---|---|---|---|
| K-0 | **the SET-15 carry** (month-16 step 0) | x1.0650 jitless / x1.0724 jit as read (M); the merge adds no new A/B | 0 (PD4); x64 clause job ~17 min (D on G); GitHub bench pair ~1 h (G) | ~8 (G) | SIDECI 46239058102 = 68 of 68; plan v21 with the cond (i) reading (§2.3); AB96, G8 and PREREG public; FUZZ-H ended on x64; done by 12-07 |
| K-1 | A1H-JOIN (7d8df702), the month-16 base | 0 (no gain claim) | 0 | 3 (G) | after the carry merge (cond (iii); G) and before the bump (P20 §9) |
| K-2 | DEPS-BUMP-3 (oxc 0.160.0) | 0 | 0 | 10 (G) | dispatch 2026-12-08; the F1-F7 list; T-SITES with `check_cover_binding*`; the `l1.rs:667` fix |
| K-3 | MEGA-LEAN (load + store) | x1.004 / 1.008 / 1.012 (G) | one cycle read (G) | 15 (G) | a TD-5 cycle line in a named form (no vPMU on ep9-x64); line (3) of M15-PRE-MONTH16 |
| K-4 | NL-1 stage 1 | x1.000 / 1.005 / 1.012 (G) | in a set A/B | 10 (G) | a design; a priced term by rule 118 |
| K-5 | LIST-FIT (a) | x1.0015 (G) | in a set A/B | 4 (G) | a priced term before its gate data |
| K-6 | a set of K-3 + K-4 + K-5 | x1.0146 at center (D on G), under the floor x1.015 | about 2.02 per read (D, §3.2) | 29 (G) | a fourth member or a higher measured price |
| K-7 | JIT-LEAN-V2 | jit x1.0018 (G) | in a set A/B | 8 (G) | drops if the carry merges and line (1) reads above (§4.2) |
| tool | CTOR-X64-COUNT | 0 | 0 (CI) | 2-3 (G) | it anchors the rule-118 price on x64 |
| fix | the arm64 Fuzzilli link (OL M6-ORCH-1868) | 0 | 0 | small (G) | the diagnostic job result |
| fallback | P4a (on NOT MERGED): S + LIST-FIT priced, a new A/B | x1.0650 at read 2 (M; a new read) | about 2.02-3.03 (D) | ~10 (G) | before 12-08 or after the bump merge; F1c and the clause before box 1 |

### 6.2 The cases against the need (D on G; the m13-p1 low ends; the R27 planning t)

| Case | jit low ends | jitless low ends | All 4 >= 1.000? |
|---|---|---|---|
| no merge (now) | 0.983 / 0.985 | 0.993 / 0.996 | no |
| K-0 merged | 1.027 / 1.029 | 1.035 / 1.038 | yes, by 2.7-3.8 pt |
| K-0 merged + K-6 at center | 1.036 / 1.038 | 1.045 / 1.048 | yes |
| K-6 alone at center (no merge) | 0.992 / 0.994 | 1.003 / 1.006 | no |

- D on G: each value is low end x exp(t x ln(gain)), with the jitless-cell gain used for K-6 in both builds (G).
- Only a gate read moves a low end. No end Path B ran in month 15. The m13-p1 low ends come from Cloudflare EPYC 9684X boxes; the month-15 A/B ran on ep9-x64 (EPYC 9V45). The host of the month-16 end Path B is not read here (O-4).

### 6.3 Owner actions (stated, not chosen)

| Option | What it is | Who acts | Facts that bear on it |
|---|---|---|---|
| H | a bare-metal x86-64 gate host | the owner buys or rents it | the cause of tau is not known (G); the month-15 null cells on ep9-x64: 3 of 32 intervals do not hold 1.000 (M, DL M15-P1-SET-VERDICT); ep9-x64 has no vPMU, so no cycles cell (M) |
| R | adopt the option-R text (DL M11-PRE-OPTION-R): item 10 reads t(jit) / t(jitless) <= 1.03 on both boxes, after the jitless cell passes item 3 | the owner says "adopt R"; one DL row | the m13-p1 pair t(jit) / t(jitless) is 1.016 / 1.009 (D, R28 §6.3); after a K-0 merge it is est. 1.009 / 1.002 (D on G: 1 / §4.2 pair) |
| k | 8 guard cells in place of 14 | the owner | SET-15 read 0 STRONG and 0 WEAK cells at k 14 (M), so k did not bind in month 15 |
| CHARCODE stack limit | the owner word on the arm with no stack check (§4.4) | the owner, in the merge row | base 8 throws, head 0 (M); a check costs about 0.26 pt (G) |
| the 2 parser texts | the stack-limit note on oxc#21953 and the report on "an identifier-hash denial-of-service in the parser dependency, reported privately by the owner" | the owner sends them, or not | no agent sends anything outward (P20 §9) |

---

## 7. What plan v21 must register before any month-16 data (rule 96)

| # | Input | Why | Source |
|---|---|---|---|
| P1 | M16-PRE-AB96 = form F1c with (1a)-(1d) and the null false-word rates (rule 104) | the carry row names it; (1)(b) cannot pass in the old form | §2.3; DL M15-P1-SET-CARRY |
| P2 | M16-PRE-G8: SET-15 +1 / +3 under the month-16 cap | month 15 spent 0; unspent G8 does not carry | §2.3; DL M15-PRE-G8 |
| P3 | M16-P0-SET15-PREREG with M by its full sha (MH17, or MH18 after a docs red) and the reading of carry condition (i) against the pins-file diff | the words name MH16 with an empty non-docs diff; the head has +8 lines in one xtask file | §2.3, §9.1 |
| P4 | the R run of line (3) and the run pair of line (2); per-run printing | the count step runs the head only; (3) per run was UNPROVEN | §2.4 |
| P5 | the order of the month-16 base: the carry merge, then A1H-JOIN, then DEPS-BUMP-3 | condition (iii) and the time stop | §2.4, §5.3 |
| P6 | the rule-111 meaning of "timed path" (the CODE_HEAD tree on the switch path list), and one clause read per merge head | O2, O3 | DC §7 |
| P7 | the box form: C1, C2, C3 in; L out (1 timed lane); C4 not in; S1 on the Mac; the kit suites on ep9-arm64; the `--selftest` shard argument; the Linux defect fixed | the proof results | §3.1, §3.2 |
| P8 | the cap split: the method part stays, the cost part drops; box-h a log value | the Azure VMs have no usage limit | §3.3; OL M6-ORCH-1842 |
| P9 | the arm64 rules while a timed x64 box runs, and the A/A proof of that form | a lost box from an azbox call or a box-count hit | §3.4 |
| P10 | the TD-5 cycle line form (a cache-sim form or a PMU host), if MEGA-LEAN is a member | no vPMU on ep9-x64 | §4.1 |
| P11 | a priced term by rule 118 for each new member; the price anchor on P / 0 and S / P | the price was low by 1.48-2.59 in ln | §2.1, §4.1 |
| P12 | the ADR record steps at READY, the set cut and the MH draft; the OQ-1 drift rule | 1.57 M tokens and one head in month 15 | §2.6 |
| P13 | the month-16 phases, tags and the switch row; the month-17 direction lines | no record names them | §5.3 |
| P14 | the 37 past-due routes: close or new due date | all due in month 15 | §5.2 |
| P15 | the overrides of M15-PRE-MONTH16, each with its new fact, if plan v21 takes another direction | the words of that row | §6 |

---

## 8. Open questions

| # | Question | Why it is open | Who |
|---|---|---|---|
| O-1 | Is MH17 the merge head? | SIDECI 46239058102 was running at the round | the SIDECI read |
| O-2 | Does the pins-file diff break carry condition (i)? | the words name an empty non-docs diff; the file is read only by xtask and is off the switch path list | plan v21 (P3) |
| O-3 | Will the 88 B class stay the only class on a new MH binary? | 17 rows x 2 builds have no P-sig data; other CSS bytes can move | the clause job |
| O-4 | Which host reads the month-16 end Path B, and how does it tie to the m13-p1 low ends? | the A/B moved to ep9-x64; the gate read is from Cloudflare boxes | plan v21 |
| O-5 | What causes the arm64 second allocation stream form (1 of 33 runs) and the knob 0 of 32? | not explained (C1A) | a 0-box study |
| O-6 | Why did the run suite fail on Linux (rc 94 against "stop rc 0")? | the cause is not read (G: `run.sh:521-522` under bash 5.2) | a kit fix |
| O-7 | Does running arm64 work beside a timed x64 box move the A/B? | no data | the A/A proof (§3.4) |
| O-8 | Is the price model low for every member, or only for this set? | one set, one read | CTOR-X64-COUNT and the next read |
| O-9 | OQ-1: pins or move to HEAD for dated ADR records? | the base practice moved cites since M11-P3 | plan v21 (P12) |
| O-10 | What fixes the aarch64 Fuzzilli link? | the diagnostic job runs | the job read |
| O-11 | H, R, k, the CHARCODE stack word, the 2 parser texts? | owner actions | the owner |

---

## 9. Verified, not verified, limits

### 9.1 Checked again by this writer (the 3 facts that carry the most weight)

1. **The read-2 values (M, checked).** The read-2 text has sha256 c4e2953de6f41edd, as DL M15-P1-SET-VERDICT names it, and 240 lines. Line 43: "decision cell: n 62, median 0.9390, interval 0.9360-0.9409 (sorted pairs 23 and 40)". Line 39: A/A n 31, median 1.0003, interval 0.9973-1.0053. Lines 49-54: M1, M2, M4, M5 (0.9325), M6 (0.9359) pass. Line 240: "M15-P1-SET-PREREG VERDICT: MERGE (2 boxes; decision-cell pairs 62)". A recount with `python3 -I`: 1 / 0.9390 = 1.06496, 1 / 0.9325 = 1.07239, ln(1 / 0.9390) / ln(1.032560) = 1.962. The R27-t cases of §4.2 and §6.2 recount the same.
2. **The C1 class (M, checked).** The x64 summary has sha256 bd85af7f and the arm64 summary 046a8cf4, as the carry row names them. The x64 TS pairs S vs MH read "GC 2 (the same since): marked +88, next_budget +88, precise +0, css_only +88, eph 0 x 128; CSS-only roots in X only: 16:88", in both builds, and "CLASS ARTIFACT, FIXED". The arm64 summary reads "CLASS NOT SEEN" and "jit/octane-typescript mh count ... alloc stream 2 forms". The sigs a294aa81, 4839ddf5 and a172393c match the clause row.
3. **The non-docs diff of the merge head (M, checked).** `git diff --stat 527728ad ec5a83da -- . ':!docs'` prints one file, `tools/xtask/src/exit/adrline-pins.tsv`, 8 insertions. By commit: 40ef8891 +2 (MH16), 1217ad95 +6; 360b29f7, c96b05ed and ec5a83da change docs only; all 5 commits are signed (%G? G). The carry row words for condition (i) are as quoted in §2.3 (DL:6821). The switch path list (DL:6752) does not hold `tools/`.

Also read again: the M15-PRE-MONTH16 lines (1)-(6) (DL:6753); the set line x1.032560 (DL M15-P1-SET-CUT); DC §5-§7; the box-time verdict lines (PBTC:140-143) and the kit table (KIT); the plan v20 §9, §10.2 and §11 text; OL M6-ORCH-1839-1868; the open-route count (37, by due phase); the V8 cite (`interpreter-assembler.cc:822-824`: `LoadFeedbackVector` is one register load) and the SpiderMonkey cite (`Caches.h:269`, `:343` `NumEntries = 1024`) at the named commits.

### 9.2 Not verified

- Every month-16 gain and every case of §4.2 and §6.2 (G inputs; t is a planning number).
- The agent-hour guesses of §4.1 and §6.1.
- "Other CSS bytes equal (GC 1 880 B, GC 5 352 B)" (LM; not read again).
- The JSC cite lines 2527-2550 (lines 2520-2526 show the frame set-up in place; the rest was not read again).
- The SIDECI end time of MH17 (D from one earlier run).
- The cause of the Linux run-suite defect (G).
- That the 2 VMs are on different hosts (G).

### 9.3 Limits

- One SET-15 read on one VM; one C1 job per host.
- The C1 data came after the stop; it is cause data. The F1c form is chosen on seen data, and the carry row says so.
- The levers lens uses the TD-4 shares on m13-p1; the S shares are D on G.
- The lens notes were written before OL M6-ORCH-1868 and before the MH17 SIDECI result.

## Sources

- DL rows at 1851d9d8: M15-PLAN-D1, -D12, -D13, -D14; M15-PRE-AB95, M15-PRE-G8, M15-PRE-SWITCH, M15-PRE-MONTH16; M14-P2-SCOUT-READ; M15-P1-SET-GATE, M15-P1-SET-CUT; M14-P2-A1H-READY; M15-P1-SET-PREREG, -FILL, -FILL-R1, -FILL-R2, -RERUN-3, -VERDICT, -MH-CLAUSE, -CARRY; M15-P2-PICK; M15-FUZZ-H; M13-P1-GC-MERGE-CALL; M13-TD4-READ; M10-PLAN-D50; M11-PRE-OPTION-R.
- OL M6-ORCH-1700 to -1868.
- Plan v20 §0.1, §3, §9, §10.2, §11 (orchestrator copy, sha256 657bd4f7).
- The month-15 scratch records: the SET-15 read texts (read 1, read 2, the read-2 null ledger); the clause read and its check; the merge-path decision, facts, MH16 check and carry check; the C1 cause summaries (x64, arm64); the box-time design, the VM phase note, the Mac dry-form note and the box-time proof summary; the kit self-test summary on ep9-arm64; the MH16 records (prep, row-3 sort, routes); the FUZZ-H README and start time; the tag checklist.
- The routes file of the orchestrator (open routes by due phase).
- ep9 code: `tools/xtask/src/exit/adrline-pins.tsv` and `git diff` 527728ad..ec5a83da; `ci.yml:231`, `records.rs:45-47`, `:444-487` (by LM at MH17); `run.sh:363-365`, `:521-522`, `:1010` (the box kit, by LB); `crates/ep9_frontend/src/l1.rs:667` (DL M14-P2-SCOUT-READ).
- [R27 §0, §1.4](27-m2-month14-plan-research.md), [R28 §4.2, §4.3, §6.3](28-m2-month15-plan-research.md).
- Outside: `v8/v8@932ddd7ca4` (`src/interpreter/interpreter-assembler.cc`); `WebKit/WebKit@f30433b25d` (`Source/JavaScriptCore/llint/LowLevelInterpreter64.asm`); `mozilla/firefox@ec287ddb04` (`js/src/vm/Caches.h`); upstream oxc issue #21953 and PR #28929.
- This record has no artifacts dir: every number it uses is in this text.
