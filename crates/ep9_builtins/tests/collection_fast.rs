//! JS-level tests of the short paths of the builtins on Arrays, Maps, Sets, bound functions and
//! descriptors: the block moves and scans of a dense Array (`ep9_vm` `abi/dense.rs`), the calls of
//! a callback loop (`abi/callback.rs`), a walk with no iterator object (`abi/walk.rs`), the
//! ready-made shapes (`abi/ready.rs`), the own keys of a plain object (`abi/own.rs`) and the
//! one-pass lookups of a table (`ordered_table.rs`). A short path may only be faster: every
//! script gives the lines that node gives, for each way out of it.
//!
//! The scripts and their expected lines are in `collection_fast/`. A `.txt` file is the output of
//! node (`print` = the arguments as strings, joined by a space; `T(f)` = the text of `f()`, or
//! the name of the error, with the message if the script made it), so an engine without the short
//! paths passes too; `each_short_path_answers_the_plain_case` asks the paths themselves. No line
//! depends on `N`. Each script runs with the human fast paths on and
//! off, and with a small `N` and a collection at every 61st allocation, then the heap verifier (a
//! collection empties the caches of `abi/ready.rs`); the random walk also with one before every
//! allocation. Every run has a time guard.

use std::cell::RefCell;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use ep9_bytecode::{EvalContext, FunctionCtorKind};
use ep9_frontend::{CodegenError, CompileError, CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{
    Args, BuiltinId, CompileFailure, CompileResult, CompilerHooks, Cx, Isolate, IsolateConfig,
    JsResult, Local, OwnKind, WalkIds,
};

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

/// `createRealm()`: the global of a new realm.
fn create_realm<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.create_realm()?.into())
}

fn failure(e: CodegenError) -> CompileFailure {
    match e {
        CodegenError::Compile(CompileError::Syntax(errors)) => {
            CompileFailure::Syntax(errors.first().message.clone())
        }
        CodegenError::Compile(CompileError::Range(r)) => CompileFailure::Range(r.message),
        CodegenError::Unsupported(u) => CompileFailure::Unsupported(u.feature.to_string()),
        CodegenError::Limit(m) => CompileFailure::Range(m),
        CodegenError::Internal(m) => CompileFailure::Internal(m),
    }
}

fn hook_eval(source: &str, ctx: &EvalContext) -> CompileResult {
    ep9_frontend::compile_eval(source, ctx, CompileOptions::default()).map_err(failure)
}

fn hook_function(kind: FunctionCtorKind, params: &str, body: &str) -> CompileResult {
    ep9_frontend::compile_function_ctor(kind, params, body, CompileOptions::default())
        .map_err(failure)
}

fn hook_script(source: &str) -> CompileResult {
    let opts = SourceOpts::script(Strictness::Sloppy);
    ep9_frontend::compile(source, opts, CompileOptions::default()).map_err(failure)
}

/// For `eval` in a second realm and for `new Function`.
static HOOKS: CompilerHooks = CompilerHooks {
    compile_eval: hook_eval,
    compile_function: hook_function,
    compile_script: hook_script,
};

/// `T(f)`: the text of `f()`, or of what it throws.
const PRELUDE: &str = "\
var OWN = ['two', 'cmp', 'stop', 'get', 'zero', 'mapper', 'first', 'close', 'setter'];\n\
function T(f) {\n\
  try { return String(f()); } catch (e) { return e.constructor.name + (OWN.indexOf(e.message) < 0 ? '' : ': ' + e.message); }\n\
}\n";

/// How a script runs.
#[derive(Clone, Copy, Debug)]
struct Mode {
    /// The human fast paths.
    fast: bool,
    /// A collection at every `stress`-th allocation (0: none).
    stress: u32,
}

/// Runs the script on a fresh isolate: its lines, or its uncaught exception.
fn run_here(src: &str, mode: Mode) -> Result<Vec<String>, String> {
    let unit = ep9_frontend::compile(
        src,
        SourceOpts::script(Strictness::Sloppy),
        CompileOptions::default(),
    )
    .expect("the script compiles");
    let mut iso = Isolate::new(IsolateConfig {
        heap: HeapConfig {
            gc_stress: mode.stress,
            verify_after_gc: mode.stress > 0,
            ..HeapConfig::default()
        },
        builtins: Some(&ep9_builtins::TABLE),
        compiler: Some(&HOOKS),
        ..IsolateConfig::default()
    })
    .expect("an isolate");
    iso.register_host_function("print", 1, print);
    iso.register_host_function("createRealm", 0, create_realm);
    iso.register_host_function("short", 2, short);
    let r = iso.with_cx_checkpoint(|cx| {
        cx.set_human_fast_paths(mode.fast);
        cx.run_script(unit, "collection_fast.js").map(|_| ())
    });
    let out = OUT.with(|o| core::mem::take(&mut *o.borrow_mut()));
    iso.collect_garbage();
    iso.verify_heap().expect("a valid heap");
    // The switch is process-wide, keyed by the isolate id: on again before the drop.
    iso.with_cx(|cx| {
        cx.set_human_fast_paths(true);
        Ok(())
    })
    .expect("no throw");
    r.map(|()| out).map_err(|e| e.message)
}

/// [`run_here`] on its own thread with a big stack (debug builds have no tail calls) and a time
/// guard.
fn run(what: &str, src: String, mode: Mode) -> Result<Vec<String>, String> {
    let (tx, rx) = channel();
    let t = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let _ = tx.send(run_here(&src, mode));
        })
        .expect("a thread");
    match rx.recv_timeout(Duration::from_secs(300)) {
        Ok(r) => {
            t.join().expect("no panic");
            r
        }
        Err(RecvTimeoutError::Timeout) => panic!("{what}: no answer in 300 s"),
        Err(RecvTimeoutError::Disconnected) => panic!("{what}: the script thread panicked"),
    }
}

/// Runs `src` in each mode; each run must print `want`.
fn check(name: &str, src: &str, want: &str) {
    check_with(name, src, want, 61);
}

/// [`check`] with a collection at every `period`-th allocation in the last mode.
fn check_with(name: &str, src: &str, want: &str, period: u32) {
    let want: Vec<&str> = want.lines().collect();
    for (n, fast, stress) in [(60, true, 0), (60, false, 0), (8, true, period)] {
        let mode = Mode { fast, stress };
        let what = format!("{name} N = {n} {mode:?}");
        let got = run(&what, format!("{PRELUDE}var N = {n};\n{src}"), mode)
            .unwrap_or_else(|e| panic!("{what}: uncaught {e}"));
        for (i, (g, w)) in got.iter().zip(&want).enumerate() {
            assert_eq!(g, w, "{what}: line {}", i + 1);
        }
        assert_eq!(got.len(), want.len(), "{what}: the number of lines");
    }
}

macro_rules! file {
    ($name:literal) => {
        include_str!(concat!("collection_fast/", $name))
    };
}

/// `unshift`, `splice`, `pop`, `push` and `shift` on each kind of store, with each guard of the
/// block move: holes, integrity levels, a read-only `length`, a prototype, an accessor, a proxy,
/// an index key on the prototype chain, a species constructor that changes the receiver.
#[test]
fn the_moves_of_a_dense_array() {
    check("moves", file!("moves.js"), file!("moves.txt"));
}

/// `indexOf`, `lastIndexOf` and `includes` for each kind of value in each kind of store, with a
/// match at every place around the steps of the vector loops.
#[test]
fn the_scans_of_a_dense_array() {
    check("scans", file!("scans.js"), file!("scans.txt"));
}

/// The callback loops: each kind of callee and `this`, a callback that changes the Array, a
/// throw, a stack overflow, a species constructor.
#[test]
fn the_callback_loops() {
    check("loops", file!("loops.js"), file!("loops.txt"));
}

/// `Array.from`, `new Set` and `new Map` over each kind of iterable, with each property that the
/// walk reads changed, a source that changes under the walk, and the closing of the iterator.
#[test]
fn the_walks_of_an_iterable() {
    check("walks", file!("walks.js"), file!("walks.txt"));
}

/// The methods of Map, Set, WeakMap and WeakSet for each kind of key and receiver, and for a key
/// object whose shape changes.
#[test]
fn the_keys_of_a_collection() {
    check("keyed", file!("keyed.js"), file!("keyed.txt"));
}

/// `bind` of each kind of target, the reads and results of property descriptors, `Object.keys`,
/// `values`, `entries` and `assign` of each kind of object, `parseInt`.
#[test]
fn the_ready_made_shapes() {
    check("shapes", file!("shapes.js"), file!("shapes.txt"));
}

/// `concat`, `slice`, the result of `splice` and `[...x]`: each pair of element kinds, each guard of
/// the copy with no steps (`abi/dense/whole.rs`), and Arrays of a second realm.
#[test]
fn the_copies_of_a_dense_array() {
    // Its many texts are many allocations: a collection at every 61st of them takes minutes.
    check_with("copies", file!("copies.js"), file!("copies.txt"), 997);
}

/// The Arrays of `map` and `filter` (`abi/dense/late.rs`): each order of kinds, holes and far
/// indexes, growth, callbacks that throw or change the source, and a species of its own.
#[test]
fn the_results_of_map_and_filter() {
    check("results", file!("results.js"), file!("results.txt"));
}

/// `for (x of y)`, destructuring and `[...y]` of each kind of iterable, with each property that a
/// step reads changed and put back.
#[test]
fn the_steps_of_an_iteration() {
    check("iterate", file!("iterate.js"), file!("iterate.txt"));
}

/// `sort` and `toSorted` for the lengths around the short form, with comparators that throw or
/// change the Array, and the order of the comparisons.
#[test]
fn the_order_of_a_sorted_array() {
    check("sorts", file!("sorts.js"), file!("sorts.txt"));
}

/// `join`, `toString` and `toLocaleString`: each kind of element, and an Array in itself.
#[test]
fn the_texts_of_an_array() {
    check("joins", file!("joins.js"), file!("joins.txt"));
}

/// The calls of proxy traps (`abi/callback.rs`): each kind of trap function, with `this` and the
/// arguments, a throw, a wrong result and a trap that changes the handler.
#[test]
fn the_traps_of_a_proxy() {
    check("traps", file!("traps.js"), file!("traps.txt"));
}

/// Nested array and object literals: new objects for each run of the site, in each realm.
#[test]
fn the_values_of_a_literal() {
    check("literals", file!("literals.js"), file!("literals.txt"));
}

/// `short(path, x, ...)`: true if the short path of `path` answers for these Values.
fn short<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // The builtins of Map and Set do not matter for the walk over an Array.
    const IDS: WalkIds = WalkIds {
        set_values: BuiltinId::new(1, 0),
        set_next: BuiltinId::new(1, 1),
        map_entries: BuiltinId::new(1, 2),
        map_next: BuiltinId::new(1, 3),
    };
    // `get Array [ @@species ]` (`ep9_builtins` `array.rs`).
    const SPECIES: BuiltinId = BuiltinId::new(3, 5);
    let path = cx.to_rust_string(args.get(0))?;
    let (x, y) = (args.get(1), args.get(2));
    let o = x.as_object().expect("an object");
    let answered = match path.as_str() {
        // A null pointer to the function: each call takes the general form.
        "callback" => !format!("{:?}", cx.callback(x, y)).contains("info: 0x0"),
        "bind" => {
            let f = x.as_function().expect("a function");
            cx.bind_plain(f, y, args.rest(3)).is_some()
        }
        "keys" => cx.own_enumerable(o, OwnKind::Keys)?.is_some(),
        "values" => cx.own_enumerable(o, OwnKind::Values)?.is_some(),
        "entries" => cx.own_enumerable(o, OwnKind::Entries)?.is_some(),
        "assign" => cx.assign_own(y.as_object().expect("an object"), o)?,
        "walk" => cx.walk(x, &IDS).is_some(),
        "spread" => cx.is_plain_spreadable(o),
        "unshift" => cx.dense_replace(o, 0, 0, args.rest(2))?.is_some(),
        "pop" => cx.dense_pop(o).is_some(),
        "element" => cx.dense_element(o, 0).is_some(),
        "concat" | "concat_object" => cx.dense_concat(o, args, SPECIES)?.is_some(),
        "slice" => cx.dense_slice(o, 0, 1, SPECIES)?.is_some(),
        "put_all" => cx.dense_put_all(o, 1, |_| y),
        _ => unreachable!("{path}"),
    };
    Ok(Local::boolean(answered))
}

/// Each short path answers for the plain case, and does not for a case that needs the steps of
/// the spec or with the human fast paths off. The scripts cannot see it: a guard that always
/// fails gives the same lines. (`iter_result.rs` counts the walks over a Set and a Map, and the
/// unit tests of `ep9_vm` have the descriptors.)
#[test]
fn each_short_path_answers_the_plain_case() {
    let src = "\
var plain = {\n\
  callback: [function () {}], bind: [function f(a) {}, 1, 2], keys: [{ a: 1 }], values: [{ a: 1 }], entries: [{ a: 1, b: 's' }],\n\
  assign: [{ a: 1 }, {}], walk: [[1, 2]], spread: [[1]], unshift: [[1, 2], 3], pop: [[1]], element: [[1]],\n\
  concat: [[1], 0, ['a']], concat_object: [[1], new (class extends Date {})(), function () {}], slice: [[1, , 2]], put_all: [[1], 2]\n\
};\n\
var other = {\n\
  callback: [class {}], bind: [Object.defineProperty(function () {}, 'name', { get: function () {} })], keys: [{ 1: 1 }], values: [{ get a() {} }],\n\
  entries: [new Proxy({}, {})], assign: [new Proxy({}, {}), {}], walk: [Object.assign([1], { [Symbol.iterator]: 1 })],\n\
  spread: [Object.assign([1], { [Symbol.isConcatSpreadable]: 1 })], unshift: [[1, , 2], 3], pop: [Object.freeze([1])], element: [[, 1]],\n\
  concat: [[1], 0, new Proxy([], {})], concat_object: [[1], { __proto__: { [Symbol.isConcatSpreadable]: false } }], slice: [Object.defineProperty([1], 'constructor', { value: Object })], put_all: [[, 1], 2]\n\
};\n\
var out = []; for (var cases of [plain, other]) for (var k in cases) out.push(k + ' ' + short.apply(null, [k].concat(cases[k])));\n\
print(out.join());";
    const PATHS: [&str; 15] = [
        "callback",
        "bind",
        "keys",
        "values",
        "entries",
        "assign",
        "walk",
        "spread",
        "unshift",
        "pop",
        "element",
        "concat",
        "concat_object",
        "slice",
        "put_all",
    ];
    for fast in [true, false] {
        for stress in [0, 61] {
            let got = run("short paths", String::from(src), Mode { fast, stress });
            // `dense_element` is the read of an element in each mode.
            let line =
                |plain: bool| PATHS.map(|p| format!("{p} {}", plain && (fast || p == "element")));
            let want = [line(true), line(false)].concat().join(",");
            assert_eq!(got, Ok(vec![want]), "fast {fast}, stress {stress}");
        }
    }
}

/// A random walk over all of it. The expected (lines, hash) are the ones of node; an Array step
/// that differs from the same step on an array-like object is a line of its own.
#[test]
fn a_random_walk_gives_the_log_of_node() {
    let src = file!("random.js");
    for (seed, steps, fast, stress, want) in [
        (1, 4000, true, 0, "4311 -1657140267"),
        (1, 4000, false, 0, "4311 -1657140267"),
        (2, 4000, true, 0, "4344 1677373563"),
        (3, 4000, true, 0, "4318 -1396805133"),
        (4, 4000, true, 61, "4307 -564472837"),
        (5, 300, true, 1, "321 -717407833"),
        (6, 300, false, 1, "324 1269250555"),
    ] {
        let mode = Mode { fast, stress };
        let what = format!("seed {seed}, {steps} steps, {mode:?}");
        let text = format!("var SEED = {seed}, STEPS = {steps};\n{src}");
        let got = run(&what, text, mode);
        assert_eq!(got, Ok(vec![String::from(want)]), "{what}");
    }
}
