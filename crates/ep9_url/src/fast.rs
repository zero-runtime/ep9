// Ported for ep9 from ada-url include/ada/parser.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/parser.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/implementation.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The fast paths (R38 phase U5a, sections 3 and 10.4): the class tables, the scalar scanners
//! and the 3 fast paths of ada's `parser.cpp:1-1839` (declared at `parser.h:79-95`), and the 2
//! `can_parse` fronts of `implementation.cpp:35-397`. They are for speed only. Each one gives
//! the result of the general parser, byte for byte (the href and the 8 offsets), or declines
//! (`None`); then the general parser runs.
//!
//! ```text
//!  parse_url_impl, the STORE_VALUES form (parser.rs fast_entry, ada :1902-1946)
//!   no base   "????://" or "?????://", the host not an IP literal, no '@' before the first
//!             / ? # (authority_has_at)
//!             try_parse_simple_absolute                                       :1283-1653
//!               "http://" "https://" "ws://" "wss://" "ftp://" (lower case), then not / \,
//!               not a digit, not [
//!               the host: scan_plain_host (K_HOST_CLASS), 1 ..= 253 bytes, not "ends in a
//!               number", no "xn-"
//!               ':' after it ──► finish_simple_absolute_with_port              :1009-1277
//!               the rest: scan_path_run, scan_query_run, scan_hash_run (scan_rest)
//!                 every byte copyable, no dot segment: the href is the input (a "/" when
//!                 there is no path; the port in its canonical form, the default port off)
//!                 else, when there is no tab, LF or CR and no C0 control or space at the
//!                 end: the host is kept; parse_path, update_base_search and
//!                 update_unencoded_base_hash finish the URL
//!   a base    try_parse_simple_relative                                       :1655-1838
//!             a special base (not file, not an opaque path); "/p", "p", "?q" or "#f" with
//!             every byte copyable, no dot segment, no ':' before the first / ? #
//!   a hit     the href against the limit (ada :1931), the URL out; else the state machine
//!
//!  can_parse with no base (lib.rs, ada :467-489)
//!   try_can_parse_clean_http      "http://" or "https://" + a host of [a-z0-9-._~]  :89-173
//!   try_can_parse_absolute_fast   a special scheme (not file), the authority in 1 pass
//!                                                                                  :187-397
//!   Some(r): r (and the size rule of can_parse); None: the general can_parse
//! ```
//!
//! **The scanners and their SIMD bodies (R38 sections 4.4 and 5.2).** The scanners here are
//! ada's scalar loops (the bodies ada builds for a target with no SSE2 and no NEON), plus 2
//! SWAR forms on `u64` words that ada has too: the 8-byte scheme compare (ada's little-endian
//! form; `from_le_bytes` gives it on every target) and `eight_clean_http_host_bytes`. Phase
//! U5b (`simd/scan.rs`, table url-scan) adds the SIMD bodies of the 5 scanners: the SSSE3,
//! NEON and simd128 nibble tables (`make_stop_nibble_tables`, built from the class tables
//! here), the SSE2 compares (`parser.cpp:144-351` and the `#if` blocks of the scanners). Each
//! scanner below (`authority_has_at`, `scan_plain_host`, `scan_path_run`, `scan_query_run`,
//! `scan_hash_run`) calls the body of the table for the parse (`Scan`: on x86-64 the fast
//! entry of an SSE2 or SSSE3 body is compiled with its feature, lever UP-7); its scalar loop is
//! the scalar twin (`*_scalar`, `scan_stop_run`), which the twin tests of `simd` hold every body
//! to, and which the SIMD bodies run for the bytes after their last 16-byte window (`*_from`).
//! Every body gives the scalar twin's answer. `authority_has_at` reads one 16-byte window, as
//! ada's SIMD bodies do, and its scalar twin reads the same 16 bytes (DL URL-SPEED-AT).
//!
//! **The tests.** "fast = general" (R38 section 9.6, the U5a done line): the unit tests here
//! (ada's `try_parse_simple_absolute_ada_url`, each rule of each path, its scanners),
//! `tests/support/fast_paths.rs` (every L1 data input through both paths; seeded inputs; ada's
//! `simple_absolute_fuzz` and `simple_absolute_roller_fuzz`), and the fuzz targets
//! `url_fast_paths` and `url_can_parse`.
//!
//! **Where the port differs from ada.** ada's relative fast path starts from a whole copy of
//! the base (`out = base`, `parser.cpp:1765`), then clears what the input replaces. The port
//! does 2 things another way, so that a hit equals the general result as a whole `Url` (its
//! derived `PartialEq` reads every field):
//!
//! ```text
//!  the host type   ada's copy keeps the base's (IPv4, IPv6); ada's general path copies the
//!                  host with update_host_to_base_host, which leaves the default. ada's 2 paths
//!                  differ there (ada_get_host_type shows it); the port's hit takes the default,
//!                  as its general path does
//!  the buffer      ada's copy holds the whole base (clear_hash and clear_search resize, never
//!                  shrink); the port copies only the part of the base that the result keeps,
//!                  so a hit does not hold the base's query and fragment (or, for "/p", its
//!                  path; for "p", the last segment of its path), into a buffer with room for
//!                  the result and no more (a fallible reserve: a size the target cannot give
//!                  declines). The bytes and the offsets are the same
//! ```
//!
//! `can_parse_with` checks the input length before the fronts (ada runs its fronts first, so
//! that it reads its global limit only when it needs it; the port's limit is a field of
//! `Options`): the result is the same, and an input over the limit is not scanned.
//!
//! The C++ forms and their Rust forms:
//!
//! ```text
//!  template <class result_type>             the url_aggregator branch only (ada::url is out,
//!                                           R38 D-2)
//!  bool, an out parameter; is_valid = true  Option<Url>: None is false; the Some is the
//!                                           is_valid = true line (P-2); the simple absolute
//!                                           path gives an Option<Hit> to the parse: a hit
//!                                           whose href is the input is made in the parse's
//!                                           result (lever UP-31)
//!  goto scan_query, scan_query_boundary,    scan_rest: the state of each label, in a loop
//!  scan_hash, after_rest (twice)            (the 2 copies in ada differ only in the search
//!                                           form of a path that is not copyable; same result)
//!  std::string_view::npos                   Option<usize>
//!  size_t positions in the input            usize; each offset of the result is written by
//!                                           hit_components or offset_of on a Flow with the
//!                                           bound of the parse (P-3); a break declines
//!  char host_buf[256] (a lowered copy for   no copy: both tests read the host as it is (the
//!  the 2 host tests)                        number test takes mixed case; "xn-" in any case)
//!  first8 via memcpy (little-endian)        u64::from_le_bytes of the first 8 bytes
//! ```

use crate::character_sets;
use crate::checkers;
use crate::components::{OMITTED, UrlComponents};
use crate::helpers;
use crate::href::{Href, SPILL_MIN};
use crate::scheme::{self, SchemeType};
use crate::simd::{self, Picked};
use crate::tables;
use crate::unicode;
use crate::url::{Flow, HostType, Url, ix, offset_of, offsets_of};

/// The class of a byte of a plain host: 0 a host byte, 1 a host delimiter (`/ ? # :`), 2
/// reject (a C0 control, space, a byte at or above 0x7F, `< > @ [ \ ] ^ | %`). ada
/// `k_host_class` (`parser.cpp:70-88`).
pub(crate) const K_HOST_CLASS: [u8; 256] = tables::build!(u8, 2, |c| host_class(c));

/// The class of byte `c` in [`K_HOST_CLASS`], as ada's consteval lambda gives it.
const fn host_class(c: u8) -> u8 {
    if c < 0x21 || c > 0x7E {
        2
    } else if matches!(c, b'/' | b'?' | b'#' | b':') {
        1
    } else if tables::has(b"<>@[\\]^|%", c) {
        2
    } else {
        0
    }
}

/// The class of a path byte: 0 copy, 1 `?` or `#`, 2 needs work (a C0 control, space, a byte
/// at or above 0x7F, `" < > ` { } ^ \ %`). The apostrophe is copyable in a path. ada `k_path`
/// (`parser.cpp:90-109`).
pub(crate) const K_PATH: [u8; 256] =
    tables::build!(u8, 2, |c| copy_class(c, b"\"<>`{}^\\%", b"?#"));

/// The class of a byte of a special query: 0 copy, 1 `#`, 2 needs work (a C0 control, space, a
/// byte at or above 0x7F, `" < > '`). The apostrophe must be encoded. ada `k_query`
/// (`parser.cpp:111-126`).
pub(crate) const K_QUERY: [u8; 256] = tables::build!(u8, 2, |c| copy_class(c, b"\"<>'", b"#"));

/// The class of a fragment byte: 0 copy, 2 needs work (a C0 control, space, a byte at or above
/// 0x7F, `" < > ``). `?`, `#` and `%` are copyable. ada `k_hash` (`parser.cpp:128-142`).
pub(crate) const K_HASH: [u8; 256] = tables::build!(u8, 2, |c| copy_class(c, b"\"<>`", b""));

/// The class of byte `c` in the path, query and fragment tables: 0 for 0x21 ..= 0x7E, then 2
/// for the bytes of `work` and 1 for the bytes of `stop`; 2 for every other byte.
const fn copy_class(c: u8, work: &[u8], stop: &[u8]) -> u8 {
    if c < 0x21 || c > 0x7E || tables::has(work, c) {
        2
    } else if tables::has(stop, c) {
        1
    } else {
        0
    }
}

/// The number of decimal digits of a port (the URL Standard writes a port with no leading
/// zero): ada `port_decimal_digit_count` (`parser.cpp:199-207`).
fn port_decimal_digit_count(mut port: u32) -> u32 {
    let mut digits = 1;
    while port >= 10 {
        port /= 10;
        digits += 1;
    }
    digits
}

/// Appends `:` and the decimal port: ada `append_canonical_port` (`parser.cpp:209-216`; ada
/// writes the digits with `std::to_chars`).
fn append_canonical_port(buffer: &mut Href, port: u32) {
    buffer.push(b':');
    let mut digits = [0u8; 10];
    let mut n = port;
    let mut used = 0;
    for slot in digits.iter_mut().rev() {
        *slot = b'0' + (n % 10) as u8;
        n /= 10;
        used += 1;
        if n == 0 {
            break;
        }
    }
    buffer.extend_from_slice(digits.get(digits.len() - used..).unwrap_or_default());
}

/// The 5 scanners with one body of table url-scan (`simd::scan`), in 2 forms (lever UP-7, DL
/// URL-SPEED-SIMD). A [`Picked`] matches on its body at each call (aarch64, wasm32, the scalar
/// twin, the tests). On x86-64 the fast entry of the SSE2 or SSSE3 body runs with the window
/// closures of that body, made in a function with its feature
/// (`simd::scan::parse_fast_first_with`), so the scanners inline into the fast paths there. The
/// scanner functions below take either.
pub(crate) trait Scan: Copy {
    /// [`authority_has_at`].
    fn scan_at(self, p: &[u8], host_start: usize) -> bool;
    /// [`scan_plain_host`].
    fn scan_host(self, b: &[u8], start: usize) -> Option<PlainHost>;
    /// [`scan_path_run`].
    fn scan_path(self, b: &[u8], i: &mut usize, maybe_dot_segment: &mut bool);
    /// [`scan_query_run`].
    fn scan_query(self, b: &[u8], i: &mut usize);
    /// [`scan_hash_run`].
    fn scan_hash(self, b: &[u8], i: &mut usize);
}

/// The dispatchers of `simd::scan`: a match on the body at each call.
impl Scan for Picked {
    fn scan_at(self, p: &[u8], host_start: usize) -> bool {
        simd::scan::authority_has_at_with(self, p, host_start)
    }

    fn scan_host(self, b: &[u8], start: usize) -> Option<PlainHost> {
        simd::scan::scan_plain_host_with(self, b, start)
    }

    fn scan_path(self, b: &[u8], i: &mut usize, maybe_dot_segment: &mut bool) {
        simd::scan::scan_path_run_with(self, b, i, maybe_dot_segment);
    }

    fn scan_query(self, b: &[u8], i: &mut usize) {
        simd::scan::scan_query_run_with(self, b, i);
    }

    fn scan_hash(self, b: &[u8], i: &mut usize) {
        simd::scan::scan_hash_run_with(self, b, i);
    }
}

/// Whether an `@` is in the authority (from `host_start`) before the first `/`, `?` or `#`:
/// ada `authority_has_at` (`parser.cpp:353-402`), with the body `scan` of table url-scan
/// ([`Scan`]; the parse picks it once). The gate of `fast_entry` in `parser.rs`.
#[inline(always)]
pub(crate) fn authority_has_at(scan: impl Scan, p: &[u8], host_start: usize) -> bool {
    scan.scan_at(p, host_start)
}

/// The scalar twin of [`authority_has_at`]: ada's scalar loop (`parser.cpp:392-401`) over the
/// first 16 bytes from `host_start` at most. ada's SIMD bodies (`:363-389`) read one 16-byte
/// window when 16 or more bytes are left, so an `@` past it gives false; this twin keeps that
/// rule, so every body gives its answer (DL URL-SPEED-AT; a gate only: a false answer runs the
/// fast path, which declines at the `@` or at the `:` of a port that is not digits).
pub(crate) fn authority_has_at_scalar(p: &[u8], host_start: usize) -> bool {
    for &c in p.get(host_start..).unwrap_or_default().iter().take(16) {
        if c == b'@' {
            return true;
        }
        if matches!(c, b'/' | b'?' | b'#') {
            return false;
        }
    }
    false
}

/// What [`scan_plain_host`] found.
#[derive(Debug, PartialEq)]
pub(crate) struct PlainHost {
    /// The first `/ ? # :` after the host, or the input length.
    pub(crate) end: usize,
    /// An ASCII upper-case letter in the host.
    pub(crate) has_upper: bool,
    /// A lower-case `x` in the host.
    pub(crate) has_x: bool,
}

/// The end of a plain host from `start`, with its 2 flags; `None` when a byte of class 2 comes
/// before the end (a forbidden host code point). ada `scan_plain_host` (`parser.cpp:418-598`),
/// with the body `scan` of table url-scan ([`Scan`]).
#[inline(always)]
fn scan_plain_host(scan: impl Scan, b: &[u8], start: usize) -> Option<PlainHost> {
    scan.scan_host(b, start)
}

/// The scalar twin of [`scan_plain_host`]: ada's scalar loop (`parser.cpp:580-597`; ada's
/// flags count host bytes only, also in its SIMD bodies).
pub(crate) fn scan_plain_host_scalar(b: &[u8], start: usize) -> Option<PlainHost> {
    scan_plain_host_from(b, start, false, false)
}

/// The scalar loop of [`scan_plain_host`] from `start` with the flags so far: the bytes that
/// a SIMD body leaves after its last window.
pub(crate) fn scan_plain_host_from(
    b: &[u8],
    start: usize,
    mut has_upper: bool,
    mut has_x: bool,
) -> Option<PlainHost> {
    for (i, &c) in b.iter().enumerate().skip(start) {
        match tables::at(&K_HOST_CLASS, c) {
            1 => {
                return Some(PlainHost {
                    end: i,
                    has_upper,
                    has_x,
                });
            }
            2 => return None,
            _ => {}
        }
        if c.is_ascii_uppercase() {
            has_upper = true;
        } else if c == b'x' {
            has_x = true;
        }
    }
    Some(PlainHost {
        end: b.len(),
        has_upper,
        has_x,
    })
}

/// Notes a `.` at `pos` that may start a dot segment: it is the first byte of the run, or it
/// follows a `/`. ada `note_possible_dot_segment` (`parser.cpp:600-606`).
pub(crate) fn note_possible_dot_segment(
    b: &[u8],
    pos: usize,
    run_start: usize,
    maybe_dot_segment: &mut bool,
) {
    if pos == run_start || pos.checked_sub(1).and_then(|p| b.get(p)) == Some(&b'/') {
        *maybe_dot_segment = true;
    }
}

/// Moves `i` to the first path byte of class 1 or 2 (or the end), noting a `.` that may start
/// a dot segment: ada `scan_path_run` (`parser.cpp:656-825`), with the body `scan` of table
/// url-scan ([`Scan`]).
#[inline(always)]
fn scan_path_run(scan: impl Scan, b: &[u8], i: &mut usize, maybe_dot_segment: &mut bool) {
    scan.scan_path(b, i, maybe_dot_segment);
}

/// The scalar twin of [`scan_path_run`]: ada's scalar loop (`parser.cpp:815-824`).
pub(crate) fn scan_path_run_scalar(b: &[u8], i: &mut usize, maybe_dot_segment: &mut bool) {
    let run_start = *i;
    scan_path_run_from(b, i, run_start, maybe_dot_segment);
}

/// The scalar loop of [`scan_path_run`] from `i` for a run that started at `run_start`: the
/// bytes that a SIMD body leaves after its last window. It counts in a local and writes `i`
/// once at the end.
pub(crate) fn scan_path_run_from(
    b: &[u8],
    i: &mut usize,
    run_start: usize,
    maybe_dot_segment: &mut bool,
) {
    let mut k = *i;
    while let Some(&c) = b.get(k) {
        if tables::at(&K_PATH, c) != 0 {
            break;
        }
        if c == b'.' {
            note_possible_dot_segment(b, k, run_start, maybe_dot_segment);
        }
        k += 1;
    }
    *i = k;
}

/// Moves `i` to the first byte of `class` that is not 0 (or the end): ada's macro
/// `ADA_SCAN_STOP_RUN` (`parser.cpp:827-965`), its scalar form (`:956-964`): the scalar twin
/// of [`scan_query_run`] and [`scan_hash_run`]. It counts in a local and writes `i` once at
/// the end.
pub(crate) fn scan_stop_run(b: &[u8], i: &mut usize, class: &[u8; 256]) {
    let mut k = *i;
    while b.get(k).is_some_and(|&c| tables::at(class, c) == 0) {
        k += 1;
    }
    *i = k;
}

/// Moves `i` to the first query byte of class 1 or 2: ada `scan_query_run`
/// (`parser.cpp:967-970`), with the body `scan` of table url-scan ([`Scan`]).
#[inline(always)]
fn scan_query_run(scan: impl Scan, b: &[u8], i: &mut usize) {
    scan.scan_query(b, i);
}

/// Moves `i` to the first fragment byte of class 2: ada `scan_hash_run` (`parser.cpp:972-975`),
/// with the body `scan` of table url-scan ([`Scan`]).
#[inline(always)]
fn scan_hash_run(scan: impl Scan, b: &[u8], i: &mut usize) {
    scan.scan_hash(b, i);
}

/// Whether a dot segment ends at `after` in `path` (the end, a `/`, or one more `.` and then
/// the end or a `/`): the test that ada writes twice in `path_has_dot_segment`.
fn dot_segment_ends_at(path: &[u8], after: usize) -> bool {
    match path.get(after) {
        None => true,
        Some(b'/') => true,
        Some(b'.') => matches!(path.get(after + 1), None | Some(b'/')),
        Some(_) => false,
    }
}

/// Whether `path` has a `.` or `..` segment: at the start (with or without a leading `/`) or
/// after a `/`. ada `path_has_dot_segment` (`parser.cpp:979-1005`).
fn path_has_dot_segment(path: &[u8]) -> bool {
    let Some(&first) = path.first() else {
        return false;
    };
    // "." / ".." at the start, with or without a leading '/'.
    let i = usize::from(first == b'/');
    if path.get(i) == Some(&b'.') && dot_segment_ends_at(path, i + 1) {
        return true;
    }
    let mut p = i;
    while let Some(q) = find_pair(path, b"/.", p) {
        let after = q + 2;
        if dot_segment_ends_at(path, after) {
            return true;
        }
        p = after;
    }
    false
}

/// Whether `host` holds `xn-` in any case: ada's `find("xn-")` on the lowered host
/// (`parser.cpp:1432-1436`). Lowering changes only `A-Z`, so a window of the lowered host is
/// `xn-` exactly when the window here is `xn-` in some case. Each `-` is found by
/// `helpers::find_byte` (8 bytes a step), and the 2 bytes before it are tested (lever UP-24):
/// `xn-` is in the host exactly when some `-` at `p >= 2` has `xn` in some case at `p - 2..p`.
fn has_xn_dash(host: &[u8]) -> bool {
    let mut from = 0;
    while let Some(k) = host
        .get(from..)
        .and_then(|rest| helpers::find_byte(rest, b'-'))
    {
        let p = from + k;
        if p.checked_sub(2)
            .and_then(|q| host.get(q..p))
            .is_some_and(|w| matches!(w, [b'x' | b'X', b'n' | b'N']))
        {
            return true;
        }
        from = p + 1;
    }
    false
}

/// The first position at or after `from` of the 2 bytes `pair`: `std::string_view::find`.
fn find_pair(hay: &[u8], pair: &[u8; 2], from: usize) -> Option<usize> {
    hay.get(from..)?
        .windows(2)
        .position(|w| w == pair)
        .map(|p| p + from)
}

/// The first position at or after `from` of `byte` in `hay`: `std::string_view::find`, by
/// `helpers::find_byte` (8 bytes a step, lever UP-24; not `find_byte_from`, whose test-build
/// count a cost test of the general parser reads).
fn find_from(hay: &[u8], byte: u8, from: usize) -> Option<usize> {
    helpers::find_byte(hay.get(from..)?, byte).map(|p| p + from)
}

/// Where the parts after the authority are, and whether every byte of them is copyable as
/// it is (ada's locals of the scan of the rest).
#[derive(Debug, PartialEq)]
struct Rest {
    /// A `/` starts the rest.
    has_path: bool,
    /// The `/` of the path (the start of the rest when there is no path).
    path_start: usize,
    /// The end of the path.
    path_end: usize,
    /// The `?` of the query.
    query_start: Option<usize>,
    /// The `#` of the fragment.
    hash_start: Option<usize>,
    /// Every byte of the path, query and fragment is copyable, and the path has no dot
    /// segment (ada `rest_simple`).
    rest_simple: bool,
}

/// The goto labels of ada's scan of the rest.
enum Label {
    ScanQuery,
    ScanQueryBoundary,
    ScanHash,
    AfterRest,
}

/// The scan of the path, query and fragment from `start` (right after the host, or after the
/// port), with the final check: ada `finish_simple_absolute_with_port` `:1042-1145` and
/// `try_parse_simple_absolute` `:1443-1532` (the same code twice; a path byte of class 2 is
/// followed by a loop at `:1070-1085` and by `find` at `:1471-1477`, which find the same `?`
/// and `#`). `None` when the rest is not copyable and the input has a tab, LF or CR, or ends
/// in a C0 control or space: the general parser removes and trims those, and
/// `parse_path`, `update_base_search` and `update_unencoded_base_hash` would encode them
/// (ada: "?a\nb" -> "?a%0Ab", "#f " -> "#f%20").
///
/// Inline in its 2 callers, as ada's code is (its labels are in the body of each caller): out of
/// line, the `Rest` goes back through memory and each field is loaded again.
#[inline(always)]
fn scan_rest(scan: impl Scan, input: &[u8], start: usize) -> Option<Rest> {
    let len = input.len();
    let mut i = start;
    let mut maybe_dot_segment = false;
    let mut rest = Rest {
        has_path: false,
        path_start: start,
        path_end: start,
        query_start: None,
        hash_start: None,
        rest_simple: true,
    };

    let mut label = match input.get(i) {
        Some(b'/') => {
            rest.has_path = true;
            rest.path_start = i;
            i += 1;
            scan_path_run(scan, input, &mut i, &mut maybe_dot_segment);
            match input.get(i) {
                None => {
                    rest.path_end = i;
                    Label::AfterRest
                }
                Some(&c) if tables::at(&K_PATH, c) == 1 => {
                    rest.path_end = i;
                    if c == b'?' {
                        rest.query_start = Some(i);
                        i += 1;
                        Label::ScanQuery
                    } else {
                        rest.hash_start = Some(i);
                        i += 1;
                        Label::ScanHash
                    }
                }
                Some(_) => {
                    rest.rest_simple = false;
                    let hash_start = find_from(input, b'#', i);
                    let query_start = find_from(input.get(..hash_start.unwrap_or(len))?, b'?', i);
                    rest.path_end = query_start.or(hash_start).unwrap_or(len);
                    rest.query_start = query_start;
                    rest.hash_start = hash_start;
                    Label::AfterRest
                }
            }
        }
        Some(b'?') => {
            rest.query_start = Some(i);
            i += 1;
            Label::ScanQuery
        }
        Some(b'#') => {
            rest.hash_start = Some(i);
            i += 1;
            Label::ScanHash
        }
        _ => Label::AfterRest,
    };

    loop {
        label = match label {
            Label::ScanQuery => {
                scan_query_run(scan, input, &mut i);
                match input.get(i) {
                    None => Label::AfterRest,
                    Some(b'#') => {
                        rest.hash_start = Some(i);
                        i += 1;
                        Label::ScanHash
                    }
                    Some(_) => {
                        rest.rest_simple = false;
                        Label::ScanQueryBoundary
                    }
                }
            }
            Label::ScanQueryBoundary => {
                rest.hash_start = find_from(input, b'#', i);
                Label::AfterRest
            }
            Label::ScanHash => {
                scan_hash_run(scan, input, &mut i);
                if i < len {
                    rest.rest_simple = false;
                }
                Label::AfterRest
            }
            Label::AfterRest => break,
        };
    }

    // after_rest:
    if rest.rest_simple
        && maybe_dot_segment
        && path_has_dot_segment(input.get(rest.path_start..rest.path_end)?)
    {
        rest.rest_simple = false;
    }

    // The general parser removes ASCII tab and newline anywhere in the input and trims a
    // trailing C0 control or space; this path does neither.
    if !rest.rest_simple
        && (input
            .last()
            .is_some_and(|&c| unicode::is_c0_control_or_space(c))
            || unicode::has_tabs_or_newline(input))
    {
        return None;
    }
    Some(rest)
}

/// The positions of the parts of a hit in its href, for [`hit_components`].
struct HitAt {
    /// After the `:` of the scheme.
    protocol_end: usize,
    /// After the `//` (ada `protocol_end + 2`): also the end of the (empty) username.
    host_start: usize,
    /// The end of the host.
    host_end: usize,
    /// The port number, or [`OMITTED`].
    port: u32,
    /// The start of the path.
    pathname_start: usize,
    /// The `?` of the query.
    search_start: Option<usize>,
    /// The `#` of the fragment.
    hash_start: Option<usize>,
}

/// The 8 offsets of a hit (ada writes them field by field: `parser.cpp:1182-1189, 1236-1251,
/// 1565-1572, 1595-1606, 1618-1629`). The positions go through [`offsets_of`] (rule P-3) in
/// order: one check of the last, the largest, so a position past the hard bound of the flow
/// breaks it, and the fast path declines (as one [`offset_of`] per position did). An omitted
/// query or fragment takes the position before it there (so the order holds), then is
/// [`OMITTED`]. Each caller gives `protocol_end < host_start <= host_end <= pathname_start <=
/// search_start <= hash_start` (lever UP-15). Inline: the `HitAt` then stays in registers.
#[inline(always)]
fn hit_components(at: &HitAt, flow: &mut Flow) -> UrlComponents {
    let search = at.search_start.unwrap_or(at.pathname_start);
    let hash = at.hash_start.unwrap_or(search);
    let positions = [
        at.protocol_end,
        at.host_start,
        at.host_end,
        at.pathname_start,
        search,
        hash,
    ];
    let [protocol, host, host_end, pathname, search, hash] = offsets_of(positions, flow);
    let given = |part: Option<usize>, offset: u32| if part.is_some() { offset } else { OMITTED };
    UrlComponents {
        protocol_end: protocol,
        username_end: host,
        host_start: host,
        host_end,
        port: at.port,
        pathname_start: pathname,
        search_start: given(at.search_start, search),
        hash_start: given(at.hash_start, hash),
    }
}

/// The URL of a hit before its buffer and offsets: the scheme type, a domain (or no) host
/// type, no opaque path (ada `:1147-1150`, `:1534-1537`; `is_valid = true` is the `Some` of
/// the caller, rule P-2).
fn new_hit(scheme_type: SchemeType, max_len: u32) -> Url {
    let mut out = Url::new(max_len);
    out.scheme_type = scheme_type;
    out.has_opaque_path = false;
    out.host_type = HostType::Default;
    out
}

/// The URL of a hit whose buffer and offsets are done, made in one piece (no [`new_hit`]
/// first, then 2 more writes): the fields of [`new_hit`] and the 2 parts.
fn hit_url(buffer: Href, offsets: UrlComponents, scheme_type: SchemeType, max_len: u32) -> Url {
    Url {
        buffer,
        components: offsets,
        max_len,
        scheme_type,
        host_type: HostType::Default,
        has_opaque_path: false,
    }
}

/// The result of the simple absolute fast path (lever UP-31, DL URL-SPEED-SLOT): the href is
/// the input byte for byte (`Input`: the parse makes the `Url` in its own result, with
/// `Href::from_slice` of the input), or a `Url` made here (`Built`).
#[cfg_attr(test, derive(PartialEq))]
pub(crate) enum Hit {
    /// The href is the input: the offsets and the scheme type of the hit.
    Input {
        /// The 8 offsets of the hit (in the input, which is the href).
        components: UrlComponents,
        /// The scheme type of the hit.
        scheme_type: SchemeType,
    },
    /// Any other hit.
    Built(Url),
}

impl Hit {
    /// The `Url` of the hit (the wrapper [`try_parse_simple_absolute`], the tests, the fuzz
    /// hook): an `Input` hit as the parse makes it (`parser::parse_fast_first`).
    pub(crate) fn into_url(self, input: &[u8], max_len: u32) -> Url {
        match self {
            Hit::Input {
                components,
                scheme_type,
            } => hit_url(Href::from_slice(input), components, scheme_type, max_len),
            Hit::Built(url) => url,
        }
    }
}

/// Lowers the ASCII letters of `buffer[start..end]` (ada `unicode::to_lower_ascii` on the host
/// of the buffer).
fn lower_host(buffer: &mut [u8], start: usize, end: usize) {
    if let Some(host) = buffer.get_mut(start..end) {
        unicode::to_lower_ascii(host);
    }
}

/// The query and the fragment of a rest that is not copyable, through the general helpers:
/// ada's lambda `apply_query_and_hash` (`parser.cpp:1161-1173`, `:1547-1559`).
fn apply_query_and_hash(out: &mut Url, input: &[u8], rest: &Rest, flow: &mut Flow) {
    if let Some(query_start) = rest.query_start {
        let q_end = rest.hash_start.unwrap_or(input.len());
        out.update_base_search_encoded(
            input.get(query_start + 1..q_end).unwrap_or_default(),
            &character_sets::SPECIAL_QUERY_PERCENT_ENCODE,
            flow,
        );
    }
    if let Some(hash_start) = rest.hash_start {
        let fragment = input.get(hash_start..).and_then(|h| h.get(1..));
        out.update_unencoded_base_hash(fragment.unwrap_or_default(), flow);
    }
}

/// The path of a rest, for `parse_path`: empty when there is no path.
fn path_view<'a>(input: &'a [u8], rest: &Rest) -> &'a [u8] {
    if rest.has_path {
        input
            .get(rest.path_start..rest.path_end)
            .unwrap_or_default()
    } else {
        &[]
    }
}

/// The result of a fast path: the URL, or `None` when an offset broke the flow (rule P-3; the
/// general parser then decides). Inline, so the `Url` is built once in the caller's result
/// (lever UP-30, DL URL-SPEED-SLOT): out of line it took the `Url` and gave it back, 2 moves.
#[inline(always)]
fn hit(out: Url, flow: &Flow) -> Option<Url> {
    if flow.too_long {
        return None;
    }
    Some(out)
}

/// The special scheme of a simple absolute URL (lower case, with its `//`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct SimpleScheme {
    /// The position after the `//`: the host start (ada `pos`).
    pos: usize,
    /// The scheme type.
    scheme_type: SchemeType,
    /// The position after the `:` (ada `protocol_end`).
    protocol_end: usize,
}

/// `text` (at most 8 bytes) as a little-endian `u64`, zero-padded, and the mask of its bytes:
/// the constants of ada's 8-byte compare, made from the text.
const fn prefix_word(text: &[u8]) -> (u64, u64) {
    let mut word = 0u64;
    let mut mask = 0u64;
    let mut rest = text;
    let mut shift = 0;
    while let [c, tail @ ..] = rest {
        word |= (*c as u64) << shift;
        mask |= 0xFF << shift;
        shift += 8;
        rest = tail;
    }
    (word, mask)
}

/// The 5 special schemes of the fast path, in ada's order of compare, with their 8-byte words.
const SIMPLE_SCHEMES: [(&[u8], SchemeType, (u64, u64)); 5] = [
    (b"https://", SchemeType::Https, prefix_word(b"https://")),
    (b"http://", SchemeType::Http, prefix_word(b"http://")),
    (b"wss://", SchemeType::Wss, prefix_word(b"wss://")),
    (b"ftp://", SchemeType::Ftp, prefix_word(b"ftp://")),
    (b"ws://", SchemeType::Ws, prefix_word(b"ws://")),
];

/// The scheme of `b` (6 or more bytes) when it starts with `https://`, `http://`, `wss://`,
/// `ftp://` or `ws://`, lower case: ada `parser.cpp:1298-1393`. ada compares one 8-byte word
/// with a mask per scheme on a little-endian host (and bytes for an input under 8 bytes, and on
/// a big-endian host); the 2 forms find the same scheme, and so does this one. Inline on
/// x86-64, where each body has its own copy of the simple absolute path ([`Scan`]).
#[cfg_attr(target_arch = "x86_64", inline(always))]
fn simple_special_scheme(b: &[u8]) -> Option<SimpleScheme> {
    let found = |(text, scheme_type, _): &(&[u8], SchemeType, (u64, u64))| SimpleScheme {
        pos: text.len(),
        scheme_type: *scheme_type,
        protocol_end: text.len() - 2,
    };
    match b.first_chunk::<8>() {
        Some(first8) => {
            // One 8-byte load and an integer compare per scheme.
            let first8 = u64::from_le_bytes(*first8);
            SIMPLE_SCHEMES
                .iter()
                .find(|(_, _, (word, mask))| first8 & mask == *word)
                .map(found)
        }
        None => SIMPLE_SCHEMES
            .iter()
            .find(|(text, _, _)| b.starts_with(text))
            .map(found),
    }
}

/// The port and the rest of a simple absolute URL whose host ends at a `:`: ada
/// `finish_simple_absolute_with_port` (`parser.cpp:1009-1277`, declared at `parser.h:83-88`),
/// its `url_aggregator` branch. The port is 1 or more digits up to 65535 (leading zeros
/// allowed) or empty, then `/ ? #` or the end; the default port of the scheme is dropped.
/// Inline on x86-64, so that the window closures of the body reach the function with its
/// feature ([`Scan`]); elsewhere as before.
#[cfg_attr(target_arch = "x86_64", inline(always))]
fn finish_simple_absolute_with_port(
    scan: impl Scan,
    input: &[u8],
    scheme: SimpleScheme,
    host_end: usize,
    has_upper: bool,
    max_len: u32,
    mut flow: Flow,
) -> Option<Hit> {
    let len = input.len();
    let host_start = scheme.pos;
    let mut p = host_end + 1;
    let mut port_value: u32 = 0;
    let mut any_digit = false;
    while let Some(&c) = input.get(p).filter(|c| c.is_ascii_digit()) {
        any_digit = true;
        port_value = port_value * 10 + u32::from(c - b'0');
        if port_value > 65535 {
            return None;
        }
        p += 1;
    }
    if input
        .get(p)
        .is_some_and(|&c| !matches!(c, b'/' | b'?' | b'#'))
    {
        return None;
    }
    let mut parsed_port = OMITTED;
    let default_port = u32::from(scheme::get_special_port_of_type(scheme.scheme_type));
    if any_digit && port_value != default_port {
        parsed_port = port_value;
    }
    let authority_end = p;

    let rest = scan_rest(scan, input, authority_end)?;

    if !rest.rest_simple {
        let mut out = new_hit(scheme.scheme_type, max_len);
        let mut buffer = not_simple_href(input, authority_end)?;
        buffer.extend_from_slice(input.get(..host_end)?);
        if parsed_port != OMITTED {
            append_canonical_port(&mut buffer, parsed_port);
        }
        if has_upper {
            lower_host(&mut buffer, host_start, host_end);
        }
        out.buffer = buffer;
        let pathname_start = out.buffer.len();
        out.components = hit_components(
            &HitAt {
                protocol_end: scheme.protocol_end,
                host_start,
                host_end,
                port: parsed_port,
                pathname_start,
                search_start: None,
                hash_start: None,
            },
            &mut flow,
        );
        out.parse_path(path_view(input, &rest), &mut flow);
        apply_query_and_hash(&mut out, input, &rest, &mut flow);
        return hit(out, &flow).map(Hit::Built);
    }

    let port_bytes = if parsed_port == OMITTED {
        0
    } else {
        1 + port_decimal_digit_count(parsed_port) as usize
    };
    let insert_slash = usize::from(!rest.has_path);
    let pathname_start = host_end + port_bytes;
    // ada adds tail_delta = pathname_start + insert_slash - authority_end (an int32_t) to a
    // position of the rest; each such position is at or after authority_end.
    let moved = |p: usize| pathname_start + insert_slash + (p - authority_end);
    let offsets = hit_components(
        &HitAt {
            protocol_end: scheme.protocol_end,
            host_start,
            host_end,
            port: parsed_port,
            pathname_start,
            search_start: rest.query_start.map(moved),
            hash_start: rest.hash_start.map(moved),
        },
        &mut flow,
    );
    if flow.too_long {
        return None;
    }
    let tail = input.get(authority_end..)?;
    let out_len = host_end + port_bytes + insert_slash + tail.len();
    // The href is the input when the port is in its canonical form (no leading 0) and a path
    // follows it: a query or a fragment right after the port gets a `/` first (insert_slash).
    let copy_input = out_len == len && insert_slash == 0 && parsed_port != OMITTED;
    if copy_input && !has_upper {
        // The parse copies the input into its own result (lever UP-31): no Url is made here.
        return Some(Hit::Input {
            components: offsets,
            scheme_type: scheme.scheme_type,
        });
    }
    let mut buffer = if copy_input {
        Href::from_slice(input)
    } else {
        let mut buffer = Href::with_room(out_len)?;
        buffer.extend_from_slice(input.get(..host_end)?);
        if parsed_port != OMITTED {
            append_canonical_port(&mut buffer, parsed_port);
        }
        if insert_slash == 1 {
            buffer.push(b'/');
        }
        buffer.extend_from_slice(tail);
        buffer
    };
    if has_upper {
        lower_host(&mut buffer, host_start, host_end);
    }
    Some(Hit::Built(hit_url(
        buffer,
        offsets,
        scheme.scheme_type,
        max_len,
    )))
}

/// The simple absolute fast path: an already canonical special URL of the form
/// `scheme://host[:port][/path][?query][#fragment]`. When the host is a plain domain but the
/// rest needs encoding or dot-segment removal, the host is kept and the general path, query
/// and fragment helpers finish the URL. ada `try_parse_simple_absolute` (`parser.cpp:
/// 1279-1653`, declared at `parser.h:79-81`), its `url_aggregator` branch. `None` when the
/// input does not have that form: then the general parser runs. `scan` is the body of table
/// url-scan, which the parse picks once for the `@` gate of its fast entry and this path
/// ([`Scan`]; inline on x86-64, as [`finish_simple_absolute_with_port`]). This form gives a
/// hit whose href is the input as [`Hit::Input`] (lever UP-31): the parse makes that `Url` in
/// its own result ([`try_parse_simple_absolute`] makes it here).
#[cfg_attr(target_arch = "x86_64", inline(always))]
pub(crate) fn simple_absolute_hit(
    scan: impl Scan,
    input: &[u8],
    max_len: u32,
    mut flow: Flow,
) -> Option<Hit> {
    let len = input.len();
    // Shortest accepted form is "ws://x" (6).
    if len < 6 {
        return None;
    }
    let scheme = simple_special_scheme(input)?;
    let pos = scheme.pos;
    if matches!(input.get(pos), Some(b'/' | b'\\')) {
        return None;
    }
    // Digit-led hosts are IPv4 or numeric; '[' is IPv6. Skip before scanning.
    if input
        .get(pos)
        .is_some_and(|&c| c.is_ascii_digit() || c == b'[')
    {
        return None;
    }

    let host_start = pos;
    let PlainHost {
        end: host_end,
        has_upper,
        has_x,
    } = scan_plain_host(scan, input, pos)?;
    if host_start == host_end {
        return None;
    }
    let host_len = host_end - host_start;
    if host_len > 253 {
        return None;
    }
    {
        // ada tests a lowered copy when the host has an upper-case letter. Both tests here read
        // the host as it is: last_label_may_be_a_number gives the same answer on mixed case,
        // and has_xn_dash takes "xn-" in any case, so no copy is made.
        let host = input.get(host_start..host_end)?;
        if checkers::last_label_may_be_a_number(host) {
            return None;
        }
        // Punycode is "xn--...". The host scan already notes a lower-case 'x'; an upper-case
        // 'X' is covered by has_upper.
        if (has_x || has_upper) && has_xn_dash(host) {
            return None;
        }
    }

    if input.get(host_end) == Some(&b':') {
        return finish_simple_absolute_with_port(
            scan, input, scheme, host_end, has_upper, max_len, flow,
        );
    }

    let rest = scan_rest(scan, input, host_end)?;

    if !rest.rest_simple {
        // The host is a plain domain. The general helpers finish the path, the query and the
        // fragment, so percent-encoding and dot segments do not parse the authority again.
        let mut out = new_hit(scheme.scheme_type, max_len);
        out.buffer = not_simple_href(input, host_end)?;
        out.buffer.extend_from_slice(input.get(..host_end)?);
        if has_upper {
            lower_host(&mut out.buffer, host_start, host_end);
        }
        out.components = hit_components(
            &HitAt {
                protocol_end: scheme.protocol_end,
                host_start,
                host_end,
                port: OMITTED,
                pathname_start: host_end,
                search_start: None,
                hash_start: None,
            },
            &mut flow,
        );
        out.parse_path(path_view(input, &rest), &mut flow);
        apply_query_and_hash(&mut out, input, &rest, &mut flow);
        return hit(out, &flow).map(Hit::Built);
    }

    // need_slash: with no path the path is "/", put before the query and the fragment, so
    // they move 1 byte. The rest starts at host_end, with or without a path.
    let slash = usize::from(!rest.has_path);
    let offsets = hit_components(
        &HitAt {
            protocol_end: scheme.protocol_end,
            host_start,
            host_end,
            port: OMITTED,
            pathname_start: rest.path_start,
            search_start: rest.query_start.map(|q| q + slash),
            hash_start: rest.hash_start.map(|h| h + slash),
        },
        &mut flow,
    );
    if flow.too_long {
        return None;
    }
    if rest.has_path && !has_upper {
        // The href is the input as it is (ada: assign copies once): the parse copies it into its
        // own result (lever UP-31), so no Url is made here.
        return Some(Hit::Input {
            components: offsets,
            scheme_type: scheme.scheme_type,
        });
    }
    let mut buffer = if rest.has_path {
        // ada: assign copies once (an upper-case host is lowered in the copy below).
        Href::from_slice(input)
    } else {
        let mut buffer = Href::with_room(len.checked_add(1)?)?;
        buffer.extend_from_slice(input.get(..host_end)?);
        buffer.push(b'/');
        buffer.extend_from_slice(input.get(host_end..)?);
        buffer
    };
    if has_upper {
        lower_host(&mut buffer, host_start, host_end);
    }
    Some(Hit::Built(hit_url(
        buffer,
        offsets,
        scheme.scheme_type,
        max_len,
    )))
}

/// The simple absolute fast path as a `Url` ([`simple_absolute_hit`], an [`Hit::Input`] made
/// into its `Url`): the tests, `tests/support/fast_paths.rs` and the fuzz hook
/// `fuzz_fast_entry` call this form (the parse takes the [`Hit`]).
#[cfg_attr(target_arch = "x86_64", inline(always))]
#[allow(
    dead_code,
    reason = "the tests and the fuzz hook (a cargo fuzz build only) call it; the parse does not"
)]
pub(crate) fn try_parse_simple_absolute(
    scan: impl Scan,
    input: &[u8],
    max_len: u32,
    flow: Flow,
) -> Option<Url> {
    simple_absolute_hit(scan, input, max_len, flow).map(|hit| hit.into_url(input, max_len))
}

/// The simple relative fast path: `/path`, a path-relative input (`foo`, `c/d?q`), `?query`
/// or `#fragment` against a special base that is not `file` and has no opaque path, with every
/// byte copyable and no dot segment. A scheme-relative input (`//`, `/\`) and a first segment
/// with a `:` (a scheme) stay on the state machine. ada `try_parse_simple_relative`
/// (`parser.cpp:1655-1838`, declared at `parser.h:90-93`), its `url_aggregator` branch. `scan`
/// is the body of table url-scan, which the parse picks once ([`Scan`]; inline on x86-64, as
/// [`finish_simple_absolute_with_port`]).
#[cfg_attr(target_arch = "x86_64", inline(always))]
pub(crate) fn try_parse_simple_relative(
    scan: impl Scan,
    input: &[u8],
    base: &Url,
    max_len: u32,
    mut flow: Flow,
) -> Option<Url> {
    if !base.is_special() || base.scheme_type == SchemeType::File || base.has_opaque_path {
        return None;
    }
    let (&first, after_first) = input.split_first()?;
    let len = input.len();
    let path_relative = !matches!(first, b'/' | b'?' | b'#');
    if first == b'/' && matches!(after_first.first(), Some(b'/' | b'\\')) {
        return None;
    }
    // A ':' before the first / ? # is a scheme, not a path segment.
    if path_relative
        && input
            .iter()
            .find(|&&c| matches!(c, b'/' | b'?' | b'#' | b':'))
            == Some(&b':')
    {
        return None;
    }

    let mut i = 0;
    let mut path_end = 0;
    let mut query_start = None;
    let mut hash_start = None;
    let mut maybe_dot_segment = false;
    let has_path = first == b'/' || path_relative;

    if has_path {
        if first == b'/' {
            i = 1;
        }
        scan_path_run(scan, input, &mut i, &mut maybe_dot_segment);
        if input.get(i).is_some_and(|&c| tables::at(&K_PATH, c) == 2) {
            return None;
        }
        path_end = i;
        match input.get(i) {
            Some(b'?') => {
                query_start = Some(i);
                i += 1;
                scan_query_run(scan, input, &mut i);
                if let Some(&c) = input.get(i) {
                    if c != b'#' {
                        return None;
                    }
                    hash_start = Some(i);
                    i += 1;
                    scan_hash_run(scan, input, &mut i);
                    if i < len {
                        return None;
                    }
                }
            }
            Some(b'#') => {
                hash_start = Some(i);
                i += 1;
                scan_hash_run(scan, input, &mut i);
                if i < len {
                    return None;
                }
            }
            Some(_) => return None,
            None => {}
        }
    } else if first == b'?' {
        query_start = Some(0);
        i = 1;
        scan_query_run(scan, input, &mut i);
        if let Some(&c) = input.get(i) {
            if c != b'#' {
                return None;
            }
            hash_start = Some(i);
            i += 1;
            scan_hash_run(scan, input, &mut i);
            if i < len {
                return None;
            }
        }
    } else {
        hash_start = Some(0);
        i = 1;
        scan_hash_run(scan, input, &mut i);
        if i < len {
            return None;
        }
    }

    let path_start = 0;
    if has_path && maybe_dot_segment && path_has_dot_segment(input.get(path_start..path_end)?) {
        return None;
    }

    // ada: out = base, then clear_hash and clear_search for "/p", "p" and "?q" (module docs,
    // "Where the port differs from ada"). The port copies only the part of the base that the
    // result keeps, with the same bytes and offsets (RelativeKeep), into a buffer that has
    // room for the result and no more. The host type is the default (the general parser's),
    // and the limit is the limit of this parse (R38 D-15).
    let bc = base.components;
    let kept = RelativeKeep::of(base, first);
    let mut buffer = exact_buffer(kept.size(len)?)?;
    buffer.extend_from_slice(base.buffer.get(..kept.keep)?);
    if kept.slash {
        buffer.push(b'/');
    }
    let mut out = Url {
        buffer,
        components: UrlComponents {
            search_start: if first == b'#' {
                bc.search_start
            } else {
                OMITTED
            },
            hash_start: OMITTED,
            ..bc
        },
        max_len,
        scheme_type: base.scheme_type,
        host_type: HostType::Default,
        has_opaque_path: false,
    };

    let q_end = hash_start.unwrap_or(len);
    let query = query_start.map(|q| input.get(q + 1..q_end).unwrap_or_default());
    let hash = hash_start.map(|h| input.get(h + 1..).unwrap_or_default());

    if first == b'/' {
        out.update_base_pathname(input.get(path_start..path_end)?, &mut flow);
    } else if path_relative {
        // ada: update_base_pathname(prefix + rel), where prefix is the base path up to its
        // last '/' (or "/" when it has none). The buffer holds the prefix now, so the input
        // segment goes after it. The 2 forms give the same bytes and offsets: the base has a
        // host (special, not file), so update_base_pathname neither adds nor removes a "/.".
        out.append_base_pathname(input.get(path_start..path_end)?, &mut flow);
    }
    if let Some(query) = query {
        // Not update_base_search: it strips a leading '?' and would collapse "??a=b" into
        // "?a=b".
        out.components.search_start = offset_of(out.buffer.len(), &mut flow);
        out.buffer.push(b'?');
        out.buffer.extend_from_slice(query);
    }
    if let Some(hash) = hash {
        out.update_unencoded_base_hash(hash, &mut flow);
    }
    // The offsets copied from the base meet the bound of this flow too (P-3; with the hard
    // bound they always do: the base was parsed under it).
    let c = out.components;
    let copied = [
        c.protocol_end,
        c.username_end,
        c.host_start,
        c.host_end,
        c.pathname_start,
        c.search_start,
        c.hash_start,
    ];
    if !flow.fits(&copied, 0) {
        return None;
    }
    hit(out, &flow)
}

/// The start of a relative hit's buffer: `base.buffer[..keep]`, then a `/` when `slash`. The
/// input follows, copied as it is (every byte of a hit is copyable).
///
/// ```text
///  input  keep, in base "http://h/a/b?q#f"           the kept prefix    result
///  "/p"   the pathname start                         "http://h"         "http://h/p"
///  "p"    after the last '/' of the base path        "http://h/a/"      "http://h/a/p"
///  "?q"   the end of the path                        "http://h/a/b"     "http://h/a/b?q"
///  "#f"   the hash start (the query stays)           "http://h/a/b?q"   "http://h/a/b?q#f"
/// ```
///
/// For `p`, the last segment of the base path is not copied: the result drops it. A base
/// path with no `/` (not one that the parser makes for a special URL) keeps up to the
/// pathname start, and `slash` adds the `/`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RelativeKeep {
    /// The length of the base prefix that the result keeps.
    keep: usize,
    /// A `/` after the prefix (ada's prefix `"/"` for a base path with no `/`).
    slash: bool,
}

impl RelativeKeep {
    /// What a relative input whose first byte is `first` keeps of `base`. Only a path-relative
    /// input reads the base path (for its last `/`).
    fn of(base: &Url, first: u8) -> RelativeKeep {
        let c = base.components;
        let hash_start = if c.hash_start == OMITTED {
            base.buffer.len()
        } else {
            ix(c.hash_start)
        };
        let path_end = if c.search_start == OMITTED {
            hash_start
        } else {
            ix(c.search_start)
        };
        let pathname_start = ix(c.pathname_start);
        let (keep, slash) = match first {
            b'#' => (hash_start, false),
            b'/' => (pathname_start, false),
            b'?' => (path_end, false),
            _ => match base.get_pathname().iter().rposition(|&b| b == b'/') {
                Some(last) => (pathname_start + last + 1, false),
                None => (pathname_start, true),
            },
        };
        RelativeKeep { keep, slash }
    }

    /// The length of the result for an input of `len` bytes: the kept prefix, the `/`, the
    /// input. `None` when the sum does not fit in a `usize`.
    fn size(self, len: usize) -> Option<usize> {
        self.keep
            .checked_add(usize::from(self.slash))?
            .checked_add(len)
    }
}

/// An empty href with room for exactly `size` bytes (the size of the result), or `None` when
/// the target cannot give it ([`Href::with_room`], lever UP-29: inline up to 126 bytes, no heap
/// block; else one block of exactly `size`, `Vec::with_capacity` up to 4096 bytes, else
/// `try_reserve_exact`). The size comes from the input and the base, and a `Vec` holds at most
/// `isize::MAX` bytes (2 GiB on wasm32), where `Vec::with_capacity` panics; `None` declines the
/// fast path, and the general parser runs. A bound takes [`not_simple_href`].
fn exact_buffer(size: usize) -> Option<Href> {
    Href::with_room(size)
}

/// The room a fast not-simple hit of an input of `len` bytes needs, its authority (the scheme,
/// the host and the port text as written) ending at `authority_end` (lever UP-19): the
/// authority (the canonical port is never longer than its text), 1 for the `/` of an empty
/// path, and 3 for each byte after it (each path, query and fragment byte is at most `%XX`;
/// `scan_rest` declined every input with a tab, LF or CR, so no byte comes from elsewhere, and
/// dot segments only cut). So `parse_path` and the query and fragment writers never grow the
/// href. The hits size it by [`not_simple_room`] (this bound, made tight past 252 bytes).
/// `None` when the sum does not fit in a `usize` (the fast path declines).
fn not_simple_bound(len: usize, authority_end: usize) -> Option<usize> {
    let rest = len.checked_sub(authority_end)?;
    authority_end
        .checked_add(1)?
        .checked_add(rest.checked_mul(3)?)
}

/// Whether byte `c` is in the 256-bit map `set`: `character_sets::bit_at` as a `const fn`
/// (no index: a slice pattern walks to byte `c >> 3`), for [`NOT_SIMPLE_EXTRA`].
const fn in_map(set: &[u8; 32], c: u8) -> bool {
    let mut rest: &[u8] = set;
    let mut skip = c >> 3;
    while let [byte, tail @ ..] = rest {
        if skip == 0 {
            return *byte & (1 << (c & 7)) != 0;
        }
        skip -= 1;
        rest = tail;
    }
    false
}

/// 2 for a byte that a writer of a fast not-simple hit may write as `%XX` (in the path, the
/// special-query or the fragment percent-encode set: `consume_prepared_path`,
/// `apply_query_and_hash`, `update_unencoded_base_hash`), else 0: the bytes such a byte adds.
const NOT_SIMPLE_EXTRA: [u8; 256] = tables::build!(u8, 0, |c| {
    if in_map(&character_sets::PATH_PERCENT_ENCODE, c)
        || in_map(&character_sets::SPECIAL_QUERY_PERCENT_ENCODE, c)
        || in_map(&character_sets::FRAGMENT_PERCENT_ENCODE, c)
    {
        2
    } else {
        0
    }
});

/// The room of a fast not-simple hit (the F review, finding C1): the worst case
/// [`not_simple_bound`] up to 252 bytes, where [`Href::with_bound`] keeps the href inline (a
/// spill makes 252, which holds it). Past 252 the worst case would put a short href on the
/// heap (`http://h` and 41 `/.`: a bound of 255 for a 9-byte href), so the bound is made
/// tight: the authority, 1 for the `/` of an empty path, each byte after it once, and 2 more
/// for each byte of [`NOT_SIMPLE_EXTRA`]. It holds by the proof of [`not_simple_bound`]: a
/// byte in none of the 3 sets is written as itself (`\` as `/`) or cut, never as `%XX`, and
/// the href never holds more than the bytes read so far give. It is at most the worst case,
/// so the sum fits. One pass over the rest, only past 252. `None` as [`not_simple_bound`].
fn not_simple_room(input: &[u8], authority_end: usize) -> Option<usize> {
    let worst = not_simple_bound(input.len(), authority_end)?;
    if worst <= SPILL_MIN {
        return Some(worst);
    }
    let rest = input.get(authority_end..)?;
    let extra: usize = rest
        .iter()
        .map(|&c| usize::from(tables::at(&NOT_SIMPLE_EXTRA, c)))
        .sum();
    authority_end
        .checked_add(1)?
        .checked_add(rest.len())?
        .checked_add(extra)
}

/// The empty href of a fast not-simple hit, with room for [`not_simple_room`]:
/// [`Href::with_bound`], inline up to 252 bytes (a result of up to 126 bytes makes no heap
/// block, a longer one spills once into 252), else one block of exactly the room (`None` when
/// the target cannot give it, or the room does not fit in a `usize`: the fast path declines).
/// The writers never grow it. Out of line: the 2 callers sit in the fast entry, which is inline
/// in the general parser, and a call keeps that code as it was (inline, `with_bound` moved the
/// code of the simple hits: +6.0 Ir per ds3 parse on arm64, the UP-29 fix).
#[inline(never)]
fn not_simple_href(input: &[u8], authority_end: usize) -> Option<Href> {
    Href::with_bound(not_simple_room(input, authority_end)?)
}

/// 1 for a byte of a clean HTTP host: `a-z 0-9 - . _ ~`. ada `clean_http_host_byte`
/// (`implementation.cpp:37-46`).
const CLEAN_HTTP_HOST_BYTE: [bool; 256] = tables::build!(bool, false, |c| {
    c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'-' | b'.' | b'_' | b'~')
});

/// `0x01` in each byte of a word.
const K_ONES: u64 = 0x0101_0101_0101_0101;

/// `0x80` in each byte of a word.
const K_HIGH: u64 = 0x8080_8080_8080_8080;

/// The high bit of each byte of `w` whose value is in `lo ..= hi`, for a `w` with no high bit
/// set and `hi` below 0x80: each `w | 0x80` byte is 0x80 or more and each data byte is 0x7F or
/// less, so no subtraction borrows across bytes (and the `u64` subtractions cannot wrap). ada
/// `swar_in_range` (`implementation.cpp:49-63`).
const fn swar_in_range(w: u64, lo: u8, hi: u8) -> u64 {
    let ge_lo = (w | K_HIGH) - K_ONES * lo as u64;
    let le_hi = ((K_ONES * hi as u64) | K_HIGH) - w;
    ge_lo & le_hi & K_HIGH
}

/// Whether the 8 bytes are clean HTTP host bytes (`a-z 0-9 - . _ ~`), with no table lookup:
/// ada `eight_clean_http_host_bytes` (`implementation.cpp:65-76`).
fn eight_clean_http_host_bytes(input: &[u8; 8]) -> bool {
    let w = u64::from_le_bytes(*input);
    if w & K_HIGH != 0 {
        return false;
    }
    let ok = swar_in_range(w, b'a', b'z')
        | swar_in_range(w, b'0', b'9')
        | swar_in_range(w, b'-', b'-')
        | swar_in_range(w, b'.', b'.')
        | swar_in_range(w, b'_', b'_')
        | swar_in_range(w, b'~', b'~');
    ok == K_HIGH
}

/// The minimal `can_parse` front for an already canonical `http://` or `https://` URL with a
/// host of `a-z 0-9 - . _ ~`: `Some(true)` or `Some(false)` when that decides, else `None` (the
/// next front runs). ada `try_can_parse_clean_http` (`implementation.cpp:78-173`; ada's
/// little-endian 8-byte compare, which its big-endian bytes match).
pub(crate) fn try_can_parse_clean_http(input: &[u8]) -> Option<bool> {
    let length = input.len();
    if length < 7 {
        return None;
    }

    let authority_start = match input.first_chunk::<8>() {
        Some(first8) => {
            let first8 = u64::from_le_bytes(*first8);
            let (https, _) = prefix_word(b"https://");
            let (http, http_mask) = prefix_word(b"http://");
            if first8 == https {
                8
            } else if first8 & http_mask == http {
                7
            } else {
                return None;
            }
        }
        None if input.starts_with(b"http://") => 7,
        None => return None,
    };

    if authority_start >= length {
        return Some(false);
    }

    let mut cursor = authority_start;
    while input
        .get(cursor..)
        .and_then(<[u8]>::first_chunk::<8>)
        .is_some_and(eight_clean_http_host_bytes)
    {
        cursor += 8;
    }
    while let Some(&c) = input.get(cursor) {
        if matches!(c, b'/' | b'?' | b'#') {
            break;
        }
        if !tables::at(&CLEAN_HTTP_HOST_BYTE, c) {
            return None;
        }
        cursor += 1;
    }

    let host_length = cursor - authority_start;
    if host_length == 0 {
        // Extra special-scheme slashes are normalization, not an empty host.
        if matches!(input.get(authority_start), Some(b'/' | b'\\')) {
            return None;
        }
        return Some(false);
    }
    if host_length > 253 || cursor.checked_sub(1).and_then(|c| input.get(c)) == Some(&b'.') {
        return None;
    }

    let host = input.get(authority_start..cursor)?;
    if checkers::last_label_may_be_a_number(host) {
        return None;
    }
    if host.contains(&b'x') && host.windows(3).any(|w| w == b"xn-") {
        return None;
    }

    // Once a special URL has a valid host, path, query and fragment bytes cannot make it
    // invalid: the full parser percent-encodes them as needed.
    Some(true)
}

/// The `can_parse` front for an absolute special URL that is not `file`, with no URL built and
/// no state machine: one forward pass over the bytes. `Some(true)`: the URL parses;
/// `Some(false)`: it does not; `None`: an edge case (credentials, IDNA, IPv4 forms, IPv6, tabs
/// and newlines, a relative or non-special URL, ...) for the full parser. ada
/// `try_can_parse_absolute_fast` (`implementation.cpp:175-397`).
pub(crate) fn try_can_parse_absolute_fast(input: &[u8]) -> Option<bool> {
    // The C0 control or space trim (tab, LF and CR are 0x20 or less: trimmed here too).
    let mut b = input;
    while let [first, rest @ ..] = b
        && *first <= 0x20
    {
        b = rest;
    }
    while let [rest @ .., last] = b
        && *last <= 0x20
    {
        b = rest;
    }
    let len = b.len();
    let Some(&b0) = b.first() else {
        return Some(false);
    };
    let at = |i: usize| b.get(i).copied().unwrap_or(0);

    // The scheme: HTTP and HTTPS first, then the general detection for ws, wss, ftp and edge
    // cases. HTTP and HTTPS are special and not file, so only `pos` matters.
    let mut pos = 0;
    if len >= 7
        && (b0 | 0x20) == b'h'
        && (at(1) | 0x20) == b't'
        && (at(2) | 0x20) == b't'
        && (at(3) | 0x20) == b'p'
    {
        if at(4) == b':' && at(5) == b'/' && at(6) == b'/' {
            pos = 7;
        } else if len >= 8
            && (at(4) | 0x20) == b's'
            && at(5) == b':'
            && at(6) == b'/'
            && at(7) == b'/'
        {
            pos = 8;
        }
        // Else: "httpe://", tabs in the scheme, ...: the general detection.
    }
    if pos == 0 {
        if !checkers::is_alpha(b0) {
            return Some(false);
        }
        // A ':' within the first 7 bytes: every special scheme has at most 5 bytes.
        let mut i = 1;
        let colon_pos = loop {
            if i >= 7 || i >= len {
                return None;
            }
            let c = at(i);
            if c == b':' {
                break i;
            }
            // Tabs and newlines in the scheme need the full parser to remove them.
            if unicode::is_ascii_tab_or_newline(c) {
                return None;
            }
            if !unicode::is_alnum_plus(c) {
                return Some(false);
            }
            i += 1;
        };
        // The scheme bytes lowered and classified by the perfect hash.
        let mut scheme_buf = [0u8; 6];
        for (slot, &c) in scheme_buf.iter_mut().zip(b.get(..colon_pos)?) {
            *slot = c | 0x20;
        }
        let scheme_type = scheme::get_scheme_type(scheme_buf.get(..colon_pos)?);
        // Only special schemes that are not file.
        if matches!(scheme_type, SchemeType::NotSpecial | SchemeType::File) {
            return None;
        }
        // A special URL needs no "//" ("http:example.com" is valid): the inline fallback.
        pos = colon_pos + 1;
        if pos + 2 > len || at(pos) != b'/' || at(pos + 1) != b'/' {
            return None;
        }
        pos += 2;
    }

    // skip_extra_slashes: the special authority ignore slashes state skips more '/' and '\'.
    while matches!(b.get(pos), Some(b'/' | b'\\')) {
        pos += 1;
    }

    // An IPv6 literal needs the full parser.
    if b.get(pos) == Some(&b'[') {
        return None;
    }

    // The authority and the host in one pass: the authority end and the port colon, the
    // forbidden domain code points, the IPv4 signs, "xn--" and tabs or newlines.
    let auth_start = pos;
    let mut auth_end = pos;
    let mut port_colon: Option<usize> = None;
    let mut all_dec_dots = true;
    while let Some(&c) = b.get(auth_end) {
        // Not ASCII: IDNA, the full parser.
        if c >= 0x80 {
            return None;
        }
        if matches!(c, b'/' | b'?' | b'#' | b'\\') {
            break;
        }
        if c == b':' {
            if port_colon.is_none() {
                port_colon = Some(auth_end);
            }
            auth_end += 1;
            continue;
        }
        // Credentials or percent-encoding: the full parser.
        if c == b'@' || c == b'%' {
            return None;
        }
        // A tab or newline in the authority: the full parser removes it first.
        if unicode::is_ascii_tab_or_newline(c) {
            return None;
        }
        // Port bytes are checked below.
        if port_colon.is_some() {
            auth_end += 1;
            continue;
        }
        // The forbidden domain code points not caught above.
        if c <= 0x20 || c == 0x7F || matches!(c, b'<' | b'>' | b'[' | b']' | b'^' | b'|') {
            return None;
        }
        if c != b'.' && !c.is_ascii_digit() {
            all_dec_dots = false;
        }
        // "xn--" anywhere in the host (not only at a label start): the IDNA validator.
        if (c | 0x20) == b'x'
            && auth_end + 4 <= len
            && (at(auth_end + 1) | 0x20) == b'n'
            && at(auth_end + 2) == b'-'
            && at(auth_end + 3) == b'-'
        {
            return None;
        }
        auth_end += 1;
    }

    let host_end = port_colon.unwrap_or(auth_end);
    // An empty host is invalid for a special URL.
    if auth_start == host_end {
        return Some(false);
    }
    let host = b.get(auth_start..host_end)?;
    if all_dec_dots {
        // All decimal digits and dots: the fast IPv4 parser, then the port.
        if checkers::try_parse_ipv4_fast(host) == checkers::IPV4_FAST_FAIL {
            // ".", "..", "1.2.3.500": maybe a domain; the full parser.
            return None;
        }
    } else if checkers::last_label_may_be_a_number(host) {
        return None;
    }

    // validate_port:
    if let Some(port_colon) = port_colon {
        let mut pp = b.get(port_colon + 1..auth_end)?;
        if !pp.is_empty() {
            // Leading zeros do not count toward the 5-digit maximum.
            while let [b'0', rest @ ..] = pp {
                pp = rest;
            }
            if pp.len() > 5 {
                return Some(false);
            }
            let mut pv: u32 = 0;
            for &c in pp {
                if !c.is_ascii_digit() {
                    return Some(false);
                }
                pv = pv * 10 + u32::from(c - b'0');
            }
            if pv > 65535 {
                return Some(false);
            }
        }
    }

    // The path, the query and the fragment always parse: the parser encodes what is there.
    Some(true)
}

#[cfg(test)]
#[allow(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a failed check panics"
)]
pub(crate) mod tests {
    use super::*;
    use crate::href::{INLINE, SPILL_MIN};
    use crate::parser;

    /// The body of table url-scan for this process (the scanners take it).
    fn pick() -> Picked {
        simd::pick(simd::Table::Scan)
    }

    /// The general parser alone (no fast entry).
    fn general(input: &[u8], base: Option<&Url>) -> Result<Url, crate::ParseError> {
        parser::parse_url_body::<true, false>(input, base, u32::MAX, Flow::new())
    }

    /// The simple absolute fast path, with the default limit.
    fn absolute(input: &str) -> Option<Url> {
        try_parse_simple_absolute(pick(), input.as_bytes(), u32::MAX, Flow::new())
    }

    /// The simple relative fast path against `base`, with the default limit.
    fn relative(input: &str, base: &str) -> Option<Url> {
        let base = general(base.as_bytes(), None).unwrap();
        try_parse_simple_relative(pick(), input.as_bytes(), &base, u32::MAX, Flow::new())
    }

    /// A hit equals the general parse: the href, the offsets, the scheme type, the opaque
    /// path flag, the limit and the host type, then the whole `Url` (`==`).
    fn assert_same(fast: &Url, general: &Url) {
        assert_eq!(fast.href(), general.href());
        assert_eq!(fast.components, general.components, "{}", fast.href());
        assert_eq!(fast.scheme_type, general.scheme_type);
        assert_eq!(fast.has_opaque_path, general.has_opaque_path);
        assert_eq!(fast.max_len, general.max_len);
        assert_eq!(fast.host_type, general.host_type, "{}", fast.href());
        assert!(fast == general, "{}", fast.href());
    }

    /// The absolute fast path takes `input` and gives the general result.
    fn hits(input: &str) -> Url {
        let fast = absolute(input).unwrap_or_else(|| panic!("no hit: {input:?}"));
        let general = general(input.as_bytes(), None).unwrap();
        assert_same(&fast, &general);
        fast
    }

    /// The absolute fast path declines `input`.
    fn declines(input: &str) {
        assert!(absolute(input).is_none(), "a hit: {input:?}");
    }

    /// The relative fast path takes `input` against `base` and gives the general result.
    fn rel_hits(input: &str, base: &str) -> Url {
        let base_url = general(base.as_bytes(), None).unwrap();
        let fast = relative(input, base).unwrap_or_else(|| panic!("no hit: {input:?}"));
        let general = general(input.as_bytes(), Some(&base_url)).unwrap();
        assert_same(&fast, &general);
        fast
    }

    #[test]
    fn class_tables() {
        // ada's lambdas, byte by byte.
        for c in 0..=255u8 {
            let printable = (0x21..=0x7E).contains(&c);
            let host = match c {
                b'/' | b'?' | b'#' | b':' => 1,
                b'<' | b'>' | b'@' | b'[' | b'\\' | b']' | b'^' | b'|' | b'%' => 2,
                _ if printable => 0,
                _ => 2,
            };
            assert_eq!(tables::at(&K_HOST_CLASS, c), host, "host {c:#x}");
            let path = match c {
                b'"' | b'<' | b'>' | b'`' | b'{' | b'}' | b'^' | b'\\' | b'%' => 2,
                b'?' | b'#' => 1,
                _ if printable => 0,
                _ => 2,
            };
            assert_eq!(tables::at(&K_PATH, c), path, "path {c:#x}");
            let query = match c {
                b'"' | b'<' | b'>' | b'\'' => 2,
                b'#' => 1,
                _ if printable => 0,
                _ => 2,
            };
            assert_eq!(tables::at(&K_QUERY, c), query, "query {c:#x}");
            let hash = match c {
                b'"' | b'<' | b'>' | b'`' => 2,
                _ if printable => 0,
                _ => 2,
            };
            assert_eq!(tables::at(&K_HASH, c), hash, "hash {c:#x}");
            let clean = c.is_ascii_lowercase()
                || c.is_ascii_digit()
                || matches!(c, b'-' | b'.' | b'_' | b'~');
            assert_eq!(tables::at(&CLEAN_HTTP_HOST_BYTE, c), clean, "clean {c:#x}");
        }
    }

    #[test]
    fn copyable_bytes_need_no_encoding() {
        // A copyable byte of each table is not in the matching percent-encode set, so a copy
        // is what the general parser writes (the reason the tables are what they are).
        for c in 0..=255u8 {
            if tables::at(&K_PATH, c) == 0 {
                assert!(!character_sets::bit_at(
                    &character_sets::PATH_PERCENT_ENCODE,
                    c
                ));
            }
            if tables::at(&K_QUERY, c) == 0 {
                assert!(!character_sets::bit_at(
                    &character_sets::SPECIAL_QUERY_PERCENT_ENCODE,
                    c
                ));
            }
            if tables::at(&K_HASH, c) == 0 {
                assert!(!character_sets::bit_at(
                    &character_sets::FRAGMENT_PERCENT_ENCODE,
                    c
                ));
            }
            if tables::at(&K_HOST_CLASS, c) == 0 {
                assert!(!unicode::is_forbidden_domain_code_point(c), "{c:#x}");
            }
        }
    }

    #[test]
    fn port_digits() {
        for (port, digits) in [(0, 1), (9, 1), (10, 2), (99, 2), (100, 3), (65535, 5)] {
            assert_eq!(port_decimal_digit_count(port), digits);
            let mut buffer = Href::from_slice(b"x");
            append_canonical_port(&mut buffer, port);
            assert_eq!(buffer.as_slice(), format!("x:{port}").as_bytes());
        }
        let mut buffer = Href::new();
        append_canonical_port(&mut buffer, u32::MAX);
        assert_eq!(buffer.as_slice(), b":4294967295");
    }

    #[test]
    fn authority_at_sign() {
        // Before the first / ? #, from host_start.
        assert!(authority_has_at(pick(), b"http://u@h/", 7));
        assert!(authority_has_at(pick(), b"http://u:p@h", 7));
        assert!(!authority_has_at(pick(), b"http://h/u@x", 7));
        assert!(!authority_has_at(pick(), b"http://h?@", 7));
        assert!(!authority_has_at(pick(), b"http://h#@", 7));
        assert!(!authority_has_at(pick(), b"http://h", 7));
        assert!(!authority_has_at(pick(), b"http://", 7));
        assert!(!authority_has_at(pick(), b"http", 7));
        // One 16-byte window, as ada's SIMD bodies (DL URL-SPEED-AT): an '@' past it gives
        // false, and the fast path then declines at the '@' (the general parser gives the URL).
        assert!(!authority_has_at(
            pick(),
            b"http://abcdefghijklmnopqrstu@h/",
            7
        ));
        assert!(authority_has_at(pick(), b"http://abcdefghijklmno@h/", 7));
        for input in [
            "http://abcdefghijklmnopqrstu@h/",
            "http://abcdefghijklmnop:pw@h/",
        ] {
            declines(input);
            let url = crate::parse(input.as_bytes(), None).unwrap();
            assert!(url.has_credentials(), "{input}");
        }
    }

    #[test]
    fn plain_host_scan() {
        let scan = |s: &str| scan_plain_host(pick(), s.as_bytes(), 7);
        assert_eq!(
            scan("http://Ex.example/a"),
            Some(PlainHost {
                end: 17,
                has_upper: true,
                has_x: true
            })
        );
        // The flags count host bytes only.
        assert_eq!(
            scan("http://a.b/X?x"),
            Some(PlainHost {
                end: 10,
                has_upper: false,
                has_x: false
            })
        );
        assert_eq!(scan("http://ab").map(|h| h.end), Some(9));
        assert_eq!(scan("http://ab:1").map(|h| h.end), Some(9));
        assert_eq!(scan("http://ab#").map(|h| h.end), Some(9));
        for bad in [
            "http://a b",
            "http://a@b",
            "http://a%b",
            "http://a\\b",
            "http://a\x7fb",
        ] {
            assert_eq!(scan(bad), None, "{bad:?}");
        }
        assert_eq!(scan_plain_host(pick(), "http://é".as_bytes(), 7), None);
    }

    #[test]
    fn path_scan_and_dot_segments() {
        let run = |s: &str, start: usize| {
            let (mut i, mut dot) = (start, false);
            scan_path_run(pick(), s.as_bytes(), &mut i, &mut dot);
            (i, dot)
        };
        assert_eq!(run("/abc?q", 1), (4, false));
        assert_eq!(run("/a b", 1), (2, false));
        assert_eq!(run("/./x", 1), (4, true));
        assert_eq!(run(".x", 0), (2, true));
        assert_eq!(run("/a.b", 1), (4, false));
        assert_eq!(run("/a/.b#", 1), (5, true));
        assert_eq!(run("/a%2e", 1), (2, false));

        for (path, dot) in [
            ("", false),
            ("/", false),
            ("/.", true),
            ("/..", true),
            ("/./", true),
            ("/../", true),
            (".", true),
            ("..", true),
            ("./a", true),
            ("../a", true),
            ("/a/.", true),
            ("/a/..", true),
            ("/a/./b", true),
            ("/a/../b", true),
            ("/.a", false),
            ("/..a", false),
            ("/a.", false),
            ("/a/.b", false),
            ("/a/...", false),
            ("/style.css", false),
            ("a./", false),
        ] {
            assert_eq!(path_has_dot_segment(path.as_bytes()), dot, "{path:?}");
        }
    }

    #[test]
    fn query_and_hash_scans() {
        let q = |s: &str| {
            let mut i = 0;
            scan_query_run(pick(), s.as_bytes(), &mut i);
            i
        };
        let h = |s: &str| {
            let mut i = 0;
            scan_hash_run(pick(), s.as_bytes(), &mut i);
            i
        };
        assert_eq!(q("a=b&c#d"), 5);
        assert_eq!(q("a'b"), 1);
        assert_eq!(q("a`b?{}"), 6);
        assert_eq!(h("a?#%b"), 5);
        assert_eq!(h("a`b"), 1);
        assert_eq!(h("a b"), 1);
    }

    #[test]
    fn scheme_words() {
        let s = |input: &str| simple_special_scheme(input.as_bytes()).map(|s| s.scheme_type);
        assert_eq!(s("https://x"), Some(SchemeType::Https));
        assert_eq!(s("http://xy"), Some(SchemeType::Http));
        assert_eq!(s("http://x"), Some(SchemeType::Http));
        assert_eq!(s("wss://xyz"), Some(SchemeType::Wss));
        assert_eq!(s("ftp://xyz"), Some(SchemeType::Ftp));
        assert_eq!(s("ws://xyzw"), Some(SchemeType::Ws));
        // The short forms (6 and 7 bytes).
        assert_eq!(s("ws://x"), Some(SchemeType::Ws));
        assert_eq!(s("wss://"), Some(SchemeType::Wss));
        assert_eq!(s("ftp://"), Some(SchemeType::Ftp));
        assert_eq!(s("http://"), Some(SchemeType::Http));
        for no in [
            "HTTP://x", "https:/x", "file://x", "http:x", "httpx://", "ws:/x", "wsx://x", "ftp:",
        ] {
            assert_eq!(s(no), None, "{no:?}");
        }
        let https = simple_special_scheme(b"https://a").unwrap();
        assert_eq!((https.pos, https.protocol_end), (8, 6));
        let ws = simple_special_scheme(b"ws://a").unwrap();
        assert_eq!((ws.pos, ws.protocol_end), (5, 3));
    }

    #[test]
    fn try_parse_simple_absolute_ada_url() {
        // ada tests/basic_tests.cpp:2242-2316, TEST(basic_tests, try_parse_simple_absolute_ada_url)
        // (an ada::url test; here on the one URL type).
        let u = hits("https://example.com/path?q=1#f");
        assert_eq!(u.href(), "https://example.com/path?q=1#f");
        assert_eq!(u.hostname(), "example.com");
        assert_eq!(u.pathname(), "/path");
        assert_eq!(u.search(), "?q=1");
        assert_eq!(u.hash(), "#f");

        let u = hits("http://EXAMPLE.COM");
        assert_eq!(u.hostname(), "example.com");
        assert_eq!(u.pathname(), "/");
        assert_eq!(u.href(), "http://example.com/");

        let u = hits("http://example.com:8080/x");
        assert_eq!(u.port(), "8080");
        assert_eq!(u.href(), "http://example.com:8080/x");

        let u = hits("http://example.com:80/x");
        assert_eq!(u.port(), "");
        assert_eq!(u.href(), "http://example.com/x");

        declines("http://192.168.1.1/x");
        // ada's next 2 cases call the fast path direct: it declines at the '@' (the host scan)
        // and at the 3rd '/' (the byte after "//").
        declines("http://user@example.com/x");
        declines("http:////example.com/x");

        let u = hits("https://example.com/foo/../bar");
        assert_eq!(u.pathname(), "/bar");
        assert_eq!(u.href(), "https://example.com/bar");

        // A host with an 'x' that is not Punycode; a long query; ".css" is not a dot segment.
        let u = hits("https://example.com/style.css?q=abcdefghijklmnopqrstuvwxyz012345");
        assert_eq!(u.pathname(), "/style.css");
        assert_eq!(u.search(), "?q=abcdefghijklmnopqrstuvwxyz012345");

        // "/." after a 16-byte path prefix (ada: the SIMD window and the tail agree).
        let u = hits("https://example.com/0123456789abcdef/./x");
        assert_eq!(u.pathname(), "/0123456789abcdef/x");

        // ada's host is the same label under a real top-level domain; .invalid stands in.
        declines("https://xn--nxasmq6b.invalid/");
    }

    /// The host tests read the host as it is (no lowered copy): "xn-" in any case declines, as
    /// ada's find on the lowered host; a mixed-case host that ends in a number declines.
    /// Every string over `x X n N - a .` of `max` bytes or fewer (`7^0 + .. + 7^max`), each
    /// passed to `f`.
    pub(crate) fn every_xn_string(max: usize, mut f: impl FnMut(&[u8])) {
        const ALPHABET: &[u8; 7] = b"xXnN-a.";
        let mut buf = Vec::with_capacity(max);
        for len in 0..=max {
            let count = 7usize.pow(len as u32);
            for mut n in 0..count {
                buf.clear();
                for _ in 0..len {
                    buf.push(ALPHABET[n % 7]);
                    n /= 7;
                }
                f(&buf);
            }
        }
    }

    #[test]
    fn xn_dash_and_find_from_equal_their_old_forms() {
        // Lever UP-24: has_xn_dash by find_byte equals its windows(3) form on every string over
        // `x X n N - a .` of 0-7 bytes (960,800; 0-4 under Miri).
        let max = if cfg!(miri) { 4 } else { 7 };
        let mut strings = 0;
        every_xn_string(max, |s| {
            let old = s
                .windows(3)
                .any(|w| matches!(w, [b'x' | b'X', b'n' | b'N', b'-']));
            assert_eq!(has_xn_dash(s), old, "{s:?}");
            strings += 1;
        });
        assert_eq!(
            strings,
            (0..=max as u32).map(|k| 7usize.pow(k)).sum::<usize>()
        );
        // find_from against the byte loop at every `from` in 0..=len+1, lengths 0-40.
        let lens = if cfg!(miri) { 0..=17 } else { 0..=40 };
        for len in lens {
            let hay: Vec<u8> = (0..len).map(|k| b"ab#?c#d?"[k % 8]).collect();
            for byte in *b"#?z" {
                for from in 0..=len + 1 {
                    let old = hay
                        .get(from..)
                        .and_then(|r| r.iter().position(|&c| c == byte))
                        .map(|p| p + from);
                    assert_eq!(find_from(&hay, byte, from), old, "{hay:?} {byte} {from}");
                }
            }
        }
    }

    #[test]
    fn host_tests_on_mixed_case() {
        // has_xn_dash against the lowered compare, for every case of the 3 bytes and others.
        for w in [
            b"xn-", b"Xn-", b"xN-", b"XN-", b"xn_", b"xm-", b"yn-", b"-xn", b"x-n",
        ] {
            let lowered = w.to_ascii_lowercase();
            assert_eq!(has_xn_dash(w), lowered == b"xn-", "{w:?}");
        }
        assert!(has_xn_dash(b"ab.XN--c"));
        assert!(!has_xn_dash(b"xn"));
        assert!(!has_xn_dash(b""));
        for input in [
            "https://XN--nxasmq6b.invalid/",
            "http://a.Xn--b/",
            "http://EXN-A/",
        ] {
            declines(input);
        }
        // "1.2.3.4" is digit-led (skipped earlier); these are not.
        for input in ["http://A.0X10/", "http://Ab.1/", "http://a.B.0xFF/"] {
            declines(input);
        }
        // Upper case and an 'x' that is not "xn-": the hit lowers the host.
        let u = hits("http://EXAMPLE.Com/x");
        assert_eq!(u.host(), "example.com");
        let u = hits("http://XNA.example/");
        assert_eq!(u.host(), "xna.example");
    }

    #[test]
    fn absolute_rules() {
        // Each rule of try_parse_simple_absolute: the hits give the general result.
        for input in [
            "ws://x",
            "wss://a.b/c",
            "ftp://h/p?q#f",
            "https://a.b.c.d.e.f.g/",
            "http://a",
            "http://a?",
            "http://a#",
            "http://a?q",
            "http://a#f",
            "http://a?q#f",
            "http://a/",
            "http://a/p/q/r.html",
            "http://a/~user/'quote'/!$&()*+,;=@:",
            "http://a/p?k='v'#h",
            "http://Example.COM/A",
            "http://ex-ample_x.example/",
            "http://a*b.c/",
            "http://a\"b/",
            "http://a{b}/",
            "http://a`b/",
            "http://a..b/",
            "http://a./",
            "http://.a/",
            "http://-/",
            "http://xn/",
            "http://ax-n/",
            "http://a.b1/",
            "http://a.0xg/",
            // Not copyable: the general helpers finish the rest.
            "http://a/b c",
            "http://a/b\x01c",
            "http://a/%41",
            "http://a/b\\c",
            "http://a/./b",
            "http://a/b/../c",
            "http://a/.",
            "http://a/..",
            "http://a/b^c",
            "http://a/{b}",
            "http://a/é",
            "http://a?b c",
            "http://a?b'c",
            "http://a?q#b c",
            "http://a#b c",
            "http://a#b`c",
            "http://a/b?c d#e f",
            "http://a/b c?d#e",
            "http://a/b%2e/./c?q",
            "http://A/b c",
            "http://a/b c#",
            "http://a/b c?",
            "http://a/\x7f",
        ] {
            hits(input);
        }
        for input in [
            // Too short, another scheme, upper-case scheme, no "//".
            "ws://",
            "x://a",
            "HTTP://a",
            "Https://a",
            "http:a",
            "http:/a",
            "file://a/",
            "foo://a/",
            // Extra slashes, a backslash, an IP form, an empty host.
            "http:///a",
            "http://\\a",
            "http://1.2.3.4/",
            "http://1a/",
            "http://[::1]/",
            "http:///",
            "http://?q",
            "http://#f",
            // A host byte the fast path rejects (the general parser decides).
            "http://a b/",
            "http://a%41/",
            "http://a@b/",
            "http://a\\b/",
            "http://a<b/",
            "http://a|b/",
            "http://a^b/",
            "http://a[b/",
            "http://é/",
            "http://a\tb/",
            // Ends in a number; Punycode.
            "http://a.1/",
            "http://a.0x1/",
            "http://a.1./",
            "http://a.09/",
            "http://a.1b/",
            "http://xn--a/",
            "http://XN--a/",
            "http://aXn-b/",
            "http://a.xn-b/",
            // A rest that is not copyable, with a tab, a newline or a trailing space.
            "http://a/b c\t",
            "http://a/b\nc ",
            "http://a/b c ",
            "http://a/b\x01",
            "http://a?b c\r",
            "http://a#b c\n",
        ] {
            declines(input);
        }
        // The host is at most 253 bytes.
        let host = "a".repeat(253);
        hits(&format!("http://{host}/"));
        declines(&format!("http://{host}a/"));
        let upper = "A".repeat(253);
        hits(&format!("http://{upper}/x"));
    }

    #[test]
    fn port_rules() {
        for input in [
            "http://a:8080",
            "http://a:8080/",
            "http://a:8080/p?q#f",
            "http://a:8080?q",
            "http://a:8080#f",
            "http://a:80/",
            "http://a:080/",
            "http://a:0000000080/",
            "http://a:/",
            "http://a:",
            "http://a:?q",
            "http://a:#f",
            "https://a:443/",
            "https://a:80/",
            "ws://a:80/",
            "wss://a:443/",
            "ftp://a:21/",
            "ftp://a:22/",
            "http://a:0/",
            "http://a:00/",
            "http://a:65535/",
            "http://a:065535/",
            "http://A:1/B",
            "http://a:1/b c",
            "http://a:080/b c?d e#f g",
            "http://a:81?b c",
            "http://a:81#b c",
            "http://a:81/./x",
        ] {
            hits(input);
        }
        for input in [
            "http://a:65536/",
            "http://a:99999999/",
            "http://a:8a/",
            "http://a:8:9/",
            "http://a:1@b/",
            "http://a:1\\b",
            "http://a: 1/",
            "http://a:1/b c ",
            "http://a:1/b\tc",
        ] {
            declines(input);
        }
    }

    #[test]
    fn relative_rules() {
        let base = "https://example.com/dir/page?q#h";
        for input in [
            "/",
            "/a",
            "/a/b",
            "a",
            "a/b",
            "a?x",
            "a#x",
            "?x",
            "?",
            "#",
            "#x",
            "?x#y",
            "/a?x#y",
            "a/b?c",
            "??a=b",
            "?#",
            "#?#",
            "/a'b",
            "a!$&()*+,;=@~",
            "/:x",
            "a/b:c",
        ] {
            rel_hits(input, base);
        }
        for input in [
            "", "//a", "/\\a", "a:b", "http:x", "./a", "../a", "a/./b", "a/..", ".", "..", "/.",
            "a b", "/a\\b", "a%41", "?a b", "?a'#b c", "#a b", "a\tb", " a", "a ", "a^b", "?q\n",
            ":", "?a'",
        ] {
            assert!(relative(input, base).is_none(), "{input:?}");
        }
        // A base the path does not take: not special, file, an opaque path.
        for base in ["foo://h/a", "file:///a/b", "mailto:x"] {
            assert!(relative("x", base).is_none(), "{base:?}");
        }
        // A base path with no '/' cannot be special; a base with a port, credentials, an
        // empty query and fragment.
        for base in [
            "http://h",
            "http://h:81/a/b",
            "http://u:p@h.invalid/a/b",
            "http://h/a?",
            "http://h/a#",
            "ws://h/a/b/",
            "http://h/a/b?q#f",
        ] {
            for input in ["c", "/c", "?c", "#c", "c?d#e"] {
                rel_hits(input, base);
            }
        }
        // The host type: the general parser leaves it at its default, and so does a hit (not
        // ada's fast path, which keeps the base's: module docs). Each kind of input.
        for base in ["http://1.2.3.4/a/b?q#h", "http://[::1]/a/b?q#h"] {
            let base_url = general(base.as_bytes(), None).unwrap();
            assert_ne!(base_url.host_type, HostType::Default);
            for input in ["c", "/c", "?c", "#c", "c?d#e"] {
                let fast = rel_hits(input, base);
                assert_eq!(fast.host_type, HostType::Default, "{input:?} {base:?}");
            }
        }
        // The limit of the parse, not the base's.
        let base_url = general(b"http://h/a", None).unwrap();
        let fast = try_parse_simple_relative(pick(), b"b", &base_url, 100, Flow::new()).unwrap();
        assert_eq!(fast.max_len, 100);
    }

    #[test]
    fn a_relative_hit_holds_only_what_it_keeps() {
        // A hit copies only the part of the base that the result keeps (RelativeKeep): not
        // the base's query and fragment, for "/p" not its path, and for "p" not the last
        // segment of its path. The bases: a 1,000-byte path (one segment of 999 bytes, or a
        // directory and a segment of 999 bytes), query and fragment.
        let n = 1000;
        let tail = format!("?{}#{}", "q".repeat(n), "f".repeat(n));
        for dir in ["/", "/d/"] {
            let segment = "p".repeat(n - dir.len());
            let base = format!("http://h{dir}{segment}{tail}");
            let base_url = general(base.as_bytes(), None).unwrap();
            let dir_end = "http://h".len() + dir.len();
            let path_end = "http://h".len() + n;
            let hash_start = path_end + 1 + n;
            assert_eq!(ix(base_url.components.search_start), path_end);
            assert_eq!(ix(base_url.components.hash_start), hash_start);
            // (input, the bytes of the base the result keeps)
            for (input, kept) in [
                ("/x", "http://h".len()),
                ("x", dir_end),
                ("x?y#z", dir_end),
                ("?y", path_end),
                ("?y#z", path_end),
                ("#z", hash_start),
            ] {
                let fast = rel_hits(input, &base);
                let first = input.as_bytes().first().copied().unwrap();
                let plan = RelativeKeep::of(&base_url, first);
                assert_eq!((plan.keep, plan.slash), (kept, false), "{input:?}");
                // The planned size is the length of the result, and the buffer has room for it
                // and no more (an upper bound: the reserve gives at least what it asks). Lever
                // UP-29 (by design): a result of 126 bytes or less is the inline href.
                assert_eq!(plan.size(input.len()), Some(fast.href().len()), "{input:?}");
                let held = fast.buffer.capacity();
                assert!(
                    held <= (kept + input.len()).max(INLINE),
                    "{input:?}: holds {held} bytes, keeps {kept} of the base"
                );
            }
        }
    }

    #[test]
    fn the_relative_size_is_the_result_size() {
        // The size a path-relative hit reserves does not count the base segment that it drops:
        // the keep is the same for a last segment of any length. So the 32-bit case below is
        // a test of the size alone, with no gigabyte allocated.
        let dir = "http://h/d/";
        for k in [1, 100, 10_000] {
            let base = general(format!("{dir}{}?q#f", "s".repeat(k)).as_bytes(), None).unwrap();
            let plan = RelativeKeep::of(&base, b'x');
            assert_eq!((plan.keep, plan.slash), (dir.len(), false), "{k}");
        }
        // So a base with a 1 GiB last segment and a 1 GiB input plan a buffer of about 1 GiB,
        // within the `isize::MAX` of wasm32. The r1 reserve (the whole base path, the input
        // and 1) asked more than 2 GiB there and panicked in `with_capacity`.
        const GIB: usize = 1 << 30;
        let wasm32_max = i32::MAX.unsigned_abs() as usize;
        let kept = |keep, slash| RelativeKeep { keep, slash };
        let size = kept(dir.len(), false).size(GIB).unwrap();
        assert_eq!(size, dir.len() + GIB);
        assert!(size <= wasm32_max);
        assert!((dir.len() + GIB) + GIB + 1 > wasm32_max);
        // Each kind of input, against one base.
        let base = general(b"http://h/a/b?q#f", None).unwrap();
        for (first, keep) in [(b'/', 8), (b'x', 11), (b'?', 12), (b'#', 14)] {
            let plan = RelativeKeep::of(&base, first);
            assert_eq!((plan.keep, plan.slash), (keep, false), "{first}");
            assert_eq!(plan.size(3), Some(keep + 3));
        }
        // A base path with no '/' (the parser does not make one for a special URL): the
        // result path is "/" and the input, so the size counts the '/'.
        let mut bare = general(b"http://h/", None).unwrap();
        bare.buffer.truncate("http://h".len());
        assert_eq!(bare.get_pathname(), b"");
        let plan = RelativeKeep::of(&bare, b'x');
        assert_eq!((plan.keep, plan.slash), (8, true));
        assert_eq!(plan.size(1), Some("http://h/x".len()));
        let fast = try_parse_simple_relative(pick(), b"x", &bare, u32::MAX, Flow::new()).unwrap();
        assert_eq!(fast.href(), "http://h/x");
        // Lever UP-29 (by design): the inline href, no heap block.
        assert!(!fast.buffer.is_heap());
        // The sum is checked: no wrap.
        assert_eq!(kept(usize::MAX, false).size(0), Some(usize::MAX));
        assert_eq!(kept(usize::MAX, false).size(1), None);
        assert_eq!(kept(usize::MAX, true).size(0), None);
        assert_eq!(kept(usize::MAX - 1, true).size(0), Some(usize::MAX));
        assert_eq!(kept(0, false).size(usize::MAX), Some(usize::MAX));
    }

    #[test]
    fn a_size_the_target_cannot_give_declines() {
        // Sizes past `isize::MAX` stand for the wasm32 case on any target: `try_reserve_exact`
        // refuses them before it allocates, and the fast path declines (no panic).
        for size in [usize::MAX, isize::MAX.unsigned_abs() + 1] {
            assert!(exact_buffer(size).is_none(), "{size}");
        }
        let buffer = exact_buffer(64).unwrap();
        assert!(buffer.is_empty() && buffer.capacity() >= 64);
        assert!(exact_buffer(0).unwrap().is_empty());
    }

    #[test]
    fn not_simple_hit_never_grows() {
        // Lever UP-19: a fast not-simple hit makes its href with room for the worst case
        // (`not_simple_bound`), so the path, query and fragment writers never grow it. Every
        // path, query and fragment byte here needs encoding (each byte of "é" and "€" is
        // non-ASCII), with and without a port (a kept one, a default one, one with leading
        // zeros), an empty path (the "/" put in), dot segments, and an upper-case host.
        let e = "é€";
        let inputs = [
            format!("http://h/{e}"),
            format!("http://h/{e}?{e}#{e}"),
            format!("http://h?{e}"),
            format!("http://h#{e}"),
            format!("http://h?{e}#{e}"),
            format!("https://Ex.COM/{e}/{e}?{e}"),
            format!("http://h/a/./b/../{e}"),
            "http://h/a/./b".to_string(),
            "http://h/./".to_string(),
            format!("http://h:8080/{e}?{e}#{e}"),
            format!("http://h:0081?{e}"),
            format!("http://h:80/{e}"),
            format!("http://h:/{e}"),
            format!("ws://h:65535#{e}"),
            format!("ftp://h:21/../{e}"),
        ];
        for input in &inputs {
            let fast = hits(input);
            let b = input.as_bytes();
            let host_start = b.windows(3).position(|w| w == b"://").unwrap() + 3;
            let authority_end = b[host_start..]
                .iter()
                .position(|c| matches!(c, b'/' | b'?' | b'#'))
                .map_or(b.len(), |k| host_start + k);
            let bound = not_simple_bound(b.len(), authority_end).unwrap();
            assert!(fast.href().len() <= bound, "{input:?}");
            // Lever UP-29 (by design): a bound of 126 bytes or less is the inline href.
            assert_eq!(
                fast.buffer.capacity(),
                bound.max(INLINE),
                "{input:?}: the href grew"
            );
        }
        // Bounds past 126 bytes (lever UP-29, `not_simple_href`; the bound is a worst case, not
        // the size): up to a room of 252 the href starts inline, so a result of 126 bytes or
        // less makes no heap block (the general parser keeps it inline too), and a longer one
        // spills once into 252 bytes, which hold the room (no grow); past 252, one block of
        // exactly the room (`with_capacity` up to 4096, `try_reserve_exact` above). Past a worst
        // case of 252 the room is tight (`not_simple_room`: each byte once, 2 more for each
        // byte to encode; the F review, finding C1). With and without a port.
        // (input, worst case, room, href length)
        let p = "é€".repeat(10);
        let long = [
            // A dot segment: inline.
            (
                "https://example.com/a/../b/c/d/e/f/g/h/i/j/k/l/m/n/o/p/q".to_string(),
                131,
                131,
                51,
            ),
            // A space in the query: inline.
            (
                "https://example.com/search/results/page?q=hello world&x=1".to_string(),
                134,
                134,
                59,
            ),
            // The port branch, a dot segment: inline.
            (format!("http://h:8080/./{}", "b".repeat(40)), 143, 143, 54),
            // One spill into 252.
            (format!("http://h/{}", "é".repeat(30)), 192, 192, 189),
            // The "/" of an empty path, one spill into 252.
            (format!("http://h?{}", "é".repeat(30)), 192, 192, 190),
            // One spill into 252.
            (format!("http://h/{}", "é".repeat(40)), 252, 252, 249),
            // A worst case of 255, a room of 251: one spill into 252.
            (format!("http://h/x{}", "é".repeat(40)), 255, 251, 250),
            // The port branch, one block of 471 ('?' and '#' count: the path set has them).
            (format!("http://h:8080/{p}?{p}#{p}"), 473, 471, 466),
            // One block of 4210 (`try_reserve_exact`).
            (format!("http://h/{}", "é".repeat(700)), 4212, 4210, 4209),
            // Finding C1: 41 "/." (a worst case of 255) give "http://h/": inline.
            (format!("http://h{}", "/.".repeat(41)), 255, 91, 9),
            // Finding C1, the port branch: inline.
            (format!("http://h:8080{}", "/.".repeat(41)), 260, 96, 14),
            // One space at the end of a long query (the '?' counts too): inline.
            (
                format!("https://example.com/search?q={} b", "a".repeat(80)),
                296,
                116,
                113,
            ),
            // The port branch of it: inline.
            (
                format!("https://example.com:8080/search?q={} b", "a".repeat(80)),
                301,
                121,
                118,
            ),
            // A known limit: bytes to encode that a later ".." cuts still count, so this
            // 9-byte href takes one block of the room (313).
            (format!("http://h/{}/..", "é".repeat(50)), 321, 313, 9),
        ];
        for (input, want_worst, want_room, want_len) in &long {
            let fast = hits(input);
            let b = input.as_bytes();
            let host_start = b.windows(3).position(|w| w == b"://").unwrap() + 3;
            let authority_end = b[host_start..]
                .iter()
                .position(|c| matches!(c, b'/' | b'?' | b'#'))
                .map_or(b.len(), |k| host_start + k);
            let worst = not_simple_bound(b.len(), authority_end).unwrap();
            let room = not_simple_room(b, authority_end).unwrap();
            let size = fast.href().len();
            assert_eq!(
                (worst, room, size),
                (*want_worst, *want_room, *want_len),
                "{input:?}"
            );
            assert!(size <= room && room <= worst, "{input:?}");
            let capacity = if room > SPILL_MIN {
                room
            } else if size > INLINE {
                SPILL_MIN
            } else {
                assert!(!general(b, None).unwrap().buffer.is_heap(), "{input:?}");
                INLINE
            };
            assert_eq!(fast.buffer.is_heap(), capacity > INLINE, "{input:?}");
            assert_eq!(fast.buffer.capacity(), capacity, "{input:?}: the href grew");
        }
        // The bound is a checked sum: a size that does not fit declines.
        assert_eq!(not_simple_bound(10, 4), Some(4 + 1 + 18));
        assert_eq!(not_simple_bound(4, 4), Some(5));
        assert_eq!(not_simple_bound(3, 4), None);
        assert_eq!(not_simple_bound(usize::MAX, 0), None);
        assert_eq!(not_simple_bound(usize::MAX, usize::MAX), None);
        // exact_buffer (lever UP-29: `Href::with_room`): inline up to 126 bytes, then
        // `with_capacity` up to 4096 bytes, `try_reserve_exact` above, `None` for a size the
        // target cannot give.
        for size in [0, 1, 64, INLINE, INLINE + 1, 4096] {
            let buffer = exact_buffer(size).unwrap();
            assert!(buffer.is_empty());
            assert_eq!(buffer.capacity(), size.max(INLINE));
        }
        assert!(exact_buffer(4097).unwrap().capacity() > 4096);
        assert!(exact_buffer(usize::MAX).is_none());
    }

    #[test]
    fn the_room_holds_every_not_simple_hit() {
        // The F review, finding C1 (`not_simple_room`). Its table is the 3 sets of the writers
        // (path, special query, fragment) byte for byte, and `in_map` is `bit_at`. Then 3,000
        // seeded inputs (30 under Miri) with a rest of 59-299 bytes (a worst case below and
        // past 252) of bytes to encode, dot segments, `%2e`, `\`, `?` and `#`, with and without
        // a port: each not-simple hit equals the general parse, its href fits in the room, and
        // the href never grew (126 inline, 252 after one spill, else exactly the room).
        let t0 = std::time::Instant::now();
        let sets = [
            &character_sets::PATH_PERCENT_ENCODE,
            &character_sets::SPECIAL_QUERY_PERCENT_ENCODE,
            &character_sets::FRAGMENT_PERCENT_ENCODE,
            &character_sets::QUERY_PERCENT_ENCODE,
            &character_sets::USERINFO_PERCENT_ENCODE,
        ];
        for c in 0..=255u8 {
            let want = sets[..3].iter().any(|set| character_sets::bit_at(set, c));
            let extra = tables::at(&NOT_SIMPLE_EXTRA, c);
            assert_eq!(extra, if want { 2 } else { 0 }, "{c:#04x}");
            for set in sets {
                assert_eq!(in_map(set, c), character_sets::bit_at(set, c), "{c:#04x}");
            }
        }
        let heads = [
            "http://h",
            "https://example.com",
            "ws://h:81",
            "ftp://h:0021",
        ];
        let parts = [
            "a", "bc", "/", "/.", "/..", "/./", "/%2e", "é", "€", " ", "\"", "'", "<", "`", "{",
            "^", "?", "#", "\\", "x/../",
        ];
        let mut rng = crate::simd::tests::Rng(0x5eed_c1c1);
        let cases = if cfg!(miri) { 30 } else { 3000 };
        let mut not_simple = 0;
        for case in 0..cases {
            let head = heads[case % heads.len()];
            let mut input = format!("{head}/");
            let want_len = head.len() + 60 + rng.below(240);
            while input.len() < want_len {
                input.push_str(parts[rng.below(parts.len())]);
            }
            input.push('z');
            let b = input.as_bytes();
            let Some(fast) = absolute(&input) else {
                continue;
            };
            assert_same(&fast, &general(b, None).unwrap());
            let authority_end = head.len();
            let rest = scan_rest(pick(), b, authority_end).unwrap();
            if rest.rest_simple {
                continue;
            }
            not_simple += 1;
            let room = not_simple_room(b, authority_end).unwrap();
            let size = fast.href().len();
            assert!(size <= room, "{input:?}");
            let capacity = if room > SPILL_MIN {
                room
            } else if size > INLINE {
                SPILL_MIN
            } else {
                INLINE
            };
            assert_eq!(fast.buffer.capacity(), capacity, "{input:?}: the href grew");
        }
        assert!(not_simple * 2 > cases, "{not_simple} of {cases}");
        assert!(t0.elapsed().as_secs() < 60, "{:?}", t0.elapsed());
    }

    #[test]
    fn a_broken_flow_declines() {
        // Rule P-3: an offset past the bound of the flow breaks it, and the fast path declines
        // (the general parser then fails on its own flow). At the largest offset of the hit
        // every offset fits.
        for input in [
            "http://host.invalid/path?query#frag",
            "http://host.invalid",
            "http://host.invalid:81/p?q",
            "http://host.invalid/a b?q",
            "http://host.invalid:81/a b?q",
            "http://host.invalid:81#f",
        ] {
            let c = absolute(input).unwrap().components;
            let top = [
                c.protocol_end,
                c.username_end,
                c.host_start,
                c.host_end,
                c.pathname_start,
                c.search_start,
                c.hash_start,
            ]
            .into_iter()
            .filter(|&o| o != OMITTED)
            .max()
            .unwrap();
            let at = |bound| {
                try_parse_simple_absolute(
                    pick(),
                    input.as_bytes(),
                    u32::MAX,
                    Flow::with_max_offset(bound),
                )
            };
            assert!(at(top - 1).is_none(), "{input}");
            assert!(at(top).is_some(), "{input}");
        }
        // The relative path checks the offsets it copied from the base.
        let base = general(b"http://u:p@h.invalid:81/a/b/c?q", None).unwrap();
        for input in [&b"d"[..], b"?x", b"/x", b"#x"] {
            assert!(
                try_parse_simple_relative(pick(), input, &base, u32::MAX, Flow::with_max_offset(8))
                    .is_none()
            );
            assert!(
                try_parse_simple_relative(pick(), input, &base, u32::MAX, Flow::new()).is_some()
            );
        }
    }

    /// Lever UP-31 (DL URL-SPEED-SLOT): a simple absolute hit whose href is the input (a path,
    /// no upper-case host letter, the port in its canonical form) is [`Hit::Input`], and its
    /// `Url` ([`Hit::into_url`], as the parse makes it) is the general result, whose href is the
    /// input; each other shape of hit is [`Hit::Built`] and equals the general result: no path
    /// (a `/` goes in), the default port (it goes), a port with a leading 0, an upper-case
    /// host, a rest that is not simple, and every relative hit. The parse gives the general
    /// result too.
    #[test]
    fn an_input_hit_is_the_input() {
        let input_hits = [
            "http://example.com/",
            "https://example.com/a/b",
            "https://example.com/a?q=1#f",
            "http://h.example/p?q",
            "http://h.example/p#f",
            "https://h.example/?",
            "ws://h.example/chat",
            "wss://h.example/chat?room=1",
            "ftp://files.example.net/pub/a",
            "http://h.example:8080/p",
            "https://h.example:8443/a?q#f",
            "ws://h:81/x",
            "http://h.example:1/#",
        ];
        for (n, input) in input_hits.iter().enumerate() {
            let hit = simple_absolute_hit(pick(), input.as_bytes(), u32::MAX, Flow::new());
            assert!(matches!(hit, Some(Hit::Input { .. })), "input hit {n}");
            let url = hit.unwrap().into_url(input.as_bytes(), u32::MAX);
            let general = general(input.as_bytes(), None).unwrap();
            assert_eq!(general.href(), *input, "input hit {n}");
            assert_same(&url, &general);
            assert!(crate::parse(input.as_bytes(), None).unwrap() == general);
        }
        let built = [
            "http://example.com",
            "http://example.com?q#f",
            "http://h.example:80/p",
            "https://h.example:443/p",
            "http://h.example:080/p",
            "http://h.example:08080/p",
            "http://h.example:/p",
            "http://h.example:8080",
            "http://h.example:8080?q",
            "http://h.example:8080#f",
            "http://H.example/p",
            "https://www.Example.COM/a?q#f",
            "http://H.example:8080/p",
            "http://h.example/a b",
            "http://h.example/./a",
            "http://h.example/a?b c",
            "http://h.example/a#b c",
        ];
        for (n, input) in built.iter().enumerate() {
            let hit = simple_absolute_hit(pick(), input.as_bytes(), u32::MAX, Flow::new());
            assert!(matches!(hit, Some(Hit::Built(_))), "built hit {n}");
            let url = hit.unwrap().into_url(input.as_bytes(), u32::MAX);
            let general = general(input.as_bytes(), None).unwrap();
            assert_same(&url, &general);
            assert!(crate::parse(input.as_bytes(), None).unwrap() == general);
        }
        let base = general(b"https://example.com/a/b", None).unwrap();
        for (n, input) in ["c", "/c", "?q", "#f", "c/d?q#f"].iter().enumerate() {
            let entry = parser::fast_entry(
                pick(),
                input.as_bytes(),
                Some(&base),
                u32::MAX,
                &Flow::new(),
            );
            assert!(matches!(entry, Some(Hit::Built(_))), "relative hit {n}");
        }
    }

    /// Lever UP-31: the 9 URLs of ada's `benchmarks/bbc_bench.cpp` (set ds3 of urlbench) are
    /// input hits of the parse's fast entry (its gate too); of the 11 of `url_examples_default`
    /// in `benchmarks/bench.cpp` (ds4), 8 are, and the 3 others (`postgresql:`, not special;
    /// an IPv4 and an IPv6 host) go to the general parser. Each parses as the general parser
    /// does. The messages name the index, not the bytes.
    #[test]
    fn the_sets_take_the_input_hit() {
        const DS3: [&str; 9] = [
            concat!(
                "https://static.files.bbci.co.uk/orbit/737a4ee2bed596eb65afc4d2ce9af568/js/",
                "polyfills.js",
            ),
            concat!(
                "https://static.files.bbci.co.uk/orbit/737a4ee2bed596eb65afc4d2ce9af568/css/",
                "orbit-v5-ltr.min.css",
            ),
            concat!(
                "https://static.files.bbci.co.uk/orbit/737a4ee2bed596eb65afc4d2ce9af568/js/",
                "require.min.js",
            ),
            "https://static.files.bbci.co.uk/fonts/reith/2.512/BBCReithSans_W_Rg.woff2",
            "https://nav.files.bbci.co.uk/searchbox/c8bfe8595e453f2b9483fda4074e9d15/css/box.css",
            concat!(
                "https://static.files.bbci.co.uk/cookies/d3bb303e79f041fec95388e04f84e716/",
                "cookie-banner/cookie-library.bundle.js",
            ),
            "https://static.files.bbci.co.uk/account/id-cta/597/style/id-cta.css",
            concat!(
                "https://gn-web-assets.api.bbc.com/wwhp/",
                "20220908-1153-091014d07889c842a7bdc06e00fa711c9e04f049/responsive/css/",
                "old-ie.min.css",
            ),
            concat!(
                "https://gn-web-assets.api.bbc.com/wwhp/",
                "20220908-1153-091014d07889c842a7bdc06e00fa711c9e04f049/modules/vendor/bower/",
                "modernizr/modernizr.js",
            ),
        ];
        const DS4: [&str; 11] = [
            concat!(
                "https://www.google.com/webhp?hl=en&amp;ictx=2&amp;sa=X&",
                "amp;ved=0ahUKEwil_oSxzJj8AhVtEFkFHTHnCGQQPQgI",
            ),
            "https://support.google.com/websearch/?p=ws_results_help&amp;hl=en-CA&amp;fg=1",
            "https://en.wikipedia.org/wiki/Dog#Roles_with_humans",
            "https://www.tiktok.com/@aguyandagolden/video/7133277734310038830",
            concat!(
                "https://business.twitter.com/en/help/troubleshooting/how-twitter-ads-work.html?",
                "ref=web-twc-ao-gbl-adsinfo&utm_source=twc&utm_medium=web&utm_campaign=ao&",
                "utm_content=adsinfo",
            ),
            concat!(
                "https://images-na.ssl-images-amazon.com/images/I/41Gc3C8UysL.css?AUIClients/",
                "AmazonGatewayAuiAssets",
            ),
            "https://www.reddit.com/?after=t3_zvz1ze",
            "https://www.reddit.com/login/?dest=https%3A%2F%2Fwww.reddit.com%2F",
            concat!(
                "postgresql://other:9818274x1!!@localhost:5432/otherdb?connect_timeout=10&",
                "application_name=myapp",
            ),
            "http://192.168.1.1",
            "http://[2606:4700:4700::1111]",
        ];
        let kind = |s: &str| {
            let entry = parser::fast_entry(pick(), s.as_bytes(), None, u32::MAX, &Flow::new());
            match entry {
                Some(Hit::Input { .. }) => 'I',
                Some(Hit::Built(_)) => 'B',
                None => '-',
            }
        };
        let ds3: String = DS3.iter().map(|s| kind(s)).collect();
        assert_eq!(ds3, "IIIIIIIII");
        let ds4: String = DS4.iter().map(|s| kind(s)).collect();
        assert_eq!(ds4, "IIIIIIII---");
        for (set, urls) in [("ds3", &DS3[..]), ("ds4", &DS4[..])] {
            for (n, s) in urls.iter().enumerate() {
                let parse = crate::parse(s.as_bytes(), None);
                assert!(parse == general(s.as_bytes(), None), "{set} entry {n}");
            }
        }
    }

    /// Lever UP-31 at the inline edge of the href (lever UP-29: 126 bytes): `http://h.example/`
    /// and a path, the whole input 120 to 130 bytes (124 to 128 under Miri), is an input hit;
    /// the parse gives the general result, its href is the input, inline up to 126 bytes and on
    /// the heap from 127.
    #[test]
    fn input_hits_at_the_inline_edge() {
        let lens = if cfg!(miri) { 124..=128 } else { 120..=130 };
        for len in lens {
            let mut input = b"http://h.example/".to_vec();
            input.resize(len, b'a');
            let hit = simple_absolute_hit(pick(), &input, u32::MAX, Flow::new());
            assert!(matches!(hit, Some(Hit::Input { .. })), "{len}");
            let url = crate::parse(&input, None).unwrap();
            assert_same(&url, &general(&input, None).unwrap());
            assert_eq!(url.buffer.as_slice(), input.as_slice(), "{len}");
            assert_eq!(url.buffer.is_heap(), len > INLINE, "{len}");
        }
    }

    /// Lever UP-15: `hit_components` (positions in order, one check of the last) gives the
    /// components and the flow of one `offset_of` per given position, with `OMITTED` for an
    /// omitted query or fragment and the port copied; on a flow broken before the call it stays
    /// broken. Every ordered `HitAt` with `protocol_end` 0-4, `host_start = protocol_end + 2`, the
    /// host end, the path start, the query and the fragment at or after the part before (each
    /// of the last 2 given or not), against the bounds 0-24 and `MAX_OFFSET`.
    #[test]
    fn hit_components_equal_one_offset_of_each() {
        let mut cases = 0;
        for protocol_end in 0..=4usize {
            let host_start = protocol_end + 2;
            for host_end in host_start..=host_start + 4 {
                for pathname_start in host_end..=host_end + 3 {
                    for search in [None, Some(pathname_start), Some(pathname_start + 3)] {
                        let after = search.unwrap_or(pathname_start);
                        for hash in [None, Some(after), Some(after + 1), Some(after + 9)] {
                            let at = HitAt {
                                protocol_end,
                                host_start,
                                host_end,
                                port: if host_end % 2 == 0 { OMITTED } else { 8080 },
                                pathname_start,
                                search_start: search,
                                hash_start: hash,
                            };
                            for bound in (0..=24).map(Some).chain([None]) {
                                for broken in [false, true] {
                                    let flow = || match bound {
                                        Some(b) => Flow::with_max_offset(b),
                                        None => Flow::new(),
                                    };
                                    let mut got_flow = flow();
                                    got_flow.too_long = broken;
                                    let got = hit_components(&at, &mut got_flow);
                                    let mut each_flow = flow();
                                    each_flow.too_long = broken;
                                    let mut each = |p: usize| offset_of(p, &mut each_flow);
                                    let protocol = each(at.protocol_end);
                                    let host = each(at.host_start);
                                    let want = UrlComponents {
                                        protocol_end: protocol,
                                        username_end: host,
                                        host_start: host,
                                        host_end: each(at.host_end),
                                        port: at.port,
                                        pathname_start: each(at.pathname_start),
                                        search_start: at.search_start.map_or(OMITTED, &mut each),
                                        hash_start: at.hash_start.map_or(OMITTED, &mut each),
                                    };
                                    let case = format!(
                                        "{protocol_end} {host_end} {pathname_start} {search:?} \
                                         {hash:?} {bound:?} {broken}"
                                    );
                                    assert_eq!(got_flow.too_long, each_flow.too_long, "{case}");
                                    if !each_flow.too_long {
                                        assert_eq!(got, want, "{case}");
                                    }
                                    cases += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(cases, 5 * 5 * 4 * (4 + 4 + 4) * 26 * 2);
    }

    #[test]
    fn clean_http_front() {
        let f = |s: &str| try_can_parse_clean_http(s.as_bytes());
        assert_eq!(f("http://a"), Some(true));
        assert_eq!(f("https://a.b/c d"), Some(true));
        assert_eq!(f("http://abcdefgh.ijklmnop.qrst/x"), Some(true));
        assert_eq!(f("http://a-b_c~d.e/?#"), Some(true));
        assert_eq!(f("http://a?x"), Some(true));
        assert_eq!(f("http://"), Some(false));
        assert_eq!(f("https://"), Some(false));
        assert_eq!(f("http://?x"), Some(false));
        assert_eq!(f("http://#x"), Some(false));
        for none in [
            "http:/",
            "HTTP://a",
            "ftp://a",
            "http://A",
            "http://a:80",
            "http://a@b",
            "http:///a",
            "http://a.",
            "http://a.1",
            "http://1.2.3.4",
            "http://xn--a",
            "http://axn-b",
            "http://a b",
            "http://a\t",
            " http://a",
            "http://\\a",
        ] {
            assert_eq!(f(none), None, "{none:?}");
        }
        assert_eq!(f(&format!("http://{}", "a".repeat(253))), Some(true));
        assert_eq!(f(&format!("http://{}", "a".repeat(254))), None);
        // A word with a byte outside the set stops the 8-byte steps; the byte loop decides.
        assert_eq!(f("http://abcdefgA"), None);
        assert_eq!(f("http://abcdefg/"), Some(true));
    }

    #[test]
    fn eight_byte_host_test() {
        for word in [*b"abcdefgh", *b"01234567", *b"a-b.c_d~", *b"zzzzzzzz"] {
            assert!(eight_clean_http_host_bytes(&word), "{word:?}");
        }
        // ada's note: a has-zero form would pass "./" and "_^" (a borrow); this form does not.
        for word in [
            *b"abcdefgH",
            *b"abcdefg/",
            *b"./aaaaaa",
            *b"_^aaaaaa",
            *b"aaaaaaa\x80",
            *b"aaaa aaa",
            *b"{aaaaaaa",
            *b"`aaaaaaa",
            *b":aaaaaaa",
            *b"@aaaaaaa",
            *b"/aaaaaaa",
        ] {
            assert!(!eight_clean_http_host_bytes(&word), "{word:?}");
        }
        // Each byte alone, at each place: the same as the table.
        for c in 0..=255u8 {
            for place in 0..8 {
                let mut word = *b"aaaaaaaa";
                word[place] = c;
                assert_eq!(
                    eight_clean_http_host_bytes(&word),
                    tables::at(&CLEAN_HTTP_HOST_BYTE, c),
                    "{c:#x} at {place}"
                );
            }
        }
    }

    #[test]
    fn absolute_fast_front() {
        let f = |s: &str| try_can_parse_absolute_fast(s.as_bytes());
        for yes in [
            "http://a",
            "HTTP://A/b c",
            "Https://a:443",
            "  http://a  ",
            "http:///a",
            "ws://a",
            "WSS://a",
            "ftp://a:21/",
            "http://1.2.3.4",
            "http://1.2.3.4:80",
            "http://a:",
            "http://a:0000000080",
            "http://a\\b",
            "http://a/\tb",
            "http://a*b",
        ] {
            assert_eq!(f(yes), Some(true), "{yes:?}");
        }
        for no in [
            "",
            "   ",
            "/a",
            "1http://a",
            "ab!:",
            "a b:",
            "http://",
            "http://:80",
            "http://a:65536",
            "http://a:8a",
            "http://a:123456",
            "http://a:1:2",
            "http://1.2.3.4:x",
        ] {
            assert_eq!(f(no), Some(false), "{no:?}");
        }
        for none in [
            "abc",
            "abcdefgh:",
            "file://a",
            "foo://a",
            "http:a",
            "http:/a",
            "http:\\\\/a",
            "ht\ttp://a",
            "http://[::1]",
            "http://a@b",
            "http://a%41",
            "http://a\tb",
            "http://a b",
            "http://é",
            "http://a<b",
            "http://xn--a",
            "http://XN--a",
            "http://1.2.3",
            "http://a.1",
            "http://.",
            "http://a\x7f",
        ] {
            assert_eq!(f(none), None, "{none:?}");
        }
    }

    #[test]
    fn fronts_equal_the_general_can_parse() {
        // Each Some of a front is the validation-only parse and the full parse.
        let inputs = [
            "http://a",
            "https://a.b/c d",
            "http://",
            "http://?x",
            "http://a:65536",
            "http://a:8a",
            "ws://a",
            "HTTP://A",
            "  http://a  ",
            "http:///a",
            "http://1.2.3.4",
            "/a",
            "ab!:",
            "http://a:",
            "http://:80",
            "ftp://a:21",
            "http://a\\b",
        ];
        for input in inputs {
            let general_ok = parser::parse_url_body::<false, false>(
                input.as_bytes(),
                None,
                u32::MAX,
                Flow::new(),
            )
            .is_ok();
            assert_eq!(
                general_ok,
                general(input.as_bytes(), None).is_ok(),
                "{input:?}"
            );
            for front in [
                try_can_parse_clean_http(input.as_bytes()),
                try_can_parse_absolute_fast(input.as_bytes()),
            ]
            .into_iter()
            .flatten()
            {
                assert_eq!(front, general_ok, "{input:?}");
            }
        }
    }
}
