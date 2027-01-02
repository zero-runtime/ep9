//! The 5 leaf `SkipUntil*` scanners (`find_char`, `find_char_and`, `find_char_or_char`,
//! `find_bit_in_table`, `find_gt_or_not_bit_in_table`), the scanner of the atom path
//! (`find_pair`) and the two of the fused loops (`find_in_set`, `find_in_sets`) for Latin-1
//! (`u8`) and UTF-16 (`u16`).
//!
//! ```text
//!  scanner                       condition on unit `c`
//!  find_char                     c == ch
//!  find_char_and                 (c & mask) == ch
//!  find_char_or_char             c == ch1 || c == ch2
//!  find_bit_in_table             table[(c & 0x7F) >> 3] & (1 << (c & 7)) != 0
//!  find_gt_or_not_bit_in_table   c > limit || !bit_in_table(c, table)
//!  find_pair                     c == a, and the unit `gap` after it == b
//!  find_in_set                   c is in a [`UnitSet`]
//!  find_in_sets                  c is in one set, and the unit at the same place of a second view
//!                                is in another
//! ```
//!
//! Short inputs (`len < 8` for `u8`, `len < 4` for `u16`) take an inline scalar fast path before
//! touching the pick slot so short strings pay zero dispatch overhead. Longer inputs dispatch once
//! via [`Picked`] to the picked body (`avx2`, `ssse3`, `sse2`, `neon`, `simd128`, `swar`, or
//! `scalar`). Every vector body loops over fixed chunks (`as_chunks`) and handles any trailing
//! remainder with one overlapped `last_chunk` — no scalar tail loop for `len >= 16` (or `32`).
//!
//! **Rule U-1:** this is the ONLY file in `ep9_rx1` containing `unsafe` blocks, and every `unsafe`
//! block has the exact form `Body::X => unsafe { <module>::<body>(<names>) },` under a
//! `// SAFETY:` comment naming the runtime CPU feature test verified by [`Picked`].

use super::{Body, Picked, pick};

/// Lookup table mapping `c & 0x0F` to `1u8 << (c & 7)` (duplicated in `0..8` and `8..16` so both
/// `byte_idx = (c >> 3) & 0x0F` and `bit_idx = c & 0x0F` share one `0x0F` mask constant).
const BIT_MASK_LUT: [u8; 16] = [1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128];

/// A set of code units: any set below 256, and above it none, all, or one 256-unit page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnitSet {
    /// The unit `c` below 256 is in the set if bit `c & 7` of byte `c >> 3` is set.
    pub(crate) low: [u8; 32],
    /// A unit `c` from 256 on is in the set if `c & above_mask == above`.
    pub(crate) above_mask: u16,
    pub(crate) above: u16,
}

impl UnitSet {
    /// Whether the unit `c` is in the set.
    #[inline(always)]
    pub(crate) fn has(&self, c: u32) -> bool {
        match u8::try_from(c) {
            Ok(c) => (self.low[usize::from(c >> 3)] >> (c & 7)) & 1 != 0,
            Err(_) => c & u32::from(self.above_mask) == u32::from(self.above),
        }
    }

    /// The two halves of `low`, for the 16-byte table lookups.
    #[inline(always)]
    fn halves(&self) -> (&[u8; 16], &[u8; 16]) {
        let ([lo, hi], []) = self.low.as_chunks::<16>() else {
            unreachable!("32 bytes are two halves")
        };
        (lo, hi)
    }
}

// ---- top-level entry points (called by interpreter/mod.rs) ---------------------------------

/// First index `i` in `hay` where `u32::from(hay[i]) == ch`.
#[inline(always)]
pub(crate) fn find_char_u8(hay: &[u8], ch: u32) -> Option<usize> {
    let Ok(ch) = u8::try_from(ch) else {
        return None;
    };
    if hay.len() < 8 {
        return scalar_char_u8(hay, ch);
    }
    find_char_u8_with(pick(), hay, ch)
}

/// First index `i` in `hay` where `u32::from(hay[i]) == ch`.
#[inline(always)]
pub(crate) fn find_char_u16(hay: &[u16], ch: u32) -> Option<usize> {
    let Ok(ch) = u16::try_from(ch) else {
        return None;
    };
    if hay.len() < 4 {
        return scalar_char_u16(hay, ch);
    }
    find_char_u16_with(pick(), hay, ch)
}

/// First index `i` in `hay` where `(u32::from(hay[i]) & mask) == ch`.
#[inline(always)]
pub(crate) fn find_char_and_u8(hay: &[u8], ch: u32, mask: u32) -> Option<usize> {
    if ch > 0xFF || (ch & !mask) != 0 {
        return None;
    }
    let ch = ch as u8;
    let mask = mask as u8;
    if mask == 0 {
        return (!hay.is_empty()).then_some(0);
    }
    if mask == 0xFF {
        return find_char_u8(hay, u32::from(ch));
    }
    if hay.len() < 8 {
        return scalar_char_and_u8(hay, ch, mask);
    }
    find_char_and_u8_with(pick(), hay, ch, mask)
}

/// First index `i` in `hay` where `(u32::from(hay[i]) & mask) == ch`.
#[inline(always)]
pub(crate) fn find_char_and_u16(hay: &[u16], ch: u32, mask: u32) -> Option<usize> {
    if ch > 0xFFFF || (ch & !mask) != 0 {
        return None;
    }
    let ch = ch as u16;
    let mask = mask as u16;
    if mask == 0 {
        return (!hay.is_empty()).then_some(0);
    }
    if mask == 0xFFFF {
        return find_char_u16(hay, u32::from(ch));
    }
    if hay.len() < 4 {
        return scalar_char_and_u16(hay, ch, mask);
    }
    find_char_and_u16_with(pick(), hay, ch, mask)
}

/// First index `i` in `hay` where `u32::from(hay[i]) == ch1 || u32::from(hay[i]) == ch2`.
#[inline(always)]
pub(crate) fn find_char_or_char_u8(hay: &[u8], ch1: u32, ch2: u32) -> Option<usize> {
    let (c1, c2) = match (u8::try_from(ch1).ok(), u8::try_from(ch2).ok()) {
        (None, None) => return None,
        (Some(c), None) | (None, Some(c)) => return find_char_u8(hay, u32::from(c)),
        (Some(c1), Some(c2)) if c1 == c2 => return find_char_u8(hay, u32::from(c1)),
        (Some(c1), Some(c2)) => (c1, c2),
    };
    if hay.len() < 8 {
        return scalar_char_or_u8(hay, c1, c2);
    }
    find_char_or_char_u8_with(pick(), hay, c1, c2)
}

/// First index `i` in `hay` where `u32::from(hay[i]) == ch1 || u32::from(hay[i]) == ch2`.
#[inline(always)]
pub(crate) fn find_char_or_char_u16(hay: &[u16], ch1: u32, ch2: u32) -> Option<usize> {
    let (c1, c2) = match (u16::try_from(ch1).ok(), u16::try_from(ch2).ok()) {
        (None, None) => return None,
        (Some(c), None) | (None, Some(c)) => return find_char_u16(hay, u32::from(c)),
        (Some(c1), Some(c2)) if c1 == c2 => return find_char_u16(hay, u32::from(c1)),
        (Some(c1), Some(c2)) => (c1, c2),
    };
    if hay.len() < 4 {
        return scalar_char_or_u16(hay, c1, c2);
    }
    find_char_or_char_u16_with(pick(), hay, c1, c2)
}

/// First index `i` in `hay` whose mod-128 bit is set in `table`.
#[inline(always)]
pub(crate) fn find_bit_in_table_u8(hay: &[u8], table: &[u8; 16]) -> Option<usize> {
    if *table == [0u8; 16] {
        return None;
    }
    if *table == [0xFFu8; 16] {
        return (!hay.is_empty()).then_some(0);
    }
    if hay.len() < 8 {
        return scalar_bit_table_u8(hay, table);
    }
    find_bit_in_table_u8_with(pick(), hay, table)
}

/// First index `i` in `hay` whose mod-128 bit is set in `table`.
#[inline(always)]
pub(crate) fn find_bit_in_table_u16(hay: &[u16], table: &[u8; 16]) -> Option<usize> {
    if *table == [0u8; 16] {
        return None;
    }
    if *table == [0xFFu8; 16] {
        return (!hay.is_empty()).then_some(0);
    }
    if hay.len() < 4 {
        return scalar_bit_table_u16(hay, table);
    }
    find_bit_in_table_u16_with(pick(), hay, table)
}

/// First index `i` in `hay` where `u32::from(hay[i]) > limit || !bit_in_table(hay[i], table)`.
#[inline(always)]
pub(crate) fn find_gt_or_not_bit_in_table_u8(
    hay: &[u8],
    limit: u32,
    table: &[u8; 16],
) -> Option<usize> {
    if *table == [0u8; 16] {
        return (!hay.is_empty()).then_some(0);
    }
    if limit >= 0xFF {
        let inv = table.map(|b| !b);
        return find_bit_in_table_u8(hay, &inv);
    }
    let limit = limit as u8;
    if hay.len() < 8 {
        return scalar_gt_not_bit_u8(hay, limit, table);
    }
    find_gt_or_not_bit_in_table_u8_with(pick(), hay, limit, table)
}

/// First index `i` in `hay` where `u32::from(hay[i]) > limit || !bit_in_table(hay[i], table)`.
#[inline(always)]
pub(crate) fn find_gt_or_not_bit_in_table_u16(
    hay: &[u16],
    limit: u32,
    table: &[u8; 16],
) -> Option<usize> {
    if *table == [0u8; 16] {
        return (!hay.is_empty()).then_some(0);
    }
    if limit >= 0xFFFF {
        let inv = table.map(|b| !b);
        return find_bit_in_table_u16(hay, &inv);
    }
    let limit = limit as u16;
    if hay.len() < 4 {
        return scalar_gt_not_bit_u16(hay, limit, table);
    }
    find_gt_or_not_bit_in_table_u16_with(pick(), hay, limit, table)
}

/// First index `i` where `hay[i] == a && hay[i + gap] == b` (`gap` >= 1; both inside `hay`).
#[inline]
pub(crate) fn find_pair_u8(hay: &[u8], gap: usize, a: u8, b: u8) -> Option<usize> {
    let n = hay.len().saturating_sub(gap);
    let (at_a, at_b) = (&hay[..n], &hay[hay.len() - n..]);
    if n < 8 {
        return scalar_pair_u8(at_a, at_b, a, b);
    }
    find_pair_u8_with(pick(), at_a, at_b, a, b)
}

/// First index `i` where `hay[i] == a && hay[i + gap] == b` (`gap` >= 1; both inside `hay`).
#[inline]
pub(crate) fn find_pair_u16(hay: &[u16], gap: usize, a: u16, b: u16) -> Option<usize> {
    let n = hay.len().saturating_sub(gap);
    let (at_a, at_b) = (&hay[..n], &hay[hay.len() - n..]);
    if n < 4 {
        return scalar_pair_u16(at_a, at_b, a, b);
    }
    find_pair_u16_with(pick(), at_a, at_b, a, b)
}

/// First index `i` in `hay` whose unit is in `set`.
#[inline(always)]
pub(crate) fn find_in_set_u8(hay: &[u8], set: &UnitSet) -> Option<usize> {
    if hay.len() < 8 {
        return scalar_in_set_u8(hay, set);
    }
    find_in_set_u8_with(pick(), hay, set)
}

/// First index `i` in `hay` whose unit is in `set`.
#[inline(always)]
pub(crate) fn find_in_set_u16(hay: &[u16], set: &UnitSet) -> Option<usize> {
    if hay.len() < 4 {
        return scalar_in_set_u16(hay, set);
    }
    find_in_set_u16_with(pick(), hay, set)
}

/// First index `i` where `at_a[i]` is in `a` and `at_b[i]` is in `b` (two views of one length).
#[inline(always)]
pub(crate) fn find_in_sets_u8(at_a: &[u8], at_b: &[u8], a: &UnitSet, b: &UnitSet) -> Option<usize> {
    if at_a.len().min(at_b.len()) < 8 {
        return scalar_in_sets_u8(at_a, at_b, a, b);
    }
    find_in_sets_u8_with(pick(), at_a, at_b, a, b)
}

/// First index `i` where `at_a[i]` is in `a` and `at_b[i]` is in `b` (two views of one length).
#[inline(always)]
pub(crate) fn find_in_sets_u16(
    at_a: &[u16],
    at_b: &[u16],
    a: &UnitSet,
    b: &UnitSet,
) -> Option<usize> {
    if at_a.len().min(at_b.len()) < 4 {
        return scalar_in_sets_u16(at_a, at_b, a, b);
    }
    find_in_sets_u16_with(pick(), at_a, at_b, a, b)
}

// ---- Picked dispatchers (the ONLY `unsafe` call sites in ep9_rx1) --------------------------

/// First index `i` where `at_a[i] == a && at_b[i] == b` (two views of one length).
pub(super) fn find_pair_u8_with(
    p: Picked,
    at_a: &[u8],
    at_b: &[u8],
    a: u8,
    b: u8,
) -> Option<usize> {
    match p.body() {
        Body::Swar => swar::pair_u8(at_a, at_b, a, b),
        // SAFETY: a Picked of Sse2 exists only after is_x86_feature_detected!("sse2") gave
        // true (Picked::new); the body has #[target_feature(enable = "sse2")].
        #[cfg(target_arch = "x86_64")]
        Body::Sse2 => unsafe { x86::pair_u8_sse2(at_a, at_b, a, b) },
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::pair_u8_ssse3(at_a, at_b, a, b) },
        // SAFETY: a Picked of Avx2 exists only after is_x86_feature_detected!("avx2") gave
        // true (Picked::new); the body has #[target_feature(enable = "avx2")].
        #[cfg(target_arch = "x86_64")]
        Body::Avx2 => unsafe { x86::pair_u8_avx2(at_a, at_b, a, b) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::pair_u8(at_a, at_b, a, b) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::pair_u8(at_a, at_b, a, b),
        _ => scalar_pair_u8(at_a, at_b, a, b),
    }
}

/// First index `i` where `at_a[i] == a && at_b[i] == b` (two views of one length).
pub(super) fn find_pair_u16_with(
    p: Picked,
    at_a: &[u16],
    at_b: &[u16],
    a: u16,
    b: u16,
) -> Option<usize> {
    match p.body() {
        Body::Swar => swar::pair_u16(at_a, at_b, a, b),
        // SAFETY: a Picked of Sse2 exists only after is_x86_feature_detected!("sse2") gave
        // true (Picked::new); the body has #[target_feature(enable = "sse2")].
        #[cfg(target_arch = "x86_64")]
        Body::Sse2 => unsafe { x86::pair_u16_sse2(at_a, at_b, a, b) },
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::pair_u16_ssse3(at_a, at_b, a, b) },
        // SAFETY: a Picked of Avx2 exists only after is_x86_feature_detected!("avx2") gave
        // true (Picked::new); the body has #[target_feature(enable = "avx2")].
        #[cfg(target_arch = "x86_64")]
        Body::Avx2 => unsafe { x86::pair_u16_avx2(at_a, at_b, a, b) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::pair_u16(at_a, at_b, a, b) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::pair_u16(at_a, at_b, a, b),
        _ => scalar_pair_u16(at_a, at_b, a, b),
    }
}

pub(super) fn find_char_u8_with(p: Picked, hay: &[u8], ch: u8) -> Option<usize> {
    match p.body() {
        Body::Swar => swar::char_u8(hay, ch),
        // SAFETY: a Picked of Sse2 exists only after is_x86_feature_detected!("sse2") gave
        // true (Picked::new); the body has #[target_feature(enable = "sse2")].
        #[cfg(target_arch = "x86_64")]
        Body::Sse2 => unsafe { x86::char_u8_sse2(hay, ch) },
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::char_u8_ssse3(hay, ch) },
        // SAFETY: a Picked of Avx2 exists only after is_x86_feature_detected!("avx2") gave
        // true (Picked::new); the body has #[target_feature(enable = "avx2")].
        #[cfg(target_arch = "x86_64")]
        Body::Avx2 => unsafe { x86::char_u8_avx2(hay, ch) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::char_u8(hay, ch) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::char_u8(hay, ch),
        _ => scalar_char_u8(hay, ch),
    }
}

pub(super) fn find_char_u16_with(p: Picked, hay: &[u16], ch: u16) -> Option<usize> {
    match p.body() {
        Body::Swar => swar::char_u16(hay, ch),
        // SAFETY: a Picked of Sse2 exists only after is_x86_feature_detected!("sse2") gave
        // true (Picked::new); the body has #[target_feature(enable = "sse2")].
        #[cfg(target_arch = "x86_64")]
        Body::Sse2 => unsafe { x86::char_u16_sse2(hay, ch) },
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::char_u16_ssse3(hay, ch) },
        // SAFETY: a Picked of Avx2 exists only after is_x86_feature_detected!("avx2") gave
        // true (Picked::new); the body has #[target_feature(enable = "avx2")].
        #[cfg(target_arch = "x86_64")]
        Body::Avx2 => unsafe { x86::char_u16_avx2(hay, ch) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::char_u16(hay, ch) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::char_u16(hay, ch),
        _ => scalar_char_u16(hay, ch),
    }
}

pub(super) fn find_char_and_u8_with(p: Picked, hay: &[u8], ch: u8, mask: u8) -> Option<usize> {
    match p.body() {
        Body::Swar => swar::char_and_u8(hay, ch, mask),
        // SAFETY: a Picked of Sse2 exists only after is_x86_feature_detected!("sse2") gave
        // true (Picked::new); the body has #[target_feature(enable = "sse2")].
        #[cfg(target_arch = "x86_64")]
        Body::Sse2 => unsafe { x86::char_and_u8_sse2(hay, ch, mask) },
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::char_and_u8_ssse3(hay, ch, mask) },
        // SAFETY: a Picked of Avx2 exists only after is_x86_feature_detected!("avx2") gave
        // true (Picked::new); the body has #[target_feature(enable = "avx2")].
        #[cfg(target_arch = "x86_64")]
        Body::Avx2 => unsafe { x86::char_and_u8_avx2(hay, ch, mask) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::char_and_u8(hay, ch, mask) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::char_and_u8(hay, ch, mask),
        _ => scalar_char_and_u8(hay, ch, mask),
    }
}

pub(super) fn find_char_and_u16_with(p: Picked, hay: &[u16], ch: u16, mask: u16) -> Option<usize> {
    match p.body() {
        Body::Swar => swar::char_and_u16(hay, ch, mask),
        // SAFETY: a Picked of Sse2 exists only after is_x86_feature_detected!("sse2") gave
        // true (Picked::new); the body has #[target_feature(enable = "sse2")].
        #[cfg(target_arch = "x86_64")]
        Body::Sse2 => unsafe { x86::char_and_u16_sse2(hay, ch, mask) },
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::char_and_u16_ssse3(hay, ch, mask) },
        // SAFETY: a Picked of Avx2 exists only after is_x86_feature_detected!("avx2") gave
        // true (Picked::new); the body has #[target_feature(enable = "avx2")].
        #[cfg(target_arch = "x86_64")]
        Body::Avx2 => unsafe { x86::char_and_u16_avx2(hay, ch, mask) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::char_and_u16(hay, ch, mask) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::char_and_u16(hay, ch, mask),
        _ => scalar_char_and_u16(hay, ch, mask),
    }
}

pub(super) fn find_char_or_char_u8_with(p: Picked, hay: &[u8], c1: u8, c2: u8) -> Option<usize> {
    match p.body() {
        Body::Swar => swar::char_or_u8(hay, c1, c2),
        // SAFETY: a Picked of Sse2 exists only after is_x86_feature_detected!("sse2") gave
        // true (Picked::new); the body has #[target_feature(enable = "sse2")].
        #[cfg(target_arch = "x86_64")]
        Body::Sse2 => unsafe { x86::char_or_u8_sse2(hay, c1, c2) },
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::char_or_u8_ssse3(hay, c1, c2) },
        // SAFETY: a Picked of Avx2 exists only after is_x86_feature_detected!("avx2") gave
        // true (Picked::new); the body has #[target_feature(enable = "avx2")].
        #[cfg(target_arch = "x86_64")]
        Body::Avx2 => unsafe { x86::char_or_u8_avx2(hay, c1, c2) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::char_or_u8(hay, c1, c2) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::char_or_u8(hay, c1, c2),
        _ => scalar_char_or_u8(hay, c1, c2),
    }
}

pub(super) fn find_char_or_char_u16_with(
    p: Picked,
    hay: &[u16],
    c1: u16,
    c2: u16,
) -> Option<usize> {
    match p.body() {
        Body::Swar => swar::char_or_u16(hay, c1, c2),
        // SAFETY: a Picked of Sse2 exists only after is_x86_feature_detected!("sse2") gave
        // true (Picked::new); the body has #[target_feature(enable = "sse2")].
        #[cfg(target_arch = "x86_64")]
        Body::Sse2 => unsafe { x86::char_or_u16_sse2(hay, c1, c2) },
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::char_or_u16_ssse3(hay, c1, c2) },
        // SAFETY: a Picked of Avx2 exists only after is_x86_feature_detected!("avx2") gave
        // true (Picked::new); the body has #[target_feature(enable = "avx2")].
        #[cfg(target_arch = "x86_64")]
        Body::Avx2 => unsafe { x86::char_or_u16_avx2(hay, c1, c2) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::char_or_u16(hay, c1, c2) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::char_or_u16(hay, c1, c2),
        _ => scalar_char_or_u16(hay, c1, c2),
    }
}

pub(super) fn find_bit_in_table_u8_with(p: Picked, hay: &[u8], table: &[u8; 16]) -> Option<usize> {
    match p.body() {
        Body::Swar | Body::Sse2 => swar::bit_table_u8(hay, table),
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::bit_table_u8_ssse3(hay, table) },
        // SAFETY: a Picked of Avx2 exists only after is_x86_feature_detected!("avx2") gave
        // true (Picked::new); the body has #[target_feature(enable = "avx2")].
        #[cfg(target_arch = "x86_64")]
        Body::Avx2 => unsafe { x86::bit_table_u8_avx2(hay, table) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::bit_table_u8(hay, table) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::bit_table_u8(hay, table),
        _ => scalar_bit_table_u8(hay, table),
    }
}

pub(super) fn find_bit_in_table_u16_with(
    p: Picked,
    hay: &[u16],
    table: &[u8; 16],
) -> Option<usize> {
    match p.body() {
        Body::Swar | Body::Sse2 => swar::bit_table_u16(hay, table),
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::bit_table_u16_ssse3(hay, table) },
        // SAFETY: a Picked of Avx2 exists only after is_x86_feature_detected!("avx2") gave
        // true (Picked::new); the body has #[target_feature(enable = "avx2")].
        #[cfg(target_arch = "x86_64")]
        Body::Avx2 => unsafe { x86::bit_table_u16_avx2(hay, table) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::bit_table_u16(hay, table) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::bit_table_u16(hay, table),
        _ => scalar_bit_table_u16(hay, table),
    }
}

pub(super) fn find_gt_or_not_bit_in_table_u8_with(
    p: Picked,
    hay: &[u8],
    limit: u8,
    table: &[u8; 16],
) -> Option<usize> {
    match p.body() {
        Body::Swar | Body::Sse2 => swar::gt_not_bit_u8(hay, limit, table),
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::gt_not_bit_u8_ssse3(hay, limit, table) },
        // SAFETY: a Picked of Avx2 exists only after is_x86_feature_detected!("avx2") gave
        // true (Picked::new); the body has #[target_feature(enable = "avx2")].
        #[cfg(target_arch = "x86_64")]
        Body::Avx2 => unsafe { x86::gt_not_bit_u8_avx2(hay, limit, table) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::gt_not_bit_u8(hay, limit, table) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::gt_not_bit_u8(hay, limit, table),
        _ => scalar_gt_not_bit_u8(hay, limit, table),
    }
}

pub(super) fn find_gt_or_not_bit_in_table_u16_with(
    p: Picked,
    hay: &[u16],
    limit: u16,
    table: &[u8; 16],
) -> Option<usize> {
    match p.body() {
        Body::Swar | Body::Sse2 => swar::gt_not_bit_u16(hay, limit, table),
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::gt_not_bit_u16_ssse3(hay, limit, table) },
        // SAFETY: a Picked of Avx2 exists only after is_x86_feature_detected!("avx2") gave
        // true (Picked::new); the body has #[target_feature(enable = "avx2")].
        #[cfg(target_arch = "x86_64")]
        Body::Avx2 => unsafe { x86::gt_not_bit_u16_avx2(hay, limit, table) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::gt_not_bit_u16(hay, limit, table) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::gt_not_bit_u16(hay, limit, table),
        _ => scalar_gt_not_bit_u16(hay, limit, table),
    }
}

/// First index `i` in `hay` whose unit is in `set`.
pub(super) fn find_in_set_u8_with(p: Picked, hay: &[u8], set: &UnitSet) -> Option<usize> {
    match p.body() {
        Body::Swar | Body::Sse2 => swar::in_set_u8(hay, set),
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::in_set_u8_ssse3(hay, set) },
        // SAFETY: a Picked of Avx2 exists only after is_x86_feature_detected!("avx2") gave
        // true (Picked::new); the body has #[target_feature(enable = "avx2")].
        #[cfg(target_arch = "x86_64")]
        Body::Avx2 => unsafe { x86::in_set_u8_avx2(hay, set) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::in_set_u8(hay, set) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::in_set_u8(hay, set),
        _ => scalar_in_set_u8(hay, set),
    }
}

/// First index `i` where `at_a[i]` is in `a` and `at_b[i]` is in `b` (two views of one length).
pub(super) fn find_in_sets_u8_with(
    p: Picked,
    at_a: &[u8],
    at_b: &[u8],
    a: &UnitSet,
    b: &UnitSet,
) -> Option<usize> {
    match p.body() {
        Body::Swar | Body::Sse2 => swar::in_sets_u8(at_a, at_b, a, b),
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::in_sets_u8_ssse3(at_a, at_b, a, b) },
        // SAFETY: a Picked of Avx2 exists only after is_x86_feature_detected!("avx2") gave
        // true (Picked::new); the body has #[target_feature(enable = "avx2")].
        #[cfg(target_arch = "x86_64")]
        Body::Avx2 => unsafe { x86::in_sets_u8_avx2(at_a, at_b, a, b) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::in_sets_u8(at_a, at_b, a, b) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::in_sets_u8(at_a, at_b, a, b),
        _ => scalar_in_sets_u8(at_a, at_b, a, b),
    }
}

/// First index `i` in `hay` whose unit is in `set`.
pub(super) fn find_in_set_u16_with(p: Picked, hay: &[u16], set: &UnitSet) -> Option<usize> {
    match p.body() {
        Body::Swar | Body::Sse2 => swar::in_set_u16(hay, set),
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::in_set_u16_ssse3(hay, set) },
        // SAFETY: a Picked of Avx2 exists only after is_x86_feature_detected!("avx2") gave
        // true (Picked::new); the body has #[target_feature(enable = "avx2")].
        #[cfg(target_arch = "x86_64")]
        Body::Avx2 => unsafe { x86::in_set_u16_avx2(hay, set) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::in_set_u16(hay, set) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::in_set_u16(hay, set),
        _ => scalar_in_set_u16(hay, set),
    }
}

/// First index `i` where `at_a[i]` is in `a` and `at_b[i]` is in `b` (two views of one length).
pub(super) fn find_in_sets_u16_with(
    p: Picked,
    at_a: &[u16],
    at_b: &[u16],
    a: &UnitSet,
    b: &UnitSet,
) -> Option<usize> {
    match p.body() {
        Body::Swar | Body::Sse2 => swar::in_sets_u16(at_a, at_b, a, b),
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::in_sets_u16_ssse3(at_a, at_b, a, b) },
        // SAFETY: a Picked of Avx2 exists only after is_x86_feature_detected!("avx2") gave
        // true (Picked::new); the body has #[target_feature(enable = "avx2")].
        #[cfg(target_arch = "x86_64")]
        Body::Avx2 => unsafe { x86::in_sets_u16_avx2(at_a, at_b, a, b) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::in_sets_u16(at_a, at_b, a, b) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::in_sets_u16(at_a, at_b, a, b),
        _ => scalar_in_sets_u16(at_a, at_b, a, b),
    }
}

// ---- scalar reference twins ----------------------------------------------------------------

#[inline(always)]
fn bit_in_table(c: u32, table: &[u8; 16]) -> bool {
    let b = table[((c & 0x7F) >> 3) as usize];
    b & (1 << (c & 7)) != 0
}

#[inline]
pub(super) fn scalar_char_u8(hay: &[u8], ch: u8) -> Option<usize> {
    hay.iter().position(|&c| c == ch)
}

#[inline]
pub(super) fn scalar_char_u16(hay: &[u16], ch: u16) -> Option<usize> {
    hay.iter().position(|&c| c == ch)
}

#[inline]
pub(super) fn scalar_char_and_u8(hay: &[u8], ch: u8, mask: u8) -> Option<usize> {
    hay.iter().position(|&c| (c & mask) == ch)
}

#[inline]
pub(super) fn scalar_char_and_u16(hay: &[u16], ch: u16, mask: u16) -> Option<usize> {
    hay.iter().position(|&c| (c & mask) == ch)
}

#[inline]
pub(super) fn scalar_char_or_u8(hay: &[u8], c1: u8, c2: u8) -> Option<usize> {
    hay.iter().position(|&c| c == c1 || c == c2)
}

#[inline]
pub(super) fn scalar_char_or_u16(hay: &[u16], c1: u16, c2: u16) -> Option<usize> {
    hay.iter().position(|&c| c == c1 || c == c2)
}

#[inline]
pub(super) fn scalar_bit_table_u8(hay: &[u8], table: &[u8; 16]) -> Option<usize> {
    hay.iter().position(|&c| bit_in_table(u32::from(c), table))
}

#[inline]
pub(super) fn scalar_bit_table_u16(hay: &[u16], table: &[u8; 16]) -> Option<usize> {
    hay.iter().position(|&c| bit_in_table(u32::from(c), table))
}

#[inline]
pub(super) fn scalar_gt_not_bit_u8(hay: &[u8], limit: u8, table: &[u8; 16]) -> Option<usize> {
    hay.iter()
        .position(|&c| c > limit || !bit_in_table(u32::from(c), table))
}

#[inline]
pub(super) fn scalar_gt_not_bit_u16(hay: &[u16], limit: u16, table: &[u8; 16]) -> Option<usize> {
    hay.iter()
        .position(|&c| c > limit || !bit_in_table(u32::from(c), table))
}

#[inline]
pub(super) fn scalar_pair_u8(at_a: &[u8], at_b: &[u8], a: u8, b: u8) -> Option<usize> {
    at_a.iter().zip(at_b).position(|(&x, &y)| x == a && y == b)
}

#[inline]
pub(super) fn scalar_pair_u16(at_a: &[u16], at_b: &[u16], a: u16, b: u16) -> Option<usize> {
    at_a.iter().zip(at_b).position(|(&x, &y)| x == a && y == b)
}

#[inline]
pub(super) fn scalar_in_set_u8(hay: &[u8], set: &UnitSet) -> Option<usize> {
    hay.iter().position(|&c| set.has(u32::from(c)))
}

#[inline]
pub(super) fn scalar_in_sets_u8(
    at_a: &[u8],
    at_b: &[u8],
    a: &UnitSet,
    b: &UnitSet,
) -> Option<usize> {
    at_a.iter()
        .zip(at_b)
        .position(|(&x, &y)| a.has(u32::from(x)) && b.has(u32::from(y)))
}

#[inline]
pub(super) fn scalar_in_set_u16(hay: &[u16], set: &UnitSet) -> Option<usize> {
    hay.iter().position(|&c| set.has(u32::from(c)))
}

#[inline]
pub(super) fn scalar_in_sets_u16(
    at_a: &[u16],
    at_b: &[u16],
    a: &UnitSet,
    b: &UnitSet,
) -> Option<usize> {
    at_a.iter()
        .zip(at_b)
        .position(|(&x, &y)| a.has(u32::from(x)) && b.has(u32::from(y)))
}

// ---- portable SWAR body (zero unsafe, endian-independent) ----------------------------------

mod swar {
    use super::super::{u8x16_words, u16x4_word};
    use super::{
        UnitSet, scalar_char_and_u8, scalar_char_and_u16, scalar_char_or_u8, scalar_char_or_u16,
        scalar_char_u8, scalar_char_u16, scalar_pair_u8, scalar_pair_u16,
    };

    const LO_U8: u64 = 0x0101_0101_0101_0101;
    const HI_U8: u64 = 0x8080_8080_8080_8080;
    const LO_U16: u64 = 0x0001_0001_0001_0001;
    const HI_U16: u64 = 0x8000_8000_8000_8000;

    #[inline(always)]
    fn splat_u8(b: u8) -> u64 {
        u64::from(b) * LO_U8
    }

    #[inline(always)]
    fn splat_u16(u: u16) -> u64 {
        u64::from(u) * LO_U16
    }

    /// Sets bit `8*k + 7` for the lowest zero byte `k` (no false positive below the first zero).
    #[inline(always)]
    fn has_zero_u8(x: u64) -> u64 {
        x.wrapping_sub(LO_U8) & !x & HI_U8
    }

    /// Sets bit `16*k + 15` for the lowest zero `u16` lane `k`.
    #[inline(always)]
    fn has_zero_u16(x: u64) -> u64 {
        x.wrapping_sub(LO_U16) & !x & HI_U16
    }

    #[inline(always)]
    fn drive_u8(hay: &[u8], mut test: impl FnMut(u64) -> u64) -> Option<usize> {
        let (chunks, rest) = hay.as_chunks::<8>();
        let mut base = 0usize;
        for c in chunks {
            let m = test(u64::from_le_bytes(*c));
            if m != 0 {
                return Some(base + (m.trailing_zeros() >> 3) as usize);
            }
            base += 8;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<8>()
        {
            let m = test(u64::from_le_bytes(*last));
            if m != 0 {
                return Some((hay.len() - 8) + (m.trailing_zeros() >> 3) as usize);
            }
        }
        None
    }

    #[inline(always)]
    fn drive_u16(hay: &[u16], mut test: impl FnMut(u64) -> u64) -> Option<usize> {
        let (chunks, rest) = hay.as_chunks::<4>();
        let mut base = 0usize;
        for c in chunks {
            let m = test(u16x4_word(c));
            if m != 0 {
                return Some(base + (m.trailing_zeros() >> 4) as usize);
            }
            base += 4;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<4>()
        {
            let m = test(u16x4_word(last));
            if m != 0 {
                return Some((hay.len() - 4) + (m.trailing_zeros() >> 4) as usize);
            }
        }
        None
    }

    pub(super) fn char_u8(hay: &[u8], ch: u8) -> Option<usize> {
        if hay.len() < 8 {
            return scalar_char_u8(hay, ch);
        }
        let s = splat_u8(ch);
        drive_u8(hay, |w| has_zero_u8(w ^ s))
    }

    pub(super) fn char_u16(hay: &[u16], ch: u16) -> Option<usize> {
        if hay.len() < 4 {
            return scalar_char_u16(hay, ch);
        }
        let s = splat_u16(ch);
        drive_u16(hay, |w| has_zero_u16(w ^ s))
    }

    pub(super) fn char_and_u8(hay: &[u8], ch: u8, mask: u8) -> Option<usize> {
        if hay.len() < 8 {
            return scalar_char_and_u8(hay, ch, mask);
        }
        let s = splat_u8(ch);
        let m = splat_u8(mask);
        drive_u8(hay, |w| has_zero_u8((w & m) ^ s))
    }

    pub(super) fn char_and_u16(hay: &[u16], ch: u16, mask: u16) -> Option<usize> {
        if hay.len() < 4 {
            return scalar_char_and_u16(hay, ch, mask);
        }
        let s = splat_u16(ch);
        let m = splat_u16(mask);
        drive_u16(hay, |w| has_zero_u16((w & m) ^ s))
    }

    pub(super) fn char_or_u8(hay: &[u8], c1: u8, c2: u8) -> Option<usize> {
        if hay.len() < 8 {
            return scalar_char_or_u8(hay, c1, c2);
        }
        let s1 = splat_u8(c1);
        let s2 = splat_u8(c2);
        drive_u8(hay, |w| has_zero_u8(w ^ s1) | has_zero_u8(w ^ s2))
    }

    pub(super) fn char_or_u16(hay: &[u16], c1: u16, c2: u16) -> Option<usize> {
        if hay.len() < 4 {
            return scalar_char_or_u16(hay, c1, c2);
        }
        let s1 = splat_u16(c1);
        let s2 = splat_u16(c2);
        drive_u16(hay, |w| has_zero_u16(w ^ s1) | has_zero_u16(w ^ s2))
    }

    pub(super) fn pair_u8(at_a: &[u8], at_b: &[u8], a: u8, b: u8) -> Option<usize> {
        let (sa, sb) = (splat_u8(a), splat_u8(b));
        let (ca, ra) = at_a.as_chunks::<8>();
        let (cb, rb) = at_b.as_chunks::<8>();
        let mut base = 0usize;
        for (x, y) in ca.iter().zip(cb) {
            // One zero test of the OR: a lane is zero only if both units match.
            let m = has_zero_u8((u64::from_le_bytes(*x) ^ sa) | (u64::from_le_bytes(*y) ^ sb));
            if m != 0 {
                return Some(base + (m.trailing_zeros() >> 3) as usize);
            }
            base += 8;
        }
        scalar_pair_u8(ra, rb, a, b).map(|i| base + i)
    }

    pub(super) fn pair_u16(at_a: &[u16], at_b: &[u16], a: u16, b: u16) -> Option<usize> {
        let (sa, sb) = (splat_u16(a), splat_u16(b));
        let (ca, ra) = at_a.as_chunks::<4>();
        let (cb, rb) = at_b.as_chunks::<4>();
        let mut base = 0usize;
        for (x, y) in ca.iter().zip(cb) {
            let m = has_zero_u16((u16x4_word(x) ^ sa) | (u16x4_word(y) ^ sb));
            if m != 0 {
                return Some(base + (m.trailing_zeros() >> 4) as usize);
            }
            base += 4;
        }
        scalar_pair_u16(ra, rb, a, b).map(|i| base + i)
    }

    /// The part of a [`UnitSet`] below 256 as four words.
    #[inline(always)]
    fn words(set: &UnitSet) -> [u64; 4] {
        let (lo, hi) = set.halves();
        let ((a, b), (c, d)) = (u8x16_words(lo), u8x16_words(hi));
        [a, b, c, d]
    }

    /// [`UnitSet::has`] with the words of the set at hand.
    #[inline(always)]
    fn in_words(w: &[u64; 4], set: &UnitSet, c: u32) -> bool {
        if c < 256 {
            (w[(c >> 6) as usize] >> (c & 63)) & 1 != 0
        } else {
            set.has(c)
        }
    }

    pub(super) fn in_set_u8(hay: &[u8], set: &UnitSet) -> Option<usize> {
        let w = words(set);
        hay.iter().position(|&c| in_words(&w, set, u32::from(c)))
    }

    pub(super) fn in_sets_u8(at_a: &[u8], at_b: &[u8], a: &UnitSet, b: &UnitSet) -> Option<usize> {
        let (wa, wb) = (words(a), words(b));
        at_a.iter()
            .zip(at_b)
            .position(|(&x, &y)| in_words(&wa, a, u32::from(x)) && in_words(&wb, b, u32::from(y)))
    }

    pub(super) fn in_set_u16(hay: &[u16], set: &UnitSet) -> Option<usize> {
        let w = words(set);
        hay.iter().position(|&c| in_words(&w, set, u32::from(c)))
    }

    pub(super) fn in_sets_u16(
        at_a: &[u16],
        at_b: &[u16],
        a: &UnitSet,
        b: &UnitSet,
    ) -> Option<usize> {
        let (wa, wb) = (words(a), words(b));
        at_a.iter()
            .zip(at_b)
            .position(|(&x, &y)| in_words(&wa, a, u32::from(x)) && in_words(&wb, b, u32::from(y)))
    }

    /// Register-resident mod-128 bitset test: `table` lives in two `u64` registers `(lo, hi)`.
    #[inline(always)]
    fn in_bits(c: u32, lo: u64, hi: u64) -> bool {
        let word = if (c & 64) == 0 { lo } else { hi };
        ((word >> (c & 63)) & 1) != 0
    }

    pub(super) fn bit_table_u8(hay: &[u8], table: &[u8; 16]) -> Option<usize> {
        let (lo, hi) = u8x16_words(table);
        let (chunks, rest) = hay.as_chunks::<4>();
        let mut base = 0usize;
        for &[a, b, c, d] in chunks {
            if in_bits(u32::from(a), lo, hi) {
                return Some(base);
            }
            if in_bits(u32::from(b), lo, hi) {
                return Some(base + 1);
            }
            if in_bits(u32::from(c), lo, hi) {
                return Some(base + 2);
            }
            if in_bits(u32::from(d), lo, hi) {
                return Some(base + 3);
            }
            base += 4;
        }
        for (i, &ch) in rest.iter().enumerate() {
            if in_bits(u32::from(ch), lo, hi) {
                return Some(base + i);
            }
        }
        None
    }

    pub(super) fn bit_table_u16(hay: &[u16], table: &[u8; 16]) -> Option<usize> {
        let (lo, hi) = u8x16_words(table);
        let (chunks, rest) = hay.as_chunks::<4>();
        let mut base = 0usize;
        for &[a, b, c, d] in chunks {
            if in_bits(u32::from(a), lo, hi) {
                return Some(base);
            }
            if in_bits(u32::from(b), lo, hi) {
                return Some(base + 1);
            }
            if in_bits(u32::from(c), lo, hi) {
                return Some(base + 2);
            }
            if in_bits(u32::from(d), lo, hi) {
                return Some(base + 3);
            }
            base += 4;
        }
        for (i, &ch) in rest.iter().enumerate() {
            if in_bits(u32::from(ch), lo, hi) {
                return Some(base + i);
            }
        }
        None
    }

    pub(super) fn gt_not_bit_u8(hay: &[u8], limit: u8, table: &[u8; 16]) -> Option<usize> {
        let (lo, hi) = u8x16_words(table);
        let (chunks, rest) = hay.as_chunks::<4>();
        let mut base = 0usize;
        for &[a, b, c, d] in chunks {
            if a > limit || !in_bits(u32::from(a), lo, hi) {
                return Some(base);
            }
            if b > limit || !in_bits(u32::from(b), lo, hi) {
                return Some(base + 1);
            }
            if c > limit || !in_bits(u32::from(c), lo, hi) {
                return Some(base + 2);
            }
            if d > limit || !in_bits(u32::from(d), lo, hi) {
                return Some(base + 3);
            }
            base += 4;
        }
        for (i, &ch) in rest.iter().enumerate() {
            if ch > limit || !in_bits(u32::from(ch), lo, hi) {
                return Some(base + i);
            }
        }
        None
    }

    pub(super) fn gt_not_bit_u16(hay: &[u16], limit: u16, table: &[u8; 16]) -> Option<usize> {
        let (lo, hi) = u8x16_words(table);
        let (chunks, rest) = hay.as_chunks::<4>();
        let mut base = 0usize;
        for &[a, b, c, d] in chunks {
            if a > limit || !in_bits(u32::from(a), lo, hi) {
                return Some(base);
            }
            if b > limit || !in_bits(u32::from(b), lo, hi) {
                return Some(base + 1);
            }
            if c > limit || !in_bits(u32::from(c), lo, hi) {
                return Some(base + 2);
            }
            if d > limit || !in_bits(u32::from(d), lo, hi) {
                return Some(base + 3);
            }
            base += 4;
        }
        for (i, &ch) in rest.iter().enumerate() {
            if ch > limit || !in_bits(u32::from(ch), lo, hi) {
                return Some(base + i);
            }
        }
        None
    }
}

// ---- x86-64 bodies (SSE2, SSSE3, AVX2; safe #[target_feature] fns, zero raw pointers) ------

#[cfg(target_arch = "x86_64")]
mod x86 {
    use core::arch::x86_64::{
        __m128i, __m256i, _mm_add_epi8, _mm_and_si128, _mm_andnot_si128, _mm_cmpeq_epi8,
        _mm_cmpeq_epi16, _mm_cmpgt_epi8, _mm_cmpgt_epi16, _mm_movemask_epi8, _mm_or_si128,
        _mm_packs_epi16, _mm_set1_epi8, _mm_set1_epi16, _mm_setzero_si128, _mm_shuffle_epi8,
        _mm_srli_epi16, _mm_sub_epi8, _mm_xor_si128, _mm256_add_epi8, _mm256_and_si256,
        _mm256_andnot_si256, _mm256_cmpeq_epi8, _mm256_cmpeq_epi16, _mm256_cmpgt_epi8,
        _mm256_cmpgt_epi16, _mm256_movemask_epi8, _mm256_or_si256, _mm256_packs_epi16,
        _mm256_permute4x64_epi64, _mm256_set1_epi8, _mm256_set1_epi16, _mm256_setzero_si256,
        _mm256_shuffle_epi8, _mm256_srli_epi16, _mm256_sub_epi8, _mm256_xor_si256,
    };

    use super::super::x86::{
        load_u8x8_pair, load_u8x16, load_u8x16_pair, load_u8x32, load_u16x4_pair, load_u16x8,
        load_u16x8_pair, load_u16x16, table_256,
    };
    use super::{
        BIT_MASK_LUT, UnitSet, scalar_bit_table_u8, scalar_bit_table_u16, scalar_char_and_u8,
        scalar_char_and_u16, scalar_char_or_u8, scalar_char_or_u16, scalar_char_u8,
        scalar_char_u16, scalar_gt_not_bit_u8, scalar_gt_not_bit_u16, scalar_in_set_u8,
        scalar_in_set_u16, scalar_in_sets_u8, scalar_in_sets_u16, scalar_pair_u8, scalar_pair_u16,
    };

    // -- shared 128-bit and 256-bit chunk drivers --

    #[target_feature(enable = "sse2")]
    #[inline]
    fn drive_u8_16(
        hay: &[u8],
        mut test: impl FnMut(__m128i) -> u32,
        scalar: impl FnOnce(&[u8]) -> Option<usize>,
    ) -> Option<usize> {
        let n = hay.len();
        if n < 16 {
            return match (hay.first_chunk::<8>(), hay.last_chunk::<8>()) {
                (Some(lo), Some(hi)) => {
                    let m = test(load_u8x8_pair(lo, hi));
                    if m != 0 {
                        let lane = m.trailing_zeros() as usize;
                        Some(if lane < 8 { lane } else { (n - 8) + (lane - 8) })
                    } else {
                        None
                    }
                }
                _ => scalar(hay),
            };
        }
        let (chunks, rest) = hay.as_chunks::<16>();
        let mut base = 0usize;
        for c in chunks {
            let m = test(load_u8x16(c));
            if m != 0 {
                return Some(base + m.trailing_zeros() as usize);
            }
            base += 16;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<16>()
        {
            let m = test(load_u8x16(last));
            if m != 0 {
                return Some((n - 16) + m.trailing_zeros() as usize);
            }
        }
        None
    }

    #[target_feature(enable = "sse2")]
    #[inline]
    fn drive_u16_8(
        hay: &[u16],
        mut test: impl FnMut(__m128i) -> u32,
        scalar: impl FnOnce(&[u16]) -> Option<usize>,
    ) -> Option<usize> {
        let n = hay.len();
        if n < 8 {
            return match (hay.first_chunk::<4>(), hay.last_chunk::<4>()) {
                (Some(lo), Some(hi)) => {
                    let m = test(load_u16x4_pair(lo, hi));
                    if m != 0 {
                        let lane = (m.trailing_zeros() >> 1) as usize;
                        Some(if lane < 4 { lane } else { (n - 4) + (lane - 4) })
                    } else {
                        None
                    }
                }
                _ => scalar(hay),
            };
        }
        let (chunks, rest) = hay.as_chunks::<8>();
        let mut base = 0usize;
        for c in chunks {
            let m = test(load_u16x8(c));
            if m != 0 {
                return Some(base + (m.trailing_zeros() >> 1) as usize);
            }
            base += 8;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<8>()
        {
            let m = test(load_u16x8(last));
            if m != 0 {
                return Some((n - 8) + (m.trailing_zeros() >> 1) as usize);
            }
        }
        None
    }

    #[target_feature(enable = "ssse3")]
    #[inline]
    fn drive_u16_16_ssse3(
        hay: &[u16],
        mut test: impl FnMut(__m128i, __m128i) -> u32,
        scalar: impl FnOnce(&[u16]) -> Option<usize>,
    ) -> Option<usize> {
        let n = hay.len();
        if n < 16 {
            if let (Some(lo), Some(hi)) = (hay.first_chunk::<8>(), hay.last_chunk::<8>()) {
                let m = test(load_u16x8(lo), load_u16x8(hi));
                if m != 0 {
                    let lane = m.trailing_zeros() as usize;
                    return Some(if lane < 8 { lane } else { (n - 8) + (lane - 8) });
                }
                return None;
            }
            if let (Some(lo), Some(hi)) = (hay.first_chunk::<4>(), hay.last_chunk::<4>()) {
                let v = load_u16x4_pair(lo, hi);
                let m = test(v, v);
                if m != 0 {
                    let lane = m.trailing_zeros() as usize;
                    return Some(if lane < 4 { lane } else { (n - 4) + (lane - 4) });
                }
                return None;
            }
            return scalar(hay);
        }
        let (chunks, rest) = hay.as_chunks::<16>();
        let mut base = 0usize;
        for c in chunks {
            let (Some(lo), Some(hi)) = (c.first_chunk::<8>(), c.last_chunk::<8>()) else {
                continue;
            };
            let m = test(load_u16x8(lo), load_u16x8(hi));
            if m != 0 {
                return Some(base + m.trailing_zeros() as usize);
            }
            base += 16;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<16>()
            && let (Some(lo), Some(hi)) = (last.first_chunk::<8>(), last.last_chunk::<8>())
        {
            let m = test(load_u16x8(lo), load_u16x8(hi));
            if m != 0 {
                return Some((n - 16) + m.trailing_zeros() as usize);
            }
        }
        None
    }

    #[target_feature(enable = "avx2")]
    #[inline]
    fn drive_u8_32_avx2(
        hay: &[u8],
        mut test: impl FnMut(__m256i) -> __m256i,
        short: impl FnOnce(&[u8]) -> Option<usize>,
    ) -> Option<usize> {
        let n = hay.len();
        if n < 32 {
            if let (Some(lo), Some(hi)) = (hay.first_chunk::<16>(), hay.last_chunk::<16>()) {
                let m = _mm256_movemask_epi8(test(load_u8x16_pair(lo, hi))) as u32;
                if m != 0 {
                    let lane = m.trailing_zeros() as usize;
                    return Some(if lane < 16 {
                        lane
                    } else {
                        (n - 16) + (lane - 16)
                    });
                }
                return None;
            }
            return short(hay);
        }
        let (quads, rem) = hay.as_chunks::<128>();
        let mut base = 0usize;
        for q in quads {
            let ([c0, c1, c2, c3], []) = q.as_chunks::<32>() else {
                unreachable!("128 bytes are four 32-byte chunks")
            };
            let m0 = test(load_u8x32(c0));
            let m1 = test(load_u8x32(c1));
            let m2 = test(load_u8x32(c2));
            let m3 = test(load_u8x32(c3));
            let any = _mm256_or_si256(_mm256_or_si256(m0, m1), _mm256_or_si256(m2, m3));
            if _mm256_movemask_epi8(any) != 0 {
                let b0 = _mm256_movemask_epi8(m0) as u32;
                if b0 != 0 {
                    return Some(base + b0.trailing_zeros() as usize);
                }
                let b1 = _mm256_movemask_epi8(m1) as u32;
                if b1 != 0 {
                    return Some(base + 32 + b1.trailing_zeros() as usize);
                }
                let b2 = _mm256_movemask_epi8(m2) as u32;
                if b2 != 0 {
                    return Some(base + 64 + b2.trailing_zeros() as usize);
                }
                let b3 = _mm256_movemask_epi8(m3) as u32;
                return Some(base + 96 + b3.trailing_zeros() as usize);
            }
            base += 128;
        }
        let (chunks, rest) = rem.as_chunks::<32>();
        for c in chunks {
            let m = _mm256_movemask_epi8(test(load_u8x32(c))) as u32;
            if m != 0 {
                return Some(base + m.trailing_zeros() as usize);
            }
            base += 32;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<32>()
        {
            let m = _mm256_movemask_epi8(test(load_u8x32(last))) as u32;
            if m != 0 {
                return Some((n - 32) + m.trailing_zeros() as usize);
            }
        }
        None
    }

    #[target_feature(enable = "avx2")]
    #[inline]
    fn drive_u16_16_avx2(
        hay: &[u16],
        mut test: impl FnMut(__m256i) -> __m256i,
        short: impl FnOnce(&[u16]) -> Option<usize>,
    ) -> Option<usize> {
        let n = hay.len();
        if n < 16 {
            if let (Some(lo), Some(hi)) = (hay.first_chunk::<8>(), hay.last_chunk::<8>()) {
                let m = _mm256_movemask_epi8(test(load_u16x8_pair(lo, hi))) as u32;
                if m != 0 {
                    let lane = (m.trailing_zeros() >> 1) as usize;
                    return Some(if lane < 8 { lane } else { (n - 8) + (lane - 8) });
                }
                return None;
            }
            return short(hay);
        }
        let (quads, rem) = hay.as_chunks::<64>();
        let mut base = 0usize;
        for q in quads {
            let ([c0, c1, c2, c3], []) = q.as_chunks::<16>() else {
                unreachable!("64 u16s are four 16-u16 chunks")
            };
            let m0 = test(load_u16x16(c0));
            let m1 = test(load_u16x16(c1));
            let m2 = test(load_u16x16(c2));
            let m3 = test(load_u16x16(c3));
            let any = _mm256_or_si256(_mm256_or_si256(m0, m1), _mm256_or_si256(m2, m3));
            if _mm256_movemask_epi8(any) != 0 {
                let b0 = _mm256_movemask_epi8(m0) as u32;
                if b0 != 0 {
                    return Some(base + (b0.trailing_zeros() >> 1) as usize);
                }
                let b1 = _mm256_movemask_epi8(m1) as u32;
                if b1 != 0 {
                    return Some(base + 16 + (b1.trailing_zeros() >> 1) as usize);
                }
                let b2 = _mm256_movemask_epi8(m2) as u32;
                if b2 != 0 {
                    return Some(base + 32 + (b2.trailing_zeros() >> 1) as usize);
                }
                let b3 = _mm256_movemask_epi8(m3) as u32;
                return Some(base + 48 + (b3.trailing_zeros() >> 1) as usize);
            }
            base += 64;
        }
        let (chunks, rest) = rem.as_chunks::<16>();
        for c in chunks {
            let m = _mm256_movemask_epi8(test(load_u16x16(c))) as u32;
            if m != 0 {
                return Some(base + (m.trailing_zeros() >> 1) as usize);
            }
            base += 16;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<16>()
        {
            let m = _mm256_movemask_epi8(test(load_u16x16(last))) as u32;
            if m != 0 {
                return Some((n - 16) + (m.trailing_zeros() >> 1) as usize);
            }
        }
        None
    }

    /// Drives 32 `u16`s per step on AVX2 where `test` returns a 32-byte match mask in the
    /// in-lane `_mm256_packs_epi16` qword order `[0..8, 16..24, 8..16, 24..32]`. We only pay for
    /// `_mm256_permute4x64_epi64::<0xD8>` when a match is actually found.
    #[target_feature(enable = "avx2")]
    #[inline]
    fn drive_u16_32_avx2(
        hay: &[u16],
        mut test: impl FnMut(__m256i, __m256i) -> __m256i,
        short: impl FnOnce(&[u16]) -> Option<usize>,
    ) -> Option<usize> {
        let n = hay.len();
        if n < 32 {
            if let (Some(lo), Some(hi)) = (hay.first_chunk::<16>(), hay.last_chunk::<16>()) {
                let matched = test(load_u16x16(lo), load_u16x16(hi));
                if _mm256_movemask_epi8(matched) != 0 {
                    let ordered =
                        _mm256_movemask_epi8(_mm256_permute4x64_epi64::<0xD8>(matched)) as u32;
                    let lane = ordered.trailing_zeros() as usize;
                    return Some(if lane < 16 {
                        lane
                    } else {
                        (n - 16) + (lane - 16)
                    });
                }
                return None;
            }
            return short(hay);
        }
        let (chunks, rest) = hay.as_chunks::<32>();
        let mut base = 0usize;
        for c in chunks {
            let (Some(lo), Some(hi)) = (c.first_chunk::<16>(), c.last_chunk::<16>()) else {
                continue;
            };
            let matched = test(load_u16x16(lo), load_u16x16(hi));
            if _mm256_movemask_epi8(matched) != 0 {
                let ordered =
                    _mm256_movemask_epi8(_mm256_permute4x64_epi64::<0xD8>(matched)) as u32;
                return Some(base + ordered.trailing_zeros() as usize);
            }
            base += 32;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<32>()
            && let (Some(lo), Some(hi)) = (last.first_chunk::<16>(), last.last_chunk::<16>())
        {
            let matched = test(load_u16x16(lo), load_u16x16(hi));
            if _mm256_movemask_epi8(matched) != 0 {
                let ordered =
                    _mm256_movemask_epi8(_mm256_permute4x64_epi64::<0xD8>(matched)) as u32;
                return Some((n - 32) + ordered.trailing_zeros() as usize);
            }
        }
        None
    }

    /// The chunk driver of a pair scan: `test` sees the same lanes of both views.
    #[target_feature(enable = "sse2")]
    #[inline]
    fn drive_pair_u8_16(
        at_a: &[u8],
        at_b: &[u8],
        mut test: impl FnMut(__m128i, __m128i) -> u32,
        short: impl FnOnce(&[u8], &[u8]) -> Option<usize>,
    ) -> Option<usize> {
        let n = at_a.len().min(at_b.len());
        let (at_a, at_b) = (&at_a[..n], &at_b[..n]);
        if n < 16 {
            return match (
                at_a.first_chunk::<8>(),
                at_a.last_chunk::<8>(),
                at_b.first_chunk::<8>(),
                at_b.last_chunk::<8>(),
            ) {
                (Some(alo), Some(ahi), Some(blo), Some(bhi)) => {
                    let m = test(load_u8x8_pair(alo, ahi), load_u8x8_pair(blo, bhi));
                    let lane = m.trailing_zeros() as usize;
                    (m != 0).then_some(if lane < 8 { lane } else { (n - 8) + (lane - 8) })
                }
                _ => short(at_a, at_b),
            };
        }
        let mut base = 0usize;
        for (a, b) in at_a
            .as_chunks::<16>()
            .0
            .iter()
            .zip(at_b.as_chunks::<16>().0)
        {
            let m = test(load_u8x16(a), load_u8x16(b));
            if m != 0 {
                return Some(base + m.trailing_zeros() as usize);
            }
            base += 16;
        }
        if base < n
            && let (Some(a), Some(b)) = (at_a.last_chunk::<16>(), at_b.last_chunk::<16>())
        {
            let m = test(load_u8x16(a), load_u8x16(b));
            if m != 0 {
                return Some((n - 16) + m.trailing_zeros() as usize);
            }
        }
        None
    }

    /// The chunk driver of a pair scan: `test` sees the same lanes of both views.
    #[target_feature(enable = "sse2")]
    #[inline]
    fn drive_pair_u16_8(
        at_a: &[u16],
        at_b: &[u16],
        mut test: impl FnMut(__m128i, __m128i) -> u32,
        short: impl FnOnce(&[u16], &[u16]) -> Option<usize>,
    ) -> Option<usize> {
        let n = at_a.len().min(at_b.len());
        let (at_a, at_b) = (&at_a[..n], &at_b[..n]);
        if n < 8 {
            return match (
                at_a.first_chunk::<4>(),
                at_a.last_chunk::<4>(),
                at_b.first_chunk::<4>(),
                at_b.last_chunk::<4>(),
            ) {
                (Some(alo), Some(ahi), Some(blo), Some(bhi)) => {
                    let m = test(load_u16x4_pair(alo, ahi), load_u16x4_pair(blo, bhi));
                    let lane = (m.trailing_zeros() >> 1) as usize;
                    (m != 0).then_some(if lane < 4 { lane } else { (n - 4) + (lane - 4) })
                }
                _ => short(at_a, at_b),
            };
        }
        let mut base = 0usize;
        for (a, b) in at_a.as_chunks::<8>().0.iter().zip(at_b.as_chunks::<8>().0) {
            let m = test(load_u16x8(a), load_u16x8(b));
            if m != 0 {
                return Some(base + (m.trailing_zeros() >> 1) as usize);
            }
            base += 8;
        }
        if base < n
            && let (Some(a), Some(b)) = (at_a.last_chunk::<8>(), at_b.last_chunk::<8>())
        {
            let m = test(load_u16x8(a), load_u16x8(b));
            if m != 0 {
                return Some((n - 8) + (m.trailing_zeros() >> 1) as usize);
            }
        }
        None
    }

    /// The chunk driver of a pair scan: `test` sees the same lanes of both views.
    #[target_feature(enable = "avx2")]
    #[inline]
    fn drive_pair_u8_32(
        at_a: &[u8],
        at_b: &[u8],
        mut test: impl FnMut(__m256i, __m256i) -> __m256i,
        short: impl FnOnce(&[u8], &[u8]) -> Option<usize>,
    ) -> Option<usize> {
        let n = at_a.len().min(at_b.len());
        let (at_a, at_b) = (&at_a[..n], &at_b[..n]);
        if n < 32 {
            return match (
                at_a.first_chunk::<16>(),
                at_a.last_chunk::<16>(),
                at_b.first_chunk::<16>(),
                at_b.last_chunk::<16>(),
            ) {
                (Some(alo), Some(ahi), Some(blo), Some(bhi)) => {
                    let m = _mm256_movemask_epi8(test(
                        load_u8x16_pair(alo, ahi),
                        load_u8x16_pair(blo, bhi),
                    )) as u32;
                    let lane = m.trailing_zeros() as usize;
                    (m != 0).then_some(if lane < 16 {
                        lane
                    } else {
                        (n - 16) + (lane - 16)
                    })
                }
                _ => short(at_a, at_b),
            };
        }
        let (qa, ra) = at_a.as_chunks::<128>();
        let (qb, rb) = at_b.as_chunks::<128>();
        let mut base = 0usize;
        for (a, b) in qa.iter().zip(qb) {
            let ([a0, a1, a2, a3], []) = a.as_chunks::<32>() else {
                unreachable!("128 bytes are four 32-byte chunks")
            };
            let ([b0, b1, b2, b3], []) = b.as_chunks::<32>() else {
                unreachable!("128 bytes are four 32-byte chunks")
            };
            let m0 = test(load_u8x32(a0), load_u8x32(b0));
            let m1 = test(load_u8x32(a1), load_u8x32(b1));
            let m2 = test(load_u8x32(a2), load_u8x32(b2));
            let m3 = test(load_u8x32(a3), load_u8x32(b3));
            let any = _mm256_or_si256(_mm256_or_si256(m0, m1), _mm256_or_si256(m2, m3));
            if _mm256_movemask_epi8(any) != 0 {
                let k0 = _mm256_movemask_epi8(m0) as u32;
                if k0 != 0 {
                    return Some(base + k0.trailing_zeros() as usize);
                }
                let k1 = _mm256_movemask_epi8(m1) as u32;
                if k1 != 0 {
                    return Some(base + 32 + k1.trailing_zeros() as usize);
                }
                let k2 = _mm256_movemask_epi8(m2) as u32;
                if k2 != 0 {
                    return Some(base + 64 + k2.trailing_zeros() as usize);
                }
                let k3 = _mm256_movemask_epi8(m3) as u32;
                return Some(base + 96 + k3.trailing_zeros() as usize);
            }
            base += 128;
        }
        for (a, b) in ra.as_chunks::<32>().0.iter().zip(rb.as_chunks::<32>().0) {
            let m = _mm256_movemask_epi8(test(load_u8x32(a), load_u8x32(b))) as u32;
            if m != 0 {
                return Some(base + m.trailing_zeros() as usize);
            }
            base += 32;
        }
        if base < n
            && let (Some(a), Some(b)) = (at_a.last_chunk::<32>(), at_b.last_chunk::<32>())
        {
            let m = _mm256_movemask_epi8(test(load_u8x32(a), load_u8x32(b))) as u32;
            if m != 0 {
                return Some((n - 32) + m.trailing_zeros() as usize);
            }
        }
        None
    }

    /// The chunk driver of a pair scan: `test` sees the same lanes of both views.
    #[target_feature(enable = "avx2")]
    #[inline]
    fn drive_pair_u16_16(
        at_a: &[u16],
        at_b: &[u16],
        mut test: impl FnMut(__m256i, __m256i) -> __m256i,
        short: impl FnOnce(&[u16], &[u16]) -> Option<usize>,
    ) -> Option<usize> {
        let n = at_a.len().min(at_b.len());
        let (at_a, at_b) = (&at_a[..n], &at_b[..n]);
        if n < 16 {
            return match (
                at_a.first_chunk::<8>(),
                at_a.last_chunk::<8>(),
                at_b.first_chunk::<8>(),
                at_b.last_chunk::<8>(),
            ) {
                (Some(alo), Some(ahi), Some(blo), Some(bhi)) => {
                    let m = _mm256_movemask_epi8(test(
                        load_u16x8_pair(alo, ahi),
                        load_u16x8_pair(blo, bhi),
                    )) as u32;
                    let lane = (m.trailing_zeros() >> 1) as usize;
                    (m != 0).then_some(if lane < 8 { lane } else { (n - 8) + (lane - 8) })
                }
                _ => short(at_a, at_b),
            };
        }
        let (qa, ra) = at_a.as_chunks::<64>();
        let (qb, rb) = at_b.as_chunks::<64>();
        let mut base = 0usize;
        for (a, b) in qa.iter().zip(qb) {
            let ([a0, a1, a2, a3], []) = a.as_chunks::<16>() else {
                unreachable!("64 u16s are four 16-u16 chunks")
            };
            let ([b0, b1, b2, b3], []) = b.as_chunks::<16>() else {
                unreachable!("64 u16s are four 16-u16 chunks")
            };
            let m0 = test(load_u16x16(a0), load_u16x16(b0));
            let m1 = test(load_u16x16(a1), load_u16x16(b1));
            let m2 = test(load_u16x16(a2), load_u16x16(b2));
            let m3 = test(load_u16x16(a3), load_u16x16(b3));
            let any = _mm256_or_si256(_mm256_or_si256(m0, m1), _mm256_or_si256(m2, m3));
            if _mm256_movemask_epi8(any) != 0 {
                let k0 = _mm256_movemask_epi8(m0) as u32;
                if k0 != 0 {
                    return Some(base + (k0.trailing_zeros() >> 1) as usize);
                }
                let k1 = _mm256_movemask_epi8(m1) as u32;
                if k1 != 0 {
                    return Some(base + 16 + (k1.trailing_zeros() >> 1) as usize);
                }
                let k2 = _mm256_movemask_epi8(m2) as u32;
                if k2 != 0 {
                    return Some(base + 32 + (k2.trailing_zeros() >> 1) as usize);
                }
                let k3 = _mm256_movemask_epi8(m3) as u32;
                return Some(base + 48 + (k3.trailing_zeros() >> 1) as usize);
            }
            base += 64;
        }
        for (a, b) in ra.as_chunks::<16>().0.iter().zip(rb.as_chunks::<16>().0) {
            let m = _mm256_movemask_epi8(test(load_u16x16(a), load_u16x16(b))) as u32;
            if m != 0 {
                return Some(base + (m.trailing_zeros() >> 1) as usize);
            }
            base += 16;
        }
        if base < n
            && let (Some(a), Some(b)) = (at_a.last_chunk::<16>(), at_b.last_chunk::<16>())
        {
            let m = _mm256_movemask_epi8(test(load_u16x16(a), load_u16x16(b))) as u32;
            if m != 0 {
                return Some((n - 16) + (m.trailing_zeros() >> 1) as usize);
            }
        }
        None
    }

    // -- set bodies: a 32-byte table is two 16-byte lookups --

    /// The lanes of `v` (bytes) that are in the set below 256 with the halves `lo` and `hi`: all
    /// bits of the lane, or none.
    #[target_feature(enable = "ssse3")]
    #[inline]
    fn in_low_128(v: __m128i, lo: __m128i, hi: __m128i) -> __m128i {
        // The byte index is 0..=31. `pshufb` gives 0 for an index with bit 7 set, and else takes
        // its low 4 bits: +0x70 sets bit 7 from 16 on, -0x10 sets it below 16.
        let i = _mm_and_si128(_mm_srli_epi16::<3>(v), _mm_set1_epi8(0x1F));
        let table = _mm_or_si128(
            _mm_shuffle_epi8(lo, _mm_add_epi8(i, _mm_set1_epi8(0x70))),
            _mm_shuffle_epi8(hi, _mm_sub_epi8(i, _mm_set1_epi8(0x10))),
        );
        let bit = _mm_shuffle_epi8(
            load_u8x16(&BIT_MASK_LUT),
            _mm_and_si128(v, _mm_set1_epi8(0x07)),
        );
        _mm_cmpeq_epi8(_mm_and_si128(table, bit), bit)
    }

    /// [`in_low_128`] on 32 bytes.
    #[target_feature(enable = "avx2")]
    #[inline]
    fn in_low_256(v: __m256i, lo: __m256i, hi: __m256i) -> __m256i {
        let i = _mm256_and_si256(_mm256_srli_epi16::<3>(v), _mm256_set1_epi8(0x1F));
        let table = _mm256_or_si256(
            _mm256_shuffle_epi8(lo, _mm256_add_epi8(i, _mm256_set1_epi8(0x70))),
            _mm256_shuffle_epi8(hi, _mm256_sub_epi8(i, _mm256_set1_epi8(0x10))),
        );
        let bit = _mm256_shuffle_epi8(
            table_256(&BIT_MASK_LUT),
            _mm256_and_si256(v, _mm256_set1_epi8(0x07)),
        );
        _mm256_cmpeq_epi8(_mm256_and_si256(table, bit), bit)
    }

    /// The `u16` lanes of `v` that are in `set`: all bits of the lane, or none.
    #[target_feature(enable = "ssse3")]
    #[inline]
    fn in_wide_128(v: __m128i, set: &UnitSet) -> __m128i {
        let (lo, hi) = set.halves();
        let low_byte = _mm_set1_epi16(0x00FF);
        // The lookup of the low byte, for the lanes below 256.
        let low = in_low_128(v, load_u8x16(lo), load_u8x16(hi));
        let low = _mm_cmpeq_epi16(_mm_and_si128(low, low_byte), low_byte);
        let below = _mm_cmpeq_epi16(_mm_srli_epi16::<8>(v), _mm_setzero_si128());
        let above = _mm_cmpeq_epi16(
            _mm_and_si128(v, _mm_set1_epi16(set.above_mask as i16)),
            _mm_set1_epi16(set.above as i16),
        );
        _mm_or_si128(_mm_and_si128(below, low), _mm_andnot_si128(below, above))
    }

    /// [`in_wide_128`] on 16 lanes.
    #[target_feature(enable = "avx2")]
    #[inline]
    fn in_wide_256(v: __m256i, set: &UnitSet) -> __m256i {
        let (lo, hi) = set.halves();
        let low_byte = _mm256_set1_epi16(0x00FF);
        let low = in_low_256(v, table_256(lo), table_256(hi));
        let low = _mm256_cmpeq_epi16(_mm256_and_si256(low, low_byte), low_byte);
        let below = _mm256_cmpeq_epi16(_mm256_srli_epi16::<8>(v), _mm256_setzero_si256());
        let above = _mm256_cmpeq_epi16(
            _mm256_and_si256(v, _mm256_set1_epi16(set.above_mask as i16)),
            _mm256_set1_epi16(set.above as i16),
        );
        _mm256_or_si256(
            _mm256_and_si256(below, low),
            _mm256_andnot_si256(below, above),
        )
    }

    #[target_feature(enable = "ssse3")]
    pub(super) fn in_set_u8_ssse3(hay: &[u8], set: &UnitSet) -> Option<usize> {
        let (lo, hi) = set.halves();
        let (lo, hi) = (load_u8x16(lo), load_u8x16(hi));
        drive_u8_16(
            hay,
            |v| _mm_movemask_epi8(in_low_128(v, lo, hi)) as u32,
            |h| scalar_in_set_u8(h, set),
        )
    }

    #[target_feature(enable = "ssse3")]
    pub(super) fn in_set_u16_ssse3(hay: &[u16], set: &UnitSet) -> Option<usize> {
        drive_u16_8(
            hay,
            |v| _mm_movemask_epi8(in_wide_128(v, set)) as u32,
            |h| scalar_in_set_u16(h, set),
        )
    }

    #[target_feature(enable = "ssse3")]
    pub(super) fn in_sets_u8_ssse3(
        at_a: &[u8],
        at_b: &[u8],
        a: &UnitSet,
        b: &UnitSet,
    ) -> Option<usize> {
        let ((alo, ahi), (blo, bhi)) = (a.halves(), b.halves());
        let (alo, ahi) = (load_u8x16(alo), load_u8x16(ahi));
        let (blo, bhi) = (load_u8x16(blo), load_u8x16(bhi));
        drive_pair_u8_16(
            at_a,
            at_b,
            |x, y| {
                let both = _mm_and_si128(in_low_128(x, alo, ahi), in_low_128(y, blo, bhi));
                _mm_movemask_epi8(both) as u32
            },
            |x, y| scalar_in_sets_u8(x, y, a, b),
        )
    }

    #[target_feature(enable = "ssse3")]
    pub(super) fn in_sets_u16_ssse3(
        at_a: &[u16],
        at_b: &[u16],
        a: &UnitSet,
        b: &UnitSet,
    ) -> Option<usize> {
        drive_pair_u16_8(
            at_a,
            at_b,
            |x, y| _mm_movemask_epi8(_mm_and_si128(in_wide_128(x, a), in_wide_128(y, b))) as u32,
            |x, y| scalar_in_sets_u16(x, y, a, b),
        )
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn in_set_u8_avx2(hay: &[u8], set: &UnitSet) -> Option<usize> {
        let (lo, hi) = set.halves();
        let (lo, hi) = (table_256(lo), table_256(hi));
        drive_u8_32_avx2(hay, |v| in_low_256(v, lo, hi), |h| in_set_u8_ssse3(h, set))
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn in_set_u16_avx2(hay: &[u16], set: &UnitSet) -> Option<usize> {
        drive_u16_16_avx2(hay, |v| in_wide_256(v, set), |h| in_set_u16_ssse3(h, set))
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn in_sets_u8_avx2(
        at_a: &[u8],
        at_b: &[u8],
        a: &UnitSet,
        b: &UnitSet,
    ) -> Option<usize> {
        let ((alo, ahi), (blo, bhi)) = (a.halves(), b.halves());
        let (alo, ahi) = (table_256(alo), table_256(ahi));
        let (blo, bhi) = (table_256(blo), table_256(bhi));
        drive_pair_u8_32(
            at_a,
            at_b,
            |x, y| _mm256_and_si256(in_low_256(x, alo, ahi), in_low_256(y, blo, bhi)),
            |x, y| in_sets_u8_ssse3(x, y, a, b),
        )
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn in_sets_u16_avx2(
        at_a: &[u16],
        at_b: &[u16],
        a: &UnitSet,
        b: &UnitSet,
    ) -> Option<usize> {
        drive_pair_u16_16(
            at_a,
            at_b,
            |x, y| _mm256_and_si256(in_wide_256(x, a), in_wide_256(y, b)),
            |x, y| in_sets_u16_ssse3(x, y, a, b),
        )
    }

    // -- SSE2 bodies --

    #[target_feature(enable = "sse2")]
    pub(super) fn pair_u8_sse2(at_a: &[u8], at_b: &[u8], a: u8, b: u8) -> Option<usize> {
        let (va, vb) = (_mm_set1_epi8(a as i8), _mm_set1_epi8(b as i8));
        drive_pair_u8_16(
            at_a,
            at_b,
            |x, y| {
                _mm_movemask_epi8(_mm_and_si128(_mm_cmpeq_epi8(x, va), _mm_cmpeq_epi8(y, vb)))
                    as u32
            },
            |x, y| scalar_pair_u8(x, y, a, b),
        )
    }

    #[target_feature(enable = "sse2")]
    pub(super) fn pair_u16_sse2(at_a: &[u16], at_b: &[u16], a: u16, b: u16) -> Option<usize> {
        let (va, vb) = (_mm_set1_epi16(a as i16), _mm_set1_epi16(b as i16));
        drive_pair_u16_8(
            at_a,
            at_b,
            |x, y| {
                _mm_movemask_epi8(_mm_and_si128(
                    _mm_cmpeq_epi16(x, va),
                    _mm_cmpeq_epi16(y, vb),
                )) as u32
            },
            |x, y| scalar_pair_u16(x, y, a, b),
        )
    }

    #[target_feature(enable = "ssse3")]
    pub(super) fn pair_u8_ssse3(at_a: &[u8], at_b: &[u8], a: u8, b: u8) -> Option<usize> {
        pair_u8_sse2(at_a, at_b, a, b)
    }

    #[target_feature(enable = "ssse3")]
    pub(super) fn pair_u16_ssse3(at_a: &[u16], at_b: &[u16], a: u16, b: u16) -> Option<usize> {
        pair_u16_sse2(at_a, at_b, a, b)
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn pair_u8_avx2(at_a: &[u8], at_b: &[u8], a: u8, b: u8) -> Option<usize> {
        let (va, vb) = (_mm256_set1_epi8(a as i8), _mm256_set1_epi8(b as i8));
        drive_pair_u8_32(
            at_a,
            at_b,
            |x, y| _mm256_and_si256(_mm256_cmpeq_epi8(x, va), _mm256_cmpeq_epi8(y, vb)),
            |x, y| pair_u8_sse2(x, y, a, b),
        )
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn pair_u16_avx2(at_a: &[u16], at_b: &[u16], a: u16, b: u16) -> Option<usize> {
        let (va, vb) = (_mm256_set1_epi16(a as i16), _mm256_set1_epi16(b as i16));
        drive_pair_u16_16(
            at_a,
            at_b,
            |x, y| _mm256_and_si256(_mm256_cmpeq_epi16(x, va), _mm256_cmpeq_epi16(y, vb)),
            |x, y| pair_u16_sse2(x, y, a, b),
        )
    }

    #[target_feature(enable = "sse2")]
    pub(super) fn char_u8_sse2(hay: &[u8], ch: u8) -> Option<usize> {
        let needle = _mm_set1_epi8(ch as i8);
        drive_u8_16(
            hay,
            |v| _mm_movemask_epi8(_mm_cmpeq_epi8(v, needle)) as u32,
            |h| scalar_char_u8(h, ch),
        )
    }

    #[target_feature(enable = "sse2")]
    pub(super) fn char_u16_sse2(hay: &[u16], ch: u16) -> Option<usize> {
        let needle = _mm_set1_epi16(ch as i16);
        drive_u16_8(
            hay,
            |v| _mm_movemask_epi8(_mm_cmpeq_epi16(v, needle)) as u32,
            |h| scalar_char_u16(h, ch),
        )
    }

    #[target_feature(enable = "sse2")]
    pub(super) fn char_and_u8_sse2(hay: &[u8], ch: u8, mask: u8) -> Option<usize> {
        let needle = _mm_set1_epi8(ch as i8);
        let mask_v = _mm_set1_epi8(mask as i8);
        drive_u8_16(
            hay,
            |v| _mm_movemask_epi8(_mm_cmpeq_epi8(_mm_and_si128(v, mask_v), needle)) as u32,
            |h| scalar_char_and_u8(h, ch, mask),
        )
    }

    #[target_feature(enable = "sse2")]
    pub(super) fn char_and_u16_sse2(hay: &[u16], ch: u16, mask: u16) -> Option<usize> {
        let needle = _mm_set1_epi16(ch as i16);
        let mask_v = _mm_set1_epi16(mask as i16);
        drive_u16_8(
            hay,
            |v| _mm_movemask_epi8(_mm_cmpeq_epi16(_mm_and_si128(v, mask_v), needle)) as u32,
            |h| scalar_char_and_u16(h, ch, mask),
        )
    }

    #[target_feature(enable = "sse2")]
    pub(super) fn char_or_u8_sse2(hay: &[u8], c1: u8, c2: u8) -> Option<usize> {
        let v1 = _mm_set1_epi8(c1 as i8);
        let v2 = _mm_set1_epi8(c2 as i8);
        drive_u8_16(
            hay,
            |v| {
                _mm_movemask_epi8(_mm_or_si128(_mm_cmpeq_epi8(v, v1), _mm_cmpeq_epi8(v, v2))) as u32
            },
            |h| scalar_char_or_u8(h, c1, c2),
        )
    }

    #[target_feature(enable = "sse2")]
    pub(super) fn char_or_u16_sse2(hay: &[u16], c1: u16, c2: u16) -> Option<usize> {
        let v1 = _mm_set1_epi16(c1 as i16);
        let v2 = _mm_set1_epi16(c2 as i16);
        drive_u16_8(
            hay,
            |v| {
                _mm_movemask_epi8(_mm_or_si128(_mm_cmpeq_epi16(v, v1), _mm_cmpeq_epi16(v, v2)))
                    as u32
            },
            |h| scalar_char_or_u16(h, c1, c2),
        )
    }

    // -- SSSE3 bodies --

    #[target_feature(enable = "ssse3")]
    pub(super) fn char_u8_ssse3(hay: &[u8], ch: u8) -> Option<usize> {
        char_u8_sse2(hay, ch)
    }

    #[target_feature(enable = "ssse3")]
    pub(super) fn char_u16_ssse3(hay: &[u16], ch: u16) -> Option<usize> {
        char_u16_sse2(hay, ch)
    }

    #[target_feature(enable = "ssse3")]
    pub(super) fn char_and_u8_ssse3(hay: &[u8], ch: u8, mask: u8) -> Option<usize> {
        char_and_u8_sse2(hay, ch, mask)
    }

    #[target_feature(enable = "ssse3")]
    pub(super) fn char_and_u16_ssse3(hay: &[u16], ch: u16, mask: u16) -> Option<usize> {
        char_and_u16_sse2(hay, ch, mask)
    }

    #[target_feature(enable = "ssse3")]
    pub(super) fn char_or_u8_ssse3(hay: &[u8], c1: u8, c2: u8) -> Option<usize> {
        char_or_u8_sse2(hay, c1, c2)
    }

    #[target_feature(enable = "ssse3")]
    pub(super) fn char_or_u16_ssse3(hay: &[u16], c1: u16, c2: u16) -> Option<usize> {
        char_or_u16_sse2(hay, c1, c2)
    }

    #[target_feature(enable = "ssse3")]
    pub(super) fn bit_table_u8_ssse3(hay: &[u8], table: &[u8; 16]) -> Option<usize> {
        let tbl_v = load_u8x16(table);
        let bit_lut = load_u8x16(&BIT_MASK_LUT);
        let mask_0f = _mm_set1_epi8(0x0F);
        drive_u8_16(
            hay,
            |v| {
                let byte_idx = _mm_and_si128(_mm_srli_epi16::<3>(v), mask_0f);
                let bit_idx = _mm_and_si128(v, mask_0f);
                let lut = _mm_shuffle_epi8(tbl_v, byte_idx);
                let bit = _mm_shuffle_epi8(bit_lut, bit_idx);
                let hit = _mm_cmpeq_epi8(_mm_and_si128(lut, bit), bit);
                _mm_movemask_epi8(hit) as u32
            },
            |h| scalar_bit_table_u8(h, table),
        )
    }

    #[target_feature(enable = "ssse3")]
    pub(super) fn bit_table_u16_ssse3(hay: &[u16], table: &[u8; 16]) -> Option<usize> {
        let tbl_v = load_u8x16(table);
        let bit_lut = load_u8x16(&BIT_MASK_LUT);
        let mask_7f = _mm_set1_epi16(0x007F);
        let mask_0f = _mm_set1_epi8(0x0F);
        drive_u16_16_ssse3(
            hay,
            |v0, v1| {
                let p = _mm_packs_epi16(_mm_and_si128(v0, mask_7f), _mm_and_si128(v1, mask_7f));
                let byte_idx = _mm_and_si128(_mm_srli_epi16::<3>(p), mask_0f);
                let lut = _mm_shuffle_epi8(tbl_v, byte_idx);
                // Every lane of `p` is in `0..=127` (bit 7 == 0), so pshufb indexes by `p & 0x0F`.
                let bit = _mm_shuffle_epi8(bit_lut, p);
                let hit = _mm_cmpeq_epi8(_mm_and_si128(lut, bit), bit);
                _mm_movemask_epi8(hit) as u32
            },
            |h| scalar_bit_table_u16(h, table),
        )
    }

    #[target_feature(enable = "ssse3")]
    pub(super) fn gt_not_bit_u8_ssse3(hay: &[u8], limit: u8, table: &[u8; 16]) -> Option<usize> {
        let tbl_v = load_u8x16(table);
        let bit_lut = load_u8x16(&BIT_MASK_LUT);
        let mask_0f = _mm_set1_epi8(0x0F);
        let zero = _mm_setzero_si128();
        let sign = _mm_set1_epi8(i8::MIN);
        let limit_bias = _mm_set1_epi8((limit ^ 0x80) as i8);
        drive_u8_16(
            hay,
            |v| {
                let gt = _mm_cmpgt_epi8(_mm_xor_si128(v, sign), limit_bias);
                let byte_idx = _mm_and_si128(_mm_srli_epi16::<3>(v), mask_0f);
                let bit_idx = _mm_and_si128(v, mask_0f);
                let lut = _mm_shuffle_epi8(tbl_v, byte_idx);
                let bit = _mm_shuffle_epi8(bit_lut, bit_idx);
                let not_in = _mm_cmpeq_epi8(_mm_and_si128(lut, bit), zero);
                _mm_movemask_epi8(_mm_or_si128(gt, not_in)) as u32
            },
            |h| scalar_gt_not_bit_u8(h, limit, table),
        )
    }

    #[target_feature(enable = "ssse3")]
    pub(super) fn gt_not_bit_u16_ssse3(hay: &[u16], limit: u16, table: &[u8; 16]) -> Option<usize> {
        let tbl_v = load_u8x16(table);
        let bit_lut = load_u8x16(&BIT_MASK_LUT);
        let mask_7f = _mm_set1_epi16(0x007F);
        let mask_0f = _mm_set1_epi8(0x0F);
        let zero = _mm_setzero_si128();
        let sign = _mm_set1_epi16(i16::MIN);
        let limit_bias = _mm_set1_epi16((limit ^ 0x8000) as i16);
        drive_u16_16_ssse3(
            hay,
            |v0, v1| {
                let gt0 = _mm_cmpgt_epi16(_mm_xor_si128(v0, sign), limit_bias);
                let gt1 = _mm_cmpgt_epi16(_mm_xor_si128(v1, sign), limit_bias);
                // Signed packs_epi16 preserves -1i16 (0xFFFF) as -1i8 (0xFF); packus would zero it.
                let gt = _mm_packs_epi16(gt0, gt1);
                let p = _mm_packs_epi16(_mm_and_si128(v0, mask_7f), _mm_and_si128(v1, mask_7f));
                let byte_idx = _mm_and_si128(_mm_srli_epi16::<3>(p), mask_0f);
                let lut = _mm_shuffle_epi8(tbl_v, byte_idx);
                let bit = _mm_shuffle_epi8(bit_lut, p);
                let not_in = _mm_cmpeq_epi8(_mm_and_si128(lut, bit), zero);
                _mm_movemask_epi8(_mm_or_si128(gt, not_in)) as u32
            },
            |h| scalar_gt_not_bit_u16(h, limit, table),
        )
    }

    // -- AVX2 bodies --

    #[target_feature(enable = "avx2")]
    pub(super) fn char_u8_avx2(hay: &[u8], ch: u8) -> Option<usize> {
        let needle = _mm256_set1_epi8(ch as i8);
        drive_u8_32_avx2(
            hay,
            |v| _mm256_cmpeq_epi8(v, needle),
            |h| char_u8_sse2(h, ch),
        )
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn char_u16_avx2(hay: &[u16], ch: u16) -> Option<usize> {
        let needle = _mm256_set1_epi16(ch as i16);
        drive_u16_16_avx2(
            hay,
            |v| _mm256_cmpeq_epi16(v, needle),
            |h| char_u16_sse2(h, ch),
        )
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn char_and_u8_avx2(hay: &[u8], ch: u8, mask: u8) -> Option<usize> {
        let needle = _mm256_set1_epi8(ch as i8);
        let mask_v = _mm256_set1_epi8(mask as i8);
        drive_u8_32_avx2(
            hay,
            |v| _mm256_cmpeq_epi8(_mm256_and_si256(v, mask_v), needle),
            |h| char_and_u8_sse2(h, ch, mask),
        )
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn char_and_u16_avx2(hay: &[u16], ch: u16, mask: u16) -> Option<usize> {
        let needle = _mm256_set1_epi16(ch as i16);
        let mask_v = _mm256_set1_epi16(mask as i16);
        drive_u16_16_avx2(
            hay,
            |v| _mm256_cmpeq_epi16(_mm256_and_si256(v, mask_v), needle),
            |h| char_and_u16_sse2(h, ch, mask),
        )
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn char_or_u8_avx2(hay: &[u8], c1: u8, c2: u8) -> Option<usize> {
        let v1 = _mm256_set1_epi8(c1 as i8);
        let v2 = _mm256_set1_epi8(c2 as i8);
        drive_u8_32_avx2(
            hay,
            |v| _mm256_or_si256(_mm256_cmpeq_epi8(v, v1), _mm256_cmpeq_epi8(v, v2)),
            |h| char_or_u8_sse2(h, c1, c2),
        )
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn char_or_u16_avx2(hay: &[u16], c1: u16, c2: u16) -> Option<usize> {
        let v1 = _mm256_set1_epi16(c1 as i16);
        let v2 = _mm256_set1_epi16(c2 as i16);
        drive_u16_16_avx2(
            hay,
            |v| _mm256_or_si256(_mm256_cmpeq_epi16(v, v1), _mm256_cmpeq_epi16(v, v2)),
            |h| char_or_u16_sse2(h, c1, c2),
        )
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn bit_table_u8_avx2(hay: &[u8], table: &[u8; 16]) -> Option<usize> {
        let tbl_v = table_256(table);
        let bit_lut = table_256(&BIT_MASK_LUT);
        let mask_0f = _mm256_set1_epi8(0x0F);
        drive_u8_32_avx2(
            hay,
            |v| {
                let byte_idx = _mm256_and_si256(_mm256_srli_epi16::<3>(v), mask_0f);
                let bit_idx = _mm256_and_si256(v, mask_0f);
                let lut = _mm256_shuffle_epi8(tbl_v, byte_idx);
                let bit = _mm256_shuffle_epi8(bit_lut, bit_idx);
                _mm256_cmpeq_epi8(_mm256_and_si256(lut, bit), bit)
            },
            |h| bit_table_u8_ssse3(h, table),
        )
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn bit_table_u16_avx2(hay: &[u16], table: &[u8; 16]) -> Option<usize> {
        let tbl_v = table_256(table);
        let bit_lut = table_256(&BIT_MASK_LUT);
        let mask_7f = _mm256_set1_epi16(0x007F);
        let mask_0f = _mm256_set1_epi8(0x0F);
        drive_u16_32_avx2(
            hay,
            |v0, v1| {
                let p = _mm256_packs_epi16(
                    _mm256_and_si256(v0, mask_7f),
                    _mm256_and_si256(v1, mask_7f),
                );
                let byte_idx = _mm256_and_si256(_mm256_srli_epi16::<3>(p), mask_0f);
                let lut = _mm256_shuffle_epi8(tbl_v, byte_idx);
                let bit = _mm256_shuffle_epi8(bit_lut, p);
                _mm256_cmpeq_epi8(_mm256_and_si256(lut, bit), bit)
            },
            |h| bit_table_u16_ssse3(h, table),
        )
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn gt_not_bit_u8_avx2(hay: &[u8], limit: u8, table: &[u8; 16]) -> Option<usize> {
        let tbl_v = table_256(table);
        let bit_lut = table_256(&BIT_MASK_LUT);
        let mask_0f = _mm256_set1_epi8(0x0F);
        let zero = _mm256_setzero_si256();
        let sign = _mm256_set1_epi8(i8::MIN);
        let limit_bias = _mm256_set1_epi8((limit ^ 0x80) as i8);
        drive_u8_32_avx2(
            hay,
            |v| {
                let gt = _mm256_cmpgt_epi8(_mm256_xor_si256(v, sign), limit_bias);
                let byte_idx = _mm256_and_si256(_mm256_srli_epi16::<3>(v), mask_0f);
                let bit_idx = _mm256_and_si256(v, mask_0f);
                let lut = _mm256_shuffle_epi8(tbl_v, byte_idx);
                let bit = _mm256_shuffle_epi8(bit_lut, bit_idx);
                let not_in = _mm256_cmpeq_epi8(_mm256_and_si256(lut, bit), zero);
                _mm256_or_si256(gt, not_in)
            },
            |h| gt_not_bit_u8_ssse3(h, limit, table),
        )
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn gt_not_bit_u16_avx2(hay: &[u16], limit: u16, table: &[u8; 16]) -> Option<usize> {
        let tbl_v = table_256(table);
        let bit_lut = table_256(&BIT_MASK_LUT);
        let mask_7f = _mm256_set1_epi16(0x007F);
        let mask_0f = _mm256_set1_epi8(0x0F);
        let zero = _mm256_setzero_si256();
        let sign = _mm256_set1_epi16(i16::MIN);
        let limit_bias = _mm256_set1_epi16((limit ^ 0x8000) as i16);
        drive_u16_32_avx2(
            hay,
            |v0, v1| {
                let gt0 = _mm256_cmpgt_epi16(_mm256_xor_si256(v0, sign), limit_bias);
                let gt1 = _mm256_cmpgt_epi16(_mm256_xor_si256(v1, sign), limit_bias);
                // Signed packs_epi16 preserves -1i16 (0xFFFF) as -1i8 (0xFF); packus would zero it.
                // Both `gt` and `p` share the same in-lane qword order; drive_u16_32_avx2 permutes
                // by 0xD8 on match.
                let gt = _mm256_packs_epi16(gt0, gt1);
                let p = _mm256_packs_epi16(
                    _mm256_and_si256(v0, mask_7f),
                    _mm256_and_si256(v1, mask_7f),
                );
                let byte_idx = _mm256_and_si256(_mm256_srli_epi16::<3>(p), mask_0f);
                let lut = _mm256_shuffle_epi8(tbl_v, byte_idx);
                let bit = _mm256_shuffle_epi8(bit_lut, p);
                let not_in = _mm256_cmpeq_epi8(_mm256_and_si256(lut, bit), zero);
                _mm256_or_si256(gt, not_in)
            },
            |h| gt_not_bit_u16_ssse3(h, limit, table),
        )
    }
}

// ---- aarch64 little-endian NEON body (safe #[target_feature] fns, zero raw pointers) -------

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod neon {
    use core::arch::aarch64::{
        uint8x16_t, uint8x16x2_t, uint16x8_t, vandq_u8, vandq_u16, vbslq_u16, vceqq_u8, vceqq_u16,
        vcgtq_u8, vcgtq_u16, vdupq_n_u8, vdupq_n_u16, vornq_u8, vorrq_u8, vorrq_u16, vqtbl1q_u8,
        vqtbl2q_u8, vreinterpretq_u8_u16, vreinterpretq_u16_u8, vshrq_n_u8, vtstq_u8, vtstq_u16,
        vuzp1q_u8,
    };

    use super::super::neon::{
        load_u8x8_pair, load_u8x16, load_u16x4_pair, load_u16x8, nibble_bits, u16_lane_bits,
    };
    use super::{
        BIT_MASK_LUT, UnitSet, scalar_bit_table_u8, scalar_bit_table_u16, scalar_char_and_u8,
        scalar_char_and_u16, scalar_char_or_u8, scalar_char_or_u16, scalar_char_u8,
        scalar_char_u16, scalar_gt_not_bit_u8, scalar_gt_not_bit_u16, scalar_in_set_u8,
        scalar_in_set_u16, scalar_in_sets_u8, scalar_in_sets_u16, scalar_pair_u8, scalar_pair_u16,
    };

    #[target_feature(enable = "neon")]
    #[inline]
    fn drive_u8_16(
        hay: &[u8],
        mut test: impl FnMut(uint8x16_t) -> uint8x16_t,
        scalar: impl FnOnce(&[u8]) -> Option<usize>,
    ) -> Option<usize> {
        let n = hay.len();
        if n < 16 {
            return match (hay.first_chunk::<8>(), hay.last_chunk::<8>()) {
                (Some(lo), Some(hi)) => {
                    let m = nibble_bits(test(load_u8x8_pair(lo, hi)));
                    if m != 0 {
                        let lane = (m.trailing_zeros() >> 2) as usize;
                        Some(if lane < 8 { lane } else { (n - 8) + (lane - 8) })
                    } else {
                        None
                    }
                }
                _ => scalar(hay),
            };
        }
        let (quads, rem) = hay.as_chunks::<64>();
        let mut base = 0usize;
        for q in quads {
            let ([c0, c1, c2, c3], []) = q.as_chunks::<16>() else {
                unreachable!("64 bytes are four 16-byte chunks")
            };
            let m0 = test(load_u8x16(c0));
            let m1 = test(load_u8x16(c1));
            let m2 = test(load_u8x16(c2));
            let m3 = test(load_u8x16(c3));
            let any = vorrq_u8(vorrq_u8(m0, m1), vorrq_u8(m2, m3));
            if nibble_bits(any) != 0 {
                let b0 = nibble_bits(m0);
                if b0 != 0 {
                    return Some(base + (b0.trailing_zeros() >> 2) as usize);
                }
                let b1 = nibble_bits(m1);
                if b1 != 0 {
                    return Some(base + 16 + (b1.trailing_zeros() >> 2) as usize);
                }
                let b2 = nibble_bits(m2);
                if b2 != 0 {
                    return Some(base + 32 + (b2.trailing_zeros() >> 2) as usize);
                }
                let b3 = nibble_bits(m3);
                return Some(base + 48 + (b3.trailing_zeros() >> 2) as usize);
            }
            base += 64;
        }
        let (chunks, rest) = rem.as_chunks::<16>();
        for c in chunks {
            let m = nibble_bits(test(load_u8x16(c)));
            if m != 0 {
                return Some(base + (m.trailing_zeros() >> 2) as usize);
            }
            base += 16;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<16>()
        {
            let m = nibble_bits(test(load_u8x16(last)));
            if m != 0 {
                return Some((n - 16) + (m.trailing_zeros() >> 2) as usize);
            }
        }
        None
    }

    #[target_feature(enable = "neon")]
    #[inline]
    fn drive_u16_8(
        hay: &[u16],
        mut test: impl FnMut(uint16x8_t) -> uint16x8_t,
        scalar: impl FnOnce(&[u16]) -> Option<usize>,
    ) -> Option<usize> {
        let n = hay.len();
        if n < 8 {
            return match (hay.first_chunk::<4>(), hay.last_chunk::<4>()) {
                (Some(lo), Some(hi)) => {
                    let m = u16_lane_bits(test(load_u16x4_pair(lo, hi)));
                    if m != 0 {
                        let lane = (m.trailing_zeros() >> 3) as usize;
                        Some(if lane < 4 { lane } else { (n - 4) + (lane - 4) })
                    } else {
                        None
                    }
                }
                _ => scalar(hay),
            };
        }
        let (quads, rem) = hay.as_chunks::<32>();
        let mut base = 0usize;
        for q in quads {
            let ([c0, c1, c2, c3], []) = q.as_chunks::<8>() else {
                unreachable!("32 u16s are four 8-u16 chunks")
            };
            let m0 = test(load_u16x8(c0));
            let m1 = test(load_u16x8(c1));
            let m2 = test(load_u16x8(c2));
            let m3 = test(load_u16x8(c3));
            let any = vorrq_u16(vorrq_u16(m0, m1), vorrq_u16(m2, m3));
            if u16_lane_bits(any) != 0 {
                let b0 = u16_lane_bits(m0);
                if b0 != 0 {
                    return Some(base + (b0.trailing_zeros() >> 3) as usize);
                }
                let b1 = u16_lane_bits(m1);
                if b1 != 0 {
                    return Some(base + 8 + (b1.trailing_zeros() >> 3) as usize);
                }
                let b2 = u16_lane_bits(m2);
                if b2 != 0 {
                    return Some(base + 16 + (b2.trailing_zeros() >> 3) as usize);
                }
                let b3 = u16_lane_bits(m3);
                return Some(base + 24 + (b3.trailing_zeros() >> 3) as usize);
            }
            base += 32;
        }
        let (chunks, rest) = rem.as_chunks::<8>();
        for c in chunks {
            let m = u16_lane_bits(test(load_u16x8(c)));
            if m != 0 {
                return Some(base + (m.trailing_zeros() >> 3) as usize);
            }
            base += 8;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<8>()
        {
            let m = u16_lane_bits(test(load_u16x8(last)));
            if m != 0 {
                return Some((n - 8) + (m.trailing_zeros() >> 3) as usize);
            }
        }
        None
    }

    #[target_feature(enable = "neon")]
    #[inline]
    fn drive_u16_16(
        hay: &[u16],
        mut test: impl FnMut(uint16x8_t, uint16x8_t) -> uint8x16_t,
        scalar: impl FnOnce(&[u16]) -> Option<usize>,
    ) -> Option<usize> {
        let n = hay.len();
        if n < 16 {
            if let (Some(lo), Some(hi)) = (hay.first_chunk::<8>(), hay.last_chunk::<8>()) {
                let m = nibble_bits(test(load_u16x8(lo), load_u16x8(hi)));
                if m != 0 {
                    let lane = (m.trailing_zeros() >> 2) as usize;
                    return Some(if lane < 8 { lane } else { (n - 8) + (lane - 8) });
                }
                return None;
            }
            if let (Some(lo), Some(hi)) = (hay.first_chunk::<4>(), hay.last_chunk::<4>()) {
                let v = load_u16x4_pair(lo, hi);
                let m = nibble_bits(test(v, v));
                if m != 0 {
                    let lane = (m.trailing_zeros() >> 2) as usize;
                    return Some(if lane < 4 { lane } else { (n - 4) + (lane - 4) });
                }
                return None;
            }
            return scalar(hay);
        }
        let (pairs, rem) = hay.as_chunks::<32>();
        let mut base = 0usize;
        for p in pairs {
            let ([c0, c1, c2, c3], []) = p.as_chunks::<8>() else {
                unreachable!("32 u16s are four 8-u16 chunks")
            };
            let m0 = test(load_u16x8(c0), load_u16x8(c1));
            let m1 = test(load_u16x8(c2), load_u16x8(c3));
            if nibble_bits(vorrq_u8(m0, m1)) != 0 {
                let b0 = nibble_bits(m0);
                if b0 != 0 {
                    return Some(base + (b0.trailing_zeros() >> 2) as usize);
                }
                let b1 = nibble_bits(m1);
                return Some(base + 16 + (b1.trailing_zeros() >> 2) as usize);
            }
            base += 32;
        }
        let (chunks, rest) = rem.as_chunks::<16>();
        for c in chunks {
            let (Some(lo), Some(hi)) = (c.first_chunk::<8>(), c.last_chunk::<8>()) else {
                continue;
            };
            let m = nibble_bits(test(load_u16x8(lo), load_u16x8(hi)));
            if m != 0 {
                return Some(base + (m.trailing_zeros() >> 2) as usize);
            }
            base += 16;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<16>()
            && let (Some(lo), Some(hi)) = (last.first_chunk::<8>(), last.last_chunk::<8>())
        {
            let m = nibble_bits(test(load_u16x8(lo), load_u16x8(hi)));
            if m != 0 {
                return Some((n - 16) + (m.trailing_zeros() >> 2) as usize);
            }
        }
        None
    }

    /// The chunk driver of a pair scan: `test` sees the same lanes of both views.
    #[target_feature(enable = "neon")]
    #[inline]
    fn drive_pair_u8_16(
        at_a: &[u8],
        at_b: &[u8],
        mut test: impl FnMut(uint8x16_t, uint8x16_t) -> uint8x16_t,
        short: impl FnOnce(&[u8], &[u8]) -> Option<usize>,
    ) -> Option<usize> {
        let n = at_a.len().min(at_b.len());
        let (at_a, at_b) = (&at_a[..n], &at_b[..n]);
        if n < 16 {
            return match (
                at_a.first_chunk::<8>(),
                at_a.last_chunk::<8>(),
                at_b.first_chunk::<8>(),
                at_b.last_chunk::<8>(),
            ) {
                (Some(alo), Some(ahi), Some(blo), Some(bhi)) => {
                    let m = nibble_bits(test(load_u8x8_pair(alo, ahi), load_u8x8_pair(blo, bhi)));
                    let lane = (m.trailing_zeros() >> 2) as usize;
                    (m != 0).then_some(if lane < 8 { lane } else { (n - 8) + (lane - 8) })
                }
                _ => short(at_a, at_b),
            };
        }
        let (qa, ra) = at_a.as_chunks::<64>();
        let (qb, rb) = at_b.as_chunks::<64>();
        let mut base = 0usize;
        for (a, b) in qa.iter().zip(qb) {
            let ([a0, a1, a2, a3], []) = a.as_chunks::<16>() else {
                unreachable!("64 bytes are four 16-byte chunks")
            };
            let ([b0, b1, b2, b3], []) = b.as_chunks::<16>() else {
                unreachable!("64 bytes are four 16-byte chunks")
            };
            let m0 = test(load_u8x16(a0), load_u8x16(b0));
            let m1 = test(load_u8x16(a1), load_u8x16(b1));
            let m2 = test(load_u8x16(a2), load_u8x16(b2));
            let m3 = test(load_u8x16(a3), load_u8x16(b3));
            let any = vorrq_u8(vorrq_u8(m0, m1), vorrq_u8(m2, m3));
            if nibble_bits(any) != 0 {
                let k0 = nibble_bits(m0);
                if k0 != 0 {
                    return Some(base + (k0.trailing_zeros() >> 2) as usize);
                }
                let k1 = nibble_bits(m1);
                if k1 != 0 {
                    return Some(base + 16 + (k1.trailing_zeros() >> 2) as usize);
                }
                let k2 = nibble_bits(m2);
                if k2 != 0 {
                    return Some(base + 32 + (k2.trailing_zeros() >> 2) as usize);
                }
                let k3 = nibble_bits(m3);
                return Some(base + 48 + (k3.trailing_zeros() >> 2) as usize);
            }
            base += 64;
        }
        for (a, b) in ra.as_chunks::<16>().0.iter().zip(rb.as_chunks::<16>().0) {
            let m = nibble_bits(test(load_u8x16(a), load_u8x16(b)));
            if m != 0 {
                return Some(base + (m.trailing_zeros() >> 2) as usize);
            }
            base += 16;
        }
        if base < n
            && let (Some(a), Some(b)) = (at_a.last_chunk::<16>(), at_b.last_chunk::<16>())
        {
            let m = nibble_bits(test(load_u8x16(a), load_u8x16(b)));
            if m != 0 {
                return Some((n - 16) + (m.trailing_zeros() >> 2) as usize);
            }
        }
        None
    }

    /// The chunk driver of a pair scan: `test` sees the same lanes of both views.
    #[target_feature(enable = "neon")]
    #[inline]
    fn drive_pair_u16_8(
        at_a: &[u16],
        at_b: &[u16],
        mut test: impl FnMut(uint16x8_t, uint16x8_t) -> uint16x8_t,
        short: impl FnOnce(&[u16], &[u16]) -> Option<usize>,
    ) -> Option<usize> {
        let n = at_a.len().min(at_b.len());
        let (at_a, at_b) = (&at_a[..n], &at_b[..n]);
        if n < 8 {
            return match (
                at_a.first_chunk::<4>(),
                at_a.last_chunk::<4>(),
                at_b.first_chunk::<4>(),
                at_b.last_chunk::<4>(),
            ) {
                (Some(alo), Some(ahi), Some(blo), Some(bhi)) => {
                    let m =
                        u16_lane_bits(test(load_u16x4_pair(alo, ahi), load_u16x4_pair(blo, bhi)));
                    let lane = (m.trailing_zeros() >> 3) as usize;
                    (m != 0).then_some(if lane < 4 { lane } else { (n - 4) + (lane - 4) })
                }
                _ => short(at_a, at_b),
            };
        }
        let (qa, ra) = at_a.as_chunks::<32>();
        let (qb, rb) = at_b.as_chunks::<32>();
        let mut base = 0usize;
        for (a, b) in qa.iter().zip(qb) {
            let ([a0, a1, a2, a3], []) = a.as_chunks::<8>() else {
                unreachable!("32 u16s are four 8-u16 chunks")
            };
            let ([b0, b1, b2, b3], []) = b.as_chunks::<8>() else {
                unreachable!("32 u16s are four 8-u16 chunks")
            };
            let m0 = test(load_u16x8(a0), load_u16x8(b0));
            let m1 = test(load_u16x8(a1), load_u16x8(b1));
            let m2 = test(load_u16x8(a2), load_u16x8(b2));
            let m3 = test(load_u16x8(a3), load_u16x8(b3));
            let any = vorrq_u16(vorrq_u16(m0, m1), vorrq_u16(m2, m3));
            if u16_lane_bits(any) != 0 {
                let k0 = u16_lane_bits(m0);
                if k0 != 0 {
                    return Some(base + (k0.trailing_zeros() >> 3) as usize);
                }
                let k1 = u16_lane_bits(m1);
                if k1 != 0 {
                    return Some(base + 8 + (k1.trailing_zeros() >> 3) as usize);
                }
                let k2 = u16_lane_bits(m2);
                if k2 != 0 {
                    return Some(base + 16 + (k2.trailing_zeros() >> 3) as usize);
                }
                let k3 = u16_lane_bits(m3);
                return Some(base + 24 + (k3.trailing_zeros() >> 3) as usize);
            }
            base += 32;
        }
        for (a, b) in ra.as_chunks::<8>().0.iter().zip(rb.as_chunks::<8>().0) {
            let m = u16_lane_bits(test(load_u16x8(a), load_u16x8(b)));
            if m != 0 {
                return Some(base + (m.trailing_zeros() >> 3) as usize);
            }
            base += 8;
        }
        if base < n
            && let (Some(a), Some(b)) = (at_a.last_chunk::<8>(), at_b.last_chunk::<8>())
        {
            let m = u16_lane_bits(test(load_u16x8(a), load_u16x8(b)));
            if m != 0 {
                return Some((n - 8) + (m.trailing_zeros() >> 3) as usize);
            }
        }
        None
    }

    /// The bytes of `v` that are in the set below 256 with the table `low`: all bits, or none.
    #[target_feature(enable = "neon")]
    #[inline]
    fn in_low(v: uint8x16_t, low: uint8x16x2_t) -> uint8x16_t {
        let table = vqtbl2q_u8(low, vshrq_n_u8::<3>(v));
        let bit = vqtbl1q_u8(load_u8x16(&BIT_MASK_LUT), vandq_u8(v, vdupq_n_u8(0x07)));
        vtstq_u8(table, bit)
    }

    /// The two halves of the table of `set`.
    #[target_feature(enable = "neon")]
    #[inline]
    fn low_table(set: &UnitSet) -> uint8x16x2_t {
        let (lo, hi) = set.halves();
        uint8x16x2_t(load_u8x16(lo), load_u8x16(hi))
    }

    /// The `u16` lanes of `v` that are in `set` with the table `low`: all bits, or none.
    #[target_feature(enable = "neon")]
    #[inline]
    fn in_wide(v: uint16x8_t, set: &UnitSet, low: uint8x16x2_t) -> uint16x8_t {
        // The lookup of the low byte, for the lanes below 256.
        let hit = vreinterpretq_u16_u8(in_low(vreinterpretq_u8_u16(v), low));
        let hit = vtstq_u16(hit, vdupq_n_u16(0x00FF));
        let is_above = vcgtq_u16(v, vdupq_n_u16(0x00FF));
        let above = vceqq_u16(
            vandq_u16(v, vdupq_n_u16(set.above_mask)),
            vdupq_n_u16(set.above),
        );
        vbslq_u16(is_above, above, hit)
    }

    #[target_feature(enable = "neon")]
    pub(super) fn in_set_u8(hay: &[u8], set: &UnitSet) -> Option<usize> {
        let low = low_table(set);
        drive_u8_16(hay, |v| in_low(v, low), |h| scalar_in_set_u8(h, set))
    }

    #[target_feature(enable = "neon")]
    pub(super) fn in_set_u16(hay: &[u16], set: &UnitSet) -> Option<usize> {
        let low = low_table(set);
        drive_u16_8(hay, |v| in_wide(v, set, low), |h| scalar_in_set_u16(h, set))
    }

    #[target_feature(enable = "neon")]
    pub(super) fn in_sets_u8(at_a: &[u8], at_b: &[u8], a: &UnitSet, b: &UnitSet) -> Option<usize> {
        let (la, lb) = (low_table(a), low_table(b));
        drive_pair_u8_16(
            at_a,
            at_b,
            |x, y| vandq_u8(in_low(x, la), in_low(y, lb)),
            |x, y| scalar_in_sets_u8(x, y, a, b),
        )
    }

    #[target_feature(enable = "neon")]
    pub(super) fn in_sets_u16(
        at_a: &[u16],
        at_b: &[u16],
        a: &UnitSet,
        b: &UnitSet,
    ) -> Option<usize> {
        let (la, lb) = (low_table(a), low_table(b));
        drive_pair_u16_8(
            at_a,
            at_b,
            |x, y| vandq_u16(in_wide(x, a, la), in_wide(y, b, lb)),
            |x, y| scalar_in_sets_u16(x, y, a, b),
        )
    }

    #[target_feature(enable = "neon")]
    pub(super) fn pair_u8(at_a: &[u8], at_b: &[u8], a: u8, b: u8) -> Option<usize> {
        let (va, vb) = (vdupq_n_u8(a), vdupq_n_u8(b));
        drive_pair_u8_16(
            at_a,
            at_b,
            |x, y| vandq_u8(vceqq_u8(x, va), vceqq_u8(y, vb)),
            |x, y| scalar_pair_u8(x, y, a, b),
        )
    }

    #[target_feature(enable = "neon")]
    pub(super) fn pair_u16(at_a: &[u16], at_b: &[u16], a: u16, b: u16) -> Option<usize> {
        let (va, vb) = (vdupq_n_u16(a), vdupq_n_u16(b));
        drive_pair_u16_8(
            at_a,
            at_b,
            |x, y| vandq_u16(vceqq_u16(x, va), vceqq_u16(y, vb)),
            |x, y| scalar_pair_u16(x, y, a, b),
        )
    }

    #[target_feature(enable = "neon")]
    pub(super) fn char_u8(hay: &[u8], ch: u8) -> Option<usize> {
        let needle = vdupq_n_u8(ch);
        drive_u8_16(hay, |v| vceqq_u8(v, needle), |h| scalar_char_u8(h, ch))
    }

    #[target_feature(enable = "neon")]
    pub(super) fn char_u16(hay: &[u16], ch: u16) -> Option<usize> {
        let needle = vdupq_n_u16(ch);
        drive_u16_8(hay, |v| vceqq_u16(v, needle), |h| scalar_char_u16(h, ch))
    }

    #[target_feature(enable = "neon")]
    pub(super) fn char_and_u8(hay: &[u8], ch: u8, mask: u8) -> Option<usize> {
        let needle = vdupq_n_u8(ch);
        let mask_v = vdupq_n_u8(mask);
        drive_u8_16(
            hay,
            |v| vceqq_u8(vandq_u8(v, mask_v), needle),
            |h| scalar_char_and_u8(h, ch, mask),
        )
    }

    #[target_feature(enable = "neon")]
    pub(super) fn char_and_u16(hay: &[u16], ch: u16, mask: u16) -> Option<usize> {
        let needle = vdupq_n_u16(ch);
        let mask_v = vdupq_n_u16(mask);
        drive_u16_8(
            hay,
            |v| vceqq_u16(vandq_u16(v, mask_v), needle),
            |h| scalar_char_and_u16(h, ch, mask),
        )
    }

    #[target_feature(enable = "neon")]
    pub(super) fn char_or_u8(hay: &[u8], c1: u8, c2: u8) -> Option<usize> {
        let v1 = vdupq_n_u8(c1);
        let v2 = vdupq_n_u8(c2);
        drive_u8_16(
            hay,
            |v| vorrq_u8(vceqq_u8(v, v1), vceqq_u8(v, v2)),
            |h| scalar_char_or_u8(h, c1, c2),
        )
    }

    #[target_feature(enable = "neon")]
    pub(super) fn char_or_u16(hay: &[u16], c1: u16, c2: u16) -> Option<usize> {
        let v1 = vdupq_n_u16(c1);
        let v2 = vdupq_n_u16(c2);
        drive_u16_8(
            hay,
            |v| vorrq_u16(vceqq_u16(v, v1), vceqq_u16(v, v2)),
            |h| scalar_char_or_u16(h, c1, c2),
        )
    }

    #[target_feature(enable = "neon")]
    pub(super) fn bit_table_u8(hay: &[u8], table: &[u8; 16]) -> Option<usize> {
        let tbl_v = load_u8x16(table);
        let bit_lut = load_u8x16(&BIT_MASK_LUT);
        let mask_0f = vdupq_n_u8(0x0F);
        drive_u8_16(
            hay,
            |v| {
                let byte_idx = vandq_u8(vshrq_n_u8::<3>(v), mask_0f);
                let bit_idx = vandq_u8(v, mask_0f);
                let lut = vqtbl1q_u8(tbl_v, byte_idx);
                let bit = vqtbl1q_u8(bit_lut, bit_idx);
                vtstq_u8(lut, bit)
            },
            |h| scalar_bit_table_u8(h, table),
        )
    }

    #[target_feature(enable = "neon")]
    pub(super) fn bit_table_u16(hay: &[u16], table: &[u8; 16]) -> Option<usize> {
        let tbl_v = load_u8x16(table);
        let bit_lut = load_u8x16(&BIT_MASK_LUT);
        let mask_0f = vdupq_n_u8(0x0F);
        drive_u16_16(
            hay,
            |v0, v1| {
                let p = vuzp1q_u8(vreinterpretq_u8_u16(v0), vreinterpretq_u8_u16(v1));
                let byte_idx = vandq_u8(vshrq_n_u8::<3>(p), mask_0f);
                let bit_idx = vandq_u8(p, mask_0f);
                let lut = vqtbl1q_u8(tbl_v, byte_idx);
                let bit = vqtbl1q_u8(bit_lut, bit_idx);
                vtstq_u8(lut, bit)
            },
            |h| scalar_bit_table_u16(h, table),
        )
    }

    #[target_feature(enable = "neon")]
    pub(super) fn gt_not_bit_u8(hay: &[u8], limit: u8, table: &[u8; 16]) -> Option<usize> {
        let tbl_v = load_u8x16(table);
        let bit_lut = load_u8x16(&BIT_MASK_LUT);
        let mask_0f = vdupq_n_u8(0x0F);
        let limit_v = vdupq_n_u8(limit);
        drive_u8_16(
            hay,
            |v| {
                let gt = vcgtq_u8(v, limit_v);
                let byte_idx = vandq_u8(vshrq_n_u8::<3>(v), mask_0f);
                let bit_idx = vandq_u8(v, mask_0f);
                let lut = vqtbl1q_u8(tbl_v, byte_idx);
                let bit = vqtbl1q_u8(bit_lut, bit_idx);
                let in_tbl = vtstq_u8(lut, bit);
                vornq_u8(gt, in_tbl)
            },
            |h| scalar_gt_not_bit_u8(h, limit, table),
        )
    }

    #[target_feature(enable = "neon")]
    pub(super) fn gt_not_bit_u16(hay: &[u16], limit: u16, table: &[u8; 16]) -> Option<usize> {
        let tbl_v = load_u8x16(table);
        let bit_lut = load_u8x16(&BIT_MASK_LUT);
        let mask_0f = vdupq_n_u8(0x0F);
        let limit_v = vdupq_n_u16(limit);
        drive_u16_16(
            hay,
            |v0, v1| {
                let gt0 = vcgtq_u16(v0, limit_v);
                let gt1 = vcgtq_u16(v1, limit_v);
                let gt = vuzp1q_u8(vreinterpretq_u8_u16(gt0), vreinterpretq_u8_u16(gt1));
                let p = vuzp1q_u8(vreinterpretq_u8_u16(v0), vreinterpretq_u8_u16(v1));
                let byte_idx = vandq_u8(vshrq_n_u8::<3>(p), mask_0f);
                let bit_idx = vandq_u8(p, mask_0f);
                let lut = vqtbl1q_u8(tbl_v, byte_idx);
                let bit = vqtbl1q_u8(bit_lut, bit_idx);
                let in_tbl = vtstq_u8(lut, bit);
                vornq_u8(gt, in_tbl)
            },
            |h| scalar_gt_not_bit_u16(h, limit, table),
        )
    }
}

// ---- wasm32 simd128 body (compiled only when simd128 is enabled; zero unsafe) --------------

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod wasm {
    use core::arch::wasm32::{
        i8x16_narrow_i16x8, u8x16_bitmask, u8x16_eq, u8x16_gt, u8x16_shr, u8x16_shuffle,
        u8x16_splat, u8x16_sub, u8x16_swizzle, u16x8_bitmask, u16x8_eq, u16x8_gt, u16x8_splat,
        v128, v128_and, v128_bitselect, v128_or,
    };

    use super::super::wasm::{load_u8x8_pair, load_u8x16, load_u16x4_pair, load_u16x8};
    use super::{
        BIT_MASK_LUT, UnitSet, scalar_bit_table_u8, scalar_bit_table_u16, scalar_char_and_u8,
        scalar_char_and_u16, scalar_char_or_u8, scalar_char_or_u16, scalar_char_u8,
        scalar_char_u16, scalar_gt_not_bit_u8, scalar_gt_not_bit_u16, scalar_in_set_u8,
        scalar_in_set_u16, scalar_in_sets_u8, scalar_in_sets_u16, scalar_pair_u8, scalar_pair_u16,
    };

    #[inline]
    fn drive_u8_16(
        hay: &[u8],
        mut test: impl FnMut(v128) -> u16,
        scalar: impl FnOnce(&[u8]) -> Option<usize>,
    ) -> Option<usize> {
        let n = hay.len();
        if n < 16 {
            return match (hay.first_chunk::<8>(), hay.last_chunk::<8>()) {
                (Some(lo), Some(hi)) => {
                    let m = test(load_u8x8_pair(lo, hi));
                    if m != 0 {
                        let lane = m.trailing_zeros() as usize;
                        Some(if lane < 8 { lane } else { (n - 8) + (lane - 8) })
                    } else {
                        None
                    }
                }
                _ => scalar(hay),
            };
        }
        let (chunks, rest) = hay.as_chunks::<16>();
        let mut base = 0usize;
        for c in chunks {
            let m = test(load_u8x16(c));
            if m != 0 {
                return Some(base + m.trailing_zeros() as usize);
            }
            base += 16;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<16>()
        {
            let m = test(load_u8x16(last));
            if m != 0 {
                return Some((n - 16) + m.trailing_zeros() as usize);
            }
        }
        None
    }

    #[inline]
    fn drive_u16_8(
        hay: &[u16],
        mut test: impl FnMut(v128) -> u8,
        scalar: impl FnOnce(&[u16]) -> Option<usize>,
    ) -> Option<usize> {
        let n = hay.len();
        if n < 8 {
            return match (hay.first_chunk::<4>(), hay.last_chunk::<4>()) {
                (Some(lo), Some(hi)) => {
                    let m = test(load_u16x4_pair(lo, hi));
                    if m != 0 {
                        let lane = m.trailing_zeros() as usize;
                        Some(if lane < 4 { lane } else { (n - 4) + (lane - 4) })
                    } else {
                        None
                    }
                }
                _ => scalar(hay),
            };
        }
        let (chunks, rest) = hay.as_chunks::<8>();
        let mut base = 0usize;
        for c in chunks {
            let m = test(load_u16x8(c));
            if m != 0 {
                return Some(base + m.trailing_zeros() as usize);
            }
            base += 8;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<8>()
        {
            let m = test(load_u16x8(last));
            if m != 0 {
                return Some((n - 8) + m.trailing_zeros() as usize);
            }
        }
        None
    }

    #[inline]
    fn drive_u16_16(
        hay: &[u16],
        mut test: impl FnMut(v128, v128) -> u16,
        scalar: impl FnOnce(&[u16]) -> Option<usize>,
    ) -> Option<usize> {
        let n = hay.len();
        if n < 16 {
            if let (Some(lo), Some(hi)) = (hay.first_chunk::<8>(), hay.last_chunk::<8>()) {
                let m = test(load_u16x8(lo), load_u16x8(hi));
                if m != 0 {
                    let lane = m.trailing_zeros() as usize;
                    return Some(if lane < 8 { lane } else { (n - 8) + (lane - 8) });
                }
                return None;
            }
            if let (Some(lo), Some(hi)) = (hay.first_chunk::<4>(), hay.last_chunk::<4>()) {
                let v = load_u16x4_pair(lo, hi);
                let m = test(v, v);
                if m != 0 {
                    let lane = m.trailing_zeros() as usize;
                    return Some(if lane < 4 { lane } else { (n - 4) + (lane - 4) });
                }
                return None;
            }
            return scalar(hay);
        }
        let (chunks, rest) = hay.as_chunks::<16>();
        let mut base = 0usize;
        for c in chunks {
            let (Some(lo), Some(hi)) = (c.first_chunk::<8>(), c.last_chunk::<8>()) else {
                continue;
            };
            let m = test(load_u16x8(lo), load_u16x8(hi));
            if m != 0 {
                return Some(base + m.trailing_zeros() as usize);
            }
            base += 16;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<16>()
            && let (Some(lo), Some(hi)) = (last.first_chunk::<8>(), last.last_chunk::<8>())
        {
            let m = test(load_u16x8(lo), load_u16x8(hi));
            if m != 0 {
                return Some((n - 16) + m.trailing_zeros() as usize);
            }
        }
        None
    }

    /// The chunk driver of a pair scan: `test` sees the same lanes of both views.
    #[inline]
    fn drive_pair_u8_16(
        at_a: &[u8],
        at_b: &[u8],
        mut test: impl FnMut(v128, v128) -> u16,
        short: impl FnOnce(&[u8], &[u8]) -> Option<usize>,
    ) -> Option<usize> {
        let n = at_a.len().min(at_b.len());
        let (at_a, at_b) = (&at_a[..n], &at_b[..n]);
        if n < 16 {
            return match (
                at_a.first_chunk::<8>(),
                at_a.last_chunk::<8>(),
                at_b.first_chunk::<8>(),
                at_b.last_chunk::<8>(),
            ) {
                (Some(alo), Some(ahi), Some(blo), Some(bhi)) => {
                    let m = test(load_u8x8_pair(alo, ahi), load_u8x8_pair(blo, bhi));
                    let lane = m.trailing_zeros() as usize;
                    (m != 0).then_some(if lane < 8 { lane } else { (n - 8) + (lane - 8) })
                }
                _ => short(at_a, at_b),
            };
        }
        let mut base = 0usize;
        for (a, b) in at_a
            .as_chunks::<16>()
            .0
            .iter()
            .zip(at_b.as_chunks::<16>().0)
        {
            let m = test(load_u8x16(a), load_u8x16(b));
            if m != 0 {
                return Some(base + m.trailing_zeros() as usize);
            }
            base += 16;
        }
        if base < n
            && let (Some(a), Some(b)) = (at_a.last_chunk::<16>(), at_b.last_chunk::<16>())
        {
            let m = test(load_u8x16(a), load_u8x16(b));
            if m != 0 {
                return Some((n - 16) + m.trailing_zeros() as usize);
            }
        }
        None
    }

    /// The chunk driver of a pair scan: `test` sees the same lanes of both views.
    #[inline]
    fn drive_pair_u16_8(
        at_a: &[u16],
        at_b: &[u16],
        mut test: impl FnMut(v128, v128) -> u8,
        short: impl FnOnce(&[u16], &[u16]) -> Option<usize>,
    ) -> Option<usize> {
        let n = at_a.len().min(at_b.len());
        let (at_a, at_b) = (&at_a[..n], &at_b[..n]);
        if n < 8 {
            return match (
                at_a.first_chunk::<4>(),
                at_a.last_chunk::<4>(),
                at_b.first_chunk::<4>(),
                at_b.last_chunk::<4>(),
            ) {
                (Some(alo), Some(ahi), Some(blo), Some(bhi)) => {
                    let m = test(load_u16x4_pair(alo, ahi), load_u16x4_pair(blo, bhi));
                    let lane = m.trailing_zeros() as usize;
                    (m != 0).then_some(if lane < 4 { lane } else { (n - 4) + (lane - 4) })
                }
                _ => short(at_a, at_b),
            };
        }
        let mut base = 0usize;
        for (a, b) in at_a.as_chunks::<8>().0.iter().zip(at_b.as_chunks::<8>().0) {
            let m = test(load_u16x8(a), load_u16x8(b));
            if m != 0 {
                return Some(base + m.trailing_zeros() as usize);
            }
            base += 8;
        }
        if base < n
            && let (Some(a), Some(b)) = (at_a.last_chunk::<8>(), at_b.last_chunk::<8>())
        {
            let m = test(load_u16x8(a), load_u16x8(b));
            if m != 0 {
                return Some((n - 8) + m.trailing_zeros() as usize);
            }
        }
        None
    }

    /// The bytes of `v` that are in the set below 256 with the halves `lo` and `hi`: all bits, or
    /// none.
    #[inline]
    fn in_low(v: v128, lo: v128, hi: v128) -> v128 {
        // A swizzle index from 16 on gives 0: the two lookups do not overlap.
        let i = u8x16_shr(v, 3);
        let table = v128_or(
            u8x16_swizzle(lo, i),
            u8x16_swizzle(hi, u8x16_sub(i, u8x16_splat(16))),
        );
        let bit = u8x16_swizzle(load_u8x16(&BIT_MASK_LUT), v128_and(v, u8x16_splat(0x07)));
        u8x16_eq(v128_and(table, bit), bit)
    }

    /// The `u16` lanes of `v` that are in `set`: all bits, or none.
    #[inline]
    fn in_wide(v: v128, set: &UnitSet) -> v128 {
        let (lo, hi) = set.halves();
        let low_byte = u16x8_splat(0x00FF);
        // The lookup of the low byte, for the lanes below 256.
        let low = v128_and(in_low(v, load_u8x16(lo), load_u8x16(hi)), low_byte);
        let above = u16x8_eq(
            v128_and(v, u16x8_splat(set.above_mask)),
            u16x8_splat(set.above),
        );
        v128_bitselect(above, u16x8_eq(low, low_byte), u16x8_gt(v, low_byte))
    }

    pub(super) fn in_set_u8(hay: &[u8], set: &UnitSet) -> Option<usize> {
        let (lo, hi) = set.halves();
        let (lo, hi) = (load_u8x16(lo), load_u8x16(hi));
        drive_u8_16(
            hay,
            |v| u8x16_bitmask(in_low(v, lo, hi)),
            |h| scalar_in_set_u8(h, set),
        )
    }

    pub(super) fn in_set_u16(hay: &[u16], set: &UnitSet) -> Option<usize> {
        drive_u16_8(
            hay,
            |v| u16x8_bitmask(in_wide(v, set)),
            |h| scalar_in_set_u16(h, set),
        )
    }

    pub(super) fn in_sets_u8(at_a: &[u8], at_b: &[u8], a: &UnitSet, b: &UnitSet) -> Option<usize> {
        let ((alo, ahi), (blo, bhi)) = (a.halves(), b.halves());
        let (alo, ahi) = (load_u8x16(alo), load_u8x16(ahi));
        let (blo, bhi) = (load_u8x16(blo), load_u8x16(bhi));
        drive_pair_u8_16(
            at_a,
            at_b,
            |x, y| u8x16_bitmask(v128_and(in_low(x, alo, ahi), in_low(y, blo, bhi))),
            |x, y| scalar_in_sets_u8(x, y, a, b),
        )
    }

    pub(super) fn in_sets_u16(
        at_a: &[u16],
        at_b: &[u16],
        a: &UnitSet,
        b: &UnitSet,
    ) -> Option<usize> {
        drive_pair_u16_8(
            at_a,
            at_b,
            |x, y| u16x8_bitmask(v128_and(in_wide(x, a), in_wide(y, b))),
            |x, y| scalar_in_sets_u16(x, y, a, b),
        )
    }

    pub(super) fn pair_u8(at_a: &[u8], at_b: &[u8], a: u8, b: u8) -> Option<usize> {
        let (va, vb) = (u8x16_splat(a), u8x16_splat(b));
        drive_pair_u8_16(
            at_a,
            at_b,
            |x, y| u8x16_bitmask(v128_and(u8x16_eq(x, va), u8x16_eq(y, vb))),
            |x, y| scalar_pair_u8(x, y, a, b),
        )
    }

    pub(super) fn pair_u16(at_a: &[u16], at_b: &[u16], a: u16, b: u16) -> Option<usize> {
        let (va, vb) = (u16x8_splat(a), u16x8_splat(b));
        drive_pair_u16_8(
            at_a,
            at_b,
            |x, y| u16x8_bitmask(v128_and(u16x8_eq(x, va), u16x8_eq(y, vb))),
            |x, y| scalar_pair_u16(x, y, a, b),
        )
    }

    pub(super) fn char_u8(hay: &[u8], ch: u8) -> Option<usize> {
        let needle = u8x16_splat(ch);
        drive_u8_16(
            hay,
            |v| u8x16_bitmask(u8x16_eq(v, needle)),
            |h| scalar_char_u8(h, ch),
        )
    }

    pub(super) fn char_u16(hay: &[u16], ch: u16) -> Option<usize> {
        let needle = u16x8_splat(ch);
        drive_u16_8(
            hay,
            |v| u16x8_bitmask(u16x8_eq(v, needle)),
            |h| scalar_char_u16(h, ch),
        )
    }

    pub(super) fn char_and_u8(hay: &[u8], ch: u8, mask: u8) -> Option<usize> {
        let needle = u8x16_splat(ch);
        let mask_v = u8x16_splat(mask);
        drive_u8_16(
            hay,
            |v| u8x16_bitmask(u8x16_eq(v128_and(v, mask_v), needle)),
            |h| scalar_char_and_u8(h, ch, mask),
        )
    }

    pub(super) fn char_and_u16(hay: &[u16], ch: u16, mask: u16) -> Option<usize> {
        let needle = u16x8_splat(ch);
        let mask_v = u16x8_splat(mask);
        drive_u16_8(
            hay,
            |v| u16x8_bitmask(u16x8_eq(v128_and(v, mask_v), needle)),
            |h| scalar_char_and_u16(h, ch, mask),
        )
    }

    pub(super) fn char_or_u8(hay: &[u8], c1: u8, c2: u8) -> Option<usize> {
        let v1 = u8x16_splat(c1);
        let v2 = u8x16_splat(c2);
        drive_u8_16(
            hay,
            |v| u8x16_bitmask(v128_or(u8x16_eq(v, v1), u8x16_eq(v, v2))),
            |h| scalar_char_or_u8(h, c1, c2),
        )
    }

    pub(super) fn char_or_u16(hay: &[u16], c1: u16, c2: u16) -> Option<usize> {
        let v1 = u16x8_splat(c1);
        let v2 = u16x8_splat(c2);
        drive_u16_8(
            hay,
            |v| u16x8_bitmask(v128_or(u16x8_eq(v, v1), u16x8_eq(v, v2))),
            |h| scalar_char_or_u16(h, c1, c2),
        )
    }

    pub(super) fn bit_table_u8(hay: &[u8], table: &[u8; 16]) -> Option<usize> {
        let tbl_v = load_u8x16(table);
        let bit_lut = load_u8x16(&BIT_MASK_LUT);
        let mask_0f = u8x16_splat(0x0F);
        drive_u8_16(
            hay,
            |v| {
                let byte_idx = v128_and(u8x16_shr(v, 3), mask_0f);
                let bit_idx = v128_and(v, mask_0f);
                let lut = u8x16_swizzle(tbl_v, byte_idx);
                let bit = u8x16_swizzle(bit_lut, bit_idx);
                u8x16_bitmask(u8x16_eq(v128_and(lut, bit), bit))
            },
            |h| scalar_bit_table_u8(h, table),
        )
    }

    pub(super) fn bit_table_u16(hay: &[u16], table: &[u8; 16]) -> Option<usize> {
        let tbl_v = load_u8x16(table);
        let bit_lut = load_u8x16(&BIT_MASK_LUT);
        let mask_0f = u8x16_splat(0x0F);
        drive_u16_16(
            hay,
            |v0, v1| {
                let p = u8x16_shuffle::<0, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24, 26, 28, 30>(
                    v0, v1,
                );
                let byte_idx = v128_and(u8x16_shr(p, 3), mask_0f);
                let bit_idx = v128_and(p, mask_0f);
                let lut = u8x16_swizzle(tbl_v, byte_idx);
                let bit = u8x16_swizzle(bit_lut, bit_idx);
                u8x16_bitmask(u8x16_eq(v128_and(lut, bit), bit))
            },
            |h| scalar_bit_table_u16(h, table),
        )
    }

    pub(super) fn gt_not_bit_u8(hay: &[u8], limit: u8, table: &[u8; 16]) -> Option<usize> {
        let tbl_v = load_u8x16(table);
        let bit_lut = load_u8x16(&BIT_MASK_LUT);
        let mask_0f = u8x16_splat(0x0F);
        let zero = u8x16_splat(0);
        let limit_v = u8x16_splat(limit);
        drive_u8_16(
            hay,
            |v| {
                let gt = u8x16_gt(v, limit_v);
                let byte_idx = v128_and(u8x16_shr(v, 3), mask_0f);
                let bit_idx = v128_and(v, mask_0f);
                let lut = u8x16_swizzle(tbl_v, byte_idx);
                let bit = u8x16_swizzle(bit_lut, bit_idx);
                let not_in = u8x16_eq(v128_and(lut, bit), zero);
                u8x16_bitmask(v128_or(gt, not_in))
            },
            |h| scalar_gt_not_bit_u8(h, limit, table),
        )
    }

    pub(super) fn gt_not_bit_u16(hay: &[u16], limit: u16, table: &[u8; 16]) -> Option<usize> {
        let tbl_v = load_u8x16(table);
        let bit_lut = load_u8x16(&BIT_MASK_LUT);
        let mask_0f = u8x16_splat(0x0F);
        let zero = u8x16_splat(0);
        let limit_v = u16x8_splat(limit);
        drive_u16_16(
            hay,
            |v0, v1| {
                let gt0 = u16x8_gt(v0, limit_v);
                let gt1 = u16x8_gt(v1, limit_v);
                let gt = i8x16_narrow_i16x8(gt0, gt1);
                let p = u8x16_shuffle::<0, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24, 26, 28, 30>(
                    v0, v1,
                );
                let byte_idx = v128_and(u8x16_shr(p, 3), mask_0f);
                let bit_idx = v128_and(p, mask_0f);
                let lut = u8x16_swizzle(tbl_v, byte_idx);
                let bit = u8x16_swizzle(bit_lut, bit_idx);
                let not_in = u8x16_eq(v128_and(lut, bit), zero);
                u8x16_bitmask(v128_or(gt, not_in))
            },
            |h| scalar_gt_not_bit_u16(h, limit, table),
        )
    }
}
