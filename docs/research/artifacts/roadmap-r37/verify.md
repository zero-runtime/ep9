# R37 verify: the final verdicts on the outside report, and the roadmap input list

Date 2026-12-13. Adversarial verifier (Fable). I wrote none of the report, the 3 facts files or the 2 reviews. Read only: no build, no run, no VM job, no gh, no web.

- **Input.** the outside report (owner input of 2026-12-13, not in the repo; 176 lines, sha256 prefix `4a18c1092d58b05d`, M: re-hashed). It audited ep9 at `2e20b5e`. It is data to judge.
- **Judged.** `review-a.md` (18 items) and `review-b.md` (20 items), with [SE], [ST], [FX] = the engine state, toolchain state and outside facts files (3 scratch files of this round; not in the repo).
- **ep9 now.** `origin/m2/m16` = `069903f5` (M: `git rev-parse`). The task text and both reviews say `ba6461f5`. The 1 new commit adds 1 DL row, GR9-READ (M: `git diff --stat ba6461f5 origin/m2/m16`: 1 file, +1). No cited line moved (D).
- **Short names.** DL n = line n of `docs/decisions-log.md`. Hnn, Pnn, Rnn = the ADR, plan and research files. AR = `docs/adr/README.md`. FP = the forward plan of 2026-12-04 (a scratch file, not in the repo). R35 and R36 were read in their worktrees. `L<n>` = line n of the report.
- **Marks.** M = I read the named line in this run. "M via A / B / SE / ST / FX" = read by that file, not read again by me. D = derived (the step is given). G = guess.
- **changed** = my label differs from the review's label, or the plan change differs.
- **Ratio.** ep9 score / comparator score; above 1.0 = ep9 is faster.

## 0. The answer

```text
 38 items (review A 18, review B 20)            final labels
   kept as written              27              ALREADY               3   EX1 P2.1 P2.3-RX
   label changed                 3              STALE                 3   E1 P0.1 P0.2
     E3   ALREADY -> LATER                      LATER                14   E2 E3 E4 E6 E7 P2.3-IC P3.1
     V3   ALREADY -> LATER                                                V2 V2.2 V3 V4 P1.2 P3.2 P4.1
     P4.1 ALREADY -> LATER                      REJECT               10   EX3 MX E5 V1.1 V2.1 V5.1 V6
   label kept, action changed    4                                        TK P1.1 P2.2
     EX2 P0.3 V1.3 P1.2                         CROSS-PROJECT         4   EX2 P0.3 V1 V1.2
   label kept, reason fixed      4              ADOPT                 1   V1.3
     E2 E4 E5 E7                                ADOPT-BEFORE-FREEZE   3   V5 V5.2 P1.3 (one item: F20)
```

**Could I refute the main result?** No. Both reviews say: the report gives ep9 no engine item to start now, and 1 contract item before a freeze gate (F20). I read the load-bearing cites again at the source (section 5) and they hold.

**What both reviews missed (7 points; each is in section 2 or 3).**

```text
 #  finding                                                          effect on the roadmap
 1  A1 EVAL-LAZY needs no oxc API (review A says it does)            the top lever is ep9-only work
 2  After A1, 19 of the 31 ms left are ep9's own passes, and         A8 and a lazy scope pass come before
    11.6 ms are in the 2 oxc crates (D)                              the oxc preparse ask
 3  R35 rank 4, A8 DEPTH-ONE-CHECK (+1.99%), is in no review list    add it; it needs a Frozen H01 / H23 row
 4  The lanes that hold R35 ranks 1 and 3 get 2.0 of 14.0 M tokens   the lane budget does not fit the
    a day and pause 2nd and 3rd; the built-in levers have no lane    V8 13.8 --jitless target
 5  "L1 lazy default ON waits for the M3 exit read" (FP:100)         the M3 exit read gates the top lever
 6  A compressed, PGO d8 13.8 pin can drop lines that hold today     the pin must not open M2 again
 7  H31:138 already makes compiled code read a fuse again after      E7: T1 and A3 are shadow-stack safe
    each call; that part freezes at the A3 gate                      by a written rule, not only by design
```

## 1. Final verdict per item

### 1.1 Review A (engine side)

| ID | Review | Final | changed | Reason (the cite that decides it) |
|---|---|---|---|---|
| EX1 | ALREADY | ALREADY | no | It is the decided design. As code: the JIT and JITLESS presets, both on T0; `ep9_baseline` has "no edge to the bytecode crate, no binary links this crate" (M: `crates/ep9_baseline/src/lib.rs:12-15`); no `ep9_opt` crate (M: `git ls-tree crates/`, 21 crates). So ALREADY means "decided", not "built". Cost 0, gain 0 |
| EX2 | CROSS-PROJECT | CROSS-PROJECT | yes | The label holds: the Rolldown, Vite and oxc linter parts give 0 on the speed line ("No lever in this report is for L6 AOT", M: R35:363). **The change text is wrong in 1 point:** A1 EVAL-LAZY has no oxc dependency. L1 keeps the script's arena and "re-parses once" (M: P01:181; `crates/ep9_frontend/src/lazy.rs:8-11`), and the file list of lever 1 holds no parser change (M: R35 area A note :432-435). The oxc API "re-enter the parser at a function offset" is L2 (M: P01:182). Review B has this right |
| EX3 | REJECT | REJECT | no | As a priority order. M2 exited 2026-12-03 (M: tag `m2-exit` = d580e09e). 4 of 6 ADRs froze 2026-11-05 (M: Status line 5 of H01, H05, H08, H30). The JetStream gap groups are code load, 11 with no cause, promise, RegExp, JSON (M: R35:55-61); E1-E7 name none of them |
| MX | REJECT | REJECT | no | As a priority source. `--jitless` turns off turbofan, sparkplug and maglev (M: V8@13.8.258.54 `flag-definitions.h:848`, `:850`, `:854`). V8 deleted double field unboxing in 2021 (M: V8 commit 42409a2e69, 2021-02-10). node has pointer compression and the sandbox off (M: node@v26.14.0 `common.gypi:80`, `:96`). One limit: under R35's pick for the 13.8 pin the V8 cell "32-bit compressed pointers" is TRUE for the comparator (see E5) |
| E1 | STALE | STALE | no | E1.3 and E1.4 hold as stale: `-align-all-functions=6` on both x86-64 targets (M: `.cargo/config.toml:13-17`); NL-2 reads KILL (M: DL 7059). **Add a watch.** Review A cites R-TS 1.0027 / 1.0086 (GR-8). GR-9 reads 1.0159 [1.0093-1.0276] and 1.0163 [1.0118-1.0228] against the 1.030 bound (M: DL 7103), so the top of session 1 is 0.0024 below the bound (D). The batch had 0 changed handlers (M: DL 7100 "rc12 ... 0 changed"). So a placement-size move is still there, inside the bound (D; the cause is G) |
| E2 | LATER | LATER | no | Measure first. The flush is real: "every GC ... flush ... every entry empty" (M: `stub_cache.rs:17`); TS hits 29.09 M of 29.16 M (M: `stub_cache.rs:28`, a Mac count at M7-P1). The rule already allows a keep across a minor GC (M: H16:281). **2 fixes to the reason:** (1) "no lookup" holds for GETTER only; PROTO_DICT_LOAD does 1 dictionary probe on the holder (M: `ic.rs:1750`). (2) The megamorphic cache stores no accessor case (M: `stub_cache.rs:30-34` lists field, ARRAY_LENGTH, PROTO_LOAD, MISSING, ADD), so a megamorphic getter site takes the generic path; add that count to the run |
| E3 | ALREADY | **LATER** | yes | Nothing is built: "Nothing is built: no tier above T0 and no AOT code exist" (M: H33:5). The 3 items are open plan rows with a due point (M: P13:750 LRN-02; P13:751 LRN-01, LRN-03), and the hybrid part freezes at K-A4P, M8 exit (M: H33:94). That is LATER, and it matches review B's P3.2. The fallback "T2 with probes" needs no Frozen rewrite: the Rule part covers optimized-AOT code only (M: H33:92), and the re-tier path is in the gated Hybrid part (M: H33:94) (D). The .NET reasons are real (M: dotnet `tieredcompilation.cpp:269-273`) |
| E4 | LATER | LATER | no | The refusal is real (M: `native.rs:670-673`); note (8) reads "No resumable function in T1 v1" (M: P13:842). Escape analysis flag: true at 13.8 (M: `flag-definitions.h:1432`), 0 hits at 12.4.1 (M). **1 fix:** "no plan rule for T2 built-in lowering" is too strong. The plan has the room F9 "Inlined builtins (continuation frames)" with 2 rules: the JS-visible limits and the realm guard (M: P13:394, :610, :646; H23:61). What is missing is the list and its census |
| E5 | REJECT | REJECT | no | N6 stands (M: P02:39) and the 4 caps hold at GR-9: max 0.7573 and 0.7478 against 1.2; 1.2249 and 1.2267 against 1.8 (M: DL 7103). **Reason fix:** "false premise" is half right. No V8 has unboxed double fields. But R35 picks a d8 13.8 with "pointer compression on" as the pin (M: R35:543), so against that comparator the 4-byte slot claim is TRUE. The verdict then rests on N6, the caps and the cost (Frozen H06, H08, H17), not on a false premise. Add a speed trigger (section 2.4) |
| E6 | LATER | LATER | no | S3 skips pinned objects (M: P03:152). "Moving nursery (not planned)... precise maps... from the H29 deopt metadata" (M: P03:57). R35 F14 is rank 6, +0.72%, size L (M: R35:374). GC share 10.0%, 8.4%, 8.2% (M: R35:332) |
| E7 | LATER | LATER | no | The Contract word is Frozen: "Lazy deopt by return-address swap only" (M: H29:23, :107). The build refuses shadow stacks "until the H29 A4 part proves another form" (M: `crates/ep9_unit/build.rs:58-67`). T1 form T "leaves by jumps only, so a shadow stack stays whole" (M: `t1-s4-design.md:166`). **A stronger cite that review A does not use:** until the swap is built and tested, "compiled code reads a static fuse as a GuardFuse at each use, and again after any call in the same operation" (M: H31:138). That part freezes at the A3 gate (M: H31:138; AR:96). So the after-call form is already the written rule for T1 and A3 code, and the choice "swap or check" is open only for T2 and A4. V8's CET mode patches code (M: V8@13.8.258.54 `deoptimizer.cc:379-381`; `gni/v8.gni:195` default false) |
| P0.1 | STALE | STALE | no | As E1.4. No work item. The watch of E1 applies |
| P0.2 | STALE + 1 docs ADOPT | STALE + 1 docs ADOPT | no | README.md:5 reads "Status: milestone M0 (contracts, spikes, skeleton)" (M). P09:4 opens with "M2 stays the hard gate" (M). P09:10 lists "H1-H37" (M). The docs change is real and cheap |
| P0.3 | CROSS-PROJECT | CROSS-PROJECT | yes | The pin is `=0.160.0` (M: `Cargo.toml:28-35`); policy D1 = E (M: `Cargo.toml:25`; P11:87); 7 drafts in `docs/upstream/` (M: `git ls-tree`). **The order of asks is wrong in review A:** its item (1), "parse one function at a byte range (A1, +8.94%)", is not needed for A1 (see EX2). The final order is in section 2.3 |
| P2.1 | ALREADY | ALREADY | no | Code-backed: `crates/ep9_masm/src/enc/a64.rs` and `enc/x64.rs` exist and `ep9_masm` has no dependency (M: `git ls-tree`; `crates/ep9_masm/Cargo.toml`). S4a merged in PR #71 (M: DL 7100). The producer is OFF by default (M: DL 7028 item 5). P04:144 still names dynasmrt (M): docs drift |
| P2.3-IC | LATER | LATER | no | = E2 |
| P2.3-RX | ALREADY | ALREADY | no | In progress: lane L9 (M: DL 7028 item 4); RX1 step 5 is R35 rank 3, +2.41% (M: R35:371). **Add:** L9 has 0.5 of 14.0 M tokens a day and pauses 2nd (M: FP:143-144; DL 7028). See section 2.2 |
| P3.1 | LATER | LATER | no | T2 is M7 with the same exit lines (M: P09:159-168). The lattice is RUNTIME > PROFILED > HINTED (M: P13:446; H30:24) |

### 1.2 Review B (toolchain side)

| ID | Review | Final | changed | Reason (the cite that decides it) |
|---|---|---|---|---|
| V1 | CROSS-PROJECT | CROSS-PROJECT | no | "Semantic analysis replaces them with dense IDs ... Synthetically-created nodes may have `NodeId::DUMMY`" (M: oxc@3464a0d1 `crates/oxc_syntax/src/node.rs:58-60`); the mangler "renumbers the node and label IDs" (M: `crates/oxc_mangler/src/lib.rs:321`). The join gate passed at 100.000% (M: `2026-12-03-a1h-join-gate.md:4`). H37 freezes at A4 start (M: H37:7) |
| V1.1 | REJECT | REJECT | no | "Every unit keeps the decoded source text. AOT units always embed it" (M: H05:29); H05 and H01 are Frozen (M: line 5 of each). "No `pub` item names an oxc type" (M: H01:41). The 7 `output.format` values: M via B (a web page; not read by me) |
| V1.2 | CROSS-PROJECT | CROSS-PROJECT | no | As V1. Slot-found on ts-compiler is 103 / 67045 = 0.154% (M: `2026-12-03-sp-hint-precision.md:60`). K-A4H can remove every HINTED consumer (M: P05:381) |
| V1.3 | ADOPT | ADOPT | yes | Send the asks. **2 changes to the order** (section 2.3). (1) The depth-limit ask is first by risk, not last by speed: PR #28929 is open with a fixed private 256 (M via ST V1-8), and ep9 accepts 20,000 AST levels (M: H01:30), so a merge as written makes ep9 patch around it or reject programs that node accepts (D). (2) "+3.63% for the preparse ask" is an upper bound for the whole lever A2; the 2 oxc crates hold 11.6 of the 31 ms that stay after A1 (D from M: R35 area A note :387-391: AST parse 5.6 ms + the semantic crate 6 ms; scope 7 + depth and post checks 6 + prescan 6 = 19 ms are ep9's own) |
| V2 | LATER | LATER | no | As V2.2 |
| V2.1 | REJECT | REJECT | no | Key order is observable (D: ECMA-262 own-key order). The megamorphic share: M via ST V2-4 (not read again) |
| V2.2 | LATER | LATER | no | Capacity from the bytecode at the first construct; a run-time tracker "measured ... richards +12.7%, deltablue +9.1% instructions" (M: `slack.rs:9-12`, `:21-25`). A literal hit "allocates with the result shape" (M: `literal_site.rs:6-7`). H08:36 reads "the first execution fills the cell" (M). **Add:** run the count of IC-cell fills before the A3 gate, because the H33 baseline-AOT IC cell map freezes there (M: AR:100) |
| V3 | ALREADY | **LATER** | yes | D17 is a "Decided rule" that picks at M7 exit (M: P11:108); no finder and no region code exist (D: no such crate in `git ls-tree crates/`). SP-RegionCoverage has not run: no file in `docs/measurements/` and no result row in the DL (M: `git ls-tree`; grep of DL 6990-7103). It is an M4 exit item: "The SP-RegionCoverage report exists and K-A5v-cov is applied" (M: P09:136). So: LATER with 1 run now. The oxc linter certificate stays REJECT |
| V4 | LATER | LATER | no | "This rule does not decide the closed-world bundle mode (section 9: a product call by M7 exit)" (M: P13:467; P13:745). 11 static fuses (M: `fuse.rs:200-212`). GuardFuse "One load + branch", InvalidatingFuse "Zero" (M: H31:28-29). LRN-07 (b) routes the memo (M: R19:162) |
| V5 | ADOPT-BEFORE-FREEZE | ADOPT-BEFORE-FREEZE | no | The gate is real: "container core" freezes at the A3 gate (M: H35:7; AR:92). A3 gate = M8 exit, D16 = "No" (M: P11:107; P09:214). `UNIT_DATA_SLOTS: u8 = 64` (M: `header.rs:206`); the slot is in the unit entry code (M: H35:155). F20 has the freeze point A3 (M: P13:621). Note: the plan decided this once at A2 start, "The fixed slot is kept; the slot word is the path if many independent units must share one isolate" (M: P13:697). So the item is a second decision with a test, not a new one |
| V5.1 | REJECT | REJECT | no | REBASE matches "by digest (bytecode body + source-text hash)" (M: P13:439). The Vite runner fact: M via ST V5-3 |
| V5.2 | ADOPT-BEFORE-FREEZE | ADOPT-BEFORE-FREEZE | no | = V5 |
| V6 | REJECT | REJECT | no | "There is no lean runtime in full-ECMAScript mode" (M: H05:22), Frozen. The host hook exists (M: `abi/script.rs:88`, `:300`). "Hermes's compiler is 2.4 of its 6.0 MB" (M: H05:45) |
| TK | REJECT | REJECT | no | As a reason to change contracts now. Guard removal 2-8% (M: P11:144); regions 0-11% of CPU (M: P11:138); R36 "ADOPT 0" (M: R36:45) |
| P1.1 | REJECT | REJECT | no | As V1.2 |
| P1.2 | LATER | LATER | yes | The label holds. **The due point changes.** Review B says "decide at the A4 design"; review A says "the T2 design ADR, M7 start". Both name the same window (A4 is built "with M7", M: P09:215), so the roadmap takes 1 due point: the T2 design ADR at M7 start. The freeze of the mechanism part stays at the A4 gates (M: H29:113; AR:94). Review B's sentence "all 3 engines patch code" holds (M for V8: `deoptimizer.cc:379-381`) |
| P1.3 | ADOPT-BEFORE-FREEZE | ADOPT-BEFORE-FREEZE | no | F20 only. "a later optional section or flag needs no bump" (M: H35:119); extension section kinds are in "code tables (append-only)" with no freeze point (M: H35:196). LRN-04 "A3", LRN-05 "A3 (name), A4 (index)" (M: R19:159-160) |
| P2.2 | REJECT | REJECT | no | As V1.1 and V2.1. On the plugin that replaces it: its gain is the first cold run only, because the A1 code cache gives the same hit on every later run (D; M: DL 7058 A1-D for the cache key). So it is a small item after `ep9c build --bytecode` exists |
| P3.2 | LATER | LATER | no | As E3 |
| P4.1 | ALREADY | **LATER** | yes | None of its 4 parts is built. S2b is a design behind a switch that is off (M: FP:118 "heap switch OFF"; M via SE B25: `crates/ep9_heap/src/lib.rs:31` "S2b-S3 Not built"). S3 is M8 (M: P03:152). The D17 rule is M7 exit. test262 >= 98.5% in every tier is M8 exit 1 (M: P09:175). The 2 REJECT parts hold (V3 certificate, V6) |

## 2. The roadmap input list

### 2.1 Contract changes that must land before a named freeze gate

```text
 M1 exit       M4 exit         M5 exit          M7 start = A4 start        M8 exit
 2026-11-05    (no date)       K-A3 pre-check   T2 design ADR              A3 gate + A4 gates + K-A4P
 ----|-------------|----------------|------------------|--------------------------|------->
 FROZEN        H03 lowering    (F20 test can    H37 Schema v0 freezes      H35 container core   <- F20
 H01 H05 H08   table, H13      run here, on     <- H37-Q7 before it        H33 IC cell map      <- fill count
 H30 model     snapshot build  the first        lazy-deopt form picked     H31 compiled reads
 H29 Contract                  baseline-AOT     here <- E7                 H29 A4-built part
 H31 API                       units)                                      H33 hybrid part (K-A4P)
```

| # | Contract | Gate (M) | What must be done before it | From |
|---|---|---|---|---|
| C1 | H35-Q9, the unit-data slot rule (F20) | A3 gate = M8 exit; D16 = No (H35:7; P11:107; P13:621) | A decision row with a test that loads 64 or more native units into one isolate. Write with it: how many units one `ep9c` build makes (not written, G via B), and the unit-unload rule (`Runtime.units` only grows, M: `runtime.rs:252`; R35 A9). Run the test at the K-A3 pre-check (M5 exit), when baseline-AOT units first exist (M: P09:141). Cost: 1-2 days with a measure (M: P13:697) + 1-2 agent-days (G) | V5, V5.2, P1.3 |
| C2 | The lazy-deopt form: the H29 Contract word "swap only" (Frozen), H31 "Compiled fuse reads" (A3 gate), H29 "A4-built" (A4 gates) | The T2 design ADR, M7 start. No freeze gate closes before it (D) | Move route MC-w28-9.2 from "A4" (M: P13:838) to that ADR. Take 1 measure first, in M5: the cost of the after-call read in T1 code on call-heavy kernels, at stage S5b or S6, where T1 builds "the after-call check" (M: H38:160). If the check form wins for T2 and A4, H29 takes 1 Frozen rewrite row (G8 +1) and H31:29 changes; H31:138 already has that form. Text cost 0.5 agent-day (G) | E7, P1.2 |
| C3 | H37 Schema v0 (the key) | A4 start = M7 start (H37:7, :53) | One text row H37-Q7 with the 3 join forms for bundles (ep9c from sources, a source-map join, origin ids). Decide with the shipped-bundle variant of SP-RegionCoverage (M: P09:257). Cost 0.5 agent-day (G) | V1.2, P1.1 |
| C4 | H33 baseline-AOT IC cell map; the H08:36 words "the first execution fills the cell" | A3 gate (AR:100) | Count IC-cell fills at unit start on STARTUP-SET at the K-A3 pre-check. Only if they cost: a unit shape section (an H35 append) and an H08 clarify row | V2.2 |
| C5 | H35: the "bubble" name, a reserved kind for the inlinee-to-inliner index, one registry for `codegen_flags` | A3 (R19:159-160) | Already routed (LRN-04, LRN-05). Keep on the A3 list | P1.3 |
| C6 | H01 B2 / B3 and H23 (Frozen): the depth layers | No gate; only if R35 A8 is taken | A8 removes layer 0 and layer 2 work (prescan 5.5% + check_depth and post checks 5.6% of an eval compile, M: R35 area A note :388-390). That is a Frozen rewrite (G8 +1). Decide by a measure after A1 lands | finding 3 |

No change before any gate: H01, H05, H08 and the H30 model for V1.1, V2.1, V4, V6 (Frozen 2026-11-05, M). New H35 sections and flag bits are appends with no freeze point (M: H35:119, :196). The H16 flush rule is already wide enough (M: H16:281).

### 2.2 The speed work order for the V8 13.8 --jitless target

Every gain is R35's number: the change of the 34-workload geomean, D from G factors (M: R35:365). Nothing was built or run.

```text
 step  item                                        gain      size   lane        needs
 ----  ------------------------------------------  --------  -----  ----------  -----------------------------
 0a    G10 COMPARATOR-PIN: build d8 13.8.258.54,   not a     VM     L2          the rule of 2.4 (pin and gates)
       run the 2x2 (build effect / version effect) lever
 0b    One measure round on the current head:      bounds    VM     new lane    -
       profiles for the 12 workloads with none     +13.5%
       (R35 Q5, Q6); the E2 counters; R36 S1;
       R36 C1 step 0 (the no-Proxy run)
 1     A1 EVAL-LAZY, eval and Function() first;    +8.94%    L      L4 (C3-b)   ep9 only. A VM prototype must
       realm scripts stay eager                                                 confirm the size (R35 Q7).
                                                                                The M3 exit read (see below)
 2     C11 RX1 step 5, then the RX switch          +2.41%    L      L9          class E: its own gate read
 3     A8 DEPTH-ONE-CHECK (after A1)               +1.99%    M      front end   contract C6 (Frozen H01, H23)
 4     A2 PREPARSE, part 1: a light, lazy scope    part of   -      front end   ep9 only (19 of 31 ms, D)
       pass and post checks for inner bodies       +3.63%
 5     E8 PRIVATE-NAME-IC (= R36 P1)               +1.20%    M      new lane    an H16 fill row
 6     The S and S-M levers, in R35's order:       +0.48%    S..M   new lane,   E1: step 0 of 0b first
       A7, B1, E1 (= R36 C1), C1, D1, B2, F2,      to                L9, L8
       F1, D2, F3, C3                              +0.17%
 7     A2 PREPARSE, part 2: the oxc preparse or    rest of   XL     front end   CROSS-PROJECT (section 2.3)
       re-enter API (bound: 11.6 of 31 ms, D)      +3.63%
 --    F5 GC-PHASE-STATS before F6 and F9          0         S      L8          -
 --    Deferred: F14 COPYING-NURSERY (+0.72%, L),  trigger in section 2.4
       F7 and F8 (T0 handler work: "No car 4", M: DL 7028)
```

Three points about this order.

1. **The lane budget does not fit the target (D).** FWD-MAIN was written before the 13.8 target.

```text
 lane (M: FP:132-138, :143-144)   M tokens a day   pause rank   what R35 puts there
 L3 T1                            3.5              last         nothing on the jitless list (G11: "0")
 L5 RT                            2.5              4th          nothing
 L4 M4 CORE                       1.5              3rd          rank 1, A1 (C3-b, the lazy slot)
 L8 GC S2b                        1.25             6th          the F levers
 L7 M3                            1.0              1st          -
 L6 AOT                           0.75             5th          "No lever ... is for L6 AOT"
 L9 RX                            0.5              2nd          rank 3, C11
 (none)                           0                -            the B, D, E built-in levers
```
   - L4 and L9 together have 2.0 of 14.0 = 14% (D). The built-in levers that moved JetStream from 0.500 to 0.614 ran as one batch with no lane (M: DL 7091 W8-LEVERS-BATCH; DL 7099).
   - Input: give the R35 levers a standing lane (the freed L1 SPEED id fits; FP:81 says "L1 SPEED ends with car 3"), and move L9 and the eval path of L4 out of the first 3 pause places. The pause order is DL text (M: DL 7028 item 4), so it needs 1 DL row. T1 keeps the M5 line; this input moves no gate.
2. **The M3 exit read is a hidden gate for step 1.** "Order rule: class E defaults ON (S2b, L1 lazy) and T1 ON wait for the M3 exit read" (M: FP:100; a scratch file). L1 lazy is class E (M: DL 7029). I found no DL row for an M3 exit read (M: grep of the DL for "M3 exit"; newest hit DL 7034). M3 exit 5 is "Fuzzilli 2,000 CPU-h" (M: P09:122). Input: the roadmap names the M3 exit read date and its open items, or lets the eval path of L1 go ON with its own class E read before that read (D).
3. **JSON moves up under the 13.8 pin.** The JSON.stringify fast path is on in 13.8 and off in 13.6; R35 gives json-stringify-inspector 0.644 -> 0.23..0.42 (G range, M: R35:489). So D1, D4, D5, D2 are sized again after step 0a.

### 2.3 Toolchain co-design items

| # | Item | ep9-only first step | Cross-project dependency | When |
|---|---|---|---|---|
| T1 | oxc depth limit | The draft `docs/upstream/oxc-depth-limit.md` exists (M). The owner answers PR #28929 before it merges: a `ParseOptions` field, not a fixed private 256 | oxc review. Risk if it merges as written: ep9 keeps patch 0002 and must patch out the new check, or rejects programs above 256 levels that node accepts (D; M via ST V1-8) | now (risk, not speed) |
| T2 | oxc eval options (#11793), `Function()` params/body parse | Drafts "ready" (M via B: `docs/upstream/oxc-eval-parse-options.md:5-8`); the owner sends them (D12, M: P11:98) | oxc; speed 0, less upkeep (D) | now |
| T3 | Lazy compile of eval code (R35 A1) | All of it: L1 arena cache + one re-parse. No oxc API | none | M4, step 1 of 2.2 |
| T4 | Preparse (R35 A2) | Part 1: ep9's own lazy scope and check passes (19 of 31 ms, D). 1 new draft in `docs/upstream/` for part 2 | oxc: a preparse mode or a re-enter-at-offset parse (L2, M: P01:182). Bound 11.6 of 31 ms (D). Fallback: an own preparser only after a P3 or P5 trip (M: P01:170, :172) | after A1 |
| T5 | A1 units from Rolldown chunks | After `ep9c build --bytecode` exists (M4 exit 8): a plugin on the `generateBundle` hook (M via B). Gain: the first cold run only (D) | none (public hook, M via B) | with A1 |
| T6 | Hint join for bundles | The H37-Q7 text (C3); SP-RegionCoverage with the shipped-bundle variant | oxc: an origin table kept by its passes; Rolldown: keep it through link and scope hoisting. Months of work there (G) | text before M7 start |
| T7 | PGO on built output | `ep9 run --profile-out` on the bundle, then `ep9c build --opt --profile` (A3 / A4 work, M: P13:438-439) | a Vite build wrapper | after A3 |
| T8 | Closed world | The LRN-07 (b) memo gets 3 inputs: host policy + fuses and not a scan; 11 static fuses; the gain is in jitless code only | Rolldown: an export of graph and effect data, as a hint source only | M7 exit (product call) |
| T9 | Perf lint | ep9 gives the pattern list (R36 S1, C1) | the oxc linter: plain diagnostics; no engine contract | any time; low value |
| T10 | Unit shape section | Seed it in `ep9c` from the PROFILED FactSnapshot and the H37 classes table (M: H37:30) | none needed | after the C4 count |

### 2.4 What to drop or defer

**Drop (not taken from the report).** P0.1 and P0.2 as work items; BOLT and symbol ordering; "track oxc HEAD" and in-memory AST sharing; no-text `format: 'ep9u'` output; bundle-wide key reorder and `undefined` fill; an oxc linter certificate as trusted input; a bundle scan as a proof of no eval; dev or test profiles onto build units; LeanCertified; pointer compression and raw unboxed fields; "day-1 PEA"; a pointer-table sandbox in v1; the frontier matrix as a gap list.

**Defer, each with a trigger.**

| Item | Trigger | Cite |
|---|---|---|
| 8-byte slots (N6) | A failed G7 cap (then S3 moves into M5, M: P09:172), or the 2x2 run of step 0a shows a build effect on pointer-heavy workloads that the R35 levers cannot cover (G for the size) | P02:39; R35:573 |
| Copying nursery (R35 F14) | The GC share stays near 10% on the doxbee pair and splay after F5, F1, F2, F3, F6 and S2b | R35:332, :374 |
| Megamorphic keep rule, accessor fast path, set cache | The counter run of step 0b; decide at T1 stage S6 | H16:281; H38:161 |
| T1 resume entry for generators and async | One measure at the M5b read: time share in resumable functions under `--force-tier=baseline` | P13:842 (8) |
| Escape analysis in T2 | Not in T2 v1; the `materialize` tag is the next append | H29:110 |
| Built-in lowering in T2 | A list in the T2 design ADR, in the room F9; first list from a call-target census | P13:394, :610 |
| Hybrid re-tier policy (LRN-01, -02, -03) | A4 gate and K-A4P; add 1 T1 SHORT-RUN data point at the M5a read | P13:750-751 |
| T0 layout work | A line R miss on a batch with 0 changed handlers (R-TS top is 1.0276 now) | DL 7103 |
| F7, F8 (T0 handler levers) | After the built-in levers; each is a car | DL 7028; R35:381, :400 |

**Change in the current plan text (docs only, 0.5-1 agent-day, G).**
- README.md:5: the status line. P09:4 and the M2 block: an as-built M2 exit note (tag, date, the RD path). P09 section 1: the lane picture after FWD-MAIN. P09:10: the ID list ends at H37; it is H40 now.
- P04:144 (dynasmrt) and P04:53 (T1a frames on the native stack; H38 D1 says the VM register stack, M: H38:49).
- The rule for the 13.8 pin (D): M2 stays closed on the comparator it was read with, node 24.22 `--jitless`; M3 exit 3 ("Every M2 gate still green", M: P09:120) reads the same comparator. The 13.8 pin applies to the lines not yet read: the RX1 gate (M5 exit 4), FV1 and K-A3 (A3), JITLESS-SET, the G7 1.8 cap and the tracked JetStream ratio. Why: R35 says ep9's ratios against the pin "will drop on GC-heavy workloads for build reasons" if the row effect is large (G, M: R35:573), and a line that drops for a build reason must not open M2 again.

### 2.5 Open owner decisions (product calls only; each has a default, so no work waits)

| # | Decision | Default until the owner says other | When it matters |
|---|---|---|---|
| O1 | Which V8 13.8 build is the bar: an official-like d8 (pointer compression, sandbox, builtins PGO) or a node-like build | R35's pick, the official-like d8, with both columns of the 2x2 reported (M: R35:539-547) | step 0a |
| O2 | The oxc posts: only the owner sends them (D12) | Order T1, T2, then the T4 draft | now; T1 is time-bound by PR #28929 |
| O3 | Speed against a safety rule: drop depth layers (A8; H01, H23), trust own units in the verifier (A5; H02), a length-only hash for long strings (D11; H12) | Keep the 3 rules; measure A8 after A1 | after step 1 |
| O4 | RX1 stays on its base after 13.8 | Keep (the target is a speed bar, M: R35:619) | before the RX switch |
| O5 | Closed-world bundle mode | Not decided; due M7 exit (M: P13:745) | M7 exit |
| O6 | A lean profile with no compiler and no source | No (H05, N13); may reopen after the M8 G15 report | after M8 |
| O7 | A sandbox in v1 (D6) | None; "only an owner request re-opens it" (M: P11:92) | owner request |

## 3. Notes on the 7 findings

1. **A1 is ep9-only.** Review A's EX2 row, its P0.3 row and its roadmap input 9 put "+8.94%" behind an oxc API. [ST] section 5 says the same. P01:181-182, `lazy.rs:8-11` and the lever-1 file list say other (M). Review B has the right reading.
2. **The split of the 31 ms (D).** After A1 the bytecode generation (65.3%) drops out and "the passes over the full 2.1 MB stay ... 27.9%, about 31 ms on the Mac" (M: R34:142). The profile rows: scope::analyze_full 7 ms, check_depth + post_checks 6 ms, the semantic crate 6 ms, prescan 6 ms, AST parse 5.6 ms (M: R35 area A note :387-391). ep9's own = 7 + 6 + 6 = 19; in oxc crates = 6 + 5.6 = 11.6 (D). These are Mac numbers from before PR #66 (M: R35:16).
3. **A8.** R35:372 is rank 4, +1.99%, size M, "owner call (H01, H23)". Review A's list goes from C11 to A2 to E8. Review B says asks 2-4 give "0 speed"; that is true for the ask, because A8 leans on patch 0002, which is local today (D).
4. **Lanes.** Section 2.2 point 1. FP is a scratch file of 12-04; the pause order is also in DL 7028 (M). The token numbers are marked G in FP itself.
5. **The M3 exit read.** Section 2.2 point 2. FP:100 is the only source of the order rule that I found; DL 7028 item 3 moves 3 checks to the same read (M).
6. **The pin.** Section 2.4, last bullet.
7. **H31:138.** Section 1.1 row E7.

## 4. False, stale or weak facts that a verdict or the task text used

| Where | Claim | Verdict | True fact |
|---|---|---|---|
| Task text, both reviews, R35:14 | `origin/m2/m16` = ba6461f5; "GR-9 is not in the repo" | STALE | 069903f5; GR9-READ is DL 7103: line A holds 24 of 24, R-TS 1.0159 and 1.0163 (M) |
| Review A EX2, P0.3, input 9; [ST] section 5 | A1 EVAL-LAZY needs an oxc API to re-parse one function | FALSE | L1 uses its own arena cache and one re-parse (M: P01:181; `lazy.rs:8-11`) |
| Review A E1, P0.1 | R-TS is 1.0027 / 1.0086 | STALE | 1.0159 [1.0093-1.0276] and 1.0163 [1.0118-1.0228] at GR-9 (M: DL 7103) |
| Review A E4 | No plan rule for T2 built-in lowering | PARTLY | Room F9 with 2 rules (M: P13:394, :610, :646) |
| Review A E5, MX | The 4-byte slot compare rests on a false premise | PARTLY | False for node; true for R35's d8 13.8 pin, which has pointer compression on (M: R35:543) |
| Review A E2 | The cold-body hit has no lookup | PARTLY | True for GETTER; PROTO_DICT_LOAD probes the holder's dictionary (M: `ic.rs:1750`) |
| Review A E3 | Label ALREADY | weak | Plan rows only; "Nothing is built" (M: H33:5) |
| Review B V3, P4.1 | Label ALREADY | weak | A decided rule and a design; no code (section 1.2) |
| Review B V1.3 | "+3.63%" is the value of the oxc preparse ask | PARTLY | It is the size of lever A2; the oxc crates hold 11.6 of 31 ms (D) |
| [SE] E3f | LRN-01, -02, -03 did not enter the plan | FALSE | P13:750-751 (M). Both reviews caught it |
| Task text | "Octane-7 1.17x" against node --jitless | FALSE | 1.170 is v8-v7; Octane-7 is 1.967 / 2.005 against QuickJS (M: DL 7099). Both reviews caught it |
| Report L17, L33, L155 | M2 is blocked on x86-64 TS | FALSE now | Tag `m2-exit`, 2026-12-03 (M) |
| Report L54 | 152 M dead Ldar | FALSE | M via SE E1.3a (DL 6110); not read again |
| Report L44, L75 | V8 unboxed double fields; "Node 24+" compressed pointers | FALSE | M: V8 42409a2e69; node `common.gypi:80` |
| Report L64 | .NET lost 11% on R2R -> Tier0Instrumented | FALSE | The 2 reasons are real, the number is from another path (M: `tieredcompilation.cpp:269-273`; M via FX X41 for the number) |
| Report L117 | Transform-surviving SymbolId / NodeId | FALSE | M: oxc `node.rs:58-60`, `oxc_mangler/src/lib.rs:321` |
| Report L135 | 22 H31 fuses | FALSE | 11 (M: `fuse.rs:200-212`) |
| Report L84 | V8 and SpiderMonkey move to post-call deopt checks | FALSE | V8 patches code in its CET mode (M: `deoptimizer.cc:379-381`); SpiderMonkey: M via FX X37b |
| Report L18, L176 | Widen 6 contracts before A1h and A3 freeze | FALSE for 5 of 6 | Section 2.1 |

No final verdict rests on a row marked FALSE, STALE or UNSUPPORTED (D: each row above is either corrected in section 1 or was already corrected by a review).

## 5. Checks and limits

- **Read again at the source (ep9 at 069903f5).** README.md:1-8; `.cargo/config.toml`; `Cargo.toml:22-36`; `crates/ep9_vm/src/stub_cache.rs:10-50`, `:115-135`; `ic.rs:1728-1800`; `native.rs:660-682`; `fuse.rs:196-214`; `runtime.rs:250-258`; `abi/script.rs:86-90`, `:298-302`; `slack.rs:1-28`; `literal_site.rs:1-8`; `crates/ep9_unit/build.rs:36-72`; `header.rs:198-210`; `crates/ep9_frontend/src/lazy.rs:1-60`; `crates/ep9_baseline/src/lib.rs:1-18`; `crates/ep9_masm/Cargo.toml`; P01:165-190, :232-238; P02:39; P03:19, :57, :152; P04:53, :92, :144, :151, :266, :329-331; P05:135, :350, :381, :383; P09:1-262; P11:22, :87, :92, :98, :106-108, :138-144; P13:113, :438-439, :446, :467, :621, :697, :745, :750-751, :838, :842; H01, H05, H08, H30, H37 (Status, Freeze point and the cited rule lines); H16:281; H29:5-23, :107-113; H31:5-7, :24-29, :138; H33:5-40, :80-94; H35:5-7, :119, :153-155, :196; H38:49-54, :158-163, :188-189; AR:86-104; R19:45, :155-163; DL 7023, 7028, 7029, 7034, 7058, 7059, 7091, 7092, 7097, 7099, 7100, 7102, 7103; `docs/measurements/2026-12-03-a1h-join-gate.md:1-8`; `2026-12-03-sp-hint-precision.md:56-64`; `docs/plan/notes/t1-s4-design.md:160-168`.
- **R35 and R36 (worktrees).** R35:1-210, :330-644; its area A note :340-400, :420-470, :539-548, :590-605. R36:30-243.
- **Engine clones (read only).** V8@13.8.258.54 `flag-definitions.h` (:602, :848-854, :1432), the same grep at tag 12.4.1 (0 hits), commit 42409a2e69, `BUILD.gn:823`, `gni/v8.gni:195`, `src/deoptimizer/deoptimizer.cc:366-390`. oxc@3464a0d1 `oxc_syntax/src/node.rs:52-62`, `oxc_mangler/src/lib.rs:318-323`, `oxc_allocator/src/clone_in.rs:10-17`. node@v26.14.0 `common.gypi:80-130`. dotnet `tieredcompilation.cpp:262-275`.
- **Scratch.** FP:81-148 (the lane table, the token line, the pause order, the order rule).
- **Taken from the facts files or a review without a second read.** Every web fact (the Rolldown format list, the `generateBundle` hook, the Vite runner, the oxc linter page, oxc #11793, #21953 and PR #28929); R21, R27, R29 lines; DL 6110 and the other rows before 7023; SpiderMonkey, JSC and Dart lines; `oxc/src/compiler.rs` lines.
- **Limits.**
  - Every cost is G. Every gain is R35's (D from G factors) or G. Nothing was built or run.
  - The R34 profiles are Mac profiles at ratio 0.500, from before PR #66. The 31 ms split can differ on the x64 VM (G).
  - FP is a plan of 12-04. A later scratch file can hold a newer token split or order rule; I did not search the scratch root (the rules forbid it).
  - The M3 exit state is read from the DL only (no read row found). Its open items are not known to me.
  - "A8 needs a Frozen rewrite" is D from H01:29-30 (B2, B3) and R35:372; I did not read H23-Q10.
  - Whether a d8 13.8 build with pointer compression is faster or slower than a node-like build on the list is not measured by anyone (R35 Q2).
