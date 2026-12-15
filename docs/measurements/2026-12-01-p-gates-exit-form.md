# P-gates P1, P2 and P4: the exit form read again at m17-p0 (2026-12-01, M2 exit item 9)

This file is the M2 exit item 9 input in the form that `cargo xtask m2-exit --p-gates` reads: the first Markdown table with the columns `Gate` and `Result`, one row each for P1, P2 and P4, and the result `not tripped` or `tripped`. It is the form of [2026-11-16-p-gates-exit-form.md](2026-11-16-p-gates-exit-form.md), read again at the exit tree, as that file asks ("Who reads it again: ... the exit reading"). The 11-16 reading was at `142e1b7a` (`m9-p0`), with 0 local oxc patches. The exit tree now has 2 local oxc patches, so P1 is read again here; P2 and P4 are read again on the same tree.

- **Tree:** `63075f7a5f0283db54fc7657859b83267d3cf65c` (C, the `m17-p0` tag commit). oxc `=0.158.0` for the 8 oxc crates of the root `Cargo.toml` (lines 28-35); `oxc_parser` comes from `third_party/oxc` by `[patch.crates-io]` (`Cargo.toml` lines 111 and 122), at the upstream commit `74e5e665` (`third_party/oxc.commit`) plus `third_party/patches/oxc/*.patch`.
- **test262:** the `m0-exit-inputs-<target>` artifacts of the tag CI run 46565611624 on C (4 targets; in each file `commit` and `runner_commit` = C, `dirty` false, `runner_forks` = `regress=pinned icu4x=pinned oxc=pinned`, the tree id of `third_party/patches/oxc` = `08b626b6` = the tree at C), test262 pin `d53ebc8b`.
- **Who reads it again:** each DEPS-BUMP run adds a row to the P2 table below; the reading changes when a bump needs a new local oxc patch, when a P4 file fails, or when the exit tree moves off C in a path of the hold list.

## Exit form

| Gate | Result | Trigger (01 §7) | Reading at `63075f7a` | Evidence |
|---|---|---|---|---|
| P1 | not tripped | Eval context or the depth limit is neither upstream nor in a local set of 3 or fewer patches | Eval context stays on its tested ep9 workaround (`crates/ep9_frontend/src/eval.rs`: a Script parse that drops only the allowed nodes' errors, plus post-checks). The depth limit is now in the local patch set: `0002-parser-recursion-check.patch` (layer 1, the stack check; 12 files under `crates/oxc_parser/src` and 1 test file), beside layers 0, 2 and 3 (`crates/ep9_frontend/src/depth.rs`). Local oxc patches: 2 files. Count of source patches against the cap: 1 of 3 (`0001-parser-published-manifest.patch` changes only `crates/oxc_parser/Cargo.toml`, packaging). If 0001 counted: 2 of 3. Both items are covered and the set is within 3 either way | `third_party/patches/oxc/` at C (2 patches + README, State: "Patches: 2 files"); 01-front-end.md §7 (the P1 row and the Local patches note of 2026-11-25, DL M12-L1-KIND); upstream: issue oxc-project/oxc#21953, the PR text still a draft, not sent |
| P2 | not tripped | Measured work for oxc version bumps is more than 1 PM per year (est.) | 3 measured bumps (the P2 table below, as is). The largest reading is about 1.8 hours per bump; at one bump each 14 days (26 a year) that is about 47 hours a year (est.), below 1 PM (about 160 hours). The gate trips only if a bump costs more than about 6.2 hours on average (160 / 26) | the P2 table below |
| P4 | not tripped | Any test262 lone-surrogate eval case fails through the shim | The 11 files of the P4 baseline (`probe::p4_lone_surrogate_eval_count`: 3 literal, 8 generated) and the 5 files of its "review by hand" list are not in the failed lists of the 8 runs (4 targets, exec and exec eager; 53,069 of 53,616 files pass in each, 547 fail, 0 skipped). All 16 files are in test262 at `d53ebc8b`, so each one ran and passed | tag CI 46565611624, `m0-exit-inputs-<target>/test262-exec.json` and `test262-exec-eager.json` (sha256 in the P4 list below) |

## P2: hours per oxc bump

| Run | Date | Move | Hours | Source |
|---|---|---|---|---|
| M7-P4 OXCBUMP | 2026-11-09 | oxc 0.155.0 to 0.157.0 | 0.59 agent-hours (one agent; 35.5 min wall) | 2026-11-09-p-gates.md, "P2: the bump on a clock" |
| DEPS-BUMP-1 | 2026-11-10 to 2026-11-11 | oxc 0.157.0 to 0.158.0, plus lock-only moves (loom, generator, itoa, smallvec, syn, unicode-width, cc, memmap2) | 1.73 hours of workflow wall time (23:18 to 01:02, +08:00; 7 agents: scout, builder, checker r1-r3 with 2 fix rounds) | orchestrator log M6-ORCH-385 (start) and M6-ORCH-396 (done) |
| DEPS-BUMP-2 | 2026-11-23 to 2026-11-24 | oxc stays at 0.158.0 (0.159.0 was built and then held for its debug parser stack; 0.160.0 held), plus lock-only moves (oxc_index, hashbrown, smallvec, cc, pin-project-lite) and syn 3 in xtask | about 1.8 hours of workflow wall time for the scout and the builder (23:24 to about 01:10, +08:00); the check rounds and the hold round are not in it | decisions-log rows DEPS-BUMP-2 and DEPS-BUMP-2-OXC-HOLD (§21.12) |

**Limits.** The table is the one of the 11-16 file, not changed: no DEPS-BUMP run came between DEPS-BUMP-2 and C (the oxc pins stay `=0.158.0`; DEPS-BUMP-3 is due 2026-12-08). Two of the 3 hour numbers are workflow wall time, not the sum of agent hours, and the DEPS-BUMP-2 number leaves out its check rounds and its hold round. All 3 bumps ran before patch 0002 (2026-11-25), so none of them shows the cost of porting 0002 to new oxc sources, which the patch README asks for at each bump; the next bump (DEPS-BUMP-3) is the first to measure it. The reading is not a gate host reading and needs none (item 9 is a check of the gates, not a speed cell).

## P4: the 16 files and the 8 runs

The baseline is the one that `probe::p4_lone_surrogate_eval_count` holds at C (`crates/ep9_frontend/src/probe.rs`, the lists `literal`, `generated` and `possible`):

- literal (3): `language/literals/regexp/named-groups/invalid-lone-surrogate-groupname.js`, `staging/sm/RegExp/unicode-class-raw.js`, `staging/sm/RegExp/unicode-raw.js`
- generated (8): `annexB/built-ins/RegExp/RegExp-leading-escape-BMP.js`, `annexB/built-ins/RegExp/RegExp-trailing-escape-BMP.js`, `language/comments/S7.4_A5.js`, `language/comments/S7.4_A6.js`, `language/literals/regexp/S7.8.5_A1.1_T2.js`, `language/literals/regexp/S7.8.5_A1.4_T2.js`, `language/literals/regexp/S7.8.5_A2.1_T2.js`, `language/literals/regexp/S7.8.5_A2.4_T2.js`
- review by hand (5): `staging/sm/RegExp/unicode-braced.js`, `staging/sm/RegExp/unicode-class-braced.js`, `staging/sm/RegExp/unicode-class-lead-trail.js`, `staging/sm/RegExp/unicode-lead-trail.js`, `staging/sm/String/unicode-braced.js`

The 11-16 file says 4 files for the review list; the probe held the same 5 at `142e1b7a`, so 5 is the right count. None of the 5 is in a failed list of the 8 runs here.

Each `results` list below holds only failed files (547 entries, all `fail`, = total minus passed), and no entry is one of the 16 files.

| Target | Run | sha256 (first 16) | Files passed / total | Failed | P4 files failed |
|---|---|---|---|---|---|
| aarch64-apple-darwin | exec | d1b9956dbf7ad5eb | 53,069 / 53,616 | 547 | 0 |
| aarch64-apple-darwin | exec eager | 4abb60e172e1f64f | 53,069 / 53,616 | 547 | 0 |
| x86_64-unknown-linux-gnu | exec | 7d82376a6cb488d0 | 53,069 / 53,616 | 547 | 0 |
| x86_64-unknown-linux-gnu | exec eager | 53838f5351274bce | 53,069 / 53,616 | 547 | 0 |
| aarch64-unknown-linux-gnu | exec | e33e3442f3a7efb5 | 53,069 / 53,616 | 547 | 0 |
| aarch64-unknown-linux-gnu | exec eager | da7f4f91f5d27085 | 53,069 / 53,616 | 547 | 0 |
| x86_64-pc-windows-msvc | exec | 83bd3e9ec7ae492f | 53,069 / 53,616 | 547 | 0 |
| x86_64-pc-windows-msvc | exec eager | 572f86c9d426e88f | 53,069 / 53,616 | 547 | 0 |

The exec eager run is the exec run with `feedback_threshold` 0 (8 in the exec run); the two files differ only in that field and the wall time.
