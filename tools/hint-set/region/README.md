# tools/hint-set/region

SP-RegionCoverage (H37 A1h item 6; `docs/plan/09-milestones.md` SP-RegionCoverage;
`docs/plan/05-aot.md` K-A5v-cov). It runs the R18 sound-regions harness
(`docs/research/artifacts/sound-regions/`) again on the pinned HINT-SET groups.

It runs on any Linux machine with node 24.22.1, python3 and cargo (a GitHub machine takes about 5
minutes). `setup.sh` makes the work tree, `run.sh` runs steps 3 to 7, and `summary.py` prints the
tables of the report. The steps are in the order below. Nothing here is a gate of CI.

## What it measures

- Per real-app group (TS compiler, vscode, hono): the hot-time share in finder-v1 regions, the
  lower of a V8-default and a `node --jitless` profile; the in-region member-access share.
- Variants that the report names: types-off (D18 = c), the shipped bundle (RK39), and the
  allocation sites of the tsc `objectAllocator` types. TYPED-KERNELS: not run (no pin).
- **K-A5v-cov:** hot-time share < 15% on at least 2 of the 3 real-app groups -> no real-app A5v
  (D17 (d) stays possible for kernels only). R18 measured tsc 7-9%, hono 0.2-6% and vscode-diff
  24-39% (`docs/research/18-sound-regions.md` K-A5v-cov row), so the line is likely to trip.

## Deviation (DL A1H-D7-REGION-FACTS)

The milestone row says "on ep9-typecheck output". The `.ep9h` schema v0 has no region facts, so
this run uses `region-facts` (the R18 tool on the tsrs public API) with the same group programs
(`tools/hint-set/groups/<id>/tsconfig.json`) at the repo tsrs pin.

## Steps

| # | Step | Command (from the repo root) | Output in `<work>/sr` |
|---|---|---|---|
| 1 | Sync | `bash scripts/sync-tsrs.sh && bash scripts/sync-hint-set.sh` | the 3 checkouts and their type packages |
| 2 | Work tree | `bash tools/hint-set/region/setup.sh <work>` | a copy of the artifact with the paths set and the repairs for the tsrs pin; `finder/projects/<repo>/roots.txt` from the group roots; `repos/` links; `<work>/tsrs`, a copy of tsrs with 8 items opened |
| 3 | Facts | `bash tools/hint-set/region/run.sh <work>` runs steps 3 to 7. `region-facts` (built with the toolchain of tsrs) on each `tools/hint-set/groups/<id>/tsconfig.json` | `finder/out/<repo>.jsonl` |
| 4 | Finder | `finder/analyze.py` and `hot/analyze_all.py` on typescript, vscode and hono | `finder/out/*.summary.json`, `finder/regions.json`, `hot/allfuncs/` |
| 5 | Bundles | esbuild 0.28.2 (`--bundle --platform=node --sourcemap`): each driver of `hot/drivers/{hono,vscode}` as an ES module, and `src/tsc/tsc.ts` of the TypeScript checkout as a CommonJS file | `hot/bundles/` |
| 6 | Profiles | `node --cpu-prof` and `node --jitless --cpu-prof` in turn, 3 rounds of each bundle; the tsc run type-checks the hono group | `hot/prof/{v8,jitless}/<workload>.<round>.cpuprofile` |
| 7 | Hot map | `hot/hotmap.py` on the 3 rounds together, and on each round alone (the spread) | `hot/res/<workload>.<mode>.json`, `hot/res/rounds/` |
| 8 | Report | per group, the lower of the two shares; the K-A5v-cov line. `summary.py <work>/sr` prints the tables and the sha256 of each JSON | `docs/measurements/<date>-sp-region-coverage.md` with the run id and the pins |

`setup.sh` maps the groups to the R18 repo names: `ts-compiler` -> `typescript`,
`vscode-base-editor` -> `vscode`, `hono` -> `hono`.

The harness was written for tsrs `f527e984` (its README); the pin is newer. `setup.sh` holds the
repairs, in copies only: `Kind::FirstTypeNode` and `LastTypeNode` are `FIRST_TYPE_NODE` and
`LAST_TYPE_NODE` now, `Signature::declaration.get()` is `declaration()`, and 7 functions and 1 field
of `tsrs_checker` are private to their crate. Each repair knows how many places it changes. If the
pin moves and a count is another one, `setup.sh` stops and names the place.
