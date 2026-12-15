# R3 ENGINES: what isolation costs at the engine and runtime level

Date: 2026-12-06. Part R3 of the Vitest-isolation research (goal: where a test runner pays for
per-file isolation, why Bun pays less and what Bun gives up, and which engine features would make
isolation cheap in ep9).

Marks: **M** = measured or read now (command, file:line or URL). **D** = derived from M facts.
**G** = guess.

Versions (M, `node -p process.versions`, `bun -p process.versions`, `deno --version`):

| what | version |
|---|---|
| node | v26.14.0, V8 14.6.202.34-node.58 |
| node source | shallow clone, tag v26.14.0, commit 193c052e, `E/node` (V8 source read from its `deps/v8`) |
| bun | 1.4.5, WebKit fork d6375c72 (`process.versions.webkit`); source: `E/bun` (tag bun-v1.4.5, a7733435) |
| deno | 2.6.1, V8 14.2.231.17-rusty |
| upstream WebKit | `E/webkit` main f30433b2 (2026-11-19) |
| QuickJS | `E/quickjs` master e585640f, VERSION 2026-06-04 |
| Vitest (for the tie-in only) | 5.1.2, installed in `bench/node_modules` by R2 |

Machine: Apple M5 Max, 18 cores, 128 GB (M, `sysctl`). Other agents ran at the same time
(load average 8.7 at the start, M, `uptime`), so small numbers have some noise.

Method: every number below is the **median of 5 runs, each a fresh process, [min..max]**, made by
`bench/engines/drive.mjs`. Run-to-run note (M): a second session ~15 minutes later (load average
11 to 20) gave the same ratios but absolute times 0% to 35% lower for some scripts (session 2
values are given where they were taken: context creation, QuickJS, deserialization, tier-up).
Compare rows inside one table; do not compare small absolute gaps across sessions. Raw lines: `bench/engines/results/raw.jsonl`; table:
`bench/engines/results/summary.tsv`. Scripts are in `bench/engines/` (list at the end).

---

## 0. The short answer (D)

```text
 cost of ONE fresh unit (node 26.14 / bun 1.4.5 / deno 2.6.1, median ms)

 vm context        |#                              0.14 / 0.023 / 0.13
 Worker (isolate)  |###########                    4.4  / 4.7   / 6.9
 child process     |###############################################  21.7 / 5.1 / 17.2

 cost of re-running ONE 544 KB library (lodash) in that unit, node, ms
 shared compile    |#######                        3.3   (bytecode shared, run only)
 cachedData        |########                       4.1
 cold              |###############                7.4   (parse + compile + run)
```

1. The unit is cheap. The **module graph is not**: one lodash-size module costs 3 to 7 ms per
   fresh unit, which is 12x to 50x the cost of a vm context in node. A runner that isolates per
   file pays for **re-evaluating every module of the graph in every file**. (D from tables 5.1, 5.6)
2. In node, code inside a contextified vm context pays a **tax on every global name**: a builtin
   read (`Math`) is ~57 ns, not ~0.6 ns (~90x); a global write is ~254 ns (~770x). Cause: V8 named
   interceptors, one C++ call per access. (M, table 5.2; source in 1.2)
3. Bun is cheaper for four reasons: a JSC global object is 5x cheaper to make (lazy intrinsics,
   53 KB not 164 KB); JSC's code cache keys on the source text, so the same text hits again
   under any file path;
   a process spawn is 4x cheaper; and its vm global skips work. **What Bun gives up** (M, 5.8):
   in a contextified context, `var` globals do not stay in sync with the sandbox, and builtin
   reads still cost ~10 to 12 ns because the vm global object turns off property caching.
4. Node vm contexts that ran a `vm.SourceTextModule` are **never collected** (M, 50 of 50 alive,
   ~233 KB each). Plain `vm.Script` contexts are collected. This is why Vitest's vm pools must
   recycle workers by memory (D, with the Vitest comment in 6.3).

---

## 1. node:vm in node v26.14.0

### 1.1 What `vm.createContext()` makes

- **M** `src/node_contextify.cc:142-168` `ContextifyContext::New`: a contextified context uses the
  global template with interceptors (`env->contextify_global_template()`); a vanilla
  (DONT_CONTEXTIFY) context uses no template.
- **M** `src/node_contextify.cc:238-270` `CreateV8Context`: with a template and a node snapshot,
  `Context::FromSnapshot(isolate, SnapshotData::kNodeVMContextIndex, ...)`; with no template,
  `Context::New(isolate, nullptr, {} template, ...)` and then `InitializeBaseContextForSnapshot`
  (it deletes `Intl.v8BreakIterator` at run time, `src/api/environment.cc:934-957`).
- **M** `src/env.h:657-659`: snapshot context indexes: vm context = 0, base (worker) = 1, main = 2
  (V8 adds 1 for its default context, `deps/v8/src/api/api.cc` `index_including_default_context
  = context_snapshot_index + 1`).
- **M** `src/node_snapshotable.cc:1263-1276`: node's built-in snapshot holds a default context, a
  vm context, a base context and the main context.
- **M** `src/node_contextify.cc:278-385` after the V8 context exists: `InitializeContextRuntime`,
  `SetSecurityToken`, embedder data (sandbox, code-gen flags), `SetPrivate` of the
  host-defined-option symbol on the global, `env->AssignToContext`, a wrapper object
  (`contextify_wrapper_template()->NewInstance`), a cppgc `ContextifyContext`, and `SetPrivate` of
  the wrapper on the sandbox. Primordials are **not** set up for vm contexts (comment at
  `:278-281`: "even deserializing them slows things down significantly").
- **M** (`node --profile-deserialization`, script `deser.sh`): both kinds deserialize ~65 KB from
  the snapshot (vm context #1: 65,400 bytes; default context #0: 65,736 bytes), median
  **0.146 ms [0.133..0.156]** (contextified) and **0.139 ms [0.123..0.156]** (DONT_CONTEXTIFY),
  200 contexts per run (session 2: 0.108 [0.107..0.110] and 0.107 [0.106..0.108],
  `results/deser.txt`). The main context is #3, 699,040 bytes, 1.46 ms (one run).
- **D** V8 deserialization is ~80% of the 0.17 to 0.18 ms that `createContext` costs in node
  (table 5.1); the node-side setup is the other ~0.03 to 0.04 ms.

### 1.2 The interceptors on a contextified global

- **M** `src/node_contextify.cc:196-236` `InitializeGlobalTemplates`: one
  `NamedPropertyHandlerConfiguration` and one `IndexedPropertyHandlerConfiguration`, each with 7
  callbacks (getter, setter, query, deleter, enumerator, definer, descriptor), flags
  `kHasNoSideEffect | kHasDontDeleteProperty`.
- **M** `src/node_contextify.cc:559-595` getter: `sandbox->GetRealNamedProperty`, then on a miss
  `global_proxy()->GetRealNamedProperty`, inside a `TryCatchScope`. So a builtin like `Math`
  costs a C++ call plus **two** property lookups (a miss on the sandbox, a hit on the global).
- **M** `src/node_contextify.cc:598-661` setter: two `GetRealNamedPropertyAttributes`, a
  `sandbox->Set`, and (if declared on the sandbox) `GetOwnPropertyDescriptor` +
  2x `HasOwnProperty` for accessors. This is why writes cost more than reads (table 5.2).
- **M** https://github.com/nodejs/node/issues/31658 (opened 2020-02-06 by a Jest maintainer):
  `Math` in a vm script ~1,600 to 1,700 ms vs ~7 ms with a cached reference; a node collaborator
  said "There is nothing node can do to help performance here" because of V8's global proxy
  design. Closed as not planned on 2026-08-09 (stale). An earlier fix attempt (PR #30709) was
  closed unmerged.
- **M** Deno 2.6.1 uses the same design: `ext/node/ops/vm.rs` at tag v2.6.1 sets named and
  indexed handlers with the same 7 callbacks and `HAS_NO_SIDE_EFFECT`, and creates the context
  with `v8::Context::from_snapshot`
  (https://raw.githubusercontent.com/denoland/deno/v2.6.1/ext/node/ops/vm.rs). Its global-access
  numbers match node's (table 5.2).

### 1.3 `vm.constants.DONT_CONTEXTIFY`

- **M** Added by https://github.com/nodejs/node/pull/54394 (merged 2024-08-29), released in
  v22.8.0 and v20.18.0 (`doc/api/vm.md:270-274` at v26.14.0). The PR text: it can "speed up the
  global access if they don't need the interceptor behavior", and makes freezing the global
  possible.
- **M** What it changes: no interceptor template, `Context::New` from V8's default snapshot
  context (1.1), the returned object **is** the context's `globalThis`, the global can be frozen
  (`doc/api/vm.md:2094-2160`).
- **M** It does not make the context cheaper to create: 183.8 vs 171.6 us (session 1), 161.6 vs
  163.5 us (session 2) (table 5.1). It makes global access as fast as the main context (table 5.2).
- **M** https://github.com/nodejs/node/pull/62459 ("vm: DONT_CONTEXTIFY when no contextObject
  set", semver-major) was closed unmerged by the stale bot on 2026-08-27. At v26.14.0,
  `createContext()` with no argument still contextifies (`lib/vm.js:226`, default
  `{ __proto__: ObjectPrototype }`).
- **M** Deno 2.6.1 exports the symbol but `createContext(DONT_CONTEXTIFY)` throws
  `ERR_INVALID_ARG_TYPE` (script `probe.cjs`).

### 1.4 Code sharing and caches across contexts in one isolate

- **M** V8's script compile cache is **per isolate**, not per context. Key
  (`deps/v8/src/objects/compilation-cache-table.cc:211-288`, `ScriptCacheKey::MatchesScript`):
  source, script name, line and column offset, origin options, wrapped arguments, and the
  **host-defined options compared element by element with StrictEquals**.
- **M** `vm.Script` compiles an `UnboundScript` (`src/node_contextify.cc:1062`); each run binds it
  with `BindToCurrentContext` (`:1263`), which builds a new `JSFunction` over the **same**
  `SharedFunctionInfo` (`deps/v8/src/api/api.cc:1886-1895`). So bytecode is shared.
- **M** (script `tierup.cjs`, `--allow-natives-syntax`, 5 runs): the same `vm.Script` run in 3
  new contexts. Context 0: function starts lazy (no bytecode), ends TurboFan. Contexts 1 and 2:
  start with **Sparkplug** code (shared on the SFI) but **not** optimized, and re-tier to
  TurboFan. First 20k calls: median 2.26 ms [2.13..5.76] in context 0, median 1.74 ms
  [1.69..2.33] in contexts 1 and 2 (5 processes; session 2: 1.48 [1.38..1.60] vs 1.07
  [0.91..1.28], `results/tierup.jsonl`).
  **D**: bytecode and baseline code are shared; feedback and optimized code are per context, so
  every fresh context warms up again.
- **M** `lib/internal/vm.js:60-89` `getHostDefinedOptionId`: no `importModuleDynamically` -> a
  constant symbol (cache can hit); a function without `--experimental-vm-modules` -> another
  constant symbol; a function **with** `--experimental-vm-modules` -> `Symbol(hint)`, a new
  symbol per script, so **the isolate cache can never hit**. Measured: `hdo` row in table 5.6,
  compile 2.28 ms every time, same as cold.
- **M** https://joyeecheung.github.io/blog/2023/12/31/fixing-nodejs-vm-apis-4: from v16.11.0 to
  the fix, every `vm.Script` had host-defined options, so the cache never hit (100 compiles of a
  ~10 MB bundle: ~56 ms in v16.10 vs ~5,600 ms after). Fixes: PR #49950 and PR #50137 (constant
  symbols). The long-term fix (V8 issue 10284: cache only bytecode, so host options do not
  matter) is named as not done in that post.
- **M** V8 14.6 `Compiler::GetWrappedFunction` now does look up and put the isolate cache
  (`deps/v8/src/codegen/compiler.cc:4165`, lines +25..+48). Measured (script `cfn.cjs`, 5 runs):
  `vm.compileFunction(lodash)` with the same file name: first ~2.2 ms, then **0.003 to 0.004
  ms**; a new file name each time: ~1.7 to 2.0 ms.
- **M** `node:module` `enableCompileCache()` (on-disk V8 code cache across processes) was added in
  v22.8.0 (`doc/api/module.md:512` at v26.14.0).

### 1.5 The leak class (host-defined options, importModuleDynamically, modules)

- **M** https://joyeecheung.github.io/blog/2023/12/30/fixing-nodejs-vm-apis-1: the old leak in
  `vm.compileFunction`: a numeric id in host-defined options, a native `CompiledFnEntry` held in
  `env->id_to_function_map`, a strong `v8::Global` to the JS wrapper, and a WeakMap from the
  wrapper to the callback. V8 could not see the cycle, so every compile leaked until the
  environment ended. Issues: nodejs/node#42080, #44211; first fix #46785 was reverted (a
  use-after-free).
- **M** https://joyeecheung.github.io/blog/2023/12/30/fixing-nodejs-vm-apis-3 and
  https://github.com/nodejs/node/pull/48510: the rework uses a **Symbol** as the host-defined
  option and a WeakMap keyed by it to keep the referrer alive while `import()` can still run.
- **M** https://github.com/nodejs/node/issues/33439 (2020): `SourceTextModule` instances never
  cleaned up; a maintainer said modules cannot be collected one by one, the whole context must go.
- **M** (script `leak.cjs`, 50 contexts, 6 full GCs, WeakRef count, 5 runs, all the same):

  | node 26.14.0 | contexts still alive | heap left per context |
  |---|---|---|
  | 0, 1 or 2 `vm.Script` per context (fresh, shared or CJS-wrapper) | 0 / 50 | 0.7 to 4.8 KB |
  | same with `importModuleDynamically` (+ flag) | 0 / 50 | 4.8 KB |
  | 1 `vm.SourceTextModule` per context | **50 / 50** | **232.6 KB** |
  | 2 `vm.SourceTextModule` per context, contextified or DONT_CONTEXTIFY | **50 / 50** | ~299 KB |
  | bun 1.4.5, any case incl. SourceTextModule | 1 / 50 | 4 to 7.5 KB |
  | deno 2.6.1, `vm.Script` cases | 0 / 50 | 2 to 4.8 KB |

  **G**: the one live context in Bun is the last one, kept by JSC's conservative stack scan.
  **G**: the cause in node is not found; `ModuleWrap` is `MakeWeak()` (`src/module_wrap.cc:165`),
  so the pin is somewhere else.

---

## 2. V8 context creation from the snapshot (V8 14.6 in node 26.14.0)

- **M** `deps/v8/src/init/bootstrapper.cc:6970-7114` `Genesis::Genesis`: if the isolate came from
  a snapshot, `Snapshot::NewContextFromSnapshot(isolate, global_proxy, index, ...)`. With index 0
  **and** a global template, V8 also runs `CreateNewGlobals` + `HookUpGlobalObject` +
  `ConfigureGlobalObject` (rebuilds the global from the template and copies properties). With no
  snapshot it builds every builtin object from C++ (`CreateRoots` ... `InstallABunchOfRandomThings`).
  After both paths: `InitializeExperimentalGlobal()` runs at every context creation.
- **M** `deps/v8/src/snapshot/snapshot.cc:203-218` `NewContextFromSnapshot`: extract the context
  data from the blob, decompress if needed, `ContextDeserializer::DeserializeContext`. The whole
  context object graph is deserialized at once (no lazy intrinsics in V8 contexts) (**D** from
  the code path and the ~164 KB heap per empty context).
- **M** https://v8.dev/blog/custom-startup-snapshots (2015-09-25): snapshot context creation
  "from 40 ms down to less than 2 ms" on desktop.
- **M** today, on this Mac: ~0.14 ms per vm context (1.1), 164.6 KB of V8 heap per empty context
  (table 5.1).

## 3. JSC (upstream WebKit 2026-11-19, and Bun's fork in bun 1.4.5)

- **M** `Source/JavaScriptCore/runtime/JSGlobalObject.cpp` (3,928 lines): 174 `initLater(` calls;
  `JSGlobalObject.h` has 95 `LazyProperty<`/`LazyClassStructure` members; the static table
  `globalObjectTable` (`JSGlobalObject.cpp:699-750`) makes `Math`, `JSON`, `Reflect`, `Proxy`,
  typed arrays, `Map`, `Set`, `Date`, `Error`s ... `PropertyCallback` or `ClassStructure`
  entries that are built on first use. **D**: a JSC global object is cheap because most
  intrinsics are made only when code touches them; JSC has no heap snapshot for contexts.
- **M** JSC's code cache (`runtime/CodeCache.cpp:153-175`, `parser/SourceCodeKey.h:77-121`): the
  key is the **source text** + parse flags + an empty name + the URL **host**; the file path is
  not in the key. Limits: ~16 MB working set, 2,000 entries (`CodeCache.h:183-185`). **M**
  (table 5.6, row `cold`): Bun compiles lodash with a new file name in 0.007 ms (hit); with a new
  source text 2.19 ms (miss).
- **M** Bun's vm context (`src/jsc/bindings/NodeVM.cpp:952-1060`, `NodeVM.h:102-131`):
  `NodeVMGlobalObject` is a `Bun::GlobalScope` (a plain `JSC::JSGlobalObject` subclass,
  `BunGlobalScope.h:10`), not the full Bun global; it gets a `NodeVMGlobalProxy` and a null
  prototype. Structure flags (`NodeVM.h:106`) include `OverridesGetOwnPropertySlot`, `OverridesPut`
  and **`ProhibitsPropertyCaching`**. `getOwnPropertySlot` (`NodeVM.cpp:1248-1393`) looks in the
  sandbox first, then the global. **D**: no inline cache for names that go through this path, so
  builtin reads cost ~10 to 12 ns in both contextified and DONT_CONTEXTIFY contexts (the class
  is the same), but `var` globals use JSC's global variable slots and skip the hook (fast, and
  out of sync: 5.8).
- **M** ShadowRealm: upstream WebKit **removed** it on 2026-10-13, commit d5f13fa851de
  (https://bugs.webkit.org/show_bug.cgi?id=327263, "It never shipped..."; it says the ShadowRealm
  prototype, structure and constructor "were created eagerly and unconditionally in
  JSGlobalObject::init ... so every realm paid" for it). Bun 1.4.5's fork still has it
  (`typeof ShadowRealm === 'function'`, and `NodeVM.cpp` still lists
  `deriveShadowRealmGlobalObject`).
- **M** Spec status: the draft at https://tc39.es/proposal-shadowrealm is titled "Stage 2.7 Draft
  / February 10, 2025".

## 4. QuickJS (2026-06-04) as the small-engine reference

- **M** `quickjs.c:2651-2685` `JS_NewContextRaw`: allocate the context and its class prototype
  table, `JS_AddIntrinsicBasicObjects`. `:2687-2710` `JS_NewContext` adds every other intrinsic
  group eagerly from C (Date, Eval, RegExp, JSON, Proxy, Map/Set, TypedArrays, Promise, WeakRef).
  No snapshot, no laziness. Atoms and shapes live in the runtime, shared by all contexts.
- **M** (`bench/engines/qjs/qjs_ctx_bench.c`, `cc -O2`, 5 runs):

  | QuickJS | session 1, median [min..max] | session 2 (`results/quickjs.jsonl`) |
  |---|---|---|
  | `JS_NewContext` | **44.8 us** [42.9..49.2], 59.3 KB per context | 40.6 us [39.4..42.2]; again 42.2 [39.7..44.7] next to the 5.1 rerun |
  | `JS_NewContextRaw` | 6.14 us [5.93..6.45], 13.1 KB | 6.04 us [5.82..6.14] |
  | lodash, parse + compile + run in a new context | 19.5 ms [18.0..19.7] (compile 11.7, run 7.6), 1,395 KB per context | 15.7 ms (compile 9.6, run 6.1) |
  | lodash, `JS_ReadObject` of saved bytecode + run | 8.8 ms [8.1..9.4] (load 0.42, run 8.3) | 6.3 ms (load 0.32, run 5.9) |

  **D**: a small engine with eager C init makes a full realm about as fast as JSC (45 vs 35 us)
  and 4x faster than V8's snapshot path; bytecode reuse cuts its compile cost by ~28x.

---

## 5. Measurements (median of 5 fresh processes, [min..max])

### 5.1 Make one unit and keep it (script `ctx.cjs`, 200 units, 100 for ShadowRealm)

| runtime | kind | us per unit | V8/JSC heap KB per unit |
|---|---|---|---|
| node 26.14.0 | contextified `{}` | 171.6 [163.6..185.7] | 164.6 |
| node | DONT_CONTEXTIFY | 183.8 [177.4..188.3] | 163.8 |
| node | ShadowRealm (`--experimental-shadow-realm`) | **3,348** [3,183..3,365] | **1,388** |
| bun 1.4.5 | contextified | 34.5 [30.6..36.3] | 53.3 |
| bun | DONT_CONTEXTIFY | 35.8 [32.6..38.0] | 53.2 |
| bun | ShadowRealm | 30.4 [28.9..31.8] | 70.5 |
| deno 2.6.1 | contextified | 147.1 [138.4..157.6] | 161.5 |
| QuickJS | JS_NewContext | 44.8 [42.9..49.2] | 59.3 |
| session 2, same hour | node ctx / node dont / bun ctx / bun dont / deno ctx / QuickJS | 163.5 / 161.6 / 31.9 / 31.3 / 159.0 / 42.2 | same |

- **M** node's ShadowRealm is slow because it is not from a snapshot: `ShadowRealm::New` ->
  `NewContext` = `Context::New` + `InitializeContext` (runs the per-context JS:
  primordials, domexception, messageport) + `RunBootstrapping` (`internal/bootstrap/realm`,
  `web/exposed-wildcard`, `switches/does_not_own_process_state`, `shadow_realm`)
  (`src/node_shadow_realm.cc:20-36, 77-84, 139-171`, `src/api/environment.cc:837-847, 1091-1100`).
- **M** deno 2.6.1: `new ShadowRealm()` throws "Not supported" even with
  `--v8-flags=--harmony-shadow-realm` (no host callback).
- The "-run" rows (make + run one small script) add 1 to 5 us; see `summary.tsv`.

### 5.2 Global access, ns per loop iteration (script `global.cjs`)

`rw`: top-level `var` loop (~6 global reads/writes per iteration). `read`: one read of `Math` per
iteration in a function. `write`: one global write per iteration. `local`: no global (control).

| runtime | where | rw | read | write | local |
|---|---|---|---|---|---|
| node | main | 1.00 [0.97..1.02] | 0.62 [0.59..0.63] | 0.33 [0.31..0.34] | 1.48 |
| node | contextified | **720.8** [696.2..752.3] | **56.7** [56.4..59.9] | **253.5** [247.4..257.2] | 2.03 |
| node | DONT_CONTEXTIFY | 1.00 [0.98..1.04] | 0.64 [0.63..0.67] | 0.32 [0.30..0.34] | 1.59 |
| bun | main | 0.63 [0.55..0.67] | 0.56 [0.55..0.60] | 0.23 [0.20..0.24] | 0.58 |
| bun | contextified | 0.93 [0.87..1.04] | **11.7** [11.4..12.2] | 0.81 [0.69..0.92] | 0.89 |
| bun | DONT_CONTEXTIFY | 0.67 [0.64..0.68] | **9.9** [9.5..10.2] | 0.23 [0.22..0.25] | 0.60 |
| deno | main | 0.99 [0.95..1.01] | 0.62 [0.60..0.65] | 0.31 [0.30..0.32] | 1.52 |
| deno | contextified | **673.9** [665.2..695.5] | **66.1** [65.8..68.0] | **264.9** [262.0..271.4] | 2.17 |

(N = 5e6 iterations, 5e5 for contextified; best of 3 runs in the process, then median of 5
processes. The `local` row for contextified uses the smaller N, so its warm-up share is larger.)

### 5.3 Run a small script N times (script `run.cjs`, 20,000 runs; 1,000 for runInNewContext)

| runtime | main, reused Script | ctx, reused Script | DONT_CONTEXTIFY, reused | ctx, new Script each | `vm.runInContext(src)` | `vm.runInNewContext(src, {})` |
|---|---|---|---|---|---|---|
| node | 0.436 us | 0.860 | 0.587 | 1.965 | 2.146 [1.941..2.198] | **166.4 us** [161.3..173.8] |
| bun | 0.458 | 0.472 | 0.555 | 0.802 | 0.839 [0.816..0.860] | 72.4 [69.0..73.8] |
| deno | 0.419 | 1.055 | n/a | 2.366 | 2.543 [2.393..2.674] | 153.2 [143.2..153.8] |

### 5.4 The isolation ladder (script `iso.cjs`, 20 units per process, ms)

| runtime | vm context + run | Worker to first message + terminate | spawn `<runtime> -e 0` |
|---|---|---|---|
| node | 0.140 [0.137..0.140] | 4.41 [4.39..4.59] | 21.7 [21.6..22.3] |
| bun | 0.023 [0.022..0.023] | 4.66 [4.58..4.84] | **5.08** [5.05..5.17] |
| deno | 0.126 [0.123..0.128] | 6.91 [6.81..7.12] | 17.2 [17.1..17.4] |

### 5.5 Retained heap per context with lodash loaded (script `module.cjs ... retain`, 40 contexts)

| runtime | shared compile (`reuse`) | own compile (`coldsrc`) |
|---|---|---|
| node | 431.6 KB [431.6..431.9] | 1,167.4 KB |
| bun | 746.7 KB [746.6..746.7] | 765.9 KB |
| deno | 427.1 KB | 1,148.6 KB |
| QuickJS | n/a | 1,395 KB (cold), 1,380 KB (bytecode) |

**D**: in V8 a shared compile saves ~735 KB per context (bytecode lives on the shared SFI). In JSC
it saves almost nothing (~19 KB): JSC shares the *unlinked* code but makes linked CodeBlocks per
global object (**G** for the exact cause; the numbers are M).

### 5.6 The same 544 KB module (lodash 4.17.21, CommonJS wrapper + a few calls) in 20 fresh contexts (script `module.cjs`, ms)

| mode | runtime | context | compile | run | total |
|---|---|---|---|---|---|
| `coldsrc` (new source text) | node | 0.275 | 2.420 | 4.605 | **7.367** [6.997..7.937] |
| | bun | 0.097 | 2.187 | 4.710 | 7.052 [6.553..7.502] |
| | deno | 0.266 | 2.571 | 4.705 | 7.560 [7.046..8.054] |
| `cold` (new file name, same text) | node | 0.246 | 2.110 | 4.213 | 6.556 [6.514..7.610] |
| | bun | 0.074 | **0.007** | 1.954 | **2.058** [1.961..2.137] |
| | deno | 0.236 | 2.170 | 4.264 | 6.702 |
| `samefile` (new Script, same name) | node | 0.254 | 0.008 | 3.010 | 3.268 [3.146..3.453] |
| | bun | 0.077 | 0.003 | 2.137 | 2.214 |
| | deno | 0.243 | 0.012 | 3.254 | 3.492 |
| `reuse` (one Script) | node | 0.267 | 0.001 | 3.289 | 3.565 [3.293..3.760] |
| | bun | 0.077 | 0.001 | 2.057 | 2.166 [2.004..2.338] |
| | deno | 0.260 | 0.001 | 3.313 | 3.592 |
| `cached` (cachedData, new name) | node | 0.283 | 0.327 | 3.460 | 4.115 [4.048..4.216] |
| | bun | 0.089 | 0.064 | 2.182 | 2.326 |
| | deno | 0.258 | 0.312 | 3.432 | 4.127 |
| `hdo` (importModuleDynamically fn + `--experimental-vm-modules`) | node | 0.270 | **2.283** | 4.483 | 7.426 |
| `reuse`, DONT_CONTEXTIFY | node | 0.236 | 0.000 | **2.786** | 3.036 [2.853..3.343] |
| | bun | 0.073 | 0.001 | 1.993 | 2.076 |
| `coldsrc`, DONT_CONTEXTIFY | node | 0.249 | 2.357 | 4.206 | 6.954 |
| | bun | 0.069 | 1.756 | 3.798 | 5.689 |

**D** from 5.6:
- With nothing cached, node, bun and deno cost about the same (7.1 to 7.6 ms). The engines are
  not the gap; the caches and the global hook are.
- A shared compile (or the isolate cache) cuts node from 7.4 to 3.3 ms; the run part also drops
  (4.6 -> 3.0 ms) because lazily compiled inner functions are on the shared SFIs too.
- The interceptor tax on one lodash init in node: run 3.29 ms (contextified) vs 2.79 ms
  (DONT_CONTEXTIFY), ~0.5 ms or ~15%.
- cachedData cuts the compile from 2.4 to 0.33 ms in V8, but the run stays ~3.4 ms: the
  run (module body + lazy compiles + no JIT state) is the larger part of a re-evaluation.

### 5.7 V8 deserialization alone (script `deser.sh`, `--profile-deserialization`)

Contextified: 0.146 ms [0.133..0.156]; DONT_CONTEXTIFY: 0.139 ms [0.123..0.156]; 65 KB each.

### 5.8 What Bun gives up: vm semantics (script `semantics.cjs`, one run each, results are exact)

| check | node 26.14.0 | deno 2.6.1 | bun 1.4.5 |
|---|---|---|---|
| `var g = 0; for (...10) g++` then `ctx.g` | 10 | 10 | **1** |
| `ctx.g = 100` outside, then `g` inside | 100 | 100 | **10** |
| inner `inc()` returns / then `ctx.g` | 101 / 101 | 101 / 101 | **11 / 100** |
| `implicit = 5` reaches the sandbox | 5 | 5 | 5 |
| new sandbox key seen inside | 7 | 7 | 7 |
| sandbox `Math` shadows the builtin | 3 | 3 | 3 |

**M**: in Bun, a `var` global of a contextified context and the sandbox drift apart after the
first write. **D**: this is how Bun's `rw`/`write` rows in 5.2 are ~1 ns; node pays ~250 to
720 ns per access to keep them in sync.

---

## 6. Where a test runner pays per file (D, from 1 to 5)

### 6.1 The cost model

```text
 per test file, isolated =
     make unit          vm ctx 0.14-0.27 ms | Worker 4.4 ms | process 5-22 ms
   + re-evaluate graph  sum over modules: run (shared compile) or compile+run (cold)
                        ~3.3 ms (shared) .. ~7.4 ms (cold) per lodash-size module, node
   + global tax         contextified vm only: ~57 ns per builtin read, ~250 ns per global write
   + re-warm JIT        feedback + TurboFan per context (bytecode + Sparkplug shared)
   + memory             ~0.43 MB per lodash instance per context (shared compile)
                        contexts with a SourceTextModule are never freed (node)
```

Example (D, arithmetic only): a file that loads 50 lodash-size modules re-evaluates for
~165 ms in a node vm context with shared compiles, or ~370 ms cold in a fresh process (+22 ms
spawn). The unit itself is < 1% of that in the vm case.

### 6.2 Why Bun pays less (D)

| item | node | bun | ratio |
|---|---|---|---|
| make a vm context | 172 us, 165 KB | 35 us, 53 KB | ~5x, ~3x |
| process spawn | 21.7 ms | 5.1 ms | ~4x |
| second copy of the same text, new path | miss (name in V8 key) | hit (text-only key) | ~3x on lodash total |
| builtin read in vm | 57 ns | 12 ns | ~5x |
| var write in vm | 254 ns | 0.8 ns (not synced) | ~300x |
| fresh compile + run, no cache | 7.4 ms | 7.1 ms | about the same |

**G**: the largest gap in real runs is outside the engine: Bun's runner does not re-evaluate the
module graph per file by default (R2 owns this claim).

### 6.3 Tie-in with Vitest 5.1.2 (M, files in `bench/node_modules/vitest/dist`)

- `chunks/index.C7Nn66Gy.js:1645`: the node vm environment calls `vm.createContext()` (no
  argument, so **contextified**), then defines node globals as getters on the context global.
  **D**: every global name in test code pays the 5.2 interceptor tax.
- `chunks/vm.DNr3Eju_.js:262-287`: CommonJS modules become `new vm.Script(Module.wrap(code),
  { filename, cachedData, importModuleDynamically: activeImportModuleDynamically })`, kept in a
  per-worker `cjsScriptCache` and reused by every context. **D**: the `hdo` cache miss (1.4) hits
  only the first compile per worker; later files get the `reuse` row of 5.6.
- `chunks/vm.DNr3Eju_.js:678-707`: ESM uses `vm.SourceTextModule` with its own cachedData.
  **D**: with 1.5, every vm context that loads ESM stays in memory.
- `chunks/vm.DNr3Eju_.js:149-156` (comment): "Node never collects a vm context in which multiple
  scripts installed closures, and `vm.SourceTextModule`s are pinned ... until it hits
  `vmMemoryLimit` and gets recycled". **M** (1.5): the SourceTextModule part reproduces in node
  26.14.0; the "multiple scripts installed closures" part does **not** reproduce with
  `vm.Script` in my test (0 of 50 alive, also with a CJS wrapper that captures an outer
  `require`).

---

## 7. What would make isolation cheap in ep9 (D unless marked)

ep9 facts (M, `git show 2e4332f8`, branch m2m16/rt-vm):
- `crates/ep9_rt/src/node/vm.rs:1-2`: a vm context is a realm of the isolate (`Cx::create_realm`).
- `crates/ep9_rt/src/node/lib/vm.js:43-53`: no interceptors. Own keys of the sandbox become
  forwarder accessors on the global G; other names go through a Proxy that is G's prototype;
  `var`/`function`/`defineProperty` are copied G -> S on each exit and S -> G on each entry.
- `vm.rs:37`: `Runtime::units` only grows; each run of one `vm.Script` adds a unit.
- `vm.js:69`: no cached data (`createCachedData` gives an empty array).

Features, in order of the cost they remove:

1. **Do not re-evaluate the graph** (biggest item, 6.1). Options: (a) a post-evaluation realm
   snapshot or copy-on-write realm clone, so each test file starts from "setup done" (**G**:
   feasibility in ep9's heap not checked); (b) share frozen module instances across realms
   (Hardened-JS style) for modules marked pure (**G**).
2. **A text-keyed, per-isolate code cache** (JSC style, 3): key on source text + flags, not file
   name and not per-script host data. Keep per-script host data (import() policy) outside the
   cache key. This is what makes Bun's `cold` row 2.1 ms vs 6.6 ms.
3. **Share bytecode and baseline code across realms; keep only feedback per realm.** Measured V8
   behavior (1.4). Bonus over V8: allow a realm to start from another realm's feedback for the
   same code (**G**: the safety rules for shape checks across realms need design).
4. **Cheap realm creation**: lazy intrinsics (JSC: 35 us, 53 KB) or a realm snapshot (V8: 140 us,
   164 KB). Target from the references: <= 50 us and <= 60 KB per realm (QuickJS eager: 45 us,
   59 KB). A ShadowRealm on the same path would then cost the same (Bun 30 us vs node 3.3 ms).
5. **Keep global access at main-context speed in a vm context.** ep9's design already avoids
   interceptors (builtins are own properties of G). **G**: the entry/exit copy is O(keys of the
   sandbox + vars) per run; with Vitest's ~100+ getters on the context global, measure
   `runInContext` cost per entry. Do not copy Bun's shortcut (5.8): node semantics need the sync.
6. **Collectable realms**: a realm and its module records must be freed when the sandbox dies (node
   pins contexts with SourceTextModule, 1.5). Fix `Runtime::units` growth (route RT-UNIT-FREE)
   before vm pools run thousands of files.
7. **cachedData / an on-disk code cache** for process- or worker-per-file pools: V8 cuts compile
   2.4 -> 0.33 ms; QuickJS bytecode cuts 11.7 -> 0.42 ms.
8. **Cheap process start** matters if the default pool stays process-per-file: bun 5.1 ms vs node
   21.7 ms for `-e 0`.

---

## 8. Open items

- Root cause of node's SourceTextModule context pin (1.5): not found in `module_wrap.cc`.
- Why Bun's vm context heap with a shared compile (747 KB) is larger than V8's (432 KB): G
  (linked CodeBlocks per global object); not checked in JSC source.
- Bun's `cold` hit relies on JSC's 16 MB / 2,000-entry code cache working set; not measured with a
  large graph.
- ep9 realm creation cost and the cost of the vm.js entry/exit sync were not measured (Mac rule:
  no ep9 build here).

## 9. Scripts (`B/engines/`)

| file | what |
|---|---|
| `lib.cjs` | shared helpers (gc, memory, median, runtime name) |
| `drive.mjs` | `node drive.mjs <ctx|global|run|module|heap|iso> 5`: 5 fresh processes per config |
| `ctx.cjs` | 5.1 make and keep N units |
| `global.cjs` | 5.2 global access |
| `run.cjs` | 5.3 small script N times |
| `iso.cjs` | 5.4 ctx / Worker / process ladder |
| `module.cjs` | 5.5, 5.6 lodash in N fresh contexts (`coldsrc cold samefile reuse cached hdo`) |
| `deser.sh` | 5.7 V8 deserialization timer |
| `semantics.cjs` | 5.8 sandbox sync checks |
| `leak.cjs` | 1.5 context collection (`fresh shared wrap imd stm`) |
| `tierup.cjs` | 1.4 JIT state across contexts (`node --allow-natives-syntax`) |
| `cfn.cjs` | 1.4 compileFunction cache hit |
| `probe.cjs` | feature probe (DONT_CONTEXTIFY, ShadowRealm, cachedData) |
| `qjs/qjs_ctx_bench.c` | 4 QuickJS (build line below) |
| `results/` | `raw.jsonl` + `summary.tsv` (driver, both sessions), `leak.jsonl`, `tierup.jsonl`, `semantics.jsonl`, `cfn.jsonl`, `deser.txt`, `quickjs.jsonl` |

QuickJS build (M, 6.4 s): `cc -O2 -fwrapv -D_GNU_SOURCE -DCONFIG_VERSION=\"2026-06-04\"
-I$Q -o qjs_ctx_bench qjs_ctx_bench.c $Q/quickjs.c $Q/dtoa.c $Q/libregexp.c $Q/libunicode.c
$Q/cutils.c -lm` with `Q=E/quickjs`.
