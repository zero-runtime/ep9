# R35 area B: Promise, async/await, microtasks, generators

V8 13.8.258.54 (with the deltas from 13.6.233.17) compared with ep9 `origin/m2/m16` (head ba6461f5).
Targets: doxbee-promise and doxbee-async. Written 2026-12-13. Key: `b-promise-async`.

This is a read-only study. I built nothing and ran no engine. I ran one small node script over
profiles that were already saved (section 0).

---

## 0. How to read this file

**Marks.** M = I read it in the code or in a result file. D = derived (the line says how).
G = a guess.

**Cites.** `v8/v8@13.8.258.54 <path>:<line>` and `ep9@origin/m2/m16 <path>:<line>`. A data file
is cited as `data: m16/<path>:<line>`, where `m16/` is the m16 data folder (local, not in the repo).

**Data sources.**

| Short name | File | What it holds |
|---|---|---|
| PG | `m16/data/pack1/PROGRESS.md` | scores at tag m17-p7, ep9 vs node 24.22.0 `--jitless` (section 7.2) |
| PF | `m16/data/pack1/jetstream-why/profiles.md` | doxbee-promise profile before PSF (F4 and 4.3) |
| PR | `m16/data/pack1/jetstream-why/profiles-rest.md` | doxbee-async profile before AAF (R7 and 4.1) |
| WL | `m16/data/pack1/jetstream-why/workloads.md` | per-iteration operation counts |
| PSF | PSF `handoff.md`, PSF `after-doxbee.json.gz`, `after-analyze.txt` | doxbee-promise after PROMISE-SPECIES-FAST, without AAF |
| AAF | AAF `handoff.md`, AAF `after-doxbee-async.json.gz`, `after-doxbee-promise.json.gz`, `after-analyze.txt` | after ASYNC-AWAIT-FAST, without PSF |

**How I got the D shares.** I copied AAF `incl.mjs` to my scratch folder and ran it
with node over the saved profiles. A share is the CPU of the samples that have a matching frame
anywhere on the stack (M: `incl.mjs` lines 1-2, 21-24). "iso" = share of the isolate thread's CPU.

**Caveat.** PSF and AAF were both built from base b4224644 and profiled apart (M: data:
AAF `handoff.md:3`, `:79`). The files I read hold no profile of the merged code (tags
m17-p7, m17-p8). So each ep9 cost below comes from one of the two partial builds. For a path that
only one lever touched, I expect the merged share to be close (G).

---

## 0.1 The short answer

Scores at m17-p7, ep9 JIT build vs node 24.22.0 `--jitless` (M: data: `m16/data/pack1/PROGRESS.md:747-748`):

| Workload | ep9 score | ratio ep9 / V8 jitless | V8 jitless is faster by (D: 1 / ratio) |
|---|---|---|---|
| doxbee-promise | 37.69 | 0.159 | 6.3x |
| doxbee-async | 87.50 | 0.420 | 2.4x |

**Diagram 1. doxbee-promise: one step "a handler returns `Promise.resolve(undefined)`".** Cells in
brackets. D: from the code walk in 2.2 and 2.3.

```
step                 ep9 now (origin/m2/m16)                       V8 13.8 (same with --jitless)
-------------------  --------------------------------------------  ---------------------------------
Promise.resolve(u)   promise[2] + resolving record[2]              JSPromise[1], fulfilled at once
                     + 2 closures[2]; call resolve() (host frame)  (promise-resolve.tq:27-77)
resolve d with P     generic Get "then"; job[1]                    then protector: no Get;
                                                                   ThenableJobTask[1]
thenable job         resolving record[2] + 2 closures[2];          shortcut: PerformPromiseThen(P,
                     call then() (host frame): d'[2] +             undefined, undefined, d):
                     reaction[2] + job[1]                          FulfillReactionJobTask[1]
reaction job         call resolve_d() (host frame); settle d'      ResolvePromise(d) directly
-------------------  --------------------------------------------  ---------------------------------
total                16 cells, about 840 B, 3 host-frame calls     3 objects, 15 tagged words, 0 calls
```

**Diagram 2. doxbee-async.** D: from the code walk in 2.4.

```
                     ep9 now                                       V8 13.8
-------------------  --------------------------------------------  ---------------------------------
async call           promise[2] + generator[2]                     register file + promise +
                                                                   async function object (3)
await (settled p)    generic Get "constructor"; AWAIT job[1];      no Get (species protector);
                     0 closures (AAF)                              await context + 2 closures +
                                                                   reaction job task (4)
resume               CallRuntime GeneratorGetResumeMode (cold)     InvokeIntrinsic: one field load
                     + 3 cold generator entries                    + 3 bytecode handlers
Promise.all element  about 9 cells, 3 host-frame calls, 2 Gets     1 closure + 1 reaction (2)
```

**Top levers** (sizes and gains are G; the basis is in section 3):

| # | Lever | Main workload | Size |
|---|---|---|---|
| L1 | THENABLE-JOB-SHORTCUT | doxbee-promise | S |
| L2 | PROMISE-RESOLVE-FAST | doxbee-promise (doxbee-async a little) | S |
| L3 | PROMISE-ALL-FAST | doxbee-async | M |
| L4-L6 | one-cell records, morph reaction into job, one-cell promise | both | M to L |
| L8 | GENERATOR-OPS-HOT | doxbee-async, js-tokens | M |

ep9 is already ahead of V8 13.8 in one place: an `await` makes no closures and no context (D: 2.6).

---

## 1. The V8 13.8 techniques (20)

### 1.0 What changed from 13.6.233.17 to 13.8.258.54 in this area

M: `git diff --stat 13.6.233.17 13.8.258.54` over the promise, async, microtask, generator and
protector files: 11 files, +45 / -36. Per-file `git log` gives these commits:

| Commit | Title | What it does here |
|---|---|---|
| d2ab66c2a9, 9817b57c19 (revert), cd4911e5a4 (reland) | [contexts] Unify context accessors after ContextCells | `LoadContextElement` becomes `LoadContextElementNoCell` in `builtins-async-*.cc`, `promise-all-element-closure.tq`, `promise-any.tq`. No logic change (M: diff of `builtins-async-gen.cc`). |
| 1127e80fd4 | [api] Add Isolate::[Get\|Set]ContinuationPreservedEmbedderDataV2() | `GetContinuationPreservedEmbedderData` gives undefined for data that is not a JS value (M: diff of `promise-misc.tq`). |
| 78091a7126 | [compiler] Optimize Date.prototype.getXXX() accessors | adds the NoDateTimeConfigurationChange protector (M: diff of `protectors.h`). |
| 1780f4cf4a | [typed array length loading] Switch to a protector-free approach | removes the TypedArrayLengthLookupChain protector (M: diff of `protectors.h`, `lookup.cc`). |
| 0e3531bce8 | Avoid many HeapObject::GetIsolate calls | JSPromise C++ code gets the isolate another way (M: `git log -S'promise->GetIsolate()'`; no logic change, G from the diff lines). |
| 5fbb6ba2d0 | Change order CreateGenerator and default param on bytecode generation | the generator object is made after the default-parameter code (spec order; M: commit message). |
| de7605cca6 | [M138-LTS][ignition] Add Smi check for jump table entry untagging | `CSA_SBXCHECK(TaggedIsSmi)` on the jump table entry in SwitchOnSmiNoFeedback and SwitchOnGeneratorState (M: diff of `interpreter-generator.cc`). |
| 47d530ca25, 9ed2114d7d, 38539e04a7, b592a780a0 | ContextCells | context cells; off under `--jitless` (M: `v8/v8@13.8.258.54 src/flags/flag-definitions.h:844-845`). |

No commit in the range touches `promise-then.tq`, `promise-abstract-operations.tq`,
`promise-resolve.tq`, `promise-jobs.tq`, `promise-reaction-job.tq`, `promise-constructor.tq`,
`promise-finally.tq`, `promise-all.tq`, `builtins-microtask-queue-gen.cc`, `microtask-queue.cc`,
`builtins-generator-gen.cc` or `interpreter-intrinsics-generator.cc` (M: per-file `git log`). The
promise protectors did not change (M: diff of `protectors.h`).

So in this area 13.8.258.54 does what 13.6.233.17 did (D). The comparator node 24.22.0 runs a V8
13.6 line (G: check with `node -p process.versions.v8`), so moving the target to 13.8 should not move
these two workloads by itself (D from the table; G for the rest of the engine).

### 1.1 Why all of this works under --jitless

`--jitless` means "Disable runtime allocation of executable memory". It turns off turbofan,
sparkplug and maglev, makes RegExp interpret, and turns off field type tracking and context cells
(M: `v8/v8@13.8.258.54 src/flags/flag-definitions.h:837-857`). Every technique below is in a
Torque/CSA builtin (TFJ, TFS, TFC), a bytecode handler (BCH) or C++ (M: kinds at
`v8/v8@13.8.258.54 src/builtins/builtins-definitions.h:25-43`). These are made when V8 is built, not at
run time, so `--jitless` keeps them (D). Protector cells are data and stay valid too (D: they are
not in the jitless implication list, `flag-definitions.h:843-857`).

So the answer "works under --jitless" is **yes** for all 20 techniques. Each block repeats the cite.

---

### T1. Builtins are made at build time

- **What.** The Promise, async, microtask and generator code is builtins: Torque/CSA (TFJ, TFS, TFC),
  bytecode handlers (BCH) and a few C++ builtins (M: `v8/v8@13.8.258.54 src/builtins/builtins-definitions.h:25-43`).
- **Fast path / slow path.** Not a fast path by itself. It is why the fast paths below cost the same
  with and without the JIT (D).
- **--jitless.** Yes (M: `v8/v8@13.8.258.54 src/flags/flag-definitions.h:837-838`; D: 1.1).
- **13.6 -> 13.8.** No change (D: 1.0).

### T2. Protector cells and one hook-flags word

- **What.** A guard is one load of a PropertyCell value and a compare with `kProtectorInvalid`
  (M: `v8/v8@13.8.258.54 src/codegen/code-stub-assembler.cc:7671-7676` for then,
  `:7706-7711` for species). The promise protectors are PromiseHook, PromiseThenLookupChain,
  PromiseResolveLookupChain and PromiseSpeciesLookupChain (M: `v8/v8@13.8.258.54 src/execution/protectors.h:61-66`).
- **Where they are cleared.** On the store side, in `LookupIterator::InternalUpdateProtector`
  (M: `v8/v8@13.8.258.54 src/objects/lookup.cc:200-343`). A cheap filter runs first: only names in
  the protector-name range go in (M: `v8/v8@13.8.258.54 src/objects/lookup-inl.h:326-357`,
  `v8/v8@13.8.258.54 src/roots/roots-inl.h:131-134`). The rules (M, `lookup.cc`):
  - `constructor` stored on a JSPromise or on Promise.prototype clears species (`:216-219`, `:240-242`);
  - `@@species` on the Promise constructor clears species (`:280-282`);
  - `resolve` on `%Promise%` clears resolve (`:324-330`);
  - `then` on a JSPromise, Object.prototype or Promise.prototype clears then (`:331-343`).
- **Hooks.** All promise hooks, the debugger and the async event delegate sit in one 32-bit flags
  word. `NeedsAnyPromiseHooks(flags)` is `flags != 0` (M: `v8/v8@13.8.258.54 src/codegen/code-stub-assembler.cc:17675-17717`).
  Setting a hook updates the PromiseHook protector (M: `v8/v8@13.8.258.54 src/execution/isolate.cc:6554-6571`).
- **Fast path when.** Protector valid, plus a map check: the receiver map is a JSPromise map whose
  prototype is the initial Promise.prototype (M: `v8/v8@13.8.258.54 src/builtins/promise-all.tq:80-90`,
  `v8/v8@13.8.258.54 src/builtins/promise-then.tq:16-23`).
- **Slow path it avoids.** Generic `GetProperty` walks for `then`, `constructor`, `resolve`, `@@species`.
- **--jitless.** Yes (D: 1.1).
- **13.6 -> 13.8.** Protector list: +NoDateTimeConfigurationChange (78091a7126),
  -TypedArrayLengthLookupChain (1780f4cf4a). `InvalidateProtector` now takes the isolate
  (M: diff of `protectors.cc`). Promise protectors unchanged (M).

### T3. `then` with an intact species chain makes one new promise and nothing else

- **What.** `PromisePrototypeThen`: if the species chain is intact, the result is `NewJSPromise(promise)`.
  No SpeciesConstructor Gets, no capability, no resolving functions
  (M: `v8/v8@13.8.258.54 src/builtins/promise-then.tq:26-86`, fast branch `:42-44`, `:55`).
  Handlers that are not callable become undefined (`:67-71`). Then `PerformPromiseThenImpl` (`:75`).
- **Fast path when.** Receiver map prototype is the initial Promise.prototype, species protector valid,
  not force-slow (M: `promise-then.tq:16-23`).
- **Slow path it avoids.** 2 Gets and a getter call (SpeciesConstructor), NewPromiseCapability
  (a context and 2 closures) (D).
- **--jitless.** Yes (TFJ builtin; D: 1.1).
- **13.6 -> 13.8.** No commit (M).

### T4. A native result promise is stored as itself, and the job settles it directly

- **What.** `PromiseReaction.promise_or_capability` holds a JSPromise (native case), a
  PromiseCapability (general case) or undefined (await) (M: `v8/v8@13.8.258.54 src/objects/promise.tq:32-41`).
  The reaction job settles a JSPromise with a direct `ResolvePromise` or `RejectPromise`, with no
  function call (M: `v8/v8@13.8.258.54 src/builtins/promise-reaction-job.tq:9-39`, `:41-67`). Undefined
  means await: nothing to settle (`:87-93`).
- **Slow path it avoids.** Calling the resolve or reject closure of a capability.
- **--jitless.** Yes (D: 1.1).
- **13.6 -> 13.8.** No commit (M).

### T5. Reaction list: prepend, then reverse at trigger time

- **What.** `PerformPromiseThenImpl` puts the new reaction at the head of the list
  (M: `v8/v8@13.8.258.54 src/builtins/promise-abstract-operations.tq:455-466`). `TriggerPromiseReactions`
  reverses the list, then morphs each reaction (`:156-195`). JSPromise has no tail field: only
  `reactions_or_result` and `flags` (M: `v8/v8@13.8.258.54 src/objects/js-promise.tq:34-35`).
- **Slow path it avoids.** A tail field and its updates on every `then` and settle (D).
- **--jitless.** Yes (D: 1.1).
- **13.6 -> 13.8.** No commit (M).

### T6. A reaction becomes its own job (no new object)

- **What.** `MorphAndEnqueuePromiseReaction` changes the map of the PromiseReaction to
  PromiseFulfillReactionJobTask or PromiseRejectReactionJobTask and writes the argument and the
  context in place. `static_assert`s keep the sizes and offsets equal
  (M: `v8/v8@13.8.258.54 src/builtins/promise-abstract-operations.tq:91-153`; layouts
  `v8/v8@13.8.258.54 src/objects/promise.tq:32-64`).
- **Slow path it avoids.** One allocation per reaction job (D).
- **--jitless.** Yes (D: 1.1).
- **13.6 -> 13.8.** No commit (M).

### T7. The handler context is taken when the job is queued

- **What.** `ExtractHandlerContext` follows bound functions and proxies to a JSFunction and takes its
  context; the job keeps it (M: `v8/v8@13.8.258.54 src/builtins/promise-abstract-operations.tq:47-88`,
  used at `:470-488`). `RunSingleMicrotask` enters that context
  (M: `v8/v8@13.8.258.54 src/builtins/builtins-microtask-queue-gen.cc:145-365`).
- **Slow path it avoids.** A realm lookup when the job runs (D).
- **--jitless.** Yes (D: 1.1).
- **13.6 -> 13.8.** No commit (M).

### T8. ResolvePromise skips the `then` Get when it can

- **What** (M: `v8/v8@13.8.258.54 src/builtins/promise-resolve.tq:89-188`):
  - hooks on, or self-resolution: go to the runtime (`:99-103`);
  - Smi or primitive: fulfill (`:109-117`);
  - then protector valid (`:123-129`) and the value has the IterResult map: fulfill, no Get (`:132-147`);
  - then protector valid and the value is a native promise with the initial prototype:
    `then` = the PROMISE_THEN_INDEX slot, no Get (`:149-158`);
  - else a generic Get (`:160-176`); then enqueue a PromiseResolveThenableJobTask (`:177-186`).
- **--jitless.** Yes (D: 1.1).
- **13.6 -> 13.8.** No commit (M).

### T9. The thenable job shortcut

- **What.** If `then` is the initial `Promise.prototype.then`, the thenable is a JSPromise, no hooks are
  on and the species chain is intact, the job does `PerformPromiseThen(thenable, undefined,
  undefined, promiseToResolve)` (M: `v8/v8@13.8.258.54 src/builtins/promise-jobs.tq:28-30`, `:58-60`).
  Else it makes the resolving functions and calls `then` (`:62-71`). The comment says the two forms
  perform "exactly the same (observable) steps" (M: `:52-57`).
- **Slow path it avoids.** A temporary JSPromise, 2 closures, their context, and a call of `then`
  (M: comment `:33-38`).
- **--jitless.** Yes (TFS builtin; D: 1.1).
- **13.6 -> 13.8.** No commit (M).

### T10. PromiseResolve, Promise.reject and `new Promise` make no capability for %Promise%

- **PromiseResolve** (M: `v8/v8@13.8.258.54 src/builtins/promise-resolve.tq:27-77`): a JSPromise with
  the initial prototype and a valid species protector has a known `constructor` (no Get). If C is
  `%Promise%`, it returns the value or does `NewJSPromise` + `ResolvePromise`. A capability is made
  only for another C.
- **Promise.reject**: receiver `%Promise%` gives `NewJSPromise(kRejected, reason)`
  (M: `v8/v8@13.8.258.54 src/builtins/promise-abstract-operations.tq:513-537`, fast branch `:522-525`).
- **Promise constructor**: `newTarget == %Promise%` uses `NewJSPromise`
  (M: `v8/v8@13.8.258.54 src/builtins/promise-constructor.tq:58-84`). It still makes the resolving
  functions, because the executor gets them (G: spec step 8).
- **Slow path it avoids.** A context, 2 closures, and a call of the resolve closure (D).
- **--jitless.** Yes (D: 1.1).
- **13.6 -> 13.8.** No commit (M).

### T11. Promise.all, allSettled and any: a fast lane per element

- **What.**
  - The element index sits in the closure's hash field, so all element closures share one context
    (M: `v8/v8@13.8.258.54 src/builtins/promise-all.tq:41-55`).
  - "Already called" is `values[index] != PromiseHole`, no record
    (M: `v8/v8@13.8.258.54 src/builtins/promise-all-element-closure.tq:90-130`).
  - `GetPromiseResolve` gives undefined when the resolve chain is intact
    (M: `v8/v8@13.8.258.54 src/builtins/promise-abstract-operations.tq:559-594`).
  - Per element, when that is undefined, no hooks, species valid, and `nextValue` is a native promise
    with an intact then chain: `PerformPromiseThenImpl(nextValue, resolveElementFun,
    rejectElementFun, Undefined)`. No call of `Promise.resolve`, no `then` Get, no call of `then`,
    and no derived promise (M: `promise-all.tq:228-271`; the comment `:241-244` says the derived
    promise is only for DevTools and hooks).
  - The reject element of `all` is `capability.reject` itself (M: `promise-all.tq:112-114`).
- **--jitless.** Yes (D: 1.1).
- **13.6 -> 13.8.** `promise-all-element-closure.tq`: accessor rename only (cd4911e5a4) (M).

### T12. `catch` and `finally` skip the `then` Get

- **What.** `InvokeThen` uses the PROMISE_THEN_INDEX slot when the receiver map passes
  `IsPromiseThenLookupChainIntact` (M: `v8/v8@13.8.258.54 src/builtins/promise-misc.tq:391-409`).
  `catch` uses it (M: `v8/v8@13.8.258.54 src/builtins/promise-constructor.tq:89-99`). `finally` has a
  species fast path (M: `v8/v8@13.8.258.54 src/builtins/promise-finally.tq:180-186`) and uses
  `InvokeThen` (`:220`).
- **--jitless.** Yes (D: 1.1).
- **13.6 -> 13.8.** No commit (M).

### T13. Microtask queue: an off-heap ring buffer

- **What.**
  - `EnqueueMicrotask` stores the task in a ring buffer with no write barrier; it grows through a C
    call (M: `v8/v8@13.8.258.54 src/builtins/builtins-microtask-queue-gen.cc:533-580`).
  - Capacity is a power of two (M: `v8/v8@13.8.258.54 src/execution/microtask-queue.cc:103-114`).
  - The GC scans the buffer as roots and can shrink it (M: `microtask-queue.cc:217-242`).
  - The run loop is CSA (M: `builtins-microtask-queue-gen.cc:582-626`). Termination clears the
    buffer (M: `microtask-queue.cc:153-215`).
  - `RunSingleMicrotask` switches on the instance type and runs hooks only if the flags word is not 0
    (M: `builtins-microtask-queue-gen.cc:145-365`).
- **Slow path it avoids.** A heap cell per queue entry and a barriered link store (D).
- **--jitless.** Yes (D: 1.1).
- **13.6 -> 13.8.** No commit (M).

### T14. A hook-free lane

- **What.** Every hook step is behind the one flags word. `RunAnyPromiseHookInit` returns at once
  when the flags are 0 (M: `v8/v8@13.8.258.54 src/builtins/promise-misc.tq:251-264`).
- **--jitless.** Yes (D: 1.1).
- **13.6 -> 13.8.** No commit in `promise-misc.tq` apart from 1127e80fd4 (M).

### T15. Await

- **What** (M: `v8/v8@13.8.258.54 src/builtins/builtins-async-gen.cc:44-159`):
  - no wrapper promise for a native promise with the initial prototype and a valid species
    protector (`:54-100`); else a `constructor` Get; else `NewJSPromise` + `ResolvePromise`;
  - one await context (`MIN_CONTEXT_EXTENDED_SLOTS`, the generator in EXTENSION) and 2 closures of
    fixed SharedFunctionInfos per await (`:102-126`);
  - a throwaway promise only with hooks or the debugger (`:131-155`);
  - `PerformPromiseThen(promise, onFulfilled, onRejected, ...)` (`:157`).
  - The resume closure calls `ResumeGeneratorTrampoline`
    (M: `v8/v8@13.8.258.54 src/builtins/builtins-async-function-gen.cc:32-64`).
- **--jitless.** Yes (D: 1.1).
- **13.6 -> 13.8.** Accessor rename only (cd4911e5a4; M: diff of `builtins-async-gen.cc`).

### T16. AsyncFunctionEnter and AsyncFunctionResolve

- **What.** Three allocations: a register file (frame size + parameters, filled with undefined), a
  JSPromise, and a JSAsyncFunctionObject with a fixed map from the native context. Stores take no
  write barrier (M: `v8/v8@13.8.258.54 src/builtins/builtins-async-function-gen.cc:66-131`).
  `AsyncFunctionResolve` calls `ResolvePromise` directly (`:150-161`). `AsyncFunctionAwait` calls
  `Await` (`:198-219`).
- **--jitless.** Yes (D: 1.1).
- **13.6 -> 13.8.** Accessor rename only (cd4911e5a4) (M).

### T17. Interpreter intrinsics

- **What.** `BytecodeArrayBuilder::CallRuntime` emits `InvokeIntrinsic` when the id has an intrinsic
  (M: `v8/v8@13.8.258.54 src/interpreter/bytecode-array-builder.cc:1574-1589`). The list includes
  AsyncFunctionAwait/Enter/Reject/Resolve, the AsyncGenerator ids, CreateJSGeneratorObject,
  GeneratorGetResumeMode, GeneratorClose and CreateIterResultObject
  (M: `v8/v8@13.8.258.54 src/interpreter/interpreter-intrinsics.h:17-34`).
  - GeneratorGetResumeMode is one field load (M: `v8/v8@13.8.258.54 src/interpreter/interpreter-intrinsics-generator.cc:173-182`).
  - AsyncFunctionAwait and AsyncFunctionEnter are direct builtin calls (M: `:201-213`).
  - `BuildAwait` = await intrinsic, suspend, GeneratorGetResumeMode intrinsic, compare with kNext
    (M: `v8/v8@13.8.258.54 src/interpreter/bytecode-generator.cc:6113-6163`).
- **Slow path it avoids.** The generic runtime call path (D).
- **--jitless.** Yes (bytecode handlers are builtins; D: 1.1).
- **13.6 -> 13.8.** No commit in `interpreter-intrinsics-generator.cc` (M).

### T18. Generator suspend and resume in bytecode handlers

- **What.** `BuildSuspendPoint` saves `AllLiveRegisters()`, the allocated register range
  (M: `v8/v8@13.8.258.54 src/interpreter/bytecode-generator.cc:5753-5775`). SuspendGenerator,
  SwitchOnGeneratorState and ResumeGenerator are bytecode handlers
  (M: `v8/v8@13.8.258.54 src/interpreter/interpreter-generator.cc:3299-3387`). `ImportRegisterFile`
  copies the registers back and writes the StaleRegister marker into the array
  (M: `v8/v8@13.8.258.54 src/interpreter/interpreter-assembler.cc:1632-1668`).
- **--jitless.** Yes (D: 1.1).
- **13.6 -> 13.8.** de7605cca6 adds the Smi check on the jump table entry of SwitchOnGeneratorState
  (M: `interpreter-generator.cc:3361` and the diff). 5fbb6ba2d0 moves CreateGenerator after the
  default-parameter code (M: commit message).

### T19. Iterator results with a fixed map; AsyncGeneratorResolve fulfills directly

- **What.**
  - `AllocateJSIteratorResult`: the ITERATOR_RESULT_MAP from the native context, a fixed size, and 2
    stores with no barrier (M: `v8/v8@13.8.258.54 src/codegen/code-stub-assembler.cc:17016-17031`).
    The CreateIterResultObject intrinsic calls a builtin
    (M: `v8/v8@13.8.258.54 src/interpreter/interpreter-intrinsics-generator.cc:151-156`).
  - `AsyncGeneratorResolve` makes such a result and calls `FulfillPromise` directly when the then
    protector is valid, so there is no `then` Get (M: `v8/v8@13.8.258.54 src/builtins/builtins-async-generator-gen.cc:500-568`, `:544-555`).
- **--jitless.** Yes (D: 1.1).
- **13.6 -> 13.8.** `builtins-async-generator-gen.cc`: accessor rename only (cd4911e5a4) (M).

### T20. Small, fixed-layout internal objects

- **What.**
  - JSPromise = JSObject header (map, properties_or_hash, elements) + `reactions_or_result` + `flags`
    (M: `v8/v8@13.8.258.54 src/objects/js-objects.tq:8-16`, `v8/v8@13.8.258.54 src/objects/js-promise.tq:34-35`).
    So 5 tagged words (D).
  - `flags` packs the status (2 bits), has_handler, is_silent and a 27-bit async task id in one Smi
    (M: `js-promise.tq:5-10`).
  - Embedder fields default to 0 (M: `v8/v8@13.8.258.54 include/v8-promise.h:16-18`, `:118`).
  - PromiseReaction: 4 fields (+1 with continuation data); the job tasks: 4 fields (+1)
    (M: `v8/v8@13.8.258.54 src/objects/promise.tq:32-75`, `v8/v8@13.8.258.54 src/objects/microtask.tq:5-9`).
    These are Structs: no properties word, no elements word (D from the .tq).
  - `NewJSPromise` takes the Promise function's initial map (M: `v8/v8@13.8.258.54 src/builtins/promise-misc.tq:61-78`).
- **--jitless.** Yes (D: 1.1).
- **13.6 -> 13.8.** No commit (M).

---

## 2. ep9 now

### 2.1 Map: V8 technique -> ep9 code

| T | ep9 code | State |
|---|---|---|
| T1 | Promise code is Rust (M: data: `m16/data/pack1/jetstream-why/workloads.md:66`; `ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs`, `ep9@origin/m2/m16 crates/ep9_builtins/src/promise.rs`). The same code runs in the JIT build and the jitless build (D: the ratios are 0.097 / 0.099 and 0.297 / 0.295 for the two builds, M: WL:66, :70). | has |
| T2 | Fuse registry: static fuse 5 "Promise.then lookup" is declared but has no pop site (M: `ep9@origin/m2/m16 crates/ep9_vm/src/fuse.rs:200-212`; `ep9@origin/m2/m16 docs/adr/H31-fuse-registry.md:46`). The PSF guard reads 2 properties on each call instead (M: `ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:915-949`). PSF did not wire the fuse for 3 reasons: the name differs from V8's PromiseThenLookupChain, value stores call no hook, and the guard cost about 76 ns against 67-70 ns (M: data: PSF `handoff.md`). | partial |
| T3 | PROMISE-SPECIES-FAST: `then` checks `promise_species_is_intrinsic`, then `perform_promise_then_derived` makes one promise (M: `ep9@origin/m2/m16 crates/ep9_builtins/src/promise.rs:1094-1098`; `ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:959-978`). | has |
| T4 | The PSF reaction keeps the realm record in place of the resolve and reject functions; the job settles the promise with `settle_derived` (M: `ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:966-976`, `:387-390`, `:404-428`). Only `then` uses it. The thenable job, `Promise.resolve` and `Promise.all` do not. | partial |
| T5 | Append at the tail with a REACTIONS_TAIL slot (M: `ep9@origin/m2/m16 crates/ep9_vm/src/jobs.rs:57-60`; `ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:851-857`). | differs |
| T6 | `settle` allocates a new job list per reaction (M: `ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:630-633`, `enqueue` `:152-165`). | lacks |
| T7 | `get_function_realm(handler)` when each job runs (M: `ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:334-348`). No measured cost (D: `get_function_realm` frames 0.0% iso in the PSF profile; maybe inlined, G). | differs |
| T8 | `resolve_promise` always does a generic Get of `then` (M: `ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:566-567`). Cost is small: `property::get_with_receiver` 0.7% iso (D, PSF profile). | lacks |
| T9 | The thenable job always makes the resolving functions and calls `then` (M: `ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:452-471`). | lacks |
| T10 | `promise_resolve` always does a generic Get of `constructor` for a promise, and makes a capability (promise + record + 2 closures) for any other value (M: `ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:780-804`, `:747-758`). `Promise.reject` always makes a capability (M: `ep9@origin/m2/m16 crates/ep9_builtins/src/promise.rs:988-1000`). The constructor makes the resolving functions, as V8 does (M: `promise.rs:322-351`). | lacks (constructor: has) |
| T11 | `perform_list`: per element a generic `CreateDataProperty` with `ToPropertyKey`, a host-frame call of `Promise.resolve`, 2 records, 1 closure, a generic Get of `then` and a host-frame call of `then` (M: `ep9@origin/m2/m16 crates/ep9_builtins/src/promise.rs:457-533`, helpers `:255-274`). `Get "resolve"` once per call (M: `:356-364`, `:384`). | lacks |
| T12 | `catch` = generic Invoke of `then` (M: `ep9@origin/m2/m16 crates/ep9_builtins/src/promise.rs:1108-1116`). `finally` always runs `species_constructor`, 3 generic Gets (M: `:1126-1152`, `:277-310`). | lacks |
| T13 | A linked list of job lists in the heap; the tail link store is barriered (M: `ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:152-180`). Plan rule 8: no Rust `Vec` holds a Value (M: `ep9@origin/m2/m16 crates/ep9_vm/src/jobs.rs:27-30`). The checkpoint polls for interrupts per job (M: `abi/jobs.rs:253`). | differs |
| T14 | ep9 has no promise hooks (M: `git grep -i 'promise_hook\|PromiseHook\|async_hook'` in `crates/ep9_vm/src`, `crates/ep9_builtins/src`: no hit). Only the rejection tracker (M: `abi/jobs.rs:640-671`). | nothing to copy |
| T15 | ASYNC-AWAIT-FAST: no closures; a pending promise gets a reaction with the generator in both handler slots; a settled promise gets an AWAIT job with no reaction record (M: `ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:1025-1044`; `ep9@origin/m2/m16 crates/ep9_vm/src/jobs.rs:113-117`; `ep9@origin/m2/m16 crates/ep9_vm/src/interp/slow/async_fn.rs:145-150`). Still a generic `constructor` Get (M: `abi/jobs.rs:790-792`, called from `async_fn.rs:137-140`). | ahead on closures; lacks the Get skip |
| T16 | `async_function_enter`: `new_promise` (2 cells) + `new_generator` (2 cells) (M: `ep9@origin/m2/m16 crates/ep9_vm/src/interp/slow/async_fn.rs:86-126`; `ep9@origin/m2/m16 crates/ep9_vm/src/object.rs:1553-1577`, `:1738-1760`). Every object allocation computes its shape (M: `object.rs:721-726`; `ep9@origin/m2/m16 crates/ep9_vm/src/shape.rs:1568-1571`). `async_function_resolve` calls `resolve_promise_once` (M: `async_fn.rs:162-172`). | similar count, more work per object |
| T17 | `AsyncFunctionEnter`, `AsyncFunctionAwait`, `AsyncFunctionResolve` and `GeneratorGetResumeMode` are `CallRuntime` (M: `ep9@origin/m2/m16 crates/ep9_frontend/src/bytecodegen/golden/async-basic.txt:39-70`; GeneratorGetResumeMode at `:50`). `call_runtime` is a cold, not-inlined entry with one big match (M: `ep9@origin/m2/m16 crates/ep9_vm/src/interp/slow/runtime.rs:62-73`, `:183`, `:216`). GeneratorGetResumeMode is a field load behind it (M: `ep9@origin/m2/m16 crates/ep9_vm/src/interp/slow/generator.rs:286-294`). | lacks |
| T18 | Same register model: `SuspendGenerator r_gen, r0..rN` saves the live registers (M: `ep9@origin/m2/m16 crates/ep9_frontend/src/bytecodegen/generator.rs:11-12`, `:194-196`). The three opcodes are cold runtime entries (M: `ep9@origin/m2/m16 crates/ep9_vm/src/interp/slow/generator.rs:99-102`, `:143-146`, `:208-210`). Resume clears the saved slots with undefined (M: `:228-236`), as V8 writes StaleRegister. | partial |
| T19 | `iter_result` = `new_plain_object` + 2 `own_define` (M: `ep9@origin/m2/m16 crates/ep9_vm/src/generator.rs:94-100`; `ep9@origin/m2/m16 crates/ep9_vm/src/natives.rs:1159-1165`; `ep9@origin/m2/m16 crates/ep9_vm/src/interp/slow/runtime.rs:97-103`). `ag_complete_step` resolves through `resolve_promise_once`, so a `then` Get walks to Object.prototype (M: `generator.rs:520-532`, `:499-506`). | lacks |
| T20 | Promise and records are SLOT_OBJECTs: an object cell plus a separate ELEMENTS cell for the slots (M: `ep9@origin/m2/m16 crates/ep9_vm/src/object.rs:169-175`, `:1738-1760`). Job records are already one ELEMENTS cell (M: `ep9@origin/m2/m16 crates/ep9_vm/src/jobs.rs:94-96`). | larger |

### 2.2 Sizes of the ep9 objects (D)

Formula: object cell = 24 B + 8 B per fixed field (M: `obj::FIXED = 24`, `ep9@origin/m2/m16 crates/ep9_vm/src/object.rs:89`);
ELEMENTS cell = 16 B + 8 B per entry (M: `elems::DATA = 16`, `object.rs:309-312`). G: the heap may round up.

| Object | Fields (M) | Cells | Bytes (D) | V8 13.8 counterpart (D from 1, T20) |
|---|---|---|---|---|
| promise | SLOT_OBJECT 2 fixed (`object.rs:169-175`) + 5 slots (`jobs.rs:47-67`) | 2 | 40 + 56 = 96 | JSPromise, 5 words |
| reaction record | SLOT_OBJECT + 6 slots (`jobs.rs:75-89`) | 2 | 40 + 64 = 104 | PromiseReaction, 5 words |
| resolving record | SLOT_OBJECT + 2 slots (`jobs.rs:122-127`) | 2 | 40 + 32 = 72 | a context (G: about 5 words) |
| built-in closure | FUNCTION 4 fixed + 2 in-object (`object.rs:98-108`) | 1 | 72 | JSFunction (G: about 8 words) |
| job | ELEMENTS of 5 (`jobs.rs:94-118`) | 1 | 56 | a job task, 5 words (often the morphed reaction: 0 new) |
| generator | GENERATOR 8 fixed (`object.rs:130-163`) + REGS ELEMENTS of 1 + P + R | 2 | 88 + (16 + 8(1+P+R)) | JSAsyncFunctionObject + register file |

The AAF handoff measured 57 B per await after its change (M: data: AAF `handoff.md`),
which fits one 56 B job cell (D).

### 2.3 doxbee-promise walk (D, from the code)

The source: `dummy_1`/`dummy_2` return `Promise.resolve(undefined)`; the main chain has 6 `.then`
and a `.catch`; most handlers return a promise; `runIteration` makes 10,000 chains, then calls
`Promise.all` (M: `ep9@origin/m2/m16 third_party/bench-jetstream/simple/doxbee-promise.js`).
Counts per iteration: 170,001 `then`, 90,000 `Promise.resolve` (M: WL:66).

Check of the `then` count (D): per chain 6 (main) + 1 (`catch` calls `then`) + 2 (inner chain) +
7 (thenable jobs, one per handler that returns a promise) + 1 (`Promise.all` element) = 17;
17 x 10,000 + 1 = 170,001, which is the M count. So about **70,000 thenable jobs per iteration** (D).

One step "a handler returns `P = Promise.resolve(undefined)`" in ep9 now:

```
A  Promise.resolve(u)    promise_resolve (abi/jobs.rs:780-804): not a promise ->
                         new_promise_capability(%Promise%) (:747-758): new_promise [2 cells]
                         + create_resolving_functions (:531-541): record [2] + 2 closures [2]
                         -> self.call(resolve, u) (host frame) -> resolve_promise -> fulfill
B  job of outer then     promise_reaction_job_in (:352-393) -> settle_derived(d, P) (:404-428)
                         -> resolve_promise(d, P): Get "then" (:566-567) -> enqueue THENABLE [1]
C  THENABLE job          promise_resolve_thenable_job_in (:452-471): record [2] + 2 closures [2]
                         -> self.call(then, P, ...) (host frame) -> PSF: d' [2] + reaction [2]
                         -> P is fulfilled: enqueue REACTION [1]
D  REACTION job          self.call(resolve_d, u) (host frame) -> resolve_promise(d, u) -> fulfill d
                         -> settle d: enqueue a job per reaction of d
                         then settle_derived(d', u): fulfill d' (nobody reads d')
```

Total: 16 cells, about 840 B (D: 96 + 72 + 144 + 56 + 216 + 96 + 104 + 56), 3 host-frame calls.
V8 for the same step: 3 objects of 5 words and no JS-level call (D: T8, T9, T10, T4, T6).

### 2.4 doxbee-async walk (D, from the code)

Source: one `doxbee` async call makes 8 calls of async helpers and 8 awaits on the path taken; all
awaited values are native promises that are already fulfilled (the helpers have no await)
(M: `ep9@origin/m2/m16 third_party/bench-jetstream/simple/doxbee-async.js`; counts 80,000 awaits and
90,000 async calls per iteration, M: WL:70).

```
async call       async_function_enter (async_fn.rs:86-126): promise [2] + generator [2]
await p          CallRuntime AsyncFunctionAwait -> promise_resolve: generic Get "constructor"
                 (abi/jobs.rs:790-792) -> perform_await: p is settled -> AWAIT job [1]
                 (abi/jobs.rs:1036-1043); then SuspendGenerator (cold entry)
resume           await_job -> resume_await -> run_resumed -> ResumeGenerator (cold) ->
                 CallRuntime GeneratorGetResumeMode (cold) -> SwitchOnSmi
helper returns   AsyncFunctionResolve -> resolve_promise_once: undefined -> fulfill;
                 cqQueryish (createQuery) -> Get "then" walks Queryish.prototype and
                 Object.prototype -> fulfill
Promise.all      per element (promise.rs:457-533): list_set (ToPropertyKey + CreateDataProperty),
                 call Promise.resolve (host frame) -> Get "constructor"; records [2] + [2];
                 1 closure [1]; Get "then" + call then (host frame) -> PSF: d [2] + reaction [2];
                 later: reaction job calls the element closure (host frame) and settles d
```

### 2.5 Measured costs

**Table A. doxbee-promise before PSF** (M: data: `m16/data/pack1/jetstream-why/profiles.md:131-138`, `:223-245`).

| Item | Share |
|---|---|
| perform_microtask_checkpoint | 81.2% CPU |
| promise_reaction_job_in | 60.4% |
| Promise.prototype.then | 23.8% |
| new_promise_capability | 20.4% |
| async resume | 19.9% |
| promise_resolve_thenable_job_in | 16.5% |
| alloc_slow (memset 6.4%, mmap 2.3%, collect 7.0%) | 17.1% |
| closure_info (SipHash 5.4% self) | 7.9% |
| rec_get / slot_set (self) | 6.9% / 6.8% |
| GC | 600 collections, 18,485 MB per run = 154 MB per iteration, about 15 KB per chain |
| time per iteration | ep9 105.84 ms, node 14.84 ms |

**Table B. doxbee-promise after PSF, before AAF** (D: incl.mjs over
PSF `after-doxbee.json.gz`; isolate 8,499 ms; the first rows also in
M: data: PSF `after-analyze.txt`).

| Frame (inclusive) | % iso | What it is |
|---|---|---|
| perform_microtask_checkpoint | 100.0 | all JS runs in jobs |
| promise_reaction_job_in | 76.9 | reaction jobs, includes the handlers |
| interpreter handlers (`ep9h__`) | 54.4 | JS bodies |
| new_slot_object | 25.2 | promises and records |
| Promise.prototype.then | 24.4 | |
| alloc_slow | 23.1 | |
| resume_async_function | 22.6 | |
| promise_resolve_thenable_job_in | 20.2 | **L1 target** |
| resolve_promise | 17.4 | |
| slot_set | 14.4 | |
| promise_resolve | 13.6 | **L2 target** |
| settle | 12.8 | |
| enqueue | 12.3 | |
| perform_promise_then | 11.9 | |
| collect | 11.3 | |
| new_promise | 10.7 | |
| new_promise_capability | 10.6 | all from promise_resolve (M: PSF handoff item 7) |
| resolve_function | 8.0 | |
| new_function | 6.9 | closures |
| closure_info / SipHash | 6.3 / 5.3 | AAF later cut these to 0.9% / 0.0% CPU (M: AAF handoff line 65) |
| combinator (Promise.all) | 5.3 | |
| initial_shape + root_shape_for + proto_info_for | 3.2 | **L7 target** |
| catch | 1.4 | |
| property::get_with_receiver | 0.7 | the `then` Get of resolve_promise |

PSF result: 51.3 -> 68.7 (x1.34) on doxbee-promise (M: data: `m16/data/pack1/PROGRESS.md:581`).

**Table C. doxbee-async after AAF, before PSF** (D: incl.mjs over
AAF `after-doxbee-async.json.gz`; isolate 3,975 ms; first rows also in
M: data: AAF `after-analyze.txt`).

| Frame (inclusive) | % iso |
|---|---|
| perform_microtask_checkpoint | 99.9 |
| await_job | 94.7 |
| run_resumed | 91.2 |
| interpreter handlers | 88.7 |
| call_runtime | 34.0 |
| alloc_slow | 20.7 |
| async_function_enter | 18.3 |
| combinator (Promise.all) | 16.2 (**L3 target**) |
| new_generator | 9.5 |
| new_slot_object | 9.1 |
| new_promise | 8.8 |
| async_function_await | 7.1 |
| collect | 6.7 |
| Promise.prototype.then | 6.1 |
| async_function_resolve | 5.0 |
| resume_generator | 4.7 (**L8 target**) |
| perform_await | 4.5 |
| enqueue | 4.5 |
| resolve_promise | 4.5 |
| promise_reaction_job_in | 4.7 |
| slot_set | 4.7 |
| property::get_with_receiver | 3.5 |
| settle | 3.3 |
| new_promise_capability | 2.9 |
| initial_shape + root_shape_for + proto_info_for | 2.7 |
| promise_resolve | 2.3 |
| switch_on_generator_state | 2.3 |
| suspend_generator | 1.8 |

Self time, top (M: data: AAF `after-analyze.txt`): memset 8.5%, resume_generator
4.2%, run_resumed 3.8%, slot_set 3.6%, call_runtime 3.0%, switch_on_generator_state 2.0%,
root_shape_for_kind 1.5%, suspend_generator 1.4% (CPU).

memset comes from `alloc_slow` under many allocation sites: new_generator, new_elements, the AWAIT
job list, new_promise, object literals (D: a caller split I ran over the same profile; top entry
1.52% CPU under `new_generator`).

AAF results (M: data: AAF `handoff.md`): doxbee-async x1.40, doxbee-promise x1.10; one
await 344 -> 57 B (6 cells -> 1); 70.2 -> 46.5 MB per iteration; async_function_await 21.8% ->
6.3% CPU. Micro: 1M awaits 51-54 ms (node 34-35 ms); 1M async calls 98-101 ms (node 62-64 ms).

**Before AAF** (M: data: `m16/data/pack1/jetstream-why/profiles-rest.md:131-134`, `:155-184`): await 19.0%,
async call 11.8%, Promise.all 9.4%, 107 collections, 8,419 MB = 70 MB per iteration, about 7 KB per
call; ep9 33.38 ms vs node 9.02 ms per iteration.

### 2.6 Where ep9 is ahead of V8 13.8

- **Await makes no closures and no context.** ep9: a reaction with the generator in the handler
  slots, or one AWAIT job cell for a settled promise (M: `ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:1025-1044`).
  V8: one await context and 2 closures per await, plus the job task (M:
  `v8/v8@13.8.258.54 src/builtins/builtins-async-gen.cc:102-126`, `:157`). So ep9 allocates 1 cell where
  V8 allocates 4 objects (D). The await path is still slower in time: 1M awaits 51-54 ms vs node
  34-35 ms (M: AAF handoff). So the time goes elsewhere: dispatch, resume and the runtime calls (G).

### 2.7 What ep9 lacks, in one list

1. The thenable job shortcut (T9).
2. A capability-free PromiseResolve and Promise.reject for %Promise% (T10).
3. The Promise.all fast lane (T11).
4. One-cell internal records (T20) and the reaction-to-job morph (T6).
5. A one-cell promise with packed flags and no tail slot (T20, T5).
6. Cached shapes for its own internal objects (T20, `NewJSPromise` initial map).
7. Fast generator opcodes and intrinsics (T17, T18).
8. A fixed iterator-result shape (T19).
9. `then` Get skips in `catch`, `finally` and async generator resolve (T12, T19).
10. Protector-style guards (T2): a wired fuse 5.

---

## 3. Levers

Common to all levers: **jitless.** V8 does each of these in a builtin made at build time, so it works
with `--jitless` (D: 1.1). The ep9 code for L1-L7 and L9-L13 is Rust in `ep9_vm` and `ep9_builtins`,
the same in the JIT build and the jitless build (D: 2.1 T1). L8 changes interpreter handlers, which
both builds have; the JIT build may need the same change in its own code (G, open question 6).

Gain guesses are % of isolate CPU on the named workload (G). The basis is the share in Table B or C.

### L1. THENABLE-JOB-SHORTCUT

- **Copies.** T9 (`v8/v8@13.8.258.54 src/builtins/promise-jobs.tq:28-30`, `:58-60`).
- **Change.** In `promise_resolve_thenable_job_in` (`ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:452-471`):
  if the human fast paths are on, `then` is this realm's builtin `Promise.prototype.then` (identity),
  the thenable is a promise, and `promise_species_is_intrinsic(thenable, SPECIES)` holds
  (`abi/jobs.rs:915-949`), then call `perform_promise_then(thenable, undefined, undefined,
  Some(cap))` with the PSF capability form `{promise: d, resolve: realm, reject: realm}`
  (`abi/jobs.rs:966-976`), where realm = the job's realm (the realm of `then`, `abi/jobs.rs:440`).
  The reaction job then takes the empty-handler path (`abi/jobs.rs:364-366`) and calls
  `settle_derived(d, realm)` (`abi/jobs.rs:387-390`, `:404-428`). Add a fast-hit counter
  "thenable-job" (`ep9@origin/m2/m16 crates/ep9_vm/src/call.rs:2038-2063`).
- **ep9 files.** `crates/ep9_vm/src/abi/jobs.rs`, `crates/ep9_vm/src/call.rs`,
  `crates/ep9_builtins/src/promise.rs` (expose the `then` builtin id; G), tests in `crates/ep9_vm/src/tests/`.
- **Workloads.** doxbee-promise: about 70,000 thenable jobs per iteration (D: 2.3). Each saves a
  resolving record, 2 closures, a host-frame call of `then`, the unused promise d', and a host-frame
  call of `resolve_d`: 7 cells and 2 calls (D: 2.3 step C and D). doxbee-async: none (D: no handler
  returns a thenable).
- **Measured target.** promise_resolve_thenable_job_in 20.2% iso (D: Table B).
- **Gain.** doxbee-promise 12-18% (G).
- **Size.** S: about 40-80 lines and tests (G).
- **Risk.**
  - Spec order: the spec job calls `then(P, resolve, reject)`. With the builtin `then` and an intact
    species chain, `then` runs no JS (D: the PSF guard doc, `abi/jobs.rs:893-914`) and makes d',
    which nothing reads. Its PerformPromiseThen puts the reaction at the same place in P's list as
    the shortcut does. The number of jobs and their order stay the same: thenable job, then reaction
    job, then the jobs of d's reactions (D).
  - Observable side effects: for a rejected P with no handler, HostPromiseRejectionTracker
    "handle" runs in both forms, in the same job (D: `add_reaction`, `abi/jobs.rs:859-873`).
    A user-replaced `then`, an own `then` or `constructor`, a subclass, or a changed `@@species`
    fails the guard (D).
  - Realm: the spec's resolving functions belong to the realm of `then`; `settle_derived` switches to
    `home` (M: `abi/jobs.rs:411-414`), so a self-resolution TypeError is made in the same realm (D).
  - GC: no new roots. A tracker hook during `settle_derived` is already handled by the
    `settling_derived` mark (M: `abi/jobs.rs:415-423`; AAF handoff item 2).
- **Test idea.** (a) Tick-order test against node: 3 chains that return native promises, log each
  step. (b) Replace `Promise.prototype.then` with a counting wrapper: the count must match the spec
  count (the shortcut must be off). (c) Subclass promise as the thenable. (d) Promise with an own
  `then`. (e) `Promise.prototype.constructor` changed. (f) Cross-realm thenable whose `then` is from
  realm B, with self-resolution. (g) Rejected thenable with no handler: tracker sees "reject" then
  "handle". (h) The full test262 `built-ins/Promise` on CI.

### L2. PROMISE-RESOLVE-FAST

- **Copies.** T10 (`v8/v8@13.8.258.54 src/builtins/promise-resolve.tq:27-77`;
  `v8/v8@13.8.258.54 src/builtins/promise-abstract-operations.tq:522-525`) and the `constructor`
  skip of T15 (`v8/v8@13.8.258.54 src/builtins/builtins-async-gen.cc:54-74`).
- **Change.** In `promise_resolve` (`ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:780-804`):
  1. if x is a promise whose prototype is this realm's `%Promise.prototype%`, with no own
     `constructor`, and `%Promise.prototype%` has an own data `constructor` equal to `%Promise%`:
     skip the Get (it would give `%Promise%` and run no JS) (D);
  2. if c is this realm's `%Promise%` (identity): `p = new_promise(proto)`, `resolve_promise(p, x)?`,
     return p. No record, no closures, no host-frame call.
  3. `Promise.reject` with this == `%Promise%`: `new_promise` + `reject_promise`
     (`ep9@origin/m2/m16 crates/ep9_builtins/src/promise.rs:988-1000`).
- **ep9 files.** `crates/ep9_vm/src/abi/jobs.rs`, `crates/ep9_builtins/src/promise.rs`, `crates/ep9_vm/src/call.rs`.
- **Workloads.** doxbee-promise: 90,000 `Promise.resolve` per iteration (M: WL:66), so 180,000
  closures, 90,000 records and 90,000 host-frame calls fewer (D). doxbee-async: the 80,000 awaits and
  the 10,000 Promise.all elements skip the `constructor` Get (D: 2.4).
- **Measured target.** new_promise_capability 10.6% iso, all from promise_resolve (D: Table B;
  M: PSF handoff item 7). doxbee-async: promise_resolve 2.3% iso (D: Table C).
- **Gain.** doxbee-promise 7-9%; doxbee-async 1-2% (G).
- **Size.** S (G).
- **Risk.**
  - Spec order: the spec calls the resolve function of a new capability. Its `[[AlreadyResolved]]`
    is false, so it runs the resolve steps on p in its own realm. The `%Promise%` fast branch of
    `new_promise_capability` makes those functions in the current realm (M: `abi/jobs.rs:747-758`).
    So calling `resolve_promise(p, x)` in the current realm does the same steps (D). A thenable x
    still gets its `then` Get and a THENABLE job in the same step (D).
  - Observable side effects: none while c is this realm's `%Promise%`; a subclass or another realm
    keeps the slow path. A promise with an own `constructor` getter must still see one call (guard).
  - GC: fewer allocations; p is held in a Local across `resolve_promise` (a GC point), as now (G).
- **Test idea.** `Promise.resolve(p) === p`; `Promise.resolve(thenable)` whose `then` getter throws
  gives a rejected promise; `class P extends Promise`; `Promise.resolve.call(otherRealmPromise, x)`;
  an own `constructor` getter is called once; tracker order for `Promise.reject`.

### L3. PROMISE-ALL-FAST

- **Copies.** T11 (`v8/v8@13.8.258.54 src/builtins/promise-all.tq:41-55`, `:228-271`;
  `v8/v8@13.8.258.54 src/builtins/promise-all-element-closure.tq:90-130`;
  `v8/v8@13.8.258.54 src/builtins/promise-abstract-operations.tq:559-594`).
- **Change.** In `perform_list` (`ep9@origin/m2/m16 crates/ep9_builtins/src/promise.rs:457-533`):
  when c is `%Promise%`, the `resolve` read once (`promise.rs:384`) is the builtin, and `next` is a
  promise that passes the guard (prototype `%Promise.prototype%`, no own `then`, the prototype's own
  `then` is the builtin):
  1. call `promise_resolve` directly (L2 makes it cheap), no host frame;
  2. `perform_promise_then(next, on_fulfilled, on_rejected, None)` (`ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:809-825`):
     no `then` Get, no call of `then`, no derived promise;
  3. one shared record per combinator call; per element one small data cell `[shared, index]`;
  4. values in an internal list with holes as "not called"; make the Array at the end
     (CreateArrayFromList).
- **ep9 files.** `crates/ep9_builtins/src/promise.rs`, `crates/ep9_vm/src/abi/jobs.rs` (a list ABI
  for builtins if L4 is not in yet; G).
- **Workloads.** doxbee-async (10,000 elements per iteration), doxbee-promise (10,000) (M: source
  `runIteration` in both files).
- **Measured target.** combinator 16.2% iso doxbee-async, 5.3% iso doxbee-promise (D: Tables B, C).
- **Gain.** doxbee-async 6-10%; doxbee-promise 2-3% (G).
- **Size.** M (G).
- **Risk.**
  - Spec order: the spec per element does IteratorStepValue, append, Call(promiseResolve), make the
    functions, count + 1, Invoke(then). The fast lane keeps the iterator steps and the count order.
    Skipping Call and Invoke is safe only when both are the builtins and run no JS (D; V8 comment
    `promise-all.tq:228-246`).
  - Observable side effects: the derived promise of `then` is not held by anyone and is fulfilled with
    undefined later. The element functions do not throw (they call capability functions, which catch).
    So dropping it changes nothing visible (D; V8 does the same, M: `:241-244`). The values list is
    internal until the final resolve (G: confirm no getter can see it). V8 throws a RangeError above
    2^21 elements (M: `promise-all.tq:191-202`); ep9 must not copy that limit (G: it is not in the spec).
  - GC: element closures and records stay reachable through the reaction lists, as now.
- **Test idea.** test262 `built-ins/Promise/all`, `allSettled`, `any`, `race` (invoke-then,
  resolve-element-function, iterator order). A patched `Promise.resolve` or `then` must be called
  per element (count). Mixed elements: native promise, thenable object, plain value. A 2^20-element
  run for memory.

### L4. RECORDS-ONE-CELL

- **Copies.** T20: V8's PromiseReaction and PromiseCapability are Structs with no properties or
  elements word (`v8/v8@13.8.258.54 src/objects/promise.tq:5-41`). ep9 did the same for job records
  in AAF (`ep9@origin/m2/m16 crates/ep9_vm/src/jobs.rs:94-96`).
- **Change.** `record()` makes an ELEMENTS list (`object::new_list`) in place of a SLOT_OBJECT
  (`ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:88-99`, `ep9@origin/m2/m16 crates/ep9_builtins/src/promise.rs:219-234`)
  for the reaction, resolving, executor, element and finally records. Keep SLOT_OBJECT for objects
  that JS can see.
- **ep9 files.** `crates/ep9_vm/src/abi/jobs.rs`, `crates/ep9_vm/src/jobs.rs`,
  `crates/ep9_builtins/src/promise.rs`, `crates/ep9_vm/src/abi/slots.rs` or a new checked list ABI (G).
- **Workloads.** doxbee-promise (each `then` makes a reaction record: 170,001 per iteration, M: WL:66);
  doxbee-async (Promise.all records, 10,000 elements).
- **Measured target.** new_slot_object 25.2% iso doxbee-promise, 9.1% iso doxbee-async (D: Tables B, C);
  part of it is promises (L6), part records (G: no split).
- **Gain.** doxbee-promise 4-8%; doxbee-async 1-3% (G).
- **Size.** M (G).
- **Risk.**
  - Spec order: none (internal records).
  - Observable side effects: none if no record reaches JS. Closure data is read only by builtins
    (M: `abi/jobs.rs:142-148`). Builtins now check the class with `cx.slot(o, ObjectClass::PromiseReaction, i)`
    (M: `promise.rs:223-234`); a list needs its own checked accessor.
  - GC: list cells are traced ELEMENTS cells; `list_set` is barriered (M: `jobs.rs:24`, `:29-30`).
- **Test idea.** test262-gc (`--gc-stress`) over `built-ins/Promise`; a debug assert that each
  closure's data list has the length its behaviour expects.

### L5. MORPH-REACTION-JOB

- **Copies.** T6 (`v8/v8@13.8.258.54 src/builtins/promise-abstract-operations.tq:91-153`).
- **Change.** With L4, make the reaction record a list that starts with the job layout:
  `[KIND, A, B, C, NEXT, PROMISE, RESOLVE, REJECT, ON_FULFILLED, ON_REJECTED]`. `settle`
  (`ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:614-634`) writes KIND = REACTION, B = value,
  C = reject, and links the record into the queue through NEXT. No new job cell. `add_reaction` on a
  settled promise queues the record itself (`abi/jobs.rs:860-871`). `dequeue` and `run_job` read it
  as a job (`abi/jobs.rs:168-180`, `:290-307`).
- **ep9 files.** `crates/ep9_vm/src/abi/jobs.rs`, `crates/ep9_vm/src/jobs.rs`. Depends on L4.
- **Workloads.** doxbee-promise (one job per reaction); doxbee-async a little (most of its jobs are
  AWAIT jobs with no reaction, D: 2.4).
- **Measured target.** enqueue 12.3% iso doxbee-promise before AAF (D: Table B); AAF cut enqueue
  from 8.1% to 3.4% CPU (M: AAF handoff line 65). doxbee-async enqueue 4.5% iso (D: Table C).
- **Gain.** doxbee-promise 2-4%; doxbee-async under 1% (G).
- **Size.** M (G).
- **Risk.**
  - Spec order: ep9 appends, so list order is spec order (M: `abi/jobs.rs:630-633`). Read the old
    NEXT before relinking (V8 does: `promise-abstract-operations.tq:182-194`).
  - Observable side effects: none.
  - GC: `settle` clears REACTIONS before it walks (M: `abi/jobs.rs:620-621`), so a record is never in
    both the list and the queue for long. The queue head and tail stay roots (M: `jobs.rs:169-190`).
- **Test idea.** 1,000 reactions on one promise, order kept; a reaction added inside a job of the same
  promise (settled path); termination in the middle of the queue (the queue is cleared, M:
  `abi/jobs.rs:220-271`).

### L6. PROMISE-ONE-CELL

- **Copies.** T20 (`v8/v8@13.8.258.54 src/objects/js-promise.tq:5-36`) and T5 (prepend, reverse).
- **Change.** A promise kind with fixed fields, as the GENERATOR kind has
  (`ep9@origin/m2/m16 crates/ep9_vm/src/object.rs:130-163`): FLAGS (state 2 bits + is_handled in one
  int32), RESULT, REACTIONS (or REJECTED_ENTRY after settle). Drop REACTIONS_TAIL by prepending and
  reversing at settle. One cell of 48 B in place of 2 cells of 96 B (D: 24 + 3 x 8).
- **ep9 files.** `crates/ep9_vm/src/object.rs` (kind, layout, trace, size), `crates/ep9_vm/src/jobs.rs`,
  `crates/ep9_vm/src/abi/jobs.rs`, the `is_promise` / `object_class` users (`crates/ep9_vm/src/abi/slots.rs`,
  the inspector; G), `crates/ep9_builtins/src/promise.rs`.
- **Workloads.** Both. doxbee-promise makes at least 260,000 promises per iteration (D: 170,001
  from `then` + 90,000 from `Promise.resolve`); doxbee-async at least 100,000 (D: 90,000 async calls
  + 10,000 `then`).
- **Measured target.** new_promise 10.7% iso doxbee-promise, 8.8% iso doxbee-async (D: Tables B, C).
- **Gain.** 4-8% on both (G).
- **Size.** L (G).
- **Risk.**
  - Spec order: prepend + reverse must give the same job order; V8 shows the pattern
    (`v8/v8@13.8.258.54 src/builtins/promise-abstract-operations.tq:156-195`).
  - Observable side effects: a promise must stay an ordinary object for named properties,
    `Object.keys`, freezing and structured-clone refusal.
  - GC: the new kind needs trace and size functions; its fixed fields hold Values. The engine-object
    filter in `slot_set` (M: `object.rs:1824-1836`) no longer runs for promises.
- **Test idea.** Full test262 Promise and async; inspector `[[PromiseState]]` view (G); test262-gc.

### L7. INTERNAL-SHAPE-CACHE

- **Copies.** T20: fixed maps (`NewJSPromise` uses the initial map,
  `v8/v8@13.8.258.54 src/builtins/promise-misc.tq:61-78`; ASYNC_FUNCTION_OBJECT_MAP,
  `v8/v8@13.8.258.54 src/builtins/builtins-async-function-gen.cc:95-97`).
- **Change.** Cache the initial shapes of (promise, `%Promise.prototype%`), (SLOT_OBJECT, null) and
  (GENERATOR, null) per realm, next to the cached function shapes
  (`ep9@origin/m2/m16 crates/ep9_vm/src/shape.rs:1576-1598`), with the same flush points. Allocate
  with `alloc_from_shape` (`ep9@origin/m2/m16 crates/ep9_vm/src/object.rs:751-761`) in place of
  `new_js_object` (`object.rs:721-726`), which calls `initial_shape` each time (`shape.rs:1568-1571`).
- **ep9 files.** `crates/ep9_vm/src/shape.rs`, `crates/ep9_vm/src/object.rs`,
  `crates/ep9_vm/src/abi/jobs.rs`, `crates/ep9_vm/src/interp/slow/async_fn.rs`.
- **Workloads.** Both.
- **Measured target.** initial_shape + root_shape_for + proto_info_for: 3.2% iso doxbee-promise,
  2.7% iso doxbee-async (D: Tables B, C).
- **Gain.** 2-3% (G).
- **Size.** S (G).
- **Risk.**
  - Spec order: none.
  - Observable side effects: none if the cached shape equals the computed one.
  - GC: the cache must be rooted or flushed like the function-shape cache (G: check how that one is
    rooted). Realm switch flush (M: `shape.rs:1576-1598`).
- **Test idea.** Realm-switch tests; `Object.setPrototypeOf(Promise.prototype, ...)` then new
  promises; test262-gc.

### L8. GENERATOR-OPS-HOT

- **Copies.** T17 (`v8/v8@13.8.258.54 src/interpreter/bytecode-array-builder.cc:1574-1589`;
  `v8/v8@13.8.258.54 src/interpreter/interpreter-intrinsics-generator.cc:173-182`, `:201-213`) and T18
  (`v8/v8@13.8.258.54 src/interpreter/interpreter-generator.cc:3299-3387`).
- **Change.** (a) GeneratorGetResumeMode as a field load in the handler (an intrinsic-style opcode
  or a fast arm for id 20), not a cold `call_runtime`
  (`ep9@origin/m2/m16 crates/ep9_vm/src/interp/slow/runtime.rs:62-73`, `:183`). (b) A hot path for
  SwitchOnGeneratorState, SuspendGenerator and ResumeGenerator in the handlers, with the same checks;
  keep the cold entries for errors (`ep9@origin/m2/m16 crates/ep9_vm/src/interp/slow/generator.rs:99-240`).
  (c) A direct entry for AsyncFunctionAwait and AsyncFunctionResolve without the big match (G).
- **ep9 files.** `crates/ep9_vm/src/interp/` (handlers), `crates/ep9_vm/src/interp/slow/generator.rs`,
  `crates/ep9_vm/src/interp/slow/runtime.rs`, `crates/ep9_bytecode/src/opcodes.rs` (if a new opcode),
  `crates/ep9_frontend/src/bytecodegen/generator.rs`, `crates/ep9_frontend/src/bytecodegen/async_fn.rs`
  and golden files, the JIT build's handler code (G).
- **Workloads.** doxbee-async (80,000 resumes per iteration, D: one per await), js-tokens (113,975
  yields per iteration, M: WL:74).
- **Measured target.** resume_generator 4.7% + switch_on_generator_state 2.3% + suspend_generator 1.8%
  iso doxbee-async (D: Table C); call_runtime 3.0% CPU self (M: AAF after-analyze).
- **Gain.** doxbee-async 3-6%; js-tokens not measured (G).
- **Size.** M (G).
- **Risk.**
  - Spec order: none.
  - Observable side effects: none.
  - GC: SuspendGenerator stores into REGS with barriers (M: `interp/slow/generator.rs:179-186`); the hot
    path must keep them and the `frame_generator` checks (M: `:68-100`). The rule that every runtime
    call is in a cold block (M: `ep9@origin/m2/m16 crates/ep9_vm/src/interp/slow/mod.rs:1`) allows a
    plain field load (G). The handler-diff gate applies (M: AAF handoff item 1).
- **Test idea.** Golden bytecode updates; generator tests for next, return and throw resume modes; a
  handler disassembly compare; bytecode verifier tests for the new opcode.

### L9. ITER-RESULT-SHAPE

- **Copies.** T19 (`v8/v8@13.8.258.54 src/codegen/code-stub-assembler.cc:17016-17031`).
- **Change.** One cached shape `{value, done}` on `%Object.prototype%` with 2 in-object slots;
  `new_iter_result` = `alloc_from_shape` + 2 init stores. Use it in
  `ep9@origin/m2/m16 crates/ep9_vm/src/generator.rs:94-100`,
  `ep9@origin/m2/m16 crates/ep9_vm/src/natives.rs:1159-1165` and
  `ep9@origin/m2/m16 crates/ep9_vm/src/interp/slow/runtime.rs:97-103`.
- **ep9 files.** `crates/ep9_vm/src/object.rs`, `crates/ep9_vm/src/shape.rs`, `crates/ep9_vm/src/generator.rs`,
  `crates/ep9_vm/src/natives.rs`, `crates/ep9_vm/src/interp/slow/runtime.rs`.
- **Workloads.** js-tokens (113,975 yields per iteration, M: WL:74); iterator `next` calls from JS
  and async generators (G). Not doxbee.
- **Gain.** Not measured (G).
- **Size.** S (G).
- **Risk.**
  - Spec order: property order `value` then `done` is visible through `Object.keys`; keep it.
  - Observable side effects: attributes must stay writable, enumerable, configurable (M: `attr::DEFAULT`
    in `generator.rs:94-100`).
  - GC: the cached shape needs the same rooting as L7.
- **Test idea.** `Object.keys(g.next())`; `Object.getOwnPropertyDescriptors`; per-realm
  Object.prototype.

### L10. CATCH-FINALLY-FAST

- **Copies.** T12 (`v8/v8@13.8.258.54 src/builtins/promise-misc.tq:391-409`;
  `v8/v8@13.8.258.54 src/builtins/promise-finally.tq:180-186`).
- **Change.** `catch` (`ep9@origin/m2/m16 crates/ep9_builtins/src/promise.rs:1108-1116`): if this is a
  promise with prototype `%Promise.prototype%`, no own `then`, and the prototype's own `then` is the
  builtin, run the `then` body directly (no Get, no host frame). `finally` (`promise.rs:1126-1152`):
  try `promise_species_is_intrinsic` before `species_constructor`; then the same direct `then`.
- **ep9 files.** `crates/ep9_builtins/src/promise.rs`.
- **Workloads.** doxbee-promise: 10,000 `catch` per iteration (D: one per chain).
- **Measured target.** catch 1.4% iso (D: Table B).
- **Gain.** About 1% (G).
- **Size.** S (G).
- **Risk.** Spec order: the Get of `then` must be side-effect free, so only own-property probes (D).
  Observable: a user `then` on the instance or the prototype turns it off (guard). GC: none.
- **Test idea.** `catch` on a promise with an own `then` (called once); replaced
  `Promise.prototype.then` (called); subclass.

### L11. ASYNC-GEN-RESOLVE-FAST

- **Copies.** T19 (`v8/v8@13.8.258.54 src/builtins/builtins-async-generator-gen.cc:544-555`) and the
  IterResult branch of T8 (`v8/v8@13.8.258.54 src/builtins/promise-resolve.tq:132-147`).
- **Change.** In `ag_complete_step` (`ep9@origin/m2/m16 crates/ep9_vm/src/generator.rs:520-532`):
  the result object is new and has only `value` and `done`. If `%Object.prototype%` has no own
  `then` (one probe) and its prototype is null, call `fulfill_promise` directly
  (`ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:602`) in place of `resolve_pending`.
- **ep9 files.** `crates/ep9_vm/src/generator.rs`.
- **Workloads.** None of the two targets (D: doxbee has no async generators). Other JetStream
  async-generator users are unknown (G).
- **Gain.** Not measured (G).
- **Size.** S (G).
- **Risk.** A `then` getter on Object.prototype must take the slow path; the probe each time is exact
  (D). GC: none.
- **Test idea.** `Object.defineProperty(Object.prototype, "then", {get() {...}})` with `for await`;
  test262 AsyncGenerator tests.

### L12. THEN-LOOKUP-FUSE

- **Copies.** T2 (`v8/v8@13.8.258.54 src/objects/lookup.cc:331-343`, `:216-219`, `:240-242`,
  `:280-282`; `v8/v8@13.8.258.54 src/codegen/code-stub-assembler.cc:7671-7676`).
- **Change.** Wire static fuse 5 (`ep9@origin/m2/m16 crates/ep9_vm/src/fuse.rs:200-212`): pop it on
  any store, define or delete of `then` on a promise, `%Promise.prototype%` or `%Object.prototype%`,
  and add a species fuse for `constructor` and `@@species`. Value stores need a hook first (M: PSF
  handoff, "A value store does neither").
- **ep9 files.** `crates/ep9_vm/src/fuse.rs`, `crates/ep9_vm/src/shape.rs`, the property store paths
  (`crates/ep9_vm/src/props.rs`, IC store paths; G), `crates/ep9_vm/src/abi/jobs.rs`,
  `crates/ep9_builtins/src/promise.rs`.
- **Workloads.** Both, small directly: the `then` Get in `resolve_promise` is 0.7% iso doxbee-promise
  (D: Table B). Its value is one-load guards for L1, L3, L10, L11.
- **Gain.** 1-2% (G).
- **Size.** M to L (G).
- **Risk.** High: one missed store path gives wrong results. H31 rules apply
  (`ep9@origin/m2/m16 docs/adr/H31-fuse-registry.md:46`). PSF measured the guard at about 76 ns
  against 67-70 ns (M: PSF handoff), so a fuse check must be cheaper than the probes it replaces.
- **Test idea.** Every store form (assignment, `defineProperty`, `Reflect.set`, `Object.assign`,
  `setPrototypeOf` on a promise, `delete`) pops the fuse; test262 on CI.

### L13. RING-BUFFER-QUEUE (low)

- **Copies.** T13 (`v8/v8@13.8.258.54 src/builtins/builtins-microtask-queue-gen.cc:533-580`;
  `v8/v8@13.8.258.54 src/execution/microtask-queue.cc:103-114`, `:217-242`).
- **Change.** A power-of-two ELEMENTS ring held by JobRoots, with head and tail as Rust integers;
  grow by copy. It keeps plan rule 8, because the Values live in a heap cell
  (M: `ep9@origin/m2/m16 crates/ep9_vm/src/jobs.rs:27-30`).
- **ep9 files.** `crates/ep9_vm/src/jobs.rs`, `crates/ep9_vm/src/abi/jobs.rs`.
- **Workloads.** Both, small: after AAF, enqueue is 3.4% CPU on doxbee-promise (M: AAF handoff line 65).
  With L5 most jobs need no cell anyway (D).
- **Gain.** 1-2% at most (G).
- **Size.** M (G).
- **Risk.** V8 has no barrier because its buffer is off-heap and scanned as roots; an old ring cell in
  ep9 would take a barrier per store (G: check how ep9's heap treats an old cell that gets young
  values). Termination must clear it (M: `ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:220-271`).
- **Test idea.** A 1M-job queue; termination in the middle; test262-gc.

### Not levers (and why)

| T | Why no lever |
|---|---|
| T7 handler context at enqueue | no measured cost (D: 0.0% iso for `get_function_realm` frames) |
| T14 hook-free lane | ep9 has no promise hooks (M: 2.1 T14) |
| T15 await closures | ep9 is already ahead (D: 2.6) |
| T18 live-register save | ep9 uses the same model (M: 2.1 T18); the cost is in the cold entries (L8) |

### 3.1 Order and dependencies

```
independent, S, do first:   L1 THENABLE-JOB-SHORTCUT   L2 PROMISE-RESOLVE-FAST   L10 CATCH-FINALLY-FAST
                            L7 INTERNAL-SHAPE-CACHE
then:                       L2 --> L3 PROMISE-ALL-FAST
                            L4 RECORDS-ONE-CELL --> L5 MORPH-REACTION-JOB  (L13 then mostly moot)
                            L6 PROMISE-ONE-CELL  (makes the promise entry of L7 moot)
separate track:             L8 GENERATOR-OPS-HOT (bytecode ABI)   L9 ITER-RESULT-SHAPE --> L11
optional:                   L12 THEN-LOOKUP-FUSE (simpler guards for L1, L3, L10, L11)
```

Combined guess (G): doxbee-promise x1.4-1.8 from L1, L2, L4-L7, L10; doxbee-async x1.2-1.4 from L2,
L3, L4, L6-L8. That moves the ratio to V8 jitless from 0.159 to about 0.22-0.29 and from 0.420 to
about 0.50-0.59 (D from those G factors). The rest of the gap is outside this area: the interpreter
handlers are 54.4% iso on doxbee-promise and 88.7% iso on doxbee-async (inclusive of the JS bodies;
D: Tables B, C), and the JS-to-builtin call path (open question 3).

---

## 4. Open questions

1. **No profile of the merged code.** PSF and AAF were profiled apart from base b4224644 (M: AAF
   handoff line 3, 79). Profile doxbee-promise and doxbee-async at m17-p8 before starting L1-L3, to
   confirm the shares in Tables B and C.
2. **Comparator version.** Which V8 does node 24.22.0 embed? If it is a 13.6 line, the 13.8 target
   changes nothing in this area (D: 1.0), but other areas may differ (G).
3. **Cost of a builtin call from JS and from Rust.** `call::call_with` is 76.5% iso on doxbee-promise
   (D: Table B), and it includes the handler bodies. How much of each `then`, `resolve` or element
   call is the host-frame entry itself? V8 calls a TFJ builtin with the JS calling convention (G).
   This needs a split profile (micro: 1M `p.then(f)` with no jobs run).
4. **alloc_slow is 20-23% iso on both workloads** (D: Tables B, C), with memset under many sites
   (D: 2.5). Is that the TLAB step fill (M: `ep9@origin/m2/m16 crates/ep9_heap/src/heap.rs:824-839`)
   or a missing inline fast path? This is a heap question for another area; L4-L6 cut the cell count
   either way.
5. **Fuse 5.** Can value stores call a hook cheaply enough (PSF handoff: about 76 ns vs 67-70 ns for
   the guard)? Until then, own-property probes stay the guard form for L1, L3, L10, L11.
6. **JIT build handlers.** Does the JIT build run SuspendGenerator, ResumeGenerator,
   SwitchOnGeneratorState and CallRuntime through the same slow entries? This sets the size of L8 (G).
7. **Records as lists (L4).** Does any path (inspector, heap snapshot, debug printers, structured
   clone) expect a record to be an object of class PromiseReaction?
8. **V8 object sizes in node.** Is pointer compression on in node 24 builds? It sets V8's word size
   (4 or 8 bytes) in Diagram 1 (G).
9. **Async generators in JetStream.** Which workloads use them? This sets the value of L9 and L11 (G).
10. **The PSF realm edge case** (PSF handoff item 5: node differs from the spec; ep9 keeps the spec).
    L1 has the same shape (the job realm is the realm of `then`). Does the PSF test cover a
    cross-realm thenable job?
11. **Closure cache after L1-L3.** With fewer closures, is the 64-slot `closure_info` cache
    (M: `ep9@origin/m2/m16 crates/ep9_vm/src/jobs.rs:367-387`) still needed in its present size?
12. **Interrupt poll per job.** The checkpoint calls `poll_interrupt` per job (M:
    `ep9@origin/m2/m16 crates/ep9_vm/src/abi/jobs.rs:253`); V8's CSA loop has no per-task poll in
    `RunMicrotasks` (G: from `builtins-microtask-queue-gen.cc:582-626`, not checked line by line).
    Is the poll measurable? (Its body is a decrement and a compare, M: `ep9@origin/m2/m16 crates/ep9_vm/src/abi/index.rs:93-99`.)
