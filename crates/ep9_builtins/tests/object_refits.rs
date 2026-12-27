//! JS-level tests of the refits (`ep9_vm` `shape/refit.rs`, `props/refit.rs`): an object keeps a fast
//! shape after a delete, a change of attributes, a new prototype and a lock, or goes to dictionary
//! mode when it had enough of them. JS sees no difference: every script gives the lines of node.
//!
//! The scripts and their expected lines are in `object_refits/`; a `.txt` file is the output of node
//! (`print` = the arguments as strings, joined by a space). Each script warms its sites `N` times and
//! no line depends on `N`: it runs with a big `N`, without the human fast paths, and with a small `N`
//! and a collection at every 61st allocation. Every run has a time guard.

use std::cell::RefCell;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{
    Args, CompileFailure, CompilerHooks, Cx, Isolate, IsolateConfig, JsKey, JsObject, JsResult,
    Local,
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

/// `putOwn(o, key, v)`: `Cx::put_own`.
fn put_own<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (o, k) = object_and_key(cx, args)?;
    cx.put_own(o, k, args.get(2))?;
    Ok(cx.new_string("done")?.into())
}

/// `member(o, key, v)`: `Cx::json_member`.
fn member<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (o, k) = object_and_key(cx, args)?;
    Ok(Local::boolean(cx.json_member(o, k, args.get(2))))
}

fn object_and_key<'s>(
    cx: &mut Cx<'s>,
    args: Args<'s>,
) -> JsResult<(Local<'s, JsObject>, Local<'s, JsKey>)> {
    let o = cx.to_object(args.get(0))?;
    let k = cx.to_property_key(args.get(1))?;
    Ok((o, k))
}

/// For `new Function`, which makes the sites of each step.
static HOOKS: CompilerHooks = CompilerHooks {
    compile_eval: |_, _| unreachable!("no eval in these scripts"),
    compile_function: |kind, params, body| {
        ep9_frontend::compile_function_ctor(kind, params, body, CompileOptions::default())
            .map_err(|e| CompileFailure::Internal(format!("{e:?}")))
    },
    compile_script: |_| unreachable!("no script in these scripts"),
};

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
    let opts = SourceOpts::script(Strictness::Sloppy);
    let unit = ep9_frontend::compile(src, opts, CompileOptions::default()).expect("it compiles");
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
    iso.register_host_function("putOwn", 3, put_own);
    iso.register_host_function("member", 3, member);
    let r = iso.with_cx_checkpoint(|cx| {
        cx.set_human_fast_paths(mode.fast);
        cx.run_script(unit, "object_refits.js").map(|_| ())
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

/// Runs `src` on a thread with a big stack (debug builds have no tail calls) and a time guard; it
/// must print `want`.
fn check(what: &str, src: String, mode: Mode, want: &[&str]) {
    let what = format!("{what}, {mode:?}");
    let (tx, rx) = channel();
    let t = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let _ = tx.send(run_here(&src, mode));
        })
        .expect("a thread");
    let got = match rx.recv_timeout(Duration::from_secs(600)) {
        Ok(r) => {
            t.join().expect("no panic");
            r.unwrap_or_else(|e| panic!("{what}: {e}"))
        }
        Err(RecvTimeoutError::Timeout) => panic!("{what}: no answer in 600 s"),
        Err(RecvTimeoutError::Disconnected) => panic!("{what}: the script thread panicked"),
    };
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        assert_eq!(g, w, "{what}: line {}", i + 1);
    }
    assert_eq!(got.len(), want.len(), "{what}: the number of lines");
}

/// `T(f)`: the text of `f()`, or of what it throws.
const PRELUDE: &str = "function T(f) {\n\
       try { return String(f()); } catch (e) { return e.constructor.name + ': ' + e.message; }\n\
     }\n";

/// Runs `src` in each mode, with `N` = `big` and with `N` = `small`.
fn check_modes(name: &str, src: &str, want: &str, big: u32, small: u32) {
    let want: Vec<&str> = want.lines().collect();
    for (n, fast, stress) in [(big, true, 0), (big, false, 0), (small, true, 61)] {
        let text = format!("{PRELUDE}var N = {n};\n{src}");
        check(
            &format!("{name}, N = {n}"),
            text,
            Mode { fast, stress },
            &want,
        );
    }
}

macro_rules! file {
    ($name:literal) => {
        include_str!(concat!("object_refits/", $name))
    };
}

/// Each step alone at sites that are warm on the shape before it and on the one after it: loads,
/// stores, adds, deletes, `in`, for-in, copies, JSON, calls; elements and private names of a locked
/// object.
#[test]
fn each_step_at_warm_sites() {
    check_modes("steps", file!("steps.js"), file!("steps.txt"), 20, 2);
}

/// The classes of TypeScript and Babel, the site of a `new` whose function changes, a prototype
/// that changes under warm calls.
#[test]
fn functions_and_prototypes_that_change() {
    check_modes(
        "functions",
        file!("functions.js"),
        file!("functions.txt"),
        60,
        9,
    );
}

/// The parts that keep a shape, an accessor or a key (assign, bind, JSON, getters, default constructors,
/// global names, Map keys, `RegExp` objects), each at sites that see one change, a few and all of them.
#[test]
fn parts_that_keep_a_shape() {
    check_modes("late", file!("late.js"), file!("late.txt"), 20, 2);
}

/// `Cx::put_own` and `Cx::json_member` add only to an object that is extensible: a frozen object
/// has a fast shape too, and its shape can have a transition for the key.
#[test]
fn a_locked_object_takes_no_add_of_a_host() {
    let src = "var P = {}, keep = [];\n\
         var made = () => { var o = Object.create(P); o.a = 1; o.b = 2; return o; };\n\
         // The shape {a, b} of the locked tree has a child for `c`: from the refit of {x, a, b, c}.\n\
         var x = Object.create(P); x.x = 0; x.a = 1; x.b = 2; x.c = 3; Object.preventExtensions(x); delete x.x; keep.push(x);\n\
         for (var lock of [o => o, Object.preventExtensions, Object.seal, Object.freeze]) {\n\
           for (var add of [putOwn, member]) {\n\
             var o = lock(made());\n\
             var r = T(() => add(o, 'c', 3));\n\
             print(r, JSON.stringify(o), Object.isExtensible(o));\n\
           }\n\
         }";
    let want = [
        "done {\"a\":1,\"b\":2,\"c\":3} true",
        "true {\"a\":1,\"b\":2,\"c\":3} true",
        "TypeError: Cannot define property c, object is not extensible {\"a\":1,\"b\":2} false",
        "false {\"a\":1,\"b\":2} false",
        "TypeError: Cannot define property c, object is not extensible {\"a\":1,\"b\":2} false",
        "false {\"a\":1,\"b\":2} false",
        "TypeError: Cannot define property c, object is not extensible {\"a\":1,\"b\":2} false",
        "false {\"a\":1,\"b\":2} false",
    ];
    for stress in [0, 1] {
        let mode = Mode { fast: true, stress };
        check("adds of a host", format!("{PRELUDE}{src}"), mode, &want);
    }
}

/// Maps against a model, records, objects that change more often than the fast mode allows, objects
/// on each side of its limits.
#[test]
fn objects_past_the_limits() {
    check_modes("maps", file!("maps.js"), file!("maps.txt"), 60, 4);
}

/// A random walk over all of it.
#[test]
fn a_random_walk_gives_the_log_of_node() {
    let want: Vec<&str> = file!("walk.txt").lines().collect();
    for (from, n, fast, stress) in [(1, 60, true, 0), (61, 15, false, 0), (76, 1, true, 61)] {
        let what = format!("programs {from} to {}", from + n - 1);
        let src = format!("var FROM = {from}, N = {n};\n{}", file!("walk.js"));
        check(
            &what,
            src,
            Mode { fast, stress },
            &want[from - 1..from - 1 + n],
        );
    }
}
