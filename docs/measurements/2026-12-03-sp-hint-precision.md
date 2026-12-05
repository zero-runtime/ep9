# SP-HintPrecision on HINT-SET (H37 A1h item 5), 2026-12-03: D18 off-ramp not tripped

- What: the SP-HintPrecision report of H37 A1h item 5 (`docs/plan/09-milestones.md:255`; `docs/plan/05-aot.md:179-181`), from the same run as the join gate ([2026-12-03-a1h-join-gate.md](2026-12-03-a1h-join-gate.md)).
- Result (M): no group is VOID (P = 80). **The D18 off-ramp is not tripped**, in the R12 form (the form that A1H-HINTSET-PREREG-2 reads) and in the record form: 1 of 3 real-app groups trips, 2 are needed. D18 stays (b) (D).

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

## The precision lines (M, verbatim from the log)

```text
- precision (product view; 99.205% of the core value nodes, counts): class-receiver, record form 180 / 67045 = 0.268%; class-receiver, R12 form 180 / 44422 = 0.405% (roots with no stats row 0); slot-found 103 = 0.154%; call-target 50472 / 50485 = 99.974% (in the table 46104 = 91.322%); any share 0.212% (any 738, unknown 52, error 3 of 374265 value nodes)
- precision (product view; 97.578% of the core value nodes, counts): class-receiver, record form 21286 / 44182 = 48.178%; class-receiver, R12 form 21185 / 35674 = 59.385% (roots with no stats row 0); slot-found 15876 = 35.933%; call-target 21102 / 21207 = 99.505% (in the table 15525 = 73.207%); any share 1.148% (any 1059, unknown 648, error 528 of 194684 value nodes)
- precision (product view; 98.868% of the core value nodes, counts): class-receiver, record form 889 / 4925 = 18.051%; class-receiver, R12 form 883 / 4130 = 21.380% (roots with no stats row 0); slot-found 513 = 10.416%; call-target 3312 / 3373 = 98.192% (in the table 1430 = 42.395%); any share 3.539% (any 703, unknown 143, error 65 of 25745 value nodes)
```

```text
- D18 off-ramp, R12 form of class-receiver: not tripped: 1 of 3 real-app groups trip (2 needed)
- D18 off-ramp, record form of class-receiver: not tripped: 1 of 3 real-app groups trip (2 needed)
```

## Per group (M: the log and the JSON)

The product view: the roots that join as the engine does (a root with type errors drops). The metrics do not all count the same population (M: `crates/ep9_frontend/examples/hint_set.rs`, the module doc and the JSON):

- Class-receiver (record form) and slot-found: the oxc value-position member nodes of the product-joined roots.
- Call-target: the oxc call and new value nodes of the product-joined roots.
- Class-receiver (R12 form): the ep9-typecheck (tsrs) `--stats` counts `dynamic_access` and `own_class_receiver`, summed over the product-joined roots. Not oxc nodes.
- Product share: the core value nodes of the product-joined roots over the core value nodes of every root with a node count (the gate total of the join-gate report).
- Any share: the tsrs value nodes of the `--stats` JSON of every root with a stats row, the roots with type errors included (1, 7 and 1). It is not a product-view share (A1H-D4-DEFS lists it under the product view; the tool counts all roots; the off-ramp does not read it).

| Group | Product share (P = 80) | class-receiver, R12 form | class-receiver, record form | slot-found (of member nodes) | call-target | call-target in the table | any share, all roots with a stats row (any, unknown, error / tsrs value nodes) |
|---|---|---|---|---|---|---|---|
| ts-compiler | 388275 / 391388 = 99.205% | 180 / 44422 = 0.405% | 180 / 67045 = 0.268% | 103 / 67045 = 0.154% | 50472 / 50485 = 99.974% | 46104 = 91.322% | 0.212% (738, 52, 3 / 374265) |
| vscode-base-editor | 205892 / 211003 = 97.578% | 21185 / 35674 = 59.385% | 21286 / 44182 = 48.178% | 15876 / 44182 = 35.933% | 21102 / 21207 = 99.505% | 15525 = 73.207% | 1.148% (1059, 648, 528 / 194684) |
| hono | 30383 / 30731 = 98.868% | 883 / 4130 = 21.380% | 889 / 4925 = 18.051% | 513 / 4925 = 10.416% | 3312 / 3373 = 98.192% | 1430 = 42.395% | 3.539% (703, 143, 65 / 25745) |

- The slot-found base is the member nodes of the record form (M: JSON `slot_found` / `member_nodes`, for example 103 / 67045 = 0.1536%).
- Roots with no `--stats` row: 0 in each group (M), so no group is VOID by that rule.
- The product-share sides (M: JSON `precision.product_core_value_nodes` over the group `value_nodes`): 388275 / 391388 = 99.2046%, 205892 / 211003 = 97.5778%, 30383 / 30731 = 98.8676%.

## The off-ramp (D: the line of `docs/plan/05-aot.md:179`, read per group)

A group trips when class-receiver < 5% and slot-found < 5%. D18 = (c) when 2 or more of the 3 real-app groups trip.

| Group | class-receiver, R12 form < 5% | slot-found < 5% | Trips |
|---|---|---|---|
| ts-compiler | yes (0.405%) | yes (0.154%) | yes |
| vscode-base-editor | no (59.385%) | no (35.933%) | no |
| hono | no (21.380%) | no (10.416%) | no |

1 of 3 trips, so the off-ramp is not tripped. The record form gives the same count (0.268%, 48.178%, 18.051%).

## Against the expected shares (M: `docs/plan/05-aot.md:181`)

| Group | Expected (R12, R13) | This run |
|---|---|---|
| ts-compiler | class-receiver 0.4% [R12]; slot-found 0.2% in src/compiler [R13] | 0.405%; 0.154% |
| hono | class-receiver 21.2% [R12] | 21.380% |
| vscode | class-receiver 59.2% [R12] | 59.385% |

- D: the R12 form of this run gives the same picture as R12: the TS compiler is below the line, hono and vscode are above it. 05 §5 says the off-ramp fires only if hono or vscode read far lower; they do not.
- G: the precision shares count what the records claim. They do not say that a claim is right; that is the hint soundness corpus (item 8) and K-A4H at A4.
