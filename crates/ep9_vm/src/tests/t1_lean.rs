//! Tests of the lean steps (T1 S6 head 2, form 3L): the RuntimeTable entries 14, 18 and 19 jump
//! through `interp::step_op::TABLE` to one function per hot opcode (`interp::dsl::if_hot`), or
//! to `native::step_generic`. Every test name starts with `t1_lean_`.
//!
//! The T1 code of these tests is Rust: it runs the bytecode of its frame one step at a time and
//! leaves the frame by the seam of its form (form N: entry 15 `run_t0`; form T: the jump to
//! `cx.table[*out_pc]`). Each hot opcode has 2 functions of `(x, y)`: one with no handler and
//! one that catches its own throw; they run on pairs of values that hit, record, jump, go cold
//! and throw.
//!
//! | Tests | What they show |
//! |---|---|
//! | `t1_lean_steps_give_the_t0_results_and_facts` | for each hot opcode, in form N and form T and in both feedback modes: the results, the exceptions and the feedback slots of T0; and the step results (plain, or the next state) of the generic step |
//! | `t1_lean_table_names_the_hot_opcodes` | the table has a lean step for exactly the hot opcodes; a prefix, a call, a cold opcode and a stub byte are generic |
//! | `t1_lean_entries_refuse_an_offset_past_the_code` | entries 14, 18 and 19 with an `off` at or past the end of the code give the internal error, in every build |

use core::cell::{Cell, RefCell};

use ep9_bytecode::{
    FeedbackSlotKind, FunctionCode, FunctionId, HandlerKind, Opcode, Register, ScopeId, ScopeKind,
    VariableMode, VerifiedUnit,
};

use crate::dispatch::DispatchKind;
use crate::error::FrameRef;
use crate::frame::UNDEFINED;
use crate::interp::{BUDGET, Cx, dsl};
use crate::layout::{self, NativeCx, RtFn1};
use crate::native::{form_ok, install_code_form, step_generic, uninstall_code};
use crate::tests::{Asm, config, meta, unit_with_scopes};
use crate::tier::{self, CodeForm, Family};
use crate::unit::FunctionInfo;
use crate::{Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig, Value};

/// The hot opcodes: the list of `interp::dsl::if_hot` (a second copy: the table test compares
/// them).
const HOT: [Opcode; 42] = {
    use Opcode as O;
    [
        O::GetKeyedProperty,
        O::GetNamedProperty,
        O::GetNamedPropertyStar,
        O::SetNamedProperty,
        O::DefineNamedOwnProperty,
        O::LdaGlobal,
        O::StaGlobal,
        O::LdaConstant,
        O::LdaContextSlot,
        O::LdaImmutableContextSlot,
        O::LdaCurrentContextSlot,
        O::LdaImmutableCurrentContextSlot,
        O::StaContextSlot,
        O::StaCurrentContextSlot,
        O::LdaCurrentContextSlotStar,
        O::LdaContextSlotStar,
        O::Add,
        O::Sub,
        O::Mul,
        O::Div,
        O::MulSmi,
        O::BitwiseOrSmi,
        O::Negate,
        O::ToNumeric,
        O::TestEqual,
        O::TestEqualStrict,
        O::TestLessThan,
        O::TestGreaterThan,
        O::TestLessThanOrEqual,
        O::TestGreaterThanOrEqual,
        O::TestInstanceOf,
        O::TestNull,
        O::TestUndefined,
        O::LogicalNot,
        O::ToBooleanLogicalNot,
        O::JumpIfToBooleanTrue,
        O::JumpIfToBooleanFalse,
        O::TypeOf,
        O::ThrowReferenceErrorIfHole,
        O::CreateObjectLiteral,
        O::CreateMappedArguments,
        // Last: it changes the arrays.
        O::SetKeyedProperty,
    ]
};

// ---- the T1 code ---------------------------------------------------------------------------

/// What a run passes to the step entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Steps {
    /// The entries of the table, as T1 text calls them.
    Table,
    /// `native::step_generic` for every instruction (the step of head 1).
    Generic,
    /// The table entry at this `layout::RT_*` offset, at the end of the code + this number.
    Past(usize, u32),
}

/// One step: its opcode, and 0 for a plain result, 1 for a state in the frame, 2 for a state
/// outside it.
type Step = (Opcode, u8);

thread_local! {
    static STEPS: Cell<Steps> = const { Cell::new(Steps::Table) };
    static LOG: RefCell<Vec<Step>> = const { RefCell::new(Vec::new()) };
}

/// Runs the bytecode of frame `fp` by steps until a step leaves the frame; gives the offset of
/// that instruction. The next state is in `Cx::out_fp`, `Cx::out_pc` and `Cx.tier.out_acc`.
///
/// # Safety
/// `cx` is the Cx that T1 code got, and `fp` its live frame.
unsafe fn run_steps(cx: *mut NativeCx, fp: *mut u64) -> u32 {
    let fi = FrameRef(fp).info();
    // SAFETY: the code of a bytecode FunctionInfo is `code_len` bytes of verified bytecode.
    let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    let (mut off, mut acc) = (0u32, UNDEFINED);
    loop {
        let insn = ep9_bytecode::decode_at(code, off).expect("verified code");
        let op = insn.opcode;
        let (rt, at) = match (STEPS.get(), tier::family_of(op)) {
            (Steps::Past(rt, n), _) => (rt, fi.code_len + n),
            (_, Some(Family::Number)) => (layout::RT_FAMILY_NUMBER, off),
            (_, Some(Family::Access)) => (layout::RT_FAMILY_ACCESS, off),
            (_, None) => (layout::RT_STEP1, off),
        };
        // SAFETY: `cx` is live (caller contract); an entry of the inline table copy of this
        // type, or the generic step at an instruction start.
        let r = unsafe {
            if STEPS.get() == Steps::Generic {
                step_generic(&mut *cx.cast::<Cx>(), fi.code.add(off as usize), fp, acc)
            } else {
                let e: RtFn1 = cx
                    .cast::<u8>()
                    .add(layout::CX_RT_INLINE + rt)
                    .cast::<RtFn1>()
                    .read();
                e(cx, fp, at, acc)
            }
        };
        if r != 0 {
            LOG.with(|l| l.borrow_mut().push((op, 0)));
            acc = r;
            off = insn.next_offset();
            continue;
        }
        // SAFETY: as above; no other reference to the Cx is in use.
        let c = unsafe { &*cx.cast::<Cx>() };
        let to = c.out_pc.addr().wrapping_sub(fi.code.addr());
        let stay = c.out_fp == fp && to < code.len();
        LOG.with(|l| l.borrow_mut().push((op, if stay { 1 } else { 2 })));
        if !stay {
            return off;
        }
        acc = c.tier.out_acc;
        off = to as u32;
    }
}

/// The form N code: [`run_steps`], then the leave seam (entry 15).
///
/// # Safety
/// The NativeEntry contract.
unsafe fn body_n(cx: *mut NativeCx, fp: *mut u64) -> u64 {
    // SAFETY: caller contract; entry 15 takes the state of the last step.
    unsafe {
        let off = run_steps(cx, fp);
        let acc = (*cx.cast::<Cx>()).tier.out_acc;
        let e: RtFn1 = cx
            .cast::<u8>()
            .add(layout::CX_RT_INLINE + layout::RT_RUN_T0)
            .cast::<RtFn1>()
            .read();
        e(cx, fp, off, acc)
    }
}

#[cfg(target_arch = "x86_64")]
unsafe extern "sysv64" fn code_n(cx: *mut NativeCx, fp: *mut u64) -> u64 {
    // SAFETY: the NativeEntry contract (caller).
    unsafe { body_n(cx, fp) }
}
#[cfg(not(target_arch = "x86_64"))]
unsafe extern "C" fn code_n(cx: *mut NativeCx, fp: *mut u64) -> u64 {
    // SAFETY: the NativeEntry contract (caller).
    unsafe { body_n(cx, fp) }
}

dsl::handler! {
    /// The form T code: [`run_steps`], then the jump to the next state.
    ///
    /// # Safety
    /// The handler contract, with `fp` a frame of a function with this code.
    #[allow(unused_variables)]
    fn code_t(cx, pc, fp, acc) {
        // SAFETY: caller contract; the last step gave a live state, whose handler takes it.
        unsafe {
            run_steps(core::ptr::from_mut(cx).cast(), fp);
            let (pc, fp, acc) = (cx.out_pc, cx.out_fp, cx.tier.out_acc);
            let h = cx.table[*pc as usize];
            h(cx, pc, fp, acc)
        }
    }
}

// ---- the program ---------------------------------------------------------------------------

/// The globals that the cases pass.
const VALUES: [&str; 14] = [
    "one", "neg", "max", "half", "nan", "p", "nul", "und", "yes", "o", "arr", "dbl", "F", "inst",
];

/// `f(x, y)` around `op`: with `caught`, in a `try` whose handler gives the exception, and with
/// the operand that throws for an opcode whose other function cannot (a missing global, an
/// uninitialized binding).
fn function(op: Opcode, caught: bool) -> FunctionCode {
    let mut a = Asm::new(meta("t", 2, 0, 0, 0));
    let (x, y) = (a.b.parameter(0), a.b.parameter(1));
    let (save, ctx, r) = (a.b.new_register(), a.b.new_register(), a.b.new_register());
    if matches!(
        op,
        Opcode::LdaContextSlot
            | Opcode::LdaImmutableContextSlot
            | Opcode::LdaCurrentContextSlot
            | Opcode::LdaImmutableCurrentContextSlot
            | Opcode::StaContextSlot
            | Opcode::StaCurrentContextSlot
            | Opcode::LdaCurrentContextSlotStar
            | Opcode::LdaContextSlotStar
            | Opcode::CreateMappedArguments
    ) {
        // Slot 0 is `x`; slot 1 is an uninitialized `let`.
        let ks = a.b.scope_constant(ScopeId(0));
        a.b.create_function_context(ks, 2).push_context(save);
        a.b.ldar(x).sta_current_context_slot(0);
    }
    a.b.lda_current_context().star(ctx);
    let (start, end, handler) = (a.b.new_label(), a.b.new_label(), a.b.new_label());
    if caught {
        a.b.add_handler(start, end, handler, ctx, HandlerKind::Caught);
        a.b.bind(start);
    }
    body(&mut a, op, caught, [x, y, ctx, r]);
    a.b.return_();
    if caught {
        a.b.bind(end);
        a.b.bind(handler);
        a.b.return_();
    }
    a.finish()
}

fn body(a: &mut Asm, op: Opcode, caught: bool, [x, y, ctx, r]: [Register; 4]) {
    use Opcode as O;
    let i = u32::from(caught);
    match op {
        O::GetKeyedProperty => _ = a.b.ldar(y).get_keyed_property(x, a.keyed),
        O::SetKeyedProperty => _ = a.b.lda_smi(7).set_keyed_property(x, y, a.set_keyed),
        O::GetNamedProperty => _ = a.get_named(x, "p"),
        O::GetNamedPropertyStar => {
            let k = a.b.string_constant("p");
            a.b.get_named_property_star(x, k, a.named, r).ldar(r);
        }
        O::SetNamedProperty => {
            a.b.ldar(y);
            a.set_named(x, "p");
        }
        O::DefineNamedOwnProperty => {
            let k = a.b.string_constant("p");
            let s = a.b.feedback_slot(FeedbackSlotKind::DefineNamedOwn);
            a.b.ldar(y).define_named_own_property(x, k, s);
        }
        O::LdaGlobal => _ = a.lda_global(if caught { "missing" } else { "g" }),
        O::StaGlobal => {
            a.b.ldar(x);
            a.sta_global("g");
        }
        O::LdaConstant => _ = a.lda_num(2.5),
        O::LdaContextSlot => _ = a.b.lda_context_slot(ctx, i, 0),
        O::LdaImmutableContextSlot => _ = a.b.lda_immutable_context_slot(ctx, i, 0),
        O::LdaCurrentContextSlot => _ = a.b.lda_current_context_slot(i),
        O::LdaImmutableCurrentContextSlot => _ = a.b.lda_immutable_current_context_slot(i),
        O::LdaCurrentContextSlotStar => _ = a.b.lda_current_context_slot_star(i, r).ldar(r),
        O::LdaContextSlotStar => _ = a.b.lda_context_slot_star(ctx, i, 0, r).ldar(r),
        O::StaContextSlot => {
            a.b.ldar(y).sta_context_slot(ctx, i, 0);
            a.b.lda_context_slot(ctx, i, 0);
        }
        O::StaCurrentContextSlot => {
            a.b.ldar(y).sta_current_context_slot(i);
            a.b.lda_current_context_slot(i);
        }
        O::Add => _ = a.b.ldar(y).add(x, a.bin),
        O::Sub => _ = a.b.ldar(y).sub(x, a.bin),
        O::Mul => _ = a.b.ldar(y).mul(x, a.bin),
        O::Div => _ = a.b.ldar(y).div(x, a.bin),
        O::MulSmi => _ = a.b.ldar(x).mul_smi(3, a.bin),
        O::BitwiseOrSmi => _ = a.b.ldar(x).bitwise_or_smi(0, a.bin),
        O::Negate => _ = a.b.ldar(x).negate(a.bin),
        O::ToNumeric => _ = a.b.ldar(x).to_numeric(a.bin),
        O::TestEqual => _ = a.b.ldar(y).test_equal(x, a.cmp),
        O::TestEqualStrict => _ = a.b.ldar(y).test_equal_strict(x, a.cmp),
        O::TestLessThan => _ = a.b.ldar(y).test_less_than(x, a.cmp),
        O::TestGreaterThan => _ = a.b.ldar(y).test_greater_than(x, a.cmp),
        O::TestLessThanOrEqual => _ = a.b.ldar(y).test_less_than_or_equal(x, a.cmp),
        O::TestGreaterThanOrEqual => _ = a.b.ldar(y).test_greater_than_or_equal(x, a.cmp),
        O::TestInstanceOf => {
            let s = a.b.feedback_slot(FeedbackSlotKind::InstanceOf);
            a.b.ldar(y).test_instance_of(x, s);
        }
        O::TestNull => _ = a.b.ldar(x).test_null(),
        O::TestUndefined => _ = a.b.ldar(x).test_undefined(),
        O::LogicalNot => _ = a.b.ldar(x).test_null().logical_not(),
        O::ToBooleanLogicalNot => _ = a.b.ldar(x).to_boolean_logical_not(),
        O::JumpIfToBooleanTrue | O::JumpIfToBooleanFalse => {
            let l = a.b.new_label();
            a.b.ldar(x);
            if op == O::JumpIfToBooleanTrue {
                a.b.jump_if_to_boolean_true(l);
            } else {
                a.b.jump_if_to_boolean_false(l);
            }
            a.b.lda_smi(1).return_();
            a.b.bind(l);
            a.b.lda_smi(2);
        }
        O::TypeOf => {
            let s = a.b.feedback_slot(FeedbackSlotKind::TypeOf);
            a.b.ldar(x).type_of(s);
        }
        O::ThrowReferenceErrorIfHole => {
            // The hole for a null `x`.
            let (other, test) = (a.b.new_label(), a.b.new_label());
            let k = a.b.string_constant("z");
            a.b.ldar(x).test_null().jump_if_false(other);
            a.b.lda_the_hole().jump(test);
            a.b.bind(other);
            a.b.ldar(x);
            a.b.bind(test);
            a.b.throw_reference_error_if_hole(k);
        }
        O::CreateObjectLiteral => {
            let (k, v) = (a.b.string_constant("p"), a.b.number_constant(2.5));
            let bp = a.b.object_boilerplate(vec![(k, Some(v))]);
            a.b.create_object_literal(bp, a.lit, 1).star(r);
            a.get_named(r, "p");
        }
        O::CreateMappedArguments => {
            a.b.set_mapped_parameters(ScopeId(0), vec![Some(0), None]);
            a.b.create_mapped_arguments().star(r);
            a.get_named(r, "length");
        }
        _ => unreachable!("{op:?} has no case"),
    }
}

/// The script: the globals of [`VALUES`], `g`, and the functions `t0`, `t1`, ... (2 per opcode
/// of [`HOT`]).
fn program() -> VerifiedUnit {
    let mut fns = Vec::new();
    for op in HOT {
        fns.push(function(op, false));
        fns.push(function(op, true));
    }
    let mut ctor = Asm::new(meta("F", 0, 0, 0, 0));
    ctor.b.lda_undefined().return_();
    let mut s = Asm::script(0);
    for i in 0..fns.len() {
        let c = s.b.function_constant(FunctionId(i as u32 + 1));
        s.b.create_closure(c, s.closure, 0);
        s.sta_global(&format!("t{i}"));
    }
    let c = s.b.function_constant(FunctionId(fns.len() as u32 + 1));
    s.b.create_closure(c, s.closure, 0);
    s.sta_global("F");
    let none = s.b.new_register_list(0);
    s.construct_global("F", none).sta_global("inst");
    for (name, v) in [("one", 1), ("neg", -3), ("max", i32::MAX), ("g", 5)] {
        s.b.lda_smi(v);
        s.sta_global(name);
    }
    s.lda_num(2.5).sta_global("half");
    s.lda_num(f64::NAN).sta_global("nan");
    s.lda_str("p").sta_global("p");
    s.b.lda_null();
    s.sta_global("nul");
    s.b.lda_undefined();
    s.sta_global("und");
    s.b.lda_true();
    s.sta_global("yes");
    let o = s.f;
    s.b.create_empty_object_literal().star(o).lda_smi(5);
    s.set_named(o, "p");
    s.b.ldar(o);
    s.sta_global("o");
    for (name, v) in [("arr", [1.0, 2.0, 3.0]), ("dbl", [0.5, 1.5, 2.5])] {
        let elements = v.map(|d| Some(s.b.number_constant(d))).to_vec();
        let bp = s.b.array_boilerplate(elements);
        s.b.create_array_literal(bp, s.lit, 1);
        s.sta_global(name);
    }
    s.b.lda_undefined().return_();
    let mut all = vec![s.finish()];
    all.extend(fns);
    all.push(ctor.finish());
    let names = vec![("a", VariableMode::Var), ("b", VariableMode::Let)];
    unit_with_scopes("", vec![(ScopeKind::Function, None, names)], all)
}

// ---- the runs ------------------------------------------------------------------------------

/// Who runs the functions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Who {
    T0,
    T1(CodeForm, Steps),
}

fn info<'i>(iso: &'i Isolate, name: &str) -> &'i FunctionInfo {
    crate::object::function_info(iso.global_raw(name).unwrap().to_bits())
}

/// A word of a feedback slot in a form that 2 isolates share: a cell is its kind.
fn word(w: u64) -> String {
    if crate::kinds::is_cell_bits(w) {
        format!("cell of kind {}", crate::kinds::cell_kind(w))
    } else {
        format!("{w:#x}")
    }
}

/// The slots of the function `name`.
fn slots(iso: &Isolate, name: &str) -> Vec<String> {
    let v = crate::feedback::vector(info(iso, name)).expect("the function ran");
    (0..crate::feedback::slot_count(v))
        .map(|i| {
            let (k, w) = (crate::feedback::key(v, i), crate::feedback::value(v, i));
            format!("slot {i}: {} {}", word(k), word(w))
        })
        .collect()
}

/// The pairs of values of `op`: every pair for an opcode with 2 operands, else every value.
fn cases(op: Opcode) -> Vec<(&'static str, &'static str)> {
    use Opcode as O;
    let two = matches!(
        op,
        O::GetKeyedProperty
            | O::SetKeyedProperty
            | O::SetNamedProperty
            | O::DefineNamedOwnProperty
            | O::Add
            | O::Sub
            | O::Mul
            | O::Div
            | O::TestEqual
            | O::TestEqualStrict
            | O::TestLessThan
            | O::TestGreaterThan
            | O::TestLessThanOrEqual
            | O::TestGreaterThanOrEqual
            | O::TestInstanceOf
    );
    let ys = if two { &VALUES[..] } else { &VALUES[..1] };
    VALUES
        .iter()
        .flat_map(|&x| ys.iter().map(move |&y| (x, y)))
        // No array of 2^31 elements; a define has an object (BytecodeGen).
        .filter(|&(_, y)| !(op == O::SetKeyedProperty && y == "max"))
        .filter(|(x, _)| op != O::DefineNamedOwnProperty || VALUES[9..].contains(x))
        .collect()
}

/// The result lines and the steps of one run.
type Out = (Vec<String>, Vec<Step>);

/// Runs every function on its cases, in the record window of the keyed hits and outside it;
/// gives each result and the feedback slots of each function.
fn run(d: Dispatch, feedback: Feedback, who: Who) -> Out {
    let c = IsolateConfig {
        feedback_threshold: 0,
        ..config(d, false)
    };
    let mut iso = Isolate::new_with(c, ExecOptions::default().feedback(feedback)).unwrap();
    iso.with_cx_checkpoint(|cx| cx.run_script(program(), "lean.js").map(|_| ()))
        .unwrap();
    LOG.with(|l| l.borrow_mut().clear());
    let mut out = Vec::new();
    for (i, op) in HOT.iter().flat_map(|op| [op, op]).enumerate() {
        let name = format!("t{i}");
        if let Who::T1(form, steps) = who {
            STEPS.set(steps);
            let start = match form {
                CodeForm::Nested => code_n as *const () as usize,
                CodeForm::Threaded => code_t as crate::interp::Handler as usize,
            };
            // SAFETY: `start` is a function of this binary with the ABI of `form` that runs the
            // bytecode of its frame and leaves by the seam of its form; the text lives as long
            // as the process. One byte: the registry only names the range, for one function at
            // a time.
            let r = unsafe {
                let fi = info(&iso, &name);
                install_code_form(&iso.rt, fi, DispatchKind::Baseline, form, start..start + 1)
            };
            r.unwrap();
        }
        let f = iso.global_raw(&name).unwrap();
        for (x, y) in cases(*op) {
            for budget in [BUDGET - 1, BUDGET / 2] {
                iso.cx.budget = budget;
                let args = [iso.global_raw(x).unwrap(), iso.global_raw(y).unwrap()];
                let r = iso.call_raw(f, Value::UNDEFINED, &args);
                let t = match r {
                    Ok(v) => iso.display_raw(v),
                    Err(e) => format!("throw {}", e.message),
                };
                out.push(format!("{op:?} {i} ({x}, {y}) at budget {budget}: {t}"));
            }
        }
        out.extend(slots(&iso, &name).iter().map(|s| format!("{op:?} {i} {s}")));
        if who != Who::T0 {
            uninstall_code(&iso.rt, info(&iso, &name)).unwrap();
        }
    }
    iso.collect_garbage();
    iso.verify_heap().unwrap();
    (out, LOG.with(|l| l.borrow_mut().split_off(0)))
}

/// [`run`] on a thread with a 512 MiB stack (a debug build makes no tail call) and a time guard
/// of 120 s.
fn guarded(d: Dispatch, feedback: Feedback, who: Who) -> Out {
    let (tx, rx) = std::sync::mpsc::channel();
    let t = std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(move || _ = tx.send(run(d, feedback, who)))
        .unwrap();
    match rx.recv_timeout(std::time::Duration::from_secs(120)) {
        Ok(v) => v,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("no result after 120 s"),
        Err(_) => std::panic::resume_unwind(t.join().unwrap_err()),
    }
}

fn same(what: &str, got: &[String], want: &[String]) {
    for (g, w) in got.iter().zip(want) {
        assert_eq!(g, w, "{what}");
    }
    assert_eq!(got.len(), want.len(), "{what}");
}

#[test]
fn t1_lean_steps_give_the_t0_results_and_facts() {
    for &d in Dispatch::ALL {
        for fb in [Feedback::FULL, Feedback::ICS_ONLY] {
            let (want, _) = guarded(d, fb, Who::T0);
            let nested = |s| guarded(d, fb, Who::T1(CodeForm::Nested, s));
            let (lean, steps) = nested(Steps::Table);
            let what = format!("{} {}", d.name(), fb.name());
            same(&format!("{what}: form N"), &lean, &want);
            let (generic, generic_steps) = nested(Steps::Generic);
            same(&format!("{what}: the generic steps"), &generic, &want);
            assert!(steps == generic_steps, "{what}: the step results");
            for op in HOT {
                let n = |k: u8| steps.iter().filter(|s| **s == (op, k)).count();
                // Each opcode has a plain step or (a jump, an always cold one) another result.
                assert!(n(0) + n(1) > 0, "{what}: {op:?} ran");
            }
            // The form T code runs only where a T0 push enters it (D4), and not on Windows.
            if d == Dispatch::Match || form_ok(DispatchKind::Baseline, CodeForm::Threaded).is_err()
            {
                continue;
            }
            let (t, t_steps) = guarded(d, fb, Who::T1(CodeForm::Threaded, Steps::Table));
            same(&format!("{what}: form T"), &t, &want);
            assert!(t_steps == steps, "{what}: the step results of form T");
        }
    }
}

#[test]
fn t1_lean_table_names_the_hot_opcodes() {
    let table = &crate::interp::step_op::TABLE;
    let generic = step_generic as crate::interp::Handler as usize;
    let mut lean = Vec::new();
    for b in 0..=u8::MAX {
        if table[b as usize] as usize != generic {
            lean.push(Opcode::from_u8(b).expect("a lean step of an opcode"));
        }
    }
    let mut hot = HOT.to_vec();
    hot.sort_by_key(|op| *op as u8);
    assert_eq!(lean, hot);
    for op in hot {
        let f = op.info().flags;
        assert!(op.prefix_scale().is_none(), "{op:?}");
        // A call pushes a frame in its fast body: never a lean step.
        assert!(!f.contains(ep9_bytecode::OpcodeFlags::CALL), "{op:?}");
        assert!(!f.contains(ep9_bytecode::OpcodeFlags::RETURN), "{op:?}");
    }
}

#[test]
fn t1_lean_entries_refuse_an_offset_past_the_code() {
    let r = crate::tests::on_big_stack(|| {
        let mut iso = crate::tests::isolate(config(Dispatch::DEFAULT, false));
        iso.with_cx_checkpoint(|cx| cx.run_script(program(), "lean.js").map(|_| ()))
            .unwrap();
        let start = code_n as *const () as usize;
        // SAFETY: as in `run`.
        let r = unsafe {
            let fi = info(&iso, "t0");
            install_code_form(
                &iso.rt,
                fi,
                DispatchKind::Baseline,
                CodeForm::Nested,
                start..start + 1,
            )
        };
        r.unwrap();
        let f = iso.global_raw("t0").unwrap();
        let mut out = Vec::new();
        for rt in [
            layout::RT_STEP1,
            layout::RT_FAMILY_NUMBER,
            layout::RT_FAMILY_ACCESS,
        ] {
            for n in [0, 1, 1 << 20, u32::MAX / 2] {
                STEPS.set(Steps::Past(rt, n));
                let e = iso.call_raw(f, Value::UNDEFINED, &[]).unwrap_err();
                out.push((info(&iso, "t0").code_len + n, e.message));
            }
        }
        STEPS.set(Steps::Table);
        let args = [iso.global_raw("arr").unwrap(), Value::int32(1)];
        let ok = iso.call_raw(f, Value::UNDEFINED, &args).unwrap();
        out.push((0, iso.display_raw(ok)));
        out
    });
    let (ok, errors) = r.split_last().unwrap();
    assert_eq!(ok.1, "2");
    for (off, e) in errors {
        let want = format!("ep9 internal error: native code passed bytecode offset {off}");
        assert!(e.ends_with(&want), "{e}");
    }
}
