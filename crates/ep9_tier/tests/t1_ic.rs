//! T1 S6 code runs: the inline int32 paths. The hook of `common/t1.rs` translates each function
//! at its offer under `TierStart::FirstEntry`, and the next calls of the function enter the code.
//! Each script runs in 2 arms against T0: form N with the default dispatch, and form T with
//! `Dispatch::Sibling` (Windows: the hook makes form N there).
//!
//! | Test | It shows |
//! |---|---|
//! | `int32_scripts_give_the_t0_results` | with and without the instruction count (a compare jumps for the `JumpIf` after it only without it), each opcode with an int32 path (`js/int32.js`), with small values, the int32 edges, overflow both ways, `>>> 0` of a negative value, shift counts past 31, and the operands that miss (doubles, -0, NaN, strings, null, undefined, a boolean, objects with a `valueOf` that gives a value or throws): the T0 result of each call |
//! | `the_inline_int32_op_is_what_runs` | the negative controls: code with another int32 tag gives another result of the arithmetic, and code with `true` and `false` changed gives the other answer of each compare. So the inline paths make the results, not the miss entry |
//! | `r11_facts_are_the_t0_facts` | rule R11: the facts records of every function after a T1 run are those after a T0 run, under feedback `full` and `ics_only`; no GC runs in a compared run |
//! | `s6_scripts_under_gc_stress` | the scripts with a GC before each allocation and the heap check after it |
//! | `r1_a_leave_at_each_offset_of_the_s6_scripts` | rule R1 in form T: a leave for T0 at each offset of each function gives the T0 result (release only: 1 run per offset) |
//!
//! Every test body runs on a worker thread with a 60 s guard (R1: 120 s).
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
use ep9_vm::{Dispatch, Feedback, Isolate};
use t1::{Plan, control_here, isolate_of, plan, seen};

/// Runs `f` on a thread with a 512 MiB stack; fails the test if it has no result after `secs`
/// seconds (the queue has no job time limit). A hung thread ends with the test process. A panic
/// in the worker is the test's panic.
fn guarded_for(secs: u64, f: impl FnOnce() + Send + 'static) {
    use std::sync::mpsc::RecvTimeoutError;
    let (tx, rx) = std::sync::mpsc::channel();
    let h = std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(move || {
            f();
            let _ = tx.send(());
        })
        .unwrap();
    match rx.recv_timeout(std::time::Duration::from_secs(secs)) {
        Ok(()) => {}
        Err(RecvTimeoutError::Timeout) => panic!("time guard: no result after {secs} s"),
        Err(RecvTimeoutError::Disconnected) => match h.join() {
            Err(p) => std::panic::resume_unwind(p),
            Ok(()) => unreachable!("the worker sends before it ends"),
        },
    }
}

fn guarded(f: impl FnOnce() + Send + 'static) {
    guarded_for(60, f);
}

/// The 2 arms: the control form and the dispatch that runs it.
const ARMS: [(Control, Dispatch); 2] = [
    (Control::Nested, Dispatch::DEFAULT),
    (Control::Threaded, Dispatch::Sibling),
];

/// The plan of the arm `control` with nothing changed: the code of the library producer (no
/// count).
fn arm(control: Control) -> Plan {
    Plan {
        control,
        count: false,
        ..Plan::default()
    }
}

/// The result of one run: the completion text or the message of the uncaught exception, the
/// facts records of every function (1 line each), and the number of GCs.
struct Run {
    text: Result<String, String>,
    facts: Vec<String>,
    gcs: u64,
}

/// Runs `src` as a script in `iso` with the hook under `p` (`None`: T0 only).
fn run(iso: &mut Isolate, src: &str, p: Option<Plan>) -> (Run, Vec<t1::Seen>) {
    let unit = ep9_frontend::compile_script_with_completion(src, ep9_frontend::Strictness::Sloppy)
        .expect("the script compiles");
    let hash = unit.content_hash();
    plan(p);
    let before = iso.gc_stats().collections;
    let text = iso
        .with_cx(|cx| {
            let v = cx.run_script(unit, "t.js")?;
            Ok(cx.display(v))
        })
        .map_err(|e: ep9_vm::Exception| e.message);
    let gcs = iso.gc_stats().collections - before;
    let offers = seen();
    plan(None);
    let facts = ep9_vm::abi::export_facts(iso, &hash).expect("the unit is loaded");
    let facts = facts
        .records()
        .map(|(k, v)| format!("{k:?} {v:?}"))
        .collect();
    (Run { text, facts, gcs }, offers)
}

/// The T0 run of `src` with `dispatch` (the same isolate form as the T1 run: each function has
/// its vector at its first call).
fn t0(src: &str, dispatch: Dispatch, feedback: Feedback) -> Run {
    run(&mut isolate_of(dispatch, feedback, false), src, None).0
}

/// Fails at the first line of `got` that is not the line of `want`.
fn same_text(got: &Result<String, String>, want: &Result<String, String>, what: &str) {
    if got == want {
        return;
    }
    if let (Ok(g), Ok(w)) = (got, want) {
        for (g, w) in g.lines().zip(w.lines()) {
            assert_eq!(g, w, "{what}: the first line that is not T0's");
        }
    }
    panic!("{what}: T1 gives {got:?}, T0 gives {want:?}");
}

/// Each function of `offers` (but the script) got code.
fn all_compiled(offers: &[t1::Seen], what: &str) {
    let functions: Vec<_> = offers.iter().filter(|s| s.function_id != 0).collect();
    assert!(!functions.is_empty(), "{what}: no function got an offer");
    for s in functions {
        assert!(s.result.is_ok(), "{what}: no code: {s:?}");
    }
}

/// The int32 script with the values `v`.
fn int32_script(v: &str) -> String {
    let src = include_str!("js/int32.js");
    assert!(src.contains("const V = VALUES;"));
    src.replace("const V = VALUES;", &format!("const V = {v};"))
}

/// Every kind of operand.
const ALL_VALUES: &str = "[0, 1, -1, 5, -7, 2147483647, -2147483648, 2147483646, -2147483647,
    1073741824, 0.5, -0, NaN, 1e10, '12', 'x', null, undefined, true,
    { valueOf() { return 9; } }, { valueOf() { throw 5; } }]";

/// The edges and 2 operands that miss.
const FEW_VALUES: &str = "[1, -2, 2147483647, -2147483648, 0.5, '7']";

/// The values for a run with `dispatch`: a debug sibling call is a real call, so a long T0 run
/// nests a native frame per instruction there.
fn values(dispatch: Dispatch) -> &'static str {
    if cfg!(debug_assertions) && dispatch == Dispatch::Sibling {
        FEW_VALUES
    } else {
        ALL_VALUES
    }
}

#[test]
fn int32_scripts_give_the_t0_results() {
    guarded(|| {
        for (control, dispatch) in ARMS {
            let src = int32_script(values(dispatch));
            let want = t0(&src, dispatch, Feedback::FULL);
            assert!(want.text.is_ok(), "T0: {:?}", want.text);
            for count in [false, true] {
                let p = Plan {
                    count,
                    ..arm(control)
                };
                let what = format!("{control:?} count {count}");
                let mut iso = isolate_of(dispatch, Feedback::FULL, false);
                let (got, offers) = run(&mut iso, &src, Some(p));
                same_text(&got.text, &want.text, &what);
                all_compiled(&offers, &what);
            }
        }
    });
}

#[test]
fn the_inline_int32_op_is_what_runs() {
    guarded(|| {
        // The text of 3 calls of `function f(a, b) { return EXPR; }`. Form N: the first call is
        // the offer and it runs in T0. Form T: the offer call enters the new code too.
        let check = |expr: &str, args: &str, real: &str, changed: &str, p: Plan| {
            let src = format!(
                "function f(a, b) {{ return {expr}; }}
                 let r = []; for (let k = 0; k < 3; k++) r.push(f({args})); r.join();"
            );
            for (control, dispatch) in ARMS {
                let what = format!("{expr} {control:?}");
                let go = |p: Plan| {
                    let mut iso = isolate_of(dispatch, Feedback::FULL, false);
                    run(&mut iso, &src, Some(Plan { control, ..p })).0.text
                };
                let same = format!("{real},{real},{real}");
                assert_eq!(go(Plan::default()), Ok(same), "{what}");
                let first = if control_here(control) == Control::Threaded {
                    changed
                } else {
                    real
                };
                let want = format!("{first},{changed},{changed}");
                assert_eq!(go(p), Ok(want), "{what}: the changed code");
            }
        };
        // The int32 tag with bit 1 set: each result that the code boxes itself has bit 1 set
        // (the operands are 2 or more, so they pass the changed tag test).
        let tag = Plan {
            tag_bits: 2,
            ..Plan::default()
        };
        for (expr, args, real, changed) in [
            ("a - b", "9, 4", "5", "7"),
            ("a - 4", "9", "5", "7"),
            ("--a", "6", "5", "7"),
            ("a ^ b", "9, 12", "5", "7"),
            ("a << 2", "9", "36", "38"),
            ("a >> 1", "9", "4", "6"),
            ("a >>> 1", "9", "4", "6"),
        ] {
            check(expr, args, real, changed, tag);
        }
        // `true` and `false` changed: each compare that the code answers itself.
        let flip = Plan {
            flip_bool: true,
            ..Plan::default()
        };
        for (op, args, real, changed) in [
            ("<", "4, 9", "true", "false"),
            (">", "9, 4", "true", "false"),
            ("<=", "4, 4", "true", "false"),
            (">=", "4, 4", "true", "false"),
            ("==", "4, 9", "false", "true"),
            ("===", "9, 9", "true", "false"),
        ] {
            check(&format!("a {op} b"), args, real, changed, flip);
        }
    });
}

#[test]
fn r11_facts_are_the_t0_facts() {
    guarded(|| {
        for feedback in [Feedback::FULL, Feedback::ICS_ONLY] {
            for (control, dispatch) in ARMS {
                let src = int32_script(FEW_VALUES);
                let what = format!("{control:?} {}", feedback.name());
                let want = t0(&src, dispatch, feedback);
                let mut iso = isolate_of(dispatch, feedback, false);
                let (got, offers) = run(&mut iso, &src, Some(arm(control)));
                all_compiled(&offers, &what);
                same_text(&got.text, &want.text, &what);
                assert_eq!(
                    (want.gcs, got.gcs),
                    (0, 0),
                    "{what}: no GC in a compared run"
                );
                assert!(!want.facts.is_empty(), "{what}: T0 has facts");
                for (g, w) in got.facts.iter().zip(&want.facts) {
                    assert_eq!(g, w, "{what}: the first record that is not T0's");
                }
                assert_eq!(got.facts.len(), want.facts.len(), "{what}");
            }
        }
    });
}

#[test]
fn s6_scripts_under_gc_stress() {
    guarded(|| {
        // 1 collection and 1 heap check per allocation: a debug build gets 2 values only.
        let src = int32_script(if cfg!(debug_assertions) {
            "[-1, 0.5]"
        } else {
            FEW_VALUES
        });
        for (control, dispatch) in ARMS {
            let what = format!("{control:?} under GC stress");
            let want = t0(&src, dispatch, Feedback::FULL);
            let mut iso = isolate_of(dispatch, Feedback::FULL, true);
            let (got, offers) = run(&mut iso, &src, Some(arm(control)));
            same_text(&got.text, &want.text, &what);
            all_compiled(&offers, &what);
            assert!(got.gcs > 0, "{what}: no GC ran");
        }
    });
}

/// Release only (the time: 1 run per offset).
#[cfg(not(debug_assertions))]
#[test]
fn r1_a_leave_at_each_offset_of_the_s6_scripts() {
    guarded_for(120, || {
        let (control, dispatch) = ARMS[1];
        let src = int32_script(FEW_VALUES);
        let want = t0(&src, dispatch, Feedback::FULL);
        let go = |p: Plan| {
            let mut iso = isolate_of(dispatch, Feedback::FULL, false);
            run(&mut iso, &src, Some(p))
        };
        let (_, offers) = go(arm(control));
        all_compiled(&offers, "R1");
        for s in offers.into_iter().filter(|s| s.function_id != 0) {
            for off in 0..s.len {
                let p = Plan {
                    only: Some(s.function_id),
                    leave_at: Some(off),
                    ..arm(control)
                };
                let what = format!("function {} with a leave at offset {off}", s.function_id);
                same_text(&go(p).0.text, &want.text, &what);
            }
        }
    });
}
