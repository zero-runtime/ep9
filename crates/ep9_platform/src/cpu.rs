//! Facts of the processor that are no instruction set ([`crate::simd`] has those).

/// True on an Apple M1: it predicts an indirect branch into another 4 GiB window (other upper 32 address
/// bits than the branch has) only while at most 2 such branches are in use. A branch may have many targets.
/// With 3 branches or more each of them waits for its target, 4 to 5 ns. A `ret` does not count.
///
/// Measured on 3 virtual M1 machines. An M5 predicts them too, 1 ns later than a near one. No other model was
/// measured, so the answer for it is no.
pub fn few_far_branches() -> bool {
    #[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
    {
        static M1: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| is_m1(&brand()));
        *M1
    }
    #[cfg(not(all(target_vendor = "apple", target_arch = "aarch64")))]
    false
}

/// True for the names of the M1 family: `Apple M1`, also with ` Pro`, ` Max`, ` Ultra` or ` (Virtual)`.
#[cfg(any(test, all(target_vendor = "apple", target_arch = "aarch64")))]
fn is_m1(brand: &[u8]) -> bool {
    brand
        .strip_prefix(b"Apple M1")
        .is_some_and(|rest| !rest.first().is_some_and(u8::is_ascii_digit))
}

/// The name of the processor, with 0 bytes after it. (`hw.cpufamily` is 0 in a virtual machine.)
#[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
fn brand() -> [u8; 64] {
    let mut name = [0u8; 64];
    let mut len = name.len();
    // SAFETY: the name of the value is a C string; `name` and `len` live for the call, and `len` is the size
    // of `name`. No new value.
    let r = unsafe {
        libc::sysctlbyname(
            c"machdep.cpu.brand_string".as_ptr(),
            name.as_mut_ptr().cast(),
            &raw mut len,
            core::ptr::null_mut(),
            0,
        )
    };
    if r == 0 { name } else { [0; 64] }
}

#[cfg(test)]
mod tests {
    use super::{few_far_branches, is_m1};

    #[test]
    fn only_an_apple_m1_has_few_far_branches() {
        for name in [
            "Apple M1",
            "Apple M1\0\0",
            "Apple M1 Pro\0",
            "Apple M1 Ultra",
            "Apple M1 (Virtual)\0",
        ] {
            assert!(is_m1(name.as_bytes()), "{name}");
        }
        for name in [
            "",
            "\0\0",
            "Apple M2",
            "Apple M5 Max",
            "Apple M11",
            "Apple processor",
        ] {
            assert!(!is_m1(name.as_bytes()), "{name}");
        }
        #[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
        {
            let brand = super::brand();
            assert!(brand.starts_with(b"Apple "), "{brand:?}");
            assert_eq!(few_far_branches(), is_m1(&brand));
        }
        #[cfg(not(all(target_vendor = "apple", target_arch = "aarch64")))]
        assert!(!few_far_branches());
    }
}
