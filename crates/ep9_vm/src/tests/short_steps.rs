//! Two first steps of T0: an int32 compare with the branch after it (`interp::dsl::int_branch`) and an
//! element of an Array (`interp::load_short`).
//!
//! | Test | It proves |
//! |---|---|
//! | [`an_int32_compare_takes_the_branch_after_it`] | the 4 relational tests with a `JumpIfFalse` next: each arm for int32s at the ends of their range, and the general path for doubles, strings and an int32 with a double; the threaded dispatch runs the step for two int32s only; every expansion gives the same answers |
//! | [`an_array_element_is_read_in_one_step`] | `a[k]` for int32 and double elements, holes, a negative key, a key at the length and past the capacity, a double key, and receivers that are no Array: the answer of the match loop, and the step runs for present elements only |
//! | [`the_element_step_tests_the_length`] | a slot past `length` that holds a value (no code of the VM leaves one there) is no element |

use ep9_bytecode::{FeedbackSlotKind as F, FunctionBuilder, FunctionId, VerifiedUnit};

use super::ic::int;
use super::{Asm, config, meta, on_big_stack, unit};
use crate::frame::UNDEFINED;
use crate::interp::dsl::star_count::{ELEMENT, INT_BRANCH};
use crate::runtime::val;
use crate::{Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig, object, string};

/// `f0` to `f3`: `(a, b) => a REL b ? 1 : 2` for `<`, `>`, `<=`, `>=`; `f4`: `(a, b) => a[b]`.
const KEYED: usize = 4;

fn function(i: usize) -> FunctionBuilder {
    let mut f = FunctionBuilder::new(meta(&format!("f{i}"), 2, 0, 0, 0));
    let (a, b) = (f.parameter(0), f.parameter(1));
    if i == KEYED {
        let s = f.feedback_slot(F::LoadKeyed);
        f.ldar(b).get_keyed_property(a, s).return_();
        return f;
    }
    let s = f.feedback_slot(F::CompareOp);
    f.ldar(b);
    match i {
        0 => f.test_less_than(a, s),
        1 => f.test_greater_than(a, s),
        2 => f.test_less_than_or_equal(a, s),
        _ => f.test_greater_than_or_equal(a, s),
    };
    let no = f.new_label();
    f.jump_if_false(no).lda_smi(1).return_();
    f.bind(no);
    f.lda_smi(2).return_();
    f
}

fn program() -> VerifiedUnit {
    let mut s = Asm::script(0);
    for i in 0..=KEYED {
        let k = s.b.function_constant(FunctionId(i as u32 + 1));
        s.b.create_closure(k, s.closure, 0);
        s.sta_global(&format!("f{i}"));
    }
    s.b.lda_undefined().return_();
    let mut all = vec![s.finish()];
    all.extend((0..=KEYED).map(|i| function(i).finish().unwrap()));
    unit("", all)
}

fn load(d: Dispatch, exec: ExecOptions) -> Isolate {
    let c = IsolateConfig {
        feedback_threshold: 0,
        ..config(d, false)
    };
    let mut iso = Isolate::new_with(c, exec).unwrap();
    iso.with_cx_checkpoint(|cx| cx.run_script(program(), "steps.js").map(|_| ()))
        .unwrap();
    iso
}

/// `f<i>(a, b)`, and how often the two steps ran: compares, elements.
fn run(iso: &mut Isolate, i: usize, a: u64, b: u64) -> (u64, (u32, u32)) {
    let count = || (INT_BRANCH.with(|n| n.get()), ELEMENT.with(|n| n.get()));
    let f = iso.global_raw(&format!("f{i}")).unwrap();
    let before = count();
    let v = iso.call_raw(f, val(UNDEFINED), &[val(a), val(b)]).unwrap();
    let after = count();
    (v.to_bits(), (after.0 - before.0, after.1 - before.1))
}

fn double(d: f64) -> u64 {
    ep9_value::Value::double(d).to_bits()
}

/// The build has the steps under `d`.
fn has_steps(d: Dispatch) -> bool {
    !cfg!(no_tail_calls) && d != Dispatch::Match
}

#[test]
fn an_int32_compare_takes_the_branch_after_it() {
    const INTS: [i32; 7] = [i32::MIN, -1, 0, 1, 2, i32::MAX - 1, i32::MAX];
    for &d in Dispatch::ALL {
        for full in [false, true] {
            on_big_stack(move || {
                let exec = ExecOptions::jitless();
                let exec = if full {
                    exec.feedback(Feedback::FULL)
                } else {
                    exec
                };
                let mut iso = load(d, exec);
                let answer = |i: usize, o: core::cmp::Ordering| {
                    int(if [o.is_lt(), o.is_gt(), o.is_le(), o.is_ge()][i] {
                        1
                    } else {
                        2
                    })
                };
                for i in 0..KEYED {
                    for a in INTS {
                        for b in INTS {
                            let label = format!("{} full {full} f{i} {a} {b}", d.name());
                            // The first call makes the vector.
                            run(&mut iso, i, int(a), int(b));
                            let (v, (steps, _)) = run(&mut iso, i, int(a), int(b));
                            assert_eq!(v, answer(i, a.cmp(&b)), "{label}");
                            assert_eq!(steps, u32::from(has_steps(d)), "{label}");
                        }
                    }
                    let s = string::new_string(&iso.rt, "1");
                    for (a, b, o) in [
                        (double(0.5), double(1.5), core::cmp::Ordering::Less),
                        (int(1), double(0.5), core::cmp::Ordering::Greater),
                        (double(-0.5), int(0), core::cmp::Ordering::Less),
                        (s, int(1), core::cmp::Ordering::Equal),
                        (int(2), s, core::cmp::Ordering::Greater),
                    ] {
                        let (v, (steps, _)) = run(&mut iso, i, a, b);
                        assert_eq!(v, answer(i, o), "{} f{i} {a:#x} {b:#x}", d.name());
                        assert_eq!(steps, 0, "{} f{i} {a:#x} {b:#x}", d.name());
                    }
                }
            });
        }
    }
}

/// An Array with the elements 0 to 2 (`values`), a hole at 3, the element 4, and more capacity.
fn array(iso: &Isolate, values: [u64; 4]) -> u64 {
    let a = object::new_array(&iso.rt, 8);
    for (i, v) in [0, 1, 2, 4].into_iter().zip(values) {
        assert!(object::array_set(&iso.rt, a, i, v));
    }
    a
}

#[test]
fn an_array_element_is_read_in_one_step() {
    let ints = [int(5), int(-6), int(7), int(8)];
    let doubles = [double(0.5), double(1.5), int(2), double(-3.5)];
    for &d in Dispatch::ALL {
        for full in [false, true] {
            on_big_stack(move || {
                let exec = ExecOptions::jitless();
                let exec = if full {
                    exec.feedback(Feedback::FULL)
                } else {
                    exec
                };
                let mut iso = load(d, exec);
                for values in [ints, doubles] {
                    let a = array(&iso, values);
                    for (key, want) in [
                        (int(0), Some(values[0])),
                        (int(1), Some(values[1])),
                        (int(2), Some(values[2])),
                        (int(3), None),
                        (int(4), Some(values[3])),
                        (int(5), None),
                        (int(8), None),
                        (int(i32::MAX), None),
                        (int(-1), None),
                        (int(i32::MIN), None),
                    ] {
                        run(&mut iso, KEYED, a, key);
                        let (v, (_, steps)) = run(&mut iso, KEYED, a, key);
                        let label = format!("{} full {full} {key:#x}", d.name());
                        assert_eq!(v, want.unwrap_or(UNDEFINED), "{label}");
                        // The tables with the records read an element in the general path.
                        let step = has_steps(d) && !full && want.is_some();
                        assert_eq!(steps, u32::from(step), "{label}");
                    }
                    // A double key, and receivers that are no Array.
                    let s = string::new_string(&iso.rt, "xy");
                    let o = object::new_plain_object(&iso.rt);
                    object::element_set(&iso.rt, o, 1, int(9));
                    let empty = object::new_array(&iso.rt, 0);
                    for (r, key, want) in [
                        (a, double(1.5), UNDEFINED),
                        (o, int(1), int(9)),
                        (empty, int(0), UNDEFINED),
                        (int(1), int(0), UNDEFINED),
                        (s, int(2), UNDEFINED),
                    ] {
                        let (v, (_, steps)) = run(&mut iso, KEYED, r, key);
                        assert_eq!((v, steps), (want, 0), "{} {r:#x} {key:#x}", d.name());
                    }
                }
                iso.collect_garbage();
                iso.verify_heap().unwrap();
            });
        }
    }
}

#[test]
fn the_element_step_tests_the_length() {
    use crate::interp::load_short::element;
    on_big_stack(|| {
        let iso = load(Dispatch::DEFAULT, ExecOptions::jitless());
        for values in [[int(1); 4], [double(1.5); 4]] {
            let a = array(&iso, values);
            assert_eq!(element(a, int(2)), Some(values[2]));
            // The raw write of the length: the slots keep their values.
            object::set_array_len(&iso.rt, a, 2);
            assert_eq!(element(a, int(1)), Some(values[1]));
            for i in [2, 4] {
                assert_eq!(element(a, int(i)), None, "{i}");
                assert_eq!(object::array_get(a, i as u32), None, "{i}");
            }
        }
    });
}
