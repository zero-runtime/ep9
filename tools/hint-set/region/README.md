# tools/hint-set/region

SP-RegionCoverage (H37 A1h item 6; `docs/plan/09-milestones.md` SP-RegionCoverage;
`docs/plan/05-aot.md` K-A5v-cov). It runs the R18 sound-regions harness
(`docs/research/artifacts/sound-regions/`) again on the pinned HINT-SET groups.

The orchestrator runs it on an Azure VM: it needs node 24.22 CPU profiles, a bundler and python,
which the VM queue form does not allow. `setup.sh` makes the work tree; the steps after it are
in the order below. Nothing here is a gate of CI.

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
| 2 | Work tree | `bash tools/hint-set/region/setup.sh <work>` | a copy of the artifact with the paths set; `finder/projects/<repo>/roots.txt` from the group roots; `repos/` links |
| 3 | Facts | `cargo +<tsrs channel> build --release --manifest-path <work>/sr/region-facts/Cargo.toml`, then per group `region_facts tools/hint-set/groups/<id>/tsconfig.json <work>/sr/finder/out/<repo>.jsonl` | `finder/out/<repo>.jsonl` |
| 4 | Finder | `python3 -I <work>/sr/finder/analyze.py typescript vscode hono` and `python3 -I <work>/sr/hot/analyze_all.py typescript vscode hono` | `finder/out/*.summary.json`, `finder/regions.json`, `hot/allfuncs/` |
| 5 | Bundles | each driver of `<work>/sr/hot/drivers/{hono,vscode}` and the tsc run: one ES module with a linked source map (the R18 bundle command was not saved; esbuild `--bundle --format=esm --platform=node --sourcemap`) | `hot/bundles/` |
| 6 | Profiles | `node --cpu-prof` and `node --jitless --cpu-prof` (node 24.22) per bundle | `hot/prof/...` as `hot/runall.sh` reads them |
| 7 | Hot map | `zsh <work>/sr/hot/runall.sh` (the tsc, hono and vscode lines) | `hot/res/*.json` |
| 8 | Report | per group, the lower of the two shares; the K-A5v-cov line | `docs/measurements/<date>-sp-region-coverage.md` with the run id and the pins |

`setup.sh` maps the groups to the R18 repo names: `ts-compiler` -> `typescript`,
`vscode-base-editor` -> `vscode`, `hono` -> `hono`.

The harness was written for tsrs `f527e984` (its README); the pin is newer. The known API changes
that ep9-typecheck met on the pin: `Kind::FirstTypeNode` is `Kind::FIRST_TYPE_NODE` (and the other
range names), `Signature::declaration.get()` is `declaration()`, and `Type::target()` panics on a
type that is not an object or a type parameter. Fix them in the copy, not in the artifact.
