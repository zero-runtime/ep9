# R37 review A: the engine side of the outside report (EX1-EX3, MX, E1-E7, P0, P2.1, P2.3, P3.1)

Date 2026-12-13. Reviewer A (architecture, Fable). Read only: no build, no run, no VM job.

- **Input.** the outside report (owner input of 2026-12-13, not in the repo; 176 lines, sha256 prefix `4a18c1092d58b05d`, re-hashed: M). It audited ep9 at `2e20b5e` (2026-11-30). It is data to judge.
- **ep9 now.** `origin/m2/m16` = `ba6461f5` (M: `git rev-parse`). Tags `m0-exit`, `m1-exit`, `m2-exit`, `m17-p0`..`m17-p8` (M: `git tag`).
- **Facts files.** [SE] = the engine state file, [ST] = the toolchain state file, [FX] = the outside facts file (3 scratch files of this round; not in the repo). A cite "[SE] E1.3a" is a row of that file.
- **Short names.** DL n = line n of `docs/decisions-log.md`. Hnn, Pnn, Rnn = the ADR, plan and research files. R35 and R36 were read in their worktrees. `L<n>` = line n of the report.
- **Marks.** M = read at the named line in this run, or in a facts file row that names its line. "M, re-read" = I read the source line again myself. D = derived (the step is given). G = guess.
- **Verdict words.** ADOPT, ADOPT-BEFORE-FREEZE, LATER, ALREADY, STALE, REJECT, CROSS-PROJECT (as in the task).
- **Ratio.** ep9 score / comparator score; above 1.0 = ep9 is faster.

## 0. The answer

```text
 item      verdict          one line
 --------  ---------------  ------------------------------------------------------------------
 EX1       ALREADY          the design is the plan's own; built = T0 in 2 presets; no change
 EX2       CROSS-PROJECT    the Rolldown / Vite / oxc linter part gives 0 on the speed line now;
                            the oxc parser part (lazy function parse, preparse) pays now
 EX3       REJECT           as a priority order: 0 of 7 engine gaps is "act now"
 MX        REJECT           as a priority source: 3 false V8 cells, 3 stale ep9 cells,
                            and the comparator is Chrome V8 with its JIT, not V8 --jitless
 E1        STALE            M2 exited 12-03; Ldar fixed 11-22; alignment on since 11-22
 E2        LATER            measure first (1 counter run); decide at T1 S6
 E3        ALREADY          routed in P13 section 9 (LRN-01/02/03); gated by K-A4P
 E4        LATER            T2 design ADR (M7 start); T1 resume entry at the M5b read
 E5        REJECT           2 false V8 facts; N6 stays; both G7 caps hold
 E6        LATER            a moving nursery only (R35 F14); the 3 premises are false or partly
 E7        LATER            T1 and A3 do not swap return addresses; decide at the T2 design ADR
 P0.1      STALE            64 B alignment applied 11-22; BOLT and symbol order: no evidence
 P0.2      STALE            M2 exited by another path; 1 docs change is real (README, P09)
 P0.3      CROSS-PROJECT    the pin is a policy; send the drafts; order the asks by R35
 P2.1      ALREADY          H38 Accepted, encoders built, S4a merged; it is M5 + A3
 P2.3-IC   LATER            = E2
 P2.3-RX   ALREADY          RX1 step 5 = lane L9 and R35 C11 (+2.41%); RX2 with M5
 P3.1      LATER            = M7 as planned; "day-1 PEA" REJECT; 3 text inputs for the T2 ADR
```

```text
 what the report ranks first              what moves the line today (M: DL 7099; R35 section 1)
 ---------------------------------       ----------------------------------------------------
 x86 T0 layout, SET-16, M2 gate     -->  done: tag m2-exit, TS 1.065 / 1.069 vs node --jitless
 ICs, value form, GC form, deopt    -->  not a named cause of the JetStream gap (0.614)
 (not in the report)                -->  eval compile +19.7%, promise +8.3%, RegExp +7.4%,
                                         JSON +1.3%, 11 workloads with no cause found +13.5%
```

The main result (D from the 18 rows): the report gives ep9 **no engine item to start now**. It gives 1 docs fix (P0.2), 1 text move (E7), 3 inputs for the T2 design ADR (E4, E7), 1 decision row for the M5b read (E4) and 1 counter run (E2). The near-term speed list stays R35 section 9.2.

## 1. Executive summary

### EX1 (L9-12): the dual-mode core is feasible and sound. Verdict: ALREADY

- **Reason.** The claim restates the decided design: one engine, 3 presets, one optimizer, zero-text-relocation units (M: [SE] H5-H7; P13 section 0). No plan row changes.
- **What is built (not design).** The JIT and JITLESS presets exist and both run T0 (M: [SE] H5, B22). "The T1 producer is OFF by default in `ep9` ... until the M5a read row" (M, re-read: DL 7028 item 5). No `ep9_opt` crate exists (M: [SE] X9). So "one optimizing compiler pipeline" is a plan, not code.
- **Evidence since the audit.** Tag `m2-exit` (M: `git tag`). GR-8 on `m17-p7`: line A holds 24 of 24 (M, re-read: DL 7097). test262 53,119 / 53,616 = 99.07% (D: [SE] B10).
- **Corrections to its 3 "failure modes".**
  - jaotc: JEP 410 gives "little use" and upkeep as the reason, not 2 backends (M: [FX] X06). P09 section 7 already says this (M, re-read: "HotSpot removed jaotc (JEP 410): 'little use' and significant upkeep").
  - scriptc does check typed parameters at run time (M: [FX] X10, FALSE).
  - Static Hermes untyped native was faster than V8 Sparkplug on Richards (M: [FX] X11, PARTLY).
  - Crema and Ristretto are experimental, not industrial practice (M: [FX] X04).
- **Risk that the summary leaves out.** Baseline-AOT, optimized-AOT, hybrid and HINTED facts each ship only if their kill rule passes (M, re-read: P09 "v1 (M8) ships"). P09 section 7 records that Static Hermes has no speculative tier after years and that Dart keeps about 276 AOT branches (M, re-read).
- **Cost / gain.** 0 / 0. No gain on the V8 13.8 --jitless line (D: R36 row G1).
- **ADRs, crates.** None.

### EX2 (L14): the toolchain multiplier. Verdict: CROSS-PROJECT

- **Reason.** The claims that carry the "multiplier" are false or have no source (M: [ST] section 0: 49 claims, FALSE 9, UNSUPPORTED 4):
  - no oxc SymbolId or NodeId survives the transformer, the minifier or a Scoping rebuild ([ST] V1-7, M);
  - a `format: 'ep9u'` output with no JS text is not possible under H05 A2/A3 ([ST] V1-6, M/D);
  - a bundle scan cannot prove "no eval, no new Function" ([ST] V4-5, D);
  - a key reorder is visible to `Object.keys` and for-in ([ST] V2-6, D);
  - a dev profile cannot REBASE onto a build chunk ([ST] V5-3, D);
  - The oxc linter returns diagnostics only ([ST] V3-4, M).
- "V8 can structurally never access toolchain facts" is too strong: V8 has explicit compile hints (M: [FX] X12).
- **What holds.** `ep9c` builds from the original sources, so its own units keep hints; the A1h join gate passed at 100.000% on 2026-12-03 (M: [ST] V1-2). A unit shape section fits H08 (D: [ST] V2-7). The closed-world bundle mode is an open product call due at M7 exit (M, re-read: P13:745).
- **Gain on the V8 13.8 --jitless line.** 0 from Rolldown, Vite and the oxc linter: "No lever in this report is for L6 AOT" (M, re-read: R35 section 9.2). The oxc parser items pay now: A1 EVAL-LAZY +8.94% and A2 PREPARSE +3.63% of the list geomean (M, re-read: R35 9.2 rows 1-2; D from G factors, as R35 says).
- **The ep9 part that can start alone.** A1 EVAL-LAZY on ep9's side. L1 lazy compile is already an M4 CORE item (M, re-read: P09 M4 scope). ep9 can re-parse one function with its own wrapper path first (G: the `eval.rs` and `function_ctor.rs` workaround forms exist, [ST] V1-9).
- **The dependency.** oxc: an API to parse one function at a byte range with a saved context; a preparse mode (owner call A-Q3: M, re-read: R35 section 13 item 9); a depth limit as a `ParseOptions` field; the eval options of #11793 ([ST] section 3.2).
- **Plan change.** Put the eval path of L1 at the front of the M4 CORE items; one DL row for owner call A-Q3. Milestone M4, lane "front end".
- **Cost.** A1 is size L in R35 (M). **Risk.** A1 is D from Mac profiles with G inputs; "a prototype run on the VM must confirm them" (M, re-read: R35 section 13 item 7).
- **ADRs, crates.** H04 (lazy compile contract), H01 (Frozen: no oxc type in a pub item, [ST] V1-6); `ep9_frontend`.
- Part II detail (V1-V6) is in reviewer B's scope.

### EX3 (L16-18): "two classes of gaps separate ep9 from frontier engines". Verdict: REJECT (as a priority order)

- **Reason 1: the count.** Of the 7 engine gaps: E1 STALE, E2 LATER, E3 ALREADY, E4 LATER, E5 REJECT, E6 LATER, E7 LATER (this file, section 3). None is "act now".
- **Reason 2: the frame.** "Blocking M2 exit" is false now: M2 exited 2026-12-03 (M: [SE] section 1; tag M).
- **Reason 3: the freeze claim.** "Widen before A1h and A3 freeze" is late or wrong for 4 of 6 ADRs: H01, H05, H08 and the H30 model froze at M1 exit, 2026-11-05 (M: [ST] X-6). Only the H35 container core (A3 gate) and H37 (A4 start) are open (M: [ST] X-6).
- **Reason 4: the real gap is not in it.** JetStream 3.0 (34) is 0.614 / 0.620 against node --jitless (M, re-read: DL 7099). Its groups: code load +19.7%, 11 workloads with no cause +13.5%, promise +8.3%, RegExp +7.4%, JSON +1.3% (M, re-read: R35 section 1; D bounds). E1-E7 name none of: eval compile, the promise job path, the RegExp engine, JSON.
- **Plan change.** The roadmap takes R35 9.2 as the near-term speed list. The E items enter only as the later inputs named in section 3.
- **ADRs, crates.** None.

## 2. The frontier matrix (L37-46). Verdict: REJECT as a priority source

| Row | Other-engine cells | ep9 cell | Use for the roadmap |
|---|---|---|---|
| Toolchain boundary | TRUE, with the compile-hint exception ([FX] X12, X15) | STALE: the A1 code cache merged 12-10, not wired ([ST] X-12). The "direct in-memory lowering" target is FALSE ([ST] V1-6) | reviewer B |
| Interpreter | TRUE: the vector is 1 load from a frame slot, not a machine register; the IC slot is a 2nd load ([FX] X18) | STALE / UNSUPPORTED: 3 loads at ring sites; "5 free GPRs" has no source ([SE] X3, X4) | none (E1) |
| ICs | JSC PARTLY: Baseline and DFG use data-only Handler ICs since 2024 ([FX] X22). D: JSC moved toward ep9's form | PARTLY ([SE] X7) | E2 counter run |
| Tiers | V8 PARTLY: at 13.8 the top tier is the Turbofan front end + Turboshaft back end ([FX] X24) | PARTLY: `ep9_baseline` exists, `ep9_opt` does not ([SE] X9) | E4 inputs |
| Hybrid re-tier | TRUE ([FX] X29, X30) | PARTLY: H33 says "T1 instrumented"; 1,000 is "(est.)" ([SE] X11) | E3 (routed) |
| Value and memory | **2 FALSE**: V8 has no unboxed double fields; node has no pointer compression ([FX] X31b, X31c) | PARTLY ([SE] X12) | none (E5) |
| GC | TRUE ([FX] X34-X36) | PARTLY: nothing moves today, so pinning moves nothing ([SE] X14) | E6 trigger |
| Deopt and CFI | PARTLY / FALSE: V8 and SpiderMonkey patch code after the call; no post-call flag check ([FX] X37a, X37b) | TRUE-NOW ([SE] X15) | E7 input |

- **Why REJECT as a priority source (D).** The matrix compares ep9 with Chrome V8 and its JIT tiers. ep9's gate comparator is node --jitless, and the new target is V8 13.8 --jitless, which turns off turbofan, sparkplug and maglev (M: R35 section 2, `flag-definitions.h:848-854`). So the rows "Tiers" and "Hybrid" are off in the comparator, and the rows "Value" and "Deopt" rest on false V8 cells. No row holds a place where ep9 loses now (built-ins, eval compile, promise, RegExp).
- Small correction to [FX] X24: "Sparkplug+" is a V8 name on main (`V8_ENABLE_SPARKPLUG_PLUS`, M this run: v8@932ddd7ca4 `src/flags/flag-definitions.h:3353-3356`); it has 0 hits at 13.8.258.54 (M this run). P13:838 cites the main commit. No verdict moves.

## 3. Part I gaps

### E1 (L50-55): the T0 ceiling and the layout lottery. Verdict: STALE

| Part | Now | Cite |
|---|---|---|
| E1.1 register starvation, 4 loads | STALE. Ring sites have 3 loads (NL-1). NL-2 (a 1-load frame slot) reads KILL; "the T0 gain bound x1.018-x1.032 on TS was never measured". T1 loads the IC base 1 time per entry into x27 / r14, then each IC is 1 load | M, re-read: DL 7059; H38:51 |
| the size of that gap | the named load is 34.32% of TS cycles, but its gap over node is +0.380 G = 1.8% of ep9 cycles | M, re-read: H39 C3 |
| "5 vs 18 GPRs" | UNSUPPORTED; a net count against a gross count | [SE] E1.1a |
| E1.2 one generic Wide match | PARTLY. The hot prefixed ops have their own scaled body. What is left is R35 F8 SCALED-HANDLERS: +0.20%, rank 32 | [SE] E1.2a; M, re-read: R35 9.2 row 32 |
| E1.3 152 M dead Ldar | FALSE since 2026-11-22: 261,755,534 -> 63,057,159 Ldar dispatches, 31 dead left | [SE] E1.3a (DL 6110) |
| E1.4 layout lottery | STALE. `-align-all-functions=6` on both x86-64 targets since 11-22. R-TS 1.0027 / 1.0086 at GR-8 (the bound is 1.03) | M, re-read: `.cargo/config.toml:13-17`; H15:39; DL 7097 |

- **Speed now.** v8-v7 1.170 / 1.192 and TS 1.065 / 1.069 against node --jitless; Octane-7 1.967 / 2.005 against QuickJS (M, re-read: DL 7099). Note: the task text says "Octane-7 1.17x"; DL 7099 gives 1.170 for v8-v7, and Octane-7 only against QuickJS (R36 "Checks" has the same correction).
- **Cost / gain.** 0 / nothing left to take here.
- **Risk of an ADOPT.** It opens the T0 speed loop again. FWD-MAIN closed it: "No car 4 and no new interpreter-speed read form" (M, re-read: DL 7028).
- **R35 / R36.** No conflict. R35 ranks the 2 interpreter items left (F7 STAR-LOOKAHEAD +0.41%, rank 13; F8 +0.20%, rank 32) below the built-in levers.
- **ADRs, crates.** None. H14, H15, H24 do not change.

### E2 (L57-60): fixed-enum ICs, accessors, the megamorphic cache. Verdict: LATER (measure first)

| Part | Sub-verdict | Fact | Cite |
|---|---|---|---|
| "not CacheIR-like" | ALREADY | `ops_of` gives an op list per case, with CallGetter and CallSetter; only tests call it. T0 keeps fixed handlers by design. R36 G9: a list interpreter adds 1 dispatch per op on the hottest path | [SE] E2b; R36 row G9 |
| accessors and dict-protos off the fast handler | LATER | TRUE: the hit is in the cold body, with no lookup and no chain walk. No profile names accessors as a cause: R34 section 4 has no such row, R35 9.2 has no such lever | M, re-read: `ic.rs:1732-1797`, `:1612-1630`; R34 section 4; R35 9.2; [SE] E2e |
| the cache is emptied at every GC | LATER | TRUE: "every GC ... flush ... every entry empty". Cost on TS: 29.09 M of 29.16 M megamorphic loads hit = 99.76%, so the refill is at most 0.24% of those loads (D). The probe block is 2.611% of TS cycles | M, re-read: `stub_cache.rs:17`, `:28`, `:125-131`; H39 C4 |
| no set cache | ALREADY in substance | the one cache has Load, Store and Define keys and holds ADD (transition) cases | M, re-read: `stub_cache.rs:31-36` |

- **The rule already has room.** H16-Q3 reads "at least at every major GC" since 2026-10-27 (M, re-read: H16:281). So a cache kept across a minor GC is a tuning fill, not a contract change.
- **Why SpiderMonkey's form does not carry as is (D).** SpiderMonkey drops its cache at a major GC only, because its Shapes are tenured ([FX] X40). In ep9 a young shape can die in a minor GC (D: sticky mark bits, P03 S1 row), and "a ShapeId or an atom address that a dead cell leaves free can never match an old entry" is the reason for the flush (M, re-read: `stub_cache.rs:43-45`). A keep rule needs a liveness test per entry.
- **Change.** One counter run on the JetStream list and the TS workload, with the `ic-stats` feature that exists (M, re-read: `stub_cache.rs:126-127`): (1) cold-body hits per kind (GETTER, SETTER, PROTO_DICT_LOAD); (2) stub-cache misses in the first probes after each GC; (3) R36 S1, the SLOW hits on dictionary receivers. Decide at T1 stage S6 (T1b inline ICs, M: H38:161), because S6 fixes which cases are in line.
- **Cost.** 1-2 agent-days + 1 VM job for the count (G). A fix is 3-6 agent-days per part (G).
- **Gain.** Not known (G). On TS the flush part is bound by 0.24% of a 2.6% block (D). It can be larger on a workload with many minor GCs and megamorphic sites (G).
- **Risk.** A wrong keep rule gives a hit on a freed ShapeId: a wrong field read (D).
- **R35 / R36.** No conflict. It joins R36 S1 in one run. R35 E8 PRIVATE-NAME-IC (+1.20%) is the IC item with evidence; the report does not name it.
- **ADRs, crates.** H16 fill rows; `ep9_vm` (`ic.rs`, `stub_cache.rs`).

### E3 (L62-65): the hybrid re-tier cliff. Verdict: ALREADY (routed; the hybrid part is gated)

- **The cite is false, the risk is real.** The +11% is with R2R off ([FX] X41; [SE] E3c). The risk stands on .NET's 2 written reasons. R19 lesson 1 has it right (M, re-read: R19:45).
- **It is in the plan.** P13 section 9 holds all 3 as open rows with a due point (M, re-read, dated 2026-11-19):
  - P13:750 (LRN-02): a startup delay before call counting ("the .NET form: 100 ms, re-armed"), a cap or drop rule for the compile queue, load-scaled thresholds; "measure in FV2 SHORT-RUN, data A4";
  - P13:751 (LRN-01): a JIT-mode give-up rule, "Dart 12 and 16 as starting values", code M7;
  - P13:751 (LRN-03): "measure the time aot-opt functions spend in instrumented T1 and the extra T1 compiles per re-tier; fallback: re-tier through aot-baseline, or T2 with probes".
- **Correction to [SE] E3f.** It says only LRN-04 and LRN-06 entered the plan. LRN-01, -02 and -03 are plan text in P13:750-751. They are not built.
- **"16 exits -> PIN"** is the jitless and AOT rule (M, re-read: P04:266), not a hybrid trigger ([SE] E3b).
- **The gate catches the cliff.** Hybrid ships only if K-A4P passes, and K-A4P checks the FV2 numbers (M: P05:135, :350).
- **What lowers the risk in ep9 (D).** T1 is a template compile at 4.2 ns per bytecode (M, re-read: P04:53), so the extra compiles are cheap. T1 v1 compiles on the isolate's own thread (M, re-read: H38:54). The "unthrottled background re-tiering" of L65 does not exist: no T2 exists. The "3-4x" of L64 has no source ([SE] E3d).
- **Change.** None in the contracts. One small add: the M5a read row also records the time to T1 and the T1 compile share on SHORT-RUN, so LRN-02 has a T1 data point before A4. Cost 1 agent-day (G).
- **ADRs, crates.** The H33 hybrid part (K-A4P), H32-Q3, P13 section 9. No crate now.

### E4 (L67-71): one mid tier; PEA, async frames, built-in lowering. Verdict: LATER

All 3 parts are TRUE-NOW as plan items ([SE] E4b, E4d, E4e). None moves the V8 13.8 --jitless line: maglev and turbofan are off there (M: R35 section 2).

| Part | Verdict | Evidence | Change |
|---|---|---|---|
| PEA and `materialize` | LATER (v1.x or M9); "day 1" REJECT | The room exists: `materialize` is the next append of the value-location list, with a gated payload (M, re-read: H29 Freeze table; P13:393, :611 F10). P09 puts escape analysis in the optional M9 (M, re-read). Precedent: V8 13.8 has `maglev_escape_analysis` true (M this run: `flag-definitions.h:1432`); the flag has 0 hits at tags 11.7.1 and 12.4.1 and is there at 12.9.1, while 12.4.1 has `DEFINE_BOOL(maglev, ENABLE_MAGLEV_BY_DEFAULT` (M this run: `git grep` at the 3 tags). So that tier shipped first and got escape analysis later (D). "Massive nursery pressure" has no measure ([SE] E4c) | A decision row in the T2 design ADR: no escape analysis in T2 v1; the tag and payload fill when it lands |
| native async and generator frames | LATER; decide at the M5b gate read | The refusal is real (M, re-read: `native.rs:670-673`). A native resume entry is "a fill of that part, before the A4 gates" (M, re-read: P13:842 note (8)). On the jitless line the lever is in T0 and the built-ins: doxbee-promise 0.159, doxbee-async 0.420; R35 B1-B8 (M, re-read: R35 section 4, 9.2). The M5 gates (Octane-7, the TS workload) are ES5-style kernels (D). The M7 gate 3 reads the JetStream M7 list, where the async workloads count (D: P09 M7 exit 3) | A plan row: "T1 resume entry", decided at the M5b read from one measure: the share of time in resumable functions under `--force-tier=baseline` on the doxbee pair and one server workload. The T1 frame form helps: at each instruction boundary every register is in its frame slot (M, re-read: H38:49), so a resume entry needs no value map (D) |
| built-in calls cross the H20 ABI | LATER; a rule row in the T2 design ADR | No plan rule for T2 built-in lowering: 0 hits in P04, P05, H20, H30 for an inlined built-in (M this run for the grep; G for other files). V8 does it in `JSCallReducer` ([FX] X47). Maglev does it too: `maglev-graph-builder.h:2133-2176` lists ArrayForEach, ArrayMap, ArrayPrototypePush, StringPrototypeCharCodeAt, and `maglev-graph-builder.cc` has 65 `TryReduce` functions (M this run, at 13.8.258.54) | A rule row: an append-only built-in lowering list; each entry has a fuse (H31) or a shape check; the first list comes from a call-target census on the M7 list |

- **Cost.** Text: 1 agent-day (G). Code: inside the M7 size of 120-200 PM (M: P09 2.1).
- **Gain.** On the M7 gates (Octane-7 >= 10x QuickJS, the JetStream M7 list): not measured (G). On the jitless line: 0 (D).
- **Risk of "day-1 PEA".** M7 already holds deopt, OSR and watchpoints: "ep9 must also build deopt, OSR and watchpoints" (M, re-read: P09 section 7).
- **R35 / R36.** No conflict. R36 has a "T2 inputs" note for the same ADR (storage form, IR levels, the generic-op effect rule). These 3 rows join it.
- **ADRs, crates.** The T2 design ADR (new, M7 start); H29 (append lists, the A4-built part); H38 note (8); later `ep9_opt`, `ep9_baseline`.

### E5 (L73-76): 8-byte slots, no field unboxing. Verdict: REJECT

- **False premises.** V8 deleted double field unboxing on 2021-02-11 ([FX] X31b). node's default build has no pointer compression and no sandbox, so the node --jitless comparator uses 8-byte fields, as ep9 does ([FX] X31c; M, re-read: R35 section 2 "So node `--jitless` uses 8-byte tagged fields, as ep9 does").
- **ep9 already stores a double unboxed.** A NaN-boxed Value holds the f64 bits plus an offset, with no heap box ([SE] E5d).
- **The decided rule holds.** N6: "V8-style pointer compression | G7 caps the cost instead" (M, re-read: P02:39). Both caps hold at GR-8: max 0.7486 and 0.7461 against 1.2; 1.2253 and 1.2299 against 1.8 (M, re-read: DL 7097).
- **Watch (not a change).** R35's pick for the 13.8 pin is a d8 build with pointer compression on and the sandbox on (M, re-read: R35 section 11). Then the memory compare is the 1.8 cap line, which holds. For speed, compression is a cost for V8, not for ep9 (D; G for the size); R35 section 8: "Not levers for a node comparator: ... pointer compression" (M, re-read).
- **Trigger to open it.** A failed G7 cap; then S3 moves into M5 (M, re-read: P09 M8 scope), not compression.
- **Raw i32 / f64 fields.** T2 keeps unboxed values "in machine registers or native spill slots" (M, re-read: P03 VM-stack rule). A slot load of a double costs the offset subtract (D). The "SIMD gains" have no source (G).
- **Cost of an ADOPT.** H06, H08 and H17 are Frozen; a new slot form changes every tier, the GC and the ICs (G: above 20 PM).
- **R35 / R36.** Same as R36 G4 (ALREADY) and R35 section 8.

### E6 (L78-81): CSS non-determinism and pinning. Verdict: LATER (a moving nursery only)

| Claim | Verdict | Fact | Cite |
|---|---|---|---|
| the 88 B root changed budgets "relative to ARM64" | STALE / PARTLY | one event, arm S against arm MH on one x64 host; on arm64 "CLASS NOT SEEN". It was a merge-clause reading. SET-16 passed that clause, and M2 exited by another path | [SE] E6b, P7 |
| after S3 a false pointer pins a whole 256 KiB block | FALSE | S3 skips pinned objects, at object level; only a BYTES cell pins its block | M, re-read: P03 S3 row |
| no stack maps rules out a copying nursery for good | FALSE | Mono's collector and V8 13.8 (`scavenger_conservative_object_pinning`) copy with CSS and pin ([FX] X50). ep9: "Moving nursery (not planned). If one is ever added, JIT and AOT frames switch to precise maps. The maps come from the H29 deopt metadata" | M, re-read: P03:57; H29 "Depended on by: H10" |
| barrier elision E1-E3 only | ALREADY | a v1 rule; an input for T2 | M, re-read: P04:151 |

- **The one real item.** R35 F14 COPYING-NURSERY: +0.72%, size L, "large and risky" (M, re-read: R35 9.2 row 6, section 8). R36 G15: NOT-NOW; it reopens H10 and H11 (M: R36 row G15).
- **Trigger.** After F5 GC-PHASE-STATS, the cheap heap levers (F1, F2, F3, F6: +0.22% to +0.26% each, M: R35 9.2) and S2b: read the GC share again on the doxbee pair and splay. It is 10.0%, 8.4% and 8.2% of wall now (M, re-read: R35 section 8). Open an ADR only if the share stays near these values (est.).
- **Cost / gain / risk.** L / +0.72% of the list geomean (D from G factors) / objects that move under live Rust pointers: "In Rust that is the worst soundness risk" (M, re-read: P03 section 1 table).
- **R35 conflict.** The report says a copying nursery is not possible. R35 lists it as lever F14. R35 is right on the facts ([FX] X50).
- **ADRs, crates.** H10, H11 (Frozen) only if the trigger fires; `ep9_heap`.

### E7 (L83-85): lazy deopt against shadow stacks; no pointer-table sandbox. Verdict: LATER (1 text move now)

- **True facts.** The H29 Contract part, Frozen 2026-11-05, says "Lazy deopt by return-address swap only" (M, re-read: H29 Decision). The build refuses a shadow-stack opt-in "until the H29 A4 part proves a lazy-deopt form for native return addresses" (M, re-read: `crates/ep9_unit/build.rs:58-67`). The mechanism sits in the part "A4-built (gated)", and its item (2) names "hardware shadow stacks" (M, re-read: H29 Freeze table). Route MC-w28-9.2: "the lazy-deopt form under shadow stacks, A4" (M, re-read: P13:838).
- **The timing in the report is wrong (D).** T1 and A3 code do not swap return addresses:
  - "No `ret` without a call. Form T leaves by jumps only, so a shadow stack stays whole" (M, re-read: `docs/plan/notes/t1-s4-design.md:166`);
  - T1 has "the after-call check" (M, re-read: H38:160), and "A lazy deopt at a return uses H29 records and a check, not a text patch" (M, re-read: P13:838);
  - T1 needs no frame rebuild (M, re-read: H38:188).
  So nothing "bakes return-address mutation into T1 / A3". The swap is first needed by T2 (M7: "eager + lazy deopt", M: P09 M7 scope) and by A4.
- **The cure in the report is not what V8 and SpiderMonkey do.** Both patch code after the call; neither uses a flag check ([FX] X37a, X37b). A code patch does not fit ep9: unit text is RX and "a deopt can patch no code" (M, re-read: H29 Context).
- **The forms that fit ep9 (D).**
  1. A check after each call in optimized code, on an RW word of the code object. Cost: 1 load + 1 branch per call return. Then an InvalidatingFuse is no longer "Zero" on that path (M, re-read: H31:29).
  2. JIT code patches (it is writable); unit text uses form 1.
  3. Keep the swap and stay off shadow-stack hosts.
- **Demand.** No OS forces shadow stacks; the risk is an embedder whose host process is CET-compatible ([FX] X51, D).
- **Change now (text only).** Move the due point of route MC-w28-9.2 from "A4" to "the T2 design ADR, before the first T2 lazy-deopt code (M7 start)". Add one measure row: the cost of the after-call check on call-heavy kernels. If form 1 or 2 wins, H29 takes 1 rewrite row (G8 +1) and H31:29 changes with it, before any A4 unit exists (D).
- **Cost.** 0.5 agent-day for the text (G). The measure: inside the T2 design work (G).
- **Gain.** Safety and host reach. Speed: 0, or a small loss with form 1.
- **Risk of leaving it at the A4 gates (M8 exit).** T2 JIT code is built on the swap in M7 and then reworked (D).
- **The sandbox part (L85).** D6 is decided: "None in v1 ... only an owner request re-opens it" (M, re-read: P11 D6). node's default build has no sandbox either ([FX] X31c). Verdict for v1: REJECT; S4 stays optional.
- **R35 / R36.** R36 G13 / G14: lazy deopt is "a gated part that is not proven". Same reading.
- **ADRs, crates.** H29 (Contract word, A4-built part), H31:29, P13 routes; `ep9_unit/build.rs` when a form is proven.

## 4. Roadmap rows

### P0.1 (L154): pin the x86-64 T0 code layout. Verdict: STALE

- 64 B function alignment is on since 2026-11-22 (M, re-read: H15:39; `.cargo/config.toml:13-17`). The exit line "< 1% layout spread across builds" is not an ep9 gate; ep9 reads t(jit)/t(jitless) <= 1.03 (M, re-read: P09 M2 exit 10), and R-TS is 1.0027 / 1.0086 (M: DL 7097).
- BOLT and symbol order: REJECT now. Neither V8 nor JSC uses llvm-bolt ([FX] X48). R22 calls layout an unproven hypothesis ([SE] E1.4b). T1 code is laid out by `ep9_masm`: 16 bytes per function, measured at S6 (M, re-read: H38:189).
- Cost 0. ADRs: none.

### P0.2 (L155): land SET-16 and close M2. Verdict: STALE, with 1 docs ADOPT

- M2 exited 2026-12-03 by the RD-1..RD-12 path and car 1, not by SET-15 or SET-16 (M: [SE] section 1). The T1 lock ended 2026-12-04 (M, re-read: DL 7023). The main line is M3 + M4 + M5 (M, re-read: DL 7028).
- "Stop sub-1% Rust T0 tweaks": ALREADY for the interpreter (DL 7028). It must not stop the R35 built-in levers, which are +0.2% to +0.5% each and are the path that took JetStream from 0.500 to 0.614 (M, re-read: DL 7099; R35 9.2).
- **The real item (ADOPT, docs, now).** The engine looks stuck because the records say so: README.md:5 reads "Status: milestone M0 (contracts, spikes, skeleton)" (M, re-read); P09:4 still opens with "M2 stays the hard gate"; P09 has 1 hit for `m2-exit`, and it is the tool name `cargo xtask m2-exit --line-r`, not an exit record (M this run). Change: the README status line, an as-built M2 exit note in P09 2.2, and the lane picture of P09 section 1 as it is after FWD-MAIN. Cost 0.5-1 agent-day (G). This is the direct answer to "why are we still stuck in M2".

### P0.3 (L156): unpin oxc. Verdict: CROSS-PROJECT

- **False parts.** The pin is `=0.160.0`, not `=0.158.0` ([ST] V1-4). The "eval-context hooks" are not a patch; #11793 is an open issue with no PR ([ST] V1-9). #28929 as written (a fixed, private `MAX_NESTING_DEPTH = 256`) does not let ep9 drop patch 0002: ep9 takes 20,000 AST levels ([ST] V1-8).
- **"Track oxc HEAD": REJECT.** The exact pin is policy D1 = E, and each bump moves measured values ([ST] V1-10). The 14-day bump route stays.
- **"In-memory AST sharing": REJECT.** H01 is Frozen and no pub item names an oxc type ([ST] V1-6).
- **The ep9 part that can start alone.** The drafts exist in `docs/upstream/` (M this run: `oxc-depth-limit.md`, `oxc-eval-parse-options.md`, `oxc-function-constructor.md`, `oxc-parser-recursion-check.md` and 3 more). The owner sends them (D12: M, re-read: P11).
- **The dependency, in the order of speed value (D from R35).** (1) parse one function at a byte range with a saved context, for lazy compile (A1, +8.94%); (2) a preparse mode (A2, +3.63%; owner call A-Q3); (3) a depth limit as a `ParseOptions` field; (4) the eval options; (5) the `Function()` API.
- **Gain of P0.3 as written.** About 0 on speed: the oxc parse is 4.9% of an eval compile and bytecode generation is 65.3% (M, re-read: R34 section 4 row 1).
- **ADRs, crates.** H01 (unchanged), `third_party/patches/oxc`, `ep9_frontend`.

### P2.1 (L160): ship T1 and baseline-AOT on native encoders. Verdict: ALREADY (in progress)

- Own encoders are built: `enc::a64` and `enc::x64` in `ep9_masm`, 2026-12-01 (M, re-read: H38 Change log). `ep9_masm` has no dynasm dependency (M this run: grep of `crates/ep9_masm/Cargo.toml`; only `spikes/spike-c` has it). P04:144 still says "`ep9_masm` on dynasmrt 5.1.0" (M this run): docs drift.
- H38 is Accepted (2026-12-09); S4a merged in PR #71 (M, re-read: DL 7100); S4b is next (H38:158). The exit numbers of the row are the plan's own: M5b Octane-7 >= 3.5x QuickJS; A3 FV1 >= 1.6x node --jitless (M, re-read: P09 M5 exit 1; A3 row).
- "Evaluate M5c generated T0 handlers": M5c stays the K-A3 fallback by rule (M: P04:329-331). Its 2 named gains are small now: NL-2 reads KILL (DL 7059); F8 is +0.20% (R35).
- **Roadmap input.** FV1, K-A3 and JITLESS-SET name "node --jitless". With the 13.8 target they need the new pin first (R35 G10 COMPARATOR-PIN: "Do it first", M: R35 9.2 row 82).
- **Gain.** T1 is "the only path to the M5 line" (M, re-read: DL 7028). A3 is the one planned item that can lift the jitless line above T0 for code that is not eval code (D).

### P2.3 (L162): IC fast paths, RX1 and RX2

- **P2.3-IC. Verdict: LATER.** Same as E2: one counter run, then a decision at T1 S6.
- **P2.3-RX. Verdict: ALREADY.** RX is lane L9 since FWD-MAIN (M, re-read: DL 7028 item 4). RX1 steps 3 and 4 are built; step 5 is pending ([SE] B15). R35 C11 RX1-STEP5 is rank 3, +2.41% (M, re-read). The exit lines of the row are the plan's own: RX1 gate >= 0.8x node --jitless in the jitless build (M: P09 M5 exit 4); RX2 <= 2x V8 JIT time on 6 patterns (M: P04:92).

### P3.1 (L163): CFG-SSA T2 with day-1 PEA, async and built-in lowering. Verdict: LATER (= M7 as planned)

- The frame of the row is the plan: T2 is M7; its exit lines (Octane-7 >= 10x, aim 14x; TS <= 0.6 s) are P09 M7 exit 1-2 (M, re-read).
- The 3 additions are judged in E4: "day-1 PEA" REJECT; the T1 resume entry at the M5b read; the built-in lowering list as a rule row of the T2 design ADR.
- "RUNTIME > PROFILED > TOOLCHAIN" is not ep9's lattice: it is RUNTIME > PROFILED > HINTED (M, re-read: P13:446). A fact from an outside tool is HINTED at most ([ST] V3-5).

## 5. Inputs for the roadmap redesign

1. **Record the M2 exit where a reader looks** (README.md:5, P09:4 and the M2 block, the lane picture). Name the main line M3 + M4 + M5 (DL 7028).
2. **The near-term speed list is R35 9.2, in its order**: G10 comparator pin first; A1 EVAL-LAZY (the eval path of L1, at the front of the M4 CORE items); C11 RX1 step 5; A2 PREPARSE after owner call A-Q3; E8 private-name IC; then the S and S-M levers (B1, B2, E1 = R36 C1, C1, D1).
3. **Profile before any IC or GC architecture change.** 11 workloads with no cause hold a +13.5% bound. Add the E2 counters and R36 S1 to that run.
4. **T1 -> M5a -> M5b -> A3 stays as planned.** Re-state FV1, K-A3 and JITLESS-SET on the 13.8 pin.
5. **One decision row at the M5b read:** a T1 resume entry for generators and async functions, from a measure.
6. **The T2 design ADR (M7 start) takes 4 inputs:** the lazy-deopt form under shadow stacks (route MC-w28-9.2 moved from A4); "no escape analysis in T2 v1"; the built-in lowering list; the R36 "T2 inputs" note.
7. **Hybrid:** LRN-01, -02, -03 stay as routed (P13:750-751). Add a T1 SHORT-RUN data point at the M5a read.
8. **No change, with a named trigger:** N6 and the 8-byte slot (a failed G7 cap); the sticky-mark nursery (GC share after F1-F6 and S2b); the megamorphic flush (the counter run); D6 (an owner request).
9. **oxc asks in the order of speed value:** the function re-parse API, the preparse mode, then the depth option, the eval options, `Function()`. The pin stays exact, with the 14-day bump.
10. **Do not take:** P0.1 and P0.2 as work items; BOLT; in-memory AST sharing; "day-1 PEA"; a copy of the matrix as a gap list.

## 6. R35 and R36 against the report

| Topic | The report | R35 / R36 | Who is right |
|---|---|---|---|
| Where the gap is | ICs, value form, GC form, the T0 ceiling | code load, promise, RegExp, JSON, 11 with no cause (R35 section 1) | R35 (measured ratios; D bounds) |
| Copying nursery | not possible with CSS | lever F14, +0.72%, risky | R35 ([FX] X50) |
| Per-scale Wide handlers | a "hard ceiling", +0.59 G | F8, +0.20%, rank 32 | R35 (newer data; [SE] E1.2b) |
| 1-load feedback vector | a ceiling | NL-2 KILL; V8 needs 2 loads to the key (R31 T-4) | DL 7059 |
| Pointer compression | a gap against "Node 24+" | not a lever for a node comparator; the d8 pin has it on | R35; watch the 1.8 cap |
| IC gaps | accessors, mega flush, set cache | private names (E8 / P1), the fuse scope (C1), dictionary SLOW count (S1) | R35 / R36 have evidence; the report's 3 have none |
| Tiers and modes | re-order and add to T2 | no gain on the jitless line (R36 G1, G11 NOT-NOW) | same reading as this review |

No verdict of this review conflicts with R35 or R36.

## 7. Corrections to the facts files (found on re-read; no verdict depends on a wrong row)

- [SE] E3f and its key finding: LRN-01, -02 and -03 are plan text in P13:750-751 (dated 2026-11-19). They are "not built", not "not in the plan".
- [FX] X24: "Sparkplug+" is a V8 name on main (a build flag); it is absent at 13.8.258.54.
- The task text: "Octane-7 1.17x" is the v8-v7 cell of DL 7099; Octane-7 is read against QuickJS (1.967 / 2.005).
- [SE] section 1 says P09 has no `m2-exit` hit; it has 1, the tool name in M2 exit item 10. The point stands: no exit record.

## 8. Checks and limits

- **Re-read at the source in this run (ep9 at ba6461f5):** DL 7023, 7028, 7059, 7060, 7097, 7099, 7100, 7102; P09 (all 414 lines); P13 sections 9 and 11A (:740-762, :824-842); P11 D2-D21; P04:50-60, :108-136, :144-153, :262-268; P03 (root table, S rows, :57); P02:39; H29 (Status, Decision, Rules, Freeze table); H33 (Decision, questions); H38 rows D1-D6, S4a-S7, Q5-Q8; H39 C1-C4; H15:39; H31:24-29; H16:134, :281; `crates/ep9_unit/build.rs:36-72`; `crates/ep9_vm/src/native.rs:660-682`; `crates/ep9_vm/src/stub_cache.rs:1-60`, `:115-135`; `crates/ep9_vm/src/ic.rs:1612-1632` and the GETTER lines; `.cargo/config.toml`; `docs/plan/notes/t1-s4-design.md:104-114`, `:160-168`; R19:40-52, :150-164; R34 summary and section 4; README.md:1-8; R35 sections 1, 2, 3, 4, 7, 8, 9, 11, 13; R36 (all).
- **Re-read in the V8 clone (read only, git objects):** `flag-definitions.h` at 13.8.258.54 (:572, :1432), at tags 11.7.1, 12.4.1, 12.9.1 and at main 932ddd7ca4 (:3353-3356); `src/maglev/maglev-graph-builder.h:2133-2176` and the `TryReduce` count at 13.8.258.54.
- **Taken from the facts files without a second read:** every [SE], [ST] and [FX] row cited by its id; DL 6110, 6820, 6932, 6938, 6950, 6976.
- **Not in the repo:** the GR-9 read (line A 24 of 24, R-TS 1.016) is from the task text; the repo has GR9-PREREG only (M: DL 7102).
- **Limits.** Every cost is G. Every gain is D from G factors or G; nothing was built or run. The R34 cause shares are at ratio 0.500; no cause table exists at 0.614 (R36 open question 2). "No plan rule for T2 built-in lowering" rests on one grep of 4 files. The escape-analysis precedent is read from flag lines at 3 tags, not from release notes.
