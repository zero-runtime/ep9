//! The calls that leave the text of T1: host functions, bound functions, `call`, `apply`, a spread, new
//! collections, the callbacks of builtins. Each script runs in T0 and in T1 code of both forms, forced and
//! sampled; the logs are equal, also with a GC at every allocation.
//!
//! | Test | Script | It shows |
//! |---|---|---|
//! | `each_form_of_a_call_with_each_callee` | `t1_calls/forms.js` | 43 forms of a call, 42 kinds of callee, 8 receivers, 9 argument lists (0 to 300 arguments); the T0 log is the one of node ([`NODE_FORMS`]) |
//! | `a_callee_that_throws_collects_or_changes_the_call` | `t1_calls/changes.js` | a throw with its stack lines, a GC while only the new frame holds the arguments, a callee that changes the site, the array, the list, the target of a bound function; `call`, the iterator of arrays, `get`, `size` and `next` replaced and put back |
//! | `calls_with_wide_operands` | `t1_calls/wide.js` | calls in a function with 300 locals, whose operands are 2 bytes; the T0 log is the one of node |
//! | `a_full_stack_in_each_form` | `t1_calls/stack.js` | the RangeError of 9 ways of a recursion, and 22 calls tried again on each frame of the way back. In a build with no optimization the 3 ways through Rust end at the limit of the native stack, so there no call must meet a full stack on them |
//! | `a_made_frame_ends_with_its_call` | `t1_calls/marks.js` | a bound function with bound arguments, whose frame entry 23 of T1 code makes before entry 22 writes its return pc: a throw, a full stack, a GC, a poll, a bound function in it and as a getter, callbacks from Rust, a constructor; after each one a call of each other kind gives its own result, so no mark of the frame is left. A debug build checks at each entry that there is none (`native::no_call_mark`). The T0 log is the one of node ([`NODE_MARKS`]) |
//! | `a_termination_leaves_no_made_frame` | - | the script ends by a termination at the poll of such a call, at 40 places of the budget, and the isolate runs the next script |
//! | `functions_of_another_realm` | `t1_calls/realms.js` | functions, bound functions and builtins of another realm: their `this`, their results and their errors |
//! | `reflect_construct_samples_the_constructor` | - | a class that only `Reflect.construct` runs, and that has no loop and no call, gets samples, so it can get code; also below default constructors |
//! | `default_constructors_cost_the_same_in_each_form` | - | constructs that pass default constructors, by `new`, with a spread operand, by `Reflect.construct` and of a bound class: T1 code of form N and of form T prints the log of T0, with the stack texts, and takes its budget units (a call after such a construct is counted as in T0, whose count is for some units of each period); a `Reflect.construct` in a function takes them in form T only, in form N 1 more |
//! | `the_last_unit_samples_the_function_that_starts` | - | T0, the last budget unit at each place of a construct: the sample is of the function that takes it, also if the construct cannot pass a default constructor (a spread list with a double, a Proxy or a bound function as new.target) or passes one before a class with fields |
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

use std::cell::RefCell;
use std::sync::OnceLock;
use std::time::Duration;

use ep9_tier::{Permit, TierFlags, exec_options_for, set_permit};
use ep9_vm::tier::{HotReason, TierHooks, TierStart};
use ep9_vm::{
    Args, Cx, Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig, JsResult, Local, Preset,
};

const FORCE: TierFlags = TierFlags {
    t1: false,
    force: true,
};
const SAMPLED: TierFlags = TierFlags {
    t1: true,
    force: false,
};

/// 1 of `STEP` calls of `forms.js` runs, and the [`digest`] of its log in node 24.
const STEP: u32 = if cfg!(debug_assertions) { 7 } else { 1 };
const NODE_FORMS: u64 = if cfg!(debug_assertions) {
    0x48BF_8C43_9879_B7F7
} else {
    0x4F7C_F79A_0F79_948E
};

/// The rounds of `marks.js`, its calls between two rounds, and the [`digest`] of its log in node 24.
const MARKS: (u32, u32) = if cfg!(debug_assertions) {
    (12, 4001)
} else {
    (40, 12001)
};
const NODE_MARKS: u64 = if cfg!(debug_assertions) {
    0x087E_F76B_3714_2A99
} else {
    0x0A2B_65C6_5C7F_F3F4
};

thread_local! {
    static LOG: RefCell<String> = const { RefCell::new(String::new()) };
}

fn print<'s>(cx: &mut Cx<'s>, _: Local<'s>, args: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    let line: Vec<String> = (0..args.len()).map(|i| cx.display(args.get(i))).collect();
    LOG.with(|log| {
        let mut log = log.borrow_mut();
        log.push_str(&line.join(" "));
        log.push('\n');
    });
    Ok(Local::undefined())
}

/// The functions that each new realm has.
const OTHER: &str = "function f(a, b) { return [this === globalThis, typeof this, a, b, arguments.length, [] instanceof Array].join(); }
    function g(a) { 'use strict'; return [this === undefined, a, arguments.length].join(); }
    function boom() { null.x; }";

/// `createRealm()`: a new realm with [`OTHER`]; its global object.
fn create_realm<'s>(
    cx: &mut Cx<'s>,
    _: Local<'s>,
    _: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let realm = cx.create_realm()?;
    let unit = ep9_frontend::compile_script(OTHER, ep9_frontend::Strictness::Sloppy);
    let unit = unit.expect("the script compiles");
    cx.with_realm(realm, |cx| cx.run_script(unit, "other.js").map(|_| ()))?;
    Ok(realm.into())
}

/// FNV-1a of the bytes of `log`.
fn digest(log: &str) -> u64 {
    log.bytes().fold(0xCBF2_9CE4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01B3)
    })
}

/// How a run is made: the dispatch, the T1 flags (`None`: T0), a GC at every allocation.
type Way = (Dispatch, Option<TierFlags>, bool);

/// The log of `src` in a new isolate with all builtins, or its uncaught exception.
fn log(way: Way, src: &str) -> Result<String, String> {
    let (dispatch, flags, gc_stress) = way;
    static PERMIT: OnceLock<()> = OnceLock::new();
    PERMIT.get_or_init(|| {
        let _ = set_permit(Permit::BUILD);
    });
    let exec = match flags {
        Some(f) => exec_options_for(Preset::JIT, f, dispatch).expect("the options of T1"),
        None => ExecOptions::jit(),
    };
    let mut config = IsolateConfig {
        dispatch,
        builtins: Some(&ep9_builtins::TABLE),
        ..IsolateConfig::default()
    };
    if gc_stress {
        config.heap.gc_stress = 1;
        config.heap.verify_after_gc = true;
    }
    LOG.with(|log| log.borrow_mut().clear());
    let unit = ep9_frontend::compile_script(src, ep9_frontend::Strictness::Sloppy)
        .unwrap_or_else(|e| panic!("the script compiles: {e:?}"));
    let mut iso = Isolate::new_with(config, exec).expect("an isolate");
    iso.register_host_function("print", 1, print);
    iso.register_host_function("createRealm", 0, create_realm);
    let r = iso
        .with_cx_checkpoint(|cx| cx.run_script(unit, "t.js").map(|_| ()))
        .map_err(|e| e.message);
    let _ = iso.take_unhandled_rejections();
    r.map(|()| LOG.with(|log| core::mem::take(&mut *log.borrow_mut())))
}

/// Runs `f` on a thread with 64 MiB of native stack; a run that takes more than 10 minutes fails.
fn guarded<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    let thread = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let _ = tx.send(f());
        })
        .unwrap();
    match rx.recv_timeout(Duration::from_secs(600)) {
        Ok(v) => v,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("no result after 600 s"),
        Err(_) => match thread.join() {
            Err(p) => std::panic::resume_unwind(p),
            Ok(()) => unreachable!("the thread sends before it ends"),
        },
    }
}

/// The T0 log of `src`, after a check that T1 gives the same; `gc`: the script for the runs with GC
/// stress, if they are wanted.
fn equal_in_t1(name: &'static str, src: String, gc: Option<String>) -> String {
    guarded(move || {
        let same = |src: &str, ways: &[Way]| {
            let want = log((Dispatch::Match, None, ways[0].2), src);
            assert!(want.is_ok(), "{name}: {want:?}");
            for &way in ways {
                // In a build with no tail calls the T0 handlers nest on the native stack.
                if way.0 == Dispatch::Sibling && (!cfg!(unix) || nests()) {
                    continue;
                }
                let got = log(way, src);
                if got != want {
                    let (Ok(got), Ok(want)) = (&got, &want) else {
                        panic!("{name} {way:?}: {got:?}");
                    };
                    let at = want.lines().zip(got.lines()).find(|(w, g)| w != g);
                    let words = at.map(|(w, g)| {
                        let first = w.split(' ').next().unwrap_or("").to_owned();
                        let differs = w.split(' ').zip(g.split(' ')).find(|(w, g)| w != g);
                        (first, format!("{differs:?}"))
                    });
                    panic!("{name} {way:?}: T0 and T1 differ: {words:?}");
                }
            }
            want.unwrap()
        };
        let sibling = Dispatch::Sibling;
        let want = same(
            &src,
            &[
                (Dispatch::Match, Some(FORCE), false),
                (sibling, Some(FORCE), false),
                (sibling, Some(SAMPLED), false),
                (sibling, None, false),
            ],
        );
        if let Some(src) = gc {
            same(
                &src,
                &[
                    (Dispatch::Match, Some(FORCE), true),
                    (sibling, Some(FORCE), true),
                    (sibling, None, true),
                ],
            );
        }
        want
    })
}

/// Whether the T0 handlers of this build nest on the native stack: a debug build of `ep9_vm` with no
/// optimization (CI has some, `.github/ci-debug-fast.toml`).
fn nests() -> bool {
    static NESTS: OnceLock<bool> = OnceLock::new();
    cfg!(debug_assertions)
        && *NESTS.get_or_init(|| {
            let src = "function f(x) { return x + 1; }
                let s = 0; for (let i = 0; i < 1000000; i++) s = f(s);";
            let hook = std::panic::take_hook();
            std::panic::set_hook(Box::new(|_| {}));
            let run = std::thread::Builder::new().stack_size(8 << 20);
            let run = run.spawn(|| log((Dispatch::Sibling, None, false), src));
            let nests = run.unwrap().join().is_err();
            std::panic::set_hook(hook);
            nests
        })
}

#[test]
fn each_form_of_a_call_with_each_callee() {
    let src = |step: u32| format!("var STEP = {step};\n{}", include_str!("t1_calls/forms.js"));
    let log = equal_in_t1("forms", src(STEP), Some(src(331)));
    assert_eq!(
        digest(&log),
        NODE_FORMS,
        "T0 and node differ:\n{}",
        &log[..2000]
    );
}

#[test]
fn a_callee_that_throws_collects_or_changes_the_call() {
    let src = |n: u32| {
        let script = include_str!("t1_calls/changes.js");
        format!("var ROUNDS = {n};\n{script}")
    };
    let log = equal_in_t1("changes", src(24), Some(src(3)));
    // One row of each kind, by hand.
    for row in [
        "call=0,b0,,2",
        "bound2=x7,y7,7,5",
        "throw bound=RangeError:at 1",
        "site=first3second",
        "length=31,2,30",
        "mapped=changed,changed,,2",
    ] {
        assert!(
            log.lines().any(|l| l == row),
            "no row {row}:\n{}",
            &log[..3000]
        );
    }
}

/// The calls of a function with more registers than an operand of 1 byte can name: `Wide` instructions.
#[test]
fn calls_with_wide_operands() {
    let vars: Vec<String> = (0..300).map(|i| format!("v{i} = a[{i}]")).collect();
    let script = include_str!("t1_calls/wide.js");
    let src = script.replace("VARS", &vars.join(", "));
    let log = equal_in_t1("wide", src.clone(), Some(src));
    // The line of node.
    let want = "299,299,299,299,100,got,1,object299,object1-299,object297-298-299,object299,object298-299,\
        object296-297-298-299,object299,object297-298-299,object298-299,object299,object298-299,object297-298-299,objectx-y,\
        objectx-y-299,objectx-y-298-299,objectx-y-297-298-299-0,299,7,7,2";
    assert_eq!(log, format!("{want}\n").repeat(4));
}

#[test]
fn a_full_stack_in_each_form() {
    let pads = if cfg!(debug_assertions) { 2 } else { 12 };
    let nests = nests();
    let script = include_str!("t1_calls/stack.js");
    let src = format!("var PADS = {pads}, NESTS = {nests};\n{script}");
    let log = equal_in_t1("stack", src, None);
    assert_eq!(log.lines().count(), 9, "{log}");
    for line in log.lines() {
        let (way, line) = line.split_once(' ').expect("the name of the way");
        // Some form met a full stack; not asked of a way that ends at the limit of the native stack.
        let native = nests && ["map", "reflect", "replace"].contains(&way);
        let met = if native { "native" } else { "true" };
        let all_run = "k".repeat(22);
        let want = format!("Maximum call stack size exceeded {all_run} true {met}");
        assert_eq!(line, want, "{way}");
    }
}

#[test]
fn a_made_frame_ends_with_its_call() {
    let src = |(rounds, calls): (u32, u32)| {
        let script = include_str!("t1_calls/marks.js");
        format!("var ROUNDS = {rounds}, LOOP = {calls};\n{script}")
    };
    let log = equal_in_t1("marks", src(MARKS), Some(src((2, 5))));
    assert_eq!(
        digest(&log),
        NODE_MARKS,
        "T0 and node differ:\n{}",
        &log[..3000]
    );
}

/// `stop()` asks for a termination; the poll that takes it comes later, at a call of a bound function with
/// bound arguments or in its callee. No mark and no frame of that call is left: the next script of the
/// isolate makes the calls of `marks.js`.
#[test]
fn a_termination_leaves_no_made_frame() {
    thread_local! {
        static STOP: RefCell<Option<ep9_vm::TerminateHandle>> = const { RefCell::new(None) };
    }
    fn stop<'s>(_: &mut Cx<'s>, _: Local<'s>, _: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
        STOP.with(|h| h.borrow().as_ref().expect("a handle").terminate());
        Ok(Local::undefined())
    }
    let ends = [
        "for (;;) n = add(n);",
        // Only the calls poll.
        "tree(90);",
        "for (;;) [1, 2, 3].map(add);",
        "for (;;) o.g;",
    ];
    guarded(move || {
        let _ = set_permit(Permit::BUILD);
        for dispatch in [Dispatch::Match, Dispatch::Sibling] {
            if dispatch == Dispatch::Sibling && (!cfg!(unix) || nests()) {
                continue;
            }
            let exec = exec_options_for(Preset::JIT, FORCE, dispatch).expect("the options of T1");
            let config = IsolateConfig {
                dispatch,
                builtins: Some(&ep9_builtins::TABLE),
                ..IsolateConfig::default()
            };
            let mut iso = Isolate::new_with(config, exec).expect("an isolate");
            iso.register_host_function("print", 1, print);
            iso.register_host_function("stop", 0, stop);
            STOP.with(|h| *h.borrow_mut() = Some(iso.terminate_handle()));
            let mut run = |src: &str| {
                let unit = ep9_frontend::compile_script(src, ep9_frontend::Strictness::Sloppy)
                    .unwrap_or_else(|e| panic!("the script compiles: {e:?}"));
                iso.with_cx(|cx| cx.run_script(unit, "t.js").map(|_| ()))
            };
            LOG.with(|log| log.borrow_mut().clear());
            let marks = include_str!("t1_calls/marks.js");
            run(&format!("var ROUNDS = 1, LOOP = 5;\n{marks}")).expect("the first script ends");
            let log = || LOG.with(|log| core::mem::take(&mut *log.borrow_mut()));
            let want = log();
            assert!(want.contains("overflow RangeErrortrue10"), "{want}");
            for place in 0..40 {
                let end = ends[place % ends.len()];
                let r = run(&format!(
                    "var n = 0; {{ let add = (function (a, b) {{ return a + b; }}).bind(null, 1), o = {{}};
                     let tree = (function (t, k) {{ if (k > 0) {{ tree(k - 1); tree(k - 1); }} }}).bind(null, 't');
                     Object.defineProperty(o, 'g', {{ get: add }});
                     (function () {{ for (let i = 0; i < {place}; i++) add(i); stop(); {end} }})(); }}"
                ));
                assert!(r.expect_err("terminated").terminated, "{place}: {end}");
                run("out.length = 0; depth = 0; for (var name in ways) out.push(name + ' ' + ways[name](0) + ' | ' + after(0)); out.push('loop 5 ' + after(0)); print(out.join('\\n'));")
                    .expect("the next script ends");
                assert_eq!(log(), want, "{place}: {end}");
            }
        }
    });
}

#[test]
fn functions_of_another_realm() {
    let src = include_str!("t1_calls/realms.js").to_owned();
    let log = equal_in_t1("realms", src.clone(), Some(src));
    for row in [
        "f true,object,0,,1,true",
        "f.call true,object,3,,1,true",
        "own bound true,object,1,4,2",
        "rcall true,object,2,,1",
        "boom.c TypeErrorfalsetrue",
        "slice RA2",
        "concat RA4",
        "next Ofalse",
        "size 1",
    ] {
        assert!(log.lines().any(|l| l == row), "no row {row}:\n{log}");
    }
}

thread_local! {
    /// The functions that [`NAMES`] saw in a sample.
    static SAMPLED_NAMES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Notes the function of each sample and makes no code.
static NAMES: TierHooks = TierHooks {
    on_hot: |_, f, reason| {
        if reason != HotReason::VectorMade {
            SAMPLED_NAMES.with(|s| s.borrow_mut().push(format!("{f:?}")));
        }
    },
    on_osr: |_, _, _| 0,
    on_invalidate: |_, _| {},
};

/// The functions of the samples of a run of `src` in T0, in order.
fn samples_of(src: &str) -> Vec<String> {
    let config = IsolateConfig {
        builtins: Some(&ep9_builtins::TABLE),
        // A function with no vector gives no sample.
        feedback_threshold: 0,
        ..IsolateConfig::default()
    };
    let exec = ExecOptions::jit().tier_hooks(&NAMES, TierStart::Sampled);
    let mut iso = Isolate::new_with(config, exec).expect("an isolate");
    iso.register_host_function("print", 1, print);
    let unit = ep9_frontend::compile_script(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    SAMPLED_NAMES.with(RefCell::take);
    let r = iso.with_cx_checkpoint(|cx| cx.run_script(unit, "test.js").map(|_| ()));
    assert!(r.is_ok(), "{src}: {:?}", r.map_err(|e| e.message));
    SAMPLED_NAMES.with(RefCell::take)
}

/// (The same for `new`: `ep9_tier` `tests/t1_construct.rs`.)
#[test]
fn reflect_construct_samples_the_constructor() {
    for class in [
        "Base",
        "class C extends Base {}",
        "class C extends class extends Base {} {}",
    ] {
        let src = format!(
            "class Base {{ constructor(v) {{ this.v = ((v ^ 5) + (v & 7)) & 1023; }} }}
             const K = ({class}); let s = 0;
             for (let i = 0; i < 60000; i++) s = (s + Reflect.construct(K, [i]).v) & 65535; print(s);"
        );
        let names = samples_of(&src);
        let base = names.iter().filter(|n| n.contains("\"Base\"")).count();
        assert!(base > 1, "{class}: {names:?}");
    }
}

/// The log of `src`, and the records of the call sites that call its first function, in T0 (`None`) or in
/// T1 code of the form that `dispatch` runs.
fn records(dispatch: Dispatch, flags: Option<TierFlags>, src: &str) -> (String, Vec<String>) {
    static PERMIT: OnceLock<()> = OnceLock::new();
    PERMIT.get_or_init(|| {
        let _ = set_permit(Permit::BUILD);
    });
    let exec = match flags {
        Some(f) => exec_options_for(Preset::JIT, f, dispatch).expect("the options of T1"),
        None => ExecOptions::jit(),
    };
    let config = IsolateConfig {
        dispatch,
        builtins: Some(&ep9_builtins::TABLE),
        // As the forced tier: each function has its vector at the first call.
        feedback_threshold: 0,
        ..IsolateConfig::default()
    };
    LOG.with(|log| log.borrow_mut().clear());
    let unit = ep9_frontend::compile_script(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    let hash = unit.content_hash();
    let exec = exec.feedback(Feedback::FULL);
    let mut iso = Isolate::new_with(config, exec).expect("an isolate");
    iso.register_host_function("print", 1, print);
    let r = iso.with_cx_checkpoint(|cx| cx.run_script(unit, "t.js").map(|_| ()));
    assert!(r.is_ok(), "{:?}", r.map_err(|e| e.message));
    let facts = ep9_vm::abi::export_facts(&iso, &hash).expect("the unit is loaded");
    let calls = facts
        .records()
        .map(|(k, v)| format!("{k:?} {v:?}"))
        .filter(|r| r.contains(" Call(") && r.contains("function: 1 }"));
    (
        LOG.with(|log| core::mem::take(&mut *log.borrow_mut())),
        calls.collect(),
    )
}

#[test]
fn default_constructors_cost_the_same_in_each_form() {
    // (`id` is function 1. A construct that takes other units moves the calls of `id` in the period.)
    const CLASSES: &str = "function id(o) { return o; }
        class A { constructor(x) { this.x = x; } } class B extends A {} class C extends B {}
        class D extends A { constructor(x) { super(x); this.d = 1; } } class E extends D {}
        function F(x) { this.x = x; } class G extends F {}
        class Y extends A { y = 1; } class Z extends Y {} class Z2 extends C { z = 2; }
        let L20 = C; for (let i = 0; i < 18; i++) L20 = class L extends L20 {};
        const b = C.bind(null, 7);";
    // (No collection comes near: a poll shortly before one gives fewer units, and T1 allocates a little more.)
    let units = "let s = 0;
        for (let i = 0; i < 4000; i++) {
            s += id(new C(i)).x; s += id(new E(i)).d; s += id(new G(i)).x; s += id(new Z(i)).y; s += id(new Z2(i)).z;
            s += id(new C(...[i])).x; s += id(Reflect.construct(E, [i])).x; s += id(Reflect.construct(B, [i], C)).x;
            s += id(new b()).x; s += id(new L20(i)).x;
        }
        print(s);";
    // (Form N makes such a construct from Rust, where the default constructor runs its bytecode.)
    let inside = "let s = 0; function c(i) { return Reflect.construct(C, [i]); } function a(i) { return Reflect.construct(A, [i]); }
        for (let i = 0; i < 6000; i++) { s += id(c(i)).x; s += id(a(i)).x; id(1); id(2); id(3); } print(s);";
    // (A full stack comes at another depth in form N, whose constructs have no stub frame: no count here.)
    let errors = "class T { constructor(x) { if (x > 3) throw new Error('T' + x); this.s = new Error('here').stack; } } class T1 extends T {} class T2 extends T1 {}
        class R extends A { constructor(x) { super(x); return x; } } class R1 extends R {} class R2 extends R1 {}
        class U extends A { constructor() {} } class U1 extends U {}
        let T20 = T2; for (let i = 0; i < 18; i++) T20 = i === 9 ? class K extends T20 { k = 1; } : class L extends T20 {};
        class TS extends T20 { constructor(x) { super(x); } } class RS extends R2 { constructor(x) { super(x); } }
        const t2 = T2.bind();
        const all = [(i) => new T2(i), (i) => new T2(...[i]), (i) => Reflect.construct(T2, [i]), (i) => new t2(i), (i) => new R2(i ? 1 : undefined), (i) => new R1(...[{ r: 1 }]), (i) => new U1(i), (i) => new T20(i), (i) => new TS(i), (i) => Reflect.construct(T20, [i], T2), (i) => new RS(i ? 1 : undefined)];
        for (let i = 0; i < 6; i++) for (const f of all) try { const o = f(i); print(Object.getPrototypeOf(o).constructor.name, o.s ?? o.x ?? o.r); } catch (e) { print(e.stack); }
        function deep(n) { class X extends (class { constructor() { this.n = n ? deep(n - 1).n + 1 : 0; } }) {} return new X(); }
        print(deep(50).n);
        class W1 { constructor() { this.w = new W3(); } } class W2 extends W1 {} class W3 extends W2 {}
        try { new W3(); } catch (e) { print(e.name); } print(id(new C(4)).x);";
    guarded(move || {
        use Dispatch::{Match, Sibling};
        for (part, counted) in [
            (units, &[Match, Sibling][..]),
            (inside, &[Sibling]),
            (errors, &[]),
        ] {
            let src = format!("{CLASSES}{part}");
            let (want, calls) = records(Match, None, &src);
            let whole = want.contains("at T2 (") && want.contains("RangeError");
            let sites = calls.len();
            let made = if part == errors {
                whole
            } else {
                sites >= if part == units { 10 } else { 5 }
            };
            assert!(made, "{want} {calls:?}");
            for dispatch in [Match, Sibling] {
                if dispatch == Sibling && (cfg!(windows) || cfg!(debug_assertions)) {
                    // No form T there; and a sibling call of a debug build can be a real call.
                    continue;
                }
                let (got, t1_calls) = records(dispatch, Some(FORCE), &src);
                for (g, w) in got.lines().zip(want.lines()) {
                    assert_eq!(g, w, "{dispatch:?}");
                }
                assert_eq!(got.len(), want.len(), "{dispatch:?}");
                if counted.contains(&dispatch) {
                    assert_eq!(t1_calls, calls, "{dispatch:?}");
                }
            }
        }
    });
}

/// `go` with the last budget unit at each of its places: the first sample names the function that takes
/// the unit. (A construct that samples before its last test gives a sample of a function that does not start.)
#[test]
fn the_last_unit_samples_the_function_that_starts() {
    if ep9_vm::tier::STRESS {
        return; // Another period.
    }
    const CLASSES: &str = "class Base { constructor(v) { this.v = v; } } class E extends Base {}
        class F extends E { constructor(v) { super(v); } } class W extends E { w = 1; } class X extends W {}
        const P = new Proxy(F, {}), B = F.bind(null);";
    guarded(|| {
        for (made, starts) in [
            ("new E(v)", &["go", "Base"][..]),
            ("new E(...[v, 1])", &["go", "Base"]),
            ("new E(...[v, 1.5])", &["go", "E", "Base"]),
            ("new F(v)", &["go", "F", "Base"]),
            ("new X(v)", &["go", "W", "Base"]),
            ("new P(v)", &["go", "F", "E", "Base"]),
            ("Reflect.construct(E, [v])", &["go", "Base"]),
            ("Reflect.construct(F, [v], B)", &["go", "F", "E", "Base"]),
        ] {
            let mut got: Vec<&str> = Vec::new();
            // The period is 10,000 units: with more passes of the loop the last one comes earlier in `go`.
            for passes in 9_960..=10_000 {
                let src = format!(
                    "{CLASSES} function go(v) {{ return {made}; }} for (let i = 0; i < 3; i++) go(1);
                     for (let i = 0; i < {passes}; i++); go(1);"
                );
                let names = samples_of(&src);
                let named = |n: &String| {
                    let quoted = |s: &&&str| n.contains(&format!("\"{s}\""));
                    starts.iter().find(quoted).copied()
                };
                got.extend(names.first().and_then(named));
            }
            got.reverse();
            assert_eq!(got, starts, "{made}");
        }
    });
}
