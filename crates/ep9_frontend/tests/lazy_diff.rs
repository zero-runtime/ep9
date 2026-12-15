//! C3-a: the eager-vs-per-function differential harness of L1 lazy compile (H04-Q2; plan 01
//! §8). Each script is compiled eagerly, then each function `1..` alone through
//! `ep9_frontend::lazy::compile_lazy`; each function must equal its eager compile
//! (`lazy::check_same_bytes`, decision Z3 of `src/lazy.rs`).
//!
//! ```text
//! cargo test -p ep9_frontend --test lazy_diff                          the small corpus
//! cargo test -p ep9_frontend --release --test lazy_diff -- --ignored --nocapture
//!                                                                      test262 + bench pins
//! ```
//!
//! While `compile_lazy` is the C3-a frame (a whole eager compile), every check passes by
//! construction: the harness and the target checks run, the H04-Q2 rule is not yet proven.
//! C3-b (a one-function compile) makes these tests the H04-Q2 CI test with no change here.
//!
//! - The small corpus (default run): `FORMS` (each function form BytecodeGen compiles, each
//!   must compile) and every `crates/ep9_cli/tests/e2e/**/*.js` program that compiles.
//! - The large corpus (`--ignored`): `third_party/test262/{test,harness}` and the 3 bench pins,
//!   one mode per file (module, strict or sloppy, from the test262 flags), at most
//!   `MAX_PER_FILE` functions per file, spread over the id range.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use ep9_bytecode::FunctionId;
use ep9_frontend::lazy::{LazyScript, ScriptId, all_functions, check_same_bytes};
use ep9_frontend::{CompileOptions, SourceOpts, Strictness};

/// One source per function form. Every one must compile eagerly.
const FORMS: &[(&str, &str)] = &[
    (
        "declarations and expressions",
        "function a(x, y) { return x + y; }\nvar b = function named(n) { return n ? named(n - 1) : 0; };\nvar c = function () {};\n",
    ),
    (
        "arrows and closures",
        "var k = 1;\nvar f = (a) => (b) => a + b + k;\nvar g = () => { let t = 0; return () => ++t; };\nvar h = async () => await 1;\n",
    ),
    (
        "nested closures over contexts",
        "function outer() { let a = 1; const b = 2; function mid() { var c = a; return function inner() { return a + b + c; }; } return mid; }\n",
    ),
    (
        "default and rest parameters",
        "function p(a = () => 1, { b, c } = {}, [d, ...e] = [], ...rest) { return a() + b + c + d + e.length + rest.length; }\n",
    ),
    (
        "arguments and sloppy eval",
        "function m(a, b) { arguments[0] = 2; return a + eval('b'); }\nfunction n() { 'use strict'; return arguments.length; }\n",
    ),
    (
        "object literal methods and accessors",
        "var o = { m() { return this; }, get g() { return 1; }, set s(v) {}, ['c' + 1]() {}, async am() {}, *gm() { yield 1; }, async *agm() { yield 1; } };\n",
    ),
    (
        "classes",
        "class A { constructor(x) { this.x = x; } m() { return this.x; } static s() {} get g() { return 1; } set g(v) {} }\nclass B extends A { m() { return super.m() + 1; } }\nclass C extends B {}\nclass D {}\n",
    ),
    (
        "class fields, private names, static blocks",
        "class F { a = 1; #b = () => this.a; static c = 2; static #d; static { F.#d = 3; } #m() { return this.#b(); } get e() { return this.#m(); } static has(o) { return #b in o; } }\n",
    ),
    (
        "generators and async functions",
        "function* g(n) { for (let i = 0; i < n; i++) yield i; yield* [1]; }\nasync function a() { await null; try { await a2(); } catch (e) {} }\nasync function* ag() { yield await 1; for await (const x of ag2()) yield x; }\nfunction a2() {}\nfunction ag2() {}\n",
    ),
    (
        "try, finally, labels, switch",
        "function t(x) { outer: for (;;) { try { switch (x) { case 1: break outer; default: return () => x; } } finally { x++; } } return function () { return x; }; }\n",
    ),
    (
        "block scopes and loops with closures",
        "var fs = [];\nfor (let i = 0; i < 3; i++) { fs.push(() => i); }\n{ let z = 1; function inBlock() { return z; } }\nfor (const k in {}) { fs.push(function () { return k; }); }\n",
    ),
    (
        "tagged templates and spread",
        "function tag(s, ...v) { return s.raw.join('') + v.length; }\nvar r = tag`a${1}b${() => 2}`;\nfunction sp(...a) { return Math.max(...a, ...[1, 2]); }\n",
    ),
    (
        "strict script",
        "'use strict';\nfunction s(a) { return () => this; }\nvar o = { f() { return function () { return this; }; } };\n",
    ),
];

const MODULE_FORMS: &[(&str, &str)] = &[(
    "module exports and imports",
    "import { x } from './x.js';\nexport function f() { return x; }\nexport default class { m() { return f(); } }\nexport const g = () => f();\nlet h = async function () { await 1; };\nexport { h };\n",
)];

fn script(id: u64, source: &str, opts: SourceOpts) -> LazyScript {
    LazyScript::new(ScriptId(id), source, opts, CompileOptions::default())
}

#[test]
fn every_form_compiles_the_same_per_function() {
    let mut functions = 0;
    let all = FORMS
        .iter()
        .map(|&(name, src)| (name, src, SourceOpts::script(Strictness::Sloppy)))
        .chain(
            MODULE_FORMS
                .iter()
                .map(|&(name, src)| (name, src, SourceOpts::module())),
        );
    for (i, (name, src, opts)) in all.enumerate() {
        let r = check_same_bytes(&script(i as u64, src, opts), all_functions)
            .unwrap_or_else(|e| panic!("{name}: the eager compile failed: {e}"));
        assert!(r.functions >= 2, "{name}: no inner function: {r:?}");
        assert_eq!(r.compared, r.functions - 1, "{name}: {r:?}");
        assert!(r.mismatches.is_empty(), "{name}: {:?}", r.mismatches);
        functions += r.compared;
    }
    println!("FORMS: {functions} functions compared, 0 differ");
}

fn js_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            if p.file_name()
                .is_some_and(|n| n == ".git" || n == "node_modules")
            {
                continue;
            }
            js_files(&p, out);
        } else if p.extension().is_some_and(|e| e == "js" || e == "mjs") {
            out.push(p);
        }
    }
}

/// The totals of one corpus run.
#[derive(Default)]
struct Totals {
    files: AtomicUsize,
    compiled: AtomicUsize,
    functions: AtomicUsize,
    compared: AtomicUsize,
    failures: Mutex<Vec<String>>,
}

impl Totals {
    fn add(
        &self,
        label: &str,
        script: &LazyScript,
        pick: &(dyn Fn(usize) -> Vec<FunctionId> + Sync),
    ) {
        self.files.fetch_add(1, Ordering::Relaxed);
        // A file that does not compile eagerly (an early error, a construct BytecodeGen v0
        // does not support, a depth cap) has nothing to compare.
        let Ok(r) = check_same_bytes(script, pick) else {
            return;
        };
        self.compiled.fetch_add(1, Ordering::Relaxed);
        self.functions.fetch_add(r.functions, Ordering::Relaxed);
        self.compared.fetch_add(r.compared, Ordering::Relaxed);
        if !r.mismatches.is_empty() {
            let mut f = self.failures.lock().expect("lock");
            for m in r.mismatches {
                f.push(format!("{label}: {}: {}", m.function_id, m.what));
            }
        }
    }

    fn report(&self, name: &str) -> (usize, usize) {
        let failures = self.failures.lock().expect("lock");
        let compared = self.compared.load(Ordering::Relaxed);
        println!(
            "{name}: {} files, {} compiled, {} functions, {compared} compared, {} differ",
            self.files.load(Ordering::Relaxed),
            self.compiled.load(Ordering::Relaxed),
            self.functions.load(Ordering::Relaxed),
            failures.len()
        );
        assert!(
            failures.is_empty(),
            "{name}: {} functions differ:\n{}",
            failures.len(),
            failures
                .iter()
                .take(50)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
        (self.compiled.load(Ordering::Relaxed), compared)
    }
}

/// Run `job(i)` for `i` in `0..n` on all cores.
fn par(n: usize, job: impl Fn(usize) + Sync) {
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |t| t.get());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= n {
                        break;
                    }
                    job(i);
                }
            });
        }
    });
}

/// At least this many e2e programs compile (the e2e gate has at least 150 programs).
const MIN_E2E_COMPILED: usize = 100;

#[test]
fn e2e_programs_compile_the_same_per_function() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ep9_cli/tests/e2e");
    let mut files = Vec::new();
    js_files(&root, &mut files);
    let totals = Totals::default();
    par(files.len(), |i| {
        let path = &files[i];
        let Ok(src) = std::fs::read_to_string(path) else {
            return;
        };
        let label = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .display()
            .to_string();
        totals.add(
            &label,
            &script(i as u64, &src, SourceOpts::script(Strictness::Sloppy)),
            &all_functions,
        );
    });
    let (compiled, compared) = totals.report("e2e");
    assert!(
        compiled >= MIN_E2E_COMPILED,
        "only {compiled} e2e programs compiled (want {MIN_E2E_COMPILED}); is {} there?",
        root.display()
    );
    assert!(compared > 0, "no function compared");
}

/// The `.js` / `.mjs` files of the corpus dir `dir` (under `root`) into `files`; the count.
/// A dir with no file (no checkout) fails the run: the corpus must cover every dir.
fn corpus_dir(root: &Path, dir: &str, files: &mut Vec<PathBuf>) -> usize {
    let before = files.len();
    js_files(&root.join(dir), files);
    let n = files.len() - before;
    assert!(
        n > 0,
        "{dir}: no .js files; run scripts/sync-test262.sh and scripts/sync-bench.sh"
    );
    n
}

#[test]
#[should_panic(
    expected = "no-such-dir: no .js files; run scripts/sync-test262.sh and scripts/sync-bench.sh"
)]
fn a_corpus_dir_with_no_files_fails() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut files = Vec::new();
    corpus_dir(&root, "no-such-dir", &mut files);
}

/// The large corpus: at most this many functions per file.
const MAX_PER_FILE: usize = 16;

/// Up to `MAX_PER_FILE` ids of `1..n`, spread over the range; the last id always in.
fn spread(n: usize) -> Vec<FunctionId> {
    let inner = n.saturating_sub(1);
    let ids: Vec<usize> = if inner <= MAX_PER_FILE {
        (1..n).collect()
    } else {
        (0..MAX_PER_FILE)
            .map(|k| 1 + k * (inner - 1) / (MAX_PER_FILE - 1))
            .collect()
    };
    ids.into_iter()
        .filter_map(|i| u32::try_from(i).ok().map(FunctionId))
        .collect()
}

/// The mode of a file: module for `.mjs` or the `module` flag, strict for `onlyStrict`, else
/// sloppy (test262 runs a file with no flag in both modes; one is enough here).
fn mode(path: &Path, src: &str) -> SourceOpts {
    let flags = src
        .split("/*---")
        .nth(1)
        .and_then(|rest| rest.split("---*/").next())
        .and_then(|front| front.lines().find(|l| l.trim_start().starts_with("flags:")))
        .unwrap_or("");
    if path.extension().is_some_and(|e| e == "mjs") || flags.contains("module") {
        SourceOpts::module()
    } else if flags.contains("onlyStrict") {
        SourceOpts::script(Strictness::Strict)
    } else {
        SourceOpts::script(Strictness::Sloppy)
    }
}

#[test]
#[ignore = "large corpus: needs the third_party checkouts; run in release"]
fn corpus_compiles_the_same_per_function() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party");
    let mut files = Vec::new();
    for dir in [
        "test262/test",
        "test262/harness",
        "bench-octane",
        "bench-v8v7",
        "bench-jetstream",
    ] {
        let n = corpus_dir(&root, dir, &mut files);
        println!("{dir}: {n} files");
    }
    assert!(
        files.len() > 10_000,
        "only {} corpus files: run scripts/sync-test262.sh and scripts/sync-bench.sh",
        files.len()
    );
    let start = std::time::Instant::now();
    let totals = Totals::default();
    par(files.len(), |i| {
        let path = &files[i];
        let Ok(src) = std::fs::read_to_string(path) else {
            return;
        };
        let label = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .display()
            .to_string();
        totals.add(&label, &script(i as u64, &src, mode(path, &src)), &spread);
    });
    let (_, compared) = totals.report("corpus");
    println!("corpus: {:.1} s", start.elapsed().as_secs_f64());
    assert!(compared > 0, "no function compared");
}

#[test]
fn spread_picks_the_range() {
    assert_eq!(spread(1), Vec::<FunctionId>::new());
    assert_eq!(spread(3), vec![FunctionId(1), FunctionId(2)]);
    let s = spread(1000);
    assert_eq!(s.len(), MAX_PER_FILE);
    assert_eq!(s.first(), Some(&FunctionId(1)));
    assert_eq!(s.last(), Some(&FunctionId(999)));
    assert!(s.windows(2).all(|w| w[0] < w[1]));
}
