//! The commands of `ep9` that run untrusted scripts or the tests of the language can load no native code: a
//! script of the shell reaches nothing that leads to a library, whatever the features of the build. (The
//! host of the fuzzer has the same test in `src/reprl.rs`; dep-guards.sh check 41 reads the sources.)

use std::process::Command;

#[test]
fn a_script_of_the_shell_reaches_no_loader() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/host_walk/walk.js");
    let out = Command::new(env!("CARGO_BIN_EXE_ep9"))
        .arg(file)
        .output()
        .expect("ep9 runs");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!((out.status.code(), &*stderr), (Some(0), ""));
}

/// `ep9 run` has them, so the walk finds what it looks for.
#[test]
fn the_walk_finds_the_loader_of_the_runtime() {
    let walk = include_str!("host_walk/walk.js");
    let out = Command::new(env!("CARGO_BIN_EXE_ep9"))
        .args(["run", "-e", walk])
        .output()
        .expect("ep9 runs");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("a script reaches process,"), "{stderr}");
}
