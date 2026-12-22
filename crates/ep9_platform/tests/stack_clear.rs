//! The clear of the dead stack (`stack_clear.rs`): which words below the caller are zero after
//! it, and which are untouched.
//!
//! One `asm!` block paints [`PAINT`] bytes below the stack pointer, moves the stack pointer down by
//! [`TOP`] bytes (so the lowest [`TOP`] bytes of the "caller" are painted too), calls the
//! routine, and copies all of the painted words to the heap. No Rust code runs between the
//! steps, so every word of the copy is exact.
//!
//! | Test | Checks |
//! |---|---|
//! | `words_below_are_zero_and_words_above_stay` | with a far limit: `STACK_CLEAR_BYTES` below the caller are zero, the words above and further down are not touched |
//! | `the_clear_stops_at_the_limit` | limits inside the range, at the stack pointer and above it: nothing below the limit changes |
//! | `every_page_of_a_new_stack_is_touched_in_order` | a new thread whose stack below was never used (the guard page of Windows) |

#![cfg(all(not(miri), any(target_arch = "aarch64", target_arch = "x86_64")))]

use ep9_platform::{STACK_CLEAR_BYTES, clear_dead_stack, current_thread_stack_bounds, load_word};

/// The painted bytes below the stack pointer of the test.
const PAINT: usize = 2 * STACK_CLEAR_BYTES;
/// The painted bytes that belong to the caller of the routine (the home space of Win64 too).
const TOP: usize = 64;
const PATTERN: usize = 0x5AA5_C33C_0FF0_9669;
/// The bytes of home space right above the stack pointer that the routine zeroes.
const HOME: isize = if cfg!(windows) { 32 } else { 0 };
/// The bytes right below the stack pointer that the call itself writes (the return address).
const RET: isize = if cfg!(target_arch = "x86_64") { 8 } else { 0 };

/// Paints, clears with `limit` = the caller's stack pointer - `room`, and gives the painted
/// words from the lowest address up.
#[inline(never)]
fn paint_clear_copy(room: isize) -> Vec<usize> {
    let mut words = vec![0usize; PAINT / 8];
    let out = words.as_mut_ptr();
    // SAFETY: the block writes only below its stack pointer, where nothing is live (no
    // `nostack`, so no red zone), from high to low; it moves the stack pointer back; the copy
    // writes `PAINT` bytes to `words`. The test thread has far more than `PAINT` bytes of stack.
    // `clear_dead_stack` is a C function without a frame, and every register that a C function may
    // change is a clobber.
    // Registers that the call keeps hold the values that live across it: x20-x23, r12-r14.
    #[cfg(target_arch = "aarch64")]
    unsafe {
        core::arch::asm!(
            "sub x23, sp, #{paint}",
            "mov x21, sp",
            "2: str x1, [x21, #-8]!",
            "cmp x21, x23",
            "b.hi 2b",
            "sub sp, sp, #{top}",
            "sub x0, sp, x0",
            "bl {clear}",
            "add sp, sp, #{top}",
            "mov x22, sp",
            "3: ldr x23, [x21], #8",
            "str x23, [x20], #8",
            "cmp x21, x22",
            "b.lo 3b",
            paint = const PAINT,
            top = const TOP,
            clear = sym clear_dead_stack,
            in("x0") room,
            in("x1") PATTERN,
            inout("x20") out => _,
            out("x21") _,
            out("x22") _,
            out("x23") _,
            clobber_abi("C"),
        );
    }
    // SAFETY: as above.
    #[cfg(target_arch = "x86_64")]
    unsafe {
        core::arch::asm!(
            "lea rcx, [rsp - {paint}]",
            "mov r12, rsp",
            "2:",
            "sub r12, 8",
            "mov qword ptr [r12], rax",
            "cmp r12, rcx",
            "ja 2b",
            "sub rsp, {top}",
            // The first argument: rdi (SysV) or rcx (Win64).
            "mov rcx, rsp",
            "sub rcx, rdx",
            "mov rdi, rcx",
            "call {clear}",
            "add rsp, {top}",
            "3:",
            "mov r14, qword ptr [r12]",
            "mov qword ptr [r13], r14",
            "add r12, 8",
            "add r13, 8",
            "cmp r12, rsp",
            "jb 3b",
            paint = const PAINT,
            top = const TOP,
            clear = sym clear_dead_stack,
            in("rax") PATTERN,
            in("rdx") room,
            out("r12") _,
            inout("r13") out => _,
            out("r14") _,
            out("rdi") _,
            clobber_abi("C"),
        );
    }
    words
}

/// Checks each word of `paint_clear_copy(room)`: `room` is the space from the limit up to the
/// caller's stack pointer.
fn check(room: isize) {
    let words = paint_clear_copy(room);
    // The routine measures from its own stack pointer, in steps of 64 bytes.
    let zeroed = (STACK_CLEAR_BYTES as isize).min((room - RET).max(0)) / 64 * 64;
    for (i, &w) in words.iter().enumerate() {
        // The distance of the word from the stack pointer of the caller.
        let at = (8 * i + TOP) as isize - PAINT as isize;
        let zero = (0..HOME).contains(&at) || (-RET - zeroed..-RET).contains(&at);
        if (-RET..0).contains(&at) {
            // The return address of the call: no zero, and no old word.
            assert_ne!(w, PATTERN, "room {room}, word at {at}");
        } else {
            let want = if zero { 0 } else { PATTERN };
            assert_eq!(w, want, "room {room}, word at {at}: {w:#x}");
        }
    }
}

#[test]
fn words_below_are_zero_and_words_above_stay() {
    check(1 << 20);
}

#[test]
fn the_clear_stops_at_the_limit() {
    for room in [6000, 4096, 1000, 128, 72, 64, 8, 0, -4096] {
        check(room);
    }
}

#[test]
fn every_page_of_a_new_stack_is_touched_in_order() {
    std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(|| {
            let bounds = current_thread_stack_bounds().unwrap();
            let sp = ep9_platform::stack_pointer();
            // SAFETY: the limit is 256 KiB above the low end of this thread's stack.
            unsafe { clear_dead_stack(bounds.low + (256 << 10)) };
            // SAFETY: the clear just wrote this word, below the frame of this function.
            assert_eq!(unsafe { load_word((sp - STACK_CLEAR_BYTES) & !7) }, 0);
        })
        .unwrap()
        .join()
        .unwrap();
}
