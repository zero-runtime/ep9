//! JSON.stringify, the fast paths (routes JSON-STRINGIFY-FAST, JSON-KEY-FAST, JSON-NUM-DIRECT:
//! `src/json/stringify.rs` and ep9_vm `abi/json.rs`): every script runs with the human fast
//! paths on and off, with and without GC stress, and the 4 runs must give the same lines.
//!
//! ```text
//! fixed cases    the cases of ep9_cli tests/e2e/json/stringify_shapes.js (one script each) and
//!                their lines in its .out file, which are node's (the e2e test checks it); then
//!                EXTRA: a second realm, the error messages, objects with many keys
//! random values  the generator of ep9_cli tests/e2e/json/stringify_random.js with more seeds:
//!                the runs with the fast paths on and off must agree; a difference prints the
//!                seed, the call and both texts
//! ```
//!
//! A case can name the fast paths that its run must take (the FASTDIFF hit counters): they
//! count with the fast paths on, and no `json-*` row counts with them off. Each run has its own
//! thread and a time limit, so a loop that does not end is a failure with a name.

use std::cell::RefCell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{Args, Cx, HostFn, Isolate, IsolateConfig, JsResult, Local};

/// The fixed cases and node's lines.
const SHAPES: &str = include_str!("../../ep9_cli/tests/e2e/json/stringify_shapes.js");
const SHAPES_OUT: &str = include_str!("../../ep9_cli/tests/e2e/json/stringify_shapes.out");
/// The generator of random values (the text above its RUNS line).
const RANDOM: &str = include_str!("../../ep9_cli/tests/e2e/json/stringify_random.js");

/// One script and the lines that each of its runs must print.
struct Case {
    name: String,
    src: String,
    want: Vec<String>,
    /// The FASTDIFF rows that a run with the fast paths on and no GC stress must hit.
    hits: Vec<String>,
    /// Whether the script also runs under GC stress.
    stress: bool,
    /// Whether the rows of `hits` must count under GC stress too.
    stress_hits: bool,
}

/// A case that node does not run as a file: (name, script, lines, hits, GC stress, hits under
/// GC stress). The lines are node v24.22.2's (a second realm: a `node:vm` context; a message:
/// its first line).
type Extra = (
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
    bool,
    bool,
);

const EXTRA: &[Extra] = &[
    (
        "objects and arrays of a second realm",
        r#"
var g = createRealm();
function make(i) { var o = new g.Object(), b = new g.Array(); b[0] = i; o.a = i; o.b = b; o['q"q'] = i / 2; return o; }
var v = many(make), w = many(function (i) { return { a: i, b: [i], 'q"q': i / 2 }; });
print(j(v) === j(w), j(v[3]));
g.Object.prototype.toJSON = function (k) { return 'other ' + k; };
print(j(v), j(w[2]), j([v[1], w[1]]));
delete g.Object.prototype.toJSON;
Object.prototype.toJSON = function (k) { return 'mine ' + k; };
print(j({ v: v }), j(w));
delete Object.prototype.toJSON;
g.Array.prototype.toJSON = function () { return 'array'; };
print(j([v[3], w[3]]), j(make(1)));
delete g.Array.prototype.toJSON;
print(g.JSON.stringify(v) === j(v), g.JSON.stringify(w) === j(w));
"#,
        &[
            r#"true {"a":3,"b":[3],"q\"q":1.5}"#,
            r#"["other 0","other 1","other 2","other 3"] {"a":2,"b":[2],"q\"q":1} ["other 0",{"a":1,"b":[1],"q\"q":0.5}]"#,
            r#""mine " "mine ""#,
            r#"[{"a":3,"b":"array","q\"q":1.5},{"a":3,"b":[3],"q\"q":1.5}] {"a":1,"b":"array","q\"q":0.5}"#,
            "true true",
        ],
        &["json-members", "json-key-text", "json-no-tojson"],
        true,
        false,
    ),
    (
        "the messages of the errors",
        r#"
function m(f) { try { return JSON.stringify(f()); } catch (e) { return e.name + ': ' + e.message; } }
print(m(function () { return many(function (i) { return { i: i, b: i === 3 ? 1n : 1 }; }); }));
print(m(function () { return Object(1n); }));
print(m(function () { var v = many(function (i) { return { i: i, o: null }; }); v[3].o = v; return v; }));
print(m(function () { var a = []; a[0] = { a: a }; return a; }));
"#,
        &[
            "TypeError: Do not know how to serialize a BigInt",
            "TypeError: Do not know how to serialize a BigInt",
            "TypeError: Converting circular structure to JSON",
            "TypeError: Converting circular structure to JSON",
        ],
        &["json-members", "json-key-text", "json-no-tojson"],
        true,
        false,
    ),
    (
        "objects with many keys, long keys and many shapes",
        r#"
function wide(n, len) { return many(function (i) { var o = {}; for (var k = 0; k < n; k++) o['k'.repeat(len) + k] = i + k; return o; }); }
[[40, 1], [256, 1], [257, 1], [300, 1], [80, 100], [90, 100], [2, 9000]].forEach(function (w) { var s = JSON.stringify(wide(w[0], w[1])); print(s.length, JSON.stringify(JSON.parse(s)) === s); });
var v = [];
for (var i = 0; i < 450; i++) { var o = { a: i }; o['s' + i] = 1; v.push(o, { ...o }); }
var s = JSON.stringify(v), t = JSON.stringify(v); print(s.length, s === t, JSON.stringify(JSON.parse(s)) === s);
"#,
        &[
            "1375 true",
            "10405 true",
            "10449 true",
            "12341 true",
            "34495 true",
            "38815 true",
            "72057 true",
            "16661 true true",
        ],
        &["json-members", "json-key-text", "json-no-tojson"],
        false,
        false,
    ),
    (
        // No allocation between two objects of the walk, so a fact of a shape that lives until
        // the next collection is used under GC stress too.
        "one shape with no allocation in the walk",
        r#"
var v = []; for (var i = 0; i < 8; i++) v.push({ id: i, on: i % 2 === 0, 'q"q': null, n: -i });
print(j(v)); print(j(v));
"#,
        &[
            r#"[{"id":0,"on":true,"q\"q":null,"n":0},{"id":1,"on":false,"q\"q":null,"n":-1},{"id":2,"on":true,"q\"q":null,"n":-2},{"id":3,"on":false,"q\"q":null,"n":-3},{"id":4,"on":true,"q\"q":null,"n":-4},{"id":5,"on":false,"q\"q":null,"n":-5},{"id":6,"on":true,"q\"q":null,"n":-6},{"id":7,"on":false,"q\"q":null,"n":-7}]"#,
            r#"[{"id":0,"on":true,"q\"q":null,"n":0},{"id":1,"on":false,"q\"q":null,"n":-1},{"id":2,"on":true,"q\"q":null,"n":-2},{"id":3,"on":false,"q\"q":null,"n":-3},{"id":4,"on":true,"q\"q":null,"n":-4},{"id":5,"on":false,"q\"q":null,"n":-5},{"id":6,"on":true,"q\"q":null,"n":-6},{"id":7,"on":false,"q\"q":null,"n":-7}]"#,
        ],
        &[
            "json-members",
            "json-number",
            "json-key-text",
            "json-no-tojson",
        ],
        true,
        true,
    ),
];

/// The cases: [`SHAPES`] cut at its `// ==== ` lines, each with the text above the first one
/// and its part of [`SHAPES_OUT`] (cut at the `== ` lines); then [`EXTRA`].
fn cases() -> Vec<Case> {
    let program = SHAPES.replace("\r\n", "\n");
    let mut parts = program.split("\n// ==== ");
    let helpers = parts.next().expect("the helpers");
    let out = format!("\n{}", SHAPES_OUT.replace("\r\n", "\n"));
    let mut lines = out.split("\n== ");
    assert_eq!(lines.next(), Some(""), "the .out file starts with a case");
    let mut all = Vec::new();
    for part in parts {
        let (name, src) = part.split_once('\n').expect("a case has lines");
        let want = lines.next().expect("a part of the .out file per case");
        let hits = match name.split_once('[') {
            Some((_, h)) => h.trim_end().trim_end_matches(']'),
            None => "",
        };
        all.push(Case {
            name: name.to_string(),
            src: format!("{helpers}\n{src}"),
            want: format!("== {}", want.trim_end_matches('\n'))
                .split('\n')
                .map(str::to_string)
                .collect(),
            hits: hits.split_whitespace().map(str::to_string).collect(),
            stress: true,
            stress_hits: false,
        });
    }
    assert!(lines.next().is_none(), "a case per part of the .out file");
    for &(name, src, want, hits, stress, stress_hits) in EXTRA {
        all.push(Case {
            name: name.to_string(),
            src: format!("{helpers}\n{src}"),
            want: want.iter().map(|s| s.to_string()).collect(),
            hits: hits.iter().map(|s| s.to_string()).collect(),
            stress,
            stress_hits,
        });
    }
    all
}

thread_local! {
    static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// `print(...args)`: ToString of each argument, joined by a space.
fn print<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut parts = Vec::new();
    for v in args.iter() {
        parts.push(cx.to_rust_string(v)?);
    }
    OUT.with(|o| o.borrow_mut().push(parts.join(" ")));
    Ok(Local::undefined())
}

/// `createRealm()`: the global object of a new realm.
fn create_realm<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.create_realm()?.into())
}

/// What a run gives: the printed lines or the uncaught exception, and the hits of the
/// `json-*` fast paths.
type Run = (Result<Vec<String>, String>, Vec<(&'static str, u64)>);

/// Runs the sloppy script `src` on a fresh isolate with the human fast paths `on` or off and a
/// collection before every `stress`-th allocation (0: none; then the heap verifier), on its own
/// thread with a big stack. Panics with `name` when the run takes too long or panics.
fn run(name: &str, src: &str, on: bool, stress: u32) -> Run {
    let (tx, rx) = mpsc::channel();
    let src = src.to_string();
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let unit = ep9_frontend::compile(
                &src,
                SourceOpts::script(Strictness::Sloppy),
                CompileOptions::default(),
            )
            .expect("the script compiles");
            let mut iso = Isolate::new(IsolateConfig {
                heap: HeapConfig {
                    gc_stress: stress,
                    verify_after_gc: stress != 0,
                    ..HeapConfig::default()
                },
                builtins: Some(&ep9_builtins::TABLE),
                ..IsolateConfig::default()
            })
            .expect("an isolate");
            for (name, n, f) in [
                ("print", 1, print as HostFn),
                ("createRealm", 0, create_realm),
            ] {
                iso.register_host_function(name, n, f);
            }
            let _ = ep9_vm::internals::take_fastdiff_hits();
            let r = iso.with_cx_checkpoint(|cx| {
                cx.set_human_fast_paths(on);
                cx.run_script(unit, "test.js").map(|_| ())
            });
            let out = OUT.with(|o| core::mem::take(&mut *o.borrow_mut()));
            let mut hits = ep9_vm::internals::take_fastdiff_hits();
            hits.retain(|(n, _)| n.starts_with("json-"));
            iso.collect_garbage();
            iso.verify_heap().expect("a valid heap");
            // The switch is process-wide and keyed by the isolate id: on again.
            let _ = iso.with_cx(|cx| {
                cx.set_human_fast_paths(true);
                Ok(())
            });
            // The receiver is gone after a time-out: nothing to tell then.
            let _ = tx.send((r.map(|_| out).map_err(|e| e.message), hits));
        })
        .expect("a thread");
    let limit = Duration::from_secs(if stress == 0 { 120 } else { 300 });
    match rx.recv_timeout(limit) {
        Ok(r) => r,
        Err(e) => panic!("{name} (fast paths {on}, gc stress {stress}): {e} after {limit:?}"),
    }
}

/// The hits of the row `name` in `hits`; a name that is no row panics.
fn hits_of(hits: &[(&'static str, u64)], name: &str) -> u64 {
    hits.iter()
        .find(|(n, _)| *n == name)
        .unwrap_or_else(|| panic!("no fast path {name}"))
        .1
}

/// Runs `f` on each item with a few threads; the failures, in item order.
fn each<T: Sync>(items: &[T], f: impl Fn(&T) -> Vec<String> + Sync) -> Vec<String> {
    let (next, failures) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    let threads = std::thread::available_parallelism()
        .map_or(2, std::num::NonZero::get)
        .min(8);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while let Some((i, item)) = {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    items.get(i).map(|t| (i, t))
                } {
                    let errors = f(item);
                    let mut all = failures.lock().expect("no panic in a worker");
                    all.extend(errors.into_iter().map(|e| (i, e)));
                }
            });
        }
    });
    let mut all = failures.into_inner().expect("no panic in a worker");
    all.sort();
    all.into_iter().map(|(_, e)| e).collect()
}

/// The GC stress of the tests: a collection before each allocation, in a debug build before
/// each 5th one (a debug collection with the heap verifier is slow).
fn stress_interval() -> u32 {
    if cfg!(debug_assertions) { 5 } else { 1 }
}

/// The first line that differs between `got` and `want`.
fn first_difference(got: &Result<Vec<String>, String>, want: &[String]) -> String {
    let got = match got {
        Ok(v) => v,
        Err(e) => return format!("uncaught {e}"),
    };
    let n = got.iter().zip(want).take_while(|(a, b)| a == b).count();
    format!(
        "line {n} of {} (want {})\n   got {:?}\n  want {:?}",
        got.len(),
        want.len(),
        got.get(n),
        want.get(n)
    )
}

/// Each fixed case gives node's lines in its 4 runs; the fast paths it names ran with the fast
/// paths on, and none ran with them off.
#[test]
fn fixed_cases_give_the_lines_of_node() {
    let cases = cases();
    assert!(cases.len() > 20, "{} cases", cases.len());
    let every = stress_interval();
    let failures = each(&cases, |c| {
        let mut errors = Vec::new();
        for stress in [Some(0), c.stress.then_some(every)].into_iter().flatten() {
            let stress = if c.stress_hits { stress.min(1) } else { stress };
            for on in [true, false] {
                let (got, hits) = run(&c.name, &c.src, on, stress);
                let run = format!("{} (fast paths {on}, gc stress {stress})", c.name);
                if got.as_ref() != Ok(&c.want) {
                    errors.push(format!("{run}: {}", first_difference(&got, &c.want)));
                }
                if on && (stress == 0 || c.stress_hits) {
                    for h in &c.hits {
                        if hits_of(&hits, h) == 0 {
                            errors.push(format!("{run}: no hit of {h}"));
                        }
                    }
                }
                if !on && hits.iter().any(|(_, n)| *n != 0) {
                    errors.push(format!("{run}: hits {hits:?}"));
                }
            }
        }
        errors
    });
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Runs `calls` random calls for each seed with the fast paths on and off: the same lines. A
/// difference runs the first different call again and gives both texts.
fn random(seeds: &[u32], calls: u32, stress: u32) {
    let program = RANDOM.replace("\r\n", "\n");
    let (generator, _) = program
        .split_once("\n// ---- RUNS ----")
        .expect("the RUNS line");
    let total = Mutex::new(Vec::<(&'static str, u64)>::new());
    let failures = each(seeds, |&seed| {
        let name = format!("seed {seed}");
        let go = |on: bool, show: i64| {
            let src = format!("{generator}\nrun({seed}, {calls}, true, {show});");
            run(&name, &src, on, stress)
        };
        let ((on, hits), (off, off_hits)) = (go(true, -1), go(false, -1));
        let mut errors = Vec::new();
        if off_hits.iter().any(|(_, n)| *n != 0) {
            errors.push(format!("{name}: hits with the fast paths off {off_hits:?}"));
        }
        total.lock().expect("no panic").extend(hits);
        match (&on, &off) {
            (Ok(a), Ok(b)) if a == b && a.len() == calls as usize => {}
            (Ok(a), Ok(b)) => {
                let n = a.iter().zip(b).take_while(|(x, y)| x == y).count();
                let text = |on| match go(on, n as i64).0 {
                    Ok(v) => v[n..(n + 4).min(v.len())].join("\n    "),
                    Err(e) => e,
                };
                errors.push(format!(
                    "{name}, call {n}, gc stress {stress}:\n  on\n    {}\n  off\n    {}",
                    text(true),
                    text(false)
                ));
            }
            _ => errors.push(format!("{name}: uncaught: on {on:?}, off {off:?}")),
        }
        errors
    });
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let total = total.into_inner().expect("no panic");
    for row in [
        "json-members",
        "json-number",
        "json-key-text",
        "json-no-tojson",
    ] {
        let n: u64 = total.iter().filter(|(h, _)| *h == row).map(|h| h.1).sum();
        assert!(n > 0, "no random call took {row}");
    }
}

/// `n` seeds: all different and not 0 (xorshift32 stays at 0).
fn seeds(n: u32) -> Vec<u32> {
    (1..=n).map(|i| i.wrapping_mul(0x9E37_79B1)).collect()
}

/// Random values, gaps and replacers: the fast paths on and off agree.
#[test]
fn random_values_agree_with_the_spec_steps() {
    let (n, calls) = if cfg!(debug_assertions) {
        (8, 200)
    } else {
        (64, 400)
    };
    random(&seeds(n), calls, 0);
}

/// The same under GC stress ([`stress_interval`]), with the heap verifier.
#[test]
fn random_values_agree_under_gc_stress() {
    random(&seeds(2), 40, stress_interval());
}
