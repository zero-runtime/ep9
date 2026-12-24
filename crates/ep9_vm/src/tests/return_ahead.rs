//! The `Return` that the dispatch of `LdaUndefined` and of another `Return` runs
//! (`interp::dsl::return_ahead`).
//!
//! | Test | It proves |
//! |---|---|
//! | [`a_return_after_a_return_goes_on_in_the_right_frame`] | a chain of calls whose callers return at once, on each expansion, with and without GC stress: the result, the registers and the accumulator of each caller that goes on, a caller in a loop, a jump over the `Return`, an exception below the chain; the threaded handlers of x86-64 do run the `Return` themselves, the match loop and other targets never do |

use ep9_bytecode::{FeedbackSlotKind as F, FunctionBuilder, FunctionId, VerifiedUnit};

use super::ic::{T, int};
use super::{Asm, config, meta, on_big_stack, unit};
use crate::frame::{NULL, TRUE, UNDEFINED, int32_bits};
use crate::interp::dsl::star_count::RETURN_AHEAD;
use crate::{Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig};

/// The functions `f<i>(a, b)`. `Call(i)` ends in `return f<i>(a, b)`.
#[derive(Clone, Copy, Debug)]
enum Body {
    /// `return undefined`: `LdaUndefined; Return`.
    Undefined,
    /// `return a`.
    A,
    /// `throw b`.
    Throw,
    /// `return f<i>(a, b)`: `CallUndefinedReceiver2; Return`.
    Call(usize),
    /// `x = 7; y = f<i>(a, b); return x + (y === undefined ? 100 : y)`: the frame goes on after the
    /// chain.
    GoesOn(usize),
    /// `if (a) return f<i>(a, b); return undefined`.
    Jump(usize),
    /// `for (n = 0; n < 5; n++) f<i>(a, b); return n`.
    Loop(usize),
}

/// The functions, and what `f<i>(4, 1)` gives (`None`: it throws 1) and how many `Return`s the
/// threaded handlers run ahead on x86-64.
const FUNCTIONS: [(Body, Option<u64>, u32); 12] = [
    (Body::Undefined, Some(UNDEFINED), 1),
    (Body::A, Some(int32_bits(4)), 0),
    (Body::Throw, None, 0),
    // The `Return` of `f0` is run by its `LdaUndefined`, the one of `f3` by its own handler.
    (Body::Call(0), Some(UNDEFINED), 1),
    // f0 by LdaUndefined, f3 by its handler, f4 by f3.
    (Body::Call(3), Some(UNDEFINED), 2),
    // f0 by LdaUndefined, f3, f4 by f3, f5.
    (Body::Call(4), Some(UNDEFINED), 2),
    // f1 by its handler, which runs f6.
    (Body::Call(1), Some(int32_bits(4)), 1),
    // The same 2 of f5, then the frame goes on.
    (Body::GoesOn(5), Some(int32_bits(107)), 2),
    // f1 runs f6; the frame goes on.
    (Body::GoesOn(6), Some(int32_bits(11)), 1),
    (Body::Jump(4), Some(UNDEFINED), 2),
    (Body::Loop(4), Some(int32_bits(5)), 10),
    (Body::Call(2), None, 0),
];

fn function(i: usize, body: Body) -> FunctionBuilder {
    let mut f = FunctionBuilder::new(meta(&format!("f{i}"), 2, 0, 0, 0));
    let (a, b) = (f.parameter(0), f.parameter(1));
    let (callee, x, y) = (f.new_register(), f.new_register(), f.new_register());
    let args = f.new_register_list(2);
    let call = |f: &mut FunctionBuilder, i: usize| {
        let k = f.string_constant(format!("f{i}").as_str());
        let (load, call) = (f.feedback_slot(F::LoadGlobal), f.feedback_slot(F::Call));
        f.lda_global(k, load).star(callee);
        f.ldar(a).star(args.get(0)).ldar(b).star(args.get(1));
        f.call_undefined_receiver2(callee, args.get(0), args.get(1), call);
    };
    match body {
        Body::Undefined => {
            f.lda_undefined().return_();
        }
        Body::A => {
            f.ldar(a).return_();
        }
        Body::Throw => {
            f.ldar(b).throw();
        }
        Body::Call(i) => {
            call(&mut f, i);
            f.return_();
        }
        Body::GoesOn(i) => {
            let s = f.feedback_slot(F::BinaryOp);
            let (no, add) = (f.new_label(), f.new_label());
            f.lda_smi(7).star(x);
            call(&mut f, i);
            f.star(y).jump_if_undefined(no).ldar(y).jump(add);
            f.bind(no);
            f.lda_smi(100);
            f.bind(add);
            f.add(x, s).return_();
        }
        Body::Jump(i) => {
            let no = f.new_label();
            f.ldar(a).jump_if_to_boolean_false(no);
            call(&mut f, i);
            f.return_();
            f.bind(no);
            f.lda_undefined().return_();
        }
        Body::Loop(i) => {
            let (test, inc, poll) = (
                f.feedback_slot(F::CompareOp),
                f.feedback_slot(F::BinaryOp),
                f.feedback_slot(F::JumpLoop),
            );
            let (head, done) = (f.new_label(), f.new_label());
            f.lda_zero().star(x);
            f.bind(head);
            f.lda_smi(5).test_equal_strict(x, test).jump_if_true(done);
            call(&mut f, i);
            f.ldar(x).inc(inc).star(x).jump_loop(head, 0, poll);
            f.bind(done);
            f.ldar(x).return_();
        }
    }
    f
}

/// `f<i>` = `FUNCTIONS[i]`.
fn program() -> VerifiedUnit {
    let mut s = Asm::script(0);
    for i in 0..FUNCTIONS.len() {
        let k = s.b.function_constant(FunctionId(i as u32 + 1));
        s.b.create_closure(k, s.closure, 0);
        s.sta_global(&format!("f{i}"));
    }
    s.b.lda_undefined().return_();
    let mut all = vec![s.finish()];
    for (i, &(body, ..)) in FUNCTIONS.iter().enumerate() {
        all.push(function(i, body).finish().unwrap());
    }
    unit("", all)
}

#[test]
fn a_return_after_a_return_goes_on_in_the_right_frame() {
    let u = program();
    for &d in Dispatch::ALL {
        for exec in [
            ExecOptions::jitless(),
            ExecOptions::jitless().feedback(Feedback::FULL),
        ] {
            for stress in [false, true] {
                let u = u.clone();
                on_big_stack(move || {
                    let c = IsolateConfig {
                        feedback_threshold: 0,
                        ..config(d, stress)
                    };
                    let mut iso = Isolate::new_with(c, exec).unwrap();
                    iso.with_cx_checkpoint(|cx| cx.run_script(u, "return_ahead.js").map(|_| ()))
                        .unwrap();
                    let mut t = T { iso };
                    for round in 0..3 {
                        for (i, (body, want, ahead)) in FUNCTIONS.into_iter().enumerate() {
                            RETURN_AHEAD.with(|n| n.set(0));
                            let got = t.call(i, int(4), int(1)).ok();
                            let label =
                                format!("{} {exec:?} {stress} {round} f{i} {body:?}", d.name());
                            assert_eq!(got, want, "{label}");
                            let n = RETURN_AHEAD.with(|n| n.get());
                            let threaded = d != Dispatch::Match && cfg!(target_arch = "x86_64");
                            assert_eq!(n, if threaded { ahead } else { 0 }, "{label}: ahead");
                        }
                        // The way round the `Return`.
                        assert_eq!(t.ok(9, NULL, TRUE), UNDEFINED);
                    }
                });
            }
        }
    }
}
