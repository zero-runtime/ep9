# R43: what we learned about speed, December 2026

Date 2026-12-31. Base ep9 at c76ed0098 (the line `m3/m19`, after #393). It covers the pull requests #172 to #393 and the lanes that ran on that day. The question of ahead-of-time code for TypeScript has its own report, [R44](44-ts-aot-2026.md).

**Every speed number here is provisional:** hosted and rented machines, no gate host.

**Marks.** A number with no mark is M = measured. D = derived from other numbers. G = guess.

**Words (once).**
- T0 = the bytecode interpreter. We compare it only with `node --jitless`. T1 = the baseline JIT (`--tier=baseline`, off by default). We compare it only with `node --no-maglev --no-turbofan` (Sparkplug). Never mix the pairs. node is 24.22.1.
- **Order of numbers.** Two numbers = linux-x64 / linux-arm64. Four = linux-x64 / linux-arm64 / macos-arm64 / windows-x64. Any other order is named.
- "time 0.80" = new time divided by old time, so below 1 is faster. "+5%" = a higher score. "1.4 of node" = the score of ep9 divided by the score of node, so above 1 ep9 is faster.
- "34 programs" = the JetStream 3 list of M2, geometric mean.
- Processors: N2, V3 = Arm Neoverse. Zen 3 = EPYC 7763, Zen 4 = EPYC 9V74, Zen 5 = EPYC 9V45. M1, M5 = Apple.
- Leaf form = a second small body of a built-in function that runs with no frame. Dictionary mode = an object whose properties lie in a hash table.
- "In work" = a lane of 2026-12-31 that was not merged when this was written. Files with the mark (lane) come with it.
- "Study" = measured in a lane that merged nothing. Its notes are not in this repository, so the number stands here.

| Topic | Section | Topic | Section |
|---|---|---|---|
| Objects, calls, built-ins, RegExp, JSON, promises | [1](#1-engine-core-and-built-ins-t0) | `node:*`, web classes, servers, Rust or JS | [5](#5-node-and-web-modules-rust-or-js) |
| Machine code of T1, choice of functions, T2 | [2](#2-t1-code) | Noise, link order, counters, fair pairs | [6](#6-how-to-measure) |
| Pages, GC, allocator | [3](#3-memory-and-gc) | What did not pay | [7](#7-tried-and-dropped) |
| Start time, compile, code cache, workers | [4](#4-start-and-compile) | What is left; wrong old texts | [8](#8-open-levers), [9](#9-older-statements-that-are-wrong-now) |

---

## 0. The answer in one screen

Where we stand (in brackets: programs or rows at or above 1.0):

| Pair | linux-x64 | linux-arm64 | macos-arm64 | windows-x64 | Read at |
|---|---|---|---|---|---|
| T0 of `node --jitless`, 34 programs | 1.586 (34) | 1.665 (34) | 1.617 (34) | 1.545 (34) | #383, 12-30 |
| T1 of Sparkplug, 34 programs | 1.377 (31) | 1.421 (32) | 1.649 (32) | 1.314 (28) | after #392, 12-31 |
| T0, 1,771 single built-in functions | 1.27 (69%) | 1.38 (77%) | - | - | #345 |
| T0, 2,547 rows of node's own benchmarks | 2.16 (83%) | 2.36 (86%) | - | - | #393 |
| T1, the same rows | 1.68 (75%) | 1.78 (80%) | - | - | #393 |

The 12 rules with the largest effect:

1. **Repair the largest row, then profile again.** T0 went from 0.50 (12-07) to 1.59 of node. The sum of 74 sized levers had promised 0.84.
2. **Do not compile what does not run.** The 3 code-load programs went from 0.05, 0.09, 0.26 to 2.69, 2.82, 1.30 of node on x64 (S1).
3. **Look first, then make the whole result in one pass.** JSON.parse program +151% / +180% (E3, E20).
4. **Give a hot built-in function a form with no frame.** 24 programs +3.0% / +1.5%; the RegExp program +18% / +17% (E4, E18).
5. **Keep a changed object on a shared shape.** Programs with `delete`, freeze or ES5 classes take 0.28 to 0.68 of the time (E1).
6. **Give a hot RegExp a faster second form.** T0 +26% / +18%, and T1 machine code +29% / +20% (E19).
7. **Count page faults before you count malloc calls.** Kept pages on macOS arm64: faults 2,038 to 51, peak 247 to 59 MB (P1, P2).
8. **Pay for T1 text only where a function gains.** T1 on `tsc` has 5 times the code cache misses of T0; code for all functions has 7 times (J1, J2).
9. **Decide a T1 call with one word, after the arguments are written.** 49.5 to 27.6 cycles, 34 programs +3%. A near call with a real return gives 2% more (J4, J5).
10. **Let a running loop enter T1.** A function that is called once: 105 to 30 ms (J11, in work).
11. **Write library code in Rust,** from a model object, with SIMD picked at run time. Hot calls take 0.05 to 0.8 of the time (N1, N9).
12. **Below 3%, one build proves nothing.** Link both sides in 6 orders, on more than one processor model (Q1, Q6).

```text
 what one call costs
 T1, f(i), cycles on N2          before #276   49.5  ########################
                                 after  #276   27.6  #############
 T1, bytes at the call site      before #276   131 + 96 cold (arm64)   154 + 117 cold (x64)
                                 after  #276    65                      74
                                 in work        30                      35
 T0, ns on N2, loop taken off    JS to JS 4    JS to Rust 7    Rust to a JS callback 7 to 11
 one property of a user object   read:  JS 0.5, Rust 4.5 to 8       write:  JS about 0, Rust 12
```

---

## 1. Engine core and built-ins (T0)

| # | Rule | Number | Where | Does not hold when |
|---|---|---|---|---|
| E1 | **Changed objects.** After a delete, a new attribute, a freeze or a new prototype, replay the adds from the ancestor shape. Make no dictionary | Time: records that lose a field 0.29 / 0.35, frozen records 0.37 / 0.39, TypeScript classes 0.64 / 0.60, Babel classes 0.68 / 0.59. mobx-startup +6.0 / +8.0% | #302, `ep9_vm/src/shape/refit.rs`, `props/refit.rs` | 6,000 classes, each with its own parent: 1.06 to 1.13. At most 7 deletes per object. "Fast" no longer means "extensible": a new fast add must ask `takes_adds` |
| E2 | **Getters and setters.** Run them as a frame in the loop of the caller, never as a nested run from Rust. Answer `return this.x` with no frame | Instructions, arm64: `return this.x` 453 to 208, `return this.#x` 553 to 258, setter 418 to 346, then 72 to 95 fewer. mobx-startup +5.0 / +3.3% | #196, #224, #234, #286, `interp/slow/access.rs` | A named load pays 1 instruction more on x64 |
| E3 | **Whole results.** Check the source once, then write the result in one pass. Test the store again after each poll | Instructions: `concat` of 4,000 128,238 to 19,925, `[...set]` 4,657 to 782; macOS arm64: `unshift` on 200 54,318 to 2,519. ai-astar +9 / +11%, proxy-mobx +13 / +13% | #194, #215, #369, `ep9_vm/src/abi/dense.rs`, `abi/dense/` | Holes in the same loop cost the plain loop 6 to 14%. They need a loop of their own (#285) |
| E4 | **Leaf forms.** A hot built-in needs a body that runs no JS, throws nothing, does not poll, and changes nothing before its last test | 24 programs +3.0% / +1.5%, Windows +2.5%, Basic +13% on x64. Instructions: `Math.floor` 405 to 317, `h.call(o, x)` 1,106 to 593 | #206, #270, #293, `ep9_vm/src/leaf.rs`, `ep9_builtins/src/short.rs` | A form that gives up pays its tests twice: `Math.floor('7.5')` 688 to 730. On M1 a short function with a stack frame costs about 11 ns more |
| E5 | **A fast path must refuse before it changes anything.** Or it hands over what it has done. Never start the work again | `join` that starts again at a late hole ran at 0.51 to 0.79 of the old speed; when it goes on: 0.95 to 1.08. A proxy trap searched twice: +6 to +15% time | #285, #178, #196, #224 | Prices that stayed: `RegExp` replace with a function +6%, `fill` of 0 elements +17 to 30% |
| E6 | **Hot handlers make no call.** One rare call in the hot part makes every run save registers. Move it to the cold body | Instructions, x64: `SetKeyedProperty` 85 to 70, append 146 to 109, `LdaGlobal` 58 to 41 | #180; check: `cargo xtask disasm-check --frames` | The cold way gets dearer: an append to an old array above 8 KiB 334 to 451 |
| E7 | **Two bytecodes in one handler.** Let a value handler run the next `Star`, and a test the next branch | `Star` on x64 +1.2%, crypto +11%. On arm64 it costs 0.31% instructions and saves 2.77% cycles. All of #246: +1.8 / +4.5 / +5.5 / +2.5% | #180, #213, #246, `interp/dsl.rs` | Not after `GetKeyedProperty`: 0.76 of the speed on Zen 3. On Intel, loops that write parameters run at 0.91 to 0.95 |
| E8 | **A branch that is guessed right beats a conditional move that waits for a load.** Judge by cycles | Place of a new frame: T0 +1.2% on x64, T1 +1.2 / +1.5%. RegExp `\bword\b`, counted on linux-arm64: 81,700 instructions took 26,700 cycles, the older 110,400 took 24,200 | #189, #232, #229 | The branch must follow a pattern. A test of low data bits made price programs 5 to 36% slower (#268). T0 on arm64 keeps the move |
| E9 | **x86-64 int32 to double.** `cvtsi2sd` waits for the last writer of its register. In T0 clear the register in each handler; LLVM cannot see the handler before | 44 number programs 6.2% less time on 6 processor models, navier-stokes +10 to +12% | #268, `interp/num.rs`; `disasm-check` finds the places | Most of the gain is shorter work: the clear alone gives 0% on AMD. In T1 text clear only for divisions (12 to 38%); elsewhere it costs 1 to 15% (#254) |
| E10 | **Keep no value of a hot loop on the native stack.** A 16-byte pair that crosses a page end takes 11 to 14 cycles on arm64, not 1 | JSON.parse: slowest / fastest of 256 stack places 1.170 to 1.018 (V3), 1.041 to 1.011 (N2) | #301, `ep9_builtins/src/json/parse/fast.rs` | x86-64 has no such place. Two-byte texts, long keys and escapes keep 1 to 3 slow places of 256, 5 to 15% each |
| E11 | **Copy arguments from frame to frame,** with no list between, for spread, rest and default constructors | Instructions, macOS arm64: `f(...a)` 1,416 to 514, `new F(...a)` 2,400 to 1,116. linux-arm64: 4 default constructors in a chain 3,001 to 508. Class programs +13% (median) | #182, #257, `interp/slow/call.rs` | The 34 programs moved only +0.2 / -0.6%. Keep the array alive: a getter can empty it |
| E12 | **Generators.** Suspend and resume need hot bodies; copy at most 64 registers there | `next()` 1,323 to 954 instructions, a new generator 1,088 to 693. js-tokens +3.9 / +5.3 / +7.1 / +7.5% | #202, `ep9_vm/src/generator.rs` | Above 64 live registers the short loop was up to 33% slower on x64 |
| E13 | **Promises.** Make no cell and no function that JS cannot see. Pass a job by value, not through memory | `await 1` 2,132 to 1,423 instructions, `Promise.all` of 2 12,551 to 2,867. doxbee-async +21 / +22 / +17 / +12%, doxbee-promise +11 / +18% | #178, #179, #191, #230, #237, `ep9_vm/src/jobs.rs`, `abi/jobs.rs` | A pending promise of `then` now keeps its handlers alive. "No await" is read from the first opcode: a new opcode in front turns it off |
| E14 | **Map and Set.** Keep the hash in the entry and a small filter in the bucket head, so that a miss reads no entry | Basic +5 / +10 / +11 / +6%. Miss 409 to 289 instructions, `new Set(set)` 364 to 82 per entry | #216, `ep9_vm/src/ordered_table.rs` | `new Map()` still takes 645 against 109 in node. Zen 4 read 0.97 of node where Zen 3 read 1.16 |
| E15 | **Caches.** Time each one with 1, 2, N, N+1 and 10N keys in turn. Refuse above 1.1. Let it rest when it misses | A date cache of 16 places passed all scores and made 17 formats 6 times slower. A cache of 64 took 1.18 at 65 keys, until it rested | #270, #293, #278, `abi/ready.rs`, `shape_cache/above.rs` | The test does not see two caches that push each other out. With 200 and more shapes in turn one row stays at 1.11 to 1.18 |
| E16 | **Repeated text work.** Keep the result from the second miss on, for 16 strings or more | string-unpack-code -63% instructions, Sunspider +6 to +9% (two readings) | #198, #207, `regexp/results.rs` | Work that comes exactly twice pays 1 to 5% |
| E17 | **Direct eval.** Remember for each site where a name was found; drop it at each GC | Read of a global 3,611 to 125 instructions (macOS arm64). mobx-startup +10 / +14 / +16 / +7% | #184, `ep9_vm/src/lookup_cache.rs` | 64 KiB per isolate. A compile-time answer on top has only 0.46% left |
| E18 | **RegExp calls.** `exec`, `test`, `match`, `replace` and `split` of an untouched RegExp are one step | regexp-octane T0 +18 / +17 / +16 / +14%, T1 +20 / +19%; then T0 +5 to +9% | #219, #241, `ep9_vm/src/regexp/` | A subclass or an own property pays 5 to 7% more |
| E19 | **RegExp matcher.** T0: a fused form after some runs. T1: machine code after 128 execs | Fused: regexp-octane +26 / +18 / +22 / +25%. Machine code: +29 / +20%, Windows +26%, 34 programs +2.0 / +1.1% | #232 `ep9_rx1/src/interpreter/fused/`, #203 `ep9_rx2` | The machine code of a small pattern costs 35 / 15 us, so it pays from 150 to 550 execs on. Runs under 100 ns lose up to 10 ns |
| E20 | **JSON.parse.** Scan with no cell, then make each object once with its last shape. Expect the keys of the object before | json-parse-inspector +151 / +180 / +154 / +172%; then numbers by words and strings by vectors: +12 / +11% | #209, #229, `json/parse/` | Integers gain from one loop per sign, not from words. Keys that never repeat: still 2 times the time of node |
| E21 | **Make a text only when somebody reads it.** Joins and repeats stay ropes; an error keeps 2 words per frame | `repeat` to 144 KB 74.7 us to 377 ns unread, to 16.2 us read (node 63.6). throw and catch 13,597 to 4,078 instructions | #227, #249, #292 | The rope of `join` starts at 64 units per element, not 256: the copies raised the peak of mobx-startup from 78 to 102 MB. First reads of `error.stack` at many places: 1.2 to 3.4 times |
| E22 | **Type records.** Write them in T0 only when a tier reads them | linux-x64, build with no JIT against the default build: raytrace-private +8.8%, Air +6.5%, Sunspider +3.0% (medians of 7 runs) | #181; #343 for T1 runs | Runs with T1 or `--facts-out` still pay (J14) |
| E23 | **C library.** Compare the lengths before `memcmp`. Look at `memcpy` when a small step takes 50 ns or more | AVX-512 compare of two empty texts: 70 to 120 ns; `new Promise(f)` 342 to 56 ns on Zen 5. `memcpy` of 16 KB: 5 to 7 us on Zen 3 and 4 when the target lies 1 to 31 bytes further in its page, else 0.3 | #230 `ep9_bytecode/src/same.rs`, #265 `ep9_platform/src/copy.rs` | Our own copy loop is only for those distances: Zen 5 loses up to 26% |
| E24 | **A map of single built-ins finds gaps of 10 to 5,000 times,** but moves the 34 programs very little | Rows at or above node 36% to 69% / 45% to 77%; the programs moved +0.5 / +0.9 / -0.1 / +0.4%. `indexOf` in 4,096 bytes 307 us to 54 ns, `new Intl.Collator` 13.8 us to 242 ns | #270, #285, #293, #345, #369 to #373 | The goal of 85 to 90% was missed. The rest needs fewer cells per object, not shorter code |
| E25 | **Prefetch the cells of queued jobs only on Apple processors,** from 2,048 waiting jobs on | doxbee-promise +40.8% on macOS; 0 to -2% on x64 and arm64 servers | #212, `ep9_platform/src/prefetch.rs` | In the mark loop of the GC a prefetch was slower on Apple too (`docs/plan/03-gc.md:227`) |
| E26 | **A caught throw is cheap in ep9 and dear in node.** Keep it so: no stack text before somebody reads it (E21) | linux-x64, every 8th of 400,000 calls throws, time per throw: node 24 2.2 us, T0 0.31, **T1 0.40**, Bun AOT 0.005 | [R44](44-ts-aot-2026.md) 1.2 | T1 is 1.3 times slower than T0 here (L23). With 5 calls between throw and catch: not measured on ep9 |

## 2. T1 code

| # | Rule | Number | Where | Does not hold when |
|---|---|---|---|---|
| J1 | **Text size is a cost.** Count front-end waits, not only instructions | `tsc` on hono, V3, T0 to T1: instructions 68.3 to 59.5 G, L1I misses 131 to 647 M, first-level iTLB misses 35 to 137 M, cycles still 0.91. On N2 0.87 of the instructions took 1.01 of the time | Study 12-25, acted on in #374 | Large cores take more text. Code for all of `tsc`: Zen 5 0.84, Xeon 0.91, V3 1.00, Zen 4 1.01, N2 1.05 to 1.09 of the T0 time |
| J2 | **Choose functions by measured gain.** Code for more functions is often slower | T1 / T0, 34 programs: x64 time 0.967 to 0.927, arm64 cycles 0.953 to 0.918. arm64: 1,192 to 844 functions, text 9.4 to 7.2 MB, score +0.3% or more | #199, #235, `ep9_tier/src/choose.rs` | mobx-startup with code for all: N2 +20 to +24% time, Zen 5 -22 to -26%. A rule per processor fails too: Air then loses 29% on Zen 5 |
| J3 | **Measure the weights of the choice again** after each lane that makes a step cheaper | The weights changed in #199, #214, #226, #235, #273. Cheaper steps let `prettier` text grow by 19% on x64 (in work) | `choose.rs`, H38 | Weights of whole functions are wrong for a loop that already runs: it needs its own table (J11) |
| J4 | **Calls.** Write the arguments first, then decide with one word and one budget test. Send all else to one general entry | `f(i)`: N2 49.5 to 27.6 cycles, V3 48.4 to 20.3. 34 programs +3.0 / +3.1%, richards +22 / +14% | #276, `ep9_vm/src/t1_call.rs`, `function_info.rs` | Everything that changes the callee must clear the word: debugger, end of code, a second realm |
| J5 | **One near call and a real return** need no landing pad at the site | The mean of all call loops 0.94 / 0.98 of the time, 34 programs +1.9 / +1.9%. Text of `tsc` 4.21 to 3.35 / 3.42 to 2.92 MB, time -3% | In work (T1 calls) | Bound functions 1.08 / 1.13. `ret` alone, without the near routine, gave nothing |
| J6 | **Read stall counters before you name the reason** of a slow call | N2: at most 0.004 missed branches per call, but 21.6 cycles of stall in a chain of loads for the frame place | #189, #200 | An M5 does show the return problem: 29 cycles with 1 call site, 49 with 16 (before #276) |
| J7 | **Keep the fast path inline for the first 16 sites** of a function, use a shared routine after them | 4 sites in place of 16: 34 programs -0.6 / -0.5%, navier-stokes -8.1 / -3.6% | #374 (`OWN_SITES`), #254, `ep9_baseline/src/templates/` | 16 was tuned before the sites got as short as in J5 |
| J8 | **Cut the bytes of the main path first.** Cold text that moves away gives much less than its bytes promise | #374: `tsc` text -18 / -25%, time only -0.8 to -1.2%. #273: text per function -13 to -15%, time -1.0 to -2.2% | #273, #374 | Forced T1 gains more: `tsc` -6.4 / -4.2% |
| J9 | **A refused case must not get slower.** Decide before the first work, then call the old way directly | First forms made dictionary objects 14 to 21% slower (x64) and `f.apply(o, [1])` 20% (arm64); after the repair at most 1.02 | #233, #276, #281 | The 34 programs showed none of these losses. Time the refused cases yourself |
| J10 | **Steps that stay in Rust.** Give each opcode a stub with its own indirect jump. Put a short body with no call and no GC in front | Time: try with finally 0.61 / 0.63, for-in 0.3 / 0.5, `{}` 0.42 / 0.41, `typeof` 0.96 / 0.76. hash-map +16 / +20%, 34 programs 0.0 / +0.7% | In work (T1 steps), `ep9_vm/src/t1_step.rs` (lane) | ML -3.3 / -1.7% |
| J11 | **Let a running loop enter T1 at its header.** Else a function that is called once stays in T0 for ever | int32 loop: T0 105, T1 before 106, now 30, Sparkplug 130 ms (Zen 4). 148 rows of node's benchmarks 0.759 to 0.903 / 0.857 to 1.018 of Sparkplug. 34 programs +1.1 / +0.3% | In work (T1 loop entry), cold arm of `JumpLoop` | About 28 bytes per loop. After a caught throw the frame stays in T0 until its next poll. for-in gains nothing yet |
| J12 | **Samples.** Each call form must leave the last budget unit to the general call, or T1 never sees the callee | 2 million calls: 3.93 G instructions, 1.73 G after the repair | #199, #247, `call::last_units`, `tier::sample_callee`; test `the_short_calls_from_rust_sample_their_callee` | The test sees only the paths that somebody adds to it |
| J13 | **Ask early only for a very large gain;** ask again at each power of 2 of the hotness | First iteration, T1 against T0: +4.5 to +3.7% / +5.9 to +3.8%. A first question at hotness 8 for all made short number programs up to 45% slower on x64 | #259, `choose.rs` | The goal of +1% was missed. The largest rest is the type records |
| J14 | **T0 writes type records for T1 only in a window** before each question, and always once the function has code | 34 programs in T1 +0.7 to 1.0 / +0.4 to 1.1%, Windows +2.3 to 2.7%. Records with no code at all cost T0 2 to 5% on arm64 and about 1% on x64 | #343, `ep9_vm/src/tier.rs` | A window that closes for good made hash-map 8% slower |
| J15 | **`new`.** Push the frames from T1 text, and take the first shape with its constant fields from a table | A class with 3 fields: 922 to 346 instructions, 246 to 83 cycles. raytrace-private +26 to +31% / +37%, 34 programs +2.1 / +2.7%. T0 gains 15 to 24% there too | #214, #226, `ep9_vm/src/construct_ic.rs` | A property added after the constructor: 6 to 9% more time in T0 |
| J16 | **Getters and setters in T1:** push the frame from the case of the site | N2: getter 87 to 46 cycles, setter 86 to 45. 10 class programs take 0.92 / 0.88 of the time | #281, `ep9_vm/src/accessor.rs` | 34 programs 0.0 / +0.1%, text +4%, raytrace -1.3 to -2.4% on arm64. A gain for class code only |
| J17 | **`o[k]` with a string key** needs its own cases, written at only a few of the misses (1 of 8, prototype 1 of 32) | 350 to 92 instructions in T1, 239 to 167 in T0. Methods by a variable name: 0.56 to 0.60 of the time | #235, `ep9_vm/src/keyed_ic.rs` | Objects in dictionary mode pay 4 to 13% more |
| J18 | **Each short way of T0 needs its twin in T1,** or T1 gets slower than T0 | `url.toString()` was 1.4 / 1.3 times slower in T1 than in T0; now 40.0 to 23.9 / 33.3 to 20.4 ns | #366, `t1_call.rs`, `native.rs` | JetStream hardly calls host functions. Use node's own benchmarks for this |
| J19 | **Drop repeated checks** with facts from one forward walk; keep overflow and doubles in the text | `a + b` with overflow 22 to 9 cycles, `x >>> 0` of a negative number 33 to 8 (N2). 34 programs +0.5 / +0.8% | #221, `ep9_baseline/src/templates/block.rs`, `ops/known.rs` | A compile takes 13 to 23% more. "The receiver is an object" is false in strict functions |
| J20 | **Impossible leaves.** Put a stop into debug builds at each exit to T0 that must never happen | A wrong guess gave right results and +52% time on x64, +89% cycles on arm64. No test of results saw it | #273 | Exits on rare values need a counter, not a stop |
| J21 | **Generators and async functions** need a resume entry | js-tokens +5 / +22%, Basic +12 / +20%, 34 programs +0.8 / +1.5% | #312, `templates/generator.rs` | `yield*` chains of 5,000 levels and more: 5 to 24% more time on x64 |
| J22 | **Code memory.** Free whole chunks, at a compile that finds no room; one unwind entry per chunk | 30,000 functions in turn: 29,935 get code, before 8,320 to 11,136. The end of a chunk 10 ms to 0.1 ms | #284, `ep9_tier/src/space.rs`, `end.rs` | A program that runs 3 times what fits: 1.01 to 1.06, on Zen 3 1.09 to 1.12 |
| J23 | **Windows.** Use the threaded form of the code there too. It needs only unwind info with a frame register | 34 programs +10.3%, hash-map +53%, richards +52%. A call with 3 arguments 23 to 25 down to 12 to 14 ns | #263, #335 | A caught throw over 1 call: 57 to 67 ns, before 40 to 43 |
| J24 | **Apple M1.** Keep an indirect branch in its 4 GiB window (equal upper 32 address bits). Send far calls through one shared jump | 2 to 3 ns inside, 6 to 7 ns outside. One shared jump: 34 programs +10.1% | #312, `ep9_tier/src/far.rs` | M5 guesses far targets and loses 4 to 9% in 2 small programs, so the switch goes by processor |
| J25 | **Servers.** Compile only functions that run 16 times within one request. The host names the end of the request | T1 / T0 in requests per second, 5 hono routes: N2 .824 to .945, V3 .998 to .991, Zen 4 .995 to .997 | #247, `ep9_rt/src/turn.rs`, `choose.rs` | Not the end of the microtasks: programs that are no servers (timers, `await` in a loop) became 1.1 to 1.7 times slower. N2 is not ready for T1 as the default |
| J26 | **T1 code in AOT units** gives 1.2 to 1.4 times T0, not 1.6 | Kernel alone in its file: 1.22 to 1.39 / 1.37 to 1.41, Windows 1.11 to 1.20; with a library beside it 1.14 to 1.29. Text 28 to 37 times the bytecode | Study, held on a branch; see [R44](44-ts-aot-2026.md) | Measured before the shorter calls of J4 and J5 |
| J27 | **The next large step is T2,** not more T1 lanes. These now give 0 to 3% each | Zen 5, ns, T2 / T1 / Maglev: richards schedule 8.2 / 92.5 / 5.5, delta-blue plan 49 / 1,570 / 36 | #183, #217, #225, #250, `ep9_opt` | Kernels only. No crate links `ep9_opt`, so no program gains yet |
| J28 | **Check once, then run.** One check per object or before the loop, one poll per 1,024 steps. Never a check with a slow path at each access | The same C with ep9's checks: time 1.25 / 1.23 in the good form, 2.91 / 3.23 in the bad one. An f64 loop: 3.1 and 0.68 of node | [R44](44-ts-aot-2026.md) 7.2, `artifacts/ts-aot-2026/programs/checks/` | A test in C, 8 kernels, not our compiler. The good form has bare doubles in nbody; with our number form 1.45 / 1.41 |
| J29 | **"int32 or double?" at each field read costs more than the tag.** A fact "doubles only" removes most of it | nbody in C, ms: int32 or double 98 / 157, tagged doubles only 57 / 102, bare doubles 42 / 76, no check 42 / 65 | [R44](44-ts-aot-2026.md) 7.3 | One kernel. In 15 programs of nshs a number check costs 2%. Count the fields first (L28) |
| J30 | **In T2, inline first, then find whole numbers by their range.** Scalar replacement comes after inlining | nshs, linux-arm64, cycles with one pass off: inlining 1.42 (one program 7.7), ranges 1.13, scalar replacement 1.04 (one program 2.2), bounds checks and loop motion 1.00. All checks that ep9 would add: 1.12 to 1.21, nbody 2.0 to 2.8 | [R44](44-ts-aot-2026.md) 5 | Another compiler, typed programs. The mean of inlining comes from 3 of 15 rows; 1.09 without them |
| J31 | **A size limit makes a cliff.** Compile the hot loops of a large function, do not refuse the whole function | One function with 433 KB of bytecode, linux-x64: node 24 is 109 to 119 times slower than Bun AOT, node 26 7 to 11 times. V8 stops at 60 KB, `ep9_opt` at **8 KB** | `MAX_BYTECODE` in `ep9_opt/src/request.rs`; [R44](44-ts-aot-2026.md) 1.2 | Generated code only. A higher limit alone did not repair this function in node 24 |

## 3. Memory and GC

| # | Rule | Number | Where | Does not hold when |
|---|---|---|---|---|
| P1 | **Count page faults first.** The first touch of new pages costs more than malloc itself | First iteration of 34 programs, share of the time: malloc with its system calls 0.7 / 0.7%, first touch outside the heap 2.2 / 1.6%, in the heap 3.1 / 1.8%. One fault of 4 KiB: 1.1 us on N2, 1.3 to 1.8 us on x64 | Census 12-27, H41 | Evals pay far more: 14 to 25% for 1 KB of text. All of it at zero cost would give at most 1.7 / 1.3% (D) |
| P2 | **Keep the pages that a GC freed** for the next cycle, up to the peak that the program had anyway | doxbee-promise on macOS arm64: faults of 16 KiB 2,038 to 51, peak 247 to 59 MB. With 256 MB to 1 GB alive: time 0.63 to 0.80 | #179, #336, `ep9_heap/src/memory.rs` | One program: peak 298 to 328 MB. An idle process must give pages back, or it holds the burst |
| P3 | **Run a GC where little is alive:** with one job left in the queue, or between two turns of the event loop | doxbee-promise 171 to 133 M cycles, doxbee-async 113 to 65 M (macOS) | #179, #245, `ep9_heap/src/quiet.rs` | Do this before you think of a moving nursery |
| P4 | **One dead word on the native stack can keep a whole structure alive.** Clear dead stack at the loop poll and collect there | splay on Windows kept 1.3 GB of dead nodes in 1 of 3 runs; now 0 of 72. Cost at most +0.1% instructions | #208, `ep9_platform/src/stack_clear.rs`, `Heap::poll_units` | Holes in live frames are not cleared. hash-map peaks 5% higher |
| P5 | **Servers: sparse pages.** Start a major GC by the bytes of used pages, not only by old bytes | One live cell of 1.6 KB held a page of 256 KiB. After 10 minutes: text route 226 to 15 / 613 to 14 MB, bytes route 572 to 15 / 956 to 15 MB | #245, `docs/plan/03-gc.md:259` | Large Map caches still hold 76 MB. The trim of an idle heap takes 8 to 20 ms |
| P6 | **A hard limit in a GC policy has two states.** Test it over a curve of sizes | "3/4 of the young bytes live" flips a server with texts of 16 KB between 55 and 240 MB. The bad state costs 1.4 to 1.8 times | `after_gc` and `s1_budget` in `ep9_heap/src/heap.rs`, #265 | Not repaired. Near the limit, neither credit nor blame a change for a jump |
| P7 | **Huge pages.** Ask Linux for 2 MiB from about 8 MiB of heap on, Windows for 64 KiB; do nothing on macOS | All of #222, also kept ranges and mark sharing: 34 programs +1.9 / +1.7%, splay +14%, octane-code-load +7 / +10%. Huge pages alone were not timed. Windows: a fresh 256 KiB page 26 to 28 down to 19 to 22 us | #222 `memory/group.rs`, #231 | The rules that hold the memory down cost about half a point. octane-code-load is 0.5% slower with the Windows flag |
| P8 | **Long texts.** Give one big room at once in place of doubling, with huge pages on Linux | The first `JSON.stringify` of 7.3 MB: 17.9 to 12.2 / 17.2 to 13.4 / 12.0 to 11.2 / 16.0 to 15.6 ms. First eval of a long text: time 0.93 / 0.95 | #289, #282, #339 | One 14 MB string with no GC after it holds 14 MB more |
| P9 | **Cells of 8 to 64 KB.** Keep the ranges of dead ones, and write a new one once | 61 rows 2.4 / 2.1 / 1.6 / 1.9 times as fast | #265, `memory/kept.rs` | 34 programs +-0.1%. With 100 to 300 cells alive some rows stay below node |
| P10 | **Skip the zero fill only if the system call succeeded** that gave the page back | `new Uint8Array` of 64 KB: time 0.67 / 0.87. With 32,717 live arrays Linux refused 7,700 calls and old words were still there | #265 | Each new path that trusts zero pages needs a test with many live mappings |
| P11 | **Choose memory by its life** (parse, compile, call, unit). Expect gains in evals and RegExp, not in the total | Eval of 3 MB: time 0.85 to 0.96 (#325), then 0.91 to 0.95 (#358). validatorjs +4% (#334). Idle 98 to 68 MB (#342). 34 programs -0.2 to +0.4% each | #325, #334, #339, #342, #358, `ep9_mem`, H41 | Keep up to 32 MiB warm: 8 cost 6 to 15% on texts of 200 to 600 KB, and 16 cost 6 to 13% when each text has another size |
| P12 | **A foreign malloc gives at most about 2%** | mimalloc +2.2 / +2.2 / 0 / +0.4%; peak +27 to +60%, an empty process 3.6 to 17 MB | Trial 12-27, H41 | Its gain on large evals is huge pages, which our own memory can ask for too |
| P13 | **Repair tables in place in a GC,** and let a minor GC skip roots that cannot be young | Atom table: worst FlightPlanner iteration 0.78 / 0.86 (0.83 / 0.85 on older bases), score +7.9 / +5.9%. Unit roots: minor pauses of Sunspider 752 to 99 ms | #318, #184 | A minor GC still walks the whole atom table |
| P14 | **Wake a waiting marker; never use a short timed wait.** On Windows 20 us sleeps up to 15.6 ms | doxbee-promise +3.8 / +2.3 / +1.6 / +2.0%, FlightPlanner on Windows +4.6% | #211 | Waking for every shared segment made lists 2.6 to 3.1 times slower. A list stays with its marker (#222) |
| P15 | **A table that was replaced must drop its entries.** Only its forward pointer may stay | One paused iterator kept 125 of 200 deleted keys alive, 200 of 200 after `clear()`; now none | #344, `ordered_table.rs` | The same holds for every structure that keeps an old version of itself |
| P16 | **Reuse zeroed mappings and clear only touched pages** (the 8 MiB VM stack) | Isolates in turn: time 0.33 to 0.48, minor faults 26,295 to 3,360 | #354, `ep9_mem/src/pages.rs` | At most 8 mappings. Windows keeps `alloc_zeroed` |
| P17 | **Delete a special case only after its last user has moved,** and measure the deletion alone | Too early: evals of 100 KB 1.15 / 1.08. The call of `mallopt` at the first Worker: without it 80 workers end at 152 / 158 MB, with it at 59 / 58 | #325, #358, `ep9_os/src/unix.rs:1383` | Without `mallopt` the workers take 0.88 / 0.81 of the time. It is memory against time |
| P18 | **Bytes for an estimate** (D, means of the start heap) | Function 72, object 73, shape 64, array 40, rope 32, short text 28 to 30, table of slots 103 to 116. Outside: 200 per function | #327 | Units are never freed: one iteration of octane-code-load keeps 666 KB outside the heap |

## 4. Start and compile

```text
 ep9 -e 0, us, linux-x64 (read before the end of the process got shorter, #255)
 program load, relocations 1,287 ##########################
 isolate                     501 ##########
 end of the process          449 #########
 compile                     174 ###
 threads                      80 ##
 run                          11
```

| # | Rule | Number | Where | Does not hold when |
|---|---|---|---|---|
| S1 | **Evals: skip function bodies** with a small recognizer that builds no tree. Compile the whole text when it cannot prove a body | multi-inspector 0.05 to 2.69, first-inspector 0.09 to 2.82 of node (x64, 12-07 to 12-30). An eval of jQuery: 5.9 to 2.5 MB of requests | #174, #176, #205, #210, #242, `ep9_frontend/src/recognize` | The gain needs functions that never run. octane-code-load calls more: 1.30 / 1.19 |
| S2 | **Large files: `--lazy-files=on`** for one big file of which few functions run | Load of `typescript.js` 447 to 113 / 289 to 92 / 502 to 181 / 523 to 144 ms (node 137, 120, 238, 196). Peak on Linux 172 to 72 MiB | #275 | Off by default, from 512 KiB on. A whole `tsc` run gains nothing. A file whose functions all run: up to 1.80 |
| S3 | **Do not copy the source text.** The unit reads the bytes of the JS string | No copy: first-inspector +10.4 / +10.5%. Shorter skeleton: First +10.4 / +10.0%. 100 evals of 2.1 MB: faults 55,544 to 4,327 | #311, #300 | ASCII only. Bytes that never die must not count for the GC budget: the peak read 204 MB, not 73 |
| S4 | **Code cache.** Turn it on where the parse is most of the run | Second run of `typescript.js` + 1 call: 562 to 96 / 399 to 72 / 324 to 62 / 490 to 77 ms. `tsc -v` 5 to 6 times as fast | #294, `ep9_unit/src/cache.rs` | `tsc` on a small project: only 1.05 to 1.14. The first run is 4 to 18% slower, 1.2 to 1.95 times for 500 small modules |
| S5 | **Start: look at the program load and the process end first.** They are two thirds of the time | 62,982 relocations write 412 pages at 2.5 us each; about 300 of these pages are locale tables. Start with a warm file cache = 0.12 to 0.20 of node (12-30) | #255, #299, #307 | With a cold file cache it is 0.209 / 0.283 / 0.159 / 0.103 of node, and no lever showed a gain there |
| S6 | **Write nothing at start that is zero already, check nothing that a test can check, free nothing at the end** | `ep9 -e 0` 0.88 to 0.91 of the time (#255), then 0.93 to 0.99 (#307) | #255, #307 | On Windows close sockets before the end, or the client loses the last answer |
| S7 | **A heap image pays for more isolates, not for the process start** | Process: 0.12 to 0.2 ms less of 2.7 to 3. Second isolate 328 to 165 / 283 to 133 us. `new Worker()` 0.92 to 0.95 | #327 | The program grows by 266 KiB and needs a second build step |
| S8 | **Workers.** Decode, hash and verify each unit once per process | First worker 0.67 to 0.71 of the time, tenth 0.48 to 0.63. 64 workers 163 to 116 MiB | #299 | Each worker still builds its own heap and tables |
| S9 | **Parse on a helper thread** only if most processors are free | octane-code-load 0.93 / 0.93 / 0.94 / 0.93 of the time | #319 | Not below 32 KiB. Up to 11% more processor time in total. 4 busy isolates on 4 processors lost 5 to 8% without the rule |
| S10 | **Bytecode units.** Hash once with the SHA steps of the processor, verify on helper threads, free nothing at the end | The TypeScript unit 22.5 to 8.8 ms (M5). 30 modules, 1.1 MB: time 0.49 / 0.48 / 0.56 / 0.59 | #177, #223 | The threads save wall time only |
| S11 | **Build tables of host classes with code,** not as static data with pointers | 5,000 unused members: static +126 / +168 us at each start, by code +3 / +18 us | #297, `ep9_vm/src/abi/host_class.rs` | On macOS the static form costs no time that can be read |
| S12 | **New exports and new names of the C library cost every start** | 20 names of the C library: +13,000 instructions (+0.46%). More names in `node:fs`: an import of one name +14.8% | #287, `ep9_os` | A price per process: 0.25 to 0.4 ms for the import. A long program does not see it |

## 5. Node and web modules: Rust or JS

| # | Rule | Number | Where | Does not hold when |
|---|---|---|---|---|
| N1 | **Write library code as Rust host classes** | ns, arm64: `url.parse` 6,644 to 330, `StringDecoder.write` 934 to 114, `new Request(url)` 907 to 189, `emit` 128 to 78, `createHash` to `digest` 1,256 to 557 | #321 to #383, `ep9_rt/src/node`, `ep9_rt/src/web` | A class of the program that extends `Response`: `new` 1.13 to 1.24 |
| N2 | **The border is no reason for JS.** Keep JS only where a function does little more than property reads | See the diagram in section 0. Five options with defaults: T0 26 ns in JS, 18 to 23 in Rust; T1 11 in JS, 18 to 23 in Rust | Study 12-27 | So readers of options can lose in T1 |
| N3 | **Whole tools gain little from faster library code** | Upper limit: `tsc` 0.1%, prettier and Babel 1.2 to 1.6%, vite and Rolldown builds 3 to 6%, a program of 40 ms 17 to 21% | Study 12-27 | A server or a loop over one call sees the full gain |
| N4 | **For tools, cut the first use of a module before its calls** | First use of library JS cost 4.6 to 9.3 ms per tool; 71% was load of bytecode. On arm64: `require('stream')` 1,567 to 311 us, `registerHooks` 545 to 23, `require('crypto')` 813 to 115 | #323, #352 to #361, #360, #380 | The first typed array of the engine still costs 76 to 92 us |
| N5 | **Copy a model object with its last shape.** Never add result properties one by one | 5 properties: one by one 193 ns, copied 20 ns, the same as a JS literal | `Cx::new_object_from`; #337 | The model must stay fast: N6 |
| N6 | **Test each host class in a program with more than 64 different first property names** | `{}` holds 64 fast first names. After that the model became a dictionary, and objects made from it had no fields. Express, Fastify, Koa and Vite failed, all small tests passed | In work (http server, http client), `node/stream/data.rs` | The repair gives right answers there, but on a slower way |
| N7 | **Keep what host code reads on each call:** a read site, a kept key, or an answer with an epoch | `new EventTarget` 121 to 53 / 135 to 60 ns. `createInterface` in T1 0.97 to 1.12 of Sparkplug, after 30 names were no longer hashed each time | #363, #337, `ep9_vm/src/abi/host_props.rs` | `inspect` and `assert` still copy options by name: 34 rows below 1.00 |
| N8 | **Waits.** Use `await_host` for a wait in Rust, and `promise_of` for a call that never waits | 27 ns, a closure and `then` in JS 45. No wait: 67.5 ns in the wrong form, 37 in the right one, 40 in JS. `pipeline` 40,987 to 27,173 ns | #328, #382, `ep9_rt/src/flow.rs` | `await` of a pending promise on Zen 3: 2.5 to 3.9% slower |
| N9 | **Byte loops need SIMD that is picked at run time.** A plain Rust loop on x64 is built for SSE2 only | Time of node, Zen 4: `atob` of 16 KB 35.9 to 0.63, `btoa` 11.2 to 0.79, `isUtf8` of 1 MB 12.1 to 0.68 | #371, #377, `ep9_platform/src/simd_codec.rs` | One hard character can send a block to the slow step. Codecs and searches are still 40% of the whole gap in node's benchmarks |
| N10 | **Buffers above 64 KB: count new pages and copies first** | Base64 of a large buffer: the codec is 6 to 8% of the time. A read of 16 MB: 45 to 50% page faults and clearing | #393 | - |
| N11 | **Let at most 4 KB of text wait in a Hash** | Above 8 KB: up to 3 page faults per call, 1.25 to 1.4 times the time. With the limit 0.89 to 0.94 | #323 | Measure again after a change of the allocator |
| N12 | **Never start a network buffer in the first 32 bytes of a page.** Zen 3 and Zen 4 copy at half speed from there. glibc puts large blocks at +16 | 1 MB of text by socket: T0 0.72 to 1.41 of node (Zen 4), T1 0.84 to 1.52 of Sparkplug (Zen 3). Proven with 13 places on 7 machines. Read before the merge | #394 in work, `ep9_rt/src/net/room.rs` (lane) | Zen 5, Intel and arm64 do not show it |
| N13 | **`Ep9.serve`: make Request, Response and Headers in Rust,** and touch the state only when JS reads it | hono, 1 core, 100 connections, T0 against node with its full JIT, HR1 to HR5: x64 1.96, 1.75, 1.40, 1.54, 1.50; arm64 3.63, 3.03, 2.44, 2.75, 2.76 | #228, #321, `ep9_rt/src/web/fetch` | `Response.json` of 144 KB stays at 58 to 60 MB |
| N14 | **Clear the native stack after a body of 4 KB or more.** An old word there keeps the body alive | Peak with an async handler and 144 KB: 58 to 19 / 58 to 18 MB. Price 910 / 520 instructions | #228 | See P4 |
| N15 | **`node:http`: hand the bytes from the socket straight to the parser,** and send head and text in one write | 42 of node's http programs: T0 2.01 / 1.74 of node, T1 1.23 / 1.48 of Sparkplug. An idle connection 5.9 / 5.8 KB, node 16.5 / 15.4 | In work (http server) | A `data` listener, a pipe or an upgrade goes the ordinary way |
| N16 | **With 1 connection the rate measures sleep, not work.** Report processor time beside it | T1 on x64: 0.82 to 0.86 of the rate, but 25.6 against 27.6 us of processor time | In work (http server) | With 50 connections the rate is fair |
| N17 | **Short connections: count the instructions of one connect and close** | ep9 494,000, node with its JIT 64,000. Four reads of an error table were a tenth of the time | #394 in work | Accepting many at once is faster and changes node's order of events |
| N18 | **Members that a program can replace:** read them at each step, and go on in Rust only while they are the original | The test costs 43 to 50 cycles per `Hash.update` (arm64) | #321 to #324, `Cx::own_is_as` | A test of a whole module record took 388 instructions; a record of 3 slots repaired it (#363) |
| N19 | **Late write-back.** Mark a dependent value as old, write it once when somebody reads it | 5 changes of `searchParams` and 1 read of `href`: 221,078 to 43,962 instructions | #204, `ep9_rt/src/web/url_params` | Every reader must ask for it, also `inspect` and `structuredClone` |
| N20 | **Build a large Rust value in its final place** | A move of the 180-byte URL cost 30 ns: `new URL` 0.46 to 0.38 of the old time. The parser takes 0.59 to 0.92 of the time of ada 4.1.1 | #197, #333, `ep9_url` | One list on V3 stands at 1.03. A rare case in the hot body cost 13 to 22% time at 2% more instructions |
| N21 | **Compression: `zlib-rs` and `structured-zstd` in Rust are fast enough;** only brotli packing stays behind | 42 zlib rows: T0 2.81 / 3.29 of node, T1 2.49 / 2.83 of Sparkplug. Packing with brotli 0.85 to 1.00 | In work (node zlib), `ep9_zlib` (lane) | +2.8 MB of code. An open Deflate stream takes 323 KB, node 215 |
| N22 | **Plan 107 to 121 bytes of machine code** for each line of library JS that goes to Rust | From start to end of the port the program grew from 35.7 to 38.9 MB (arm64). One outlined copy of cold calls gave 93 / 105 KB (arm64 / x64) back | #337, #352, #383 | The total also holds Node-API, codecs and argon2 |
| N23 | **T1 does not repair a slow host function.** Repair the Rust body | T1 / T0 over 2,547 rows: median 1.00. Forced T1 takes the low x64 rows from 0.65 to 0.67 | #393 | 84 rows wait for the loop entry (J11), 2% of the gap |
| N24 | **The first random byte of aws-lc costs 15 to 20 ms in each process:** it measures the jitter of the clock for its seed. `AWS_LC_SYS_NO_JITTER_ENTROPY` in `.cargo/config.toml` turns that off at the build, and seeds come from the operating system, as in OpenSSL | First use of a private key: 17 ms to none (M5) | `.cargo/config.toml`, `ep9_crypto` | A build that does not read that file gets the old cost back |
| N25 | **SHA-512 on x86-64: the order of the additions in a round counts,** and a compiler does not keep it, so each round is one `asm!` | 1 MB on Zen 5: aws-lc 1,110 us (no body for AVX2), ours 902 to 958, node 815 | `ep9_platform/src/digest.rs` | On aarch64 aws-lc is the fastest: 796 us, node 810 |
| N26 | **A small write over TLS costs a record and a system call.** Let the small writes of one turn go out together | Rows of `benchmark/tls`: 0.08 to 2.5 of node | `ep9_rt/src/net/sock/tls.rs` | A large write has its own call at once |
| N27 | **rustls takes P-384 before X25519 when the provider has both.** Give it the one group that you chose | A handshake with P-384 is slower and often has one round trip more | `ep9_tls` | - |

## 6. How to measure

Pick the setup by the size of the effect. Change of one program that is only noise, base and new in turn (median / largest):

| Setup | linux-x64 | linux-arm64 | macos-arm64 (M1) | windows-x64 |
|---|---|---|---|---|
| 20 to 29 hosted machines, 3 runs each | 0.3 / 1.1% | 0.1 / 0.7% | 3.7 / 12.8% | 0.7 / 3.6% |
| 1 rented machine, 8 cores, 5 pairs (D from score tables) | 1.3 to 2.3 / 26% | 0.4 to 0.7% / - | - | - |
| 6 or more link orders per side | resolves 0.3 to 1% | resolves 0.3 to 1% | no tool | no tool |

| # | Rule | Number | Where | Does not hold when |
|---|---|---|---|---|
| Q1 | **Place of the code.** Below 3% in one program compare instructions, then link both sides in 6 random function orders | As built: cdjs +1.8%, hash-map +1.5%, ai-astar +1.4% cycles; over 6 orders +0.1, -0.4, -0.1%. hash-map on x64 moves up to 15% by the order alone | #293, #268, #320; lld `--shuffle-sections` | Linux only. About 2 of 100 programs are marked by chance in each run |
| Q2 | **64-byte functions make the draw smaller, not zero** | arm64: spread 2.17 to 0.75% (padding), 2.20 to 1.23% (random order). Score +0.4% in T0 and T1 | #320, `.cargo/config.toml` | Text +4.0%, file +1.5%. macOS gains nothing. x86-64 has the rule and still moves. `RUSTFLAGS` in the environment removes it |
| Q3 | **Equal instructions do not prove "place of the code".** Read the machine code on the processor that shows the loss | `await` of a pending promise: 1.09 to 1.13 on 3 x64 models with 5 of 2,800 instructions fewer. The cause was registers sent to the stack | #328, `ep9_vm/src/abi/jobs.rs` | A test with 5 link orders had said "place": it ran on two models without the loss |
| Q4 | **Sweep the start of the stack** in 256 steps of 16 bytes when one model is 10% slower at equal instructions | JSON.parse: 4 of 256 places slow, 12 to 13% on every V3 machine | #293, #301 | The median over all arm64 machines hid it |
| Q5 | **Sweep the page offset of large buffers** when one machine gives a stable bad row | See N12 and E23 | #265, #394 in work | node has the same fault, so a ratio against node can hide it |
| Q6 | **A ratio belongs to one processor model.** Run base and new in turn on the same machine and name the models | T0 / node differs by 10% between x64 models (crypto 35%), by 2% inside one model, by 3% between N2 and V3 | #234: one build read 1.066 on Zen 4, 0.984 on Zen 5 | Hosted machines change the model per run: take the median of 3 to 12 |
| Q7 | **Server tests: count process starts, not seconds** | T0 on N2 has two speeds from start to start, 75 to 90 and about 100 thousand requests per second. The median of 12 starts can be off by 7%. A "loss" of 0.82 to 0.87 became 1.005 with 96 starts | #265, #247 | V3 is steady: 0.999 to 1.004 |
| Q8 | **A score that jumps between two levels has a mechanism.** Count the bad runs, then read `--gc-stats=phases` | splay on Windows: 97 or 55 points. Fewer major GCs with growing marked bytes = dead cells that stay alive (P4). The other cause is a policy limit (P6) | #208 | - |
| Q9 | **Find the writer of a bad word with a hardware watch.** Test each repair on the failing machine type before anyone reviews it | 4 explanations from reading code were each refuted by a run. One watch named the writer in 768 of 768 hits | #208 | It needs a run that fails often: here 4 machines, 12 runs each |
| Q10 | **Look at `--tier-report` before you read a T1 number.** `compiled=0` means that you measured T0 | A first program set showed 0% for a real gain of 10%: its loops ran at the top of the script. test262 with sampled T1 runs T1 code in 0.9% of the tests, 5.0% with `tier-stress`, 91% forced | #251, #308 | J11 changes the first case |
| Q11 | **Look for causes on a V3 with `perf stat`; use x64 for time only** | Our x64 machines give no counters. N2 gives 0 for L1I, L2 and TLB events | Study | Rows that lose on one x64 model stay without a proved cause. A profiler costs time itself: it showed 6% gain where a count gave 9% |
| Q12 | **Fewer instructions are worth about 3/4 as cycles on arm64, much less on x64.** Decide by time on x64 | 19 handlers: arm64 -8.2% instructions, -6.2% cycles; x64 -4.0% instructions, -0.6% time | Study 12-24 | It fails when the text grows (J1) |
| Q13 | **The 34 programs hide ordinary ones.** Time programs that use the changed code in another way; show the median beside the mean | T1 / T0 on 34 ordinary programs, x64: mean 0.967, median 1.010, 14 programs 3% slower | #251 | Read before #276, #343 and #374 |
| Q14 | **Peak memory on Linux: read `memory.peak` of a cgroup,** not RSS. A huge page that was given back in part is still charged | First form of the 2 MiB groups: charged peak 1.42, 1.36, 1.99 times the base; RSS showed nothing. After the repair 1.011 / 1.003 | #222 | It counts the file cache too, so compare with a base. `tools/bench/cross/mem.mjs` still reads RSS |
| Q15 | **Peak memory moves with size and link order.** Sweep the size before you blame a change | Single sizes -17 to +28% at a mean of 1%. proxy-mobx, one source: 19.3 to 21.6 MB. Slow growth needs 30 to 40 minutes, not 10 | #230, #286, #265 | Small heaps move most |
| Q16 | **Check that the work still happens** before you believe a factor of 100 | C at -O3 dropped two loops: 107 and 80 ms to 0. `repeat` of 144 KB: 377 ns unread, 16.2 us read | #249; [R44](44-ts-aot-2026.md) | - |
| Q17 | **Be fair to node:** plain `.js`, no TypeScript class fields, loops inside functions | An empty field `x: number;` made nbody 7 times slower in node. A `.ts` file costs node about 25 ms at the start. A loop at the top of a script ran 5 times slower | Study 12-31 | - |
| Q18 | **The program's own `n` can be the shape of the data or fill a cache.** Read all configurations | One `inspect` row: 1.10 at 1,600, 0.55 at 4,000. The configurations nobody had read held 22% of rows below 1.00, the others 11% | #393, `tools/node-bench` | 300 ms per row is enough against `--jitless`. Plain node needs 1 to 5 s |
| Q19 | **Do not compute a gain from a profile share.** Try the repair for an hour | Computed 0.05, measured 5.0; computed 1.51, measured 2.4; computed 1.4 to 1.6, measured nothing | #393 | A change of the program can give a safe upper limit |
| Q20 | **Prove a cause in one binary** with a switch: off, on, and the real base | M1: off = the base (+0.1%), on = 10.1% less time | Study 12-25 | The switch must not touch the whole process, as an allocator option does |
| Q21 | **Check that both sides are what you think.** Delete the old binary, stop at a failed build, compare hashes, keep the file name `ep9` | Seen: a build measured against itself; an old binary after a failed build; tests that worked only for a file named `ep9` | #393, #330 | - |
| Q22 | **Repair a test that is true by chance by planting the event.** The old form must fail always, the new one never | A clock read after the timer: 50 of 50 fail with a planted pause, 0 of 50 after | #390, #253, #288, #305 | Never "run the round again": that can hide a wrong decision |
| Q23 | **Run changed VM tests in debug, release and with no optimization,** and once on a machine with 16 GB or less | An allocation of 34 GB stayed unseen on machines with 64 GB. A test needed 2,195,456 bytes of stack on Windows; it had 2,097,152 | #258, #391 | - |
| Q24 | **Measure what the work waits for.** One warm build folder and a store of finished builds; one full test round per change | On 12-31 the lanes waited 57 to 85% of their time for hosted runs. A cold build takes 13 minutes | Work scripts, not in the repository | A release build uses about 2 cores: more slots help, a larger machine does not (D) |
| Q25 | **Split a check above 25 minutes** by a list that a guard compares with the whole. Bound parallel links by memory | A pull request: 50 to 57 minutes in 85 jobs, about 25 to 38 in 148. One release test of `ep9_rt` links with 6.97 GB | #187, #201, #304, #378, `.github/scripts/ci-guard.mjs` | macOS gives few machines at a time and is 2 to 3 times slower |
| Q26 | **A weak form of the program makes a factor.** Rewrite it for the other engine and time it again | node 24, linux-x64, usual form / best form: `BigInt` with `asUintN` round each step 13 times, 6 or 4 classes at one call 10, class field lines 8, bit count by a loop or by the formula 4 | [R44](44-ts-aot-2026.md) 1.2 | It works for us too: these are forms that ep9 can make fast and node does not |

## 7. Tried and dropped

| Area | Idea | Result | Where |
|---|---|---|---|
| T0 | All bytecode handlers as generated machine text (M5c) | 19 handlers +1.7 / +5.4%, Windows +2.9%. Bound for all 292 about +3 / +10%, Windows +4.5% (D). If wanted on arm64: 8 handlers give most of it | Study 12-24; two cheap parts went into #246 |
| T0 | More fused pairs (`LdaZero` + `Star`, `Ldar` + `Return`, ...) | Each alone 0.99 to 1.017 of the time | #234 |
| T0 | Fill a new frame 4 slots per pass on x86-64 | Small functions 3 to 7% slower; it pays on arm64 | #246 |
| T0 | A short front in `GetNamedProperty` | A site that leaves it does its first steps twice: getters +5.8% instructions | #246 |
| T0 | Keep the first shape for `Object.create(p)`; keep the names of bound functions | 5 to 18% faster with 1 prototype, 1.10 to 1.13 with 16. `bind` 1.12 to 1.15 with 8 names | #293 |
| T0 | The prototype-name cache also for `o[k]` | Tables with many names 5 to 22% slower | #278 |
| T0 | Two-stage JSON index as in simdjson; integers by words; 32-byte steps | The index costs more than it saves on every text. Integers up to 51% slower. 32 bytes: nothing | #229 |
| T0 | A rope for one replaced place in a long text | The first read makes it flat: up to 1.58 | #293 |
| T0 | A shorter way for all BigInts below 2^63 | 5 to 9% faster on Linux and Windows, 20 to 50% slower on M1 | #293 |
| T0 | One test in place of all guards of a plain promise | At most 3.4% of doxbee-promise, and every store in 3 tiers must keep the flag | #191 |
| T0 | RegExp: keep the result of an exec on a constant text; build the static values when read | Ordinary programs 3 to 4% slower; no instructions saved | #241 |
| T1 | T1 code within 4 GiB of the program on macOS | +9.5% alone, only +3.0% (95%: 2.4 to 3.4) after #312; the limit was 5%. A fixed address near the text is easier to hit | Closed 12-28 |
| T1 | T1 text in a hole inside the program on Linux arm64 | Two trials disagree, 1.011 and 0.94 of T0; the later one counts. The hole cost T0 up to 8% | Study; #247 solved the case |
| T1 | One code object for all copies of a function | mobx-startup -1.1 to +0.7%: the cost is the code that runs, not the copies | Study |
| T1 | Code for every function after 8 samples; a sample each 2,000 units, not 10,000 | 34 programs -1.5 / -1.1%; `tsc` 1.03 to 1.12 of the time | Studies |
| T1 | First question at hotness 4, 8 or 16 for all functions | delta-blue on x64 from 7% faster than T0 to 5% slower | #259 |
| T1 | Small text levers alone: cold blocks apart, 64 sites for 256, 64-byte starts, joined miss tails | 0.97 to 1.05 of the time, no clear sign | #273, #374 |
| T1 | A T0 handler that enters T1 text itself | A call 15.6 to 13.6 ns, but T0 alone runs up to 1.5% more instructions | #233 |
| T1 | The end of the microtasks as the end of a request; T1 off by processor model | Programs that are no servers 1.1 to 1.7 times slower; 5 compute programs would take 1.3 to 1.6 times as long on N2 | #247 |
| T1 | `next()` and for-of with no Rust frame | arm64 -2.4% time, x64 0 to +1.3% | #312 |
| T1 | RegExp machine code only after 512 to 4,096 runs | First iteration 2 to 4% better, the average 1 to 7% worse | #259 |
| T1 | AOT units: rare cases only inside loops | Text 28 to 23 times the bytecode, speed 0.01 to 0.04 lower on 10 machines | Study, held |
| GC | Clear the dead stack before every GC | No gain in 14 server rows and 12 programs: the words lie in live frames | #245 |
| GC | A larger or slower-falling rest of free pages | Rest of 1/4: a server grew 133 to 158 MB in 40 minutes. Fall of 1/16: peak +2.1 to +2.4%. 1/12 is the choice | #265 |
| GC | Cells of 8 to 64 KB in shared pages | Windows 0.46 to 0.60, but on Linux 16 KB with 1,000 alive took 1.8 to 2.0 times as long | #265 |
| Memory | mimalloc or snmalloc for the whole program | See P12. snmalloc: score -2%, start 13.5 ms in place of 3.0 | Trial, H41 |
| Memory | Settings of glibc (`top_pad`, trim and mmap limits, huge pages for all) | Other programs 5 to 16% slower, or 4 MB more in each process | #205, #282 |
| Memory | The Windows segment heap | multi-inspector 0.81 of the time, but the process no longer stopped at each double free | #231 |
| Memory | Atom table, GC lists and job queue in pool blocks | No gain. Peak 1.11 to 1.13 (table, 300,000 names) and 1.07 (lists). Queue: doxbee-async 1.01 to 1.02 of the time | #318 |
| Memory | Report units and texts to the GC as external bytes | No GC can free them, so it only starts more GCs | #300, #342 |
| Start | Packed relocations; an early or spinning front-end thread | 1.003 / 1.000. Early: 50 imports +13%. Spinning: +55% processor time | #255, #223, #299 |
| Start | Compile a whole lazy file once 1/2, 1/4 or 1/10 of its functions ran | No limit brings all-run files under 1.1, and it spoils svelte: 0.76 to 1.15 and 1.28 | #275 |
| Node | Host waits in the loop that settles JS reactions | `await` of a pending promise 1.09 to 1.13 on 3 x64 models | #328 |
| Node | `URLSearchParams.sort` by merged runs; a percent encoder with no branch | 1.8 to 2.0 times slower; 73 to 179 instructions more per URL | #333, #197 |
| Node | The class `Timeout` in JS | 2.45 times the instructions of plain numbers; from a Rust model 0.87 | #271 |
| Node | Accept 64 connections per event | A higher rate, but another order of events than node | #394 in work |
| Node | Look for events for 10 us before the loop sleeps | +10 to 12% with 1 connection, nothing with 50, and it takes processor time from others | In work (http server) |
| Node | The crates `brotli` for speed and `ruzstd` | brotli packs large inputs at 0.43 to 0.69 of node, ruzstd stood at 0.26 to 0.48 | In work (node zlib) |

## 8. Open levers

The largest first. "Tried" = a trial patch was measured.

| # | Lever | Expected | Where, and what stands in the way |
|---|---|---|---|
| L1 | Connect T2 to the engine, first for functions with loops | Kernels run 5 to 36 times as fast as T1. Programs: about 2 times on richards, delta-blue, raytrace (G) | `ep9_opt`. Needs the seam in `ep9_vm`, live shape ids, strong roots; H08, H25, H30, H34 |
| L2 | `shift` on a long array: move the start of the cell, not the elements | push + shift on 10,000 elements, T0 against `node --jitless`: 737 and 78 ns on x64, 2,097 and 162 on arm64. At 50,000 V8 moves the words too, and both are about equal | In work (array shift), `ep9_vm/src/abi/dense.rs`, `ep9_heap` |
| L3 | Codecs and searches: pair search with AVX2 and NEON, UTF-16 and UTF-8 by blocks, Latin-1 to UTF-8 | 160 rows, 40% of the gap in node's benchmarks. Tried: a search for `--l` 0.16 to 2.4 / 0.29 to 1.4 of node | `ep9_rt/src/node/buffer/search.rs`, `web/codec.rs`, `ep9_platform/src/simd_codec.rs` |
| L4 | Typed array load and store in T1 text | Tried: 0.29 to 0.59 of the time of Sparkplug, now 0.9 to 1.6 | Patch is ready. H25 says that T1 decodes no native word of a cell |
| L5 | A survival rule with two limits (enter and leave) | Servers with texts of 11 to 19 KB: 1.4 to 1.8 times the requests, 55 MB in place of up to 240 | `after_gc` in `ep9_heap/src/heap.rs` (P6) |
| L6 | Smaller start: program at a fixed address, or locale tables with no relocations | Fixed address, tried: 2.97 to 1.90 / 3.01 to 1.97 ms. Tables: 0.7 to 0.8 ms (D) | The first gives up a random program address: a choice of security. The second needs another form of the ICU4X data |
| L7 | `--lazy-files` on by default, with a lower size limit and a helper thread | Load of `typescript.js` 0.25 to 0.36 of the time. With 4 KiB for 512: prettier 371 to 202 M instructions | #275. Files whose functions all run must stay under 1.1; H01, H04 |
| L8 | Code cache: keep the first run lazy, let a thread or the second run store the unit | 330 to 400 ms on the first run of `typescript.js` | #294 with #275 |
| L9 | A cheaper setup of a socket | 494,000 instructions per connection, node 64,000 | #394 in work |
| L10 | Own keys of an array in `inspect`, the table of required files, `vm.Script` with a compile cache | Tried: rows of 0.02 to 5.0; the second `require` 0.18 to 2.0 or more. `vm.Script` stands at 0.01 to 0.25 | `ep9_rt/src/node/inspect.rs`, `ep9_rt/src/module`, `ep9_rt/src/node/vm/script.rs` |
| L11 | An inline-cache case for the accessor behind the global `Buffer` | Upper limit 1.45 to 1.50 on nearly all buffer rows (a change of the programs) | `ep9_vm/src/ic.rs`, `interp/tails.rs` |
| L12 | Fewer cells at the birth of small arrays, typed arrays, Map and Set | About 55 rows of the built-in map above 1.10. `new Map()` 645 instructions against 109 | `ep9_vm`, cell layouts |
| L13 | `bind` over many different functions | 400 functions: 9 to 14 times the time of node | `ep9_vm/src/bound.rs` |
| L14 | A wider choice of T1 functions in long runs | `tsc` 4 to 10% on x64, 4 to 5% on V3, 0 on N2; 34 programs -0.6 to +0.2% | `choose.rs`. A start after 1,000 samples costs 4 programs 4 to 13% |
| L15 | Weights of the choice after J5, J10 and J11 | Forced T1 is about 10% faster than sampled T1 on `tsc` (x64), so the choice still leaves something. The gain after the join is not measured | `choose.rs`, H38. Work for the join of the three lanes |
| L16 | Less T1 text for each access site | `tsc` at most 5% on V3, 11 to 13% on N2 (D). A named load takes 328 / 240 bytes with its cold part | `ep9_baseline/src/templates/` |
| L17 | JSON.parse of objects whose keys never repeat | Now about 2 times the time of node | `ep9_builtins/src/json/parse/` |
| L18 | More than 64 first names on the root shape of `{}`, for names in the code only | Babel -3.5 to -3.9% instructions (tried). Price: 3,000 such literals 138 to 180 ms | `MAX_TRANSITIONS`, `ep9_vm/src/shape.rs:232` |
| L19 | A promise in one cell | About 6% of doxbee-promise (D) | A frozen rule of H20 |
| L20 | Resume a generator by a frame switch | `next()` 954 to about 780 instructions; js-tokens 2 to 3% (D) | A frozen text of H14 |
| L21 | Store of a new element after a Proxy was used as a prototype | ML +1.7 to +3.3%. The JetStream driver itself breaks that fuse | T1 and T0 routines, in work (T1 steps) |
| L22 | Free units that nothing can call any more | 666 KB per iteration of octane-code-load, 162 of its 205 page faults; no time measured | Route RT-UNIT-FREE |
| L23 | Cheaper throw and catch over a T1 call | 50 ns on Linux and 57 to 67 on Windows, 33 and 40 in the nested form | `ep9_tier`; entries at the catch handlers |
| L24 | TypedArray sort with a comparator on x64 | 3 to 6% slower since #391 | `ep9_builtins`, two copies of the merge sort |
| L25 | Tools: a link-order runner in the repository; `memory.peak` in `mem.mjs`; an x64 machine with counters; `tsc`, prettier and Babel as fixed T1 rows | Decides changes of 0.3 to 1% in one job; shows losses that the 34 programs hide | `tools/bench` |
| L26 | `BigInt.asUintN(64, ..)` chains as 64-bit integers in T2 | SplitMix64: node 24 11.1 ms in this form, C 1.8 (linux-x64). ep9 has no such path; T0 is at 0.47 of node in the usual form | `ep9_opt`. Needs the pattern and one check of the built-in, no type |
| L27 | An error that is thrown and caught in one function, and nobody reads it, as a jump | 0.31 us in T0 to about 0.005 us, as in Bun AOT (D) | T2, after inlining |
| L28 | Count the field kinds: the share of named reads whose field kept one kind and whose place has at most 4 shapes, on `tsc`, prettier, terser, hono | Decides bare double fields and a link step over the whole program: 50% or more in 3 of 4 = build, below 25% = stop | T0 with a counter; H17 keeps the bits. [R44](44-ts-aot-2026.md) 7.3 |

## 9. Older statements that are wrong now

| File:line | It says | Right now |
|---|---|---|
| `docs/research/34-jetstream-why.md:28-29`, `docs/research/README.md:60` | ep9 is at 0.500 of `node --jitless` | Right on 12-07. T0 is at 1.586 / 1.665 / 1.617 / 1.545, all 34 programs above 1.0 (#383) |
| `docs/research/34-jetstream-why.md:108`, `:132` | Eval code has no lazy path and no eval cache | Both exist (#174, #176, #205, #242), on by default (#163) |
| `docs/research/34-jetstream-why.md:110` | V8's `shift` is one memmove up to 100 elements (read as the whole story) | For longer arrays V8 moves no element until about 50,000: 78 ns at 10,000, ep9 737 (L2) |
| `docs/research/34-jetstream-why.md:139` | A JIT does not speed up the RegExp engine | T1 makes machine code for RegExp: +29 / +20% on regexp-octane (#203) |
| `docs/research/35-v8-13-8-optimizations.md:71`, `37-roadmap-r37.md:404`, `40-mvp-plan.md:306` | All 74 sized levers together give about 0.84 | T0 alone reached 1.59. A sum of sized levers is not a ceiling |
| `docs/research/40-mvp-plan.md:49`, `:308`, `:345` | The JetStream line needs T1 at 1.4 times T0; about 15 of 34 rows stay slower | T0 alone passed node on all 34 programs (#240) |
| `docs/research/35-v8-13-8-optimizations.md:69`, `:374`, `41-0b-note.md:343`, `:414` | A copying nursery is the sixth lever | Not needed for the doxbee pair: P2 and P3 did it with no moving object |
| `docs/research/35-v8-13-8-optimizations.md:327` | 16 free pages (4 MiB) stay | That is only the floor. The free pages of the next budget stay (#179, #336) |
| `docs/plan/03-gc.md:254`, `:257` | The page cap is 16 to 256 pages; an idle process can keep 256 MiB | No upper bound of its own since #336. An idle event loop gives back what is above 64 MiB |
| `docs/research/26-m2-month13-alloc-simd.md:40`, `docs/research/README.md:52` | SIMD is a rider (1.000 to 1.0025) | True for the TypeScript kernel only. JSON.parse +12 / +11% (#229), `atob` 57 times as fast (#371) |
| `docs/research/22-m2-stuck-causes.md:574` | A `Star` lookahead saves 0 instructions | Instructions are the wrong judge: +1.2% on x64, 2.77% fewer cycles on arm64 (E7) |
| `docs/research/23-m2-month11-levers.md:47`, `:165` | Fewer ALU instructions in a handler save 0 cycles | True for x86-64 only. On N2 -8.2% instructions gave -6.2% cycles (Q12) |
| `docs/research/23-m2-month11-levers.md:49`, `:481` | The alignment rule removed the placement draw | Only for the TypeScript workload. One x64 program still moves by up to 15% (Q1) |
| `docs/research/22-m2-stuck-causes.md:457`, `23-m2-month11-levers.md:320` | A generated interpreter is the only item with 10% or more | Bound about +3% on linux-x64, +4.5% on Windows, +10% on linux-arm64 |
| `docs/plan/05-aot.md:378`, `:407` | M5c is the way out if baseline-AOT stays below 1.3 times T0 | It gives at most 1.10 times T0, so it cannot take that place |
| `docs/plan/05-aot.md:368`, `:421`, `04-execution.md:57`, `docs/research/14-dual-mode-architecture.md:123-124`, `16-aot-synthesis.md:257` | Baseline AOT code runs 1.6 to 2.8 times the interpreter, at 7 to 8 times the bytecode | 1.2 to 1.4 times T0, at 28 to 37 times the bytecode (J26). T0 is faster than the interpreters behind the old numbers (D) |
| `docs/plan/05-aot.md:178` | Field-type hints buy less in ep9 than in V8, because of our number form | nbody in C with our form: 98 ms, with "doubles only" 57, bare 42 (J29). The opposite may be true |
| `docs/research/06-execution-tiers.md:35-36` | A baseline tier gives 1.5 times, with inline caches 2.6 times the interpreter | At #251 T1 was 10.6 / 11.4% above T0. The useful number is T1 against Sparkplug |
| `docs/adr/H07-address-space-and-code-range.md:73`, `docs/plan/04-execution.md:149`, `docs/research/11-dual-mode-vms.md:147` | Apple M1 never predicts targets beyond 4 GiB | The window counts, not the distance: equal upper 32 address bits. Up to 2 far branches are predicted too (J24) |
| `docs/plan/notes/t1-s4-design.md:169` | A return by an indirect jump loses the return predictor (G) | Not on N2: at most 0.004 missed branches per call. The cost was a chain of loads (J6) |
| `docs/research/41-0b-note.md:278-282` | Dictionary objects by cause: new prototype 40%, attribute 17.5%, delete 10.8%, preventExtensions 1.0% | These four stay fast since #302. "Add limit" (30.7%) is open (L18) |
| `docs/research/17-aot-refutation.md:52-53`, `docs/plan/05-aot.md:118` | Hello-world start is runtime bootstrap and snapshot design | For ep9 half of it is the program load, a sixth the end of the process. An image saves 0.12 to 0.2 ms (S5, S7) |
| `docs/adr/H13-snapshot-stable-indices.md:74` | Start with the snapshot at least 2 times faster | The process 1.00 to 1.17, the second isolate about 2. The line should name the isolate |
| `docs/adr/H41-memory-outside-of-the-gc-heap.md:172`, `:226` | The last `mallopt` call goes with the lane mem-vm | It stays (P17) |
| `docs/research/05-gc-design.md:132` | The risk of a conservative scan is a missed pointer | The cost that we measured is the opposite: stale words kept up to 1.3 GB alive (P4) |
| `docs/plan/10-quality.md:82`, `:145`, `:235` | Instruction counts are the regression check of a pull request | They miss real losses at equal instructions (Q3, Q4). A hot path also needs paired time on 3 x64 models and on V3 |
| `docs/plan/10-quality.md:76`, `:149`, `docs/plan/02-architecture.md:25` | Memory = peak RSS | Right for the ratio of G7. For a decision on Linux use `memory.peak` (Q14) |
| `docs/research/38-ada-url-port.md:79`, `:848`, `40-mvp-plan.md:127`, `:177` | The URL class and the fetch classes are JS on host functions | Rust since #333 and #321. `new URL` takes 0.38 to 0.44 of the time |
| `docs/research/38-ada-url-port.md:590`, `docs/decisions-log.md:7154` | The fast entry has the `@` gate `authority_has_at` | Taken out with #197 |
| `docs/research/39-arch-perf-toolchain.md:166`, `:181-184` | The gap of the URL class is engine work on equal JS; repair the JS shape and private names first | The JS form was the gap. A model object (B-5) and leaf calls (B-6) gave the gain (N1, N5, E4) |
| `docs/research/39-arch-perf-toolchain.md:194`, `docs/adr/H40-runtime-host-contract.md:81` | T1 sees host functions only through the host-call stub | T1 calls leaf forms and host getters directly since #366 |
| `docs/research/40-mvp-plan.md:235` | A bare host call costs 20.3 / 44.8 ns | On N2 15.1 ns in T0 and 12.2 in T1 with the loop, 7 without it (12-27) |
| `docs/research/42-hono-hot-note.md:38`, `:41`, `:204`, `:283` | No x64 route is shown ahead of node; HR5 needs T1 | x64 1.40 to 1.96, HR5 1.50 / 2.76, all in T0 (N13) |
| `docs/research/42-hono-hot-note.md:58`, `:263` | Medians of 3 to 9 pairs on N2 | One binary has two speeds there: read those ratios with at least 7% of error (Q7) |

True today, false when a lane of 2026-12-31 merges: `docs/plan/13-execution-modes.md:336` ("T12 is not built", loop entry), `docs/adr/H42-node-api-contract.md:81` and `docs/plan/notes/mvp-fetch-gaps.md:38` (no `node:async_hooks`), `docs/plan/07-runtime.md:22` (net, http and zlib have names only).
