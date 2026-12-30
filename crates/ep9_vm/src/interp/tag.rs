//! The constants of the value encoding in registers, for the fast bodies of T0 that use them often
//! (`call_short`, `load_short`).

use crate::external_ref::{ExternalRef, MINUS_OFFSET};
use crate::frame::UNDEFINED;
use crate::ic::known_cell;
use crate::unit::FunctionInfo;

/// The number `-2^49` in a register, and what a fast body makes of it: the test of a cell, the
/// decode and encode of native words, int32 words. The second one is undefined.
///
/// The numbers come out of an `asm!` block, so LLVM does not know them. It would make each constant on
/// its own at each use (aarch64: `mov`, or `mov` and `movk`, 7 instructions more in a call; x86-64: a
/// second and a third 10-byte `movabs`, and a register that has to be saved first). x86-64 takes
/// undefined as an operand of the instructions.
#[derive(Clone, Copy)]
pub(crate) struct Tag(pub u64, pub u64);

const TAG: u64 = ep9_value::encoding::NUMBER_TAG;
const _: () = assert!(TAG == MINUS_OFFSET && ep9_value::encoding::NOT_CELL_MASK == TAG + 2);

/// `$value` in a register, and LLVM does not know which number it is.
#[cfg(all(any(target_arch = "aarch64", target_arch = "x86_64"), not(miri)))]
macro_rules! hidden {
    ($value:expr) => {{
        let r: u64;
        // SAFETY: one move of a constant into a register.
        unsafe {
            core::arch::asm!(
                "mov {r}, {v}",
                r = out(reg) r,
                v = const $value as i64,
                options(pure, nomem, nostack, preserves_flags)
            );
        }
        r
    }};
}

impl Tag {
    #[inline(always)]
    pub(crate) fn new() -> Tag {
        #[cfg(all(target_arch = "aarch64", not(miri)))]
        {
            Tag(hidden!(TAG), hidden!(UNDEFINED))
        }
        #[cfg(all(target_arch = "x86_64", not(miri)))]
        {
            Tag(hidden!(TAG), UNDEFINED)
        }
        #[cfg(any(miri, not(any(target_arch = "aarch64", target_arch = "x86_64"))))]
        {
            Tag(TAG, UNDEFINED)
        }
    }

    /// The kind byte of a cell ([`Tag::is_cell`]).
    #[inline(always)]
    pub(crate) fn kind(self, cell: u64) -> u8 {
        debug_assert!(self.is_cell(cell));
        // SAFETY: a cell Value held by the VM is live (crate invariant, object.rs).
        unsafe { known_cell(cell).header() }.kind()
    }

    /// `kinds::is_cell_bits`.
    #[inline(always)]
    pub(crate) fn is_cell(self, v: u64) -> bool {
        v & self.0.wrapping_add(2) == 0
    }

    /// The native word of `p` for a slot of a frame (`frame::native_of`).
    #[inline(always)]
    pub(crate) fn native<T>(self, p: *const T) -> u64 {
        ExternalRef::new_with(p, self.0).to_word()
    }

    /// The FunctionInfo that the word of a function cell or of a live frame names.
    #[inline(always)]
    pub(crate) fn info<'a>(self, word: ExternalRef<FunctionInfo>) -> &'a FunctionInfo {
        // SAFETY: caller contract: the word names a FunctionInfo, which lives as long as the isolate.
        unsafe { &*word.get_with(self.0) }
    }

    /// `frame::int32_bits`.
    #[inline(always)]
    pub(crate) fn int32(self, n: u32) -> u64 {
        self.0.wrapping_add(u64::from(n))
    }
}
