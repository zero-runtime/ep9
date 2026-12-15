# tools/hint-set

The HINT-SET groups of `expectations/hint-set.txt` and the scripts of H37 A1h items 4, 5 and 6
(`docs/adr/H37-hint-side-table.md`): the join gate, the SP-HintPrecision tables and the
SP-RegionCoverage run. No crate: the root `Cargo.toml` lists this directory in `exclude`.

| Path | What |
|---|---|
| `groups.txt` | The group table: pin, the expected TS flags (S5, read by hand from the config), real-app group (D18 off-ramp) |
| `groups/<id>/tsconfig.json` | The program of the group. `ts-compiler` and `hono` extend the config of the pinned checkout; `vscode-base-editor` lists its files (made by `roots.mjs tsconfig`) |
| `groups/<id>/roots.txt` | The counted files of the group (the R12/R18 roots), paths relative to the checkout, sorted |
| `groups/<id>/types.txt` | The npm type packages of the group, with version and sha512 (`scripts/sync-hint-set.sh` fetches and checks them) |
| `roots.mjs` | Makes `roots.txt` (and the vscode `tsconfig.json`) from the file list of a checkout |
| `fixture/` | A fixture table and group for `scripts/hint-set-run.sh fixture` (an end-to-end test) |
| `region/` | SP-RegionCoverage (item 6): the work-tree script and the steps for the orchestrator run |

The tool is `crates/ep9_frontend/examples/hint_set.rs` (an example binary, so Cargo.lock does
not change); its module doc has the gate and precision definitions. `scripts/hint-set-run.sh`
runs ep9-typecheck on each group (the `.ep9h` table and `--stats`), then the tool:

```text
bash scripts/sync-tsrs.sh && bash scripts/sync-hint-set.sh
bash scripts/hint-set-run.sh --drops-only          # the shakedown: drops and root counts, no share
bash scripts/hint-set-run.sh --min-product-share <percent>   # the counted run
bash scripts/hint-set-run.sh fixture               # the end-to-end test (sync-tsrs.sh only)
```

The output is `target/hint-set/hint-set.md` and `hint-set.json`, also on stdout. A HINT-SET run
first checks that each `roots.txt` (and the vscode `tsconfig.json`) is what `roots.mjs` makes
from the checkout. Before that it refuses to count when a `node_modules` outside the pinned
trees is on a module path (`hint_nm_check` in `scripts/hint-set-lib.sh`): a file in a
`node_modules` of the checkout that git does not track, or a `node_modules` in `third_party`,
in the group dir `tools/hint-set/groups/<id>` or in any dir above them (the path as given and
the physical path). tsrs resolves a bare import from each ancestor `node_modules` before the
typeRoots, and a tsconfig without typeRoots reads `node_modules/@types` in its own dir and every
dir above it, so such a tree could change which roots have type errors with every pin the same. The one allowed tree is
`third_party/hint-types/<id>/node_modules/` (pinned by its stamp).

The source pins are `third_party/hint-typescript.commit`, `hint-vscode.commit` and
`hint-hono.commit`; `scripts/sync-hint-set.sh` syncs them (with `sync_dep`, depth 1) and the type
packages to `third_party/hint-types/<id>/node_modules/` (git-ignored). In hint-typescript it
then makes the build-made `src/compiler/diagnosticInformationMap.generated.ts` with TS's own
`scripts/processDiagnosticMessages.mjs` (node, no package; the Herebyfile task
`generate-diagnostics`) and checks its sha256 against `HINT_TS_GEN_SHA256` in
`scripts/hint-set-lib.sh`; `hint-set-run.sh` checks it again before it counts. Without it
`ts.Diagnostics` has no export (16 TS2724 roots in the a1h-4 shakedown).

## The group file sets

The R12/R18 rules of `docs/research/artifacts/sound-regions/finder/gen_tsconfigs.js` (so the
groups are the corpus that R12, R13 and R18 measured: 77, 381 and 188 roots, as the R18 finder
summaries give):

| Group | Program | Roots |
|---|---|---|
| ts-compiler | `src/compiler/tsconfig.json` of the checkout, with the R12 overrides (typeRoots, no composite, no emit, no declarations); its `**/*` also takes the generated `diagnosticInformationMap.generated.ts` (a program input) | the `isSrcTs` files under `src/compiler/`, no `.generated.ts` |
| vscode-base-editor | the R12/R18 options; files: the roots, then the `.d.ts` files of `src/typings` and `src/vs/base/common` | `walkFiles` of `src/vs/base/common` and `src/vs/editor/common` with `isSrcTs` |
| hono | `tsconfig.build.json` of the checkout, with the R12 overrides | the `isSrcTs` files of `src/**/*.ts` and `src/**/*.mts`, no `.test.ts`, no `.tsx` |

`isSrcTs`: `.ts` or `.mts`, not `.d.ts`, not `.test`, `.spec`, `.bench` or `.tp` files, not
`test.ts`, `tests.ts` or `benchmark.ts`. `walkFiles` skips the directories `node_modules`,
`__tests__`, `test`, `tests`, `dist` and `test-utils`.

To make the files again from a synced checkout:

```text
git -C third_party/hint-typescript ls-files | node tools/hint-set/roots.mjs roots ts-compiler > tools/hint-set/groups/ts-compiler/roots.txt
git -C third_party/hint-vscode ls-files | node tools/hint-set/roots.mjs roots vscode-base-editor > tools/hint-set/groups/vscode-base-editor/roots.txt
git -C third_party/hint-vscode ls-files | node tools/hint-set/roots.mjs tsconfig vscode-base-editor > tools/hint-set/groups/vscode-base-editor/tsconfig.json
git -C third_party/hint-hono ls-files | node tools/hint-set/roots.mjs roots hono > tools/hint-set/groups/hono/roots.txt
```

The typed AWFY group has no source in the repo (`expectations/hint-set.txt`): it stays TBD.
