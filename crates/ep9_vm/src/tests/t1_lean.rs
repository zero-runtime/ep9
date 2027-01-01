//! Tests of the lean steps (T1 S6 head 2, form 3L): the RuntimeTable entries 14, 18 and 19 jump
//! through `interp::step_op::TABLE` to one function per hot opcode (`interp::dsl::if_hot`), or
//! to `native::step_generic`; and entry 22 `call_push` jumps through `interp::step_call::TABLE`
//! (`interp::dsl::if_lean_call`) or to `native::call_generic`. Every test name starts with
//! `t1_lean_`.
//!
//! The T1 code of these tests is Rust: it runs the bytecode of its frame one step at a time and
//! leaves the frame by the seam of its form (form N: entry 15 `run_t0`; form T: the jump to
//! `cx.table[*out_pc]`). Each hot opcode has 2 functions of `(x, y)`: one with no handler and
//! one that catches its own throw; they run on pairs of values that hit, record, jump, go cold
//! and throw. Each call opcode has 2 functions of (callee, argument) too.
//!
//! | Tests | What they show |
//! |---|---|
//! | `t1_lean_steps_give_the_t0_results_and_facts` | for each hot opcode and each lean call, in form N and form T and in both feedback modes, in the record window, outside it and with a budget that runs out: the results, the exceptions and the feedback slots of T0; and, after each step, the kind of the result and the budget of the generic step |
//! | `t1_lean_steps_record_for_a_function_with_code` | under the feedback mode `window`: the records of `full` for a function with T1 code, and of `ics_only` for a refused one |
//! | `t1_lean_tables_name_the_hot_opcodes` | each table has a lean function for exactly its opcodes (the step table: and the 2 prefixes); every other byte is generic |
//! | `t1_lean_a_keyed_hit_records_above_the_window_floor` | `layout::PROFILE_WINDOW_FLOOR`, the fact that the inline keyed load of T1 reads: a hit at that budget records nothing and a hit 1 unit above it does, in T0 and in the lean step |
//! | `t1_lean_calls_on_a_full_stack_throw` | a lean call whose frame does not fit: the RangeError of the generic call |
//! | `t1_lean_entries_refuse_an_offset_past_the_code` | entries 14, 18 and 19 with an `off` at or past the end of the code give the internal error, in every build |

use core::cell::{Cell, RefCell};

use ep9_bytecode::{
    FeedbackSlotKind, FunctionCode, FunctionId, HandlerKind, Opcode, Register, RegisterList,
    RuntimeId, ScopeId, ScopeKind, VariableMode, VerifiedUnit,
};

use crate::dispatch::DispatchKind;
use crate::error::FrameRef;
use crate::frame::UNDEFINED;
use crate::interp::{BUDGET, Cx, dsl};
use crate::layout::{self, NativeCx, RtFn0, RtFn1};
use crate::native::{call_generic, install_code_form, step_generic, uninstall_code};
use crate::tests::{Asm, config, meta, unit_with_scopes};
use crate::tier::{self, CodeForm, Family};
use crate::unit::FunctionInfo;
use crate::{Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig, Value};

/// The hot opcodes with one function each: the list of `interp::dsl::if_hot` (a second copy: the table test compares
/// them).
const HOT: [Opcode; 77] = {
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
        O::ModSmi,
        O::DivSmi,
        O::Mod,
        O::StaInArrayLiteral,
        O::DefineKeyedOwnProperty,
        O::DefineKeyedOwnPropertyInLiteral,
        O::GetNamedPropertyFromSuper,
        O::TestIn,
        O::ToName,
        O::ToObject,
        O::ToString,
        O::CallRuntime,
        O::CreateRegExpLiteral,
        O::CreateArrayLiteral,
        O::CreateEmptyArrayLiteral,
        O::CreateArrayFromIterable,
        O::CreateEmptyObjectLiteral,
        O::CloneObject,
        O::GetTemplateObject,
        O::CreateClosure,
        O::CreateFunctionContext,
        O::CreateBlockContext,
        O::CreateCatchContext,
        O::CreateUnmappedArguments,
        O::CreateRestParameter,
        O::JumpIfForInDone,
        O::ForInEnumerate,
        O::ForInPrepare,
        O::ForInNext,
        O::ForInStep,
        O::GetIterator,
        O::SetPendingMessage,
        O::ThrowIfNotSuperConstructor,
        // Last: they change the arrays and the objects.
        O::SetKeyedProperty,
        O::DeletePropertyStrict,
        O::DeletePropertySloppy,
    ]
};

/// The lean calls: the list of `interp::dsl::if_lean_call`.
const CALLS: [Opcode; 10] = [
    Opcode::CallAnyReceiver,
    Opcode::CallProperty,
    Opcode::CallProperty0,
    Opcode::CallProperty1,
    Opcode::CallProperty2,
    Opcode::CallUndefinedReceiver,
    Opcode::CallUndefinedReceiver0,
    Opcode::CallUndefinedReceiver1,
    Opcode::CallUndefinedReceiver2,
    Opcode::Construct,
];

// ---- the T1 code ---------------------------------------------------------------------------

/// The prefix bytes: each has a lean step too (`native::step_wide`, `native::step_extra_wide`).
const PREFIXES: [Opcode; 2] = [Opcode::Wide, Opcode::ExtraWide];

/// What a run passes to the step entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Steps {
    /// The entries of the table, as T1 text calls them in an isolate with `tier::FarJumps`.
    Table,
    /// The steps of table entry 29 by the first byte, as the stubs of T1 text call them.
    Direct,
    /// `native::step_generic` and `native::call_generic` (the step and the call of head 1).
    Generic,
    /// The table entry at this `layout::RT_*` offset, at the end of the code + this number.
    Past(usize, u32),
}

/// One step: its opcode; 0 for a plain result, 1 for a state in the frame, 2 for a state
/// outside it, 3 for a call that pushed a frame; and the budget after it.
type Step = (Opcode, u8, i64);

/// A resume marker: its first byte is the RESUME stub (`interp::OP_RESUME_NATIVE`).
static MARKER: [u8; 4] = [crate::interp::OP_RESUME_NATIVE; 4];

thread_local! {
    static STEPS: Cell<Steps> = const { Cell::new(Steps::Table) };
    /// Set: no frame fits above the caller at a call of entry 22.
    static FULL: Cell<bool> = const { Cell::new(false) };
    static LOG: RefCell<Vec<Step>> = const { RefCell::new(Vec::new()) };
}

/// Entry `rt` (a `layout::RT_*` offset) of the inline table copy of the Cx.
///
/// # Safety
/// `cx` is a live Cx, and the entry has the type `T`.
unsafe fn entry<T: Copy>(cx: *mut NativeCx, rt: usize) -> T {
    // SAFETY: caller contract.
    unsafe {
        cx.cast::<u8>()
            .add(layout::CX_RT_INLINE + rt)
            .cast::<T>()
            .read()
    }
}

/// The call at `off` through entry 22 (form T), with the resume address after [`MARKER`]. A
/// pushed callee returns to the marker; this checks that, and then runs the callee in a nested
/// T0 run in place of the resume. Gives the result and the kind for the log: the result rule of
/// a step, after the callee.
///
/// # Safety
/// As [`run_steps`], with `off` a call.
unsafe fn call(cx: *mut NativeCx, fp: *mut u64, off: u32, acc: u64) -> (u64, u8) {
    // SAFETY: caller contract; no other reference to the Cx is in use.
    let c = unsafe { &mut *cx.cast::<Cx>() };
    c.tier.out_acc = acc;
    let resume = MARKER.as_ptr().addr() + crate::interp::MARKER_LEN;
    let limit = c.stack_limit;
    if FULL.get() {
        c.stack_limit = fp;
    }
    // SAFETY: the entry of the table, or the generic call at an instruction start.
    let r = unsafe {
        if STEPS.get() == Steps::Generic {
            let pc = FrameRef(fp).info().code.add(off as usize);
            call_generic(&mut *cx.cast::<Cx>(), pc, fp, resume as u64)
        } else {
            entry::<RtFn1>(cx, layout::RT_CALL_PUSH)(cx, fp, off, resume as u64)
        }
    };
    // SAFETY: as above.
    let c = unsafe { &mut *cx.cast::<Cx>() };
    c.stack_limit = limit;
    if r != 0 || c.out_fp.addr() <= fp.addr() {
        return (r, u8::from(r == 0));
    }
    assert_eq!(c.tier.out_acc, UNDEFINED);
    assert_eq!(
        FrameRef(fp).saved_offset(),
        off,
        "the offset slot names the call"
    );
    let mut low = FrameRef(c.out_fp);
    while low.caller().0 != fp {
        low = low.caller();
    }
    assert!(core::ptr::eq(low.return_pc(), MARKER.as_ptr()));
    let (to_pc, to_fp) = (c.out_pc, c.out_fp);
    // SAFETY: the header of the live frame `low`; the frames up to `to_fp` are live, and the
    // callee starts at `to_pc`. A throw that leaves the callee unwinds from the call.
    unsafe {
        let exit = crate::interp::EXIT_STUB.as_ptr();
        *low.0.offset(crate::frame::slot::RETURN_PC) = crate::frame::native_of(exit);
        let v = crate::interp::run_from(c, to_pc, to_fp, UNDEFINED);
        if v == 0 {
            (*cx.cast::<Cx>()).tier.out_acc = entry::<RtFn0>(cx, layout::RT_UNWIND)(cx, fp, off);
        }
        (v, 3)
    }
}

/// Runs the bytecode of frame `fp` by steps (form T: a call through entry 22) until a step leaves
/// the frame; gives the offset of that instruction. The next state is in `Cx::out_fp`,
/// `Cx::out_pc` and `Cx.tier.out_acc`.
///
/// # Safety
/// `cx` is the Cx that T1 code got, and `fp` its live frame.
unsafe fn run_steps(cx: *mut NativeCx, fp: *mut u64, form: CodeForm) -> u32 {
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
        // SAFETY: `cx` is live (caller contract); an entry of the table, or the generic step at
        // an instruction start.
        let (r, kind) = unsafe {
            if form == CodeForm::Threaded && CALLS.contains(&op) {
                call(cx, fp, off, acc)
            } else if STEPS.get() == Steps::Generic {
                (step_generic(cx, fp, off, acc), 0)
            } else if STEPS.get() == Steps::Direct {
                // As T1 text does: the step of the first byte, a prefix too.
                let table = (*(&raw const (*cx.cast::<Cx>()).runtime_table).read())
                    .tail
                    .steps;
                (table[code[off as usize] as usize](cx, fp, off, acc), 0)
            } else {
                (entry::<RtFn1>(cx, rt)(cx, fp, at, acc), 0)
            }
        };
        // SAFETY: as above; no other reference to the Cx is in use.
        let c = unsafe { &*cx.cast::<Cx>() };
        let to = c.out_pc.addr().wrapping_sub(fi.code.addr());
        let stay = c.out_fp == fp && to < code.len();
        let kind = match (r != 0, kind, stay) {
            (_, 3, _) => 3,
            (true, ..) => 0,
            (false, _, true) => 1,
            (false, _, false) => 2,
        };
        LOG.with(|l| l.borrow_mut().push((op, kind, c.budget)));
        if r != 0 {
            acc = r;
            off = insn.next_offset();
        } else if stay {
            acc = c.tier.out_acc;
            off = to as u32;
        } else {
            return off;
        }
    }
}

/// The form N code: [`run_steps`], then the leave seam (entry 15).
///
/// # Safety
/// The NativeEntry contract.
unsafe fn body_n(cx: *mut NativeCx, fp: *mut u64) -> u64 {
    // SAFETY: caller contract; entry 15 takes the state of the last step.
    unsafe {
        let off = run_steps(cx, fp, CodeForm::Nested);
        let acc = (*cx.cast::<Cx>()).tier.out_acc;
        entry::<RtFn1>(cx, layout::RT_RUN_T0)(cx, fp, off, acc)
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
            run_steps(core::ptr::from_mut(cx).cast(), fp, CodeForm::Threaded);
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

/// The callees of the calls: `k(a)` gives `a`, `self_()` its receiver, `thr()` throws, `print` is
/// a host function, `one` is no function, `F` is a constructor.
const CALLEES: [&str; 6] = ["k", "self_", "thr", "print", "one", "F"];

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
        // A property of a register past 127: a hit, a record, a cold load and a throw.
        O::Wide => {
            let far = a.b.new_register_list(200).get(199);
            a.b.ldar(x).star(far);
            a.get_named(far, "p");
        }
        O::ExtraWide => _ = a.b.ldar(x).mod_smi(1_000_003, a.bin),
        O::ModSmi => _ = a.b.ldar(x).mod_smi(7, a.bin),
        O::DivSmi => _ = a.b.ldar(x).div_smi(2, a.bin),
        O::Mod => _ = a.b.ldar(y).r#mod(x, a.bin),
        O::StaInArrayLiteral => {
            // Element 0, or a far one.
            let (at, s) = (
                a.b.new_register(),
                a.b.feedback_slot(FeedbackSlotKind::StoreInArrayLiteral),
            );
            a.b.create_empty_array_literal(a.lit).star(r);
            a.b.lda_smi(if caught { 9 } else { 0 }).star(at);
            a.b.ldar(x).sta_in_array_literal(r, at, s);
            a.get_named(r, "length");
        }
        O::DefineKeyedOwnProperty | O::DefineKeyedOwnPropertyInLiteral => {
            let s = a.b.feedback_slot(FeedbackSlotKind::DefineKeyedOwn);
            a.b.create_empty_object_literal().star(r).ldar(y);
            if op == O::DefineKeyedOwnProperty {
                a.b.define_keyed_own_property(r, x, 0, s);
            } else {
                a.b.define_keyed_own_property_in_literal(r, x, 0, s);
            }
            a.b.ldar(x).get_keyed_property(r, a.keyed);
        }
        O::GetNamedPropertyFromSuper => {
            let k = a.b.string_constant("p");
            a.b.ldar(x).get_named_property_from_super(y, k, a.named);
        }
        O::DeletePropertyStrict => _ = a.b.ldar(y).delete_property_strict(x),
        O::DeletePropertySloppy => _ = a.b.ldar(y).delete_property_sloppy(x),
        O::TestIn => {
            let s = a.b.feedback_slot(FeedbackSlotKind::HasKeyed);
            a.b.ldar(y).test_in(x, s);
        }
        O::ToName => _ = a.b.ldar(x).to_name(),
        O::ToObject => _ = a.b.ldar(x).to_object(r).ldar(r),
        O::ToString => _ = a.b.ldar(x).to_string(),
        O::CallRuntime => {
            let args = a.b.new_register_list(2);
            a.b.ldar(x).star(args.get(0)).lda_true().star(args.get(1));
            if caught {
                let none = a.b.new_register_list(0);
                a.b.call_runtime(RuntimeId::ThrowSymbolIteratorInvalid, none, 0);
            } else {
                a.b.call_runtime(RuntimeId::CreateIterResultObject, args, 2)
                    .star(r);
                a.get_named(r, "value");
            }
        }
        O::CreateRegExpLiteral => {
            let k = a.b.string_constant("a+");
            a.b.create_reg_exp_literal(k, a.lit, 0);
        }
        O::CreateArrayLiteral => {
            let v = [Some(a.b.number_constant(2.5)), None].to_vec();
            let bp = a.b.array_boilerplate(v);
            a.b.create_array_literal(bp, a.lit, 1).star(r);
            a.get_named(r, "length");
        }
        O::CreateEmptyArrayLiteral => _ = a.b.create_empty_array_literal(a.lit),
        O::CreateArrayFromIterable => _ = a.b.ldar(x).create_array_from_iterable(),
        O::CreateEmptyObjectLiteral => _ = a.b.create_empty_object_literal(),
        O::CloneObject => {
            let s = a.b.feedback_slot(FeedbackSlotKind::CloneObject);
            a.b.clone_object(x, 0, s).star(r);
            a.get_named(r, "p");
        }
        O::GetTemplateObject => {
            let k = a.b.template_object(vec![("x".into(), Some("x".into()))]);
            a.b.get_template_object(k, a.lit).star(r);
            a.get_named(r, "length");
        }
        O::CreateClosure => {
            let k = a.b.function_constant(child(caught));
            a.b.create_closure(k, a.closure, 0);
        }
        O::CreateFunctionContext | O::CreateBlockContext => {
            let k =
                a.b.scope_constant(ScopeId(u32::from(op == O::CreateBlockContext)));
            if op == O::CreateBlockContext {
                a.b.create_block_context(k);
            } else {
                a.b.create_function_context(k, 2);
            }
            a.b.star(r).ldar(x).sta_context_slot(r, 0, 0);
            a.b.lda_context_slot(r, 0, 0);
        }
        O::CreateCatchContext => {
            let k = a.b.scope_constant(ScopeId(2));
            a.b.create_catch_context(x, k).star(r);
            a.b.lda_context_slot(r, 0, 0);
        }
        O::CreateUnmappedArguments => {
            a.b.create_unmapped_arguments().star(r);
            a.get_named(r, "length");
        }
        O::CreateRestParameter => {
            a.b.create_rest_parameter().star(r);
            a.get_named(r, "length");
        }
        // The last key of `for (k in x)`.
        O::JumpIfForInDone | O::ForInEnumerate | O::ForInPrepare | O::ForInNext | O::ForInStep => {
            let s = a.b.feedback_slot(FeedbackSlotKind::ForIn);
            let (cache, at) = (a.b.new_register_list(3), a.b.new_register());
            let pair = RegisterList::new(cache.first().local_index().unwrap(), 2);
            let (next, done) = (a.b.new_label(), a.b.new_label());
            a.b.lda_null().star(r).ldar(x);
            a.b.jump_if_undefined_or_null(done).to_object(ctx);
            a.b.for_in_enumerate(ctx).for_in_prepare(cache, s);
            a.b.lda_zero().star(at);
            let head = a.b.bound_label();
            a.b.jump_if_for_in_done(done, at, cache.get(2));
            a.b.for_in_next(ctx, at, pair, s).jump_if_undefined(next);
            a.b.star(r);
            a.b.bind(next);
            a.b.for_in_step(at).jump_loop(head, 0, a.loop_);
            a.b.bind(done);
            a.b.ldar(r);
        }
        O::GetIterator => _ = a.b.get_iterator(x, a.named, a.call),
        O::SetPendingMessage => {
            a.b.lda_the_hole().set_pending_message();
            a.b.set_pending_message().ldar(x);
        }
        O::ThrowIfNotSuperConstructor => {
            a.b.throw_if_not_super_constructor(x).ldar(x);
        }
        _ => call_body(a, op, x, y),
    }
}

/// The call `op` of `x` with `y` as the receiver and as each argument.
fn call_body(a: &mut Asm, op: Opcode, x: Register, y: Register) {
    use Opcode as O;
    let (list, s) = (a.a, a.call);
    for i in 0..3 {
        a.b.ldar(y).star(list.get(i));
    }
    a.b.ldar(x);
    match op {
        O::CallAnyReceiver => _ = a.b.call_any_receiver(x, list, 3, s),
        O::CallProperty => _ = a.b.call_property(x, list, 3, s),
        O::CallProperty0 => _ = a.b.call_property0(x, y, s),
        O::CallProperty1 => _ = a.b.call_property1(x, y, y, s),
        O::CallProperty2 => _ = a.b.call_property2(x, y, y, y, s),
        O::CallUndefinedReceiver => _ = a.b.call_undefined_receiver(x, list, 3, s),
        O::CallUndefinedReceiver0 => _ = a.b.call_undefined_receiver0(x, s),
        O::CallUndefinedReceiver1 => _ = a.b.call_undefined_receiver1(x, y, s),
        O::CallUndefinedReceiver2 => _ = a.b.call_undefined_receiver2(x, y, y, s),
        O::Construct => _ = a.b.construct(x, list, 3, s),
        _ => unreachable!("{op:?} has no case"),
    }
}

/// The opcodes with test functions, in order.
fn all_ops() -> impl Iterator<Item = Opcode> {
    HOT.into_iter().chain(CALLS).chain(PREFIXES)
}

/// The function that the `CreateClosure` function with this `caught` makes a closure of: it comes
/// right after that function in the unit.
fn child(caught: bool) -> FunctionId {
    let at = all_ops()
        .position(|op| op == Opcode::CreateClosure)
        .unwrap() as u32;
    FunctionId(1 + 2 * at + 2 * u32::from(caught) + 1)
}

/// The script: the globals of [`VALUES`] and [`CALLEES`], `g`, and the functions `t0`, `t1`, ...
/// (2 per opcode of [`all_ops`]).
fn program() -> VerifiedUnit {
    let (mut fns, mut names) = (Vec::new(), Vec::new());
    for (i, op) in all_ops().enumerate() {
        for caught in [false, true] {
            names.push((fns.len() + 1, format!("t{}", 2 * i + usize::from(caught))));
            fns.push(function(op, caught));
            if op == Opcode::CreateClosure {
                let mut c = Asm::new(meta("child", 0, fns.len() as u32, 0, 0));
                assert_eq!(child(caught), FunctionId(fns.len() as u32 + 1));
                c.b.lda_undefined().return_();
                fns.push(c.finish());
            }
        }
    }
    for (i, name) in ["F", "k", "self_", "thr"].into_iter().enumerate() {
        names.push((fns.len() + 1 + i, name.to_string()));
    }
    let mut ctor = Asm::new(meta("F", 0, 0, 0, 0));
    ctor.b.lda_undefined().return_();
    let mut k = Asm::new(meta("k", 1, 0, 0, 0));
    let a = k.b.parameter(0);
    k.b.ldar(a).return_();
    let mut this = Asm::new(meta("self_", 0, 0, 0, 0));
    let r = this.b.receiver();
    this.b.ldar(r).return_();
    let mut thr = Asm::new(meta("thr", 0, 0, 0, 0));
    thr.b.lda_smi(7).throw();
    fns.extend([ctor, k, this, thr].map(Asm::finish));
    let mut s = Asm::script(0);
    for (id, name) in names {
        let c = s.b.function_constant(FunctionId(id as u32));
        s.b.create_closure(c, s.closure, 0);
        s.sta_global(&name);
    }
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
    let names = vec![("a", VariableMode::Var), ("b", VariableMode::Let)];
    let one = |name| vec![(name, VariableMode::Let)];
    let scopes = vec![
        (ScopeKind::Function, None, names),
        (ScopeKind::Block, None, one("c")),
        (ScopeKind::Catch, None, one("d")),
    ];
    unit_with_scopes("", scopes, all)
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

/// A word of a feedback slot in a form that 2 isolates share: a cell is its kind, and a native
/// word (the target of a Call slot) has no address.
fn word(w: u64) -> String {
    if crate::kinds::is_cell_bits(w) {
        format!("cell of kind {}", crate::kinds::cell_kind(w))
    } else if (1 << 49..0xFFFE << 48).contains(&w) {
        "a native word".to_string()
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
    if CALLS.contains(&op) {
        return CALLEES.map(|g| ["o", "half"].map(|y| (g, y))).concat();
    }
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
            | O::Mod
            | O::TestIn
            | O::DeletePropertyStrict
            | O::DeletePropertySloppy
    );
    let ys = if two { &VALUES[..] } else { &VALUES[..1] };
    VALUES
        .iter()
        .flat_map(|&x| ys.iter().map(move |&y| (x, y)))
        // No array of 2^31 elements; a define has an object (BytecodeGen).
        .filter(|&(_, y)| !(op == O::SetKeyedProperty && y == "max"))
        .filter(|(x, _)| op != O::DefineNamedOwnProperty || VALUES[9..].contains(x))
        // The home object of a method.
        .filter(|(x, _)| op != O::GetNamedPropertyFromSuper || VALUES[9..].contains(x))
        .collect()
}

/// The result lines and the steps of one run.
type Out = (Vec<String>, Vec<Step>);

/// Runs every function on its cases, in the record window, outside it, and with a budget that
/// runs out at the first call of the function; gives each result and the feedback slots of each
/// function.
fn run(d: Dispatch, feedback: Feedback, who: Who) -> Out {
    run_in(d, ExecOptions::default().feedback(feedback), 0, who)
}

/// The states of `tier::TierWord`: with code, and refused (no question comes, so no records).
const INSTALLED: u32 = 1 << 24;
const REFUSED: u32 = 2 << 24;

/// [`run`] with these options. With a word `tier`, each function under test has it, and each other
/// function is refused.
fn run_in(d: Dispatch, exec: ExecOptions, tier: u32, who: Who) -> Out {
    let c = IsolateConfig {
        feedback_threshold: 0,
        ..config(d, false)
    };
    let mut iso = Isolate::new_with(c, exec).unwrap();
    iso.register_host_function("print", 1, crate::tests::print);
    iso.with_cx_checkpoint(|cx| cx.run_script(program(), "lean.js").map(|_| ()))
        .unwrap();
    LOG.with(|l| l.borrow_mut().clear());
    if tier != 0 {
        let units = iso.rt.units.borrow();
        let infos = &units.last().expect("the unit").infos;
        infos
            .iter()
            .for_each(|fi| tier::set_word(&iso.rt, fi, REFUSED));
    }
    let mut out = Vec::new();
    for (i, op) in all_ops().flat_map(|op| [op, op]).enumerate() {
        let name = format!("t{i}");
        if tier != 0 {
            tier::set_word(&iso.rt, info(&iso, &name), tier);
        }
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
        for (x, y) in cases(op) {
            for budget in [BUDGET - 1, BUDGET / 2, 2] {
                iso.cx.budget = budget;
                let args = [iso.global_raw(x).unwrap(), iso.global_raw(y).unwrap()];
                let r = iso.call_raw(f, Value::UNDEFINED, &args);
                let t = text(&iso, r);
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

fn text(iso: &Isolate, r: Result<Value, crate::Exception>) -> String {
    match r {
        Ok(v) => iso.display_raw(v),
        Err(e) => format!("throw {}", e.message),
    }
}

/// Runs `f` on a thread with a 512 MiB stack (a debug build makes no tail call); fails the test
/// if it has no result after `secs` seconds.
pub(super) fn guarded_for<T: Send + 'static>(
    secs: u64,
    f: impl FnOnce() -> T + Send + 'static,
) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    let t = std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(move || _ = tx.send(f()))
        .unwrap();
    match rx.recv_timeout(std::time::Duration::from_secs(secs)) {
        Ok(v) => v,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("no result after {secs} s"),
        Err(_) => std::panic::resume_unwind(t.join().unwrap_err()),
    }
}

/// [`run`] with a time guard of 120 s.
fn guarded(d: Dispatch, feedback: Feedback, who: Who) -> Out {
    guarded_for(120, move || run(d, feedback, who))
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
            assert_eq!(nested(Steps::Direct), (lean.clone(), steps.clone()));
            same(&format!("{what}: the generic steps"), &generic, &want);
            assert!(steps == generic_steps, "{what}: the step results");
            let ran = |steps: &[Step], op, kinds: &[u8]| {
                let n = steps.iter().filter(|s| s.0 == op && kinds.contains(&s.1));
                assert!(n.count() > 0, "{what}: {op:?} ran, {kinds:?}");
            };
            for op in HOT {
                ran(&steps, op, &[0, 1]);
            }
            ran(&steps, Opcode::ModSmi, &[0]);
            // The form T code runs only where a T0 push enters it (D4).
            if d == Dispatch::Match {
                continue;
            }
            let threaded = |s| guarded(d, fb, Who::T1(CodeForm::Threaded, s));
            let (lean, steps) = threaded(Steps::Table);
            same(&format!("{what}: form T"), &lean, &want);
            let (generic, generic_steps) = threaded(Steps::Generic);
            assert_eq!(threaded(Steps::Direct), (lean.clone(), steps.clone()));
            same(&format!("{what}: form T, generic"), &generic, &want);
            assert!(steps == generic_steps, "{what}: the step results of form T");
            for op in CALLS {
                // A pushed callee, a host function (a construct: none), a throw.
                ran(&steps, op, &[3]);
                ran(&steps, op, &[2]);
                if op != Opcode::Construct {
                    ran(&steps, op, &[0]);
                }
            }
        }
    }
}

/// Under the feedback mode `window` the steps of a function with T1 code leave the records of `full`, as T1
/// text runs a case in line only with its record. Those of a refused function leave none.
#[test]
fn t1_lean_steps_record_for_a_function_with_code() {
    static NONE: tier::TierHooks = tier::TierHooks {
        on_hot: |_, _, _| {},
        on_osr: |_, _, _| 0,
        on_invalidate: |_, _| {},
    };
    let exec = ExecOptions::jit().tier_hooks(&NONE, tier::TierStart::Sampled);
    if !exec.preset().available() {
        return;
    }
    let slots = |lines: &[String], op: Opcode, polls: bool| -> Vec<String> {
        let start = format!("{op:?} ");
        let of = lines.iter().filter(|l| l.starts_with(&start));
        // (Slot 11 of an `Asm` function counts the polls of its loop, which `window` does at all times.)
        of.filter(|l| l.contains(" slot ") && (polls || !l.contains(" slot 11: ")))
            .cloned()
            .collect()
    };
    for &d in Dispatch::ALL {
        let threaded = d != Dispatch::Match;
        for (form, steps) in [
            (CodeForm::Nested, Steps::Table),
            (CodeForm::Nested, Steps::Direct),
            (CodeForm::Nested, Steps::Generic),
            (CodeForm::Threaded, Steps::Table),
            (CodeForm::Threaded, Steps::Generic),
        ] {
            if form == CodeForm::Threaded && !threaded {
                continue;
            }
            let run = |feedback, word| {
                let exec = exec.feedback(feedback);
                guarded_for(120, move || run_in(d, exec, word, Who::T1(form, steps))).0
            };
            let (full, ics) = (run(Feedback::FULL, 0), run(Feedback::ICS_ONLY, 0));
            let code = run(Feedback::WINDOW, INSTALLED);
            let none = run(Feedback::WINDOW, REFUSED);
            let mut more = 0;
            for op in all_ops() {
                let what = format!("{} {form:?} {steps:?} {op:?}", d.name());
                let of = |lines| slots(lines, op, true);
                more += u32::from(of(&full) != of(&ics));
                same(&format!("{what}, code"), &of(&code), &of(&full));
                let of = |lines| slots(lines, op, false);
                same(&format!("{what}, no code"), &of(&none), &of(&ics));
            }
            assert!(more > 15, "{more} opcodes with a record");
        }
    }
}

/// The opcodes whose entry of `table` (the addresses) is not `generic`.
fn lean_bytes(table: [usize; 256], generic: usize) -> Vec<Opcode> {
    (0..=u8::MAX)
        .filter(|&b| table[b as usize] != generic)
        .map(|b| Opcode::from_u8(b).expect("a lean function of an opcode"))
        .collect()
}

#[test]
fn t1_lean_tables_name_the_hot_opcodes() {
    let sorted = |ops: &[Opcode]| {
        let mut v = ops.to_vec();
        v.sort_by_key(|op| *op as u8);
        v
    };
    let steps = crate::interp::step_op::TABLE.map(|f| f as usize);
    let steps = lean_bytes(steps, step_generic as *const () as usize);
    assert_eq!(steps, sorted(&[&HOT[..], &PREFIXES].concat()));
    for op in HOT {
        let f = op.info().flags;
        assert!(op.prefix_scale().is_none(), "{op:?}");
        // A call pushes a frame in its fast body: never a lean step. The other 2 opcodes with the
        // flag run what they call to its end, in Rust.
        assert!(
            !f.contains(ep9_bytecode::OpcodeFlags::CALL)
                || matches!(op, Opcode::CallRuntime | Opcode::GetIterator),
            "{op:?}"
        );
        assert!(!f.contains(ep9_bytecode::OpcodeFlags::RETURN), "{op:?}");
    }
    let calls = crate::interp::step_call::TABLE.map(|f| f as usize);
    let calls = lean_bytes(calls, call_generic as *const () as usize);
    assert_eq!(calls, sorted(&CALLS));
}

#[test]
fn t1_lean_a_keyed_hit_records_above_the_window_floor() {
    let floor = layout::PROFILE_WINDOW_FLOOR;
    for lean in [false, true] {
        // The budget at the load (the function uses no unit after it), and the slot of the site.
        let seen = guarded_for(60, move || {
            let hit = |budget| {
                let c = IsolateConfig {
                    feedback_threshold: 0,
                    ..config(Dispatch::DEFAULT, false)
                };
                // A build with no `jit` feature has `ics_only` as its default: no record.
                let exec = ExecOptions::default().feedback(Feedback::FULL);
                let mut iso = Isolate::new_with(c, exec).unwrap();
                iso.register_host_function("print", 1, crate::tests::print);
                iso.with_cx_checkpoint(|cx| cx.run_script(program(), "lean.js").map(|_| ()))
                    .unwrap();
                if lean {
                    let start = code_n as *const () as usize;
                    // SAFETY: as in `run`.
                    let r = unsafe {
                        let (fi, kind) = (info(&iso, "t0"), DispatchKind::Baseline);
                        install_code_form(&iso.rt, fi, kind, CodeForm::Nested, start..start + 1)
                    };
                    r.unwrap();
                }
                // `arr[1]` with the first function of the first hot opcode, `GetKeyedProperty`.
                let f = iso.global_raw("t0").unwrap();
                let args = [iso.global_raw("arr").unwrap(), Value::int32(1)];
                iso.cx.budget = budget;
                let v = iso.call_raw(f, Value::UNDEFINED, &args).unwrap();
                assert_eq!(v.as_int32(), Some(2));
                (iso.cx.budget, slots(&iso, "t0"))
            };
            (floor - 1..floor + 4).map(hit).collect::<Vec<_>>()
        });
        let at = |budget| seen.iter().find(|s| s.0 == budget).map(|s| &s.1);
        let (none, some) = (at(floor).unwrap(), at(floor + 1).unwrap());
        assert_ne!(none, some, "lean {lean}: the edge of the window");
        for (budget, slots) in &seen {
            let want = if *budget > floor { some } else { none };
            assert_eq!(slots, want, "lean {lean}: budget {budget}");
        }
        let empty = word(crate::frame::int32_bits(0));
        assert!(none.iter().all(|s| s.ends_with(&empty)), "{none:?}");
    }
}

#[test]
fn t1_lean_calls_on_a_full_stack_throw() {
    let r = guarded_for(30, || {
        // Only a threaded dispatch runs form T code.
        let mut iso = crate::tests::isolate(config(Dispatch::Sibling, false));
        iso.with_cx_checkpoint(|cx| cx.run_script(program(), "lean.js").map(|_| ()))
            .unwrap();
        let start = code_t as crate::interp::Handler as usize;
        let mut out = Vec::new();
        for (i, op) in CALLS.into_iter().enumerate() {
            let name = format!("t{}", 2 * (HOT.len() + i));
            // SAFETY: as in `run`.
            let r = unsafe {
                let (fi, kind) = (info(&iso, &name), DispatchKind::Baseline);
                install_code_form(&iso.rt, fi, kind, CodeForm::Threaded, start..start + 1)
            };
            r.unwrap();
            let f = iso.global_raw(&name).unwrap();
            let args = [iso.global_raw("F").unwrap(), Value::int32(1)];
            for steps in [Steps::Table, Steps::Generic] {
                STEPS.set(steps);
                FULL.set(true);
                let r = iso.call_raw(f, Value::UNDEFINED, &args);
                FULL.set(false);
                out.push((op, steps, text(&iso, r)));
                let r = iso.call_raw(f, Value::UNDEFINED, &args);
                assert!(r.is_ok(), "{op:?}: the isolate goes on");
            }
            uninstall_code(&iso.rt, info(&iso, &name)).unwrap();
        }
        STEPS.set(Steps::Table);
        out
    });
    for (op, steps, t) in r {
        assert!(t.starts_with("throw RangeError"), "{op:?} {steps:?}: {t}");
    }
}

#[test]
fn t1_lean_entries_refuse_an_offset_past_the_code() {
    let r = guarded_for(30, || {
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
