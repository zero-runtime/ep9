# A1h join gate on HINT-SET (H37 A1h item 4), 2026-12-03: PASS

- What: the join gate of H37 A1h item 4 (`docs/plan/09-milestones.md:211`), read once on the 3 pinned real-app HINT-SET groups.
- Result (M): **PASS**. Each group joins 100.000% of its value-position nodes of the 24 R13 core kinds. The line is 99.5% per group.
- The same run gives SP-HintPrecision (item 5): [2026-12-03-sp-hint-precision.md](2026-12-03-sp-hint-precision.md).

## The run (M)

| Field | Value |
|---|---|
| Job | `a1h-5`, the VM queue (one request), on ep9-arm64 (aarch64), lane 1; rc 0; job time 339 s (`== dispatch: rc 0, 339 s on arm64 (lane 1)`); 2026-12-03 13:09-13:15 +0800 (orchestrator log M6-ORCH-2165) |
| Head | branch `m2m16/a1h-4-6` at f69de52dae2ef9a1e2ff1a070a56c41c82606163 (the log: the lane tree is at this HEAD, 0 tracked files differ) |
| Row | counted once under DL A1H-HINTSET-PREREG-2 (on `m2/m16` at 84a5e2b9; not on this branch). Definitions: DL A1H-D4-DEFS. Groups: DL A1H-D3-GROUPS |
| Commands | `bash scripts/sync-oxc.sh`, `sync-regress.sh`, `sync-icu4x.sh`, `sync-tsrs.sh`, `sync-hint-set.sh`, then `bash scripts/hint-set-run.sh --min-product-share 80` (no `--table`, no `--group`). The tool line: `hint_set --work target/hint-set --table tools/hint-set/groups.txt --head f69de52dae2ef9a1e2ff1a070a56c41c82606163 --min-product-share 80` |
| Log | `S/m2/vmq/res/a1h-5.log`, 47,701 B, sha256 34e007be71047903ca5baca8138b4d3703bff063b72e125482ca734d3c4c1895 (scratch, not in the repo) |
| JSON | [`2026-12-03-hint-set.json`](2026-12-03-hint-set.json): the JSON lines at the end of the log, byte for byte (the tool's `hint-set.json`); sha256 7e2a672c4556df74a0a9ac36b203048537d91f5294519ae4372f5a97cc24de03 |

## Pins (M: the log and the files at f69de52d)

| Pin | Value |
|---|---|
| tsrs | 745eb10a650b65ea689155e36ba848f9bfba790d (`third_party/tsrs.commit`; the tool prints the same tsrs for the `.ep9h` header and the `--stats` rows of each group) |
| oxc | 0.158.0 (root `Cargo.toml`); `third_party/oxc` checkout 74e5e665ab8227c3d43abf3ce0e4383830e80c12 |
| Other checkouts of the job | regress aae35dee1596cc9a9caaad2425b088081c09e5d5; icu4x 031d9e89f6a3fd26a14491e090729d46094328fd |
| ts-compiler | `third_party/hint-typescript.commit` 050880ce59e30b356b686bd3144efe24f875ebc8; checkout stamp `050880ce59e30b356b686bd3144efe24f875ebc8 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391`; types stamp `edb5843dc84308d784da4e55b32786602bfcc10a 5db35197d1f4a1097737256467e5175818e16f4c` (@types/node 25.3.3, undici-types 7.18.2; sha512 in `tools/hint-set/groups/ts-compiler/types.txt`); TS flags 0; 77 roots; the build-made input `src/compiler/diagnosticInformationMap.generated.ts` sha256 db31feaecdf5a3187a475787ce5f59e36b6390fd297f6a01111e121a2cce3b86 (`HINT_TS_GEN_SHA256`; a program input, not a root) |
| vscode-base-editor | `third_party/hint-vscode.commit` 01bfb5147e54f6490144e94a3d9f334b8b0a5250; checkout stamp `01bfb5147e54f6490144e94a3d9f334b8b0a5250 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391`; types stamp none (no type packages); TS flags 2; 381 roots |
| hono | `third_party/hint-hono.commit` 5ca49b0720755c585c9a9835f0a479ceea36fb52; checkout stamp `5ca49b0720755c585c9a9835f0a479ceea36fb52 e69de29bb2d1d6434b8b29ae775ad8c2e48c5391`; types stamp `48fce38150597e315decc351b46dc98c4ba9b2cf 942170cbb69b81181dbb8fa8180575ec937d079b` (@types/node 24.13.6, undici-types 7.18.2; sha512 in `tools/hint-set/groups/hono/types.txt`); TS flags 1; 188 roots |

The tool's own head lines (verbatim):

```text
- head f69de52dae2ef9a1e2ff1a070a56c41c82606163, tsrs pin 745eb10a650b65ea689155e36ba848f9bfba790d, oxc 0.158.0
- gate line 99.5% per group (value form, 24 R13 core kinds); --min-product-share 80.000%
```

## The gate lines (M, verbatim from the log)

```text
- **gate: 391388 / 391388 = 100.000% -> PASS** (all-node form 391388 / 437683 = 89.423%)
- **gate: 211003 / 211003 = 100.000% -> PASS** (all-node form 211003 / 233201 = 90.481%)
- **gate: 30731 / 30731 = 100.000% -> PASS** (all-node form 30731 / 45605 = 67.385%)
```

```text
- ts-compiler: PASS
- vscode-base-editor: PASS
- hono: PASS
- pooled (a print, not the gate): 633122 / 633122 = 100.000%
- **join gate: PASS**
- D18 off-ramp, R12 form of class-receiver: not tripped: 1 of 3 real-app groups trip (2 needed)
- D18 off-ramp, record form of class-receiver: not tripped: 1 of 3 real-app groups trip (2 needed)
```

## Per group (M: the log and the JSON)

| Group | Roots | Roots with type errors | Records (`--stats`) | Merged, panics | Table code files (not roots) | `.d.ts` files | Measure drops | Product drops | Gate (value form) | All-node form |
|---|---:|---:|---:|---|---:|---:|---|---|---|---|
| ts-compiler | 77 | 1 | 391389 | 0, 0 | 78 (1) | 122 | no-node 1 | type-errors 1, no-node 1 | 391388 / 391388 = 100.000% | 391388 / 437683 = 89.423% |
| vscode-base-editor | 381 | 7 | 211003 | 0, 0 | 432 (51) | 12 | none | type-errors 7 | 211003 / 211003 = 100.000% | 211003 / 233201 = 90.481% |
| hono | 188 | 1 | 30734 | 0, 0 | 188 (0) | 109 | no-node 3 | type-errors 1, no-node 3 | 30731 / 30731 = 100.000% | 30731 / 45605 = 67.385% |

- Every root has a node count; no root is joined again with an empty table; no whole-input drop (M: JSON `no_node_count` and `rejoined_empty` are empty; `read` is `ok`).
- The table code files that are not roots are imports of the roots (vscode: 51, for example `src/vs/nls.ts`; ts-compiler: the generated diagnostics file). They are not counted (M: JSON `table_code_files_not_roots`).
- The type errors (M: the ep9-typecheck lines of the log): ts-compiler 1 file, `sys.ts` TS2307 (`source-map-support`); vscode 8 files, 7 of them roots (TS2304, TS2307, TS7006, TS7017: `@vscode/tree-sitter-wasm`, `@vscode/diff`, `monaco` and `TrustedTypePolicy` are not in the program; the 8th file, `src/vs/amdX.ts`, is an import, not a root); hono 1 file, `helper/css/index.ts` TS7031. The gate reads their records (a key measure, A1H-D4-DEFS); the product view drops them.

## Per core kind (M, verbatim from the log)

### ts-compiler

| kind | value nodes | value joined | share | all nodes | all joined |
|---|---:|---:|---:|---:|---:|
| IdentifierReference | 189673 | 189673 | 100.000% | 226323 | 189673 |
| StaticMemberExpression | 65772 | 65772 | 100.000% | 65772 | 65772 |
| ComputedMemberExpression | 1719 | 1719 | 100.000% | 1719 | 1719 |
| PrivateFieldExpression | 0 | 0 | - | 0 | 0 |
| CallExpression | 50379 | 50379 | 100.000% | 50379 | 50379 |
| NewExpression | 557 | 557 | 100.000% | 557 | 557 |
| BinaryExpression | 17470 | 17470 | 100.000% | 17470 | 17470 |
| LogicalExpression | 12487 | 12487 | 100.000% | 12487 | 12487 |
| AssignmentExpression | 8450 | 8450 | 100.000% | 8450 | 8450 |
| UnaryExpression | 7192 | 7192 | 100.000% | 7194 | 7192 |
| UpdateExpression | 680 | 680 | 100.000% | 680 | 680 |
| ThisExpression | 275 | 275 | 100.000% | 275 | 275 |
| ConditionalExpression | 4506 | 4506 | 100.000% | 4506 | 4506 |
| ArrayExpression | 1964 | 1964 | 100.000% | 1964 | 1964 |
| ObjectExpression | 1243 | 1243 | 100.000% | 1243 | 1243 |
| NumericLiteral | 10416 | 10416 | 100.000% | 10429 | 10416 |
| StringLiteral | 5740 | 5740 | 100.000% | 6228 | 5740 |
| TemplateLiteral | 392 | 392 | 100.000% | 392 | 392 |
| ArrowFunctionExpression | 2107 | 2107 | 100.000% | 2107 | 2107 |
| Function | 265 | 265 | 100.000% | 9407 | 265 |
| AwaitExpression | 0 | 0 | - | 0 | 0 |
| TSAsExpression | 4101 | 4101 | 100.000% | 4101 | 4101 |
| TSNonNullExpression | 1123 | 1123 | 100.000% | 1123 | 1123 |
| ParenthesizedExpression | 4877 | 4877 | 100.000% | 4877 | 4877 |

### vscode-base-editor

| kind | value nodes | value joined | share | all nodes | all joined |
|---|---:|---:|---:|---:|---:|
| IdentifierReference | 71890 | 71890 | 100.000% | 87068 | 71890 |
| StaticMemberExpression | 42698 | 42698 | 100.000% | 42698 | 42698 |
| ComputedMemberExpression | 2881 | 2881 | 100.000% | 2881 | 2881 |
| PrivateFieldExpression | 0 | 0 | - | 0 | 0 |
| CallExpression | 18496 | 18496 | 100.000% | 18496 | 18496 |
| NewExpression | 3238 | 3238 | 100.000% | 3238 | 3238 |
| BinaryExpression | 13415 | 13415 | 100.000% | 13415 | 13415 |
| LogicalExpression | 3378 | 3378 | 100.000% | 3378 | 3378 |
| AssignmentExpression | 7185 | 7185 | 100.000% | 7185 | 7185 |
| UnaryExpression | 2638 | 2638 | 100.000% | 2644 | 2638 |
| UpdateExpression | 1398 | 1398 | 100.000% | 1398 | 1398 |
| ThisExpression | 12511 | 12511 | 100.000% | 12511 | 12511 |
| ConditionalExpression | 910 | 910 | 100.000% | 910 | 910 |
| ArrayExpression | 1762 | 1762 | 100.000% | 1762 | 1762 |
| ObjectExpression | 1703 | 1703 | 100.000% | 1703 | 1703 |
| NumericLiteral | 12676 | 12676 | 100.000% | 12687 | 12676 |
| StringLiteral | 9855 | 9855 | 100.000% | 10604 | 9855 |
| TemplateLiteral | 425 | 425 | 100.000% | 425 | 425 |
| ArrowFunctionExpression | 1337 | 1337 | 100.000% | 1337 | 1337 |
| Function | 38 | 38 | 100.000% | 6292 | 38 |
| AwaitExpression | 80 | 80 | 100.000% | 80 | 80 |
| TSAsExpression | 438 | 438 | 100.000% | 438 | 438 |
| TSNonNullExpression | 319 | 319 | 100.000% | 319 | 319 |
| ParenthesizedExpression | 1732 | 1732 | 100.000% | 1732 | 1732 |

### hono

| kind | value nodes | value joined | share | all nodes | all joined |
|---|---:|---:|---:|---:|---:|
| IdentifierReference | 11474 | 11474 | 100.000% | 25142 | 11474 |
| StaticMemberExpression | 3956 | 3956 | 100.000% | 3956 | 3956 |
| ComputedMemberExpression | 797 | 797 | 100.000% | 797 | 797 |
| PrivateFieldExpression | 225 | 225 | 100.000% | 225 | 225 |
| CallExpression | 3061 | 3061 | 100.000% | 3061 | 3061 |
| NewExpression | 350 | 350 | 100.000% | 350 | 350 |
| BinaryExpression | 1344 | 1344 | 100.000% | 1344 | 1344 |
| LogicalExpression | 669 | 669 | 100.000% | 669 | 669 |
| AssignmentExpression | 849 | 849 | 100.000% | 849 | 849 |
| UnaryExpression | 672 | 672 | 100.000% | 673 | 672 |
| UpdateExpression | 106 | 106 | 100.000% | 106 | 106 |
| ThisExpression | 351 | 351 | 100.000% | 351 | 351 |
| ConditionalExpression | 314 | 314 | 100.000% | 314 | 314 |
| ArrayExpression | 446 | 446 | 100.000% | 446 | 446 |
| ObjectExpression | 422 | 422 | 100.000% | 422 | 422 |
| NumericLiteral | 1074 | 1074 | 100.000% | 1165 | 1074 |
| StringLiteral | 2265 | 2265 | 100.000% | 3149 | 2265 |
| TemplateLiteral | 184 | 184 | 100.000% | 184 | 184 |
| ArrowFunctionExpression | 941 | 941 | 100.000% | 941 | 941 |
| Function | 37 | 37 | 100.000% | 267 | 37 |
| AwaitExpression | 244 | 244 | 100.000% | 244 | 244 |
| TSAsExpression | 494 | 494 | 100.000% | 494 | 494 |
| TSNonNullExpression | 20 | 20 | 100.000% | 20 | 20 |
| ParenthesizedExpression | 436 | 436 | 100.000% | 436 | 436 |

## Reading

- D: each pinned group is at or above 99.5%, so the gate is PASS (A1H-D4-DEFS, A1H-HINTSET-PREREG-2). H37 "Reopens if" (the gate below 99.5%) does not apply.
- D: the value form reads 100.000% because ep9-typecheck writes one record for each core node at a value position, also with no hint (A1H-D5-RECORDS). So the gate shows that every oxc value-position key of the core kinds has a record with the same key: the oxc span and kind (S1), the text hash (S2) and the TS parse of the join (A1H-D1-TS-JOIN). It is coverage of the oxc keys, not equality of the 2 key sets: the producer also wrote records that match no AST node and drop as no-node (M: JSON `measure_drops.reasons`: ts-compiler no-node 1, hono no-node 3, vscode-base-editor none; the table above). It does not show that a hint is right (item 8, the hint soundness corpus).
- D: the all-node form is lower (89.423%, 90.481%, 67.385%). It also counts nodes at type positions, binding names and function declarations, which have no record by A1H-D5-RECORDS (for example IdentifierReference: hono 25142 nodes, 11474 at a value position).
- M: the R13 prototype joined 99.938% of 408,446 core nodes of TS src/compiler (H37 item 4 cell). This run counts the value form (A1H-D4-DEFS), so the 2 numbers have different bases.
- G: one run on one host (ep9-arm64). The `.ep9h` tables are made in the same job (A1H-D2-EP9H-INPUT). awfy-typed is not in HINT-SET yet (no source; A1H-D3-GROUPS).
