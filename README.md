# ep9

ep9 is a JavaScript and TypeScript engine in Rust. It is designed as one engine with three modes: JIT, AOT-jitless and hybrid. By default the interpreter (T0) runs all JS code. The baseline tier T1 (`crates/ep9_baseline`, `crates/ep9_tier`) and machine code for RegExp (`crates/ep9_rx2`) run only by flag (`--tier=baseline`). The optimizing tier T2 (`crates/ep9_opt`) is a crate that no other crate uses yet. The parser is oxc. tsrs runs only as an external type checker and is never in the engine graph. `ep9 run <file>` also runs TypeScript files (`.ts`, `.mts`, `.cts`) with no build step and no type check, and `ep9 run --inspect-brk <file>` waits for a debugger that speaks the Chrome DevTools Protocol.

Status (2026-12-31): milestones M0, M1 and M2 are closed (tags `m0-exit`, `m1-exit`, `m2-exit`). The newest phase tag is `m17-p10` (c6210801, 2026-12-18). Its gate read GR-11 gives NO LINE HOLDS: all 16 speed intervals pass, and the memory cells of one session have no value (row GR11-READ). The work up to 2026-12-31 is in `main`; the newer work is in the branch `m3/m19` (row LINE-M3M19). It builds M3 (compliance), M4 (runtime alpha + A1) and M5 (baseline JIT) side by side; none of the three is closed. Of the test262 files 99.09% pass. By the median of the test machines T0 is faster than `node --jitless` on all 34 JetStream 3 programs on all 4 systems (geomean 1.586 on linux-x64, 1.665 on linux-arm64, 1.617 on macos-arm64, 1.545 on windows-x64; lowest `mobx-startup` 1.109~5.4% on windows-x64; provisional); T1 is faster than Sparkplug in geomean on all 4 systems (1.388 on linux-x64 with 32/34 programs >= 1.0, 1.424 on linux-arm64 with 31/34, 1.669 on macos-arm64 with 33/34, 1.332 on windows-x64 with 27/34; provisional) (numbers, systems and limits: [docs/PLAN.md](docs/PLAN.md) section 2, Q2 and Q3). The plan is in [docs/PLAN.md](docs/PLAN.md); the details are in [docs/plan/](docs/plan/); the roadmap status is in [docs/plan/09-milestones.md](docs/plan/09-milestones.md) section 9; the newest data pack is [Data pack 2](docs/measurements/2026-12-15-data-pack-2.md); later measurements are in the rows of [the decisions log](docs/decisions-log.md), section 27.

## Build

Rust 1.101.0 comes from `rust-toolchain.toml`; rustup installs it on first use.

```sh
bash scripts/sync-test262.sh     # third_party/test262 at third_party/test262.commit
bash scripts/sync-regress.sh     # third_party/regress at third_party/regress.commit; every cargo command needs it
bash scripts/sync-icu4x.sh       # third_party/icu4x at third_party/icu4x.commit (the patched icu_calendar); every cargo command needs it
bash scripts/sync-oxc.sh         # third_party/oxc at third_party/oxc.commit (the patched oxc_parser); every cargo command needs it
bash scripts/sync-tsrs.sh        # third_party/tsrs at third_party/tsrs.commit, builds the `tsrs` binary
cargo build --workspace         # target/debug/ep9 (`ep9 <file>`: the bare engine; `ep9 run <file>`: the runtime) and ep9rt
cargo test --workspace          # with `--exclude ep9_rt` it leaves out the GC-stress tests of the runtime (about 40 min in debug); CI runs them in the rt job
cargo clippy --workspace --all-targets -- -D warnings
```

The sync scripts work from any directory. A second run with the same pin and patches does not fetch again. `cargo build --profile dev-opt` gives optimized builds without fat LTO, for fast local work.

`ep9 check [arguments]` checks the types of a TypeScript project: it starts the program tsrs with these arguments (those of tsc, for example `-p tsconfig.json`) and gives its output and its status. It puts `--noEmit true` in front of them, so a check writes no JavaScript; `--noEmit false` and `-b` (a build) do. ep9 looks for tsrs in the environment variable `EP9_TSRS` (a path; `bash scripts/sync-tsrs.sh` makes `third_party/tsrs/target/release/tsrs`), then beside the ep9 program, then in `PATH` (`npm install -g tsrs`). On Windows only a file `.exe` counts, and npm makes a `.cmd`: there `EP9_TSRS` names the `tsrs.exe` of the package `@tsrs/win32-x64` (without it, `ep9 check` prints the path). The status is 127 if there is no tsrs and 126 if it does not start. `ep9 check --help` has the rest.

The runtime (`crates/ep9_rt`; `ep9 run <file>` and the dev binary `ep9rt`), the URL parser (`crates/ep9_url`), the HTTP parser (`crates/ep9_http`), the codecs of `node:zlib` (`crates/ep9_zlib`), the cryptography of `node:crypto` (`crates/ep9_crypto`, on aws-lc) and TLS for `node:tls` (`crates/ep9_tls`) are members of the root workspace; [crates/ep9_rt/README.md](crates/ep9_rt/README.md) gives the runtime commands. The `ep9_url` tests read the ada-url checkout: run `bash scripts/sync-ada-url.sh` first, or those tests print a skip line. The vectors of Wycheproof for `ep9_crypto` come the same way: `bash scripts/sync-wycheproof.sh`, then its test `wycheproof` with `--include-ignored`. The inspector (`crates/ep9_inspector`) and the AOT build tool (`crates/ep9c`, binary `ep9c`, stage 1 of A1) are their own Cargo workspaces, so `--workspace` tests neither of them, does not build `ep9c`, and builds only the library of `ep9_inspector` (because `ep9_rt` uses it). Test each one with `cargo test --manifest-path crates/<name>/Cargo.toml --locked --target-dir target`.

## License

ep9 is licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option. Code copied into this repository from other projects keeps its own licence; [THIRD-PARTY-LICENSE](THIRD-PARTY-LICENSE) lists it. The licence rules are in [12-governance §1](docs/plan/12-governance.md#1-licence).

## Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in ep9 by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
