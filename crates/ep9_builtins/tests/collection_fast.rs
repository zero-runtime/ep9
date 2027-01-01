//! JS-level tests of the short paths of the builtins on Arrays, Maps, Sets, bound functions and
//! descriptors: the block moves and scans of a dense Array (`ep9_vm` `abi/dense.rs`), the calls of
//! a callback loop (`abi/callback.rs`), a walk with no iterator object (`abi/walk.rs`), the
//! ready-made shapes (`abi/ready.rs`), the own keys of a plain object (`abi/own.rs`) and the
//! one-pass lookups of a table (`ordered_table.rs`); and of the forms that a call instruction asks before it
//! makes a frame (`forms_*.js`). A short path may only be faster: every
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
    run_counted(src, mode).0
}

/// [`run_here`], and the cells that the isolate freed up to the collection after the script, with
/// their bytes.
fn run_counted(src: &str, mode: Mode) -> (Result<Vec<String>, String>, [u64; 2]) {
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
            // (`GcStats::freed_bytes` counts each cell only with it)
            zap: true,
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
    let freed = iso.gc_stats();
    // The switch is process-wide, keyed by the isolate id: on again before the drop.
    iso.with_cx(|cx| {
        cx.set_human_fast_paths(true);
        Ok(())
    })
    .expect("no throw");
    let r = r.map(|()| out).map_err(|e| e.message);
    (r, [freed.freed_cells, freed.freed_bytes])
}

/// [`run_here`] on its own thread with a big stack (debug builds have no tail calls) and a time
/// guard.
fn run(what: &str, src: String, mode: Mode) -> Result<Vec<String>, String> {
    guarded(what, move || run_here(&src, mode))
}

/// `f` on its own thread, as [`run`].
fn guarded<T: Send + 'static>(what: &str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = channel();
    let t = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let _ = tx.send(f());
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

/// The Array methods as a program calls them (`leaf.rs` and `ep9_builtins` `short.rs`): 0 to 4 arguments, each
/// kind of store and of receiver, an index key on the prototype, arguments that change the Array.
#[test]
fn the_calls_of_the_array_methods() {
    // Its many texts are many allocations: a collection at every 61st of them takes minutes.
    check_with(
        "forms_array",
        file!("forms_array.js"),
        file!("forms_array.txt"),
        1999,
    );
}

/// The functions of Object, Reflect and Function on each kind of value, `bind`, the methods of the primitives.
#[test]
fn the_calls_of_the_object_functions() {
    check_with(
        "forms_object",
        file!("forms_object.js"),
        file!("forms_object.txt"),
        997,
    );
}

/// The String methods on one-byte and two-byte texts, ropes and other receivers, the URI functions, the case
/// mappings, texts to numbers and numbers to texts of a language.
#[test]
fn the_calls_of_the_string_methods() {
    check_with(
        "forms_text",
        file!("forms_text.js"),
        file!("forms_text.txt"),
        997,
    );
}

/// What `abi/ready.rs` keeps for the conversions of objects, the methods of primitives and new objects, with each
/// change that ends it; bound functions; the texts of errors, symbols, functions and expressions; escapes and
/// cases of two-byte texts; Math.max and its like of many values (`leaf/many.rs`); JSON with a gap.
#[test]
fn the_kept_values_of_a_conversion() {
    check_with(
        "forms_kept",
        file!("forms_kept.js"),
        file!("forms_kept.txt"),
        997,
    );
}

/// The methods of Number, Math and BigInt, and the conversions, at the edges of their short forms.
#[test]
fn the_calls_of_the_number_methods() {
    check_with(
        "forms_number",
        file!("forms_number.js"),
        file!("forms_number.txt"),
        997,
    );
}

/// The methods of Date, `Date.parse`, and a Date as a primitive.
#[test]
fn the_calls_of_the_date_methods() {
    check_with(
        "forms_date",
        file!("forms_date.js"),
        file!("forms_date.txt"),
        997,
    );
}

/// The typed arrays and DataView: each type, each kind of buffer, arguments that change the buffer.
#[test]
fn the_calls_of_the_typed_array_methods() {
    check_with(
        "forms_typed",
        file!("forms_typed.js"),
        file!("forms_typed.txt"),
        1999,
    );
}

/// The iterator helpers over each kind of iterator, the Set methods, and the copies of a Map and a Set.
#[test]
fn the_calls_of_the_iterator_helpers() {
    check_with(
        "forms_iterator",
        file!("forms_iterator.js"),
        file!("forms_iterator.txt"),
        199,
    );
}

/// More shapes and Arrays in turn than a kept list has places, a Set without a small one, texts that are no plain
/// number, the search of a text among objects, a typed array from BigInts: what leaves a short way early.
#[test]
fn the_ways_out_of_the_kept_lists() {
    check_with(
        "forms_many",
        file!("forms_many.js"),
        file!("forms_many.txt"),
        997,
    );
}

/// The Arrays that a Map, a Set and their iterators give at once, the copies of a whole table, and `splice` with as
/// many elements in as out: each kind of key, tables that change under an iterator, each property changed before.
#[test]
fn the_arrays_of_the_entries_of_a_table() {
    check_with("entries", file!("entries.js"), file!("entries.txt"), 1999);
}

/// Iterator helpers on top of each other: the properties that a step reads changed, a helper that its own callback
/// asks, the inner iterators of `flatMap`, the stack of a throw, and as many helpers as the stack does not hold.
#[test]
fn the_steps_of_a_chain_of_iterator_helpers() {
    check_with("helpers", file!("helpers.js"), file!("helpers.txt"), 1999);
}

/// Atomics on each kind of view and value, the views that `new` makes on each kind of buffer, typed arrays from
/// others and from lists, and buffers with many views, dead ones among them, that move or change their length.
#[test]
fn the_views_of_a_buffer() {
    check_with("buffers", file!("buffers.js"), file!("buffers.txt"), 1999);
}

/// The results that are made at once: `flat`, `join` with holes, a Set of an Array, `Array.from` of each iterable, the
/// typed arrays of a list; and loops over holes. With holes that a prototype fills, also in the middle of the loop,
/// Proxies, an Array in itself, a species, and lengths that a conversion changes.
#[test]
fn the_results_that_are_made_at_once() {
    check_with("fills", file!("fills.js"), file!("fills.txt"), 1999);
}

/// Short ways that stop in the middle and leave the rest to the steps: `join` at a late hole and at a long run of them,
/// `flat` at a hole, a Proxy or an accessor, the typed arrays of a list with one element that is no Number,
/// `Array.from` of an iterator that is not new. And small Sets, a loop over holes that a callback fills by a
/// prototype, `splice` of a hole that a setter takes.
#[test]
fn the_rest_after_a_front_that_is_made_at_once() {
    check_with("fronts", file!("fronts.js"), file!("fronts.txt"), 1999);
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
  spread: [Object.assign([1], { [Symbol.isConcatSpreadable]: 1 })], unshift: [Object.freeze([1, 2]), 3], pop: [Object.freeze([1])], element: [[, 1]],\n\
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

/// The cells that one turn of `body` makes and their bytes (dead at the end: each turn drops its
/// result), after `setup`: the difference of two lengths of the loop, so what the rest of the
/// script makes does not count.
fn garbage(setup: &str, body: &str, fast: bool) -> [f64; 2] {
    let freed = |turns: u32| {
        let src = format!("{setup}\nfor (var i = 0, r; i < {turns}; i++) {{ {body} }}\nr = 0;");
        let mode = Mode { fast, stress: 0 };
        let (r, freed) = guarded(body, move || run_counted(&src, mode));
        assert_eq!(r, Ok(vec![]), "{body}");
        freed
    };
    let (few, many) = (freed(500), freed(1500));
    [0, 1].map(|i| (many[i] as f64 - few[i] as f64) / 1000.0)
}

/// A short path makes no cells and no bytes that the steps of the spec do not make: a program that
/// keeps the results would hold them. (A `join` that copied the text of a lone element made the
/// peak memory of a program that keeps the lines of its log a quarter larger.) One case is not in
/// the list: a `join` with no separator and 33 to 64 units per element makes one flat text where the
/// steps make a rope of 32 bytes per element.
#[test]
fn a_short_path_makes_no_more_than_the_steps() {
    // The text of a lone element is the result: no new cell for a rope, a flat string or a number.
    const ROPE: &str = "var t = 'the first part and ' + String(Math), a = [t];";
    for (setup, body) in [
        (ROPE, "r = a.join(' ');"),
        (ROPE, "r = a.join('');"),
        (ROPE, "r = String(a);"),
        ("var a = ['abc'];", "r = a.join();"),
        ("var a = [7];", "r = a.join();"),
        ("var a = [undefined];", "r = a.join();"),
        ("var a = [null];", "r = a.join();"),
        (
            "var a = ['some text', true];",
            "a.length = 1; r = a.join();",
        ),
    ] {
        let [cells, bytes] = garbage(setup, body, true);
        assert!(
            cells < 0.5 && bytes < 8.0,
            "{setup} {body}: {cells} cells, {bytes} bytes"
        );
    }
    let ints = "var a = [1, 2, 3, 4, 5, 6, 7, 8, 9], f = function (x) { return x; };";
    let texts = "var a = ['s0', 's1', 's2', 's3', 's4'], f = function (x) { return x !== 's1'; };";
    let long = "var a = new Array(100).fill('x'.repeat(100));";
    let lines =
        "var a = new Array(1000).fill('x'.repeat(12)), b = new Array(1000).fill('y'.repeat(40));";
    let sets = "var s = new Set([1, 2, 3]), m = new Map([[1, 'a'], [2, 'b']]);";
    for (setup, body) in [
        (texts, "r = a.join('');"),
        (texts, "r = a.join(', ');"),
        (ints, "r = a.join();"),
        (long, "r = a.join('');"),
        (long, "r = ['<', a.join(''), '>'].join('');"),
        (lines, "r = a.join('');"),
        (lines, "r = b.join('\\n');"),
        (ints, "r = a.concat();"),
        (ints, "r = a.concat(a, 'x', [1.5]);"),
        (ints, "r = a.slice(2);"),
        (ints, "r = a.splice(2, 3); a.push(1, 2, 3);"),
        (ints, "r = [...a];"),
        (ints, "r = [0, ...a];"),
        (sets, "r = [...s];"),
        (sets, "r = [...m];"),
        (sets, "r = [...m.values()];"),
        (ints, "r = a.map(f);"),
        (ints, "r = a.map(function (x) { return x / 4; });"),
        (
            ints,
            "r = a.map(function (x) { return x > 4 ? 's' : x / 2; });",
        ),
        (ints, "r = a.map(f); r.push(1);"),
        (texts, "r = a.filter(f);"),
        (texts, "r = a.filter(f); r.push('t');"),
        (texts, "r = a.filter(function () { return false; });"),
        (texts, "r = a.toSorted();"),
        (texts, "r = ['b', 'c', 'a'].sort();"),
        ("", "r = [[1, 2], ['a'], [1.5], []];"),
        ("", "r = { a: { b: i, c: [i] }, d: {}, e: [[]] };"),
        (
            "",
            "r = { a: {}, b: [] }; r.a.x = 1; r.a.y = 2; r.b.push(i);",
        ),
        ("var o = { a: 1, b: 's', c: 2 };", "r = Object.keys(o);"),
        ("var o = { a: 1, b: 's', c: 2 };", "r = Object.entries(o);"),
        (ints, "for (var x of a) r = x;"),
        (ints, "for (var x of a.entries()) r = x;"),
        (
            "var p = new Proxy({ a: 1 }, { get: function (t, k) { return t[k]; } });",
            "r = p.a;",
        ),
    ] {
        let (short, steps) = (garbage(setup, body, true), garbage(setup, body, false));
        assert!(
            short[0] < steps[0] + 0.1 && short[1] < steps[1] + 4.0,
            "{setup} {body}: {short:?} cells and bytes, the steps make {steps:?}"
        );
    }
}
