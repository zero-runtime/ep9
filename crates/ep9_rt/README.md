# ep9_rt

The ep9 runtime: an event loop with the Node phases, the turn, the keep table and a module
loader, on the public `ep9_vm` API. The contract is ADR H40 (`docs/adr/H40-runtime-host-contract.md`).

The crate has its own `[workspace]` and its own `Cargo.lock` until the join (stage 6). The root
`Cargo.toml` lists `crates/ep9_rt` in `exclude`, so the root lock and the `ep9` binary do not
change. The dev binary is `ep9rt`.

## Commands

Run these from the repo root. Sync the 3 forks first (a missing path fails every cargo command):

```sh
bash scripts/sync-oxc.sh && bash scripts/sync-regress.sh && bash scripts/sync-icu4x.sh
R="--manifest-path crates/ep9_rt/Cargo.toml --locked --target-dir target"
cargo fmt --manifest-path crates/ep9_rt/Cargo.toml --check
cargo clippy $R --all-targets -- -D warnings
cargo test $R                          # debug
cargo test $R --release                # release (panic = "abort", as ep9)
cargo test $R --no-default-features    # jitless
node .github/scripts/rt-guards.mjs     # lock, profiles, patches, deps and the H40 grep rules
cargo xtask gc-lint crates/ep9_rt/src  # no Local or Args in Rust heap memory (H40 rule 3)
cargo run $R --bin ep9rt -- -e 'setTimeout(() => print("done"), 1)'
```

`--target-dir target` keeps one target tree: the root one.

## Stages

| Stage | Content | On the switch path list? |
|---|---|---|
| 1 RT-SKEL | own workspace; the loop core; timers, immediates, `queueMicrotask`; the turn and the drain; the keep table; the loader (`./`, `../`, `/`, `file:`; format by extension; built-in ids); `ep9rt`; the `rt` CI job | no |
| 2 RT-PKG | `oxc_resolver`, `package.json`, the CJS loader | no |
| 3 RT-NODE-A | `process`, `console`, `node:path`, `node:fs` (sync), the exit events | no |
| 4 RT-NODE-B | `node:util`, `node:buffer`, async `fs`, the tokio reactor | no |
| 5 RT-HOOKS | the VM hooks HH-1 to HH-9, one PR each | yes |
| 6 RT-JOIN | a root member; `ep9 run` | yes |

## Stage 1 rules

- Only `turn.rs` calls `perform_microtask_checkpoint` (H40 rule 1). Every turn sets the 3-hook
  module host `Cx::with_module_text_host` (rule 10).
- A JS value that lives across turns is in the keep table `K` (`globalThis[Symbol.for("ep9.rt")]`);
  Rust holds `u32` ids (rule 4). User code can reach `K`, so every read of it is checked: a bad
  value throws a `TypeError`, never a panic (rule 9).
- Uncaught errors follow node with no `uncaughtException` listener: a throw in a callback or a
  job ends the run with status 1. A throw of the entry script still runs the jobs it queued
  (one drain), as the ep9 CLI does. An unhandled rejection after a drain ends the run with
  status 1.
- A module entry runs through `import()` of a small host script, so a top-level `await` can
  wait for a timer.
