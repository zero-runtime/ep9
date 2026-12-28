//! The unit hook and the counts of `load.rs`, with a unit source of the tests: `ep9_rt` has no
//! unit reader (the real one is tested in `crates/ep9_cli/tests/a1.rs`).
//!
//! The "unit folder" of a test is a folder `u` with a file `index`: one line `<file> <how>` for
//! each listed file. `how`: `unit` (a unit of the text that is asked for) or the name of an outcome
//! that gives no unit; `native` gives a unit with the outcome `bytecode`; `slow` waits first.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use ep9_bytecode::TsFlags;
use ep9_frontend::{CompileOptions, Goal, SourceOpts, Strictness};

use super::*;
use crate::module::wrap_source;
use crate::options::{ClockKind, Entry, EntryKind, RuntimeOptions, Stdio};

/// The time guard of each run: the programs here end in much less than a second.
const LIMIT: Duration = Duration::from_secs(60);

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str, files: &[(&str, &str)]) -> Dir {
        let d = std::env::temp_dir().join(format!("ep9-rt-load-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("u")).expect("a test directory");
        std::fs::create_dir_all(d.join("lib")).expect("a test directory");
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

/// Each call of [`Listed::open`]: the file, and whether the isolate thread of [`crate::run`] made it.
static OPENS: Mutex<Vec<(PathBuf, bool)>> = Mutex::new(Vec::new());

/// Takes the calls for the files of `d` out of [`OPENS`]: the files that the isolate thread opened, and
/// the ones that another thread did.
fn opens(d: &Dir) -> [Vec<String>; 2] {
    let root = real_path(&d.0).expect("the folder");
    let mut opens = lock(&OPENS);
    let mut found = [Vec::new(), Vec::new()];
    opens.retain(|(path, isolate)| {
        let Ok(name) = path.strip_prefix(&root) else {
            return true;
        };
        let name = name.display().to_string().replace('\\', "/");
        found[usize::from(!isolate)].push(name);
        false
    });
    found
}

impl UnitSource for Listed {
    fn files(&self) -> usize {
        self.0.len()
    }

    fn name(&self, path: &Path) -> Option<&str> {
        let e = self.0.iter().find(|(p, ..)| p == path)?;
        Some(&e.1)
    }

    fn open(&self, path: &Path, text: &str) -> Option<Asked> {
        let (_, file, how) = self.0.iter().find(|(p, ..)| p == path)?;
        let isolate = std::thread::current().name() == Some("ep9rt-isolate");
        lock(&OPENS).push((path.to_path_buf(), isolate));
        let unit =
            || ep9_frontend::compile(text, SourceOpts::module(), CompileOptions::default()).ok();
        let (outcome, unit) = match how.as_str() {
            "unit" => (Outcome::Load, unit()),
            "native" => (Outcome::Bytecode, unit()),
            "stale" => (Outcome::Stale, None),
            "missing" => (Outcome::Missing, None),
            // Ends when the test writes `<file>.go`.
            "slow" => {
                let start = std::time::Instant::now();
                while !path.with_extension("go").exists() {
                    assert!(start.elapsed() < LIMIT, "no {path:?} go");
                    std::thread::sleep(Duration::from_millis(1));
                }
                (Outcome::Load, unit())
            }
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

/// Runs `entry` in `d` (with the units of `u/index` if it has one): the status and the output. Once with
/// the units opened ahead ([`Ahead`]) and once with all work on the isolate thread: the same answer.
fn run(d: &Dir, entry: Entry, units: bool, load_stats: bool) -> (u8, String) {
    let on_one_thread = |opts| crate::Runtime::new(opts).expect("a runtime").run_main();
    let alone = run_with(d, entry.clone(), units, load_stats, on_one_thread);
    let ahead = run_with(d, entry, units, load_stats, crate::run);
    assert_eq!(ahead, alone);
    ahead
}

/// [`run`] with `run` on a new thread.
fn run_with(
    d: &Dir,
    entry: Entry,
    units: bool,
    load_stats: bool,
    run: impl FnOnce(RuntimeOptions) -> u8 + Send + 'static,
) -> (u8, String) {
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
    let thread = std::thread::Builder::new().stack_size(opts.stack_mib << 20);
    let thread = thread.spawn(move || tx.send(run(opts)));
    let status = rx.recv_timeout(LIMIT).expect("the run ends in 60 s");
    drop(thread);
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
/// entry needs no check; one with no such entry is used after the CommonJS form, which counts.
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
    // Each file: the CommonJS form, then the module; the entry has a module check between them.
    assert_eq!(last(&plain, "compiles"), 7);
    let (status, out) = run(&d, file("main.js"), true, true);
    assert_eq!((status, program(&out).as_str()), (0, want));
    // Only the CommonJS form of tla.js.
    assert_eq!((last(&out, "compiles"), last(&out, "units")), (1, 3));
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
    let table = |texts: &[&str]| {
        let unit = |text: &&str| HostUnit {
            source_len: text.len(),
            kind: HostKind::JsScript,
            raw_hash: None,
            bytes: bytes_of(text),
        };
        HostUnits::new(texts.iter().map(unit).collect())
    };
    // In each order: a unit that is open answers for its own text only, and a text that found the wrong
    // unit first leaves it closed for the right one.
    for texts in [
        [one, two, other, one, two],
        [two, one, two, other, one],
        [other, two, two, one, other],
    ] {
        let units = table(&[one, two]);
        for text in texts {
            let want = (text != other).then(|| compile(text));
            assert_eq!(
                units.open(text, HostKind::JsScript),
                want,
                "{text} in {texts:?}"
            );
            assert_eq!(
                units.open(text, HostKind::TsScript),
                None,
                "JS unit must not match TS"
            );
            assert_eq!(
                units.open(text, HostKind::JsModule),
                None,
                "Script unit must not match Module"
            );
        }
        assert_eq!(units.open("(() => 10)", HostKind::JsScript), None);
    }
    assert_eq!(table(&[]).open(one, HostKind::JsScript), None);
    let good = bytes_of(one);
    for at in 0..good.len() {
        let mut bad = good.to_vec();
        bad[at] ^= 0x40;
        let bad = HostUnits::new(vec![HostUnit {
            source_len: one.len(),
            kind: HostKind::JsScript,
            raw_hash: None,
            bytes: Box::leak(bad.into_boxed_slice()),
        }]);
        // The content hash leaves out the build id, a label that the runtime does not read here.
        if let Some(unit) = bad.open(one, HostKind::JsScript) {
            let mut unit = unit.into_inner();
            unit.header.engine_build_id = [0; 16];
            assert_eq!(unit, compile(one).into_inner(), "byte {at}");
        }
    }
}

/// TypeScript host units with erased types match by their binding digest (`host_ts_digest`), carry
/// their stripped source inside `bytes`, reject same-length collisions (both TS and JS), swapped
/// directory associations, wrong language or code-kind tags, missing source sections, and any
/// flipped byte.
#[test]
fn a_typescript_host_unit_serves_its_own_text_only() {
    let compile_ts = |text: &str| {
        ep9_frontend::compile_typescript_script_with_completion(
            text,
            Strictness::Strict,
            TsFlags::DEFAULT,
        )
        .expect("compiles")
    };
    let compile_ts_mod = |text: &str| {
        ep9_frontend::compile_typescript(
            text,
            Goal::Module,
            TsFlags::DEFAULT,
            CompileOptions::default(),
        )
        .expect("compiles")
    };
    let host_unit_of = |text: &str, kind: HostKind| -> HostUnit {
        let mut unit = match kind {
            HostKind::TsScript => compile_ts(text),
            HostKind::TsModule => compile_ts_mod(text),
            _ => unreachable!(),
        }
        .into_inner();
        let keep_stripped = unit.source.as_deref() != Some(text);
        if !keep_stripped {
            unit.source = None;
        }
        let bytes: &'static [u8] = Box::leak(unit.to_bytes().into_boxed_slice());
        let raw_hash = keep_stripped.then(|| host_ts_digest(text.as_bytes(), bytes));
        HostUnit {
            source_len: text.len(),
            kind,
            raw_hash,
            bytes,
        }
    };
    let ts1 = "((x: number): number => x + 1)";
    let ts2 = "((x: number): number => x + 2)";
    let ts3 = "((x: number): number => x + 3)";
    let js_same_len = "((x        )         => x + 1)";
    assert_eq!(ts1.len(), ts2.len());
    assert_eq!(ts1.len(), ts3.len());
    assert_eq!(ts1.len(), js_same_len.len());
    let js_unit = {
        let mut u = ep9_frontend::compile_script_with_completion(js_same_len, Strictness::Strict)
            .expect("compiles")
            .into_inner();
        u.source = None;
        HostUnit {
            source_len: js_same_len.len(),
            kind: HostKind::JsScript,
            raw_hash: None,
            bytes: Box::leak(u.to_bytes().into_boxed_slice()),
        }
    };
    let units = HostUnits::new(vec![
        host_unit_of(ts1, HostKind::TsScript),
        js_unit,
        host_unit_of(ts2, HostKind::TsScript),
    ]);
    for text in [ts1, js_same_len, ts2, ts3, ts1, ts2, js_same_len] {
        let is_ts = text != js_same_len;
        let kind = if is_ts {
            HostKind::TsScript
        } else {
            HostKind::JsScript
        };
        let other_kind = if is_ts {
            HostKind::JsScript
        } else {
            HostKind::TsScript
        };
        let want = if text == ts3 {
            None
        } else if !is_ts {
            Some(
                ep9_frontend::compile_script_with_completion(text, Strictness::Strict)
                    .expect("compiles"),
            )
        } else {
            Some(compile_ts(text))
        };
        assert_eq!(units.open(text, kind), want, "{text}");
        assert_eq!(
            units.open(text, other_kind),
            None,
            "wrong language for {text}"
        );
    }
    // Identical source text compiled as both `.ts` (script) and `.mts` (module) must always
    // return the matching goal in both table orders (cold and warm lookups).
    for pair in [
        vec![
            host_unit_of(ts1, HostKind::TsModule),
            host_unit_of(ts1, HostKind::TsScript),
        ],
        vec![
            host_unit_of(ts1, HostKind::TsScript),
            host_unit_of(ts1, HostKind::TsModule),
        ],
    ] {
        let both = HostUnits::new(pair);
        let want_script = compile_ts(ts1);
        let want_module = compile_ts_mod(ts1);
        assert_ne!(want_script, want_module);
        for _ in 0..2 {
            assert_eq!(
                both.open(ts1, HostKind::TsScript),
                Some(want_script.clone())
            );
            assert_eq!(
                both.open(ts1, HostKind::TsModule),
                Some(want_module.clone())
            );
            assert_eq!(both.open(ts2, HostKind::TsScript), None);
            assert_eq!(both.open(ts2, HostKind::TsModule), None);
        }
    }
    // A module unit forged with a script kind tag is refused by header.code_kind.
    let mut forged_kind = host_unit_of(ts1, HostKind::TsModule);
    forged_kind.kind = HostKind::TsScript;
    assert_eq!(
        HostUnits::new(vec![forged_kind]).open(ts1, HostKind::TsScript),
        None
    );
    // Swapping the directory binding digests between two valid same-length TS units must cause
    // both lookups to miss (neither raw source can pair with the other's serialized unit).
    let mut swapped_a = host_unit_of(ts1, HostKind::TsScript);
    let mut swapped_b = host_unit_of(ts2, HostKind::TsScript);
    std::mem::swap(&mut swapped_a.raw_hash, &mut swapped_b.raw_hash);
    let swapped = HostUnits::new(vec![swapped_a, swapped_b]);
    assert_eq!(swapped.open(ts1, HostKind::TsScript), None);
    assert_eq!(swapped.open(ts2, HostKind::TsScript), None);
    // A TS unit claiming raw_hash without an embedded source section is refused.
    let mut no_src = compile_ts(ts1).into_inner();
    no_src.source = None;
    let no_src_bytes: &'static [u8] = Box::leak(no_src.to_bytes().into_boxed_slice());
    let bad_no_src = HostUnits::new(vec![HostUnit {
        source_len: ts1.len(),
        kind: HostKind::TsScript,
        raw_hash: Some(host_ts_digest(ts1.as_bytes(), no_src_bytes)),
        bytes: no_src_bytes,
    }]);
    assert_eq!(bad_no_src.open(ts1, HostKind::TsScript), None);
    // A TS unit masquerading as JS is refused by header.typescript.
    let mut fake_js = host_unit_of(ts1, HostKind::TsScript);
    fake_js.kind = HostKind::JsScript;
    fake_js.raw_hash = None;
    assert_eq!(
        HostUnits::new(vec![fake_js]).open(ts1, HostKind::JsScript),
        None
    );
    // Flipping any byte in a TS unit's bytes invalidates its binding digest immediately.
    let good = compile_ts(ts1).into_inner().to_bytes();
    let hash = Some(host_ts_digest(ts1.as_bytes(), &good));
    for at in 0..good.len() {
        let mut bad = good.clone();
        bad[at] ^= 0x40;
        let bad = HostUnits::new(vec![HostUnit {
            source_len: ts1.len(),
            kind: HostKind::TsScript,
            raw_hash: hash,
            bytes: Box::leak(bad.into_boxed_slice()),
        }]);
        assert_eq!(bad.open(ts1, HostKind::TsScript), None, "byte {at}");
    }
}

/// Each unit of the runtime is opened once in a process: the threads that ask for it get the same one, also
/// when they ask at one time. The thread ahead opens the ones that the start needs.
#[test]
fn a_host_unit_is_opened_once_for_all_threads() {
    let compile = |text: &str, kind: HostKind| {
        match kind {
            HostKind::TsModule => ep9_frontend::compile_typescript(
                text,
                Goal::Module,
                TsFlags::DEFAULT,
                CompileOptions::default(),
            ),
            HostKind::TsScript => ep9_frontend::compile_typescript_script_with_completion(
                text,
                Strictness::Strict,
                TsFlags::DEFAULT,
            ),
            _ => unreachable!(),
        }
        .expect("it compiles")
    };
    let specs = [
        (crate::runtime::BOOT_SOURCE, HostKind::TsScript),
        (wrap_source(false), HostKind::TsModule),
        (wrap_source(true), HostKind::TsModule),
    ];
    let entries = specs.map(|(text, kind)| -> (Option<[u8; 32]>, &'static [u8]) {
        let mut unit = compile(text, kind).into_inner();
        let keep_stripped = unit.source.as_deref() != Some(text);
        if !keep_stripped {
            unit.source = None;
        }
        let bytes: &'static [u8] = Box::leak(unit.to_bytes().into_boxed_slice());
        let raw_hash = keep_stripped.then(|| host_ts_digest(text.as_bytes(), bytes));
        (raw_hash, bytes)
    });
    let new = || {
        let units = specs
            .iter()
            .zip(entries)
            .map(|((text, kind), (raw_hash, bytes))| HostUnit {
                source_len: text.len(),
                kind: *kind,
                raw_hash,
                bytes,
            });
        HostUnits::new(units.collect())
    };
    // (the entry is a file, with the port rule) -> the texts that are opened
    for (file, serve_main, opened) in [
        (true, false, [true, true, false]),
        (true, true, [true, false, true]),
        (false, true, [false; 3]),
    ] {
        let units = new();
        units.open_for_start(file, serve_main);
        let is_open = |i: usize| lock(&units.0[i].1).is_some();
        assert_eq!([0, 1, 2].map(is_open), opened);
    }
    let units = new();
    let all: Vec<Vec<VerifiedUnit>> = std::thread::scope(|s| {
        let ahead = s.spawn(|| units.open_for_start(true, false));
        let ask = || {
            // The text can be at another place.
            let open = |(text, kind): &(&str, HostKind)| {
                units.open(&String::from(*text), *kind).expect("a unit")
            };
            specs.iter().map(open).collect()
        };
        let threads = [(); 4].map(|()| s.spawn(ask));
        ahead.join().expect("the thread ahead");
        threads
            .map(|t| t.join().expect("a thread that asks"))
            .into()
    });
    for (i, (text, kind)) in specs.into_iter().enumerate() {
        assert_eq!(all[0][i], compile(text, kind), "text {i}");
        let same = |units: &Vec<VerifiedUnit>| std::ptr::eq(units[i].unit(), all[0][i].unit());
        assert!(all.iter().all(same), "text {i}");
    }
    assert_eq!(units.open("(() => 1)", HostKind::TsScript), None);
}

/// `node::run_lib_ts` compiles and runs embedded TypeScript scripts in strict mode, and cache hits
/// and cache misses agree on syntax valid in both JS and TS with different semantics.
#[test]
fn run_lib_ts_matches_cache_and_enforces_strict_mode() {
    // Valid in BOTH JS (`(Array < number) > 1` -> `false`) and TS (`Array(1)` -> length-1 Array).
    let both = "(function () { let number = 0; return Array<number>(1); })";
    let js_unit = {
        let mut u = ep9_frontend::compile_script_with_completion(both, Strictness::Strict)
            .expect("valid JS")
            .into_inner();
        u.source = None;
        HostUnit {
            source_len: both.len(),
            kind: HostKind::JsScript,
            raw_hash: None,
            bytes: Box::leak(u.to_bytes().into_boxed_slice()),
        }
    };
    let ts_unit = {
        let u = ep9_frontend::compile_typescript_script_with_completion(
            both,
            Strictness::Strict,
            TsFlags::DEFAULT,
        )
        .expect("valid TS")
        .into_inner();
        let bytes: &'static [u8] = Box::leak(u.to_bytes().into_boxed_slice());
        HostUnit {
            source_len: both.len(),
            kind: HostKind::TsScript,
            raw_hash: Some(host_ts_digest(both.as_bytes(), bytes)),
            bytes,
        }
    };
    let table = HostUnits::new(vec![js_unit, ts_unit]);
    let cached_js = table.open(both, HostKind::JsScript).expect("JS cache hit");
    let cached_ts = table.open(both, HostKind::TsScript).expect("TS cache hit");
    assert_ne!(cached_js, cached_ts);

    let mut iso = ep9_vm::Isolate::new(ep9_vm::IsolateConfig {
        builtins: Some(&ep9_builtins::TABLE),
        ..ep9_vm::IsolateConfig::default()
    })
    .expect("isolate");
    iso.with_cx(|cx| {
        // Basic typed script.
        let ts = "(function (a: number, b: number): number { return a + b; })";
        let f = crate::node::run_lib_ts(cx, "test:ts", ts)?;
        let res = cx.call(
            f,
            ep9_vm::Local::undefined(),
            &[ep9_vm::Local::int32(20), ep9_vm::Local::int32(22)],
        )?;
        assert_eq!(res.as_int32(), Some(42));

        // Ambiguous syntax: JS (`run_lib`) vs TS (`run_lib_ts`, cache miss) vs cached TS unit.
        let f_js = crate::node::run_lib(cx, "test:both-js", both)?;
        let r_js = cx.call(f_js, ep9_vm::Local::undefined(), &[])?;
        assert_eq!(r_js.as_bool(), Some(false));

        let f_ts_miss = crate::node::run_lib_ts(cx, "test:both-ts-miss", both)?;
        let r_ts_miss = cx.call(f_ts_miss, ep9_vm::Local::undefined(), &[])?;
        let arr_miss = r_ts_miss.as_object().expect("TS miss returns Array");
        assert_eq!(cx.get(arr_miss, "length")?.as_int32(), Some(1));

        let f_ts_hit = cx.run_script(cached_ts, "test:both-ts-hit")?;
        let r_ts_hit = cx.call(f_ts_hit, ep9_vm::Local::undefined(), &[])?;
        let arr_hit = r_ts_hit.as_object().expect("TS hit returns Array");
        assert_eq!(cx.get(arr_hit, "length")?.as_int32(), Some(1));

        // Strict mode is enforced on embedded TS scripts.
        let sloppy_assign = "(function (x: number): number { undeclared = x; return x; })";
        let bad = crate::node::run_lib_ts(cx, "test:ts-strict", sloppy_assign)?;
        let err = cx
            .call(bad, ep9_vm::Local::undefined(), &[ep9_vm::Local::int32(1)])
            .expect_err("strict mode must throw ReferenceError");
        let exc = cx.catch_exception(err)?;
        assert!(exc.as_object().is_some());
        Ok(())
    })
    .expect("with_cx");
}

/// The units of static imports are opened on the other thread, in the order of the loader, and each kind
/// of answer is as with one thread: a diamond, a cycle, files with no unit or no entry in the index, a
/// file that is CommonJS, a name that is no plain one, a module that is not there.
#[test]
fn the_units_of_the_static_imports_are_opened_ahead() {
    let files = [
        (
            "main.mjs",
            "import { b } from './lib/b.mjs';\nimport { a } from './a.mjs';\nimport c from './c.cjs';\n\
             import { q } from './lib//q.mjs';\nimport j from './j.json' with { type: 'json' };\n\
             import { x } from './lib/../x.mjs';\nimport { d } from './d.js';\n\
             print(a, b, c.c, q, j.j, x, d);\n",
        ),
        (
            "a.mjs",
            "export { b as a } from './lib/b.mjs';\nimport './main.mjs';\n",
        ),
        (
            "lib/b.mjs",
            "import { n } from './n.mjs';\nexport const b = n + 1;\n",
        ),
        ("lib/n.mjs", "import '../a.mjs';\nexport const n = 1;\n"),
        ("lib/q.mjs", "export const q = 'q';\n"),
        ("c.cjs", "exports.c = 'c';\n"),
        ("j.json", "{ \"j\": \"j\" }"),
        ("x.mjs", "export const x = 'x';\n"),
        ("d.js", "export const d = 'd';\n"),
        (
            "u/index",
            "main.mjs unit\na.mjs stale\nlib/b.mjs unit\nlib/n.mjs native\nlib/q.mjs unit\n\
             c.cjs unit\nx.mjs missing\n",
        ),
        (
            "bad.mjs",
            "import './a2.mjs';\nimport './no.mjs';\nimport './a.mjs';\n",
        ),
        ("a2.mjs", "print('never');\n"),
        (
            "throws.mjs",
            "import './a2.mjs';\nimport './lib/q.mjs';\nthrow new Error('x');\n",
        ),
    ];
    let d = Dir::new("ahead", &files);
    let index = std::fs::read_to_string(d.0.join("u/index")).expect("the index");
    let all = format!("{index}bad.mjs unit\na2.mjs unit\nthrows.mjs unit\n");
    std::fs::write(d.0.join("u/index"), all).expect("written");

    let (status, out) = run(&d, file("main.mjs"), true, true);
    assert_eq!((status, program(&out).as_str()), (0, "2 2 c q j x d"));
    assert_eq!(
        units(&out),
        [
            "bytecode lib/n.mjs",
            "load lib/b.mjs",
            "load lib/q.mjs",
            "load main.mjs",
            "missing x.mjs",
            "not-a-module c.cjs",
            "stale a.mjs",
        ]
    );
    // The other thread does its part: each unit is opened once, and the isolate thread opens only those
    // that no plain name leads to.
    opens(&d);
    run_with(&d, file("main.mjs"), true, false, crate::run);
    let [isolate, other] = opens(&d);
    assert_eq!(isolate, ["lib/q.mjs", "x.mjs"]);
    let in_order = ["main.mjs", "lib/b.mjs", "a.mjs", "c.cjs", "lib/n.mjs"];
    assert_eq!(other, in_order);

    let (status, out) = run(&d, file("bad.mjs"), true, true);
    assert_eq!(status, 1);
    assert!(out.contains("no.mjs") && !out.contains("never"), "{out}");
    assert_eq!(units(&out), ["load a2.mjs", "load bad.mjs"]);
    let (status, out) = run(&d, file("throws.mjs"), true, true);
    assert_eq!(status, 1);
    assert!(out.contains("never") && out.contains("Error: x"), "{out}");
}

/// The unit of a file whose text changed after the other thread opened it is not used, and each unit is
/// given once.
#[test]
fn a_unit_opened_ahead_is_for_the_text_that_runs() {
    let walk = Walk::default();
    let mut next = VecDeque::new();
    let paths = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
    let open = |name: &str, text: &str| Import::Open {
        text: text.to_string(),
        asked: Box::new(not_a_module(format!("{name} {text}"))),
    };
    let ask = |name: &str, text: &str| walk.opened(Path::new(name), text).map(|a| a.file);
    // The isolate thread comes first for f.
    assert_eq!(ask("f", "6"), None);
    let imports = paths(&["a", "b", "c", "f", "b", "e"]);
    walk.note("main".into(), Import::Gone, imports, &mut next);
    assert_eq!(next, paths(&["a", "b", "c", "e"]));
    let imports = paths(&["main", "c", "d"]);
    walk.note("a".into(), open("a", "1"), imports, &mut next);
    assert_eq!(next, paths(&["a", "b", "c", "e", "d"]));
    walk.note("b".into(), open("b", "2"), Vec::new(), &mut next);
    walk.note("c".into(), open("c", "3"), Vec::new(), &mut next);
    assert_eq!(ask("c", "3").as_deref(), Some("c 3"));
    assert_eq!(ask("b", "other"), None);
    assert_eq!(ask("b", "2"), None);
    // The isolate thread waits for a file that the other thread comes to, and only for that one.
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(20));
            walk.note("e".into(), open("e", "5"), Vec::new(), &mut VecDeque::new());
        });
        assert_eq!(ask("e", "5").as_deref(), Some("e 5"));
    });
    assert_eq!(ask("no such file", ""), None);
    // At the end nobody waits, and what nobody took is still there.
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(20));
            drop(EndOfWalk(&walk));
        });
        assert_eq!(ask("d", "4"), None);
    });
    assert_eq!(ask("a", "1").as_deref(), Some("a 1"));
    assert_eq!(ask("a", "1"), None);
    assert!(lock(&walk.files).by_path.is_empty());
}

/// [`FileWork::run`] for `main.mjs` of `d` on a second thread, and what the runtime gets from it. The
/// thread gives whether it opened the units of the runtime too.
fn work(d: &Dir) -> (Ahead, std::thread::JoinHandle<bool>) {
    let (runtime, ahead) = mpsc::sync_channel(1);
    let work = FileWork {
        units: UnitFolder {
            dir: d.0.join("u"),
            open,
        },
        entry: Some(d.0.join("main.mjs")),
        runtime,
    };
    let thread = std::thread::spawn(move || {
        let mut host = false;
        work.run(|| host = true);
        host
    });
    (ahead.recv_timeout(LIMIT).expect("an answer"), thread)
}

/// While the other thread opens a big unit, the isolate thread waits for no file that has no unit or that
/// the other thread does not know: that file can have the error that ends the run.
#[test]
fn a_file_with_no_unit_does_not_wait_for_the_others() {
    let main = "import './none.mjs';\nimport './big.mjs';\nimport './last.mjs';\nimport 'name';\n";
    let d = Dir::new(
        "wait",
        &[
            ("main.mjs", main),
            ("none.mjs", "let let = 1;\n"),
            ("big.mjs", "export {};\n"),
            ("last.mjs", "export {};\n"),
            ("u/index", "main.mjs unit\nbig.mjs slow\nlast.mjs unit\n"),
        ],
    );
    let (ahead, thread) = work(&d);
    let root = real_path(&d.0).expect("the folder");
    let ask = |name: &str, text: &str| ahead.walk.opened(&root.join(name), text);
    assert!(ahead.entry.as_ref().is_some_and(|e| e.asked.is_some()));
    assert!(ask("none.mjs", "let let = 1;\n").is_none());
    assert!(ask("name.mjs", "").is_none());
    // Now the big unit may end.
    std::fs::write(d.0.join("big.go"), "").expect("written");
    assert!(ask("big.mjs", "export {};\n").is_some());
    assert!(ask("last.mjs", "export {};\n").is_some());
    thread.join().expect("the other thread");
    // The loader never asks for a link, so its file is not read ahead.
    #[cfg(unix)]
    {
        let link = d.0.join("link.mjs");
        std::os::unix::fs::symlink(d.0.join("last.mjs"), &link).expect("a link");
        assert!(read_text(&link).is_none() && read_text(&d.0.join("last.mjs")).is_some());
    }
}

/// The other thread opens the units of the runtime first, but not before a program of many files or a big
/// one. An entry with no text has no size.
#[test]
fn the_units_of_the_runtime_come_first_for_a_small_program() {
    let long = " ".repeat(SMALL_ENTRY + 1);
    for (name, files, main, first) in [
        ("few", FEW_FILES, &long[1..], true),
        ("many", FEW_FILES + 1, "", false),
        ("long", 1, &long, false),
    ] {
        let index = "main.mjs unit\n".repeat(files);
        let d = Dir::new(name, &[("main.mjs", main), ("u/index", &index)]);
        let (ahead, thread) = work(&d);
        assert!(ahead.entry.is_some_and(|e| e.asked.is_some()), "{name}");
        assert_eq!(thread.join().expect("the other thread"), first, "{name}");
    }
    let d = Dir::new("no-text", &[("u/index", "")]);
    std::fs::write(d.0.join("main.mjs"), b"\xff").expect("written");
    let (ahead, thread) = work(&d);
    assert!(ahead.entry.is_some_and(|e| e.text.is_err()));
    assert!(thread.join().expect("the other thread"));
}

/// An entry whose text comes only once: a pipe, and on macOS each file that was opened before the run
/// (`/dev/fd/N` goes on at the place of that handle). With and without a unit folder that opens, the
/// program runs or its error comes.
#[cfg(unix)]
#[test]
fn an_entry_is_read_once() {
    use std::io::Write as _;
    use std::os::fd::{AsRawFd as _, OwnedFd};
    let with_folder = Dir::new("once", &[("u/index", "main.mjs unit\n"), ("main.mjs", "")]);
    let with_none = Dir::new("once-none", &[]);
    let texts: [(&[u8], u8, &str); 3] = [
        (b"print('one');", 0, "one"),
        (b"throw new Error('x');", 1, "Uncaught Error: x"),
        (b"\xff", 2, "not valid UTF-8"),
    ];
    for d in [&with_folder, &with_none] {
        for (text, status, want) in texts {
            for pipe in [true, false] {
                let entry: OwnedFd = if pipe {
                    let (reader, mut writer) = std::io::pipe().expect("a pipe");
                    writer.write_all(text).expect("written");
                    reader.into()
                } else {
                    let path = d.0.join("main.mjs");
                    std::fs::write(&path, text).expect("written");
                    std::fs::File::open(&path).expect("opened").into()
                };
                let path = format!("/dev/fd/{}", entry.as_raw_fd());
                let entry = Entry::Module(path.into());
                let (got, out) = run_with(d, entry, true, false, crate::run);
                assert_eq!(got, status, "pipe {pipe}: {out}");
                let times = program(&out).matches(want).count();
                assert_eq!(times, 1, "pipe {pipe}: {out}");
            }
        }
    }
}
