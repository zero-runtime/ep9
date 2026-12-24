//! The short call path of T0 (`interp::call_short`): each form of the `Call*` opcodes, each callee,
//! and each way out of the path.
//!
//! | Test | It proves |
//! |---|---|
//! | [`each_form_enters_the_callee_as_the_match_loop`] | 9 opcodes (lists of 0 to 4 arguments), strict and sloppy callees of 0 to 4 parameters, 4 receivers: `this`, each parameter, `arguments`, a register that nobody wrote and the result, and which of the paths ran |
//! | [`a_callee_without_a_vector_counts_its_calls`] | the call word sends calls to the general path until the function has its vector, in the same call as the match loop |
//! | [`the_last_budget_unit_goes_cold`] | results and budgets for a call with 1 to 6 units left |
//! | [`each_form_throws_at_the_same_depth`] | a full VM stack: each form gives the RangeError after the same number of calls |
//! | [`the_call_word_follows_the_slot`] | the call word after each write of a dispatch slot |
//! | [`class_constructors_hosts_other_realms_and_no_functions`] | the callees that the short path never enters: each goes to the cold handler at once, also a host function with a function as its receiver |
//!
//! The calls of form T code (`call_short::threaded`): `tests::t1_call`; of `apply` and `call`
//! (`call_short::forward`): `tests::calls` and `tests::t1_call`.

use ep9_bytecode::{
    FeedbackSlotKind as F, FunctionBuilder, FunctionCode, FunctionFlags, FunctionId, FunctionKind,
    FunctionMeta, Register, VerifiedUnit,
};

use super::ic::int;
use super::{Asm, config, meta, on_big_stack, unit};
use crate::frame::UNDEFINED;
use crate::interp::call_short::paths::{self, Paths};
use crate::runtime::val;
use crate::{
    Args, Cx, Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig, JsResult, Local, kinds,
    object,
};

/// A call of the opcodes: the receiver operand, and the argument count (`list`: a register list).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Form {
    list: bool,
    this: bool,
    argc: u32,
}

const fn form(list: bool, this: bool, argc: u32) -> Form {
    Form { list, this, argc }
}

const FORMS: [Form; 14] = [
    form(false, true, 0),
    form(false, true, 1),
    form(false, true, 2),
    form(false, false, 0),
    form(false, false, 1),
    form(false, false, 2),
    form(true, true, 0),
    form(true, true, 1),
    form(true, true, 3),
    form(true, true, 4),
    form(true, false, 0),
    form(true, false, 1),
    form(true, false, 3),
    form(true, false, 4),
];

impl Form {
    /// The call of `f` with the receiver `this` and the arguments `args`, copied into a list if the
    /// form has one.
    fn emit(self, b: &mut FunctionBuilder, f: Register, this: Register, args: [Register; 4]) {
        let s = b.feedback_slot(F::Call);
        if self.list {
            let first = u32::from(self.this);
            let count = first + self.argc;
            let l = b.new_register_list(count);
            if self.this {
                b.ldar(this).star(l.get(0));
            }
            for (i, a) in (0..self.argc).zip(args) {
                b.ldar(a).star(l.get(first + i));
            }
            if self.this {
                b.call_property(f, l, count, s);
            } else {
                b.call_undefined_receiver(f, l, count, s);
            }
            return;
        }
        match (self.this, self.argc) {
            (true, 0) => b.call_property0(f, this, s),
            (true, 1) => b.call_property1(f, this, args[0], s),
            (true, _) => b.call_property2(f, this, args[0], args[1], s),
            (false, 0) => b.call_undefined_receiver0(f, s),
            (false, 1) => b.call_undefined_receiver1(f, args[0], s),
            (false, _) => b.call_undefined_receiver2(f, args[0], args[1], s),
        };
    }
}

/// `c<i>(f, receiver, a, b, c, d)`: the call of `FORMS[i]`, and its value.
fn caller(i: usize) -> FunctionCode {
    let mut b = FunctionBuilder::new(meta(&format!("c{i}"), 6, 0, 0, 0));
    let p: Vec<Register> = (0..6).map(|k| b.parameter(k)).collect();
    FORMS[i].emit(&mut b, p[0], p[1], [p[2], p[3], p[4], p[5]]);
    b.return_();
    b.finish().unwrap()
}

const PARAMETERS: u32 = 5;

/// The number of `t<k>` with `params` parameters.
fn callee_index(strict: bool, params: u32) -> usize {
    (u32::from(strict) * PARAMETERS + params) as usize
}

/// `t<k>`: writes `this`, its parameters, the length of `arguments` and a register that it never wrote
/// to globals, and returns `100 + k`.
fn callee(strict: bool, params: u32) -> FunctionCode {
    let k = callee_index(strict, params);
    let mut m = meta(&format!("t{k}"), params, 0, 0, 0);
    if strict {
        m.flags = m.flags | FunctionFlags::STRICT;
    }
    let mut s = Asm::new(m);
    // An odd and an even register count, so that the fill writes past the top in some.
    let last = s.b.new_register_list(1 + params).get(params);
    let (receiver, args) = (s.b.receiver(), s.b.new_register());
    s.b.ldar(receiver);
    s.sta_global("T");
    for i in 0..params {
        let p = s.b.parameter(i);
        s.b.ldar(p);
        s.sta_global(&format!("P{i}"));
    }
    s.b.ldar(last);
    s.sta_global("R");
    s.b.create_unmapped_arguments().star(args);
    s.get_named(args, "length");
    s.sta_global("N");
    s.b.lda_smi(100 + k as i32).return_();
    s.finish()
}

/// The script that makes the closures `c<i>` and `t<k>` and the globals.
fn program() -> VerifiedUnit {
    let mut s = Asm::script(0);
    let mut rest: Vec<FunctionCode> = (0..FORMS.len()).map(caller).collect();
    let mut names: Vec<String> = (0..FORMS.len()).map(|i| format!("c{i}")).collect();
    for strict in [false, true] {
        for params in 0..PARAMETERS {
            names.push(format!("t{}", callee_index(strict, params)));
            rest.push(callee(strict, params));
        }
    }
    for (i, n) in names.iter().enumerate() {
        let k = s.b.function_constant(FunctionId(1 + i as u32));
        s.b.create_closure(k, s.closure, 0);
        s.sta_global(n);
    }
    s.b.lda_undefined();
    for n in ["T", "N", "R", "P0", "P1", "P2", "P3"] {
        s.sta_global(n);
    }
    s.b.return_();
    let mut all = vec![s.finish()];
    all.append(&mut rest);
    unit("", all)
}

fn load(d: Dispatch, stress: bool, exec: ExecOptions, threshold: u32) -> Isolate {
    let c = IsolateConfig {
        feedback_threshold: threshold,
        ..config(d, stress)
    };
    let mut iso = Isolate::new_with(c, exec).unwrap();
    iso.with_cx_checkpoint(|cx| cx.run_script(program(), "calls.js").map(|_| ()))
        .unwrap();
    iso
}

fn global(iso: &Isolate, name: &str) -> u64 {
    iso.global_raw(name).unwrap().to_bits()
}

/// `c<i>(f, receiver, 11, 12, 13, 14)`: the value, and the paths of the calls that it made.
fn run(iso: &mut Isolate, i: usize, f: u64, this: u64) -> (Result<u64, String>, Paths) {
    let c = global(iso, &format!("c{i}"));
    let args = [f, this, int(11), int(12), int(13), int(14)].map(val);
    paths::take();
    let r = iso
        .call_raw(val(c), val(UNDEFINED), &args)
        .map(|v| v.to_bits())
        .map_err(|e| e.message);
    (r, paths::take())
}

/// The build has the short path under `d`.
pub(super) fn has_paths(d: Dispatch) -> bool {
    !cfg!(no_tail_calls) && d != Dispatch::Match && d.name() != "become"
}

const MODES: [fn() -> ExecOptions; 2] = [ExecOptions::jitless, || {
    ExecOptions::jitless().feedback(Feedback::FULL)
}];

fn short() -> Paths {
    Paths {
        short: 1,
        ..Paths::default()
    }
}

#[test]
fn each_form_enters_the_callee_as_the_match_loop() {
    for &d in Dispatch::ALL {
        for (m, exec) in MODES.into_iter().enumerate() {
            for stress in [false, true] {
                if stress && (m != 0 || d == Dispatch::Match) {
                    continue;
                }
                on_big_stack(move || {
                    let mut iso = load(d, stress, exec(), 0);
                    let global_this = iso.cx.global_this;
                    // The first call of a function makes its vector (threshold 0).
                    for k in 0..2 * PARAMETERS {
                        let t = global(&iso, &format!("t{k}"));
                        run(&mut iso, 3, t, UNDEFINED).0.unwrap();
                    }
                    let mut runs = 0;
                    for (i, form) in FORMS.into_iter().enumerate() {
                        for (strict, params) in [false, true]
                            .into_iter()
                            .flat_map(|s| (0..PARAMETERS).map(move |p| (s, p)))
                        {
                            for receiver in 0..4 {
                                let t = global(&iso, &format!("t{}", callee_index(strict, params)));
                                // An object, a number, undefined, a string.
                                let this = match receiver {
                                    0 => global(&iso, "c0"),
                                    1 => int(7),
                                    2 => UNDEFINED,
                                    _ => crate::string::new_string(&iso.rt, "s"),
                                };
                                let label = format!(
                                    "{} mode {m} stress {stress} {form:?} strict {strict} params {params} receiver {receiver}",
                                    d.name()
                                );
                                let (r, p) = run(&mut iso, i, t, this);
                                assert_eq!(
                                    r,
                                    Ok(int(100 + callee_index(strict, params) as i32)),
                                    "{label}"
                                );
                                let got = global(&iso, "T");
                                let given = if form.this { receiver } else { 2 };
                                match given {
                                    0 => assert_eq!(got, global(&iso, "c0"), "{label}"),
                                    2 if strict => assert_eq!(got, UNDEFINED, "{label}"),
                                    2 => assert_eq!(got, global_this, "{label}"),
                                    1 if strict => assert_eq!(got, int(7), "{label}"),
                                    _ if strict => assert!(object::is_string(got), "{label}"),
                                    _ => assert_eq!(
                                        kinds::cell_kind(got),
                                        kinds::PRIMITIVE_WRAPPER.get(),
                                        "{label}"
                                    ),
                                }
                                for k in 0..params.min(4) {
                                    let want = if k < form.argc {
                                        int(11 + k as i32)
                                    } else {
                                        UNDEFINED
                                    };
                                    assert_eq!(global(&iso, &format!("P{k}")), want, "{label} {k}");
                                }
                                assert_eq!(global(&iso, "N"), int(form.argc as i32), "{label}");
                                assert_eq!(global(&iso, "R"), UNDEFINED, "{label}");
                                let want = if !has_paths(d) {
                                    Paths::default()
                                } else if given == 2 && form.this && !strict {
                                    // The global object: the general path.
                                    Paths {
                                        rest: 1,
                                        ..Paths::default()
                                    }
                                } else if given != 0 && form.this && !strict {
                                    // The wrapper: `slow::call`.
                                    Paths::default()
                                } else if params > form.argc {
                                    Paths {
                                        more: 1,
                                        ..Paths::default()
                                    }
                                } else {
                                    short()
                                };
                                assert_eq!(p, want, "{label}");
                                runs += 1;
                            }
                        }
                    }
                    assert_eq!(runs, 14 * 10 * 4);
                    iso.collect_garbage();
                    iso.verify_heap().unwrap();
                });
            }
        }
    }
}

#[test]
fn a_callee_without_a_vector_counts_its_calls() {
    const THRESHOLD: u32 = 5;
    let mut first: Option<Vec<bool>> = None;
    for &d in Dispatch::ALL {
        let had = on_big_stack(move || {
            let mut iso = load(d, false, ExecOptions::jitless(), THRESHOLD);
            let (t, this) = (global(&iso, "t1"), global(&iso, "c0"));
            let fi = object::function_info(t);
            let mut had = Vec::new();
            for n in 0..10 {
                let before = !fi.feedback.get().is_null();
                had.push(before);
                let (r, p) = run(&mut iso, 1, t, this);
                assert_eq!(r, Ok(int(101)));
                if has_paths(d) {
                    let rest = Paths {
                        rest: 1,
                        ..Paths::default()
                    };
                    assert_eq!(p, if before { short() } else { rest }, "call {n}");
                }
            }
            had
        });
        assert!(!had[0] && had[9], "{}: {had:?}", d.name());
        match &first {
            None => first = Some(had),
            Some(f) => assert_eq!(&had, f, "{}", d.name()),
        }
    }
}

#[test]
fn the_last_budget_unit_goes_cold() {
    for (i, form) in FORMS.into_iter().enumerate() {
        for params in [0, 4] {
            let mut first: Option<Vec<(Result<u64, String>, bool)>> = None;
            for &d in Dispatch::ALL {
                let got = on_big_stack(move || {
                    let mut iso = load(d, false, ExecOptions::jitless(), 0);
                    let t = global(&iso, &format!("t{params}"));
                    let this = global(&iso, "c0");
                    let mut cold = 0;
                    let got: Vec<_> = (1..=6)
                        .map(|budget| {
                            iso.cx.budget = budget;
                            let (r, p) = run(&mut iso, i, t, this);
                            cold += u32::from(p == Paths::default());
                            // A poll gives new units.
                            (r, iso.cx.budget > 6)
                        })
                        .collect();
                    if has_paths(d) {
                        assert!((1..6).contains(&cold), "{form:?}: {cold} calls went cold");
                    }
                    got
                });
                assert!(got.iter().all(|g| g.0.is_ok()));
                assert!(got[0].1 && !got[5].1, "{form:?}: {got:?}");
                match &first {
                    None => first = Some(got),
                    Some(f) => assert_eq!(&got, f, "{form:?} {params} {}", d.name()),
                }
            }
        }
    }
}

/// `r(f, receiver, a, b, c, d)` (named `r<i>`): adds 1 to the global `D`, then calls `f` with
/// `FORMS[i]`; the arguments are `f` and the receiver again, and the function takes them from globals
/// if the form passes fewer.
fn recursion(i: usize) -> VerifiedUnit {
    let form = FORMS[i];
    let mut f = Asm::new(meta("r", 1, 0, 0, 0));
    let (callee, this) = (f.b.new_register(), f.b.new_register());
    f.lda_global("D");
    f.b.add_smi(1, f.bin);
    f.sta_global("D");
    f.lda_global("r");
    f.b.star(callee).star(this);
    form.emit(&mut f.b, callee, this, [callee; 4]);
    f.b.return_();
    let mut s = Asm::script(0);
    s.b.lda_smi(0);
    s.sta_global("D");
    let k = s.b.function_constant(FunctionId(1));
    s.b.create_closure(k, s.closure, 0);
    s.sta_global("r");
    s.b.star(s.f)
        .call_undefined_receiver0(s.f, s.call)
        .return_();
    unit("", vec![s.finish(), f.finish()])
}

#[test]
fn each_form_throws_at_the_same_depth() {
    for (i, form) in FORMS.into_iter().enumerate() {
        for slots in [1024, 1029, 1035, 1040] {
            let mut first: Option<u64> = None;
            for &d in Dispatch::ALL {
                let depth = on_big_stack(move || {
                    let c = IsolateConfig {
                        vm_stack_slots: slots,
                        feedback_threshold: 0,
                        ..config(d, false)
                    };
                    let mut iso = Isolate::new_with(c, ExecOptions::jitless()).unwrap();
                    let e = iso
                        .with_cx_checkpoint(|cx| {
                            cx.run_script(recursion(i), "depth.js").map(|_| ())
                        })
                        .unwrap_err();
                    assert_eq!(
                        e.constructor.as_deref(),
                        Some("RangeError"),
                        "{}",
                        e.message
                    );
                    assert_eq!(e.message, "RangeError: Maximum call stack size exceeded");
                    let depth = global(&iso, "D");
                    // The stack is whole after the throw: the same again.
                    iso.with_cx_checkpoint(|cx| {
                        cx.run_script(recursion(i), "depth.js").map(|_| ())
                    })
                    .unwrap_err();
                    assert_eq!(global(&iso, "D"), depth);
                    iso.collect_garbage();
                    iso.verify_heap().unwrap();
                    depth
                });
                assert!(depth > int(30), "{form:?}: {depth:#x}");
                match first {
                    None => first = Some(depth),
                    Some(f) => assert_eq!(depth, f, "{form:?} {slots} {}", d.name()),
                }
            }
        }
    }
}

/// `h(..)`: the number of its arguments.
fn count_args<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::int32(args.len() as i32))
}

#[test]
fn class_constructors_hosts_other_realms_and_no_functions() {
    /// `K`: a class constructor.
    fn class() -> VerifiedUnit {
        let mut s = Asm::script(0);
        let k = s.b.function_constant(FunctionId(1));
        s.b.create_closure(k, s.closure, 0);
        s.sta_global("K");
        s.b.return_();
        let mut f = FunctionBuilder::new(FunctionMeta {
            kind: FunctionKind::ClassConstructor,
            flags: FunctionFlags::STRICT,
            ..meta("K", 0, 0, 0, 0)
        });
        f.lda_smi(1).return_();
        unit("", vec![s.finish(), f.finish().unwrap()])
    }
    for &d in Dispatch::ALL {
        on_big_stack(move || {
            let mut iso = load(d, false, ExecOptions::jitless(), 0);
            iso.register_host_function("h", 0, count_args);
            iso.with_cx_checkpoint(|cx| {
                cx.run_script(class(), "class.js")?;
                // `u`: `t9` (strict) and `v`: `t4` (sloppy) of a second realm.
                let g1 = cx.global();
                let g2 = cx.create_realm()?;
                cx.with_realm(g2, |cx| cx.run_script(program(), "calls.js").map(|_| ()))?;
                let (u, v) = (cx.get(g2, "t9")?, cx.get(g2, "t4")?);
                cx.set(g1, "u", u, true)?;
                cx.set(g1, "v", v, true)?;
                cx.set(g1, "g2", g2, true)?;
                Ok(())
            })
            .unwrap();
            let this = global(&iso, "c0");
            for (i, form) in FORMS.into_iter().enumerate() {
                let label = format!("{} {form:?}", d.name());
                let cold = |iso: &mut Isolate, f: u64| {
                    let (r, p) = run(iso, i, f, this);
                    assert_eq!(p, Paths::default(), "{label}");
                    r
                };
                let k = global(&iso, "K");
                let e = cold(&mut iso, k).unwrap_err();
                assert!(e.contains("Class constructor K"), "{label}: {e}");
                for v in [UNDEFINED, int(3), global(&iso, "g2")] {
                    let e = cold(&mut iso, v).unwrap_err();
                    assert!(e.contains("is not a function"), "{label}: {e}");
                }
                let h = global(&iso, "h");
                assert_eq!(cold(&mut iso, h), Ok(int(form.argc as i32)), "{label}");
                // Its own global object as `this`, and its own globals.
                let (u, v, g2) = (global(&iso, "u"), global(&iso, "v"), global(&iso, "g2"));
                assert_eq!(cold(&mut iso, u), Ok(int(109)), "{label}");
                assert_eq!(cold(&mut iso, v), Ok(int(104)), "{label}");
                let t = iso
                    .with_cx(|cx| {
                        let g1 = cx.global();
                        let g2 = cx.get(g1, "g2")?;
                        Ok(cx.get_v(g2, "T")?.bits())
                    })
                    .unwrap();
                assert_eq!(t, if form.this { this } else { g2 }, "{label}");
            }
        });
    }
}

#[test]
fn the_call_word_follows_the_slot() {
    use crate::dispatch::call_word::{COUNT_END, COUNTS, NATIVE, NEVER, SLOPPY, limit};
    use crate::dispatch::{DispatchKind, DispatchSlot};
    // A function without bytecode: no argument count takes it.
    assert_eq!(DispatchSlot::empty().call_word(), NEVER);
    assert!(DispatchSlot::empty().call_word() > limit(COUNT_END - 1));
    let slot = |parameters, strict, class| {
        let s = DispatchSlot::new(DispatchKind::Interp, 0x1000);
        assert_eq!(s.call_word(), NEVER);
        s.set_bytecode_call(parameters, strict, class);
        s
    };
    assert_eq!(slot(2, true, true).call_word(), NEVER);
    assert_eq!(slot(COUNT_END, true, false).call_word(), NEVER);
    for (strict, sloppy) in [(true, 0), (false, SLOPPY)] {
        for parameters in [0, 1, 2, 7, 255, COUNT_END - 1] {
            let s = slot(parameters, strict, false);
            let plain = (parameters << 1) | sloppy;
            // No vector yet: each call counts.
            assert_eq!(s.call_word(), plain | COUNTS);
            assert!(s.call_word() > limit(COUNT_END - 1));
            s.vector_made();
            assert_eq!((s.call_word(), s.call_word_again()), (plain, plain));
            for argc in [0, 1, 2, 3, 254, 255, 256, COUNT_END - 1] {
                assert_eq!(
                    plain <= limit(argc),
                    argc >= parameters,
                    "{parameters} {argc}"
                );
            }
            // Code of T1 and back, twice each.
            for _ in 0..2 {
                s.install(DispatchKind::Baseline, 0x2000);
                assert_eq!(s.call_word(), plain | NATIVE);
            }
            assert!(s.call_word() > limit(COUNT_END - 1));
            for _ in 0..2 {
                s.install(DispatchKind::Interp, 0x1000);
                assert_eq!(s.call_word(), plain);
            }
        }
    }
    // The bits that no write of the slot takes away.
    let host = DispatchSlot::empty();
    host.install(DispatchKind::Baseline, 0x2000);
    host.install(DispatchKind::Interp, 0x1000);
    assert_eq!(host.call_word(), NEVER);
}
