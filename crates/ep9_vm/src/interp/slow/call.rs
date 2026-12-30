//! Calls and constructs from bytecode. A bytecode callee's call is counted here, and the call
//! that reaches the feedback threshold makes its vector before the frame push (`feedback.rs`).
//!
//! A bound function callee (§10.4.1) is replaced by its innermost target FUNCTION before
//! anything else: its bound arguments go in front of the call's (`bound::unwrap`,
//! `bound::copy_chain_args`), its bound `this` replaces the receiver, and for `[[Construct]]`
//! new.target becomes the target while it is the bound function. The bound function stays in
//! the caller's callee register, so everything its chain holds stays rooted until the frame
//! push.
//!
//! Realms (H22-Q3): a bytecode callee of another realm does not get a frame here. It runs
//! nested through `call::call_function_object` (or `call::construct_function_object`), which
//! switches to its realm and back (`realm::enter_realm_of`, `realm::leave`): one Rust level per
//! cross-realm call, and the dispatch continues at the next instruction with its result, as
//! for a host callee. A host callee switches in `call::call_host`. So a frame pushed here
//! always runs in the caller's realm, and no return path needs a realm check. Spike B: a
//! native-slotted or (b) callee of another realm runs nested in its realm too
//! (`native::call_in_its_realm`).
//!
//! Native code (`native.rs`): a call of a FUNCTION with a Baseline or AotBaseline slot (no
//! construct, not host, not a class ctor) is entered natively: in every build late in
//! `do_call` (`call_native_cold`; MC-w30-2), and with `spike-native` first at two places:
//!
//! ```text
//! slow::call --enter, interrupt poll--> native_entry: unprefixed CallAnyReceiver, CallProperty,
//!   CallProperty0-2, CallUndefinedReceiver, CallUndefinedReceiver0-2 of a native-slotted
//!   callee; operands read at their fixed places, no decode_call, no Vec (M2-P3-D21-ENTRY)
//!   --anything else--> decode_call --> do_call --native-slotted callee, a prefixed call-->
//!   call_native (CallSite, before the args Vec)
//! ```

use ep9_value::Throw;

use crate::bound;
use crate::call::{self, ArgBuf, CallSite, ForwardList};
use crate::construct_ic;
use crate::conv::Res;
use crate::error::{self, not_implemented, stack_overflow};
use crate::feedback;
use crate::frame::{HOLE, UNDEFINED};
use crate::interp::{CONSTRUCT_RETURN_STUB, Cx};
use crate::kinds::{is_bound, is_callable};
use crate::leaf;
use crate::object::{self, is_array};
use crate::runtime::{Runtime, frame_top};
use crate::unit::FunctionInfo;

use super::iter::{KeepAlive, iterable_to_array};
use super::{enter, interrupt};

// ---- calls ---------------------------------------------------------------------------------

/// The call or construct instruction at `pc` (all `Call*` and `Construct*` opcodes); sets
/// `cx.out_fp`/`cx.out_pc`. `acc` is `new.target` for `Construct`. A bytecode callee gets a new
/// frame, no Rust recursion (a callee of another realm runs nested); a host callee runs here.
#[cold]
#[inline(never)]
pub(crate) fn call(cx: &mut Cx, fp: *mut u64, pc: *const u8, acc: u64) -> u64 {
    enter(cx, fp, pc);
    if cx.budget <= 0 {
        if interrupt(cx, fp) == 0 || crate::debug::at_poll(cx) == 0 {
            return error::unwind(cx, fp, pc);
        }
        // With a debugger the call can start again: in the debug copy of the function, at a trap that
        // is new, or in T0 for a frame of T1 code (`debug/`).
        if let Some(to) = crate::debug::call_after_poll(cx, fp, pc) {
            (cx.out_fp, cx.out_pc) = (fp, to);
            return acc;
        }
        // The caller gets its vector at a call poll too (PERF3 step-2 item 4), not only at a
        // JumpLoop poll: a loop whose polls always land on a call would get none. GC point,
        // as `count_call` below: the callee and arguments are in the caller's registers
        // (the frame is recorded) and `acc` is a Rust local.
        feedback::ensure(cx.rt(), cx.feedback_threshold, super::info(fp));
        sample_call_poll(cx, fp, pc);
    }
    // T1: the call that takes the last unit samples its callee; no poll of its own comes.
    if cx.budget == 1 {
        crate::tier::sample_callee(cx.rt(), fp, pc);
    }
    #[cfg(feature = "spike-native")]
    // SAFETY: `pc` is a call (or its prefix) of verified code in the live top frame `fp` (call.rs).
    if let Some(r) = unsafe { native_entry(cx, fp, pc) } {
        return match r {
            Ok(v) => v,
            Err(Throw) => error::unwind(cx, fp, pc),
        };
    }
    // SAFETY: as above (bytecode runs with no scratch area); M7-P0 CALLHOST: a host callee.
    let r = unsafe { host_entry(cx, fp, pc, acc) };
    match r.unwrap_or_else(|| do_call(cx, fp, &call::decode_call(fp, pc), acc)) {
        Ok(v) => v,
        Err(Throw) => error::unwind(cx, fp, pc),
    }
}

/// [`call()`] for a call at the plain opcode of a callee that no short path takes ([`call_fixed`],
/// [`short_bound`]): the decoded call at once, so no path is tried again.
#[inline(never)]
fn call_decoded(cx: &mut Cx, fp: *mut u64, pc: *const u8) -> u64 {
    if cx.budget <= 2 {
        return call(cx, fp, pc, UNDEFINED);
    }
    enter(cx, fp, pc);
    match do_call(cx, fp, &call::decode_call(fp, pc), UNDEFINED) {
        Ok(v) => v,
        Err(Throw) => error::unwind(cx, fp, pc),
    }
}

// One copy in each of its 2 callers: a frame of its own costs about 20 instructions in each call.
#[cfg_attr(not(debug_assertions), inline(always))]
fn do_call(cx: &mut Cx, fp: *mut u64, s: &CallSite, acc: u64) -> Res<u64> {
    #[cfg(feature = "spike-native")]
    if !s.construct
        && !s.spread
        && let Some(fi) = crate::native::native_callee(s.callee)
        && object::function_realm(s.callee) == cx.realm
    {
        return call_native(cx, fp, s, fi);
    }
    let rt = cx.rt();
    // The argument values stay rooted in the caller's registers while this copy exists. Up
    // to `call::INLINE_ARGS` of them need no heap allocation (`call::ArgBuf`).
    // SAFETY: the offsets come from register operands of verified code in the frame `fp`.
    let mut args: ArgBuf<u64> = s.args.iter().map(|&o| unsafe { *fp.offset(o) }).collect();
    // The spread operand (`CallWithSpread`, `ConstructWithSpread`) is an Array: BytecodeGen ran the
    // iterator protocol already (`arguments_into`; the result is a new Array, or the program's own
    // one, SPREAD-IN-PLACE in `iter.rs`), or built the list itself (a spread that is not last, a
    // default derived constructor's rest array). Its elements are the arguments as they are; an
    // `@@iterator` call here would be a second, observable iteration. Any other value goes through
    // IterableToList. `keep` (a stack slot the conservative scan sees) keeps that new array, and so
    // its values in `args`, alive until the call returns; for a construct see ARGS-ALIVE below.
    let mut keep = KeepAlive(UNDEFINED);
    if s.spread {
        let last = args.pop().unwrap_or(UNDEFINED);
        let list = if is_array(last) {
            // The array stays rooted in the caller's last argument register, and its elements in
            // it as long as no JS runs.
            last
        } else {
            // GC point, runs JS: the values in `args` stay rooted in caller registers (the
            // heap does not move cells).
            keep.0 = iterable_to_array(cx, last)?;
            keep.0
        };
        for i in 0..object::array_len(list) {
            args.push(object::array_get(list, i).unwrap_or(UNDEFINED));
        }
    }
    let mut callee = s.callee;
    if s.construct {
        if !object::is_constructor(callee) {
            return Err(crate::site_text::not_a_constructor(cx, callee));
        }
        // `new.target` is the accumulator if it is a constructor (BytecodeGen sets it), else
        // the callee. The callee frame keeps it in `slot::NEW_TARGET` (push_frame).
        let mut new_target = if object::is_constructor(acc) {
            acc
        } else {
            callee
        };
        // A FUNCTION pays one kind test; a bound function or a callable proxy goes out of line.
        if !object::is_function(callee) {
            match construct_other(cx, fp, s, callee, new_target, &mut args)? {
                Ok(u) => (callee, new_target) = u, // a bound function (§10.4.1.2)
                Err(r) => return Ok(r),            // a callable proxy (§10.5.13)
            }
        }
        let Ok(argc) = u32::try_from(args.len()) else {
            return stack_overflow(cx);
        };
        let mut fi = object::function_info(callee);
        if fi.host.is_some() {
            let r = call::call_host(
                cx,
                callee,
                fi,
                UNDEFINED,
                argc,
                |i| args[i as usize],
                new_target,
                fp,
                s.next_pc,
            )?;
            cx.out_fp = fp;
            cx.out_pc = s.next_pc;
            return Ok(r);
        }
        // ARGS-ALIVE: each way below reads `new_target.prototype` before a frame holds the
        // arguments. If that can run JS, the JS can empty the spread operand (it may be the
        // program's own Array), and the GC does not scan the heap part of `args`.
        if s.spread && keep.0 == UNDEFINED && !has_plain_prototype(new_target) {
            keep.0 = args_list(rt, &args);
        }
        if object::function_realm(callee) != cx.realm {
            // A constructor of another realm: [[Construct]] from Rust (one nested run).
            let r = call::construct_function_object(
                cx,
                callee,
                argc,
                |i| args[i as usize],
                new_target,
            )?;
            cx.out_fp = fp;
            cx.out_pc = s.next_pc;
            return Ok(r);
        }
        if !runs_bytecode(fi) {
            if fi.slot.kind_byte() == crate::dispatch::LAZY {
                // A1 EVAL-LAZY (`lazy_eval.rs`): a GC point as `count_call` below, before the
                // receiver exists, so the receiver is made for the compiled function.
                fi = crate::lazy_eval::resolve(cx, callee)?;
            }
            if fi.slot.is_debug_copy() {
                fi = crate::debug::twin(rt, fi);
            }
            if !runs_bytecode(fi) {
                return construct_native_cold(cx, fp, s, callee, new_target, &args); // D25; 7 words max (MC-w37-5)
            }
        }
        // GC point, before `this` exists: the callee and the arguments are in caller
        // registers (a bound callee's target and bound arguments are reachable from it),
        // new.target is a Rust local (as at the GC point below).
        feedback::count_call(rt, cx.feedback_threshold, fi);
        let this = if fi.is_derived() {
            HOLE
        } else {
            // GC point; `this` then lives in a Rust local until the stub frame holds it.
            call::construct_receiver(cx, callee, new_target)?
        };
        // The construct-site hook (M4-P0; filled by M4-P1 OBJ-ALLOC, `construct_ic.rs`): it
        // records the site's state (MCV-w36-1). GC point allowed: `this` is a Rust local, the
        // rest is in caller registers.
        construct_ic::miss(cx, fp, s, callee, new_target, this);
        // SAFETY: `fp` is the live top frame; `this` is valid Value bits.
        let stub = unsafe { call::push_construct_stub(cx, fp, this, callee, s.next_pc) };
        let Some(stub) = stub else {
            // The call takes its unit also when its frame does not fit (R3-2).
            cx.budget -= 1;
            return stack_overflow(cx);
        };
        // SAFETY: `stub` is the new top frame; the callee frame goes right above it.
        let nfp = unsafe {
            call::push_frame(
                frame_top(stub),
                cx.stack_limit,
                fi,
                callee,
                this,
                argc,
                |i| args[i as usize],
                stub,
                CONSTRUCT_RETURN_STUB.as_ptr(),
                object::function_context(callee),
                new_target,
            )
        };
        // One unit per call, also when the frame does not fit (R3-2): a caught RangeError
        // must not keep the budget from running out, or the poll never comes.
        cx.budget -= 1;
        let Some(nfp) = nfp else {
            return stack_overflow(cx);
        };
        cx.out_fp = nfp;
        cx.out_pc = call::start_pc(fi).unwrap_or(fi.code);
        return Ok(UNDEFINED);
    }
    if !is_callable(callee) {
        return Err(crate::site_text::not_a_function(cx, callee));
    }
    let mut this = s.this;
    if !object::is_function(callee) {
        match call_other(cx, fp, s, callee, this, &mut args)? {
            Ok(u) => (callee, this) = u, // a bound function (§10.4.1.1)
            Err(r) => return Ok(r),      // a callable proxy (§10.5.12)
        }
    }
    let Ok(argc) = u32::try_from(args.len()) else {
        return stack_overflow(cx);
    };
    let mut fi = object::function_info(callee);
    if fi.host.is_some() {
        let r = call::call_host(
            cx,
            callee,
            fi,
            this,
            argc,
            |i| args[i as usize],
            UNDEFINED,
            fp,
            s.next_pc,
        )?;
        cx.out_fp = fp;
        cx.out_pc = s.next_pc;
        return Ok(r);
    }
    if object::function_realm(callee) != cx.realm {
        // A function of another realm: a call from Rust in its realm (one nested run; its
        // class-constructor TypeError is that realm's, §10.2.1 step 2). The arguments stay
        // rooted in the caller's registers (and `args` for a spread or bound call, as below).
        // Spike B: a native-slotted or (b) callee is entered natively, in its realm.
        #[cfg(feature = "spike-native")]
        // SAFETY: `fp` is the live top frame (bytecode runs with no scratch area), and the
        // reader reads `args`, which the push copies before any GC point.
        if let Some(r) = unsafe {
            crate::native::call_in_its_realm(cx, fp, s.next_pc, callee, this, argc, |i| {
                args[i as usize]
            })
        } {
            let r = r?;
            cx.out_fp = fp;
            cx.out_pc = s.next_pc;
            return Ok(r);
        }
        let r =
            call::call_function_object(cx, callee, this, argc, |i| args[i as usize], UNDEFINED)?;
        cx.out_fp = fp;
        cx.out_pc = s.next_pc;
        return Ok(r);
    }
    if fi.is_class_constructor() {
        return Err(crate::site_text::class_needs_new(cx, &fi.name));
    }
    #[cfg(feature = "spike-native")]
    if crate::native::b_callee(callee).is_some() {
        return enter_b_cold(cx, fp, s.next_pc, fi, callee, this, argc, |i| {
            args[i as usize]
        });
    }
    if !runs_bytecode(fi) {
        if fi.slot.kind_byte() == crate::dispatch::LAZY {
            // A1 EVAL-LAZY (`lazy_eval.rs`): a GC point as `count_call` below.
            fi = crate::lazy_eval::resolve(cx, callee)?;
        }
        if fi.slot.is_debug_copy() {
            fi = crate::debug::twin(rt, fi);
        }
        if !runs_bytecode(fi) {
            return call_native_cold(cx, fp, s, callee, this, argc, &args); // MC-w30-2
        }
    }
    // GC point: the callee, the receiver and the arguments are in caller registers (for a
    // bound callee: its target, bound `this` and bound arguments are reachable from it).
    feedback::count_call(rt, cx.feedback_threshold, fi);
    // GC point (the wrap of a primitive receiver of a sloppy callee, H14-Q2): as above; the
    // wrapper stays in a Rust local until the frame push stores it.
    let this = match call::try_bind_this(fi, this, rt.global()) {
        Some(t) => t,
        None => call::wrap_this(cx, this)?,
    };
    // SAFETY: `frame_top(fp)` is the first free slot above the live top frame.
    let nfp = unsafe {
        call::push_frame(
            frame_top(fp),
            cx.stack_limit,
            fi,
            callee,
            this,
            argc,
            |i| args[i as usize],
            fp,
            s.next_pc,
            object::function_context(callee),
            UNDEFINED,
        )
    };
    // One unit per call, also when the frame does not fit (R3-2): `call_fast` gives its unit
    // back at that exit, and a caught RangeError must not keep the budget from running out.
    cx.budget -= 1;
    let Some(nfp) = nfp else {
        return stack_overflow(cx);
    };
    cx.out_fp = nfp;
    cx.out_pc = call::start_pc(fi).unwrap_or(fi.code);
    Ok(UNDEFINED)
}

/// Spike B (feature `spike-native`, M2-P3-D21-ENTRY): the decode-free native entry at the top
/// of `slow::call`, for the call that T0's `call_fast` sends cold because the callee's slot is
/// not Interp (interp/ops.rs). It takes an unprefixed `CallAnyReceiver`, `CallProperty`,
/// `CallProperty0`-`2`, `CallUndefinedReceiver` or `CallUndefinedReceiver0`-`2` whose callee
/// is native-slotted (`native::native_callee`). It reads the operands at their fixed
/// single-scale places (one byte each, checked at compile time below) and the arguments
/// straight from the caller's registers, with one argument reader per shape (`go`): no
/// `decode_call`, no `CallSite`, no `Vec`.
///
/// Everything else returns `None`, with no state changed, and takes `decode_call` and
/// `do_call` as before: a `Wide`/`ExtraWide` call (`pc` is at the prefix byte), `CallWithSpread`,
/// `Construct`, `ConstructWithSpread`, and any callee that is not native-slotted (T0, host,
/// bound, class constructor, generator, not callable).
///
/// What it keeps from `do_call` -> `call_native`, which a prefixed call still takes:
/// - receiver: the receiver register (`CallProperty*`; the first list register of
///   `CallAnyReceiver`/`CallProperty`, undefined when the count is 0), else undefined;
///   OrdinaryCallBindThis in `enter_native`;
/// - arguments: the same registers in the same order, read once by `push_frame` into the
///   callee frame. No GC point comes between the read and the frame push, the values stay in
///   the caller's registers too, and native code runs with its frame published, so the GC
///   scan sees them in both frames;
/// - state: `slow::call` already published `fp` and the call's offset (`enter`) and ran the
///   interrupt poll; `enter_native` takes one budget unit, also on a full VM stack (its
///   RangeError). No feedback count and no native stack check (`native.rs` module doc);
/// - result: the accumulator and the next pc (`out_fp`/`out_pc`), or `Err` and `slow::call`
///   unwinds from this call instruction.
///
/// # Safety
/// `pc` is the call instruction (or its prefix) of verified code in the live top frame `fp`,
/// and no scratch Values lie above that frame.
#[cfg(feature = "spike-native")]
#[inline(always)]
unsafe fn native_entry(cx: &mut Cx, fp: *mut u64, pc: *const u8) -> Option<Res<u64>> {
    use crate::interp::dsl::R;
    use ep9_bytecode::{Opcode as O, OperandScale};

    // The 9 opcodes are the bytes CallAnyReceiver ..= CallUndefinedReceiver2, in this order.
    // At single scale every operand of each is one byte, so operand `i` is at `pc + 1 + i`.
    const FIRST: u8 = O::CallAnyReceiver as u8;
    const LAST: u8 = O::CallUndefinedReceiver2 as u8;
    const _: () = {
        let ops = [
            O::CallAnyReceiver,
            O::CallProperty,
            O::CallProperty0,
            O::CallProperty1,
            O::CallProperty2,
            O::CallUndefinedReceiver,
            O::CallUndefinedReceiver0,
            O::CallUndefinedReceiver1,
            O::CallUndefinedReceiver2,
        ];
        assert!(LAST - FIRST + 1 == ops.len() as u8);
        let mut i = 0;
        while i < ops.len() {
            let info = ops[i].info();
            assert!(ops[i] as u8 == FIRST + i as u8);
            assert!(info.size(OperandScale::Single) == 1 + info.operands.len());
            i += 1;
        }
    };
    // The instruction length of `O::$o` at single scale.
    macro_rules! len {
        ($o:ident) => {
            const { O::$o.info().size(OperandScale::Single) }
        };
    }

    // SAFETY: caller contract: `pc` is a byte of verified code.
    let op = unsafe { *pc };
    if !(FIRST..=LAST).contains(&op) {
        return None;
    }
    // SAFETY: called only for operand `i` of one of the 9 call opcodes (checked above); the
    // verifier checked that the whole instruction lies in the code.
    let byte = |i: usize| unsafe { *pc.add(1 + i) };
    let reg = |i: usize| R::from_operand(i32::from(byte(i) as i8)).0;
    // SAFETY: called only for slots named by register operands of this verified instruction
    // (and each list with its count), which lie in the live frame `fp`.
    let rd = |s: isize| unsafe { *fp.offset(s) };
    // Register lists hold locals only, so the list operand is the slot offset itself.
    let first = isize::from(byte(1) as i8);
    // Operand 0 is the callee in all 9.
    let callee = rd(reg(0));
    let fi = crate::native::native_callee(callee)?;
    // A callee of another realm takes `do_call` (its realm switch).
    if object::function_realm(callee) != cx.realm {
        return None;
    }
    #[cfg(test)]
    crate::native::T0_ENTRY_HITS.with(|h| h.set(h.get() + 1));
    // `go` once per shape, each with its own argument reader: no slot list and no match per
    // argument.
    macro_rules! enter {
        ($this:expr, $len:expr, $argc:expr, $arg:expr) => {
            // SAFETY: caller contract; the reader reads registers of this verified
            // instruction, and `native_callee` checked the native slot.
            unsafe {
                go(
                    cx,
                    fp,
                    pc.wrapping_add($len),
                    callee,
                    fi,
                    $this,
                    $argc,
                    $arg,
                )
            }
        };
    }
    const CALL_ANY_RECEIVER: u8 = O::CallAnyReceiver as u8;
    const CALL_PROPERTY: u8 = O::CallProperty as u8;
    const CALL_PROPERTY0: u8 = O::CallProperty0 as u8;
    const CALL_PROPERTY1: u8 = O::CallProperty1 as u8;
    const CALL_PROPERTY2: u8 = O::CallProperty2 as u8;
    const CALL_UNDEFINED: u8 = O::CallUndefinedReceiver as u8;
    const CALL_UNDEFINED0: u8 = O::CallUndefinedReceiver0 as u8;
    const CALL_UNDEFINED1: u8 = O::CallUndefinedReceiver1 as u8;
    // Argument readers: `n` list registers from `from` up, or one or two registers.
    let list = |from: isize| move |i: u32| rd(from + i as isize);
    let one = |a: isize| move |_: u32| rd(a);
    let two = |a: isize, b: isize| move |i: u32| rd(if i == 0 { a } else { b });
    let none = |_: u32| UNDEFINED;
    Some(match op {
        // The list holds the receiver, then the arguments; count 0: no receiver.
        CALL_ANY_RECEIVER | CALL_PROPERTY => match u32::from(byte(2)) {
            0 => enter!(UNDEFINED, len!(CallProperty), 0, none),
            n => enter!(rd(first), len!(CallProperty), n - 1, list(first + 1)),
        },
        CALL_PROPERTY0 => enter!(rd(reg(1)), len!(CallProperty0), 0, none),
        CALL_PROPERTY1 => enter!(rd(reg(1)), len!(CallProperty1), 1, one(reg(2))),
        CALL_PROPERTY2 => enter!(rd(reg(1)), len!(CallProperty2), 2, two(reg(2), reg(3))),
        CALL_UNDEFINED => {
            let n = u32::from(byte(2));
            enter!(UNDEFINED, len!(CallUndefinedReceiver), n, list(first))
        }
        CALL_UNDEFINED0 => enter!(UNDEFINED, len!(CallUndefinedReceiver0), 0, none),
        CALL_UNDEFINED1 => enter!(UNDEFINED, len!(CallUndefinedReceiver1), 1, one(reg(1))),
        // CallUndefinedReceiver2 (the range check above).
        _ => enter!(
            UNDEFINED,
            len!(CallUndefinedReceiver2),
            2,
            two(reg(1), reg(2))
        ),
    })
}

/// The tail of [`native_entry`] for one call shape: enters native code with return pc `next`
/// and the receiver and arguments that `arg` reads, then sets the next pc. `enter_native` is
/// `#[inline(always)]`, so each shape's reader inlines into the frame push (cachegrind on
/// linux a64, config A of the D21 bench: 262.9 Ir per call with `enter_native` outlined,
/// 237.7 inlined).
///
/// # Safety
/// `fp` is the live top frame with no scratch Values above it, `arg(i)` returns valid Value
/// bits for `i < argc`, and `fi` is the FunctionInfo of the native-slotted `callee`
/// (`native::native_callee`).
#[cfg(feature = "spike-native")]
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn go(
    cx: &mut Cx,
    fp: *mut u64,
    next: *const u8,
    callee: u64,
    fi: &FunctionInfo,
    this: u64,
    argc: u32,
    arg: impl Fn(u32) -> u64,
) -> Res<u64> {
    // SAFETY: `frame_top(fp)` is the first free slot above the live top frame (no scratch
    // area), and the rest is the caller contract (the `enter_native` contract).
    let r = unsafe {
        crate::native::enter_native(cx, frame_top(fp), fp, next, callee, fi, this, argc, arg)
    };
    // After the call: a nested dispatch under native code (`call_any`) sets them too.
    cx.out_fp = fp;
    cx.out_pc = next;
    r
}

/// Spike B (feature `spike-native`): a call (no construct, no spread) of a FUNCTION whose slot
/// holds native code (`native::native_callee`), on the decode path: since M2-P3-D21-ENTRY
/// only a `Wide`/`ExtraWide` call gets here (`native_entry` takes the others first). The
/// callee frame goes right above the caller's registers with the return pc of the next
/// instruction, as on the T0 path, and the arguments are read straight from the caller's
/// registers (no `Vec`). Native code runs to its return; then the dispatch continues at the
/// next instruction with its result, or `slow::call` unwinds from this call instruction. No
/// feedback count and no native stack check here (`native.rs` module doc).
#[cfg(feature = "spike-native")]
fn call_native(cx: &mut Cx, fp: *mut u64, s: &CallSite, fi: &FunctionInfo) -> Res<u64> {
    let Ok(argc) = u32::try_from(s.args.len()) else {
        return stack_overflow(cx);
    };
    // SAFETY: `frame_top(fp)` is the first free slot above the live top frame (bytecode runs
    // with no scratch area, call.rs), the offsets in `s.args` come from register operands of
    // verified code in the frame `fp`, and `native_callee` checked the native slot.
    let r = unsafe {
        crate::native::enter_native(
            cx,
            frame_top(fp),
            fp,
            s.next_pc,
            s.callee,
            fi,
            s.this,
            argc,
            |i| *fp.offset(s.args[i as usize]),
        )
    };
    // After the call: a nested dispatch under native code (`call_any`) sets them too.
    cx.out_fp = fp;
    cx.out_pc = s.next_pc;
    r
}

/// Spike B placement (b) (feature `spike-native`, P4-PLACEMENT-B task 4): the cold arm of a
/// call of a (b) callee (`native::b_callee`), the call that T0's `call_fast` did not take: the
/// budget poll, a prefixed (`Wide`/`ExtraWide`) call, a spread call, a bound callee, a full VM
/// stack, a primitive receiver of a sloppy callee (wrapped here, H14-Q2). It pushes the
/// canonical frame (return pc = the caller's next instruction), takes one budget unit and
/// sets `cx.out_fp`/`cx.out_pc` so that the dispatch continues at the `OP_ENTER_B` stub byte:
/// the (b) code under a threaded expansion, the bytecode under the match loop (D4). No Rust
/// recursion, no native call, no feedback count (the (b) code records none). A full VM stack
/// is the VM stack's RangeError, unwound from the call instruction.
/// `[[Construct]]` of a (b) function does not get here: it throws "not implemented", as for
/// placement (a).
#[cfg(feature = "spike-native")]
#[allow(clippy::too_many_arguments)]
fn enter_b_cold(
    cx: &mut Cx,
    fp: *mut u64,
    next_pc: *const u8,
    fi: &FunctionInfo,
    callee: u64,
    this: u64,
    argc: u32,
    arg: impl Fn(u32) -> u64,
) -> Res<u64> {
    #[cfg(test)]
    crate::native::B_COLD_ENTRIES.with(|h| h.set(h.get() + 1));
    // GC point (the wrap of a primitive receiver of a sloppy callee, H14-Q2): the callee and
    // the arguments are in caller registers; the wrapper stays in a Rust local until the
    // frame push stores it.
    let this = match call::try_bind_this(fi, this, cx.rt().global()) {
        Some(t) => t,
        None => call::wrap_this(cx, this)?,
    };
    // SAFETY: `frame_top(fp)` is the first free slot above the live top frame (bytecode runs
    // with no scratch area), and `arg` reads Values the caller keeps rooted.
    let nfp = unsafe {
        call::push_frame(
            frame_top(fp),
            cx.stack_limit,
            fi,
            callee,
            this,
            argc,
            arg,
            fp,
            next_pc,
            object::function_context(callee),
            UNDEFINED,
        )
    };
    // One unit, also when the frame does not fit (R3-2), as in `do_call`.
    cx.budget -= 1;
    let Some(nfp) = nfp else {
        return stack_overflow(cx);
    };
    cx.out_fp = nfp;
    cx.out_pc = crate::native::ENTER_B_STUB.as_ptr();
    Ok(UNDEFINED)
}

/// Walks the chain of the bound callee `f` (`bound::unwrap`; `new_target` undefined for a
/// call) and puts the chain's bound arguments in front of `args`. RangeError if the count
/// does not fit; polls for interrupts. Not a GC point unless it throws; `f` must stay rooted
/// (it is in the caller's callee register) while `args` holds the bound arguments.
fn prepend_bound_args(
    cx: &mut Cx,
    f: u64,
    new_target: u64,
    args: &mut ArgBuf<u64>,
) -> Res<bound::Unwrapped> {
    let u = bound::unwrap(cx, f, new_target)?;
    let n = u.bound as usize;
    if n > 0 {
        args.prepend(n, UNDEFINED);
        bound::copy_chain_args(f, &mut args[..n]);
    }
    Ok(u)
}

/// The `Call*` callee that is not a FUNCTION (M5-P3 PROXY2), out of line so that a FUNCTION
/// callee pays one kind test. A bound function unwraps to its innermost target, with its
/// bound arguments put in front of `args` (§10.4.1.1: Call(target, boundThis, boundArgs ++
/// args)); `Ok` gives that target and its `this` when the target is a FUNCTION. A callable
/// proxy, or one at the end of the bound chain, is called here (§10.5.12): its `[[Call]]`
/// from Rust (`call::call_with`, nested, as for a host callee), then the dispatch goes on at
/// the next instruction, and `Err` gives the result. `args` stay rooted in the caller's
/// registers (and in the bound callee there).
#[inline(never)]
fn call_other(
    cx: &mut Cx,
    fp: *mut u64,
    s: &CallSite,
    callee: u64,
    this: u64,
    args: &mut ArgBuf<u64>,
) -> Res<Result<(u64, u64), u64>> {
    let (mut callee, mut this) = (callee, this);
    if is_bound(callee) {
        let u = prepend_bound_args(cx, callee, UNDEFINED, args)?;
        (callee, this) = (u.target, u.this);
    }
    if object::is_function(callee) {
        return Ok(Ok((callee, this)));
    }
    let Ok(argc) = u32::try_from(args.len()) else {
        return stack_overflow(cx);
    };
    let r = call::call_with(cx, callee, this, argc, |i| args[i as usize], UNDEFINED)?;
    (cx.out_fp, cx.out_pc) = (fp, s.next_pc);
    Ok(Err(r))
}

/// The `Construct*` callee that is not a FUNCTION, as [`call_other`]: a bound function
/// unwraps (§10.4.1.2: Construct(target, boundArgs ++ args, newTarget == F ? target :
/// newTarget)), and `Ok` gives the target and the new.target; a callable proxy is
/// constructed here (§10.5.13, `call::construct_with`), and `Err` gives the result.
#[inline(never)]
fn construct_other(
    cx: &mut Cx,
    fp: *mut u64,
    s: &CallSite,
    callee: u64,
    new_target: u64,
    args: &mut ArgBuf<u64>,
) -> Res<Result<(u64, u64), u64>> {
    let (mut callee, mut new_target) = (callee, new_target);
    if is_bound(callee) {
        let u = prepend_bound_args(cx, callee, new_target, args)?;
        (callee, new_target) = (u.target, u.new_target);
    }
    if object::is_function(callee) {
        return Ok(Ok((callee, new_target)));
    }
    let Ok(argc) = u32::try_from(args.len()) else {
        return stack_overflow(cx);
    };
    let r = call::construct_with(cx, callee, argc, |i| args[i as usize], new_target)?;
    (cx.out_fp, cx.out_pc) = (fp, s.next_pc);
    Ok(Err(r))
}

#[inline]
fn runs_bytecode(fi: &FunctionInfo) -> bool {
    fi.is_bytecode() && call::start_pc(fi).is_some() // T0 pushes it (form T code: plan D-8)
}

// ---- host callees: the decode-free entry and the forwarded calls (M7-P0 CALLHOST) ----------
//
// ```text
// slow::call ──> host_entry: unprefixed CallAnyReceiver, CallProperty, CallProperty0-2,
//   CallUndefinedReceiver, CallUndefinedReceiver0-2 of a host callee; operands read at their
//   fixed places, no decode_call, no Vec (as native_entry, M2-P3-D21-ENTRY)
//     ──> forward: the callee is the realm's %Function.prototype.apply% or
//         %Function.prototype.call%, its `this` a bytecode function of this realm, and the
//         list (apply) undefined, null, an unmodified arguments object or a packed Array:
//         push the bytecode frame from the source, in this dispatch run (H20-Q3 rest)
//     ──> anything else: call::call_host_from_bytecode (the call_host form for a bytecode
//         caller), with what do_call gives call::call_host
//   ──> host_construct: unprefixed Construct of a host constructor (M8-P2 TS-HOSTCALL),
//       the same fixed places ──> call::call_host_from_bytecode with new.target
//   ──> anything else: decode_call ──> do_call (a prefixed, spread or bound call of apply or
//       call runs the builtin)
// ```
//
// All three are human fast paths (FASTDIFF): `Cx::set_human_fast_paths(false)` turns them off,
// and every call then takes `decode_call`, `do_call` and the host function.
//
// M7-P4 LEVER-3: the T0 call fast path takes most forwarded calls before they come here
// (`call::forward_frame`: the same tests, with no call, no GC point and no throw; on x86-64
// from the cold call body, `interp::ops::forward_or_call`, M8-P0); `forward` takes the rest: a mapped arguments object, an Array with a hole or a double list, the call
// that makes the callee's feedback vector, a call whose sampled call record is due (on aarch64;
// x86-64 forwards it after the record) (`profile::record_call`), a budget at 0 (after the poll), a full VM stack (the RangeError),
// and every call while some isolate has its human fast paths off.

/// The 9 opcodes of the decode-free entries: the bytes CallAnyReceiver ..=
/// CallUndefinedReceiver2, in this order. At single scale every operand of each is one byte,
/// so operand `i` is at `pc + 1 + i` (checked at compile time below).
const FIXED_FIRST: u8 = ep9_bytecode::Opcode::CallAnyReceiver as u8;
const FIXED_LAST: u8 = ep9_bytecode::Opcode::CallUndefinedReceiver2 as u8;
/// `Construct`, the one construct opcode of [`host_entry`]: at single scale each of its 4
/// operands is one byte too (callee, list, count, feedback slot; checked below).
const CONSTRUCT: u8 = ep9_bytecode::Opcode::Construct as u8;
/// `CallWithSpread` ([`spread_entry`]): 4 operands of one byte too (callee, list, count,
/// feedback slot; checked below).
const CALL_WITH_SPREAD: u8 = ep9_bytecode::Opcode::CallWithSpread as u8;
const _: () = {
    use ep9_bytecode::{Opcode as O, OperandScale};
    let ops = [
        O::CallAnyReceiver,
        O::CallProperty,
        O::CallProperty0,
        O::CallProperty1,
        O::CallProperty2,
        O::CallUndefinedReceiver,
        O::CallUndefinedReceiver0,
        O::CallUndefinedReceiver1,
        O::CallUndefinedReceiver2,
    ];
    assert!(FIXED_LAST - FIXED_FIRST + 1 == ops.len() as u8);
    let mut i = 0;
    while i < ops.len() {
        let info = ops[i].info();
        assert!(ops[i] as u8 == FIXED_FIRST + i as u8);
        assert!(info.size(OperandScale::Single) == 1 + info.operands.len());
        i += 1;
    }
    // CallAnyReceiver and CallProperty have the same operands, so the same length.
    assert!(
        O::CallAnyReceiver.info().size(OperandScale::Single)
            == O::CallProperty.info().size(OperandScale::Single)
    );
    let construct = O::Construct.info();
    assert!(construct.operands.len() == 4);
    assert!(construct.size(OperandScale::Single) == 1 + construct.operands.len());
    let spread = O::CallWithSpread.info();
    assert!(spread.operands.len() == 4);
    assert!(spread.size(OperandScale::Single) == 1 + spread.operands.len());
    // Outside the 9, so the range test of `host_entry` keeps them apart.
    assert!(CONSTRUCT < FIXED_FIRST || CONSTRUCT > FIXED_LAST);
    assert!(CALL_WITH_SPREAD < FIXED_FIRST || CALL_WITH_SPREAD > FIXED_LAST);
};

/// A call of one of the 9 fixed-operand opcodes, read at the fixed places: the receiver, the
/// argument count and where the arguments are. `Copy` and read by value (M8-P2 TS-HOSTCALL),
/// so its fields stay in registers, not in a stack copy that each argument read loads.
#[derive(Clone, Copy)]
struct Fixed {
    this: u64,
    argc: u32,
    /// Argument `i` is in slot `list + i` (a register list); `None`: in slot `a` (`i` 0) or
    /// `b` (`i` 1).
    list: Option<isize>,
    a: isize,
    b: isize,
    /// The next instruction.
    next: *const u8,
}

impl Fixed {
    /// Argument `i` (`i < argc`), read from the frame `fp`.
    ///
    /// # Safety
    /// `fp` is the live frame of the instruction this was read from.
    #[inline(always)]
    unsafe fn arg(self, fp: *mut u64, i: u32) -> u64 {
        let s = match self.list {
            Some(first) => first + i as isize,
            None if i == 0 => self.a,
            None => self.b,
        };
        // SAFETY: a slot named by a register operand (or the list with its count) of the
        // verified instruction, in the live frame `fp` (caller contract).
        unsafe { *fp.offset(s) }
    }
}

/// The decode-free entry of a host callee (M7-P0 CALLHOST; the spike-native `native_entry`
/// form for builtins): an unprefixed `CallAnyReceiver`, `CallProperty`, `CallProperty0`-`2`,
/// `CallUndefinedReceiver` or `CallUndefinedReceiver0`-`2` whose callee is a host FUNCTION,
/// and (M8-P2 TS-HOSTCALL, [`host_construct`]) an unprefixed `Construct` of a host
/// constructor, with `acc` its new.target operand.
/// It reads the operands at their fixed single-scale places and the arguments straight from
/// the caller's registers: no `decode_call`, no `CallSite`, no `ArgBuf`, for any argument
/// count. Then [`forward`] or `call::call_host_from_bytecode` (the `call_host` form for a
/// bytecode caller), with the receiver, arguments, return pc and result that `do_call` gives
/// them, and the realm switch of `call_host`.
///
/// `CallWithSpread` goes to [`spread_entry`], for a bytecode callee too.
///
/// The other callees of the 9 call opcodes, a FUNCTION that T0 can start and a bound function of a
/// FUNCTION, take [`fixed_other`].
///
/// Everything else returns `None` with no state changed, and takes `decode_call` and
/// `do_call`: a `Wide`/`ExtraWide` call (`pc` is at the prefix byte), `ConstructWithSpread`,
/// any other callee (a proxy, not callable), a `Construct` of a host function that is not a
/// constructor (`do_call` throws its TypeError), and every call while the human fast paths are off.
///
/// # Safety
/// `pc` is the call instruction (or its prefix) of verified code in the live top frame `fp`,
/// and no scratch Values lie above that frame.
#[inline(always)]
unsafe fn host_entry(cx: &mut Cx, fp: *mut u64, pc: *const u8, acc: u64) -> Option<Res<u64>> {
    use crate::interp::dsl::R;
    use ep9_bytecode::{Opcode as O, OperandScale};

    // SAFETY: caller contract: `pc` is a byte of verified code.
    let op = unsafe { *pc };
    if !(FIXED_FIRST..=FIXED_LAST).contains(&op) {
        // Off the path of the 9: the `Construct` arm reads its own operands.
        return match op {
            // SAFETY: caller contract, and `pc` is a `Construct`.
            CONSTRUCT => unsafe {
                let callee = *fp.offset(R::from_operand(i32::from(*pc.add(1) as i8)).0);
                if !object::is_function(callee) {
                    return None;
                }
                host_construct(cx, fp, pc, acc, callee)
            },
            // SAFETY: caller contract, and `pc` is a `CallWithSpread`.
            CALL_WITH_SPREAD => unsafe { spread_entry(cx, fp, pc) },
            _ => None,
        };
    }
    // SAFETY: operand `i` of one of the 9 call opcodes (checked above); the verifier checked
    // that the whole instruction lies in the code.
    let byte = |i: usize| unsafe { *pc.add(1 + i) };
    let reg = |i: usize| R::from_operand(i32::from(byte(i) as i8)).0;
    // SAFETY: slots named by register operands of this verified instruction (and each list
    // with its count), which lie in the live frame `fp`.
    let rd = |s: isize| unsafe { *fp.offset(s) };
    // Operand 0 is the callee in all 9.
    let callee = rd(reg(0));
    // What [`fixed_other`] would refuse goes back before any operand is read: form N code, a stub of a
    // lazy unit, a bound function of no FUNCTION.
    let host = if object::is_function(callee) {
        let fi = object::function_info(callee);
        match fi.host {
            Some(h) => Some((fi, h)),
            None if call::start_pc(fi).is_some() => None,
            None => return None,
        }
    } else if bound_function(callee) {
        None
    } else {
        return None;
    };
    if !call::human_fast_paths(cx.rt()) {
        return None;
    }
    let len = |o: O| pc.wrapping_add(o.info().size(OperandScale::Single));
    // Register lists hold locals only, so the list operand is the slot offset itself.
    let first = isize::from(byte(1) as i8);
    let mut f = Fixed {
        this: UNDEFINED,
        argc: 0,
        list: None,
        a: 0,
        b: 0,
        next: len(O::CallProperty),
    };
    const CALL_ANY_RECEIVER: u8 = O::CallAnyReceiver as u8;
    const CALL_PROPERTY: u8 = O::CallProperty as u8;
    const CALL_PROPERTY0: u8 = O::CallProperty0 as u8;
    const CALL_PROPERTY1: u8 = O::CallProperty1 as u8;
    const CALL_PROPERTY2: u8 = O::CallProperty2 as u8;
    const CALL_UNDEFINED: u8 = O::CallUndefinedReceiver as u8;
    const CALL_UNDEFINED0: u8 = O::CallUndefinedReceiver0 as u8;
    const CALL_UNDEFINED1: u8 = O::CallUndefinedReceiver1 as u8;
    match op {
        // The list holds the receiver, then the arguments; count 0: no receiver.
        CALL_ANY_RECEIVER | CALL_PROPERTY => {
            let n = u32::from(byte(2));
            if n > 0 {
                (f.this, f.argc, f.list) = (rd(first), n - 1, Some(first + 1));
            }
        }
        CALL_PROPERTY0 => (f.this, f.next) = (rd(reg(1)), len(O::CallProperty0)),
        CALL_PROPERTY1 => {
            (f.this, f.argc, f.next) = (rd(reg(1)), 1, len(O::CallProperty1));
            f.a = reg(2);
        }
        CALL_PROPERTY2 => {
            (f.this, f.argc, f.next) = (rd(reg(1)), 2, len(O::CallProperty2));
            (f.a, f.b) = (reg(2), reg(3));
        }
        CALL_UNDEFINED => {
            (f.argc, f.list) = (u32::from(byte(2)), Some(first));
            f.next = len(O::CallUndefinedReceiver);
        }
        CALL_UNDEFINED0 => f.next = len(O::CallUndefinedReceiver0),
        CALL_UNDEFINED1 => {
            (f.argc, f.next) = (1, len(O::CallUndefinedReceiver1));
            f.a = reg(1);
        }
        // CallUndefinedReceiver2 (the range check above).
        _ => {
            (f.argc, f.next) = (2, len(O::CallUndefinedReceiver2));
            (f.a, f.b) = (reg(1), reg(2));
        }
    }
    let Some((fi, h)) = host else {
        // SAFETY: `f` was read from this verified instruction of the live frame `fp`.
        return unsafe { fixed_other(cx, fp, f, callee) };
    };
    // SAFETY: as above.
    let arg = move |i: u32| unsafe { f.arg(fp, i) };
    // (more than two arguments, which are a list in the frame, for a form that takes one)
    if fi.leaf_key == leaf::LIST
        && let Some(first) = f.list
    {
        // SAFETY: `call` published the live frame `fp`; the list and its count are operands of this
        // verified instruction.
        let v = unsafe {
            let args = (fp.offset(first).cast_const(), f.argc);
            list_answer(cx, (fp, f.next), callee, fi, f.this, args)
        };
        if let Some(v) = v {
            return Some(Ok(v));
        }
    }
    // (Math.max and its like, whose form takes 2 arguments)
    if let Some(first) = f.list
        && leaf::many::knows(fi)
        // SAFETY: as above.
        && let Some(v) = unsafe {
            let args = (fp.offset(first).cast_const(), f.argc);
            leaf::many::of_list(cx, (fp, f.next), fi, args)
        }
    {
        return Some(Ok(v));
    }
    #[cfg(test)]
    call::HOST_ENTRY_HITS.with(|h| h.set(h.get() + 1));
    call::fast_hit!(0);
    if fi.leaf_key == leaf::CONSTRUCT
        && f.argc >= 2
        && reflects(cx, callee, arg(0))
        && let Some(r) = reflect_construct(cx, fp, f.next, f.argc, arg)
    {
        return Some(r);
    }
    if let Some(r) = forward(cx, fp, f.next, callee, f.this, f.argc, arg) {
        return Some(r);
    }
    let r = call::call_host_from_bytecode(
        cx, callee, fi, h, f.this, f.argc, arg, UNDEFINED, fp, f.next,
    );
    if r.is_ok() {
        cx.out_fp = fp;
        cx.out_pc = f.next;
    }
    Some(r)
}

/// [`host_entry`] for a callee that is no host function: a bound function ([`call_bound`]) or a FUNCTION
/// with bytecode, whose frame is the one of `do_call` with nothing decoded twice. A function of its own, so
/// a host call has no register less for it. GC point.
///
/// # Safety
/// `f` was read from the call instruction of the live top frame `fp`, whose callee is `callee`.
#[inline(never)]
unsafe fn fixed_other(cx: &mut Cx, fp: *mut u64, f: Fixed, callee: u64) -> Option<Res<u64>> {
    // SAFETY: caller contract.
    let arg = |i: u32| unsafe { f.arg(fp, i) };
    if is_bound(callee) {
        return call_bound(cx, fp, f.next, callee, f.argc, arg);
    }
    let fi = call::forward_target(cx, callee)?;
    let this = match bind_or_wrap(cx, fi, f.this) {
        Ok(this) => this,
        Err(e) => return Some(Err(e)),
    };
    Some(push_forwarded(
        cx, fp, f.next, callee, fi, this, f.argc, arg,
    ))
}

/// A bound function of a FUNCTION, the callee of [`call_bound`]. A chain of bound functions, a bound proxy and
/// every other callee are none.
#[inline(always)]
fn bound_function(f: u64) -> bool {
    is_bound(f) && object::is_function(bound::target(f))
}

/// The `this` of a call of `fi` with the receiver `this` (§10.2.1.2), as `do_call` binds it: a primitive
/// receiver of a sloppy callee gets its wrapper object here, so such a call is not given up and made
/// again. GC point: the callee and the arguments are in registers of the published caller, and the
/// wrapper is in a Rust local until the frame push stores it.
#[inline(always)]
fn bind_or_wrap(cx: &mut Cx, fi: &FunctionInfo, this: u64) -> Res<u64> {
    match call::try_bind_this(fi, this, cx.rt().global()) {
        Some(this) => Ok(this),
        None => call::wrap_this(cx, this),
    }
}

/// The forwarded call (M7-P0 CALLHOST; H20-Q3 rest, MC-P1-APPLY): a call of the current
/// realm's `%Function.prototype.apply%` or `%Function.prototype.call%` (`callee`; each builtin
/// records itself there when it first runs, `Cx::forward_apply`, `Cx::forward_call`) whose
/// `this` is a bytecode function of this realm pushes that function's frame right here, as
/// `do_call` pushes a bytecode callee: return pc `next`, the dispatch goes on at its first
/// instruction in this run, and the host function never runs. No host frame, no list, no
/// nested dispatch run. The steps it skips have no observable effect in the cases it takes:
///
/// | Builtin step (§20.2.3.1, §20.2.3.3) | Here |
/// |---|---|
/// | IsCallable(func) | `func` is a bytecode FUNCTION, not a class constructor (`call::forward_target`) |
/// | `apply`: argArray undefined or null: Call(func, thisArg) | 0 arguments |
/// | `apply`: CreateListFromArrayLike(argArray) | an arguments object with its realm's initial shape (`arguments::unmodified_length`: `length` is its own int32 data property in field 0) and an element at each index below it, or an Array with an element at each index below its `length` (`call::forward_list`): each Get reads an own data property, so no getter, proxy trap or conversion runs; a mapped index reads its parameter |
/// | `call`: the arguments after thisArg | the call's own registers |
/// | Call(func, thisArg, args), OrdinaryCallBindThis | `call::try_bind_this`; a sloppy callee with a primitive thisArg takes the builtin (its wrap) |
///
/// Any other case returns `None` with no state changed, and the caller calls the host
/// function, which takes its spec steps (CreateListFromArrayLike in its order). As V8's
/// `CallOrConstructWithArrayLike` reads an unmodified arguments object in place
/// (`builtins-call-gen.cc:235-241`) and QuickJS's `build_arg_list` a fast array
/// (`quickjs.c:42338`), the arguments go straight from the source into the callee frame.
///
/// What it keeps from the builtin path: the feedback count of the callee (a GC point: `func`,
/// thisArg and the list stay rooted in the caller's registers; the heap does not move cells,
/// so the checks above still hold), one budget unit, also when the frame does not fit (R3-2),
/// and the RangeError of a full VM stack. A deep recursion through `apply` or `call` fills the
/// VM stack instead of the native one; both throw the same RangeError. The error stack is the
/// same: host frames are not in it (`error::capture`).
#[inline(always)]
fn forward(
    cx: &mut Cx,
    fp: *mut u64,
    next: *const u8,
    callee: u64,
    this: u64,
    argc: u32,
    arg: impl Fn(u32) -> u64,
) -> Option<Res<u64>> {
    use crate::builtins::{IntrinsicId, intrinsic};
    // `this` is the function to forward to: a host call whose receiver is not a FUNCTION
    // (`s.charCodeAt(i)`) is refused with one kind test, before the two intrinsic loads
    // (M8-P2 TS-HOSTCALL; `call::forward_target` refuses it too).
    if !object::is_function(this) {
        return None;
    }
    let rt = cx.rt();
    let apply = callee == intrinsic(rt, IntrinsicId::FunctionPrototypeApply);
    if !apply && callee != intrinsic(rt, IntrinsicId::FunctionPrototypeCall) {
        return None;
    }
    if !call::human_fast_paths(rt) {
        return None;
    }
    let func = this;
    let this_arg = if argc > 0 { arg(0) } else { UNDEFINED };
    // A host target (HOST-FORWARD, `call_forwarder`): it runs with the shifted arguments.
    let fi = object::function_info(func);
    if let Some(h) = fi.host {
        let list = if apply {
            Some(call::forward_list(
                cx,
                if argc > 1 { arg(1) } else { UNDEFINED },
            )?)
        } else {
            None
        };
        let n = match list {
            Some(ForwardList::Arguments(_, n) | ForwardList::Array(n)) => n,
            None => argc.saturating_sub(1),
        };
        let at = |i: u32| match &list {
            Some(ForwardList::Arguments(src, _)) => src.get(i),
            Some(ForwardList::Array(_)) => object::array_get(arg(1), i).unwrap_or(UNDEFINED),
            None => arg(i + 1),
        };
        call::fast_hit!(if apply { 1 } else { 2 });
        let r =
            call::call_host_from_bytecode(cx, func, fi, h, this_arg, n, at, UNDEFINED, fp, next);
        if r.is_ok() {
            cx.out_fp = fp;
            cx.out_pc = next;
        }
        return Some(r);
    }
    let fi = call::forward_target(cx, func)?;
    let this_arg = call::try_bind_this(fi, this_arg, rt.global())?;
    // T1: the last unit samples `func` (`slow::call` sampled `apply` or `call`, a host function), with the
    // reason that the polls of its own calls give (`tier::caller_reason`). With 2 reasons its samples
    // from T1 code would never be 2 direct calls in a row (`ep9_tier`, `choose.rs`).
    if cx.budget == 1 {
        crate::tier::sample_with_vector(rt, fi, crate::tier::callee_reason(fp, fi));
    }
    let r = if apply {
        let list = if argc > 1 { arg(1) } else { UNDEFINED };
        match call::forward_list(cx, list)? {
            ForwardList::Arguments(src, n) => {
                push_forwarded(cx, fp, next, func, fi, this_arg, n, |i| src.get(i))
            }
            ForwardList::Array(n) => push_forwarded(cx, fp, next, func, fi, this_arg, n, |i| {
                object::array_get(list, i).unwrap_or(UNDEFINED)
            }),
        }
    } else {
        push_forwarded(
            cx,
            fp,
            next,
            func,
            fi,
            this_arg,
            argc.saturating_sub(1),
            |i| arg(i + 1),
        )
    };
    #[cfg(test)]
    call::FORWARDED_CALLS.with(|h| h.set(h.get() + 1));
    call::fast_hit!(if apply { 1 } else { 2 });
    Some(r)
}

/// The frame push of [`forward`]: Call(`func`, `this`, the `n` arguments that `arg` reads)
/// as `do_call` makes it for a bytecode callee. GC point (the feedback count) before the push;
/// `arg` reads after it.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn push_forwarded(
    cx: &mut Cx,
    fp: *mut u64,
    next: *const u8,
    func: u64,
    fi: &FunctionInfo,
    this: u64,
    n: u32,
    arg: impl Fn(u32) -> u64,
) -> Res<u64> {
    // GC point: `func`, thisArg and the list are in caller registers; `this` is one of them
    // or the global object.
    feedback::count_call(cx.rt(), cx.feedback_threshold, fi);
    // SAFETY: `frame_top(fp)` is the first free slot above the live top frame (bytecode runs
    // with no scratch area), and `arg` reads Values the caller keeps rooted.
    let nfp = unsafe {
        call::push_frame(
            frame_top(fp),
            cx.stack_limit,
            fi,
            func,
            this,
            n,
            arg,
            fp,
            next,
            object::function_context(func),
            UNDEFINED,
        )
    };
    // One unit per call, also when the frame does not fit (R3-2), as in `do_call`.
    cx.budget -= 1;
    let Some(nfp) = nfp else {
        return stack_overflow(cx);
    };
    cx.out_fp = nfp;
    cx.out_pc = call::start_pc(fi).unwrap_or(fi.code);
    Ok(UNDEFINED)
}

/// The call of the bound function `callee` (§10.4.1.1) with the `argc` arguments that `arg` reads, in
/// one step: the bound function has a FUNCTION as its target, and its frame gets the bound `this`,
/// the bound arguments and those of the call. No `decode_call`, no `ArgBuf`, no walk of a chain.
///
/// | Step of `do_call` | Here |
/// |---|---|
/// | `bound::unwrap`: 1 budget unit for the one level, and a poll at 0 | the unit; a budget where it or the call would poll or take the last unit goes back |
/// | `ArgBuf::prepend`, `bound::copy_chain_args` | the frame push reads each bound argument from the list |
/// | a host target: `call::call_host` | [`forward`] for `apply` and `call`, else `call::call_host_from_bytecode` |
/// | a bytecode target: the count, the frame, its unit | [`push_forwarded`] |
/// | the wrapper of a primitive bound `this` of a sloppy target | [`bind_or_wrap`] |
///
/// `callee` is a [`bound_function`]. `None` with no state changed: a target that is a class
/// constructor (its TypeError), of another realm or with no T0 start.
///
/// GC: the bound function is in the callee register, and it holds its target, its `this` and its
/// arguments. No JS runs before the frame push has read them, and they never change.
#[inline(never)]
fn call_bound(
    cx: &mut Cx,
    fp: *mut u64,
    next: *const u8,
    callee: u64,
    argc: u32,
    arg: impl Fn(u32) -> u64,
) -> Option<Res<u64>> {
    let func = bound::target(callee);
    debug_assert!(object::is_function(func));
    if cx.budget <= 2 {
        return None;
    }
    let this = bound::bound_this(callee);
    let n = bound::bound_len(callee);
    let argc = argc.checked_add(n)?;
    let arg = |i: u32| {
        if i < n {
            bound::bound_arg(callee, i)
        } else {
            arg(i - n)
        }
    };
    let fi = object::function_info(func);
    if let Some(h) = fi.host {
        call::fast_hit!(40);
        cx.budget -= 1;
        if object::is_function(this)
            && fi.leaf.is_none()
            && let Some(r) = forward(cx, fp, next, func, this, argc, arg)
        {
            return Some(r);
        }
        if let Some(v) = bound_answer(cx, (fp, next), func, fi, this, argc, &arg) {
            return Some(Ok(v));
        }
        let r =
            call::call_host_from_bytecode(cx, func, fi, h, this, argc, arg, UNDEFINED, fp, next);
        if r.is_ok() {
            (cx.out_fp, cx.out_pc) = (fp, next);
        }
        return Some(r);
    }
    let fi = call::forward_target(cx, func)?;
    call::fast_hit!(40);
    cx.budget -= 1;
    let this = match bind_or_wrap(cx, fi, this) {
        Ok(this) => this,
        Err(e) => return Some(Err(e)),
    };
    Some(push_forwarded(cx, fp, next, func, fi, this, argc, arg))
}

/// The answer of the leaf form of the host function `func` (its info `fi`) for a call through a bound
/// function, with the `argc` arguments that `arg` reads after the bound ones are put first: the
/// conditions of [`answer`]. `None`: there is no form for that count, or it declines; nothing is done.
/// `at` is the live top frame, published with its call instruction, and the instruction after it. GC
/// point; no JS runs.
#[inline(always)]
fn bound_answer(
    cx: &mut Cx,
    at: (*mut u64, *const u8),
    func: u64,
    fi: &FunctionInfo,
    this: u64,
    argc: u32,
    arg: &impl Fn(u32) -> u64,
) -> Option<u64> {
    let form = fi.leaf?;
    let key = fi.leaf_key;
    let data_form = (argc == 1 && key == leaf::DATA1) || (argc == 2 && key == leaf::DATA2);
    let any = argc <= 2 && key == leaf::ANY;
    let regular = argc <= 2 && key & !leaf::GC_BIT == leaf::key(argc);
    if !regular && !any && !data_form {
        return None;
    }
    if !call::human_fast_paths(cx.rt())
        || object::function_realm(func) != cx.realm
        || !call::leaf_call_fits(cx, at.0, argc)
    {
        return None;
    }
    (cx.out_fp, cx.out_pc) = at;
    let v = if data_form {
        let data = object::function_context(func);
        if argc == 1 {
            form(cx, this, arg(0), data)
        } else {
            let pair = [arg(0), arg(1)];
            form(cx, this, pair.as_ptr().expose_provenance() as u64, data)
        }
    } else {
        let a = if argc > 0 {
            arg(0)
        } else if regular && key & leaf::GC_BIT != 0 {
            object::function_context(func)
        } else {
            UNDEFINED
        };
        let b = if argc > 1 { arg(1) } else { UNDEFINED };
        form(cx, this, a, b)
    };
    if v == leaf::DECLINE {
        return None;
    }
    #[cfg(test)]
    call::LEAF_HITS.with(|h| h.set(h.get() + 1));
    call::fast_hit!(39);
    Some(v)
}

/// The `CallWithSpread` arm of [`host_entry`] (CALL-SPREAD): `f(a, ...x)` with no
/// `decode_call` and no `ArgBuf`. The arguments are the list registers between the receiver and
/// the last one, then the elements of the last one, which is an Array (the spread operand, see
/// `do_call`; it may be the program's own): each argument is read once, into the callee's frame,
/// by the frame push, before any JS runs. A bytecode callee gets its frame from
/// [`push_forwarded`], a host callee runs through `call::call_host_from_bytecode`, as `do_call`
/// makes both.
///
/// Anything else returns `None` with no state changed, and takes `decode_call` and `do_call`:
/// a callee that is not a FUNCTION, a bytecode callee of another realm, a class constructor or
/// one with no T0 code (`call::forward_target`), a primitive receiver of a sloppy callee (its
/// wrap), a last operand that is not an Array, and every call while the human fast paths are
/// off.
///
/// # Safety
/// As [`host_entry`], and `pc` is a `CallWithSpread` instruction.
#[inline(never)]
unsafe fn spread_entry(cx: &mut Cx, fp: *mut u64, pc: *const u8) -> Option<Res<u64>> {
    use crate::interp::dsl::R;
    use ep9_bytecode::{Opcode as O, OperandScale};

    // SAFETY: operand `i` of the `CallWithSpread` at `pc` (caller contract; every operand is one
    // byte at single scale, checked at compile time above); the verifier checked that the whole
    // instruction lies in the code.
    let byte = |i: usize| unsafe { *pc.add(1 + i) };
    // SAFETY: the callee register, or a list register below the count, of this verified
    // instruction, in the live frame `fp`.
    let rd = |s: isize| unsafe { *fp.offset(s) };
    let callee = rd(R::from_operand(i32::from(byte(0) as i8)).0);
    // A register list holds locals only, so the list operand is the slot offset itself. The
    // list: the receiver, `fixed` arguments, the spread operand.
    let first = isize::from(byte(1) as i8);
    let fixed = u32::from(byte(2)).checked_sub(2)?;
    if !object::is_function(callee) || !call::human_fast_paths(cx.rt()) {
        return None;
    }
    let (this, list) = (rd(first), rd(first + 1 + fixed as isize));
    if !is_array(list) {
        return None;
    }
    let argc = object::array_len(list).checked_add(fixed)?;
    let next = pc.wrapping_add(O::CallWithSpread.info().size(OperandScale::Single));
    let arg = move |i: u32| {
        if i < fixed {
            rd(first + 1 + i as isize)
        } else {
            object::array_get(list, i - fixed).unwrap_or(UNDEFINED)
        }
    };
    let fi = object::function_info(callee);
    if fixed == 0
        && leaf::many::knows(fi)
        // SAFETY: `call` published the live frame `fp`, whose list register holds `list`.
        && let Some(v) = unsafe { leaf::many::of_array(cx, (fp, next), fi, list) }
    {
        return Some(Ok(v));
    }
    let r = if let Some(h) = fi.host {
        let r =
            call::call_host_from_bytecode(cx, callee, fi, h, this, argc, arg, UNDEFINED, fp, next);
        if r.is_ok() {
            cx.out_fp = fp;
            cx.out_pc = next;
        }
        r
    } else {
        let fi = call::forward_target(cx, callee)?;
        let this = call::try_bind_this(fi, this, cx.rt().global())?;
        push_forwarded(cx, fp, next, callee, fi, this, argc, arg)
    };
    call::fast_hit!(37);
    Some(r)
}

/// The `Construct` arm of [`host_entry`] (M8-P2 TS-HOSTCALL): an unprefixed `Construct`
/// (`pc`; `acc` its new.target operand) whose callee is a host FUNCTION that is a
/// constructor. `new F(...args)` as the host arm of `do_call`'s construct path makes it, with
/// no `decode_call` and no `ArgBuf`: the operands at their fixed single-scale places (callee,
/// list, count; the feedback slot is not read), new.target = `acc` if it is a constructor
/// (BytecodeGen sets it) else the callee, then `call::call_host_from_bytecode` with an
/// undefined receiver, the list registers as the arguments and the return pc of the next
/// instruction. No feedback count, no construct-site record and no budget unit, as in
/// `do_call` (a host callee has none).
///
/// Anything else returns `None` with no state changed: a callee that is not a host function,
/// a host function that is not a constructor (`do_call` throws its TypeError), and every call
/// while the human fast paths are off (the switch of [`host_entry`]).
///
/// # Safety
/// As [`host_entry`], `pc` is a `Construct` instruction, and `callee` its callee, a FUNCTION.
#[inline(always)]
unsafe fn host_construct(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    acc: u64,
    callee: u64,
) -> Option<Res<u64>> {
    use ep9_bytecode::{Opcode as O, OperandScale};

    // SAFETY: operand `i` of the `Construct` at `pc` (caller contract; every operand is one
    // byte at single scale, checked at compile time above); the verifier checked that the
    // whole instruction lies in the code.
    let byte = |i: usize| unsafe { *pc.add(1 + i) };
    let fi = object::function_info(callee);
    let h = fi.host?;
    if !fi.is_constructor() || !call::human_fast_paths(cx.rt()) {
        return None;
    }
    // The list holds the arguments (no receiver); a register list holds locals only, so the
    // list operand is the slot offset itself.
    let first = isize::from(byte(1) as i8);
    let argc = u32::from(byte(2));
    let next = pc.wrapping_add(O::Construct.info().size(OperandScale::Single));
    // SAFETY: the list registers of this verified instruction, with its count, in the live
    // frame `fp`.
    let arg = move |i: u32| unsafe { *fp.offset(first + i as isize) };
    #[cfg(test)]
    call::HOST_ENTRY_HITS.with(|h| h.set(h.get() + 1));
    call::fast_hit!(0);
    // LIST-FIT (car 3, bit 1<<2): `new Array()` with no argument, after the host test (seam
    // rule R-A). Another host constructor: one compare of `h`. The arm is at the file end.
    if crate::natives::list_fit::is_array_constructor(h)
        && argc == 0
        && acc == callee
        && let Some(a) = list_fit_arm(cx, fp, fi, callee)
    {
        cx.out_fp = fp;
        cx.out_pc = next;
        return Some(Ok(a));
    }
    // `new Map()` and the other collections (`leaf.rs` `new_empty`): the constructor of this realm runs
    // no JS and throws nothing, so nothing sees that it has no frame. The stack tests are those of the
    // host call. GC point: the frame is published, and the callee is in its register.
    if fi.leaf_key == crate::leaf::NEW
        && argc == 0
        && acc == callee
        && object::function_realm(callee) == cx.realm
        && call::leaf_call_fits(cx, fp, 0)
        && let Some(form) = fi.leaf
    {
        call::fast_hit!(39);
        let r = form(cx, UNDEFINED, UNDEFINED, UNDEFINED);
        debug_assert!(r != crate::leaf::DECLINE);
        cx.out_fp = fp;
        cx.out_pc = next;
        return Some(Ok(r));
    }
    let new_target = if acc == callee || !object::is_constructor(acc) {
        callee
    } else {
        acc
    };
    let r = call::call_host_from_bytecode(
        cx, callee, fi, h, UNDEFINED, argc, arg, new_target, fp, next,
    );
    if r.is_ok() {
        cx.out_fp = fp;
        cx.out_pc = next;
    }
    Some(r)
}

/// The `!runs_bytecode` arm of [`do_call`]'s call path (M7-P5 A2-RW, route MC-w30-2): native
/// code (an AotBaseline unit function or a Baseline slot) that T0's `call_fast` sent cold is
/// entered here, nested, with its frame above the caller's registers and the return pc of the
/// next instruction (the `native.rs` T0 entry). The caller counts (M8-PLAN-D26): `count_call`
/// before the entry. Any other kind throws "not implemented". (At the end of the file.)
fn call_native_cold(
    cx: &mut Cx,
    fp: *mut u64,
    s: &CallSite,
    callee: u64,
    this: u64,
    argc: u32,
    args: &[u64],
) -> Res<u64> {
    let Some(nfi) = crate::native::native_callee(callee) else {
        return Err(not_implemented(cx, "calling code of this dispatch kind"));
    };
    // The caller counts (M8-PLAN-D26, MC-w29-1), as `do_call` counts a T0 callee: GC point,
    // the callee, the receiver and the arguments are in caller registers (`args` copies them;
    // `this` is in a Rust local too).
    feedback::count_call(cx.rt(), cx.feedback_threshold, nfi);
    // SAFETY: `frame_top(fp)` is the first free slot above the live top frame (bytecode runs
    // with no scratch area), `args` holds valid Value bits that the push copies before any GC
    // point, and `native_callee` checked the native slot.
    let r = unsafe {
        crate::native::enter_native(
            cx,
            frame_top(fp),
            fp,
            s.next_pc,
            callee,
            nfi,
            this,
            argc,
            |i| args[i as usize],
        )
    };
    // After the call: a nested dispatch under native code (`call_any`) sets them too.
    cx.out_fp = fp;
    cx.out_pc = s.next_pc;
    r
}

/// The `!runs_bytecode` arm of [`do_call`]'s construct path (M8-P1 A2-CONSTRUCT; M8-PLAN-D25,
/// MC-w29-8 steps 1 and 2, MC-w36-3): `[[Construct]]` of a FUNCTION of the caller's realm with
/// native code (an AotBaseline unit function or a Baseline slot; since M8-P4 also an AotBaseline
/// class constructor: `native::native_construct_callee`). The steps of the bytecode arm, in its
/// order, then the native entry instead of the stub and callee frames:
///
/// ```text
/// kind check (native_construct_callee, else "not implemented") -> count_call (M8-PLAN-D26)
///   -> the receiver (OrdinaryCreateFromConstructor(new.target), §10.2.2 step 5)
///   -> construct_ic::miss (the site's record, as for the bytecode constructor: M-R9)
///   -> native::enter_native_with (new.target in fp - 3, the construct bit; return pc = the
///      next instruction; nested) -> call::construct_result (§10.2.2 steps 10-12)
/// ```
///
/// So a unit constructor counts as its bytecode does and records the site on every construct (a
/// bytecode hit writes nothing; MC-w37-3). The frame returns to this function, not to a construct
/// stub frame, so the result check runs here, through the helper of the Rust construct path. (At
/// the end of the file, so the H23 pin at line 600 and the other cited lines do not move.)
fn construct_native_cold(
    cx: &mut Cx,
    fp: *mut u64,
    s: &CallSite,
    callee: u64,
    new_target: u64,
    args: &[u64],
) -> Res<u64> {
    let argc = args.len() as u32;
    let Some(nfi) = crate::native::native_construct_callee(callee) else {
        return Err(not_implemented(cx, "calling code of this dispatch kind"));
    };
    // GC point, before `this` exists: the callee and the arguments are in caller registers
    // (`args` copies them), new.target is a Rust local (as in `do_call`).
    feedback::count_call(cx.rt(), cx.feedback_threshold, nfi);
    let this = if nfi.is_derived() {
        HOLE
    } else {
        // GC point; `this` then lives in a Rust local until the frame holds it, and after the
        // return until the result check.
        call::construct_receiver(cx, callee, new_target)?
    };
    // The construct-site hook, as in `do_call` (it records the site's state). GC point.
    construct_ic::miss(cx, fp, s, callee, new_target, this);
    // SAFETY: `frame_top(fp)` is the first free slot above the live top frame (bytecode runs
    // with no scratch area), `args` holds valid Value bits that the push copies before any GC
    // point, `native_construct_callee` checked the native slot, and `this` is the HOLE (a
    // derived constructor) or a new object in a Rust local.
    let r = unsafe {
        crate::native::enter_native_with(
            cx,
            frame_top(fp),
            fp,
            s.next_pc,
            callee,
            nfi,
            this,
            argc,
            |i| args[i as usize],
            new_target,
            false,
        )
    };
    // After the call: a nested dispatch under native code (`call_any`) sets them too.
    cx.out_fp = fp;
    cx.out_pc = s.next_pc;
    call::construct_result(cx, r?, this)
}

// ---- the host call of CallProperty0-2 and CallUndefinedReceiver0-2 --------------------------
//
// The cold bodies of these opcodes (`interp/ops.rs` `call_property_cold`, `call_undefined_cold`)
// call [`call_property`] and [`call_undefined`] for `N` = 0, 1 and 2 in place of [`call`]
// (M9 OXC-W2-HOSTCALL, the lane host-calls). A host callee is the common case there. T1 code runs
// a host callee with the same functions (`native::rt_call_host`).
//
// ```text
// <op>_cold --N known--> call_short::<N, RECEIVER>
//   ExtraWide, a poll due, or a callee that is no FUNCTION       --> call
//   a leaf form for N arguments (leaf.rs) --> answer             --> the result, no host frame
//     the form declines, or a stack test fails                   --> host_call
//   a bytecode callee                                            --> call
//   host_call: `apply` or `call` of a FUNCTION                   --> call_forwarder
//              another realm, or the fast paths off              --> call
//              else                                              --> call::call_host_at
//   call_forwarder: a host target of this realm                  --> its form, or call_host_at
//                   else                                         --> call (forward)
// ```
//
// The tests read only the instruction, the callee's FunctionInfo, the receiver and the budget, so
// a refused call reaches `call` with no state changed. `call_host_at` does the steps of `call`
// with `host_entry` for the same call, in the same order: the offset slot and the frame of the
// caller, the 2 stack tests, the 8 header words, the receiver and the arguments, the host
// function with its tail-call request (H20-Q3), and `error::unwind` at the call on a throw. It
// differs only in what it does not decode or test again: the opcode, `N` and the realm are known.
// A `Wide` call runs the same steps at its scale. On x86-64 (not spike-native) a FUNCTION
// receiver gets here from `interp/ops.rs` `forward_or_call`.

/// The call at `pc` of an unprefixed or `Wide` `CallProperty0`, `CallProperty1` or `CallProperty2`
/// (`N` its argument count) from the cold body of its handler: a host callee is answered by its
/// leaf form ([`answer`]) or runs as [`host_entry`] runs it ([`host_call`]); every other call
/// goes where [`call_fixed`] sends it, and a poll to [`call()`] with `acc` (the accumulator of the
/// cold body, as before). `this` is the receiver, which the cold body read already (its register is
/// operand 1). Gives the result and sets `cx.out_fp`/`cx.out_pc` as [`call()`] does.
///
/// # Safety
/// `pc` is the `CallProperty<N>` instruction (or its `Wide`/`ExtraWide` prefix) of verified
/// code in the live top frame `fp`, and no scratch Values lie above that frame (as [`call()`]);
/// `this` is the value of the register of operand 1. On x86-64 (not
/// spike-native), if `this` is a FUNCTION, the callee is no `call::may_forward` (a debug test
/// here).
#[inline(never)]
pub(crate) unsafe fn call_property<const N: u32>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    this: u64,
    acc: u64,
) -> u64 {
    // SAFETY: caller contract.
    unsafe { call_short::<N, true>(cx, fp, pc, this, acc) }
}

/// [`call_property`] of `CallUndefinedReceiver0`, `1` or `2`: the receiver is undefined, and the
/// arguments follow the callee.
///
/// # Safety
/// As [`call_property`], for that opcode.
#[inline(never)]
pub(crate) unsafe fn call_undefined<const N: u32>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    acc: u64,
) -> u64 {
    // SAFETY: caller contract.
    unsafe { call_short::<N, false>(cx, fp, pc, UNDEFINED, acc) }
}

/// The opcode of [`call_property`] (`RECEIVER`) or [`call_undefined`] for `n` arguments.
const fn short_opcode(n: u32, receiver: bool) -> u8 {
    use ep9_bytecode::Opcode as O;
    let first = if receiver {
        O::CallProperty0
    } else {
        O::CallUndefinedReceiver0
    };
    first as u8 + n as u8
}

/// The size of that opcode at scale `S`: the callee, the receiver, `n` arguments and the Call
/// slot.
#[inline(always)]
const fn short_size<S: crate::interp::dsl::Scale>(n: u32, receiver: bool) -> usize {
    S::PREFIX + 1 + (2 + receiver as usize + n as usize) * S::SCALE.bytes()
}

/// The body of [`call_property`] and [`call_undefined`]. It keeps no register over a call: each
/// path ends in a tail call.
///
/// # Safety
/// As [`call_property`]; `this` is undefined without `RECEIVER`.
#[inline(always)]
unsafe fn call_short<const N: u32, const RECEIVER: bool>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    this: u64,
    acc: u64,
) -> u64 {
    const { assert!(N <= 2) };
    // SAFETY: caller contract: `pc` is a byte of verified code.
    let first = unsafe { *pc };
    if first != const { short_opcode(N, RECEIVER) } || cx.budget <= 0 {
        // SAFETY: caller contract.
        return unsafe { call_short_rest::<N, RECEIVER>(cx, fp, pc, this, acc) };
    }
    // SAFETY: caller contract, and the tests above.
    unsafe { call_fixed::<N, RECEIVER, crate::interp::dsl::S1>(cx, fp, pc, this) }
}

/// [`call_short`] of a call with a poll due, which takes [`call()`], and of a prefixed call: a
/// `Wide` one runs the same steps with operands of 2 bytes (a function with more than 255
/// feedback slots has its later calls in this form).
///
/// # Safety
/// As [`call_short`].
#[inline(never)]
unsafe fn call_short_rest<const N: u32, const RECEIVER: bool>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    this: u64,
    acc: u64,
) -> u64 {
    #[cfg(feature = "ic-stats")]
    if N == 1 && RECEIVER {
        // SAFETY: caller contract.
        unsafe { char_code_poll_count(fp, pc) };
    }
    // SAFETY: caller contract: `pc` is a byte of verified code.
    if unsafe { *pc } == ep9_bytecode::Opcode::Wide as u8 && cx.budget > 0 {
        // On x86-64 a prefixed call with a FUNCTION receiver goes to `slow::call`, so the debug
        // test of `host_call` holds here too.
        // SAFETY: caller contract, and the tests above.
        return unsafe { call_fixed::<N, RECEIVER, crate::interp::dsl::S2>(cx, fp, pc, this) };
    }
    call(cx, fp, pc, acc)
}

/// The slot of register operand `i` of the call at `pc` (scale `S`).
///
/// # Safety
/// `pc` is a verified call instruction of [`call_short`] at scale `S`, and `i` one of its
/// register operands.
#[inline(always)]
unsafe fn call_reg<S: crate::interp::dsl::Scale>(pc: *const u8, i: usize) -> isize {
    use crate::interp::dsl::{Operand, kind};
    // SAFETY: caller contract; the verifier checked that the whole instruction lies in the code.
    unsafe { <kind::Reg as Operand>::read::<S>(pc.add(S::PREFIX + 1 + i * S::SCALE.bytes())).0 }
}

/// [`call_short`] at operand scale `S` with no poll due: which path the callee takes.
///
/// # Safety
/// As [`call_short`]; `pc` is the call at scale `S` (its prefix, if `S` has one), and
/// `cx.budget` is above 0.
#[inline(always)]
unsafe fn call_fixed<const N: u32, const RECEIVER: bool, S: crate::interp::dsl::Scale>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    this: u64,
) -> u64 {
    // SAFETY: caller contract.
    debug_assert!(unsafe { *pc.add(S::PREFIX) } == short_opcode(N, RECEIVER));
    // SAFETY: operand 0 is the callee register, a slot of the live frame `fp`.
    let callee = unsafe { *fp.offset(call_reg::<S>(pc, 0)) };
    if !object::is_function(callee) {
        if bound_function(callee) {
            // SAFETY: caller contract.
            return unsafe { short_bound::<N, RECEIVER, S>(cx, fp, pc, callee) };
        }
        return call_decoded(cx, fp, pc);
    }
    let fi = object::function_info(callee);
    // SAFETY: caller contract; a function with a leaf form is a host function
    // (`builtins::function_infos`).
    unsafe {
        if fi.leaf_key == const { leaf::key(N) } {
            return answer::<N, RECEIVER, false, S>(cx, fp, pc, this, callee, fi);
        }
        if fi.leaf_key == const { leaf::key(N) | leaf::GC_BIT } {
            return answer::<N, RECEIVER, true, S>(cx, fp, pc, this, callee, fi);
        }
        if fi.host.is_none() {
            return call(cx, fp, pc, UNDEFINED);
        }
        if (N == 1 && fi.leaf_key == leaf::DATA1) || (N == 2 && fi.leaf_key == leaf::DATA2) {
            return answer_data::<N, RECEIVER, S>(cx, fp, pc, this, callee, fi);
        }
        if N == 2
            && RECEIVER
            && fi.leaf_key == leaf::CONSTRUCT
            && reflects(cx, callee, *fp.offset(call_reg::<S>(pc, 2)))
        {
            return short_reflect::<N, RECEIVER, S>(cx, fp, pc, this, callee, fi);
        }
        // (a form for each argument count of these instructions)
        if fi.leaf_key == leaf::ANY {
            return answer::<N, RECEIVER, true, S>(cx, fp, pc, this, callee, fi);
        }
        // (a form that reads its arguments as a list; a call with more of them asks it in `host_entry`)
        if fi.leaf_key == leaf::LIST {
            return answer_list::<N, RECEIVER, S>(cx, fp, pc, this, callee, fi);
        }
        host_call::<N, RECEIVER, S>(cx, fp, pc, this, callee, fi)
    }
}

/// [`call_fixed`] of a `Reflect.construct(target, list)` that [`reflects`] takes: [`reflect_construct`] with
/// the operands at their places, else the host call. A call that polls, or that takes the last unit, takes
/// [`call()`].
///
/// # Safety
/// As [`call_fixed`]; `fi` is the info of the host function `callee`.
#[inline(never)]
unsafe fn short_reflect<const N: u32, const RECEIVER: bool, S: crate::interp::dsl::Scale>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    this: u64,
    callee: u64,
    fi: &FunctionInfo,
) -> u64 {
    // SAFETY: argument `i` is a register operand (`i` < N) after the callee and the receiver, a slot of
    // the live frame `fp`.
    let arg = |i: u32| unsafe { *fp.offset(call_reg::<S>(pc, 1 + RECEIVER as usize + i as usize)) };
    if cx.budget <= 2 || !call::human_fast_paths(cx.rt()) {
        return call(cx, fp, pc, UNDEFINED);
    }
    let next = pc.wrapping_add(const { short_size::<S>(N, RECEIVER) });
    enter(cx, fp, pc);
    match reflect_construct(cx, fp, next, N, arg) {
        Some(Ok(v)) => v,
        Some(Err(Throw)) => error::unwind(cx, fp, pc),
        // SAFETY: caller contract.
        None => unsafe { host_call::<N, RECEIVER, S>(cx, fp, pc, this, callee, fi) },
    }
}

/// [`answer`] of a form with the key `leaf::LIST`: the arguments go into a list first.
///
/// # Safety
/// As [`answer`].
#[inline(never)]
unsafe fn answer_list<const N: u32, const RECEIVER: bool, S: crate::interp::dsl::Scale>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    this: u64,
    callee: u64,
    fi: &FunctionInfo,
) -> u64 {
    // SAFETY: argument `i` is a register operand (`i` < N) after the callee and the receiver, a slot of
    // the live frame `fp`, which keeps the values of `args` alive.
    unsafe {
        let arg = |i: u32| *fp.offset(call_reg::<S>(pc, 1 + RECEIVER as usize + i as usize));
        let args = [
            if N > 0 { arg(0) } else { UNDEFINED },
            if N > 1 { arg(1) } else { UNDEFINED },
        ];
        enter(cx, fp, pc);
        let next = pc.wrapping_add(const { short_size::<S>(N, RECEIVER) });
        match list_answer(cx, (fp, next), callee, fi, this, (args.as_ptr(), N)) {
            Some(v) => v,
            None => host_call::<N, RECEIVER, S>(cx, fp, pc, this, callee, fi),
        }
    }
}

/// The answer of the form of `callee`, whose key is `leaf::LIST`, under the conditions of [`answer`]; `None`:
/// nothing is done. `args`: the address of the first argument and their count.
///
/// # Safety
/// `at` is the live top frame, published with its call instruction (`enter`), and the instruction after the
/// call; `args` are valid Values in ascending order, which the frame keeps alive.
#[inline(always)]
unsafe fn list_answer(
    cx: &mut Cx,
    at: (*mut u64, *const u8),
    callee: u64,
    fi: &FunctionInfo,
    this: u64,
    args: (*const u64, u32),
) -> Option<u64> {
    let form = fi.leaf?;
    if !call::human_fast_paths(cx.rt())
        || object::function_realm(callee) != cx.realm
        || !call::leaf_call_fits(cx, at.0, args.1)
    {
        return None;
    }
    (cx.out_fp, cx.out_pc) = at;
    // SAFETY: caller contract; the form runs no JS.
    let v = unsafe { leaf::with_list(cx, form, this, args.0, args.1) }?;
    #[cfg(test)]
    call::LEAF_HITS.with(|h| h.set(h.get() + 1));
    call::fast_hit!(39);
    Some(v)
}

/// [`call_fixed`] of the bound function `callee`: [`call_bound`] with the operands at their places. What
/// it refuses takes the decoded call; a call that polls, or that takes the last unit, takes [`call()`].
///
/// # Safety
/// As [`call_fixed`].
#[inline(never)]
unsafe fn short_bound<const N: u32, const RECEIVER: bool, S: crate::interp::dsl::Scale>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    callee: u64,
) -> u64 {
    if cx.budget <= 2 || !call::human_fast_paths(cx.rt()) {
        return call(cx, fp, pc, UNDEFINED);
    }
    let next = pc.wrapping_add(const { short_size::<S>(N, RECEIVER) });
    // SAFETY: argument `i` is a register operand (`i` < N) after the callee and the receiver, a slot of
    // the live frame `fp`.
    let arg = |i: u32| unsafe { *fp.offset(call_reg::<S>(pc, 1 + RECEIVER as usize + i as usize)) };
    enter(cx, fp, pc);
    match call_bound(cx, fp, next, callee, N, arg) {
        Some(Ok(v)) => v,
        Some(Err(Throw)) => error::unwind(cx, fp, pc),
        None => call_decoded(cx, fp, pc),
    }
}

/// The call of a builtin with a leaf form for `N` arguments (`leaf.rs`; `GC`: a form that may
/// allocate): the result of the form, or [`host_call`] when the form declines or one of these
/// does not hold:
///
/// - the human fast paths of the isolate are on (FASTDIFF row `host-leaf`);
/// - the 2 stack tests of the host call (`call::leaf_call_fits`, redesign D-11), so a full stack
///   throws its RangeError at the same call as before;
/// - `GC`: the callee is of the current realm, so the form makes its objects there. The frame
///   is published first ([`enter`]), as before a host call (`leaf::publish` does it for the
///   others).
///
/// `out_fp` and `out_pc` get their values before the form runs: it runs no JS, so nothing else
/// writes them, and only `cx` lives across it.
///
/// # Safety
/// As [`call_fixed`], and `callee` is the callee, a FUNCTION with the info `fi`.
#[inline(never)]
unsafe fn answer<
    const N: u32,
    const RECEIVER: bool,
    const GC: bool,
    S: crate::interp::dsl::Scale,
>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    this: u64,
    callee: u64,
    fi: &FunctionInfo,
) -> u64 {
    if let Some(form) = fi.leaf
        && call::human_fast_paths(cx.rt())
        && (!GC || object::function_realm(callee) == cx.realm)
        && call::leaf_call_fits(cx, fp, N)
    {
        // SAFETY: argument `i` is a register operand (`i` < N) after the callee and the receiver,
        // a slot of the live frame `fp`.
        let arg =
            |i: u32| unsafe { *fp.offset(call_reg::<S>(pc, 1 + RECEIVER as usize + i as usize)) };
        let a = if N > 0 {
            arg(0)
        } else if GC {
            // (undefined for a function of the builtin table; `abi/host_class.rs`, `HostForm`)
            object::function_context(callee)
        } else {
            UNDEFINED
        };
        let b = if N > 1 { arg(1) } else { UNDEFINED };
        if GC {
            enter(cx, fp, pc);
        }
        cx.out_fp = fp;
        cx.out_pc = pc.wrapping_add(const { short_size::<S>(N, RECEIVER) });
        let v = form(cx, this, a, b);
        if v != leaf::DECLINE {
            #[cfg(test)]
            call::LEAF_HITS.with(|h| h.set(h.get() + 1));
            call::fast_hit!(39);
            return v;
        }
    } else {
        core::hint::cold_path();
        (cx.out_fp, cx.out_pc) = (fp, pc.wrapping_add(const { short_size::<S>(N, RECEIVER) }));
    }
    // SAFETY: caller contract; `out_fp` and `out_pc` are as set above.
    unsafe { answer_declined::<N, RECEIVER, S>(cx) }
}

/// [`answer`] for a `leaf::DATA1` (`N == 1`) or `leaf::DATA2` (`N == 2`) form: publishes the
/// caller's frame and passes the callee's closure data alongside the arguments.
///
/// # Safety
/// As [`answer`], with `N == 1` or `N == 2`.
#[inline(never)]
unsafe fn answer_data<const N: u32, const RECEIVER: bool, S: crate::interp::dsl::Scale>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    this: u64,
    callee: u64,
    fi: &FunctionInfo,
) -> u64 {
    if let Some(form) = fi.leaf
        && call::human_fast_paths(cx.rt())
        && object::function_realm(callee) == cx.realm
        && call::leaf_call_fits(cx, fp, N)
    {
        // SAFETY: argument `i` is a register operand (`i` < N) after the callee and the receiver,
        // a slot of the live frame `fp`.
        let arg =
            |i: u32| unsafe { *fp.offset(call_reg::<S>(pc, 1 + RECEIVER as usize + i as usize)) };
        let data = object::function_context(callee);
        enter(cx, fp, pc);
        cx.out_fp = fp;
        cx.out_pc = pc.wrapping_add(const { short_size::<S>(N, RECEIVER) });
        let v = if N == 1 {
            form(cx, this, arg(0), data)
        } else {
            let pair = [arg(0), arg(1)];
            form(cx, this, pair.as_ptr().expose_provenance() as u64, data)
        };
        if v != leaf::DECLINE {
            #[cfg(test)]
            call::LEAF_HITS.with(|h| h.set(h.get() + 1));
            call::fast_hit!(39);
            return v;
        }
    } else {
        core::hint::cold_path();
        (cx.out_fp, cx.out_pc) = (fp, pc.wrapping_add(const { short_size::<S>(N, RECEIVER) }));
    }
    // SAFETY: caller contract; `out_fp` and `out_pc` are as set above.
    unsafe { answer_declined::<N, RECEIVER, S>(cx) }
}

/// The host call after [`answer`] gave none: it reads the call again from `out_fp` and `out_pc`.
///
/// # Safety
/// `cx.out_fp` is the live top frame and `cx.out_pc` the end of its call instruction, as
/// [`answer`] sets them.
#[inline(never)]
unsafe fn answer_declined<const N: u32, const RECEIVER: bool, S: crate::interp::dsl::Scale>(
    cx: &mut Cx,
) -> u64 {
    let fp = cx.out_fp;
    let pc = cx
        .out_pc
        .wrapping_sub(const { short_size::<S>(N, RECEIVER) });
    // SAFETY: caller contract: register operands of the verified call at `pc`.
    unsafe {
        let callee = *fp.offset(call_reg::<S>(pc, 0));
        let this = if RECEIVER {
            *fp.offset(call_reg::<S>(pc, 1))
        } else {
            UNDEFINED
        };
        host_call::<N, RECEIVER, S>(cx, fp, pc, this, callee, object::function_info(callee))
    }
}

/// The host call of [`call_fixed`]: the steps of [`call()`] with [`host_entry`] for the same
/// call, with nothing to decode. `callee` is a host FUNCTION with the info `fi`.
///
/// A callee of another realm, the fast paths off, and `apply` or `call` with a FUNCTION receiver
/// take [`call()`].
///
/// # Safety
/// As [`call_fixed`].
#[inline(never)]
unsafe fn host_call<const N: u32, const RECEIVER: bool, S: crate::interp::dsl::Scale>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    this: u64,
    callee: u64,
    fi: &FunctionInfo,
) -> u64 {
    let Some(h) = fi.host else {
        return call(cx, fp, pc, UNDEFINED);
    };
    #[cfg(feature = "ic-stats")]
    if N == 1 && RECEIVER {
        char_code_seam_count(cx, fp, h);
    }
    // A FUNCTION receiver: `forward` may push the frame of `this`, when the callee is `apply`
    // or `call` (RESOLVE-RECEIVER: any other host callee goes on here). On x86-64 (not
    // spike-native) `interp/ops.rs` `forward_or_call` made this test already, so a debug test
    // is enough.
    #[cfg(all(not(feature = "spike-native"), target_arch = "x86_64"))]
    debug_assert!(
        !object::is_function(this) || !call::may_forward(cx, callee),
        "forward_or_call takes apply and call"
    );
    #[cfg(not(all(not(feature = "spike-native"), target_arch = "x86_64")))]
    if RECEIVER && object::is_function(this) && call::may_forward(cx, callee) {
        // SAFETY: caller contract, and the test above.
        return unsafe { call_forwarder::<N, S>(cx, fp, pc, this, callee) };
    }
    if !call::human_fast_paths(cx.rt()) || object::function_realm(callee) != cx.realm {
        return call(cx, fp, pc, UNDEFINED);
    }
    #[cfg(test)]
    call::HOST_ENTRY_HITS.with(|h| h.set(h.get() + 1));
    #[cfg(test)]
    if RECEIVER {
        call::HOST_PROPERTY_HITS.with(|h| h.set(h.get() + 1));
    }
    call::fast_hit!(6);
    // SAFETY: argument `i` is a register operand (`i` < N) after the callee and the receiver, a
    // slot of the live frame `fp`.
    let arg = |i: u32| unsafe { *fp.offset(call_reg::<S>(pc, 1 + RECEIVER as usize + i as usize)) };
    // SAFETY: caller contract: `pc` is the call instruction of the live top frame `fp`, `next` is
    // the instruction after it, and `callee` is of the current realm.
    unsafe {
        let next = pc.wrapping_add(const { short_size::<S>(N, RECEIVER) });
        call::call_host_at(cx, callee, fi, h, this, N, arg, fp, pc, next)
    }
}

/// `h.call(o, ..)` and `h.apply(o, list)` for a host function `h` (HOST-FORWARD): the steps of
/// [`forward`] for a host target. The call `CallProperty<N>` at `pc` (scale `S`) has the callee
/// `callee`, a `call::may_forward`, and the receiver `func`, a FUNCTION. The function `func` runs
/// (or its leaf form answers) with the shifted arguments, as if the program had called it: no
/// frame of `apply` or `call`, no tail-call request (H20-Q3), no copy of the list but the one
/// into the frame. What the two builtins do besides that call has no effect that JS can see, in
/// the cases of the table of [`forward`]; an error stack has no host frame
/// (`error::capture`).
///
/// [`call()`] takes a target that is bytecode, bound or of another realm, a list that
/// `call::forward_list` refuses, the first run of `apply` and `call` (it records them), and
/// every call with the fast paths off.
///
/// # Safety
/// As [`call_fixed`], for that call.
#[inline(never)]
pub(crate) unsafe fn call_forwarder<const N: u32, S: crate::interp::dsl::Scale>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    func: u64,
    callee: u64,
) -> u64 {
    let fi = object::function_info(func);
    // First the test that sends the most calls away: a bytecode target.
    let Some(h) = fi.host else {
        return call(cx, fp, pc, UNDEFINED);
    };
    let Some(apply) = call::forwarder(cx, callee) else {
        return call(cx, fp, pc, UNDEFINED);
    };
    if cx.budget <= 0
        || !call::human_fast_paths(cx.rt())
        || object::function_realm(func) != cx.realm
    {
        return call(cx, fp, pc, UNDEFINED);
    }
    // SAFETY: argument `i` is a register operand (`i` < N) after the callee and the receiver, a
    // slot of the live frame `fp`; past N it is not there.
    let arg = |i: u32| unsafe {
        if i < N {
            *fp.offset(call_reg::<S>(pc, 2 + i as usize))
        } else {
            UNDEFINED
        }
    };
    let this = arg(0);
    let next = pc.wrapping_add(const { short_size::<S>(N, true) });
    // SAFETY: caller contract: `pc` is the call instruction of the live top frame `fp`, `next` the
    // instruction after it, `func` a host function of this realm; the arguments are registers of
    // `fp`, or elements of the list in one of them.
    unsafe {
        if apply {
            // `Math.max.apply(null, array)`
            if leaf::many::knows(fi) {
                enter(cx, fp, pc);
                if let Some(v) = leaf::many::of_array(cx, (fp, next), fi, arg(1)) {
                    return v;
                }
            }
            return match call::forward_list(cx, arg(1)) {
                Some(ForwardList::Array(n)) => {
                    let list = arg(1);
                    let at = |i| object::array_get(list, i).unwrap_or(UNDEFINED);
                    call::fast_hit!(1);
                    call::call_host_at(cx, func, fi, h, this, n, at, fp, pc, next)
                }
                Some(ForwardList::Arguments(src, n)) => {
                    call::fast_hit!(1);
                    call::call_host_at(cx, func, fi, h, this, n, |i| src.get(i), fp, pc, next)
                }
                None => call(cx, fp, pc, UNDEFINED),
            };
        }
        call::fast_hit!(2);
        let argc = N.saturating_sub(1);
        // `o.hasOwnProperty`-like: the form of the target.
        let key = fi.leaf_key;
        let data_form = (argc == 1 && key == leaf::DATA1) || (argc == 2 && key == leaf::DATA2);
        let any = argc <= 2 && key == leaf::ANY;
        let regular = argc <= 2 && key & !leaf::GC_BIT == leaf::key(argc);
        if (regular || any || data_form)
            && let Some(form) = fi.leaf
            && call::leaf_call_fits(cx, fp, argc)
        {
            enter(cx, fp, pc);
            (cx.out_fp, cx.out_pc) = (fp, next);
            let v = if data_form {
                let data = object::function_context(func);
                if argc == 1 {
                    form(cx, this, arg(1), data)
                } else {
                    let pair = [arg(1), arg(2)];
                    form(cx, this, pair.as_ptr().expose_provenance() as u64, data)
                }
            } else {
                let a = if argc > 0 {
                    arg(1)
                } else if regular && key & leaf::GC_BIT != 0 {
                    object::function_context(func)
                } else {
                    UNDEFINED
                };
                let b = if argc > 1 { arg(2) } else { UNDEFINED };
                form(cx, this, a, b)
            };
            if v != leaf::DECLINE {
                #[cfg(test)]
                call::LEAF_HITS.with(|h| h.set(h.get() + 1));
                call::fast_hit!(39);
                return v;
            }
        }
        call::call_host_at(cx, func, fi, h, this, argc, |i| arg(i + 1), fp, pc, next)
    }
}

/// The opcodes and operands that [`call_short`] reads: `CallProperty<N>` is
/// `CallProperty0 + N` and `CallUndefinedReceiver<N>` is `CallUndefinedReceiver0 + N`, with the
/// callee, the receiver of the first, `N` argument registers and the Call slot, one byte each at
/// single scale and two after `Wide`.
const _: () = {
    use crate::interp::dsl::{S1, S2};
    use ep9_bytecode::{Opcode as O, OperandKind, OperandScale};
    let ops = [
        [
            O::CallUndefinedReceiver0,
            O::CallUndefinedReceiver1,
            O::CallUndefinedReceiver2,
        ],
        [O::CallProperty0, O::CallProperty1, O::CallProperty2],
    ];
    let mut n = 0;
    while n < 6 {
        let (receiver, argc) = (n >= 3, n % 3);
        let op = ops[receiver as usize][argc];
        let info = op.info();
        let regs = 1 + receiver as usize + argc;
        assert!(op as u8 == short_opcode(argc as u32, receiver));
        assert!(info.operands.len() == regs + 1);
        assert!(info.size(OperandScale::Single) == short_size::<S1>(argc as u32, receiver));
        assert!(info.size(OperandScale::Wide) == short_size::<S2>(argc as u32, receiver));
        let mut i = 0;
        while i < regs {
            assert!(info.operands[i].kind as u8 == OperandKind::Reg as u8);
            i += 1;
        }
        assert!(info.operands[regs].kind as u8 == OperandKind::Slot as u8);
        n += 1;
    }
};

// ---- the counts of the charCodeAt form (feature `ic-stats`; M15-P1 CHARCODE) ----------------
//
// The form is `leaf::char_code_at`. These functions count the calls of the builtin that never
// reach it.

/// Is the host function `h` the builtin `String.prototype.charCodeAt` (`BuiltinId` 6.2), the
/// host function `abi::strings::char_code_at`? The caller reads `h` from the callee's
/// FunctionInfo, so this holds under any name and in any realm (one FunctionInfo per isolate),
/// and is false for another host function (also one named "charCodeAt"). The function is not
/// generic and never inlined, so it has one address, and the compare reads equal only for it.
/// Not a GC point.
#[cfg(feature = "ic-stats")]
#[inline(always)]
fn is_char_code_at(h: crate::host::HostFn) -> bool {
    core::ptr::fn_addr_eq(h, crate::abi::strings::char_code_at as crate::host::HostFn)
}

/// The `other=` and `off=` counts of the `ic-stats` line (`abi::strings` `char_code_stats`) at
/// the host call of `CallProperty1`: a host callee that is not the builtin (`other=`), or the
/// builtin with the form or the fast paths off (`off=`), or at a stack limit (`stack=`); the form
/// itself counts the other ways out. Only the count build has this code; it changes
/// no state.
#[cfg(feature = "ic-stats")]
#[cold]
#[inline(never)]
pub(crate) fn char_code_seam_count(cx: &Cx, fp: *mut u64, h: crate::host::HostFn) {
    if !is_char_code_at(h) {
        crate::abi::strings::char_code_count!(Other);
    } else if !char_code_arm_on() || !call::human_fast_paths(cx.rt()) {
        crate::abi::strings::char_code_count!(Off);
    } else if !call::leaf_call_fits(cx, fp, 1) {
        crate::abi::strings::char_code_count!(Stack);
    }
}

/// The form is on in every build that is not a test.
#[cfg(all(feature = "ic-stats", not(test)))]
#[inline(always)]
const fn char_code_arm_on() -> bool {
    true
}

/// A test can turn the form off on its thread (`call::CHAR_CODE_ARM_OFF`), to compare it with
/// the builtin in one process.
#[cfg(all(feature = "ic-stats", test))]
#[inline(always)]
fn char_code_arm_on() -> bool {
    !call::CHAR_CODE_ARM_OFF.get()
}

/// The `poll=` count of the `ic-stats` line (`abi::strings` `char_code_stats`): a call of the
/// builtin that `call_short_rest` sends to `call` because a poll is due. Only the count build
/// has this code: it reads the callee register, and changes no state.
///
/// # Safety
/// As `call_property` with `N` = 1.
#[cfg(feature = "ic-stats")]
#[cold]
#[inline(never)]
unsafe fn char_code_poll_count(fp: *mut u64, pc: *const u8) {
    use crate::interp::dsl::R;
    use ep9_bytecode::Opcode as O;
    // SAFETY: caller contract: `pc` is a byte of verified code.
    if unsafe { *pc } != O::CallProperty1 as u8 {
        return;
    }
    // SAFETY: operand 0 of the unprefixed instruction, a register of the live frame `fp`.
    let callee = unsafe { *fp.offset(R::from_operand(i32::from(*pc.add(1) as i8)).0) };
    if object::is_function(callee)
        && object::function_info(callee)
            .host
            .is_some_and(is_char_code_at)
    {
        crate::abi::strings::char_code_count!(Poll);
    }
}

// ---- LIST-FIT (car 3, bit 1<<2): the `new Array()` arm of `host_construct` ------------------
//
// The arm of `host_construct` (an unprefixed `Construct` of a host constructor), after the
// host test of the base body (seam rule R-A):
//
// ```text
// slow::call (#[cold] #[inline(never)]; not a handler) ── enter (the frame is published)
//   host_construct
//   1 the callee is a FUNCTION with a host function h, a constructor; the fast paths are on
//   ── the seam: h is natives::array_constructor (the builtin itself, under any name), argc 0,
//      new.target = the callee (`new Array()`)
//        another h: one compare --> the base steps below the seam
//   list_fit_arm
//   2 (tests only) a test has not turned the arm off on its thread (natives::list_fit::ARM_OFF)
//   3 the callee is of the current realm (no realm switch: the roots are its roots)
//   4 the 2 stack tests of the host call (call::host_call_fits; redesign D-11)
//     --> acc = object::new_array(rt, 0), out_fp/out_pc   (no host frame, no realm switch,
//         no HostCx, no GetPrototypeFromConstructor)
//   a test of 2-4 fails --> the base steps below the seam, with no state changed
// ```
//
// The result is the base result by its steps: `array_constructor` with NewTarget = the active
// function takes %Array.prototype% (`proto` None, no `set_proto`), and with no argument it
// makes `object::new_array(rt, 0)` and sets no element; the arm calls the same function in the
// same realm. The allocation is a GC point: `slow::call` published the frame (`enter`), the
// callee is in the caller's callee register, and there is nothing else to keep. Out of
// memory is fatal in both (`Runtime::alloc`). A host call takes no budget unit (H23), so the
// arm takes none either. Test 4 keeps the behaviour of the base at the stack limits (D-11):
// where the base throws a RangeError at the call, the arm declines and the base throws it.
// The arm reads the native stack pointer in `slow::call` or in a frame below it; the base reads
// it in `slow::call` (`call_host_from_bytecode` is inlined there). `call::HOST_ARM_NATIVE_SLACK`
// covers a frame of `slow::call` that the compiler sets up after the arm (the C' form), so "the
// arm takes the call" implies "the base test holds". A function compare that fails for the
// builtin (two copies of it) only sends the call to the base steps; one that holds for another
// function would need a function with the same code. This merge head has no arm bit: the arm
// is on in every build that is not a test (the car 3 read head tested the bit LIST_FIT here).

/// The `new Array()` arm (the block comment above): tests 2 to 4, then the new empty Array.
/// `None` when a test fails: the caller runs the base steps, with no state changed. GC point
/// (the allocation), with the frame `fp` published by `slow::call`. Not `inline(always)`: its
/// one caller is `host_construct` in `slow::call`, which is not a handler (car 3 rule S, R-C
/// line 5).
#[inline]
fn list_fit_arm(cx: &mut Cx, fp: *mut u64, fi: &FunctionInfo, callee: u64) -> Option<u64> {
    use crate::natives::list_fit::{self, Col};
    #[cfg(test)]
    if list_fit::ARM_OFF.get() {
        return None;
    }
    if object::function_realm(callee) != cx.realm {
        list_fit::count(Col::Realm);
        return None;
    }
    if !call::host_call_fits(cx, fp, fi, 0) {
        list_fit::count(Col::Stack);
        return None;
    }
    #[cfg(test)]
    list_fit::ARM_HITS.with(|h| h.set(h.get() + 1));
    list_fit::count(Col::Arm);
    Some(object::new_array(cx.rt(), 0))
}

// ---- T1 S6 head 3: the samples of a call poll ------------------------------------------------

/// The samples of the budget poll at the call `pc` of the frame `fp`: the caller, then the callee.
/// A leaf function has no poll of its own, so without the second one a hot leaf gets no T1 code.
/// With no tier table nothing is decoded. While a GC waits for a loop poll, the polls come after each
/// unit (`Heap::poll_units`) and say nothing about the work: no sample. No GC point (`tier::sample`).
fn sample_call_poll(cx: &Cx, fp: *mut u64, pc: *const u8) {
    if cx.rt().exec.get().tier_table().is_none() || cx.rt().heap.gc_asked() {
        return;
    }
    crate::tier::sample(cx.rt(), super::info(fp), crate::tier::caller_reason(fp));
    crate::tier::sample_callee(cx.rt(), fp, pc);
}

// ---- the direct frames of a spread call and of a construct (CALL-SPREAD 2, CONSTRUCT-DIRECT) ---
//
// The cold bodies of `CallWithSpread`, `Construct` and `ConstructWithSpread` (`interp/ops.rs`) call
// [`call_spread`] and [`construct`] in place of [`call`]. They take the common case: a bytecode
// FUNCTION of this realm, and for a spread an operand whose elements lie as Values in one store.
// They read the operands at their fixed places and write the callee's frame straight from the
// registers and that store: no `decode_call`, no `CallSite`, no `ArgBuf`.
//
// ```text
// CallWithSpread_cold ──record──> call_spread
//   not ExtraWide, budget > 0, no feedback vector due, the frame fits
//     --> the frame of `do_call`, one budget unit    (no GC point, nothing thrown: no `enter`)
//   anything else --> call --> host_entry --> spread_entry (a host callee) | do_call
// Construct_cold ──> construct_rust (a constructor in Rust: host_construct, else call)
//               ──> construct_usual (a usual kind that most often only lacks its object, else construct)
//               ──> construct
// ConstructWithSpread_cold ──> construct
//   no prefix, budget > 0
//     --> enter, the feedback count, OrdinaryCreateFromConstructor (or the hole of a derived
//         constructor), the site record, the stub frame and the callee frame, one budget unit
//     --> a host constructor for a spread operand, or after default constructors: construct_host
//     --> form N code after default constructors: past_native
//     A default derived constructor is passed first (construct_ic.rs, PAST-DEFAULTS).
//   anything else --> call --> do_call
// ```
//
// The steps, their order and their errors are those of `do_call` for the same instruction. The
// tests that refuse read state only. A spread operand may be the program's own Array
// (SPREAD-IN-PLACE, `iter.rs`), so no JS may run before its elements are read. The one step that
// can run JS is the read of `new_target.prototype`: here it runs none ([`has_plain_prototype`]),
// and `do_call` copies the elements first and keeps the copy alive (ARGS-ALIVE).
//
// Human fast paths (FASTDIFF): the switch sends every call to `call`.

/// `ConstructWithSpread`: 4 operands of one byte (constructor, list, count, feedback slot; checked
/// at compile time below).
const CONSTRUCT_WITH_SPREAD: u8 = ep9_bytecode::Opcode::ConstructWithSpread as u8;
const _: () = {
    use ep9_bytecode::{Opcode as O, OperandScale};
    let info = O::ConstructWithSpread.info();
    assert!(info.operands.len() == 4);
    assert!(info.size(OperandScale::Single) == 1 + info.operands.len());
    assert!(O::CallWithSpread.info().size(OperandScale::Wide) == 2 + 2 * 4);
};

/// The elements of a spread operand, read in place by [`spread_store`].
#[derive(Clone, Copy)]
struct SpreadStore {
    /// The ELEMENTS cell (not read when `n` is 0).
    e: u64,
    n: u32,
}

impl SpreadStore {
    const EMPTY: SpreadStore = SpreadStore { e: UNDEFINED, n: 0 };

    /// Element `i` (`i < n`); undefined at a hole, as `do_call` reads it.
    #[inline(always)]
    fn get(self, i: u32) -> u64 {
        debug_assert!(i < self.n);
        let v = object::rd(object::cell(self.e), object::elems::DATA + 8 * i as usize);
        if v == HOLE { UNDEFINED } else { v }
    }
}

/// The elements of the spread operand `list` when it is an Array whose indices below `length` lie
/// in one ELEMENTS cell. `None`: not an Array (`do_call` iterates it), a double or a DICTIONARY
/// store, a `length` past the store. Not a GC point.
#[inline(always)]
fn spread_store(list: u64) -> Option<SpreadStore> {
    if !is_array(list) {
        return None;
    }
    let n = object::array_len(list);
    if n == 0 {
        return Some(SpreadStore::EMPTY);
    }
    let e = object::rd(object::cell(list), object::obj::ELEMENTS);
    if !crate::kinds::is_cell_bits(e)
        || crate::kinds::cell_kind(e) != crate::kinds::ELEMENTS.get()
        || n as usize > object::rd_i32(object::cell(e), object::elems::CAPACITY) as usize
    {
        return None;
    }
    Some(SpreadStore { e, n })
}

/// The `CallWithSpread` at `pc` from its cold handler, after the call record: the direct frame of
/// a bytecode callee (the block comment above), else [`call()`]. Gives the result and sets
/// `cx.out_fp`/`cx.out_pc` as [`call()`] does.
///
/// # Safety
/// `pc` is the `CallWithSpread` instruction (or its prefix) of verified code in the live top frame
/// `fp`, and no scratch Values lie above that frame.
#[inline(never)]
pub(crate) unsafe fn call_spread(cx: &mut Cx, fp: *mut u64, pc: *const u8) -> u64 {
    // SAFETY: caller contract: `pc` is a byte of verified code.
    let op = unsafe { *pc };
    // SAFETY: caller contract, and `pc` is the call at the scale of the arm.
    let pushed = unsafe {
        if op == CALL_WITH_SPREAD {
            push_spread::<crate::interp::dsl::S1>(cx, fp, pc)
        } else {
            op == ep9_bytecode::Opcode::Wide as u8 && push_spread_wide(cx, fp, pc)
        }
    };
    if pushed {
        return UNDEFINED;
    }
    call(cx, fp, pc, UNDEFINED)
}

/// [`push_spread`] of a `Wide` call (a function with more than 255 feedback slots).
///
/// # Safety
/// As [`push_spread`].
#[inline(never)]
unsafe fn push_spread_wide(cx: &mut Cx, fp: *mut u64, pc: *const u8) -> bool {
    // SAFETY: caller contract.
    unsafe { push_spread::<crate::interp::dsl::S2>(cx, fp, pc) }
}

/// The direct frame of the `CallWithSpread` at `pc` at operand scale `S`: true if it pushed the
/// callee's frame (then `cx.out_fp`/`cx.out_pc` are the callee's start). False: no state changed
/// (it may have written slots above the top frame, where no GC scan and no reader looks). Not a GC
/// point.
///
/// # Safety
/// As [`call_spread`]; `pc` is the call at scale `S` (its prefix, if `S` has one).
#[inline(always)]
unsafe fn push_spread<S: crate::interp::dsl::Scale>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
) -> bool {
    use crate::interp::dsl::{Operand, kind};
    use ep9_bytecode::Opcode as O;

    let at = |i: usize| pc.wrapping_add(S::PREFIX + 1 + i * S::SCALE.bytes());
    // SAFETY: operands 0 (Reg), 1 (RegList) and 2 (RegCount) of the verified instruction, each
    // `S::SCALE.bytes()` bytes (checked at compile time above).
    let (callee, first, count) = unsafe {
        (
            <kind::Reg as Operand>::read::<S>(at(0)).0,
            <kind::RegList as Operand>::read::<S>(at(1)).0,
            <kind::RegCount as Operand>::read::<S>(at(2)).0,
        )
    };
    // SAFETY: the callee register, or a list register below the count, of this verified
    // instruction, in the live frame `fp`.
    let rd = move |s: isize| unsafe { *fp.offset(s) };
    let callee = rd(callee);
    // The list: the receiver, `fixed` arguments, the spread operand.
    let Some(fixed) = count.checked_sub(2) else {
        return false;
    };
    // The last unit: `call` samples the callee for T1.
    if cx.budget <= 1 || !call::human_fast_paths(cx.rt()) {
        return false;
    }
    let Some(fi) = call::forward_target(cx, callee) else {
        return false;
    };
    let Some(list) = spread_store(rd(first + 1 + fixed as isize)) else {
        return false;
    };
    // The call that makes the callee's vector (`feedback::count_call`, a GC point) takes `call`.
    let no_vector = fi.feedback.get().is_null();
    if no_vector && fi.invocations.get() + 1 >= cx.feedback_threshold {
        return false;
    }
    let Some(this) = call::try_bind_this(fi, rd(first), cx.rt().global()) else {
        return false;
    };
    let Some(argc) = list.n.checked_add(fixed) else {
        return false;
    };
    // SAFETY: `frame_top(fp)` is the first free slot above the live top frame, and the reader
    // reads caller registers and the list, which one of them roots.
    let nfp = unsafe {
        call::push_frame(
            frame_top(fp),
            cx.stack_limit,
            fi,
            callee,
            this,
            argc,
            |i| {
                if i < fixed {
                    rd(first + 1 + i as isize)
                } else {
                    list.get(i - fixed)
                }
            },
            fp,
            pc.wrapping_add(O::CallWithSpread.info().size(S::SCALE)),
            object::function_context(callee),
            UNDEFINED,
        )
    };
    // A frame that does not fit: `call` throws the RangeError.
    let Some(nfp) = nfp else {
        return false;
    };
    if no_vector {
        fi.invocations.set(fi.invocations.get() + 1);
    }
    cx.budget -= 1;
    cx.out_fp = nfp;
    cx.out_pc = call::start_pc(fi).unwrap_or(fi.code);
    call::fast_hit!(37);
    #[cfg(test)]
    DIRECT_FRAMES.with(|h| h[0].set(h[0].get() + 1));
    true
}

/// The `Construct` (`SPREAD` false) or `ConstructWithSpread` (true) at `pc` from its cold handler,
/// with `acc` its new.target operand: the direct frames of a bytecode constructor or the host
/// construct (the block comment above), else [`call()`]. Gives the result and sets
/// `cx.out_fp`/`cx.out_pc` as [`call()`] does.
///
/// # Safety
/// `pc` is the instruction (or its prefix) of verified code in the live top frame `fp`, and no
/// scratch Values lie above that frame.
#[inline(never)]
pub(crate) unsafe fn construct<const SPREAD: bool>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    acc: u64,
) -> u64 {
    let op = if SPREAD {
        CONSTRUCT_WITH_SPREAD
    } else {
        CONSTRUCT
    };
    // SAFETY: caller contract: `pc` is a byte of verified code.
    if unsafe { *pc } == op && cx.budget > 0 && call::human_fast_paths(cx.rt()) {
        // SAFETY: caller contract, and the test above.
        let r = unsafe { construct_direct::<SPREAD>(cx, fp, pc, acc) };
        if let Some(r) = r {
            return match r {
                Ok(v) => v,
                Err(Throw) => error::unwind(cx, fp, pc),
            };
        }
    }
    call(cx, fp, pc, acc)
}

/// The `Construct` at `pc` of a constructor in Rust from its cold handler, with `acc` its new.target operand:
/// [`host_construct`], else [`call()`] (which polls and samples). Gives the result and sets
/// `cx.out_fp`/`cx.out_pc` as [`call()`] does.
///
/// # Safety
/// As [`construct`]; `callee` is the constructor of this `Construct`, a FUNCTION.
#[inline(never)]
pub(crate) unsafe fn construct_rust(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    acc: u64,
    callee: u64,
) -> u64 {
    // SAFETY: caller contract: `pc` is a byte of verified code.
    if unsafe { *pc } == CONSTRUCT && cx.budget > 1 {
        enter(cx, fp, pc);
        // SAFETY: caller contract, and `pc` is a `Construct`.
        match unsafe { host_construct(cx, fp, pc, acc, callee) } {
            Some(Ok(v)) => return v,
            Some(Err(Throw)) => return error::unwind(cx, fp, pc),
            None => {}
        }
    }
    call(cx, fp, pc, acc)
}

/// The body of [`construct`]. `None`: no state changed but the published frame, and the caller
/// takes [`call()`].
///
/// # Safety
/// As [`construct`]; `pc` is the instruction with no prefix.
#[inline(always)]
unsafe fn construct_direct<const SPREAD: bool>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    acc: u64,
) -> Option<Res<u64>> {
    use crate::interp::dsl::R;
    use ep9_bytecode::{Opcode as O, OperandScale};

    // SAFETY: operand `i` of the instruction at `pc` (every operand is one byte at single scale,
    // checked at compile time above); the verifier checked that it lies in the code.
    let byte = |i: usize| unsafe { *pc.add(1 + i) };
    // SAFETY: the constructor register, or a list register below the count, of this verified
    // instruction, in the live frame `fp`.
    let rd = move |s: isize| unsafe { *fp.offset(s) };
    let called = rd(R::from_operand(i32::from(byte(0) as i8)).0);
    if !object::is_function(called) {
        if !SPREAD && bound_function(called) {
            // SAFETY: caller contract, and `pc` is a `Construct` of a bound function.
            return unsafe { construct_bound(cx, fp, pc, called, acc) };
        }
        return None;
    }
    let mut fi = object::function_info(called);
    let mut callee = called;
    // PAST-DEFAULTS ([`construct`] tested the switch of the fast paths).
    if fi.is_default_derived()
        && let Some(past) = construct_ic::past_defaults(called, cx.realm)
    {
        (callee, fi) = past;
        call::fast_hit!(42);
    } else if cx.budget == 1 {
        // The last unit: `call` samples the constructor for T1.
        return None;
    }
    if !fi.is_constructor() {
        return None;
    }
    // new.target, as in `do_call`: the accumulator if it is a constructor, else the callee.
    let new_target = if acc == called || !object::is_constructor(acc) {
        called
    } else {
        acc
    };
    // A register list holds locals only, so the list operand is the slot offset itself.
    let first = isize::from(byte(1) as i8);
    let count = u32::from(byte(2));
    let from = fp.wrapping_offset(first);
    let args = if SPREAD {
        let fixed = count.checked_sub(1)?;
        ConstructArgs {
            from,
            fixed,
            list: spread_store(rd(first + fixed as isize))?,
        }
    } else {
        ConstructArgs {
            from,
            fixed: count,
            list: SpreadStore::EMPTY,
        }
    };
    args.list.n.checked_add(args.fixed)?; // the number of arguments
    let next = pc.wrapping_add(O::Construct.info().size(OperandScale::Single));
    let slot = u32::from(byte(3));
    let site = || feedback::vector(super::info(fp)).filter(|&v| slot < feedback::slot_count(v));
    if fi.host.is_some() {
        enter(cx, fp, pc);
        // The site of a class counts, as with a frame for the class; that of a host constructor does not.
        if called != callee
            && let Some(v) = site()
        {
            construct_ic::count_site(cx.rt(), v, slot, called);
        }
        // SAFETY: caller contract; `args` are the operands of this instruction.
        return Some(unsafe { construct_host(cx, fp, next, called, callee, new_target, args) });
    }
    if !enters(called, callee, fi)
        || object::function_realm(callee) != cx.realm
        || !has_plain_prototype(new_target)
    {
        return None;
    }
    if fi.is_default_fields() {
        // SAFETY: caller contract; the rest is from this instruction.
        let r = unsafe {
            default_fields::<SPREAD>(cx, fp, pc, next, (called, callee), new_target, args)
        };
        if r.is_some() {
            return r;
        }
    }
    enter(cx, fp, pc);
    if cx.budget == 1 {
        // The last unit: the sample of the constructor that starts after the default ones.
        crate::tier::sample_with_vector(cx.rt(), fi, crate::tier::callee_reason(fp, fi));
    }
    // GC points from here to the frame pushes, and no JS: the callee, the arguments and the spread
    // operand are in caller registers, new.target and `this` in Rust locals.
    feedback::count_call(cx.rt(), cx.feedback_threshold, fi);
    let this = if fi.is_derived() {
        HOLE
    } else {
        // (A `Construct` comes here when the handler body found no first shape, or no room for the object.)
        let r = if SPREAD {
            new_receiver(cx, callee, new_target)
        } else {
            call::construct_receiver(cx, callee, new_target)
        };
        match r {
            Ok(t) => t,
            Err(Throw) => return Some(Err(Throw)),
        }
    };
    // (After `count_call`, which can make the vector of the caller too: `new F` in F.)
    if let Some(v) = site() {
        record_construct::<SPREAD>(cx, fp, (v, slot), (called, callee), new_target, this, next);
    }
    Some(push_construct(
        cx, fp, next, called, callee, fi, new_target, this, args,
    ))
}

/// The `Construct` at `pc` of a usual kind ([`construct_ic::is_usual`]: `new F(...)` at a site with the
/// handler of `F`, or `super(...)` of a base constructor) whose object the handler body could not make: there
/// is no room in the TLAB, or the table FIRST-SHAPE has no entry for `F` and a place for one. It makes the
/// object from the heap and pushes the 2 frames, as the handler body does; the site has its record already,
/// and one with no handler counts. Anything else goes to [`construct`]: the last budget unit, a constructor
/// that gets its vector now, a full VM stack, a changed `prototype`, a prefixed instruction. Gives what
/// [`call()`] gives.
///
/// A function of its own, so that a GC of the allocation finds a small native stack: the scan of the stack
/// takes each word for a possible cell, and the unused slots of a large frame (as that of [`construct`])
/// have words of older calls. In a recursion that builds a tree, such a word kept a dead tree alive. GC point.
///
/// # Safety
/// As [`construct`]; `f` is the constructor of this `Construct`, a FUNCTION, and `is_usual` is true for it.
#[inline(never)]
pub(crate) unsafe fn construct_usual(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    acc: u64,
    f: u64,
) -> u64 {
    // SAFETY: caller contract.
    if unsafe { usual_frames(cx, fp, pc, acc, f) } {
        return UNDEFINED;
    }
    // SAFETY: caller contract.
    unsafe { construct::<false>(cx, fp, pc, acc) }
}

/// The body of [`construct_usual`]. False: nothing changed.
///
/// # Safety
/// As [`construct_usual`].
#[inline(always)]
unsafe fn usual_frames(cx: &mut Cx, fp: *mut u64, pc: *const u8, new_target: u64, f: u64) -> bool {
    use crate::interp::dsl::R;
    use ep9_bytecode::{Opcode as O, OperandScale};

    // SAFETY: caller contract: `pc` is a byte of verified code.
    if unsafe { *pc } != CONSTRUCT || cx.budget <= 1 {
        return false;
    }
    // SAFETY: operand `i` of this verified instruction, one byte at single scale.
    let byte = |i: usize| unsafe { *pc.add(1 + i) };
    // SAFETY: the constructor register of this instruction, in the live frame `fp`.
    debug_assert!(unsafe { *fp.offset(R::from_operand(i32::from(byte(0) as i8)).0) } == f);
    let Some(v) = feedback::vector(super::info(fp)) else {
        return false;
    };
    let slot = u32::from(byte(3));
    let record = feedback::value(v, slot);
    let Some(first) = construct_ic::usual_shape(cx.rt(), f, new_target, record) else {
        return false;
    };
    let fi = object::function_info(f);
    let no_vector = fi.feedback.get().is_null();
    if object::function_realm(f) != cx.realm
        || !fi.is_constructor()
        || !runs_bytecode(fi)
        || (no_vector && fi.invocations.get() + 1 >= cx.feedback_threshold)
    {
        return false;
    }
    let argc = u32::from(byte(2));
    let stub = frame_top(fp).wrapping_add(construct_ic::STUB_SLOTS);
    if call::call_frame_fp(stub, cx.stack_limit, fi, argc).is_none() {
        return false;
    }
    enter(cx, fp, pc);
    construct_ic::count_up(v, slot, record); // (nothing for a handler)
    // GC point: `f` and the arguments are in registers of the frame, new.target and the shape in Rust locals.
    let this = first.object(cx.rt(), new_target);
    if no_vector {
        fi.invocations.set(fi.invocations.get() + 1);
    }
    let from = fp.wrapping_offset(isize::from(byte(1) as i8));
    let next = pc.wrapping_add(O::Construct.info().size(OperandScale::Single));
    // SAFETY: a register of the list operand below its count, in the live frame `fp`.
    let arg = |i: u32| unsafe { *from.add(i as usize) };
    // (The frames fit, so there is no error.)
    push_construct_at(cx, fp, next, (f, f, fi), new_target, this, argc, arg).is_ok()
}

/// True if `f` is a FUNCTION with code of its own: no host function, and no bound function or Proxy.
#[inline(always)]
fn has_bytecode(f: u64) -> bool {
    object::is_function(f) && object::function_info(f).host.is_none()
}

/// True if [`push_construct_at`] can run the constructor `callee` (`fi`) for a construct of `called`: T0 has
/// a start for it, or it comes after default constructors (PAST-DEFAULTS) and has form N code
/// ([`past_native`]). (With no default constructor before it, form N code runs in [`construct_native_cold`].)
#[inline(always)]
fn enters(called: u64, callee: u64, fi: &FunctionInfo) -> bool {
    runs_bytecode(fi)
        || (called != callee && crate::native::native_construct_callee(callee).is_some())
}

/// The constructor that runs for Construct(`target`, .., `new_target`) from bytecode, with its info, if its
/// frame can go right above the frame of the construct: `target`, a FUNCTION with code, or the one after
/// its default constructors (PAST-DEFAULTS). `None`: no constructor, one of another realm or that does not
/// run here ([`enters`]), a class with fields and a default constructor, or a `prototype` whose read can run
/// JS. Not a GC point.
#[inline(always)]
fn constructor_of<'a>(cx: &Cx, target: u64, new_target: u64) -> Option<(u64, &'a FunctionInfo)> {
    // A class can push its own frame if the one after it cannot: its code does the rest.
    let pushes = |f: u64, fi: &FunctionInfo| {
        fi.is_constructor()
            && enters(target, f, fi)
            && !fi.is_default_fields()
            && object::function_realm(f) == cx.realm
    };
    let fi = object::function_info(target);
    let run = if fi.is_default_derived() {
        construct_ic::past_defaults(target, cx.realm).filter(|&(f, fi)| pushes(f, fi))
    } else {
        None
    };
    let (f, fi) = run.unwrap_or((target, fi));
    (pushes(f, fi) && has_plain_prototype(new_target)).then_some((f, fi))
}

/// The receiver for the constructor `callee` ([`constructor_of`]), after its count and, for the last budget
/// unit, its sample for T1. The caller has published `fp`. GC point.
#[inline(always)]
fn receiver_for(
    cx: &mut Cx,
    fp: *mut u64,
    (callee, fi): (u64, &FunctionInfo),
    new_target: u64,
) -> Res<u64> {
    // T1: the last unit samples the constructor (`call` sampled a host function).
    if cx.budget == 1 {
        crate::tier::sample_with_vector(cx.rt(), fi, crate::tier::callee_reason(fp, fi));
    }
    feedback::count_call(cx.rt(), cx.feedback_threshold, fi);
    if fi.is_derived() {
        return Ok(HOLE);
    }
    new_receiver(cx, callee, new_target)
}

/// `new B(...args)` for a bound function `B` (§10.4.1.2) whose target is a FUNCTION ([`bound_function`]): the
/// frames of Construct(target, boundArgs ++ args, new.target), or the host call of a target in Rust, where a
/// new.target `B` counts as its target. The site counts for a target with code, as in `do_call`. `None`, with
/// no state changed: no constructor, [`constructor_of`] refuses the target, or the last budget units. GC
/// point.
///
/// # Safety
/// As [`construct_direct`]; `pc` is a `Construct` (one byte per operand) of the bound function `called`.
#[inline(never)]
unsafe fn construct_bound(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    called: u64,
    acc: u64,
) -> Option<Res<u64>> {
    let target = bound::target(called);
    // As in `do_call`, a new.target that is no constructor stands for the callee.
    let new_target = if acc == called || !object::is_constructor(acc) {
        target
    } else {
        acc
    };
    // The unit of `bound::unwrap`.
    if cx.budget <= 2 {
        return None;
    }
    let info = object::function_info(target);
    let run = match info.host {
        Some(h) if info.is_constructor() => Err(h),
        Some(_) => return None,
        None => Ok(constructor_of(cx, target, new_target)?),
    };
    // SAFETY: caller contract: operand `i` of this verified instruction.
    let byte = |i: usize| unsafe { *pc.add(1 + i) };
    let (from, argc, n) = (
        fp.wrapping_offset(isize::from(byte(1) as i8)),
        u32::from(byte(2)),
        bound::bound_len(called),
    );
    let count = argc.checked_add(n)?;
    // SAFETY: a list register below the count, in the live frame `fp`.
    let arg = |i: u32| unsafe { *from.add(i as usize) };
    let at = |i: u32| {
        if i < n {
            bound::bound_arg(called, i)
        } else {
            arg(i - n)
        }
    };
    enter(cx, fp, pc);
    call::fast_hit!(44);
    cx.budget -= 1;
    let next = pc.wrapping_add(
        ep9_bytecode::Opcode::Construct
            .info()
            .size(ep9_bytecode::OperandScale::Single),
    );
    let (callee, fi) = match run {
        Ok(run) => run,
        Err(h) => {
            let r = call::call_host_from_bytecode(
                cx, target, info, h, UNDEFINED, count, at, new_target, fp, next,
            );
            if r.is_ok() {
                (cx.out_fp, cx.out_pc) = (fp, next);
            }
            return Some(r);
        }
    };
    let this = match receiver_for(cx, fp, (callee, fi), new_target) {
        Ok(t) => t,
        Err(Throw) => return Some(Err(Throw)),
    };
    let slot = u32::from(byte(3));
    if let Some(v) = feedback::vector(super::info(fp)).filter(|&v| slot < feedback::slot_count(v)) {
        construct_ic::count_site(cx.rt(), v, slot, called);
    }
    let run = (target, callee, fi);
    Some(push_construct_at(
        cx, fp, next, run, new_target, this, count, at,
    ))
}

/// True if [`reflect_construct`] may take a call of `callee`, a function `Reflect.construct`, with the target
/// `target`: the first tests of it, for the callers. A constructor in Rust, a bound function and a Proxy cost
/// no more than this. The function is the one of the realm of the caller: §10.2.2 step 13 throws a
/// TypeError of the realm of `Reflect.construct`, and with no frame of it the realm is the one of the caller.
#[inline(always)]
fn reflects(cx: &Cx, callee: u64, target: u64) -> bool {
    has_bytecode(target) && object::function_realm(callee) == cx.realm
}

/// `Reflect.construct(target, list, newTarget)` (§28.1.2) from bytecode with the `argc` arguments that
/// `arg` reads (2 or more; [`reflects`]): the frames of Construct(target, args, newTarget), with no host frame,
/// no copy of the list and no nested run, as [`forward`] does for `apply`. The arguments go from the list
/// into the frame: `call::forward_list` takes only a list whose reads run no JS. (An error stack has no host
/// frame.)
///
/// `None`, with no state changed but the published frame: the builtin takes its steps: a target or a
/// new.target that is no constructor (its TypeErrors), another list, what [`constructor_of`] refuses, and a
/// budget that is used up. GC point.
#[inline(never)]
fn reflect_construct(
    cx: &mut Cx,
    fp: *mut u64,
    next: *const u8,
    argc: u32,
    arg: impl Fn(u32) -> u64,
) -> Option<Res<u64>> {
    let (target, list) = (arg(0), arg(1));
    let new_target = if argc > 2 { arg(2) } else { target };
    if cx.budget <= 0 || !object::is_object(list) {
        return None;
    }
    // (It tests that new.target is a bytecode function; that function may be no constructor.)
    let (callee, fi) = constructor_of(cx, target, new_target)?;
    if !object::is_constructor(new_target) {
        return None;
    }
    let args = call::forward_list(cx, list)?;
    call::fast_hit!(45);
    let this = match receiver_for(cx, fp, (callee, fi), new_target) {
        Ok(t) => t,
        Err(Throw) => return Some(Err(Throw)),
    };
    let run = (target, callee, fi);
    Some(match args {
        ForwardList::Arguments(src, n) => {
            push_construct_at(cx, fp, next, run, new_target, this, n, |i| src.get(i))
        }
        ForwardList::Array(n) => push_construct_at(cx, fp, next, run, new_target, this, n, |i| {
            object::array_get(list, i).unwrap_or(UNDEFINED)
        }),
    })
}

/// `call::construct_receiver` of the bytecode constructor `callee`, with its usual case in line: the first
/// shape of `new_target` is known and the TLAB has room. GC point.
#[inline(always)]
fn new_receiver(cx: &mut Cx, callee: u64, new_target: u64) -> Res<u64> {
    let rt = cx.rt();
    // (No closure: LLVM kept one out of line.)
    if let Some(first) = rt.first_shapes.get(rt, new_target)
        && let Some(this) = first.receiver(rt, callee)
    {
        return Ok(this);
    }
    call::construct_receiver(cx, callee, new_target)
}

/// The operands of a construct that its frame gets as arguments: `fixed` registers from `from` on, then
/// the elements of a spread operand.
#[derive(Clone, Copy)]
struct ConstructArgs {
    from: *const u64,
    fixed: u32,
    list: SpreadStore,
}

impl ConstructArgs {
    /// Argument `i`.
    ///
    /// # Safety
    /// The frame with the operands is live, and `i` is below the number of arguments.
    #[inline(always)]
    unsafe fn get(self, i: u32) -> u64 {
        if i < self.fixed {
            // SAFETY: caller contract: a register of the list operand.
            unsafe { *self.from.add(i as usize) }
        } else {
            self.list.get(i - self.fixed)
        }
    }
}

/// The end of [`construct_direct`]: the stub frame and the frame of the constructor `callee` (`fi`),
/// and one budget unit, also when the frames do not fit (R3-2). Not a GC point but for that RangeError.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn push_construct(
    cx: &mut Cx,
    fp: *mut u64,
    next: *const u8,
    called: u64,
    callee: u64,
    fi: &FunctionInfo,
    new_target: u64,
    this: u64,
    args: ConstructArgs,
) -> Res<u64> {
    #[cfg(test)]
    DIRECT_FRAMES.with(|h| h[1].set(h[1].get() + 1));
    let argc = args.fixed + args.list.n;
    // SAFETY: a register of the caller, or an element of the list, which one of them roots.
    let arg = |i| unsafe { args.get(i) };
    push_construct_at(
        cx,
        fp,
        next,
        (called, callee, fi),
        new_target,
        this,
        argc,
        arg,
    )
}

/// [`push_construct`] with `argc` arguments that `arg` reads. A constructor with form N code runs to its end
/// ([`past_native`]).
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn push_construct_at(
    cx: &mut Cx,
    fp: *mut u64,
    next: *const u8,
    (called, callee, fi): (u64, u64, &FunctionInfo),
    new_target: u64,
    this: u64,
    argc: u32,
    arg: impl Fn(u32) -> u64,
) -> Res<u64> {
    if called != callee && !runs_bytecode(fi) {
        let run = (called, callee, fi);
        return past_native(cx, fp, next, run, new_target, this, argc, arg);
    }
    cx.budget -= 1;
    let stub = frame_top(fp).wrapping_add(construct_ic::STUB_SLOTS);
    let Some(nfp) = call::call_frame_fp(stub, cx.stack_limit, fi, argc) else {
        return stack_overflow(cx);
    };
    // SAFETY: the 2 frames lie right above the live top frame `fp` (bytecode runs with no scratch area)
    // and below the stack limit (the size test); the reader reads Values that the caller keeps rooted;
    // `this` is a new object or the hole.
    unsafe {
        construct_ic::write_construct_frames(
            construct_ic::ConstructFrames {
                caller_fp: fp,
                next_pc: next,
                stub_info: &cx.rt().construct_stub,
                stub,
                fp: nfp,
                fi,
                called,
                ctor: callee,
                new_target,
                this,
                context: object::function_context(callee),
            },
            argc,
            arg,
        );
    }
    cx.out_fp = nfp;
    cx.out_pc = call::start_pc(fi).unwrap_or(fi.code);
    Ok(UNDEFINED)
}

/// [`push_construct_at`] for the constructor `callee` (`fi`) with form N code after the default constructors of
/// `called`: the stub frame, which has the line of `called` in a stack text, then the native entry above it, as in
/// [`construct_native_cold`]. So a construct takes the units and makes the records of T0 in form N too. The
/// receiver is made, and the construct counted. JS runs. GC point.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn past_native(
    cx: &mut Cx,
    fp: *mut u64,
    next: *const u8,
    (called, callee, fi): (u64, u64, &FunctionInfo),
    new_target: u64,
    this: u64,
    argc: u32,
    arg: impl Fn(u32) -> u64,
) -> Res<u64> {
    // SAFETY: `fp` is the live top frame; `this` is a new object or the hole.
    let stub = unsafe { call::push_construct_stub(cx, fp, this, called, next) };
    let Some(stub) = stub else {
        cx.budget -= 1; // R3-2, as in `do_call`
        return stack_overflow(cx);
    };
    // SAFETY: `stub` is the new top frame, the frame of the constructor goes right above it, and `arg` reads
    // Values that the caller keeps rooted. [`enters`] tested the native code of `callee`.
    let r = unsafe {
        crate::native::enter_native_with(
            cx,
            frame_top(stub),
            stub,
            CONSTRUCT_RETURN_STUB.as_ptr(),
            callee,
            fi,
            this,
            argc,
            arg,
            new_target,
            false,
        )
    };
    // As in [`construct_native_cold`], also after a throw.
    cx.out_fp = fp;
    cx.out_pc = next;
    let r = r.and_then(|r| {
        if object::is_object(r) {
            return Ok(r);
        }
        if this != HOLE {
            return Ok(this);
        }
        // (The stub frame is on top while the error is made, as in `interp::derived_construct_error`.)
        let (kind, msg) = crate::interp::derived_result_error(r);
        Err(error::throw_error(cx, kind, msg))
    });
    cx.rt().stack().set_fp(fp);
    r
}

/// The most classes with instance fields that [`default_fields`] takes at once.
const FIELD_CLASSES: usize = 6;

/// The construct at `pc` of a class with instance fields and a default constructor: the frames that the
/// steps of that constructor make, with no rest array and no spread.
///
/// ```text
/// class B extends A { x = f() }     new B(1, 2)
///
///   frame of the caller
///   stub frame, frame of B          at the return of its `super(...)`: AFTER_SUPER
///   stub frame, frame of A          at its start, with the arguments 1, 2 of the caller
/// ```
///
/// The code of B up to its `super(...)` reads the `[[Prototype]]` of B, tests that it is a constructor
/// and copies the arguments: no program sees that these steps have no bytecode here. The frame of B
/// stays: its stack text and its initializer are those of the bytecode. The parent can be such a class
/// too, and default constructors without fields are passed (PAST-DEFAULTS).
///
/// `None`: no frame pushed (a chain that ends at no constructor, a full VM stack, another realm, the last
/// budget units, a `prototype` whose read can run JS), and the caller goes on with the usual steps.
/// GC point.
///
/// # Safety
/// As [`construct_direct`]; `next` is the pc after the construct, `called` its constructor, `callee` the
/// one that runs, `args` its operands.
#[inline(never)]
unsafe fn default_fields<const SPREAD: bool>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    next: *const u8,
    (called, callee): (u64, u64),
    new_target: u64,
    args: ConstructArgs,
) -> Option<Res<u64>> {
    // The classes with fields: (the constructor of the construct, the one that runs).
    let mut classes = [(0, 0); FIELD_CLASSES];
    let mut n = 0;
    let (mut c, mut f) = (called, callee);
    let fi = loop {
        let fi = object::function_info(f);
        if !fi.is_default_fields() {
            break fi;
        }
        if !runs_bytecode(fi) || object::function_realm(f) != cx.realm {
            return None;
        }
        *classes.get_mut(n)? = (c, f);
        n += 1;
        c = crate::shape::proto(crate::shape::shape_of(f));
        if !object::is_function(c) {
            return None;
        }
        f = c;
        if object::function_info(c).is_default_derived()
            && let Some((run, _)) = construct_ic::past_defaults(c, cx.realm)
        {
            f = run;
        }
    };
    let host = fi.host.is_some();
    if !fi.is_constructor()
        || !(host || (runs_bytecode(fi) && object::function_realm(f) == cx.realm))
        || !has_plain_prototype(new_target)
        || cx.budget <= n as i64 + 1
    {
        return None;
    }
    enter(cx, fp, pc);
    // GC points up to the frames, and no JS: the first class and the arguments are in caller registers,
    // each other class is the [[Prototype]] of one before it.
    let this = if host || fi.is_derived() {
        HOLE
    } else {
        match new_receiver(cx, f, new_target) {
            Ok(t) => t,
            Err(Throw) => return Some(Err(Throw)),
        }
    };
    let rt = cx.rt();
    if !host {
        feedback::count_call(rt, cx.feedback_threshold, fi);
    }
    let classes = &classes[..n];
    for &(_, f) in classes {
        feedback::count_call(rt, cx.feedback_threshold, object::function_info(f));
    }
    // The frames. They do not count until one of them is the top frame.
    let (mut top, mut ret) = (fp, next);
    for (k, &(called, ctor)) in classes.iter().enumerate() {
        let fi = object::function_info(ctor);
        let stub = frame_top(top).wrapping_add(construct_ic::STUB_SLOTS);
        let nfp = call::call_frame_fp(stub, cx.stack_limit, fi, 0)?;
        // SAFETY: as in [`push_construct`]; no argument. (The code after `super(...)` reads none.)
        // Register 0 of a frame of [`construct_ic::DEFAULT_FIELDS_CODE`] is the parent.
        unsafe {
            construct_ic::write_construct_frames(
                construct_ic::ConstructFrames {
                    caller_fp: top,
                    next_pc: ret,
                    stub_info: &rt.construct_stub,
                    stub,
                    fp: nfp,
                    fi,
                    called,
                    ctor,
                    new_target,
                    this: HOLE,
                    context: object::function_context(ctor),
                },
                0,
                |_| UNDEFINED,
            );
            *nfp = classes.get(k + 1).map_or(c, |next| next.0);
        }
        (top, ret) = (nfp, fi.code.wrapping_add(construct_ic::AFTER_SUPER));
    }
    if !host {
        let stub = frame_top(top).wrapping_add(construct_ic::STUB_SLOTS);
        let argc = args.fixed + args.list.n;
        call::call_frame_fp(stub, cx.stack_limit, fi, argc)?;
    }
    call::fast_hit!(43);
    // Nothing fails to fit now. The records of the sites, as the usual steps make them.
    // SAFETY: operand 3 of the construct at `pc`: a byte of verified code.
    let slot = u32::from(unsafe { *pc.add(4) });
    if let Some(v) = feedback::vector(super::info(fp)).filter(|&v| slot < feedback::slot_count(v)) {
        record_construct::<SPREAD>(cx, fp, (v, slot), (called, callee), new_target, HOLE, next);
    }
    for (k, &(_, class)) in classes.iter().enumerate() {
        let parent = classes.get(k + 1).map_or(c, |next| next.0);
        // (The `super(...)` of a constructor in Rust does not count.)
        if let Some(v) = feedback::vector(object::function_info(class))
            && has_bytecode(parent)
        {
            construct_ic::count_site(cx.rt(), v, construct_ic::SUPER_SLOT, parent);
        }
    }
    cx.budget -= n as i64;
    if !host {
        return Some(push_construct(
            cx, top, ret, c, f, fi, new_target, this, args,
        ));
    }
    let at = ret.wrapping_sub(construct_ic::AFTER_SUPER - construct_ic::SUPER_CALL);
    enter(cx, top, at);
    // SAFETY: `top` is the frame of the last class, at its `super(...)`; `f` is a host constructor.
    let r = unsafe { construct_host(cx, top, ret, c, f, new_target, args) };
    if r.is_err() {
        // The frames of the classes have no handler: the error goes on at the construct.
        cx.rt().stack().set_fp(fp);
    }
    Some(r)
}

/// The host constructor `callee` for a construct with a spread operand, or one that passed default
/// constructors (PAST-DEFAULTS): the host call of `do_call`, with the arguments from the registers and
/// the list. After default constructors a stub frame lies below the host frame, so the stack text can
/// have the line of `called`.
///
/// # Safety
/// As [`construct_direct`], for the live top frame `fp` that constructs; `next` is the pc after the
/// construct, `args` are its operands, and `callee` is a host FUNCTION with `[[Construct]]`.
#[inline(never)]
unsafe fn construct_host(
    cx: &mut Cx,
    fp: *mut u64,
    next: *const u8,
    called: u64,
    callee: u64,
    new_target: u64,
    args: ConstructArgs,
) -> Res<u64> {
    let fi = object::function_info(callee);
    let h = fi.host.expect("a host function");
    let (caller, ret) = if called == callee {
        (fp, next)
    } else {
        // SAFETY: `fp` is the live top frame; the hole is valid Value bits.
        let stub = unsafe { call::push_construct_stub(cx, fp, HOLE, called, next) };
        let Some(stub) = stub else {
            return stack_overflow(cx);
        };
        (stub, CONSTRUCT_RETURN_STUB.as_ptr())
    };
    let argc = args.fixed + args.list.n;
    // SAFETY: caller contract. The host frame takes the arguments before anything else runs.
    let arg = |i| unsafe { args.get(i) };
    let r = call::call_host_from_bytecode(
        cx, callee, fi, h, UNDEFINED, argc, arg, new_target, caller, ret,
    );
    cx.rt().stack().set_fp(fp);
    if r.is_ok() {
        cx.out_fp = fp;
        cx.out_pc = next;
    }
    r
}

/// True if the read of `prototype` of the constructor `new_target` runs no JS: a bytecode
/// constructor has an own data property `prototype` (or a lazy one, made by the read), and no
/// program can delete it or make an accessor of it (it is not configurable). Any other constructor
/// (a Proxy, a bound function, a host function) may run a trap or a getter. Not a GC point.
#[inline(always)]
fn has_plain_prototype(new_target: u64) -> bool {
    object::is_function(new_target) && object::function_info(new_target).is_bytecode()
}

/// A new list cell of the values `args`: who keeps the cell in a stack slot keeps them alive. GC
/// point: the caller's registers and what they reach still root each value.
#[cold]
#[inline(never)]
fn args_list(rt: &Runtime, args: &[u64]) -> u64 {
    let list = object::new_list(rt, args.len(), UNDEFINED);
    for (i, &v) in args.iter().enumerate() {
        // The newest cell: no barrier.
        object::init(object::cell(list), object::elems::DATA + 8 * i, v);
    }
    list
}

/// The construct-site hook of `do_call` (`construct_ic::miss`) for the Call slot `slot` of the vector `v`
/// of the function of `fp`. `called` is the constructor of the instruction, `callee` the one that runs
/// (PAST-DEFAULTS). A site that stays "monomorphic, not cached" (a spread, a derived constructor, or a
/// new.target that is not the callee, with this callee in the key and an int32 count) or megamorphic
/// only counts, as `miss` does for it. GC point (a new handler of `miss`).
#[inline(always)]
fn record_construct<const SPREAD: bool>(
    cx: &mut Cx,
    fp: *mut u64,
    (v, slot): (u64, u32),
    (called, callee): (u64, u64),
    new_target: u64,
    this: u64,
    next_pc: *const u8,
) {
    let key = feedback::key(v, slot);
    let value = feedback::value(v, slot);
    let counts = SPREAD || new_target != called || called != callee || this == HOLE;
    if (key == HOLE || (counts && key == called)) && !crate::kinds::is_cell_bits(value) {
        feedback::set_count(v, slot, construct_ic::next_count(value));
        return;
    }
    let site = CallSite {
        callee: called,
        this: UNDEFINED,
        args: ArgBuf::new(),
        next_pc,
        construct: true,
        spread: SPREAD,
        slot,
    };
    construct_ic::miss(cx, fp, &site, callee, new_target, this);
}

#[cfg(test)]
std::thread_local! {
    /// Tests: the frames that [`push_spread`] (0) and [`construct_direct`] (1) pushed.
    pub(crate) static DIRECT_FRAMES: [core::cell::Cell<u32>; 2] =
        const { [const { core::cell::Cell::new(0) }; 2] };
}
