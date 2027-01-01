//! The sites of T1 text (form T) that push a frame: a call (entries 26 `call_site` and 31 `placed_site`), an access
//! that ends in a getter or a setter (entry 32 `access_site`), a construct (entry 30 `construct_site`).
//!
//! ```text
//!  the site   T1 (an access: T0) = the place of the new frame, for the arguments it has
//!             the arguments, where the callee has them ; T3 = the callee ; acc, off, limit
//!             call the routine of its kind
//!       R:    the marker, the return pc of the new frame: the instruction at the return address (aarch64),
//!             or a part of the last instruction before the call (x86-64)
//!             the next instruction: acc = the result, and the data register is right again
//!
//!  the routine, near T1 text: a copy of a text of this file ([`site_text`], [`access_text`],
//!             [`construct_text`]), or a jump to the entry of the table
//!               the usual case --> the frame with no Rust ; jump to the code of the callee
//!                                    form T code --> its direct entry DE
//!                                    T0          --> [`leave_site`]: `cx.table[first byte]`
//!               any other one  --> the entry, with the operands of the site as they were
//!  entry 26   [`call_site`]: the same for a bound function with no bound argument ([`bound_site`]) too
//!  entry 31   [`placed_site`]: a host function, `f.call`, `f.apply`, other bound functions: the call, or the
//!             frame of the target, with the arguments in place
//!  entry 32   [`access_site`], entry 30 [`construct_site`]: `native::rt_access_frame`, `native::construct_frame`
//!  the rest   [`call_other`], [`access_other`]: entry 22 or 24 makes it
//!               a result                          --> return to the site
//!               a frame, a handler, the `Exit` stub --> DE or [`leave_site`]
//! ```
//!
//! **The way back is a return.** The site came with a call, and nothing between it and the callee returns. So the
//! return exit of T1 text, [`resume_site`] (the 0xFB stub: a callee in T0) and a result of Rust go back with a
//! `ret`, and the CPU knows the target.
//!
//! So a site has no slow block and no jump of its own. What holds at each target:
//!
//! | Target | fp | the FunctionInfo of fp | the accumulator | T0 | the data register |
//! |---|---|---|---|---|---|
//! | DE of a callee | its frame | T2 | undefined | - | not set |
//! | behind the call of a site | its frame | x15 (r9) | the result | - | aarch64: the marker loads it; x86-64: set |
//! | [`leave_site`] | the frame of the next state | - | the accumulator of the next state | its pc | - |
//!
//! **Registers.** The isolate, the frame pointer and the accumulator are where T1 text has them.
//! T0 to T3 are x9, x10, x11, x13 (r10, r8, r9, rsi), the offset is in w2 (edx, with the marker byte on top) and the
//! limit in w3 (ecx), the places of a table call. The return address is in x30 (on the stack). A routine changes no
//! callee-saved register but the data register.
//!
//! **Why assembly.** The return address of the call gives R, so a site need not make it, and the
//! receiver, the callee and the place of the frame come in registers of the text. A Rust function gets
//! neither.

use crate::call;
use crate::construct_ic::first;
use crate::error::FrameRef;
use crate::external_ref::ExternalRef;
use crate::frame::{HEADER, NATIVE_BIT, UNDEFINED, int32_bits, slot};
use crate::function_info::{fi_flags, push_word};
use crate::interp::{Cx, MARKER_LEN};
use crate::layout::{self, NativeCx};
use crate::leaf;
use crate::native::{self, CallFrame};
use crate::object::{self, fun};
use crate::unit::FunctionInfo;
use ep9_heap::layout::{PAGE_MASK, VO_BITS_OFFSET};
use ep9_value::encoding::{NOT_CELL_MASK, NUMBER_TAG};

/// Where a call goes on: the 2 words that the Rust functions of a site give back in registers.
///
/// | `code` | `word` | The rest of the state |
/// |---|---|---|
/// | [`Target::NEXT`] | the result of the call | none: the next instruction of the site |
/// | [`Target::HOST`] | 0 | none: a leaf form gave the call up, so [`host_placed`] makes it |
/// | [`Target::AGAIN`] | a FUNCTION | the call is one of this function, for [`call_site`]: `Cx::out_fp` is its place, with the arguments, the receiver, and `at` in the slot after that |
/// | an address: DE or [`leave_site`] | the FunctionInfo of the frame `Cx::out_fp`, for DE | `Cx::out_fp`, `Cx::out_pc` and `Cx::tier.out_acc` |
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Target {
    code: usize,
    word: u64,
}

// The slots that the assembly names by their byte offset, and the encoding that it needs.
const _: () = {
    assert!(slot::RECEIVER == -9 && slot::CALLER_FP == -8 && slot::RETURN_PC == -7);
    assert!(slot::CALLEE == -6 && slot::ARGC == -5 && slot::FUNCTION_INFO == -4);
    assert!(slot::NEW_TARGET == -3 && slot::CONTEXT == -2 && slot::BYTECODE_OFFSET == -1);
    assert!(slot::PARAM0 == -10 && HEADER == 8);
    assert!(fun::CONTEXT == fun::INFO + size_of::<ExternalRef<FunctionInfo>>());
    // The word of the cell goes into the frame as it is.
    assert!(ExternalRef::<FunctionInfo>::WORD_XOR == NATIVE_BIT);
    // A native word sets 1 bit that no address has; a cell has none of the 15 top bits and not bit 1.
    assert!(NATIVE_BIT.is_power_of_two() && NATIVE_BIT > 1 << 48);
    assert!(NOT_CELL_MASK == 0xfffe << 48 | 2 && NUMBER_TAG == 0xfffe << 48);
    // `v | 8 == undefined` is true for undefined and null only.
    assert!(UNDEFINED == 10 && crate::frame::NULL == 2 && crate::frame::HOLE | 8 != UNDEFINED);
    assert!(push_word::SLOPPY == 1 && push_word::T0 == 2 && push_word::limit(1) == 7);
    // `bound_site` loads the target and the bound `this` with 1 load pair.
    assert!(crate::bound::THIS_AT == crate::bound::TARGET_AT + 8);
    // The kinds of a value that JS sees: the objects are the last ones.
    assert!(crate::kinds::OBJECT.get() == 16);
};

/// The word of the FunctionInfo in a FUNCTION cell, for the assembly: its place, and what 1 xor takes away
/// from it to give the address.
const INFO_WORD: (usize, u64) = {
    assert!(size_of::<ExternalRef<FunctionInfo>>() == 8);
    (fun::INFO, ExternalRef::<FunctionInfo>::WORD_XOR)
};

/// The size of each call instruction with no prefix and no spread, and 0 for every other first byte.
static CALL_SIZE: [u8; 256] = {
    use ep9_bytecode::{Opcode, OperandScale};
    let mut t = [0; 256];
    let calls = [
        Opcode::CallAnyReceiver,
        Opcode::CallProperty,
        Opcode::CallProperty0,
        Opcode::CallProperty1,
        Opcode::CallProperty2,
        Opcode::CallUndefinedReceiver,
        Opcode::CallUndefinedReceiver0,
        Opcode::CallUndefinedReceiver1,
        Opcode::CallUndefinedReceiver2,
    ];
    let mut i = 0;
    while i < calls.len() {
        t[calls[i] as usize] = calls[i].info().size(OperandScale::Single) as u8;
        i += 1;
    }
    t
};

/// The first budget that a call does not go on with after its unit: it lies in the record window
/// (`profile::call_window_after_unit`).
const WINDOW: i64 = crate::interp::BUDGET - crate::profile::CALL_WINDOW;
const _: () = assert!(WINDOW > 1 && WINDOW < 1 << 16);

/// The distance from the return address of a site to the `resume` of the Rust functions: 1 marker length past
/// R, as entry 22 takes it.
const RESUME: i32 = MARKER_LEN as i32 - layout::SITE_MARK as i32;

/// The `Cx` word with the stack limit for the texts: 0 in an isolate with more than 1 realm ([`more_realms`]).
/// So the stack test of each text fails there, and only then (at 56) it compares the realm of the callee, and
/// tests with `Cx::stack_limit`, which is never 0. With 1 realm no text has an instruction for that. The 2 words
/// above this one are `tier::MESSAGE_WORD` and `tier::ROOTS_WORD`.
pub(crate) const LIMIT_WORD: usize = crate::tier::RT_INLINE_CAP - 9;
const CX_SITE_LIMIT: usize = word_at(LIMIT_WORD);

/// The words for the text of a construct ([`construct_text`], [`way_in`]): the first entry of
/// `Runtime::first_shapes`, and the native words of `Runtime::construct_stub` and of the return pc into the
/// construct stub.
const SHAPES_WORD: usize = LIMIT_WORD - 1;
const STUB_INFO_WORD: usize = LIMIT_WORD - 2;
const STUB_RETURN_WORD: usize = LIMIT_WORD - 3;
/// The address of [`getter_site`], for the text of a getter.
const GETTER_WORD: usize = LIMIT_WORD - 4;
const _: () = assert!(crate::tier::FarJumps::ENTRIES <= GETTER_WORD);

/// The byte offset in `Cx` of the word `i` of `CxWords::rt_inline`.
const fn word_at(i: usize) -> usize {
    layout::CX_RT_INLINE + 8 * i
}

/// Defines a function that writes the frame of a call from a site: `head` finds the FUNCTION of the call
/// (T3) and its receiver (the accumulator), and `units` is the count of budget units that T0 takes for
/// it. `ways` takes the calls that it does not make: a site of another kind (an accessor) gives its own.
///
/// ```text
///   head --> 7: a callee of another kind
///        --> 8: a FUNCTION that has a way of its own
///        --> 9: a callee that only entry 22 can call
///   body --> 8: the FUNCTION has no push word
///        --> 9: the stack, the budget, the record window, a primitive receiver
/// ```
///
/// Nothing but registers and the slots above the top frame changed at 7, 8 and 9. At 9 the place of the frame,
/// the accumulator and the operands are as they were too.
///
/// | Part | |
/// |---|---|
/// | `text` | the way to the text of [`site_text`]; empty for an entry |
/// | `compare` | the flags of the parameters against the limit of the site |
/// | `argc` | the argument count, in w1 (r9d) |
/// | `count` | its Value, in x7 (rcx), from the int32 tag in x8 (r14) |
/// | `clear` | the accumulator = undefined, after the store of the receiver |
/// | `sloppy` | the receiver of a sloppy callee, then the frame |
/// | `before`, `moved` | the same for a frame that goes up: `before` can still give the call up |
/// | `realms` | the stack test of a text with more than 1 realm ([`LIMIT_WORD`]): back to the tests, or 9 |
/// | `jump` | the jump to the address in x16 |
///
/// The registers of a callee with form T code are its own work (`ep9_baseline`, the enter seam); a frame for
/// T0 gets them here.
///
/// The return exit loads the caller fp and the return pc with 1 load pair, so on aarch64 1 store pair
/// writes them: a load pair that needs 2 stores waits until both have left the store buffer.
#[cfg(target_arch = "aarch64")]
macro_rules! push_site {
    (
        $(#[$m:meta])* $v:vis fn $name:ident() $(-> $r:ty)?, units = $units:literal, limit = $limit:expr,
        text = [$($text:literal,)*], head = [$($head:literal,)*],
        compare = [$($compare:literal,)*], count = [$($count:literal,)*],
        clear = [$($clear:literal,)*], sloppy = [$($sloppy:literal,)*],
        failed = [$($failed:literal,)*], realms = [$($realms:literal,)*],
        jump = [$($jump:literal,)*], ways = [$($ways:literal,)*], $($operands:tt)*
    ) => {
        $(#[$m])*
        #[unsafe(naked)]
        $v unsafe extern "C" fn $name() $(-> $r)? {
            core::arch::naked_asm!(
                ".cfi_startproc",
                $($text,)*
                $($head,)*
                // x12: the native word of its FunctionInfo, x11: the FunctionInfo, x14: its context.
                "ldp x12, x14, [x13, #{info}]",
                "eor x11, x12, #{external}",
                "ldr x8, [x28, #{limit}]",
                "ldr x6, [x28, #{budget}]",
                // w15: the bytes of its registers, w9: the upper half of the push word.
                "ldp w15, w9, [x11, #{push}]",
                "mov w7, #{window}",
                // x15: the end of the registers. x6: the budget after its units, x16: less 1. (The next call
                // waits for x6 only.)
                "add x15, x10, x15",
                "sub x6, x6, #{units}",
                "sub x16, x6, #1",
                // The parameters, the stack, and the budget from 1 to the record window: 1 branch.
                "21:",
                $($compare,)*
                "ccmp x15, x8, #2, ls",
                "ccmp x16, x7, #2, ls",
                "b.hi 5f",
                "tbnz w9, #0, 6f",
                "2:",
                "stur x0, [x10, #-72]",
                "3:",
                "str x6, [x28, #{budget}]",
                "mov x8, #{int32}",
                // The offset slot of the caller.
                "orr x5, x8, x2",
                "stur x5, [x26, #-8]",
                // The caller fp and R (1 pair, as the return exit loads them); the callee and the count; the info
                // and new.target; the context and the offset.
                "orr x5, x26, #{native}",
                "orr x6, x30, #{native}",
                "stp x5, x6, [x10, #-64]",
                $($count,)*
                "stp x13, x7, [x10, #-48]",
                $($clear,)*
                "stp x12, x0, [x10, #-32]",
                "stp x14, x8, [x10, #-16]",
                "mov x26, x10",
                #[cfg(feature = "tier-stats")]
                "stp x29, x30, [sp, #-48]!
                 stp x9, x11, [sp, #16]
                 stp x10, x15, [sp, #32]
                 ubfx w0, w9, #1, #1
                 bl {tally}
                 ldp x9, x11, [sp, #16]
                 ldp x10, x15, [sp, #32]
                 ldp x29, x30, [sp], #48
                 mov x0, #{undefined}",
                "ldr x16, [x11, #{entry}]",
                "tbnz w9, #1, 4f",
                "add x16, x16, #{direct}",
                $($jump,)*
                // A callee in T0: its registers, 4 for each pass, up to 4 past the end (`VmStack::SITE_ROOM`).
                "4:",
                "dup v0.2d, x0",
                "41:",
                "stp q0, q0, [x10], #32",
                "cmp x10, x15",
                "b.lo 41b",
                "mov x9, x16",
                "ldr x16, [x28, #{leave}]",
                $($jump,)*
                // The stack or the budget.
                "56:",
                $($realms,)*
                "b 9f",
                "5:",
                $($failed,)*
                "6:",
                $($sloppy,)*
                $($ways,)*
                ".cfi_endproc",
                info = const INFO_WORD.0,
                external = const INFO_WORD.1,
                push = const core::mem::offset_of!(FunctionInfo, push),
                entry = const layout::FI_SLOT_ENTRY,
                limit = const $limit,
                budget = const layout::CX_BUDGET,
                window = const WINDOW - 1 - $units,
                units = const $units,
                native = const NATIVE_BIT,
                int32 = const NUMBER_TAG,
                undefined = const UNDEFINED,
                direct = const layout::DIRECT_ENTRY,
                leave = const layout::CX_LEAVE_SITE,
                #[cfg(feature = "tier-stats")]
                tally = sym count_site,
                $($operands)*
            )
        }
    };
}

/// As the `push_site` of aarch64.
#[cfg(target_arch = "x86_64")]
macro_rules! push_site {
    (
        $(#[$m:meta])* $v:vis fn $name:ident() $(-> $r:ty)?, units = $units:literal, limit = $limit:expr,
        text = [$($text:literal,)*], head = [$($head:literal,)*],
        compare = [$($compare:literal,)*], count = [$($count:literal,)*],
        clear = [$($clear:literal,)*], sloppy = [$($sloppy:literal,)*],
        failed = [$($failed:literal,)*], realms = [$($realms:literal,)*],
        jump = [$($jump:literal,)*], ways = [$($ways:literal,)*], $($operands:tt)*
    ) => {
        $(#[$m])*
        #[unsafe(naked)]
        $v unsafe extern "sysv64" fn $name() $(-> $r)? {
            core::arch::naked_asm!(
                #[cfg(not(windows))]
                ".cfi_startproc",
                $($text,)*
                $($head,)*
                // rdi: the native word of its FunctionInfo, r9: the FunctionInfo.
                "mov rdi, qword ptr [rsi + {info}]",
                "mov r9, rdi",
                "btr r9, {external}",
                // r10d: the upper half of the push word, r11: the bytes of its registers.
                "mov r10d, dword ptr [r9 + {push} + 4]",
                "mov r11d, dword ptr [r9 + {push}]",
                $($compare,)*
                "ja 5f",
                // r11: the end of the registers, below the limit.
                "add r11, r8",
                "cmp r11, qword ptr [r15 + {limit}]",
                "ja 56f",
                "57:",
                // r14: the budget after its units, r11: less 1: up to the record window. (The next call waits
                // for r14 only.)
                "mov r14, qword ptr [r15 + {budget}]",
                "sub r14, {units}",
                "lea r11, [r14 - 1]",
                "cmp r11, {window}",
                "ja 9f",
                "test r10b, 1",
                "jne 6f",
                "2:",
                "mov qword ptr [r8 - 72], rax",
                "3:",
                "mov qword ptr [r15 + {budget}], r14",
                "movabs r14, {int32}",
                // The offset slot of the caller, with no mark byte of the site.
                "and edx, 0xffffff",
                "or rdx, r14",
                "mov qword ptr [r13 - 8], rdx",
                // The caller fp, R, the callee, the count, the info, new.target, the context, the offset.
                $($count,)*
                "mov qword ptr [r8 - 40], rcx",
                "movabs rcx, {native}",
                "lea rdx, [r13 + rcx + {mark}]",
                "add rcx, qword ptr [rsp]",
                "mov qword ptr [r8 - 64], rdx",
                "mov qword ptr [r8 - 56], rcx",
                "mov qword ptr [r8 - 48], rsi",
                "mov qword ptr [r8 - 32], rdi",
                $($clear,)*
                "mov qword ptr [r8 - 24], rax",
                "mov rcx, qword ptr [rsi + {context}]",
                "mov qword ptr [r8 - 16], rcx",
                "mov qword ptr [r8 - 8], r14",
                "mov r13, r8",
                #[cfg(feature = "tier-stats")]
                "lea r11, [rip + {counts}]
                 mov edi, {count_direct}
                 mov ecx, {count_t0}
                 test r10b, 2
                 cmovne edi, ecx
                 lock add qword ptr [r11 + rdi], 1",
                "mov r11, qword ptr [r9 + {entry}]",
                "test r10b, 2",
                "jne 4f",
                "add r11, {direct}",
                $($jump,)*
                // A callee in T0: its registers, 4 for each pass, up to 4 past the end (`VmStack::SITE_ROOM`).
                "4:",
                "mov r10, r11",
                "mov r11d, dword ptr [r9 + {push}]",
                "add r11, r8",
                "movq xmm0, rax",
                "punpcklqdq xmm0, xmm0",
                "41:",
                "movups xmmword ptr [r8], xmm0",
                "movups xmmword ptr [r8 + 16], xmm0",
                "add r8, 32",
                "cmp r8, r11",
                "jb 41b",
                "mov r11, qword ptr [r15 + {leave}]",
                $($jump,)*
                // The stack.
                "56:",
                $($realms,)*
                "jmp 9f",
                "5:",
                $($failed,)*
                "6:",
                $($sloppy,)*
                $($ways,)*
                #[cfg(not(windows))]
                ".cfi_endproc",
                info = const INFO_WORD.0,
                external = const INFO_WORD.1.trailing_zeros(),
                context = const fun::CONTEXT,
                push = const core::mem::offset_of!(FunctionInfo, push),
                entry = const layout::FI_SLOT_ENTRY,
                limit = const $limit,
                budget = const layout::CX_BUDGET,
                window = const WINDOW - 1 - $units,
                units = const $units,
                // The bit of a native word, less the distance from R to the return address.
                native = const NATIVE_BIT - layout::SITE_MARK as u64,
                mark = const layout::SITE_MARK,
                int32 = const NUMBER_TAG as i64,
                undefined = const UNDEFINED,
                direct = const layout::DIRECT_ENTRY,
                leave = const layout::CX_LEAVE_SITE,
                #[cfg(feature = "tier-stats")]
                counts = sym native::CALL_FRAMES,
                #[cfg(feature = "tier-stats")]
                count_direct = const (CallFrame::Direct as usize * size_of::<core::sync::atomic::AtomicU64>()),
                #[cfg(feature = "tier-stats")]
                count_t0 = const (CallFrame::T0 as usize * size_of::<core::sync::atomic::AtomicU64>()),
                $($operands)*
            )
        }
    };
}

/// [`push_site`] for a call, whose failed test can be missing arguments: the frame goes up by them.
#[cfg(target_arch = "aarch64")]
macro_rules! push_call {
    (
        $(#[$m:meta])* $v:vis fn $name:ident() $(-> $r:ty)?, units = $units:literal, limit = $limit:expr,
        text = $text:tt, head = $head:tt, compare = [$($compare:literal,)*], argc = [$($argc:literal,)*],
        count = $count:tt, clear = $clear:tt, sloppy = $sloppy:tt, before = [$($before:literal,)*],
        moved = [$($moved:literal,)*], $($rest:tt)*
    ) => {
        push_site! {
            $(#[$m])* $v fn $name() $(-> $r)?, units = $units, limit = $limit,
            text = $text, head = $head, compare = [$($compare,)*], count = $count,
            clear = $clear, sloppy = $sloppy,
            failed = [
                // A host function first: it always comes here.
                "cmn w9, #1",
                "b.eq 8f",
                $($compare,)*
                "b.ls 56b",
                "lsr w5, w9, #2",
                $($argc,)*
                "sub w5, w5, w1",
                // The usual count comes from a branch: else the frame, and with it each access of the callee,
                // waits for the words of the callee.
                "cmp w5, #1",
                "b.ne 54f",
                "mov w5, #1",
                "54:",
                "add x15, x15, x5, lsl #3",
                "cmp x15, x8",
                "ccmp x16, x7, #2, ls",
                "b.hi 9f",
                $($before,)*
                "sub x4, x10, #72",
                "add x10, x10, x5, lsl #3",
                "sub x7, x10, #72",
                "cbz w1, 52f",
                "51:",
                "ldr x16, [x4, #-8]!",
                "str x16, [x7, #-8]!",
                "subs w1, w1, #1",
                "b.ne 51b",
                "52:",
                "mov x16, #{undefined}",
                "53:",
                "str x16, [x7, #-8]!",
                "subs w5, w5, #1",
                "b.ne 53b",
                $($moved,)*
            ],
            $($rest)*
            global = const core::mem::offset_of!(Cx, global_this),
        }
    };
}

/// [`push_site`] for a call, whose failed test can be missing arguments: the frame goes up by them.
#[cfg(target_arch = "x86_64")]
macro_rules! push_call {
    (
        $(#[$m:meta])* $v:vis fn $name:ident() $(-> $r:ty)?, units = $units:literal, limit = $limit:expr,
        text = $text:tt, head = $head:tt, compare = $compare:tt, argc = [$($argc:literal,)*],
        count = $count:tt, clear = $clear:tt, sloppy = $sloppy:tt, before = [$($before:literal,)*],
        moved = [$($moved:literal,)*], $($rest:tt)*
    ) => {
        push_site! {
            $(#[$m])* $v fn $name() $(-> $r)?, units = $units, limit = $limit,
            text = $text, head = $head, compare = $compare, count = $count,
            clear = $clear, sloppy = $sloppy,
            failed = [
                "cmp r10d, -1",
                "je 8f",
                "mov edi, r10d",
                "shr edi, 2",
                $($argc,)*
                "sub edi, r9d",
                // The usual count comes from a branch: else the frame, and with it each access of the callee,
                // waits for the words of the callee.
                "cmp edi, 1",
                "jne 54f",
                "mov edi, 1",
                "54:",
                // rdi: the new place.
                "lea rdi, [r8 + 8*rdi]",
                "add r11, rdi",
                "cmp r11, qword ptr [r15 + {limit}]",
                "ja 9f",
                "mov r14, qword ptr [r15 + {budget}]",
                "sub r14, {units}",
                "lea r11, [r14 - 1]",
                "cmp r11, {window}",
                "ja 9f",
                $($before,)*
                "lea r11, [rdi - 72]",
                "sub r8, 72",
                "test r9d, r9d",
                "je 52f",
                "51:",
                "sub r8, 8",
                "sub r11, 8",
                "movq xmm0, qword ptr [r8]",
                "movq qword ptr [r11], xmm0",
                "sub r9d, 1",
                "jne 51b",
                "52:",
                // The slots from there down to the last argument, which is at r8.
                "sub r11, 8",
                "mov qword ptr [r11], {undefined}",
                "cmp r11, r8",
                "jne 52b",
                "mov r8, rdi",
                "mov rdi, qword ptr [rsi + {info}]",
                "mov r9, rdi",
                "btr r9, {external}",
                $($moved,)*
            ],
            $($rest)*
            global = const core::mem::offset_of!(Cx, global_this),
        }
    };
}

/// [`push_call`] for a site with a receiver in the accumulator. A sloppy callee keeps an object, and undefined
/// and null are the global object; a primitive receiver is for entry 22.
#[cfg(target_arch = "aarch64")]
macro_rules! receiver_site {
    ($(#[$m:meta])* $v:vis fn $name:ident() $(-> $r:ty)?, units = $units:literal, limit = $limit:expr,
     text = $text:tt, head = $head:tt, compare = $compare:tt, argc = $argc:tt, count = $count:tt,
     $($rest:tt)*) => {
        push_call! {
            $(#[$m])* $v fn $name() $(-> $r)?, units = $units, limit = $limit,
            text = $text, head = $head, compare = $compare, argc = $argc, count = $count,
            clear = ["mov x0, #{undefined}",],
            sloppy = [
                "tst x0, #{not_cell}",
                "b.ne 61f",
                "ldrb w16, [x0, #{kind}]",
                "cmp w16, #{object}",
                "b.hs 2b",
                "b 9f",
                "61:",
                "orr x16, x0, #8",
                "cmp x16, #{undefined}",
                "b.ne 9f",
                "ldr x0, [x28, #{global}]",
                "b 2b",
            ],
            before = [
                "tbz w9, #0, 50f",
                "tst x0, #{not_cell}",
                "b.ne 61f",
                "ldrb w16, [x0, #{kind}]",
                "cmp w16, #{object}",
                "b.hs 50f",
                "b 9f",
                "61:",
                "orr x16, x0, #8",
                "cmp x16, #{undefined}",
                "b.ne 9f",
                "ldr x0, [x28, #{global}]",
                "50:",
            ],
            moved = ["b 2b",],
            $($rest)*
            not_cell = const NOT_CELL_MASK | 1,
            kind = const layout::KIND_BYTE,
            object = const layout::KIND_OBJECT,
        }
    };
}

/// As the `receiver_site` of aarch64.
#[cfg(target_arch = "x86_64")]
macro_rules! receiver_site {
    ($(#[$m:meta])* $v:vis fn $name:ident() $(-> $r:ty)?, units = $units:literal, limit = $limit:expr,
     text = $text:tt, head = $head:tt, compare = $compare:tt, argc = $argc:tt, count = $count:tt,
     $($rest:tt)*) => {
        push_call! {
            $(#[$m])* $v fn $name() $(-> $r)?, units = $units, limit = $limit,
            text = $text, head = $head, compare = $compare, argc = $argc, count = $count,
            clear = ["mov eax, {undefined}",],
            sloppy = [
                "movabs r11, {not_cell}",
                "test rax, r11",
                "jne 61f",
                "cmp byte ptr [rax + {kind}], {object}",
                "jae 2b",
                "jmp 9f",
                "61:",
                "mov r11, rax",
                "or r11, 8",
                "cmp r11, {undefined}",
                "jne 9f",
                "mov rax, qword ptr [r15 + {global}]",
                "jmp 2b",
            ],
            before = [
                "test r10b, 1",
                "je 50f",
                "movabs r11, {not_cell}",
                "test rax, r11",
                "jne 61f",
                "cmp byte ptr [rax + {kind}], {object}",
                "jae 50f",
                "jmp 9f",
                "61:",
                "mov r11, rax",
                "or r11, 8",
                "cmp r11, {undefined}",
                "jne 9f",
                "mov rax, qword ptr [r15 + {global}]",
                "50:",
            ],
            moved = ["jmp 2b",],
            $($rest)*
            not_cell = const NOT_CELL_MASK as i64,
            kind = const layout::KIND_BYTE,
            object = const layout::KIND_OBJECT,
        }
    };
}

/// [`push_call`] for a site with no receiver: the accumulator is undefined from the head on, and the receiver
/// of a sloppy callee is the global object.
macro_rules! no_receiver_site {
    ($(#[$m:meta])* $v:vis fn $name:ident() $(-> $r:ty)?, units = $units:literal, limit = $limit:expr,
     text = $text:tt, head = $head:tt, compare = $compare:tt, argc = $argc:tt, count = $count:tt,
     $($rest:tt)*) => {
        #[cfg(target_arch = "aarch64")]
        push_call! {
            $(#[$m])* $v fn $name() $(-> $r)?, units = $units, limit = $limit,
            text = $text, head = $head, compare = $compare, argc = $argc, count = $count,
            clear = [],
            sloppy = [
                "ldr x16, [x28, #{global}]",
                "stur x16, [x10, #-72]",
                "b 3b",
            ],
            before = [],
            moved = ["tbz w9, #0, 2b",],
            $($rest)*
        }
        #[cfg(target_arch = "x86_64")]
        push_call! {
            $(#[$m])* $v fn $name() $(-> $r)?, units = $units, limit = $limit,
            text = $text, head = $head, compare = $compare, argc = $argc, count = $count,
            clear = [],
            sloppy = [
                "mov r11, qword ptr [r15 + {global}]",
                "mov qword ptr [r8 - 72], r11",
                "jmp 3b",
            ],
            before = [],
            moved = ["test r10b, 1", "je 2b",],
            $($rest)*
        }
    };
}

#[cfg(target_arch = "aarch64")]
receiver_site! {
    /// Entry 26 (module docs). It is no function that Rust can call: only T1 text and the texts of
    /// [`site_text`] go to it.
    ///
    /// It writes the frame of `call::push_frame`, with the return pc R and the arguments, takes the
    /// budget unit and writes the offset slot of the caller, or it leaves all of that to [`call_placed`]
    /// or [`call_other`], before the first write but those above the top frame.
    ///
    /// # Safety
    /// The call of a site in form T text (module docs): `Cx` and the frame pointer are those of the
    /// live top frame, T3 is the callee register, the accumulator the receiver (undefined for a call with
    /// none), T1 = fp + 8 * (registers + argc + 1 + HEADER), and the arguments are below it. R lies
    /// [`layout::SITE_MARK`] bytes before the return address.
    pub(crate) fn call_site(), units = 1, limit = layout::CX_STACK_LIMIT, text = [],
    head = [
        // x13 is a FUNCTION cell. (w9 at 7: the kind of another cell.)
        "tst x13, #{not_cell}",
        "b.ne 8f",
        "ldrb w9, [x13, #{kind}]",
        "cmp w9, #{function}",
        "b.ne 7f",
    ],
    compare = ["cmp w9, w3",], argc = ["lsr w1, w3, #2",], count = ["lsr w7, w3, #2", "orr x7, x7, x8",],
    realms = [], jump = ["b {into}",],
    ways = [
        "7:",
        "b {bound}",
        "8:",
        "b {placed}",
        "9:",
        "b {other}",
    ],
    function = const layout::KIND_FUNCTION,
    into = sym into_text,
    bound = sym bound_site,
    placed = sym placed_site,
    other = sym other_site,
}

#[cfg(target_arch = "aarch64")]
receiver_site! {
    /// The call of a bound function with no bound argument, whose target is a FUNCTION with a push word: the
    /// frame of the target, with the bound `this`. It takes 2 budget units, as `slow::call` does: 1 for the
    /// call and 1 for the bound function. Every other bound function of a FUNCTION goes to [`placed_site`]
    /// with T3 as it was, and every other callee (a proxy, a chain of bound functions, no function) to
    /// [`other_site`] at once: only entry 22 calls it.
    ///
    /// # Safety
    /// As [`call_site`], for a T3 that is a cell; on aarch64 w9 is its kind. The target, if it is a FUNCTION,
    /// is one of the current realm.
    fn bound_site(), units = 2, limit = layout::CX_STACK_LIMIT, text = [],
    head = [
        // x17: the bound function.
        "cmp w9, #{bound_kind}",
        "b.ne 9f",
        "mov x17, x13",
        "ldp x13, x0, [x17, #{target}]",
        "ldrb w9, [x13, #{kind}]",
        "cmp w9, #{function}",
        "b.ne 9f",
        "ldr x9, [x17, #{args}]",
        "cmp x9, #{undefined}",
        "b.ne 8f",
    ],
    compare = ["cmp w9, w3",], argc = ["lsr w1, w3, #2",], count = ["lsr w7, w3, #2", "orr x7, x7, x8",],
    realms = [], jump = ["b {into}",],
    ways = [
        "8:",
        "mov x13, x17",
        "b {placed}",
        "9:",
        "b {other}",
    ],
    function = const layout::KIND_FUNCTION,
    bound_kind = const crate::kinds::BOUND_FUNCTION.get(),
    target = const crate::bound::TARGET_AT,
    args = const crate::bound::ARGS_AT,
    into = sym into_text,
    placed = sym placed_site,
    other = sym other_site,
}

#[cfg(target_arch = "x86_64")]
receiver_site! {
    /// Entry 26 (module docs). It is no function that Rust can call: only T1 text and the texts of
    /// [`site_text`] go to it.
    ///
    /// It writes the frame of `call::push_frame`, with the return pc R and the arguments, takes the
    /// budget unit and writes the offset slot of the caller, or it leaves all of that to [`call_placed`]
    /// or [`call_other`], before the first write but those above the top frame.
    ///
    /// # Safety
    /// The call of a site in form T text (module docs): `Cx` and the frame pointer are those of the
    /// live top frame, T3 is the callee register, the accumulator the receiver (undefined for a call with
    /// none), T1 = fp + 8 * (registers + argc + 1 + HEADER), and the arguments are below it. R lies
    /// [`layout::SITE_MARK`] bytes before the return address.
    pub(crate) fn call_site(), units = 1, limit = layout::CX_STACK_LIMIT, text = [],
    head = [
        "movabs r10, {not_cell}",
        "test rsi, r10",
        "jne 8f",
        "cmp byte ptr [rsi + {kind}], {function}",
        "jne 7f",
    ],
    compare = ["cmp r10d, ecx",], argc = ["mov r9d, ecx", "shr r9d, 2",], count = ["shr ecx, 2", "or rcx, r14",],
    realms = [], jump = ["add rsp, 8", "jmp r11",],
    ways = [
        "7:",
        "jmp {bound}",
        "8:",
        "jmp {placed}",
        "9:",
        "jmp {other}",
    ],
    function = const layout::KIND_FUNCTION,
    bound = sym bound_site,
    placed = sym placed_site,
    other = sym other_site,
}

#[cfg(target_arch = "x86_64")]
receiver_site! {
    /// The call of a bound function with no bound argument, whose target is a FUNCTION with a push word: the
    /// frame of the target, with the bound `this`. It takes 2 budget units, as `slow::call` does: 1 for the
    /// call and 1 for the bound function. Every other bound function of a FUNCTION goes to [`placed_site`]
    /// with T3 as it was, and every other callee (a proxy, a chain of bound functions, no function) to
    /// [`other_site`] at once: only entry 22 calls it.
    ///
    /// # Safety
    /// As [`call_site`], for a T3 that is a cell; on aarch64 w9 is its kind. The target, if it is a FUNCTION,
    /// is one of the current realm.
    fn bound_site(), units = 2, limit = layout::CX_STACK_LIMIT, text = [],
    head = [
        // r14: the bound function.
        "cmp byte ptr [rsi + {kind}], {bound_kind}",
        "jne 9f",
        "mov r14, rsi",
        "mov rsi, qword ptr [r14 + {target}]",
        "mov rax, qword ptr [r14 + {this}]",
        "cmp byte ptr [rsi + {kind}], {function}",
        "jne 9f",
        "cmp qword ptr [r14 + {args}], {undefined}",
        "jne 8f",
    ],
    compare = ["cmp r10d, ecx",], argc = ["mov r9d, ecx", "shr r9d, 2",], count = ["shr ecx, 2", "or rcx, r14",],
    realms = [], jump = ["add rsp, 8", "jmp r11",],
    ways = [
        "8:",
        "mov rsi, r14",
        "jmp {placed}",
        "9:",
        "jmp {other}",
    ],
    function = const layout::KIND_FUNCTION,
    bound_kind = const crate::kinds::BOUND_FUNCTION.get(),
    target = const crate::bound::TARGET_AT,
    this = const crate::bound::THIS_AT,
    args = const crate::bound::ARGS_AT,
    placed = sym placed_site,
    other = sym other_site,
}

/// The start and the end of a text.
#[repr(C)]
struct Text {
    start: usize,
    end: usize,
}

/// The texts of the calls with a fixed argument count, and with the limit in its register: [`push_site`] with
/// no address and no distance to other text, so a copy of it runs anywhere ([`site_text`]). Each function here
/// gives the place of its text.
///
/// A call that the text does not make goes to entry 26 with the operands of the site, and one of a FUNCTION with
/// no push word to entry 31.
#[cfg(target_arch = "aarch64")]
macro_rules! site_texts {
    ($([$plain:ident, $receiver:ident, $argc:literal])* any = [$any_plain:ident, $any_receiver:ident]) => {
        $(
            site_texts!(@ no_receiver_site $plain, ["mov x0, #{undefined}",],
                ["cmp w9, #{site}",], ["mov w1, #{argc}",], ["add x7, x8, #{argc}",], ["mov w3, #{site}",],
                [site = const push_word::limit($argc), argc = const $argc,
                 not_cell = const NOT_CELL_MASK | 1, kind = const layout::KIND_BYTE,]);
            site_texts!(@ receiver_site $receiver, [],
                ["cmp w9, #{site}",], ["mov w1, #{argc}",], ["add x7, x8, #{argc}",], ["mov w3, #{site}",],
                [site = const push_word::limit($argc), argc = const $argc,]);
        )*
        site_texts!(@ no_receiver_site $any_plain, ["mov x0, #{undefined}",],
            ["cmp w9, w3",], ["lsr w1, w3, #2",], ["lsr w7, w3, #2", "orr x7, x7, x8",], [],
            [not_cell = const NOT_CELL_MASK | 1, kind = const layout::KIND_BYTE,]);
        site_texts!(@ receiver_site $any_receiver, [],
            ["cmp w9, w3",], ["lsr w1, w3, #2",], ["lsr w7, w3, #2", "orr x7, x7, x8",], [], []);
    };
    (@ $kind:ident $name:ident, [$($first:literal,)*], $compare:tt, $argc:tt, $count:tt,
     [$($limit:literal,)*], [$($operands:tt)*]) => {
        $kind! {
            /// The place of one text of [`site_text`].
            ///
            /// # Safety
            /// None for the call, which gives the place of the text; the text has the contract of
            /// [`call_site`].
            fn $name() -> Text, units = 1, limit = CX_SITE_LIMIT,
            text = ["adr x0, 90f", "adr x1, 99f", "ret", "90:",],
            head = [
                $($first,)*
                "tst x13, #{not_cell}",
                "b.ne 9f",
                "ldrb w9, [x13, #{kind}]",
                "cmp w9, #{function}",
                "b.ne 9f",
            ],
            compare = $compare, argc = $argc, count = $count,
            realms = [
                "cbnz x8, 9f",
                "ldr x8, [x13, #{realm}]",
                "ldr x5, [x28, #{current}]",
                "cmp x8, x5",
                "b.ne 9f",
                "ldr x8, [x28, #{stack}]",
                "b 21b",
            ],
            jump = ["br x16",],
            ways = [
                "8:",
                $($limit,)*
                "ldr x16, [x28, #{placed}]",
                "br x16",
                "9:",
                $($limit,)*
                "ldr x16, [x28, #{usual}]",
                "br x16",
                "99:",
            ],
            function = const layout::KIND_FUNCTION,
            usual = const layout::CX_RT_INLINE + layout::RT_CALL_SITE,
            placed = const layout::CX_RT_INLINE + layout::RT_PLACED_SITE,
            realm = const fun::REALM,
            current = const layout::CX_REALM,
            stack = const layout::CX_STACK_LIMIT,
            $($operands)*
        }
    };
}

/// As the `site_texts` of aarch64.
#[cfg(target_arch = "x86_64")]
macro_rules! site_texts {
    ($([$plain:ident, $receiver:ident, $argc:literal])* any = [$any_plain:ident, $any_receiver:ident]) => {
        $(
            site_texts!(@ no_receiver_site $plain, ["mov eax, {undefined}",],
                ["cmp r10d, {site}",], ["mov r9d, {argc}",], ["lea rcx, [r14 + {argc}]",], ["mov ecx, {site}",],
                [site = const push_word::limit($argc), argc = const $argc,
                 not_cell = const NOT_CELL_MASK as i64, kind = const layout::KIND_BYTE,]);
            site_texts!(@ receiver_site $receiver, [],
                ["cmp r10d, {site}",], ["mov r9d, {argc}",], ["lea rcx, [r14 + {argc}]",], ["mov ecx, {site}",],
                [site = const push_word::limit($argc), argc = const $argc,]);
        )*
        site_texts!(@ no_receiver_site $any_plain, ["mov eax, {undefined}",],
            ["cmp r10d, ecx",], ["mov r9d, ecx", "shr r9d, 2",], ["shr ecx, 2", "or rcx, r14",], [],
            [not_cell = const NOT_CELL_MASK as i64, kind = const layout::KIND_BYTE,]);
        site_texts!(@ receiver_site $any_receiver, [],
            ["cmp r10d, ecx",], ["mov r9d, ecx", "shr r9d, 2",], ["shr ecx, 2", "or rcx, r14",], [], []);
    };
    (@ $kind:ident $name:ident, [$($first:literal,)*], $compare:tt, $argc:tt, $count:tt,
     [$($limit:literal,)*], [$($operands:tt)*]) => {
        $kind! {
            /// The place of one text of [`site_text`].
            ///
            /// # Safety
            /// None for the call, which gives the place of the text; the text has the contract of
            /// [`call_site`].
            fn $name() -> Text, units = 1, limit = CX_SITE_LIMIT,
            text = ["lea rax, [rip + 90f]", "lea rdx, [rip + 99f]", "ret", "90:",],
            head = [
                $($first,)*
                "movabs r10, {not_cell}",
                "test rsi, r10",
                "jne 9f",
                "cmp byte ptr [rsi + {kind}], {function}",
                "jne 9f",
            ],
            compare = $compare, argc = $argc, count = $count,
            realms = [
                "cmp qword ptr [r15 + {limit}], 0",
                "jne 9f",
                "cmp r11, qword ptr [r15 + {stack}]",
                "ja 9f",
                "mov r11, qword ptr [rsi + {realm}]",
                "cmp r11, qword ptr [r15 + {current}]",
                "je 57b",
            ],
            jump = ["add rsp, 8", "jmp r11",],
            ways = [
                "8:",
                $($limit,)*
                "jmp qword ptr [r15 + {placed}]",
                "9:",
                $($limit,)*
                "jmp qword ptr [r15 + {usual}]",
                "99:",
            ],
            function = const layout::KIND_FUNCTION,
            usual = const layout::CX_RT_INLINE + layout::RT_CALL_SITE,
            placed = const layout::CX_RT_INLINE + layout::RT_PLACED_SITE,
            realm = const fun::REALM,
            current = const layout::CX_REALM,
            stack = const layout::CX_STACK_LIMIT,
            $($operands)*
        }
    };
}

site_texts! {
    [call_0, call_receiver_0, 0]
    [call_1, call_receiver_1, 1]
    [call_2, call_receiver_2, 2]
    [call_3, call_receiver_3, 3]
    any = [call_any, call_receiver_any]
}

/// The text of the call of a site with `argc` arguments and with or without a receiver; `None`: the count is
/// in the limit operand. It runs at any address: `ep9_baseline` puts it next to T1 text, so a site calls it
/// with a direct call.
///
/// Empty in a `tier-stats` build, where entry 26 counts each call.
pub(crate) fn site_text(argc: Option<usize>, receiver: bool) -> &'static [u8] {
    if cfg!(feature = "tier-stats") {
        return &[];
    }
    let texts = [
        [call_0, call_receiver_0],
        [call_1, call_receiver_1],
        [call_2, call_receiver_2],
        [call_3, call_receiver_3],
        [call_any, call_receiver_any],
    ];
    placed_text(texts[argc.unwrap_or(texts.len() - 1)][usize::from(receiver)])
}

/// The text of the getter or the setter of a named access whose case the site found ([`access_text`]): the
/// tests of `native::access_frame` for the usual case, then the frame of [`push_site`].
///
/// ```text
///   T0 = the place of the frame ; T1 = the case (a handler cell), or 0 ; T2 = the receiver
///   acc = the value of a store ; off
///     a getter (a setter) case, an object, a chain that is valid, a FUNCTION with a push word
///            --> its frame ; the value of a store in the 2 slots below the receiver:
///                the argument, and the one that the site loads again (`layout::ACCESS_SLOTS`)
///     a getter that is `return this.name` (`accessor::direct_read`), with the shape of the receiver in its
///     own cache --> the field, with no frame and no budget unit, as in T0 ; each other case of its cache,
///     one that is `return this.#name`, and a host function --> [`getter_site`]
///     each other test that fails --> entry 32 with the operands as they were, but T0, which it does not read
/// ```
#[cfg(target_arch = "aarch64")]
macro_rules! access_site_text {
    ($name:ident, case = $case:expr, half = $half:expr, argc = $argc:literal, compare = $compare:tt,
     value = [$($value:literal,)*], again = [$($again:literal,)*], reads = [$($reads:literal,)*],
     $($operands:tt)*) => {
        push_site! {
            /// The place of a text of [`access_text`].
            ///
            /// # Safety
            /// None for the call, which gives the place of the text; the text has the contract of
            /// [`access_site`], with T0 = fp + 8 * (registers + argc * ACCESS_SLOTS + argc + 1 + HEADER).
            fn $name() -> Text, units = 1, limit = CX_SITE_LIMIT,
            text = ["adr x0, 90f", "adr x1, 99f", "ret", "90:",],
            head = [
                "cbz x10, 91f",
                "ldr w16, [x10, #{case_kind}]",
                "cmp w16, #{case}",
                "b.ne 91f",
                "ldrb w16, [x11, #{kind}]",
                "cmp w16, #{object}",
                "b.lo 91f",
                // x13: the holder. The receiver, or for a case of the chain the one of the case.
                "ldp x16, x13, [x10, #{cell}]",
                "ldr w12, [x10, #{location}]",
                "tst x16, #{not_cell}",
                "csel x13, x13, x11, eq",
                "b.ne 92f",
                "ldr w16, [x16, #{state}]",
                "cmp w16, #{valid}",
                "b.ne 91f",
                "tst x13, #{not_cell}",
                "b.ne 91f",
                "92:",
                "lsr w8, w12, #{shift}",
                "and w12, w12, #{mask}",
                "cmp w12, #{in_object}",
                "b.eq 93f",
                "cmp w12, #{out_of_line}",
                "b.ne 91f",
                "ldr x13, [x13, #{slots}]",
                "93:",
                // The pair, then its function.
                "ldr x13, [x13, x8]",
                "ldr x13, [x13, #{half}]",
                "tst x13, #{not_cell}",
                "b.ne 91f",
                "ldrb w16, [x13, #{kind}]",
                "cmp w16, #{function}",
                "b.ne 91f",
                // x17: the case.
                "mov x17, x10",
                "mov x10, x9",
                $($value,)*
                "mov x0, x11",
            ],
            compare = $compare, count = ["add x7, x8, #{argc}",], clear = ["mov x0, #{undefined}",],
            sloppy = ["b 2b",],
            failed = ["b 56b",],
            realms = [
                "cbnz x8, 9f",
                "ldr x8, [x13, #{realm}]",
                "ldr x5, [x28, #{current}]",
                "cmp x8, x5",
                "b.ne 9f",
                "ldr x8, [x28, #{stack}]",
                "b 21b",
            ],
            jump = ["br x16",],
            ways = [
                $($reads,)*
                "9:",
                "mov x11, x0",
                $($again,)*
                "mov x10, x17",
                "91:",
                "ldr x16, [x28, #{usual}]",
                "br x16",
                "99:",
            ],
            case_kind = const crate::ic::hc::KIND,
            case = const $case,
            cell = const {
                assert!(crate::ic::hc::REF == crate::ic::hc::CELL + 8);
                crate::ic::hc::CELL
            },
            location = const crate::ic::hc::LOCATION,
            state = const crate::validity::vf::STATE,
            valid = const crate::validity::VALID as u32,
            shift = const crate::ic::smi::SHIFT,
            mask = const crate::ic::smi::KIND_MASK,
            in_object = const crate::ic::smi::FIELD_IN_OBJECT,
            out_of_line = const crate::ic::smi::FIELD_OUT_OF_LINE,
            slots = const object::obj::SLOTS,
            half = const $half,
            argc = const $argc,
            params = const push_word::limit($argc),
            not_cell = const NOT_CELL_MASK | 1,
            kind = const layout::KIND_BYTE,
            object = const layout::KIND_OBJECT,
            function = const layout::KIND_FUNCTION,
            usual = const layout::CX_RT_INLINE + layout::RT_ACCESS_SITE,
            realm = const fun::REALM,
            current = const layout::CX_REALM,
            stack = const layout::CX_STACK_LIMIT,
            $($operands)*
        }
    };
}

/// As the `access_site_text` of aarch64.
#[cfg(target_arch = "x86_64")]
macro_rules! access_site_text {
    ($name:ident, case = $case:expr, half = $half:expr, argc = $argc:literal, compare = $compare:tt,
     value = [$($value:literal,)*], again = [$($again:literal,)*], reads = [$($reads:literal,)*],
     $($operands:tt)*) => {
        push_site! {
            /// The place of a text of [`access_text`].
            ///
            /// # Safety
            /// None for the call, which gives the place of the text; the text has the contract of
            /// [`access_site`], with T0 = fp + 8 * (registers + argc * ACCESS_SLOTS + argc + 1 + HEADER).
            fn $name() -> Text, units = 1, limit = CX_SITE_LIMIT,
            text = ["lea rax, [rip + 90f]", "lea rdx, [rip + 99f]", "ret", "90:",],
            head = [
                "test r8, r8",
                "je 91f",
                "cmp dword ptr [r8 + {case_kind}], {case}",
                "jne 91f",
                "cmp byte ptr [r9 + {kind}], {object}",
                "jb 91f",
                // rsi: the holder. The receiver, or for a case of the chain the one of the case.
                "mov rsi, r9",
                "mov r11, qword ptr [r8 + {cell}]",
                "movabs r14, {not_cell}",
                "test r11, r14",
                "jne 92f",
                "cmp dword ptr [r11 + {state}], {valid}",
                "jne 91f",
                "mov rsi, qword ptr [r8 + {holder}]",
                "test rsi, r14",
                "jne 91f",
                "92:",
                "mov edi, dword ptr [r8 + {location}]",
                "mov ecx, edi",
                "shr edi, {shift}",
                "and ecx, {mask}",
                "cmp ecx, {in_object}",
                "je 93f",
                "cmp ecx, {out_of_line}",
                "jne 91f",
                "mov rsi, qword ptr [rsi + {slots}]",
                "93:",
                // The pair, then its function.
                "mov rsi, qword ptr [rsi + rdi]",
                "mov rsi, qword ptr [rsi + {half}]",
                "test rsi, r14",
                "jne 91f",
                "cmp byte ptr [rsi + {kind}], {function}",
                "jne 91f",
                // rcx: the case.
                "mov rcx, r8",
                "mov r8, r10",
                $($value,)*
                "mov rax, r9",
            ],
            compare = $compare, count = ["lea rcx, [r14 + {argc}]",], clear = ["mov eax, {undefined}",],
            sloppy = ["jmp 2b",],
            failed = ["jmp 9f",],
            realms = [
                "cmp qword ptr [r15 + {limit}], 0",
                "jne 9f",
                "cmp r11, qword ptr [r15 + {stack}]",
                "ja 9f",
                "mov r11, qword ptr [rsi + {realm}]",
                "cmp r11, qword ptr [r15 + {current}]",
                "je 57b",
            ],
            jump = ["add rsp, 8", "jmp r11",],
            ways = [
                $($reads,)*
                "9:",
                "mov r9, rax",
                $($again,)*
                "mov r8, rcx",
                "91:",
                "jmp qword ptr [r15 + {usual}]",
                "99:",
            ],
            case_kind = const crate::ic::hc::KIND,
            case = const $case,
            cell = const crate::ic::hc::CELL,
            holder = const crate::ic::hc::REF,
            location = const crate::ic::hc::LOCATION,
            state = const crate::validity::vf::STATE,
            valid = const crate::validity::VALID as i32,
            shift = const crate::ic::smi::SHIFT,
            mask = const crate::ic::smi::KIND_MASK,
            in_object = const crate::ic::smi::FIELD_IN_OBJECT,
            out_of_line = const crate::ic::smi::FIELD_OUT_OF_LINE,
            slots = const object::obj::SLOTS,
            half = const $half,
            argc = const $argc,
            params = const push_word::limit($argc),
            not_cell = const NOT_CELL_MASK as i64,
            kind = const layout::KIND_BYTE,
            object = const layout::KIND_OBJECT,
            function = const layout::KIND_FUNCTION,
            usual = const layout::CX_RT_INLINE + layout::RT_ACCESS_SITE,
            realm = const fun::REALM,
            current = const layout::CX_REALM,
            stack = const layout::CX_STACK_LIMIT,
            $($operands)*
        }
    };
}

#[cfg(target_arch = "aarch64")]
access_site_text! {
    getter_text, case = crate::ic::hk::GETTER, half = crate::accessor::pairf::GET, argc = 0,
    compare = [
        "tbnz w9, #1, 7f",
        "70:",
        "ldr x5, [x11, #{code}]",
        "ldrb w3, [x5]",
        "cmp w3, #{named}",
        "b.eq 72f",
        "cmp w3, #{private}",
        "b.eq 74f",
        "71:",
        "cmp w9, #{params}",
    ],
    value = [], again = [],
    reads = [
        "7:",
        // A function with no push word has the bit too, and may have no code.
        "cmn w9, #1",
        "b.ne 70b",
        // The getter is known: `getter_site`.
        "8:",
        "ldr x16, [x28, #{getter}]",
        "br x16",
        // `return this.name`: a field of the receiver, when the cache of the getter has its shape.
        "72:",
        "ldr w1, [x5]",
        "mov w3, #{named_this}",
        "cmp w3, w1, uxth",
        "b.ne 71b",
        "ldrb w3, [x5, #4]",
        "cmp w3, #{returns}",
        "b.ne 71b",
        "ldr x5, [x11, #{vector}]",
        "tst x5, #{not_cell}",
        "b.ne 71b",
        "lsr w1, w1, #24",
        "add x5, x5, x1, lsl #4",
        "ldp x3, x4, [x5, #{slot}]",
        "ldr w5, [x0, #{shape_id}]",
        "cmp w5, w3",
        "b.ne 8b",
        "and w5, w4, #{mask}",
        "lsr w4, w4, #{shift}",
        "cmp w5, #{in_object}",
        "b.eq 73f",
        "cmp w5, #{out_of_line}",
        "b.ne 8b",
        "ldr x0, [x0, #{slots}]",
        "73:",
        "ldr x0, [x0, x4]",
        // The state of a way back.
        "ldur x15, [x26, #-32]",
        "eor x15, x15, #{native}",
        "ret",
        // `return this.#name`: Rust reads it.
        "74:",
        // Byte by byte: a body of 3 bytes can start so, and can be the last of its memory.
        "ldrb w3, [x5, #2]",
        "cmp w3, #{keyed}",
        "b.ne 71b",
        "ldrb w3, [x5, #3]",
        "cmp w3, #{keyed_this}",
        "b.ne 71b",
        "ldrb w3, [x5, #5]",
        "cmp w3, #{returns}",
        "b.eq 8b",
        "b 71b",
    ],
    code = const layout::FI_CODE,
    named = const crate::accessor::FIELD_READ.0 & 0xff,
    named_this = const crate::accessor::FIELD_READ.0,
    private = const crate::accessor::PRIVATE_READ.0,
    keyed = const crate::accessor::PRIVATE_READ.1 & 0xff,
    keyed_this = const crate::accessor::PRIVATE_READ.1 >> 8,
    returns = const crate::accessor::FIELD_READ.1,
    vector = const core::mem::offset_of!(FunctionInfo, vector),
    slot = const crate::feedback::FIRST_SLOT,
    shape_id = const layout::SHAPE_ID_BYTE,
    getter = const word_at(GETTER_WORD),
}

#[cfg(target_arch = "x86_64")]
access_site_text! {
    getter_text, case = crate::ic::hk::GETTER, half = crate::accessor::pairf::GET, argc = 0,
    compare = [
        "test r10b, 2",
        "jne 7f",
        "70:",
        "mov r14, qword ptr [r9 + {code}]",
        "cmp byte ptr [r14], {named}",
        "je 72f",
        "cmp byte ptr [r14], {private}",
        "je 74f",
        "71:",
        "cmp r10d, {params}",
    ],
    value = [], again = [],
    reads = [
        "7:",
        // A function with no push word has the bit too, and may have no code.
        "cmp r10d, -1",
        "jne 70b",
        // The getter is known: `getter_site`.
        "8:",
        "jmp qword ptr [r15 + {getter}]",
        // `return this.name`: a field of the receiver, when the cache of the getter has its shape.
        "72:",
        "movzx edi, word ptr [r14]",
        "cmp edi, {named_this}",
        "jne 75f",
        "cmp byte ptr [r14 + 4], {returns}",
        "jne 75f",
        "cmp qword ptr [r9 + {vector}], {undefined}",
        "je 75f",
        "movzx edi, byte ptr [r14 + 3]",
        "shl edi, 4",
        "add rdi, qword ptr [r9 + {vector}]",
        "mov r14d, dword ptr [rdi + {slot}]",
        "cmp r14d, dword ptr [rax + {shape_id}]",
        "jne 8b",
        "mov r14d, dword ptr [rdi + {slot} + 8]",
        "mov edi, r14d",
        "shr r14d, {shift}",
        "and edi, {mask}",
        "cmp edi, {in_object}",
        "je 73f",
        "cmp edi, {out_of_line}",
        "jne 8b",
        "mov rax, qword ptr [rax + {slots}]",
        "73:",
        "mov rax, qword ptr [rax + r14]",
        // The state of a way back.
        "mov r9, qword ptr [r13 - 32]",
        "btr r9, {external}",
        "mov r14, qword ptr [r9 + {vector}]",
        "ret",
        // `return this.#name`: Rust reads it.
        "74:",
        // Byte by byte: a body of 3 bytes can start so, and can be the last of its memory.
        "cmp byte ptr [r14 + 2], {keyed}",
        "jne 75f",
        "cmp byte ptr [r14 + 3], {keyed_this}",
        "jne 75f",
        "cmp byte ptr [r14 + 5], {returns}",
        "je 8b",
        "75:",
        "mov rdi, qword ptr [rsi + {info}]",
        "jmp 71b",
    ],
    code = const layout::FI_CODE,
    named = const crate::accessor::FIELD_READ.0 & 0xff,
    named_this = const crate::accessor::FIELD_READ.0,
    private = const crate::accessor::PRIVATE_READ.0,
    keyed = const crate::accessor::PRIVATE_READ.1 & 0xff,
    keyed_this = const crate::accessor::PRIVATE_READ.1 >> 8,
    returns = const crate::accessor::FIELD_READ.1,
    vector = const core::mem::offset_of!(FunctionInfo, vector),
    slot = const crate::feedback::FIRST_SLOT,
    shape_id = const layout::SHAPE_ID_BYTE,
    getter = const word_at(GETTER_WORD),
}

#[cfg(target_arch = "aarch64")]
access_site_text! {
    setter_text, case = crate::ic::hk::SETTER, half = crate::accessor::pairf::SET, argc = 1,
    compare = ["cmp w9, #{params}",],
    value = ["stp x0, x0, [x10, #-88]",], again = ["ldur x0, [x10, #-80]",], reads = [],
}

#[cfg(target_arch = "x86_64")]
access_site_text! {
    setter_text, case = crate::ic::hk::SETTER, half = crate::accessor::pairf::SET, argc = 1,
    compare = ["cmp r10d, {params}",],
    value = ["mov qword ptr [r8 - 88], rax", "mov qword ptr [r8 - 80], rax",],
    again = ["mov rax, qword ptr [r8 - 80]",], reads = [],
}

/// The text of a named access that ends in the call of a getter (or with `set` of a setter). It runs at any
/// address, as the ones of [`site_text`], and is empty in a `tier-stats` build, where Rust counts each access.
pub(crate) fn access_text(set: bool) -> &'static [u8] {
    if cfg!(feature = "tier-stats") {
        return &[];
    }
    placed_text(if set { setter_text } else { getter_text })
}

/// The place of the text of [`construct_text`]: the direct `[[Construct]]` of a constructor with bytecode whose
/// first shape is known (`construct_ic.rs`, FIRST-SHAPE), with no Rust.
///
/// ```text
///   T3 = the callee ; acc = new.target ; T0 = the word index of the Call slot in the vector, which is in the
///   data register (T1 code from the JIT) ; limit = argc
///   T1 = the place of the frame of the constructor, above the one of the construct stub
///   a FUNCTION that is a constructor with its own code, room, a budget unit
///   the slot has this callee and a handler, or a count, which goes up (as `native::construct_frame`)
///     a base class, a function --> this = a new object from the TLAB with the first shape of new.target
///                                  (and the constant fields of the class)
///     a derived class          --> this = the hole
///   the frame of the construct stub, the frame of the constructor (up by the missing arguments) ; its code
///   each test that fails --> entry 30 with the operands as they were ([`construct_site`])
/// ```
///
/// Nothing but registers changed at 9. The new object needs no barrier: it is the newest cell. There is no GC
/// point. The top bits of T0 ([`MARKS`]) say what is to do once nothing can fail.
///
/// # Safety
/// None for the call, which gives the place of the text; the text has the contract of [`construct_site`].
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn construct_place() -> Text {
    core::arch::naked_asm!(
        ".cfi_startproc",
        "adr x0, 90f",
        "adr x1, 99f",
        "ret",
        "90:",
        "tst x13, #{not_cell}",
        "b.ne 9f",
        "ldrb w16, [x13, #{kind}]",
        "cmp w16, #{function}",
        "b.ne 9f",
        // x12: the native word of its FunctionInfo, x11: the FunctionInfo, x14: its context.
        "ldp x12, x14, [x13, #{info}]",
        "eor x11, x12, #{external}",
        "ldp w5, w6, [x11, #{params}]",
        "ldr w15, [x11, #{push}]",
        "ldr x8, [x28, #{limit}]",
        "ldr x7, [x28, #{budget}]",
        // x15: the end of its registers, x7: the budget after its unit, w6: the flags that count here, x1: 0,
        // or the hole of a derived class.
        "mov x1, #0",
        "add x15, x10, x15",
        "mov w16, #{flags}",
        "and w6, w6, w16",
        "sub x7, x7, #1",
        // x4: the Call slot.
        "add x4, x27, x9, lsl #3",
        "cmp w5, w3",
        "b.hi 60f",
        "61:",
        "cmp x15, x8",
        "b.hi 56f",
        "57:",
        "cmp w6, #{base}",
        "ccmp x7, #0, #4, eq",
        "b.le 8f",
        "ldp x16, x17, [x4, #{slot}]",
        "cmp x16, x13",
        "b.ne 71f",
        "tst x17, #{not_cell}",
        "b.ne 72f",
        "2:",
        // x4: the entry of new.target.
        "ldr x4, [x28, #{shapes}]",
        "eor x5, x0, x0, lsr #{fold}",
        "ubfx x5, x5, #3, #{log2}",
        "add x4, x4, x5, lsl #{entry_log2}",
        "ldr x16, [x4, #{key}]",
        "cmp x16, x0",
        "b.ne 6f",
        "21:",
        "ldp w16, w8, [x4, #{key_shape}]",
        "cbnz w16, 5f",
        "22:",
        "ldr x16, [x4, #{word0}]",
        "ldr x8, [x4, #{fields}]",
        "ldr w5, [x4, #{size}]",
        "cbnz x8, 4f",
        "23:",
        // x1: the new object, with its word0 x16.
        "ldr x4, [x28, #{heap}]",
        "ldp x1, x6, [x4, #{cursor}]",
        "add x5, x1, x5",
        "cmp x5, x6",
        "b.hi 9f",
        "str x5, [x4, #{cursor}]",
        "str x16, [x1]",
        // Its bit in the page.
        "and x4, x1, #{page}",
        "ubfx x5, x1, #9, #{words}",
        "add x4, x4, x5, lsl #3",
        "ldr x6, [x4, #{bits}]",
        "lsr x5, x1, #3",
        "mov w16, #1",
        "lsl x16, x16, x5",
        "orr x6, x6, x16",
        "str x6, [x4, #{bits}]",
        "cbnz x8, 41f",
        "3:",
        // x1: `this`. x16: the stub frame.
        "sub x16, x10, #72",
        "sub x16, x16, x3, lsl #3",
        "tst w9, #{marks}",
        "b.ne 7f",
        "31:",
        "str x7, [x28, #{budget}]",
        "mov x8, #{int32}",
        "orr x5, x8, x2",
        "stur x5, [x26, #-8]",
        "orr x4, x26, #{native}",
        "orr x5, x30, #{native}",
        "stur x1, [x16, #-72]",
        "stp x4, x5, [x16, #-64]",
        "stp x13, x8, [x16, #-48]",
        "ldr x4, [x28, #{stub_info}]",
        "mov x5, #{undefined}",
        "stp x4, x5, [x16, #-32]",
        "stp x5, x8, [x16, #-16]",
        // The frame of the constructor.
        "orr x4, x16, #{native}",
        "ldr x5, [x28, #{stub_return}]",
        "stur x1, [x10, #-72]",
        "stp x4, x5, [x10, #-64]",
        "orr w5, w3, #{construct}",
        "orr x5, x5, x8",
        "stp x13, x5, [x10, #-48]",
        "stp x12, x0, [x10, #-32]",
        "stp x14, x8, [x10, #-16]",
        "mov x26, x10",
        "mov x0, #{undefined}",
        "ldrb w5, [x11, #{form}]",
        "ldr x16, [x11, #{entry}]",
        "cmp w5, #{threaded}",
        "b.ne 47f",
        "add x16, x16, #{direct}",
        "br x16",
        // A constructor in T0: its registers, as in `push_site`.
        "47:",
        "dup v0.2d, x0",
        "48:",
        "stp q0, q0, [x10], #32",
        "cmp x10, x15",
        "b.lo 48b",
        "mov x9, x16",
        "ldr x16, [x28, #{leave}]",
        "br x16",
        // A class with constant fields: its word0, and x8 stays; the entry of another callee: x8 = 0.
        "4:",
        "ldp x1, x6, [x8, #{fields_callee}]",
        "cmp x1, x13",
        "csel x16, x6, x16, eq",
        "csel x8, x8, xzr, eq",
        "b 23b",
        "41:",
        "ldr x5, [x8, #{fields_count}]",
        "add x8, x8, #{fields_values}",
        "add x4, x1, #{fixed}",
        "42:",
        "ldr x6, [x8], #8",
        "str x6, [x4], #8",
        "subs x5, x5, #1",
        "b.ne 42b",
        "b 3b",
        // A function whose `prototype` can change: its shape w16, and the word at w8.
        "5:",
        "ldr w5, [x0, #{shape_id}]",
        "cmp w5, w16",
        "b.ne 9f",
        "tbnz w8, #{table_bit}, 9f",
        "ldr x5, [x0, #{slots}]",
        "ldr x5, [x5, x8]",
        "ldr x16, [x4, #{proto}]",
        "cmp x5, x16",
        "b.eq 22b",
        "b 9f",
        // The second place.
        "6:",
        "eor x5, x5, #1",
        "ldr x4, [x28, #{shapes}]",
        "add x4, x4, x5, lsl #{entry_log2}",
        "ldr x16, [x4, #{key}]",
        "cmp x16, x0",
        "b.eq 21b",
        "b 9f",
        // The count of the slot goes up.
        "7:",
        "tbz w9, #31, 62f",
        "and w5, w9, #{no_marks}",
        "add x4, x27, x5, lsl #3",
        "ldr w5, [x4, #{slot} + 8]",
        "add w5, w5, #1",
        "str w5, [x4, #{slot} + 8]",
        "tbz w9, #30, 31b",
        // The frame goes up by the missing arguments (x5: their bytes), the first argument first.
        "62:",
        "ldr w5, [x11, #{params}]",
        "sub w5, w5, w3",
        "lsl x5, x5, #3",
        "sub x4, x10, #72",
        "add x10, x10, x5",
        "cbz w3, 64f",
        "63:",
        "ldr x6, [x4, #-8]!",
        "str x6, [x4, x5]",
        "cmp x4, x16",
        "b.ne 63b",
        "64:",
        "mov x6, #{undefined}",
        "65:",
        "subs x5, x5, #8",
        "str x6, [x16, x5]",
        "b.ne 65b",
        "b 31b",
        // The stack, or more than 1 realm: `realms` of [`push_site`].
        "56:",
        "cbnz x8, 9f",
        "ldr x8, [x28, #{stack}]",
        "cmp x15, x8",
        "b.hi 9f",
        "ldr x16, [x13, #{realm}]",
        "ldr x17, [x28, #{current}]",
        "cmp x16, x17",
        "b.eq 57b",
        "b 9f",
        // Missing arguments: the end of the registers of the frame that has them.
        "60:",
        "sub w5, w5, w3",
        "add x15, x15, x5, lsl #3",
        "orr w9, w9, #0x40000000",
        "b 61b",
        // A site with more callees.
        "71:",
        "cmp x16, #{hole}",
        "b.ne 9f",
        "b 73f",
        // No handler: `super(..)`. For `new F`, T0 asks each time whether it can have one now.
        "72:",
        "cmp x0, x13",
        "b.eq 9f",
        // The value is an int32 that can go up.
        "73:",
        "lsr x16, x17, #32",
        "mov w5, #{int32_top}",
        "cmp w16, w5",
        "b.ne 9f",
        "mov w5, #0x7fffffff",
        "cmp w17, w5",
        "b.hs 9f",
        "orr w9, w9, #0x80000000",
        "cbz x1, 2b",
        "b 3b",
        // No base class, or no budget: a derived class, whose new.target is a constructor.
        "8:",
        "cmp w6, #{derived}",
        "ccmp x7, #0, #4, eq",
        "b.le 9f",
        "cmp x0, x13",
        "b.eq 81f",
        "tst x0, #{not_cell}",
        "b.ne 9f",
        "ldrb w16, [x0, #{kind}]",
        "cmp w16, #{function}",
        "b.ne 9f",
        "ldr x16, [x0, #{info}]",
        "eor x16, x16, #{external}",
        "ldr w16, [x16, #{params} + 4]",
        "tst w16, #{base}",
        "b.eq 9f",
        "81:",
        "ldp x16, x17, [x4, #{slot}]",
        "mov x1, #{hole}",
        "cmp x16, x13",
        "b.eq 73b",
        "cmp x16, #{hole}",
        "b.eq 73b",
        "9:",
        "and w9, w9, #{no_marks}",
        "ldr x16, [x28, #{usual}]",
        "br x16",
        "99:",
        ".cfi_endproc",
        not_cell = const NOT_CELL_MASK | 1,
        kind = const layout::KIND_BYTE,
        function = const layout::KIND_FUNCTION,
        info = const INFO_WORD.0,
        external = const INFO_WORD.1,
        params = const layout::FI_PARAMETER_COUNT,
        push = const core::mem::offset_of!(FunctionInfo, push),
        form = const layout::FI_SLOT_FORM,
        threaded = const layout::SLOT_FORM_THREADED,
        entry = const layout::FI_SLOT_ENTRY,
        limit = const CX_SITE_LIMIT,
        stack = const layout::CX_STACK_LIMIT,
        realm = const fun::REALM,
        current = const layout::CX_REALM,
        budget = const layout::CX_BUDGET,
        flags = const CONSTRUCT_FLAGS,
        base = const fi_flags::CONSTRUCTOR,
        derived = const fi_flags::CONSTRUCTOR | fi_flags::DERIVED,
        shapes = const word_at(SHAPES_WORD),
        stub_info = const word_at(STUB_INFO_WORD),
        stub_return = const word_at(STUB_RETURN_WORD),
        fold = const first::FOLD,
        marks = const MARKS,
        no_marks = const !MARKS,
        log2 = const first::MASK.count_ones(),
        entry_log2 = const first::ENTRY_LOG2,
        key = const first::KEY,
        key_shape = const first::KEY_SHAPE,
        proto = const first::PROTO,
        word0 = const first::WORD0,
        fields = const first::FIELDS,
        size = const first::SIZE,
        fields_callee = const first::FIELDS_CALLEE,
        fields_count = const first::FIELDS_COUNT,
        fields_values = const first::FIELDS_VALUES,
        table_bit = const first::TABLE_BIT,
        fixed = const object::obj::FIXED,
        slots = const object::obj::SLOTS,
        shape_id = const layout::SHAPE_ID_BYTE,
        heap = const layout::CX_HEAP,
        cursor = const layout::HEAP_TLAB_CURSOR,
        page = const PAGE_MASK as u64,
        words = const PAGE_MASK.trailing_zeros() - 9,
        bits = const VO_BITS_OFFSET,
        native = const NATIVE_BIT,
        int32 = const NUMBER_TAG,
        int32_top = const INT32_TOP,
        slot = const crate::feedback::FIRST_SLOT,
        undefined = const UNDEFINED,
        hole = const crate::frame::HOLE,
        construct = const crate::frame::CONSTRUCT_BIT,
        direct = const layout::DIRECT_ENTRY,
        leave = const layout::CX_LEAVE_SITE,
        usual = const layout::CX_RT_INLINE + layout::RT_CONSTRUCT_SITE,
    )
}

/// As the `construct_place` of aarch64.
///
/// # Safety
/// As there.
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
unsafe extern "sysv64" fn construct_place() -> Text {
    core::arch::naked_asm!(
        #[cfg(not(windows))]
        ".cfi_startproc",
        "lea rax, [rip + 90f]",
        "lea rdx, [rip + 99f]",
        "ret",
        "90:",
        "movabs r11, {not_cell}",
        "test rsi, r11",
        "jne 9f",
        "cmp byte ptr [rsi + {kind}], {function}",
        "jne 9f",
        // r9: its FunctionInfo.
        "mov r9, qword ptr [rsi + {info}]",
        "btr r9, {external}",
        // r14: the Call slot.
        "lea r14, [r14 + 8*r10]",
        "cmp dword ptr [r9 + {params}], ecx",
        "ja 60f",
        "mov edi, dword ptr [r9 + {push}]",
        "61:",
        "add rdi, r8",
        "cmp rdi, qword ptr [r15 + {limit}]",
        "ja 56f",
        "57:",
        "cmp qword ptr [r15 + {budget}], 1",
        "jle 9f",
        "mov edi, dword ptr [r9 + {params} + 4]",
        "and edi, {flags}",
        "cmp edi, {base}",
        "jne 8f",
        "cmp qword ptr [r14 + {slot}], rsi",
        "jne 71f",
        "test qword ptr [r14 + {slot} + 8], r11",
        "jne 72f",
        "2:",
        // rdi: the entry of new.target.
        "mov rdi, rax",
        "shr rdi, {fold}",
        "xor rdi, rax",
        "and edi, {place_mask}",
        "shl edi, {entry_log2} - 3",
        "add rdi, qword ptr [r15 + {shapes}]",
        "cmp qword ptr [rdi + {key}], rax",
        "jne 6f",
        "21:",
        "mov r11d, dword ptr [rdi + {key_shape}]",
        "test r11d, r11d",
        "jne 5f",
        "22:",
        // xmm1: word0, xmm2: the argument count, r11: the new object.
        "movq xmm1, qword ptr [rdi + {word0}]",
        "movd xmm2, ecx",
        "mov r14, qword ptr [r15 + {heap}]",
        "mov r11, qword ptr [r14 + {cursor}]",
        "mov ecx, dword ptr [rdi + {size}]",
        "add rcx, r11",
        "cmp rcx, qword ptr [r14 + {tlab_limit}]",
        "ja 91f",
        "mov qword ptr [r14 + {cursor}], rcx",
        "mov r14, qword ptr [rdi + {fields}]",
        "test r14, r14",
        "jne 4f",
        "23:",
        "movq qword ptr [r11], xmm1",
        // Its bit in the page.
        "mov ecx, r11d",
        "shr ecx, 3",
        "mov edi, ecx",
        "shr edi, 6",
        "and edi, {words}",
        "mov r14, r11",
        "and r14, {page}",
        "lea rdi, [r14 + 8*rdi + {bits}]",
        "mov r14, qword ptr [rdi]",
        "bts r14, rcx",
        "mov qword ptr [rdi], r14",
        "movd ecx, xmm2",
        "3:",
        // r11: `this`, ecx: the argument count, rdi: the stub frame.
        "mov edi, ecx",
        "neg rdi",
        "lea rdi, [r8 + 8*rdi - 72]",
        "cmp r10d, {missing}",
        "jae 7f",
        "31:",
        "sub qword ptr [r15 + {budget}], 1",
        "movabs r14, {int32}",
        // The offset slot of the caller, with no mark byte of the site.
        "and edx, 0xffffff",
        "or rdx, r14",
        "mov qword ptr [r13 - 8], rdx",
        "mov qword ptr [rdi - 72], r11",
        "mov qword ptr [r8 - 72], r11",
        "movabs rdx, {native}",
        "mov r11, qword ptr [rsp]",
        "add r11, rdx",
        "mov qword ptr [rdi - 56], r11",
        "lea r11, [r13 + rdx + {mark}]",
        "mov qword ptr [rdi - 64], r11",
        "mov qword ptr [rdi - 48], rsi",
        "mov qword ptr [rdi - 40], r14",
        "mov r11, qword ptr [r15 + {stub_info}]",
        "mov qword ptr [rdi - 32], r11",
        "mov qword ptr [rdi - 24], {undefined}",
        "mov qword ptr [rdi - 16], {undefined}",
        "mov qword ptr [rdi - 8], r14",
        // The frame of the constructor.
        "lea r11, [rdi + rdx + {mark}]",
        "mov qword ptr [r8 - 64], r11",
        "mov r11, qword ptr [r15 + {stub_return}]",
        "mov qword ptr [r8 - 56], r11",
        "mov qword ptr [r8 - 48], rsi",
        "lea rcx, [rcx + r14 + {construct}]",
        "mov qword ptr [r8 - 40], rcx",
        "mov r11, qword ptr [rsi + {info}]",
        "mov qword ptr [r8 - 32], r11",
        "mov qword ptr [r8 - 24], rax",
        "mov r11, qword ptr [rsi + {context}]",
        "mov qword ptr [r8 - 16], r11",
        "mov qword ptr [r8 - 8], r14",
        "mov r13, r8",
        "mov eax, {undefined}",
        "mov r11, qword ptr [r9 + {entry}]",
        "cmp byte ptr [r9 + {form}], {threaded}",
        "jne 47f",
        "add r11, {direct}",
        "add rsp, 8",
        "jmp r11",
        // A constructor in T0: its registers, as in `push_site`.
        "47:",
        "mov r10, r11",
        "mov r11d, dword ptr [r9 + {push}]",
        "add r11, r8",
        "movq xmm0, rax",
        "punpcklqdq xmm0, xmm0",
        "48:",
        "movups xmmword ptr [r8], xmm0",
        "movups xmmword ptr [r8 + 16], xmm0",
        "add r8, 32",
        "cmp r8, r11",
        "jb 48b",
        "mov r11, qword ptr [r15 + {leave}]",
        "add rsp, 8",
        "jmp r11",
        // The constant fields of this class, if they are its own.
        "4:",
        "cmp qword ptr [r14 + {fields_callee}], rsi",
        "jne 23b",
        "movq xmm1, qword ptr [r14 + {fields_word0}]",
        "mov ecx, dword ptr [r14 + {fields_count}]",
        "42:",
        "movq xmm0, qword ptr [r14 + 8*rcx + {fields_values} - 8]",
        "movq qword ptr [r11 + 8*rcx + {fixed} - 8], xmm0",
        "sub ecx, 1",
        "jne 42b",
        "jmp 23b",
        // A function whose `prototype` can change: its shape r11d, and the word of the entry.
        "5:",
        "cmp dword ptr [rax + {shape_id}], r11d",
        "jne 9f",
        "mov r14d, dword ptr [rdi + {at}]",
        "test r14b, {in_table}",
        "jne 9f",
        "mov r11, qword ptr [rax + {slots}]",
        "mov r11, qword ptr [r11 + r14]",
        "cmp r11, qword ptr [rdi + {proto}]",
        "je 22b",
        "jmp 9f",
        // The second place.
        "6:",
        "mov rdi, rax",
        "shr rdi, {fold}",
        "xor rdi, rax",
        "and edi, {place_mask}",
        "xor edi, 8",
        "shl edi, {entry_log2} - 3",
        "add rdi, qword ptr [r15 + {shapes}]",
        "cmp qword ptr [rdi + {key}], rax",
        "je 21b",
        "jmp 9f",
        // The count of the slot goes up.
        "7:",
        "btr r10d, 31",
        "jnc 62f",
        "mov r14, qword ptr [r13 - 32]",
        "btr r14, {external}",
        "mov r14, qword ptr [r14 + {vector}]",
        "btr r10d, 30",
        // (No flag changes.)
        "lea r14, [r14 + 8*r10 + {slot} + 8]",
        "jc 66f",
        "add dword ptr [r14], 1",
        "jmp 31b",
        "66:",
        "add dword ptr [r14], 1",
        // The frame goes up by the missing arguments (r10), the first argument first.
        "62:",
        "mov r10d, dword ptr [r9 + {params}]",
        "sub r10d, ecx",
        "lea r14, [r8 - 72]",
        "lea r8, [r8 + 8*r10]",
        "cmp r14, rdi",
        "je 65f",
        "63:",
        "sub r14, 8",
        "movq xmm0, qword ptr [r14]",
        "movq qword ptr [r14 + 8*r10], xmm0",
        "cmp r14, rdi",
        "jne 63b",
        "65:",
        "sub r10d, 1",
        "mov qword ptr [rdi + 8*r10], {undefined}",
        "jne 65b",
        "jmp 31b",
        // The stack, or more than 1 realm: `realms` of [`push_site`].
        "56:",
        "cmp qword ptr [r15 + {limit}], 0",
        "jne 9f",
        "cmp rdi, qword ptr [r15 + {stack}]",
        "ja 9f",
        "mov rdi, qword ptr [rsi + {realm}]",
        "cmp rdi, qword ptr [r15 + {current}]",
        "je 57b",
        "jmp 9f",
        // Missing arguments: the bytes of the registers and of them.
        "60:",
        "mov edi, dword ptr [r9 + {params}]",
        "sub edi, ecx",
        "mov r11d, dword ptr [r9 + {push}]",
        "lea rdi, [r11 + 8*rdi]",
        "movabs r11, {not_cell}",
        "or r10d, {missing}",
        "jmp 61b",
        // A site with more callees.
        "71:",
        "cmp qword ptr [r14 + {slot}], {hole}",
        "jne 9f",
        "jmp 73f",
        // No handler: `super(..)`. For `new F`, T0 asks each time whether it can have one now.
        "72:",
        "cmp rax, rsi",
        "je 9f",
        // The value is an int32 that can go up.
        "73:",
        "cmp dword ptr [r14 + {slot} + 12], {int32_top}",
        "jne 9f",
        "cmp dword ptr [r14 + {slot} + 8], 0x7fffffff",
        "jae 9f",
        "or r10d, 0x80000000",
        "cmp edi, {base}",
        "je 2b",
        "mov r11d, {hole}",
        "jmp 3b",
        // No base class: a derived class, whose new.target is a constructor.
        "8:",
        "cmp edi, {derived}",
        "jne 9f",
        "cmp rax, rsi",
        "je 81f",
        "test rax, r11",
        "jne 9f",
        "cmp byte ptr [rax + {kind}], {function}",
        "jne 9f",
        "mov r11, qword ptr [rax + {info}]",
        "btr r11, {external}",
        "test byte ptr [r11 + {params} + 4], {base}",
        "je 9f",
        "81:",
        "cmp qword ptr [r14 + {slot}], rsi",
        "je 73b",
        "cmp qword ptr [r14 + {slot}], {hole}",
        "je 73b",
        "jmp 9f",
        "91:",
        "movd ecx, xmm2",
        "9:",
        "and r10d, {no_marks}",
        "jmp qword ptr [r15 + {usual}]",
        "99:",
        #[cfg(not(windows))]
        ".cfi_endproc",
        not_cell = const NOT_CELL_MASK as i64,
        kind = const layout::KIND_BYTE,
        function = const layout::KIND_FUNCTION,
        info = const INFO_WORD.0,
        vector = const core::mem::offset_of!(FunctionInfo, vector),
        external = const INFO_WORD.1.trailing_zeros(),
        context = const fun::CONTEXT,
        params = const layout::FI_PARAMETER_COUNT,
        push = const core::mem::offset_of!(FunctionInfo, push),
        form = const layout::FI_SLOT_FORM,
        threaded = const layout::SLOT_FORM_THREADED,
        entry = const layout::FI_SLOT_ENTRY,
        limit = const CX_SITE_LIMIT,
        stack = const layout::CX_STACK_LIMIT,
        realm = const fun::REALM,
        current = const layout::CX_REALM,
        budget = const layout::CX_BUDGET,
        flags = const CONSTRUCT_FLAGS,
        base = const fi_flags::CONSTRUCTOR,
        derived = const fi_flags::CONSTRUCTOR | fi_flags::DERIVED,
        shapes = const word_at(SHAPES_WORD),
        stub_info = const word_at(STUB_INFO_WORD),
        stub_return = const word_at(STUB_RETURN_WORD),
        missing = const MARKS & (MARKS >> 1),
        no_marks = const !MARKS,
        fold = const first::FOLD,
        place_mask = const first::MASK << 3,
        entry_log2 = const first::ENTRY_LOG2,
        key = const first::KEY,
        key_shape = const first::KEY_SHAPE,
        at = const first::AT,
        proto = const first::PROTO,
        word0 = const first::WORD0,
        fields = const first::FIELDS,
        size = const first::SIZE,
        fields_callee = const first::FIELDS_CALLEE,
        fields_word0 = const first::FIELDS_WORD0,
        fields_count = const first::FIELDS_COUNT,
        fields_values = const first::FIELDS_VALUES,
        in_table = const 1 << first::TABLE_BIT,
        fixed = const object::obj::FIXED,
        slots = const object::obj::SLOTS,
        shape_id = const layout::SHAPE_ID_BYTE,
        heap = const layout::CX_HEAP,
        cursor = const layout::HEAP_TLAB_CURSOR,
        tlab_limit = const layout::HEAP_TLAB_LIMIT,
        page = const PAGE_MASK as i64,
        words = const (1u32 << (PAGE_MASK.trailing_zeros() - 9)) - 1,
        bits = const VO_BITS_OFFSET,
        // The bit of a native word, less the distance from R to the return address.
        native = const NATIVE_BIT - layout::SITE_MARK as u64,
        mark = const layout::SITE_MARK,
        int32 = const NUMBER_TAG as i64,
        int32_top = const INT32_TOP,
        slot = const crate::feedback::FIRST_SLOT,
        undefined = const UNDEFINED,
        hole = const crate::frame::HOLE,
        construct = const crate::frame::CONSTRUCT_BIT,
        direct = const layout::DIRECT_ENTRY,
        leave = const layout::CX_LEAVE_SITE,
        usual = const layout::CX_RT_INLINE + layout::RT_CONSTRUCT_SITE,
    )
}

// What the text of a construct writes by number.
const _: () = {
    assert!(layout::FI_PARAMETER_COUNT + 4 == core::mem::offset_of!(FunctionInfo, flags));
    assert!(first::AT == first::KEY_SHAPE + 4 && first::ENTRY_LOG2 >= 3);
    assert!(first::FIELDS_WORD0 == first::FIELDS_CALLEE + 8);
    assert!(layout::HEAP_TLAB_LIMIT == layout::HEAP_TLAB_CURSOR + 8);
    // A granule has 8 bytes, and a word of the bits is for 64 of them.
    assert!(ep9_heap::layout::GRANULE == 8 && PAGE_MASK.trailing_zeros() > 9);
    assert!(crate::construct_ic::STUB_SLOTS == 9);
    assert!(crate::frame::HOLE < 1 << 12 && NUMBER_TAG as u32 == 0);
};

/// The upper half of an int32 Value.
const INT32_TOP: i32 = (NUMBER_TAG >> 32) as u32 as i32;

/// The top bits of the slot index inside [`construct_text`]: the count of the slot goes up, and arguments are
/// missing.
const MARKS: u32 = 3 << 30;

/// The flags of a constructor that the text of a construct looks at: the 2 last ones have code that only passes
/// the arguments on (`construct_ic.rs`, PAST-DEFAULTS).
const CONSTRUCT_FLAGS: u32 = fi_flags::CONSTRUCTOR
    | fi_flags::DERIVED
    | fi_flags::DEFAULT_DERIVED
    | fi_flags::DEFAULT_FIELDS;

/// The text of a `Construct` whose frames need no Rust. It runs at any address, as the ones of [`site_text`], and
/// is empty in a `tier-stats` build, where Rust counts each construct.
pub(crate) fn construct_text() -> &'static [u8] {
    if cfg!(feature = "tier-stats") {
        return &[];
    }
    placed_text(construct_place)
}

/// The bytes of the text whose place `text` gives.
fn placed_text(text: TextFn) -> &'static [u8] {
    // SAFETY: the function only gives the 2 ends of its own text, which is mapped for ever.
    unsafe {
        let Text { start, end } = text();
        core::slice::from_raw_parts(core::ptr::with_exposed_provenance(start), end - start)
    }
}

/// A function that gives the place of a text ([`Text`]).
#[cfg(target_arch = "x86_64")]
type TextFn = unsafe extern "sysv64" fn() -> Text;
/// A function that gives the place of a text ([`Text`]).
#[cfg(target_arch = "aarch64")]
type TextFn = unsafe extern "C" fn() -> Text;

/// Entry 26 while more than 1 realm lives ([`more_realms`]): a FUNCTION of this realm goes to [`call_site`]
/// and one of another realm to entry 22, a bound function of a FUNCTION of this realm to [`bound_site`], one
/// of a FUNCTION of another realm to [`placed_site`], which tests that itself, and every other callee to
/// entry 22.
///
/// # Safety
/// As [`call_site`].
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn call_site_realms() {
    core::arch::naked_asm!(
        ".cfi_startproc",
        "and x9, x13, #2",
        "orr x9, x9, x13, lsr #49",
        "cbnz x9, 3f",
        "ldrb w9, [x13, #{kind}]",
        "cmp w9, #{function}",
        "b.ne 4f",
        "ldr x9, [x13, #{realm}]",
        "ldr x12, [x28, #{current}]",
        "cmp x9, x12",
        "b.ne 2f",
        "b {same}",
        "2:",
        "b {other}",
        // A bound function: the realm of its target. w9 stays its kind.
        "4:",
        "cmp w9, #{bound_kind}",
        "b.ne 2b",
        "ldr x12, [x13, #{target}]",
        "ldrb w8, [x12, #{kind}]",
        "cmp w8, #{function}",
        "b.ne 2b",
        "ldr x8, [x12, #{realm}]",
        "ldr x12, [x28, #{current}]",
        "cmp x8, x12",
        "b.ne 3f",
        "b {bound}",
        "3:",
        "b {placed}",
        ".cfi_endproc",
        kind = const layout::KIND_BYTE,
        function = const layout::KIND_FUNCTION,
        bound_kind = const crate::kinds::BOUND_FUNCTION.get(),
        target = const crate::bound::TARGET_AT,
        bound = sym bound_site,
        realm = const fun::REALM,
        current = const layout::CX_REALM,
        same = sym call_site,
        placed = sym placed_site,
        other = sym other_site,
    )
}

/// Entry 26 while more than 1 realm lives ([`more_realms`]): a FUNCTION of this realm goes to [`call_site`]
/// and one of another realm to entry 22, a bound function of a FUNCTION of this realm to [`bound_site`], one
/// of a FUNCTION of another realm to [`placed_site`], which tests that itself, and every other callee to
/// entry 22.
///
/// # Safety
/// As [`call_site`].
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
pub(crate) unsafe extern "sysv64" fn call_site_realms() {
    core::arch::naked_asm!(
        #[cfg(not(windows))]
        ".cfi_startproc",
        "mov r10, rsi",
        "rol r10, 15",
        "test r10d, {not_cell}",
        "jne 2f",
        "cmp byte ptr [rsi + {kind}], {function}",
        "jne 4f",
        "mov r10, qword ptr [rsi + {realm}]",
        "cmp r10, qword ptr [r15 + {current}]",
        "jne 3f",
        "jmp {same}",
        // A bound function: the realm of its target.
        "4:",
        "cmp byte ptr [rsi + {kind}], {bound_kind}",
        "jne 3f",
        "mov r10, qword ptr [rsi + {target}]",
        "cmp byte ptr [r10 + {kind}], {function}",
        "jne 3f",
        "mov r10, qword ptr [r10 + {realm}]",
        "cmp r10, qword ptr [r15 + {current}]",
        "jne 2f",
        "jmp {bound}",
        "2:",
        "jmp {placed}",
        "3:",
        "jmp {other}",
        #[cfg(not(windows))]
        ".cfi_endproc",
        not_cell = const NOT_CELL_MASK.rotate_left(15),
        kind = const layout::KIND_BYTE,
        function = const layout::KIND_FUNCTION,
        bound_kind = const crate::kinds::BOUND_FUNCTION.get(),
        target = const crate::bound::TARGET_AT,
        bound = sym bound_site,
        realm = const fun::REALM,
        current = const layout::CX_REALM,
        same = sym call_site,
        placed = sym placed_site,
        other = sym other_site,
    )
}

/// A call whose callee has no push word ([`call_site`]), with the state of the site as it was: the
/// receiver goes to its slot in the new frame, and [`call_placed`] makes the call or says how it goes on
/// ([`Target`]).
///
/// # Safety
/// As [`call_site`], with every register as it was at its start.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn placed_site() {
    core::arch::naked_asm!(
        ".cfi_startproc",
        "stp x29, x30, [sp, #-48]!",
        ".cfi_def_cfa_offset 48",
        ".cfi_offset x29, -48",
        ".cfi_offset x30, -40",
        "mov x29, sp",
        "stur x0, [x10, #-72]",
        "orr x2, x2, x3, lsl #32",
        "stp x2, x10, [sp, #16]",
        "str x13, [sp, #32]",
        "add x3, x30, #{resume}",
        "mov x0, x28",
        "mov x1, x26",
        "mov x4, x10",
        "mov x5, x13",
        "bl {placed}",
        "1:",
        "cbnz x0, 2f",
        // The result, with the state of a way back.
        "mov x0, x1",
        "ldur x15, [x26, #-32]",
        "eor x15, x15, #{native}",
        ".cfi_remember_state",
        "ldp x29, x30, [sp], #48",
        ".cfi_def_cfa_offset 0",
        ".cfi_restore x29",
        ".cfi_restore x30",
        "ret",
        ".cfi_restore_state",
        "2:",
        "cmp x0, #{again}",
        "b.lo 3f",
        "b.eq 4f",
        "mov x16, x0",
        "mov x11, x1",
        "ldr x9, [x28, #{out_pc}]",
        "ldr x26, [x28, #{out_fp}]",
        "ldr x0, [x28, #{out_acc}]",
        ".cfi_remember_state",
        "ldp x29, x30, [sp], #48",
        ".cfi_def_cfa_offset 0",
        ".cfi_restore x29",
        ".cfi_restore x30",
        "b {into}",
        ".cfi_restore_state",
        "3:",
        "ldr x3, [sp, #8]",
        "ldp x2, x4, [sp, #16]",
        "ldr x5, [sp, #32]",
        "add x3, x3, #{resume}",
        "mov x0, x28",
        "mov x1, x26",
        "bl {host}",
        "b 1b",
        "4:",
        "mov x13, x1",
        "ldr x10, [x28, #{out_fp}]",
        "ldp x0, x2, [x10, #-72]",
        "lsr x3, x2, #32",
        "mov w2, w2",
        "ldp x29, x30, [sp], #48",
        ".cfi_def_cfa_offset 0",
        ".cfi_restore x29",
        ".cfi_restore x30",
        "b {site}",
        ".cfi_endproc",
        resume = const RESUME,
        native = const NATIVE_BIT,
        again = const Target::AGAIN,
        out_pc = const layout::CX_OUT_PC,
        out_fp = const layout::CX_OUT_FP,
        out_acc = const layout::CX_OUT_ACC,
        into = sym into_text,
        placed = sym call_placed,
        host = sym host_placed,
        site = sym call_site,
    )
}

/// A call whose callee has no push word ([`call_site`]), with the state of the site as it was: the
/// receiver goes to its slot in the new frame, and [`call_placed`] makes the call or says how it goes on
/// ([`Target`]).
///
/// # Safety
/// As [`call_site`], with every register as it was at its start.
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
#[unsafe(export_name = "ep9_t1_placed_site")]
pub(crate) unsafe extern "sysv64" fn placed_site() {
    core::arch::naked_asm!(
        #[cfg(not(windows))]
        ".cfi_startproc",
        #[cfg(windows)]
        ".seh_proc ep9_t1_placed_site",
        "push rbp",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 16
         .cfi_offset rbp, -16",
        #[cfg(windows)]
        ".seh_pushreg rbp",
        "sub rsp, 32",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 48",
        #[cfg(windows)]
        ".seh_stackalloc 32
         .seh_endprologue",
        "mov qword ptr [r8 - 72], rax",
        // The offset with no mark byte, and the limit above it.
        "and edx, 0xffffff",
        "shl rcx, 32",
        "or rdx, rcx",
        "mov qword ptr [rsp], rdx",
        "mov qword ptr [rsp + 8], r8",
        "mov qword ptr [rsp + 16], rsi",
        "mov rcx, qword ptr [rsp + 40]",
        "add rcx, {resume}",
        "mov r9, rsi",
        "mov rdi, r15",
        "mov rsi, r13",
        "call {placed}",
        "2:",
        "test rax, rax",
        "jne 3f",
        // The result, with the state of a way back.
        "mov rax, rdx",
        "mov r9, qword ptr [r13 - 32]",
        "btr r9, {native}",
        "mov r14, qword ptr [r9 + {vector}]",
        #[cfg(not(windows))]
        ".cfi_remember_state",
        "add rsp, 32",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 16",
        "pop rbp",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 8
         .cfi_restore rbp",
        "ret",
        #[cfg(not(windows))]
        ".cfi_restore_state",
        "3:",
        "cmp rax, {again}",
        "jb 4f",
        "je 5f",
        "mov r11, rax",
        "mov r9, rdx",
        "mov r10, qword ptr [r15 + {out_pc}]",
        "mov r13, qword ptr [r15 + {out_fp}]",
        "mov rax, qword ptr [r15 + {out_acc}]",
        #[cfg(not(windows))]
        ".cfi_remember_state",
        "add rsp, 32",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 16",
        "pop rbp",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 8
         .cfi_restore rbp",
        // The return address goes: the frames of the callee come back to it by R.
        "pop rcx",
        #[cfg(not(windows))]
        ".cfi_def_cfa rbp, 16
         .cfi_offset rbp, -16
         .cfi_offset r13, -24
         .cfi_offset r14, -32
         .cfi_offset r15, -40",
        "jmp r11",
        #[cfg(not(windows))]
        ".cfi_restore_state",
        "4:",
        "mov rdx, qword ptr [rsp]",
        "mov r8, qword ptr [rsp + 8]",
        "mov r9, qword ptr [rsp + 16]",
        "mov rcx, qword ptr [rsp + 40]",
        "add rcx, {resume}",
        "mov rdi, r15",
        "mov rsi, r13",
        "call {host}",
        "jmp 2b",
        "5:",
        "mov rsi, rdx",
        "mov r8, qword ptr [r15 + {out_fp}]",
        "mov rax, qword ptr [r8 - 72]",
        "mov rdx, qword ptr [r8 - 64]",
        "mov rcx, rdx",
        "shr rcx, 32",
        "mov edx, edx",
        "add rsp, 32",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 16",
        "pop rbp",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 8
         .cfi_restore rbp",
        "jmp {site}",
        #[cfg(not(windows))]
        ".cfi_endproc",
        #[cfg(windows)]
        ".seh_endproc",
        resume = const RESUME,
        native = const NATIVE_BIT.trailing_zeros(),
        vector = const core::mem::offset_of!(FunctionInfo, vector),
        again = const Target::AGAIN,
        out_pc = const layout::CX_OUT_PC,
        out_fp = const layout::CX_OUT_FP,
        out_acc = const layout::CX_OUT_ACC,
        placed = sym call_placed,
        host = sym host_placed,
        site = sym call_site,
    )
}

/// Defines the part of a site that `to`, a Rust function, does: it gets the isolate, the frame, the offset and
/// `resume` (1 marker length past R), then what `args` puts into the registers of the other arguments. `first`
/// comes before `resume` takes the register of the limit.
#[cfg(target_arch = "aarch64")]
macro_rules! rust_site {
    ($(#[$m:meta])* $v:vis fn $name:ident($symbol:literal), first = [$($first:literal,)*],
     args = [$($args:literal,)*], to = $to:path,
     $($operands:tt)*) => {
        $(#[$m])*
        #[unsafe(naked)]
        $v unsafe extern "C" fn $name() {
            core::arch::naked_asm!(
                ".cfi_startproc",
                $($first,)*
                "add x3, x30, #{resume}",
                "stp x29, x30, [sp, #-16]!",
                ".cfi_def_cfa_offset 16",
                ".cfi_offset x29, -16",
                ".cfi_offset x30, -8",
                "mov x29, sp",
                $($args,)*
                "mov x0, x28",
                "mov x1, x26",
                "bl {to}",
                "ldp x29, x30, [sp], #16",
                ".cfi_def_cfa_offset 0",
                ".cfi_restore x29",
                ".cfi_restore x30",
                "cbnz x0, 2f",
                // The result, with the state of a way back.
                "mov x0, x1",
                "ldur x15, [x26, #-32]",
                "eor x15, x15, #{native}",
                "ret",
                "2:",
                "mov x16, x0",
                "mov x11, x1",
                "ldr x9, [x28, #{out_pc}]",
                "ldr x26, [x28, #{out_fp}]",
                "ldr x0, [x28, #{out_acc}]",
                "b {into}",
                ".cfi_endproc",
                resume = const RESUME,
                native = const NATIVE_BIT,
                out_pc = const layout::CX_OUT_PC,
                out_fp = const layout::CX_OUT_FP,
                out_acc = const layout::CX_OUT_ACC,
                into = sym into_text,
                to = sym $to,
                $($operands)*
            )
        }
    };
}

/// As the `rust_site` of aarch64; `symbol` is the name for the unwind data.
#[cfg(target_arch = "x86_64")]
macro_rules! rust_site {
    ($(#[$m:meta])* $v:vis fn $name:ident($symbol:literal), first = [$($first:literal,)*],
     args = [$($args:literal,)*], to = $to:path,
     $($operands:tt)*) => {
        $(#[$m])*
        #[unsafe(naked)]
        #[unsafe(export_name = $symbol)]
        $v unsafe extern "sysv64" fn $name() {
            core::arch::naked_asm!(
                #[cfg(not(windows))]
                ".cfi_startproc",
                #[cfg(windows)]
                concat!(".seh_proc ", $symbol),
                "push rbp",
                #[cfg(not(windows))]
                ".cfi_def_cfa_offset 16
                 .cfi_offset rbp, -16",
                #[cfg(windows)]
                ".seh_pushreg rbp
                 .seh_endprologue",
                // The offset with no mark byte.
                "and edx, 0xffffff",
                $($first,)*
                "mov rcx, qword ptr [rsp + 8]",
                "add rcx, {resume}",
                $($args,)*
                "mov rdi, r15",
                "mov rsi, r13",
                "call {to}",
                "test rax, rax",
                "jne 2f",
                // The result, with the state of a way back.
                "mov rax, rdx",
                "mov r9, qword ptr [r13 - 32]",
                "btr r9, {native}",
                "mov r14, qword ptr [r9 + {vector}]",
                #[cfg(not(windows))]
                ".cfi_remember_state",
                "pop rbp",
                #[cfg(not(windows))]
                ".cfi_def_cfa_offset 8
                 .cfi_restore rbp",
                "ret",
                #[cfg(not(windows))]
                ".cfi_restore_state",
                "2:",
                "mov r11, rax",
                "mov r9, rdx",
                "mov r10, qword ptr [r15 + {out_pc}]",
                "mov r13, qword ptr [r15 + {out_fp}]",
                "mov rax, qword ptr [r15 + {out_acc}]",
                "pop rbp",
                #[cfg(not(windows))]
                ".cfi_def_cfa_offset 8
                 .cfi_restore rbp",
                // The return address goes: the frames of the callee come back to it by R.
                "pop rcx",
                #[cfg(not(windows))]
                ".cfi_def_cfa rbp, 16
                 .cfi_offset rbp, -16
                 .cfi_offset r13, -24
                 .cfi_offset r14, -32
                 .cfi_offset r15, -40",
                "jmp r11",
                #[cfg(not(windows))]
                ".cfi_endproc",
                #[cfg(windows)]
                ".seh_endproc",
                resume = const RESUME,
                native = const NATIVE_BIT.trailing_zeros(),
                vector = const core::mem::offset_of!(FunctionInfo, vector),
                out_pc = const layout::CX_OUT_PC,
                out_fp = const layout::CX_OUT_FP,
                out_acc = const layout::CX_OUT_ACC,
                to = sym $to,
                $($operands)*
            )
        }
    };
}

rust_site! {
    /// A call that [`call_site`] leaves to entry 22 ([`call_other`]). The arguments that the site wrote above
    /// the top frame are dead.
    ///
    /// # Safety
    /// As [`call_site`], with the isolate, the frame pointer and the offset as they were.
    fn other_site("ep9_t1_other_site"), first = [], args = [], to = call_other,
}

#[cfg(target_arch = "aarch64")]
rust_site! {
    /// Entry 32: the named access at the offset of the site, or the initializer of the fields
    /// of a class, that is no field of its receiver ([`access_other`]). As [`call_site`], it goes on in a
    /// callee, in T0, or with the result at the return address.
    ///
    /// # Safety
    /// The call of a site in form T text, as [`call_site`]: T1 is the case that the site has for the receiver
    /// T2 (a handler cell), 0 for none, or the getter that the text found for it (a FUNCTION cell plus 1), and
    /// the accumulator is the one of the instruction.
    pub(crate) fn access_site("ep9_t1_access_site"), first = [],
    args = ["str x0, [x28, #{out_acc}]", "mov x4, x10", "mov x5, x11",], to = access_other,
}

#[cfg(target_arch = "x86_64")]
rust_site! {
    /// Entry 32: the named access at the offset of the site, or the initializer of the fields
    /// of a class, that is no field of its receiver ([`access_other`]). As [`call_site`], it goes on in a
    /// callee, in T0, or with the result at the return address.
    ///
    /// # Safety
    /// The call of a site in form T text, as [`call_site`]: T1 is the case that the site has for the receiver
    /// T2 (a handler cell), 0 for none, or the getter that the text found for it (a FUNCTION cell plus 1), and
    /// the accumulator is the one of the instruction.
    // (T1 and T2 are the registers of the arguments.)
    pub(crate) fn access_site("ep9_t1_access_site"), first = [],
    args = ["mov qword ptr [r15 + {out_acc}], rax",], to = access_other,
}

/// The way of [`access_text`] for a getter that has no frame in most cases: a host function with a leaf form, or a
/// getter that only reads a field ([`read_getter`]). Else entry 32 with the getter.
///
/// # Safety
/// As [`access_site`], with the getter (a FUNCTION that the case of the site names) in T3 and the receiver, an
/// object, in the accumulator.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn getter_site() {
    core::arch::naked_asm!(
        ".cfi_startproc",
        "stp x29, x30, [sp, #-48]!",
        ".cfi_def_cfa_offset 48",
        ".cfi_offset x29, -48",
        ".cfi_offset x30, -40",
        "mov x29, sp",
        "stp x2, x13, [sp, #16]",
        "str x0, [sp, #32]",
        "mov x4, x0",
        "mov x3, x13",
        "mov x1, x26",
        "mov x0, x28",
        "bl {read}",
        "ldp x2, x10, [sp, #16]",
        "ldr x11, [sp, #32]",
        "ldp x29, x30, [sp], #48",
        ".cfi_def_cfa_offset 0",
        ".cfi_restore x29",
        ".cfi_restore x30",
        "cbz x0, 2f",
        // The state of a way back.
        "ldur x15, [x26, #-32]",
        "eor x15, x15, #{native}",
        "ret",
        "2:",
        "add x10, x10, #1",
        "b {access}",
        ".cfi_endproc",
        native = const NATIVE_BIT,
        read = sym read_getter,
        access = sym access_site,
    )
}

/// The way of [`access_text`] for a getter that has no frame in most cases: a host function with a leaf form, or a
/// getter that only reads a field ([`read_getter`]). Else entry 32 with the getter.
///
/// # Safety
/// As [`access_site`], with the getter (a FUNCTION that the case of the site names) in T3 and the receiver, an
/// object, in the accumulator.
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
#[unsafe(export_name = "ep9_t1_getter_site")]
unsafe extern "sysv64" fn getter_site() {
    core::arch::naked_asm!(
        #[cfg(not(windows))]
        ".cfi_startproc",
        #[cfg(windows)]
        ".seh_proc ep9_t1_getter_site",
        "push rbp",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 16
         .cfi_offset rbp, -16",
        #[cfg(windows)]
        ".seh_pushreg rbp",
        "sub rsp, 32",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 48",
        #[cfg(windows)]
        ".seh_stackalloc 32
         .seh_endprologue",
        "mov qword ptr [rsp], rdx",
        "mov qword ptr [rsp + 8], rsi",
        "mov qword ptr [rsp + 16], rax",
        // The offset with no mark byte.
        "and edx, 0xffffff",
        "mov rcx, rsi",
        "mov r8, rax",
        "mov rdi, r15",
        "mov rsi, r13",
        "call {read}",
        "test rax, rax",
        "je 2f",
        // The state of a way back.
        "mov r9, qword ptr [r13 - 32]",
        "btr r9, {native}",
        "mov r14, qword ptr [r9 + {vector}]",
        #[cfg(not(windows))]
        ".cfi_remember_state",
        "add rsp, 32",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 16",
        "pop rbp",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 8
         .cfi_restore rbp",
        "ret",
        #[cfg(not(windows))]
        ".cfi_restore_state",
        "2:",
        "mov rdx, qword ptr [rsp]",
        "mov r8, qword ptr [rsp + 8]",
        "mov r9, qword ptr [rsp + 16]",
        "inc r8",
        "add rsp, 32",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 16",
        "pop rbp",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 8
         .cfi_restore rbp",
        "jmp {access}",
        #[cfg(not(windows))]
        ".cfi_endproc",
        #[cfg(windows)]
        ".seh_endproc",
        native = const NATIVE_BIT.trailing_zeros(),
        vector = const core::mem::offset_of!(FunctionInfo, vector),
        read = sym read_getter,
        access = sym access_site,
    )
}

#[cfg(target_arch = "aarch64")]
rust_site! {
    /// Entry 30: the `Construct` at the offset of the site, for each one that the text of
    /// [`construct_text`] does not make ([`construct_other`]). As [`call_site`], it goes on in the constructor,
    /// in T0, or with the result at the return address.
    ///
    /// # Safety
    /// The call of a site in form T text, as [`call_site`]: T3 is the callee register, the accumulator
    /// new.target, T0 the word index of the Call slot of the site in the vector of its function, the limit the
    /// argument count, and T1 = fp + 8 * (registers + STUB_SLOTS + argc + 1 + HEADER), with the arguments below
    /// it.
    pub(crate) fn construct_site("ep9_t1_construct_site"), first = ["orr x2, x2, x3, lsl #32",],
    args = ["str x0, [x28, #{out_acc}]", "mov x4, x13", "mov x5, x9",], to = construct_other,
}

#[cfg(target_arch = "x86_64")]
rust_site! {
    /// Entry 30: the `Construct` at the offset of the site, for each one that the text of
    /// [`construct_text`] does not make ([`construct_other`]). As [`call_site`], it goes on in the constructor,
    /// in T0, or with the result at the return address.
    ///
    /// # Safety
    /// The call of a site in form T text, as [`call_site`]: T3 is the callee register, the accumulator
    /// new.target, T0 the word index of the Call slot of the site in the vector of its function, the limit the
    /// argument count, and T1 = fp + 8 * (registers + STUB_SLOTS + argc + 1 + HEADER), with the arguments below
    /// it.
    pub(crate) fn construct_site("ep9_t1_construct_site"), first = ["shl rcx, 32", "or rdx, rcx",],
    args = ["mov qword ptr [r15 + {out_acc}], rax", "mov r8, rsi", "mov r9, r10",], to = construct_other,
}

/// The leave to T0, a target of a site (module docs): the native record of the text goes, and the
/// handler of the first byte at T0 gets `(cx, T0, fp, the accumulator)`.
///
/// # Safety
/// A site jumps here with the state of [`Target`] and the native record of its text on the stack.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn leave_site() {
    core::arch::naked_asm!(
        ".cfi_startproc",
        ".cfi_def_cfa x29, 48",
        ".cfi_offset x29, -48",
        ".cfi_offset x30, -40",
        ".cfi_offset x26, -32",
        ".cfi_offset x27, -24",
        ".cfi_offset x28, -16",
        "mov x3, x0",
        "mov x0, x28",
        "mov x1, x9",
        "mov x2, x26",
        "ldrb w17, [x1]",
        "ldr x16, [x0, x17, lsl #3]",
        "ldr x28, [sp, #32]",
        "ldp x26, x27, [sp, #16]",
        "ldp x29, x30, [sp], #48",
        ".cfi_def_cfa sp, 0",
        ".cfi_restore x26",
        ".cfi_restore x27",
        ".cfi_restore x28",
        ".cfi_restore x29",
        ".cfi_restore x30",
        "br x16",
        ".cfi_endproc",
    )
}

/// The leave to T0, a target of a site (module docs): the native record of the text goes, and the
/// handler of the first byte at T0 gets `(cx, T0, fp, the accumulator)`.
///
/// # Safety
/// A site jumps here with the state of [`Target`] and the native record of its text on the stack.
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
#[unsafe(export_name = "ep9_t1_leave_site")]
unsafe extern "sysv64" fn leave_site() {
    core::arch::naked_asm!(
        #[cfg(not(windows))]
        ".cfi_startproc
         .cfi_def_cfa rbp, 16
         .cfi_offset rbp, -16
         .cfi_offset r13, -24
         .cfi_offset r14, -32
         .cfi_offset r15, -40",
        #[cfg(windows)]
        ".seh_proc ep9_t1_leave_site
         .seh_pushreg rbp
         .seh_pushreg r13
         .seh_pushreg r14
         .seh_pushreg r15
         .seh_stackalloc 8
         .seh_endprologue",
        "mov rcx, rax",
        "mov rdi, r15",
        "mov rsi, r10",
        "mov rdx, r13",
        "movzx eax, byte ptr [rsi]",
        "mov rax, qword ptr [rdi + 8*rax]",
        "add rsp, 8",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop rbp",
        #[cfg(not(windows))]
        ".cfi_def_cfa rsp, 8
         .cfi_restore rbp
         .cfi_restore r13
         .cfi_restore r14
         .cfi_restore r15",
        // `jmp rax` with REX.W: the form that the Win64 unwinder takes as the end of an epilogue.
        ".byte 0x48, 0xff, 0xe0",
        #[cfg(not(windows))]
        ".cfi_endproc",
        #[cfg(windows)]
        ".seh_endproc",
    )
}

/// The handler of stub 0xFB in each isolate ([`way_in`]): T0 returns to the frame `fp` of T1 text,
/// whose return pc is the marker R. It gets the handler arguments `(cx, R, fp, acc)`: the native record of T1
/// text, as `enter_record_t` of the text pushes it, then the return to the site with the registers of a way
/// back.
///
/// The jump is a `ret`, as the site came with a call: the CPU then knows the target.
///
/// # Safety
/// As the handler `resume_native`.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn resume_site() {
    core::arch::naked_asm!(
        ".cfi_startproc",
        "stp x29, x30, [sp, #-48]!",
        ".cfi_def_cfa_offset 48",
        ".cfi_offset x29, -48",
        ".cfi_offset x30, -40",
        "mov x29, sp",
        "stp x26, x27, [sp, #16]",
        ".cfi_offset x26, -32",
        ".cfi_offset x27, -24",
        "str x28, [sp, #32]",
        ".cfi_offset x28, -16",
        "mov x28, x0",
        "mov x26, x2",
        "mov x0, x3",
        "ldur x15, [x26, #-32]",
        "eor x15, x15, #{native}",
        "ret x1",
        ".cfi_endproc",
        native = const {
            assert!(layout::SITE_MARK == 0);
            NATIVE_BIT
        },
    )
}

/// The handler of stub 0xFB in each isolate ([`way_in`]): T0 returns to the frame `fp` of T1 text,
/// whose return pc is the marker R. It gets the handler arguments `(cx, R, fp, acc)`: the native record of T1
/// text, as `enter_record_t` of the text pushes it, then the return to the site with the registers of a way
/// back.
///
/// The jump is a `ret`, as the site came with a call: the CPU then knows the target.
///
/// # Safety
/// As the handler `resume_native`.
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
#[unsafe(export_name = "ep9_t1_resume_site")]
pub(crate) unsafe extern "sysv64" fn resume_site() {
    core::arch::naked_asm!(
        #[cfg(not(windows))]
        ".cfi_startproc",
        #[cfg(windows)]
        ".seh_proc ep9_t1_resume_site",
        "push rbp",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 16
         .cfi_offset rbp, -16",
        #[cfg(windows)]
        ".seh_pushreg rbp",
        "mov rbp, rsp",
        "push r13",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 24
         .cfi_offset r13, -24",
        #[cfg(windows)]
        ".seh_pushreg r13",
        "push r14",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 32
         .cfi_offset r14, -32",
        #[cfg(windows)]
        ".seh_pushreg r14",
        "push r15",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 40
         .cfi_offset r15, -40",
        #[cfg(windows)]
        ".seh_pushreg r15",
        "sub rsp, 8",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 48",
        #[cfg(windows)]
        ".seh_stackalloc 8
         .seh_endprologue",
        "mov r15, rdi",
        "mov r13, rdx",
        "mov rax, rcx",
        "mov r9, qword ptr [r13 - 32]",
        "btr r9, {native}",
        "mov r14, qword ptr [r9 + {vector}]",
        "add rsi, {mark}",
        "push rsi",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 56",
        "ret",
        #[cfg(not(windows))]
        ".cfi_endproc",
        #[cfg(windows)]
        ".seh_endproc",
        native = const NATIVE_BIT.trailing_zeros(),
        vector = const core::mem::offset_of!(FunctionInfo, vector),
        mark = const layout::SITE_MARK,
    )
}

/// The address of [`resume_site`].
#[cfg(test)]
pub(crate) fn resume_address() -> usize {
    resume_site as *const () as usize
}

/// The address of [`other_site`].
#[cfg(test)]
pub(crate) fn other_address() -> usize {
    other_site as *const () as usize
}

/// The word that the assembly reads for the leave to T0 gets the address `to`; its old value.
#[cfg(test)]
pub(crate) fn set_leave_word(cx: &mut Cx, to: usize) -> usize {
    let i = (layout::CX_LEAVE_SITE - layout::CX_RT_INLINE) / size_of::<usize>();
    core::mem::replace(&mut cx.tier.rt_inline[i], to)
}

/// The texts of [`site_text`] read the stack limit of `cx` again.
#[cfg(test)]
pub(crate) fn set_site_limit(cx: &mut Cx) {
    if cx.tier.rt_inline[LIMIT_WORD] != 0 {
        cx.tier.rt_inline[LIMIT_WORD] = cx.stack_limit.addr();
    }
}

#[cfg(test)]
thread_local! {
    /// The calls of a site that entry 22 made on this thread ([`call_other`]).
    pub(crate) static OTHER_CALLS: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}

/// The pure leaf stubs of this file (no stack move, no SEH record; the Win64 leaf rule holds at
/// every instruction, including with `tier-stats`): [`call_site`], [`bound_site`] and
/// [`call_site_realms`].
#[cfg(all(test, windows))]
pub(crate) fn leaf_stubs() -> [(&'static str, usize); 3] {
    [
        ("call_site", call_site as *const () as usize),
        ("bound_site", bound_site as *const () as usize),
        ("call_site_realms", call_site_realms as *const () as usize),
    ]
}

/// The functions above that move the native stack: [`placed_site`], [`other_site`], [`access_site`],
/// [`construct_site`], [`getter_site`], [`leave_site`] and [`resume_site`].
#[cfg(all(test, windows))]
pub(crate) fn stack_users() -> [usize; 7] {
    [
        placed_site as *const () as usize,
        other_site as *const () as usize,
        access_site as *const () as usize,
        construct_site as *const () as usize,
        getter_site as *const () as usize,
        leave_site as *const () as usize,
        resume_site as *const () as usize,
    ]
}

/// The assembly of this file, with the names for a failed test.
#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
pub(crate) fn pieces() -> Vec<(&'static str, usize)> {
    vec![
        ("call_site", call_site as *const () as usize),
        ("bound_site", bound_site as *const () as usize),
        ("call_site_realms", call_site_realms as *const () as usize),
        ("placed_site", placed_site as *const () as usize),
        ("other_site", other_site as *const () as usize),
        ("access_site", access_site as *const () as usize),
        ("getter_site", getter_site as *const () as usize),
        ("construct_site", construct_site as *const () as usize),
        ("leave_site", leave_site as *const () as usize),
        ("resume_site", resume_site as *const () as usize),
        #[cfg(target_arch = "aarch64")]
        ("enter_far", enter_far as *const () as usize),
        #[cfg(target_arch = "aarch64")]
        ("into_text", into_text as *const () as usize),
    ]
}

/// The isolate of `cx` gets a second realm: from now on entry 26 and the texts test the realm of a callee
/// ([`LIMIT_WORD`]). [`placed_site`] always does. Before the first function of the new realm.
pub(crate) fn more_realms(cx: &mut Cx) {
    cx.rt().look.more_realms();
    let to = match cx.rt().exec.get().jumps() {
        Some(jumps) => jumps.realms(),
        None => cx.tier.rt_inline[crate::tier::REALMS_WORD],
    };
    cx.tier.rt_inline[(layout::RT_CALL_SITE - layout::RT_POLL) / size_of::<usize>()] = to;
    cx.tier.rt_inline[LIMIT_WORD] = 0;
}

/// The addresses in the 2 words before the exit of `tier::FarJumps`: [`call_site_realms`] and [`leave_site`].
pub(crate) fn site_words() -> [usize; 2] {
    [
        call_site_realms as *const () as usize,
        leave_site as *const () as usize,
    ]
}

/// The handler of stub 0xFD in an isolate with `tier::FarJumps` (`native::enter_target`): T1 code of form T
/// starts through [`into_text`]. Every other state is for the usual handler: code that ended, unit code.
///
/// # Safety
/// As the handler `enter_native`.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn enter_far() {
    core::arch::naked_asm!(
        ".cfi_startproc",
        "ldur x16, [x2, #-32]",
        "eor x16, x16, #{native}",
        // The kind byte and the form byte of the slot.
        "ldrh w17, [x16, #{kind}]",
        "cmp w17, #{threaded}",
        "b.ne 1f",
        "ldr x16, [x16, #{entry}]",
        "b {jump}",
        "1:",
        "ldr x16, [x0, #{usual}]",
        "br x16",
        ".cfi_endproc",
        native = const NATIVE_BIT,
        kind = const layout::FI_SLOT_KIND,
        threaded = const {
            assert!(layout::FI_SLOT_FORM == layout::FI_SLOT_KIND + 1);
            (layout::SLOT_FORM_THREADED as u16) << 8 | crate::dispatch::DispatchKind::Baseline as u16
        },
        entry = const layout::FI_SLOT_ENTRY,
        usual = const layout::CX_RT_INLINE + 8 * crate::tier::ENTER_WORD,
        jump = sym into_text,
    )
}

/// The 1 jump of this file into T1 text: with `tier::FarJumps` the CPU has room for few of them.
///
/// # Safety
/// Only the assembly of this file goes here, with the address in x16.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn into_text() {
    core::arch::naked_asm!(".cfi_startproc", "br x16", ".cfi_endproc")
}

/// The ways from T0 into T1 text in the new isolate of `cx`: a return comes to [`resume_site`], and with
/// `tier::FarJumps` a call goes through `enter_far`. And the words of the texts of a site.
pub(crate) fn way_in(cx: &mut Cx) {
    use crate::interp::{Handler, OP_RESUME_NATIVE};
    // SAFETY: function pointers of the same size; the function takes the arguments of a handler in the
    // registers of the `sysv64` or the `C` ABI, as each handler does.
    cx.table[OP_RESUME_NATIVE as usize] =
        unsafe { core::mem::transmute::<layout::RtSite, Handler>(resume_site) };
    #[cfg(target_arch = "aarch64")]
    if cx.rt().exec.get().jumps().is_some() {
        use crate::interp::OP_ENTER_NATIVE;
        cx.tier.rt_inline[crate::tier::ENTER_WORD] = cx.table[OP_ENTER_NATIVE as usize] as usize;
        // SAFETY: as above.
        cx.table[OP_ENTER_NATIVE as usize] =
            unsafe { core::mem::transmute::<layout::RtSite, Handler>(enter_far) };
    }
    for (i, word) in text_words(cx) {
        cx.tier.rt_inline[i] = word;
    }
}

/// The words of `CxWords::rt_inline` for the texts of a site in an isolate with 1 realm: each index, and its word.
pub(crate) fn text_words(cx: &Cx) -> [(usize, usize); 5] {
    let native = |p: *const u8| crate::frame::native_of(p) as usize;
    let rt = cx.rt();
    [
        (LIMIT_WORD, cx.stack_limit.addr()),
        (SHAPES_WORD, rt.first_shapes.address()),
        (
            STUB_INFO_WORD,
            native(core::ptr::from_ref(&*rt.construct_stub).cast()),
        ),
        (
            STUB_RETURN_WORD,
            native(crate::interp::CONSTRUCT_RETURN_STUB.as_ptr()),
        ),
        (GETTER_WORD, getter_site as *const () as usize),
    ]
}

/// The text of [`leave_site`] without the `br x16` at its end. No word of it depends on its place, so a copy of
/// it runs (`tier::FarJumps`). Only aarch64 has such a copy.
pub(crate) fn far_text() -> &'static [u32] {
    #[cfg(target_arch = "aarch64")]
    // SAFETY: the text of a naked function: whole words up to its one `br x16`, mapped for ever.
    unsafe {
        let text = leave_site as *const u32;
        let len = (0..).take_while(|&i| *text.add(i) != 0xd61f_0200).count();
        core::slice::from_raw_parts(text, len)
    }
    #[cfg(not(target_arch = "aarch64"))]
    &[]
}

/// Defines functions with the ABI of the runtime table that the assembly above calls.
macro_rules! site_fns {
    ($($(#[$m:meta])* unsafe fn $name:ident($($a:ident: $t:ty),* $(,)?) $(-> $r:ty)? $body:block)*) => {$(
        $(#[$m])*
        #[cfg(target_arch = "x86_64")]
        unsafe extern "sysv64" fn $name($($a: $t),*) $(-> $r)? $body
        $(#[$m])*
        #[cfg(not(target_arch = "x86_64"))]
        unsafe extern "C" fn $name($($a: $t),*) $(-> $r)? $body
    )*};
}

site_fns! {
    /// The call of a callee with no push word: the arguments and the receiver are in the frame at `nfp`,
    /// which is the one of a host function with these arguments.
    ///
    /// ```text
    ///   a host function  --> its leaf form ([`leaf_placed`]), else the host call ([`host_placed`])
    ///   `f.call(this, ..)`, `f.apply(this, list)` --> the call of `f` ([`forward_placed`])
    ///   a bound function  --> the frame of its target, or its host call ([`bound_placed`])
    ///   else, and for each test that fails before the first step --> [`call_other`]
    /// ```
    ///
    /// The kind of the callee comes first, so a call that entry 22 makes does not pay the tests of another one.
    ///
    /// It saves no register.
    ///
    /// # Safety
    /// As [`call_other`], with `limit(argc)` in the upper half of `at`; `nfp` is the place that the
    /// site gave to a frame with `argc` arguments, whose receiver and arguments are written, and `callee`
    /// is the callee register.
    unsafe fn call_placed(
        cx: *mut NativeCx,
        fp: *mut u64,
        at: u64,
        resume: u64,
        nfp: *mut u64,
        callee: u64
    ) -> Target {
        if !object::is_function(callee) {
            if crate::kinds::is_bound(callee) {
                // SAFETY: caller contract.
                return unsafe { bound_placed(cx, fp, at, resume, nfp, callee) };
            }
            native::count_call_frame(CallFrame::NotFunction);
            // SAFETY: caller contract.
            return unsafe { call_other(cx, fp, at, resume) };
        }
        native::count_call_frame(CallFrame::Slot);
        let fi = object::function_info(callee);
        let key = fi.leaf_key;
        if fi.host.is_none() || key == leaf::CONSTRUCT {
            // A class constructor, a callee with no vector, .. ; `Reflect.construct` may push a frame.
            // SAFETY: caller contract.
            return unsafe { call_other(cx, fp, at, resume) };
        }
        if key == leaf::FORWARD {
            // SAFETY: caller contract.
            return unsafe { forward_placed(cx, fp, at, resume, nfp, callee) };
        }
        // SAFETY: caller contract: `cx` came from `&mut Cx`, whose borrow is not used while native code
        // runs. The borrow ends here.
        let (quiet, same_realm) = unsafe {
            let cx = &*cx.cast::<Cx>();
            (quiet(cx), object::function_realm(callee) == cx.realm)
        };
        if quiet && same_realm {
            if let Some(form) = fi.leaf {
                let argc = argc_of(at);
                // SAFETY: caller contract, and the tests above; the key says what `form` is for.
                unsafe {
                    if argc <= 2 && key == leaf::key(argc) {
                        return leaf_placed::<false, false>(cx, fp, at, nfp, callee, form);
                    }
                    if argc <= 2 && key == leaf::key(argc) | leaf::GC_BIT {
                        return leaf_placed::<true, false>(cx, fp, at, nfp, callee, form);
                    }
                    if argc <= 2 && key == leaf::ANY {
                        return leaf_placed::<true, true>(cx, fp, at, nfp, callee, form);
                    }
                    if (argc == 1 && key == leaf::DATA1) || (argc == 2 && key == leaf::DATA2) {
                        return leaf_placed_data(cx, fp, at, nfp, callee, form);
                    }
                    if argc <= leaf::MOST_LISTED as u32 && key == leaf::LIST {
                        return leaf_placed_list(cx, fp, at, nfp, form);
                    }
                }
            }
            // SAFETY: caller contract, and the tests above.
            return unsafe { host_placed(cx, fp, at, resume, nfp, callee) };
        }
        // SAFETY: caller contract.
        unsafe { call_other(cx, fp, at, resume) }
    }

    /// Every other call of a site: entry 22 makes it, from the operands of its instruction.
    ///
    /// # Safety
    /// The [`RuntimeTable`](layout::RuntimeTable) contract for `(cx, fp, off)`, where `off` is the lower
    /// half of `at`, for a `Call*` instruction with no spread at `off`; `resume` is 1 marker length past R of its site.
    unsafe fn call_other(cx: *mut NativeCx, fp: *mut u64, at: u64, resume: u64) -> Target {
        #[cfg(test)]
        OTHER_CALLS.with(|n| n.set(n.get() + 1));
        // SAFETY: caller contract.
        let acc = unsafe { native::rt_call_lean(cx, fp, at as u32, resume) };
        if acc != 0 {
            return Target::next(acc);
        }
        // SAFETY: a step result 0 of entry 22: `Cx::out_pc` and `Cx::out_fp` are a T0 state. As in
        // `call_placed` for `cx`.
        unsafe { Target::state(&*cx.cast::<Cx>()) }
    }

    /// The value of the getter `f` for the object `o`, for [`getter_site`]: the answer of its leaf form, or the
    /// field that it reads, as T0 does (`slow::property::get_cached`, `accessor::direct_read`). 0: nothing
    /// changed, and it needs a call. No JS and no allocation: not a GC point.
    ///
    /// # Safety
    /// The contract of `native::rt_access_frame_any` for a getter.
    unsafe fn read_getter(cx: *mut NativeCx, fp: *mut u64, off: u32, f: u64, o: u64) -> u64 {
        // SAFETY: caller contract, as in `call_placed`.
        let cx = unsafe { &mut *cx.cast::<Cx>() };
        // SAFETY: caller contract.
        unsafe { native::read_getter(cx, fp, off, f, o) }
    }

    /// The access that entry 32 ([`access_site`]) makes: `native::rt_access_frame` for a case `h` of the
    /// receiver `o`, `native::rt_access_push` with none, `native::rt_access_frame_any` for a getter (`h` less 1).
    /// A frame that one of them pushed gets the return pc of the site here, before anything can walk it.
    ///
    /// # Safety
    /// The contract of `native::rt_access_frame` for `(cx, fp, off, h, o)`, with the accumulator in
    /// `Cx::out_acc` and `h` = 0 for no case; `resume` is 1 marker length past the marker R of the site.
    unsafe fn access_other(
        cx: *mut NativeCx,
        fp: *mut u64,
        off: u64,
        resume: u64,
        h: u64,
        o: u64
    ) -> Target {
        let native_cx = cx;
        let off = off as u32;
        // SAFETY: caller contract, as in `call_placed`; the borrow ends here.
        let acc = unsafe { (*cx.cast::<Cx>()).tier.out_acc };
        // SAFETY: caller contract.
        let r = unsafe {
            if h == 0 {
                native::rt_access_push(native_cx, fp, off, acc)
            } else if h & 1 != 0 {
                // A handler cell has no bit 0.
                native::rt_access_frame_any(native_cx, fp, off, acc, h - 1, o)
            } else {
                native::rt_access_frame(native_cx, fp, off, acc, h, o)
            }
        };
        // SAFETY: as above.
        let cx = unsafe { &mut *cx.cast::<Cx>() };
        let entered = r == layout::ACCESS_ENTERED;
        if entered || (r == 0 && cx.tier.out_acc == layout::ACCESS_PUSHED) {
            let marker = core::ptr::with_exposed_provenance::<u8>(resume as usize - MARKER_LEN);
            // SAFETY: the 2 entries left the frame that they pushed on `fp` there.
            unsafe { native::resume_as_return_pc(cx.out_fp, marker) };
            cx.tier.out_acc = UNDEFINED;
            if entered {
                return Target::entry(FrameRef(cx.out_fp).info());
            }
            // SAFETY: `Cx::out_pc` is the start of the callee.
            return unsafe { Target::state(cx) };
        }
        if r == 0 {
            if cx.tier.out_acc == 0 {
                // A throw with no handler in this frame.
                // SAFETY: caller contract, with the exception pending.
                cx.tier.out_acc = unsafe { native::rt_unwind(native_cx, fp, off) };
            }
            // SAFETY: the T0 state of a handler, of the `Exit` stub, or of a debugger.
            return unsafe { Target::state(cx) };
        }
        // The site of a store loads its value again: JS that ran above `fp` wrote its frames there.
        let kept = FrameRef(fp).info().register_count as usize + layout::ACCESS_SLOTS - 1;
        // SAFETY: `fp` is the top frame again, so the slots above its registers are free (`SITE_ROOM`).
        unsafe { *fp.add(kept) = r };
        Target::next(r)
    }

    /// The construct that entry 30 ([`construct_site`]) makes: the 2 frames of `native::construct_frame`, or for
    /// a construct that it does not push the one of entry 22.
    ///
    /// # Safety
    /// The contract of [`call_other`] for a `Construct`, with new.target in `Cx::out_acc`: the lower half of
    /// `at` is its offset and the upper half its argument count, `called` its callee, and `word` the word
    /// index of its Call slot in the vector. The arguments are where [`construct_site`] says.
    unsafe fn construct_other(
        cx: *mut NativeCx,
        fp: *mut u64,
        at: u64,
        resume: u64,
        called: u64,
        word: u64
    ) -> Target {
        let (off, argc) = (at as u32, (at >> 32) as u32);
        // SAFETY: caller contract.
        let code = unsafe { native::construct_frame(cx, fp, off, called, argc, word as u32 / 2) };
        if code == 0 {
            // SAFETY: caller contract: nothing changed.
            return unsafe { call_other(cx, fp, u64::from(off), resume) };
        }
        // SAFETY: caller contract, as in `call_placed`.
        let cx = unsafe { &mut *cx.cast::<Cx>() };
        let stub = fp.wrapping_add(
            FrameRef(fp).info().register_count as usize + crate::construct_ic::STUB_SLOTS,
        );
        let marker = core::ptr::with_exposed_provenance::<u8>(resume as usize - MARKER_LEN);
        // SAFETY: the stub frame that `construct_frame` pushed on `fp`, whose return pc is ours to write.
        unsafe { native::resume_as_return_pc(stub, marker) };
        cx.tier.out_acc = UNDEFINED;
        if code == layout::CALL_FRAME_T0 {
            return Target::leave(cx);
        }
        Target::entry(FrameRef(cx.out_fp).info())
    }

    /// The host call: the steps of `native::rt_call_host`, with the arguments where the host frame has
    /// them. A prefixed call is entry 22's, and so is an embedder's `apply` or `call` (which has no mark
    /// `leaf::FORWARD`) with a FUNCTION.
    ///
    /// # Safety
    /// As [`call_placed`]; `callee` is a host FUNCTION of the current realm, and no poll and no call record
    /// is due. (For a call that names another callee, [`target_placed`], it is the function that runs, and
    /// `at` and `nfp` have its argument count and its frame.)
    unsafe fn host_placed(
        cx: *mut NativeCx,
        fp: *mut u64,
        at: u64,
        resume: u64,
        nfp: *mut u64,
        callee: u64
    ) -> Target {
        let native_cx = cx;
        // SAFETY: caller contract, as in `call_placed`.
        let cx = unsafe { &mut *cx.cast::<Cx>() };
        let fi = object::function_info(callee);
        let pc = FrameRef(fp).info().code.wrapping_add(at as u32 as usize);
        // SAFETY: `pc` is a call instruction of verified code, and `nfp` has its receiver slot (caller
        // contract).
        let (op, this) = unsafe { (*pc, *nfp.offset(slot::RECEIVER)) };
        let size = CALL_SIZE[usize::from(op)];
        let forwards =
            || object::is_function(this) && fi.leaf.is_none() && call::may_forward(cx, callee);
        let (Some(h), false) = (fi.host, size == 0 || forwards()) else {
            // SAFETY: caller contract.
            return unsafe { call_other(native_cx, fp, at, resume) };
        };
        #[cfg(feature = "tier-stats")]
        crate::interp::dsl::count_step(op);
        #[cfg(feature = "ic-stats")]
        if op == ep9_bytecode::Opcode::CallProperty1 as u8 {
            crate::interp::slow::char_code_seam_count(cx, fp, h);
        }
        call::fast_hit!(6);
        let end = pc.wrapping_add(usize::from(size));
        // SAFETY: `fp` is the live top frame, with no scratch area above it, `pc` its call of `callee`,
        // which is of the current realm, `end` the instruction after it, and the arguments are in the host
        // frame (caller contract; a form that gave the call up called nothing that writes above `fp`).
        let r = unsafe { call::run_host_placed(cx, callee, fi, h, this, argc_of(at), fp, pc, end) };
        match r {
            Ok(v) => match crate::debug::after_step(cx, fp, pc, v) {
                // SAFETY: the state of T0 after the call, for a debugger.
                0 => unsafe { Target::state(cx) },
                v => Target::next(v),
            },
            Err(ep9_value::Throw) => {
                core::hint::cold_path();
                let acc = crate::error::unwind(cx, fp, pc);
                let to = (cx.out_fp, cx.out_pc, acc);
                match crate::interp::dsl::step_result(cx, fp, end, to) {
                    // SAFETY: the T0 state of a handler, or of the `Exit` stub.
                    0 => unsafe { Target::state(cx) },
                    acc => Target::next(acc),
                }
            }
        }
    }

    /// The `tier-stats` count of a push of [`call_site`], with the counts of entry 23.
    ///
    /// # Safety
    /// None needed.
    #[cfg(all(feature = "tier-stats", target_arch = "aarch64"))]
    unsafe fn count_site(t0: u32) {
        native::count_call_frame(if t0 != 0 { CallFrame::T0 } else { CallFrame::Direct });
    }
}

/// The leaf form `form` of a host function (`leaf.rs`): the result, or [`Target::HOST`] when it gives
/// the call up, which changes nothing that JS can see. With `GC`, publishes the caller's frame before
/// running `form` and (unless `ANY`) passes the callee's closure data in `a` when `argc == 0`.
///
/// # Safety
/// As [`call_placed`]; `form` matches the argument count (`<= 2`) and `GC` / `ANY`, and for `GC` the
/// callee is of the current realm.
#[inline(never)]
unsafe fn leaf_placed<const GC: bool, const ANY: bool>(
    cx: *mut NativeCx,
    fp: *mut u64,
    at: u64,
    nfp: *mut u64,
    callee: u64,
    form: leaf::LeafFn,
) -> Target {
    // SAFETY: caller contract, as in `call_placed`.
    let cx = unsafe { &mut *cx.cast::<Cx>() };
    let argc = argc_of(at);
    if !leaf_fits(cx, nfp, argc) {
        core::hint::cold_path();
        return Target {
            code: Target::HOST,
            word: 0,
        };
    }
    let pc = FrameRef(fp).info().code.wrapping_add(at as u32 as usize);
    if GC {
        cx.rt().stack().set_fp(fp);
        // SAFETY: the offset slot of the live frame `fp`.
        unsafe { *fp.offset(slot::BYTECODE_OFFSET) = int32_bits(at as i32) };
    }
    // What `leaf::publish` reads: the frame, and 1 byte past the offset that it writes.
    cx.out_fp = fp;
    cx.out_pc = pc.wrapping_add(1);
    // SAFETY: the site wrote argument `i` below `argc`, and the receiver (caller contract).
    let v = unsafe {
        let a = if argc > 0 {
            *nfp.offset(slot::PARAM0)
        } else if GC && !ANY {
            object::function_context(callee)
        } else {
            UNDEFINED
        };
        let b = if argc > 1 {
            *nfp.offset(slot::PARAM0 - 1)
        } else {
            UNDEFINED
        };
        form(cx, *nfp.offset(slot::RECEIVER), a, b)
    };
    leaf_done(pc, v)
}

/// [`leaf_placed`] for a `leaf::DATA1` (`argc == 1`) or `leaf::DATA2` (`argc == 2`) form: publishes
/// the caller's frame and passes the callee's closure data alongside the arguments.
///
/// # Safety
/// As [`leaf_placed`], for a `DATA1` or `DATA2` form of a callee of the current realm.
#[inline(never)]
unsafe fn leaf_placed_data(
    cx: *mut NativeCx,
    fp: *mut u64,
    at: u64,
    nfp: *mut u64,
    callee: u64,
    form: leaf::LeafFn,
) -> Target {
    // SAFETY: caller contract, as in `call_placed`.
    let cx = unsafe { &mut *cx.cast::<Cx>() };
    let argc = argc_of(at);
    if !leaf_fits(cx, nfp, argc) {
        core::hint::cold_path();
        return Target {
            code: Target::HOST,
            word: 0,
        };
    }
    let pc = FrameRef(fp).info().code.wrapping_add(at as u32 as usize);
    cx.rt().stack().set_fp(fp);
    // SAFETY: the offset slot of the live frame `fp`.
    unsafe { *fp.offset(slot::BYTECODE_OFFSET) = int32_bits(at as i32) };
    cx.out_fp = fp;
    cx.out_pc = pc.wrapping_add(1);
    let data = object::function_context(callee);
    // SAFETY: the site wrote `argc` (1 or 2) arguments and the receiver (caller contract).
    let v = unsafe {
        let this = *nfp.offset(slot::RECEIVER);
        if argc == 1 {
            form(cx, this, *nfp.offset(slot::PARAM0), data)
        } else {
            let pair = [*nfp.offset(slot::PARAM0), *nfp.offset(slot::PARAM0 - 1)];
            form(cx, this, pair.as_ptr().expose_provenance() as u64, data)
        }
    };
    leaf_done(pc, v)
}

/// [`leaf_placed`] for a `leaf::LIST` form (`argc <= leaf::MOST_LISTED`): copies the arguments in
/// ascending order, publishes the caller's frame, and calls `leaf::with_list`.
///
/// # Safety
/// As [`leaf_placed`], for a `LIST` form of a callee of the current realm.
#[inline(never)]
unsafe fn leaf_placed_list(
    cx: *mut NativeCx,
    fp: *mut u64,
    at: u64,
    nfp: *mut u64,
    form: leaf::LeafFn,
) -> Target {
    // SAFETY: caller contract, as in `call_placed`.
    let cx = unsafe { &mut *cx.cast::<Cx>() };
    let argc = argc_of(at);
    if !leaf_fits(cx, nfp, argc) {
        core::hint::cold_path();
        return Target {
            code: Target::HOST,
            word: 0,
        };
    }
    let pc = FrameRef(fp).info().code.wrapping_add(at as u32 as usize);
    cx.rt().stack().set_fp(fp);
    // SAFETY: the offset slot of the live frame `fp`.
    unsafe { *fp.offset(slot::BYTECODE_OFFSET) = int32_bits(at as i32) };
    cx.out_fp = fp;
    cx.out_pc = pc.wrapping_add(1);
    let mut args = [UNDEFINED; leaf::MOST_LISTED];
    // SAFETY: the site wrote `argc` (`<= MOST_LISTED`) arguments and the receiver (caller contract).
    let v = unsafe {
        for (i, slot_out) in args.iter_mut().take(argc as usize).enumerate() {
            *slot_out = *nfp.offset(slot::PARAM0 - i as isize);
        }
        leaf::with_list(cx, form, *nfp.offset(slot::RECEIVER), args.as_ptr(), argc)
            .unwrap_or(leaf::DECLINE)
    };
    leaf_done(pc, v)
}

/// Shared epilogue of [`leaf_placed`], [`leaf_placed_data`] and [`leaf_placed_list`].
#[inline(always)]
fn leaf_done(pc: *const u8, v: u64) -> Target {
    if v == leaf::DECLINE {
        core::hint::cold_path();
        return Target {
            code: Target::HOST,
            word: 0,
        };
    }
    #[cfg(feature = "tier-stats")]
    // SAFETY: `pc` is an instruction of verified code (caller contract).
    crate::interp::dsl::count_step(unsafe { *pc });
    #[cfg(not(feature = "tier-stats"))]
    let _ = pc;
    #[cfg(test)]
    call::LEAF_HITS.with(|h| h.set(h.get() + 1));
    call::fast_hit!(39);
    Target::next(v)
}

/// True if neither a poll nor a call record is due at a call, and no isolate has its fast paths off: then
/// a host call needs nothing of entry 22.
#[inline(always)]
fn quiet(cx: &Cx) -> bool {
    cx.budget > 0
        && !crate::profile::call_window_after_unit(cx.budget - 1)
        && !call::any_fast_paths_off()
}

/// The 2 stack tests of the host call (`call::leaf_stack_fits`) for `argc` arguments in the frame `nfp`.
#[inline(always)]
fn leaf_fits(cx: &Cx, nfp: *mut u64, argc: u32) -> bool {
    call::leaf_stack_fits(cx, nfp.wrapping_sub(argc as usize + 1 + HEADER), argc)
}

/// Whether [`target_placed`] may run the function of `fi`: a host function that is none of the 3 that call
/// or make another one.
#[inline(always)]
fn runs_placed(fi: &FunctionInfo) -> bool {
    fi.host.is_some() && fi.leaf_key != leaf::FORWARD && fi.leaf_key != leaf::CONSTRUCT
}

/// Who calls the function that `apply`, `call` or a bound `call` runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    /// [`call_site`], which takes the units: a FUNCTION with a push word, or a bound function of a FUNCTION.
    Site,
    /// [`target_placed`], with no unit: a host function.
    Host,
    /// Entry 22: a FUNCTION of another realm, one with no vector, a class constructor, a proxy, a chain of
    /// bound functions, no function.
    Other,
}

/// The way for `func`.
#[inline(always)]
fn way(cx: &Cx, func: u64) -> Way {
    let ours = |f: u64| object::is_function(f) && object::function_realm(f) == cx.realm;
    if ours(func) {
        let fi = object::function_info(func);
        if push_word::has_call(fi.push.get()) {
            return Way::Site;
        }
        if runs_placed(fi) {
            return Way::Host;
        }
    } else if crate::kinds::is_bound(func) && ours(crate::bound::target(func)) {
        return Way::Site;
    }
    Way::Other
}

/// The call of `func`, whose [`way`] is [`Way::Site`]: the arguments and the receiver are in the frame at
/// `place`, and `at` has their count. [`call_site`] tests the budget, the receiver and the stack. If it gives
/// the call to entry 22, that one starts again at the instruction.
///
/// # Safety
/// `place` is above the top frame, with a slot after the receiver (`VmStack::SITE_ROOM`).
#[inline(always)]
unsafe fn again(cx: &mut Cx, place: *mut u64, at: u64, func: u64) -> Target {
    #[cfg(test)]
    call::FORWARDED_CALLS.with(|h| h.set(h.get() + 1));
    // SAFETY: caller contract.
    unsafe { *place.offset(slot::CALLER_FP) = at };
    cx.out_fp = place;
    Target {
        code: Target::AGAIN,
        word: func,
    }
}

/// The host function `callee` of a call that names another one (`apply`, `call`, a bound function): its leaf
/// form, or the host call, as [`call_placed`] makes it. The arguments and the receiver of `callee` are in the
/// frame at `nfp`, and `at` has their count. No poll and no record is due, or the caller took its unit.
///
/// It keeps its arguments itself while the form runs: the slots of the site hold those of the first callee.
///
/// # Safety
/// As [`host_placed`], with [`runs_placed`] for `callee`.
#[inline(never)]
unsafe fn target_placed(
    cx: *mut NativeCx,
    fp: *mut u64,
    at: u64,
    resume: u64,
    nfp: *mut u64,
    callee: u64,
) -> Target {
    let fi = object::function_info(callee);
    let argc = argc_of(at);
    let key = fi.leaf_key;
    // SAFETY: caller contract, as in `call_placed`.
    unsafe {
        if let Some(form) = fi.leaf {
            let r = if argc <= 2 && key == leaf::key(argc) {
                Some(leaf_placed::<false, false>(cx, fp, at, nfp, callee, form))
            } else if argc <= 2 && key == leaf::key(argc) | leaf::GC_BIT {
                Some(leaf_placed::<true, false>(cx, fp, at, nfp, callee, form))
            } else if argc <= 2 && key == leaf::ANY {
                Some(leaf_placed::<true, true>(cx, fp, at, nfp, callee, form))
            } else if (argc == 1 && key == leaf::DATA1) || (argc == 2 && key == leaf::DATA2) {
                Some(leaf_placed_data(cx, fp, at, nfp, callee, form))
            } else if argc <= leaf::MOST_LISTED as u32 && key == leaf::LIST {
                Some(leaf_placed_list(cx, fp, at, nfp, form))
            } else {
                None
            };
            if let Some(r) = r
                && r.code != Target::HOST
            {
                return r;
            }
        }
        host_placed(cx, fp, at, resume, nfp, callee)
    }
}

/// `f.call(this, ..)` for a FUNCTION `f` of this realm: the call of `f` with 1 argument less, all of them
/// in place (`call::forward_frame`). [`apply_placed`] makes `f.apply(this, list)`.
///
/// ```text
///   the frame of `call`:  [argument n .. 1] [argument 0] [receiver = f] [header]
///   the frame of `f`:     [argument n .. 1] [ receiver ] [   header   ]
///
///   f is JS, or a bound function --> [`call_site`], as if the site had named `f`
///   f is a host function         --> [`target_placed`], with no unit (`slow::call`, `call_forwarder`)
/// ```
///
/// Entry 22 makes every other call ([`Way::Other`]), the first one of `call` (which records it as the one of
/// its realm), and each one while the fast paths are off.
///
/// # Safety
/// As [`call_placed`]; `callee` is a FUNCTION with the mark `leaf::FORWARD`.
#[inline(never)]
unsafe fn forward_placed(
    cx: *mut NativeCx,
    fp: *mut u64,
    at: u64,
    resume: u64,
    nfp: *mut u64,
    callee: u64,
) -> Target {
    let native_cx = cx;
    // SAFETY: caller contract, as in `call_placed`.
    let cx = unsafe { &mut *cx.cast::<Cx>() };
    // SAFETY: the receiver slot of `nfp` (caller contract).
    let func = unsafe { *nfp.offset(slot::RECEIVER) };
    let way = way(cx, func);
    if way != Way::Other
        && !call::any_fast_paths_off()
        && let Some(apply) = call::forwarder(cx, callee)
    {
        // SAFETY: the 2 slots after the arguments, above the top frame (`VmStack::SITE_ROOM`), and the
        // caller contract for the calls.
        unsafe {
            if apply {
                return apply_placed(native_cx, fp, at, resume, nfp, way);
            }
            if way == Way::Site || quiet(cx) {
                let some = argc_of(at) != 0;
                let place = nfp.wrapping_sub(usize::from(some));
                if !some {
                    *place.offset(slot::RECEIVER) = UNDEFINED;
                }
                let at = at - (u64::from(some) << ONE_MORE);
                call::fast_hit!(2);
                return if way == Way::Site {
                    again(cx, place, at, func)
                } else {
                    target_placed(native_cx, fp, at, resume, place, func)
                };
            }
        }
    }
    // SAFETY: caller contract.
    unsafe { call_other(native_cx, fp, at, resume) }
}

/// `f.apply(this, list)` as [`forward_placed`]: the elements of the list go into the frame of `f`, which lies
/// over the one of `apply`.
///
/// Entry 22 makes the call for a list that `call::forward_list` refuses (its reads could run JS), and for one
/// with more than 255 elements: a site has room for no more arguments past the end of the stack.
///
/// # Safety
/// As [`forward_placed`]; `way` is the [`way`] of the receiver of `nfp`, and not [`Way::Other`].
#[inline(never)]
unsafe fn apply_placed(
    cx: *mut NativeCx,
    fp: *mut u64,
    at: u64,
    resume: u64,
    nfp: *mut u64,
    way: Way,
) -> Target {
    use call::ForwardList;
    let native_cx = cx;
    // SAFETY: caller contract, as in `call_placed`.
    let cx = unsafe { &mut *cx.cast::<Cx>() };
    let argc = argc_of(at);
    // SAFETY: the receiver and the arguments of `nfp` (caller contract). They are read before the first write.
    let (func, this, list) = unsafe {
        let arg = |i: u32| {
            if i < argc {
                *nfp.offset(slot::PARAM0 - i as isize)
            } else {
                UNDEFINED
            }
        };
        (*nfp.offset(slot::RECEIVER), arg(0), arg(1))
    };
    // The length of an Array first: `forward_list` reads each element.
    let long = object::is_array(list) && object::array_len(list) > MOST_ARGS;
    if (way == Way::Site || quiet(cx))
        && !long
        && let Some(source) = call::forward_list(cx, list)
        && let ForwardList::Arguments(_, n) | ForwardList::Array(n) = source
        && n <= MOST_ARGS
    {
        let place = nfp.wrapping_sub(argc as usize).wrapping_add(n as usize);
        // SAFETY: at most `MOST_ARGS` arguments, the receiver and 1 slot more, right above the registers of
        // the top frame, as the text of a site writes them (`VmStack::SITE_ROOM`); no read of the list
        // allocates, and none reads a slot above the top frame. The caller contract for the call.
        unsafe {
            for i in 0..n {
                *place.offset(slot::PARAM0 - i as isize) = match &source {
                    ForwardList::Arguments(src, _) => src.get(i),
                    ForwardList::Array(_) => object::array_get(list, i).unwrap_or(UNDEFINED),
                };
            }
            *place.offset(slot::RECEIVER) = this;
            let at = u64::from(push_word::limit(n)) << 32 | at & 0xffff_ffff;
            call::fast_hit!(1);
            return if way == Way::Site {
                again(cx, place, at, func)
            } else {
                target_placed(native_cx, fp, at, resume, place, func)
            };
        }
    }
    // SAFETY: caller contract.
    unsafe { call_other(native_cx, fp, at, resume) }
}

/// [`call_placed`] of a bound function whose target is a FUNCTION with a push word: the call of the
/// target with the bound `this`, and the bound arguments before those of the call, as `slow::call`
/// makes it. It takes 2 budget units, as there (1 for the call and 1 for the bound function).
///
/// ```text
///   above the registers of fp: [argument argc-1 .. 0] [receiver] [header]            nfp
///   the new frame:  [missing] [argument argc-1 .. 0] [bound n-1 .. 0] [this] [header]  new
/// ```
///
/// So the arguments of the call stay where they are if no parameter is missing. [`bound_site`] made the
/// call already if there is no bound argument and the target is one of the current realm. A host target is
/// [`bound_host_placed`]'s.
///
/// Entry 22 makes every other call: a target with no push word, one of another realm, a `this` that needs a
/// wrapper, a poll or a call record due, and a frame that does not fit.
///
/// # Safety
/// As [`call_placed`]; `callee` is a bound function.
#[inline(never)]
unsafe fn bound_placed(
    cx: *mut NativeCx,
    fp: *mut u64,
    at: u64,
    resume: u64,
    nfp: *mut u64,
    callee: u64,
) -> Target {
    let native_cx = cx;
    // SAFETY: caller contract, as in `call_placed`.
    let cx = unsafe { &mut *cx.cast::<Cx>() };
    let other = |why| {
        native::count_call_frame(why);
        // SAFETY: caller contract.
        unsafe { call_other(native_cx, fp, at, resume) }
    };
    let func = crate::bound::target(callee);
    if !object::is_function(func) {
        return other(CallFrame::NotFunction);
    }
    let fi = object::function_info(func);
    let push = fi.push.get();
    if !push_word::has_call(push) {
        if fi.host.is_some() {
            // SAFETY: caller contract, and the test above.
            return unsafe { bound_host_placed(native_cx, fp, at, resume, nfp, callee) };
        }
        return other(CallFrame::Slot);
    }
    if object::function_realm(func) != cx.realm {
        return other(CallFrame::Realm);
    }
    if cx.budget <= 2 || crate::profile::call_window_after_unit(cx.budget - 1) {
        return other(CallFrame::Budget);
    }
    let Some(this) = call::try_bind_this(fi, crate::bound::bound_this(callee), cx.global_this)
    else {
        return other(CallFrame::Receiver);
    };
    let argc = argc_of(at);
    let n = crate::bound::bound_len(callee);
    let Some(count) = argc.checked_add(n) else {
        return other(CallFrame::Stack);
    };
    let missing = fi.parameter_count.saturating_sub(count) as usize;
    let new = nfp.wrapping_add(n as usize).wrapping_add(missing);
    let end = new.wrapping_add(fi.register_count as usize);
    if end.addr() > cx.stack_limit.addr() {
        return other(CallFrame::Stack);
    }
    if call::any_fast_paths_off() {
        return other(CallFrame::Budget);
    }
    // SAFETY: caller contract, and the tests above.
    unsafe { bound_frame(cx, fp, at, resume, nfp, callee, this, missing, new) }
}

/// [`bound_placed`] of a host target: [`target_placed`] with the bound arguments and the bound `this` in the
/// frame, for 1 budget unit, the one of the bound function (`slow::call`, `call_bound`).
///
/// A bound `call` (`call.bind(f)`, which makes a function of the method `f`) runs `f` with its first argument
/// as `this`, as [`forward_placed`] does: a host function here, and a FUNCTION with a push word through
/// [`call_site`], which then has no reason left to refuse it. (Entry 22 would take the unit of the bound
/// function again.)
///
/// Entry 22 makes every other call, before the unit is taken: a target of another realm, `apply`, `call` of
/// another function, `Reflect.construct`, a prefixed call, a poll or a call record due, and a frame that does
/// not fit.
///
/// # Safety
/// As [`bound_placed`]; the target of `callee` is a host FUNCTION.
#[inline(never)]
unsafe fn bound_host_placed(
    cx: *mut NativeCx,
    fp: *mut u64,
    at: u64,
    resume: u64,
    nfp: *mut u64,
    callee: u64,
) -> Target {
    let native_cx = cx;
    // SAFETY: caller contract, as in `call_placed`.
    let cx = unsafe { &mut *cx.cast::<Cx>() };
    let (target, this) = (
        crate::bound::target(callee),
        crate::bound::bound_this(callee),
    );
    let n = crate::bound::bound_len(callee);
    let new = nfp.wrapping_add(n as usize);
    let uncurried = object::function_info(target).leaf_key == leaf::FORWARD;
    let (func, way) = if !uncurried {
        (target, way(cx, target))
    } else if call::forwarder(cx, target) == Some(false) && object::is_function(this) {
        (this, way(cx, this))
    } else {
        (this, Way::Other)
    };
    let pc = FrameRef(fp).info().code.wrapping_add(at as u32 as usize);
    // SAFETY: `pc` is a call instruction of verified code (caller contract).
    let prefixed = CALL_SIZE[usize::from(unsafe { *pc })] == 0;
    if way == Way::Other
        || cx.budget <= 2
        || !quiet(cx)
        || prefixed
        || new.addr() > cx.stack_limit.addr()
    {
        native::count_call_frame(CallFrame::Slot);
        // SAFETY: caller contract.
        return unsafe { call_other(native_cx, fp, at, resume) };
    }
    // The call of `func`: its receiver, its frame and its arguments.
    let mut at = at + (u64::from(n) << ONE_MORE);
    let (mut place, mut receiver) = (new, this);
    // SAFETY: the frame ends at `new`, at or below the limit, and lies above the registers of the top frame
    // `fp`; `bound_len` gives the count of the bound arguments.
    unsafe {
        for i in 0..n {
            *new.offset(slot::PARAM0 - i as isize) = crate::bound::bound_arg(callee, i);
        }
        if uncurried {
            receiver = UNDEFINED;
            if argc_of(at) != 0 {
                receiver = *new.offset(slot::PARAM0);
                place = new.wrapping_sub(1);
                at -= 1 << ONE_MORE;
            }
        }
        *place.offset(slot::RECEIVER) = receiver;
    }
    let fi = object::function_info(func);
    let made = if way == Way::Host {
        // An embedder's `apply` or `call` has no mark: `host_placed` would give it back.
        fi.leaf.is_some() || !object::is_function(receiver) || !call::may_forward(cx, func)
    } else {
        let missing = fi.parameter_count.saturating_sub(argc_of(at)) as usize;
        let end = place.wrapping_add(missing + fi.register_count as usize);
        end.addr() <= cx.stack_limit.addr()
            && call::try_bind_this(fi, receiver, cx.global_this).is_some()
    };
    if !made {
        native::count_call_frame(CallFrame::Slot);
        // SAFETY: caller contract; only slots above the top frame changed.
        return unsafe { call_other(native_cx, fp, at, resume) };
    }
    cx.budget -= 1;
    call::fast_hit!(40);
    if uncurried {
        call::fast_hit!(2);
    }
    // SAFETY: caller contract, and the tests above; the slot after the receiver is one of the frame.
    unsafe {
        if way == Way::Site {
            again(cx, place, at, func)
        } else {
            target_placed(native_cx, fp, at, resume, place, func)
        }
    }
}

/// The frame of [`bound_placed`] at `new`.
///
/// # Safety
/// As [`bound_placed`], whose tests hold, with its values `this`, `missing` and `new`.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
unsafe fn bound_frame(
    cx: &mut Cx,
    fp: *mut u64,
    at: u64,
    resume: u64,
    nfp: *mut u64,
    callee: u64,
    this: u64,
    missing: usize,
    new: *mut u64,
) -> Target {
    let func = crate::bound::target(callee);
    let fi = object::function_info(func);
    let (argc, n) = (argc_of(at), crate::bound::bound_len(callee));
    cx.budget -= 2;
    // SAFETY: `fp` is the live top frame, so the slots from its registers to the end of the new frame
    // are free, and `VmStack::SITE_ROOM` more for the last pass of the registers. The arguments of the call
    // are in the `argc` slots below the receiver of `nfp`; a bound function has `n` arguments. `resume`
    // follows a marker in the text of the form T code of `fp` (caller contract).
    unsafe {
        *fp.offset(slot::BYTECODE_OFFSET) = int32_bits(at as i32);
        if missing != 0 {
            let from = nfp.offset(slot::RECEIVER).wrapping_sub(argc as usize);
            core::ptr::copy(from, from.wrapping_add(missing), argc as usize);
            for i in 0..missing {
                *from.wrapping_add(i) = UNDEFINED;
            }
        }
        for i in 0..n {
            *new.offset(slot::PARAM0 - i as isize) = crate::bound::bound_arg(callee, i);
        }
        *new.offset(slot::RECEIVER) = this;
        let context = || object::function_context(func);
        let marker = (resume as usize).wrapping_sub(MARKER_LEN) as *const u8;
        call::write_call_header::<false>(new, fi, func, argc + n, fp, core::ptr::null(), context);
        native::resume_as_return_pc(new, marker);
        native::fill_frame_registers(new, new.wrapping_add(fi.register_count as usize));
    }
    call::fast_hit!(40);
    cx.out_fp = new;
    cx.tier.out_acc = UNDEFINED;
    if (fi.push.get() >> 32) as u32 & push_word::T0 != 0 {
        native::count_call_frame(CallFrame::T0);
        cx.out_pc = fi.code;
        return Target::leave(cx);
    }
    native::count_call_frame(CallFrame::Direct);
    Target::entry(fi)
}

/// 1 argument more in `at` is 1 more here.
const ONE_MORE: u32 = 32 + layout::CALL_SITE_ARGC_SHIFT;

/// The most arguments that a site writes, and so the most that a list of `apply` puts there.
const MOST_ARGS: u32 = 255;
const _: () = assert!(MOST_ARGS as usize + 1 + HEADER <= crate::frame::VmStack::SITE_ROOM);

/// The argument count in the upper half of `at` ([`push_word::limit`]).
#[inline(always)]
fn argc_of(at: u64) -> u32 {
    (at >> ONE_MORE) as u32
}

impl Target {
    const NEXT: usize = 0;
    const HOST: usize = 1;
    const AGAIN: usize = 2;

    /// The next instruction of the site: the call ran to its end with the result `acc`.
    #[inline(always)]
    fn next(acc: u64) -> Target {
        debug_assert!(acc != 0);
        Target {
            code: Target::NEXT,
            word: acc,
        }
    }

    /// The state in `Cx::out_fp`, `Cx::out_pc` and `Cx::tier.out_acc`: the direct entry of a callee
    /// with form T code whose frame a push made, else the leave to T0.
    ///
    /// # Safety
    /// `Cx::out_pc` is the pc of a T0 state, and at the ENTER stub `Cx::out_fp` is a live frame.
    #[inline(always)]
    unsafe fn state(cx: &Cx) -> Target {
        // SAFETY: caller contract.
        if unsafe { *cx.out_pc } == crate::interp::OP_ENTER_NATIVE {
            let fi = FrameRef(cx.out_fp).info();
            // (A `spike-native` placement (b) callee has the stub byte and form N.)
            if fi.slot.form() == crate::dispatch::FORM_THREADED {
                return Target::entry(fi);
            }
        }
        Target::leave(cx)
    }

    /// The direct entry of the form T code of `fi`.
    #[inline(always)]
    fn entry(fi: &FunctionInfo) -> Target {
        debug_assert!(fi.slot.form() == crate::dispatch::FORM_THREADED);
        Target {
            code: fi.slot.entry() + layout::DIRECT_ENTRY as usize,
            word: core::ptr::from_ref(fi).addr() as u64,
        }
    }

    /// The leave to T0: [`leave_site`], or its copy next to T1 text (`tier::FarJumps`).
    #[inline(always)]
    fn leave(cx: &Cx) -> Target {
        Target {
            code: cx.tier.rt_inline[crate::tier::LEAVE_WORD],
            word: 0,
        }
    }
}
