//! The native entry (Spike B, D21): in every build since M7-P3 A2-ENTRY (C-10, no `jit`); the
//! spike API stays behind `spike-native` (dep-guards check 11). Owners: P2-SPIKE-B, A2-ENTRY.
//!
//! ```text
//! T0 call or construct (slow/call.rs) --FUNCTION, not host, not class ctor, Baseline /
//!   AotBaseline slot, no spread--> enter_native (construct: enter_native_with): push_frame,
//!   publish fp --> slot entry (cx, fp) through extern "C" (aarch64) / extern "sysv64" (x86-64)
//!   --> acc bits, or 0 = exception pending --> T0 continues at the next pc, or unwinds
//!
//! native code --> cx.runtime_table (RUNTIME_TABLE) --> poll, call_any, add, inc, compare,
//!   stack_overflow, throw: (cx, fp, bytecode offset, values..) -> acc bits or 0
//! call_any --> native callee: enter_native (as above, nested)
//!          --> T0 or host callee, bound function, construct: call::call_with / construct_with
//! ```
//!
//! | Rule | Why |
//! |---|---|
//! | Native frames are canonical VM frames (H14) on the VM stack; the return pc is the bytecode pc after the call | stack traces, the GC root scan and the T0 code see one frame format (D21 placement (a): VM register stack + native control stack) |
//! | Entry and table ABIs: `extern "C"` (aarch64), `extern "sysv64"` (x86-64, every OS), never `-unwind` | a panic cannot unwind through native frames: it aborts at the table function's boundary (H23) |
//! | An exception is the result 0 (the pending exception is in the runtime) | native frames have no handlers in the spike; T0 unwinds from the caller's call instruction |
//! | Every table function records the state first (`Runtime::enter`): publishes `fp` and saves the bytecode offset in the frame's offset slot | GC root scan, stack traces, nested calls start above the native frame |
//! | Table functions take a bytecode offset, not a pc | the same code works for JIT code and for unit text (no relocation of bytecode addresses) |
//! | Native code records feedback only through table entries: the allocation site and the clone widening through the recording entries `alloc_site` and `clone_widen`, which take the site in (M8-P2 A2-CUT, MC-w20-4 (3)); T1 code also through `record_call` and `poll_loop` (the site that the instruction at `off` names) and through the T0 code of the instruction at `off`, its record included, that the step entries `step1`, `family_number` and `family_access` and the construct entry `construct` run (T1 S4b PR 4a, the T1 entries PR). It never counts its own calls; its caller counts (M8-PLAN-D26): `slow::call` before its native arms (`call_native_cold`, `construct_native_cold`), and a Rust entry through `call::call_function_object` at the pushed frame (`enter_from_rust_with`, as `slow::count_entry`). A `call_any` call (not a construct: that one takes `call::construct_with`, the counted Rust entry) of a native callee (unit to unit; decided with the A3 writer) and the spike-native entries count nothing | the spike JIT records no feedback (plan-v3 §5 P2-SPIKE-B); a unit function gets its vector at the T0 moments of its bytecode (H32-Q5 (2); M-R9, doc 13) |
//! | The T0 entry checks no native stack limit | the native prologue compares `Cx::native_limit` (H23-Q5); `call_any` checks it before every nested native or T0 entry, so T0↔native recursion ends in a catchable RangeError |
//!
//! Rust -> native: `call_from_rust` (P2-SPIKE-B, M2-P2-SPIKEB-RUSTENTRY) enters a
//! native-slotted function from Rust with an entry frame (return pc = the `Exit` stub), as
//! `call::call_function_object` does for T0. Since M7-P5 A2-RW (MC-w30-2) the general paths
//! enter native code too, nested: a call from Rust through `call::call_function_object` (for
//! example `Cx::call` or a builtin callback) and a T0 call that `call_fast` sends cold
//! (`slow::call`); since M8-P1 A2-CONSTRUCT also `[[Construct]]` of an ordinary function on both
//! paths (M8-PLAN-D25). `call_any` takes no spread call (BytecodeGen's spread array needs the
//! iterator path of `slow::call`). Async functions and sync and async generator functions get T1
//! code and unit code (a resume enters it, `call::run_resumed`), and no code of the spike ([`InstallError::Generator`]).
//!
//! Realms (H22-Q3): native code runs in its function's realm, as T0 code does. The T0 entries
//! (`native_entry`, `call_native`, `enter_b_cold`, `call_fast`) take a callee of the caller's
//! realm only. A native-slotted or (b) callee of another realm is entered nested from
//! `slow::call` ([`call_in_its_realm`]), and `call_any`, `call_from_rust` and [`run_b`]
//! switch too: `realm::enter_realm_of` before OrdinaryCallBindThis, `realm::leave` after the
//! return or throw.
#![cfg_attr(not(feature = "spike-native"), allow(dead_code, unused_imports))]
use core::ops::Range;

use ep9_bytecode::{Opcode, OperandScale};
use ep9_value::{Throw, Value};

use crate::call;
use crate::conv::{BinOp, Res};
use crate::dispatch::{CodeEntry, CodeRegistry, DispatchKind, RegistryError};
use crate::error::{FrameRef, not_implemented, stack_overflow, throw_error};
use crate::frame::{HEADER, HOLE, UNDEFINED, slot};
use crate::interp::slow::{self, CmpOp, PropOp, UnOp};
use crate::interp::{Cx, EXIT_STUB, stack_clear};
use crate::isolate::{Exception, Isolate};
use crate::object;
use crate::realm;
use crate::runtime::{ErrorKind, Runtime, val};
use crate::unit::FunctionInfo;

pub use crate::layout::{NativeCx, RuntimeTable};
// The types of the table entries, for `ep9_vm::RtFn0` and the rest (lib.rs).
#[allow(unused_imports)]
pub use crate::layout::{NativeEntry, RtCompareFn, RtFn0, RtFn1, RtFn2, RtFn3};

/// Defines functions with the native-code ABI (see `native_fn_types`).
macro_rules! native_fns {
    ($($(#[$m:meta])* $v:vis unsafe fn $name:ident($($a:ident: $t:ty),* $(,)?) -> u64 $body:block)*) => {$(
        $(#[$m])*
        #[cfg(target_arch = "x86_64")]
        $v unsafe extern "sysv64" fn $name($($a: $t),*) -> u64 $body
        $(#[$m])*
        #[cfg(not(target_arch = "x86_64"))]
        $v unsafe extern "C" fn $name($($a: $t),*) -> u64 $body
    )*};
}

/// The `op` codes of [`RuntimeTable::compare`].
pub mod cmp {
    /// `l < r` (TestLessThan).
    pub const LT: u32 = 0;
    /// `l > r` (TestGreaterThan).
    pub const GT: u32 = 1;
    /// `l <= r` (TestLessThanOrEqual).
    pub const LE: u32 = 2;
    /// `l >= r` (TestGreaterThanOrEqual).
    pub const GE: u32 = 3;
    /// `l == r` (TestEqual, IsLooselyEqual).
    pub const EQ: u32 = 4;
}

/// The one runtime table of the process; every isolate's `Cx::runtime_table` points at it.
pub(crate) static RUNTIME_TABLE: RuntimeTable = RuntimeTable {
    poll: rt_poll,
    call_any: rt_call_any,
    add: rt_add,
    inc: rt_inc,
    compare: rt_compare,
    stack_overflow: rt_stack_overflow,
    throw: rt_throw,
    unwind: rt_unwind,
    get_keyed: rt_get_keyed,
    set_keyed: rt_set_keyed,
    deopt: rt_deopt,
    load_global: rt_load_global,
    alloc_site: rt_alloc_site,
    clone_widen: rt_clone_widen,
    tail: RUNTIME_TABLE_TAIL,
};
#[cfg(feature = "spike-native")]
impl RuntimeTable {
    /// The entries in declaration order (name, byte offset, function type; 14 on: `TAIL_ENTRIES`),
    /// an append-only H13 index list (H13-Q3; `crates/ep9_vm/tests/golden/runtime-table.txt`).
    pub const ENTRIES: [(&'static str, usize, &'static str); ENTRY_COUNT] = with_tail([
        ("poll", layout::RT_POLL, "RtFn0"),
        ("call_any", layout::RT_CALL_ANY, "RtFn1"),
        ("add", layout::RT_ADD, "RtFn2"),
        ("inc", layout::RT_INC, "RtFn1"),
        ("compare", layout::RT_COMPARE, "RtCompareFn"),
        ("stack_overflow", layout::RT_STACK_OVERFLOW, "RtFn0"),
        ("throw", layout::RT_THROW, "RtFn1"),
        ("unwind", layout::RT_UNWIND, "RtFn0"),
        ("get_keyed", layout::RT_GET_KEYED, "RtFn2"),
        ("set_keyed", layout::RT_SET_KEYED, "RtFn3"),
        ("deopt", layout::RT_DEOPT, "RtFn2"),
        ("load_global", layout::RT_LOAD_GLOBAL, "RtFn0"),
        ("alloc_site", layout::RT_ALLOC_SITE, "RtFn2"),
        ("clone_widen", layout::RT_CLONE_WIDEN, "RtFn3"),
    ]);

    /// The one runtime table of the process (every isolate's `Cx::runtime_table` points at it).
    /// SP-UNIT's loader resolves the unit's runtime-table link cell to it (an external
    /// reference, H13), and its tests wrap its entries.
    pub fn process() -> &'static RuntimeTable {
        &RUNTIME_TABLE
    }
}
#[cfg(feature = "spike-native")]
impl NativeCx {
    /// The `Cx` of `iso` as native code gets it (the isolate register). Only native code and
    /// the table functions may use the pointer, and only while `iso` lives and runs nothing
    /// else.
    pub fn of(iso: &mut Isolate) -> *mut NativeCx {
        core::ptr::from_mut::<Cx>(&mut iso.cx).cast::<NativeCx>()
    }

    /// `Cx::unit_data` of `iso` (M3-P1 SP-UNIT, H35-Q9; [`layout::CX_UNIT_DATA`]).
    pub fn unit_data(iso: &Isolate) -> usize {
        iso.cx.unit_data
    }

    /// Sets `Cx::unit_data` of `iso` and returns the old value. The value is the address of
    /// the isolate's unit-data directory (or 0): unit code reads it on every entry, so it must
    /// stay valid while code of a unit it names can run in `iso`.
    pub fn set_unit_data(iso: &mut Isolate, directory: usize) -> usize {
        core::mem::replace(&mut iso.cx.unit_data, directory)
    }

    /// The current realm's intrinsic `id`: the link of a unit cell "intrinsic by stable index".
    pub fn intrinsic(iso: &Isolate, id: crate::IntrinsicId) -> Value {
        let realm = iso.rt.root(crate::runtime::Root::Realm); // H13; MC-w30-3; Codex r1 LAZYNS 2
        val(crate::realm::intrinsic_for_use(&iso.rt, realm, id)) // a lazy id installs: GC point
    }

    /// A new string with the text `s`: the value a unit link cell of kind "unit constant"
    /// resolves to. GC point. The result is not rooted: store it into a root (a unit link
    /// cell in a strong root range) before the next allocation.
    pub fn new_string(iso: &mut Isolate, s: &str) -> Value {
        val(crate::string::new_string(&iso.rt, s))
    }
}

/// The layout export moved to the ungated `crate::layout` (M5-P0, C-18); this path stays for
/// the spike-native code and tests that name `native::layout`.
pub use crate::layout;

// ---- the T0 entry --------------------------------------------------------------------------

/// The FunctionInfo of `callee` if a call or a construct enters it natively: a FUNCTION cell
/// (not bound), not a host function, not a class constructor, with a Baseline or AotBaseline
/// slot (construct: M8-P1 A2-CONSTRUCT, M8-PLAN-D25).
#[inline]
pub(crate) fn native_callee<'a>(callee: u64) -> Option<&'a FunctionInfo> {
    if !object::is_function(callee) {
        return None;
    }
    let fi = object::function_info(callee);
    let k = fi.slot.kind_byte();
    let native = k == DispatchKind::Baseline as u8 || k == DispatchKind::AotBaseline as u8;
    // A generator function too: its first `SuspendGenerator` pops the frame and gives the generator
    // to the caller, as `Return` does. A resume pushes a new frame and enters the same code at its
    // start (`generator::run_direct`, `call::run_resumed`), and `SwitchOnGeneratorState` goes to the
    // suspend point. Only `install_code` and `register_code` give one a slot, and only of kind
    // Baseline (T1).
    // `install_native` (the spike) and unit code refuse it.
    (native && fi.host.is_none() && !fi.is_class_constructor()).then_some(fi)
}

/// Calls the native-slotted function `callee` (`fi`, from [`native_callee`]): pushes its frame at
/// `base` (receiver `this` after OrdinaryCallBindThis, `argc` arguments that `arg` reads, return
/// pc `return_pc`), publishes it, calls the slot entry, and publishes `caller_fp` again. `Err` when
/// native code returned 0 (exception pending; the caller unwinds); RangeError on a full VM stack.
///
/// # Safety
/// `caller_fp` is the live top frame, `base` the first free slot above it (and above any
/// scratch Values), `arg(i)` returns valid Value bits for `i < argc`, and the slot entry of
/// `fi` is native code with the [`NativeEntry`] ABI (`install_native` contract).
#[allow(clippy::too_many_arguments)]
#[inline(always)]
pub(crate) unsafe fn enter_native(
    cx: &mut Cx,
    base: *mut u64,
    caller_fp: *mut u64,
    return_pc: *const u8,
    callee: u64,
    fi: &FunctionInfo,
    this: u64,
    argc: u32,
    arg: impl Fn(u32) -> u64,
) -> Res<u64> {
    let rt = cx.rt();
    // OrdinaryCallBindThis: no GC point before the push, because `arg` may read memory that
    // the GC does not scan (the embedder slice of `call_from_rust`); a primitive receiver of a
    // sloppy callee goes in as it is and is wrapped after the push (`wrap_receiver`, H14-Q2).
    let bound = call::try_bind_this(fi, this, rt.global());
    // SAFETY: caller contract (the `push_frame` contract).
    let nfp = unsafe {
        call::push_frame(
            base,
            cx.stack_limit,
            fi,
            callee,
            bound.unwrap_or(this),
            argc,
            arg,
            caller_fp,
            entry_return_pc(fi, return_pc),
            object::function_context(callee),
            UNDEFINED,
        )
    };
    cx.budget -= 1; // 1 unit per call, also when the frame does not fit (R3-2; D1).
    let Some(nfp) = nfp else {
        return stack_overflow(cx);
    };
    if bound.is_none() {
        // SAFETY: `nfp` is the frame just pushed at `base`, above every live frame and scratch
        // Value, and not published yet.
        unsafe { wrap_receiver(cx, nfp, this) }?;
    }
    rt.stack().set_fp(nfp);
    // Native code runs with no scratch area, as bytecode does. Only an entry from Rust
    // ([`call_from_rust`]) can find one here; it puts the caller's scratch top back after the
    // call. The T0 and `call_any` paths never have one, so this is a no-op for them.
    rt.stack().clear_scratch();
    // SAFETY: the slot entry is the address of a function with the `NativeEntry` ABI (caller
    // contract); fn pointers and data pointers have the same size on every target.
    let entry: NativeEntry = unsafe {
        core::mem::transmute::<*const (), NativeEntry>(core::ptr::with_exposed_provenance(
            fi.slot.entry(),
        ))
    };
    // SAFETY: `nfp` is the frame of `fi` that was just pushed and published; native code gets
    // the Cx as a raw pointer and the table functions reborrow it one at a time.
    let r = crate::native::run_entry!(cx, fi, entry, nfp);
    rt.stack().set_fp(caller_fp);
    if r == 0 {
        debug_assert!(
            rt.pending() != 0,
            "native code of {:?} returned 0 without a pending exception",
            fi.name
        );
        return Err(Throw);
    }
    Ok(r)
}

/// OrdinaryCallBindThis step 6.b (§10.2.1.2) for a call that [`call::try_bind_this`] refused
/// (a primitive receiver of a sloppy callee, H14-Q2; M3-P0 P0-D10): ToObject(`this`) into the
/// receiver slot of the frame `nfp`, as `call::call_function_object` does. GC point: while the
/// wrap runs, the scratch top covers the new frame, so the GC scans its copied arguments and
/// its callee, and a stack walk does not see it (it is not published). The scratch top is put
/// back on every exit. `enter_native` and `run_b` call it after `push_frame`, because their
/// `arg` may read memory that the GC does not scan.
///
/// # Safety
/// `nfp` is the frame that `push_frame` just wrote above every live frame and every scratch
/// Value, and it is not published yet.
#[cold]
#[inline(never)]
unsafe fn wrap_receiver(cx: &mut Cx, nfp: *mut u64, this: u64) -> Res<()> {
    let stack = cx.rt().stack();
    let saved = stack.scratch_top();
    stack.set_scratch_top(crate::runtime::frame_top(nfp));
    let r = call::wrap_this(cx, this);
    if saved.is_null() {
        stack.clear_scratch();
    } else {
        stack.set_scratch_top(saved);
    }
    // SAFETY: the receiver slot of the frame that `push_frame` just wrote (caller contract).
    unsafe { *nfp.offset(slot::RECEIVER) = r? };
    Ok(())
}

// ---- the runtime table ---------------------------------------------------------------------

/// The `&mut Cx` of a table function, and the pc of bytecode offset `off` in the frame `fp`
/// (`None` if `off` is outside the function's bytecode). Publishes `fp` and saves `off` in its
/// offset slot (`Runtime::enter`).
///
/// # Safety
/// `cx` is the pointer native code got from [`enter_native`] and `fp` its live frame; no other
/// reference to the Cx is in use.
unsafe fn enter<'c>(cx: *mut NativeCx, fp: *mut u64, off: u32) -> (&'c mut Cx, Option<*const u8>) {
    // SAFETY: caller contract: `cx` came from `&mut Cx` in `enter_native`, whose borrow is
    // not used while native code runs.
    let cx = unsafe { &mut *cx.cast::<Cx>() };
    let fi = FrameRef(fp).info();
    let pc = fi.code.wrapping_add(off as usize);
    // Publishes `fp`; saves the offset only when `pc` lies in the bytecode.
    no_call_mark(cx);
    cx.rt().enter(fp, pc);
    let pc = (fi.is_bytecode() && off < fi.code_len).then_some(pc);
    (cx, pc)
}

/// The internal error for a bytecode offset outside the frame's function. Returns 0.
fn bad_offset(cx: &mut Cx, off: u32) -> u64 {
    throw_error(
        cx,
        ErrorKind::Error,
        &format!("ep9 internal error: native code passed bytecode offset {off}"),
    );
    0
}

#[inline]
fn ret(r: Res<u64>) -> u64 {
    r.unwrap_or(0)
}

native_fns! {
    /// [`RuntimeTable::poll`].
    ///
    /// # Safety
    /// Native code calls it with its own `cx` and live frame `fp` ([`enter`]).
    unsafe fn rt_poll(cx: *mut NativeCx, fp: *mut u64, off: u32) -> u64 {
        // SAFETY: caller contract: `cx` is the `Cx` of this isolate.
        if unsafe { &*cx.cast::<Cx>() }.rt().heap.gc_asked() {
            // SAFETY: the arguments of this function.
            return unsafe { clear_then_poll(cx, fp, off) };
        }
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        if pc.is_none() {
            return bad_offset(cx, off);
        }
        slow::interrupt(cx, fp)
    }

    /// [`RuntimeTable::call_any`].
    ///
    /// # Safety
    /// As [`rt_poll`].
    unsafe fn rt_call_any(cx: *mut NativeCx, fp: *mut u64, off: u32, acc: u64) -> u64 {
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        let Some(pc) = pc else {
            return bad_offset(cx, off);
        };
        // The poll of a call instruction (as `slow::call`).
        if cx.budget <= 0 {
            if slow::interrupt(cx, fp) == 0 || crate::debug::at_poll(cx) == 0 {
                return 0;
            }
            // With a debugger the frame makes the call in T0 (`debug/leave.rs`).
            if crate::debug::after_poll(cx, fp, pc, crate::frame::TRUE) == 0 {
                return 0;
            }
        }
        let r = ret(call_at(cx, fp, pc, acc));
        crate::debug::after_call(cx, fp, pc, r)
    }

    /// [`RuntimeTable::add`].
    ///
    /// # Safety
    /// As [`rt_poll`].
    unsafe fn rt_add(cx: *mut NativeCx, fp: *mut u64, off: u32, l: u64, r: u64) -> u64 {
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        let Some(pc) = pc else {
            return bad_offset(cx, off);
        };
        slow::binary(cx, fp, pc, BinOp::Add, l, r)
    }

    /// [`RuntimeTable::inc`].
    ///
    /// # Safety
    /// As [`rt_poll`].
    unsafe fn rt_inc(cx: *mut NativeCx, fp: *mut u64, off: u32, v: u64) -> u64 {
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        let Some(pc) = pc else {
            return bad_offset(cx, off);
        };
        slow::unary(cx, fp, pc, UnOp::Inc, v)
    }

    /// [`RuntimeTable::compare`].
    ///
    /// # Safety
    /// As [`rt_poll`].
    unsafe fn rt_compare(cx: *mut NativeCx, fp: *mut u64, off: u32, op: u32, l: u64, r: u64) -> u64 {
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        let Some(pc) = pc else {
            return bad_offset(cx, off);
        };
        let op = match op {
            cmp::LT => CmpOp::Lt,
            cmp::GT => CmpOp::Gt,
            cmp::LE => CmpOp::Le,
            cmp::GE => CmpOp::Ge,
            cmp::EQ => CmpOp::Eq,
            _ => {
                let msg = format!("ep9 internal error: native code passed compare op {op}");
                throw_error(cx, ErrorKind::Error, &msg);
                return 0;
            }
        };
        slow::compare(cx, fp, pc, op, l, r)
    }

    /// [`RuntimeTable::stack_overflow`].
    ///
    /// # Safety
    /// As [`rt_poll`].
    unsafe fn rt_stack_overflow(cx: *mut NativeCx, fp: *mut u64, off: u32) -> u64 {
        // SAFETY: caller contract.
        let (cx, _) = unsafe { enter(cx, fp, off) };
        ret(stack_overflow(cx))
    }

    /// [`RuntimeTable::throw`].
    ///
    /// # Safety
    /// As [`rt_poll`].
    unsafe fn rt_throw(cx: *mut NativeCx, fp: *mut u64, off: u32, v: u64) -> u64 {
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        let Some(pc) = pc else {
            return bad_offset(cx, off);
        };
        slow::throw(cx, fp, pc, v, false)
    }

    /// [`RuntimeTable::get_keyed`] (M4-P3 KEYED).
    ///
    /// # Safety
    /// As [`rt_poll`].
    unsafe fn rt_get_keyed(cx: *mut NativeCx, fp: *mut u64, off: u32, o: u64, k: u64) -> u64 {
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        let Some(pc) = pc else {
            return bad_offset(cx, off);
        };
        slow::prop(cx, fp, pc, PropOp::GetKeyed, o, k, UNDEFINED)
    }

    /// [`RuntimeTable::set_keyed`] (M4-P3 KEYED).
    ///
    /// # Safety
    /// As [`rt_poll`].
    unsafe fn rt_set_keyed(cx: *mut NativeCx, fp: *mut u64, off: u32, o: u64, k: u64, v: u64) -> u64 {
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        let Some(pc) = pc else {
            return bad_offset(cx, off);
        };
        slow::prop(cx, fp, pc, PropOp::SetKeyed, o, k, v)
    }

    /// [`RuntimeTable::deopt`] (M5-P1 SPIKEC-5; H29, V10-D29): the eager deopt entry. `pc`
    /// is the exit stub's offset from the code start (not a bytecode offset); [`deopt_at`]
    /// rebuilds the frame. Calls no recording function (MC-w15-6).
    ///
    /// # Safety
    /// As [`rt_poll`], from a shared exit: `dump` holds x0-x30 at the exit and `native_fp` is
    /// its x29, and the code runs with the metadata `NativeCx::install_b_with_deopt` took.
    unsafe fn rt_deopt(cx: *mut NativeCx, fp: *mut u64, pc: u32, dump: u64, native_fp: u64) -> u64 {
        // SAFETY: caller contract: `cx` is the Cx native code got (see `enter`).
        let cx = unsafe { &mut *cx.cast::<Cx>() };
        // SAFETY: caller contract.
        unsafe { deopt_at(cx, fp, pc, dump, native_fp) }
    }

    /// [`RuntimeTable::load_global`] (M6-P0 VM6, V11-D43). Calls no recording function
    /// (MC-w15-6).
    ///
    /// # Safety
    /// As [`rt_poll`].
    unsafe fn rt_load_global(cx: *mut NativeCx, fp: *mut u64, off: u32) -> u64 {
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        let Some(pc) = pc else {
            return bad_offset(cx, off);
        };
        load_global_at(cx, fp, pc)
    }

    /// [`RuntimeTable::unwind`].
    ///
    /// # Safety
    /// As [`rt_poll`], with an exception pending.
    pub(crate) unsafe fn rt_unwind(cx: *mut NativeCx, fp: *mut u64, off: u32) -> u64 {
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        if cx.rt().pending() == 0 {
            // No throw: the frame goes on in T0 for a debugger (`debug/leave.rs`).
            if let Some(acc) = crate::debug::left(cx, fp).or_else(|| crate::tier::moved(cx, fp)) {
                return acc;
            }
            // A (b) code bug: unwind with nothing pending. Make it a catchable error.
            let msg = format!("ep9 internal error: native code unwinds at offset {off} with no exception");
            throw_error(cx, ErrorKind::Error, &msg);
        }
        // An offset outside the bytecode unwinds from the function's start (no handler of
        // this frame covers either: (b) code has no handlers).
        let pc = pc.unwrap_or(FrameRef(fp).info().code);
        crate::error::unwind(cx, fp, pc)
    }
}

/// [`RuntimeTable::load_global`]: the global binding that the `LdaGlobal` or
/// `LdaGlobalInsideTypeof` at `pc` of the frame `fp` names. GetBindingValue of the global
/// environment by the one function T0's cold path uses (`slow::property::global_value`), with no IC
/// update: the script lexical record first (a hole is a TDZ ReferenceError), then the global
/// object. The value, or 0 with a pending exception. GC point.
fn load_global_at(cx: &mut Cx, fp: *mut u64, pc: *const u8) -> u64 {
    let fi = FrameRef(fp).info();
    let rem = fi.code_len as usize - (pc.addr() - fi.code.addr());
    // SAFETY: `enter` checked `pc` in `fi.code..fi.code + fi.code_len`; `rem >= 3` covers 1-byte global load.
    let (name, in_typeof) = unsafe {
        if rem >= 3 && *pc == Opcode::LdaGlobal as u8 {
            (fi.constant(u32::from(*pc.add(1))), false)
        } else if rem >= 3 && *pc == Opcode::LdaGlobalInsideTypeof as u8 {
            (fi.constant(u32::from(*pc.add(1))), true)
        } else if let Some(pair) = load_global_wide(cx, fi, pc) {
            pair
        } else {
            return 0;
        }
    };
    slow::property::global_value(cx, name, in_typeof)
}

/// The argument registers of a call instruction (frame slot offsets), without a heap copy.
#[derive(Clone, Copy)]
enum ArgSlots {
    /// A register list: `n` slots from `first` up.
    List { first: isize, n: u32 },
    /// Up to two single registers.
    Few { regs: [isize; 2], n: u32 },
}

impl ArgSlots {
    fn len(self) -> u32 {
        match self {
            ArgSlots::List { n, .. } | ArgSlots::Few { n, .. } => n,
        }
    }

    fn slot(self, i: u32) -> isize {
        match self {
            ArgSlots::List { first, .. } => first + i as isize,
            ArgSlots::Few { regs, .. } => regs[i as usize],
        }
    }
}

/// Runs the call or construct instruction at `pc` of the frame `fp` to its end (see
/// [`RuntimeTable::call_any`]). The operand decoding follows `call::decode_call`, with no
/// heap copy of the argument list.
fn call_at(cx: &mut Cx, fp: *mut u64, pc: *const u8, acc: u64) -> Res<u64> {
    use Opcode as O;
    let fi = FrameRef(fp).info();
    // SAFETY: the code of a bytecode FunctionInfo is `code_len` bytes of verified bytecode
    // (`enter` checked that `pc` lies in it).
    let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    let off = pc.addr() - fi.code.addr();
    let Ok(insn) = ep9_bytecode::decode_at(code, off as u32) else {
        return Err(not_call(cx, off));
    };
    let reg = |i: usize| -> isize {
        let o = insn.operand(i) as isize;
        if o < 0 { o - HEADER as isize } else { o }
    };
    // SAFETY: register operands of verified code name slots of the live frame `fp`.
    let rd = |s: isize| unsafe { *fp.offset(s) };
    let list = |i: usize, n: usize| ArgSlots::List {
        first: insn.operand(i) as isize,
        n: n as u32,
    };
    let few = |regs: [isize; 2], n: u32| ArgSlots::Few { regs, n };
    let (this, args, construct) = match insn.opcode {
        O::CallAnyReceiver | O::CallProperty => match insn.operand(2) as usize {
            0 => (UNDEFINED, list(1, 0), false),
            n => {
                let first = insn.operand(1) as isize;
                let args = ArgSlots::List {
                    first: first + 1,
                    n: n as u32 - 1,
                };
                (rd(first), args, false)
            }
        },
        O::CallProperty0 => (rd(reg(1)), few([0, 0], 0), false),
        O::CallProperty1 => (rd(reg(1)), few([reg(2), 0], 1), false),
        O::CallProperty2 => (rd(reg(1)), few([reg(2), reg(3)], 2), false),
        O::CallUndefinedReceiver => (UNDEFINED, list(1, insn.operand(2) as usize), false),
        O::CallUndefinedReceiver0 => (UNDEFINED, few([0, 0], 0), false),
        O::CallUndefinedReceiver1 => (UNDEFINED, few([reg(1), 0], 1), false),
        O::CallUndefinedReceiver2 => (UNDEFINED, few([reg(1), reg(2)], 2), false),
        O::Construct => (UNDEFINED, list(1, insn.operand(2) as usize), true),
        O::CallWithSpread | O::ConstructWithSpread => {
            return Err(not_implemented(cx, "spread calls from native code"));
        }
        _ => return Err(not_call(cx, off)),
    };
    let callee = rd(reg(0));
    let argc = args.len();
    let arg = |i: u32| rd(args.slot(i));
    if construct {
        // As `slow::call`: new.target is the accumulator if it is a constructor, else the
        // callee.
        let new_target = if object::is_constructor(acc) {
            acc
        } else {
            callee
        };
        if !object::is_constructor(callee) {
            return Err(crate::site_text::not_a_constructor(cx, callee));
        }
        return call::construct_with(cx, callee, argc, arg, new_target);
    }
    if let Some(cfi) = native_callee(callee) {
        if !cx.rt().native_stack_ok() {
            return stack_overflow(cx);
        }
        let base = call::top_of(cx, fp);
        let next = pc.wrapping_add(insn.size() as usize);
        // A callee of another realm runs in its realm (H22-Q3), from OrdinaryCallBindThis on.
        let saved = realm::enter_realm_of(cx, callee);
        // SAFETY: `fp` is the live top frame (published by `enter`), `base` is the first free
        // slot above it, `arg` reads registers of this verified instruction, and the callee's
        // slot holds native code (`native_callee`, `install_native` contract).
        let r = unsafe { enter_native(cx, base, fp, next, callee, cfi, this, argc, arg) };
        realm::leave(cx, saved);
        return r;
    }
    if let Some(bfi) = b_callee(callee) {
        let base = call::top_of(cx, fp);
        // SAFETY: as for `enter_native` above: `fp` is the live top frame, `base` the first
        // free slot above it, `arg` reads registers of this verified instruction, and
        // `b_callee` checked the (b) slot.
        return unsafe { run_b(cx, base, fp, callee, bfi, this, argc, arg) };
    }
    if !crate::kinds::is_callable(callee) {
        return Err(crate::site_text::not_a_function(cx, callee));
    }
    call::call_with(cx, callee, this, argc, arg, UNDEFINED)
}

/// The internal error for an offset that holds no call instruction.
fn not_call(cx: &mut Cx, off: usize) -> Throw {
    let msg = format!("ep9 internal error: native call_any at offset {off}, not a call");
    throw_error(cx, ErrorKind::Error, &msg)
}

// ---- the spike API -------------------------------------------------------------------------
/// Why `install_code` or `uninstall_code` (or the spike `install_native`) refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallError {
    /// The value is not a FUNCTION with bytecode (a host or bound function, or no function).
    NotBytecode,
    /// A class constructor that `installs_class_code` refuses (`[[Call]]` always throws).
    ClassConstructor,
    /// A sync or async generator function, for a kind other than Baseline (T1): no unit writer makes
    /// code for one. T1 code of one is accepted, as for async functions and the bodies of ES modules:
    /// a resume enters it (`generator::run_direct`, `call::run_resumed`).
    Generator,
    /// The kind is not [`DispatchKind::Baseline`] or [`DispatchKind::AotBaseline`].
    Kind(DispatchKind),
    /// The function already has native code (`uninstall_native` first).
    AlreadyNative,
    /// The function runs T0 (nothing to uninstall).
    NotNative,
    /// The code registry refused the range.
    Registry(RegistryError),
    /// Code of the kind cannot have this form (`form_ok`; the T1 CALL car).
    Form(crate::tier::CodeForm),
}
#[cfg(feature = "spike-native")]
/// What native code for a function needs to know about it.
#[derive(Clone, Copy, Debug)]
pub struct NativeTarget<'i> {
    /// The function's name (may be empty).
    pub name: &'i str,
    /// Its verified bytecode; table functions take offsets into it.
    pub bytecode: &'i [u8],
    pub parameter_count: u32,
    pub register_count: u32,
    pub strict: bool,
    /// Entries in the function's handler table (try/catch/finally ranges). Native code of the
    /// spike has no handlers, so a JIT refuses a function that has any.
    pub handler_count: u32,
    /// The current slot kind.
    pub kind: Option<DispatchKind>,
    /// The FunctionInfo address ([`CodeEntry::function`] of its registry entries).
    pub info: usize,
}

/// The bytecode FunctionInfo of the function `f`, if `f` is a FUNCTION with bytecode.
fn bytecode_info<'i>(f: Value) -> Result<&'i FunctionInfo, InstallError> {
    let b = f.to_bits();
    if !object::is_function(b) {
        return Err(InstallError::NotBytecode);
    }
    let fi = object::function_info(b);
    if fi.host.is_some() || !fi.is_bytecode() || fi.code.is_null() {
        return Err(InstallError::NotBytecode);
    }
    Ok(fi)
}
#[cfg(feature = "spike-native")]
/// The facts native code for the function `f` needs, or `None` if `f` is not a FUNCTION with
/// bytecode. The bytecode lives as long as the isolate (loaded units are never freed).
pub fn native_target(_iso: &Isolate, f: Value) -> Option<NativeTarget<'_>> {
    let fi = bytecode_info(f).ok()?;
    // SAFETY: a bytecode FunctionInfo's code is `code_len` bytes that its loaded unit owns;
    // units live until the isolate drops, and the result borrows the isolate.
    let bytecode = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    let handler_count = fi.loaded_unit().map_or(0, |u| {
        u.unit.functions[fi.function_id as usize].handlers.len() as u32
    });
    Some(NativeTarget {
        name: &fi.name,
        bytecode,
        parameter_count: fi.parameter_count,
        register_count: fi.register_count,
        strict: fi.is_strict(),
        handler_count,
        kind: fi.slot.kind(),
        info: core::ptr::from_ref(fi).addr(),
    })
}
#[cfg(feature = "spike-native")]
/// Installs the native code `code` (its first byte is the entry) for the function `f`: one
/// dispatch slot write of `kind` (every closure of the function shares the slot, H14), plus a
/// [`CodeEntry`] in the isolate's code registry. From then on a T0 call of `f` (no construct,
/// no spread) enters the code natively. Refused before the slot changes: a function that is
/// not bytecode, a class constructor, a generator function, a function that already has
/// native code, or a range the registry refuses.
///
/// # Safety
/// `code.start` is the entry of a function with the [`NativeEntry`] ABI that runs `f`'s
/// bytecode against its VM frame and follows the [`RuntimeTable`] rules (0 only with a
/// pending exception, valid Value bits otherwise). The code stays mapped and unchanged until
/// [`uninstall_native`] or the isolate drops.
pub unsafe fn install_native(
    iso: &Isolate,
    f: Value,
    kind: DispatchKind,
    code: Range<usize>,
) -> Result<(), InstallError> {
    if !matches!(kind, DispatchKind::Baseline | DispatchKind::AotBaseline) {
        return Err(InstallError::Kind(kind));
    }
    let fi = bytecode_info(f)?;
    if fi.is_class_constructor() {
        return Err(InstallError::ClassConstructor);
    }
    if fi.is_generator() {
        return Err(InstallError::Generator);
    }
    if fi.slot.kind_byte() != DispatchKind::Interp as u8 {
        return Err(InstallError::AlreadyNative);
    }
    let rt: &Runtime = &iso.rt;
    let entry = CodeEntry {
        kind,
        start: code.start,
        len: code.end.saturating_sub(code.start),
        function: core::ptr::from_ref(fi).addr(),
    };
    rt.registry
        .borrow_mut()
        .register(entry)
        .map_err(InstallError::Registry)?;
    fi.install(kind, code.start, crate::dispatch::FORM_NESTED);
    Ok(())
}
#[cfg(feature = "spike-native")]
/// Puts the function `f` back on T0 (slot kind Interp, entry = its bytecode) and removes the
/// registry entry [`install_native`] added, and the deopt side-table entry of the code start
/// if [`NativeCx::install_b_with_deopt`] made one (V10-D32: a later code at the same start
/// must not read the old records). Returns the registry entry.
pub fn uninstall_native(iso: &Isolate, f: Value) -> Result<CodeEntry, InstallError> {
    let fi = bytecode_info(f)?;
    if fi.slot.kind_byte() == DispatchKind::Interp as u8 {
        return Err(InstallError::NotNative);
    }
    let rt: &Runtime = &iso.rt;
    let start = fi.slot.entry();
    fi.install_bytecode();
    rt.deopt.remove(start);
    rt.registry
        .borrow_mut()
        .unregister(start)
        .ok_or(InstallError::NotNative)
}
#[cfg(feature = "spike-native")]
/// The registry entry that holds `pc` in the isolate's code registry (H14: JIT, unit and
/// bytecode ranges).
pub fn lookup_code(iso: &Isolate, pc: usize) -> Option<CodeEntry> {
    iso.rt.registry.borrow().lookup(pc)
}

// ---- Rust -> native ------------------------------------------------------------------------
#[cfg(feature = "spike-native")]
/// Call(`f`, `this`, `args`) from Rust into native code (M2-P2-SPIKEB-RUSTENTRY; Spike B
/// configs J and JC time `drive` through it). It takes and returns raw `Value`s by design.
///
/// A function with native code ([`install_native`]; a FUNCTION with a Baseline or AotBaseline
/// slot, not a class constructor) is entered through the T0 entry path
/// (`enter_native`) with an entry frame, as `call::call_function_object` enters T0 code:
///
/// | Step | Here | As `call_function_object` |
/// |---|---|---|
/// | native stack check | `Runtime::native_stack_ok`, else a RangeError | same |
/// | interrupt poll | when the budget is out (`slow::interrupt`), else termination | `call::poll` |
/// | frame | pushed above the top frame and the caller's scratch Values (`call::top_of`), return pc = the `Exit` stub, `this` after OrdinaryCallBindThis | `push_frame` with `EXIT_STUB` |
/// | run | the slot entry, with the new frame published and no scratch area | `interp::run` |
///
/// Any other callee takes the T0 path of `Cx::call` (`call::call_with`), so this function
/// also calls T0, host and bound functions.
///
/// **State on every exit** (D20). Whether the call returns, throws, is terminated or fails its
/// stack check, it puts back what it found: the published top frame (`VmStack::fp`), the
/// scratch top, and `Cx::out_fp`/`out_pc`. So the VM stack depth after the call equals the
/// depth before it, and a later `call_from_rust` or `Cx::call` starts from the same
/// state. `call_function_object` does the same for the frame and the scratch top on its error
/// path. An exception or a termination comes back as `Err`, taken from the isolate as
/// `Isolate::with_cx` takes it (the pending exception is cleared).
///
/// The arguments are copied into the callee frame before the first GC point; `args` must hold
/// live values (as for `Cx::call`).
pub fn call_from_rust(
    iso: &mut Isolate,
    f: Value,
    this: Value,
    args: &[Value],
) -> Result<Value, Exception> {
    let (f, this) = (f.to_bits(), this.to_bits());
    let r = iso.with_cx(|acx| {
        let cx = acx.inner();
        let Ok(argc) = u32::try_from(args.len()) else {
            return stack_overflow(cx);
        };
        let arg = |i: u32| args[i as usize].to_bits();
        let (out_fp, out_pc) = (cx.out_fp, cx.out_pc);
        let r = match (native_callee(f), b_callee(f)) {
            (Some(fi), _) => enter_from_rust(cx, f, fi, this, argc, arg),
            (None, Some(fi)) => b_from_rust(cx, f, fi, this, argc, arg),
            // No native code: the T0 path of `Cx::call`.
            (None, None) => call::call_with(cx, f, this, argc, arg, UNDEFINED),
        };
        // Nested T0 calls under native code set them (`slow::call`); put them back.
        cx.out_fp = out_fp;
        cx.out_pc = out_pc;
        r
    });
    // The hole never leaves the VM (as in `Cx::run_script`).
    r.map(|b| val(if b == HOLE { UNDEFINED } else { b }))
}

/// `call_from_rust` for the native-slotted function `f` (`fi` from [`native_callee`]).
pub(crate) fn enter_from_rust(
    cx: &mut Cx,
    f: u64,
    fi: &FunctionInfo,
    this: u64,
    argc: u32,
    arg: impl Fn(u32) -> u64,
) -> Res<u64> {
    let rt = cx.rt();
    if !rt.native_stack_ok() {
        return stack_overflow(cx);
    }
    let stack = rt.stack();
    let caller = stack.fp();
    // The interrupt poll of a function entry from Rust (`call::poll`).
    if cx.budget <= 0 && slow::interrupt(cx, caller) == 0 {
        return Err(Throw);
    }
    let saved_scratch = stack.scratch_top();
    let base = call::top_of(cx, caller);
    // A function of another realm runs in its realm (H22-Q3), as `call_function_object`.
    let saved_realm = realm::enter_realm_of(cx, f);
    // SAFETY: `caller` is the published top frame (or null at the outermost entry), `base` is
    // the first free slot above it and above the caller's scratch Values (`top_of`), `arg`
    // reads live Values for `i < argc`, and `native_callee` checked that the slot of `fi`
    // holds native code (`install_native` contract).
    let r = unsafe { enter_native(cx, base, caller, EXIT_STUB.as_ptr(), f, fi, this, argc, arg) };
    realm::leave(cx, saved_realm);
    // Put back the frame state this call found, on every exit (`enter_native` already
    // published `caller` again, except when its frame push failed). `call_from_rust` puts
    // back `out_fp`/`out_pc`.
    stack.set_fp(caller);
    if saved_scratch.is_null() {
        stack.clear_scratch();
    } else {
        stack.set_scratch_top(saved_scratch);
    }
    r
}

/// T0's call (`slow::call`) of a native-slotted or (b) function `callee` of another realm
/// (H22-Q3): runs it nested, in its realm, as `call::call_function_object` runs a T0 callee
/// of another realm (one Rust level per cross-realm call). A native-slotted callee is
/// entered with return pc `next_pc` (as `call_native`), a (b) callee by a nested dispatch
/// ([`run_b`], which switches itself). `None` if `callee` has neither (the caller takes
/// `call_function_object`). The caller sets `out_fp`/`out_pc`.
///
/// # Safety
/// `fp` is the live top frame with no scratch Values above it, and `arg(i)` returns valid
/// Value bits for `i < argc` (it is read before the first GC point).
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn call_in_its_realm(
    cx: &mut Cx,
    fp: *mut u64,
    next_pc: *const u8,
    callee: u64,
    this: u64,
    argc: u32,
    arg: impl Fn(u32) -> u64,
) -> Option<Res<u64>> {
    let base = crate::runtime::frame_top(fp);
    if let Some(fi) = native_callee(callee) {
        let saved = realm::enter_realm_of(cx, callee);
        // SAFETY: caller contract; `base` is the first free slot above `fp`, and
        // `native_callee` checked the native slot.
        let r = unsafe { enter_native(cx, base, fp, next_pc, callee, fi, this, argc, arg) };
        realm::leave(cx, saved);
        return Some(r);
    }
    let fi = b_callee(callee)?;
    // SAFETY: caller contract; `b_callee` checked the (b) slot.
    Some(unsafe { run_b(cx, base, fp, callee, fi, this, argc, arg) })
}

// ---- placement (b) (P4-PLACEMENT-B) ---------------------------------------------------------

/// The stub byte of the M2-P4-B-AB report: its handler runs the placement (a) code of an
/// AotBaseline slot that T0's `call_fast` entered (`a_hot_call`).
pub(crate) const OP_ENTER_A_HOT: u8 = 0xFC;
/// The pc that `call_fast` and `slow::call` run after the frame push of a (b) callee.
#[cfg(feature = "spike-native")]
pub(crate) static ENTER_B_STUB: [u8; 1] = [crate::interp::OP_ENTER_B];
/// The pc `call_fast` continues at after it pushed the frame of an A-hot callee.
pub(crate) static ENTER_A_HOT_STUB: [u8; 1] = [OP_ENTER_A_HOT];
#[cfg(feature = "spike-native")]
const _: () = {
    use crate::interp::{OP_CONSTRUCT_RETURN, OP_ENTER_B, OP_EXIT};
    assert!(Opcode::from_u8(OP_ENTER_B).is_none());
    assert!(Opcode::from_u8(OP_ENTER_A_HOT).is_none());
    assert!(OP_ENTER_B != OP_EXIT && OP_ENTER_B != OP_CONSTRUCT_RETURN);
    assert!(OP_ENTER_A_HOT != OP_EXIT && OP_ENTER_A_HOT != OP_CONSTRUCT_RETURN);
    assert!(OP_ENTER_A_HOT != OP_ENTER_B);
};
#[cfg(feature = "spike-native")]
/// The stub pc for a callee with slot kind byte `kind` that T0's `call_fast` enters on its hot
/// path: `ENTER_B_STUB` for a (b) slot (`DispatchKind::Opt`, [`install_native_b`]),
/// `ENTER_A_HOT_STUB` for an AotBaseline slot (the M2-P4-B-AB report). `None` for every other
/// kind (Baseline: placement (a), config A of the D21 bench, goes cold as before).
#[inline(always)]
pub(crate) fn hot_stub(kind: u8) -> Option<*const u8> {
    if kind == DispatchKind::Opt as u8 {
        Some(ENTER_B_STUB.as_ptr())
    } else if kind == DispatchKind::AotBaseline as u8 {
        Some(ENTER_A_HOT_STUB.as_ptr())
    } else {
        None
    }
}

/// The (b) entry of the function whose frame is `fp`, as a handler, and its bytecode start
/// (the pc the entry gets).
///
/// # Safety
/// `fp` is a live frame of a function with a (b) slot (`install_native_b`).
#[inline(always)]
pub(crate) unsafe fn b_target(fp: *mut u64) -> (crate::interp::Handler, *const u8) {
    let fi = FrameRef(fp).info();
    debug_assert_eq!(fi.slot.kind_byte(), DispatchKind::Opt as u8);
    #[cfg(test)]
    B_STUB_ENTRIES.with(|h| h.set(h.get() + 1));
    // SAFETY: the slot entry of a (b) slot is the address of code with the handler ABI
    // (`install_native_b` contract); fn pointers and data pointers have the same size.
    let h = unsafe {
        core::mem::transmute::<*const (), crate::interp::Handler>(
            core::ptr::with_exposed_provenance(fi.slot.entry()),
        )
    };
    (h, fi.code)
}

/// The bytecode start of the function whose frame is `fp`: the match loop runs it at a stub
/// byte (D4: the match loop never enters native code).
#[inline(always)]
pub(crate) fn bytecode_of(fp: *mut u64) -> *const u8 {
    FrameRef(fp).info().code
}
#[cfg(feature = "spike-native")]
/// The FunctionInfo of `callee` if it has a (b) slot ([`install_native_b`]): a FUNCTION (not
/// bound, not host) whose slot kind is `DispatchKind::Opt`. The install refuses class
/// constructors and generator functions.
#[inline]
pub(crate) fn b_callee<'a>(callee: u64) -> Option<&'a FunctionInfo> {
    if !object::is_function(callee) {
        return None;
    }
    let fi = object::function_info(callee);
    (fi.slot.kind_byte() == DispatchKind::Opt as u8 && fi.host.is_none()).then_some(fi)
}

/// The M2-P4-B-AB report path (config A-hot of the D21 bench): T0's `call_fast` pushed the
/// frame `fp` of a placement (a) callee in an AotBaseline slot and the dispatch reached
/// `OP_ENTER_A_HOT`. This does what `enter_native` does after its frame push (publish the
/// frame, call the slot entry with the [`NativeEntry`] ABI, publish the caller again) and
/// sets the next state: the caller's next instruction with the result, or the unwind target
/// (`error::unwind` from the callee frame, which has no handlers) when native code returned
/// 0. Returns the accumulator for that state; sets `cx.out_fp`/`cx.out_pc`. Out of line, so the
/// stub handler keeps its tail jump (no indirect call in a handler, `cargo xtask disasm-check`).
///
/// # Safety
/// `fp` is the live top frame that `call_fast` pushed for a function whose slot holds native
/// code with the [`NativeEntry`] ABI (`install_native` contract).
#[inline(never)]
pub(crate) unsafe fn a_hot_call(cx: &mut Cx, fp: *mut u64) -> u64 {
    let f = FrameRef(fp);
    let fi = f.info();
    #[cfg(test)]
    A_HOT_ENTRIES.with(|h| h.set(h.get() + 1));
    let rt = cx.rt();
    rt.stack().set_fp(fp);
    // SAFETY: caller contract (the slot holds `NativeEntry` code).
    let entry: NativeEntry = unsafe {
        core::mem::transmute::<*const (), NativeEntry>(core::ptr::with_exposed_provenance(
            fi.slot.entry(),
        ))
    };
    // SAFETY: `fp` is the published frame of `fi`; native code gets the Cx as a raw pointer.
    let r = unsafe { entry(core::ptr::from_mut(cx).cast::<NativeCx>(), fp) };
    let caller = f.caller();
    rt.stack().set_fp(caller.0);
    if r == 0 {
        debug_assert!(
            rt.pending() != 0,
            "native code returned 0 with nothing pending"
        );
        return crate::error::unwind(cx, fp, fi.code);
    }
    cx.out_fp = caller.0;
    cx.out_pc = f.return_pc();
    r
}
#[cfg(feature = "spike-native")]
/// Calls the (b) function `callee` (`fi` from [`b_callee`]) from Rust code that runs under a
/// frame (`call_any`, [`call_from_rust`]): pushes its frame at `base` with return pc = the
/// `Exit` stub, publishes it, runs a nested dispatch from `ENTER_B_STUB` (the (b) code under
/// `Dispatch::Sibling`/`Become`; the bytecode under `Dispatch::Match`), and publishes
/// `caller_fp` again. One nested native level, as a T0 callee of `call::call_with`; `Err`
/// when the run ends with an exception pending. The native and VM stack checks come first.
/// A callee of another realm runs in its realm (`realm::enter_realm_of`, `realm::leave`).
///
/// # Safety
/// `caller_fp` is the live top frame (or null), `base` is the first free slot above it and
/// above any scratch Values, and `arg(i)` returns valid Value bits for `i < argc`.
#[allow(clippy::too_many_arguments)]
unsafe fn run_b(
    cx: &mut Cx,
    base: *mut u64,
    caller_fp: *mut u64,
    callee: u64,
    fi: &FunctionInfo,
    this: u64,
    argc: u32,
    arg: impl Fn(u32) -> u64,
) -> Res<u64> {
    if !cx.rt().native_stack_ok() {
        return stack_overflow(cx);
    }
    // A callee of another realm runs in its realm (H22-Q3), from OrdinaryCallBindThis on.
    let saved = realm::enter_realm_of(cx, callee);
    // SAFETY: caller contract.
    let r = unsafe { run_b_in_realm(cx, base, caller_fp, callee, fi, this, argc, arg) };
    realm::leave(cx, saved);
    r
}
#[cfg(feature = "spike-native")]
/// [`run_b`] after its native stack check and realm switch.
///
/// # Safety
/// As [`run_b`].
#[allow(clippy::too_many_arguments)]
unsafe fn run_b_in_realm(
    cx: &mut Cx,
    base: *mut u64,
    caller_fp: *mut u64,
    callee: u64,
    fi: &FunctionInfo,
    this: u64,
    argc: u32,
    arg: impl Fn(u32) -> u64,
) -> Res<u64> {
    let rt = cx.rt();
    // OrdinaryCallBindThis as in `enter_native`: wrap a primitive receiver after the push.
    let bound = call::try_bind_this(fi, this, rt.global());
    // SAFETY: caller contract (the `push_frame` contract).
    let nfp = unsafe {
        call::push_frame(
            base,
            cx.stack_limit,
            fi,
            callee,
            bound.unwrap_or(this),
            argc,
            arg,
            caller_fp,
            EXIT_STUB.as_ptr(),
            object::function_context(callee),
            UNDEFINED,
        )
    };
    // 1 unit per call, also when the frame does not fit, as in `enter_native` (R3-2, D1): a
    // loop that catches the RangeError of a full VM stack still reaches the next poll
    // (M3-P2-STOP).
    cx.budget -= 1;
    let Some(nfp) = nfp else {
        return stack_overflow(cx);
    };
    if bound.is_none() {
        // SAFETY: as in `enter_native`.
        unsafe { wrap_receiver(cx, nfp, this) }?;
    }
    rt.stack().set_fp(nfp);
    rt.stack().clear_scratch();
    // SAFETY: `nfp` is the frame of `fi` just pushed and published; the stub byte enters its
    // (b) code (or its bytecode under the match loop), which ends at the `Exit` stub.
    let r = unsafe { crate::interp::run(cx, ENTER_B_STUB.as_ptr(), nfp) };
    rt.stack().set_fp(caller_fp);
    if r == 0 { Err(Throw) } else { Ok(r) }
}
#[cfg(feature = "spike-native")]
/// [`call_from_rust`] for the (b) function `f` (`fi` from [`b_callee`]); the state rules of
/// [`enter_from_rust`].
fn b_from_rust(
    cx: &mut Cx,
    f: u64,
    fi: &FunctionInfo,
    this: u64,
    argc: u32,
    arg: impl Fn(u32) -> u64,
) -> Res<u64> {
    let stack = cx.rt().stack();
    let caller = stack.fp();
    if cx.budget <= 0 && slow::interrupt(cx, caller) == 0 {
        return Err(Throw);
    }
    let saved_scratch = stack.scratch_top();
    let base = call::top_of(cx, caller);
    // SAFETY: `caller` is the published top frame (or null), `base` is above it and its
    // scratch Values (`top_of`), `arg` reads live Values, `b_callee` checked the slot.
    let r = unsafe { run_b(cx, base, caller, f, fi, this, argc, arg) };
    stack.set_fp(caller);
    if saved_scratch.is_null() {
        stack.clear_scratch();
    } else {
        stack.set_scratch_top(saved_scratch);
    }
    r
}
#[cfg(feature = "spike-native")]
/// Installs the placement (b) code `code` (its first byte is the entry) for the function `f`
/// (P4-PLACEMENT-B, plan-v6 D3): one dispatch slot write of kind `DispatchKind::Opt` and a
/// [`CodeEntry`] of that kind. The Opt byte is the spike's (b) marker only, so placement (a)
/// ([`install_native`], Baseline/AotBaseline) and (b) can run in one process; a production
/// (b) would use Baseline (the kind bytes are an H14/H35 contract). From then on:
///
/// | Caller | Path |
/// |---|---|
/// | T0 call, hot (`call_fast`) | frame push, then the stub byte `OP_ENTER_B`: a tail jump into the code with `(cx, pc, fp, acc)` |
/// | T0 call, cold (`slow::call`: budget poll, feedback threshold, prefixed call, spread, bound) | frame push, then `OP_ENTER_B` (no Rust recursion) |
/// | `call_any` from native code, [`call_from_rust`] | a nested dispatch from `OP_ENTER_B` (return pc = the `Exit` stub) |
/// | the match loop (`Dispatch::Match`) | the bytecode (D4) |
/// | `[[Construct]]`, a call from Rust through `call::call_with` (`Cx::call`, builtins) | "not implemented", as for placement (a) |
///
/// Refused before the slot changes, as [`install_native`]: not bytecode, a class constructor,
/// a generator function, a function that already has native code, a range the registry
/// refuses.
///
/// # Safety
/// `code.start` is the entry of code with the T0 handler ABI (`interp::Handler`: `(cx, pc, fp,
/// acc)`, the Rust ABI on aarch64, `sysv64` on x86-64) that runs `f`'s bytecode against the
/// frame `fp` it is entered with: it reads `cx` only through the [`layout`] offsets, calls
/// only [`RuntimeTable`] functions, keeps every callee-saved register, and leaves only by a
/// tail jump to `cx.table[*pc]` with `(cx, pc, fp', acc)`: after a `Return`, the frame's
/// return pc and caller fp; after a table result of 0, the state that
/// [`RuntimeTable::unwind`] set. The code stays mapped and unchanged until
/// [`uninstall_native`] or the isolate drops.
pub unsafe fn install_native_b(
    iso: &Isolate,
    f: Value,
    code: Range<usize>,
) -> Result<(), InstallError> {
    // SAFETY: the caller's contract.
    unsafe { install_b_info(iso, bytecode_info(f)?, code) }
}

/// `install_native_b` for the bytecode FunctionInfo `fi` (also install by function id).
///
/// # Safety
/// As `install_native_b`, for the function of `fi`.
unsafe fn install_b_info(
    iso: &Isolate,
    fi: &FunctionInfo,
    code: Range<usize>,
) -> Result<(), InstallError> {
    if fi.is_class_constructor() {
        return Err(InstallError::ClassConstructor);
    }
    if fi.is_generator() {
        return Err(InstallError::Generator);
    }
    if fi.slot.kind_byte() != DispatchKind::Interp as u8 {
        return Err(InstallError::AlreadyNative);
    }
    let rt: &Runtime = &iso.rt;
    let entry = CodeEntry {
        kind: DispatchKind::Opt,
        start: code.start,
        len: code.end.saturating_sub(code.start),
        function: core::ptr::from_ref(fi).addr(),
    };
    rt.registry
        .borrow_mut()
        .register(entry)
        .map_err(InstallError::Registry)?;
    fi.install(DispatchKind::Opt, code.start, crate::dispatch::FORM_NESTED);
    Ok(())
}

// Keep the frame layout the offsets above describe.
const _: () = {
    assert!(HEADER == 8);
    assert!(slot::PARAM0 == -10 && slot::BYTECODE_OFFSET == -1);
};

// ---- the eager deopt entry (M5-P1 SPIKEC-5; H29, V10-D29 to V10-D32) -----------------------

/// The body of [`RuntimeTable::deopt`]: finds the exit's record in the isolate's deopt side
/// table by the code start (the frame's dispatch slot entry) and `pc`, rebuilds the VM frame
/// `fp` (`deopt::SideTable::deopt`: values, accumulator, counter + 1), publishes `fp` at the
/// resume pc and sets `Cx::out_fp`/`out_pc` there, as [`RuntimeTable::unwind`] does, then
/// returns the accumulator. The shared exit tail-jumps to `cx.table[*out_pc]`, so T0 resumes
/// in the same VM frame; the code stays installed (SCP:128). If the side table refuses (no
/// metadata, no record at `pc`, a value the frame cannot take), the process ends: [`fatal_deopt`]
/// (M5-P1-ORCH-12, H23: an engine invariant broke, so no JS code may catch it, in any mode
/// that runs native code: jitless unit code deopts too; MC-w20-1). GC point if the record has new objects (H29-Q7).
///
/// # Safety
/// As [`rt_deopt`].
unsafe fn deopt_at(cx: &mut Cx, fp: *mut u64, pc: u32, dump: u64, native_fp: u64) -> u64 {
    let start = FrameRef(fp).info().slot.entry();
    // SAFETY: the caller's contract.
    unsafe { deopt_from(cx, start, fp, pc, dump, native_fp) }
}

/// The headers of the inline frames of `resume` above the frame `fp`, as a call writes them. It gives the
/// innermost frame with its FunctionInfo.
///
/// # Safety
/// `fp` is a live frame, and `deopt::rebuild` wrote the slots of these frames.
unsafe fn inline_headers<'a>(
    fp: *mut u64,
    resume: &crate::deopt::Resume,
) -> Result<(*mut u64, &'a FunctionInfo), String> {
    let mut caller = fp;
    // SAFETY: the FunctionInfo of a live frame; those of a unit live as long as the isolate.
    let mut fi: &'a FunctionInfo = unsafe { &*core::ptr::from_ref(FrameRef(fp).info()) };
    let starts = |fi: &FunctionInfo, at: u32| {
        // SAFETY: a bytecode FunctionInfo's code is `code_len` bytes of verified bytecode.
        let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
        let mut all = ep9_bytecode::Instructions::new(code).map_while(Result::ok);
        all.any(|i| i.offset == at)
    };
    for &(base, f) in &resume.frames {
        let at = fp.wrapping_offset(base);
        // SAFETY: `rebuild` wrote the word, a cell.
        let callee = unsafe { *at.offset(slot::CALLEE) };
        if !object::is_function(callee) {
            return Err("the function of an inline frame is none".into());
        }
        // SAFETY: a FUNCTION cell has a live FunctionInfo; those of a unit live as long as the isolate.
        let of: &'a FunctionInfo = unsafe { &*core::ptr::from_ref(object::function_info(callee)) };
        if !of.is_bytecode()
            || (of.register_count, of.parameter_count) != (f.registers, f.params)
            || !starts(fi, f.call)
            || !starts(fi, f.next)
        {
            return Err("an inline frame of another function".into());
        }
        // SAFETY: the header of the frame lies between its arguments and its registers, above `caller`.
        unsafe {
            *caller.offset(slot::BYTECODE_OFFSET) = crate::frame::int32_bits(f.call as i32);
            call::write_call_header::<false>(
                at,
                of,
                callee,
                f.argc,
                caller,
                fi.code.wrapping_add(f.next as usize),
                || object::function_context(callee),
            );
        }
        (caller, fi) = (at, of);
    }
    if !resume.frames.is_empty() && !starts(fi, resume.bytecode) {
        return Err("an inline frame goes on at no instruction".into());
    }
    Ok((caller, fi))
}

/// [`deopt_at`] for the code whose first byte is at `start`.
///
/// # Safety
/// As [`rt_deopt`], and the exit is one of the code at `start`.
unsafe fn deopt_from(
    cx: &mut Cx,
    start: usize,
    fp: *mut u64,
    pc: u32,
    dump: u64,
    native_fp: u64,
) -> u64 {
    let f = FrameRef(fp);
    let fi = f.info();
    let shape = crate::deopt::FrameShape {
        registers: fi.register_count,
        params: f.argc().max(fi.parameter_count),
    };
    // SAFETY: the shared exit stored x0-x30 at `dump` (caller contract), 8-aligned below sp.
    let regs = unsafe {
        &*core::ptr::with_exposed_provenance::<[u64; crate::deopt::DUMP_REGS]>(dump as usize)
    };
    let exit = crate::deopt::ExitState {
        regs,
        native_fp: core::ptr::with_exposed_provenance(native_fp as usize),
    };
    let function = core::ptr::from_ref(fi).addr();
    let rt = cx.rt();
    // SAFETY: `fp` is the live frame of `fi` with the slots of `shape`; the metadata of the
    // install names only stack words of the exit's native frame (caller contract).
    let r = unsafe { rt.deopt.deopt(start, function, pc, &exit, fp, shape) };
    match r {
        Ok(resume) => {
            // SAFETY: `rebuild` wrote the slots of the inline frames above the live frame `fp`.
            let (fp, fi) = match unsafe { inline_headers(fp, &resume) } {
                Ok(top) => top,
                Err(e) => fatal_deopt(pc, &e),
            };
            // `CodeMeta::read` checked that the offset is an instruction start; `inline_headers` for an inline
            // frame.
            let at = fi.code.wrapping_add(resume.bytecode as usize);
            rt.enter(fp, at);
            let acc = match resume.objects.is_empty() {
                true => resume.acc,
                // SAFETY: the frames are whole, and `f` is the one of the code.
                false => match unsafe { make_objects(cx, f, &resume) } {
                    Ok(acc) => acc,
                    Err(e) => fatal_deopt(pc, &e),
                },
            };
            cx.out_fp = fp;
            cx.out_pc = at;
            acc
        }
        Err(e) => fatal_deopt(pc, &e),
    }
}

/// Makes the objects of `resume` and writes them to their slots, which are in words from the frame `f` of the
/// code. It gives the accumulator. GC point: the values of the fields and the accumulator are in no frame yet, so
/// they stay in an array of this native frame, which the collector scans.
///
/// # Safety
/// `f` is a live frame, `deopt::rebuild` gave `resume` for it, and all frames up to the top one are whole.
unsafe fn make_objects(
    cx: &mut Cx,
    f: FrameRef,
    resume: &crate::deopt::Resume,
) -> Result<u64, String> {
    use crate::deopt::{MOST_FIELDS, ShapeAt};
    let rt = cx.rt();
    let mut held = [Value::UNDEFINED.to_bits(); MOST_FIELDS as usize + 1];
    held[0] = resume.acc;
    let fields = resume.objects.iter().flat_map(|o| &o.fields);
    for (slot, &(_, bits)) in held[1..].iter_mut().zip(fields) {
        *slot = bits;
    }
    let mut next = 1;
    for o in &resume.objects {
        let shape = match o.shape {
            // SAFETY: the code keeps the shape of this id alive.
            ShapeAt::Id(id) => unsafe { rt.heap.shape_cell(ep9_value::ShapeId::new(id)) }
                .to_value()
                .to_bits(),
            ShapeAt::Link(at) => crate::feedback::value_at(f.info(), at)
                .filter(|&v| crate::deopt::is_cell_bits(v) && crate::shape::is_shape(v))
                .ok_or("a new object has no shape")?,
        };
        let size = crate::shape::field_layout(shape).0 as u32 * 8 + layout::OBJECT_FIELDS;
        if o.fields.iter().any(|&(at, _)| at >= size) {
            return Err("a field of a new object is outside of it".into());
        }
        let new = crate::construct_ic::new_of(rt, shape);
        for &(at, _) in &o.fields {
            // The first value of a field of a new object needs no barrier: no GC point since it is there.
            crate::object::init(
                object::cell(new),
                at as usize,
                core::hint::black_box(&held)[next],
            );
            next += 1;
        }
        for &to in &o.to {
            match to {
                // SAFETY: a slot of the live frames (`deopt::rebuild`).
                Some(s) => unsafe { *f.0.offset(s) = new },
                None => held[0] = new,
            }
        }
    }
    Ok(held[0])
}

native_fns! {
    /// [`RuntimeTableTail::deopt_code`](crate::layout::RuntimeTableTail::deopt_code): the exit of T2 code. A GC
    /// point if the record has new objects, and in a unit if a function of its links has no vector (the accumulator
    /// is in a local then); no JS runs.
    ///
    /// # Safety
    /// As [`rt_deopt`]; `dump` has 32 words, and word 31 is the address of the first byte of the code that
    /// leaves. That code was registered with its deopt bytes (`tier::TierCx::register_opt`), and `pc` is the
    /// offset of the stub in it.
    unsafe fn rt_deopt_code(cx: *mut NativeCx, fp: *mut u64, pc: u32, dump: u64, native_fp: u64) -> u64 {
        // SAFETY: caller contract: `cx` is the Cx native code got (see `enter`).
        let cx = unsafe { &mut *cx.cast::<Cx>() };
        let words = core::ptr::with_exposed_provenance::<usize>(dump as usize);
        // SAFETY: caller contract: 32 words.
        let start = unsafe { words.add(crate::deopt::DUMP_REGS).read() };
        // SAFETY: caller contract.
        let acc = unsafe { deopt_from(cx, start, fp, pc, dump, native_fp) };
        let (rt, fi) = (cx.rt(), FrameRef(fp).info());
        // The function whose code it is: `fp` is its frame, also below inline ones.
        if rt.exec.get().tier_table().is_some() && !crate::tier::is_unit_code(rt, start) {
            crate::tier::exited(rt, fi, start);
        } else {
            let slot = rt.deopt.slot_at(start, pc);
            crate::unit_hot::exited(cx, fi, slot, fp);
        }
        acc
    }
}

native_fns! {
    /// [`RuntimeTableTail::new_object`](crate::layout::RuntimeTableTail::new_object): the room of the TLAB has no
    /// place for a new object of optimized code. GC point.
    ///
    /// # Safety
    /// As [`rt_poll`]; the low half of `shape` is the ShapeId of a live fast shape of the kind OBJECT.
    unsafe fn rt_new_object(cx: *mut NativeCx, fp: *mut u64, off: u32, shape: u64) -> u64 {
        // SAFETY: caller contract.
        let (cx, _) = unsafe { enter(cx, fp, off) };
        let rt = cx.rt();
        // SAFETY: caller contract: a live shape has this id.
        let shape = unsafe { rt.heap.shape_cell(ep9_value::ShapeId::new(shape as u32)) };
        crate::construct_ic::new_of(rt, shape.to_value().to_bits())
    }
}

native_fns! {
    /// [`RuntimeTableTail::code_unit`](crate::layout::RuntimeTableTail::code_unit). GC point.
    ///
    /// # Safety
    /// As [`rt_poll`]; `text` is a string and the low half of `index` an int32 that is not negative and below its
    /// length.
    unsafe fn rt_code_unit(cx: *mut NativeCx, fp: *mut u64, off: u32, text: u64, index: u64) -> u64 {
        // SAFETY: caller contract.
        let (cx, _) = unsafe { enter(cx, fp, off) };
        let flat = crate::string::flatten(cx, text);
        let index = index as u32 as usize;
        crate::string::with_text(flat, |t| match t {
            crate::string::JsStr::Latin1(b) => u64::from(b[index]),
            crate::string::JsStr::Utf16(u) => u64::from(u[index]),
        })
    }
}

/// The function `f` of the numbers `x` and `y`: what the builtin of the module `math` with this number computes for
/// two numbers, or `%`.
fn math_of(f: u32, x: f64, y: f64) -> f64 {
    let one: fn(f64) -> f64 = match f {
        6 => return ep9_math::pow_js(x, y),
        22 => return ep9_math::atan2(x, y),
        27 => return ep9_math::hypot2_js(x, y),
        layout::MATH_MOD => return ep9_math::fmod(x, y),
        12 => ep9_math::exp,
        14 => ep9_math::log,
        16 => ep9_math::acos,
        17 => ep9_math::acosh,
        18 => ep9_math::asin,
        19 => ep9_math::asinh,
        20 => ep9_math::atan,
        21 => ep9_math::atanh,
        23 => ep9_math::cbrt,
        24 => ep9_math::cos,
        25 => ep9_math::cosh,
        26 => ep9_math::expm1,
        28 => ep9_math::log1p,
        29 => ep9_math::log10,
        30 => ep9_math::log2,
        31 => ep9_math::sin,
        32 => ep9_math::sinh,
        33 => ep9_math::tan,
        34 => ep9_math::tanh,
        35 => ep9_math::f16round,
        _ => unreachable!("no function of numbers"),
    };
    one(x)
}

native_fns! {
    /// [`RuntimeTableTail::math`](crate::layout::RuntimeTableTail::math).
    ///
    /// # Safety
    /// None: it reads neither the isolate nor the frame.
    unsafe fn rt_math(_cx: *mut NativeCx, _fp: *mut u64, f: u32, x: u64, y: u64) -> u64 {
        let v = math_of(f, f64::from_bits(x), f64::from_bits(y));
        (if v.is_nan() { f64::NAN } else { v }).to_bits()
    }
}

/// A deopt that cannot rebuild its frame (the metadata reader refuses the exit) is fatal:
/// it prints `ep9: fatal: deopt at native offset <pc>: <why>` to stderr and aborts the
/// process (M5-P1-ORCH-12, H23 "Failed deopt"). Never a JS exception: a script's `catch`
/// would hide an engine bug, and no frame state is right to go on from. Every mode that
/// runs native code (jitless unit code too) aborts the same way. An abort, not a panic: a
/// panic hook may not end the process at once, and the table function must not unwind (H23).
#[cold]
#[inline(never)]
fn fatal_deopt(pc: u32, why: &str) -> ! {
    std::eprintln!("ep9: fatal: deopt at native offset {pc}: {why}");
    std::process::abort()
}

/// The body of `NativeCx::install_b_with_deopt` for the bytecode FunctionInfo `fi`.
///
/// # Safety
/// As `NativeCx::install_b_with_deopt`, for the function of `fi`.
unsafe fn install_meta(
    iso: &Isolate,
    fi: &FunctionInfo,
    code: Range<usize>,
    meta: &[u8],
) -> Result<(), String> {
    // SAFETY: a bytecode FunctionInfo's code is `code_len` bytes of verified bytecode.
    let bytecode = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    let starts: Vec<u32> = ep9_bytecode::Instructions::new(bytecode)
        .map_while(Result::ok)
        .map(|i| i.offset)
        .collect();
    let len = code.end.saturating_sub(code.start);
    let function = core::ptr::from_ref(fi).addr();
    let read =
        crate::deopt::CodeMeta::read(len, function, meta, |o| starts.binary_search(&o).is_ok());
    let read = read.map_err(|e| format!("deopt metadata refused: {e}"))?;
    let start = code.start;
    // SAFETY: the caller's contract.
    unsafe { install_b_info(iso, fi, code) }.map_err(|e| format!("install refused: {e:?}"))?;
    iso.rt.deopt.insert(start, read);
    Ok(())
}

/// The exit counters of the code installed for `fi` with deopt metadata.
fn counts_of(iso: &Isolate, fi: &FunctionInfo) -> Option<Vec<u64>> {
    if fi.slot.kind_byte() != DispatchKind::Opt as u8 {
        return None;
    }
    iso.rt.deopt.counters(fi.slot.entry())
}
#[cfg(feature = "spike-native")]
/// The [`NativeTarget`] of the bytecode FunctionInfo `fi` (as [`native_target`] makes it for
/// a function value).
fn target_of<'i>(fi: &'i FunctionInfo) -> NativeTarget<'i> {
    // SAFETY: a bytecode FunctionInfo's code is `code_len` bytes that its loaded unit owns;
    // units live until the isolate drops, and the result borrows the isolate.
    let bytecode = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    let handler_count = fi.loaded_unit().map_or(0, |u| {
        u.unit.functions[fi.function_id as usize].handlers.len() as u32
    });
    NativeTarget {
        name: &fi.name,
        bytecode,
        parameter_count: fi.parameter_count,
        register_count: fi.register_count,
        strict: fi.is_strict(),
        handler_count,
        kind: fi.slot.kind(),
        info: core::ptr::from_ref(fi).addr(),
    }
}

/// The bytecode FunctionInfo of function `id` of the one loaded unit named `file` (install
/// by function id, WI-SC5).
fn info_by_id<'i>(iso: &'i Isolate, file: &str, id: u32) -> Result<&'i FunctionInfo, String> {
    let rt: &Runtime = &iso.rt;
    let fi: *const FunctionInfo = {
        let units = rt.units.borrow();
        let mut named = units.iter().filter(|u| u.file == file);
        let (Some(u), None) = (named.next(), named.next()) else {
            return Err(format!("not one loaded unit named {file:?}"));
        };
        u.infos
            .get(id as usize)
            .ok_or_else(|| format!("{file}: no function {id}"))?
    };
    // SAFETY: a loaded unit is boxed and kept until the isolate drops (`LoadedUnit`), so its
    // FunctionInfo lives as long as the borrow of `iso`; the `units` borrow above only guarded
    // the list, which only grows.
    let fi = unsafe { &*fi };
    if fi.host.is_some() || !fi.is_bytecode() || fi.code.is_null() {
        return Err(format!("{file}: function {id} has no bytecode"));
    }
    Ok(fi)
}
#[cfg(feature = "spike-native")]
/// The deopt part of the spike API (M5-P1 SPIKEC-5), as associated functions of
/// [`NativeCx`] (like `NativeCx::global_value`): `lib.rs` re-exports the free functions of
/// this module by name, and its export list is not this role's to change.
impl NativeCx {
    /// [`install_native_b`] of the code `code` for the function `f`, with the code's deopt
    /// metadata `meta` (the H29 byte form, `deopt.rs`): the shared exit of the code calls
    /// [`RuntimeTable::deopt`], which finds its records here. The metadata is read and
    /// checked first (the reader's refusals, a record pc past the code, a resume offset that
    /// is not an instruction start of `f`'s bytecode); a refusal of the metadata or of the
    /// install leaves `f` in T0. Its exit counters start at 0 ([`NativeCx::deopt_counts`]).
    ///
    /// # Safety
    /// The [`install_native_b`] contract, and: every exit of the code calls
    /// [`RuntimeTable::deopt`] with the code's own VM frame, the stub's offset from the code
    /// start, its register dump (x0-x30) and its frame pointer, and each stack location of
    /// `meta` is a word of that native frame.
    pub unsafe fn install_b_with_deopt(
        iso: &Isolate,
        f: Value,
        code: Range<usize>,
        meta: &[u8],
    ) -> Result<(), String> {
        let fi = bytecode_info(f).map_err(|e| format!("install refused: {e:?}"))?;
        // SAFETY: the caller's contract.
        unsafe { install_meta(iso, fi, code, meta) }
    }

    /// The exit counters (one per record, in record order) of the code installed for `f` by
    /// [`NativeCx::install_b_with_deopt`]; `None` if `f` has no such code.
    pub fn deopt_counts(iso: &Isolate, f: Value) -> Option<Vec<u64>> {
        counts_of(iso, bytecode_info(f).ok()?)
    }

    /// Install by function id (M5-P2 SPIKEC-6, WI-SC5): the [`NativeTarget`] of function `id`
    /// of the loaded unit named `file`. Every function of a loaded unit has its FunctionInfo
    /// from the load on, so this reaches a function that no JS value reaches, such as an
    /// inner closure (navier-stokes' `lin_solve`). Refused unless exactly one loaded unit has
    /// that name and its function `id` is a bytecode function.
    pub fn target_by_id<'i>(
        iso: &'i Isolate,
        file: &str,
        id: u32,
    ) -> Result<NativeTarget<'i>, String> {
        info_by_id(iso, file, id).map(target_of)
    }

    /// [`NativeCx::install_b_with_deopt`] for function `id` of the loaded unit `file` (see
    /// [`NativeCx::target_by_id`]). Every closure of the function, made before or after,
    /// shares the one dispatch slot (H14), so all of them run the code.
    ///
    /// # Safety
    /// As [`NativeCx::install_b_with_deopt`], for that function.
    pub unsafe fn install_b_with_deopt_by_id(
        iso: &Isolate,
        file: &str,
        id: u32,
        code: Range<usize>,
        meta: &[u8],
    ) -> Result<(), String> {
        let fi = info_by_id(iso, file, id)?;
        // SAFETY: the caller's contract.
        unsafe { install_meta(iso, fi, code, meta) }
    }

    /// [`NativeCx::deopt_counts`] for function `id` of the loaded unit `file`.
    pub fn deopt_counts_by_id(iso: &Isolate, file: &str, id: u32) -> Option<Vec<u64>> {
        counts_of(iso, info_by_id(iso, file, id).ok()?)
    }

    /// Reads `meta` as the deopt reader does (the H29 byte form, every refusal of
    /// `deopt::Table::decode`), with no install: the number of records, or why it refuses.
    pub fn check_deopt_meta(meta: &[u8]) -> Result<usize, String> {
        crate::deopt::Table::decode(meta).map(|t| t.records.len())
    }

    // ---- the lazy entry (M6-P2 SPIKEC-10, the short lazy-deopt probe; H29-Q4) ----

    /// The start of the code installed with metadata for function `id` of the loaded unit
    /// `file` (its Opt slot's entry), if it has some.
    pub fn code_start_by_id(iso: &Isolate, file: &str, id: u32) -> Option<usize> {
        let fi = info_by_id(iso, file, id).ok()?;
        (fi.slot.kind_byte() == DispatchKind::Opt as u8).then(|| fi.slot.entry())
    }

    /// The return addresses of the native stack's frame records, from the caller of this
    /// function outward (`deopt::walk_records` from the live x29, at most 4096). Empty on a
    /// target other than Apple AArch64. The probe's backtrace: the walk reads frame records
    /// only, no CFI (a CFI walk through JIT code is the gated part of H29-Q4).
    #[inline(never)]
    pub fn frame_returns() -> Vec<usize> {
        let (Some(fp), Some(end)) = (current_fp(), stack_end()) else {
            return Vec::new();
        };
        // SAFETY: x29 heads the live frame-record chain of this thread (AAPCS64; on macOS
        // arm64 every frame keeps a record and the chain ends at 0), below the stack top `end`.
        let records = unsafe { crate::deopt::walk_records(fp, end, 4096) };
        records.iter().map(|r| r.ret).collect()
    }

    /// The lazy swap (`deopt::swap_returns`): every frame record on the native stack, from
    /// the caller of this function outward, whose return address is the return of a call
    /// site of the code at `code` gets that site's lazy exit instead; `sites` are the
    /// (return offset, lazy exit offset) pairs of the code's call records. Returns each
    /// swapped record's address and its old return address. The code stays installed and its
    /// metadata stays (the lazy exit's call record is read when the call returns); freeing
    /// dead code waits for its last swapped frame (not built).
    ///
    /// # Safety
    /// `code` is code installed with metadata whose call records name `sites`, and each
    /// site's lazy exit restores the call's state as Spike C's does; the caller is nested in
    /// the calls whose frames may be swapped, and none of them has returned yet.
    #[inline(never)]
    pub unsafe fn lazy_swap(code: Range<usize>, sites: &[(u32, u32)]) -> Vec<(usize, usize)> {
        let (Some(fp), Some(end)) = (current_fp(), stack_end()) else {
            return Vec::new();
        };
        // SAFETY: as in `frame_returns`; each record is live (the caller's contract: nested).
        let swapped = unsafe {
            let records = crate::deopt::walk_records(fp, end, 4096);
            crate::deopt::swap_returns(&records, code.start, code.end - code.start, sites)
        };
        swapped.iter().map(|(r, old)| (r.at, *old)).collect()
    }
}

/// The top (highest address) of this thread's stack: the frame-record walks stop there.
/// `None` when the platform cannot tell, so the walks are empty.
fn stack_end() -> Option<usize> {
    ep9_platform::current_thread_stack_bounds()
        .ok()
        .map(|b| b.high)
}

/// x29 now: the head of this thread's frame-record chain. Apple AArch64 only: there the
/// platform ABI makes every frame keep a record and ends the chain at 0, which the safety of
/// `NativeCx::frame_returns` and `NativeCx::lazy_swap` needs. Elsewhere (Linux AArch64
/// code can use x29 as a general register) it is `None`, so the walks are empty.
#[inline(always)]
fn current_fp() -> Option<usize> {
    #[cfg(all(target_arch = "aarch64", target_vendor = "apple"))]
    {
        let fp: usize;
        // SAFETY: reads a register; no memory, no stack, no flags.
        unsafe {
            core::arch::asm!("mov {}, x29", out(reg) fp, options(nomem, nostack, preserves_flags));
        }
        Some(fp)
    }
    #[cfg(not(all(target_arch = "aarch64", target_vendor = "apple")))]
    {
        None
    }
}

#[cfg(test)]
std::thread_local! {
    /// Tests only: how many calls this thread entered through the decode-free T0 entry
    /// (`slow::call` `native_entry`, M2-P3-D21-ENTRY), so a test can tell it from the decode
    /// path.
    pub(crate) static T0_ENTRY_HITS: core::cell::Cell<u64> = const { core::cell::Cell::new(0) };
    /// Tests only: how many times this thread's dispatch reached `OP_ENTER_B` under a threaded
    /// expansion (`b_target`): the hot path, the cold arm and nested runs.
    pub(crate) static B_STUB_ENTRIES: core::cell::Cell<u64> = const { core::cell::Cell::new(0) };
    /// Tests only: how many (b) calls this thread took through the cold arm of `slow::call`.
    pub(crate) static B_COLD_ENTRIES: core::cell::Cell<u64> = const { core::cell::Cell::new(0) };
    /// Tests only: how many A-hot calls (`a_hot_call`) this thread ran.
    pub(crate) static A_HOT_ENTRIES: core::cell::Cell<u64> = const { core::cell::Cell::new(0) };
}

// ---- the production entry (M7-P3 A2-ENTRY; doc 13 §3.4, C-10) ------------------------------
//
// The module is in every build since M7-P3; `jit` is not needed (H27:23). The production part
// is: the process RuntimeTable (`Cx::runtime_table` points at it in every build, MC-w30-8) and
// its table functions, the T0 and Rust entries (`enter_native`, `enter_from_rust`,
// `call_in_its_realm`), the eager deopt entry, and the registry entries below
// (`install_code`, `uninstall_code`). Its first production caller is the A2 unit loader
// (plan v12 §7.3); until then only tests call the Rust entry and the registry entries, and T0
// sends every non-Interp kind cold (`interp/ops.rs` `call_fast`). The spike API (`pub` items,
// placement (b), install with deopt metadata) stays behind `spike-native`.

/// No placement (b) without `spike-native`: no slot is a (b) slot, so `call_at` and
/// `call_in_its_realm` never take the (b) path.
#[cfg(not(feature = "spike-native"))]
#[inline(always)]
pub(crate) fn b_callee<'a>(_callee: u64) -> Option<&'a FunctionInfo> {
    None
}

/// Never called without `spike-native` ([`b_callee`] is always `None` there).
///
/// # Safety
/// None: it only ends the process.
#[cfg(not(feature = "spike-native"))]
#[allow(clippy::too_many_arguments)]
unsafe fn run_b(
    _cx: &mut Cx,
    _base: *mut u64,
    _caller_fp: *mut u64,
    _callee: u64,
    _fi: &FunctionInfo,
    _this: u64,
    _argc: u32,
    _arg: impl Fn(u32) -> u64,
) -> Res<u64> {
    unreachable!("placement (b) needs the spike-native feature")
}

/// The Rust entry of the production path: Call(`f`, `this`, args) from Rust code for a
/// function with native code ([`native_callee`]), through [`enter_from_rust`] (an entry frame
/// with the `Exit` stub as its return pc, the stack and budget checks, the realm switch, and
/// the D20 state rule: the top frame, the scratch top and `Cx::out_fp`/`out_pc` are put back
/// on every exit). `None` if `f` has no native code: the caller takes the T0 path
/// (`call::call_with`). `arg(i)` gives valid Value bits for `i < argc`; it is read before the
/// first GC point.
#[cfg_attr(feature = "spike-native", allow(dead_code))] // first caller: the A2 unit loader
pub(crate) fn call_native(
    cx: &mut Cx,
    f: u64,
    this: u64,
    argc: u32,
    arg: impl Fn(u32) -> u64,
) -> Option<Res<u64>> {
    let fi = native_callee(f)?;
    let (out_fp, out_pc) = (cx.out_fp, cx.out_pc);
    let r = enter_from_rust(cx, f, fi, this, argc, arg);
    // Nested T0 calls under native code set them (`slow::call`); put them back.
    cx.out_fp = out_fp;
    cx.out_pc = out_pc;
    Some(r)
}

/// The registry entries of native code (H14; doc 13 §3.4): installs the code `code` (its
/// first byte is the entry) of kind `kind` for the bytecode function `fi`, as one dispatch
/// slot write (every closure of the function shares the slot) plus one [`CodeEntry`] in the
/// isolate's code registry (the pc lookup of stack walks, Error.stack, the profiler and the
/// deoptimizer). From then on [`native_callee`] names the function (a class constructor: only
/// [`native_construct_callee`]), so `call_any` and the Rust entry enter the code. Refused
/// before the slot or the registry changes: a kind other than Baseline or AotBaseline (Opt is
/// the spike's placement (b) marker), a function that is not bytecode (a host function), a
/// class constructor that [`installs_class_code`] refuses (M8-P4, MC-w29-8 step 2), a sync or
/// async generator function (but for T1 code), a function that already has native code, and an
/// empty range or one that overlaps a registered range. Returns the new entry.
///
/// The check trusts `code` and `kind`: it reads no byte of the code. The unwind information of
/// the code is the installer's (`ep9_platform::unwind`; H28): this entry only names the range.
///
/// # Safety
/// `code.start` is the entry of a function with the [`NativeEntry`] ABI that runs the bytecode
/// of `fi` against its VM frame and follows the [`RuntimeTable`] rules (0 only with a pending
/// exception, valid Value bits otherwise: from a derived constructor also the HOLE, MC-w33-6).
/// The code stays mapped and unchanged until [`uninstall_code`] or the isolate drops.
// Its first caller: the A2 unit loader (`unit_loader::install_picked`, M7-P4).
pub(crate) unsafe fn install_code(
    rt: &Runtime,
    fi: &FunctionInfo,
    kind: DispatchKind,
    code: Range<usize>,
) -> Result<CodeEntry, InstallError> {
    // The checks and the registry entry are `register_code` (at the end of the file, T1 PR 3):
    // one check list for both. The slot write stays the last step.
    // SAFETY: the caller's contract, which is the contract of `register_code`.
    let entry = unsafe { register_code(rt, fi, kind, code) }?;
    fi.install(kind, entry.start, crate::dispatch::FORM_NESTED);
    Ok(entry)
}

/// Puts the function `fi` back on T0 (slot kind Interp, entry = its bytecode), removes the
/// registry entry that [`install_code`] added and the deopt side-table entry of the code
/// start (V10-D32: a later code at the same start must not read old records), and returns
/// the registry entry. `NotNative` if `fi` runs T0. The caller frees the code only when no
/// frame of it is on the stack.
#[cfg_attr(feature = "spike-native", allow(dead_code))] // first caller: the A2 unit loader
pub(crate) fn uninstall_code(rt: &Runtime, fi: &FunctionInfo) -> Result<CodeEntry, InstallError> {
    if fi.slot.kind_byte() == DispatchKind::Interp as u8 {
        return Err(InstallError::NotNative);
    }
    let start = fi.slot.entry();
    let entry = rt
        .registry
        .borrow_mut()
        .unregister(start)
        .ok_or(InstallError::NotNative)?;
    fi.install_bytecode();
    rt.deopt.remove(start);
    Ok(entry)
}

// The tests of the production entry (every build; the spike-native ones are `tests/native.rs`).
#[cfg(test)]
#[path = "tests/native_entry.rs"]
mod entry_tests;

// ---- the construct entry and the counted Rust entry (M8-P1 A2-CONSTRUCT) -------------------
//
// At the end of the file, so no cited line above moves (plan v13 W-pre F1). `enter_native`,
// `enter_from_rust` and their callers keep their form.

/// [`enter_native`] with `new_target`: a `[[Construct]]` (`new_target` is not undefined;
/// M8-PLAN-D25, MC-w29-8 steps 1 and 2) or a call (`new_target` undefined), with the entry count
/// of a Rust entry when `count` is set (M8-PLAN-D26). The callee `callee` (`fi`, from
/// [`native_callee_for`]: a class constructor only for a construct) gets its frame at `base`:
///
/// - a construct: the receiver `this` is the one the caller made (§10.2.2 step 5: no
///   OrdinaryCallBindThis), new.target goes into `slot::NEW_TARGET` (fp - 3, H14-Q1) and the
///   frame gets the construct bit (`call::push_frame`), as for a T0 constructor; the result
///   is the body's value as native code gave it, and the caller applies §10.2.2 steps 10-12
///   (`call::construct_result`), as `call::construct_function_object` does after a T0 body;
/// - a call: OrdinaryCallBindThis as in [`enter_native`].
///
/// With `count`, the frame is published first and the call counts as `slow::count_entry`
/// counts the entry from Rust of a T0 callee (`interp::run`): `feedback::ensure` for a unit's
/// entry code, else `feedback::count_call`. GC point: the published frame holds the callee,
/// the receiver, the arguments and new.target. The T0 caller (`slow::call`) counts before the
/// push instead (`count` false), as for a T0 callee. Native code never counts its own calls.
///
/// # Safety
/// As [`enter_native`]; for a construct `this` is an object (or the hole for a derived
/// constructor) that the caller keeps alive.
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn enter_native_with(
    cx: &mut Cx,
    base: *mut u64,
    caller_fp: *mut u64,
    return_pc: *const u8,
    callee: u64,
    fi: &FunctionInfo,
    this: u64,
    argc: u32,
    arg: impl Fn(u32) -> u64,
    new_target: u64,
    count: bool,
) -> Res<u64> {
    let rt = cx.rt();
    // A construct binds no `this`; a call: OrdinaryCallBindThis as in `enter_native` (no GC
    // point before the push, `arg` may read memory that the GC does not scan).
    let bound = if new_target == UNDEFINED {
        call::try_bind_this(fi, this, rt.global())
    } else {
        Some(this)
    };
    // SAFETY: caller contract (the `push_frame` contract).
    let nfp = unsafe {
        call::push_frame(
            base,
            cx.stack_limit,
            fi,
            callee,
            bound.unwrap_or(this),
            argc,
            arg,
            caller_fp,
            entry_return_pc(fi, return_pc),
            object::function_context(callee),
            new_target,
        )
    };
    cx.budget -= 1; // 1 unit per call, also when the frame does not fit (R3-2; D1).
    let Some(nfp) = nfp else {
        return stack_overflow(cx);
    };
    if bound.is_none() {
        // SAFETY: as in `enter_native`: `nfp` is the frame just pushed at `base`, above every
        // live frame and scratch Value, and not published yet.
        unsafe { wrap_receiver(cx, nfp, this) }?;
    }
    rt.stack().set_fp(nfp);
    // As in `enter_native`: native code runs with no scratch area.
    rt.stack().clear_scratch();
    if count && fi.feedback.get().is_null() {
        // The entry count of a Rust entry (`interp::run`): `nfp` is the published top frame
        // and `fi.code` its first bytecode instruction (offset 0).
        slow::count_entry(cx, nfp, fi.code);
    }
    // SAFETY: as in `enter_native` (caller contract: the slot entry has the `NativeEntry` ABI).
    let entry: NativeEntry = unsafe {
        core::mem::transmute::<*const (), NativeEntry>(core::ptr::with_exposed_provenance(
            fi.slot.entry(),
        ))
    };
    // SAFETY: `nfp` is the frame of `fi` that was just pushed and published.
    let r = crate::native::run_entry!(cx, fi, entry, nfp);
    rt.stack().set_fp(caller_fp);
    if r == 0 {
        debug_assert!(
            rt.pending() != 0,
            "native code of {:?} returned 0 without a pending exception",
            fi.name
        );
        return Err(Throw);
    }
    Ok(r)
}

/// [`enter_from_rust`] through [`enter_native_with`]: the entry from Rust of the general
/// paths (`call::call_function_object`, through `call_native_from_rust`), a call or a
/// construct (`new_target`), counted as `slow::count_entry` counts a T0 callee (M8-PLAN-D26).
/// The same stack and budget checks, realm switch and D20 state rule as [`enter_from_rust`].
/// For a construct the caller made the receiver `this` and checks the result
/// (`call::construct_function_object`).
pub(crate) fn enter_from_rust_with(
    cx: &mut Cx,
    f: u64,
    fi: &FunctionInfo,
    this: u64,
    argc: u32,
    arg: impl Fn(u32) -> u64,
    new_target: u64,
) -> Res<u64> {
    let rt = cx.rt();
    if !rt.native_stack_ok() {
        return stack_overflow(cx);
    }
    let stack = rt.stack();
    let caller = stack.fp();
    // The interrupt poll of a function entry from Rust (`call::poll`).
    if cx.budget <= 0 && slow::interrupt(cx, caller) == 0 {
        return Err(Throw);
    }
    let saved_scratch = stack.scratch_top();
    let base = call::top_of(cx, caller);
    // A function of another realm runs in its realm (H22-Q3), as `call_function_object`.
    let saved_realm = realm::enter_realm_of(cx, f);
    // SAFETY: as in `enter_from_rust`: `caller` is the published top frame (or null at the
    // outermost entry), `base` the first free slot above it and its scratch Values, `arg`
    // reads live Values for `i < argc`, `native_callee` checked the slot of `fi`, and a
    // construct's receiver is kept alive by the caller (`construct_function_object`).
    let r = unsafe {
        enter_native_with(
            cx,
            base,
            caller,
            EXIT_STUB.as_ptr(),
            f,
            fi,
            this,
            argc,
            arg,
            new_target,
            true,
        )
    };
    realm::leave(cx, saved_realm);
    // Put back the frame state this call found, on every exit (as `enter_from_rust`).
    stack.set_fp(caller);
    if saved_scratch.is_null() {
        stack.clear_scratch();
    } else {
        stack.set_scratch_top(saved_scratch);
    }
    r
}

// ---- the recording entries (M8-P2 A2-CUT, MC-w20-4 (3); doc 13:349) -----------------------

/// The internal error for a site whose slot is not the one the instruction at `off` names, or
/// whose instruction is not of the entry's kind. Returns 0.
fn bad_site(cx: &mut Cx, off: u32, slot: u64) -> u64 {
    throw_error(
        cx,
        ErrorKind::Error,
        &format!(
            "ep9 internal error: native code passed site slot {slot} at bytecode offset {off}"
        ),
    );
    0
}

native_fns! {
    /// [`RuntimeTable::alloc_site`]: `literal_site::native_alloc_site`. GC point (the
    /// handler, a kind transition): `result` lives in this frame's argument.
    ///
    /// # Safety
    /// As [`rt_poll`]; `result` is a live value.
    unsafe fn rt_alloc_site(cx: *mut NativeCx, fp: *mut u64, off: u32, slot: u64, result: u64) -> u64 {
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        let Some(pc) = pc else {
            return bad_offset(cx, off);
        };
        let fi = FrameRef(fp).info();
        if crate::literal_site::native_alloc_site(cx.rt(), fi, pc, slot, result) {
            result
        } else {
            bad_site(cx, off, slot)
        }
    }

    /// [`RuntimeTable::clone_widen`]: `literal_site::native_clone_widen`. Not a GC point.
    ///
    /// # Safety
    /// As [`rt_poll`]; `source` and `result` are live values.
    unsafe fn rt_clone_widen(
        cx: *mut NativeCx,
        fp: *mut u64,
        off: u32,
        slot: u64,
        source: u64,
        result: u64,
    ) -> u64 {
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        let Some(pc) = pc else {
            return bad_offset(cx, off);
        };
        let fi = FrameRef(fp).info();
        if crate::literal_site::native_clone_widen(cx.rt(), fi, pc, slot, source, result) {
            result
        } else {
            bad_site(cx, off, slot)
        }
    }
}

// ---- class constructors (M8-P4 A2-GATE; MC-w29-8 step 2, the MC-w33-6 contract) -------------
//
// At the end of the file, so no cited line above moves. `native_callee` keeps its form: every
// call path keeps refusing a class constructor, so `[[Call]]` of one throws its TypeError first.

/// True if [`install_code`] takes a class constructor with code of kind `kind`: Baseline T1
/// code (route T1-CLASS-CTOR) or AotBaseline unit code (the A2 loader,
/// `unit_loader::install_picked`), in a build without the feature `spike-native`. Such code runs
/// the bytecode of the constructor and returns as the MC-w33-6 contract says (M7-P5-D7): a
/// derived constructor returns its `this` binding, the HOLE before `super()`, and the caller of
/// `new` checks it (`call::construct_result`, in its realm, or T1 form T `return_exit` falling
/// through to `OP_CONSTRUCT_RETURN` when the stub receiver is the HOLE).
/// Refused: every class constructor in a `spike-native` build: its T0 `call_fast` sends an
/// AotBaseline slot to `hot_stub` with no class-constructor check (`interp/ops.rs` `call_fast`
/// of that build and its doc: "never class constructors (the installs refuse them)"), so `C()`
/// would run the body.
pub(crate) const fn installs_class_code(kind: DispatchKind) -> bool {
    !cfg!(feature = "spike-native")
        && matches!(kind, DispatchKind::Baseline | DispatchKind::AotBaseline)
}

/// The FunctionInfo of `callee` if a `[[Construct]]` enters it natively: [`native_callee`], or
/// a class constructor (not a host function) with a Baseline or AotBaseline slot, which only
/// [`install_code`] / [`register_code`] writes for one ([`installs_class_code`]). The construct
/// paths use it: `slow::call` (`construct_native_cold`) and the Rust entry
/// (`call::call_native_from_rust` through [`native_callee_for`]). A call path never does.
pub(crate) fn native_construct_callee<'a>(callee: u64) -> Option<&'a FunctionInfo> {
    if let Some(fi) = native_callee(callee) {
        return Some(fi);
    }
    if !object::is_function(callee) {
        return None;
    }
    let fi = object::function_info(callee);
    let k = fi.slot.kind_byte();
    let native = k == DispatchKind::Baseline as u8 || k == DispatchKind::AotBaseline as u8;
    (native && fi.host.is_none() && fi.is_class_constructor()).then_some(fi)
}

/// [`native_callee`] for a call (`new_target` undefined), [`native_construct_callee`] for a
/// construct: the callee finder of an entry that serves both (`call::call_native_from_rust`).
pub(crate) fn native_callee_for<'a>(callee: u64, new_target: u64) -> Option<&'a FunctionInfo> {
    if new_target == UNDEFINED {
        native_callee(callee)
    } else {
        native_construct_callee(callee)
    }
}

// ---- the registry half of `install_code` (T1 PR 3, route TIER-JITDUMP-SEAT) -----------------
//
// At the end of the file, so no cited line above moves (`install_code` keeps line 1647).

/// The registry half of [`install_code`]: every check of it, then the [`CodeEntry`] in the
/// isolate's code registry. It writes no slot: the caller writes it last
/// ([`install_code`], or `tier::Registered::commit` after the profiler step, H38 D6). Refused
/// as [`install_code`] refuses, before the registry changes.
///
/// # Safety
/// As [`install_code`]. Also: until the slot write, the caller keeps the entry or takes it
/// back (`CodeRegistry::unregister` of its start).
pub(crate) unsafe fn register_code(
    rt: &Runtime,
    fi: &FunctionInfo,
    kind: DispatchKind,
    code: Range<usize>,
) -> Result<CodeEntry, InstallError> {
    if !matches!(kind, DispatchKind::Baseline | DispatchKind::AotBaseline) {
        return Err(InstallError::Kind(kind));
    }
    if fi.host.is_some() || !fi.is_bytecode() || fi.code.is_null() {
        return Err(InstallError::NotBytecode);
    }
    if fi.is_class_constructor() && !installs_class_code(kind) {
        return Err(InstallError::ClassConstructor);
    }
    if fi.slot.kind_byte() != DispatchKind::Interp as u8 {
        return Err(InstallError::AlreadyNative);
    }
    let entry = CodeEntry {
        kind,
        start: code.start,
        len: code.end.saturating_sub(code.start),
        function: core::ptr::from_ref(fi).addr(),
    };
    rt.registry
        .borrow_mut()
        .register(entry)
        .map_err(InstallError::Registry)?;
    Ok(entry)
}

// ---- T1 stage S4b PR 4a: RuntimeTable entries 14-19 (the S4 design §4, §5, §9, §11 row 5) ---
//
// At the end of the file, so no cited line above moves (the 2 lines of the table literal and
// of `ENTRIES` keep the lines below them in place). The entries and their result rules:
// `layout::RuntimeTableTail`.
//
// ```text
// T1 code (form N) --class S--> step1(cx, fp, off, acc) --> enter --> RETURN_PC of fp = Exit stub
//   --> step_one::step (one arm of the match loop) --> RETURN_PC back --> acc | 0 + Cx.out_*
// --class F--> family_number / family_access: the family test, then the same as step1
// --leave----> run_t0(cx, fp, off, acc): Cx.out_pc = Exit stub    --> acc
//                                        Cx.out_fp below fp       --> pend acc again, 0
//                                        else: RETURN_PC of fp = Exit stub, T0 runs from
//                                        (out_pc, out_fp, acc) until fp returns --> its result
// --a call in the window--> record_call(cx, fp, off, slot) --> profile::record_call
// --a back edge at budget 0--> poll_loop(cx, fp, off, slot) --> record_jump_loop, interrupt_at
// ```

/// The tail of the process table (`RuntimeTable::tail`, entries 14 on).
const RUNTIME_TABLE_TAIL: crate::layout::RuntimeTableTail = crate::layout::RuntimeTableTail {
    step1: rt_step1,
    run_t0: rt_run_t0,
    record_call: rt_record_call,
    poll_loop: rt_poll_loop,
    family_number: rt_family_number,
    family_access: rt_family_access,
    construct: rt_construct,
    unwind_frame: rt_unwind_frame,
    call_push: rt_call_lean,
    call_frame: rt_call_frame,
    access_push: rt_access_push,
    construct_frame: rt_construct_frame,
    call_site: crate::t1_call::call_site,
    resume_site: crate::t1_call::resume_site,
    access_frame: rt_access_kept,
    steps: &crate::interp::step_op::TABLE,
    construct_site: crate::t1_call::construct_site,
    placed_site: crate::t1_call::placed_site,
    access_site: crate::t1_call::access_site,
    deopt_code: rt_deopt_code,
    new_object: rt_new_object,
    math: rt_math,
    code_unit: rt_code_unit,
};

/// The entries from 14 on in declaration order (the tail of `RuntimeTable::ENTRIES`).
#[cfg(feature = "spike-native")]
const TAIL_ENTRIES: [(&str, usize, &str); 23] = [
    ("step1", layout::RT_STEP1, "RtFn1"),
    ("run_t0", layout::RT_RUN_T0, "RtFn1"),
    ("record_call", layout::RT_RECORD_CALL, "RtFn1"),
    ("poll_loop", layout::RT_POLL_LOOP, "RtFn1"),
    ("family_number", layout::RT_FAMILY_NUMBER, "RtFn1"),
    ("family_access", layout::RT_FAMILY_ACCESS, "RtFn1"),
    ("construct", layout::RT_CONSTRUCT, "RtFn1"),
    ("unwind_frame", layout::RT_UNWIND_FRAME, "RtFn0"),
    ("call_push", layout::RT_CALL_PUSH, "RtFn1"),
    ("call_frame", layout::RT_CALL_FRAME, "RtFn1"),
    ("access_push", layout::RT_ACCESS_PUSH, "RtFn1"),
    ("construct_frame", layout::RT_CONSTRUCT_FRAME, "RtFn1"),
    ("call_site", layout::RT_CALL_SITE, "RtSite"),
    ("resume_site", layout::RT_RESUME_SITE, "RtSite"),
    ("access_frame", layout::RT_ACCESS_FRAME, "RtFn3"),
    ("steps", layout::RT_STEPS, "*const [RtFn1; 256]"),
    ("construct_site", layout::RT_CONSTRUCT_SITE, "RtSite"),
    ("placed_site", layout::RT_PLACED_SITE, "RtSite"),
    ("access_site", layout::RT_ACCESS_SITE, "RtSite"),
    ("deopt_code", layout::RT_DEOPT_CODE, "RtFn2"),
    ("new_object", layout::RT_NEW_OBJECT, "RtFn1"),
    ("math", layout::RT_MATH, "RtFn2"),
    ("code_unit", layout::RT_CODE_UNIT, "RtFn2"),
];

/// The length of `RuntimeTable::ENTRIES`: the 14 entries of its literal, then [`TAIL_ENTRIES`].
#[cfg(feature = "spike-native")]
const ENTRY_COUNT: usize = 14 + TAIL_ENTRIES.len();

/// `head` (entries 0-13), then [`TAIL_ENTRIES`].
#[cfg(feature = "spike-native")]
const fn with_tail(
    head: [(&'static str, usize, &'static str); 14],
) -> [(&'static str, usize, &'static str); ENTRY_COUNT] {
    let mut all = [("", 0, ""); ENTRY_COUNT];
    let mut i = 0;
    while i < ENTRY_COUNT {
        all[i] = if i < 14 {
            head[i]
        } else {
            TAIL_ENTRIES[i - 14]
        };
        i += 1;
    }
    all
}

/// The `Exit` stub as the return pc of frame `fp` (the entry-frame form, S4 design §5), while a
/// step entry or the T0 run of `run_t0` runs: `error::unwind` then stops at `fp` (the exception
/// stays pending, `Cx::out_pc` is the stub) and a `Return` of `fp` goes to the stub, so no state
/// of a frame below `fp` comes back to T1 code. A stack trace reads the caller's offset from its
/// offset slot instead (`error::capture`), which the caller's call wrote (`Runtime::enter`).
/// Gives the return pc word to put back ([`restore_return_pc`]).
///
/// # Safety
/// `fp` is a live frame.
unsafe fn exit_as_return_pc(fp: *mut u64) -> u64 {
    // SAFETY: caller contract: the header slot of a live frame.
    unsafe {
        let saved = *fp.offset(slot::RETURN_PC);
        *fp.offset(slot::RETURN_PC) = crate::frame::native_of(EXIT_STUB.as_ptr());
        saved
    }
}

/// Puts back the return pc word `saved` of frame `fp` ([`exit_as_return_pc`]). After a
/// `Return` of `fp` the slot is above the top frame, and the write is dead. A word that is not the
/// `Exit` stub stays: a form T frame kept its return pc ([`step_return_pc`]), and a debugger can have
/// changed that one while the step ran (`debug/frames.rs`, `debug/leave.rs`).
///
/// # Safety
/// `fp` is the frame of [`exit_as_return_pc`], and no frame was pushed over its header.
unsafe fn restore_return_pc(fp: *mut u64, saved: u64) {
    // SAFETY: caller contract.
    unsafe {
        let word = fp.offset(slot::RETURN_PC);
        if *word == crate::frame::native_of(EXIT_STUB.as_ptr()) {
            *word = saved;
        }
    }
}

/// The step result of an internal error (already thrown): the `Exit` stub with accumulator 0.
fn step_exit(cx: &mut Cx, fp: *mut u64) -> u64 {
    let to = (fp, EXIT_STUB.as_ptr(), 0);
    crate::interp::dsl::step_result(cx, fp, core::ptr::null(), to)
}

/// The generic step ([`step_generic`]) and the errors of [`step_lean`]: [`enter`], the family
/// test (`None`: no test), then `step_one::step` with the return pc from [`step_return_pc`].
///
/// # Safety
/// As [`rt_step1`].
unsafe fn step_entry(
    cx: *mut NativeCx,
    fp: *mut u64,
    off: u32,
    acc: u64,
    family: Option<crate::tier::Family>,
) -> u64 {
    // SAFETY: caller contract.
    let (cx, pc) = unsafe { enter(cx, fp, off) };
    let Some(pc) = pc else {
        bad_offset(cx, off);
        return step_exit(cx, fp);
    };
    #[cfg(debug_assertions)]
    {
        if !insn_start(fp, off) {
            not_a_start(cx, off);
            return step_exit(cx, fp);
        }
    }
    if let Some(want) = family {
        // SAFETY: `pc` lies in verified bytecode (`enter`), and a prefix is followed by its
        // opcode byte.
        let b = unsafe { *pc };
        let op = match Opcode::from_u8(b).and_then(Opcode::prefix_scale) {
            // SAFETY: as above.
            Some(_) => Opcode::from_u8(unsafe { *pc.add(1) }),
            None => Opcode::from_u8(b),
        };
        if op.and_then(crate::tier::family_of) != Some(want) {
            let name = op.map_or_else(|| format!("byte {b}"), |o| format!("{o:?}"));
            let msg = format!(
                "ep9 internal error: native code passed opcode {name} at bytecode offset {off} \
                 to the {want:?} family entry"
            );
            throw_error(cx, ErrorKind::Error, &msg);
            return step_exit(cx, fp);
        }
    }
    // SAFETY: `fp` is the live frame of the caller (caller contract); the step pushes frames
    // above it only. (Form T code keeps its return pc: `step_return_pc`, the CALL car.)
    let saved = unsafe { step_return_pc(fp) };
    // SAFETY: `pc` is an instruction start of verified code in the live frame `fp`, which
    // `enter` published.
    let r = unsafe { crate::interp::step_one::step(cx, pc, fp, acc) };
    // SAFETY: as above.
    unsafe { restore_return_pc(fp, saved) };
    crate::debug::after_step(cx, fp, pc, r)
}

/// The instruction at `off` of frame `fp` and its feedback slot operand, for a recording
/// entry: `None` if `off` holds no instruction or the instruction is not one of `ok`.
///
/// `off` must be an instruction start (for a `Wide` or `ExtraWide` instruction, its prefix
/// byte): the caller's duty, in the `# Safety` lines of the entries (the H13 offset rule,
/// H13:172). `decode_at` decodes from any byte, so at an operand byte or at the opcode byte
/// after a prefix it reads another instruction at another width. Debug builds check it before
/// the call (`insn_start`).
fn site_insn(
    fp: *mut u64,
    off: u32,
    ok: impl Fn(Opcode) -> bool,
) -> Option<(ep9_bytecode::Instruction<'static>, u64)> {
    let fi = FrameRef(fp).info();
    // SAFETY: the code of a bytecode FunctionInfo is `code_len` bytes of verified bytecode
    // that lives as long as the function (`enter` checked that `off` lies in it).
    let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    let insn = ep9_bytecode::decode_at(code, off).ok()?;
    if !ok(insn.opcode) {
        return None;
    }
    let operands = insn.opcode.info().operands;
    let i = operands
        .iter()
        .position(|o| matches!(o.kind, ep9_bytecode::OperandKind::Slot))?;
    let slot = u64::from(insn.operand(i) as u32);
    Some((insn, slot))
}

/// Debug builds: whether `off` is an instruction start of the function of frame `fp`: the walk
/// from offset 0 lands on it (the `literal_site::site_slot` form; a decode error is false).
/// Release builds take `off` on trust (the `# Safety` lines of entries 14-21): the walk is
/// O(code length) per call, and entries 14, 16, 18 and 19 run at each T1 step, call and miss.
/// The producer passes `insn.offset` of `ep9_bytecode::Instructions` (or 0), and every debug
/// run of T1 code checks each call of entries 14 and 16-20 here.
#[cfg(debug_assertions)]
fn insn_start(fp: *mut u64, off: u32) -> bool {
    let fi = FrameRef(fp).info();
    // SAFETY: as in `site_insn`.
    let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    let mut at = 0;
    while at < off {
        match ep9_bytecode::decode_at(code, at) {
            Ok(insn) => at = insn.next_offset(),
            Err(_) => return false,
        }
    }
    at == off
}

/// Debug builds: the internal error for an `off` inside an instruction (`insn_start` is
/// false). Returns 0.
#[cfg(debug_assertions)]
fn not_a_start(cx: &mut Cx, off: u32) -> u64 {
    throw_error(
        cx,
        ErrorKind::Error,
        &format!(
            "ep9 internal error: native code passed bytecode offset {off}, which is not an \
             instruction start"
        ),
    );
    0
}

native_fns! {
    /// [`RuntimeTableTail::step1`](crate::layout::RuntimeTableTail::step1).
    ///
    /// # Safety
    /// As [`rt_poll`]; `off` is an instruction start of the function of `fp` (for a `Wide` or
    /// `ExtraWide` instruction, its prefix byte): debug builds refuse another offset
    /// (`insn_start`).
    unsafe fn rt_step1(cx: *mut NativeCx, fp: *mut u64, off: u32, acc: u64) -> u64 {
        // SAFETY: caller contract.
        unsafe { step_lean(cx, fp, off, acc, None) }
    }

    /// [`RuntimeTableTail::run_t0`](crate::layout::RuntimeTableTail::run_t0).
    ///
    /// # Safety
    /// As [`rt_poll`]; `off` is an instruction start of the function of `fp` (for a `Wide` or
    /// `ExtraWide` instruction, its prefix byte; not checked: the entry does not decode at
    /// `off`); `Cx::out_fp` and `Cx::out_pc` hold the state that the last step entry or
    /// `unwind` gave, and `acc` is its accumulator.
    unsafe fn rt_run_t0(cx: *mut NativeCx, fp: *mut u64, off: u32, acc: u64) -> u64 {
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        if pc.is_none() {
            return bad_offset(cx, off);
        }
        let (to_fp, to_pc) = (cx.out_fp, cx.out_pc);
        if core::ptr::eq(to_pc, EXIT_STUB.as_ptr()) {
            // A return of `fp` (the result), or an exception that left it (0, pending).
            return acc;
        }
        if to_fp.addr() < fp.addr() {
            // `unwind` found a handler in a frame below `fp` (it took the exception): pend it
            // again, so the native caller unwinds from its own instruction to that handler.
            return cx.rt().throw_value(acc);
        }
        // SAFETY: `fp` is the live frame of the caller; T0 pushes frames above it only.
        let saved = unsafe { exit_as_return_pc(fp) };
        // SAFETY: the state that a step entry or `unwind` gave: `to_pc` is an instruction
        // start of verified code in the live frame `to_fp`, which is `fp` or a frame above
        // it, and `fp` now returns to the `Exit` stub.
        let r = unsafe { crate::interp::run_from(cx, to_pc, to_fp, acc) };
        // SAFETY: as above.
        unsafe { restore_return_pc(fp, saved) };
        r
    }

    /// [`RuntimeTableTail::record_call`](crate::layout::RuntimeTableTail::record_call).
    ///
    /// # Safety
    /// As [`rt_poll`]; `off` is an instruction start of the function of `fp` (for a `Wide` or
    /// `ExtraWide` instruction, its prefix byte): debug builds refuse another offset
    /// (`insn_start`).
    unsafe fn rt_record_call(cx: *mut NativeCx, fp: *mut u64, off: u32, slot: u64) -> u64 {
        use Opcode as O;
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        let Some(pc) = pc else {
            return bad_offset(cx, off);
        };
        #[cfg(debug_assertions)]
        {
            if !insn_start(fp, off) {
                return not_a_start(cx, off);
            }
        }
        let calls = |o: Opcode| {
            matches!(
                o,
                O::CallAnyReceiver
                    | O::CallProperty
                    | O::CallProperty0
                    | O::CallProperty1
                    | O::CallProperty2
                    | O::CallUndefinedReceiver
                    | O::CallUndefinedReceiver0
                    | O::CallUndefinedReceiver1
                    | O::CallUndefinedReceiver2
                    | O::CallWithSpread
            )
        };
        let Some((insn, s)) = site_insn(fp, off, calls).filter(|&(_, s)| s == slot) else {
            return bad_site(cx, off, slot);
        };
        // Operand 0 of each of these opcodes is the callee register.
        let o = insn.operand(0) as isize;
        let r = if o < 0 { o - HEADER as isize } else { o };
        // SAFETY: a register operand of verified code names a slot of the live frame `fp`.
        let callee = unsafe { *fp.offset(r) };
        // SAFETY: `fp` is the live top frame and `pc` its instruction, which ends at
        // `pc + size` (St contract).
        let mut st = unsafe {
            crate::interp::St::new(cx, pc, fp, UNDEFINED, pc.add(insn.size() as usize))
        };
        crate::profile::record_call(&mut st, crate::interp::dsl::FSlot(s as u32), callee);
        crate::frame::TRUE
    }

    /// [`RuntimeTableTail::poll_loop`](crate::layout::RuntimeTableTail::poll_loop).
    ///
    /// # Safety
    /// As [`rt_poll`]; `off` is an instruction start of the function of `fp` (for a `Wide` or
    /// `ExtraWide` instruction, its prefix byte): debug builds refuse another offset
    /// (`insn_start`).
    unsafe fn rt_poll_loop(cx: *mut NativeCx, fp: *mut u64, off: u32, slot: u64) -> u64 {
        // SAFETY: caller contract: `cx` is the `Cx` of this isolate.
        if unsafe { &*cx.cast::<Cx>() }.rt().heap.gc_asked() {
            // SAFETY: the arguments of this function.
            return unsafe { clear_then_poll_loop(cx, fp, off, slot) };
        }
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        let slot = crate::tier::text_polls(cx.rt(), slot);
        let Some(pc) = pc else {
            return bad_offset(cx, off);
        };
        #[cfg(debug_assertions)]
        {
            if !insn_start(fp, off) {
                return not_a_start(cx, off);
            }
        }
        let jump_loop = |o: Opcode| o == Opcode::JumpLoop;
        let Some((insn, s)) = site_insn(fp, off, jump_loop).filter(|&(_, s)| s == slot) else {
            return bad_site(cx, off, slot);
        };
        // SAFETY: as in `rt_record_call`.
        let mut st = unsafe {
            crate::interp::St::new(cx, pc, fp, UNDEFINED, pc.add(insn.size() as usize))
        };
        crate::profile::record_jump_loop(&mut st, crate::interp::dsl::FSlot(s as u32));
        let r = slow::interrupt_at(st.cx, fp, pc);
        let back = off - insn.jump_target().unwrap_or(off);
        let r = crate::debug::after_poll(st.cx, fp, pc.wrapping_sub(back as usize), r);
        crate::tier::after_text_poll(st.cx, fp, r)
    }

    /// [`RuntimeTableTail::family_number`](crate::layout::RuntimeTableTail::family_number).
    ///
    /// # Safety
    /// As [`rt_poll`]; `off` is an instruction start of the function of `fp` (for a `Wide` or
    /// `ExtraWide` instruction, its prefix byte): debug builds refuse another offset
    /// (`insn_start`).
    unsafe fn rt_family_number(cx: *mut NativeCx, fp: *mut u64, off: u32, acc: u64) -> u64 {
        // SAFETY: caller contract.
        unsafe { step_lean(cx, fp, off, acc, Some(crate::tier::Family::Number)) }
    }

    /// [`RuntimeTableTail::family_access`](crate::layout::RuntimeTableTail::family_access).
    ///
    /// # Safety
    /// As [`rt_poll`]; `off` is an instruction start of the function of `fp` (for a `Wide` or
    /// `ExtraWide` instruction, its prefix byte): debug builds refuse another offset
    /// (`insn_start`).
    unsafe fn rt_family_access(cx: *mut NativeCx, fp: *mut u64, off: u32, acc: u64) -> u64 {
        // SAFETY: caller contract.
        unsafe { step_lean(cx, fp, off, acc, Some(crate::tier::Family::Access)) }
    }
}

// ---- T1 entries 20 and 21 (routes T1-CONSTRUCT-RECORD, T1-UNWIND-AT-FP) ----------------------
//
// At the end of the file, so no cited line above moves. The entries and their result rules:
// `layout::RuntimeTableTail`.
//
// ```text
// T1 code (form N) --Construct--> construct(cx, fp, off, acc) --> enter --> RETURN_PC of fp = Exit
//   --> step_one::step: the T0 Construct arm
//         IC hit: writes no site word (as T0)    cold: slow::call -> construct_ic::miss (as T0)
//   --> frames pushed? RETURN_PC of the stub frame = Exit; T0 runs the callee (nested) until
//       the construct ends --> its result | the exception: error::unwind at the Construct pc
//   --> RETURN_PC of fp back --> acc (frame fp, next instruction) | 0 + Cx.out_*
// --throw seam--> unwind_frame(cx, fp, off) --> enter --> RETURN_PC of fp = Exit
//   --> error::unwind stops at fp --> a handler in fp: the exception, out_fp = fp
//                                     none: 0, out_fp = caller of fp, out_pc = Exit (pending)
// ```

/// The name of the opcode at `pc` for an internal error, as `step_entry` names it: the opcode
/// after a prefix, or the byte if it is no opcode.
///
/// # Safety
/// `pc` lies in verified bytecode (`enter`).
unsafe fn opcode_name(pc: *const u8) -> String {
    // SAFETY: caller contract; a prefix is followed by its opcode byte.
    let b = unsafe { *pc };
    let op = match Opcode::from_u8(b).and_then(Opcode::prefix_scale) {
        // SAFETY: as above.
        Some(_) => Opcode::from_u8(unsafe { *pc.add(1) }),
        None => Opcode::from_u8(b),
    };
    op.map_or_else(|| format!("byte {b}"), |o| format!("{o:?}"))
}

native_fns! {
    /// [`RuntimeTableTail::construct`](crate::layout::RuntimeTableTail::construct).
    ///
    /// # Safety
    /// As [`rt_poll`]; `off` is an instruction start of the function of `fp` (for a `Wide` or
    /// `ExtraWide` instruction, its prefix byte): debug builds refuse another offset
    /// (`insn_start`).
    unsafe fn rt_construct(cx: *mut NativeCx, fp: *mut u64, off: u32, acc: u64) -> u64 {
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        let Some(pc) = pc else {
            bad_offset(cx, off);
            return step_exit(cx, fp);
        };
        #[cfg(debug_assertions)]
        {
            if !insn_start(fp, off) {
                not_a_start(cx, off);
                return step_exit(cx, fp);
            }
        }
        let Some((insn, _)) = site_insn(fp, off, |o| o == Opcode::Construct) else {
            // SAFETY: `pc` lies in verified bytecode (`enter`).
            let name = unsafe { opcode_name(pc) };
            let msg = format!(
                "ep9 internal error: native code passed opcode {name} at bytecode offset {off} \
                 to the construct entry"
            );
            throw_error(cx, ErrorKind::Error, &msg);
            return step_exit(cx, fp);
        };
        // SAFETY: `pc` is the start of the instruction `insn` of verified code.
        let end = unsafe { pc.add(insn.size() as usize) };
        // SAFETY: `fp` is the live frame of the caller (caller contract); the arm and the run
        // push frames above it only.
        let saved = unsafe { exit_as_return_pc(fp) };
        // SAFETY: `pc` is an instruction start of verified code in the live frame `fp`, which
        // `enter` published.
        let r = unsafe { crate::interp::step_one::step(cx, pc, fp, acc) };
        let r = if r == 0 && cx.out_fp.addr() > fp.addr() {
            // SAFETY: the arm pushed the frames of the construct above `fp` (the state in
            // `Cx::out_*`), and `fp` returns to the `Exit` stub.
            unsafe { construct_run(cx, fp, pc, end) }
        } else {
            r
        };
        // SAFETY: as above; the frames of the construct are gone, so no frame is above the
        // header of `fp`.
        unsafe { restore_return_pc(fp, saved) };
        crate::debug::after_step(cx, fp, pc, r)
    }

    /// [`RuntimeTableTail::unwind_frame`](crate::layout::RuntimeTableTail::unwind_frame).
    ///
    /// # Safety
    /// As [`rt_poll`], with an exception pending; `off` is an instruction start of the
    /// function of `fp` (for a `Wide` or `ExtraWide` instruction, its prefix byte; not checked:
    /// the entry does not decode at `off`).
    unsafe fn rt_unwind_frame(cx: *mut NativeCx, fp: *mut u64, off: u32) -> u64 {
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        if cx.rt().pending() == 0 {
            // No throw: the frame goes on in T0 for a debugger (`debug/leave.rs`).
            if let Some(acc) = crate::debug::left(cx, fp) {
                return acc;
            }
            // A T1 code bug: unwind with nothing pending. Make it a catchable error.
            let msg = format!("ep9 internal error: native code unwinds at offset {off} with no exception");
            throw_error(cx, ErrorKind::Error, &msg);
        }
        // An offset outside the bytecode unwinds from the function's start, as entry 7 does.
        let pc = pc.unwrap_or(FrameRef(fp).info().code);
        // SAFETY: `fp` is the live frame of the caller (caller contract); the unwind pushes
        // no frame.
        let saved = unsafe { exit_as_return_pc(fp) };
        let r = crate::error::unwind(cx, fp, pc);
        // SAFETY: as above.
        unsafe { restore_return_pc(fp, saved) };
        r
    }
}

/// The T0 arm of [`rt_construct`] pushed the construct stub frame, the callee frame and perhaps those of
/// its parents above `fp` (the state in `Cx::out_*`): T0 runs them until the construct ends, with the
/// `Exit` stub as the return pc of the stub frame, and gives its result. An exception that
/// leaves the callee and the stub is thrown at the `Construct` instruction `pc` of `fp`, which
/// ends at `end` (the step result rule).
///
/// # Safety
/// `fp` is the live frame of the `Construct` at `pc`, its return pc is the `Exit` stub, and the
/// state in `Cx::out_*` is the one the arm gave: a frame above `fp`.
unsafe fn construct_run(cx: &mut Cx, fp: *mut u64, pc: *const u8, end: *const u8) -> u64 {
    let (to_fp, to_pc, to_acc) = (cx.out_fp, cx.out_pc, cx.tier.out_acc);
    // A class with fields and a default constructor has its frames below those of its parent
    // (`slow::call`, `default_fields`): the lowest new frame is the stub frame of this construct.
    let stub = lowest_above(to_fp, fp).filter(|f| f.is_construct_stub(cx.rt()));
    let Some(stub) = stub else {
        // The arm of `Construct` pushes no other frames: a VM bug. The frames above `fp` are
        // dropped (they are above the top frame).
        cx.rt().enter(fp, pc);
        let msg = "ep9 internal error: the construct entry found no construct stub frame above \
                   its frame";
        throw_error(cx, ErrorKind::Error, msg);
        return step_exit(cx, fp);
    };
    // The stub's return pc is the next instruction of `fp`: make it the `Exit` stub, so the run
    // ends when the construct ends. No restore: the run pops the stub (a return or an unwind).
    // SAFETY: `stub` is the live construct stub frame right above `fp`.
    let _ = unsafe { exit_as_return_pc(stub.0) };
    // SAFETY: the state the arm gave: `to_pc` is the instruction of the verified code where the live
    // frame `to_fp` goes on, and the frames from `to_fp` down to the stub, whose return
    // pc is the `Exit` stub, are live.
    let v = unsafe { crate::interp::run_from(cx, to_pc, to_fp, to_acc) };
    // `fp` is the top frame again (the run popped the stub and the callee).
    cx.rt().enter(fp, pc);
    if v != 0 {
        // The construct result (`ConstructReturn` went to the `Exit` stub with it).
        return v;
    }
    // The exception left the callee and the stub (the run stopped at the stub's `Exit`): throw
    // it at the `Construct` instruction, as T0 does after the stub frame pops. The return pc of
    // `fp` is still the `Exit` stub, so the walk stops at `fp`.
    let a = crate::error::unwind(cx, fp, pc);
    let to = (cx.out_fp, cx.out_pc, a);
    crate::interp::dsl::step_result(cx, fp, end, to)
}

// ---- the T1 CALL car: the code form at install (plan D-1) ----------------------------------
//
// At the end of the file, so no cited line above moves.

/// `Ok` if code of kind `kind` may have the form `form`; else `InstallError::Form(form)`.
/// Form N: every kind that [`register_code`] takes. Form T: only [`DispatchKind::Baseline`]
/// (the code of a unit file is form T too, but `unit_hot.rs` puts it into the slot itself), on every OS:
/// on Windows x64 a text has 1 function-table entry and up to 2 more for each resume pad, with rbp as
/// its frame register.
pub(crate) fn form_ok(kind: DispatchKind, form: crate::tier::CodeForm) -> Result<(), InstallError> {
    use crate::tier::CodeForm;
    match form {
        CodeForm::Nested => Ok(()),
        CodeForm::Threaded if kind != DispatchKind::Baseline => Err(InstallError::Form(form)),
        CodeForm::Threaded => Ok(()),
    }
}

/// [`install_code`] for code of the form `form` ([`form_ok`] first). [`install_code`] is this
/// with form N. Only the tests call it: a tier manager installs through
/// `tier::TierCx::register_form`.
///
/// # Safety
/// As [`install_code`], with the ABI of `form` (`tier::TierCx::register_form`).
#[cfg(test)]
pub(crate) unsafe fn install_code_form(
    rt: &Runtime,
    fi: &FunctionInfo,
    kind: DispatchKind,
    form: crate::tier::CodeForm,
    code: Range<usize>,
) -> Result<CodeEntry, InstallError> {
    form_ok(kind, form)?;
    // SAFETY: the caller's contract, which is the contract of `register_code`.
    let entry = unsafe { register_code(rt, fi, kind, code) }?;
    fi.install(kind, entry.start, form.byte());
    Ok(entry)
}

// ---- the T1 CALL car: the targets of the stub bytes 0xFD and 0xFB (S4 design section 5) ---
//
// At the end of the file, so no cited line above moves. The handlers are
// `interp::dsl::expand_native_stubs` (threaded) and the arms of `expand_match` (match loop).

/// True if the slot of `fi` holds form T code: kind Baseline or AotBaseline and the form byte
/// T (plan D-2). `form_ok` lets a tier manager give form T with Baseline only, and `unit_hot.rs` gives it
/// with AotBaseline. The kind test keeps the rule whole.
#[inline(always)]
pub(crate) fn is_threaded(fi: &FunctionInfo) -> bool {
    let k = fi.slot.kind_byte();
    (k == DispatchKind::Baseline as u8 || k == DispatchKind::AotBaseline as u8)
        && fi.slot.form() == crate::dispatch::FORM_THREADED
}

/// Where the stub byte 0xFD (`interp::OP_ENTER_NATIVE`) goes for the frame `fp` that a call just
/// pushed, as a handler and its pc: form T code: its entry with `pc` (the ENTER stub); in a
/// `spike-native` build a (b) slot: [`b_target`]; else the handler of the first instruction of
/// the bytecode (the D4 fallback: no T0 path pushes the ENTER stub for such a callee).
///
/// # Safety
/// `fp` is the live top frame of a function with bytecode, and `pc` the ENTER stub. A form T
/// entry follows the `tier::TierCx::register_form` contract.
#[inline(always)]
pub(crate) unsafe fn enter_target(
    cx: &Cx,
    pc: *const u8,
    fp: *mut u64,
) -> (crate::interp::Handler, *const u8) {
    let fi = FrameRef(fp).info();
    if is_threaded(fi) {
        fi.slot.note_ran();
        // SAFETY: the entry of a form T slot is the address of code with the handler ABI
        // (`register_form` contract); fn pointers and data pointers have the same size.
        let h = unsafe {
            core::mem::transmute::<*const (), crate::interp::Handler>(
                core::ptr::with_exposed_provenance(fi.slot.entry()),
            )
        };
        return (h, pc);
    }
    #[cfg(feature = "spike-native")]
    if fi.slot.kind_byte() == DispatchKind::Opt as u8 {
        // SAFETY: a (b) slot (caller contract).
        return unsafe { b_target(fp) };
    }
    let code = fi.code;
    // SAFETY: the code of a bytecode FunctionInfo is verified bytecode: its first byte is an
    // opcode.
    (cx.table[unsafe { *code } as usize], code)
}

/// The pad P after the resume marker R at `pc`, as a handler: where the stub byte 0xFB
/// (`interp::OP_RESUME_NATIVE`) goes. P = R + `interp::MARKER_LEN`.
///
/// # Safety
/// `pc` is a resume marker in the text of form T code (a return pc that form T code passed
/// to `call_push`), so P is its pad and the code after it has the handler ABI.
#[inline(always)]
pub(crate) unsafe fn resume_target(pc: *const u8) -> (crate::interp::Handler, *const u8) {
    let p = pc.wrapping_add(crate::interp::MARKER_LEN);
    #[cfg(debug_assertions)]
    // SAFETY: caller contract: R and P are in mapped text.
    unsafe {
        debug_check_resume(pc, p)
    };
    // SAFETY: caller contract; fn pointers and data pointers have the same size.
    let h = unsafe { core::mem::transmute::<*const u8, crate::interp::Handler>(p) };
    (h, p)
}

/// Debug builds: R holds the marker and P the pad (`bti jc` on aarch64, `endbr64` on
/// x86-64). A panic here is a VM bug: a return pc with byte 0xFB that is no resume marker.
///
/// # Safety
/// As [`resume_target`].
#[cfg(debug_assertions)]
unsafe fn debug_check_resume(r: *const u8, p: *const u8) {
    // SAFETY: caller contract.
    let marker = unsafe { *r };
    assert_eq!(
        marker,
        crate::interp::OP_RESUME_NATIVE,
        "no resume marker at {r:?}"
    );
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: caller contract: P is a 4-byte aligned word of the text.
        let w = unsafe { p.cast::<u32>().read_unaligned() };
        assert_eq!(w, 0xd503_24df, "no bti jc pad at {p:?}");
    }
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: caller contract: P starts a 4-byte instruction of the text.
        let b = unsafe { core::slice::from_raw_parts(p, 4) };
        assert_eq!(b, [0xf3, 0x0f, 0x1e, 0xfa], "no endbr64 pad at {p:?}");
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    let _ = p;
}

/// The match loop at a resume marker (plan D-6): the frame `fp` of form T code got the result
/// of its call; T0 goes on at the instruction after that call. The offset of the call is in
/// the frame's own offset slot (form T code writes it before `call_push`, H14:73).
pub(crate) fn resume_pc(fp: *mut u64) -> *const u8 {
    let f = FrameRef(fp);
    let pc = f.info().code.wrapping_add(f.saved_offset() as usize);
    call::decode_call(fp, pc).next_pc
}

// ---- the T1 CALL car: a Rust entry of form T code (plan D-7) -------------------------------
//
// At the end of the file, so no cited line above moves. `enter_native` and `enter_native_with`
// are the 2 production Rust entries of native code; every Rust caller of native code passes
// one of them (`call_at`, `call_in_its_realm`, `call_native`, the cold paths of `slow::call`,
// `call::call_function_object`). Form T code has no `NativeEntry`: its frame gets the `Exit`
// stub as return pc, and a nested T0 run starts at the ENTER stub, whose handler jumps to the
// code (the match loop runs the bytecode instead, D4). The run ends when that frame returns to
// the `Exit` stub, so the result is the one a `NativeEntry` gives (0: exception pending).

/// The return pc of the frame that a Rust entry pushes for `fi`: the `Exit` stub for form T
/// code (a nested T0 run ends there), else `return_pc` (the caller's choice, as before).
#[inline(always)]
fn entry_return_pc(fi: &FunctionInfo, return_pc: *const u8) -> *const u8 {
    if is_threaded(fi) {
        EXIT_STUB.as_ptr()
    } else {
        return_pc
    }
}

/// Runs the code of `fi` for the frame `nfp` that a Rust entry pushed and published: form N
/// calls `entry`; form T runs T0 from the ENTER stub (`interp::run_from`) until `nfp` returns
/// to the `Exit` stub ([`entry_return_pc`]). Gives the accumulator (0: exception pending).
///
/// A macro, not a function: the stack walk of a native frame (test
/// `native_entry_backtrace_passes_through_a_native_frame`) needs the native code called right
/// from the entry's own frame, also in a debug build (which keeps an `inline(always)` call).
///
/// Safety (the caller's `unsafe` contract): `nfp` is the published top frame of `fi`, pushed with
/// [`entry_return_pc`] as return pc; for form N, `entry` is the slot entry with the [`NativeEntry`] ABI; for
/// form T, the slot entry follows the `tier::TierCx::register_form` contract (and `entry` is not called).
///
/// Every call of form N code from Rust goes through here. In a debug build it tests that the frame walk of the
/// debugger knows this way ([`crate::debug::is_held`]), and runs the test of the embedder (`interp::entry_check`).
macro_rules! run_entry {
    ($cx:expr, $fi:expr, $entry:expr, $nfp:expr) => {
        if crate::native::is_threaded($fi) {
            // SAFETY: the macro contract: `nfp` is live and returns to the `Exit` stub.
            unsafe {
                crate::interp::run_from(
                    $cx,
                    crate::interp::ENTER_NATIVE_STUB.as_ptr(),
                    $nfp,
                    crate::frame::UNDEFINED,
                )
            }
        } else {
            #[cfg(debug_assertions)]
            assert!(
                crate::debug::is_held($cx.rt()),
                "debug::frames::walk does not know this call of machine code"
            );
            crate::interp::entry_check::run();
            $fi.slot.note_ran();
            // SAFETY: the macro contract.
            unsafe { $entry(core::ptr::from_mut($cx).cast::<NativeCx>(), $nfp) }
        }
    };
}
pub(crate) use run_entry;

// ---- the T1 CALL car: RuntimeTable entry 22 `call_push` (plan D-3, D-4) --------------------
//
// At the end of the file, so no cited line above moves.
//
// ```text
// form T code of fp: [cx + CX_OUT_ACC] = acc (a construct: new.target); arg 3 = P
//   call_push(cx, fp, off, P) --> enter (fp is the top frame; its offset slot = off)
//   --> step_one::step: the arm of the call (fast body, record, cold body = slow::call)
//       the call ran to its end (host, form N, another realm)  --> the result
//       frames pushed above fp: the lowest one (caller fp)     --> its RETURN_PC = R = P - len;
//                                                                  0, out_* = the callee start
//       a throw: error::unwind from off, the full walk          --> 0, out_* = handler or Exit
// ```

/// True for the opcodes of [`rt_call_push`]: the calls of `record_call` and the 2 constructs.
fn is_call_seam(o: Opcode) -> bool {
    use Opcode as O;
    matches!(
        o,
        O::CallAnyReceiver
            | O::CallProperty
            | O::CallProperty0
            | O::CallProperty1
            | O::CallProperty2
            | O::CallUndefinedReceiver
            | O::CallUndefinedReceiver0
            | O::CallUndefinedReceiver1
            | O::CallUndefinedReceiver2
            | O::CallWithSpread
            | O::Construct
            | O::ConstructWithSpread
    )
}

/// The lowest frame above `fp` in the chain from `top` (its caller is `fp`), or `None` if the
/// chain from `top` does not reach `fp` (a VM bug).
fn lowest_above(top: *mut u64, fp: *mut u64) -> Option<FrameRef> {
    let mut f = FrameRef(top);
    loop {
        let c = f.caller().0;
        if c == fp {
            return Some(f);
        }
        if c.addr() <= fp.addr() {
            return None;
        }
        f = FrameRef(c);
    }
}

native_fns! {
    /// [`RuntimeTableTail::call_push`](crate::layout::RuntimeTableTail::call_push).
    ///
    /// # Safety
    /// As [`rt_poll`]; `off` is an instruction start of the function of `fp` (for a `Wide` or
    /// `ExtraWide` instruction, its prefix byte): debug builds refuse another offset
    /// (`insn_start`); `resume` is the pad P right after a resume marker R (first byte 0xFB)
    /// in the text of the code of `fp` (debug builds check the byte); for a construct, the
    /// accumulator word holds new.target.
    unsafe fn rt_call_push(cx: *mut NativeCx, fp: *mut u64, off: u32, resume: u64) -> u64 {
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        let Some(pc) = pc else {
            bad_offset(cx, off);
            return push_error(cx, fp, None);
        };
        #[cfg(debug_assertions)]
        {
            if !insn_start(fp, off) {
                not_a_start(cx, off);
                return push_error(cx, fp, Some(pc));
            }
        }
        let Some((insn, _)) = site_insn(fp, off, is_call_seam) else {
            // SAFETY: `pc` lies in verified bytecode (`enter`).
            let name = unsafe { opcode_name(pc) };
            let msg = format!(
                "ep9 internal error: native code passed opcode {name} at bytecode offset {off} \
                 to the call_push entry"
            );
            throw_error(cx, ErrorKind::Error, &msg);
            return push_error(cx, fp, Some(pc));
        };
        let marker = (resume as usize).wrapping_sub(crate::interp::MARKER_LEN) as *const u8;
        // Debug builds read the marker byte R.
        let marked = resume != 0
            && (!cfg!(debug_assertions)
                // SAFETY: caller contract: R is a readable byte of the text of the caller.
                || unsafe { *marker } == crate::interp::OP_RESUME_NATIVE);
        if !marked {
            let msg = format!(
                "ep9 internal error: native code passed resume address {resume:#x}, which \
                 follows no resume marker, to the call_push entry"
            );
            throw_error(cx, ErrorKind::Error, &msg);
            return push_error(cx, fp, Some(pc));
        }
        let construct = matches!(insn.opcode, Opcode::Construct | Opcode::ConstructWithSpread);
        let acc = if construct { cx.tier.out_acc } else { UNDEFINED };
        // SAFETY: `pc` is the start of the instruction `insn` of verified code.
        let end = unsafe { pc.add(insn.size() as usize) };
        // SAFETY: `pc` is an instruction start of verified code in the live frame `fp`, which
        // `enter` published.
        let r = unsafe { crate::interp::step_one::step(cx, pc, fp, acc) };
        let r = crate::debug::after_step(cx, fp, pc, r);
        if r == 0 && cx.out_fp.addr() > fp.addr() {
            // The arm pushed the frames of the call (a callee frame; for a construct the stub
            // frame and the callee frame): the lowest one returns to R, not to `end`.
            match lowest_above(cx.out_fp, fp) {
                // The frame goes on in T0 for a debugger: `end` stays (`debug/leave.rs`).
                Some(_) if crate::debug::waits_in_t0(cx, fp) => {}
                Some(low) => {
                    debug_assert!(
                        core::ptr::eq(low.return_pc(), end),
                        "the lowest new frame returns to the next instruction"
                    );
                    // SAFETY: `low` is a live frame and R a resume marker (caller contract).
                    unsafe { resume_as_return_pc(low.0, marker) };
                }
                None => {
                    // The arm of a call pushes no other frames: a VM bug. The frames above
                    // `fp` are dropped (they are above the top frame).
                    cx.rt().enter(fp, pc);
                    let msg = "ep9 internal error: the call_push entry found no frame above \
                               its frame";
                    throw_error(cx, ErrorKind::Error, msg);
                    return push_error(cx, fp, Some(pc));
                }
            }
        }
        r
    }
}

// ---- the T1 CALL car: the return pc of a form T frame in a step entry ---------------------
//
// At the end of the file, so no cited line above moves.

/// The return pc of frame `fp` while a step entry (`step1`, the family entries) runs, and the
/// word to put back ([`restore_return_pc`]). Form N: the `Exit` stub ([`exit_as_return_pc`]):
/// the caller of a form N frame is Rust, so the walk of a throw stops at `fp`. Form T (the
/// slot of the function holds form T code, [`is_threaded`]): no change. The caller of a form T
/// frame is a VM frame (T0 or form T code, in the same T0 run), so a throw with no handler in
/// `fp` walks on to the handlers of the callers (the step gives that state, and form T code
/// jumps to it), and a stack trace reads the real return pc: a T0 caller does not write its
/// offset slot when it pushes a frame, so the slot may name an older instruction.
///
/// A form T frame whose slot changed while it ran gets the `Exit` stub: its step result 0
/// block then calls entry 7 `unwind` (the full walk, `ep9_baseline` `Emitter::zero`). A form
/// N frame whose slot became form T walks on: its leave (`run_t0`) pends the exception again
/// for its Rust caller, as for a handler below it.
///
/// # Safety
/// `fp` is a live frame.
unsafe fn step_return_pc(fp: *mut u64) -> u64 {
    if is_threaded(FrameRef(fp).info()) {
        // SAFETY: caller contract: the header slot of a live frame.
        unsafe { *fp.offset(slot::RETURN_PC) }
    } else {
        // SAFETY: caller contract.
        unsafe { exit_as_return_pc(fp) }
    }
}

// ---- the T1 CALL car: the resume marker as a return pc (entry 22) --------------------------
//
// At the end of the file, so no cited line above moves.

/// Writes the resume marker R as the return pc of frame `fp`: the `RETURN_PC` slot of the VM
/// register stack, not a heap cell (`rt_call_push` does it for the lowest frame that the arm
/// of a call pushed). The extref lint names this function in its VM stack list (H25).
///
/// # Safety
/// `fp` is a live frame, and `marker` a resume marker in the text of form T code (the frame
/// returns through the 0xFB stub to the pad right after it).
pub(crate) unsafe fn resume_as_return_pc(fp: *mut u64, marker: *const u8) {
    // The text at the marker reads the feedback vector of its frame, and a debug copy has none.
    debug_assert!(!FrameRef(fp).caller().info().is_debug_twin());
    // SAFETY: caller contract: the header slot of a live frame.
    unsafe { *fp.offset(slot::RETURN_PC) = crate::frame::native_of(marker) };
}

// ---- the T1 CALL car: an internal error of entry 22 --------------------------------------
//
// At the end of the file, so no cited line above moves.

/// The step result of an internal error of entry 22 `call_push` (already thrown) at `pc` of
/// frame `fp` (`None`: an offset outside the bytecode, so the function's start, as entry 7):
/// the full walk (`error::unwind`), as for a JS throw in the call. Only form T code calls entry
/// 22, and the caller of a form T frame is a VM frame, so a handler below `fp` in the same T0
/// run catches the error; with no handler, the `Exit` stub with accumulator 0. (The `Exit`
/// state of [`step_exit`] is for a form N frame, whose caller is Rust.)
fn push_error(cx: &mut Cx, fp: *mut u64, pc: Option<*const u8>) -> u64 {
    let pc = pc.unwrap_or(FrameRef(fp).info().code);
    let a = crate::error::unwind(cx, fp, pc);
    let to = (cx.out_fp, cx.out_pc, a);
    crate::interp::dsl::step_result(cx, fp, core::ptr::null(), to)
}

// ---- T1 S6 head 2: the lean step entry (form 3L) -------------------------------------------
//
// At the end of the file, so no cited line above moves.
//
// ```text
// T1 code --the stub of the opcode--> step_op::TABLE[op](cx, fp, off, acc)
// T1 code --14, 18, 19--> step_lean(cx, fp, off, acc): the bound test
//   --> step_op::TABLE[code[off]](cx, fp, off, acc): a tail jump
//         a hot opcode: the T0 fast body --> acc | Cx.out_* | step_cold
//         a prefix: step_wide, step_extra_wide --> scaled::step
//         any other byte: step_generic --> step_entry (enter, step_one::step)
// ```
//
// The hit path of a hot opcode does not run `Runtime::enter`, as a T0 handler does not: a cold
// body (and a fast body that allocates) publishes `fp` and saves the offset itself. It does not
// change the return pc of a form N frame `fp` either: only a cold body can leave the frame, so
// `step_cold` does it. So the plain steps of entries 14, 18 and 19 cost what their T0 fast body
// costs, with no call in between.

/// The step entries 14, 18 and 19: the step of the instruction at `off` through
/// `interp::step_op::TABLE`. An `off` outside the bytecode is the internal error of
/// [`step_entry`]. Debug builds also refuse an offset inside an instruction and an opcode that
/// is not of `family` (`None`: every opcode); release builds take both on trust.
///
/// # Safety
/// As [`rt_step1`].
#[inline(always)]
unsafe fn step_lean(
    cx: *mut NativeCx,
    fp: *mut u64,
    off: u32,
    acc: u64,
    family: Option<crate::tier::Family>,
) -> u64 {
    let fi = FrameRef(fp).info();
    // The function of a frame that T1 code runs is a bytecode function (caller contract).
    if off >= fi.code_len || (cfg!(debug_assertions) && step_refused(fp, off, family)) {
        core::hint::cold_path();
        let family = family.filter(|_| cfg!(debug_assertions));
        // SAFETY: caller contract; it gives the internal error.
        return unsafe { step_entry(cx, fp, off, acc, family) };
    }
    // SAFETY: `off < code_len`, so the byte lies in the bytecode of `fp`.
    let op = unsafe { *fi.code.add(off as usize) };
    // SAFETY: caller contract: `off` is an instruction start of verified code in the live top frame
    // `fp`, and the step of its first byte is at that index.
    unsafe { crate::interp::step_op::TABLE[op as usize](cx, fp, off, acc) }
}

/// The start of a step of `interp::step_op`: the `Cx`, and the address of the instruction at `off` of
/// frame `fp`. Debug builds give `cx` back for an `off` that is outside the bytecode or inside an
/// instruction, and for another first byte than `op` ([`step_bad`] then throws). Release builds take
/// both on trust: T1 text passes the offset of an instruction that it was made from, and calls the step
/// of its first byte.
///
/// # Safety
/// As [`rt_step1`].
#[inline(always)]
pub(crate) unsafe fn step_at<'a>(
    cx: *mut NativeCx,
    fp: *mut u64,
    off: u32,
    op: Option<u8>,
) -> Result<(&'a mut Cx, *const u8), *mut NativeCx> {
    let fi = FrameRef(fp).info();
    let pc = fi.code.wrapping_add(off as usize);
    if cfg!(debug_assertions) {
        // SAFETY: the test before it: `off < code_len`.
        let other = || op.is_some_and(|op| unsafe { *pc } != op);
        if off >= fi.code_len || step_refused(fp, off, None) || other() {
            return Err(cx);
        }
    }
    // SAFETY: caller contract: `cx` came from `&mut Cx` (`enter_native`), whose borrow is not used
    // while native code runs.
    Ok((unsafe { &mut *cx.cast::<Cx>() }, pc))
}

/// Debug builds: the internal error of a step that [`step_at`] refused.
///
/// # Safety
/// As [`rt_step1`], but for `off`.
#[cold]
#[inline(never)]
pub(crate) unsafe fn step_bad(cx: *mut NativeCx, fp: *mut u64, off: u32, acc: u64) -> u64 {
    if off >= FrameRef(fp).info().code_len || step_refused(fp, off, None) {
        // SAFETY: caller contract; it gives the internal error.
        return unsafe { step_entry(cx, fp, off, acc, None) };
    }
    // SAFETY: caller contract.
    let (cx, _) = unsafe { enter(cx, fp, off) };
    let msg = format!(
        "ep9 internal error: native code called the step of another opcode at bytecode offset {off}"
    );
    throw_error(cx, ErrorKind::Error, &msg);
    step_exit(cx, fp)
}

/// Debug builds: whether [`step_entry`] refuses the step at `off` (`off` < `code_len`).
fn step_refused(fp: *mut u64, off: u32, family: Option<crate::tier::Family>) -> bool {
    #[cfg(debug_assertions)]
    {
        let fi = FrameRef(fp).info();
        // SAFETY: as in `site_insn`.
        let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
        let op = ep9_bytecode::decode_at(code, off).map(|i| i.opcode);
        !insn_start(fp, off)
            || family.is_some_and(|f| op.ok().and_then(crate::tier::family_of) != Some(f))
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = (fp, off, family);
        false
    }
}

native_fns! {
    /// The entry of `interp::step_op::TABLE` for every byte that is not on the lean step list
    /// (`interp::dsl::if_hot`): the whole generic step ([`step_entry`]).
    ///
    /// # Safety
    /// As [`rt_step1`].
    #[inline(never)]
    pub(crate) unsafe fn step_generic(cx: *mut NativeCx, fp: *mut u64, off: u32, acc: u64) -> u64 {
        // SAFETY: caller contract.
        unsafe { step_entry(cx, fp, off, acc, None) }
    }
}

/// The cold body `cold` (of `interp::match_loop::cold`) of the instruction of `len` bytes at
/// `pc`, for a lean step: with the return pc of `fp` from [`step_return_pc`], as [`step_entry`]
/// runs it. Gives the step result.
///
/// # Safety
/// `pc` is an instruction start of verified code in the live top frame `fp`, and `cold` is the
/// cold body of its opcode.
#[cold]
#[inline(never)]
pub(crate) unsafe fn step_cold(
    cx: &mut Cx,
    pc: *const u8,
    fp: *mut u64,
    acc: u64,
    cold: unsafe fn(&mut Cx, *const u8, *mut u64, u64) -> u64,
    len: usize,
) -> u64 {
    // Form N: the return pc of `fp` changes for the step.
    if !is_threaded(FrameRef(fp).info()) {
        core::hint::cold_path();
        // SAFETY: caller contract.
        return unsafe { step_cold_nested(cx, pc, fp, acc, cold, len) };
    }
    // Form T: [`step_return_pc`] changes nothing, so there is nothing to put back.
    // SAFETY: caller contract.
    let acc = unsafe { cold(cx, pc, fp, acc) };
    let to = (cx.out_fp, cx.out_pc, acc);
    let r = crate::interp::dsl::step_result(cx, fp, pc.wrapping_add(len), to);
    crate::debug::after_step(cx, fp, pc, r)
}

/// [`step_cold`] with the return pc of `fp` from [`step_return_pc`]: a form N frame, or a frame
/// whose slot changed while it ran.
///
/// # Safety
/// As [`step_cold`].
#[cold]
#[inline(never)]
unsafe fn step_cold_nested(
    cx: &mut Cx,
    pc: *const u8,
    fp: *mut u64,
    acc: u64,
    cold: unsafe fn(&mut Cx, *const u8, *mut u64, u64) -> u64,
    len: usize,
) -> u64 {
    // SAFETY: `fp` is the live frame of the caller; the cold body pushes frames above it only.
    let saved = unsafe { step_return_pc(fp) };
    // SAFETY: caller contract.
    let acc = unsafe { cold(cx, pc, fp, acc) };
    // SAFETY: as above.
    unsafe { restore_return_pc(fp, saved) };
    let to = (cx.out_fp, cx.out_pc, acc);
    let r = crate::interp::dsl::step_result(cx, fp, pc.wrapping_add(len), to);
    crate::debug::after_step(cx, fp, pc, r)
}

// ---- T1 S6 head 2: the lean call of entry 22 (form 3L) -------------------------------------
//
// ```text
// T1 code (form T) --22--> rt_call_lean(cx, fp, off, P): the bound test; the offset slot = off
//   entry 23 ran the call already (a host callee, `rt_call_host`): its step result
//   entry 23 made the frame already (`rt_call_bound_args`): its return pc, then 0
//   --> step_call::TABLE[*pc](cx, pc, fp, P): a tail jump
//         a lean call: the T0 fast body --> 0 + Cx.out_* (the new frame returns to R) | cold
//         any other byte: call_generic --> rt_call_push
// ```
//
// It does not publish `fp`, as a T0 call handler does not. It does write the offset slot: the
// return pc of the new frame is a marker, so a walker reads the offset of `fp` there (H14).

native_fns! {
    /// [`RuntimeTableTail::call_push`](crate::layout::RuntimeTableTail::call_push): the call at
    /// `off` through `interp::step_call::TABLE`. An `off` outside the bytecode is the internal
    /// error of [`rt_call_push`]. Debug builds also refuse what [`call_refused`] names.
    ///
    /// # Safety
    /// As [`rt_call_push`].
    pub(crate) unsafe fn rt_call_lean(cx: *mut NativeCx, fp: *mut u64, off: u32, resume: u64) -> u64 {
        // Entry 23 ran the call of a host callee ([`rt_call_host`]): its step result is here.
        // SAFETY: caller contract, as below.
        let done = unsafe { (*cx.cast::<Cx>()).out_fp };
        if done.addr() & (HOST_RAN | FRAME_MADE) != 0 {
            // SAFETY: as above.
            let cx = unsafe { &mut *cx.cast::<Cx>() };
            if done.addr() & FRAME_MADE != 0 {
                // The frame of a bound function with its arguments ([`rt_call_bound_args`]): it
                // returns to the marker of this call.
                let nfp = done.map_addr(|a| a & !FRAME_MADE);
                // The frame is the one of this call: its caller and the offset slot of that one say so.
                debug_assert_eq!(FrameRef(nfp).caller().0, fp);
                debug_assert!(FrameRef(nfp).return_pc().is_null());
                debug_assert_eq!(
                    // SAFETY: a header slot of the live frame `fp`.
                    unsafe { *fp.offset(slot::BYTECODE_OFFSET) },
                    crate::frame::int32_bits(off as i32)
                );
                let marker = (resume as usize).wrapping_sub(crate::interp::MARKER_LEN) as *const u8;
                cx.out_fp = nfp;
                // The accumulator of a callee's start, as after each other push.
                cx.tier.out_acc = UNDEFINED;
                // SAFETY: `nfp` is the frame that entry 23 made for this call, and `resume` follows a
                // resume marker in the text of the form T code of `fp` (caller contract).
                unsafe { resume_as_return_pc(nfp, marker) };
                return 0;
            }
            cx.out_fp = done.map_addr(|a| a & !HOST_RAN);
            // Null: the call ran to its end, or a throw leaves the dispatch of the first frame of
            // the stack, whose caller is null: then `out_acc` is 0, the result for that state.
            return if cx.out_fp.is_null() { cx.tier.out_acc } else { 0 };
        }
        let fi = FrameRef(fp).info();
        if off >= fi.code_len || (cfg!(debug_assertions) && call_refused(fp, off, resume)) {
            core::hint::cold_path();
            // SAFETY: caller contract; it gives the internal error.
            return unsafe { rt_call_push(cx, fp, off, resume) };
        }
        let pc = fi.code.wrapping_add(off as usize);
        // SAFETY: the offset slot of the live frame `fp`; `off < code_len`, so `pc` lies in the
        // bytecode of `fp`.
        let op = unsafe {
            *fp.offset(slot::BYTECODE_OFFSET) = crate::frame::int32_bits(off as i32);
            *pc
        };
        // SAFETY: caller contract, as in `step_lean`.
        let cx = unsafe { &mut *cx.cast::<Cx>() };
        // SAFETY: caller contract, as in `step_lean`.
        unsafe { crate::interp::step_call::TABLE[op as usize](cx, pc, fp, resume) }
    }
}

/// Debug builds: whether [`rt_call_push`] refuses the call at `off` (`off` < `code_len`).
fn call_refused(fp: *mut u64, off: u32, resume: u64) -> bool {
    #[cfg(debug_assertions)]
    {
        let marker = (resume as usize).wrapping_sub(crate::interp::MARKER_LEN) as *const u8;
        !insn_start(fp, off)
            || site_insn(fp, off, is_call_seam).is_none()
            || resume == 0
            // SAFETY: as in `rt_call_push`.
            || unsafe { *marker } != crate::interp::OP_RESUME_NATIVE
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = (fp, off, resume);
        false
    }
}

crate::interp::dsl::handler! {
    /// The entry of `interp::step_call::TABLE` for every byte that is not on the lean call list
    /// (`interp::dsl::if_lean_call`): the whole [`rt_call_push`].
    ///
    /// # Safety
    /// As [`rt_call_push`], for the instruction at `pc` of `fp`.
    #[inline(never)]
    pub(crate) fn call_generic(cx, pc, fp, resume) {
        let off = (pc.addr() - FrameRef(fp).info().code.addr()) as u32;
        // SAFETY: caller contract; `pc` is `code + off`.
        unsafe { rt_call_push(core::ptr::from_mut(cx).cast(), fp, off, resume) }
    }
}

/// The accumulator of the call with the opcode byte `op`: new.target for a construct (T1 code
/// put it into `Cx.tier.out_acc`), else undefined.
#[inline(always)]
pub(crate) fn call_acc(cx: &Cx, op: u8) -> u64 {
    if op == Opcode::Construct as u8 {
        cx.tier.out_acc
    } else {
        UNDEFINED
    }
}

/// Makes the lowest frame of a call that pushed frames above `fp` up to `top` return to the
/// resume marker before `resume`.
///
/// # Safety
/// The frames from `top` down to `fp` are live, and `resume` follows a resume marker in the text
/// of the form T code of `fp`.
#[inline(always)]
pub(crate) unsafe fn call_resumes_at(fp: *mut u64, top: *mut u64, resume: u64) {
    let marker = (resume as usize).wrapping_sub(crate::interp::MARKER_LEN) as *const u8;
    let low = lowest_above(top, fp);
    debug_assert!(low.is_some(), "the frames of a call lie above its frame");
    if let Some(low) = low {
        // SAFETY: caller contract.
        unsafe { resume_as_return_pc(low.0, marker) };
    }
}

/// The cold body `cold` of the lean call of `len` bytes at `pc`: a call that ran to its end (its
/// result), frames that `slow::call` pushed, or a throw (the step result rule). The return pc of
/// `fp` stays, as in [`rt_call_push`].
///
/// # Safety
/// As the functions of `interp::step_call`; `cold` is the cold body of the opcode at `pc`.
#[inline(never)]
pub(crate) unsafe fn step_call_cold(
    cx: &mut Cx,
    pc: *const u8,
    fp: *mut u64,
    resume: u64,
    cold: unsafe fn(&mut Cx, *const u8, *mut u64, u64) -> u64,
    len: usize,
) -> u64 {
    // SAFETY: `pc` is an instruction of verified code (caller contract).
    let acc = call_acc(cx, unsafe { *pc });
    // SAFETY: caller contract.
    let acc = unsafe { cold(cx, pc, fp, acc) };
    let to = (cx.out_fp, cx.out_pc, acc);
    let r = crate::interp::dsl::step_result(cx, fp, pc.wrapping_add(len), to);
    let r = crate::debug::after_step(cx, fp, pc, r);
    if r == 0 && cx.out_fp.addr() > fp.addr() && !crate::debug::waits_in_t0(cx, fp) {
        // SAFETY: the cold body pushed the frames from `fp` up to `out_fp`.
        unsafe { call_resumes_at(fp, cx.out_fp, resume) };
    }
    r
}

// ---- T1 S6 head 2: the lean step of a prefixed instruction ----------------------------------

/// The step of the prefixed instruction at `pc` at scale `S`: `scaled::step` (the out-of-line
/// step of the T0 prefix handlers) with no [`enter`], as T0 runs it. A cold body in it can leave
/// the frame, so the return pc of `fp` is the one of [`step_return_pc`].
///
/// # Safety
/// `pc` is a prefix byte of scale `S` in verified code of the live top frame `fp`.
#[inline(always)]
unsafe fn step_prefixed<S: crate::interp::dsl::Scale>(
    cx: &mut Cx,
    pc: *const u8,
    fp: *mut u64,
    acc: u64,
) -> u64 {
    // SAFETY: caller contract; the step pushes frames above `fp` only.
    unsafe {
        crate::interp::dsl::count_step_at(*pc, pc, fp);
        let end = crate::interp::dsl::prefixed_end(pc, S::SCALE);
        let saved = step_return_pc(fp);
        let acc = crate::interp::scaled::step::<S>(cx, pc, fp, acc);
        restore_return_pc(fp, saved);
        let to = (cx.out_fp, cx.out_pc, acc);
        let r = crate::interp::dsl::step_result(cx, fp, end, to);
        crate::debug::after_step(cx, fp, pc, r)
    }
}

native_fns! {
    /// The lean step of a `Wide` instruction ([`step_prefixed`]).
    ///
    /// # Safety
    /// As [`rt_step1`]; the byte at `off` is a `Wide`.
    #[inline(never)]
    pub(crate) unsafe fn step_wide(cx: *mut NativeCx, fp: *mut u64, off: u32, acc: u64) -> u64 {
        // SAFETY: caller contract, for each of the calls.
        unsafe {
            match step_at(cx, fp, off, Some(Opcode::Wide as u8)) {
                Ok((cx, pc)) => step_prefixed::<crate::interp::dsl::S2>(cx, pc, fp, acc),
                Err(cx) => step_bad(cx, fp, off, acc),
            }
        }
    }
}

native_fns! {
    /// The lean step of an `ExtraWide` instruction ([`step_prefixed`]).
    ///
    /// # Safety
    /// As [`rt_step1`]; the byte at `off` is an `ExtraWide`.
    #[inline(never)]
    pub(crate) unsafe fn step_extra_wide(cx: *mut NativeCx, fp: *mut u64, off: u32, acc: u64) -> u64 {
        // SAFETY: caller contract, for each of the calls.
        unsafe {
            match step_at(cx, fp, off, Some(Opcode::ExtraWide as u8)) {
                Ok((cx, pc)) => step_prefixed::<crate::interp::dsl::S4>(cx, pc, fp, acc),
                Err(cx) => step_bad(cx, fp, off, acc),
            }
        }
    }
}

// ---- T1 S6 head 3: the direct call, entry 23 `call_frame` ------------------------------------
//
// ```text
// T1 code (form T) --23--> rt_call_frame(cx, fp, off, w): a leaf for a callee with form T code;
//                          for another one a tail jump to rt_call_frame_t0, the same steps
//   a host callee: rt_call_host runs the call --> 0 with the mark HOST_RAN (the text: entry 22,
//     which gives the step result)
//   a bound function with bound arguments: rt_call_bound_args makes the whole frame --> 0 with the
//     mark FRAME_MADE (the text: entry 22, which writes the return pc)
//   each test of the T0 call path (`interp::ops::call_fast`) with no write
//     a call that T0 polls, records, or does not push --> 0, nothing changed (the text: entry 22)
//   then the writes: the budget unit, the offset slot, the header and the registers, `out_fp`
//   --> the callee's code start: the text writes the arguments and the return pc, and jumps
//   --> `CALL_FRAME_T0`, with the bytecode start in `out_pc`: the same, and the text leaves to T0
// ```
//
// The frame is the one of `call::push_frame`, made by the parts that the x86-64 `call_fast`
// uses (`call::write_call_header`, `fill_missing_args`), with its own fill of the registers.
//
// A `Call*` site calls entry 26 (`t1_call.rs`) in its place now, and no other text calls entry 23. It
// stays: the list of entries is append-only.

/// Why entry 23 gave 0, or what it gave (the `tier-stats` counts, `tier::call_frame_counts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CallFrame {
    /// A frame for form T code.
    Direct,
    /// A frame for T0.
    T0,
    /// The callee is no FUNCTION cell (a proxy, no callable, a bound function that [`rt_call_bound`]
    /// does not take).
    NotFunction,
    /// The callee runs neither in form T code nor in T0 (a host function, whose call entry 23 runs
    /// if it can: [`rt_call_host`]; form N code), or it is a class constructor.
    Slot,
    /// The callee gets its feedback vector at this call.
    Count,
    /// The callee is of another realm.
    Realm,
    /// A primitive receiver of a sloppy callee.
    Receiver,
    /// The call polls, or the record window is not over yet (it is open, or it comes next).
    Budget,
    /// The frame does not fit.
    Stack,
}

native_fns! {
    /// [`RuntimeTableTail::call_frame`](crate::layout::RuntimeTableTail::call_frame).
    ///
    /// # Safety
    /// The [`RuntimeTable`] contract for `(cx, fp, off)`, with `w` the site word of the `Call*`
    /// instruction at `off` of the function of frame `fp`, which is the live top frame.
    unsafe fn rt_call_frame(cx: *mut NativeCx, fp: *mut u64, off: u32, w: u64) -> u64 {
        // SAFETY: caller contract.
        unsafe { call_frame::<true, false>(cx, fp, off, w) }
    }

    /// [`rt_call_frame`] for a callee with no form T code. A function of its own, reached by a
    /// tail jump, so the direct call saves no register for it.
    ///
    /// # Safety
    /// As [`rt_call_frame`].
    #[inline(never)]
    unsafe fn rt_call_frame_t0(cx: *mut NativeCx, fp: *mut u64, off: u32, w: u64) -> u64 {
        // SAFETY: caller contract.
        unsafe { call_frame::<false, false>(cx, fp, off, w) }
    }

    /// [`rt_call_frame`] for a callee that is no FUNCTION: a bound function with no bound arguments,
    /// whose target is a FUNCTION with bytecode. The frame is the one of the target with the bound
    /// `this`, as `slow::call` makes it, and the text writes the arguments of the call into it. It takes 2
    /// budget units, as there (1 for the bound function).
    ///
    /// One with bound arguments is [`rt_call_bound_args`]'s: the text writes argument `i` of the call to
    /// parameter `i`. Everything else is entry 22's: a chain of bound functions, a proxy, a host
    /// target, no callable.
    ///
    /// # Safety
    /// As [`rt_call_frame`].
    #[inline(never)]
    unsafe fn rt_call_bound(cx: *mut NativeCx, fp: *mut u64, off: u32, w: u64) -> u64 {
        // SAFETY: the site word names the callee register of the live frame `fp` (caller contract).
        let callee = unsafe { *fp.offset(SiteWord(w).callee()) };
        if crate::kinds::is_bound(callee) {
            let target = crate::bound::target(callee);
            if object::is_function(target) {
                if crate::bound::bound_len(callee) != 0 {
                    // SAFETY: caller contract.
                    return unsafe { rt_call_bound_args(cx, fp, off, w) };
                }
                // SAFETY: caller contract, and the callee is a bound function of a FUNCTION, with no
                // bound arguments.
                return unsafe {
                    if object::function_info(target).slot.form() == crate::dispatch::FORM_THREADED {
                        call_frame::<true, true>(cx, fp, off, w)
                    } else {
                        call_frame::<false, true>(cx, fp, off, w)
                    }
                };
            }
        }
        count_call_frame(CallFrame::NotFunction);
        host_ran_zero()
    }

    /// [`rt_call_bound`] for a bound function with bound arguments. The text writes the arguments of the
    /// call to the first parameters, where the bound ones belong, so the whole frame is made here
    /// (`call::bound_frame`), but for its return pc, which only the text knows.
    ///
    /// ```text
    ///   entry 23: the frame ──> 0, with out_fp = the frame | FRAME_MADE, out_pc = its start
    ///   the text: 0 ──> entry 22: the mark? clear it, write the return pc ──> 0: a callee frame
    /// ```
    ///
    /// So the text is the one of every call, and a call of a bytecode function pays nothing for it. No
    /// GC point and no walk lies between the two entries.
    ///
    /// It gives 0 with nothing changed and no mark, so entry 22 makes the call, for: a poll or a call
    /// record due, a prefixed call, a target that is no bytecode function of this realm, a frame that
    /// does not fit, and every call while some isolate has its fast paths off.
    ///
    /// # Safety
    /// As [`rt_call_frame`]; the callee is a bound function of a FUNCTION.
    #[inline(never)]
    unsafe fn rt_call_bound_args(cx: *mut NativeCx, fp: *mut u64, off: u32, w: u64) -> u64 {
        // SAFETY: caller contract, as in `call_frame`.
        let cx = unsafe { &mut *cx.cast::<Cx>() };
        let site = SiteWord(w);
        // 1 unit for the call and 1 for the one level of `bound::unwrap`.
        if cx.budget <= 2
            || crate::profile::call_window_after_unit(cx.budget - 1)
            || call::any_fast_paths_off()
        {
            count_call_frame(CallFrame::Budget);
            return host_ran_zero();
        }
        let pc = FrameRef(fp).info().code.wrapping_add(off as usize);
        // SAFETY: `pc` is the call instruction of verified code that the site word describes.
        let Some(args) = (unsafe { SiteArgs::of(fp, pc, site) }) else {
            count_call_frame(CallFrame::Slot);
            return host_ran_zero();
        };
        // SAFETY: the site word names the callee register of the live frame `fp`. That is the live top
        // frame, with no scratch area above it, and `args` reads registers of it (`i` is below the
        // argument count). The return pc is null until entry 22 writes the marker (as in `call_frame`).
        let made = unsafe {
            let callee = *fp.offset(site.callee());
            let null = core::ptr::null();
            call::bound_frame(cx, fp, null, callee, site.argc(), |i| args.get(i))
        };
        let Some((nfp, start)) = made else {
            count_call_frame(CallFrame::Slot);
            return host_ran_zero();
        };
        count_call_frame(CallFrame::Direct);
        cx.budget -= 2;
        cx.out_fp = nfp.map_addr(|a| a | FRAME_MADE);
        cx.out_pc = start;
        // SAFETY: the offset slot of the live frame `fp`: a walker reads it, for the return pc of the
        // new frame is a marker.
        unsafe { *fp.offset(slot::BYTECODE_OFFSET) = crate::frame::int32_bits(off as i32) };
        host_ran_zero()
    }
}

/// The body of [`rt_call_frame`] (`THREADED`: form T code; another callee goes to
/// [`rt_call_frame_t0`]) and of [`rt_call_frame_t0`] (bytecode). `BOUND`: the callee is a bound function
/// ([`rt_call_bound`]), and the frame is the one of its target.
///
/// All tests come before the first write: a result 0 changes no word, also above the top frame. Not
/// so for a host callee, whose call may run here ([`rt_call_host`]).
///
/// # Safety
/// As [`rt_call_frame`]; with `BOUND`, the callee is a bound function with no bound arguments, whose
/// target is a FUNCTION.
#[inline(always)]
unsafe fn call_frame<const THREADED: bool, const BOUND: bool>(
    cx: *mut NativeCx,
    fp: *mut u64,
    off: u32,
    w: u64,
) -> u64 {
    let refused = |why: CallFrame| {
        count_call_frame(why);
        0
    };
    #[cfg(debug_assertions)]
    assert!(insn_start(fp, off) && site_insn(fp, off, is_call_seam).is_some());
    let native_cx = cx;
    // SAFETY: caller contract: `cx` came from `&mut Cx`, whose borrow is not used while
    // native code runs.
    let cx = unsafe { &mut *cx.cast::<Cx>() };
    no_call_mark(cx);
    let slot = (w >> layout::CALL_FRAME_CALLEE) as i16;
    // SAFETY: the site word names registers of the live frame `fp` (caller contract).
    let callee = unsafe { *fp.offset(slot as isize) };
    if !BOUND && !object::is_function(callee) {
        // SAFETY: caller contract.
        return unsafe { rt_call_bound(native_cx, fp, off, w) };
    }
    let (callee, bound_this) = if BOUND {
        (
            crate::bound::target(callee),
            crate::bound::bound_this(callee),
        )
    } else {
        (callee, UNDEFINED)
    };
    let fi = object::function_info(callee);
    if THREADED && !BOUND && fi.slot.form() != crate::dispatch::FORM_THREADED {
        if fi.host.is_some() {
            // `apply`, `call` and `Reflect.construct` may push a frame, so entry 22 makes the call.
            if matches!(fi.leaf_key, crate::leaf::FORWARD | crate::leaf::CONSTRUCT) {
                return refused(CallFrame::Slot);
            }
            // SAFETY: caller contract, and the callee is a host function.
            return unsafe { rt_call_host(native_cx, fp, off, w) };
        }
        // SAFETY: caller contract.
        return unsafe { rt_call_frame_t0(native_cx, fp, off, w) };
    }
    if fi.is_class_constructor() || (!THREADED && fi.slot.kind_byte() != DispatchKind::Interp as u8)
    {
        return refused(CallFrame::Slot);
    }
    if THREADED {
        // What a form T slot says: T1 compiles only a function with a vector (H38 R10), so there is
        // no call to count. (A generator function is one too: its first suspend returns to R.)
        debug_assert!(is_threaded(fi) && fi.is_bytecode());
        debug_assert!(!fi.feedback.get().is_null());
    }
    if object::function_realm(callee) != cx.realm {
        return refused(CallFrame::Realm);
    }
    let word = SiteWord(w);
    let argc = word.argc();
    debug_assert_eq!(
        word.registers(),
        FrameRef(fp).info().register_count as usize
    );
    // The place of `call::call_frame_fp`, with its mask: it changes no bit, and it keeps the
    // new frame in 1 register.
    let nfp = fp
        .wrapping_add(word.registers())
        .wrapping_add(call::frame_args_branch(argc, fi.parameter_count) + 1 + HEADER)
        .map_addr(|a| a & !7);
    // The size test has room for the last pass of `fill_frame_registers`: a frame that ends in
    // the last `FILL` slots is entry 22's.
    if nfp.wrapping_add(fi.register_count as usize + FILL).addr() > cx.stack_limit.addr() {
        return refused(CallFrame::Stack);
    }
    // The record of the call comes before the unit of a bound function (`bound::unwrap`).
    let units = 1 + i64::from(BOUND);
    if cx.budget <= units || crate::profile::call_window_after_unit(cx.budget - 1) {
        return refused(CallFrame::Budget);
    }
    // From here on nothing that came from `w`, the callee or `fi` before is used (`again`).
    let (word, fi) = (SiteWord(again(w)), again_ref(fi));
    let this = if BOUND {
        call::try_bind_this(fi, bound_this, cx.global_this)
    } else if let Some(slot) = word.receiver() {
        // SAFETY: the site word names a register of the live frame `fp` (caller contract).
        let this = unsafe { *fp.offset(slot) };
        if fi.is_strict() {
            Some(this)
        } else if crate::kinds::is_cell_bits(this) {
            // The first test of `try_bind_this`. (`again`: the copy comes after the test, which has a
            // free register then.)
            (crate::kinds::cell_kind(this) >= crate::kinds::OBJECT.get()).then(|| again(this))
        } else {
            call::try_bind_this(fi, this, cx.global_this)
        }
    } else {
        call::try_bind_this(fi, UNDEFINED, cx.global_this)
    };
    let Some(this) = this else {
        return refused(CallFrame::Receiver);
    };
    // The count of a callee with no vector (`interp::ops::count_call`).
    if !THREADED && fi.feedback.get().is_null() {
        let calls = fi.invocations.get() + 1;
        if calls >= cx.feedback_threshold {
            return refused(CallFrame::Count);
        }
        fi.invocations.set(calls);
    }
    let word = SiteWord(again(word.0));
    let argc = word.argc();
    // SAFETY: as for `cx` above, which is not used from here on.
    let cx = unsafe { &mut *again_cx(native_cx).cast::<Cx>() };
    cx.budget -= units;
    cx.out_fp = nfp;
    // SAFETY: `fp` is the live top frame, so the slots from its registers to `stack_limit` are free,
    // and the frame of `nfp` with `FILL` more slots lies in them (the size test). The return pc is
    // null until the text writes the marker: nothing walks the frame before (no GC point and no call
    // lies between).
    unsafe {
        *fp.offset(slot::BYTECODE_OFFSET) = crate::frame::int32_bits(off as i32);
        *nfp.offset(slot::RECEIVER) = this;
        // On x86-64 the callee comes from its register again (`again`), which nothing wrote.
        let callee = if BOUND || !cfg!(target_arch = "x86_64") {
            callee
        } else {
            *fp.offset(word.callee())
        };
        core::hint::assert_unchecked(crate::kinds::is_cell_bits(callee));
        let context = || object::function_context(callee);
        call::write_call_header::<false>(nfp, fi, callee, argc, fp, core::ptr::null(), context);
        call::fill_missing_args(fp.wrapping_add(word.registers()), nfp, argc);
        fill_frame_registers(nfp, nfp.wrapping_add(fi.register_count as usize));
    }
    if THREADED {
        count_call_frame(CallFrame::Direct);
        return fi.slot.entry() as u64;
    }
    count_call_frame(CallFrame::T0);
    cx.out_pc = fi.code;
    layout::CALL_FRAME_T0
}

/// `v`, as a value that LLVM takes for a new one on x86-64. What comes from it is computed again there,
/// and not kept in a register from its first use on: x86-64 has 9 registers that a leaf need not save,
/// and [`call_frame`] saves none (4 pushes and 4 pops in each direct call before). Other targets have
/// enough of them: there it is `v`.
#[inline(always)]
fn again(v: u64) -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        let mut v = v;
        // SAFETY: the block has no instruction and gives `v` back.
        unsafe {
            core::arch::asm!("/* {0} */", inout(reg) v, options(pure, nomem, nostack, preserves_flags));
        }
        v
    }
    #[cfg(not(target_arch = "x86_64"))]
    v
}

/// [`again`] of a FunctionInfo.
#[inline(always)]
fn again_ref(fi: &FunctionInfo) -> &FunctionInfo {
    #[cfg(target_arch = "x86_64")]
    {
        let mut p = core::ptr::from_ref(fi);
        // SAFETY: the block has no instruction and gives `p` back, which is `fi`.
        #[allow(clippy::pointers_in_nomem_asm_block)]
        unsafe {
            core::arch::asm!("/* {0} */", inout(reg) p, options(pure, nomem, nostack, preserves_flags));
            &*p
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    fi
}

/// [`again`] of the `Cx`.
#[inline(always)]
fn again_cx(cx: *mut NativeCx) -> *mut NativeCx {
    #[cfg(target_arch = "x86_64")]
    {
        let mut cx = cx;
        // SAFETY: the block has no instruction and gives `cx` back.
        #[allow(clippy::pointers_in_nomem_asm_block)]
        unsafe {
            core::arch::asm!("/* {0} */", inout(reg) cx, options(pure, nomem, nostack, preserves_flags));
        }
        cx
    }
    #[cfg(not(target_arch = "x86_64"))]
    cx
}

/// The bit of `Cx::out_fp` that says that entry 23 ran the call ([`rt_call_host`]). Every value
/// that `out_fp` has else is null or a slot of the VM stack, which is 8-aligned.
const HOST_RAN: usize = 1;
/// The bit of `Cx::out_fp` that says that entry 23 made the whole frame of the callee, which has no
/// return pc yet ([`rt_call_bound_args`]). `Cx::out_pc` is the first pc of the callee.
const FRAME_MADE: usize = 2;

/// Debug builds: no mark of entry 23 is left. Entry 22, which the text calls next with nothing between the
/// two, takes the mark at its first step. So entries 23, 25 and 30, each published frame (a GC point, a poll,
/// a throw) and each run that Rust starts must find none.
#[inline(always)]
pub(crate) fn no_call_mark(cx: &Cx) {
    debug_assert!(
        cx.out_fp.addr() & (HOST_RAN | FRAME_MADE) == 0,
        "entry 22 did not take the mark of entry 23"
    );
}

/// 0, but LLVM does not see the value: a function that gives it is no constant, so a caller that
/// gives its result makes a tail jump and needs no native frame ([`call_frame`]).
#[inline(always)]
fn host_ran_zero() -> u64 {
    let mut z = 0u64;
    // SAFETY: the block has no instruction and gives `z` back.
    unsafe {
        core::arch::asm!("/* {0} */", inout(reg) z, options(pure, nomem, nostack, preserves_flags));
    }
    z
}

/// The site word of entry 23 as entry 23 reads it for a host callee.
#[derive(Clone, Copy)]
struct SiteWord(u64);

impl SiteWord {
    /// The frame slot of the callee.
    #[inline(always)]
    fn callee(self) -> isize {
        (self.0 >> layout::CALL_FRAME_CALLEE) as i16 as isize
    }

    /// The frame slot of the receiver; `None`: it is undefined.
    #[inline(always)]
    fn receiver(self) -> Option<isize> {
        let field = (self.0 >> layout::CALL_FRAME_RECEIVER) as i16;
        (field != 0).then(|| field as isize - layout::CALL_FRAME_RECEIVER_BIAS as isize)
    }

    #[inline(always)]
    fn argc(self) -> u32 {
        u32::from((self.0 >> layout::CALL_FRAME_ARGC) as u8)
    }

    #[inline(always)]
    fn registers(self) -> usize {
        (self.0 >> layout::CALL_FRAME_REGISTERS) as usize
    }

    /// The opcode byte of the call with no list for this receiver and argument count, if there is
    /// one: `CallProperty<N>` or `CallUndefinedReceiver<N>` (`N` at most 2). No other call opcode of
    /// entry 23 has the byte (checked below).
    #[inline(always)]
    fn short_opcode(self) -> u32 {
        let first = if self.receiver().is_some() {
            Opcode::CallProperty0
        } else {
            Opcode::CallUndefinedReceiver0
        };
        first as u32 + self.argc()
    }

    /// The size of that instruction: the opcode, the callee, the receiver, the arguments and the
    /// Call slot, 1 byte each (checked in `slow/call.rs`).
    #[inline(always)]
    fn short_size(self) -> usize {
        3 + self.receiver().is_some() as usize + self.argc() as usize
    }
}

/// Where the arguments of a call instruction with no prefix are.
#[derive(Clone, Copy)]
struct SiteArgs {
    fp: *mut u64,
    /// The operand byte of the first argument, or of the register list.
    first: *const u8,
    /// `None`: 1 register operand for each argument. Else a list, whose first `skip` registers (the
    /// receiver) are no arguments.
    skip: Option<u8>,
}

impl SiteArgs {
    /// The arguments of the call `site` at `pc` of the frame `fp`; `None` for a prefixed call, which
    /// has other places.
    ///
    /// # Safety
    /// `pc` is the instruction of `site` in verified code of the live frame `fp`.
    #[inline(always)]
    unsafe fn of(fp: *mut u64, pc: *const u8, site: SiteWord) -> Option<SiteArgs> {
        // SAFETY: caller contract.
        let op = unsafe { *pc };
        let receiver = site.receiver().is_some();
        if u32::from(op) == site.short_opcode() {
            // After the opcode, the callee and the receiver.
            let first = pc.wrapping_add(2 + receiver as usize);
            return Some(SiteArgs {
                fp,
                first,
                skip: None,
            });
        }
        (op == Opcode::CallProperty as u8
            || op == Opcode::CallAnyReceiver as u8
            || op == Opcode::CallUndefinedReceiver as u8)
            .then_some(SiteArgs {
                fp,
                first: pc.wrapping_add(2),
                skip: Some(receiver as u8),
            })
    }

    /// Argument `i`.
    ///
    /// # Safety
    /// `i` is below the argument count of the call, and its frame is live.
    #[inline(always)]
    unsafe fn get(self, i: u32) -> u64 {
        // SAFETY: caller contract: the operands of a verified call, 1 byte each (checked in
        // `slow/call.rs`), name registers of the live frame. A register list holds locals only, so
        // its operand is the slot of the first one.
        unsafe {
            let slot = match self.skip {
                None => {
                    let byte = i32::from(*self.first.add(i as usize) as i8);
                    crate::interp::dsl::R::from_operand(byte).0
                }
                Some(skip) => isize::from(*self.first as i8) + isize::from(skip) + i as isize,
            };
            *self.fp.offset(slot)
        }
    }

    /// The size of the call instruction: a list form has the opcode, the callee, the list, the count
    /// and the Call slot.
    #[inline(always)]
    fn size(self, site: SiteWord) -> usize {
        if self.skip.is_none() {
            site.short_size()
        } else {
            5
        }
    }
}

/// `short_opcode` names a list form for no word: `CallProperty` and `CallAnyReceiver` lie below both
/// ranges, and `CallUndefinedReceiver`, with no receiver, below its own.
const _: () = {
    assert!((Opcode::CallAnyReceiver as u8) < Opcode::CallProperty0 as u8);
    assert!((Opcode::CallProperty as u8) < Opcode::CallProperty0 as u8);
    assert!((Opcode::CallUndefinedReceiver as u8) < Opcode::CallUndefinedReceiver0 as u8);
};

native_fns! {
    /// Entry 23 for a host callee of the call at `off` (lane host-calls): it runs the
    /// call, so the text makes one table call with the tests of a call, not two. The result is 0
    /// for the text, which then calls entry 22 for the same call (`Cold::Slow`): [`rt_call_lean`]
    /// finds the mark [`HOST_RAN`] and gives the step result at once.
    ///
    /// ```text
    ///   entry 23: a leaf form for this argument count ([`leaf_ran`]) ──> the result
    ///               it gives the call up ─┐
    ///             the host call ([`host_ran`], `call::run_host_at`) ──> the result, or a throw
    ///     a result                     out_acc = it, out_fp = 0 | HOST_RAN
    ///     a throw                      out_fp, out_pc, out_acc = the state, out_fp | HOST_RAN
    ///   the text: 0 ──> entry 22: the mark? clear it ──> out_acc | 0
    /// ```
    ///
    /// Nothing runs between the two entries but the text of this call, so no other call finds the
    /// mark, and no GC point lies between (`out_acc` is no root).
    ///
    /// The steps are those of `slow::call_property` and `slow::call_undefined` (a list form: of
    /// `slow::call`), in their order. What the site word says is not read from the instruction.
    ///
    /// It refuses (0, nothing changed, no mark) what entry 22 must see: a prefixed call, a poll or a
    /// call record due, a callee that may push a frame (`apply` and `call` of a FUNCTION) or that is of
    /// another realm, and every call while some isolate has its fast paths off.
    ///
    /// The tests of a leaf form are here, with no register saved.
    ///
    /// # Safety
    /// As [`rt_call_frame`]; the callee of that call is a host FUNCTION.
    #[inline(never)]
    unsafe fn rt_call_host(cx: *mut NativeCx, fp: *mut u64, off: u32, w: u64) -> u64 {
        count_call_frame(CallFrame::Slot);
        // SAFETY: caller contract, as in `call_frame`.
        let cx = unsafe { &mut *cx.cast::<Cx>() };
        if cx.budget <= 0
            || crate::profile::call_window_after_unit(cx.budget - 1)
            || call::any_fast_paths_off()
        {
            return host_ran_zero();
        }
        let site = SiteWord(w);
        let pc = FrameRef(fp).info().code.wrapping_add(off as usize);
        // SAFETY: the site word names the callee register of the live frame `fp`, which holds a
        // FUNCTION, and `pc` is a call instruction of verified code (caller contract).
        let (callee, op) = unsafe { (*fp.offset(site.callee()), *pc) };
        // SAFETY: as above.
        unsafe { core::hint::assert_unchecked(crate::kinds::is_cell_bits(callee)) };
        let fi = object::function_info(callee);
        let argc = site.argc();
        if u32::from(op) == site.short_opcode()
            && let Some(form) = fi.leaf
            && call::leaf_stack_fits(cx, fp.wrapping_add(site.registers()), argc)
        {
            debug_assert!(argc <= 2);
            let key = u32::from(fi.leaf_key);
            // Nothing of the tests but `form` stays in a register (`again`).
            let (w, pc) = (again(w), again(pc.addr() as u64));
            let pc = core::ptr::with_exposed_provenance(pc as usize);
            if key == argc + 1 {
                // SAFETY: caller contract, and the tests above.
                return unsafe { leaf_form::<false, false>(cx, fp, pc, w, UNDEFINED, form) };
            }
            if key == (argc + 1) | u32::from(crate::leaf::GC_BIT) {
                // SAFETY: caller contract, and the tests above.
                return unsafe { leaf_form_gc::<false>(cx, fp, pc, w, form) };
            }
            // (a form for each argument count of these instructions)
            if key == u32::from(crate::leaf::ANY) {
                // SAFETY: caller contract, and the tests above.
                return unsafe { leaf_form_gc::<true>(cx, fp, pc, w, form) };
            }
            if (argc == 1 && key == u32::from(crate::leaf::DATA1))
                || (argc == 2 && key == u32::from(crate::leaf::DATA2))
            {
                // SAFETY: caller contract, and the tests above.
                return unsafe { leaf_form_data(cx, fp, pc, w, form) };
            }
            if key == u32::from(crate::leaf::LIST) {
                // SAFETY: caller contract, and the tests above.
                return unsafe { leaf_form_list(cx, fp, pc, w, form) };
            }
        }
        // SAFETY: caller contract, and the tests above.
        unsafe { host_ran(cx, fp, pc, w) }
    }
}

/// Reads the receiver and the arguments of the call at `pc` and runs its leaf form ([`leaf_ran`]).
///
/// # Safety
/// As [`rt_call_host`] with the site word `w`, for an instruction with no list at `pc` of the live top
/// frame `fp`; `form` is the leaf form of its callee for its argument count.
#[inline(always)]
unsafe fn leaf_form<const GC: bool, const ANY: bool>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    w: u64,
    data: u64,
    form: crate::leaf::LeafFn,
) -> u64 {
    let site = SiteWord(w);
    cx.out_fp = fp;
    cx.out_pc = pc.wrapping_add(site.short_size());
    let argc = site.argc();
    // SAFETY: the registers of the verified call at `pc` in the live frame `fp`: argument `i` is the
    // operand after the callee and the receiver, 1 byte (`SiteWord::short_size`). Caller contract;
    // `out_fp` and `out_pc` are the frame and the end of the call.
    unsafe {
        let first = 2 + site.receiver().is_some() as usize;
        let arg = |i: usize| {
            let byte = i32::from(*pc.add(first + i) as i8);
            *fp.offset(crate::interp::dsl::R::from_operand(byte).0)
        };
        let this = site.receiver().map_or(UNDEFINED, |r| *fp.offset(r));
        let a = if argc > 0 {
            arg(0)
        } else if GC && !ANY {
            data
        } else {
            UNDEFINED
        };
        let b = if argc > 1 { arg(1) } else { UNDEFINED };
        leaf_ran(cx, this, a, b, form, w)
    }
}

/// [`leaf_form`] of a GC form: it runs in the current realm, with the frame of the caller published
/// as `Runtime::enter` does it. A callee of another realm takes [`host_ran`], which refuses it.
///
/// # Safety
/// As [`leaf_form`].
#[inline(never)]
unsafe fn leaf_form_gc<const ANY: bool>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    w: u64,
    form: crate::leaf::LeafFn,
) -> u64 {
    // SAFETY: the callee register of the live frame `fp` (caller contract).
    let callee = unsafe { *fp.offset(SiteWord(w).callee()) };
    if object::function_realm(callee) != cx.realm {
        // SAFETY: caller contract.
        return unsafe { host_ran(cx, fp, pc, w) };
    }
    let off = pc.addr() - FrameRef(fp).info().code.addr();
    cx.rt().stack().set_fp(fp);
    // SAFETY: the offset slot of the live frame `fp`, and the caller contract.
    unsafe {
        *fp.offset(slot::BYTECODE_OFFSET) = crate::frame::int32_bits(off as i32);
        let data = if !ANY && SiteWord(w).argc() == 0 {
            object::function_context(callee)
        } else {
            UNDEFINED
        };
        leaf_form::<true, ANY>(cx, fp, pc, w, data, form)
    }
}

/// [`leaf_form_gc`] for a `leaf::DATA1` or `leaf::DATA2` form.
///
/// # Safety
/// As [`leaf_form`].
#[inline(never)]
unsafe fn leaf_form_data(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    w: u64,
    form: crate::leaf::LeafFn,
) -> u64 {
    let site = SiteWord(w);
    // SAFETY: the callee register of the live frame `fp` (caller contract).
    let callee = unsafe { *fp.offset(site.callee()) };
    if object::function_realm(callee) != cx.realm {
        // SAFETY: caller contract.
        return unsafe { host_ran(cx, fp, pc, w) };
    }
    let off = pc.addr() - FrameRef(fp).info().code.addr();
    cx.rt().stack().set_fp(fp);
    // SAFETY: caller contract, as in `leaf_form`.
    unsafe {
        *fp.offset(slot::BYTECODE_OFFSET) = crate::frame::int32_bits(off as i32);
        cx.out_fp = fp;
        cx.out_pc = pc.wrapping_add(site.short_size());
        let first = 2 + site.receiver().is_some() as usize;
        let arg = |i: usize| {
            let byte = i32::from(*pc.add(first + i) as i8);
            *fp.offset(crate::interp::dsl::R::from_operand(byte).0)
        };
        let this = site.receiver().map_or(UNDEFINED, |r| *fp.offset(r));
        let data = object::function_context(callee);
        if site.argc() == 1 {
            leaf_ran(cx, this, arg(0), data, form, w)
        } else {
            let pair = [arg(0), arg(1)];
            leaf_ran(
                cx,
                this,
                pair.as_ptr().expose_provenance() as u64,
                data,
                form,
                w,
            )
        }
    }
}

/// [`leaf_form_gc`] for a `leaf::LIST` form of a short call (0 to 2 arguments).
///
/// # Safety
/// As [`leaf_form`].
#[inline(never)]
unsafe fn leaf_form_list(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    w: u64,
    form: crate::leaf::LeafFn,
) -> u64 {
    let site = SiteWord(w);
    // SAFETY: the callee register of the live frame `fp` (caller contract).
    let callee = unsafe { *fp.offset(site.callee()) };
    if object::function_realm(callee) != cx.realm {
        // SAFETY: caller contract.
        return unsafe { host_ran(cx, fp, pc, w) };
    }
    let off = pc.addr() - FrameRef(fp).info().code.addr();
    cx.rt().stack().set_fp(fp);
    // SAFETY: caller contract, as in `leaf_form`.
    unsafe {
        *fp.offset(slot::BYTECODE_OFFSET) = crate::frame::int32_bits(off as i32);
        cx.out_fp = fp;
        cx.out_pc = pc.wrapping_add(site.short_size());
        let argc = site.argc();
        let first = 2 + site.receiver().is_some() as usize;
        let arg = |i: usize| {
            let byte = i32::from(*pc.add(first + i) as i8);
            *fp.offset(crate::interp::dsl::R::from_operand(byte).0)
        };
        let this = site.receiver().map_or(UNDEFINED, |r| *fp.offset(r));
        let args = [
            if argc > 0 { arg(0) } else { UNDEFINED },
            if argc > 1 { arg(1) } else { UNDEFINED },
        ];
        leaf_ran(
            cx,
            this,
            args.as_ptr().expose_provenance() as u64,
            u64::from(argc),
            form,
            w,
        )
    }
}

/// The leaf form of a host call that [`rt_call_host`] tested: the result goes to `Cx::out_acc`, with
/// the mark. A form that gives the call up changed nothing that JS can see (`leaf.rs`): then
/// [`host_ran`]. Gives 0.
///
/// # Safety
/// As [`rt_call_host`] with the site word `w`, for the call that ends at `cx.out_pc` in the live top
/// frame `cx.out_fp`: `this`, `a` and `b` are its receiver and arguments, and `form` is the leaf form
/// of its callee for its argument count.
#[inline(never)]
unsafe fn leaf_ran(
    cx: &mut Cx,
    this: u64,
    a: u64,
    b: u64,
    form: crate::leaf::LeafFn,
    w: u64,
) -> u64 {
    let v = form(cx, this, a, b);
    if v == crate::leaf::DECLINE {
        core::hint::cold_path();
        let pc = cx.out_pc.wrapping_sub(SiteWord(w).short_size());
        // SAFETY: caller contract: the form gave the call back.
        return unsafe { host_ran(cx, cx.out_fp, pc, w) };
    }
    #[cfg(feature = "tier-stats")]
    crate::interp::dsl::count_step(SiteWord(w).short_opcode() as u8);
    #[cfg(test)]
    call::LEAF_HITS.with(|h| h.set(h.get() + 1));
    call::fast_hit!(39);
    cx.tier.out_acc = v;
    cx.out_fp = core::ptr::without_provenance_mut(HOST_RAN);
    host_ran_zero()
}

/// The host call at `pc` with its frame ([`rt_call_host`]): it leaves the step result and the mark,
/// or refuses with nothing changed. Gives 0.
///
/// # Safety
/// As [`rt_call_host`] with the site word `w`, whose tests of the budget and of the fast paths hold.
#[inline(never)]
unsafe fn host_ran(cx: &mut Cx, fp: *mut u64, pc: *const u8, w: u64) -> u64 {
    let site = SiteWord(w);
    // SAFETY: caller contract, as in `rt_call_host`.
    let callee = unsafe { *fp.offset(site.callee()) };
    let fi = object::function_info(callee);
    let Some(h) = fi.host else {
        return host_ran_zero();
    };
    // SAFETY: the site word names a register of the live frame `fp`.
    let this = site
        .receiver()
        .map_or(UNDEFINED, |r| unsafe { *fp.offset(r) });
    // `apply` and `call` of an embedder have no mark (`leaf::FORWARD`).
    if object::function_realm(callee) != cx.realm
        || (object::is_function(this) && fi.leaf.is_none() && call::may_forward(cx, callee))
    {
        return host_ran_zero();
    }
    let argc = site.argc();
    // SAFETY: caller contract.
    let Some(args) = (unsafe { SiteArgs::of(fp, pc, site) }) else {
        return host_ran_zero();
    };
    let end = pc.wrapping_add(args.size(site));
    // SAFETY: `i` is below the argument count at each read, and the frame is live.
    let arg = |i: u32| unsafe { args.get(i) };
    // SAFETY: caller contract: `pc` is an instruction of verified code.
    #[cfg(any(feature = "tier-stats", feature = "ic-stats"))]
    let op = unsafe { *pc };
    #[cfg(feature = "tier-stats")]
    crate::interp::dsl::count_step(op);
    #[cfg(feature = "ic-stats")]
    if op == Opcode::CallProperty1 as u8 {
        slow::char_code_seam_count(cx, fp, h);
    }
    call::fast_hit!(if args.skip.is_none() { 6 } else { 0 });
    // SAFETY: `fp` is the live top frame, with no scratch area above it, `pc` its call of `callee`,
    // which is of the current realm, and `end` the instruction after it.
    let r = unsafe { call::run_host_at(cx, callee, fi, h, this, argc, arg, fp, pc, end) };
    match r {
        Ok(v) => {
            debug_assert!(v != 0);
            cx.tier.out_acc = v;
            cx.out_fp = core::ptr::without_provenance_mut(HOST_RAN);
            if crate::debug::after_step(cx, fp, pc, v) == 0 {
                // The state of T0 after the call, for a debugger: as after a throw.
                cx.out_fp = cx.out_fp.map_addr(|a| a | HOST_RAN);
            }
        }
        Err(ep9_value::Throw) => {
            let acc = crate::error::unwind(cx, fp, pc);
            let to = (cx.out_fp, cx.out_pc, acc);
            let r = crate::interp::dsl::step_result(cx, fp, end, to);
            if r != 0 {
                cx.tier.out_acc = r;
                cx.out_fp = core::ptr::null_mut();
            }
            debug_assert!(cx.out_fp.addr() & HOST_RAN == 0 && cx.out_fp.addr() <= fp.addr());
            cx.out_fp = cx.out_fp.map_addr(|a| a | HOST_RAN);
        }
    }
    host_ran_zero()
}

/// The slots that a pass of [`fill_frame_registers`] writes.
const FILL: usize = 4;

/// Writes undefined to the registers `[fp, top)` of a new frame, [`FILL`] slots per pass, 1 pass
/// at least: up to `FILL` slots past `top` get it too. They lie above the top frame, where no
/// live Value is (as the round-up of `call::fill_registers`).
///
/// # Safety
/// `[fp, top + FILL)` is writable and above every live frame and scratch Value.
#[inline(always)]
pub(crate) unsafe fn fill_frame_registers(fp: *mut u64, top: *mut u64) {
    let mut p = fp;
    loop {
        // SAFETY: the block has no instruction and gives `p` back. LLVM does not see the next
        // value of `p`, so it makes no wider loop, whose set-up costs more than these passes.
        #[allow(clippy::pointers_in_nomem_asm_block)]
        unsafe {
            core::arch::asm!("/* {0} */", inout(reg) p, options(pure, nomem, nostack, preserves_flags));
        }
        // 4 stores, no loop over them: LLVM makes a call of `memset_pattern16` of a loop or of
        // an array on macOS (then the entry is no leaf).
        const { assert!(FILL == 4) };
        // SAFETY: caller contract.
        unsafe {
            *p = UNDEFINED;
            *p.wrapping_add(1) = UNDEFINED;
            *p.wrapping_add(2) = UNDEFINED;
            *p.wrapping_add(3) = UNDEFINED;
        }
        p = p.wrapping_add(FILL);
        if p.addr() >= top.addr() {
            break;
        }
    }
}

/// The `tier-stats` count of one run of entry 23. Nothing without the feature.
#[inline(always)]
pub(crate) fn count_call_frame(what: CallFrame) {
    #[cfg(feature = "tier-stats")]
    CALL_FRAMES[what as usize].fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    #[cfg(not(feature = "tier-stats"))]
    let _ = what;
}

/// The counts of [`count_call_frame`]: process totals.
#[cfg(feature = "tier-stats")]
pub(crate) static CALL_FRAMES: [core::sync::atomic::AtomicU64; 9] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 9];

/// The counts of entry 23 so far (`tier::call_frame_counts`): zeros without the feature.
pub(crate) fn call_frame_counts() -> [u64; 9] {
    #[cfg(feature = "tier-stats")]
    return core::array::from_fn(|i| CALL_FRAMES[i].load(core::sync::atomic::Ordering::Relaxed));
    #[cfg(not(feature = "tier-stats"))]
    [0; 9]
}

// ---- T1 async functions: resumed-frame native dispatch --------------------------------------
//
// At the end of the file, so no cited line above moves.

/// Runs the native code of `fi` (Baseline or AotBaseline slot) for the resumed frame `fp` that
/// `call::run_resumed` or `generator::run_direct` pushed (it returns to the `Exit` stub). Form N calls the
/// slot entry; form T enters through the ENTER stub (`run_entry!`, which falls back to bytecode
/// under `Dispatch::Match`).
///
/// # Safety
/// `fp` is the published top frame of `fi`, pushed by `call::push_resume_frame` with `EXIT_STUB`
/// as its return pc, and `fi.slot` holds `Baseline` or `AotBaseline` code obeying the install
/// contract.
pub(crate) unsafe fn run_resumed_native(cx: &mut Cx, fi: &FunctionInfo, fp: *mut u64) -> u64 {
    if fi.feedback.get().is_null() {
        // As `interp::run` and `enter_native_with`: an AotBaseline module entry resumed before
        // it has a vector still gets its entry count / vector.
        slow::count_entry(cx, fp, fi.code);
    }
    // SAFETY: caller contract (`fi` has a Baseline or AotBaseline slot).
    let entry: NativeEntry = unsafe {
        core::mem::transmute::<*const (), NativeEntry>(core::ptr::with_exposed_provenance(
            fi.slot.entry(),
        ))
    };
    // SAFETY: `fp` is the published top frame of `fi` and returns to `EXIT_STUB`.
    let r = run_entry!(cx, fi, entry, fp);
    if r == 0 {
        debug_assert!(
            cx.rt().pending() != 0,
            "native code of {:?} returned 0 without a pending exception",
            fi.name
        );
    }
    r
}

// ---- the budget GC at a T1 poll (H10; `interp::stack_clear`) ----------------------------------

native_fns! {
    /// Clears the dead stack below the native code that called [`rt_poll`], then goes to
    /// [`gc_then_poll`]. No frame.
    ///
    /// # Safety
    /// As [`rt_poll`].
    #[unsafe(naked)]
    unsafe fn clear_then_poll(cx: *mut NativeCx, fp: *mut u64, off: u32) -> u64 {
        stack_clear::clear_then!(native, gc_then_poll)
    }

    /// The budget GC that waits for a poll, then [`rt_poll`].
    ///
    /// # Safety
    /// As [`rt_poll`].
    unsafe fn gc_then_poll(cx: *mut NativeCx, fp: *mut u64, off: u32) -> u64 {
        // SAFETY: caller contract.
        let (cx, pc) = unsafe { enter(cx, fp, off) };
        if pc.is_none() {
            return bad_offset(cx, off);
        }
        cx.rt().heap.collect_asked();
        slow::interrupt(cx, fp)
    }

    /// Clears the dead stack below the native code that called [`rt_poll_loop`], then goes to
    /// [`gc_then_poll_loop`]. No frame.
    ///
    /// # Safety
    /// As [`rt_poll_loop`].
    #[unsafe(naked)]
    unsafe fn clear_then_poll_loop(cx: *mut NativeCx, fp: *mut u64, off: u32, slot: u64) -> u64 {
        stack_clear::clear_then!(native, gc_then_poll_loop)
    }

    /// The budget GC that waits for a poll, then [`rt_poll_loop`].
    ///
    /// # Safety
    /// As [`rt_poll_loop`].
    unsafe fn gc_then_poll_loop(cx: *mut NativeCx, fp: *mut u64, off: u32, slot: u64) -> u64 {
        // SAFETY: caller contract.
        let (c, pc) = unsafe { enter(cx, fp, off) };
        if pc.is_none() {
            return bad_offset(c, off);
        }
        c.rt().heap.collect_asked();
        // SAFETY: caller contract; `c` is not used again. No GC waits now, so it does not come back.
        unsafe { rt_poll_loop(cx, fp, off, slot) }
    }
}

// ---- T1-ACCESS: entry 24 `access_push` ---------------------------------------------------------
//
// ```text
// T1 code (form T), the miss of a named load or store, or a CallRuntime --24--> rt_access_push
//   the case of the site is a getter or a setter, or the runtime function runs the class field
//   initializer:
//     a getter that only reads a field (`accessor::direct_read`)  -> its value
//     no initializer                                             -> undefined
//     a warm bytecode function of this realm, room, a budget unit
//                                                -> its frame; 0 with ACCESS_PUSHED (the text jumps)
//   another case that the fast body never takes (another accessor, an object in dictionary mode, a
//   megamorphic site: the text has asked the stub cache, and `load_front` knows no getter)
//                                                -> the runtime call of the cold body, at once
//   anything else -> the step (`step_lean`), as entries 14 and 19
// ```
//
// The conditions of the frame are those of `call::call_accessor`, whose call T0 makes with no
// record: so a site, a count and the budget are the same as in T0. The call that takes the last budget
// unit samples the callee first, as `call::last_units` does. What fails a condition (a due poll, a
// full stack throws, another realm switches) takes the call from Rust, as in T0.
//
// The frame is a VM frame above the caller, as the one of a `Call*`, not a nested run of a loop: a
// throw in the callee walks on to the handlers of the caller, and the stack trace names the caller by
// its offset slot (H14).

/// The sizes of the one-byte forms that [`push_access`] reads, and the places of their operands.
const _: () = {
    let s = OperandScale::Single;
    assert!(Opcode::GetNamedProperty.info().size(s) == 4);
    assert!(Opcode::GetNamedPropertyStar.info().size(s) == 5);
    assert!(Opcode::SetNamedProperty.info().size(s) == 4);
    assert!(Opcode::CallRuntime.info().size(s) == 5);
};

native_fns! {
    /// [`RuntimeTableTail::access_push`](crate::layout::RuntimeTableTail::access_push).
    ///
    /// # Safety
    /// As [`rt_step1`], for a frame `fp` of form T code.
    pub(crate) unsafe fn rt_access_push(cx: *mut NativeCx, fp: *mut u64, off: u32, acc: u64) -> u64 {
        // SAFETY: caller contract.
        match unsafe { push_access(cx, fp, off, acc) } {
            Some(r) => r,
            // SAFETY: caller contract.
            None => unsafe { step_lean(cx, fp, off, acc, None) },
        }
    }
}

/// The sample of `fi`, whose frame the access at `pc` of the frame `fp` pushes with the last budget
/// unit. No GC point.
#[cold]
#[inline(never)]
fn access_sample(cx: &mut Cx, fp: *mut u64, pc: *const u8, fi: &crate::unit::FunctionInfo) {
    let rt = cx.rt();
    rt.enter(fp, pc);
    crate::tier::sample_with_vector(rt, fi, crate::tier::callee_reason(fp, fi));
}

/// The step result of the access of `len` bytes at `pc`, whose runtime call gave `r`: the value,
/// which a load also writes to the register at `star`, or 0 for a pending exception, which goes to its
/// handler ([`slow::unwind`]), as after a cold body ([`step_cold`]). GC point (the unwind).
///
/// # Safety
/// `fp` is the live top frame, `pc` an instruction of its verified code, and `star` the offset of a
/// register of that frame.
#[inline(always)]
unsafe fn access_result(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    len: usize,
    star: Option<isize>,
    r: u64,
) -> u64 {
    if r == 0 {
        core::hint::cold_path();
        let acc = slow::unwind(cx, fp, pc);
        let to = (cx.out_fp, cx.out_pc, acc);
        return crate::interp::dsl::step_result(cx, fp, pc.wrapping_add(len), to);
    }
    if let Some(at) = star {
        // SAFETY: caller contract.
        unsafe { *fp.offset(at) = r };
    }
    r
}

/// The ways of [`rt_access_push`] that need no step; `None`: nothing changed, the step does the whole
/// instruction. GC point, but not before a pushed frame.
///
/// # Safety
/// As [`rt_access_push`].
#[inline(always)]
unsafe fn push_access(cx: *mut NativeCx, fp: *mut u64, off: u32, acc: u64) -> Option<u64> {
    const LOAD: u8 = Opcode::GetNamedProperty as u8;
    const LOAD_STAR: u8 = Opcode::GetNamedPropertyStar as u8;
    const STORE: u8 = Opcode::SetNamedProperty as u8;
    const RUNTIME: u8 = Opcode::CallRuntime as u8;
    const INITIALIZER: u16 = ep9_bytecode::RuntimeId::RunClassFieldsInitializer as u16;
    let caller = FrameRef(fp).info();
    if off >= caller.code_len || (cfg!(debug_assertions) && step_refused(fp, off, None)) {
        return None;
    }
    let pc = caller.code.wrapping_add(off as usize);
    // SAFETY: caller contract: `cx` came from `&mut Cx`, whose borrow is not used while native code
    // runs.
    let cx = unsafe { &mut *cx.cast::<Cx>() };
    // SAFETY: each read below is in the one-byte form of the instruction at `pc` of verified code
    // (the sizes are checked above). A `Wide` prefix is no opcode of the match.
    let byte = |i: usize| unsafe { *pc.add(i) };
    let slot_of = |i: usize| crate::interp::dsl::R::from_operand(i32::from(byte(i) as i8)).0;
    // SAFETY: a register operand of verified code names a slot of the live frame `fp`.
    let reg = |i: usize| unsafe { *fp.offset(slot_of(i)) };
    let op = byte(0);
    let (len, star) = match op {
        LOAD_STAR => (5, Some(slot_of(4))),
        RUNTIME => (5, None),
        _ => (4, None),
    };
    // `None` for `f`: a case with no frame to push.
    let (f, this, arg, case) = match op {
        LOAD | LOAD_STAR => {
            let (o, key) = (reg(1), caller.constant(u32::from(byte(2))));
            let i = u32::from(byte(3));
            match slow::property::load_front(cx.rt(), caller, o, i, key) {
                Some(crate::ic::Front::Getter(g)) => {
                    if let Some(v) = crate::accessor::direct_read(cx.rt(), g, o) {
                        crate::interp::dsl::count_step(op);
                        // SAFETY: caller contract; `star` is an operand of the instruction.
                        return Some(unsafe { access_result(cx, fp, pc, len, star, v) });
                    }
                    let case = Rest::Load(key, i, Some(crate::ic::Front::Getter(g)));
                    (Some(g), o, None, case)
                }
                None if !crate::ic::is_mega_object(caller, i, o) => return None,
                case => (None, o, None, Rest::Load(key, i, case)),
            }
        }
        STORE => {
            let (o, key) = (reg(1), caller.constant(u32::from(byte(2))));
            let i = u32::from(byte(3));
            let f = match crate::ic::store_front(cx.rt(), caller, o, i, key)? {
                crate::ic::StoreFront::Setter(f) => Some(f),
                crate::ic::StoreFront::Generic => None,
            };
            (f, o, Some(acc), Rest::Store(key, i))
        }
        RUNTIME if u16::from_le_bytes([byte(1), byte(2)]) == INITIALIZER && byte(4) == 2 => {
            // SAFETY: the register list of 2 registers from operand 1 lies in the frame.
            let this = unsafe { *fp.offset(slot_of(3) + 1) };
            if crate::construct_ic::has_first_fields(reg(3), this) {
                crate::interp::dsl::count_step(op);
                return Some(UNDEFINED);
            }
            let Some(f) = slow::class_fields::class_fields_initializer(cx, reg(3)) else {
                crate::interp::dsl::count_step(op);
                return Some(UNDEFINED);
            };
            if crate::construct_ic::keeps_fields(reg(3), this, f) {
                // The step runs the initializer and keeps what it did for the next objects.
                return None;
            }
            (Some(f), this, None, Rest::Step)
        }
        _ => return None,
    };
    if let Some(f) = f {
        // SAFETY: caller contract; `f` is the callable of the case and `this` a live Value.
        let pushed = unsafe { push_accessor(cx, fp, pc, caller, f, this, arg) };
        if pushed.is_some() {
            crate::interp::dsl::count_step(op);
            return pushed;
        }
    }
    let r = match case {
        Rest::Step => return None,
        Rest::Load(key, i, case) => slow::property::get_named_case(cx, fp, pc, this, key, i, case),
        Rest::Store(key, i) => slow::property::set_named_miss(cx, fp, pc, this, key, acc, i, false),
    };
    crate::interp::dsl::count_step(op);
    // SAFETY: caller contract; `star` is an operand of the instruction.
    let r = unsafe { access_result(cx, fp, pc, len, star, r) };
    Some(crate::debug::after_step(cx, fp, pc, r))
}

/// What is left of an access whose frame [`push_access`] does not push: the runtime call that the cold
/// body of T0 would make for the same case, or the whole step.
enum Rest {
    /// A load of the name (a constant) with a slot and the answer of its front.
    Load(u64, u32, Option<crate::ic::Front>),
    /// A store to the name with a slot.
    Store(u64, u32),
    Step,
}

/// The frame of the accessor `f` for the access at `pc` of the frame `fp` of `caller`, with `this` and
/// the value `arg` of a store, and what the text reads of it (entry 24). `None`: nothing changed. No
/// allocation, no JS: not a GC point.
///
/// # Safety
/// As [`rt_access_push`]; `pc` is the start of the instruction at `off`.
#[inline(always)]
unsafe fn push_accessor(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    caller: &crate::unit::FunctionInfo,
    f: u64,
    this: u64,
    arg: Option<u64>,
) -> Option<u64> {
    // `call::call_accessor` has the same conditions. An object as `this` needs no wrap.
    if !object::is_function(f) || !object::is_object(this) || cx.budget <= 0 {
        return None;
    }
    let fi = object::function_info(f);
    // A function with a vector has bytecode and is compiled, and its calls are not counted.
    if fi.vector.get() == UNDEFINED
        || fi.is_class_constructor()
        || object::function_realm(f) != cx.realm
    {
        return None;
    }
    if cx.budget == 1 {
        // The callee gets its T1 sample here (`call::last_units`), with the reason of a direct call.
        access_sample(cx, fp, pc, fi);
    }
    let start = call::start_pc(fi)?;
    let kept = if arg.is_some() {
        layout::ACCESS_SLOTS
    } else {
        0
    };
    let base = fp.wrapping_add(caller.register_count as usize + kept);
    // SAFETY: `fp` is the live top frame, so every slot from its top on is free, and `push_frame`
    // tests that the frame ends below the limit before it writes. The return pc is null until the
    // text writes the marker: nothing walks the frame before (no GC point and no call lies
    // between).
    let nfp = unsafe {
        call::push_frame(
            base,
            cx.stack_limit,
            fi,
            f,
            this,
            u32::from(arg.is_some()),
            |_| arg.unwrap_or(UNDEFINED),
            fp,
            core::ptr::null(),
            object::function_context(f),
            UNDEFINED,
        )?
    };
    let off = (pc.addr() - caller.code.addr()) as i32;
    // SAFETY: the offset slot of the live frame `fp`, and the slot below the frame of a setter.
    unsafe {
        *fp.offset(slot::BYTECODE_OFFSET) = crate::frame::int32_bits(off);
        if let Some(value) = arg {
            *base.sub(1) = value;
        }
    }
    cx.budget -= 1;
    cx.out_fp = nfp;
    cx.out_pc = start;
    cx.tier.out_acc = layout::ACCESS_PUSHED;
    Some(0)
}

// ---- T1-CONSTRUCT: entry 30 `construct_site` (and 25 `construct_frame`) ------------------------
//
// ```text
// T1 code (form T), `Construct`
//   --> `t1_call::construct_text`: a constructor with its own code, the first shape of new.target is known,
//       room in the TLAB --> the receiver, the 2 frames, the code
//   --30--> `t1_call::construct_site`, for every other one: construct_frame(cx, fp, off, called, argc, i):
//       the same steps, and also a class with the default constructor; the first shape from the site handler; a
//       receiver from the heap
//       a construct that T0 polls, records or does not push --> 0 (entry 22 makes it)
// ```
//
// The tests are those of the T0 construct path (`construct_ic::fast`, `slow::call::construct`), and
// the frames are the ones of `call::push_construct_stub` and `call::push_frame`. A derived
// constructor gets the hole as its receiver: it makes no object, so new.target needs no first shape.

/// What entry 30 did (the `tier-stats` counts, `tier::construct_frame_counts`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ConstructFrame {
    /// The frames for form T code, with a receiver from the TLAB or none.
    Leaf,
    /// The same with a receiver from the heap, or with a first shape from the site.
    Direct,
    /// The frames for T0.
    T0,
    /// Entry 22 makes the construct.
    Refused,
}

/// The `tier-stats` count of one run of entry 30. Nothing without the feature.
#[inline(always)]
fn count_construct_frame(what: ConstructFrame) {
    #[cfg(feature = "tier-stats")]
    CONSTRUCT_FRAMES[what as usize].fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    #[cfg(not(feature = "tier-stats"))]
    let _ = what;
}

/// The counts of [`count_construct_frame`]: process totals.
#[cfg(feature = "tier-stats")]
static CONSTRUCT_FRAMES: [core::sync::atomic::AtomicU64; 4] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 4];

/// The counts of entry 30 so far (`tier::construct_frame_counts`): zeros without the feature.
pub(crate) fn construct_frame_counts() -> [u64; 4] {
    #[cfg(feature = "tier-stats")]
    return core::array::from_fn(|i| {
        CONSTRUCT_FRAMES[i].load(core::sync::atomic::Ordering::Relaxed)
    });
    #[cfg(not(feature = "tier-stats"))]
    [0; 4]
}

native_fns! {
    /// [`RuntimeTableTail::construct_frame`](crate::layout::RuntimeTableTail::construct_frame), which no text
    /// calls any more: [`construct_frame`] with the operands of the site word `w`.
    ///
    /// # Safety
    /// The [`RuntimeTable`] contract for `(cx, fp, off)`, with `w` the site word of the `Construct`
    /// at `off` of the function of frame `fp`, which is the live top frame, and new.target in
    /// `Cx::out_acc`.
    unsafe fn rt_construct_frame(cx: *mut NativeCx, fp: *mut u64, off: u32, w: u64) -> u64 {
        let argc = u32::from((w >> layout::CALL_FRAME_ARGC) as u8);
        let i = u32::from((w >> layout::CONSTRUCT_FRAME_SLOT) as u16);
        // SAFETY: caller contract: the site word names a register of the live frame `fp`, and the Call slot. The
        // slots of the arguments are free, and the text writes them after this.
        unsafe {
            let called = *fp.offset((w >> layout::CALL_FRAME_CALLEE) as i16 as isize);
            construct_frame(cx, fp, off, called, argc, i)
        }
    }
}

/// The 2 frames of the `Construct` at `off` of the frame `fp` for the callee `called` with `argc` arguments, for
/// `t1_call::construct_other`: the start of the form T code of the constructor, or [`layout::CALL_FRAME_T0`] for
/// one that runs in T0, with the frame of the constructor in `Cx::out_fp`. 0: all tests come before the first
/// write, so nothing changed, and entry 22 makes the construct. The stub frame has no return pc yet.
///
/// It is the way of T0 (`construct_ic::fast`), and what the text of `t1_call::construct_text` leaves: a class with
/// the default constructor, an object from the heap, the first shape from the site handler.
///
/// # Safety
/// The [`RuntimeTable`] contract for `(cx, fp, off)`, with new.target in `Cx::out_acc`; `called` is the callee
/// register, `i` the Call slot of the instruction in the vector of its function, and the
/// arguments lie in the frame that has `argc` parameters, above the stub frame.
pub(crate) unsafe fn construct_frame(
    native_cx: *mut NativeCx,
    fp: *mut u64,
    off: u32,
    called: u64,
    argc: u32,
    i: u32,
) -> u64 {
    let refused = || {
        count_construct_frame(ConstructFrame::Refused);
        0
    };
    #[cfg(debug_assertions)]
    assert!(insn_start(fp, off) && site_insn(fp, off, is_call_seam).is_some());
    // SAFETY: caller contract: `native_cx` came from `&mut Cx`, whose borrow is not used while
    // native code runs.
    let cx = unsafe { &mut *native_cx.cast::<Cx>() };
    no_call_mark(cx);
    if !object::is_function(called) {
        return refused();
    }
    let (mut callee, mut fi) = (called, object::function_info(called));
    let called_derived = fi.is_derived();
    if fi.is_default_derived() {
        // As `construct_ic::fast` (PAST-DEFAULTS).
        if call::any_fast_paths_off() {
            return refused();
        }
        if let Some(past) = crate::construct_ic::past_defaults(called, cx.realm) {
            (callee, fi) = past;
        }
    }
    if fi.is_default_fields() {
        // Entry 22 `call_push` takes the frames of `slow::call` (`default_fields`).
        return refused();
    }
    let threaded = fi.slot.form() == crate::dispatch::FORM_THREADED;
    // (A host constructor, as `new Map()`, ends here.)
    if !fi.is_constructor()
        || (!threaded && fi.slot.kind_byte() != DispatchKind::Interp as u8)
        || object::function_realm(callee) != cx.realm
    {
        return refused();
    }
    if threaded {
        // What a form T slot says (`call_frame`).
        debug_assert!(is_threaded(fi) && fi.is_bytecode() && !fi.feedback.get().is_null());
    }
    // The record of the site is made: the slot has this callee, or the site is megamorphic.
    let caller = FrameRef(fp).info();
    let Some(v) = crate::feedback::vector(caller) else {
        return refused();
    };
    let key = crate::feedback::key(v, i);
    let new_target = cx.tier.out_acc;
    let record = crate::feedback::value(v, i);
    let handler = crate::kinds::is_cell_bits(record);
    if key != called {
        if key != crate::frame::HOLE {
            return refused();
        }
    } else if !handler && new_target == called && !called_derived {
        // T0 asks each time whether the site can have a handler now.
        return refused();
    }
    let stub = fp.wrapping_add(caller.register_count as usize + crate::construct_ic::STUB_SLOTS);
    // The place and the size test, as in `call_frame`: the stub frame has no registers, so the frame
    // of the constructor starts at its `fp`. The site put the arguments below `place`.
    let place = stub.wrapping_add(argc as usize + 1 + HEADER);
    let nfp = stub
        .wrapping_add(call::frame_args_branch(argc, fi.parameter_count) + 1 + HEADER)
        .map_addr(|a| a & !7);
    if nfp.wrapping_add(fi.register_count as usize + FILL).addr() > cx.stack_limit.addr() {
        return refused();
    }
    // The last unit is for entry 22: it samples the constructor (`tier.rs`).
    let budget = cx.budget - 1;
    if budget <= 0 {
        return refused();
    }
    // The count of a callee with no vector (`interp::ops::count_call`).
    let mut calls = None;
    if !threaded && fi.feedback.get().is_null() {
        let n = fi.invocations.get() + 1;
        if n >= cx.feedback_threshold {
            return refused();
        }
        calls = Some(n);
    }
    let rt = cx.rt();
    let mut what = ConstructFrame::Leaf;
    let this = if fi.is_derived() {
        // T0 takes the callee for a new.target that is no constructor (`slow::call`).
        if new_target != called && !object::is_constructor(new_target) {
            return refused();
        }
        crate::frame::HOLE
    } else {
        // As `construct_ic::fast`, also the request for an entry after the allocation: the table of T1
        // code holds what the one of T0 holds, and with it the counts of the sites are the same.
        let e = rt.first_shapes.get(rt, new_target);
        let shape = match e {
            Some(e) => e.shape(),
            None => match crate::construct_ic::site_shape(v, i, new_target) {
                Some(shape) => shape,
                None => return refused(),
            },
        };
        match e.and_then(|e| e.receiver(rt, callee)) {
            Some(this) => this,
            None => {
                what = ConstructFrame::Direct;
                // GC point: the constructor and the arguments are in registers of `fp`, new.target
                // and the shape in Rust locals.
                rt.enter(fp, caller.code.wrapping_add(off as usize));
                let this = object::alloc_from_shape(rt, crate::kinds::OBJECT, shape);
                if e.is_none() {
                    crate::construct_ic::put_first(rt, new_target, shape);
                }
                this.to_value().to_bits()
            }
        }
    };
    if let Some(n) = calls {
        fi.invocations.set(n);
    }
    if !handler {
        // A site with no handler counts its constructs, as T0 does (`construct_ic::miss`).
        crate::feedback::set_count(v, i, crate::construct_ic::next_count(record));
    }
    // (A GC of the allocation can have asked for a poll: the budget is read again.)
    cx.budget -= 1;
    cx.out_fp = nfp;
    // SAFETY: `fp` is the live top frame, so `[fp + registers, stack_limit)` is free, and the 2
    // frames with `FILL` more slots lie in it (the size test). The return pc of the stub frame is
    // null until the caller writes the marker: nothing walks the frames before (no GC point and no
    // call lies between). The arguments go up first, from the first one, which is the highest: they lie
    // where the frame has its missing ones.
    unsafe {
        if nfp != place {
            for k in 0..argc as isize {
                *nfp.offset(slot::PARAM0 - k) = *place.offset(slot::PARAM0 - k);
            }
        }
        *fp.offset(slot::BYTECODE_OFFSET) = crate::frame::int32_bits(off as i32);
        *stub.offset(slot::RECEIVER) = this;
        let none = || UNDEFINED;
        let info = &rt.construct_stub;
        call::write_call_header::<false>(stub, info, called, 0, fp, core::ptr::null(), none);
        *nfp.offset(slot::RECEIVER) = this;
        let context = || object::function_context(callee);
        let ret = crate::interp::CONSTRUCT_RETURN_STUB.as_ptr();
        let argc_word = argc | crate::frame::CONSTRUCT_BIT;
        call::write_call_header::<false>(nfp, fi, callee, argc_word, stub, ret, context);
        *nfp.offset(slot::NEW_TARGET) = new_target;
        call::fill_missing_args(stub, nfp, argc);
        fill_frame_registers(nfp, nfp.wrapping_add(fi.register_count as usize));
    }
    if threaded {
        count_construct_frame(what);
        return fi.slot.entry() as u64;
    }
    count_construct_frame(ConstructFrame::T0);
    cx.out_pc = fi.code;
    layout::CALL_FRAME_T0
}

// ---- T1-ACCESS-FRAME: entry 32 `access_site` (and 28 `access_frame`) ----------------------------
//
// ```text
// T1 code (form T), a named load or store with the case `h` of the receiver `o`
//   --> the text of its kind (`t1_call::access_text`): the usual getter or setter, and a getter that only
//       reads a field
//   --32--> `t1_call::access_site`: every other one, an access with no case (entry 24, `rt_access_push`), and
//     a getter that the text found and `t1_call::getter_site` cannot read (rt_access_frame_any)
//     rt_access_frame(cx, fp, off, acc, h, o), a leaf:
//     `h` is a getter or a setter case of the receiver `o` whose function has form T code
//                                 --> ACCESS_ENTERED: its frame, the code start in `out_pc`
//     another function: a tail jump to rt_access_frame_any, the same steps, and also
//       a getter that only reads a field (`accessor::direct_read`)      --> its value
//       a function that runs in T0                                      --> 0, as entry 24 with a frame
//     a setter that pushes no such frame: a tail jump to rt_access_setter, the call of T0
//       (`slow::property::set_cached`)                                  --> the value of the store, or 0
//     a getter that pushes no such frame: a tail jump to rt_access_getter
//       a getter of the engine with a leaf form (`call::getter_form`)   --> its value
//       another one: the call of T0 (`slow::property::get_cached`)      --> its value, or 0
//     no such case, and a call that T0 polls or samples: a tail jump to entry 24
// ```
//
// The site has found the case, as `ic::front` does, so nothing is decoded and no slot is read. The tests
// are those of [`push_accessor`], and the frame is the same one.
//
// No hook and no sample may come between the read of `slot.entry()` and the jump to the code, as for entry
// 26: a round of the tier could unmap the code (`tier/end.rs`), and the new frame is not in the chain yet.

native_fns! {
    /// The access of a site whose case `h` for the receiver `o` is no field (`t1_call::access_other`): the
    /// results of entry 24 ([`rt_access_push`]), and [`layout::ACCESS_ENTERED`] for a frame with form T code,
    /// with the start of the code in `Cx::out_pc`. The frame has no return pc yet.
    ///
    /// # Safety
    /// The [`RuntimeTable`] contract for `(cx, fp, off)`: `fp` is the live top frame of form T code, and
    /// `off` a `GetNamedProperty`, a `GetNamedPropertyStar` or a `SetNamedProperty` of its function. `h`
    /// is undefined, or the case that the slot of this instruction has for the ShapeId of the receiver `o`, a
    /// cell.
    /// `acc` is the accumulator.
    pub(crate) unsafe fn rt_access_frame(
        cx: *mut NativeCx,
        fp: *mut u64,
        off: u32,
        acc: u64,
        h: u64,
        o: u64,
    ) -> u64 {
        // One body for each kind: the frames of the 2 differ by the argument.
        match crate::ic::setter::accessor_case(h) {
            // SAFETY: caller contract, and `c` is the case `h` of that kind.
            Some((c, false)) => unsafe { access_frame::<false>(cx, fp, off, acc, c, o) },
            // SAFETY: as above.
            Some((c, true)) => unsafe { access_frame::<true>(cx, fp, off, acc, c, o) },
            // SAFETY: caller contract.
            None => unsafe { rt_access_push(cx, fp, off, acc) },
        }
    }

    /// [`RuntimeTableTail::access_frame`](crate::layout::RuntimeTableTail::access_frame), which no text calls
    /// any more: [`rt_access_frame`], and it keeps the 2 words of the text.
    ///
    /// # Safety
    /// As [`rt_access_frame`]; the text wrote the 2 slots above the registers of `fp`.
    unsafe fn rt_access_kept(
        cx: *mut NativeCx,
        fp: *mut u64,
        off: u32,
        acc: u64,
        h: u64,
        o: u64,
    ) -> u64 {
        // SAFETY: caller contract: `fp` is the live top frame, so the slots above its registers are free.
        let (at, place) = unsafe {
            let at = fp.add(FrameRef(fp).info().register_count as usize);
            (at, *at)
        };
        // SAFETY: caller contract.
        let r = unsafe { rt_access_frame(cx, fp, off, acc, h, o) };
        // SAFETY: as above, and `fp` is live after a result. After a 0 the frame can be gone, but then no
        // other frame is at its place yet.
        unsafe {
            if r == 0 {
                *fp.offset(slot::BYTECODE_OFFSET) = crate::frame::int32_bits(off as i32);
            } else if r != layout::ACCESS_ENTERED {
                // JS that ran above `fp` wrote its frames there.
                *at = place;
                *at.add(1) = r;
            }
        }
        r
    }

    /// [`rt_access_frame`] for the accessor `f` (its bit 0: a setter) that is not in form T code with as
    /// many parameters as arguments, or that may only read a field. A function of its own, reached by a
    /// tail jump, so the direct call saves no register for it.
    ///
    /// # Safety
    /// As [`rt_access_frame`]; `f` is a FUNCTION cell, plus 1 for a setter, and `o` an object.
    #[inline(never)]
    pub(crate) unsafe fn rt_access_frame_any(
        native_cx: *mut NativeCx,
        fp: *mut u64,
        off: u32,
        acc: u64,
        f: u64,
        o: u64,
    ) -> u64 {
        use crate::dispatch::call_word;
        // SAFETY: caller contract, as in `call_frame`.
        let cx = unsafe { &mut *native_cx.cast::<Cx>() };
        let (f, set) = (f & !1, f & 1 != 0);
        let fi = object::function_info(f);
        if fi.vector.get() == UNDEFINED {
            return if set {
                // SAFETY: caller contract.
                unsafe { rt_access_setter(native_cx, fp, off, acc, f, o) }
            } else {
                // SAFETY: caller contract.
                unsafe { rt_access_getter(native_cx, fp, off, f, o) }
            };
        }
        // SAFETY: a function with a vector has bytecode.
        let reads = !set && unsafe { crate::accessor::may_read_field(fi) };
        if reads && let Some(v) = crate::accessor::direct_read_of(cx.rt(), fi, object::cell(f), o) {
            count_access(fp, off);
            return v;
        }
        // The usual function that runs in T0.
        if fi.slot.call_word() & !call_word::SLOPPY == u32::from(set) << 1 {
            // SAFETY: caller contract. The word says: as many parameters as arguments, and no class
            // constructor.
            if unsafe { !push_fitting(cx, fp, off, acc, f, fi, o, set) } {
                // SAFETY: caller contract; nothing changed.
                return unsafe { rt_access_push(native_cx, fp, off, acc) };
            }
            count_access(fp, off);
            cx.out_pc = fi.code;
            cx.tier.out_acc = layout::ACCESS_PUSHED;
            return 0;
        }
        let caller = FrameRef(fp).info();
        let pc = caller.code.wrapping_add(off as usize);
        // Entry 24 samples the callee of the last unit.
        let pushed = cx.budget > 1
            // SAFETY: caller contract: `f` is a function, `o` a live Value, `pc` the instruction at `off`.
            && unsafe { push_accessor(cx, fp, pc, caller, f, o, set.then_some(acc)) }.is_some();
        if !pushed {
            // SAFETY: caller contract; nothing changed.
            return unsafe { rt_access_push(native_cx, fp, off, acc) };
        }
        count_access(fp, off);
        if is_threaded(fi) {
            cx.out_pc = core::ptr::with_exposed_provenance(fi.slot.entry());
            return layout::ACCESS_ENTERED;
        }
        0
    }

    /// [`rt_access_frame`] for a setter `f` whose call pushes no frame of the VM loop: a host function, a
    /// bound function, a proxy, a function that has not run yet. The call of T0
    /// (`slow::property::set_cached`): the value of the store, or the step result 0 of a throw. GC point (JS
    /// runs).
    ///
    /// # Safety
    /// As [`rt_access_frame`]; `f` is a callable and `o` an object.
    #[inline(never)]
    unsafe fn rt_access_setter(
        cx: *mut NativeCx,
        fp: *mut u64,
        off: u32,
        acc: u64,
        f: u64,
        o: u64,
    ) -> u64 {
        // SAFETY: caller contract, as in `call_frame`.
        let cx = unsafe { &mut *cx.cast::<Cx>() };
        let pc = FrameRef(fp).info().code.wrapping_add(off as usize);
        let r = slow::property::set_cached(cx, fp, pc, f, o, acc);
        count_access(fp, off);
        if r == 0 {
            // The exception goes to its handler (GC point), as in `access_result`.
            cx.tier.out_acc = slow::unwind(cx, fp, pc);
            return 0;
        }
        // The JS of the setter can have let a debugger in.
        crate::debug::after_step(cx, fp, pc, r)
    }

    /// [`rt_access_frame`] for a getter `f` whose call pushes no frame of the VM loop: a host function, a
    /// bound function, a proxy, a function that has not run yet, any getter of a string, or undefined (no
    /// getter). The value, or the step result 0 of a throw. GC point (JS runs).
    ///
    /// # Safety
    /// As [`rt_access_frame`]; `f` is a callable or undefined.
    #[inline(never)]
    unsafe fn rt_access_getter(
        native_cx: *mut NativeCx,
        fp: *mut u64,
        off: u32,
        f: u64,
        o: u64,
    ) -> u64 {
        // SAFETY: caller contract, as in `call_frame`.
        let cx = unsafe { &mut *native_cx.cast::<Cx>() };
        if object::is_function(f) {
            let fi = object::function_info(f);
            // A getter of the engine that runs no JS: its leaf form (`leaf.rs`), as in T0.
            if fi.leaf_key == crate::leaf::GETTER {
                let base = fp.wrapping_add(FrameRef(fp).info().register_count as usize);
                if let Some(v) =
                    call::getter_form(cx, fi, base, o, object::function_context(f))
                {
                    count_access(fp, off);
                    return v;
                }
            } else if fi.leaf_key == crate::leaf::GETTER_GC {
                let base = fp.wrapping_add(FrameRef(fp).info().register_count as usize);
                // SAFETY: caller contract: `fp` is the live top frame and `off` lies in its code.
                if let Some(v) = unsafe { call::getter_leaf(cx, fp, || off, f, fi, base, o) } {
                    count_access(fp, off);
                    return v;
                }
            }
        }
        // SAFETY: caller contract.
        unsafe { rt_access_getter_slow(native_cx, fp, off, f, o) }
    }

    /// Fallback of [`rt_access_getter`] when the getter has no leaf form or declined: keeps the fast leaf
    /// path free of spills for `get_cached`, `unwind` and `debug::after_step`.
    ///
    /// # Safety
    /// As [`rt_access_getter`].
    #[cold]
    #[inline(never)]
    unsafe fn rt_access_getter_slow(
        cx: *mut NativeCx,
        fp: *mut u64,
        off: u32,
        f: u64,
        o: u64,
    ) -> u64 {
        // SAFETY: caller contract, as in `call_frame`.
        let cx = unsafe { &mut *cx.cast::<Cx>() };
        let pc = FrameRef(fp).info().code.wrapping_add(off as usize);
        let r = slow::property::get_cached(cx, fp, pc, f, o);
        count_access(fp, off);
        if r == 0 {
            // The exception goes to its handler (GC point), as in `access_result`.
            cx.tier.out_acc = slow::unwind(cx, fp, pc);
            return 0;
        }
        // The JS of the getter can have let a debugger in.
        crate::debug::after_step(cx, fp, pc, r)
    }
}

/// The body of `t1_call::read_getter`.
///
/// # Safety
/// As [`rt_access_frame_any`] for a getter `f`.
#[inline(always)]
pub(crate) unsafe fn read_getter(cx: &mut Cx, fp: *mut u64, off: u32, f: u64, o: u64) -> u64 {
    let fi = object::function_info(f);
    let v = if fi.vector.get() != UNDEFINED {
        crate::accessor::direct_read_of(cx.rt(), fi, object::cell(f), o)
    } else if fi.leaf_key == crate::leaf::GETTER {
        let base = fp.wrapping_add(FrameRef(fp).info().register_count as usize);
        call::getter_form(cx, fi, base, o, object::function_context(f))
    } else {
        None
    };
    let Some(v) = v else { return 0 };
    count_access(fp, off);
    v
}

/// `tier-stats`: one access that entry 32 did, at `off` of the frame `fp` ([`dsl::count_step`], as entry 24).
///
/// [`dsl::count_step`]: crate::interp::dsl::count_step
#[inline(always)]
fn count_access(fp: *mut u64, off: u32) {
    #[cfg(feature = "tier-stats")]
    {
        let code = FrameRef(fp).info().code.wrapping_add(off as usize);
        // SAFETY: the callers have an instruction start of the verified code of the live frame `fp`.
        crate::interp::dsl::count_step(unsafe { *code });
    }
    #[cfg(not(feature = "tier-stats"))]
    let _ = (fp, off);
}

/// The instructions of entry 32.
#[cfg(debug_assertions)]
fn is_accessor_site(o: Opcode) -> bool {
    use Opcode as O;
    matches!(
        o,
        O::GetNamedProperty | O::GetNamedPropertyStar | O::SetNamedProperty
    )
}

/// The body of [`rt_access_frame`] for the handler cell `c` of a getter case, or with `SET` of a setter case.
///
/// # Safety
/// As [`rt_access_frame`].
#[inline(always)]
unsafe fn access_frame<const SET: bool>(
    native_cx: *mut NativeCx,
    fp: *mut u64,
    off: u32,
    acc: u64,
    c: ep9_heap::CellPtr,
    o: u64,
) -> u64 {
    use crate::dispatch::call_word;
    #[cfg(debug_assertions)]
    assert!(insn_start(fp, off) && site_insn(fp, off, is_accessor_site).is_some());
    // SAFETY: caller contract: `cx` came from `&mut Cx`, whose borrow is not used while native code
    // runs.
    let cx = unsafe { &mut *native_cx.cast::<Cx>() };
    no_call_mark(cx);
    // SAFETY: caller contract.
    let rest = || unsafe { rt_access_push(native_cx, fp, off, acc) };
    let key = || {
        #[cfg(debug_assertions)]
        if let Some((insn, _)) = site_insn(fp, off, is_accessor_site) {
            return FrameRef(fp).info().constant(insn.operand(1) as u32);
        }
        UNDEFINED
    };
    // The text compares ShapeIds, and a symbol and a BigInt have the one of a string (0): the case of a site
    // with strings is not theirs.
    let object = object::is_object(o);
    if !object && !crate::kinds::is_string(o) {
        return rest();
    }
    let Some(f) = crate::ic::setter::accessor_of::<SET>(cx.rt(), c, o, key) else {
        return rest();
    };
    // A string has cases too, and a sloppy getter gets it wrapped: that is no frame of this entry.
    if !object || !object::is_function(f) {
        if SET {
            if object && f != UNDEFINED {
                // SAFETY: caller contract, and `f` is the setter of the case.
                return unsafe { rt_access_setter(native_cx, fp, off, acc, f, o) };
            }
            return rest();
        }
        // SAFETY: caller contract, and `f` is the getter of the case.
        return unsafe { rt_access_getter(native_cx, fp, off, f, o) };
    }
    let fi = object::function_info(f);
    let argc = u32::from(SET);
    // Form T code, no class constructor (`call_word::NEVER`), and as many parameters as arguments.
    let word = fi.slot.call_word() & !call_word::SLOPPY;
    let lean = fi.slot.form() == crate::dispatch::FORM_THREADED
        && word == call_word::NATIVE | argc << 1
        // SAFETY: the function has form T code, so it has bytecode.
        && (SET || !unsafe { crate::accessor::may_read_field(fi) });
    if !lean {
        if !SET && fi.vector.get() == UNDEFINED {
            // A host getter (or a JS getter with no vector yet) skips `rt_access_frame_any`.
            // SAFETY: caller contract, and `f` is a FUNCTION.
            return unsafe { rt_access_getter(native_cx, fp, off, f, o) };
        }
        // SAFETY: caller contract, and `f` is a FUNCTION, whose bit 0 is 0.
        return unsafe { rt_access_frame_any(native_cx, fp, off, acc, f | u64::from(SET), o) };
    }
    debug_assert!(is_threaded(fi));
    // SAFETY: caller contract, and the word of `fi` has as many parameters as arguments.
    if unsafe { !push_fitting(cx, fp, off, acc, f, fi, o, SET) } {
        return rest();
    }
    count_access(fp, off);
    cx.out_pc = core::ptr::with_exposed_provenance(fi.slot.entry());
    layout::ACCESS_ENTERED
}

/// The frame of the accessor `f`, a function `fi` of this realm with a vector and as many parameters as
/// arguments (0, or with `set` 1), as [`push_accessor`] makes it, and `Cx::out_fp`. False: nothing changed,
/// for a function of another realm, a stack with no room, a call that polls or samples.
///
/// # Safety
/// As [`rt_access_frame`]; `f` is a FUNCTION with the info `fi`, no class constructor, and `o` an object.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn push_fitting(
    cx: &mut Cx,
    fp: *mut u64,
    off: u32,
    acc: u64,
    f: u64,
    fi: &crate::unit::FunctionInfo,
    o: u64,
    set: bool,
) -> bool {
    debug_assert!(fi.is_bytecode() && fi.vector.get() != UNDEFINED);
    let argc = u32::from(set);
    if object::function_realm(f) != cx.realm || cx.budget <= 1 {
        return false;
    }
    let kept = if set { layout::ACCESS_SLOTS } else { 0 };
    let base = fp.wrapping_add(FrameRef(fp).info().register_count as usize + kept);
    let nfp = base.wrapping_add(argc as usize + 1 + HEADER);
    let top = nfp.wrapping_add(fi.register_count as usize);
    // Room for the last pass of `fill_frame_registers`, as in `call_frame`.
    if top.wrapping_add(FILL).addr() > cx.stack_limit.addr() {
        return false;
    }
    cx.budget -= 1;
    cx.out_fp = nfp;
    // SAFETY: `fp` is the live top frame, so the slots from its registers to `stack_limit` are free, and
    // the frame of `nfp` with `FILL` more slots lies in them (the size test). The return pc is null until
    // the text writes the marker: nothing walks the frame before (no GC point and no call lies between).
    unsafe {
        *fp.offset(slot::BYTECODE_OFFSET) = crate::frame::int32_bits(off as i32);
        if set {
            *base.sub(1) = acc;
            *nfp.offset(slot::PARAM0) = acc;
        }
        *nfp.offset(slot::RECEIVER) = o;
        let context = || object::function_context(f);
        call::write_call_header::<false>(nfp, fi, f, argc, fp, core::ptr::null(), context);
        fill_frame_registers(nfp, top);
    }
    true
}

/// Prefixed (`Wide`/`ExtraWide`) fallback of [`load_global_at`], kept at the end of the file so
/// line numbers above stay unchanged and the hot single-byte path stays free of `format!` spills.
#[cold]
#[inline(never)]
fn load_global_wide(
    cx: &mut Cx,
    fi: &crate::unit::FunctionInfo,
    pc: *const u8,
) -> Option<(u64, bool)> {
    // SAFETY: `fi.code` has `fi.code_len` bytes of verified bytecode (`enter` checked `pc`).
    let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    let off = pc.addr() - fi.code.addr();
    match ep9_bytecode::decode_at(code, off as u32) {
        Ok(i) if i.opcode == Opcode::LdaGlobal => Some((fi.constant(i.unsigned(0)), false)),
        Ok(i) if i.opcode == Opcode::LdaGlobalInsideTypeof => {
            Some((fi.constant(i.unsigned(0)), true))
        }
        _ => {
            let msg = format!("ep9 internal error: no global load at offset {off}");
            throw_error(cx, ErrorKind::Error, &msg);
            None
        }
    }
}

// ---- the macro of the entries, for `interp::dsl::expand_step_op` ----
pub(crate) use native_fns;
