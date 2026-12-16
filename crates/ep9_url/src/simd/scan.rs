// Ported for ep9 from ada-url src/parser.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! Table url-scan (R38 section 5.2): the SIMD bodies of the 5 scanners of the fast paths,
//! `parser.cpp:144-975` (the scalar loops, the class tables and the fast paths are in
//! `fast.rs`, phase U5a).
//!
//! ```text
//!  scanner            ada                answer                         scalar twin (fast.rs)
//!  scan_plain_host    :418-598           the first / ? # : (or the end), scan_plain_host_scalar
//!                                        has_upper, has_x; None at a
//!                                        forbidden byte
//!  scan_path_run      :656-825           the first path stop; a dot     scan_path_run_scalar
//!                                        that may start a dot segment
//!  scan_query_run     :827-970           the first query stop           scan_stop_run (K_QUERY)
//!  scan_hash_run      :827-975           the first fragment stop        scan_stop_run (K_HASH)
//!  authority_has_at   :353-402           an @ before the first / ? #    authority_has_at_scalar
//!                                        in 16 bytes at most
//!
//!  body      a window's stop mask                                        steps
//!  sse2      ada's compares (sse2_host_stop, sse2_path_stop, ...)        32, 16, then the loop
//!  ssse3     2 pshufb nibble lookups ANDed (ssse3_nibble_mask)           32, 16, the tail, the loop
//!  neon      2 vqtbl1q_u8 lookups ANDed, 4 bits a lane (neon_table_stop) 32, 16, the tail, the loop
//!  simd128   2 u8x16_swizzle lookups ANDed (new: the SSSE3 form)         32, 16, the tail, the loop
//! ```
//!
//! **One loop per scanner.** ada writes the loop of each scanner once per body; here a plain
//! `#[inline(always)]` driver per scanner (`drive_host`, `drive_path`, `drive_stop`,
//! `drive_at`) holds it, and each body is a `#[target_feature]` function that gives the driver
//! a closure for the masks of a 16-byte window (a closure inherits the features of its
//! function). The driver: pairs of windows while 32 bytes are left, single windows while 16
//! are left, then (all but SSE2) the last 16 bytes once more when a full step ran and bytes
//! are left (ada: "Overlapping tail only after a full 16-byte step so the window cannot start
//! before `start`"), then the scalar loop of `fast.rs` from where the windows stopped. ada's
//! SSE2 bodies step 16 bytes (path, query, hash) where the driver steps 32 then 16: the same
//! windows in the same order, so the same answer.
//!
//! **Under 16 bytes from the start** (lever UP-28, DL URL-SPEED-F). ada runs the byte loop. In
//! `drive_host`, `drive_stop` and `drive_at` (all but SSE2), when the input has 16 bytes, the
//! last 16 bytes are one window (W2) with the lanes of the bytes before the start cut, the cut
//! of the tail window above: the first stop after the cut is the first stop from the start,
//! and the host flags take the lanes from the start to the stop. `drive_path` keeps the loop:
//! its dot test at the start of a run reads the byte before the run.
//!
//! **The cost of a window.** A driver takes its windows from
//! `as_chunks::<16>()`: a window is a `&[u8; 16]`, so its load has no length test and no
//! `None` case. `drive_path` gets the window as a vector with its stop mask and makes the dot
//! mask only while the flag is not set, and the slash mask only when a dot is there, as ada's
//! `note_dots_in_window` (`parser.cpp:612-630`); it tests the dots of the tail bytes in the tail
//! window too, where ada loops over those bytes (lever UP-17, DL URL-SPEED-E). The scalar loops
//! of `fast.rs` count in a local and write the position once at the end.
//!
//! **The nibble tables** (`parser.cpp:144-197`): a byte is a stop when `low[b & 15] &
//! high[b >> 4]` is not 0; [`make_stop_nibble_tables`] builds them from the scalar class
//! tables at compile time, and a const assert holds that each set fits in 8 bits, so the
//! scalar and the vector bodies cannot disagree.
//!
//! **`authority_has_at` reads one window, as ada (DL URL-SPEED-AT).** ada's SIMD bodies read
//! one 16-byte window when 16 or more bytes are left and return false when it holds no `@`
//! (`parser.cpp:354-356`: "One 16-byte window covers typical userinfo"), so an `@` past the
//! window gives false where ada's scalar loop gives true (a gate only: false runs the fast
//! path, which declines at the `@`, or at the `:` of a port that is not digits). The port's
//! bodies do the same, and its scalar twin reads the same 16 bytes at most, so each body still
//! equals its scalar twin (R38 D-10) and the gate of `fast_entry` does not depend on the body.
//! (Before URL-SPEED-AT the bodies read on, window after window, to the answer of ada's scalar
//! loop.)

use super::{Body, Picked};
use crate::error::ParseError;
use crate::fast::{self, PlainHost};
use crate::parser;
use crate::tables;
use crate::url::{Flow, Url};

/// The nibble tables of a class table: ada `nibble_tables` (`parser.cpp:149-153`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct NibbleTables {
    /// Indexed by the low nibble of a byte.
    pub(crate) low: [u8; 16],
    /// Indexed by the high nibble of a byte.
    pub(crate) high: [u8; 16],
    /// The stop patterns of the 16 high nibbles fit in 8 bits.
    fits: bool,
}

/// The nibble tables whose `low[b & 15] & high[b >> 4]` is not 0 exactly for the bytes `b`
/// with `cls[b] != 0`: ada `make_stop_nibble_tables` (`parser.cpp:155-188`). High nibbles
/// whose 16 bytes have the same stop pattern share a bit, so a set of at most 8 patterns fits.
#[allow(
    clippy::indexing_slicing,
    reason = "a const fn evaluated at compile time: an index out of range stops the build"
)]
const fn make_stop_nibble_tables(cls: &[u8; 256]) -> NibbleTables {
    let mut t = NibbleTables {
        low: [0; 16],
        high: [0; 16],
        fits: true,
    };
    let mut patterns = [0u16; 16];
    let mut hi = 0;
    while hi < 16 {
        let mut lo = 0;
        while lo < 16 {
            if tables::at(cls, ((hi << 4) | lo) as u8) != 0 {
                patterns[hi] |= 1 << lo;
            }
            lo += 1;
        }
        hi += 1;
    }
    let mut bits_used = 0;
    let mut hi = 0;
    while hi < 16 {
        if patterns[hi] != 0 && t.high[hi] == 0 {
            if bits_used == 8 {
                t.fits = false;
                return t;
            }
            let bit = 1u8 << bits_used;
            bits_used += 1;
            let mut other = hi;
            while other < 16 {
                if patterns[other] == patterns[hi] {
                    t.high[other] |= bit;
                }
                other += 1;
            }
            let mut lo = 0;
            while lo < 16 {
                if patterns[hi] & (1 << lo) != 0 {
                    t.low[lo] |= bit;
                }
                lo += 1;
            }
        }
        hi += 1;
    }
    t
}

/// ada `k_host_nibbles` (`parser.cpp:190`).
const K_HOST_NIBBLES: NibbleTables = make_stop_nibble_tables(&fast::K_HOST_CLASS);
/// ada `k_path_nibbles` (`parser.cpp:191`).
const K_PATH_NIBBLES: NibbleTables = make_stop_nibble_tables(&fast::K_PATH);
/// ada `k_query_nibbles` (`parser.cpp:192`).
const K_QUERY_NIBBLES: NibbleTables = make_stop_nibble_tables(&fast::K_QUERY);
/// ada `k_hash_nibbles` (`parser.cpp:193`).
const K_HASH_NIBBLES: NibbleTables = make_stop_nibble_tables(&fast::K_HASH);
const _: () = assert!(K_HOST_NIBBLES.fits);
const _: () = assert!(K_PATH_NIBBLES.fits);
const _: () = assert!(K_QUERY_NIBBLES.fits);
const _: () = assert!(K_HASH_NIBBLES.fits);

/// The stop bytes above 0x20 and below 0x7F of the path, query and fragment classes: the
/// compares of ada's `sse2_path_stop`, `sse2_query_stop` and `sse2_hash_stop`
/// (`parser.cpp:286-323`); the control and non-ASCII bytes are `sse2_ctrl_or_nonascii`.
#[cfg_attr(
    not(any(test, target_arch = "x86_64")),
    expect(dead_code, reason = "the SSE2 body reads it (x86-64 only)")
)]
const PATH_SSE2: &[u8] = b"\"#%<>?\\^`{}";

/// A scanner of the stop-run form (ada's macro `ADA_SCAN_STOP_RUN`): its nibble tables, its
/// class table and the compares of its SSE2 body.
#[derive(Clone, Copy)]
struct Stop {
    nibbles: &'static NibbleTables,
    class: &'static [u8; 256],
    #[cfg_attr(
        not(any(test, target_arch = "x86_64")),
        expect(dead_code, reason = "the SSE2 body reads it (x86-64 only)")
    )]
    sse2: &'static [u8],
}

/// `scan_query_run` (`parser.cpp:967-970`).
const QUERY: Stop = Stop {
    nibbles: &K_QUERY_NIBBLES,
    class: &fast::K_QUERY,
    sse2: b"\"#<>'",
};

/// `scan_hash_run` (`parser.cpp:972-975`).
const HASH: Stop = Stop {
    nibbles: &K_HASH_NIBBLES,
    class: &fast::K_HASH,
    sse2: b"\"<>`",
};

// ---- the dispatchers -----------------------------------------------------------------------
//
// Each takes the body as a `Picked`: the fast paths of `fast.rs` pick table url-scan once per
// parse (`pick(Table::Scan)`) and pass the same `Picked` to every scanner call of the parse.

/// `fast::scan_query_run` with body `p`.
pub(crate) fn scan_query_run_with(p: Picked, b: &[u8], i: &mut usize) {
    scan_stop_run_with(p, QUERY, b, i);
}

/// `fast::scan_hash_run` with body `p`.
pub(crate) fn scan_hash_run_with(p: Picked, b: &[u8], i: &mut usize) {
    scan_stop_run_with(p, HASH, b, i);
}

/// `authority_has_at` with body `p`.
pub(crate) fn authority_has_at_with(p: Picked, b: &[u8], host_start: usize) -> bool {
    match p.body() {
        // SAFETY: a Picked of Sse2 exists only after is_x86_feature_detected!("sse2") gave
        // true (Picked::new); the body has #[target_feature(enable = "sse2")].
        #[cfg(target_arch = "x86_64")]
        Body::Sse2 => unsafe { x86::authority_has_at_sse2(b, host_start) },
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::authority_has_at_ssse3(b, host_start) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::authority_has_at(b, host_start) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::authority_has_at(b, host_start),
        _ => fast::authority_has_at_scalar(b, host_start),
    }
}

/// `scan_plain_host` with body `p`.
pub(crate) fn scan_plain_host_with(p: Picked, b: &[u8], start: usize) -> Option<PlainHost> {
    match p.body() {
        // SAFETY: a Picked of Sse2 exists only after is_x86_feature_detected!("sse2") gave
        // true (Picked::new); the body has #[target_feature(enable = "sse2")].
        #[cfg(target_arch = "x86_64")]
        Body::Sse2 => unsafe { x86::scan_plain_host_sse2(b, start) },
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::scan_plain_host_ssse3(b, start) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::scan_plain_host(b, start) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::scan_plain_host(b, start),
        _ => fast::scan_plain_host_scalar(b, start),
    }
}

/// `scan_path_run` with body `p`.
pub(crate) fn scan_path_run_with(p: Picked, b: &[u8], i: &mut usize, maybe_dot_segment: &mut bool) {
    match p.body() {
        // SAFETY: a Picked of Sse2 exists only after is_x86_feature_detected!("sse2") gave
        // true (Picked::new); the body has #[target_feature(enable = "sse2")].
        #[cfg(target_arch = "x86_64")]
        Body::Sse2 => unsafe { x86::scan_path_run_sse2(b, i, maybe_dot_segment) },
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::scan_path_run_ssse3(b, i, maybe_dot_segment) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::scan_path_run(b, i, maybe_dot_segment) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::scan_path_run(b, i, maybe_dot_segment),
        _ => fast::scan_path_run_scalar(b, i, maybe_dot_segment),
    }
}

/// `scan_query_run` (`s` = [`QUERY`]) or `scan_hash_run` (`s` = [`HASH`]) with body `p`.
/// Inline, so that each of the 2 callers has its tables as constants.
#[inline(always)]
fn scan_stop_run_with(p: Picked, s: Stop, b: &[u8], i: &mut usize) {
    match p.body() {
        // SAFETY: a Picked of Sse2 exists only after is_x86_feature_detected!("sse2") gave
        // true (Picked::new); the body has #[target_feature(enable = "sse2")].
        #[cfg(target_arch = "x86_64")]
        Body::Sse2 => unsafe { x86::scan_stop_run_sse2(s, b, i) },
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::scan_stop_run_ssse3(s, b, i) },
        // SAFETY: a Picked of Neon exists only after is_aarch64_feature_detected!("neon") gave
        // true (Picked::new); the body has #[target_feature(enable = "neon")].
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        Body::Neon => unsafe { neon::scan_stop_run(s, b, i) },
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        Body::Simd128 => wasm::scan_stop_run(s, b, i),
        _ => fast::scan_stop_run(b, i, s.class),
    }
}

/// The parse that stores values with the fast entries on (`parser::parse_fast_first`: the
/// fast entry, then the general parser on a miss) with body `p`: one dispatch per parse (lever
/// UP-7, DL URL-SPEED-SIMD). The result is written in the caller's place (lever UP-30, DL
/// URL-SPEED-SLOT). On x86-64 the SSE2 and SSSE3 bodies each run the whole entry inside a
/// function with their feature (`x86::parse_sse2`, `x86::parse_ssse3`): there the 5 scanners
/// run the window closures of the body (`x86::Windows`) with no match and no thunk. In the
/// SSSE3 entry (the x64 pick) all 5 closures inline (ada inlines its scanners too); in the SSE2
/// entry LLVM keeps the path window as a call (6 sites). Each other body (NEON, simd128, the
/// scalar twin) runs the entry with `p`: a match per scanner call, as before. The general
/// parser is one call from each (out of line).
#[cfg_attr(
    not(target_arch = "x86_64"),
    allow(
        clippy::match_single_binding,
        reason = "the 2 arms of the match are x86-64 only"
    )
)]
pub(crate) fn parse_fast_first_with(
    p: Picked,
    input: &[u8],
    base: Option<&Url>,
    max_len: u32,
    flow: Flow,
) -> Result<Url, ParseError> {
    match p.body() {
        // SAFETY: a Picked of Sse2 exists only after is_x86_feature_detected!("sse2") gave
        // true (Picked::new); the body has #[target_feature(enable = "sse2")].
        #[cfg(target_arch = "x86_64")]
        Body::Sse2 => unsafe { x86::parse_sse2(input, base, max_len, flow) },
        // SAFETY: a Picked of Ssse3 exists only after is_x86_feature_detected!("ssse3") gave
        // true (Picked::new); the body has #[target_feature(enable = "ssse3")].
        #[cfg(target_arch = "x86_64")]
        Body::Ssse3 => unsafe { x86::parse_ssse3(input, base, max_len, flow) },
        _ => parse_picked(p, input, base, max_len, flow),
    }
}

/// The parse with `p` matched at each scanner call. On x86-64 that is the scalar twin only
/// (every x86-64 CPU has SSE2), so it stays out of line there: the parser that calls
/// [`parse_fast_first_with`] then holds the 3 calls and no copy of the fast paths.
#[cfg_attr(target_arch = "x86_64", inline(never))]
fn parse_picked(
    p: Picked,
    input: &[u8],
    base: Option<&Url>,
    max_len: u32,
    flow: Flow,
) -> Result<Url, ParseError> {
    parser::parse_fast_first(p, input, base, max_len, flow)
}

/// The twin compare of body `p` on `input` from `start` (`simd::twin`): the 5 scanners,
/// `scan_path_run` with the dot flag false and true at the start.
#[cfg(any(test, fuzzing))]
pub(crate) fn twin(p: Picked, input: &[u8], start: usize) -> Result<(), &'static str> {
    if scan_plain_host_with(p, input, start) != fast::scan_plain_host_scalar(input, start) {
        return Err("scan_plain_host");
    }
    if authority_has_at_with(p, input, start) != fast::authority_has_at_scalar(input, start) {
        return Err("authority_has_at");
    }
    for dot in [false, true] {
        let (mut i, mut d) = (start, dot);
        scan_path_run_with(p, input, &mut i, &mut d);
        let (mut j, mut e) = (start, dot);
        fast::scan_path_run_scalar(input, &mut j, &mut e);
        if (i, d) != (j, e) {
            return Err("scan_path_run");
        }
    }
    for (s, name) in [(QUERY, "scan_query_run"), (HASH, "scan_hash_run")] {
        let mut i = start;
        scan_stop_run_with(p, s, input, &mut i);
        let mut j = start;
        fast::scan_stop_run(input, &mut j, s.class);
        if i != j {
            return Err(name);
        }
    }
    Ok(())
}

// ---- the drivers (plain code: each body's closure gives the masks of one window) ------------
//
// A driver takes its windows from `as_chunks::<16>()` of the bytes it scans: each window is a
// `&[u8; 16]`, so a body loads it with no length test (module docs). The pairs of
// windows come from `as_chunks::<2>()` of those, then at most one single window.

/// The masks of one `scan_plain_host` window: the stops, the upper-case letters, the `x`.
/// Lane `k` is bit `k` (SSE2, SSSE3, simd128) or bits `4k..4k+4` (NEON): `shift` is 0 or 2.
struct HostMasks {
    stop: u64,
    up: u64,
    xs: u64,
}

/// The lane of the first set bit of a mask with lanes of `1 << shift` bits.
#[inline(always)]
fn first_lane(mask: u64, shift: u32) -> usize {
    (mask.trailing_zeros() >> shift) as usize
}

/// The bits of the lanes before `lane` (ada's `valid` masks).
#[inline(always)]
fn lanes_below(lane: usize, shift: u32) -> u64 {
    if lane == 0 {
        0
    } else {
        (1u64 << (lane << shift)) - 1
    }
}

/// The 16-byte windows of `b` from `start` (none when fewer than 16 bytes are left there).
#[inline(always)]
fn windows_from(b: &[u8], start: usize) -> &[[u8; 16]] {
    b.get(start..).unwrap_or_default().as_chunks::<16>().0
}

/// The W2 window of a driver with no full window from `start` (lever UP-28, DL URL-SPEED-F):
/// when `b` has 16 or more bytes and `start` is inside its last 16, the last 16 bytes, their
/// position, and the bits of the lanes before `start` (the cut of the tail window of UP-17).
/// Lane `k` is byte `len - 16 + k`; the lanes cut are `0 .. start - (len - 16)` (1 to 15).
#[inline(always)]
fn late_window(b: &[u8], start: usize, shift: u32) -> Option<(&[u8; 16], usize, u64)> {
    let w = b.last_chunk::<16>()?;
    let at = b.len() - 16;
    let first = start.checked_sub(at).filter(|&k| (1..16).contains(&k))?;
    Some((w, at, lanes_below(first, shift)))
}

/// One window of `scan_plain_host` at `at`: ada's lambda `visit` (`parser.cpp:432-457`, the
/// SSE2 and NEON forms too). The flags take the bytes before the first stop of the window (all
/// 16 when there is none); the answer is the position of the stop.
#[inline(always)]
fn host_visit(m: &HostMasks, at: usize, shift: u32, flags: &mut (bool, bool)) -> Option<usize> {
    let valid = if m.stop == 0 {
        u64::MAX
    } else {
        lanes_below(first_lane(m.stop, shift), shift)
    };
    if m.up & valid != 0 {
        flags.0 = true;
    }
    if m.xs & valid != 0 {
        flags.1 = true;
    }
    (m.stop != 0).then(|| at + first_lane(m.stop, shift))
}

/// The end of `scan_plain_host` at a stop: a delimiter ends the host, any other stop is a
/// forbidden byte (ada `return k_host_class[b[end]] == 1`).
#[inline(always)]
fn host_end(b: &[u8], end: usize, flags: (bool, bool)) -> Option<PlainHost> {
    (b.get(end).map(|&c| tables::at(&fast::K_HOST_CLASS, c)) == Some(1)).then_some(PlainHost {
        end,
        has_upper: flags.0,
        has_x: flags.1,
    })
}

/// The loop of `scan_plain_host` (`parser.cpp:427-477`, `:478-530`, `:531-578`) over the windows of
/// `window`; `tail`: the last 16 bytes once more after a full step (not SSE2).
#[inline(always)]
fn drive_host(
    b: &[u8],
    start: usize,
    shift: u32,
    tail: bool,
    mut window: impl FnMut(&[u8; 16]) -> HostMasks,
) -> Option<PlainHost> {
    let windows = windows_from(b, start);
    if windows.is_empty() {
        // W2 (lever UP-28): the stops and the flags of the lanes from `start` on; ada runs its
        // byte loop here.
        if tail && let Some((w, at, cut)) = late_window(b, start, shift) {
            let m = window(w);
            let m = HostMasks {
                stop: m.stop & !cut,
                up: m.up & !cut,
                xs: m.xs & !cut,
            };
            let mut flags = (false, false);
            if let Some(end) = host_visit(&m, at, shift, &mut flags) {
                return host_end(b, end, flags);
            }
            return Some(PlainHost {
                end: b.len(),
                has_upper: flags.0,
                has_x: flags.1,
            });
        }
        return fast::scan_plain_host_from(b, start, false, false);
    }
    let len = b.len();
    let mut flags = (false, false);
    let mut i = start;
    let (pairs, single) = windows.as_chunks::<2>();
    for [w0, w1] in pairs {
        for (at, w) in [(i, w0), (i + 16, w1)] {
            if let Some(end) = host_visit(&window(w), at, shift, &mut flags) {
                return host_end(b, end, flags);
            }
        }
        i += 32;
    }
    for w in single {
        if let Some(end) = host_visit(&window(w), i, shift, &mut flags) {
            return host_end(b, end, flags);
        }
        i += 16;
    }
    if tail
        && i < len
        && let Some(w) = b.last_chunk::<16>()
    {
        let at = len - 16;
        if let Some(end) = host_visit(&window(w), at, shift, &mut flags)
            && end >= i
        {
            return host_end(b, end, flags);
        }
        return Some(PlainHost {
            end: len,
            has_upper: flags.0,
            has_x: flags.1,
        });
    }
    fast::scan_plain_host_from(b, i, flags.0, flags.1)
}

/// The dots of one path window: ada `note_dots_in_window` (`parser.cpp:608-631`) and
/// `note_dots_in_window_neon` (`:633-654`; a lane is 4 bits there, so a `.` right after a
/// `/` is `slashes << 4`). `valid` selects the lanes to test: the lanes before the window's
/// stop, and in the tail window of `drive_path` only the lanes that the windows before it did
/// not read (lane 0 is never one of those there). As in ada, the dot mask is made only when the
/// flag is not yet set and `valid` is not 0, and the slash mask only when a dot is there:
/// `eq(w, c)` gives the lanes of window `w` equal to `c`. The slash mask is not cut by `valid`
/// (ada cuts it): a dot of a valid lane looks at the lane before it, which in the tail window
/// may be a lane that the windows before read. In a window of the loop `valid` is all lanes or
/// the lanes before the stop, so the lane before a valid lane (but lane 0) is valid too, and
/// the result is ada's.
#[allow(
    clippy::too_many_arguments,
    reason = "ada's arguments plus the lane width and the compare"
)]
#[inline(always)]
fn note_dots<W: Copy>(
    b: &[u8],
    i: usize,
    run_start: usize,
    w: W,
    eq: &impl Fn(W, u8) -> u64,
    valid: u64,
    shift: u32,
    maybe_dot_segment: &mut bool,
) {
    if *maybe_dot_segment || valid == 0 {
        return;
    }
    let dots = eq(w, b'.') & valid;
    if dots == 0 {
        return;
    }
    let slashes = eq(w, b'/');
    let lane = 1u32 << shift;
    let lane0 = (1u64 << lane) - 1;
    let first_after_slash =
        i == run_start || i.checked_sub(1).and_then(|k| b.get(k)) == Some(&b'/');
    if (dots & lane0 != 0 && first_after_slash) || dots & (slashes << lane) != 0 {
        *maybe_dot_segment = true;
    }
}

/// The loop of `scan_path_run` (`parser.cpp:656-825`) over the windows of `window` (the stop
/// mask of each and the window as a vector); `eq` for [`note_dots`].
#[inline(always)]
fn drive_path<W: Copy>(
    b: &[u8],
    i: &mut usize,
    maybe: &mut bool,
    shift: u32,
    tail: bool,
    mut window: impl FnMut(&[u8; 16]) -> (u64, W),
    eq: impl Fn(W, u8) -> u64,
) {
    let run_start = *i;
    let windows = windows_from(b, run_start);
    if windows.is_empty() {
        return fast::scan_path_run_from(b, i, run_start, maybe);
    }
    let len = b.len();
    let all = if shift == 0 { 0xFFFF } else { u64::MAX };
    let mut j = run_start;
    let (pairs, single) = windows.as_chunks::<2>();
    for [w0, w1] in pairs {
        for (at, w) in [(j, w0), (j + 16, w1)] {
            let (stop, v) = window(w);
            if stop != 0 {
                let hit = first_lane(stop, shift);
                note_dots(
                    b,
                    at,
                    run_start,
                    v,
                    &eq,
                    lanes_below(hit, shift),
                    shift,
                    maybe,
                );
                *i = at + hit;
                return;
            }
            note_dots(b, at, run_start, v, &eq, all, shift, maybe);
        }
        j += 32;
    }
    for w in single {
        let (stop, v) = window(w);
        if stop != 0 {
            let hit = first_lane(stop, shift);
            note_dots(
                b,
                j,
                run_start,
                v,
                &eq,
                lanes_below(hit, shift),
                shift,
                maybe,
            );
            *i = j + hit;
            return;
        }
        note_dots(b, j, run_start, v, &eq, all, shift, maybe);
        j += 16;
    }
    if tail
        && j < len
        && let Some(w) = b.last_chunk::<16>()
    {
        // The last 16 bytes once more (lever UP-17, DL URL-SPEED-E): ada tests the dots of the
        // tail bytes one at a time (`parser.cpp:701-726`, `:789-812`); the port tests them in
        // this window with `note_dots`. A full step ran, so `at >= run_start`, and the windows
        // above read `b[at..j]`: the tail is lanes `j - at ..= 15` (`j - at` is 1..=15).
        let at = len - 16;
        let read = lanes_below(j - at, shift);
        let (stop, v) = window(w);
        if stop != 0 {
            let hit = first_lane(stop, shift);
            if at + hit >= j {
                note_dots(
                    b,
                    at,
                    run_start,
                    v,
                    &eq,
                    lanes_below(hit, shift) & !read,
                    shift,
                    maybe,
                );
                *i = at + hit;
                return;
            }
        }
        note_dots(b, at, run_start, v, &eq, all & !read, shift, maybe);
        *i = len;
        return;
    }
    *i = j;
    fast::scan_path_run_from(b, i, run_start, maybe);
}

/// The loop of ada's macro `ADA_SCAN_STOP_RUN` (`parser.cpp:827-965`) over the windows of
/// `window` (the stop mask of each), then the scalar loop with `class`.
#[inline(always)]
fn drive_stop(
    b: &[u8],
    i: &mut usize,
    class: &[u8; 256],
    shift: u32,
    tail: bool,
    mut window: impl FnMut(&[u8; 16]) -> u64,
) {
    let scan_start = *i;
    let windows = windows_from(b, scan_start);
    if windows.is_empty() {
        // W2 (lever UP-28): the first stop from `scan_start` on; ada runs its byte loop here.
        if tail && let Some((w, at, cut)) = late_window(b, scan_start, shift) {
            let m = window(w) & !cut;
            *i = if m == 0 {
                b.len()
            } else {
                at + first_lane(m, shift)
            };
            return;
        }
        return fast::scan_stop_run(b, i, class);
    }
    let len = b.len();
    let mut j = scan_start;
    let (pairs, single) = windows.as_chunks::<2>();
    for [w0, w1] in pairs {
        for (at, w) in [(j, w0), (j + 16, w1)] {
            let m = window(w);
            if m != 0 {
                *i = at + first_lane(m, shift);
                return;
            }
        }
        j += 32;
    }
    for w in single {
        let m = window(w);
        if m != 0 {
            *i = j + first_lane(m, shift);
            return;
        }
        j += 16;
    }
    if tail
        && j < len
        && let Some(w) = b.last_chunk::<16>()
    {
        let at = len - 16;
        let m = window(w);
        *i = if m != 0 && at + first_lane(m, shift) >= j {
            at + first_lane(m, shift)
        } else {
            len
        };
        return;
    }
    *i = j;
    fast::scan_stop_run(b, i, class);
}

/// `authority_has_at` (`parser.cpp:353-402`) with the window `window` (its `@` mask and its
/// `/ ? #` mask): with 16 or more bytes left, the one window at `host_start` decides: an `@`
/// before the first delimiter (or with none) gives true, else false (module docs). Under 16
/// bytes left: the W2 window with the lanes before `host_start` cut when `tail` and the input
/// has 16 bytes (lever UP-28; every byte left counts, as in the scalar loop), else the scalar
/// loop. Lanes are `1 << shift` bits.
#[inline(always)]
fn drive_at(
    p: &[u8],
    host_start: usize,
    shift: u32,
    tail: bool,
    mut window: impl FnMut(&[u8; 16]) -> (u64, u64),
) -> bool {
    let (w, cut) = match windows_from(p, host_start).first() {
        Some(w) => (w, 0),
        None => match late_window(p, host_start, shift).filter(|_| tail) {
            Some((w, _, cut)) => (w, cut),
            None => return fast::authority_has_at_scalar(p, host_start),
        },
    };
    let (at, delim) = window(w);
    let (at, delim) = (at & !cut, delim & !cut);
    at != 0 && (delim == 0 || at.trailing_zeros() < delim.trailing_zeros())
}

// ---- the bodies ----------------------------------------------------------------------------

/// The x86-64 bodies: SSE2 (ada's compare forms, `parser.cpp:256-331`) and SSSE3 (the nibble
/// lookups, `:238-254`).
#[cfg(target_arch = "x86_64")]
mod x86 {
    use core::arch::x86_64::{
        __m128i, _mm_and_si128, _mm_andnot_si128, _mm_cmpeq_epi8, _mm_cmpgt_epi8, _mm_cmplt_epi8,
        _mm_min_epu8, _mm_movemask_epi8, _mm_or_si128, _mm_set1_epi8, _mm_setzero_si128,
        _mm_shuffle_epi8, _mm_srli_epi16, _mm_sub_epi8,
    };

    use super::super::x86::{load_window, table};
    use super::{
        HASH, HostMasks, K_HOST_NIBBLES, K_PATH_NIBBLES, NibbleTables, PATH_SSE2, QUERY, Stop,
        drive_at, drive_host, drive_path, drive_stop,
    };
    use crate::error::ParseError;
    use crate::fast::{PlainHost, Scan};
    use crate::parser;
    use crate::url::{Flow, Url};

    /// The 16-bit lane mask of a compare result.
    #[target_feature(enable = "sse2")]
    #[inline]
    fn movemask(v: __m128i) -> u64 {
        u64::from(_mm_movemask_epi8(v) as u32 & 0xFFFF)
    }

    /// The lanes equal to `c`.
    #[target_feature(enable = "sse2")]
    #[inline]
    fn eq(w: __m128i, c: u8) -> __m128i {
        _mm_cmpeq_epi8(w, _mm_set1_epi8(c as i8))
    }

    /// The nibble stop mask: ada `ssse3_nibble_mask` (`parser.cpp:245-253`).
    #[target_feature(enable = "ssse3")]
    #[inline]
    fn nibble_mask(w: __m128i, lo_tbl: __m128i, hi_tbl: __m128i) -> u64 {
        let nibble = _mm_set1_epi8(0x0f);
        let lo = _mm_and_si128(w, nibble);
        let hi = _mm_and_si128(_mm_srli_epi16::<4>(w), nibble);
        let hit = _mm_and_si128(_mm_shuffle_epi8(lo_tbl, lo), _mm_shuffle_epi8(hi_tbl, hi));
        movemask(_mm_cmpeq_epi8(hit, _mm_setzero_si128())) ^ 0xFFFF
    }

    /// The 2 nibble tables as vectors (ada `nibble_load`, `parser.cpp:239-241`).
    #[target_feature(enable = "sse2")]
    #[inline]
    fn nibbles(t: &NibbleTables) -> (__m128i, __m128i) {
        (table(&t.low), table(&t.high))
    }

    /// ada `sse2_ctrl_or_nonascii` (`parser.cpp:258-262`): a signed compare below 0x21 holds
    /// 0x00-0x20 and 0x80-0xFF; 0x7F on its own.
    #[target_feature(enable = "sse2")]
    #[inline]
    fn ctrl_or_nonascii(w: __m128i) -> __m128i {
        _mm_or_si128(
            _mm_cmplt_epi8(w, _mm_set1_epi8(0x21)),
            _mm_cmpeq_epi8(w, _mm_set1_epi8(0x7f)),
        )
    }

    /// ada `sse2_uppercase` (`parser.cpp:326-330`): `A..=Z` by 2 signed compares.
    #[target_feature(enable = "sse2")]
    #[inline]
    fn uppercase(w: __m128i) -> u64 {
        movemask(_mm_and_si128(
            _mm_cmpgt_epi8(w, _mm_set1_epi8((b'A' - 1) as i8)),
            _mm_cmplt_epi8(w, _mm_set1_epi8((b'Z' + 1) as i8)),
        ))
    }

    /// ada `sse2_host_stop` (`parser.cpp:264-284`): the controls and non-ASCII bytes, the
    /// bytes `@` to `^` that are not upper-case letters (`@ [ \ ] ^`), and `# % / : < > ? |`.
    #[target_feature(enable = "sse2")]
    #[inline]
    fn host_stop(w: __m128i) -> u64 {
        let ctrl = ctrl_or_nonascii(w);
        let is_upper = _mm_and_si128(
            _mm_cmpgt_epi8(w, _mm_set1_epi8((b'A' - 1) as i8)),
            _mm_cmplt_epi8(w, _mm_set1_epi8((b'Z' + 1) as i8)),
        );
        let at = _mm_sub_epi8(w, _mm_set1_epi8(b'@' as i8));
        let at_through_caret =
            _mm_cmpeq_epi8(_mm_min_epu8(at, _mm_set1_epi8((b'^' - b'@') as i8)), at);
        let at_not_upper = _mm_andnot_si128(is_upper, at_through_caret);
        let spec = _mm_or_si128(
            _mm_or_si128(
                _mm_or_si128(eq(w, b'#'), eq(w, b'%')),
                _mm_or_si128(eq(w, b'/'), eq(w, b':')),
            ),
            _mm_or_si128(
                _mm_or_si128(eq(w, b'<'), eq(w, b'>')),
                _mm_or_si128(eq(w, b'?'), eq(w, b'|')),
            ),
        );
        movemask(_mm_or_si128(_mm_or_si128(ctrl, at_not_upper), spec))
    }

    /// ada `sse2_path_stop`, `sse2_query_stop`, `sse2_hash_stop` (`parser.cpp:286-323`):
    /// the controls and non-ASCII bytes, and the bytes of `list`.
    #[target_feature(enable = "sse2")]
    #[inline]
    fn list_stop(w: __m128i, list: &[u8]) -> u64 {
        let mut m = ctrl_or_nonascii(w);
        for &c in list {
            m = _mm_or_si128(m, eq(w, c));
        }
        movemask(m)
    }

    /// The `x` mask of a host window.
    #[target_feature(enable = "sse2")]
    #[inline]
    fn host_masks(w: __m128i, stop: u64) -> HostMasks {
        HostMasks {
            stop,
            up: uppercase(w),
            xs: movemask(eq(w, b'x')),
        }
    }

    /// The `@` mask and the `/ ? #` mask of an `authority_has_at` window (`parser.cpp:375-389`;
    /// one window: module docs).
    #[target_feature(enable = "sse2")]
    #[inline]
    fn at_masks(w: __m128i) -> (u64, u64) {
        let delim = movemask(eq(w, b'/')) | movemask(eq(w, b'?')) | movemask(eq(w, b'#'));
        (movemask(eq(w, b'@')), delim)
    }

    /// The window functions of one x86-64 body (lever UP-7, DL URL-SPEED-SIMD): closures made
    /// in [`sse2`] or [`ssse3`], so each has the feature of its body and calls the vector
    /// helpers with no `unsafe` (a closure takes the features of its function). The per-call
    /// bodies below and the fast entry of each body run the same closures through the same
    /// drivers, so the twin tests of the per-call bodies hold the code of the fast entry too.
    #[derive(Clone, Copy)]
    pub(super) struct Windows<A, H, P, E, S> {
        /// The last 16 bytes once more after a full step (SSSE3; ada's SSE2 bodies have none).
        tail: bool,
        /// `authority_has_at`: the `@` mask and the `/ ? #` mask.
        at: A,
        /// `scan_plain_host`: the stops, the upper-case letters, the `x`.
        host: H,
        /// `scan_path_run`: the stop mask and the window as a vector.
        path: P,
        /// The lanes of a path window equal to a byte (the dot and slash masks).
        eq: E,
        /// `scan_query_run` and `scan_hash_run`: the stop mask of a [`Stop`].
        stop: S,
    }

    impl<A, H, P, E, S> Windows<A, H, P, E, S>
    where
        A: Fn(&[u8; 16]) -> (u64, u64) + Copy,
        H: Fn(&[u8; 16]) -> HostMasks + Copy,
        P: Fn(&[u8; 16]) -> (u64, __m128i) + Copy,
        E: Fn(__m128i, u8) -> u64 + Copy,
        S: Fn(Stop, &[u8; 16]) -> u64 + Copy,
    {
        /// `scan_query_run` (`s` = [`QUERY`]) or `scan_hash_run` (`s` = [`HASH`]).
        #[inline(always)]
        fn stop_run(self, s: Stop, b: &[u8], i: &mut usize) {
            drive_stop(b, i, s.class, 0, self.tail, |w| (self.stop)(s, w));
        }
    }

    /// The 5 scanners, inline as the drivers are, so the fast entry of a body holds their loops;
    /// LLVM may still keep a window closure as a call (the SSE2 path window:
    /// `parse_fast_first_with`).
    impl<A, H, P, E, S> Scan for Windows<A, H, P, E, S>
    where
        A: Fn(&[u8; 16]) -> (u64, u64) + Copy,
        H: Fn(&[u8; 16]) -> HostMasks + Copy,
        P: Fn(&[u8; 16]) -> (u64, __m128i) + Copy,
        E: Fn(__m128i, u8) -> u64 + Copy,
        S: Fn(Stop, &[u8; 16]) -> u64 + Copy,
    {
        #[inline(always)]
        fn scan_at(self, p: &[u8], host_start: usize) -> bool {
            drive_at(p, host_start, 0, self.tail, self.at)
        }

        #[inline(always)]
        fn scan_host(self, b: &[u8], start: usize) -> Option<PlainHost> {
            drive_host(b, start, 0, self.tail, self.host)
        }

        #[inline(always)]
        fn scan_path(self, b: &[u8], i: &mut usize, maybe_dot_segment: &mut bool) {
            drive_path(b, i, maybe_dot_segment, 0, self.tail, self.path, self.eq);
        }

        #[inline(always)]
        fn scan_query(self, b: &[u8], i: &mut usize) {
            self.stop_run(QUERY, b, i);
        }

        #[inline(always)]
        fn scan_hash(self, b: &[u8], i: &mut usize) {
            self.stop_run(HASH, b, i);
        }
    }

    /// The windows of the SSE2 body: ada's compare forms (`parser.cpp:256-331`; the scanners at
    /// `:375-389`, `:478-530`, `:728-740`, `:937-955`).
    #[target_feature(enable = "sse2")]
    #[inline]
    #[allow(
        clippy::type_complexity,
        reason = "the 5 closure types of a body are opaque: a type alias cannot name them"
    )]
    fn sse2() -> Windows<
        impl Fn(&[u8; 16]) -> (u64, u64) + Copy,
        impl Fn(&[u8; 16]) -> HostMasks + Copy,
        impl Fn(&[u8; 16]) -> (u64, __m128i) + Copy,
        impl Fn(__m128i, u8) -> u64 + Copy,
        impl Fn(Stop, &[u8; 16]) -> u64 + Copy,
    > {
        Windows {
            tail: false,
            at: |w: &[u8; 16]| at_masks(load_window(w)),
            host: |w: &[u8; 16]| {
                let w = load_window(w);
                host_masks(w, host_stop(w))
            },
            path: |w: &[u8; 16]| {
                let w = load_window(w);
                (list_stop(w, PATH_SSE2), w)
            },
            eq: |w: __m128i, c: u8| movemask(eq(w, c)),
            stop: |s: Stop, w: &[u8; 16]| list_stop(load_window(w), s.sse2),
        }
    }

    /// The windows of the SSSE3 body: 2 `pshufb` nibble lookups ANDed (`parser.cpp:238-254`;
    /// the scanners at `:427-477`, `:660-727`, `:829-886`). ada has no SSSE3 `authority_has_at`
    /// (its SSSE3 build runs the SSE2 one), so the `@` window is the SSE2 one (SSSE3 holds
    /// SSE2).
    #[target_feature(enable = "ssse3")]
    #[inline]
    #[allow(
        clippy::type_complexity,
        reason = "the 5 closure types of a body are opaque: a type alias cannot name them"
    )]
    fn ssse3() -> Windows<
        impl Fn(&[u8; 16]) -> (u64, u64) + Copy,
        impl Fn(&[u8; 16]) -> HostMasks + Copy,
        impl Fn(&[u8; 16]) -> (u64, __m128i) + Copy,
        impl Fn(__m128i, u8) -> u64 + Copy,
        impl Fn(Stop, &[u8; 16]) -> u64 + Copy,
    > {
        Windows {
            tail: true,
            at: |w: &[u8; 16]| at_masks(load_window(w)),
            host: |w: &[u8; 16]| {
                let (lo, hi) = nibbles(&K_HOST_NIBBLES);
                let w = load_window(w);
                host_masks(w, nibble_mask(w, lo, hi))
            },
            path: |w: &[u8; 16]| {
                let (lo, hi) = nibbles(&K_PATH_NIBBLES);
                let w = load_window(w);
                (nibble_mask(w, lo, hi), w)
            },
            eq: |w: __m128i, c: u8| movemask(eq(w, c)),
            stop: |s: Stop, w: &[u8; 16]| {
                let (lo, hi) = nibbles(s.nibbles);
                nibble_mask(load_window(w), lo, hi)
            },
        }
    }

    /// SSE2 `authority_has_at`.
    #[target_feature(enable = "sse2")]
    pub(super) fn authority_has_at_sse2(p: &[u8], host_start: usize) -> bool {
        sse2().scan_at(p, host_start)
    }

    /// SSSE3 `authority_has_at` (the SSE2 window).
    #[target_feature(enable = "ssse3")]
    pub(super) fn authority_has_at_ssse3(p: &[u8], host_start: usize) -> bool {
        ssse3().scan_at(p, host_start)
    }

    /// SSE2 `scan_plain_host`.
    #[target_feature(enable = "sse2")]
    pub(super) fn scan_plain_host_sse2(b: &[u8], start: usize) -> Option<PlainHost> {
        sse2().scan_host(b, start)
    }

    /// SSSE3 `scan_plain_host`.
    #[target_feature(enable = "ssse3")]
    pub(super) fn scan_plain_host_ssse3(b: &[u8], start: usize) -> Option<PlainHost> {
        ssse3().scan_host(b, start)
    }

    /// SSE2 `scan_path_run`.
    #[target_feature(enable = "sse2")]
    pub(super) fn scan_path_run_sse2(b: &[u8], i: &mut usize, maybe: &mut bool) {
        sse2().scan_path(b, i, maybe);
    }

    /// SSSE3 `scan_path_run`.
    #[target_feature(enable = "ssse3")]
    pub(super) fn scan_path_run_ssse3(b: &[u8], i: &mut usize, maybe: &mut bool) {
        ssse3().scan_path(b, i, maybe);
    }

    /// SSE2 `scan_query_run` / `scan_hash_run`.
    #[target_feature(enable = "sse2")]
    pub(super) fn scan_stop_run_sse2(s: Stop, b: &[u8], i: &mut usize) {
        sse2().stop_run(s, b, i);
    }

    /// SSSE3 `scan_query_run` / `scan_hash_run`.
    #[target_feature(enable = "ssse3")]
    pub(super) fn scan_stop_run_ssse3(s: Stop, b: &[u8], i: &mut usize) {
        ssse3().stop_run(s, b, i);
    }

    /// The parse with the SSE2 body (`parse_fast_first_with`): `parser::parse_fast_first` with
    /// the windows of [`sse2`], its fast entry inline in this function and the general parser
    /// one call. Out of line itself (one call per parse), so the parse that calls it does not
    /// take a copy of the fast paths.
    #[target_feature(enable = "sse2")]
    #[inline(never)]
    pub(super) fn parse_sse2(
        input: &[u8],
        base: Option<&Url>,
        max_len: u32,
        flow: Flow,
    ) -> Result<Url, ParseError> {
        parser::parse_fast_first(sse2(), input, base, max_len, flow)
    }

    /// The parse with the SSSE3 body (`parse_fast_first_with`): `parser::parse_fast_first` with
    /// the windows of [`ssse3`], its fast entry inline in this function and the general parser
    /// one call. Out of line itself (one call per parse), so the parse that calls it does not
    /// take a copy of the fast paths.
    #[target_feature(enable = "ssse3")]
    #[inline(never)]
    pub(super) fn parse_ssse3(
        input: &[u8],
        base: Option<&Url>,
        max_len: u32,
        flow: Flow,
    ) -> Result<Url, ParseError> {
        parser::parse_fast_first(ssse3(), input, base, max_len, flow)
    }
}

/// The aarch64 bodies (`parser.cpp:333-351` and the `ADA_NEON` blocks of each scanner): 4
/// bits a lane.
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
mod neon {
    use core::arch::aarch64::{
        uint8x16_t, vandq_u8, vceqq_u8, vcgeq_u8, vcleq_u8, vdupq_n_u8, vqtbl1q_u8, vshrq_n_u8,
        vtstq_u8,
    };

    use super::super::neon::{load_window, nibble_bits, table};
    use super::{
        HostMasks, K_HOST_NIBBLES, K_PATH_NIBBLES, NibbleTables, Stop, drive_at, drive_host,
        drive_path, drive_stop,
    };
    use crate::fast::PlainHost;

    /// The 4-bit lane mask of the lanes equal to `c`.
    #[target_feature(enable = "neon")]
    #[inline]
    fn eq(w: uint8x16_t, c: u8) -> u64 {
        nibble_bits(vceqq_u8(w, vdupq_n_u8(c)))
    }

    /// The 2 nibble tables as vectors.
    #[target_feature(enable = "neon")]
    #[inline]
    fn nibbles(t: &NibbleTables) -> (uint8x16_t, uint8x16_t) {
        (table(&t.low), table(&t.high))
    }

    /// ada `neon_table_stop` (`parser.cpp:339-345`).
    #[target_feature(enable = "neon")]
    #[inline]
    fn table_stop(w: uint8x16_t, lo_tbl: uint8x16_t, hi_tbl: uint8x16_t) -> u64 {
        let hit = vandq_u8(
            vqtbl1q_u8(lo_tbl, vandq_u8(w, vdupq_n_u8(0x0f))),
            vqtbl1q_u8(hi_tbl, vshrq_n_u8::<4>(w)),
        );
        nibble_bits(vtstq_u8(hit, hit))
    }

    /// ada `neon_uppercase` (`parser.cpp:347-350`).
    #[target_feature(enable = "neon")]
    #[inline]
    fn uppercase(w: uint8x16_t) -> u64 {
        nibble_bits(vandq_u8(
            vcgeq_u8(w, vdupq_n_u8(b'A')),
            vcleq_u8(w, vdupq_n_u8(b'Z')),
        ))
    }

    /// NEON `authority_has_at` (`parser.cpp:363-374`; one window: module docs).
    #[target_feature(enable = "neon")]
    pub(super) fn authority_has_at(p: &[u8], host_start: usize) -> bool {
        drive_at(p, host_start, 2, true, |w| {
            let w = load_window(w);
            (eq(w, b'@'), eq(w, b'/') | eq(w, b'?') | eq(w, b'#'))
        })
    }

    /// NEON `scan_plain_host` (`parser.cpp:531-578`).
    #[target_feature(enable = "neon")]
    pub(super) fn scan_plain_host(b: &[u8], start: usize) -> Option<PlainHost> {
        let (lo, hi) = nibbles(&K_HOST_NIBBLES);
        drive_host(b, start, 2, true, |w| {
            let w = load_window(w);
            HostMasks {
                stop: table_stop(w, lo, hi),
                up: uppercase(w),
                xs: eq(w, b'x'),
            }
        })
    }

    /// NEON `scan_path_run` (`parser.cpp:741-813`).
    #[target_feature(enable = "neon")]
    pub(super) fn scan_path_run(b: &[u8], i: &mut usize, maybe: &mut bool) {
        let (lo, hi) = nibbles(&K_PATH_NIBBLES);
        drive_path(
            b,
            i,
            maybe,
            2,
            true,
            |w| {
                let w = load_window(w);
                (table_stop(w, lo, hi), w)
            },
            |w, c| eq(w, c),
        );
    }

    /// NEON `scan_query_run` / `scan_hash_run` (the `ADA_NEON` form of the macro,
    /// `parser.cpp:887-936`).
    #[target_feature(enable = "neon")]
    pub(super) fn scan_stop_run(s: Stop, b: &[u8], i: &mut usize) {
        let (lo, hi) = nibbles(s.nibbles);
        drive_stop(b, i, s.class, 2, true, |w| {
            table_stop(load_window(w), lo, hi)
        });
    }
}

/// The wasm32 simd128 bodies (new ep9 code: the SSSE3 forms with `u8x16_swizzle`, which gives
/// 0 for an index of 16 or more; the nibble indexes are below 16). Declared only in a build
/// with simd128 on.
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod wasm {
    use core::arch::wasm32::{
        u8x16_bitmask, u8x16_eq, u8x16_ge, u8x16_le, u8x16_ne, u8x16_shr, u8x16_splat,
        u8x16_swizzle, v128, v128_and,
    };

    use super::super::wasm::{load_window, table};
    use super::{
        HostMasks, K_HOST_NIBBLES, K_PATH_NIBBLES, NibbleTables, Stop, drive_at, drive_host,
        drive_path, drive_stop,
    };
    use crate::fast::PlainHost;

    /// The 16-bit lane mask of a compare result.
    #[inline]
    fn mask(v: v128) -> u64 {
        u64::from(u8x16_bitmask(v))
    }

    /// The lanes equal to `c`.
    #[inline]
    fn eq(w: v128, c: u8) -> u64 {
        mask(u8x16_eq(w, u8x16_splat(c)))
    }

    /// The 2 nibble tables as vectors.
    #[inline]
    fn nibbles(t: &NibbleTables) -> (v128, v128) {
        (table(&t.low), table(&t.high))
    }

    /// The nibble stop mask (the form of ada's `ssse3_nibble_mask`).
    #[inline]
    fn nibble_mask(w: v128, lo_tbl: v128, hi_tbl: v128) -> u64 {
        let hit = v128_and(
            u8x16_swizzle(lo_tbl, v128_and(w, u8x16_splat(0x0f))),
            u8x16_swizzle(hi_tbl, u8x16_shr(w, 4)),
        );
        mask(u8x16_ne(hit, u8x16_splat(0)))
    }

    /// `A..=Z` (unsigned compares).
    #[inline]
    fn uppercase(w: v128) -> u64 {
        mask(v128_and(
            u8x16_ge(w, u8x16_splat(b'A')),
            u8x16_le(w, u8x16_splat(b'Z')),
        ))
    }

    /// simd128 `authority_has_at`.
    pub(super) fn authority_has_at(p: &[u8], host_start: usize) -> bool {
        drive_at(p, host_start, 0, true, |w| {
            let w = load_window(w);
            (eq(w, b'@'), eq(w, b'/') | eq(w, b'?') | eq(w, b'#'))
        })
    }

    /// simd128 `scan_plain_host`.
    pub(super) fn scan_plain_host(b: &[u8], start: usize) -> Option<PlainHost> {
        let (lo, hi) = nibbles(&K_HOST_NIBBLES);
        drive_host(b, start, 0, true, |w| {
            let w = load_window(w);
            HostMasks {
                stop: nibble_mask(w, lo, hi),
                up: uppercase(w),
                xs: eq(w, b'x'),
            }
        })
    }

    /// simd128 `scan_path_run`.
    pub(super) fn scan_path_run(b: &[u8], i: &mut usize, maybe: &mut bool) {
        let (lo, hi) = nibbles(&K_PATH_NIBBLES);
        drive_path(
            b,
            i,
            maybe,
            0,
            true,
            |w| {
                let w = load_window(w);
                (nibble_mask(w, lo, hi), w)
            },
            eq,
        );
    }

    /// simd128 `scan_query_run` / `scan_hash_run`.
    pub(super) fn scan_stop_run(s: Stop, b: &[u8], i: &mut usize) {
        let (lo, hi) = nibbles(s.nibbles);
        drive_stop(b, i, s.class, 0, true, |w| {
            nibble_mask(load_window(w), lo, hi)
        });
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, reason = "test code")]
mod tests {
    use super::*;
    use crate::simd::Table;

    /// Each nibble table classifies every byte as its class table does (the const asserts
    /// hold only `fits`).
    #[test]
    fn nibble_tables_equal_the_class_tables() {
        for (name, t, cls) in [
            ("host", &K_HOST_NIBBLES, &fast::K_HOST_CLASS),
            ("path", &K_PATH_NIBBLES, &fast::K_PATH),
            ("query", &K_QUERY_NIBBLES, &fast::K_QUERY),
            ("hash", &K_HASH_NIBBLES, &fast::K_HASH),
        ] {
            for b in 0..=255u8 {
                let stop = t.low[usize::from(b & 15)] & t.high[usize::from(b >> 4)] != 0;
                assert_eq!(stop, cls[usize::from(b)] != 0, "{name} {b:#04x}");
            }
        }
    }

    /// The SSE2 compare lists (with the control and non-ASCII bytes) are the stops of their
    /// class tables; the host list is the set of ada's `sse2_host_stop`.
    #[test]
    fn sse2_lists_equal_the_class_tables() {
        let host_list: &[u8] = b"@[\\]^#%/:<>?|";
        for (name, list, cls) in [
            ("host", host_list, &fast::K_HOST_CLASS),
            ("path", PATH_SSE2, &fast::K_PATH),
            ("query", QUERY.sse2, &fast::K_QUERY),
            ("hash", HASH.sse2, &fast::K_HASH),
        ] {
            for b in 0..=255u8 {
                let stop = !(0x21..0x7f).contains(&b) || list.contains(&b);
                assert_eq!(stop, cls[usize::from(b)] != 0, "{name} {b:#04x}");
            }
        }
    }

    #[test]
    fn lane_masks() {
        assert_eq!(lanes_below(0, 0), 0);
        assert_eq!(lanes_below(3, 0), 0b111);
        assert_eq!(lanes_below(15, 0), 0x7FFF);
        assert_eq!(lanes_below(1, 2), 0xF);
        assert_eq!(lanes_below(15, 2), (1u64 << 60) - 1);
        assert_eq!(first_lane(0b1000, 0), 3);
        assert_eq!(first_lane(0xF0_0000, 2), 5);
    }

    /// Levers UP-7 (DL URL-SPEED-SIMD) and UP-30 (DL URL-SPEED-SLOT): the fast entry of each
    /// body under test and of the scalar twin agree (the same hit or both decline), and the
    /// parse with the body ([`parse_fast_first_with`]; on x86-64 the SSE2 and SSSE3 bodies run
    /// their own compiled copy of the fast entry) takes that hit or that miss: on a flow that is
    /// broken already the general parser ends as `Err` at once, while the fast entry runs on a
    /// new flow ([`Flow::same_bound`]), so that parse is `Ok` exactly on a hit, with the hit's
    /// `Url` (no hook in the dispatch; a body that sent its parse to the general parser fails
    /// here). Then, on the fixed inputs and the first seeded ones, the parse with the body on a
    /// new flow gives the result of the general parser alone (both `Err` or equal `Url`s), and
    /// on a hit that of the parse that matches on the body at each scanner call and that of the
    /// scalar twin. Fixed inputs of each path (hits and misses, windows and tails, with and
    /// without a base), then seeded ones after each scheme of the fast path: under Miri 30 for
    /// the entry and its dispatch (as the fast entry test this one replaces), and the general
    /// compare on 5 of them (each runs the general parser, which keeps the Miri time of the test
    /// within 1.2x of that test). Not under Miri on aarch64: a path segment of 16 bytes or more
    /// with a byte to encode goes through the url-pct body of the pick (lever UP-21), the NEON
    /// one, which Miri cannot run (`simd::tests::miri_cannot_run`); the twin tests run the NEON
    /// url-scan bodies there.
    #[test]
    #[cfg_attr(
        all(miri, target_arch = "aarch64"),
        ignore = "the parse runs the NEON url-pct body, which Miri cannot run"
    )]
    fn the_parse_of_each_body() {
        let fixed: [&[u8]; 24] = [
            b"http://example.com/",
            b"https://www.Example.COM/a/b/c/d/e/f/g/h/i/j/k?query=1&x=2#frag",
            b"https://a.example.org:8443/path/that/is/longer/than/thirty-two/bytes",
            b"http://h:80/p?q#f",
            b"ws://x",
            b"wss://host.example/chat?room=1",
            b"ftp://files.example.net/pub/./a/../b",
            b"http://example.com/a b?c d#e f",
            b"http://u@h/",
            b"http://abcdefghijklmnopqrstu@h/",
            b"http://1.2.3.4/",
            b"http://[::1]/",
            b"http://xn--nxasmq6b.example/",
            b"http://example.com/\t/x",
            b"https://example.com/%2e/x?%zz#%",
            b"http://example.com?only=query",
            b"http://example.com#only-fragment",
            b"http://example.com:/x",
            b"http://host.example:65536/",
            b"/abs/path?q#f",
            b"rel/path/longer/than/sixteen/bytes?query#fragment",
            b"?q=1",
            b"#f",
            b"//other.example/x",
        ];
        let base = crate::parse(b"https://x@example.org:81/a/b/c?q#f", None).ok();
        assert!(base.is_some(), "the base parses");
        let mut inputs: Vec<Vec<u8>> = fixed.iter().map(|s| s.to_vec()).collect();
        let mut rng = super::super::tests::Rng(0x5EED_0038_0007_0C01);
        let schemes: [&[u8]; 5] = [b"http://", b"https://", b"ws://", b"wss://", b"ftp://"];
        // The cases of the general compare: the fixed ones and the first seeded ones.
        let full = fixed.len() + if cfg!(miri) { 5 } else { 3_000 };
        for k in 0..if cfg!(miri) { 30 } else { 3_000 } {
            let (tail, _) = super::super::tests::part2_buffer(&mut rng, 80);
            let mut input = schemes[k % schemes.len()].to_vec();
            input.extend_from_slice(b"h.example");
            input.extend_from_slice(&tail);
            inputs.push(input);
        }
        let mut bodies = super::super::tests::bodies_under_test(Table::Scan);
        bodies.push(Picked::SCALAR);
        let max = u32::MAX;
        // A flow that is broken already (rule P-3): the general parser ends as Err at the top of
        // its first state, the fast entry runs on a new flow of the same bound.
        let broken = || {
            let mut flow = Flow::new();
            flow.too_long = true;
            flow
        };
        let mut hits = 0;
        for (n, input) in inputs.iter().enumerate() {
            for b in [None, base.as_ref()] {
                // The fast entry of the scalar twin and the general parser alone: once a case
                // (neither depends on the body).
                let entry_scalar = parser::fast_entry(Picked::SCALAR, input, b, max, &Flow::new());
                let general = (n < full)
                    .then(|| parser::parse_url_body::<true, false>(input, b, max, Flow::new()));
                for &p in &bodies {
                    // The case number, not its bytes (the rule of the twin tests).
                    let case = || format!("{:?} case {n} base {}", p.body(), b.is_some());
                    let entry = parser::fast_entry(p, input, b, max, &Flow::new());
                    assert!(entry == entry_scalar, "{}", case());
                    let hit = entry.map(|h| h.into_url(input, max));
                    hits += usize::from(hit.is_some());
                    // The dispatch of the body takes the hit or the miss of its fast entry.
                    let seen = parse_fast_first_with(p, input, b, max, broken());
                    assert!(
                        seen.ok() == hit,
                        "{} (the dispatch on a broken flow)",
                        case()
                    );
                    let Some(general) = &general else { continue };
                    let got = parse_fast_first_with(p, input, b, max, Flow::new());
                    assert!(got == *general, "{}", case());
                    if hit.is_some() {
                        // A hit: the parse that matches on the body at each scanner call and
                        // that of the scalar twin give it too (on a miss each of them is the
                        // general parser again, on the same input).
                        let by_call = parser::parse_fast_first(p, input, b, max, Flow::new());
                        let scalar =
                            parser::parse_fast_first(Picked::SCALAR, input, b, max, Flow::new());
                        assert!(got == by_call && got == scalar, "{}", case());
                    }
                }
            }
        }
        assert!(hits > 0, "no input took a fast path");
    }

    /// Lever UP-17 (DL URL-SPEED-E): the tail window of `drive_path` tests the dots of the tail
    /// bytes as the scalar twin does. Lengths 17-47 and every run start with at least one full
    /// window; at each tail position: `/.` ending there (the `/` may be the last byte of the
    /// last full window), a lone `.`, and `..` ending there; each with no stop, with a stop
    /// (`#` or `?`) after it, and with a stop before it. Every body under test of url-scan meets
    /// the scalar twin (with the flag clear and set on entry). Under Miri: lengths 17, 31, 32
    /// and 33, run starts 0, 1 and the last.
    #[test]
    fn the_tail_window_notes_dots_as_the_scalar_twin() {
        const CLEAN: &[u8] = b"abcxyz";
        let lens: Vec<usize> = if cfg!(miri) {
            vec![17, 31, 32, 33]
        } else {
            (17..=47).collect()
        };
        let mut case = 0;
        let mut check = |buf: &[u8], start: usize| {
            super::super::tests::check_tables(&[Table::Scan], "tail dots", case, buf, start);
            case += 1;
        };
        for len in lens {
            let base: Vec<u8> = (0..len).map(|k| CLEAN[k % CLEAN.len()]).collect();
            let starts: Vec<usize> = if cfg!(miri) {
                vec![0, 1, len - 16]
            } else {
                (0..=len - 16).collect()
            };
            for start in starts {
                // The end of the full windows: the tail is j..len.
                let j = start + (len - start) / 16 * 16;
                for p in j..len {
                    let patterns: [&[(usize, u8)]; 3] = [
                        &[(p - 1, b'/'), (p, b'.')],
                        &[(p, b'.')],
                        &[(p - 1, b'.'), (p, b'.')],
                    ];
                    for pattern in patterns {
                        let mut buf = base.clone();
                        for &(k, c) in pattern {
                            buf[k] = c;
                        }
                        check(&buf, start);
                        for stop in *b"#?" {
                            if p + 1 < len {
                                let mut after = buf.clone();
                                after[p + 1] = stop;
                                check(&after, start);
                                after[p + 1] = buf[p + 1];
                                after[len - 1] = stop;
                                check(&after, start);
                            }
                            let mut before = buf.clone();
                            before[p - 2] = stop;
                            check(&before, start);
                            if j + 1 < p {
                                let mut before = buf.clone();
                                before[j] = stop;
                                check(&before, start);
                            }
                        }
                    }
                }
            }
        }
        assert!(case > 0);
    }

    /// Lever UP-28: the W2 window of the host, stop and `@` drivers. Lengths 16-80, `start`
    /// in the last 16 bytes and at the end; host bytes with upper case, `x`, a delimiter and a
    /// forbidden byte; an `@` before and after `/ ? #`; the stops of the query and hash runs.
    /// Each case on a host filler and on a path filler, every body under test against the
    /// scalar twins (`scan::twin` through `check_tables`). Under Miri (an interpreter): lengths
    /// 16, 17, 31, 33, every `start` and both fillers as above; the positions at the first and
    /// last lane of the W2 window, at both sides of `start` and of each window bound (15, 16,
    /// 31, 32); at each of them one of the marks, turned with `start`, so each fixed position
    /// meets all 13.
    #[test]
    fn late_starts_in_the_last_window() {
        use super::super::tests::check_tables;
        let lens: Vec<usize> = if cfg!(miri) {
            vec![16, 17, 31, 33]
        } else {
            (16..=80).collect()
        };
        // Upper case, x, the 4 delimiters, '@', 2 forbidden host bytes, a query stop ('#'), a
        // fragment stop ('`'), a space, a control and a non-ASCII byte.
        let marks = *b"Qx/?#:@<%` \x01\x80";
        let mut case = 0;
        for &len in &lens {
            for filler in [*b"ab-c.de9", *b"a/b?c=d&"] {
                let base: Vec<u8> = (0..len).map(|k| filler[k % 8]).collect();
                for start in len - 16..=len {
                    check_tables(&[Table::Scan], "late starts", case, &base, start);
                    case += 1;
                    for pos in len - 16..len {
                        let picked = if cfg!(miri) {
                            let edges = [
                                len - 16,
                                start.saturating_sub(1),
                                start,
                                15,
                                16,
                                31,
                                32,
                                len - 1,
                            ];
                            if !edges.contains(&pos) {
                                continue;
                            }
                            let k = (pos + start) % marks.len();
                            k..k + 1
                        } else {
                            0..marks.len()
                        };
                        for n in picked {
                            let m = marks[n];
                            let mut buf = base.clone();
                            buf[pos] = m;
                            // A second mark later in the window: an '@' after a delimiter,
                            // upper case after a stop.
                            if let Some(after) = buf.get_mut(pos + 1 + n % 3) {
                                *after = marks[(n + 5) % marks.len()];
                            }
                            check_tables(&[Table::Scan], "late starts", case, &buf, start);
                            case += 1;
                        }
                    }
                }
            }
        }
        assert!(case > 0);
    }

    /// The module docs (DL URL-SPEED-AT): an `@` past the first window gives false with every
    /// body and the scalar twin, as ada's SIMD bodies; an `@` in it decides by the delimiters
    /// before it; under 16 bytes left, every byte counts.
    #[test]
    fn an_at_past_the_first_window() {
        let cases: [(&[u8], bool); 8] = [
            (b"http://abcdefghijklmnopqrstuvwxyz@h/", false),
            (b"http://abcdefghijklmnopqrstuvwxyz/@", false),
            (b"http://abcdefghijklmno@h/", true),
            (b"http://abcdefghijklmn/@h/xxxxxxxxx", false),
            (b"http://abcdefghijklmnop@", false),
            (b"http://abcdefghijklmno@", true),
            (b"http://abcdefghijklmn@", true),
            (b"http://abc?@", false),
        ];
        for (input, want) in cases {
            assert_eq!(fast::authority_has_at_scalar(input, 7), want, "{input:?}");
            for p in super::super::tests::bodies_under_test(Table::Scan) {
                assert_eq!(
                    authority_has_at_with(p, input, 7),
                    want,
                    "{input:?} {:?}",
                    p.body()
                );
            }
        }
    }
}
