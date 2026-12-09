//! The self-test of the scripted CDP harness `tools/cdp/cdp.mjs` (C2-a). It drives node's own
//! inspector (`node --inspect-brk`, over WebSocket) through the M4 exit 5 scripts and must give
//! the node 24.22.1 goldens; a changed golden must fail and name its line; a bad script is a
//! usage error. The logic tests of `tools/cdp/cdp.test.mjs` run too. node: `EP9_NODE` or
//! `node` on PATH (CI installs 24.22.1, the ci.yml pin); no node: the test prints "skip".
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SCRIPTS: [&str; 3] = ["session", "r18-local-write", "r18-interrupt-eval"];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The node command and its version, or None when node does not run.
fn node() -> Option<(String, String)> {
    let node = std::env::var("EP9_NODE").unwrap_or_else(|_| "node".into());
    let out = Command::new(&node).arg("--version").output().ok()?;
    let version = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Some((node, version))
}

fn run(node: &str, args: &[&str]) -> Output {
    Command::new(node)
        .current_dir(repo())
        .args(args)
        .output()
        .expect("run node")
}

fn text(out: &Output) -> String {
    format!(
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn cdp_harness_gives_the_node_goldens() {
    let Some((node, version)) = node() else {
        eprintln!("skip: node is not installed (set EP9_NODE to its path)");
        return;
    };
    eprintln!("cdp harness: node {version} (the goldens are from v24.22.1)");
    let paths: Vec<String> = SCRIPTS
        .iter()
        .map(|s| format!("tools/cdp/scripts/{s}.json"))
        .collect();
    let mut args = vec!["tools/cdp/cdp.mjs", "run"];
    args.extend(paths.iter().map(String::as_str));
    let out = run(&node, &args);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(
        out.status.code(),
        Some(0),
        "node {version} (the goldens are from v24.22.1)\n{}",
        text(&out)
    );
    for s in SCRIPTS {
        assert!(
            stdout.contains(&format!("PASS {s} (")),
            "no PASS line for {s}\n{}",
            text(&out)
        );
    }

    // A golden with one changed value fails with exit 1 and names the line (line 5 of the
    // session golden is the BreakOnStart pause).
    let golden = std::fs::read_to_string(repo().join("tools/cdp/scripts/session.golden.jsonl"))
        .expect("read the golden");
    let changed = golden.replacen("\"Break on start\"", "\"other\"", 1);
    assert_ne!(
        golden, changed,
        "the session golden has no BreakOnStart pause"
    );
    let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cdp-session-changed.golden.jsonl");
    std::fs::write(&file, changed).expect("write the changed golden");
    let file = file.to_str().expect("a UTF-8 temp path");
    let out = run(
        &node,
        &[
            "tools/cdp/cdp.mjs",
            "run",
            "--golden",
            file,
            "tools/cdp/scripts/session.json",
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("FAIL session: line 5\n"), "{}", text(&out));
    assert!(
        stdout.contains("\"reason\":\"Break on start\""),
        "{}",
        text(&out)
    );

    // A bad script file or a bad option: exit 2.
    let out = run(&node, &["tools/cdp/cdp.mjs", "run", "Cargo.toml"]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    let out = run(
        &node,
        &[
            "tools/cdp/cdp.mjs",
            "run",
            "--nope",
            "tools/cdp/scripts/session.json",
        ],
    );
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
}

#[test]
fn cdp_harness_logic_tests_pass() {
    let Some((node, version)) = node() else {
        eprintln!("skip: node is not installed (set EP9_NODE to its path)");
        return;
    };
    let out = run(&node, &["--test", "tools/cdp/cdp.test.mjs"]);
    assert!(out.status.success(), "node {version}\n{}", text(&out));
}
