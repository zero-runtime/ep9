# ep9 plan: runtime layer

- The runtime layer keeps its v1 choices: event loop, modules, `node:*`, web APIs, workers, inspector and Node-API. Only the TypeScript and snapshot rows change.
- The code cache, the startup snapshot and bytecode units form A1, the first AOT product. A1 ships no machine code and serves all three modes.
- New engine contracts: unit loading (H35), AOT frames in stack walks (H14), AOT deopt-all (H24), profile export (H16) and TS flags (H3).
- `ep9 run`, `ep9 check` and `ep9c build` cover every mode. `--unit` selects hybrid mode in the JIT build and AOT-jitless mode in the jitless build. [2027-01-01, lane aot-hybrid:] As built a unit selects no mode: the JIT build runs the bytecode of a unit and says so, and `--hybrid` or `--jitless` runs its native code (row AOT-HYBRID).
- tsc and prettier must match node in each shipped mode. Startup, RSS and size are reported per mode from A1 (G15).
- eval and `new Function` compile at run time in every mode (H5). The lone-surrogate shim is unchanged.

IDs used here: G13, G15; H1, H2, H3, H5, H7, H13, H14, H16, H24, H31, H32, H33, H35, H36; C12, C13; D2, D4, D5, D16, D17, D19; A1, A2, A3, A4, A5; K-A3, K-A4J, K-A4P, K-A4H; M0-M8, M10, M5c; N1; P4; SP-tsrs-win; STARTUP-SET; VERIFIED; CORE and AOT lanes; JIT mode, AOT-jitless mode, hybrid mode.

Evidence tags: [R01] [R04] [R08] [R09] [R10] [R11] [R12] [R14] [R15] [R16] [R17] [R18] [P1] [T262]. Paths are in the table at the end.

## 1. Components

| Component | Choice | Milestone |
|---|---|---|
| Event loop | tokio 1.54.0, one current-thread runtime per isolate thread. Node phases: timers (own heap, Node order), poll (I/O completions into a ready queue), check (`setImmediate`), close [2026-12-17, H40 Decision row 2, DL RT-NET-DEPS, in the cell so no line moves: the pin is tokio =1.54.2, the newest 1.54 patch at that decision, with the features net, rt and time and no other] [2026-12-25, row RT-TIMED-WAIT, PR #261: on macOS the loop waits for a timer on a kqueue of its own, so `mio` =1.2.6 is a direct dependency too.] | M4 |
| Job order | After every callback: the nextTick queue, then promise jobs, then ClearKeptObjects, then FinalizationRegistry cleanup [R08] | Hooks M1, loop M4 |
| Modules | ESM (cyclic records, TLA, attributes, JSON/text, defer). CJS loader with `require(esm)`. Resolution: oxc_resolver 11.24.3 with `exports`/`imports` [2026-12-26: built: ES modules, CommonJS, `require` of an ES module, named imports from CommonJS (PR #264), and `node:module` with the class Module and `registerHooks` (PR #274). The pin is oxc_resolver =11.25.0. `import defer` is a SyntaxError, as in node 24.] | M4 |
| **TypeScript (changed)** | TS runtime constructs lower in BytecodeGen (H3, [01-front-end.md](./01-front-end.md)). `ep9 check` spawns the tsrs CLI (unix; Windows after SP-tsrs-win). `ep9c build --hints` spawns `ep9-typecheck` [2026-12-26: built: `.ts`, `.mts` and `.cts` files run with no build step (PR #256, #262); decorators and `.tsx` are errors with a clear text. `ep9 check` starts tsrs on all 4 systems (PR #279). Open for the owner: does a release carry tsrs (row EP9-CHECK).] | M4; `--hints` in A4 |
| `node:*` modules | M4: process, buffer, events, timers, path, fs, url, util, os, module, assert, console, vm, worker_threads. M6: stream, http/https (hyper 1.12.0 + rustls 0.23.46), net, dns, child_process, crypto subset, zlib [2026-12-30: every module of the M4 list has a body, and all runtime library code is in Rust (0 JS files, 7 strict TS/MTS files; #383, row SR-END). Remaining gaps: `node:fs` lacks `watch`, `glob`, `openAsBlob` and `Utf8Stream` (row NODE-FS2), `node:worker_threads` lacks `moveMessagePortToContext` and `locks`, `node:util` has no `parseArgs`; OS signals work (`process.on('SIGINT', ...)`, #317, row NODE-SIGNALS). Of the M6 list: parts of `node:stream`, `node:child_process` without `fork`, hashes, random values and `argon2`/`argon2Sync` (#379, row NODE-CRYPTO-ARGON2) of `node:crypto`; http, https, net, dns and zlib have names only and throw. The table of what is here: `crates/ep9_rt/README.md`.] [2026-12-31, row NODE-ZLIB: `node:zlib` is built, in Rust on the new crate `ep9_zlib`.] [2027-01-02, row NODE-DGRAM: `node:dgram` is built, and `node:dns` has all its functions.] [2027-01-02, row NODE-TEST: `node:test` and `node:test/reporters` are built, and `ep9 run --test` runs test files; coverage and the watch mode are not built.] [2027-01-02, row NODE-CRYPTO: `node:crypto` has all its functions, and so has webcrypto, on aws-lc; no subset any more.] [2027-01-02, row NODE-TLS: `node:tls` and `node:https` are built, on rustls 0.23.49 with no IO of its own; no hyper.] [2027-01-02, row NODE-CHILD-IPC: `fork` and its channel, `node:cluster` and the command line of node for child processes are built.] [2027-01-02, row NODE-GAPS: `glob`, `moveMessagePortToContext`, `locks` and `parseArgs` are here, `node:perf_hooks` and `node:v8` have a body, and `compose` and the operators of streams too. Not built: inspector, repl, domain, trace_events, sqlite, wasi, sea and stream/web; http2 has names only. The sentence on http, https, net, dns and zlib above holds no more.] | M4, M6 |
| Web APIs | URL (ada-url 4.0.0 or url 2.5.8), TextEncoder/Decoder (encoding_rs 0.8.42, simdutf 0.7.0), AbortController, EventTarget, structuredClone (M4). fetch and streams (M6) [2026-12-13, URL-ADA-PORT, in the cell so no line moves: the URL choice is made. The owner's words: "For URL implementation, our goal is port ada-url into Rust". URL is a pure Rust port of ada-url: no C++ binding, and the `url` and `idna` crates are not the engine's URL parser. The agent team chose the rest under the delegation (decisions-log rows URL-PORT-BASE and URL-CRATE; research 38): the port base is ada-url v4.1.1, in the crate `ep9_url`. The `encoding_rs` and `simdutf` names of this cell do not change.] [2026-12-14, row LANE-MERGES-12: the port is built and merged: phases U1a to U6c of research 38 (`ep9_url`; in `ep9_rt` the URL class, the WHATWG part of `node:url` and URLPattern). The M4 exit 4 read (WPT `url` and `encoding`) has no read row yet.] [2026-12-30: WPT `url` and `encoding`: 34/52 files (65.4%) and 8,650/8,911 subtests (97.1%; `url` 22/25, `encoding` 12/27) — identical on all 4 systems (runs 52685598082, 52685600635, 52685605104, 52685608937; below the 90% M4 line) ([09-milestones](./09-milestones.md) §2.2, M4 exit 4). AbortController, EventTarget, structuredClone (with ports), TextEncoder/TextDecoder (utf-8 and utf-16, SIMD-accelerated in Rust, with no text crate), and the fetch data classes (Headers, Request, Response, minimal ReadableStream) are built; full `fetch()`, full WHATWG streams and FormData are not built.] | M4, M6 |
| Workers | One isolate per thread. MessagePort. ValueSerializer. SAB backing stores are shared [2026-12-27: built: MessageChannel, MessagePort and BroadcastChannel (row NODE-THREADS), and `new Worker()`, one thread with one isolate each (row NODE-WORKERS). The heap limits of `resourceLimits` are shown and not enforced; a debugger for workers is not built.] | M4 |
| Inspector | Own CDP server over WebSocket. Runtime + Debugger in M4; Profiler + HeapProfiler in M6. 4-8 PM. No Rust CDP server exists to reuse [R08]. The interpreter debugger hooks have a CORE owner [2026-12-25, PR #267, row DEBUGGER: Runtime and Debugger are built: `--inspect` and `--inspect-brk`; the scripted session of `tools/cdp` passes on the 4 systems in T0 and T1. Not built: async stacks, a debugger for workers, Profiler, HeapProfiler.] | M4, M6 |
| **Snapshots + code cache (changed)** | **A1: the first AOT product** (§3). Startup snapshot, per-module code cache and `ep9c build --bytecode` units. CORE owns the serializer (2-4 PM [R08]); the AOT lane owns packaging (1-2 PM) [2026-12-30: units are built and run (`ep9 --unit`, `ep9 run --unit-dir`; row AOT-RUN). The code cache is built and off by default (row CODE-CACHE). The startup snapshot is built (`ep9 snapshot build` / `check`, `cargo xtask snapshot`, `EP9_SNAPSHOT=off`, CI job `snapshot`, #327, row SNAPSHOT).] | M4 |
| Node-API | `ep9_napi` (D4), from C13. Bun (JSC) shows that Node-API works on an engine that is not V8. Deno shows it can be built in Rust outside Node [R09]. Stack walks cover AOT frames [2026-12-30: built in `ep9_napi` (161 Node-API 10 functions + `node_module_register`, #341, #362, rows NODE-API and NAPI-FAST; H42 Draft); `ep9 run` loads `.node` addons (`--no-addons` disables); `tools/napi-gate` (13 known failures) and `rolldown-gate --native` (1,362/1,362, 0 known failures).] | M6 |
| WebAssembly | D5, decided before M4 starts. Default: wasmtime JS API after v1. vite compiles WebAssembly when it loads [P1] [2026-12-27: M4 started on 2026-12-24 (row M4-START). The count that D5 asks for before M4 (11-decisions.md, row D5) has no row: open. The default holds: no WebAssembly in v1.] | after M8 by default |

## 2. Engine contracts the runtime needs early

| Runtime need | Engine contract | Fixed in | Built in |
|---|---|---|---|
| Fast startup | Snapshot-ready heap. Stable indices for roots, intrinsics, atoms, fuses and snapshot root shapes (H13) | M0 rules; index lists M1 | M4 (A1) |
| Code cache | Serializable `CompiledUnit`; deterministic, versioned bytecode ABI (H1, H2) | M0 week 3 | M4 (A1) |
| Microtasks, FinalizationRegistry | Host job hooks, ClearKeptObjects, HostEnqueueFinalizationRegistryCleanupJob [R08] | M0 | Microtasks: M0 month 2 (M2-P4 PROMISE: the engine job queue, drained by `Isolate::perform_microtask_checkpoint`; the plan said M1). FinalizationRegistry, ClearKeptObjects: M1 (M3-P1-WEAK-GAP) |
| `vm.createContext`, `$262.createRealm` | N realms per isolate | M0 | M0 month 3 (M3-P1 REALMS; the plan said M1) |
| CommonJS wrapper | `compile_function_ctor(params, body)` | M0 | M0 month 2 (M2-P3 FNCTOR; the plan said M1) |
| Dynamic import, `import.meta` | HostLoadImportedModule, HostGetImportMetaProperties, HostGetSupportedImportAttributes [R08] | M0 | M0 month 3 (M3-P2 MODULE, M3-P3 IMPORT-TLA; the plan said M1): `import()`, `import.meta`, the host loader (`Isolate::with_module_host`), only the `type` import attribute. HostGetImportMetaProperties: M1 (`import.meta` has no host properties yet) [2026-12-16: built in `ep9_rt` (hook HH-2): `import.meta` has `dirname`, `filename`, `main`, `resolve` and `url`.] |
| Unhandled rejections | HostPromiseRejectionTracker | M0 | M0 month 2 (M2-P4 PROMISE, M2-P4-PROMISE-UNHANDLED; the plan said M1): an optional embedder callback for the Reject and Handle operations (`IsolateConfig::promise_rejection_tracker`, a `PromiseRejectionTracker`), and the list of unhandled rejections that the host drains with `Isolate::take_unhandled_rejections` |
| Ctrl-C, watchdog, termination, heap limit | Thread-safe interrupt request polled at safepoints. TerminateExecution. Near-heap-limit callback | M0 | M0 month 2 (M2-P3 ISOLATE-API: `InterruptHandle`, `HeapConfig::near_limit`; `TerminateHandle` since M0 weeks 2-3; the plan said M1) |
| `Error.stack`, CallSite | Per-frame metadata. UTF-16 columns | M0 | M1 (V8 API in M4) [2026-12-27, row ERROR-STACK: built for `ep9 run`: `Error.captureStackTrace`, `Error.prepareStackTrace`, `Error.stackTraceLimit`, CallSite objects and the text of node 24.22.1; the known differences are listed in `crates/ep9_rt/README.md`. `ep9 <file>` keeps the engine's own text.] |
| Inspector | Position tables, kept ScopeInfo, debug bytecode copy, deopt-all, async stack records | M0 | M4 [2026-12-25, PR #267: built, but no async stack records (the lines `at async` of `error.stack` follow the promises, row ERROR-STACK); names and scopes come from a second compile of the text at the first pause (row DEBUGGER).] |
| Sampling profiler | Frame pointers in Rust, JIT and AOT code. VM frames can be walked from a suspended thread | M0 | M6 |
| Heap snapshot | Parsable heap plus constructor names | M0 | M6 |
| Node-API, embedders | `Global` roots, weak refs with finalizers, external-memory accounting. The heap does not move, so handle scopes are cheap [R09] | M0 | M6 |
| Workers, SAB | Isolate per thread. SAB data off heap in reserved, growable regions [R08] | M0 | M3 |
| Atomics.waitAsync | HostEnqueueTimeoutJob plus cross-thread notify | M1 | M3 |
| WebAssembly (later) | Chained signal handlers. VA reservations that coexist with the cage and the code range (H7) [R09] | M0 rules | per D5 |
| **Unit loading (new)** | Container, header versions, verify, fallback by field: bytecode, source section or clean load error (H35 S3) | Spec v0 by M0 exit | A2 |
| **AOT frames in Error.stack, inspector, profiler (new)** | pc->code registry over JIT code and unit ranges (H14) | API M0 | A2 |
| **Debugger attach (new)** | Deopt-all on attach also lazily deopts AOT frames (H24). A debugger write to a local succeeds only on a T0 frame; a write to a context, module or script binding first pops the DebuggerBindingWrite fuse (H24, H31) [R18] | M0 rules | A2 |
| **Profile export (new)** | `ep9 run --profile-out`; FactSnapshot schema = feedback schema (H16) | Schema frozen M1 exit | A3 |
| **Per-module TS flags (new)** | Flags in the CompiledUnit header and the cache key (H3) | M0 week 3 | M4 |
| **eval and `new Function` in every mode (new)** | Bytecode compiler, T0 and source always linked (H5). 1,791 test262 files use eval or `Function(`; 80 test `toString` [R14] | M0 week 3 | M1 |

## 3. A1: code cache, snapshot and bytecode units

A1 is the first AOT product. It holds bytecode only, as the V8 code cache does [R14][R16].

```
 BUILD                                         RUN (JIT, AOT-jitless or hybrid mode)
 ep9 snapshot build ------> startup snapshot --> isolate start: map, deserialize, rewrite pointers
   intrinsics, JS shims, atoms, fuses,             (GC side: 03-gc.md section 6)
   snapshot root shapes (stable indices, H13)
 ep9c build --bytecode app/ --> app.ep9u ------> ep9 run --unit app.ep9u: map, verify header,
   [header | CompiledUnit bytecode |               finalize(); no parse, no machine code
    source | hint section (optional)]
 ep9 run file (first run) --> code cache ------> later runs: key match -> finalize(); else parse
```

**Cache key.** ep9 reuses an entry only when every field matches.

| Key field | Why |
|---|---|
| Decoded-source hash | Any edit to the source |
| Engine build id | Any engine change can change bytecode meaning |
| Bytecode ABI version (H2) | Format change |
| Goal, strict and TS flags (H3) | `[[Set]]` and `[[Define]]` give different code from one source [R12] |

**Invalidation rules.**

| Change | Effect |
|---|---|
| Source text | The hash differs. ep9 ignores the entry, compiles from source and writes a new entry |
| Engine build id or bytecode ABI version | ep9 rejects every cache entry and bytecode unit, then compiles from source: the source file for a cache entry, the unit's source section for a unit (H35 S3) |
| TS flags, goal or strict flag | The key differs, so it is a separate entry |
| Corrupt file or any mutated header field | Cache entry: clean reject, then the source file. Unit: the H35 S3 outcome of the field (bytecode, source section or clean load error). Never a crash ([10-quality.md](./10-quality.md), unit version checks) |
| New startup snapshot | It is built with the engine. Units reach snapshot objects only through stable indices (H13) |

**Gates (A1, at M4 exit; all est.).**

| Gate | Threshold | Set |
|---|---|---|
| typescript.js (9.1 MB) + 1 call: unit vs the ep9 cold source path | ≥ 2x faster (G13) [2026-12-30: met, provisional: 5.19–6.18x plain (5.27–6.20x with snapshot) on the 4 systems ([09-milestones](./09-milestones.md) §2.2, M4 exit 8).] | STARTUP-SET |
| Start with the snapshot vs without | ≥ 2x faster [2026-12-30: the startup snapshot is built (#327, row SNAPSHOT); whole-process warm `ep9 -e 0` ratio vs `EP9_SNAPSHOT=off` is 1.00–1.17x across the 4 systems (spawn/dyld dominates; provisional; runs 52685577562, 52685582030, 52685586909, 52685592253) ([09-milestones](./09-milestones.md) §2.2, M4 exit 2).] | STARTUP-SET |
| Warm `tsc` with the code cache vs cold | ≥ 1.5x faster [2026-12-30: M4 exit 2b checks the 1.5x threshold on pinned `tsc/small-project` (`expectations/startup-set.txt`, `tools/xtask/src/m4_exit/startup.rs`), which misses the line (1.050–1.136x plain, 1.045–1.083x snapshot, provisional); the `tsc -v` timing ratio (5.52–6.10x plain / 5.10–6.15x snapshot) is report-only, though `g13.mjs` and `m4_exit/startup.rs` still require `tsc -v` correctness and timing data to accept the row ([09-milestones](./09-milestones.md) §2.2, M4 exit 2). The cache is built and off by default.] | STARTUP-SET |
| Invalidation tests | 100% pass [2026-12-30: 33 of 37 proved on all 4 systems (0 failed; 4 open: `E5`, `E6`, `F3`, `D1`; CI run 52673290553) ([09-milestones](./09-milestones.md) §2.2, M4 exit 8).] | Unit version checks |

**What other engines get from bytecode caching** (load 9.1 MB of TypeScript, then 1 call).

| System | Source path | Cached path | Gain | Evidence |
|---|---|---|---|---|
| Hermes `.hbc` | 836 ms (its slow `-lazy` path) | 14.9 ms | 56x, engine-specific | [R10][R17] |
| V8 compile cache (node) | 175.6 ms | 87.8 ms | 2.0x | [R17] |
| bun `--bytecode` | 165 ms | 77.5 ms | 2.1x | [R10][R17] |
| qjsc | 380 ms | 37 ms | 10x | [R10][R17] |

- Expect 2-10x on large bundles. The gain depends on how fast ep9's own oxc-based source path is, so ep9 measures it there [R17].
- App heap snapshots come after v1.

## 4. Commands per mode

```
                    ep9, JIT build (`jit`)                      ep9, jitless build / iOS library
 no --unit          JIT mode: T0 -> T1 -> T2 [-> T3]            T0 only
                    + code cache and snapshot (A1)               + code cache and snapshot (A1)
 --unit app.ep9u    hybrid mode: unit code is the start tier;    AOT-jitless mode: T0 + baseline-AOT
                    hot functions re-tier through                 (+ optimized-AOT if K-A4J passes).
                    instrumented T1 -> T2 (H33).                  Guard failure: SLOWPATH or DEOPT,
                    Only if K-A4P passes; else bytecode only.     then PIN (H32). Never re-tiers.
 every cell:        eval and new Function compile at run time (H5)
```

| Command | Mode or binary | What it does | Stage | Milestone |
|---|---|---|---|---|
| `ep9 run file` | JIT mode (JIT build) | Runs T0 -> T1 -> T2. Reads and writes the code cache [2026-12-30: today T0 only by default; T1 with `--tier=baseline` (row T1-DEFAULT); no program links T2; the code cache is built and off until `--code-cache`, `EP9_CODE_CACHE` or `module.enableCompileCache()` turns it on (row CODE-CACHE).] [2027-01-01, lane t2-seam:] `--tier=opt` runs T0, T1 and T2 (row T2-SEAM). | n/a | M4 (cache); tiers M5, M7 |
| `ep9 run --jitless file` [2026-12-27: no flag `--jitless` exists. `--tier=interpreter` (PR #251) runs T0 only in the JIT build; the jitless build is the build without the feature `jit`.] | Either build | T0 only, no runtime codegen. Same test262 pass set as the jitless build | n/a | M5 |
| `ep9 run --unit app.ep9u file` | Hybrid (JIT build) or AOT-jitless (jitless build) | Loads the unit. Bytecode always; native code per mode and gate [2026-12-18, row AOT-RUN: built for bytecode, with other words: `ep9 --unit <unit> <file>` for one file, and `ep9 run --unit-dir <dir> <file>` for the folder of `tools/rolldown-plugin-ep9`. `ep9c` writes no native code into a unit yet.] [2027-01-01, lane aot-hybrid:] `ep9c build --baseline` and `--opt` write native code. It runs with `--jitless` or `--hybrid`. | A1, A3, A4 | M4; A3 gate; M8 |
| `ep9 run --profile-out app.ep9prof file` | JIT build | Writes FactSnapshots, call counts and source hashes (H16) [2026-12-27: `--profile-out` is not built. `ep9 --facts-out <file>` writes the FactSnapshot v0 of the script or the entry module.] [2027-01-01, lane aot-units:] `ep9 run --facts-out <file>` writes the facts of each file of the program when it ends (row AOT-UNITS). | A3 | With or after M5 |
| `ep9 check` | Spawns `tsrs` | Type check. Unix; Windows after SP-tsrs-win. [2026-12-26, EP9-CHECK:] Built on 4 systems (on unix tsrs takes the place of ep9). It writes no JavaScript: ep9 adds `--noEmit true`, but not to `-b`. Status 127: no tsrs; 126: it does not start | n/a | M4 |
| `ep9 snapshot build` | Any build | Builds the startup snapshot [2026-12-30: built (#327, row SNAPSHOT): `ep9 snapshot build <file>`, `ep9 snapshot check`, and `cargo xtask snapshot` (embeds `startup.snapshot`; `EP9_SNAPSHOT=off` disables).] | A1 | M4 |
| `ep9c build --bytecode` | All modes | `.ep9u` with bytecode and source, no machine code [2026-12-15, PR #73: built. One unit for each file (`-o <unit>` or `--out-dir <dir>`), not one unit for a folder.] | A1 | M4 |
| `ep9c build --baseline [--profile p] [--all]` | AOT-jitless; hybrid start tier | baseline-AOT. Scope per D19: all reachable functions for jitless, the PGO hot set for hybrid. `--all`: every function | A3 | Gate at M8 exit (M5 exit if D16 = yes) |
| `ep9c build --opt --profile p [--hints [app.ep9h] --tsconfig t]` | AOT-jitless; hybrid | optimized-AOT for the hot set from PROFILED facts. `--hints` adds HINTED facts from a `.ep9h` file, or spawns `ep9-typecheck` to write one | A4 | Gates by M8 exit |
| `--emit obj` or `--emit blob` | ep9c | `.o` for static linking (iOS), or a `.ep9u` blob for mmap (servers) [2026-12-27: `ep9c` has no `--emit`; a writer for the object form is in `ep9_unit` (`obj`). Open.] | A2 | Due at M5 start |
| `ep9c inspect app.ep9u` | ep9c | Prints the header, versions, sections and function list [2026-12-15, PR #73: built; it prints the outcome on this host, the header, versions, sections and the count of the functions.] | A2 | Due at M5 start |
| `ep9c build --sound` | ep9c; outside test262 mode | Opt-in sound subset. Only if the D17 rule picks (c) at M7 exit. Option (d), automatic VERIFIED regions, needs no flag | A5 | M10 |
| Unit loading from an embedder | `ep9` facade (unstable) [2026-12-27: there is no crate `ep9` yet: open.] | Loads a unit from a file or from memory | A2 | Due at M5 start |

- `ep9c` never compiles eval or `new Function` code. That code compiles at run time (H5).
- Runtime feedback always overrides PROFILED and HINTED facts (H33).
- Optimized-AOT ships in jitless mode only if K-A4J passes. HINTED consumers stay only if K-A4H passes.
- If K-A3 trips, baseline-AOT emit stops. The M5c generated interpreter becomes the jitless top tier if it is ready; else T0 is. Details: [05-aot.md](./05-aot.md).

## 5. API boundary (C12, unchanged)

- The runtime calls the unstable `ep9` facade. ep9 designs no public API (N1). [2026-12-27: there is no facade crate yet: `ep9_rt` calls the public API of `ep9_vm` and the hooks of H40.]
- Rust `node:*` hot paths (Buffer, fs reads into ArrayBuffers) may call `ep9_vm` internals behind a `runtime-internal` feature. [2026-12-27: not built and not needed so far: Buffer and `node:fs` run on public `Cx` methods (H20:122, H40 rule A-2); no feature `runtime-internal` exists.]
- New: the facade also loads units. It is unstable like the rest of the facade.
- ep9 requires the default FP environment: round-to-nearest-even, FTZ and DAZ off, FP exceptions masked. An embedder must not change it on a thread that runs JS. Debug builds assert it at Isolate entry (H36-fpenv).

## 6. Runtime acceptance (real programs)

Definitions. They are fixed so that no gate can be met by choosing the sample.
- **node/test subset.** All `test-<module>-*.js` files in node/test/parallel for the modules in the M4 or M6 list (§1), at a pinned node tag. Exclusions live in one ADR list. Each entry names one D4 reason: V8 internals or V8 flags; a feature outside D4, D5 or N1/N2; a platform outside D2. The orchestrator approves the list at M4 start. [2026-12-27: M4 started on 2026-12-24 and the ADR list is not made (row M4-PINS): open. The read of 2026-12-25 took the 788 files that node 24.22.1 passes in the same harness (row M4-E4-READ).] [2027-01-02, row NODE-GAPS: of the 3,592 files in test/parallel that node 24.22.1 passes with no flag, ep9 passes 2,645 in T0 on linux-x64 (1,661 before the 6 lanes of this date).]
- **npm corpus.** The top 1,000 packages from a pinned download ranking. `expectations/` records the source and date. [2026-12-08, row M4-PINS: the source is npm-high-impact 1.13.0; the file in `expectations/` is made at M6 and does not exist yet.]
  - "Pure-JS" means the tarball has no `.node` file and no `.wasm` file.
  - "Loads" means `require()` and `import()` of the main or `exports` entry both finish with no error. They give the same export names as node.

| Check | Modes | Milestone |
|---|---|---|
| typescript@6.0.3 `tsc` builds a reference project. Output equals node [2026-12-25, PR #266, row TOOLS-GATE: met for M4 in T0 and T1 on the 4 systems, and each pull request runs it (`tools/m4-tools`, the release legs of the job `rt`); [09-milestones](./09-milestones.md) §2.2, M4 exit 3.] | JIT from M4; AOT-jitless from A3; hybrid from A4 (if it ships) | M4; A3 gate; M8 |
| prettier formats a 100-file corpus. Output equals node [2026-12-25: met for M4, in the same runs as the line above.] | Same as tsc | M4; A3 gate; M8 |
| `ep9 -e 0` cold start ≤ 1.0x `node -e 0` (est.) [2026-12-30: met on all 4 systems: cold 0.209 / 0.283 / 0.159 / 0.103x node plain and 0.215 / 0.285 / 0.144 / 0.108x with snapshot (warm 0.122–0.195x) (provisional, [09-milestones](./09-milestones.md) §2.2, M4 exit 1).] | JIT mode | M4 |
| node/test subset ≥ 80% (M4), ≥ 90% (M6) [2026-12-30: 513 of 788 = 65.1% of node-passing files on linux-x64 with native Rust `node:assert` (520/942 = 55.2% total, 520/913 = 57.0% non-skipped; up from 18/788 = 2.3%; run 52685598082; below 80%, D4 exclusion list not yet made) ([09-milestones](./09-milestones.md) §2.2, M4 exit 4). By the owner's order this exit comes last (row M4-START).] | JIT mode | M4, M6 |
| WPT url and encoding ≥ 90% (M4). streams and fetch ≥ 90% (M6) [2026-12-30: 34/52 files (65.4%) and 8,650/8,911 subtests (97.1%) on all 4 systems (below 90%); the row Web APIs of section 1 has the read.] | JIT mode | M4, M6 |
| oxc-parser, rolldown and lightningcss napi-rs packages pass their own JS test suites, with the same results as node [2026-12-30: Rolldown runs in CI on each pull request in both recorded-tape mode and native addon mode (`tools/rolldown-gate`, `--native` with `ep9_napi`, #269, #341, #383): 1,362/1,362 tests pass with 0 known failures (`tools/rolldown-gate/known-failures.txt`). Node-API 10 is built (`ep9_napi`, `tools/napi-gate`, 13 known failures); oxc-parser and lightningcss suites have no CI job yet.] | JIT mode | M6 |
| App build gate, depends on D5. **Wasm after v1 (default):** a pinned app with no `.wasm` builds with output equal to node; candidate: eslint on a corpus, checked in M4. **Wasm in v1:** `vite build` of a template app [P1] | JIT mode | M6 [2026-12-27: this candidate is not checked yet: open.] |
| npm top-1,000 pure-JS packages: ≥ 95% load (est.) [2026-12-30: on the 376-package M4 pure-JS subset, 361 of 376 = 96.0% match Node's export names under the gate definition above (364 of 376 = 96.8% load without error, 3 export mismatches, 12 load failures across missing `node:constants`, `node:diagnostics_channel`, `node:async_hooks`, `node:punycode`, `iconv-lite`, `execa` on both linux-x64 and linux-arm64; runs 52685614433 and 52685618848; row DOCS-SYNC; full top-1,000 M6 gate remains open) (earlier 2026-12-25 read: 207 of 376 = 55.1%, row M4-E7-READ).] [2026-12-31, lane async-context: 374 of the 376 load and 371 of them give the names of node, on linux-x64; the two that do not load are iconv-lite (`TextDecoder` has no `windows-1252`) and execa (`node:v8` has no `serialize`)] | JIT mode | M6 |
| Startup, peak RSS and size report (G15) [2026-12-27: no such report exists yet: open. The start times are in the rows M4-E1-READ and M4-E8-READ.] | Every shipped mode | From A1 (M4) |

- **Hello-world startup is a runtime effect, not an AOT effect.** QuickJS runs from source in 1.99 ms, bun (a JIT) in 5.77 ms and node in 23.5 ms [R15][R17].
  - So `ep9 -e 0` stays a runtime gate. A Node-compatible ep9 pays its own bootstrap in every mode [R17].
- **Memory is the same story.** Hermes JIT RSS (8.8-16.1 MB) equals Static Hermes native RSS (9.8-17.0 MB) [R17]. ep9 measures RSS per mode itself.
- **G15 report.** Binary size per build config. Unit size and native-to-bytecode ratio per mode. STARTUP-SET times and peak RSS per mode. Per-app payload vs total shipped size. There is no size target before the A3 review ([05-aot.md](./05-aot.md)).
- test262 equality per mode and code kind is an engine gate; [10-quality.md](./10-quality.md) owns it.

## 7. Eval source with lone surrogates (unchanged)

- JS strings may hold lone surrogates. oxc needs `&str` [R01][R04].
- Lone surrogates are legal in comments and in string, template and regex literals. test262 S7.4_A5 and S7.4_A6 eval every code unit 0x0000-0xFFFF inside `//` and `/* */` comments [T262]. Elsewhere a lone surrogate is a SyntaxError.
- The `ep9_frontend` shim does one parse plus fix-ups:
  1. Replace each lone surrogate with U+FFFD. It has the same width in UTF-8 (3 bytes) and UTF-16 (1 unit), so offsets do not move. Record the positions.
  2. Parse. oxc rejects U+FFFD outside comments and literals, so those cases stay SyntaxErrors.
  3. Inside comments: nothing more to do.
  4. Inside string and template literals: patch the cooked and raw values with the real code units. This includes template raw strings (`String.raw`).
  5. Inside regex literals: validate the pattern again with each lone surrogate written as `\uXXXX`. Range-order errors then stay correct. The matcher compiles from the original WTF-16 text.
- `Function.prototype.toString` reads the original external string.
- M0 counts the affected test262 cases, incl. S7.4_A5 and S7.4_A6. Any failure trips gate P4.
- **Every mode (new).** eval and `new Function` source reaches this shim in JIT, AOT-jitless and hybrid mode alike. Units never hold eval code (H5).

## 8. iOS packaging (only if D16 = yes)

D16 is **no** (decided 2026-10-20, by rule): no iOS before v1, and the A3 gate stays at M8 exit. iOS limits the address space, so an iOS build needs a cage of about 4 GiB (est.). The jitless build still runs on the 4 tier-1 targets (D2).

- Third-party iOS apps cannot JIT. Only alternative browser engines (EU, Japan) get JIT through BrowserEngineKit [R11][R14].
- So iOS code must be linked into the signed app as a static object. Static Hermes, the V8 embedded blob and Dart AOT do this [R14].

| Item | Plan if D16 = yes |
|---|---|
| Engine | Jitless build (no `jit` feature) as a static library, without `ep9_cli` |
| Units | `ep9c build ... --emit obj`. The `.o` files link into the signed app. No code is mapped at run time |
| Registration | Units register at startup from a static table: pc->code ranges, unwind info and RW data (H14, H35) |
| eval, `new Function` | T0 runs them (H5). No JIT is needed |
| CI | iOS simulator CI from M5 (est.) |
| Cost and timing | +2-4 PM (est.) in A3. The A3 gate moves to M5 exit (D2, D16) |
| Open question | App Store size and launch limits for several MB of units plus a 2-4 MB runtime and compiler. A bytecode-only iOS build may suit many apps [R14] |

## Changes vs plan v1

| Area | v1 | v2 |
|---|---|---|
| TypeScript row | oxc_transformer for enums etc.; `ep9 check` spawns tsrs | Lowering in BytecodeGen (H3); `ep9 check` unchanged; `ep9c --hints` spawns `ep9-typecheck` |
| Snapshot + code cache row | Runtime item, M4 | A1: the first AOT product; adds `ep9c build --bytecode` units; CORE serializer + AOT packaging |
| Engine contracts | 16 rows | + unit loading, AOT frames in stack walks, deopt-all for AOT frames, profile export, TS flags, eval in every mode |
| A1 detail | One table row | Cache key, invalidation rules, gates (incl. G13), precedent numbers |
| CLI | `ep9` commands | Per-mode table for `ep9` flags and `ep9c` |
| Acceptance | JIT-only rows | tsc and prettier per shipped mode; G15 report; `ep9 -e 0` kept as a runtime gate |
| iOS | Only via D11 | Conditional packaging section (D16) |
| Unchanged | | Event loop, modules, `node:*`, web APIs, workers, inspector, Node-API, API boundary, lone-surrogate shim |
| As built 2026-10-26 (M3-P4 DOCS) | | §2 "Built in": N realms per isolate (`$262.createRealm`; the engine side of `vm.createContext`) were built in M0 month 3 (M3-P1 REALMS), and `compile_function_ctor` in M0 month 2 (M2-P3 FNCTOR), not in M1. Also built in M0 (the plan said M1): microtasks (M2-P4 PROMISE), unhandled rejections (M2-P4-PROMISE-UNHANDLED), the interrupt request, termination and the near-heap-limit callback (M2-P3 ISOLATE-API), `import()` and `import.meta` (M3-P2 MODULE, M3-P3 IMPORT-TLA); FinalizationRegistry, ClearKeptObjects and HostGetImportMetaProperties stay M1. No contract or milestone gate changes ([decisions-log §12-§13](../decisions-log.md)) |
| Decisions 2026-10-20 | | Unit fallback by field (H35 S3); debugger write rule (H24, [R18]); `--sound` only by the D17 rule; D4 exclusion rule; D16 = no; FP environment rule (H36). See [decisions-log §5](../decisions-log.md#5-2026-10-20-decisions-made-by-the-agent-team-under-the-users-instruction) |

## Evidence tags

| Tag | Path |
|---|---|
| [R01] | [../research/01-tsrs-architecture.md](../research/01-tsrs-architecture.md) |
| [R04] | [../research/04-parser-alternatives.md](../research/04-parser-alternatives.md) |
| [R08] | [../research/08-spec-subsystems.md](../research/08-spec-subsystems.md) |
| [R09] | [../research/09-critic.md](../research/09-critic.md) |
| [R10] | [../research/10-js-aot-precedents.md](../research/10-js-aot-precedents.md) |
| [R11] | [../research/11-dual-mode-vms.md](../research/11-dual-mode-vms.md) |
| [R12] | [../research/12-ts-type-soundness.md](../research/12-ts-type-soundness.md) |
| [R14] | [../research/14-dual-mode-architecture.md](../research/14-dual-mode-architecture.md) |
| [R15] | [../research/15-aot-perf-reality.md](../research/15-aot-perf-reality.md) |
| [R16] | [../research/16-aot-synthesis.md](../research/16-aot-synthesis.md) |
| [R17] | [../research/17-aot-refutation.md](../research/17-aot-refutation.md) (wins over [R16]) |
| [R18] | [../research/18-sound-regions.md](../research/18-sound-regions.md) |
| [P1] | Plan v1 local probe (session-local); re-checked by the D5 review |
| [T262] | `third_party/test262` at `test262.commit` |
