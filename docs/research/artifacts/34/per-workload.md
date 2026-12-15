# JetStream 3.0, per workload: ep9 vs node (34 of 63 workloads)

ep9 at ad5fc8af. Run: Azure VM ep9-x64 (AMD EPYC 9V45, 32 CPUs, Linux), 2026-12-07 07:20-08:21 UTC,
provisional host (a VM, not a gate host). Written 2026-12-07 by the "per-workload + harness + scoring" agent.
Companion files: per-workload.csv (all numbers), harness.md (how the runs measure).

Marks: **M** = measured by me, or read in a named file. **D** = derived from M (arithmetic or reasoning
given). **G** = guess, not checked.

Labels used once here:

- **ep9 JIT build** = `target/release/ep9` ("features jit; preset jit"); **ep9 jitless build** =
  `target/jitless/release/ep9` ("features none"). Both run **T0**, ep9's bytecode interpreter. The task
  brief says **T1** (ep9's template baseline JIT) is in the tree but in no binary (from the brief; not
  checked by me).
- **node --jitless** = node v24.22.1 with `--jitless` (V8 bytecode interpreter only) and the JetStream
  flag `--no-prefetch`. **node full** = the same node with all V8 tiers. (**M**: jetstream.json `configs`.)
- **ratio** = ep9 score / node score. JetStream scores: higher = faster, so a ratio below 1 = ep9 slower.
- **First / Worst / Average** = JetStream's 3 sub-scores of a workload (harness.md section 2).

Source: `jetstream.json` (this dir) (key `table` =
median of 3 reps per workload and config; key `runs` = the 408 raw runs). Command: `dp1.sh` (the data-pack VM script, not in the repo) line 24.
Scratch scripts: `analyze.py`, `dump.mjs`, `run-sub.mjs`, `decomp.py` in
the agent's scratch dir (not in the repo).

## 1. Headline (M, jetstream.json `summary`)

| config | geomean score (34 workloads) | ratio to node --jitless |
|---|---|---|
| ep9 JIT build | 68.79 | 0.500 |
| ep9 jitless build | 69.74 | 0.507 |
| node --jitless | 137.68 | 1 |
| node full | 559.77 | 4.066 |

ep9 JIT build / node full = 0.123 (**D**: 68.79 / 559.77). All 34 workloads complete in all 4 configs,
3 of 3 reps, 0 failures (**M**: `complete: true`, `missing: []`, `failures: []`).

## 2. All 34 workloads, worst first (M: jetstream.json `table`; ratios D)

"iters" = JetStream iteration count (**M**: the driver's Benchmark objects, scratch `plans.json`).
"ep9 rep spread" = (max - min) / median of the 3 ep9 JIT-build scores.

| # | workload | JetStream tags | iters | ep9 JIT build | node --jitless | ep9 / jitless | ep9 / full | jitless build / JIT build | ep9 rep spread |
|---|---|---|---|---|---|---|---|---|---|
| 1 | multi-inspector-code-load | codeload, inspector | 120 | 23.34 | 458.60 | **0.051** | 0.056 | 1.030 | 15.5% |
| 2 | first-inspector-code-load | codeload, inspector | 120 | 23.81 | 272.46 | **0.087** | 0.088 | 0.946 | 4.2% |
| 3 | doxbee-promise | promise, simple | 120 | 22.25 | 228.74 | **0.097** | 0.069 | 1.021 | 7.7% |
| 4 | ai-astar | seamonster | 120 | 28.74 | 138.36 | **0.208** | 0.036 | 1.023 | 8.7% |
| 5 | regexp-octane | octane, regexp | 120 | 51.94 | 225.69 | **0.230** | 0.071 | 0.960 | 4.4% |
| 6 | octane-code-load | codeload, octane | 120 | 310.67 | 1188.33 | **0.261** | 0.240 | 1.001 | 2.2% |
| 7 | doxbee-async | simple | 120 | 51.79 | 174.52 | **0.297** | 0.179 | 0.993 | 1.6% |
| 8 | OfflineAssembler | rexbench | 80 | 19.66 | 65.27 | **0.301** | 0.107 | 0.982 | 1.7% |
| 9 | json-stringify-inspector | inspector, json, seamonster | 20 | 117.58 | 389.25 | **0.302** | 0.301 | 0.978 | 2.5% |
| 10 | UniPoker | rexbench | 120 | 40.42 | 121.69 | **0.332** | 0.058 | 0.999 | 9.9% |
| 11 | js-tokens | generators | 120 | 33.69 | 97.81 | **0.344** | 0.085 | 0.995 | 3.7% |
| 12 | validatorjs | regexp | 120 | 111.90 | 304.17 | **0.368** | 0.265 | 1.028 | 5.2% |
| 13 | json-parse-inspector | inspector, json, seamonster | 20 | 102.52 | 230.36 | **0.445** | 0.379 | 0.989 | 3.2% |
| 14 | Basic | ares | 120 | 155.63 | 292.11 | **0.533** | 0.144 | 1.022 | 2.5% |
| 15 | mobx-startup | es6, mobx, startup | 30 | 41.17 | 72.47 | **0.568** | 0.241 | 0.998 | 0.6% |
| 16 | raytrace-private-class-fields | classfields | 120 | 17.63 | 29.85 | **0.590** | 0.037 | 1.070 | 5.8% |
| 17 | Sunspider | sunspider | 120 | 70.85 | 119.11 | **0.595** | 0.078 | 0.997 | 0.6% |
| 18 | FlightPlanner | rexbench | 120 | 214.53 | 342.20 | **0.627** | 0.182 | 0.972 | 2.2% |
| 19 | Air | ares | 120 | 165.65 | 257.52 | **0.643** | 0.301 | 1.064 | 1.2% |
| 20 | proxy-mobx | proxy | 360 | 476.03 | 732.15 | **0.650** | 0.400 | 1.028 | 2.3% |
| 21 | hash-map | simple | 120 | 35.25 | 51.36 | **0.686** | 0.079 | 1.013 | 8.2% |
| 22 | cdjs |  | 60 | 30.34 | 40.82 | **0.743** | 0.128 | 1.003 | 1.7% |
| 23 | proxy-vue | proxy | 120 | 290.14 | 385.25 | **0.753** | 0.447 | 1.017 | 14.6% |
| 24 | Babylon | ares | 120 | 157.80 | 199.81 | **0.790** | 0.183 | 1.030 | 3.2% |
| 25 | ML | ares | 60 | 8.88 | 11.00 | **0.807** | 0.049 | 1.050 | 2.3% |
| 26 | delta-blue | octane | 120 | 107.13 | 112.94 | **0.949** | 0.063 | 1.065 | 42.2% |
| 27 | raytrace-public-class-fields | classfields | 120 | 43.28 | 43.50 | **0.995** | 0.073 | 1.035 | 3.5% |
| 28 | Box2D | octane | 120 | 69.98 | 67.96 | **1.030** | 0.114 | 1.043 | 15.3% |
| 29 | earley-boyer | octane | 120 | 167.86 | 153.66 | **1.092** | 0.243 | 1.075 | 7.2% |
| 30 | raytrace | octane | 120 | 60.07 | 53.00 | **1.133** | 0.097 | 1.033 | 4.1% |
| 31 | richards | octane | 120 | 92.36 | 76.87 | **1.202** | 0.064 | 0.991 | 5.2% |
| 32 | navier-stokes | octane | 120 | 141.11 | 112.73 | **1.252** | 0.110 | 1.058 | 1.7% |
| 33 | crypto | octane | 120 | 105.86 | 84.56 | **1.252** | 0.059 | 1.017 | 0.8% |
| 34 | splay | octane | 120 | 105.19 | 78.12 | **1.346** | 0.403 | 0.959 | 3.9% |

ep9 / node --jitless, log scale (`#` = the ratio, `|` = 1.0, ep9 equal to node --jitless):

```
multi-inspector-code-load     0.051 ######                                  |
first-inspector-code-load     0.087 ############                            |
doxbee-promise                0.097 #############                           |
ai-astar                      0.208 ######################                  |
regexp-octane                 0.230 #######################                 |
octane-code-load              0.261 #########################               |
doxbee-async                  0.297 ##########################              |
OfflineAssembler              0.301 ##########################              |
json-stringify-inspector      0.302 ##########################              |
UniPoker                      0.332 ###########################             |
js-tokens                     0.344 ############################            |
validatorjs                   0.368 ############################            |
json-parse-inspector          0.445 ###############################         |
Basic                         0.533 #################################       |
mobx-startup                  0.568 #################################       |
raytrace-private-class-fields 0.590 ##################################      |
Sunspider                     0.595 ##################################      |
FlightPlanner                 0.627 ###################################     |
Air                           0.643 ###################################     |
proxy-mobx                    0.650 ###################################     |
hash-map                      0.686 ####################################    |
cdjs                          0.743 #####################################   |
proxy-vue                     0.753 #####################################   |
Babylon                       0.790 #####################################   |
ML                            0.807 ######################################  |
delta-blue                    0.949 ####################################### |
raytrace-public-class-fields  0.995 ########################################|
Box2D                         1.030 ########################################|
earley-boyer                  1.092 #########################################
raytrace                      1.133 #########################################
richards                      1.202 ##########################################
navier-stokes                 1.252 ###########################################
crypto                        1.252 ###########################################
splay                         1.346 ###########################################
                                    +       +       +       +       +       +       +
                                    1/32    1/16    1/8     1/4     1/2     1       2
```

## 3. Spread (D, from section 2)

| band of ep9 / node --jitless | workloads | which |
|---|---|---|
| 1.0 or more (ep9 faster) | 7 | Box2D, earley-boyer, raytrace, richards, navier-stokes, crypto, splay |
| 0.5 to 1.0 | 14 | Basic ... raytrace-public-class-fields |
| 0.25 to 0.5 | 8 | octane-code-load, doxbee-async, OfflineAssembler, json-stringify-inspector, UniPoker, js-tokens, validatorjs, json-parse-inspector |
| below 0.25 | 5 | multi-inspector-code-load, first-inspector-code-load, doxbee-promise, ai-astar, regexp-octane |

Below 0.5 in total: 13 of 34. Below 0.25 is a subset of below 0.5.
Per rep (**D**, `runs`): 7 / 8 / 9 workloads at 1.0 or more, and 5 / 4 / 5 below 0.25. The ones near a
band edge are delta-blue (0.949), raytrace-public-class-fields (0.995), Box2D (1.030) and
octane-code-load (0.261).

## 4. How much of the gap the worst workloads explain (D, log-share arithmetic)

The list ratio is a geometric mean, so each workload adds ln(ratio) / 34 to ln(list ratio):

```
ln(list ratio) = (1/34) x sum over 34 of ln(ratio_i)
sum of ln(ratio_i)  = -23.589
mean                = -23.589 / 34 = -0.6938
list ratio          = e^-0.6938    = 0.4997   (matches 0.500 in the summary)
```

Running sum, worst first:

| # | workload | ratio | ln(ratio) | running sum | share of -23.589 |
|---|---|---|---|---|---|
| 1 | multi-inspector-code-load | 0.051 | -2.978 | -2.978 | 12.6% |
| 2 | first-inspector-code-load | 0.087 | -2.437 | -5.416 | 23.0% |
| 3 | doxbee-promise | 0.097 | -2.330 | -7.746 | 32.8% |
| 4 | ai-astar | 0.208 | -1.572 | -9.318 | 39.5% |
| 5 | regexp-octane | 0.230 | -1.469 | **-10.787** | **45.7%** |
| 6 | octane-code-load | 0.261 | -1.342 | -12.128 | 51.4% |
| 7 | doxbee-async | 0.297 | -1.215 | -13.343 | 56.6% |
| 8 | OfflineAssembler | 0.301 | -1.200 | -14.543 | 61.7% |
| 9 | json-stringify-inspector | 0.302 | -1.197 | -15.740 | 66.7% |
| 10 | UniPoker | 0.332 | -1.102 | **-16.842** | **71.4%** |

- Worst 5: -10.787 / -23.589 = **45.7%** of the log gap. Worst 10: -16.842 / -23.589 = **71.4%**.
- The 7 workloads at 1.0 or more add +1.173, so the negative part alone is -24.762. Of that, the worst 5
  are 43.6% and the worst 10 are 68.0%.
- What-if, worst 5 at 1.0 (ep9 equal to node there): e^((-23.589 + 10.787) / 34) = e^-0.3765 = **0.686**.
  Worst 10 at 1.0: e^((-23.589 + 16.842) / 34) = e^-0.1984 = **0.820**.
- What-if, worst 5 left out (29 workloads): e^(-12.802 / 29) = 0.643. Worst 10 left out (24): e^(-6.747 / 24) = 0.755.
- Stable over reps: worst 5 share 44.7% / 46.1% / 46.1% and worst 10 share 69.6% / 72.2% / 72.4% in reps
  0 / 1 / 2; the worst 4 are the same 4 in each rep (**D**, `runs`).

## 5. By kind of work (JetStream's own tags; D)

A workload can have more than one tag. "share" = the tag's part of the sum -23.589.

| tag | n | geomean ep9 / node --jitless | share of the log gap | workloads |
|---|---|---|---|---|
| codeload | 3 | 0.105 | 28.6% | multi-inspector-code-load, first-inspector-code-load, octane-code-load |
| inspector | 4 | 0.156 | 31.5% | the 2 inspector code-load ones, json-stringify-inspector, json-parse-inspector |
| simple | 3 | 0.271 | 16.6% | doxbee-promise, doxbee-async, hash-map |
| seamonster | 3 | 0.303 | 15.2% | ai-astar, json-stringify-inspector, json-parse-inspector |
| regexp | 2 | 0.291 | 10.5% | regexp-octane, validatorjs |
| rexbench | 3 | 0.397 | 11.7% | OfflineAssembler, UniPoker, FlightPlanner |
| json | 2 | 0.367 | 8.5% | json-stringify-inspector, json-parse-inspector |
| generators | 1 | 0.344 | 4.5% | js-tokens |
| startup | 1 | 0.568 | 2.4% | mobx-startup |
| sunspider | 1 | 0.595 | 2.2% | Sunspider (12 parts) |
| ares | 4 | 0.684 | 6.4% | Basic, Air, Babylon, ML |
| proxy | 2 | 0.700 | 3.0% | proxy-mobx, proxy-vue |
| classfields | 2 | 0.766 | 2.3% | raytrace-private-class-fields, raytrace-public-class-fields |
| octane | 10 | 0.844 | 7.2% | the 7 Octane-7 kernels + Box2D, regexp-octane, octane-code-load |

The 7 kernels that the Octane-7 and V8-suite runs use (richards, delta-blue, crypto, raytrace,
earley-boyer, splay, navier-stokes): geomean **1.169** here. The other 27 workloads: geomean **0.401**.
Check: e^((7 x ln 1.169 + 27 x ln 0.401) / 34) = e^((1.093 - 24.682) / 34) = e^-0.6938 = 0.500. (**D**)

## 6. Noise over the 3 reps (M: `runs`; D: the ratios)

Config order rotates per workload and rep (**M**: tools/bench/jetstream/run.mjs:206). 1-minute load
after each rep: 1.21, 1.06, 1.24 on 32 CPUs (**M**: `loadavg_after_each_rep`).

| rep | ep9 JIT build | ep9 jitless build | node --jitless | node full | ep9 / node --jitless | jitless build / JIT build |
|---|---|---|---|---|---|---|
| 0 | 67.00 | 69.40 | 136.46 | 558.94 | 0.491 | 1.036 |
| 1 | 68.89 | 69.24 | 136.71 | 553.39 | 0.504 | 1.005 |
| 2 | 69.08 | 70.04 | 137.45 | 553.82 | 0.503 | 1.014 |

- The headline ratio moves 0.491 to 0.504 between reps: 2.6% of 0.503. The 0.500 answer is stable. (**D**)
- jitless build / JIT build: 1.014 overall, but 1.036 / 1.005 / 1.014 per rep. The difference is the
  same size as rep-to-rep noise. Rep 0 has 3 low JIT-build scores: delta-blue 72.37 (other reps
  117.63, 107.13), Box2D 61.78 (72.47, 69.98), proxy-vue 249.88 (292.36, 290.14). (**M**) So I read no
  real speed difference between the two builds (**D**; this fits the brief's note that no binary links T1).
- Rows with a 3-rep spread over 10% (**M**/**D**): ep9 JIT build: delta-blue 42.2%, multi-inspector-code-load
  15.5%, Box2D 15.3%, proxy-vue 14.6%. ep9 jitless build: multi-inspector-code-load 13.2%. node --jitless:
  UniPoker 17.7%, regexp-octane 16.0%, raytrace 10.9%, mobx-startup 10.5%. node full: FlightPlanner 32.3%,
  delta-blue 24.1%, crypto 14.8%, proxy-mobx 12.6%, richards 10.4%, Basic 10.0%.
- The noisy ep9 rows are either already the worst one (multi-inspector-code-load) or near 1.0 (delta-blue,
  Box2D, proxy-vue), so they do not change the worst-10 share. Place 10 can swap between UniPoker (0.332;
  node --jitless spread 17.7%) and js-tokens (0.344); the per-rep worst-10 shares stay 69.6-72.4%
  (section 4). (**D**)

## 7. Where the gap sits: First, Worst or Average (Mac check, M)

The VM JSON keeps only each run's total score. To see the 3 sub-scores, I ran all 34 workloads once more,
1 run each, on this Mac. **M**, with these limits: Apple arm64, not the VM; ep9 = the ad5fc8af JIT-preset
build in the worktree (`ep9 --version`: "commit ad5fc8af... clean"); node = the arm64 node on PATH,
**v26.14.0**, not v24.22.1, with `--jitless` and `--no-prefetch`; Mac load 4.8-5.4 from other agents.
Same harness files (ep9-host.mjs, node-host.mjs) as the VM run. Raw: scratch `sub-mac.json`,
`run-sub-2.log`; table: scratch `decomp.json`.

How close the Mac run is to the VM run (**D**): Mac list ratio 0.559 vs VM 0.500; rank order of the 34
ratios, Spearman 0.97; 9 of the worst 10 are the same (Mac has validatorjs in, UniPoker out). Larger
Mac/VM differences: json-stringify-inspector 0.162 vs 0.302, Basic 0.777 vs 0.533, raytrace-public-class-fields
1.347 vs 0.995, crypto 1.702 vs 1.252 (**G**: other CPU and other node version).

"First ratio" = node's First time / ep9's First time (> 1 = ep9 faster), same for Worst and Average.
Sorted by the VM ratio.

| workload | Mac ratio | VM ratio | First ratio | Worst ratio | Average ratio | ep9 ms F / W / A | node --jitless ms F / W / A |
|---|---|---|---|---|---|---|---|
| multi-inspector-code-load | 0.053 | 0.051 | 0.087 | 0.083 | 0.020 | 137.4 / 151.1 / 131.9 | 11.9 / 12.6 / 2.7 |
| first-inspector-code-load | 0.100 | 0.087 | 0.101 | 0.099 | 0.100 | 121.4 / 123.2 / 113.3 | 12.3 / 12.3 / 11.3 |
| doxbee-promise | 0.132 | 0.097 | 0.197 | 0.090 | 0.129 | 106.9 / 235.3 / 149.3 | 21.0 / 21.3 / 19.2 |
| ai-astar | 0.242 | 0.208 | 0.234 | 0.211 | 0.287 | 126.6 / 166.0 / 109.8 | 29.6 / 35.0 / 31.6 |
| regexp-octane | 0.268 | 0.230 | 0.263 | 0.271 | 0.270 | 67.1 / 71.6 / 65.9 | 17.7 / 19.4 / 17.8 |
| octane-code-load | 0.252 | 0.261 | 0.340 | 0.246 | 0.192 | 12.6 / 15.7 / 12.5 | 4.3 / 3.8 / 2.4 |
| doxbee-async | 0.324 | 0.297 | 0.543 | 0.241 | 0.260 | 48.1 / 51.1 / 38.0 | 26.1 / 12.3 / 9.9 |
| OfflineAssembler | 0.363 | 0.301 | 0.379 | 0.354 | 0.357 | 144.9 / 155.8 / 144.3 | 54.9 / 55.1 / 51.5 |
| json-stringify-inspector | 0.162 | 0.302 | 0.165 | 0.183 | 0.142 | 32.1 / 34.0 / 32.3 | 5.3 / 6.2 / 4.6 |
| UniPoker | 0.435 | 0.332 | 0.414 | 0.471 | 0.421 | 76.9 / 78.8 / 74.4 | 31.8 / 37.1 / 31.4 |
| js-tokens | 0.407 | 0.344 | 0.572 | 0.251 | 0.469 | 87.0 / 200.5 / 98.6 | 49.8 / 50.4 / 46.2 |
| validatorjs | 0.351 | 0.368 | 0.647 | 0.257 | 0.259 | 43.9 / 39.5 / 31.2 | 28.4 / 10.2 / 8.1 |
| json-parse-inspector | 0.367 | 0.445 | 0.416 | 0.343 | 0.346 | 35.8 / 45.6 / 35.3 | 14.9 / 15.6 / 12.2 |
| Basic | 0.777 | 0.533 | 0.827 | 0.739 | 0.767 | 18.9 / 18.9 / 17.7 | 15.7 / 14.0 / 13.6 |
| mobx-startup | 0.572 | 0.568 | 0.621 | 0.530 | 0.569 | 69.5 / 84.3 / 72.8 | 43.2 / 44.7 / 41.4 |
| raytrace-private-class-fields | 0.746 | 0.590 | 0.726 | 0.775 | 0.739 | 200.2 / 200.7 / 193.2 | 145.3 / 155.5 / 142.7 |
| Sunspider | 0.555 | 0.595 | 0.591 | 0.531 | 0.546 | 50.9 / 54.3 / 49.5 | 30.1 / 28.9 / 27.0 |
| FlightPlanner | 0.565 | 0.627 | 0.622 | 0.538 | 0.538 | 16.0 / 19.8 / 14.1 | 10.0 / 10.7 / 7.6 |
| Air | 0.694 | 0.643 | 0.820 | 0.719 | 0.568 | 20.0 / 19.6 / 17.7 | 16.4 / 14.1 / 10.0 |
| proxy-mobx | 0.688 | 0.650 | 0.981 | 0.527 | 0.630 | 6.2 / 7.7 / 5.3 | 6.1 / 4.1 / 3.4 |
| hash-map | 0.848 | 0.686 | 0.880 | 0.823 | 0.842 | 94.2 / 102.3 / 96.7 | 82.9 / 84.3 / 81.4 |
| cdjs | 0.783 | 0.743 | 0.801 | 0.773 | 0.774 | 126.9 / 126.5 / 122.7 | 101.7 / 97.9 / 95.0 |
| proxy-vue | 0.922 | 0.753 | 0.906 | 1.097 | 0.788 | 10.2 / 10.1 / 9.4 | 9.3 / 11.1 / 7.4 |
| Babylon | 0.993 | 0.790 | 1.162 | 0.904 | 0.933 | 20.1 / 23.9 / 18.8 | 23.4 / 21.6 / 17.5 |
| ML | 1.035 | 0.807 | 1.044 | 1.037 | 1.024 | 391.5 / 403.0 / 395.7 | 408.8 / 417.8 / 405.1 |
| delta-blue | 1.157 | 0.949 | 1.130 | 1.150 | 1.193 | 38.2 / 37.9 / 35.2 | 43.2 / 43.5 / 42.0 |
| raytrace-public-class-fields | 1.347 | 0.995 | 1.333 | 1.384 | 1.325 | 75.1 / 77.2 / 73.9 | 100.0 / 106.9 / 97.9 |
| Box2D | 1.167 | 1.030 | 1.116 | 1.240 | 1.150 | 52.0 / 49.0 / 47.7 | 58.0 / 60.8 / 54.8 |
| earley-boyer | 1.375 | 1.092 | 1.380 | 1.471 | 1.280 | 19.1 / 19.8 / 18.5 | 26.3 / 29.1 / 23.7 |
| raytrace | 1.555 | 1.133 | 1.439 | 1.705 | 1.531 | 61.0 / 63.0 / 58.3 | 87.8 / 107.4 / 89.3 |
| richards | 1.344 | 1.202 | 1.234 | 1.368 | 1.437 | 54.7 / 56.4 / 47.3 | 67.5 / 77.2 / 67.9 |
| navier-stokes | 1.454 | 1.252 | 1.452 | 1.457 | 1.451 | 25.7 / 25.5 / 24.8 | 37.3 / 37.2 / 35.9 |
| crypto | 1.702 | 1.252 | 1.840 | 1.534 | 1.747 | 24.6 / 30.0 / 24.9 | 45.3 / 46.0 / 43.4 |
| splay | 1.283 | 1.346 | 1.213 | 1.316 | 1.322 | 30.2 / 33.4 / 27.0 | 36.7 / 43.9 / 35.7 |

Split of the gap into the 3 sub-scores (**D**: each workload's ln(ratio) = (ln First ratio + ln Worst
ratio + ln Average ratio) / 3; summed over the 34):

| sub-score | part of the Mac log gap | geomean of that ratio alone |
|---|---|---|
| First (iteration 0) | 27.3% | 0.620 |
| Worst (slowest few) | 35.4% | 0.539 |
| Average (iterations 1..N-1) | 37.2% | 0.522 |

- The three parts are close to one third each. The gap is in every iteration: ep9 is slow in steady
  state on these workloads. It is not start-up and not a one-off load or compile of the program. (**D**)
- First helps ep9 a little (27.3% < 33.3%): ep9's First is near its Average (First / Average at most 1.41,
  validatorjs), while node's First carries extra one-time work on some workloads (node First / Average:
  validatorjs 3.51, doxbee-async 2.64, proxy-mobx 1.83, octane-code-load 1.79). (**M** for the times;
  **D** for "helps"; **G** for what node's extra work is: lazy compile and first-run setup.)
- Worst, over all 34, does not hurt ep9: if each ep9 Worst ratio were equal to its Average ratio, the Mac
  list ratio would be 0.553, not 0.559. (**D**) But on 3 workloads ep9 has slow outlier iterations:
  ep9 Worst / Average = 2.03 (js-tokens), 1.58 (doxbee-promise), 1.51 (ai-astar); node's is 1.09, 1.11,
  1.11 there. (**M**) **G**: GC pauses; a profile must show it.
- multi-inspector-code-load is the one place where Average carries the gap: node's Average is 2.68 ms
  against its First 11.89 ms; ep9 stays at 131.9 vs 137.4 ms. (**M**) That workload uses only 20 different
  sources (`this.index = (this.index + 1) % 20`, code-load/code-multi-load.js), so 100 of the 119 timed
  iterations after iteration 0 eval a source seen before. If node's 19 other new-source iterations cost
  about 12 ms, a repeat costs about (2.68 x 119 - 19 x 12) / 100 = 0.9 ms on node. (**D**) ep9 shows no such
  drop, which fits its eval hook having no cache (crates/ep9_cli/src/run.rs:380-389). (**M** code)

## 8. What the per-workload data says (summary)

1. **The gap is concentrated.** The worst 5 workloads give 45.7% of the log gap, the worst 10 give 71.4%.
   With the worst 10 at node's speed the list ratio would be 0.820. (**D**, section 4)
2. **The kernels from the other suites agree with them.** The 7 Octane-7 / V8-suite kernels score 1.169
   here (ep9 faster). The other 27 workloads score 0.401. (**D**, section 5; harness.md section 7)
3. **Code loading is the largest single kind.** 3 code-load workloads = 28.6% of the log gap. They time
   an indirect eval of a large source in every iteration: `indirectEval(this.text)` of
   `function testN() { <2.1 MB inspector code> }` (code-load/code-first-load.js, code-multi-load.js),
   and octane-code-load (Octane CodeLoad). On the Mac, ep9 needs 113-132 ms (Average) per eval of the 2.1 MB
   source; node --jitless needs 11-12 ms for a new source and about 0.9 ms for a repeated one. (**M**; the
   0.9 ms is **D**.) ep9 compiles every function eagerly (crates/ep9_frontend/src/lazy.rs:1-21: the lazy
   path is not built) and has no eval cache (run.rs:380-389). (**M** code) How the 113-132 ms splits into
   parse, scope work and bytecode is not known: **G** until a profile shows it.
4. **Promises.** doxbee-promise (0.097) and doxbee-async (0.297) each start 10,000 promise chains per
   iteration (`for (var i = 0; i < 10_000; i++)`, simple/doxbee-promise.js:194, doxbee-async.js:174). (**M**)
   ep9 107-235 ms vs node 19-21 ms per iteration on doxbee-promise (Mac, **M**). Cause: **G**.
5. **RegExp.** regexp-octane (0.230) and validatorjs (0.368) carry JetStream's `regexp` tag; together
   10.5% of the log gap. Path B leaves RegExp out. (**M** tags, **D** share) Cause: **G**.
6. **Other big ones without a cause yet** (**M** ratios, cause **G**): ai-astar 0.208 (SeaMonster),
   OfflineAssembler 0.301, UniPoker 0.332, json-stringify-inspector 0.302, js-tokens 0.344 (generators).
7. **The JIT build and the jitless build are the same speed** within the noise of 3 reps (1.014 overall;
   1.005-1.036 per rep). (**D**, section 6)
8. **Against node with its JIT** ep9 is at 0.123; the worst there are ai-astar 0.036 and
   raytrace-private-class-fields 0.037. (**M** / **D**, section 2) Not part of the 0.500 question.
9. **Not the cause:** the harness and the scoring rules (harness.md sections 4 and 7), start-up and
   program load (harness.md section 3: more than 96% of ep9's process time is inside the timed loop on
   30 of 33 workloads; on json-parse-inspector, json-stringify-inspector and FlightPlanner the load of a
   big data script is outside the score), and noise (section 6).
