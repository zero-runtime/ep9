//! The arm switch of SET-16 car 2 (redesign D-1; section 7 step 9): `EP9_SET_ARM`, read once
//! per process. The car 2 read head only: each merge head of car 2 has no such module.
//!
//! ```text
//!  EP9_SET_ARM   arm   members on                                  bits
//!  0, not set,   0     none: the base of car 2 (the car 1 merge    ARM_0 = 0
//!  other text          head, CTOR-FIT, SHAPE-CACHE, SRC-HASH on)
//!                      (P, A, s, c, t and any other text: arm 0)
//!  S             S'    C' and T' (CHARCODE', TO-BOOL')             ARM_S = CHARCODE | TO_BOOL (0x30)
//!  C             C'    C' only                                     ARM_C = CHARCODE (0x10)
//!  T             T'    T' only (a report arm)                      ARM_T = TO_BOOL (0x20)
//!  0 again       0'    none: the A/A arm, the same binary and the same value as 0; the box
//!                      runner tells the 2 runs apart by its own arm label (a0 / a0p), never
//!                      by this value, so the environment is the same in both
//!
//!  bits()  ── one OnceLock: the one engine read of the name
//!    └─ ep9_vm::set_arm_init (Isolate::new_with, before Heap::new): the first call of the
//!       process copies the bits into one process byte; a seam (set_arm_init::arm_charcode,
//!       set_arm_init::arm_to_bool) tests one bit of that byte
//! ```
//!
//! The bit of each member is fixed here. The car 1 members are always on in the base of car 2,
//! so they have no bit: the bits 0 to 3 (their SET-16 bits) are in no arm, and nothing reads
//! them. CHARCODE and TO-BOOL keep their SET-16 bits (4 and 5).
//! The value never reaches `ExecOptions`, `ExecPolicy`, a fact, a unit or a bytecode stream
//! (M-R9). Tests never set the variable: a test of `ep9_vm` sets the arm of its own thread.

use std::ffi::OsStr;
use std::sync::OnceLock;

/// The environment variable of the switch.
pub const NAME: &str = "EP9_SET_ARM";

/// CHARCODE (C'): the `charCodeAt` arm of the 1-argument method call (`ep9_vm`
/// `set_arm_init::arm_charcode`).
pub const CHARCODE: u8 = 1 << 4;
/// TO-BOOL (T'): the cell test in the cold body of the ToBoolean opcodes (`ep9_vm`
/// `set_arm_init::arm_to_bool`).
pub const TO_BOOL: u8 = 1 << 5;

/// Every member bit of car 2.
pub const MEMBERS: u8 = CHARCODE | TO_BOOL;

/// Arm 0: no member on (arm 0' is a second run of it).
pub const ARM_0: u8 = 0;
/// Arm S': both members on (the first arm of the fallback order): 0x30.
pub const ARM_S: u8 = CHARCODE | TO_BOOL;
/// Arm C': CHARCODE only (the second arm of the fallback order): 0x10.
pub const ARM_C: u8 = CHARCODE;
/// Arm T': TO-BOOL only (a report arm, never a merge arm): 0x20.
pub const ARM_T: u8 = TO_BOOL;

/// The arm bits of one value of [`NAME`]: `S`, `C` and `T` (exactly 1 byte each) name their
/// arm; anything else (`0`, no value, `P`, `A`, any other text) is arm 0.
pub fn bits_of(value: Option<&OsStr>) -> u8 {
    match value.map(OsStr::as_encoded_bytes) {
        Some(b"S") => ARM_S,
        Some(b"C") => ARM_C,
        Some(b"T") => ARM_T,
        _ => ARM_0,
    }
}

/// The arm bits of this process: [`NAME`] read at the first call, then the same value.
pub fn bits() -> u8 {
    static BITS: OnceLock<u8> = OnceLock::new();
    *BITS.get_or_init(|| bits_of(std::env::var_os(NAME).as_deref()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn each_value_names_its_arm_and_any_other_text_is_arm_0() {
        let v = |s: &str| bits_of(Some(OsString::from(s).as_os_str()));
        assert_eq!(bits_of(None), ARM_0);
        assert_eq!(v("0"), ARM_0);
        assert_eq!(v("S"), CHARCODE | TO_BOOL);
        assert_eq!(v("S"), 0x30);
        assert_eq!(v("S"), MEMBERS);
        assert_eq!(v("C"), CHARCODE);
        assert_eq!(v("C"), 0x10);
        assert_eq!(v("T"), TO_BOOL);
        assert_eq!(v("T"), 0x20);
        // P (car 1: always on in the base), A and the lower case are not values of car 2; 0' is
        // the value 0 again, never a value of its own.
        for other in [
            "", "P", "A", "s", "c", "t", "p", "SS", "CC", "TT", "SC", "CT", " S", "S ", " C", "C ",
            " T", "T ", "1", "B", "0'", "S'", "C'", "T'",
        ] {
            assert_eq!(v(other), ARM_0, "{other:?}");
        }
    }

    #[test]
    fn the_arms_differ_only_in_their_members() {
        assert_eq!(ARM_0 & MEMBERS, 0);
        assert_eq!(ARM_S, ARM_C | ARM_T);
        assert_eq!(ARM_C & ARM_T, 0);
        assert_eq!((ARM_0, ARM_S, ARM_C, ARM_T), (0x00, 0x30, 0x10, 0x20));
        // One bit per member, at the SET-16 places; the bits 0 to 3 are in no arm.
        let bits = [CHARCODE, TO_BOOL];
        assert!(bits.iter().all(|b| b.count_ones() == 1));
        assert_eq!(bits.iter().fold(0, |a, b| a | b), MEMBERS);
        assert_eq!(bits, [16, 32]);
        for arm in [ARM_0, ARM_S, ARM_C, ARM_T] {
            assert_eq!(arm & 0x0F, 0, "{arm:#x}");
            assert_eq!(arm & !MEMBERS, 0, "{arm:#x}");
        }
    }

    #[test]
    fn bits_reads_the_process_value_once() {
        let first = bits();
        assert_eq!(first, bits_of(std::env::var_os(NAME).as_deref()));
        assert_eq!(bits(), first);
        assert_eq!(first & !MEMBERS, 0);
    }
}
