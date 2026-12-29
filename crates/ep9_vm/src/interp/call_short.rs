//! The short call path of T0: the `Call*` opcodes of the threaded handlers, for the usual callee.
//!
//! ```text
//! CallProperty1 ... (handler, `short`)
//!   the callee is a FUNCTION of this realm, its call word fits (`dispatch::call_word`: one compare),
//!   an object as `this` (or strict), room on the VM stack, more than 1 budget unit
//!     ├─ all hold ──> the frame, one budget unit, the first instruction of the callee
//!     ├─ only fewer arguments than parameters ──tail jump──> `more`: the same steps, and undefined
//!     │                                                            in the missing arguments
//!     ├─ code of T1 (aarch64) ──tail jump──> `threaded`: the same steps, then the ENTER stub
//!     ├─ `apply` or `call` of a function (aarch64) ──tail jump──> `forward`: the frame of the
//!     │                                                           function they call
//!     ├─ no vector yet, undefined or null for a sloppy callee
//!     │  ──tail jump──> `rest`: the general path (`ops::call_fast`)
//!     └─ the others (a host function, a class constructor, another realm, a primitive receiver of a
//!        sloppy callee, a poll, a full VM stack) ──tail jump──> the cold handler of the opcode
//! ```
//!
//! A host function is the most frequent of the others, so its test is the first one after the compare.
//!
//! Nothing is written before the last test except `slot::RECEIVER` on the `short` path (`more` is
//! false, one-byte scale so `argc <= 255`, at most 2040 bytes past the caller's top — strictly
//! less than a 4 KiB OS page), where no GC root scan and no reader looks and `VmStack` drop still
//! scans across it without skipping an all-zero page. The `more` and `threaded` paths check
//! `budget <= 1` before touching `nfp` so missing-parameter padding can never strand a non-zero
//! word past untouched zero pages. So the other paths and the cold handler start from the state of
//! the instruction.
//!
//! The match loop, the prefixed forms and the steps of T1 code run the general path alone
//! (`ops::<Name>::fast`). It gives the same result: the short path is a part of it with fewer steps.

use super::dsl::{self, FSlot, Operand, R, RList, S1, kind};
use super::tag::Tag;
use super::{Cx, Flow, Handler, St, ops};
use crate::call;
use crate::dispatch::call_word;
use crate::external_ref::ExternalRef;
use crate::frame::{HEADER, HOLE, NULL, UNDEFINED, slot};
use crate::ic::known_cell;
use crate::kinds::OBJECT;
use crate::object::{self, fun, rd};
use crate::profile;
use crate::unit::FunctionInfo;
use ep9_bytecode::{Opcode, OperandScale};

/// What a short call path does next. The others than `Flow` carry the callee and the receiver, for
/// [`more`], [`threaded`], [`forward`] and [`rest`]. The callee is a FUNCTION of this realm, for
/// `Forward` of any realm.
pub(crate) enum Short {
    Flow(Flow),
    More(u64, u64),
    Threaded(u64, u64),
    Forward(u64, u64),
    Rest(u64, u64),
}

/// The operands of a `Call*` opcode at one-byte scale: the callee, then registers (the receiver if
/// `THIS`, `ARGC` arguments) or, if `LIST`, a register list and its length, whose first element is
/// the receiver if `THIS`. The feedback slot is the last byte.
pub(crate) trait Form {
    const OP: Opcode;
    const LIST: bool;
    const THIS: bool;
    const ARGC: u32;
    /// `EARLY` of the general path (`ops::call_fast`).
    const EARLY: bool;
    /// The cold handler of the opcode.
    const COLD: Handler;

    /// `dsl::record_call_next` of the opcode.
    ///
    /// # Safety
    /// As `dsl::record_call_next`.
    unsafe fn record(cx: &mut Cx, target: *const u8, fp: *mut u64, acc: u64) -> u64;
}

/// The byte of the first operand after the callee.
const AFTER: usize = 2;

const fn length<F: Form>() -> usize {
    F::OP.info().size(OperandScale::Single)
}

/// The register at byte `at` of the one-byte instruction at `pc`, read at this place of the handler:
/// a volatile read, so it holds no register before (x86-64: 9 of them are free of a save).
///
/// # Safety
/// `pc` is a one-byte instruction of verified code with a register operand at `at`; `fp` is the live
/// top frame.
#[inline(always)]
unsafe fn late_reg(pc: *const u8, fp: *mut u64, at: usize) -> u64 {
    // SAFETY: caller contract.
    unsafe {
        let b = pc.add(at).read_volatile();
        *fp.offset(R::of_operand(i32::from(b as i8)).0)
    }
}

/// The argument list of a `LIST` form (without the receiver) and its length.
///
/// # Safety
/// `pc` is the one-byte instruction of `F`, a `LIST` form, in verified code. If `F::THIS`, the list
/// is not empty.
#[inline(always)]
unsafe fn list<F: Form>(pc: *const u8) -> (RList, u32) {
    // SAFETY: caller contract.
    let (first, count) = unsafe {
        (
            kind::RegList::read::<S1>(pc.add(AFTER)),
            u32::from(*pc.add(AFTER + 1)),
        )
    };
    if F::THIS {
        (RList(first.0 + 1), count - 1)
    } else {
        (first, count)
    }
}

/// The argument count of the instruction at `pc`.
///
/// # Safety
/// As [`list`], and for the other forms.
#[inline(always)]
unsafe fn count<F: Form>(pc: *const u8) -> u32 {
    if F::LIST {
        // SAFETY: caller contract.
        unsafe { list::<F>(pc) }.1
    } else {
        F::ARGC
    }
}

/// Argument `i` of the instruction at `pc` of a form with registers.
///
/// # Safety
/// As [`late_reg`]; `i` is below the argument count.
#[inline(always)]
unsafe fn argument<F: Form>(pc: *const u8, fp: *mut u64, i: u32) -> u64 {
    debug_assert!(!F::LIST && i < F::ARGC);
    // SAFETY: caller contract.
    unsafe { late_reg(pc, fp, AFTER + F::THIS as usize + i as usize) }
}

/// The short path of the instruction at `st.pc`. `RECORDS`: the table records calls
/// (`profile::record_call_pushed`).
#[inline(always)]
pub(crate) fn short<F: Form, const RECORDS: bool>(st: &mut St<'_>) -> Short {
    const COLD: Short = Short::Flow(Flow::Cold);
    let k = Tag::new();
    let (pc, fp) = (st.pc, st.fp);
    st.acc = UNDEFINED; // Dead (`acc: Write`), as in the x86-64 `ops::call_fast`.
    // SAFETY: `pc` is the one-byte instruction of `F` in the live top frame `fp`.
    let (callee, this, argc) = unsafe {
        if F::LIST && F::THIS && *pc.add(AFTER + 1) == 0 {
            return COLD;
        }
        let callee = *fp.offset(kind::Reg::read::<S1>(pc.add(1)).0);
        let this = if !F::THIS {
            UNDEFINED
        } else if F::LIST {
            ops::list_at(fp, kind::RegList::read::<S1>(pc.add(AFTER)), 0)
        } else {
            *fp.offset(kind::Reg::read::<S1>(pc.add(AFTER)).0)
        };
        (callee, this, count::<F>(pc))
    };
    if !k.is_cell(callee) || k.kind(callee) != crate::kinds::FUNCTION.get() {
        return COLD;
    }
    if REALM_FIRST && other_realm(st, callee) {
        return COLD;
    }
    let word = ExternalRef::from_word(rd(known_cell(callee), fun::INFO));
    let fi = k.info(word);
    let w = fi.slot.call_word();
    debug_assert!(call_word_holds(fi));
    if w > call_word::limit(argc) {
        core::hint::cold_path();
        // Only the T0 of aarch64 and of `spike-native` pushes the frame of native code and of a
        // forwarded `apply` or `call` here.
        let pushes = cfg!(any(target_arch = "aarch64", feature = "spike-native"));
        // A host function or a class constructor. The realm is for the cold path or for `forward`.
        if w == call_word::NEVER {
            if !(pushes && fi.leaf_key == crate::leaf::FORWARD && object::is_function(this)) {
                return COLD;
            }
            return if cfg!(feature = "spike-native") {
                Short::Rest(callee, this)
            } else {
                Short::Forward(callee, this)
            };
        }
        if !REALM_FIRST && other_realm(st, callee) {
            return COLD;
        }
        if w < call_word::COUNTS {
            return Short::More(callee, this);
        }
        if cfg!(all(target_arch = "aarch64", not(feature = "spike-native")))
            && w & !call_word::NATIVE < call_word::COUNTS
            && crate::native::is_threaded(fi)
        {
            return Short::Threaded(callee, this);
        }
        return if w < call_word::NEVER || pushes {
            Short::Rest(callee, this)
        } else {
            COLD
        };
    }
    if !REALM_FIRST && other_realm(st, callee) {
        return COLD;
    }
    enter::<F, RECORDS, false, false>(st, k, (callee, word, w), this, argc, false)
}

/// Where [`short`] tests the realm of the callee. x86-64: before it reads the callee's info, because
/// the test after it costs one more register to save in the forms with a receiver. aarch64: after the
/// call word, so a host function goes cold without the test.
const REALM_FIRST: bool = cfg!(target_arch = "x86_64");

/// The function `callee` is of another realm: `slow::call` runs it in its realm (H22-Q3).
#[inline(always)]
fn other_realm(st: &St<'_>, callee: u64) -> bool {
    rd(known_cell(callee), fun::REALM) != st.cx.realm
}

/// Takes one budget unit for a call (`X-PF1`), returning `false` when the budget would hit zero
/// (caller bails out to the cold path to poll).
#[inline(always)]
fn take_budget(cx: &mut Cx) -> bool {
    if cfg!(target_arch = "x86_64") {
        if cx.budget <= 1 {
            return false;
        }
        // One memory operation (`dec`), as in `ops::call_fast`.
        // SAFETY: `cx.budget` is a live field of `&mut Cx`.
        cx.budget = unsafe { core::ptr::read_volatile(&raw const cx.budget) } - 1;
    } else {
        let budget = cx.budget;
        if budget <= 1 {
            return false;
        }
        cx.budget = budget - 1;
    }
    true
}

/// The frame of a call of `callee`, a FUNCTION of this realm, with `argc` arguments, and the jump to
/// its first instruction. `word` and `w` are its FunctionInfo word and its call word without `NATIVE`,
/// which fits, or, with `more`, has more parameters than that and fits else. `THREADED`: the callee
/// has form T code (`native::is_threaded`), so the call goes on at the ENTER stub (`call::start_pc`).
/// `BUDGET_FIRST`: test and decrement `st.cx.budget` before storing `slot::RECEIVER` (true for the
/// out-of-line `more` and `threaded` paths, where missing-parameter padding can skip OS pages; false
/// for `short`, where one-byte scale bounds `argc <= u8::MAX` so `RECEIVER` lies within 2048 bytes
/// of the caller's top and storing it first frees `this` on x86-64, plan rule 81).
#[inline(always)]
fn enter<F: Form, const RECORDS: bool, const THREADED: bool, const BUDGET_FIRST: bool>(
    st: &mut St<'_>,
    k: Tag,
    (callee, word, w): (u64, ExternalRef<FunctionInfo>, u32),
    this: u64,
    argc: u32,
    more: bool,
) -> Short {
    const COLD: Short = Short::Flow(Flow::Cold);
    // When `!BUDGET_FIRST` (`short`), `more` is false and `argc <= u8::MAX` (one-byte scale), so
    // `nfp.offset(slot::RECEIVER)` is at most `(u8::MAX + 1) * 8 = 2048` bytes past `base - 1`
    // (always non-zero) — strictly less than the 4 KiB minimum OS page size, so a budget bailout
    // after writing `RECEIVER` can never skip an untouched zero page.
    const _: () = assert!((u8::MAX as usize + 1) * size_of::<u64>() < 4096);
    const { assert!(BUDGET_FIRST || F::LIST || F::ARGC <= u8::MAX as u32) };
    debug_assert!(BUDGET_FIRST || (!more && argc <= u32::from(u8::MAX)));
    let f = known_cell(callee);
    let fi = k.info(word);
    debug_assert!(w == fi.slot.call_word() & !call_word::NATIVE && w < call_word::COUNTS);
    debug_assert_eq!(THREADED, crate::native::is_threaded(fi));
    debug_assert_eq!(more, argc < fi.parameter_count);
    // OrdinaryCallBindThis (`call::try_bind_this`), for a receiver that is a value.
    if F::THIS && w & call_word::SLOPPY != 0 && (!k.is_cell(this) || k.kind(this) < OBJECT.get()) {
        core::hint::cold_path();
        // The global object for undefined and null: the general path. A wrapper: the cold path.
        return if this == UNDEFINED || this == NULL || this == HOLE {
            Short::Rest(callee, this)
        } else {
            COLD
        };
    }
    let (pc, fp) = (st.pc, st.fp);
    // The argument slots of the frame.
    let slots = if more { fi.parameter_count } else { argc };
    // SAFETY: the callee's frame `[base, top)` lies right above the live top frame `fp` and, by the test
    // of the limit, below the VM stack cap. `nfp` is 8-byte aligned. The operands of verified code name
    // registers of `fp`, a list too.
    unsafe {
        let caller = ExternalRef::from_word(st.hdr(slot::FUNCTION_INFO));
        let base = fp.wrapping_add(k.info(caller).register_count as usize);
        // One register, not `base` and the count of the caller (x86-64: as in `call::call_frame_fp`).
        let nfp = dsl::one_register(base.wrapping_add(slots as usize + 1 + HEADER));
        let registers = fi.register_count;
        // A frame that does not fit (R3-2: `slow::call` throws).
        if nfp.wrapping_add(registers as usize).addr() > st.cx.stack_limit.addr() {
            return COLD;
        }
        if BUDGET_FIRST && !take_budget(st.cx) {
            return COLD;
        }
        *nfp.offset(slot::RECEIVER) = if F::THIS {
            this
        // The word is read again: x86-64 has no register left to keep it so far.
        } else if fi.slot.call_word_again() & call_word::SLOPPY == 0 {
            k.1
        } else {
            st.cx.global_this
        };
        if !BUDGET_FIRST && !take_budget(st.cx) {
            return COLD;
        }
        // In this order: x86-64 has one register free here, and LLVM makes the sum `next` first.
        *nfp.offset(slot::RETURN_PC) = k.native(st.next);
        *nfp.offset(slot::CALLER_FP) = k.native(fp);
        *nfp.offset(slot::CALLEE) = callee;
        *nfp.offset(slot::ARGC) = k.int32(argc);
        *nfp.offset(slot::FUNCTION_INFO) = word.to_word();
        *nfp.offset(slot::NEW_TARGET) = k.1;
        *nfp.offset(slot::CONTEXT) = rd(f, fun::CONTEXT);
        *nfp.offset(slot::BYTECODE_OFFSET) = k.int32(0);
        if F::LIST {
            // One pointer loop, as in `call::write_call_args`, and a pointer to the next argument.
            let mut from = fp.wrapping_offset(list::<F>(pc).0.0);
            let mut p = nfp.offset(slot::PARAM0);
            let end = p.wrapping_sub(argc as usize);
            while p > end {
                p.write_volatile(*from);
                p = p.wrapping_sub(1);
                from = from.wrapping_add(1);
            }
        } else {
            if F::ARGC >= 1 {
                *nfp.offset(slot::PARAM0) = argument::<F>(pc, fp, 0);
            }
            if F::ARGC >= 2 {
                *nfp.offset(slot::PARAM0 - 1) = argument::<F>(pc, fp, 1);
            }
        }
        if more {
            let lowest = nfp.offset(slot::PARAM0 + 1).wrapping_sub(slots as usize);
            call::fill_missing_args(lowest, nfp, argc);
        }
        call::fill_with(nfp, registers, k.1);
        st.fp = nfp;
    }
    #[cfg(test)]
    paths::count(|p| {
        *if THREADED {
            &mut p.threaded
        } else if more {
            &mut p.more
        } else {
            &mut p.short
        } += 1;
    });
    st.acc = k.1;
    let start = if THREADED {
        crate::interp::ENTER_NATIVE_STUB.as_ptr()
    } else {
        fi.code
    };
    Short::Flow(if RECORDS {
        // SAFETY: the slot is the last operand byte of the instruction at `pc`.
        let s = FSlot(u32::from(unsafe { *pc.add(length::<F>() - 1) }));
        ops::jump_to_callee(st, start, s)
    } else {
        Flow::Jump(start)
    })
}

/// The call word of `fi` says what its fields say (`dispatch::call_word`).
fn call_word_holds(fi: &FunctionInfo) -> bool {
    let w = fi.slot.call_word();
    if !fi.is_bytecode() || fi.is_class_constructor() || fi.parameter_count >= call_word::COUNT_END
    {
        return w & call_word::NEVER != 0;
    }
    let native = fi.slot.kind_byte() != crate::dispatch::DispatchKind::Interp as u8;
    let mut want = (fi.parameter_count << 1) | u32::from(!fi.is_strict());
    if native {
        want |= call_word::NATIVE;
    }
    if fi.feedback.get().is_null() {
        want |= call_word::COUNTS;
    }
    w == want
}

/// Defines the [`Form`] of each `Call*` opcode under the name of the opcode.
macro_rules! forms {
    ($($name:ident: $list:literal, $this:literal, $argc:literal, $early:literal;)*) => {$(
        pub(crate) struct $name;

        impl Form for $name {
            const OP: Opcode = Opcode::$name;
            const LIST: bool = $list;
            const THIS: bool = $this;
            const ARGC: u32 = $argc;
            const EARLY: bool = $early;
            const COLD: Handler = crate::interp::sibling::cold::$name;

            #[inline(always)]
            unsafe fn record(cx: &mut Cx, target: *const u8, fp: *mut u64, acc: u64) -> u64 {
                // SAFETY: caller contract.
                unsafe {
                    dsl::record_call_next::<{ dsl::slot_back(Opcode::$name) as usize }>(
                        cx, target, fp, acc,
                    )
                }
            }
        }

        // The opcode, the callee, the operands that `Form` names, the slot.
        const _: () = assert!(
            length::<$name>() == AFTER + if $list { 2 } else { $this as usize + $argc } + 1
        );
    )*};
}

forms! {
    CallAnyReceiver: true, true, 0, true;
    CallProperty: true, true, 0, true;
    CallProperty0: false, true, 0, false;
    CallProperty1: false, true, 1, true;
    CallProperty2: false, true, 2, true;
    CallUndefinedReceiver: true, false, 0, false;
    CallUndefinedReceiver0: false, false, 0, false;
    CallUndefinedReceiver1: false, false, 1, false;
    CallUndefinedReceiver2: false, false, 2, true;
}

/// The general path (`ops::call_fast`) of the instruction at `st.pc`.
#[inline(always)]
fn general<F: Form>(st: &mut St<'_>, callee: u64, this: u64) -> Flow {
    let pc = st.pc;
    // SAFETY: `pc` is the one-byte instruction of `F` in the live top frame. A form with a receiver in
    // its list has one here ([`short`]).
    unsafe {
        let s = FSlot(u32::from(*pc.add(length::<F>() - 1)));
        let argc = count::<F>(pc);
        match (F::LIST, F::EARLY) {
            (true, early) => {
                let (args, _) = list::<F>(pc);
                let arg = move |fp, i| ops::list_at(fp, args, i);
                if early {
                    ops::call_fast::<true, true>(st, s, callee, this, argc, arg)
                } else {
                    ops::call_fast::<true, false>(st, s, callee, this, argc, arg)
                }
            }
            (false, early) => {
                let arg = move |fp, i| argument::<F>(pc, fp, i);
                if early {
                    ops::call_fast::<false, true>(st, s, callee, this, argc, arg)
                } else {
                    ops::call_fast::<false, false>(st, s, callee, this, argc, arg)
                }
            }
        }
    }
}

/// Defines a second path of the `Call*` opcodes: a function per form with the ABI of the handlers and
/// the receiver as a 5th argument (in a register on every target, as in `dsl::record_next`). It is
/// not in the table; `cargo xtask disasm-check` follows the jump to it as part of the handler. Out of
/// line, so the handlers save no register for it.
macro_rules! path_fn {
    ($(#[$doc:meta])* $name:ident($st:ident, $callee:ident, $this:ident) $body:block) => {
        path_fn!{@each $(#[$doc])* $name($st, $callee, $this) $body
            "sysv64-unwind" => all(target_arch = "x86_64", panic = "unwind");
            "sysv64" => all(target_arch = "x86_64", not(panic = "unwind"));
            "Rust" => not(target_arch = "x86_64");
        }
    };
    (@each $(#[$doc:meta])* $name:ident($st:ident, $callee:ident, $this:ident) $body:block
     $($abi:literal => $cfg:meta;)*) => {
        path_fn!{@one ($([$abi, $cfg])*) [$(#[$doc])*] $name($st, $callee, $this) $body}
    };
    (@one ([$abi:literal, $cfg:meta] $($more:tt)*) [$($doc:tt)*]
     $name:ident($st:ident, $callee:ident, $this:ident) $body:block) => {
        $($doc)*
        ///
        /// # Safety
        /// The state of the threaded handler of `F` at one-byte scale, which is the only caller, with
        /// the values of its [`Short`].
        #[cfg($cfg)]
        #[inline(never)]
        pub(crate) unsafe extern $abi fn $name<F: Form, const RECORDS: bool>(
            cx: &mut Cx,
            pc: *const u8,
            fp: *mut u64,
            $callee: u64,
            $this: u64,
        ) -> u64 {
            #[cfg(debug_assertions)]
            dsl::debug_native_stack_check(cx);
            // SAFETY: caller contract: the next instruction follows this one in verified code.
            let mut state = unsafe { St::new(cx, pc, fp, UNDEFINED, pc.add(length::<F>())) };
            let step: Short = {
                let $st = &mut state;
                $body
            };
            let St { cx, pc, fp, acc, .. } = state;
            // SAFETY: the state of the handler, or of the first instruction of the callee.
            unsafe {
                match step {
                    Short::Flow(Flow::Jump(next)) => {
                        let h = cx.table[*next as usize];
                        h(cx, next, fp, acc)
                    }
                    Short::Flow(Flow::JumpRecordCall(next, _)) if RECORDS => {
                        F::record(cx, next, fp, acc)
                    }
                    Short::Flow(Flow::JumpRecordCall(next, _)) => {
                        let h = cx.table[*next as usize];
                        h(cx, next, fp, acc)
                    }
                    Short::Flow(_) => (F::COLD)(cx, pc, fp, acc),
                    Short::More(..) | Short::Threaded(..) | Short::Forward(..) => {
                        unreachable!("only `short` gives these")
                    }
                    Short::Rest(callee, this) => rest::<F, RECORDS>(cx, pc, fp, callee, this),
                }
            }
        }
        path_fn!{@one ($($more)*) [$($doc)*] $name($st, $callee, $this) $body}
    };
    (@one () $($rest:tt)*) => {};
}

/// The body of [`more`] and [`threaded`]: what [`short`] knew of the callee, read again.
#[inline(always)]
fn again<F: Form, const RECORDS: bool, const THREADED: bool>(
    st: &mut St<'_>,
    callee: u64,
    this: u64,
) -> Short {
    // SAFETY: `st.pc` is the one-byte instruction of `F` in verified code, as for `short`.
    let argc = unsafe { count::<F>(st.pc) };
    let k = Tag::new();
    let word = ExternalRef::from_word(rd(known_cell(callee), fun::INFO));
    let w = k.info(word).slot.call_word();
    let (w, more) = if THREADED {
        let w = w & !call_word::NATIVE;
        (w, w > call_word::limit(argc))
    } else {
        (w, true)
    };
    enter::<F, RECORDS, THREADED, true>(st, k, (callee, word, w), this, argc, more)
}

path_fn! {
    /// The short path of a call with fewer arguments than parameters.
    more(st, callee, this) {
        again::<F, RECORDS, false>(st, callee, this)
    }
}

path_fn! {
    /// The short path of a call of a function with form T code, with any number of arguments.
    threaded(st, callee, this) {
        again::<F, RECORDS, true>(st, callee, this)
    }
}

/// The body of [`forward`]: as the general path does it (`ops::call_fast`, M7-P4 LEVER-3), and the
/// cold path decides what it leaves out.
#[inline(always)]
fn forwarded<F: Form>(st: &mut St<'_>, callee: u64, this: u64) -> Flow {
    // A host function as the target, and a call that is recorded, are for the cold path.
    let target = ExternalRef::from_word(rd(known_cell(this), fun::INFO));
    if Tag::new().info(target).host.is_some() || profile::call_window_after_unit(st.cx.budget - 1) {
        return Flow::Cold;
    }
    let (pc, fp, next) = (st.pc, st.fp, st.next);
    // SAFETY: `fp` is the live top frame, `next` the pc after this call, and `arg` reads the registers
    // of the instruction in `fp` (a form with a receiver in its list has one here: [`short`]). The
    // operands of the list are read once, not for each argument.
    let (nfp, code) = unsafe {
        let (args, argc) = if F::LIST {
            list::<F>(pc)
        } else {
            (RList(0), F::ARGC)
        };
        let arg = move |fp, i| {
            if F::LIST {
                ops::list_at(fp, args, i)
            } else {
                argument::<F>(pc, fp, i)
            }
        };
        call::forward_frame(&*st.cx, fp, next, callee, this, argc, arg)
    };
    if nfp.is_null() {
        return Flow::Cold;
    }
    st.cx.budget -= 1;
    st.fp = nfp;
    st.acc = UNDEFINED;
    Flow::Jump(code)
}

path_fn! {
    /// A call of `apply` or `call` (`leaf::FORWARD`) whose receiver is a function.
    forward(st, callee, this) {
        #[cfg(test)]
        paths::count(|p| p.forward += 1);
        Short::Flow(forwarded::<F>(st, callee, this))
    }
}

path_fn! {
    /// The general path of a call.
    rest(st, callee, this) {
        #[cfg(test)]
        paths::count(|p| p.rest += 1);
        Short::Flow(general::<F>(st, callee, this))
    }
}

/// Tests: how many calls each path took to its end on this thread.
#[cfg(test)]
pub(crate) mod paths {
    use core::cell::Cell;

    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub(crate) struct Paths {
        /// A frame of [`super::short`].
        pub short: u32,
        /// A frame of [`super::more`].
        pub more: u32,
        /// A frame of [`super::threaded`].
        pub threaded: u32,
        /// A run of [`super::forward`], whatever it gave.
        pub forward: u32,
        /// A run of [`super::rest`], whatever it gave.
        pub rest: u32,
    }

    thread_local! {
        static PATHS: Cell<Paths> = const { Cell::new(Paths { short: 0, more: 0, threaded: 0, forward: 0, rest: 0 }) };
    }

    pub(super) fn count(f: impl FnOnce(&mut Paths)) {
        PATHS.with(|p| {
            let mut n = p.get();
            f(&mut n);
            p.set(n);
        });
    }

    /// The counts since the last call.
    pub(crate) fn take() -> Paths {
        PATHS.with(Cell::take)
    }
}
