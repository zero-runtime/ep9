//! The entry of the T0 dispatch on Win64: the handlers start with zero in the callee-saved
//! registers.
//!
//! ```text
//! Rust caller: r15 = pointer to a live cell X        (a local of the caller, for the whole run)
//!   run --> ep9_enter_t0: saves rbx, rbp, r12-r15, sets them to 0 --> handler --> handler ...
//!                            each slow function: push r15          before: X, now: 0
//! ```
//!
//! No handler reads these registers, but each Rust function that a handler calls saves them to
//! its frame. Without this entry a program had the same few pointers of its callers written to
//! the same stack places again and again. That is harmless as long as the word stays whole. But
//! the next function with a frame there can have a slot of one byte (a `bool`, a tag) in that
//! word, and it leaves the other 7 bytes: the pointer to X with its low byte zeroed names the
//! cell below X. If a third function has a hole there, the conservative scan (H10) reads that
//! word as a root in every GC. On windows-x64 it kept one dead node of a splay tree, and the
//! 1.3 GB of dead nodes behind it, in about one of three runs.

#[cfg(all(windows, target_arch = "x86_64"))]
use super::{Cx, Handler};

/// Defines the entry with the calling convention of [`Handler`].
#[cfg(all(windows, target_arch = "x86_64"))]
macro_rules! enter_t0 {
    ($abi:literal) => {
        /// Calls the handler `h` with `(cx, pc, fp, acc)`, with zero in rbx, rbp and r12-r15.
        ///
        /// # Safety
        /// The contract of `h`.
        #[unsafe(no_mangle)]
        #[unsafe(naked)]
        pub(super) unsafe extern $abi fn ep9_enter_t0(
            cx: &mut Cx,
            pc: *const u8,
            fp: *mut u64,
            acc: u64,
            h: Handler,
        ) -> u64 {
            core::arch::naked_asm!(
                ".seh_proc ep9_enter_t0",
                "push rbx",
                ".seh_pushreg rbx",
                "push rbp",
                ".seh_pushreg rbp",
                "push r12",
                ".seh_pushreg r12",
                "push r13",
                ".seh_pushreg r13",
                "push r14",
                ".seh_pushreg r14",
                "push r15",
                ".seh_pushreg r15",
                // Entry rsp is 8 mod 16; 6 pushes and 8 bytes make it 16-aligned for the call.
                "sub rsp, 8",
                ".seh_stackalloc 8",
                ".seh_endprologue",
                "xor ebx, ebx",
                "xor ebp, ebp",
                "xor r12d, r12d",
                "xor r13d, r13d",
                "xor r14d, r14d",
                "xor r15d, r15d",
                "call r8",
                "add rsp, 8",
                "pop r15",
                "pop r14",
                "pop r13",
                "pop r12",
                "pop rbp",
                "pop rbx",
                "ret",
                ".seh_endproc",
            )
        }
    };
}
#[cfg(all(windows, target_arch = "x86_64", panic = "unwind"))]
enter_t0!("sysv64-unwind");
#[cfg(all(windows, target_arch = "x86_64", not(panic = "unwind")))]
enter_t0!("sysv64");
