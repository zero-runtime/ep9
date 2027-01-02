//! Programs that run from their bytecode units (`src/units.rs`, R40 W3-3): `ep9 --unit`, `ep9 run
//! --unit-dir` and `--load-stats`, and the ep9_cli rows of `expectations/a1-invalidation.txt` (their
//! bytecode-unit column; the `inv_` tests).
//!
//! Each `inv_` test here is the unit half of its row. The cache half has the same name in
//! `code_cache.rs`, which has the rows I5, E4, F2 and X7 too.
//!
//! The units are laid out by the test encoder of `ep9_unit` (`tests/common`, `tests/a1`), never by
//! the `aot` writer, so these tests run in every build. The build id of this test binary is the id
//! of the `ep9` binary: both link the `ep9_unit` of one build.
//!
//! Limit: a child process is killed after 120 s.

#[path = "../../ep9_unit/tests/a1/mod.rs"]
mod a1;
#[path = "../../ep9_unit/tests/common/mod.rs"]
mod common;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::TestUnit;
use ep9_bytecode::{VerifiedUnit, header_offsets, sha256::sha256};
use ep9_unit::bunit::fits_text;
use ep9_unit::cache::{Kind, Request};
use ep9_unit::{HostInfo, SectionKind, functions};
use ep9_vm::Value;

const LIFE: Duration = Duration::from_secs(120);

// ---- the child process ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
struct Out {
    /// `None`: killed (also at the time limit).
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Out {
    /// The stderr without the lines of `--load-stats` and the unit warnings.
    fn program_stderr(&self) -> String {
        let ours = |l: &&str| !l.starts_with("load-stats: ") && !l.starts_with("warning: ");
        self.stderr
            .lines()
            .filter(ours)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The warning lines.
    fn warnings(&self) -> Vec<&str> {
        let w = |l: &&str| l.starts_with("warning: ");
        self.stderr.lines().filter(w).collect()
    }

    /// The last value of the stats key `key`.
    fn stat(&self, key: &str) -> u64 {
        let prefix = format!("load-stats: {key} ");
        let mut values = self.stderr.lines().filter_map(|l| l.strip_prefix(&prefix));
        let last = values
            .next_back()
            .unwrap_or_else(|| panic!("no {key}: {self:?}"));
        last.parse().expect("a number")
    }

    /// The `unit` stats lines, sorted, each one once.
    fn units(&self) -> Vec<&str> {
        let lines = self.stderr.lines();
        let mut v: Vec<&str> = lines
            .filter_map(|l| l.strip_prefix("load-stats: unit "))
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// Asserts exit 0 and the stdout `want`.
    fn ok(self, want: &str) -> Out {
        assert_eq!(
            (self.code, self.stdout.as_str()),
            (Some(0), want),
            "{self:?}"
        );
        self
    }

    /// Asserts a run with no file compile, no warning and the units `units`.
    fn all_loaded(self, units: &[&str]) -> Out {
        assert_eq!(self.stat("compiles"), 0, "{self:?}");
        assert_eq!(self.units(), units, "{self:?}");
        assert!(self.warnings().is_empty(), "{self:?}");
        self
    }

    /// Asserts `compiles` file compiles and exactly one warning, which has each text of `parts`.
    fn one_warning(self, compiles: u64, parts: &[&str]) -> Out {
        assert_eq!(self.stat("compiles"), compiles, "{self:?}");
        let w = self.warnings();
        assert_eq!(w.len(), 1, "{self:?}");
        for part in parts {
            assert!(w[0].contains(part), "{part:?}: {self:?}");
        }
        self
    }
}

fn read_all(from: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = from {
            let _ = r.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    })
}

/// Waits for the end of `child`; kills it after [`LIFE`].
fn exit_code(child: &mut Child) -> Option<i32> {
    let t0 = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.code(),
            Ok(None) if t0.elapsed() < LIFE => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                eprintln!("time guard: the process is killed");
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// `ep9 <args>` in the folder `cwd`, with the env of `env`.
fn ep9_in(cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> Out {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ep9"))
        .args(args)
        .current_dir(cwd)
        .env_remove("EP9_RT_TRACE")
        .env_remove("EP9_RT_FAULT")
        .env_remove("NODE_DEBUG")
        .env_remove("RUST_BACKTRACE")
        .env("PORT", "0")
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the binary starts");
    let stdout = read_all(child.stdout.take());
    let stderr = read_all(child.stderr.take());
    Out {
        code: exit_code(&mut child),
        stdout: stdout.join().expect("stdout"),
        stderr: stderr.join().expect("stderr"),
    }
}

// ---- units ---------------------------------------------------------------------------------------

/// The unit of `text` (an ES module, or a sloppy script) for this build on this CPU.
fn unit_of(module: bool, text: &str) -> TestUnit {
    let kind = if module { Kind::Module } else { Kind::Script };
    let request = Request::js(kind, module, text).expect("a valid request");
    let unit = a1::compile(&request).expect("compiles");
    a1::bytecode_unit(&unit, text, &HostInfo::current())
}

/// The unit with a text section, but no function table: it has a native part, which no `ep9` runs.
fn with_native_part(mut unit: TestUnit) -> TestUnit {
    unit.sections
        .push((SectionKind::Text, common::filler(7, 64)));
    unit
}

/// The unit with native code for function 1, which must be a `function f() {}`, or another function of a test that
/// wants to see which code ran: it returns undefined.
fn with_native_f(unit: TestUnit, code: &VerifiedUnit) -> TestUnit {
    with_code_for_f(unit, code, functions::VariantKind::AotBaseline)
}

/// [`with_native_f`] with code of this kind. It is written by hand, because no part of this build makes unit code.
fn with_code_for_f(
    mut unit: TestUnit,
    code: &VerifiedUnit,
    kind: functions::VariantKind,
) -> TestUnit {
    let undefined = Value::UNDEFINED.to_bits();
    let mut text = Vec::new();
    if cfg!(target_arch = "aarch64") {
        // movz x0, #a; movk x0, #b, lsl 16; movk x0, #c, lsl 32; movk x0, #d, lsl 48; ret
        for i in 0..4u32 {
            let part = (undefined >> (16 * i)) as u32 & 0xFFFF;
            let op = if i == 0 { 0xD280_0000 } else { 0xF280_0000 };
            text.extend_from_slice(&(op | i << 21 | part << 5).to_le_bytes());
        }
        text.extend_from_slice(&0xD65F_03C0u32.to_le_bytes());
    } else {
        // mov rax, imm64; ret
        text.extend_from_slice(&[0x48, 0xB8]);
        text.extend_from_slice(&undefined.to_le_bytes());
        text.push(0xC3);
    }
    let len = text.len() as u32;
    let mut unwind = Vec::new();
    if cfg!(windows) {
        // A function with no prolog: UNWIND_INFO version 1 with no code, after the text.
        text.resize(text.len().next_multiple_of(4), 0xCC);
        for v in [0, len, text.len() as u32] {
            unwind.extend_from_slice(&v.to_le_bytes());
        }
        text.extend_from_slice(&[1, 0, 0, 0]);
    } else {
        // The CIE: version 1, "zR" with absolute pointers, CFA = the stack pointer (and on x86-64 the
        // return address below it). Then the FDE of the function, which changes nothing, and the end.
        unwind.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 1, b'z', b'R', 0, 1, 0x78]);
        if cfg!(target_arch = "aarch64") {
            unwind.extend_from_slice(&[30, 1, 0, 0x0C, 31, 0, 0, 0, 0, 0]);
        } else {
            unwind.extend_from_slice(&[16, 1, 0, 0x0C, 7, 8, 0x90, 1, 0, 0]);
        }
        let back = unwind.len() as u32 + 4;
        unwind.extend_from_slice(&24u32.to_le_bytes());
        unwind.extend_from_slice(&back.to_le_bytes());
        unwind.extend_from_slice(&0u64.to_le_bytes());
        unwind.extend_from_slice(&u64::from(len).to_le_bytes());
        unwind.extend_from_slice(&[0; 4 + 4]);
    }
    let table = |meta, meta_len| {
        functions::encode(&[functions::Entry {
            function: 1,
            digest: ep9_vm::Cx::unit_function_digests(code)[1],
            variants: vec![functions::Variant {
                kind,
                lowering: functions::lowering::JITLESS,
                tag: 0,
                entry: 0,
                text_len: len,
                meta,
                meta_len,
                fuse_refs: 0,
                fuse_count: 0,
                cpu_required: 0,
                loops: Vec::new(),
                links: Vec::new(),
            }],
        }])
    };
    let mut rodata = table(functions::NO_META, 0);
    if kind == functions::VariantKind::AotOpt {
        // Its table of exits is behind: no record and no constant.
        rodata = table(rodata.len() as u32, 2);
        rodata.extend_from_slice(&[0, 0]);
    }
    unit.header.runtime_table_len = HostInfo::current().runtime_table_len;
    unit.sections.push((SectionKind::Text, text));
    unit.sections.push((SectionKind::Rodata, rodata));
    unit.sections.push((SectionKind::Unwind, unwind));
    unit
}

/// The unit of `text` with the bytecode of `code` in it (equal lengths), every hash right: its run
/// tells whether the bytecode of the unit runs, or a compile of the text.
fn with_code_of(module: bool, text: &str, code: &str) -> TestUnit {
    assert_eq!(text.len(), code.len());
    let mut unit = unit_of(module, text);
    let kind = if module { Kind::Module } else { Kind::Script };
    let code = a1::compile(&Request::js(kind, module, code).expect("a request")).expect("compiles");
    let build = HostInfo::current().engine_build_id;
    unit.sections[0].1 = a1::changed_unit_bytes(&code, &build, |b| {
        let at = header_offsets::SOURCE_HASH;
        b[at..at + 32].copy_from_slice(&sha256(text.as_bytes()));
    });
    unit
}

fn of_another_build(mut unit: TestUnit) -> TestUnit {
    unit.header.engine_build_id = *b"another-build-id";
    unit
}

/// A new folder; it goes away at the end of the test.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        Dir(a1::fresh_dir(&format!("run-{name}")))
    }

    fn path(&self, name: &str) -> PathBuf {
        let mut p = self.0.clone();
        p.extend(name.split('/'));
        p
    }

    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) {
        let p = self.path(name);
        std::fs::create_dir_all(p.parent().expect("a folder")).expect("a test folder");
        std::fs::write(p, bytes).expect("a test file");
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---- ep9 --unit ----------------------------------------------------------------------------------

/// A folder with the script `a.js` of `text` and its unit `a.ep9u`.
fn script_dir(name: &str, text: &str) -> Dir {
    let d = Dir::new(name);
    d.write("a.js", text);
    d.write("a.ep9u", unit_of(false, text).encode());
    d
}

/// `ep9 --load-stats --unit a.ep9u <args> a.js` in `d`.
fn with_unit(d: &Dir, args: &[&str]) -> Out {
    with_unit_env(d, args, &[])
}

fn with_unit_env(d: &Dir, args: &[&str], env: &[(&str, &str)]) -> Out {
    let all: Vec<&str> = ["--load-stats", "--unit", "a.ep9u"]
        .into_iter()
        .chain(args.iter().copied())
        .chain(["a.js"])
        .collect();
    ep9_in(&d.0, &all, env)
}

/// Asserts that `--unit-strict` refuses the unit of `d`: exit 1, no output, 1 line with `part`.
fn strict_refuses(d: &Dir, args: &[&str], part: &str) {
    let args: Vec<&str> = ["--unit", "a.ep9u", "--unit-strict"]
        .into_iter()
        .chain(args.iter().copied())
        .chain(["a.js"])
        .collect();
    let out = ep9_in(&d.0, &args, &[]);
    assert_eq!((out.code, out.stdout.as_str()), (Some(1), ""), "{out:?}");
    assert_eq!(out.stderr.lines().count(), 1, "{out:?}");
    assert!(out.stderr.starts_with("ep9: a.ep9u: "), "{out:?}");
    assert!(out.stderr.contains(part), "{part:?}: {out:?}");
}

#[test]
fn a_script_and_a_module_run_from_their_units() {
    let text =
        "var x = 20;\nprint(x + 1, this === globalThis, (function () { return 7; }).toString());\n";
    let want = "21 true function () { return 7; }\n";
    let d = script_dir("script", text);
    with_unit(&d, &[]).ok(want).all_loaded(&["load a.ep9u"]);
    with_unit(&d, &["--unit-strict"])
        .ok(want)
        .all_loaded(&["load a.ep9u"]);
    // With no --load-stats there is no new line.
    let quiet = ep9_in(&d.0, &["--unit=a.ep9u", "a.js"], &[]).ok(want);
    assert_eq!(quiet.stderr, "");
    // With no unit: 1 compile.
    let plain = ep9_in(&d.0, &["--load-stats", "a.js"], &[]).ok(want);
    let block = "load-stats: compiles 1\nload-stats: string-compiles 0\nload-stats: units 0\n";
    assert_eq!(plain.stderr, block);

    // A module: the unit is for the entry; its import is compiled.
    let text = "import { b } from './b.mjs';\nprint(b, this);\nawait 0;\nprint('end');\n";
    d.write("a.js", text);
    d.write("b.mjs", "export const b = 5;\n");
    d.write("a.ep9u", unit_of(true, text).encode());
    let out = with_unit(&d, &["--module"]).ok("5 undefined\nend\n");
    assert_eq!(
        (out.stat("compiles"), out.units()),
        (1, vec!["load a.ep9u"])
    );
    assert!(out.warnings().is_empty(), "{out:?}");
}

/// The code that runs is the bytecode of the unit: a count of 0 compiles alone does not prove it.
#[test]
fn the_bytecode_of_the_unit_is_what_runs() {
    const TEXT: &str = "print('text');\n";
    let d = script_dir("code", TEXT);
    with_unit(&d, &[]).ok("text\n");
    let unit = with_code_of(false, TEXT, "print('unit');\n");
    d.write("a.ep9u", unit.encode());
    with_unit(&d, &["--unit-strict"])
        .ok("unit\n")
        .all_loaded(&["load a.ep9u"]);
    let d = script_dir("code-module", TEXT);
    let unit = with_code_of(true, TEXT, "print('unit');\n");
    d.write("a.ep9u", unit.encode());
    with_unit(&d, &["--module"]).ok("unit\n");
    // The entry, a static import and a lazy one.
    let chunks = [
        (
            "app.js",
            "import './a.js';\nprint('text app');\nawait import('./b.js');\n",
        ),
        ("a.js", "print('text a');\n"),
        ("b.js", "print('text b');\n"),
    ];
    let d = app("code-run", &chunks, |file, _| {
        let (_, text) = chunks.iter().find(|(f, _)| *f == file).expect("a chunk");
        Some(with_code_of(true, text, &text.replace("text", "unit")).encode())
    });
    ep9_in(&d.0, &["run", "dist/app.js"], &[]).ok("text a\ntext app\ntext b\n");
    run_app(&d, &[], "app.js")
        .ok("unit a\nunit app\nunit b\n")
        .all_loaded(&["load a.js", "load app.js", "load b.js"]);
}

/// I7, the ep9_cli half: a unit that `--strict` made is another program than its text, so it serves
/// a run with `--strict` only. A unit that a directive made strict serves both.
#[test]
fn a_strict_unit_serves_a_strict_run_only() {
    let strict_unit = |text: &str| {
        let request = Request::js(Kind::Script, true, text).expect("a valid request");
        let unit = a1::compile(&request).expect("compiles");
        a1::bytecode_unit(&unit, text, &HostInfo::current()).encode()
    };
    // The words are in the text, but not in its directive prologue.
    let text = "function f() { return this === undefined; }\n\
                function g() { 'use strict'; return this === undefined; }\nprint(f(), g());\n";
    let d = script_dir("strict", text);
    with_unit(&d, &["--unit-strict"])
        .ok("false true\n")
        .all_loaded(&["load a.ep9u"]);
    d.write("a.ep9u", strict_unit(text));
    with_unit(&d, &[])
        .ok("false true\n")
        .one_warning(1, &["(stale: ", "strict by a flag"]);
    strict_refuses(&d, &[], "(stale: ");
    with_unit(&d, &["--strict", "--unit-strict"])
        .ok("true true\n")
        .all_loaded(&["load a.ep9u"]);
    let text = "// a\n'use strict'\nprint((function () { return this; })());\n";
    let d = script_dir("directive", text);
    for unit in [unit_of(false, text).encode(), strict_unit(text)] {
        d.write("a.ep9u", unit);
        for flags in [&["--unit-strict"][..], &["--unit-strict", "--strict"]] {
            with_unit(&d, flags)
                .ok("undefined\n")
                .all_loaded(&["load a.ep9u"]);
        }
    }
}

/// Each unit that cannot run: 1 warning, the same result as with no unit; strict: exit 1, 1 line.
#[test]
fn a_unit_that_does_not_run_gives_a_warning_and_a_compile() {
    const TEXT: &str = "print('ok');\n";
    let good = unit_of(false, TEXT);
    let bytes = good.encode();
    let mut flipped = bytes.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 1;
    let cases: [(&str, Option<Vec<u8>>, &str); 7] = [
        (
            "truncated",
            Some(bytes[..bytes.len() - 1].to_vec()),
            "(load-error: ",
        ),
        ("empty", Some(Vec::new()), "(load-error: "),
        ("a damaged byte", Some(flipped), "(load-error: "),
        ("no unit", Some(b"print(1);\n".to_vec()), "(load-error: "),
        (
            "another build",
            Some(of_another_build(good.clone()).encode()),
            "(source: engine build id ",
        ),
        (
            "another text",
            Some(unit_of(false, "print('OK');\n").encode()),
            "(stale: the text ",
        ),
        ("no file", None, "(missing: there is no unit file"),
    ];
    for (name, unit, part) in cases {
        let d = Dir::new("not-used");
        d.write("a.js", TEXT);
        if let Some(unit) = unit {
            d.write("a.ep9u", unit);
        }
        let out = with_unit(&d, &[]).ok("ok\n");
        let out = out.one_warning(1, &["warning: a.js: ", part, "compiled from its text"]);
        assert_eq!(out.units().len(), 1, "{name}: {out:?}");
        strict_refuses(&d, &[], part);
    }
    // A folder in the place of the unit: an error, not a read.
    let d = Dir::new("folder-unit");
    d.write("a.js", TEXT);
    d.write("a.ep9u/x", "");
    with_unit(&d, &[])
        .ok("ok\n")
        .one_warning(1, &["(load-error: ", "it is not a file"]);
    // The unit of a script, run as a module or as a strict script: not its flags.
    let d = script_dir("goal", TEXT);
    for flag in ["--module", "--strict"] {
        with_unit(&d, &[flag])
            .ok("ok\n")
            .one_warning(1, &["(stale: ", "another goal"]);
        strict_refuses(&d, &[flag], "(stale: ");
    }
}

/// A compile error of the text has the same text and status with a unit that does not fit.
#[test]
fn a_compile_error_is_the_error_of_the_text() {
    let d = script_dir("syntax", "print(1);\n");
    d.write("a.js", "print(1;\n");
    let plain = ep9_in(&d.0, &["a.js"], &[]);
    let out = with_unit(&d, &[]);
    assert_eq!((out.code, out.stdout.as_str()), (Some(1), ""), "{out:?}");
    assert_eq!(out.program_stderr(), plain.stderr.trim_end(), "{out:?}");
    out.one_warning(1, &["(stale: "]);
}

#[test]
fn unit_flags_that_do_not_go_together_are_usage_errors() {
    let d = script_dir("usage", "print(1);\n");
    for args in [
        &["--unit"][..],
        &["--unit=", "a.js"],
        &["--unit", "a.ep9u", "-e", "1"],
        &["--unit-strict", "a.js"],
        &["run", "--unit-dir"],
        &["run", "--unit-dir=", "a.js"],
        &["run", "--unit", "a.ep9u", "a.js"],
        &["--unit-dir", ".", "a.js"],
    ] {
        let out = ep9_in(&d.0, args, &[]);
        assert_eq!(
            (out.code, out.stdout.as_str()),
            (Some(2), ""),
            "{args:?}: {out:?}"
        );
    }
    let help = ep9_in(&d.0, &["--help"], &[]);
    for flag in ["--unit <u.ep9u>", "--unit-strict", "--load-stats"] {
        assert!(help.stdout.contains(flag), "{help:?}");
    }
    let help = ep9_in(&d.0, &["run", "--help"], &[]);
    for flag in ["--unit-dir <dir>", "--load-stats"] {
        assert!(help.stdout.contains(flag), "{help:?}");
    }
}

/// The programs of `tests/e2e` that do not compile: they have no unit.
const E2E_NO_UNIT: [&str; 2] = [
    "errors/early_error_let_redeclare.js",
    "errors/syntax_error.js",
];

/// Every program of `tests/e2e` but the 2 of [`E2E_NO_UNIT`]: the same stdout, stderr and exit
/// status from its unit. The unit that `--strict` makes fits only a program with a directive.
#[test]
fn the_e2e_programs_run_the_same_from_units() {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).expect("read tests/e2e") {
            let p = e.expect("a dir entry").path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|e| e == "js") {
                out.push(p);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/e2e");
    let mut programs = Vec::new();
    walk(&root, &mut programs);
    programs.sort();
    assert!(programs.len() >= 300, "{} programs", programs.len());
    let d = Dir::new("e2e");
    let next = AtomicUsize::new(0);
    let (failures, no_unit) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()));
    let work = || {
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(file) = programs.get(i) else { return };
            let text = std::fs::read_to_string(file).expect("a UTF-8 program");
            let request = Request::js(Kind::Script, false, &text).expect("a valid request");
            let Some(unit) = a1::compile(&request) else {
                let name = file.strip_prefix(&root).expect("below tests/e2e");
                let name = name.display().to_string().replace('\\', "/");
                no_unit.lock().expect("lock").push(name);
                continue;
            };
            let strict = Request::js(Kind::Script, true, &text).expect("a valid request");
            if let Some(strict) = a1::compile(&strict)
                && fits_text(&strict, &text, request.flags()) != unit.header.strict
            {
                let text = format!("{}: the strict unit", file.display());
                failures.lock().expect("lock").push(text);
            }
            let unit = a1::bytecode_unit(&unit, &text, &HostInfo::current()).encode();
            let name = format!("{i}.ep9u");
            d.write(&name, unit);
            let file = file.display().to_string();
            let plain = ep9_in(&d.0, &[&file], &[]);
            let from_unit = ep9_in(&d.0, &["--unit-strict", "--unit", &name, &file], &[]);
            if plain != from_unit {
                let text = format!("{file}\n--- text\n{plain:?}\n--- unit\n{from_unit:?}");
                failures.lock().expect("lock").push(text);
            }
        }
    };
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(2, |n| n.get().min(8)) {
            // The front end of a debug build needs a big stack for the deep programs.
            let thread = std::thread::Builder::new().stack_size(256 << 20);
            thread.spawn_scoped(s, work).expect("a thread");
        }
    });
    let failures = failures.into_inner().expect("lock");
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    let mut no_unit = no_unit.into_inner().expect("lock");
    no_unit.sort();
    assert_eq!(no_unit, E2E_NO_UNIT);
    println!(
        "{} of {} programs ran from their units",
        programs.len() - no_unit.len(),
        programs.len()
    );
}

// ---- the rows of the invalidation list ----------------------------------------------------------

/// I1: one byte of the source, same length: stale, and the new text runs; strict: exit 1.
#[test]
fn inv_i1_source_byte() {
    let d = script_dir("i1", "print(1);\n");
    with_unit(&d, &[]).ok("1\n").all_loaded(&["load a.ep9u"]);
    d.write("a.js", "print(2);\n");
    with_unit(&d, &[]).ok("2\n").one_warning(1, &["(stale: "]);
    strict_refuses(&d, &[], "(stale: ");
}

/// I2: the same text under another path: the unit is kept; each run reports its own file name.
#[test]
fn inv_i2_moved_file() {
    let d = script_dir("i2", "print('x');\nthrow new Error('here');\n");
    d.write("sub/b.js", std::fs::read(d.path("a.js")).expect("read"));
    for file in ["a.js", "sub/b.js"] {
        let out = ep9_in(&d.0, &["--load-stats", "--unit", "a.ep9u", file], &[]);
        assert_eq!((out.code, out.stdout.as_str()), (Some(1), "x\n"), "{out:?}");
        assert!(out.stderr.starts_with(&format!("{file}:2:")), "{out:?}");
        out.all_loaded(&["load a.ep9u"]);
    }
}

/// I3: the same text with a newer (and an older) time of change.
#[test]
fn inv_i3_touch() {
    let d = script_dir("i3", "print(3);\n");
    let file = std::fs::File::options().write(true).open(d.path("a.js"));
    let file = file.expect("open");
    let now = std::time::SystemTime::now();
    let hour = Duration::from_secs(3600);
    for t in [now + hour, now - 1000 * hour] {
        file.set_modified(t).expect("set the time");
        with_unit(&d, &[]).ok("3\n").all_loaded(&["load a.ep9u"]);
    }
}

/// I9: a string compile is never from a unit: each one counts, with a unit and without.
#[test]
fn inv_i9_strings_stay_out() {
    let text = "print(eval('1 + 1'), new Function('return 3')());\n";
    let d = script_dir("i9", text);
    let out = with_unit(&d, &[]).ok("2 3\n").all_loaded(&["load a.ep9u"]);
    assert_eq!(out.stat("string-compiles"), 2);
    let out = ep9_in(&d.0, &["--load-stats", "-e", text], &[]).ok("2 3\n");
    assert_eq!((out.stat("compiles"), out.stat("string-compiles")), (0, 3));
    // `ep9 run`: node:vm, and -e text that is the text of a listed file.
    let text = "import vm from 'node:vm';\nprint(vm.runInThisContext('4'), eval('5'));\n";
    let d = app("i9-run", &[("app.js", text)], |_, u| Some(u.encode()));
    let out = run_app(&d, &[], "app.js")
        .ok("4 5\n")
        .all_loaded(&["load app.js"]);
    assert_eq!(out.stat("string-compiles"), 2);
    let args = [
        "run",
        "--load-stats",
        "--unit-dir",
        "dist/u",
        "--module",
        "-e",
        text,
    ];
    let out = ep9_in(&d.0, &args, &[]).ok("4 5\n").all_loaded(&[]);
    assert_eq!(out.stat("string-compiles"), 3);
}

/// `--lazy-eval` (A1 EVAL-LAZY) beside the units: the main unit still loads with 0 compiles, and
/// each lazy string compile counts. With `force` the first call of an inner function compiles its
/// text once more, with the eager hook.
#[test]
fn lazy_eval_strings_count() {
    let text = "const f = eval('(function () { return 7; })');\n\
                print(f(), new Function('return function () { return 8; }')()());\n";
    let d = script_dir("lazy", text);
    let app = app("lazy-run", &[("app.mjs", text)], |_, u| Some(u.encode()));
    // `on` takes only a text of `LazyEval::MIN_TEXT` bytes or more: these are eager.
    for (mode, strings) in [("off", 2), ("on", 2), ("force", 4)] {
        let flag = format!("--lazy-eval={mode}");
        let out = with_unit(&d, &[flag.as_str()]).ok("7 8\n");
        let out = out.all_loaded(&["load a.ep9u"]);
        assert_eq!(out.stat("string-compiles"), strings, "{mode}");
        let out = run_app(&app, &[flag.as_str()], "app.mjs").ok("7 8\n");
        let out = out.all_loaded(&["load app.mjs"]);
        assert_eq!(out.stat("string-compiles"), strings, "{mode}");
    }
}

/// E1: a unit of another engine build is never decoded further: the text is compiled.
#[test]
fn inv_e1_build_id() {
    let d = script_dir("e1", "print(1);\n");
    let mut unit = of_another_build(unit_of(false, "print(1);\n"));
    // Its bytecode section may be of another ABI.
    unit.sections[0].1 = vec![0xee; 40];
    d.write("a.ep9u", unit.encode());
    let hex = |id: &[u8]| id.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let (theirs, ours) = (
        hex(b"another-build-id"),
        hex(&HostInfo::current().engine_build_id),
    );
    let out = with_unit(&d, &[]).ok("1\n");
    out.one_warning(1, &["(source: engine build id ", &theirs, &ours]);
    strict_refuses(&d, &[], "(source: ");
    let a = ("app.js", "print('a');\n");
    let d = app("e1-run", &[a], |_, u| Some(of_another_build(u).encode()));
    let out = run_app(&d, &[], "app.js").ok("a\n");
    out.one_warning(1, &["warning: app.js: ", "(source: ", &theirs, &ours]);
}

/// E3, the ep9_cli half: a native field that differs drops nothing of a unit with no native part:
/// it runs with no compile and no warning, counted as `native-n/a`, and `--unit-strict` takes it.
/// The control, the same change on a unit with a text section: the bytecode runs with a warning, and
/// `--unit-strict` refuses the unit.
#[test]
fn inv_e3_native_fields() {
    const TEXT: &str = "print(6 * 7);\n";
    let d = script_dir("e3", TEXT);
    let changes = a1::step4_changes(&HostInfo::current());
    assert!(changes.len() >= 9 + 8, "9 versions and the native fields");
    for (i, (name, change)) in changes.iter().enumerate() {
        let mut unit = unit_of(false, TEXT);
        change(&mut unit);
        d.write("a.ep9u", unit.encode());
        for args in [&[][..], &["--unit-strict"]] {
            let out = with_unit(&d, args).ok("42\n");
            assert_eq!(out.units(), ["native-n/a a.ep9u"], "{name}: {out:?}");
            out.all_loaded(&["native-n/a a.ep9u"]);
        }
        let mut unit = with_native_part(unit_of(false, TEXT));
        change(&mut unit);
        d.write("a.ep9u", unit.encode());
        let out = with_unit(&d, &[]).ok("42\n");
        assert_eq!(out.units(), ["bytecode a.ep9u"], "{name}: {out:?}");
        out.one_warning(0, &["native part of the unit not used (bytecode: "]);
        strict_refuses(&d, &[], "(bytecode: ");
        if i > 0 {
            continue;
        }
        // The same 2 units in a unit folder.
        let d = app(
            "e3-run",
            &[("a.js", TEXT), ("b.js", "import './a.js';\n")],
            |file, u| {
                let mut unit = if file == "a.js" {
                    with_native_part(u)
                } else {
                    u
                };
                change(&mut unit);
                Some(unit.encode())
            },
        );
        let out = run_app(&d, &[], "b.js").ok("42\n");
        assert_eq!(out.units(), ["bytecode a.js", "native-n/a b.js"], "{out:?}");
        out.one_warning(0, &["warning: a.js: native part ", "(bytecode: "]);
    }
}

/// The native code of a unit runs in a run with no JIT and with `--hybrid`, in the bare engine and in the
/// runtime. A run with the JIT alone takes the bytecode of the unit and says so.
#[test]
fn native_code_runs_with_jitless_and_hybrid() {
    // `f` gets its feedback vector, and its native code with it, at the 8th call.
    let text = "function f() {}\nfor (let i = 0; i < 9; i++) f();\nprint(f());\n";
    let code = |module| {
        let kind = if module { Kind::Module } else { Kind::Script };
        a1::compile(&Request::js(kind, module, text).expect("a request")).expect("compiles")
    };
    let d = script_dir("native", text);
    d.write(
        "a.ep9u",
        with_native_f(unit_of(false, text), &code(false)).encode(),
    );
    let app = app("native-run", &[("app.js", text)], |_, u| {
        Some(with_native_f(u, &code(true)).encode())
    });
    let jitless_build = ep9_vm::ExecOptions::default().preset() == ep9_vm::Preset::JITLESS;
    let runs = |args: &[&str]| {
        [
            (with_unit(&d, args), "a.ep9u"),
            (run_app(&app, args, "app.js"), "app.js"),
        ]
    };
    for (out, name) in runs(&["--jitless"]) {
        let out = out.ok("undefined\n");
        assert_eq!(out.stat("native-functions"), 1, "{out:?}");
        assert_eq!(out.stat("native-entered"), 1, "{out:?}");
        assert!(out.stat("native-bytes") > 0);
        out.all_loaded(&[format!("load {name}").as_str()]);
    }
    with_unit(&d, &["--jitless", "--unit-strict"]).ok("undefined\n");
    if jitless_build {
        // No silent downgrade: the preset is not there.
        let out = with_unit(&d, &["--hybrid"]);
        assert_eq!(out.code, Some(2), "{out:?}");
        return;
    }
    for flags in [&["--hybrid"][..], &["--hybrid", "--tier=baseline"]] {
        for (out, name) in runs(flags) {
            let out = out.ok("undefined\n");
            assert_eq!(out.stat("native-functions"), 1, "{out:?}");
            out.all_loaded(&[format!("load {name}").as_str()]);
        }
    }
    for (out, name) in runs(&[]) {
        let out = out.ok("undefined\n");
        assert_eq!(out.units(), [format!("bytecode {name}")], "{out:?}");
        assert!(!out.stderr.contains("native-functions"), "{out:?}");
        out.one_warning(
            0,
            &["(bytecode: the native code of a unit runs with --jitless or --hybrid only)"],
        );
    }
    strict_refuses(&d, &[], "(bytecode: ");
}

/// `--hybrid`: one file of a program has a unit with native code, the other one is compiled, and its hot
/// function, a hot function of an eval text and one of `new Function` get code of the JIT.
#[test]
#[cfg(feature = "jit")]
fn hybrid_runs_a_file_with_a_unit_beside_one_without() {
    let text = "import { sum } from './b.js';\n\
                function f() {}\n\
                for (let i = 0; i < 9; i++) f();\n\
                const body = 'let s = 0; for (let i = 0; i < n; i++) s = (s + i) | 0; return s;';\n\
                const made = new Function('n', body);\n\
                const text = (0, eval)('(function (n) { ' + body + ' })');\n\
                print(f(), sum(2e5), made(2e5), text(2e5));\n";
    let other = "export function sum(n) { let s = 0; for (let i = 0; i < n; i++) s = (s + i) | 0; return s; }\n";
    let request = Request::js(Kind::Module, true, text).expect("a request");
    let code = a1::compile(&request).expect("compiles");
    // The entry has `f` as its function 1, which is what `with_native_f` gives code to.
    let app = app(
        "hybrid-run",
        &[("app.js", text), ("b.js", other)],
        |file, u| {
            Some(
                if file == "app.js" {
                    with_native_f(u, &code)
                } else {
                    u
                }
                .encode(),
            )
        },
    );
    std::fs::remove_file(app.0.join("dist/u/b.js.ep9u")).expect("a unit");
    let args = ["--hybrid", "--force-tier=baseline", "--tier-report"];
    let out = run_app(&app, &args, "app.js");
    let n = 19_999_900_000_i64 as i32;
    let out = out.ok(&format!("undefined {n} {n} {n}\n"));
    assert_eq!(
        (out.stat("native-functions"), out.stat("compiles")),
        (1, 1),
        "{out:?}"
    );
    let of_jit = out
        .stderr
        .split("t1 compiled=")
        .nth(1)
        .and_then(|t| t.split(' ').next());
    assert!(
        of_jit
            .and_then(|n| n.parse::<u32>().ok())
            .is_some_and(|n| n >= 3),
        "{out:?}"
    );
}

/// `--hybrid`: a function in the optimized code of its unit writes no records, and T2 puts it into the text of a hot
/// caller only with its records. So it leaves that code for the caller, and only for a caller.
#[test]
#[cfg(feature = "jit")]
#[cfg_attr(
    debug_assertions,
    ignore = "the match loop of a debug build takes no T1 code for such a loop"
)]
fn hybrid_a_small_function_goes_into_its_caller() {
    let text = "function f() {}\n\
                for (let i = 0; i < 9; i++) f();\n\
                const body = 'let s = 0; for (let i = 0; i < n; i++) { f(); s = (s + i) | 0; } return s;';\n\
                const hot = new Function('f', 'n', body);\n\
                let s = 0;\n\
                for (let i = 0; i < 200; i++) s = (s + hot(f, 5000)) | 0;\n\
                print(f(), s);\n";
    let request = Request::js(Kind::Module, true, text).expect("a request");
    let code = a1::compile(&request).expect("compiles");
    let app = app("hybrid-leaf", &[("app.js", text)], |_, u| {
        Some(with_code_for_f(u, &code, functions::VariantKind::AotOpt).encode())
    });
    let n = (200 * 12_497_500_i64) as i32;
    for (tier, pinned) in [("--tier=baseline", 0), ("--tier=opt", 1)] {
        let out = run_app(&app, &["--hybrid", tier], "app.js").ok(&format!("undefined {n}\n"));
        let stats = ["native-opt", "native-exits", "native-pinned"].map(|s| out.stat(s));
        assert_eq!(stats, [1, 0, pinned], "{tier}: {out:?}");
    }
}

/// `--hybrid`: the baseline code of a unit is T1 code that the choice of T1 never saw. A function that T2 refuses
/// and that loses with T1 code (here a literal, which is a call in the text) goes back to its bytecode.
#[test]
#[cfg(feature = "jit")]
#[cfg_attr(
    debug_assertions,
    ignore = "the match loop of a debug build takes no T1 code for such a loop"
)]
fn hybrid_a_function_that_loses_in_baseline_code_leaves_it() {
    // The code of the unit returns undefined, so the result says which code ran.
    let text = "function f() { return [1, 2]; }\n\
                for (let i = 0; i < 9; i++) f();\n\
                const hot = new Function('f', 'n', 'for (let i = 0; i < n; i++) f();');\n\
                print(f());\n\
                for (let i = 0; i < 200; i++) hot(f, 5000);\n\
                print(f());\n";
    let request = Request::js(Kind::Module, true, text).expect("a request");
    let code = a1::compile(&request).expect("compiles");
    let app = app("hybrid-loses", &[("app.js", text)], |_, u| {
        Some(with_native_f(u, &code).encode())
    });
    for (tier, last) in [("--tier=baseline", "undefined"), ("--tier=opt", "1,2")] {
        let args = ["--hybrid", tier, "--tier-report"];
        let out = run_app(&app, &args, "app.js").ok(&format!("undefined\n{last}\n"));
        assert_eq!(out.stat("native-functions"), 1, "{tier}: {out:?}");
    }
}

/// E7: the hash seed is not in a unit.
#[test]
fn inv_e7_hash_seed() {
    let text = "var o = { b: 1, a: 2 };\no.c = 3;\nprint(Object.keys(o).join(), new Map([['k', 4]]).get('k'));\n";
    let d = script_dir("e7", text);
    for seed in ["1", "12345678901", "0"] {
        let out = with_unit_env(&d, &[], &[("EP9_HASH_SEED", seed)]);
        out.ok("b,a,c 4\n").all_loaded(&["load a.ep9u"]);
    }
}

/// F1: the run flags are not in a unit.
#[test]
fn inv_f1_runtime_flags() {
    let text = "function f(n) { return n < 2 ? n : f(n - 1) + f(n - 2); }\nprint(f(12), [1, 2].map(String));\n";
    let d = script_dir("f1", text);
    for args in [
        &["--gc-stress"][..],
        &["--gc-stress=3", "--verify-heap"],
        &["--dispatch", "match"],
        &["--feedback-threshold", "0"],
        &["--feedback-threshold", "4294967295"],
        &["--stack-size", "16"],
    ] {
        with_unit(&d, args)
            .ok("144 1,2\n")
            .all_loaded(&["load a.ep9u"]);
    }
    let d = app("f1-run", &[("app.js", text)], |_, u| Some(u.encode()));
    for args in [&["--gc-stress=5"][..], &["--stack-size", "16"]] {
        run_app(&d, args, "app.js")
            .ok("144 1,2\n")
            .all_loaded(&["load app.js"]);
    }
    // The load hook for a static and a lazy import under GC stress.
    let d = app("f1-chunks", &CHUNKS, |_, u| Some(u.encode()));
    run_app(&d, &["--gc-stress=5"], "app.js")
        .ok(CHUNKS_OUT)
        .all_loaded(&CHUNKS_LOADED);
}

/// D2: an imported module changed: the importer keeps its unit, the import is compiled.
#[test]
fn inv_d2_import_changed() {
    let d = app(
        "d2",
        &[
            ("app.js", "import { b } from './b.js';\nprint(b);\n"),
            ("b.js", "export const b = 1;\n"),
        ],
        |_, u| Some(u.encode()),
    );
    run_app(&d, &[], "app.js")
        .ok("1\n")
        .all_loaded(&["load app.js", "load b.js"]);
    d.write("dist/b.js", "export const b = 2;\n");
    let out = run_app(&d, &[], "app.js").ok("2\n");
    assert_eq!(out.units(), ["load app.js", "stale b.js"], "{out:?}");
    out.one_warning(1, &["warning: b.js: bytecode unit not used (stale: "]);
}

/// D4: the current folder, the environment, the locale and the time zone are not in a unit.
#[test]
fn inv_d4_environment() {
    let d = script_dir("d4", "print(typeof new Date(0).toString());\n");
    d.write("other/x", "");
    let (file, unit) = (d.path("a.js"), d.path("a.ep9u"));
    let (file, unit) = (file.display().to_string(), unit.display().to_string());
    for env in [
        &[][..],
        &[("LANG", "tr_TR.UTF-8"), ("LC_ALL", "tr_TR.UTF-8")],
        &[("TZ", "Asia/Tokyo")],
        &[("SOME_NEW_NAME", "1")],
    ] {
        for cwd in [d.0.clone(), d.path("other")] {
            let args = ["--load-stats", "--unit", unit.as_str(), file.as_str()];
            let out = ep9_in(&cwd, &args, env).ok("string\n");
            out.all_loaded(&[&format!("load {unit}")]);
        }
    }
}

// ---- ep9 run --unit-dir --------------------------------------------------------------------------

/// units.json of `(file, unit)` entries, in the unit folder `dist/u`.
fn units_json(entries: &[(&str, Option<&str>)]) -> String {
    let units: Vec<String> = entries
        .iter()
        .map(|(file, unit)| {
            let unit = unit.map_or("null".to_string(), |u| format!("\"{u}\""));
            format!(
                "{{ \"file\": \"{file}\", \"unit\": {unit}, \"sha256\": \"\", \"entry\": false, \
                 \"imports\": [], \"dynamicImports\": [] }}"
            )
        })
        .collect();
    format!(
        "{{ \"format\": \"ep9-units\", \"version\": 1, \"goal\": \"module\", \"root\": \"..\",\n\
         \"units\": [\n{}\n] }}\n",
        units.join(",\n")
    )
}

/// A built app: each chunk in `dist/` (ES modules by its package.json), and in `dist/u` the unit
/// that `unit` makes of the chunk's own unit (`None`: no unit file) and units.json.
fn app(
    name: &str,
    chunks: &[(&str, &str)],
    unit: impl Fn(&str, TestUnit) -> Option<Vec<u8>>,
) -> Dir {
    let d = Dir::new(name);
    d.write("dist/package.json", "{ \"type\": \"module\" }\n");
    let names: Vec<String> = chunks.iter().map(|(f, _)| format!("{f}.ep9u")).collect();
    let mut entries = Vec::new();
    for ((file, text), u) in chunks.iter().zip(&names) {
        d.write(&format!("dist/{file}"), text);
        if let Some(bytes) = unit(file, unit_of(true, text)) {
            d.write(&format!("dist/u/{u}"), bytes);
        }
        entries.push((*file, Some(u.as_str())));
    }
    d.write("dist/u/units.json", units_json(&entries));
    d
}

/// `ep9 run --load-stats --unit-dir dist/u <args> dist/<entry>` in `d`.
fn run_app(d: &Dir, args: &[&str], entry: &str) -> Out {
    let entry = format!("dist/{entry}");
    let all: Vec<&str> = ["run", "--load-stats", "--unit-dir", "dist/u"]
        .into_iter()
        .chain(args.iter().copied())
        .chain([entry.as_str()])
        .collect();
    ep9_in(&d.0, &all, &[])
}

/// 4 chunks: a static import, a lazy one in a folder, and a chunk that both share.
const CHUNKS: [(&str, &str); 4] = [
    (
        "app.js",
        "import { s } from './chunks/shared.js';\nimport { a } from './a.js';\n\
         print('app', a, s.n, this);\n\
         const { lazy } = await import('./chunks/lazy.js');\nprint(lazy());\n",
    ),
    (
        "a.js",
        "import { s } from './chunks/shared.js';\ns.n++;\nexport const a = 'a';\n",
    ),
    (
        "chunks/lazy.js",
        "import { s } from './shared.js';\nexport function lazy() { return 'lazy ' + s.n; }\n",
    ),
    ("chunks/shared.js", "export const s = { n: 1 };\n"),
];
const CHUNKS_OUT: &str = "app a 2 undefined\nlazy 2\n";
const CHUNKS_LOADED: [&str; 4] = [
    "load a.js",
    "load app.js",
    "load chunks/lazy.js",
    "load chunks/shared.js",
];

#[test]
fn an_app_of_chunks_runs_with_no_compile() {
    let d = app("chunks", &CHUNKS, |_, u| Some(u.encode()));
    let all = CHUNKS_LOADED;
    let out = run_app(&d, &[], "app.js").ok(CHUNKS_OUT).all_loaded(&all);
    assert_eq!(out.stat("string-compiles"), 0);
    assert_eq!(out.stat("units"), 4);
    let plain = ep9_in(&d.0, &["run", "--load-stats", "dist/app.js"], &[]).ok(CHUNKS_OUT);
    assert_eq!((plain.stat("compiles"), plain.stat("units")), (4, 0));
    assert_eq!(plain.stat("host-compiles"), out.stat("host-compiles"));
    // No flag, no new line; also with units that all fit.
    for args in [
        &["run", "dist/app.js"][..],
        &["run", "--unit-dir=dist/u", "dist/app.js"],
    ] {
        assert_eq!(ep9_in(&d.0, args, &[]).ok(CHUNKS_OUT).stderr, "");
    }
    // An absolute unit folder, from another folder.
    let (unit_dir, entry) = (d.path("dist/u"), d.path("dist/app.js"));
    let (unit_dir, entry) = (unit_dir.display().to_string(), entry.display().to_string());
    let args = ["run", "--load-stats", "--unit-dir", &unit_dir, &entry];
    ep9_in(&d.path("dist/chunks"), &args, &[])
        .ok(CHUNKS_OUT)
        .all_loaded(&all);
}

/// A run of one chunk whose unit cannot be used: exactly 1 warning, 1 compile, the same output.
#[test]
fn a_chunk_with_no_good_unit_is_compiled_with_one_warning() {
    type Make = fn(TestUnit) -> Option<Vec<u8>>;
    let cases: [(&str, Make, &str); 5] = [
        ("missing", |_| None, "(missing: there is no unit file"),
        (
            "truncated",
            |u| u.encode().split_last().map(|(_, b)| b.to_vec()),
            "(load-error: ",
        ),
        ("empty", |_| Some(Vec::new()), "(load-error: "),
        (
            "other build",
            |u| Some(of_another_build(u).encode()),
            "(source: engine build id ",
        ),
        (
            "other text",
            |_| Some(unit_of(true, "export const s = { n: 7 };\n").encode()),
            "(stale: the text ",
        ),
    ];
    for bad in ["app.js", "chunks/lazy.js", "chunks/shared.js"] {
        for (name, make, part) in cases {
            let d = app("bad-chunk", &CHUNKS, |file, u| {
                if file == bad {
                    make(u)
                } else {
                    Some(u.encode())
                }
            });
            let out = run_app(&d, &[], "app.js").ok(CHUNKS_OUT);
            assert_eq!(out.stat("units"), 4, "{name}: {out:?}");
            out.one_warning(1, &[&format!("warning: {bad}: "), part]);
        }
    }
    // The build made no unit ("unit": null), and a chunk that changed after the build.
    let d = app("null", &CHUNKS, |_, u| Some(u.encode()));
    let entries = CHUNKS.map(|(f, _)| (f, format!("{f}.ep9u")));
    let entries = entries
        .iter()
        .map(|(f, u)| (*f, (*f != "a.js").then_some(u.as_str())));
    let entries: Vec<(&str, Option<&str>)> = entries.collect();
    d.write("dist/u/units.json", units_json(&entries));
    let out = run_app(&d, &[], "app.js").ok(CHUNKS_OUT);
    out.one_warning(1, &["warning: a.js: ", "(missing: the build made no unit"]);
    d.write(
        "dist/u/units.json",
        units_json(&CHUNKS.map(|(f, _)| (f, None))),
    );
    d.write("dist/chunks/shared.js", "export const s = { n: 5 };\n");
    let out = run_app(&d, &[], "app.js").ok("app a 6 undefined\nlazy 6\n");
    assert_eq!(
        (out.stat("compiles"), out.warnings().len()),
        (4, 4),
        "{out:?}"
    );
}

/// A unit made with right hashes and a module cell out of range: a load error, not a panic in the
/// VM (exit 70).
#[test]
fn a_module_cell_out_of_range_is_a_load_error() {
    let chunks = [
        ("app.js", "import * as ns from './a.js';\nprint(ns.a);\n"),
        ("a.js", "export const a = 1;\n"),
    ];
    let d = app("cells", &chunks, |file, mut u| {
        if file == "app.js" {
            let mut inner = ep9_bytecode::decode_unit(&u.sections[0].1).expect("decodes");
            let records = inner.module_records.as_mut().expect("a module");
            assert_eq!(records.import_entries[0].cell, -1);
            records.import_entries[0].cell = 5;
            u.sections[0].1 = inner.to_bytes();
        }
        Some(u.encode())
    });
    let out = run_app(&d, &[], "app.js").ok("1\n");
    out.one_warning(1, &["warning: app.js: ", "(load-error: ", "module records"]);
}

/// A bad units.json, or none: 1 warning for the folder, and every file is compiled.
#[test]
fn a_bad_units_json_gives_one_warning_and_compiles_all() {
    let good = units_json(&CHUNKS.map(|(f, _)| (f, None)));
    let with = |from: &str, to: &str| {
        let s = good.replacen(from, to, 1);
        assert_ne!(s, good, "{from}");
        Some(s)
    };
    let absolute = if cfg!(windows) {
        "C:/a.js"
    } else {
        "/etc/passwd"
    };
    for (text, part) in [
        (None, "units.json cannot be read: "),
        (Some(String::new()), "no JSON: "),
        (Some("{ not JSON".to_string()), "no JSON: "),
        (
            with("\"version\": 1", "\"version\": 2"),
            "version 2, this ep9 reads version 1",
        ),
        (
            with("\"a.js\"", "\"../a.js\""),
            "has an empty, . or .. part",
        ),
        (
            with("\"a.js\"", &format!("\"{absolute}\"")),
            "is an absolute path",
        ),
        (
            with("null", "\"../../x.ep9u\""),
            "has an empty, . or .. part",
        ),
        (with("null", "\"a\\\\b\""), "has a backslash"),
        (with("\"root\": \"..\"", "\"root\": \"../x\""), "its root "),
    ] {
        let d = app("bad-json", &CHUNKS, |_, u| Some(u.encode()));
        match &text {
            Some(text) => d.write("dist/u/units.json", text),
            None => std::fs::remove_file(d.path("dist/u/units.json")).expect("remove"),
        }
        let out = run_app(&d, &[], "app.js").ok(CHUNKS_OUT);
        assert_eq!(out.stat("units"), 0, "{out:?}");
        out.one_warning(
            4,
            &["bytecode units not used (", part, "every file is compiled"],
        );
    }
    let d = app("no-folder", &CHUNKS, |_, u| Some(u.encode()));
    let args = [
        "run",
        "--load-stats",
        "--unit-dir",
        "dist/none",
        "dist/app.js",
    ];
    let out = ep9_in(&d.0, &args, &[]).ok(CHUNKS_OUT);
    out.one_warning(4, &["the folder does not open: "]);
    // `root` above the root of the disk.
    let up = format!("\"root\": \"{}..\"", "../".repeat(200));
    d.write(
        "dist/u/units.json",
        good.replacen("\"root\": \"..\"", &up, 1),
    );
    let out = run_app(&d, &[], "app.js").ok(CHUNKS_OUT);
    out.one_warning(4, &["too many .. parts"]);
    // The unit folder away from its build: no listed file is where `root` says.
    let d = app("moved", &CHUNKS, |_, u| Some(u.encode()));
    d.write("away/x", "");
    std::fs::rename(d.path("dist/u"), d.path("away/u")).expect("move");
    let args = ["run", "--load-stats", "--unit-dir", "away/u", "dist/app.js"];
    let out = ep9_in(&d.0, &args, &[]).ok(CHUNKS_OUT);
    out.one_warning(4, &["units.json: none of the 4 listed files is below "]);
    // One of them is there: the folder opens. No file in the list: nothing to say.
    d.write("away/a.js", CHUNKS[1].1);
    let out = ep9_in(&d.0, &args, &[]).ok(CHUNKS_OUT);
    assert!(out.warnings().is_empty(), "{out:?}");
    d.write("away/u/units.json", units_json(&[]));
    std::fs::remove_file(d.path("away/a.js")).expect("remove");
    let out = ep9_in(&d.0, &args, &[]).ok(CHUNKS_OUT);
    assert!(out.warnings().is_empty(), "{out:?}");
}

/// A file with a syntax error and a unit of its text before: 1 warning and the error of the text,
/// with a package type and with none (node's syntax detection).
#[test]
fn a_syntax_error_in_a_listed_file() {
    let chunks = [("app.js", "import './b.js';\n"), ("b.js", "export {};\n")];
    let d = app("syntax-run", &chunks, |_, u| Some(u.encode()));
    d.write("dist/app.js", "import './b.js';\nprint(1;\n");
    for package in ["{ \"type\": \"module\" }\n", "{}\n"] {
        d.write("dist/package.json", package);
        let plain = ep9_in(&d.0, &["run", "dist/app.js"], &[]);
        assert_eq!(plain.code, Some(1), "{plain:?}");
        let out = run_app(&d, &[], "app.js");
        assert_eq!((out.code, out.stdout.as_str()), (Some(1), ""), "{out:?}");
        assert_eq!(out.program_stderr(), plain.stderr.trim_end(), "{out:?}");
        assert_eq!(out.units(), ["stale app.js"], "{package}: {out:?}");
        assert_eq!(out.warnings().len(), 1, "{package}: {out:?}");
    }
}

/// No link leads out of the unit folder: a good unit outside it is not read.
#[cfg(unix)]
#[test]
fn a_link_out_of_the_unit_folder_is_not_followed() {
    use std::os::unix::fs::symlink;
    let d = app("links", &CHUNKS, |file, u| {
        (file != "a.js").then(|| u.encode())
    });
    d.write("out/a.ep9u", unit_of(true, CHUNKS[1].1).encode());
    let link = d.path("dist/u/a.js.ep9u");
    symlink(d.path("out/a.ep9u"), &link).expect("a link");
    let out = run_app(&d, &[], "app.js").ok(CHUNKS_OUT);
    out.one_warning(
        1,
        &["warning: a.js: ", "(load-error: ", "a link leads out of"],
    );
    // A folder link on the way.
    std::fs::remove_file(&link).expect("remove");
    symlink(d.path("out"), d.path("dist/u/far")).expect("a link");
    let json = std::fs::read_to_string(d.path("dist/u/units.json")).expect("read");
    d.write(
        "dist/u/units.json",
        json.replacen("\"a.js.ep9u\"", "\"far/a.ep9u\"", 1),
    );
    let out = run_app(&d, &[], "app.js").ok(CHUNKS_OUT);
    out.one_warning(1, &["warning: a.js: ", "a link leads out of"]);
    // A link that stays in the folder is a file of the folder.
    std::fs::rename(d.path("out/a.ep9u"), d.path("dist/u/real.ep9u")).expect("move");
    symlink(d.path("dist/u/real.ep9u"), d.path("dist/u/a.js.ep9u")).expect("a link");
    d.write("dist/u/units.json", json.as_bytes());
    let out = run_app(&d, &[], "app.js").ok(CHUNKS_OUT);
    assert!(
        out.warnings().is_empty() && out.stat("compiles") == 0,
        "{out:?}"
    );
    // units.json itself.
    d.write("out/units.json", json);
    std::fs::remove_file(d.path("dist/u/units.json")).expect("remove");
    symlink(d.path("out/units.json"), d.path("dist/u/units.json")).expect("a link");
    let out = run_app(&d, &[], "app.js").ok(CHUNKS_OUT);
    out.one_warning(4, &["units.json cannot be read: a link leads out of"]);
    // The whole unit folder by a link is the folder that the user names.
    symlink(d.path("dist/u"), d.path("u2")).expect("a link");
    std::fs::remove_file(d.path("dist/u/units.json")).expect("remove");
    std::fs::rename(d.path("out/units.json"), d.path("dist/u/units.json")).expect("move");
    let args = ["run", "--load-stats", "--unit-dir", "u2", "dist/app.js"];
    let out = ep9_in(&d.0, &args, &[]).ok(CHUNKS_OUT);
    assert_eq!((out.stat("compiles"), out.stat("units")), (0, 4), "{out:?}");
}

/// A listed name that is a link to a chunk file is a name of that file; the real name comes first.
#[cfg(unix)]
#[test]
fn a_listed_name_can_be_a_link() {
    use std::os::unix::fs::symlink;
    let d = app("name-links", &CHUNKS, |_, u| Some(u.encode()));
    symlink(d.path("dist/a.js"), d.path("dist/z.js")).expect("a link");
    let json = std::fs::read_to_string(d.path("dist/u/units.json")).expect("read");
    d.write(
        "dist/u/units.json",
        json.replacen("\"file\": \"a.js\"", "\"file\": \"z.js\"", 1),
    );
    let out = run_app(&d, &[], "app.js").ok(CHUNKS_OUT);
    assert!(out.warnings().is_empty(), "{out:?}");
    assert_eq!((out.stat("compiles"), out.stat("units")), (0, 4), "{out:?}");
    assert!(out.units().contains(&"load z.js"), "{out:?}");
    assert!(!out.units().contains(&"load a.js"), "{out:?}");
}

/// `ep9 run` takes its own JS files from the units in the binary: it compiles only the small texts
/// around the entry. The program sees the same functions (`toString` reads the text).
#[test]
fn the_runtime_compiles_none_of_its_own_files() {
    let d = app("own-files", &CHUNKS, |_, u| Some(u.encode()));
    d.write(
        "dist/own.js",
        "import { EventEmitter } from 'node:events';\nimport { inspect } from 'node:util';\n\
         const e = new EventEmitter();\ne.on('x', (v) => print(inspect({ v })));\ne.emit('x', 1);\n\
         print(String(EventEmitter.prototype.emit).startsWith('function emit'));\n",
    );
    let out = ep9_in(&d.0, &["run", "--load-stats", "dist/own.js"], &[]);
    assert_eq!(out.code, Some(0), "{out:?}");
    assert!(out.stdout.starts_with("{ v: 1 }\n"), "{out:?}");
    assert!(out.stat("host-compiles") <= 4, "{out:?}");
}

/// 2 files with one text: each one is its own module, from its own unit or from one unit.
#[test]
fn two_files_with_the_same_text() {
    const SAME: &str = "globalThis.n = (globalThis.n ?? 0) + 1;\nexport const id = globalThis.n;\n";
    let chunks = [
        (
            "app.js",
            "import { id as a } from './x.js';\nimport { id as b } from './y.js';\nprint(a, b, n);\n",
        ),
        ("x.js", SAME),
        ("y.js", SAME),
    ];
    let d = app("same", &chunks, |_, u| Some(u.encode()));
    let all = ["load app.js", "load x.js", "load y.js"];
    run_app(&d, &[], "app.js").ok("1 2 2\n").all_loaded(&all);
    let one = [
        ("app.js", Some("app.js.ep9u")),
        ("x.js", Some("x.js.ep9u")),
        ("y.js", Some("x.js.ep9u")),
    ];
    d.write("dist/u/units.json", units_json(&one));
    run_app(&d, &[], "app.js").ok("1 2 2\n").all_loaded(&all);
}

/// A program with no chunk of the index in it runs as with no unit folder.
#[test]
fn a_program_outside_the_build_is_compiled_with_no_warning() {
    let d = app("other", &CHUNKS, |_, u| Some(u.encode()));
    d.write("main.mjs", "import { x } from './x.mjs';\nprint(x);\n");
    d.write("x.mjs", "export const x = 'x';\n");
    let args = ["run", "--load-stats", "--unit-dir", "dist/u", "main.mjs"];
    let out = ep9_in(&d.0, &args, &[]).ok("x\n");
    assert_eq!((out.stat("compiles"), out.stat("units")), (2, 0), "{out:?}");
    assert!(out.warnings().is_empty(), "{out:?}");
    // A chunk of the build under a program that is not in it.
    d.write(
        "main.mjs",
        "import { s } from './dist/chunks/shared.js';\nprint(s.n);\n",
    );
    let out = ep9_in(&d.0, &args, &[]).ok("1\n");
    assert_eq!(
        (out.stat("compiles"), out.units()),
        (1, vec!["load chunks/shared.js"])
    );
}

/// `.js` files with no package type: a unit with an import or export entry needs no syntax check;
/// a listed CommonJS file never takes a unit. CRLF texts and errors are as with no unit.
#[test]
fn files_with_no_package_type_and_other_texts() {
    let chunks = [
        (
            "app.js",
            "import './crlf.js';\r\nimport './tla.js';\r\nprint('app');\r\n",
        ),
        (
            "crlf.js",
            "export const c = 1;\r\nprint(`a\r\nb`.length);\r\n",
        ),
        ("tla.js", "await 0;\nprint('tla');\n"),
        ("c.js", "var c = 1;\nprint(typeof module, c);\n"),
        (
            "throws.js",
            "#!/usr/bin/env ep9\nexport {};\n\nthrow new Error('here');\n",
        ),
    ];
    let d = app("detect", &chunks, |_, u| Some(u.encode()));
    d.write("dist/package.json", "{}\n");
    let out = run_app(&d, &[], "app.js").ok("3\ntla\napp\n");
    // Only the CommonJS form of tla.js, which has no import and no export.
    assert_eq!((out.stat("compiles"), out.stat("units")), (1, 3), "{out:?}");
    assert!(out.warnings().is_empty(), "{out:?}");
    let out = run_app(&d, &[], "c.js").ok("object 1\n");
    assert_eq!(out.units(), ["not-a-module c.js"], "{out:?}");
    out.one_warning(1, &["warning: c.js: ", "(not-a-module: "]);
    let plain = ep9_in(&d.0, &["run", "dist/throws.js"], &[]);
    let out = run_app(&d, &[], "throws.js");
    assert_eq!((out.code, plain.code), (Some(1), Some(1)), "{out:?}");
    assert!(plain.stderr.contains("throws.js:4:"), "{plain:?}");
    assert_eq!(out.program_stderr(), plain.stderr.trim_end(), "{out:?}");
    assert_eq!(out.units(), ["load throws.js"], "{out:?}");
}

// ---- TypeScript ----------------------------------------------------------------------------------

/// The unit of the TypeScript module `text`: its source section has the text of the file, and the unit
/// has the text without the types (`ep9c build --bytecode a.ts --module`).
fn typescript_unit(text: &str, set_class_fields: bool) -> TestUnit {
    let flags = ep9_bytecode::TsFlags {
        use_define_for_class_fields: !set_class_fields,
        ..ep9_bytecode::TsFlags::DEFAULT
    };
    let options = ep9_frontend::CompileOptions::default();
    let unit =
        ep9_frontend::compile_typescript(text, ep9_frontend::Goal::Module, flags, options).unwrap();
    let mut made = a1::bytecode_unit(&unit, text, &HostInfo::current());
    let build = HostInfo::current().engine_build_id;
    made.sections[0].1 = ep9_unit::cache::entry_unit_bytes(&unit, &build);
    made
}

const TYPED: [(&str, &str); 2] = [
    (
        "app.ts",
        "import type { T } from './shape.ts';\nimport { Box, twice } from './shape.ts';\n\
         const b: Box<number> = new Box<number>(20);\nlet t: T = twice(b.v as number);\n\
         print(t, twice.toString().includes('number'), twice.length);\n\
         try { b.fail(); } catch (e: unknown) { print((e as Error).stack!.split('\\n')[1]!.replace(/^.*\\//, '')); }\n",
    ),
    (
        "shape.ts",
        "export type T = number;\nclass Old { set v(x: unknown) { print('set'); } }\n\
         export class Box<V> extends Old {\n  v: V = 1 as V;\n  constructor(v: V) { super(); \
         this.v = v; }\n  fail(): never { throw new Error('no'); }\n}\n\
         export function twice(x: number): number { return x * 2; }\n",
    ),
];
const TYPED_OUT: &str = "40 false 1\nshape.ts:6:25)\n";

fn typed_app(name: &str, set_class_fields: bool) -> Dir {
    let d = Dir::new(name);
    d.write("dist/package.json", "{ \"type\": \"module\" }\n");
    for (file, text) in TYPED {
        d.write(&format!("dist/{file}"), text);
        let unit = typescript_unit(text, set_class_fields).encode();
        d.write(&format!("dist/u/{file}.ep9u"), unit);
    }
    let entries = [
        ("app.ts", Some("app.ts.ep9u")),
        ("shape.ts", Some("shape.ts.ep9u")),
    ];
    d.write("dist/u/units.json", units_json(&entries));
    d
}

/// TypeScript modules run from their units with no compile; also when only the imports say that the
/// files are modules.
#[test]
fn typescript_modules_run_from_their_units() {
    let d = typed_app("typed", false);
    let loaded = ["load app.ts", "load shape.ts"];
    ep9_in(&d.0, &["run", "dist/app.ts"], &[]).ok(TYPED_OUT);
    run_app(&d, &[], "app.ts").ok(TYPED_OUT).all_loaded(&loaded);
    d.write("dist/package.json", "{}\n");
    run_app(&d, &[], "app.ts").ok(TYPED_OUT).all_loaded(&loaded);
}

/// What makes a TypeScript unit stale: another text, also if only a type changed; a tsconfig.json that
/// gives class fields the other meaning; a unit of the JavaScript text, and the other way round.
#[test]
fn a_stale_typescript_unit_is_compiled_with_one_warning() {
    let d = typed_app("typed-stale", false);
    let other = TYPED[1].1.replacen("T = number", "T = string", 1);
    d.write("dist/shape.ts", other);
    let out = run_app(&d, &[], "app.ts").ok(TYPED_OUT);
    out.one_warning(1, &["warning: shape.ts: ", "(stale: the text of the file "]);

    let d = typed_app("typed-options", false);
    let set = "{ \"compilerOptions\": { \"useDefineForClassFields\": false } }";
    d.write("dist/tsconfig.json", set);
    let set_out = format!("set\nset\n{}", TYPED_OUT.replacen("40", "NaN", 1));
    ep9_in(&d.0, &["run", "dist/app.ts"], &[]).ok(&set_out);
    let out = run_app(&d, &[], "app.ts").ok(&set_out);
    assert_eq!(out.stat("compiles"), 2, "{out:?}");
    assert_eq!(out.warnings().len(), 2, "{out:?}");
    assert!(
        out.stderr
            .contains("(stale: the unit was made with other TypeScript options)")
    );
    let d = typed_app("typed-set", true);
    d.write("dist/tsconfig.json", set);
    let loaded = ["load app.ts", "load shape.ts"];
    run_app(&d, &[], "app.ts").ok(&set_out).all_loaded(&loaded);

    let text = "export const n = 1;\nprint(n);\n";
    for (file, unit) in [
        ("a.ts", unit_of(true, text)),
        ("a.js", typescript_unit(text, false)),
    ] {
        let d = Dir::new("typed-kind");
        d.write("dist/package.json", "{ \"type\": \"module\" }\n");
        d.write(&format!("dist/{file}"), text);
        d.write("dist/u/a.ep9u", unit.encode());
        d.write("dist/u/units.json", units_json(&[(file, Some("a.ep9u"))]));
        run_app(&d, &[], file)
            .ok("1\n")
            .one_warning(1, &["(stale: the unit "]);
    }
}

/// A TypeScript file that is CommonJS takes no unit, and a module that only its `await` shows takes its own.
#[test]
fn a_typescript_file_with_no_import_and_no_export() {
    for (text, want, units, compiles) in [
        (
            "var n: number = 1;\nprint(typeof module, n);\n",
            "object 1\n",
            "not-a-module a.ts",
            None,
        ),
        (
            "const n: number = await 2;\nprint(n);\n",
            "2\n",
            "load a.ts",
            Some(0),
        ),
    ] {
        let d = Dir::new("typed-detect");
        d.write("dist/package.json", "{}\n");
        d.write("dist/a.ts", text);
        d.write("dist/u/a.ep9u", typescript_unit(text, false).encode());
        d.write("dist/u/units.json", units_json(&[("a.ts", Some("a.ep9u"))]));
        let out = run_app(&d, &[], "a.ts").ok(want);
        assert_eq!(out.units(), [units], "{out:?}");
        assert_eq!(
            out.warnings().len(),
            usize::from(compiles.is_none()),
            "{out:?}"
        );
    }
}
