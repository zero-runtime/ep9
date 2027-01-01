//! The direct call, return and construct return between form T texts (T1 S6 head 3): the hook
//! of `common/t1.rs` gives each function form T code at its first call, under
//! `Dispatch::Sibling`. The results, facts, GC stress and leaves of the program
//! `functions/direct-calls.js` are in `t1_ic.rs`.
//!
//! | Test | It shows |
//! |---|---|
//! | `calls_between_t1_functions_do_not_nest` | 100,000 calls (or constructs) and returns of 1 T1 loop on a thread with an 8 MiB stack. In an unoptimized debug build (`ep9_vm` `opt-level = 0`) a stub handler is a real call that never returns, so a call or a return through the stubs 0xFD, 0xFB and 0xFE needs native stack for each pass and the loop ends in the panic of the debug stack check: only the direct ways pass, while a T0 callee ends in that panic (the negative control). When `ep9_vm` is optimized (such as `.github/ci-debug-fast.toml`, where `debug_assertions` is on and `ep9_vm` has `opt-level = 2`), sibling dispatch tail-calls and the T0 callee also completes |
//! | `a_throw_crosses_direct_frames` | a throw at depth 3, a `finally` at depth 2, the catch at depth 1; the stack text of the error is the T0 text |
//! | `deep_recursion_gives_the_range_error_of_t0` | the VM stack ends at the depth of T0, and the program goes on after the catch |
//! | `termination_stops_direct_calls` | a terminate request stops a loop of calls and a recursion with no loop (only its calls poll) |
//! | `from_a_host_callback` | T1 code under a host call under T1 code; a callee that becomes a host function |
//! | `each_call_from_rust_runs_the_test_of_the_embedder` | `internals::set_entry_check` (`ep9_rt` looks there for a borrow that it holds) runs before T1 code too, in form T and in form N |
//!
//! Entry 23 leaves each call in the record window to entry 22, and a new isolate starts in the
//! window (64 budget units). So a test with few calls starts with [`PAST_THE_WINDOW`]: with no
//! such loop none of its calls is a direct one.
//!
//! Every test body runs on a worker thread with a time guard of 60 s.
#![cfg(all(
    feature = "jit",
    any(unix, windows),
    any(target_arch = "aarch64", target_arch = "x86_64")
))]

#[allow(dead_code)]
#[path = "common/t1.rs"]
mod t1;

use ep9_baseline::Control;
use ep9_vm::{Args, Cx, Dispatch, Isolate, JsResult, Local};
use t1::{Plan, isolate_with, plan, seen, t0_isolate};

/// Runs `f` on a thread with a stack of `mib` MiB; fails the test if it has no result after 60
/// seconds (the queue has no job time limit). A panic in the worker is the test's panic.
fn guarded<T: Send + 'static>(mib: usize, f: impl FnOnce() -> T + Send + 'static) -> T {
    use std::sync::mpsc::RecvTimeoutError;
    let (tx, rx) = std::sync::mpsc::channel();
    let h = std::thread::Builder::new()
        .stack_size(mib << 20)
        .spawn(move || {
            let _ = tx.send(f());
        })
        .unwrap();
    match rx.recv_timeout(std::time::Duration::from_secs(60)) {
        Ok(v) => v,
        Err(RecvTimeoutError::Timeout) => panic!("time guard: no result after 60 s"),
        Err(RecvTimeoutError::Disconnected) => match h.join() {
            Err(p) => std::panic::resume_unwind(p),
            Ok(()) => unreachable!("the worker sends before it ends"),
        },
    }
}

/// `hid(x)`: x.
fn hid<'s>(_: &mut Cx<'s>, _: Local<'s>, args: Args<'s>, _: Local<'s>) -> JsResult<Local<'s>> {
    Ok(args.get(0))
}

/// `hcall(f, x)`: `f(x)`, called from Rust.
fn hcall<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let (f, x) = (args.get(0), args.get(1));
    cx.call(f, this, &[x])
}

/// Takes the budget past the record window (`ep9_vm::profile::CALL_WINDOW`, 64 units; 1 unit per
/// step). On the line of the program's first statement, so no line number moves.
const PAST_THE_WINDOW: &str = "for (let i = 0; i < 100; i++);";

/// The code of the library producer in form T.
fn arm() -> Plan {
    Plan {
        control: Control::Threaded,
        count: false,
        ..Plan::default()
    }
}

/// The id of the function `name` in the unit of `src`.
fn id_of(src: &str, name: &str) -> u32 {
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    let want: Vec<u16> = name.encode_utf16().collect();
    let i = unit.functions.iter().position(|f| {
        f.name.is_some_and(|sid| {
            let s = unit.string(sid);
            s.len() == want.len() && (0..s.len()).all(|i| s.code_unit(i) == want[i])
        })
    });
    i.unwrap_or_else(|| panic!("no function {name}")) as u32
}

/// The completion text of `src` in `iso`, or the message of the uncaught exception.
fn text(iso: &mut Isolate, src: &str) -> Result<String, String> {
    iso.register_host_function("hid", 1, hid);
    iso.register_host_function("hcall", 2, hcall);
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    iso.with_cx(|cx| {
        let v = cx.run_script(unit, "t.js")?;
        Ok(cx.display(v))
    })
    .map_err(|e: ep9_vm::Exception| e.message)
}

/// The T0 result of `src`.
fn t0(src: &str) -> Result<String, String> {
    plan(None);
    text(&mut t0_isolate(), src)
}

/// The result of `src` with form T code for the functions that `p` takes.
fn t1(src: &str, p: Plan) -> Result<String, String> {
    plan(Some(p));
    let r = text(&mut isolate_with(Dispatch::Sibling), src);
    let offers = seen();
    plan(None);
    let mut functions = offers.iter().filter(|s| s.function_id != 0).peekable();
    assert!(functions.peek().is_some(), "{src}: no offer");
    assert!(functions.all(|s| s.result.is_ok()), "{src}: {offers:?}");
    r
}

/// `src`, after [`PAST_THE_WINDOW`], gives the T0 result, which is `want`.
fn same(src: &str, want: &str) {
    let src = &format!("{PAST_THE_WINDOW} {src}");
    assert_eq!(t0(src), Ok(want.to_string()), "{src}: T0");
    assert_eq!(t1(src, arm()), Ok(want.to_string()), "{src}: T1");
}

/// Whether `Dispatch::Sibling` grows the native stack on T0 calls in this build (plain debug
/// `opt-level = 0`, not `.github/ci-debug-fast.toml` where `ep9_vm` is at `opt-level = 2`).
#[cfg(debug_assertions)]
fn sibling_nests_in_t0() -> bool {
    guarded(8, || {
        plan(None);
        match std::panic::catch_unwind(|| {
            text(
                &mut isolate_with(Dispatch::Sibling),
                "function leaf(x) { return x + 1; }
                 let s = 0; for (let i = 0; i < 100000; i++) s = leaf(s); s;",
            )
        }) {
            Ok(res) => {
                assert_eq!(res, Ok("100000".into()), "pure T0 sibling loop");
                false
            }
            Err(e) => {
                let msg = e.downcast_ref::<String>().map_or("", |s| s.as_str());
                assert!(
                    msg.contains("ran out of native stack"),
                    "unexpected T0 panic: {msg}"
                );
                true
            }
        }
    })
}

#[test]
fn calls_between_t1_functions_do_not_nest() {
    #[cfg(debug_assertions)]
    let nests = sibling_nests_in_t0();
    for (callee, expr) in [
        ("function leaf(x) { return x + 1; }", "leaf(s)"),
        // Constructors: the receiver is the result, and an object is the result.
        ("function Leaf(x) { this.v = x + 1; }", "new Leaf(s).v"),
        ("function Leaf(x) { return {v: x + 1}; }", "new Leaf(s).v"),
    ] {
        let src = format!(
            "{callee}
            function loop(n) {{ let s = 0; for (let i = 0; i < n; i++) s = {expr}; return s; }}
            let r; try {{ r = loop(100000); }} catch (e) {{ r = e.name; }} r;"
        );
        guarded(8, move || {
            assert_eq!(t1(&src, arm()), Ok("100000".into()), "{src}");
            #[cfg(debug_assertions)]
            {
                let p = Plan {
                    only: Some(id_of(&src, "loop")),
                    ..arm()
                };
                let r = std::panic::catch_unwind(|| t1(&src, p));
                if nests {
                    let e = r.expect_err("a T0 callee nests");
                    let text = e.downcast_ref::<String>().map_or("", |s| s.as_str());
                    assert!(text.contains("ran out of native stack"), "{src}: {text}");
                } else {
                    assert_eq!(
                        r.expect("optimized sibling T0 callee does not nest"),
                        Ok("100000".into()),
                        "{src}: T0 callee"
                    );
                }
            }
        });
    }
}

#[test]
fn a_throw_crosses_direct_frames() {
    guarded(512, || {
        let src = "let log = ''; PAST_THE_WINDOW
            function three(n) {
              log += n;
              if (n > 2) throw new TypeError('t' + n);
              return n;
            }
            function two(n) { try { return three(n) + 1; } finally { log += 'f'; } }
            function one(n) {
              const a = 'a' + n;
              try { return a + two(n); } catch (e) { return a + e.message + e.stack; }
            }
            const r = []; for (let k = 0; k < 5; k++) r.push(one(k)); r.join() + log;"
            .replace("PAST_THE_WINDOW", PAST_THE_WINDOW);
        let src = src.as_str();
        let want = t0(src);
        let t = want.as_ref().expect("T0 completes");
        for part in [
            "a0",
            "a1",
            "a3t3TypeError: t3",
            "at three",
            "at two",
            "at one",
        ] {
            assert!(t.contains(part), "{part}: {t}");
        }
        assert_eq!(t1(src, arm()), want);
        // The throw is in T0 code under 2 T1 frames, and in T1 code under a T0 frame.
        for skip in ["three", "two", "one"] {
            let p = Plan {
                skip: Some(id_of(src, skip)),
                ..arm()
            };
            assert_eq!(t1(src, p), want, "{skip} stays T0");
        }
        // A throw that no handler takes.
        let src = format!(
            "{PAST_THE_WINDOW} function three(n) {{ if (n > 2) throw new TypeError('t' + n); return n; }}
            function two(n) {{ return three(n) + 1; }}
            let r = 0; for (let k = 0; k < 5; k++) r += two(k); r;"
        );
        assert_eq!(t0(&src), Err("TypeError: t3".into()));
        assert_eq!(t1(&src, arm()), Err("TypeError: t3".into()));
    });
}

#[test]
fn deep_recursion_gives_the_range_error_of_t0() {
    guarded(512, || {
        let src = "let deep = 0;
            function down(n, a, b) { deep = n; return down(n + 1, a) + 1; }
            function run() { try { down(0); } catch (e) { return e.name + ' ' + deep; } }
            function fine(x) { return x + 1; }
            [run(), run(), fine(1), run()].join();";
        let want = t0(src);
        let t = want.as_ref().expect("T0 completes");
        assert!(t.starts_with("RangeError ") && t.contains(",2,"), "{t}");
        assert_eq!(t1(src, arm()), want);
    });
}

#[test]
fn termination_stops_direct_calls() {
    for src in [
        "function f(x) { return x; } function g() { for (;;) f(1); } g();",
        // 2^60 calls and no loop: only the calls poll.
        "function h(n) { if (n > 0) { h(n - 1); h(n - 1); } } h(60);",
    ] {
        guarded(512, move || {
            plan(Some(arm()));
            let mut iso = isolate_with(Dispatch::Sibling);
            let handle = iso.terminate_handle();
            let stopper = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(300));
                handle.terminate();
            });
            let sloppy = ep9_frontend::Strictness::Sloppy;
            let unit = ep9_frontend::compile_script_with_completion(src, sloppy)
                .expect("the script compiles");
            let r = iso.with_cx(|cx| cx.run_script(unit, "t.js").map(|_| ()));
            let offers = seen();
            plan(None);
            stopper.join().expect("the stopper");
            assert!(r.expect_err("terminated").terminated, "{src}");
            assert!(offers.iter().any(|s| s.result.is_ok()), "{src}: {offers:?}");
        });
    }
}

#[test]
fn from_a_host_callback() {
    guarded(512, || {
        same(
            "function leaf(x) { return x * 3; }
             function inner(x) { return leaf(x) + leaf(x + 1); }
             function bad(x) { if (leaf(x) > 6) throw x; return 1; }
             function outer(x) { let r = hcall(inner, x) + inner(x);
               try { r += hcall(bad, x); } catch (e) { r += e * 1000; } return r + leaf(x); }
             const r = []; for (let k = 0; k < 5; k++) r.push(outer(k)); r.join();",
            "7,22,37,3051,4066",
        );
        // The callee of 1 site: T1 code, then a host function, then T1 code again.
        same(
            "function leaf(x) { return x * 3; }
             function site(f, x) { return f(x) + 1; }
             const r = []; for (const f of [leaf, leaf, hid, hid, leaf, hid]) r.push(site(f, 5)); r.join();",
            "16,16,6,6,16,6",
        );
    });
}

/// A verified bytecode constructor returning an internal non-object cell (`CONTEXT`, kind 66 > 63)
/// via `CreateFunctionContext; Return` must match T0 (`kinds::is_object`, kinds 16..=63): return
/// the constructed receiver (`r instanceof C`), never leaking the internal `CONTEXT` cell.
#[test]
fn construct_returning_internal_cell_matches_t0() {
    use ep9_bytecode::{Instructions, Opcode, VerifiedUnit, verify};
    use ep9_tier::{Permit, TierFlags, exec_options_for, set_permit};
    use ep9_vm::{IsolateConfig, Preset};
    use std::sync::OnceLock;

    static PERMIT: OnceLock<()> = OnceLock::new();
    PERMIT.get_or_init(|| {
        let _ = set_permit(Permit::BUILD);
    });

    fn make_unit() -> VerifiedUnit {
        let src = format!(
            "{PAST_THE_WINDOW}
             function C() {{ let x = 1; return () => x; }}
             C.prototype.tag = 7;
             function run() {{
               const r = new C();
               return (r instanceof C && r.tag === 7) ? 1 : 0;
             }}
             const top = new C();
             let s = (top instanceof C && top.tag === 7) ? 1 : 0;
             for (let i = 0; i < 4; i++) s = s * 10 + run();
             s;"
        );
        let mut u =
            ep9_frontend::compile_script_with_completion(&src, ep9_frontend::Strictness::Sloppy)
                .expect("script compiles")
                .into_inner();
        let c_idx = u
            .functions
            .iter()
            .position(|f| {
                f.name.is_some_and(|sid| {
                    let s = u.string(sid);
                    s.len() == 1 && s.code_unit(0) == u16::from(b'C')
                })
            })
            .expect("function C");
        let c = &mut u.functions[c_idx];
        let cfc = Instructions::new(&c.bytecode)
            .map(|i| i.expect("verified"))
            .find(|i| i.opcode == Opcode::CreateFunctionContext)
            .expect("C has CreateFunctionContext");
        let mut bc = c.bytecode[cfc.offset as usize..cfc.next_offset() as usize].to_vec();
        bc.push(Opcode::Return as u8);
        c.bytecode = ep9_bytecode::kvec_from(&bc);
        c.handlers.clear();
        c.positions.clear();
        verify(u).expect("truncated constructor still verifies")
    }

    fn run_unit(iso: &mut Isolate, unit: VerifiedUnit) -> Result<String, String> {
        iso.with_cx(|cx| {
            let v = cx.run_script(unit, "t.js")?;
            Ok(cx.display(v))
        })
        .map_err(|e: ep9_vm::Exception| e.message)
    }

    guarded(512, || {
        let unit = make_unit();
        // T0 reference.
        plan(None);
        let want = run_unit(&mut t0_isolate(), unit.clone());
        assert_eq!(want, Ok("11111".into()), "T0 returns receiver");

        // Form T through the test harness (`common/t1.rs` layout).
        plan(Some(arm()));
        let got = run_unit(&mut isolate_with(Dispatch::Sibling), unit.clone());
        let offers = seen();
        plan(None);
        assert!(
            offers
                .iter()
                .filter(|s| s.function_id != 0)
                .all(|s| s.result.is_ok()),
            "all functions compiled: {offers:?}"
        );
        assert_eq!(got, want, "Form T (test harness) must match T0");

        // Form T through the library producer (`ep9_tier::t1::layout`).
        let exec = exec_options_for(
            Preset::JIT,
            TierFlags {
                t1: false,
                force: true,
                ..TierFlags::OFF
            },
            Dispatch::Sibling,
        )
        .expect("T1 library exec options");
        let mut lib_iso = Isolate::new_with(
            IsolateConfig {
                dispatch: Dispatch::Sibling,
                ..IsolateConfig::default()
            },
            exec,
        )
        .expect("library isolate");
        let lib_got = run_unit(&mut lib_iso, unit);
        assert_eq!(lib_got, want, "Form T (library producer) must match T0");
    });
}

/// `internals::set_entry_check` in a build with debug assertions: a host function that calls T1 code runs the test.
#[test]
#[cfg(debug_assertions)]
fn each_call_from_rust_runs_the_test_of_the_embedder() {
    use std::cell::Cell;
    std::thread_local!(static RUNS: Cell<u32> = const { Cell::new(0) });
    const SRC: &str = "function f(x) { return x + 1; }
        let n = 0; for (let i = 0; i < 100; i++) n = hcall(f, n); n;";
    for control in [Control::Threaded, Control::Nested] {
        let runs = guarded(64, move || {
            ep9_vm::internals::set_entry_check(Some(|| RUNS.set(RUNS.get() + 1)));
            let p = Plan { control, ..arm() };
            assert_eq!(t1(SRC, p), Ok("100".to_string()), "{control:?}");
            RUNS.get()
        });
        // (the script, and each of the 100 calls)
        assert!(runs > 100, "{control:?}: {runs}");
    }
}
