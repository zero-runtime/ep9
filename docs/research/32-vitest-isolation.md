# R32: test-file isolation cost (Vitest, Bun, node:vm, ep9)

- **Date.** 2026-12-06 (+0800). The owner's goal, in the owner's words: "When you implementing vm, you can also deepresearch how's the Isolation performance issues are Vitest facing. Especially comparing with Bun, Vitest pay way much for isolation." ep9's `node:vm` had just been built (branch `m2m16/rt-vm`, 2e4332f8).
- **Question.** Where does a test runner like Vitest pay for per-file isolation? Why does Bun pay less, and what does Bun give up? Which engine and runtime features would make isolation cheap in ep9?
- **Method.** 4 research notes (R1 Vitest, R2 Bun and Jest, R3 engines, R4 ep9) and this synthesis. The notes read source at named tags and ran light Mac jobs: one process or one small sample project per run, under 60 s, at most 4 workers. R4 made one ep9rt release build of 2e4332f8 on the Mac. The synthesis checked the main numbers against the raw files and ran one new probe (section 4.4). No VM job, no ep9 code change.
- **Sources.** The 4 notes, the bench scripts and the raw results are in [artifacts/32/](artifacts/32/README.md). A cite "r1 §3.2" is section 3.2 of `artifacts/32/r1-vitest.md` (r2, r3, r4 the same). A source path is at the tag of its row in the version table.
- **Marks.** M = measured or read now (a command, `file:line` or URL); D = derived; G = a guess.

| Item | Version | Source (tag, commit) |
|---|---|---|
| Vitest | 5.1.2 (Vite 8.4.1) | https://github.com/vitest-dev/vitest/tree/v5.1.2 (a718e121); a path is under `packages/vitest/src/`, except `docs/...` (the repo root) |
| Bun | 1.4.5 (JSC fork d6375c72) | https://github.com/oven-sh/bun/tree/bun-v1.4.5 (a7733435) |
| Jest | 30.5.2 (@swc/jest 0.2.39) | https://github.com/jestjs/jest/tree/v30.5.2 (202dd8a1) |
| node | v26.14.0 (V8 14.6.202.34) | https://github.com/nodejs/node/tree/v26.14.0 (193c052e); V8 read in `deps/v8` |
| deno | 2.6.1 (V8 14.2.231.17) | https://github.com/denoland/deno/tree/v2.6.1 |
| WebKit (upstream) | main of 2026-11-19 | https://github.com/WebKit/WebKit/tree/f30433b25ddfa6047441701c7c62a6bf91672213 |
| QuickJS | 2026-06-04 | https://github.com/bellard/quickjs/tree/e585640ffa2cf88ce7c2d587583c6fe15928ec2f |
| ep9 | VM and loader ce663683 (2 docs commits after the tag m17-p3, 4ba0e3ae; the same code); node:vm 2e4332f8 (`m2m16/rt-vm`); snapshot format 5ec46451 (`m2m16/c1a`) | this repo |
| Sample libraries | zod 4.6.7, date-fns 4.4.0, semver 7.8.6, yaml 2.9.1, happy-dom 21.0.4, lodash 4.17.21 | npm |

Machine: Apple M5 Max, 18 cores, 128 GiB, macOS 27.2. Other agents shared it: load average 5 to 47, named per table. Each number is a median of 5 or more runs with its min-max. Ratios held across sessions; absolute times moved up to 35% between sessions (r3 §0), so small gaps are noise.

## 1. The short answer

```
 CPU per test file, one 100-file sample (4 npm libraries + 20 local TS modules), ms
 (r2 §4a, D from the t-start, t-empty and t-imp rows; load 7-10)

 bun test (default)       |                                   0.9   no isolation: the graph loads once
 bun test --isolate       |##                                 13    a new global on the same JSC VM
 jest (in band)           |####                               28    a new vm context, the worker is reused
 vitest vmThreads         |#########                          57    a new vm context, the runner loads again
 vitest forks (default)   |################################  205    a NEW PROCESS per test file
```

```
 what each runner makes per file, what it keeps, and what it pays again (D, sections 2-5)

                        made per file         kept across files                paid again per file
 vitest forks/threads   a process or thread   Vite transforms (main process)   start, bundle, env, compile,
 (isolate: true)                                                                module eval, cold JIT
 vitest vmThreads       a vm context          worker, compiled Scripts,        runner + expect, module eval,
                                              code cache                       cold JIT, the global tax
 jest 30                a vm context          worker, V8 compile cache,        framework, module eval, cold JIT
                                              disk transform cache
 bun --isolate          a global, same VM     transpiled source + module       module eval, cold JIT, preloads
                                              info (Bun's per-VM cache),
                                              bytecode (JSC's per-VM cache)
 bun (default)          nothing               everything                       nothing; state leaks to the next file
 ep9 node:vm today      a realm (75 us)       one compiled unit per Script     unit clone + load (never freed),
                                                                               compile when there is no Script
```

1. Vitest 5.1.2 runs pool `forks` with `isolate: true` by default, so it starts one new process per test file: 100 workers for 100 files (M). Isolation makes the sample 10x slower: forks 3029 against 297 ms, threads 2542 against 274 ms (M). Per file, the extra time is the import of the whole graph in a cold isolate (52-63%), the worker start (28-40%) and cold test code (6-7%) (D). Section 2.
2. Bun is fast by default because it does not isolate. One process, one global and one module registry serve all files: the same trade as Vitest `isolate: false`. In 1.4.5 globals, prototype patches, `process.env`, `mock.module` (even into a static import), spies, fake time, built-in module patches and pending timers reach the next file (M). Section 3.
3. When Bun isolates (`--isolate`), its unit is a new global on the same JSC VM: 0.13 ms of CPU. Bun's per-VM cache keeps the transpiled source and its module info, and JSC's per-VM code cache keeps the bytecode; module records are per global and go with the old registry (M, section 3.1). Top-level module code and JIT warm-up run again: about 13 ms of CPU per file, against about 205 ms for Vitest forks (M, D). At the same worker count, Vitest's isolated / shared ratio is 2-3x Bun's: with 1 process or worker, Bun 12x and Vitest 27.5x; with 4 workers, Bun `--parallel=4` 3.4x and Vitest 9.7x (D, section 3.3). Bun pays less per isolated file because its unit is a new global, not a new process, and its caches survive the swap (D).
4. In every engine a unit is cheap: a vm context costs 0.14 ms in node and 0.02-0.03 ms in Bun. The cost that stays is the re-evaluation of the module graph: 3.3-7.4 ms per lodash-size module, 12-50x a context (M, D). node adds a C++ call to every global name in a contextified context (57 ns against 0.6 ns per builtin read), and V8's compilation cache keeps a context alive after it ran a `vm.SourceTextModule` (M, the new probe of section 4.4). Section 4.
5. ep9 makes a realm in 75 us (114 us with a sandbox); node makes a vm context in 151 us (M). The ep9 costs are elsewhere: compile with no cache (684 us per 9.6 KB, V8 78 us), units that are never freed (about 140 KB per run of that script), a call across realms (466 ns, node 5 ns), a sandbox read (538 ns, node 36 ns), and fast paths that work in the first realm only (a hot loop is 1.54x slower in a second realm) (M). Vitest cannot run on ep9rt at 2e4332f8 (M). Section 5.
6. The levers, by gain per cost: RT-VM-FAST-CONTEXT and RT-VM-UNIT-CACHE (lane L5, off the switch path list, days); then VM-UNIT-SHARE with RT-UNIT-FREE, the gate for a long-lived realm-per-file worker (on the list, an ADR); then lazy compile, builtin identity per realm and a cheap realm switch. A realm snapshot saves at most 75 us per realm and comes last. Section 6.

## 2. Where Vitest pays per test file (Vitest 5.1.2, node v26.14.0)

### 2.1 How Vitest runs a test file

| # | Fact | Mark | Source |
|---|---|---|---|
| V-1 | The default pool is `forks` and the default `isolate` is `true` | M | `node/config/resolveConfig.ts:280`; `defaults.ts:94` |
| V-2 | One task per test file. With `isolate: true` each task gets a new `PoolRunner` (a child process or a worker thread), and the runner stops after the file. The sample spawned 100 workers for 100 files (4 with `--no-isolate`) | M | `node/pools/pool.ts:166-199, 258-282`; phase reporter `workersSpawned` (r1 §3.2, r2 §4d) |
| V-3 | Vitest 4 and later run their own pool, not tinypool | M | `node/pools/pool.ts:32-312`; https://github.com/vitest-dev/vitest/pull/8705 (merged 2025-10-21) |
| V-4 | A fresh worker pays: spawn; Node bootstrap and the Vitest worker bundle; `start` (RPC, environment setup); `run` (a new worker state, the module runner, runner, snapshot and coverage setup, setupFiles, the import of the test file graph, the tests); `stop` (teardown, flush of the compile cache, then terminate, or SIGTERM and SIGKILL after 500 ms) | M | `runtime/workers/init.ts:103-145, 147-205, 271-313`; `runtime/worker.ts:41-68`; `runtime/runBaseTests.ts:33-47`; `node/pools/workers/forksWorker.ts:10, 88-123` |
| V-5 | Inline (Vite-transformed) modules run as an async arrow through `vm.runInThisContext`. External modules (`node_modules`) use native `import()`, so a fresh isolate compiles them again | M | `runtime/moduleRunner/moduleEvaluator.ts:155, 393-394, 421-429` |
| V-6 | With `isolate: false` the worker keeps one module cache and invalidates only the test file's own modules. setupFiles still run before each file | M | `runtime/workers/base.ts:23, 157, 184-190`; `runtime/runner/collect.ts:61-66` |
| V-7 | Shared by all files: one Vite server and module graph per project, `fsModuleCache` on disk (on by default), transform results in temp files (forks), externalize verdicts, and one warm-modules snapshot for a new worker in one round-trip | M | `node/environments/transformService.ts:176-199`; `node/pools/rpc.ts:22-33, 96-160`; `runtime/moduleRunner/startVitestModuleRunner.ts:78-98` |
| V-8 | Not shared by workers in threads and forks: the V8 isolate, the bytecode of inline modules, module instances, JIT feedback | D | V-5, V-7 |
| V-9 | The worker spawn time is not a per-file field. Only `state.startupTime` and `workersSpawned` hold it, for the Vitest 5 "Isolate" hint | M | `node/state.ts:32-34`; `node/pools/poolRunner.ts:246-250`; `node/reporters/base.ts:1018-1125` |

### 2.2 The measured split, per pool, isolate on and off

Sample (M, r1 §3.1): 100 test files x 5 tests. Each file imports a barrel of 20 local TS modules and zod, date-fns (304 ESM modules), semver and yaml. `--maxWorkers=4`, 1 warm-up and 5 runs. Load 5.7-7.3 (node rows), up to 10.7 (happy-dom rows).

| Config | Wall ms, median (min-max) | CPU s | Workers | Isolate on / off |
|---|---|---|---|---|
| forks, isolate | 3029 (3017-3136) | 15.91 | 100 | **10.2x** |
| forks, no isolate | 297 (296-302) | 1.05 | 4 | |
| threads, isolate | 2542 (2522-2700) | 13.23 | 100 | **9.3x** |
| threads, no isolate | 274 (270-283) | 0.89 | 4 | |
| vmThreads | 906 (892-979) | 4.34 | 4 | (2.8x faster than threads with isolation) |
| vmForks | 996 (982-1044) | 5.02 | 4 | |
| happy-dom forks, isolate / no isolate | 5331 (4940-5690) / 412 (405-429) | 27.00 / 1.57 | 100 / 4 | **12.9x** |
| happy-dom threads, isolate / no isolate | 4924 (4626-5338) / 477 (454-490) | 24.03 / 1.74 | 100 / 4 | **10.3x** |
| happy-dom vmThreads / vmForks | 1298 (1266-1387) / 1444 (1267-1476) | 5.96 / 6.68 | 4 | |

```
 worker time per test file, ms (sum over the files / 100; D from r1 §3.2)
                          import  start*  tests  prepare   env    transform   total
 forks     isolate         58.4    44.8    6.9     1.4    (in start)  1.1     112.6
 threads   isolate         58.8    25.8    6.6     1.4    (in start)  0.9      93.6
 vmThreads                 15.8     0.7    3.6     6.1      1.2       0.8      28.1
 vmForks                   16.8     1.6    3.7     6.9      1.3       1.1      31.5
 forks     no isolate       2.9     1.8    0.8     0.1    (in start)  0.8       6.3
 threads   no isolate       2.9     1.0    0.7     0.1    (in start)  0.7       5.5
 happy-dom forks isolate   62.3    48.3    6.9     1.5     84.0       2.7     205.7
 * start = spawn + Node bootstrap + Vitest bundle + environment setup, over the files of the worker
```

Ranked share of the isolation cost per file (isolate on minus off; D):

| Pool | Extra per file | 1st | 2nd | 3rd | 4th |
|---|---|---|---|---|---|
| threads | 88 ms | import 63% | worker start 28% | cold tests 7% | prepare 2% |
| forks | 106 ms | import 52% | worker start 40% | cold tests 6% | prepare 1% |
| vmThreads (whole file, 28 ms) | n/a | import 56% | prepare 22% | tests 13% | environment 4% |
| happy-dom forks (whole file, 206 ms) | n/a | environment 41% | import 30% | spawn + bundle 23% | tests 3% |

Check (D, r1 §3.3): the per-file sums x 100 / 4 workers give forks 2.82 s, threads 2.34 s and vmThreads 0.70 s; the measured in-process times are 2.91, 2.42 and 0.77 s.

### 2.3 What each part is

- **Import (the largest part).** Under isolation it is mostly the external libraries in a cold isolate. One file with `--experimental.importDurations.print` (threads): date-fns 28 ms, zod 16 ms, yaml 8 ms, semver 5 ms of self time; the local barrel and m0 about 18 ms (M r1 §3.3). The date-fns graph alone (304 modules): about 30.6 ms in a cold process, 7.4 ms in a new vm context of a warm process, 5.1 ms with `SourceTextModule` cachedData, 0.044 ms on a module-map hit (M r1 §3.5, `bench/micro-vm.mjs`, n 7-15).
- **Worker start.** Floors on this Mac (M r1 §3.5, n 15-60, load 9-40): `spawnSync(node -e 0)` 22.9 ms; `fork()` to the first IPC reply 31.1 ms; `new Worker` to the first message 4.4 ms; `vm.createContext()` 0.13 ms. D: the forks start (44.8 ms) is the 31 ms process and IPC floor plus about 14 ms of Vitest bundle, RPC and environment. The threads start (25.8 ms) is the 4.4 ms Worker floor plus about 21 ms of bundle bootstrap and environment.
- **Cold tests.** The same test bodies take 6.9 ms per file in a fresh worker and 0.77 ms in a reused one, 9x (D r1 §3.3). With 1 worker: 1090 against 80 ms summed, 13x (M r2 §4d). The test code is the same; bytecode, inline caches and JIT start cold.
- **Prepare in vm pools.** 6.1 ms per file: Vitest imports its own runtime (`runVmTests`, expect, chai, the runner) again inside each new context (M `runtime/workers/vm.ts:179`; D r1 §3.3).
- **Environment.** happy-dom costs about 84 ms per file with isolation (each new process imports it) and 5.9 ms per file in vmThreads (a new `Window` only; the package loads once per worker) (M r1 §3.2; `integrations/env/happy-dom.ts:19-45`). The docs give 200-500 ms per import for jsdom and 90-200 ms for happy-dom (M `docs/guide/improving-performance.md:107`).

### 2.4 What did not help, and two reporting traps

- `NODE_COMPILE_CACHE` gave no clear wall gain. Interleaved A/B, 6 rounds, load 7.7-11.3: forks 3713 against 3575 ms (cache on), threads 2922 against 3080 ms. The start per worker fell 5-7 ms, but the import per file rose (forks 73.4 to 77.1 ms, threads 68.0 to 79.5 ms) and sys time rose (M r1 §3.4). Cause G: each fresh isolate reads a large code cache.
- With `isolate: false`, each file in a reused worker reports the worker's one-time environment setup again (M `runtime/workers/base.ts:155`, `runtime/runners/index.ts:96-105`). happy-dom forks without isolation reports 8524 ms of environment for 4 setups (M r1 §1.6). So the Duration line overstates `environment` when `isolate` is false.
- The Vitest 5 Isolate hint said "at least ~1.09s faster with isolate: false"; the measured saving was 2.73 s (M, D r1 §3.3). Without `experimental.importDurations` the hint is a lower bound.

### 2.5 The vm pools (vmThreads, vmForks)

| # | Fact | Mark | Source |
|---|---|---|---|
| P-1 | vm pools set `isolate: false` in the config; their isolation is a new vm context per file | M | `node/config/resolveConfig.ts:715-721`; `node/pool.ts:397-401` |
| P-2 | The node environment calls `vm.createContext()` with no argument (a contextified global) and copies every host global as a lazy getter. Host `process`, `setImmediate` and `clearImmediate` are put on the sandbox | M | `integrations/env/node.ts:34-107`; `runtime/workers/vm.ts:103-110` |
| P-3 | Compiled code is kept per worker: one `vm.Script` per inline module id and environment, one per CommonJS file (with cachedData), V8 code cache buffers for ESM. Every module is evaluated again in each context | M | `runtime/moduleRunner/moduleEvaluator.ts:28-51, 415-430`; `runtime/vm/commonjs-executor.ts:45-48, 137-177`; `runtime/vm/esm-executor.ts:182-217` |
| P-4 | The runner and expect run inside the context realm: the module runner imports `runVmTests` and runs each module with `runInContext`. Node built-in modules come from the host realm as `SyntheticModule` | M | `runtime/workers/vm.ts:179`; `moduleEvaluator.ts:422-428`; `runtime/vm/commonjs-executor.ts:380-398, 500-521` |
| P-5 | vm workers run with `--experimental-vm-modules` and set `--no-compilation-cache`, because "V8's isolate-level compilation cache keeps evaluated `vm.SourceTextModule`s ... alive" | M | `node/pools/workers/vmThreadsWorker.ts:12`; `runtime/workers/vm.ts:197-210` |
| P-6 | Global lookups in a contextified context: a loop of 2e6 lookups takes 1822 ms against 29 ms in the main realm (about 60x); `DONT_CONTEXTIFY` 31 ms | M | `bench/micro-global.mjs`, n 9, load about 40 (r1 §3.5) |
| P-7 | The vmThreads heap grows about 8 MB per file and drops at a major GC. maxRSS: vmThreads 1132 MB (4 workers in one process), threads with isolation 322 MB | M | `--logHeapUsage`; `/usr/bin/time -l` (r1 §3.6) |
| P-8 | A forced recycle (`--vmMemoryLimit=150MB`, 4 recycles) raised the in-process time to about 1208 ms (vmThreads) and 1052 ms (vmForks), from 766 and 858 ms; each recycle drops the worker caches. Higher load, so the gap is approximate | M | r1 §3.6 |
| P-9 | Upstream leak fix: open module runners, non-configurable globals, closures of `onCancel` and of cleanup hooks, per-file `importModuleDynamically` and `initializeImportMeta` closures, and the V8 compilation cache kept every finished file alive: 40-55 MB per file before; one large suite went from 487 s to 235 s (vmThreads) | M | https://github.com/vitest-dev/vitest/pull/10854 (merged 2026-08-07, v5.0.0) |
| P-10 | A vmThreads recycle: "5-6 workers blocked in `Isolate::Deinit` -> `MarkCompact` for 15+ seconds each"; the same suite took 130 s with vmForks and 235 s with vmThreads | M | https://github.com/vitest-dev/vitest/pull/10855 (merged 2026-08-04) |
| P-11 | Docs: vm pools "leak memory", ESM in vm is not stable, "There is no API in Node.js that clears that cache", global access is slower, and "Vitest team cannot fix any of the issues on our side" | M | `docs/config/pool.md:26, 61-64`; https://vitest.dev/config/pool |

### 2.6 Maintainer words and history (M)

- "The fastest way to run tests is still using only `--threads --isolate=false`" (maintainer, 2023-08-02) and "VM has terrible support for ESM" (2022-07-15). User data in the same issue: 90.7 s against 17.1 s with `--isolate=false`; a 2023 benchmark (Vitest 0.34.1) found default Vitest 11.5x slower than Bun and `isolate=false` 1.37x slower. https://github.com/vitest-dev/vitest/issues/579
- The vm pool came in Vitest 0.34 (https://github.com/vitest-dev/vitest/pull/3203, merged 2023-08-01). The PR named its limits: "`vm` has a notable memory leak problem", "Vm is not very good with ESM".
- Docs at v5.1.2: isolation "greatly increases test times"; "Prefer `isolate: false` with `threads` if the tests tolerate shared state: it is the fastest option" (`docs/guide/improving-performance.md:34, 128`; https://vitest.dev/guide/improving-performance).
- Vitest 5 work on this cost: reuse compiled code across vm contexts and prewarm the graph (#10744), warm modules in one round-trip and the node compile cache (#10708, #10742), and in 5.1.0 cached setup and mock resolves in reused workers (#11760). https://github.com/vitest-dev/vitest/releases/tag/v5.0.0, https://github.com/vitest-dev/vitest/releases/tag/v5.1.0

## 3. How Bun runs test files and what it gives up (bun 1.4.5); Jest 30.5.2

### 3.1 The model

```
 bun test (default)           bun test --isolate                 bun test --parallel=N (implies --isolate)
 one process, one JSC VM      one process, one JSC VM            1 coordinator + up to N worker processes
 ONE global, ONE registry     a NEW global + registry per file   a NEW global per file in each worker
 preloads run once            preloads run again for each file   (--no-isolate: one global per worker)
 JIT code kept                JIT code dropped for each file     files sorted by path, so caches stay hot
                              kept: transpiled source + module
                              info (Bun's per-VM cache) and
                              bytecode (JSC's per-VM code cache)
                              module records dropped with the
                              old registry
```

| # | Fact | Mark | Source |
|---|---|---|---|
| B-1 | The default is one process, one global and one module registry for all files; `--isolate` is opt-in | M | `src/runtime/cli/Arguments.rs:1966-1967`; `docs/test/parallel.mdx:85`; `bun test --help` |
| B-2 | `--parallel` implies `--isolate`; the coordinator spawns workers lazily and gives a worker files sorted by path | M | `Arguments.rs:1969-1992`; `src/runtime/cli/test/parallel/runner.rs:83-91, 263-268` |
| B-3 | The swap makes a new `Zig::GlobalObject` on the same `JSC::VM`, clears the old registry and unprotects the old global: "JSC's CodeCache and Bun's RuntimeTranspilerCache are VM/process scoped and survive" | M | `src/jsc/bindings/ZigGlobalObject.cpp:714-790` |
| B-4 | Before the swap Bun stops workers, sockets and watchers, kills subprocesses, cancels all timers, and bumps a generation counter so that a late callback does not enter the dead realm. After it, Bun undoes `process.env` side effects (TZ, TLS, proxy) | M | `src/jsc/VirtualMachine.rs:6036-6141` |
| B-5 | A per-VM `IsolatedModuleCache` (path to transpiled source and module info), on only under `--isolate`; `BUN_FEATURE_FLAG_DISABLE_ISOLATION_SOURCE_CACHE` turns it off | M | `src/jsc/bindings/IsolatedModuleCache.h:13-46`; `VirtualMachine.rs:5806-5812` |
| B-6 | JSC's code cache is per VM and keyed by source text and flags, so unlinked bytecode is shared by all globals. Linked code and JIT code are per global, so JIT warm-up starts again for each file | M, D | WebKit `Source/JavaScriptCore/runtime/CodeCache.h:80, 223-244`, `parser/SourceCodeKey.h:68-133`; https://bun.com/docs/test/parallel |
| B-7 | `--isolate` and `--parallel` came in PR #29354 (merged 2026-04-17), experimental in v1.3.13. A maintainer said `--isolate` "may become the default in Bun v1.4"; it is still opt-in in 1.4.5 | M | https://github.com/oven-sh/bun/pull/29354; https://github.com/oven-sh/bun/issues/12823 |
| B-8 | A memory bug under `--isolate`: RSS grew 3.8-4.3 MB per file, about 13 GB at about 300 files. Strong roots in mock sets and plugin lists held every old global. Fixed by PR #39818 (2026-08-21). On 1.4.5: 81 / 85 / 89 MB at 25 / 50 / 100 files, about 0.1 MB per file | M | https://github.com/oven-sh/bun/issues/31771; https://github.com/oven-sh/bun/pull/39818; r2 §4d |
| B-9 | Only on Bun main, not in 1.4.5: `--isolate=modules` (one global, new module copies, JIT kept, global writes undone) and PR #44833 (mocks, spies, fake timers, stubEnv and stubGlobal removed at the end of each file). PR #44833's stated cost: one read of an import from a mocked module goes from 14 to 1,356 instructions; peak memory from 30 to 100 MB at 100 files x 300 imports. 1.4.5 refuses `--isolate=modules` | M | https://bun.com/docs/test/parallel.md (read 2026-12-06); https://github.com/oven-sh/bun/pull/44833; `bun test --isolate=modules` on 1.4.5 |

### 3.2 What Bun gives up

Default mode, leak probe on 1.4.5 (M r2 §3; `bench/r2/leak`; file A or C writes, file B or D runs next):

| State written by the earlier file | Default: the next file sees it | `--isolate` |
|---|---|---|
| `globalThis.__leak` | yes | no |
| `Array.prototype` patch | yes | no |
| a mutable export of a shared module | yes (count 1) | no (count 0) |
| `process.env` | yes | no |
| `mock.module('./target')`, then a static import in the next file | gets the mock | gets the real module |
| `spyOn(Math, 'random')` not restored | still a spy | not a spy |
| fake timers + `setSystemTime(2001)` | year 2001 | 2026 |
| `path.join = ...`, a property on `fs` | yes | no (fresh built-ins) |
| `setTimeout(cb, 50)` left pending | fires in the next file | cancelled |

- Users report this: `mock.module()` "mutates a process-global registry that is never reset between test files" (https://github.com/oven-sh/bun/issues/31316); a mock in file A reaches a static import of file B, closed as documented (https://github.com/oven-sh/bun/issues/43674); "mocked modules should be scoped to the file", 66 thumbs-up (https://github.com/oven-sh/bun/issues/12823) (M).
- Under `--isolate`: JIT warm-up starts again (+0.8 ms per file on a 7 ms hot loop, about 12%; D r2 §4c); preloads run again for each file (M `src/runtime/jsc_hooks.rs:880-892`); some process state is not reset, such as the fetch keep-alive pool (M PR #29354).
- In Bun's `node:vm`, a `var` global of a contextified context and the sandbox drift apart: after `var g = 0` and 10 increments, `ctx.g` is 1 (node and deno: 10); an outside write `ctx.g = 100` is not seen inside (M r3 §5.8, `bench/engines/semantics.cjs`). This is how Bun's var access in vm costs about 1 ns where node pays 250-720 ns (D).

### 3.3 The same sample on Bun, Vitest and Jest

Project `bench/r2/v`: the R1 sample shape. t-start = 1 file, 1 trivial test; t-empty = 100 trivial files; t-imp = 100 files that import the whole graph; t-full = 100 files x 5 tests. 4 workers at most. `hyperfine -N --warmup 1 --runs 5` (load 7-10); t-full interleaved, 5 rounds (load 8-27) (M r2 §4).

| Mode | t-start | t-empty | t-imp | t-full |
|---|---|---|---|---|
| bun default | 30 | 31 | 67 (61-68) | 88 (86-212) |
| bun `--isolate` | 27 | 41 | 926 (917-932) | 1061 (1020-2359) |
| bun `--parallel=4` | 28 | 49 | 331 (323-342) | 349 (328-691) |
| bun `--parallel=4 --no-isolate` | 30 | 41 | 95 (92-97) | 104 (94-188) |
| vitest forks 4w (default) | 227 | 1909 (1793-1952) | 4188 (3774-4716) | 3434 (3181-5884) |
| vitest forks 4w `--no-isolate` | 229 | 301 | 446 (436-474) | 355 (328-600) |
| vitest threads 4w | 206 | 1405 | 3829 (3632-4393) | |
| vitest vmThreads 4w | 244 | 483 (454-533) | 1336 (1290-1408) | 1011 (948-2075) |
| vitest 1 worker | 225 | 5281 | 13118 (11962-14031) | 12062 (11524-20575) |
| vitest 1 worker `--no-isolate` | 210 | 308 | 463 (420-493) | 438 (396-1210) |
| jest `-w 4` | 251 | 417 | 1094 (1072-1324) | 1221 (1186-2671) |
| jest `--runInBand` | 249 | 763 | 2504 (2455-2554) | 2822 (2643-6637) |

Wall ms, median (min-max). Per isolated file (D r2 §4a: realm = (t-empty - t-start) / 99, import = (t-imp - t-empty) / 100), wall / CPU ms:

| Mode | Unit per file | Import per file |
|---|---|---|
| bun `--isolate` | 0.14 / 0.13 | 8.9 / 12.7 |
| jest `--runInBand` | 5.2 / 6.5 | 17.4 / 21.0 |
| vitest vmThreads 4w | 2.4 / 15.2 | 8.5 / 41.9 |
| vitest 1 worker | 51.1 / 59.8 | 78.4 / 113.7 |
| vitest forks 4w | 17.0 / 80.9 | 22.8 / 123.9 |
| bun default (shared) | 0.01 / 0.03 | 0.36 / 0.90 (the graph once, over 100 files) |

- Isolated / shared on t-full, at the same worker count (D, medians of `bench/r2/results/interleave-full-hot.json`): 1 process or worker, Bun `--isolate` 12x (1061 / 88) and Vitest 27.5x (12062 / 438); 4 workers, Bun `--parallel=4` 3.4x (349 / 104) and Vitest forks 9.7x (3434 / 355). So Vitest's ratio is 2-3x Bun's, and its CPU per isolated file is about 16x Bun's (205 against 13 ms: unit + import CPU in the table above). The fastest isolated mode, `bun --parallel=4`, took 349 ms; Vitest's default took 3434 ms (9.8x).
- Bun's per-VM source cache (M r2 §4d, load 8.7-25): `--isolate` on t-imp 1568 ms wall, 2111 ms CPU, 89 MB with the cache; 3436 ms, 10223 ms, 161 MB without it: 2.2x wall and 4.8x CPU. This run had a higher load than the table above (926 ms for the same command), so compare inside the run only.
- Bun per-file times (M, `--timings`, 5 runs): default, the first file 46 ms and each later file under 1 ms; `--isolate`, the first file 47 ms and each later file 13 ms.
- Bun's own published benchmark (2000 files, M4 Max, Vitest 4.1, Node 25.6): `bun test --parallel --no-isolate` 0.75 s, `bun test --parallel` 6.8 s, `bun test` 2.4 s, `vitest run` 133 s, `vitest run --no-isolate` 3.7 s, `jest` 19.1 s (M as published, vendor numbers; `docs/test/parallel.mdx:162-179`).
- Does compiled code survive a new realm? (M r2 §4b, a 1000 KB script, 7 reps.) node 26: a new `vm.Script` of the same source plus a run in a new context 7.8 ms, unique source 29.6 ms; `compileFunction` of the same source 3.4 ms, also with an `importModuleDynamically` function and no flag; unique 39.3 ms. A warm re-run in the same realm costs 0.65 ms. So the cold top-level run stays per realm: 5-12x the warm time (D). bun: `createContext` 0.03 ms; `vm.Script` of the same source 3.6 ms against 13.0 ms unique; `compileFunction` 9.3 against 19.7 ms (only partly cached).

### 3.4 Jest 30.5.2 as a second reference

| # | Fact | Mark | Source |
|---|---|---|---|
| J-1 | Each test file gets a new vm context (over a Proxy global that records added properties and deletes them at teardown) and a new Runtime with new module Maps, in a reused worker process | M | `packages/jest-environment-node/src/index.ts:99-115, 248-323`; `packages/jest-runner/src/runTest.ts:113-114, 158-207`; `packages/jest-runtime/src/internals/ModuleRegistries.ts:27-55` |
| J-2 | Each module is compiled with `vm.compileFunction(..., { parsingContext, importModuleDynamically })` in the file's context | M | `packages/jest-runtime/src/internals/ModuleExecutor.ts:196-233` |
| J-3 | Node core modules come from the outer realm and are shared, so `instanceof` fails across realms: issue open since 2017, 119 thumbs-up; maintainer: "we want to sandbox every test" | M | `cjsRequire.ts:215-230`; https://github.com/jestjs/jest/issues/2549 |
| J-4 | The framework (jest-circus, @jest/expect, snapshot code) loads into each file's context | M | `packages/jest-circus/src/legacy-code-todo-rewrite/jestAdapter.ts:25-31`; `jestAdapterInit.ts:8-34` |
| J-5 | On node 16.11 to 21.0, `importModuleDynamically` host options made every compile miss V8's cache (heap about 2.9 GB); fixed in node 21.1, 20.10 and 18.20 | M | https://github.com/jestjs/jest/issues/11956; https://joyeecheung.github.io/blog/2023/12/31/fixing-nodejs-vm-apis-4 |
| J-6 | Jest 30 deletes properties of global objects at teardown. Before this fix, one test file's jest-circus state leaked about 25 MB; after the global cleanup "The leak has been reduced dramatically" (no number given), and "there's still some leaking source code" | M | https://github.com/jestjs/jest/pull/15215 (merged 2025-05-25) |

## 4. The engine level

### 4.1 V8 and node: making a context (node v26.14.0, V8 14.6)

| # | Fact | Mark | Source |
|---|---|---|---|
| N-1 | `vm.createContext({})` = `Context::FromSnapshot(kNodeVMContextIndex)` with the interceptor global template; `DONT_CONTEXTIFY` = `Context::New` with no template. Primordials are not made for vm contexts | M | `src/node_contextify.cc:142-168, 238-281`; `src/api/environment.cc:934-957` |
| N-2 | V8 reads about 65 KB of snapshot per context: 0.146 ms (contextified), 0.139 ms (`DONT_CONTEXTIFY`); session 2: 0.108 / 0.107 ms. That is about 80% of `createContext` | M, D | `node --profile-deserialization` (r3 §1.1, §5.7) |
| N-3 | One unit, us and KB of heap: node 171.6 / 164.6; bun 34.5 / 53.3; deno 147.1 / 161.5; QuickJS `JS_NewContext` 44.8 / 59.3 (session 2: 163.5, 31.9, 159.0, 42.2 us) | M | `bench/engines/ctx.cjs` (r3 §5.1) |
| N-4 | `DONT_CONTEXTIFY` does not make a context cheaper to make: 183.8 against 171.6 us (session 2: 161.6 against 163.5) | M | r3 §5.1 |
| N-5 | ShadowRealm: node 3,348 us and 1,388 KB (not from a snapshot: it runs bootstrap JS); bun 30.4 us and 70.5 KB; deno throws "Not supported" | M | `src/node_shadow_realm.cc:20-36, 77-84, 139-171` (r3 §5.1) |
| N-6 | The isolation ladder, node / bun / deno: vm context 0.140 / 0.023 / 0.126 ms; Worker 4.41 / 4.66 / 6.91 ms; spawn `-e 0` 21.7 / 5.08 / 17.2 ms | M | `bench/engines/iso.cjs` (r3 §5.4) |

### 4.2 The contextify interceptors and `DONT_CONTEXTIFY`

- A contextified global has 7 named and 7 indexed interceptor callbacks. The getter reads the sandbox, then the global proxy: a C++ call and two lookups for each builtin read. The setter does two attribute lookups, a `Set` and descriptor checks (M `src/node_contextify.cc:196-236, 559-661`).
- ns per loop iteration (M r3 §5.2, `bench/engines/global.cjs`; median of 5 processes):

| Runtime, where | Builtin read (`Math`) | Global write | Top-level `var` loop |
|---|---|---|---|
| node main | 0.62 | 0.33 | 1.00 |
| node contextified | **56.7** | **253.5** | **720.8** |
| node `DONT_CONTEXTIFY` | 0.64 | 0.32 | 1.00 |
| bun contextified | 11.7 | 0.81 | 0.93 |
| bun `DONT_CONTEXTIFY` | 9.9 | 0.23 | 0.67 |
| deno contextified | 66.1 | 264.9 | 673.9 |

- On one lodash init the tax is about 0.5 ms, about 15%: run 3.29 ms contextified against 2.79 ms `DONT_CONTEXTIFY` (D r3 §5.6).
- `DONT_CONTEXTIFY` came in node v22.8.0 and v20.18.0 (https://github.com/nodejs/node/pull/54394, merged 2024-08-29). A PR to make `createContext()` with no argument use it (semver-major) was closed unmerged on 2026-08-27 (https://github.com/nodejs/node/pull/62459), so v26.14.0 still contextifies (`lib/vm.js:226`). The issue on slow global access was closed as not planned on 2026-08-09: "V8's global proxy design forces the embedder to indirect through c++ for every lookup" (https://github.com/nodejs/node/issues/31658) (M).
- deno 2.6.1 uses the same 7 + 7 interceptors, and `createContext(DONT_CONTEXTIFY)` throws `ERR_INVALID_ARG_TYPE` (M https://raw.githubusercontent.com/denoland/deno/v2.6.1/ext/node/ops/vm.rs; `bench/engines/probe.cjs`).
- Vitest's vm pools use the contextified form (P-2), so their test code pays this tax on every global name that V8 does not cache (D).

### 4.3 Code sharing across contexts

- V8's script compile cache is per isolate. Its key: source, script name, line and column offset, origin options, wrapped arguments, and the host-defined options compared element by element (M `deps/v8/src/objects/compilation-cache-table.cc:211-288`).
- A `vm.Script` holds an `UnboundScript`; each run binds it with `BindToCurrentContext`, a new `JSFunction` over the same `SharedFunctionInfo` (M `src/node_contextify.cc:1062, 1263`; `deps/v8/src/api/api.cc:1886-1895`). Later contexts start with the Sparkplug code on the shared SFI but without TurboFan code, and tier up again: the first 20k calls take 2.26 ms in context 0 and 1.74 ms in later contexts (session 2: 1.48 and 1.07) (M `bench/engines/tierup.cjs`, `--allow-natives-syntax`). D: bytecode and baseline code are shared; feedback and optimized code are per context.
- An `importModuleDynamically` function together with `--experimental-vm-modules` gives each script a new Symbol as its host-defined option, so the isolate cache never hits (lodash compile 2.28 ms every time) (M `lib/internal/vm.js:60-89`; `module.cjs` mode `hdo`). Without the flag (Jest's usual case) the symbol is constant and the cache hits (3.4 = 3.4 ms, r2 §4b). D: Vitest's vm workers run with the flag (P-5), so Vitest keeps its own `vm.Script` per module (P-3).
- In V8 14.6, `vm.compileFunction` uses the isolate cache: 0.003 ms with the same file name after the first 2.1 ms; 1.6-2.0 ms with a new file name each time (M `deps/v8/src/codegen/compiler.cc:4165`; `bench/engines/cfn.cjs`).
- lodash 4.17.21 (544 KB) in 20 fresh contexts, total ms, node / bun / deno (M r3 §5.6): new source text 7.37 / 7.05 / 7.56; same text, new file name 6.56 / **2.06** / 6.70; one Script reused 3.57 / 2.17 / 3.59; cachedData 4.12 / 2.33 / 4.13. D: with nothing cached the three engines cost about the same; the caches and the global hook make the gap. cachedData cuts the V8 compile from 2.4 to 0.33 ms, but the run stays about 3.4 ms.
- Heap kept per context with lodash: node 432 KB with a shared compile against 1,167 KB with its own; bun 747 against 766 KB (M r3 §5.5).

### 4.4 Leaks and what pins a context

- The old node leak (v16 to v21): `compileFunction` kept a numeric id in its host options, a native entry in an id map and a strong `v8::Global`; V8 could not see the cycle. The fix uses a Symbol as the host option and a WeakMap keyed by it (M https://joyeecheung.github.io/blog/2023/12/30/fixing-nodejs-vm-apis-1, https://github.com/nodejs/node/pull/48510).
- node 26.14.0 keeps every context that evaluated a `vm.SourceTextModule`: 50 of 50 alive after 6 full GCs, 232.6 KB per context (2 modules: about 299 KB), contextified or `DONT_CONTEXTIFY`. Contexts that ran only `vm.Script` are freed (0 of 50). bun 1.4.5 frees them (1 of 50 left) (M r3 §1.5, `bench/engines/leak.cjs`).
- **New in this round (M).** The same probe with `--no-compilation-cache`: 0 of 50 alive, 2.8 KB per context, in 5 of 5 runs, for 1 module (contextified) and for 2 modules (`DONT_CONTEXTIFY`). Without the flag: 50 of 50, 232.7 and 299 KB, 5 of 5 runs. Command: `node --expose-gc --experimental-vm-modules [--no-compilation-cache] leak.cjs ctx 1 stm 50` (and `dont 2 stm 50`); raw lines: `bench/engines/results/leak-nocc.jsonl`. So V8's isolate compilation cache holds the context, as the Vitest comment says (P-5); `ModuleWrap` does not. This closes the first open item of r3. D: an engine code cache must hold nothing of a realm.
- Vitest's comment that node "never collects a vm context in which multiple scripts installed closures" does not reproduce with `vm.Script` on node 26.14.0: 0 of 50 alive, also with a CommonJS wrapper that captures an outer `require` (M r3 §6.3).

### 4.5 JSC (Bun)

- `JSGlobalObject` builds most intrinsics on first use: 174 `initLater` calls, 95 `LazyProperty` / `LazyClassStructure` members, and a static table of entries made on first use (M WebKit `Source/JavaScriptCore/runtime/JSGlobalObject.cpp:699-750`; `JSGlobalObject.h`). D: this is why a JSC global costs 35 us and 53 KB.
- The code cache key is the source text, the parse flags and the URL host, not the file path; the working set is about 16 MB or 2,000 entries (M `parser/SourceCodeKey.h:77-121`; `runtime/CodeCache.cpp:153-175`; `runtime/CodeCache.h:183-185`). Bun compiles lodash under a new file name in 0.007 ms (M r3 §5.6).
- Bun's vm global (`NodeVMGlobalObject`, a plain `JSGlobalObject` subclass) sets `OverridesGetOwnPropertySlot`, `OverridesPut` and `ProhibitsPropertyCaching` and looks in the sandbox first. A builtin read costs 11.7 ns contextified and 9.9 ns with `DONT_CONTEXTIFY`, against 0.56 ns in the main global (M Bun `src/jsc/bindings/NodeVM.h:102-131`, `NodeVM.cpp:952-1060, 1248-1393`; r3 §5.2).
- A shared compile saves little memory per context in JSC (747 against 766 KB, M r3 §5.5, `module.cjs ... retain`). Cause G: linked code blocks are per global.
- Upstream WebKit removed ShadowRealm on 2026-10-13 (commit d5f13fa851de, https://bugs.webkit.org/show_bug.cgi?id=327263): its prototype, structure and constructor were made eagerly in `JSGlobalObject::init`, "so every realm paid" for them. Bun 1.4.5's fork still ships it (M: `bun -e 'console.log(typeof ShadowRealm)'` prints `function`; Bun `src/jsc/bindings/NodeVM.cpp:1006` lists `deriveShadowRealmGlobalObject`).

### 4.6 QuickJS (2026-06-04)

- `JS_NewContext` builds every intrinsic group eagerly from C, with no snapshot: 44.8 us and 59.3 KB (`JS_NewContextRaw` 6.1 us, 13.1 KB). Atoms and shapes live in the runtime and all contexts share them (M `quickjs.c:2651-2710`; `bench/engines/qjs/qjs_ctx_bench.c`).
- lodash in a new context: 19.5 ms cold (compile 11.7, run 7.6); from saved bytecode, load 0.42 ms and run 8.3 ms (M r3 §4).

### 4.7 Why Bun pays less (D, r3 §6.2)

| Item | node 26.14.0 | bun 1.4.5 | Ratio |
|---|---|---|---|
| The runner's default | Vitest: a process per file | no isolation | the main gap (section 3.3) |
| Make a vm context | 172 us, 165 KB | 35 us, 53 KB | about 5x, 3x |
| Spawn a process | 21.7 ms | 5.1 ms | about 4x |
| Same text under a new path | miss (the name is in V8's key) | hit (text-only key) | about 3x on lodash |
| Builtin read in vm | 57 ns | 12 ns | about 5x |
| `var` write in vm | 254 ns | 0.8 ns (not kept in sync) | about 300x |
| Fresh compile + run, nothing cached | 7.4 ms | 7.1 ms | about the same |

D: the largest gap is the runner's choice, not the engine. With isolation on, Bun still pays 12x its shared time in one process and 3.4x with 4 workers; Vitest pays 27.5x with 1 worker and 9.7x with 4, so 2-3x Bun's ratio at the same worker count (section 3.3).

## 5. ep9 today

### 5.1 How ep9 makes a realm (ce663683)

```
 Isolate::new                                   realm::create (Cx::create_realm)
   builtin FunctionInfos: one set per isolate     blank the 34 realm roots + 131 intrinsic slots
   realm::init -> init_core(first)                init_core(not first): REALM record, core intrinsics,
   realm::install                                   global, lexical record
                                                  install(): every non-lazy builtin function object,
                                                    eagerly; then switch back to the caller's realm
```

| # | Fact | Mark | Source |
|---|---|---|---|
| E-1 | `realm::create` builds the new realm in the current-realm roots and installs the function object of every definition of every non-lazy builtin module, in each realm | M | `crates/ep9_vm/src/realm.rs:251-284`; `crates/ep9_vm/src/builtins.rs:2035-2053` |
| E-2 | 3 lazy groups: Temporal, Intl and the TypedArray group (16 keys). The first use of the TypedArray group in a new context costs about 26 us | M, D | `builtins.rs:2350-2371`; r4 §7.1 (`ctx_lazy` - `ctx_run`) |
| E-3 | Per isolate: heap, atoms, symbols, builtin FunctionInfos, loaded units, one job queue. Per realm: the REALM record (global, lexical record, 164 intrinsics, templates, module map), the fuse block, all builtin function objects | M | `builtins.rs:1797-1805`; `realm.rs:35-40, 125-180`; `crates/ep9_vm/src/module.rs:71-73` |
| E-4 | "The current realm is the roots" (V8-A10): `switch` loads all 164 intrinsics and clears the function shape caches (its doc says "About 68 stores"). A call of a bytecode function of another realm runs nested in Rust | M | `realm.rs:42-58, 286-312` |
| E-5 | "Feedback vectors belong to one FunctionInfo, whose functions are all of one realm" | M | `realm.rs:63-64` |
| E-6 | `builtins::existing_function` knows the first realm's builtins only, so the identity fast paths (for-of and spread iterators, `instanceof`, regexp, fuses, the instance IC) take the spec steps in every later realm | M | `realm.rs:69-70`; `builtins.rs:1998-2007` |
| E-7 | A new context holds 954 objects, 881 functions and 67 own global keys on ep9; 1072, 982 and 68 on node | M | `vmctx.cjs census` (r4 §2) |

### 5.2 `node:vm` at 2e4332f8

```
 vm.createContext(S)                         runInContext(code, S)
   makeContext(): create_realm + 23 no-op      compile -> a unit table id (vm.rs)
     console methods                           enter: a forwarder per own key of S; walk all keys of S
   evaluate(pair maker) in the new realm       run(id, G): clone the unit, load it, run it in G
     (one compile + one unit load)             exit: walk the own keys of G (about 67) + forwarders;
   G.__proto__ = Proxy(S, then Object.proto)     copy var/function to S
```

| # | Fact | Mark | Source |
|---|---|---|---|
| M-1 | A context is a realm: `create_realm` plus V8's no-op console (23 methods) | M | `crates/ep9_rt/src/node/vm.rs@2e4332f8:79-106, 174-196` |
| M-2 | No interceptors. An own key of S becomes a forwarder accessor on G that calls the main realm's `Reflect.get` / `Reflect.set`; any other name goes through a Proxy that is G's prototype; `var`, `function` and `defineProperty` are copied G to S on exit and S to G on entry | M | `crates/ep9_rt/src/node/lib/vm.js@2e4332f8:43-53, 299-324` |
| M-3 | `createContext` compiles and runs the pair maker in each new realm | M | `vm.js@2e4332f8:360-363` |
| M-4 | `enter` walks all own keys of S; `exit` walks the forwarders and all own keys of G, on every run | M | `vm.js@2e4332f8:391-419, 464-494` |
| M-5 | A Script is one compile and one table id. Each run deep-clones the unit and loads a new `LoadedUnit` (new FunctionInfos, feedback, root ranges) that is never freed (route RT-UNIT-FREE) | M | `vm.rs@2e4332f8:34-38, 108-133`; `crates/ep9_bytecode/src/unit.rs:887-905`; `crates/ep9_vm/src/unit.rs:1-10, 149-165` |
| M-6 | Refused: `timeout`, `breakOnSigint`, `microtaskMode: 'afterEvaluate'`, `codeGeneration.strings: false`. Not built: cachedData, `measureMemory`, the `vm.Module` classes | M | `vm.js@2e4332f8:61-71` |
| M-7 | The `node:*` modules with a body at 2e4332f8: process, path (and `path/posix`, `path/win32`), events, os, fs, module, timers, console, vm. Any other built-in id, `worker_threads` and `child_process` among them, fails to load ("ep9_rt has no body for it yet") | M | `crates/ep9_rt/src/node/mod.rs@2e4332f8:164-172`; `crates/ep9_rt/src/module/mod.rs@2e4332f8:265-269`; `crates/ep9_rt/src/module/builtin.rs@2e4332f8:11, 59` |

### 5.3 Units, the loader and the module graph (ce663683)

- One host module graph per runtime (Rust data); one VM module map per realm: "a name loads once per realm" (M `crates/ep9_rt/src/module/mod.rs:76-88`; `crates/ep9_vm/src/module.rs:71-73`).
- `Hooks::load` reads and compiles a file on each VM load request, with no unit cache (M `module/mod.rs:367-392`). D: N realms that import one module compile it N times.
- The CommonJS cache is a JS object of the main realm (M `crates/ep9_rt/src/module/cjs.rs:7-14, 194`).
- Compile is eager (L0). L1 lazy compile has only its frame (C3-a); the lazy path (C3-b) is on the switch path list (M `crates/ep9_frontend/src/lazy.rs:1-2`; `docs/plan/01-front-end.md:176-182`). The code cache has `to_bytes` / `from_bytes` (M `crates/ep9_bytecode/src/serialize.rs@ce663683:465, 530`), but no key, no cache folder and no hit path (D: `git grep -n -i "code.cache" ce663683 -- crates` finds doc lines only, and `crates/ep9_rt/src/module/graph.rs@ce663683:36-38` says the A1 code-cache key "will read" the import edges).

### 5.4 The snapshot plan

- The C1-a format v1 holds one root table and one realm's 164 intrinsics. The C1-b loader reads it once at isolate start (M `crates/ep9_unit/src/snapshot.rs@5ec46451:7-48, 101`).
- D: a realm clone needs a per-realm section (FORMAT_VERSION 2) or a template realm copied in memory. Builtin FunctionInfos are already per isolate, so a clone copies cells only.
- C1-b is on the switch path list; C1 as a whole (C1-a and C1-b) is sized 12-25 agent-days (G in [R31](31-m2-month16-lanes.md)'s scout, `docs/research/artifacts/31-m2-month16-lanes/m4core/scout.md:24`).

### 5.5 Measured: ep9rt (release build of 2e4332f8) against node v26.14.0

`bench/r4/vmctx.cjs`, 7 process runs per row (30 for process start), median (min-max) (M r4 §7):

| Operation | ep9rt | node v26.14.0 |
|---|---|---|
| `createContext(DONT_CONTEXTIFY)`: a bare realm | **74.9 us** (71.9-79.5) | 150.6 us (148.3-156.3) |
| `createContext({})` | 114.3 us (112.3-121.6) | 150.9 us (140.7-158.7) |
| `Script#runInContext('x = 1')`, one context | 10.2 us (9.6-12.1) | 1.3 us (1.0-1.7) |
| `runInContext(code)`, one context | 25.3 us (24.4-26.7) | 1.9 us (1.8-2.2) |
| new context + `runInContext` of a 9,643 B script | 878.1 us (840.4-930.6) | 258.0 us (228.5-270.3) |
| one Script of that script, a new context per run | 275.8 us (260.8-313.3) | 252.9 us (224.6-264.8) |
| compile only, unique source | **684.2 us** (649.5-699.1) | 78.0 us (77.1-83.0) |
| compile + run, unique source | 790.2 us (732.8-822.4) | 458.0 us (446.6-487.2) |
| a call from context code to a main-realm function | **465.9 ns** | 5.0 ns |
| a same-realm call | 6.1-6.6 ns | 4.4-4.5 ns |
| a sandbox key read from context code | **537.9 ns** | 36.3 ns |
| a context-own `var` read | 19.6 ns | 36.7 ns |
| an emulated context-realm forwarder (`return S0.K`) | 48.9 ns | 67.6 ns |
| hot loop (for-of, spread, `instanceof`), 2nd realm / main | 1.54x | 1.88x |
| control loop, 2nd realm / main | 1.07x | 1.75x |
| process start, empty `.cjs` | 4.86 ms (4.45-7.18), 7.1 MiB | 32.92 ms (30.32-44.49), 50.3 MiB |
| process start with `require('node:vm')` | 8.16 ms: +3.3 ms (vm.js is compiled from source at first use) | 34.07 ms: +1.15 ms |

Memory (M r4 §7.2): ep9 keeps about 140 KB per run of the 9.6 KB script (RSS 31.7 / 89.5 / 298.8 MiB at N = 100 / 500 / 2000; node 55.0 / 60.7 / 71.7), about 2 KB per run of `x = 1`, and about 15 KB per sandboxed context. Bare realms are freed: 22 / 42 / 63 MiB at N = 500 / 3000 / 10000, about 69 us each.

### 5.6 What this means for a test runner on ep9 (D)

- Making a realm is not the problem: 75 us, half of node's 151 us.
- With one Script reused, ep9's cost per context for the 9.6 KB script is close to node's (275.8 against 252.9 us). Without it, ep9 compiles again each time (878.1 against 258.0 us), because it has no compile cache.
- Vitest's vm pattern (one Script per module, run in each new context, P-3) on ep9 today clones and loads a unit per module per file and never frees it. That keeps about 140 KB per 9.6 KB of source per file, so a 2 MB graph keeps about 29 MB per file (D r4 §8; G for other scripts: one script measured, about 15 bytes kept per source byte).
- Vitest's runner and expect live in the context realm (P-4). Host `process`, `setImmediate` and the node built-in modules come from the main realm, and `process` and `setImmediate` sit on the sandbox (P-2). On ep9 today each call from test code into a host function is a cross-realm call (466 ns), and each read of a sandbox key is 538 ns.
- In process-per-file mode, ep9 starts in 4.9 ms (node 32.9 ms), but compile is eager and uncached: 684 against 78 us per 9.6 KB. G: for a large graph the compile dominates (one script size was measured).
- Vitest cannot run on ep9rt at 2e4332f8. The vm pools need `vm.SourceTextModule`, `vm.SyntheticModule` and an `importModuleDynamically` function (M Vitest `runtime/vm/utils.ts:52-53`, `runtime/vm/commonjs-executor.ts:147-150, 386, 426`; M-6); the threads and forks pools need `worker_threads` and `child_process` (M-7).

## 6. ep9 levers, ranked by gain per cost

- **Switch list.** "on" = the change touches a path on the switch path list (`crates/ep9_vm`, `crates/ep9_bytecode`, `crates/ep9_frontend/src/bytecodegen`, `crates/ep9_heap`, `crates/ep9_platform`, `Cargo.lock`, `.cargo`, `rust-toolchain.toml`, the oxc pin and patches; the path list of "Which read is a switch read" in row M15-PRE-SWITCH of the [decisions log](../decisions-log.md)). Such a PR merges only in the window after a gate read with 0 changed handlers, else it is a car (DL RD-7). "off" = it merges on green CI and review (RD-7). `crates/ep9_rt` has its own workspace and is off the list ([R31](31-m2-month16-lanes.md) R-b).
- **Cost.** S = days, M = 1-3 weeks, L = weeks and an ADR (G). The sizes C3 8-14 and C1 12-25 agent-days are G in R31's scout (`docs/research/artifacts/31-m2-month16-lanes/m4core/scout.md:24, 26`). A1 8-15 agent-days is G from the M4 map (a working file, not in the repo).
- **Route names.** Names marked "new" are proposals of this report. RT-UNIT-FREE is named in the `vm.rs` doc at 2e4332f8 (line 38); RT-VM-INTERCEPT is the name r4 §8 uses (from the rt-vm handoff, not in the repo).

| Rank | Route | What | Gain (mark) | Cost | Lane | Switch list | Needs, limits |
|---|---|---|---|---|---|---|---|
| 1 | **RT-VM-FAST-CONTEXT** (new) | In vm.js and vm.rs only: (a) the forwarder becomes a getter of the context realm that does a plain `S[k]`, with a sloppy setter; (b) compile the pair maker once per runtime; (c) skip the enter and exit walks when S and G did not change since the last exit (a change count) | (a) a sandbox read 538 to about 49 ns (M, emulated); (b) a part of the 39 us sandbox setup (D); (c) a part of the 10.2 us base per run (G) | S | L5 | off | Keeps Codex rt-vm finding 4 (no main-realm function on G). (b) saves the compile only: the unit load per realm stays until rank 3 (M-5) |
| 2 | **RT-VM-UNIT-CACHE** (new) | A compiled-unit cache in ep9_rt, keyed by source text, file name, line and column offset and kind, for vm compiles, `Hooks::load` and the CommonJS loader. The import() policy and every realm value stay out of the key and the value | About 600 us per repeat of the 9.6 KB script (M: 878.1 against 275.8 us); N realms x M modules give M compiles, not N x M (D) | S-M | L5 | off | Each hit still clones and loads a unit (about 140 KB kept per run) until rank 3. A cache that holds a realm object pins the realm (section 4.4) |
| 3 | **VM-UNIT-SHARE** (new; includes RT-UNIT-FREE) | Load a verified unit once per isolate. Share its FunctionInfos, bytecode and constants across runs and realms; keep feedback per realm (or per closure). Free a loaded unit and its root ranges when nothing holds it | The 140 KB kept per run (M slope) falls to 0 once the last user dies; no clone or load per run (G: its share of the 276 us); the gate for any long-lived realm-per-file worker (D) | L | L4 CORE (`ep9_vm`), asked by L5 | on | A new feedback rule (E-5) needs an ADR. V8 splits the same way: bytecode on the shared SFI, feedback and optimized code per context (section 4.3) |
| 4 | C3-b (L1 lazy compile, an existing M4 item) | Compile a function at its first call | First compile 684 us per 9.6 KB against V8's 78 us (M r4 §7.1; V8 compiles a function at its first call, r3 §1.4). It helps the first file of each worker and every file in process-per-file mode (D) | 8-14 agent-days | L4 CORE | C3-a off, C3-b on | The Frozen H04 line "every function compiles eagerly (L0)" (`docs/adr/H04-lazy-compile-contract.md:5`) |
| 5 | **VM-REALM-IDENTITY** (new) | Builtin identity per realm, by FunctionInfo or builtin id, not by the first realm's function object | A hot loop in a 2nd realm 1.54x to about 1.07x (D) | M | L4 CORE (`ep9_vm`) | on | none |
| 6 | **RT-VM-MODULES** (new) | `vm.SourceTextModule`, `vm.SyntheticModule`, an `importModuleDynamically` function per script | No gain by itself: the gate for Vitest's vm pools on ep9rt (section 5.6) | M-L | L5, with the H40 hooks HH-3 (synthetic modules) and HH-8 (host data slot) | vm.js off; the hooks on | A module record of a realm must not be held by any isolate cache (section 4.4) |
| 7 | A1 code cache (an existing AOT item) | Units on disk, with a key and a hit path | Process-per-file mode: compile per process becomes a load (D). V8 cachedData cut a compile 2.4 to 0.33 ms; QuickJS bytecode 11.7 to 0.42 ms (M r3) | 8-15 agent-days (G, the M4 map) | L6 AOT | off | `NODE_COMPILE_CACHE` did not cut Vitest's wall time (section 2.4): the load must stay lazy (G) |
| 8 | **RT-VM-PLAIN-GLOBAL** (new) | An ordinary-global context mode for `vm.createContext()` with no argument (Vitest's call, P-2). The runtime makes S itself, so S can be an object that forwards to G, and G's names stay plain data properties. Context code (the hot side) then reads ordinary globals | A sandbox-key read in context from 538 ns to near a context-own read, 19.6 ns (D); no enter or exit walk for such a context (D) | M (G) | L5, with an `ep9_vm` object kind | the object kind on; a Proxy form in vm.js is off but `util.types.isProxy(ctx)` would say true (G) | node keeps the contextified form for this call (PR #62459 closed); ep9 must keep node's visible behaviour (G) |
| 9 | **VM-REALM-SWITCH** (new) | A cheap realm switch: intrinsics read through the REALM record (one pointer), and a cross-realm call as a frame push | A cross-realm call from 466 ns to about 6 ns (G); sandbox reads and host calls from a context get cheaper (D) | L | L4 CORE (`ep9_vm`) | on | A rewrite of V8-A10 "the current realm is the roots": an ADR |
| 10 | **VM-REALM-LAZY** / **VM-REALM-SNAPSHOT** (new) | More lazy builtin groups per realm, or a template realm / a C1 realm section (FORMAT_VERSION 2) | At most 75 us per realm (D); ep9 is already at half of node's 151 us | M / L (C1 12-25 agent-days) | L4 CORE / L4 C1 | on | The lowest value for isolation |
| 11 | RT-VM-INTERCEPT (named in r4) | Named property hooks on G | No sync walks; fixes the gaps listed in vm.js (D) | L | L4 CORE (`ep9_vm`) | on | After ranks 1 and 8 it is mainly for node semantics, not speed (D) |
| 12 | **VM-REALM-FORK** (new, research) | Start each file from a copy of a realm taken after setup (a copy-on-write realm clone), or share frozen module instances across realms, or seed a new realm's feedback from another realm | Removes the module re-evaluation that every isolating runner still pays: Bun `--isolate` about 13 ms per file; 3-7 ms per lodash-size module (G) | research | L4 | n/a | Not checked in ep9's heap (G); no runner does this today (G) |

```
 the order per runner shape (D)

 realm per file, one long-lived worker            process per file
   1 RT-VM-FAST-CONTEXT   S, off                    4 C3-b lazy compile   on
   2 RT-VM-UNIT-CACHE     S-M, off                  7 A1 code cache       off
   3 VM-UNIT-SHARE        L, on, ADR  <- the gate     (ep9 already starts in 4.9 ms; node 32.9 ms)
   5 VM-REALM-IDENTITY    M, on
   9 VM-REALM-SWITCH      L, on, ADR
   6 RT-VM-MODULES        needed before Vitest's vm pools can run at all
```

What ep9 should not copy (D, sections 3-4):
- Bun's `var` shortcut in vm contexts: node semantics need the sync (r3 §5.8).
- Per-script host data in a compile-cache key: node's Symbol per script makes the cache miss every time (section 4.3).
- A cache entry or a VM table that holds a realm strongly: node's compilation cache pins SourceTextModule contexts (section 4.4); Bun's mock and plugin tables pinned every old global until PR #39818 (B-8). Hold realms weakly, and stop late callbacks with a generation counter (B-4).

## 7. Open points

1. No end-to-end ep9 number per test file: Vitest does not run on ep9rt at 2e4332f8 (section 5.6).
2. ep9: the split of the 75 us realm and of the 10.2 us base per run is not known (macOS `sample` gave no call graph). A profile on the arm64 VM is the next step.
3. ep9: the rank 1 (a) gain is measured by emulation only (48.9 ns); the real vm.js change needs an e2e run.
4. ep9: the share of the 140 KB per run that is the loaded unit and the share that is heap (no heap census).
5. ep9: compile cost was measured on one 9.6 KB script; how it scales to a large graph is G.
6. ep9: a context-own `var` read costs 19.6 ns and a main-realm global read 6.1 ns; the cause is not studied.
7. Bun main (`--isolate=modules`, PR #44833) is not measured: it needs a canary build.
8. Bun's `node:vm` `compileFunction` is only partly cached (9.3 against 19.7 ms); its source was not read.
9. JSC: why a shared compile saves little memory per context (747 against 766 KB) is G.
10. Mac only, on a shared machine (load 5-47): no Linux numbers, no jsdom rows, no `experimental.viteModuleRunner: false` rows; the cause of the slower import with `NODE_COMPILE_CACHE` is G.
11. `bun test --isolate` on t-imp read 926 ms in the matrix run (load 7-10) and 1568 ms in the extras run (load 8.7-25). This report compares rows inside one run only.
12. Owner calls (product, not settled here): which Vitest pool ep9 aims at first (the vm pools need rank 6; the default forks pool needs `child_process` and the compile levers); and whether `createContext()` with no argument keeps node's contextified form on ep9 (rank 8) or gets the plain-global mode.

Closed in this round: the cause of node's SourceTextModule context pin (V8's compilation cache, section 4.4), and where Vitest's runner runs in the vm pools (inside the context realm, P-4; the question of r4 §9).
