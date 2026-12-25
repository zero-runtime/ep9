//! `cargo xtask m4-exit` on the fixture tree `tests/m4_exit/tree` (README there): the report is
//! the golden `tests/m4_exit/golden.md`. The test copies the tree into a scratch git repo (the
//! tool reads a tree file only when the work tree holds HEAD's bytes of it), adds the producer paths
//! and the invalidation list of this tree, commits, runs the binary with no input flag, and writes `<HEAD>` for the
//! scratch commit. `EP9_BLESS=1` rewrites the golden after a review.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The producer paths of `m4_exit.rs`. The fixture tree holds none of them: the test writes each one
/// as a 1-line file.
const PRODUCERS: [&str; 7] = [
    "crates/ep9_cli/tests/cdp.rs",
    "crates/ep9_cli/tests/cli.rs",
    "scripts/hint-set-run.sh",
    "scripts/m4-exit-log.sh",
    "tools/bench/startup/g13.mjs",
    "tools/hint-set/region/run.sh",
    "tools/m4-tools/run.mjs",
];
const INVALIDATION: &str = include_str!("../../../expectations/a1-invalidation.txt");

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/m4_exit")
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=m4-exit golden",
            "-c",
            "user.email=m4-exit-test",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &t);
        } else {
            fs::copy(e.path(), t).unwrap();
        }
    }
}

/// A scratch dir that is removed at the end.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_report_of_the_fixture_tree_is_the_golden() {
    let s = std::env::temp_dir().join(format!("ep9-m4-exit-golden-{}", std::process::id()));
    let _ = fs::remove_dir_all(&s);
    let _scratch = Scratch(s.clone());
    let root = s.join("tree");
    copy_dir(&dir().join("tree"), &root);
    for p in PRODUCERS {
        write(&root, p, "fixture: a producer path\n");
    }
    write(&root, "expectations/a1-invalidation.txt", INVALIDATION);
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "m4-exit fixture"]);
    let head = git(&root, &["rev-parse", "HEAD"]);
    let out = s.join("m4-exit.md");
    let o = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("m4-exit")
        .arg("--root")
        .arg(&root)
        .arg("--out")
        .arg(&out)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&o.stdout);
    let stderr = String::from_utf8_lossy(&o.stderr);
    // Not every item is PASS: exit 1.
    assert_eq!(o.status.code(), Some(1), "{stdout}{stderr}");
    assert!(
        stdout.starts_with("| # | M4 exit item | State | Parts |\n"),
        "{stdout}"
    );
    let count = |p: &str| stdout.lines().filter(|l| l.starts_with(p)).count();
    assert_eq!(count("missing producer: "), 4, "{stdout}");
    assert_eq!(count("missing input: "), 15, "{stdout}");
    let got = fs::read_to_string(&out).unwrap().replace(&head, "<HEAD>");
    let golden = dir().join("golden.md");
    if std::env::var_os("EP9_BLESS").is_some_and(|v| v == "1") {
        fs::write(&golden, &got).unwrap();
        return;
    }
    let want = fs::read_to_string(&golden)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    if got != want {
        let first = got
            .lines()
            .zip(want.lines())
            .position(|(a, b)| a != b)
            .unwrap_or_else(|| got.lines().count().min(want.lines().count()));
        eprintln!(
            "--- m4-exit report (EP9_BLESS=1 rewrites tests/m4_exit/golden.md)\n{got}--- end"
        );
        panic!(
            "the report differs from tests/m4_exit/golden.md at line {}:\n  got:  {:?}\n  want: {:?}",
            first + 1,
            got.lines().nth(first),
            want.lines().nth(first)
        );
    }
}
