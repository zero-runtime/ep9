//! When the VM clears the dead native stack (H10; `ep9_heap` css.rs says why,
//! `ep9_platform::stack_clear` how).
//!
//! A T0 handler runs at one constant native stack depth, and everything below it is dead. The
//! slow functions that it calls come and go there, and a word in a hole of their frames is a
//! root of every GC until somebody overwrites it. So each interrupt poll (one per
//! `interp::BUDGET` units) asks [`due`], and clears the stack below it when a GC ran since the
//! last clear:
//!
//! ```text
//! JumpLoop --budget out--> JumpLoop_cold --due--> jump_loop: clear, JumpLoop_cold again
//!                                        --else-> slow::interrupt_at --> slow::interrupt
//! slow::call --budget out--> slow::call_polled --due--> call_polled: clear, the same again
//!                                              --else-> interrupt, vector, sample, call
//! T1 code --> rt_poll, rt_poll_loop --due--> clear_then_poll, clear_then_poll_loop: the same
//! ```
//!
//! | Place | Form | Clears from |
//! |---|---|---|
//! | `JumpLoop` of the threaded T0 tables | [`jump_loop`] | the stack pointer of the dispatch: every dead word |
//! | a call from T0 (`slow::call`) | [`call_polled`] | below the frame of the cold call handler |
//! | the other forms of `JumpLoop` (a prefix, the match loop, a T1 step) | [`interrupt_at`] | below the frames of the handler and of the step |
//! | T1 code | `native.rs` `clear_then_poll`, `clear_then_poll_loop` | below the frame of the T1 code |
//! | every other poll (a function entry from Rust, the loops of builtins) | [`interrupt`] | below the frame of the function that polls |
//! | `Isolate::with_cx`, an entry from the host | [`clear_below`] | below the frame of the embedder |
//!
//! - **The jump forms have no frame.** The words that matter lie 100 to 300 bytes below the
//!   handler, so the frame of the poll would cover them, and its holes too. The Rust function
//!   asks, then makes a tail call of a naked function: that one clears from the stack pointer
//!   of the caller's call, keeps the 4 argument registers, and jumps back to the start. There
//!   [`due`] is false. Debug builds have no tail call: a frame more hides its holes there.
//! - **Cost.** The hot paths do not change: the budget test was there. A poll pays a load and a
//!   compare. A clear is about 520 instructions on aarch64 and 910 on x86-64 for 8 KiB
//!   (`STACK_CLEAR_BYTES` in an optimized build), once per GC and stack depth.
//! - `Cx::native_limit` is the low end of a clear, so it stays above the guard page.

use super::Cx;
use crate::layout::NativeCx;

/// True if the caller should clear the dead stack below it now; counts as done
/// (`Heap::stack_clear_due`). False at `Cx::native_limit` and below, and under Miri, which runs
/// no assembly.
#[inline(always)]
pub(crate) fn due(cx: &Cx) -> bool {
    if cfg!(miri) {
        return false;
    }
    let height = ep9_platform::stack_pointer().saturating_sub(cx.native_limit);
    cx.rt().heap.stack_clear_due(height)
}

/// Clears the dead stack below the frame of the function that this is inlined into, if it is
/// [`due`].
#[inline(always)]
pub(crate) fn clear_below(cx: &Cx) {
    if due(cx) {
        // SAFETY: `native_limit` lies above the low end of the stack of the isolate's thread
        // (`isolate.rs` `native_margin`), which is this thread.
        unsafe { ep9_platform::clear_dead_stack(cx.native_limit) };
    }
}

/// Defines functions with the calling convention of their caller:
///
/// | Name | Caller | x86-64 | Elsewhere |
/// |---|---|---|---|
/// | `handler` | a T0 handler (`dsl::handler!`) | `sysv64` | `C` |
/// | `vm` | a Rust function | `C` | `C` |
///
/// The caller and the function then save the same registers, so the call can be a tail call
/// (Win64 keeps xmm6-xmm15, `sysv64` does not). `handler` and `vm` get the `-unwind` form where
/// a panic unwinds, for the reason at `handler!`.
macro_rules! conv_fns {
    (handler: $($f:tt)*) => {
        #[cfg(all(target_arch = "x86_64", panic = "unwind"))]
        conv_fns!(@ "sysv64-unwind" $($f)*);
        #[cfg(all(target_arch = "x86_64", not(panic = "unwind")))]
        conv_fns!(@ "sysv64" $($f)*);
        #[cfg(all(not(target_arch = "x86_64"), panic = "unwind"))]
        conv_fns!(@ "C-unwind" $($f)*);
        #[cfg(all(not(target_arch = "x86_64"), not(panic = "unwind")))]
        conv_fns!(@ "C" $($f)*);
    };
    (vm: $($f:tt)*) => {
        #[cfg(panic = "unwind")]
        conv_fns!(@ "C-unwind" $($f)*);
        #[cfg(not(panic = "unwind"))]
        conv_fns!(@ "C" $($f)*);
    };
    (@ $abi:literal $($(#[$m:meta])* $vis:vis fn $name:ident($($a:ident: $t:ty),*) $body:block)*) => {$(
        $(#[$m])*
        $vis unsafe extern $abi fn $name($($a: $t),*) -> u64 $body
    )*};
}

/// The body of a jump form: clears the dead stack below the stack pointer at entry, down to
/// `Cx::native_limit`, then jumps to `$to` with the arguments as they came. `$cx` is the
/// register of the first argument, the `Cx`. No frame, and no unwind info on Windows, as
/// `ep9_platform::stack_clear`. `vm` names the C convention of the target (Win64 passes the
/// `Cx` in rcx); any other word names `sysv64` on x86-64.
#[cfg(target_arch = "aarch64")]
macro_rules! clear_then {
    ($conv:ident, $to:path) => {
        core::arch::naked_asm!(
            ".cfi_startproc",
            "ldr x9, [x0, #{limit}]",
            // The return address of the caller waits in x12: the callee does not change it.
            "mov x12, x30",
            ".cfi_register x30, x12",
            "bl {clear}",
            "mov x30, x12",
            ".cfi_restore x30",
            "b {to}",
            ".cfi_endproc",
            limit = const $crate::layout::CX_NATIVE_LIMIT,
            clear = sym ep9_platform::stack_clear::clear_dead_stack_raw,
            to = sym $to,
        )
    };
}
#[cfg(target_arch = "x86_64")]
macro_rules! clear_then {
    (vm, $to:path) => {
        core::arch::naked_asm!(
            #[cfg(not(windows))]
            ".cfi_startproc",
            #[cfg(not(windows))]
            "mov r10, qword ptr [rdi + {limit}]",
            // Win64: the home space above the return address belongs to this function.
            #[cfg(windows)]
            "xorps xmm0, xmm0",
            #[cfg(windows)]
            "movups xmmword ptr [rsp + 8], xmm0",
            #[cfg(windows)]
            "movups xmmword ptr [rsp + 24], xmm0",
            #[cfg(windows)]
            "mov r10, qword ptr [rcx + {limit}]",
            "call {clear}",
            "jmp {to}",
            #[cfg(not(windows))]
            ".cfi_endproc",
            limit = const $crate::layout::CX_NATIVE_LIMIT,
            clear = sym ep9_platform::stack_clear::clear_dead_stack_raw,
            to = sym $to,
        )
    };
    ($sysv:ident, $to:path) => {
        core::arch::naked_asm!(
            #[cfg(not(windows))]
            ".cfi_startproc",
            "mov r10, qword ptr [rdi + {limit}]",
            "call {clear}",
            "jmp {to}",
            #[cfg(not(windows))]
            ".cfi_endproc",
            limit = const $crate::layout::CX_NATIVE_LIMIT,
            clear = sym ep9_platform::stack_clear::clear_dead_stack_raw,
            to = sym $to,
        )
    };
}

pub(crate) use clear_then;

conv_fns! { handler:
    /// The jump form of the `JumpLoop` cold handler of the sibling table. It jumps to the handler
    /// itself, as the text of T1 code does (off x86-64 a handler has the Rust ABI: 4 arguments
    /// in x0-x3, `dsl::AtMostFourRegArgs`), so `disasm-check` can follow it.
    ///
    /// # Safety
    /// The handler contract of `JumpLoop`; `cx` is a `Cx`.
    #[unsafe(naked)]
    pub(crate) fn jump_loop(cx: *mut NativeCx, pc: *const u8, fp: *mut u64, acc: u64) {
        clear_then!(handler, super::sibling::cold::JumpLoop)
    }
}

#[cfg(feature = "become")]
conv_fns! { handler:
    /// The jump form of the `JumpLoop` cold handler of the `become` table.
    ///
    /// # Safety
    /// As [`jump_loop`].
    #[unsafe(naked)]
    pub(crate) fn jump_loop_become(cx: *mut NativeCx, pc: *const u8, fp: *mut u64, acc: u64) {
        clear_then!(handler, super::tail::cold::JumpLoop)
    }
}

conv_fns! { vm:
    /// The jump form of `slow::call_polled`.
    ///
    /// # Safety
    /// The arguments are those of a running `slow::call_polled`; `cx` is its `Cx`.
    #[unsafe(naked)]
    pub(crate) fn call_polled(cx: *mut NativeCx, fp: *mut u64, pc: *const u8, acc: u64) {
        clear_then!(vm, call_polled_again)
    }

    fn call_polled_again(cx: *mut NativeCx, fp: *mut u64, pc: *const u8, acc: u64) {
        // SAFETY: the contract of `call_polled`.
        super::slow::call_polled(unsafe { &mut *cx.cast::<Cx>() }, fp, pc, acc)
    }
    /// The jump form of `slow::interrupt`, which does not read its frame argument.
    ///
    /// # Safety
    /// `cx` is the `Cx` of a running `slow::interrupt`.
    #[unsafe(naked)]
    pub(crate) fn interrupt(cx: *mut NativeCx) {
        clear_then!(vm, interrupt_again)
    }

    fn interrupt_again(cx: *mut NativeCx) {
        // SAFETY: the contract of `interrupt`.
        super::slow::interrupt(unsafe { &mut *cx.cast::<Cx>() }, core::ptr::null_mut())
    }

    /// The jump form of `slow::interrupt_at`.
    ///
    /// # Safety
    /// The arguments are those of a running `slow::interrupt_at`; `cx` is its `Cx`.
    #[unsafe(naked)]
    pub(crate) fn interrupt_at(cx: *mut NativeCx, fp: *mut u64, pc: *const u8) {
        clear_then!(vm, interrupt_at_again)
    }

    fn interrupt_at_again(cx: *mut NativeCx, fp: *mut u64, pc: *const u8) {
        // SAFETY: the contract of `interrupt_at`.
        super::slow::interrupt_at(unsafe { &mut *cx.cast::<Cx>() }, fp, pc)
    }
}
