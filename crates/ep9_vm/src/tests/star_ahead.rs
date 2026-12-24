//! The `Star` that the dispatch of the instruction before it runs on x86-64 and aarch64
//! (`interp::dsl::star_ahead`).
//!
//! | Test | It proves |
//! |---|---|
//! | [`an_opcode_and_the_star_after_it_run_as_two_instructions`] | for each opcode of `star_ahead_of`, and for `GetKeyedProperty`, on fast, cold and throwing operands: the register, the accumulator and the other registers are as after the two instructions, for a local, a parameter and a register that needs a `Wide` prefix, for two `Star`s, and with no `Star` at all; every expansion gives the same answers |
//! | [`the_dispatch_runs_one_one_byte_star`] | the threaded dispatch on x86-64 and aarch64 does run the one-byte `Star` (once, also with two of them), and no `Wide` one; `GetKeyedProperty`, the match loop and the other targets never do |

use ep9_bytecode::{FeedbackSlotKind as F, FunctionBuilder, FunctionId, Register, VerifiedUnit};

use super::ic::{T, int};
use super::{Asm, config, meta, on_big_stack, unit};
use crate::frame::{HOLE, NULL, TRUE, UNDEFINED};
use crate::interp::dsl::star_count::STAR_AHEAD;
use crate::runtime::val;
use crate::{Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig, conv, object, string};

/// The opcodes that `interp::dsl::star_ahead_of` names, and one that it leaves out (`Keyed`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    CurrentContext,
    ToNumeric,
    Inc,
    Dec,
    Add,
    Sub,
    Mul,
    Keyed,
}

const OPS: [Op; 8] = [
    Op::CurrentContext,
    Op::ToNumeric,
    Op::Inc,
    Op::Dec,
    Op::Add,
    Op::Sub,
    Op::Mul,
    Op::Keyed,
];

impl Op {
    /// `interp::dsl::star_ahead_of` names it.
    fn looks_at_the_star(self) -> bool {
        self != Op::Keyed
    }

    /// The value is one that a script can hold and that is the same in each run.
    fn is_value(self) -> bool {
        self != Op::CurrentContext
    }

    /// The opcode, with the parameter `a` as its register operand and `b` in the accumulator.
    fn emit(self, f: &mut FunctionBuilder) {
        let (a, b) = (f.parameter(0), f.parameter(1));
        match self {
            Op::CurrentContext => {
                f.lda_current_context();
            }
            Op::Keyed => {
                let s = f.feedback_slot(F::LoadKeyed);
                f.ldar(b).get_keyed_property(a, s);
            }
            _ => {
                let s = f.feedback_slot(F::BinaryOp);
                f.ldar(b);
                match self {
                    Op::ToNumeric => f.to_numeric(s),
                    Op::Inc => f.inc(s),
                    Op::Dec => f.dec(s),
                    Op::Add => f.add(a, s),
                    Op::Sub => f.sub(a, s),
                    _ => f.mul(a, s),
                };
            }
        }
    }
}

/// The register of the `Star`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dst {
    Local,
    Parameter,
    Wide,
}

/// What follows the opcode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Then {
    /// `Return`.
    Return,
    /// `Star d; Return`: the accumulator is kept.
    Kept(Dst),
    /// `Star d; LdaZero; Ldar d; Return`.
    Stored(Dst),
    /// `Star d; TestReferenceEqual d; Return`.
    Same(Dst),
    /// `Star d; Ldar other; Return`: 7, as before the opcode.
    Other(Dst),
    /// `Star r; Star other; LdaZero; Ldar other; Return`.
    Twice,
}

const THENS: [Then; 14] = [
    Then::Return,
    Then::Kept(Dst::Local),
    Then::Kept(Dst::Parameter),
    Then::Kept(Dst::Wide),
    Then::Stored(Dst::Local),
    Then::Stored(Dst::Parameter),
    Then::Stored(Dst::Wide),
    Then::Same(Dst::Local),
    Then::Same(Dst::Parameter),
    Then::Same(Dst::Wide),
    Then::Other(Dst::Local),
    Then::Other(Dst::Parameter),
    Then::Other(Dst::Wide),
    Then::Twice,
];

fn function(i: usize, op: Op, then: Then) -> FunctionBuilder {
    let mut f = FunctionBuilder::new(meta(&format!("f{i}"), 2, 0, 0, 0));
    let (local, other) = (f.new_register(), f.new_register());
    let wide = f.new_register_list(200);
    let reg = |f: &FunctionBuilder, d: Dst| -> Register {
        match d {
            Dst::Local => local,
            Dst::Parameter => f.parameter(0),
            Dst::Wide => Register::local(wide.first().local_index().unwrap() + 190),
        }
    };
    f.lda_smi(7).star(other);
    op.emit(&mut f);
    match then {
        Then::Return => {}
        Then::Kept(d) => {
            let d = reg(&f, d);
            f.star(d);
        }
        Then::Stored(d) => {
            let d = reg(&f, d);
            f.star(d).lda_zero().ldar(d);
        }
        Then::Same(d) => {
            let d = reg(&f, d);
            f.star(d).test_reference_equal(d);
        }
        Then::Other(d) => {
            let d = reg(&f, d);
            f.star(d).ldar(other);
        }
        Then::Twice => {
            f.star(local).star(other).lda_zero().ldar(other);
        }
    }
    f.return_();
    f
}

/// `f<i>` = `cases()[i]`.
fn cases() -> Vec<(Op, Then)> {
    OPS.into_iter()
        .flat_map(|o| THENS.map(|t| (o, t)))
        .collect()
}

fn program() -> VerifiedUnit {
    let cases = cases();
    let mut s = Asm::script(0);
    for i in 0..cases.len() {
        let k = s.b.function_constant(FunctionId(i as u32 + 1));
        s.b.create_closure(k, s.closure, 0);
        s.sta_global(&format!("f{i}"));
    }
    s.b.lda_undefined().return_();
    let mut all = vec![s.finish()];
    for (i, (op, then)) in cases.into_iter().enumerate() {
        all.push(function(i, op, then).finish().unwrap());
    }
    unit("", all)
}

fn load(d: Dispatch, stress: bool, exec: ExecOptions, u: VerifiedUnit) -> T {
    let c = IsolateConfig {
        feedback_threshold: 0,
        ..config(d, stress)
    };
    let mut iso = Isolate::new_with(c, exec).unwrap();
    iso.with_cx_checkpoint(|cx| cx.run_script(u, "star_ahead.js").map(|_| ()))
        .unwrap();
    T { iso }
}

fn same(a: u64, b: u64) -> bool {
    a == b || conv::strict_equals(a, b)
}

#[test]
fn an_opcode_and_the_star_after_it_run_as_two_instructions() {
    let u = program();
    let modes = [
        ExecOptions::jitless(),
        ExecOptions::jitless().feedback(Feedback::FULL),
    ];
    for &d in Dispatch::ALL {
        for (m, exec) in modes.into_iter().enumerate() {
            for stress in [false, true] {
                // GC stress is slow: once, in the threaded dispatch.
                if stress && (m != 0 || d == Dispatch::Match) {
                    continue;
                }
                let u = u.clone();
                on_big_stack(move || {
                    let mut t = load(d, stress, exec, u);
                    let s = string::new_string(t.rt(), "xy");
                    let hs = t.keep(s);
                    let o = object::new_plain_object(t.rt());
                    let ho = t.keep(o);
                    let y = crate::symbol::new_symbol(t.rt(), UNDEFINED);
                    let hy = t.keep(y);
                    let cases = cases();
                    // Numbers (also past int32), then a string, an object, no property at all
                    // (`null[k]` throws) and a Symbol (no Number: the arithmetic throws).
                    // Under GC stress (slow): the first numbers, and an object with a string.
                    let pairs: &[usize] = if stress {
                        &[0, 5]
                    } else {
                        &[0, 1, 2, 3, 4, 5, 6, 7]
                    };
                    for &pair in pairs {
                        let (s, o, y) = (
                            t.rt().heap.global(hs).to_bits(),
                            t.rt().heap.global(ho).to_bits(),
                            t.rt().heap.global(hy).to_bits(),
                        );
                        let (a, b) = [
                            (int(1), int(2)),
                            (int(i32::MAX), int(i32::MAX)),
                            (int(i32::MIN), int(i32::MIN)),
                            (val_of(0.5), val_of(-1.5)),
                            (s, int(1)),
                            (o, s),
                            (NULL, int(0)),
                            (int(3), y),
                        ][pair];
                        // The answer of the opcode alone.
                        let mut alone = Ok(HOLE);
                        for (i, &(op, then)) in cases.iter().enumerate() {
                            let label =
                                format!("{} {exec:?} {stress} {op:?} {then:?} {pair}", d.name());
                            for _ in 0..if stress { 1 } else { 3 } {
                                let got = t.call(i, a, b).map_err(|e| e.constructor);
                                if then == Then::Return {
                                    alone = got;
                                    continue;
                                }
                                let want = match (&alone, then) {
                                    (Err(e), _) => Err(e.clone()),
                                    (_, Then::Same(_)) => Ok(TRUE),
                                    (_, Then::Other(_)) => Ok(int(7)),
                                    (Ok(v), _) => Ok(*v),
                                };
                                match (got, want) {
                                    (Ok(g), Ok(w)) => {
                                        let fresh = !op.is_value()
                                            && !matches!(then, Then::Same(_) | Then::Other(_));
                                        assert!(
                                            fresh || nan(g, w) || same(g, w),
                                            "{label}: {g:#x} {w:#x}"
                                        );
                                    }
                                    (g, w) => assert_eq!(g, w, "{label}"),
                                }
                            }
                        }
                    }
                });
            }
        }
    }
}

fn val_of(d: f64) -> u64 {
    ep9_value::Value::double(d).to_bits()
}

fn nan(a: u64, b: u64) -> bool {
    let n = |v: u64| val(v).as_number().is_some_and(f64::is_nan);
    n(a) && n(b)
}

#[test]
fn the_dispatch_runs_one_one_byte_star() {
    let u = program();
    for &d in Dispatch::ALL {
        let u = u.clone();
        on_big_stack(move || {
            let mut t = load(d, false, ExecOptions::jitless(), u);
            let arr = object::new_array(t.rt(), 4);
            for i in 0..2 {
                object::array_set(t.rt(), arr, i, int(i as i32 + 5));
            }
            let ha = t.keep(arr);
            for (i, (op, then)) in cases().into_iter().enumerate() {
                let mut runs = 0;
                for _ in 0..4 {
                    let a = if op == Op::Keyed {
                        t.rt().heap.global(ha).to_bits()
                    } else {
                        int(1)
                    };
                    let before = STAR_AHEAD.with(|n| n.get());
                    t.ok(i, a, int(1));
                    runs = STAR_AHEAD.with(|n| n.get()) - before;
                }
                let one_byte = !matches!(
                    then,
                    Then::Return
                        | Then::Kept(Dst::Wide)
                        | Then::Stored(Dst::Wide)
                        | Then::Same(Dst::Wide)
                        | Then::Other(Dst::Wide)
                );
                let threaded = cfg!(any(
                    target_arch = "x86_64",
                    all(target_arch = "aarch64", not(no_tail_calls))
                )) && d != Dispatch::Match;
                let want = u32::from(threaded && op.looks_at_the_star() && one_byte);
                assert_eq!(runs, want, "{} {op:?} {then:?}", d.name());
            }
        });
    }
}
