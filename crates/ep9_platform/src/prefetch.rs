//! A hint to the CPU to load a cache line soon.
//!
//! ```text
//! prefetch_line(address)   x86-64   PREFETCHT0
//!                          aarch64  PRFM PLDL1KEEP
//!                          others   nothing (also under Miri)
//! ```
//!
//! Neither instruction is a load for the program: it faults for no address, gives no value and
//! orders nothing (Intel SDM vol. 2, PREFETCHh; Arm ARM C6.2, PRFM). So the address may be any
//! word: a cell that is gone, a page that is not mapped, a word that is no address at all.

/// Asks the CPU to load the cache line of `address` for a read. Any address; no effect that the
/// program can see. Nothing on a target without such an instruction.
#[inline(always)]
pub fn prefetch_line(address: usize) {
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    // SAFETY: PREFETCHT0 is part of SSE, which every x86-64 target has, and it faults for no
    // address.
    unsafe {
        use core::arch::x86_64::{_MM_HINT_T0, _mm_prefetch};
        _mm_prefetch::<_MM_HINT_T0>(core::ptr::without_provenance(address));
    }
    #[cfg(all(target_arch = "aarch64", not(miri)))]
    // SAFETY: PRFM faults for no address, and writes no register, no flag and no memory.
    unsafe {
        core::arch::asm!(
            "prfm pldl1keep, [{a}]",
            a = in(reg) address,
            options(nostack, preserves_flags, readonly),
        );
    }
    #[cfg(any(miri, not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
    let _ = address;
}

#[cfg(test)]
mod tests {
    use super::prefetch_line;

    #[test]
    fn any_address_is_a_hint_only() {
        let line = [7u8; 64];
        for a in [
            0,
            1,
            line.as_ptr() as usize,
            usize::MAX,
            usize::MAX - 63,
            1 << 47,
            0x7FF8_0000_0000_0000,
            0xDEAD_BEEF_DEAD_BEEF_u64 as usize,
        ] {
            prefetch_line(a);
        }
        assert_eq!(line, [7u8; 64]);
    }
}
