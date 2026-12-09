# Test-file isolation cost (Vitest, Bun, node:vm, ep9): the notes, scripts and raw results

- These are the files behind [R32](../../32-vitest-isolation.md): the 4 research notes (R1 Vitest, R2 Bun and Jest, R3 engines, R4 ep9), the bench scripts they ran, and their raw results. Round of 2026-12-06.
- Marks in the notes: **M** = measured or read now (a command, `file:line` or URL follows), **D** = derived, **G** = a guess.
- Mac runs only: Apple M5 Max, 18 cores, 128 GiB, macOS 27.2, shared with other agents (load average 5 to 47; each note names the load of its runs). Each run was a single process or a small sample project, under 60 s, at most 4 workers.
- The notes are copies. Each edit is inside one line, so each copy keeps the line count and the line numbers of its original (a cite such as `r1-vitest.md:111` names the same line).

## Files

| File | Role | What it holds |
|---|---|---|
| `r1-vitest.md` | R1 | Vitest 5.1.2: the pool and `isolate` source map, the per-file phases, issues and maintainer words, the 100-file sample (forks, threads, vmThreads, vmForks; isolate on and off; happy-dom; `NODE_COMPILE_CACHE`), floor costs, vm pool memory |
| `r2-bun.md` | R2 | Bun 1.4.5: the `bun test` model (default, `--isolate`, `--parallel`), the leak probe, the sample against Vitest 5.1.2 and Jest 30.5.2, the per-VM source cache, the node:vm cache probe; Jest 30.5.2 model |
| `r3-engines.md` | R3 | node 26.14.0 (V8 14.6), bun 1.4.5 (JSC), deno 2.6.1, QuickJS 2026-06-04: context cost, the contextify interceptors, `DONT_CONTEXTIFY`, code sharing across contexts, leaks, ShadowRealm, the isolation ladder |
| `r4-ep9.md` | R4 | ep9 at `ce663683` (VM, loader), `2e4332f8` (node:vm) and `5ec46451` (snapshot format): realm making, the node:vm build, units and the module graph, the snapshot plan, ep9rt against node v26.14.0, the levers |
| `bench/` (top level) | R1 | `gen.mjs` (the sample generator: 20 local TS modules + barrel + 100 test files), `bench.mjs` (1 warm-up + 5 runs per config under `/usr/bin/time -l`), `summarize.mjs`, `phase-reporter.mjs`, `heap-reporter.mjs`, `micro*.mjs`, `child-echo.cjs`; raw `res-*.jsonl`, `*.time.jsonl`, `summary.json`, `phases.jsonl`, `bench-*.log` |
| `bench/r2/` | R2 | `scripts/` (`run-matrix.sh`, `run-extra.sh`, `interleave.py`, `summarize.py`, `vm-cache.cjs`), `v/` (the project config, `gen-r1.mjs`, `src/hot.ts`, one sample file of each variant), `leak/` (the leak probe files), `results/` (hyperfine JSON per variant, `x-*.json`, `x-phases.jsonl`, `interleave-*.json`, `timings/`, `matrix.log`) |
| `bench/engines/` | R3 | `drive.mjs` (5 fresh processes per config) and the scripts `ctx`, `global`, `run`, `iso`, `module`, `leak`, `tierup`, `cfn`, `semantics`, `probe`, `deser.sh`, `qjs/qjs_ctx_bench.c`; `results/` (`raw.jsonl`, `summary.tsv`, and one file per probe) |
| `bench/engines/results/leak-nocc.jsonl` | R32 | New in the synthesis round: the R3 leak probe for `vm.SourceTextModule` with and without `--no-compilation-cache` (5 runs each; [R32 section 4.4](../../32-vitest-isolation.md#44-leaks-and-what-pins-a-context)) |
| `bench/r4/` | R4 | `vmctx.cjs` (one script, many modes, for ep9rt and node), `run.sh`, `summarize.mjs`, `empty.cjs`, `reqvm.cjs`; raw `*.jsonl`, the `*.md` tables and the hyperfine `start.json` |

## Cite forms in the notes

- `B` = the bench root of the round. Its files are in `bench/` here, in the same layout, so `bench/r2/results/x-cache.json` in a note is `bench/r2/results/x-cache.json` here.
- `E` = the local root of the shallow source clones (not in the repo): `E/vitest` (tag v5.1.2, a718e121), `E/bun` (tag bun-v1.4.5, a7733435), `E/jest` (tag v30.5.2, 202dd8a1), `E/node` (tag v26.14.0, 193c052e), `E/webkit` (upstream main f30433b2), `E/quickjs` (e585640f, VERSION 2026-06-04).
- `W` = the root of the ep9 worktrees (not in the repo).
- ep9 cites such as `realm.rs@ce663683:42-58` name a file at a commit of this repo.

## How the copies differ from the originals

| Edit | Files |
|---|---|
| The clone root becomes `E`, the bench root `B`, the worktree root `W` | `r1-vitest.md` lines 6, 111; `r2-bun.md` lines 7-9; `r3-engines.md` lines 15, 16, 18, 19, 501, 523; `r4-ep9.md` lines 129, 279 |
| The path of the node binary becomes "of a version manager" | `r4-ep9.md` line 8 |
| "comment by" and a user name become "a user comment" | `r2-bun.md` line 64 |
| An absolute path in a variable becomes a required environment variable (`V`, `OUT`, `EP9`, `NODE`) | `bench/r2/scripts/run-matrix.sh` lines 5, 6; `run-extra.sh` lines 4, 5; `interleave.py` line 4; `bench/r4/run.sh` lines 6, 7 |
| A trailing space is removed | `bench/r2/scripts/run-matrix.sh` line 27 |
| The 2 binary paths in the hyperfine commands become `ep9rt` and `node` | `bench/r4/start.json` (4 command strings) |

## Not here

- `node_modules/` and the lock files. The versions are in each `package.json` and in the notes: vitest 5.1.2 (Vite 8.4.1), zod 4.6.7, date-fns 4.4.0, semver 7.8.6, yaml 2.9.1, happy-dom 21.0.4, jest 30.5.2, @jest/globals 30.5.2, @swc/jest 0.2.39, @swc/core 1.15.47, lodash 4.17.21.
- The generated sample files. `node gen.mjs <dir>` writes `src/` and `test/` (R1). In `bench/r2/v`, `t-full/` is the same as R1's `test/`, and `t-one/t000.test.ts` is `t-full/t000.test.ts`. For `t-start`, `t-empty`, `t-imp` and `t-hot`, one sample file is here: files `t001` to `t099` differ from `t000` only in the numbers (checked: the files are equal after each digit run is replaced by one mark).
- The QuickJS binary, the ep9rt build log, the Bun docs copies of R2 (`r2-src/`; third-party text: read the live pages that `r2-bun.md` names), and the leak-probe output files.

## Re-run

1. `npm install` in `bench/`, `bench/r2/v` and `bench/engines` (node v26.14.0; bun 1.4.5 and deno 2.6.1 for the R2 and R3 rows).
2. R1: `node gen.mjs .`, then `node bench.mjs <out-base> [config,...]` (the configs are listed at the top of `bench.mjs`; it writes `<out-base>.jsonl` and `<out-base>.time.jsonl`), then `node summarize.mjs res-node res-extra`. The micro scripts run alone: `node micro.mjs`, `node micro-fork.mjs`, `node micro-global.mjs`, `node micro-vm.mjs`.
3. R2: write the variants (see "Not here"), then `V=<r2/v> OUT=<results> scripts/run-matrix.sh t-start t-empty t-imp` and `scripts/run-extra.sh`; `V=<r2/v> python3 -I scripts/interleave.py 5 <out.json> t-full t-hot`.
4. R3: `node drive.mjs <ctx|global|run|module|heap|iso> 5`; the other scripts print one JSON line per run (see the usage line at the top of each).
5. R4: build `ep9rt` from `2e4332f8` (`cargo build --release --locked -p ep9_rt --bin ep9rt` in `crates/ep9_rt`), then `EP9=<ep9rt> NODE=<node> ./run.sh results.jsonl`.
