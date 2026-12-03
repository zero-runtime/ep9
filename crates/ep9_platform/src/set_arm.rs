//! The arm switch of car 3 (the K set; car 3 design section 1.3, the K-2 fix): `EP9_SET_ARM`,
//! read once per process. The car 3 read head only: each merge head of car 3 has no such module.
//!
//! ```text
//!  EP9_SET_ARM       bits                    meaning
//!  not set, "0"      0x00                    arm 0: the base (the car 2 merge head)
//!  2 hex digits      0x00 ..= 0x1F           the member bits below; the ticket and the kit name
//!                                            the arms (K, L, H, ...) and their hex values
//!  anything else     -                       the process ends at the first isolate, with an
//!  (or a bit outside 0x1F)                    error line and exit code EXIT_BAD_VALUE (not 0)
//!
//!  bit  1<<0 MEGA_LEAN   1<<1 NL1   1<<2 LIST_FIT   1<<3 JIT_LEAN2   1<<4 THP
//!
//!  bits()  ── one OnceLock: the one engine read of the name
//!    └─ ep9_vm::set_arm_init (Isolate::new_with, before Heap::new) copies the bits into one
//!       process byte; ep9_vm `ops::cx_table` picks the handler set by bits 0 and 1
//! ```
//!
//! A wrong value never runs as base code: the car 1 and car 2 forms read any unknown text as
//! arm 0, so a typo in a box run gave base numbers with no error. The arm letters of the ticket
//! are not values here: the bits of an arm depend on the outcome of the car, and one binary must
//! run each of them. The value never reaches `ExecOptions`, `ExecPolicy`, a fact, a unit or a
//! bytecode stream (M-R9). Tests never set the variable: a test of `ep9_vm` sets the arm of its
//! own thread.

use std::ffi::OsStr;
use std::sync::OnceLock;

/// The environment variable of the switch.
pub const NAME: &str = "EP9_SET_ARM";

/// MEGA-LEAN: the lean stub cache (car 3 design section 3).
pub const MEGA_LEAN: u8 = 1 << 0;
/// NL-1 stage 1: the FunctionInfo vector word (car 3 design section 4).
pub const NL1: u8 = 1 << 1;
/// LIST-FIT (its own design).
pub const LIST_FIT: u8 = 1 << 2;
/// JIT-LEAN-V2 (its own design; not in car 3, the bit stays unbuilt).
pub const JIT_LEAN2: u8 = 1 << 3;
/// The THP probe (car 3 design section 7).
pub const THP: u8 = 1 << 4;

/// Every bit a value may hold: the bits of the read head (0x1F). A value with another bit ends
/// the process.
pub const BUILT: u8 = MEGA_LEAN | NL1 | LIST_FIT | JIT_LEAN2 | THP;

/// Arm 0: no member on (arm 0' is a second run of it).
pub const ARM_0: u8 = 0;

/// The exit code of a process whose [`NAME`] value is not a value of the switch (2: the usage
/// code of the `ep9` command line).
pub const EXIT_BAD_VALUE: i32 = 2;

/// Why a value of [`NAME`] is not a value of the switch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BadValue {
    /// Not `0` and not exactly 2 hex digits (the text, lossy UTF-8).
    Form(String),
    /// 2 hex digits with a bit outside [`BUILT`].
    Bits(u8),
}

impl core::fmt::Display for BadValue {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            BadValue::Form(s) => write!(
                f,
                "{NAME}={s:?} is not a value: use 0 or exactly 2 hex digits (00 to {BUILT:02X})"
            ),
            BadValue::Bits(b) => write!(
                f,
                "{NAME}={b:02X} has a bit outside the built bits {BUILT:02X}"
            ),
        }
    }
}

/// The arm bits of one value of [`NAME`]: no value and `0` are arm 0; exactly 2 hex digits
/// (`0`-`9`, `A`-`F`, `a`-`f`) are the bits, which must be inside [`BUILT`]. Any other text is an
/// error.
pub fn bits_of(value: Option<&OsStr>) -> Result<u8, BadValue> {
    let Some(v) = value else {
        return Ok(ARM_0);
    };
    let b = v.as_encoded_bytes();
    let hex = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'A'..=b'F' => Some(c - b'A' + 10),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let bits = match b {
        [b'0'] => ARM_0,
        [h, l] => match (hex(*h), hex(*l)) {
            (Some(h), Some(l)) => (h << 4) | l,
            _ => return Err(BadValue::Form(v.to_string_lossy().into_owned())),
        },
        _ => return Err(BadValue::Form(v.to_string_lossy().into_owned())),
    };
    if bits & !BUILT != 0 {
        return Err(BadValue::Bits(bits));
    }
    Ok(bits)
}

/// The arm bits of this process: [`NAME`] read at the first call, then the same value. A value
/// that [`bits_of`] refuses ends the process here, with one line on stderr and exit code
/// [`EXIT_BAD_VALUE`] (`ep9_vm` calls this before the first isolate makes its heap).
pub fn bits() -> u8 {
    static BITS: OnceLock<u8> = OnceLock::new();
    *BITS.get_or_init(|| match bits_of(std::env::var_os(NAME).as_deref()) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("ep9: {e}");
            std::process::exit(EXIT_BAD_VALUE)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn v(s: &str) -> Result<u8, BadValue> {
        bits_of(Some(OsString::from(s).as_os_str()))
    }

    #[test]
    fn no_value_and_0_are_arm_0_and_each_2_digit_value_up_to_1f_gives_its_bits() {
        assert_eq!(bits_of(None), Ok(ARM_0));
        assert_eq!(v("0"), Ok(ARM_0));
        for b in 0..=BUILT {
            assert_eq!(v(&format!("{b:02X}")), Ok(b), "{b:02X}");
            assert_eq!(v(&format!("{b:02x}")), Ok(b), "{b:02x}");
        }
        // The hex values of the design tables (K, L, H, M, N, F, J; outcomes A to C).
        for (s, b) in [
            ("0F", 0x0F),
            ("0D", 0x0D),
            ("10", 0x10),
            ("01", 0x01),
            ("02", 0x02),
            ("1F", 0x1F),
            ("1D", 0x1D),
            ("0E", 0x0E),
            ("0C", 0x0C),
            ("03", 0x03),
            ("13", 0x13),
            ("11", 0x11),
            ("12", 0x12),
            ("00", 0x00),
        ] {
            assert_eq!(v(s), Ok(b), "{s}");
        }
    }

    #[test]
    fn any_other_text_is_an_error() {
        for s in [
            "", "1", "F", "K", "L", "H", "M", "N", "S", "C", "T", "P", "A", "0'", "K'", "000",
            "0F0", "x0F", "0x0F", "0X0F", " 0F", "0F ", "0 ", " 0", "+1", "-1", "1g", "g1", "0G",
            "\u{bd}0", "00\n", "\t0F", "1f1", "ff ",
        ] {
            assert!(matches!(v(s), Err(BadValue::Form(_))), "{s:?}: {:?}", v(s));
        }
        // A non-UTF-8 byte (Unix: an OsStr may hold any bytes).
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let raw = OsStr::from_bytes(&[0x30, 0xff]);
            assert!(matches!(bits_of(Some(raw)), Err(BadValue::Form(_))));
        }
    }

    #[test]
    fn a_bit_outside_the_built_bits_is_an_error() {
        for b in 0x20..=0xFFu8 {
            assert_eq!(v(&format!("{b:02X}")), Err(BadValue::Bits(b)), "{b:02X}");
        }
        assert_eq!(BUILT, 0x1F);
    }

    #[test]
    fn the_bits_are_one_each_at_their_design_places() {
        let bits = [MEGA_LEAN, NL1, LIST_FIT, JIT_LEAN2, THP];
        assert_eq!(bits, [0x01, 0x02, 0x04, 0x08, 0x10]);
        assert!(bits.iter().all(|b| b.count_ones() == 1));
        assert_eq!(bits.iter().fold(0, |a, b| a | b), BUILT);
        assert_ne!(EXIT_BAD_VALUE, 0);
    }

    #[test]
    fn the_error_text_names_the_variable_and_the_form() {
        let e = v("K").unwrap_err().to_string();
        assert!(
            e.contains("EP9_SET_ARM") && e.contains("2 hex digits") && e.contains("1F"),
            "{e}"
        );
        let e = v("20").unwrap_err().to_string();
        assert!(e.contains("EP9_SET_ARM=20") && e.contains("1F"), "{e}");
    }

    /// The process value (the test runs with the variable not set, or with a good value: a bad
    /// one ends the test binary before this line).
    #[test]
    fn bits_reads_the_process_value_once() {
        let first = bits();
        assert_eq!(Ok(first), bits_of(std::env::var_os(NAME).as_deref()));
        assert_eq!(bits(), first);
        assert_eq!(first & !BUILT, 0);
    }
}
