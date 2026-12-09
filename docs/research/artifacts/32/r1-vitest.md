# R1 Vitest: where per-file isolation costs time

Date: 2026-12-06. Marks: M = measured or read now (command, file:line or URL), D = derived, G = guess.

Versions (M):
- Vitest v5.1.2 (npm `latest`, `npm info vitest dist-tags` 2026-12-06). Clone: E/vitest, `git clone --depth 1 --branch v5.1.2`, commit a718e12109d7b98bac10c9f376dfeb6fe1ec309f.
- Vite 8.4.1 (installed as Vitest dep), node v26.14.0 (arm64), Apple M5 Max, 18 cores, 128 GiB.
- All source cites below are `packages/vitest/src/...` at v5.1.2 unless a path says `docs/`.

## 0. Picture

```
main process (one per run)                       worker (one per test file when isolate: true)
+------------------------------+                 +------------------------------------------------+
| Vite dev server + module     |  birpc (IPC or  | 1 spawn: fork() or new Worker()      <- startup |
| graph + transform results    |  MessagePort)   | 2 Node bootstrap + Vitest worker bundle         |
| fsModuleCache on disk        |<--------------->| 3 'start': env setup (node/happy-dom/jsdom)     |
| warm externals verdicts      |                 | 4 'run': runner, snapshot env, coverage <- prep |
| Pool (no tinypool)           |                 | 5 setupFiles                            <- setup|
+------------------------------+                 | 6 import test file graph                <- import
                                                 |   inline (src/*.ts): vm.runInThisContext        |
                                                 |   external (node_modules): native import()      |
                                                 | 7 tests (cold JIT)                      <- tests|
                                                 | 8 'stop': teardown, flush compile cache, exit   |
                                                 +------------------------------------------------+
isolate: false  -> steps 1-3 once per worker; step 6 only for the test file itself (deps stay evaluated)
vmThreads/vmForks -> steps 1-2 once per worker; steps 3-7 per file in a NEW vm context
                     (compiled code shared through worker-level caches, module instances not shared)
```

## 1. Source map (v5.1.2)

### 1.1 Pools and scheduling
- M Default pool is `forks`: `node/config/resolveConfig.ts:280` (`resolved.pool ??= 'forks'`); docs `docs/config/pool.md:27`.
- M Vitest 4+ has its own pool, no tinypool: `node/pools/pool.ts:32-312` (class `Pool`); `tinypool` absent from `packages/vitest/package.json` (grep). Rewrite PR: https://github.com/vitest-dev/vitest/pull/8705 (author AriPerkkio, merged 2025-10-21 by sheremet-va). Stated goals: isolate per task not per pool, "no idle workers", one resource limit for threads and forks together.
- M One task per test file: `node/pool.ts:140-163` builds a `PoolTask` per spec group; `groupSpecs` (`node/pool.ts:311-440`) puts one file per task except (a) typecheck and (b) `isolate: false` + `maxWorkers: 1` (all files in one run request, `node/pool.ts:397-417`). vm pools are excluded from (b) "because their isolation is a fresh VM context per run request" (`node/pool.ts:397-401`).
- M Worker kinds: `node/pools/pool.ts:267-282` (forks, vmForks, threads, vmThreads, typescript, custom).
  - threads: `new Worker(entrypoint, {env, execArgv, stdout, stderr})` `node/pools/workers/threadsWorker.ts:41-48`; stop = `thread.terminate()` `:59-75`.
  - forks: `child_process.fork(..., {serialization: 'advanced'})` `node/pools/workers/forksWorker.ts:63-69`; stop = SIGTERM, then SIGKILL after 500 ms (`:10`, `:88-108`). `cacheFs = true` (`:18`).
  - vmThreads / vmForks: same as threads / forks plus `--experimental-vm-modules` and `canReuse() { return true }` (`node/pools/workers/vmThreadsWorker.ts:12-20`, `vmForksWorker.ts:12-20`).
- M Worker start counters: `node/pools/poolRunner.ts:177-260`. `startupTime` = spawn + worker bundle load + `'start'` handling (env setup) (`:195-250`, comment `:246-247`).

### 1.2 The `isolate` option
- M Default `isolate: true` (`defaults.ts:94`), CLI `--no-isolate` (`docs/config/isolate.md:10`).
- M vm pools force `isolate = false` in config (`node/config/resolveConfig.ts:715-721`); docs: "This option has no effect on `vmThreads` and `vmForks` pools" (`docs/config/isolate.md:12`).
- M Worker reuse rule: after a task, the runner is kept only if `!task.isolate`, the runner started, memory limit not reached, and the next queued task is also `isolate: false` and "equal" (`node/pools/pool.ts:166-175`). Equal = same worker kind + same project + same environment name/options (`node/pools/pool.ts:340-360`); vm workers skip the env check via `canReuse` (`:349-352`).
- M With `isolate: true` every task gets `new PoolRunner(...)` (`node/pools/pool.ts:258-282`) and the runner is stopped after the file (`:177-199`).

### 1.3 Created and thrown away per file (threads / forks, isolate: true)
1. M OS process or thread (1.1 above).
2. M Node bootstrap + Vitest worker entry `dist/workers/{threads,forks}.js` -> `runtime/workers/init.ts` -> `runtime/workers/base.ts` (`runtime/workers/threads.ts:1-4`, `forks.ts:1-4`).
3. M `'start'` message: tracing init, birpc RPC, `setupBaseEnvironment` (`runtime/workers/init.ts:103-145`). Env load + `environment.setup(globalThis)` (`runtime/workers/base.ts:88-145`); env time is kept in a module variable `_environmentTime` (`:135`).
4. M `'run'` message -> `execute()` builds a new `WorkerGlobalState` (`runtime/worker.ts:41-68`). Base worker swaps in a per-worker module cache `evaluatedModules` (`runtime/workers/base.ts:23`, `:157`) and starts the module runner once per worker (`:26-71`, `:192-198`).
5. M "prepare": `resolveTestRunner`, `setupGlobalEnv`, coverage start, snapshot env, run in parallel (`runtime/runBaseTests.ts:33-47`); `prepare` duration ends at `:54`.
6. M setupFiles run before every file, also in reused workers (`runtime/runner/collect.ts:61-66`; comment `runtime/moduleRunner/startVitestModuleRunner.ts:100-101`).
7. M Import of the test file graph:
   - inline modules (Vite-transformed, e.g. `src/*.ts`): code is wrapped as `'use strict';async (...)=>{{ ... }}` (`runtime/moduleRunner/moduleEvaluator.ts:393-394`) and run with `vm.runInThisContext(wrappedCode)` (`:421-429`). No cross-worker code cache for these.
   - externals (node_modules): native `import(file)` (`runtime/moduleRunner/moduleEvaluator.ts:155`), so Node's ESM loader + V8 compile in the fresh isolate. Only `NODE_COMPILE_CACHE` can keep their bytecode across workers (docs `docs/guide/improving-performance.md:148-158`; flush on stop `runtime/workers/init.ts:274-285`).
   - transform results: fetched from the main process; a fresh worker gets one "warm modules" snapshot in one round-trip (`runtime/moduleRunner/startVitestModuleRunner.ts:78-98`, `:219-224`; server side `node/pools/rpc.ts:96-160`).
8. M Per-file reset inside a worker: `vi.resetConfig()`, `vi.restoreAllMocks()`, `mocker.reset()` (`runtime/runBaseTests.ts:104-108`); full module reset only if `config.isolate` (`:65-68`, `runtime/utils.ts:46-67`).
9. M `'stop'`: env teardown, `Module.flushCompileCache()`, flush stdio, then terminate/kill (`runtime/workers/init.ts:271-313`).
- M With `isolate: false`: worker, env and module cache live on; only the test file's own module nodes are invalidated before each file (`runtime/workers/base.ts:184-190`).

### 1.4 vm pools and node:vm
- M Worker setup: `v8.setFlagsFromString('--no-compilation-cache')` (`runtime/workers/vm.ts:197-210`). Comment: V8's isolate compilation cache "keeps evaluated `vm.SourceTextModule`s ... alive until a memory-pressure GC".
- M Worker-level caches kept across files: `FileMap` (source text), `packageCache`, `CodeCache` (V8 code cache buffers), `resolveCache`, `moduleInfoCache` (`runtime/workers/vm.ts:29-33`); compiled CJS `vm.Script` per filename (`runtime/vm/commonjs-executor.ts:45-48`, `:137-177`); compiled inline-module `vm.Script` per `env:id` (`runtime/moduleRunner/moduleEvaluator.ts:30-51`, run per context at `:422-428`).
- M Per file (per run request) in `runVmTests` (`runtime/workers/vm.ts:35-195`):
  - `loadEnvironment` + `environment.setupVM()` (`:42-85`). Node env: `vm.createContext()` with no argument (contextified global), then copies every host global as a lazy getter, and sets host `Buffer`, `ArrayBuffer`, `Uint8Array` (`integrations/env/node.ts:34-107`). happy-dom: `new Window(...)` per file, happy-dom package imported once per worker (`integrations/env/happy-dom.ts:19-45`).
  - host `process`, `setImmediate`, `clearImmediate` are put into the context (`runtime/workers/vm.ts:103-110`).
  - new `ExternalModulesExecutor` (`:124-133`) -> new `EsmExecutor` (module cache per context, `runtime/vm/esm-executor.ts:97-111`) + `CommonjsExecutor` (own `require` cache, own `Module` class, `runtime/vm/commonjs-executor.ts:50-200`).
  - new Vite module runner (`runtime/workers/vm.ts:144-151`) and Vitest's own runtime `dist/workers/runVmTests.js` is imported INSIDE the context for every file (`:179`) -> Vitest index, expect/chai, runner are evaluated again per file.
  - prewarm of the module graph on the server while env is set up (`:53-63`).
  - teardown: env teardown, `moduleRunner.close()`, strip globals the file added, clear `document.body/head` (`:185-194`, `runtime/vm/utils.ts:124-167`).
- M ESM externals: `new vm.SourceTextModule(code, {identifier, context, importModuleDynamically, initializeImportMeta, cachedData})`, `createCachedData()` stored before evaluation (`runtime/vm/esm-executor.ts:182-217`); `link()` serialized through one queue (`:128-148`). Callbacks are static functions that look up the executor from `module.context` (`:67-95`) so the compiled module does not pin the file's world.
- M CJS externals: `Module.wrap(code)` -> `new vm.Script(..., {cachedData, importModuleDynamically: activeImportModuleDynamically})` once per worker, `script.runInContext(context)` per file (`runtime/vm/commonjs-executor.ts:137-177`). Exposed to ESM as `vm.SyntheticModule` (`:416-442`).
- M Node builtins come from the HOST realm, wrapped as `SyntheticModule` (`runtime/vm/commonjs-executor.ts:380-398`, `:500-521`) -> the cross-realm `instanceof` / prototype issues in `docs/config/pool.md:54-80`.
- M require(esm) inside vm uses `linkRequests` / `instantiate` / sync `evaluate` when `SourceTextModule.prototype.hasAsyncGraph` exists (Node 24.9+) (`runtime/vm/utils.ts:52-60`, `runtime/vm/esm-executor.ts:219-340`). Node docs: `linkRequests`/`instantiate` added v24.8.0/v22.21.0, `hasAsyncGraph` v24.9.0, SourceTextModule is "Stability: 1 - Experimental" behind `--experimental-vm-modules` (https://nodejs.org/api/vm.html).
- M `vm.compileFunction` is not used by the vm pool path (grep in `runtime/vm/` and `runtime/moduleRunner/` finds only `vm.Script`, `SourceTextModule`, `SyntheticModule`, `runInContext`, `runInThisContext`).
- M Worker recycling: `vmMemoryLimit`, default = system memory / maxWorkers (`node/pool.ts:287-309`, `docs/config/vmmemorylimit.md:9-21`); worker reports `heapUsed` after each file (`runtime/workers/init.ts:193-198`), pool checks it (`node/pools/pool.ts:102-106`).

### 1.5 Shared between files (all pools)
- M One Vite server per project in the main process; transform results live on its module graph; `fsModuleCache` (on by default per `docs/guide/improving-performance.md:136`) persists them on disk.
- M forks pool writes each transform result to a tmp file and workers read it directly (`node/environments/transformService.ts:176-199`, `cacheFs` flag `node/pools/workers/forksWorker.ts:18`, `node/pools/poolRunner.ts:109-113`).
- M Externalize verdicts shared with fresh workers (`node/pools/rpc.ts:22-33`, `:72-81`).
- D Not shared across workers in threads/forks: V8 isolate, compiled bytecode of inline modules, module instances, JIT feedback. With `NODE_COMPILE_CACHE`, bytecode of externals and of Vitest's own dist can be shared through disk.

### 1.6 How Vitest reports the phases
- M Duration line phases (`node/reporters/durationBreakdown.ts:23-55`): transform = `setupFetchDuration + collectFetchDuration`; setup; import = `collectDuration - collectFetchDuration`; tests; environment = `environmentLoad`; worker = `prepareDuration`.
- M Worker spawn time is NOT a per-file field; it is only in internal `state.startupTime` / `state.workersSpawned` (`node/state.ts:32-34`, set at `node/pools/poolRunner.ts:246-250`), used by the new "Isolate" hint (`node/reporters/base.ts:1018-1125`).
- D Reporting quirk: with `isolate: false` in threads/forks, every file in a reused worker reports the worker's one-time env setup time again (`runtime/workers/base.ts:155` sets `durations.environment = _environmentTime` on every run; `runtime/runners/index.ts:96-105` copies it to each file). Measured: happy-dom, forks, no-isolate shows env sum 8524 ms for 4 env setups (~85 ms each) (row hd-forks-noiso in 3.2). So the `environment` % is too high for `isolate: false`.

## 2. Issues, PRs, docs, maintainer statements

- M Docs "Improving Performance" (v5.1.2, `docs/guide/improving-performance.md`, live: https://vitest.dev/guide/improving-performance):
  - isolation "greatly increases test times" (`:34`); `worker` phase = "preparing the test runner in each worker. Isolation pays this cost for every test file" (`:19`); `import`: "isolation re-evaluates that shared graph for every file" (`:17`).
  - "`jsdom` costs roughly 200-500ms per import and `happy-dom` roughly 90-200ms" (`:107`); table of forks/threads vs vmThreads vs isolate:false (`:111-115`); "Prefer `isolate: false` with `threads` if the tests tolerate shared state: it is the fastest option" (`:128`).
- M Docs "pool" (`docs/config/pool.md:40-89`, live https://vitest.dev/config/pool): vm pools "leak memory" (links https://github.com/nodejs/node/issues/33439), "There is no API in Node.js that clears that cache" for ESM, "Accessing globals takes longer" (links https://github.com/nodejs/node/issues/31658), "Vitest team cannot fix any of the issues on our side". vmThreads recycle runs "a full garbage collection over everything the worker accumulated"; prefer vmForks for suites that recycle.
- M Docs "Profiling Test Performance" (`docs/guide/profiling-test-performance.md:1-22`, live https://vitest.dev/guide/profiling-test-performance): defines transform/setup/import/tests/environment; `experimental.importDurations` prints per-module self/total time (`:123-158`).
- M Vitest 5 tools: `experimental.diagnostics` hints incl. `isolate` (since 5.0.0, `docs/config/experimental.md:541-596`); `vitest doctor` runs the suite under candidate configs and checks `isolate: false` with a shuffled order (`docs/guide/cli.md:130-168`). Example in docs: forks+isolate 4.08s, threads 3.64s, vmThreads 1.33s, isolate:false 1.28s (`docs/guide/cli.md:137-146`, no machine given).
- M Origin of vm pool: PR https://github.com/vitest-dev/vitest/pull/3203 (sheremet-va, merged 2023-08-01, Vitest 0.34): "`vm` has a notable memory leak problem", "Vm is not very good with ESM", "Jest globals differ from Node globals".
- M Issue https://github.com/vitest-dev/vitest/issues/579 "Vitest runs tests 3x slower than Jest with threads: true" (2022-01-19, closed 2024-02-15). Maintainers: sheremet-va 2022-07-15 "I don't think we can do it without getting the same problems Jest has, because VM has terrible support for ESM"; sheremet-va 2023-08-02 "The fastest way to run tests is still using only `--threads --isolate=false`". User numbers: Vitest 90.7 s vs `--isolate=false` 17.1 s (2022-06-14); a 2023-08-02 benchmark (Vitest 0.34.1) put default Vitest 11.5x slower than Bun and `isolate=false` 1.37x slower than Bun.
- M vm leak root causes, PR https://github.com/vitest-dev/vitest/pull/10854 (sheremet-va, merged 2026-08-07, in v5.0.0 release notes): module runners never closed (Vite `prepareStackTrace` cache kept `evaluatedModules`), non-configurable globals, `onCancel` closures, per-file cleanup hook closures, `initializeImportMeta`/`importModuleDynamically` closures kept in Node's callback registry, V8 compilation cache pinning SourceTextModules. Numbers (zammad, 638 files, jsdom, 10 cores): 40-55 MB leaked per finished file before; vmThreads 487 s -> 235 s; cumulative import 1547 s -> 587 s; 19 recycles per run before.
- M vmThreads recycle cost, PR https://github.com/vitest-dev/vitest/pull/10855 (merged 2026-08-04): "5-6 workers blocked in `Isolate::Deinit` -> `MarkCompact` for 15+ seconds each"; "the process-shared V8 background threads were saturated with marking work"; zammad: vmForks 130 s vs vmThreads 235 s.
- M v5.0.0 release notes (https://github.com/vitest-dev/vitest/releases/tag/v5.0.0): "Reuse compiled code across vm pool contexts and prewarm the module graph" (#10744), "Serve warm modules to workers in one round-trip, enable the node compile cache" (#10708), "Make the Node compile cache opt-in, persist worker caches on teardown" (#10742), "Keep per-file isolation in vm pools when maxWorkers is 1" (#10743). v5.1.0 (https://github.com/vitest-dev/vitest/releases/tag/v5.1.0): "Cache setup/mock resolves in reused workers" (#11760), "Don't refetch warm modules in reused runners" (#11761).
- M Node side: https://github.com/nodejs/node/issues/33439 (SourceTextModule leak, devsnek 2020-05-16: "modules can't really be individually collected, the entire context they're in has to be collected"; closed 2023-10-05 as fixed by nodejs/node#48510). https://github.com/nodejs/node/issues/31658 (slow global access in vm, devsnek: "V8's global proxy design forces the embedder to indirect through c++ for every lookup"; closed not planned 2026-08-09). https://github.com/nodejs/node/pull/62459 (make `vm.createContext()` with no argument use DONT_CONTEXTIFY) was closed unmerged 2026-08-27 -> Node 26 still contextifies by default (D).
- M Other user report: https://github.com/vitest-dev/vitest/issues/5668 (2024, ~1,100 React files, open): sheremet-va only replied "Try using `--pool=vmThreads`".

## 3. Measurements on the Mac

### 3.1 Setup (M)
- Project: B. Generator `gen.mjs`: 100 test files x 5 tests (500 tests); each test file imports `src/index.ts` (barrel of 20 local TS modules, ~84 lines each, each importing zod, date-fns, semver, yaml and the previous module) plus zod 4.6.7, date-fns 4.4.0 (barrel, 304 ESM modules, counted by `micro-vm.mjs`), semver 7.8.6 (CJS), yaml 2.9.1. happy-dom 21.0.4 for env rows.
- Command per run: `node node_modules/vitest/vitest.mjs run --maxWorkers=4 --reporter=./phase-reporter.mjs <pool flags>` under `/usr/bin/time -l`, CI=1. Harness `bench.mjs`; 1 warm-up (dropped) + 5 runs, sequential. `fsModuleCache` default (on), so transforms were warm after the warm-up.
- `phase-reporter.mjs` sums the per-file fields of `TestModule.task` and reads `vitest.state.startupTime` / `workersSpawned`.
- Load (other agents on the Mac): load average 5.7 -> 7.3 during 3.2 rows 1-6, up to 10.7 for rows 7-14, 7.7 -> 11.3 for the A/B in 3.4, 9.6 -> 40 during micro runs. Max 4 workers on 18 cores.

### 3.2 Results (median of 5, ms unless noted)
wall = external wall time of the whole `vitest run` (incl. Vite start, ~115-120 ms fixed: wall minus in-process time). cpu = user+sys of the process tree. Per-file columns = sum over files / 100 (worker time, not wall). startup/worker = `startupTime / workersSpawned` (spawn + bundle + env).

| config | wall med | wall min-max | cpu s | maxRSS MB | workers | startup/worker | env/file | prepare/file | import/file | transform/file | tests/file |
|---|---|---|---|---|---|---|---|---|---|---|---|
| forks-iso | 3029 | 3017-3136 | 15.91 | 142 | 100 | 44.8 | 0.05 | 1.43 | 58.4 | 1.06 | 6.89 |
| forks-noiso | 297 | 296-302 | 1.05 | 138 | 4 | 44.4 | 0.05 | 0.09 | 2.9 | 0.78 | 0.77 |
| threads-iso | 2542 | 2522-2700 | 13.23 | 322 | 100 | 25.8 | 0.06 | 1.42 | 58.8 | 0.93 | 6.61 |
| threads-noiso | 274 | 270-283 | 0.89 | 298 | 4 | 26.0 | 0.06 | 0.08 | 2.9 | 0.71 | 0.73 |
| vmThreads | 906 | 892-979 | 4.34 | 1132 | 4 | 17.2 | 1.15 | 6.10 | 15.8 | 0.84 | 3.56 |
| vmForks | 996 | 982-1044 | 5.02 | 323 | 4 | 40.3 | 1.31 | 6.93 | 16.8 | 1.08 | 3.72 |
| forks-iso + NODE_COMPILE_CACHE | 3238 | 3036-3504 | 16.98 | 144 | 100 | 41.8 | 0.06 | 1.53 | 68.6 | 1.19 | 7.37 |
| threads-iso + NODE_COMPILE_CACHE | 2758 | 2641-3097 | 14.35 | 335 | 100 | 22.2 | 0.06 | 1.57 | 71.1 | 1.10 | 7.22 |
| happy-dom forks-iso | 5331 | 4940-5690 | 27.00 | 143 | 100 | 132.3 | 83.97 | 1.49 | 62.3 | 2.71 | 6.90 |
| happy-dom forks-noiso | 412 | 405-429 | 1.57 | 138 | 4 | 131.7 | (85.24, quirk 1.6) | 0.10 | 3.3 | 0.87 | 0.87 |
| happy-dom threads-iso | 4924 | 4626-5338 | 24.03 | 422 | 100 | 113.2 | 85.51 | 1.74 | 64.6 | 1.96 | 6.46 |
| happy-dom threads-noiso | 477 | 454-490 | 1.74 | 404 | 4 | 140.2 | (107.04, quirk 1.6) | 0.12 | 4.0 | 1.00 | 1.09 |
| happy-dom vmThreads | 1298 | 1266-1387 | 5.96 | 1059 | 4 | 21.5 | 5.88 | 8.40 | 19.7 | 0.49 | 4.44 |
| happy-dom vmForks | 1444 | 1267-1476 | 6.68 | 303 | 4 | 48.2 | 6.56 | 9.42 | 21.4 | 0.56 | 4.64 |

Raw: `bench/res-node*.jsonl`, `bench/res-extra*.jsonl`, `bench/summary.json`; summary command `node summarize.mjs res-node res-extra`.

### 3.3 Where the per-file time goes (D, from 3.2)
```
worker time per file (ms)       startup  prepare  import  tests  other   total
forks   isolate                   44.8     1.4     58.4    6.9    1.1   ~112.6
forks   no-isolate                 1.8     0.1      2.9    0.8    0.8     ~6.4
threads isolate                   25.8     1.4     58.8    6.6    1.0    ~93.6
threads no-isolate                 1.0     0.1      2.9    0.7    0.8     ~5.5
vmThreads                          0.7     6.1     15.8    3.6    2.0    ~28.1   (env 1.15 inside other)
```
- D Isolation overhead per file: forks ~106 ms = startup 40% + import 52% + cold tests 6% + prepare 1%; threads ~88 ms = startup 28% + import 63% + cold tests 7%.
- D Wall ratio isolate on/off: forks 10.2x (3029/297), threads 9.3x (2542/274), happy-dom forks 12.9x, happy-dom threads 10.3x. CPU ratio forks 15x (15.91/1.05 s).
- D Check: per-file sum x 100 / 4 workers = forks 2.82 s, threads 2.34 s, vmThreads 0.70 s; in-process times measured 2.91 s, 2.42 s, 0.77 s.
- D The "import" cost under isolation is mostly externals in a cold isolate. One-file run with `--experimental.importDurations.print` (threads, M): date-fns/index.js 28 ms, zod 16 ms, yaml 8 ms, semver 5 ms self time, src/index.ts + m0.ts ~18 ms (command: `vitest run test/t005.test.ts --pool=threads --experimental.importDurations.print --experimental.importDurations.limit=15`).
- D "tests" is 9x slower in a fresh worker (6.9 vs 0.77 ms/file): same test code, cold bytecode/ICs/JIT. vm pools sit between (3.6 ms): shared compiled code, but new closures/feedback per context and contextified global lookups (3.5).
- D vm pools pay "prepare" 6-7 ms/file because Vitest's own runtime (runVmTests.js, expect, chai, runner) is evaluated again inside each new context (`runtime/workers/vm.ts:179`).
- M Vitest's own Isolate hint (default reporter, forks, first trial run, load ~6): "100 workers spawned · ~46ms startup each", "at least ~1.09s faster with isolate: false". D: measured saving was 2.73 s (3029-297); the hint is a lower bound unless `experimental.importDurations` is on. With `--experimental.importDurations.limit=10` it printed "~6.36s faster" (forks) / "~4.30s faster" (threads), but those two runs were single runs at load ~47 (M, not used for numbers).

### 3.4 NODE_COMPILE_CACHE (M, D)
- M Interleaved A/B, 6 rounds of [forks-iso, forks-iso+ncc, threads-iso, threads-iso+ncc] (load 7.7 -> 11.3): wall med forks 3713 vs 3575 (+ncc), threads 2922 vs 3080; startup/worker forks 53.7 -> 46.3 ms, threads 29.4 -> 24.5 ms; import/file forks 73.4 -> 77.1, threads 68.0 -> 79.5; sys time up (forks 3.67 -> 5.28 s).
- D On this suite the compile cache cuts worker bootstrap by ~5-7 ms but does not cut wall time; the import of the externals does not get faster. G: V8 code cache made after a run holds many eagerly compiled functions, so deserialize cost per fresh isolate eats the gain; not verified.

### 3.5 Engine-level floor costs on this Mac (M, node 26.14.0; scripts `bench/micro*.mjs`; n=15 unless noted; load 9-40, so read the medians, not min/max)
| unit | median ms | min-max |
|---|---|---|
| `spawnSync(node -e 0)` until exit | 22.93 | 22.22-24.92 |
| `fork()` (advanced IPC) to first reply | 31.07 | 29.39-33.22 |
| `new Worker(eval)` to first message | 4.38 | 4.04-5.74 |
| `worker.terminate()` (tiny heap) | 0.25 | 0.22-0.45 |
| `vm.createContext()` + run `1` (n=60) | 0.13 | 0.11-0.33 |
| fresh process: first `import` of zod+date-fns+yaml+semver, in-process time (n=9) | 51.39 | 50.26-59.98 |
| fresh process: first `import('date-fns')` (304 modules), n=7 | 30.57 | 24.92-35.45 |
| date-fns graph into a NEW vm context in a warm process, from source | 7.42 | 6.58-11.56 |
| same, with `SourceTextModule` `cachedData` | 5.09 | 4.76-8.50 |
| same process, `import('date-fns')` again (module map hit) | 0.044 | single |
| loop of 2e6 global lookups (`Math`, `globalThis.foo`): main realm (n=9) | 29.01 | 9.97-51.48 |
| same in `vm.createContext()` (contextified) | 1822.32 | 1700.73-2074.53 |
| same in `vm.createContext(vm.constants.DONT_CONTEXTIFY)` | 31.16 | 9.49-57.50 |

- D Vitest forks startup (44.8 ms) = ~31 ms process + IPC floor + ~14 ms Vitest worker bundle/RPC/env. threads startup (25.8 ms) = ~4.4 ms Worker floor + ~21 ms Node worker bootstrap of the Vitest bundle + env.
- D Re-running a 304-module ESM graph costs ~30 ms in a cold isolate, ~5-7 ms in a new realm of a warm isolate (compiled code reused), ~0.04 ms when the module instance is shared. Isolation by realm keeps most of the gain of sharing compiled code; isolation by isolate/process loses it.
- D Contextified vm globals: ~60x slower global lookups in this loop on Node 26.14 (1822/29). Vitest's node env uses `vm.createContext()` with no argument (`integrations/env/node.ts:38`), so test code in vm pools pays this on every free global lookup that is not cached by V8. DONT_CONTEXTIFY removes it but changes semantics (no sandbox object; nodejs/node#62459 discussion).

### 3.6 vm pool memory (M)
- `--logHeapUsage` per file, 4 workers x 25 files (reporter `bench/heap-reporter.mjs`): vmThreads heap grows ~8 MB per file (e.g. 24, 31, 40, 49, ... 152 MB), then drops to 44-55 MB at a major GC and grows again. threads (isolate) stays at 20 MB per fresh worker.
- maxRSS: vmThreads 1132 MB (4 workers in one process), vmForks 323 MB (largest single process), threads-iso 322 MB, forks 142 MB.
- D In v5.1.2 the per-file world is collected at major GC (no hard leak in this suite), but each file adds ~8 MB until GC runs. Default `vmMemoryLimit` here = 128 GiB / 4 = 32 GiB, so no recycle happened (workersSpawned = 4).
- M Forced recycling, `--vmMemoryLimit=150MB`, 6 runs each, load ~12-13: 8 workers spawned (4 recycles); in-process time vmThreads med 1208 ms (1001-1253, runs 1-5), vmForks med 1052 ms (1038-1149); import sum up from ~1578 ms to ~2000-2670 ms. D: each recycle drops the worker-level code caches, so files after a recycle pay cold import again. Load was higher than for the 3.2 rows (766 / 858 ms in-process), so the delta is not exact.

## 4. Bun cross-reference (only what Vitest-side sources say; full Bun study is R2)
- M https://github.com/oven-sh/bun/issues/31316 (opened 2026-05-24): Bun 1.3.14, 100 files sharing a 50-module graph: `bun test` 73 ms (1 graph eval) vs `bun test --parallel` (-> `--isolate`) 817 ms (100 evals, 11x); "~8.7 s of a ~10.6 s run is re-evaluating shared modules" in a real suite. Gap list says `mock.module()` registry is process-global and not reset between files in the default mode.
- D So Bun's default speed comes from the same thing as Vitest `isolate: false`: one module registry for all files. When Bun isolates per file, it also pays graph re-evaluation per file. What Bun's default gives up: module state, mocks and globals leak between files (same trade as Vitest `isolate: false`).
- M 2023 data point in vitest#579: default Vitest 11.5x slower than Bun, Vitest `isolate=false` 1.37x slower (Vitest 0.34.1, user benchmark).

## 5. What this means for ep9 (D unless marked)
1. Per-file isolation cost in Vitest is not the JS run itself: it is (a) a new isolate + Node bootstrap + Vitest bundle per file, (b) a cold re-compile and re-evaluate of the whole dependency graph, (c) cold JIT for the test body. Measured split for threads: 28% / 63% / 7%.
2. Realm-level isolation (node:vm) removes (a) and most of the compile part of (b): vmThreads is 2.8x faster than threads-iso here. What is left: per-realm module instantiation + evaluation (~5-7 ms for 304 modules), Vitest runtime re-evaluation per realm (6 ms/file), slow contextified global lookups, and memory that waits for a major GC.
3. Engine features that would make realm isolation cheap (ep9's node:vm maps contexts to realms):
   - compiled code (bytecode / function templates) keyed by source and shared by all realms of an isolate, without the embedder building it by hand (Vitest does it in user land: `CodeCache`, `cjsScriptCache`, `vmInlineScriptCache`);
   - a contextified global that is a normal object for property lookup (inline caches work), not a C++ interceptor per lookup (3.5: 60x);
   - realm teardown that frees the realm promptly: no strong refs from host callbacks (`importModuleDynamically`, `initializeImportMeta`), no compilation cache entry that pins realm objects (vitest#10854 list);
   - cheap module instantiation per realm from a shared parsed module record (only bindings + top-level evaluation per realm);
   - G: sharing type feedback / baseline code across realms would cut the cold "tests" phase (6.9 vs 0.8 ms/file), but V8 does not do this and it may not be safe; not studied.
4. Process/thread-level isolation could get cheaper with a startup snapshot of a booted runtime + test harness (Vitest worker startup 26-45 ms vs `new Worker` floor 4.4 ms). G: gain is at most the startup share (28-40%).

## 6. Open items
- No jsdom rows (happy-dom only). Docs claim jsdom 200-500 ms per import.
- No `experimental.viteModuleRunner: false` rows: the sample uses extensionless relative imports that Node's loader rejects.
- No Linux numbers; Mac load from other agents was 5-40 (stated per section).
- Cause of slower import with NODE_COMPILE_CACHE is a guess (3.4).
- Did not measure how much of vmThreads "tests" (3.6 ms/file) is contextified global lookup vs cold closures.
