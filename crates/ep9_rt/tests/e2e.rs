//! End-to-end tests of the `ep9rt` binary (lane L5 design 12.1 T1.5, T1.6).
//!
//! ```text
//! tests/e2e/<group>/<name>.js|.mjs|.cjs  a program in node's format (rule R4; only at this
//!                                   depth: deeper files are helpers and packages that the
//!                                   programs load); leading `// key: value` lines are directives
//! tests/e2e/package.json            "type": "commonjs", so no package.json above the tree
//!                                   changes the format of a program
//! tests/e2e/<group>/<name>.out      expected stdout of plain node with the preload
//!                                   tests/node_driver.cjs (print, gc; RT call R5)
//! tests/plain/<name>.js, .out       a program that is too slow for a --gc-stress run, with
//!                                   its own test (plain mode only; node checks its .out)
//!
//! directives   exit: N        expected exit status (default 0)
//!              stderr: TEXT   stderr contains TEXT (repeatable)
//!              error-at: L:C  the uncaught error is reported at line L, UTF-16 column C
//!              node-flag: F   node runs with the flag F (repeatable; one of NODE_FLAGS;
//!                             ep9rt does not read it): `--expose-internals` for a program
//!                             that reads node's internal modules (ep9rt gives the same
//!                             records through `K`), `--expose-gc` for one that needs node's
//!                             real `gc()`
//! ```
//!
//! T1.5: every program runs once as is and once with `--gc-stress` (a collection before every
//! allocation, the heap verifier after each one). `expected_outputs_match_node` checks every
//! `.out` file and exit status against node (it prints node's version; it fails if node is older
//! than the setup-node pin of ci.yml, and skips with a `skip:` line if node is not installed).
//! A `.out` file is written by the node rule and proven on the VM; a mismatch prints node's
//! stdout. T1.6: every program of `crates/ep9_cli/tests/e2e` runs through `ep9rt --script` (a
//! classic script, the form of the ep9 CLI and of its node driver) and must give its `.out`,
//! exit status and stderr directives (ep9rt adds the timer globals, the keep table, the lazy
//! globals `process` and `console`, the lazy web globals of map M4 W6, such as `EventTarget`
//! (`node/event_target.rs`), the V8 stack shim's 3 properties of `Error` (`node/stack.rs`) and
//! the web globals of map M4 W7 and research 38 (`web/`: `TextEncoder`, `TextDecoder`,
//! `URLSearchParams`, `URL`, `URLPattern`) to the ep9 CLI's globals, and nothing else).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The node flags that a `node-flag:` directive can name (any other one fails the walk).
const NODE_FLAGS: [&str; 2] = ["--expose-internals", "--expose-gc"];

/// At least this many ep9rt programs (a walk that finds none fails).
const MIN_PROGRAMS: usize = 20;
/// At least this many ep9 CLI programs (its M0 gate).
const MIN_CLI_PROGRAMS: usize = 150;

fn e2e_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/e2e")
}

fn cli_e2e_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../ep9_cli/tests/e2e")
}

fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .map(|e| e.expect("dir entry").path())
        .collect();
    entries.sort();
    entries
}

/// The ep9rt programs: `tests/e2e/<group>/*.js|*.mjs|*.cjs`.
fn programs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for group in sorted_entries(&e2e_dir()) {
        if !group.is_dir() {
            continue;
        }
        for p in sorted_entries(&group) {
            if p.is_file()
                && p.extension()
                    .is_some_and(|e| e == "js" || e == "mjs" || e == "cjs")
            {
                out.push(p);
            }
        }
    }
    out
}

/// The ep9 CLI programs: every `.js` file under its `tests/e2e`.
fn cli_programs() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for p in sorted_entries(dir) {
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|e| e == "js") {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(&cli_e2e_dir(), &mut out);
    out
}

#[derive(Debug, Default)]
struct Directives {
    exit: i32,
    stderr: Vec<String>,
    error_at: Option<String>,
    node_flags: Vec<String>,
}

/// The directives of `src` (the form of `crates/ep9_cli/tests/e2e.rs`).
fn directives(src: &str) -> Directives {
    let mut d = Directives::default();
    for line in src.lines() {
        let Some(rest) = line.strip_prefix("// ") else {
            break;
        };
        let Some((key, value)) = rest.split_once(':') else {
            continue;
        };
        let value = value.strip_prefix(' ').unwrap_or(value);
        match key {
            "exit" => d.exit = value.trim().parse().expect("exit: <number>"),
            "stderr" => d.stderr.push(value.to_string()),
            "error-at" => d.error_at = Some(value.trim().to_string()),
            "node-flag" => {
                let flag = value.trim();
                assert!(
                    NODE_FLAGS.contains(&flag),
                    "node-flag: {flag} is not one of {NODE_FLAGS:?}"
                );
                d.node_flags.push(flag.to_string());
            }
            _ => {}
        }
    }
    d
}

fn rel(p: &Path) -> String {
    p.strip_prefix(e2e_dir())
        .or_else(|_| p.strip_prefix(cli_e2e_dir()))
        .unwrap_or(p)
        .display()
        .to_string()
}

/// Runs `f` over `items` on a few threads; returns the failure texts.
fn par_check<T: Sync>(items: &[T], f: impl Fn(&T) -> Vec<String> + Sync) -> Vec<String> {
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism()
        .map_or(2, std::num::NonZero::get)
        .min(8);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(i) else { return };
                    let errs = f(item);
                    if !errs.is_empty() {
                        failures.lock().expect("lock").extend(errs);
                    }
                }
            });
        }
    });
    let mut f = failures.into_inner().expect("lock");
    f.sort();
    f
}

struct Output {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn run_ep9rt(args: &[&str], file: &Path) -> Output {
    let out = Command::new(env!("CARGO_BIN_EXE_ep9rt"))
        .args(args)
        .arg(file)
        .env_remove("EP9_RT_TRACE")
        .env_remove("EP9_RT_FAULT")
        .output()
        .expect("run ep9rt");
    Output {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// Runs `file` through ep9rt with `args`; the failures against its `.out` and directives.
fn check_run(file: &Path, mode: &str, args: &[&str]) -> Vec<String> {
    let src = std::fs::read_to_string(file).expect("read program");
    let d = directives(&src);
    let expected = std::fs::read_to_string(file.with_extension("out"))
        .unwrap_or_else(|_| panic!("{}: no .out file", rel(file)));
    let out = run_ep9rt(args, file);
    let name = format!("{} [{mode}]", rel(file));
    let mut errs = Vec::new();
    if out.code != Some(d.exit) {
        errs.push(format!(
            "{name}: exit {:?}, expected {}; stderr: {}",
            out.code, d.exit, out.stderr
        ));
    }
    if out.stdout != expected {
        errs.push(format!(
            "{name}: stdout differs\n--- expected\n{expected}--- got\n{}--- stderr\n{}",
            out.stdout, out.stderr
        ));
    }
    for want in &d.stderr {
        if !out.stderr.contains(want.as_str()) {
            errs.push(format!(
                "{name}: stderr does not contain {want:?}: {}",
                out.stderr
            ));
        }
    }
    if let Some(at) = &d.error_at {
        let first = out.stderr.lines().next().unwrap_or("");
        let want = format!("{}:{at}: ", file.display());
        if !first.starts_with(&want) {
            errs.push(format!(
                "{name}: first stderr line {first:?} does not start with {want:?}"
            ));
        }
    }
    for bad in ["panicked", "internal error", "heap verifier failed"] {
        if out.stderr.contains(bad) {
            errs.push(format!("{name}: stderr has {bad:?}: {}", out.stderr));
        }
    }
    errs
}

fn assert_all_pass(what: &str, files: &[PathBuf], args: &[&str], mode: &str) {
    let failures = par_check(files, |f| check_run(f, mode, args));
    assert!(
        failures.is_empty(),
        "{} of {} {what} failed:\n{}",
        failures.len(),
        files.len(),
        failures.join("\n")
    );
    println!("{} {what} passed [{mode}]", files.len());
}

/// T1.5, plain.
#[test]
fn programs_print_the_expected_output() {
    let files = programs();
    assert!(
        files.len() >= MIN_PROGRAMS,
        "{} programs, want at least {MIN_PROGRAMS}",
        files.len()
    );
    assert_all_pass("programs", &files, &[], "plain");
}

/// T1.5, with a collection before every allocation and the heap verifier.
#[test]
fn programs_pass_under_gc_stress() {
    assert_all_pass("programs", &programs(), &["--gc-stress"], "gc-stress");
}

/// T1.6: the ep9 CLI's programs through ep9rt. ep9rt also makes the web globals of map M4 W7
/// at the bootstrap, as data properties (`web/`: `TextEncoder`, `TextDecoder`, `URLSearchParams`,
/// `URL`, `URLPattern`); no CLI program reads them.
#[test]
fn ep9_cli_programs_give_the_same_results() {
    let files = cli_programs();
    assert!(
        files.len() >= MIN_CLI_PROGRAMS,
        "{} ep9 CLI programs, want at least {MIN_CLI_PROGRAMS}",
        files.len()
    );
    assert_all_pass("ep9 CLI programs", &files, &["--script"], "plain");
}

#[test]
fn expected_outputs_match_node() {
    let node = std::env::var("EP9_NODE").unwrap_or_else(|_| "node".into());
    let Ok(version) = Command::new(&node).arg("--version").output() else {
        println!("skip: node is not installed (set EP9_NODE to its path)");
        return;
    };
    let v = String::from_utf8_lossy(&version.stdout).trim().to_string();
    // The proof line of VC-RT-3 (plan PC-5): the node that checked the `.out` files.
    println!("node {v}");
    let major = |s: &str| {
        s.trim_start_matches('v')
            .split('.')
            .next()?
            .parse::<u32>()
            .ok()
    };
    let ci = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/ci.yml");
    let ci = std::fs::read_to_string(&ci).expect("read .github/workflows/ci.yml");
    let pin = match ci_node_pin(&ci) {
        Ok(pin) => pin,
        Err(e) => panic!("{e}"),
    };
    assert!(
        major(&v).is_some_and(|m| m >= pin),
        "node {v} is older than the CI pin {pin} (setup-node did not install it?)"
    );
    let driver = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/node_driver.cjs");
    let files = programs();
    let failures = par_check(&files, |file| {
        let src = std::fs::read_to_string(file).expect("read program");
        let d = directives(&src);
        let out = Command::new(&node)
            .args(&d.node_flags)
            .arg("--require")
            .arg(&driver)
            .arg(file)
            .output()
            .expect("run node");
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        let name = rel(file);
        let mut errs = Vec::new();
        if out.status.code() != Some(d.exit) {
            errs.push(format!(
                "{name}: node exit {:?}, directive {}; stderr: {stderr}",
                out.status.code(),
                d.exit
            ));
        }
        if d.exit == 0 && stdout.is_empty() {
            errs.push(format!("{name}: node prints nothing"));
        }
        let expected = std::fs::read_to_string(file.with_extension("out")).unwrap_or_default();
        if expected != stdout {
            // node's stdout, to copy into the `.out` file (no bless mode: the files are proven
            // on the VM, never written from a local node).
            errs.push(format!(
                "{name}: .out differs from node\n--- .out\n{expected}--- node\n{stdout}"
            ));
        }
        errs
    });
    assert!(
        failures.is_empty(),
        "node {v} disagrees with {} expectations:\n{}",
        failures.len(),
        failures.join("\n")
    );
    println!("node {v} agrees with all {} expectations", files.len());
}

/// Codex rt-s2 F3: a symbolic link runs in the format of the file it names, as in node (the
/// format is read at the real path): a `.cjs` link to an `.mjs` file is an ES module under
/// import and as the entry, and `require.resolve` gives the real path. git on Windows keeps a
/// link as a text file, so this test writes its files and the link itself (unix only). node
/// runs the same files when it is installed (as `expected_outputs_match_node`).
#[cfg(unix)]
#[test]
fn a_link_runs_in_the_format_of_its_target() {
    let dir = std::env::temp_dir().join(format!("ep9-rt-e2e-link-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("real")).expect("dirs");
    let write = |rel: &str, text: &str| std::fs::write(dir.join(rel), text).expect("a file");
    // `this` at the top level: undefined in an ES module, `module.exports` in CommonJS.
    write(
        "real/t.mjs",
        "print('t', typeof this);\nexport const k = 'esm';\n",
    );
    write(
        "main.mjs",
        "import { k } from './link.cjs';\nprint('main', k);\n",
    );
    write(
        "req.cjs",
        "print('resolve', require.resolve('./link.cjs').endsWith('t.mjs'));\n",
    );
    std::os::unix::fs::symlink("real/t.mjs", dir.join("link.cjs")).expect("a link");
    let cases = [
        ("main.mjs", "t undefined\nmain esm\n"),
        ("link.cjs", "t undefined\n"),
        ("req.cjs", "resolve true\n"),
    ];
    let node = std::env::var("EP9_NODE").unwrap_or_else(|_| "node".into());
    let driver = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/node_driver.cjs");
    let has_node = Command::new(&node).arg("--version").output().is_ok();
    let mut errs = Vec::new();
    for (file, want) in cases {
        let p = dir.join(file);
        let out = run_ep9rt(&[], &p);
        if out.code != Some(0) || out.stdout != want {
            errs.push(format!(
                "ep9rt {file}: exit {:?}, stdout {:?}, want {want:?}; stderr: {}",
                out.code, out.stdout, out.stderr
            ));
        }
        if has_node {
            let out = Command::new(&node)
                .arg("--require")
                .arg(&driver)
                .arg(&p)
                .output()
                .expect("run node");
            let stdout = String::from_utf8_lossy(&out.stdout);
            if out.status.code() != Some(0) || stdout != want {
                errs.push(format!(
                    "node {file}: exit {:?}, stdout {stdout:?}, want {want:?}; stderr: {}",
                    out.status.code(),
                    String::from_utf8_lossy(&out.stderr)
                ));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(errs.is_empty(), "{}", errs.join("\n"));
    if has_node {
        println!("ep9rt and node agree on the {} link cases", cases.len());
    } else {
        println!(
            "skip: node is not installed; ep9rt passed the {} link cases",
            cases.len()
        );
    }
}

/// Codex r1 #2 on map M4 W6 piece P2 EVT: `events.on` past many rings of its 2 queues (node's
/// FixedQueue), `tests/plain/events_on_rings.js`. Plain mode only: with `--gc-stress` (a
/// collection before each allocation) a backlog past one ring of 2047 items took 812 s in a
/// debug run (3100 events); `web/events_on_backlog.js` has the small cases in both modes. The
/// `.out` file is node's stdout; node runs the file too when it is installed.
#[test]
fn events_on_queues_past_many_rings() {
    plain_program_matches("events_on_rings.js");
}

/// The row "All of the 16-bit UTF-16 chars" of node's `test-url-pathtofileurl.js` (research 38
/// phase U4b), `tests/plain/url_path_all_chars.js`: with `--gc-stress` its 0x7FFF strings took
/// minutes in a debug run; `web/test-url-pathtofileurl.js` has the other rows in both modes.
#[test]
fn url_path_of_all_16_bit_chars() {
    plain_program_matches("url_path_all_chars.js");
}

/// Runs `tests/plain/<name>` in plain mode: exit 0 and its `.out` (node's stdout with the
/// preload); node runs the file too when it is installed.
fn plain_program_matches(name: &str) {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/plain")
        .join(name);
    let expected = std::fs::read_to_string(file.with_extension("out")).expect("read the .out");
    let out = run_ep9rt(&[], &file);
    assert!(
        out.code == Some(0) && out.stdout == expected,
        "ep9rt: exit {:?}\n--- expected\n{expected}--- got\n{}--- stderr\n{}",
        out.code,
        out.stdout,
        out.stderr
    );
    let node = std::env::var("EP9_NODE").unwrap_or_else(|_| "node".into());
    let driver = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/node_driver.cjs");
    let Ok(out) = Command::new(&node)
        .arg("--require")
        .arg(&driver)
        .arg(&file)
        .output()
    else {
        println!("skip: node is not installed; ep9rt gave the .out");
        return;
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.code() == Some(0) && stdout == expected,
        "node: exit {:?}\n--- .out\n{expected}--- node\n{stdout}--- stderr\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    println!("ep9rt and node agree on tests/plain/{name}");
}

#[test]
fn directive_parsing_and_the_program_walk() {
    let d = directives(
        "// exit: 1\n// stderr: a: b\n// error-at: 3:4\n// node-flag: --expose-gc\nprint(1);\n// exit: 9\n",
    );
    assert_eq!(d.exit, 1);
    assert_eq!(d.stderr, ["a: b"]);
    assert_eq!(d.error_at.as_deref(), Some("3:4"));
    assert_eq!(d.node_flags, ["--expose-gc"]);
    // A helper module under a group's subdirectory is not a program.
    let files = programs();
    let dir = e2e_dir();
    assert!(
        files
            .iter()
            .all(|f| f.parent().and_then(Path::parent) == Some(dir.as_path())),
        "{files:?}"
    );
    assert!(files.iter().all(|f| f.with_extension("out").is_file()));
}

/// The major of the first `node-version:` pin in ci.yml (the form of
/// `crates/ep9_cli/tests/e2e.rs`).
fn ci_node_pin(ci: &str) -> Result<u32, String> {
    let Some(raw) = ci
        .lines()
        .find_map(|l| l.trim().strip_prefix("node-version:"))
    else {
        return Err("ci.yml has no node-version pin line".into());
    };
    let v = raw.split(" #").next().unwrap_or_default().trim();
    let v = [('\'', '\''), ('"', '"')]
        .iter()
        .find_map(|&(a, b)| v.strip_prefix(a)?.strip_suffix(b))
        .unwrap_or(v);
    v.trim_start_matches('v')
        .split('.')
        .next()
        .and_then(|m| m.parse::<u32>().ok())
        .ok_or_else(|| format!("ci.yml node-version pin is not a number: {}", raw.trim()))
}

#[test]
fn ci_node_pin_parsing() {
    let pin = |v: &str| ci_node_pin(&format!("jobs:\n  steps:\n          node-version: {v}\n"));
    assert_eq!(pin("'24.22.1'"), Ok(24));
    assert_eq!(pin("24.22.1"), Ok(24));
    assert_eq!(
        pin("${{ matrix.node }}"),
        Err("ci.yml node-version pin is not a number: ${{ matrix.node }}".into())
    );
    assert_eq!(
        ci_node_pin("jobs:\n  build: {}\n"),
        Err("ci.yml has no node-version pin line".into())
    );
}
