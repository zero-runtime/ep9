//! The process init of the SHA-256 body slot (M15-P1 SRC-HASH; ALLOC-SET design 3.1 item 1,
//! 6.2): one `Once`, at the call site of the set branch's arm init, with no arm test. Car 3
//! (the K set; its design 1.3, 2.1): the same `Once` also copies the arm switch `EP9_SET_ARM`
//! once (the car 3 read head only; each merge head of car 3 has no switch).
//!
//! ```text
//!  Isolate::new_with ── set_arm_init() ── ARM = ep9_platform::set_arm::bits()  once per process
//!                    │                   │    (a bad value ends the process here: exit 2)
//!                    │                   ── the SHA-256 slot of ep9_bytecode   (every arm)
//!                    │                        = the SHA256 pick of ep9_platform::simd
//!                    │                   ── ep9_heap::set_huge_pages(bit THP)  (the THP probe)
//!                    ── Heap::new             (THP: madvise of the heap part, 2 MiB commits)
//!                    ── ops::cx_table: bits() & (MEGA_LEAN | NL1) picks the handler set
//! ```
//!
//! Every arm sets the slot, as the base of car 3 does, so SRC-HASH is on in every arm. The slot
//! is process state, so no test sets it: the tests read [`sha_body`], and each body is tested by
//! its name in `ep9_platform` and `ep9_bytecode`. A compile before the first isolate (`ep9_cli`
//! compiles the script first) hashes with the scalar body.
//!
//! The arm is one process byte, not a `Runtime` field (the car 2 form): it is read only out of
//! line (`cx_table` once per isolate; the members' run-time tests sit in functions that are
//! not inlined into a handler, car 3 design rule S), so no handler loads it, and the `Runtime`
//! layout (the field offsets that the handlers read) stays the layout of the base.

use std::sync::Once;
use std::sync::atomic::{AtomicU8, Ordering};

use ep9_platform::set_arm::ARM_0;

/// The arm bits of the process (`ep9_platform::set_arm::bits`), copied once by
/// [`set_arm_init`]; arm 0 before the first isolate. A reader loads it with one relaxed load:
/// the `Once` of [`set_arm_init`] orders the copy before any code of an isolate.
static ARM: AtomicU8 = AtomicU8::new(ARM_0);

/// The first call of the process (`Isolate::new_with`, before `Heap::new`): copies the arm
/// switch into [`ARM`] (a value that is not a value of the switch ends the process,
/// `ep9_platform::set_arm::bits`) and sets the SHA-256 body slot of `ep9_bytecode` to
/// [`sha_body`], once. Nothing in `ep9_vm` sets the slot but this call.
pub(crate) fn set_arm_init() {
    static FIRST: Once = Once::new();
    FIRST.call_once(|| {
        let bits = ep9_platform::set_arm::bits();
        ARM.store(bits, Ordering::Relaxed);
        // The THP probe (car 3 design 7.2): the heaps of this process (the first one is made
        // right after this call) take the huge page mode of the process arm. A test build reads
        // the process value too (not the arm of a test thread): a test run with
        // `EP9_SET_ARM=10` runs every heap of the test binary in THP mode.
        ep9_heap::set_huge_pages(bits & ep9_platform::set_arm::THP != 0);
        if let Some(body) = sha_body() {
            let _ = ep9_bytecode::sha256::set_body(body);
        }
    });
}

/// The SHA-256 body of the slot: the SHA256 pick of this process
/// (`ep9_platform::simd::sha256_slot_body`), or `None` when the pick is the scalar body (the
/// slot stays unset: the scalar loop).
fn sha_body() -> Option<ep9_bytecode::sha256::BlockBody> {
    ep9_platform::simd::sha256_slot_body()
}

/// The arm bits: the process byte [`ARM`]. Readers: `interp::ops::cx_table` (once per isolate)
/// and [`on`].
#[cfg(not(test))]
#[inline(always)]
pub(crate) fn bits() -> u8 {
    ARM.load(Ordering::Relaxed)
}

/// The arm bits in a test build: the arm of the test thread ([`test_arm::BITS`]), arm 0 until
/// [`set_arm_for_test`] picks another, so a test of the base runs the base handlers. A test
/// never sets the process variable.
#[cfg(test)]
#[inline(always)]
pub(crate) fn bits() -> u8 {
    test_arm::BITS.get()
}

/// True in the arms with `bit` (one of `ep9_platform::set_arm::{MEGA_LEAN, NL1, LIST_FIT, THP}`).
/// For a run-time test in code that is not inlined into an `ep9h__` handler, after the trigger
/// test of its member (car 3 design rule S, seam rule R-A). It reads no execution policy (no
/// preset, no feedback mode, no unit: rule 40, M-R9).
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "car 3: the member commits (MEGA-LEAN, THP) read the bits at their seams"
    )
)]
#[inline(always)]
pub(crate) fn on(bit: u8) -> bool {
    bits() & bit != 0
}

/// Tests only: the arm bits of this thread (`ep9_platform::set_arm`), in place of the process
/// value. Call it on the thread that runs the isolate (in the `on_big_stack` closure) and
/// before the isolate is made: `ops::cx_table` copies the table then.
#[cfg(test)]
pub(crate) fn set_arm_for_test(bits: u8) {
    test_arm::BITS.set(bits);
}

#[cfg(test)]
mod test_arm {
    use core::cell::Cell;

    std::thread_local! {
        /// The arm bits of this thread in a test build: arm 0 until `set_arm_for_test`.
        pub(super) static BITS: Cell<u8> = const { Cell::new(ep9_platform::set_arm::ARM_0) };
    }
}

#[cfg(test)]
mod tests {
    use ep9_platform::set_arm::{ARM_0, BUILT, JIT_LEAN2, LIST_FIT, MEGA_LEAN, NL1, THP};

    use super::{on, set_arm_for_test};
    use crate::Dispatch;
    use crate::tests::{config, isolate, on_big_stack};

    #[test]
    fn a_test_thread_starts_in_arm_0() {
        on_big_stack(|| {
            let _iso = isolate(config(Dispatch::DEFAULT, false));
            assert_eq!(super::bits(), ARM_0);
            for b in [MEGA_LEAN, NL1, LIST_FIT, JIT_LEAN2, THP] {
                assert!(!on(b), "bit {b:#x}");
            }
        });
    }

    #[test]
    fn each_arm_turns_on_its_bits_only() {
        on_big_stack(|| {
            for bits in 0..=BUILT {
                set_arm_for_test(bits);
                assert_eq!(super::bits(), bits);
                for b in [MEGA_LEAN, NL1, LIST_FIT, JIT_LEAN2, THP] {
                    assert_eq!(on(b), bits & b != 0, "arm {bits:#04x} bit {b:#x}");
                }
            }
        });
    }

    #[test]
    fn the_test_setter_is_per_thread() {
        on_big_stack(|| {
            set_arm_for_test(MEGA_LEAN | NL1);
            assert!(on(MEGA_LEAN) && on(NL1));
            let other = std::thread::spawn(|| (super::bits(), on(MEGA_LEAN)))
                .join()
                .unwrap();
            assert_eq!(other, (ARM_0, false));
            assert!(on(MEGA_LEAN) && on(NL1));
        });
    }

    /// The process byte after the first isolate: the value of the process variable, read once
    /// (`EP9_SET_ARM` unset: arm 0). The test reads it and sets nothing.
    #[test]
    fn the_process_byte_holds_the_switch_after_the_first_isolate() {
        on_big_stack(|| drop(isolate(config(Dispatch::DEFAULT, false))));
        let bits = super::ARM.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(bits, ep9_platform::set_arm::bits());
        assert_eq!(bits & !BUILT, 0, "process arm bits {bits:#x}");
    }

    /// The body of the slot gives the scalar digest (the corpus line in short: the corpus
    /// digest test runs the scalar body and the pick).
    #[test]
    fn the_sha_body_gives_the_scalar_digest() {
        use ep9_bytecode::sha256::{scalar_blocks, sha256_with, to_hex};
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let data: Vec<u8> = (0..4099u32).map(|i| (i * 31 + 7) as u8).collect();
        let body = super::sha_body().unwrap_or(scalar_blocks);
        assert_eq!(to_hex(&sha256_with(body, b"abc")), abc);
        assert_eq!(sha256_with(body, &data), sha256_with(scalar_blocks, &data));
    }

    /// The slot of this process after its first isolate: set exactly when the pick is a SIMD
    /// body, in every arm. Only `set_arm_init` sets the slot in this test binary; the test reads
    /// it and sets nothing.
    #[test]
    fn the_slot_holds_the_pick_after_the_first_isolate() {
        on_big_stack(|| drop(isolate(config(Dispatch::DEFAULT, false))));
        assert_eq!(
            ep9_bytecode::sha256::body_is_set(),
            super::sha_body().is_some()
        );
    }

    /// The THP probe (car 3 design 7.2): after the first isolate, the heap's huge page mode is
    /// the THP bit of the process arm (`EP9_SET_ARM`; off when it is not set). The test reads it
    /// and sets nothing.
    #[test]
    fn the_heap_huge_page_mode_is_the_thp_bit_of_the_process_arm() {
        on_big_stack(|| drop(isolate(config(Dispatch::DEFAULT, false))));
        assert_eq!(
            ep9_heap::huge_pages(),
            ep9_platform::set_arm::bits() & THP != 0
        );
    }
}
