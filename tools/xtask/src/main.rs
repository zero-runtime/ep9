//! Repo checks, run as `cargo xtask <task>` (alias in `.cargo/config.toml`). The plan lists them
//! in docs/plan/08-repo.md section 7: disassembly checks, size asserts, pin-leak guards.
//!
//! | Task | Module | What it checks |
//! |---|---|---|
//! | `disasm-check` | `disasm.rs` | tail-call disassembly and handler argument count (H15); `--frames`: the hot handler frame golden (plan rule 81) |
//! | `fp-check` | `fpcheck.rs` | no banned libm symbol, no FMA instruction outside `ep9_math`, no second math crate, in post-LTO objects for 5 targets (H36) |
//! | `feature-matrix` | `features.rs` | default, jitless, `aot` and `ep9c` builds: build, clippy and test, per package (H27) |
//! | `gc-lint` | `gc_lint.rs` | no stack-only GC type (`Local` and friends) in a heap container, `static` or `thread_local`, and no boxed closure that uses one (H10, H20 R2) |
//! | `m0-exit` | `m0_exit.rs` | the 12 M0 exit items per host and the Windows CI column, as a table |
//! | `m1-exit` | `m1_exit.rs` | the 10 M1 exit items per host and the Windows CI column, as a table (M4-P0: the skeleton, every item NOT-RUN) |
//! | `m2-exit` | `m2_exit.rs` | the 10 M2 exit items and the D11 row for one host, as a table (plan v12 GATES10) |
//! | `m3-exit` | `m3_exit.rs` | the 6 M3 exit items, one column per tier-1 target, as a table (M3-EXIT) |
//! | `m4-exit` | `m4_exit.rs` | the 8 M4 exit items in one column: a state per item and per part, the sources and producer of each part (the skeleton: most parts are not built yet) |
//! | `adr-lint` | `adr_lint.rs` | M1 exit item 6: ADR trailers and review records (M4-P0: only `--trailers-only`) |
//! | `extref-lint` | `extref_lint.rs` | native words in heap cells only through `ExternalRef` (H25-Q2, C-26; M5-P0: the task name only, exits 2) |
//! | `api-list` | `api_list.rs` | the public API of `ep9_vm` from rustdoc JSON (nightly), against `crates/ep9_vm/tests/golden/public-api.txt` (H20-Q6) |
//! | `oxc-sites` | `oxc_sites.rs` | T-SITES: every recursion of the patched oxc_parser checkout passes a layer-1 stack check site (H01) |
//! | `snapshot` | `snapshot.rs` | no check but a build: `ep9` with its startup snapshot inside, in 2 passes (`ep9_vm::Snapshot`) |
//! | `lib-types` | `lib_types.rs` | checks `crates/ep9_rt/src/tsconfig.lib.json` with `tools/ep9-typecheck` (0 type errors, 0 `any` in lib files; STD-RUST §8) |
//!
//! `m0_exit.rs`, `m1_exit.rs`, `m2_exit.rs`, `m3_exit.rs` and `m4_exit.rs` share the input
//! readers and the cell type in `exit/`; `m3_exit.rs` also uses the fresh-input checks and the
//! Fuzzilli cell of `m2_exit.rs`; `m4_exit.rs` uses the log source of `m1_exit.rs`, the P-gate
//! reader of `m2_exit.rs` and the HEAD-bytes check of `m3_exit.rs`.
//!
//! The tree readers adr-lint, m0-exit, m1-exit, m2-exit, m3-exit and m4-exit read the tree of
//! `--root`, by default the git top dir of the current dir (`exit::default_root`; plan v12
//! PR-15), not the tree the binary was built from: with one target dir for two worktrees, a
//! binary built in one worktree reads the worktree it runs in.
//!
//! Each module's doc says how far it is built. Exit codes for every task: 0 pass, 1 fail,
//! 2 usage error, tool error or a task that is not implemented yet. An unknown task exits 2.

mod adr_lint;
mod api_list;
mod disasm;
mod exit;
mod extref_lint;
mod features;
mod fpcheck;
mod gc_lint;
mod lib_types;
mod m0_exit;
mod m1_exit;
mod m2_exit;
mod m3_exit;
mod m4_exit;
mod oxc_sites;
mod snapshot;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let task = args.first().cloned().unwrap_or_default();
    let result = match task.as_str() {
        "disasm-check" => disasm::main(&args[1..]),
        "fp-check" => fpcheck::main(&args[1..]),
        "feature-matrix" => features::main(&args[1..]),
        "gc-lint" => gc_lint::main(&args[1..]),
        "m0-exit" => m0_exit::main(&args[1..]),
        "m1-exit" => m1_exit::main(&args[1..]),
        "m2-exit" => m2_exit::main(&args[1..]),
        "m3-exit" => m3_exit::main(&args[1..]),
        "m4-exit" => m4_exit::main(&args[1..]),
        "adr-lint" => adr_lint::main(&args[1..]),
        "extref-lint" => extref_lint::main(&args[1..]),
        "api-list" => api_list::main(&args[1..]),
        "oxc-sites" => oxc_sites::main(&args[1..]),
        "snapshot" => snapshot::main(&args[1..]),
        "lib-types" => lib_types::main(&args[1..]),
        _ => {
            eprintln!("xtask: task {task:?} is not implemented yet");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("xtask {task}: {e}");
            ExitCode::from(2)
        }
    }
}
