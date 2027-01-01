//! The frames of T1 code that a connect finds on the stack go on in the interpreter (H24 Decision:
//! "its frames deopt lazily").
//!
//! A frame of T1 code is a frame of the interpreter word for word, and at each call out of the text
//! every register is in it (H38 D1, R2). So nothing is rebuilt: the frame needs a pc. T1 text goes on
//! wherever an entry of the runtime table says (the step result rule, `interp::dsl::step_result`): the
//! way that a found handler takes.
//!
//! ```text
//! connect at a poll of the top frame, or of a frame above F
//!   F polls (`poll_loop`, a call)     --> [`after_poll`]       0, then the unwind entry: [`left`]. Also for a
//!                                                              client that came and went in the poll
//!   F waits, Rust code has its pc     --> [`after_step`]       when the call ends: 0, the state in Cx::out_*
//!     (a builtin; each call of form N)    [`after_call`]       the same for `call_any`: 0, then [`left`]
//!   F waits, its callee returns to    --> [`waiting_frames`]   the return pc becomes [`BACK`]; when the
//!     a resume marker of its text                              callee returns: [`back`]
//!   F runs a `debugger` statement     --> [`after_step`]       0, the state before the statement
//!   F throws, or a callee does        --> a handler runs in the interpreter anyway
//! ```
//!
//! So no text of F runs after the first of these, and no `debugger` statement of F before it: F meets
//! each of them and each breakpoint in its copy ([`frames::top_to_copy`]). Form T: F leaves the text
//! by the jump to the state. Form N: the text ends with the result of the interpreter
//! (`native::rt_run_t0`).
//!
//! Frames of T2 code, and of code of a unit that came into its slot with the feedback vector (`unit_hot.rs`, its
//! optimized code too), are of this kind: at each call and at each poll each register that the bytecode still reads
//! is in the frame (`ep9_opt`, `pass/sync.rs`). Not here: a frame of a unit that
//! `Cx::run_script_installing_unit_code` installed. Such code can keep a register outside of the frame.

use ep9_bytecode::{Opcode, RuntimeId, decode_at};

use crate::error::FrameRef;
use crate::frame::{UNDEFINED, native_of, slot};
use crate::interp::{Cx, OP_DEBUG_TRAP, OP_RESUME_NATIVE};
use crate::runtime::Runtime;

use super::{DebugState, frames, park, state, twin};

/// The return pc of a callee whose caller left its T1 text while it waited: the byte sends the return
/// to `trap::trap`, which knows the address. The offset of the call is in the offset slot of the
/// caller, as for a resume marker (H14).
static BACK: [u8; 1] = [OP_DEBUG_TRAP];

/// Whether `pc` is [`BACK`].
#[inline(always)]
pub(crate) fn is_back(pc: *const u8) -> bool {
    core::ptr::eq(pc, BACK.as_ptr())
}

/// Whether the T1 text of the frame `fp` must not go on.
fn must_leave(d: &DebugState, fp: *mut u64) -> bool {
    let info = FrameRef(fp).info();
    d.connected.get() && !park::optimized(d, info) && frames::is_program(d, info)
}

/// At the end of a connect: every waiting frame of T1 code whose pc only the header of its callee has
/// goes on in the interpreter when that callee returns.
pub(super) fn waiting_frames(rt: &Runtime, d: &DebugState) {
    let mut callee = FrameRef(rt.stack().fp());
    while !callee.is_null() {
        let f = callee.caller();
        if f.is_null() {
            return;
        }
        // SAFETY: the return pc of a live frame points to an instruction, to a VM stub or to a resume
        // marker: a readable byte.
        if unsafe { *callee.return_pc() } == OP_RESUME_NATIVE && must_leave(d, f.0) {
            // SAFETY: a header slot of a live frame, which is read from the header when the frame
            // returns (`native::restore_return_pc` keeps a word that changed).
            unsafe { *callee.0.offset(slot::RETURN_PC) = native_of(BACK.as_ptr()) };
        }
        callee = f;
    }
}

/// The callee of the frame `fp` returned to [`BACK`] with the result `acc`: ends the instruction that
/// called it, as the text at the resume marker does, and gives the state after it (`trap::trap`).
///
/// # Safety
/// `fp` is the live top frame, and its offset slot names the instruction that waits.
pub(super) unsafe fn back(cx: &mut Cx, fp: *mut u64, acc: u64) -> u64 {
    let rt = cx.rt();
    let d = state(rt).expect("a connect wrote the return pc");
    let f = FrameRef(fp);
    let info = f.info();
    let offset = f.saved_offset();
    let insn = decode_at(twin::pristine(info), offset).expect("verified code");
    rt.enter(fp, info.code.wrapping_add(offset as usize));
    // An accessor call (`native::rt_access_push`); the result of each other call is the accumulator.
    let acc = match insn.opcode {
        Opcode::GetNamedPropertyStar => {
            let to = crate::interp::dsl::R::from_operand(insn.operand(3) as i32).0;
            // SAFETY: a register operand of verified code names a slot of the live frame.
            unsafe { *fp.offset(to) = acc };
            acc
        }
        Opcode::SetNamedProperty => {
            let kept = info.register_count as usize + crate::layout::ACCESS_SLOTS - 1;
            // SAFETY: the slot below the frame of the setter, which `native::push_accessor` wrote.
            // Nothing was pushed since that frame returned.
            unsafe { *fp.add(kept) }
        }
        Opcode::CallRuntime => {
            debug_assert_eq!(
                insn.unsigned(0),
                RuntimeId::RunClassFieldsInitializer as u32
            );
            UNDEFINED
        }
        _ => acc,
    };
    let next = info.code.wrapping_add(insn.next_offset() as usize);
    cx.out_pc = frames::top_to_copy(rt, d, fp, next);
    cx.out_fp = fp;
    acc
}

/// A step entry of the runtime table ran the instruction at `pc` of the T1 frame `fp` to its end, with
/// the result `r`: gives `r`, or 0 with the state in `Cx::out_*` if the frame goes on in the
/// interpreter. 0 (a throw, or another state) stays: that state is one of the interpreter.
#[inline(always)]
pub(crate) fn after_step(cx: &mut Cx, fp: *mut u64, pc: *const u8, r: u64) -> u64 {
    if state(cx.rt()).is_none() {
        return r;
    }
    step_ended(cx, fp, pc, r)
}

#[cold]
#[inline(never)]
fn step_ended(cx: &mut Cx, fp: *mut u64, pc: *const u8, r: u64) -> u64 {
    if r == 0 || !waits_in_t0(cx, fp) {
        return r;
    }
    // The frame can run its copy since the step began (`native::rt_construct` of a class with fields).
    let pc = frames::pc_of_throw(fp, pc);
    let info = FrameRef(fp).info();
    let offset = info.offset_of(pc).expect("a pc of the frame");
    let insn = decode_at(twin::pristine(info), offset).expect("verified code");
    let size = match insn.opcode {
        // Without a debugger it does nothing: it runs again, where it can pause.
        Opcode::Debugger => 0,
        // Entry 32 leaves this write to the text (`native::rt_access_getter`); each other step made it.
        Opcode::GetNamedPropertyStar => {
            let to = crate::interp::dsl::R::from_operand(insn.operand(3) as i32).0;
            // SAFETY: a register operand of verified code names a slot of the live frame.
            unsafe { *fp.offset(to) = r };
            insn.size() as usize
        }
        _ => insn.size() as usize,
    };
    go_on(cx, fp, pc.wrapping_add(size), r)
}

/// The state of the interpreter for the frame `fp` of T1 code: `pc`, or the same place of its copy.
fn go_on(cx: &mut Cx, fp: *mut u64, pc: *const u8, acc: u64) -> u64 {
    let rt = cx.rt();
    let d = state(rt).expect("a debugger is attached");
    cx.out_pc = frames::top_to_copy(rt, d, fp, pc);
    cx.out_fp = fp;
    cx.tier.out_acc = acc;
    0
}

/// [`after_step`] for the call entry of form N, whose text takes a result 0 for a throw and asks the
/// unwind entry: that one finds the state ([`left`]).
#[inline(always)]
pub(crate) fn after_call(cx: &mut Cx, fp: *mut u64, pc: *const u8, r: u64) -> u64 {
    if state(cx.rt()).is_none() {
        return r;
    }
    let to = step_ended(cx, fp, pc, r);
    if r != 0 && to == 0 {
        note(cx, fp);
    }
    to
}

/// A poll of T1 text in the frame `fp` gave `r`; the text would go on at `pc`. As [`after_call`].
#[inline(always)]
pub(crate) fn after_poll(cx: &mut Cx, fp: *mut u64, pc: *const u8, r: u64) -> u64 {
    if state(cx.rt()).is_none() {
        return r;
    }
    poll_ended(cx, fp, pc, r)
}

#[cold]
#[inline(never)]
fn poll_ended(cx: &mut Cx, fp: *mut u64, pc: *const u8, r: u64) -> u64 {
    let d = state(cx.rt()).expect("tested by the caller");
    // Optimized code of a unit keeps checks and loads over the poll of a loop. So a frame leaves after JS of the
    // client, also if the client is gone again, and if it is no frame of the program.
    let changed = d.served.replace(false) && !park::optimized(d, FrameRef(fp).info());
    if r == 0 || !(changed || must_leave(d, fp)) {
        return r;
    }
    go_on(cx, fp, pc, UNDEFINED);
    note(cx, fp);
    0
}

fn note(cx: &Cx, fp: *mut u64) {
    let d = state(cx.rt()).expect("a debugger is attached");
    d.left.set(fp.addr());
}

/// The unwind entries of the runtime table, with no exception: the accumulator of the state in
/// `Cx::out_*`, if [`after_call`] or [`after_poll`] made it for the frame `fp`. Nothing ran since.
#[cold]
#[inline(never)]
pub(crate) fn left(cx: &Cx, fp: *mut u64) -> Option<u64> {
    let d = state(cx.rt())?;
    (d.left.replace(0) == fp.addr() && cx.out_fp == fp).then_some(cx.tier.out_acc)
}

/// A call entry of form T pushed a frame above the T1 frame `fp`: whether `fp` goes on in the
/// interpreter after it (a client came in a part of the call that ran JS, as the iterator of a
/// spread). Then the return pc of the new frame stays the next instruction, as for a caller in T0.
///
/// That client can be gone again. Then `fp` still does if it runs its copy now: the text reads the
/// feedback vector from the info of the frame, and a copy has none.
#[inline(always)]
pub(crate) fn waits_in_t0(cx: &Cx, fp: *mut u64) -> bool {
    state(cx.rt()).is_some_and(|d| FrameRef(fp).info().is_debug_twin() || must_leave(d, fp))
}

/// Where the call at `pc` of the top frame `fp` starts again after its poll served a debugger: in the
/// copy of its function, or at `pc` if the byte is a trap now or the frame runs T1 text. `None`: the
/// call goes on.
#[inline(always)]
pub(crate) fn call_after_poll(cx: &Cx, fp: *mut u64, pc: *const u8) -> Option<*const u8> {
    let rt = cx.rt();
    let d = state(rt)?;
    again_at(rt, d, fp, pc)
}

#[cold]
#[inline(never)]
fn again_at(rt: &Runtime, d: &DebugState, fp: *mut u64, pc: *const u8) -> Option<*const u8> {
    if !d.connected.get() {
        return None;
    }
    let to = frames::top_to_copy(rt, d, fp, pc);
    let info = FrameRef(fp).info();
    // SAFETY: an instruction start of the code of the live frame.
    let armed = unsafe { *to } == OP_DEBUG_TRAP;
    let in_text = !info.is_debug_twin() && park::had_code(info) && must_leave(d, fp);
    (to != pc || armed || in_text).then_some(to)
}
