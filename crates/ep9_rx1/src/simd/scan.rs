//! The 5 leaf `SkipUntil*` scanners (`find_char`, `find_char_and`, `find_char_or_char`,
//! `find_bit_in_table`, `find_gt_or_not_bit_in_table`) for Latin-1 (`u8`) and UTF-16 (`u16`).
//!
//! ```text
//!  scanner                       condition on unit `c`
//!  find_char                     c == ch
//!  find_char_and                 (c & mask) == ch
//!  find_char_or_char             c == ch1 || c == ch2
//!  find_bit_in_table             table[(c & 0x7F) >> 3] & (1 << (c & 7)) != 0
//!  find_gt_or_not_bit_in_table   c > limit || !bit_in_table(c, table)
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

// ---- top-level entry points (called by interpreter/mod.rs) ---------------------------------

/// First index `i` in `hay` where `u32::from(hay[i]) == ch`.
#[inline]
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
#[inline]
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
#[inline]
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
#[inline]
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
#[inline]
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
#[inline]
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
#[inline]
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
#[inline]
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
#[inline]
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
#[inline]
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

// ---- Picked dispatchers (the ONLY `unsafe` call sites in ep9_rx1) --------------------------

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

// ---- portable SWAR body (zero unsafe, endian-independent) ----------------------------------

mod swar {
    use super::super::{u8x16_words, u16x4_word};
    use super::{
        scalar_char_and_u8, scalar_char_and_u16, scalar_char_or_u8, scalar_char_or_u16,
        scalar_char_u8, scalar_char_u16,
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
        __m128i, __m256i, _mm_and_si128, _mm_cmpeq_epi8, _mm_cmpeq_epi16, _mm_cmpgt_epi8,
        _mm_cmpgt_epi16, _mm_movemask_epi8, _mm_or_si128, _mm_packs_epi16, _mm_set1_epi8,
        _mm_set1_epi16, _mm_setzero_si128, _mm_shuffle_epi8, _mm_srli_epi16, _mm_xor_si128,
        _mm256_and_si256, _mm256_cmpeq_epi8, _mm256_cmpeq_epi16, _mm256_cmpgt_epi8,
        _mm256_cmpgt_epi16, _mm256_movemask_epi8, _mm256_or_si256, _mm256_packs_epi16,
        _mm256_permute4x64_epi64, _mm256_set1_epi8, _mm256_set1_epi16, _mm256_setzero_si256,
        _mm256_shuffle_epi8, _mm256_srli_epi16, _mm256_xor_si256,
    };

    use super::super::x86::{
        load_u8x8_pair, load_u8x16, load_u8x16_pair, load_u8x32, load_u16x4_pair, load_u16x8,
        load_u16x8_pair, load_u16x16, table_256,
    };
    use super::{
        BIT_MASK_LUT, scalar_bit_table_u8, scalar_bit_table_u16, scalar_char_and_u8,
        scalar_char_and_u16, scalar_char_or_u8, scalar_char_or_u16, scalar_char_u8,
        scalar_char_u16, scalar_gt_not_bit_u8, scalar_gt_not_bit_u16,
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
        mut test: impl FnMut(__m256i) -> u32,
        short: impl FnOnce(&[u8]) -> Option<usize>,
    ) -> Option<usize> {
        let n = hay.len();
        if n < 32 {
            if let (Some(lo), Some(hi)) = (hay.first_chunk::<16>(), hay.last_chunk::<16>()) {
                let m = test(load_u8x16_pair(lo, hi));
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
        let (chunks, rest) = hay.as_chunks::<32>();
        let mut base = 0usize;
        for c in chunks {
            let m = test(load_u8x32(c));
            if m != 0 {
                return Some(base + m.trailing_zeros() as usize);
            }
            base += 32;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<32>()
        {
            let m = test(load_u8x32(last));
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
        mut test: impl FnMut(__m256i) -> u32,
        short: impl FnOnce(&[u16]) -> Option<usize>,
    ) -> Option<usize> {
        let n = hay.len();
        if n < 16 {
            if let (Some(lo), Some(hi)) = (hay.first_chunk::<8>(), hay.last_chunk::<8>()) {
                let m = test(load_u16x8_pair(lo, hi));
                if m != 0 {
                    let lane = (m.trailing_zeros() >> 1) as usize;
                    return Some(if lane < 8 { lane } else { (n - 8) + (lane - 8) });
                }
                return None;
            }
            return short(hay);
        }
        let (chunks, rest) = hay.as_chunks::<16>();
        let mut base = 0usize;
        for c in chunks {
            let m = test(load_u16x16(c));
            if m != 0 {
                return Some(base + (m.trailing_zeros() >> 1) as usize);
            }
            base += 16;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<16>()
        {
            let m = test(load_u16x16(last));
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

    // -- SSE2 bodies --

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
            |v| _mm256_movemask_epi8(_mm256_cmpeq_epi8(v, needle)) as u32,
            |h| char_u8_sse2(h, ch),
        )
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn char_u16_avx2(hay: &[u16], ch: u16) -> Option<usize> {
        let needle = _mm256_set1_epi16(ch as i16);
        drive_u16_16_avx2(
            hay,
            |v| _mm256_movemask_epi8(_mm256_cmpeq_epi16(v, needle)) as u32,
            |h| char_u16_sse2(h, ch),
        )
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn char_and_u8_avx2(hay: &[u8], ch: u8, mask: u8) -> Option<usize> {
        let needle = _mm256_set1_epi8(ch as i8);
        let mask_v = _mm256_set1_epi8(mask as i8);
        drive_u8_32_avx2(
            hay,
            |v| _mm256_movemask_epi8(_mm256_cmpeq_epi8(_mm256_and_si256(v, mask_v), needle)) as u32,
            |h| char_and_u8_sse2(h, ch, mask),
        )
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn char_and_u16_avx2(hay: &[u16], ch: u16, mask: u16) -> Option<usize> {
        let needle = _mm256_set1_epi16(ch as i16);
        let mask_v = _mm256_set1_epi16(mask as i16);
        drive_u16_16_avx2(
            hay,
            |v| {
                _mm256_movemask_epi8(_mm256_cmpeq_epi16(_mm256_and_si256(v, mask_v), needle)) as u32
            },
            |h| char_and_u16_sse2(h, ch, mask),
        )
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn char_or_u8_avx2(hay: &[u8], c1: u8, c2: u8) -> Option<usize> {
        let v1 = _mm256_set1_epi8(c1 as i8);
        let v2 = _mm256_set1_epi8(c2 as i8);
        drive_u8_32_avx2(
            hay,
            |v| {
                _mm256_movemask_epi8(_mm256_or_si256(
                    _mm256_cmpeq_epi8(v, v1),
                    _mm256_cmpeq_epi8(v, v2),
                )) as u32
            },
            |h| char_or_u8_sse2(h, c1, c2),
        )
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn char_or_u16_avx2(hay: &[u16], c1: u16, c2: u16) -> Option<usize> {
        let v1 = _mm256_set1_epi16(c1 as i16);
        let v2 = _mm256_set1_epi16(c2 as i16);
        drive_u16_16_avx2(
            hay,
            |v| {
                _mm256_movemask_epi8(_mm256_or_si256(
                    _mm256_cmpeq_epi16(v, v1),
                    _mm256_cmpeq_epi16(v, v2),
                )) as u32
            },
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
                let hit = _mm256_cmpeq_epi8(_mm256_and_si256(lut, bit), bit);
                _mm256_movemask_epi8(hit) as u32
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
                _mm256_movemask_epi8(_mm256_or_si256(gt, not_in)) as u32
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
        uint8x16_t, uint16x8_t, vandq_u8, vandq_u16, vceqq_u8, vceqq_u16, vcgtq_u8, vcgtq_u16,
        vdupq_n_u8, vdupq_n_u16, vornq_u8, vorrq_u8, vorrq_u16, vqtbl1q_u8, vreinterpretq_u8_u16,
        vshrq_n_u8, vtstq_u8, vuzp1q_u8,
    };

    use super::super::neon::{
        load_u8x8_pair, load_u8x16, load_u16x4_pair, load_u16x8, nibble_bits, u16_lane_bits,
    };
    use super::{
        BIT_MASK_LUT, scalar_bit_table_u8, scalar_bit_table_u16, scalar_char_and_u8,
        scalar_char_and_u16, scalar_char_or_u8, scalar_char_or_u16, scalar_char_u8,
        scalar_char_u16, scalar_gt_not_bit_u8, scalar_gt_not_bit_u16,
    };

    #[target_feature(enable = "neon")]
    #[inline]
    fn drive_u8_16(
        hay: &[u8],
        mut test: impl FnMut(uint8x16_t) -> u64,
        scalar: impl FnOnce(&[u8]) -> Option<usize>,
    ) -> Option<usize> {
        let n = hay.len();
        if n < 16 {
            return match (hay.first_chunk::<8>(), hay.last_chunk::<8>()) {
                (Some(lo), Some(hi)) => {
                    let m = test(load_u8x8_pair(lo, hi));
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
        let (chunks, rest) = hay.as_chunks::<16>();
        let mut base = 0usize;
        for c in chunks {
            let m = test(load_u8x16(c));
            if m != 0 {
                return Some(base + (m.trailing_zeros() >> 2) as usize);
            }
            base += 16;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<16>()
        {
            let m = test(load_u8x16(last));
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
        mut test: impl FnMut(uint16x8_t) -> u64,
        scalar: impl FnOnce(&[u16]) -> Option<usize>,
    ) -> Option<usize> {
        let n = hay.len();
        if n < 8 {
            return match (hay.first_chunk::<4>(), hay.last_chunk::<4>()) {
                (Some(lo), Some(hi)) => {
                    let m = test(load_u16x4_pair(lo, hi));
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
        let (chunks, rest) = hay.as_chunks::<8>();
        let mut base = 0usize;
        for c in chunks {
            let m = test(load_u16x8(c));
            if m != 0 {
                return Some(base + (m.trailing_zeros() >> 3) as usize);
            }
            base += 8;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<8>()
        {
            let m = test(load_u16x8(last));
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
        mut test: impl FnMut(uint16x8_t, uint16x8_t) -> u64,
        scalar: impl FnOnce(&[u16]) -> Option<usize>,
    ) -> Option<usize> {
        let n = hay.len();
        if n < 16 {
            if let (Some(lo), Some(hi)) = (hay.first_chunk::<8>(), hay.last_chunk::<8>()) {
                let m = test(load_u16x8(lo), load_u16x8(hi));
                if m != 0 {
                    let lane = (m.trailing_zeros() >> 2) as usize;
                    return Some(if lane < 8 { lane } else { (n - 8) + (lane - 8) });
                }
                return None;
            }
            if let (Some(lo), Some(hi)) = (hay.first_chunk::<4>(), hay.last_chunk::<4>()) {
                let v = load_u16x4_pair(lo, hi);
                let m = test(v, v);
                if m != 0 {
                    let lane = (m.trailing_zeros() >> 2) as usize;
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
                return Some(base + (m.trailing_zeros() >> 2) as usize);
            }
            base += 16;
        }
        if !rest.is_empty()
            && let Some(last) = hay.last_chunk::<16>()
            && let (Some(lo), Some(hi)) = (last.first_chunk::<8>(), last.last_chunk::<8>())
        {
            let m = test(load_u16x8(lo), load_u16x8(hi));
            if m != 0 {
                return Some((n - 16) + (m.trailing_zeros() >> 2) as usize);
            }
        }
        None
    }

    #[target_feature(enable = "neon")]
    pub(super) fn char_u8(hay: &[u8], ch: u8) -> Option<usize> {
        let needle = vdupq_n_u8(ch);
        drive_u8_16(
            hay,
            |v| nibble_bits(vceqq_u8(v, needle)),
            |h| scalar_char_u8(h, ch),
        )
    }

    #[target_feature(enable = "neon")]
    pub(super) fn char_u16(hay: &[u16], ch: u16) -> Option<usize> {
        let needle = vdupq_n_u16(ch);
        drive_u16_8(
            hay,
            |v| u16_lane_bits(vceqq_u16(v, needle)),
            |h| scalar_char_u16(h, ch),
        )
    }

    #[target_feature(enable = "neon")]
    pub(super) fn char_and_u8(hay: &[u8], ch: u8, mask: u8) -> Option<usize> {
        let needle = vdupq_n_u8(ch);
        let mask_v = vdupq_n_u8(mask);
        drive_u8_16(
            hay,
            |v| nibble_bits(vceqq_u8(vandq_u8(v, mask_v), needle)),
            |h| scalar_char_and_u8(h, ch, mask),
        )
    }

    #[target_feature(enable = "neon")]
    pub(super) fn char_and_u16(hay: &[u16], ch: u16, mask: u16) -> Option<usize> {
        let needle = vdupq_n_u16(ch);
        let mask_v = vdupq_n_u16(mask);
        drive_u16_8(
            hay,
            |v| u16_lane_bits(vceqq_u16(vandq_u16(v, mask_v), needle)),
            |h| scalar_char_and_u16(h, ch, mask),
        )
    }

    #[target_feature(enable = "neon")]
    pub(super) fn char_or_u8(hay: &[u8], c1: u8, c2: u8) -> Option<usize> {
        let v1 = vdupq_n_u8(c1);
        let v2 = vdupq_n_u8(c2);
        drive_u8_16(
            hay,
            |v| nibble_bits(vorrq_u8(vceqq_u8(v, v1), vceqq_u8(v, v2))),
            |h| scalar_char_or_u8(h, c1, c2),
        )
    }

    #[target_feature(enable = "neon")]
    pub(super) fn char_or_u16(hay: &[u16], c1: u16, c2: u16) -> Option<usize> {
        let v1 = vdupq_n_u16(c1);
        let v2 = vdupq_n_u16(c2);
        drive_u16_8(
            hay,
            |v| u16_lane_bits(vorrq_u16(vceqq_u16(v, v1), vceqq_u16(v, v2))),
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
                nibble_bits(vtstq_u8(lut, bit))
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
                nibble_bits(vtstq_u8(lut, bit))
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
                nibble_bits(vornq_u8(gt, in_tbl))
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
                nibble_bits(vornq_u8(gt, in_tbl))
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
        u8x16_splat, u8x16_swizzle, u16x8_bitmask, u16x8_eq, u16x8_gt, u16x8_splat, v128, v128_and,
        v128_or,
    };

    use super::super::wasm::{load_u8x8_pair, load_u8x16, load_u16x4_pair, load_u16x8};
    use super::{
        BIT_MASK_LUT, scalar_bit_table_u8, scalar_bit_table_u16, scalar_char_and_u8,
        scalar_char_and_u16, scalar_char_or_u8, scalar_char_or_u16, scalar_char_u8,
        scalar_char_u16, scalar_gt_not_bit_u8, scalar_gt_not_bit_u16,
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
