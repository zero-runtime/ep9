# R4 EP9: where ep9 pays for per-file isolation, and the levers

Marks: M = measured or read now (command, file:line or URL), D = derived, G = guess.
Commits: ep9_vm and the loader at `ce663683` (main line, m17-p3); node:vm at `2e4332f8`
(branch m2m16/rt-vm; its handoff names 379a4d98 as a later head, not read here); snapshot
format at `5ec46451` (branch m2m16/c1a). Mac: macOS 27.2.1 arm64, 18 cores.
Runtimes: ep9rt built from `2e4332f8` (release, fat LTO), node v26.14.0 (the real binary
of a version manager; the `node` on PATH is a `vp` shim, so I did
not use it for any number in the tables below).

## 1. Summary

```text
 cost per test file, ep9 today (M = measured on the Mac)
 ------------------------------------------------------------------------------------
 one process per file   start 4.9 ms (node 32.9)  + lib JS compile (node:vm +3.3 ms)
                        + compile every module: 684 us per 9.6 KB (V8: 78; ep9 is L0 eager)
 one realm per file     realm 75 us bare / 114 us with sandbox (node 151)
                        + each run of a cached Script: 10 us base (node 1.3) + 140 KB never freed
                        + each call across realms 466 ns (node 5 ns)
                        + each sandbox global read 538 ns (node 36 ns)
                        + iterator/instanceof code 1.54x slower in a 2nd realm (node 1.88x for its own reasons)
```

- D: making a realm is not the ep9 problem (75 us, below node's 151 us). The problems are
  (1) compile (eager, no cache), (2) units never freed, (3) realm switch cost on each
  cross-realm call and each sandbox read, (4) fast paths that work in the first realm only.
- D: node's vm cost has another shape: context creation 151 us, every global access in the
  context through interceptors (36 ns vs 4 ns), memory pinned per context (Vitest 5.1.2 says
  so in its own source, section 6).

## 2. How ep9 makes a realm (ce663683)

```text
 Isolate::new                                    realm::create (Cx::create_realm)
   builtins::prepare: FunctionInfos per isolate    begin_realm_install (install list)
   realm::init -> init_core(first)                 clear 34 realm roots + 131 intrinsic slots
   realm::install                                  init_core(not first): REALM record, core
                                                     intrinsics, global, lexical record
                                                   install(): every non-lazy builtin function
                                                     object + intrinsics + properties (eager)
                                                   end_realm_install; switch back to caller
```

| # | Fact | Mark | Source |
|---|---|---|---|
| E1 | `Cx::create_realm` calls `realm::create`; returns the new global; the current realm stays | M | crates/ep9_vm/src/abi/realm.rs:31-34 |
| E2 | `realm::create` makes the new realm in the current-realm roots: blank them, `init_core`, `install`, then `switch` back | M | crates/ep9_vm/src/realm.rs:251-284 |
| E3 | `install` = `builtins::install` (all tables but lazy groups), AggregateError proto, `fill_intrinsics` | M | realm.rs:182-193 |
| E4 | The eager pass makes the function object of every definition of every non-lazy module, in each realm | M | crates/ep9_vm/src/builtins.rs:2035-2053 |
| E5 | Lazy groups: Temporal, Intl, and the TypedArray group (16 keys incl. ArrayBuffer, DataView, Atomics). The key holds HOLE until first use | M | builtins.rs:2350-2371; realm.rs:23-33 |
| E6 | 164 intrinsics (`IntrinsicId::ALL`); 131 of them live in builtin state slots (`INTRINSIC_SLOTS`), the rest in roots or symbol state | M | builtins.rs:467, 1792, 1124-1131 |
| E7 | 328 root slots: 0..35 roots (34 realm roots + RealmKey), 35..71 atoms, 71..327 single-char atoms, 327 = ArrayValues (isolate-wide) | M | crates/ep9_vm/src/runtime.rs:562-569, 580-584, 621-625 |
| E8 | Only the 34 realm roots switch with the realm; `clear_realm_roots` blanks them | M | runtime.rs:119-120, 480-484 |
| E9 | Per isolate (shared by realms): heap, atoms, symbols, builtin FunctionInfos ("every realm's function object of a definition points at the same one"), loaded units, one job queue | M | builtins.rs:1797-1805; runtime.rs:1-13, 252; vm.js@2e4332f8:62-64 |
| E10 | Per realm: REALM record (global, lexical, 164-entry intrinsics list, templates, module map in HOST_DEFINED), fuse block, all builtin function objects | M | realm.rs:35-40, 125-180, 212-220; crates/ep9_vm/src/module.rs:71-73 |
| E11 | "The current realm is the roots" (V8-A10): `switch` loads all 164 intrinsics from the record into roots/slots, sets lexical + realm roots, clears the function shape caches. The doc says "About 68 stores" but the loop is over all 164 ids | M | realm.rs:42-49, 286-312 |
| E12 | A cross-realm bytecode call goes cold: `slow::call` runs it nested through `call::call_function_object` (one Rust level per cross-realm call); every host call switches to the builtin's realm | M | realm.rs:51-58 |
| E13 | `builtins::existing_function` knows the first realm's builtin function objects only, so identity fast paths take spec steps in later realms. Users: iterator fast path (for-of, spread), instanceof (@@hasInstance), regexp, fuses, instance IC, facts export | M | realm.rs:69-70; builtins.rs:1998-2007; interp/slow/iter.rs:81-84; property.rs:1300-1307; instance_ic.rs:330-337; fuse.rs:955-970; regexp.rs:518 |
| E14 | Census of a new context's global, walked from JS (the walk also installs the lazy TypedArray group): ep9 954 objects, 881 functions, 67 own global keys; node v26.14.0 1072, 982, 68 | M | `ep9rt vmctx.cjs census 1`; `node vmctx.cjs census 1` |

## 3. How node:vm maps contexts to realms (2e4332f8)

```text
 vm.createContext(S)                       runInContext(code, S)
   lib/vm.js: node's checks                  compile: n.compile -> unit table id (vm.rs)
   n.makeContext(): create_realm +           enter(rec): forwarder per own key of S,
     23 no-op console methods                  walk all keys of S
   n.evaluate(kPairMaker) in G               n.run(id, G): clone unit, run_script in G
     (a compile + a unit load per context)   exit(rec): walk own keys of G (about 67)
   G.__proto__ = Proxy(S then OP)              + forwarders; copy var/function to S
   WeakMap S -> { G, base keys, fwd }        runOnce: n.release(id) (vm.rs table only)
```

| # | Fact | Mark | Source |
|---|---|---|---|
| V1 | A context is a realm: `make_context` = `cx.create_realm()` + V8's no-op console (23 methods) | M | crates/ep9_rt/src/node/vm.rs@2e4332f8:79-106, 174-196 |
| V2 | Units live in `Shared::vm` by id; `Units::get` returns a clone of the whole `(VerifiedUnit, String)` for each run | M | vm.rs@2e4332f8:108-133, 419-435 |
| V3 | `VerifiedUnit` wraps `CompiledUnit` (Vecs: strings, scopes, functions, source, hints), derive Clone: the clone is a deep copy | M | crates/ep9_bytecode/src/unit.rs@ce663683:887-905, 926-927 |
| V4 | The VM keeps every unit it runs until the isolate drops (route RT-UNIT-FREE) | M | vm.rs@2e4332f8:34-38; crates/ep9_vm/src/unit.rs@ce663683:1-10, 149-165; isolate.rs@ce663683:793-803 |
| V5 | Each `LoadedUnit::load` adds strong root ranges (strings + one per function const pool) that nothing removes | M | unit.rs@ce663683:149-165 |
| V6 | Sandbox sync: forwarders (accessors made by a pair maker run in the context realm, closing over the main realm's Reflect.get/set), Proxy prototype, copy-out of declarations on exit | M | crates/ep9_rt/src/node/lib/vm.js@2e4332f8:43-53, 299-324, 371-376 |
| V7 | `createContext` compiles and runs the pair maker in each new realm (`n.evaluate(kPairMaker, ...)`) | M | vm.js@2e4332f8:360-363 |
| V8 | `enter` walks all own keys of S; `exit` walks the forwarders and all own keys of G on every run | M | vm.js@2e4332f8:391-419, 464-494 |
| V9 | Script reuse: one compile, one table id; `Script#runInContext` runs the same id in any context; the FinalizationRegistry releases the table entry | M | vm.js@2e4332f8:620-621, 766-802 |
| V10 | Refused (never dropped): timeout, breakOnSigint, microtaskMode 'afterEvaluate', codeGeneration.strings false; not built: cachedData, measureMemory, vm.Module/SourceTextModule/SyntheticModule | M | vm.js@2e4332f8:61-71; rt-vm handoff.md:167-193 |
| V11 | D: Vitest 5.1.2 vm pools need `vm.SourceTextModule`, `vm.SyntheticModule` and an `importModuleDynamically` function; ep9 has none of them (V10), so Vitest's vm pools cannot run on ep9rt today | D | vitest@v5.1.2 packages/vitest/src/runtime/vm/utils.ts:52-53; vm/commonjs-executor.ts:147-150, 386, 426 |

## 4. Compiled units, the loader and the module graph

| # | Fact | Mark | Source |
|---|---|---|---|
| U1 | One compiled unit can run in many realms: `run_script(unit, file)` runs in the current realm, and vm.rs wraps it in `with_realm` | M | isolate.rs@ce663683:932-936; vm.rs@2e4332f8:353-368 |
| U2 | But each run loads a new `LoadedUnit` (new FunctionInfos, feedback, const pools). Nothing is shared between two runs of one unit except the interned atoms | M | isolate.rs@ce663683:793-803; unit.rs@ce663683:127-230 |
| U3 | Feedback rule: "Feedback vectors belong to one FunctionInfo, whose functions are all of one realm" (a share of FunctionInfos across realms breaks it) | M | realm.rs@ce663683:63-64 |
| U4 | Host module graph: one per runtime (`Loader { graph, resolver, ... }`, Rust data only) | M | crates/ep9_rt/src/module/mod.rs@ce663683:76-88; module/graph.rs:1-3, 46-50 |
| U5 | VM module records: one module map per realm; "a name loads once per realm" | M | module.rs@ce663683:71-73; isolate.rs@ce663683:952-954 |
| U6 | `Hooks::load` reads and compiles the file on each VM load request; no unit cache. `resolve_from` calls the resolver each time (oxc_resolver keeps its own caches: G) | M (G for the resolver cache) | module/mod.rs@ce663683:367-392, 168-207 |
| U7 | So N realms that import one module compile it N times (D from U5 + U6) | D | U5, U6 |
| U8 | CommonJS cache `K.cjs` is a JS object of the runtime (main realm) | M | crates/ep9_rt/src/module/cjs.rs@ce663683:7-14, 194 |
| U9 | One runtime per thread (rule A-1, thread-local `Shared`) | M | crates/ep9_rt/src/state.rs@ce663683:6-7, 68-82 |
| U10 | Compile is eager (L0); L1 lazy compile has only its frame (C3-a), the lazy path is C3-b (on the switch list) | M | crates/ep9_frontend/src/lazy.rs@ce663683:1-2; docs/plan/01-front-end.md@ce663683:176-182; map-m4.md:104 |
| U11 | Code cache: `CompiledUnit::to_bytes/from_bytes` exist; no key, no cache dir, no hit path | M | map-m4.md:41, 159 |

## 5. The startup snapshot (C1-a format, C1-b loader)

| # | Fact | Mark | Source |
|---|---|---|---|
| S1 | C1-a format v1: 160 B header, 6 sections in fixed order: roots (one word per root slot), intrinsics (one word per IntrinsicId "of the realm"), fuses, root_shapes, external_refs, heap | M | crates/ep9_unit/src/snapshot.rs@5ec46451:19-48 |
| S2 | Every kind in every blob, unknown kind refuses, any format change bumps FORMAT_VERSION (SB8) | M | snapshot.rs@5ec46451:101 |
| S3 | The loader (C1-b) maps the blob, rewrites pointers, fills the root table: an isolate start, once | M | snapshot.rs@5ec46451:7-17; c1a handoff.md:23-31 |
| S4 | C1-b (heap walker/writer, ep9_heap + ep9_vm) is on the switch list; size 12-25 agent-days (G in the map) | M | map-m4.md:102, 156 |
| S5 | Can a realm be cloned from the v1 blob? Not as the format stands: it holds one realm's 164 intrinsics and one root table, with no per-realm section that a runtime could load N times. A realm clone needs a per-realm section (FORMAT_VERSION 2, free before the first shipped blob) or an in-memory "template realm" copy (no file format) | D | S1-S3; c1a handoff.md:118-127 |
| S6 | ep9's builtin FunctionInfos are already per isolate, so a realm clone copies cells only (functions, prototypes, global), not code | D | builtins.rs@ce663683:1797-1798 |
| S7 | node does this: each vm context comes from a V8 context snapshot (`Context::FromSnapshot(..., SnapshotData::kNodeVMContextIndex, ...)`); primordials are not made for vm contexts ("even deserializing them slows things down") | M | node v26.14.0 src/node_contextify.cc:238-269, 278-280; src/node_snapshotable.cc:1267-1268 (https://github.com/nodejs/node/blob/v26.14.0/src/node_contextify.cc) |
| S8 | With that snapshot, a node v26.14.0 context costs 151 us on this Mac; an ep9 bare realm made by the eager install costs 75 us. So a realm snapshot would save at most about 75 us per realm for ep9 | D | table 7.1 rows ctx, ctx_dont |

## 6. Vitest 5.1.2 facts that touch ep9 (read now, clone tag v5.1.2, a718e121)

| # | Fact | Mark | Source |
|---|---|---|---|
| T1 | vm pools evaluate every module again in each fresh context; Vitest caches one `vm.Script` per module id and environment and reuses it across contexts | M | packages/vitest/src/runtime/moduleRunner/moduleEvaluator.ts:28-50 (https://github.com/vitest-dev/vitest/blob/v5.1.2/packages/vitest/src/runtime/moduleRunner/moduleEvaluator.ts) |
| T2 | "Node never collects a vm context in which multiple scripts installed closures ... a long-lived vm worker accumulates every test file's world until it hits `vmMemoryLimit` and gets recycled" | M | packages/vitest/src/runtime/vm/utils.ts:124-131 |
| T3 | vm workers set `--no-compilation-cache`: V8's isolate compilation cache keeps evaluated SourceTextModules alive | M | packages/vitest/src/runtime/workers/vm.ts:203-209 |
| T4 | T1 on ep9 = one compile, then a deep unit clone + a new LoadedUnit for each context (V2, U2), never freed (V4): the ep9 form of T2 | D | T1, V2, V4 |

## 7. Measurements (Mac, single process each, script bench/r4/vmctx.cjs)

Script: B/r4/vmctx.cjs
(own script: R3 had no createContext timing script when I started). Runner: run.sh; raw:
results.jsonl, scale.jsonl, hot.jsonl, compile.jsonl, xcall.jsonl, key.jsonl, fwd.jsonl,
start.json. Each row: 7 process runs (start: 30), each run = 10 warm-up ops + N timed ops,
`process.hrtime.bigint()`; RSS = `/usr/bin/time -l` max resident set size.
ep9rt: `CARGO_TARGET_DIR=<wt>/target cargo build --release --locked -p ep9_rt --bin ep9rt`
(from crates/ep9_rt, 52 s, binary sha256 65625fe5e14f82f0..., target dir removed after).
"mid" script = 9,643 bytes: 20 test-like functions using Array methods, Map, JSON, RegExp,
a class, template strings. Other agents ran on the Mac at the same time: a node re-run moved
file_new from 202 to 258 us, so read small gaps as noise.

### 7.1 Per-op cost (us per op; median, min, max of 7 runs)

| mode | what one op is | N | ep9rt | node v26.14.0 | ep9 RSS MiB | node RSS MiB |
|---|---|---|---|---|---|---|
| ctx_dont | createContext(DONT_CONTEXTIFY): bare realm | 500 | 74.9 (71.9-79.5) | 150.6 (148.3-156.3) | 22.7 | 156.7 |
| ctx | createContext({}) | 500 | 114.3 (112.3-121.6) | 150.9 (140.7-158.7) | 27.0 | 157.0 |
| ctx_run | createContext + runInContext('x = 1') | 500 | 146.3 (138.7-154.4) | 153.0 (146.3-156.1) | 27.7 | 137.4 |
| ctx_lazy | ctx_run with `new Uint8Array(4)` (ep9 lazy group) | 500 | 172.4 (163.1-179.3) | 153.8 (145.9-162.2) | 30.0 | 136.3 |
| run_same | runInContext('x = 1') in one context | 2000 | 25.3 (24.4-26.7) | 1.9 (1.8-2.2) | 23.5 | 56.7 |
| script_same | one Script, runInContext, one context | 2000 | 10.2 (9.6-12.1) | 1.3 (1.0-1.7) | 23.3 | 55.7 |
| this | runInThisContext('x = 1') | 2000 | 14.6 (13.4-15.5) | 1.0 (1.0-1.3) | 15.7 | 56.4 |
| file_new | createContext + runInContext(mid) | 200 | 878.1 (840.4-930.6) | 258.0 (228.5-270.3) | 52.7 | 90.4 |
| file_script_new | one Script(mid); new context per run | 200 | 275.8 (260.8-313.3) | 252.9 (224.6-264.8) | 51.5 | 90.4 |
| file_this | one Script(mid); runInThisContext | 500 | 100.5 (98.0-107.1) | 53.0 (49.5-56.3) | 89.5 | 60.7 |
| compile_mid | new vm.Script(mid + unique comment) | 200 | 684.2 (649.5-699.1) | 78.0 (77.1-83.0) | - | - |
| compile_run_mid | runInThisContext(mid + unique comment) | 200 | 790.2 (732.8-822.4) | 458.0 (446.6-487.2) | - | - |

D from 7.1:
- Sandbox setup on ep9 (pair maker + Proxy + WeakMap) = ctx - ctx_dont = about 39 us.
- ep9 compile of the mid script about 600 us of file_new (878 - 276); node shows no such gap
  (258 vs 253) as V8's isolate compilation cache hits the repeated source (compile_mid with a
  unique source: 78 us).
- First use of the TypedArray lazy group in a realm: about 26 us (ctx_lazy - ctx_run).
- ep9 per-run base cost in a context (script_same) is 10.2 us vs node 1.3 us: unit clone +
  unit load + enter/exit walks + 2 realm switches (G for the split: no profile).

### 7.2 Scaling and memory (median of 7 runs; RSS min-max)

| runtime | mode | N | us/op | max RSS MiB |
|---|---|---|---|---|
| ep9rt | ctx | 100 / 1000 / 3000 | 130.5 / 162.3 / 157.2 | 20.3 / 34.6 / 64.3 |
| ep9rt | ctx_dont (5 runs) | 500 / 3000 / 10000 | 69-87 / 68-70 / 69-71 | 22-23 / 42-43 / 62-64 |
| ep9rt | file_this | 100 / 500 / 2000 | 110.7 / 100.5 / 129.2 | 31.7 / 89.5 / 298.8 (298.5-299.3) |
| ep9rt | this | 500 / 2000 / 8000 | 16.5 / 14.6 / 16.9 | 12.6 / 15.7 / 27.4 |
| node | ctx | 100 / 1000 / 3000 | 186.3 / 174.3 / 161.7 | 76.1 / 155.7 / 156.9 |
| node | file_this | 100 / 500 / 2000 | 65.3 / 53.0 / 60.5 | 55.0 / 60.7 / 71.7 |

D from 7.2:
- ep9 realms are collected: bare-realm RSS grows less than linearly (22, 42, 63 MiB).
- ep9 keeps about 140 KB per run of the 9.6 KB mid script (linear: 144 KB/run 100-500,
  140 KB/run 500-2000), about 2 KB per run of `x = 1`, and about 15 KB per sandboxed
  context (ctx) against less for ctx_dont. This matches V4/V5 (units never freed; the pair
  maker is one more unit per context). G: no heap census, so the split is not measured.
- node: about 9 KB/run for file_this and a plateau for ctx (its GC runs).

### 7.3 Steady state in a second realm (us per run of the loop; 7 runs x 30 ops)

| loop (5000 iterations) | ep9 main realm | ep9 context | ratio | node main | node context | ratio |
|---|---|---|---|---|---|---|
| HOT: for-of array + string, spread, Math.max(...arr), instanceof | 7744.8 (6694.4-8270.7) | 11927.8 (11337.0-12500.0) | 1.54 | 1416.5 (1155.0-1597.5) | 2656.1 (2261.2-2700.1) | 1.88 |
| PLAIN control: index loops, slice, Math.max(a,b,..), Array.isArray | 3167.4 (3007.8-3235.8) | 3377.8 (3348.2-3518.0) | 1.07 | 693.7 (614.7-1275.9) | 1211.8 (1199.6-1652.6) | 1.75 |

D: on ep9 the extra cost in a second realm is in the iterator/instanceof paths (E13); node's
extra cost is in all global access (its control loop is also 1.75x).

### 7.4 Crossing realms (ns per op; 20000 ops in a function-local loop; 7 runs x 50)

| op | ep9rt | node v26.14.0 |
|---|---|---|
| call a main-realm function from main-realm code | 6.1 | 4.5 |
| call a context-realm function from context code | 6.6 | 4.4 |
| call a main-realm function from context code | 465.9 (us/run 9273.0-9453.9) | 5.0 |
| read a main-realm global data property (main code) | 6.1 | 4.1 |
| read a global the context made by `var` (context code) | 19.6 | 36.7 |
| read a sandbox key from context code | 537.9 (us/run 10399.5-11012.1) | 36.3 |
| emulated L5 forwarder: context-realm getter `return S0.K` | 48.9 (us/run 923.1-1055.0) | 67.6 |

D: an ep9 cross-realm call costs about 76x a same-realm call (E11, E12); a sandbox read today
runs the forwarder, which calls the main realm's Reflect.get (a host call that switches realm,
E12), so it pays the switch twice. A forwarder that does a plain [[Get]] in the context realm
reads in about 49 ns (emulation; G that the real vm.js change gives the same).

### 7.5 Process start (hyperfine -N, 3 warm-up, 30 runs; median, min, max)

| command | wall ms | peak RSS MiB |
|---|---|---|
| ep9rt empty.cjs | 4.86 (4.45-7.18) | 7.1 |
| node empty.cjs | 32.92 (30.32-44.49) | 50.3 |
| ep9rt reqvm.cjs (`require('node:vm')`) | 8.16 (7.24-18.70) | 10.3 |
| node reqvm.cjs | 34.07 (32.06-38.70) | 50.4 |

D: `require('node:vm')` adds about 3.3 ms on ep9 (lib/vm.js, 915 lines, compiled from source
at first use, vm.rs:160); node adds about 1 ms (its lib is in the snapshot/code cache: G).
Not measured: a profile of the 75 us realm (macOS `sample` gave no call graph for ep9rt).

## 8. Levers for cheap isolation in ep9

```text
 lever                                   gain (M = measured, D, G)              cost   lane
 ------------------------------------------------------------------------------------------------
 R1 forwarder = context-realm getter     sandbox read 538 -> ~49 ns (M, emul.)  S      L5 RT (vm.js only)
 R2 unit cache by (text, file, offsets)  ~600 us per 9.6 KB repeat (M gap)      S-M    L5 RT
    for vm compile, Hooks::load, CJS     N realms x M modules -> M compiles (D)
 R3 compile the pair maker once          part of 39 us + 1 unit per ctx (D)     S      L5 RT
 R4 skip enter/exit walks when S is      part of 10.2 us/run (G)                S-M    L5 RT
    untouched (or R-V4 below)
 C1 realm template / realm snapshot      <= 75 us per realm (D, S8)             L      L4 C1 (format v2) + switch list
 C3 L1 lazy compile (C3-b)               compile 684 us vs V8 78 us (M)         M      L4 CORE, switch list
 A1 code cache on disk                   compile per process -> 0 (D)           M      AOT lane, off list
 V1 RT-UNIT-FREE + load-once units       140 KB/run kept (M slope), clone/run   L      ep9_vm, switch list
 V2 cheap realm switch (no 164-copy;     cross-realm call 466 -> ~6 ns (G)      L      ep9_vm, switch list (V8-A10 ADR)
    frame push, not nested Rust call)
 V3 per-realm builtin identity           HOT loop 1.54x -> ~1.07x (D)           M      ep9_vm, switch list
 V4 RT-VM-INTERCEPT (named hooks)        no sync walks, data props (D)          L      ep9_vm, switch list
 V5 more lazy install per realm          <= 75 us per realm (D)                 M      ep9_vm, switch list
```

Cost: S = days, M = 1-3 weeks, L = weeks + ADR (all G, except C1-b 12-25, C3 8-14 and A1
8-15 agent-days from map-m4.md:102, 104, 159).

Lever notes:
- R1 (L5): kPairMaker (vm.js@2e4332f8:323-324) makes `function () { return get(S, k); }` with
  the main realm's Reflect.get. A context-realm getter `return S[k]` (and a sloppy setter
  `S[k] = v`, as the current code drops the Reflect.set result) keeps Codex rt-vm finding 4
  (no main-realm function on G) and needs no ep9_vm change. Gain M by emulation (7.4).
- R2 (L5): node gets this from V8's isolate compilation cache (7.1: file_new = file_script_new
  on node); Vitest keeps its own Script cache (T1) and turns V8's off (T3). On ep9 the cache
  is Rust data (rule G-8). Without V1 a cache hit still loads a new unit per run.
- V1 (switch list) is the gate for any long-lived worker that runs many files in realms: at
  140 KB per 9.6 KB script run (about 15 bytes kept per source byte, G for other scripts), a
  2 MB module graph per test file keeps about 29 MB per file (D). The root ranges also grow
  (V5), so each GC scans more roots (D). Load-once units need a per-realm feedback rule (U3).
- V2 (switch list): node pays about 5 ns per cross-context call (7.4). If the runner (expect,
  spies, the module runner) lives in the main realm and test code in a context realm, each
  call between them costs about 466 ns on ep9 today (D).
- C1 (L4): realm creation is already cheap (75 us vs node 151 us), so a realm snapshot is the
  lowest-value lever for isolation (D, S8). It still helps isolate start (process-per-file
  mode) when C1-b lands, with the lib JS units in it (G).
- Process per file on ep9 is cheap at start (4.9 ms vs node 32.9 ms, M) but pays the full
  eager compile of every module each time (U10, 7.1 compile_mid): C3 and A1 are the levers
  there (D).

## 9. Open points

- G: the split of the 75 us realm and of the 10.2 us per-run base (no profiler output).
- G: R1 real gain (only an emulation was timed).
- D, not measured: what share of the 140 KB/run is LoadedUnit vs heap.
- For R1-R3 to decide: does Vitest run its runner and expect inside the context realm or in
  the main realm in vm pools (decides how much V2 matters)?
- The worktree W/m16-r32-ep9 stays (detached at
  2e4332f8, no change, third_party seeded); its target dir is removed.
