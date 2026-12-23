//! The budget GC at an interrupt poll, with a clear stack below it (H10; `ep9_heap` css.rs says
//! why, `Heap::gc_asked` when, `ep9_platform::stack_clear` how).
//!
//! The GC reads the native stack conservatively, so a word that an old frame left in a hole of a
//! newer frame (padding, an unused spill slot) is a root. The slow functions come and go at one
//! depth below the handler, and their frames have such holes. If the GC runs in an allocation of
//! one of them, it can find the address of a dead cell there, in each round of a program again;
//! if that cell is a node of a list or a tree, all that it leads to stays, and the heap grows.
//!
//! A T0 handler runs at one constant depth, and everything below it is dead when it polls. So an
//! allocation that spends the budget only asks for the GC, and the next poll of a loop clears the
//! dead stack and runs it:
//!
//! ```text
//! alloc_slow: budget spent --> Heap::gc_asked, no GC
//! JumpLoop --units out--> cold handler --> slow::interrupt_at --no GC waits--> the poll
//!                                             |  tail call, no frame
//!                                             v
//!                          gc_at_loop: clears below the cold handler --> the GC --> the poll
//! T1 code  --units out--> rt_poll_loop, rt_poll --> clear_then_*: the same (native.rs)
//! ```
//!
//! | Poll | With a GC that waits |
//! |---|---|
//! | a loop back edge (T0, T1), `RuntimeTable::poll` | the GC runs, then the poll |
//! | a call from T0, a function entry from Rust, the loops of builtins (`slow::interrupt`) | no GC: some callers are no GC point, and the frames above hide their holes. The next polls come after 1 unit each (`Heap::poll_units`), so the next back edge runs it |
//! | none for 1/16 of the budget, or a cell of more than a page | the GC runs in the allocation, as it did before |
//!
//! - **No frame between the handler and the clear.** The words that matter lie 100 to 300 bytes
//!   below the handler. So `slow::interrupt_at` makes a tail call of a naked function, which clears
//!   from the stack pointer of its caller down, keeps the argument registers and jumps on. A debug
//!   build has a frame more, which hides its own holes.
//! - **Cost.** The hot paths do not change: the test of the units was there. A poll pays one load
//!   and one branch. A clear is about 520 instructions on aarch64 and 910 on x86-64, one per GC.
//! - **Not cleared:** a hole of a frame that is live at the poll (the cold handler; a builtin
//!   that calls back into JS), and a callee-saved register.
//! - `Cx::native_limit` is the low end of a clear, so it stays above the guard page.

use super::Cx;
use crate::layout::NativeCx;

/// The body of a naked function: clears the dead stack below the stack pointer at entry, down to
/// `Cx::native_limit`, then jumps to `$to` with the arguments as they came. No frame, and no
/// unwind info on Windows, as `ep9_platform::stack_clear`. The convention of both functions:
/// `vm` = the C one of the target (Win64 passes the `Cx` in rcx), `native` = the one of the
/// runtime table (`sysv64` on x86-64).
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
    (native, $to:path) => {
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

/// Defines functions with the C convention: `C-unwind` where a panic unwinds (a test that
/// catches a panic of the GC), else `C`: with `panic = "abort"` a call of a `C-unwind` function
/// gets a landing pad, and then it is no tail call.
macro_rules! c_fns {
    (@ $abi:literal $($(#[$m:meta])* $vis:vis fn $name:ident($($a:ident: $t:ty),*) $body:block)*) => {$(
        $(#[$m])*
        $vis unsafe extern $abi fn $name($($a: $t),*) -> u64 $body
    )*};
    ($($f:tt)*) => {
        #[cfg(panic = "unwind")]
        c_fns!(@ "C-unwind" $($f)*);
        #[cfg(not(panic = "unwind"))]
        c_fns!(@ "C" $($f)*);
    };
}

c_fns! {
    /// Clears the dead stack below the caller of `slow::interrupt_at`, then runs the GC that
    /// waits and the poll (`slow::gc_then_interrupt_at`). True bits, or 0 when the isolate
    /// terminates.
    ///
    /// # Safety
    /// A tail call of `slow::interrupt_at` with its arguments; `cx` is its `Cx`. `native_limit`
    /// lies above the low end of the stack of this thread (`isolate.rs` `native_margin`).
    #[unsafe(naked)]
    pub(crate) fn gc_at_loop(cx: *mut NativeCx, fp: *mut u64, pc: *const u8) {
        clear_then!(vm, gc_at_loop_cleared)
    }

    fn gc_at_loop_cleared(cx: *mut NativeCx, fp: *mut u64, pc: *const u8) {
        // SAFETY: the contract of `gc_at_loop`, the only caller.
        super::slow::gc_then_interrupt_at(unsafe { &mut *cx.cast::<Cx>() }, fp, pc)
    }
}
