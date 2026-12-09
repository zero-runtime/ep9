# R2: how bun test (and Jest) isolate test files, and what it costs

Date: 2026-12-06. Mac: Apple M5 Max, 18 cores, macOS (Darwin 27.2). node v26.14.0 (V8 14.6.202.34), bun 1.4.5 (a7733435c, JSC), Vitest 5.1.2, Jest 30.5.2 (@swc/jest 0.2.39).
Marks: M = measured or read now (command / file:line / URL), D = derived, G = guess.

Sources on disk:
- bun clone: E/bun (tag bun-v1.4.5, commit a7733435cf40429e3b35c36072769df2052b80f1)
- jest clone: E/jest (tag v30.5.2, commit 202dd8a14777c270607c2416bd5034c3c0abc984)
- webkit clone (upstream, not Bun's fork): E/webkit (f30433b25ddf)
- Bun docs copies (fetched 2026-12-06, live site = main branch): r2-src/bun-docs-test-*.md
- bench: bench/r2/v (project), bench/r2/scripts (run-matrix.sh, summarize.py, vm-cache.cjs), bench/r2/results (hyperfine JSON), bench/r2/leak (leak probe)

## Short answer

```
                 isolation unit        per isolated file (CPU, this Mac, 100-file sample)
bun test         none (default)        ~0.9 ms (graph loaded once for all files)
bun --isolate    new JS global, 1 VM   ~13 ms  (0.13 realm + ~12.7 module eval; transpile+bytecode shared)
jest 30          new vm context/file   ~28 ms  (6.5 realm/runtime + 21 import; workers reused)
vitest 5 vmThreads  new vm context     ~57 ms
vitest 5 default new worker PROCESS    ~175-205 ms (60-81 worker start/env + 114-124 import, cold JIT)
```
- Bun is cheap by default because it does not isolate: one process, one global, one module registry. In 1.4.5 that
  also means mocks, spies, fake time, globals, env, built-in patches and timers leak into later files (M, section 3).
- `bun --isolate` is cheap because the new realm lives in the same JSC VM and the per-VM cache keeps transpiled source,
  bytecode and module records; only top-level module code and JIT warm-up repeat. It is opt-in (1.4.5).
- Vitest 5 pays most because its default isolation unit is a fresh worker per file (100 workers for 100 files), so
  each file pays process/worker start, module-runner setup, module fetch + eval and cold JIT.

NOTE: the task named `src/bun.js/test`. That path does not exist at bun-v1.4.5. Bun is now Rust.
The test runner is `src/runtime/test_runner/*.rs` and `src/runtime/cli/test_command.rs`; the global swap is in
`src/jsc/VirtualMachine.rs` and `src/jsc/bindings/ZigGlobalObject.cpp`. (M: `ls src/runtime/test_runner`)

## 1. bun test model (bun 1.4.5)

```
default `bun test`              --isolate                         --parallel=N (implies --isolate)
one process                     one process                       1 coordinator + up to N worker procs
one JSC::VM                     one JSC::VM                       one JSC::VM per worker
ONE global, ONE registry        NEW global + registry per file    NEW global per file inside each worker
preload runs once               preload re-runs per file          (--no-isolate: one global per worker)
JIT code kept across files      JIT code dropped per file
                                transpile+bytecode shared (per-VM cache)
```

| # | Finding | Mark | Source |
|---|---|---|---|
| B1 | Default is one process, one global, one module registry for all files. `--isolate` is opt-in. | M | `bun test --help` (1.4.5); src/runtime/cli/Arguments.rs:1966-1967 (`isolate = --isolate && !--no-isolate`); docs/test/parallel.mdx:85 at tag |
| B2 | `--parallel[=N]` sets `isolate = !--no-isolate`, so it implies `--isolate`. Default N = CPU count. | M | src/runtime/cli/Arguments.rs:1969-1992 |
| B3 | `--parallel`: coordinator lazily spawns `bun test --test-worker --isolate` (or `--no-isolate`) processes, hands one file at a time over stdin, results over fd 3. Files sorted by path so a worker's files share imports and keep the cache hot. | M | src/runtime/cli/test/ParallelRunner.rs:3-10; src/runtime/cli/test/parallel/runner.rs:83-91, 263-268 |
| B4 | Serial loop: after each file, if isolate: `stop_active_handles_for_test_isolation` then `vm.swap_global_for_test_isolation()` then reset preload hook scope. Without isolate, only `mimalloc_cleanup` and auto-killer clear. | M | src/runtime/cli/test_command.rs:2801-2830, 3080-3085 |
| B5 | The swap makes a new `Zig::GlobalObject` on the SAME `JSC::VM` ("without paying for a new JSC::VM"), then `clearModuleRegistry()` on the old one and `gcUnprotect(oldGlobal)`. Comment: "JSC's CodeCache and Bun's RuntimeTranspilerCache are VM/process scoped and survive." | M | src/jsc/bindings/ZigGlobalObject.cpp:714-790 |
| B6 | Before the swap: stop workers/ports/sockets, restore cwd, drain microtasks, close sockets, kill subprocesses (auto_killer), retire the old global (no more script entry), bump `test_isolation_generation`, cancel all timers, drop macros, reset entry point state; after: undo `process.env` side effects (TZ, TLS, proxy) and allocation limit. | M | src/jsc/VirtualMachine.rs:6036-6141 |
| B7 | Per-VM cache: resolved path -> `Zig::SourceProvider`, only under `--isolate`. "Survives global swaps so a fresh global's module fetch reuses an already-transpiled provider (and hits JSC's CodeCache + Bun__analyzeTranspiledModule for module_info) instead of re-running Bun__transpileFile." Only plain JS/TS tags are cached (not JSON, wasm, custom loaders). Gate: `test_isolation_enabled && !BUN_FEATURE_FLAG_DISABLE_ISOLATION_SOURCE_CACHE`. | M | src/jsc/bindings/IsolatedModuleCache.h:13-46; src/jsc/VirtualMachine.rs:5806-5812 |
| B8 | JSC CodeCache is per VM (`VM::codeCache()`), a map keyed by `SourceCodeKey` (hash of source + flags) to UnlinkedCodeBlocks. So bytecode is shared across globals; linked CodeBlocks (and JIT code) are per global. | M (upstream WebKit, not Bun's fork) / D (per-global JIT) | webkit f30433b: Source/JavaScriptCore/runtime/VM.h:989; runtime/CodeCache.h:80, 223-244; parser/SourceCodeKey.h:68-133 |
| B9 | Preloads: under `--isolate` they re-run for every file; otherwise loaded once (`vm.preload.clear()`). | M | src/runtime/jsc_hooks.rs:880-892 |
| B10 | Docs at tag: "--isolate ... creates a new globalThis ..., clears the ESM and CommonJS module registries (every file re-evaluates its imports), closes servers, sockets, file watchers and subprocesses ..., re-runs --preload scripts". "Without --isolate (the default), all files share one global and one module registry." | M | docs/test/parallel.mdx:68-85 (tag bun-v1.4.5); https://bun.com/docs/test/parallel |
| B11 | Live docs (main, newer than 1.4.5) add `--isolate=modules`: one global kept, new module copies per file, JIT code kept, global changes "undone", built-in modules shared. In 1.4.5 the flag is rejected: `error: The argument '--isolate' does not take a value.` exit 1. | M | https://bun.com/docs/test/parallel.md (fetched 2026-12-06); `bun test --isolate=modules ./t-one` on 1.4.5; not in tagged docs/test/parallel.mdx |
| B12 | Docs (main) say "JIT-compiled code belongs to a global object, so with --isolate every file starts over in the interpreter." | M (claim) | https://bun.com/docs/test/parallel.md |
| B13 | History: `--isolate` and `--parallel` added by PR #29354 (Jarred-Sumner, merged 2026-04-17), shipped in Bun v1.3.13 (2026-04-20) as experimental. PR numbers: `--isolate` cache 30 files x 2.5 MB module: bun 42 ms vs vitest 1.79 s; cache on vs off 42 vs 247 ms. | M (as reported by PR) | https://github.com/oven-sh/bun/pull/29354 ; https://bun.com/blog/bun-v1.3.13.md |
| B14 | Maintainer (Apr 2026): `--isolate` "is currently experimental and opt-in ... may become the default in Bun v1.4." In 1.4.5 it is still opt-in. | M | https://github.com/oven-sh/bun/issues/12823 (closed 2026-04-17, 66 thumbs-up); B1 |
| B15 | Memory bug: under `--isolate`, RSS grew ~3.8-4.3 MB per file (1000-module graph; ~300-file suite reached ~13 GB, OOM). Cause: Strong roots from mock sets / plugin lists pinned each old global (root -> realm object -> Structure -> global cycle). Fixed by PR #39818 (merged 2026-08-21): weak/visited refs, clear plugin lists, drop the old registry at swap. PR numbers: 80 mock files 1591 MB -> 215 MB RSS. | M (as reported) | https://github.com/oven-sh/bun/issues/31771 ; https://github.com/oven-sh/bun/pull/39818 |
| B16 | Users report shared-state breakage in default mode: `mock.module()` "mutates a process-global registry that is never reset between test files" (#31316, 316-file suite; reporter: single process ~3-4x faster than per-file processes); `vi.mock` from file A seen by file B's static import (#43674, closed as documented: "without --isolate, all test files share one global object and one module registry"); #12823 "mocked modules should be scoped to the file" (66 thumbs-up). | M | https://github.com/oven-sh/bun/issues/31316 ; https://github.com/oven-sh/bun/issues/43674 ; https://github.com/oven-sh/bun/issues/12823 |
| B17 | User cost report: with `--isolate`, a 100-file suite with a shared 50-module graph took 817 ms vs 73 ms default (~11x); in a real suite ~8.7 s of 10.6 s was re-evaluating shared modules (bun 1.3.14). | M (user comment) | https://github.com/oven-sh/bun/issues/31316 (a user comment, 2026-07-14) |
| B18 | Fix for default-mode leaks (module mocks, spies, fake timers, setSystemTime, stubEnv, stubGlobal "no longer leak into the next test file"; mocked modules replaced at file end by a frozen snapshot of their exports) is PR #44833, merged to main 2026-10-31. Cost stated in PR: one import read from a mocked module 14 -> 1,356 instructions; peak memory 30 -> 100 MB for 100 files x 300 imports. | M (as reported) | https://github.com/oven-sh/bun/pull/44833 |
| B19 | PR #44833 is NOT in 1.4.5: no `stubGlobal`/`stubEnv` in the 1.4.5 runner source, and my leak probe shows mocks, spies and fake time leak. The live docs "Module Mocks Are Removed After Each Test File" describe main, not 1.4.5. | M + D | `grep stubGlobal src/runtime/test_runner src/jsc/bindings/JSMockFunction.cpp` (no hit); leak probe, section 3 |
| B20 | PR #29354 known limit: fetch keep-alive pool (~128 fds) is not drained on swap. Docs (main): built-in module exports (`fs.readFileSync = ...`) are not restored under `--isolate=modules`. | M (as reported) | https://github.com/oven-sh/bun/pull/29354 ; https://bun.com/docs/test/parallel.md |
| B21 | Bun's own bench (2000 files x 8 tests, zod/date-fns/lodash, 16-core M4 Max, Bun 1.4, Node 25.6, Vitest 4.1, Jest 30): `bun test --parallel --no-isolate` 0.75 s; `bun test --parallel` 6.8 s; `bun test` 2.4 s; `vitest run` 133 s; `vitest run --no-isolate` 3.7 s; `vitest --no-isolate --no-file-parallelism` 8.5 s; `jest` 19.1 s; `jest --runInBand` 80 s. Vendor benchmark, generator in repo. | M (as published) | docs/test/parallel.mdx:162-179 (tag); bench/test/app/setup.ts |

## 2. Jest model (Jest 30.5.2)

```
jest (main) --jest-worker--> worker process (long-lived, N = maxWorkers; or in-band)
   per test file: new TestEnvironment  -> vm.createContext(Proxy(global))   (new realm)
                  new Runtime          -> new module registry (cjs/esm/mock maps)
                  every module         -> vm.compileFunction(src, {parsingContext: ctx}) in that realm
                  node core modules    -> require() from the OUTER realm, shared, not re-evaluated
                  transforms           -> on-disk cache (cacheDirectory), reused across files and runs
```

| # | Finding | Mark | Source |
|---|---|---|---|
| J1 | jest-environment-node makes a new `vm` context per test file: `this.context = createContext(this._globalProxy.proxy())`; the global is a Proxy that records every property set after setup and deletes them at teardown (memory-leak mitigation). | M | jest v30.5.2 packages/jest-environment-node/src/index.ts:99-115, 248-258, 279-323 |
| J2 | jest-runner builds a new TestEnvironment and a new Runtime for every test file (`runTest.ts`), inside a reused worker process. | M | packages/jest-runner/src/runTest.ts:113-114, 158-176, 192-207 |
| J3 | Module registries are plain Maps per Runtime (cjs, esm, mock, moduleMock); `resetModules` makes new Maps. | M | packages/jest-runtime/src/internals/ModuleRegistries.ts:27-55, 150-156 |
| J4 | Each module is compiled with `vm.compileFunction(..., {parsingContext: vmContext, importModuleDynamically: async ...})` in the file's context. | M | packages/jest-runtime/src/internals/ModuleExecutor.ts:196-233 |
| J5 | Node core modules are `require()`d from the outer realm and shared across files (`protectProperties(coreModule)`); `process` comes from the env global. | M | packages/jest-runtime/src/internals/cjsRequire.ts:215-230 |
| J6 | Cross-realm cost: objects from core modules use the outer realm's Array/Error, so `instanceof` fails in tests. Issue open since 2017-01-10 (119 thumbs-up). Maintainer (cpojer): "We can't pull in the data structures from the parent context because we want to sandbox every test." | M | https://github.com/jestjs/jest/issues/2549 |
| J7 | Memory/time regression on Node >= 16.11: heap grew to ~2.9 GB vs ~0.2-0.3 GB on 16.10. Root cause (Joyee Cheung, Node core): `importModuleDynamically` host-defined options made every `vm.Script`/`compileFunction` miss V8's in-isolate compilation cache. Fixed by nodejs/node#49950 and #50137 (Node 21.1, backported to 20.10 and 18.20). Benchmark in the post: 10 MB file compiled 100x: ~56 ms (<=16.10) vs ~5600 ms (>=16.11). | M (as reported) | https://github.com/jestjs/jest/issues/11956 ; https://joyeecheung.github.io/blog/2023/12/31/fixing-nodejs-vm-apis-4 |
| J9 | The test framework itself is loaded into each file's context: jest-circus `jestAdapter` calls `runtime.requireInternalModule(FRAMEWORK_INITIALIZER)`, which imports `@jest/expect`, circus state, snapshot code. So expect/circus JS is re-evaluated per file (D: part of Jest's ~5 ms per-file env cost). Bun's runner and `expect` are native, installed into each new global. | M (code) / D (cost share) | packages/jest-circus/src/legacy-code-todo-rewrite/jestAdapter.ts:25-31; jestAdapterInit.ts:8-34; bun src/runtime/test_runner/jest.rs:417-439 |
| J8 | Jest 30 global cleanup (PR #15215, merged 2025-05-25): deletes properties of objects on the env global at teardown; "one state (of one test file) is leaking ~25MB"; mitigations "drastically reduce" it but do not remove it. Jest 29 added `workerIdleMemoryLimit` to recycle leaking workers. | M (as reported) | https://github.com/jestjs/jest/pull/15215 ; https://github.com/jestjs/jest/issues/11956 |

## 3. Leak probe on bun 1.4.5 (what default mode gives up)

Files in bench/r2/leak. File A (or C) writes state; file B (or D) runs next and reads it.
Commands: `bun test ./a.test.ts ./b.test.ts`, `bun test --isolate ./a.test.ts ./b.test.ts`, same for c/d. (M)

| state written by the earlier file | default: next file sees it? | --isolate: next file sees it? |
|---|---|---|
| `globalThis.__leak = ...` | yes | no |
| `Array.prototype.__leakProto = ...` | yes | no |
| mutable export of a shared module (`state.count++`) | yes (count 1) | no (count 0) |
| `process.env.R2_LEAK = ...` | yes | no |
| `mock.module('./target', ...)`; next file's STATIC import of `./target` | gets the mock (`MOCK_A`) | gets `real` |
| `spyOn(Math, 'random')` not restored | still spied | not spied |
| `vi.useFakeTimers()` + `setSystemTime(2001)` | `new Date()` year 2001 | 2026 |
| patch of a built-in module (`path.join = ...`, prop on `fs`) | yes | no (fresh built-ins) |
| `setTimeout(cb, 50)` left by the earlier file | fires during the next file | cancelled |

Raw output: default `B-OBS {"globalProp":"from A","protoPatch":"from A","sharedModuleCount":1,"envVar":"from A","staticImportOfMockedModule":"MOCK_A","mathRandomSpied":true,"dateNowYear":2001}`;
isolate `B-OBS {"globalProp":null,"protoPatch":null,"sharedModuleCount":0,"envVar":null,"staticImportOfMockedModule":"real","mathRandomSpied":false,"dateNowYear":2026}`;
default `D-OBS {"fsProp":"from C","pathJoin":"PATCHED"}` + `C-TIMER fired after C ended`; isolate `D-OBS {"fsProp":null,"pathJoin":"a/b"}`, no timer line.

## 4. Sample project: bun test vs Vitest vs Jest (M)

Project: bench/r2/v. Same shape as R1's bench (R1's gen.mjs copied): 20 local TS modules (`src/m*.ts`, chained,
each imports zod 4.6.7, date-fns 4.4.0, semver 7.8.6, yaml 2.9.1) + barrel; test files import `vitest` (bun maps it
to bun:test; Jest maps it to @jest/globals via moduleNameMapper). Vitest 5.1.2 stock config (pool forks, isolate on);
Jest 30.5.2 with @swc/jest, testEnvironment node. Variants, 100 files each unless noted:

```
t-start  1 file, 1 trivial test, no imports        -> process/runner start
t-empty  100 files, 1 trivial test, no imports     -> per-file runner + realm cost
t-imp    100 files, import the whole graph, 1 test -> + module load/eval per file
t-full   100 files x 5 tests using the graph       -> + test bodies
t-hot    100 files, each runs hot(200000) loop     -> JIT warm-up per realm
```

Method: `hyperfine -N --warmup 1 --runs 5` per variant (scripts/run-matrix.sh), wall and CPU (user+sys of the process
tree as hyperfine reports it). Workers capped at 4 (`--parallel=4`, `--maxWorkers=4`, `jest -w 4`). Machine shared with
other agents: load1 was 7-10 for t-start/t-empty/t-imp, 14-47 for t-full/t-hot (rustc builds from other jobs). So
t-full/t-hot were re-run interleaved (section 4c). Ratios are more stable than absolute times.

### 4a. Wall time, ms, median (min-max) of 5 (load1 7-10)

| mode | t-start (1 file) | t-empty (100) | t-imp (100) |
|---|---|---|---|
| bun default | 30 (30-33) | 31 (31-33) | 67 (61-68) |
| bun --isolate | 27 (26-31) | 41 (39-42) | 926 (917-932) |
| bun --parallel=4 | 28 (25-31) | 49 (46-50) | 331 (323-342) |
| bun --parallel=4 --no-isolate | 30 (29-31) | 41 (37-42) | 95 (92-97) |
| vitest forks 4w (default) | 227 (211-231) | 1909 (1793-1952) | 4188 (3774-4716) |
| vitest forks 4w --no-isolate | 229 (216-229) | 301 (290-311) | 446 (436-474) |
| vitest threads 4w | 206 (188-213) | 1405 (1292-1465) | 3829 (3632-4393) |
| vitest vmThreads 4w | 244 (221-259) | 483 (454-533) | 1336 (1290-1408) |
| vitest 1 worker (--no-file-parallelism) | 225 (202-243) | 5281 (5121-5550) | 13118 (11962-14031) |
| vitest 1 worker --no-isolate | 210 (202-226) | 308 (297-329) | 463 (420-493) |
| jest -w 4 | 251 (249-265) | 417 (404-519) | 1094 (1072-1324) |
| jest --runInBand | 249 (245-254) | 763 (758-770) | 2504 (2455-2554) |

CPU time (all processes), ms, median of 5:

| mode | t-start | t-empty | t-imp |
|---|---|---|---|
| bun default | 19 | 21 | 111 |
| bun --isolate | 16 | 30 | 1304 |
| bun --parallel=4 | 18 | 39 | 1724 |
| bun --parallel=4 --no-isolate | 18 | 31 | 456 |
| vitest forks 4w | 314 | 8320 | 20713 |
| vitest forks 4w --no-isolate | 319 | 824 | 1406 |
| vitest threads 4w | 264 | 6034 | 18391 |
| vitest vmThreads 4w | 316 | 1816 | 6004 |
| vitest 1 worker | 318 | 6239 | 17605 |
| vitest 1 worker --no-isolate | 299 | 430 | 636 |
| jest -w 4 | 193 | 1639 | 4993 |
| jest --runInBand | 193 | 839 | 2942 |

### Split per file (D, from 4a): env = (t-empty - t-start)/99, import = (t-imp - t-empty)/100

| mode | start (wall) | env per file, wall / CPU | import per file, wall / CPU |
|---|---|---|---|
| bun default (shared) | 30 | 0.01 / 0.03 | 0.36 / 0.90 (graph once, spread over 100) |
| bun --isolate | 27 | **0.14 / 0.13** | **8.9 / 12.7** |
| bun --parallel=4 (isolate) | 28 | 0.20 / 0.22 | 2.8 / 16.9 |
| bun --parallel=4 --no-isolate | 30 | 0.12 / 0.13 | 0.53 / 4.3 (graph once per worker) |
| vitest forks 4w (default) | 227 | 17.0 / **80.9** | 22.8 / **123.9** |
| vitest forks 4w --no-isolate | 229 | 0.73 / 5.1 | 1.5 / 5.8 |
| vitest threads 4w | 206 | 12.1 / 58.3 | 24.2 / 123.6 |
| vitest vmThreads 4w | 244 | 2.4 / 15.2 | 8.5 / 41.9 |
| vitest 1 worker | 225 | **51.1** / 59.8 | **78.4** / 113.7 |
| vitest 1 worker --no-isolate | 210 | 1.0 / 1.3 | 1.5 / 2.1 |
| jest -w 4 | 251 | 1.7 / 14.6 | 6.8 / 33.5 |
| jest --runInBand | 249 | **5.2** / 6.5 | **17.4** / 21.0 |

Read-out (D):
- Per isolated file, CPU: bun --isolate ~13 ms, Jest in-band ~28 ms, Vitest vmThreads ~57 ms, Vitest forks/threads ~175-205 ms. Vitest default spends ~15x the CPU of `bun --isolate` per file and ~200x `bun test` default.
- Realm cost alone: Bun new global 0.13 ms CPU; Jest new vm context + runtime ~5-6.5 ms; Vitest new worker per file 50-80 ms. Vitest 5 forks spawned 100 workers for 100 files (phase reporter `workersSpawned: 100`; with `--no-isolate`: 4), so its isolation unit is a process (M, one run, bench/r2/v `PHASE_OUT=... vitest run --maxWorkers=4 t-full/`).
- Import cost per isolated file: Bun 8.9 ms (transpile + bytecode shared; only top-level eval repeats), Jest 17 ms (disk transform cache, V8 compile cache, eval per vm context), Vitest forks 78 ms serial (module runner in a fresh process: fetch over RPC + eval + cold JIT).
- Bun default is fast because it does almost nothing per file: 100 files cost 1 ms more than 1 file (t-empty vs t-start), and the graph loads once.

### 4c. t-full and t-hot, interleaved (M)

`python3 -I scripts/interleave.py 5 results/interleave-full-hot.json t-full t-hot`: one warm-up pass, then 5 rounds;
each round runs every mode once, so load swings hit all modes alike. load1 at round start: 17.4, 13.3, 9.3, 8.2, 26.8.
Wall ms, median (min-max) of 5:

| mode | t-full (100 files x 5 tests) | t-hot (100 files x hot loop) |
|---|---|---|
| bun default | 88 (86-212) | 714 (686-1838) |
| bun --isolate | 1061 (1020-2359) | 802 (775-1939) |
| bun --parallel=4 | 349 (328-691) | 261 (247-521) |
| bun --parallel=4 --no-isolate | 104 (94-188) | 252 (234-495) |
| vitest forks 4w (default) | 3434 (3181-5884) | 2195 (2029-3388) |
| vitest forks 4w --no-isolate | 355 (328-600) | 544 (520-1210) |
| vitest vmThreads 4w | 1011 (948-2075) | 898 (840-2274) |
| vitest 1 worker | 12062 (11524-20575) | 7550 (7238-12174) |
| vitest 1 worker --no-isolate | 438 (396-1210) | 1314 (1214-2520) |
| jest -w 4 | 1221 (1186-2671) | 758 (746-1664) |
| jest --runInBand | 2822 (2643-6637) | 2129 (1971-4186) |

Ratios isolated / shared on t-full (D): bun `--isolate`/default 12x; Vitest 4w default/`--no-isolate` 9.7x;
Vitest 1 worker 27.5x. Fastest isolated: `bun --parallel=4` 349 ms; Vitest default 3434 ms (9.8x).

JIT warm-up per realm, t-hot (D, using t-empty from 4a as the per-file base):
- bun: hot loop per file 6.8 ms warm (default: (714-31)/100) vs 7.6 ms with a new global per file ((802-41)/100): +0.8 ms (~12%) per file from restarting JIT/IC state (plus re-evaluating the tiny `hot.ts`).
- node via Vitest, 1 worker: ~10 ms per file warm (`--no-isolate`: (1314-308)/100) vs ~23 ms per file in a fresh worker ((7550-5281)/100): ~2.3x. (Cross-session subtraction, load differed; G for the exact factor.)

### 4d. Extras (scripts/run-extra.sh; load1 8.7 at start, 13.9 at end, up to ~25 in between) (M)

Bare runtime start, `hyperfine -N --warmup 2 --runs 10`: `node -e 0` 48 ms (47-52); `bun -e 0` 42 ms (41-44).

Bun per-VM source cache under `--isolate` (t-imp, 5 runs):

| run | wall ms | CPU ms | peak RSS MB |
|---|---|---|---|
| `bun test --isolate ./t-imp` (cache on) | 1568 (1550-1596) | 2111 | 89 |
| `BUN_FEATURE_FLAG_DISABLE_ISOLATION_SOURCE_CACHE=1 bun test --isolate ./t-imp` | 3436 (3198-3524) | 10223 | 161 |
| same env, `bun test ./t-imp` (no isolate) | 100 (91-100) | 159 | 53 |

D: the cache cuts isolated wall 2.2x and CPU 4.8x on this graph. (Bun's PR reports 5.9x on a parse-heavy 2.5 MB module, B13.)

Bun peak RSS vs file count (t-imp subsets; single process, so it is the whole run):

| files | default: wall / RSS | --isolate: wall / RSS |
|---|---|---|
| 25 | 85 ms / 53 MB | 369 ms / 81 MB |
| 50 | 87 ms / 53 MB | 732 ms / 85 MB |
| 100 | 91 ms / 54 MB | 1689 ms / 89 MB |

D: `--isolate` RSS grows ~0.1 MB per file on 1.4.5 (81 -> 89 MB from 25 to 100 files), not the 3.8-4.3 MB per file of #31771; the PR #39818 fix holds here. Default stays flat.

Bun per-file durations (`--timings=... --update-timings`, 5 runs, t-imp). Serial order is not path order (t060 ran first):

| mode | first file (median of 5) | each later file (median) | sum of files |
|---|---|---|---|
| bun default | 46 ms | 0 ms (< 1 ms) | 53 ms |
| bun --isolate | 47 ms | 13 ms | 1371 ms |

D: in `--isolate`, a later file costs ~28% of the first full load; the 13 ms is module link + top-level eval in a new global + cold JIT. Transpile is not in it (warm runs also hit Bun's on-disk transpiler cache; G for the exact share).

Vitest 5.1.2 phase sums (R1's phase reporter; per-file sums across workers, ms; median of 5 runs; t-full rows ran at higher load):

| run | inner wall | workers spawned | worker startup sum | prepare | transform | import | tests |
|---|---|---|---|---|---|---|---|
| t-imp forks 4w | 6400 | 100 | 9940 | 328 | 251 | 13918 | 259 |
| t-imp forks 4w --no-isolate | 169 | 4 | 183 | 9 | 82 | 288 | 14 |
| t-imp vmThreads 4w | 707 | 4 | 70 | 610 | 88 | 1563 | 112 |
| t-imp forks 1w | 14501 | 100 | 6177 | 204 | 88 | 7489 | 155 |
| t-imp forks 1w --no-isolate | 549 | 1 | 102 | 3 | 99 | 225 | 23 |
| t-full forks 4w | 11268 | 100 | 12005 | 448 | 478 | 25692 | 3733 |
| t-full forks 4w --no-isolate | 847 | 4 | 487 | 27 | 491 | 1402 | 276 |
| t-full vmThreads 4w | 4374 | 4 | 171 | 3159 | 760 | 9039 | 1273 |
| t-full forks 1w | 18582 | 100 | 7246 | 253 | 133 | 9452 | 1090 |
| t-full forks 1w --no-isolate | 475 | 1 | 79 | 3 | 64 | 175 | 80 |

D (1 worker rows, cleanest): per isolated file Vitest pays ~62-72 ms worker start + ~75-95 ms import + test bodies
~11 ms; shared: ~2 ms import (graph once) + test bodies ~0.8 ms. The same 5 test bodies run ~13x slower in a fresh
worker (1090 vs 80 ms sum): cold JIT/ICs and first-call costs, not the tests themselves.

## 4b. node:vm micro-bench: does compiled code survive a new realm? (M)

Command: `node vm-cache.cjs 1000` and `bun vm-cache.cjs 1000` (bench/r2/scripts). Source: 1000 KB synthetic script, 4637 small
functions + top-level object creation. 50 ops per rep, 7 reps, per-op ms: median (min-max). Load ~9-10 during the run.

| case (per op) | node 26.14.0 (V8 14.6) | bun 1.4.5 (JSC) |
|---|---|---|
| `vm.createContext({})` only | 0.22 (0.20-0.58) | 0.03 (0.03-0.09) |
| one `vm.Script`, `runInContext` in a new context | 9.6 (7.8-14.4) | 4.0 (2.3-5.0) |
| `new vm.Script(same src)` + run, new context | 7.8 (7.5-8.0) | 3.6 (3.4-5.7) |
| `new vm.Script(unique src)` + run, new context | 29.6 (26.6-33.1) | 13.0 (12.4-13.3) |
| `compileFunction(same src)`, new context | 3.4 (3.4-3.7) | 9.3 (8.3-9.6) |
| `compileFunction(same src)` + `importModuleDynamically` fn (Jest's call) | 3.4 (3.3-3.6) | 9.2 (8.8-9.5) |
| `compileFunction(unique src)`, new context | 39.3 (31.5-46.5) | 19.7 (19.3-20.0) |
| `compileFunction(unique src)` + `importModuleDynamically` fn | 55.1 (19.8-61.3) | 19.9 (19.3-20.6) |
| re-run the same compiled fn, same realm (warm) | 0.65 (0.59-3.5) | 0.78 (0.48-0.85) |
| re-run the same compiled fn, same vm context (warm) | 0.66 (0.60-0.72) | 0.85 (0.76-0.98) |

Derived (D):
- node 26: compile of the same source is shared across contexts (7.8 vs 29.6 ms Script; 3.4 vs 39 ms compileFunction). Jest's `importModuleDynamically` callback no longer breaks the cache on node 26 (3.4 = 3.4). So the Node 16.11 regression (J7) is gone for this path.
- What stays per realm is running top-level code cold: 3.4-7.8 ms in a fresh context vs 0.65 ms warm in the same realm, about 5-12x. This is the "module eval + cold IC/JIT" cost that every isolating runner pays.
- bun: `vm.Script` of the same source is cached well (3.6 vs 13.0 ms unique). `vm.compileFunction` of the same source is only partly cached (9.3 vs 19.7 ms unique, and 2.6x the Script case). G: Bun's node:vm `compileFunction` path redoes some parse/link work per context; not checked in source.

## 5. What this means for ep9 (node:vm = realms)

Where each runner pays for one isolated file (D, from sections 1-4):

```
                     new realm   transpile   parse/bytecode   module eval   JIT warm-up   process start
Vitest 5 default     new PROCESS  cached(RPC)  per process      per file      per file      PER FILE
Jest 30              vm context   disk cache   V8 cache (node26) per file     per file      per worker
bun --isolate        new global   per VM       per VM CodeCache per file      per file      once
bun default          none         once         once             once          shared        once
```

Engine/runtime features that make isolation cheap (D unless marked):
1. Cheap realm creation on one VM/isolate. Bun: ~0.1 ms per new global (M, section 4). node `vm.createContext`: ~0.2 ms (M). A new Vitest worker process: ~50 ms per file (M). ep9 realms should stay in the 0.1 ms class.
2. A per-VM source + bytecode cache keyed by (path, content, flags), shared across realms, with the module's import/export record kept beside it so a new realm can link without re-parse (Bun IsolatedModuleCache + module_info, B7; V8 compile cache, J7 / section 4). The cache must be on for `compileFunction` and `SourceTextModule` paths too, not only `Script` (Node 16.11-21.0 lost it: J7).
3. Module eval is the cost that stays (Bun --isolate: ~9 ms per file for this graph, M section 4). Options beyond Bun 1.4.5: (a) keep one global, give each file new module instances and undo global writes (Bun main `--isolate=modules`, B11); (b) snapshot an evaluated realm and clone it per file (G: no runner does this today that I found).
4. JIT/IC state is per realm in JSC (B8, B12) and V8 (G: feedback vectors hang off closures created per context). A runtime that could share optimized code across realms with the same shapes would cut the warm-up part (G).
5. Realm teardown must not leak: every VM-level table (module registry, mock tables, plugin lists, timers, sockets, napi envs, inspector) must hold the realm weakly or be cleared at swap (B15: Bun leaked ~4 MB per file until PR #39818). Also stop callbacks from entering a dead realm (Bun's generation counter, B6).
6. What isolation still does not cover: process-wide state (env side effects, cwd, native addons, fetch pool, built-in module patches). Bun restores some by hand (B6, B20); Jest shares core modules across realms and so gets cross-realm `instanceof` bugs (J5, J6).

## 6. Open items

- Bun main (not released in 1.4.5) has `--isolate=modules` (B11) and the default-mode reset of mocks/spies/timers (B18). Not measured: needs a canary build. Its cost on this project is unknown.
- Bun node:vm `compileFunction` is only partly cached across contexts (4b); source not read.
- Whether V8 keeps optimized code or feedback across contexts for the same SharedFunctionInfo: not checked here (G in section 5 item 4). For the engine-side agent.
- Vitest 5 "one worker per file" is measured (workersSpawned 100), not read in Vitest source (R1's part).
- The Mac was shared with other jobs (load1 7-47). t-start/t-empty/t-imp (4a) ran at load 7-10. A second interleaved run of all four variants (results/interleave-split.json) ran at load 15-42 and is too noisy to use (2-3x min-max spread); kept only as raw data.
- hyperfine's peak RSS for multi-process runs (Vitest, Jest workers, bun --parallel) is not the sum of all processes; only single-process Bun RSS is reported.

## 7. Files

- notes: this file
- project: bench/r2/v (gen-r1.mjs = R1's generator, t-start/t-empty/t-imp/t-full/t-hot, vitest.config.ts, jest.config.cjs, jest-vitest-shim.cjs)
- scripts: bench/r2/scripts/run-matrix.sh, run-extra.sh, interleave.py, summarize.py, vm-cache.cjs
- raw results: bench/r2/results/*.json, x-phases.jsonl, timings/*.json, matrix.log
- leak probe: bench/r2/leak/{a,b,c,d}.test.ts
- Bun docs copies: r2-src/bun-docs-test-{parallel,runtime-behavior,mocks,lifecycle}.md
