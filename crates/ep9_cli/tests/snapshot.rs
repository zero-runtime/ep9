//! `ep9 snapshot build | check` and `EP9_SNAPSHOT` (src/snapshot.rs). The tests also pass for a program
//! with a snapshot inside, as the CI job `snapshot` runs them.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn ep9() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ep9"));
    c.env_remove("EP9_SNAPSHOT").env_remove("EP9_HASH_SEED");
    c
}

fn text(out: &Output) -> (Option<i32>, String, String) {
    let s = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code(), s(&out.stdout), s(&out.stderr))
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ep9-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a test directory");
    dir
}

fn build(file: &Path, tweak: impl FnOnce(&mut Command)) -> Vec<u8> {
    let mut c = ep9();
    c.args(["snapshot", "build"]).arg(file);
    tweak(&mut c);
    let out = c.output().expect("run ep9");
    assert!(out.status.success(), "{:?}", text(&out));
    std::fs::read(file).expect("the snapshot")
}

/// Nothing of the process goes into a snapshot: other hash keys, folders and environments give the same
/// bytes, and no text of them is inside.
#[test]
fn each_process_builds_the_same_bytes() {
    let dir = folder("snapshot-bytes");
    let first = build(&dir.join("a"), |_| {});
    for seed in ["1", "0xfeedbeef"] {
        let other = build(&dir.join("b"), |c| {
            c.current_dir(&dir).env("EP9_HASH_SEED", seed);
            c.env("EP9_TEST_MARK", "a-mark-of-the-environment");
        });
        assert!(first == other, "seed {seed}");
    }
    let holds = |what: &str| first.windows(what.len()).any(|w| w == what.as_bytes());
    assert!(holds("copyWithin"), "the names of the builtins");
    let home = env!("CARGO_MANIFEST_DIR");
    for what in ["a-mark-of-the-environment", "ep9-cli-snapshot", home] {
        assert!(!holds(what), "{what}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `check` passes for the snapshot inside, and says it when there is none. Every form of `EP9_SNAPSHOT`
/// runs programs with the same output.
#[test]
fn check_and_the_switch() {
    let (code, _, err) = text(&ep9().args(["snapshot", "check"]).output().unwrap());
    let none = "ep9 snapshot: this program has no snapshot inside\n";
    assert!(
        (code, &*err) == (Some(0), "") || (code, &*err) == (Some(1), none),
        "{code:?} {err}"
    );
    let src = "class A { static #p = 1; static get p() { return A.#p; } }\n\
        print(A.p, Object.getOwnPropertyNames(globalThis).length, Array.prototype.push === [].push);\n\
        try { null.x } catch (e) { print(e.stack) } print([3, 1, 2].toSorted(), Symbol.iterator.toString());";
    let run = |mode: Option<&str>| {
        let mut c = ep9();
        c.args(["-e", src]);
        if let Some(m) = mode {
            c.env("EP9_SNAPSHOT", m);
        }
        text(&c.output().unwrap())
    };
    let plain = run(None);
    assert_eq!((plain.0, &*plain.2), (Some(0), ""), "{}", plain.1);
    for mode in ["off", "check", "self", ""] {
        assert_eq!(run(Some(mode)), plain, "{mode}");
    }
}

#[test]
fn a_wrong_call_prints_the_usage() {
    for args in [
        &["snapshot"][..],
        &["snapshot", "build"],
        &["snapshot", "x"],
    ] {
        let (code, out, err) = text(&ep9().args(args).output().unwrap());
        assert_eq!((code, &*out), (Some(2), ""), "{args:?}");
        assert!(err.starts_with("usage: ep9 snapshot build <file>"), "{err}");
    }
    let bad = folder("snapshot-dir");
    let out = ep9()
        .args(["snapshot", "build"])
        .arg(&bad)
        .output()
        .unwrap();
    let (code, _, err) = text(&out);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.starts_with("ep9 snapshot: "), "{err}");
    let _ = std::fs::remove_dir_all(&bad);
}
