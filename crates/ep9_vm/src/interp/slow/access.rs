//! The call of a getter, a setter or a class field initializer in a frame of the same interpreter
//! loop (ACCESS-FRAME), as a `Call*` instruction calls a function of the program.
//!
//! ```text
//!  GetNamedProperty           a GETTER case ─► the frame of the getter  ─► Return ─► the next instruction
//!  SetNamedProperty           a SETTER case ─► the frame of the setter  ─► Return ─► the next instruction
//!  RunClassFieldsInitializer  the frame of the initializer of the class ─► Return ─► the next instruction
//! ```
//!
//! The result of the last two is not the result of the call (the stored value, undefined), so they push
//! a frame only if the next instruction writes the accumulator and does not read it ([`next_writes`]).
//! `GetNamedPropertyStar` has a register to write after the call, so it takes the call from Rust.
//!
//! Before, Rust ran a loop of its own for each of these calls (`call::call_accessor`), which saves
//! and restores the registers of the CPU and needs native stack.
//!
//! In the sibling expansion the usual getter and setter do not come here: `interp::access_short` pushes the
//! same frame in fewer steps.
//!
//! [`push`] names what the callee must be. Everything else takes the call from Rust, with nothing
//! changed: a bound function, a proxy, a host function, a class constructor, a function of another
//! realm, a primitive receiver, a due poll or the last budget unit (that call samples the callee for
//! T1), the call that makes the feedback vector, a full VM stack (it throws the RangeError).
//!
//! The frame is a VM frame above the caller, so a throw in the callee walks on to the handlers of the
//! caller, and a stack trace names the caller by the instruction before the return pc (H14 "Positions
//! and unwinding").
//!
//! Only the handlers of T0 push such a frame: the instruction is not complete when they leave it. A
//! step of T1 code and a prefixed instruction complete it at once.

use ep9_bytecode::{AccUse, OPCODES, OperandScale};

use super::{info, property};
use crate::call;
use crate::construct_ic;
use crate::frame::UNDEFINED;
use crate::interp::Cx;
use crate::object;

/// Pushes the frame of `f` for an access of the live top frame `fp`, with `this` and the value `arg` of a
/// store; it returns to `next`, the instruction after the access. True: `cx.out_fp` and `cx.out_pc` are
/// the new frame and its start. False: nothing changed, and the caller makes the call from Rust.
///
/// The conditions are those of `call::call_accessor`, and a function with no feedback vector yet
/// counts its call here (as `ops::call_fast` does), up to the call that makes the vector. No
/// allocation, no JS: not a GC point.
#[inline(always)]
fn push(cx: &mut Cx, fp: *mut u64, next: *const u8, f: u64, this: u64, arg: Option<u64>) -> bool {
    // An object as `this` needs no wrap in sloppy code.
    if !object::is_function(f) || !object::is_object(this) || cx.budget <= 1 {
        return false;
    }
    let fi = object::function_info(f);
    // A host function and a function that is not compiled yet have no start.
    let Some(start) = call::start_pc(fi) else {
        return false;
    };
    if fi.is_class_constructor() || object::function_realm(f) != cx.realm {
        return false;
    }
    let mut calls = 0;
    if fi.vector.get() == UNDEFINED {
        calls = fi.invocations.get() + 1;
        if calls >= cx.feedback_threshold {
            return false;
        }
    }
    let base = fp.wrapping_add(info(fp).register_count as usize);
    // SAFETY: `fp` is the live top frame with no scratch area above it (bytecode runs), so every slot
    // from `base` on is free, and `push_frame` tests that the frame ends below the limit before it
    // writes. `this` and `arg` are valid Values.
    let new = unsafe {
        call::push_frame(
            base,
            cx.stack_limit,
            fi,
            f,
            this,
            u32::from(arg.is_some()),
            |_| arg.unwrap_or(UNDEFINED),
            fp,
            next,
            object::function_context(f),
            UNDEFINED,
        )
    };
    let Some(new) = new else {
        return false;
    };
    if calls != 0 {
        fi.invocations.set(calls);
    }
    cx.budget -= 1;
    cx.out_fp = new;
    cx.out_pc = start;
    #[cfg(test)]
    PUSHED.with(|n| n.set(n.get() + 1));
    true
}

#[cfg(test)]
thread_local! {
    /// Tests: how many frames [`push`] pushed.
    pub(crate) static PUSHED: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}

/// The getter `g` of the case of the named load at `pc`, for the receiver `o`: a frame of this loop
/// (the result is 0 with no pending exception), else the call from Rust (`property::get_cached`).
/// GC point.
#[inline(never)]
pub(super) fn getter(cx: &mut Cx, fp: *mut u64, pc: *const u8, g: u64, o: u64) -> u64 {
    if push(cx, fp, pc.wrapping_add(GET_NAMED_LEN), g, o, None) {
        return 0;
    }
    property::get_cached(cx, fp, pc, g, o)
}

/// The getter `g` of the case of the named load at `pc`, one-byte scale, in a handler of T0, for the
/// receiver `o`: true if its frame is pushed ([`push`]). False: nothing changed, and the caller takes
/// the general path. A part of the cold body (GET-FRAME-IN-LINE): with a call for each getter,
/// mobx-startup ran 1.6% to 2.1% more instructions. Out of line in debug builds, for the frame of the
/// handler (`ic::setter::getter_front`). Not a GC point.
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn getter_frame(cx: &mut Cx, fp: *mut u64, pc: *const u8, g: u64, o: u64) -> bool {
    push(cx, fp, pc.wrapping_add(GET_NAMED_LEN), g, o, None)
}

/// [`setter_frame`] out of line, for a caller that knows a setter in another way than from the case.
/// Not a GC point.
#[inline(never)]
pub(super) fn setter(cx: &mut Cx, fp: *mut u64, pc: *const u8, f: u64, o: u64, v: u64) -> bool {
    setter_frame(cx, fp, pc, f, o, v)
}

/// The call of a getter that gets no frame ([`getter_frame`]): `property::get_cached`. GC point.
#[inline(always)]
pub(crate) fn getter_call(cx: &mut Cx, fp: *mut u64, pc: *const u8, g: u64, o: u64) -> u64 {
    property::get_cached(cx, fp, pc, g, o)
}

/// The one-byte lengths of the accesses.
pub(crate) const GET_NAMED_LEN: usize = ep9_bytecode::Opcode::GetNamedProperty
    .info()
    .size(OperandScale::Single);
pub(crate) const SET_NAMED_LEN: usize = ep9_bytecode::Opcode::SetNamedProperty
    .info()
    .size(OperandScale::Single);
const CALL_RUNTIME_LEN: usize = ep9_bytecode::Opcode::CallRuntime
    .info()
    .size(OperandScale::Single);

/// True for the byte of an opcode that writes the accumulator and does not read it: no code can see
/// what the accumulator held before it.
static WRITES_ACC: [bool; 256] = {
    let mut t = [false; 256];
    let mut i = 0;
    while i < OPCODES.len() {
        t[OPCODES[i].opcode as usize] = matches!(OPCODES[i].acc, AccUse::Write);
        i += 1;
    }
    t
};

/// True if no code can see the accumulator that the frame of an accessor returns: the instruction at
/// `next`, the one after the access, writes it and does not read it.
#[inline(always)]
pub(crate) fn next_writes(next: *const u8) -> bool {
    // SAFETY: neither access ends a function, so `next` is an instruction of verified code.
    WRITES_ACC[usize::from(unsafe { *next })]
}

/// The setter `f` of the case (`ic::setter::store_front`) of the `SetNamedProperty` at `pc`, one-byte
/// scale, in a handler of T0: true if the frame for `o` and the value `v` is pushed ([`push`]). False:
/// nothing changed, and the caller takes `property::set_cached`. The handler reads the case itself, so a
/// store that misses for another reason does not come here. A part of the cold body, as
/// [`getter_frame`]. Not a GC point.
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn setter_frame(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    f: u64,
    o: u64,
    v: u64,
) -> bool {
    let next = pc.wrapping_add(SET_NAMED_LEN);
    next_writes(next) && push(cx, fp, next, f, o, Some(v))
}

/// `RunClassFieldsInitializer(constructor, receiver)` at one-byte scale in a handler of T0: undefined
/// if the class has no initializer or the object came with its fields (`construct_ic.rs`,
/// FIRST-FIELDS), 0 with no pending exception for the frame of it, else the runtime call. The result is
/// undefined, whatever the initializer returns. GC point.
#[inline(never)]
pub(crate) fn initializer(cx: &mut Cx, fp: *mut u64, pc: *const u8, args: isize) -> u64 {
    // SAFETY: the verifier checked that the 2 registers of the list lie in the live frame `fp`.
    let (constructor, this) = unsafe { (*fp.offset(args), *fp.offset(args + 1)) };
    if construct_ic::has_first_fields(constructor, this) {
        return UNDEFINED;
    }
    let Some(f) = super::class_fields::class_fields_initializer(cx, constructor) else {
        return UNDEFINED;
    };
    // The runtime call keeps the constant fields that `f` defines for the next objects, so it calls `f`
    // itself.
    let next = pc.wrapping_add(CALL_RUNTIME_LEN);
    if !construct_ic::keeps_fields(constructor, this, f)
        && next_writes(next)
        && push(cx, fp, next, f, this, None)
    {
        return 0;
    }
    let id = ep9_bytecode::RuntimeId::RunClassFieldsInitializer as u16;
    super::call_runtime(cx, fp, pc, id, args, 2)
}
