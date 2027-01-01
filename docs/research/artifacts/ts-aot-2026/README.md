# Ahead-of-time compilers, end of 2026: tables and our programs

- These are the files behind [R44](../../44-ts-aot-2026.md). Measured on 2026-12-31 (UTC).
- **Every number here is provisional (no gate host).** The machines were rented and shared with other jobs.
- All programs here are our own. Code of other projects is not here; R44 section 10 has the links.
- Factor = time of node divided by time of the other program. Above 1 = faster than node.
- x64 = Linux, AMD EPYC 9V45 (Zen 5). arm64 = Linux, Azure Cobalt 100 (Neoverse N2).

## Data

### Our typed programs (x64, 5 runs with 5 rounds each, best round)

| File | Holds |
|---|---|
| `data/own-typed-programs-x64.tsv` | 26 programs of `programs/` and their parts, factor to node 24.22.1: C, scriptc 0.6.1, Perry, `node --jitless`, ep9 T0 and T1. 2 runs for `jitless`, `perry` and T0; 3 for T1 and `perry-fast` |
| `data/own-typed-programs-2-x64.tsv` | 27 programs with ferrits 0.1.0, TypeScriptCompiler pre-alpha 175 (`tslang`), Porffor alpha 32, Static Hermes (`sh-t` typed, `sh-u` untyped) and Vein (77fc6fd2): best round and first round |
| `data/own-typed-programs-3-x64.tsv` | the 18 programs with Bun 1.5.0 (JIT and AOT), tsn 0.9.0, node 26.15.1, C and scriptc in one job |

- `node-declare` = node with no class field lines. `-native`, `-nat` = AVX-512. `c-novec` = C with no vector code.
- `scriptc-best` = `--optimization=speed --target-cpu=native --exceptions=rare`. `perry-nightly` = 0.5.1663 of 2026-12-29, `perry` = 0.5.1665. `perry-fast` breaks the number rules of JS.
- `ferrits-f64` = all numbers as doubles. `tslang-raw` = without the `: number` that we added.
- "work gone" = the time is near 0. "other result" = the output is not node's. "none" = no such build.

### The other tables

| File | Holds |
|---|---|
| `data/own-narrow-cases-x64.tsv` | the cases near 100x and their fair forms, in ms, best round. Jobs: A 7 runs; B, C, D, E 5 runs (tsn 3). Compare inside one job |
| `data/own-check-price.tsv` | the price of checks: 9 kernels in C with the data form of ep9 (`programs/checks/`), in ms, median of 7 processes, x64 and arm64 |
| `data/own-nshs-speed.tsv` | nshs at 56ecd42d beside node 24, C, ep9 T0 and T1: its own 15 programs and our 18, both systems. The means were counted again by a second reader |
| `data/own-nshs-checks-and-passes-arm64.tsv` | nshs at 56ecd42d, cycles against the normal build (`base`). `g..` = checks added that never fail: `g1` class, `g3` class and number, `g4` array, `g8` arguments, `g15` all. `off-..` = one pass turned off. `base2` = noise. Not checked by a second reader |
| `data/own-tools-x64.tsv` | tsc with and without types, tsc in tsn, tsc on one line, prettier and terser as commands and as loops |
| `data/own-tsc-effect-x64.tsv` | TypeScript 6.0.3 checks the project Effect; median of 3 runs (ep9: 1). `go` = TypeScript 7.1.2, `go-1` = on one thread. `n26-semi128` = a young space of 128 MB |
| `data/own-js-compiled-x64.tsv` | the 22 programs of the js-compiled repository, whole process, median of 5 runs (ep9: 2), in seconds; the last 2 rows are mean factors to node 26.15.1 |
| `data/own-js-compiled-warm-x64.tsv` | 20 of these programs as warm loops: 10 rounds in one process, the median of the last 5, median of 3 runs, in ms; the last row is the mean factor to node 26.15.1 |
| `data/own-octane-warm-x64.tsv` | 6 Octane files, 10 rounds in one process, the median of the last 5, median of 3 runs, in ms. `deltablue-fn` = without the write to `Object.prototype` |
| `data/own-wrong-types-x64.tsv` | `wrong-types/lie-cost.ts` and `lie-true.ts`, one round = 100 sums over 200,000 objects, in ms |
| `data/published-js-compiled-1228-x64.tsv` | medians in ms, copied from the raw file of <https://jlucaso1.github.io/js-compiled/REPORT.md>, run of 2026-12-28: not our measurement |

**ep9 rows.** They show T0 and T1 against node with all its tiers. That is not a tracked pair: T0 belongs to `node --jitless`, T1 to Sparkplug.

## Programs

| Path | Holds |
|---|---|
| `programs/ts/` | 19 programs, and variants that a compiler can not fold (`loopsum-dep`, `loopsum2`, `fib2`, `closures-pick`, `closures-pick2` and others) |
| | the narrow cases: `popcount-loop`, `bigint64`, `throws`, `throws-read`, `throwsdeep`, `genchain`, `gentree`, `awaitchain`, `loopsum-or0`, `u8sum-or0` |
| | their fair forms: `popswar` (bit count with the usual formula), `bigint64w` (`asUintN` round each operation), `throws0` (no stack text), `polymorph4` (4 classes), `polymorph30k` (30,000 objects) |
| `programs/bigfn.mjs` | writes `bigfn`: one function with 433 KB of bytecode and hot loops in it. Run it before `build.sh` |
| `programs/c/` | the same in C, as a reference, not as a limit. `popcount` uses the place of each bit; `popcount-loop` only counts |
| `programs/checks/` | the C forms with the checks of ep9. Each file says what its forms 1 to 8 are. `run.mjs` runs them |
| `programs/build.sh` | builds the C programs and the JS files (needs clang, and node 24 or later) |
| `programs/run.mjs` | runs the engines in turn, compares their results with the first engine, and writes the table |
| `wrong-types/lie-cost.ts` | the speed when declared types are wrong. Argument: 0 none, 1 the last value, 2 one of 100, 3 every second |
| `wrong-types/lie-true.ts` | the same loop, all types are true |
| `wrong-types/lie-sem.ts` | 26 lines with wrong types; each line must print what node prints |

```sh
cd programs && node bigfn.mjs && sh build.sh
node run.mjs --engine 'node=node {js}' --engine 'node-declare=node {js-declare}' --engine 'c=bin/c/{name}'
node run.mjs --programs popcount-loop,popswar,bigint64,bigint64w,throws,throws0 --engine 'node=node {js}' --engine 'c=bin/c/{name}'
node checks/run.mjs 7 checks.json "$(command -v node)"
```
