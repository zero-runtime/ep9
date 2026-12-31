//! Safe AVX-512, AVX2, SSSE3, SSE2 and NEON SIMD codecs for `ep9_rt` (`is_ascii`, `is_utf8`,
//! UTF-8 <-> UTF-16, Base64, Hex).
//!
//! All `unsafe` intrinsics and pointer operations stay encapsulated in this module behind safe
//! Rust functions, using once-per-process runtime CPU feature detection (`is_x86_feature_detected!`
//! / `is_aarch64_feature_detected!`) with portable scalar fallbacks.
//!
//! Algorithms:
//! - UTF-8 validation: Keiser & Lemire lookup-based validator with fast ASCII skip (AVX-512BW
//!   64B, AVX2 32B, SSSE3 16B, NEON 16B).
//! - Base64 encode/decode: Muła & Lemire vectorized lookup/shuffle kernels (AVX-512 VBMI
//!   48->64 / 64->48, AVX2 24->32 / 32->24, SSSE3 12->16 / 16->12, NEON `vld3q`/`vqtbl4q`/`vst4q`
//!   48->64 / 64->48).
//! - UTF-8 <-> UTF-16: vectorized ASCII, 2-byte and 3-byte (CJK/BMP) transcoders with exact
//!   WHATWG maximal-subpart replacement and streaming cut-tail support.
//! - Hex encode/decode: vectorized nibble lookup and pack/unpack.

use core::sync::atomic::{AtomicU8, Ordering};

// ---- runtime CPU feature detection -------------------------------------------------------------

const READY: u8 = 1 << 7;
#[cfg(target_arch = "x86_64")]
const HAS_AVX2: u8 = 1 << 0;
#[cfg(target_arch = "x86_64")]
const HAS_SSSE3: u8 = 1 << 1;
#[cfg(target_arch = "x86_64")]
const HAS_AVX512BW: u8 = 1 << 3;
#[cfg(target_arch = "x86_64")]
const HAS_AVX512VBMI: u8 = 1 << 4;
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
const HAS_NEON: u8 = 1 << 2;

static FEATURES: AtomicU8 = AtomicU8::new(0);

#[inline(always)]
fn features() -> u8 {
    let f = FEATURES.load(Ordering::Relaxed);
    if f & READY != 0 {
        f & !READY
    } else {
        detect_features()
    }
}

#[cold]
#[inline(never)]
fn detect_features() -> u8 {
    let f = cpu_features();
    FEATURES.store(f | READY, Ordering::Relaxed);
    f
}

#[cfg(target_arch = "x86_64")]
fn cpu_features() -> u8 {
    let mut f = 0;
    if std::is_x86_feature_detected!("avx2") {
        f |= HAS_AVX2 | HAS_SSSE3;
        if std::is_x86_feature_detected!("avx512f")
            && std::is_x86_feature_detected!("avx512bw")
            && std::is_x86_feature_detected!("avx512vl")
        {
            f |= HAS_AVX512BW;
            if std::is_x86_feature_detected!("avx512vbmi") {
                f |= HAS_AVX512VBMI;
            }
        }
    } else if std::is_x86_feature_detected!("ssse3") {
        f |= HAS_SSSE3;
    }
    f
}

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
fn cpu_features() -> u8 {
    if std::arch::is_aarch64_feature_detected!("neon") {
        HAS_NEON
    } else {
        0
    }
}

#[cfg(not(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
)))]
fn cpu_features() -> u8 {
    0
}

// ---- public types ------------------------------------------------------------------------------

/// Result of decoding UTF-8 bytes to UTF-16 code units with optional `fatal` and `stream` modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Utf8DecodeStatus {
    /// Decoded `written` UTF-16 code units; when `stream` is true, `pending[..pending_len]` holds
    /// any incomplete valid UTF-8 sequence at the end of the input (0..=3 bytes).
    Ok {
        /// Number of UTF-16 code units written.
        written: usize,
        /// Trailing incomplete UTF-8 sequence bytes (when `stream` is true).
        pending: [u8; 3],
        /// Number of valid bytes in `pending` (`0..=3`).
        pending_len: u8,
    },
    /// Invalid UTF-8 encountered while `fatal` is true.
    Fatal,
}

/// Error kind for WHATWG / Node `atob` forgiving-base64 decoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Base64Error {
    /// A character outside `A-Z a-z 0-9 + / =` (and ASCII whitespace), a character after `=`,
    /// three or more `=`, or invalid padding alignment.
    Char,
    /// `data_chars % 4 == 1` (single leftover base64 character).
    Remainder,
}

// ---- shared lookup tables ----------------------------------------------------------------------

const BASE64_STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const BASE64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";

const B64_NONE: u8 = 0xFF;
const B64_WS: u8 = 0xFE;
const B64_PAD: u8 = 0xFD;

/// Forgiving-base64 (`atob`) table: 0..63 = sextet, `B64_WS` = ASCII whitespace, `B64_PAD` = `'='`,
/// `B64_NONE` = invalid.
static B64_FORGIVING_TABLE: [u8; 256] = {
    let mut t = [B64_NONE; 256];
    let mut i = 0;
    while i < 64 {
        t[BASE64_STD[i] as usize] = i as u8;
        i += 1;
    }
    t[0x09] = B64_WS;
    t[0x0A] = B64_WS;
    t[0x0C] = B64_WS;
    t[0x0D] = B64_WS;
    t[0x20] = B64_WS;
    t[b'=' as usize] = B64_PAD;
    t
};

/// Node `Buffer.from(..., 'base64'|'base64url')` table: accepts both standard and URL alphabets.
static B64_NODE_TABLE: [u8; 256] = {
    let mut t = [B64_NONE; 256];
    let mut i = 0;
    while i < 64 {
        t[BASE64_STD[i] as usize] = i as u8;
        t[BASE64_URL[i] as usize] = i as u8;
        i += 1;
    }
    t
};

/// Hex nibble table: 0..15 for `0-9`, `a-f`, `A-F`, else `0xFF`.
static HEX_TABLE: [u8; 256] = {
    let mut t = [0xFF; 256];
    let mut i = 0;
    while i < 10 {
        t[b'0' as usize + i] = i as u8;
        i += 1;
    }
    let mut j = 0;
    while j < 6 {
        t[b'a' as usize + j] = (10 + j) as u8;
        t[b'A' as usize + j] = (10 + j) as u8;
        j += 1;
    }
    t
};

// Keiser-Lemire UTF-8 lookup error bits (shared by AVX2, SSSE3, and NEON).
/// For 4 Latin-1 chars in their 2-byte form, by the mask of those above 0x7F: the places of the bytes that stay.
#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
))]
static LATIN1_KEEP: [u64; 16] = {
    let mut table = [0x8080_8080_8080_8080u64; 16];
    let mut mask = 0;
    while mask < 16 {
        let (mut out, mut at, mut i) = (0x8080_8080_8080_8080u64, 0, 0);
        while i < 4 {
            out = out & !(0xFF << (at * 8)) | (2 * i) << (at * 8);
            at += 1;
            if mask >> i & 1 != 0 {
                out = out & !(0xFF << (at * 8)) | (2 * i + 1) << (at * 8);
                at += 1;
            }
            i += 1;
        }
        table[mask] = out;
        mask += 1;
    }
    table
};

#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "aarch64", target_endian = "little")
))]
mod utf8_lut {
    const TOO_SHORT: u8 = 1 << 0;
    const OVERLONG_3: u8 = 1 << 1;
    const SURROGATE: u8 = 1 << 2;
    const OVERLONG_2: u8 = 1 << 3;
    const OVERLONG_4: u8 = 1 << 4;
    const TOO_LARGE: u8 = 1 << 5;
    const TOO_LARGE_1000: u8 = 1 << 6;
    pub(super) const CONT_BIT: u8 = 1 << 7;

    pub(super) const BYTE_1_HIGH: [u8; 16] = [
        CONT_BIT,
        CONT_BIT,
        CONT_BIT,
        CONT_BIT,
        CONT_BIT,
        CONT_BIT,
        CONT_BIT,
        CONT_BIT,
        CONT_BIT,
        CONT_BIT,
        CONT_BIT,
        CONT_BIT,
        TOO_SHORT | OVERLONG_2,
        TOO_SHORT,
        TOO_SHORT | OVERLONG_3 | SURROGATE,
        TOO_SHORT | OVERLONG_4 | TOO_LARGE | TOO_LARGE_1000,
    ];

    pub(super) const BYTE_1_LOW: [u8; 16] = [
        CONT_BIT | TOO_SHORT | OVERLONG_2 | OVERLONG_3 | OVERLONG_4,
        CONT_BIT | TOO_SHORT | OVERLONG_2,
        CONT_BIT | TOO_SHORT,
        CONT_BIT | TOO_SHORT,
        CONT_BIT | TOO_SHORT | TOO_LARGE,
        CONT_BIT | TOO_SHORT | TOO_LARGE_1000,
        CONT_BIT | TOO_SHORT | TOO_LARGE_1000,
        CONT_BIT | TOO_SHORT | TOO_LARGE_1000,
        CONT_BIT | TOO_SHORT | TOO_LARGE_1000,
        CONT_BIT | TOO_SHORT | TOO_LARGE_1000,
        CONT_BIT | TOO_SHORT | TOO_LARGE_1000,
        CONT_BIT | TOO_SHORT | TOO_LARGE_1000,
        CONT_BIT | TOO_SHORT | TOO_LARGE_1000,
        CONT_BIT | TOO_SHORT | SURROGATE | TOO_LARGE_1000,
        CONT_BIT | TOO_SHORT | TOO_LARGE_1000,
        CONT_BIT | TOO_SHORT | TOO_LARGE_1000,
    ];

    pub(super) const BYTE_2_HIGH: [u8; 16] = [
        TOO_SHORT | OVERLONG_2 | TOO_LARGE_1000,
        TOO_SHORT | OVERLONG_2 | TOO_LARGE_1000,
        TOO_SHORT | OVERLONG_2 | TOO_LARGE_1000,
        TOO_SHORT | OVERLONG_2 | TOO_LARGE_1000,
        TOO_SHORT | OVERLONG_2 | TOO_LARGE_1000,
        TOO_SHORT | OVERLONG_2 | TOO_LARGE_1000,
        TOO_SHORT | OVERLONG_2 | TOO_LARGE_1000,
        TOO_SHORT | OVERLONG_2 | TOO_LARGE_1000,
        CONT_BIT | OVERLONG_2 | OVERLONG_3 | OVERLONG_4 | TOO_LARGE_1000,
        CONT_BIT | OVERLONG_2 | OVERLONG_3 | TOO_LARGE | TOO_LARGE_1000,
        CONT_BIT | OVERLONG_2 | SURROGATE | TOO_LARGE | TOO_LARGE_1000,
        CONT_BIT | OVERLONG_2 | SURROGATE | TOO_LARGE | TOO_LARGE_1000,
        TOO_SHORT | OVERLONG_2 | TOO_LARGE_1000,
        TOO_SHORT | OVERLONG_2 | TOO_LARGE_1000,
        TOO_SHORT | OVERLONG_2 | TOO_LARGE_1000,
        TOO_SHORT | OVERLONG_2 | TOO_LARGE_1000,
    ];
}

// ---- public safe dispatchers -------------------------------------------------------------------

/// Returns `true` if every byte in `bytes` is `< 0x80`.
#[inline]
pub fn is_ascii(bytes: &[u8]) -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        let f = features();
        if f & HAS_AVX512BW != 0 {
            // SAFETY: `HAS_AVX512BW` is set only when AVX-512F/BW/VL are detected.
            return unsafe { x86::is_ascii_avx512(bytes) };
        }
        if f & HAS_AVX2 != 0 {
            // SAFETY: `HAS_AVX2` is set only when `is_x86_feature_detected!("avx2")` succeeded.
            return unsafe { x86::is_ascii_avx2(bytes) };
        }
        // SAFETY: SSE2 is part of the baseline x86-64 ISA.
        return unsafe { x86::is_ascii_sse2(bytes) };
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        if features() & HAS_NEON != 0 {
            // SAFETY: `HAS_NEON` is set only when `is_aarch64_feature_detected!("neon")` succeeded.
            return unsafe { arm::is_ascii_neon(bytes) };
        }
    }
    #[allow(unreachable_code)]
    scalar::is_ascii(bytes)
}

/// Copies the leading ASCII prefix of `src` into `dst` (which must have `dst.len() >= src.len()`),
/// returning the number of leading ASCII bytes copied (`src.len()` if all bytes are ASCII).
/// Bytes in `dst[returned..]` are unspecified and may be overwritten.
#[inline]
pub fn copy_if_ascii(src: &[u8], dst: &mut [u8]) -> usize {
    let n = src.len().min(dst.len());
    let src = &src[..n];
    let dst = &mut dst[..n];
    #[cfg(target_arch = "x86_64")]
    {
        let f = features();
        if f & HAS_AVX512BW != 0 {
            // SAFETY: `HAS_AVX512BW` is set only when AVX-512F/BW/VL are detected.
            return unsafe { x86::copy_if_ascii_avx512(src, dst) };
        }
        if f & HAS_AVX2 != 0 {
            // SAFETY: `HAS_AVX2` is set only when AVX2 is detected.
            return unsafe { x86::copy_if_ascii_avx2(src, dst) };
        }
        // SAFETY: SSE2 is baseline on x86-64.
        return unsafe { x86::copy_if_ascii_sse2(src, dst) };
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        if features() & HAS_NEON != 0 {
            // SAFETY: `HAS_NEON` is set only when NEON is detected.
            return unsafe { arm::copy_if_ascii_neon(src, dst) };
        }
    }
    #[allow(unreachable_code)]
    scalar::copy_if_ascii(src, dst)
}

/// Copies the leading ASCII prefix of `src` into `out` (appending to `out` without zero-filling),
/// returning the number of leading ASCII bytes copied (`src.len()` if all bytes are ASCII).
#[inline]
pub fn copy_if_ascii_vec(src: &[u8], out: &mut Vec<u8>) -> usize {
    let old = out.len();
    out.reserve(src.len());
    // SAFETY: `out.reserve(src.len())` ensures `src.len()` spare bytes; `copy_if_ascii_raw` writes
    // exactly `copied <= src.len()` initialized bytes at `out.as_mut_ptr().add(old)`.
    unsafe {
        let dst = out.as_mut_ptr().add(old);
        let copied = copy_if_ascii_raw(src.as_ptr(), dst, src.len());
        out.set_len(old + copied);
        copied
    }
}

/// # Safety
/// `src` must be valid for reads of `len` bytes, `dst` must be valid for writes of `len` bytes,
/// and the two regions must not overlap.
#[inline]
unsafe fn copy_if_ascii_raw(src: *const u8, dst: *mut u8, len: usize) -> usize {
    #[cfg(target_arch = "x86_64")]
    {
        let f = features();
        if f & HAS_AVX512BW != 0 {
            // SAFETY: caller guarantees valid non-overlapping buffers; AVX-512F/BW/VL detected.
            return unsafe { x86::copy_if_ascii_avx512_raw(src, dst, len) };
        }
        if f & HAS_AVX2 != 0 {
            // SAFETY: caller guarantees valid non-overlapping buffers; AVX2 is detected.
            return unsafe { x86::copy_if_ascii_avx2_raw(src, dst, len) };
        }
        // SAFETY: caller guarantees valid non-overlapping buffers; SSE2 is baseline on x86-64.
        return unsafe { x86::copy_if_ascii_sse2_raw(src, dst, len) };
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        if features() & HAS_NEON != 0 {
            // SAFETY: caller guarantees valid non-overlapping buffers; NEON is detected.
            return unsafe { arm::copy_if_ascii_neon_raw(src, dst, len) };
        }
    }
    #[allow(unreachable_code)]
    // SAFETY: caller guarantees valid non-overlapping buffers.
    unsafe {
        scalar::copy_if_ascii_raw(src, dst, len)
    }
}

/// Returns `true` if `bytes` is valid UTF-8 (RFC 3629).
#[inline]
pub fn is_utf8(bytes: &[u8]) -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        let f = features();
        if f & HAS_AVX512BW != 0 {
            // SAFETY: `HAS_AVX512BW` is set only when AVX-512F/BW/VL are detected.
            return unsafe { x86::is_utf8_avx512(bytes) };
        }
        if f & HAS_AVX2 != 0 {
            // SAFETY: `HAS_AVX2` is set only when AVX2 is detected.
            return unsafe { x86::is_utf8_avx2(bytes) };
        }
        if f & HAS_SSSE3 != 0 {
            // SAFETY: `HAS_SSSE3` is set only when SSSE3 is detected.
            return unsafe { x86::is_utf8_ssse3(bytes) };
        }
        // SAFETY: SSE2 is baseline on x86-64.
        return unsafe { x86::is_utf8_sse2(bytes) };
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        if features() & HAS_NEON != 0 {
            // SAFETY: `HAS_NEON` is set only when NEON is detected.
            return unsafe { arm::is_utf8_neon(bytes) };
        }
    }
    #[allow(unreachable_code)]
    scalar::is_utf8(bytes)
}

/// Decodes UTF-8 `src` into UTF-16 `dst` (`dst.len() >= src.len()`), replacing invalid maximal
/// subparts with `U+FFFD`. Returns the number of `u16` code units written.
#[inline]
pub fn utf8_to_utf16_lossy_slice(src: &[u8], dst: &mut [u16]) -> usize {
    match utf8_to_utf16_into_slice(src, dst, false, false) {
        Utf8DecodeStatus::Ok { written, .. } => written,
        Utf8DecodeStatus::Fatal => 0,
    }
}

/// Decodes UTF-8 `src` into UTF-16 `dst` (`dst.len() >= src.len()`) with WHATWG `fatal` and
/// `stream` semantics.
///
/// # Panics
/// Panics if `dst.len() < src.len()`.
#[inline]
pub fn utf8_to_utf16_into_slice(
    src: &[u8],
    dst: &mut [u16],
    fatal: bool,
    stream: bool,
) -> Utf8DecodeStatus {
    assert!(dst.len() >= src.len());
    // SAFETY: `dst.len() >= src.len()`, and UTF-8 -> UTF-16 produces at most 1 u16 per input byte.
    unsafe { utf8_to_utf16_raw(src.as_ptr(), src.len(), dst.as_mut_ptr(), fatal, stream) }
}

/// Appends lossy UTF-16 code units of UTF-8 `src` to `out` (reserving without zero-filling).
#[inline]
pub fn utf8_to_utf16_lossy(src: &[u8], out: &mut Vec<u16>) {
    let _ = utf8_to_utf16_into_vec(src, out, false, false);
}

/// Appends UTF-16 code units of UTF-8 `src` to `out` with WHATWG `fatal` and `stream` semantics.
/// On `Fatal`, `out` is left at its original length.
#[inline]
pub fn utf8_to_utf16_into_vec(
    src: &[u8],
    out: &mut Vec<u16>,
    fatal: bool,
    stream: bool,
) -> Utf8DecodeStatus {
    let old = out.len();
    out.reserve(src.len());
    // SAFETY: `out.reserve(src.len())` ensures at least `src.len()` spare u16 slots, and UTF-8 ->
    // UTF-16 produces at most `src.len()` code units.
    unsafe {
        let status = utf8_to_utf16_raw(
            src.as_ptr(),
            src.len(),
            out.as_mut_ptr().add(old),
            fatal,
            stream,
        );
        if let Utf8DecodeStatus::Ok { written, .. } = status {
            out.set_len(old + written);
        }
        status
    }
}

/// # Safety
/// `src` is valid for `len` byte reads; `dst` is valid for `len` `u16` writes and does not overlap.
#[inline]
unsafe fn utf8_to_utf16_raw(
    src: *const u8,
    len: usize,
    dst: *mut u16,
    fatal: bool,
    stream: bool,
) -> Utf8DecodeStatus {
    #[cfg(target_arch = "x86_64")]
    {
        let f = features();
        if f & HAS_AVX2 != 0 {
            // SAFETY: caller guarantees valid buffers; AVX2 is detected.
            return unsafe { x86::utf8_to_utf16_avx2(src, len, dst, fatal, stream) };
        }
        if f & HAS_SSSE3 != 0 {
            // SAFETY: caller guarantees valid buffers; SSSE3 is detected.
            return unsafe { x86::utf8_to_utf16_ssse3(src, len, dst, fatal, stream) };
        }
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        if features() & HAS_NEON != 0 {
            // SAFETY: caller guarantees valid buffers; NEON is detected.
            return unsafe { arm::utf8_to_utf16_neon(src, len, dst, fatal, stream) };
        }
    }
    // SAFETY: caller guarantees valid buffers.
    unsafe { scalar::utf8_to_utf16_raw(src, len, dst, fatal, stream) }
}

/// Encodes UTF-16 `units` into UTF-8 bytes appended to `out`, writing at most `room` new bytes
/// without splitting any character (lone surrogates become `U+FFFD`). Returns the number of UTF-16
/// code units consumed.
#[inline]
pub fn utf16_to_utf8_lossy(units: &[u16], room: usize, out: &mut Vec<u8>) -> usize {
    if units.is_empty() || room == 0 {
        return 0;
    }
    // Reserve smartly: exact worst-case for short/non-ASCII strings, linear for large ASCII strings.
    let initial = if units.len() <= 16_384 || units.first().is_some_and(|&u| u >= 0x80) {
        room.min(units.len().saturating_mul(3))
    } else {
        room.min(units.len())
    };
    out.reserve(initial);
    #[cfg(target_arch = "x86_64")]
    {
        if features() & HAS_AVX2 != 0 {
            // SAFETY: `HAS_AVX2` is set only when AVX2 is detected.
            return unsafe { x86::utf16_to_utf8_avx2(units, room, out) };
        }
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        if features() & HAS_NEON != 0 {
            // SAFETY: `HAS_NEON` is set only when NEON is detected.
            return unsafe { arm::utf16_to_utf8_neon(units, room, out) };
        }
    }
    scalar::utf16_to_utf8(units, room, out)
}

/// Appends the UTF-8 form of the Latin-1 bytes `src` to `out`.
#[inline]
pub fn latin1_to_utf8_vec(src: &[u8], out: &mut Vec<u8>) {
    let old = out.len();
    out.reserve(src.len().checked_mul(2).expect("UTF-8 length overflow"));
    // SAFETY: `out` has room for 2 bytes for each char, the most that `latin1_to_utf8_raw` writes. It gives
    // the number of the bytes that it wrote from the start of that room on.
    unsafe {
        let made = latin1_to_utf8_raw(src.as_ptr(), src.len(), out.as_mut_ptr().add(old));
        out.set_len(old + made);
    }
}

/// # Safety
/// `src` is valid for `len` reads; `dst` is valid for `len * 2` writes and does not overlap `src`.
#[inline]
unsafe fn latin1_to_utf8_raw(src: *const u8, len: usize, dst: *mut u8) -> usize {
    if len >= 16 {
        #[cfg(target_arch = "x86_64")]
        {
            let f = features();
            if f & HAS_AVX2 != 0 {
                // SAFETY: caller guarantees valid buffers; AVX2 is detected.
                return unsafe { x86::latin1_to_utf8_avx2(src, len, dst) };
            }
            if f & HAS_SSSE3 != 0 {
                // SAFETY: caller guarantees valid buffers; SSSE3 is detected.
                return unsafe { x86::latin1_to_utf8_ssse3(src, len, dst) };
            }
        }
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        {
            if features() & HAS_NEON != 0 {
                // SAFETY: caller guarantees valid buffers; NEON is detected.
                return unsafe { arm::latin1_to_utf8_neon(src, len, dst) };
            }
        }
    }
    // SAFETY: caller guarantees valid buffers.
    unsafe { scalar::latin1_to_utf8_raw(src, len, dst) }
}

/// Narrows `units` (each `<= 0xFF`) into Latin-1 bytes in `dst[..units.len()]`. Returns `false`
/// immediately if any code unit exceeds `0xFF`.
///
/// # Panics
/// Panics if `dst.len() < units.len()`.
#[inline]
pub fn utf16_narrow_latin1(units: &[u16], dst: &mut [u8]) -> bool {
    assert!(dst.len() >= units.len());
    let dst = &mut dst[..units.len()];
    #[cfg(target_arch = "x86_64")]
    {
        if features() & HAS_AVX2 != 0 {
            // SAFETY: `HAS_AVX2` is set only when AVX2 is detected.
            return unsafe { x86::utf16_narrow_latin1_avx2(units, dst) };
        }
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        if features() & HAS_NEON != 0 {
            // SAFETY: `HAS_NEON` is set only when NEON is detected.
            return unsafe { arm::utf16_narrow_latin1_neon(units, dst) };
        }
    }
    scalar::utf16_narrow_latin1(units, dst)
}

/// Returns the encoded Base64 byte length for `src_len` input bytes (or `None` on overflow).
#[inline]
pub fn base64_encoded_len(src_len: usize, pad: bool) -> Option<usize> {
    if pad {
        src_len.div_ceil(3).checked_mul(4)
    } else {
        (src_len / 3)
            .checked_mul(4)
            .and_then(|q| match src_len % 3 {
                0 => Some(q),
                1 => q.checked_add(2),
                _ => q.checked_add(3),
            })
    }
}

/// Encodes `src` as Base64 (`url_safe`: `-_` vs `+/`; `pad`: include `=`) into `dst`, returning
/// the number of bytes written.
///
/// # Panics
/// Panics if `dst.len()` is smaller than `base64_encoded_len(src.len(), pad)`.
#[inline]
pub fn base64_encode(src: &[u8], dst: &mut [u8], url_safe: bool, pad: bool) -> usize {
    let need = base64_encoded_len(src.len(), pad).expect("base64 output length overflow");
    assert!(dst.len() >= need);
    // SAFETY: `dst` has at least `need` writable bytes.
    unsafe { base64_encode_raw(src.as_ptr(), src.len(), dst.as_mut_ptr(), url_safe, pad) }
}

/// Appends Base64-encoded bytes of `src` to `out` without zero-filling.
#[inline]
pub fn base64_encode_vec(src: &[u8], url_safe: bool, pad: bool, out: &mut Vec<u8>) {
    let need = base64_encoded_len(src.len(), pad).expect("base64 output length overflow");
    let old = out.len();
    out.reserve(need);
    // SAFETY: `out.reserve(need)` ensures `need` spare bytes; `base64_encode_raw` writes exactly
    // `need` bytes.
    unsafe {
        let written = base64_encode_raw(
            src.as_ptr(),
            src.len(),
            out.as_mut_ptr().add(old),
            url_safe,
            pad,
        );
        out.set_len(old + written);
    }
}

/// # Safety
/// `src` is valid for `len` reads; `dst` is valid for `base64_encoded_len(len, pad)` writes and
/// does not overlap `src`.
#[inline]
unsafe fn base64_encode_raw(
    src: *const u8,
    len: usize,
    dst: *mut u8,
    url_safe: bool,
    pad: bool,
) -> usize {
    #[cfg(target_arch = "x86_64")]
    {
        let f = features();
        if f & HAS_AVX512VBMI != 0 {
            // SAFETY: caller guarantees valid buffers; AVX-512F/BW/VL/VBMI are detected.
            return unsafe { x86::base64_encode_avx512vbmi(src, len, dst, url_safe, pad) };
        }
        if f & HAS_AVX2 != 0 {
            // SAFETY: caller guarantees valid buffers; AVX2 is detected.
            return unsafe { x86::base64_encode_avx2(src, len, dst, url_safe, pad) };
        }
        if f & HAS_SSSE3 != 0 {
            // SAFETY: caller guarantees valid buffers; SSSE3 is detected.
            return unsafe { x86::base64_encode_ssse3(src, len, dst, url_safe, pad) };
        }
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        if features() & HAS_NEON != 0 {
            // SAFETY: caller guarantees valid buffers; NEON is detected.
            return unsafe { arm::base64_encode_neon(src, len, dst, url_safe, pad) };
        }
    }
    // SAFETY: caller guarantees valid buffers.
    unsafe { scalar::base64_encode_raw(src, len, dst, url_safe, pad) }
}

/// Upper bound on decoded Base64 bytes for `src_len` input code units.
#[inline]
pub const fn base64_decoded_max_len(src_len: usize) -> usize {
    (src_len / 4) * 3 + (src_len % 4) * 3 / 4
}

/// Decodes forgiving-base64 (`atob` / WHATWG / Node `_atob`) Latin-1 bytes into `dst`, returning
/// the number of decoded bytes written. Bytes in `dst[written..]` are unspecified and may be
/// overwritten.
///
/// # Panics
/// Panics if `dst.len() < base64_decoded_max_len(src.len())`.
#[inline]
pub fn base64_decode_forgiving_slice(src: &[u8], dst: &mut [u8]) -> Result<usize, Base64Error> {
    assert!(dst.len() >= base64_decoded_max_len(src.len()));
    // SAFETY: `dst` has room for the maximum possible decoded output of `src`.
    unsafe { base64_decode_forgiving_raw(src.as_ptr(), src.len(), dst.as_mut_ptr()) }
}

/// Appends forgiving-base64 (`atob`) decoded bytes of `src` to `out` without zero-filling.
/// On error, `out` is restored to its original length.
#[inline]
pub fn base64_decode_forgiving_vec(src: &[u8], out: &mut Vec<u8>) -> Result<(), Base64Error> {
    let max_out = base64_decoded_max_len(src.len());
    let old = out.len();
    out.reserve(max_out);
    // SAFETY: `out.reserve(max_out)` ensures `max_out` spare writable bytes.
    unsafe {
        match base64_decode_forgiving_raw(src.as_ptr(), src.len(), out.as_mut_ptr().add(old)) {
            Ok(written) => {
                out.set_len(old + written);
                Ok(())
            }
            Err(e) => Err(e),
        }
    }
}

/// Decodes forgiving-base64 (`atob`) UTF-16 code units into `dst`, returning bytes written.
///
/// # Panics
/// Panics if `dst.len() < base64_decoded_max_len(src.len())`.
#[inline]
pub fn base64_decode_forgiving_utf16_slice(
    src: &[u16],
    dst: &mut [u8],
) -> Result<usize, Base64Error> {
    assert!(dst.len() >= base64_decoded_max_len(src.len()));
    // SAFETY: `dst` has room for `base64_decoded_max_len(src.len())` bytes.
    unsafe { scalar::base64_decode_forgiving_utf16_raw(src, dst.as_mut_ptr()) }
}

/// Appends forgiving-base64 (`atob`) decoded bytes of UTF-16 `src` to `out`.
#[inline]
pub fn base64_decode_forgiving_utf16_vec(
    src: &[u16],
    out: &mut Vec<u8>,
) -> Result<(), Base64Error> {
    let max_out = base64_decoded_max_len(src.len());
    let old = out.len();
    out.reserve(max_out);
    // SAFETY: `out.reserve(max_out)` ensures `max_out` spare writable bytes.
    unsafe {
        match scalar::base64_decode_forgiving_utf16_raw(src, out.as_mut_ptr().add(old)) {
            Ok(written) => {
                out.set_len(old + written);
                Ok(())
            }
            Err(e) => Err(e),
        }
    }
}

/// # Safety
/// `src` is valid for `len` reads; `dst` is valid for `base64_decoded_max_len(len)` writes and
/// does not overlap `src`.
#[inline]
unsafe fn base64_decode_forgiving_raw(
    src: *const u8,
    len: usize,
    dst: *mut u8,
) -> Result<usize, Base64Error> {
    #[cfg(target_arch = "x86_64")]
    {
        let f = features();
        if f & HAS_AVX512VBMI != 0 {
            // SAFETY: caller guarantees valid buffers; AVX-512F/BW/VL/VBMI are detected.
            return unsafe { x86::base64_decode_forgiving_avx512vbmi(src, len, dst) };
        }
        if f & HAS_AVX2 != 0 {
            // SAFETY: caller guarantees valid buffers; AVX2 is detected.
            return unsafe { x86::base64_decode_forgiving_avx2(src, len, dst) };
        }
        if f & HAS_SSSE3 != 0 {
            // SAFETY: caller guarantees valid buffers; SSSE3 is detected.
            return unsafe { x86::base64_decode_forgiving_ssse3(src, len, dst) };
        }
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        if features() & HAS_NEON != 0 {
            // SAFETY: caller guarantees valid buffers; NEON is detected.
            return unsafe { arm::base64_decode_forgiving_neon(src, len, dst) };
        }
    }
    // SAFETY: caller guarantees valid buffers.
    unsafe { scalar::base64_decode_forgiving_tail(src, len, dst, 0, 0) }
}

/// Decodes Node `Buffer.from(..., 'base64'|'base64url')` Latin-1 bytes into `out`, writing at most
/// `room` new bytes (accepts both standard and URL alphabets, skips unknown chars, stops at `=`).
#[inline]
pub fn base64_decode_node_vec(src: &[u8], room: usize, out: &mut Vec<u8>) {
    let max_out = room.min(base64_decoded_max_len(src.len()));
    if max_out == 0 {
        return;
    }
    let old = out.len();
    out.reserve(max_out);
    // SAFETY: `out.reserve(max_out)` ensures `max_out` spare bytes; the kernel writes at most
    // `max_out` bytes.
    unsafe {
        let written =
            base64_decode_node_raw(src.as_ptr(), src.len(), out.as_mut_ptr().add(old), max_out);
        out.set_len(old + written);
    }
}

/// # Safety
/// `src` is valid for `len` reads; `dst` is valid for `room` writes and does not overlap `src`.
#[inline]
unsafe fn base64_decode_node_raw(src: *const u8, len: usize, dst: *mut u8, room: usize) -> usize {
    #[cfg(target_arch = "x86_64")]
    {
        let f = features();
        if f & HAS_AVX512VBMI != 0 {
            // SAFETY: caller guarantees valid buffers; AVX-512F/BW/VL/VBMI are detected.
            return unsafe { x86::base64_decode_node_avx512vbmi(src, len, dst, room) };
        }
        if f & HAS_AVX2 != 0 {
            // SAFETY: caller guarantees valid buffers; AVX2 is detected.
            return unsafe { x86::base64_decode_node_avx2(src, len, dst, room) };
        }
        if f & HAS_SSSE3 != 0 {
            // SAFETY: caller guarantees valid buffers; SSSE3 is detected.
            return unsafe { x86::base64_decode_node_ssse3(src, len, dst, room) };
        }
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        if features() & HAS_NEON != 0 {
            // SAFETY: caller guarantees valid buffers; NEON is detected.
            return unsafe { arm::base64_decode_node_neon(src, len, dst, room) };
        }
    }
    // SAFETY: caller guarantees valid buffers.
    unsafe { scalar::base64_decode_node_tail(src, len, dst, room, 0, 0) }
}

/// Encodes `src` as lowercase hex into `dst` (`dst.len() >= src.len() * 2`).
///
/// # Panics
/// Panics if `dst.len() < src.len().saturating_mul(2)`.
#[inline]
pub fn hex_encode(src: &[u8], dst: &mut [u8]) {
    let need = src
        .len()
        .checked_mul(2)
        .expect("hex output length overflow");
    assert!(dst.len() >= need);
    // SAFETY: `dst` has at least `src.len() * 2` writable bytes.
    unsafe { hex_encode_raw(src.as_ptr(), src.len(), dst.as_mut_ptr()) };
}

/// Appends lowercase hex of `src` to `out` without zero-filling.
#[inline]
pub fn hex_encode_vec(src: &[u8], out: &mut Vec<u8>) {
    let need = src
        .len()
        .checked_mul(2)
        .expect("hex output length overflow");
    let old = out.len();
    out.reserve(need);
    // SAFETY: `out.reserve(need)` ensures `need` spare writable bytes; `hex_encode_raw` writes all
    // `need` bytes.
    unsafe {
        hex_encode_raw(src.as_ptr(), src.len(), out.as_mut_ptr().add(old));
        out.set_len(old + need);
    }
}

/// # Safety
/// `src` is valid for `len` reads; `dst` is valid for `len * 2` writes and does not overlap `src`.
#[inline]
unsafe fn hex_encode_raw(src: *const u8, len: usize, dst: *mut u8) {
    #[cfg(target_arch = "x86_64")]
    {
        let f = features();
        if f & HAS_AVX2 != 0 {
            // SAFETY: caller guarantees valid buffers; AVX2 is detected.
            unsafe { x86::hex_encode_avx2(src, len, dst) };
            return;
        }
        if f & HAS_SSSE3 != 0 {
            // SAFETY: caller guarantees valid buffers; SSSE3 is detected.
            unsafe { x86::hex_encode_ssse3(src, len, dst) };
            return;
        }
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        if features() & HAS_NEON != 0 {
            // SAFETY: caller guarantees valid buffers; NEON is detected.
            unsafe { arm::hex_encode_neon(src, len, dst) };
            return;
        }
    }
    // SAFETY: caller guarantees valid buffers.
    unsafe { scalar::hex_encode_raw(src, len, dst) };
}

/// Decodes hex pairs from `src` into `dst` (stopping at the first invalid pair or `dst.len()`),
/// returning the number of bytes written.
#[inline]
pub fn hex_decode(src: &[u8], dst: &mut [u8]) -> usize {
    let pairs = dst.len().min(src.len() / 2);
    // SAFETY: `src` has at least `pairs * 2` bytes; `dst` has at least `pairs` bytes.
    unsafe { hex_decode_raw(src.as_ptr(), dst.as_mut_ptr(), pairs) }
}

/// Appends hex-decoded bytes of `src` (at most `max_out`, stopping at the first invalid pair) to
/// `out` without zero-filling.
#[inline]
pub fn hex_decode_vec(src: &[u8], max_out: usize, out: &mut Vec<u8>) {
    let pairs = max_out.min(src.len() / 2);
    if pairs == 0 {
        return;
    }
    let old = out.len();
    out.reserve(pairs);
    // SAFETY: `out.reserve(pairs)` ensures `pairs` spare bytes; `hex_decode_raw` writes at most
    // `pairs` bytes.
    unsafe {
        let written = hex_decode_raw(src.as_ptr(), out.as_mut_ptr().add(old), pairs);
        out.set_len(old + written);
    }
}

/// # Safety
/// `src` is valid for `pairs * 2` reads; `dst` is valid for `pairs` writes and does not overlap.
#[inline]
unsafe fn hex_decode_raw(src: *const u8, dst: *mut u8, pairs: usize) -> usize {
    #[cfg(target_arch = "x86_64")]
    {
        if features() & HAS_AVX2 != 0 {
            // SAFETY: caller guarantees valid buffers; AVX2 is detected.
            return unsafe { x86::hex_decode_avx2(src, dst, pairs) };
        }
        // SAFETY: caller guarantees valid buffers; SSE2 is baseline on x86-64.
        return unsafe { x86::hex_decode_sse2(src, dst, pairs) };
    }
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    {
        if features() & HAS_NEON != 0 {
            // SAFETY: caller guarantees valid buffers; NEON is detected.
            return unsafe { arm::hex_decode_neon(src, dst, pairs) };
        }
    }
    #[allow(unreachable_code)]
    // SAFETY: caller guarantees valid buffers.
    unsafe {
        scalar::hex_decode_raw(src, dst, pairs)
    }
}

// ---- portable scalar reference implementations -------------------------------------------------

mod scalar {
    use super::{
        B64_FORGIVING_TABLE, B64_NODE_TABLE, B64_NONE, B64_PAD, B64_WS, BASE64_STD, BASE64_URL,
        Base64Error, HEX_LOWER, HEX_TABLE, Utf8DecodeStatus,
    };

    #[inline]
    pub(super) fn is_ascii(bytes: &[u8]) -> bool {
        let (chunks, rest) = bytes.as_chunks::<8>();
        for c in chunks {
            if u64::from_ne_bytes(*c) & 0x8080_8080_8080_8080 != 0 {
                return false;
            }
        }
        rest.iter().all(|&b| b < 0x80)
    }

    #[inline]
    pub(super) fn copy_if_ascii(src: &[u8], dst: &mut [u8]) -> usize {
        // SAFETY: caller sliced both to equal length.
        unsafe { copy_if_ascii_raw(src.as_ptr(), dst.as_mut_ptr(), src.len().min(dst.len())) }
    }

    /// # Safety
    /// `src` is valid for `len` reads, `dst` for `len` writes, non-overlapping.
    #[inline]
    pub(super) unsafe fn copy_if_ascii_raw(src: *const u8, dst: *mut u8, len: usize) -> usize {
        let mut i = 0;
        while i + 8 <= len {
            // SAFETY: `i + 8 <= len`.
            let word = unsafe { src.add(i).cast::<u64>().read_unaligned() };
            if word & 0x8080_8080_8080_8080 != 0 {
                break;
            }
            // SAFETY: `i + 8 <= len`.
            unsafe { dst.add(i).cast::<u64>().write_unaligned(word) };
            i += 8;
        }
        while i < len {
            // SAFETY: `i < len`.
            let b = unsafe { *src.add(i) };
            if b >= 0x80 {
                break;
            }
            // SAFETY: `i < len`.
            unsafe { *dst.add(i) = b };
            i += 1;
        }
        i
    }

    #[inline]
    pub(super) fn is_utf8(bytes: &[u8]) -> bool {
        core::str::from_utf8(bytes).is_ok()
    }

    /// One scalar UTF-8 -> UTF-16 step at `src[i..len]` writing at `dst[o..]`.
    /// Returns `Some(pending)` if the loop should finish with streaming pending bytes,
    /// `Err(())` on fatal error, or `Ok(())` to continue advancing `i` and `o`.
    ///
    /// # Safety
    /// `i < len`; `src` is valid for `len` reads; `dst` is valid for `len` writes; `o <= i`.
    #[inline(always)]
    pub(super) unsafe fn utf8_to_utf16_step(
        src: *const u8,
        len: usize,
        dst: *mut u16,
        i: &mut usize,
        o: &mut usize,
        fatal: bool,
        stream: bool,
    ) -> Result<Option<([u8; 3], u8)>, ()> {
        // SAFETY: `*i < len`.
        let b0 = unsafe { *src.add(*i) };
        if b0 < 0x80 {
            // SAFETY: `*o <= *i < len`.
            unsafe { *dst.add(*o) = u16::from(b0) };
            *i += 1;
            *o += 1;
            return Ok(None);
        }
        if (0xC2..=0xDF).contains(&b0) {
            if *i + 1 >= len {
                if stream {
                    return Ok(Some(([b0, 0, 0], 1)));
                }
                if fatal {
                    return Err(());
                }
                // SAFETY: `*o < len`.
                unsafe { *dst.add(*o) = 0xFFFD };
                *i += 1;
                *o += 1;
                return Ok(None);
            }
            // SAFETY: `*i + 1 < len`.
            let b1 = unsafe { *src.add(*i + 1) };
            if b1 & 0xC0 == 0x80 {
                let cu = (u16::from(b0 & 0x1F) << 6) | u16::from(b1 & 0x3F);
                // SAFETY: `*o < len`.
                unsafe { *dst.add(*o) = cu };
                *i += 2;
                *o += 1;
                return Ok(None);
            }
            if fatal {
                return Err(());
            }
            // SAFETY: `*o < len`.
            unsafe { *dst.add(*o) = 0xFFFD };
            *i += 1;
            *o += 1;
            return Ok(None);
        }
        if (0xE0..=0xEF).contains(&b0) {
            let (lo, hi) = match b0 {
                0xE0 => (0xA0, 0xBF),
                0xED => (0x80, 0x9F),
                _ => (0x80, 0xBF),
            };
            if *i + 1 >= len {
                if stream {
                    return Ok(Some(([b0, 0, 0], 1)));
                }
                if fatal {
                    return Err(());
                }
                // SAFETY: `*o < len`.
                unsafe { *dst.add(*o) = 0xFFFD };
                *i += 1;
                *o += 1;
                return Ok(None);
            }
            // SAFETY: `*i + 1 < len`.
            let b1 = unsafe { *src.add(*i + 1) };
            if !(lo..=hi).contains(&b1) {
                if fatal {
                    return Err(());
                }
                // SAFETY: `*o < len`.
                unsafe { *dst.add(*o) = 0xFFFD };
                *i += 1;
                *o += 1;
                return Ok(None);
            }
            if *i + 2 >= len {
                if stream {
                    return Ok(Some(([b0, b1, 0], 2)));
                }
                if fatal {
                    return Err(());
                }
                // SAFETY: `*o < len`.
                unsafe { *dst.add(*o) = 0xFFFD };
                *i += 2;
                *o += 1;
                return Ok(None);
            }
            // SAFETY: `*i + 2 < len`.
            let b2 = unsafe { *src.add(*i + 2) };
            if b2 & 0xC0 == 0x80 {
                let cu = (u16::from(b0 & 0x0F) << 12)
                    | (u16::from(b1 & 0x3F) << 6)
                    | u16::from(b2 & 0x3F);
                // SAFETY: `*o < len`.
                unsafe { *dst.add(*o) = cu };
                *i += 3;
                *o += 1;
                return Ok(None);
            }
            if fatal {
                return Err(());
            }
            // SAFETY: `*o < len`.
            unsafe { *dst.add(*o) = 0xFFFD };
            *i += 2;
            *o += 1;
            return Ok(None);
        }
        if (0xF0..=0xF4).contains(&b0) {
            let (lo, hi) = match b0 {
                0xF0 => (0x90, 0xBF),
                0xF4 => (0x80, 0x8F),
                _ => (0x80, 0xBF),
            };
            if *i + 1 >= len {
                if stream {
                    return Ok(Some(([b0, 0, 0], 1)));
                }
                if fatal {
                    return Err(());
                }
                // SAFETY: `*o < len`.
                unsafe { *dst.add(*o) = 0xFFFD };
                *i += 1;
                *o += 1;
                return Ok(None);
            }
            // SAFETY: `*i + 1 < len`.
            let b1 = unsafe { *src.add(*i + 1) };
            if !(lo..=hi).contains(&b1) {
                if fatal {
                    return Err(());
                }
                // SAFETY: `*o < len`.
                unsafe { *dst.add(*o) = 0xFFFD };
                *i += 1;
                *o += 1;
                return Ok(None);
            }
            if *i + 2 >= len {
                if stream {
                    return Ok(Some(([b0, b1, 0], 2)));
                }
                if fatal {
                    return Err(());
                }
                // SAFETY: `*o < len`.
                unsafe { *dst.add(*o) = 0xFFFD };
                *i += 2;
                *o += 1;
                return Ok(None);
            }
            // SAFETY: `*i + 2 < len`.
            let b2 = unsafe { *src.add(*i + 2) };
            if b2 & 0xC0 != 0x80 {
                if fatal {
                    return Err(());
                }
                // SAFETY: `*o < len`.
                unsafe { *dst.add(*o) = 0xFFFD };
                *i += 2;
                *o += 1;
                return Ok(None);
            }
            if *i + 3 >= len {
                if stream {
                    return Ok(Some(([b0, b1, b2], 3)));
                }
                if fatal {
                    return Err(());
                }
                // SAFETY: `*o < len`.
                unsafe { *dst.add(*o) = 0xFFFD };
                *i += 3;
                *o += 1;
                return Ok(None);
            }
            // SAFETY: `*i + 3 < len`.
            let b3 = unsafe { *src.add(*i + 3) };
            if b3 & 0xC0 == 0x80 {
                let cp = ((u32::from(b0 & 0x07) << 18)
                    | (u32::from(b1 & 0x3F) << 12)
                    | (u32::from(b2 & 0x3F) << 6)
                    | u32::from(b3 & 0x3F))
                    - 0x1_0000;
                // SAFETY: 4 input bytes produce 2 output u16s, so `*o + 1 < len`.
                unsafe {
                    *dst.add(*o) = (0xD800 | (cp >> 10)) as u16;
                    *dst.add(*o + 1) = (0xDC00 | (cp & 0x3FF)) as u16;
                }
                *i += 4;
                *o += 2;
                return Ok(None);
            }
            if fatal {
                return Err(());
            }
            // SAFETY: `*o < len`.
            unsafe { *dst.add(*o) = 0xFFFD };
            *i += 3;
            *o += 1;
            return Ok(None);
        }
        // Invalid lead byte (0x80..=0xC1 or 0xF5..=0xFF).
        if fatal {
            return Err(());
        }
        // SAFETY: `*o < len`.
        unsafe { *dst.add(*o) = 0xFFFD };
        *i += 1;
        *o += 1;
        Ok(None)
    }

    /// # Safety
    /// `src` is valid for `len` reads, `dst` for `len` `u16` writes, non-overlapping.
    pub(super) unsafe fn utf8_to_utf16_raw(
        src: *const u8,
        len: usize,
        dst: *mut u16,
        fatal: bool,
        stream: bool,
    ) -> Utf8DecodeStatus {
        let mut i = 0;
        let mut o = 0;
        while i < len {
            // SAFETY: `i < len` and `o <= i`.
            match unsafe { utf8_to_utf16_step(src, len, dst, &mut i, &mut o, fatal, stream) } {
                Ok(None) => {}
                Ok(Some((pending, pending_len))) => {
                    return Utf8DecodeStatus::Ok {
                        written: o,
                        pending,
                        pending_len,
                    };
                }
                Err(()) => return Utf8DecodeStatus::Fatal,
            }
        }
        Utf8DecodeStatus::Ok {
            written: o,
            pending: [0; 3],
            pending_len: 0,
        }
    }

    /// Scalar step for UTF-16 -> UTF-8 from `units[*i..]` with remaining byte room `room - *written`.
    /// Returns `false` if the next character does not fit in the remaining room.
    #[inline(always)]
    pub(super) fn utf16_to_utf8_step(
        units: &[u16],
        i: &mut usize,
        room: usize,
        written: &mut usize,
        out: &mut Vec<u8>,
    ) -> bool {
        let u = units[*i];
        let rem = room - *written;
        if u < 0x80 {
            if rem < 1 {
                return false;
            }
            out.push(u as u8);
            *i += 1;
            *written += 1;
            return true;
        }
        if u < 0x800 {
            if rem < 2 {
                return false;
            }
            out.extend_from_slice(&[(0xC0 | (u >> 6)) as u8, (0x80 | (u & 0x3F)) as u8]);
            *i += 1;
            *written += 2;
            return true;
        }
        if (0xD800..=0xDBFF).contains(&u) {
            if let Some(&low) = units.get(*i + 1)
                && (0xDC00..=0xDFFF).contains(&low)
            {
                if rem < 4 {
                    return false;
                }
                let cp = 0x1_0000 + (((u32::from(u) & 0x3FF) << 10) | (u32::from(low) & 0x3FF));
                out.extend_from_slice(&[
                    (0xF0 | (cp >> 18)) as u8,
                    (0x80 | ((cp >> 12) & 0x3F)) as u8,
                    (0x80 | ((cp >> 6) & 0x3F)) as u8,
                    (0x80 | (cp & 0x3F)) as u8,
                ]);
                *i += 2;
                *written += 4;
                return true;
            }
            if rem < 3 {
                return false;
            }
            out.extend_from_slice(&[0xEF, 0xBF, 0xBD]);
            *i += 1;
            *written += 3;
            return true;
        }
        if (0xDC00..=0xDFFF).contains(&u) {
            if rem < 3 {
                return false;
            }
            out.extend_from_slice(&[0xEF, 0xBF, 0xBD]);
            *i += 1;
            *written += 3;
            return true;
        }
        if rem < 3 {
            return false;
        }
        out.extend_from_slice(&[
            (0xE0 | (u >> 12)) as u8,
            (0x80 | ((u >> 6) & 0x3F)) as u8,
            (0x80 | (u & 0x3F)) as u8,
        ]);
        *i += 1;
        *written += 3;
        true
    }

    /// # Safety
    /// `src` is valid for `len` reads; `dst` is valid for `len * 2` writes and does not overlap `src`.
    pub(super) unsafe fn latin1_to_utf8_raw(src: *const u8, len: usize, dst: *mut u8) -> usize {
        let mut at = 0;
        for i in 0..len {
            // SAFETY: `i < len`, and `at <= 2 * i` before the two writes.
            unsafe {
                let c = *src.add(i);
                let is_two = c >> 7;
                *dst.add(at) = if is_two == 0 { c } else { 0xC0 | c >> 6 };
                *dst.add(at + 1) = 0x80 | c & 0x3F;
                at += 1 + usize::from(is_two);
            }
        }
        at
    }

    pub(super) fn utf16_to_utf8(units: &[u16], room: usize, out: &mut Vec<u8>) -> usize {
        let mut i = 0;
        let mut written = 0;
        while i < units.len() && utf16_to_utf8_step(units, &mut i, room, &mut written, out) {}
        i
    }

    pub(super) fn utf16_narrow_latin1(units: &[u16], dst: &mut [u8]) -> bool {
        for (&u, d) in units.iter().zip(dst.iter_mut()) {
            if u > 0xFF {
                return false;
            }
            *d = u as u8;
        }
        true
    }

    /// # Safety
    /// `src` is valid for `len` reads; `dst` is valid for `base64_encoded_len(len, pad)` writes.
    pub(super) unsafe fn base64_encode_raw(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        url_safe: bool,
        pad: bool,
    ) -> usize {
        // SAFETY: `i = 0, o = 0` with full buffers.
        unsafe { base64_encode_tail(src, len, dst, 0, 0, url_safe, pad) }
    }

    /// # Safety
    /// `i <= len`, `src[..len]` readable, `dst[o..]` has room for encoding `len - i` bytes.
    #[inline]
    pub(super) unsafe fn base64_encode_tail(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        mut i: usize,
        mut o: usize,
        url_safe: bool,
        pad: bool,
    ) -> usize {
        let lut = if url_safe { BASE64_URL } else { BASE64_STD };
        while i + 3 <= len {
            // SAFETY: `i + 3 <= len` and `dst` has room for 4 bytes.
            unsafe {
                let a = usize::from(*src.add(i));
                let b = usize::from(*src.add(i + 1));
                let c = usize::from(*src.add(i + 2));
                *dst.add(o) = lut[a >> 2];
                *dst.add(o + 1) = lut[((a & 3) << 4) | (b >> 4)];
                *dst.add(o + 2) = lut[((b & 15) << 2) | (c >> 6)];
                *dst.add(o + 3) = lut[c & 63];
            }
            i += 3;
            o += 4;
        }
        let rem = len - i;
        if rem == 1 {
            // SAFETY: `i < len` and `dst` has room for 2 (or 4 with pad) bytes.
            unsafe {
                let a = usize::from(*src.add(i));
                *dst.add(o) = lut[a >> 2];
                *dst.add(o + 1) = lut[(a & 3) << 4];
                o += 2;
                if pad {
                    *dst.add(o) = b'=';
                    *dst.add(o + 1) = b'=';
                    o += 2;
                }
            }
        } else if rem == 2 {
            // SAFETY: `i + 1 < len` and `dst` has room for 3 (or 4 with pad) bytes.
            unsafe {
                let a = usize::from(*src.add(i));
                let b = usize::from(*src.add(i + 1));
                *dst.add(o) = lut[a >> 2];
                *dst.add(o + 1) = lut[((a & 3) << 4) | (b >> 4)];
                *dst.add(o + 2) = lut[(b & 15) << 2];
                o += 3;
                if pad {
                    *dst.add(o) = b'=';
                    o += 1;
                }
            }
        }
        o
    }

    /// Forgiving-base64 (`atob`) tail starting from a 4-sextet aligned position (`i`, `o`).
    ///
    /// # Safety
    /// `i <= len`, `src[..len]` readable, `dst` has room for `base64_decoded_max_len(len)` bytes,
    /// and `o == (already_decoded_sextets / 4) * 3` with `already_decoded_sextets % 4 == 0`.
    pub(super) unsafe fn base64_decode_forgiving_tail(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        mut i: usize,
        mut o: usize,
    ) -> Result<usize, Base64Error> {
        // Fast scalar 4-byte loop before hitting whitespace / `=` / invalid / end.
        while i + 4 <= len {
            // SAFETY: `i + 4 <= len`.
            let (v0, v1, v2, v3) = unsafe {
                (
                    B64_FORGIVING_TABLE[usize::from(*src.add(i))],
                    B64_FORGIVING_TABLE[usize::from(*src.add(i + 1))],
                    B64_FORGIVING_TABLE[usize::from(*src.add(i + 2))],
                    B64_FORGIVING_TABLE[usize::from(*src.add(i + 3))],
                )
            };
            if (v0 | v1 | v2 | v3) >= 64 {
                break;
            }
            let word = (u32::from(v0) << 18)
                | (u32::from(v1) << 12)
                | (u32::from(v2) << 6)
                | u32::from(v3);
            // SAFETY: `o + 3 <= base64_decoded_max_len(len)`.
            unsafe {
                *dst.add(o) = (word >> 16) as u8;
                *dst.add(o + 1) = (word >> 8) as u8;
                *dst.add(o + 2) = word as u8;
            }
            i += 4;
            o += 3;
        }
        let mut acc = 0u32;
        let mut count = 0u32; // 0..4 sextets buffered in `acc`
        let mut pad = 0usize;
        while i < len {
            // SAFETY: `i < len`.
            let b = unsafe { *src.add(i) };
            i += 1;
            let v = B64_FORGIVING_TABLE[usize::from(b)];
            if v < 64 {
                if pad > 0 {
                    return Err(Base64Error::Char);
                }
                acc = (acc << 6) | u32::from(v);
                count += 1;
                if count == 4 {
                    // SAFETY: every 4 valid data chars fit within `base64_decoded_max_len(len)`.
                    unsafe {
                        *dst.add(o) = (acc >> 16) as u8;
                        *dst.add(o + 1) = (acc >> 8) as u8;
                        *dst.add(o + 2) = acc as u8;
                    }
                    o += 3;
                    acc = 0;
                    count = 0;
                }
            } else if v == B64_WS {
                continue;
            } else if v == B64_PAD {
                pad += 1;
            } else {
                return Err(Base64Error::Char);
            }
        }
        // SAFETY: `dst` has room for up to 2 trailing bytes at `o`.
        unsafe { finish_forgiving(dst, o, acc, count, pad) }
    }

    /// # Safety
    /// `dst` has room for `base64_decoded_max_len(src.len())` bytes.
    pub(super) unsafe fn base64_decode_forgiving_utf16_raw(
        src: &[u16],
        dst: *mut u8,
    ) -> Result<usize, Base64Error> {
        let mut o = 0usize;
        let mut acc = 0u32;
        let mut count = 0u32;
        let mut pad = 0usize;
        for &u in src {
            if u >= 128 {
                return Err(Base64Error::Char);
            }
            let v = B64_FORGIVING_TABLE[usize::from(u as u8)];
            if v < 64 {
                if pad > 0 {
                    return Err(Base64Error::Char);
                }
                acc = (acc << 6) | u32::from(v);
                count += 1;
                if count == 4 {
                    // SAFETY: every 4 valid chars write 3 bytes within max decoded len.
                    unsafe {
                        *dst.add(o) = (acc >> 16) as u8;
                        *dst.add(o + 1) = (acc >> 8) as u8;
                        *dst.add(o + 2) = acc as u8;
                    }
                    o += 3;
                    acc = 0;
                    count = 0;
                }
            } else if v == B64_WS {
                continue;
            } else if v == B64_PAD {
                pad += 1;
            } else {
                return Err(Base64Error::Char);
            }
        }
        // SAFETY: `dst` has room for trailing 0..=2 bytes.
        unsafe { finish_forgiving(dst, o, acc, count, pad) }
    }

    /// # Safety
    /// `dst` has room for up to 2 trailing bytes at `o`.
    #[inline]
    unsafe fn finish_forgiving(
        dst: *mut u8,
        mut o: usize,
        acc: u32,
        count: u32,
        pad: usize,
    ) -> Result<usize, Base64Error> {
        if pad > 2 {
            return Err(Base64Error::Char);
        }
        if count == 1 {
            return Err(Base64Error::Remainder);
        }
        if pad > 0 && !(usize::try_from(count).unwrap_or(0) + pad).is_multiple_of(4) {
            return Err(Base64Error::Char);
        }
        if count == 2 {
            // SAFETY: 2 sextets -> 1 byte within max decoded length.
            unsafe { *dst.add(o) = (acc >> 4) as u8 };
            o += 1;
        } else if count == 3 {
            // SAFETY: 3 sextets -> 2 bytes within max decoded length.
            unsafe {
                *dst.add(o) = (acc >> 10) as u8;
                *dst.add(o + 1) = (acc >> 2) as u8;
            }
            o += 2;
        }
        Ok(o)
    }

    /// Node `Buffer.from(..., 'base64'|'base64url')` tail starting at `(i, o)`.
    ///
    /// # Safety
    /// `i <= len`, `o <= room`, `src[..len]` readable, `dst[..room]` writable.
    pub(super) unsafe fn base64_decode_node_tail(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        room: usize,
        mut i: usize,
        mut o: usize,
    ) -> usize {
        while i + 4 <= len && o + 3 <= room {
            // SAFETY: `i + 4 <= len`.
            let (v0, v1, v2, v3) = unsafe {
                (
                    B64_NODE_TABLE[usize::from(*src.add(i))],
                    B64_NODE_TABLE[usize::from(*src.add(i + 1))],
                    B64_NODE_TABLE[usize::from(*src.add(i + 2))],
                    B64_NODE_TABLE[usize::from(*src.add(i + 3))],
                )
            };
            if (v0 | v1 | v2 | v3) >= 64 {
                break;
            }
            let word = (u32::from(v0) << 18)
                | (u32::from(v1) << 12)
                | (u32::from(v2) << 6)
                | u32::from(v3);
            // SAFETY: `o + 3 <= room`.
            unsafe {
                *dst.add(o) = (word >> 16) as u8;
                *dst.add(o + 1) = (word >> 8) as u8;
                *dst.add(o + 2) = word as u8;
            }
            i += 4;
            o += 3;
        }
        let mut word = 0u32;
        let mut bits = 0u32;
        while i < len {
            // SAFETY: `i < len`.
            let b = unsafe { *src.add(i) };
            i += 1;
            if b == b'=' {
                break;
            }
            let v = B64_NODE_TABLE[usize::from(b)];
            if v == B64_NONE {
                continue;
            }
            word = ((word << 6) | u32::from(v)) & 0xFFFF;
            bits += 6;
            if bits >= 8 {
                if o == room {
                    break;
                }
                bits -= 8;
                // SAFETY: `o < room`.
                unsafe { *dst.add(o) = (word >> bits) as u8 };
                o += 1;
            }
        }
        o
    }

    /// # Safety
    /// `src` valid for `len` reads; `dst` valid for `len * 2` writes.
    #[inline]
    pub(super) unsafe fn hex_encode_raw(src: *const u8, len: usize, dst: *mut u8) {
        // SAFETY: `i = 0` with full buffers.
        unsafe { hex_encode_tail(src, len, dst, 0) };
    }

    /// # Safety
    /// `i <= len`, `src[..len]` readable, `dst[..len * 2]` writable.
    #[inline]
    pub(super) unsafe fn hex_encode_tail(src: *const u8, len: usize, dst: *mut u8, mut i: usize) {
        while i < len {
            // SAFETY: `i < len`, `2 * i + 1 < 2 * len`.
            unsafe {
                let b = usize::from(*src.add(i));
                *dst.add(i * 2) = HEX_LOWER[b >> 4];
                *dst.add(i * 2 + 1) = HEX_LOWER[b & 0x0F];
            }
            i += 1;
        }
    }

    /// # Safety
    /// `src` valid for `pairs * 2` reads; `dst` valid for `pairs` writes.
    #[inline]
    pub(super) unsafe fn hex_decode_raw(src: *const u8, dst: *mut u8, pairs: usize) -> usize {
        // SAFETY: `i = 0` with full buffers.
        unsafe { hex_decode_tail(src, dst, pairs, 0) }
    }

    /// # Safety
    /// `i <= pairs`, `src[..pairs * 2]` readable, `dst[..pairs]` writable.
    #[inline]
    pub(super) unsafe fn hex_decode_tail(
        src: *const u8,
        dst: *mut u8,
        pairs: usize,
        mut i: usize,
    ) -> usize {
        while i < pairs {
            // SAFETY: `2 * i + 1 < 2 * pairs` and `i < pairs`.
            unsafe {
                let hi = HEX_TABLE[usize::from(*src.add(i * 2))];
                let lo = HEX_TABLE[usize::from(*src.add(i * 2 + 1))];
                if (hi | lo) > 15 {
                    break;
                }
                *dst.add(i) = (hi << 4) | lo;
            }
            i += 1;
        }
        i
    }
}

// ---- x86-64 (AVX-512 / AVX2 / SSSE3 / SSE2) implementations ------------------------------------

#[cfg(target_arch = "x86_64")]
mod x86 {
    use core::arch::x86_64::{
        __m128i, __m256i, __m512i, _mm_add_epi8, _mm_alignr_epi8, _mm_and_si128, _mm_cmpeq_epi8,
        _mm_cmpeq_epi16, _mm_cmpgt_epi8, _mm_cvtsi128_si32, _mm_extract_epi32, _mm_loadu_si128,
        _mm_madd_epi16, _mm_maddubs_epi16, _mm_min_epu8, _mm_movemask_epi8, _mm_mulhi_epu16,
        _mm_mullo_epi16, _mm_or_si128, _mm_packus_epi16, _mm_set_epi64x, _mm_set1_epi8,
        _mm_set1_epi16, _mm_set1_epi32, _mm_setr_epi8, _mm_setzero_si128, _mm_shuffle_epi8,
        _mm_slli_epi16, _mm_srli_epi16, _mm_srli_epi32, _mm_srli_si128, _mm_storel_epi64,
        _mm_storeu_si128, _mm_sub_epi8, _mm_subs_epu8, _mm_unpackhi_epi8, _mm_unpacklo_epi8,
        _mm_xor_si128, _mm256_add_epi8, _mm256_alignr_epi8, _mm256_and_si256, _mm256_blendv_epi8,
        _mm256_broadcastsi128_si256, _mm256_castsi128_si256, _mm256_castsi256_si128,
        _mm256_cmpeq_epi8, _mm256_cmpeq_epi16, _mm256_cmpgt_epi8, _mm256_cvtepu8_epi16,
        _mm256_extracti128_si256, _mm256_inserti128_si256, _mm256_loadu_si256, _mm256_madd_epi16,
        _mm256_maddubs_epi16, _mm256_min_epu8, _mm256_movemask_epi8, _mm256_mulhi_epu16,
        _mm256_mullo_epi16, _mm256_or_si256, _mm256_packus_epi16, _mm256_permute2x128_si256,
        _mm256_permute4x64_epi64, _mm256_permutevar8x32_epi32, _mm256_set1_epi8, _mm256_set1_epi16,
        _mm256_set1_epi32, _mm256_setr_epi8, _mm256_setr_epi32, _mm256_setzero_si256,
        _mm256_shuffle_epi8, _mm256_slli_epi16, _mm256_srli_epi16, _mm256_srli_epi32,
        _mm256_storeu_si256, _mm256_sub_epi8, _mm256_subs_epu8, _mm256_testz_si256,
        _mm256_unpackhi_epi8, _mm256_unpacklo_epi8, _mm256_xor_si256, _mm512_alignr_epi8,
        _mm512_alignr_epi32, _mm512_and_si512, _mm512_broadcast_i32x4, _mm512_loadu_si512,
        _mm512_madd_epi16, _mm512_maddubs_epi16, _mm512_mask_storeu_epi8, _mm512_maskz_mov_epi8,
        _mm512_movepi8_mask, _mm512_multishift_epi64_epi8, _mm512_or_si512,
        _mm512_permutex2var_epi8, _mm512_permutexvar_epi8, _mm512_set1_epi8, _mm512_set1_epi32,
        _mm512_setzero_si512, _mm512_shuffle_epi8, _mm512_srli_epi16, _mm512_storeu_si512,
        _mm512_subs_epu8, _mm512_test_epi8_mask, _mm512_xor_si512,
    };

    /// 16 Latin-1 chars at `src` to UTF-8 at `dst`: the number of the bytes.
    ///
    /// # Safety
    /// SSSE3 is there; `src` is valid for 16 reads, `dst` for 32 writes.
    #[inline]
    #[target_feature(enable = "ssse3")]
    unsafe fn latin1_step(src: *const u8, dst: *mut u8) -> usize {
        // SAFETY: each load is inside of the 16 bytes. Of the stores the i-th (8 bytes, 4 chars) starts at `8 * i`
        // or before, because 4 chars have 8 bytes at most.
        unsafe {
            let v = _mm_loadu_si128(src.cast());
            let mask = _mm_movemask_epi8(v) as usize;
            if mask == 0 {
                _mm_storeu_si128(dst.cast(), v);
                return 16;
            }
            let high = _mm_cmpgt_epi8(_mm_setzero_si128(), v);
            let c0 = _mm_set1_epi8(0xC0_u8.cast_signed());
            // (C2 for 80..BF, C3 for C0..FF)
            let lead = _mm_sub_epi8(
                _mm_set1_epi8(0xC2_u8.cast_signed()),
                _mm_cmpeq_epi8(_mm_and_si128(v, c0), c0),
            );
            let ascii = _mm_and_si128(_mm_cmpgt_epi8(v, _mm_set1_epi8(-1)), v);
            let first = _mm_or_si128(ascii, _mm_and_si128(high, lead));
            let second = _mm_and_si128(v, _mm_set1_epi8(0xBF_u8.cast_signed()));
            let halves = [
                _mm_unpacklo_epi8(first, second),
                _mm_unpackhi_epi8(first, second),
            ];
            if mask == 0xFFFF {
                _mm_storeu_si128(dst.cast(), halves[0]);
                _mm_storeu_si128(dst.add(16).cast(), halves[1]);
                return 32;
            }
            let mut at = 0;
            for (i, half) in halves.into_iter().enumerate() {
                let (a, b) = (mask >> (8 * i) & 15, mask >> (8 * i + 4) & 15);
                let keep = _mm_set_epi64x(
                    (super::LATIN1_KEEP[b] | 0x0808_0808_0808_0808).cast_signed(),
                    super::LATIN1_KEEP[a].cast_signed(),
                );
                let kept = _mm_shuffle_epi8(half, keep);
                _mm_storel_epi64(dst.add(at).cast(), kept);
                at += 4 + a.count_ones() as usize;
                _mm_storel_epi64(dst.add(at).cast(), _mm_srli_si128::<8>(kept));
                at += 4 + b.count_ones() as usize;
            }
            at
        }
    }

    /// # Safety
    /// SSSE3 is there; `src` is valid for `len` reads, `dst` for `len * 2` writes.
    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn latin1_to_utf8_ssse3(src: *const u8, len: usize, dst: *mut u8) -> usize {
        let (mut i, mut at) = (0, 0);
        // SAFETY: `at <= 2 * i`, so 16 chars more fit.
        unsafe {
            while len - i >= 16 {
                at += latin1_step(src.add(i), dst.add(at));
                i += 16;
            }
            at + scalar::latin1_to_utf8_raw(src.add(i), len - i, dst.add(at))
        }
    }

    /// # Safety
    /// AVX2 is there; `src` is valid for `len` reads, `dst` for `len * 2` writes.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn latin1_to_utf8_avx2(src: *const u8, len: usize, dst: *mut u8) -> usize {
        let (mut i, mut at) = (0, 0);
        // SAFETY: `at <= 2 * i`, so 32 chars more fit; SSSE3 is a part of AVX2.
        unsafe {
            while len - i >= 32 {
                let v = _mm256_loadu_si256(src.add(i).cast());
                match _mm256_movemask_epi8(v) {
                    0 => {
                        _mm256_storeu_si256(dst.add(at).cast(), v);
                        at += 32;
                    }
                    -1 => {
                        let c0 = _mm256_set1_epi8(0xC0_u8.cast_signed());
                        let lead = _mm256_sub_epi8(
                            _mm256_set1_epi8(0xC2_u8.cast_signed()),
                            _mm256_cmpeq_epi8(_mm256_and_si256(v, c0), c0),
                        );
                        let second = _mm256_and_si256(v, _mm256_set1_epi8(0xBF_u8.cast_signed()));
                        let a = _mm256_unpacklo_epi8(lead, second);
                        let b = _mm256_unpackhi_epi8(lead, second);
                        let to = dst.add(at);
                        _mm256_storeu_si256(to.cast(), _mm256_permute2x128_si256::<0x20>(a, b));
                        _mm256_storeu_si256(
                            to.add(32).cast(),
                            _mm256_permute2x128_si256::<0x31>(a, b),
                        );
                        at += 64;
                    }
                    _ => {
                        at += latin1_step(src.add(i), dst.add(at));
                        at += latin1_step(src.add(i + 16), dst.add(at));
                    }
                }
                i += 32;
            }
            at + latin1_to_utf8_ssse3(src.add(i), len - i, dst.add(at))
        }
    }

    use super::scalar;
    use super::utf8_lut::{BYTE_1_HIGH, BYTE_1_LOW, BYTE_2_HIGH, CONT_BIT};
    use super::{BASE64_STD, BASE64_URL, Base64Error, HEX_LOWER, Utf8DecodeStatus};

    #[inline]
    #[target_feature(enable = "sse2")]
    fn load128_table(t: &[u8; 16]) -> __m128i {
        // SAFETY: `t` is a 16-byte array; `loadu` has no alignment requirement.
        unsafe { _mm_loadu_si128(t.as_ptr().cast::<__m128i>()) }
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn load256_dup128(t: &[u8; 16]) -> __m256i {
        // SAFETY: `t` is a 16-byte array; `loadu` has no alignment requirement.
        let v = unsafe { _mm_loadu_si128(t.as_ptr().cast::<__m128i>()) };
        _mm256_broadcastsi128_si256(v)
    }

    #[inline]
    #[target_feature(enable = "avx512f,avx512bw,avx512vl")]
    fn load512_dup128(t: &[u8; 16]) -> __m512i {
        // SAFETY: `t` is a 16-byte array; `loadu` has no alignment requirement.
        let v = unsafe { _mm_loadu_si128(t.as_ptr().cast::<__m128i>()) };
        _mm512_broadcast_i32x4(v)
    }

    // ---- is_ascii ------------------------------------------------------------------------------

    #[target_feature(enable = "avx512f,avx512bw,avx512vl")]
    pub(super) unsafe fn is_ascii_avx512(bytes: &[u8]) -> bool {
        let len = bytes.len();
        let ptr = bytes.as_ptr();
        if len >= 64 {
            let mut i = 0;
            while i + 256 <= len {
                // SAFETY: `i + 256 <= len`.
                let acc = unsafe {
                    let v0 = _mm512_loadu_si512(ptr.add(i).cast::<__m512i>());
                    let v1 = _mm512_loadu_si512(ptr.add(i + 64).cast::<__m512i>());
                    let v2 = _mm512_loadu_si512(ptr.add(i + 128).cast::<__m512i>());
                    let v3 = _mm512_loadu_si512(ptr.add(i + 192).cast::<__m512i>());
                    _mm512_or_si512(_mm512_or_si512(v0, v1), _mm512_or_si512(v2, v3))
                };
                if _mm512_movepi8_mask(acc) != 0 {
                    return false;
                }
                i += 256;
            }
            while i + 64 <= len {
                // SAFETY: `i + 64 <= len`.
                let v = unsafe { _mm512_loadu_si512(ptr.add(i).cast::<__m512i>()) };
                if _mm512_movepi8_mask(v) != 0 {
                    return false;
                }
                i += 64;
            }
            // SAFETY: `len >= 64`, overlapping last 64 bytes.
            let tail = unsafe { _mm512_loadu_si512(ptr.add(len - 64).cast::<__m512i>()) };
            return _mm512_movepi8_mask(tail) == 0;
        }
        // SAFETY: AVX2 is available whenever HAS_AVX512BW is set.
        unsafe { is_ascii_avx2(bytes) }
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn is_ascii_avx2(bytes: &[u8]) -> bool {
        let len = bytes.len();
        let ptr = bytes.as_ptr();
        if len >= 32 {
            let mut i = 0;
            while i + 128 <= len {
                // SAFETY: `i + 128 <= len`.
                let acc = unsafe {
                    let v0 = _mm256_loadu_si256(ptr.add(i).cast::<__m256i>());
                    let v1 = _mm256_loadu_si256(ptr.add(i + 32).cast::<__m256i>());
                    let v2 = _mm256_loadu_si256(ptr.add(i + 64).cast::<__m256i>());
                    let v3 = _mm256_loadu_si256(ptr.add(i + 96).cast::<__m256i>());
                    _mm256_or_si256(_mm256_or_si256(v0, v1), _mm256_or_si256(v2, v3))
                };
                if _mm256_movemask_epi8(acc) != 0 {
                    return false;
                }
                i += 128;
            }
            while i + 32 <= len {
                // SAFETY: `i + 32 <= len`.
                let v = unsafe { _mm256_loadu_si256(ptr.add(i).cast::<__m256i>()) };
                if _mm256_movemask_epi8(v) != 0 {
                    return false;
                }
                i += 32;
            }
            // SAFETY: `len >= 32`, overlapping last 32 bytes.
            let tail = unsafe { _mm256_loadu_si256(ptr.add(len - 32).cast::<__m256i>()) };
            return _mm256_movemask_epi8(tail) == 0;
        }
        // SAFETY: SSE2 is available whenever AVX2 is.
        unsafe { is_ascii_sse2(bytes) }
    }

    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn is_ascii_sse2(bytes: &[u8]) -> bool {
        let len = bytes.len();
        let ptr = bytes.as_ptr();
        if len >= 16 {
            let mut i = 0;
            while i + 64 <= len {
                // SAFETY: `i + 64 <= len`.
                let acc = unsafe {
                    let v0 = _mm_loadu_si128(ptr.add(i).cast::<__m128i>());
                    let v1 = _mm_loadu_si128(ptr.add(i + 16).cast::<__m128i>());
                    let v2 = _mm_loadu_si128(ptr.add(i + 32).cast::<__m128i>());
                    let v3 = _mm_loadu_si128(ptr.add(i + 48).cast::<__m128i>());
                    _mm_or_si128(_mm_or_si128(v0, v1), _mm_or_si128(v2, v3))
                };
                if _mm_movemask_epi8(acc) != 0 {
                    return false;
                }
                i += 64;
            }
            while i + 16 <= len {
                // SAFETY: `i + 16 <= len`.
                let v = unsafe { _mm_loadu_si128(ptr.add(i).cast::<__m128i>()) };
                if _mm_movemask_epi8(v) != 0 {
                    return false;
                }
                i += 16;
            }
            // SAFETY: `len >= 16`.
            let tail = unsafe { _mm_loadu_si128(ptr.add(len - 16).cast::<__m128i>()) };
            return _mm_movemask_epi8(tail) == 0;
        }
        if len >= 8 {
            // SAFETY: `len >= 8`.
            let (a, b) = unsafe {
                (
                    ptr.cast::<u64>().read_unaligned(),
                    ptr.add(len - 8).cast::<u64>().read_unaligned(),
                )
            };
            return (a | b) & 0x8080_8080_8080_8080 == 0;
        }
        scalar::is_ascii(bytes)
    }

    // ---- copy_if_ascii -------------------------------------------------------------------------

    #[target_feature(enable = "avx512f,avx512bw,avx512vl")]
    pub(super) unsafe fn copy_if_ascii_avx512(src: &[u8], dst: &mut [u8]) -> usize {
        // SAFETY: caller ensures non-overlapping slices of matching length.
        unsafe {
            copy_if_ascii_avx512_raw(src.as_ptr(), dst.as_mut_ptr(), src.len().min(dst.len()))
        }
    }

    #[target_feature(enable = "avx512f,avx512bw,avx512vl")]
    pub(super) unsafe fn copy_if_ascii_avx512_raw(
        src: *const u8,
        dst: *mut u8,
        len: usize,
    ) -> usize {
        let mut i = 0;
        // Quick first-64B check so mixed text with early non-ASCII exits immediately.
        if len >= 64 {
            // SAFETY: `len >= 64`.
            let first = unsafe { _mm512_loadu_si512(src.cast::<__m512i>()) };
            let m = _mm512_movepi8_mask(first);
            if m != 0 {
                let prefix = m.trailing_zeros() as usize;
                // SAFETY: `prefix < 64 <= len`.
                unsafe { core::ptr::copy_nonoverlapping(src, dst, prefix) };
                return prefix;
            }
            // SAFETY: `len >= 64`.
            unsafe { _mm512_storeu_si512(dst.cast::<__m512i>(), first) };
            i = 64;
            // Streaming 512B speculative copy + 4-accumulator OR-tree (1 mask check per 512B).
            // On non-ASCII we break without advancing `i` so the 64B loop finds the exact index
            // (caller permits overwrites in `dst[copied..len]`).
            while i + 512 <= len {
                // SAFETY: `i + 512 <= len`; `src` and `dst` valid for `len` bytes.
                let acc = unsafe {
                    let v0 = _mm512_loadu_si512(src.add(i).cast::<__m512i>());
                    let v1 = _mm512_loadu_si512(src.add(i + 64).cast::<__m512i>());
                    let v2 = _mm512_loadu_si512(src.add(i + 128).cast::<__m512i>());
                    let v3 = _mm512_loadu_si512(src.add(i + 192).cast::<__m512i>());
                    _mm512_storeu_si512(dst.add(i).cast::<__m512i>(), v0);
                    _mm512_storeu_si512(dst.add(i + 64).cast::<__m512i>(), v1);
                    _mm512_storeu_si512(dst.add(i + 128).cast::<__m512i>(), v2);
                    _mm512_storeu_si512(dst.add(i + 192).cast::<__m512i>(), v3);
                    let v4 = _mm512_loadu_si512(src.add(i + 256).cast::<__m512i>());
                    let v5 = _mm512_loadu_si512(src.add(i + 320).cast::<__m512i>());
                    let v6 = _mm512_loadu_si512(src.add(i + 384).cast::<__m512i>());
                    let v7 = _mm512_loadu_si512(src.add(i + 448).cast::<__m512i>());
                    _mm512_storeu_si512(dst.add(i + 256).cast::<__m512i>(), v4);
                    _mm512_storeu_si512(dst.add(i + 320).cast::<__m512i>(), v5);
                    _mm512_storeu_si512(dst.add(i + 384).cast::<__m512i>(), v6);
                    _mm512_storeu_si512(dst.add(i + 448).cast::<__m512i>(), v7);
                    let a0 = _mm512_or_si512(v0, v4);
                    let a1 = _mm512_or_si512(v1, v5);
                    let a2 = _mm512_or_si512(v2, v6);
                    let a3 = _mm512_or_si512(v3, v7);
                    _mm512_or_si512(_mm512_or_si512(a0, a1), _mm512_or_si512(a2, a3))
                };
                if _mm512_movepi8_mask(acc) != 0 {
                    break;
                }
                i += 512;
            }
        }
        while i + 64 <= len {
            // SAFETY: `i + 64 <= len`.
            let v = unsafe { _mm512_loadu_si512(src.add(i).cast::<__m512i>()) };
            let m = _mm512_movepi8_mask(v);
            if m != 0 {
                let prefix = m.trailing_zeros() as usize;
                // SAFETY: `i + prefix < len`.
                unsafe { core::ptr::copy_nonoverlapping(src.add(i), dst.add(i), prefix) };
                return i + prefix;
            }
            // SAFETY: `i + 64 <= len`.
            unsafe { _mm512_storeu_si512(dst.add(i).cast::<__m512i>(), v) };
            i += 64;
        }
        // SAFETY: remaining `len - i` bytes valid; AVX2 available whenever HAS_AVX512BW is set.
        i + unsafe { copy_if_ascii_avx2_raw(src.add(i), dst.add(i), len - i) }
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn copy_if_ascii_avx2(src: &[u8], dst: &mut [u8]) -> usize {
        // SAFETY: caller ensures non-overlapping slices of matching length.
        unsafe { copy_if_ascii_avx2_raw(src.as_ptr(), dst.as_mut_ptr(), src.len().min(dst.len())) }
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn copy_if_ascii_avx2_raw(src: *const u8, dst: *mut u8, len: usize) -> usize {
        let mut i = 0;
        while i + 64 <= len {
            // SAFETY: `i + 64 <= len`.
            let (v0, v1) = unsafe {
                (
                    _mm256_loadu_si256(src.add(i).cast::<__m256i>()),
                    _mm256_loadu_si256(src.add(i + 32).cast::<__m256i>()),
                )
            };
            if _mm256_movemask_epi8(_mm256_or_si256(v0, v1)) != 0 {
                break;
            }
            // SAFETY: `i + 64 <= len`.
            unsafe {
                _mm256_storeu_si256(dst.add(i).cast::<__m256i>(), v0);
                _mm256_storeu_si256(dst.add(i + 32).cast::<__m256i>(), v1);
            }
            i += 64;
        }
        while i + 32 <= len {
            // SAFETY: `i + 32 <= len`.
            let v = unsafe { _mm256_loadu_si256(src.add(i).cast::<__m256i>()) };
            let m = _mm256_movemask_epi8(v) as u32;
            if m != 0 {
                let prefix = m.trailing_zeros() as usize;
                // SAFETY: `i + prefix < len`.
                unsafe { core::ptr::copy_nonoverlapping(src.add(i), dst.add(i), prefix) };
                return i + prefix;
            }
            // SAFETY: `i + 32 <= len`.
            unsafe { _mm256_storeu_si256(dst.add(i).cast::<__m256i>(), v) };
            i += 32;
        }
        // SAFETY: remaining `len - i` bytes valid.
        i + unsafe { copy_if_ascii_sse2_raw(src.add(i), dst.add(i), len - i) }
    }

    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn copy_if_ascii_sse2(src: &[u8], dst: &mut [u8]) -> usize {
        // SAFETY: caller ensures non-overlapping slices of matching length.
        unsafe { copy_if_ascii_sse2_raw(src.as_ptr(), dst.as_mut_ptr(), src.len().min(dst.len())) }
    }

    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn copy_if_ascii_sse2_raw(src: *const u8, dst: *mut u8, len: usize) -> usize {
        let mut i = 0;
        while i + 16 <= len {
            // SAFETY: `i + 16 <= len`.
            let v = unsafe { _mm_loadu_si128(src.add(i).cast::<__m128i>()) };
            let m = _mm_movemask_epi8(v) as u32;
            if m != 0 {
                let prefix = m.trailing_zeros() as usize;
                // SAFETY: `i + prefix < len`.
                unsafe { core::ptr::copy_nonoverlapping(src.add(i), dst.add(i), prefix) };
                return i + prefix;
            }
            // SAFETY: `i + 16 <= len`.
            unsafe { _mm_storeu_si128(dst.add(i).cast::<__m128i>(), v) };
            i += 16;
        }
        // SAFETY: remaining `len - i` bytes valid.
        i + unsafe { scalar::copy_if_ascii_raw(src.add(i), dst.add(i), len - i) }
    }

    // ---- is_utf8 (Keiser-Lemire) ---------------------------------------------------------------

    static MAX_INCOMPLETE_64: [u8; 64] = {
        let mut t = [0xFFu8; 64];
        t[61] = 0xEF;
        t[62] = 0xDF;
        t[63] = 0xBF;
        t
    };

    #[inline]
    #[target_feature(enable = "avx512f,avx512bw,avx512vl")]
    fn utf8_check_block_avx512(
        prev: __m512i,
        curr: __m512i,
        b1_hi: __m512i,
        b1_lo: __m512i,
        b2_hi: __m512i,
    ) -> __m512i {
        let prev_lane = _mm512_alignr_epi32::<12>(curr, prev);
        let prev1 = _mm512_alignr_epi8::<15>(curr, prev_lane);
        let prev2 = _mm512_alignr_epi8::<14>(curr, prev_lane);
        let prev3 = _mm512_alignr_epi8::<13>(curr, prev_lane);

        let nib = _mm512_set1_epi8(0x0F);
        let p1_hi = _mm512_and_si512(_mm512_srli_epi16::<4>(prev1), nib);
        let p1_lo = _mm512_and_si512(prev1, nib);
        let c_hi = _mm512_and_si512(_mm512_srli_epi16::<4>(curr), nib);

        let t1 = _mm512_shuffle_epi8(b1_hi, p1_hi);
        let t2 = _mm512_shuffle_epi8(b1_lo, p1_lo);
        let t3 = _mm512_shuffle_epi8(b2_hi, c_hi);
        let sc = _mm512_and_si512(_mm512_and_si512(t1, t2), t3);

        let is_2 = _mm512_subs_epu8(prev2, _mm512_set1_epi8(0xDFu8 as i8));
        let is_3 = _mm512_subs_epu8(prev3, _mm512_set1_epi8(0xEFu8 as i8));
        let is_23 = _mm512_or_si512(is_2, is_3);
        let m23 = _mm512_test_epi8_mask(is_23, is_23);
        let must23 = _mm512_maskz_mov_epi8(m23, _mm512_set1_epi8(CONT_BIT as i8));
        _mm512_xor_si512(sc, must23)
    }

    #[target_feature(enable = "avx512f,avx512bw,avx512vl")]
    pub(super) unsafe fn is_utf8_avx512(bytes: &[u8]) -> bool {
        let len = bytes.len();
        if len < 64 {
            // SAFETY: AVX2 is available whenever HAS_AVX512BW is set.
            return unsafe { is_utf8_avx2(bytes) };
        }
        let ptr = bytes.as_ptr();
        let b1_hi = load512_dup128(&BYTE_1_HIGH);
        let b1_lo = load512_dup128(&BYTE_1_LOW);
        let b2_hi = load512_dup128(&BYTE_2_HIGH);
        // SAFETY: `MAX_INCOMPLETE_64` is a 64-byte static array.
        let inc_mask = unsafe { _mm512_loadu_si512(MAX_INCOMPLETE_64.as_ptr().cast::<__m512i>()) };
        let mut prev = _mm512_setzero_si512();
        let mut error = _mm512_setzero_si512();
        let mut i = 0;

        while i + 128 <= len {
            // SAFETY: `i + 128 <= len`.
            let (c0, c1) = unsafe {
                (
                    _mm512_loadu_si512(ptr.add(i).cast::<__m512i>()),
                    _mm512_loadu_si512(ptr.add(i + 64).cast::<__m512i>()),
                )
            };
            if _mm512_movepi8_mask(_mm512_or_si512(c0, c1)) == 0 {
                error = _mm512_or_si512(error, _mm512_subs_epu8(prev, inc_mask));
                if _mm512_test_epi8_mask(error, error) != 0 {
                    return false;
                }
                prev = c1;
                i += 128;
                // Tight pure-ASCII loop (256B/iter): `prev` is known all-ASCII.
                while i + 256 <= len {
                    // SAFETY: `i + 256 <= len`.
                    let acc = unsafe {
                        let a0 = _mm512_loadu_si512(ptr.add(i).cast::<__m512i>());
                        let a1 = _mm512_loadu_si512(ptr.add(i + 64).cast::<__m512i>());
                        let a2 = _mm512_loadu_si512(ptr.add(i + 128).cast::<__m512i>());
                        let a3 = _mm512_loadu_si512(ptr.add(i + 192).cast::<__m512i>());
                        _mm512_or_si512(_mm512_or_si512(a0, a1), _mm512_or_si512(a2, a3))
                    };
                    if _mm512_movepi8_mask(acc) != 0 {
                        break;
                    }
                    i += 256;
                }
                continue;
            }
            let e0 = utf8_check_block_avx512(prev, c0, b1_hi, b1_lo, b2_hi);
            let e1 = utf8_check_block_avx512(c0, c1, b1_hi, b1_lo, b2_hi);
            error = _mm512_or_si512(error, _mm512_or_si512(e0, e1));
            if (i & 4095) == 0 && _mm512_test_epi8_mask(error, error) != 0 {
                return false;
            }
            prev = c1;
            i += 128;
        }
        while i + 64 <= len {
            // SAFETY: `i + 64 <= len`.
            let c = unsafe { _mm512_loadu_si512(ptr.add(i).cast::<__m512i>()) };
            if _mm512_movepi8_mask(c) == 0 {
                error = _mm512_or_si512(error, _mm512_subs_epu8(prev, inc_mask));
            } else {
                error =
                    _mm512_or_si512(error, utf8_check_block_avx512(prev, c, b1_hi, b1_lo, b2_hi));
            }
            prev = c;
            i += 64;
        }
        let rem = len - i;
        if rem > 0 {
            let mut tail = [0u8; 64];
            // SAFETY: `rem < 64`, `i + rem == len`.
            unsafe { core::ptr::copy_nonoverlapping(ptr.add(i), tail.as_mut_ptr(), rem) };
            // SAFETY: `tail` is 64 bytes.
            let c = unsafe { _mm512_loadu_si512(tail.as_ptr().cast::<__m512i>()) };
            error = _mm512_or_si512(error, utf8_check_block_avx512(prev, c, b1_hi, b1_lo, b2_hi));
            prev = c;
        }
        error = _mm512_or_si512(error, _mm512_subs_epu8(prev, inc_mask));
        _mm512_test_epi8_mask(error, error) == 0
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn utf8_incomplete_avx2(v: __m256i) -> __m256i {
        let max_val = _mm256_setr_epi8(
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            0xEFu8 as i8,
            0xDFu8 as i8,
            0xBFu8 as i8,
        );
        _mm256_subs_epu8(v, max_val)
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn utf8_check_block_avx2(
        prev: __m256i,
        curr: __m256i,
        b1_hi: __m256i,
        b1_lo: __m256i,
        b2_hi: __m256i,
    ) -> __m256i {
        let prev_lane = _mm256_permute2x128_si256::<0x21>(prev, curr);
        let prev1 = _mm256_alignr_epi8::<15>(curr, prev_lane);
        let prev2 = _mm256_alignr_epi8::<14>(curr, prev_lane);
        let prev3 = _mm256_alignr_epi8::<13>(curr, prev_lane);

        let nib = _mm256_set1_epi8(0x0F);
        let p1_hi = _mm256_and_si256(_mm256_srli_epi16::<4>(prev1), nib);
        let p1_lo = _mm256_and_si256(prev1, nib);
        let c_hi = _mm256_and_si256(_mm256_srli_epi16::<4>(curr), nib);

        let t1 = _mm256_shuffle_epi8(b1_hi, p1_hi);
        let t2 = _mm256_shuffle_epi8(b1_lo, p1_lo);
        let t3 = _mm256_shuffle_epi8(b2_hi, c_hi);
        let sc = _mm256_and_si256(_mm256_and_si256(t1, t2), t3);

        let is_2 = _mm256_subs_epu8(prev2, _mm256_set1_epi8(0xDFu8 as i8));
        let is_3 = _mm256_subs_epu8(prev3, _mm256_set1_epi8(0xEFu8 as i8));
        let is_23 = _mm256_or_si256(is_2, is_3);
        let must23 = _mm256_and_si256(
            _mm256_cmpgt_epi8(is_23, _mm256_setzero_si256()),
            _mm256_set1_epi8(CONT_BIT as i8),
        );
        _mm256_xor_si256(sc, must23)
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn is_utf8_avx2(bytes: &[u8]) -> bool {
        let len = bytes.len();
        if len == 0 {
            return true;
        }
        let ptr = bytes.as_ptr();
        let b1_hi = load256_dup128(&BYTE_1_HIGH);
        let b1_lo = load256_dup128(&BYTE_1_LOW);
        let b2_hi = load256_dup128(&BYTE_2_HIGH);
        let mut prev = _mm256_setzero_si256();
        let mut error = _mm256_setzero_si256();
        let mut i = 0;

        while i + 64 <= len {
            // SAFETY: `i + 64 <= len`.
            let (c0, c1) = unsafe {
                (
                    _mm256_loadu_si256(ptr.add(i).cast::<__m256i>()),
                    _mm256_loadu_si256(ptr.add(i + 32).cast::<__m256i>()),
                )
            };
            if _mm256_movemask_epi8(_mm256_or_si256(c0, c1)) == 0 {
                error = _mm256_or_si256(error, utf8_incomplete_avx2(prev));
                if _mm256_testz_si256(error, error) == 0 {
                    return false;
                }
                prev = c1;
                i += 64;
                // Tight pure-ASCII loop (128B/iter): `prev` is known all-ASCII.
                while i + 128 <= len {
                    // SAFETY: `i + 128 <= len`.
                    let acc = unsafe {
                        let a0 = _mm256_loadu_si256(ptr.add(i).cast::<__m256i>());
                        let a1 = _mm256_loadu_si256(ptr.add(i + 32).cast::<__m256i>());
                        let a2 = _mm256_loadu_si256(ptr.add(i + 64).cast::<__m256i>());
                        let a3 = _mm256_loadu_si256(ptr.add(i + 96).cast::<__m256i>());
                        _mm256_or_si256(_mm256_or_si256(a0, a1), _mm256_or_si256(a2, a3))
                    };
                    if _mm256_movemask_epi8(acc) != 0 {
                        break;
                    }
                    i += 128;
                }
                continue;
            }
            let e0 = utf8_check_block_avx2(prev, c0, b1_hi, b1_lo, b2_hi);
            let e1 = utf8_check_block_avx2(c0, c1, b1_hi, b1_lo, b2_hi);
            error = _mm256_or_si256(error, _mm256_or_si256(e0, e1));
            if (i & 4095) == 0 && _mm256_testz_si256(error, error) == 0 {
                return false;
            }
            prev = c1;
            i += 64;
        }
        while i + 32 <= len {
            // SAFETY: `i + 32 <= len`.
            let c = unsafe { _mm256_loadu_si256(ptr.add(i).cast::<__m256i>()) };
            if _mm256_movemask_epi8(c) == 0 {
                error = _mm256_or_si256(error, utf8_incomplete_avx2(prev));
            } else {
                error = _mm256_or_si256(error, utf8_check_block_avx2(prev, c, b1_hi, b1_lo, b2_hi));
            }
            prev = c;
            i += 32;
        }
        let rem = len - i;
        if rem > 0 {
            let mut tail = [0u8; 32];
            // SAFETY: `rem < 32`, `i + rem == len`.
            unsafe { core::ptr::copy_nonoverlapping(ptr.add(i), tail.as_mut_ptr(), rem) };
            // SAFETY: `tail` is 32 bytes.
            let c = unsafe { _mm256_loadu_si256(tail.as_ptr().cast::<__m256i>()) };
            error = _mm256_or_si256(error, utf8_check_block_avx2(prev, c, b1_hi, b1_lo, b2_hi));
            prev = c;
        }
        error = _mm256_or_si256(error, utf8_incomplete_avx2(prev));
        _mm256_testz_si256(error, error) != 0
    }

    #[inline]
    #[target_feature(enable = "ssse3")]
    fn utf8_incomplete_ssse3(v: __m128i) -> __m128i {
        let max_val = _mm_setr_epi8(
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            -1,
            0xEFu8 as i8,
            0xDFu8 as i8,
            0xBFu8 as i8,
        );
        _mm_subs_epu8(v, max_val)
    }

    #[inline]
    #[target_feature(enable = "ssse3")]
    fn utf8_check_block_ssse3(
        prev: __m128i,
        curr: __m128i,
        b1_hi: __m128i,
        b1_lo: __m128i,
        b2_hi: __m128i,
    ) -> __m128i {
        let prev1 = _mm_alignr_epi8::<15>(curr, prev);
        let prev2 = _mm_alignr_epi8::<14>(curr, prev);
        let prev3 = _mm_alignr_epi8::<13>(curr, prev);

        let nib = _mm_set1_epi8(0x0F);
        let p1_hi = _mm_and_si128(_mm_srli_epi16::<4>(prev1), nib);
        let p1_lo = _mm_and_si128(prev1, nib);
        let c_hi = _mm_and_si128(_mm_srli_epi16::<4>(curr), nib);

        let t1 = _mm_shuffle_epi8(b1_hi, p1_hi);
        let t2 = _mm_shuffle_epi8(b1_lo, p1_lo);
        let t3 = _mm_shuffle_epi8(b2_hi, c_hi);
        let sc = _mm_and_si128(_mm_and_si128(t1, t2), t3);

        let is_2 = _mm_subs_epu8(prev2, _mm_set1_epi8(0xDFu8 as i8));
        let is_3 = _mm_subs_epu8(prev3, _mm_set1_epi8(0xEFu8 as i8));
        let is_23 = _mm_or_si128(is_2, is_3);
        let must23 = _mm_and_si128(
            _mm_cmpgt_epi8(is_23, _mm_setzero_si128()),
            _mm_set1_epi8(CONT_BIT as i8),
        );
        _mm_xor_si128(sc, must23)
    }

    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn is_utf8_ssse3(bytes: &[u8]) -> bool {
        let len = bytes.len();
        if len == 0 {
            return true;
        }
        let ptr = bytes.as_ptr();
        let b1_hi = load128_table(&BYTE_1_HIGH);
        let b1_lo = load128_table(&BYTE_1_LOW);
        let b2_hi = load128_table(&BYTE_2_HIGH);
        let mut prev = _mm_setzero_si128();
        let mut error = _mm_setzero_si128();
        let mut i = 0;

        while i + 32 <= len {
            // SAFETY: `i + 32 <= len`.
            let (c0, c1) = unsafe {
                (
                    _mm_loadu_si128(ptr.add(i).cast::<__m128i>()),
                    _mm_loadu_si128(ptr.add(i + 16).cast::<__m128i>()),
                )
            };
            if _mm_movemask_epi8(_mm_or_si128(c0, c1)) == 0 {
                error = _mm_or_si128(error, utf8_incomplete_ssse3(prev));
                if _mm_movemask_epi8(_mm_cmpeq_epi8(error, _mm_setzero_si128())) != 0xFFFF {
                    return false;
                }
                prev = c1;
                i += 32;
                continue;
            }
            let e0 = utf8_check_block_ssse3(prev, c0, b1_hi, b1_lo, b2_hi);
            let e1 = utf8_check_block_ssse3(c0, c1, b1_hi, b1_lo, b2_hi);
            error = _mm_or_si128(error, _mm_or_si128(e0, e1));
            if (i & 4095) == 0
                && _mm_movemask_epi8(_mm_cmpeq_epi8(error, _mm_setzero_si128())) != 0xFFFF
            {
                return false;
            }
            prev = c1;
            i += 32;
        }
        while i + 16 <= len {
            // SAFETY: `i + 16 <= len`.
            let c = unsafe { _mm_loadu_si128(ptr.add(i).cast::<__m128i>()) };
            if _mm_movemask_epi8(c) == 0 {
                error = _mm_or_si128(error, utf8_incomplete_ssse3(prev));
            } else {
                error = _mm_or_si128(error, utf8_check_block_ssse3(prev, c, b1_hi, b1_lo, b2_hi));
            }
            prev = c;
            i += 16;
        }
        let rem = len - i;
        if rem > 0 {
            let mut tail = [0u8; 16];
            // SAFETY: `rem < 16`, `i + rem == len`.
            unsafe { core::ptr::copy_nonoverlapping(ptr.add(i), tail.as_mut_ptr(), rem) };
            // SAFETY: `tail` is 16 bytes.
            let c = unsafe { _mm_loadu_si128(tail.as_ptr().cast::<__m128i>()) };
            error = _mm_or_si128(error, utf8_check_block_ssse3(prev, c, b1_hi, b1_lo, b2_hi));
            prev = c;
        }
        error = _mm_or_si128(error, utf8_incomplete_ssse3(prev));
        _mm_movemask_epi8(_mm_cmpeq_epi8(error, _mm_setzero_si128())) == 0xFFFF
    }

    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn is_utf8_sse2(bytes: &[u8]) -> bool {
        // Fast SSE2 ASCII check, then fallback to stdlib scalar UTF-8 validator.
        // SAFETY: SSE2 is enabled.
        if unsafe { is_ascii_sse2(bytes) } {
            return true;
        }
        scalar::is_utf8(bytes)
    }

    // ---- utf8_to_utf16 -------------------------------------------------------------------------

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn utf8_to_utf16_avx2(
        src: *const u8,
        len: usize,
        dst: *mut u16,
        fatal: bool,
        stream: bool,
    ) -> Utf8DecodeStatus {
        let mut i = 0usize;
        let mut o = 0usize;

        // 3-byte UTF-8 pattern masks (2 x 12 bytes = 8 CJK/BMP chars per iter).
        let mask3 = load256_dup128(&[
            0xF0, 0xC0, 0xC0, 0xF0, 0xC0, 0xC0, 0xF0, 0xC0, 0xC0, 0xF0, 0xC0, 0xC0, 0, 0, 0, 0,
        ]);
        let want3 = load256_dup128(&[
            0xE0, 0x80, 0x80, 0xE0, 0x80, 0x80, 0xE0, 0x80, 0x80, 0xE0, 0x80, 0x80, 0, 0, 0, 0,
        ]);
        let shuf3_b0 = load256_dup128(&[
            0x80, 0, 0x80, 3, 0x80, 6, 0x80, 9, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80,
        ]);
        let shuf3_b1 = load256_dup128(&[
            1, 0x80, 4, 0x80, 7, 0x80, 10, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80,
        ]);
        let shuf3_b2 = load256_dup128(&[
            2, 0x80, 5, 0x80, 8, 0x80, 11, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80,
        ]);
        let mask_3f = _mm256_set1_epi16(0x003F);
        let mask_f800 = _mm_set1_epi16(0xF800u16 as i16);
        let surr_d800 = _mm_set1_epi16(0xD800u16 as i16);
        let zero128 = _mm_setzero_si128();

        // 2-byte UTF-8 masks (32 bytes = 16 chars per iter).
        let mask2 = load256_dup128(&[
            0xE0, 0xC0, 0xE0, 0xC0, 0xE0, 0xC0, 0xE0, 0xC0, 0xE0, 0xC0, 0xE0, 0xC0, 0xE0, 0xC0,
            0xE0, 0xC0,
        ]);
        let want2 = load256_dup128(&[
            0xC0, 0x80, 0xC0, 0x80, 0xC0, 0x80, 0xC0, 0x80, 0xC0, 0x80, 0xC0, 0x80, 0xC0, 0x80,
            0xC0, 0x80,
        ]);
        let shuf2_b0 = load256_dup128(&[
            0, 0x80, 2, 0x80, 4, 0x80, 6, 0x80, 8, 0x80, 10, 0x80, 12, 0x80, 14, 0x80,
        ]);
        let shuf2_b1 = load256_dup128(&[
            1, 0x80, 3, 0x80, 5, 0x80, 7, 0x80, 9, 0x80, 11, 0x80, 13, 0x80, 15, 0x80,
        ]);
        let mask_1f = _mm256_set1_epi16(0x001F);
        let mask_ff80 = _mm256_set1_epi16(0xFF80u16 as i16);

        while i < len {
            // SAFETY: `i < len`.
            let b0 = unsafe { *src.add(i) };
            if b0 < 0x80 {
                while i + 32 <= len {
                    // SAFETY: `i + 32 <= len`.
                    let v = unsafe { _mm256_loadu_si256(src.add(i).cast::<__m256i>()) };
                    if _mm256_movemask_epi8(v) != 0 {
                        break;
                    }
                    let lo = _mm256_cvtepu8_epi16(_mm256_castsi256_si128(v));
                    let hi = _mm256_cvtepu8_epi16(_mm256_extracti128_si256::<1>(v));
                    // SAFETY: `o + 32 <= len` since `o <= i` and `i + 32 <= len`.
                    unsafe {
                        _mm256_storeu_si256(dst.add(o).cast::<__m256i>(), lo);
                        _mm256_storeu_si256(dst.add(o + 16).cast::<__m256i>(), hi);
                    }
                    i += 32;
                    o += 32;
                }
                if i < len {
                    // SAFETY: `i < len` and `o <= i`.
                    let b = unsafe { *src.add(i) };
                    if b < 0x80 {
                        // SAFETY: `o < len`.
                        unsafe { *dst.add(o) = u16::from(b) };
                        i += 1;
                        o += 1;
                    }
                }
                continue;
            }
            if (b0 & 0xF0) == 0xE0 && i + 28 <= len {
                while i + 28 <= len {
                    // SAFETY: `i + 28 <= len`, so both 16-byte loads at `i` and `i + 12` are in bounds.
                    let v = unsafe {
                        let lo = _mm_loadu_si128(src.add(i).cast::<__m128i>());
                        let hi = _mm_loadu_si128(src.add(i + 12).cast::<__m128i>());
                        _mm256_inserti128_si256::<1>(_mm256_castsi128_si256(lo), hi)
                    };
                    let eq = _mm256_cmpeq_epi8(_mm256_and_si256(v, mask3), want3);
                    if _mm256_movemask_epi8(eq) != -1 {
                        break;
                    }
                    let p0 = _mm256_slli_epi16::<4>(_mm256_shuffle_epi8(v, shuf3_b0));
                    let p1 = _mm256_slli_epi16::<6>(_mm256_and_si256(
                        _mm256_shuffle_epi8(v, shuf3_b1),
                        mask_3f,
                    ));
                    let p2 = _mm256_and_si256(_mm256_shuffle_epi8(v, shuf3_b2), mask_3f);
                    let cu = _mm256_or_si256(_mm256_or_si256(p0, p1), p2);
                    let packed = _mm256_castsi256_si128(_mm256_permute4x64_epi64::<0x08>(cu));
                    let top5 = _mm_and_si128(packed, mask_f800);
                    let bad = _mm_or_si128(
                        _mm_cmpeq_epi16(top5, zero128),
                        _mm_cmpeq_epi16(top5, surr_d800),
                    );
                    if _mm_movemask_epi8(bad) != 0 {
                        break;
                    }
                    // SAFETY: 24 input bytes -> 8 u16s, `o + 8 <= i + 24 <= len`.
                    unsafe { _mm_storeu_si128(dst.add(o).cast::<__m128i>(), packed) };
                    i += 24;
                    o += 8;
                }
                if i >= len {
                    break;
                }
            } else if (b0 & 0xE0) == 0xC0 && i + 32 <= len {
                while i + 32 <= len {
                    // SAFETY: `i + 32 <= len`.
                    let v = unsafe { _mm256_loadu_si256(src.add(i).cast::<__m256i>()) };
                    let eq = _mm256_cmpeq_epi8(_mm256_and_si256(v, mask2), want2);
                    if _mm256_movemask_epi8(eq) != -1 {
                        break;
                    }
                    let p0 = _mm256_slli_epi16::<6>(_mm256_and_si256(
                        _mm256_shuffle_epi8(v, shuf2_b0),
                        mask_1f,
                    ));
                    let p1 = _mm256_and_si256(_mm256_shuffle_epi8(v, shuf2_b1), mask_3f);
                    let cu = _mm256_or_si256(p0, p1);
                    // Overlong check: every 2-byte code point must be >= 0x80 (`cu & 0xFF80 != 0`).
                    let overlong16 =
                        _mm256_cmpeq_epi16(_mm256_and_si256(cu, mask_ff80), _mm256_setzero_si256());
                    if _mm256_movemask_epi8(overlong16) != 0 {
                        break;
                    }
                    // SAFETY: 32 input bytes -> 16 u16s, `o + 16 <= i + 32 <= len`.
                    unsafe { _mm256_storeu_si256(dst.add(o).cast::<__m256i>(), cu) };
                    i += 32;
                    o += 16;
                }
                if i >= len {
                    break;
                }
            }
            // Scalar step handles mixed, 4-byte, tail, or invalid byte, then resumes SIMD.
            // SAFETY: `i < len` and `o <= i`.
            match unsafe {
                scalar::utf8_to_utf16_step(src, len, dst, &mut i, &mut o, fatal, stream)
            } {
                Ok(None) => {}
                Ok(Some((pending, pending_len))) => {
                    return Utf8DecodeStatus::Ok {
                        written: o,
                        pending,
                        pending_len,
                    };
                }
                Err(()) => return Utf8DecodeStatus::Fatal,
            }
        }
        Utf8DecodeStatus::Ok {
            written: o,
            pending: [0; 3],
            pending_len: 0,
        }
    }

    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn utf8_to_utf16_ssse3(
        src: *const u8,
        len: usize,
        dst: *mut u16,
        fatal: bool,
        stream: bool,
    ) -> Utf8DecodeStatus {
        let mut i = 0usize;
        let mut o = 0usize;
        let mask3 = load128_table(&[
            0xF0, 0xC0, 0xC0, 0xF0, 0xC0, 0xC0, 0xF0, 0xC0, 0xC0, 0xF0, 0xC0, 0xC0, 0, 0, 0, 0,
        ]);
        let want3 = load128_table(&[
            0xE0, 0x80, 0x80, 0xE0, 0x80, 0x80, 0xE0, 0x80, 0x80, 0xE0, 0x80, 0x80, 0, 0, 0, 0,
        ]);
        let shuf3_b0 = load128_table(&[
            0x80, 0, 0x80, 3, 0x80, 6, 0x80, 9, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80,
        ]);
        let shuf3_b1 = load128_table(&[
            1, 0x80, 4, 0x80, 7, 0x80, 10, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80,
        ]);
        let shuf3_b2 = load128_table(&[
            2, 0x80, 5, 0x80, 8, 0x80, 11, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80,
        ]);
        let mask_3f = _mm_set1_epi16(0x003F);
        let mask_f800 = _mm_set1_epi16(0xF800u16 as i16);
        let surr_d800 = _mm_set1_epi16(0xD800u16 as i16);
        let zero = _mm_setzero_si128();

        while i < len {
            // SAFETY: `i < len`.
            let b0 = unsafe { *src.add(i) };
            if b0 < 0x80 {
                while i + 16 <= len {
                    // SAFETY: `i + 16 <= len`.
                    let v = unsafe { _mm_loadu_si128(src.add(i).cast::<__m128i>()) };
                    if _mm_movemask_epi8(v) != 0 {
                        break;
                    }
                    let lo = _mm_unpacklo_epi8(v, zero);
                    let hi = _mm_unpackhi_epi8(v, zero);
                    // SAFETY: `o + 16 <= len`.
                    unsafe {
                        _mm_storeu_si128(dst.add(o).cast::<__m128i>(), lo);
                        _mm_storeu_si128(dst.add(o + 8).cast::<__m128i>(), hi);
                    }
                    i += 16;
                    o += 16;
                }
                if i < len {
                    // SAFETY: `i < len`.
                    let b = unsafe { *src.add(i) };
                    if b < 0x80 {
                        // SAFETY: `o < len`.
                        unsafe { *dst.add(o) = u16::from(b) };
                        i += 1;
                        o += 1;
                    }
                }
                continue;
            }
            if (b0 & 0xF0) == 0xE0 && i + 16 <= len {
                while i + 16 <= len {
                    // SAFETY: `i + 16 <= len`.
                    let v = unsafe { _mm_loadu_si128(src.add(i).cast::<__m128i>()) };
                    let eq = _mm_cmpeq_epi8(_mm_and_si128(v, mask3), want3);
                    if _mm_movemask_epi8(eq) != 0xFFFF {
                        break;
                    }
                    let p0 = _mm_slli_epi16::<4>(_mm_shuffle_epi8(v, shuf3_b0));
                    let p1 =
                        _mm_slli_epi16::<6>(_mm_and_si128(_mm_shuffle_epi8(v, shuf3_b1), mask_3f));
                    let p2 = _mm_and_si128(_mm_shuffle_epi8(v, shuf3_b2), mask_3f);
                    let cu = _mm_or_si128(_mm_or_si128(p0, p1), p2);
                    // Only low 4 u16 lanes (bytes 0..8) are populated; check those 8 bytes.
                    let top5 = _mm_and_si128(cu, mask_f800);
                    let bad = _mm_or_si128(
                        _mm_cmpeq_epi16(top5, zero),
                        _mm_cmpeq_epi16(top5, surr_d800),
                    );
                    if (_mm_movemask_epi8(bad) & 0x00FF) != 0 {
                        break;
                    }
                    // SAFETY: 12 input bytes -> 4 u16s (8 bytes).
                    unsafe { _mm_storel_epi64(dst.add(o).cast::<__m128i>(), cu) };
                    i += 12;
                    o += 4;
                }
                if i >= len {
                    break;
                }
            }
            // SAFETY: `i < len` and `o <= i`.
            match unsafe {
                scalar::utf8_to_utf16_step(src, len, dst, &mut i, &mut o, fatal, stream)
            } {
                Ok(None) => {}
                Ok(Some((pending, pending_len))) => {
                    return Utf8DecodeStatus::Ok {
                        written: o,
                        pending,
                        pending_len,
                    };
                }
                Err(()) => return Utf8DecodeStatus::Fatal,
            }
        }
        Utf8DecodeStatus::Ok {
            written: o,
            pending: [0; 3],
            pending_len: 0,
        }
    }

    // ---- utf16_to_utf8 -------------------------------------------------------------------------

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn utf16_to_utf8_avx2(
        units: &[u16],
        room: usize,
        out: &mut Vec<u8>,
    ) -> usize {
        let len = units.len();
        let src = units.as_ptr();
        let mut i = 0usize;
        let mut written = 0usize;

        let mask_ff80 = _mm256_set1_epi16(0xFF80u16 as i16);
        let mask_f800 = _mm_set1_epi16(0xF800u16 as i16);
        let surr_d800 = _mm_set1_epi16(0xD800u16 as i16);
        let zero128 = _mm_setzero_si128();
        let c_e0 = _mm256_set1_epi16(0x00E0);
        let c_80 = _mm256_set1_epi16(0x0080);
        let c_3f = _mm256_set1_epi16(0x003F);
        let shuf0 = load256_dup128(&[
            0, 0x80, 0x80, 2, 0x80, 0x80, 4, 0x80, 0x80, 6, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80,
        ]);
        let shuf1 = load256_dup128(&[
            0x80, 0, 0x80, 0x80, 2, 0x80, 0x80, 4, 0x80, 0x80, 6, 0x80, 0x80, 0x80, 0x80, 0x80,
        ]);
        let shuf2 = load256_dup128(&[
            0x80, 0x80, 0, 0x80, 0x80, 2, 0x80, 0x80, 4, 0x80, 0x80, 6, 0x80, 0x80, 0x80, 0x80,
        ]);

        while i < len {
            let u0 = units[i];
            if u0 < 0x80 && i + 16 <= len && room - written >= 16 {
                let mut tmp = [0u8; 256];
                while i + 16 <= len && room - written >= 16 {
                    let mut chunk = 0usize;
                    while chunk + 16 <= tmp.len() && i + 16 <= len && room - (written + chunk) >= 16
                    {
                        // SAFETY: `i + 16 <= len`.
                        let v = unsafe { _mm256_loadu_si256(src.add(i).cast::<__m256i>()) };
                        if _mm256_testz_si256(v, mask_ff80) == 0 {
                            break;
                        }
                        let packed = _mm256_permute4x64_epi64::<0xD8>(_mm256_packus_epi16(v, v));
                        // SAFETY: `chunk + 16 <= 256`.
                        unsafe {
                            _mm_storeu_si128(
                                tmp.as_mut_ptr().add(chunk).cast::<__m128i>(),
                                _mm256_castsi256_si128(packed),
                            );
                        }
                        i += 16;
                        chunk += 16;
                    }
                    if chunk == 0 {
                        break;
                    }
                    out.extend_from_slice(&tmp[..chunk]);
                    written += chunk;
                }
                if i >= len {
                    break;
                }
            } else if u0 >= 0x0800
                && (u0 & 0xF800) != 0xD800
                && i + 8 <= len
                && room - written >= 24
            {
                // Write directly into `out` spare capacity in a tight inner loop (1 reserve/set_len).
                let avail_u = (len - i) / 8;
                let avail_r = (room - written) / 24;
                let batch = avail_u.min(avail_r);
                if batch > 0 {
                    out.reserve(batch * 24);
                    let cur0 = out.len();
                    let dst_base = out.as_mut_ptr();
                    let mut done = 0usize;
                    while done < batch {
                        // SAFETY: `i + 8 <= len`.
                        let u128 = unsafe { _mm_loadu_si128(src.add(i).cast::<__m128i>()) };
                        let top5 = _mm_and_si128(u128, mask_f800);
                        let bad = _mm_or_si128(
                            _mm_cmpeq_epi16(top5, zero128),
                            _mm_cmpeq_epi16(top5, surr_d800),
                        );
                        if _mm_movemask_epi8(bad) != 0 {
                            break;
                        }
                        let u_hi = _mm_srli_si128::<8>(u128);
                        let u256 = _mm256_inserti128_si256::<1>(_mm256_castsi128_si256(u128), u_hi);
                        let b0 = _mm256_or_si256(_mm256_srli_epi16::<12>(u256), c_e0);
                        let b1 = _mm256_or_si256(
                            _mm256_and_si256(_mm256_srli_epi16::<6>(u256), c_3f),
                            c_80,
                        );
                        let b2 = _mm256_or_si256(_mm256_and_si256(u256, c_3f), c_80);
                        let packed = _mm256_or_si256(
                            _mm256_or_si256(
                                _mm256_shuffle_epi8(b0, shuf0),
                                _mm256_shuffle_epi8(b1, shuf1),
                            ),
                            _mm256_shuffle_epi8(b2, shuf2),
                        );
                        let lo128 = _mm256_castsi256_si128(packed);
                        let hi128 = _mm256_extracti128_si256::<1>(packed);
                        // SAFETY: `out.reserve(batch * 24)` ensures room for all `batch` writes;
                        // writes exact 24 bytes: 0..16, 12..20, 20..24.
                        unsafe {
                            let dst = dst_base.add(cur0 + done * 24);
                            _mm_storeu_si128(dst.cast::<__m128i>(), lo128);
                            _mm_storel_epi64(dst.add(12).cast::<__m128i>(), hi128);
                            dst.add(20)
                                .cast::<u32>()
                                .write_unaligned(_mm_extract_epi32::<2>(hi128) as u32);
                        }
                        i += 8;
                        done += 1;
                    }
                    let added = done * 24;
                    // SAFETY: `added` bytes were initialized in `out`'s spare capacity.
                    unsafe { out.set_len(cur0 + added) };
                    written += added;
                }
                if i >= len {
                    break;
                }
            }
            if !scalar::utf16_to_utf8_step(units, &mut i, room, &mut written, out) {
                break;
            }
        }
        i
    }

    // ---- utf16_narrow_latin1 -------------------------------------------------------------------

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn utf16_narrow_latin1_avx2(units: &[u16], dst: &mut [u8]) -> bool {
        let len = units.len();
        let src = units.as_ptr();
        let out = dst.as_mut_ptr();
        let mask = _mm256_set1_epi16(0xFF00u16 as i16);
        let mut i = 0;
        while i + 16 <= len {
            // SAFETY: `i + 16 <= len`.
            let v = unsafe { _mm256_loadu_si256(src.add(i).cast::<__m256i>()) };
            if _mm256_testz_si256(v, mask) == 0 {
                return false;
            }
            let packed = _mm256_permute4x64_epi64::<0xD8>(_mm256_packus_epi16(v, v));
            // SAFETY: `i + 16 <= dst.len()`.
            unsafe {
                _mm_storeu_si128(out.add(i).cast::<__m128i>(), _mm256_castsi256_si128(packed));
            }
            i += 16;
        }
        scalar::utf16_narrow_latin1(&units[i..], &mut dst[i..])
    }

    // ---- base64_encode -------------------------------------------------------------------------

    /// Gathers 48 input bytes into 8 qwords of 6 big-endian-triple bytes `[c2,c1,c0, c5,c4,c3, 0,0]`
    /// for single-instruction `VPMULTISHIFTQB` sextet extraction.
    static B64_VBMI_ENCODE_SHUF: [u8; 64] = {
        let mut t = [0u8; 64];
        let mut q = 0;
        while q < 8 {
            t[q * 8] = (q * 6 + 2) as u8;
            t[q * 8 + 1] = (q * 6 + 1) as u8;
            t[q * 8 + 2] = (q * 6) as u8;
            t[q * 8 + 3] = (q * 6 + 5) as u8;
            t[q * 8 + 4] = (q * 6 + 4) as u8;
            t[q * 8 + 5] = (q * 6 + 3) as u8;
            q += 1;
        }
        t
    };

    /// Bit offsets within each qword for the 8 sextets (`VPMULTISHIFTQB`; top 2 bits ignored by `VPERMB`).
    static B64_VBMI_ENCODE_SHIFTS: [u8; 64] = {
        let mut t = [0u8; 64];
        let mut q = 0;
        while q < 8 {
            t[q * 8] = 18;
            t[q * 8 + 1] = 12;
            t[q * 8 + 2] = 6;
            t[q * 8 + 3] = 0;
            t[q * 8 + 4] = 42;
            t[q * 8 + 5] = 36;
            t[q * 8 + 6] = 30;
            t[q * 8 + 7] = 24;
            q += 1;
        }
        t
    };

    #[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vbmi")]
    pub(super) unsafe fn base64_encode_avx512vbmi(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        url_safe: bool,
        pad: bool,
    ) -> usize {
        let mut i = 0usize;
        let mut o = 0usize;
        if len >= 64 {
            // SAFETY: all static arrays are 64 bytes.
            let (shuf, shifts, alphabet) = unsafe {
                let table = if url_safe { BASE64_URL } else { BASE64_STD };
                (
                    _mm512_loadu_si512(B64_VBMI_ENCODE_SHUF.as_ptr().cast::<__m512i>()),
                    _mm512_loadu_si512(B64_VBMI_ENCODE_SHIFTS.as_ptr().cast::<__m512i>()),
                    _mm512_loadu_si512(table.as_ptr().cast::<__m512i>()),
                )
            };
            // 2x unrolled: 96 input bytes -> 128 output bytes in 10 vector instructions.
            while i + 112 <= len {
                // SAFETY: `i + 112 <= len`, so 64-byte loads at `i` and `i + 48` are in bounds.
                let (v0, v1) = unsafe {
                    (
                        _mm512_loadu_si512(src.add(i).cast::<__m512i>()),
                        _mm512_loadu_si512(src.add(i + 48).cast::<__m512i>()),
                    )
                };
                let s0 = _mm512_permutexvar_epi8(shuf, v0);
                let s1 = _mm512_permutexvar_epi8(shuf, v1);
                let idx0 = _mm512_multishift_epi64_epi8(shifts, s0);
                let idx1 = _mm512_multishift_epi64_epi8(shifts, s1);
                let out0 = _mm512_permutexvar_epi8(idx0, alphabet);
                let out1 = _mm512_permutexvar_epi8(idx1, alphabet);
                // SAFETY: 96 input bytes produce 128 output bytes within caller's `dst`.
                unsafe {
                    _mm512_storeu_si512(dst.add(o).cast::<__m512i>(), out0);
                    _mm512_storeu_si512(dst.add(o + 64).cast::<__m512i>(), out1);
                }
                i += 96;
                o += 128;
            }
            while i + 64 <= len {
                // SAFETY: `i + 64 <= len`, reading 64 bytes and using low 48 bytes.
                let v = unsafe { _mm512_loadu_si512(src.add(i).cast::<__m512i>()) };
                let s = _mm512_permutexvar_epi8(shuf, v);
                let idx = _mm512_multishift_epi64_epi8(shifts, s);
                let ascii = _mm512_permutexvar_epi8(idx, alphabet);
                // SAFETY: 48 input bytes produce 64 output bytes within caller's `dst`.
                unsafe { _mm512_storeu_si512(dst.add(o).cast::<__m512i>(), ascii) };
                i += 48;
                o += 64;
            }
        }
        // SAFETY: remaining bytes fit within `dst`; AVX2 available whenever HAS_AVX512VBMI is set.
        unsafe { base64_encode_avx2_from(src, len, dst, i, o, url_safe, pad) }
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn base64_encode_avx2(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        url_safe: bool,
        pad: bool,
    ) -> usize {
        // SAFETY: full buffers.
        unsafe { base64_encode_avx2_from(src, len, dst, 0, 0, url_safe, pad) }
    }

    #[target_feature(enable = "avx2")]
    unsafe fn base64_encode_avx2_from(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        mut i: usize,
        mut o: usize,
        url_safe: bool,
        pad: bool,
    ) -> usize {
        if i + 28 <= len {
            let m0 = _mm256_set1_epi32(0x0FC0_FC00u32 as i32);
            let mul0 = _mm256_set1_epi32(0x0400_0040);
            let m1 = _mm256_set1_epi32(0x003F_03F0);
            let mul1 = _mm256_set1_epi32(0x0100_0010);
            let c51 = _mm256_set1_epi8(51);
            let c26 = _mm256_set1_epi8(26);
            let c13 = _mm256_set1_epi8(13);
            let lut = if url_safe {
                load256_dup128(&[
                    71,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-17i8) as u8,
                    32,
                    65,
                    0,
                    0,
                ])
            } else {
                load256_dup128(&[
                    71,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-19i8) as u8,
                    (-16i8) as u8,
                    65,
                    0,
                    0,
                ])
            };
            // When `i < 4` (cannot load `src.add(i - 4)`), encode the first 24 bytes with 2x128B
            // loads so every subsequent iteration uses a single 256-bit `vmovdqu` load.
            if i < 4 {
                let shuf0 = load256_dup128(&[1, 0, 2, 1, 4, 3, 5, 4, 7, 6, 8, 7, 10, 9, 11, 10]);
                // SAFETY: `i + 28 <= len`, so 16-byte loads at `i` and `i + 12` are in bounds.
                let v = unsafe {
                    let lo = _mm_loadu_si128(src.add(i).cast::<__m128i>());
                    let hi = _mm_loadu_si128(src.add(i + 12).cast::<__m128i>());
                    _mm256_inserti128_si256::<1>(_mm256_castsi128_si256(lo), hi)
                };
                let s = _mm256_shuffle_epi8(v, shuf0);
                let t0 = _mm256_and_si256(s, m0);
                let t1 = _mm256_mulhi_epu16(t0, mul0);
                let t2 = _mm256_and_si256(s, m1);
                let t3 = _mm256_mullo_epi16(t2, mul1);
                let idx = _mm256_or_si256(t1, t3);
                let gt51 = _mm256_subs_epu8(idx, c51);
                let lt26 = _mm256_and_si256(_mm256_cmpgt_epi8(c26, idx), c13);
                let ascii =
                    _mm256_add_epi8(idx, _mm256_shuffle_epi8(lut, _mm256_or_si256(gt51, lt26)));
                // SAFETY: 24 input bytes produce 32 output bytes.
                unsafe { _mm256_storeu_si256(dst.add(o).cast::<__m256i>(), ascii) };
                i += 24;
                o += 32;
            }
            // Single-load shuffle for `v = loadu(src + i - 4)`: low lane holds `src[i..i+12]` at
            // bytes `4..16`, high lane holds `src[i+12..i+24]` at bytes `0..12`.
            let shuf = _mm256_setr_epi8(
                5, 4, 6, 5, 8, 7, 9, 8, 11, 10, 12, 11, 14, 13, 15, 14, 1, 0, 2, 1, 4, 3, 5, 4, 7,
                6, 8, 7, 10, 9, 11, 10,
            );
            // 2x unrolled: 48 input bytes -> 64 output bytes with two single-uop 256-bit loads.
            while i + 52 <= len {
                // SAFETY: `i >= 4` and `i + 52 <= len`, so 32B loads at `i - 4` and `i + 20` are in bounds.
                let (v0, v1) = unsafe {
                    (
                        _mm256_loadu_si256(src.add(i - 4).cast::<__m256i>()),
                        _mm256_loadu_si256(src.add(i + 20).cast::<__m256i>()),
                    )
                };
                let s0 = _mm256_shuffle_epi8(v0, shuf);
                let s1 = _mm256_shuffle_epi8(v1, shuf);
                let idx0 = _mm256_or_si256(
                    _mm256_mulhi_epu16(_mm256_and_si256(s0, m0), mul0),
                    _mm256_mullo_epi16(_mm256_and_si256(s0, m1), mul1),
                );
                let idx1 = _mm256_or_si256(
                    _mm256_mulhi_epu16(_mm256_and_si256(s1, m0), mul0),
                    _mm256_mullo_epi16(_mm256_and_si256(s1, m1), mul1),
                );
                let k0 = _mm256_or_si256(
                    _mm256_subs_epu8(idx0, c51),
                    _mm256_and_si256(_mm256_cmpgt_epi8(c26, idx0), c13),
                );
                let k1 = _mm256_or_si256(
                    _mm256_subs_epu8(idx1, c51),
                    _mm256_and_si256(_mm256_cmpgt_epi8(c26, idx1), c13),
                );
                let a0 = _mm256_add_epi8(idx0, _mm256_shuffle_epi8(lut, k0));
                let a1 = _mm256_add_epi8(idx1, _mm256_shuffle_epi8(lut, k1));
                // SAFETY: 48 input bytes produce 64 output bytes.
                unsafe {
                    _mm256_storeu_si256(dst.add(o).cast::<__m256i>(), a0);
                    _mm256_storeu_si256(dst.add(o + 32).cast::<__m256i>(), a1);
                }
                i += 48;
                o += 64;
            }
            while i + 28 <= len {
                // SAFETY: `i >= 4` and `i + 28 <= len`, so 32-byte load at `i - 4` is in bounds.
                let v = unsafe { _mm256_loadu_si256(src.add(i - 4).cast::<__m256i>()) };
                let s = _mm256_shuffle_epi8(v, shuf);
                let idx = _mm256_or_si256(
                    _mm256_mulhi_epu16(_mm256_and_si256(s, m0), mul0),
                    _mm256_mullo_epi16(_mm256_and_si256(s, m1), mul1),
                );
                let key = _mm256_or_si256(
                    _mm256_subs_epu8(idx, c51),
                    _mm256_and_si256(_mm256_cmpgt_epi8(c26, idx), c13),
                );
                let ascii = _mm256_add_epi8(idx, _mm256_shuffle_epi8(lut, key));
                // SAFETY: 24 input bytes produce 32 output bytes.
                unsafe { _mm256_storeu_si256(dst.add(o).cast::<__m256i>(), ascii) };
                i += 24;
                o += 32;
            }
        }
        // SAFETY: remaining `len - i` bytes valid; SSSE3 available whenever AVX2 is.
        unsafe { base64_encode_ssse3_from(src, len, dst, i, o, url_safe, pad) }
    }

    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn base64_encode_ssse3(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        url_safe: bool,
        pad: bool,
    ) -> usize {
        // SAFETY: full buffers.
        unsafe { base64_encode_ssse3_from(src, len, dst, 0, 0, url_safe, pad) }
    }

    #[target_feature(enable = "ssse3")]
    unsafe fn base64_encode_ssse3_from(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        mut i: usize,
        mut o: usize,
        url_safe: bool,
        pad: bool,
    ) -> usize {
        if i + 16 <= len {
            let shuf = load128_table(&[1, 0, 2, 1, 4, 3, 5, 4, 7, 6, 8, 7, 10, 9, 11, 10]);
            let m0 = _mm_set1_epi32(0x0FC0_FC00u32 as i32);
            let mul0 = _mm_set1_epi32(0x0400_0040);
            let m1 = _mm_set1_epi32(0x003F_03F0);
            let mul1 = _mm_set1_epi32(0x0100_0010);
            let c51 = _mm_set1_epi8(51);
            let c26 = _mm_set1_epi8(26);
            let c13 = _mm_set1_epi8(13);
            let lut = if url_safe {
                load128_table(&[
                    71,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-17i8) as u8,
                    32,
                    65,
                    0,
                    0,
                ])
            } else {
                load128_table(&[
                    71,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-4i8) as u8,
                    (-19i8) as u8,
                    (-16i8) as u8,
                    65,
                    0,
                    0,
                ])
            };
            while i + 16 <= len {
                // SAFETY: `i + 16 <= len`.
                let v = unsafe { _mm_loadu_si128(src.add(i).cast::<__m128i>()) };
                let s = _mm_shuffle_epi8(v, shuf);
                let t0 = _mm_and_si128(s, m0);
                let t1 = _mm_mulhi_epu16(t0, mul0);
                let t2 = _mm_and_si128(s, m1);
                let t3 = _mm_mullo_epi16(t2, mul1);
                let idx = _mm_or_si128(t1, t3);

                let gt51 = _mm_subs_epu8(idx, c51);
                let lt26 = _mm_and_si128(_mm_cmpgt_epi8(c26, idx), c13);
                let key = _mm_or_si128(gt51, lt26);
                let ascii = _mm_add_epi8(idx, _mm_shuffle_epi8(lut, key));
                // SAFETY: 12 input bytes produce 16 output bytes.
                unsafe { _mm_storeu_si128(dst.add(o).cast::<__m128i>(), ascii) };
                i += 12;
                o += 16;
            }
        }
        // SAFETY: remaining bytes fit within caller's `dst`.
        unsafe { scalar::base64_encode_tail(src, len, dst, i, o, url_safe, pad) }
    }

    // ---- base64_decode (forgiving + node) ------------------------------------------------------

    // Validation bit masks by high nibble:
    // bit 0 (0x01): hi in {0, 1, 8..15} (always invalid)
    // bit 1 (0x02): hi == 2
    // bit 2 (0x04): hi == 3
    // bit 3 (0x08): hi in {4, 6}
    // bit 4 (0x10): hi == 5
    // bit 5 (0x20): hi == 7
    const B64_HI_LUT: [u8; 16] = [
        0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x08, 0x20, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
        0x01,
    ];
    // Standard alphabet only (A-Z, a-z, 0-9, +, /):
    const B64_LO_LUT_STD: [u8; 16] = [
        0x01 | 0x02 | 0x08,               // x0: valid for hi=3,5,7
        0x01 | 0x02,                      // x1: valid for hi=3,4,5,6,7
        0x01 | 0x02,                      // x2
        0x01 | 0x02,                      // x3
        0x01 | 0x02,                      // x4
        0x01 | 0x02,                      // x5
        0x01 | 0x02,                      // x6
        0x01 | 0x02,                      // x7
        0x01 | 0x02,                      // x8
        0x01 | 0x02,                      // x9
        0x01 | 0x02 | 0x04,               // xA: valid for hi=4,5,6,7
        0x01 | 0x04 | 0x10 | 0x20,        // xB: valid for hi=2 ('+'), 4, 6
        0x01 | 0x02 | 0x04 | 0x10 | 0x20, // xC: valid for hi=4, 6
        0x01 | 0x02 | 0x04 | 0x10 | 0x20, // xD: valid for hi=4, 6
        0x01 | 0x02 | 0x04 | 0x10 | 0x20, // xE: valid for hi=4, 6
        0x01 | 0x04 | 0x10 | 0x20,        // xF: valid for hi=2 ('/'), 4, 6
    ];
    // Node combined alphabet (adds '-' = 0x2D and '_' = 0x5F):
    const B64_LO_LUT_NODE: [u8; 16] = [
        0x01 | 0x02 | 0x08,               // x0
        0x01 | 0x02,                      // x1
        0x01 | 0x02,                      // x2
        0x01 | 0x02,                      // x3
        0x01 | 0x02,                      // x4
        0x01 | 0x02,                      // x5
        0x01 | 0x02,                      // x6
        0x01 | 0x02,                      // x7
        0x01 | 0x02,                      // x8
        0x01 | 0x02,                      // x9
        0x01 | 0x02 | 0x04,               // xA
        0x01 | 0x04 | 0x10 | 0x20,        // xB: '+'
        0x01 | 0x02 | 0x04 | 0x10 | 0x20, // xC
        0x01 | 0x04 | 0x10 | 0x20,        // xD: '-' (hi=2 allowed)
        0x01 | 0x02 | 0x04 | 0x10 | 0x20, // xE
        0x01 | 0x04 | 0x20,               // xF: '/' (hi=2) and '_' (hi=5)
    ];
    const B64_SHIFT_LUT: [u8; 16] = [
        0,
        0,
        19,
        4,
        (-65i8) as u8,
        (-65i8) as u8,
        (-71i8) as u8,
        (-71i8) as u8,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
    ];
    const B64_PACK_SHUF: [u8; 16] = [
        2, 1, 0, 6, 5, 4, 10, 9, 8, 14, 13, 12, 0x80, 0x80, 0x80, 0x80,
    ];

    static B64_VBMI_DECODE_PACK: [u8; 64] = {
        let mut t = [0u8; 64];
        let mut k = 0;
        while k < 16 {
            t[k * 3] = (k * 4 + 2) as u8;
            t[k * 3 + 1] = (k * 4 + 1) as u8;
            t[k * 3 + 2] = (k * 4) as u8;
            k += 1;
        }
        t
    };

    const fn make_vbmi_decode_lo(node: bool) -> [u8; 64] {
        let mut t = [0x80u8; 64];
        let mut c = b'0';
        while c <= b'9' {
            t[c as usize] = c - b'0' + 52;
            c += 1;
        }
        t[b'+' as usize] = 62;
        t[b'/' as usize] = 63;
        if node {
            t[b'-' as usize] = 62;
        }
        t
    }

    const fn make_vbmi_decode_hi(node: bool) -> [u8; 64] {
        let mut t = [0x80u8; 64];
        let mut c = b'A';
        while c <= b'Z' {
            t[(c - 64) as usize] = c - b'A';
            c += 1;
        }
        let mut c = b'a';
        while c <= b'z' {
            t[(c - 64) as usize] = c - b'a' + 26;
            c += 1;
        }
        if node {
            t[(b'_' - 64) as usize] = 63;
        }
        t
    }

    static B64_VBMI_LO_STD: [u8; 64] = make_vbmi_decode_lo(false);
    static B64_VBMI_HI_STD: [u8; 64] = make_vbmi_decode_hi(false);
    static B64_VBMI_LO_NODE: [u8; 64] = make_vbmi_decode_lo(true);
    static B64_VBMI_HI_NODE: [u8; 64] = make_vbmi_decode_hi(true);

    /// Shared AVX-512 VBMI base64 decode prefix loop (64 input bytes -> 48 output bytes per iter).
    #[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vbmi")]
    unsafe fn base64_decode_prefix_avx512vbmi<const NODE: bool>(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        room: usize,
    ) -> (usize, usize) {
        let mut i = 0usize;
        let mut o = 0usize;
        if len >= 64 && room >= 48 {
            // SAFETY: all static LUT arrays are 64 bytes.
            let (lut_lo, lut_hi, pack_48) = unsafe {
                (
                    _mm512_loadu_si512(
                        (if NODE {
                            &B64_VBMI_LO_NODE
                        } else {
                            &B64_VBMI_LO_STD
                        })
                        .as_ptr()
                        .cast::<__m512i>(),
                    ),
                    _mm512_loadu_si512(
                        (if NODE {
                            &B64_VBMI_HI_NODE
                        } else {
                            &B64_VBMI_HI_STD
                        })
                        .as_ptr()
                        .cast::<__m512i>(),
                    ),
                    _mm512_loadu_si512(B64_VBMI_DECODE_PACK.as_ptr().cast::<__m512i>()),
                )
            };
            let mul1 = _mm512_set1_epi32(0x0140_0140);
            let mul2 = _mm512_set1_epi32(0x0001_1000);
            const MASK_48: u64 = 0x0000_FFFF_FFFF_FFFF;

            while i + 128 <= len && o + 96 <= room {
                // SAFETY: `i + 128 <= len`.
                let (v0, v1) = unsafe {
                    (
                        _mm512_loadu_si512(src.add(i).cast::<__m512i>()),
                        _mm512_loadu_si512(src.add(i + 64).cast::<__m512i>()),
                    )
                };
                let vals0 = _mm512_permutex2var_epi8(lut_lo, v0, lut_hi);
                let vals1 = _mm512_permutex2var_epi8(lut_lo, v1, lut_hi);
                let err = _mm512_or_si512(_mm512_or_si512(vals0, v0), _mm512_or_si512(vals1, v1));
                if _mm512_movepi8_mask(err) != 0 {
                    break;
                }
                let m1_0 = _mm512_maddubs_epi16(vals0, mul1);
                let m1_1 = _mm512_maddubs_epi16(vals1, mul1);
                let m2_0 = _mm512_madd_epi16(m1_0, mul2);
                let m2_1 = _mm512_madd_epi16(m1_1, mul2);
                let p0 = _mm512_permutexvar_epi8(pack_48, m2_0);
                let p1 = _mm512_permutexvar_epi8(pack_48, m2_1);
                // SAFETY: `o + 96 <= room`; writes 48B at `o` (16B tail overwritten by `p1`) and
                // exact 48B at `o + 48`.
                unsafe {
                    _mm512_storeu_si512(dst.add(o).cast::<__m512i>(), p0);
                    _mm512_mask_storeu_epi8(dst.add(o + 48).cast::<i8>(), MASK_48, p1);
                }
                i += 128;
                o += 96;
            }
            while i + 64 <= len && o + 48 <= room {
                // SAFETY: `i + 64 <= len`.
                let v = unsafe { _mm512_loadu_si512(src.add(i).cast::<__m512i>()) };
                let vals = _mm512_permutex2var_epi8(lut_lo, v, lut_hi);
                if _mm512_movepi8_mask(_mm512_or_si512(vals, v)) != 0 {
                    break;
                }
                let m1 = _mm512_maddubs_epi16(vals, mul1);
                let m2 = _mm512_madd_epi16(m1, mul2);
                let packed = _mm512_permutexvar_epi8(pack_48, m2);
                // SAFETY: `o + 48 <= room`; `MASK_48` writes exactly 48 bytes and suppresses
                // faults on the 16 masked-off upper bytes.
                unsafe {
                    _mm512_mask_storeu_epi8(dst.add(o).cast::<i8>(), MASK_48, packed);
                }
                i += 64;
                o += 48;
            }
        }
        (i, o)
    }

    /// Shared AVX2 base64 decode prefix loop (32 input bytes -> 24 output bytes per iter).
    #[target_feature(enable = "avx2")]
    unsafe fn base64_decode_prefix_avx2<const NODE: bool>(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        room: usize,
        mut i: usize,
        mut o: usize,
    ) -> (usize, usize) {
        if i + 32 <= len && o + 24 <= room {
            let hi_lut = load256_dup128(&B64_HI_LUT);
            let lo_lut = load256_dup128(if NODE {
                &B64_LO_LUT_NODE
            } else {
                &B64_LO_LUT_STD
            });
            let shift_lut = load256_dup128(&B64_SHIFT_LUT);
            let pack_shuf = load256_dup128(&B64_PACK_SHUF);
            let nib = _mm256_set1_epi8(0x0F);
            let c_slash = _mm256_set1_epi8(b'/' as i8);
            let c_3 = _mm256_set1_epi8(3);
            let c_dash = _mm256_set1_epi8(b'-' as i8);
            let c_2 = _mm256_set1_epi8(2);
            let c_under = _mm256_set1_epi8(b'_' as i8);
            let c_33 = _mm256_set1_epi8(33);
            let mul1 = _mm256_set1_epi32(0x0140_0140);
            let mul2 = _mm256_set1_epi32(0x0001_1000);
            let perm_24 = _mm256_setr_epi32(0, 1, 2, 4, 5, 6, 0, 0);

            while i + 32 <= len && o + 32 <= room {
                // SAFETY: `i + 32 <= len`.
                let v = unsafe { _mm256_loadu_si256(src.add(i).cast::<__m256i>()) };
                let hi = _mm256_and_si256(_mm256_srli_epi32::<4>(v), nib);
                let lo = _mm256_and_si256(v, nib);
                let hm = _mm256_shuffle_epi8(hi_lut, hi);
                let lm = _mm256_shuffle_epi8(lo_lut, lo);
                if _mm256_testz_si256(hm, lm) == 0 {
                    break;
                }
                let mut off = _mm256_shuffle_epi8(shift_lut, hi);
                let eq_2f = _mm256_cmpeq_epi8(v, c_slash);
                off = _mm256_sub_epi8(off, _mm256_and_si256(eq_2f, c_3));
                if NODE {
                    let eq_2d = _mm256_cmpeq_epi8(v, c_dash);
                    let eq_5f = _mm256_cmpeq_epi8(v, c_under);
                    off = _mm256_sub_epi8(off, _mm256_and_si256(eq_2d, c_2));
                    off = _mm256_add_epi8(off, _mm256_and_si256(eq_5f, c_33));
                }
                let vals = _mm256_add_epi8(v, off);
                let m1 = _mm256_maddubs_epi16(vals, mul1);
                let m2 = _mm256_madd_epi16(m1, mul2);
                let packed =
                    _mm256_permutevar8x32_epi32(_mm256_shuffle_epi8(m2, pack_shuf), perm_24);
                // SAFETY: `o + 32 <= room`; 8 trailing bytes are overwritten by next iter or tail.
                unsafe { _mm256_storeu_si256(dst.add(o).cast::<__m256i>(), packed) };
                i += 32;
                o += 24;
            }
            while i + 32 <= len && o + 24 <= room {
                // SAFETY: `i + 32 <= len`.
                let v = unsafe { _mm256_loadu_si256(src.add(i).cast::<__m256i>()) };
                let hi = _mm256_and_si256(_mm256_srli_epi32::<4>(v), nib);
                let lo = _mm256_and_si256(v, nib);
                let hm = _mm256_shuffle_epi8(hi_lut, hi);
                let lm = _mm256_shuffle_epi8(lo_lut, lo);
                if _mm256_testz_si256(hm, lm) == 0 {
                    break;
                }
                let mut off = _mm256_shuffle_epi8(shift_lut, hi);
                let eq_2f = _mm256_cmpeq_epi8(v, c_slash);
                off = _mm256_sub_epi8(off, _mm256_and_si256(eq_2f, c_3));
                if NODE {
                    let eq_2d = _mm256_cmpeq_epi8(v, c_dash);
                    let eq_5f = _mm256_cmpeq_epi8(v, c_under);
                    off = _mm256_sub_epi8(off, _mm256_and_si256(eq_2d, c_2));
                    off = _mm256_add_epi8(off, _mm256_and_si256(eq_5f, c_33));
                }
                let vals = _mm256_add_epi8(v, off);
                let m1 = _mm256_maddubs_epi16(vals, mul1);
                let m2 = _mm256_madd_epi16(m1, mul2);
                let packed = _mm256_shuffle_epi8(m2, pack_shuf);
                let lo128 = _mm256_castsi256_si128(packed);
                let hi128 = _mm256_extracti128_si256::<1>(packed);
                // SAFETY: `o + 24 <= room`; writes exact 24 bytes without exceeding `o + 24`.
                unsafe {
                    _mm_storeu_si128(dst.add(o).cast::<__m128i>(), lo128);
                    _mm_storel_epi64(dst.add(o + 12).cast::<__m128i>(), hi128);
                    dst.add(o + 20)
                        .cast::<u32>()
                        .write_unaligned(_mm_extract_epi32::<2>(hi128) as u32);
                }
                i += 32;
                o += 24;
            }
        }
        (i, o)
    }

    #[target_feature(enable = "ssse3")]
    unsafe fn base64_decode_prefix_ssse3<const NODE: bool>(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        room: usize,
        mut i: usize,
        mut o: usize,
    ) -> (usize, usize) {
        if i + 16 <= len && o + 12 <= room {
            let hi_lut = load128_table(&B64_HI_LUT);
            let lo_lut = load128_table(if NODE {
                &B64_LO_LUT_NODE
            } else {
                &B64_LO_LUT_STD
            });
            let shift_lut = load128_table(&B64_SHIFT_LUT);
            let pack_shuf = load128_table(&B64_PACK_SHUF);
            let nib = _mm_set1_epi8(0x0F);
            let c_slash = _mm_set1_epi8(b'/' as i8);
            let c_3 = _mm_set1_epi8(3);
            let c_dash = _mm_set1_epi8(b'-' as i8);
            let c_2 = _mm_set1_epi8(2);
            let c_under = _mm_set1_epi8(b'_' as i8);
            let c_33 = _mm_set1_epi8(33);
            let mul1 = _mm_set1_epi32(0x0140_0140);
            let mul2 = _mm_set1_epi32(0x0001_1000);
            let zero = _mm_setzero_si128();

            while i + 16 <= len && o + 12 <= room {
                // SAFETY: `i + 16 <= len`.
                let v = unsafe { _mm_loadu_si128(src.add(i).cast::<__m128i>()) };
                let hi = _mm_and_si128(_mm_srli_epi32::<4>(v), nib);
                let lo = _mm_and_si128(v, nib);
                let bad = _mm_and_si128(_mm_shuffle_epi8(hi_lut, hi), _mm_shuffle_epi8(lo_lut, lo));
                if _mm_movemask_epi8(_mm_cmpeq_epi8(bad, zero)) != 0xFFFF {
                    break;
                }
                let mut off = _mm_shuffle_epi8(shift_lut, hi);
                let eq_2f = _mm_cmpeq_epi8(v, c_slash);
                off = _mm_sub_epi8(off, _mm_and_si128(eq_2f, c_3));
                if NODE {
                    let eq_2d = _mm_cmpeq_epi8(v, c_dash);
                    let eq_5f = _mm_cmpeq_epi8(v, c_under);
                    off = _mm_sub_epi8(off, _mm_and_si128(eq_2d, c_2));
                    off = _mm_add_epi8(off, _mm_and_si128(eq_5f, c_33));
                }
                let vals = _mm_add_epi8(v, off);
                let m1 = _mm_maddubs_epi16(vals, mul1);
                let m2 = _mm_madd_epi16(m1, mul2);
                let packed = _mm_shuffle_epi8(m2, pack_shuf);
                let hi32 = _mm_cvtsi128_si32(_mm_srli_si128::<8>(packed)) as u32;
                // SAFETY: `o + 12 <= room`; writes exact 12 bytes (8 + 4, SSE2-only extract).
                unsafe {
                    _mm_storel_epi64(dst.add(o).cast::<__m128i>(), packed);
                    dst.add(o + 8).cast::<u32>().write_unaligned(hi32);
                }
                i += 16;
                o += 12;
            }
        }
        (i, o)
    }

    #[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vbmi")]
    pub(super) unsafe fn base64_decode_forgiving_avx512vbmi(
        src: *const u8,
        len: usize,
        dst: *mut u8,
    ) -> Result<usize, Base64Error> {
        let room = super::base64_decoded_max_len(len);
        // SAFETY: caller guarantees valid buffers; AVX-512 VBMI available.
        let (i, o) = unsafe { base64_decode_prefix_avx512vbmi::<false>(src, len, dst, room) };
        // SAFETY: caller guarantees valid buffers; AVX2 available whenever HAS_AVX512VBMI is set.
        let (i, o) = unsafe { base64_decode_prefix_avx2::<false>(src, len, dst, room, i, o) };
        // SAFETY: caller guarantees valid buffers; SSSE3 available whenever AVX2 is.
        let (i, o) = unsafe { base64_decode_prefix_ssse3::<false>(src, len, dst, room, i, o) };
        // SAFETY: `(i, o)` is 4-sextet aligned within `src[..len]` and `dst[..room]`.
        unsafe { scalar::base64_decode_forgiving_tail(src, len, dst, i, o) }
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn base64_decode_forgiving_avx2(
        src: *const u8,
        len: usize,
        dst: *mut u8,
    ) -> Result<usize, Base64Error> {
        let room = super::base64_decoded_max_len(len);
        // SAFETY: caller guarantees valid buffers; AVX2 available.
        let (i, o) = unsafe { base64_decode_prefix_avx2::<false>(src, len, dst, room, 0, 0) };
        // SAFETY: caller guarantees valid buffers; SSSE3 available whenever AVX2 is.
        let (i, o) = unsafe { base64_decode_prefix_ssse3::<false>(src, len, dst, room, i, o) };
        // SAFETY: `(i, o)` is 4-sextet aligned within `src[..len]` and `dst[..room]`.
        unsafe { scalar::base64_decode_forgiving_tail(src, len, dst, i, o) }
    }

    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn base64_decode_forgiving_ssse3(
        src: *const u8,
        len: usize,
        dst: *mut u8,
    ) -> Result<usize, Base64Error> {
        let room = super::base64_decoded_max_len(len);
        // SAFETY: caller guarantees valid buffers; SSSE3 available.
        let (i, o) = unsafe { base64_decode_prefix_ssse3::<false>(src, len, dst, room, 0, 0) };
        // SAFETY: `(i, o)` is 4-sextet aligned within `src[..len]` and `dst[..room]`.
        unsafe { scalar::base64_decode_forgiving_tail(src, len, dst, i, o) }
    }

    #[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512vbmi")]
    pub(super) unsafe fn base64_decode_node_avx512vbmi(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        room: usize,
    ) -> usize {
        // SAFETY: caller guarantees valid buffers; AVX-512 VBMI available.
        let (i, o) = unsafe { base64_decode_prefix_avx512vbmi::<true>(src, len, dst, room) };
        // SAFETY: caller guarantees valid buffers; AVX2 available whenever HAS_AVX512VBMI is set.
        let (i, o) = unsafe { base64_decode_prefix_avx2::<true>(src, len, dst, room, i, o) };
        // SAFETY: caller guarantees valid buffers; SSSE3 available whenever AVX2 is.
        let (i, o) = unsafe { base64_decode_prefix_ssse3::<true>(src, len, dst, room, i, o) };
        // SAFETY: `i <= len` and `o <= room` within caller's buffers.
        unsafe { scalar::base64_decode_node_tail(src, len, dst, room, i, o) }
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn base64_decode_node_avx2(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        room: usize,
    ) -> usize {
        // SAFETY: caller guarantees valid buffers; AVX2 available.
        let (i, o) = unsafe { base64_decode_prefix_avx2::<true>(src, len, dst, room, 0, 0) };
        // SAFETY: caller guarantees valid buffers; SSSE3 available whenever AVX2 is.
        let (i, o) = unsafe { base64_decode_prefix_ssse3::<true>(src, len, dst, room, i, o) };
        // SAFETY: `i <= len` and `o <= room` within caller's buffers.
        unsafe { scalar::base64_decode_node_tail(src, len, dst, room, i, o) }
    }

    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn base64_decode_node_ssse3(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        room: usize,
    ) -> usize {
        // SAFETY: caller guarantees valid buffers; SSSE3 available.
        let (i, o) = unsafe { base64_decode_prefix_ssse3::<true>(src, len, dst, room, 0, 0) };
        // SAFETY: `i <= len` and `o <= room` within caller's buffers.
        unsafe { scalar::base64_decode_node_tail(src, len, dst, room, i, o) }
    }

    // ---- hex_encode & hex_decode ---------------------------------------------------------------

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn hex_encode_avx2(src: *const u8, len: usize, dst: *mut u8) {
        let mut i = 0usize;
        if len >= 32 {
            let lut = load256_dup128(HEX_LOWER);
            let nib = _mm256_set1_epi8(0x0F);
            while i + 32 <= len {
                // SAFETY: `i + 32 <= len`.
                let v = unsafe { _mm256_loadu_si256(src.add(i).cast::<__m256i>()) };
                let hi = _mm256_and_si256(_mm256_srli_epi16::<4>(v), nib);
                let lo = _mm256_and_si256(v, nib);
                let u_lo = _mm256_shuffle_epi8(lut, _mm256_unpacklo_epi8(hi, lo));
                let u_hi = _mm256_shuffle_epi8(lut, _mm256_unpackhi_epi8(hi, lo));
                let out0 = _mm256_permute2x128_si256::<0x20>(u_lo, u_hi);
                let out1 = _mm256_permute2x128_si256::<0x31>(u_lo, u_hi);
                // SAFETY: `2 * (i + 32) <= 2 * len`.
                unsafe {
                    _mm256_storeu_si256(dst.add(i * 2).cast::<__m256i>(), out0);
                    _mm256_storeu_si256(dst.add(i * 2 + 32).cast::<__m256i>(), out1);
                }
                i += 32;
            }
        }
        // SAFETY: remaining bytes valid; SSSE3 available whenever AVX2 is.
        unsafe { hex_encode_ssse3_from(src, len, dst, i) };
    }

    #[target_feature(enable = "ssse3")]
    pub(super) unsafe fn hex_encode_ssse3(src: *const u8, len: usize, dst: *mut u8) {
        // SAFETY: full buffers.
        unsafe { hex_encode_ssse3_from(src, len, dst, 0) };
    }

    #[target_feature(enable = "ssse3")]
    unsafe fn hex_encode_ssse3_from(src: *const u8, len: usize, dst: *mut u8, mut i: usize) {
        if i + 16 <= len {
            let lut = load128_table(HEX_LOWER);
            let nib = _mm_set1_epi8(0x0F);
            while i + 16 <= len {
                // SAFETY: `i + 16 <= len`.
                let v = unsafe { _mm_loadu_si128(src.add(i).cast::<__m128i>()) };
                let hi = _mm_and_si128(_mm_srli_epi16::<4>(v), nib);
                let lo = _mm_and_si128(v, nib);
                let out0 = _mm_shuffle_epi8(lut, _mm_unpacklo_epi8(hi, lo));
                let out1 = _mm_shuffle_epi8(lut, _mm_unpackhi_epi8(hi, lo));
                // SAFETY: `2 * (i + 16) <= 2 * len`.
                unsafe {
                    _mm_storeu_si128(dst.add(i * 2).cast::<__m128i>(), out0);
                    _mm_storeu_si128(dst.add(i * 2 + 16).cast::<__m128i>(), out1);
                }
                i += 16;
            }
        }
        // SAFETY: remaining bytes valid.
        unsafe { scalar::hex_encode_tail(src, len, dst, i) };
    }

    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn hex_decode_avx2(src: *const u8, dst: *mut u8, pairs: usize) -> usize {
        let mut i = 0usize;
        if pairs >= 16 {
            let c_0 = _mm256_set1_epi8(b'0' as i8);
            let c_9 = _mm256_set1_epi8(9);
            let c_20 = _mm256_set1_epi8(0x20);
            let c_a = _mm256_set1_epi8(b'a' as i8);
            let c_5 = _mm256_set1_epi8(5);
            let c_10 = _mm256_set1_epi8(10);
            let mul = _mm256_set1_epi16(0x0110);
            while i + 16 <= pairs {
                // SAFETY: `(i + 16) * 2 <= pairs * 2`.
                let v = unsafe { _mm256_loadu_si256(src.add(i * 2).cast::<__m256i>()) };
                let d = _mm256_sub_epi8(v, c_0);
                let is_d = _mm256_cmpeq_epi8(_mm256_min_epu8(d, c_9), d);
                let a = _mm256_sub_epi8(_mm256_or_si256(v, c_20), c_a);
                let is_a = _mm256_cmpeq_epi8(_mm256_min_epu8(a, c_5), a);
                if _mm256_movemask_epi8(_mm256_or_si256(is_d, is_a)) != -1 {
                    break;
                }
                let nib = _mm256_blendv_epi8(_mm256_add_epi8(a, c_10), d, is_d);
                let combined = _mm256_maddubs_epi16(nib, mul);
                let packed =
                    _mm256_permute4x64_epi64::<0x08>(_mm256_packus_epi16(combined, combined));
                // SAFETY: `i + 16 <= pairs`.
                unsafe {
                    _mm_storeu_si128(dst.add(i).cast::<__m128i>(), _mm256_castsi256_si128(packed));
                }
                i += 16;
            }
        }
        // SAFETY: remaining pairs valid.
        unsafe { scalar::hex_decode_tail(src, dst, pairs, i) }
    }

    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn hex_decode_sse2(src: *const u8, dst: *mut u8, pairs: usize) -> usize {
        let mut i = 0usize;
        if pairs >= 8 {
            let c_0 = _mm_set1_epi8(b'0' as i8);
            let c_9 = _mm_set1_epi8(9);
            let c_20 = _mm_set1_epi8(0x20);
            let c_a = _mm_set1_epi8(b'a' as i8);
            let c_5 = _mm_set1_epi8(5);
            let c_10 = _mm_set1_epi8(10);
            let mask_lo = _mm_set1_epi16(0x00FF);
            while i + 8 <= pairs {
                // SAFETY: `(i + 8) * 2 <= pairs * 2`.
                let v = unsafe { _mm_loadu_si128(src.add(i * 2).cast::<__m128i>()) };
                let d = _mm_sub_epi8(v, c_0);
                let is_d = _mm_cmpeq_epi8(_mm_min_epu8(d, c_9), d);
                let a = _mm_sub_epi8(_mm_or_si128(v, c_20), c_a);
                let is_a = _mm_cmpeq_epi8(_mm_min_epu8(a, c_5), a);
                if _mm_movemask_epi8(_mm_or_si128(is_d, is_a)) != 0xFFFF {
                    break;
                }
                let alpha = _mm_add_epi8(a, c_10);
                let nib = _mm_or_si128(_mm_and_si128(is_d, d), _mm_and_si128(is_a, alpha));
                let hi = _mm_slli_epi16::<4>(_mm_and_si128(nib, mask_lo));
                let lo = _mm_srli_epi16::<8>(nib);
                let combined = _mm_or_si128(hi, lo);
                let packed = _mm_packus_epi16(combined, combined);
                // SAFETY: `i + 8 <= pairs`.
                unsafe { _mm_storel_epi64(dst.add(i).cast::<__m128i>(), packed) };
                i += 8;
            }
        }
        // SAFETY: remaining pairs valid.
        unsafe { scalar::hex_decode_tail(src, dst, pairs, i) }
    }
}

// ---- aarch64 little-endian NEON implementations ------------------------------------------------

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod arm {
    use core::arch::aarch64::{
        uint8x16_t, uint8x16x2_t, uint8x16x3_t, uint8x16x4_t, vaddq_u8, vandq_u8, vbicq_u8,
        vbslq_u8, vceqq_u8, vcgeq_u8, vcgtq_u8, vcleq_u8, vcltq_u8, vcombine_u8, vcreate_u8,
        vdupq_n_u8, vdupq_n_u32, veorq_u8, vextq_u8, vget_high_u8, vget_low_u8, vgetq_lane_u32,
        vld1q_u8, vld1q_u16, vld2q_u8, vld3q_u8, vld4q_u8, vmaxvq_u8, vmaxvq_u16, vminvq_u8,
        vmovl_u8, vmovn_u16, vmvnq_u8, vorrq_u8, vorrq_u16, vpaddq_u8, vqsubq_u8, vqtbl1q_u8,
        vqtbl4q_u8, vqtbx4q_u8, vreinterpretq_u8_u32, vreinterpretq_u32_u8, vshlq_n_u8, vshrq_n_u8,
        vsliq_n_u8, vst1_u8, vst1q_u8, vst1q_u16, vst2q_u8, vst3q_u8, vst4q_u8, vsubq_u8,
        vzip1q_u8, vzip2q_u8,
    };

    /// # Safety
    /// NEON is there; `src` is valid for `len` reads, `dst` for `len * 2` writes.
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn latin1_to_utf8_neon(src: *const u8, len: usize, dst: *mut u8) -> usize {
        let (mut i, mut at) = (0, 0);
        // SAFETY: each load is inside of `len`. `at <= 2 * i`, so 16 chars more (32 bytes) fit; in a mixed block
        // each store of 8 bytes takes 4 chars.
        unsafe {
            // (the bit of each char in its group of 4)
            let bits = vreinterpretq_u8_u32(vdupq_n_u32(0x0804_0201));
            while len - i >= 16 {
                let v = vld1q_u8(src.add(i));
                i += 16;
                let to = dst.add(at);
                if vmaxvq_u8(v) < 0x80 {
                    vst1q_u8(to, v);
                    at += 16;
                    continue;
                }
                let high = vcgeq_u8(v, vdupq_n_u8(0x80));
                // (C2 for 80..BF, C3 for C0..FF)
                let lead = vsubq_u8(vdupq_n_u8(0xC2), vcgeq_u8(v, vdupq_n_u8(0xC0)));
                let first = vbslq_u8(high, lead, v);
                let second = vandq_u8(v, vdupq_n_u8(0xBF));
                if vminvq_u8(v) >= 0x80 {
                    vst2q_u8(to, uint8x16x2_t(first, second));
                    at += 32;
                    continue;
                }
                let masks = vandq_u8(high, bits);
                let masks = vpaddq_u8(masks, masks);
                let masks = vgetq_lane_u32::<0>(vreinterpretq_u32_u8(vpaddq_u8(masks, masks)));
                let [a, b, c, d] = masks.to_le_bytes().map(usize::from);
                for (half, a, b) in [
                    (vzip1q_u8(first, second), a, b),
                    (vzip2q_u8(first, second), c, d),
                ] {
                    let high = super::LATIN1_KEEP[b] | 0x0808_0808_0808_0808;
                    let keep = vcombine_u8(vcreate_u8(super::LATIN1_KEEP[a]), vcreate_u8(high));
                    let kept = vqtbl1q_u8(half, keep);
                    vst1_u8(dst.add(at), vget_low_u8(kept));
                    at += 4 + a.count_ones() as usize;
                    vst1_u8(dst.add(at), vget_high_u8(kept));
                    at += 4 + b.count_ones() as usize;
                }
            }
            at + scalar::latin1_to_utf8_raw(src.add(i), len - i, dst.add(at))
        }
    }

    use super::scalar;
    use super::utf8_lut::{BYTE_1_HIGH, BYTE_1_LOW, BYTE_2_HIGH, CONT_BIT};
    use super::{BASE64_STD, BASE64_URL, Base64Error, HEX_LOWER, Utf8DecodeStatus};

    #[inline]
    #[target_feature(enable = "neon")]
    fn load_table16(t: &[u8; 16]) -> uint8x16_t {
        // SAFETY: `t` is a 16-byte array.
        unsafe { vld1q_u8(t.as_ptr()) }
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn load_table64(t: &[u8; 64]) -> uint8x16x4_t {
        // SAFETY: `t` is a 64-byte array.
        unsafe {
            uint8x16x4_t(
                vld1q_u8(t.as_ptr()),
                vld1q_u8(t.as_ptr().add(16)),
                vld1q_u8(t.as_ptr().add(32)),
                vld1q_u8(t.as_ptr().add(48)),
            )
        }
    }

    // ---- is_ascii ------------------------------------------------------------------------------

    #[target_feature(enable = "neon")]
    pub(super) unsafe fn is_ascii_neon(bytes: &[u8]) -> bool {
        let len = bytes.len();
        let ptr = bytes.as_ptr();
        if len >= 16 {
            let mut i = 0;
            // Quick first-64B check so non-ASCII-at-start returns without scanning 1 KiB.
            if len >= 64 {
                // SAFETY: `len >= 64`.
                let first = unsafe {
                    let v0 = vld1q_u8(ptr);
                    let v1 = vld1q_u8(ptr.add(16));
                    let v2 = vld1q_u8(ptr.add(32));
                    let v3 = vld1q_u8(ptr.add(48));
                    vorrq_u8(vorrq_u8(v0, v1), vorrq_u8(v2, v3))
                };
                if vmaxvq_u8(first) >= 0x80 {
                    return false;
                }
                i = 64;
            }
            // Amortize horizontal `vmaxvq_u8` across 512B blocks (8 x 64B, fully unrolled by LLVM).
            while i + 512 <= len {
                let mut a0 = vdupq_n_u8(0);
                let mut a1 = vdupq_n_u8(0);
                let mut a2 = vdupq_n_u8(0);
                let mut a3 = vdupq_n_u8(0);
                let end = i + 512;
                let mut j = i;
                while j < end {
                    // SAFETY: `j + 64 <= end <= len`.
                    unsafe {
                        a0 = vorrq_u8(a0, vld1q_u8(ptr.add(j)));
                        a1 = vorrq_u8(a1, vld1q_u8(ptr.add(j + 16)));
                        a2 = vorrq_u8(a2, vld1q_u8(ptr.add(j + 32)));
                        a3 = vorrq_u8(a3, vld1q_u8(ptr.add(j + 48)));
                    }
                    j += 64;
                }
                if vmaxvq_u8(vorrq_u8(vorrq_u8(a0, a1), vorrq_u8(a2, a3))) >= 0x80 {
                    return false;
                }
                i = end;
            }
            while i + 64 <= len {
                // SAFETY: `i + 64 <= len`.
                let acc = unsafe {
                    let v0 = vld1q_u8(ptr.add(i));
                    let v1 = vld1q_u8(ptr.add(i + 16));
                    let v2 = vld1q_u8(ptr.add(i + 32));
                    let v3 = vld1q_u8(ptr.add(i + 48));
                    vorrq_u8(vorrq_u8(v0, v1), vorrq_u8(v2, v3))
                };
                if vmaxvq_u8(acc) >= 0x80 {
                    return false;
                }
                i += 64;
            }
            while i + 16 <= len {
                // SAFETY: `i + 16 <= len`.
                let v = unsafe { vld1q_u8(ptr.add(i)) };
                if vmaxvq_u8(v) >= 0x80 {
                    return false;
                }
                i += 16;
            }
            // SAFETY: `len >= 16`.
            let tail = unsafe { vld1q_u8(ptr.add(len - 16)) };
            return vmaxvq_u8(tail) < 0x80;
        }
        if len >= 8 {
            // SAFETY: `len >= 8`.
            let (a, b) = unsafe {
                (
                    ptr.cast::<u64>().read_unaligned(),
                    ptr.add(len - 8).cast::<u64>().read_unaligned(),
                )
            };
            return (a | b) & 0x8080_8080_8080_8080 == 0;
        }
        scalar::is_ascii(bytes)
    }

    // ---- copy_if_ascii (NEON) ------------------------------------------------------------------

    #[target_feature(enable = "neon")]
    pub(super) unsafe fn copy_if_ascii_neon(src: &[u8], dst: &mut [u8]) -> usize {
        // SAFETY: caller ensures non-overlapping slices of matching length.
        unsafe { copy_if_ascii_neon_raw(src.as_ptr(), dst.as_mut_ptr(), src.len().min(dst.len())) }
    }

    #[target_feature(enable = "neon")]
    pub(super) unsafe fn copy_if_ascii_neon_raw(src: *const u8, dst: *mut u8, len: usize) -> usize {
        let mut i = 0;
        // Quick first-64B block so mixed text with early non-ASCII exits immediately.
        if len >= 64 {
            // SAFETY: `len >= 64`.
            let (v0, v1, v2, v3) = unsafe {
                (
                    vld1q_u8(src),
                    vld1q_u8(src.add(16)),
                    vld1q_u8(src.add(32)),
                    vld1q_u8(src.add(48)),
                )
            };
            if vmaxvq_u8(vorrq_u8(vorrq_u8(v0, v1), vorrq_u8(v2, v3))) < 0x80 {
                // SAFETY: `len >= 64`.
                unsafe {
                    vst1q_u8(dst, v0);
                    vst1q_u8(dst.add(16), v1);
                    vst1q_u8(dst.add(32), v2);
                    vst1q_u8(dst.add(48), v3);
                }
                i = 64;
                // Explicitly unrolled 256B streaming copy + 4-accumulator OR-tree (0 inner loop
                // overhead, 1 `vmaxvq_u8` per 256B). On non-ASCII we break without advancing `i`
                // so the 64B/16B tail finds the exact first non-ASCII byte (caller permits
                // overwrites in `dst[copied..len]`).
                while i + 256 <= len {
                    // SAFETY: `i + 256 <= len`; `src` and `dst` valid for `len` bytes.
                    let acc = unsafe {
                        let u0 = vld1q_u8(src.add(i));
                        let u1 = vld1q_u8(src.add(i + 16));
                        let u2 = vld1q_u8(src.add(i + 32));
                        let u3 = vld1q_u8(src.add(i + 48));
                        vst1q_u8(dst.add(i), u0);
                        vst1q_u8(dst.add(i + 16), u1);
                        vst1q_u8(dst.add(i + 32), u2);
                        vst1q_u8(dst.add(i + 48), u3);

                        let u4 = vld1q_u8(src.add(i + 64));
                        let u5 = vld1q_u8(src.add(i + 80));
                        let u6 = vld1q_u8(src.add(i + 96));
                        let u7 = vld1q_u8(src.add(i + 112));
                        vst1q_u8(dst.add(i + 64), u4);
                        vst1q_u8(dst.add(i + 80), u5);
                        vst1q_u8(dst.add(i + 96), u6);
                        vst1q_u8(dst.add(i + 112), u7);
                        let mut a0 = vorrq_u8(u0, u4);
                        let mut a1 = vorrq_u8(u1, u5);
                        let mut a2 = vorrq_u8(u2, u6);
                        let mut a3 = vorrq_u8(u3, u7);

                        let u8 = vld1q_u8(src.add(i + 128));
                        let u9 = vld1q_u8(src.add(i + 144));
                        let u10 = vld1q_u8(src.add(i + 160));
                        let u11 = vld1q_u8(src.add(i + 176));
                        vst1q_u8(dst.add(i + 128), u8);
                        vst1q_u8(dst.add(i + 144), u9);
                        vst1q_u8(dst.add(i + 160), u10);
                        vst1q_u8(dst.add(i + 176), u11);
                        a0 = vorrq_u8(a0, u8);
                        a1 = vorrq_u8(a1, u9);
                        a2 = vorrq_u8(a2, u10);
                        a3 = vorrq_u8(a3, u11);

                        let u12 = vld1q_u8(src.add(i + 192));
                        let u13 = vld1q_u8(src.add(i + 208));
                        let u14 = vld1q_u8(src.add(i + 224));
                        let u15 = vld1q_u8(src.add(i + 240));
                        vst1q_u8(dst.add(i + 192), u12);
                        vst1q_u8(dst.add(i + 208), u13);
                        vst1q_u8(dst.add(i + 224), u14);
                        vst1q_u8(dst.add(i + 240), u15);
                        a0 = vorrq_u8(a0, u12);
                        a1 = vorrq_u8(a1, u13);
                        a2 = vorrq_u8(a2, u14);
                        a3 = vorrq_u8(a3, u15);

                        vorrq_u8(vorrq_u8(a0, a1), vorrq_u8(a2, a3))
                    };
                    if vmaxvq_u8(acc) >= 0x80 {
                        break;
                    }
                    i += 256;
                }
            }
        }
        while i + 64 <= len {
            // SAFETY: `i + 64 <= len`.
            let (v0, v1, v2, v3) = unsafe {
                (
                    vld1q_u8(src.add(i)),
                    vld1q_u8(src.add(i + 16)),
                    vld1q_u8(src.add(i + 32)),
                    vld1q_u8(src.add(i + 48)),
                )
            };
            if vmaxvq_u8(vorrq_u8(vorrq_u8(v0, v1), vorrq_u8(v2, v3))) >= 0x80 {
                break;
            }
            // SAFETY: `i + 64 <= len`.
            unsafe {
                vst1q_u8(dst.add(i), v0);
                vst1q_u8(dst.add(i + 16), v1);
                vst1q_u8(dst.add(i + 32), v2);
                vst1q_u8(dst.add(i + 48), v3);
            }
            i += 64;
        }
        while i + 16 <= len {
            // SAFETY: `i + 16 <= len`.
            let v = unsafe { vld1q_u8(src.add(i)) };
            if vmaxvq_u8(v) >= 0x80 {
                break;
            }
            // SAFETY: `i + 16 <= len`.
            unsafe { vst1q_u8(dst.add(i), v) };
            i += 16;
        }
        // SAFETY: remaining `len - i` bytes valid.
        i + unsafe { scalar::copy_if_ascii_raw(src.add(i), dst.add(i), len - i) }
    }

    // ---- is_utf8 (Keiser-Lemire NEON) ----------------------------------------------------------

    const INCOMPLETE_MASK: [u8; 16] = [
        0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xEF, 0xDF,
        0xBF,
    ];

    #[inline]
    #[target_feature(enable = "neon")]
    fn utf8_check_block_neon(
        prev: uint8x16_t,
        curr: uint8x16_t,
        b1_hi: uint8x16_t,
        b1_lo: uint8x16_t,
        b2_hi: uint8x16_t,
    ) -> uint8x16_t {
        let prev1 = vextq_u8::<15>(prev, curr);
        let prev2 = vextq_u8::<14>(prev, curr);
        let prev3 = vextq_u8::<13>(prev, curr);

        let t1 = vqtbl1q_u8(b1_hi, vshrq_n_u8::<4>(prev1));
        let t2 = vqtbl1q_u8(b1_lo, vandq_u8(prev1, vdupq_n_u8(0x0F)));
        let t3 = vqtbl1q_u8(b2_hi, vshrq_n_u8::<4>(curr));
        let sc = vandq_u8(vandq_u8(t1, t2), t3);

        let is_2 = vqsubq_u8(prev2, vdupq_n_u8(0xDF));
        let is_3 = vqsubq_u8(prev3, vdupq_n_u8(0xEF));
        let is_23 = vorrq_u8(is_2, is_3);
        let must23 = vandq_u8(vcgtq_u8(is_23, vdupq_n_u8(0)), vdupq_n_u8(CONT_BIT));
        veorq_u8(sc, must23)
    }

    #[target_feature(enable = "neon")]
    pub(super) unsafe fn is_utf8_neon(bytes: &[u8]) -> bool {
        let len = bytes.len();
        if len == 0 {
            return true;
        }
        let ptr = bytes.as_ptr();
        let b1_hi = load_table16(&BYTE_1_HIGH);
        let b1_lo = load_table16(&BYTE_1_LOW);
        let b2_hi = load_table16(&BYTE_2_HIGH);
        let inc_mask = load_table16(&INCOMPLETE_MASK);
        let mut prev = vdupq_n_u8(0);
        let mut error = vdupq_n_u8(0);
        let mut i = 0;

        while i + 64 <= len {
            // SAFETY: `i + 64 <= len`.
            let (c0, c1, c2, c3) = unsafe {
                (
                    vld1q_u8(ptr.add(i)),
                    vld1q_u8(ptr.add(i + 16)),
                    vld1q_u8(ptr.add(i + 32)),
                    vld1q_u8(ptr.add(i + 48)),
                )
            };
            let all = vorrq_u8(vorrq_u8(c0, c1), vorrq_u8(c2, c3));
            if vmaxvq_u8(all) < 0x80 {
                error = vorrq_u8(error, vqsubq_u8(prev, inc_mask));
                if vmaxvq_u8(error) != 0 {
                    return false;
                }
                prev = c3;
                i += 64;
                // Tight pure-ASCII loop (512B/iter, 4 OR accumulators): `prev` is known all-ASCII.
                while i + 512 <= len {
                    let mut r0 = vdupq_n_u8(0);
                    let mut r1 = vdupq_n_u8(0);
                    let mut r2 = vdupq_n_u8(0);
                    let mut r3 = vdupq_n_u8(0);
                    let end = i + 512;
                    let mut j = i;
                    while j < end {
                        // SAFETY: `j + 64 <= end <= len`.
                        unsafe {
                            r0 = vorrq_u8(r0, vld1q_u8(ptr.add(j)));
                            r1 = vorrq_u8(r1, vld1q_u8(ptr.add(j + 16)));
                            r2 = vorrq_u8(r2, vld1q_u8(ptr.add(j + 32)));
                            r3 = vorrq_u8(r3, vld1q_u8(ptr.add(j + 48)));
                        }
                        j += 64;
                    }
                    if vmaxvq_u8(vorrq_u8(vorrq_u8(r0, r1), vorrq_u8(r2, r3))) >= 0x80 {
                        break;
                    }
                    i = end;
                }
                continue;
            }
            let e0 = utf8_check_block_neon(prev, c0, b1_hi, b1_lo, b2_hi);
            let e1 = utf8_check_block_neon(c0, c1, b1_hi, b1_lo, b2_hi);
            let e2 = utf8_check_block_neon(c1, c2, b1_hi, b1_lo, b2_hi);
            let e3 = utf8_check_block_neon(c2, c3, b1_hi, b1_lo, b2_hi);
            error = vorrq_u8(error, vorrq_u8(vorrq_u8(e0, e1), vorrq_u8(e2, e3)));
            if (i & 4095) == 0 && vmaxvq_u8(error) != 0 {
                return false;
            }
            prev = c3;
            i += 64;
        }
        while i + 16 <= len {
            // SAFETY: `i + 16 <= len`.
            let c = unsafe { vld1q_u8(ptr.add(i)) };
            if vmaxvq_u8(c) < 0x80 {
                error = vorrq_u8(error, vqsubq_u8(prev, inc_mask));
            } else {
                error = vorrq_u8(error, utf8_check_block_neon(prev, c, b1_hi, b1_lo, b2_hi));
            }
            prev = c;
            i += 16;
        }
        let rem = len - i;
        if rem > 0 {
            let mut tail = [0u8; 16];
            // SAFETY: `rem < 16`, `i + rem == len`.
            unsafe { core::ptr::copy_nonoverlapping(ptr.add(i), tail.as_mut_ptr(), rem) };
            // SAFETY: `tail` is 16 bytes.
            let c = unsafe { vld1q_u8(tail.as_ptr()) };
            error = vorrq_u8(error, utf8_check_block_neon(prev, c, b1_hi, b1_lo, b2_hi));
            prev = c;
        }
        error = vorrq_u8(error, vqsubq_u8(prev, inc_mask));
        vmaxvq_u8(error) == 0
    }

    // ---- utf8_to_utf16 (NEON) ------------------------------------------------------------------

    #[target_feature(enable = "neon")]
    pub(super) unsafe fn utf8_to_utf16_neon(
        src: *const u8,
        len: usize,
        dst: *mut u16,
        fatal: bool,
        stream: bool,
    ) -> Utf8DecodeStatus {
        let mut i = 0usize;
        let mut o = 0usize;

        let c_f0 = vdupq_n_u8(0xF0);
        let c_e0 = vdupq_n_u8(0xE0);
        let c_ed = vdupq_n_u8(0xED);
        let c_c0 = vdupq_n_u8(0xC0);
        let c_80 = vdupq_n_u8(0x80);
        let c_a0 = vdupq_n_u8(0xA0);
        let c_0f = vdupq_n_u8(0x0F);
        let c_3f = vdupq_n_u8(0x3F);
        let c_c2 = vdupq_n_u8(0xC2);
        let c_df = vdupq_n_u8(0xDF);
        let c_1c = vdupq_n_u8(0x1C);

        while i < len {
            // SAFETY: `i < len`.
            let b0 = unsafe { *src.add(i) };
            if b0 < 0x80 {
                while i + 16 <= len {
                    // SAFETY: `i + 16 <= len`.
                    let v = unsafe { vld1q_u8(src.add(i)) };
                    if vmaxvq_u8(v) >= 0x80 {
                        break;
                    }
                    let lo = vmovl_u8(vget_low_u8(v));
                    let hi = vmovl_u8(vget_high_u8(v));
                    // SAFETY: `o + 16 <= len`.
                    unsafe {
                        vst1q_u16(dst.add(o), lo);
                        vst1q_u16(dst.add(o + 8), hi);
                    }
                    i += 16;
                    o += 16;
                }
                if i < len {
                    // SAFETY: `i < len`.
                    let b = unsafe { *src.add(i) };
                    if b < 0x80 {
                        // SAFETY: `o < len`.
                        unsafe { *dst.add(o) = u16::from(b) };
                        i += 1;
                        o += 1;
                    }
                }
                continue;
            }
            // Fast 3-byte CJK/BMP path: 48 UTF-8 bytes -> 16 UTF-16 code units via vld3q/vst2q!
            if (b0 & 0xF0) == 0xE0 && i + 48 <= len {
                while i + 48 <= len {
                    // SAFETY: `i + 48 <= len`.
                    let uint8x16x3_t(v0, v1, v2) = unsafe { vld3q_u8(src.add(i)) };
                    let ok0 = vceqq_u8(vandq_u8(v0, c_f0), c_e0);
                    let ok1 = vceqq_u8(vandq_u8(v1, c_c0), c_80);
                    let ok2 = vceqq_u8(vandq_u8(v2, c_c0), c_80);
                    let overlong = vandq_u8(vceqq_u8(v0, c_e0), vcltq_u8(v1, c_a0));
                    let surrogate = vandq_u8(vceqq_u8(v0, c_ed), vcgeq_u8(v1, c_a0));
                    let all_ok = vbicq_u8(
                        vandq_u8(vandq_u8(ok0, ok1), ok2),
                        vorrq_u8(overlong, surrogate),
                    );
                    if vminvq_u8(all_ok) != 0xFF {
                        break;
                    }
                    let hi_byte =
                        vorrq_u8(vshlq_n_u8::<4>(v0), vandq_u8(vshrq_n_u8::<2>(v1), c_0f));
                    let lo_byte = vorrq_u8(vshlq_n_u8::<6>(v1), vandq_u8(v2, c_3f));
                    // SAFETY: 48 input bytes -> 16 u16s (32 bytes); little-endian `[lo, hi]`.
                    unsafe {
                        vst2q_u8(dst.add(o).cast::<u8>(), uint8x16x2_t(lo_byte, hi_byte));
                    }
                    i += 48;
                    o += 16;
                }
                if i >= len {
                    break;
                }
            } else if (b0 & 0xE0) == 0xC0 && i + 32 <= len {
                while i + 32 <= len {
                    // SAFETY: `i + 32 <= len`.
                    let uint8x16x2_t(v0, v1) = unsafe { vld2q_u8(src.add(i)) };
                    let ok0 = vandq_u8(vcgeq_u8(v0, c_c2), vcleq_u8(v0, c_df));
                    let ok1 = vceqq_u8(vandq_u8(v1, c_c0), c_80);
                    if vminvq_u8(vandq_u8(ok0, ok1)) != 0xFF {
                        break;
                    }
                    let hi_byte = vshrq_n_u8::<2>(vandq_u8(v0, c_1c));
                    let lo_byte = vorrq_u8(vshlq_n_u8::<6>(v0), vandq_u8(v1, c_3f));
                    // SAFETY: 32 input bytes -> 16 u16s (32 bytes); little-endian `[lo, hi]`.
                    unsafe {
                        vst2q_u8(dst.add(o).cast::<u8>(), uint8x16x2_t(lo_byte, hi_byte));
                    }
                    i += 32;
                    o += 16;
                }
                if i >= len {
                    break;
                }
            }
            // SAFETY: `i < len` and `o <= i`.
            match unsafe {
                scalar::utf8_to_utf16_step(src, len, dst, &mut i, &mut o, fatal, stream)
            } {
                Ok(None) => {}
                Ok(Some((pending, pending_len))) => {
                    return Utf8DecodeStatus::Ok {
                        written: o,
                        pending,
                        pending_len,
                    };
                }
                Err(()) => return Utf8DecodeStatus::Fatal,
            }
        }
        Utf8DecodeStatus::Ok {
            written: o,
            pending: [0; 3],
            pending_len: 0,
        }
    }

    // ---- utf16_to_utf8 (NEON) ------------------------------------------------------------------

    #[target_feature(enable = "neon")]
    pub(super) unsafe fn utf16_to_utf8_neon(
        units: &[u16],
        room: usize,
        out: &mut Vec<u8>,
    ) -> usize {
        let len = units.len();
        let src = units.as_ptr();
        let mut i = 0usize;
        let mut written = 0usize;

        let c_08 = vdupq_n_u8(0x08);
        let c_f8 = vdupq_n_u8(0xF8);
        let c_d8 = vdupq_n_u8(0xD8);
        let c_e0 = vdupq_n_u8(0xE0);
        let c_80 = vdupq_n_u8(0x80);
        let c_0f = vdupq_n_u8(0x0F);
        let c_3f = vdupq_n_u8(0x3F);

        while i < len {
            let u0 = units[i];
            if u0 < 0x80 && i + 16 <= len && room - written >= 16 {
                let batch = ((len - i) / 16).min((room - written) / 16);
                out.reserve(batch * 16);
                let cur0 = out.len();
                let dst_base = out.as_mut_ptr();
                let mut done = 0usize;
                while done < batch {
                    // SAFETY: `i + 16 <= len`.
                    let (a, b) = unsafe { (vld1q_u16(src.add(i)), vld1q_u16(src.add(i + 8))) };
                    if vmaxvq_u16(vorrq_u16(a, b)) >= 0x80 {
                        break;
                    }
                    let bytes = vcombine_u8(vmovn_u16(a), vmovn_u16(b));
                    // SAFETY: `out.reserve(batch * 16)` ensures room for all `batch` writes.
                    unsafe { vst1q_u8(dst_base.add(cur0 + done * 16), bytes) };
                    i += 16;
                    done += 1;
                }
                let added = done * 16;
                // SAFETY: `added` bytes were initialized in `out`'s spare capacity.
                unsafe { out.set_len(cur0 + added) };
                written += added;
                if i >= len {
                    break;
                }
            } else if u0 >= 0x0800
                && (u0 & 0xF800) != 0xD800
                && i + 16 <= len
                && room - written >= 48
            {
                // 16 UTF-16 CJK/BMP chars -> 48 UTF-8 bytes in ~14 NEON instructions!
                let batch = ((len - i) / 16).min((room - written) / 48);
                out.reserve(batch * 48);
                let cur0 = out.len();
                let dst_base = out.as_mut_ptr();
                let mut done = 0usize;
                while done < batch {
                    // SAFETY: `i + 16 <= len` (32 bytes); little-endian `(lo, hi)`.
                    let uint8x16x2_t(lo, hi) = unsafe { vld2q_u8(src.add(i).cast::<u8>()) };
                    let ge_0800 = vcgeq_u8(hi, c_08);
                    let not_surr = vmvnq_u8(vceqq_u8(vandq_u8(hi, c_f8), c_d8));
                    if vminvq_u8(vandq_u8(ge_0800, not_surr)) != 0xFF {
                        break;
                    }
                    let b0 = vorrq_u8(c_e0, vshrq_n_u8::<4>(hi));
                    let b1 = vorrq_u8(
                        c_80,
                        vorrq_u8(vshlq_n_u8::<2>(vandq_u8(hi, c_0f)), vshrq_n_u8::<6>(lo)),
                    );
                    let b2 = vorrq_u8(c_80, vandq_u8(lo, c_3f));
                    // SAFETY: `out.reserve(batch * 48)` ensures room for all `batch` writes.
                    unsafe {
                        vst3q_u8(dst_base.add(cur0 + done * 48), uint8x16x3_t(b0, b1, b2));
                    }
                    i += 16;
                    done += 1;
                }
                let added = done * 48;
                // SAFETY: `added` bytes were initialized in `out`'s spare capacity.
                unsafe { out.set_len(cur0 + added) };
                written += added;
                if i >= len {
                    break;
                }
            }
            if !scalar::utf16_to_utf8_step(units, &mut i, room, &mut written, out) {
                break;
            }
        }
        i
    }

    // ---- utf16_narrow_latin1 -------------------------------------------------------------------

    #[target_feature(enable = "neon")]
    pub(super) unsafe fn utf16_narrow_latin1_neon(units: &[u16], dst: &mut [u8]) -> bool {
        let len = units.len();
        let src = units.as_ptr();
        let out = dst.as_mut_ptr();
        let mut i = 0;
        while i + 16 <= len {
            // SAFETY: `i + 16 <= len`.
            let (a, b) = unsafe { (vld1q_u16(src.add(i)), vld1q_u16(src.add(i + 8))) };
            if vmaxvq_u16(vorrq_u16(a, b)) > 0xFF {
                return false;
            }
            let bytes = vcombine_u8(vmovn_u16(a), vmovn_u16(b));
            // SAFETY: `i + 16 <= dst.len()`.
            unsafe { vst1q_u8(out.add(i), bytes) };
            i += 16;
        }
        scalar::utf16_narrow_latin1(&units[i..], &mut dst[i..])
    }

    // ---- base64_encode (NEON 48B -> 64B) -------------------------------------------------------

    #[target_feature(enable = "neon")]
    pub(super) unsafe fn base64_encode_neon(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        url_safe: bool,
        pad: bool,
    ) -> usize {
        let mut i = 0usize;
        let mut o = 0usize;
        if len >= 48 {
            let lut = load_table64(if url_safe { BASE64_URL } else { BASE64_STD });
            let c_3f = vdupq_n_u8(0x3F);
            while i + 48 <= len {
                // SAFETY: `i + 48 <= len`.
                let uint8x16x3_t(a, b, c) = unsafe { vld3q_u8(src.add(i)) };
                let i0 = vshrq_n_u8::<2>(a);
                let i1 = vandq_u8(vsliq_n_u8::<4>(vshrq_n_u8::<4>(b), a), c_3f);
                let i2 = vandq_u8(vsliq_n_u8::<2>(vshrq_n_u8::<6>(c), b), c_3f);
                let i3 = vandq_u8(c, c_3f);

                let o0 = vqtbl4q_u8(lut, i0);
                let o1 = vqtbl4q_u8(lut, i1);
                let o2 = vqtbl4q_u8(lut, i2);
                let o3 = vqtbl4q_u8(lut, i3);
                // SAFETY: 48 input bytes produce 64 output bytes.
                unsafe { vst4q_u8(dst.add(o), uint8x16x4_t(o0, o1, o2, o3)) };
                i += 48;
                o += 64;
            }
        }
        // SAFETY: remaining bytes fit within caller's `dst`.
        unsafe { scalar::base64_encode_tail(src, len, dst, i, o, url_safe, pad) }
    }

    // ---- base64_decode (NEON 64B -> 48B via vqtbl4q_u8 + vqtbx4q_u8) ---------------------------

    /// Lookup table for `0..64` (stores sextet `0..63`, or `0x80` for invalid).
    const fn make_lut_lo(node: bool) -> [u8; 64] {
        let mut t = [0x80u8; 64];
        let mut c = b'0';
        while c <= b'9' {
            t[c as usize] = c - b'0' + 52;
            c += 1;
        }
        t[b'+' as usize] = 62;
        t[b'/' as usize] = 63;
        if node {
            t[b'-' as usize] = 62;
        }
        t
    }

    /// Lookup table for `64..128` (indexed by `c - 64`; stores sextet `0..63`, or `0x80` for invalid).
    const fn make_lut_hi(node: bool) -> [u8; 64] {
        let mut t = [0x80u8; 64];
        let mut c = b'A';
        while c <= b'Z' {
            t[(c - 64) as usize] = c - b'A';
            c += 1;
        }
        let mut c = b'a';
        while c <= b'z' {
            t[(c - 64) as usize] = c - b'a' + 26;
            c += 1;
        }
        if node {
            t[(b'_' - 64) as usize] = 63;
        }
        t
    }

    static B64_NEON_LO_STD: [u8; 64] = make_lut_lo(false);
    static B64_NEON_HI_STD: [u8; 64] = make_lut_hi(false);
    static B64_NEON_LO_NODE: [u8; 64] = make_lut_lo(true);
    static B64_NEON_HI_NODE: [u8; 64] = make_lut_hi(true);

    #[target_feature(enable = "neon")]
    unsafe fn base64_decode_prefix_neon<const NODE: bool>(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        room: usize,
    ) -> (usize, usize) {
        let mut i = 0usize;
        let mut o = 0usize;
        if len >= 64 && room >= 48 {
            let lut_lo = load_table64(if NODE {
                &B64_NEON_LO_NODE
            } else {
                &B64_NEON_LO_STD
            });
            let lut_hi = load_table64(if NODE {
                &B64_NEON_HI_NODE
            } else {
                &B64_NEON_HI_STD
            });
            let c_64 = vdupq_n_u8(64);

            // 2x unrolled: 128 input bytes -> 96 output bytes with 1 `vmaxvq_u8` check.
            // Speculatively stores into `dst[o..o+96]`; on invalid byte breaks without advancing
            // `(i, o)` so the 64B loop + scalar tail handles the exact failure position.
            while i + 128 <= len && o + 96 <= room {
                // SAFETY: `i + 128 <= len`.
                let uint8x16x4_t(v0, v1, v2, v3) = unsafe { vld4q_u8(src.add(i)) };
                let s0 = vqtbx4q_u8(vqtbl4q_u8(lut_lo, v0), lut_hi, vsubq_u8(v0, c_64));
                let s1 = vqtbx4q_u8(vqtbl4q_u8(lut_lo, v1), lut_hi, vsubq_u8(v1, c_64));
                let s2 = vqtbx4q_u8(vqtbl4q_u8(lut_lo, v2), lut_hi, vsubq_u8(v2, c_64));
                let s3 = vqtbx4q_u8(vqtbl4q_u8(lut_lo, v3), lut_hi, vsubq_u8(v3, c_64));
                let b0 = vorrq_u8(vshlq_n_u8::<2>(s0), vshrq_n_u8::<4>(s1));
                let b1 = vorrq_u8(vshlq_n_u8::<4>(s1), vshrq_n_u8::<2>(s2));
                let b2 = vorrq_u8(vshlq_n_u8::<6>(s2), s3);
                // SAFETY: `o + 96 <= room`.
                unsafe { vst3q_u8(dst.add(o), uint8x16x3_t(b0, b1, b2)) };
                let e0 = vorrq_u8(
                    vorrq_u8(vorrq_u8(s0, v0), vorrq_u8(s1, v1)),
                    vorrq_u8(vorrq_u8(s2, v2), vorrq_u8(s3, v3)),
                );

                // SAFETY: `i + 128 <= len`.
                let uint8x16x4_t(u0, u1, u2, u3) = unsafe { vld4q_u8(src.add(i + 64)) };
                let t0 = vqtbx4q_u8(vqtbl4q_u8(lut_lo, u0), lut_hi, vsubq_u8(u0, c_64));
                let t1 = vqtbx4q_u8(vqtbl4q_u8(lut_lo, u1), lut_hi, vsubq_u8(u1, c_64));
                let t2 = vqtbx4q_u8(vqtbl4q_u8(lut_lo, u2), lut_hi, vsubq_u8(u2, c_64));
                let t3 = vqtbx4q_u8(vqtbl4q_u8(lut_lo, u3), lut_hi, vsubq_u8(u3, c_64));
                let d0 = vorrq_u8(vshlq_n_u8::<2>(t0), vshrq_n_u8::<4>(t1));
                let d1 = vorrq_u8(vshlq_n_u8::<4>(t1), vshrq_n_u8::<2>(t2));
                let d2 = vorrq_u8(vshlq_n_u8::<6>(t2), t3);
                // SAFETY: `o + 96 <= room`.
                unsafe { vst3q_u8(dst.add(o + 48), uint8x16x3_t(d0, d1, d2)) };
                let e1 = vorrq_u8(
                    vorrq_u8(vorrq_u8(t0, u0), vorrq_u8(t1, u1)),
                    vorrq_u8(vorrq_u8(t2, u2), vorrq_u8(t3, u3)),
                );

                if vmaxvq_u8(vorrq_u8(e0, e1)) >= 0x80 {
                    break;
                }
                i += 128;
                o += 96;
            }
            while i + 64 <= len && o + 48 <= room {
                // SAFETY: `i + 64 <= len`.
                let uint8x16x4_t(v0, v1, v2, v3) = unsafe { vld4q_u8(src.add(i)) };
                let s0 = vqtbx4q_u8(vqtbl4q_u8(lut_lo, v0), lut_hi, vsubq_u8(v0, c_64));
                let s1 = vqtbx4q_u8(vqtbl4q_u8(lut_lo, v1), lut_hi, vsubq_u8(v1, c_64));
                let s2 = vqtbx4q_u8(vqtbl4q_u8(lut_lo, v2), lut_hi, vsubq_u8(v2, c_64));
                let s3 = vqtbx4q_u8(vqtbl4q_u8(lut_lo, v3), lut_hi, vsubq_u8(v3, c_64));
                let err = vorrq_u8(
                    vorrq_u8(vorrq_u8(s0, v0), vorrq_u8(s1, v1)),
                    vorrq_u8(vorrq_u8(s2, v2), vorrq_u8(s3, v3)),
                );
                if vmaxvq_u8(err) >= 0x80 {
                    break;
                }
                let b0 = vorrq_u8(vshlq_n_u8::<2>(s0), vshrq_n_u8::<4>(s1));
                let b1 = vorrq_u8(vshlq_n_u8::<4>(s1), vshrq_n_u8::<2>(s2));
                let b2 = vorrq_u8(vshlq_n_u8::<6>(s2), s3);
                // SAFETY: `o + 48 <= room`.
                unsafe { vst3q_u8(dst.add(o), uint8x16x3_t(b0, b1, b2)) };
                i += 64;
                o += 48;
            }
        }
        (i, o)
    }

    #[target_feature(enable = "neon")]
    pub(super) unsafe fn base64_decode_forgiving_neon(
        src: *const u8,
        len: usize,
        dst: *mut u8,
    ) -> Result<usize, Base64Error> {
        let room = super::base64_decoded_max_len(len);
        // SAFETY: caller guarantees valid buffers; NEON available.
        let (i, o) = unsafe { base64_decode_prefix_neon::<false>(src, len, dst, room) };
        // SAFETY: `(i, o)` is 4-sextet aligned within `src[..len]` and `dst[..room]`.
        unsafe { scalar::base64_decode_forgiving_tail(src, len, dst, i, o) }
    }

    #[target_feature(enable = "neon")]
    pub(super) unsafe fn base64_decode_node_neon(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        room: usize,
    ) -> usize {
        // SAFETY: caller guarantees valid buffers; NEON available.
        let (i, o) = unsafe { base64_decode_prefix_neon::<true>(src, len, dst, room) };
        // SAFETY: `i <= len` and `o <= room` within caller's buffers.
        unsafe { scalar::base64_decode_node_tail(src, len, dst, room, i, o) }
    }

    // ---- hex_encode & hex_decode (NEON) --------------------------------------------------------

    #[target_feature(enable = "neon")]
    pub(super) unsafe fn hex_encode_neon(src: *const u8, len: usize, dst: *mut u8) {
        let mut i = 0usize;
        if len >= 16 {
            let lut = load_table16(HEX_LOWER);
            let nib = vdupq_n_u8(0x0F);
            while i + 16 <= len {
                // SAFETY: `i + 16 <= len`.
                let v = unsafe { vld1q_u8(src.add(i)) };
                let hi = vqtbl1q_u8(lut, vshrq_n_u8::<4>(v));
                let lo = vqtbl1q_u8(lut, vandq_u8(v, nib));
                // SAFETY: `2 * (i + 16) <= 2 * len`.
                unsafe { vst2q_u8(dst.add(i * 2), uint8x16x2_t(hi, lo)) };
                i += 16;
            }
        }
        // SAFETY: remaining bytes valid.
        unsafe { scalar::hex_encode_tail(src, len, dst, i) };
    }

    #[target_feature(enable = "neon")]
    pub(super) unsafe fn hex_decode_neon(src: *const u8, dst: *mut u8, pairs: usize) -> usize {
        let mut i = 0usize;
        if pairs >= 16 {
            let c_0 = vdupq_n_u8(b'0');
            let c_10 = vdupq_n_u8(10);
            let c_20 = vdupq_n_u8(0x20);
            let c_a = vdupq_n_u8(b'a');
            let c_6 = vdupq_n_u8(6);

            while i + 16 <= pairs {
                // SAFETY: `(i + 16) * 2 <= pairs * 2`.
                let uint8x16x2_t(hi_c, lo_c) = unsafe { vld2q_u8(src.add(i * 2)) };

                let hd = vsubq_u8(hi_c, c_0);
                let h_is_d = vcltq_u8(hd, c_10);
                let ha = vsubq_u8(vorrq_u8(hi_c, c_20), c_a);
                let h_is_a = vcltq_u8(ha, c_6);
                let h_ok = vorrq_u8(h_is_d, h_is_a);

                let ld = vsubq_u8(lo_c, c_0);
                let l_is_d = vcltq_u8(ld, c_10);
                let la = vsubq_u8(vorrq_u8(lo_c, c_20), c_a);
                let l_is_a = vcltq_u8(la, c_6);
                let l_ok = vorrq_u8(l_is_d, l_is_a);

                if vminvq_u8(vandq_u8(h_ok, l_ok)) != 0xFF {
                    break;
                }
                let h_nib = vbslq_u8(h_is_d, hd, vaddq_u8(ha, c_10));
                let l_nib = vbslq_u8(l_is_d, ld, vaddq_u8(la, c_10));
                // SAFETY: `i + 16 <= pairs`.
                unsafe { vst1q_u8(dst.add(i), vorrq_u8(vshlq_n_u8::<4>(h_nib), l_nib)) };
                i += 16;
            }
        }
        // SAFETY: remaining pairs valid.
        unsafe { scalar::hex_decode_tail(src, dst, pairs, i) }
    }
}

// ---- exhaustive unit tests against scalar oracles ----------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    fn utf8_lossy_oracle(bytes: &[u8]) -> Vec<u16> {
        String::from_utf8_lossy(bytes).encode_utf16().collect()
    }

    fn utf8_stream_oracle(bytes: &[u8], fatal: bool, stream: bool) -> Utf8DecodeStatus {
        let mut dst = vec![0u16; bytes.len()];
        // SAFETY: `dst.len() == bytes.len()`.
        let status = unsafe {
            scalar::utf8_to_utf16_raw(bytes.as_ptr(), bytes.len(), dst.as_mut_ptr(), fatal, stream)
        };
        if !fatal && !stream {
            let Utf8DecodeStatus::Ok { written, .. } = status else {
                panic!("non-fatal cannot fail");
            };
            assert_eq!(&dst[..written], &utf8_lossy_oracle(bytes));
        }
        status
    }

    #[test]
    fn ascii_every_length_and_position() {
        for len in 0..=260 {
            let mut buf = vec![b'a'; len];
            assert!(is_ascii(&buf), "all ascii len={len}");
            let mut out = vec![0u8; len];
            assert_eq!(copy_if_ascii(&buf, &mut out), len);
            assert_eq!(out, buf);
            let mut out_v = Vec::new();
            assert_eq!(copy_if_ascii_vec(&buf, &mut out_v), len);
            assert_eq!(out_v, buf);

            for pos in [0, 1, len / 2, len.saturating_sub(1)] {
                if pos < len {
                    buf[pos] = 0x80;
                    assert!(!is_ascii(&buf), "len={len} pos={pos}");
                    let mut out = vec![0xFFu8; len];
                    let got = copy_if_ascii(&buf, &mut out);
                    assert_eq!(got, pos, "copy_if_ascii len={len} pos={pos}");
                    assert_eq!(&out[..pos], &buf[..pos]);
                    buf[pos] = b'a';
                }
            }
        }
        // Test every alignment offset 0..64.
        let mut big = vec![b'z'; 320];
        for off in 0..64 {
            assert!(is_ascii(&big[off..]));
        }
        big[200] = 0xFF;
        for off in 0..64 {
            assert!(!is_ascii(&big[off..]));
            let mut dst = vec![0u8; big.len() - off];
            assert_eq!(copy_if_ascii(&big[off..], &mut dst), 200 - off);
        }
    }

    #[test]
    fn latin1_to_utf8_matches_the_text_of_std() {
        let check = |src: &[u8]| {
            let want: String = src.iter().map(|&c| char::from(c)).collect();
            let mut out = b"before".to_vec();
            latin1_to_utf8_vec(src, &mut out);
            assert_eq!(&out[..6], b"before");
            assert_eq!(&out[6..], want.as_bytes(), "{src:?}");
            let mut plain = vec![0; src.len() * 2];
            // SAFETY: `plain` has 2 bytes for each char.
            let n =
                unsafe { scalar::latin1_to_utf8_raw(src.as_ptr(), src.len(), plain.as_mut_ptr()) };
            assert_eq!(&plain[..n], want.as_bytes());
        };
        // Every char, and every mask of a block of 16.
        let all: Vec<u8> = (0..=255).collect();
        check(&all);
        for mask in 0..=0xFFFF_u32 {
            if cfg!(miri) && mask % 997 != 0 {
                continue;
            }
            let block: [u8; 16] = core::array::from_fn(|i| {
                let c = (mask as usize * 7 + i * 13) as u8;
                if mask >> i & 1 != 0 {
                    c | 0x80
                } else {
                    c & 0x7F
                }
            });
            check(&block);
        }
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for len in 0..=200 {
            for share in [0, 1, 8, 15, 16] {
                let text: Vec<u8> = (0..len)
                    .map(|_| {
                        let c = rng.next() as u8;
                        if rng.below(16) < share {
                            c | 0x80
                        } else {
                            c & 0x7F
                        }
                    })
                    .collect();
                check(&text);
                check(&text[len.min(3)..]);
            }
        }
    }

    #[test]
    fn utf8_validation_exhaustive_edges_and_boundaries() {
        // Every single byte 0..=255.
        for b in 0..=255u8 {
            assert_eq!(
                is_utf8(&[b]),
                core::str::from_utf8(&[b]).is_ok(),
                "single byte {b:#04x}"
            );
        }
        // Every 2-byte pair at all boundary offsets 0..=130.
        let interesting: &[&[u8]] = &[
            b"",
            b"a",
            b"hello world",
            "你好世界测试性能基准字符串中文编码".as_bytes(),
            "éüñΩλЖЯאב".as_bytes(),
            "😀🚀🎉𐐷𤭢".as_bytes(),
            // Overlong 2-byte
            &[0xC0, 0x80],
            &[0xC0, 0xAF],
            &[0xC1, 0xBF],
            // Valid 2-byte boundaries
            &[0xC2, 0x80],
            &[0xDF, 0xBF],
            // Overlong 3-byte
            &[0xE0, 0x80, 0x80],
            &[0xE0, 0x9F, 0xBF],
            &[0xE0, 0xA0, 0x80], // valid U+0800
            // Surrogates
            &[0xED, 0x9F, 0xBF], // valid U+D7FF
            &[0xED, 0xA0, 0x80], // U+D800 invalid
            &[0xED, 0xBF, 0xBF], // U+DFFF invalid
            &[0xEE, 0x80, 0x80], // valid U+E000
            // Overlong 4-byte & >U+10FFFF
            &[0xF0, 0x80, 0x80, 0x80],
            &[0xF0, 0x8F, 0xBF, 0xBF],
            &[0xF0, 0x90, 0x80, 0x80], // valid U+10000
            &[0xF4, 0x8F, 0xBF, 0xBF], // valid U+10FFFF
            &[0xF4, 0x90, 0x80, 0x80], // U+110000 invalid
            &[0xF5, 0x80, 0x80, 0x80],
            &[0xFF, 0x80, 0x80, 0x80],
            // Stray continuation & truncated sequences
            &[0x80],
            &[0xBF],
            &[0xC2],
            &[0xE0],
            &[0xE0, 0xA0],
            &[0xE2, 0x82],
            &[0xF0],
            &[0xF0, 0x9F],
            &[0xF0, 0x9F, 0x98],
            // Broken sequences followed by ASCII
            &[0xE2, 0x41, 0x80],
            &[0xE2, 0xE2, 0x80],
            &[0xF0, 0x9F, 0x41, 0x80],
            &[0xF0, 0x9F, 0x98, 0x41],
            &[0xF0, 0x9F, 0x98, 0x80, 0x80],
        ];
        // Place every pattern across chunk boundaries (15, 16, 17, 31, 32, 33, 63, 64, 65, 128).
        for pat in interesting {
            for pre in [
                0, 1, 13, 14, 15, 16, 29, 30, 31, 32, 61, 62, 63, 64, 127, 128,
            ] {
                for post in [0, 1, 3, 16, 32, 64, 128] {
                    let mut v = vec![b'x'; pre];
                    v.extend_from_slice(pat);
                    v.extend(core::iter::repeat_n(b'y', post));
                    let want = core::str::from_utf8(&v).is_ok();
                    assert_eq!(
                        is_utf8(&v),
                        want,
                        "is_utf8 mismatch pat={pat:02x?} pre={pre} post={post}"
                    );
                    // Also test non-ASCII prefix (Chinese) right before pattern + ASCII tail!
                    let mut cjk = "你好世界测试编码".repeat(pre / 3 + 1).into_bytes();
                    cjk.truncate((pre / 3) * 3);
                    cjk.extend_from_slice(pat);
                    cjk.extend(core::iter::repeat_n(b'z', post));
                    let want_cjk = core::str::from_utf8(&cjk).is_ok();
                    assert_eq!(
                        is_utf8(&cjk),
                        want_cjk,
                        "is_utf8 CJK prefix mismatch pat={pat:02x?} pre={pre} post={post}"
                    );
                }
            }
        }
        // Verify all 256*256 2-byte combinations.
        for a in 0..=255u8 {
            for b in 0..=255u8 {
                let s = [a, b];
                assert_eq!(is_utf8(&s), core::str::from_utf8(&s).is_ok(), "{s:02x?}");
            }
        }
    }

    #[test]
    fn utf8_early_invalid_in_large_buffers() {
        // Invalid byte at early/mid/late offsets followed by long ASCII or CJK tails exercises
        // the early-exit error checks in all SIMD validators.
        const LEN: usize = 16 * 1024;
        let offsets = [
            0,
            1,
            31,
            32,
            63,
            64,
            127,
            128,
            255,
            256,
            4095,
            4096,
            5000,
            LEN - 1,
        ];
        for &pos in &offsets {
            // Invalid byte followed by pure ASCII.
            let mut ascii_tail = vec![b'a'; LEN];
            ascii_tail[pos] = 0xFF;
            assert!(!is_utf8(&ascii_tail), "ascii_tail pos={pos}");

            // Truncated lead byte right before pure ASCII.
            let mut trunc_ascii = vec![b'a'; LEN];
            trunc_ascii[pos] = 0xE4;
            assert!(!is_utf8(&trunc_ascii), "trunc_ascii pos={pos}");

            // Invalid byte embedded in 3-byte CJK stream.
            let mut cjk = "你好世界测试编码".repeat(LEN / 24 + 2).into_bytes();
            cjk.truncate((LEN / 3) * 3);
            assert!(is_utf8(&cjk));
            let cjk_pos = pos.min(cjk.len() - 1);
            cjk[cjk_pos] = 0xFF;
            assert!(!is_utf8(&cjk), "cjk pos={cjk_pos}");

            #[cfg(target_arch = "x86_64")]
            {
                // SAFETY: SSE2 baseline; sub-backends guarded by runtime feature checks.
                unsafe {
                    assert!(!x86::is_utf8_sse2(&ascii_tail));
                    assert!(!x86::is_utf8_sse2(&cjk));
                    if features() & HAS_SSSE3 != 0 {
                        assert!(!x86::is_utf8_ssse3(&ascii_tail));
                        assert!(!x86::is_utf8_ssse3(&trunc_ascii));
                        assert!(!x86::is_utf8_ssse3(&cjk));
                    }
                    if features() & HAS_AVX2 != 0 {
                        assert!(!x86::is_utf8_avx2(&ascii_tail));
                        assert!(!x86::is_utf8_avx2(&trunc_ascii));
                        assert!(!x86::is_utf8_avx2(&cjk));
                    }
                    if features() & HAS_AVX512BW != 0 {
                        assert!(!x86::is_utf8_avx512(&ascii_tail));
                        assert!(!x86::is_utf8_avx512(&trunc_ascii));
                        assert!(!x86::is_utf8_avx512(&cjk));
                    }
                }
            }
        }
    }

    #[test]
    fn utf8_to_utf16_matches_oracle_all_modes() {
        let mut rng = Rng(0xDEAD_BEEF_CAFE_BABE);
        let s_cjk = "你好世界测试性能基准字符串中文编码".repeat(20);
        let s_2b = "éüñΩλЖЯאב".repeat(30);
        let s_mix = "abc你好é😀def世界🚀".repeat(15);
        let samples: &[&[u8]] = &[
            b"",
            b"hello world 0123456789abcdef0123456789abcdef",
            s_cjk.as_bytes(),
            s_2b.as_bytes(),
            s_mix.as_bytes(),
            &[0xF0, 0x8F, 0x92],
            &[0xF0, 0x9F, 0x41],
            &[0xF0, 0x9F, 0x92],
            &[0xED, 0xA0, 0x80],
            &[0xC0, 0x80],
            &[0xE0, 0x80, 0x80],
            &[0xE0, 0x9F, 0xBF],
            &[0xE0, 0xA0, 0x80],
            &[0xED, 0x9F, 0xBF],
            &[0xEE, 0x80, 0x80],
        ];
        for &s in samples {
            for fatal in [false, true] {
                for stream in [false, true] {
                    let mut out = Vec::new();
                    let got = utf8_to_utf16_into_vec(s, &mut out, fatal, stream);
                    let mut oracle_buf = vec![0u16; s.len()];
                    // SAFETY: `oracle_buf.len() == s.len()`.
                    let want = unsafe {
                        scalar::utf8_to_utf16_raw(
                            s.as_ptr(),
                            s.len(),
                            oracle_buf.as_mut_ptr(),
                            fatal,
                            stream,
                        )
                    };
                    assert_eq!(got, want, "status mismatch fatal={fatal} stream={stream}");
                    if let Utf8DecodeStatus::Ok { written, .. } = got {
                        assert_eq!(out, oracle_buf[..written]);
                    } else {
                        assert!(out.is_empty());
                    }
                }
            }
        }
        // Inject invalid 3-byte overlong/surrogate inside long CJK buffer at every position 0..64.
        let base = "你好世界测试性能基准字符串中文编码".repeat(6).into_bytes();
        for &bad in &[
            [0xE0, 0x80, 0x80],
            [0xE0, 0x9F, 0xBF],
            [0xED, 0xA0, 0x80],
            [0xED, 0xBF, 0xBF],
            [0xE4, 0x41, 0xA0],
            [0xE4, 0xBD, 0x41],
        ] {
            for pos in (0..64).step_by(3) {
                let mut v = base.clone();
                v[pos..pos + 3].copy_from_slice(&bad);
                let mut out = Vec::new();
                let got = utf8_to_utf16_into_vec(&v, &mut out, false, false);
                let want = utf8_lossy_oracle(&v);
                assert_eq!(
                    got,
                    Utf8DecodeStatus::Ok {
                        written: want.len(),
                        pending: [0; 3],
                        pending_len: 0
                    }
                );
                assert_eq!(out, want);
                let mut fatal_out = Vec::new();
                assert_eq!(
                    utf8_to_utf16_into_vec(&v, &mut fatal_out, true, false),
                    Utf8DecodeStatus::Fatal
                );
            }
        }
        // Random fuzz across mixed valid/invalid bytes.
        for _ in 0..500 {
            let len = rng.below(200);
            let mut v = Vec::with_capacity(len);
            while v.len() < len {
                match rng.below(6) {
                    0 => v.push((rng.next() & 0x7F) as u8),
                    1 => v.extend_from_slice("é".as_bytes()),
                    2 => v.extend_from_slice("你".as_bytes()),
                    3 => v.extend_from_slice("😀".as_bytes()),
                    _ => v.push(rng.next() as u8),
                }
            }
            v.truncate(len);
            for fatal in [false, true] {
                for stream in [false, true] {
                    let want = utf8_stream_oracle(&v, fatal, stream);
                    let mut out = Vec::new();
                    let got = utf8_to_utf16_into_vec(&v, &mut out, fatal, stream);
                    assert_eq!(got, want);
                    if !fatal && !stream {
                        assert_eq!(out, utf8_lossy_oracle(&v));
                    }
                }
            }
        }
    }

    #[test]
    fn utf16_to_utf8_matches_oracle_all_rooms() {
        let mut rng = Rng(0x1234_5678_9ABC_DEF0);
        let texts = [
            "hello world 0123456789abcdef0123456789abcdef".to_string(),
            "你好世界测试性能基准字符串中文编码".repeat(10),
            "abc你好é😀def世界🚀".repeat(8),
        ];
        for t in &texts {
            let units: Vec<u16> = t.encode_utf16().collect();
            for room in [
                0,
                1,
                2,
                3,
                4,
                15,
                16,
                23,
                24,
                25,
                47,
                48,
                49,
                100,
                usize::MAX,
            ] {
                let mut got = Vec::new();
                let read = utf16_to_utf8_lossy(&units, room, &mut got);
                let mut want = Vec::new();
                let want_read = scalar::utf16_to_utf8(&units, room, &mut want);
                assert_eq!((read, got), (want_read, want), "room={room}");
            }
        }
        // Surrogates embedded inside long CJK arrays at every offset 0..32.
        let base_units: Vec<u16> = "你好世界测试性能基准字符串中文编码"
            .repeat(4)
            .encode_utf16()
            .collect();
        for &surr in &[
            0xD800u16, 0xDBFF, 0xDC00, 0xDFFF, 0x0041, 0x00E9, 0x07FF, 0x0800,
        ] {
            for pos in 0..32 {
                let mut u = base_units.clone();
                u[pos] = surr;
                let mut got = Vec::new();
                let read = utf16_to_utf8_lossy(&u, usize::MAX, &mut got);
                let mut want = Vec::new();
                let want_read = scalar::utf16_to_utf8(&u, usize::MAX, &mut want);
                assert_eq!((read, got), (want_read, want), "surr={surr:#06x} pos={pos}");
            }
        }
        for _ in 0..400 {
            let len = rng.below(120);
            let units: Vec<u16> = (0..len)
                .map(|_| match rng.below(6) {
                    0 => (rng.next() & 0x7F) as u16,
                    1 => (0x80 + rng.below(0x780)) as u16,
                    2 => (0x4E00 + rng.below(0x1000)) as u16,
                    3 => (0xD800 + rng.below(0x400)) as u16,
                    4 => (0xDC00 + rng.below(0x400)) as u16,
                    _ => rng.next() as u16,
                })
                .collect();
            let room = rng.below(len * 3 + 10);
            let mut got = Vec::new();
            let read = utf16_to_utf8_lossy(&units, room, &mut got);
            let mut want = Vec::new();
            let want_read = scalar::utf16_to_utf8(&units, room, &mut want);
            assert_eq!((read, got), (want_read, want));
        }
    }

    #[test]
    fn utf16_narrow_latin1_every_length_and_bad_pos() {
        for len in 0..=100 {
            let mut u: Vec<u16> = (0..len).map(|i| (i & 0xFF) as u16).collect();
            let mut dst = vec![0u8; len];
            assert!(utf16_narrow_latin1(&u, &mut dst));
            assert_eq!(dst, u.iter().map(|&x| x as u8).collect::<Vec<u8>>());
            for pos in [0, 1, len / 2, len.saturating_sub(1)] {
                if pos < len {
                    u[pos] = 0x100;
                    assert!(!utf16_narrow_latin1(&u, &mut dst), "len={len} pos={pos}");
                    u[pos] = (pos & 0xFF) as u16;
                }
            }
        }
    }

    #[test]
    fn base64_encode_and_decode_all_lengths_and_edges() {
        // Test every length 0..=300 with all 256 byte values cycling.
        for len in 0..=300 {
            let data: Vec<u8> = (0..len).map(|i| ((i * 37 + 13) & 0xFF) as u8).collect();
            for url_safe in [false, true] {
                for pad in [false, true] {
                    let mut got = Vec::new();
                    base64_encode_vec(&data, url_safe, pad, &mut got);
                    let need = base64_encoded_len(data.len(), pad).unwrap();
                    let mut want = vec![0u8; need];
                    // SAFETY: `want.len() == need`.
                    let w = unsafe {
                        scalar::base64_encode_raw(
                            data.as_ptr(),
                            data.len(),
                            want.as_mut_ptr(),
                            url_safe,
                            pad,
                        )
                    };
                    assert_eq!(w, need);
                    assert_eq!(got, want, "b64 encode len={len} url={url_safe} pad={pad}");

                    // Decode via Node mode (accepts both std and url).
                    let mut dec_node = Vec::new();
                    base64_decode_node_vec(&got, usize::MAX, &mut dec_node);
                    assert_eq!(dec_node, data, "b64 node roundtrip len={len}");

                    // Decode via forgiving mode (std alphabet only).
                    if !url_safe {
                        let mut dec_atob = Vec::new();
                        assert_eq!(base64_decode_forgiving_vec(&got, &mut dec_atob), Ok(()));
                        assert_eq!(dec_atob, data, "b64 forgiving roundtrip len={len}");
                    }
                }
            }
        }

        // Test every single byte 0..=255 injected at every offset 0..80 in a clean 128B base64 string!
        let clean = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/".repeat(2);
        for pos in 0..80 {
            for bad in 0..=255u8 {
                let mut mutated = clean.clone();
                mutated[pos] = bad;
                // Compare forgiving SIMD against scalar oracle.
                let mut got = Vec::new();
                let res_got = base64_decode_forgiving_vec(&mutated, &mut got);
                let mut want = vec![0u8; base64_decoded_max_len(mutated.len())];
                // SAFETY: `want` has max decoded capacity.
                let res_want = unsafe {
                    scalar::base64_decode_forgiving_tail(
                        mutated.as_ptr(),
                        mutated.len(),
                        want.as_mut_ptr(),
                        0,
                        0,
                    )
                };
                match (res_got, res_want) {
                    (Ok(()), Ok(n)) => assert_eq!(got, want[..n], "pos={pos} bad={bad:#04x}"),
                    (Err(e1), Err(e2)) => assert_eq!(e1, e2, "pos={pos} bad={bad:#04x}"),
                    (a, b) => panic!("mismatch pos={pos} bad={bad:#04x}: {a:?} vs {b:?}"),
                }

                // Compare Node SIMD against scalar oracle (also with restricted room).
                for room in [0, 1, 20, 48, 50, usize::MAX] {
                    let mut got_n = Vec::new();
                    base64_decode_node_vec(&mutated, room, &mut got_n);
                    let max_r = room.min(base64_decoded_max_len(mutated.len()));
                    let mut want_n = vec![0u8; max_r];
                    // SAFETY: `want_n.len() == max_r`.
                    let wn = unsafe {
                        scalar::base64_decode_node_tail(
                            mutated.as_ptr(),
                            mutated.len(),
                            want_n.as_mut_ptr(),
                            max_r,
                            0,
                            0,
                        )
                    };
                    assert_eq!(
                        got_n,
                        want_n[..wn],
                        "node pos={pos} bad={bad:#04x} room={room}"
                    );
                }
            }
        }
    }

    #[test]
    fn hex_encode_and_decode_all_lengths_and_invalid() {
        for len in 0..=260 {
            let data: Vec<u8> = (0..len).map(|i| ((i * 53 + 7) & 0xFF) as u8).collect();
            let mut hex = Vec::new();
            hex_encode_vec(&data, &mut hex);
            let mut want_hex = vec![0u8; len * 2];
            // SAFETY: `want_hex.len() == len * 2`.
            unsafe { scalar::hex_encode_raw(data.as_ptr(), data.len(), want_hex.as_mut_ptr()) };
            assert_eq!(hex, want_hex, "hex encode len={len}");

            // Mixed case hex decode.
            let mixed: Vec<u8> = hex
                .iter()
                .enumerate()
                .map(|(i, &b)| {
                    if i % 3 == 0 {
                        b.to_ascii_uppercase()
                    } else {
                        b
                    }
                })
                .collect();
            let mut dec = Vec::new();
            hex_decode_vec(&mixed, usize::MAX, &mut dec);
            assert_eq!(dec, data, "hex decode len={len}");

            // Room limit.
            let limit = len / 2;
            let mut dec_lim = Vec::new();
            hex_decode_vec(&mixed, limit, &mut dec_lim);
            assert_eq!(dec_lim, data[..limit]);
        }
        // Invalid byte at every position in a 128-char hex string.
        let valid = b"0123456789abcdefABCDEF0123456789".repeat(4);
        for pos in 0..valid.len() {
            for bad in [b'/', b':', b'@', b'G', b'`', b'g', b' ', 0x00, 0x80, 0xFF] {
                let mut s = valid.clone();
                s[pos] = bad;
                let mut got = Vec::new();
                hex_decode_vec(&s, usize::MAX, &mut got);
                let mut want = vec![0u8; s.len() / 2];
                // SAFETY: `want.len() == s.len() / 2`.
                let wn =
                    unsafe { scalar::hex_decode_raw(s.as_ptr(), want.as_mut_ptr(), s.len() / 2) };
                assert_eq!(got, want[..wn], "hex invalid pos={pos} bad={bad:#04x}");
                assert_eq!(got.len(), pos / 2);
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn x86_sub_backends_match_scalar() {
        // Explicitly test SSE2 and SSSE3 paths even on AVX2 CPUs.
        let s = "hello 你好世界 éüñ 😀 test!".repeat(20);
        let bytes = s.as_bytes();
        // SAFETY: SSE2 is always available on x86-64.
        unsafe {
            assert!(!x86::is_ascii_sse2(bytes));
            assert!(x86::is_ascii_sse2(b"abcdefghijklmnopqrstuvwxyz0123456789"));
            assert!(x86::is_utf8_sse2(bytes));
            assert!(!x86::is_utf8_sse2(&[0xED, 0xA0, 0x80]));
            let hex = b"deadbeef0123456789abcdefABCDEF00";
            let mut dst = [0u8; 16];
            assert_eq!(x86::hex_decode_sse2(hex.as_ptr(), dst.as_mut_ptr(), 16), 16);
        }
        if features() & HAS_SSSE3 != 0 {
            // SAFETY: SSSE3 checked above.
            unsafe {
                assert!(x86::is_utf8_ssse3(bytes));
                assert!(!x86::is_utf8_ssse3(&[0xF4, 0x90, 0x80, 0x80]));
                let mut u16_dst = vec![0u16; bytes.len()];
                let st = x86::utf8_to_utf16_ssse3(
                    bytes.as_ptr(),
                    bytes.len(),
                    u16_dst.as_mut_ptr(),
                    false,
                    false,
                );
                let Utf8DecodeStatus::Ok { written, .. } = st else {
                    panic!("expected Ok");
                };
                assert_eq!(u16_dst[..written], utf8_lossy_oracle(bytes));
                let mut b64 = vec![0u8; base64_encoded_len(bytes.len(), true).unwrap()];
                let n = x86::base64_encode_ssse3(
                    bytes.as_ptr(),
                    bytes.len(),
                    b64.as_mut_ptr(),
                    false,
                    true,
                );
                assert_eq!(n, b64.len());
                let mut dec = vec![0u8; base64_decoded_max_len(b64.len())];
                let dn =
                    x86::base64_decode_forgiving_ssse3(b64.as_ptr(), b64.len(), dec.as_mut_ptr())
                        .unwrap();
                assert_eq!(&dec[..dn], bytes);
            }
        }
        if features() & HAS_AVX2 != 0 {
            // SAFETY: AVX2 checked above; explicitly test AVX2 even on AVX-512 CPUs.
            unsafe {
                assert!(!x86::is_ascii_avx2(bytes));
                let ascii = vec![b'a'; 300];
                assert!(x86::is_ascii_avx2(&ascii));
                let mut copied = vec![0u8; ascii.len()];
                assert_eq!(x86::copy_if_ascii_avx2(&ascii, &mut copied), ascii.len());
                assert_eq!(copied, ascii);
                assert!(x86::is_utf8_avx2(bytes));
                assert!(!x86::is_utf8_avx2(&[0xED, 0xA0, 0x80]));
                let mut b64 = vec![0u8; base64_encoded_len(bytes.len(), true).unwrap()];
                let n = x86::base64_encode_avx2(
                    bytes.as_ptr(),
                    bytes.len(),
                    b64.as_mut_ptr(),
                    false,
                    true,
                );
                assert_eq!(n, b64.len());
                let mut dec = vec![0u8; base64_decoded_max_len(b64.len())];
                let dn =
                    x86::base64_decode_forgiving_avx2(b64.as_ptr(), b64.len(), dec.as_mut_ptr())
                        .unwrap();
                assert_eq!(&dec[..dn], bytes);
                let dn_n = x86::base64_decode_node_avx2(
                    b64.as_ptr(),
                    b64.len(),
                    dec.as_mut_ptr(),
                    dec.len(),
                );
                assert_eq!(&dec[..dn_n], bytes);
            }
        }
        if features() & HAS_AVX512BW != 0 {
            // SAFETY: AVX-512BW checked above.
            unsafe {
                assert!(!x86::is_ascii_avx512(bytes));
                let mut ascii = vec![b'z'; 600];
                assert!(x86::is_ascii_avx512(&ascii));
                let mut copied = vec![0u8; ascii.len()];
                assert_eq!(x86::copy_if_ascii_avx512(&ascii, &mut copied), ascii.len());
                assert_eq!(copied, ascii);
                for pos in [0, 63, 64, 127, 128, 255, 256, 319, 599] {
                    ascii[pos] = 0x80;
                    assert!(!x86::is_ascii_avx512(&ascii));
                    assert_eq!(x86::copy_if_ascii_avx512(&ascii, &mut copied), pos);
                    assert_eq!(&copied[..pos], &ascii[..pos]);
                    ascii[pos] = b'z';
                }
                assert!(x86::is_utf8_avx512(bytes));
                // Verify invalid UTF-8 crossing 64-byte and 128-byte AVX-512 boundaries.
                for pat in [
                    &[0xED, 0xA0, 0x80][..],
                    &[0xE0, 0x9F, 0xBF],
                    &[0xF0, 0x8F, 0xBF, 0xBF],
                    &[0xF4, 0x90, 0x80, 0x80],
                    &[0xC0, 0x80],
                    &[0x80],
                    &[0xE2, 0x82],
                    &[0xF0, 0x9F, 0x98],
                ] {
                    for pre in [61, 62, 63, 64, 125, 126, 127, 128, 254, 255, 256] {
                        let mut v = vec![b'x'; pre];
                        v.extend_from_slice(pat);
                        v.extend_from_slice(&[b'y'; 70]);
                        assert!(
                            !x86::is_utf8_avx512(&v),
                            "avx512 utf8 accepted invalid pat={pat:02x?} pre={pre}"
                        );
                    }
                }
            }
        }
        if features() & HAS_AVX512VBMI != 0 {
            // SAFETY: AVX-512VBMI checked above.
            unsafe {
                for url_safe in [false, true] {
                    for pad in [false, true] {
                        let mut b64 = vec![0u8; base64_encoded_len(bytes.len(), pad).unwrap()];
                        let n = x86::base64_encode_avx512vbmi(
                            bytes.as_ptr(),
                            bytes.len(),
                            b64.as_mut_ptr(),
                            url_safe,
                            pad,
                        );
                        assert_eq!(n, b64.len());
                        let mut want = vec![0u8; b64.len()];
                        scalar::base64_encode_raw(
                            bytes.as_ptr(),
                            bytes.len(),
                            want.as_mut_ptr(),
                            url_safe,
                            pad,
                        );
                        assert_eq!(b64, want);
                        let mut dec = vec![0u8; base64_decoded_max_len(b64.len())];
                        let dn_n = x86::base64_decode_node_avx512vbmi(
                            b64.as_ptr(),
                            b64.len(),
                            dec.as_mut_ptr(),
                            dec.len(),
                        );
                        assert_eq!(&dec[..dn_n], bytes);
                        if !url_safe {
                            let dn = x86::base64_decode_forgiving_avx512vbmi(
                                b64.as_ptr(),
                                b64.len(),
                                dec.as_mut_ptr(),
                            )
                            .unwrap();
                            assert_eq!(&dec[..dn], bytes);
                        }
                    }
                }
            }
        }
    }
}
