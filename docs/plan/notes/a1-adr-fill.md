# A1-D: ADR fill and amend list

Status: a plan note, the input of the A1 ADR PRs of lane L6 (no ADR file changes with this note). DL row A1-D.

For the design in a1-design.md (this dir). Marks: M = read now, D = derived, G = guess. Repo = the line head b4224644.
Status words (M: docs/adr/README.md:28-33): H35 = Accepted (container core freezes at the A3 gate). H02 = Frozen (ABI core). H27 = Frozen. H13 = Frozen (rules, root slots); its part "snapshot build" freezes at M4 exit. H40 = Draft.

"Accept step" below means a move Draft -> Accepted. **No item here needs one.** Each item on an Accepted or Frozen ADR needs: a Change-log line with its kind, the review record (README 3.1 rows 1-4) and the orchestrator's approval; a fill on a Frozen part also needs gate output (README 3.2, :64); a rewrite on an Accepted ADR also needs data (README 3.2, :65).
Round 2 (2026-12-08): fixes F3, F5, F6, F7 of `S/m2/m16/fwd/w8/a1d/check.md` (fix log: `S/m2/m16/fwd/w8/a1d/fix-log.md`).
Round 3 (2026-12-08): fixes N4 (item 2: lands with PR-C; the data in 2 halves) and N6 (item 1: when the writer warns) of `S/m2/m16/fwd/w8/a1d/check2.md`.

## G8 count (M: README section 3.3, :80; docs/decisions-log.md rows M12-PRE-G8, M12-PLAN-D5)

G8 counts the Change-log lines of kind rewrite on a Frozen part. The cap rule counts a fill whose kind a reviewer can dispute as +1 (the high reading).

| Rows | ADR state | Kind | G8 low / high |
|---|---|---|---|
| Items 1, 3, 7, 8 (H35) | Accepted; "container core" freezes at the A3 gate | fill, question, clarify, fill | 0 / 0 |
| Item 2 (H35) | Accepted, before the freeze | rewrite = pre-freeze churn (the milestone report lists it) | 0 / 0 |
| Item 4 (H02-Q4) | Frozen (ABI core) | fill | 0 / +1 |
| Item 5 (H27-Q1) | Frozen | fill | 0 / +1 |
| Item 6 (H27-Q4) | Frozen | fill; the answer is not the proposed default, so a dispute is likely | 0 / +1 |
| **Sum** | | | **0 / +3** |

The cycle's G8 row lists the 3 fills at the high reading. The value 8 of round 1 was wrong: it counted rows, not rewrites of a Frozen part.

## Summary

| # | ADR | Section | Kind | Lands with | Needs an Accept step | Extra need |
|---|---|---|---|---|---|---|
| 1 | H35 | new S7 "Code cache entry (A1)" | fill | PR-A | no | review record |
| 2 | H35 | S5 Rules, the warning and `--unit-strict` line (a unit with no text section) | rewrite (pre-freeze) | PR-C (the API half of its test is in PR-A) | no | review record + data (Accepted column, README:65); not in G8 |
| 3 | H35 | Open questions, new H35-Q11 (many modules in one unit) | question now; fill at step S8 | PR-A (question) | no | decided before the A3 freeze |
| 4 | H02 | H02-Q4 | fill | the G13 read row | no | gate output: the G13 report (Frozen part) |
| 5 | H27 | H27-Q1 | fill | PR-B | no | gate output: the feature-matrix job |
| 6 | H27 | H27-Q4 | fill (the answer is "join", not the proposed "move") | PR-B | no | gate output: the feature-matrix job (12 cells) |
| 7 | H35 | S5 Rules, the ShapeId line | clarify | PR-A | no | review record |
| 8 | H35 | S4, new line under the flow (sections must agree) | fill | PR-A | no | review record |
| 9 | H13 | "snapshot build" part | none from A1 | C1-b | no | 2 questions for C1-b (below) |
| 10 | H04 | lazy compile and A1 files | none from A1 | C3-b | no | 1 question for C3-b (below) |
| 11 | H40 (Draft) | hook list | none from A1 | step S6 | no (H40 is not Accepted yet; its Accept is the RT lane's, row RT-CALLS) | 1 question for lane L5 (below) |
| 12 | plan 07 section 3 | key table, commands | plan clarify (no ADR) | PR-A | no | plan owner |

## Item 1. H35, new section S7 "Code cache entry (A1)"

Question it answers: S4 says "code cache entry: steps 1-3 only" (H35:63) and names no form, no key and no place for the key. 07:72-79 lists 4 key fields and no compile kind.

New text:

> **S7. Code cache entry (A1).** A cache entry is not a container. It is a 64-byte envelope and one CompiledUnit (H2) with no source section: the source is the file that the entry was made from.
>
> ```text
>    0 magic "\x89EP9CC\r\n"    8 version u32 (1)    12 header_size u32 (64)
>   16 key [32]                 48 unit_len u64      56 reserved [8] = 0
>   64 CompiledUnit bytes; its header build id is the writer's `ENGINE_BUILD_ID`
> ```
>
> The key is SHA-256 of the key text: the lines `ep9-code-cache-key 1`, `build <32 hex>`, `abi <decimal>`, `kind <script | completion | module | commonjs>`, `flags <8 hex>` (the requested unit flags, bits 0-15), `len <decimal>` and `text <64 hex>` (SHA-256 of the exact text that the front end gets), each ended by one line feed. The key holds no path, no time stamp, no snapshot id, no CPU feature, no native contract version and no run-time flag. A unit's `source_hash` is never a key: for eval text it is the hash of the parse text, which maps each lone surrogate to U+FFFD.
>
> Only a file text is stored. A text of `eval`, of the Function family, of a run-time script API or of `-e` never reaches a disk cache, so the host check for string compiles runs on every such compile.
>
> Checks on a hit, in order: the envelope (length, magic, version, header size, reserved bytes, `unit_len`); the envelope key equals the asked key; S4 steps 1-3 on the CompiledUnit (magic and bytecode ABI, the build id, the content hash); the unit flags fit the key; the unit has no source section; `source_len` and `source_hash` equal the text; then the verifier. A failed check drops the entry: the engine compiles the source file and writes a new entry. No outcome is an error exit.
>
> A hit gives a unit that is equal to the unit that a compile of the same input gives (the build id field apart), with the same content hash.
>
> The cache is on only when the build id text names a commit, the tree was clean at build time and the id is not an `EP9_BUILD_ID` override. The build id names no tree state, and one override can name two sources. The binary that opens the cache passes the tree state (its freshness line); `ep9_unit` compares the commit with its id text. A unit is not behind this rule: its writer warns when the tree is dirty or the id names no source (no commit and no override).

Check cell: `crates/ep9_unit/tests/cache.rs`, `tests/invalidation.rs` (`hit_equals_compile_on_the_corpus`, the `inv_` tests of the cache rows), goldens `cache-key.txt` and `cache-entry-v1.hex`; the tree-state rule: `inv_e4_dirty_build_off`, `inv_e10_override_build_off`.

## Item 2. H35, S5 Rules: a unit with no text section (rewrite, pre-freeze)

Kind: **rewrite**. The S5 row says "Every outcome other than a full load ... prints one warning line per unit" and "`--unit-strict` turns SOURCE and BYTECODE into LOAD ERROR" (H35:90, M). The new line takes one case out of both halves of that row. A Rules row that changes is a rewrite, and a kind that a reviewer disputes is a rewrite (README section 3.3, :76, :79). H35 is Accepted and freezes at the A3 gate, so this is pre-freeze churn: G8 does not count it; the milestone report lists it. Approval: orchestrator + review record + data (README:65).

Question it answers: for a unit that holds bytecode and source only, is a step-4 difference (H35:67-68) a fallback? S5 prints a warning for "every outcome other than a full load", and `--unit-strict` turns BYTECODE into a load error (H35:90). Such a unit has no native part to drop.

New text (one line after the `--unit-strict` line of S5):

> - A unit with no `text` section has no native part. For it a step-4 difference drops nothing: every section is used, the reason is counted as `native-n/a`, no warning line is printed, and `--unit-strict` does not make it an error. `check` still returns BYTECODE for it; the rule is in the caller that opens a bytecode unit. Steps 1-3 are as for every unit.

Lands with PR-C, not PR-A (D). The line is about a printed warning and `--unit-strict`. Both arrive with PR-C (a1-design.md section 9, step S3), and `ep9_unit` has no `ep9_builtins`, so it has no printed output to compare (M: crates/ep9_unit/Cargo.toml:11-16). In PR-A `bunit::open` only names the outcome. Before PR-C no binary loads a unit to run it (`ep9c inspect` only prints the verdict), so the current S5 row holds until the line lands (D).

Check cell: row E3, test `inv_e3_native_fields`, in 2 halves. PR-A, `crates/ep9_unit/tests/bunit.rs`: each step-4 field changed and rehashed; `bunit::open` gives `native-n/a` and a unit equal to the compiled one; `check` still gives BYTECODE. PR-C, `crates/ep9_cli/tests/a1.rs`: the same units through `ep9 --unit` and `--unit-strict`. The ep9_cli test lays the units out with the `ep9_unit` test encoder (included by `#[path]`), so the `aot` writer stays out of the ep9 graph (dep-guards check 10).

Data for the rewrite (attached to the ADR PR; all of it exists when PR-C is green): (1) the ep9_cli half of `inv_e3_native_fields` on the 4 CI targets: for each step-4 field, the count `native-n/a` in `--load-stats`, 0 warning lines, exit 0 under `--unit-strict`, output equal to the source run; (2) the ep9_unit half (in CI since PR-A): `native-n/a` for each field, and the existing `check` tests and goldens with every result unchanged (`check` still returns BYTECODE); (3) one control in the ep9_cli test: the same field change on a unit with a `text` section still warns and is an error under `--unit-strict` (the BYTECODE path never runs that section).

If the orchestrator does not approve the rewrite, the fallback needs no ADR change: a bytecode unit on a host with another root-shape hash or CPU warns once and fails `--unit-strict`, and `ep9c` must be given the snapshot to write a matching header. The G13 form then holds only without a snapshot (D).

## Item 3. H35, new open question H35-Q11

New row in "Open questions":

> | H35-Q11 | One container holds one CompiledUnit (section kind 4 at most once). How does one `.ep9u` hold an app of many modules? | A1 stage 3 (`ep9c build --bytecode <dir>`); must be filled before the A3 freeze of "container core" | The entry module is in `bytecode` and `source`. The other modules are in one extension section, kind 0x100 `modules`, without the "native code needs it" bit: a table sorted by path of (path below the app root, source flags, SHA-256 of the source, the range of its CompiledUnit, the range of its source), then the bytes. The kind is in the content hash and needs no container bump; `code-tables.txt` gets one line. An engine that does not know the kind skips it and loads those modules from files. Not taken: a directory of one-module units with an index file (no format work, but not one file) |

Fill later (at S8) with the as-built table layout and its golden.

## Item 4. H02, H02-Q4 (load speed for A1)

Current row (H02:103): "Hardware SHA-256 path in a crate that allows unsafe, or lazy per-function verification".

Fill text, to be written when the G13 read row exists (the numbers come from that report):

> **Filled <date> (A1, the G13 read): no format change.** (1) The hardware SHA-256 body exists (the body slot of `sha256.rs`, set at the first isolate); the unit and cache paths hash after the isolate is made (the start-order merge PR-C2, class E, its own read). (2) The container hash runs on a helper thread while the unit decodes. (3) [only if built] A checked-source entry takes the source digest that the caller already has, so the source is hashed once. With these the pinned typescript.js + 1 call loads <R>x faster from a unit than from source (<report>). Per-function verification at first call is not built; if a later gate needs it, its data is a new section (the append rule), never a reserved header bit or byte of the ABI core (route MC-w28-4).

Data needed (Frozen part): the G13 report. If the read misses 2.0, the row stays open and names the next lever (a1-design.md 7.1, L-d) instead.

## Item 5. H27, H27-Q1

Current row (H27:96): "When does `ep9c` arrive, and with which features? | A1 | `ep9c` = `aot` only, no `jit`".

Fill text:

> **Filled <date> (A1, PR-B): as proposed.** `crates/ep9c` builds the binary `ep9c` with `aot` on (it turns on `ep9_unit/aot`) and no `jit`. Until it joins the root workspace it has its own workspace and lock; a guard keeps its lock versions, profile tables and patch table equal to the root ones, because the engine build id names no lock. Its direct dependencies in stage 1 are `ep9_frontend`, `ep9_bytecode` and `ep9_unit`; `ep9_unit` brings `ep9_vm` and `ep9_heap` with no `jit`.

## Item 6. H27, H27-Q4

Current row (H27:99): "Does the `aot` matrix entry stay on `ep9_unit`? | A2 | Move it to `ep9c` when `ep9c` exists".

Fill text:

> **Filled <date> (A1, PR-B): `ep9c` joins the matrix; the `ep9_unit` `aot` set stays.** `cargo xtask feature-matrix` has 4 sets: default, jitless, `aot` (`-p ep9_unit --features aot`) and `ep9c` (the `ep9c` manifest, which turns on `ep9_unit/aot`): 12 cells. The `aot` set stays because `ep9c` is its own workspace and its `cargo test` does not run the `ep9_unit` tests; the `aot`-only tests of `ep9_unit` (`tests/obj.rs`, the writer tests) have no other CI run. When `ep9c` joins the root workspace, this row is read again. dep-guards check 10 does not change: no `ep9_unit` feature `aot` in the `ep9_cli` graph; its control is `-p ep9_unit --features aot`.

Not taken: the proposed default "move it to `ep9c`" (H27:99). It would drop `tests/obj.rs` (`#![cfg(feature = "aot")]`, M: crates/ep9_unit/tests/obj.rs:21) and the new writer tests from CI (M: tools/xtask/src/features.rs:28-32; .github/workflows/ci.yml:381-403).

Gate output for items 5 and 6: the feature-matrix job on 4 targets (12 cells) and dep-guards check 10. This closes route A2-H27Q4.

## Item 7. H35, S5 Rules: the ShapeId line

Current line (H35:89): "ShapeId immediates appear only for snapshot root shapes (H8). Realm values come through IntrinsicRef (H13, H22)."

Added text (clarify: it names what C1-a built and changes no check):

> A snapshot root shape is a shape in the `root_shapes` section of the startup snapshot of the same build; the unit header field `root_shapes` holds the first 8 bytes of SHA-256 of that section (0 with no snapshot). The ShapeIds of a lazy group's objects depend on first-use order and are never root shapes. A unit with no `text` section bakes no ShapeId. The writer check (each ShapeId immediate of the text is in the section) is built with the first writer of native text (A3).

This is the A1 half of route MC-w31-9. The A3 half (the writer check) stays open with a new due key A3.

## Item 8. H35, S4: sections must agree

Question it answers: the container header and the CompiledUnit in the `bytecode` section each hold a build id, flags and (for the unit) a source hash. No text says what a loader does when they differ. The content hash does not catch it: a writer can make a well-hashed container from parts that do not belong together.

New text (one line under the S4 outcome table):

> - Before a loader uses the `bytecode` section it checks that the sections agree: the CompiledUnit's build id equals the header's, its goal, strict and TS flags equal `source_flags`, its `source_len` and `source_hash` are those of the `source` section, and a source inside the CompiledUnit (if any) is byte-equal to the `source` section. A difference is a LOAD ERROR ("sections do not agree"). A1 writers put no source inside the CompiledUnit.

Check cell: `inv_x6_cross_sections`.

## Item 9. H13 (no A1 row; 2 questions for C1-b)

1. Root slot 327 (route A1-SNAP-SLOT327): A1 files name no root slot, so A1 has no need here. Advice (G): write the slot as undefined; it is a fill-on-first-use cache.
2. Packaging: a1-design.md B-5 takes a side file (`EP9_SNAPSHOT`, then `ep9.snap` beside the binary) and a normal start when `validate` refuses. If C1-b wants the blob inside the binary, that is owner call OC-7 and it opens the digest-skip call that the C1-a module doc lists (decision SB3).

A1 asks for one thing in the C1-b loader text: after a blob loads, the isolate's `HostInfo` carries the blob's `root_shapes`, and every unit check gets that `HostInfo` (a1-design.md B-1).

## Item 10. H04 (no A1 row; 1 question for C3-b)

A cache entry and a bytecode unit always hold eager units (M: docs/plan/01-front-end.md:185, the AOT eager rule: `ep9c` compiles every function at build time). The L1 state is not in the cache key. This holds only if a function compiled lazily is byte-equal to the same function in the eager unit, with the same stable function id. C3-b's H04 fill should state it, and the C3-a harness (eager against per-function) is its check. Who writes the eager entry in a lazy run (a helper thread, or at exit) is C3-b's choice.

## Item 11. H40 (Draft; 1 question for lane L5)

Step S6 adds a unit provider to the runtime's module loader: 2 function pointers (lookup and store) under the in-memory unit cache, for the kinds Module and CommonJs of a file. The runtime keeps its rule "no JS value in the cache". If H40 lists host hooks of the runtime (not of the VM), this is one more line. No `ep9_vm` change.

## Item 12. Plan text 07 section 3 (not an ADR)

- Key table (07:72-79): add the row "Compile kind (script, module, CommonJS wrapper, script with completion value)"; change "Decoded-source hash" to "SHA-256 of the exact text that the front end gets (for a file: the decoded source)".
- Invalidation table (07:81-89): add a line that the list of record is `expectations/a1-invalidation.txt`.
- Commands (07:127): the cache is behind a flag until its own read row; `ep9 --unit <unit> [file]` and `--unit-strict` as in a1-design.md 4.4.
