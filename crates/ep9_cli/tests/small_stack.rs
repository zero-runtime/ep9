//! The end of the native stack at each stack size that a user can set: JS gets the catchable
//! RangeError, and the process never aborts (H23 G6).
//!
//! ```text
//! stack/ends.js   each construct that uses the native stack: a recursion with no end, an error
//!                 caught at the deepest level, deep data, one step on each of the last levels
//!                 (`ep9 run` adds node:vm, util.inspect and structuredClone)
//! stack/flat.js   each kind of statement 2000 times in one frame: the interpreter keeps no
//!                 native frame of a handler that is done
//! ```
//!
//! `flat.js` guards the cause of an older fault. In a build with optimization and no LTO, a handler
//! gave the address of a local to a function that was not inlined (`Page::set_vo`, or the result
//! slot of `Heap::alloc`). It lost its tail jump, so each array literal, closure, block context or
//! function context left its frame on the native stack. T0 has no check of the native stack at a
//! call of a JS function, so a deep eval ended the process at `--stack-size 2`. A debug build
//! dispatches with a loop and never had the fault: run this file with `--profile dev-opt` too, or
//! `cargo xtask disasm-check` with `CARGO_PROFILE_RELEASE_LTO=off`.
//!
//! Each program prints the name of a row before it runs the row, so an abort shows the row.

use std::process::Command;

const T0: &[&str] = &["--tier=interpreter"];
/// T1 code calls T1 code on the native stack. A T0 call does not use it.
#[cfg(all(
    feature = "jit",
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(target_os = "macos", target_os = "linux", target_os = "windows")
))]
const TIERS: &[&[&str]] = &[T0, &["--tier=baseline", "--force-tier=baseline"]];
#[cfg(not(all(
    feature = "jit",
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(target_os = "macos", target_os = "linux", target_os = "windows")
)))]
const TIERS: &[&[&str]] = &[T0];

/// Runs `program` with `args`. `Some(text)`: the run did not end with one of `last` as its last
/// line.
fn fault(program: &str, args: &[&str], last: &[&str]) -> Option<String> {
    let file = format!("{}/tests/stack/{program}", env!("CARGO_MANIFEST_DIR"));
    let out = Command::new(env!("CARGO_BIN_EXE_ep9"))
        .args(args)
        .arg(file)
        .output()
        .expect("run ep9");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    if out.status.success() && lines.last().is_some_and(|l| last.contains(l)) {
        return None;
    }
    let bad: Vec<&&str> = lines.iter().filter(|l| l.contains("BAD")).collect();
    Some(format!(
        "{program} {args:?}: {}, last line {:?}, bad rows {bad:#?}, stderr {:?}",
        out.status,
        lines.last(),
        String::from_utf8_lossy(&out.stderr)
            .chars()
            .take(400)
            .collect::<String>()
    ))
}

/// Runs `program` in T0 and in forced T1 at each stack size of `sizes` (MiB; 0: the default size),
/// each run in its own thread. A build with debug assertions is 5 to 20 times slower, and its CI jobs
/// have a time limit, so it takes the sizes of `debug` only.
fn at_each_size(program: &str, command: &[&str], sizes: &[u32], debug: &[u32], last: &[&str]) {
    let sizes = if cfg!(debug_assertions) { debug } else { sizes };
    let faults: Vec<String> = std::thread::scope(|s| {
        let mut runs = Vec::new();
        for tier in TIERS {
            // With no optimization a throw in T1 code keeps a native frame until the function returns.
            if cfg!(debug_assertions) && program == "flat.js" && *tier != T0 {
                continue;
            }
            for mib in sizes {
                let mib = mib.to_string();
                let mut args: Vec<String> = command.iter().map(|a| a.to_string()).collect();
                args.extend(tier.iter().map(|a| a.to_string()));
                if mib != "0" {
                    args.extend(["--stack-size".to_string(), mib]);
                }
                runs.push(s.spawn(move || {
                    let args: Vec<&str> = args.iter().map(String::as_str).collect();
                    fault(program, &args, last)
                }));
            }
        }
        runs.into_iter()
            .filter_map(|r| r.join().expect("a run"))
            .collect()
    });
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

#[test]
fn each_construct_ends_in_a_range_error_at_the_end_of_the_stack() {
    at_each_size("ends.js", &[], &[1, 2, 3, 5, 8, 0], &[1], &["all ok"]);
}

#[test]
fn each_construct_ends_in_a_range_error_at_the_end_of_the_stack_of_ep9_run() {
    let few = ["all ok", "all ok, but not each module fits"];
    at_each_size("ends.js", &["run"], &[1, 2, 3], &[3], &few);
    at_each_size("ends.js", &["run"], &[5, 8], &[], &["all ok"]);
}

#[test]
fn a_statement_that_is_done_leaves_no_native_frame() {
    at_each_size("flat.js", &[], &[2], &[2], &["all flat"]);
}
