//! Clears the dead part of the native stack (H10): zeroes the bytes directly below a stack
//! pointer, so that the conservative scan finds no old cell pointer there.
//!
//! A frame does not write all of its bytes: padding, unused spill slots, the home space of
//! Win64. A word in such a hole keeps the value that an earlier, dead frame left there, and
//! the scan reads it as a root. When the same frames come and go at the same depth, nobody
//! ever overwrites the word. The caller of this module runs at a depth where it is known that
//! everything below is dead, and zeroes it:
//!
//! ```text
//!   high  +------------------------+
//!         | live frames            |
//!   sp -> +------------------------+  the caller's stack pointer
//!         | dead: zeroed           |  STACK_CLEAR_BYTES, or down to `limit`
//!         +------------------------+
//!         | dead: left as it is    |
//!   low   +------------------------+
//! ```
//!
//! | Function | For | `limit` in | Changes |
//! |---|---|---|---|
//! | [`clear_dead_stack`] | a call from Rust | the first argument | what a C function may change |
//! | [`clear_dead_stack_raw`] | a call from `naked_asm!` code that keeps its argument registers | aarch64 x9, x86-64 r10 | aarch64 x9-x11, x30, v0, flags; x86-64 rax, r10, r11, xmm0, flags |
//!
//! - Both are leaves with no frame: a frame of their own would hide the words right below the
//!   caller, and those are the ones that matter.
//! - The stack pointer moves down with the stores and comes back at the end. So each store is
//!   at or above the stack pointer: a signal handler, a main thread stack that grows on a
//!   fault, and Valgrind accept it. It moves by 64 bytes at a time, from high to low, so the
//!   guard page of a Windows stack is touched in order.
//! - Red zone (SysV x86-64, macOS arm64): a function that makes a call keeps no data there,
//!   so nothing of the caller is lost.
//! - Win64: the 32 bytes of home space above the return address belong to the callee, so
//!   [`clear_dead_stack`] zeroes them too.
//! - Unwind info: DWARF CFI on ELF and Mach-O. Windows has none: the functions save nothing
//!   and cannot fault above `limit`, so no exception starts in them. A profiler that stops a
//!   thread inside the loop may lose that one sample.
//! - Under Miri, and on a target with no routine, both do nothing.

/// The bytes that one clear zeroes below the caller's stack pointer.
///
/// Measured on macOS arm64 (release, GC before every allocation, 14 small programs over the
/// slow paths): a GC starts its scan 0.5 to 2.5 KiB below the interpreter handler, 4.0 KiB in
/// `JSON.parse` with a reviver and 4.9 KiB in `eval`. A build without optimizations has far
/// larger frames (17 KiB from a loop to the body of a host function that it calls). A multiple
/// of 64.
pub const STACK_CLEAR_BYTES: usize = if cfg!(debug_assertions) {
    32 << 10
} else {
    8 << 10
};

const _: () = assert!(STACK_CLEAR_BYTES.is_multiple_of(64));

/// Zeroes the dead stack below the caller: `[max(sp - STACK_CLEAR_BYTES, limit), sp)` with `sp`
/// the caller's stack pointer. Up to 63 bytes right above `limit` stay. Nothing is written if
/// `sp` is below `limit`.
///
/// # Safety
/// The stack of this thread is writable from `limit` up (a guard page that grows the stack
/// counts as writable).
#[cfg(all(target_arch = "aarch64", not(miri)))]
#[unsafe(naked)]
pub unsafe extern "C" fn clear_dead_stack(limit: usize) {
    core::arch::naked_asm!(
        ".cfi_startproc",
        "mov x9, x0",
        "b {raw}",
        ".cfi_endproc",
        raw = sym clear_dead_stack_raw,
    )
}

/// Zeroes the dead stack below the caller: `[max(sp - STACK_CLEAR_BYTES, limit), sp)` with `sp`
/// the caller's stack pointer. Up to 63 bytes right above `limit` stay. Nothing is written if
/// `sp` is below `limit`.
///
/// # Safety
/// The stack of this thread is writable from `limit` up (a guard page that grows the stack
/// counts as writable).
#[cfg(all(target_arch = "x86_64", not(windows), not(miri)))]
#[unsafe(naked)]
pub unsafe extern "C" fn clear_dead_stack(limit: usize) {
    core::arch::naked_asm!(
        ".cfi_startproc",
        "mov r10, rdi",
        "jmp {raw}",
        ".cfi_endproc",
        raw = sym clear_dead_stack_raw,
    )
}

/// Zeroes the dead stack below the caller: `[max(sp - STACK_CLEAR_BYTES, limit), sp)` with `sp`
/// the caller's stack pointer, and the 32 bytes of home space that the caller gives it. Up to
/// 63 bytes right above `limit` stay. Nothing is written below `sp` if `sp` is below `limit`.
///
/// # Safety
/// The stack of this thread is writable from `limit` up (a guard page that grows the stack
/// counts as writable).
#[cfg(all(target_arch = "x86_64", windows, not(miri)))]
#[unsafe(naked)]
pub unsafe extern "C" fn clear_dead_stack(limit: usize) {
    core::arch::naked_asm!(
        "xorps xmm0, xmm0",
        "movups xmmword ptr [rsp + 8], xmm0",
        "movups xmmword ptr [rsp + 24], xmm0",
        "mov r10, rcx",
        "jmp {raw}",
        raw = sym clear_dead_stack_raw,
    )
}

/// Does nothing here: no routine for this target, or Miri.
///
/// # Safety
/// None needed; `unsafe` as the other forms.
#[cfg(any(miri, not(any(target_arch = "aarch64", target_arch = "x86_64"))))]
pub unsafe extern "C" fn clear_dead_stack(_limit: usize) {}

/// Does nothing here, as [`clear_dead_stack`]: the name that `naked_asm!` code links to.
///
/// # Safety
/// As [`clear_dead_stack`].
#[cfg(any(miri, not(any(target_arch = "aarch64", target_arch = "x86_64"))))]
pub unsafe extern "C" fn clear_dead_stack_raw() {}

/// [`clear_dead_stack`] with `limit` in x9. Changes x9-x11, x30 (the call), v0 and the flags
/// only.
///
/// # Safety
/// As [`clear_dead_stack`]; only assembly calls it, with `limit` in x9.
#[cfg(all(target_arch = "aarch64", not(miri)))]
#[unsafe(naked)]
pub unsafe extern "C" fn clear_dead_stack_raw() {
    core::arch::naked_asm!(
        ".cfi_startproc",
        // x10: the stack pointer to give back.
        "mov x10, sp",
        ".cfi_def_cfa_register x10",
        // x9: the low end. x11: the bytes left, less 64 (signed: `limit` may be above sp).
        "sub x11, x10, #{bytes}",
        "cmp x11, x9",
        "csel x9, x11, x9, hi",
        "sub x11, x10, x9",
        "movi v0.2d, #0",
        "subs x11, x11, #64",
        "b.lt 3f",
        "2:",
        "stp q0, q0, [sp, #-32]!",
        "stp q0, q0, [sp, #-32]!",
        "subs x11, x11, #64",
        "b.ge 2b",
        "3:",
        "mov sp, x10",
        ".cfi_def_cfa_register sp",
        "ret",
        ".cfi_endproc",
        bytes = const STACK_CLEAR_BYTES,
    )
}

/// [`clear_dead_stack`] with `limit` in r10. Changes rax, r10, r11, xmm0 and the flags only.
/// The word right below the caller's stack pointer holds the return address, not zero.
///
/// # Safety
/// As [`clear_dead_stack`]; only assembly calls it, with `limit` in r10.
#[cfg(all(target_arch = "x86_64", not(miri)))]
#[unsafe(naked)]
pub unsafe extern "C" fn clear_dead_stack_raw() {
    core::arch::naked_asm!(
        #[cfg(not(windows))]
        ".cfi_startproc",
        // r11: the stack pointer to give back; [r11] is the return address.
        "mov r11, rsp",
        #[cfg(not(windows))]
        ".cfi_def_cfa_register r11",
        // r10: the low end. rax: the bytes left, less 64 (signed: `limit` may be above rsp).
        "lea rax, [rsp - {bytes}]",
        "cmp rax, r10",
        "cmova r10, rax",
        "mov rax, rsp",
        "sub rax, r10",
        "xorps xmm0, xmm0",
        "sub rax, 64",
        "jl 3f",
        "2:",
        "sub rsp, 64",
        "movups xmmword ptr [rsp + 48], xmm0",
        "movups xmmword ptr [rsp + 32], xmm0",
        "movups xmmword ptr [rsp + 16], xmm0",
        "movups xmmword ptr [rsp], xmm0",
        "sub rax, 64",
        "jge 2b",
        "3:",
        "mov rsp, r11",
        #[cfg(not(windows))]
        ".cfi_def_cfa_register rsp",
        "ret",
        #[cfg(not(windows))]
        ".cfi_endproc",
        bytes = const STACK_CLEAR_BYTES,
    )
}
