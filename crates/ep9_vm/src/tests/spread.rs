//! The direct paths of a spread call and a construct (SPREAD-IN-PLACE, CALL-SPREAD 2,
//! CONSTRUCT-DIRECT), of a rest array (REST-DIRECT) and of a closure (CLOSURE-DIRECT): each gives
//! what the general path gives, and the counters say which calls took it.

use ep9_bytecode::{FeedbackSlotKind, FunctionId, FunctionKind, VerifiedUnit};

use super::{Asm, config, isolate, meta, on_big_stack, take_output, unit};
use crate::frame::int32_bits;
use crate::interp::slow::{CLOSURES_DIRECT, DIRECT_FRAMES, RESTS_DIRECT, SPREADS_IN_PLACE};
use crate::object::{self, cell, fun, obj, rd};
use crate::{Args, Cx, Dispatch, JsResult, Local, elements, shape};

/// What stands between the `CreateArrayFromIterable` of `f(...arr)` and the call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Between {
    /// `Star r`.
    Star,
    /// `Star r`, then a `Mov` of another register.
    Mov,
    /// `Star r`, then an instruction that is not in the list of `feeds_spread`.
    Other,
    /// `Star r`, then `Star t`: a second use of the result.
    SecondUse,
    /// The call is a `Wide` one (its feedback slot is above 255).
    Wide,
    /// The callee is a host function.
    Host,
    /// `new f(...arr)`.
    New,
    /// `new f(...arr)` with a `Wide` construct.
    WideNew,
}

/// `print(f(...arr))` or `print(new f(...arr).x)`, for `function f(a, b) { this.x = a + b;
/// return this.x }` and the global `arr` (or the host function `sum` in place of `f`).
fn spread_unit(what: Between) -> VerifiedUnit {
    let mut f = Asm::new(meta("f", 2, 0, 0, 0));
    let (a, b, this) = (f.b.parameter(0), f.b.parameter(1), f.b.receiver());
    f.b.ldar(b).add(a, f.bin);
    f.set_named(this, "x");
    f.b.return_();
    let mut s = Asm::script(0);
    let l = s.b.new_register_list(2);
    let (t, u) = (s.b.new_register(), s.b.new_register());
    let wide = matches!(what, Between::Wide | Between::WideNew);
    let slot = if wide {
        for _ in 0..300 {
            s.b.feedback_slot(FeedbackSlotKind::Call);
        }
        s.b.feedback_slot(FeedbackSlotKind::Call)
    } else {
        s.call
    };
    if what == Between::Host {
        s.lda_global("sum");
    } else {
        let k = s.b.function_constant(FunctionId(1));
        s.b.create_closure(k, s.closure, 0);
    }
    let callee = s.f;
    s.b.star(callee).lda_undefined().star(l.get(0)).star(t);
    s.lda_global("arr");
    let new = matches!(what, Between::New | Between::WideNew);
    s.b.create_array_from_iterable().star(l.get(1));
    match what {
        Between::Mov => {
            s.b.mov(t, l.get(0));
        }
        Between::Other => {
            s.b.lda_smi(5).star(t);
        }
        Between::SecondUse => {
            s.b.mov(l.get(1), u);
        }
        _ => {}
    }
    if new {
        s.b.ldar(callee);
        let list = ep9_bytecode::RegisterList::new(l.get(1).local_index().unwrap(), 1);
        s.b.construct_with_spread(callee, list, 1, slot).star(t);
        s.get_named(t, "x");
    } else {
        s.b.call_with_spread(callee, l, 2, slot);
    }
    s.print_acc();
    s.b.lda_undefined().return_();
    if what == Between::Host {
        unit("", vec![s.finish()])
    } else {
        unit("", vec![s.finish(), f.finish()])
    }
}

/// `sum(a, b)`: a + b.
fn sum<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = |i| args.get(i).as_int32().unwrap_or(0);
    Ok(Local::int32(n(0) + n(1)))
}

/// Runs [`spread_unit`] with `arr = [3, 4]`: (the output, the operands in place, the direct
/// call frames, the direct construct frames).
fn run_spread(what: Between, d: Dispatch, stress: bool, on: bool) -> (Vec<String>, [u32; 3]) {
    on_big_stack(move || {
        let mut iso = isolate(config(d, stress));
        iso.register_host_function("sum", 2, sum);
        take_output();
        iso.with_cx_checkpoint(|cx| {
            cx.set_human_fast_paths(on);
            let g = cx.global();
            let arr = cx.create_array_from_list(&[Local::int32(3), Local::int32(4)])?;
            cx.set(g, "arr", arr, true)?;
            SPREADS_IN_PLACE.set(0);
            DIRECT_FRAMES.with(|h| h.iter().for_each(|c| c.set(0)));
            cx.run_script(spread_unit(what), "spread.js").map(|_| ())
        })
        .unwrap();
        let direct = DIRECT_FRAMES.with(|h| [h[0].get(), h[1].get()]);
        let counts = [SPREADS_IN_PLACE.get(), direct[0], direct[1]];
        iso.collect_garbage();
        iso.verify_heap().unwrap();
        let _ = iso.with_cx(|cx| {
            cx.set_human_fast_paths(true);
            Ok(())
        });
        (take_output(), counts)
    })
}

/// A spread operand that only its call reads is the Array itself; any other use of the result
/// makes a copy. A bytecode callee gets its frame from the registers and that Array (a `Wide`
/// call too, a `Wide` construct takes the general path). With the fast paths off nothing is
/// counted, and the output is the same.
#[test]
fn a_spread_operand_is_read_in_place_when_only_the_call_reads_it() {
    for (what, want) in [
        (Between::Star, [1, 1, 0]),
        (Between::Mov, [1, 1, 0]),
        (Between::Other, [0, 1, 0]),
        (Between::SecondUse, [0, 1, 0]),
        (Between::Wide, [1, 1, 0]),
        (Between::Host, [1, 0, 0]),
        (Between::New, [1, 0, 1]),
        (Between::WideNew, [1, 0, 0]),
    ] {
        for &d in Dispatch::ALL {
            let label = format!("{what:?} {}", d.name());
            for stress in [false, true] {
                let on = run_spread(what, d, stress, true);
                assert_eq!(on.0, ["7"], "{label} stress={stress}");
                assert_eq!(on.1, want, "{label} stress={stress}");
            }
            let off = run_spread(what, d, false, false);
            assert_eq!(off.0, ["7"], "{label} off");
            assert_eq!(off.1, [0; 3], "{label} off");
        }
    }
}

/// `function rest(a, ...r) { return r; }`, as a closure.
fn rest_unit() -> VerifiedUnit {
    let mut f = Asm::new(meta("rest", 1, 0, 0, 0));
    f.b.create_rest_parameter().return_();
    let mut s = Asm::script(0);
    let k = s.b.function_constant(FunctionId(1));
    s.b.create_closure(k, s.closure, 0).return_();
    unit("", vec![s.finish(), f.finish()])
}

/// The rest array has the shape, the length and the elements of a list built one element at a
/// time, for each elements kind and with no argument, one argument (the named one) and more.
/// Only a list of doubles is built one element at a time.
#[test]
fn a_rest_array_is_the_array_of_its_arguments() {
    for stress in [false, true] {
        let mut iso = isolate(config(Dispatch::ALL[0], stress));
        iso.with_cx(|cx| {
            let rest = cx.run_script(rest_unit(), "rest.js")?;
            let (i, n) = (Local::int32(1), Local::number(1.5));
            let (o, s) = (cx.new_object().value(), cx.new_string("s")?.value());
            let undef = Local::undefined();
            // Each list is on the native stack with the named argument before it.
            let calls: &[&[Local<'_>]] = &[
                &[o],
                &[o, i],
                &[o, i, i, i],
                &[o, n],
                &[o, i, n, i],
                &[o, n, i],
                &[o, o],
                &[o, i, s],
                &[o, n, o, i],
                &[o, i, n, undef, s, n, i],
            ];
            assert_eq!(
                object::array_len(cx.call(rest, undef, &[])?.bits()),
                0,
                "no argument at all"
            );
            for (k, args) in calls.iter().enumerate() {
                RESTS_DIRECT.set(0);
                let r = cx.call(rest, undef, args)?;
                let double = elements::kind_of(r.bits()) == elements::kind::PACKED_DOUBLE;
                assert_eq!(RESTS_DIRECT.get(), u32::from(!double), "list {k}");
                let list = &args[1..];
                let want = cx.create_array_from_list(&[])?;
                for (j, v) in list.iter().enumerate() {
                    cx.set(want, &*j.to_string(), *v, true)?;
                }
                let (rb, wb) = (r.bits(), want.bits());
                assert_eq!(shape::shape_of(rb), shape::shape_of(wb), "list {k}");
                assert_eq!(object::array_len(rb) as usize, list.len(), "list {k}");
                let ra = r.as_object().unwrap();
                for (j, v) in list.iter().enumerate() {
                    let e = cx.get(ra, &*j.to_string())?;
                    assert_eq!(e.bits(), v.bits(), "list {k} element {j}");
                }
                // It grows as any array does.
                cx.set(ra, &*list.len().to_string(), s, true)?;
                assert_eq!(object::array_len(rb) as usize, list.len() + 1, "list {k}");
            }
            Ok(())
        })
        .unwrap();
        iso.collect_garbage();
        iso.verify_heap().unwrap();
    }
}

/// `CreateClosure` of each function kind gives the object of `object::new_function`: the shape,
/// the FunctionInfo, the context, the realm, no home object, `length` and `name`.
#[test]
fn a_closure_is_the_function_of_new_function() {
    fn make(kind: FunctionKind, name: bool) -> VerifiedUnit {
        let mut m = meta("named", 3, 0, 0, 0);
        m.kind = kind;
        m.length = 2;
        if !name {
            m.name = None;
        }
        let mut f = Asm::new(m);
        f.b.lda_undefined().return_();
        let mut s = Asm::script(0);
        let k = s.b.function_constant(FunctionId(1));
        s.b.create_closure(k, s.closure, 0).return_();
        unit("", vec![s.finish(), f.finish()])
    }
    for stress in [false, true] {
        let mut iso = isolate(config(Dispatch::ALL[0], stress));
        for kind in [
            FunctionKind::Normal,
            FunctionKind::Method,
            FunctionKind::Getter,
            FunctionKind::ClassConstructor,
        ] {
            for named in [true, false] {
                iso.with_cx(|cx| {
                    let label = format!("{kind:?} named={named} stress={stress}");
                    CLOSURES_DIRECT.set(0);
                    let f = cx.run_script(make(kind, named), "closure.js")?;
                    assert_eq!(CLOSURES_DIRECT.get(), 1, "{label}");
                    let (f, rt) = (f.bits(), cx.inner().rt());
                    let g = object::new_function(
                        rt,
                        object::function_info(f),
                        object::function_context(f),
                    );
                    assert_eq!(shape::shape_of(f), shape::shape_of(g), "{label}");
                    let slots = obj::FIXED + 8 * fun::FIXED;
                    for at in [
                        obj::SLOTS,
                        obj::ELEMENTS,
                        fun::INFO,
                        fun::CONTEXT,
                        fun::HOME,
                    ]
                    .into_iter()
                    .chain([fun::REALM, slots, slots + 8])
                    {
                        assert_eq!(rd(cell(f), at), rd(cell(g), at), "{label} +{at}");
                    }
                    assert_eq!(rd(cell(f), slots), int32_bits(2), "{label}");
                    Ok(())
                })
                .unwrap();
            }
        }
        iso.collect_garbage();
        iso.verify_heap().unwrap();
    }
}
