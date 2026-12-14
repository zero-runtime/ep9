# R36: review of an outside hybrid AOT/JIT architecture guide against the ep9 design

Date 2026-12-13. ep9 at `origin/m2/m16` = ba6461f5. Read only: nothing was built or run, and no VM job ran.

**Marks.** M = read in the named line or file. D = derived from M by the stated arithmetic or logic. G = guess, not checked.
**Sources.** [GD] the guide: an outside architecture guide given by the owner, 307 lines, sha256 `7ab201de9c9d717c2edb6df72306851d2b5cf8c2c79336155ea3dbf63ee794c0`. Its author had no access to the ep9 repo (it says so on its line 3). It is the owner's file and is not in the repo; this report cites it as `guide.md:<line>`. · [MC], [MX], [MG] the 3 maps (core, execution, GC) · [F] the fact check · [RA], [RB] the 2 architecture reviews · [V] the adversarial verify file. All except [GD] are in [artifacts/guide-review/](artifacts/guide-review/README.md).
**Short names.** Hnn = `docs/adr/Hnn-*.md`; Pnn = `docs/plan/nn-*.md`; Rnn = `docs/research/nn-*.md`; DL = `docs/decisions-log.md`; TSC = `docs/plan/notes/t1-s2b-contract.md`. Code cites are `<path>:<line>` at ba6461f5. Engine cites are `<engine>@<tag or sha> <path>:<line>`, read in the read-only engine clones: V8@13.8.258.54 (c6ef3038bf, the 13.8 line of the new speed target), JSC@f30433b25dd, SpiderMonkey@ec287ddb045c, node@v26.14.0.

**Labels (once).**
- T0 = ep9's bytecode interpreter. T1 = the planned template baseline JIT (H38). Its crate holds only code-space parts today, and no binary links it (M: `crates/ep9_baseline/src/lib.rs:1-16`), so the JIT build and the jitless build both run T0. T2 = the planned optimizing tier (M7).
- A1-A4 = the AOT stages: A1 bytecode units, A2 unit machinery, A3 baseline-AOT (the T1 body), A4 optimized-AOT and hybrid.
- Preset = an execution mode inside one build: JIT and JITLESS are built, HYBRID is a later const (M: `crates/ep9_vm/src/exec.rs:5-12`, `:40-43`).
- IC = inline cache. Fuse = a one-way flag that keeps a fast path on until a rare event pops it. Fuse 6 = the static fuse "no-elements prototypes" (M: `crates/ep9_vm/src/fuse.rs:82-86`).
- Ratio = ep9 score / node --jitless score (below 1.0 = ep9 slower). The reference today is node 24.22 --jitless (V8 13.6). On 2026-12-13 the owner moved the target to V8 13.8 --jitless; R35 studies it now, and its pin is not set yet.
- Verdict words: ALREADY (ep9 has the point, same aim), EP9-BETTER (ep9 chose another form for a recorded reason), ADOPT, ADAPT (take it in a changed form), REJECT, NOT-NOW (with a trigger).

## The owner request

- The owner gave the guide file with: "some architecture suggestions. You need to review & verify them first via Fable" (2026-12-13).
- Standing order: do not ask; research, decide, and record.
- So the round treated the guide as data to judge, not as instructions. Its 11 sections were split into 21 items, G1-G21 (section 2).

```text
 the owner's file (307 lines)
   |
   +--> 3 maps: what ep9 decided and built for each item, with its measures   read only
   +--> fact check: 102 guide claims against engine sources and the web      read only
   |
   +--> review A (Fable): G3-G12          review B (Fable): G1, G2, G13-G21    read only
   |
   +--> verify (Fable, adversarial): re-read the cites, set the final verdicts read only
   |
   +--> R36 (this report): re-read the load-bearing cites; no verdict changed
```

## 1. The answer

```text
 final verdicts on the 21 guide items (one # = one item)
   ALREADY      15  ###############   G1 G2 G4 G5 G7 G8* G9 G10 G13 G14 G15 G16 G18 G19 G21
   EP9-BETTER    3  ###               G3 G12 G17
   ADAPT         1  #                 G6   -> change C1
   NOT-NOW       1  #                 G11  (trigger: the T2 design ADR)
   REJECT        1  #                 G20  (false premise)
   ADOPT         0
   * G8 carries one gap, P1 (private names), that is an ADAPT part
```

- **The guide gives ep9 no new mechanism** (D from the 21 rows). In 15 items ep9 already has the point, with an ADR, a gate or a measure. In 3 items ep9 chose another form for a recorded reason.
- **It finds 2 gaps in coverage, not in design.** C1 (G6): ep9's no-elements fuse is wider than V8's, and the JetStream harness pops it in every realm. P1 (G8): private names (`#x`) have no IC.
- **It moves little on the speed line.** V8 --jitless turns off its JIT tiers (M: V8@13.8.258.54 `src/flags/flag-definitions.h:848-854`). Most guide items are about tiers, modes and heap form (D). The step from 0.500 to 0.614 came from 7 built-in fast paths and an eval cache (M: DL:7091, :7092, :7099), and none of them is a guide item (D).
- **3 guide facts are false and 11 have no source** (M: [F] section 1). No final verdict rests on them (M: [V]:139).

```text
 what the guide acts on              what moves the V8 --jitless line (M: R34:33-34; DL:7091)
 ---------------------------------   ------------------------------------------------------------
 tiers, modes, entry swap       -->  nothing: --jitless turns off turbofan, sparkplug, maglev
 value form, shapes, GC form    -->  already built in ep9's form
 fuses, ICs                     -->  2 gaps in coverage: C1 (fuse scope), P1 (private names)
```

Where this can fail: at 12-07, 12 workloads below 1.0 had no profile (M: R34:115), and no profile exists at the current head (M: [V]:148). A cause in T0 or in the object model can be in that set (G). C1, P1 and S1 are the 3 known probes into it.

## 2. All 21 items

The guide's point is given in a few words, with its lines. The cites are the ones that decide the verdict; the full reads are in [V] section 2.

| ID | The guide's point | Final verdict | The ep9 record that decides it | Cites |
|---|---|---|---|---|
| G1 | One engine with 3 modes: AOT, JIT and hybrid (:7-19) | ALREADY | One engine, 3 presets, one optimizer. The JIT and JITLESS presets are built; hybrid is a later const. No tier above T0 runs JS, so there is no gain on the V8 13.8 --jitless line (D) | M: P13:14, :21, :74-78, :107-110; `crates/ep9_vm/src/exec.rs:5-12`, `:42-43`, `:70-76`; `crates/ep9_baseline/src/lib.rs:1-16` |
| G2 | A table of 5 engines and their lessons (:23-33) | ALREADY; 2 parts REJECT | T2 = CFG SSA, not sea of nodes, is in the record. Mutable heap numbers do not apply: ep9 has no HeapNumber, and in V8 13.8 --jitless turns the feature off. The typed arenas and 32-bit handles of a Rust research engine would break H06, H08, H10 and H17 | M: P04:55; R06:40; H06:52; R20:56; V8@13.8.258.54 `src/flags/flag-definitions.h:738-740`, `:844`, `:1597-1599` |
| G3 | One C call signature; 2 entries per function (arity-checked, fast); first args in registers; atomic entry swap (:37-58) | EP9-BETTER | One canonical VM frame for every tier and both AOT kinds, and one `{kind, entry}` slot per FunctionInfo. The callee pads missing arguments, so no second entry. Frame placement was measured: 19.069 dispatches failed the rule, 14.618 passed. V8 13.8 also puts JS call parameters on the stack. A second slot word is a recorded reject. Limit: no ep9 run compares register arguments with frame slots, so that sub-point rests on design fit (D) | M: H14:16, :22, :105, :129; `crates/ep9_vm/src/dispatch.rs:75-80`, `:115-119`; `crates/ep9_vm/src/function_info.rs:54-58`; P13:794; V8@13.8.258.54 `src/compiler/linkage.cc:533` |
| G4 | Value form: NaN-box (A) or pointer compression (B) (:60-74) | ALREADY | The JSC NaN-box: doubles + 2^49, pointers below 2^47. B is non-goal N6. The memory caps hold against a compressed d8: max 1.2299 against 1.8 | M: H06:23, :27-30; H07:24, :48; P02:39; DL:7097; JSC@f30433b25dd `Source/JavaScriptCore/runtime/PureNaN.h:79-80` |
| G5 | 32-bit shape id, transition tree, dictionary mode past 128 keys (:78-90) | ALREADY | word0 holds a u32 ShapeId and a guard is one u32 compare; dictionary mode at 1020 properties, which is V8's limit too. AOT guards compare an RW cell, not an immediate, because AOT text holds no run-local id. Side finding S1 (section 4) | M: H08:17, :23, :27-30, :101; `crates/ep9_vm/src/shape.rs:233`; V8@13.8.258.54 `src/objects/property-details.h:247` |
| G6 | Elements-kinds lattice and a "no indexed properties on prototypes" fuse (:92-99) | ADAPT (C1) | The lattice is built. Fuse 6 covers every prototype and pops when a proxy becomes a prototype; the JetStream harness does that in every realm. V8 13.8 pops its protector only for the initial Object, Array or String prototype | M: H18:22; `crates/ep9_vm/src/exotic.rs:275-282`; `crates/ep9_vm/src/shape.rs:1513-1530`, `:1559-1562`; `natives.rs:1637`; `keyed_ic.rs:232`; V8@13.8.258.54 `src/execution/isolate.cc:6336-6349`, `src/ic/ic.cc:1245-1262` |
| G7 | Fuses: AOT code tests a byte, JIT code registers a dependency (:101-105) | ALREADY (design; build partial) | GuardFuse and InvalidatingFuse are decided. 1 of 11 static fuses is wired and no compiled reader exists; the lazy swap of dependent frames has no check yet. The fuse word is per realm, not a context byte, because code is shared by realms | M: H31:24-29, :122, :134, :138; `crates/ep9_vm/src/fuse.rs:82-86`, `:199-212` |
| G8 | A feedback vector, a slot for every load and store, an inline mono check in AOT code (:109-127) | ALREADY + 1 gap (P1) | RW data ICs with one u32 compare are built for T0; the T1 and unit forms are decided, not built. Gap: `#x` access has no IC | M: H16:23, :65, :105; H38:51, :184; `crates/ep9_vm/src/interp/slow/private.rs:1-17`; R34:114 |
| G9 | CacheIR stubs on a miss; a pre-compiled handler table or a CacheIR interpreter for pure AOT; CacheIR as the only JIT input (:128-131) | ALREADY; the CacheIR interpreter REJECT | T0's handlers are the guide's own first way. `ops_of` derives one op list per IC case; only tests call it today. The JIT input is bytecode + FactSnapshot. A list interpreter adds one dispatch per op on the hottest path (D) | M: guide.md:130; H16:65, :143-146, :194; H30:24, :64; H38:40 |
| G10 | One front end; register bytecode as the one semantic point and deopt target; selective AOT (:135-171) | ALREADY | The bytecode is the ABI and the only deopt id; the compiler and T0 are in every build. D19 selective AOT is a decided rule with no A3 code yet | M: H02:16, :22, :33; H05:22, :44; P11:110 |
| G11 | CFG SSA, not sea of nodes; a flat arena IR; HIR and LIR (:173-178) | NOT-NOW | CFG SSA is decided for T2. There is no IR and no `ep9_opt` crate. In V8 13.8 `turbolev` is false, and Maglev has one IR level. Trigger: the start of the T2 design ADR | M: P04:55; R06:40; H30:53; V8@13.8.258.54 `src/flags/flag-definitions.h:1597-1599`, `src/maglev/maglev-ir.h` |
| G12 | Backend: one Rust code generator library for all; or emit C or a C compiler backend + an own JIT; or a C compiler backend + copy-and-patch (:180-187) | EP9-BETTER | Own `ep9_masm`: one instruction stream, 2 finalizers, no outside backend. The Rust code generator library was measured at 11-21 µs per bytecode against 4.2 ns for raw emission, with no deopt value maps; it stays only as the option for T3. A separate AOT compiler or a C compiler backend path is a recorded reject | M: H34:16-17, :23, :66-67; H38:57; R06:137-139; P04:327; P11:95; P13:791 |
| G13 | Modes matrix, hotness counter, background JIT, atomic entry swap (:191-208) | ALREADY (design; build partial) | The presets, the slot and `select()` are built. T1 v1 compiles on the isolate thread, so the slot needs no atomic. A second slot word is a recorded reject. Lazy deopt is a rule; its mechanism is a gated part that is not proven | M: P13:21, :107-110, :300, :794; H38:54; `crates/ep9_vm/src/tier.rs:30-35`; H29:23, :113 |
| G14 | Deopt: a frame state per guard; resume in the interpreter; loop OSR later (:210-222) | ALREADY (design; build partial) | Per-exit records; resume at T0 only. The deopt core is in every build with tests, but its only caller is spike glue, and lazy deopt is not built. Spike C: each guard forced alone deopts to T0, 0 mismatches | M: H29:23-31, :113; P13:396, :401; `crates/ep9_vm/src/deopt.rs:1-8`; `docs/measurements/2026-11-05-spike-c.md:13-14` |
| G15 | A moving nursery of 2-16 MB; inline bump allocation (:230-239) | ALREADY; moving nursery NOT-NOW | Sticky-mark generations and the Rust bump path are built. Emitted code bumps only after the allocator PR that follows S6. A moving nursery reopens H10 and H11 | M: `crates/ep9_heap/src/lib.rs:28-29`; `crates/ep9_heap/src/heap.rs:709-719`; TSC:61; H10:60; H11:140; P03:19 |
| G16 | Immix mature space: 32 KB blocks, 128 B lines, evacuation (:240-241) | ALREADY; evacuation (S3) NOT-NOW | Mark-region heap: 256 KiB pages, 256 B lines, bump into free lines. S3 is M8, or M5 only if a memory cap fails; the caps hold at `m17-p7` (max 0.7486 against 1.2, 1.2299 against 1.8) | M: `crates/ep9_heap/src/layout.rs:30`, `:36`, `:41`; P03:152; P09:172; DL:7097 |
| G17 | Card table, 1 byte per 512 B, marked on every store with no branch (:242) | EP9-BETTER | The conditional Riptide barrier serves S1 and S2. A card mark alone does not serve S2 marking, and 2 checks per store is a recorded reject. The barrier contract froze at M1 exit. The slow path is 0.16% of octane-typescript instructions (D: 82,217,141 / 52,130,369,314) | M: H11:23, :54, :56, :129; `docs/research/artifacts/m2-month13-alloc-simd/jit-delta-handlers.tsv:1097-1105`, `jit-delta-read.md:26` |
| G18 | Conservative stack scan + pinning (:244-248) | ALREADY | CSS of native stacks, precise roots for Rust heap memory, no GC stack map for T1 v1. Safety note: the gate row for GC-stress with AOT frames reads PARTIAL (section 4, notes) | M: H10:23, :50; H38:52; P13:931 |
| G19 | 5 spec traps: locals, `arguments`, side effects, -0, strings (:252-265) | ALREADY | 5 of 5 are covered in T0; test262 53,117 / 53,616 = 99.07%. Spike C marks a generic op as an effect and a GC point (note F3) | M: `crates/ep9_frontend/src/scope/mod.rs:242-246`; `crates/ep9_vm/src/interp/ops.rs:145-156`; H19:22; DL:7086; `spikes/spike-c/src/ir/mod.rs:271`, `:275-276` |
| G20 | A 9-month roadmap that starts at phase 1 (:269-297) | REJECT | False premise: ep9 has the tags `m0-exit`, `m1-exit` and `m2-exit`. The guide's order needs a separate AOT compiler first, a recorded reject; T1 is also the A3 emitter, and A4 needs T2. 9 months is far below 285-524 PM | M: git tag; P13:791; P11:99; P09:8, :39, :327 |
| G21 | A reading list of 8 entries (:301-308) | ALREADY | 5 of 8 are in the record. The 3 missing entries (the 1992 deopt paper, the Immix paper by title, the GC handbook) give no decision input now (D); the Immix paper is input for the S3 design (note F2) | M: greps of `docs/research`, `docs/plan`, `docs/adr` ([V]:129) |

## 3. False or unsupported claims in the guide

The fact check read 102 claims: TRUE 52, PARTLY 36, FALSE 3, UNSUPPORTED 11 (M: [F] section 1). The fact check also read web pages through a summary tool ([F] section 3), so its web facts are weaker than its source reads.

**FALSE (3).**

| Guide | Claim | The source |
|---|---|---|
| guide.md:64 | JSC adds 2^48 to doubles | JSC adds 2^49 (M: JSC@f30433b25dd `Source/JavaScriptCore/runtime/PureNaN.h:79-80`). ep9 uses 2^49 (M: H06:23) |
| guide.md:63 | NaN-boxing gives a full 64-bit address space | NaN-box pointers have at most 48 bits. ep9 checks P < 2^47 at reserve and makes no isolate when the check fails (M: H06:27; H07:24, :48) |
| guide.md:269-297 | The roadmap starts ep9 at phase 1 | ep9 has the tags `m0-exit`, `m1-exit` and `m2-exit` (M: git tag) |

**UNSUPPORTED (11): no source found** (M: [F] rows G2.5, G3.1, G8.3, G10.2, G11.3, G12.2, G12.6, G12.8, G14.3, G18.3, G20.2).
- ABI mismatch is the "#1 cause" of failure (:39).
- Maglev handles "80%+" of hot functions (:29).
- The AOT mono load takes "~4 CPU cycles" (:119). The listing has 2 dependent loads, about 8-10 cycles of latency (D in [F] G8.3).
- "60-70%" of bundled JS runs once (:171).
- Flat IR storage cuts compile time "2x-5x" (:175).
- The Rust code generator library compiles in under 1 ms; a "15k-LOC" own JIT compiles in "<0.2 ms" (:185-186); copy-and-patch stitches code in microseconds (:187).
- The interpreter is "~30 KB" (:216).
- CSS cuts FFI friction "by 70%" (:248).
- ICs give "3x-5x" over an uncached interpreter (:281).

**PARTLY: the ones that bear on ep9** (M: [F] rows named).
- "Migrated off Sea of Nodes in 2025" (:29): in V8 13.8 the top tier is still Turbofan, with a sea-of-nodes front end and Turboshaft back-end phases; `turbolev` is false (M: V8@13.8.258.54 `src/flags/flag-definitions.h:1597-1599`; [F] G2.2, G2.3).
- Mutable heap numbers remove allocations in number loops (:29): the 2025 change covers script-context slots only ([F] G2.7, web).
- Hermes V1 has native AOT and a JIT (:32): Hermes V1 has neither yet ([F] G2.14, web).
- The V8 cage base is in r13/x19 (:71): it is r14/x28; r13/x26 is the root register ([F] G4.9, M).
- The heap is "35%-45%" smaller (:74): V8 says "up to 43%", a top value ([F] G4.12, web).
- Dictionary mode past 128 keys (:90): V8's limit is 1020 descriptors; 128 is JSC's transition length (M: [F] G5.4).
- Native code is "5x-10x" the bytecode (:171): ep9 measured 6-19x ([F] G10.3; P11:110).
- Inline bump "in 4 instructions" (:232): the listing has 5 and writes no header; ep9 must also write word0 and the VO bit ([F] G15.2; TSC:67 per [RB]).
- CSS + pinning is "V8 Oilpan style" (:245): Oilpan skips compaction; pin-and-move in V8's JS heap is an experiment that is off by default in 13.8 ([F] G18.1, M).
- JITs "cannot run at peak speed" under W^X (:12): JITs do run under W^X; the real block is a rule against new executable memory ([F] G1.1).
- Deopt is "the buggiest subsystem" (:211): most such bugs are wrong optimizer facts, not the deopt code ([F] G14.4, web).
- The reading list has author and place errors: the Maglev post has 6 authors; the Warp post is by one author; the CacheIR post is on its author's own blog (2017); the Static Hermes talk title was not found ([F] G21.3-G21.5).

## 4. What ep9 takes from it

Order rule: the JetStream gap and the V8 13.8 line first, then safety and test262 (M: [V] section 1). Every gain is D or G and every cost is G: nothing was built or run.

### Rank 1. C1 (G6, ADAPT): a narrow no-elements fuse for the initial prototypes

| | |
|---|---|
| Evidence | The driver sets a Proxy as `__proto__` of `globalThis.JetStream`, `preload` and `resources` (M: `third_party/bench-jetstream/JetStreamDriver.js:689-706`, read by [V]). A proxy that becomes a prototype pops fuse 6 in every realm (M: `crates/ep9_vm/src/exotic.rs:275-282`; `crates/ep9_vm/src/shape.rs:1513-1530`, `:1559-1562`). `push` and the keyed grow case still read fuse 6 (M: `crates/ep9_vm/src/natives.rs:1637`; `crates/ep9_vm/src/keyed_ic.rs:232`), and these files have no diff since b4224644, the base of the levers (M: [V]:71, git diff). V8 13.8's protector stays intact here (M: V8@13.8.258.54 `src/execution/isolate.cc:6336-6349`; `src/ic/ic.cc:1245-1262`) |
| Change | Step 0: run the no-Proxy variant on all 34 workloads at the current head (R34 open question 2, M: R34:160). Stop and record if no workload moves above the noise. Else append static fuse 11 "no-elements initial prototypes" and keep fuse 6. The readers read fuse 6 first; only when it is popped do they read fuse 11 and compare the receiver's prototype with this realm's initial Array.prototype or Object.prototype. Fuse 11 pops when an index key lands on an initial Object.prototype or Array.prototype of any realm, and in the raw `object::set_proto` for both initial prototypes ([V]:72). `grow_in_place` stays as it is; the new read goes in the cold body and in `property::array_store` / `plain_store`, so 0 handlers change ([V]:73) |
| Why it is sound (D, [V]:76) | An index `[[Set]]` or a hole read walks only the receiver's chain. If the receiver's prototype is this realm's initial Array.prototype (or Object.prototype) and fuse 11 is intact, the chain is Array.prototype -> Object.prototype -> null with no index key. A receiver of another realm fails the compare and walks. The spec text was not re-read (G) |
| ADRs | An H31 fill row: the static list is append-only, an append is a fill, and G8 never counts it; the count pin 11 -> 12 changes with the fill, and the realm block stays 56 B (8 + 4 x 12 = 56, D) (M: H31:130, :135). A note on H17:75. No frozen part is rewritten (D) |
| Crates | `ep9_vm`: `fuse.rs`, `shape.rs`, `object.rs`, `property.rs`, the cold body of `keyed_ic.rs`, `natives.rs`; tests in `tests::fuse` |
| Cost | 1 VM job for step 0, then 3-5 agent-days with tests and records (G) |
| Gain | About 10% on ai-astar, measured before the levers (M: R34:150). The levers made ai-astar 2.68x faster on the Mac (M: DL:7091), and `push` was 10.3% of its CPU (M: R34:113), so `push` is now about 10.3 x 2.68 = 28% (D; G that nothing else moved). If its cost fell to 0, ai-astar would gain at most 1 / (1 - 0.276) = 1.38x; the cold-body form gives less, and [V] uses about 1.3x. So about 1.3-1.4x on ai-astar and about 1.008-1.010x on the 34-workload geomean from ai-astar alone (D: 1.3^(1/34) to 1.38^(1/34)). The other 26 workloads use `push` and `a[i] = v` too, but are not measured (G). It also removes a harness effect from every comparison with V8 13.8 (D) |
| Risk | (a) A wrong chain test gives a wrong result where a prototype has an index setter or a read-only index: cover it with `tests::fuse`, test262 (0 new), FASTDIFF and a cross-realm test ([RA] G6). (b) Handler drift: `grow_in_place` is in line in a hot handler, and an earlier call or panic path there cost +2 instructions per array hit (crypto +0.3% to +0.6%) (M: `crates/ep9_vm/src/keyed_ic.rs:222-228`); the handler-diff check must read 0 changed handlers. (c) The Mac ratios of the levers are not VM ratios (M: [V]:176) |
| Lane | Orchestrator to route (object model and T0 runtime) |

### Rank 2. P1 (G8, ADAPT part): an IC case for private names

| | |
|---|---|
| Evidence | `#x` uses the keyed opcodes with a private symbol as the key, and the path has "no IC"; `ic.rs` asserts that IC code never sees a private key (M: `crates/ep9_vm/src/interp/slow/private.rs:1-17`). raytrace-private-class-fields is 0.590 against node --jitless, and the same algorithm with public fields is 0.995 (M: R34:114). None of the 7 levers of 12-08 names it (M: DL:7091). I found no DL row that routes it (M: [V]:87, grep of DL:6950-7102) |
| Change (G) | A handler case keyed on the receiver shape for a private-symbol key at the keyed site. The site already has a feedback-slot operand (M: H02:22). The design needs its own check, because brand checks use the same path (M: `private.rs:18-21`) |
| ADRs | An H16 fill row: a new handler kind is an append (M: H16:146). The private-name rule "T0 records no keyed IC" in `private.rs` and the `ic.rs` assert change with it (G for the owning record) |
| Crates | `ep9_vm`: `ic.rs`, `keyed_ic.rs`, `interp/slow/private.rs`; new IC tests |
| Cost | Not sized (G) |
| Gain | At most (0.995 / 0.590)^(1/34) = 1.016x on the geomean if the workload reached its public-field twin (D). Not measured at the current head |
| Risk | A wrong hit on a private key is a wrong brand or field access that the spec makes throw a TypeError (G). This is the verifier's own finding with no second reader ([V]:88), so it ranks below C1 for that reason, not for size |
| Lane | Orchestrator to route |

### Rank 3. S1 (G5, measure only): dictionary receivers on the SLOW case

| | |
|---|---|
| Evidence | An object goes to dictionary mode on SetPrototypeOf with own properties and on PreventExtensions; "a non-extensible object has a dictionary shape", and a dictionary receiver takes the `SLOW` IC case (M: `crates/ep9_vm/src/object.rs:843-848`; `crates/ep9_vm/src/ic.rs:52`, `:83-85`). Derived class constructors go there (M: H17:124 per [V]). V8 13.8 keeps a fast map through a transition for preventExtensions, seal, freeze and a prototype change (M: V8@13.8.258.54 `src/objects/js-objects.cc:4479-4486`, `:4526-4533`, `:5329-5335`, per [V]) |
| Change | One counter run: count `SLOW` hits on dictionary receivers by cause (PreventExtensions, SetPrototypeOf, attribute change, delete, size) on the JetStream list and the TS workload. Decide after the data |
| ADRs | None for the count. A fix would change the H17 row "Dictionary mode (OM-10)" and the rule at `ic.rs:83`, so it needs its own ADR change ([RA] G5) |
| Cost / gain | 1 counter run (G) / not known (G) |
| Lane | Orchestrator to route |

### Notes, not ADOPT or ADAPT (safety first)

| ID | From | Note | Owner |
|---|---|---|---|
| MC-w40-7-ROOT | G18 | The gate row "GC-stress clean with AOT frames" reads PARTIAL in its own cell: "the .o linked frame's roots are unproved", and for mapped text "no mutation run shows a test that fails when the root walk skips a mapped unit frame" (M: P13:931). The route is already open (A3). R36 only corrects the round's inputs, which called it "CI evidence" | A3, already routed |
| F3 | G19 | The T2 IR ADR takes the Spike C rule "a generic op is an effect and a GC point" (M: `spikes/spike-c/src/ir/mod.rs:271`, `:275-276`) as a rule row with a test | T2 design (M7) |
| F1 | G15, G17 | Emitted code reaches the barrier threshold and the TLAB cursor and limit through the `CX_HEAP` word: 2 loads (M: `crates/ep9_vm/src/layout.rs:514-517`; TSC:57 per [RB]). V8 13.8 keeps its allocation areas in `IsolateData` (M: V8@13.8.258.54 `src/execution/isolate-data.h:489-490`), 1 load from its root register (D). Ask: a 1-load arm in the S6 measure, before VM_LAYOUT is baked into a native unit | L3 with L8 |
| T2 inputs | G11 | Storage form (u32 ids; operands in line or in one pool, against the Spike C per-node `Vec`; frame states in a side pool) and IR levels (start with one JS-level graph, register allocation and `ep9_masm`; add a lower level only if T3 needs it) ([RA] G11) | T2 design (M7) |
| F2 | G16, G21 | The S3 design note gives the reason for 256 B lines over 128 B (none is recorded, M: H09:73 per [MG]) and reads the Immix paper | L8, at the S3 design (M8) |
| Docs drift | G3 | P06:44 still shows `dispatch_index (u32)` on JSFunction; the slot is in FunctionInfo (M: `crates/ep9_vm/src/function_info.rs:57-58`). P04:53 puts T1a frames on the native stack; H38 D1 puts them on the VM register stack (M: H38:49) | Records lane |

## 5. Where ep9 stays different, and why

| Topic (item) | The guide | ep9 | Why (record) |
|---|---|---|---|
| Calls (G3) | A C signature, 2 entries, args in registers, an atomic swap on the function object | One canonical VM frame; one `{kind, entry}` slot per FunctionInfo, a plain write on the isolate thread | Deopt and OSR become frame copies, and JIT and AOT code call each other through one path (M: H14:16, :22). Placement measured (M: H14:105, :129). A second slot word moves the offsets that native code bakes in and costs every call (M: P13:794). V8 13.8 also passes JS call parameters on the stack (M: V8@13.8.258.54 `src/compiler/linkage.cc:533`) |
| Value form (G4) | NaN-box or pointer compression | NaN-box only; no compression in v1 (N6) | One form for every tier; the memory caps hold against a compressed d8 (M: P02:39; DL:7097). A d8 13.8 reference would use compression by default (D from V8@13.8.258.54 `gni/v8.gni:248-251`), so the cap against d8 is the one to watch |
| AOT shape guard (G5) | `cmp dword [obj], imm32` | Compare with an RW cell for run-local shapes | AOT text is shared per process and may be signed, so it holds no run-local ShapeId; RW cells remove the need for deterministic transition trees (M: H08:17, :23, :102-103 per [RA]) |
| Fuse word (G7) | One byte in the VM context | A per-realm u32 block; a compiled read is 2 loads and a compare | A FunctionInfo and its code are shared by realms, so code never embeds a realm block address (M: H31:122, :138) |
| IC form (G9) | CacheIR stubs, a CacheIR interpreter in pure AOT | T0 handlers; op lists derived by `ops_of`, no RW state | The named load is 34.3% of TS cycles (M: H38:40), and a list interpreter adds a dispatch per op there (D). "A later list reader in T0 or GenInterp is a fill" keeps the door open (M: H16:143) |
| AOT feedback (G1, G13) | Every AOT function fills its vector | Baseline-AOT fills it; optimized-AOT writes only budget and exit counters | Optimized code gives no feedback for free; a managed runtime never instruments its ready-to-run code (M: H33:16, :23 per [RB]) |
| Backend (G12) | A Rust code generator library, a C compiler backend, or copy-and-patch | Own `ep9_masm`, one stream, 2 finalizers; the library only for the optional T3 | Deopt and frame formats exist once (M: H34:16, :66); unit text has 0 relocations (M: H34:17); the library's measured compile cost and no deopt value maps (M: R06:137-139; P04:327); Pure Rust, no C compiler backend for AOT (M: P11:95). Cost accepted: that code quality is ruled out for T1 and T2 (M: H34:67) |
| Entry after a deopt (G14) | Restore the baseline entry at once | Keep the optimized code until the function budget, then PIN and re-tier | "Most calls still win" (M: P13:342 per [RB]). JSC re-optimizes after 100 exits (M: JSC@f30433b25dd `Source/JavaScriptCore/runtime/OptionsList.h:401-402` per [RB]) |
| Loop OSR (G14) | Defer to a late phase | OSR into T1 early, at a `JumpLoop` poll, with no frame copy | T1 uses the caller's VM frame (M: H38:49, :53 per [RB]); only OSR into AOT code is deferred (M: P13:804 per [RB]) |
| Young generation (G15) | A moving nursery | Sticky mark bits, nothing moves | "Objects never move under live Rust pointers" (M: P03:19); a moving nursery reopens H10 and H11 (M: H10:60; H11:140) |
| Barrier (G17) | Unconditional card mark | Conditional Riptide barrier; 512 B cards only for large arrays, in the slow path | One barrier for S1 and S2 (M: H11:23, :54); 2 checks per store rejected (M: H11:56); contract frozen at M1 exit (M: H11:129) |
| Roadmap (G20) | VM -> ICs -> native AOT -> JIT + hybrid in 9 months | M2 hard interpreter gate, then T1 (also the A3 emitter), then T2; A stages kill-gated | No JIT code before the M2 speed line (M: P09:4, :36 per [MG]); T1 is the A3 emitter (M: P11:99); A4 needs T2 (M: P09:39); size 285-524 PM (M: P09:8, :327) |
| Not taken from G2 | Mutable heap numbers; typed arenas with 32-bit handles | Neither | No HeapNumber in ep9 (M: H06:52). A cell Value is the raw address, which CSS and the one-compare IC use; a reset arena does not fit GC objects (M: R20:56 per [RB]) |

## 6. Open questions

1. Does the no-Proxy run move any workload above the noise at the current head? (C1 step 0; R34 open question 2.)
2. What is the cause table at 0.614? The R34 shares (28.6%, 20.1%, 15.0%, ...) are at ratio 0.500, ad5fc8af (M: R34:3, :108); no cause table exists for 0.614 (M: [V]:152).
3. What is the V8 13.8 reference: a d8 13.8 build or a node release with 13.8? A d8 build would use pointer compression by default (D from V8@13.8.258.54 `gni/v8.gni:248-251`). This changes the memory-cap reading of G4 and G16. R35 owns it.
4. P1: can a private-name IC share the own-field handler form, and how do brand checks fit it? (G)
5. S1: how many `SLOW` hits come from dictionary receivers, and from which cause?
6. Does GC still matter on doxbee-promise after the levers? The 1.11x bound in [RB] uses the 12-07 profile; if GC time did not move, the bound is about 1 / (1 - 0.10 x 1.48) = 1.17x (D; G that GC time did not move).
7. Does Hermes mark its cards with no branch? ep9's option table lists Hermes with a card post barrier (M: H11:56); the code was not read (G).

## Checks

**Who checked what.**
- 3 map writers and 1 fact checker read the ep9 record, the engine clones and the web (read only).
- 2 architecture reviewers (Fable) gave a verdict on each item: review A on G3-G12, review B on G1, G2 and G13-G21.
- 1 adversarial verifier (Fable) re-read the cites of both reviews at the source and set the final verdicts. It could not refute the main result: the guide gives ep9 no new mechanism (M: [V]:40).

**What the verifier changed (2 of 21 labels, no change of direction).**
- G9: EP9-BETTER -> ALREADY. The guide lists a pre-compiled handler table as one of its 2 ways (M: guide.md:130), and that is what ep9 built; no ep9 measure compares derived op lists with recorded stubs (M: [MX]:77), so "better" has no recorded evidence.
- G8: ALREADY -> ALREADY + 1 gap (P1). Both reviews missed that `#x` has no IC.

**Corrections inside the round (no verdict moves; M: [V] 3.2).**
- Review A (G4) and [F]:35: node@v26.14.0 ships V8 14.6 (M: node@v26.14.0 `deps/v8/include/v8-version.h:11-14`), not the reference. The V8 13.8 reference has no pin yet, and V8's own default turns compression on for x64 and arm64 (M: V8@13.8.258.54 `gni/v8.gni:248-251`).
- Review B (G18) and [MG]:195: "GC-stress clean with AOT frames" is not "CI evidence" alone; its own cell reads PARTIAL (M: P13:931).
- Review B (G17): "no JS engine uses a card table" is true for JSC, V8 and SpiderMonkey only; ep9's table lists Hermes with a card post barrier (M: H11:56). "128 MiB" of cards is reserved address space, not committed memory (D).
- Review B (G15): the "at most 1.11x on doxbee-promise" bound uses a profile from before the levers (open question 6).
- Review B (G13, G14): the deopt core is built and tested, but its one caller is spike glue behind `spike-native` (M: `crates/ep9_vm/src/deopt.rs:1-8`), and lazy deopt is a gated part that is not built (M: H29:113). So G13, G14 and G7 are ALREADY as a design only.
- Both reviews: the R34 cause shares are at ratio 0.500 (open question 2).
- Review A (G5): the V8 1020 cite was at V8 main; at 13.8.258.54 it is `src/objects/property-details.h:247`, same value (M).
- Review A (G11): 265 `void GenerateCode(` lines in `maglev-ir.h`, not 262 (M by [V]); no effect.
- The round's brief said "Octane 1.17x" against node --jitless. 1.170 is the v8-v7 suite against node --jitless; Octane-7 is 1.967 against QuickJS (M: DL:7099).
- The inputs used 3 V8 pins (13.8.258.54, 13.8.500258 and V8 main). Every V8 cite that carries a verdict was re-read at 13.8.258.54 (M: [V]:157).

**What I re-read at the source for this report (all hold).**
- ep9 at ba6461f5: `crates/ep9_vm/src/interp/slow/private.rs:1-22`; `crates/ep9_baseline/src/lib.rs:1-16`; `crates/ep9_vm/src/exec.rs:5-12`, `:40-52`, `:70-76`; `crates/ep9_vm/src/shape.rs:1513-1530`, `:1559-1562`; `natives.rs:1637-1640`; `keyed_ic.rs:222-234`; `fuse.rs:82-86`, `:199-212`; `deopt.rs:1-8`; `object.rs:827`, `:843-848`; `ic.rs:52`, `:83-85`; `layout.rs:514-517`; DL:7086, :7091, :7092, :7097, :7099; P13:791-794, :931; P09:8, :327; P11:95, :110; H02:22, :34; H11:56; H14:105; H16:143-146, :194; H29:23, :113; H31:24-29, :130, :134, :135, :138; H38:40, :49; R06:137-139; R34:3, :108-115, :138, :146-150, :160; the tags `m0-exit`, `m1-exit`, `m2-exit` (`m2-exit` is an ancestor of the ref).
- V8@13.8.258.54: `src/execution/isolate.cc:6336-6353`; `src/ic/ic.cc:1245-1262`; `src/flags/flag-definitions.h:848-854`, `:1597-1599`; `gni/v8.gni:248-251`; `src/compiler/linkage.cc:533`; `src/objects/property-details.h:247`; `src/execution/isolate-data.h:489-490`. JSC@f30433b25dd `Source/JavaScriptCore/runtime/PureNaN.h:79-80`. node@v26.14.0 `deps/v8/include/v8-version.h:11-14`.

**My own change.** For C1 I recomputed the ai-astar bound: if the cost of `push` fell to 0, the bound is 1.38x, not 1.3x; [V] uses 1.3x for the cold-body form. The report gives 1.3-1.4x (D). No verdict changed.

**Limits.**
- Read only: no build, no run. Every gain is D or G; every cost is G.
- The R34 data is at ad5fc8af (12-07). The lever ratios (DL:7091) are Mac ratios, not VM ratios.
- Web sources of [F] were not read again (the line size of a Rust GC toolkit, blog quotes, paper titles). The JetStream driver lines were read by [V], not by me.
- ADR change logs and review records were read at the cited lines only.
- "No route" for P1 means no row in DL:6950-7102; the orchestrator's scratch routes were not read.
