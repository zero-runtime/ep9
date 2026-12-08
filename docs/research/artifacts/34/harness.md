# JetStream 3.0 vs Octane / V8 suite ("Path B"): how each run measures ep9

ep9 at ad5fc8af. Data run: Azure VM ep9-x64 (AMD EPYC 9V45, Linux), 2026-12-07.
Written 2026-12-07 by the "per-workload + harness + scoring" agent. Companion file: per-workload.md.

Marks: **M** = measured by me, or read in a named file or code line. **D** = derived from M (the
arithmetic or the reasoning is given). **G** = guess, not checked.

Labels used once here:

- **T0** = ep9's bytecode interpreter. **T1** = ep9's template baseline JIT. The task brief says T1 is
  in the tree but no binary links it, so the "JIT build" and the "jitless build" both run T0 (from the
  brief; I did not check the link map).
- **node --jitless** = V8 with its bytecode interpreter only (no JIT tiers, no WebAssembly).
- **node full** = node with all V8 tiers.
- **realm** = the fresh global object in which one JetStream workload runs.
- **First / Worst / Average** = JetStream's three sub-scores of one workload (section 2).
- **net** = a process's wall time minus the same engine's empty-script time in the same round.
- **eval cache** = an engine keeps the compiled code of an eval source and uses it again when the
  same source comes back.

Code paths (pin 06785cf861ac44855f168cbbe829278c2802e6de of WebKit/JetStream, branch JetStream3.0):
`third_party/bench-jetstream/` (pin file `third_party/bench-jetstream.commit`) (M: `git log -1` = that
commit; the VM JSON names the same commit, M: jetstream.json `jetstream_commit`). ep9 harness:
`tools/bench/jetstream/{run.mjs,ep9-host.mjs,node-host.mjs}` and `tools/bench/cross/{run.mjs,octane.mjs,v8v7.mjs,workloads.mjs}`
at ad5fc8af of this repo. The VM commands: `dp1.sh` (the data-pack VM script, not in the repo) lines 22 and 24.

---

## 1. JetStream: how one workload runs

```
run.mjs (node, on the VM)   for rep in 0..2, for workload in 34, for config in 4 (order rotates)
  |
  |-- config "jitless" / "full" (node):
  |     node [--jitless] node-host.mjs <js-dir> --test=W --dump-json-results [--no-prefetch]
  |     ONE process: the driver (cli.js, params.js, JetStreamDriver.js) runs in a vm context;
  |     runString("") makes a 2nd vm context = the realm (same process, same V8 heap);
  |     each workload file = its own script (vm.runInContext); the runner script times the loop.
  |
  '-- config "ep9" / "ep9-jitless":
        node ep9-host.mjs --ep9 BIN <js-dir> --test=W --dump-json-results
        the driver runs on NODE (it only builds scripts and scores the times);
        the realm's loadString() calls are kept, then joined:
            prelude + script 1 + script 2 + ... + runner script  ->  realm-N.js
        spawn `ep9 realm-N.js`  (1 ep9 process per realm; Sunspider has 12 realms)
        the realm prints its iteration times -> the driver on node makes the score
```

- One OS process per (workload, config, rep) for node; for ep9, one node process plus one ep9 process
  per realm. **M**: run.mjs:141-169 (`runOnce`, `spawnSync`), ep9-host.mjs:6-18 and :244
  (`spawnSync(o.ep9, ...)`), node-host.mjs:42-48.
- No `--iterations` flag on the VM, so each workload runs its own JetStream iteration count. **M**:
  dp1.sh line 24. Counts: 120 for most; cdjs 60, ML 60, json-parse/json-stringify-inspector 20,
  mobx-startup 30, OfflineAssembler 80, proxy-mobx 360. **M**: plans dumped from the driver
  (scratch `dump.mjs` -> `plans.json`, the `iterations` field of each Benchmark object).
- 3 reps; the table value is the median of the 3 scores; the list score is the geomean of the 34
  medians. **M**: run.mjs:218-224 (`row[cfg.name] = xs.length ? median(xs) : null`) and :246
  (`geomean_score: ... geomean(ok.map((r) => r[cfg.name]))`).

## 2. How JetStream 3.0 makes a workload score (quoted)

The timed loop is code that the driver writes into the realm (JetStreamDriver.js:946-971,
`Benchmark.runnerCode`; the async form at :1591-1620 is the same with `await`):

```js
for (let i = 0; i < ${this.iterations}; i++) {
    ${this.preIterationCode}
    ...
    const start = performance.now();
    benchmark.runIteration(i);
    const end = performance.now();
    ...
    results.push(Math.max(1, end - start));
}
```

The three sub-scores (`DefaultBenchmark.processResults`, :1489-1510):

```js
this.firstIterationTime = results[0];
this.firstIterationScore = toScore(results[0]);
results = results.slice(1);
results.sort((a, b) => a < b ? 1 : -1);          // slowest first
...  for (let i = 0; i < this.worstCaseCount; ++i) worstCase.push(results[i]);
this.worstTime = mean(worstCase);
this.averageTime = mean(results);
```

```js
function toScore(timeValue) { return 5000 / Math.max(timeValue, 1); }      // :92-94
get score() { return geomeanScore(Object.values(this.subScores())); }       // :978-981
subScores() { First; Worst (if worstCaseCount); Average (if iterations > 1) } // :1512-1519
const overallScore = geomeanScore(allScores);                                // :408
```

So, for one workload (**D** from the code above):

```
score = 5000 / geomean( T_first , T_worst , T_avg )        (times in ms)
        T_first = iteration 0
        T_worst = mean of the slowest 4 of iterations 1..N-1   (3 / 2 / 12 for some workloads)
        T_avg   = mean of iterations 1..N-1
```

- There is no warm-up phase. Iteration 0 is one third of the score (in log terms), the few slowest
  iterations are another third. **D**.
- A grouped workload (Sunspider, 12 parts): each sub-score is the geomean of the 12 parts' sub-scores
  (:1441-1454). **M**.
- An iteration under 1 ms counts as 1 ms (score cap 5000). No config here is near it: the highest
  median score is 1807.85 (node full, crypto), about 2.8 ms per iteration. **M** jetstream.json; **D**.

## 3. What is inside the timed window

| Step | node (V8) | ep9 | In the score? |
|---|---|---|---|
| Process start, driver load | node start, driver | node start + driver, then `ep9` start | No. The timer starts in the runner script (**M**: :958). |
| Read files, inflate .z files | jitless: `--no-prefetch`, each file is `load("x.js")` in the realm (:162-172); full: the driver reads and inflates (Wasm zlib, :41-49) | the driver on node reads and inflates; the text goes into realm-N.js as a JS string (ep9-host.mjs prelude, `const files = ...`) | No (before the loop). **M** |
| Parse + compile of the workload files | each script: top-level compile when it loads (before the loop); an inner function compiles at its first call, which is in iteration 0 | the whole realm-N.js is parsed and compiled **eagerly** (all functions) before it runs; lazy compile is not built at ad5fc8af | V8: partly (inner functions, in First). ep9: no. **M** ep9: crates/ep9_frontend/src/lazy.rs:1-21 ("the lazy path is not"), no caller of `compile_lazy` outside its tests (grep of crates/). **G** for V8 in node 24 (the V8 clone has `DEFINE_BOOL(lazy, true, ...)`, flag-definitions.h:3152; I did not check node 24's V8). |
| `init()` of an async workload (getString of a preloaded file, text building) | before the loop | before the loop | No. **M**: the runner awaits `benchmark.init?.()` before the loop (:1595). The 34 workloads call `JetStream.getString` only in `init()` (checked: code-load/code-*-load.js, utils/StartupBenchmark.js, ARES-6/Babylon/benchmark.js). |
| `eval` / indirect eval of a big source inside `runIteration` (first-/multi-inspector-code-load, octane-code-load, mobx-startup) | V8 preparses inner functions only (flag `lazy_eval`, true in the clone, :3153); an eval cache can reuse a repeated source (flag `compilation_cache`, :3207) | full parse + bytecode for every function, every iteration; the CLI eval hook has no cache (crates/ep9_cli/src/run.rs:380-389 calls `ep9_frontend::compile_eval` directly) | **Yes, every iteration.** **M** ep9 code; **G** V8 internals in node 24. |
| GC pauses | inside iterations | inside iterations | Yes; slow iterations land in Worst. |
| `performance.now()` | node's `performance.now` | prelude shim: `Temporal.Now.instant()`; 152 ns per call | 2 calls per iteration: under 0.01% of a 10 ms iteration. **M**: scratch t-now-cost.js on the Mac arm64 ep9 build of ad5fc8af; **D** for the share. |

How much of ep9's time is outside the score (**M**, Mac arm64 runs, scratch `sub-mac.json`;
**D** = ep9 process time minus `T_first + (N-1) * T_avg`):

| workload | ep9 process s | timed s | outside the score |
|---|---|---|---|
| richards | 5.69 | 5.68 | 0.2% |
| first-inspector-code-load | 14.08 | 13.61 | 3.3% |
| multi-inspector-code-load | 16.39 | 15.84 | 3.4% |
| doxbee-promise | 17.89 | 17.88 | 0.1% |
| ai-astar | 13.34 | 13.20 | 1.1% |
| regexp-octane | 8.00 | 7.91 | 1.1% |
| json-parse-inspector | 0.89 | 0.71 | 20.5% (a 7.3 MB script to parse) |
| json-stringify-inspector | 0.79 | 0.65 | 18.3% (same) |
| FlightPlanner | 5.98 | 1.70 | 71.6% (a 12.2 MB script, waypoints.js, to parse and compile) |

I checked all 33 non-grouped workloads this way (Sunspider's grouped sub-scores do not allow it). On 30 of
them, more than 96% of ep9's process time is inside the timed loop; the 3 rows above with a big data
script are the only ones where it is not. ep9's low scores come from the loop, not from start-up or from
loading the program. On FlightPlanner, JetStream leaves out 4.3 s of ep9 load time that a whole-process
clock (Path B style) would count. **D**.

## 4. Does ep9 run under the same rules as node? Each ep9-only difference, checked

| # | Difference (ep9-host.mjs) | Inside the timed loop? | Effect on ep9's score | Mark, evidence |
|---|---|---|---|---|
| 1 | The driver runs on node; the realm runs in its own ep9 process | No | none | **M** ep9-host.mjs:6-18 |
| 2 | Scripts joined into one file. If any script has a "use strict" prologue, the whole realm runs strict (`--script-mode auto`) | the code runs in the loop | unknown | **M**: 10 of 34 realms run strict (jetstream.json notes). Workload files that change from sloppy to strict: FlightPlanner airways.js + waypoints.js, proxy-mobx mobx-bundle.js, proxy-vue vue-bundle.js; the others are only harness glue. Their ratios (0.627, 0.650, 0.753) are not in the worst 10. **G**: speed effect. |
| 3 | `performance.now` = Temporal shim; `performance.mark` / `measure` are no-ops (node: real ones) | now(): yes, 2 calls; mark/measure: outside `start..end` | about 0 | **M**: 152 ns per now() call; mark at :956, measure at :962 sit outside :958-960 |
| 4 | `setTimeout(f)` runs f as a promise job; the delay is ignored (node: a real timer) | only if a timed path calls it | if anything, ep9 gains (no wait) | **M**: setTimeout appears only in library bundles (mobx, vue, and dead code in the inspector payload); **G**: whether a timed path calls it |
| 5 | Preloaded files reach the realm as text, not bytes; `ShellTextDecoder.decode` returns the text | No (only `init()` reads them) | none | **M** section 3 |
| 6 | `load()`, `readFile` of other files, `runString`, binary reads throw | No | none: 34 of 34 complete, 0 failures | **M** jetstream.json `complete: true`, `failures: []` |
| 7 | A fresh ep9 process holds only the realm; node's realm shares its heap with the driver | GC is in the loop | if anything, ep9 gains (smaller heap) | **G** |
| 8 | ep9 compiles everything before the loop; V8 compiles inner functions in iteration 0 | V8: yes | ep9 gains on First | **M** code (section 3). Mac data: node --jitless First / Average = 3.51 (validatorjs), 2.64 (doxbee-async), 1.79 (octane-code-load); ep9 First / Average at most 1.41 over the 34 (sub-mac.json) |
| 9 | node binary: the JetStream run used the runner's node v24.22.1; Path B used the pinned v24.22.0 | - | small | **M** jetstream.json `configs[].version`; run.md "Engines" line |
| 10 | node --jitless runs with `--no-prefetch` (no Wasm for the zlib polyfill); node full prefetches | No | none | **M** jetstream/run.mjs:12; sync-bench.sh:30-33 |

Result: no ep9-only shim, preload, polyfill or file path adds cost inside the timed loop. Items 4, 7
and 8 can only help ep9. **D** from the table. The harness is not why ep9 scores 0.500.

## 5. Path B (Octane-7 / V8 suite v7, tools/bench/cross/run.mjs): how it runs

```
for round in 0..31 (round 0 = warm-up, dropped):            (dp1.sh:22: --rounds 31; --warmup default 1)
  for workload in [15 kernels + empty script] (order rotates):
    for engine in [ep9, ep9-jitless, qjs, node-jitless] (order rotates):
      t = wall time of `ENGINE file.js`, spawn to exit        (run.mjs:396-406)
net(w, e, r)   = t(w, e, r) - t(empty, e, r)                  (run.mjs:462)
ratio(w, e, r) = net(w, e, r) / net(w, ep9, r)    > 1 = ep9 faster   (run.mjs:477-481)
row = median over 31 rounds; suite = geomean of the rows     (run.mjs:506; m2gate.mjs)
```

- The file: a print prelude + Octane's base.js + the kernel file(s) + a driver, as one script
  (octane.mjs:1-40). The driver sets `doWarmup = false`, `doDeterministic = true` and N `run()` calls per
  benchmark (octane.mjs:120-138). N: richards 200, deltablue 100, crypto 8, raytrace 24,
  earley-boyer 8, splay 200, navier-stokes 12 (octane.mjs:59-67; the v8v7.mjs table is the same,
  v8v7.mjs:61-69). **M**.
- So one process = parse + compile of a 16-200 kB program once + N iterations + GC + exit; the
  empty-script time removes process start-up. Net times: 200-533 ms per kernel, typescript 3.9-4.2 s.
  **M** run.md "Median wall time" table. Start-up is 4.7 ms (ep9) and 17.6 ms (node --jitless).
- "Long-running kernels": there are none in the JetStream sense. Each kernel is a short loop over the
  same small program; typescript is the only long one (3.9 s on ep9). **M** run.md.
- node runs the file as `node --jitless file.js`, so the file is a CommonJS module: its top-level
  names are function locals, not globals (run.mjs:399 spawns `engine.bin [...args, file]`). **M** for
  the command; **G** for any speed effect on node.
- RegExp is left out (V8 v7 "7 kernels" = no regexp; Octane-7 has no regexp; workloads.mjs:54-56,
  octane.mjs:11). **M**.
- Eval: of the 7 Octane kernels only earley-boyer contains an `eval` (a Scheme runtime helper,
  `sc_jsNew`, earley-boyer.js:1867). **M** grep; **G** whether it runs.

## 6. The two methods side by side

| | JetStream 3.0, 34 of 63 workloads | Path B: Octane-7 + V8 suite v7 (7 kernels) |
|---|---|---|
| Programs | 34 programs, many kinds: code loading (eval of a 2.1 MB source), RegExp, JSON, promises and async, generators, Proxy, class fields, big ES2015+ libraries, plus 10 Octane programs | 7 classic kernels from 2008-2012 (richards, deltablue, crypto, raytrace, earley-boyer, splay, navier-stokes); RegExp left out |
| Program size | 5 kB to 12 MB per realm (FlightPlanner waypoints.js is 12.2 MB inflated) | 16-200 kB per kernel |
| Processes | 1 per workload, config and rep (ep9: + 1 per realm) | 1 per kernel, engine and round |
| Clock | `performance.now()` inside the engine, around each iteration | wall clock around the whole process |
| Iterations | 20-360 per workload (120 default) | N fixed per kernel (8-200) |
| Warm-up | none; iteration 0 is a sub-score (First) | none inside the process; round 0 dropped |
| Score | `5000 / geomean(T_first, T_worst, T_avg)` per workload; geomean over workloads | median over 31 rounds of net t(other) / t(ep9); geomean over kernels |
| Process start-up | not counted | not counted (net) |
| Parse + compile of the program | not counted for ep9; V8's lazy inner-function compile is in First | counted once (small) |
| Parse + compile the program does at run time (eval) | counted in every iteration (4 workloads) | about none |
| GC pauses | counted; the slowest iterations are one third of the score (Worst) | counted, summed into total time |
| Repeats | 3 reps, median | 31 rounds, median |
| What gives a high score | fast at many kinds of work, fast eval / compile, small worst-case pauses | a fast interpreter loop on calls, property access, arithmetic and allocation |

## 7. Same code, both methods: the method does not change the answer

The 7 Octane-7 kernels are also JetStream workloads. ep9 / node --jitless (> 1 = ep9 faster):

| kernel | JetStream score ratio (median of 3) | Path B net ratio, V8 v7 file | Path B net ratio, Octane file |
|---|---|---|---|
| richards | 1.202 | 1.237 | 1.241 |
| delta-blue | 0.949 (reps: 0.641, 1.041, 1.009) | 1.104 | 1.120 |
| crypto | 1.252 | 1.210 | 1.244 |
| raytrace | 1.133 | 0.862 | 0.863 |
| earley-boyer | 1.092 | 1.153 | 1.124 |
| splay | 1.346 | 1.244 | 1.253 |
| navier-stokes | 1.252 | 1.252 | 1.262 |
| **geomean** | **1.169** | **1.144** | **1.150** |

**M**: jetstream.json `table`; run.md rows "node --jitless". **D**: the geomeans.

The two methods agree on these 7 (1.169 vs 1.144-1.150). Only raytrace differs much (1.133 vs 0.862):
not explained here (**G**: realm vs CommonJS, or iteration count 120 vs N = 24).
So the JetStream scoring rules are not the cause of the 0.500 result. The cause is the other 27
workloads, geomean 0.401 (per-workload.md, section 4):

```
0.500 = 1.169^(7/34) x 0.401^(27/34)
ln:  (7 x 0.156  +  27 x (-0.914)) / 34  =  (1.09 - 24.68) / 34  =  -0.694  ->  e^-0.694 = 0.500
```

**D**. Path B has no workload of the kinds where ep9 is weakest on JetStream: code loading,
RegExp, promise chains, JSON, generators (per-workload.md, sections 2 and 5).

## 8. Plain answer to "what is the difference between JetStream and the other suites?"

1. **Different programs, not different rules.** Path B runs 7 old, small kernels that only test the
   interpreter loop. ep9 wins those (1.144x node --jitless). JetStream 3.0 adds 27 other programs:
   code loading, RegExp, promises, JSON, generators, big libraries. ep9 is at 0.401x node --jitless on
   those 27. **M** + **D**.
2. **JetStream times work that Path B never asks for.** Four workloads compile a big source inside
   every timed iteration (eval). ep9 compiles every function eagerly and has no eval cache; V8
   compiles lazily and can reuse a repeated source. **M** for ep9's code; **G** for how much of the
   gap this is (a profile must show it).
3. **JetStream counts the first iteration and the slowest iterations.** For ep9 this does not hurt
   much: ep9's First is close to its Average. Worst hurts ep9 on 3 workloads (js-tokens,
   doxbee-promise, ai-astar: ep9 Worst / Average 1.5-2.0 on the Mac). **M** Mac data (per-workload.md
   section 7).
4. **The harness is fair to ep9 or better.** No ep9-only shim adds time inside the loop (section 4).
