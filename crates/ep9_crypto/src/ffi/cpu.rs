//! One more processor for the fast large-number code of aws-lc.
//!
//! On ARM, aws-lc has 2 forms of its multiplication of large numbers: one for processors with a fast 64-bit multiplier,
//! one for the others. Its list of fast ones (`CRYPTO_is_ARMv8_wide_multiplier_capable`) is the Neoverse V1, V2 and V3
//! and the Apple M. The Neoverse N2 is fast too, and it is not in the list. Measured there, the fast form against the
//! other: RSA-2048 sign 1.7 times, verify 1.6 times, ECDH P-256 1.3 times as fast.
//!
//! So on an N2 the flag of the V1 is set as well. The flag only chooses between forms that give the same numbers and
//! that need no instruction of their own; the code for AES-GCM that also looks at it asks for its instructions by
//! other flags. The name has the version of the library in it: another version does not link without a look here.

/// Called before the first use of a key.
#[cfg(not(all(target_arch = "aarch64", target_os = "linux")))]
pub(crate) fn widen() {}

#[cfg(all(target_arch = "aarch64", target_os = "linux"))]
pub(crate) fn widen() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(set_flag);
}

#[cfg(all(target_arch = "aarch64", target_os = "linux"))]
fn set_flag() {
    use std::ffi::c_ulong;
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    unsafe extern "C" {
        #[link_name = "aws_lc_0_48_0_OPENSSL_armcap_P"]
        static CAPABILITIES: AtomicU32;
        safe fn getauxval(what: c_ulong) -> c_ulong;
    }
    /// `ARMV8_NEOVERSE_V1` of `openssl/arm_arch.h`.
    const V1: u32 = 1 << 12;
    const AT_HWCAP: c_ulong = 16;
    /// The kernel answers a read of the register MIDR_EL1.
    const HWCAP_CPUID: c_ulong = 1 << 11;
    /// The implementer and the part in that register, and their values for the Neoverse N2.
    const PART: u64 = 0xff00_fff0;
    const N2: u64 = 0x4100_d490;
    if getauxval(AT_HWCAP) & HWCAP_CPUID == 0 {
        return;
    }
    let model: u64;
    // SAFETY: the kernel gives the value of the register (the flag above says so); nothing else changes.
    unsafe {
        std::arch::asm!("mrs {}, MIDR_EL1", out(reg) model, options(nomem, nostack, preserves_flags));
    }
    // SAFETY: a global word of the library, which its constructor writes before `main`. The library reads it at any time
    // and in any thread, as one aligned word; each value of it is good (see above).
    unsafe {
        if model & PART == N2 && CAPABILITIES.load(Relaxed) & V1 == 0 {
            CAPABILITIES.fetch_or(V1, Relaxed);
        }
    }
}
