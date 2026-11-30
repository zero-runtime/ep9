//! The process init of the SHA-256 body slot (M15-P1 SRC-HASH; ALLOC-SET design 3.1 item 1,
//! 6.2): one `Once`, at the call site of the set branch's arm init, with no arm test. SET-16
//! car 2 (redesign D-1, D-11): the same `Once` also copies the arm switch `EP9_SET_ARM` once
//! (the car 2 read head only; each merge head of car 2 has no switch).
//!
//! ```text
//!  Isolate::new_with ── set_arm_init() ── ARM = ep9_platform::set_arm::bits()  once per process
//!                    │                   ── the SHA-256 slot of ep9_bytecode   (every arm)
//!                    │                        = the SHA256 pick of ep9_platform::simd
//!                    ── Heap::new
//!  a seam (arm_charcode: C'; arm_to_bool: T') ── one load of ARM & its bit
//! ```
//!
//! The arms of car 2 differ only in the members C' and T'. Every arm (0, S', C', T', 0') sets
//! the slot, as the base of car 2 does, so SRC-HASH is on in every arm. The slot is process
//! state, so no test sets it: the tests read [`sha_body`], and each body is tested by its name
//! in `ep9_platform` and `ep9_bytecode`. A compile before the first isolate (`ep9_cli` compiles
//! the script first) hashes with the scalar body.
//!
//! The arm is one process byte, not a `Runtime` field: a seam of car 2 runs only on a cold or
//! out-of-line path (seam rules R-A and R-B), so it needs no load from the runtime, and the
//! `Runtime` layout (the field offsets that the handlers read) stays the layout of the base.

use std::sync::Once;
use std::sync::atomic::{AtomicU8, Ordering};

use ep9_platform::set_arm::{ARM_0, CHARCODE, TO_BOOL};

/// The arm bits of the process (`ep9_platform::set_arm::bits`), copied once by
/// [`set_arm_init`]; arm 0 before the first isolate. A seam reads it with one relaxed load:
/// the `Once` of [`set_arm_init`] orders the copy before any code of an isolate.
static ARM: AtomicU8 = AtomicU8::new(ARM_0);

/// The first call of the process (`Isolate::new_with`, before `Heap::new`): copies the arm
/// switch into [`ARM`] and sets the SHA-256 body slot of `ep9_bytecode` to [`sha_body`], once.
/// Nothing in `ep9_vm` sets the slot but this call.
pub(crate) fn set_arm_init() {
    static FIRST: Once = Once::new();
    FIRST.call_once(|| {
        ARM.store(ep9_platform::set_arm::bits(), Ordering::Relaxed);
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

/// The arm bits that a seam tests: the process byte [`ARM`].
#[cfg(not(test))]
#[inline(always)]
fn bits() -> u8 {
    ARM.load(Ordering::Relaxed)
}

/// The arm bits that a seam tests, in a test build: the arm of the test thread
/// ([`test_arm::BITS`]), arm S' until [`set_arm_for_test`] picks another. S' turns both members
/// on: the merge-head form that the member tests are written for. A test never sets the process
/// variable.
#[cfg(test)]
#[inline(always)]
fn bits() -> u8 {
    test_arm::BITS.get()
}

/// The C' seam (CHARCODE): true in the arms with its bit (S' and C'). The C' commit reads it on
/// the `charCodeAt` path of `slow::call::call_property::<1>` only, after the host test and the
/// `charCodeAt` test (seam rule R-A), so a call of another host function never reads it. It
/// reads no execution policy (no preset, no feedback mode, no unit: rule 40, M-R9).
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "SET-16 car 2: the C' commit reads the seam")
)]
#[inline(always)]
pub(crate) fn arm_charcode() -> bool {
    bits() & CHARCODE != 0
}

/// The T' seam (TO-BOOL): true in the arms with its bit (S' and T'). The T' commit reads it in
/// the cold body of the 4 ToBoolean opcodes only, after the cell test (seam rule R-A), so the
/// fast bodies (the hot handler bytes) stay the bytes of the base (rule R-B). It reads no
/// execution policy (rule 40, M-R9).
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "SET-16 car 2: the T' commit reads the seam")
)]
#[inline(always)]
pub(crate) fn arm_to_bool() -> bool {
    bits() & TO_BOOL != 0
}

/// Tests only: the arm bits of this thread (`ep9_platform::set_arm`), in place of the process
/// value. Call it on the thread that runs the isolate (in the `on_big_stack` closure).
#[cfg(test)]
pub(crate) fn set_arm_for_test(bits: u8) {
    test_arm::BITS.set(bits);
}

#[cfg(test)]
mod test_arm {
    use core::cell::Cell;

    std::thread_local! {
        /// The arm bits of this thread in a test build: S' until `set_arm_for_test`.
        pub(super) static BITS: Cell<u8> = const { Cell::new(ep9_platform::set_arm::ARM_S) };
    }
}

#[cfg(test)]
mod tests {
    use ep9_platform::set_arm::{ARM_0, ARM_C, ARM_S, ARM_T, CHARCODE, MEMBERS, TO_BOOL};

    use super::{arm_charcode, arm_to_bool, set_arm_for_test};
    use crate::Dispatch;
    use crate::tests::{config, isolate, on_big_stack};

    /// Each arm and the seams it turns on: (bits, C', T'). The last 3 rows are not arms: each
    /// seam reads its own bit and no other, and the bits outside the members (the SET-16 bits
    /// of the car 1 members, 0 to 3, and the bits 6 and 7) turn nothing on.
    const ARMS: [(u8, bool, bool); 7] = [
        (ARM_0, false, false),
        (ARM_S, true, true),
        (ARM_C, true, false),
        (ARM_T, false, true),
        (0x0F, false, false),
        (!MEMBERS, false, false),
        (!MEMBERS | CHARCODE | TO_BOOL, true, true),
    ];

    #[test]
    fn a_test_thread_starts_in_arm_s() {
        on_big_stack(|| {
            let _iso = isolate(config(Dispatch::DEFAULT, false));
            assert_eq!(super::bits(), ARM_S);
            assert!(arm_charcode());
            assert!(arm_to_bool());
        });
    }

    #[test]
    fn each_arm_turns_on_its_seams_only() {
        on_big_stack(|| {
            for (bits, c, t) in ARMS {
                set_arm_for_test(bits);
                assert_eq!(arm_charcode(), c, "arm bits {bits:#x}");
                assert_eq!(arm_to_bool(), t, "arm bits {bits:#x}");
            }
        });
    }

    #[test]
    fn the_test_setter_is_per_thread() {
        on_big_stack(|| {
            set_arm_for_test(ARM_0);
            assert!(!arm_charcode() && !arm_to_bool());
            let other = std::thread::spawn(|| (arm_charcode(), arm_to_bool()))
                .join()
                .unwrap();
            assert_eq!(other, (true, true));
            assert!(!arm_charcode() && !arm_to_bool());
        });
    }

    /// The process byte after the first isolate: the value of the process variable, read once
    /// (`EP9_SET_ARM` unset: arm 0). The test reads it and sets nothing.
    #[test]
    fn the_process_byte_holds_the_switch_after_the_first_isolate() {
        on_big_stack(|| drop(isolate(config(Dispatch::DEFAULT, false))));
        let bits = super::ARM.load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(bits, ep9_platform::set_arm::bits());
        assert_eq!(bits & !MEMBERS, 0, "process arm bits {bits:#x}");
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
}
