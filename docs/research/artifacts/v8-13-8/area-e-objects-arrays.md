# R35 area E: objects, inline caches, arrays and other built-ins on the Ignition path

Key: `e-objects-arrays`. Date: 2026-12-13. Author: research agent (read only).

Sources and marks:

- V8: the local clone, read only by git objects at tag `13.8.258.54`; deltas against `13.6.233.17`
  (the V8 of node 24.22). The two tags are on release branches; `git log 13.6.233.17..13.8.258.54`
  is the set of commits in 13.8 and not in 13.6 (M: every commit named below was checked with
  `git merge-base --is-ancestor <sha> 13.8.258.54` = yes and `... 13.6.233.17` = no).
- ep9: `origin/m2/m16`. JetStream sources: the ep9 working tree `third_party/bench-jetstream/`.
- Data: PROG = data pack 1 `PROGRESS.md` (local, not in the repo);
  PF, PR, RPT, WL = `profiles.md`, `profiles-rest.md`, `report.md`, `workloads.md` in
  data pack 1 `jetstream-why/`.
- M = read in the named code line or file. D = derived (the line says how). G = guess.
- Ratio = ep9 score / node 24.22 `--jitless` score (higher is better for ep9).

## 0. One-page map

```text
                     V8 13.8 --jitless (all of this stays on)          ep9 @ origin/m2/m16
 named load/store    Smi data handlers, mono/poly(4), stub cache  ~=   shapes, mono/poly(4)/mega, stub cache
 keyed load          element handlers: holes + OOB are hits;      <    only a present Array element is a hit;
                     name feedback; generic + internalize              holes, OOB, string/symbol keys -> cold
 keyed store         grow/COW store modes, chain walk for RO      ~<   present element hit; grow case needs fuse
 elements            kinds lattice + AllocationSite + COW         ~    kinds + ALLOC_SITE; no COW
 no-elements guard   protector on 3 intrinsic protos + receiver   <<   one global fuse; any proxy that becomes a
                     proto check + chain walk                          prototype pops it (JetStream harness does)
 Array built-ins     FastJSArray + witness loops per kind,        <<   push/join native; shift/indexOf/includes
                     SIMD indexOf, left-trim shift, TimSort,           dense (ADF); the rest generic per element,
                     species protector                                 species looked up per call, merge sort
 Proxy               LoadIC proxy handler -> ProxyGetProperty     <    generic trap lookup, full descriptor
 private #x          keyed IC on private symbol + brand load      <<   no IC (own lookup per access)
 for-in              enum cache on map, ForInNext map check       <    key array per loop, has-filter per key
 identity hash       hash in the properties slot                  <    own property under a private name
```

(D: summary of sections 1 and 2; each row is cited there.)

## 1. V8 13.8 techniques

### 1.0 What `--jitless` keeps on (applies to every technique below)

- `jitless` is a flag (M v8/v8@13.8.258.54 src/flags/flag-definitions.h:837). It turns off
  Turbofan (M :848), Sparkplug (M :850) and Maglev (M :854), and also `track_field_types` (M :843),
  `script_context_cells` (M :844) and `function_context_cells` (M :845). It implies
  `regexp_interpret_all` (M :847).
- It does not turn off `use_ic` (M :1054) or `lazy_feedback_allocation` (M :1055): no
  NEG_IMPLICATION from jitless names them (M :837-856).
- The IC code, the bytecode handlers and the CSA/Torque built-ins are machine code made when V8
  is built (embedded built-ins), so they run under `--jitless` (D: jitless forbids code made at
  run time only; every technique below is a builtin, a bytecode handler or C++ runtime code).
- So every technique in this section works under `--jitless` unless its row says no. Field type
  tracking is the one item that is off (M :843); it feeds the optimizing tiers (G).

### T1. Maps, transition trees, slack tracking

- What: every object has a map (hidden class). Adding a property follows or makes a transition;
  objects built by the same code share maps. A new constructor map gets in-object slack and a
  counter; after 7 constructions the unused slack is trimmed (M v8/v8@13.8.258.54
  src/objects/map.h:359-361 counter values, :364-392 comment).
- Limits: 1,536 transitions per map (M v8/v8@13.8.258.54 src/objects/transitions.h:153,
  `kMaxNumberOfTransitions = 1024 + 512`); 256 cached prototype transitions (M :394); 1,020
  descriptors (M v8/v8@13.8.258.54 src/objects/property-details.h:247). Transition storage has
  cheap forms for 0 and 1 transition (M v8/v8@13.8.258.54 src/objects/transitions-inl.h:349-381:
  uninitialized, weak ref, full array, prototype info, migration target).
- Fast path: same map = same layout, so an IC checks one word (D from T5).
- Jitless: yes (runtime C++; 1.0).
- 13.6 -> 13.8: `bc4b7082c8` "[M138-LTS][map] Fix publishing of integrity-level transitions" (M:
  git log on src/objects/map.cc) is a fix, no speed change (G). No commit touches
  src/objects/transitions.h or transitions.cc (M: log count 0).

### T2. Fast properties vs dictionary properties

- What: a fast object keeps a descriptor array in its map; a dictionary-mode object keeps a hash
  table and a shared map.
- When V8 goes to dictionary: a keyed store that adds the 13th out-of-object property (soft
  limit), or any add past 128 (M v8/v8@13.8.258.54 src/objects/map-inl.h:207-216
  `TooManyFastProperties`, not for prototype maps; flags at src/flags/flag-definitions.h:2755
  `fast_properties_soft_limit` 12 and the next line `max_fast_properties` 128).
- Delete of a fast property normalizes the object (M v8/v8@13.8.258.54 src/objects/lookup.cc:755-783:
  `NormalizeProperties(... "DeletingProperty")`, then `DeleteNormalizedProperty`, then
  `ReoptimizeIfPrototype`). The `DeleteProperty` builtin handles dictionary-mode deletes in CSA and
  sends fast-mode deletes to the runtime (M v8/v8@13.8.258.54
  src/builtins/builtins-internal-gen.cc:895 onward). I did not find a "delete the last added
  property rolls back the map" path in the files I read (M: searched runtime-object.cc,
  js-objects.cc, builtins-internal-gen.cc); I make no claim about it.
- Back to fast: `MigrateSlowToFast` (M v8/v8@13.8.258.54 src/objects/js-objects.cc:3852).
- Jitless: yes (runtime + CSA builtin).
- 13.6 -> 13.8: no behaviour commit found in lookup.cc for deletes (M: log lists only `1780f4cf4a`,
  `1f0d96e887`, `e24d33c2bb`, `fd3335d29d`; none is about delete).

### T3. Prototype maps, validity cells, shared "not found" handlers

- What: an object that becomes a prototype gets its own map in prototype mode
  (M v8/v8@13.8.258.54 src/objects/js-objects.cc:4927-5000 `OptimizeAsPrototype`, :4905-4925
  `MakePrototypesFast`). A dictionary-mode prototype can be made fast again
  (M :5038 `ReoptimizeIfPrototype`). Users register lazily (M :5048 `LazyRegisterPrototypeUser`).
- A validity cell guards a whole prototype chain; a change on any object of the chain invalidates
  it (M v8/v8@13.8.258.54 src/objects/map.cc:2460-2497 `GetOrCreatePrototypeChainValidityCell`,
  :2500 `IsPrototypeChainInvalidated`; src/objects/js-objects.cc:5190-5226 invalidation).
  An IC handler for a prototype hit stores the cell and checks it (M v8/v8@13.8.258.54
  src/ic/accessor-assembler.cc:1923 `CheckPrototypeValidityCell`).
- Fast path: a load of a property found on (or missing from) the chain is one map compare + one
  cell compare; no chain walk.
- Jitless: yes.
- 13.6 -> 13.8: `1f0d96e887` "[ic] Cache common load-non-existent handlers in PrototypeInfo"
  (M: commit message and stat: handler-configuration.cc +75, map.cc, prototype-info.*). "Load non
  existent" handlers are cached per prototype and shared by receiver maps; fast prototype maps are
  no longer stored as transition handlers; each prototype map gets its own validity cell, so a
  change to a parent no longer invalidates more than needed (M: commit message). Effect: fewer
  handler allocations and fewer invalidations (D from the message; size not measured).

### T4. Lazy feedback vectors

- What: a function first gets only a feedback cell array; the full feedback vector comes after
  the function used a budget (M v8/v8@13.8.258.54 src/objects/js-function.cc:742-790
  `InitializeFeedbackCell`; flag `lazy_feedback_allocation` true at
  src/flags/flag-definitions.h:1055; `invocation_count_for_feedback_allocation` 8 at :984; budget =
  bytecode length x that count at src/execution/tiering-manager.cc:236).
- Without a vector, `LoadIC` takes `LoadIC_NoFeedback`, a generic lookup with no stub cache
  (M v8/v8@13.8.258.54 src/ic/accessor-assembler.cc:3151-3220 the bytecode handler path,
  :3369-3401 `LoadIC_NoFeedback`).
- Gain: run-once code (top level, setup) pays no vector allocation and no IC misses (D).
- Jitless: yes (D: the budget path in tiering-manager.cc is not gated by jitless; only the
  Sparkplug step at :158-169 is).
- 13.6 -> 13.8: tiering-manager.cc has one commit, `ad2ca474fc` "[tiering] Only block optimizations
  on terminal BailoutReasons" (M), about the optimizing tiers (G: no jitless effect).

### T5. Named load/store ICs: Smi data handlers, mono and poly, frameless

- What: the feedback slot holds (map, handler). A data field handler is a Smi with bit fields:
  kind, in-object or not, double or not, field index (M v8/v8@13.8.258.54
  src/ic/handler-configuration.h:44-131; kinds: kElement, kElementWithTransition, kIndexedString,
  kNormal, kGlobal, kField, kConstantFromPrototype, kAccessorFromPrototype, kNativeDataProperty,
  kApiGetter, kInterceptor, kSlow, kProxy, kNonExistent, kModuleExport).
- Polymorphic up to 4 maps (M v8/v8@13.8.258.54 src/flags/flag-definitions.h:2746-2747).
- The bytecode handler tries the monomorphic and polymorphic cases inline, without a call frame,
  before it calls the IC builtin (M v8/v8@13.8.258.54 src/ic/accessor-assembler.cc:3151-3220
  `LoadIC_BytecodeHandler`; :99 `HandlePolymorphicCase`; :322 `HandleLoadICHandlerCase`; :423
  `HandleLoadField`).
- Jitless: yes.
- 13.6 -> 13.8: `822054b92f` "[M138-LTS][ic] Cleanup AccessorAssembler::CallGetterIfAccessor()"
  (M: log on accessor-assembler.cc); a cleanup (G: no speed change).

### T6. Megamorphic stub cache and the generic load

- What: a megamorphic site probes a global (name, map) -> handler table: primary 2^11 = 2,048
  entries, secondary 2^9 = 512 (M v8/v8@13.8.258.54 src/ic/stub-cache.h:86-91, :134-135;
  offsets src/ic/stub-cache.cc:32-44 primary = name hash + map bits, :50-56 secondary).
- Probe code: M v8/v8@13.8.258.54 src/ic/accessor-assembler.cc:3078 `TryProbeStubCacheTable`,
  :3114-3149 `TryProbeStubCache`; megamorphic case of `LoadIC_Noninlined` :3336-3367; on a miss
  the generic CSA lookup `GenericPropertyLoad` :2843.
- Jitless: yes.
- 13.6 -> 13.8: no commit touches stub-cache.h or stub-cache.cc (M: log count 0).

### T7. Keyed loads

- Handlers for elements carry a load mode: in bounds, handle holes, handle out of bounds, both
  (M v8/v8@13.8.258.54 src/ic/ic.cc:1290-1330 `GetNewKeyedLoadMode`; a HOLEY kind always handles
  holes). The element handler is a Smi with bits `AllowOutOfBounds`, `IsJsArray`,
  `AllowHandlingHole`, `ElementsKind` (M src/ic/handler-configuration.h:44-131).
- Hole and out-of-bounds are hits: for out of bounds the handler checks that no prototype has
  elements (M v8/v8@13.8.258.54 src/ic/accessor-assembler.cc:692 `BranchIfPrototypesHaveNoElements`;
  the walk at :5349-5395: proxies, special receivers and wrappers count as "may have elements";
  else each prototype's elements must be empty). For a hole it needs `AllowHandlingHole` and the
  NoElements protector (M :707). Strings: indexed string loads are a handler kind (M :741). Typed
  arrays and the `AllowConvertHoleElementToUndefined` rule: M src/ic/ic.cc:1237-1266.
- Handler choice by receiver: strings, proxies (`LoadHandler::LoadProxy`), sloppy arguments,
  dictionary elements, and the new transition handler (M v8/v8@13.8.258.54 src/ic/ic.cc:1365-1430
  `LoadElementHandler`; :1432-1462 `LoadElementPolymorphicHandlers`).
- Name keys: `KeyedLoadIC` keeps name feedback; the same name each time uses the named handler;
  a polymorphic name uses `KeyedLoadICPolymorphicName`; megamorphic uses `KeyedLoadIC_Megamorphic`
  (M v8/v8@13.8.258.54 src/ic/accessor-assembler.cc:3597-3724, :3809). The generic keyed load
  converts the key to a name, looks up the internalized string table without making a new string
  ("internalize on the fly"), then uses the stub cache or the element load (M :3726-3807, element
  part `GenericElementLoad` :2772-2842).
- Key conversion in the runtime miss: Smi, heap number with integral value, string that is an
  array index -> index; other string -> internalized name (M v8/v8@13.8.258.54
  src/ic/ic.cc:1468-1500 `TryConvertKey`).
- Jitless: yes.
- 13.6 -> 13.8: `2c25dcb282` "Reland [ics] Transition elements kinds in LoadIC the same way as
  optimized code" (M: stat: accessor-assembler.cc, handler-configuration.*, ic.cc, ic.h; message:
  "If we only do the transition in optimized code, we don't get AllocationSites updated with the
  new ElementsKind"). When a keyed load site sees maps that are elements-kind transitions of each
  other, the handler for the less general map transitions the receiver to the more general kind
  (M src/ic/ic.cc:1441-1456 `FindElementsKindTransitionedMap` -> `LoadElementHandler(..., tmap)`).
  Effect under jitless: polymorphic keyed sites settle to fewer maps and allocation sites learn the
  final kind (D from the code and message). The first try `8d3983224c` was reverted by
  `73b5bf8d4f` (M: log).

### T8. Keyed stores: store modes, grow, COW, the read-only check

- Store modes: in bounds, grow, handle COW, grow and handle COW, ignore typed array OOB
  (M v8/v8@13.8.258.54 src/ic/ic.cc:2539-2554 `GetStoreMode`). A fast-elements store handler is a
  builtin per mode; it keeps the prototype validity cell when the chain has one
  (M src/ic/ic.cc:2383-2457 `StoreElementHandler`).
- Writing over a hole, or past the old length, needs "no read-only elements on the chain"; the
  generic store walks prototype maps and accepts fast, sealed, non-extensible and NO_ELEMENTS
  kinds (M v8/v8@13.8.258.54 src/ic/keyed-store-generic.cc:267-290
  `BranchIfPrototypesMayHaveReadOnlyElements`; hole check :440-455).
- Kind changes on store use `TryRewriteElements` (M src/ic/keyed-store-generic.cc:292 onward).
- IC entry points: M v8/v8@13.8.258.54 src/ic/accessor-assembler.cc:4059 `KeyedStoreIC`, :4135
  `DefineKeyedOwnIC`; :3854 `StoreIC`.
- Jitless: yes.
- 13.6 -> 13.8: keyed-store-generic.cc commits are the undefined-double work `ef75832f2e` and
  refactors (M: log); see T9 for why the undefined-double work is not in a default build.

### T9. Elements kinds, allocation sites, COW literals, `new Array(n)`

- Kinds: PACKED/HOLEY x SMI, (object), DOUBLE, then NONEXTENSIBLE, SEALED, FROZEN, then
  DICTIONARY and others (M v8/v8@13.8.258.54 src/objects/elements-kind.h:105-138;
  `TERMINAL_FAST_ELEMENTS_KIND = HOLEY_ELEMENTS` :171). Transitions go one way to the more general
  kind.
- AllocationSite: array literals and `new Array` sites remember the kind their arrays reached;
  new arrays are born in it (M v8/v8@13.8.258.54 src/builtins/builtins-constructor-gen.cc:552-568
  `CreateShallowArrayLiteral` clones the boilerplate with or without site tracking; :570 onward
  `CreateEmptyArrayLiteral` reads the kind from the site; `AllocationSite::ShouldTrack`
  src/objects/allocation-site.h:146).
- COW: literal boilerplate elements can be copy-on-write fixed arrays, shared by the clones until a
  write (M src/builtins/builtins-constructor-gen.cc:688 `IsFixedCOWArrayMap` check; store mode
  kHandleCOW in T8).
- `new Array(n)`: for 0 < n < `kInitialMaxFastElementArray` the builtin allocates n holey slots
  at once (M v8/v8@13.8.258.54 src/builtins/builtins-array-gen.cc:1814-1824; runtime twin
  src/objects/elements.cc:5664-5671). For larger n, `SetLength` from capacity 0 allocates exactly
  n (M src/objects/elements.cc:869-872 "If the existing capacity is zero, assume we are setting
  the length to presize"), unless n > `kMaxFastArrayLength` 32M (M src/objects/js-array-inl.h:45-46,
  src/objects/js-array.h:138). `kInitialMaxFastElementArray` is (max regular object size - headers)
  / 8 (M src/objects/js-array.h:146-149), about 16K for 256 KB pages (G: page size not checked).
- Other constants: 4 preallocated slots for `[]`/`new Array()` (M src/objects/js-array.h:124);
  `kMaxCopyElements` 100 (M :129).
- Jitless: yes.
- 13.6 -> 13.8: the "undefined double" commits `ef75832f2e`, `89dbb5d0b0`, `879d8c2904`,
  `b4a6b55736` (M: log) are behind `V8_ENABLE_EXPERIMENTAL_UNDEFINED_DOUBLE`, which is off by
  default (M v8/v8@13.8.258.54 BUILD.gn:486 `v8_enable_experimental_undefined_double = false`,
  :1459-1460). Whether node 24 / a 13.8 node turns it on: not checked (G: no). `2c25dcb282` (T7)
  updates allocation sites from LoadIC.

### T10. The NoElements protector, FastJSArray casts, the witness

- Protector scope: `NoElements` (M v8/v8@13.8.258.54 src/execution/protectors.h:30) is
  invalidated only when an element is added to, or the prototype is set on, a prototype-mode object
  that is the initial Object.prototype, Array.prototype or String.prototype of its context
  (M src/execution/isolate.cc:6313-6325 `IsArrayOrObjectOrStringPrototype`, :6336-6350
  `UpdateNoElementsProtectorOnSetElement`; src/execution/isolate.h:1697-1707 the set-prototype and
  normalize hooks call the same function). A proxy that becomes the prototype of some plain object
  does not touch it (D from these lines).
- The fast casts add a receiver check: `CastFastJSArray` needs a JSArray, a fast kind, a map whose
  prototype is the initial Array.prototype, and the protector (M v8/v8@13.8.258.54
  src/builtins/cast.tq:533-551); `ForRead` :561-577; `ForCopy` adds the ArraySpecies protector,
  `ForConcat` the IsConcatSpreadable protector, `WithNoCustomIteration` the ArrayIterator protector
  (M :585-622). Also src/builtins/base.tq:1999-2026 `IsFastJSArray`, `BranchIfFastJSArray(ForRead)`.
- Other chains: C++ built-ins use `PrototypeHasNoElements` (a walk) (M v8/v8@13.8.258.54
  src/objects/js-objects-inl.h:138-158; src/builtins/builtins-array.cc:30-110
  `IsJSArrayFastElementMovingAllowed`).
- The witness: a loop that calls user code rechecks "same map and protector intact" before each
  element and loads without a hole check when it can (M v8/v8@13.8.258.54
  src/objects/js-array.tq:223-326 `FastJSArrayWitness`: `Recheck`, `LoadElementNoHole`, `Push`,
  `MoveElements`).
- Protector list: M src/execution/protectors.h:18-105 (ArraySpeciesLookupChain,
  ArrayIteratorLookupChain, IsConcatSpreadable, NoElements, MapIteratorLookupChain,
  SetIteratorLookupChain, StringIteratorLookupChain, PromiseThen, RegExpSpeciesLookupChain, ...).
- Jitless: yes.
- 13.6 -> 13.8: protectors.h has 2 commits (M: log): `1780f4cf4a` "[typed array length loading]
  Switch to a protector-free approach" removed `TypedArrayLengthLookupChain`; `78091a7126`
  "[compiler] Optimize Date.prototype.getXXX() accessors" added `NoDateTimeConfigurationChange`
  (M: diff of protectors.h). Neither changes array fast paths (D).

### T11. `push` and `pop`

- `Array.prototype.push` (TFJ): fast case appends per kind (Smi, object, double) with
  `BuildAppendJSArray`; kind changes go through `SetPropertyStrict`; else the C++ `ArrayPush`
  (M v8/v8@13.8.258.54 src/builtins/builtins-array-gen.cc:377-500). Pushable = extensible,
  not a prototype map, writable length (M src/codegen/code-stub-assembler.cc:4112-4124
  `EnsureArrayPushable`; extern at src/builtins/base.tq:858).
- The C++ slow push uses an index key: `PropertyKey key(isolate, length)` + `LookupIterator` +
  `SetProperty`, or `Object::SetElement`; no string is made for the index
  (M v8/v8@13.8.258.54 src/builtins/builtins-array.cc:408 `GenericArrayPush`, :444-449; :471
  `BUILTIN(ArrayPush)`).
- `pop` (TFJ): fast JSArray, writable length, not COW, no shrink needed (M
  src/builtins/builtins-array-gen.cc:270-375); C++ twin src/builtins/builtins-array.cc:507, :565.
- Jitless: yes.
- 13.6 -> 13.8: `89dbb5d0b0` "[builtins] Fix ArrayPrototypePop for undefined double" (M), behind
  the off-by-default build flag (T9).

### T12. `shift` and `unshift`, with left-trim

- Torque fast shift: FastJSArray, pushable, no right-trim needed, new length <= 100: move the
  elements in place (M v8/v8@13.8.258.54 src/builtins/array-shift.tq:11-37 `TryFastArrayShift`;
  :39-98 generic; :101-114 entry). Else the C++ `ArrayShift`
  (M src/builtins/builtins-array.cc:610-622 `CanUseFastArrayShift`, :684-714).
- For long arrays the C++ path moves the object start instead of the elements: `MoveElements`
  with len > `kMaxCopyElements`, dst 0, and `CanMoveObjectStart` -> `LeftTrimFixedArray` (M
  v8/v8@13.8.258.54 src/objects/elements.cc:2397-2422; src/heap/heap.cc:3318, :3442). So a shift
  of a long array is O(1) (D).
- `unshift`: C++ (M src/builtins/builtins-array.cc:716-742).
- Jitless: yes.
- 13.6 -> 13.8: no commit on array-shift.tq (M: log count 0).

### T13. `indexOf` / `includes` with SIMD

- Per-kind loops in CSA (M v8/v8@13.8.258.54 src/builtins/builtins-array-gen.cc:671 onward,
  TF builtins :1260-1363). Arrays of at least 48 elements (M :656-658 `kSIMDThreshold`) call a C
  function when the CPU has SSE3 or is arm64 (M :665-669) (M call sites :862-874, :920-934, :1080).
- The C code: AVX or SSE / NEON search for Smi, object and double elements; unaligned double input
  uses a scalar loop (M v8/v8@13.8.258.54 src/objects/simd.cc:42 `get_vectorization_kind`, :174
  `fast_search_noavx`, :331-338 `fast_search_avx`, :349-356, :372-432 `ArrayIndexOfIncludes`,
  :434/:442 entry points).
- Jitless: yes (D: a C function reached from a builtin; no code made at run time).
- 13.6 -> 13.8: simd.cc has 4 commits, all base64 `toHex`/`fromHex` (M: `6d6c1e680c`, `d4c91a3691`,
  `760fdf9bcd`, `f95643182d`); none touches indexOf/includes (M: diff of simd.cc).

### T14. Callback built-ins (`forEach`, `map`, `filter`, `reduce`, `some`, `every`, `find`...) and species

- Each has a fast macro over a FastJSArray with a witness: recheck each step, stop at a changed
  length, skip holes, `Call` the callback (M v8/v8@13.8.258.54 src/builtins/array-foreach.tq:68
  `FastArrayForEach`, :38 generic continuation; src/builtins/array-map.tq:221-257 `FastArrayMap`
  with a growing result vector; src/builtins/array-filter.tq:96; src/builtins/array-reduce.tq:114;
  src/builtins/array-some.tq:84; src/builtins/array-every.tq:84; src/builtins/array-find.tq:90).
  On a change they jump to the generic continuation at the same index (M array-map.tq:250-252,
  :292-294).
- Species: `map` skips `ArraySpeciesCreate` when the ArraySpecies protector holds and the receiver
  is a FastJSArrayForRead (M src/builtins/array-map.tq:278-283); `filter` likewise
  (M src/builtins/array-filter.tq:135-144 `FastFilterSpeciesCreate`).
- Jitless: yes.
- 13.6 -> 13.8: no commit on array-foreach/map/filter/reduce .tq (M: log count 0 each).

### T15. `slice`, `splice`, `concat`, `fill`

- `slice()` / `slice(0)` of a FastJSArrayForCopy clones (possibly COW) (M v8/v8@13.8.258.54
  src/builtins/array-slice.tq:166-176); other ranges `ExtractFastJSArray` (M :86-129
  `HandleFastSlice`, re-checks the length after user code :98-104).
- `splice` fast path: JSArray with the initial Array.prototype, NoElements and ArraySpecies
  protectors, pushable, fast kind, length unchanged by side effects; then extract + move
  (M v8/v8@13.8.258.54 src/builtins/array-splice.tq:160-210).
- `concat` and `fill` are C++ with fast cases (M src/builtins/builtins-definitions.h:468-500 CPP
  ArrayConcat, ArrayPrototypeFill; src/builtins/builtins-array.cc:1683 concat).
- Jitless: yes.
- 13.6 -> 13.8: `c08e071838` "[object] Fix bad intermediate state in Array.fill" (M, fix);
  `879d8c2904`, `b4a6b55736` concat slow path for undefined doubles (M, flagged build).

### T16. `join` and the number-to-string caches

- `join` has per-kind loads (M v8/v8@13.8.258.54 src/builtins/array-join.tq:37-52) and a fast
  macro `FastArrayJoin` (M :321).
- 13.6 -> 13.8: `3496d22e9d` "[builtins] Add path in Array.p.join for fast Smi/double JSArrays"
  (M: message: adds `CSA::Float64ToString` "without allocating HeapNumber"). The new loop converts
  Smi and double elements straight to strings (M src/builtins/array-join.tq:359-387). Also
  `db1cbfa124` "[runtime] Split NumberToString cache to caches for Smis and doubles" and
  `2a54b9e2bb` "[runtime] Support raw double keys in DoubleStringCache" (M: log); sizes
  `smi_string_cache_size` 8192 and the double cache 4096 (M src/flags/flag-definitions.h:761-762).
- Jitless: yes.

### T17. `sort` = TimSort in Torque

- Sort state with accessor builtins per elements kind (M v8/v8@13.8.258.54
  third_party/v8/builtins/array-sort.tq:21-44, `Load<>`/`Store<>` :203, :246). The receiver's
  elements are copied into a work array first (M :1272 `CompactReceiverElementsIntoWorkArray`, a
  FastJSArray uses the per-kind load, else generic), sorted, then copied back (M :1416
  `ArrayTimSort`, :1436 `ArrayPrototypeSort`).
- Short runs use binary insertion sort (M :486); runs merge with galloping (M :191
  `kMinGallopWins` 7; :1157 `ComputeMinRunLength`).
- Default compare has a Smi fast path (lexicographic order of two Smis without making strings)
  (M :324 `SortCompareDefault`); a user comparator is `Call` + `ToNumber` (M :348).
- Jitless: yes.
- 13.6 -> 13.8: no commit on array-sort.tq (M: log count 0).

### T18. Proxy traps

- A named or keyed load on a proxy receiver gets a proxy handler in the IC (M v8/v8@13.8.258.54
  src/ic/ic.cc:1365-1430 `LoadHandler::LoadProxy`), which tail-calls the `ProxyGetProperty`
  builtin (M src/ic/accessor-assembler.cc:913, :929, :3022). Stores: `HandleStoreToProxy`
  -> `ProxySetProperty` (M :2103-2132); keyed store `StoreHandler::StoreProxy`
  (M src/ic/ic.cc:2397-2400).
- `ProxyGetProperty`: stack check, revoked check, trap = `GetInterestingMethod(handler, "get")`,
  else forward to the target; `Call(trap, handler, target, name, receiver)`; then
  `CheckGetSetTrapResult` (M v8/v8@13.8.258.54 src/builtins/proxy-get-property.tq:14, :17, :29,
  :42, :47, :60). `ProxySetProperty`: private symbol -> TypeError in strict code,
  `GetMethod(handler, "set")`, `Call`, `ToBoolean`, check (M src/builtins/proxy-set-property.tq:19).
- `GetInterestingMethod` -> `GetInterestingProperty` walks the handler's chain and skips objects
  whose map says "no interesting properties" ("get" and "toJSON" and some symbols are
  "interesting") (M v8/v8@13.8.258.54 src/builtins/base.tq:1864-1869;
  src/codegen/code-stub-assembler.cc:12277-12300 `IsInterestingProperty`, :12302-12370).
- `CheckGetSetTrapResult` looks up the target's own property in CSA and only does the full check
  for non-configurable properties; else it goes to the runtime (M v8/v8@13.8.258.54
  src/builtins/builtins-proxy-gen.cc:210-316; has: :317, called from
  src/codegen/code-stub-assembler.cc:16396).
- Jitless: yes.
- 13.6 -> 13.8: proxy .tq files: no commit (M); builtins-proxy-gen.cc: 5 commits, all context
  accessor or struct layout refactors (M: `cd4911e5a4`, `9817b57c19`, `d2ab66c2a9`, `d3d8223384`,
  `65dde1578d`).

### T19. Private names and brands through keyed ICs

- A private field `#x` is a private symbol key stored as a normal own property in the map. A read
  `o.#x` compiles to a keyed load with a feedback slot, so `KeyedLoadIC` caches it by map like a
  named field (M v8/v8@13.8.258.54 src/interpreter/bytecode-generator.cc:6180-6239
  `VisitPropertyLoad`, private field case).
- A private method access first does a brand check, which is also a keyed load of the brand
  symbol with a KeyedLoadIC slot (instance case), or a compare with the class (static case)
  (M src/interpreter/bytecode-generator.cc:6358-6412 `BuildPrivateBrandCheck`; brand set up
  :3773 `BuildPrivateBrandInitialization`; fields :3804 `BuildInstanceMemberInitialization`).
- Misses: a private name not found throws via the slow path (M v8/v8@13.8.258.54
  src/ic/ic.cc:773-778); private names on proxies go slow (M :1109); stores check "exists" /
  "add once" (M :1876-1940 `CheckPrivateNameStore`, `AddPrivateField`).
- Jitless: yes.
- 13.6 -> 13.8: bytecode-generator.cc commits do not touch private names (M: log: `f68fbc293d`,
  `8171d2d868`, `7db2198dab`, `5fbb6ba2d0`, `3505cd6fac`, `3d750c2aa9`; by their titles, D).

### T20. for-in: enum cache and `GetEnumeratedKeyedProperty`

- `ForInEnumerate` uses the map's enum cache when `CheckEnumCache` passes (no elements, no
  dictionary, cache valid up the chain) and returns the map as the cache type (M v8/v8@13.8.258.54
  src/interpreter/interpreter-generator.cc:3151; src/codegen/code-stub-assembler.cc:18025-18085).
- `ForInNext`: if the receiver map still equals the cache type, the key needs no `HasProperty`
  filter (M src/interpreter/interpreter-generator.cc:3206-3240).
- `o[key]` inside the loop compiles to `GetEnumeratedKeyedProperty`, which uses the enum index to
  load the field without a lookup (M src/interpreter/bytecodes.h:156;
  src/interpreter/interpreter-generator.cc:676; src/ic/accessor-assembler.cc:4672-4686). This
  bytecode is in 13.6 too (M: bytecodes.h at 13.6.233.17).
- Jitless: yes.
- 13.6 -> 13.8: `8171d2d868` "[debug] Change for-of/for-in/for-await stepping behavior" (M), debug
  only (G).

### T21. Property-key string add cache (new in 13.8)

- What: for `o["const" + x]`, the bytecode generator emits `Add_LhsIsStringConstant_Internalize`
  (M v8/v8@13.8.258.54 src/interpreter/bytecode-generator.cc:7555-7566: op is `+`, the result is
  used as a property key, the left side is a string literal, flag on). The handler keeps a
  per-site dictionary rhs -> internalized result in the feedback vector, so a repeated key needs
  no concat and no internalize (M src/ic/binary-op-assembler.cc:357-450; handler
  src/interpreter/interpreter-generator.cc:1012; bytecode src/interpreter/bytecodes.h:209, absent
  at 13.6.233.17 (M)).
- Commits: `3505cd6fac` "[string] Cache concatenated strings used as property keys" and
  `ac994f4438` "Enable cache_property_key_string_adds by default" (M: log; flag at
  src/flags/flag-definitions.h:758).
- Limits: rhs must already be an internalized string, else slow (M binary-op-assembler.cc:391-410);
  no vector -> plain add (M :378-388).
- Jitless: yes (D: the bytecode choice has no jitless term (M bytecode-generator.cc:7563-7566) and
  the handler is an Ignition handler).
- Target use: 1 site in ML, 2 in Sunspider string-unpack-code, 0 in the other targets (M: grep
  for `["..." + id` in the target sources). Low value for ep9 (D).

### T22. Identity hash and the Map/Set built-ins

- V8 stores an object's identity hash in the properties slot: as a Smi when there is no property
  backing store, else in the PropertyArray or the dictionary header (M v8/v8@13.8.258.54
  src/objects/js-objects.cc:748-776 `SetHashAndUpdateProperties`; :808 `SetIdentityHash`, :837
  `GetIdentityHash`, :859 `GetOrCreateIdentityHash`). No map change, no property lookup (D).
- `Map.prototype.get/has/set` and `Set.prototype.has` are CSA built-ins (M
  src/builtins/builtins-collections-gen.cc:1584, :1607, :1733, :2258).
- Jitless: yes.
- 13.6 -> 13.8: builtins-collections-gen.cc commits are `ef75832f2e` (flagged undefined double) and
  context refactors (M: log).

## 2. ep9 now

### 2.1 The same work in ep9, and what it lacks

| V8 technique | ep9 code (M unless marked) | What ep9 lacks |
|---|---|---|
| T1 maps | shapes; `LINEAR_MAX` 8, `MAX_TRANSITIONS` 64, `MAX_FAST_PROPERTIES` 1020 (ep9@origin/m2/m16 crates/ep9_vm/src/shape.rs:229, :231, :233); `ShapeState` :280-297 | 64 transitions per shape vs 1,536 in V8 (M both); effect on targets not measured (G) |
| T2 dictionary | fast shape descriptors, dictionary PROPS / PROPS_INDEXED, delete of a non-last property -> dictionary (ep9@origin/m2/m16 crates/ep9_vm/src/props.rs:1-24) | no keyed-add soft limit like V8's 12 (D: no such rule in props.rs:1-24); a delete of the last property stays fast in ep9 (M props.rs doc), so here ep9 does less work than the V8 path I read (D) |
| T3 prototypes | prototype mode with PROTO_INFO and a unique shape (ep9@origin/m2/m16 crates/ep9_vm/src/shape.rs:1533-1563); validity cells; IC_HANDLER kinds PROTO_LOAD, MISSING, PROTO_DICT_LOAD (ep9@origin/m2/m16 crates/ep9_vm/src/ic.rs:1-80) | MISSING handlers are per site, not shared per prototype as in `1f0d96e887` (D: ic.rs doc names per-site handler cells) |
| T4 lazy vectors | vector at a call-count threshold, made at calls and polls (ep9@origin/m2/m16 crates/ep9_vm/src/feedback.rs:14-35) | nothing in this area (D) |
| T5 named ICs | mono / poly 2-4 / mega, Smi handlers FIELD_IN_OBJECT, OUT_OF_LINE, ARRAY_LENGTH, STRING_LENGTH, SLOW (ep9@origin/m2/m16 crates/ep9_vm/src/ic.rs:1-80; `POLY_CASES` 4 at :135) | nothing large (D); property access/IC class was 6.7% of UniPoker CPU (M PR:276; profile is pre-ADF) |
| T6 stub cache | 8,192 entries, key (op, ShapeId, name), flushed every GC, probed in the mega branch; TS test 29.09M of 29.16M mega loads hit (ep9@origin/m2/m16 crates/ep9_vm/src/stub_cache.rs:1-50) | no gap found (D) |
| T7 keyed loads | T0 fast body: int32 key >= 0, Array receiver, element present (ep9@origin/m2/m16 crates/ep9_vm/src/interp/ops.rs:2722-2740); else `keyed_ic::fast_get` is always cold (ep9@origin/m2/m16 crates/ep9_vm/src/keyed_ic.rs:146-149); cold path `property::get_keyed` (ep9@origin/m2/m16 crates/ep9_vm/src/property.rs:253-277) | holes and out-of-bounds are never hits ("its bits differ per execution, and the key half has no room to remember them", M keyed_ic.rs:41-46); no name feedback for string/symbol keys (M keyed_ic.rs:16-22: the key half is a shape or the hole); a string key goes through `to_property_key` + generic `get` (M property.rs:253-277) |
| T8 keyed stores | hit = present Array element, value fits the kind (ep9@origin/m2/m16 crates/ep9_vm/src/keyed_ic.rs:24-33); grow case `grow_in_place` refuses while `proto_index_keys` (M keyed_ic.rs:230-290); `fast_define_own`, `fast_sta_in_array_literal`, `fast_has` always cold (M keyed_ic.rs:338-370) | kind transitions on store are cold (M keyed_ic.rs:29-31); DefineKeyedOwn and `in` have no IC (M) |
| T9 kinds / sites | elements kinds incl. INT32, DOUBLE, ELEMENTS, DICT (M keyed_ic.rs:24-28; ep9@origin/m2/m16 crates/ep9_vm/src/elements.rs:760-770); ALLOC_SITE handler: arrays born in the kind the site reached (ep9@origin/m2/m16 crates/ep9_vm/src/literal_site.rs:1-30) | no COW boilerplate elements (D: literal_site.rs:1-60 describes a copy per literal; no COW word found in literal_site.rs, elements.rs, object.rs: M grep); `new Array(n)` allocates no capacity (M ep9@origin/m2/m16 crates/ep9_vm/src/natives.rs:888-899 `new_array(rt, 0)` + `array_set_length`; ep9@origin/m2/m16 crates/ep9_vm/src/object.rs:1361-1425 sets length only); the first store 1,024 or more past the capacity moves the array to DICTIONARY (M object.rs:1290; `ARRAY_GAP` 1024 at elements.rs:480). So `new Array(5000)` filled from the top down becomes a dictionary array in ep9 and stays dense in V8 (D from these lines and T9) |
| T10 protector | one static fuse "no-elements prototypes" for all realms (ep9@origin/m2/m16 crates/ep9_vm/src/fuse.rs:85-87, :1042-1050, :1134-1147); popped when any prototype-mode object has an index key or is a routed kind (ARGUMENTS, MODULE_NAMESPACE, PROXY, PROXY_CALLABLE) or a view (ep9@origin/m2/m16 crates/ep9_vm/src/shape.rs:1514-1531, :1556-1562) | scope: ep9 pops on any prototype; V8 only on the 3 initial prototypes (D: T10 vs these lines). The JetStream harness makes `new Proxy({}, ...)` the `__proto__` of plain objects in every realm (M third_party/bench-jetstream/JetStreamDriver.js:691-703), so ep9's fuse is popped in every JetStream workload and V8's protector is not (D) |
| T10 other fuses | the registry names "Array species", "Array iterator", "String iterator", "Map iterator", "Set iterator", ... (M fuse.rs:200-212) | only index 6 is wired; "the others read not intact" (M fuse.rs:85-87) |
| T11 push/pop | `array_push` VM native: fast loop unless `proto_index_keys`, read-only length or overflow (ep9@origin/m2/m16 crates/ep9_vm/src/natives.rs:1624-1658); else `push_with_set`: per element `key::number_key` (an atom) + `property::set` (M natives.rs:1683-1709; ep9@origin/m2/m16 crates/ep9_vm/src/key.rs:99-110); `pop` template 6 (ep9@origin/m2/m16 crates/ep9_builtins/src/array.rs:2318) | with the fuse popped every push makes or looks up an index string; V8's slow push uses an integer key (D: T11 vs these lines); pop has no dense path (M array.rs:1-30 table) |
| T12 shift/unshift | ARRAY-DENSE-FAST `dense_shift`: memmove-style in budget chunks (ep9@origin/m2/m16 crates/ep9_vm/src/abi/dense.rs:1-140; ep9@origin/m2/m16 crates/ep9_builtins/src/array.rs:1759); unshift template 6 (M array.rs:2225) | no left-trim: a shift of a long array is O(n) (D: dense.rs moves elements); unshift generic (M) |
| T13 indexOf | ADF `dense_index_of` / `dense_last_index_of` / `dense_includes`, stop at a hole, one budget unit per index (M array.rs:1-30 table; dense.rs:1-140) | no SIMD (D: dense.rs doc names no SIMD); the remaining cost after ADF is not profiled (G) |
| T14 callbacks | template 6 `each`: per element poll, `has_index`, `get_index`, `cx.call` (ep9@origin/m2/m16 crates/ep9_builtins/src/array.rs:392-445); `map`/`filter`/`slice`/`splice`/`concat`/`flat`/`flatMap` call `array_species_create` = `Get(O,"constructor")` + `@@species` each call (M array.rs:333-390) | no dense loop with a recheck; no species fuse (M fuse.rs:85-87); a callback from Rust is a Rust -> JS entry with its own dispatch run (M ep9@origin/m2/m16 crates/ep9_vm/src/call.rs:1-10 table row "Rust -> JS") |
| T15 slice/splice | template 6 (M array.rs: `slice` :1818, `splice` :1937, `concat` :1088, `fill` :1248, `reverse` :1691) | no FastJSArray copy (D) |
| T16 join | VM native (M array.rs:5-6); number keys and strings use a number-to-string cache (M key.rs:96-110 "the isolate's number cache (H19-Q6)") | not checked against V8's split caches (open question) |
| T17 sort | `collect_items` per element `has_index` + `get_index`, then `sorted_order`: stable bottom-up merge sort of indices with 2-3 `Vec` allocations, primitives converted to strings once (ep9@origin/m2/m16 crates/ep9_builtins/src/array.rs:582-760) | no per-kind copy, no binary insertion sort for short runs, no Smi compare without strings (D: T17 vs these lines) |
| T18 Proxy | `proxy::trap`: native stack check, revoked check, `atoms::intern_str(name)`, `property::get_from(handler, key)` (generic, no IC), callable check (ep9@origin/m2/m16 crates/ep9_vm/src/proxy.rs:272-316); `call_trap` = `call::call_function` (M :325); invariant check reads a full descriptor `property::get_own_property` (M :337); `get` :887-940, `set` :942; static atoms include "get" and "set" but not "has", "deleteProperty", "ownKeys" (M ep9@origin/m2/m16 crates/ep9_vm/src/atoms.rs:100-101, list; `intern_str` :417-432) | no IC for the trap lookup; a full descriptor even when the target property is configurable; trap names other than get/set are hashed per call (D) |
| T19 private | own lookup per access, no prototype walk, "no IC (C7: T0 records no keyed IC; ic.rs asserts that IC code never sees a private key)" (ep9@origin/m2/m16 `private.rs:1-30` in crates/ep9_vm/src/interp/slow); brands are private names (M) | no IC at all (M) |
| T20 for-in | `for_in_keys` builds a new key array each loop, walking the chain with seen lists (ep9@origin/m2/m16 crates/ep9_vm/src/property.rs:1313 onward); `for_in_next` does a `for_in_has` lookup per key, cold (ep9@origin/m2/m16 crates/ep9_vm/src/interp/slow/iter.rs:335-370) | no enum cache, no map check to skip the filter, no enumerated keyed load (D) |
| T21 key add cache | none found (G: not searched beyond the bytecode list) | low value (T21 counts) |
| T22 identity hash | hash stored as an own property under a VM-internal private name, flag bit `FLAG_HASH_PRESENT`; lookup = `props::own_get(o, hash_key)`; first use = `props::own_add` (ep9@origin/m2/m16 crates/ep9_vm/src/ordered_table.rs:319-337) | each object-key Map/WeakMap op does a property lookup; the first use adds a property, which changes the key object's shape (D: `own_add` on a fast object adds a descriptor) |

### 2.2 Measured cost (profiles and runs)

Ratios at m17-p7 (x64 VM, provisional; columns: line ratio, m17-p7 ratio, V8 jitless drift):

| Workload | m17-p7 ratio | Source | Profile |
|---|---|---|---|
| ai-astar | 0.635 (line 0.204, ep9 change 3.198) | M PROG:741 | yes, pre-ADF (PF) |
| UniPoker | 0.601 (line 0.348) | M PROG:745 | yes, pre-ADF (PR) |
| FlightPlanner | 0.663 | M PROG:752 | none |
| Sunspider | 0.622 | M PROG:758 | none |
| Air | 0.635 | M PROG:765 | none |
| raytrace-private-class-fields | 0.609 (public twin 1.090) | M PROG:767, :761 | none |
| proxy-vue | 0.714 | M PROG:768 | none |
| proxy-mobx | 0.651 | M PROG:770 | none |
| hash-map | 0.704 (ep9 change 0.988) | M PROG:772 | none |
| ML | 0.777 (ep9 change 0.943) | M PROG:774 | none |

Profile facts (Mac):

- ai-astar before ADF: `Array.prototype.indexOf` 59.2% of CPU (leaves `own_index` 16.9%,
  `index_digits` 12.4%, `element_get` 9.3%, `find_index` 8.6%) (M PF:120); `push` 10.3% on
  `push_with_set` (M PF:74, :126, :255); T0 handlers 22.4% (M PF:255).
- ARRAY-DENSE-FAST (Mac): ai-astar 53.3 -> 141.7, UniPoker 69.9 -> 100.2 (M PROG:578-579).
  Merged at m17-p7 (D: the m17-p7 ai-astar change 3.198 at PROG:741 matches).
- Harness proxy micro test: 1,000,000 pushes: ep9 17-18 ms plain, 88-93 ms with a Proxy as
  `__proto__` somewhere, 17-18 ms with a Proxy that is not a prototype; node --jitless 12-13 ms
  both ways (M PF:127). Whole workloads with the harness `__proto__` renamed: ai-astar mean
  iteration 96.3/99.7 -> 85.3/90.5 ms (about 10%); 7 other profiled workloads: no change above
  noise (M PF:128).
- UniPoker before ADF: `shift` 34.3% (M PR:72, :129); `sort` 7.3%, of which 4.2 points are the
  comparator JS (M PR:129); T0 dispatch class 31.5% (M PR:87); property access/IC + calls +
  string + builtins classes 14.2 points (M PR:88).
- Counts: ai-astar per iteration `indexOf` 4,436 calls scanning 4,835,364 elements, `push`
  151,716, `pop` 24,229, `unshift` 446 moving 99,235 elements (M WL:67). UniPoker `shift` 40,000
  moving 1,660,000, `sort` 8,000 of 5 elements with 56,059 comparator calls, `join` 8,000 (M WL:73).
- No profile exists for hash-map, proxy-vue, proxy-mobx, Air, FlightPlanner, ML, Sunspider or
  raytrace-private-class-fields (M: RPT:115 "No profile, no cause" for the 12 "?" workloads;
  RPT:114 private fields "no IC").

### 2.3 What the target sources do (to tie levers to workloads)

- hash-map: keys are the integers 0..89,999 (M third_party/bench-jetstream/simple/hash-map.js:574-579).
  `put` reads `this._elementData[index]` before it adds (M :441-445 `_findKeyEntry`, :459-468),
  and for a new key that bucket is still empty, so each new key reads a hole or past the
  capacity (D: index = key & (length - 1) = key while key < length; the load factor 0.75 keeps
  key < length). `_rehash` reads `newData[index]` for each entry and appends in index order
  (M :494-514; D: before a rehash each bucket holds at most 1 key, so the stores are ascending).
  So per iteration about 90,000 hole reads in `put` plus the rehash reads, and about as many
  appends (D: counts from the code, not measured). With ep9's fuse popped, each hole read walks
  the chain and each append misses the grow case (D: T7/T8/T10 rows in 2.1).
- proxy-vue: every reactive read calls `Fe.get(target)` on a WeakMap (object key), then
  `.get(key)` on a Map (M third_party/bench-jetstream/proxy/vue-bundle.js: text
  `Fe.get(n),t=(e||Fe.set(n,e=new Map),e.get(r))`). The bundle has 11 `new WeakMap`, 7 `new Map`,
  18 `new Set`, 6 `new Proxy`, 6 `Reflect.get`, 2 `Reflect.ownKeys` (M: grep counts).
- proxy-mobx: 11 `new Map`, 8 `new Set`, 2 `new Proxy` (M: grep counts in mobx-bundle.js).
- Air: `new Proxy(this._successors, {get, set})` over an array (M
  third_party/bench-jetstream/ARES-6/Air/basic_block.js:75); Map/Set in liveness (M, earlier read).
- ML: `class Matrix extends abstractMatrix(Array)` with a `static get [Symbol.species]` and
  `get(row, col)` / `set(row, col, v)` doing `this[row][col]` (M
  third_party/bench-jetstream/ARES-6/ml/index.js:4553-4600, :2557); about 30 `new Array(n)` sites
  filled by index loops (M :287-972); method counts `.sort(` 7, `.slice(` 5, `.concat(` 5,
  `.splice(` 4 (M: grep).
- FlightPlanner: classes and `extends`; 27 `.get(`, 13 `.match(`, 4 `.indexOf(`, 3 `.push(`
  (M: grep counts in RexBench/FlightPlanner/flight_planner.js). Few array built-ins (D).
- Sunspider crypto: `bin[i>>5] |= ...` on `Array()` reads a missing element once per new word
  (M third_party/bench-jetstream/SunSpider/crypto-md5.js:201-204, crypto-sha1.js:147-150).
- raytrace-private-class-fields: 234 `#` uses (M: earlier grep).

## 3. Levers for ep9

Size marks: D = derived from a measurement; G = guess. "Geomean" = JetStream 34-workload geomean;
one workload moving by x moves it by x^(1/34) (D).

```text
 priority by (size x confidence) / work
   L1 NOELEM-SCOPED ........ D for ai-astar (+~10%), G for 6 more   | S-M work
   L8 PRIVATE-NAME-IC ...... up to x1.79 on one workload (D bound)  | M work
   L3 KEYED-HOLE-OOB ....... G, hash-map + Sunspider                | S-M work
   L10 PROXY-TRAP-FAST ..... G, proxy-vue/mobx + Air                | M work
   L11 HASH-IN-CELL ........ G, proxy-vue (WeakMap per reactive get)| M-L work
   L4 ARRAY-ITER-FAST, L5 SPECIES-FUSE, L6 SORT-TIMSORT,
   L7 SLICE-SPLICE-POP-DENSE, L2 PUSH-INDEX-KEY, L9 KEYED-NAME-IC,
   L12 NEW-ARRAY-PRESIZE, L13 FORIN-ENUM-CACHE ... G, small each
```

### L1 NOELEM-SCOPED: narrow the no-elements fuse like V8's NoElements protector

- Copies: T10. Pop only when an index key or a routed kind appears on a realm's intrinsic
  %Object.prototype%, %Array.prototype% or %String.prototype% (v8/v8@13.8.258.54
  src/execution/isolate.cc:6336-6350), and give each fast path a receiver check "the array's
  prototype is this realm's intrinsic %Array.prototype%" (v8/v8@13.8.258.54
  src/builtins/cast.tq:533-551). For other chains, walk the prototypes like
  `BranchIfPrototypesHaveNoElements` (v8/v8@13.8.258.54 src/ic/accessor-assembler.cc:5349-5395)
  or keep the slow path.
- ep9 files: ep9@origin/m2/m16 crates/ep9_vm/src/shape.rs:1494-1563 (`proto_index_keys`,
  `note_proto_index_key`, `may_have_index_keys`, `proto_info_for`), crates/ep9_vm/src/fuse.rs
  (`NO_ELEMENTS_PROTOTYPES` :1042-1050, `pop_no_elements` :1134-1147), the pop callers
  crates/ep9_vm/src/object.rs:1218, :1347, crates/ep9_vm/src/property.rs:628,
  crates/ep9_vm/src/props.rs:468, and the readers crates/ep9_vm/src/natives.rs:1637,
  crates/ep9_vm/src/keyed_ic.rs:230-290, crates/ep9_vm/src/property.rs:513-532, :2078-2090.
- Workloads: ai-astar about +10% (D: PF:128 harness-renamed run); hash-map, Sunspider crypto,
  ML, Air, FlightPlanner 0-5% each (G: they push or read holes, 2.3; PF:128 saw no change on the 7
  profiled ones, none of which is in this list except ai-astar). Geomean about +0.3% from ai-astar
  alone (D: 1.10^(1/34)), up to +0.8% with the G ones (G).
- Jitless: the V8 technique runs under --jitless (T10).
- Risk: the fuse today also answers "no inherited setter, getter or read-only property decides a
  `[[Set]]` of an index" (M shape.rs:1494-1499 doc). A scoped fuse must keep that answer for every
  chain: an array whose own chain holds a proxy, an arguments object or a view must still take
  `[[Set]]` (spec order: trap/setter calls, then `length`). Cross-realm chains (M fuse.rs: "a
  prototype chain can cross realms") need the receiver check per realm. GC: no new allocation;
  a per-op chain walk must not hold raw pointers across a GC point.
- Test: VM tests: (a) with `Object.setPrototypeOf({}, new Proxy({}, {}))` alive, push / grow /
  hole read on a plain array take the fast path (count via a debug counter); (b) an array whose
  `__proto__` is a proxy with a `set` trap still calls the trap for `push` in spec order;
  (c) `Object.prototype[5] = 1` then a hole read sees 1; (d) cross-realm array with a foreign
  prototype. test262 built-ins/Array and built-ins/Proxy subsets; release-profile run.

### L2 PUSH-INDEX-KEY: no index string in the slow push

- Copies: T11 (`GenericArrayPush` keys by integer, v8/v8@13.8.258.54
  src/builtins/builtins-array.cc:444-449).
- ep9 files: ep9@origin/m2/m16 crates/ep9_vm/src/natives.rs:1683-1709 (`push_with_set`), use the
  index ObjectOps (`property::set_index`, ep9@origin/m2/m16 crates/ep9_vm/src/property.rs:2175-2201)
  for `len` <= 2^32 - 2, keep `number_key` above that.
- Workloads: part of ai-astar's 10.3% push (G); array-likes and arrays with a read-only length
  anywhere (G). Mostly covered by L1 for Arrays (D).
- Jitless: yes (T11).
- Risk: low. Spec order unchanged (`Set` per element, then `length`). An array-like with length
  >= 2^32 - 1 needs the string key (ToString of a non-index number).
- Test: push on `{length: 2**32 - 2}` and `{length: 2**53 - 2}`; push through an index setter on
  Array.prototype; compare call order with a logging proxy.

### L3 KEYED-HOLE-OOB: holes and out-of-bounds reads as keyed-load hits

- Copies: T7 load modes (v8/v8@13.8.258.54 src/ic/ic.cc:1290-1330; the hole and OOB arms at
  src/ic/accessor-assembler.cc:692, :707; handler bits in src/ic/handler-configuration.h:44-131).
- ep9 files: ep9@origin/m2/m16 crates/ep9_vm/src/interp/ops.rs:2722-2740 (array path),
  crates/ep9_vm/src/keyed_ic.rs:146-149 (`fast_get`) and its slot rules (:36-49: today a hole/OOB
  is never a hit because the record bits differ per execution); a load-mode bit in the slot
  (set once on the first cold hole/OOB, as V8 does in the handler).
- Workloads: hash-map (about 90,000 empty-bucket reads per iteration plus rehash reads, 2.3; G:
  2-8%), Sunspider crypto-md5/sha1 (G: 0-2% of Sunspider), ML / Air (G: small).
- Jitless: yes (T7).
- Risk: a hit must return undefined only when no prototype can have that index: needs L1's
  receiver check or a chain walk; never for typed arrays, strings, arguments, proxies. The record
  rule (M keyed_ic.rs:36-49; MODES-D17) feeds T1: keep the HOLE / OUT_OF_BOUNDS facts exact (record
  once, then a mode bit). GC: none (no allocation).
- Test: hole read before and after `Array.prototype[3] = 'x'`; OOB read on an array whose
  `__proto__` is a proxy with a `get` trap (the trap must run); facts export test for the bits.

### L4 ARRAY-ITER-FAST: dense loops with a recheck for the callback built-ins

- Copies: T14 (`FastJSArrayWitness` v8/v8@13.8.258.54 src/objects/js-array.tq:223-326; e.g.
  `FastArrayMap` src/builtins/array-map.tq:221-257, `FastArrayForEach`
  src/builtins/array-foreach.tq:68).
- ep9 files: ep9@origin/m2/m16 crates/ep9_builtins/src/array.rs (`each` :392-445, `map` :1545,
  `filter` :1276, `for_each` :1420, `find` :1320, `every` :1238, `some` :1862, `reduce_with`
  :1583), plus a dense read with recheck in crates/ep9_vm/src/abi/dense.rs (shape, length and
  fuse unchanged since the last step).
- Workloads: ML, Air, UniPoker, FlightPlanner (G: each uses a few of these; 0-3%). proxy-vue/mobx
  arrays are proxies, so V8 also takes the generic path there (D: `Cast<FastJSArrayForRead>`
  fails on a proxy, array-map.tq:283).
- Jitless: yes (T14).
- Risk: the callback can change the array, its length, its kind, its prototype or the fuse:
  recheck before every element and fall back at the same index (as array-map.tq:250-252). A hole
  must still be skipped (HasProperty false) only when the chain has no elements. GC: the callback
  is a GC point; hold the array in a `Local`, reread the store after each call.
- Test: test262 built-ins/Array/prototype/{map,filter,forEach,...}; callbacks that push, pop,
  set `length`, add `Array.prototype[i]`, or change the prototype mid-loop.

### L5 SPECIES-FUSE: wire the "Array species" fuse

- Copies: T14/T15 ArraySpecies protector (v8/v8@13.8.258.54 src/builtins/cast.tq:585-622;
  src/builtins/array-map.tq:278-283; src/builtins/array-filter.tq:135-144).
- ep9 files: ep9@origin/m2/m16 crates/ep9_vm/src/fuse.rs (static index 0 "Array species" exists
  but is not wired, :85-87, :200-212); pop sites: a write of `constructor` on %Array.prototype% or
  on an Array, a write of `@@species` on %Array%; reader in
  crates/ep9_builtins/src/array.rs:333-390 (`array_species_create`).
- Workloads: ML (`slice`/`concat`/`splice`; its Matrix subclass has its own species getter at
  ml/index.js:2557, which must keep the slow path), proxy-* (G), UniPoker (G). Size G: 0-1% each.
- Jitless: yes.
- Risk: the fuse must cover subclass instances (their `constructor` is found on a different
  prototype: the receiver check "prototype is the intrinsic %Array.prototype%" handles it, as in
  cast.tq:533-551). Observable: skipping `Get(O, "constructor")` is only allowed when no getter can
  run (data property on the intrinsic prototype).
- Test: test262 Symbol.species tests for Array; a subclass with and without species; a getter on
  `Array.prototype.constructor` that counts calls.

### L6 SORT-TIMSORT: copy the per-kind work-array sort

- Copies: T17 (v8/v8@13.8.258.54 third_party/v8/builtins/array-sort.tq:1272, :1416, :486, :324).
- ep9 files: ep9@origin/m2/m16 crates/ep9_builtins/src/array.rs:582-760 (`collect_items`,
  `sorted_order`, `merge_sort`), a dense copy-out/copy-back in crates/ep9_vm/src/abi/dense.rs.
- Workloads: UniPoker (sort 7.3%, comparator JS 4.2 points, so at most 3.1 points of CPU in the
  Rust part: D from PR:129; profile is pre-ADF), ML (7 sort sites, G), proxy-* (sort through a
  proxy: generic in both engines, D). Size: UniPoker up to +3% (D bound), others G small.
- Jitless: yes.
- Risk: comparator side effects; spec allows any comparison sequence but the Get/Set/Has calls
  on the receiver are observable for non-dense receivers (keep the generic path there). Holes and
  undefined go last. GC: the work array must be rooted (`ScratchList` today, M array.rs:582-588).
- Test: test262 Array.prototype.sort (stability, comparator throws, comparator mutates);
  5-element sorts (UniPoker shape) timed in a micro test.

### L7 SLICE-SPLICE-POP-DENSE: dense copies for the rest of the array built-ins

- Copies: T11 pop, T12 unshift, T15 (`HandleFastSlice` / `CloneFastJSArray`
  v8/v8@13.8.258.54 src/builtins/array-slice.tq:86-176; `FastArraySplice`
  src/builtins/array-splice.tq:160-210).
- ep9 files: ep9@origin/m2/m16 crates/ep9_builtins/src/array.rs (`pop` :2318, `unshift` :2225,
  `slice` :1818, `splice` :1937, `concat` :1088, `reverse` :1691, `fill` :1248),
  crates/ep9_vm/src/abi/dense.rs.
- Workloads: ai-astar (`pop` 24,229 and `unshift` 446 moving 99,235 elements per iteration, M
  WL:67; G: 1-3%), ML (G), Air (G).
- Jitless: yes.
- Risk: species (needs L5 for slice/splice/concat), length changes by `valueOf` of the arguments
  (re-check as array-slice.tq:98-104 and array-splice.tq:188). GC: new arrays allocate; keep
  sources in `Local`s.
- Test: test262 subsets for each method; arguments with `valueOf` that shrink the array.

### L8 PRIVATE-NAME-IC: cache private fields and brands by shape

- Copies: T19 (private field load as a keyed load with feedback,
  v8/v8@13.8.258.54 src/interpreter/bytecode-generator.cc:6180-6239; brand check as a keyed load,
  :6358-6412; misses src/ic/ic.cc:773-778, :1876-1940).
- ep9 files: ep9@origin/m2/m16 `private.rs` in crates/ep9_vm/src/interp/slow (keyed get/set/define),
  crates/ep9_vm/src/ic.rs (today asserts IC code never sees a private key, M private.rs:1-30),
  crates/ep9_vm/src/keyed_ic.rs or a named-IC slot for private sites; the front end slot
  assignment for private accesses (G: file not read).
- Workloads: raytrace-private-class-fields 0.609 vs public twin 1.090 (M PROG:761, :767). If
  private access matched public access the ratio could rise up to x1.79 (D: 1.090 / 0.609; an
  upper bound). Geomean up to +1.7% (D: 1.79^(1/34)). R34 puts cause 7 at 2.2% of the log gap
  (M RPT:114).
- Jitless: yes (T19).
- Risk: a private name never walks the prototype chain and never reaches a proxy trap
  (TypeError); "add" must throw if present, "set" must throw if absent; brand checks run before
  the access (spec order). A hit for a private key must not be shared with a public key of the
  same shape slot. GC: the IC key half stays weak, as today.
- Test: test262 language/statements/class/elements (private fields, methods, accessors, static);
  return-override constructor that adds a private field to a foreign object; proxy receiver.

### L9 KEYED-NAME-IC: name feedback for string and symbol keys

- Copies: T7 name feedback and the generic keyed load with an internalized-string lookup
  (v8/v8@13.8.258.54 src/ic/accessor-assembler.cc:3597-3724, :3726-3807, :3809).
- ep9 files: ep9@origin/m2/m16 crates/ep9_vm/src/keyed_ic.rs (record the key atom with the
  shape), crates/ep9_vm/src/interp/ops.rs:2722-2740, crates/ep9_vm/src/property.rs:253-277; reuse
  the stub cache (crates/ep9_vm/src/stub_cache.rs) for the megamorphic case.
- Workloads: proxy-vue/mobx (`Reflect.get(target, key, receiver)` and `target[key]` in traps, G),
  ML / Air / FlightPlanner (G). Size G: 0-4% on proxy-*.
- Jitless: yes.
- Risk: a key that is a string but not an atom must be looked up in the atom table without making
  a new atom (V8 does this "on the fly"); index-like strings ("1") must take the element path.
  GC: none on a hit.
- Test: computed keys from string concat, symbols, "01" vs "1", keys that name accessors.

### L10 PROXY-TRAP-FAST: cheaper trap lookup and invariant check

- Copies: T18 (`ProxyGetProperty` v8/v8@13.8.258.54 src/builtins/proxy-get-property.tq:14-60;
  `GetInterestingMethod` src/builtins/base.tq:1864; `CheckGetSetTrapResult`
  src/builtins/builtins-proxy-gen.cc:210-316; the IC proxy handler src/ic/ic.cc:1365-1430).
- ep9 files: ep9@origin/m2/m16 crates/ep9_vm/src/proxy.rs:272-337 (`trap`, `call_trap`,
  `target_desc`), :887-960 (`get`, `set`), crates/ep9_vm/src/atoms.rs (static atoms for "has",
  "deleteProperty", "ownKeys", "getOwnPropertyDescriptor", "defineProperty", "apply",
  "construct"), crates/ep9_vm/src/exotic.rs:300-370 (routing).
- Parts: (a) a per-proxy-site cache of (handler shape -> trap slot) for a data-property trap;
  (b) static atoms so no hash per call; (c) invariant check that first asks "does the target have
  an own non-configurable property with this key" and skips the descriptor when not.
- Workloads: proxy-vue 0.714, proxy-mobx 0.651, Air (array proxy) (M PROG:768, :770, :765). Size
  G: 3-10% on proxy-*, 0-2% on Air.
- Jitless: yes.
- Risk: `GetMethod(handler, "get")` runs every time in the spec: a cache is only unobservable when
  the trap is a data property and the handler's shape (and chain) did not change. Revoked check
  first; stack depth. GC: the cache holds the shape weakly.
- Test: test262 built-ins/Proxy (all traps, invariants); a handler whose `get` is a getter that
  counts calls; a handler changed between calls.

### L11 HASH-IN-CELL: object identity hash without a property

- Copies: T22 (v8/v8@13.8.258.54 src/objects/js-objects.cc:748-776, :837, :859).
- ep9 files: ep9@origin/m2/m16 crates/ep9_vm/src/ordered_table.rs:319-337 (`identity_hash`), the
  object layout (a header word or slot), GC trace of the new word if it is a Value (G: an int32 in
  a raw word needs no trace).
- Workloads: proxy-vue (a WeakMap lookup with an object key on every reactive read, 2.3),
  proxy-mobx and Air (Map/Set with object keys, G). Size G: 2-6% proxy-vue, 0-3% others.
- Jitless: yes.
- Risk: object layout change touches every object kind (functions, proxies, arrays, dictionary
  objects); the hash must survive shape changes and freezing; today's private-property form is
  invisible to `[[OwnPropertyKeys]]` (M ordered_table.rs doc) and the new form must stay invisible.
  GC: if the word is raw, no trace; if it moves, the hash must stay (it is not an address).
- Test: Map/WeakMap/Set with object keys across `Object.freeze`, `delete`, dictionary mode,
  proxies, functions, cross-realm objects; GC stress run.

### L12 NEW-ARRAY-PRESIZE: allocate `new Array(n)` like V8

- Copies: T9 (v8/v8@13.8.258.54 src/objects/elements.cc:5664-5671, :867-870;
  src/builtins/builtins-array-gen.cc:1814-1824).
- ep9 files: ep9@origin/m2/m16 crates/ep9_vm/src/natives.rs:888-899 (`array_constructor`),
  crates/ep9_vm/src/object.rs:1361-1425 (`array_set_length` from capacity 0), crates/ep9_vm/src/object.rs:1290
  (`ARRAY_GAP` rule).
- Workloads: ML (about 30 `new Array(n)` then index fill, M 2.3), hash-map (`new Array(length)`
  per rehash), Sunspider crypto-sha1 `Array(80)`. Size G: 0-3% (ascending fills already grow by
  doubling in ep9, D object.rs:1315; the big win is for top-down or strided fills that ep9
  turns into DICTIONARY, D from object.rs:1290).
- Jitless: yes.
- Risk: memory for large n (V8 limits the eager form to `kInitialMaxFastElementArray`, M
  js-array.h:146-149; ep9 keeps the H18 "one high index keeps RSS flat" rule, M elements.rs:476-479:
  a presize of n up to a cap does not break it). Holes stay holes (no observable change).
- Test: `new Array(5000)` filled from 4999 down stays dense (debug kind query); `new Array(1e7)`
  RSS stays flat.

### L13 FORIN-ENUM-CACHE

- Copies: T20 (v8/v8@13.8.258.54 src/interpreter/interpreter-generator.cc:3151-3240;
  src/codegen/code-stub-assembler.cc:18025-18085).
- ep9 files: ep9@origin/m2/m16 crates/ep9_vm/src/property.rs:1313 onward (`for_in_keys`),
  crates/ep9_vm/src/interp/slow/iter.rs:335-370, crates/ep9_vm/src/interp/ops.rs:2686, :2703.
- Workloads: vue-bundle has 2 for-in, mobx 1, ML 1 (M: earlier grep counts). Size G: under 1%.
- Jitless: yes.
- Risk: keys deleted during the loop must not be visited (V8 rechecks the map each step and falls
  back to the filter); enum cache invalidation on shape change; prototype enumerables.
- Test: test262 for-in tests; delete/add during iteration; proto with enumerable keys.

### Not levers (checked, low value)

- T21 key add cache: 3 sites in all targets (M: grep, T21). No lever.
- T6 stub cache: ep9's hits 29.09M of 29.16M on the TS test (M stub_cache.rs:1-50). No lever.
- T4 lazy vectors: ep9 already lazy (M feedback.rs:14-35). No lever.
- T13 SIMD indexOf on top of ADF: ai-astar scans 4.8M elements per iteration (M WL:67); node
  scans at about 0.15 ns per element (M WL:67), so the scan is under 1 ms per iteration in node (M
  WL:67). ep9's per-element cost after ADF is not measured (G); measure before adding SIMD (see 4).

## 4. Open questions

1. Profiles for the 8 unprofiled targets (hash-map, proxy-vue, proxy-mobx, Air, FlightPlanner,
   ML, Sunspider, raytrace-private-class-fields). Every size for them above is G (M RPT:115).
   First check: share of time in `property::find_index`, `push_with_set`, `proxy::trap`,
   `ordered_table::identity_hash`, `private.rs` and template-6 loops.
2. Run the harness-renamed (`noproxy`) variant on all 34 workloads at m17-p7, not only the 8 of
   PF:128; this gives a D size for L1 per workload.
3. After ADF, how much of ai-astar (0.635) is left in `indexOf`, `push`, `pop`/`unshift` and T0?
   A new ai-astar profile at m17-p7 decides between L1, L7 and SIMD (T13).
4. Does node 24 / a 13.8 node build set `v8_enable_experimental_undefined_double`? (M: default
   false at BUILD.gn:486; node's gyp files not read.)
5. How often do ep9 shapes reach `MAX_TRANSITIONS` 64 (M shape.rs:231) in Air, ML, mobx,
   FlightPlanner, and what happens then? V8 allows 1,536 (M transitions.h:153).
6. Does the ep9 front end give private-name accesses a feedback slot today (needed by L8)? Not
   read.
7. Is the Rust -> JS entry per callback (M call.rs:1-10) a large part of template-6 callback
   loops? A micro test of `arr.forEach(f)` vs a JS loop calling `f` gives the answer before L4.
8. 13.8 `1f0d96e887` shares "not found" handlers per prototype. Count MISSING handler cells
   allocated per run in ep9 to see if sharing matters.
9. Which V8 number-to-string cache sizes (8192 Smi / 4096 double, M flag-definitions.h:761-762) does
   ep9's number cache compare with (M key.rs:96-110 names it, size not read)?
