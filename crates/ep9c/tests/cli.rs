//! The `ep9c` binary (a1-design.md section 10, step S2): build, inspect, exit codes, equal bytes
//! on 2 builds of one input, no string compile, and the warning rule of section 4.1 (6 cases;
//! an override alone gives no line). The A1 invalidation rows that name ep9c
//! (`expectations/a1-invalidation.txt`: I5, I9, E10) are the `inv_` functions here; the meta-test
//! `a1_rows_that_name_ep9c_have_tests` ties the two together.
//!
//! The binary's tree state is its own build's (`ep9c::FRESHNESS`, the same build step as this
//! test), so the tests that run it read the state and assert the rule's result for it: they
//! pass on a clean, a dirty and a no-git tree.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use ep9_bytecode::{CodeKind, CompiledUnit};
use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_unit::HostInfo;
use ep9_unit::bunit::{self, Opened};
use ep9c::{EXIT_COMPILE, EXIT_OK, EXIT_USAGE, Tree, warning};

const SMALL: &str = "var x = 1;\nfunction add(a, b) { return a + b; }\nprint(add(x, 2));\n";
const MODULE: &str = "export const a = 1;\nexport function f() { return a; }\n";

/// A new empty directory under cargo's temp dir for integration tests (never `/tmp`).
fn fresh_dir(name: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "ep9c-{name}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn ep9c(args: &[&str], cwd: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ep9c"))
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("ep9c runs")
}

fn code(o: &Output) -> u8 {
    o.status.code().expect("an exit code") as u8
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// The stderr lines of `o` that are not the warning line of this build.
fn other_stderr_lines(o: &Output) -> Vec<String> {
    let warn = this_build_warning();
    stderr(o)
        .lines()
        .filter(|l| Some(*l) != warn)
        .map(str::to_string)
        .collect()
}

/// The warning line that this build of `ep9c build` prints, by the rule, for its own tree state.
fn this_build_warning() -> Option<&'static str> {
    warning(&ep9c::tree(), ep9_unit::snapshot::build_id_is_pinned())
}

/// The compile of `text` as `ep9` makes it (source embedded, build id 0).
fn compiled(text: &str, opts: SourceOpts) -> CompiledUnit {
    ep9_frontend::compile(text, opts, CompileOptions::default())
        .expect("compiles")
        .into_inner()
}

/// `opened` is `compiled` (the build id apart), with the same content hash (a1-design.md 3.5).
fn assert_same_unit(opened: &CompiledUnit, compiled: &CompiledUnit) {
    let mut o = opened.clone();
    o.header.engine_build_id = compiled.header.engine_build_id;
    assert!(
        o == *compiled,
        "the opened unit differs from the compiled unit"
    );
    assert_eq!(opened.content_hash(), compiled.content_hash());
}

/// Builds `text` (the file `name`) with `flags` into `<dir>/out.ep9u`; the unit bytes.
fn build(dir: &Path, name: &str, text: &[u8], flags: &[&str]) -> Vec<u8> {
    fs::write(dir.join(name), text).unwrap();
    let mut args = vec!["build", "--bytecode", name];
    args.extend_from_slice(flags);
    args.extend_from_slice(&["-o", "out.ep9u"]);
    let o = ep9c(&args, dir);
    assert_eq!(code(&o), EXIT_OK, "{}", stderr(&o));
    assert!(other_stderr_lines(&o).is_empty(), "{}", stderr(&o));
    assert!(stdout(&o).is_empty());
    fs::read(dir.join("out.ep9u")).unwrap()
}

/// The unit of `bytes` opened on this host: it must give Load.
fn open_load(bytes: &[u8]) -> CompiledUnit {
    match bunit::open(bytes, &HostInfo::current()) {
        Opened::Load(u) => u.into_inner(),
        other => panic!("want load, got {}", other.outcome_name()),
    }
}

// ---- build and open ------------------------------------------------------------------------

/// An `ep9c` build of a small file opens with `ep9_unit` as Load (this host, this build), and
/// the unit is the one `ep9` compiles from the file (a1-design.md 3.5, 4.3).
#[test]
fn a_built_unit_opens_as_load_and_equals_the_compiled_unit() {
    let dir = fresh_dir("load");
    let bytes = build(&dir, "a.js", SMALL.as_bytes(), &[]);
    assert_eq!(
        ep9_unit::check(&bytes, &HostInfo::current()),
        ep9_unit::Outcome::Load
    );
    let u = open_load(&bytes);
    assert_eq!(u.header.engine_build_id, ep9_unit::ENGINE_BUILD_ID);
    assert_same_unit(&u, &compiled(SMALL, SourceOpts::script(Strictness::Sloppy)));
    // The header's source flags are the unit's: a sloppy script.
    let h = ep9_unit::UnitHeader::decode(&bytes).unwrap();
    assert_eq!(h.source_flags, CodeKind::Script as u32);
    assert_eq!(h.engine_build_id, ep9_unit::ENGINE_BUILD_ID);
}

/// The goal: `.mjs` is a module, any other name a script; `--module` and `--script` win;
/// `--strict` makes a script strict.
#[test]
fn the_goal_comes_from_the_flags_then_the_extension() {
    let dir = fresh_dir("goal");
    let module = SourceOpts::module();
    let u = open_load(&build(&dir, "m.mjs", MODULE.as_bytes(), &[]));
    assert_eq!(u.header.code_kind, CodeKind::Module);
    assert_same_unit(&u, &compiled(MODULE, module));
    let u = open_load(&build(&dir, "m.js", MODULE.as_bytes(), &["--module"]));
    assert_same_unit(&u, &compiled(MODULE, module));
    let u = open_load(&build(&dir, "s.mjs", SMALL.as_bytes(), &["--script"]));
    assert_eq!(u.header.code_kind, CodeKind::Script);
    assert!(!u.header.strict);
    let u = open_load(&build(&dir, "s.js", SMALL.as_bytes(), &["--strict"]));
    assert!(u.header.strict);
    assert_same_unit(&u, &compiled(SMALL, SourceOpts::script(Strictness::Strict)));
    // A file that is only a module fails as a script.
    fs::write(dir.join("e.js"), MODULE).unwrap();
    let o = ep9c(&["build", "--bytecode", "e.js", "-o", "e.ep9u"], &dir);
    assert_eq!(code(&o), EXIT_COMPILE, "{}", stderr(&o));
}

/// TypeScript files: the unit is the one that `ep9 run` compiles from the file, with the text of the file
/// beside it. The types are taken out, not checked. `--set-class-fields` is the other option of a project.
#[test]
fn a_typescript_file_gives_the_unit_of_ep9_run() {
    use ep9_bytecode::TsFlags;
    let dir = fresh_dir("typescript");
    let text = "type N = number;\nexport class A<T> { v: T; constructor(v: T) { this.v = v; } }\n\
                export const a: A<N> = new A<N>('not a number');\nawait a;\n";
    let want = |define| {
        let flags = TsFlags {
            use_define_for_class_fields: define,
            ..TsFlags::DEFAULT
        };
        let options = CompileOptions::default();
        ep9_frontend::compile_typescript(text, ep9_frontend::Goal::Module, flags, options)
            .expect("compiles")
            .into_inner()
    };
    for (name, flags, define) in [
        ("a.ts", &["--module"][..], true),
        ("a.mts", &[], true),
        ("b.mts", &["--set-class-fields"], false),
    ] {
        let bytes = build(&dir, name, text.as_bytes(), flags);
        let (opened, from) = bunit::open_with_text(&bytes, &HostInfo::current());
        assert_eq!((opened.outcome_name(), from), ("load", text), "{name}");
        assert_same_unit(&open_load(&bytes), &want(define));
    }
    // The error has the place in the file.
    fs::write(dir.join("e.mts"), "let a: number = 1;\nlet b: = 2;\n").unwrap();
    let o = ep9c(&["build", "--bytecode", "e.mts", "-o", "e.ep9u"], &dir);
    assert_eq!(code(&o), EXIT_COMPILE, "{}", stderr(&o));
    let lines = other_stderr_lines(&o);
    assert!(
        lines[0].starts_with("e.mts:2:8: SyntaxError: "),
        "{lines:?}"
    );
}

/// Two builds of one input give equal bytes, with `-o` and with `--out-dir` (H2 determinism;
/// the G13 build and CI build the same unit).
#[test]
fn two_builds_of_one_input_give_equal_bytes() {
    let dir = fresh_dir("same");
    let a = build(&dir, "a.js", SMALL.as_bytes(), &[]);
    let b = build(&dir, "a.js", SMALL.as_bytes(), &[]);
    assert_eq!(a, b);
    fs::write(dir.join("m.mjs"), MODULE).unwrap();
    let o = ep9c(
        &["build", "--bytecode", "a.js", "m.mjs", "--out-dir", "units"],
        &dir,
    );
    assert_eq!(code(&o), EXIT_OK, "{}", stderr(&o));
    assert_eq!(fs::read(dir.join("units/a.ep9u")).unwrap(), a);
    let m = fs::read(dir.join("units/m.ep9u")).unwrap();
    assert_eq!(m, build(&dir, "m.mjs", MODULE.as_bytes(), &[]));
    // No temp file is left beside a unit.
    let names: BTreeSet<String> = fs::read_dir(dir.join("units"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, BTreeSet::from(["a.ep9u".into(), "m.ep9u".into()]));
}

// ---- inspect -------------------------------------------------------------------------------

#[test]
fn inspect_prints_the_outcome_header_sections_and_functions() {
    let dir = fresh_dir("inspect");
    let bytes = build(&dir, "a.js", SMALL.as_bytes(), &[]);
    let o = ep9c(&["inspect", "out.ep9u"], &dir);
    assert_eq!(code(&o), EXIT_OK, "{}", stderr(&o));
    assert!(stderr(&o).is_empty(), "inspect never warns: {}", stderr(&o));
    let text = stdout(&o);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "unit: out.ep9u");
    assert_eq!(lines[1], "outcome: load");
    assert_eq!(lines[2], "verdict: loaded");
    assert!(lines.contains(&format!("size: {} bytes", bytes.len()).as_str()));
    let id = ep9_bytecode::sha256::to_hex(&ep9_unit::ENGINE_BUILD_ID);
    assert!(
        lines.contains(&format!("build id: {id}").as_str()),
        "{text}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("container: version 4, 2 sections, content hash "))
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("versions: bytecode_abi "))
    );
    assert!(
        lines.contains(&"source flags: script sloppy (0x0)"),
        "{text}"
    );
    let sections: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|l| l.starts_with("section "))
        .collect();
    assert_eq!(sections.len(), 2, "{text}");
    assert!(sections[0].starts_with("section bytecode offset "));
    assert!(sections[1].starts_with("section source offset "));
    assert!(sections[1].ends_with(&format!(" size {}", SMALL.len())));
    let n = compiled(SMALL, SourceOpts::script(Strictness::Sloppy))
        .functions
        .len();
    assert_eq!(*lines.last().unwrap(), format!("functions: {n}"));
    assert!(!text.contains("(this engine:"), "{text}");
}

/// A stale unit: one written by another engine build is SOURCE (H35 S4 step 3, row E1), and one
/// whose header names another frame version is NATIVE-N/A (step 4 on a unit with no text
/// section, a1-design.md 4.3). Both still load (exit 0); the field that differs names this
/// engine's value.
#[test]
fn inspect_of_a_unit_of_another_build_says_source_or_native_na() {
    let dir = fresh_dir("inspect-stale");
    let unit = ep9_frontend::compile(
        SMALL,
        SourceOpts::script(Strictness::Sloppy),
        CompileOptions::default(),
    )
    .unwrap();
    let here = HostInfo::current();
    let mut other_build = here;
    other_build.engine_build_id = *b"another-ep9-bld!";
    let mut other_frame = here;
    other_frame.versions.frame += 1;
    for (name, host, outcome, verdict, differs) in [
        (
            "build.ep9u",
            other_build,
            "source",
            "source: built for another engine build".to_string(),
            format!(
                "build id: {} (this engine: {})",
                ep9_bytecode::sha256::to_hex(b"another-ep9-bld!"),
                ep9_bytecode::sha256::to_hex(&here.engine_build_id)
            ),
        ),
        (
            "frame.ep9u",
            other_frame,
            "native-n/a",
            format!(
                "bytecode: frame version {}, this engine has {}",
                here.versions.frame + 1,
                here.versions.frame
            ),
            format!(
                "frame {} (this engine: {})",
                here.versions.frame + 1,
                here.versions.frame
            ),
        ),
    ] {
        let bytes = ep9_unit::blob::write_unit(&unit, SMALL, &host).unwrap();
        fs::write(dir.join(name), &bytes).unwrap();
        let o = ep9c(&["inspect", name], &dir);
        assert_eq!(code(&o), EXIT_OK, "{name}: {}", stdout(&o));
        let text = stdout(&o);
        assert!(text.contains(&format!("\noutcome: {outcome}\n")), "{text}");
        assert!(text.contains(&format!("\nverdict: {verdict}\n")), "{text}");
        assert!(text.contains(&differs), "{text}");
        let n = unit.functions.len();
        assert!(text.ends_with(&format!("\nfunctions: {n}\n")), "{text}");
    }
}

/// A unit that does not load (one flipped byte: the content hash) is exit 1 with the reason; a
/// file that cannot be read is exit 2.
#[test]
fn inspect_of_a_bad_unit_is_exit_1_and_of_no_file_exit_2() {
    let dir = fresh_dir("inspect-bad");
    let mut bytes = build(&dir, "a.js", SMALL.as_bytes(), &[]);
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    fs::write(dir.join("bad.ep9u"), &bytes).unwrap();
    let o = ep9c(&["inspect", "bad.ep9u"], &dir);
    assert_eq!(code(&o), EXIT_COMPILE, "{}", stdout(&o));
    let text = stdout(&o);
    assert!(text.contains("\noutcome: load-error\n"), "{text}");
    assert!(text.contains("\nverdict: load error: "), "{text}");
    assert!(text.contains("\nerror: "), "{text}");
    fs::write(dir.join("short.ep9u"), b"not a unit").unwrap();
    let o = ep9c(&["inspect", "short.ep9u"], &dir);
    assert_eq!(code(&o), EXIT_COMPILE);
    assert!(stdout(&o).contains("\nheader: "), "{}", stdout(&o));
    let o = ep9c(&["inspect", "missing.ep9u"], &dir);
    assert_eq!(code(&o), EXIT_USAGE);
    assert!(
        stderr(&o).contains("cannot read missing.ep9u"),
        "{}",
        stderr(&o)
    );
}

// ---- exit codes ----------------------------------------------------------------------------

/// A compile error is exit 1 with the line `ep9` prints for the file; no unit is written.
#[test]
fn a_compile_error_is_exit_1_with_the_ep9_text() {
    let dir = fresh_dir("syntax");
    fs::write(dir.join("bad.js"), "var x = ;\n").unwrap();
    let o = ep9c(&["build", "--bytecode", "bad.js", "-o", "bad.ep9u"], &dir);
    assert_eq!(code(&o), EXIT_COMPILE, "{}", stderr(&o));
    let lines = other_stderr_lines(&o);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("bad.js:1:"), "{lines:?}");
    assert!(lines[0].contains(": SyntaxError: "), "{lines:?}");
    assert!(!dir.join("bad.ep9u").exists());
    // With more files, the good one is still written and the status is the worst one.
    fs::write(dir.join("good.js"), SMALL).unwrap();
    let o = ep9c(
        &["build", "--bytecode", "bad.js", "good.js", "--out-dir", "u"],
        &dir,
    );
    assert_eq!(code(&o), EXIT_COMPILE);
    assert!(dir.join("u/good.ep9u").exists());
    assert!(!dir.join("u/bad.ep9u").exists());
}

#[test]
fn usage_errors_are_exit_2() {
    let dir = fresh_dir("usage");
    fs::write(dir.join("a.js"), SMALL).unwrap();
    fs::write(dir.join("b.js"), SMALL).unwrap();
    fs::create_dir_all(dir.join("x")).unwrap();
    fs::write(dir.join("x/a.js"), SMALL).unwrap();
    fs::create_dir_all(dir.join("y")).unwrap();
    fs::write(dir.join("y/A.js"), SMALL).unwrap();
    let cases: &[&[&str]] = &[
        &[],
        &["frobnicate"],
        &["build", "a.js", "-o", "a.ep9u"],
        &["build", "--bytecode", "-o", "a.ep9u"],
        &["build", "--bytecode", "a.js"],
        &["build", "--bytecode", "a.js", "b.js", "-o", "a.ep9u"],
        &[
            "build",
            "--bytecode",
            "a.js",
            "-o",
            "a.ep9u",
            "--out-dir",
            "u",
        ],
        &[
            "build",
            "--bytecode",
            "a.js",
            "--module",
            "--script",
            "-o",
            "a.ep9u",
        ],
        &["build", "--bytecode", "a.js", "--opt", "-o", "a.ep9u"],
        &["build", "--bytecode", "a.js", "-o"],
        &["build", "--bytecode", "a.js", "x/a.js", "--out-dir", "u"],
        // Unit names that differ only in case: one file where names ignore case (Codex round 1
        // on PR-B, F2), so a usage error on every host.
        &["build", "--bytecode", "a.js", "y/A.js", "--out-dir", "u"],
        // `--facts` is for the choice of native code.
        &[
            "build",
            "--bytecode",
            "a.js",
            "--facts",
            "a.js",
            "-o",
            "a.ep9u",
        ],
        &["build", "--baseline", "a.js", "-o", "a.ep9u", "--facts"],
        &["inspect"],
        &["inspect", "a.ep9u", "b.ep9u"],
    ];
    for args in cases {
        let o = ep9c(args, &dir);
        assert_eq!(code(&o), EXIT_USAGE, "{args:?}: {}", stderr(&o));
        assert!(stderr(&o).contains("usage: ep9c build"), "{args:?}");
        assert!(stdout(&o).is_empty(), "{args:?}");
    }
    // A `--facts` file that is not there, and one that is no file of facts: before any unit is written.
    for (file, why) in [
        ("none.facts", "cannot read none.facts: "),
        ("a.js", "a.js: no facts of a run: "),
    ] {
        let o = ep9c(
            &[
                "build",
                "--baseline",
                "a.js",
                "--facts",
                file,
                "-o",
                "a.ep9u",
            ],
            &dir,
        );
        assert_eq!(code(&o), EXIT_USAGE, "{}", stderr(&o));
        assert!(stderr(&o).contains(why), "{}", stderr(&o));
    }
    assert!(!dir.join("a.ep9u").exists());
    assert!(!dir.join("u").exists());
    let o = ep9c(
        &["build", "--bytecode", "a.js", "y/A.js", "--out-dir", "u"],
        &dir,
    );
    assert!(
        stderr(&o).contains("build: a.js and y/A.js would both write "),
        "{}",
        stderr(&o)
    );
    let o = ep9c(&["--help"], &dir);
    assert_eq!(code(&o), EXIT_OK);
    assert!(stdout(&o).starts_with("usage: ep9c build"));
}

/// `--facts` takes a file with the snapshots of more units. With no snapshot of the text the build says so
/// and gives the unit of a build with no facts.
#[test]
fn facts_of_other_files_give_a_warning() {
    use ep9_facts::{BinaryHint, FactHeader, FactSnapshot, FactSource, SlotFacts};
    let dir = fresh_dir("facts");
    fs::write(dir.join("a.js"), SMALL).unwrap();
    let of = |hash| {
        let mut s = FactSnapshot::new(FactHeader {
            bytecode_abi: ep9_bytecode::ABI_VERSION,
            unit_hash: [hash; 32],
            source: FactSource::Runtime,
        });
        s.insert(0, 0, SlotFacts::BinaryOp(BinaryHint::INT32))
            .unwrap();
        s
    };
    fs::write(
        dir.join("f.facts"),
        ep9_facts::encode_set(&[of(2), of(1)]).unwrap(),
    )
    .unwrap();
    let plain = ep9c(&["build", "--baseline", "a.js", "-o", "plain.ep9u"], &dir);
    assert_eq!(code(&plain), EXIT_OK, "{}", stderr(&plain));
    let o = ep9c(
        &[
            "build",
            "--baseline",
            "a.js",
            "--facts",
            "f.facts",
            "-o",
            "a.ep9u",
        ],
        &dir,
    );
    assert_eq!(code(&o), EXIT_OK, "{}", stderr(&o));
    assert!(
        stderr(&o).contains("warning: a.js: --facts not used: "),
        "{}",
        stderr(&o)
    );
    let read = |name| fs::read(dir.join(name)).unwrap();
    assert_eq!(read("a.ep9u"), read("plain.ep9u"));
}

/// A command-line argument that is not UTF-8 (a Unix file name can be any bytes) is a usage
/// error, exit 2, and not a panic (Codex round 1 on PR-B, F5).
#[cfg(unix)]
#[test]
fn an_argument_that_is_not_utf8_is_exit_2() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let dir = fresh_dir("argv");
    fs::write(dir.join("a.js"), SMALL).unwrap();
    let cases: [&[&OsStr]; 3] = [
        &[OsStr::new("inspect"), OsStr::from_bytes(b"\xff.ep9u")],
        &[
            OsStr::new("build"),
            OsStr::new("--bytecode"),
            OsStr::from_bytes(b"\xff.js"),
            OsStr::new("-o"),
            OsStr::new("a.ep9u"),
        ],
        &[
            OsStr::new("build"),
            OsStr::new("--bytecode"),
            OsStr::new("a.js"),
            OsStr::new("-o"),
            OsStr::from_bytes(b"\xff.ep9u"),
        ],
    ];
    for args in cases {
        let o = Command::new(env!("CARGO_BIN_EXE_ep9c"))
            .args(args)
            .current_dir(&dir)
            .output()
            .expect("ep9c runs");
        let err = stderr(&o);
        assert_eq!(code(&o), EXIT_USAGE, "{args:?}: {err}");
        assert!(
            err.starts_with("ep9c: an argument is not UTF-8: "),
            "{args:?}: {err}"
        );
        assert!(err.contains("usage: ep9c build"), "{args:?}: {err}");
        assert!(!err.contains("panicked"), "{args:?}: {err}");
        assert!(stdout(&o).is_empty(), "{args:?}");
    }
    let left: BTreeSet<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, BTreeSet::from(["a.js".to_string()]));
}

/// A missing input and an output that cannot be written are I/O errors: exit 2, no unit and no
/// temp file left.
#[test]
fn io_errors_are_exit_2() {
    let dir = fresh_dir("io");
    let o = ep9c(&["build", "--bytecode", "none.js", "-o", "a.ep9u"], &dir);
    assert_eq!(code(&o), EXIT_USAGE);
    assert!(other_stderr_lines(&o)[0].starts_with("ep9c: cannot read none.js: "));
    fs::write(dir.join("a.js"), SMALL).unwrap();
    let o = ep9c(
        &["build", "--bytecode", "a.js", "-o", "no/such/dir/a.ep9u"],
        &dir,
    );
    assert_eq!(code(&o), EXIT_USAGE, "{}", stderr(&o));
    assert!(other_stderr_lines(&o)[0].starts_with("ep9c: cannot write "));
    let left: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, ["a.js"], "{left:?}");
}

/// Row I5: a file that is not UTF-8 gives no unit and exit 2 (the `ep9` line for it).
#[test]
fn inv_i5_not_utf8() {
    let dir = fresh_dir("i5");
    fs::write(dir.join("a.js"), b"var s = '\xff\xfe';\n").unwrap();
    let o = ep9c(&["build", "--bytecode", "a.js", "-o", "a.ep9u"], &dir);
    assert_eq!(code(&o), EXIT_USAGE, "{}", stderr(&o));
    assert_eq!(
        other_stderr_lines(&o),
        ["ep9c: a.js: the file is not valid UTF-8"]
    );
    assert!(!dir.join("a.ep9u").exists());
}

/// The files of `ep9_tier` that this crate includes (`#[path]`): the numbers of the VM for the translator.
const OF_THE_TIER: [&str; 2] = ["facts.rs", "steps.rs"];

/// The lines of the source that name `ep9_vm`, and the functions of `Cx` that it calls: numbers of the VM
/// and facts of a compiled function. None runs JS or takes an isolate.
const VM_FACTS: &[(&str, &str)] = &[
    ("native.rs", "use ep9_vm::{Cx, layout};"),
    ("facts.rs", "use ep9_vm::Value;"),
    ("facts.rs", "use ep9_vm::layout;"),
    ("facts.rs", "name_load: ep9_vm::tier::STUB_OP_NAME_LOAD,"),
    ("facts.rs", "name_bit: ep9_vm::tier::KEYED_NAME_BIT,"),
    ("steps.rs", "use ep9_vm::layout;"),
    ("native.rs", "Cx::unit_function_digests"),
    ("native.rs", "Cx::unit_function_flags"),
    ("links.rs", "use ep9_vm::{Cx, layout};"),
    ("links.rs", "Cx::unit_function_flags"),
    ("opt.rs", "use ep9_vm::Cx;"),
    ("opt.rs", "Cx::unit_function_flags"),
    ("links.rs", "use ep9_vm::{Cx, layout};"),
    ("links.rs", "Cx::unit_function_flags"),
];

/// Row I9 (07:141; 13:246): `ep9c` never compiles an eval or `Function()` string. (1) In the
/// source of the crate the one compile call of a text is the file entry `ep9_frontend::compile` in
/// `src/build.rs` (`src/opt.rs` compiles the bytecode of that unit with `ep9_opt::compile`, and takes no
/// text); no string compile entry, no run-time compile hook and no isolate is named, and the
/// VM is named only for the facts of the writer of native code ([`VM_FACTS`]).
/// (2) A file that calls `eval` and `Function` builds to the unit of the file alone: a script
/// unit with the functions of the file, equal to the compile of the file.
#[test]
fn inv_i9_strings_stay_out() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut compile_calls = Vec::new();
    let own = fs::read_dir(&src).unwrap().map(|e| e.unwrap().path());
    let tier = src.join("../../ep9_tier/src");
    for p in own.chain(OF_THE_TIER.map(|name| tier.join(name))) {
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        let text = fs::read_to_string(&p).unwrap();
        let text = text.split("#[cfg(test)]").next().unwrap();
        for (i, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap();
            for word in [
                "compile_eval",
                "compile_function_ctor",
                "compile_script_with_completion",
                "eval_source_text",
                "EvalContext",
                "FunctionCtorKind",
                "CompilerHooks",
                "Isolate",
            ] {
                assert!(!code.contains(word), "src/{name}:{}: {word}", i + 1);
            }
            let allowed = |c: &str| VM_FACTS.contains(&(name.as_str(), c));
            if code.contains("ep9_vm") {
                assert!(allowed(code.trim()), "src/{name}:{}: ep9_vm", i + 1);
            }
            for (at, _) in code.match_indices("Cx::") {
                let call = &code[at..];
                let end = call.find('(').unwrap_or(call.len());
                assert!(allowed(&call[..end]), "src/{name}:{}: {call}", i + 1);
            }
            // `ep9_opt::compile` takes bytecode.
            let of_bytecode = |at: usize| name == "opt.rs" && code[..at].ends_with("ep9_opt::");
            compile_calls.extend(
                code.match_indices("compile(")
                    .filter(|&(at, _)| !of_bytecode(at))
                    .map(|(at, _)| format!("src/{name}:{}:{}", i + 1, &code[..at])),
            );
        }
    }
    assert_eq!(compile_calls.len(), 1, "{compile_calls:?}");
    assert!(
        compile_calls[0].starts_with("src/build.rs:")
            && compile_calls[0].ends_with("ep9_frontend::"),
        "{compile_calls:?}"
    );

    let text = "var a = eval('1 + 1');\nvar f = Function('x', 'return x * 2');\n\
                var g = new Function('return 3');\nprint(a, f(2), g());\n";
    let dir = fresh_dir("i9");
    let u = open_load(&build(&dir, "a.js", text.as_bytes(), &[]));
    assert_eq!(u.header.code_kind, CodeKind::Script);
    assert_same_unit(&u, &compiled(text, SourceOpts::script(Strictness::Sloppy)));
}

// ---- the warning rule (a1-design.md 4.1; rows E4, E10) --------------------------------------

/// The 6 cases: 3 tree states, the build id pinned or not.
#[test]
fn the_warning_rule_has_6_cases() {
    let clean = Tree::Clean {
        commit: "0123456789abcdef0123456789abcdef01234567".into(),
    };
    let dirty = warning(&Tree::Dirty, true).expect("dirty warns");
    let unpinned = warning(&clean, false).expect("unpinned warns");
    assert_ne!(dirty, unpinned);
    for (tree, pinned, want) in [
        (&clean, true, None),
        (&clean, false, Some(unpinned)),
        (&Tree::Dirty, true, Some(dirty)),
        (&Tree::Dirty, false, Some(dirty)),
        (&Tree::Unknown, true, None),
        (&Tree::Unknown, false, Some(unpinned)),
    ] {
        assert_eq!(warning(tree, pinned), want, "{tree:?} pinned {pinned}");
    }
    for w in [dirty, unpinned] {
        assert!(w.starts_with("ep9c: warning: ") && !w.contains('\n'), "{w}");
    }
}

/// Row E10, the ep9c half: an `EP9_BUILD_ID` override is pinned (the builder's word, decision
/// SB10), so on a tree that is not dirty it gives no line; a dirty tree still warns.
#[test]
fn inv_e10_override_build_off() {
    let override_pinned = true;
    for tree in [
        Tree::Clean {
            commit: "89abcdef0123456789abcdef0123456789abcdef".into(),
        },
        Tree::Unknown,
    ] {
        assert_eq!(warning(&tree, override_pinned), None, "{tree:?}");
    }
    assert!(warning(&Tree::Dirty, override_pinned).is_some());
}

/// The binary applies the rule to its own tree state ([`ep9c::FRESHNESS`]): `ep9c build` prints
/// the rule's line once (also for 2 files), and nothing else when it succeeds. The line of a
/// dirty tree, a clean tree and a tree with no git each give their row of the 6 cases.
#[test]
fn a_build_warns_by_its_own_tree_state() {
    let tree = ep9c::tree();
    match ep9c::FRESHNESS.split(' ').collect::<Vec<_>>().as_slice() {
        ["commit", c, "clean"] => assert_eq!(
            tree,
            Tree::Clean {
                commit: c.to_string()
            }
        ),
        ["commit", _, "dirty"] => assert_eq!(tree, Tree::Dirty),
        ["commit", "unknown"] => assert_eq!(tree, Tree::Unknown),
        other => panic!("not a freshness line: {other:?}"),
    }
    let dir = fresh_dir("warn");
    fs::write(dir.join("a.js"), SMALL).unwrap();
    fs::write(dir.join("b.js"), SMALL).unwrap();
    let o = ep9c(
        &["build", "--bytecode", "a.js", "b.js", "--out-dir", "u"],
        &dir,
    );
    assert_eq!(code(&o), EXIT_OK, "{}", stderr(&o));
    let want: Vec<String> = this_build_warning()
        .into_iter()
        .map(str::to_string)
        .collect();
    let got: Vec<String> = stderr(&o).lines().map(str::to_string).collect();
    assert_eq!(got, want, "freshness line {:?}", ep9c::FRESHNESS);
    println!(
        "tree state of this build: {} (warning line: {})",
        ep9c::FRESHNESS,
        if want.is_empty() { "none" } else { "one" }
    );
}

// ---- the A1 list ---------------------------------------------------------------------------

/// The rows of `expectations/a1-invalidation.txt` that name ep9c in their place column and the
/// `inv_` functions of this crate's tests are the same set (the ep9_unit meta-test form,
/// `crates/ep9_unit/tests/invalidation.rs`).
#[test]
fn a1_rows_that_name_ep9c_have_tests() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let list = fs::read_to_string(root.join("expectations/a1-invalidation.txt"))
        .unwrap()
        .replace("\r\n", "\n");
    let mut listed = BTreeSet::new();
    for l in list
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
    {
        let cols: Vec<&str> = l.split(" | ").collect();
        assert_eq!(cols.len(), 6, "6 columns: {l}");
        if cols[5].split(' ').any(|p| p == "ep9c") {
            listed.insert(cols[4].to_string());
        }
    }
    let mut found = BTreeSet::new();
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    for e in fs::read_dir(&tests).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_none_or(|x| x != "rs") {
            continue;
        }
        for line in fs::read_to_string(&p).unwrap().lines() {
            if let Some(rest) = line.trim_start().strip_prefix("fn inv_") {
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                found.insert(format!("inv_{name}"));
            }
        }
    }
    assert_eq!(
        listed,
        BTreeSet::from([
            "inv_e10_override_build_off".to_string(),
            "inv_i5_not_utf8".to_string(),
            "inv_i9_strings_stay_out".to_string(),
        ])
    );
    assert_eq!(
        found, listed,
        "rows that name ep9c and the inv_ tests of crates/ep9c/tests"
    );
}

// ---- link and facts (ep9_aot) ---------------------------------------------------------------------

/// The entry, a file that it imports, and a module that is no file: a program of 2 units.
const ENTRY: &str = "import { P } from './p.mjs'; import { x } from 'outside';
let t = 0; for (let i = 0; i < 9; i++) t += new P(i).twice(); print(t, x);\n";
const PART: &str =
    "export class P { constructor(v) { this.v = v; } twice() { return this.v * 2; } }\n";

fn linked(dir: &Path, flags: &[&str]) -> (Output, Vec<u8>) {
    fs::write(dir.join("main.mjs"), ENTRY).unwrap();
    fs::write(dir.join("p.mjs"), PART).unwrap();
    let mut args = vec!["link", "main.mjs", "-o", "out.facts"];
    args.extend(flags);
    let o = ep9c(&args, dir);
    let bytes = fs::read(dir.join("out.facts")).unwrap_or_default();
    (o, bytes)
}

#[test]
fn link_writes_the_facts_of_each_unit_and_facts_prints_them() {
    let dir = fresh_dir("link");
    let (o, bytes) = linked(&dir, &[]);
    assert_eq!(code(&o), EXIT_OK, "{}", stderr(&o));
    assert!(
        stderr(&o).starts_with("ep9c: link: 2 units, "),
        "{}",
        stderr(&o)
    );
    assert!(!stderr(&o).contains("stopped"), "{}", stderr(&o));
    // Two builds give the same bytes.
    assert_eq!(linked(&dir, &[]).1, bytes);
    let sets = ep9_facts::decode_set(&bytes).expect("a facts file");
    // The facts name the units by the hash that a run of the file gives them.
    let host = HostInfo::current();
    for (name, text) in [("main.mjs", ENTRY), ("p.mjs", PART)] {
        let unit = build_unit(name, text, &host);
        let one = sets
            .iter()
            .find(|s| s.header().unit_hash == unit.content_hash());
        let (facts, dropped) = one
            .expect("the facts of the file")
            .clone()
            .validate(&unit)
            .unwrap();
        assert!(
            !facts.is_empty() && dropped.is_empty(),
            "{name}: {dropped:?}"
        );
    }
    let text = stdout(&ep9c(&["facts", "out.facts"], &dir));
    for want in ["source hinted", "own-field 0", "BinaryOp"] {
        assert!(text.contains(want), "{want}: {text}");
    }
    // The unit file of the entry gives the same facts as its source.
    let o = ep9c(
        &["build", "--bytecode", "main.mjs", "-o", "main.ep9u"],
        &dir,
    );
    assert_eq!(code(&o), EXIT_OK, "{}", stderr(&o));
    let o = ep9c(&["link", "main.ep9u", "-o", "unit.facts"], &dir);
    assert_eq!(code(&o), EXIT_OK, "{}", stderr(&o));
    assert_eq!(std::fs::read(dir.join("unit.facts")).unwrap(), bytes);
    // A step that ran out of time says so.
    let (late, _) = linked(&dir, &["--budget-ms", "0"]);
    assert_eq!(code(&late), EXIT_OK);
    assert!(stderr(&late).contains("(stopped by --budget-ms: another run may give other facts)"));
}

fn build_unit(name: &str, text: &str, host: &HostInfo) -> ep9_bytecode::VerifiedUnit {
    ep9c::build::compile_unit(name, text, ep9c::build::FileMode::MODULE, host, true).unwrap()
}

/// The facts of a run win, and the step fills in the places that the run did not see.
#[test]
fn link_joins_the_facts_of_a_run() {
    use ep9_facts::{BinaryHint, FactHeader, FactSnapshot, FactSource, SlotFacts};
    let dir = fresh_dir("link-run");
    let (_, bytes) = linked(&dir, &[]);
    let alone = ep9_facts::decode_set(&bytes).expect("a facts file");
    let part = alone.iter().find(|s| {
        s.records()
            .any(|(_, f)| matches!(f, SlotFacts::BinaryOp(_)))
    });
    let part = part.expect("the facts of p.mjs or main.mjs");
    let (at, _) = part
        .records()
        .find(|(_, f)| matches!(f, SlotFacts::BinaryOp(_)))
        .unwrap();
    let seen = SlotFacts::BinaryOp(BinaryHint::INT32 | BinaryHint::NUMBER | BinaryHint::ODDBALL);
    let mut run = FactSnapshot::new(FactHeader {
        source: FactSource::Runtime,
        ..*part.header()
    });
    run.insert(at.function, at.slot, seen.clone()).unwrap();
    fs::write(dir.join("run.facts"), run.encode()).unwrap();
    let (o, bytes) = linked(&dir, &["--facts", "run.facts"]);
    assert_eq!(code(&o), EXIT_OK, "{}", stderr(&o));
    assert!(
        stderr(&o).contains("training run: 1 of 1 units"),
        "{}",
        stderr(&o)
    );
    let both = ep9_facts::decode_set(&bytes).expect("a facts file");
    let joined = both
        .iter()
        .find(|s| s.header().unit_hash == part.header().unit_hash)
        .unwrap();
    assert_eq!(joined.get(at.function, at.slot), Some(&seen));
    assert_eq!(joined.len(), part.len());
}

#[test]
fn link_and_facts_have_usage_and_file_errors() {
    let dir = fresh_dir("link-bad");
    fs::write(dir.join("a.js"), SMALL).unwrap();
    fs::write(dir.join("bad.js"), "let = ;").unwrap();
    for (args, want) in [
        (&["link"][..], EXIT_USAGE),
        (&["link", "a.js"][..], EXIT_USAGE),
        (&["link", "a.js", "a.js", "-o", "x"][..], EXIT_USAGE),
        (
            &["link", "a.js", "--budget-ms", "soon", "-o", "x"][..],
            EXIT_USAGE,
        ),
        (&["link", "no.js", "-o", "x"][..], EXIT_USAGE),
        (&["link", "bad.js", "-o", "x"][..], EXIT_COMPILE),
        (
            &["link", "a.js", "--facts", "a.js", "-o", "x"][..],
            EXIT_USAGE,
        ),
        (&["facts"][..], EXIT_USAGE),
        (&["facts", "a.js"][..], EXIT_USAGE),
    ] {
        let o = ep9c(args, &dir);
        assert_eq!(code(&o), want, "{args:?}: {}", stderr(&o));
        assert!(!dir.join("x").exists(), "{args:?}");
    }
}
