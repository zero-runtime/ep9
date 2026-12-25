# SP-RegionCoverage on HINT-SET (H37 A1h item 6), 2026-12-25: K-A5v-cov trips

- What: the report of M4 exit 8e (`docs/plan/09-milestones.md:257`; `docs/plan/05-aot.md:383`), made by the steps of [tools/hint-set/region](../../tools/hint-set/region/README.md).
- Result (M, on 2 systems): in 2 of the 3 real-app groups (the TypeScript compiler and hono) less than 15% of the hot time is in finder-v1 regions. **K-A5v-cov trips: no real-app A5v. D17 (d) stays possible for kernels only** (decisions-log row M4-REGION-COV-READ).
- What this means for the plan: stage A5 builds no VERIFIED regions for real applications (`docs/plan/05-aot.md:383`; step 1 of the D17 rule, `docs/plan/11-decisions.md:108`, needs a K-A5v-cov that passed). Step 2, regions for kernels, stays open until the M7 exit.

## The run (M)

| Field | Value |
|---|---|
| Machines | 2 GitHub machines: linux-x64 (AMD EPYC 9V74, run 51723373164) and linux-arm64 (Neoverse-V3, run 51723372961); 5 minutes each |
| Tree | 64a5454d5fe6265aa56e810b055cfd38717806fe and the scripts of this lane (`setup.sh`, `run.sh`, `summary.py`) |
| Commands | `scripts/sync-hint-set.sh` and the tsrs checkout, `bash tools/hint-set/region/setup.sh <work>`, `bash tools/hint-set/region/run.sh <work>` |
| Profiles | node 24.22.1; 3 of each workload in the default mode of V8 and 3 under `--jitless`, in turn; sampling interval 250 us (tsc under `--jitless` 1,000 us) |

## Pins

| Pin | Value |
|---|---|
| tsrs | 745eb10a650b65ea689155e36ba848f9bfba790d (`third_party/tsrs.commit`) |
| ts-compiler | `third_party/hint-typescript.commit` 050880ce59e30b356b686bd3144efe24f875ebc8, 77 roots |
| vscode-base-editor | `third_party/hint-vscode.commit` 01bfb5147e54f6490144e94a3d9f334b8b0a5250, 381 roots |
| hono | `third_party/hint-hono.commit` 5ca49b0720755c585c9a9835f0a479ceea36fb52, 188 roots |
| Bundler | esbuild 0.28.2 from npm, checked by sha512 (`run.sh`) |
| Library files of the tsc run | typescript 6.0.3 from npm, checked by sha512 (`run.sh`) |

The harness is the R18 one (`docs/research/artifacts/sound-regions/`). The pin of tsrs is newer than the one it was written for, so `setup.sh` repairs 3 names in a copy of `region-facts` and opens 8 private items in a copy of `tsrs_checker`. The checkout of tsrs is not changed. The input is `region-facts` and not the output of ep9-typecheck (row A1H-D7-REGION-FACTS).

## Hot time in finder-v1 regions, % (M)

All 3 profiles together (samples in regions over all samples); in brackets the lowest and the highest profile alone. "Lower" is the number that K-A5v-cov reads.

| Group | Workload | System | V8 default | `--jitless` | Lower | Lower with finder v3 |
|---|---|---|---:|---:|---:|---:|
| ts-compiler | tsc on the hono group | linux-x64 | 7.4 (7.3 to 7.6) | 20.8 (20.3 to 21.1) | **7.4** | 7.9 |
| | | linux-arm64 | 7.0 (6.8 to 7.2) | 20.9 (20.5 to 21.4) | **7.0** | 7.5 |
| hono | fetch | linux-x64 | 0.1 (0.1 to 0.1) | 0.2 (0.2 to 0.3) | **0.1** | 0.1 |
| | | linux-arm64 | 0.2 (0.1 to 0.2) | 0.2 (0.2 to 0.2) | **0.2** | 0.2 |
| hono | 3 routers | linux-x64 | 5.7 (5.2 to 6.1) | 2.6 (2.4 to 2.9) | **2.6** | 2.6 |
| | | linux-arm64 | 5.9 (5.8 to 6.0) | 2.3 (2.1 to 2.4) | **2.3** | 2.3 |
| vscode-base-editor | diff engine | linux-x64 | 34.3 (34.2 to 34.4) | 22.5 (22.2 to 22.8) | **22.5** | 23.7 |
| | | linux-arm64 | 28.8 (28.7 to 28.9) | 23.3 (23.1 to 23.4) | **23.3** | 24.5 |

Line: 15%, in 2 of the 3 groups or more. Below it: ts-compiler and hono, on both systems and with finder v3 too. The largest number below the line is 7.9, so the spread of the profiles does not matter.

R18 had tsc 7 to 9%, hono 0.2 to 6% and the diff engine 24 to 43% (`docs/research/18-sound-regions.md`). The new pins do not change the picture.

## What qualifies (M, the same on both systems)

| Group | Files | Functions that qualify | Classes that qualify | Member accesses in a region, % of the dynamic ones |
|---|---:|---:|---:|---:|
| ts-compiler | 78 | 1,619 of 11,091 (14.6%) | 7 of 9 | 0.1 |
| hono | 188 | 261 of 1,181 (22.1%) | 8 of 48 | 0.1 |
| vscode-base-editor | 432 | 1,709 of 7,432 (23.0%) | 336 of 761 | 6.2 |

## Variants of the milestone row

| Variant | State |
|---|---|
| types-off (D18 = c) | not run |
| shipped bundle (RK39) | not run: the workloads are bundles of the sources, made by `run.sh` |
| allocation sites of the `objectAllocator` types of tsc | not run |
| TYPED-KERNELS | not run (no pin) |

The variants would say why the shares are low or how a finder could raise them. K-A5v-cov does not read them.

## The result files (M)

Written by `hot/hotmap.py`; they are not in the repository.

| File | sha256, linux-x64 | sha256, linux-arm64 |
|---|---|---|
| hono-fetch.jitless.json | 3419ecd646e2ad9d20ac83f011bf349d8f1d0308220b40e9cc6dfc04629989f4 | fa27dde1a922e5ad019bff6a16e59638c28ff9ad290da4dd6c252c2c6c14bb60 |
| hono-fetch.v8.json | cbe84a2c6870b977527594252b1fc5dea0f972da243572d7aa020eaf90933bf9 | 03483618367cc28499897f6b3682e67629ea6e9b8e91c1b7faa15741439a18dc |
| hono-routers.jitless.json | b48a66f134c055f4ab3d3668eb43171a646b1ea86da398b64c8251415acf9cef | 735f9332929673c62d8cba206fa2f3beb304078084029322fdfa128502e71176 |
| hono-routers.v8.json | b52b7671b12814f87074f2c40f1744299a81fa3960745ceebd0706f7120f44d5 | b3b50e4b11f61c8ed29622a17108fb28c81fd363dbd7d57378cc4140c7aeb5d9 |
| tsc.jitless.json | 191adff880e8429bf0c4f56fd5af272dcee9507491ce602fef840ea2bd98477f | 8ad2029ad209bc6a89cceb124e901963d24189ae6c9924fbf49360fefd49700d |
| tsc.v8.json | c17aa3e4f54c15fa169858371391d94ba846b4ac0b046f3c380844c51b63a3c0 | e07afd288aa777f6d827de877561d9ed4511a339867c8807f6ee823fa4afaeae |
| vscode-diff.jitless.json | 0849814394f46456ba2c8db1ede0bf9b471e44e76e625bfa0b1c2e20b8db5290 | d5e9b4f8c7366a0eca943bec56255bb79c207122f2a70b04212af6cac49bdfb0 |
| vscode-diff.v8.json | 6575dd9556fea4a767357690f0e27695ecf47a572b3174e377efa2c9021ca0c1 | 0052d7120e318daa8c47a5c573206c1800ddf370c4d291d95377d79f8f88023d |

## Limits

- The table was computed a second time from the sample counts in the JSON files by another agent, with the same result.
- The number is a share of time, not a speed. A machine that is no gate host is good enough for it (`docs/plan/05-aot.md:383` asks for no host).
- hono has 2 workloads and each is far below the line, so it does not matter which one stands for the group.
- A share is in percent of all samples. The garbage collector and the code of node are in the total and count as time outside a region; a built-in function counts for the JavaScript function that called it. In percent of the analysed files alone, tsc has 8.3 in place of 7.4 (linux-x64, V8 default).
