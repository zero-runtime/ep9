# R36 review A: guide items G3 to G12 judged against ep9

- Role: architecture reviewer A (Fable). Read only, except this file. Nothing was built or run.
- Input: `guide.md` in this folder, sha256 7ab201de9c9d717c (M: shasum). Its author had no access to ep9 (M: guide.md:3). The guide is data to judge.
- ep9 ref: `origin/m2/m16` = ba6461f5 (M: git rev-parse). Every ep9 cite is `<path>:<line>` at that ref.
- Engines read here: v8@13.8.258.54 (c6ef3038bf, the 13.8 line of the new speed target), v8@932ddd7ca4 (clone head), webkit@f30433b25dd, node@v26.14.0 (M: git rev-parse / git log in each clone).
- Other inputs read in full: `map-core.md`, `map-exec.md`, `map-gc.md`, `facts.md` (this folder).
- Marks: M = read in the named line or file by this reviewer. D = derived (the way is said). G = guess.
- Short names: Hnn = `docs/adr/Hnn-*.md`; P02, P04, P06, P11, P13 = `docs/plan/02-architecture.md`, `04-execution.md`, `06-object-model-and-spec.md`, `11-decisions.md`, `13-execution-modes.md`; R06, R34 = `docs/research/06-execution-tiers.md`, `34-jetstream-why.md`; DL = `docs/decisions-log.md`.
- Verdict words: ALREADY, EP9-BETTER, ADOPT, ADAPT, REJECT, NOT-NOW.

## 0. Result

```
 item  verdict      one line
 ----  -----------  ---------------------------------------------------------------------------
 G3    EP9-BETTER   one VM frame + one {kind, entry} slot does the guide's job; V8 also passes
                    JS args on the stack; a second entry word is a recorded reject (P13:794)
 G4    ALREADY      option A is built (2^49, P < 2^47); option B is non-goal N6 and the node
                    reference does not use it; 2 guide facts are FALSE
 G5    ALREADY      u32 shape id, tree, dictionary are built; 1 side finding (S1, measure first)
 G6    ADAPT        lattice ALREADY; the hole fuse is wider than the guide's and V8's and pops
                    in all 34 JetStream realms -> append a narrow fuse (change C1)
 G7    ALREADY      GuardFuse + InvalidatingFuse decided (H31); the guide's context byte cannot
                    work with code shared by realms
 G8    ALREADY      RW data ICs, per-function vector, one u32 compare; T1 and unit forms decided
 G9    EP9-BETTER   T0 handlers are the "pre-compiled handler table"; op lists derived, no RW
                    state; a CacheIR interpreter is REJECTED for ep9
 G10   ALREADY      bytecode = ABI and deopt target; T0 always linked; D19 selective AOT
 G11   NOT-NOW      CFG SSA is decided; storage form and IR levels are T2 ADR inputs (M7)
 G12   EP9-BETTER   one own assembler, two finalizers; the guide's 3 options each break a
                    recorded rule (D9, H34) and rest on numbers with no source
```

```
 counts: ALREADY 5 | EP9-BETTER 3 | ADAPT 1 | NOT-NOW 1 | ADOPT 0 | REJECT 0 (4 sub-points rejected inside items)

 work that comes out of this review
   C1  G6   append static fuse "no-elements initial prototypes"; measure first      -> orchestrator to route
   S1  G5   count SLOW IC hits on dictionary receivers by cause (measure only)     -> orchestrator to route
   T2  G11  2 questions for the T2 design ADR (storage form, IR levels)            -> the T2 lane at M7
   DOC G3   2 stale plan lines (P06:44, P04:53)                                    -> records lane
```

Why so few changes (D): ep9 already took most of these choices from the same engine sources, with ADRs and measurements. The guide adds no new mechanism in G3-G12. The speed gap to the reference is in built-ins and runtime code, not in these contracts (M: R34:32-34).

---

## G3. Uniform calling convention, 2 entry points, pointer swap (guide.md:37-58)

**VERDICT: EP9-BETTER.** Sub-points: C signature = other form, same aim. Second entry = REJECT. Args in registers = REJECT now. Entry swap = ALREADY.

Reason:
- The guide's aim is one call path for all code kinds with no trampoline between AOT and JIT code (M: guide.md:39). ep9 has that through one canonical VM frame for T0-T3 and both AOT kinds, so "deopt and OSR are frame copies and JIT and AOT code call each other through one path" (M: H14:16, :22). Native code is entered as `(cx, fp) -> acc` (M: H38:50).
- Frame placement is measured: placement (a) took 19.069 dispatches per T0-JIT round trip and failed the D21 rule; placement (b) took 14.618 and passed (M: H14:105, :129).
- Arity: the callee frame pads missing arguments, so there is no adaptor frame (M: H14:29, :102). A compiler that knows its callee also knows the parameter count, so it needs no second entry (D). "A second word or a list in the dispatch slot" is a recorded reject: it moves the `FI_*` offsets that native code bakes in and costs every call (M: P13:794).
- Args in registers: V8 does not do it either. "All parameters to JS calls go on the stack" (M: v8@13.8.258.54 src/compiler/linkage.cc:533). T1 keeps each register in its frame slot at each instruction boundary (M: H38:49), so a register argument would be stored at once (D). The frame layout is the H14 frozen part "frames core" (M: H38:81 names it), so a change costs a FRAME version move in every tier and unit, plus one counted rewrite (D from H38:81).
- Swap: one slot `{kind, entry}` per FunctionInfo, one write, no call-site patch (M: H14:69; `crates/ep9_vm/src/dispatch.rs:77-80`, `:116-119`; `crates/ep9_vm/src/function_info.rs:57-58`). The slot is two `Cell`s, not an atomic; T1 v1 "compiles and writes on the isolate's own thread" (M: H38:54), so no other thread reads it (D).
- Guide premise: "ABI mismatch is the #1 cause of failure" is UNSUPPORTED (M: facts.md G3.1).
- Speed target: under `--jitless` the reference runs no compiled JS, so this item moves no JetStream workload (D).

Notes for the record (no verdict change):
- Rule to write in the T2 ADR: an off-thread compile hands back a finished code object, and the publish steps and the slot write stay on the isolate thread at a poll. Then the slot stays a plain `Cell` (D from H38:54 and P04:55; G that no plan line says it yet: a grep of P13 for "thread" found no such rule).
- Docs drift: P06:44 still shows `dispatch_index (u32)` on JSFunction (M); the slot is in FunctionInfo (M: function_info.rs:57-58). P04:53 says T1a frames are on the "Native stack" (M); H38 D1 puts them on the VM register stack (M: H38:49). Docs only; records lane.

---

## G4. Value representation: NaN-boxing or pointer compression (guide.md:60-74)

**VERDICT: ALREADY** (option A). Option B = REJECT for v1 (non-goal N6).

Reason:
- ep9 uses the JSC NaN-box: raw cell pointers with P < 2^47, int32 under 0xFFFE, doubles + 2^49, one form for every tier (M: H06:23, :27-30, :37).
- Two guide facts are FALSE (M: facts.md G4.2, G4.4): JSC adds 2^49, not 2^48 (M: webkit@f30433b25dd Source/JavaScriptCore/runtime/PureNaN.h:79-80); and NaN-boxing gives no "full 64-bit address space". ep9 checks every cage and code-range address below 2^47 at reserve, and makes no isolate when the check fails (M: H07:24, :48).
- Option B: N6 says no pointer compression in v1, and G7 caps the memory cost (M: P02:25, :39; H06:18, :55-56). The node reference builds V8 without compression (M: node@v26.14.0 tools/v8_gypfiles/features.gypi:160), so option B gives nothing against the speed target (D). The G7 caps pass: max 0.747 against 1.2 and 1.2176 against 1.8 (M: map-core.md table from `docs/measurements/2026-12-03-m2-exit-report.md:126-131`; not re-read).
- The "35%-45%" saving is a top value ("up to 43%"), and the cage register is r14/x28, not r13/x19 (M: facts.md G4.9, G4.12).
- TBI caveat: a cell lives only in its own isolate's cage, which ep9 reserves itself (M: H07:50), so no tagged allocator pointer becomes a Value (D). No change.

---

## G5. Object header, 32-bit shape id, transition trees, dictionary mode (guide.md:78-90)

**VERDICT: ALREADY.** In 3 details ep9's choice is better for ep9. One side finding (S1), measure only.

Reason:
- Built: word0 = u32 ShapeId + gc_state + kind + flags; a guard is one u32 compare (M: H08:23, :27-30, :101). Transition tree, same add order gives the same shape (M: H17:110). Dictionary mode at 1020 properties (M: `crates/ep9_vm/src/shape.rs:233`).
- Detail 1: the id is an offset into the shape space, with no table load (M: H08:23). This is the JSC form (M: map-core.md G5, webkit StructureID.h:67; not re-read).
- Detail 2: the guide's `cmp dword [obj], imm32` cannot be the AOT form. AOT text is shared per process and may be signed, so it holds no run-local ShapeId; AOT guards compare an RW cell (M: H08:17, :23). Cost: one more load, and the first run of a site misses (M: H08:103). Gain: no need for deterministic transition trees (M: H08:102).
- Detail 3: the guide's "more than 128 keys" is not V8's rule. V8's limit is (1 << 10) - 4 = 1020 descriptors (M: v8@932ddd7ca4 src/objects/property-details.h:242, :249); 128 is JSC's transition length (M: webkit@f30433b25dd Source/JavaScriptCore/runtime/Structure.h:206). ep9 measured its own caps: transition cap 64 against 1,536 moved each BENCH-SET workload by 0.06% or less (M: map-core.md G5 from H17:148; not re-read).

Side finding S1 (from this reviewer, not from the guide; measure only):
- ep9 has more dictionary triggers than the guide's 2 and than V8: an attribute change, SetPrototypeOf with own properties, and PreventExtensions (M: H17:72; `crates/ep9_vm/src/object.rs:844-847`). "A non-extensible object has a dictionary shape", and a dictionary-mode receiver takes the `SLOW` IC case (M: `crates/ep9_vm/src/ic.rs:52`, `:83`). Class constructors with `extends` go to dictionary mode (M: H17:124).
- V8 13.8 keeps a fast map in these cases through transitions (M: v8@13.8.258.54 src/objects/js-objects.cc:4481, :4528 for preventExtensions, seal and freeze; :5335 for a prototype change).
- So a frozen or sealed object, and a derived class constructor, has no own-field IC hit in ep9 (D). The time cost on JetStream is not known (G): R34 has 12 workloads below 1.0 with no profile (M: R34:115).
- Ask: one counter run. Count `SLOW` hits on dictionary receivers by cause (PreventExtensions, SetPrototypeOf, attribute change, delete, size) on the JetStream list and the TS workload. Decide after the data. A fix changes the H17 row "Dictionary mode (OM-10)" and the rule of ic.rs:83, so it needs its own ADR change; it is not proposed here. Owner lane: orchestrator to route.

---

## G6. Elements kinds lattice and the hole protector (guide.md:92-99)

**VERDICT: ADAPT.** The lattice is ALREADY. The hole fuse changes scope (change C1).

Reason:
- Lattice: PACKED/HOLEY x INT32/DOUBLE/ELEMENTS, one-way, then dictionary (M: H18:22). Same as the guide.
- Fuse scope: the guide asks for a fuse on `Array.prototype` / `Object.prototype` (M: guide.md:99). ep9's static fuse 6 covers every prototype-mode object, and also pops when a routed kind (arguments, module namespace, proxy) or a TypedArray becomes a prototype (M: `crates/ep9_vm/src/shape.rs:1494-1530`, `:1559-1562`; H17:75).
- V8 13.8 pops its protector only for the initial Object, Array or String prototype (M: v8@13.8.258.54 src/execution/isolate.cc:6336-6342), and its reader also tests that the receiver's prototype is one of them (M: v8@13.8.258.54 src/ic/ic.cc:1245-1262). SpiderMonkey has 2 such realm fuses (M: SpiderMonkey@ec287ddb045c js/src/vm/RealmFuses.h:393-394).
- Effect: the JetStream harness sets a Proxy as a `__proto__`, which pops ep9's fuse; then "in all 34 realms, an array that grows by `a[i] = v` takes the slow path", and V8's protector does not pop there (M: R34:146-149; the driver lines are R34's cite, not re-read). Measured without the Proxy: about 10% on ai-astar, below the noise on 7 others, 26 not measured (M: R34:150).
- The 5 readers are unchanged at ba6461f5: `natives.rs:1637` (push), `keyed_ic.rs:232` (append), `property.rs:518`, `:532` (element add), `property.rs:2083` (index lookup) (M: git grep of `proto_index_keys(`).

### Change C1: append a narrow fuse, keep fuse 6

```
 today                                    with C1
 fuse 6 intact?  yes -> fast              fuse 6 intact?  yes -> fast                   (no new cost)
                 no  -> chain walk                        no  -> fuse 11 intact AND receiver's prototype is
                                                                 this realm's initial Array.prototype
                                                                 (or Object.prototype)?   yes -> fast
                                                                                          no  -> chain walk
 fuse 6 pops: an index key on ANY prototype, a routed kind or view as a prototype   (as today)
 fuse 11 pops: an index key on an initial Object.prototype or Array.prototype of any realm,
               or a [[Prototype]] change of an initial Array.prototype
```

1. Step 0, measure first: run the no-Proxy variant on all 34 workloads on ep9-x64. This is R34 open question 2 (M: R34:160). Cost: one VM job (G). If no workload moves by more than the noise, stop and record it.
2. Append static fuse 11 "no-elements initial prototypes". The static list is append-only, an append is a fill, and G8 never counts an append (M: H31:130, :135). The realm block stays 56 B: 8 + 4 x 12 = 56 (D from the H31:135 formula; the count pin 11 becomes 12 in the layout test, which H31:135 names as part of the fill).
3. Pop sites: `shape::note_proto_index_key` already gets the object (M: shape.rs:1508); it also pops fuse 11 when the object is a realm's initial Object.prototype or Array.prototype. `object::set_proto` pops it for an initial Array.prototype (M: object.rs:827 is the place; V8 does the same, v8@13.8.258.54 src/execution/isolate.h:1697-1699). A pop writes every realm, as fuse 6 does (M: H17:75).
4. Readers: the 5 sites above read fuse 6 first. Only when it is popped do they read fuse 11 and compare `shape::proto(shape_of(a))` (M: shape.rs:666) with the realm's `Root::ArrayPrototype` or `Root::ObjectPrototype` (M: `crates/ep9_vm/src/realm.rs:131`, `:142`). An array of another realm fails the compare and walks the chain, which is correct (D).
5. Why it is sound (D): `[[Set]]` and a hole read walk only the receiver's own chain (§10.1.9 (sub-clause 2), G: spec text not re-read). If that chain is Array.prototype -> Object.prototype -> null and neither has an index key, the walk finds nothing.
6. Records: an H31 fill row (the list and the fast-path table row 1, H31:54), a note on the H17:75 row. No frozen part is rewritten (D from H31:135).

- Touches: H31, H17 (notes); crate `ep9_vm` (`fuse.rs`, `shape.rs`, `object.rs`, `property.rs`, `keyed_ic.rs`, `natives.rs`), tests `tests::fuse`.
- Cost: 3-5 agent-days with tests and records (G).
- Gain and evidence: array growth and `push` go back to the fast path in all 34 JetStream realms (D from R34:147-148). Measured part: about 10% on ai-astar before the w8 levers (M: R34:150); the size after ARRAY-DENSE-FAST (M: DL:7091) is not known (G). The reference keeps this fast path under the same harness (M: the two V8 cites above), so C1 removes a harness effect from every comparison with V8 13.8. Real programs that use a Proxy, an arguments object or an object with an index key as a prototype keep fast arrays (D). T1 gets the gain too if its keyed-store append path uses the same gate (G).
- Risk: (a) a wrong chain test gives a wrong result where a prototype has an index setter or a read-only index; cover with `tests::fuse`, test262 (0 new), FASTDIFF and the cross-realm test. (b) Handler code drift: `grow_in_place` is in line in a hot handler, and an earlier call or panic path there cost +2 instructions per array hit (crypto +0.3% to +0.6%) (M: `crates/ep9_vm/src/keyed_ic.rs:222-229`). The new read must sit in the cold body, and the handler-diff check must read 0 changed handlers (D).
- Owner lane: orchestrator to route (object model and T0 runtime; not L3, L6, L8 or L9).

---

## G7. Fuses and watchpoints: AOT check, JIT dependency (guide.md:101-105)

**VERDICT: ALREADY** (design). The build is partial and already scheduled.

Reason:
- H31 has both kinds: GuardFuse = load + compare for AOT-jitless and any code that must not deopt; InvalidatingFuse = a registered dependency with lazy deopt and a slot swap, no code patch (M: H31:24-29). This is the guide's split (M: facts.md G7.1, G7.2 TRUE).
- The guide's form "one byte in VMContext at a fixed offset" (M: guide.md:103-104) does not fit ep9: a FunctionInfo and its code are shared by realms, so the word is per realm and code never embeds a realm block address (M: H31:122). The compiled read is `RootIndex(RealmFuses)` then the u32 at +8 + 4i (M: H31:138): 2 loads and a compare (D). JIT and hybrid code pays 0 once dependencies are live (M: H31:29).
- Build state: 1 of 11 static fuses is wired (M: `crates/ep9_vm/src/fuse.rs:82-86`, `:200-212`). Until the lazy swap of every live frame is built and tested, by T2 (M7) or A4, compiled code reads a fuse as a GuardFuse at each use (M: H31:138). So the guide adds no new work item (D).
- Note: the built-in fast paths that landed on 12-08 guard themselves with per-call tests, not with fuses (M: `crates/ep9_builtins/src/promise.rs:1090-1098`; DL:7091). That is correct for Rust code. A compiled tier that wants to drop those tests needs the fuses wired first (D); H31:138 already owns that order.

---

## G8. Data-driven ICs, feedback vectors, the AOT monomorphic check (guide.md:109-127)

**VERDICT: ALREADY** (design decided and built for T0; T1 and unit forms decided, in lane L3 and A3).

Reason:
- "IC state only in RW data; no code patching in JIT or AOT" (M: H16:23, :105). One 16-byte entry `[key | value]` per slot for T0, JIT and AOT cells (M: H16:30). Hit test: `(key as u32) == word0.shape_id`, then an int32 handler with the offset in bits 4-31: "one compare and one load for an own field" (M: H16:65). This is the guide's slot in another packing (D).
- T1 form: the IC base is the function's FEEDBACK cell, loaded once per entry into x27 / r14, then each IC is 1 load (M: H38:51). T1b adds inline ICs (M: P04:54). Unit form: `IcCell(c)` is one 8-byte word, 1 load through x27 / r14 in both finalizers (M: H38:184).
- The guide's "~4 CPU cycles" is UNSUPPORTED; its listing has 2 dependent loads (M: facts.md G8.3). ep9 has its own number for the cost that matters: the named load is 34.3% of TS cycles and T0 walks 4 dependent loads to the key (M: H38:40), which the D3 form cuts (M: H38:51).
- Optimized-AOT writes only budget and exit counters (M: H33:23), so the guide's "every AOT function fills its vector" is a recorded other choice; G13 is not in this set.
- Speed target: only T0 runs data ICs today (M: `crates/ep9_baseline/src/lib.rs:1-15`); no JetStream workload moves from this item now (D).

---

## G9. CacheIR for misses and polymorphism; AOT CacheIR interpreter; CacheIR as the only JIT input (guide.md:128-131)

**VERDICT: EP9-BETTER.** Sub-points: handler table = ALREADY. CacheIR interpreter = REJECT. One shared IC form for the optimizer = ALREADY (derived, not recorded).

Reason:
- The guide gives 2 ways for pure AOT: "a small Pre-Compiled Handler Table or lightweight CacheIR Interpreter" (M: guide.md:130). ep9's T0 handlers are the first way: fixed handler kinds compiled into the engine, and "a T0 hit stays one compare and one load" (M: H16:143, :65).
- The shared form for JIT, AOT and facts exists: `ops_of(case, operation)` maps each IC case to one fixed list, guards first, then one action. "The list adds no RW state." Operands are refs, not addresses, so one list serves both finalizers (M: H16:144-146). It covers named, keyed, global, InstanceOf, Call, BinaryOp and CompareOp cases (M: `crates/ep9_vm/src/ic_ops.rs:1-15`).
- A CacheIR interpreter would add one dispatch per op to each IC hit. SpiderMonkey's portable interpreter interprets CacheIR directly and generates no code (M: R06:135); it has no handler table of its own (G). ep9 has handlers, and the named load is already the hottest path (M: H38:40). So it is a loss for T0 (D). The record keeps the door open: "a later list reader in T0 or GenInterp is a fill" (M: H16:143).
- JIT input: one graph builder reads bytecode + FactSnapshot, and the snapshot schema is the feedback schema (M: H30:24, :64; H16:36). It also carries PROVEN and HINTED facts for AOT (M: H30:34-39), which CacheIR alone cannot carry (D). So "CacheIR as the sole input" is too narrow for a dual-mode engine (D).
- Guide facts here are TRUE (M: facts.md G9.1-G9.3); the verdict comes from fit, not from a wrong premise.
- Watch point for the T2 ADR (no action now): `ops_of` covers only the cases T0 handlers know. If T2 needs a case that T0 does not record, the fix is a new handler kind (an append, M: H16:146), not a new recording IR (D).

---

## G10. Shared frontend, register bytecode as the one semantic bottleneck and deopt target, selective AOT (guide.md:135-171)

**VERDICT: ALREADY.**

Reason:
- "The bytecode is an ABI between BytecodeGen, T0, T1, T2, the deoptimizer and both AOT kinds"; register + accumulator; "Bytecode offset = the only deopt/OSR id"; only `JumpLoop` goes backward (M: H02:16, :22, :33).
- Every build and mode links the bytecode compiler and T0 and keeps the source (M: H05:22). "A function can always fall back to bytecode" (M: H05:44).
- One graph builder for JIT and AOT (M: H30:64). ep9 has no shared HIR made by the frontend; the shared form is the bytecode plus facts (D from H30:24), which is what the guide's own picture shows at the JIT side (M: guide.md:161).
- Selective AOT is D19: hybrid compiles the PGO hot set; jitless compiles all reachable functions, with a size rule of 8x the bytecode (M: P11:110).
- Guide numbers: "60-70% runs once" is UNSUPPORTED, and "5x-10x" is low; ep9 measured 6-19x (M: facts.md G10.2, G10.3; P11:110 has the 6-19x figure).
- Speed target: R34 puts 28.6% of the JetStream log gap in code load and eval compile (M: R34:108). That is the cost of making bytecode, which this item keeps. The levers are lazy compile and the eval cache (M: R34:131-134; the eval cache half merged, DL:7092). No conflict with the guide (D).

---

## G11. CFG SSA, not sea of nodes; flat arena IR; HIR/LIR split (guide.md:173-178)

**VERDICT: NOT-NOW.** The CFG SSA part is ALREADY decided. Trigger for the rest: the start of the T2 design ADR (crate `ep9_opt`, M7).

Reason:
- Decided: T2 = "CFG SSA IR", snapshot on the main thread, compile off-thread (M: P04:55); "its own CFG SSA IR, not Sea of Nodes" (M: R06:40).
- Not decided: storage form and the number of IR levels. H30 says "There is still no IR" (M: H30:53). Spike C used u32 ids in `Vec<Node>`, with a `Vec<NodeId>` of inputs per node, one IR level, a register allocator and an emitter on it (M: `spikes/spike-c/src/ir/mod.rs:54`, `:58`, `:485-487`, `:535-537`; file list of `spikes/spike-c/src`).
- The guide's premises are weak. "2x-5x from flat storage" is UNSUPPORTED (M: facts.md G11.3). "Flat arrays in all 4 compilers" is PARTLY: Maglev nodes hold pointers (M: facts.md G11.2). And Maglev, the class ep9's T2 aims at (M: P04:55 "the Maglev ratio"), has one IR level: its nodes emit code themselves, 262 `GenerateCode` declarations (M: v8@13.8.258.54 src/maglev/maglev-ir.h, counted by git grep). So a HIR/LIR split is not a need for a mid tier (D).
- V8 13.8 fact: the top tier is still Turbofan with a sea-of-nodes front end; `turbolev` is false (M: v8@13.8.258.54 src/flags/flag-definitions.h:1597; facts.md G2.2, G2.3).
- Why not now: T2 is M7 (M: P04:55), T1 is not merged (M: `crates/ep9_baseline/src/lib.rs:1-15`), and the JetStream gap is not a JIT gap (M: R34:34). A decision today has no reader (D).

Inputs for the T2 ADR when it opens (D; cost of the note: 0 now):
1. Storage: keep u32 ids; measure operands in line (or in one shared operand pool) against the Spike C per-node `Vec`, by compile time per bytecode on the Spike C kernels. Keep frame states in a side pool so that guards share them.
2. Levels: start with one JS-level graph + register allocation + `ep9_masm` (the Spike C and Maglev form). Add a lower level only if T3 passes need it.

---

## G12. Backend choice: one shared code generator library / emit-C + own JIT / copy-and-patch (guide.md:180-187)

**VERDICT: EP9-BETTER.** Sub-points: option 1 for T1/T2 = REJECT (kept open for T3 only). Option 2's emit-C half = REJECT. Option 3 = REJECT.

Reason:
- ep9's form: `ep9_masm` emits JIT code or unit code from one instruction stream, with 2 finalizers; "No [C-backend]. [Rust-codegen] only for the optional T3" (M: H34:23). Its own encoders for the T1 subset, 0 dependencies, no `unsafe` (M: H38:57; `crates/ep9_masm/src/enc/mod.rs:1-2`). The same T1 emitter is the A3 baseline-AOT emitter (M: P11:99; P04:57).
- Why this is better for ep9: "Deopt and frame formats exist once, for JIT and unit code" (M: H34:66). Unit text has 0 relocations and no absolute address (M: H34:17, :60). Two backends "would build them twice" (M: H34:16). "A separate AOT compiler, a second IR or a [C-backend] path" is a recorded reject (M: P13:791).
- Option 1 ([Rust-codegen] for all): measured by ep9 at 11-21 us per bytecode against 4.2 ns for template emission, and it has no deopt stack map that gives value locations (M: R06:137, :139; P04:327). The guide's "sub-millisecond" is UNSUPPORTED and "built-in stack maps" is PARTLY (M: facts.md G12.2, G12.3). [Rust-codegen] stays the option for T3 (M: P04:56).
- Option 2 (emit C or [C-backend] for AOT): breaks D9 "Pure Rust ... no [C-backend] AOT backend", whose cost cell names a second backend with its own deopt and frame formats, FMA risk and a C++ toolchain (M: P11:95). JSC's FTL left [C-backend] because [C-backend] took more than 75% of compile time (M: R06:131). The JIT half of option 2 (an own macro-assembler JIT) is what ep9 builds (D). "15k LOC, under 0.2 ms" is UNSUPPORTED (M: facts.md G12.6).
- Option 3 (copy-and-patch): the stencils come from a C compiler at engine build time (M: guide.md:187 "at engine build time"; facts.md G12.7 cites [Python-JIT design note] "no runtime dependency on [C-backend]"; D: so [C-backend] is a build-time need), which D9 rules out for shipped code (D from P11:95). Stencil text also needs its own relocation model, the cost that H38 D9 avoids (M: H38:57, marked G in the ADR). The cited result is a baseline 33% slower than [Lua-tracing-JIT]'s optimizing JIT (M: R06:163); it is evidence for templates, which ep9 has (D).
- Cost recorded on ep9's side: "[C-backend]-level code quality is ruled out for T1 and T2" (M: H34:67). This is accepted; AOT makes no general peak claim (M: P11:106).
- Speed target: under `--jitless` no backend runs in the reference. The gap is in built-ins that are Rust code following the spec steps, while V8's built-ins are machine code made at build time (M: R34:34). No backend option of the guide acts on that (D). ep9's nearest lever is the optional M5c generated interpreter built by the T1 code generator (M: P04:329-331), already in the plan.

---

## Limits of this review

- Read only. No build, no run, no VM job. Every cost is a guess (G).
- Large ADR change logs and review records were not read in full; the Decision, Rules, Consequences and Open-question parts were read at the cited lines.
- The JetStream driver file is not in the tree (vendored by hash), so the Proxy lines are R34's cite, not re-read.
- The G7 memory-cap numbers and the H17:148 cap measurements are taken from `map-core.md`, not re-read.
- S1 is this reviewer's finding from the code, with no time measurement behind it.
