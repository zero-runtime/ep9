//! The call of a site in T1 text (form T): entries 26 `call_site` and 27 `resume_site`.
//!
//! ```text
//!  the site   T1 = the place of the new frame (for the arguments it has)
//!             T1[argument i] = the argument register i ; T3 = the callee ; acc = the receiver
//!             off, limit = push_word::limit(argc) ; call entry 26 ; jump to its target
//!       R:    the marker (the return pc of the new frame), 1 jump after the return address
//!       P:    the pad ; jump to entry 27
//!       DP:   the pad ; data register = [T2 + FunctionInfo.vector] ; the next instruction
//!
//!  entry 26   [`call_site`]: the frame of a callee that its push word covers, with no Rust
//!               form T code --> target = its direct entry DE
//!               T0          --> target = [`leave_site`]: `cx.table[first byte]`
//!             a bound function with no bound argument --> [`bound_site`]: the frame of its target
//!             a host function, `f.call`, `f.apply`, a bound function with arguments or of a host function
//!               --> [`placed_site`]: the call, or the frame of the target, with the arguments in place
//!             every other call --> [`call_other`]: entry 22 makes it
//!               a result    --> target = DP of the site
//!               a frame, a handler or the `Exit` stub --> DE or [`leave_site`]
//!  entry 27   [`resume_site`]: the 0xFB stub of T0 jumped to P: the native record, then DP
//! ```
//!
//! So a site has no slow block, and it has 1 indirect jump of its own. What holds at the target:
//!
//! | Target | fp | T2 | the accumulator | T0 |
//! |---|---|---|---|---|
//! | DE of a callee | its frame | its FunctionInfo | undefined | - |
//! | DP of a caller | its frame | its FunctionInfo | the result | - |
//! | [`leave_site`] | the frame of the next state | - | the accumulator of the next state | its pc |
//!
//! The return exit of T1 text jumps to DP with the same registers. The data register is not among
//! them: the text at DE and at DP loads its own, through T2.
//!
//! **Registers.** The isolate, the frame pointer and the accumulator are where T1 text has them.
//! T0 to T3 are x9, x10, x11, x13 (r10, r8, r9, rsi), the offset is in w2 (edx) and the limit in w3
//! (ecx), the places of a table call. The target goes back in x16 (r11). Entry 26 changes no
//! callee-saved register but the data register, which nobody reads before DE or DP.
//!
//! **Why assembly.** The return address of the table call gives R, so a site need not make it, and the
//! receiver, the callee and the place of the frame come in registers of the text. A Rust function gets
//! neither.

use crate::call;
use crate::error::FrameRef;
use crate::external_ref::ExternalRef;
use crate::frame::{HEADER, NATIVE_BIT, UNDEFINED, int32_bits, slot};
use crate::function_info::push_word;
use crate::interp::{Cx, MARKER_LEN};
use crate::layout::{self, NativeCx};
use crate::leaf;
use crate::native::{self, CallFrame};
use crate::object::{self, fun};
use crate::unit::FunctionInfo;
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

/// Defines a function that writes the frame of a call from a site: `head` finds the FUNCTION of the call
/// (T3) and its receiver (the accumulator), and `units` is the count of budget units that T0 takes for
/// it. `ways` are the 3 functions that take the calls it does not make: a site of another kind (an
/// accessor) gives its own.
///
/// ```text
///   head --> 7: the first way ([`bound_site`])
///        --> 8: `no_word`, then the second ([`placed_site`])
///        --> 9: the third ([`other_site`]): a callee that only entry 22 can call
///   body --> 8: the FUNCTION has no push word
///        --> 9: the stack, the budget, the record window, a primitive receiver
/// ```
///
/// Nothing but registers and the slots above the top frame changed at 7, 8 and 9.
///
/// The return exit loads the caller fp and the return pc with 1 load pair, so on aarch64 1 store pair
/// writes them: a load pair that needs 2 stores waits until both have left the store buffer.
#[cfg(target_arch = "aarch64")]
macro_rules! push_site {
    (
        $(#[$m:meta])* $v:vis fn $name:ident, units = $units:literal,
        ways = [$bound:path, $placed:path, $other:path],
        head = [$($head:literal,)*], no_word = [$($no_word:literal,)*], $($operands:tt)*
    ) => {
        $(#[$m])*
        #[unsafe(naked)]
        $v unsafe extern "C" fn $name() {
            core::arch::naked_asm!(
                ".cfi_startproc",
                $($head,)*
                // x12: the native word of its FunctionInfo, x11: the FunctionInfo, x14: its context.
                "ldp x12, x14, [x13, #{info}]",
                "eor x11, x12, #{external}",
                // w15: the bytes of its registers, w9: the upper half of the push word.
                "ldp w15, w9, [x11, #{push}]",
                "cmp w9, w3",
                "b.hi 5f",
                "1:",
                // x15: the end of the registers, below the limit.
                "add x15, x10, x15",
                "ldr x8, [x28, #{limit}]",
                "cmp x15, x8",
                "b.hi 9f",
                "tbnz w9, #0, 6f",
                "2:",
                // x8: the budget after its units, from 1 to the record window.
                "ldr x8, [x28, #{budget}]",
                "mov w7, #{window}",
                "subs x8, x8, #{units}",
                "ccmp x8, x7, #0, gt",
                "b.ge 9f",
                "str x8, [x28, #{budget}]",
                // The offset slot of the caller.
                "orr x8, x2, #{int32}",
                "stur x8, [x26, #-8]",
                // The receiver; the caller fp and R (1 pair, as the return exit loads them); the callee and the
                // count; the info and new.target; the context and the offset.
                "stur x0, [x10, #-72]",
                "orr x8, x26, #{native}",
                "add x7, x30, #{jump}",
                "orr x7, x7, #{native}",
                "stp x8, x7, [x10, #-64]",
                "lsr w8, w3, #2",
                "orr x8, x8, #{int32}",
                "stp x13, x8, [x10, #-48]",
                "mov x0, #{undefined}",
                "stp x12, x0, [x10, #-32]",
                "mov x8, #{int32}",
                "stp x14, x8, [x10, #-16]",
                // The registers, 4 for each pass, up to 4 past the end (`VmStack::SITE_ROOM`).
                "dup v0.2d, x0",
                "mov x26, x10",
                "3:",
                "stp q0, q0, [x10], #32",
                "cmp x10, x15",
                "b.lo 3b",
                #[cfg(feature = "tier-stats")]
                "stp x29, x30, [sp, #-32]!
                 stp x9, x11, [sp, #16]
                 ubfx w0, w9, #1, #1
                 bl {count}
                 ldp x9, x11, [sp, #16]
                 ldp x29, x30, [sp], #32
                 mov x0, #{undefined}",
                "ldr x16, [x11, #{entry}]",
                "tbnz w9, #1, 4f",
                "add x16, x16, #{direct}",
                "ret",
                "4:",
                "mov x9, x16",
                "ldr x16, [x28, #{leave}]",
                "ret",
                // Missing arguments (or no push): the frame goes up by the missing ones.
                "5:",
                "cmn w9, #1",
                "b.eq 8f",
                "lsr w8, w9, #2",
                "lsr w7, w3, #2",
                "sub w6, w8, w7",
                "add x5, x10, x6, lsl #3",
                "add x4, x5, x15",
                "ldr x17, [x28, #{limit}]",
                "cmp x4, x17",
                "b.hi 9f",
                "sub x4, x10, #72",
                "sub x17, x5, #72",
                "mov x10, x5",
                "cbz w7, 52f",
                "51:",
                "ldr x8, [x4, #-8]!",
                "str x8, [x17, #-8]!",
                "subs w7, w7, #1",
                "b.ne 51b",
                "52:",
                "mov x8, #{undefined}",
                "53:",
                "str x8, [x17, #-8]!",
                "subs w6, w6, #1",
                "b.ne 53b",
                "b 1b",
                // The receiver of a sloppy callee: an object stays, undefined and null are the global object.
                "6:",
                "and x7, x0, #2",
                "orr x7, x7, x0, lsr #49",
                "cbnz x7, 61f",
                "ldrb w7, [x0, #{kind}]",
                "cmp w7, #{object}",
                "b.hs 2b",
                "b 9f",
                "61:",
                "orr x7, x0, #8",
                "cmp x7, #{undefined}",
                "b.ne 9f",
                "ldr x0, [x28, #{global}]",
                "b 2b",
                "7:",
                "b {bound}",
                "8:",
                $($no_word,)*
                "b {placed}",
                "9:",
                "b {other}",
                ".cfi_endproc",
                kind = const layout::KIND_BYTE,
                function = const layout::KIND_FUNCTION,
                object = const layout::KIND_OBJECT,
                info = const INFO_WORD.0,
                external = const INFO_WORD.1,
                push = const core::mem::offset_of!(FunctionInfo, push),
                entry = const layout::FI_SLOT_ENTRY,
                limit = const layout::CX_STACK_LIMIT,
                budget = const layout::CX_BUDGET,
                global = const core::mem::offset_of!(Cx, global_this),
                window = const WINDOW + 1 - $units,
                units = const $units,
                native = const NATIVE_BIT,
                int32 = const NUMBER_TAG,
                undefined = const UNDEFINED,
                jump = const layout::SITE_JUMP,
                direct = const layout::DIRECT_ENTRY,
                leave = const layout::CX_LEAVE_SITE,
                bound = sym $bound,
                placed = sym $placed,
                other = sym $other,
                #[cfg(feature = "tier-stats")]
                count = sym count_site,
                $($operands)*
            )
        }
    };
}

/// As the `push_site` of aarch64.
#[cfg(target_arch = "x86_64")]
macro_rules! push_site {
    (
        $(#[$m:meta])* $v:vis fn $name:ident, units = $units:literal,
        ways = [$bound:path, $placed:path, $other:path],
        head = [$($head:literal,)*], no_word = [$($no_word:literal,)*], $($operands:tt)*
    ) => {
        $(#[$m])*
        #[unsafe(naked)]
        $v unsafe extern "sysv64" fn $name() {
            core::arch::naked_asm!(
                #[cfg(not(windows))]
                ".cfi_startproc",
                $($head,)*
                // rdi: the native word of its FunctionInfo, r9: the FunctionInfo.
                "mov rdi, qword ptr [rsi + {info}]",
                "mov r9, rdi",
                "btr r9, {external}",
                // r10d: the upper half of the push word, r11: the bytes of its registers.
                "mov r10d, dword ptr [r9 + {push} + 4]",
                "mov r11d, dword ptr [r9 + {push}]",
                "cmp r10d, ecx",
                "ja 5f",
                "2:",
                // r11: the end of the registers, below the limit.
                "add r11, r8",
                "cmp r11, qword ptr [r15 + {limit}]",
                "ja 9f",
                "test r10b, 1",
                "jne 6f",
                "3:",
                // r14: the budget after its units, less 1: from 0 to the record window, less 2.
                "mov r14, qword ptr [r15 + {budget}]",
                "sub r14, {units} + 1",
                "cmp r14, {window} - 1",
                "jae 9f",
                "add r14, 1",
                "mov qword ptr [r15 + {budget}], r14",
                "mov r14, {int32}",
                // The offset slot of the caller.
                "or rdx, r14",
                "mov qword ptr [r13 - 8], rdx",
                // The receiver, the caller fp, R, the callee, the count, the info, new.target, the context.
                "mov qword ptr [r8 - 72], rax",
                "mov rdx, r13",
                "bts rdx, {native}",
                "mov qword ptr [r8 - 64], rdx",
                "mov rdx, qword ptr [rsp]",
                "add rdx, {jump}",
                "bts rdx, {native}",
                "mov qword ptr [r8 - 56], rdx",
                "mov qword ptr [r8 - 48], rsi",
                "shr ecx, 2",
                "or rcx, r14",
                "mov qword ptr [r8 - 40], rcx",
                "mov qword ptr [r8 - 32], rdi",
                "mov eax, {undefined}",
                "mov qword ptr [r8 - 24], rax",
                "mov rcx, qword ptr [rsi + {context}]",
                "mov qword ptr [r8 - 16], rcx",
                "mov qword ptr [r8 - 8], r14",
                // The registers, 4 for each pass, up to 4 past the end (`VmStack::SITE_ROOM`).
                "movq xmm0, rax",
                "punpcklqdq xmm0, xmm0",
                "mov r13, r8",
                "4:",
                "movups xmmword ptr [r8], xmm0",
                "movups xmmword ptr [r8 + 16], xmm0",
                "add r8, 32",
                "cmp r8, r11",
                "jb 4b",
                #[cfg(feature = "tier-stats")]
                "lea r11, [rip + {counts}]
                 mov edi, {count_direct}
                 mov ecx, {count_t0}
                 test r10b, 2
                 cmovne edi, ecx
                 lock add qword ptr [r11 + rdi], 1",
                "mov r11, qword ptr [r9 + {entry}]",
                "test r10b, 2",
                "jne 41f",
                "add r11, {direct}",
                "ret",
                "41:",
                "mov r10, r11",
                "lea r11, [rip + {leave}]",
                "ret",
                // Missing arguments (or no push): the frame goes up by the missing ones.
                "5:",
                "cmp r10d, -1",
                "je 8f",
                "mov edi, r10d",
                "shr edi, 2",
                "mov r14d, ecx",
                "shr r14d, 2",
                "sub edi, r14d",
                // rdi: the new place, less 72: one past argument 0. rsi keeps the callee.
                "lea rdi, [r8 + 8*rdi - 72]",
                "lea r11, [rdi + r11 + 72]",
                "cmp r11, qword ptr [r15 + {limit}]",
                "ja 9f",
                "mov r11, rdi",
                "test r14d, r14d",
                "je 52f",
                "sub r8, 72",
                "51:",
                "sub r8, 8",
                "sub rdi, 8",
                "mov r9, qword ptr [r8]",
                "mov qword ptr [rdi], r9",
                "sub r14d, 1",
                "jne 51b",
                "52:",
                // The slots below argument `argc - 1`, down to the last parameter.
                "mov r14d, r10d",
                "shr r14d, 2",
                "mov r9d, ecx",
                "shr r9d, 2",
                "sub r14d, r9d",
                "53:",
                "sub rdi, 8",
                "mov qword ptr [rdi], {undefined}",
                "sub r14d, 1",
                "jne 53b",
                "lea r8, [r11 + 72]",
                "mov rdi, qword ptr [rsi + {info}]",
                "mov r9, rdi",
                "btr r9, {external}",
                "mov r11d, dword ptr [r9 + {push}]",
                "jmp 2b",
                // The receiver of a sloppy callee: an object stays, undefined and null are the global object.
                "6:",
                "mov r14, rax",
                "rol r14, 15",
                "test r14d, {not_cell}",
                "jne 61f",
                "cmp byte ptr [rax + {kind}], {object}",
                "jae 3b",
                "jmp 9f",
                "61:",
                "mov r14, rax",
                "or r14, 8",
                "cmp r14, {undefined}",
                "jne 9f",
                "mov rax, qword ptr [r15 + {global}]",
                "jmp 3b",
                "7:",
                "jmp {bound}",
                "8:",
                $($no_word,)*
                "jmp {placed}",
                "9:",
                "jmp {other}",
                #[cfg(not(windows))]
                ".cfi_endproc",
                not_cell = const NOT_CELL_MASK.rotate_left(15),
                kind = const layout::KIND_BYTE,
                function = const layout::KIND_FUNCTION,
                object = const layout::KIND_OBJECT,
                info = const INFO_WORD.0,
                external = const INFO_WORD.1.trailing_zeros(),
                native = const NATIVE_BIT.trailing_zeros(),
                context = const fun::CONTEXT,
                push = const core::mem::offset_of!(FunctionInfo, push),
                entry = const layout::FI_SLOT_ENTRY,
                limit = const layout::CX_STACK_LIMIT,
                budget = const layout::CX_BUDGET,
                global = const core::mem::offset_of!(Cx, global_this),
                window = const WINDOW + 1 - $units,
                units = const $units,
                int32 = const NUMBER_TAG,
                undefined = const UNDEFINED,
                jump = const layout::SITE_JUMP,
                direct = const layout::DIRECT_ENTRY,
                leave = sym leave_site,
                bound = sym $bound,
                placed = sym $placed,
                other = sym $other,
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

#[cfg(target_arch = "aarch64")]
push_site! {
    /// Entry 26 (module docs). It is no function that Rust can call: only a site jumps back from it.
    ///
    /// It writes the frame of `call::push_frame`, with the return pc R and the arguments, takes the
    /// budget unit and writes the offset slot of the caller, or it leaves all of that to [`call_placed`]
    /// or [`call_other`], before the first write but those above the top frame.
    ///
    /// # Safety
    /// The table call of a site in form T text (module docs): `Cx` and the frame pointer are those of the
    /// live top frame, T3 is the callee register, the accumulator the receiver (undefined for a call with
    /// none), T1 = fp + 8 * (registers + argc + 1 + HEADER), and the arguments are below it. A jump of
    /// [`layout::SITE_JUMP`] bytes comes after the call, then R.
    pub(crate) fn call_site, units = 1,
    ways = [bound_site, placed_site, other_site],
    head = [
        // x13 is a FUNCTION cell. (w9 at 7: the kind of another cell.)
        "and x9, x13, #2",
        "orr x9, x9, x13, lsr #49",
        "cbnz x9, 8f",
        "ldrb w9, [x13, #{kind}]",
        "cmp w9, #{function}",
        "b.ne 7f",
    ],
    no_word = [],
}

#[cfg(target_arch = "aarch64")]
push_site! {
    /// The call of a bound function with no bound argument, whose target is a FUNCTION with a push word: the
    /// frame of the target, with the bound `this`. It takes 2 budget units, as `slow::call` does: 1 for the
    /// call and 1 for the bound function. Every other bound function of a FUNCTION goes to [`placed_site`]
    /// with T3 as it was, and every other callee (a proxy, a chain of bound functions, no function) to
    /// [`other_site`] at once: only entry 22 calls it.
    ///
    /// # Safety
    /// As [`call_site`], for a T3 that is a cell; on aarch64 w9 is its kind. The target, if it is a FUNCTION,
    /// is one of the current realm.
    fn bound_site, units = 2,
    ways = [bound_site, placed_site, other_site],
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
    no_word = ["mov x13, x17",],
    bound_kind = const crate::kinds::BOUND_FUNCTION.get(),
    target = const crate::bound::TARGET_AT,
    args = const crate::bound::ARGS_AT,
}

#[cfg(target_arch = "x86_64")]
push_site! {
    /// Entry 26 (module docs). It is no function that Rust can call: only a site jumps back from it.
    ///
    /// It writes the frame of `call::push_frame`, with the return pc R and the arguments, takes the
    /// budget unit and writes the offset slot of the caller, or it leaves all of that to [`call_placed`]
    /// or [`call_other`], before the first write but those above the top frame.
    ///
    /// # Safety
    /// The table call of a site in form T text (module docs): `Cx` and the frame pointer are those of the
    /// live top frame, T3 is the callee register, the accumulator the receiver (undefined for a call with
    /// none), T1 = fp + 8 * (registers + argc + 1 + HEADER), and the arguments are below it. A jump of
    /// [`layout::SITE_JUMP`] bytes comes after the call, then R.
    pub(crate) fn call_site, units = 1,
    ways = [bound_site, placed_site, other_site],
    head = [
        // rsi is a FUNCTION cell: the 15 top bits and bit 1 are 0.
        "mov r10, rsi",
        "rol r10, 15",
        "test r10d, {not_cell}",
        "jne 8f",
        "cmp byte ptr [rsi + {kind}], {function}",
        "jne 7f",
    ],
    no_word = [],
}

#[cfg(target_arch = "x86_64")]
push_site! {
    /// The call of a bound function with no bound argument, whose target is a FUNCTION with a push word: the
    /// frame of the target, with the bound `this`. It takes 2 budget units, as `slow::call` does: 1 for the
    /// call and 1 for the bound function. Every other bound function of a FUNCTION goes to [`placed_site`]
    /// with T3 as it was, and every other callee (a proxy, a chain of bound functions, no function) to
    /// [`other_site`] at once: only entry 22 calls it.
    ///
    /// # Safety
    /// As [`call_site`], for a T3 that is a cell; on aarch64 w9 is its kind. The target, if it is a FUNCTION,
    /// is one of the current realm.
    fn bound_site, units = 2,
    ways = [bound_site, placed_site, other_site],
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
    no_word = ["mov rsi, r14",],
    bound_kind = const crate::kinds::BOUND_FUNCTION.get(),
    target = const crate::bound::TARGET_AT,
    this = const crate::bound::THIS_AT,
    args = const crate::bound::ARGS_AT,
}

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
unsafe extern "C" fn placed_site() {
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
        "add x3, x30, #{pad}",
        "mov x0, x28",
        "mov x1, x26",
        "mov x4, x10",
        "mov x5, x13",
        "bl {placed}",
        "1:",
        "cbnz x0, 2f",
        // The result, for DP of the site.
        "mov x0, x1",
        "ldur x11, [x26, #-32]",
        "eor x11, x11, #{native}",
        ".cfi_remember_state",
        "ldp x29, x30, [sp], #48",
        ".cfi_def_cfa_offset 0",
        ".cfi_restore x29",
        ".cfi_restore x30",
        "add x16, x30, #{next}",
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
        "ret",
        ".cfi_restore_state",
        "3:",
        "ldr x3, [sp, #8]",
        "ldp x2, x4, [sp, #16]",
        "ldr x5, [sp, #32]",
        "add x3, x3, #{pad}",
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
        pad = const layout::SITE_JUMP as usize + MARKER_LEN,
        next = const layout::SITE_JUMP + layout::RESUME_DIRECT,
        native = const NATIVE_BIT,
        again = const Target::AGAIN,
        out_pc = const layout::CX_OUT_PC,
        out_fp = const layout::CX_OUT_FP,
        out_acc = const layout::CX_OUT_ACC,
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
unsafe extern "sysv64" fn placed_site() {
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
        "shl rcx, 32",
        "or rdx, rcx",
        "mov qword ptr [rsp], rdx",
        "mov qword ptr [rsp + 8], r8",
        "mov qword ptr [rsp + 16], rsi",
        "mov rcx, qword ptr [rsp + 40]",
        "add rcx, {pad}",
        "mov r9, rsi",
        "mov rdi, r15",
        "mov rsi, r13",
        "call {placed}",
        "2:",
        "test rax, rax",
        "jne 3f",
        // The result, for DP of the site.
        "mov rax, rdx",
        "mov r9, qword ptr [r13 - 32]",
        "btr r9, {native}",
        "mov r11, qword ptr [rsp + 40]",
        "add r11, {next}",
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
        "ret",
        #[cfg(not(windows))]
        ".cfi_restore_state",
        "4:",
        "mov rdx, qword ptr [rsp]",
        "mov r8, qword ptr [rsp + 8]",
        "mov r9, qword ptr [rsp + 16]",
        "mov rcx, qword ptr [rsp + 40]",
        "add rcx, {pad}",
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
        pad = const layout::SITE_JUMP as usize + MARKER_LEN,
        next = const layout::SITE_JUMP + layout::RESUME_DIRECT,
        native = const NATIVE_BIT.trailing_zeros(),
        again = const Target::AGAIN,
        out_pc = const layout::CX_OUT_PC,
        out_fp = const layout::CX_OUT_FP,
        out_acc = const layout::CX_OUT_ACC,
        placed = sym call_placed,
        host = sym host_placed,
        site = sym call_site,
    )
}

/// A call that [`call_site`] leaves to entry 22 ([`call_other`]). The arguments that the site wrote above
/// the top frame are dead.
///
/// # Safety
/// As [`call_site`], with the isolate, the frame pointer and the offset as they were.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn other_site() {
    core::arch::naked_asm!(
        ".cfi_startproc",
        "add x3, x30, #{pad}",
        "stp x29, x30, [sp, #-16]!",
        ".cfi_def_cfa_offset 16",
        ".cfi_offset x29, -16",
        ".cfi_offset x30, -8",
        "mov x29, sp",
        "mov x0, x28",
        "mov x1, x26",
        "bl {other}",
        "ldp x29, x30, [sp], #16",
        ".cfi_def_cfa_offset 0",
        ".cfi_restore x29",
        ".cfi_restore x30",
        "cbnz x0, 1f",
        "mov x0, x1",
        "ldur x11, [x26, #-32]",
        "eor x11, x11, #{native}",
        "add x16, x30, #{next}",
        "ret",
        "1:",
        "mov x16, x0",
        "mov x11, x1",
        "ldr x9, [x28, #{out_pc}]",
        "ldr x26, [x28, #{out_fp}]",
        "ldr x0, [x28, #{out_acc}]",
        "ret",
        ".cfi_endproc",
        pad = const layout::SITE_JUMP as usize + MARKER_LEN,
        next = const layout::SITE_JUMP + layout::RESUME_DIRECT,
        native = const NATIVE_BIT,
        out_pc = const layout::CX_OUT_PC,
        out_fp = const layout::CX_OUT_FP,
        out_acc = const layout::CX_OUT_ACC,
        other = sym call_other,
    )
}

/// A call that [`call_site`] leaves to entry 22 ([`call_other`]). The arguments that the site wrote above
/// the top frame are dead.
///
/// # Safety
/// As [`call_site`], with the isolate, the frame pointer and the offset as they were.
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
#[unsafe(export_name = "ep9_t1_other_site")]
unsafe extern "sysv64" fn other_site() {
    core::arch::naked_asm!(
        #[cfg(not(windows))]
        ".cfi_startproc",
        #[cfg(windows)]
        ".seh_proc ep9_t1_other_site",
        "push rbp",
        #[cfg(not(windows))]
        ".cfi_def_cfa_offset 16
         .cfi_offset rbp, -16",
        #[cfg(windows)]
        ".seh_pushreg rbp
         .seh_endprologue",
        "mov rcx, qword ptr [rsp + 8]",
        "add rcx, {pad}",
        "mov rdi, r15",
        "mov rsi, r13",
        "call {other}",
        "test rax, rax",
        "jne 2f",
        "mov rax, rdx",
        "mov r9, qword ptr [r13 - 32]",
        "btr r9, {native}",
        "mov r11, qword ptr [rsp + 8]",
        "add r11, {next}",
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
        "ret",
        #[cfg(not(windows))]
        ".cfi_endproc",
        #[cfg(windows)]
        ".seh_endproc",
        pad = const layout::SITE_JUMP as usize + MARKER_LEN,
        next = const layout::SITE_JUMP + layout::RESUME_DIRECT,
        native = const NATIVE_BIT.trailing_zeros(),
        out_pc = const layout::CX_OUT_PC,
        out_fp = const layout::CX_OUT_FP,
        out_acc = const layout::CX_OUT_ACC,
        other = sym call_other,
    )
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

/// Entry 27: the code of each pad P (module docs). The handler of stub 0xFB jumped to P with the
/// handler arguments `(cx, P, fp, acc)`: the native record of T1 text, as `enter_record_t` of the text
/// pushes it, then DP with its registers.
///
/// # Safety
/// A pad P of form T text jumps here with the arguments of the handler as they came.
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
        "ldur x11, [x26, #-32]",
        "eor x11, x11, #{native}",
        "add x16, x1, #{direct}",
        "br x16",
        ".cfi_endproc",
        native = const NATIVE_BIT,
        direct = const layout::RESUME_DIRECT - MARKER_LEN as u32,
    )
}

/// Entry 27: the code of each pad P (module docs). The handler of stub 0xFB jumped to P with the
/// handler arguments `(cx, P, fp, acc)`: the native record of T1 text, as `enter_record_t` of the text
/// pushes it, then DP with its registers.
///
/// # Safety
/// A pad P of form T text jumps here with the arguments of the handler as they came.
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
        "lea r11, [rsi + {direct}]",
        "jmp r11",
        #[cfg(not(windows))]
        ".cfi_endproc",
        #[cfg(windows)]
        ".seh_endproc",
        native = const NATIVE_BIT.trailing_zeros(),
        direct = const layout::RESUME_DIRECT - MARKER_LEN as u32,
    )
}

/// The address of [`leave_site`].
#[cfg(test)]
pub(crate) fn leave_address() -> usize {
    leave_site as *const () as usize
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

/// The functions above that move the native stack: [`placed_site`], [`other_site`], [`leave_site`] and
/// [`resume_site`].
#[cfg(all(test, windows))]
pub(crate) fn stack_users() -> [usize; 4] {
    [
        placed_site as *const () as usize,
        other_site as *const () as usize,
        leave_address(),
        resume_site as *const () as usize,
    ]
}

/// The assembly of this file, with the names for a failed test.
#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
pub(crate) fn texts() -> Vec<(&'static str, usize)> {
    vec![
        ("call_site", call_site as *const () as usize),
        ("bound_site", bound_site as *const () as usize),
        ("call_site_realms", call_site_realms as *const () as usize),
        ("placed_site", placed_site as *const () as usize),
        ("other_site", other_site as *const () as usize),
        ("leave_site", leave_address()),
        ("resume_site", resume_site as *const () as usize),
        #[cfg(target_arch = "aarch64")]
        ("enter_far", enter_far as *const () as usize),
        #[cfg(target_arch = "aarch64")]
        ("resume_far", resume_far as *const () as usize),
        #[cfg(target_arch = "aarch64")]
        ("into_text", into_text as *const () as usize),
    ]
}

/// The isolate of `cx` gets a second realm: from now on entry 26 tests the realm of a callee. Before
/// the first function of the new realm.
pub(crate) fn more_realms(cx: &mut Cx) {
    let i = (layout::RT_CALL_SITE - layout::RT_POLL) / size_of::<usize>();
    cx.tier.rt_inline[i] = match cx.rt().exec.get().jumps() {
        Some(jumps) => jumps.realms(),
        None => cx.tier.rt_inline[crate::tier::REALMS_WORD],
    };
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

/// The handler of stub 0xFB in an isolate with `tier::FarJumps` (`native::resume_target`): the pad P behind
/// the resume marker, through [`into_text`].
///
/// # Safety
/// As the handler `resume_native`.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn resume_far() {
    core::arch::naked_asm!(
        ".cfi_startproc",
        "add x1, x1, #{marker}",
        "mov x16, x1",
        "b {jump}",
        ".cfi_endproc",
        marker = const MARKER_LEN,
        jump = sym into_text,
    )
}

/// The 1 jump of the 2 handlers above.
///
/// # Safety
/// Only they go here, with the address in x16.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn into_text() {
    core::arch::naked_asm!(".cfi_startproc", "br x16", ".cfi_endproc")
}

/// The way from T0 into T1 text in the new isolate of `cx`: with `tier::FarJumps` the 2 handlers above.
pub(crate) fn way_in(cx: &mut Cx) {
    #[cfg(target_arch = "aarch64")]
    if cx.rt().exec.get().jumps().is_some() {
        use crate::interp::{Handler, OP_ENTER_NATIVE, OP_RESUME_NATIVE};
        // SAFETY: function pointers of the same size; the 2 functions take the arguments of a handler in the
        // registers where T1 text, which is entered as a handler too, takes them.
        let [enter, resume] = unsafe {
            core::mem::transmute::<[unsafe extern "C" fn(); 2], [Handler; 2]>([
                enter_far, resume_far,
            ])
        };
        cx.tier.rt_inline[crate::tier::ENTER_WORD] = cx.table[OP_ENTER_NATIVE as usize] as usize;
        cx.table[OP_ENTER_NATIVE as usize] = enter;
        cx.table[OP_RESUME_NATIVE as usize] = resume;
    }
    #[cfg(not(target_arch = "aarch64"))]
    let _ = cx;
}

/// The text of [`leave_site`] and of [`resume_site`], each without the `br x16` at its end. No word of them
/// depends on its place, so a copy of them runs (`tier::FarJumps`). Only aarch64 has such a copy.
pub(crate) fn site_text() -> [&'static [u32]; 2] {
    #[cfg(target_arch = "aarch64")]
    return [leave_site as *const u32, resume_site as *const u32].map(|text| {
        const BR_X16: u32 = 0xd61f_0200;
        // SAFETY: the text of a naked function: whole words up to its one `br x16`, mapped for ever.
        unsafe {
            let len = (0..).take_while(|&i| *text.add(i) != BR_X16).count();
            core::slice::from_raw_parts(text, len)
        }
    });
    #[cfg(not(target_arch = "aarch64"))]
    [&[], &[]]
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
    /// half of `at`, for a `Call*` instruction with no spread at `off`; `resume` is the pad P of its site.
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
        if fi.push.get() != push_word::NEVER {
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
    if push == push_word::NEVER {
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
