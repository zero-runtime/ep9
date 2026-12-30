//! A copy of bytes with a way around a slow form of `memcpy` on AMD processors.
//!
//! ```text
//!   source   | page + 80:  a b c d e ...
//!   target   | page + 81:  " a b c d e ...      '"' + text: the target lies 1 byte further in its page
//! ```
//!
//! The C library of Linux (glibc) copies 4 KiB and more with `rep movsb`. On Zen 3 and Zen 4 that is about 20
//! times slower when the target lies 1 to 31 bytes further in its page than the source in its own. Measured
//! with 16 KiB: 5.7 us (Zen 3) and 4.7 us (Zen 4) against 0.3 us; the loop here takes 0.4 to 0.5 us. All large
//! cells of a heap start at the same place of a page, so a short text in front of a long one gives this
//! distance each time. Other processors lose up to 0.1 us by the loop.

/// The distances (target less source, in a page) that get the loop: 1 to 31 bytes.
#[cfg(any(all(target_arch = "x86_64", target_os = "linux", not(miri)), test))]
const NEAR: usize = 32;

/// The shortest copy that gets the loop: from here on glibc takes `rep movsb` (with vectors of 32 bytes).
#[cfg(any(all(target_arch = "x86_64", target_os = "linux", not(miri)), test))]
const FROM: usize = 4096;

/// Copies `src` to `dst`. Panics if the lengths differ.
#[inline]
pub fn copy_bytes(dst: &mut [u8], src: &[u8]) {
    #[cfg(all(target_arch = "x86_64", target_os = "linux", not(miri)))]
    if src.len() >= FROM && is_near(dst.as_ptr().addr(), src.as_ptr().addr()) {
        by_blocks(dst, src);
        return;
    }
    dst.copy_from_slice(src);
}

/// [`copy_bytes`] of 16-bit units.
#[inline]
pub fn copy_units(dst: &mut [u16], src: &[u16]) {
    #[cfg(all(target_arch = "x86_64", target_os = "linux", not(miri)))]
    if 2 * src.len() >= FROM && is_near(dst.as_ptr().addr(), src.as_ptr().addr()) {
        // SAFETY: the bytes of the two slices: a u8 has no alignment and no invalid bits, and the `&mut`
        // of `dst` is not used while its bytes are borrowed.
        let (dst, src) = unsafe {
            (
                core::slice::from_raw_parts_mut(dst.as_mut_ptr().cast::<u8>(), 2 * dst.len()),
                core::slice::from_raw_parts(src.as_ptr().cast::<u8>(), 2 * src.len()),
            )
        };
        by_blocks(dst, src);
        return;
    }
    dst.copy_from_slice(src);
}

/// The target lies 1 to [`NEAR`] - 1 bytes further in its page than the source in its own.
#[cfg(any(all(target_arch = "x86_64", target_os = "linux", not(miri)), test))]
#[inline]
fn is_near(dst: usize, src: usize) -> bool {
    let distance = dst.wrapping_sub(src) % 4096;
    distance != 0 && distance < NEAR
}

/// [`copy_bytes`] with a loop of 16-byte loads and stores.
#[cfg(all(target_arch = "x86_64", not(miri)))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
#[inline(never)]
fn by_blocks(dst: &mut [u8], src: &[u8]) {
    assert!(dst.len() == src.len(), "a copy of the same length");
    let whole = src.len() & !63;
    if whole > 0 {
        // Assembly, because the compiler makes a call of `memcpy` of such a loop.
        // SAFETY: it reads `whole` bytes from `src` and writes them to `dst`, 64 in a turn; both slices
        // have that many, and a `&mut` does not overlap a `&`. SSE2 is part of every x86-64 target. It
        // changes the named registers and the flags only.
        unsafe {
            core::arch::asm!(
                "2:",
                "movups {a}, [{s} + {i}]",
                "movups {b}, [{s} + {i} + 16]",
                "movups {c}, [{s} + {i} + 32]",
                "movups {d}, [{s} + {i} + 48]",
                "movups [{t} + {i}], {a}",
                "movups [{t} + {i} + 16], {b}",
                "movups [{t} + {i} + 32], {c}",
                "movups [{t} + {i} + 48], {d}",
                "add {i}, 64",
                "cmp {i}, {n}",
                "jb 2b",
                s = in(reg) src.as_ptr(),
                t = in(reg) dst.as_mut_ptr(),
                n = in(reg) whole,
                i = inout(reg) 0usize => _,
                a = out(xmm_reg) _,
                b = out(xmm_reg) _,
                c = out(xmm_reg) _,
                d = out(xmm_reg) _,
                options(nostack),
            );
        }
    }
    dst[whole..].copy_from_slice(&src[whole..]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_target_shortly_after_the_source_is_near() {
        let page = 7 * 4096;
        for (dst, src, near) in [
            (80, 80, false),
            (81, 80, true),
            (80 + NEAR - 1, 80, true),
            (80 + NEAR, 80, false),
            (79, 80, false),
            (page + 1, 4095, true),
            (4095, page, false),
            (page + 81, 80, true),
            (80, page + 79, true),
        ] {
            assert_eq!(is_near(dst, src), near, "{dst} {src}");
        }
    }

    /// Every distance in a page, near and not, and lengths around the limit and around a block.
    #[test]
    fn copies_equal_the_plain_copy() {
        let src: Vec<u8> = (0..4 * 4096u32).map(|i| (i * 7 + i / 251) as u8).collect();
        let distances: &[usize] = if cfg!(miri) {
            &[0, 1, 31]
        } else {
            &[0, 1, 2, 7, 8, 15, 16, 17, 31, 32, 48, 63, 64, 65, 4095]
        };
        for &distance in distances {
            for len in [0, 1, 63, 64, FROM - 1, FROM, FROM + 1, FROM + 63, 8192] {
                let mut room = vec![0xEE_u8; 6 * 4096];
                // The place in `room` with this distance in a page from byte 5 of `src`.
                let from = src.as_ptr().addr() + 5;
                let at = (from + distance).wrapping_sub(room.as_ptr().addr()) % 4096;
                copy_bytes(&mut room[at..at + len], &src[5..5 + len]);
                assert!(room[at..at + len] == src[5..5 + len], "{distance} {len}");
                assert!(
                    room[..at]
                        .iter()
                        .chain(&room[at + len..])
                        .all(|&b| b == 0xEE)
                );
                #[cfg(all(target_arch = "x86_64", not(miri)))]
                {
                    room.fill(0xEE);
                    by_blocks(&mut room[at..at + len], &src[5..5 + len]);
                    assert!(room[at..at + len] == src[5..5 + len], "{distance} {len}");
                    assert!(
                        room[..at]
                            .iter()
                            .chain(&room[at + len..])
                            .all(|&b| b == 0xEE)
                    );
                }
            }
        }
    }

    #[test]
    fn units_equal_the_plain_copy() {
        let src: Vec<u16> = (0..6000u32).map(|i| (i * 13) as u16).collect();
        for distance in [0, 1, 4, 15, 16, 2047] {
            for len in [0, 1, FROM / 2 - 1, FROM / 2, FROM / 2 + 33, 3000] {
                let mut room = vec![0xEEEE_u16; 6000];
                let from = src.as_ptr().addr() + 2;
                let at = (from + 2 * distance).wrapping_sub(room.as_ptr().addr()) % 4096 / 2;
                copy_units(&mut room[at..at + len], &src[1..1 + len]);
                assert!(room[at..at + len] == src[1..1 + len], "{distance} {len}");
                assert!(
                    room[..at]
                        .iter()
                        .chain(&room[at + len..])
                        .all(|&u| u == 0xEEEE)
                );
            }
        }
    }

    #[test]
    #[should_panic]
    fn different_lengths_panic() {
        copy_bytes(&mut [0; 3], &[1, 2]);
    }

    /// The block loop checks the lengths before it writes a byte.
    #[test]
    #[should_panic]
    #[cfg(all(target_arch = "x86_64", not(miri)))]
    fn different_lengths_panic_in_the_block_loop() {
        by_blocks(&mut [0; 64], &[1; 128]);
    }
}
