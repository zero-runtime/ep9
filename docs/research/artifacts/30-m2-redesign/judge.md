# Judge: the 3 M2 redesigns, checked and scored (2026-11-30)

Role: judge and adversarial critic of workflow M2-REDESIGN (OL M6-ORCH-1944, -1946). Read only. 0 builds, 0 VM jobs, 0 network.
Inputs read in full: r1-history, r2-gate, r3-engine, r4-roadmap, d1-gate, d2-engine, d3-process (this folder), and `S/m2/m16/pathb-port/tie/compare.txt` (TIE, all 417 lines).
Sources checked by me: the repo at `origin/m2/m16` = 7a1b72cc8ea5 (M: `git rev-parse`), by `git show`; the merge-head draft 527728ad (on `origin/m2m15/p1-set15-mh16`); RD1 = `S/m2/m16/kit-r3/reads/read-1.txt`; the null ledger by `git show`; OL rows M6-ORCH-1920, -1932, -1941 to -1948; plan v17; the owner's standing rule notes (MEM; not in the repo).
I re-ran the d1 calc script and the d3 script from their files (python3 -I): the printed output matches each file (Appendix A).

**Marks.** **M** = measured (file:line, row id or command). **D** = derived (the math is shown). **G** = guess or judgment.
**Short names.** S = the orchestrator scratch root (not in the repo). DL = `docs/decisions-log.md` at 7a1b72cc. 09 = `docs/plan/09-milestones.md`. 10Q = `docs/plan/10-quality.md`. OL = `S/m1m6/decisions.md`. MH_DRAFT = 527728ad. pt = 0.01 of a ratio. Gate ratio = node time / ep9 time (above 1 = ep9 faster). A/B ratio = t(new) / t(base) (below 1 = new is faster).

---

## 0. The verdict on one page

```
 SCORE (1-10; 10 = best)                 d1 gate     d2 engine    d3 process
 time to M2 exit / next real tier work      6           8            7
 truth (no false parity, no hidden cost)    7           5            4
 keeps every user rule                      8           8            6
 risk (10 = low risk)                       5           6            5
 cost (10 = cheap)                          7           6            8
 first result fast                          6           7            9
 TOTAL                                     39          40           39
 TOTAL with truth counted 2 times          46          45           43
```

**No design wins alone.** The sums are within 1 point. Each design has one strong part and one part that must not go in:

```
 TAKE                                                       REJECT
 d1  DEBT-5b form (M2 stays OPEN, floor, due M5 exit)        GC-4 as the new gate rule (it is weaker on the jitless cell)
     lane rule for switch-path merges; per-read cost caps    READ-2 2-binary form NOW (new kit, noise not measured)
     the HOST-TIE need math (x1.062 jit / x1.033 jitless)    "H = a host picked for its result" (the 7763 was named before)
 d2  S17 = P + CHARCODE' (seam after the host test)          R "word for word" with a tuned 1.040 high end
     ladder (S then P, both heads named before data)         date box 12-07 with floor 0.90 (below today's 0.942)
     T1 design ADR that fixes the IC/feedback address (NL-2) item-8 count rule on older trees
 d3  car 1 = P as the pilot (first merge 12-01)              door W = "M2 exit" with debt + public m2-exit tag
     clause as a CI job; ticket + 1 verdict row; train      door R median form chosen after the data
     exit-tail prep now (fuzz worker line: 42.7 h -> 16 h)   MODES-CHECK not at each phase tag (a user rule)
```

**The 6 most important defects** (details in §1):

1. d1 and d2 say the merge head drops the CHARCODE hop. **False**: MH_DRAFT keeps it (M: `git show 527728ad:crates/ep9_vm/src/interp/slow/call.rs`:1299, :1601, :1610).
2. All 3 designs change option R beyond its registered words. The DL text says "this text is the rule, with no word changed" (M: DL:6099). d2 calls its form "word for word" (false). The standing verdict rule reads an interval, not a median (M: 10Q:154).
3. d1 says GC-4 "is not a weaker claim". **False** for the jitless cell: d1's own calc gives a false pass at exact parity of 2.3% (old rule) against 5.1% (GC-4) (M: Appendix A, block 5).
4. d3 door W writes "M2 exit with x86 TS parity debt" and tags `m2-exit`. This is against 09:265, 10Q:158 and the user rule "prefer the reversible option" (M: MEM).
5. d2 date box floor U2 = 0.90 is 4.2 pt under today's worst TS low end (0.942, M: TIE:398). The floor tests nothing (D).
6. **A risk that no design holds:** each design reads the gate after every merge. If the true cell sits at parity, the chance of a false pass grows with each look: 3 looks under GC-4 give 14.5%, 5 looks 23.0% (D on G, §1.4). Fix: the exit read of the frozen candidate is the read of record (d3 R14 has it; d1 drops it).

---

## 1. Fact check: design claims against the research files and the sources

### 1.1 False or unsupported claims

| ID | Design § | Claim (short) | Verdict | Evidence (source) | Effect, and what to do |
|---|---|---|---|---|---|
| J1 | d1 §2.2 C-B | "the arm switch adds code that never ships: 6 side handler copies (TO-BOOL), one extra hop (CHARCODE)" | **FALSE for the hop** | MH_DRAFT: `call_property::<1>` returns `char_code_arm(...)` first (M: 527728ad slow/call.rs:1299); for another host function the arm exits to `call_property_host1_from`, which "reads the FunctionInfo and the host function again (2 loads)" (M: :1601, :1610). r3 §0 item 4 and §2.4 (a) say the same | The CHARCODE half of the raytrace jit story is a ship cost too. The fix (CHARCODE': test after the host test) is still right. Write "code that the merge form keeps (hop) or drops (side copies)" |
| J2 | d2 §0, §2.1 (3) | "the merge head deletes both"; "both STRONG cells measured code that does not ship" | **FALSE** | as J1. d2 cites `294e55eb` (the code head), not the merge head | as J1. The S17 fix stays right; the reason text changes |
| J3 | d1 §2.2 C-B | "both STRONG cells of SET-16 come from that part" | **OVERSTATED** | raytrace jit S/0 on the same 10 binaries: 0.9992 (SET-15 r2) then 1.0127 (SET-16), z +8.3 (D: r2 §3.5). r3 §2.4 names "session draw" as candidate (c), "likely a large part" (G). d1 C-A itself calls it a jump | The attribution S/0 = P/0 x S/P is a ratio of medians, not a cause. Say "t0-branchy jitless: likely TO-BOOL (by code); raytrace jit: cause not known" |
| J4 | d1 §2.2 C-A | "months 11-16: 5 reads with a TS gain >= x1.015; 2 merged, 3 stopped by the method" as proof that "the read form kills sets by its own noise" | **OVERSTATED** | of the 3: WIDE-SET likely a real cost (t0-loop jit 1.0155, Ir +0.382%; M: r2 §2.3, DL:6370); SET-15 stopped by the clause and the carry words, not by noise (M: r1 §7 L1). Only SET-16 is a likely noise stop (G: r2 §3.5) | The noise claim rests on 1 read. Keep the confirm stage (it is cheap), but do not sell it as the main cause |
| J5 | d1 §5.2 | "GC-4 is not a weaker claim. It is stricter where the noise is large" | **FALSE for the jitless cell** | d1 CALC block 5, re-run by me: at a true ratio 1.000, jitless-cell noise: old rule 2.3%, GC-4 5.1%; no session noise: 0.0% against 1.3% (M: Appendix A) | Under d1 the jitless cell is the only TS cell still read against node. GC-4 doubles its false pass at parity and was chosen after the HOST-TIE data. Do not adopt GC-4 as the gate rule |
| J6 | d1 §5.2 | "at exact parity ... at most 1 in 16 = 6.25% (D: sign test)" | **CONDITIONAL (G, not D)** | the bound needs 4 independent session medians centred on the true value. d1's own NULL-1 puts sessions 1-2 on one VM start (d1 §6 action 7); one VM type for all sessions can share an offset | A shared host offset breaks the bound. Mark it G |
| J7 | d1 §5.8 | H rejected because "a host picked for its result is a false claim" | **UNSUPPORTED** | "The owner action names an EPYC 7763 (Zen 3) gate host" (M: docs/research/22-m2-stuck-causes.md:239); "The 7763 is the owner-named gate host model" (M: DL:6243; plan-v17.md:65). It was named before the M2 results | H is the registered gate host model, not a pick by result. It stays an owner purchase (10Q:158). Fix the reason text |
| J8 | d1 §6 action 10, §5.2 | "one binary, one read": the READ-2 read of a head is its gate read; then tag the exit candidate and start the tail | **GAP** | the tail list (counted fuzz, Mac window, Windows cells, exit inputs) has no Linux x64 exit read on the frozen candidate (M: d1 §6 action 10, §4.1) | With a gate read after every merge, false passes add up (§1.4). Keep an exit read of record on the candidate |
| J9 | d1 §9 | "A timed job that is ready waits up to 19 h" | **NO SOURCE** | no file or row is cited | Cite or drop |
| J10 | d1 §2.3 | "The jitless cell clears with margin after S or S' (M input, D)" | **DEPENDS ON G** | needs t >= 0.8. At t 0.66, S' gives a session-1 jitless low end of 1.004 (M: Appendix A block 2). t on ep9-x64 is not read (M: TIE:408-409 "RULE 101 jit / jitless: NOT READ") | Mark D on G. Plan for the K set |
| J11 | d2 §5.1 | jit build "in the R form (DL M11-PRE-OPTION-R, word for word ...)": "session median <= 1.030 and interval high end <= 1.040, in both sessions"; R also covers the jit half of item 3 | **FALSE ("word for word")** | DL:6099: "item 10 on linux-x64 reads the same-round bound t(jit)/t(jitless) <= 1.03 on both boxes ... then this text is the rule, with no word changed" (M). The verdict rule: "Pass: the whole interval is on the pass side" (M: 10Q:154). d2 set 1.040 after it saw the session-1 high end 1.034 (M: d2 §5.1 says so) | A line tuned to pass the seen data is a moved goal post. Use R in its words with the 10Q:154 interval |
| J12 | d2 §4.2 | "the cross-binary null cells on Cloudflare crossed 1.010 in 6 of 60 (M, R2 §3.1)" | **FALSE** | the 6 cells are 5 `AA` cells (arm 0'/arm 0, one binary) and 1 `IDENTITY` cell (aW1/a0, one binary) (M: `git show origin/m2/m16:docs/measurements/ab-null-ledger.tsv`, kind and cell columns). No cross-binary null data exist on either host | d2's reason to reject the 2-binary form is wrong; the true reason is "no 2-binary null data yet" |
| J13 | d2 §5.2 | "U2 uses 0.90 because PLAN already uses 'within 10%' for a host tolerance (09:66)" | **UNSUPPORTED** | 09:66 is the Windows-to-Linux cross-host rule (M: 10Q:157 P0-WININT text), not a floor against node. 0.90 is 4.2 pt under today's worst low end 0.942 (D) | U2 tests nothing. With U1, U3 true today (M: TIE:405; r4 §3.1), D-4 is a dated waiver of 09:4 on 12-07. Use a floor near the cells (d1: medians >= 0.980) |
| J14 | d2 §2.2 | "S / P: 0.9763, 0.9759 (M RD1:43, :45, :228-232)" | **WRONG CITE** | S/P is at RD1:117, :119; RD1:228-229 are TS peak RSS lines (M: `grep -n`) | Fix the cite |
| J15 | d2 §5.4 | item-8 count rule: CPU-h on any ancestor tree count; >= 100 CPU-h on the exit head | **A GATE CHANGE NOT NAMED AS ONE** | the registered rule counts the batch in the exit month on the candidate (M: r1 §4 L11; r4 §3.1, V12-D22). d2 K5 then bans "a second change of a gate line" while D-3, D-4 and this rule are 3 changes | Reject. The d3 worker fix (12 of 24 children) cuts the batch from 42.7 h to 16.0 h on x64 alone (D: 512/12, 512/32); both VMs give about 10.7 h (D: d1 §4.2) |
| J16 | d2 (whole) | overrides lines (4) and (5c) of DL M16-PRE-MONTH17 without naming them | **PROCESS MISS** | the row says "a plan v22 that takes another direction names the line that it overrides and the new fact" (M: DL:6929) | Name them (d1 §7 and d3 §5.1 do) |
| J17 | d3 §5.1 door W | "Words: 'M2 exit with x86 TS parity debt'"; tag `m2-exit` by 12-14 | **AGAINST 3 REGISTERED LINES AND 1 USER RULE** | 09:265 "M5 may start only if the 7-kernel geomean, Octane-7, TS-workload and memory gates all pass"; 09:262 §5 is the valve "for M2 gate 2" only; 10Q:158 "An AGREE below cell ... blocks the M2 exit, and so does NO AGREEMENT" (M). User: "never do destructive or hard-to-reverse public actions silently ... prefer the reversible option" (M: MEM); origin is a public repo (M: MEM) | An exit tag with an open cell is a parity claim in public that is hard to take back; M3 close follows it (09:27). Keep M2 OPEN under any debt (d1 DEBT-5b form) |
| J18 | d3 §5.1 door R | "the session median of t(jit)/t(jitless) is <= 1.03 in both sessions"; the median is justified by DL M13-END-PATHB and line (1) of DL M16-PRE-MONTH17 | **WEAK SUPPORT** | line (1) is a direction line for JIT-LEAN-V2 (>= 0.990), not a gate verdict form (M: DL:6929). The verdict form is the interval (M: 10Q:154). d3 admits the choice is made with the data seen | Use the interval form. If it fails, the jit half goes to the debt path |
| J19 | d3 §4.2 car 1 | "P = CTOR-FIT, SHAPE-CACHE, SRC-HASH (no code change; the SET-16 binaries have arm P)" | **AMBIGUOUS** | if read on the SET-16 binaries, it is a third read of binaries read in SET-15 r2 and SET-16 r1 (M: DL:6938 "10 of 10 lines equal"), picked because their seen P cells were clean (M: RD1:116-119, :198-211). d3 action 4 builds MH_P | Read P on a fresh head with all lines fixed before data. A new independent read is valid; reuse of old binaries is not (K2 "a head is read once") |
| J20 | d3 §7 | MODES-CHECK "does not run at each train tag (a logged change of how the weekly user rule is applied)" | **AGAINST A USER RULE** | "at every phase tag and at least every 7 days of work, run the MODES-CHECK workflow" (M: MEM) | The orchestrator may not change a user rule. Keep phase tags at cycle ends, or run MODES-CHECK at each phase tag |
| J21 | d3 §5.3 | "Tag m2-exit by 12-14 about 75%" | **MIXES 2 CLAIMS** | the 75% counts door W debt exits (M: d3 §5.3 basis) | Report "pass exit" and "debt exit" apart |
| J22 | d3 §4.3 item 5 | "the mean of months 8-16 was 16.8 M a day (317.0 / 18.9)" | **INCONSISTENT INPUTS** | r1 gives 317.0 M (117 of 697 rows with no count); r4 gives 287.2 M (151 rows with no count) from the same usage.tsv (M: r1 §6.1; r4 §2.3) | Both are low bounds. Use a range 15.2-16.8 M a day |

### 1.2 Claims that I checked and that hold

| Design | Claim | Check (M or D) |
|---|---|---|
| all | HOST-TIE item 3: jit 0.951 [0.942-0.962] / 0.975 [0.972-0.978]; jitless 0.977 [0.968-0.986] / 0.985 [0.980-0.990]; AGREE below | M: TIE:29, :85, :398, :402 |
| d1, d2, d3 | need at the 4 low ends x1.0616 / x1.0288 / x1.0331 / x1.0204 | D: 1/0.942, 1/0.972, 1/0.968, 1/0.980 |
| d1, d2 | the other x86 items on ep9-x64: Octane-7 1.92-1.99x QuickJS, v8-v7 1.14-1.19x, splay 1.19-1.22x, memory 0.75 of node | M: TIE:27-30, :83-86, :148 |
| d1, d2, d3 | R cell 1.026 [1.018-1.034] / 1.011 [1.003-1.014] | D: inverse of TIE:363 |
| d1, d2 | CPU-time TS cells jit 0.979 / 1.000, jitless 1.000 / 1.007: the CPU form does not pass on this host either | M: TIE:286, :316 |
| d1 | 16 of 60 group-D cells have session intervals that do not overlap | M: TIE:50-79, :106-135 (count of "NO"; Appendix A block 4) |
| d1, d2 | the VM is deallocated after each session (each session has its own VM start) | M: OL M6-ORCH-1941, -1946 |
| d1, d3 | a 60 s smoke got an 18,092 B row, 4 agents, 38 min | M: OL M6-ORCH-1945 |
| d2 | V12-D3 says RT starts "the month after the M2 gate passes on the mac"; the Mac TS cell passed from 11-16 | M: DL:4455; r1 §2.2 (MR8:52-53) |
| d2 | the user rule names "gate interpretation" as an orchestrator decision | M: MEM |
| d2 | ep9 has no `MADV_HUGEPAGE` call; THP mode is `madvise` on ep9-x64 | M: `git grep -i hugepage origin/m2/m16 -- crates/` (0 lines); TIE:9, :386 |
| d2 | `ep9_masm` has 15 files; `ep9_baseline` does not exist | M: `git ls-tree origin/m2/m16 crates/` |
| d1 | `run.mjs` already runs 2 ep9 subjects (ep9, ep9-jitless) in the same rounds | M: `git show origin/m2/m16:tools/bench/cross/run.mjs`:116-119, :248 |
| d3 | the clause readers `oracle.py` and `lines23.py` exist with self-tests and mutants | M: OL M6-ORCH-1920, -1932 |
| d3 | A1H-JOIN changes `Cargo.lock` (a switch-path file), so it must merge outside an open read | M: `git diff --stat origin/m2/m16 8d5b7fd9 -- Cargo.lock` (1 line) |
| d1, d2, d3 | P / 0 TS x1.038 / x1.036 and all 14 P/0 guard medians <= 1.0031 | M: RD1:116, :118, :198-211 |
| d1 | its calc output (blocks 1-6) | M: re-run, identical (Appendix A) |

### 1.3 Research-level facts that all designs inherit

| # | Item | Status |
|---|---|---|
| R-a | "the same engine code" on HOST-TIE: `m15-p0` = `m13-p1` engine + SIMD-DISPATCH (9 files, +1,682 / -234) | G that SIMD-DISPATCH does not touch TS. Support: GitHub 9V45 legs before SIMD-DISPATCH read 0.945-0.959 (M: r1 §3.2), so the host explains the gap (D on M) |
| R-b | transfer t on ep9-x64 | not read (M: TIE:408). Old host: 0.63-0.93 (M/D: r1 §5.2, r3 §1.1). Every "after a merge" low end is D on G |
| R-c | the jump rate behind "22% false GUARD-FAIL" | 1 event in 28 cell-reads; 95% range 6-73% (D: r2 §3.4). A size, not a rate |
| R-d | token totals | r1 317.0 M vs r4 287.2 M from one file; shares are +-10 pt (G) |
| R-e | arm S raised TS jitless peak RSS by x1.0451 (295,054 / 282,324 KiB) | M: RD1:229. No file names it. The G7 caps have room (0.75 of node, cap 1.2; M: TIE:148). Read MEMREAD in the next read |

### 1.4 The risk that no design holds: many looks at the gate

All 3 designs read the gate after each speed merge (d1 READ-2 = gate read; d2 Path B after each T0 merge; d3 GR-n after each car). Small merges (JIT-LEAN-V2 x1.002, JUMP-INVERT, DEPS-BUMP-3) make new binaries with almost the same true cell. Chance of at least 1 false pass if the true cell stays at exact parity (D on G: 1 - (1 - p)^N; independent looks):

| Rule, cell noise | p per look (M: Appendix A block 5) | 3 looks | 5 looks | with a 2nd pass on the frozen candidate |
|---|---|---|---|---|
| registered 2-session intervals, jitless noise | 2.3% | 6.7% | 11.0% | 0.05% |
| d1 GC-4, jitless noise | 5.1% | 14.5% | 23.0% | 0.26% |
| registered 2-session intervals, R cell | 8.2% | 22.6% | 34.8% | 0.67% |

Fix (cheap): a gate read opens a door; the **exit read of the frozen candidate** (registered before, never re-run) must also pass. d3 R14 has this; d1 drops it (J8); d2 does not say.

---

## 2. The scores, with the reasons

| Criterion | d1 gate | d2 engine | d3 process |
|---|---|---|---|
| **Time** to M2 exit or real tier work | **6**. Lanes and T1 infra start 12-01 (09:37 allows it). First merge needs a new kit + NULL-1 night: 12-02/03 (G). Exit by 12-10 about 50% (G, d1 §10). T1 JS by DEBT-5b on 12-11 if the floor holds | **8**. T1 ADR + infra 12-01; S17 word 12-02 (G); T1 JS by the date box 12-08 at the latest (U1-U4 are true today, J13). Fastest to real tier work | **7**. Car 1 merges 12-01 (G); doors A/R from 12-03; door W 12-10. T1 JS at the first door. Much tooling on day 0-1 |
| **Truth** | **7**. Jitless threshold as written; M2 OPEN under debt; "never parity for a cell below"; R additions named. Minus: GC-4 weaker on jitless at parity (J5); drops the exit read (J8); READ-2 merges a true +2.0% cost on raytrace jit in 68% of reads (D: 100 - 32, d1 §5.5) (visible as FLAG, not hidden) | **5**. M2 never PASS; the K-form cell printed. Minus: R tuned to the seen data and called "word for word" (J11); a 7-day dated waiver of 09:4 with a floor that tests nothing (J13); item-8 loosened (J15); false "merge head deletes both" (J2) | **4**. Door W = "M2 exit" + public tag with an open cell (J17); door R median after data (J18); odds mix debt exits (J21); car 1 binary unclear (J19) |
| **User rules** | **8**. All kept in words. MODES-CHECK is planned weekly (w62), not at each phase tag (`m17-p0`, `m17-p1`) | **8**. As d1 for MODES-CHECK. 7-day "months" for fuzz are within the rule (old plan months were 0.5-5.6 days, M: r1 §1) | **6**. J20: an explicit change of a user rule. All other rules kept, and well listed (K1) |
| **Risk** (10 = low) | **5**. 3 method changes at once (GC-4, READ-2, a new kit and NULL-1); the 2-binary noise is not measured; month 15 lost 2 reads to kit defects (M: r1 §2.9) | **6**. Small code change on the proven kit; the ladder banks P. Minus: T1 on a base 3-6% under node on one host by 12-08; THP probe is new and not in any research | **5**. Day 0-1 tools (kit R4, printers, lint, clause CI job, VM runner, VM check job) + 7 lanes at once, after 3 weekly usage stops in 9 days (M: r4 §2.3). Car 1 has no engine risk |
| **Cost** (10 = cheap) | **7**. <= 2 M tokens and 2 rows per read (target); 4 sessions per read (box-h is not a limit, M: azure memory). Kit build + NULL-1 cost 1-2 days | **6**. 15.2 M tokens a day in 5 lanes (G); T1 design team (fable + 2 opus + checker); <= 2.5 M per read | **8**. The deepest record cut: 1 ticket + 1-2 rows per read, clause as CI (saves about 7.5 M per read, D: r2 §4.1), row lint, 14 M a day |
| **First result fast** | **6**. First merge 12-02/03 (G) | **7**. S17 word 12-02 (G) | **9**. P read and GR-1 on 12-01 (G); first t on ep9-x64 the same night |

---

## 3. What to take, what to reject

### 3.1 d1 (gate and method)

| Take | Why |
|---|---|
| The HOST-TIE need math and the "gain = gap, not 3 x gap" finding (§2.3) | M input, checked (Appendix A). It kills the plan v21 need table |
| **DEBT-5b form**: dated, a floor near the cells, M2 stays OPEN in every status, root-cause ADR before it fires, due M5 exit in the jitless build, 1 GATE role stays | The most truthful debt text of the 3 |
| Lane rule: switch-path changes merge only as a read head; other paths merge on green CI (§4.3) | Replaces the tree freeze with a clear rule (A1H-JOIN changes `Cargo.lock`, M) |
| Per-read cost caps (<= 8 h wall, <= 8 agents, <= 2 M tokens, 2 rows <= 1,500 B) | Measurable; month 16 was 21 h 43 min, 79 agents, 17.3 M, 9 rows (M: r2 §4.1) |
| Kill rule K3 (revert by a revert commit if items 1, 2, 6 or memory leave the pass side) | Holds hidden regressions |
| NULL-1 (2-binary null cells) as a later **untimed-side study**, not as a gate for the next read | It is the only way to learn the 2-binary noise |

| Reject | Why |
|---|---|
| GC-4 as the gate rule | J5: weaker on the jitless cell at parity; chosen after the data. Print it as information only |
| READ-2 for SET-17 | New kit + new words + unmeasured 2-binary noise in one step. d2 and d3 reach "no agent clause" with R-C + a CI job on the proven arm form |
| STOP only at +2.0% | A true +2.0% cost on raytrace jit merges in 68% of reads (D: d1 §5.5 table) |
| The H reason "picked for its result" | J7 |
| No exit read on the candidate | J8, §1.4 |

### 3.2 d2 (engine and code)

| Take | Why |
|---|---|
| **S17**: P + CHARCODE' (test "is it charCodeAt" after the host test). TO-BOOL out; it comes back as TO-BOOL' (cold-body cell test) | Removes the code that the 2 STRONG cells point at (D by code: r3 §2.3-§2.5). Est. TS jitless x1.052 (D on G: P x (S/P)^0.64, the TO-BOOL share of the model term is 0.36 in ln) |
| **Ladder**: rung S17, then rung P, both merge heads named before data | One read banks P if S17 fails. Not a choice after data |
| Seam rules R-A, R-B, R-C (R-C = a disasm diff of the 596 handlers in CI, 0 agents) | Stops a member from adding bytes to a hot path it does not own |
| **T1 design ADR that fixes the IC and feedback address form (NL-2) once for T0 and T1**; T1 infra (masm, code memory, stack maps, `ep9_baseline` stub runner, no JS) from 12-01 | 09:37 allows it today (M). Named load is 34.3% of TS cycles (M: r3 §1.3); one design, no rewrite at M5 |
| THP probe as one K17 member with its kill line | Cheap (4 agent-h + 1 session, G). Not in research: treat its gain as G until read |
| Compile lease + VM check queue | Holds the 2-slot Mac rule with more lanes |

| Reject | Why |
|---|---|
| R with "median <= 1.030 and high end <= 1.040" | J11 |
| Date box 12-07 with U2 >= 0.90 | J13. Use DEBT-5b (12-10, floor near the cells) |
| Item-8 count rule on older trees | J15 |
| "the merge head deletes both" | J2 |

### 3.3 d3 (process and throughput)

| Take | Why |
|---|---|
| **Car 1 = P as the pilot of the new read form, on a fresh MH_P head** | First speed merge since 11-26 on 12-01 (G); no engine risk; GR-1 gives t on ep9-x64 the same night |
| Arms with a fallback order fixed in the ticket (car 2: arms 0, C', T', S', 0') | Gets the largest clean part merged in one read; cleaner than "whole set or nothing" |
| **Clause as one CI job** from `oracle.py` + `lines23.py` | Saves about 35 agents and 7.5 M tokens per read (M: r2 §4.1) |
| Ticket file pushed before data + 1 verdict row printed by a script; row lint (<= 1,500 B) | The DL grew 1.07 MB since `m13-p1` with 0 engine bytes on the cell (M: r1 §6.3) |
| **Exit-tail prep now**: Fuzzilli worker line (42.7 h -> 16.0 h on x64), arm64 link, Mac unit form, win-x64 cells, `m2-exit` dry run | The tail is serial after the engine passes (M: r4 §3.1); prep cuts it to about 1.5-2.5 days (G) |
| ep9-arm64 works beside a timed x64 job | The user rule keeps a timed run alone **on its VM** (M: azure memory); the 2 VMs share no host (D: 2 CPU architectures) |
| Gate read after each merge **with** the exit read of record (R14) and the revert line C5 | §1.4 |
| Kill rule: review 1 on 12-07 (no merge, records > 30%, < 3 lanes) | Measurable |

| Reject | Why |
|---|---|
| Door W as an M2 exit | J17. Debt keeps M2 OPEN; no `m2-exit` tag until the cells pass |
| Door R median form | J18 |
| MODES-CHECK not at each phase tag | J20 |
| 7 lanes from day 1 at full staff | 3 usage stops in 9 days (M: r4 §2.3). Day 1 = design and scout only (d3 does this for L3-L5); add coders after car 1 merges |

### 3.4 The merged shape that the judge recommends (dates G)

```
 11-30 eve  DL section 27 (<= 12 rows, <= 1,500 B each, before any new data):
            R in its registered words + the 10Q:154 interval (both sessions <= 1.03), after jitless passes as written
            DEBT-5b (d1 form, both halves of item 3: fires 12-10 24:00; floors: jitless medians >= 0.980,
              jit medians >= 0.950 (the plan v14 row-3 target, TIE:35); M2 stays OPEN)
            lanes open (V12-D3, V12-D14, tree freeze retired; d1 switch-path merge rule)
            read form: one-binary arms (kept) + confirm stage + per-session guard print + R-A..R-C + clause CI job
              + ticket and 1 verdict row; exit read of record on the frozen candidate
            names lines (4), (5c) of M16-PRE-MONTH17 as overridden (new facts: HOST-TIE, owner order -1944)
 11-30 ngt  M16-FUZZ-H uncounted on both VMs; fz-arm64 smoke as one run-table line
 12-01      car 1 = P (fresh MH_P) ─► merge ─► tag ─► MODES-CHECK (phase tag) ─► GR-1 (t on ep9-x64)
 12-01..02  S17 build: CHARCODE' + TO-BOOL' as 2 arms, fallback order S', C', T' ─► R-C disasm, ic-stats
 12-02..03  car 2 read ─► merge first MERGE arm ─► GR-2 ─► doors: jitless as written; jit by R interval
 12-04..06  K set (MEGA-LEAN, NL-1, LIST-FIT, JIT-LEAN-V2, THP probe) ─► GR-3
 any door   frozen candidate ─► exit read of record + tail (fuzz both VMs, Mac, win-x64, exit inputs) ─► m2-exit
 12-10 24h  no door: DEBT-5b fires if floors hold ─► T1 JS starts; M2 OPEN; 1 GATE role stays
 parallel   T1 ADR with NL-2 (fable) from 12-01; T1 infra (opus) from 12-02; RT, A1H items 4-6, M4 items, M3 tail
```

Expected (G): a speed merge by 12-01/02 about 85%; jitless cell AGREE above after car 2 at t >= 0.8 about 70%; R interval pass after car 2 about 60-65% (D on G: R room about 1.16 pt today plus about 0.3 pt from S17, between the 42% and 82% columns of the R-cell table, Appendix A block 5); a pass exit by 12-10 about 45-55%; T1 JS work by 12-11 about 90% (pass or debt).

---

## 4. Questions only the owner can answer (each with the default that runs if the owner says nothing)

The owner said "Don't ask me questions ... decide yourself" (M: MEM). So each item runs by its default and is stated once in the status.

| # | Question | Default (runs unless the owner says stop) | Why it is an owner item |
|---|---|---|---|
| Q1 | May T1 code that runs JS start under a named x86 TS debt if item 3 is not AGREE above by 12-10 24:00? | **Yes, by DEBT-5b**: floors jitless medians >= 0.980, jit >= 0.950; M2 stays OPEN in every status; due M5 exit in the jitless build; root-cause ADR first | It changes the hard-gate rule 09:4, 09:36, 09:265 (M). r2 §1.5 and R22 §7.1 call it a product call |
| Q2 | Take option R for the jit half (items 3-jit and 10)? | **Yes, in its registered words** (DL:6099) and the 10Q:154 interval; read after the jitless cell passes; status says "jit TS by option R", never "parity"; the jit cell against node is printed in each read | The R text says "if the owner ever takes option R" (M). The user rule lists "gate interpretation" as an orchestrator decision (M), so the default may run |
| Q3 | Buy or rent a bare-metal EPYC 7763 gate host (H)? | **No purchase now.** Words stay "MARGINAL (no gate host)"; ep9-x64 (9V45, the strict host) stays the protocol host | Money; 10Q:158 names it an owner action (M). On 7763 legs TS reads 1.015-1.041 (M: r1 §3.2) |
| Q4 | Is a per-merge read tag a "phase tag" for the MODES-CHECK rule? | **Phase tag = the end of a 7-day cycle and each merged speed head that gets a gate read; MODES-CHECK runs at each.** If its cost is too high, merge heads get read tags only after the owner agrees | It is the wording of a user rule (M: MEM); the orchestrator may not narrow it |

---

## 5. Limits

1. t on ep9-x64, the S17, S' and K-set gains, the THP gain and every date are G.
2. The session spread of the gate cell rests on 1 pair of sessions (D on M: TIE:22-23, :29, :85).
3. I did not read `out-1/`, `out-2/`, `pooled.mjs`, any key, sealed, plain, triage or crash dir. I did not run r2's appendix script.
4. I read the code of MH_DRAFT only around the CHARCODE hop (527728ad slow/call.rs:1285-1302, :1430-1500, :1584-1612).
5. The many-looks numbers (§1.4) assume the true cell stays at parity and the looks are independent (G). Real merges move the cell, so the true inflation is lower.
6. Scores are judgments (G). The sum is not a decision; §3.4 is.

---

## Appendix A. Commands I ran, and their output

```
git rev-parse origin/m2/m16                       -> 7a1b72cc8ea55d3a679bd44641ec4e9ca485fcd8
git show origin/m2/m16:docs/decisions-log.md      -> 6,939 lines; read :4455, :4466, :5241, :6099, :6243, :6909, :6929
git show origin/m2/m16:docs/plan/09-milestones.md -> :4, :36-37, :66, :101-113, :262-267, :296, :319
git show origin/m2/m16:docs/plan/10-quality.md    -> :154-158, :218-219
git show origin/m2/m16:docs/PLAN.md               -> :220, :244
git show 527728ad:crates/ep9_vm/src/interp/slow/call.rs  -> :1290 fn call_property; :1299 return char_code_arm(...);
                                                            :1601 "reads the FunctionInfo and the host function again (2 loads)"; :1610
git show origin/m2/m16:docs/research/22-m2-stuck-causes.md -> :239 "The owner action names an EPYC 7763 (Zen 3) gate host."
null ledger, cells above 1.010 (all Cloudflare): 5 AA (a0p/a0) + 1 IDENTITY (aW1/a0); kinds: AA 82, IDENTITY 10
git ls-tree origin/m2/m16 crates/                 -> ep9_masm present (15 files), ep9_baseline absent
git grep -i -c hugepage origin/m2/m16 -- crates/  -> no line
git diff --stat origin/m2/m16 8d5b7fd9 -- Cargo.lock -> 1 file changed, 1 insertion
grep -n RD1                                       -> P/0 :116, :118; S/P :117, :119; TS peak RSS :228-229; RULE 13 :236; word :240
```

d1 calc (extracted from d1-gate.md, `python3 -I d1calc.py`, rc 0): blocks 1-6 equal to the d1 file. Key lines:

```
5. jitless cell (session sd 0.0058):  true 1.000 -> V13-D37 2 sess 2.3 | GC-4 4 sess 5.1   (true 1.010: 46.1 | 76.2)
   no session noise:                  true 1.000 -> 0.0 | 1.3
   R cell (session sd 0.0101):        true 1.000 -> 8.2 | 6.0;  true 1.010 -> 42.4 | 47.2;  true 1.020 -> 82.4 | 88.7
6. no true cost, jump 1.34% p 1/28:   F1b 21.4 | READ-2 FLAG 0.9 | STOP 0.0
```

d3 script (`python3 -I d3calc.py`): equal to the d3 file (need 1.0616; session move 1.025 / 1.008; pair 1.026 / 1.011, high end 1.034; batch 16.0 / 42.7 h; 16.8 M a day).

Judge script (`python3 -I`, stdlib):

```
old 2-session rule, jitless noise  N1 2.3%  N3 6.7%  N5 11.0%   two passes 0.05%
GC-4, jitless noise                N1 5.1%  N3 14.5% N5 23.0%   two passes 0.26%
old rule, R cell                   N1 8.2%  N3 22.6% N5 34.8%   two passes 0.67%
TO-BOOL share of the S/P model term in ln: 0.36  ->  S17 est. jitless x1.0524 (P x (S/P)^0.64)
R mean today 1.0184; room to 1.03: 1.16 pt
U2 floor 0.90 against the worst low end today 0.942: 4.2 pt
```
