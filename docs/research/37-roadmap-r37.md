# R37: a review of the outside architecture report, and the redesigned roadmap

Date 2026-12-13. ep9 at `origin/m2/m16` = 069903f5. Read only: nothing was built or run, and no VM job ran.

**Marks.** M = read in the named line or file in this round (by the verifier, the designer or the writer). "M via V" = read by the verifier and not read again. D = derived from M by the stated arithmetic or logic. G = guess, not checked. A mark covers the claim or the numbers it follows; a mark in a table head or at a row end covers that column or row. **Every size, token number, seat count and aim date is G. An aim is no gate.**
**Sources.** [OR] the outside report: owner input of 2026-12-13, not in the repo (176 lines, sha256 prefix `4a18c1092d58b05d`, M). It audited ep9 at an old commit, 2e20b5e, of 2026-11-30 (M via V). This report summarizes its claims in our words. · [RA], [RB] the 2 reviews (Fable) · [V] the adversarial verify file (Fable) · the 4 roadmap parts behind the 5 decisions-log rows · [CR] the critic dispositions. All except [OR] are in [artifacts/roadmap-r37/](artifacts/roadmap-r37/README.md). · [R35] [35-v8-13-8-optimizations.md](35-v8-13-8-optimizations.md) and its area notes in [artifacts/v8-13-8/](artifacts/v8-13-8/README.md) · [R36] [36-architecture-guide-review.md](36-architecture-guide-review.md).
**Short names.** DL n = line n of `docs/decisions-log.md`. Pnn = `docs/plan/nn-*.md`. Hnn = `docs/adr/Hnn-*.md`. AR = `docs/adr/README.md`. AA = the R35 area A note, [area-a-parse-compile.md](artifacts/v8-13-8/area-a-parse-compile.md). MX = `tools/xtask/src/m3_exit.rs`. M2X = `tools/xtask/src/m2_exit.rs`. Scratch sources, not in the repo, are named in words: the forward plan of 2026-12-04 (FP; the evidence file of DL 7028), the orchestrator log (entries M6-ORCH-n), the routes board.

**Labels (once).**
- T0 = ep9's bytecode interpreter; it runs every number in this report. T1 = the baseline tier (H38). T2 = the optimizing tier (M7).
- **Lane L1** = the working lane for the V8 13.8 levers. **L1 lazy** = the lazy-compile stage of [01-front-end](../plan/01-front-end.md) section 8. The two are never written as a bare "L1".
- M3H = the one head that the M3 exit read reads. TL-138 = the tracked V8 13.8 line (section 5.1).
- New id sets (they had 0 hits in `docs/` before this round, M): RM-1 to RM-12 (the decisions here), CF-1 to CF-7 (a contract before its freeze gate), TC-1 to TC-10 (toolchain), OW-1 to OW-15 (owner items). The map from the ids of [V] is in the artifacts README.
- Class H0, E, C = the 3 merge classes of FWD-MERGE (M: DL 7029). R-C = its handler-bytes check. GR-n = a gate read after a merged speed head (M: DL 6953).
- Ratio = ep9 score / comparator score; above 1.0 = ep9 is faster.

## 0. The answer

```text
 CLOSED                          NOW: the main line, 3 milestones in lanes (FWD-MAIN)                    LATER
 M0 --> M1 --> M2 == m2-exit ==> + M3 compliance     exit read of ONE quiet head M3H; aim 2027-01-06 (G) +
 10-26  11-06   2026-12-03       | M4 runtime + A1   8 exit items; aim 2027-03 (G)                        +--> M6 --> M7 (T2 + A4) --> M8 v1
                                 | M5 T1 + S2b + RX  M5a read, then M5b; lane L3 keeps its budget         +        (M9, M10 optional)
                                 + the V8 13.8 speed track (lane L1): tracked line TL-138. It moves NO gate.
```

The 3 close dates are M (tags `m0-exit`, `m1-exit`, `m2-exit`; DL 7003 for M2).

**The outside report.** It gives ep9 no engine item to start now, and 1 contract item to settle before a freeze gate: the unit-data slot rule (F20, now CF-1). The verifier tried to refute this and could not (M via V: verify.md:28). Of its 38 items, 10 are REJECT, 14 LATER, 3 STALE, 3 ALREADY, 4 CROSS-PROJECT, 1 ADOPT (the oxc asks) and 3 ADOPT-BEFORE-FREEZE (all 3 are the one F20 item) (M: verify.md:16-25). Section 2.

**Why the owner sees "stuck in M2".** M2 closed on 2026-12-03 (M: tag `m2-exit` = d580e09e; DL 7003). But 3 texts still say M0 or M2: `README.md:5` ("Status: milestone M0", M), P09:4 with the M2 block of P09, and the branch name `m2/m16`. The branch name is a name only (M: DL 7028). This PR fixes the texts (section 12 lists the change).

**The 12 decisions.**

| # | Decision | Section |
|---|---|---|
| RM-1 | M2 is closed. The main line stays M3 + M4 + M5 in lanes (FWD-MAIN, DL 7028). No milestone gets a new number. No exit line changes a word | 3 |
| RM-2 | The M3 exit read is of one quiet head, M3H. It needs 4 fresh M2 exit reports. A ticket row and the form rows land before the data. Aim for the read row: 2027-01-06 (G) | 4 |
| RM-3 | Lazy compile for eval and `Function()` code has its own order row. It goes ON in a head of the M3 exit read (a) or at the first slot after the M3 exit read row (b), never between a tag and the read row. By the size it is not in M3H; aim 01-08 (G). A read that slips to a new head can take the lever into that head | 5.6 |
| RM-4 | The pin rule: this roadmap moves no gate comparator. Closed lines, GR-n and every open exit line keep the comparator of today | 5.1 |
| RM-5 | The V8 13.8 bar is a tracked line, TL-138. It is not a gate until the owner says a number | 5.1 |
| RM-6 | Lane L1 (free since car 3) is the standing lever lane. Lane L9 has 1 fixed implementer until the RX switch. Lane L3 keeps its budget | 6 |
| RM-7 | The speed work order is steps 0a to 7, with the pools and sums of section 5.4 | 5.3 |
| RM-8 | RX1 step 5 is built now with the switch OFF. The Unicode 18 move (the test262 bump) lands at the first read after the M3 exit read row (aim 01-08), never between the M3H tag and the read row. The RX switch lands after it (aim 01-12). Fall-back date: 2027-01-19 (G) | 5.3 |
| RM-9 | The lists CF-1 to CF-7 and TC-1 to TC-10 become routes with a gate and an owner each. The freeze calendar lists every freeze point from M4 exit to M8 exit | 7, 8 |
| RM-10 | The repo change is docs only: dated in-line notes, one stable section at the end of P09, 5 decisions-log rows, this report. No ADR file changes | 12 |
| RM-11 | Lever read forms: a lever with no changed handler is class E; a set needs its own amend row; a handler lever with a gain claim on TL-138 only is read in the GUARD form | 5.5 |
| RM-12 | G8: one cap row before each 7-day cycle, with every planned ADR line at its high reading | 7.3 |

## 1. The question and the inputs

### 1.1 The question

On 2026-12-13 the owner gave an outside architecture report and asked: review it, verify it with Fable, and redesign the roadmap (M: DL row R37-ROADMAP quotes the words). The standing owner words also apply: go forward from M2 (M: DL 7028 quotes "I want go forward"), and the speed target moves to V8 13.8 `--jitless` (M: R35:5; orchestrator log M6-ORCH-2782).

The report, in our words: it calls the dual-mode core sound; it says the oxc, Rolldown, Vite and the oxc linter toolchain can multiply the engine; it lists 7 engine gaps (E1-E7: the T0 ceiling and code layout, the IC form, the hybrid re-tier, one mid tier, the value form, the GC form, deopt under shadow stacks); it lists 6 toolchain items (V1-V6: hint join, key order, a lint-based soundness gate, a world seal, PGO and the unit cap, a lean profile); and it gives a roadmap (P0-P4) that asks to widen 6 contracts before A1h and A3 freeze (M via V: verify.md:46-94; [RA], [RB]).

### 1.2 The round

```text
 the outside report (owner input) ---+--> 3 facts files (engine state, toolchain state, outside facts; scratch)
                                     |
                                     +--> review A (Fable, 18 items) --+
                                     +--> review B (Fable, 20 items) --+--> verify (Fable): final verdicts + the roadmap input list
                                                                                |
 R35 (V8 13.8 levers) + R36 + GR-9 + the plan + the decisions log --------------+--> design (Fable) --> 2 critiques (Fable) --> final design --> this PR
```

### 1.3 The rules this roadmap obeys

| Rule | Where (M) | What it means here |
|---|---|---|
| The log is append only; a changed decision gets a new dated row; each entry names its source; only the owner's own words decide | DL lines 5-6 | 5 new rows at the file end. Rows R37-ROADMAP and R37-PIN-RULE quote the owner sentence |
| Row form v2: at most 1,500 B, one evidence file with one sha256 | RD-9, DL 6959 | each row has its evidence file in the artifacts |
| One board and one operating sheet; no new plan version | RD-9, DL 6959 | P09 section 9 holds only facts that do not move |
| No gate line changes before M5 exit without the owner's own words | RD-12, DL 6962 | no exit line and no gate comparator changes |
| A change that would alter a goal G1-G15 goes to the owner as a statement; the row stays; no work waits | AR:67 | the owner items of section 10 are statements with a default |
| Class E = 1 merge = 1 gate read, never in a batch; class C with no gain claim = the GUARD form; at most 1 car in flight; appends merge in a batch slot in ledger order; class E ON waits for the M3 exit read | FWD-MERGE, DL 7029 | amended for one item (eval lazy, 5.6) and for the lever read forms (5.5) |
| No car 4 and no new interpreter-speed read form; the pause order; the lanes | FWD-MAIN, DL 7028 | the pause order is amended (6.3); the other items stay |
| A revert is a revert commit of that merge | RD-3, DL 6953 | kept as written |
| A G8 cap row before any spend of its cycle; no raise after a verdict; a kind a reviewer can dispute counts +1 | DL 7032 | one cap row before each cycle (7.3) |
| A timed job stays alone on its VM; Path B sessions keep arm64 idle | RD-8, DL 6958; DL 7006 | section 6.5 |
| ADR change kinds clarify / fill / rewrite; a kind in dispute is rewrite; G8 counts rewrites of Frozen parts | AR:74-80 | this PR changes no ADR; later ADR lines are in 7.3 and 12 |
| Only the owner posts upstream; no work waits on a post | `docs/plan/12-governance.md` section 5; P11:98 | section 8 puts no date on the owner |

## 2. The outside report: the final verdicts

### 2.1 The 38 items

The labels are the verifier's final labels (M: verify.md:46-94). "Review" is the label of [RA] or [RB]. A row marked **changed** is one where the verifier changed the label. Every reason below is in our words; the cite decides it.

| ID | The report's item (our words) | Review | Final | Why (the cite that decides it) |
|---|---|---|---|---|
| EX1 | The dual-mode core (one engine, 3 modes) is sound | ALREADY | ALREADY | It is the decided design. As code: the JIT and JITLESS presets both run T0; `ep9_baseline` is linked by no binary (M via V: `crates/ep9_baseline/src/lib.rs:12-15`); no `ep9_opt` crate exists |
| EX2 | The toolchain multiplies the engine | CROSS-PROJECT | CROSS-PROJECT | The Rolldown, Vite and oxc linter parts give 0 on the speed line: "No lever in this report is for L6 AOT" (M: R35:363). Review A also put the top lever behind an oxc API; that is false (finding 1) |
| EX3 | Two classes of gaps; widen contracts first | REJECT | REJECT | As a priority order. M2 exited (M: tag `m2-exit`). 4 of the 6 ADRs froze on 2026-11-05 (M via V: line 5 of H01, H05, H08, H30). The JetStream gap groups are code load, 11 with no cause, promise, RegExp and JSON (M: R35:57-61); E1-E7 name none of them |
| MX | The frontier matrix against V8, JSC and SpiderMonkey | REJECT | REJECT | As a priority source. `--jitless` turns off the 3 V8 JIT tiers (M via V: V8 13.8.258.54 `flag-definitions.h:848-854`). V8 has no double field unboxing since 2021 (M via V). node builds have pointer compression and the sandbox off (M via V) |
| E1 | The T0 ceiling and code-layout luck on x86-64 | STALE | STALE | 64 B function alignment is on for both x86-64 targets (M via V: `.cargo/config.toml:13-17`); NL-2 reads KILL (M via V: DL 7059). Watch: R-TS is 1.0159 [1.0093-1.0276] and 1.0163 [1.0118-1.0228] against the 1.030 bound at GR-9 (M: DL 7103) |
| E2 | Fixed-form ICs, accessors, the megamorphic flush | LATER | LATER | Measure first. The flush at every GC is real (M via V: `stub_cache.rs:17`); TS hits 29.09 M of 29.16 M (M via V). H16 already allows a keep across a minor GC (M: H16:281). 2 reason fixes (M via V: `ic.rs:1750`; `stub_cache.rs:30-34`) |
| E3 | The hybrid re-tier cliff | ALREADY | **LATER** (changed) | Nothing is built (M via V: H33:5). The 3 policy items are open plan rows with a due point (M: P13:750-751). The hybrid part freezes at K-A4P, M8 exit (M via V: H33:94) |
| E4 | One mid tier; escape analysis, async frames, built-in lowering | LATER | LATER | The refusal of resumable functions in T1 is real (M via V: `native.rs:670-673`; P13:842). Fix: the plan has the room F9 for inlined built-ins (M via V: P13:394, :610) |
| E5 | 8-byte slots and no field unboxing | REJECT | REJECT | N6 stands (M: P02:39). The 4 caps hold at GR-9: max 0.7573 and 0.7478 against 1.2; 1.2249 and 1.2267 against 1.8 (M: DL 7103). Fix: against the R35 pin (pointer compression on, M: R35:543) the 4-byte claim is true, so the verdict rests on N6, the caps and the cost |
| E6 | Stack scan, pinning, no copying nursery | LATER | LATER | S3 skips pinned objects (M via V: P03:152). A moving nursery is "not planned" with a named way in (M via V: P03:57). R35 F14 is rank 6, +0.72%, size L (M: R35:374; D from G factors) |
| E7 | Lazy deopt by return-address swap against shadow stacks | LATER | LATER | The swap is the Frozen H29 Contract word (M via V: H29:23). T1 leaves by jumps only (M via V: `docs/plan/notes/t1-s4-design.md:166`). H31:138 already makes compiled code read a fuse again after a call (finding 7) |
| P0.1 | Pin the x86-64 code layout (BOLT, symbol order) | STALE | STALE | As E1. No work item |
| P0.2 | Land SET-16 and close M2 | STALE + 1 docs ADOPT | STALE + 1 docs ADOPT | M2 closed by another path (M: DL 7003). The docs change is real: `README.md:5`, P09:4, P09:10 (M) |
| P0.3 | Unpin oxc; track oxc HEAD; share the AST in memory | CROSS-PROJECT | CROSS-PROJECT | The pin `=0.160.0` is policy D1 = E (M via V: `Cargo.toml:25`, :28-35; P11:87). The order of asks in review A is wrong (finding 1); the final order is in section 8 |
| P2.1 | Ship T1 and baseline-AOT on own encoders | ALREADY | ALREADY | The encoders exist and `ep9_masm` has no dependency (M via V); S4a merged in PR #71 (M via V: DL 7100); the producer is OFF (M: DL 7028 item 5) |
| P2.3-IC | IC fast paths | LATER | LATER | = E2 |
| P2.3-RX | RX1 and RX2 | ALREADY | ALREADY | In progress in lane L9 (M: DL 7028 item 4). RX1 step 5 is R35 rank 3, +2.41% (M: R35:371; D from G factors) |
| P3.1 | A CFG-SSA T2 with day-1 escape analysis | LATER | LATER | T2 is M7 with the same exit lines (M via V: P09:159-168). The fact order is RUNTIME > PROFILED > HINTED (M: P13:446) |
| V1 | Byte-span hint join, H03 lowering, the oxc pin | CROSS-PROJECT | CROSS-PROJECT | oxc ids are renumbered by its passes (M via V: oxc `node.rs:58-60`, `oxc_mangler/src/lib.rs:321`). The A1h join gate passed at 100.000% (M via V). H37 freezes at A4 start (M via V: H37:7) |
| V1.1 | Direct in-memory lowering to a unit with no text | REJECT | REJECT | Every unit keeps its source text (M via V: H05:29); H05 and H01 are Frozen; no `pub` item names an oxc type (M via V: H01:41) |
| V1.2 | Facts keyed by ids that survive bundling | CROSS-PROJECT | CROSS-PROJECT | As V1. A slot hint is found at 0.154% of nodes on the TS compiler (D: 103 / 67,045, M via V). K-A4H can remove every HINTED consumer (M: P05:381) |
| V1.3 | The oxc pin and patches; send the oxc asks | ADOPT | ADOPT | Send the asks, in a changed order: the depth-limit ask first, by risk (PR #28929 has a fixed private 256, M via V; ep9 takes 20,000 AST levels, M via V: H01:30); "+3.63%" is the size of lever A2, not of the oxc ask (finding 2) |
| V2 | Key order and a unit shape table | LATER | LATER | As V2.2 |
| V2.1 | Bundle-wide key reorder and `undefined` fill | REJECT | REJECT | Key order is visible to programs (D: ECMA-262 own-key order) |
| V2.2 | A unit shape section turned into run-local shapes | LATER | LATER | Most of the gain is built at run time (M via V: `slack.rs:9-25`; `literal_site.rs:6-7`). Add a count of IC-cell fills before the A3 gate (now CF-4) |
| V3 | The oxc linter + tsrs as a soundness gate | ALREADY | **LATER** (changed) | D17 is a decided rule that picks at M7 exit (M via V: P11:108); no region code exists; SP-RegionCoverage has not run (M via V); it is an M4 exit item (M via V: P09:136). The linter certificate stays REJECT |
| V4 | A Rolldown world seal and effect summaries | LATER | LATER | The closed-world mode is a product call due M7 exit (M via V: P13:467, :745). 11 static fuses, not 22 (M via V: `fuse.rs:200-212`) |
| V5 | PGO flow and the 64-slot cap | ADOPT-BEFORE-FREEZE | ADOPT-BEFORE-FREEZE | The container core freezes at the A3 gate (M: H35:7). `UNIT_DATA_SLOTS: u8 = 64` (M via V: `header.rs:206`). F20 has the freeze point A3 (M: P13:621). The plan decided it once at A2 start (M: P13:697), so this is a second decision with a test |
| V5.1 | Zero-config PGO from the Vite dev and test runs | REJECT | REJECT | REBASE matches by a digest of the bytecode body and the source-text hash (M via V: P13:439); dev text is not build text |
| V5.2 | The 64 unit-data slot cap | ADOPT-BEFORE-FREEZE | ADOPT-BEFORE-FREEZE | = V5 (CF-1) |
| V6 | A lean profile with no source and no compiler | REJECT | REJECT | "There is no lean runtime in full-ECMAScript mode" (M via V: H05:22), Frozen |
| TK | The takeaway: fuse engine and toolchain; change contracts now | REJECT | REJECT | As a reason to change contracts now. Guard removal is worth 2-8% (M via V: P11:144); regions cover 0-11% of CPU (M via V: P11:138); R36 found "ADOPT 0" for a guide of the same kind (M via V: R36:45) |
| P1.1 | Pivot A1h to symbol-keyed toolchain facts | REJECT | REJECT | As V1.2 |
| P1.2 | Shadow-stack-safe lazy deopt before the A3 freeze | LATER | LATER | The label holds; the due point is one: the T2 design ADR at M7 start (D: A4 is built with M7, M via V: P09:215). The mechanism freezes at the A4 gates (M via V: H29:113) |
| P1.3 | Container v5: lift the cap, new sections, a reverse map | ADOPT-BEFORE-FREEZE | ADOPT-BEFORE-FREEZE | F20 only. A later optional section or flag needs no bump (M: H35:119); new section kinds are appends with no freeze point (M: H35:196) |
| P2.2 | Direct Rolldown unit output + key canonicalization + A1 snapshot | REJECT | REJECT | As V1.1 and V2.1. The plugin that replaces it gains on the first cold run only, because the A1 code cache gives the same hit on later runs (D; M via V: DL 7058) |
| P3.2 | Smooth hybrid re-tier + zero-config PGO in a Vite build wrapper | LATER | LATER | As E3 |
| P4.1 | Certified VERIFIED regions, S2b/S3, a certified lean profile, H25 tables | ALREADY | **LATER** (changed) | None of its 4 parts is built: S2b is only a design, behind a heap switch that will be OFF by default (M: DL 7060 S2B-DESIGN), and no S2b code is built (M: `crates/ep9_heap/src/lib.rs:31` "Not built"); S3 is M8; the D17 rule is M7 exit; test262 >= 98.5% in every tier is M8 exit 1 (M via V: P09:175) |

```text
 final label            count (M: verify.md:16-25)
 ALREADY                  3    EX1 P2.1 P2.3-RX
 STALE                    3    E1 P0.1 P0.2
 LATER                   14    E2 E3 E4 E6 E7 P2.3-IC P3.1 V2 V2.2 V3 V4 P1.2 P3.2 P4.1
 REJECT                  10    EX3 MX E5 V1.1 V2.1 V5.1 V6 TK P1.1 P2.2
 CROSS-PROJECT            4    EX2 P0.3 V1 V1.2
 ADOPT                    1    V1.3
 ADOPT-BEFORE-FREEZE      3    V5 V5.2 P1.3   (one item: F20 = CF-1)
                         38    (D: the sum)
```

### 2.2 The one contract item before a freeze gate

The report asked to widen 6 ADRs before A1h and A3 freeze (M via V: verify.md:255). For 5 of the 6 that is false (M via V): H01, H05, H08 and the H30 model froze at M1 exit; A1h is a stage, not a freeze gate; new H35 sections are appends with no freeze point (M: H35:119, :196).

The 1 item that is true: the H35-Q9 unit-data slot rule (F20). The slot is a field of the H35 "container core" and an immediate in the unit entry code (M: H35:155). The container core freezes at the A3 gate (M: H35:7). The A3 gate is M8 exit while D16 = No (M: P11:107). So the rule must get its second decision, with a test that loads 64 or more native units into one isolate, before that gate. This is CF-1 (section 7).

### 2.3 The 7 points that both reviews missed

| # | Point (M via V: verify.md:30-44, :223-231) | What the final roadmap does with it |
|---|---|---|
| 1 | A1 EVAL-LAZY needs no oxc API. L1 lazy keeps each script's arena and "re-parses once" (M: P01:181; `crates/ep9_frontend/src/lazy.rs:8-11`). Review A said it needs one | The top lever is ep9-only work (TC-3; step 1) |
| 2 | After A1 the full-text passes stay: about 31 ms of 113 ms per eval on the Mac (M: AA:439). Of them, 19 ms are ep9's own passes and 11.6 ms are in the 2 oxc crates (D from M: AA:387-391) | The pools are split: step 4 holds the 7 ms scope pass (D), A8 holds 12 ms (D), the oxc preparse ask holds 11.6 ms (D). Section 5.4 |
| 3 | R35 rank 4, A8 DEPTH-ONE-CHECK (+1.99%, D from G factors; M: R35:372), is in no review list | Step 3, behind a measure and owner item OW-3; contract CF-6 (2 Frozen rewrites, G8 +2) |
| 4 | The lanes that hold R35 ranks 1 and 3 had 2.0 of 14.0 M tokens a day and paused 3rd and 2nd; the built-in levers had no lane (M via V: FP:143-144; DL 7028) | Lane L1 becomes the lever lane; L9 gets 1 fixed seat; a new pause order (section 6; row R37-LANES) |
| 5 | "L1 lazy default ON waits for the M3 exit read" makes the M3 read a hidden gate for the top lever (M via V: FP:100) | The eval path gets its own order row (section 5.6; row R37-EVAL-LAZY-ORDER): into a read head, or the first slot after the read row. Note: the rule is also in DL 7029, the Order clause (M); the verifier found it only in FP |
| 6 | A d8 13.8 pin with pointer compression and PGO can drop lines that hold today (G, M: R35:573) | The pin moves no gate cell; TL-138 is a tracked line (section 5.1; row R37-PIN-RULE). This replaces the verifier's input to move open lines to the pin (verify.md:209) |
| 7 | H31:138 already makes compiled code read a static fuse again after each call; that part freezes at the A3 gate (M: H31:138) | T1 and A3 are shadow-stack safe by a written rule. The swap-or-check choice is open only for T2 and A4 (CF-2) |

### 2.4 False, stale or weak facts

The report claims, and facts from the round, that do not hold at 069903f5. In our words.

| Where | Claim | Verdict | True fact |
|---|---|---|---|
| [OR] (several lines) | M2 is blocked on the x86-64 TS gate | FALSE now | M2 closed on 2026-12-03: tag `m2-exit` (M; DL 7003) |
| [OR] | 152 M dead `Ldar` dispatches | FALSE | Fixed on 2026-11-22: 261,755,534 -> 63,057,159 `Ldar` dispatches, 31 dead left (M via [RA] and the engine state file: DL 6110) |
| [OR] | V8 has unboxed double fields; node 24+ has compressed pointers | FALSE | V8 removed double field unboxing in 2021 (M via V: V8 commit 42409a2e69); node builds have pointer compression off (M via V: node `common.gypi:80`) |
| [OR] | .NET lost 11% on a re-tier path | FALSE as cited | The 2 .NET reasons are real; the number is from another path (M via V: .NET `tieredcompilation.cpp:269-273`) |
| [OR] | oxc symbol and node ids survive the transforms | FALSE | The semantic pass gives dense ids and the mangler renumbers them (M via V: oxc `node.rs:58-60`; `oxc_mangler/src/lib.rs:321`) |
| [OR] | H31 has 22 fuses | FALSE | 11 static fuses (M via V: `crates/ep9_vm/src/fuse.rs:200-212`) |
| [OR] | V8 and SpiderMonkey move to post-call deopt checks | FALSE | V8 patches code in its CET mode (M via V: V8 `deoptimizer.cc:379-381`) |
| [OR] | Widen 6 contracts before A1h and A3 freeze | FALSE for 5 of 6 | Section 2.2 |
| Both reviews; R35:14 | `origin/m2/m16` = ba6461f5; GR-9 is not in the repo | STALE | 069903f5; GR9-READ is DL 7103: line A holds 24 of 24 (M) |
| [RA] EX2, P0.3; the toolchain state file | A1 EVAL-LAZY needs an oxc API | FALSE | L1 lazy uses its own arena cache and one re-parse (M: P01:181; `lazy.rs:8-11`) |
| [RA] E1, P0.1 | R-TS is 1.0027 / 1.0086 | STALE | 1.0159 and 1.0163 at GR-9 (M: DL 7103) |
| [RA] E4 | No plan rule for T2 built-in lowering | PARTLY | Room F9 with 2 rules (M via V: P13:394, :610, :646) |
| [RA] E5, MX | The 4-byte slot compare rests on a false premise | PARTLY | False against node; true against the R35 pin (M: R35:543) |
| [RA] E2 | A cold-body IC hit does no lookup | PARTLY | True for GETTER; PROTO_DICT_LOAD probes the holder's dictionary (M via V: `ic.rs:1750`) |
| [RA] E3; [RB] V3, P4.1 | Label ALREADY | weak | Plan rows and decided rules; no code (section 2.1) |
| [RB] V1.3 | "+3.63%" is the value of the oxc preparse ask | PARTLY | It is the size of lever A2; the oxc crates hold 11.6 of 31 ms (D) |
| The engine state file | LRN-01, -02, -03 are not in the plan | FALSE | They are plan rows (M: P13:750-751) |
| The task text of the round | "Octane-7 1.17x" against node `--jitless` | FALSE | 1.170 is v8-v7; Octane-7 is 1.967 / 2.005 against QuickJS (M: DL 7099) |

Corrections that the 2 critiques made to [V] (M: [CR]):
- The order rule of finding 5 is in DL 7029, not only in FP (M).
- The CF-2 check form costs G8 +2 (H29 and H31), not +1; CF-6 costs +2 (H01 and H23), not +1; the H08 row is 0 / +1 at its high reading, because a kind in dispute is rewrite (M: AR:74-80).
- Verify.md:209 said open lines should move to the 13.8 pin. The final rule moves none (RD-12, M: DL 6962). Section 5.1.

## 3. Where ep9 is (as built, 2026-12-13)

### 3.1 The board

```text
 MILESTONES          M0 closed 2026-10-26 (tag m0-exit d7cc7977, M)
                     M1 closed 2026-11-06 (tag m1-exit 3bdaf59e, M)
                     M2 closed 2026-12-03 (tag m2-exit d580e09e, M; rows XR1-READ DL 6978 and M2X-READ DL 7003)
                        status words kept (RD-4, RD-10): linux-x64 and win-x64 cells "MARGINAL (no gate host): AGREE above";
                        jit TS "by option R: profiling cost within 3% of the jitless build" (M: DL 7003)

 MAIN LINE           FWD-MAIN, DL 7028 (2026-12-05): M3 + M4 + M5 in parallel lanes. No car 4.
 (branch m2/m16,     tags m17-p0 .. m17-p8 (9 tags, M). Head 069903f5 (M).
  a name only)       9 gate reads, GR-1 .. GR-9 (M: the newest is DL 7103)

 GATE LINES AT GR-9  line A 24 of 24, line R 24 of 24 (M: DL 7103)
 (node 24.22         R-TS 1.0159 [1.0093-1.0276] / 1.0163 [1.0118-1.0228] against the bound 1.030 (M)
  --jitless; the     caps: max 0.7573 / 0.7478 against 1.2 (node --jitless) and 1.2249 / 1.2267 against 1.8 (d8 15.8.24 --jitless) (M)
  1.8 cap: d8)       line R missed 1 of 24 at GR-5 and GR-7; no act followed, because line A held (M: DL 7079, 7090)

 CONFORMANCE         test262: 497 fail lines on each of 4 targets (M: the expectations files) = 53,119 of 53,616 files = 99.07% (D).
                     The M3 line: 97.5% (M: P09:118)

 SPEED (PERF2,       Octane-7 against QuickJS            1.967 / 2.005   (jit / jitless build, M: DL 7099)
  m17-p7, x64,       v8-v7 against node --jitless        1.170 / 1.192   (M)
  counted false,     TS workload                         1.065 / 1.069   (M)
  T0 only; node      JetStream M2 list, ep9 / node       0.614 / 0.620   (M: DL 7099; it was 0.500 / 0.507)
  24.22 = V8 13.6)

 TIERS               T0: the engine of every number above.
                     T1 (H38 Accepted 2026-12-09, M: H38:27): S1-S4a merged; the producer is OFF by default (M: DL 7028 item 5).
                     T2, T3: not started.
 REGEXP              RX1 steps 1-4 built (crate ep9_rx1); step 5 (the interpreter, the backend, the ep9_vm edge) and the switch are open (M: crates/ep9_rx1/src/lib.rs:4-18)
 GC                  S1 on. "S2b-S3 Not built" (M: crates/ep9_heap/src/lib.rs:31)
 AOT                 The A1h join gate and SP-HintPrecision are done (M via V). The A1 code cache merged (PR #70, M: DL 7100).
                     ep9c (PR #73) waits for the 12-15 batch slot (M: M6-ORCH-2794)
 ROUTES              307 open (M: the routes board): M5 118, M3 67, M4 56, A3 32, M7 16, A4 7, A1h 5, A1 5, M8 1. Done: 648 (M)
```

### 3.2 The M3 exit state

No M3 exit read row is in the log (M: a search; the newest M3 row is DL 7034). The reader is built (M: MX, 2,576 lines). The full table and both findings are in [m3-exit-plan.md](artifacts/roadmap-r37/m3-exit-plan.md) section 1-2.

| Item (M: P09:118-123) | State | Open |
|---|---|---|
| 1 test262 >= 97.5% per file | 99.07% (D) | nothing |
| 2 intl402 >= the SpiderMonkey rate on the same test262 commit; Temporal >= 97% | passes at the pin (M, FP M3 map) | the SpiderMonkey rate was read at test262 e4fbf57, not at the pin d53ebc8b (M, the routes board) |
| 3 every M2 gate still green | linux-x64 holds at GR-9 (M: DL 7103); the Mac and Windows cells were last read on 2026-12-03 at `m17-p0` (M: DL 7001, 7002); **0 of 4 m2-exit reports exist at any head of today (D)** | 4 fresh reports at M3H |
| 4 nightly GC-stress test262: 0 new failures | no nightly job; `GC_FORM_ROWS` is empty, so the cell reads OPEN (M: MX:126) | a form row, a reader PR, the nightly runs to M3H, the run at M3H |
| 5 Fuzzilli 2,000 CPU-h, 0 unique crashes | 521.17 counted CPU-h at head cfdec3e7 (D: 521.1653, M: DL 7000) | finding 1 |
| 6 all lone-surrogate eval cases pass | the 11 test262 files pass (M, FP M3 map) | route SHIM-TOSTRING (open, due M3; M: DL 4646, 4657); a scope row |
| + test262-full, FASTDIFF, Spike C | moved to this read (M: DL 7028 item (3)) | run at M3H |

**Finding 1 (item 5; D from M code).** A fuzz record counts only if it is fresh: its commit is HEAD, or an ancestor with no change in 10 paths; the first path is `crates` (M: M2X:229-240, :293). `crates` changed after cfdec3e7: 287 commits (M: `git log cfdec3e7..069903f5 -- crates`). So the reader counts 0 of the 521.17 hours at any head of today (D; the reader was not run). 2,000 CPU-h are left, not "about 1,479" (the routes board). At 31.6 CPU-h per wall hour (D: 521.17 CPU-h in 59,400 s = 16.5 h, M: DL 7000), that is about 63 h of ep9-x64 alone (D).

**Finding 2 (item 3; M).** The reader takes one m2-exit report per target, each fresh for 15 paths (M: MX:27, :130-146). GR-9 is 1 input of 1 column (M: DL 7102). The M2 exit needed a quiet window on the owner's Mac (2 nights, 18 tries, D from M: DL 7001), 2 Windows VM sessions, the exit-inputs run, FASTDIFF, the P-gates form, the fuzz record and the 4-column read (M: DL 6979, 6998, 7001, 7002, 7003). It took 2026-12-01 to 12-03 (D).

### 3.3 The M4 exit state

2 of 14 cells are done (M, FP M4 map). The table is in [m4-exit-state.md](artifacts/roadmap-r37/m4-exit-state.md), with the comparator of each item. 3 parts freeze at M4 exit: the H03 lowering table, the H13 snapshot build and H19 "external strings" (M: AR:88-89, :107; H19:7). TS lowering and external strings are not built (M). H40 is Draft (M: H40:26).

### 3.4 The milestone map M3..M10

Gate words are the plan's (M: P09:115-189). "Aim" is a date for the read row (G).

```text
 2026-12            2027-01              02               03 ..........  later
 +- M3 ---- quiet --# tag M3H 12-29 - fuzz + 4 columns -# exit read, aim 01-06 (G)
 +- 13.8 track -0a-0b------(batch 1)----------1--2--5--6 ........ 4, 3, 7       TL-138 at each PERF-n
 +- M4 ---------------------------------------------------# exit read, aim 2027-03 (G)
 +- M5 -------------------------# M5a read, aim 2027-01-23 .. 02-20 (G) --> M5b --# M5 exit
 |                                                              + K-A3 pre-check (CF-1, CF-4), or at the first baseline-AOT unit
 +- after M5: M6 runtime beta | M7 T2 + A4 (T2 design ADR first: CF-2, CF-3) --> M8 v1 (A3 gate, A4 gates) --> M9, M10 optional
```

| M | Exit lines (kept word for word) | State | Next read | What this roadmap adds (no gate) |
|---|---|---|---|---|
| M3 | P09:118-123, 6 items + the 3 checks of DL 7028 item (3) | 1, 2, 6 pass at the pin; 3, 4, 5 open | the read of M3H, aim 2027-01-06 (G) | a quiet head, a ticket row, the form rows, 4 columns, a slip rule (section 4) |
| M4 | P09:128-136, 8 items | 2 of 14 cells done (M, FP M4 map) | exit read, aim 2027-03 (G) | the CF-7 check 2 weeks before the read; `xtask m4-exit` printed at each phase tag as a status record |
| M5 | P09:143-149 | T1 S1-S4a merged, producer OFF | the M5a read (its own row) | the CF-2 measure at S5b or S6; CF-1 and CF-4 at the K-A3 pre-check; the pin cell printed beside the RX1 gate cell |
| M6 | P09:153-157 | not started | - | the TC-5 plugin can start after `ep9c build --bytecode` |
| M7 | P09:162-169 | not started | the T2 design ADR at M7 start | CF-2 (the deopt form) and CF-3 (H37-Q7) due at M7 start; the JIT-mode comparators are decided again there; the TC-8 memo due at M7 exit |
| M8 | P09:174-185 | not started | - | CF-1, CF-4, CF-5 due at the A3 gate |
| M9, M10 | P09:187, :189 (optional) | - | - | none |

## 4. The M3 exit read: one quiet head, 4 columns, a slip rule (RM-2)

Full text: [m3-exit-plan.md](artifacts/roadmap-r37/m3-exit-plan.md) section 3.

**The quiet-head rule.** Item 5 allows 0 crashes in 2,000 CPU-h. A crash fix changes `crates`, and then every counted hour and every input at the head is stale (D from M: M2X:229-240, :293; MX:130-146). The M2 campaign had 0 crashes in 521 CPU-h (M: DL 7000); this one is 3.8 times longer (D). So the head is quiet before its tag:

```text
 12-21 night   cycle-3 health fuzz (8 h, both VMs, uncounted)            cycle ends 12-21, 12-28, 01-04 (D from M: DL 7032)
 12-22 slot    LAST slot for a class E or class C merge into M3H
 12-25 slot    H0 and off-list merges only
 12-28 night   cycle-4 health fuzz on the line head                      it sees every engine path of M3H
 12-29 slot    docs and tools only                                       -> tag M3H, only if the 12-28 night reads 0 crash files
 12-29 night   counted fuzz starts on ep9-x64 alone, about 63 h (D)      the month-17 end (owner rule: counted fuzz at the month end)
```

A crash file in the 12-28 night: fix it, then wait for the next clean night. The tag moves; no counted hour is lost.

**The 4 columns of item 3.** One fresh m2-exit report per target at M3H, in the M2X-TICKET form (M: DL 6979); win-x64 as amended by M2X-WINVM-PRE (M: DL 6997):

```text
 linux-x64   4 Path B sessions (2 in the GR form + 2 in the exit-read form) + the exit-inputs run   ep9-x64 alone, about 2.8 box-h (D)
 mac-a64     the GW13 quiet window, both builds, on the same binaries (M: DL 6998)                 the owner's Mac, nights 12-29 .. 01-02 (OW-11)
 linux-a64   the m2-exit column inputs (speed cells and the d8 half of the cap are N/A, M: M2X:30, :41)   ep9-arm64, about 2 h (G)
 win-x64     2 VM sessions, each its own VM start; the 2-box form of DL 6997: --pathb only, no --linux-pathb; I1 apart   the Windows VM in the fuzz hours; deallocated after, never deleted
 all         --exec and the GC shards from the dispatch run of ci.yml on the M3H tag (a tag push starts no run, M: ci.yml:95-104); FASTDIFF, Spike C; the P-gates form; the fuzz record
 read        cargo xtask m2-exit in 4 columns, then cargo xtask m3-exit, on ep9-arm64                1 day (G)
```

**The rows before the data (rule 96).** M3X-FORM-2 (item 2: the SpiderMonkey rate at the pin d53ebc8b, because the line says "on the same test262 commit", M: P09:119), M3X-GC-FORM with a reader PR (item 4, the strict form of P09:121: a GC-stress run by `workflow_dispatch` of `ci.yml` on the line head each night from the row to M3H, plus the dispatch run on the M3H tag as the reader input; a series file with 1 line per night; the reader PR adds the row id to `GC_FORM_ROWS` and a series check; a new failure must be closed before the tag; "No gate line moves"; the soft form is OW-12), M3X-ITEM6 (item 6 = the 11 lone-surrogate eval files of test262, M: MX:30, P09:123, and route SHIM-TOSTRING, fixed in M3H; the 11-files-only form is OW-12), M3X-FUZZ-PRE (item 5 by the tool as built), M3X-TICKET (the inputs, PASS = every cell PASS, the read root, the slip rule), M3X-MAC-PRE and M3X-WINVM-PRE. Due 12-22 for the form rows, at the tag for the others (G). The orchestrator writes them; the names are proposals.

**The read root.** Default: no hold of the line. The read runs in a records branch cut at M3H that takes only free paths (`docs`, `tools/xtask`; M: DL 6979). The tag `m3-exit` names that branch head; the branch then merges into the line. Why: a hold from 12-29 to the read would stop every on-list merge (at aim, all at 01-05: DEPS-BUMP-5, the T1 slot, and RX1 step 5 code if it missed 12-25) for a week (D). Class E ON and T1 ON stay OFF on the line from the M3H tag to the read row (FWD-MERGE; row R37-EVAL-LAZY-ORDER). The read row names the line head of its day and each on-list merge after M3H with its gate word; the PASS is of M3H. These merges keep the test262 pin, so the form rows still fit a new head cut after them on a slip (all inputs again; D). The test262 bump (UNICODE18-MOVE) does not: M3X-FORM-2 names the pin d53ebc8b, and MX item 2 reads OPEN for a rate of another pin (M: MX:26). So the bump waits for the read row (5.3, RM-8). Fall-back: the M2 form (a hold and a fast-forward).

**The slip rule (in M3X-TICKET, before the data).**

```text
 event                                    act                                                       cost
 a crash in the counted campaign          fix; a new head after a clean health night; ALL inputs     about 63 h of ep9-x64 per campaign (D)
                                          again. One more campaign in the same month-end window
                                          if it starts by 01-09; else the month-18 end (OW-14)
 no VALID Mac window by 01-05             mac-a64 reads NOT-RUN; the exit stays OPEN; next night     nights
                                          No softer form (RD-12)
 one input fails for a host reason        only that input runs again, at M3H                        hours
 an M3 item fails on engine code          the read fails at M3H; new head; all inputs again          as line 1
 no read row by 2027-01-19                the orchestrator writes an order row for the RX switch:    1 row
                                          form (a) of R37-EVAL-LAZY-ORDER (into a new read head, all inputs again), else it waits (b)
```

Aim: 2027-01-06 (G), if the fuzz and every column are valid on the first try, and the SHIM-TOSTRING fix is merged by the 12-22 slot.

## 5. The V8 13.8 `--jitless` speed track

### 5.1 The pin rule (RM-4) and the tracked line TL-138 (RM-5)

Full text: [pin-rule.md](artifacts/roadmap-r37/pin-rule.md). Row: R37-PIN-RULE.

- No node release ships V8 13.8; node 24.22 has 13.6.233.17 (M: R35:13, :529). The pin is d8 13.8.258.54 `--jitless`, built from the tag, official-like: pointer compression, the sandbox, builtins optimization, `v8_jitless=false` (M: R35:539-547).
- The owner words say "soon" and "learn" and name no gate line (M: M6-ORCH-2782). RD-12 bars a gate line change before M5 exit without the owner's own words (M: DL 6962). A new comparator is a gate line change.
- The 1.8 cap uses d8 15.8.24, not node (M: `third_party/shells.toml:23-26`; M2X:274). Speed gates are hard on macOS arm64 and Linux x64 (M: P02:28); no d8 13.8 exists for the Mac, and no d8 at all for linux-arm64 (M: `shells.toml:25`).

```text
 LINE                                                 COMPARATOR TODAY (M)              BY THIS ROADMAP
 M2 exit 1-10 (closed)                                node 24.22 --jitless; QuickJS;    stays for ever; a pin result does not open M2 again
                                                      d8 15.8.24 (the 1.8 cap)
 GR-n lines A and R, the 4 caps; M3 exit 3            the same                          stays
 M4 exit 1, 3 (2 and 8a compare ep9 with ep9)         plain node; 3: 24.22.1 (DL 7056)  stays; no pin cell
 M5 exit 1 (Octane-7, TS seconds); M7 exit 1, 2       QuickJS, seconds                  stays; no pin cell
 M5 exit 4 RX1 gate; M5 exit 6 M2 debt; FV1; JITLESS  node 24.22 --jitless              stays; the pin cell is printed beside
 K-A3, K-A4J (P05:378-379)                            ep9 T0, baseline-AOT              no V8 term: nothing to move
 M7 exit 3, FV2, FV3, K-A4 (JIT-mode lines)           node 24.22 (P10:138)              stays until the T2 design ADR at M7 start
 M8 exit 2: the G7 caps (P02:25)                      node --jitless (1.2); d8 (1.8)    stays; the d8 13.8 RSS is printed beside
 NEW  TL-138: the JetStream M2 list (34 workloads)    the pin                           tracked at each PERF-n; both builds; NOT a gate
```

A gate cell can move later only by a row that quotes the owner's own words for that line, only when the pin runs on every host where the line is hard, and only after a second pin read with class M counts (JetStream at least 7 repetitions, M: P10:147). This is owner item OW-8, default "no move".

### 5.2 Step 0a: the 5-cell run

```text
 cell   engine and build                                  effect read from it (D)
 c0     node 24.22 --jitless (V8 13.6.233.17; today)
 c1     d8 13.6.233.17, node-like (no ptr compression)    shell effect   = c1 / c0
 c2     d8 13.6.233.17, official-like                     build effect   = c2 / c1 and c4 / c3
 c3     d8 13.8.258.54, node-like                         version effect = c3 / c1 and c4 / c2
 c4     d8 13.8.258.54, official-like = THE PIN
```

R35's 2x2 has 4 cells with node as one (M: R35:562-572); c1 is added so that the shell effect stands apart. Its own row, V8-138-2X2-PREREG, comes before the data; the sessions do not start before it and R37-PIN-RULE are on the line. Terms (G unless marked): ep9-x64 alone at night, arm64 idle, as for PERF2 (M: DL 7098); one try of c4 on ep9-arm64; the JetStream M2 list, 3 repetitions, Path B, both ep9 builds; the words "provisional; counted false; not a gate read" (the PERF1 form, M: DL 7064); VOID if the IQR is above 5%; the line that decides: "It sets the first TL-138 cell. It moves no gate."; a statement to the owner if the build effect times the shell effect is more than 5% (G) in either direction.

### 5.3 The steps (RM-7)

Gains are R35's: the change of the 34-workload geomean against node 24.22, D from G factors (M: R35:365). Sizes and aims are G.

| Step | Item | Gain (D from G) | Size (G) | Lane | Class and read | Aim (G) |
|---|---|---|---|---|---|---|
| 0a | G10 pin: 4 d8 builds, the 5-cell run | not a lever | 1 agent-day + about 1 VM day | L2 | rows V8-138-2X2-PREREG, then -READ; moves no gate | builds 12-15; sessions 12-16 night; read 12-17 |
| 0b | One untimed measure round on ep9-x64: profiles of the 12 workloads with none (R35 Q5) and the V8 areas no note covers; new profiles of the doxbee pair, OfflineAssembler and multi (Q6); the megamorphic counters; R36 S1; step 0 of R36 C1 (the no-Proxy run) | sizes the +13.5% bound (D, M: R35:58) | 1-2 agent-days | lane L1 writes, L2 runs | no merge; a note in `docs/measurements/` | 12-17 .. 12-19 |
| 1 | A1 EVAL-LAZY: eval and `Function()` | +8.94% | 10-16 agent-days | lane L1, seat A (front end) + seat B (VM side, 3-5 agent-days) | class E, its own read (5.6) | prototype 12-19; merge slot 01-08, the first slot after the M3 exit read row |
| 2 | R35 C11, RX1 step 5 (the interpreter, the backend, the ep9_vm edge), then the RX switch | +2.41% | 6-10 agent-days | L9, 1 fixed seat | step 5 code: on list (M: `ep9_rx1` `lib.rs:18`); H0 if the switch is OFF and R-C reads 0. The switch: class E, its own read; the RX1 gate cell on node 24.22 `--jitless`, the pin cell beside | code 12-25 or 01-05; switch 01-12 |
| 5 | E8 PRIVATE-NAME-IC (= R36 P1) | +1.20% | 3-5 agent-days | lane L1, seat B | an H16 fill row + a design note; class E if R-C 0, else class C in the GUARD form (5.5) | 01-15 |
| 6 | The S and S-M levers of R35 ranks 7-42, in R35's order: A7, B1, E1 (= R36 C1, after 0b), D1 (after the 0a read), B2, E3, F2, F1, D2, F3, and the RX levers C3 and C6 of R35 | +0.48% .. +0.17% each | 12 levers x 1-3 agent-days | lane L1 seat B; L9 (the 2 RX levers) and L8 (F1-F3) after the RX switch | sets of 3-4, each with its own amend row before its read (5.5) | batch 1 (B1, B2, D2) 12-22 if a read is free, else 01-12 |
| 4 | A2 PREPARSE part 1: a lazy scope pass for inner function bodies; every early-error check stays eager | at most a part of +3.63%: the pool is the scope pass, 7 of 31 ms (D) | 5-8 agent-days | seat A, after lazy for scripts | first a design note (which checks stay eager), a kind review against H01 B1 and B4 (0 / +1 in its cap row), a dated note on P01 section 8; then class E, its own read | after 01-15 |
| 3 | A8 DEPTH-ONE-CHECK | +1.99% | 3-5 agent-days | seat A | first a measure after step 1. Needs CF-6 (Frozen rewrites of H01 and H23, G8 +2) and owner item OW-3. No build before a yes | measure after 01-05 |
| 7 | A2 PREPARSE part 2: an oxc preparse mode or a re-enter-at-offset parse | the rest of +3.63% | XL, cross-project | seat A + the owner | a draft in `docs/upstream/` (TC-4) | after step 4 shows the rest |
| - | F5 GC-PHASE-STATS (before F6, F9) | 0 (a measure) | 1 agent-day | lane L1 seat B | on list (`ep9_heap`, M: FP:86-87); H0 if behind a flag that is OFF and R-C 0, else class E | 01-08 |
| - | The M-size levers of R35 ranks 10-18: the RX levers C1, C10 and C5 of R35, and E10, B6, B3 | +0.47% .. +0.32% each | 3-5 agent-days each | after the 0b note ranks them | as step 6 | deferred (section 9) |

- **JSON is sized again after 0a.** The JSON.stringify fast path is ON in 13.8 and OFF in 13.6 (M: R35:75). D1, D2, D4 and D5 get a new rank after the 0a read. JSON can only move up (G), so D2 may ride batch 1.
- **Step 2 order (RM-8).** RX1 step 5 needs a test262 pin with Unicode 18 property escapes (M: FP lane table, L9 row; the routes board). That bump is an H26 Frozen rewrite (G8 +1) and moves the test262 base. So the code is built now with the switch OFF. The bump lands at the first read after the M3 exit read row (aim 01-08, read 2), never between the M3H tag and the read row: a read head cut after the bump would need the item 2 rate at the new pin and a new form row (M: MX:26; section 4, the read root). It does not go into M3H either: M3X-FORM-2 (due 12-22) names the pin d53ebc8b, the cycle-3 and cycle-4 cap rows carry no H26 line (7.3), and the 12-22 slot has 2 reads (6.4). The switch lands after the bump (aim 01-12).
- **T0 handler levers.** F7 and F8 are class C. Their read form is row R37-LEVER-READ (5.5). Their trigger is in section 9.

### 5.4 The pools and the sums

```text
 After A1 the full-text passes stay: about 31 ms of 113 ms per eval on the Mac (M: AA:383-391, :439; Mac profiles from before PR #66)
   scope::analyze_full          7 ms   - step 4 (a lazy scope pass for inner bodies)       ep9 only
   check_depth + post_checks    6 ms   + step 3 = A8 (12 ms, D from AA:388, :390)          needs an owner yes (CF-6)
   prescan                      6 ms   +   post checks cannot wait: eval reports every early error first (M: AA:443)
   the semantic crate           6 ms   + step 7 (11.6 ms, D)                               needs an oxc API
   AST parse                  5.6 ms   +
 R35's whole lever A2 is 13 of 31 ms (D: first x1.74, M: R35 rank 2). So step 4 alone is at most x1.29 on first-inspector (D: 31 / 24).
```

| Sum (against node 24.22, from 0.614, M: DL 7099) | Steps | List ratio (D from G factors) |
|---|---|---|
| ep9 only, no owner call | 1, 2, 5 | 0.614 x 1.129 = about 0.69 (D: 1.0894 x 1.0241 x 1.0120 = 1.129) |
| with an owner yes on A8 and an oxc API | 1, 2, 3, 4, 5, 7 | 0.614 x 1.193 = about 0.73 (D) |
| all 74 sized levers | - | about 0.84 (G, M: R35:71; overlaps not removed) |

- Against the pin the list starts lower: 0.606 .. 0.595 from JSON alone (G, M: R35:76), before any build or shell effect. Steps 1, 2 and 5 then give about 0.68 .. 0.67 (D from G).
- Expected TL-138 at PERF-4, if steps 1, 2 and 5 are merged: about 0.67 .. 0.69 times the build and shell effect of step 0a (G).
- The R35 list does not reach 1.0 (D). The rest is in the 11 workloads with no known cause (bound +13.5%, D, M: R35:58). So step 0b comes before the small levers, and row R37-LEVER-READ comes before the 0b note.

### 5.5 Lever read forms (RM-11)

Full text: [lever-read.md](artifacts/roadmap-r37/lever-read.md). Row: R37-LEVER-READ.

FWD-MERGE gives the GUARD form to a handler change "with no gain claim" (M: DL 7029). FWD-MAIN says "No car 4 and no new interpreter-speed read form" (M: DL 7028). So a handler lever with a list gain had no lawful read (D).

```text
 lever head                          class           read                                                     row needed
 R-C 0, alone                        E               1 merge = 1 gate read (GR-n)                              none
 R-C 0, a set                        E (1 branch)    1 gate read for the set                                   1 amend row per set (the DL 7091 form)
 changed handler, gain on TL-138     C               GUARD form: ticket, R-C members, guard cells, GR-n,       the ticket of that head
   only                                              revert line; no line M1; TL-138 before/after = information
 changed handler, gain on a gate     -               not allowed: FWD-MAIN ended cars with a decision cell     an owner word
```

At most 1 class C head is in flight (M: DL 7029). Lane L3 has the slot first; the T1 CALL car is in the cycle-3 cap (M: M6-ORCH-2768).

### 5.6 The eval-lazy order (RM-3)

Full text: [eval-lazy-order.md](artifacts/roadmap-r37/eval-lazy-order.md). Row: R37-EVAL-LAZY-ORDER.

```text
 DL 7029, Order clause:  "class E ON (S2b, L1 lazy) and T1 ON wait for the M3 exit read"   (M)
 R35 rank 1:             A1 EVAL-LAZY, +8.94% of the list (D from G factors) = L1 lazy for eval code = class E
 M3 exit read:           aim 2027-01-06 (G); one fuzz crash moves it by weeks (D)
 => the top lever would wait for a read that does not test its speed, and for each slip of that read.
```

- The eval and `Function()` path goes ON by its own class E read in 1 of 2 ways: (a) in a head of the M3 exit read, merged by the last class E slot of that head; (b) at the first batch slot after the M3 exit read row. It stays OFF on the line between the tag of a read head and the read row. Realm scripts and modules stay eager (M: AA:447).
- For M3H, (a) means a merge at the 12-22 slot or before. The size says it will not make that, so (b): aim 01-08 (G), 3 days after the first design (01-05).
- A prototype comes first (2 agent-days, G). The line is fixed now: first-inspector-code-load reads at least 2.0 times its ratio of today (0.088 -> at least 0.176, D from M: AA:439). Below the line, the lever is sized again.
- H04 is Frozen (M: H04:5). A design note comes first, with no ADR change. The H04 rows (Q1, Q2, Q4, and the Rules row "Every function of a unit has bytecode" if the check changes, M: H04:49, :78, :100) land in the A1 PR with their gate output, and stand in the G8 cap row of that cycle first: high reading 0 / +4 (D).
- A lazy-path failure of an M3 item at a head that holds the merge fails the read at that head; the next read needs a new head and all inputs again (D).
- Lazy compile for scripts and modules, S2b ON and T1 ON still wait for the M3 exit read. When scripts get their turn, their read prints Babylon, cdjs and mobx-startup, eager against lazy (M: AA:447; R35:623). OW-15 holds the default: scripts stay eager.

## 6. Lanes, seats, slots, VM hours (RM-6)

Full text: [lanes.md](artifacts/roadmap-r37/lanes.md). Row: R37-LANES. The token split is G and stays in this report.

### 6.1 Tokens

```text
            never pause          pause last <------------------------------------------> pause first
            L0     L2            L3      lane L1    L9      L4        L5      L8       L6      L7
 was (M)    1.5    1.5           3.5     0          0.5     1.5       2.5     1.25     0.75    1.0     = 14.0
 new (G)    1.5    1.5           3.5     2.5        1.0     1.0       1.5     0.25     0.5     0.75    = 14.0
 M tokens a day ("was": FP:143, M; the total 14.0 is G, M: DL 7028 Risk text)
```

Lane L3 keeps 3.5, because "T1 is the only path to the M5 line" (M: DL 7028).

### 6.2 Seats

```text
                     until eval lazy merges (aim 01-08)         after it                          after the RX switch (aim 01-12)
 L3 (T1)             2                                          2                                 2
 lane L1 seat A      A1 front end                               -> L4: lazy for scripts, step 4   step 4, the A8 measure
 lane L1 seat B      A1 VM side, then F5, batch 1, E8           levers                            levers
 L9 (RX)             1 fixed: RX1 step 5                        1 fixed: the switch               -> L6 A3-thin, or L8, or L4
 M4 seat             1: L5 (RT S5, S6), then L4, L6 by need     1                                 1
```

At most 6 implementers at once (G, FP:148). The cost: L4, L5 and L6 share 1 seat until eval lazy merges; the M4 exit aim moves to 2027-03 (G; OW-9). A3-thin stays in lane L6 after T1 S4b (M: FP:134), so the K-A3 pre-check can fall after the M5 exit; it "does not gate M5" (M: P09:141).

### 6.3 Pause order

```text
 old (M: DL 7028 item 4):  L7 -> L9 -> L4 -> L5 -> L6 -> L8 -> L3                  L1 "ends with car 3"
 new:                      L7 -> L6 -> L8 -> L5 -> L4 -> L9 -> lane L1 -> L3       L0 and L2 never pause
```

### 6.4 The slot map

Batch slots are Tue + Fri (M: DL 7029). One read holds the line for about 5 h (D from M: M6-ORCH-2766, M6-ORCH-2801), so a slot day takes at most 2 reads (G). The full map is in lanes.md section 5. Read demand from 12-15 to 01-15 is 13 reads in 10 slots (D). The SHIM-TOSTRING fix (M3 item 6) adds 0 reads if it rides the 12-18 H0 batch or takes read 2 of 12-22 (the CALL car then takes the T1 slot of 01-05), and 1 if it takes read 2 of 12-18 (D). The key slots: 12-18 or 12-22 for the SHIM-TOSTRING fix; 12-22 is the last slot for class E or C into M3H; 12-29 takes docs and tools only, then the M3H tag; 01-05 takes DEPS-BUMP-5 and the T1 slot; 01-08 takes eval lazy alone, after the M3 exit read row, and the Unicode 18 move as read 2 (RM-8); 01-12 takes the RX switch alone. Lane L3 loses 3 slots for class C merges (12-25, 12-29, 01-01), so the M5a aim moves by about 1 week, to 01-23 .. 02-20 (G).

### 6.5 VM hours

```text
 12-15  GR-10: ep9-x64 alone, arm64 idle, queue paused (M: DL 7006). THEN the d8 builds on x64 (untimed).
 12-16  day: the arm64 queue is open. Night: the 2x2 sessions on x64 alone; arm64 idle (the PERF2 form, M: DL 7098).
 12-17  step 0b on ep9-x64, untimed. The arm64 queue stays open.
 rule   timed x64 jobs run in the +0800 night where they can. Lane L1 needs the arm64 queue at least 12 h a day (G).
```

### 6.6 The row

R37-LANES amends DL 7028 item (4) only: the lane L1 id, the move of the eval path from L4 to lane L1, the L9 seat, the pause order.

## 7. Contracts before a freeze gate (RM-9, RM-12)

### 7.1 The CF list

| ID | Contract | Freeze gate (M: AR section 3.4) | Work before it | Owner | Due (G) |
|---|---|---|---|---|---|
| CF-1 | H35-Q9, the unit-data slot rule (F20) | A3 gate = M8 exit (M: H35:7; P13:621) | A decision row with a test that loads 64 or more native units into one isolate; how many units one `ep9c` build makes; the unit-unload rule. 1-2 days of measure + 1-2 agent-days (G). H35 is Accepted, not Frozen (M: H35:5): G8 does not count it | L6 writes; L2 runs | the K-A3 pre-check, or the first baseline-AOT unit |
| CF-2 | The lazy-deopt form: H29 "swap only" (Frozen Contract), H31 "compiled fuse reads" (A3 gate), the H29 A4-built part (A4 gates) | A3 gate (the H31 part, M: AR:96); A4 gates (the H29 A4-built part, M: AR:94) | Move route MC-w28-9.2 from "A4" to the T2 design ADR. One measure in M5: the after-call read cost in T1 code on call-heavy kernels. If the check form wins: rewrite rows on H29 and H31 (G8 +2, high reading) | L3 measures; the T2 ADR author decides | measure at T1 S5b or S6; decide in the T2 design ADR at M7 start |
| CF-3 | H37 Schema v0: row H37-Q7 with 3 join forms for bundles | A4 start = M7 start | One text row; decide with the shipped-bundle variant of SP-RegionCoverage (M via V: P09:257). 0.5 agent-day (G). H37 is Draft (M via V) | L6 | with the 8e run; last day M7 start |
| CF-4 | H33 baseline-AOT IC cell map; the H08 words "the first execution fills the cell" (M via V: H08:36) | A3 gate | Count IC-cell fills at unit start on STARTUP-SET. Only if they cost: a unit shape section (an H35 append) and an H08 row at high reading 0 / +1 (a kind in dispute is rewrite, M: AR:79) | L6 | the K-A3 pre-check, or the first baseline-AOT unit |
| CF-5 | H35: the "bubble" name, a reserved kind for the inlinee-to-inliner index, one registry for `codegen_flags` | A3 gate | Already routed (LRN-04, LRN-05; M via V: R19:159-160). Keep on the A3 list | L6 | A3 |
| CF-6 | H01 B2 / B3 and H23 (Frozen): the depth layers | no gate; only if R35 A8 is taken | A measure after step 1. A yes is 2 Frozen rewrites (G8 +2) and owner item OW-3 | lane L1 seat A measures; the owner decides | after 01-05 |
| CF-7 | The 3 parts that freeze at M4 exit: the H03 lowering table, the H13 snapshot build, H19 "external strings" | M4 exit (M: AR:88-89, :107; H19:7) | 2 weeks before the M4 exit read: each part is built, or its freeze point moves by the Accepted-state path (M: AR:65, :68, :84): a rewrite row in the ADR Freeze table and Change-log, a review record with data, an approval by a role that did not write it, the AR section 3.4 cell note, and a DL row (the H24 form of 2026-11-11, M: H24:131-132, AR:91; pre-freeze churn, not G8). A DL row alone moves no freeze point. The M4 exit lines stay | L4 + L5 | the M4 exit read minus 2 weeks |

No change before any gate for the report's other asks: H01, H05, H08 and the H30 model (M via V: verify.md:120). New H35 sections and flag bits are appends with no freeze point (M: H35:119, :196).

### 7.2 Every freeze point from M4 exit to M8 exit

```text
 M4 exit        S2b gate (M5)      M5 exit            M7 start = A4 start     M7 exit            A3 gate (M8 exit)                         A4 gates, K-A4P (M8 exit)
 ---+---------------+-----------------+-------------------+---------------------+----------------------+--------------------------------------+---->
 H03 lowering    H17 "S2 weak      H38 "T1 body       H21 build               H34 JIT finalize   H24 AOT parts                              H29 A4-built part
   table         transition          rules"           H37 Schema v0           forms (T1, T2)     H35 container core            <- CF-1, CF-5  H32 budget numbers
 H13 snapshot    child"                                 <- CF-3                                  H33 baseline-AOT IC cells     <- CF-4        H34 optimized-AOT unit forms
   build                                              CF-2 is decided here                       H31 compiled fuse reads       <- CF-2        H16 T0 recording policy
 H19 external                                                                                    H34 baseline unit forms                      H17, H18, H19 tuning (gated)
   strings <- CF-7                                                                                                                            H32, H33 hybrid parts (K-A4P)
```

Source: the AR section 3.4 table (M) and H38:196 (M: "T1 body rules", M5 exit). Later than M8: the A5 parts and the T3 forms (M9). This roadmap adds work only where a "<-" stands.

### 7.3 G8 cap rows (RM-12)

The cap row comes before any spend of its cycle; no raise after a verdict; a fill whose kind a reviewer can dispute counts +1 (M: DL 7032). Cycles are 7 days; cycle 2 ends 2026-12-14 24:00 (M: DL 7032).

| Cycle | Days (D) | Cap row due | Lines this roadmap adds, at the high reading (D; the cap row writer counts again) |
|---|---|---|---|
| 3 | 12-15 .. 12-21 | written: +9 (M: M6-ORCH-2768; not yet in the log at 069903f5) | none. The eval-lazy design note is no ADR change. No H04 row may be reviewed in cycle 3 without its own cap row first. The SHIM-TOSTRING fix merges in cycle 3 (12-18) only if it needs no H05 row (G8 0) |
| 4 | 12-22 .. 12-28 | by 12-21 24:00 | DEPS-BUMP-4 pin fills 0 / +1 (the DEPS-BUMP-3 precedent, M: DL 7032). The SHIM-TOSTRING fix: H05 0 / +1, only if its design note needs an H05 row; then it merges at 12-22. H05 is Frozen whole since M1 exit, with no Freeze table (M: H05:5, :95), so the Frozen-part column of AR section 3.2 applies and no pre-freeze row can carry it (AR:84 covers a part before its freeze point). G8 counts a rewrite on a Frozen part, and a kind in dispute is rewrite (M: AR:65, :79-80) |
| 5 | 12-29 .. 01-04 | by 12-28 24:00 | none (the quiet head) |
| 6 | 01-05 .. 01-11 | by 01-04 24:00 | eval lazy: H04 0 / +4, and H02 0 / +1 if the unit gets a "not compiled yet" function form (M: AA:434); the H14 slot kind byte is an append (0). The H26 Unicode 18 move +1 / +1. DEPS-BUMP-5 0 / +1 |
| 7 | 01-12 .. 01-18 | by 01-11 24:00 | E8: H16 fill 0 / +1. Step 4: H01 B1, B4 kind review 0 / +1, if its design note is done |
| later | - | in the cycle of the act | CF-6 (A8): +2 (H01 and H23). CF-2 check form: +2 (H29 and H31). CF-4: H08 0 / +1 |

## 8. The toolchain track (oxc, Rolldown, Vite)

Rules (M: `docs/plan/12-governance.md` section 5; P11:98; `docs/upstream/README.md`): only the owner posts. A draft is "ready" only when an agent that did not write it ran the repro on the pinned version and on upstream main. A ready draft goes into the next status as "ready to post", as a statement. "No work waits on a post" (M: P12:166). So this roadmap puts no date on the owner. Eval lazy needs no oxc API (finding 1).

```text
 NOW (ep9 work)               WITH A1 (M4)              AFTER EVAL LAZY          BEFORE M7 START       M7 EXIT / AFTER A3
 TC-1 ready check of the      TC-3 eval lazy            TC-4 preparse: part 1    TC-6 hint join text   TC-8 closed-world memo
      recursion-check draft        (ep9 only)                in ep9, part 2            (= CF-3)        TC-7 PGO on built output
 TC-2 ready check again       TC-5 units from Rolldown       a draft for oxc                           TC-10 unit shape section (after CF-4)
      on the pin 0.160.0           chunks (after ep9c)                                                 TC-9 perf lint: any time, low value
```

| ID | Item | ep9 step (no post) | Cross-project need | When (G) |
|---|---|---|---|---|
| TC-1 | oxc depth limit | The text that fits the open oxc PR #28929 is `docs/upstream/oxc-parser-recursion-check.md`; its status is "draft (2026-11-25)" (M: its line 6). Step (a): a second agent runs its repro on oxc 0.160.0 and on upstream main, and reads the PR state again (the last read is of 2026-11-24, M: its "Upstream state"). Step (b): then "ready to post" in the status. With no post, patch 0002 stays | If the PR merges with its fixed private limit of 256 and reaches the pin by a bump: ep9 patches the new check out, or rejects programs above 256 levels that node accepts (D) | step (a) in the week of 12-14 |
| TC-2 | oxc eval options (#11793); the `Function()` parse | The 2 drafts are "ready (2026-10-21)" on oxc 0.155.0 (M: `docs/upstream/README.md:6`, :19). The pin is 0.160.0 now (M via V: `Cargo.toml`). Run the ready check again on the pin, then name them in the status | oxc review. Speed 0; less upkeep (D) | after TC-1 |
| TC-3 | Lazy compile of eval code | all of it (step 1) | none | 01-08 |
| TC-4 | Preparse | part 1 in ep9 (step 4); 1 new draft for part 2 | oxc: a preparse mode or a re-enter-at-offset parse (M: P01:182). Bound 11.6 of 31 ms (D). Fall-back: an own preparser only after a P3 or P5 trip (M: P01:170, :172) | after step 4 shows the rest |
| TC-5 | A1 units from Rolldown chunks | after `ep9c build --bytecode` (M4 exit 8): a plugin on a public bundle hook (M via V) | none | with A1 |
| TC-6 | Hint join for bundles | the H37-Q7 text (CF-3); SP-RegionCoverage with the shipped-bundle variant | oxc: an origin table kept by its passes; Rolldown: keep it through link and scope hoisting. Months of work there (G) | text before M7 start |
| TC-7 | PGO on built output | `ep9 run --profile-out`, then `ep9c build --opt --profile` (A3 / A4 work, M via V: P13:438-439) | a Vite build wrapper | after A3 |
| TC-8 | Closed world | the LRN-07 (b) memo gets 3 inputs: host policy + fuses, not a scan; 11 static fuses (M via V); the gain is in jitless code only | Rolldown: an export of graph and effect data, as a hint source only | M7 exit (M via V: P13:745) |
| TC-9 | Perf lint | ep9 gives the pattern list (R36 S1 and C1) | the oxc linter: plain diagnostics; no engine contract | any time; low value |
| TC-10 | Unit shape section | seed it in `ep9c` from the PROFILED FactSnapshot and the H37 classes table | none | after the CF-4 count |

Two more drafts wait with no date: `oxc-let-as-label` and the dropped `oxc-strict-eval-default-init` (M: `docs/upstream/`).

## 9. Drop and defer

**Drop (not taken from the report; M via V: verify.md:190).** Its P0.1 and P0.2 as work items; BOLT and symbol ordering; "track oxc HEAD" and in-memory AST sharing; a unit output format with no text; bundle-wide key reorder and `undefined` fill; a linter certificate as trusted input; a bundle scan as a proof of no eval; dev or test profiles onto build units; a certified lean profile; pointer compression and raw unboxed fields; escape analysis from day 1; a pointer-table sandbox in v1; the frontier matrix as a gap list.

**Defer, each with a trigger.**

| Item | Trigger | Cite (M) |
|---|---|---|
| 8-byte slots (N6) | None by this roadmap. A failed G7 cap moves S3 into M5; it does not reopen N6. If the 0a run shows a build effect on pointer-heavy workloads that the R35 levers cannot cover, the data goes to the owner as a statement (OW-13) | P02:25, :39 |
| T0 layout work | Rule 100: a fall of more than 2% (M) on both boxes is read by the LAYOUT-PIN form before the next merge; or the RD-3 revert line. The R-TS top is 1.0276 against 1.030 now (M) | DL 6045; DL 6953; DL 7103 |
| F7, F8 (T0 handler levers, +0.41% and +0.20%, D from G) and the handler work that the 0b note names | after the 0b note; each is a class C head in the GUARD form of row R37-LEVER-READ; it takes the class C slot after lane L3 | R35:381, :400; DL 7029 |
| The M-size levers of R35 ranks 10-18 | after the 0b note ranks them | R35 section 9.2 |
| Copying nursery (R35 F14, +0.72%, D from G) | the GC share stays near 10% (M: R35 section 8) on the doxbee pair and splay after F5, F1, F2, F3, F6 and S2b | R35:374 |
| Megamorphic keep rule, accessor fast path, set cache | the counter run of step 0b; decide at T1 stage S6 | H16:281; verify.md:198 |
| T1 resume entry for generators and async | one measure at the M5b read | P13:842 |
| Escape analysis in T2; built-in lowering in T2 | the T2 design ADR (the room F9; the first list from a call-target census) | verify.md:200-201 |
| Hybrid re-tier policy (LRN-01, -02, -03) | the A4 gate and K-A4P; 1 T1 SHORT-RUN data point at the M5a read | P13:750-751 |
| A8 build (step 3) | the owner's yes on OW-3 after the measure | H01, H23 |
| Lazy compile for scripts and modules; S2b ON | the M3 exit read, then each by its own class E read | DL 7029 |
| The RX switch into a new read head (form (a), 5.6) | no M3 exit read row by 2027-01-19 (G) | section 4 |
| A softer M3 form (item 2 at e4fbf57; item 5 as a sum over heads; item 3 by GR-n alone) | only the owner's words (RD-12) | DL 6962 |
| A pin on the Mac or on Windows | an owner word that moves a line that is hard there | section 5.1 |
| 3 plan drift notes (P04:53 T1 frames; P04:144 and P06:160 dynasmrt) | the next records batch (route R37-DOC-DRIFT). True fixes, but not roadmap | verify.md:66, :208 |

## 10. Owner items (statements; each has a default; no work waits)

Form (M: AR:67; `docs/plan/12-governance.md` section 5): each item goes into the next owner status as a statement with its default. The owner can strike a default with one word. None is a question.

| ID | Item | Default until the owner says other | When it matters (G) |
|---|---|---|---|
| OW-1 | Which V8 13.8 build is the bar | the official-like d8; all 5 cells of the 0a run are reported | step 0a |
| OW-2 | The oxc posts | the owner may file at will; ready drafts are named in the status; no work waits | when TC-1 step (a) is done |
| OW-3 | Speed against a safety rule: drop depth layers (A8; H01, H23), trust own units in the verifier (A5; H02), a length-only hash for long strings (D11; H12) | keep the 3 rules; measure A8 after step 1 | after 01-05 |
| OW-4 | RX1 stays on its V8 base after the 13.8 move | keep (the bar is a speed bar, M: R35:619) | before the RX switch |
| OW-5 | Closed-world bundle mode | not decided; due M7 exit | M7 exit |
| OW-6 | A lean profile with no compiler and no source | no (H05, N13); may reopen after the M8 G15 report | after M8 |
| OW-7 | A sandbox in v1 (D6) | none (M via V: P11:92) | on an owner request |
| OW-8 | Do the gate cells of open `--jitless` lines (the RX1 gate, FV1, the M2 debt line) move to the 13.8 pin? | **No move.** Both cells are shown after the 0a read. One owner word per line moves it, when the pin runs on every hard host of that line | after 12-17 |
| OW-9 | Seats and tokens: the 13.8 levers against M4 runtime work | the split of section 6 (the M4 exit aim 2027-03, G) | now |
| OW-10 | Is TL-138 a gate with a number? | no: a tracked line. A number can be set after PERF-4 | after 01-18 |
| OW-11 | The Mac gate window for M3 item 3 (night hours, 12-29 .. 01-02) | run it, under the owner words of 2026-12-02 for the M2 window (M: DL 6998). That those words stand for a new window is G. If struck: the mac-a64 column reads NOT-RUN and the M3 exit stays OPEN | 12-29 |
| OW-12 | Softer readings of M3 exit item 4 (the CI shards of each PR into the line, in place of a nightly run) and item 6 (the 11 test262 files only; SHIM-TOSTRING due M4) | **The strict readings of section 4 stand:** a nightly GC-stress run by dispatch from the form row to M3H; SHIM-TOSTRING fixed in M3H. A softer reading is used only by the owner's own words for that item (RD-12). Cost of strict: about 8 dispatch runs (D); 1 engine fix by the 12-22 slot, or the M3H tag moves (G). A fix after about 01-05 moves the counted campaign to the month-18 end window, about 4 weeks later (D from G aims, by the slip rule of section 4: a campaign that cannot start by 01-09 waits for the month-18 end) | 12-22 |
| OW-13 | N6 (8-byte slots) | stays; data from the 0a run is shown if it speaks to it | after 12-17 |
| OW-14 | A second counted fuzz campaign in the same month-end window after a crash fix | yes, one, if it starts by 01-09 | only on a crash |
| OW-15 | Lazy compile for realm scripts if it lowers TL-138 | scripts stay eager by default; M4 exit 7 reads lazy by a switch | at its class E read |

Decided here, not owner items (technical; each is logged in a row or in this report): the strict forms of items 2, 4, 5 and 6 (a softer item 4 or item 6 form is OW-12); the quiet-head rule; the RX switch after the M3 exit read; the Path B script form; the 5 cells; the pin on x64 with one arm64 try; the seat map.

## 11. The near calendar (aims, G)

All times +0800. Every date after 12-15 is an aim (G). The full table is in [calendar.md](artifacts/roadmap-r37/calendar.md).

```text
 12-14 Mon  FUZZ-H-C2 (8 h, both VMs; M: DL 7080). REVIEW 2 (RD-12). G8-CAP-C3 by 24:00. The R37 PR is pushed after the fuzz run.
 12-15 Tue  slot 1: the H0 batch; GR-10 on x64 alone. Then the 4 d8 builds (untimed)
 12-16 Wed  row V8-138-2X2-PREREG; night: the 0a sessions. The A1 prototype starts
 12-17 Thu  step 0b (untimed). Row V8-138-2X2-READ. MODES-W72. The owner status with OW-8, OW-11, OW-12
 12-18 Fri  slot 2: the H0 batch of the lanes (T1 S4b if READY); the SHIM-TOSTRING fix (in the batch if H0, else read 2; only with no H05 row)
 12-19 Sat  the A1 prototype number against its line. The 0b note
 12-21 Mon  G8-CAP-C4. Night: the cycle-3 health fuzz
 12-22 Tue  slot 3: DEPS-BUMP-4; the SHIM-TOSTRING fix if it missed 12-18 or needs an H05 row, else the T1 CALL car or lever batch 1. LAST slot for class E or C into M3H. M3 form rows due; the nightly GC-stress dispatch starts
 12-25 Fri  slot 4: H0 and off-list merges only
 12-28 Mon  G8-CAP-C5. Night: the cycle-4 health fuzz on the line head
 12-29 Tue  slot 5: docs and tools only. Clean night -> tag M3H; the M3X rows. Night: the counted fuzz starts (about 63 h, D)
 12-30..01-02  the fuzz; the CI run on the tag, by dispatch; FASTDIFF, Spike C, test262-full; 2 Windows sessions (the 2-box form, DL 6997); the Mac window; then 4 Path B sessions
 01-03..01-05  xtask m2-exit in 4 columns, then xtask m3-exit, in the records branch. G8-CAP-C6
 01-05 Tue  slot 7: DEPS-BUMP-5; the T1 slot. No class E ON, T1 ON or test262 bump before the read row
 01-06 Wed  the M3 exit read row (aim). From here: eval lazy at the next slot
 01-08 Fri  slot 8: eval lazy ON (class E, alone, its own read; only if the read row is in the log); UNICODE18-MOVE if READY (read 2; also only after the read row); F5; the A8 measure. PERF3-PREREG, then PERF-3: the first TL-138 cell with the lever
 01-11 Mon  G8-CAP-C7
 01-12 Tue  slot 9: the RX switch (class E, alone); lever batch 2
 01-15 Fri  slot 10: E8; the T1 slot
 01-16..18  PERF4-PREREG, then PERF-4: TL-138 after steps 1, 2, 5 and the sets. Re-rank with the 0b note and the pin data
```

After that: the step 4 design note and build; the M5a read (aim 01-23 .. 02-20, G); the M4 exit read (aim 2027-03, G).

## 12. Rows and ADR changes

**In this PR (docs only).** 5 decisions-log rows at the file end, each with its evidence file: R37-ROADMAP (this report), R37-LANES ([lanes.md](artifacts/roadmap-r37/lanes.md)), R37-EVAL-LAZY-ORDER ([eval-lazy-order.md](artifacts/roadmap-r37/eval-lazy-order.md)), R37-PIN-RULE ([pin-rule.md](artifacts/roadmap-r37/pin-rule.md)), R37-LEVER-READ ([lever-read.md](artifacts/roadmap-r37/lever-read.md)). Dated in-line notes at the line end (no line moves) in `README.md:5`, P09:3, :4, :10, :101, :115, P10:138 and `docs/PLAN.md:217`; one new section 9 at the end of P09 (status facts only; no aim dates). No ADR file changes. A first-design row that would have moved a gate cell (V8-138-PIN-LIVE) is dropped.

**Later (not in this PR; the orchestrator and the lanes write them).**

| When (G) | Row or change | Kind | G8 (high reading, D) |
|---|---|---|---|
| 12-14 | REVIEW 2 (RD-12); G8-CAP-C3 (written, +9) | orchestrator rows | cap row |
| before the 0a sessions | V8-138-2X2-PREREG: the 5 cells, the 3 effects, the VOID rule, the line that decides, the arm64 fall-back | pre-registration | 0 |
| 12-17 | V8-138-2X2-READ; the owner status with OW-8, OW-11, OW-12 | read; statements | 0 |
| by 12-21, 12-28, 01-04, 01-11 | G8-CAP-C4, -C5, -C6, -C7 with the lines of 7.3 | cap rows | cap rows |
| 12-21, 12-28, 01-04 nights | the cycle health fuzz rows (the FUZZ-H-C2 form) | uncounted fuzz | 0 |
| by 12-22 | M3X-FORM-2, M3X-GC-FORM (+ the reader PR with the series check), M3X-ITEM6; the SHIM-TOSTRING fix PR (the route stays due M3) | decision rows; 2 code PRs | 0; the SHIM-TOSTRING fix H05 0 / +1 only if its design note needs an H05 row (7.3, cycle 4) |
| before each lever set | 1 amend row per set, in the W8-LEVERS-BATCH form | amend | 0 |
| 12-29 | tag M3H; M3X-TICKET, M3X-FUZZ-PRE, M3X-MAC-PRE, M3X-WINVM-PRE | pre-registration | 0 |
| 01-01 .. 01-06 | the fuzz read row; the Mac and Windows read rows; the M3 exit read row; tag `m3-exit` | reads | 0 |
| with the eval-lazy PR | H04 rows Q1, Q2, Q4 (+ the Rules row if the verifier check changes) with gate output; the H14 slot-kind append row and its ledger entry; H02 if the unit form changes | ADR fill / rewrite / append | H04 0 / +4; H02 0 / +1 |
| at each PERF-n | PERF3-PREREG / -READ, PERF4-PREREG / -READ (the PERF1 form; TL-138 cells) | read | 0 |
| 01-08 if READY (read 2, the first read after the M3 exit read row), else the next free read after the read row; the RX switch waits for it | the H26 Unicode 18 move (the test262 bump) | Frozen rewrite | +1 |
| with E8 | an H16 fill row + a design note | ADR fill | 0 / +1 |
| before step 4 | a design note; the H01 B1 / B4 kind review; a dated note on P01 section 8 | fill or rewrite by the review | 0 / +1 |
| only on an owner yes (OW-3) | H01 B2 / B3 and H23 for A8 (CF-6) | Frozen rewrites | +2 |
| M5, T1 S5b / S6 | the CF-2 measure note; at M7 start maybe H29 "swap only" and H31 | Frozen rewrites if the check form wins | +2 |
| the K-A3 pre-check or the first baseline-AOT unit | the H35-Q9 decision row (CF-1); an H35 append and an H08 row only if CF-4 costs | pre-freeze fill; append; H08 in dispute | 0; 0; 0 / +1 |
| M7 start | the H37-Q7 text row (CF-3); route MC-w28-9.2 moved to the T2 design ADR; the JIT-mode comparators decided again | fill (pre-freeze) | 0 |
| the M4 exit read minus 2 weeks | CF-7: the H03, H13, H19 parts built, or reviewed Accepted-state rewrites of their Freeze fields (the H24 form) | pre-freeze rewrite + review record | 0 |
| the next records batch | route R37-DOC-DRIFT: the P04:53, P04:144, P06:160 notes | plan in-line notes | 0 |
| the routes board | new: CF-1 .. CF-7, TC-1 .. TC-10, steps 0b, 4, 6 ([routes-new.tsv](artifacts/roadmap-r37/routes-new.tsv)); re-due: V8-138-PIN (hosts), R35-A1-EVAL-LAZY (lane L1, slot 01-08), R36-P1-PRIVATE-IC, R36-C1-HOLE-FUSE, R36-S1-DICT-MEASURE (step 0b), M3X-OPEN-ITEMS (section 4), MC-w28-9.2 (T2 ADR); SHIM-TOSTRING stays due M3 (OW-12) | board | - |

## 13. Limits

1. **Finding 1 is D.** The reader code was read (M: M2X:229-240, :293); `xtask m3-exit` was not run with the 12-01 fuzz record. One run (no VM job needed) confirms it before M3X-FUZZ-PRE says "2,000 CPU-h".
2. The fuzz rate of 31.6 CPU-h per wall hour is from one run with 32 workers (D from M: DL 7000). The crash risk of a 2,000 CPU-h campaign is G.
3. Every size, seat, token number and aim date is G. Every gain is R35's (D from G factors; Mac profiles from before PR #66, M: R35:16). Nothing was built or run.
4. The 12-15 batch has not run. If GR-10 fails, the d8 builds and the slots after it move.
5. The Mac window default (OW-11) rests on owner words given for the M2 window. If the owner strikes it, the M3 exit stays OPEN; this roadmap has no softer form.
6. Row R37-LEVER-READ part (b) widens the use of the GUARD form. The design reads FWD-MAIN's "no new interpreter-speed read form" as not broken, because the form is the old one and the gain is read on no gate cell. A reviewer can read it more strictly; then part (b) is struck and handler levers wait for an owner word.
7. The read root of the M3 exit read (a records branch, no hold) is a new form against the M2 exit. It is fixed in the ticket row before the data. Not every reader flag was checked for it; the M3 lane must dry-run the reader on that branch before the tag.
8. "The pin on x64 with one arm64 try" differs from the route text of V8-138-PIN ("on the 4 hosts").
9. The H23, H16 and H26 bodies and the R36 body were read by the verifier and the critics, not again by the designer. Cites marked "M via V" were read by the verifier only.
10. The H04 high reading (0 / +4) is D from 4 lines of H04; the cap row writer counts again from the design note.
11. The state of oxc PR #28929 is a repo fact of 2026-11-24 (M: the draft). No one read it again (no network in this round).
12. The R36 push waits for a full read of its files (M: M6-ORCH-2792). This PR holds R36, so its push waits for that read too.
13. The 2 critics gave one fix each that do not fit together: "write the slip rule in row R37-ROADMAP" and "take the M3 details out of that row". Decided: the row points to the M3 rows; the slip rule is in M3X-TICKET and in this report.
