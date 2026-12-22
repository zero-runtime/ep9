//! The unit hook and the counts of `load.rs`, with a unit source of the tests: `ep9_rt` has no
//! unit reader (the real one is tested in `crates/ep9_cli/tests/a1.rs`).
//!
//! The "unit folder" of a test is a folder `u` with a file `index`: one line `<file> <how>` for
//! each listed file. `how`: `unit` (a unit of the text that is asked for) or the name of an outcome
//! that gives no unit; `native` gives a unit with the outcome `bytecode`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use ep9_frontend::{CompileOptions, SourceOpts};

use super::*;
use crate::options::{ClockKind, Entry, EntryKind, RuntimeOptions, Stdio};

/// The time guard of each run: the programs here end in much less than a second.
const LIMIT: Duration = Duration::from_secs(60);

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str, files: &[(&str, &str)]) -> Dir {
        let d = std::env::temp_dir().join(format!("ep9-rt-load-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("u")).expect("a test directory");
        for (file, text) in files {
            std::fs::write(d.join(file), text).expect("a test file");
        }
        Dir(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Listed(Vec<(PathBuf, String, String)>);

impl UnitSource for Listed {
    fn name(&self, path: &Path) -> Option<&str> {
        let e = self.0.iter().find(|(p, ..)| p == path)?;
        Some(&e.1)
    }

    fn open(&self, path: &Path, text: &str) -> Option<Asked> {
        let (_, file, how) = self.0.iter().find(|(p, ..)| p == path)?;
        let unit =
            || ep9_frontend::compile(text, SourceOpts::module(), CompileOptions::default()).ok();
        let (outcome, unit) = match how.as_str() {
            "unit" => (Outcome::Load, unit()),
            "native" => (Outcome::Bytecode, unit()),
            "stale" => (Outcome::Stale, None),
            "missing" => (Outcome::Missing, None),
            other => panic!("{other}"),
        };
        Some(Asked {
            file: file.clone(),
            outcome,
            reason: if outcome == Outcome::Load { "" } else { "why" }.to_string(),
            unit,
        })
    }
}

fn open(dir: &Path) -> Result<Box<dyn UnitSource>, String> {
    let index = std::fs::read_to_string(dir.join("index")).map_err(|_| "no index".to_string())?;
    let root = real_path(dir).expect("the folder");
    let root = root.parent().expect("a parent");
    let listed = index.lines().map(|l| {
        let (file, how) = l.split_once(' ').expect("<file> <how>");
        let path = real_path(&root.join(file)).expect("a listed file");
        (path, file.to_string(), how.to_string())
    });
    Ok(Box::new(Listed(listed.collect())))
}

/// Runs `entry` in `d` (with the units of `u/index` if it has one): the status and the output.
fn run(d: &Dir, entry: Entry, units: bool, load_stats: bool) -> (u8, String) {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let opts = RuntimeOptions {
        entry,
        cwd: Some(d.0.clone()),
        stdio: Stdio::Capture(Arc::clone(&buf)),
        clock: ClockKind::Test,
        units: units.then(|| UnitFolder {
            dir: PathBuf::from("u"),
            open,
        }),
        load_stats,
        ..RuntimeOptions::default()
    };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || tx.send(crate::run(opts)));
    let status = rx.recv_timeout(LIMIT).expect("the run ends in 60 s");
    let out = String::from_utf8(buf.lock().expect("the output").clone()).expect("UTF-8");
    (status, out)
}

fn file(name: &str) -> Entry {
    Entry::File(PathBuf::from(name))
}

/// The output without the stats lines and the warnings.
fn program(out: &str) -> String {
    let ours = |l: &&str| !l.starts_with("load-stats: ") && !l.starts_with("warning: ");
    out.lines().filter(ours).collect::<Vec<&str>>().join("\n")
}

fn warnings(out: &str) -> Vec<&str> {
    out.lines().filter(|l| l.starts_with("warning: ")).collect()
}

/// The last value of `key`.
fn last(out: &str, key: &str) -> u64 {
    let prefix = format!("load-stats: {key} ");
    let mut values = out.lines().filter_map(|l| l.strip_prefix(&prefix));
    let last = values
        .next_back()
        .unwrap_or_else(|| panic!("no {key}: {out}"));
    last.parse().expect("a number")
}

/// The `unit` lines, sorted, each one once.
fn units(out: &str) -> Vec<&str> {
    let lines = out.lines();
    let mut v: Vec<&str> = lines
        .filter_map(|l| l.strip_prefix("load-stats: unit "))
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

const MAIN: &str = "import { a } from './a.mjs';\nprint('main', a);\n\
                    const { b } = await import('./b.mjs');\nprint('b', b);\n";

#[test]
fn a_program_with_units_compiles_no_file() {
    let d = Dir::new(
        "units",
        &[
            ("main.mjs", MAIN),
            ("a.mjs", "export const a = 1;\n"),
            ("b.mjs", "export const b = 2;\n"),
            ("u/index", "main.mjs unit\na.mjs unit\nb.mjs unit\n"),
        ],
    );
    let (status, plain) = run(&d, file("main.mjs"), false, true);
    assert_eq!((status, program(&plain).as_str()), (0, "main 1\nb 2"));
    assert_eq!((last(&plain, "compiles"), last(&plain, "units")), (3, 0));
    assert_eq!(last(&plain, "string-compiles"), 0);
    assert!(last(&plain, "host-compiles") >= 2, "{plain}");

    let (status, out) = run(&d, file("main.mjs"), true, true);
    assert_eq!((status, program(&out).as_str()), (0, "main 1\nb 2"));
    assert_eq!((last(&out, "compiles"), last(&out, "units")), (0, 3));
    assert_eq!(units(&out), ["load a.mjs", "load b.mjs", "load main.mjs"]);
    assert_eq!(warnings(&out), [""; 0]);
    assert_eq!(last(&out, "host-compiles"), last(&plain, "host-compiles"));
}

#[test]
fn a_run_with_no_flag_prints_nothing_more() {
    let d = Dir::new(
        "quiet",
        &[
            ("main.mjs", MAIN),
            ("a.mjs", "export const a = 1;\n"),
            ("b.mjs", "export const b = 2;\n"),
            ("u/index", "main.mjs unit\na.mjs unit\n"),
        ],
    );
    for units in [false, true] {
        // b.mjs is not listed: a compile, and no line says so.
        let got = run(&d, file("main.mjs"), units, false);
        assert_eq!(got, (0, "main 1\nb 2\n".to_string()), "units {units}");
    }
}

#[test]
fn a_unit_that_is_not_used_gives_one_warning_and_a_compile() {
    let d = Dir::new(
        "warn",
        &[
            ("main.mjs", MAIN),
            ("a.mjs", "export const a = 1;\n"),
            ("b.mjs", "export const b = 2;\n"),
            ("u/index", "main.mjs native\na.mjs stale\nb.mjs missing\n"),
        ],
    );
    let (status, out) = run(&d, file("main.mjs"), true, true);
    assert_eq!((status, program(&out).as_str()), (0, "main 1\nb 2"));
    assert_eq!((last(&out, "compiles"), last(&out, "units")), (2, 3));
    assert_eq!(
        units(&out),
        ["bytecode main.mjs", "missing b.mjs", "stale a.mjs"]
    );
    assert_eq!(
        warnings(&out),
        [
            "warning: main.mjs: native part of the unit not used (bytecode: why)",
            "warning: a.mjs: bytecode unit not used (stale: why); compiled from its text",
            "warning: b.mjs: bytecode unit not used (missing: why); compiled from its text",
        ]
    );
}

#[test]
fn a_folder_that_does_not_open_gives_one_warning() {
    let d = Dir::new(
        "folder",
        &[
            ("main.mjs", MAIN),
            ("a.mjs", "export const a = 1;\n"),
            ("b.mjs", "export const b = 2;\n"),
        ],
    );
    let (status, out) = run(&d, file("main.mjs"), true, true);
    assert_eq!((status, program(&out).as_str()), (0, "main 1\nb 2"));
    assert_eq!((last(&out, "compiles"), last(&out, "units")), (3, 0));
    let w = warnings(&out);
    assert_eq!(w.len(), 1, "{out}");
    assert!(
        w[0].ends_with(
            ": bytecode units not used (no index); every file is compiled from its text"
        ),
        "{out}"
    );
}

/// A `.js` file with no package type (node's syntax detection). A unit with an import or export
/// entry needs no check; one with no such entry is used after the check, which counts.
#[test]
fn a_detect_file_with_an_import_or_export_needs_no_check() {
    let d = Dir::new(
        "detect",
        &[
            (
                "main.js",
                "import './dep.js';\nimport './tla.js';\nprint('main');\n",
            ),
            ("dep.js", "export {};\nexport const x = 1;\nprint('dep');\n"),
            ("tla.js", "await 0;\nprint('tla');\n"),
            ("u/index", "main.js unit\ndep.js unit\ntla.js unit\n"),
        ],
    );
    let want = "dep\ntla\nmain";
    let (status, plain) = run(&d, file("main.js"), false, true);
    assert_eq!((status, program(&plain).as_str()), (0, want));
    // Each file: the CommonJS form, the module check, the compile.
    assert_eq!(last(&plain, "compiles"), 9);
    let (status, out) = run(&d, file("main.js"), true, true);
    assert_eq!((status, program(&out).as_str()), (0, want));
    // Only the 2 checks of tla.js.
    assert_eq!((last(&out, "compiles"), last(&out, "units")), (2, 3));
    assert_eq!(units(&out), ["load dep.js", "load main.js", "load tla.js"]);
    // The same as the entry.
    let (status, out) = run(&d, file("tla.js"), true, true);
    assert_eq!((status, program(&out).as_str()), (0, "tla"));
    assert_eq!((last(&out, "compiles"), last(&out, "units")), (2, 1));
}

/// A CommonJS text never takes a unit: as the entry, under import, by its format or by detection.
#[test]
fn a_listed_file_that_is_no_module_is_compiled() {
    let d = Dir::new(
        "cjs",
        &[
            (
                "main.mjs",
                "import c from './c.cjs';\nimport d from './d.js';\nprint(c, d);\n",
            ),
            ("c.cjs", "module.exports = 'c';\n"),
            ("d.js", "module.exports = 'd';\nprint(typeof require);\n"),
            ("u/index", "main.mjs unit\nc.cjs unit\nd.js unit\n"),
        ],
    );
    let (status, out) = run(&d, file("main.mjs"), true, true);
    assert_eq!((status, program(&out).as_str()), (0, "function\nc d"));
    assert_eq!(
        units(&out),
        ["load main.mjs", "not-a-module c.cjs", "not-a-module d.js"]
    );
    assert_eq!(warnings(&out).len(), 2, "{out}");
    for (entry, name) in [
        (file("c.cjs"), "c.cjs"),
        (file("d.js"), "d.js"),
        (Entry::Script(PathBuf::from("main.mjs")), "main.mjs"),
    ] {
        let (_, out) = run(&d, entry, true, true);
        assert_eq!(units(&out), [format!("not-a-module {name}")], "{out}");
        assert_eq!(warnings(&out).len(), 1, "{out}");
        assert!(last(&out, "compiles") >= 1, "{out}");
    }
}

/// The same for a `require`: one line and one warning for each listed file, also when it is required
/// and imported, and when its text does not compile. A file that is not listed gives none.
#[test]
fn a_listed_file_under_require_is_reported() {
    let d = Dir::new(
        "require",
        &[
            (
                "main.cjs",
                "print(require('./c.cjs'), require('./d.js'), require('./c.cjs'), require('./e.cjs'));\n\
                 try { require('./bad.js'); } catch (e) { print(e.name); }\n\
                 import('./d.js').then((m) => print(m.default));\n",
            ),
            ("c.cjs", "module.exports = 'c';\n"),
            ("d.js", "module.exports = 'd';\n"),
            ("e.cjs", "module.exports = 'e';\n"),
            ("bad.js", "print(1;\n"),
            ("u/index", "c.cjs unit\nd.js unit\nbad.js stale\n"),
        ],
    );
    let (status, out) = run(&d, file("main.cjs"), true, true);
    assert_eq!(
        (status, program(&out).as_str()),
        (0, "c d c e\nSyntaxError\nd"),
        "{out}"
    );
    assert_eq!(
        units(&out),
        [
            "not-a-module bad.js",
            "not-a-module c.cjs",
            "not-a-module d.js"
        ]
    );
    assert_eq!(warnings(&out).len(), 3, "{out}");
}

#[test]
fn each_compile_counts_by_what_it_reads() {
    let d = Dir::new(
        "counts",
        &[
            ("r.cjs", "module.exports = 1;\n"),
            (
                "main.cjs",
                "eval('1');\nnew Function('return 1')();\n\
                 require('node:vm').runInThisContext('2');\nrequire('./r.cjs');\n",
            ),
        ],
    );
    let (status, out) = run(&d, file("main.cjs"), false, true);
    assert_eq!((status, program(&out).as_str()), (0, ""), "{out}");
    assert_eq!(last(&out, "compiles"), 2);
    assert_eq!(last(&out, "string-compiles"), 3);
    // -e text is a string of the command line, its syntax checks too.
    let eval = |code: &str, kind| {
        let entry = Entry::Eval {
            code: code.to_string(),
            kind,
        };
        let (status, out) = run(&d, entry, false, true);
        assert_eq!(status, 0, "{out}");
        (last(&out, "compiles"), last(&out, "string-compiles"))
    };
    assert_eq!(eval("1", EntryKind::Script), (0, 1));
    assert_eq!(eval("1", EntryKind::Auto), (0, 1));
    assert_eq!(eval("await 0;", EntryKind::Module), (0, 1));
    assert_eq!(eval("await 0;", EntryKind::Auto), (0, 4));
    assert_eq!(eval("import './r.cjs';", EntryKind::Module), (1, 1));
}

/// What comes after turn 0 gives its line at once, and the block comes again at the end.
#[test]
fn a_late_module_gives_its_lines_at_once() {
    let d = Dir::new(
        "late",
        &[
            (
                "main.mjs",
                "setTimeout(async () => { await import('./a.mjs'); await import('./b.mjs');\n\
                 print('late'); }, 5);\nprint('main');\n",
            ),
            ("a.mjs", "export const a = 1;\n"),
            ("b.mjs", "export const b = 2;\n"),
            ("u/index", "main.mjs unit\na.mjs unit\n"),
        ],
    );
    let (status, out) = run(&d, file("main.mjs"), true, true);
    assert_eq!(status, 0, "{out}");
    let lines: Vec<&str> = out
        .lines()
        .filter(|l| !l.contains("host-compiles"))
        .collect();
    assert_eq!(
        lines,
        [
            "main",
            "load-stats: compiles 0",
            "load-stats: string-compiles 0",
            "load-stats: units 1",
            "load-stats: unit load main.mjs",
            "load-stats: units 2",
            "load-stats: unit load a.mjs",
            "load-stats: compiles 1",
            "late",
            "load-stats: compiles 1",
            "load-stats: string-compiles 0",
            "load-stats: units 2",
            "load-stats: unit load main.mjs",
            "load-stats: unit load a.mjs",
        ]
    );
    // Nothing late: one block.
    let (_, out) = run(&d, file("a.mjs"), true, true);
    assert_eq!(out.matches("load-stats: compiles ").count(), 1, "{out}");
}

/// A module that each realm loads again asks again: one line and one warning for the file.
#[test]
fn a_second_realm_gives_no_second_line() {
    let d = Dir::new(
        "realm",
        &[
            (
                "main.mjs",
                "import vm from 'node:vm';\n\
                 const importModuleDynamically = vm.constants.USE_MAIN_CONTEXT_DEFAULT_LOADER;\n\
                 for (let i = 0; i < 4; i++) {\n\
                   const p = vm.runInNewContext(`import('./a.mjs')`, {}, { importModuleDynamically });\n\
                   print((await p).a);\n\
                 }\n",
            ),
            ("a.mjs", "export const a = 1;\n"),
            ("u/index", "main.mjs unit\na.mjs stale\n"),
        ],
    );
    let (status, out) = run(&d, file("main.mjs"), true, true);
    assert_eq!((status, program(&out).as_str()), (0, "1\n1\n1\n1"), "{out}");
    assert_eq!(units(&out), ["load main.mjs", "stale a.mjs"]);
    assert_eq!((warnings(&out).len(), last(&out, "units")), (1, 2));
    // The second sight of the unit cache (module/units.rs): 2 compiles, then hits.
    assert_eq!(last(&out, "compiles"), 2);
}

/// The table of the runtime's own files gives a unit only for the text that it was made from: another
/// text of the same length, damaged bytes and a wrong length give none, so the text is compiled.
#[test]
fn a_host_unit_serves_its_own_text_only() {
    let compile = |text: &str| {
        let strict = ep9_frontend::Strictness::Strict;
        ep9_frontend::compile_script_with_completion(text, strict).expect("compiles")
    };
    let bytes_of = |text: &str| -> &'static [u8] {
        let mut unit = compile(text).into_inner();
        unit.source = None;
        Box::leak(unit.to_bytes().into_boxed_slice())
    };
    let (one, two, other) = ("(() => 1)", "(() => 2)", "(() => 3)");
    let units = [one, two].map(|text| HostUnit {
        source_len: text.len(),
        bytes: bytes_of(text),
    });
    assert_eq!(unit_in(&units, one), Some(compile(one)));
    assert_eq!(unit_in(&units, two), Some(compile(two)));
    assert_eq!(unit_in(&units, other), None);
    assert_eq!(unit_in(&units, "(() => 10)"), None);
    assert_eq!(unit_in(&[], one), None);
    let good = units[0].bytes;
    for at in 0..good.len() {
        let mut bad = good.to_vec();
        bad[at] ^= 0x40;
        let bad = [HostUnit {
            source_len: one.len(),
            bytes: Box::leak(bad.into_boxed_slice()),
        }];
        // The content hash leaves out the build id, a label that the runtime does not read here.
        if let Some(unit) = unit_in(&bad, one) {
            let mut unit = unit.into_inner();
            unit.header.engine_build_id = [0; 16];
            assert_eq!(unit, compile(one).into_inner(), "byte {at}");
        }
    }
}
