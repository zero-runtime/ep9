# R36 facts: fact check of the outside guide

- Input: `guide.md` (this folder), sha256 `7ab201de9c9d717c2edb6df72306851d2b5cf8c2c79336155ea3dbf63ee794c0` (prefix 7ab201de9c9d717c matches the task). The author had no repo access (guide line 3).
- Date: 2026-12-13. Role: fact checker. Read only, except this file.
- Pins: v8@13.8.258.54 (c6ef3038bf), webkit@f30433b25dd, SpiderMonkey@ec287ddb045c, node@v26.14.0, ep9 at origin/m2/m16 (ba6461f5).
- Verdicts: TRUE, FALSE (the true fact is given), PARTLY, UNSUPPORTED (no source found; numbers with no source go here).
- Marks: M = read in the named line or file. D = derived (how is said). G = guess or general knowledge, not re-read today.
- Design advice (what ep9 "should" do) is not a fact. For those lines this file checks only the facts they rest on, and says where ep9 already decided the point.

## 1. Counts and the main corrections

Claims checked: 102. TRUE 52, PARTLY 36, FALSE 3, UNSUPPORTED 11.

```
 Main corrections (guide says  ->  source says)
 ------------------------------------------------------------------------------
 G4  JSC adds 2^48 to doubles   ->  JSC adds 2^49 (since 2020-04-19); ep9 uses 2^49 too
 G4  NaN-box "full 64-bit VA"   ->  NaN-box pointers have at most 48 bits (ep9: < 2^47)
 G2  V8 "off Sea of Nodes 2025" ->  13.8 top tier is still Turbofan: SoN front end,
                                    Turboshaft back end; Turbolev is off by default
 G2  "Maglev 80%+ of hot fns"   ->  no source; the Maglev post gives no share
 G2  Hermes V1 = AOT native+JIT ->  Hermes V1 has neither yet ([Hermes-host-framework] 0.82 post);
                                    shermes and the JIT are on the static_h branch
 G4  V8 cage base in r13/x19    ->  r14 (x64) / x28 (arm64); r13/x26 = root register
 G4  heap "35%-45%" smaller     ->  V8: "up to 43%" (a top value, not a range)
 G8  AOT mono load "~4 cycles"  ->  no source; 2 dependent L1 loads = about 8-10 cycles
 G10 "60-70% runs once"         ->  no source; [dead-code-study]: about 70% of functions never run
 G10 native "5x-10x" bytecode   ->  ep9 R14 measured 6-19x (Sparkplug 6.94x)
 G15 "4 instructions"           ->  the listing has 5, and no header store
 G18 "V8 Oilpan style" pinning  ->  Oilpan skips compaction instead; V8 JS-heap
                                    scavenger pinning exists but is off by default
 G20 roadmap months 1-9         ->  ep9 already has phases 1-2 and parts of 3-4
```

Context fact for the speed target (not in the guide): node builds V8 without pointer compression by default (`v8_enable_pointer_compression%: 0`), so the node baseline uses 64-bit tagged fields. Source: node@v26.14.0 tools/v8_gypfiles/features.gypi:160, configure.py:2331 (M).

## 2. Item by item

### L3 (the note about the repo)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| L3.1 | ep9 repo is "unindexed or private" | PARTLY | The git remote origin is a public repo. "Unindexed" was not checked (no network use on the repo by rule). | an owner note (D) |

### G1 thesis and hybrid value (lines 7-19)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G1.1 | Multi-tier JITs "cannot run at peak speed" under strict W^X (L12) | PARTLY | JITs do run under W^X. V8 uses APRR/MAP_JIT on macOS arm64 ("real" W^X) and pkeys on x64. The real block is a rule that forbids new executable memory at run time. V8's answer is `--jitless`: "Disable runtime allocation of executable memory". On iOS, JIT is allowed only for approved browser-engine processes. | v8@13.8.258.54 src/common/code-memory-access.h:68,75 (M); src/flags/flag-definitions.h:837-838 (M); [iOS-vendor] "Using alternative browser engines" docs (M, web) |
| G1.2 | Hermes bytecode, [AOT-JS-compiler], Static Hermes are "pure AOT"; untyped code falls back to runtime helper calls (L13) | PARTLY | Hermes (and Hermes V1) is AOT bytecode plus an interpreter, not native AOT. The static_h README says typed input gives faster native code than untyped input. [AOT-JS-compiler] not checked. | hermes static_h README.md (M, web); [AOT-JS-compiler] (G) |
| G1.3 | Hybrid value: AOT cold start, JIT peak, one binary for both (L17-19) | PARTLY | These are goals, not facts. "Same binary ... via a feature flag" mixes run-time and build-time choice. ep9 already plans the three modes and has JIT and jitless builds. | ep9 docs/plan/13-execution-modes.md:1,42 (M) |

### G2 state-of-the-art table (lines 23-33)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G2.1 | V8: tagged values + 32-bit pointer compression, 4 GB cage | TRUE | `kPtrComprCageReservationSize = 1 << 32`. Node does not turn on compression by default (see section 1). | v8@13.8.258.54 include/v8-internal.h:181-182 (M) |
| G2.2 | V8 pipeline Ignition -> Sparkplug -> Maglev -> Turboshaft | PARTLY | In 13.8 the 4th tier is still "Turbofan": `turboshaft` = "enable TurboFan's Turboshaft phases for JS". Turbolev ("Maglev + Turboshaft combined ... instead of Turbofan") is `false` by default. | v8@13.8.258.54 src/flags/flag-definitions.h:541,1552,1597-1599 (M) |
| G2.3 | V8 "migrated off Sea of Nodes in 2025" | PARTLY | Blog, 25 Mar 2025: the JS back end and all of Wasm use Turboshaft; the builtin pipeline and the JS front end still used SoN ("being replaced by Maglev"). In 13.8 the Turboshaft graph is still built from a SoN `Schedule`. | V8 blog "Land ahoy" (M, web); v8@13.8.258.54 src/compiler/turboshaft/graph-builder.h:21-22 (M) |
| G2.4 | Turboshaft cut back-end compile time by about 50% | TRUE | Blog: "compile time got divided by 2 compared to SoN". | V8 blog "Land ahoy" (M, web) |
| G2.5 | Maglev "handles 80%+ of hot functions" | UNSUPPORTED | The Maglev post gives no share. It says Maglev is "roughly 10x slower than Sparkplug, and 10x faster than TurboFan". | V8 blog "Maglev" 2023-12-05 (M, web) |
| G2.6 | Maglev is a fast single-pass CFG SSA mid tier | PARTLY | CFG and SSA: TRUE ("SSA based approach, using a CFG"). "Single-pass" was not found in what was read. | V8 blog "Maglev" (M, web); single-pass (G) |
| G2.7 | Mutable heap numbers remove hidden allocations in number loops | PARTLY | The Feb 2025 change lets script-context slots (top-level `let`) own a HeapNumber and change it in place, with Int32 tracking. async-fs about 2.5x, JetStream2 about 1.6%. Object fields had mutable heap number boxes before. It is not a general loop fix. | V8 blog "Turbocharging V8 with mutable heap numbers" 2025-02-25 (M, web) |
| G2.8 | JSC: offset-encoded NaN-boxing | TRUE | Doubles get a 64-bit integer add of an offset (the offset value is wrong in G4, see G4.2). | webkit@f30433b25dd Source/JavaScriptCore/runtime/JSCJSValue.h:339-346 (M) |
| G2.9 | JSC pipeline LLInt -> Baseline -> DFG -> FTL (B3/Air); B3 is CFG SSA | TRUE | Four tiers named in the 2020 WebKit post. The source dirs llint, jit, dfg, ftl, b3, b3/air exist. B3 has `B3FixSSA` and `B3SSACalculator`. | WebKit blog "Speculation in JavaScriptCore" (M, web); webkit@f30433b25dd Source/JavaScriptCore/b3/ (D: file names) |
| G2.10 | JSC conservative stack scan: no handle scopes in runtime glue, no exact stack maps at each safepoint | TRUE | "The collector scans the stack conservatively." The JSC heap does not move objects ("Our collector does not move objects"), so JSC needs no pinning. B3 still records stackmaps, but for OSR exit, not for GC. | webkit@f30433b25dd Source/JavaScriptCore/heap/ConservativeRoots.h:36 (M); WebKit blog "Introducing Riptide" 2017-01-20 (M, web); b3/B3StackmapValue.h:120 (M) |
| G2.11 | SpiderMonkey: NaN-boxing | TRUE | 64-bit uses "Packed NaN boxing (or punboxing)", tag shift 47. | SpiderMonkey@ec287ddb045c js/public/Value.h:98,163 (M) |
| G2.12 | SM pipeline C++ interp -> Baseline Interp -> Baseline JIT -> Warp (Ion); MIR is CFG SSA | TRUE | Warp post names the Baseline Interpreter and Baseline JIT. The PBL doc names the C++ interpreter. Warp files are WarpBuilder, WarpOracle, WarpCacheIRTranspiler. | [SpiderMonkey-blog] Warp post (M, web); SpiderMonkey@ec287ddb045c js/src/vm/PortableBaselineInterpret.h:15-18 (M); js/src/jit/Warp*.cpp (D: file list) |
| G2.13 | SM CacheIR + Fuses; one IC IR shared by interpreter, baseline and optimizing tiers | PARTLY | Shared by the Baseline Interpreter, Baseline JIT and Warp. The C++ interpreter "does not specialize with ICs". Fuses exist (GuardFuse, InvalidatingFuse, RealmFuses, RuntimeFuses). | SpiderMonkey@ec287ddb045c js/src/vm/PortableBaselineInterpret.h:15-18 (M); js/src/vm/GuardFuse.h:18-30 (M) |
| G2.14 | Hermes V1 & Static Hermes: AOT bytecode / AOT native (shermes) + experimental device JIT | PARTLY | [Hermes-host-framework] 0.82 (2025-10-08): "Hermes V1 does not yet contain JS-to-native compilation (previously known as "Static Hermes") or the JIT compilation". Hermes V1 is the default in [Hermes-host-framework] 0.84 (2026-02-11). shermes and the JIT are on the static_h branch. | [Hermes-host-framework] blog 0.82 (M, web); [Hermes-host-framework] 0.84 post title (M, web search) |
| G2.15 | Static Hermes: native code and bytecode share one runtime, GC (Hades) and objects | TRUE | static_h README: "they can be mixed freely within one runtime". The JIT takes hot functions from bytecode and runtime code; native code is not a JIT target. Hades is "the default GC used" and compacts only one segment per full GC. | hermes static_h README.md (M, web); hermes doc/Hades.md (M, web) |
| G2.16 | Hermes: NaN-boxing | TRUE | HermesValue.h "defines the "NaN-boxing" encoding format". | hermes include/hermes/VM/HermesValue.h (M, web) |
| G2.17 | [Rust-engine-1]: Rust tagged enum + 32-bit arena handles; bytecode VM | TRUE | `#[repr(u8)] pub enum Value`, size = one word. Homogeneous arenas with "32-bit handle" keys. "[Rust-engine-1]'s VM is a stack-based bytecode interpreter." | [Rust-engine-1] repo value.rs, ARCHITECTURE.md; [Rust crate docs] [Rust-engine-1] crate 1.0.0 (M, web) |
| G2.18 | [Rust-engine-1]: hot headers split from cold properties; top-tier IR "experimental" | PARTLY | Typed arenas and side tables for rare optional data: TRUE (stated goal). [Rust-engine-1] has no JIT or optimizing IR at all. | [Rust-engine-1] repo ARCHITECTURE.md (M, web); no JIT (D: the doc names only the bytecode interpreter) |

### G3 calling convention, 2 entry points, pointer swap (lines 37-58)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G3.1 | ABI mismatch is "the #1 cause of failure" of hybrid runtimes | UNSUPPORTED | No source found. | - |
| G3.2 | Two entries per function: arity-checked and unchecked fast | TRUE | Prior art: JSC `addressForCall(ArityCheckMode)`. V8 took another path in 2021: it removed the arguments adaptor frame and the callee handles arity (about 11.2% faster calls in jitless mode on a microbenchmark). | webkit@f30433b25dd Source/JavaScriptCore/jit/JITCode.h:240 (M); V8 blog "Faster JavaScript calls" 2021-02-15 (M, web) |
| G3.3 | A tier change or deopt is "an atomic pointer swap", "zero-cost" | PARTLY | True for new calls: V8 13.8 calls go through a JSDispatchTable entry (leaptiering, on by default). Frames already running the old code still need lazy deopt. ep9 H29 does lazy deopt by return-address swap. | v8@13.8.258.54 BUILD.gn:349-350 (M), src/sandbox/js-dispatch-table.h (M: file exists); ep9 docs/adr/H29-deopt-contract.md:23 (M) |

### G4 value representation (lines 60-74)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G4.1 | A NaN leaves 51 payload bits | TRUE | "QNaN values can encode a 51-bit payload". | webkit@f30433b25dd Source/JavaScriptCore/runtime/JSCJSValue.h:326 (M) |
| G4.2 | JSC-style offset = 2^48 (0x0001_0000_0000_0000) | FALSE | JSC adds 2^49: `JSValueDoubleEncodeOffsetBit { 49 }`. The change came with BigInt32 on 2020-04-19 (b7d63250cbf). 2^48 was the older value. ep9 already uses 2^49. | webkit@f30433b25dd Source/JavaScriptCore/runtime/PureNaN.h:79-80, JSCJSValue.h:346 (M); git log -S (D); ep9 crates/ep9_value/src/lib.rs:9, docs/adr/H06-value-encoding.md:23 (M) |
| G4.3 | Pointers have top 16 bits 0x0000, so loads need no mask | TRUE | `Pointer { 0000:PPPP:PPPP:PPPP`. | webkit@f30433b25dd JSCJSValue.h:339 (M) |
| G4.4 | Option A is "for full 64-bit address space" | FALSE | NaN-box pointers have at most 48 bits (JSC). ep9 asks P < 2^47. NaN-boxing removes the 4 GB cage limit, not the 48-bit limit. | webkit@f30433b25dd JSCJSValue.h:339 (M); ep9 crates/ep9_value/src/lib.rs:7 (M) |
| G4.5 | Int32 under tag 0xFFFE, low 32 bits = the int | TRUE | "32-bit signed integers are marked with the 16-bit tag 0xFFFE." | webkit@f30433b25dd JSCJSValue.h:343,351 (M) |
| G4.6 | Immediates are small values 0x02..0x0A | TRUE | null 0x02, false 0x06, true 0x07, undefined 0x0a (and 0x04 = deleted, 0 = empty). ep9 adds empty = 0x22. | webkit@f30433b25dd JSCJSValue.h:356-359, 405 (M); ep9 crates/ep9_value/src/lib.rs:10 (M) |
| G4.7 | With LA57, hint mmap below the 48-bit line | PARTLY | Linux does not give addresses above 47 bits unless the mmap hint is above 47 bits. The default is safe; the rule is "never pass a high hint". | docs.kernel.org x86_64 5level-paging (M, web) |
| G4.8 | On ARM64 with TBI, mask the top bits | PARTLY | TBI makes the hardware ignore the top byte. The risk is tagged pointers: on Android 11+ with TBI kernels, every malloc pointer has a tag in the top byte. A GC heap from mmap has no tag; never box a malloc pointer raw. | docs.kernel.org arm64 tagged-pointers (M, web); source.android.com tagged pointers (M, web) |
| G4.9 | 4 GB cage per isolate; cage base in r13 / x19 | PARTLY | 4 GB: TRUE. V8's cage-base register is r14 (x64) and x28 (arm64); r13 and x26 are the root register. | v8@13.8.258.54 include/v8-internal.h:181 (M); src/codegen/x64/register-x64.h:311-313 (M); src/codegen/arm64/register-arm64.h:513-517 (M) |
| G4.10 | Smi = 31-bit signed, LSB 0, in 32 bits | TRUE | `kSmiShiftSize = 0, kSmiValueSize = 31`. | v8@13.8.258.54 include/v8-internal.h:100 (M) |
| G4.11 | Decompress = one `lea`, one cycle | PARTLY | V8 x64 does `movl` + `addq kPtrComprCageBaseRegister`. `leaq` is used only for an immediate. | v8@13.8.258.54 src/codegen/x64/macro-assembler-x64.cc:395-412 (M) |
| G4.12 | Heap 35%-45% smaller | PARTLY | V8 blog (2020-03-30): "reduces V8 heap size up to 43%"; renderer memory "up to 20%". 43% is the top value, not a typical range. | V8 blog "Pointer Compression in V8" (M, web) |
| G4.13 | Twice the slots per 64-byte line | TRUE | 64/4 = 16 slots vs 64/8 = 8 slots. | (D: arithmetic) |

### G5 object header, shape id, transitions, dictionary mode (lines 78-90)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G5.1 | 32-bit shape id on a 64-bit NaN-boxed engine; guard = one `cmp dword [obj], imm32` | TRUE | Prior art: the JSC cell header has a 32-bit StructureID. ep9 already has a u32 shape_id. In AOT code the shape id is not known at build time (ep9 allows ShapeId immediates only for snapshot root shapes), so the AOT guard compares with memory. | webkit@f30433b25dd Source/JavaScriptCore/runtime/JSCell.h:293, StructureID.h:67-69 (M); ep9 crates/ep9_value/src/header.rs:4 (M); ep9 docs/adr/H35-aot-unit-format.md:23 (M) |
| G5.2 | Header 16 B with 32-bit fields, 24 B uncompressed | PARTLY | The 3 fields listed add to 12 B with 32-bit fields (4+4+4), so 16 B needs padding or a flags word. V8: map + properties + elements = 12 B compressed, 24 B full. JSC: 8 B cell + 8 B butterfly = 16 B. | (D: field sizes) |
| G5.3 | Shapes in transition trees; same build order = same shape | TRUE | Standard in V8 (maps), JSC (structures), SM (shapes). | (G) |
| G5.4 | Dictionary mode on delete or on more than 128 added keys | PARTLY | Limits differ by engine. JSC: `s_maxTransitionLength = 128`. V8: keyed adds past max(12, in-object count) out-of-object fields normalize the map; at most 1020 descriptors. | webkit@f30433b25dd Source/JavaScriptCore/runtime/Structure.h:206 (M); v8@13.8.258.54 src/flags/flag-definitions.h:2755, src/objects/map-inl.h:207-216 (M); src/objects/property-details.h:242,247 (D: (1<<10)-4 = 1020) |

### G6 elements kinds and the hole protector (lines 92-99)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G6.1 | Lattice PACKED/HOLEY x INT32/DOUBLE/VALUES; moves only toward more general | TRUE | V8 kinds PACKED_SMI, HOLEY_SMI, PACKED_ELEMENTS, HOLEY_ELEMENTS, PACKED_DOUBLE, HOLEY_DOUBLE. ep9 already has H18. | v8@13.8.258.54 src/objects/elements-kind.h:108-119 (M); one-way rule (G) |
| G6.2 | A hole read must walk the prototypes unless a "no indexed props on prototype" protector holds | TRUE | V8 `NoElementsProtector`. SM `ArrayProtoHasNoIndexedPropsFuse`, `ObjectProtoHasNoIndexedPropsFuse`. | v8@13.8.258.54 src/execution/protectors.h:29 (M); SpiderMonkey@ec287ddb045c js/src/vm/RealmFuses.h:393-394 (M) |

### G7 fuses and watchpoints (lines 101-105)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G7.1 | A fuse is one byte or cell; AOT code tests it each time | TRUE | SM: "a single load and compare should suffice". The SM fuse is a `size_t` word, not a byte. | SpiderMonkey@ec287ddb045c js/src/vm/GuardFuse.h:32-33,106 (M) |
| G7.2 | JIT code skips the test, registers a dependency, and is invalidated when the fuse pops | TRUE | SM InvalidatingFuse "will invalidate a set of dependent IonScripts". ep9 H31 already has both kinds. | SpiderMonkey@ec287ddb045c js/src/vm/InvalidatingFuse.h:18-24 (M); ep9 docs/adr/H31-fuse-registry.md:24 (M) |

### G8 data-driven ICs (lines 109-127)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G8.1 | Classic JIT ICs patch code; patching does not work with AOT or W^X and "thrashes" the I-cache | PARTLY | Patching needs writable code, so it fails where no code may be written. Modern engines already use data-driven ICs: V8 runs ICs in `--jitless`; JSC has handler ICs (only the FTL lacks them); SM baseline stubs are data chains. The I-cache claim has no source. | v8@13.8.258.54 src/flags/flag-definitions.h:1054 (M); webkit@f30433b25dd Source/JavaScriptCore/runtime/Options.cpp:866 (M); I-cache (UNSUPPORTED) |
| G8.2 | Per-function FeedbackVector with a slot per site | TRUE | V8 allocates feedback vectors after 8 calls. ep9 H16: "FeedbackVector after 8 calls". | v8@13.8.258.54 src/flags/flag-definitions.h:984 (M); ep9 docs/adr/H16-ics-and-feedback.md:23 (M) |
| G8.3 | AOT monomorphic load in "~4 CPU cycles" | UNSUPPORTED | No source. In the listed code, the field load waits on the offset load, so 2 L1 loads run in series: about 8-10 cycles of latency at 4-5 cycles per L1 load on x86. The shape load and compare can overlap. 4 cycles could only be a throughput figure. | (D: dependency chain of lines 122-126) |
| G8.4 | Slot = [shape u32, offset u32, handler ptr], read field by field | PARTLY | Works for one mutator thread. If a background thread or another isolate thread rewrites the slot, the shape and offset reads can tear. ep9 H21 covers shape changes under concurrent readers. | (D: two separate loads); ep9 docs/adr/H21-shape-transitions.md:1 (M: title) |

### G9 CacheIR for misses and polymorphism (lines 128-131)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G9.1 | CacheIR ops GuardToObject, GuardShape, LoadFixedSlotResult | TRUE | All three are in the op list. | SpiderMonkey@ec287ddb045c js/src/jit/CacheIROps.yaml:85,243,2327 (M) |
| G9.2 | Pure AOT: a CacheIR interpreter or a build-time table of common stubs, no code pages | TRUE | Prior art: SM Portable Baseline Interpreter "supports executing ICs by directly interpreting CacheIR" and "does not require codegen". SM also has a fixed AOT stub corpus (CacheIRAOT). ep9 R14/H16 already cite [PE-tool]'s CacheIR stub corpus (2.77x). | SpiderMonkey@ec287ddb045c js/src/vm/PortableBaselineInterpret.h:12-24 (M); js/src/jit/CacheIRAOT.h:25,40 (M); ep9 docs/adr/H16-ics-and-feedback.md:119 (M) |
| G9.3 | CacheIR is the sole profile input to Warp | TRUE | Warp made Ion "rely solely on CacheIR data collected by the baseline tiers". | [SpiderMonkey-blog] "Warp" 2020-11-13 (M, web) |

### G10 shared front end, register bytecode, selective AOT (lines 135-171)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G10.1 | Bytecode is the one place for JS semantics and the deopt target | TRUE | Common practice. ep9: register + accumulator bytecode; deopt rebuilds a T0 frame at the bytecode offset. | ep9 docs/adr/H02-bytecode-abi.md:22 (M); docs/adr/H32-guard-failure-policy.md:39 (M) |
| G10.2 | "Up to 60-70%" of bundled JS runs only once | UNSUPPORTED | No source found. The closest data is a different measure: [dead-code-study] (2021) found about 70% of functions on a median page are never used. | [dead-code-study] arXiv 2106.08948 (M, web search summary) |
| G10.3 | Native code for init glue is 5x-10x larger than bytecode | PARTLY | ep9 R14 measured 6-19x: V8 Sparkplug 6.94x, Maglev 11.6x (19x with inlining), TurboFan 10.8-28.6x with inlining; Static Hermes untyped 10.0-14.2x, typed 3.4-4.7x. 5x-10x is low except for baseline code. | ep9 docs/research/14-dual-mode-architecture.md:154 (M) |

### G11 CFG SSA, flat arena IR, HIR/LIR (lines 173-178)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G11.1 | The newer compilers use CFG SSA, not Sea of Nodes (Turboshaft, Maglev, B3, [Rust-codegen]) | TRUE | Turboshaft and Maglev: V8 blogs. B3: SSA passes in source. [Rust-codegen]: CFG SSA with block parameters. | V8 blogs (M, web); webkit@f30433b25dd b3/ (D: B3FixSSA); [Rust-codegen] (G) |
| G11.2 | Flat arena arrays with 32-bit OpIndex, not pointer graphs | PARTLY | Turboshaft: TRUE (an `OpIndex` is "an offset from the beginning of the operations buffer ... (32bit)"). Maglev nodes hold pointers (`ValueNode* node_`), so not every compiler in the list does this. | v8@13.8.258.54 src/compiler/turboshaft/index.h:36-38,151 (M); src/maglev/maglev-ir.h:1489 (M) |
| G11.3 | Flat storage cuts JIT compile time 2x-5x | UNSUPPORTED | The V8 blog gives 2x for the whole Turboshaft change, not for the storage form alone. | V8 blog "Land ahoy" (M, web) |
| G11.4 | Two levels: JS-aware HIR, machine-level LIR | TRUE | Common practice; for example JSC B3 (SSA) then Air (machine level). | webkit@f30433b25dd Source/JavaScriptCore/b3, b3/air (D: dirs) |

### G12 back-end choice (lines 180-187)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G12.1 | [its object crate] and [its JIT crate] share all lowering code | TRUE | Same codegen crate; both crates are still in the [Rust-codegen] host repo. | [Rust crate docs] [its module crate] / [its object crate] metadata (M, web search summary) |
| G12.2 | [Rust-codegen] JIT compiles in under 1 ms | UNSUPPORTED | Depends on function size; no source. | - |
| G12.3 | [Rust-codegen] has built-in safepoint / stack-map support | PARTLY | [Rust-codegen] has "user stack maps": the [Rust-codegen] IR producer must declare GC values, and [Rust-codegen] spills them at safepoints. Docs for moving GCs were stale in 2025. No built-in deopt / frame-state support was found. | [its codegen crate] user_stack_maps.rs docs; [Rust-codegen] project chat (M, web search summary); deopt (D: not in what was read) |
| G12.4 | [Rust-codegen] has "slightly lower" vectorization than [C-backend] | PARTLY | [Rust-codegen] has no auto-vectorizer, so for loops that [C-backend] vectorizes the gap is not small. | (G) |
| G12.5 | Static Hermes emits C | TRUE | ep9 R14 measured the Static Hermes C back end. | ep9 docs/research/14-dual-mode-architecture.md:154 (M) |
| G12.6 | A custom 15k-LOC macro-assembler JIT compiles hot functions in under 0.2 ms | UNSUPPORTED | No source. Scale check: V8 13.8 Maglev is 72,673 lines in 58 .cc/.h files (all CPU dirs); Sparkplug is 10,439 lines. | (D: line count of v8@13.8.258.54 src/maglev and src/baseline) |
| G12.7 | Copy-and-patch is used by the [Python-JIT] (3.13+) and by research Lua/Wasm VMs | TRUE | [Python-JIT design note]: 3.13, off by default, "no runtime dependency on [C-backend]". The copy-and-patch paper, OOPSLA 2021 (Wasm). [Lua-JIT-generator] (Lua baseline JIT). | [Python-JIT design note] (M, web); arXiv 2011.13127 and 2411.11469 (M, web search summary) |
| G12.8 | Copy-and-patch stitches code "in microseconds" | UNSUPPORTED | No number checked. | - |

### G13 modes, hotness, background JIT, entry swap (lines 191-208)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G13.1 | Threaded interpreter with [C-compiler] `[[...::musttail]]` | TRUE | [C-compiler] has it. For Rust the matching form (`become`) is nightly only; ep9 H15 already has a nightly `become` build. | (G) [C-compiler]; ep9 docs/adr/H15-interpreter-dispatch.md:24 (M) |
| G13.2 | Tier-up after N ~ 500 calls or back edges | PARTLY | Real defaults vary: V8 13.8 Maglev 400 (1000 on Android), TurboFan 3000, OSR 500. JSC Baseline 500, DFG 1000, FTL 64000. SM Baseline JIT 100, Ion 1500. | v8@13.8.258.54 src/flags/flag-definitions.h:989-1009 (M); webkit@f30433b25dd Source/JavaScriptCore/runtime/OptionsList.h:374-383 (M); SpiderMonkey@ec287ddb045c js/src/jit/JitOptions.cpp:222,249 (M) |
| G13.3 | The optimizing JIT runs on a background thread | TRUE | All three big engines compile off-thread. | (G) |
| G13.4 | Hybrid: AOT code counts hotness and fills feedback; the JIT then swaps the entry | PARTLY | Design. ep9 H33 chose differently: optimized AOT writes only budget and exit counters, and hot functions re-tier through instrumented T1, then T2. | ep9 docs/adr/H33-aot-feedback-rule.md:23 (M) |
| G13.5 | Pure AOT mode never allocates PROT_EXEC memory | TRUE | This is the same rule as V8 `--jitless`. | v8@13.8.258.54 src/flags/flag-definitions.h:837-838 (M) |

### G14 deopt rules (lines 210-222)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G14.1 | Each guard carries a FrameState (bytecode offset + value map) | TRUE | Common practice. ep9 H29 has per-exit bytecode offset, value locations and the inline frame chain. | ep9 docs/adr/H29-deopt-contract.md:23 (M) |
| G14.2 | Bail out to the interpreter, never to optimized AOT | TRUE | Design advice, and ep9 already does it: a failed guard rebuilds a T0 frame. | ep9 docs/adr/H32-guard-failure-policy.md:39 (M) |
| G14.3 | The interpreter is about 30 KB | UNSUPPORTED | No source. | - |
| G14.4 | Deopt is the buggiest subsystem and a high share of type-confusion CVEs | PARTLY | V8 (Apr 2024): "roughly half of the bugs discovered and exploited in V8 affected one of its compilers"; most are "subtle logic issues". The cause is mostly wrong optimizer facts (a check removed, a side effect missed), not the deopt mechanism itself. | V8 blog "The V8 Sandbox" 2024-04-04 (M, web) |
| G14.5 | Count deopts and widen to stop deopt loops; add loop OSR later | TRUE | Common practice. ep9 counts exits per site and per function. | ep9 docs/adr/H32-guard-failure-policy.md:39 (M) |

### G15 nursery and inline bump allocation (lines 230-239)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G15.1 | Nursery 2-16 MB | PARTLY | A design range. Engines size the young space at run time; SM's minimum nursery is 256 KiB. | SpiderMonkey@ec287ddb045c js/src/gc/Scheduling.h:350-351 (M) |
| G15.2 | Inline allocation "in 4 instructions" | PARTLY | The listing has 5 instructions (mov, lea, cmp, ja, mov), and the header / shape stores come after them. | (D: count of guide lines 234-238) |

### G16 Immix mature space (lines 240-241)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G16.1 | Immix: 32 KB blocks, 128-byte lines | TRUE | These are the 2008 paper defaults (block = page size, line = cache line). [Rust-GC-kit] uses 256-byte lines. ep9 uses 256 KiB pages and 256-byte lines. | Purdue CS661 slides on the paper; Cornell CS6120 summary (M, web); [Rust-GC-kit] src/policy/immix/line.rs LOG_BYTES = 8 (M, web); ep9 crates/ep9_heap/src/layout.rs:30,36 (M) |
| G16.2 | Bump allocation into free lines; opportunistic evacuation; free-list mark-sweep fragments | TRUE | The paper evacuates "only if it can" find space; pinned objects never move. ep9 S0 is already a non-moving mark-region GC with bump allocation into free lines. | Cornell CS6120 summary (M, web); ep9 crates/ep9_heap/src/lib.rs:28 (M) |

### G17 card-table barrier (line 242)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G17.1 | Card table, 1 byte per 512 bytes, unconditional shift + store with no branch | TRUE | [JVM] practice: card_shift 9 (512 B), default still 512 B. [JVM] added a conditional card-mark flag because unconditional stores cause false sharing on many cores. The unconditional form marks every store, not only old-to-young ones. ep9 uses a cell-state barrier, with 512-byte cards only for large arrays. | [JVM] bug entries (M, web search summary); ep9 docs/adr/H11-barrier-and-atomics.md:38 (M) |

### G18 conservative stack scan + pinning (lines 244-248)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G18.1 | CSS + pinning is "JSC / V8 Oilpan style" | PARTLY | JSC: CSS on a heap that never moves objects, so no pinning. Oilpan: CSS for C++ objects, but it skips compaction when an atomic GC may see heap pointers on the stack, so it does not pin and move. V8's own JS heap has pin-and-move as an experiment: `conservative_stack_scanning` implies `scavenger_conservative_object_pinning` ("Objects reachable from the native stack during scavenge will be pinned and won't move"), off by default in 13.8. | WebKit blog "Riptide" (M, web); v8@13.8.258.54 src/heap/cppgc/visitor.h:58-60, src/heap/cppgc/compactor.cc:461-469 (M); src/flags/flag-definitions.h:463-488 (M) |
| G18.2 | Exact roots need Handle/Rooted everywhere; one missed handle gives a rare use-after-free | TRUE | General knowledge (SM Rooted, V8 handles). ep9 H10 chose CSS for native frames and exact roots elsewhere. | (G); ep9 docs/adr/H10-rooting.md:23 (M) |
| G18.3 | CSS cuts runtime C/Rust FFI friction "by 70%" | UNSUPPORTED | No source. | - |
| G18.4 | CSS makes AOT-via-C/[C-backend] work "trivial" | PARTLY | CSS still needs callee-saved registers spilled at GC entry (ep9 H10 says this) and must handle interior or derived pointers that C/[C-backend] code can keep. | ep9 docs/adr/H10-rooting.md:23 (M); interior pointers (D) |

### G19 spec traps (lines 252-265)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G19.1 | Keep non-escaping locals in registers, not heap scopes; else "10x slower" | PARTLY | The practice: TRUE. The 10x: no source. | (G); 10x (UNSUPPORTED) |
| G19.2 | Sloppy functions "without default/rest parameters" alias `arguments[i]` and the parameters | TRUE | The spec rule is "not strict and a simple parameter list", which also bars destructuring. Note: direct `eval` can read `arguments` with no static reference. | ECMA-262 FunctionDeclarationInstantiation (G); eval (D) |
| G19.3 | Getters, `valueOf`, `Symbol.toPrimitive`, proxies can run any code in `obj.p` or `a + b` | TRUE | Spec. | (G) |
| G19.4 | `(-0).toString()` is "0", `1/-0` is -Infinity, `-1 * 0` is -0 | TRUE | Spec. | (D: Number::multiply sign rule) |
| G19.5 | JS strings are UTF-16 code units; use Latin-1/UTF-16 + ropes + slices | TRUE | V8: SeqOneByteString, SeqTwoByteString, ConsString, SlicedString. SM: JSRope, JSLinearString. ep9 already has SeqLatin1, SeqUtf16, rope, slice, thin and external. | v8@13.8.258.54 src/objects/string.h:853,929,1007,1122 (M); SpiderMonkey@ec287ddb045c js/src/vm/StringType.h:849,950 (M); ep9 docs/adr/H19-strings.md:22 (M) |

### G20 roadmap, months 1-9 (lines 269-297)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G20.1 | ep9 should start at phase 1 (value, shapes, strings, GC, bytecode, test262) | FALSE | As a picture of ep9 today this is out of date. ep9 already has: NaN-box 2^49 (H06), u32 ShapeId (header.rs:4), CSS (H10), mark-region GC (ep9_heap), Latin-1/UTF-16/rope/slice strings (H19), register + accumulator bytecode (H02), FeedbackVector + CacheIR-like ICs (H16), fuses (H31), deopt to T0 (H32), AOT unit format (H35), T1 baseline under way (H38). test262 is about 99.07% (task context). | ep9 files named in G4-G19 rows (M); test262 (task context, not re-read) |
| G20.2 | ICs give "typically 3x-5x" over an uncached interpreter | UNSUPPORTED | No source. | - |

### G21 reading list (lines 301-308)

| ID | Claim | Verdict | True fact / note | Source (mark) |
|---|---|---|---|---|
| G21.1 | "Speculation in JavaScriptCore", WebKit blog, 2020, under its author | TRUE | 29 Jul 2020. | webkit.org/blog/10308 (M, web) |
| G21.2 | "Land ahoy: leaving the Sea of Nodes", V8 blog, March 2025, under its author | TRUE | 25 Mar 2025. | v8.dev/blog/leaving-the-sea-of-nodes (M, web) |
| G21.3 | "Maglev: V8's Fastest Optimizing JIT", V8 blog, 2023 (put under the G21.2 author alone) | PARTLY | Title "Maglev - V8's Fastest Optimizing JIT", 5 Dec 2023, 6 authors; the G21.2 author is one of them. | v8.dev/blog/maglev (M, web) |
| G21.4 | 2 named authors: "Warp: Improved JS performance in [browser]" and "CacheIR: A new approach to Inline Caching in [browser]" ([SpiderMonkey-blog] / [browser] source docs) | PARTLY | Warp post: the first named author alone, [SpiderMonkey-blog], 13 Nov 2020, title ends "in [browser] 83"; the second named author is named as a Warp developer. CacheIR post: the first named author's own blog, 25 Jan 2017, not [SpiderMonkey-blog]. The second named author is a co-author of the MPLR 2023 CacheIR paper. | [SpiderMonkey-blog] Warp post (M, web); the author's own blog (cacheir post) (M, web); MPLR 2023 DOI 10.1145/3617651.3622979 (M, web search summary) |
| G21.5 | "Static Hermes: The Next Generation of Hermes", under its author | PARTLY | The talk exists: deck "Static Hermes ([Hermes-host-framework] EU 2023 Announcement)", 9 Sep 2023. The exact title in the guide was not found. | a slide-deck site: the author's 2023 deck (M, web search summary) |
| G21.6 | "Debugging Optimized Code with Dynamic Deoptimization", PLDI 1992, under its 3 authors | TRUE | Pages 32-43, DOI 10.1145/143095.143114. | bibliography.selflanguage.org; the PLDI 1992 bibtex entry (M, web search summary) |
| G21.7 | 2 named authors, "Immix: A Mark-Region Garbage Collector with Space Efficiency, Fast Collection, and Mutator Performance", PLDI 2008 | TRUE | Title, authors and venue match. | Cornell CS6120 page; Williams course copy (M, web search summary) |
| G21.8 | "The Garbage Collection Handbook", 2nd ed., 2023, under its first author and others | TRUE | 3 authors; CRC Press 2023. | ANU repository; O'Reilly listing (M, web search summary) |

## 3. Limits of this check

- Web pages were read through a fetch tool that summarizes. Quotes marked "(M, web)" are what the tool quoted; "web search summary" means the fact came from search result text, not a full page read.
- The Immix paper PDF did not load (certificate error). The block and line sizes come from two secondary sources.
- No build, no run, no VM. Cycle and size numbers marked D are estimates, not measurements.
