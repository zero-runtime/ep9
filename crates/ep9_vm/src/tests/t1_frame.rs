//! Tests of the RuntimeTable entry 23 `call_frame`, the leaf of the direct call (T1 S6 head 3), and
//! of entry 25 `construct_frame`, the same for a construct. Every test name starts with `t1_frame_`.
//!
//! The caller frame is made by hand at the stack base: `caller` has `Call*` instructions with 0
//! to 3 arguments, and it never runs. Each test calls entry 23 with the site word that T1 text
//! passes ([`Site::word`]), and entry 22 `call_push`, the T0 call path, in the same state.
//!
//! | Test | It shows |
//! |---|---|
//! | `t1_frame_is_the_frame_of_the_t0_push` | a callee with form T code and one in T0, 0 to 3 arguments, 0 to 3 formals, 6 receivers, sloppy and strict, on a stack filled with a mark: each word is the word of entry 22, but the argument slots and the return pc, which the text writes; the budget, the offset slot of the caller and `Cx::out_fp` too, and `Cx::out_pc` for a callee in T0; the last frame that fits (with 4 slots more for the fill), and 1 slot too few |
//! | `t1_frame_of_a_bound_function_is_the_frame_of_the_t0_push` | the same for a bound function of each of these callees with no bound arguments, whose bound `this` is each of the receivers: the frame of the target, and 2 budget units |
//! | `t1_frame_a_made_frame_is_the_frame_of_the_t0_push` | a bound function with 1, 2 and 5 bound arguments on each call form: entry 23 makes the frame, and after entry 22 each word is the one that entry 22 alone leaves, and the accumulator is undefined; or it changes nothing: a wrapper object for `this`, 1 slot too few, a poll, a record |
//! | `t1_frame_a_result_0_changes_nothing` | each reason of a 0 with no call: the budget, the counts, the stack words, `Cx::out_fp` and `Cx::out_pc` are as before |
//! | `t1_frame_a_forwarder_with_no_mark_is_left_to_entry_22` | a host function that forwards and has no mark: entry 23 changes nothing when it gets a FUNCTION |
//! | `t1_frame_reflect_construct_is_left_to_entry_22` | a host function with the mark of `Reflect.construct`: entry 23 changes nothing on each call form, so the construct takes the budget units of T0 |
//! | `t1_frame_the_switch_leaves_these_calls_to_entry_22` | with the fast paths off, entry 23 changes nothing for a host function, one with a leaf form, and a bound function with arguments |
//! | `t1_frame_the_unit_and_the_window_are_those_of_t0` | budgets at the edges: the direct call takes the unit of entry 22, and it never takes a call that entry 22 records or polls |
//! | `t1_frame_the_count_of_a_callee_with_no_vector` | the calls of a T0 callee count as in entry 22, up to the threshold, where the vector is entry 22's |
//! | `t1_frame_a_host_method_is_the_t0_call` | entry 22 with a host callee, and entry 23 then entry 22 (the way of the text), for each call form, 5 receivers and budgets at the edges, a result and a throw, with and without the records: the result, the budget, the stack words, `Cx::out_*`, the Call slot and the exception are those of the lean step of the T0 call path, and a `tier-stats` build counts the step |
//! | `t1_frame_a_leaf_form_is_the_t0_call` | the same for the host functions with a leaf form (`leaf.rs`) that the VM knows: `charCodeAt`, `push`, `next` of an Array iterator, with values that a form takes and that it gives back; the form answers in both ways, or in none |
//! | `t1_frame_the_short_ways_of_the_t0_path_are_its_general_way` | the functions that the cold call handlers call, against `slow::call` with the fast paths off: callees with form T code, in T0 and bound functions with 0 to 5 arguments, of each kind of target: the frame with all its words, the budget, the result, the exception |
//! | `t1_frame_the_layout` | the site word fields and the stub bytes |
//! | `t1_frame_a_construct_is_the_2_frames_of_the_t0_push` | entry 25 for callees with form T code and in T0, 0 to 3 arguments, a site with a handler and a megamorphic one: each word but the receiver, the argument slots and the return pc of the stub frame is the word of entry 22; the receivers have 1 shape; the budget, the offset slot, `Cx::out_fp`, `Cx::out_pc` too; 1 slot too few |
//! | `t1_frame_a_construct_that_t0_must_make_changes_nothing` | each reason of a result 0: the last budget unit, a poll, a site with no record, with a count, with another key, another realm, a host function, a function that is no constructor, a derived class with a wrong new.target |
//! | `t1_frame_a_construct_of_a_function_with_a_new_parent` | a constructor with a new `[[Prototype]]`, fast or in dictionary mode, is direct, until its `prototype` changes |
//! | `t1_frame_the_reason_of_a_sample_names_the_caller` | the reason of a call sample, for the callee and for the function that polls: form T code, T0, Rust, a construct of a class and of a plain function, and the function itself as the caller |
//! | `t1_frame_a_cold_step_sees_the_return_pc_of_its_form` | `native::step_cold`: the cold body of a step runs with the `Exit` stub as the return pc in a frame with no form T code, and with the own return pc in a form T frame |

use ep9_bytecode::{
    FeedbackSlotKind, FunctionBuilder, FunctionCode, FunctionFlags, FunctionId, FunctionKind,
    Opcode, VerifiedUnit,
};

use super::t1_lean::guarded_for;
use crate::dispatch::DispatchKind;
use crate::error::FrameRef;
use crate::frame::{HEADER, NULL, UNDEFINED, int32_bits, native_of, slot};
use crate::interp::{BUDGET, Cx, EXIT_STUB};
use crate::layout::{self, NativeCx, RtFn1};
use crate::native::install_code_form;
use crate::object::{function_context, function_info};
use crate::profile::CALL_WINDOW;
use crate::tests::{Asm, config, meta, unit};
use crate::tier::CodeForm;
use crate::{Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig, Value};

/// The word of a stack slot that nothing wrote.
pub(super) const MARK: u64 = 0x7FF8_0000_DEAD_BEEF;
/// The stack words that the tests mark and read, from the top of the caller frame.
pub(super) const WORDS: usize = 64;
/// A budget with no poll and no record.
pub(super) const QUIET: i64 = BUDGET / 2;

/// A resume marker: its first byte is the RESUME stub.
pub(super) static MARKER: [u8; 4] = [crate::interp::OP_RESUME_NATIVE; 4];

/// The callees: the name (`s<n>` is sloppy and `t<n>` strict), the formals `n`, the registers.
pub(super) const CALLEES: [(&str, bool, u32, u32); 8] = [
    ("s0", false, 0, 0),
    ("s1", false, 1, 1),
    ("s2", false, 2, 2),
    ("s3", false, 3, 3),
    ("t0", true, 0, 4),
    ("t1", true, 1, 5),
    ("t2", true, 2, 8),
    ("t3", true, 3, 9),
];

/// The callees, `cold` (a function that stays in T0), `nested` and `bare` (as `cold`; a test gives them
/// code), the class constructors `C` and `D` (derived), and `caller` with a call of each kind.
pub(super) fn program() -> VerifiedUnit {
    let mut fns: Vec<(&str, FunctionCode)> = Vec::new();
    for (name, strict, formals, registers) in CALLEES {
        let mut m = meta(name, formals, 0, 0, 0);
        if strict {
            m.flags = FunctionFlags::STRICT | FunctionFlags::SIMPLE_PARAMETERS;
        }
        let mut f = FunctionBuilder::new(m);
        for _ in 0..registers {
            f.new_register();
        }
        f.lda_undefined().return_();
        fns.push((name, f.finish().expect("a function")));
    }
    for name in ["cold", "nested", "bare"] {
        let mut f = Asm::new(meta(name, 1, 0, 0, 0));
        f.b.lda_undefined().return_();
        fns.push((name, f.finish()));
    }
    let mut m = meta("C", 0, 0, 0, 0);
    m.kind = FunctionKind::ClassConstructor;
    m.flags = FunctionFlags::STRICT | FunctionFlags::SIMPLE_PARAMETERS;
    let mut c = Asm::new(m);
    c.b.lda_undefined().return_();
    fns.push(("C", c.finish()));
    let mut m = meta("D", 2, 0, 0, 0);
    m.kind = FunctionKind::DerivedConstructor;
    m.flags = FunctionFlags::STRICT | FunctionFlags::SIMPLE_PARAMETERS;
    let mut d = FunctionBuilder::new(m);
    for _ in 0..5 {
        d.new_register();
    }
    d.lda_undefined().return_();
    fns.push(("D", d.finish().expect("a function")));
    let mut a = Asm::new(meta("caller", 0, 0, 0, 0));
    let (f, slot) = (a.f, a.call);
    let l = a.b.new_register_list(4);
    let sub = |n: u32| ep9_bytecode::RegisterList::new(l.get(0).local_index().expect("a local"), n);
    a.b.lda_undefined().star(f);
    for i in 0..4 {
        a.b.star(l.get(i));
    }
    for n in 0..=3 {
        a.b.call_undefined_receiver(f, sub(n), n, slot);
        a.b.call_property(f, sub(n + 1), n + 1, slot);
    }
    a.b.call_undefined_receiver0(f, slot);
    a.b.call_undefined_receiver1(f, l.get(1), slot);
    a.b.call_undefined_receiver2(f, l.get(1), l.get(2), slot);
    a.b.call_property0(f, l.get(0), slot);
    a.b.call_property1(f, l.get(0), l.get(1), slot);
    a.b.call_property2(f, l.get(0), l.get(1), l.get(2), slot);
    a.b.call_any_receiver(f, sub(3), 3, slot);
    for n in 0..=3 {
        let site = a.b.feedback_slot(FeedbackSlotKind::Call);
        a.b.ldar(f).construct(f, sub(n), n, site);
    }
    a.b.return_();
    fns.push(("caller", a.finish()));
    let mut sc = Asm::script(0);
    for (k, (name, _)) in fns.iter().enumerate() {
        let c = sc.b.function_constant(FunctionId(k as u32 + 1));
        sc.b.create_closure(c, sc.closure, 0);
        sc.sta_global(name);
    }
    sc.b.create_empty_object_literal();
    sc.sta_global("O");
    sc.b.lda_undefined().return_();
    let mut all = vec![sc.finish()];
    all.extend(fns.into_iter().map(|(_, f)| f));
    unit("", all)
}

/// A call instruction of `caller`, as T1 text passes it to entry 23.
#[derive(Clone, Debug)]
pub(super) struct Site {
    pub off: u32,
    pub op: Opcode,
    pub callee: isize,
    pub receiver: Option<isize>,
    pub args: Vec<isize>,
    pub registers: u32,
}

impl Site {
    fn word(&self) -> u64 {
        let receiver = match self.receiver {
            Some(r) => (r as i16 + layout::CALL_FRAME_RECEIVER_BIAS) as u16,
            None => 0,
        };
        u64::from(self.callee as i16 as u16) << layout::CALL_FRAME_CALLEE
            | u64::from(receiver) << layout::CALL_FRAME_RECEIVER
            | (self.args.len() as u64) << layout::CALL_FRAME_ARGC
            | u64::from(self.registers) << layout::CALL_FRAME_REGISTERS
    }
}

/// The calls of the bytecode of frame `fp`, by `call::decode_call`'s rule.
pub(super) fn sites(fp: *mut u64) -> Vec<Site> {
    let fi = FrameRef(fp).info();
    // SAFETY: the code of a bytecode FunctionInfo is `code_len` bytes of verified bytecode.
    let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    ep9_bytecode::Instructions::new(code)
        .map(|i| i.expect("verified code"))
        .filter_map(|i| {
            let reg = |k: usize| i.operand(k) as isize;
            let list = |from: isize| (from..i.operand(2) as isize).map(|k| reg(1) + k).collect();
            let (receiver, args) = match i.opcode {
                Opcode::CallUndefinedReceiver => (None, list(0)),
                Opcode::CallProperty | Opcode::CallAnyReceiver => (Some(reg(1)), list(1)),
                Opcode::CallUndefinedReceiver0 => (None, vec![]),
                Opcode::CallUndefinedReceiver1 => (None, vec![reg(1)]),
                Opcode::CallUndefinedReceiver2 => (None, vec![reg(1), reg(2)]),
                Opcode::CallProperty0 => (Some(reg(1)), vec![]),
                Opcode::CallProperty1 => (Some(reg(1)), vec![reg(2)]),
                Opcode::CallProperty2 => (Some(reg(1)), vec![reg(2), reg(3)]),
                _ => return None,
            };
            Some(Site {
                off: i.offset,
                op: i.opcode,
                callee: reg(0),
                receiver,
                args,
                registers: fi.register_count,
            })
        })
        .collect()
}

/// The raw bits of the global `name`.
pub(super) fn global(iso: &Isolate, name: &str) -> u64 {
    iso.global_raw(name).unwrap().to_bits()
}

/// An isolate with [`program`], a vector for each function, and a live frame of `caller` at the
/// stack base; with `code`, form T code (a fake range) for [`CALLEES`].
pub(super) fn setup(full: bool, code: bool) -> (Isolate, *mut u64) {
    setup_with(full, code, None)
}

/// [`setup`] with a table of builtins.
fn setup_with(
    full: bool,
    code: bool,
    builtins: Option<&'static crate::BuiltinTable>,
) -> (Isolate, *mut u64) {
    setup_in(Dispatch::DEFAULT, full, code, builtins)
}

/// [`setup_with`] in the dispatch `dispatch`. A test whose calls run a callee to its end from Rust
/// (another realm, `apply` as a host call) takes the match loop, which runs the bytecode of a
/// function with form T code: the other loops would jump into the fake range.
pub(super) fn setup_in(
    dispatch: Dispatch,
    full: bool,
    code: bool,
    builtins: Option<&'static crate::BuiltinTable>,
) -> (Isolate, *mut u64) {
    let c = IsolateConfig {
        feedback_threshold: 0,
        builtins,
        ..config(dispatch, false)
    };
    let mode = if full {
        Feedback::FULL
    } else {
        Feedback::ICS_ONLY
    };
    let mut iso = Isolate::new_with(c, ExecOptions::jitless().feedback(mode)).unwrap();
    iso.register_host_function("host", 1, super::print);
    iso.with_cx_checkpoint(|cx| cx.run_script(program(), "t1f.js").map(|_| ()))
        .unwrap();
    super::t1_site::more_realms(&mut iso);
    for (i, (name, strict, formals, registers)) in CALLEES.into_iter().enumerate() {
        let fi = function_info(global(&iso, name));
        let got = (fi.is_strict(), fi.parameter_count, fi.register_count);
        assert_eq!(got, (strict, formals, registers));
        crate::feedback::ensure(&iso.rt, 0, fi);
        if !code {
            continue;
        }
        let at = super::t1_site::code(i);
        // SAFETY: nothing calls `name` while it has the fake range.
        unsafe {
            install_code_form(
                &iso.rt,
                fi,
                DispatchKind::Baseline,
                CodeForm::Threaded,
                at..at + 1,
            )
        }
        .unwrap();
    }
    let f = global(&iso, "caller");
    let fi = function_info(f);
    crate::feedback::ensure(&iso.rt, 0, fi);
    let cx = &mut iso.cx;
    let base = cx.rt().stack().base();
    // SAFETY: the stack is empty, and no argument is read.
    let fp = unsafe {
        crate::call::push_frame(
            base,
            cx.stack_limit,
            fi,
            f,
            UNDEFINED,
            0,
            |_| UNDEFINED,
            core::ptr::null_mut(),
            EXIT_STUB.as_ptr(),
            function_context(f),
            UNDEFINED,
        )
    }
    .expect("the frame fits");
    // Published: a later script run of the test pushes its frames above it.
    cx.rt().stack().set_fp(fp);
    cx.budget = QUIET;
    (iso, fp)
}

/// What a call can change, but the heap.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct State {
    pub budget: i64,
    pub out_fp: usize,
    pub out_pc: usize,
    pub offset: u64,
    /// The stack from the top of the caller frame.
    pub words: Vec<u64>,
}

/// The first free slot above the frame `fp`.
pub(super) fn top(fp: *mut u64) -> *mut u64 {
    fp.wrapping_add(FrameRef(fp).info().register_count as usize)
}

pub(super) fn state(cx: &Cx, fp: *mut u64) -> State {
    State {
        budget: cx.budget,
        out_fp: cx.out_fp.addr(),
        out_pc: cx.out_pc.addr(),
        // SAFETY: a header slot of the live frame `fp`.
        offset: unsafe { *fp.offset(slot::BYTECODE_OFFSET) },
        words: (0..WORDS)
            // SAFETY: the first words above the top frame: the stack has 2^20 slots.
            .map(|i| unsafe { *top(fp).wrapping_add(i) })
            .collect(),
    }
}

/// Marks the words of [`State`] and sets the registers of the site: the callee, the receiver,
/// and the arguments 100, 101, ..
pub(super) fn prepare(cx: &mut Cx, fp: *mut u64, s: &Site, callee: u64, this: u64, budget: i64) {
    // SAFETY: as in `state`; the registers of the site are slots of the live frame `fp`.
    unsafe {
        for i in 0..WORDS {
            *top(fp).wrapping_add(i) = MARK;
        }
        *fp.offset(s.callee) = callee;
        if let Some(r) = s.receiver {
            *fp.offset(r) = this;
        }
        for (i, &a) in s.args.iter().enumerate() {
            *fp.offset(a) = int32_bits(100 + i as i32);
        }
        *fp.offset(slot::BYTECODE_OFFSET) = int32_bits(0);
    }
    cx.budget = budget;
    cx.out_fp = core::ptr::null_mut();
    cx.out_pc = core::ptr::null();
}

/// Entry `rt` of the inline table of `cx`, called for the frame `fp`.
fn entry(cx: &mut Cx, rt: usize, fp: *mut u64, off: u32, operand: u64) -> u64 {
    let cx = core::ptr::from_mut(cx).cast::<NativeCx>();
    // SAFETY: a live Cx, whose inline table holds an `RtFn1` at `rt` (entries 22 and 23), the live
    // top frame `fp`, and the offset of a call in its code.
    unsafe {
        let f = cx
            .cast::<u8>()
            .add(layout::CX_RT_INLINE + rt)
            .cast::<RtFn1>()
            .read();
        f(cx, fp, off, operand)
    }
}

/// The direct call of `s`: entry 23.
fn call_frame(cx: &mut Cx, fp: *mut u64, s: &Site) -> u64 {
    entry(cx, layout::RT_CALL_FRAME, fp, s.off, s.word())
}

/// The T0 call path of `s`: entry 22 with [`MARKER`].
pub(super) fn call_push(cx: &mut Cx, fp: *mut u64, s: &Site) -> u64 {
    let resume = MARKER.as_ptr().addr() + crate::interp::MARKER_LEN;
    entry(cx, layout::RT_CALL_PUSH, fp, s.off, resume as u64)
}

#[test]
fn t1_frame_is_the_frame_of_the_t0_push() {
    guarded_for(60, || {
        frames_equal(true, false);
        frames_equal(false, false);
    });
}

#[test]
fn t1_frame_of_a_bound_function_is_the_frame_of_the_t0_push() {
    guarded_for(60, || {
        frames_equal(true, true);
        frames_equal(false, true);
    });
}

/// The body of the 2 tests above for callees with form T code (`code`) or in T0; `bound`: the callee
/// is a bound function of it with no bound arguments, and the receivers are the bound `this`.
fn frames_equal(code: bool, bound: bool) {
    let (mut iso, fp) = setup(false, code);
    let object = global(&iso, "O");
    let name = iso.with_cx(|cx| cx.new_string("a string").map(|s| s.bits()));
    let string = name.unwrap();
    let receivers = [
        UNDEFINED,
        NULL,
        object,
        int32_bits(7),
        Value::number(0.5).to_bits(),
        string,
    ];
    let sites = sites(fp);
    assert_eq!(sites.len(), 15);
    let (mut pushed, mut refused) = (0, 0);
    for (name, strict, formals, _) in CALLEES {
        let f = global(&iso, name);
        let fi = function_info(f);
        for s in &sites {
            for this in receivers {
                if !bound && s.receiver.is_none() && this != UNDEFINED {
                    continue;
                }
                let n = s.args.len();
                let what = format!("{name} {:?} {n} this {this:#x} {code} {bound}", s.op);
                let cx = &mut iso.cx;
                let bound_this = this;
                let (f, this) = if bound {
                    let b = crate::bound::new_bound_function(cx, f, this, &[]).unwrap();
                    // The receiver of the call is nothing for a bound function.
                    (b, int32_bits(9))
                } else {
                    (f, this)
                };
                prepare(cx, fp, s, f, this, QUIET);
                if !strict && ![UNDEFINED, NULL, object].contains(&bound_this) {
                    // T0 makes a wrapper object.
                    let before = state(cx, fp);
                    assert_eq!(call_frame(cx, fp, s), 0, "{what}");
                    assert_eq!(state(cx, fp), before, "{what}");
                    refused += 1;
                    continue;
                }
                assert_eq!(call_push(cx, fp, s), 0, "{what}");
                let want = state(cx, fp);
                prepare(cx, fp, s, f, this, QUIET);
                let entry = if code { fi.slot.entry() as u64 } else { 1 };
                assert_eq!(call_frame(cx, fp, s), entry, "{what}");
                let got = state(cx, fp);
                assert_eq!(got.budget, QUIET - 1 - i64::from(bound), "{what}");
                assert_eq!(
                    (got.budget, got.out_fp, got.offset),
                    (want.budget, want.out_fp, want.offset),
                    "{what}"
                );
                assert_eq!(got.offset, int32_bits(s.off as i32), "{what}");
                // The text needs no pc for form T code.
                let pc = if code { 0 } else { fi.code.addr() };
                assert_eq!(got.out_pc, pc, "{what}");
                assert!(code || want.out_pc == pc, "{what}");
                let at = |i: isize| {
                    let word = (cx.out_fp.addr() - top(fp).addr()) / 8;
                    word.checked_add_signed(i).expect("in the frame")
                };
                let mut want_words = want.words.clone();
                assert_eq!(
                    want_words[at(slot::RETURN_PC)],
                    native_of(MARKER.as_ptr()),
                    "{what}"
                );
                want_words[at(slot::RETURN_PC)] = native_of(core::ptr::null::<u8>());
                for i in 0..s.args.len() {
                    let a = at(slot::PARAM0 - i as isize);
                    assert_eq!(want_words[a], int32_bits(100 + i as i32), "{what}");
                    want_words[a] = MARK;
                }
                // The fill of the registers may write undefined to the 4 slots past the frame.
                let end = at(fi.register_count as isize);
                for (g, w) in got.words[end..].iter().zip(&mut want_words[end..]).take(4) {
                    assert!([MARK, UNDEFINED].contains(g), "{what}: past the frame");
                    *w = *g;
                }
                assert_eq!(got.words, want_words, "{what}");
                // A stack that ends 4 slots past the frame, and 1 slot before that.
                let end = cx.out_fp.wrapping_add(fi.register_count as usize);
                let size = (s.args.len() as u32).max(formals) as usize
                    + 1
                    + HEADER
                    + fi.register_count as usize;
                assert_eq!(end.addr() - top(fp).addr(), 8 * size, "{what}");
                let limit = cx.stack_limit;
                prepare(cx, fp, s, f, this, QUIET);
                let before = state(cx, fp);
                cx.stack_limit = end.wrapping_add(3);
                assert_eq!(call_frame(cx, fp, s), 0, "{what}: 1 slot too few");
                assert_eq!(state(cx, fp), before, "{what}: 1 slot too few");
                cx.stack_limit = end.wrapping_add(4);
                assert_ne!(call_frame(cx, fp, s), 0, "{what}: the frame fits");
                cx.stack_limit = limit;
                pushed += 1;
            }
        }
    }
    assert!(pushed > 200 && refused > 50, "{pushed} {refused}");
}

#[test]
fn t1_frame_a_made_frame_is_the_frame_of_the_t0_push() {
    guarded_for(60, || {
        for code in [true, false] {
            made_frames_equal(code);
        }
    });
}

/// The frame that entry 23 makes with all its words, against entry 22 alone: bound functions with bound
/// arguments, over callees with form T code (`code`) or in T0.
fn made_frames_equal(code: bool) {
    let (mut iso, fp) = setup(false, code);
    let object = global(&iso, "O");
    let sites = sites(fp);
    let (mut made, mut left) = (0, 0);
    let mut check = |iso: &mut Isolate, s: &Site, callee: u64, ok: bool, what: &str| {
        let cx = &mut iso.cx;
        let mut once = |budget: i64, limit: Option<*mut u64>, direct: bool| {
            // The receiver of the call is nothing for a bound function.
            prepare(cx, fp, s, callee, int32_bits(9), budget);
            // The accumulator that the text reads after entry 22, with the word of an earlier step.
            cx.tier.out_acc = MARK;
            let whole = cx.stack_limit;
            cx.stack_limit = limit.unwrap_or(whole);
            let before = state(cx, fp);
            let mut mark = 0;
            if direct {
                assert_eq!(call_frame(cx, fp, s), 0, "{what}");
                mark = cx.out_fp.addr() % 8;
                assert!(mark != 0 || state(cx, fp) == before, "{what}: no change");
            }
            let r = if direct && mark == 0 {
                0
            } else {
                call_push(cx, fp, s)
            };
            cx.stack_limit = whole;
            let _ = cx.rt().take_pending();
            let ran = !direct || mark != 0;
            assert!(
                !ran || r != 0 || cx.out_fp <= fp || cx.tier.out_acc == UNDEFINED,
                "{what}"
            );
            (r, state(cx, fp), mark)
        };
        // Again while another test has the fast paths of its isolate off.
        let mut run = |budget, limit, direct| {
            loop {
                let (r, on) = crate::call::with_all_fast_paths_on(|| once(budget, limit, direct));
                if on {
                    return r;
                }
                std::thread::sleep(std::time::Duration::from_micros(50));
            }
        };
        let (r, got, mark) = run(QUIET, None, true);
        if !ok {
            assert_eq!(mark, 0, "{what}: entry 22 makes the call");
            left += 1;
            return;
        }
        assert_eq!((r, mark), (0, 2), "{what}: entry 23 makes the frame");
        let (r, mut want, _) = run(QUIET, None, false);
        assert_eq!(r, 0, "{what}");
        assert_eq!(got.budget, QUIET - 2, "{what}");
        let word = (got.out_fp - top(fp).addr()) / 8;
        let at = word.strict_add_signed(slot::RETURN_PC);
        assert_eq!(got.words[at], native_of(MARKER.as_ptr()), "{what}");
        let new = core::ptr::with_exposed_provenance_mut::<u64>(got.out_fp);
        let end = word + FrameRef(new).info().register_count as usize;
        for (g, w) in got.words[end..].iter().zip(&mut want.words[end..]) {
            assert!([MARK, UNDEFINED].contains(g), "{what}: past the frame");
            *w = *g;
        }
        assert_eq!(got, want, "{what}");
        // The last frame that fits, and 1 slot too few.
        let end = top(fp).wrapping_add(end);
        assert_eq!(run(QUIET, Some(end), true).2, 2, "{what}: the frame fits");
        let few = Some(end.wrapping_sub(1));
        assert_eq!(run(QUIET, few, true).2, 0, "{what}: 1 slot too few");
        // The budgets at the edges: a poll is entry 22's, and so is a call that T0 records.
        for (budget, taken) in [
            (0, false),
            (2, false),
            (3, true),
            (BUDGET - CALL_WINDOW, true),
            (BUDGET - CALL_WINDOW + 1, false),
            (BUDGET, false),
        ] {
            let got = run(budget, None, true);
            assert_eq!(got.2 == 2, taken, "{what}: budget {budget}");
            assert!(!taken || got.1.budget == budget - 2, "{what}");
        }
        made += 1;
    };
    for (name, strict, ..) in CALLEES {
        let f = global(&iso, name);
        for s in &sites {
            for this in [UNDEFINED, NULL, object, int32_bits(7)] {
                // A wrapper object is entry 22's.
                let ok = strict || this != int32_bits(7);
                for n in [1, 2, 5] {
                    let args: Vec<u64> = (0..n).map(int32_bits).collect();
                    let b = crate::bound::new_bound_function(&mut iso.cx, f, this, &args).unwrap();
                    let argc = s.args.len();
                    let what = format!("{name} {:?} {argc} this {this:#x} {code} {n}", s.op);
                    check(&mut iso, s, b, ok, &what);
                }
            }
        }
    }
    assert!(made > 1000 && left > 100, "{made} {left}");
}

#[test]
fn t1_frame_a_result_0_changes_nothing() {
    guarded_for(60, || {
        let (mut iso, fp) = setup(false, true);
        // A function of another realm with form T code, and a bound function.
        let f = global(&iso, "s1");
        let cx = &mut iso.cx;
        let mut bind = |f, this, args: &[u64]| {
            crate::bound::new_bound_function(cx, f, this, args).expect("a bound function")
        };
        let bound = bind(f, UNDEFINED, &[]);
        let [bound_args, bound_twice, bound_number] = [
            bind(f, UNDEFINED, &[int32_bits(1)]),
            bind(bound, UNDEFINED, &[]),
            bind(f, int32_bits(1), &[]),
        ];
        let other = iso.with_cx(|cx| {
            let b = cx.create_realm()?;
            cx.with_realm(b, |cx| cx.run_script(program(), "t1f-other.js").map(|_| ()))?;
            cx.get(b, "s1").map(|v| v.bits())
        });
        let other = other.unwrap();
        let fi = function_info(other);
        crate::feedback::ensure(&iso.rt, 0, fi);
        // A function with form N code and a vector.
        let nested = global(&iso, "nested");
        let nested_fi = function_info(nested);
        crate::feedback::ensure(&iso.rt, 0, nested_fi);
        for (i, (fi, form)) in [(fi, CodeForm::Threaded), (nested_fi, CodeForm::Nested)]
            .into_iter()
            .enumerate()
        {
            let at = super::t1_site::code(CALLEES.len() + i);
            // SAFETY: nothing calls the function while it has the fake range.
            unsafe { install_code_form(&iso.rt, fi, DispatchKind::Baseline, form, at..at + 1) }
                .unwrap();
        }
        let s = sites(fp)
            .into_iter()
            .find(|s| s.op == Opcode::CallProperty1)
            .unwrap();
        let object = global(&iso, "O");
        let host = global(&iso, "host");
        let class = global(&iso, "C");
        let cold = global(&iso, "cold");
        let cx = &mut iso.cx;
        let [
            bound_host,
            bound_class,
            bound_nested,
            bound_cold,
            bound_other,
        ] = [host, class, nested, cold, other]
            .map(|f| crate::bound::new_bound_function(cx, f, UNDEFINED, &[]).unwrap());
        let cases: [(&str, u64, u64, i64); 31] = [
            ("undefined", UNDEFINED, object, QUIET),
            ("a number", int32_bits(5), object, QUIET),
            ("an object", object, object, QUIET),
            ("a host function at a poll", host, object, 0),
            ("a host function in the window", host, object, BUDGET),
            ("a bound function, taken", bound, object, QUIET),
            ("a bound function, taken, budget 3", bound, object, 3),
            ("a bound function, budget 2", bound, object, 2),
            ("a bound function at a poll", bound, object, 0),
            ("a bound function in the window", bound, object, BUDGET),
            (
                "a bound function with an argument in the window",
                bound_args,
                object,
                BUDGET,
            ),
            (
                "a bound function of a bound function",
                bound_twice,
                object,
                QUIET,
            ),
            ("a bound number for `this`", bound_number, object, QUIET),
            ("a bound host function", bound_host, object, QUIET),
            ("a bound class", bound_class, object, QUIET),
            (
                "a bound function with form N code",
                bound_nested,
                object,
                QUIET,
            ),
            (
                "a bound function that makes the vector",
                bound_cold,
                object,
                QUIET,
            ),
            (
                "a bound function of another realm",
                bound_other,
                object,
                QUIET,
            ),
            ("a class constructor", class, object, QUIET),
            ("a function with form N code", nested, object, QUIET),
            ("the call that makes the vector", cold, object, QUIET),
            ("a function of another realm", other, object, QUIET),
            ("a primitive receiver", f, int32_bits(1), QUIET),
            ("budget 1", f, object, 1),
            ("budget 0", f, object, 0),
            ("a negative budget", f, object, -3),
            ("the first call of the window", f, object, BUDGET),
            (
                "the last call of the window",
                f,
                object,
                BUDGET - CALL_WINDOW + 1,
            ),
            ("the units before the window", f, object, BUDGET + 20),
            ("a taken call", f, object, QUIET),
            (
                "the first call after the window",
                f,
                object,
                BUDGET - CALL_WINDOW,
            ),
        ];
        for (name, callee, this, budget) in cases {
            let calls =
                crate::object::is_function(callee).then(|| function_info(callee).invocations.get());
            let cx = &mut iso.cx;
            // The count of a callee with no vector must not give the 0 for another reason.
            let threshold = cx.feedback_threshold;
            if !name.contains("the vector") {
                cx.feedback_threshold = u32::MAX;
            }
            prepare(cx, fp, &s, callee, this, budget);
            let before = state(cx, fp);
            let r = call_frame(cx, fp, &s);
            cx.feedback_threshold = threshold;
            let taken = name.contains("taken") || name.contains("after the window");
            assert_eq!(r != 0, taken, "{name}");
            assert_eq!(state(cx, fp) == before, !taken, "{name}");
            let after =
                crate::object::is_function(callee).then(|| function_info(callee).invocations.get());
            assert_eq!(calls, after, "{name}");
        }
    });
}

/// The functions of [`super::t1_call::HOST`] with no mark.
static NO_MARK: crate::BuiltinTable =
    crate::BuiltinTable::new("no-mark", super::t1_call::HOST.modules);

/// `fcall`, a host function of an embedder that forwards as `Function.prototype.call`, has no mark
/// (`leaf::FORWARD`): entry 23 leaves its call with a FUNCTION as the receiver to entry 22, which pushes the
/// frame of that function.
#[test]
fn t1_frame_a_forwarder_with_no_mark_is_left_to_entry_22() {
    guarded_for(60, || {
        let (mut iso, fp) = setup_with(false, true, Some(&NO_MARK));
        let [fcall, cold, t1, object] = ["fcall", "cold", "t1", "O"].map(|n| global(&iso, n));
        let sites = sites(fp);
        // Its first run records it as the one of its realm.
        let s = sites.iter().find(|s| s.op == Opcode::CallProperty0);
        prepare(&mut iso.cx, fp, s.unwrap(), fcall, cold, QUIET);
        assert_ne!(call_push(&mut iso.cx, fp, s.unwrap()), 0);
        for s in sites.iter().filter(|s| s.receiver.is_some()) {
            let cx = &mut iso.cx;
            prepare(cx, fp, s, fcall, t1, QUIET);
            let before = state(cx, fp);
            assert_eq!(call_frame(cx, fp, s), 0, "{s:?}");
            assert_eq!(state(cx, fp), before, "{s:?}");
            assert_eq!(call_push(cx, fp, s), 0, "{s:?}");
            assert!(cx.out_fp.addr() > fp.addr(), "{s:?}: the frame of t1");
            // No FUNCTION: the host function runs, and throws.
            prepare(cx, fp, s, fcall, object, QUIET);
            let (r, on) = crate::call::with_all_fast_paths_on(|| call_frame(cx, fp, s));
            assert_eq!(r, 0, "{s:?}");
            assert!(!on || cx.out_fp.addr() % 8 == 1, "{s:?}: entry 23 runs it");
            let _ = cx.rt().take_pending();
            cx.out_fp = core::ptr::null_mut();
        }
    });
}

/// `hid` of [`super::t1_call::HOST`] with the mark of `Reflect.construct` (`leaf::CONSTRUCT`).
static CONSTRUCT_MARK: crate::BuiltinTable =
    crate::BuiltinTable::new("construct-mark", super::t1_call::HOST.modules).with_leaves(&[(
        crate::BuiltinId::new(104, 3),
        crate::leaf::forms::REFLECT_CONSTRUCT,
    )]);

/// Entry 22 pushes the frame of the constructor (`slow::call`, `reflect_construct`), as T0 does. In entry 23
/// the builtin would run a default constructor that T0 passes, with 1 budget unit more.
#[test]
fn t1_frame_reflect_construct_is_left_to_entry_22() {
    guarded_for(60, || {
        let (mut iso, fp) = setup_with(false, true, Some(&CONSTRUCT_MARK));
        let [marked, plain, object] = ["hid", "mark", "O"].map(|n| global(&iso, n));
        for s in sites(fp) {
            let cx = &mut iso.cx;
            for (callee, runs) in [(marked, false), (plain, true)] {
                let mut kept = || {
                    prepare(cx, fp, &s, callee, object, QUIET);
                    let before = state(cx, fp);
                    assert_eq!(call_frame(cx, fp, &s), 0, "{s:?}");
                    let _ = cx.rt().take_pending();
                    state(cx, fp) == before
                };
                let (kept, on) = crate::call::with_all_fast_paths_on(&mut kept);
                assert!(kept != runs || (runs && !on), "{s:?}: {callee:x}");
                cx.out_fp = core::ptr::null_mut();
            }
        }
    });
}

/// With the fast paths of the isolate off, entry 23 runs no host call and makes no frame of a bound
/// function with arguments: it changes nothing, and entry 22 makes the call.
#[test]
fn t1_frame_the_switch_leaves_these_calls_to_entry_22() {
    guarded_for(60, || {
        let (mut iso, fp) = setup(false, true);
        iso.register_host_function("charCodeAt", 1, crate::abi::strings::char_code_at);
        let [host, leaf, f] = ["host", "charCodeAt", "t1"].map(|name| global(&iso, name));
        let bound = crate::bound::new_bound_function(&mut iso.cx, f, UNDEFINED, &[NULL]).unwrap();
        for on in [true, false] {
            iso.with_cx(|cx| {
                cx.set_human_fast_paths(on);
                Ok(())
            })
            .unwrap();
            let cx = &mut iso.cx;
            for callee in [host, leaf, bound] {
                for s in sites(fp) {
                    let mut call = || {
                        let text = crate::string::new_string(cx.rt(), "text");
                        prepare(cx, fp, &s, callee, text, QUIET);
                        let before = state(cx, fp);
                        assert_eq!(call_frame(cx, fp, &s), 0, "{s:?}");
                        let _ = cx.rt().take_pending();
                        state(cx, fp) == before
                    };
                    if on {
                        // Again while another test has the fast paths of its isolate off.
                        let kept = loop {
                            let (kept, on) = crate::call::with_all_fast_paths_on(&mut call);
                            if on {
                                break kept;
                            }
                            std::thread::yield_now();
                        };
                        assert!(!kept, "{s:?}: {callee:x}");
                    } else {
                        assert!(call(), "{s:?}: {callee:x}");
                    }
                }
            }
        }
        iso.with_cx(|cx| {
            cx.set_human_fast_paths(true);
            Ok(())
        })
        .unwrap();
    });
}

/// The count in the Call slot of the instruction at `off` of frame `fp`.
pub(super) fn call_count(fp: *mut u64, off: u32) -> i32 {
    let fi = FrameRef(fp).info();
    let v = crate::feedback::vector(fi).expect("a vector");
    // SAFETY: as in `sites`.
    let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    let insn = ep9_bytecode::decode_at(code, off).expect("verified code");
    let operands = insn.opcode.info().operands;
    let slot = operands
        .iter()
        .position(|o| matches!(o.kind, ep9_bytecode::OperandKind::Slot))
        .expect("a call has a slot");
    crate::frame::int32_of(crate::feedback::value(v, insn.operand(slot) as u32))
}

#[test]
fn t1_frame_the_unit_and_the_window_are_those_of_t0() {
    guarded_for(60, || {
        let (mut iso, fp) = setup(true, true);
        let f = global(&iso, "t2");
        let s = sites(fp)
            .into_iter()
            .find(|s| s.op == Opcode::CallUndefinedReceiver2)
            .unwrap();
        let edge = BUDGET - CALL_WINDOW;
        let budgets = [
            BUDGET + 64,
            BUDGET + 1,
            BUDGET,
            BUDGET - 1,
            edge + 2,
            edge + 1,
            edge,
            edge - 1,
            3,
            2,
            1,
            0,
        ];
        let (mut direct, mut records) = (0, 0);
        for budget in budgets {
            let count = call_count(fp, s.off);
            let cx = &mut iso.cx;
            prepare(cx, fp, &s, f, UNDEFINED, budget);
            assert_eq!(call_push(cx, fp, &s), 0, "budget {budget}");
            let after = cx.budget;
            let recorded = call_count(fp, s.off) != count;
            records += u32::from(recorded);
            let cx = &mut iso.cx;
            prepare(cx, fp, &s, f, UNDEFINED, budget);
            let taken = call_frame(cx, fp, &s) != 0;
            assert_eq!(taken, (2..=edge).contains(&budget), "budget {budget}");
            if taken {
                assert!(!recorded, "budget {budget}: T0 records the call");
                assert_eq!((cx.budget, after), (budget - 1, budget - 1));
                direct += 1;
            } else {
                assert_eq!(cx.budget, budget, "the unit is entry 22's");
            }
        }
        assert_eq!((direct, records), (4, 4), "the edges");
    });
}

#[test]
fn t1_frame_the_count_of_a_callee_with_no_vector() {
    guarded_for(60, || {
        let (mut iso, fp) = setup(false, true);
        let cold = global(&iso, "cold");
        let fi = function_info(cold);
        assert!(fi.feedback.get().is_null());
        let s = sites(fp)
            .into_iter()
            .find(|s| s.op == Opcode::CallUndefinedReceiver1)
            .unwrap();
        // (the count before the call, the threshold, the count after it; `None`: a result 0)
        for (calls, threshold, after) in [
            (0, 8, Some(1)),
            (6, 8, Some(7)),
            (7, 8, None),
            (0, 1, None),
            (0, 0, None),
            (5, u32::MAX, Some(6)),
        ] {
            let what = format!("{calls} of {threshold}");
            let cx = &mut iso.cx;
            cx.feedback_threshold = threshold;
            prepare(cx, fp, &s, cold, UNDEFINED, QUIET);
            let before = state(cx, fp);
            fi.invocations.set(calls);
            let r = call_frame(cx, fp, &s);
            assert_eq!(r, u64::from(after.is_some()), "{what}");
            assert_eq!(fi.invocations.get(), after.unwrap_or(calls), "{what}");
            if after.is_none() {
                assert_eq!(state(cx, fp), before, "{what}");
                let bound = crate::bound::new_bound_function(cx, cold, UNDEFINED, &[NULL]).unwrap();
                prepare(cx, fp, &s, bound, UNDEFINED, QUIET);
                let before = state(cx, fp);
                assert_eq!(call_frame(cx, fp, &s), 0, "{what}: bound");
                assert_eq!(state(cx, fp), before, "{what}: bound");
                assert_eq!(fi.invocations.get(), calls, "{what}: bound");
                continue;
            }
            // Entry 22 counts the same.
            prepare(cx, fp, &s, cold, UNDEFINED, QUIET);
            fi.invocations.set(calls);
            assert_eq!(call_push(cx, fp, &s), 0, "{what}");
            assert_eq!(Some(fi.invocations.get()), after, "{what}");
            assert!(fi.feedback.get().is_null(), "{what}");
            // So does the frame of a bound function with a bound argument.
            let bound = crate::bound::new_bound_function(cx, cold, UNDEFINED, &[NULL]).unwrap();
            let (made, on) = loop {
                fi.invocations.set(calls);
                prepare(cx, fp, &s, bound, UNDEFINED, QUIET);
                let made = crate::call::with_all_fast_paths_on(|| call_frame(cx, fp, &s));
                if made.1 {
                    break made;
                }
            };
            assert!(
                made == 0 && on && cx.out_fp.addr() % 8 == 2,
                "{what}: bound"
            );
            assert_eq!(Some(fi.invocations.get()), after, "{what}: bound");
            // A call that does not fit, or that polls, counts nothing.
            fi.invocations.set(calls);
            let limit = cx.stack_limit;
            prepare(cx, fp, &s, cold, UNDEFINED, QUIET);
            cx.stack_limit = top(fp).wrapping_add(4);
            assert_eq!(call_frame(cx, fp, &s), 0, "{what}: no room");
            cx.stack_limit = limit;
            prepare(cx, fp, &s, cold, UNDEFINED, 1);
            assert_eq!(call_frame(cx, fp, &s), 0, "{what}: a poll");
            assert_eq!(fi.invocations.get(), calls, "{what}");
        }
        fi.invocations.set(0);
    });
}

/// The result of a call of `s`, and what it left: the state, the Call slot of the site, the
/// message of the pending exception (then cleared).
type HostCall = (u64, State, u64, (u64, u64), Option<String>);

/// Runs the entry of a call with the opcode byte `op`. Each entry 22 counts its call 1 time in a
/// `tier-stats` build (`dsl::count_step`), also when entry 23 ran it. The counts are process
/// totals, so more of them is no failure.
fn counted(op: Opcode, call: impl FnOnce() -> u64) -> u64 {
    let steps = || crate::tier::step_counts()[op as usize];
    let before = steps();
    let r = call();
    assert!(
        !crate::tier::STATS || steps() > before,
        "no count of {op:?}"
    );
    r
}

/// How [`host_call`] runs the call.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Way {
    /// The offset slot, then the lean step of the opcode: the T0 call path.
    Table,
    /// Entry 22 alone.
    Push,
    /// Entry 23, which gives 0 for a host callee, then entry 22: the way of the T1 text. The value:
    /// entry 23 makes the call.
    Direct(bool),
    /// Entry 26, as a site of T1 text calls it.
    Site,
}

/// The call of `s` on one [`Way`].
fn host_call(iso: &mut Isolate, fp: *mut u64, s: &Site, way: Way) -> HostCall {
    let fi = FrameRef(fp).info();
    let v = crate::feedback::vector(fi).expect("a vector");
    // SAFETY: the code of a bytecode FunctionInfo is `code_len` bytes of verified bytecode.
    let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    let insn = ep9_bytecode::decode_at(code, s.off).expect("verified code");
    let slot = insn.operand(insn.operand_count() - 1) as u32;
    crate::feedback::set_slot(&iso.rt, v, slot, UNDEFINED, UNDEFINED);
    let cx = &mut iso.cx;
    let r = counted(s.op, || {
        if way == Way::Site {
            return super::t1_site::site(cx, fp, s).0;
        }
        if way != Way::Table {
            if let Way::Direct(runs) = way {
                let (r, on) = crate::call::with_all_fast_paths_on(|| call_frame(cx, fp, s));
                assert_eq!(r, 0, "{s:?}");
                let ran = cx.out_fp.addr() % 8 == 1;
                assert!(ran == runs || !on, "{s:?}: entry 23 ran: {ran}");
            }
            let r = call_push(cx, fp, s);
            assert_eq!(cx.out_fp.addr() % 8, 0, "{s:?}: the mark of entry 23 stays");
            return r;
        }
        let resume = MARKER.as_ptr().addr() + crate::interp::MARKER_LEN;
        // SAFETY: as in `entry`: the lean step of the call at `off` of the live top frame `fp`.
        unsafe {
            *fp.offset(slot::BYTECODE_OFFSET) = int32_bits(s.off as i32);
            crate::interp::step_call::TABLE[s.op as usize](
                cx,
                fi.code.add(s.off as usize),
                fp,
                resume as u64,
            )
        }
    });
    let mut after = state(cx, fp);
    if r != 0 {
        // No state: the text reads only the result.
        (after.out_fp, after.out_pc) = (0, 0);
    }
    let site = (
        crate::feedback::key(v, slot),
        crate::feedback::value(v, slot),
    );
    let acc = if r == 0 { cx.tier.out_acc } else { 0 };
    let thrown = cx.rt().take_pending();
    let thrown = (thrown != 0).then(|| {
        let (site, stack) = crate::error::describe_exception(cx, thrown);
        format!("{:?} {stack:?}", site.map(|s| s.offset))
    });
    (r, after, acc, site, thrown)
}

#[test]
fn t1_frame_a_host_method_is_the_t0_call() {
    use crate::{Args, JsResult, Local};
    // The words of the host frame, which stay above the top frame, show the receiver.
    fn last<'s>(
        _: &mut crate::Cx<'s>,
        _: Local<'s>,
        args: Args<'s>,
        _: Local<'s>,
    ) -> JsResult<Local<'s>> {
        Ok(args.get(args.len().wrapping_sub(1)))
    }
    fn thrower<'s>(
        cx: &mut crate::Cx<'s>,
        _: Local<'s>,
        _: Args<'s>,
        _: Local<'s>,
    ) -> JsResult<Local<'s>> {
        Err(cx.throw_type_error("planned"))
    }
    guarded_for(60, || {
        for full in [false, true] {
            let (mut iso, fp) = setup(full, false);
            iso.register_host_function("last", 2, last);
            iso.register_host_function("thrower", 0, thrower);
            let receivers = [
                UNDEFINED,
                int32_bits(7),
                global(&iso, "O"),
                global(&iso, "cold"),
                global(&iso, "last"),
            ];
            let (mut done, mut thrown) = (0, 0);
            for s in sites(fp) {
                for name in ["last", "thrower"] {
                    let f = global(&iso, name);
                    for this in receivers {
                        // No poll: each poll takes another jitter from the isolate.
                        for budget in [
                            QUIET,
                            1,
                            BUDGET + 20,
                            BUDGET,
                            BUDGET - CALL_WINDOW + 1,
                            BUDGET - CALL_WINDOW,
                        ] {
                            let what = format!("{name} {s:?} this {this:#x} at {budget} {full}");
                            prepare(&mut iso.cx, fp, &s, f, this, budget);
                            let want = host_call(&mut iso, fp, &s, Way::Table);
                            // Not a poll or a call that T0 records.
                            let runs = (1..=BUDGET - CALL_WINDOW).contains(&budget);
                            for way in [Way::Push, Way::Direct(runs), Way::Site] {
                                prepare(&mut iso.cx, fp, &s, f, this, budget);
                                let got = host_call(&mut iso, fp, &s, way);
                                assert_eq!(got, want, "{way:?} {what}");
                            }
                            let got = want;
                            assert_eq!(got.0 == 0, name == "thrower", "{what}");
                            done += u32::from(got.0 != 0);
                            thrown += u32::from(got.0 == 0);
                        }
                    }
                }
            }
            assert_eq!((done, thrown), (15 * 30, 15 * 30));
        }
    });
}

/// A receiver or an argument, made new for each call.
type Make = fn(&mut Cx) -> u64;

#[test]
fn t1_frame_a_leaf_form_is_the_t0_call() {
    use crate::object::{array_len, array_set, new_array};
    fn array(cx: &Cx, holey: bool) -> u64 {
        let a = new_array(cx.rt(), 2);
        array_set(cx.rt(), a, u32::from(holey), int32_bits(5));
        a
    }
    fn iterator(cx: &Cx, over: u64, steps: u32) -> u64 {
        let it = crate::natives::new_array_iterator(cx.rt(), over);
        let (target, _) = crate::object::iterator_state(it);
        crate::object::set_iterator_state(cx.rt(), it, target, steps);
        it
    }
    let int: Make = |_| int32_bits(1);
    let text: Make = |cx| crate::string::new_string(cx.rt(), "abc");
    let list: Make = |cx| array(cx, false);
    // The callee, the receiver, the argument if the call has one, and a leaf form answers.
    let cases: [(&str, Make, Option<Make>, bool); 15] = [
        ("charCodeAt", text, Some(int), true),
        // Not in the text, and no number: the host call.
        ("charCodeAt", text, Some(|_| int32_bits(3)), false),
        ("charCodeAt", text, Some(|_| NULL), false),
        ("charCodeAt", |_| NULL, Some(int), false),
        // Another argument count.
        ("charCodeAt", text, None, false),
        ("push", list, Some(int), true),
        ("push", list, None, false),
        ("push", |_| NULL, Some(int), false),
        ("next", |cx| iterator(cx, array(cx, false), 0), None, true),
        ("next", |cx| iterator(cx, array(cx, false), 1), None, true),
        // A hole: no prototype has an index key.
        ("next", |cx| iterator(cx, array(cx, true), 0), None, true),
        // An iterated object with no `length` of its own.
        (
            "next",
            |cx| {
                let o = crate::object::new_plain_object(cx.rt());
                iterator(cx, o, 0)
            },
            None,
            false,
        ),
        (
            "next",
            |cx| iterator(cx, array(cx, false), 0),
            Some(int),
            false,
        ),
        ("next", list, None, false),
        ("next", |_| UNDEFINED, None, false),
    ];
    guarded_for(60, move || {
        let (mut iso, fp) = setup(false, false);
        let hits = || crate::call::LEAF_HITS.with(|h| h.replace(0));
        let mut runs = [0; 2];
        iso.register_host_function("charCodeAt", 1, crate::abi::strings::char_code_at);
        iso.register_host_function("push", 1, crate::natives::array_push);
        iso.register_host_function("next", 0, crate::natives::iterator_next);
        for (name, make, argument, leaf) in cases {
            let f = global(&iso, name);
            for s in sites(fp) {
                if s.args.len() != usize::from(argument.is_some()) {
                    continue;
                }
                let what = format!("{name} {s:?} {leaf}");
                // The result, the receiver after the call, and the rest of what the call left. An
                // object result shows its fields.
                let mut call = |way, room: Option<usize>| {
                    let cx = &mut iso.cx;
                    let this = make(cx);
                    prepare(cx, fp, &s, f, this, QUIET);
                    if let Some(a) = argument {
                        let a = a(cx);
                        // SAFETY: a register of the live frame `fp`.
                        unsafe { *fp.offset(s.args[0]) = a };
                    }
                    let _ = hits();
                    let limit = cx.stack_limit;
                    cx.stack_limit = room.map_or(limit, |n| top(fp).wrapping_add(n));
                    // The frame that a walk of the GC starts at, as an earlier call left it.
                    cx.rt().stack().set_fp(core::ptr::null_mut());
                    let (r, mut after, acc, _, thrown) = host_call(&mut iso, fp, &s, way);
                    let published = iso.cx.rt().stack().fp();
                    iso.cx.rt().stack().set_fp(fp);
                    iso.cx.stack_limit = limit;
                    let n = hits();
                    // `next` allocates its result: its form has published the frame of the call.
                    assert!(n == 0 || name != "next" || published == fp, "{what}");
                    // The words of a host frame may hold the new objects. A form that reads nothing
                    // of the frame of the caller needs no offset there.
                    after.words.clear();
                    if n > 0 {
                        after.offset = 0;
                    }
                    let mut shown = |v: u64| match v {
                        0 => String::from("a throw"),
                        v if crate::kinds::is_string(v) => String::from("a string"),
                        v if crate::kinds::is_array(v) => format!("{}", array_len(v)),
                        v if crate::object::is_iterator(v) => {
                            format!("{:?}", crate::object::iterator_state(v).1)
                        }
                        v if crate::object::is_object(v) => iso
                            .with_cx(|cx| {
                                let o: crate::Local<'_, crate::JsObject> =
                                    crate::Local::from_bits(v);
                                let (v, d): (crate::Local, crate::Local) =
                                    (cx.get(o, "value")?, cx.get(o, "done")?);
                                Ok(format!("{:x} {:x}", v.bits(), d.bits()))
                            })
                            .unwrap(),
                        v => format!("{v:x}"),
                    };
                    let r = shown(r);
                    ((r, shown(this), after, acc, thrown), n)
                };
                let (want, table) = call(Way::Table, None);
                let (got, direct) = call(Way::Direct(true), None);
                assert_eq!(got, want, "{what}");
                let (got, site) = call(Way::Site, None);
                let mut whole = want.clone();
                if site > table {
                    // A form for a list call: nothing reads the offset slot.
                    whole.2.offset = 0;
                }
                assert_eq!(got, whole, "{what}: a site");
                // The last host frame that fits, and 1 slot too few: the RangeError.
                let size = s.args.len() + 1 + HEADER;
                for room in [size, size - 1] {
                    let want = call(Way::Table, Some(room)).0;
                    assert_eq!(
                        want.0 == "a throw",
                        room < size || want.4.is_some(),
                        "{what}"
                    );
                    for way in [Way::Direct(true), Way::Site] {
                        let (got, hits) = call(way, Some(room));
                        let mut want = want.clone();
                        if hits > table {
                            want.2.offset = 0;
                        }
                        assert_eq!(got, want, "{what}: {way:?}: {room} slots");
                    }
                }
                // In T0 and in entry 23 a form is for the opcodes with no list, in entry 26 for each call.
                let short = ![
                    Opcode::CallProperty,
                    Opcode::CallAnyReceiver,
                    Opcode::CallUndefinedReceiver,
                ]
                .contains(&s.op);
                let takes = leaf && short && s.receiver.is_some();
                assert_eq!(
                    (table, direct),
                    (u64::from(takes), u64::from(takes)),
                    "{what}"
                );
                let takes_list = leaf && s.receiver.is_some();
                assert_eq!(site, u64::from(takes_list), "{what}: a site");
                runs[usize::from(takes)] += 1;
            }
        }
        assert!(runs[0] > 20 && runs[1] == 5, "{runs:?}");
    });
}

#[test]
fn t1_frame_the_short_ways_of_the_t0_path_are_its_general_way() {
    guarded_for(60, || {
        for code in [true, false] {
            short_ways_equal(code);
        }
    });
}

/// Each call of [`sites`] through the function that its cold handler calls (`slow::call_property`,
/// `slow::call_undefined`, else `slow::call`), against `slow::call` with the fast paths off, which
/// decodes the instruction and copies the arguments (`do_call`): bytecode callees with form T code
/// (`code`) or in T0, and bound functions of them, of a host function, of a bound function, of a class.
fn short_ways_equal(code: bool) {
    use crate::interp::slow;
    let (mut iso, fp) = setup(false, code);
    let object = global(&iso, "O");
    let host = global(&iso, "host");
    let mut callees: Vec<(String, u64, bool)> = Vec::new();
    let functions = ["s0", "s3", "t1", "t2", "cold", "C"].map(|name| (name, global(&iso, name)));
    let bare = global(&iso, "bare");
    if code && !cfg!(feature = "spike-native") {
        // A class with form T code, and a function with form T code and no vector.
        crate::feedback::ensure(&iso.rt, 0, function_info(functions[5].1));
        for (i, f) in [functions[5].1, bare].into_iter().enumerate() {
            let (fi, at) = (function_info(f), super::t1_site::code(8 + i));
            let (kind, form) = (DispatchKind::Baseline, CodeForm::Threaded);
            // SAFETY: nothing calls the function while it has the fake range.
            unsafe { install_code_form(&iso.rt, fi, kind, form, at..at + 1) }.unwrap();
        }
    }
    callees.push(("bare".into(), bare, false));
    {
        let mut bind = |f, this, n: i32| {
            let args: Vec<u64> = (0..n).map(int32_bits).collect();
            crate::bound::new_bound_function(&mut iso.cx, f, this, &args).unwrap()
        };
        for (name, f) in functions {
            callees.push((name.into(), f, false));
            for n in [0, 1, 2, 5] {
                for this in [UNDEFINED, object, int32_bits(7)] {
                    // The short way takes no class, no wrapper object, and no call that makes the
                    // vector.
                    let sloppy = name.starts_with('s') || name == "cold";
                    let direct = name != "C" && !(sloppy && this == int32_bits(7));
                    callees.push((
                        format!("bound {name} {n} {this:x}"),
                        bind(f, this, n),
                        direct,
                    ));
                }
            }
        }
        let f = functions[3].1;
        let twice = bind(f, object, 1);
        callees.push(("bound twice".into(), bind(twice, object, 1), false));
        callees.push(("bound host".into(), bind(host, object, 1), true));
    }
    // The GC does not see the list.
    let keep = crate::object::new_array(&iso.rt, 0);
    for (i, &(_, f, _)) in callees.iter().enumerate() {
        crate::object::array_set(&iso.rt, keep, i as u32, f);
    }
    let mut taken = [0; 2];
    let threshold = iso.cx.feedback_threshold;
    for (name, f, direct) in callees {
        // `bare` gets no vector: each call of it counts.
        iso.cx.feedback_threshold = if name == "bare" { u32::MAX } else { threshold };
        for s in sites(fp) {
            for budget in [QUIET, 3, 2, 1] {
                let what = format!("{name} {:?} {} at {budget} {code}", s.op, s.args.len());
                let mut run = |fast: bool| {
                    iso.with_cx(|cx| {
                        cx.set_human_fast_paths(fast);
                        Ok(())
                    })
                    .unwrap();
                    let cx = &mut iso.cx;
                    prepare(cx, fp, &s, f, object, budget);
                    let calls = function_info(bare).invocations.replace(0);
                    let pc = FrameRef(fp).info().code.wrapping_add(s.off as usize);
                    let short = fast && budget > 0;
                    // SAFETY: `pc` is the call `s` of the live top frame `fp`, whose operands
                    // `prepare` set; the budget is above 0.
                    let r = unsafe {
                        match s.op {
                            Opcode::CallProperty0 if short => {
                                slow::call_property::<0>(cx, fp, pc, object, UNDEFINED)
                            }
                            Opcode::CallProperty1 if short => {
                                slow::call_property::<1>(cx, fp, pc, object, UNDEFINED)
                            }
                            Opcode::CallProperty2 if short => {
                                slow::call_property::<2>(cx, fp, pc, object, UNDEFINED)
                            }
                            Opcode::CallUndefinedReceiver0 if short => {
                                slow::call_undefined::<0>(cx, fp, pc, UNDEFINED)
                            }
                            Opcode::CallUndefinedReceiver1 if short => {
                                slow::call_undefined::<1>(cx, fp, pc, UNDEFINED)
                            }
                            Opcode::CallUndefinedReceiver2 if short => {
                                slow::call_undefined::<2>(cx, fp, pc, UNDEFINED)
                            }
                            _ => slow::call(cx, fp, pc, UNDEFINED),
                        }
                    };
                    let after = state(cx, fp);
                    let thrown = cx.rt().take_pending();
                    let thrown = (thrown != 0)
                        .then(|| format!("{:?}", crate::error::describe_exception(cx, thrown)));
                    // The end of the new frame: the fill may write undefined to slots past it.
                    let end = if after.out_fp > fp.addr() {
                        let new = FrameRef(cx.out_fp).info().register_count as usize;
                        (after.out_fp - top(fp).addr()) / 8 + new
                    } else {
                        0
                    };
                    let calls = function_info(bare).invocations.replace(calls);
                    (r, after, thrown, end, calls)
                };
                let want = run(false);
                let mut got = run(true);
                if want.3 != 0 {
                    for (g, w) in got.1.words[want.3..]
                        .iter_mut()
                        .zip(&want.1.words[want.3..])
                    {
                        assert!([MARK, UNDEFINED].contains(g), "{what}: past the frame");
                        *g = *w;
                    }
                } else {
                    // The words of a host frame that is gone.
                    got.1.words.clone_from(&want.1.words);
                }
                if want.3 != 0 {
                    // Each way made a wrapper object of its own for a number as `this`.
                    let word = (want.1.out_fp - top(fp).addr()) / 8;
                    let at = word.strict_add_signed(slot::RECEIVER);
                    let (g, w) = (&mut got.1.words[at], want.1.words[at]);
                    if *g != w && !direct {
                        assert!(crate::object::is_object(*g) && crate::object::is_object(w));
                        *g = w;
                    }
                }
                // A poll gives a new budget, with the next jitter of the isolate.
                if want.1.budget > budget {
                    assert!(got.1.budget > budget, "{what}");
                    got.1.budget = want.1.budget;
                }
                // The offset of a caller in T0 is in the return pc of the new frame: the direct ways
                // write no offset slot.
                if want.3 != 0 && got.1.offset == int32_bits(0) {
                    got.1.offset = want.1.offset;
                }
                assert_eq!(got, want, "{what}");
                taken[usize::from(want.3 != 0)] += u32::from(direct);
            }
        }
    }
    core::hint::black_box(keep);
    assert!(taken[0] > 40 && taken[1] > 500, "{taken:?}");
}

#[test]
fn t1_frame_the_layout() {
    use core::mem::offset_of;
    assert_eq!(
        (
            layout::RT_CALL_FRAME,
            offset_of!(layout::RuntimeTable, tail.call_frame),
            size_of::<layout::RuntimeTable>()
        ),
        (184, 184, 264)
    );
    let s = Site {
        off: 0,
        op: Opcode::CallProperty,
        callee: -9,
        receiver: Some(3),
        args: vec![4, 5],
        registers: 300,
    };
    assert_eq!(s.word(), 300 << 40 | 2 << 32 | 4 << 16 | 0xfff7);
    let stubs = [
        layout::STUB_RESUME_NATIVE,
        layout::STUB_ENTER_NATIVE,
        layout::STUB_CONSTRUCT_RETURN,
    ];
    assert_eq!(stubs, [0xFB, 0xFD, 0xFE]);
    // With the feature `tier-stats` the counts grow with the other tests of the process.
    let counts = crate::tier::call_frame_counts();
    assert!(crate::tier::STATS || counts == [0; 9]);
    assert_eq!(layout::CALL_FRAME_T0, 1);
    assert_eq!(layout::FI_SLOT_FORM, layout::FI_SLOT_KIND + 1);
    assert_eq!(layout::SLOT_FORM_THREADED, crate::dispatch::FORM_THREADED);
    assert_eq!((layout::KIND_OBJECT, layout::KIND_OBJECT_LAST), (16, 63));
}

/// Pushes a frame of the global function `name` above the live frame `fp`, with `return_pc`.
fn push_above(iso: &Isolate, fp: *mut u64, name: &str, return_pc: *const u8) -> *mut u64 {
    let f = global(iso, name);
    // SAFETY: the slots above the live frame `fp` are free, and no argument is read.
    let callee = unsafe {
        crate::call::push_frame(
            top(fp),
            iso.cx.stack_limit,
            function_info(f),
            f,
            UNDEFINED,
            0,
            |_| UNDEFINED,
            fp,
            return_pc,
            function_context(f),
            UNDEFINED,
        )
    };
    callee.expect("the frame fits")
}

/// A direct call is one from form T code, or one of the function itself, which is direct once it
/// has code. Every other caller goes through the dispatch.
#[test]
fn t1_frame_the_reason_of_a_sample_names_the_caller() {
    use crate::interp::CONSTRUCT_RETURN_STUB;
    use crate::tier::HotReason::{CallPoll, DispatchCall};
    use crate::tier::{callee_reason, caller_reason};
    guarded_for(60, || {
        let (iso, fp) = setup(false, true);
        let info = |name: &str| function_info(global(&iso, name));
        let (code, cold, caller) = (info("s0"), info("cold"), info("caller"));
        // `caller` runs in T0 and calls a function with code, one without, and itself.
        assert_eq!(callee_reason(fp, code), DispatchCall);
        assert_eq!(callee_reason(fp, cold), DispatchCall);
        assert_eq!(callee_reason(fp, caller), CallPoll);
        // Rust called it.
        assert_eq!(caller_reason(fp), DispatchCall);
        // A frame of each function above it, with each return pc.
        let bytecode = caller.code;
        for (name, return_pc, want) in [
            ("s0", MARKER.as_ptr(), CallPoll),
            ("cold", MARKER.as_ptr(), CallPoll),
            ("cold", bytecode, DispatchCall),
            ("caller", bytecode, CallPoll),
            ("caller", EXIT_STUB.as_ptr(), DispatchCall),
            ("caller", CONSTRUCT_RETURN_STUB.as_ptr(), DispatchCall),
        ] {
            let callee = push_above(&iso, fp, name, return_pc);
            assert_eq!(caller_reason(callee), want, "{name}");
        }
        // `s0` has form T code, so each callee of its frame is called directly.
        let s0 = push_above(&iso, fp, "s0", bytecode);
        assert_eq!(callee_reason(s0, cold), CallPoll);
        // A constructor names the function with its construct, through the stub frame of the construct
        // (only its return pc counts, so a frame of `cold` stands for it).
        for (stub_pc, from_s0, want) in [
            (MARKER.as_ptr(), false, CallPoll),
            (bytecode, true, CallPoll),
            (bytecode, false, DispatchCall),
            (EXIT_STUB.as_ptr(), false, DispatchCall),
        ] {
            let below = if from_s0 {
                push_above(&iso, fp, "s0", bytecode)
            } else {
                fp
            };
            let stub = push_above(&iso, below, "cold", stub_pc);
            for name in ["C", "cold"] {
                let callee = push_above(&iso, stub, name, CONSTRUCT_RETURN_STUB.as_ptr());
                assert_eq!(caller_reason(callee), want, "{name}");
            }
        }
    });
}

/// The cold body of a step sees the return pc of its form (`native::step_cold`): the `Exit` stub in
/// a frame with no form T code, whose caller is Rust, and the own one in a form T frame. After the
/// step the slot is as before.
#[test]
fn t1_frame_a_cold_step_sees_the_return_pc_of_its_form() {
    thread_local!(static SEEN: core::cell::Cell<u64> = const { core::cell::Cell::new(0) });
    // SAFETY: the header slot of the live frame `fp`.
    let return_pc = |fp: *mut u64| unsafe { *fp.offset(slot::RETURN_PC) };
    /// # Safety
    /// `fp` is a live frame.
    unsafe fn body(cx: &mut crate::interp::Cx, pc: *const u8, fp: *mut u64, _: u64) -> u64 {
        // SAFETY: caller contract.
        SEEN.set(unsafe { *fp.offset(slot::RETURN_PC) });
        (cx.out_fp, cx.out_pc) = (fp, pc.wrapping_add(1));
        int32_bits(7)
    }
    guarded_for(60, move || {
        let (mut iso, fp) = setup(false, true);
        let bytecode = function_info(global(&iso, "caller")).code;
        for (name, own) in [("s0", true), ("cold", false)] {
            let f = push_above(&iso, fp, name, bytecode);
            let (before, pc) = (return_pc(f), FrameRef(f).info().code);
            assert_ne!(before, crate::frame::native_of(EXIT_STUB.as_ptr()));
            // SAFETY: `f` is the live top frame, and `body` leaves it so.
            let r = unsafe { crate::native::step_cold(&mut iso.cx, pc, f, UNDEFINED, body, 1) };
            assert_eq!(r, int32_bits(7), "{name}: the plain result");
            let exit = crate::frame::native_of(EXIT_STUB.as_ptr());
            assert_eq!(SEEN.get(), if own { before } else { exit }, "{name}");
            assert_eq!(return_pc(f), before, "{name}: after the step");
        }
    });
}

// ---- entry 25: the direct construct ---------------------------------------------------------

/// A `Construct` of `caller`: the site as entry 25 gets it, and its Call slot.
pub(super) fn construct_sites(fp: *mut u64) -> Vec<(Site, u32)> {
    let fi = FrameRef(fp).info();
    // SAFETY: as in `sites`.
    let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    ep9_bytecode::Instructions::new(code)
        .map(|i| i.expect("verified code"))
        .filter(|i| i.opcode == Opcode::Construct)
        .map(|i| {
            let first = i.operand(1) as isize;
            let site = Site {
                off: i.offset,
                op: i.opcode,
                callee: i.operand(0) as isize,
                receiver: None,
                args: (0..i.operand(2) as isize).map(|k| first + k).collect(),
                registers: fi.register_count,
            };
            (site, i.operand(3) as u32)
        })
        .collect()
}

/// Entry 25 for `s` with the Call slot `slot` and the new.target of the last [`prepare_construct`].
fn construct_frame(cx: &mut Cx, fp: *mut u64, s: &Site, slot: u32) -> u64 {
    let word = s.word() | u64::from(slot) << layout::CONSTRUCT_FRAME_SLOT;
    entry(cx, layout::RT_CONSTRUCT_FRAME, fp, s.off, word)
}

/// [`prepare`] for a construct of `callee` with `new_target`.
pub(super) fn prepare_construct(
    cx: &mut Cx,
    fp: *mut u64,
    s: &Site,
    callee: u64,
    new_target: u64,
    b: i64,
) {
    prepare(cx, fp, s, callee, UNDEFINED, b);
    cx.tier.out_acc = new_target;
}

/// Puts the Call slot `slot` of `caller` back to (`key`, `value`).
pub(super) fn set_record(iso: &Isolate, fp: *mut u64, slot: u32, key: u64, value: u64) {
    let v = crate::feedback::vector(FrameRef(fp).info()).expect("a vector");
    crate::feedback::set_slot(&iso.rt, v, slot, key, value);
}

/// The word index of `Cx::out_fp`, moved by `i` slots, in the words of [`State`].
pub(super) fn word_at(cx: &Cx, fp: *mut u64, i: isize) -> usize {
    let word = (cx.out_fp.addr() - top(fp).addr()) / 8;
    word.checked_add_signed(i).expect("in the frames")
}

#[test]
fn t1_frame_a_construct_is_the_2_frames_of_the_t0_push() {
    guarded_for(60, || {
        construct_frames_equal(true);
        construct_frames_equal(false);
    });
}

fn construct_frames_equal(code: bool) {
    let (mut iso, fp) = setup(false, code);
    let sites = construct_sites(fp);
    assert_eq!(sites.len(), 4);
    let mut cases = 0;
    for (name, _, formals, _) in CALLEES {
        let f = global(&iso, name);
        let fi = function_info(f);
        for (s, slot) in &sites {
            for mega in [false, true] {
                let what = format!("{name} {} arguments mega {mega} code {code}", s.args.len());
                // The first construct is T0's: it records the site and the first shape.
                set_record(&iso, fp, *slot, UNDEFINED, int32_bits(0));
                prepare_construct(&mut iso.cx, fp, s, f, f, QUIET);
                assert_eq!(call_push(&mut iso.cx, fp, s), 0, "{what}");
                if mega {
                    set_record(&iso, fp, *slot, crate::frame::HOLE, int32_bits(5));
                }
                let cx = &mut iso.cx;
                prepare_construct(cx, fp, s, f, f, QUIET);
                assert_eq!(call_push(cx, fp, s), 0, "{what}");
                let mut want = state(cx, fp);
                let stub = layout::CONSTRUCT_FRAME_STUB as isize;
                let from_top = word_at(cx, fp, 0) as isize;
                // The return pc of the stub frame is the text's.
                let ret = (stub + slot::RETURN_PC) as usize;
                assert_eq!(want.words[ret], native_of(MARKER.as_ptr()), "{what}");
                want.words[ret] = native_of(core::ptr::null::<u8>());
                for (i, _) in s.args.iter().enumerate() {
                    let a = word_at(cx, fp, slot::PARAM0 - i as isize);
                    assert_eq!(want.words[a], int32_bits(100 + i as i32), "{what}");
                    want.words[a] = MARK;
                }
                prepare_construct(cx, fp, s, f, f, QUIET);
                let entry = if code { fi.slot.entry() as u64 } else { 1 };
                assert_eq!(construct_frame(cx, fp, s, *slot), entry, "{what}");
                let mut got = state(cx, fp);
                assert_eq!(got.budget, QUIET - 1, "{what}");
                assert_eq!(got.offset, int32_bits(s.off as i32), "{what}");
                let pc = if code { 0 } else { fi.code.addr() };
                assert_eq!(got.out_pc, pc, "{what}");
                want.out_pc = pc;
                // Each run made its own receiver, in the 2 frames.
                let this = [stub + slot::RECEIVER, from_top + slot::RECEIVER].map(|i| i as usize);
                let (a, b) = (got.words[this[0]], want.words[this[0]]);
                assert!(a != b && crate::object::is_object(a), "{what}");
                assert_eq!(
                    crate::shape::shape_of(a),
                    crate::shape::shape_of(b),
                    "{what}"
                );
                assert_eq!((got.words[this[1]], want.words[this[1]]), (a, b), "{what}");
                for i in this {
                    got.words[i] = b;
                }
                // The fill of the registers may write undefined to the 4 slots past the frame.
                let end = word_at(cx, fp, fi.register_count as isize);
                for (g, w) in got.words[end..].iter().zip(&mut want.words[end..]).take(4) {
                    assert!([MARK, UNDEFINED].contains(g), "{what}: past the frame");
                    *w = *g;
                }
                assert_eq!(got, want, "{what}");
                // A stack that ends 4 slots past the frame, and 1 slot before that.
                let limit = cx.stack_limit;
                let last = cx.out_fp.wrapping_add(fi.register_count as usize);
                let size = (s.args.len() as u32).max(formals) as usize + 1 + HEADER;
                assert_eq!(
                    end,
                    stub as usize + size + fi.register_count as usize,
                    "{what}"
                );
                prepare_construct(cx, fp, s, f, f, QUIET);
                let before = state(cx, fp);
                cx.stack_limit = last.wrapping_add(3);
                assert_eq!(
                    construct_frame(cx, fp, s, *slot),
                    0,
                    "{what}: 1 slot too few"
                );
                assert_eq!(state(cx, fp), before, "{what}: 1 slot too few");
                cx.stack_limit = last.wrapping_add(4);
                assert_ne!(construct_frame(cx, fp, s, *slot), 0, "{what}: it fits");
                cx.stack_limit = limit;
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 8 * 4 * 2);
}

#[test]
fn t1_frame_a_construct_that_t0_must_make_changes_nothing() {
    guarded_for(60, || {
        let (mut iso, fp) = setup(false, true);
        let (f, host, class) = (global(&iso, "s1"), global(&iso, "host"), global(&iso, "C"));
        // The same function of another realm, with form T code, a vector and a first shape.
        let other = iso.with_cx(|cx| {
            let b = cx.create_realm()?;
            cx.with_realm(b, |cx| cx.run_script(program(), "t1f-other.js").map(|_| ()))?;
            cx.get(b, "s1").map(|v| v.bits())
        });
        let other = other.unwrap();
        let fi = function_info(other);
        crate::feedback::ensure(&iso.rt, 0, fi);
        let at = super::t1_site::code(CALLEES.len());
        let form = CodeForm::Threaded;
        // SAFETY: nothing calls the function while it has the fake range.
        unsafe { install_code_form(&iso.rt, fi, DispatchKind::Baseline, form, at..at + 1) }
            .unwrap();
        for g in [f, other] {
            crate::call::construct_receiver(&mut iso.cx, g, g).unwrap();
            assert!(iso.rt.first_shapes.get(&iso.rt, g).is_some());
        }
        let (s, slot) = construct_sites(fp).swap_remove(1);
        let (none, hole) = (UNDEFINED, crate::frame::HOLE);
        // (what, the constructor, new.target, the key of the site, the budget, a direct construct)
        let cases = [
            ("a direct construct", f, f, hole, QUIET, true),
            ("the last unit but 1", f, f, hole, 2, true),
            ("the last unit", f, f, hole, 1, false),
            ("a poll", f, f, hole, 0, false),
            ("a negative budget", f, f, hole, -3, false),
            ("no record", f, f, none, QUIET, false),
            ("a site with no handler", f, f, f, QUIET, false),
            ("another constructor", f, f, other, QUIET, false),
            ("another realm", other, other, hole, QUIET, false),
            ("another realm as new.target", f, other, hole, QUIET, true),
            ("a host function", host, host, hole, QUIET, false),
            ("undefined", none, none, hole, QUIET, false),
            ("a number", int32_bits(5), int32_bits(5), hole, QUIET, false),
            (
                "a class with no first shape",
                class,
                class,
                hole,
                QUIET,
                false,
            ),
        ];
        for (name, callee, new_target, key, budget, direct) in cases {
            set_record(&iso, fp, slot, key, int32_bits(3));
            let threshold = core::mem::replace(&mut iso.cx.feedback_threshold, u32::MAX);
            let cx = &mut iso.cx;
            prepare_construct(cx, fp, &s, callee, new_target, budget);
            let before = state(cx, fp);
            let r = construct_frame(cx, fp, &s, slot);
            assert_eq!(r != 0, direct, "{name}");
            assert_eq!(state(cx, fp) == before, !direct, "{name}");
            assert_eq!(cx.tier.out_acc, new_target, "{name}");
            iso.cx.feedback_threshold = threshold;
            let v = crate::feedback::vector(FrameRef(fp).info()).expect("a vector");
            let count = int32_bits(if direct { 4 } else { 3 });
            let record = (
                crate::feedback::key(v, slot),
                crate::feedback::value(v, slot),
            );
            assert_eq!(record, (key, count), "{name}");
        }
    });
}

/// A constructor with a new `[[Prototype]]` (ES5 classes): it keeps a fast shape (`props/refit.rs`), or
/// is in dictionary mode.
#[test]
fn t1_frame_a_construct_of_a_function_with_a_new_parent() {
    for table in [false, true] {
        guarded_for(60, move || {
            let (mut iso, fp) = setup(false, true);
            let (f, object) = (global(&iso, "s2"), global(&iso, "O"));
            crate::call::construct_receiver(&mut iso.cx, f, f).unwrap();
            // As `Object.setPrototypeOf(f, O)`.
            assert!(crate::object::set_proto(&iso.rt, f, object));
            if table {
                crate::props::to_dictionary(&iso.rt, f);
            }
            assert_eq!(
                crate::shape::is_dictionary(crate::shape::shape_of(f)),
                table
            );
            iso.collect_garbage();
            let (s, slot) = construct_sites(fp).swap_remove(2);
            let run = |iso: &mut Isolate| {
                prepare_construct(&mut iso.cx, fp, &s, f, f, QUIET);
                construct_frame(&mut iso.cx, fp, &s, slot)
            };
            let t0 = |iso: &mut Isolate| {
                prepare_construct(&mut iso.cx, fp, &s, f, f, QUIET);
                assert_eq!(call_push(&mut iso.cx, fp, &s), 0);
            };
            assert_eq!(run(&mut iso), 0, "no record");
            t0(&mut iso);
            assert_ne!(run(&mut iso), 0, "after 1 construct of T0");
            // Another object as `prototype`: T0 makes the next construct. For a function in fast mode
            // the handler of the site has the new shape then; else the table must replace its entry.
            let key = iso.rt.atom(crate::runtime::Atom::Prototype);
            assert!(crate::props::own_replace(&iso.rt, f, key, object));
            assert_eq!(run(&mut iso), 0, "the old first shape");
            for _ in 0..if table { 520 } else { 1 } {
                t0(&mut iso);
            }
            assert_ne!(run(&mut iso), 0, "the new first shape");
            let this = layout::CONSTRUCT_FRAME_STUB as isize + slot::RECEIVER;
            let this = state(&iso.cx, fp).words[this as usize];
            assert_eq!(crate::object::proto_of(this), object);
        });
    }
}

/// Host leaf forms with closure data (`short(0)`, `short_with_data(0|1|2)`), `leaf::ANY`, and
/// `leaf::LIST` across T0 (`Way::Table`), entry 23 (`Way::Direct`), and entry 26 (`Way::Site`),
/// including bare calls, declines, stack limits, cross-realm calls, and bound/forwarded calls.
#[test]
fn t1_frame_host_leaf_data_any_and_list() {
    use crate::{Args, HostDataForm, HostForm, HostTable, JsResult, Local};
    use core::marker::PhantomData;

    fn full<'s>(
        cx: &mut crate::Cx<'s>,
        this: Local<'s>,
        args: Args<'s>,
        _: Local<'s>,
    ) -> JsResult<Local<'s>> {
        let data = cx.closure_data(args.callee());
        let tag = data
            .as_object()
            .and_then(|o| cx.dense_element(o, 0))
            .and_then(|v| v.as_int32())
            .unwrap_or(0);
        let a = args.get(0).as_int32().unwrap_or(-1);
        let b = args.get(1).as_int32().unwrap_or(-1);
        let c = args.get(2).as_int32().unwrap_or(-1);
        let t = this.as_int32().unwrap_or(-1);
        Ok(Local::int32(tag * 1000 + t * 100 + a + b * 2 + c * 3 + 1))
    }

    struct Short0;
    impl HostForm for Short0 {
        fn answer<'s>(
            cx: &mut crate::Cx<'s>,
            this: Local<'s>,
            data: Local<'s>,
            _: Local<'s>,
        ) -> Option<Local<'s>> {
            let t = this.as_int32()?;
            let tag = cx.dense_element(data.as_object()?, 0)?.as_int32()?;
            // Allocate so GC-form frame publishing is exercised too.
            let _ = cx.new_string("s0").ok()?;
            Some(Local::int32(tag * 1000 + t * 100 - 1 - 2 - 3 + 1))
        }
    }

    struct Data1;
    impl HostDataForm for Data1 {
        fn answer<'s>(
            cx: &mut crate::Cx<'s>,
            data: Local<'s>,
            this: Local<'s>,
            a: Local<'s>,
            _: Local<'s>,
        ) -> Option<Local<'s>> {
            let a = a.as_int32()?;
            let t = if this.is_undefined() {
                -1
            } else {
                this.as_int32()?
            };
            let tag = cx.dense_element(data.as_object()?, 0)?.as_int32()?;
            let _ = cx.new_string("d1").ok()?;
            Some(Local::int32(tag * 1000 + t * 100 + a - 2 - 3 + 1))
        }
    }

    struct Data2;
    impl HostDataForm for Data2 {
        fn answer<'s>(
            cx: &mut crate::Cx<'s>,
            data: Local<'s>,
            this: Local<'s>,
            a: Local<'s>,
            b: Local<'s>,
        ) -> Option<Local<'s>> {
            let (a, b) = (a.as_int32()?, b.as_int32()?);
            let t = if this.is_undefined() {
                -1
            } else {
                this.as_int32()?
            };
            let tag = cx.dense_element(data.as_object()?, 0)?.as_int32()?;
            let _ = cx.new_string("d2").ok()?;
            Some(Local::int32(tag * 1000 + t * 100 + a + b * 2 - 3 + 1))
        }
    }

    struct AnyForm;
    impl crate::leaf::Short for AnyForm {
        fn answer<'s>(
            _: &mut crate::Cx<'s>,
            this: Local<'s>,
            a: Local<'s>,
            b: Local<'s>,
        ) -> Option<Local<'s>> {
            let t = this.as_int32()?;
            // Must NOT receive closure data in `a` when called with 0 args!
            let a = if a.is_undefined() { -1 } else { a.as_int32()? };
            let b = if b.is_undefined() { -1 } else { b.as_int32()? };
            Some(Local::int32(t * 100 + a + b * 2 - 3 + 1))
        }
    }

    struct ListForm;
    impl crate::leaf::ShortList for ListForm {
        fn answer<'s>(
            _: &mut crate::Cx<'s>,
            this: Local<'s>,
            args: &[Local<'s>],
        ) -> Option<Local<'s>> {
            let t = this.as_int32()?;
            let mut vals = [-1i32; 3];
            for (i, v) in args.iter().take(3).enumerate() {
                vals[i] = v.as_int32()?;
            }
            Some(Local::int32(
                t * 100 + vals[0] + vals[1] * 2 + vals[2] * 3 + 1,
            ))
        }
    }

    fn host_methods(t: &mut HostTable) {
        t.method("hs0", 0, full).short::<Short0>(0);
        t.method("d1", 1, full).short_with_data::<Data1>(1);
        t.method("d2", 2, full).short_with_data::<Data2>(2);
    }

    static EXTRA_DEFS: [crate::BuiltinDef; 2] = [
        crate::BuiltinDef::method("anyFn", 0, full),
        crate::BuiltinDef::method("listFn", 0, full),
    ];
    static EXTRA_LEAVES: [(crate::BuiltinId, crate::leaf::Leaf); 2] = [
        (
            crate::BuiltinId::new(2, 0),
            crate::leaf::Leaf::short_any(PhantomData::<AnyForm>),
        ),
        (
            crate::BuiltinId::new(2, 1),
            crate::leaf::Leaf::short_list(PhantomData::<ListForm>),
        ),
    ];
    static EXTRA_PROPS: [crate::PropDef; 2] = [
        crate::PropDef::method(crate::PropKey::Str("anyFn"), 0),
        crate::PropDef::method(crate::PropKey::Str("listFn"), 1),
    ];
    static EXTRA_OBJECTS: [crate::ObjectProps; 1] = [crate::ObjectProps {
        target: crate::IntrinsicId::GlobalObject,
        props: &EXTRA_PROPS,
    }];
    static EXTRA_MODULES: [crate::BuiltinModule; 1] = [crate::BuiltinModule {
        name: "leaf_extra",
        block: 2,
        defs: &EXTRA_DEFS,
        intrinsics: &[],
        props: &EXTRA_OBJECTS,
    }];
    static EXTRA_TABLE: crate::BuiltinTable =
        crate::BuiltinTable::new("leaf_extra", &EXTRA_MODULES).with_leaves(&EXTRA_LEAVES);

    guarded_for(60, || {
        let (mut iso, fp) = setup_with(false, false, Some(&EXTRA_TABLE));
        iso.with_cx(|cx| {
            let g = cx.global();
            let d = cx.new_record(&[Local::int32(7)]);
            cx.define_host_members(g, host_methods, d)?;
            // Also install a cross-realm copy of `hs0` and `d1`.
            let other = cx.create_realm()?;
            let (xs0, xd1) = cx.with_realm(other, |cx| {
                let og = cx.global();
                let od = cx.new_record(&[Local::int32(9)]);
                cx.define_host_members(og, host_methods, od)?;
                Ok((cx.get(og, "hs0")?, cx.get(og, "d1")?))
            })?;
            cx.create_data_property(g, "xhs0", xs0)?;
            cx.create_data_property(g, "xd1", xd1)?;
            Ok(())
        })
        .unwrap();

        let hits = || crate::call::LEAF_HITS.with(|h| h.replace(0));
        let cases: [(&str, usize, u64, bool, bool); 11] = [
            // (global name, argc, receiver, should hit leaf on short/site, allow bare receiver)
            ("hs0", 0, int32_bits(5), true, false),
            ("hs0", 0, NULL, false, false),
            ("d1", 1, int32_bits(5), true, true),
            ("d1", 1, UNDEFINED, true, true),
            ("d2", 2, int32_bits(5), true, true),
            ("d2", 2, UNDEFINED, true, true),
            ("anyFn", 0, int32_bits(5), true, false),
            ("anyFn", 1, int32_bits(5), true, false),
            ("anyFn", 2, int32_bits(5), true, false),
            ("listFn", 2, int32_bits(5), true, false),
            ("listFn", 3, int32_bits(5), true, false),
        ];

        for (name, argc, this, expect_hit, bare_ok) in cases {
            let f = global(&iso, name);
            for s in sites(fp) {
                if s.args.len() != argc {
                    continue;
                }
                if s.receiver.is_none() && this != UNDEFINED {
                    continue;
                }
                let what = format!("{name} {s:?} this {this:#x}");
                let mut run_way = |way: Way, room: Option<usize>| {
                    let cx = &mut iso.cx;
                    prepare(cx, fp, &s, f, this, QUIET);
                    let _ = hits();
                    let limit = cx.stack_limit;
                    cx.stack_limit = room.map_or(limit, |n| top(fp).wrapping_add(n));
                    cx.rt().stack().set_fp(core::ptr::null_mut());
                    let (r, mut after, acc, _, thrown) = host_call(&mut iso, fp, &s, way);
                    let published = iso.cx.rt().stack().fp();
                    iso.cx.rt().stack().set_fp(fp);
                    iso.cx.stack_limit = limit;
                    let n = hits();
                    assert!(n == 0 || published == fp, "{what}: GC frame not published");
                    after.words.clear();
                    ((r, after, acc, thrown), n)
                };
                let (want, table_hits) = run_way(Way::Table, None);
                // `host_call(Way::Direct(_))` acquires `with_all_fast_paths_on` internally; never
                // wrap it in an outer `with_all_fast_paths_on` (the lock is non-reentrant).
                let (got_d, direct_hits) = run_way(Way::Direct(true), None);
                let ((got_s, site_hits), on_s) =
                    crate::call::with_all_fast_paths_on(|| run_way(Way::Site, None));
                assert_eq!(got_d, want, "{what}: direct");
                assert_eq!(got_s, want, "{what}: site");

                let short = ![
                    Opcode::CallProperty,
                    Opcode::CallAnyReceiver,
                    Opcode::CallUndefinedReceiver,
                ]
                .contains(&s.op);
                let ok_recv = s.receiver.is_some() || bare_ok;
                // T0 `host_entry` also dispatches `leaf::LIST` on list opcodes (`CallProperty`,
                // `CallAnyReceiver`, `CallUndefinedReceiver`), while entry 23 (`rt_call_host`)
                // only dispatches leaves on short opcodes and entry 26 (`call_placed`) handles all.
                let takes_table =
                    expect_hit && ok_recv && ((short && argc <= 2) || name == "listFn");
                let takes_direct = expect_hit && short && ok_recv && argc <= 2;
                let takes_site = expect_hit && ok_recv;
                assert_eq!(table_hits, u64::from(takes_table), "{what}: table hits");
                // When another parallel test has fast paths off, `Way::Direct` falls back to
                // `call_push` (T0), which still takes `takes_table`.
                assert!(
                    direct_hits == u64::from(takes_direct) || direct_hits == u64::from(takes_table),
                    "{what}: direct hits {direct_hits}"
                );
                if on_s {
                    assert_eq!(site_hits, u64::from(takes_site), "{what}: site hits");
                }

                // Stack limit edge: `size` fits, `size - 1` throws RangeError.
                let size = argc + 1 + HEADER;
                for room in [size, size - 1] {
                    let want_r = run_way(Way::Table, Some(room)).0;
                    assert_eq!(want_r.0 == 0, room < size, "{what}: room {room}");
                    for way in [Way::Direct(true), Way::Site] {
                        let got_r = run_way(way, Some(room)).0;
                        assert_eq!(got_r, want_r, "{what}: {way:?} room {room}");
                    }
                }
            }
        }

        // Cross-realm calls must NEVER run the GC leaf form in the wrong realm, and must match T0.
        for (name, argc) in [("xhs0", 0usize), ("xd1", 1)] {
            let f = global(&iso, name);
            for s in sites(fp).into_iter().filter(|s| s.args.len() == argc) {
                let this = if s.receiver.is_some() {
                    int32_bits(5)
                } else {
                    UNDEFINED
                };
                let what = format!("xrealm {name} {s:?}");
                prepare(&mut iso.cx, fp, &s, f, this, QUIET);
                let _ = hits();
                let want = host_call(&mut iso, fp, &s, Way::Table);
                assert_eq!(hits(), 0, "{what}: table hit cross-realm");
                for way in [Way::Direct(false), Way::Site] {
                    prepare(&mut iso.cx, fp, &s, f, this, QUIET);
                    let _ = hits();
                    let got = host_call(&mut iso, fp, &s, way);
                    assert_eq!(hits(), 0, "{what}: {way:?} hit cross-realm");
                    assert_eq!(got.0, want.0, "{what}: {way:?} result");
                    assert_eq!(got.4, want.4, "{what}: {way:?} throw");
                }
            }
        }

        // Bound host functions through `Way::Site` (`bound_placed` -> `target_placed`).
        for (name, argc, bound_args) in [
            ("hs0", 0usize, &[][..]),
            ("d1", 0, &[int32_bits(42)][..]),
            ("d2", 1, &[int32_bits(11)][..]),
            ("anyFn", 0, &[][..]),
            ("listFn", 1, &[int32_bits(2), int32_bits(3)][..]),
        ] {
            let target = global(&iso, name);
            let bound =
                crate::bound::new_bound_function(&mut iso.cx, target, int32_bits(5), bound_args)
                    .unwrap();
            let s = sites(fp)
                .into_iter()
                .find(|s| s.args.len() == argc && s.receiver.is_some())
                .unwrap();
            let what = format!("bound {name} {s:?}");
            prepare(&mut iso.cx, fp, &s, bound, UNDEFINED, QUIET);
            let want = host_call(&mut iso, fp, &s, Way::Table);
            prepare(&mut iso.cx, fp, &s, bound, UNDEFINED, QUIET);
            let ((got, bound_hits), on) = crate::call::with_all_fast_paths_on(|| {
                let _ = hits();
                let got = host_call(&mut iso, fp, &s, Way::Site);
                (got, hits())
            });
            assert_eq!(got.0, want.0, "{what}");
            assert_eq!(got.4, want.4, "{what}");
            if on {
                assert_eq!(bound_hits, 1, "{what}: bound target_placed leaf hit");
            }
        }
    });
}
