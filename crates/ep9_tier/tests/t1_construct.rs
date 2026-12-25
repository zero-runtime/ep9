//! `new` and `super(...)` in T1 text: what the programs of the e2e corpus cannot show, because it needs
//! a host function, a second realm or a second thread. The corpus has each way out of a construct:
//! `classes/construct-ways.js` in `ep9_cli/tests/e2e`, which `t1_shared.rs` of ep9_cli runs in T1 code.
//!
//! | Test | It shows |
//! |---|---|
//! | `the_frames_of_a_construct_are_no_native_call` | the native stack pointer in a constructor and in a base constructor below `super(...)` is that of their caller in T1 code |
//! | `each_budget_unit_ends_in_a_construct` | loops of constructs that are long enough for each unit of the budget to be the last one of some construct |
//! | `constructs_under_gc_stress` | a GC before each allocation |
//! | `a_constructor_of_another_realm` | its globals, and the prototype of an object whose constructor has none, are those of its realm |
//! | `a_full_stack_in_a_constructor` | a RangeError in the caller, and the program goes on |
//! | `termination_in_a_constructor` | a terminate request stops a loop in a constructor and a loop of constructs |
//! | `the_stack_trace_of_a_constructor` | the names and the places are those of T0 |
//! | `the_frames_of_classes_with_fields` | a class with fields and a default constructor pushes its frames and those of its parents in 1 step, also at its first construct, from T1 code of both forms |
//! | `the_constructor_after_default_ones_is_sampled` | a construct that passes default constructors samples the constructor that runs, so it can get code; T0, no hook makes code here |
//! | `form_t_text_constructs_directly` | entry 25 makes nearly each `new` of a program: a class, fields, a derived class, a plain function, 1 in dictionary mode. A count of the VM: only in a build with `--features ep9_vm/tier-stats` |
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
use ep9_vm::tier::{HotReason, TierHooks, TierStart};
use ep9_vm::{Args, Cx, Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig, JsResult, Local};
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

/// `proto(o)`: the prototype of an object.
fn proto<'s>(cx: &mut Cx<'s>, _: Local<'s>, args: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    let o = cx.to_object(args.get(0))?;
    cx.get_prototype_of(o)
}

/// `other()`: constructors of another realm, whose global `name` is not the one here.
fn other<'s>(cx: &mut Cx<'s>, _: Local<'s>, _: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    let global = cx.create_realm()?;
    let src = "var name = 'there';
        ({ K: class { f = name; constructor(v) { this.v = name + v; } }, F: function (v) { this.v = name + v; },
           P: Object.prototype });";
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    cx.with_realm(global, |cx| cx.run_script(unit, "other.js"))
}

/// The completion text of `src` in `iso`, or the message of the uncaught exception.
fn text(iso: &mut Isolate, src: &str) -> Result<String, String> {
    iso.register_host_function("sp", 1, sp);
    iso.register_host_function("other", 0, other);
    iso.register_host_function("proto", 1, proto);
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

/// `src` completes in T0, and T1 code of each control form gives the same text. With `stress` also with
/// a GC before each allocation. Gives the text.
fn same(src: &str, stress: bool) -> String {
    plan(None);
    let want = text(&mut t0_isolate(), src);
    assert!(want.is_ok(), "{want:?}");
    for (control, dispatch) in ARMS {
        for stress in [false, stress] {
            plan(Some(arm(control)));
            let got = text(&mut isolate_of(dispatch, Feedback::FULL, stress), src);
            let offers = seen();
            plan(None);
            assert!(
                !offers.is_empty() && offers.iter().all(|s| s.result.is_ok()),
                "{offers:?}"
            );
            assert_eq!(got, want, "{control:?} stress {stress}");
        }
    }
    want.expect("checked above")
}

#[test]
fn the_frames_of_a_construct_are_no_native_call() {
    // Windows has form N only, and in a plain debug build the T0 handlers are native calls too.
    if cfg!(windows) || cfg!(debug_assertions) {
        return;
    }
    guarded(|| {
        let src = "class K { constructor(a) { this.a = sp(a); } }
            class D extends K { constructor(a) { super(a); sp(0); } }
            class E extends D {}
            class C { x = 1; constructor() { sp(this.x); } }
            function F(a) { this.a = sp(a); }
            function round(i) {
                'use strict'; sp(0); new K(i); new D(i); new E(i); new C; new F(i); sp(1); return i;
            }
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
        let calls = 9;
        assert_eq!(seen.len(), 40 * calls);
        for (i, round) in seen.chunks(calls).enumerate().skip(10) {
            assert!(
                round.iter().all(|at| *at == round[0]),
                "round {i}: {round:x?}"
            );
        }
    });
}

#[test]
fn each_budget_unit_ends_in_a_construct() {
    guarded(|| {
        let src = "class K { a = 1; #b = 2; constructor(v) { this.v = v; } get b() { return this.#b; } }
            class D extends K { constructor(v) { super(v); this.d = 1; } }
            function F(v) { this.v = v; }
            const list = [3];
            function classes(n) { let s = 0; for (let i = 0; i < n; i++) { const o = new K(i & 1); s += o.a + o.b + o.v; } return s; }
            function derived(n) { let s = 0; for (let i = 0; i < n; i++) { const o = new D(i & 1); s += o.a + o.d + o.v; } return s; }
            function plain(n) { let s = 0; for (let i = 0; i < n; i++) s += new F(i & 1).v; return s; }
            function spread(n) { let s = 0; for (let i = 0; i < n; i++) s += new F(...list).v; return s; }
            // (after a first short call each function has T1 code)
            classes(2); derived(2); plain(2); spread(2);
            let a = 0, b = 0, c = 0, d = 0;
            for (let k = 1; k < 8; k++) { const n = 3000 + k; a += classes(n); b += derived(n); c += plain(n); d += spread(n); }
            [a, b, c, d].join();";
        assert_eq!(same(src, false), "73596,52568,10512,63084");
    });
}

#[test]
fn constructs_under_gc_stress() {
    guarded(|| {
        let src = "class K { a = 1; s = 'k'; #p = 3; constructor(v) { this.v = { v }; this.w = [v]; } get p() { return this.#p; } }
            class D extends K { f = { g: this.v }; constructor(v) { super({ v }); this.d = [this.f]; } }
            function F(v) { const o = { v }; this.o = o; return v & 1 ? undefined : { o }; }
            const list = [7];
            const run = i => { 'use strict'; const k = new K(i), d = new D(i), f = new F(i), e = new D(...list);
                return [k.a + k.s + k.p + k.v.v + k.w[0], d.d[0].g.v.v + d.s, f.o.v, f instanceof F, e.v.v.v].join(''); };
            const r = []; for (let i = 0; i < 12; i++) r.push(run(i)); r.join();";
        let want: Vec<String> = (0..12)
            .map(|i| format!("1k3{i}{i}{i}k{i}{}7", i & 1 == 1))
            .collect();
        assert_eq!(same(src, true), want.join(","));
    });
}

#[test]
fn a_constructor_of_another_realm() {
    guarded(|| {
        let r = same(
            "var name = 'here';
             const o = other(); class K { f = name; constructor(v) { this.v = name + v; } } class D extends o.K { constructor(v) { super(v); this.d = name; } }
             function F(v) { this.v = name + v; }
             const text = o => o.v + (o.f || '') + (o.d || '');
             const run = i => { 'use strict'; return [text(new K(i)), text(new o.K(i)), text(new o.F(i)), text(new D(i)), text(new F(i))].join(' '); };
             let r; for (let i = 0; i < 12; i++) r = run(i);
             // The same at 1 site: it is megamorphic, so its record names no constructor.
             const any = (C, i) => { 'use strict'; return text(new C(i)); }, all = [K, F, o.K, o.F, D];
             for (let i = 0; i < 12; i++) { r = run(i); for (const C of all) r += ' ' + any(C, i); }
             // A new.target with no object as its `prototype`: the default of its realm.
             class G extends F {} o.F.prototype = 1; F.prototype = 1; const p = proto;
             const made = i => { 'use strict'; return [p(new o.F(i)) === o.P, p(new F(i)) === Object.prototype, p(new G(i)) === G.prototype].join(); };
             let q; for (let i = 0; i < 12; i++) q = made(i);
             r + ' ' + q;",
            false,
        );
        assert_eq!(
            r,
            "here11here there11there there11 there11therehere here11 \
             here11here here11 there11there there11 there11therehere true,true,true"
        );
    });
}

#[test]
fn a_full_stack_in_a_constructor() {
    guarded(|| {
        let src = "let deep = 0;
            class K { a = 1; constructor(d) { deep++; this.k = d > 0 ? new K(d - 1) : 0; } }
            class D extends K { b = 1; constructor(d) { super(0); this.d = d > 0 ? new D(d - 1) : 0; } }
            function F(d) { deep++; this.f = d > 0 ? new F(d - 1) : 0; }
            const list = [0];
            function S(d) { deep++; list[0] = d - 1; this.s = d > 0 ? new S(...list) : 0; }
            const run = (f, d) => { 'use strict'; deep = 0; try { new f(d); return deep > d; } catch (e) { return e.name + (deep > 100); } };
            for (let i = 0; i < 30; i++) for (const f of [K, D, F, S]) if (!run(f, 20)) throw 'warm';
            const r = [];
            for (let i = 0; i < 3; i++) for (const f of [K, D, F, S]) r.push(run(f, 1e9), run(f, 20));
            r.join();";
        assert_eq!(same(src, false), ["RangeErrortrue,true"; 12].join(","));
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
fn termination_in_a_constructor() {
    // The function that does not end has T1 code: its first calls end.
    for src in [
        "let left = 3; class K { constructor() { if (left-- > 0) return; for (;;); } } function f() { return new K; }
         for (let i = 0; i < 4; i++) f();",
        "class K { a = 1; } function f(n) { for (let i = 0; i < n; i++) new K; }
         f(2); f(2); f(Infinity);",
        "class K { a = 1; constructor(n) { if (n > 0) { new K(n - 1); new K(n - 1); } } } new K(2); new K(60);",
    ] {
        for (control, dispatch) in ARMS {
            stopped(src, control, dispatch);
        }
    }
    // T0 runs the loop: its first call does not end.
    let tail_calls = t1::sibling_is_a_tail_call();
    for src in [
        "class K { constructor() { for (;;); } } function f() { return new K; } f();",
        "class K { a = 1; } function f() { for (;;) new K; } f();",
        // 2^60 constructs and no loop.
        "class K { a = 1; constructor(n) { if (n > 0) { new K(n - 1); new K(n - 1); } } } new K(60);",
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
fn the_stack_trace_of_a_constructor() {
    guarded(|| {
        let r = same(
            "class K { a = 1; constructor() { this.t = new Error('k').stack; } }
             class D extends K { constructor() { super(); this.u = new Error('d').stack; } }
             class T extends D { x = new Error('field').stack; }
             function F() { this.t = new Error('f').stack; }
             const list = [];
             function makes() { 'use strict'; return [new K().t, new D().t, new D().u, new T().x, new F().t, new D(...list).t]; }
             function fails() { 'use strict'; try { new (class extends K { constructor() { this.x = 1; } }); } catch (e) { return e.stack; } }
             let last; for (let i = 0; i < 12; i++) last = [...makes(), fails()].join(' ## ');
             last;",
            false,
        );
        for name in ["at makes", "at fails", "at K", "at D", "at F"] {
            assert!(r.contains(name), "{name}: {r}");
        }
    });
}

#[test]
fn form_t_text_constructs_directly() {
    // Windows makes form N, and only a `tier-stats` build counts.
    if cfg!(windows) || !ep9_vm::tier::STATS {
        return;
    }
    guarded(|| {
        const ROUNDS: u64 = 2000;
        for ctor in [
            "class C { constructor(a) { this.a = a; } }",
            "class C { x = 1; #y = 2; constructor(a) { this.a = a; } }",
            "class B { constructor(a) { this.a = a; } } class C extends B { constructor(a) { super(a); this.b = 1; } }",
            "function C(a) { this.a = a; }",
            // The delete moves C to dictionary mode.
            "function C(a) { this.a = a; } delete C.length;",
        ] {
            let src = format!(
                "{ctor} function make(a) {{ return new C(a); }}
                 let s = 0; for (let i = 0; i < {ROUNDS}; i++) s += make(1).a; s;"
            );
            let before = ep9_vm::tier::construct_frame_counts();
            plan(Some(arm(Control::Threaded)));
            let r = text(&mut isolate_with(Dispatch::Sibling), &src);
            plan(None);
            let after = ep9_vm::tier::construct_frame_counts();
            assert_eq!(r, Ok(ROUNDS.to_string()), "{ctor}");
            // Entry 25 in the leaf, with a new receiver from the heap, or for a callee in T0. The
            // counts are totals of the process, and the tests of this file run at the same time.
            let direct: u64 = (0..3).map(|i| after[i] - before[i]).sum();
            assert!(direct > ROUNDS * 9 / 10, "{ctor}: {before:?} {after:?}");
        }
    });
}

#[test]
fn the_frames_of_classes_with_fields() {
    guarded(|| {
        // Each class has its first construct in a function that has code, while the class has none.
        let src = "class A { constructor(a, b) { this.a = a; this.b = b; this.t = new.target.name; } }
            class B extends A { x = this.a + 1; } class C extends B {} class D extends C { y = this.x + 1; } class E extends D {}
            class T extends B { z = null.z; } class O extends (class { constructor() { return { o: 1 }; } }) { w = 4; }
            const row = (o) => { let s = ''; for (const k in o) s += k + o[k]; return s; };
            const make = [() => new B(1), () => new C(1, 2), () => new D(1, 2, 3), () => new E(5), () => new T(1), () => new O(1), () => new D(...[7, 8])];
            const list = [];
            for (let i = 0; i < 4; i++) for (const f of make) { let s; try { s = row(f()); } catch (e) { s = 'throws'; } list[list.length] = s; }
            let all = ''; for (let i = 0; i < list.length; i++) all += list[i] + ' '; all;";
        let want =
            "a1bundefinedtBx2 a1b2tCx2 a1b2tDx2y3 a5bundefinedtEx6y7 throws o1w4 a7b8tDx8y9 ";
        assert_eq!(same(src, true), want.repeat(4));
    });
}

thread_local! {
    /// The functions that [`NAMES`] saw in a sample.
    static SAMPLED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Notes the function of each sample and makes no code.
static NAMES: TierHooks = TierHooks {
    on_hot: |_, f, reason| {
        if reason != HotReason::VectorMade {
            SAMPLED.with(|s| s.borrow_mut().push(format!("{f:?}")));
        }
    },
    on_osr: |_, _, _| 0,
    on_invalidate: |_, _| {},
};

/// `Base` has no loop and no call, so it has no poll of its own: its only samples are those of the
/// constructs that take the last budget unit.
#[test]
fn the_constructor_after_default_ones_is_sampled() {
    guarded(|| {
        for (classes, made) in [
            ("class C extends Base {}", "new C(i)"),
            ("class C extends Base {} class D extends C {}", "new D(i)"),
            (
                "class C extends Base {} class D extends C {} class E extends D {} class F extends E {}",
                "new F(i)",
            ),
            (
                "let C = Base; for (let k = 0; k < 20; k++) C = class extends C {};",
                "new C(i)",
            ),
            ("class C extends Base { f = i; }", "new C(i)"),
            (
                "class C extends Base { f = 1; } class D extends C { g = 2; }",
                "new D(i)",
            ),
        ] {
            let src = format!(
                "let i = 0; class Base {{ constructor(v) {{ this.v = ((v ^ 5) + (v & 7)) & 1023; }} }} {classes}
                 let s = 0; for (; i < 60000; i++) s = (s + ({made}).v) & 65535; s;"
            );
            let exec = ExecOptions::jit().tier_hooks(&NAMES, TierStart::Sampled);
            let mut iso = Isolate::new_with(IsolateConfig::default(), exec).expect("an isolate");
            let got = text(&mut iso, &src);
            assert!(got.is_ok(), "{classes}: {got:?}");
            assert_eq!(got, text(&mut t0_isolate(), &src), "{classes}");
            let names = SAMPLED.with(RefCell::take);
            let base = names.iter().filter(|n| n.contains("\"Base\"")).count();
            assert!(base > 1, "{classes} {made}: {names:?}");
        }
    });
}
