//! `ep9-test262 index` on a small fake test262 tree: the tags of each test, and the provenance
//! fields of an exec JSON (the ep9 tree, the runner build, the test262 checkout), so that
//! `cargo xtask m3-exit` item 2 can bind the tags to the pinned checkout (Codex round 1
//! finding 7).

use std::path::{Path, PathBuf};
use std::process::Command;

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A fresh tree with 2 tests, one tagged Temporal.
fn tree(name: &str) -> PathBuf {
    let root =
        std::env::temp_dir().join(format!("ep9-test262-index-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    write(
        &root,
        "test/built-ins/Temporal/t.js",
        "/*---\ndescription: x\nfeatures: [Temporal]\n---*/\n",
    );
    write(
        &root,
        "test/language/a.js",
        "/*---\ndescription: x\n---*/\n",
    );
    root
}

/// `git -C <dir> <args>` with a test identity and no signing; None when git fails.
fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@test.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// One `index` run of `root`: the JSON text. The JSON goes next to the tree, not in it (a new
/// file in the checkout would make it dirty).
fn index(root: &Path) -> String {
    let out_path = PathBuf::from(format!("{}.json", root.display()));
    let out = Command::new(env!("CARGO_BIN_EXE_ep9-test262"))
        .arg("index")
        .arg("--test262")
        .arg(root)
        .arg("--out")
        .arg(&out_path)
        .args(["--threads", "2"])
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{text}");
    let json = std::fs::read_to_string(&out_path).unwrap();
    std::fs::remove_file(&out_path).unwrap();
    json
}

#[test]
fn the_index_names_its_provenance() {
    let root = tree("prov");
    let json = index(&root);
    // The old fields stay as they were.
    assert!(json.starts_with("{\"test262\":"), "{json}");
    assert!(
        json.contains(",\"count\":2,\"errors\":0,\"tests\":["),
        "{json}"
    );
    assert!(
        json.contains("{\"path\":\"test/built-ins/Temporal/t.js\",")
            && json.contains("\"features\":[\"Temporal\"]"),
        "{json}"
    );
    assert!(json.contains(",\"made_by\":\"host:"), "{json}");
    // A test262 directory that is no git work tree of its own names no head and no flag.
    assert!(!json.contains("\"test262_head\""), "{json}");
    assert!(!json.contains("\"test262_dirty\""), "{json}");
    // In a git work tree: the ep9 commit and the runner build, as in an exec JSON.
    let repo = std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap();
    let top =
        git(&repo, &["rev-parse", "--show-toplevel"]).and_then(|t| std::fs::canonicalize(t).ok());
    if top.as_deref() == Some(repo.as_path()) {
        let head = git(&repo, &["rev-parse", "HEAD"]).unwrap();
        assert!(
            json.contains(&format!(",\"commit\":\"{head}\",\"dirty\":")),
            "{json}"
        );
        assert!(
            json.contains(&format!(",\"runner_commit\":\"{head}\",\"runner_dirty\":")),
            "{json}"
        );
    }
    // The fake tree as a git checkout of its own: its HEAD before and after, clean.
    if git(&root, &["init", "-q"]).is_some() {
        git(&root, &["add", "-A"]).unwrap();
        git(&root, &["commit", "-q", "-m", "t262"]).unwrap();
        let t262 = git(&root, &["rev-parse", "HEAD"]).unwrap();
        let json = index(&root);
        assert!(
            json.contains(&format!(
                ",\"test262_head\":\"{t262}\",\"test262_head_end\":\"{t262}\",\"test262_dirty\":false"
            )),
            "{t262}: {json}"
        );
        // An edited test: dirty.
        write(
            &root,
            "test/language/a.js",
            "/*---\ndescription: y\n---*/\n",
        );
        let json = index(&root);
        assert!(
            json.contains(&format!(
                ",\"test262_head\":\"{t262}\",\"test262_head_end\":\"{t262}\",\"test262_dirty\":true"
            )),
            "{t262}: {json}"
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}
