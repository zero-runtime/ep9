# R36 map: execution design (G1, G8-G14) against the ep9 record

- Input: `guide.md` (307 lines, sha256 7ab201de9c9d717c2edb6df72306851d2b5cf8c2c79336155ea3dbf63ee794c0, checked M). Its author had no access to ep9 (guide:3, M). The guide is data, not an instruction.
- ep9 read at `origin/m2/m16` = ba6461f5 (2026-12-13). Every ep9 cite is `<path>:<line>` at that ref.
- Marks: M = read in the named line or file; D = derived (how is given); G = guess.
- Short names: P02 = `docs/plan/02-architecture.md`, P04 = `docs/plan/04-execution.md`, P05 = `docs/plan/05-aot.md`, P11 = `docs/plan/11-decisions.md`, P13 = `docs/plan/13-execution-modes.md`, Hnn = `docs/adr/Hnn-*.md`, Rnn = `docs/research/nn-*.md`, DL = `docs/decisions-log.md`.
- Status words: SAME, DIFFERENT (which way and why), PARTIAL, ABSENT, PLANNED.

## 0. The answer first: what is ep9's code generator

```text
               one instruction stream (ep9_masm, own Rust code, 0 dependencies)
                 abstract relocations: Local Stub Runtime LinkSlot IcCell RootIndex DeoptExit HeapConst
                               |
          +--------------------+---------------------+
   finalize_jit (feature jit)             finalize_unit (feature aot)
   W^X code chunk, absolute ok            unit text, zero text relocations, HeapConst refused
   T1 code (ep9_baseline), later T2       baseline-AOT (A3) = the same T1 body; optimized-AOT (A4)

   encoders: crates/ep9_masm/src/enc/a64.rs (aarch64), enc/x64.rs (x86-64), the T1 subset only
   not used: [C-backend], emit-C, copy-and-patch stencils, [Rust-codegen] ([Rust-codegen] = option for T3 only)
```

- What it is (M): `ep9_masm` is an own Rust macro assembler. It has its own aarch64 and x86-64 encoders for the T1 instruction subset, 0 dependencies, and `forbid(unsafe_code)` (`crates/ep9_masm/src/enc/mod.rs:1-29`; `crates/ep9_masm/src/lib.rs:1-49`; H38:57 D9 "An own encoder inside `ep9_masm` for the T1 instruction subset (aarch64 and x86-64). 0 dependencies"; H34:62 "0 normal and build dependencies, and dep-guards check 21"). One instruction stream with abstract relocations and two finalizers (H34:23; P04:3-5). Encoder goldens are checked against [an outside assembler / disassembler] in tests only (`crates/ep9_masm/src/enc/mod.rs:1-29`, M).
- Built state (M): the crate, its encoders and both finalizers exist with tests (`crates/ep9_masm/tests/zero_text_relocations.rs:38`, the A2 gate row at P13:928). `ep9_baseline` has only the code-space path and a stub runner; the T1 translator (stage S4b) is not merged (`crates/ep9_baseline/src/lib.rs:1-27`; H38:158).
- Why, from the record:
  1. JIT code and unit code must share one deopt format and one frame format; two backends would build them twice (H34:16, M; H34:66 "Deopt and frame formats exist once", M).
  2. Unit text is read-only, may be signed, is mapped once per process, so it holds no absolute address and no text relocation (H34:17, M).
  3. [Rust-codegen] for T1/T2 costs 11-21 µs per bytecode, 2,600-5,000x template emission, and has no deopt value-location stack maps (P04:327, M).
  4. [C-backend]: JSC FTL left [C-backend] because [C-backend] took more than 75% of compile time; a [C-backend] or C AOT backend brings FMA risk and a C++ toolchain (P04:328, M; P11:95 D9 "Pure Rust ... no [C-backend] AOT backend. [Rust-codegen] stays the option for T3", M; the D9 cost cell: "a second backend with its own deopt and frame formats, FMA risk (H36) and a C++ toolchain", M).
  5. Own encoder in place of [asm-crate]: H38:57 gives the reason as a G in its own text: "an own subset costs less than a second relocation model" (M that the ADR says so; the ADR marks it G). The older plan line P04:144 says "`ep9_masm` on [asm-crate] 5.1.0 ... Own encoders come later" (M); H38:57 records that line as "a plan fix" (M), so P04:144 is stale. [asm-crate] =5.1.0 is used only in `spikes/spike-b` (H27:43, M; DL:1102 M2-[asm-crate], M).
- Cost recorded (M): "[C-backend]-level code quality is ruled out for T1 and T2" and every external reference in unit code costs a load through a register or table (H34:67).

## G1. Thesis and the value of hybrid (guide:7-19)

1. Guide (M): one engine that gives zero-warmup AOT code (mmap), IC feedback inside AOT code that lets hot code tier up into a JIT, and the same binary with the JIT off by a flag for W^X platforms.
2. ep9 record:
   - One engine, three deployment modes (JIT, AOT-jitless, hybrid). They share the bytecode ABI, frames, ICs, deopt and GC, and one optimizer; the modes differ only in fact sources and guard policy (P02:5-9, M; P05:3-8, M; P13:14 "no new compiler/IR", M; P13:27-44 the one-optimizer diagram, mode branches only in B1 fact pick, B2 guard creation, B3 finalizer, M).
   - Presets (P13:107-110, M): JIT `Opt > Baseline > Interp`; jitless `AotOpt > AotBaseline > GenInterp > Interp`; hybrid `Opt > Baseline > AotOpt > AotBaseline > Interp`.
   - JIT off: two ways. (a) Run time: a JIT build can run the jitless preset (M-R3, P13:73-81, M; `crates/ep9_vm/src/exec.rs:7-11`, M: `ExecOptions::jitless()` "every build"). (b) Build time: a build without feature `jit` cannot run the JIT preset; asking for it is an error, never a silent downgrade (`crates/ep9_vm/src/exec.rs:18`, `:72-75`, M; M-R6).
   - The jitless preset also turns off every other run-time code producer, the RegExp JIT included (P13:113-118 notes, M).
   - Hybrid value as recorded: AOT units act as the first tier and the JIT re-optimizes (R14:36-41, M). The JIT owns general peak; ep9 makes no general AOT speed claim (P05:3-8, M; P11:106 D15, M).
   - Zero-warmup start: A1 bytecode units and the code cache give cold start (H04:23 units carry eager bytecode, M; `crates/ep9_unit/src/lib.rs:20-25` cache, bunit, snapshot, M). Native unit text loads as a mapped blob or as a linked `.o` on 4 targets (P13:926-927, A2 gate rows, M).
3. Status: **SAME** (thesis and modes). Two differences in degree (D, from the lines above): (a) ep9 also lets one JIT build switch to jitless at run time, not only by a build flag; (b) ep9 records that the JIT, not AOT, owns peak, and the hybrid feedback rule is limited (see G8, G13: optimized-AOT writes budget and exit counters only, H33:23, M). R17 records a conflict with the guide's "feedback keeps flowing": [managed-runtime] never instruments [its ready-to-run] code (R17:3-24, M).
4. Measurements:
   - Spike C (2026-11-05, ef0c1ae6, M5 Max): optimized code from facts, crypto R 4.004 [3.894, 4.106] and navier-stokes R 5.006 x T0; PROFILED fact file Q = 1.001 (`docs/measurements/2026-11-05-spike-c.md:12-19`, M).
   - Outside data in the record: baseline-class AOT gives 1.6-2.8x its interpreter (P05:92, M); Static Hermes untyped AOT is at baseline-JIT speed; [PE-tool] 2.77x (R14:8-10, M).
   - The speed gap to V8 is mostly not a JIT gap: in R34, 13 workloads hold 83.6% of the log gap, from eval compile, backtracking RegExp, Promise jobs and indexOf (R34:32-34, M). The 12-09 figures (Octane 1.17x, JetStream 3.0 0.614x vs node 24.22 --jitless) come from the task brief; I did not find them in a measurement file (D: grep of `docs/measurements` found no match).

## G8. Data-driven ICs, feedback vectors, the AOT mono check (guide:109-127)

1. Guide (M): code patching does not work with AOT or W^X; keep IC state in a per-function FeedbackVector; AOT code does an inline mono check of 5 instructions (`mov eax,[rdi]; cmp eax,[rbx]; jne; mov ecx,[rbx+4]; mov rax,[rdi+rcx]`).
2. ep9 record:
   - "No code patching: IC state lives in RW data" (H16:105, M; P04:150, M; H16:23 decision, M). Reason: W^X toggle pair costs 23 ns, data ICs work in AOT code, Static Hermes uses {clazz, slot} (P02:173, M; H16:117-119, M).
   - Per-function vector: H16-Q1 filled "per function, as proposed and as built" (H16:132, M). Vector made after 8 calls (P04:116, M; P13:820, M).
   - Hit test K9: `(key as u32) == word0.shape_id`, then the handler; "One compare and one load for an own field; no shape load" (H16:65, M; `crates/ep9_vm/src/ic.rs:14-15`, M). ShapeId is u32 so "IC guard = one u32 compare" (P02:165 H8, M).
   - States: mono, then up to 4-way POLY_IC, then a megamorphic stub cache of 1,024 entries (H16:134 Q3, M; `crates/ep9_vm/src/ic.rs:1-80`, M; `crates/ep9_vm/src/stub_cache.rs`, M exists).
   - IC hit paths do not allocate or call (H16:103, M).
   - T1 form (decided, not built): the IC base is the function's FEEDBACK cell; T1 loads it 1 time per entry into a data register (x27 / r14), then each IC is 1 load (H38:51 D3, M). NL-2 (a frame slot for it) was KILLed; NL-1 (the FunctionInfo word) stays (H38:61-82, M).
   - AOT form (decided, not built): unit code reaches IC cells through the `IcCell` relocation and a register or table load (H34:23, M; H34:67, M). Baseline-AOT ICs write the shared feedback schema (H33:23, M).
   - Optimized-AOT: no IC writes; only budget and exit counters (H33:23, M).
3. Status: **SAME** in design (RW data ICs, per-function vector, one 32-bit shape compare). **PARTIAL** in build: only T0 runs data ICs today; the T1 and AOT IC code is not built (H38:158 S4b and :161 S6 not merged, M; D: no T1 translator in `crates/ep9_baseline/src/lib.rs:1-27`). One difference in detail (D, from H38:51 and H34:67): ep9's compiled IC reaches the slot through a pinned data register, not through a per-site pointer in `rbx` as the guide's sequence implies.
4. Measurements:
   - The named load is 34.3% of TS cycles; T0 walks 4 dependent loads to the IC key; the receiver side is 2 loads (H38:40, M). V8 uses 2 loads, JSC Baseline 1 (H38:38-42, M).
   - jitless `ics_only` feedback costs: navier-stokes +9.39%, richards +6.05% (P13:113-118, M). The second T0 handler table costs +36,224 B (+1.14%) (P13:119, M).

## G9. CacheIR for misses and polymorphism, an AOT CacheIR interpreter, CacheIR as the only JIT profile input (guide:128-131)

1. Guide (M): on a miss, record CacheIR stubs; pure AOT runs a precompiled handler table or a CacheIR interpreter; hybrid/JIT uses CacheIR as the only profiling input (Warp style).
2. ep9 record:
   - ep9 has "CacheIR-like op lists", but they are derived, not recorded: `ops_of(case, operation)` reads each T0 IC case and gives a fixed list of guards and one action (H16:139-194, M; `crates/ep9_vm/src/ic_ops.rs:1-25`, M; `ops_of` at `crates/ep9_vm/src/ic_ops.rs:563`, M). Decision: DL:2755 M4-PLAN-D9 / V9-D9 (M).
   - "T0 keeps its handlers and runs no list"; the list adds no RW state and no IC_LAYOUT change (H16:143, M; `crates/ep9_vm/src/ic_ops.rs:18-20`, M). The list is the shared form for JIT, AOT and facts (H16:144, M). Operands are refs, not addresses (H16:145, M). Only tests call it until a compiled tier reads it (H16:194, M).
   - JIT and AOT input: one graph builder reads bytecode + FactSnapshot (H30:24, :64, M). The FactSnapshot schema = the feedback schema (H16:36 K8, FACT_SCHEMA 2, M). One `ep9_facts::merge` for JIT and AOT is planned, not built (H30:92-98 Q4, M; P13:194 S-3, M). Snapshot on the main thread, compile off-thread (P04:55, M).
   - AOT side: an optional embedded stub corpus may serve units; the record cites [PE-tool]'s 2,367 precompiled CacheIR stubs (P04:150, M). No AOT CacheIR interpreter is in the record (D: H16, P04, P05, P13 name none; grep of `docs/plan` and `docs/adr` for "CacheIR interpreter" found none). In jitless mode the fallback is T0 itself, which is always linked (H05:22, M).
   - Engine reference for the guide's Warp claim: SpiderMonkey builds a WarpSnapshot (SpiderMonkey@ec287ddb `js/src/jit/WarpOracle.h:27`, M) and transpiles Baseline IC CacheIR to MIR (SpiderMonkey@ec287ddb `js/src/jit/WarpCacheIRTranspiler.h:21`, M).
3. Status: **DIFFERENT**. Which way and why (from the record): ep9 keeps T0's hand-written IC handlers and derives an op list from the IC state, so the IC hot path stays one compare + one load and adds no RW state (H16:65, :143, M). The JIT input is the whole FactSnapshot (feedback schema, plus PROVEN/HINTED facts in AOT), not CacheIR alone (H30:24-51, M). The precompiled stub corpus is optional (P04:150, M); a CacheIR interpreter is **ABSENT**.
4. Measurements: none in ep9 for this item (D: no measurement file names `ops_of` or CacheIR). Outside: [PE-tool] 2.77x (H16:119, M).

## G10. Shared frontend, register bytecode as the one semantic bottleneck and deopt target, selective AOT (guide:135-171)

1. Guide (M): one frontend and HIR for all modes; register bytecode is the source of truth and every deopt goes back to it; AOT only part of the code, since cold init code runs once (60-70% of code, the guide's figure).
2. ep9 record:
   - The bytecode is an ABI between BytecodeGen, T0, T1, T2, the deoptimizer and both AOT kinds (H02:16, :22, M). Register + accumulator form, V8 Ignition names, 161 opcodes since ABI 7 (H02:28-29, M). It is the deopt target of every code kind (P02:159, M).
   - Only `JumpLoop` goes backward, so every loop has a poll, which is a lazy-deopt point (H02:33 F6, M). Feedback-slot operands are in the bytecode (H02:34 F7, M).
   - Compiler, T0 and source are linked in every mode; a function can always fall back to bytecode (H05:22, :44-45, M).
   - One graph builder for JIT and AOT reads bytecode + facts (H30:64, M; P04:236-250, M).
   - Units carry eager bytecode and source; lazy compile (L1/L2) only for run-time source (H04:23, M; H35:29-40, M).
   - Selective AOT, D19: hybrid compiles the PGO hot set (b); jitless compiles all reachable functions (c), and a function whose unit text passes 8x its bytecode stays bytecode (P05:296-307, M; P11:110, M).
3. Status: **SAME**. One difference (D, from H30:24 and H02:16): ep9 has no separate shared HIR built by the frontend; the shared form is the bytecode, and the optimizer's graph is built from bytecode + facts, as in Warp.
4. Measurements:
   - Register + accumulator: "about 46% fewer dispatches than a stack VM" (P02:159, M; outside data cited there).
   - Native code is 6-19x bytecode bytes (P05:117, M; R14:11-15, M), which is why D19 keeps cold code as bytecode (D).
   - Hermes compiler is 2.4 of 6.0 MB (H05:44-45, M; outside).
   - No ep9 measure of the "runs once" share (D: none found in the files read).

## G11. CFG SSA, not sea of nodes; flat arena IR; HIR/LIR split (guide:173-178)

1. Guide (M): no sea of nodes; a flat `Vec` arena with 32-bit OpIndex; a JS-aware HIR with FrameState plus a lower LIR.
2. ep9 record:
   - T2 = "CFG SSA IR. FactSnapshot taken on the main thread, compile off-thread. Deopt and OSR" (P04:55, M). "Its own CFG SSA IR, not Sea of Nodes (V8 lesson)... Warp style" (R06:39-40, M). V8's Turboshaft replaced sea of nodes and halved compile time (R06:123, M).
   - The fact model of the IR: lattice proven / predicted{source, confidence} / unknown; ref nodes only (RootRef, IntrinsicRef, ShapeRef, CellRef, UnitConst), no raw heap constant; `Guard(kind, fact)` and `Assume(fuse)`; guard policy set in the graph builder (H30:26-51, :61, :65, M). "As built: no IR yet" (H30:53, M).
   - The crate `ep9_opt` is planned for T2, T3 and optimized-AOT (P02:245, M); it does not exist at origin/m2/m16 (D: P02:245 lists it; no `crates/ep9_opt` in the tree I read).
   - Spike C IR (throwaway, aarch64 only): "an SSA graph of one function in basic blocks"; each guard keeps frame state (bytecode offset + SSA value of each live register) (`spikes/spike-c/src/ir/mod.rs:1-44`, M). `NodeId(pub u32)`, `BlockId(pub u32)` (`:54`, `:58`, M); `Graph { nodes: Vec<Node>, blocks: Vec<Block>, ... }` (`:530-552`, M); but each `Node` holds `inputs: Vec<NodeId>` (`:485-487`, M) and each block a `Vec<NodeId>` (`:518-523`, M), so it is an index arena, not a flat operand array (D).
   - HIR/LIR split: no ADR or plan line decides it (D: grep of `docs/plan` and `docs/adr` for HIR/LIR found none).
3. Status: **PLANNED** for CFG SSA (SAME as the guide). The flat arena form and a HIR/LIR split are **ABSENT** from the record (not decided). The spike shows a 32-bit index arena with per-node `Vec` inputs (PARTIAL match, D).
4. Measurements: Spike C, with this CFG SSA IR, a linear-scan allocator and its own a64 emitter: crypto R 4.004, navier-stokes R 5.006 x T0; every guard deopts to T0 with 0 mismatches (`docs/measurements/2026-11-05-spike-c.md:12-19`, M).

## G12. Backend choice: [Rust-codegen] for all, emit-C/[C-backend] + own fast JIT, or [C-backend] + copy-and-patch (guide:180-187)

1. Guide (M): three options: (1) [Rust-codegen] for JIT and AOT; (2) emit C or [C-backend] for AOT and a custom fast JIT; (3) [C-backend] AOT with a copy-and-patch JIT.
2. ep9 record: see section 0. In short:
   - Own Rust macro assembler `ep9_masm`, one stream, two finalizers; T1 templates written in it; the same T1 body becomes baseline-AOT through `finalize_unit` (H34:23, M; H38:57, :162 S7, M; P04:67-68 "baseline-AOT reuses T1's IC paths", M; P11:99 D13 "T1 is also the A3 emitter", M).
   - No [C-backend] in JIT or AOT code (P04:181, M; H34:23, M; P11:95 D9, M). "A separate AOT compiler, a second IR or a [C-backend] path" is a rejected alternative (P13:791, M; it also cites [JVM-AOT] removal, M).
   - [Rust-codegen]: only the optional T3, shared by JIT and AOT emit (P04:56, :181, M); its compile cost "rules it out for the baseline and probably the mid tier" (R06:176, M).
   - Copy-and-patch: not chosen. The record cites [Lua-JIT-generator] only as evidence that a generated interpreter plus a template baseline pays well (R06:163, M). The generated-interpreter route is M5c, built only if K-A3 trips (P04:329-331, M). No ep9 line plans stencils (D: grep of `docs` for "copy-and-patch" or "stencil" finds only R06:163).
3. Status: **DIFFERENT**, against all 3 guide options. Why (M, record): one deopt and frame format for both code kinds (H34:16, :66); unit text with zero relocations (H34:17); [Rust-codegen] compile cost and no deopt stack maps (P04:327); [C-backend] compile time, FMA risk and a C++ toolchain (P04:328; P11:95). The guide's option (1) for T3 only is kept open (P04:56).
4. Measurements:
   - [Rust-codegen] 11-21 µs per bytecode vs template emission about 4.2 ns; about 14% slower than [C-backend] on Wasm (R06:137-142, M).
   - JSC FTL: [C-backend] took more than 75% of compile time (R06:131, M).
   - [Lua-JIT-generator]: interpreter 179% faster than [reference Lua interpreter]; its copy-and-patch baseline 33% slower than [Lua-tracing-JIT]'s optimizing JIT (R06:163, M).
   - Zero text relocations is a test (`crates/ep9_masm/tests/zero_text_relocations.rs:38`, M; A2 gate row, P13:928, M).

## G13. Modes matrix, hotness, background JIT, entry swap (guide:191-208)

1. Guide (M): modes aot / jit / hybrid; a threaded interpreter (musttail) or a copy-and-patch baseline; a background JIT at N about 500; in hybrid, AOT functions count down a hotness budget and the JIT swaps an `unchecked_fast_entry` pointer atomically.
2. ep9 record:
   - Modes: the 3 presets (P13:107-110, M); lowering classes jit 0, hybrid 1, jitless 2, with an accept list per preset (H32:93 Q6, M; P13:141-159, M). `ExecOptions` has JIT and JITLESS presets built; hybrid is a later const (`crates/ep9_vm/src/exec.rs:42-61`, M).
   - Interpreter: Rust, register + accumulator, a macro DSL with 3 expansions; release uses sibling calls `return table[op](cx, pc, fp, acc)` on every target; debug uses a match loop (H15:24-31, M). Rust `become` is not stable (R06:99-101, M), so ep9 relies on release sibling calls (D, from H15:31 and R06:109).
   - Thresholds (starting values, tuned by perf CI): vector after 8 calls; T1 at about 500 warm-up units (JSC); T2 after about 400 calls; OSR after about 100; hybrid re-tier after 1,000 calls (est.) (P04:115-119, M).
   - Hotness: samples at T0 budget polls (`LoopPoll`, `CallPoll`, `VectorMade`, `Forced`) call `TierHooks.on_hot`; the word is `FunctionInfo.tier` (H38:56 D8, M). `TierHooks { on_hot, on_osr, on_invalidate }` is built in every build (`crates/ep9_vm/src/tier.rs:1-80`, M; H38:157 S4a, M).
   - Background JIT: not in v1. "v1 compiles and writes on the isolate's own thread" (H38:54 D6, M; `crates/ep9_vm/src/tier.rs:1-80`, M: no queue). T2 is planned off-thread from a main-thread snapshot (P04:55, M). The startup delay and queue limit are open (R19:41-56 L3 CONSIDER, M; P13:744-760, M).
   - Entry swap: one dispatch slot `{kind u8, entry}` per FunctionInfo; a tier change is one slot write; no call site is patched (H14:22, M; P13:281, M; `crates/ep9_vm/src/dispatch.rs:1-12`, `:73-120`, M). The slot is a `Cell`, written entry then kind (`crates/ep9_vm/src/dispatch.rs:115-119`, M); it is not an atomic, since v1 installs on the isolate's own thread (D, from H38:54). `select(code set, policy, session)` picks the code after every event (`crates/ep9_vm/src/select.rs:1-20`, `:191`, M).
   - Hybrid flow: aot-opt, then T1 (plain T1 = instrumented), then T2 at about 1,000 budget units (est.) (H33:23-35, M). Hybrid rank puts Baseline above AotOpt (P13:110, :113-118, M). Optimized-AOT keeps a budget word and exit counters only (H33:23, M; H33:80 Q1, M).
   - One publish order: write, close (RX + icache flush), unwind info, registry entry, jitdump, then the slot last (H38:54 D6, M). T1 text and unit text are never patched (P13:838, M).
3. Status: modes **SAME**; interpreter **SAME** in kind (threaded, via sibling calls, not musttail); baseline **DIFFERENT** (masm templates, not copy-and-patch; see G12); background JIT **DIFFERENT** in v1 (T1 on the isolate thread; T2 off-thread is **PLANNED**, P04:55); entry swap **DIFFERENT** in form (one `{kind, entry}` slot plus `select()`, not a second `unchecked_fast_entry` pointer; P13:794 rejects a second word in the slot, M). Hotness budget in AOT code **PLANNED** (H33:80 Q1; A4, P05:362-372, M). Overall: **PARTIAL**.
4. Measurements: none of tier-up timing yet (D: T1 is not merged, H38:158). Related: `ics_only` costs (P13:113-118, M); the dispatch bench, sibling call 0.53-0.60 ns per dispatch vs match loop 0.69-0.80 ns (R06:107, M, a loaded machine).

## G14. Deopt rules (guide:210-222)

1. Guide (M): rule 1, a FrameStateId on every guard; rule 2, bail to the interpreter, never to optimized AOT, keep a small interpreter, use a deopt trampoline, mark the feedback slot wider and restore the entry to the AOT baseline; rule 3, defer loop OSR to a later phase.
2. ep9 record:
   - Rule 1: each exit and poll record has the pc offset, the bytecode offset (the only deopt and OSR id), value locations, the inline frame chain and an RW exit counter (H29:25-31, M). Record tags are exit, poll and call; a call return point needs a record because a lazy deopt lands there (H29:108, M). Every T1 poll and call is a lazy-deopt point (P13:833, M). Built: the H29 byte form, reader, frame rebuild, exit counters and side table, in every build (`crates/ep9_vm/src/deopt.rs:1-30`, M).
   - Rule 2: eager deopt goes Guard fails -> DeoptExit -> one shared deopt entry -> rebuild T0 frames -> bump the exit counter -> resume T0 at the bytecode offset (H29:33-36, M). Lazy deopt swaps return addresses (H29:37, M). Resume rule: T0 at the bytecode offset; resume in other code is a gated A4 part (P13:396, M; H29:113, M). The deoptimizer stays in the jitless build (P04:283-301, M). The exit record names the feedback slot of its guard, so a recompile does not make the same guard again (P13:401, M).
   - Loop guard (rule 2 widening): H32 policy. JIT: DEOPT + exit counter. Hybrid: DEOPT, then PIN + re-tier at the function budget. Jitless: SLOWPATH, or DEOPT within a budget (4 per site, 16 per function, est.), then PIN to aot-baseline (H32:23-44, M). "No deopt loops in jitless mode" (P04:254-266, M). "Deopt-only guards in jitless code" is a rejected alternative: forever deopt (P13:793, M).
   - Entry after deopt: in hybrid, the frame goes to T0 and the function keeps AotOpt, "because most calls still win"; past the function budget it is PINned and re-tier starts (P13:342 C4, M). PIN is final for the isolate in jitless (H32:91 Q4, M).
   - JIT-mode give-up (stop T2 after N deopts) is open (P13:751, M; R19:41-56 L2 ADOPT, M).
   - Rule 3 OSR: T0 -> T1 at a `JumpLoop` poll, no frame copy (H38:53 D5, M; T12 note at P13:336, M), stages S5a/S5b, not merged (H38:159-160, M). T0 -> Opt (T7, P13:336, M). Out of AOT = lazy deopt at a `JumpLoop` poll (P13 T8, M). OSR into AOT and the resume map are deferred; "Building OSR into AOT ... now" is rejected (P13:804, M).
3. Status: rule 1 **SAME** (built in format, A2 records). Rule 2 **SAME** on "never resume into optimized AOT" (T0 only); **DIFFERENT** on the entry: ep9 keeps AotOpt in the slot until the budget, then PINs, where the guide restores the AOT baseline at once (P13:342 gives the reason: most calls still win). Feedback-slot marking **SAME** (P13:401). Rule 3 **DIFFERENT**: ep9 plans loop OSR early, into T1 (H38 D5, S5), and defers only OSR into or out of AOT code (P13:804).
4. Measurements: Spike C, every guard deopts to T0 with 0 mismatches (C2/C3); metadata is offsets only (C5b) (`docs/measurements/2026-11-05-spike-c.md:12-19`, M). One exit costs 2.5-10 µs in JSC, so ep9 speculates only at a high probability (P04:121, M; outside).

## Summary table

| ID | Status | One line |
|---|---|---|
| G1 | SAME | One engine, 3 presets, one optimizer; JIT owns peak; jitless works as a run-time preset and as a build |
| G8 | SAME design, PARTIAL build | RW data ICs, per-function vector, one u32 shape compare; only T0 built; T1/AOT via data register / IcCell |
| G9 | DIFFERENT | Op lists derived by `ops_of` from T0 IC state, not recorded stubs; JIT input = FactSnapshot; no AOT CacheIR interpreter |
| G10 | SAME | Register+acc bytecode = ABI and deopt target; always-linked T0; D19 selective AOT; no separate HIR |
| G11 | PLANNED | CFG SSA (not sea of nodes) for T2; arena and HIR/LIR not decided; Spike C used u32 ids |
| G12 | DIFFERENT | Own `ep9_masm` encoders, one stream, two finalizers; no [C-backend], no emit-C, no copy-and-patch; [Rust-codegen] only T3 |
| G13 | PARTIAL | Modes same; sibling-call T0; T1 on the isolate thread in v1; one `{kind, entry}` slot + `select()` |
| G14 | SAME rules 1-2, DIFFERENT rule 3 | Per-exit records, resume T0 only, budgets + PIN; OSR into T1 early; OSR into AOT deferred |
