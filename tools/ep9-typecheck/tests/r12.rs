//! The R12 class-receiver base (`src/records.rs`, `--stats`) on the project tests/r12 (its
//! README lists the files): a receiver typed by a type parameter ("generic") or by a class
//! declared in a `.d.ts` file ("lib") is in the base but is not an own class instance; the
//! polymorphic `this` and a plain class instance are (Codex r1 finding 4).

use std::path::Path;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_ep9-typecheck");

/// The count `key` on the stats JSON line of `path`.
fn stat(stats: &str, path: &str, key: &str) -> u64 {
    let head = format!("{{\"path\":\"{path}\",");
    let line = stats
        .lines()
        .find(|l| l.starts_with(&head))
        .unwrap_or_else(|| panic!("no stats line of {path}: {stats}"));
    let (_, rest) = line
        .split_once(&format!("\"{key}\":"))
        .unwrap_or_else(|| panic!("no {key} in {line}"));
    rest.chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .unwrap_or_else(|_| panic!("{key} is not a number in {line}"))
}

#[test]
fn generic_and_dts_receivers_are_not_own_class() {
    let project = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/r12");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("r12");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (out, stats) = (dir.join("out.ep9h"), dir.join("stats.json"));
    let o = Command::new(BIN)
        .current_dir(&dir)
        .args([
            project.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--stats",
            stats.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let s = std::fs::read_to_string(&stats).unwrap();
    assert!(
        s.contains("{\"path\":\"src/r12.ts\",\"has_type_errors\":false,"),
        "{s}"
    );
    assert_eq!(stat(&s, "src/r12.ts", "dynamic_access"), 4, "{s}");
    assert_eq!(stat(&s, "src/r12.ts", "own_class_receiver"), 2, "{s}");
    assert_eq!(stat(&s, "src/r12.ts", "panics"), 0, "{s}");
}
