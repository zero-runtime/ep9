//! Private names, getters, setters and class field initializers in T1 text: what the programs of the
//! e2e corpus cannot show, because it needs a host function, a wrong offset or a second thread. The
//! corpus has each way out of these accesses: `classes/private-ways.js`, `classes/field-ways.js`,
//! `objects/accessor-ways.js` and `objects/megamorphic-ways.js` in `ep9_cli/tests/e2e`, which
//! `t1_shared.rs` of ep9_cli runs in T1 code.
//!
//! | Test | It shows |
//! |---|---|
//! | `the_routine_answers_a_private_name` | with a wrong field offset the loads of a private name give the next field: the text answers them, also for 2 evaluations of 1 class, and for 600 cases that push each other out of their first entry |
//! | `the_frame_of_an_accessor_is_no_native_call` | the native stack pointer in a getter, a setter and an initializer is that of their caller in T1 code |
//! | `each_budget_unit_ends_in_an_accessor` | a loop of a getter and a setter that is long enough for each unit of the budget to be the last one of some access |
//! | `accessors_under_gc_stress` | a GC before each allocation of a getter, a setter that changes its parameter, and an initializer |
//! | `an_accessor_of_another_realm` | its globals are those of its realm |
//! | `a_full_stack_in_an_accessor` | a RangeError in the caller, and the program goes on |
//! | `termination_in_an_accessor` | a terminate request stops a loop in a getter and a loop of getters |
//! | `the_stack_trace_of_an_accessor` | the names and the places are those of T0 |
//!
//! Every test body runs on a worker thread with a time guard of 120 s. Windows makes form N.
#![cfg(all(
    feature = "jit",
    any(unix, windows),
    any(target_arch = "aarch64", target_arch = "x86_64")
))]

#[allow(dead_code)]
#[path = "common/t1.rs"]
mod t1;

use std::cell::RefCell;

use ep9_baseline::Control;
use ep9_vm::{Args, Cx, Dispatch, Feedback, Isolate, JsResult, Local};
use t1::{Plan, isolate_of, isolate_with, plan, seen, t0_isolate};

fn guarded<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    use std::sync::mpsc::RecvTimeoutError;
    let (tx, rx) = std::sync::mpsc::channel();
    let h = std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(move || {
            let _ = tx.send(f());
        })
        .unwrap();
    match rx.recv_timeout(std::time::Duration::from_secs(120)) {
        Ok(v) => v,
        Err(RecvTimeoutError::Timeout) => panic!("time guard: no result after 120 s"),
        Err(RecvTimeoutError::Disconnected) => match h.join() {
            Err(p) => std::panic::resume_unwind(p),
            Ok(()) => unreachable!("the worker sends before it ends"),
        },
    }
}

thread_local! {
    /// The native stack addresses that `sp` saw.
    static STACK: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

/// `sp(x)`: notes the address of a local of this function; x.
#[inline(never)]
fn sp<'s>(_: &mut Cx<'s>, _: Local<'s>, args: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    let here = 0u64;
    let at = std::hint::black_box(&raw const here).addr();
    STACK.with(|s| s.borrow_mut().push(at));
    Ok(args.get(0))
}

/// `other()`: an object with accessors of another realm, whose global `name` is not the one here.
fn other<'s>(cx: &mut Cx<'s>, _: Local<'s>, _: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    let global = cx.create_realm()?;
    let src = "var name = 'there', set = '';
        ({ k: 1, get g() { return name + this.k; }, set s(v) { set += v; }, get all() { return set; } })";
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    cx.with_realm(global, |cx| cx.run_script(unit, "other.js"))
}

/// The completion text of `src` in `iso`, or the message of the uncaught exception.
fn text(iso: &mut Isolate, src: &str) -> Result<String, String> {
    iso.register_host_function("sp", 1, sp);
    iso.register_host_function("other", 0, other);
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    iso.with_cx(|cx| {
        let v = cx.run_script(unit, "t.js")?;
        Ok(cx.display(v))
    })
    .map_err(|e: ep9_vm::Exception| e.message)
}

/// The control forms, each under a dispatch that runs its code.
const ARMS: [(Control, Dispatch); 2] = [
    (Control::Nested, Dispatch::Match),
    (Control::Threaded, Dispatch::Sibling),
];

fn arm(control: Control) -> Plan {
    Plan {
        control,
        count: false,
        ..Plan::default()
    }
}

/// The result of `src` with T1 code of `p` for every function.
fn t1(
    src: &str,
    dispatch: Dispatch,
    feedback: Feedback,
    stress: bool,
    p: Plan,
) -> Result<String, String> {
    plan(Some(p));
    let r = text(&mut isolate_of(dispatch, feedback, stress), src);
    let offers = seen();
    plan(None);
    assert!(
        !offers.is_empty() && offers.iter().all(|s| s.result.is_ok()),
        "{offers:?}"
    );
    r
}

/// `src` completes in T0, and T1 code gives the same text: both control forms, with and without type
/// feedback, with the blocks of the first sites and with the shared routines only. With `stress`
/// also with a GC before each allocation. Gives the text.
fn same(src: &str, stress: bool) -> String {
    plan(None);
    let want = text(&mut t0_isolate(), src);
    assert!(want.is_ok(), "{want:?}");
    for (control, dispatch) in ARMS {
        for feedback in [Feedback::FULL, Feedback::ICS_ONLY] {
            for own_sites in [None, Some(0)] {
                let p = Plan {
                    own_sites,
                    ..arm(control)
                };
                let got = t1(src, dispatch, feedback, false, p);
                assert_eq!(got, want, "{control:?} {feedback:?} {own_sites:?}");
            }
        }
        if stress {
            let got = t1(src, dispatch, Feedback::FULL, true, arm(control));
            assert_eq!(got, want, "{control:?} under GC stress");
        }
    }
    want.expect("checked above")
}

/// The id of the function `name` in the unit of `src`.
fn id_of(src: &str, name: &str) -> u32 {
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    let want = ep9_bytecode::UnitString::new(name);
    let i = unit
        .functions
        .iter()
        .position(|f| f.name.is_some_and(|sid| *unit.string(sid) == want));
    i.unwrap_or_else(|| panic!("no function {name}")) as u32
}

/// The text of `src` with T1 code for the function `reads` only, whose hits give the field after the
/// right one.
fn next_field(src: &str, reads: &str, control: Control, dispatch: Dispatch) -> String {
    let p = Plan {
        only: Some(id_of(src, reads)),
        ic_bias: 8,
        ..arm(control)
    };
    let r = t1(src, dispatch, Feedback::FULL, false, p);
    r.expect("the script completes")
}

#[test]
fn the_routine_answers_a_private_name() {
    guarded(|| {
        let rows = [
            // 1 name: the first run records the site and fills the entry.
            (
                "class A { #a = 1; #b = 2; static reads(o) { return o.#a; } }
                 const a = new A; const r = []; for (let i = 0; i < 5; i++) r.push(A.reads(a)); r.join();",
                "1,1,1,1,1",
                "1,2,2,2,2",
            ),
            // 2 evaluations: 1 function text, 2 names.
            (
                "function mk(x) { return class { #a = x; #b = x + 1; static reads(o) { return o.#a; } }; }
                 const A = mk(10), B = mk(20), a = new A, b = new B; const r = [];
                 for (let i = 0; i < 4; i++) r.push(A.reads(a), B.reads(b)); r.join();",
                "10,20,10,20,10,20,10,20",
                "10,20,11,21,11,21,11,21",
            ),
        ];
        for (src, real, biased) in rows {
            plan(None);
            assert_eq!(text(&mut t0_isolate(), src), Ok(real.to_owned()));
            for (control, dispatch) in ARMS {
                assert_eq!(next_field(src, "reads", control, dispatch), biased);
            }
        }
        // NAMES names on SHAPES shapes, in turn, for 2,048 first entries. Two cases with the same first
        // entry push each other out of it for ever, so only the second entry answers the older one.
        // The result: the loads of the last turn that the text did not answer. All fields are out of
        // line, so each one has a next one. (A shape has at most 64 children: 2 names tell the
        // objects apart.)
        const NAMES: usize = 6;
        const SHAPES: usize = 200;
        let list = |f: &dyn Fn(usize) -> String| (0..NAMES).map(f).collect::<String>();
        let src = format!(
            "class R {{ constructor(o) {{ return o; }} }}
             class M extends R {{
                 {} #end = -1;
                 static reads(o) {{ let n = 0; {} return n; }}
             }}
             const all = [];
             for (let i = 0; i < {SHAPES}; i++) {{
                 const o = {{}}; for (let k = 0; k < 24; k++) o['p' + k] = k;
                 o['k' + (i >> 3)] = 1; o['l' + (i & 7)] = 1; new M(o); all.push(o);
             }}
             let right; for (let k = 0; k < 6; k++) {{ right = 0; for (const o of all) right += M.reads(o); }} '' + right;",
            list(&|i| format!("#f{i} = {i};")),
            list(&|i| format!("if (o.#f{i} === {i}) n++; ")),
        );
        let loads = NAMES * SHAPES;
        plan(None);
        assert_eq!(text(&mut t0_isolate(), &src), Ok(loads.to_string()));
        for (control, dispatch) in ARMS {
            let missed: usize = next_field(&src, "reads", control, dispatch)
                .parse()
                .expect("a number");
            println!("{control:?}: {missed} of {loads} loads took the step");
            assert!(missed < loads / 20, "{control:?}: {missed}");
        }
    });
}

#[test]
fn the_frame_of_an_accessor_is_no_native_call() {
    // Windows has form N only, and in a plain debug build the T0 handlers are native calls too.
    if cfg!(windows) || cfg!(debug_assertions) {
        return;
    }
    guarded(|| {
        // `sp` runs in the function itself, in a getter, in a getter of a getter, in a setter and in a
        // field initializer. The first rounds make the vectors and the cases.
        let src = "class F { x = sp(this.k); constructor() { this.y = 1; } }
            const o = { k: 1, get a() { return sp(this.k); }, get b() { return this.a + 1; }, set c(v) { this.k = sp(v); } };
            function round(i) { 'use strict'; sp(0); o.a; o.b; o.c = i; new F; return i; }
            function rounds(n) { for (let i = 0; i < n; i++) round(i); }
            rounds(40); 'ok';";
        plan(Some(arm(Control::Threaded)));
        STACK.with(|s| s.borrow_mut().clear());
        assert_eq!(
            text(&mut isolate_with(Dispatch::Sibling), src).as_deref(),
            Ok("ok")
        );
        plan(None);
        let seen = STACK.with(|s| s.take());
        assert_eq!(seen.len(), 40 * 5);
        for (i, round) in seen.chunks(5).enumerate().skip(10) {
            assert!(
                round.iter().all(|at| *at == round[0]),
                "round {i}: {round:x?}"
            );
        }
    });
}

#[test]
fn each_budget_unit_ends_in_an_accessor() {
    guarded(|| {
        let src = "class L { constructor() { this.n = 0; } get up() { return this.n + 1; } set to(v) { this.n = v; } }
            function run(l, n) { 'use strict'; for (let i = 0; i < n; i++) l.to = l.up; return l.n; }
            class I { a = 1; }
            function make(n) { let s = 0; for (let i = 0; i < n; i++) s += new I().a; return s; }
            // (after a first short call each function has T1 code)
            run(new L, 2); make(2);
            const l = new L; let s = 0; for (let k = 1; k < 8; k++) { run(l, 7000 + k); s += make(3000 + k); }
            l.n + ' ' + s;";
        assert_eq!(same(src, false), "49028 21028");
    });
}

#[test]
fn accessors_under_gc_stress() {
    guarded(|| {
        let src = "class G {
                f = { x: [1] }; #p = [this.f];
                constructor(i) { this.i = { i }; }
                get g() { return { v: this.i, p: this.#p }; }
                // The value of the store is not the parameter of the setter.
                set s(v) { v = [v]; this.i = { v: v.length }; }
            }
            class H extends G { h = { g: this.g }; }
            function run(o, i) { 'use strict'; const r = (o.s = { i, t: 'x' + i }); return r.t + r.i + o.g.v.v + o.g.p[0].x[0]; }
            const o = new G(1), r = [];
            for (let i = 0; i < 12; i++) r.push(run(o, i), new H(i).h.g.v.i);
            r.join();";
        let want: Vec<String> = (0..12).map(|i| format!("x{i}{i}11,{i}")).collect();
        assert_eq!(same(src, true), want.join(","));
    });
}

#[test]
fn an_accessor_of_another_realm() {
    guarded(|| {
        let r = same(
            "var name = 'here';
             const o = other(), mine = { k: 2, get g() { return name + this.k; } };
             const get = o => { 'use strict'; return o.g; }, put = (o, v) => { 'use strict'; return o.s = v; };
             let r = '';
             for (let i = 0; i < 12; i++) r = get(o) + ',' + get(mine) + ',' + put(o, i);
             r + ',' + o.all;",
            false,
        );
        assert_eq!(r, "there1,here2,11,01234567891011");
    });
}

#[test]
fn a_full_stack_in_an_accessor() {
    guarded(|| {
        // The first rounds end: an access that throws leaves no record, and so no frame that the text
        // pushes.
        let src = "let deep = 0;
            class N {
                constructor(d) { this.d = d; }
                get down() { deep++; return this.d > 0 ? new N(this.d - 1).down + 1 : 0; }
                set down(v) { deep++; if (v > 0) new N(0).down = v - 1; }
            }
            class I { v = deep++ < I.most ? new I : 0; }
            const get = d => { 'use strict'; return new N(d).down; };
            const set = d => { 'use strict'; new N(0).down = d; return d; };
            const make = d => { I.most = d; new I; return d; };
            const run = (f, d) => { deep = 0; try { return f(d) === d && deep > d; } catch (e) { return e.name + (deep > 100); } };
            for (let i = 0; i < 30; i++) for (const f of [get, set, make]) if (!run(f, 20)) throw 'warm';
            const r = [];
            for (let i = 0; i < 3; i++) r.push(run(get, 1e9), run(set, 1e9), run(make, 1e9), run(get, 20));
            r.join();";
        let one = "RangeErrortrue,RangeErrortrue,RangeErrortrue,true";
        assert_eq!(same(src, false), [one; 3].join(","));
    });
}

/// Runs `src` with T1 code, and another thread ends it after 200 ms.
fn stopped(src: &'static str, control: Control, dispatch: Dispatch) {
    guarded(move || {
        plan(Some(arm(control)));
        let mut iso = isolate_with(dispatch);
        let handle = iso.terminate_handle();
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            handle.terminate();
        });
        let sloppy = ep9_frontend::Strictness::Sloppy;
        let unit =
            ep9_frontend::compile_script_with_completion(src, sloppy).expect("the script compiles");
        let r = iso.with_cx(|cx| cx.run_script(unit, "t.js").map(|_| ()));
        plan(None);
        stopper.join().expect("the stopper");
        assert!(r.expect_err("terminated").terminated, "{src}");
    });
}

#[test]
fn termination_in_an_accessor() {
    // The function that does not end has T1 code: its first calls end.
    for src in [
        "const o = { n: 3, get x() { if (this.n-- > 0) return 0; for (;;); } }; function f(o) { return o.x; }
         for (let i = 0; i < 4; i++) f(o);",
        "const o = { v: 1, get x() { return this.v + 1; }, set y(v) { this.v = v & 7; } };
         function f(o, n) { for (let i = 0; i < n; i++) o.y = o.x; }
         f(o, 2); f(o, 2); f(o, Infinity);",
        "class H { constructor(n) { this.n = n; } get h() { return this.n > 0 ? new H(this.n - 1).h + new H(this.n - 1).h : 0; } }
         new H(2).h; new H(60).h;",
    ] {
        for (control, dispatch) in ARMS {
            stopped(src, control, dispatch);
        }
    }
    // T0 runs the loop: its first call does not end.
    let tail_calls = t1::sibling_is_a_tail_call();
    for src in [
        "const o = { get x() { for (;;); } }; function f(o) { return o.x; } f(o);",
        "const o = { v: 1, get x() { return this.v + 1; }, set y(v) { this.v = v & 7; } };
         function f(o) { for (;;) o.y = o.x; } f(o);",
        // 2^60 getters and no loop.
        "class H { constructor(n) { this.n = n; } get h() { return this.n > 0 ? new H(this.n - 1).h + new H(this.n - 1).h : 0; } }
         new H(60).h;",
    ] {
        for (control, dispatch) in ARMS {
            if dispatch == Dispatch::Sibling && !tail_calls {
                println!("no tail calls in this build, T1 code only with {control:?}: {src}");
                continue;
            }
            stopped(src, control, dispatch);
        }
    }
}

#[test]
fn the_stack_trace_of_an_accessor() {
    guarded(|| {
        let r = same(
            "class S {
                x = new Error('field').stack;
                get g() { return new Error('get').stack; }
                set s(v) { this.t = new Error('set').stack; }
             }
             function reads(o) { 'use strict'; return o.g; }
             function writes(o) { 'use strict'; o.s = 1; return o.t; }
             function makes() { 'use strict'; return new S().x; }
             let last;
             for (let i = 0; i < 12; i++) { const o = new S; last = [reads(o), writes(o), makes()].join(' ## '); }
             last;",
            false,
        );
        for name in ["reads", "writes", "makes"] {
            assert!(r.contains(name), "{r}");
        }
    });
}

// ---- the accesses above at megamorphic sites (NAMES-ABOVE through entry 24) ----

/// `many(proto, n)`: n objects of n shapes above `proto`; `warm(f)`: 12 other shapes at the sites of `f`.
const MANY: &str = "
    function many(p, n) { const r = []; for (let i = 0; i < n; i++) { const o = Object.create(p); o['m' + i] = i; o.w = i; r.push(o); } return r; }
    const others = []; for (let i = 0; i < 12; i++) { const o = {}; o['w' + i] = 1; others.push(o); }
    function warm(...fs) { for (const f of fs) for (let r = 0; r < 4; r++) for (const o of others) f(o, 0); }
";

/// An isolate with the builtins of the engine; `stress`: a collection at each that many allocations.
fn full(hooks: bool, dispatch: Dispatch, feedback: Feedback, stress: u32) -> Isolate {
    let mut exec = ep9_vm::ExecOptions::jit().feedback(feedback);
    if hooks {
        exec = exec.tier_hooks(&t1::HOOKS, ep9_vm::tier::TierStart::FirstEntry);
    }
    let mut config = ep9_vm::IsolateConfig {
        dispatch,
        builtins: Some(&ep9_builtins::TABLE),
        ..ep9_vm::IsolateConfig::default()
    };
    config.heap.gc_stress = stress;
    config.heap.verify_after_gc = stress > 0;
    Isolate::new_with(config, exec).expect("an isolate")
}

/// `same` of this file with the builtins of the engine.
fn mega_at(src: &str, stress: u32) -> String {
    let src = format!("{MANY}{src}");
    plan(None);
    let want = text(
        &mut full(false, Dispatch::Sibling, Feedback::FULL, stress),
        &src,
    );
    assert!(want.is_ok(), "{want:?}");
    for (control, dispatch) in ARMS {
        for feedback in [Feedback::FULL, Feedback::ICS_ONLY] {
            if stress > 0 && feedback == Feedback::ICS_ONLY {
                continue;
            }
            for own_sites in [None, Some(0)] {
                plan(Some(Plan {
                    own_sites,
                    ..arm(control)
                }));
                let got = text(&mut full(true, dispatch, feedback, stress), &src);
                let offers = seen();
                plan(None);
                assert!(offers.len() > 3, "{offers:?}");
                assert_eq!(got, want, "{control:?} {own_sites:?}");
            }
        }
    }
    want.unwrap()
}
fn stopped_full(src: &'static str, control: Control, dispatch: Dispatch) {
    guarded(move || {
        plan(Some(arm(control)));
        let mut iso = full(true, dispatch, Feedback::FULL, 0);
        let handle = iso.terminate_handle();
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            handle.terminate();
        });
        let unit =
            ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
                .expect("the script compiles");
        let r = iso.with_cx(|cx| cx.run_script(unit, "t.js").map(|_| ()));
        plan(None);
        stopper.join().expect("the stopper");
        assert!(r.expect_err("terminated").terminated, "{src}");
    });
}
fn mega(src: &str, stress: bool) -> String {
    mega_at(src, if stress { 211 } else { 0 })
}

#[test]
fn mega_getters_that_throw() {
    guarded(|| {
        let r = mega(
            "let n = 0; const p = { get x() { if (++n % 3 === 0) throw new RangeError('n' + n); return n; }, get y() { return this.x + 1; } };
             function plain(o) { return o.x; }
             function star(o) { 'use strict'; const v = o.y; const u = o.w; return v + ':' + u; }
             function here(o) { let r = 'none'; try { r = o.x; } catch (e) { r = e.message; } finally { r += 'f'; } return r; }
             function inner(o) { try { try { return o.y; } finally { n += 100; } } catch (e) { return 'i' + e.message; } }
             warm(plain, star, here, inner);
             const os = many(p, 14), out = [];
             for (let k = 0; k < 6; k++) for (const o of os) for (const f of [plain, star, here, inner]) { try { out.push(f(o)); } catch (e) { out.push(e.message); } }
             out.join();",
            false,
        );
        assert!(r.contains(",in4908,"), "{r}");
    });
}

#[test]
fn mega_getters_that_change_the_chain() {
    guarded(|| {
        for change in [
            "delete p.x",
            "Object.defineProperty(p, 'x', { get() { return 'new' + this.w; }, configurable: true })",
            "Object.defineProperty(p, 'x', { value: 'data', configurable: true, writable: true })",
            "Object.defineProperty(p, 'x', { set(v) {}, get: undefined, configurable: true })",
            "Object.setPrototypeOf(this, { get x() { return 'other'; } })",
            "Object.setPrototypeOf(p, { x: 'up' }), delete p.x",
            "Object.setPrototypeOf(mid, null)",
            "mid.x = 'middle'",
            "Object.defineProperty(mid, 'x', { value: 'middle', configurable: true })",
            "Object.defineProperty(this, 'x', { value: 'own', configurable: true })",
            "this.extra = 1, delete this.w",
            "delete this.extra0",
            "Object.freeze(p)",
            "p.q1 = 1, p.q2 = 2, delete p.q1",
            "for (let i = 0; i < 80; i++) p['z' + i] = i",
            "load(all[0]), load(all[5])",
            "loop(all)",
        ] {
            let src = format!(
                "let calls = 0, all = []; const p = {{ get x() {{ if (++calls === 40 || calls === 90) {{ {change}; }} return 'g' + this.w; }} }};
                 const mid = Object.create(p); mid.m = 1;
                 function load(o) {{ 'use strict'; return o.x; }}
                 function star(o) {{ const v = o.x; return v + typeof o.w; }}
                 function loop(os) {{ let r = ''; for (let i = 0; i < os.length; i++) r += os[i].x + ' '; return r; }}
                 warm(load, star); loop(others);
                 all = many(mid, 10); const out = [];
                 for (let k = 0; k < 6; k++) {{ out.push(loop(all)); for (const o of all) out.push(load(o), star(o)); }}
                 out.join();"
            );
            let r = mega(&src, true);
            assert!(r.contains("g3"), "{change}: {r}");
        }
    });
}

#[test]
fn mega_kinds_of_getters_and_receivers() {
    guarded(|| {
        let r = mega(
            "const G = [Object.getOwnPropertyDescriptor(Map.prototype, 'size').get, Object.getOwnPropertyDescriptor(RegExp.prototype, 'global').get,
                function () { return 'b' + this.w; }.bind({ w: 7 }), Math.floor.bind(null, 7.5), new Proxy(function () { return 'px' + this.w; }, {}),
                class Q {}, () => 'arrow', function* () { yield 1; }, async function () { return 1; }, undefined,
                function () { return this.w; }, function () { 'use strict'; return typeof this; }];
             const show = v => typeof v === 'object' ? 'object' : typeof v === 'function' ? 'function' : String(v);
             const out = [];
             for (const g of G) {
                 const f = function (o) { const v = o.x; return v; }, f2 = function (o) { 'use strict'; return o.x; };
                 const p = Object.defineProperty({}, 'x', { get: g, configurable: true });
                 warm(f, f2);
                 const all = many(p, 7).concat([new Map([[1, 1]]), /a/g, [1], function () {}, new String('s'), new Proxy(Object.create(p), {}), new Uint8Array(2)].map(o => Object.setPrototypeOf(o, p)));
                 Object.defineProperty(Number.prototype, 'x', { get: g, configurable: true }); Object.defineProperty(String.prototype, 'x', { get: g, configurable: true });
                 Object.defineProperty(Symbol.prototype, 'x', { get: g, configurable: true });
                 all.push(1, 1.5, 's', '', Symbol.iterator, null, undefined, true);
                 for (let k = 0; k < 4; k++) for (const o of all) for (const h of [f, f2]) { let r; try { r = show(h(o)); } catch (e) { r = e.name; } out.push(r); }
                 delete Number.prototype.x; delete String.prototype.x; delete Symbol.prototype.x;
             }
             out.join();",
            false,
        );
        assert!(
            r.contains("TypeError") && r.contains("b7") && r.contains("arrow"),
            "{r}"
        );
    });
}

#[test]
fn mega_shapes_that_die_at_a_megamorphic_site() {
    guarded(|| {
        // Each round has new prototypes and new shapes; those of the round before are garbage.
        let r = mega(
            "function load(o) { 'use strict'; return o.x; } function name(o, k) { return o[k]; } function gone(o) { return o.x; }
             const S = Symbol('s'); warm(load, o => name(o, S), gone);
             let bad = 0;
             for (let round = 0; round < 12; round++) {
                 const p = { get x() { return round; }, [S]: 's' + round }, os = many(p, 6);
                 const t = Object.create({ x: 't' + round, [S]: 'u' + round }); for (let i = 0; i < 4; i++) t['f' + i] = i; delete t.f1;
                 for (let k = 0; k < 4; k++) { for (const o of os) { if (load(o) !== round) bad++; if (name(o, S) !== 's' + round) bad++; } if (gone(t) !== 't' + round || name(t, S) !== 'u' + round) bad++; }
             }
             'bad ' + bad;",
            true,
        );
        assert_eq!(r, "bad 0");
    });
}

#[test]
fn mega_another_realm_and_a_full_stack() {
    guarded(|| {
        let r = mega(
            "var name = 'here'; const get = o => { 'use strict'; return o.g; };
             warm(get); const q = other(), a = many(q, 9), b = many({ get g() { return name + this.w; } }, 9); const out = [];
             for (let k = 0; k < 5; k++) for (let i = 0; i < 9; i++) out.push(get(a[i]), get(b[i]));
             out.join();",
            false,
        );
        assert!(r.contains("there1,here0") && r.contains("here8"), "{r}");
        let r = mega(
            "let deep = 0; const p = { get down() { deep++; return this.d > 0 ? make(this.d - 1).down + 1 : 0; } };
             const shapes = many(p, 9).map(o => o.w); let turn = 0;
             function make(d) { const o = Object.create(p); o['m' + (turn = (turn + 1) % 9)] = 1; o.w = 1; o.d = d; return o; }
             const get = o => { 'use strict'; const v = o.down; return v; };
             const run = d => { deep = 0; try { return get(make(d)) === d && deep > d; } catch (e) { return e.name + (deep > 100); } };
             warm(get); for (let i = 0; i < 40; i++) if (run(20) !== true) throw 'warm';
             [run(1e9), run(20), run(1e9), run(30)].join();",
            false,
        );
        assert_eq!(r, "RangeErrortrue,true,RangeErrortrue,true");
    });
}

#[test]
fn mega_budget_units_and_termination() {
    guarded(|| {
        let r = mega(
            "class A { get up() { return this.n + 1; } get deep() { let s = 0; for (let i = 0; i < 3; i++) s += this.up; return s; } }
             const os = many(A.prototype, 9); os.forEach(o => { o.n = 1; });
             function run(n) { 'use strict'; let s = 0; for (let i = 0; i < n; i++) { const o = os[i % 9]; s += o.up; s += o.deep; } return s; }
             run(100); let t = 0; for (let k = 1; k < 9; k++) t += run(6000 + k); t;",
            false,
        );
        assert_eq!(r, ((6000 * 8 + 36) * 8).to_string());
    });
    for src in [
        "const os = []; const p = { get x() { if (this.n-- > 0) return 0; for (;;); } }; for (let i = 0; i < 9; i++) { const o = Object.create(p); o['k' + i] = 1; o.n = 9; os.push(o); }
         function f(o) { return o.x; } for (let r = 0; r < 4; r++) for (const o of os) f(o); for (const o of os) for (;;) f(o);",
        "const os = []; class A { get x() { return 1; } } for (let i = 0; i < 9; i++) { const o = new A; o['k' + i] = 1; os.push(o); }
         function f(n) { let s = 0; for (let i = 0; i < n; i++) s += os[i % 9].x; return s; } f(20); f(200); f(Infinity);",
    ] {
        for (control, dispatch) in ARMS {
            stopped_full(src, control, dispatch);
        }
    }
}

#[test]
fn mega_the_stack_trace_and_the_native_stack() {
    guarded(|| {
        let r = mega(
            "const p = { get g() { return new Error('get').stack; } }, os = many(p, 9);
             function reads(o) { 'use strict'; const v = o.g; return v; } function outer(o) { return reads(o); }
             warm(reads); let last; for (let k = 0; k < 4; k++) for (const o of os) last = outer(o); last;",
            false,
        );
        assert!(r.contains("reads") && r.contains("outer"), "{r}");
        if cfg!(windows) || cfg!(debug_assertions) {
            return;
        }
        let src = format!(
            "{MANY} const p = {{ get a() {{ return sp(this.w); }}, get b() {{ return this.a + 1; }} }}, os = many(p, 10);
             function round(i) {{ 'use strict'; const o = os[i % 10]; sp(0); o.a; o.b; return i; }}
             function rounds(n) {{ for (let i = 0; i < n; i++) round(i); }}
             rounds(80); 'ok';"
        );
        plan(Some(arm(Control::Threaded)));
        STACK.with(|s| s.borrow_mut().clear());
        assert_eq!(
            text(&mut full(true, Dispatch::Sibling, Feedback::FULL, 0), &src).as_deref(),
            Ok("ok")
        );
        plan(None);
        let seen = STACK.with(|s| s.take());
        assert_eq!(seen.len(), 80 * 3);
        // The base makes these calls from Rust: then the addresses differ.
        for (i, round) in seen.chunks(3).enumerate().skip(50) {
            assert!(
                round.iter().all(|at| *at == round[0]),
                "round {i}: {round:x?}"
            );
        }
    });
}
