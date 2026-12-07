# R34: why ep9 is slow on JetStream 3.0, and how JetStream differs from our other suites

Date 2026-12-07. ep9 at ad5fc8af. Speed data: Azure VM ep9-x64 (AMD EPYC 9V45, Linux), a provisional host. Profiles: Mac arm64.

**Marks.** M = measured, or read in the named file or code line. D = derived from M by the stated arithmetic. G = guess, not checked.
**Sources.** [JS] the run JSON, [artifacts/34/jetstream.json](artifacts/34/jetstream.json) · [RUN] the Path B run report of the same VM run (its tables are in [PG] section 5) · [PG] [data pack 1](../measurements/2026-12-07-data-pack-1.md) · [PF] the profile notes · [WL] the workload notes · [H] [artifacts/34/harness.md](artifacts/34/harness.md) · [PW] [artifacts/34/per-workload.md](artifacts/34/per-workload.md), with its data [per-workload.csv](artifacts/34/per-workload.csv) · [PR] the prior-work notes · [MD] the Mac data of the round. [RUN], [PF], [WL], [PR] and [MD] are not in the repo ([artifacts/34/README.md](artifacts/34/README.md)). Code lines are at ad5fc8af of this repo.

**Labels (once).**
- T0 = ep9's bytecode interpreter.
- T1 = ep9's planned template baseline JIT. Its crate (`ep9_baseline`) holds only code-space infrastructure today, and no binary links it (M: `crates/ep9_baseline/src/lib.rs:1-16`). So the "JIT build" and the "jitless build" both run T0.
- IC = inline cache (a per-site memo "this shape: this slot").
- Fuse = a one-way flag that keeps a fast path on until a rare event "pops" it.
- L1 = compile the top level only, and other functions at their first call. L2 = a preparser (`docs/plan/01-front-end.md:181-182`).
- RX0 = ep9's RegExp engine today (a fork of the backtracking `regress` crate). RX1 = a port of V8's irregexp bytecode.
- Realm = the fresh global of one JetStream workload.
- First = the time of iteration 1.
- node --jitless = V8 with no JIT tiers. node full = V8 with all tiers.
- Ratio = ep9 score / node --jitless score (below 1.0 = ep9 slower).
- Log share = a workload's ln(ratio) / the sum over all 34 (-23.589, D from [JS]).
- Path B = our Octane and V8-suite runs (`tools/bench/cross/run.mjs`).

## 1. The answer

```text
ep9 speed against node --jitless (geomean; 1.0 = same speed)
  Path B, V8-suite-7 kernels            1.147   ###########|
  JetStream, the 7 shared kernels       1.169   ###########|
  JetStream, the other 27 workloads     0.401   ####       |
  JetStream, all 34                     0.500   #####      |    0.500 = 1.169^(7/34) x 0.401^(27/34)  (D)
```

- **Different programs, not different rules.** JetStream 3.0 runs kinds of work that our Octane-7 and V8-suite-7 subsets leave out. Two of them are Octane 2.0 tests that Path B does not run: RegExp (JetStream regexp-octane, 0.230) and CodeLoad (octane-code-load, 0.261) (M: `third_party/bench-octane/run.js:36,43`; `tools/bench/cross/octane.mjs:10-11`). On the 7 kernels that both suites name, ep9 is ahead in JetStream too (1.169, D: [JS]).
- **The gap is in 13 workloads.** The 13 workloads below 0.5 hold 83.6% of the log gap (D). The 6 profiled ones (51.4%) spend their time in four places (M: [PF] 2): the eval compile, the backtracking RegExp engine, Promise jobs and `Array.prototype.indexOf`. The other 7 (32.2%) have no profile. Their work counts and code point to RegExp, `Array.prototype.shift`, Promise/async and JSON (M for the counts: [WL] 2-3; G for where the time goes).
- **Why those places are slow.** There, ep9 runs Rust code that follows the spec steps one by one, with no fast path for the common case (M: [WL] 5). V8 keeps its fast paths there even with --jitless, because its built-ins are machine code made when V8 is built (M: [PR] 2.3). So this part of the gap is not a JIT gap (D).
- **T0 does not explain the worst 13, but it is not free.**
  - On ES5 kernels, T0 is fast: crypto is 99.6% T0 and ep9 is 1.72x node --jitless; splay is 73% T0 and 1.50x (M: [PF] F7, Mac).
  - On ai-astar, T0 handlers are 22.4% of CPU. With `indexOf` fixed, ep9 would still be about 1.3x slower (D: [PF] 4.4).
  - ep9 is slower on Path B raytrace (0.862, M: [RUN]; not profiled).
  - Private fields `#x` have no IC (M: `interp/slow/private.rs:16`; cause 7).
  - Generators, async functions, spread and for-of go through Rust runtime calls (M: `interp/slow/mod.rs:11-27`). Their cost is not measured (G).
  - T0 was not checked on the 12 unprofiled workloads below 1.0 (18.9%).

## 2. How JetStream differs from Path B

| | Path B: Octane-7 (7 of the 15 Octane 2.0 programs) and V8-suite-7 (the same 7 kernels from V8 v7) | JetStream 3.0, M2 list (34 of 63) |
|---|---|---|
| Programs | richards, deltablue, crypto, raytrace, earley-boyer, splay, navier-stokes (2008-2012). No RegExp, no CodeLoad (M: `octane.mjs:10-11`, `workloads.mjs:53-55`) | 10 Octane programs and 24 others: code loading, RegExp, JSON, Promise/async, generators, Proxy, class fields, large libraries (M: [H] 6, [WL] 4) |
| Style | ES3/ES5: `var`, functions and prototypes (M: [WL] 4) | ES2015+: classes, arrows, generators, `async`/`await`, sticky and Unicode regexes (M: [WL] 4) |
| Built-in calls per iteration | 0 to 46,860 (M: [WL] 4) | 26k-614k regex runs, 170k `then`, 4.8 M elements scanned by `indexOf`, 1.66 M moved by `shift` (M: [WL] 3, Mac counts) |
| Compile inside the score | once per process, 16-200 KB (M: [H] 5) | an eval in every timed iteration: 4 workloads, 3 where the compile is most of the time (M: [H] 3; mobx-startup is cause 8) |
| Clock and score | whole-process wall time minus the empty-script time; median of 31 rounds (M: [H] 5) | `performance.now()` around each iteration; 5000 / geomean(First, worst 4, average); 1 ms floor per iteration; median of 3 reps (M: [H] 2) |
| ep9 result | 1.934x QuickJS (Octane-7); 1.147x node --jitless (V8-suite-7); TypeScript 1.062x node --jitless (M: [PG] 5, [RUN]:40) | 0.500x node --jitless (M: [JS] `summary`) |

- Path B's Octane number leaves out Octane's own RegExp, CodeLoad, Box2D, pdfjs, mandreel, gbemu and zlib programs. TypeScript runs as a separate Path B row (M: `bench-octane/run.js:31-49`). The M2 list keeps regexp, code-load and Box2D from that set (M: `expectations/jetstream-m2.txt`).
- Path B's one large program, Octane's TypeScript compiler, gives ep9 only 1.062x node --jitless, against 1.147 on the 7 kernels (M: [RUN]:40). The lead already shrinks on big, varied code (D, one data point).
- The 1.93x against QuickJS and the 1.15x against node --jitless do not conflict. Together they put node --jitless at about 1.68-1.69x QuickJS on these 7 kernels (D: [PR] 3; 1.686 for the V8 v7 file, 1.680 for the Octane file). That matches the earlier estimate of 1.5-1.7x (`docs/research/07-rust-engine-landscape.md:22`).
- The Path B suite values are the m2gate statistic (the median of the per-round geomeans): 1.934 and 1.147 (M: the gate log of the run, not in the repo). The geomeans of the 7 per-kernel medians against node --jitless are 1.144 (V8 v7 file) and 1.150 (Octane file) (D from [RUN]). The kernel-by-kernel comparisons below use the second form.
- The M2 list keeps only the workloads that need no TypedArray/ArrayBuffer/DataView, BigInt, SharedArrayBuffer/Atomics, Intl, Temporal, dynamic import, Worker or Wasm (M: [PR] 1.1; `docs/plan/09-milestones.md:110`). The score on the full 63 is not known (G).

## 3. All 34 workloads

`#` = the ratio on a log scale, `|` = 1.0. The right column is the running log share, worst first (D: [JS] `table`, median of 3 reps). Tags: C code load, R RegExp, A Array built-ins, P Promise/async, J JSON, F private fields, K a shared Path B kernel, ? no cause found. `*` = profiled on the Mac ([PF]).

```text
multi-inspector-code-load     C*   0.051 ######                                  |     12.6%
first-inspector-code-load     C*   0.087 ############                            |     23.0%
doxbee-promise                P*   0.097 #############                           |     32.8%
ai-astar                      A*   0.208 ######################                  |     39.5%
regexp-octane                 R*   0.230 #######################                 |     45.7%  <- worst 5
octane-code-load              C*   0.261 #########################               |     51.4%
doxbee-async                  P    0.297 ##########################              |     56.6%
OfflineAssembler              R    0.301 ##########################              |     61.7%
json-stringify-inspector      J    0.302 ##########################              |     66.7%
UniPoker                      R/A  0.332 ###########################             |     71.4%  <- worst 10
js-tokens                     R    0.344 ############################            |     75.9%
validatorjs                   R    0.368 ############################            |     80.2%
json-parse-inspector          J    0.445 ###############################         |     83.6%  <- all 13 below 0.5
Basic                         ?    0.533 #################################       |     86.3%
mobx-startup                  ?    0.568 #################################       |     88.7%
raytrace-private-class-fields F    0.590 ##################################      |     90.9%
Sunspider                     ?    0.595 ##################################      |     93.1%
FlightPlanner                 ?    0.627 ###################################     |     95.1%
Air                           ?    0.643 ###################################     |     96.9%
proxy-mobx                    ?    0.650 ###################################     |     98.8%
hash-map                      ?    0.686 ####################################    |    100.4%
cdjs                          ?    0.743 #####################################   |    101.6%
proxy-vue                     ?    0.753 #####################################   |    102.8%
Babylon                       ?    0.790 #####################################   |    103.8%
ML                            ?    0.807 ######################################  |    104.7%
delta-blue                    K    0.949 ####################################### |    105.0%
raytrace-public-class-fields  ?    0.995 ####################################### |    105.0%
Box2D                         ?    1.030 ########################################     104.8%
earley-boyer                  K    1.092 #########################################    104.5%
raytrace                      K    1.133 #########################################    103.9%
richards                      K    1.202 ##########################################   103.2%
navier-stokes                 K    1.252 ###########################################  102.2%
crypto                        K*   1.252 ###########################################  101.3%
splay                         K*   1.346 ###########################################  100.0%
                                         1/32    1/16    1/8     1/4     1/2     1       2
```

delta-blue: one ep9 rep is an outlier (score 72.4, against 117.6 and 107.1). The median of the per-rep ratios is 1.009 (M/D: [JS] `runs`).

## 4. Causes, by share of the log gap

| # | group | share (D) | what ep9 does (M unless marked) | node --jitless |
|---|---|---|---|---|
| 1 | C: 3 code-load | 28.6% | Compiles every function of eval code, every time. There is no lazy path (`ep9_frontend/src/lazy.rs:1-2`) and no eval cache (`ep9_cli/src/run.rs:386-388`). About 113 ms per eval of the 2.1 MB text: bytecode generation 65.3%, oxc parse 4.9% (Mac, [PF] F1). On octane-code-load, the eval compile is 84.4% of the isolate thread's wall time ([PF] 4.6) | About 10.3 ms per new text (lazy), 33 ms with `--no-lazy --no-lazy-eval` ([MD] `node-flags.jsonl`). Even eager V8 is 4.3x faster than ep9 on octane-code-load ([PF] 4.6). On multi, 100 of the 119 later iterations hit V8's eval cache. A hit costs about 0.2 ms ([WL] 7), but JetStream counts it as 1 ms, so node's mean over iterations 2-120 is 2.4 ms ([MD] `iters-summary.json`) |
| 2 | R: regexp-octane, OfflineAssembler, js-tokens, validatorjs | 20.1% | RX0, a backtracking engine. RX1 is not called yet (`ep9_rx1/src/lib.rs:21`). On regexp-octane: RegExp exec 44.6% of CPU, of which the backtracker is 35.0%; match objects 12.3%; atom interning 9.6% ([PF] F5). The other 3 run 32k-433k regexes per iteration ([WL] 2-3) and have no profile | Irregexp bytecode (`flag-definitions.h:994`). V8 also has RegExp result caches; whether they hit is open question 3 (G) |
| 3 | R/A: UniPoker | 4.7% | 26,162 regex runs with the `u` flag. `shift` moves 1,660,000 elements one by one through the generic path (`array.rs:1743-1789`) ([WL] 2). No profile | `shift` is one memmove when the new length is 100 or less (`array-shift.tq:11-37`) |
| 4 | P: doxbee-promise, doxbee-async | 15.0% | doxbee-promise: all of the isolate thread's work (81.2% of CPU) runs inside the microtask checkpoint. Inside it (inclusive): `Promise.prototype.then` 23.8%, `new_promise_capability` 20.4%, allocation slow path 17.1%, `closure_info` 7.9% (a String + SipHash key per call, `jobs.rs:292-299`), `species_constructor` 5.1%. GC is 10.0% of wall time ([MD] `profiles/doxbee-promise.an.json`, [PF] F4). doxbee-async: 2 new closures per `await` (`interp/slow/async_fn.rs:14-17`); no profile | When the species chain is intact, `then` makes only the new promise (`promise-then.tq:36-57`) |
| 5 | J: json-stringify-inspector, json-parse-inspector | 8.5% | Spec steps per object and key, with no shape-walk fast path (`json/stringify.rs`; [WL] 2, json-stringify-inspector row, and [WL] 5). No profile, so where the time goes is G | C++ fast serializer (`json-stringifier.cc:604,2204`) |
| 6 | A: ai-astar | 6.7% | `indexOf` is 59.2% of CPU. Per element it polls for interrupts. Then `try_has_index` (`property.rs:2124-2128`) and `get_index` (`:2145-2154`) each format k as decimal digits, so twice per element (`array.rs:2362-2377`; `index_digits` is 12.6% self). `push` is 10.3%, on its slow path because of the harness Proxy (section 5). T0 handlers are 22.4% ([PF] F2, 4.4) | About 0.15 ns per element (Mac, [WL] 7) |
| 7 | F: raytrace-private-class-fields | 2.2% | 0.590, against 0.995 for raytrace-public-class-fields ([JS] for the ratios; [WL] 4 for the same algorithm). `#x` access has no IC (`interp/slow/private.rs:16`) | |
| 8 | ?: 12 workloads below 1.0 | 18.9% | No profile, no cause. mobx-startup also evals a 72 KB bundle in each iteration (`mobx/benchmark.js:42`). Node's time does not depend on its eval cache there (M by verifier 2, Mac, 1 run each: 44.1 ms with the cache, 38.4 ms without). ep9's compile is about 4 ms of its 73 ms (G: scaled from 113 ms per 2.1 MB). So most of its gap is in running the code; the cause is unknown | |
| 9 | K: delta-blue | 0.2% | 0.949, but the ep9 rep spread is 42.2% ([PW] 2); see the note under the chart | |
| 10 | the 7 at 1.0 or more | -5.0% | 6 shared kernels and Box2D | |
| | **total** | **100%** (rows rounded) | (D: [JS]) | |

**Checked, and not the main cause:**
- **Scoring rules.** 6 of the 7 shared kernels are the same code in both harnesses. raytrace is an ES6-class rewrite in JetStream (M: `bench-jetstream/Octane/raytrace.js:9-11`). On those 6, JetStream gives 1.175 and Path B gives 1.199-1.206 (D). With raytrace, the geomeans differ by at most 2.2% (1.169, against 1.144-1.150) (D). Kernel by kernel, they differ most on raytrace (1.133 against 0.862: a different source) and delta-blue (0.949, which is noisy, against 1.104-1.120).
- **Start-up, load and the first iteration.** ep9's First / average is 0.94-1.06 on the 8 profiled workloads (M: [PF] 2, Mac). On the Mac, 30 of 33 workloads have more than 96% of ep9's process time inside the timed loop. FlightPlanner has 71.6% outside it, because it loads a 12.2 MB data script (M: [H] 3, Mac runs).
- **JIT build against jitless build.** The jitless build scores 1.4% higher: +3.6%, +0.5% and +1.4% per rep, so it is ahead in all 3. Path B gives the same sign (1.152 against 1.147) (D: [JS] `runs`; M: [PG] 5). Both builds run T0, so this is not a JIT effect. 1.4% is too small to change the 0.500. Its cause was not checked.
- **GC.** It has a large share only on doxbee-promise (10.0% of wall time) and on splay (8.2%, where ep9 still wins) (M: [PF] 2).
- Side note, memory: ep9 keeps every compiled eval unit (`abi/script.rs:139`). Peak RSS on multi-inspector-code-load is 1.9 GiB (2.04 GB) (M: [MD] `gcstats.txt` line 1). This is not a speed cause here (GC is 1.7% of wall time).

## 5. Levers

| cause | lever | state at ad5fc8af (M) |
|---|---|---|
| 1 | L1 lazy compile | Planned for M4 (`09-milestones.md:126`). "The lazy path is not" built (`lazy.rs:1-2`). Eval is not a lazy target yet (`lazy.rs`, decision Z5) |
| 1 | eval cache | None found (grep, [PF] F1) |
| 1 | L2 preparser, or cheaper full-text passes | After a P-gate (`01-front-end.md:182`) |
| 1 | faster bytecode generator (65.3% of compile): **useful only until L1** | Not started |
| 2, 3 | RX1 | Parser and compiler steps only ([PR] 1.5). M5 exit gate: RegExp kernel ≥ 0.8x node --jitless (`09-milestones.md:146`) |
| 4 | species fast path | The fuse "Promise.then lookup" is declared (`fuse.rs:206`), but `species_constructor` does not use it (`promise.rs:273-306`) |
| 3, 6 | dense-array fast paths for `indexOf` and `shift` | The M2 scope asks for "Human fast paths for hot builtins" (`09-milestones.md:102`). Not built for these |
| 7 | IC for private names | None (`private.rs:16`) |
| JIT | T1 (M5; gate: Octane-7 ≥ 2.0x / 3.5x QuickJS, `09-milestones.md:143`) and T2 (M7; Octane-7 ≥ 10x QuickJS, `:163`; JetStream gate against node full, `:165`) | A JIT speeds up JS bytecode only. It does not speed up the compiler, the RegExp engine or the Rust built-ins, where the 6 profiled worst workloads spend most of their time (D). It can help the T0 part of the other workloads (G: not measured) |

**Expected effect** (D: [JS], [PW] 4). If a group ran at node --jitless speed, the list ratio would move from 0.500 to: 0.610 (the 3 code-load), 0.686 (the worst 5), 0.820 (the worst 10), 0.892 (all 13 below 0.5).
- Code load: with L1, testN's body is not compiled (it is never called), so bytecode generation (65.3%) drops out. The passes over the full 2.1 MB stay: prescan, oxc parse, oxc_semantic, scope analysis and depth checks. These are 27.9%, about 31 ms on the Mac, against node's 10.3 ms (D from [PF] F1; G that L1 keeps all of them). So after L1, the next lever is L2 or a cheaper full-text pass. A faster bytecode generator helps only until L1 lands, and on eval code that runs (octane-code-load).
- node full is 4.07x node --jitless on this list (D: 559.77 / 137.68). The JIT tiers aim at that distance. It is not part of the 0.500.

**Harness effects.**
- The JetStream Proxy pops ep9's no-elements fuse. The harness sets it as the `__proto__` of `globalThis.JetStream` and of its `preload` and `resources` objects (`JetStreamDriver.js:691-703`). That pops the fuse (`shape.rs:1553-1556`; `exotic.rs:275-282`).
  - The fuse gates `push` (`natives.rs:1637`), the keyed-store append IC (`keyed_ic.rs:232`), element adds (`property.rs:518`, `:532`) and index lookups (`property.rs:2083`).
  - So in all 34 realms, an array that grows by `a[i] = v` takes the slow path (M: code).
  - V8's matching protector does not pop here (`isolate.cc:7103-7116`).
  - Measured without the Proxy: about 10% on ai-astar, and below the noise on 7 others. The other 26 are not measured (M: [MD] `noproxy.jsonl`; G for the 26).
- The 1 ms floor applies to each iteration, not to the score. On the Mac, 100 of the 120 node --jitless iterations on multi hit it (M: `iters-summary.json`, `clamped`). So the line in [H] 2 that "no config is near the floor" is wrong. The floor lowers node's score, not ep9's (D: ep9 iterations there take more than 100 ms). Whether the VM run also hits the floor is not measured (G).
- The other ep9-only differences can only help ep9 ([H] 4):
  - eager compile before the loop (M: code and Mac data);
  - `setTimeout` runs as a promise job (G whether a timed path calls it);
  - a smaller heap in ep9's own process (G).

## 6. Open questions

1. Profile the 7 unprofiled workloads below 0.5 (32.2%) and the 12 "?" workloads (18.9%). How much of their time is T0, built-ins or GC?
2. Run the noproxy variant on all 34.
3. Does V8's RegExp result or split cache (`runtime-regexp.cc:848-908`, `:1343-1499`) hit on regexp-octane, OfflineAssembler or js-tokens? ep9 has no such cache (M: grep). Measure node --jitless with a counter, or with fresh subject strings.
4. Which construct of Octane's Prototype.js raytrace (`Class.create`, `initialize.apply(this, arguments)`) makes ep9 0.862 in Path B? (G)
5. What makes the jitless build 1.4% faster than the JIT build?
6. Does the VM run hit the 1 ms floor on multi-inspector-code-load?
7. The run has 3 reps on a provisional host. A gate needs 7 or more (M: `docs/plan/10-quality.md:147`). These ratios are a record, not a gate reading.

## Checks

**Note.** The report file was not on disk when the verifiers ran; both checked the synthesis text in the workflow. This text rebuilds the report from the parts ([PF], [WL], [H], [PW], [PR]) with every accepted fix in place.

**What the 2 verifiers checked.**
- Verifier 1 (numbers) recomputed these values from [JS], [RUN], [PG] and the profile files:
  - the list ratio (0.4997) and the sum of ln ratios (-23.589);
  - the 7 / 27 split (1.169 / 0.401);
  - the worst 5 / 10 / 13 (45.7 / 71.4 / 83.6%; 0.686 / 0.820 / 0.892);
  - all group shares and the per-rep ratios;
  - every bar and running share;
  - most of the cited code and plan lines.
- Verifier 2 (engine and harness) checked the text against the JetStream driver at 06785cf8, the V8 clone at 932ddd7c, the Octane and V8 v7 checkouts and the ep9 code. It also ran node --jitless twice on mobx-startup.
- I checked each issue again against the same files before I applied it.

**What changed.**
- Framing:
  - Octane-7 is 7 of the 15 Octane programs, and Octane's own RegExp and CodeLoad tests are 2 of the 6 worst (V1).
  - JetStream's raytrace is a rewrite, not the same code (V6).
  - Path B TypeScript (1.062) is added (V14).
- Wrong numbers:
  - The "2.4 ms eval-cache hit" is a mean of misses and of hits counted at the 1 ms floor. A hit is 0.2 ms. The report now uses one lazy value, 10.3 ms, from node-flags.jsonl (N1, V2).
  - The bytecode-generator conclusion is now "useful only until L1"; after L1, about 31 ms of full-text passes stay (V3).
  - The Promise row gives the profile shares inside the checkpoint (N5).
- Scope of claims:
  - "Five places" is M only for the 6 profiled workloads (N2, V12).
  - The T0 claim is limited to ES5 kernels. It now names ai-astar, Path B raytrace, private fields and the 12 unchecked workloads (N3, V5).
  - The JIT row: the T1 gates are against QuickJS, and a JIT can help T0-bound code (N4, V7). T1 is now "planned", and its crate holds only infrastructure (V7).
- The Proxy fuse also turns off the keyed-store append IC and element adds. V8 does not pop here. 26 workloads are not measured (V4).
- Smaller fixes:
  - kernel-by-kernel differences under "scoring rules" (N6);
  - the delta-blue row and its per-rep median (N7, V10);
  - one statistic per comparison, with 1.147 against 1.144 explained (N8);
  - the wording on the JIT and jitless builds (N9, V15);
  - "do not conflict" and 1.68-1.69 (N10);
  - the citation labels (N11) and the full feature list (N12);
  - the `try_has_index` and `get_index` lines instead of the test-only `has_index` (N13, V11);
  - marks changed to D or G, "on the Mac" added, and GiB (N14);
  - the fuse is declared, not missing (N15);
  - the 0.995 bar is now left of the 1.0 mark (N16);
  - mobx-startup's eval (V8);
  - UniPoker as its own R/A row (V9);
  - V8's RegExp caches as open question 3 (V13);
  - the 1 ms floor note (V16).

**Rejected or changed, and why.**
- V7's last sentence, "the plan sets T1/T2 targets against node full", is wrong for T1: the M5 gates are against QuickJS (`09-milestones.md:143`). I used N4's text.
- V15 says "so the JIT build's hooks cost about 1.4%". The cause was not checked, so I kept "cause not checked" (N9). I kept V15's point that the sign is the same in all 3 reps and in Path B.
- V5 gives "generators, async, spread and for-of run through interp/slow" as a cause. But `interp/slow/` holds the runtime entries of all cold blocks, including property access and calls (`interp/slow/mod.rs:1-27`). Being there does not show a slow path. I kept private fields as a cause (M: no IC) and marked the others G.
- V9's two "up to" bounds would count UniPoker twice. UniPoker has its own row, so the rows still sum to 100%.
- N3 says Path B raytrace's time "is T0". It is not profiled, so the report says only that ep9 is slower there.
- N4 cites `09-milestones.md:164` for "Octane-7 ≥ 10x QuickJS". That line is `:163`; `:164` is the TS workload line.
- V16 asks to fix [H] 2. I did not edit harness.md, because it is another part's file. The correction is in section 5.
