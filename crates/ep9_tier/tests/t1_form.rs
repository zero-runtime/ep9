//! T1 form T code runs (the CALL car; the T1 S4 design section 5): the hook of `common/t1.rs`
//! translates each function in form T (`Control::Threaded`) at its offer under
//! `TierStart::FirstEntry`, and the next calls of the function enter the code through the
//! ENTER stub (0xFD). Form T runs only under `Dispatch::Sibling` (arm K); arm R is form N with
//! the default dispatch. Each script gives the T0 result.
//!
//! | Test | It shows | Where |
//! |---|---|---|
//! | `form_t_gives_the_t0_results` | arm K and arm R: each script of `t1::SCRIPTS` gives the T0 result, and every function got code | debug (not the long loop: a debug sibling call is a real call, so the T0 offer of a 200000 loop nests a native frame per instruction), release |
//! | `form_t_code_is_what_runs` | the negative control (`tag_bits: 2`) under arm K gives 777 (form T: the offer call enters the new code too, see there); on Windows 577 (the hook makes form N there, so the offer call runs in T0); form N under `Dispatch::Sibling` (the Windows arm, on every target) gives 577 | debug, release |
//! | `form_t_round_trips` | T0 -> T1 -> T0 through 0xFD; T1 -> T1; T1 -> T0 -> T1; T1 -> host (`hid`) and T1 -> host -> T1 (`hcall`, a nested run); `new` of a T1 constructor from T1 and from T0; loads after each call (the data register after a resume) | debug, release |
//! | `form_t_throws` | a throw in a callee caught in the T1 caller, in a T0 frame above a T1 frame, at a call of a value that is not callable, and not caught (the T0 message); the TypeError and the ReferenceError of a derived constructor's result at a `new` in T1 code, caught in that T1 caller (arm K, and arm R: there the stub returns to the `Exit` stub), with the T0 stack | debug, release |
//! | `form_t_step_throws` | a throw in a step entry (a load from undefined or null; a `ReThrow` at the end of a `finally`) with no handler in its T1 frame: caught in the T1 caller and in the T0 script (the walk goes on below a form T frame) | debug, release |
//! | `form_t_step_errors_have_the_t0_stack` | the stack of an Error made in a step entry of T1 code that a T0 frame called: the T0 frame shows its call site (a step entry keeps the return pc of a form T frame) | debug, release |
//! | `form_t_gc_stress` | arm K with a GC before each allocation and the heap check after it: the scripts of the tests above (not the long loop) and an allocation loop give the T0 results | debug, release |
//! | `form_t_r1_leave_at_each_offset` | rule R1 in arm K at each offset of each function (`fib(15)` kept) | release |
//! | `form_t_depth_is_the_vm_stack` | on an 8 MiB thread, `d(5e4)` (it fits the VM stack) gives the T0 result in arm K, and arm R (form N: one native level per JS call) meets the native stack limit there (the negative control); `d(1e7)` meets the VM stack limit (a RangeError) in each arm: form T code uses no native stack per JS call | release, not Windows |
//! | `form_t_on_windows_is_nested` | Windows: the hook makes form N for a form T plan, and the results are the T0 results | Windows |
//!
//! Every test body runs on a worker thread with a 60 s guard (R1 and the depth test: 120 s).
#![cfg(all(
    feature = "jit",
    any(
        all(unix, any(target_arch = "aarch64", target_arch = "x86_64")),
        all(windows, target_arch = "x86_64")
    )
))]

#[allow(dead_code)]
#[path = "common/t1.rs"]
mod t1;

use ep9_baseline::Control;
use ep9_vm::tier::TierStart;
use ep9_vm::{Args, Cx, Dispatch, ExecOptions, Isolate, IsolateConfig, JsResult, Local};
use t1::{Plan, SCRIPTS, isolate, isolate_with, plan, run, seen, t0_isolate};

/// `hid(x)`: x (a host callee that runs to its end).
fn hid<'s>(_: &mut Cx<'s>, _: Local<'s>, args: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    Ok(args.get(0))
}

/// `hcall(f, x)`: `f(x)`, called from Rust (a nested run of the callee).
fn hcall<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let (f, x) = (args.get(0), args.get(1));
    cx.call(f, this, &[x])
}

/// `iso` with the host functions `hid` and `hcall`.
fn with_host(mut iso: Isolate) -> Isolate {
    iso.register_host_function("hid", 1, hid);
    iso.register_host_function("hcall", 2, hcall);
    iso
}

/// Runs `f` on a thread with a stack of `mib` MiB; fails the test if it has no result after
/// `secs` seconds (the queue has no job time limit). A hung thread ends with the test process.
/// A panic in the worker is the test's panic.
fn on_stack<T: Send + 'static>(mib: usize, secs: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
    use std::sync::mpsc::RecvTimeoutError;
    let (tx, rx) = std::sync::mpsc::channel();
    let h = std::thread::Builder::new()
        .stack_size(mib << 20)
        .spawn(move || {
            let _ = tx.send(f());
        })
        .unwrap();
    match rx.recv_timeout(std::time::Duration::from_secs(secs)) {
        Ok(v) => v,
        Err(RecvTimeoutError::Timeout) => panic!("time guard: no result after {secs} s"),
        Err(RecvTimeoutError::Disconnected) => match h.join() {
            Err(p) => std::panic::resume_unwind(p),
            Ok(()) => unreachable!("the worker sends before it ends"),
        },
    }
}

/// [`on_stack`] with a 512 MiB stack.
fn guarded_for<T: Send + 'static>(secs: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
    on_stack(512, secs, f)
}

fn guarded<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    guarded_for(60, f)
}

/// Arm K: form T code under `Dispatch::Sibling`.
fn arm_k() -> Plan {
    Plan {
        control: Control::Threaded,
        ..Plan::default()
    }
}

/// The T0 result of `src` (no hook).
fn t0(src: &str) -> Result<Option<i32>, String> {
    plan(None);
    run(&mut with_host(t0_isolate()), src)
}

/// The result of `src` with the hook under `p`, in arm K's isolate (form T) or in the default
/// isolate (form N), and the offers that the hook took.
fn t1(src: &str, p: Plan) -> (Result<Option<i32>, String>, Vec<t1::Seen>) {
    plan(Some(p));
    let mut iso = with_host(if p.control == Control::Threaded {
        isolate_with(Dispatch::Sibling)
    } else {
        isolate()
    });
    let r = run(&mut iso, src);
    let s = seen();
    plan(None);
    (r, s)
}

/// The id of the function `name` in the unit of `src` (its index in the unit's functions).
fn id_of(src: &str, name: &str) -> u32 {
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    let want: Vec<u16> = name.encode_utf16().collect();
    let i = unit
        .functions
        .iter()
        .position(|f| {
            f.name.is_some_and(|sid| {
                let s = unit.string(sid);
                s.len() == want.len() && (0..s.len()).all(|i| s.code_unit(i) == want[i])
            })
        })
        .unwrap_or_else(|| panic!("no function {name}"));
    i as u32
}

/// Checks that `src` gives its T0 result in arm K under `p` (and that each function but the
/// script got code); gives the result.
fn same_as_t0(src: &str, p: Plan) -> Result<Option<i32>, String> {
    let want = t0(src);
    let (got, seen) = t1(src, p);
    assert_eq!(got, want, "{src}: arm K against T0 (offers {seen:?})");
    let functions: Vec<_> = seen.iter().filter(|s| s.function_id != 0).collect();
    assert!(!functions.is_empty(), "{src}: no function got an offer");
    for s in functions {
        assert!(
            s.result.is_ok(),
            "{src}: function {} got no code: {s:?}",
            s.function_id
        );
    }
    got
}

#[test]
fn form_t_gives_the_t0_results() {
    guarded(|| {
        for src in SCRIPTS {
            if cfg!(debug_assertions) && src.contains("200000") {
                continue;
            }
            let want = t0(src);
            assert!(matches!(want, Ok(Some(_))), "{src}: T0 gives {want:?}");
            assert_eq!(same_as_t0(src, arm_k()), want);
            let (r, _) = t1(src, Plan::default());
            assert_eq!(r, want, "{src}: arm R against T0");
        }
    });
}

#[test]
fn form_t_code_is_what_runs() {
    guarded(|| {
        let src = "function five() { return 5; }
                   let r = 0; for (let k = 0; k < 3; k++) r = r * 10 + five(); r;";
        assert_eq!(t0(src), Ok(Some(555)));
        assert_eq!(t1(src, arm_k()).0, Ok(Some(555)));
        // The int32 tag with bit 1 set: `LdaSmi 5` of the T1 code gives 7. All 3 calls run
        // the form T code: the hook installs it at the offer, and `slow::call` then pushes the
        // offer call with the start pc of the new code (the ENTER stub; form N runs the offer
        // call in T0: 577 in `t1_run.rs`).
        let control = Plan {
            tag_bits: 2,
            ..arm_k()
        };
        // Windows: the hook makes form N for arm K (`t1::control_here`; H38 D2: "Windows gets
        // form N"; `native::form_ok` refuses form T there), so `start_pc` is `None`, the offer
        // call runs in T0 (5) and only the 2 later calls run the code: 577.
        let want = if cfg!(windows) { 577 } else { 777 };
        assert_eq!(t1(src, control).0, Ok(Some(want)));
        // The Windows arm on every target: form N code under `Dispatch::Sibling` (the plan asks
        // for form N, so the hook makes it on any host) gives 577.
        plan(Some(Plan {
            tag_bits: 2,
            ..Plan::default()
        }));
        let r = run(&mut with_host(isolate_with(Dispatch::Sibling)), src);
        plan(None);
        assert_eq!(r, Ok(Some(577)), "form N under Dispatch::Sibling");
    });
}

#[test]
fn form_t_round_trips() {
    guarded(|| {
        // T0 (the script) -> T1 mid -> T1 leaf; loads after each call.
        let calls = "function leaf(o, x) { return o.a + x; }
            function mid(o, x) { const y = leaf(o, x); const z = leaf(o, y); return o.b + y + z; }
            let r = 0; for (let k = 0; k < 4; k++) r = r + mid({a: 1, b: 100}, k); r;";
        assert_eq!(same_as_t0(calls, arm_k()), Ok(Some(424)));
        // T1 mid -> T0 leaf (leaf never compiles): a T0 callee returns to the resume marker.
        let p = Plan {
            skip: Some(id_of(calls, "leaf")),
            ..arm_k()
        };
        assert_eq!(same_as_t0(calls, p), Ok(Some(424)));
        // T1 -> T0 -> T1: `top` and `bottom` are T1, `between` stays T0.
        let three = "function bottom(x) { return x * 3; }
            function between(x) { return bottom(x) + 1; }
            function top(x) { return between(x) + between(x + 1); }
            let r = 0; for (let k = 0; k < 4; k++) r = r + top(k); r;";
        let p = Plan {
            skip: Some(id_of(three, "between")),
            ..arm_k()
        };
        assert_eq!(same_as_t0(three, p), Ok(Some(56)));
        // T1 -> host (a call that runs to its end) and T1 -> host -> T1 (a nested run).
        let host = "function sq(x) { return x * x; }
            function h(a) { const b = hid(a) + 1; return hcall(sq, b) + sq(a) + b; }
            let r = 0; for (let k = 0; k < 4; k++) r = r + h(k); r;";
        assert_eq!(same_as_t0(host, arm_k()), Ok(Some(54)));
        // `new` of a T1 constructor from T1 code and from T0 (the script).
        let ctor = "function P(x) { this.x = x; this.y = x + 1; }
            function mk(x) { const o = new P(x); return o.x + o.y; }
            let r = 0; for (let k = 0; k < 4; k++) r = r + mk(k) + new P(k).y; r;";
        assert_eq!(same_as_t0(ctor, arm_k()), Ok(Some(26)));
    });
}

#[test]
fn form_t_throws() {
    guarded(|| {
        // Caught in the T1 caller `a`; caught in the script (T0) above the T1 frame `b`.
        let src = "function thr(x) { if (x > 1) throw x; return x; }
            function a(x) { try { return thr(x); } catch (e) { return e * 10; } }
            function b(x) { return thr(x) + 1; }
            let r = 0;
            for (let k = 0; k < 4; k++) { r = r + a(k); try { r = r + b(k); } catch (e) { r = r + e * 100; } }
            r;";
        assert_eq!(same_as_t0(src, arm_k()), Ok(Some(554)));
        // A call of a value that is not callable: the handler is in the T1 frame itself.
        let nc = "function nc(f) { try { return f(1); } catch (e) { return e instanceof TypeError ? 7 : 8; } }
            let r = 0; for (let k = 0; k < 4; k++) r = r + nc(k % 2 ? 5 : (x => x)); r;";
        assert_eq!(same_as_t0(nc, arm_k()), Ok(Some(16)));
        // No handler: the T0 message.
        let un = "function thr(x) { if (x > 1) throw new TypeError('bad ' + x); return x; }
            function c(x) { return thr(x); }
            let r = 0; for (let k = 0; k < 4; k++) r = r + c(k); r;";
        let want = t0(un);
        assert_eq!(want, Err("TypeError: bad 2".to_string()));
        assert_eq!(t1(un, arm_k()).0, want);
        // `new` of a derived class constructor (T0: the translator refuses class constructors)
        // whose result is not an object (a TypeError) or that returns before `super()` (a
        // ReferenceError): the construct stub frame returns to the resume marker of the T1
        // caller `a`, and the error is thrown at the `Construct` of `a`, so `a` catches it.
        for (body, kind) in [
            ("super(); if (x > 1) return 5;", "TypeError"),
            ("if (x > 1) return; super();", "ReferenceError"),
        ] {
            let src = format!(
                "class P {{}}
                class D extends P {{ constructor(x) {{ {body} }} }}
                function a(x) {{ try {{ new D(x); return 1; }} catch (e) {{ return e instanceof {kind} ? 7 : 9; }} }}
                let r = 0; for (let k = 0; k < 4; k++) r = r + a(k); r;"
            );
            let p = Plan {
                only: Some(id_of(&src, "a")),
                ..arm_k()
            };
            assert_eq!(same_as_t0(&src, p), Ok(Some(16)), "{kind}");
            // Form N (arm R): the stub returns to the `Exit` stub of the nested construct run
            // (entry 20), and the error is thrown at the `Construct` after that run.
            let (r, offers) = t1(
                &src,
                Plan {
                    control: Control::Nested,
                    ..p
                },
            );
            assert!(
                offers.iter().any(|s| s.result.is_ok()),
                "{kind}: arm R: {offers:?}"
            );
            assert_eq!(r, Ok(Some(16)), "{kind}: arm R");
        }
        // The stack of that error in the T1 caller: the T0 text.
        let stack = "class P {}
            class D extends P { constructor(x) { super(); if (x > 1) return 5; } }
            function a(x) { try { new D(x); return ''; } catch (e) { return e.stack; } }
            let s = ''; for (let k = 0; k < 4; k++) s = a(k); s;";
        plan(None);
        let want = run_text(&mut with_host(t0_isolate()), stack);
        let text = want.clone().expect("T0 completes");
        assert!(
            text.contains("TypeError") && text.contains("at a"),
            "{text}"
        );
        plan(Some(Plan {
            only: Some(id_of(stack, "a")),
            ..arm_k()
        }));
        let got = run_text(&mut with_host(isolate_with(Dispatch::Sibling)), stack);
        let s = seen();
        plan(None);
        assert!(s.iter().any(|s| s.result.is_ok()), "a got code: {s:?}");
        assert_eq!(got, want, "arm K (offers {s:?})");
    });
}

#[test]
fn form_t_step_throws() {
    guarded(|| {
        // A throw in a step entry (a load from undefined or null) with no handler in its frame:
        // caught in the T1 caller, and in the script (T0) above the T1 frame.
        let step = "function g(o) { return o.x; }
            function a(o) { try { return g(o); } catch (e) { return e instanceof TypeError ? 7 : 9; } }
            let r = 0;
            for (let k = 0; k < 4; k++) {
              r = r + a(k % 2 ? {x: 5} : undefined);
              try { r = r + g(k % 2 ? {x: 5} : null); } catch (e) { r = r + 100; }
            }
            r;";
        assert_eq!(same_as_t0(step, arm_k()), Ok(Some(234)));
        // A `ReThrow` (the end of a `finally`) in a T1 frame, caught in the script.
        let fin = "let n = 0;
            function thr(x) { if (x > 1) throw x; return x; }
            function fin(x) { try { return thr(x); } finally { n = n + 1; } }
            let r = 0;
            for (let k = 0; k < 4; k++) { try { r = r + fin(k); } catch (e) { r = r + e * 100; } }
            r * 10 + n;";
        assert_eq!(same_as_t0(fin, arm_k()), Ok(Some(5014)));
    });
}

/// The completion text of `src` (or the uncaught message) in `iso`.
fn run_text(iso: &mut Isolate, src: &str) -> Result<String, String> {
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    iso.with_cx(|cx| {
        let v = cx.run_script(unit, "t.js")?;
        Ok(cx.display(v))
    })
    .map_err(|e| e.message)
}

#[test]
fn form_t_step_errors_have_the_t0_stack() {
    guarded(|| {
        // `g` (T1) throws in a step entry; its caller `a` stays T0 and called a host function
        // before (so its offset slot holds that call, not the call of `g`).
        let src = "function g(o) { return o.x; }
            function a(o) {
              let s = hid(1);
              try { g(o); } catch (e) { s = e.stack; }
              return s;
            }
            let s = ''; for (let k = 0; k < 6; k++) s = a(k == 5 ? undefined : {x: 1}); s;";
        plan(None);
        let want = run_text(&mut with_host(t0_isolate()), src);
        let text = want.clone().expect("T0 completes");
        assert!(
            text.contains("TypeError") && text.contains("at a"),
            "{text}"
        );
        plan(Some(Plan {
            skip: Some(id_of(src, "a")),
            ..arm_k()
        }));
        let got = run_text(&mut with_host(isolate_with(Dispatch::Sibling)), src);
        let s = seen();
        plan(None);
        assert_eq!(got, want, "arm K (offers {s:?})");
    });
}

/// Rule R1 in arm K: a leave for T0 at each bytecode offset of each function gives the T0
/// result, with `fib(15)` (form N R1 in debug runs `fib(6)`, `t1_run.rs`). On this 512 MiB
/// thread form N passes it too: [`form_t_depth_is_the_vm_stack`] shows that form T does not
/// nest. Release only (the time: one run per offset).
#[cfg(not(debug_assertions))]
#[test]
fn form_t_r1_leave_at_each_offset() {
    guarded_for(120, || {
        for src in SCRIPTS.iter().filter(|s| !s.contains("200000")) {
            let want = t0(src);
            let (_, offers) = t1(src, arm_k());
            for s in offers.into_iter().filter(|s| s.function_id != 0) {
                for off in 0..s.len {
                    let p = Plan {
                        only: Some(s.function_id),
                        leave_at: Some(off),
                        ..arm_k()
                    };
                    assert_eq!(
                        t1(src, p).0,
                        want,
                        "{src}: function {} with a leave at offset {off}",
                        s.function_id
                    );
                }
            }
        }
    });
}

/// Form T code does not nest a native frame per JS call. On an 8 MiB thread, `d(5e4)` fits the
/// VM stack and gives the T0 result in arm K; arm R (form N: one native level per JS call, by
/// design) meets the native stack limit there and throws a RangeError (the negative control:
/// a nesting form fails this test). `d(1e7)` meets the VM stack limit in each arm. Release only
/// (a debug sibling call is a real call); not Windows (the hook makes form N there).
#[cfg(all(not(debug_assertions), not(windows)))]
#[test]
fn form_t_depth_is_the_vm_stack() {
    on_stack(8, 120, || {
        let src = "function d(n) { return n === 0 ? 0 : 1 + d(n - 1); }
            let r = 0;
            for (let k = 0; k < 3; k++) {
              try { r = r + d(5e4); } catch (e) { r = r + (e instanceof RangeError ? 7 : 9); }
              try { d(1e7); } catch (e) { r = r + (e instanceof RangeError ? 1000 : 2000); }
            }
            r;";
        let want = t0(src);
        assert_eq!(want, Ok(Some(153_000)), "T0: 3 x 50000 + 3 x 1000");
        assert_eq!(same_as_t0(src, arm_k()), want, "arm K");
        let (r, offers) = t1(src, Plan::default());
        assert!(
            offers
                .iter()
                .any(|s| s.function_id != 0 && s.result.is_ok()),
            "arm R: d got code: {offers:?}"
        );
        assert_eq!(r, Ok(Some(3_021)), "arm R: a RangeError at d(5e4) too");
    });
}

/// Arm K under GC stress: a collection before each allocation, then the heap check.
fn stress_isolate() -> Isolate {
    let mut config = IsolateConfig {
        dispatch: Dispatch::Sibling,
        ..IsolateConfig::default()
    };
    config.heap.gc_stress = 1;
    config.heap.verify_after_gc = true;
    let exec = ExecOptions::jit().tier_hooks(&t1::HOOKS, TierStart::FirstEntry);
    Isolate::new_with(config, exec).expect("an isolate")
}

/// The scripts of `form_t_round_trips`, `form_t_throws` and `form_t_step_throws` (one each) and
/// an allocation loop, for [`form_t_gc_stress`].
const STRESS_SCRIPTS: [&str; 6] = [
    "function leaf(o, x) { return o.a + x; }
    function mid(o, x) { const y = leaf(o, x); const z = leaf(o, y); return o.b + y + z; }
    let r = 0; for (let k = 0; k < 4; k++) r = r + mid({a: 1, b: 100}, k); r;",
    "function sq(x) { return x * x; }
    function h(a) { const b = hid(a) + 1; return hcall(sq, b) + sq(a) + b; }
    let r = 0; for (let k = 0; k < 4; k++) r = r + h(k); r;",
    "function P(x) { this.x = x; this.y = x + 1; }
    function mk(x) { const o = new P(x); return o.x + o.y; }
    let r = 0; for (let k = 0; k < 4; k++) r = r + mk(k) + new P(k).y; r;",
    "function thr(x) { if (x > 1) throw x; return x; }
    function a(x) { try { return thr(x); } catch (e) { return e * 10; } }
    function b(x) { return thr(x) + 1; }
    let r = 0;
    for (let k = 0; k < 4; k++) { r = r + a(k); try { r = r + b(k); } catch (e) { r = r + e * 100; } }
    r;",
    "function g(o) { return o.x; }
    function a(o) { try { return g(o); } catch (e) { return e instanceof TypeError ? 7 : 9; } }
    let r = 0;
    for (let k = 0; k < 4; k++) {
      r = r + a(k % 2 ? {x: 5} : undefined);
      try { r = r + g(k % 2 ? {x: 5} : null); } catch (e) { r = r + 100; }
    }
    r;",
    "function mko(i) { return {v: i, w: [i, i + 1]}; }
    function sumo(n) { let s = 0; for (let i = 0; i < n; i++) { const o = mko(i); s = s + o.v + o.w[1]; } return s; }
    let r = 0; for (let k = 0; k < 3; k++) r = r + sumo(50); r;",
];

#[test]
fn form_t_gc_stress() {
    guarded(|| {
        let scripts = SCRIPTS
            .iter()
            .filter(|s| !s.contains("200000"))
            .chain(STRESS_SCRIPTS.iter());
        for src in scripts {
            let want = t0(src);
            assert!(matches!(want, Ok(Some(_))), "{src}: T0 gives {want:?}");
            plan(Some(arm_k()));
            let mut iso = with_host(stress_isolate());
            let before = iso.gc_stats().collections;
            let got = run(&mut iso, src);
            let gcs = iso.gc_stats().collections - before;
            let offers = seen();
            plan(None);
            assert_eq!(
                got, want,
                "{src}: arm K under GC stress (offers {offers:?})"
            );
            assert!(gcs > 0, "{src}: no GC ran");
            assert!(
                offers
                    .iter()
                    .any(|s| s.function_id != 0 && s.result.is_ok()),
                "{src}: no function got code: {offers:?}"
            );
        }
    });
}

/// Windows keeps form N (the VM refuses form T there: one prolog per range in the Win64 unwind
/// info): the hook makes form N for a form T plan, and the results are the T0 results.
#[cfg(windows)]
#[test]
fn form_t_on_windows_is_nested() {
    guarded(|| {
        assert_eq!(t1::control_here(Control::Threaded), Control::Nested);
        for src in SCRIPTS.iter().filter(|s| !s.contains("200000")) {
            let _ = same_as_t0(src, arm_k());
        }
    });
}
