# R36 review B: guide items G1, G2, G13 to G21

- Role: architecture reviewer B (Fable). Read only, except this file. Date 2026-12-13.
- Input: `guide.md` (307 lines, sha256 7ab201de9c9d717c...). Its author had no access to ep9 (guide.md:3). It is data to judge.
- Also read in full: `map-core.md`, `map-exec.md`, `map-gc.md`, `facts.md` (this folder).
- ep9 ref: `origin/m2/m16` = ba6461f5. Every ep9 cite is `<path>:<line>` at that ref.
- Engines: v8@13.8.258.54 (c6ef3038bf), webkit@f30433b25dd.
- Marks: **M** = I read it in the named line or file in this session (a cite of a map or of `facts.md` means I read it there, not at the source). **D** = derived (the way is given). **G** = guess.
- Short names: P02..P13 = `docs/plan/NN-*.md`; Hnn = `docs/adr/Hnn-*.md`; Rnn = `docs/research/NN-*.md`; DL = `docs/decisions-log.md`; TSC = `docs/plan/notes/t1-s2b-contract.md`.
- Verdict words: ALREADY, EP9-BETTER, ADOPT, ADAPT, REJECT, NOT-NOW.

## 0. Result

```text
 item  guide point                              verdict      change to ep9
 ----  ---------------------------------------  -----------  ------------------------------------
 G1    thesis: one engine, AOT + JIT + hybrid   ALREADY      none
 G2    state-of-the-art table                   ALREADY      none (2 lessons do not apply)
 G13   modes matrix, hotness, entry swap        ALREADY      none (slot form: EP9-BETTER)
 G14   deopt rules 1-3                          ALREADY      none (entry rule, OSR: EP9-BETTER)
 G15   nursery + inline bump allocation         ALREADY      none; moving nursery NOT-NOW; note F1
 G16   Immix mature space                       ALREADY      none; evacuation = S3 (M8); note F2
 G17   card table, unconditional                EP9-BETTER   none (do not adopt)
 G18   conservative stack scan + pinning        ALREADY      none
 G19   5 spec traps                             ALREADY      none; note F3 for T2
 G20   roadmap months 1-9                       REJECT       none (false premise)
 G21   reading list                             ALREADY      none (5 of 8 in the record)

 ADOPT 0   ADAPT 0   ALREADY 9   EP9-BETTER 1   REJECT 1   (NOT-NOW parts: in G15, G16, G21)
```

No item in this set gives ep9 a new design change. The reason is the same in each: the record already has the point, with a measure or a gate.

Where the speed gap is, against what this set of guide items acts on:

```text
 JetStream 3.0 log gap, by cause (R34:108-115, M)     guide items of set B that act on it
 -------------------------------------------------    ------------------------------------------------
 code load / eval compile        28.6%                none: ep9c never compiles eval code (P05:302, M)
 RegExp (4 workloads)            20.1%                none
 UniPoker (regex + shift)         4.7%                none
 Promise jobs                    15.0%                G15 nursery: at most the GC part (see G15)
 JSON                             8.5%                none
 ai-astar (indexOf)               6.7%                none
 private fields                   2.2%                none
 12 workloads, no profile        18.9%                not known
```

D: the guide is about tiers, modes and heap form. The gap to V8 `--jitless` is in the eval compile, RegExp, promise jobs and Rust built-ins (R34:36-37, M). V8 13.8 `--jitless` turns off turbofan, sparkplug and maglev (v8@13.8.258.54 src/flags/flag-definitions.h:848-854, M). So the tier and mode items (G1, G2, G13, G14) do not move the V8 13.8 `--jitless` line.

---

## G1. Thesis and the value of hybrid (guide.md:7-19): ALREADY

- **Same design.** ep9 is one engine with 3 presets and one optimizer. Mode branches are in 3 places only: fact pick, guard creation, finalizer (P13:14, :27-44, M).
- **JIT off, 2 ways.** A build without `jit` cannot run the jit preset; that is an error, not a silent downgrade (P13:74 M-R2, :78 M-R6; `crates/ep9_vm/src/exec.rs:73-75`, M). A JIT build can also run the jitless preset (P13:75 M-R3; `crates/ep9_vm/src/exec.rs:8`, M). The guide has only the build flag (facts.md:51, M).
- **ep9 is more careful on the claim.** The JIT owns peak speed; AOT pays in 4 places; no general "AOT beats V8" claim (P05:4-5; P11:106 D15, M). Hybrid ships only if K-A4P passes (P09:198, M).
- **ep9 differs on "feedback keeps flowing in AOT code".** Only baseline-AOT writes the feedback schema. Optimized-AOT writes budget and exit counters and re-tiers through instrumented T1 (H33:23, M). Reason: optimized AOT code gives no feedback for free; [managed-runtime] never instruments [its ready-to-run] code (H33:16, M).
- **Guide facts.** 3 of 3 claims are PARTLY (facts.md:49-51, M). JITs do run under W^X; the real limit is a rule against new executable memory.
- **Target.** No gain on the V8 13.8 `--jitless` line: both ep9 builds run T0 today (R34:10, M), and AOT cannot pre-compile eval code (P05:302, M).

Change: none.

## G2. State-of-the-art table (guide.md:23-33): ALREADY

| Guide lesson | ep9 record | Sub-verdict |
|---|---|---|
| V8: leave Sea of Nodes | T2 = CFG SSA IR; "not Sea of Nodes (V8 lesson)" (P04:55; R06:40, M) | ALREADY |
| V8: a Maglev-class mid tier | T2, compile cost "about 10x baseline (the Maglev ratio)" (P04:55, M) | ALREADY |
| V8: mutable heap numbers | ep9 has no HeapNumber: a double is in the Value (H06:52, M). In V8 13.8 the feature is `script_context_cells`, and `--jitless` turns it off (v8@13.8.258.54 src/flags/flag-definitions.h:738-740, :844, M) | REJECT (does not apply) |
| JSC: conservative stack scan | H10 (H10:23, M); see G18 | ALREADY |
| SpiderMonkey: CacheIR + fuses | items G7, G9 (reviewer A) | not in this set |
| Hermes: closest prior art | Static Hermes is in 24 doc files (M: `git grep` of docs/research, docs/plan, docs/adr). The record is more exact: Static Hermes "still has no speculative tier" (P09:322, M) | ALREADY |
| [Rust-engine-1]: typed arenas + 32-bit handles | A cell Value is the raw address (H06:52, M), which CSS and the one-compare IC use. A reset arena does not fit GC objects (R20:56, M). A change breaks H06, H08, H10, H17 (frozen since M1 exit, P09:5, M) | REJECT |

- **Guide facts in this table** (facts.md:58-70, M): the V8 13.8 top tier is still Turbofan with a Sea of Nodes front end, and `turbolev` is false (also v8@13.8.258.54 src/flags/flag-definitions.h:1597, M). "Maglev 80%+" has no source. Mutable heap numbers cover script-context slots only. Hermes V1 has no native AOT and no JIT yet.
- **Target.** The V8 row is about JIT tiers, which `--jitless` turns off (D from flag-definitions.h:848-854).

Change: none. R36 must carry the fact corrections, so that nobody cites this table as it is.

## G13. Modes matrix, hotness, background JIT, entry swap (guide.md:191-208): ALREADY

Design SAME; build PARTIAL by plan (map-exec.md:135, M).

| Guide point | ep9 record | Sub-verdict |
|---|---|---|
| 3 modes | 3 presets with install rank and accept lists (P13:107-110, :116, M). JIT and JITLESS are built; hybrid is a later const (`crates/ep9_vm/src/exec.rs:42-51`, M) | ALREADY |
| Pure AOT maps no executable memory | M-R2 (P13:74, M). The jitless preset also turns off the RegExp JIT (P13:114, M) | ALREADY |
| Threaded interpreter (musttail) | Sibling-call handlers in release on every target (H15:26, :31, M) | ALREADY |
| Tier-up at N about 500 | T1 at about 500 units, T2 at about 400 calls, OSR at about 100, tuned by perf CI (P04:116-118, M). Real engines use 400 to 3000 (facts.md:177, M) | ALREADY |
| Background JIT thread | T1 v1 compiles on the isolate thread, so no queue (H38:54; `crates/ep9_vm/src/tier.rs:34-35`, M). T2 compiles off-thread from a main-thread snapshot (P04:55, M). Queue and start-delay rules are an open row (P13:750, M) | ALREADY (planned) |
| Hotness budget in AOT code | One RW budget word per optimized-AOT code object, checked at entry and at `JumpLoop` (H33:80 Q1, M) | ALREADY (planned, A4) |
| AOT code fills the FeedbackVector | Baseline-AOT yes; optimized-AOT counters only (H33:23, M). Record hooks cost T0 +9.39% on navier-stokes and +6.05% on richards (P13:118, M) | EP9-BETTER |
| Atomic swap of `unchecked_fast_entry` | One `{kind, entry}` slot per FunctionInfo, a cache of `select()`; each event ends with one slot write (P13:21, :300, M) | EP9-BETTER |

Why the ep9 slot is better for ep9:
1. A second word in the slot moves offsets that native code bakes in and costs every call; P13:794 rejects it (M).
2. One rule (`select`) serves unit load, tier-up, deopt, PIN, fuse pops and the debugger (P13:21, M). The guide's swap covers tier-up only (D).
3. A swap changes new calls only. Frames that already run old code need lazy deopt (facts.md:82, M). ep9 has that rule: lazy deopt by return-address swap (H29:23, M).
4. No atomic is necessary: the slot write is the last publish step on the isolate thread (H38:54, M).

Target: only `ics_only` bears on the `--jitless` line, and it is built: the no-jit build runs navier-stokes -9.5% and richards -7.0% against the default build (P13:119, M).

Change: none.

## G14. Deopt rules (guide.md:210-222): ALREADY (rules 1, 2); EP9-BETTER (entry rule, rule 3)

- **Rule 1, frame state per guard: ALREADY.** Each exit has a pc offset, the bytecode offset, value locations, the inline frame chain and an exit counter (H29:23-31, M). The byte form, reader and frame rebuild are in every build (`crates/ep9_vm/src/deopt.rs:4-7`, M). Spike C: each guard forced alone deopts to T0; 0 mismatches (`docs/measurements/2026-11-05-spike-c.md:13-14`, M).
- **Rule 2, resume in the interpreter: ALREADY.** Resume is T0 at the bytecode offset; resume in other code is a gated A4 part (P13:396; H29:113, M). An engine without T0 is a rejected option (P13:792, M).
- **Deopt loops: ALREADY, and more complete.** The exit record names the feedback slot of its guard (P13:401, M). Site and function budgets end in SLOWPATH or PIN (H32:35-46, M). The guide's answer is "widen and recompile", which needs a JIT. In jitless mode nothing recompiles, so ep9 has "no deopt loops in jitless mode" by SLOWPATH and PIN (H32:16; P04:265, M).
- **Entry after a deopt: EP9-BETTER.** The guide restores the baseline entry at once. ep9 keeps the optimized code until the function budget, "because most calls still win", then PINs and re-tiers (P13:342, M). JSC does the same: it re-optimizes after 100 exits, or 5 from a loop (webkit@f30433b25dd Source/JavaScriptCore/runtime/OptionsList.h:401-402, M).
- **Rule 3, defer loop OSR: EP9-BETTER.** T1 uses the caller's VM frame, so OSR from T0 into T1 is a jump at a `JumpLoop` poll with no frame copy (H38:49 D1, :53 D5, M). The guide's cost (a second entry that reads the register array) does not exist there (D). ep9 defers only OSR into AOT code and the resume map (P13:804, M).
- **Guide facts.** "About 30 KB interpreter" has no source. "Deopt is the buggiest part" is PARTLY: most such bugs are wrong optimizer facts, not the deopt code (facts.md:188-189, M).
- **Open in ep9, already a row:** the JIT-mode give-up rule after N deopts (P13:751; H32:90, M).

Change: none.

## G15. Nursery + inline bump allocation (guide.md:230-239): ALREADY; the moving nursery is NOT-NOW

```text
 guide                                   ep9
 moving nursery 2-16 MB                  sticky mark bits in place, built, default (crates/ep9_heap/src/lib.rs:29, M)
 cursor/limit in VMContext, 1 load       heap hot block: cursor +8, limit +16 (crates/ep9_heap/src/heap.rs:544-546, M)
                                         reached through the Cx word CX_HEAP = 2 loads (crates/ep9_vm/src/layout.rs:514-517, M)
 inline bump in JIT and AOT code         Rust path built (crates/ep9_heap/src/heap.rs:709-717, M)
                                         T1: the allocator PR after S6 (TSC:61, M); M5 scope (P09:139, M)
 "4 instructions"                        5 in the listing (facts.md:197, M); ep9 must also write word0 and the VO bit (TSC:67, M)
```

- **Inline bump: ALREADY** (built in Rust, planned for emitted code, contract written: TSC:65-71, M). The guide's listing is not enough for ep9: CSS finds a cell start through the VO bit (H09:45-46, M).
- **Moving nursery: NOT-NOW.**
  - Reason in the record: "Objects never move under live Rust pointers. In Rust that is the worst soundness risk" (P03:19, M).
  - Cost: JIT and AOT frames must switch to precise maps (H10:60; P03:57, M); it reopens H11 (H11:140, M). The guide's form (CSS pins, the rest moves) is an experiment in V8 13.8 that is off by default (v8@13.8.258.54 src/flags/flag-definitions.h:463-470, :485, M).
  - Gain today is small. GC has a large share only on doxbee-promise (10.0% of wall time) and splay (8.2%, where ep9 leads) (R34:124, M). Splay is 1.219x node `--jitless` (DL:7099, M), and its minor GCs keep 96-99% of the young bytes (map-gc.md:89, M), so a copying nursery copies most of them (D).
  - On doxbee-promise a GC cost of 0 gives at most 1 / (1 - 0.10) = 1.11x (D). `then` (23.8%), the promise capability (20.4%) and `closure_info` (7.9%) are larger, and their fix needs no GC change (R34:111, :136, M).
  - Trigger (R05:32 says "only worth it if profiling shows sticky-nursery fragmentation or locality loss", M). In numbers (G): after the promise fast paths and the T1 allocator are in, minor GC + allocation slow path stay above about 10% of wall time on 2 or more JetStream workloads with low survival; or S3 fails its RSS gate.
- **Guide facts.** Nursery size is a design range; engines size it at run time (facts.md:196, M).

Change: none. Note F1 (section 12).

## G16. Immix mature space (guide.md:240-241): ALREADY; evacuation waits for S3

- **Built.** A non-moving mark-region heap: 256 KiB pages, 256 B lines, bump allocation into free lines, LOS above 8 KiB (`crates/ep9_heap/src/layout.rs:30`, `:36`, `:41`; `crates/ep9_heap/src/lib.rs:28`; H09:23, M). ep9 has no separate mature space: an old cell is a marked cell in the same page (map-gc.md:114, M).
- **Sizes.** The guide's 32 KB and 128 B are the 2008 paper defaults. [Rust-GC-kit] uses 256 B lines, as ep9 does (facts.md:203, M). A page-size change touches every emitter and every unit (H09:52, M). No reason to change.
- **Evacuation = S3: NOT-NOW by the plan's own rule.** S3 is at M8, or M5 if a G7 memory cap fails at M2 (P03:152; P09:172, M). The caps held: 0.7470 and 0.7408 against 1.2; 1.2155 and 1.2176 against 1.8 (map-gc.md:129, M). So the trigger did not fire (D).
- **Open point.** H09 gives no reason for 256 B lines over 128 B (H09:73 says "as built", M).

Change: none. Note F2.

## G17. Card-table barrier, unconditional (guide.md:242): EP9-BETTER (do not adopt)

ep9: the JSC Riptide barrier. One conditional, object-granularity barrier serves generations (S1) and concurrent marking (S2) (H11:23, :54; P03:73-82, M). 512 B cards exist only for large arrays, in the slow path (P03:113, :128; `crates/ep9_heap/src/layout.rs:65`, M).

Why the guide's form is worse for ep9:
1. **It serves generations only.** Concurrent marking needs the host made grey again (P03:114, M). A card byte does not do that, so ep9 would need a second barrier. H11 rejects that form: "Two checks per store" (H11:56, M).
2. **It runs on every store.** ep9 skips the barrier when the value is not a cell (E1, P03:135; H11:54, M). [JVM] added a conditional card mark because unconditional stores cause false sharing (facts.md:210, M).
3. **No JS engine uses it.** JSC compares `cellState` with a threshold (webkit@f30433b25dd Source/JavaScriptCore/heap/HeapInlines.h:117, M). V8 13.8 tests page flags, then calls a slow path (v8@13.8.258.54 src/heap/heap-write-barrier-inl.h:25-48, M). SpiderMonkey uses a store buffer (map-gc.md:168, M). Riptide found cards slower (H11:95, M).
4. **Cost.** The barrier contract is a frozen part: freeze point "M1 exit" (H11:129, M). A new `BARRIER_VERSION` makes every older unit run its bytecode (P03:140, M). One byte per 512 B over a 64 GiB cage is 128 MiB of reserved cards per isolate (map-gc.md:155, D there).
5. **Gain.** The barrier slow path is 0.16% of octane-typescript instructions (map-gc.md:163, D there). The fast path is 4 instructions plus the cell test on aarch64 (H11:75, M).

Change: none.

## G18. Conservative stack scan + pinning (guide.md:244-248): ALREADY

- **Built and gated.** Conservative scan of native stacks (Rust, JIT, AOT frames) after a callee-saved spill; precise roots elsewhere; a cell found by the scan is pinned for that GC (H10:23; P03:40-51, M). JIT frames have no GC stack map in v1 (H38:52, M). AOT frames use the same rule (H10:40, M); "GC-stress clean with AOT frames" is an A2 gate with CI evidence (map-gc.md:195, M).
- **ep9 does more than the guide.** The scan cannot see a reference held only in a Rust `Vec` (P03:67, M). So ep9 keeps precise roots for Rust heap memory, a lint and a debug check (H10:50, M). The guide does not name this hole.
- **Guide facts** (facts.md:216-219, M): "V8 Oilpan style" is wrong (Oilpan skips compaction; it does not pin and move). In V8 13.8 the scan is experimental (v8@13.8.258.54 src/flags/flag-definitions.h:463-470, M). "70% less FFI friction" has no source. "Trivial for C/[C-backend]" is PARTLY: [C-backend] code can hide pointers (R05:132, M). ep9 emits AOT text with `ep9_masm`, so call-only safepoints hold there (P03:69, M).
- **"Unpinned objects stay movable"** is S3 in ep9: pinned cells are skipped (P03:152, M).

Change: none.

## G19. Spec traps (guide.md:252-265): ALREADY (5 of 5 where built)

| Trap | ep9 | Mark |
|---|---|---|
| (a) locals in registers, not heap scopes | A context slot only for a reason: Captured, Eval, DynamicLookup, MappedArguments | map-core.md:169, M |
| (b) `arguments` aliasing | The binding exists only if used; `mapped_arguments` (sloppy, simple parameters) puts every parameter in a context slot (`crates/ep9_frontend/src/scope/mod.rs:242-246`). V8 does the same (G) | M |
| (c) any get or `a + b` can run JS | T0 ICs make no data handler for an accessor (map-core.md:171). The Spike C IR marks a call and a generic keyed load as "an effect and a GC point" (`spikes/spike-c/src/ir/mod.rs:271`, `:275-276`) | M |
| (d) -0 and overflow | T0: checked add and sub; multiply by the exact f64 product, which keeps -0; int32 `%` only for a >= 0 (`crates/ep9_vm/src/interp/ops.rs:149-155`) | M |
| (e) strings | SeqLatin1, SeqUtf16, rope, slice, thin; "Never a Rust `String`" (H19:22). External strings are reserved, not built (map-core.md:173) | M |

- Evidence: test262 53,117 / 53,616 = 99.07% (DL:7086, M).
- Guide facts: the 5 rules are TRUE; "10x slower" has no source (facts.md:225-229, M).
- The one part not built is the optimizer that must keep rule (c): T2, M7. H30 has no effect-model row yet (M: `git grep -i effect` in H30 finds only a review row at :180; G: the rule can be there in other words).

Change: none now. Note F3.

## G20. Phased roadmap, months 1-9 (guide.md:269-297): REJECT

- **False premise.** The roadmap starts ep9 at phase 1. ep9 has phases 1-2 and parts of 3-4 (facts.md:235, M). The tags `m0-exit`, `m1-exit` and `m2-exit` exist (map-gc.md:233, M); T1 stage S4a is built and S4b is next (H38:157-158, M).
- **Order.** The guide builds native AOT (phase 3) before the speculative JIT (phase 4). ep9 does not, with reasons:

```text
 guide:  VM -> ICs -> AOT native compiler -> speculative JIT + hybrid -> OSR, concurrent GC
 ep9:    M0-M1 VM + ICs -> M2 hard T0 speed gate -> M5 T1 (+ OSR, S2b) -> M7 T2 -> M8 S3 -> M9 (optional)
                                                    |  same body          |  same optimizer
                                                    +-> A3 baseline-AOT   +-> A4 optimized-AOT, hybrid (kill-gated)
```

  - T1 is also the A3 emitter (P11:99 D13; H38:162, M), and A4 needs T2 (P09:39, M). The guide's order means a separate AOT compiler first; P13:791 rejects that (M).
  - Every A stage has a kill rule, because Static Hermes has no speculative tier and [JVM] removed [JVM-AOT] (P09:7, :322-325, M).
  - The M2 gate ("no JIT tier that runs JS" before the T0 speed line, P09:4, M) is absent in the guide. It gave v8-v7 1.170, TS 1.065 and splay 1.219 against node `--jitless` (DL:7099, M).
  - OSR and concurrent marking are in M5 in ep9 (P09:139, M), not at the end.
- **Size.** 9 months for 5 phases. ep9's calibration is 285-524 PM for M0-M8; Maglev alone took about 114 PM (P09:318, :327, M).
- **Guide facts.** "3x-5x from ICs" has no source (facts.md:236, M). Phase 5 "mutable heap numbers" does not apply (see G2).
- **Target.** The guide's next phase (native AOT) does not act on the JetStream causes (D from R34:108-115). R34 says the same of a JIT: it does not speed up the compiler, the RegExp engine or the Rust built-ins (R34:139, M).

Change: none. Each useful content point is already a milestone row.

## G21. Reading list (guide.md:301-308): ALREADY (5 of 8); the other 3 are NOT-NOW

| Entry | In the ep9 record? (M: `git grep` of docs/research, docs/plan, docs/adr at ba6461f5) |
|---|---|
| "Speculation in JavaScriptCore" (WebKit blog) | yes, R06:128 |
| "Land ahoy: leaving the Sea of Nodes" | yes, R06:124 |
| "Maglev" V8 post | yes, 2 files |
| Warp post / CacheIR post | yes, 4 files / R06:136 |
| Static Hermes talk | yes, 5 files name its author's handle |
| "Debugging Optimized Code with Dynamic Deoptimization", PLDI 1992 | no (0 files) |
| Immix paper, PLDI 2008 | not by title (0 files); Immix is cited through R05 and [Rust-GC-kit] |
| GC Handbook, 2nd ed. | no (0 files) |

- **Guide facts.** 3 entries have errors: the Maglev post has 6 authors; the Warp post has one author; the CacheIR post is on its author's own blog (2017); the Static Hermes title was not found (facts.md:244-246, M).
- **Value of the 3 missing entries.** H29 (deopt) and H10/H11 (GC) are built from engine sources and are frozen, so these give no decision input now (D). The Immix paper is input for the S3 design at M8. The fact check could not load its PDF (facts.md:254, M).

Change: none in design. R36 keeps the corrected list.

---

## 12. Notes for the orchestrator (small; none is a verdict change)

| ID | From | Note | Lane | Cost (G) |
|---|---|---|---|---|
| F1 | G15, G17 | T1 reaches the barrier threshold, TLAB cursor and limit through the `CX_HEAP` word: 2 loads (`crates/ep9_vm/src/layout.rs:514-517`; TSC:57 "2 loads per check (G: measure at S6)", M). V8 13.8 keeps top and limit in `IsolateData` (v8@13.8.258.54 src/execution/isolate-data.h:141, :489, M), so 1 load from its root register (D). Ask: the S6 measure has a 1-load arm, and the read comes before the first unit with native code bakes VM_LAYOUT. The barrier check runs on every cell store, so it matters more there than at allocation (D) | L3 with L8 | measure 0.5 day; a change = VM_LAYOUT 3 + a new BARRIER_VERSION |
| F2 | G16, G21 | The S3 design note gives the line-size reason (256 B against 128 B) and reads the Immix paper | L8, at S3 design (M8) | 0.5 day |
| F3 | G19 (c) | The T2 IR ADR takes over the Spike C rule "a generic op is an effect and a GC point" (`spikes/spike-c/src/ir/mod.rs:271`, `:275-276`) as a rule row with a test | orchestrator to route (T2 design, M7) | 1 row |
| F4 | inputs | The R36 inputs use 3 V8 pins: map-gc e5b4c78b54 = 13.8.500258 (2025-06-26); facts c6ef3038bf = 13.8.258.54 (2026-04-15); map-core 932ddd7ca4 = V8 main, version 16.0.0 (2026-11-19) (M: `git log -1` and `include/v8-version.h` at each). The flags I read agree at both 13.8 pins (`minor_ms` false at :3120 and :3110, M). map-core's V8 cites for G5 and G6 are at 16.0, not 13.8: reviewer A or the writer must read them again at the R35 pin | orchestrator | small |
| F5 | inputs | The task brief says "Octane 1.17x". DL:7099 gives 1.170 for v8-v7 against node `--jitless`; Octane-7 is 1.967 against QuickJS (M). map-exec's cite P05:117 for "6-19x" is P05:116 at ba6461f5 (M) | writer | none |

## 13. Limits

- No build, no run, no VM. Every number is from the record or from the maps.
- I read the Decision, Rules and open-question lines named above, not each ADR in full.
- Cites of `map-*.md` and `facts.md` lines are not source reads. The claims that carry a verdict were read at the source: P13, P04, P05, P09, P11, P03, H09, H10, H11, H29, H32, H33, H38, TSC, R34, R05, DL:7086, DL:7099, and the code lines named.
- Web sources of `facts.md` were not read again.
- G marks: the nursery trigger numbers (G15), "V8 does the same" in G19 (b), and the costs in section 12.
