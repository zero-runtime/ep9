//! The state of the floating-point unit (H36): round to nearest even, no flush to zero, no trap.
//!
//! An addon can change it: a library that a compiler built with fast-math turns flush to zero on in a
//! constructor, for the thread that loads it. JS code that runs after that would compute other numbers,
//! in the interpreter and in machine code. So every build puts the state back after `dlopen` and after
//! each call into an addon ([`restore`]). JS that an addon calls runs in the state of H36 too, and the addon
//! finds its own one again behind the call ([`enter`], [`leave`]).

/// Puts the state of H36 back if an addon left another one. True: it did.
#[inline(always)]
pub(crate) fn restore() -> bool {
    let changed = !is_clean(read());
    if changed {
        write(CLEAN);
    }
    // (H36: a debug build tests the state after each call of an addon.)
    debug_assert!(
        is_clean(read()),
        "the floating-point state is not the one of H36"
    );
    changed
}

/// The state of H36 for a call from an addon. The state of the addon, for [`leave`].
#[inline(always)]
pub(crate) fn enter() -> FpState {
    let theirs = read();
    if !is_clean(theirs) {
        write(CLEAN);
    }
    theirs
}

#[inline(always)]
pub(crate) fn leave(theirs: FpState) {
    if !is_clean(theirs) {
        write(theirs);
    }
}

#[cfg(target_arch = "x86_64")]
mod arch {
    /// MXCSR.
    pub(crate) type FpState = u32;
    /// MXCSR of H36: all exceptions masked, nothing else.
    pub(super) const CLEAN: FpState = 0x1f80;
    /// The 6 flags that say what happened; they change with every inexact result.
    const STICKY: FpState = 0x3f;

    #[inline(always)]
    pub(super) fn is_clean(s: FpState) -> bool {
        s & !STICKY == CLEAN
    }

    #[inline(always)]
    pub(super) fn read() -> FpState {
        let mut csr = 0u32;
        // SAFETY: writes the 4 bytes of `csr`; reads no other state.
        unsafe {
            core::arch::asm!("stmxcsr [{}]", in(reg) &raw mut csr, options(nostack, preserves_flags))
        };
        csr
    }

    #[cold]
    #[inline(never)]
    pub(super) fn write(s: FpState) {
        // SAFETY: reads the 4 bytes of `s`: CLEAN, which is the state that Rust code expects, or the state in
        // which the addon called, just before the return to it.
        unsafe {
            core::arch::asm!("ldmxcsr [{}]", in(reg) &raw const s, options(nostack, readonly, preserves_flags))
        };
    }
}

#[cfg(target_arch = "aarch64")]
mod arch {
    /// FPCR.
    pub(crate) type FpState = u64;
    pub(super) const CLEAN: FpState = 0;

    #[inline(always)]
    pub(super) fn is_clean(s: FpState) -> bool {
        s == CLEAN
    }

    #[inline(always)]
    pub(super) fn read() -> FpState {
        let fpcr: u64;
        // SAFETY: reads a register that every user program may read.
        unsafe {
            core::arch::asm!("mrs {}, fpcr", out(reg) fpcr, options(nomem, nostack, preserves_flags))
        };
        fpcr
    }

    #[cold]
    #[inline(never)]
    pub(super) fn write(s: FpState) {
        // SAFETY: as on x86-64.
        unsafe {
            core::arch::asm!("msr fpcr, {}", in(reg) s, options(nomem, nostack, preserves_flags))
        };
    }
}

pub(crate) use arch::FpState;
use arch::{CLEAN, is_clean, read, write};

#[cfg(all(test, not(miri)))]
mod tests {
    use super::*;

    #[cfg(target_arch = "x86_64")]
    fn flush_to_zero() {
        let csr = 0x1f80u32 | 1 << 15 | 1 << 6;
        // SAFETY: reads 4 bytes; the test puts the state back before it computes.
        unsafe { core::arch::asm!("ldmxcsr [{}]", in(reg) &raw const csr) };
    }

    #[cfg(target_arch = "aarch64")]
    fn flush_to_zero() {
        // SAFETY: bit 24 is FZ; the test puts the state back before it computes.
        unsafe { core::arch::asm!("msr fpcr, {}", in(reg) 1u64 << 24) };
    }

    #[test]
    fn the_state_comes_back() {
        assert!(!restore());
        flush_to_zero();
        assert!(restore());
        assert!(!restore());
        let tiny = std::hint::black_box(f64::MIN_POSITIVE);
        assert!(tiny / 2.0 > 0.0);
    }

    #[test]
    fn a_call_from_an_addon_keeps_its_state() {
        flush_to_zero();
        let theirs = enter();
        assert!(!restore());
        leave(theirs);
        assert!(restore());
    }
}
