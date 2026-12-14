# R35 area F: interpreter core and memory (key f-interp-gc)

Scope: Ignition (dispatch, Star, Wide, budget, handler fast paths), embedded builtins,
pointer compression, and the V8 heap (scavenger, MinorMS, marking, sweeping, LABs, write
barrier, pretenuring), each under `--jitless`. ep9 side: `crates/ep9_vm/src/interp` and
`crates/ep9_heap`. Not here: code load (B), promise/async logic (C), regexp (D),
JSON/builtins (E).

Marks: M = read in the named code line or file. D = derived (the text says how).
G = guess. V8 cites are `v8/v8@13.8.258.54 <path>:<line>`, ep9 cites are
`ep9@origin/m2/m16 <path>:<line>`. Profile numbers are from the Mac profiles in
`data/pack1/jetstream-why/mac-data/profiles/*.an.json` and `profiles.md` / `profiles-rest.md`.
Speed ratios are from the x64 VM runs in PROGRESS 7.1.

## 0. Which V8 build we compare with

The comparator is `node --jitless`. That build is not the default GN build:

| Build fact | node (gyp) | d8 GN default | Cite |
|---|---|---|---|
| Pointer compression | off | on (x64, arm64) | M node `common.gypi:80`; M v8 `gni/v8.gni:248-252` |
| Sandbox | off | on | M node `common.gypi:96` |
| Short builtin calls | on (x64) | on | M node `configure.py:2368-2369`; M v8 `BUILD.gn:616-619` |
| Allocation folding | on | on | M node `tools/v8_gypfiles/features.gypi:269-271`; M v8 `BUILD.gn:392-394` |
| Builtins PGO profile | not used | only with `v8_enable_builtins_optimization` + PC + external code space + sandbox | M v8 `BUILD.gn:707-745`; D: no PGO input found in node `tools/v8_gypfiles` (grep empty) |
| V8 worker threads | 4 | - | M node `src/node_options.h:424` |

So node `--jitless` uses 8-byte tagged fields, as ep9 does (D from the rows above). The node
26.15 on the Mac reports pointer compression 0 in `process.config` (M); node 24.22 on the VM
is G.

What `--jitless` turns off (M v8 `src/flags/flag-definitions.h:833-857`):

```
--jitless
  off: turbofan, sparkplug, maglev, track_field_types, script/function context cells (844-845)
  on : regexp_interpret_all (847)
  untouched: every heap flag (scavenger, marking, sweeping, pretenuring, inline_new)
  still machine code: bytecode handlers + all builtins (made at mksnapshot, embedded)
```

## 1. The V8 13.8 techniques

Range read for deltas: `13.6.233.17..13.8.258.54`. `src/interpreter` has 17 commits
(M `git log`), `src/heap` has 128 (M). Commits named below were checked to be in the range
(M `git merge-base --is-ancestor`).

### Interpreter group

#### T1. Handlers as build-time builtins, one dispatch table

- What: each bytecode handler is a CSA builtin built at mksnapshot time. The isolate fills a
  table of `3 x 256` code addresses from the builtins table. Dispatch is: load the next byte,
  load `table[byte]`, tail-jump. The accumulator and the bytecode offset live in machine
  registers; the register file is in the frame and register stores have no write barrier.
- Where: M v8 `src/interpreter/interpreter.h:107` (`kDispatchTableSize = kNumberOfWideVariants * 256`),
  `:111`; M `src/interpreter/interpreter.cc:344-371` (fill from builtins), `:84-110`
  (builtin index per bytecode and scale); M `src/interpreter/interpreter-assembler.cc:1285-1318`
  (Dispatch, DispatchToBytecode); M `interpreter-assembler.cc:300` and `:330`
  (`StoreFullTaggedNoWriteBarrier` for registers).
- Fast path: one indexed load plus one indirect jump per bytecode; no call frame per handler.
- --jitless: yes. The handlers are embedded builtins (D from the table fill at
  `interpreter.cc:344-371` reading the builtins table).
- 13.6 -> 13.8: no change to the table (D: none of the 17 `src/interpreter` commits touches
  `interpreter.cc` table code; the list is in section 1 header). `de7605cca6` adds a Smi check
  for jump-table entries (M subject).

#### T2. Short Star (Star0..Star15)

- What: 16 one-byte opcodes store the accumulator into r0..r15. The register is in the opcode.
  All 16 share one handler, which recovers the register from the opcode value.
- Where: M `src/interpreter/bytecodes.h:24-40` (list), `:599-614` (first/last, count 16),
  `:739-751` (IsShortStar); M `src/interpreter/bytecode-register.h:87-96` (TryToShortStar);
  M `src/interpreter/bytecode-array-builder.cc:204-211` (OutputStarRaw picks the short form);
  M `interpreter-assembler.cc:304-331` (StoreRegisterForShortStar: offset = opcode + constant);
  M `interpreter.cc:84-110` (all short Stars map to one builtin).
- Fast path: 1 byte instead of 2, no operand decode. Slow path avoided: none (Star has none);
  the gain is decode work and bytecode size.
- --jitless: yes (bytecode format and handler, D as T1).
- 13.6 -> 13.8: no change (D: no commit in the 17 touches it).

#### T3. Star lookahead

- What: 36 bytecodes (plus DebugBreak0) check, at single scale, if the next bytecode is a short Star. If so they
  do the store inline and dispatch the bytecode after it. The dispatch code is duplicated in
  both arms so each arm gets its own branch-predictor entry (comment at 1252-1255).
- Where: M `src/interpreter/bytecodes.cc:259-306` (the 36: LdaZero, LdaSmi, LdaConstant,
  GetNamedProperty, GetKeyedProperty, LdaContextSlotNoCell, Add, Sub, Mul, AddSmi, SubSmi,
  Inc, Dec, TypeOf, every Call*, Construct, CreateObjectLiteral, CreateArrayLiteral, and more);
  M `interpreter-assembler.cc:1231-1259` (StarDispatchLookahead), `:1261-1283` (InlineShortStar).
- Fast path: `Lda*/Add/Call; Star rN` costs one dispatch, not two.
- --jitless: yes (D as T1).
- 13.6 -> 13.8: the list now names the `*NoCell` context loads (D: `LdaContextSlotNoCell` is
  in the list; the NoCell bytecodes come from the ContextCells commits in T12).

#### T4. Wide and ExtraWide: a handler per scale

- What: `Wide` / `ExtraWide` read the next opcode and jump through table entry `256 + op` or
  `512 + op`. Each of those entries is its own handler built for 16-bit or 32-bit operands.
  No generic decode loop.
- Where: M `interpreter-assembler.cc:1320-1352` (DispatchWide), M
  `src/interpreter/interpreter-generator.cc:3273-3287` (Wide, ExtraWide), M
  `src/builtins/builtins.h:121-123` (wide and extra-wide handler ranges).
- Fast path: a prefixed op costs 2 dispatches, both to straight-line code.
- --jitless: yes (D as T1).
- 13.6 -> 13.8: no change (D).

#### T5. Interrupt budget weighted by bytecode size

- What: each function has a budget in its FeedbackCell. Back jumps subtract the jump distance;
  returns subtract the distance from the function start. At zero, a runtime call does the
  tiering and interrupt work.
- Where: M `interpreter-assembler.cc:1066-1080`, `:1082-1108`, `:1139-1143` (JumpBackward),
  `:1354-1377` (on return).
- --jitless: the counter runs (same handler code, D as T1). What the interrupt does under
  jitless (no tier-up; maybe feedback allocation) is G: I did not read the tiering manager.
- 13.6 -> 13.8: `ac3e6c49f9` "[maglev] Enable always_osr_from_maglev" is in the
  `src/interpreter` log (M subject); maglev is off under jitless (M flag list above).

#### T6. Runtime calls turned into inline code (InvokeIntrinsic)

- What: when the bytecode generator emits CallRuntime for an id in the intrinsics list, it
  emits `InvokeIntrinsic` instead. The handler then does the work inline or calls a builtin,
  not the C++ runtime. Example: GeneratorGetResumeMode is one field load; GeneratorClose is one
  store; AsyncFunctionAwait is a builtin call.
- Where: M `src/interpreter/interpreter-intrinsics.h:16-33` (17 intrinsics), M
  `src/interpreter/interpreter-intrinsics-generator.cc:173-182`, `:184-193`, `:201-204`;
  M `bytecode-array-builder.cc:1579-1582`; handler M `interpreter-generator.cc:1640`.
- Slow path avoided: the C++ runtime entry (frame, arguments array, handle scope).
- --jitless: yes (D as T1).
- 13.6 -> 13.8: no change (D).

#### T7. Allocation inline in handlers

- What: allocation bytecodes call small CSA allocators, not the runtime.
  - CreateClosure: `FastNewClosure` builtin when the flag bit is set, else runtime.
  - CreateFunctionContext: `FastNewFunctionContext` inline (bump in new space).
  - CreateEmptyObjectLiteral: inline.
  - CreateObjectLiteral / CreateArrayLiteral: shallow clone of the boilerplate inline.
  - CreateBlockContext / CreateCatchContext: runtime (not inline).
- Where: M `interpreter-generator.cc:2738-2783` (CreateClosure), `:2812-2822`
  (CreateFunctionContext), `:2683-2690` (CreateEmptyObjectLiteral), `:2789-2794`
  (CreateBlockContext, runtime); M `src/builtins/builtins-constructor-gen.cc:210`
  (FastNewClosure), `:391` (FastNewFunctionContext uses AllocateInNewSpace), `:625-740`
  (CreateShallowObjectLiteral, AllocateInNewSpace with a memento, no write barrier).
- --jitless: yes (builtins, D as T1).
- 13.6 -> 13.8: `CreateFunctionContextWithCells` is new (M `interpreter-generator.cc:2827`;
  `b592a780a0` M subject). It is used only with context cells, which jitless turns off (M
  `flag-definitions.h:844-845`).

#### T8. Allocation folding inside builtins and handlers

- What: when one handler or builtin allocates several objects with no call between them, the
  code generator merges them into one bump of the LAB and splits the block.
- Where: M `src/codegen/optimized-compilation-info.cc:95-101` (BYTECODE_HANDLER sets
  allocation_folding), `:103-110` (BUILTIN); M `src/compiler/pipeline.cc:1342-1348`;
  M `src/flags/flag-definitions.h:416-424`; build switch M `BUILD.gn:392-394`, node M
  `features.gypi:269-271`.
- Slow path avoided: one limit check and one possible slow call per extra object.
- --jitless: yes (it is done at build time, D).
- 13.6 -> 13.8: no change (D).

#### T9. Embedded builtins and short builtin calls

- What: builtins live in the binary (embedded blob). Short builtin calls copy the blob near the
  JIT code range so JIT code can use near calls.
- Where: M `src/execution/isolate.cc:5227-5255`, `:5257-5275` (remap returns if
  `!RequiresCodeRange()`), `:7538-7540` (`RequiresCodeRange()` is
  `kPlatformRequiresCodeRange && !jitless_`); M `src/common/globals.h:237`.
- --jitless: embedded builtins yes. Short builtin calls: no effect (D: no code range under
  jitless, so the remap returns early).
- 13.6 -> 13.8: no change (D).

#### T10. Builtins reordering by profile

- What: mksnapshot orders builtins in the blob by a call profile for i-cache locality.
- Where: M `BUILD.gn:216`, `:707-745`; M `src/snapshot/embedded/embedded-data.cc:245-275`.
- --jitless: would stay on if built in; node does not use it (D, section 0).

#### T11. Pointer compression

- What: tagged fields are 32-bit offsets from a cage base. Compress = truncate; decompress =
  base + u32. Halves pointer-heavy object size. `kPointerMultiplier` scales heap sizes.
- Where: M `src/common/ptr-compr-inl.h:84-130`; M `src/heap/heap.h:313-319`.
- --jitless: a build choice, not a mode; off in node (section 0).
- 13.6 -> 13.8: `f8d1756ac6` "Remove OnHeapAddress from Decompress", `bee269a524` "Use
  global cage when initialising from Isolate" (M subjects). No effect on node (off).

#### T12. 13.8 bytecode changes in the interpreter

- Context cells: `47d530ca25` / `38539e04a7` "Add ContextCells", `d2ab66c2a9` /
  `cd4911e5a4` "Unify context accessors", `b592a780a0` "Add ContextCells to FunctionContext"
  (M subjects). They add `*NoCell` context loads and stores. Under jitless the cells are off
  (M `flag-definitions.h:844-845`).
- String keys: `3505cd6fac` "Cache concatenated strings used as property keys" (M subject).
  The generator emits an internalizing add when the left side is a string constant and the
  result is used as a key (M `src/interpreter/bytecode-generator.cc:7552-7605`; flag
  `cache_property_key_string_adds` default true at M `flag-definitions.h:758`). Not in the
  jitless list, so it stays on (D). This is string work; area E may cover it.

### Heap group

#### T13. LAB bump allocation with no prefill

- What: each space has a linear allocation buffer (start, top, limit). Code loads top and
  limit, bumps, and calls the runtime only when the bump passes the limit. New memory is not
  pre-filled; the caller writes every field before the next GC point.
- Where: M `src/codegen/code-stub-assembler.cc:1469-1587` (AllocateRaw), `:1625-1679`;
  M `src/heap/main-allocator-inl.h:44-58` (fast path; only MSAN marks memory); M
  `src/heap/linear-allocation-area.h:20-51`; `inline_new` M `flag-definitions.h:2587`.
- --jitless: yes (D: no implication touches it).
- 13.6 -> 13.8: `ab2ba7b2d7` "early bailout on allocation slow path for new space",
  `c6017cd527` "Encapsulate original_top/limit", `ee49970a95` "Enable 8-byte aligned
  allocations", `e9cdd1f43e` "may grow hint" (M subjects).

#### T14. Scavenger: parallel semispace copy

- What: the young GC. Flip the semispaces, copy live objects from from-space to to-space or to
  old space, in parallel tasks. Dead objects cost nothing; from-space pages need no sweep.
- Where: M `src/heap/scavenger.cc:812-1066` (CollectGarbage), `:1105-1121` (task count);
  M `src/heap/scavenger.h:243` (`kMaxScavengerTasks = 8`); `parallel_scavenge` true at
  M `flag-definitions.h:2202`.
- Cost model: proportional to live young bytes plus the old-to-new slot set (D from the copy
  loop and the remembered-set visit).
- --jitless: yes (D: no implication).
- 13.6 -> 13.8: see T16 and T17.

#### T15. One extra survival before promotion (age mark)

- What: an object copied in a scavenge stays young if it is above the age mark; it is promoted
  only at its second scavenge. Short-lived chains that survive one GC die young.
- Where: M `src/heap/new-spaces-inl.h:105-123` (ShouldBePromoted); M
  `src/heap/scavenger-inl.h:200-245` (EvacuateObjectDefault: semispace copy unless
  ShouldBePromoted), `:178-183` (RememberedSetEntryNeeded).
- --jitless: yes.
- 13.6 -> 13.8: no change (D).

#### T16. Young size follows survival and throughput

- What: grow new space when bytes survived since the last growth pass its capacity; shrink
  when allocation throughput is low. 13.8 grows lazily up to the target capacity.
- Where: M `src/heap/heap.cc:3883-3897` (should_grow, should_shrink), `:3921-3938`,
  `:3943-3957`, `:3959-3967`; M `heap.cc:4965-4993` (semispace min and max), `:209-222`;
  flags M `flag-definitions.h:905-945`, `:2111-2121`.
- D: without pointer compression the max is doubled (comment in the flag block at 905-945;
  `kPointerMultiplier` at `heap.h:313-319`).
- --jitless: yes.
- 13.6 -> 13.8: `744a6d6b23` "Grow new space lazily to target capacity", `0fe6167564` "Limit
  target_capacity in FinishShrinking()" (M subjects).

#### T17. Conservative stack scan with object pinning

- What: with conservative stack scanning, the scavenger pins objects that a stack word points
  at. Their pages are quarantined (not copied) and may be promoted whole.
- Where: M `src/heap/scavenger.cc:866-900`; flags M `flag-definitions.h:463-472`
  (CSS read-only true only with direct handles, else an experimental feature), `:485`
  (`scavenger_conservative_object_pinning` false), `:515` (`scavenger_promote_quarantined_pages`).
- --jitless: not tied to jitless; off unless the build has direct handles (M flag block). For
  node G (I did not check node's direct-handle setting).
- 13.6 -> 13.8: `d928064abc` / `16d490381c` "Support selective conservative pinning",
  `1eb7d3ce47` "Remove CSS build flag", `4777806272` "Abort compaction for pages reachable
  from CSS", `787c9fba1e` "Fix CSS with MinorMS", `b7bf3dd9b8` "Concurrent sweep quarantined
  pages" (M subjects). This is the main 13.8 change in the young GC: it is the design a moving
  nursery needs when the stack is scanned conservatively, which is ep9's case.

#### T18. MinorMS: young mark-sweep with page live bytes

- What: a non-moving young GC. Markers count live bytes per page (a 128-entry cache per marker,
  flushed with atomics). At sweep, a page with 0 live bytes goes back with no walk; a full page
  can be promoted whole.
- Where: M `src/heap/minor-mark-sweep.cc:931-985` (StartSweepNewSpace: live_bytes 0 -> no
  walk), `:866-901` (ShouldMovePage: 50% threshold, max age 4); M
  `src/heap/young-generation-marking-visitor-inl.h:42-53`, `:275-289`; M
  `young-generation-marking-visitor.h:124-129`.
- --jitless: off by default in any mode (`minor_ms` false at M `flag-definitions.h:3110`).
- 13.6 -> 13.8: `708642f237` "Start MinorMS concurrent marking after minor GC if needed"
  (M subject).

#### T19. Sticky mark bits

- What: MinorMS where old objects keep their mark bits, so "young" = "not marked". The
  minor sweep visits every sticky-space page: a page with 0 live bytes from this mark takes
  SweepEmptyNewSpacePage and is not released ("there may be other live old objects", comment
  at 1000-1001); every other page goes to the sweeper (AddPage at 1007). Then it records the
  old-object size (1011-1012).
- Where: M `BUILD.gn:480` (`v8_enable_sticky_mark_bits = false`); M
  `flag-definitions.h:3134-3138`; M `minor-mark-sweep.cc:987-1026`.
- --jitless: off by default (build flag).
- This is the closest V8 design to ep9 S1 (D: same sticky-mark idea, ep9 heap.rs module doc).
- 13.6 -> 13.8: no change (D).

#### T20. Page pool

- What: freed young pages go to a pool and stay committed; a new page is taken from the pool
  first. The pool is emptied only on a memory-reducing GC.
- Where: M `src/heap/memory-allocator.cc:345-368` (Free kPool, "cached until memory reducing
  GC"), `:371` (AllocatePage kUsePool); M `src/heap/new-spaces.cc:55-66`, `:117-145`;
  `src/heap/page-pool.h`.
- --jitless: yes.
- 13.6 -> 13.8: `fa0a45e17c` "Clear page pool before memory pressure GCs", `0d6a02b5b0`
  "Postpone releasing pages in Full GC instead of MemoryAllocator" (M subjects).

#### T21. Major marking: incremental, concurrent, parallel

- What: the full GC marks while JS runs (concurrent tasks plus small steps on allocation), then
  a short final pause with parallel markers.
- Where: flags M `flag-definitions.h:2188-2240` (`incremental_marking`, `concurrent_marking`
  at 2219, `parallel_marking`); M `src/heap/concurrent-marking.cc:348`, `:645`; M
  `src/heap/incremental-marking.cc:135`, `:701`.
- --jitless: yes. With 2 pinned CPUs the background tasks share cores with JS (D).
- 13.6 -> 13.8: no main change for the scavenger path (D).

#### T22. Concurrent sweeping

- What: old pages are swept by background tasks after the full GC.
- Where: M `src/heap/sweeper.cc:769`; `concurrent_sweeping` in M `flag-definitions.h:2188-2240`.
- --jitless: yes.
- 13.6 -> 13.8: `b7bf3dd9b8` (quarantined pages, M subject).

#### T23. Write barrier by page flags, and range copies with no barrier

- What: the barrier tests a flag on the host page first (POINTERS_FROM_HERE_ARE_INTERESTING);
  only then the value page; the slow path inserts into the OLD_TO_NEW slot set. In 13.8
  `Heap::CopyRange` / `MoveRange` do a plain memmove when the host page is young and marking is
  off.
- Where: M `src/heap/heap-write-barrier-inl.h:25-50`; M `src/heap/WRITE_BARRIER.md`; M
  `src/heap/heap.cc:2052-2066` (CopyOrMoveRangeImpl, young bailout at 2062).
- --jitless: yes.
- 13.6 -> 13.8: `2c99354646` "Add young generation bailout to Heap::{Copy,Move}Range" (M).

#### T24. Allocation sites and pretenuring

- What: literal sites carry an AllocationSite; new objects get a memento; the scavenger counts
  mementos found; a site with enough survivors is marked tenured.
- Where: M `src/heap/pretenuring-handler.cc:26-96` (min 100 mementos, ratio 0.85, only when new
  space was at max capacity); `allocation_site_pretenuring` true at M `flag-definitions.h:914`.
- --jitless: tracking yes, but the interpreter literal fast path always allocates in new space
  (M `builtins-constructor-gen.cc:625-740` calls AllocateInNewSpace), so the tenure decision
  does not change where the interpreter allocates (D).
- 13.6 -> 13.8: no change (D).

## 2. ep9 now

### 2.1 Interpreter

| V8 | ep9 code | What ep9 lacks |
|---|---|---|
| T1 dispatch table | `Cx` with a 256-entry table at offset 0, handlers `(cx, pc, fp, acc) -> u64`, sibling tail calls (M `ep9@origin/m2/m16 crates/ep9_vm/src/interp/mod.rs:1-20`; dispatch at M `crates/ep9_vm/src/interp/dsl.rs:890-944`, `cx.table[*to]`) | Same shape. 256 entries, not 768. |
| T2 short Star | `Star = 0x0c`, 2 bytes with a register operand (M `crates/ep9_bytecode/src/opcodes.rs`) | No Star0..Star15. |
| T3 Star lookahead | 3 fused opcodes: GetNamedPropertyStar 0x9e, LdaCurrentContextSlotStar 0x9f, LdaContextSlotStar 0xa0 (M opcodes.rs); `star_dst` (M dsl.rs ~1580) | No general lookahead after LdaSmi, Add, Mul, Call*, etc. |
| T4 scaled handlers | `expand_scaled!` runs Wide/ExtraWide through an out-of-line generic `step::<S>` match (M dsl.rs:1242-1316); `prefix_set` gives inline bodies only to jumps and GetNamedProperty, and only on aarch64 (`PREFIXED_FAST`, M `crates/ep9_vm/src/interp/ops.rs:844-860`); x86-64 cold finish M `crates/ep9_vm/src/interp/tails.rs:45-80` | No per-scale handler for arithmetic and Smi ops. The note at ops.rs:844-860: on x86-64 the inline bodies made the Wide handler 181 instructions, not 53. |
| T5 budget | `BUDGET = 10_000`, one unit per back edge and per entry (M interp/mod.rs:72) | Nothing needed: cheaper than V8's (D: a decrement, no size math). |
| T6 intrinsics | `CallRuntime` fast body is `Flow::Cold` (M ops.rs:1681) | Every runtime id goes through the cold call, also tiny ones (GeneratorGetResumeMode, M `crates/ep9_bytecode/src/feedback.rs:316`). |
| T7 inline alloc | CreateClosure, CreateFunctionContext and the other context ops are `Flow::Cold` (M ops.rs:1746-1750) -> `slow::create_closure` / `create_context` (M `crates/ep9_vm/src/interp/slow/literal.rs:22-31`, `:52-84`) -> `object::new_function` (M `crates/ep9_vm/src/object.rs:1438-1467`). CreateEmptyObjectLiteral always cold (M `crates/ep9_vm/src/literal_site.rs:345-350`, ops.rs:1727). Object/array literal clone has a fast path (M literal_site.rs) | No T0 fast path for closures, function contexts, `{}`. |
| T8 folding | `new_slot_object` makes 2 allocations, a slots cell and the object (M object.rs:1738-1762) | No one-bump pair. |
| T9-T11 | NaN-boxed 8-byte Value; Rust code, no blob (M `crates/ep9_value/src/lib.rs`) | Nothing to copy for node --jitless (section 0). |

Measured (Mac profiles, self % of samples unless "incl"):

```
crypto        Star 15.9  Ldar 14.5  Wide 6.0  ExtraWide 2.7  Mov 0.7   (T0 = 99.6% of run)
js-tokens     Wide 2.9   Star 0.9
UniPoker      Star 1.7   Ldar 1.0   ExtraWide 0.9   (dispatch class 31.5%)
splay         Ldar 3.1   Star 1.9   ExtraWide 0.4   (T0 73.2%)
OfflineAsm    Wide 1.1
doxbee-async  new_function 5.8 incl, call_runtime 36.8 incl (await is inside it: area C)
doxbee-prom   new_function 9.2 incl
```

M: summed from the `self` and `inclusive` lists of the `*.an.json` files; crypto line also in
`profiles.md` section 4.8.

### 2.2 Heap

ep9 S1 (M `crates/ep9_heap/src/lib.rs` stage table; M `crates/ep9_heap/src/heap.rs:1-80`):
sticky-mark, non-moving mark-region. 256 KiB pages, 256 B lines (M
`crates/ep9_heap/src/layout.rs:1-80`). TLAB bump into free-line holes. Parallel stop-the-world
mark, up to 4 helpers (M `crates/ep9_heap/src/parallel.rs:125-130`). One concurrent sweeper
thread. Barrier of the JSC concurrent-GC form (M `crates/ep9_heap/src/barrier.rs`). Budget from old bytes
(M heap.rs:2642-2656).

How one minor GC goes (M heap.rs:1016-1210, D for the flow):

```
 ep9 minor GC                                  V8 scavenge (node default)
 ------------------------------------          ----------------------------------
 retire TLABs, finish old sweep                flip semispaces
 mark from CSS + handles + roots + S1 logs     copy live young from roots + slot set
   (parallel, <= 4 helpers)                      (parallel, <= 8 tasks)
 queue EVERY small page for sweep              from-space: nothing to sweep
   heap.rs:1178-1189                           pages go to the page pool
 sweep: needs_walk reads 2 x 4 KiB             age mark: survivors stay young once
   bitmaps per page (2181-2196)
 walk: size_at() per dead cell (2034-2035)
   only for zap + freed_bytes stats
 free page -> cache (max 16) else decommit
   memory.rs:35, 423-446
 survivors are old now (sticky)
 next TLAB hole: fill with undefined,
   4 KiB steps (1524-1541)
```

| V8 | ep9 code | What ep9 lacks |
|---|---|---|
| T13 LAB | `alloc` fast path: kind size, TLAB bump, `init_tlab_cell` writes word0 and the VO bit (M heap.rs:696-721, 924-944); holes pre-filled with `undefined` (M heap.rs:1524-1541); `init_cell` fills the rest (M 949-975) | Prefill: most fields are written twice (D: fill, then the caller's init). |
| T14/T15 young GC | Minor GC = sticky mark + sweep of all pages; every survivor is old at once (M heap.rs module doc 1-80) | No copying, no age. Comment at M heap.rs:1474: "A minor GC sweeps every page and traces logged old hosts again: about the old bytes." So minor GC cost grows with the old heap, not with live young (D). |
| T16 sizing | `s1_budget`: max(initial 8 MiB, min(old, 72 MiB), old/2), above 12 MiB up to 144 MiB (M heap.rs:2642-2656; HeapConfig M 99-160) | Sized by old bytes (because of the cost above), not by survival. |
| T17 pinning | CSS already scans the stack (M heap.rs collect_scanning); nothing moves | No moving nursery, so nothing to pin yet. |
| T18 live bytes | Tracer counts marked_bytes and pushed_cells for the whole GC (M `crates/ep9_heap/src/trace.rs`) | No per-page live bytes; the sweeper must read bitmaps to learn a page is empty or untouched. |
| T19 sticky | ep9 S1 is this design (M heap.rs:1-80) | Same "queue every page" cost as ep9 (M minor-mark-sweep.cc:994-1009), but a page with 0 live bytes needs no bitmap read there (live bytes, T18). Non-sticky MinorMS and the scavenger visit only new-space pages (M minor-mark-sweep.cc:933-941; T14). |
| T20 page pool | `MAX_CACHED_FREE_PAGES = 16` (M memory.rs:35); beyond it a freed page is decommitted (M memory.rs:435-444); reuse takes a cached page first (M memory.rs:357-385) | 16 pages = 4 MiB (D: 16 x 256 KiB). V8 keeps every freed young page until a memory-reducing GC. |
| T21 major mark | Stop-the-world parallel mark (M parallel.rs; lib.rs: "S2b-S3 Not built") | No concurrent/incremental major mark. |
| T22 sweep | One concurrent sweeper thread when >= 16 pages are queued (M parallel.rs:697) | Same idea. |
| T23 barrier | `is_cell(v) && host.gc_state <= threshold`, slow path logs the host once per cycle (M barrier.rs; remembered.rs) | Per-element barrier in range moves, e.g. `shift_down` calls `object::wr` per element (M `crates/ep9_vm/src/abi/dense.rs:496-512`). Cheap for young hosts already (D: WHITE > GEN, no log). |
| T24 pretenuring | literal sites exist (M literal_site.rs) | Not a lever under jitless (T24). |
| stats | `--gc-stats` prints collections, freed_cells, allocated_bytes only (M `crates/ep9_cli/src/run.rs:211-215`); GcStats has minor_collections but no times, no promoted bytes (M heap.rs:224-252) | No GC phase timers. `freed_bytes` has no reader outside stats and tests (M `git grep freed_bytes`). |

Measured cost (M from the files named):

```
                      collections  allocated   MB/GC (D)  GC wall  helpers CPU
doxbee-promise        600          18.49 GB    ~31        10.0%    18.8%      profiles.md F4
doxbee-async          107          8,419 MB    ~79        8.4%     15.0%      profiles-rest.md 4
OfflineAssembler      519          6,816 MB    ~13        -        -          profiles-rest.md 4
js-tokens             428          3,606 MB    ~8         -        -          profiles-rest.md 4
splay                 -            -           -          8.2%     -          profiles.md 4.7

self % (Mac)          memset  Sweeper  visit_slots+edge  mmap/decommit  alloc_slow incl
doxbee-promise        5.9     4.2      9.4               2.3            17.1
doxbee-async          7.2     4.7      6.7               2.7            17.6
splay (incl)          2.4     4.6      16.9              -              9.7
OfflineAsm (incl)     -       3.8      1.6               -              5.8
```

MB/GC is D (allocated / collections). PROGRESS 7.1 (x64 VM): doxbee-promise ratio 0.159,
doxbee-async 0.420, Air 0.635, ML 0.777; GC 10.0% of wall on doxbee-promise; doxbee-async
allocates 70 MB per iteration. R34 line 124: GC is large only on doxbee-promise and splay
(M `docs/research/34-jetstream-why.md:124`). Air and ML have no profile (M per-workload.md).

Where the memset and mmap time comes from (D, not measured apart):

```
 79 MB young per GC  ->  ~316 pages die  ->  16 stay committed, ~300 decommitted
   -> next allocation recommits pages -> OS zero-fill page faults (G: part of mmap/memset)
   -> fill_tlab writes undefined over every hole (memset_pattern16)
   -> the object init writes the fields again
```

## 3. Levers

Order is the suggested order. Sizes: S = under a day, M = days, L = weeks (all G).

### L1. PAGE-POOL-GROW

- Copies: T20 (V8 PagePool, freed young pages stay committed until a memory-reducing GC).
- Change: let the free-page cache hold up to the young budget (or a fixed 64 MiB cap), not 16
  pages; trim it after a major GC when the heap shrinks.
- Files: `crates/ep9_heap/src/memory.rs` (MAX_CACHED_FREE_PAGES at 35, free_small_page 423-446),
  `crates/ep9_heap/src/heap.rs` (after_gc trim).
- Workloads: doxbee-promise, doxbee-async (mmap 2.3-2.7% self, part of memset), OfflineAssembler,
  js-tokens.
- Size: S.
- Risk: RSS goes up by the cache size; ep9 peak RSS is below node --jitless today (PROGRESS 7.2),
  so there is room. No spec risk. GC safety: free pages hold no cells (M memory.rs comment).
- Test: unit test that frees 64 pages and checks `committed_bytes` stays; a new `decommits`
  counter in GcStats should read near 0 on doxbee-promise.

### L2. SWEEP-YOUNG-PAGES-ONLY

- Copies: T18/T14 (non-sticky MinorMS sweeps only the pages of the paged new space, M
  minor-mark-sweep.cc:933-941; the scavenger touches only new space). V8's own sticky variant
  (T19) does not do this: it visits every sticky-space page. ep9 has no separate new space,
  so the "young page" set comes from allocation tracking.
- Change: mark a page "allocated since last GC" when a hole on it goes to a TLAB or `alloc_in`.
  A minor GC queues only those pages (old pages cannot hold a dead cell after a minor mark:
  old cells keep their sticky marks, M heap.rs:1172-1174 comment "old cells never die in a
  minor GC"). A major GC still queues all pages.
- Files: `crates/ep9_heap/src/heap.rs` (collect_scanning 1178-1189, next_hole 1675-1706,
  alloc_in 1559-1615), `crates/ep9_heap/src/layout.rs` (a page header flag),
  `crates/ep9_heap/src/verify.rs` (check that skipped pages have no dead cell).
- Workloads: doxbee-async (peak RSS 361 MiB: up to ~1,400 pages x 8 KiB bitmap reads per GC,
  D), doxbee-promise, splay, OfflineAssembler. Also lowers the budget pressure: the old-bytes
  rule at heap.rs:1474 exists because of this cost.
- Size: S-M.
- Risk: GC safety: a page with young cells that is not queued keeps dead cells with VO bits;
  later a conservative root could point at a dead cell (G: check what CSS does with a VO bit
  on a dead cell). The verifier must assert "skipped page => no unmarked VO bit".
- Test: `--gc-verify` runs on the heap tests and test262-gc stress on the x64 VM; a unit test
  that allocates on 2 pages, runs a minor GC, and checks only those 2 were swept.

### L3. SWEEP-NO-DEAD-READ

- Copies: T18 (V8 does not visit dead objects in an empty page; the scavenger never reads dead
  objects at all).
- Change: in release with zap off and CHECK off, do not call `size_at` per dead cell; count
  `freed_cells` with a popcount of the dead mask; make `freed_bytes` exact only under
  `--gc-stats` or a debug build.
- Files: `crates/ep9_heap/src/heap.rs` (Sweeper::sweep_page_with 2024-2047, GcStats 224-252).
- Workloads: doxbee pair (Sweeper 4.2-4.7% self), splay (4.6 incl), OfflineAssembler (3.8 incl).
- Size: S.
- Risk: stats tests that read `freed_bytes` (only stats and tests read it, M grep). No GC
  safety change: the VO word store at 2023 still frees the cells.
- Test: existing sweep tests with stats on; a test that release sweep and checked sweep free
  the same cells.

### L4. PAGE-LIVE-BYTES

- Copies: T18 (per-page live bytes with a small per-marker cache; empty page -> no walk).
- Change: count marked bytes per page during the mark (local cache per helper, flushed with
  atomics); keep the count across minor GCs (old marks are sticky: page live = old live +
  new young marked). Page live 0 -> free with no bitmap scan; page live = old live -> no dead
  cell, skip.
- Files: `crates/ep9_heap/src/trace.rs` (Tracer::edge), `crates/ep9_heap/src/parallel.rs`
  (helper flush), `crates/ep9_heap/src/layout.rs` (page header), `crates/ep9_heap/src/heap.rs`
  (needs_walk 2181-2196, sweep).
- Workloads: same as L2; most useful if L2 is not enough.
- Size: M.
- Risk: GC safety high: a wrong count frees a live page. Needs the verifier to compare the
  count with a bitmap popcount on every GC in debug.
- Test: verify-mode cross check; parallel-mark stress (`EP9_GC_HELPERS=4`).

### L5. GC-PHASE-STATS

- Copies: V8 GC tracer scopes (T14 `TRACE_GC` use at minor-mark-sweep.cc:988 and the scavenger).
- Change: time each phase (roots, mark, sweep, lazy sweep in alloc); print minor/major counts,
  promoted bytes, decommits, page faults if cheap.
- Files: `crates/ep9_heap/src/heap.rs` (GcStats 224-252, collect_scanning),
  `crates/ep9_cli/src/run.rs` (211-215).
- Workloads: none directly; it decides L6 and L9.
- Size: S.
- Risk: none for spec; an `Instant::now` per phase.
- Test: CLI test that `--gc-stats` prints the new fields.

### L6. ALLOC-NO-PREFILL

- Copies: T13 (V8 LABs hand out uninitialized memory; each allocator writes all fields before
  the next GC point).
- Change: stop `fill_tlab` for kinds whose allocator writes every word with no GC point in
  between (plain objects from `alloc_from_shape`, functions, contexts, promise cells); keep the
  fill for the rest.
- Files: `crates/ep9_heap/src/heap.rs` (fill_tlab 1524-1541, alloc_in_tlab, init_cell 949-975),
  `crates/ep9_vm/src/object.rs` (alloc_with_shape / alloc_from_shape 720-759, new_function
  1438-1467, new_slot_object 1738-1762), `crates/ep9_vm/src/literal_site.rs`.
- Workloads: doxbee-async (memset 7.2% self), doxbee-promise (5.9%), splay (2.4%).
- Size: M.
- Risk: GC safety high: a GC point between alloc and the last init lets the tracer read junk
  words. With L1 the reused pages hold old data, not zeros. Needs a debug poison fill that the
  tracer rejects, and an audit of each allocator for GC points.
- Test: debug poison fill + `--gc-stress` test262 on the x64 VM; unit test per allocator
  that a GC right after it sees only valid slots.

### L7. STAR-LOOKAHEAD

- Copies: T3.
- Change: in the generated handler of a set of opcodes (start with V8's 36: LdaSmi, LdaZero,
  LdaConstant, Add/Sub/Mul/AddSmi/SubSmi/Inc/Dec, GetNamedProperty, GetKeyedProperty, Call*,
  Construct, literals), test `*next == Star`; if so store the accumulator to the register and
  dispatch the op after it. Keep both dispatch arms (V8 comment at
  interpreter-assembler.cc:1252-1255).
- Files: `crates/ep9_vm/src/interp/dsl.rs` (expand_threaded 890-944, `dispatch_pc_of`),
  `crates/ep9_vm/src/interp/ops.rs` (opt-in list).
- Workloads: crypto (Star 15.9% self), UniPoker, splay, ai-astar; the T0 path in general.
- Size: M.
- Risk: no spec risk (Star is a register write). Handler size on x86-64 (the 181-vs-53 note at
  ops.rs:844-860): measure handler length per opcode.
- Test: bytecode tests that end a function on `Op; Star` at the last byte; a disasm size check
  in the perf CI.

### L8. SCALED-HANDLERS

- Copies: T4 (one handler per opcode and scale, 3 x 256 table).
- Change: generate `wide::Op` and `extra::Op` handlers from the same `op!` body with 16/32-bit
  decode, and grow the table to 768 entries; or only for the opcodes that show up prefixed.
- Files: `crates/ep9_vm/src/interp/dsl.rs` (expand_scaled 1242-1316), `ops.rs` (prefix_set
  844-860), `tails.rs` (45-80), `interp/mod.rs` (Cx table).
- Workloads: crypto (Wide 6.0 + ExtraWide 2.7 self), js-tokens (Wide 2.9), OfflineAssembler
  (1.1), UniPoker (0.9).
- Size: M.
- Risk: code size x3 for the chosen ops; i-cache. No spec risk.
- Test: functions with > 256 registers and > 65,535 constants; Smi immediates above 127 and
  32767 for each Smi op.

### L9. YOUNG-AGE-ONE

- Copies: T15 (survive once young before promotion) with T23 (RememberedSetEntryNeeded).
- Change: a survivor of its first minor GC stays young (not sticky-marked) for one more minor
  GC; it is promoted at the second.
- Files: `crates/ep9_heap/src/heap.rs` (collect_scanning, sweep keep_marks), `barrier.rs`
  (gc_state values), `remembered.rs`, `verify.rs`, `tests/model.rs`.
- Workloads: doxbee-async, doxbee-promise (promise chains that live across one GC, G); splay.
- Size: M-L.
- Risk: GC safety: old-to-survivor edges must be logged; more bytes traced each minor GC.
  Do L5 first: if promoted bytes per minor GC are small, skip this.
- Test: model tests (tests/model.rs), test262-gc stress.

### L10. INLINE-CLOSURE-CONTEXT

- Copies: T7 (FastNewClosure, FastNewFunctionContext, inline CreateEmptyObjectLiteral).
- Change: T0 fast bodies for CreateClosure (cached function shape per kind, name from the unit
  atom, one bump), CreateFunctionContext (one bump of `len` slots), CreateEmptyObjectLiteral
  (cache the `{}` shape per realm).
- Files: `crates/ep9_vm/src/interp/ops.rs` (1727-1750), `crates/ep9_vm/src/interp/slow/literal.rs`
  (22-84), `crates/ep9_vm/src/object.rs` (new_function 1438-1467, new_context),
  `crates/ep9_vm/src/literal_site.rs` (fast_empty_object 345-350).
- Workloads: doxbee-promise (new_function 9.2% incl), doxbee-async (5.8% incl); closure-heavy
  Air/ML is G (no profile).
- Size: M.
- Risk: closure creation has no observable side effects; the GC points (name intern for host
  functions, shape lookup) must come before the bump. Overlaps area C (the 2 closures per
  await).
- Test: test262 language/expressions/function, arrow-function, class; a GC-stress run.

### L11. FOLD-PAIR-ALLOC

- Copies: T8 (allocation folding in builtins).
- Change: one bump for the slots cell and the object in `new_slot_object`; both headers and VO
  bits set before any GC point.
- Files: `crates/ep9_vm/src/object.rs` (1738-1762), `crates/ep9_heap/src/heap.rs` (an
  `alloc_pair` fast path with a fallback to two allocs when the hole is too small).
- Workloads: doxbee pair (new_slot_object 2.6-2.8% self).
- Size: S-M.
- Risk: GC safety: both cells must be valid before a GC point. Overlaps area C if it moves to
  a one-cell promise.
- Test: unit test at a hole end (fallback path), and with zap on.

### L12. INTRINSIC-FAST-ARMS

- Copies: T6.
- Change: in the CallRuntime fast body, handle a few ids inline (GeneratorGetResumeMode,
  GeneratorClose, CreateIterResultObject); others stay cold.
- Files: `crates/ep9_vm/src/interp/ops.rs` (1681), `crates/ep9_bytecode/src/feedback.rs`
  (RuntimeId).
- Workloads: generator and async code (doxbee-async call_runtime frames, G).
- Size: S.
- Risk: same spec steps as the cold path; overlaps area C for await.
- Test: generator test262 subset.

### L13. RANGE-MOVE-ONE-BARRIER

- Copies: T23 (13.8 `2c99354646`: young host -> plain memmove).
- Change: in `shift_down` and similar range moves, test the host's gc_state once; if no log is
  needed, use `ptr::copy`.
- Files: `crates/ep9_vm/src/abi/dense.rs` (496-512), `crates/ep9_heap/src/barrier.rs`
  (a range helper).
- Workloads: array shift/splice heavy code (Air, ML: G).
- Size: S.
- Risk: during marking the host must still be logged (ep9 MARKING threshold 0xFF).
- Test: shift tests in `crates/ep9_vm/src/tests/abi_index.rs` under GC stress.

### L14. COPYING-NURSERY (S3)

- Copies: T14 + T15 + T17 (scavenger with conservative pinning and quarantined pages, as in
  13.8).
- Change: a moving young space; stack words pin their pages.
- Files: new module in `crates/ep9_heap`, `barrier.rs`, `trace.rs`, every raw pointer holder in
  `crates/ep9_vm`.
- Workloads: all allocation-heavy ones.
- Size: L.
- Risk: very high (moving objects behind Rust locals). Only if L1-L6 leave GC above ~5%.
- Test: full test262-gc and fuzz at month end.

### L15. CONCURRENT-MAJOR-MARK (S2b)

- Copies: T21.
- Files: `crates/ep9_heap/src/parallel.rs`, `barrier.rs` (MARKING threshold), `heap.rs`.
- Workloads: splay (old heap large, G), Air/ML (G).
- Size: L. Do L5 first to see the major GC share.
- Risk: barrier correctness during mark; 2 pinned CPUs limit the gain (D).

Not levers under `--jitless` for node: pretenuring (T24), short builtin calls (T9), pointer
compression (T11), builtins PGO (T10), the interrupt budget (T5).

## 4. Open questions

1. Minor vs major split and promoted bytes per minor GC on the doxbee pair, splay, Air, ML
   (needs L5).
2. Inside memset_pattern16 and mmap: how much is OS page-fault zero fill vs `fill_tlab`
   (a Linux profiler with page-fault events on the x64 VM).
3. GC share of node --jitless on the same workloads (`--trace-gc` on the VM).
4. Profiles for Air and ML (none in pack1).
5. Which opcodes run prefixed in crypto, js-tokens, UniPoker (a bytecode dump with scale counts).
6. Does `available_parallelism` see the 2-CPU taskset pin on the VM? If it reports all cores,
   `helpers_from` (M parallel.rs:125-130) starts 4 helpers on 2 CPUs (semaphore_wait is 5.2-8.9%
   self in the Mac profiles, where no pin applies; the VM number is unknown).
7. If the target becomes a d8 13.8 GN build, pointer compression is on (section 0) and V8
   objects are about half the size; the comparison changes.
8. node 24.22 on the VM: its pointer compression and direct-handle settings (G now).
9. What CSS does with a pointer to a dead cell whose VO bit is still set (matters for L2).
