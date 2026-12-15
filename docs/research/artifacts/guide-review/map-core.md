# R36 map-core: guide items G3, G4, G5, G6, G7, G19 against ep9

- Input: `guide.md` in this folder, sha256 7ab201de9c9d717c (M: shasum). Its author had no access to ep9 (M: guide.md:3). It is data to judge.
- ep9 ref: `origin/m2/m16` = ba6461f5 (M: git rev-parse). Every ep9 cite is `<path>:<line>` at that ref.
- Engine clones (read only): webkit@f30433b25dd, v8@932ddd7ca4, SpiderMonkey@ec287ddb045c (M: git log -1 in each clone).
- Marks: M = read in the named file and line. D = derived (how is said). G = guess.
- Status words: SAME, DIFFERENT, PARTIAL, ABSENT, PLANNED.

## Summary

| Item | Guide point | ep9 status | One line |
|---|---|---|---|
| G3 | one C-style call signature, 2 entry pointers, entry swap | DIFFERENT (the swap idea SAME) | one canonical VM frame for all tiers; one dispatch slot per FunctionInfo; no arity entries; no args in registers |
| G4 | NaN-box (A) or pointer compression (B) | SAME (A) | JSC NaN-box, doubles + 2^49, pointers below 2^47; B is non-goal N6 |
| G5 | 32-bit shape id header, transition tree, dictionary | SAME, 3 details DIFFERENT | no table (id = offset in shape space); AOT guards use RW cells; dictionary at 1020 keys with a linear-probe index |
| G6 | elements lattice + hole fuse | SAME (+ DICTIONARY, typed, flags) | fuse covers every prototype, so it pops more often than V8's |
| G7 | fuse byte; AOT test, JIT dependency | design SAME, build PARTIAL | GuardFuse / InvalidatingFuse decided; 1 of 11 static fuses wired; no compiled reader; lazy deopt gated |
| G19 | 5 spec traps | SAME on 5 of 5 where built | registers vs contexts, mapped arguments, effect rule, -0 guards, Latin-1/UTF-16 + rope + slice + thin; external strings not built; T2 planned |

```
 guide G3 call                          ep9 call (H14, H38)
 entry(ctx, closure, this, argc, argv)   caller pushes canonical frame on the VM stack:
   ctx in callee-saved reg                 [args reversed][this][caller fp|ret pc|callee|argc|info|new.target|context|offset][r0..]
   2 entries: checked / unchecked          callee pads missing args with undefined (one entry)
   args 0-3 in GPRs                       code gets (cx, fp) or (cx, pc, fp, acc); args stay in frame slots
 swap: JSFunction.entry (atomic)         swap: FunctionInfo.slot {kind, entry}, one plain write, isolate thread only
```

---

## G3: uniform calling convention, 2 entry points, pointer swap (guide.md:37-58)

**(1) Guide.** Every callable has one C-like signature `(ctx, closure, this, argc, argv)`, `ctx` pinned in a callee-saved register (M: guide.md:44-52). Each JSFunction holds 2 entries: `checked_entry` (arity fix) and `unchecked_fast_entry` (exact arity, first 3-4 args in registers) (M: guide.md:55-57). A tier change is an atomic swap of the entry pointer on the function object (M: guide.md:58).

**(2) ep9 record.**
- One frame for T0-T3 and both AOT kinds: header (caller fp, return pc, callee, argc, info, new.target, context, offset), then registers; args reversed, padded with undefined (M: docs/adr/H14-frames-and-dispatch.md:22, :24-30; docs/plan/02-architecture.md:171). Reason recorded: deopt and OSR become frame copies, and JIT and AOT code call each other through one path (M: H14:16; 02-architecture.md:171).
- JIT and unit frames live on the VM register stack too (placement (b)), chosen by the Spike B gate (M: H14:22, :129). T1 shares the same frame and adds no frame kind (M: docs/adr/H38-baseline-tier-t1.md:49).
- The 5 values of the guide signature are frame slots, not C arguments: callee fp-6, argc fp-5 (bit 30 = construct), receiver fp-9, arg k at fp-10-k (M: H14:27-28, :36-38; H14:127).
- Pinned registers in native code: `Cx` x28/r15, VM fp x26/r13, accumulator x0/rax, x27/r14 the unit-data register or the T1 FEEDBACK cell (M: H14:65-67; H38:50). T0 handlers take at most 4 register args `(cx, pc, fp, acc)` (M: docs/adr/H15-interpreter-dispatch.md:24, :27). T1 entry is `NativeEntry (cx, fp) -> acc` (M: H38:50).
- No JS argument is passed in a register (D: from the frame layout H14:27-28 and the entry forms above).
- Arity: no checked/unchecked pair. The callee frame has n = max(argc, parameter count) arg slots, missing ones undefined (M: H14:24-28). Reason: no adaptor frames; V8 removed its adaptor frame for +11.2% jitless (M: H14:102; docs/plan/04-execution.md:80). No ADR or plan line names a second entry (M: git grep of docs/adr and docs/plan for "arity", "fast entry", "second entry": no such design).
- Swap: one dispatch slot `{kind: u8 at 0, entry at 8}`; a call reads it; tier-up, unit load, deopt-all and PIN write one slot; no call site is patched (M: H14:69; crates/ep9_vm/src/dispatch.rs:77-80, :115-119). The slot is a cache of `select(code set, policy, session)`, and every event ends with one slot write (M: docs/plan/13-execution-modes.md:21, :300).
- Where the slot lives: the first field of `FunctionInfo`, a Rust struct (M: crates/ep9_vm/src/function_info.rs:54-57). The function object reaches it through its +24 info word (M: docs/adr/H17-object-layout.md:36; crates/ep9_vm/src/object.rs:99). FunctionInfo and its code set are shared by realms (M: docs/adr/H31-fuse-registry.md:122). So one swap acts for every closure of that function, not for one function object (D).
- Not atomic: `kind` and `entry` are `Cell`s; `install` writes entry, then kind (M: dispatch.rs:78-79, :116-119). One isolate per thread (D14) (M: docs/adr/H07-address-space-and-code-range.md:19), and T1 v1 compiles and writes on the isolate's own thread (M: H38:54). D: under these rules no other thread reads the slot, so no atomic is needed.
- T0 call fast path: reads FunctionInfo from the callee, stays hot only for an `Interp` slot; every other kind goes to the cold path (M: crates/ep9_vm/src/interp/ops.rs:440-442).
- Builtins have their own Rust ABI `fn(cx, this, args, new_target)` (M: docs/adr/H20-builtin-abi.md:24). JIT and AOT code never call it directly; they call one `extern "C"` host-call stub `(cx, fp) -> bits` that pushes the host frame (M: H20:43). D: one stub, not a trampoline per call site.
- Plan text drift: plan 06 shows `dispatch_index (u32)` on JSFunction (M: docs/plan/06-object-model-and-spec.md:44); the built FUNCTION fields are info, context, home, realm (M: H17:36), and the slot is in FunctionInfo (M: function_info.rs:57). D: the plan line predates the build.

**(3) Status.** DIFFERENT for the C signature, the 2 entries and register args (ep9 chose one shared VM frame, H14:16, :102). SAME for "one entry word that a tier change rewrites", but per FunctionInfo, not per function object, and a plain write, not an atomic one.

**(4) Measurements.**
- Spike B T0↔JIT round trip, in dispatches: placement (a) RT 19.069 [18.645, 19.672], failed the D21 rule (≤ 18); placement (b) RT 14.618 [13.999, 15.006], passed (M: H14:105, :129).
- VM-stack depth: 104,855 calls before the RangeError, node v26.13.0 10,361 (M: H14:128).
- +11.2% jitless is V8 data for adaptor-frame removal, not an ep9 run (M: H14:102 [R06]).
- No ep9 run compares args in registers with args in frame slots (G: none found in the ADRs read).

---

## G4: value representation, NaN-boxing vs pointer compression (guide.md:60-74)

**(1) Guide.** Pick one form from day one. Option A: JSC NaN-box, +2^48 offset on doubles, 48-bit raw pointers, int32 under 0xFFFE, immediates 0x02-0x0A; keep mmap below 48 bits on LA57, or mask on arm64 TBI (M: guide.md:61-68). Option B: V8 pointer compression, 4 GB cage, 31-bit Smi, 35-45% less heap (M: guide.md:70-74).

**(2) ep9 record.**
- Option A. JSC NaN-box: raw cell pointers, int32 under 0xFFFE, doubles + 2^49, `Value(NonZeroU64)`, empty/hole 0x22, every NaN purified on boxing (M: docs/adr/H06-value-encoding.md:23-30; crates/ep9_value/src/value.rs:14-39). Immediates null 0x02, false 0x06, true 0x07, undefined 0x0a (M: H06:30).
- Reasons: no HeapNumber, no pointer decode, CSS sees raw pointers, `JsResult<Value>` is 8 B in one register (M: H06:32, :52; 02-architecture.md:163). Encoded doubles start at 2^49, so CSS cannot take a double for a cell (M: H06:53).
- Empty/hole is 0x22, not JSC's 0, because 0 is the niche of `Option<Value>` and `JsResult<Value>` (M: H06:35).
- Option B is non-goal N6 in v1; goal G7 caps the memory cost instead (M: 02-architecture.md:25, :39; H06:18; 06-object-model-and-spec.md:28-30).
- One form for every tier: the value-encoding version is a unit header field; a mismatch drops native code and runs bytecode (M: H06:37).
- Guide error on the offset: JSC adds 2^49, not 2^48 (M: webkit@f30433b25dd Source/JavaScriptCore/runtime/PureNaN.h:79; Source/JavaScriptCore/runtime/JSCJSValue.h:373). ep9 uses `1 << 49` (M: value.rs:19). D: the guide's 0x0001_0000_0000_0000 matches neither.
- Pointer bound: guide says 48-bit; ep9 keeps every cage and code-range address below 2^47, checked at reserve; an isolate whose check fails is not made (M: H07:16, :24, :48). Safe on LA57 and 52-bit VA hosts (M: H07:57). SP-VA passed on 4 targets (M: H07:79).
- TBI: no ADR, plan or `ep9_platform` line names TBI (M: git grep). D: cell pointers are addresses in a cage that ep9 reserves itself (H07:33), not allocator pointers, so no tag byte comes from malloc. G: a host that tags mmap results has no named check.
- Native words in frames and cells are address + 2^49 (M: H14:34; crates/ep9_vm/src/layout.rs:261).

**(3) Status.** SAME (Option A). Option B: DIFFERENT by decision (N6).

**(4) Measurements.**
- M2 exit, G7 caps on ep9-x64 (max workload splay), all PASS (M: docs/measurements/2026-12-03-m2-exit-report.md:126-131):

| Cap | Limit | Session 1 | Session 2 |
|---|---|---|---|
| ep9 jit / node --jitless | 1.2 | 0.7468 | 0.7399 |
| ep9 jitless / node --jitless | 1.2 | 0.7470 | 0.7408 |
| ep9 jit / compressed d8 --jitless | 1.8 | 1.2152 | 1.2160 |
| ep9 jitless / compressed d8 --jitless | 1.8 | 1.2155 | 1.2176 |

- [hosted-CI] legs: vs d8 1.171 to 1.375, vs node 0.788 to 0.851 (M: same file :135-140). D: on the worst workload the compressed d8 uses about 18% to 27% less peak RSS than ep9 (1 - 1/1.2152, 1 - 1/1.375).
- V8 compression saves up to 43% of heap: V8 data (M: H06:55 [R06]).

---

## G5: object header, 32-bit shape id, transition trees, dictionary mode (guide.md:78-90)

**(1) Guide.** Header 16 B (32-bit fields) or 24 B: a 32-bit shape id into a global ShapeTable so a guard is one `cmp dword [obj], imm32`, then an out-of-line slots pointer, an elements pointer, inline slots (M: guide.md:84-88). Transition trees share shapes (M: guide.md:89). Delete or more than 128 keys moves to a SwissTable dictionary (M: guide.md:90).

**(2) ep9 record.**
- word0 is 8 B: u32 ShapeId, u8 gc_state, u8 kind, u16 flags; minimum object 16 B (M: docs/adr/H08-object-header-and-shapeid.md:23, :26-31; crates/ep9_value/src/header.rs:47-52).
- JSObject: +0 word0, +8 SLOTS or PROPS, +16 ELEMENTS, +24 fixed fields of the kind, then in-object slots (M: H17:23-27; object.rs:82-89). D: this is the guide's 24 B uncompressed form.
- ShapeId = offset into the shape space at the cage base; O(1) to the Shape (cage base + id); `shape_of` masks the object address with the 64 GiB cage alignment (M: H08:57-58, :81; H17:69; crates/ep9_vm/src/shape.rs:220, :1442-1449). D: no table array and no table load; the id is the low 32 bits of the shape address, as JSC's StructureID (M: H08:65; webkit@f30433b25dd Source/JavaScriptCore/runtime/StructureID.h:67 holds `uint32_t m_bits`).
- Guard: one u32 compare (M: H08:101; H17:123). The T0 IC key is a weak shape Value whose low 32 bits are the ShapeId (M: crates/ep9_vm/src/ic.rs:14-15; H08:70).
- AOT guard is not an immediate for most shapes: only snapshot root shapes are immediates; other ShapeIds are run-local, never in AOT text, and the guard compares an RW cell filled at first execution (M: H08:23, :33-45; docs/adr/H30-ir-fact-model.md:45). Reason: AOT text is shared per process and may be signed (M: H08:17); RW cells remove the need for deterministic transition trees (M: H08:102 [R17]). Cost: one more load through the unit-data register, and the first execution misses (M: H08:103).
- The Spike C JIT shape guard also compares with the live IC cell key, not an immediate (M: spikes/spike-c/src/emit_a64/mod.rs:991-1030). G: whether T2 uses an immediate compare; H31 allows an immediate LinkSlot at JIT finalize (M: H31:121), not built.
- Transitions: a tree, one descriptor array shared along a chain, a hash index above 8 keys, weak transitions; the same add order gives the same shape (M: H17:71, :110). Past one child, a sorted TRANSITIONS table, binary searched past 16 slots; cap 64 live transitions (M: H17:148, :184; shape.rs:231).
- Under concurrent marking: V8-style bailout worklist, no JSC nuke bit; design frozen, not built (S2b) (M: docs/adr/H21-shape-transitions.md:5, :24).
- Dictionary triggers (OM-10): a delete that is not the last (deleting the last goes back to the parent), an attribute change, some index keys, SetPrototypeOf with own properties, PreventExtensions, 1020 properties, 64 live transitions; one shared dictionary shape per (prototype, kind, extensible) (M: H17:72, :111; shape.rs:231-233, :970).
- 1020 is V8's `kMaxNumberOfDescriptors` (D: v8@932ddd7ca4 src/objects/property-details.h:242, :249 give (1 << 10) - 4). D: the guide's 128 is not V8's limit.
- Dictionary table: PROPS, scanned up to 8 entries; above 8 a PROPS_INDEXED cell (kind 84) with a linear-probing index; a delete leaves a hole; an enumeration compacts (M: H17:150). D: not a SwissTable.
- Also built: prototype mode (a unique shape per prototype), a validity cell per prototype, slack capacity read from constructor bytecode, field representation and const bits (M: H17:73, :135, :145, :146).

**(3) Status.** SAME on header form, 32-bit shape id, transition tree and dictionary fallback. DIFFERENT details: (a) no global table, the id is an offset in the shape space; (b) AOT guards on run-local shapes compare an RW cell, not an imm32 (reason H08:17, :102); (c) dictionary at 1020 keys, linear-probe index, not 128 and not SwissTable.

**(4) Measurements.**
- Transition cap 1,536 vs 64: each BENCH-SET workload moved 0.06% or less, so the cap stays 64; a 200-key map workload outside the set: 19.3% fewer instructions with 1,536 (report only) (M: H17:148).
- Sorted transition table: each BENCH-SET workload +0.12% or less; 600,000 finds in a 60-child table -14.7% (M: H17:148).
- PROPS_INDEXED: earley-boyer +0.018%; about 2M keyed lookups in a 199-key dictionary -35.0% (M: H17:150).
- A run-time slack tracker was built and dropped: richards +12.7%, deltablue +9.0% instructions (M: H17:145).
- Costs recorded: 2,048 cage slots below 2^47; prototypes never share shapes; class constructors with `extends` go to dictionary mode (M: H17:124).

---

## G6: elements kinds lattice and hole fuse (guide.md:92-99)

**(1) Guide.** PACKED/HOLEY × INT32/DOUBLE/VALUES in the shape; moves only down or right (M: guide.md:93-98). A hole read must check the prototype chain unless a global "no indexed properties on prototypes" fuse holds (M: guide.md:99).

**(2) ep9 record.**
- PACKED/HOLEY × INT32/DOUBLE/ELEMENTS, one-way, then DICTIONARY (M: docs/adr/H18-elements-kinds.md:22, :24-30; crates/ep9_vm/src/elements.rs:87-110). Reason: no tag check per element in numeric arrays (M: H18:16; 02-architecture.md:175).
- The kind is in the shape (`counts` bits 28-31), so one shape guard also fixes the storage form (M: H18:51, :71, :99).
- DOUBLE is raw f64 in an ELEMENTS_DOUBLE cell, hole NaN 0xFFF7_FFFF_FFF7_FFFF; every DOUBLE store writes the canonical NaN (M: H18:52, :55, :125; object.rs:323). INT32 and ELEMENTS keep Values, hole 0x22 (M: H18:52).
- Store side: the new kind is the join of old kind and value kind; one-way (M: H18:53; elements.rs:199, :297).
- DICTIONARY: a new element 1,024 or more past the capacity (V8 `kMaxGap`) or at 2^26 or past (M: H18:66-67; v8@932ddd7ca4 src/objects/js-objects.h:944).
- Kinds 7 and 8 (TypedArray) are storage forms outside the lattice (M: H18:85; elements.rs:95-104). SEALED and FROZEN are shape flag bits, not kinds (M: H18:87). Allocation sites keep the kind their arrays reached (M: H18:72).
- Hole fuse: static fuse 6 "no-elements prototypes" (M: H31:44; crates/ep9_vm/src/fuse.rs:207, :1050). While it holds, a hole or missing-index read stops at the receiver, and `[[Set]]` and `push` add without a chain walk (M: H31:54; crates/ep9_vm/src/property.rs:518, :2077-2085). One writer pops it in every realm; 5 callers (M: H17:75; shape.rs:1500-1511).
- Scope differs from V8: ep9 pops it when any prototype-mode object gets an index key, or when an object that may have one, a routed kind (arguments, module namespace, proxy) or a TypedArray becomes a prototype (M: shape.rs:1513-1530; H17:75). V8 pops its NoElements protector only for the initial Object, Array or String prototype of a context (M: v8@932ddd7ca4 src/execution/isolate.cc:7103-7116). D: ep9's fuse pops on more programs.

**(3) Status.** SAME (lattice, one-way, hole rule under a fuse), plus DICTIONARY, typed kinds and flag levels. Fuse scope DIFFERENT: wider than V8's.

**(4) Measurements.**
- ELEM1 instructions (mac a64): t0-* at most +0.72%, ci-v0 +0.39%, navier-stokes +7.95%, crypto +3.21% (boxing on a DOUBLE load, a cell-kind test per read) (M: H18:60).
- ELEM2: splay -12.23%; others between -0.30% and +0.39%; max RSS -1.5% to +0.8% (M: H18:76).
- One high index (`a[2**32 - 2] = 1` and others): each below 1 MiB of heap (M: H18:98). v0 took 540,606,464 B peak RSS for `a[2**26 - 1] = 1` (M: H18:39).
- JetStream sets a Proxy as `__proto__`, which pops the fuse in all 34 realms; without the Proxy about 10% on ai-astar, below noise on 7 others, 26 not measured (M: docs/research/34-jetstream-why.md:146-150).

---

## G7: fuses and watchpoints; AOT check vs JIT dependency (guide.md:101-105)

**(1) Guide.** One byte or cell per global invariant in VMContext (M: guide.md:103). AOT code tests it, `cmp byte [r14 + FUSE], 0; jne slow`, before an inlined fast path (M: guide.md:104). JIT code drops the check, registers a dependency, and a pop invalidates the code (M: guide.md:105).

**(2) ep9 record.**
- Two kinds: GuardFuse = explicit load + compare, for AOT-jitless and any code that must not deopt; InvalidatingFuse = a registered dependency, zero fast-path cost, a pop does lazy deopt of dependent frames (return-address swap) + a dispatch-slot swap, no code patch (M: H31:24-29; 02-architecture.md:188).
- Per mode: a global invariant is an InvalidatingFuse in JIT and hybrid; GuardFuse or InvalidatingFuse in AOT-jitless (M: docs/adr/H32-guard-failure-policy.md:31).
- Reasons: JS can patch prototypes, species and `then` at any time; AOT code cannot be recompiled in place (M: H31:16; 02-architecture.md:188). SpiderMonkey splits guard and invalidating fuses (M: H31:108 [R14]; SpiderMonkey@ec287ddb045c js/src/vm/GuardFuse.h:57; js/src/vm/InvalidatingFuse.h:21).
- One-way (M: H31:40, :87). 11 static fuses by stable index; 3 dynamic descriptor kinds (prototype-chain validity, constructor chain, field constness and representation) (M: H31:46, :136; fuse.rs:199-212).
- Word form: a per-realm FUSE cell (kind 83), entry i = u32 at +8 + 4i, 1 = intact; Rust reads it with `fuse::realm_intact` (M: H31:44, :123; fuse.rs:1124). Compiled read form (gated): a unit loads `RootIndex(RealmFuses)` through the isolate register, then +8 + 4i (M: H31:138). D: 2 loads and a compare, not a byte test at a fixed context offset. Reason for per realm: FunctionInfo and code are shared by realms, so JIT code never embeds a realm block address (M: H31:122).
- Build state: registry v0 built (M: H31:46-48). Only static fuse 6 is wired; the other 10 read not intact (M: fuse.rs:82-86). No compiled code depends on a fuse; no `Registry::depend` caller outside tests (M: H31:121). Until the H29 part "A4-built" proves the lazy swap of every live frame, compiled code reads a static fuse as a GuardFuse at each use and after any call (M: H31:138).
- A2 gate stub data: the unit loader installs a pick only when each fuse ref is a GuardFuse read; a dynamic fuse ref is not installable (M: H31:138).
- Fast paths with no fuse yet: RegExp exec checks `Cx::is_builtin` per call (M: H31:57); the Promise species path does not read the declared "Promise.then lookup" fuse (M: 34-jetstream-why.md:136).

**(3) Status.** Design SAME (AOT check, JIT dependency). Build PARTIAL: 1 of 11 static fuses wired, read by T0 and Rust only. JIT dependency with lazy deopt PLANNED (H29 "A4-built", by T2 in M7 or A4, M: H31:138). Word form DIFFERENT: per-realm u32 block, not a VMContext byte.

**(4) Measurements.** The JetStream fuse pop of G6 (M: 34-jetstream-why.md:146-150). No timing of a compiled fuse read exists, since no compiled code reads one (M: H31:138).

---

## G19: ECMAScript traps (guide.md:252-265)

**(1) Guide.** (a) Non-captured locals in registers, not a heap environment per call (M: guide.md:256-257). (b) Sloppy mapped `arguments` aliases parameters; make no arguments object when the name is never used (M: guide.md:258-259). (c) Any get or `a + b` may run JS, GC or change shapes; treat generic ops as having side effects unless shape-guarded (M: guide.md:260-261). (d) Check -0 and overflow in speculative int32 mul, mod, negate (M: guide.md:262-263). (e) Latin-1/UTF-16 strings with ropes and slices; O(1) charCodeAt (M: guide.md:264-265).

**(2) ep9 record.**
- (a) The scope pass puts each binding in Register, Parameter, Frame, Context, Global, GlobalLexical or Module; a Context slot only for a reason: Captured, Eval, DynamicLookup, MappedArguments (M: crates/ep9_frontend/src/scope/mod.rs:10, :492-527). Plan: a context is heap-allocated only for captured variables; `with`, direct eval and mapped sloppy arguments slow only the affected function (M: 06-object-model-and-spec.md:95).
- (b) The arguments binding exists only if used; `mapped_arguments` is set for a sloppy function with simple parameters, and then every parameter is in a context slot (M: scope/mod.rs:242-246). VM: ARGUMENTS kind 25; a mapped index reads and writes the context slot (M: crates/ep9_vm/src/arguments.rs:1-37; H17:44). Golden: sloppy `f` gets `needs-context`; strict `g` gets none (M: crates/ep9_frontend/src/bytecodegen/golden/fn-mapped-arguments.txt:1-2, :11-14; D: in `f` a closure also captures `b`).
- (c) T0 ICs never make a data handler for an accessor; accessor cases call the getter on the cold path; validity cells guard inherited cases (M: H17:125, :135, :151). Spike C IR: generic keyed load and store, calls and global loads are effects and GC points ("a getter, a setter or a proxy trap may run JS"); context-slot loads never move across an effect (M: spikes/spike-c/src/build.rs:104-106; spikes/spike-c/src/ir/mod.rs:264, :268-281). Non-goal N7: no spec deviation for speed (M: 02-architecture.md:40). T2 is planned for M7 (M: docs/plan/09-milestones.md:23; 34-jetstream-why.md:139).
- (d) T0: int32 add and sub are checked; `int32_mul` gives none on overflow or on a 0 product with a negative factor; `%` stays int32 only for a >= 0; negate goes through a double (M: crates/ep9_vm/src/interp/ops.rs:145-156, :2638-2656; crates/ep9_vm/src/interp/slow/ops_misc.rs:50). Spike C: Add and Sub guard overflow; Mul guards overflow and -0 (M: spikes/spike-c/src/ir/mod.rs:145-150; spikes/spike-c/src/emit_a64/mod.rs:1325-1338). One Math for all tiers (H36) (M: 06-object-model-and-spec.md:124).
- (e) SeqLatin1, SeqUtf16, CONS (rope, 13 units or more), SLICED (13 or more) and THIN are built; external kinds 6-7 are reserved, not built (M: docs/adr/H19-strings.md:5, :22, :28, :75). Never a Rust `String` (M: H19:22). Length is the u32 at +8, so `s.length` is one load for every kind (M: H19:29, :106). A rope flattens in place once, on index and atomize (M: H19:148). Lone surrogates force WTF-16 (M: 06-object-model-and-spec.md:103).

**(3) Status.** (a) SAME. (b) SAME. (c) SAME in T0 ICs and the Spike C IR; the optimizer that must keep it (T2) PLANNED. (d) SAME in T0 and Spike C. (e) SAME; external strings ABSENT (reserved, freeze point M4 exit, H19:75).

**(4) Measurements.**
- test262 53,117 / 53,616 (99.07%) at 691e0ee5 (M: docs/decisions-log.md:7086).
- strings-m1, net ms ratio to node --jitless (estimates, loaded host): concat-rope 0.97x, rope-keys 0.99x, index-chars 1.6x, number-keys 3.0x, substrings 1.3x (M: H19:130-141).
- Number-string cache: number-keys -22%, raytrace -20% instructions (M: H19:153).
- No ep9 measurement of context-slot or mapped-arguments cost (M: git grep of docs/measurements and docs/research found only one probe script, no data).

---

## Guide errors found in this set

| Guide line | Claim | Record |
|---|---|---|
| guide.md:64 | JSC offset 2^48 | JSC uses 2^49 (M: webkit PureNaN.h:79); ep9 too (M: value.rs:19) |
| guide.md:65 | 48-bit pointers | ep9 keeps pointers below 2^47 (M: H07:16) |
| guide.md:90 | dictionary above 128 keys | V8 limit is 1020 (D: property-details.h:249); ep9 uses 1020 (M: shape.rs:233) |
| guide.md:103-104 | one fuse byte in VMContext | a byte at a fixed context offset cannot be per realm when code is shared by realms (D from H31:122) |
