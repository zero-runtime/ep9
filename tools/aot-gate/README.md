# tools/aot-gate

Does ahead-of-time code in ep9 work? One command gives the answer, for each program and each mode.

```text
 programs ──► node: which files does each one load?
          ──► ep9c build: a unit for each file, in the form of the mode ──► units.json
          ──► one run with the counters on:  every unit used?  no file compiled?  native code used?
          ──► the measured runs, the modes in turn
          ──► stdout, stderr and exit status against node 24.22.1, byte by byte ──► a verdict
```

```sh
node tools/aot-gate/run.mjs --ep9 target/release/ep9 --ep9c <ep9c of the same commit> --programs short
node tools/aot-gate/random.mjs --ep9 .. --ep9c .. --programs-tool <random_programs> --facts-tool <wrong_facts>
node tools/aot-gate/debugger.mjs --ep9 .. --ep9c ..   # a debug client comes while the code of a unit runs
node tools/aot-gate/selftest.mjs      # each fault of a stand-in of ep9 is seen; no build
```

The CI runs all three: `ci.sh`, in a job on linux-x64 and linux-arm64 and as a step of the job `rt` on macOS and Windows.

The node that runs a script is the reference: 24.22.1. `run.mjs` and `random.mjs` have their options at their top.

## What a verdict means

| Verdict | What |
|---|---|
| `PASS` | the output is the one of node, and the mode did what it promises |
| `FAIL` | another output, another exit status, a crash or a time limit |
| `NO UNIT` | `ep9c build` gave no unit for a file that the program loads |
| `FALLBACK` | a unit was there and the run compiled the file all the same |
| `NO NATIVE` | the mode promises native code, the program has a hot loop, and no function got native code, or some got it and none of it ran |
| `NOT PROVEN` | the engine prints no counter of native code, so nobody can say if any ran |
| `NOT BUILT` | (a mode) this commit has no flag for it. It is always said; `--must <mode>` makes it a failure |

A unit that falls back in silence gives the right output from the wrong code. So the counters decide, not the output
alone. `known.txt` has the failures that are known (`<mode or *> <program> <verdict> <reason>`; another verdict
is a new failure). A line whose program passes is
said, and with `--strict` (a push in the CI) it is an error, so the list only gets shorter.

## The counters

The gate reads them from stderr of a run with `--load-stats` (and `--tier-report` for the JIT modes):

```text
load-stats: compiles 0                                    files that were compiled from their text
load-stats: unit load <file>                              one line for each unit; another word than load: not used
load-stats: native-functions 9                            functions that got the native code of their unit (when they are hot)
load-stats: native-entered 5                              of these, the ones that the interpreter or the runtime went into; 0: no native code ran
load-stats: native-opt 4                                  of the 9, with optimized code
load-stats: native-loops 2                                loops where a frame that left went on in optimized code
load-stats: native-exits 1                                failed checks of optimized code
```

## The hybrid modes

`hybrid` and `hybrid-t1` run a unit with the JIT beside it (`--hybrid`). There the counter of the unit decides: a run in
which only the JIT made code has not proven the mode. The random test runs each native unit in them too, also with the
forced tiers, where each function that has no optimized code of its unit goes through the JIT.

## The programs

| Group | What | Time |
|---|---|---|
| `typed` | 18 typed programs, each with one kind of hot loop | the best of their own rounds |
| `lies` | types that are not true, from none to every second value | the best of their own rounds |
| `apps` | modules in a cycle, top-level await, generators, classes, exceptions with their stack, strings with `eval` and `new Function`, Proxy, a worker, a program that breaks each guess after its warm-up, queues whose elements go and come at the start inside of the hot loop, TypeScript modules | the process |
| `tools` | hono, tsc 6.0.3 on a small project, prettier on 20 files | the process |

`tools` need `bash scripts/sync-npm-pins.sh`, `bash scripts/sync-http-bench.sh npm` and `bash scripts/sync-rolldown.sh` first.

## Speed

The check runs many programs at the same time and the typed ones with 1 round, so its times are only a look.
`--runs 5 --rounds 5` measures: one process at a time, the modes of a program in turn, on one machine. Only these pairs are read beside each
other: `t0` and `node-jitless`; `t1` and `node-sparkplug`; `t2` and `node-maglev`; the unit modes beside `node`, `t0`
and `t1`. `--extra name='cmd {file} {args}'` adds one more engine.

## The random test

`random.mjs` takes the random programs of `crates/ep9_opt/tests` as modules (`crates/ep9_opt/examples/random_programs.rs`),
and arrays whose store moves in the hot loop over them (`shift`, `unshift`, `splice`: each fifth seed),
and changes the facts of a run at random (`crates/ep9_facts/examples/wrong_facts.rs`). Facts are guesses and a unit is a
copy: no wrong fact, no unit of another program, no changed byte and no older unit may change what a program prints.
Read the line of each kind of run: `0 different` with few optimized functions says little. `ep9c build --opt` leaves out
a function that gains nothing, and that is nearly every function of these small programs. So the units are made with
`--force-opt`, which takes each function of the facts; one kind of run has the units of `--opt`.
