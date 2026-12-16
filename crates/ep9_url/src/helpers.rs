// Ported for ep9 from ada-url include/ada/helpers.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/helpers.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! Helpers of the parser and the URL type (`helpers.h`, `helpers.cpp`).
//!
//! ```text
//!  views     prune_hash, substring, substring_from, resize, trim_c0_whitespace
//!  path      parse_prepared_path (trivial -> fast -> general), shorten_path (2 forms)
//!  host      get_host_delimiter_location -> find_next_host_delimiter(_special)
//!  authority find_authority_delimiter(_special)
//!  input     remove_ascii_tab_or_newline
//!  numbers   leading_zeroes, fast_digit_count
//!  debug     encode_json
//! ```
//!
//! ada's `std::string_view& input` arguments (a view the function shortens) are `&mut &[u8]`
//! here, and its `std::string&` buffers are `&mut Vec<u8>`.
//!
//! Phases (R38 section 3, `PORT.md`):
//!
//! - U1a (here): the functions above, with the table body of the 2 host-delimiter scans (ada's
//!   body for a target with no SIMD, `helpers.cpp:498-519, 747-767`).
//! - U1b, in `state.rs` and `url.rs`: `get_state` and `to_string(ada::state)`
//!   (`helpers.cpp:48-93, 1088-1091`); `strip_trailing_spaces_from_opaque_path`
//!   (`helpers.cpp:1029-1041`), a method of `Url` (both need a type of U1b).
//! - U5b: the SIMD bodies of the 2 host-delimiter scans (`helpers.cpp:241-497, 520-746`,
//!   `simd/delim.rs`, table url-delim), with `trailing_zeroes` and the NEON mask helpers
//!   (`helpers.cpp:180-236`). The 2 finders here call the body of the table; the table loops
//!   are their scalar twins (`*_scalar`).
//!
//! Not ported: `overlaps` (`helpers.cpp:1021-1027`): an input cannot alias the buffer it
//! changes under Rust borrows (R38 section 4.3); `concat` and `inner_concat`
//! (`helpers.h:171-195`): Rust joins byte slices with `concat` and `extend_from_slice`.

use crate::character_sets;
use crate::checkers;
use crate::scheme::SchemeType;
use crate::simd;
use crate::tables;
use crate::unicode;

/// Appends `view` to `out` as the body of a JSON string: `\` and `"` get a `\`, a byte up to
/// 0x1F becomes `\u00XX` (lower-case hex), every other byte is copied. ada `encode_json`
/// (`helpers.cpp:23-46`, declared at `helpers.h:36-37`).
pub(crate) fn encode_json(view: &[u8], out: &mut Vec<u8>) {
    const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";
    for &c in view {
        match c {
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'"' => out.extend_from_slice(b"\\\""),
            0..=0x1f => {
                out.extend_from_slice(b"\\u00");
                out.push(HEX_LOWER.get(usize::from(c >> 4)).copied().unwrap_or(b'0'));
                out.push(HEX_LOWER.get(usize::from(c & 0xf)).copied().unwrap_or(b'0'));
            }
            _ => out.push(c),
        }
    }
}

/// Cuts the fragment off `input`: returns what follows the first `#` (maybe empty) and leaves
/// what precedes it in `input`; `None` and no change when there is no `#`. ada `prune_hash`
/// (`helpers.cpp:95-107`, declared at `helpers.h:52-53`).
pub(crate) fn prune_hash<'a>(input: &mut &'a [u8]) -> Option<&'a [u8]> {
    let view: &'a [u8] = input;
    let location_of_first = find_byte(view, b'#')?;
    let hash = view.get(location_of_first + 1..).unwrap_or_default();
    *input = view.get(..location_of_first).unwrap_or(view);
    Some(hash)
}

/// 0x01 in each byte of a word.
const LO: u64 = 0x0101_0101_0101_0101;
/// 0x80 in each byte of a word.
const HI: u64 = 0x8080_8080_8080_8080;

/// The high bit of each zero byte of `x`. The lowest set bit marks the first zero byte
/// exactly: a borrow only moves up, so a wrong bit sits above a true zero byte.
#[inline(always)]
const fn zero_bytes(x: u64) -> u64 {
    x.wrapping_sub(LO) & !x & HI
}

/// The first index of `byte` in `view`: ada's `std::string_view::find(char)` (a memchr call),
/// 8 bytes a step (the zero-byte test of [`unicode::has_tabs_or_newline_swar`], with the index
/// of the first match). A view under 8 bytes takes the byte loop. The last step reads the last
/// 8 bytes, which overlap the word before: those bytes hold no `byte`, so the first set bit is
/// still the first match. Equal to `view.iter().position(|&c| c == byte)` for every input (the
/// test `find_byte_equals_the_byte_loop`).
#[inline]
pub(crate) fn find_byte(view: &[u8], byte: u8) -> Option<usize> {
    let pattern = LO * u64::from(byte);
    let (words, tail) = view.as_chunks::<8>();
    if words.is_empty() {
        return view.iter().position(|&c| c == byte);
    }
    for (n, w) in words.iter().enumerate() {
        let z = zero_bytes(u64::from_le_bytes(*w) ^ pattern);
        if z != 0 {
            return Some(n * 8 + (z.trailing_zeros() / 8) as usize);
        }
    }
    if tail.is_empty() {
        return None;
    }
    // The last 8 bytes. Those before the tail were read above and hold no `byte`.
    let z = view
        .last_chunk::<8>()
        .map_or(0, |w| zero_bytes(u64::from_le_bytes(*w) ^ pattern));
    (z != 0).then(|| view.len() - 8 + (z.trailing_zeros() / 8) as usize)
}

/// The first index at or after `from` of `byte` in `view` (ada `find(byte, from)`), by
/// [`find_byte`].
pub(crate) fn find_byte_from(view: &[u8], byte: u8, from: usize) -> Option<usize> {
    let rest = view.get(from..)?;
    let found = find_byte(rest, byte);
    #[cfg(test)]
    scan_count::add(found.map_or(rest.len(), |i| i + 1));
    found.map(|i| i + from)
}

/// The bytes that [`find_byte_from`] read on this test thread (test builds only), counted as a
/// byte loop reads them (up to the match, or all): the cost test of the path shortening reads
/// it, so the count does not depend on the step of [`find_byte`].
#[cfg(test)]
pub(crate) mod scan_count {
    use std::cell::Cell;

    thread_local! {
        static BYTES: Cell<usize> = const { Cell::new(0) };
    }

    /// `n` more bytes read.
    pub(crate) fn add(n: usize) {
        BYTES.with(|b| b.set(b.get() + n));
    }

    /// The count since the last call, and a new start.
    pub(crate) fn take() -> usize {
        BYTES.with(|b| b.replace(0))
    }
}

/// Whether ada's "path's size is 1 and `path[0]` is a normalized Windows drive letter" holds for
/// a `file` path in its `/seg/seg` form (`helpers.cpp:113-119, 135-141`).
///
/// ada first looks for a second `/` (`path.find('/', 1)`), then tests the 2 bytes after the
/// first: a letter and `:`. Both hold exactly when the path has 3 bytes and those 2 are a letter
/// and `:` (neither is a `/`), so the port tests the length, with the same result for every
/// path. ada's scan reads the whole first segment on each call, and a `..` segment calls this
/// once: a long first segment under many `..` segments costs the length times the count.
fn is_single_drive_letter(path: &[u8], t: SchemeType) -> bool {
    t == SchemeType::File
        && path.len() == 3
        && checkers::is_normalized_windows_drive_letter(substring_from(path, 1))
}

/// Shortens a path (the URL Standard "shorten a URL's path"): removes its last segment, unless
/// it is a `file` path of one normalized Windows drive letter. Returns whether a segment was
/// removed. ada `shorten_path(std::string&, ada::scheme::type)` (`helpers.cpp:109-129`, declared
/// at `helpers.h:61`).
pub(crate) fn shorten_path(path: &mut Vec<u8>, t: SchemeType) -> bool {
    if is_single_drive_letter(path, t) {
        return false;
    }
    // Remove the last segment, if any.
    match path.iter().rposition(|&c| c == b'/') {
        Some(last_delimiter) => {
            path.truncate(last_delimiter);
            true
        }
        None => false,
    }
}

/// [`shorten_path`] on a view: ada `shorten_path(std::string_view&, ada::scheme::type)`
/// (`helpers.cpp:131-154`, declared at `helpers.h:69-70`).
pub(crate) fn shorten_path_view(path: &mut &[u8], t: SchemeType) -> bool {
    if is_single_drive_letter(path, t) {
        return false;
    }
    let view: &[u8] = path;
    match view.iter().rposition(|&c| c == b'/') {
        Some(slash_loc) => {
            *path = view.get(..slash_loc).unwrap_or(view);
            true
        }
        None => false,
    }
}

/// Removes every tab, LF and CR from `input`: ada `remove_ascii_tab_or_newline`
/// (`helpers.cpp:156-165`, declared at `helpers.h:91`). The scan first skips the common case
/// of none.
pub(crate) fn remove_ascii_tab_or_newline(input: &mut Vec<u8>) {
    if !unicode::has_tabs_or_newline(input) {
        return;
    }
    input.retain(|&c| !unicode::is_ascii_tab_or_newline(c));
}

/// `input` from `pos` to the end: ada `substring(std::string_view, size_t)`
/// (`helpers.cpp:167-173`, declared at `helpers.h:97-98`). ada asserts `pos <= input.size()`;
/// past the end this gives an empty slice.
pub(crate) fn substring_from(input: &[u8], pos: usize) -> &[u8] {
    debug_assert!(
        pos <= input.len(),
        "substring_from: {pos} > {}",
        input.len()
    );
    input.get(pos..).unwrap_or_default()
}

/// `input` from `pos1` to `pos2` (not included): ada `substring(std::string_view, size_t,
/// size_t)` = `input.substr(pos1, pos2 - pos1)` (`helpers.h:111-123`). As `substr`, the length
/// is cut at the end of `input`, and `pos2 < pos1` (an assert in ada's development builds)
/// gives the rest of `input` from `pos1`; `pos1` past the end gives an empty slice.
pub(crate) fn substring(input: &[u8], pos1: usize, pos2: usize) -> &[u8] {
    debug_assert!(
        pos1 <= pos2,
        "negative-length substring: [{pos1} to {pos2})"
    );
    let Some(rest) = input.get(pos1..) else {
        return &[];
    };
    let count = pos2.wrapping_sub(pos1).min(rest.len());
    rest.get(..count).unwrap_or(rest)
}

/// Cuts the view `input` to its first `pos` bytes: ada `resize` (`helpers.cpp:175-178`,
/// declared at `helpers.h:129`). ada asserts `pos <= input.size()`; past the end the view stays.
pub(crate) fn resize(input: &mut &[u8], pos: usize) {
    debug_assert!(pos <= input.len(), "resize: {pos} > {}", input.len());
    let view: &[u8] = input;
    *input = view.get(..pos).unwrap_or(view);
}

/// 1 for `: / [ \ ?`: ada `special_host_delimiters` (`helpers.cpp:500-507`).
const SPECIAL_HOST_DELIMITERS: [u8; 256] = byte_set(b":/[\\?");

/// 1 for `: / ? [`: ada `host_delimiters` (`helpers.cpp:749-755`).
const HOST_DELIMITERS: [u8; 256] = byte_set(b":/?[");

/// 1 for `@ / \ ?`: ada `authority_delimiter_special` (`helpers.cpp:1044-1051`).
const AUTHORITY_DELIMITER_SPECIAL: [u8; 256] = byte_set(b"@/\\?");

/// 1 for `@ / ?`: ada `authority_delimiter` (`helpers.cpp:1066-1072`).
const AUTHORITY_DELIMITER: [u8; 256] = byte_set(b"@/?");

/// A 256-entry table with 1 at each byte of `list` (ada's consteval lambdas).
const fn byte_set(list: &[u8]) -> [u8; 256] {
    tables::build!(u8, 0, |c| tables::has(list, c) as u8)
}

/// The index of the first byte of `table` in `view` at or after `location`, or `view.len()`.
fn find_in_table(view: &[u8], location: usize, table: &[u8; 256]) -> usize {
    view.get(location..)
        .and_then(|rest| rest.iter().position(|&c| tables::at(table, c) != 0))
        .map_or(view.len(), |i| i + location)
}

/// The next `: / \ ? [` at or after `location`, or `view.len()`: ada
/// `find_next_host_delimiter_special` (`helpers.cpp:238-519`), with the body of table
/// url-delim (`simd::delim`).
pub(crate) fn find_next_host_delimiter_special(view: &[u8], location: usize) -> usize {
    simd::delim::find_next_host_delimiter_special(view, location)
}

/// The scalar twin of [`find_next_host_delimiter_special`]: ada's table body
/// (`helpers.cpp:509-518`).
pub(crate) fn find_next_host_delimiter_special_scalar(view: &[u8], location: usize) -> usize {
    find_in_table(view, location, &SPECIAL_HOST_DELIMITERS)
}

/// The next `: / ? [` at or after `location`, or `view.len()`: ada `find_next_host_delimiter`
/// (`helpers.cpp:520-767`), with the body of table url-delim (`simd::delim`).
pub(crate) fn find_next_host_delimiter(view: &[u8], location: usize) -> usize {
    simd::delim::find_next_host_delimiter(view, location)
}

/// The scalar twin of [`find_next_host_delimiter`]: ada's table body (`helpers.cpp:757-766`).
pub(crate) fn find_next_host_delimiter_scalar(view: &[u8], location: usize) -> usize {
    find_in_table(view, location, &HOST_DELIMITERS)
}

/// Finds the end of the host in `view` and cuts `view` there: the first `:`, `/`, `?` (and `\`
/// when `is_special`) outside a `[...]` range, or the end. Returns the location and whether a
/// `:` was found there (the URL Standard's insideBrackets test). A `[` with no `]` after it runs
/// to the end. ada `get_host_delimiter_location` (`helpers.cpp:769-847`, declared at
/// `helpers.h:136-137`).
pub(crate) fn get_host_delimiter_location(is_special: bool, view: &mut &[u8]) -> (usize, bool) {
    let v: &[u8] = view;
    let view_size = v.len();
    let mut found_colon = false;
    // ada has 2 copies of the loop, one per finder; they differ only in the finder.
    let find_next: fn(&[u8], usize) -> usize = if is_special {
        find_next_host_delimiter_special
    } else {
        find_next_host_delimiter
    };
    let mut location = find_next(v, 0);
    while location < view_size {
        if v.get(location) == Some(&b'[') {
            match find_byte_from(v, b']', location) {
                Some(close) => location = close,
                None => {
                    location = view_size;
                    break;
                }
            }
        } else {
            found_colon = v.get(location) == Some(&b':');
            break;
        }
        location = find_next(v, location);
    }
    *view = v.get(..location).unwrap_or(v);
    (location, found_colon)
}

/// Removes the leading and trailing C0 controls and spaces of `input`: ada
/// `trim_c0_whitespace` (`helpers.cpp:849-857`, declared at `helpers.h:144`).
pub(crate) fn trim_c0_whitespace(input: &mut &[u8]) {
    let view: &[u8] = input;
    let start = view
        .iter()
        .position(|&c| !unicode::is_c0_control_or_space(c))
        .unwrap_or(view.len());
    let rest = view.get(start..).unwrap_or_default();
    let end = rest
        .iter()
        .rposition(|&c| !unicode::is_c0_control_or_space(c))
        .map_or(0, |i| i + 1);
    *input = rest.get(..end).unwrap_or_default();
}

/// Parses a path that has no tab or newline and appends it to `path` (the URL Standard path
/// state, in ada's `/seg/seg` form): ada `parse_prepared_path` (`helpers.cpp:859-1019`, declared
/// at `helpers.h:83-85`).
///
/// ```text
///  path_signature(input) -> trivial (nothing to change)  : path += "/" + input
///                        -> fast (special, not file; no encode, '\' or '%'; dots only)
///                        -> general: segment by segment, dot segments, drive letters, encode
/// ```
pub(crate) fn parse_prepared_path(input: &[u8], t: SchemeType, path: &mut Vec<u8>) {
    const NEED_ENCODING: u8 = 1;
    const BACKSLASH_CHAR: u8 = 2;
    const DOT_CHAR: u8 = 4;
    const PERCENT_CHAR: u8 = 8;
    let accumulator = checkers::path_signature(input);
    let special = t != SchemeType::NotSpecial;
    let may_need_slow_file_handling =
        t == SchemeType::File && checkers::is_windows_drive_letter(input);
    let mut trivial_path = (if special {
        accumulator == 0
    } else {
        accumulator & (NEED_ENCODING | DOT_CHAR | PERCENT_CHAR) == 0
    }) && !may_need_slow_file_handling;
    if accumulator == DOT_CHAR && !may_need_slow_file_handling {
        // At least one dot and nothing to encode or decode: only "./", "/./", "/.." and a
        // final "/." can matter. The input is not empty (it holds a '.'), and has no '\'.
        if input.first() != Some(&b'.') {
            let mut slashdot = 0usize;
            let mut dot_is_file = true;
            while let Some(found) = input
                .get(slashdot..)
                .and_then(|rest| rest.windows(2).position(|w| w == b"/."))
            {
                // Only 3 cases matter: "/./", "/.." or a final "/.".
                slashdot += found + 2;
                let next = input.get(slashdot);
                dot_is_file &= !(next.is_none() || next == Some(&b'.') || next == Some(&b'/'));
            }
            trivial_path = dot_is_file;
        }
    }
    if trivial_path {
        path.push(b'/');
        path.extend_from_slice(input);
        return;
    }
    // No percent-encoding, no '\', no '%' and not file: only plain '.' segments to handle.
    let fast_path = (special && accumulator & (NEED_ENCODING | BACKSLASH_CHAR | PERCENT_CHAR) == 0)
        && t != SchemeType::File;
    if fast_path {
        let mut previous_location = 0usize;
        loop {
            match find_byte_from(input, b'/', previous_location) {
                None => {
                    // The last segment.
                    let path_view = substring_from(input, previous_location);
                    if path_view == b".." {
                        // ".." on an empty path gives "/".
                        if path.is_empty() {
                            path.clear();
                            path.push(b'/');
                            return;
                        }
                        // Nothing to do when the path already ends with '/'.
                        if path.last() == Some(&b'/') {
                            return;
                        }
                        // "/joe/myfriend" -> "/joe/". ada: path.resize(path.rfind('/') + 1),
                        // where npos + 1 is 0.
                        let keep = path.iter().rposition(|&c| c == b'/').map_or(0, |i| i + 1);
                        path.truncate(keep);
                        return;
                    }
                    path.push(b'/');
                    if path_view != b"." {
                        path.extend_from_slice(path_view);
                    }
                    return;
                }
                Some(new_location) => {
                    // A segment that is not the last.
                    let path_view = substring(input, previous_location, new_location);
                    previous_location = new_location + 1;
                    if path_view == b".." {
                        if let Some(last_delimiter) = path.iter().rposition(|&c| c == b'/') {
                            path.truncate(last_delimiter);
                        }
                    } else if path_view != b"." {
                        path.push(b'/');
                        path.extend_from_slice(path_view);
                    }
                }
            }
        }
    }
    // The general case.
    let needs_percent_encoding = accumulator & NEED_ENCODING != 0;
    let mut input = input;
    loop {
        let location = if special && accumulator & BACKSLASH_CHAR != 0 {
            input.iter().position(|&c| c == b'/' || c == b'\\')
        } else {
            input.iter().position(|&c| c == b'/')
        };
        let mut path_view = input;
        if let Some(loc) = location {
            path_view = input.get(..loc).unwrap_or(input);
            input = input.get(loc + 1..).unwrap_or_default();
        }
        // Path encoding keeps dots and percent signs, so the dot test comes first.
        if unicode::is_double_dot_path_segment(path_view) {
            shorten_path(path, t);
            if location.is_none() {
                path.push(b'/');
            }
        } else if unicode::is_single_dot_path_segment(path_view) && location.is_none() {
            path.push(b'/');
        } else if !unicode::is_single_dot_path_segment(path_view) {
            // A file URL with an empty path and a drive letter: the second byte becomes ':'.
            if t == SchemeType::File
                && path.is_empty()
                && path_view.len() == 2
                && checkers::is_windows_drive_letter(path_view)
            {
                path.push(b'/');
                path.extend_from_slice(path_view.get(..1).unwrap_or_default());
                path.push(b':');
                path.extend_from_slice(path_view.get(2..).unwrap_or_default());
            } else {
                // Append the encoded bytes to the path.
                path.push(b'/');
                if needs_percent_encoding {
                    unicode::percent_encode_append(
                        path_view,
                        &character_sets::PATH_PERCENT_ENCODE,
                        path,
                    );
                } else {
                    path.extend_from_slice(path_view);
                }
            }
        }
        if location.is_none() {
            return;
        }
    }
}

/// The index of the first `@ / \ ?` in `view`, or `view.len()`: ada
/// `find_authority_delimiter_special` (`helpers.cpp:1053-1063`, declared at `helpers.h:158-159`),
/// with the body of table url-delim (`simd::delim`, lever UP-25; ada: the table loop).
pub(crate) fn find_authority_delimiter_special(view: &[u8]) -> usize {
    simd::delim::find_authority_delimiter_special(view)
}

/// The scalar twin of [`find_authority_delimiter_special`] from `location`: ada's table loop
/// (`helpers.cpp:1053-1063`).
pub(crate) fn find_authority_delimiter_special_scalar(view: &[u8], location: usize) -> usize {
    find_in_table(view, location, &AUTHORITY_DELIMITER_SPECIAL)
}

/// The index of the first `@ / ?` in `view`, or `view.len()`: ada `find_authority_delimiter`
/// (`helpers.cpp:1074-1084`, declared at `helpers.h:165-166`), with the body of table
/// url-delim (`simd::delim`, lever UP-25; ada: the table loop).
pub(crate) fn find_authority_delimiter(view: &[u8]) -> usize {
    simd::delim::find_authority_delimiter(view)
}

/// The scalar twin of [`find_authority_delimiter`] from `location`: ada's table loop
/// (`helpers.cpp:1074-1084`).
pub(crate) fn find_authority_delimiter_scalar(view: &[u8], location: usize) -> usize {
    find_in_table(view, location, &AUTHORITY_DELIMITER)
}

/// The number of leading zero bits of `input_num` (32 for 0): ada `leading_zeroes`
/// (`helpers.h:201-209`; `__builtin_clz(0)` is undefined in ada, its MSVC body gives 32).
#[inline]
pub(crate) const fn leading_zeroes(input_num: u32) -> u32 {
    input_num.leading_zeros()
}

/// The table of [`fast_digit_count`] (`helpers.h:225-231`).
const DIGIT_COUNT_TABLE: [u64; 32] = [
    4294967296,
    8589934582,
    8589934582,
    8589934582,
    12884901788,
    12884901788,
    12884901788,
    17179868184,
    17179868184,
    17179868184,
    21474826480,
    21474826480,
    21474826480,
    21474826480,
    25769703776,
    25769703776,
    25769703776,
    30063771072,
    30063771072,
    30063771072,
    34349738368,
    34349738368,
    34349738368,
    34349738368,
    38554705664,
    38554705664,
    38554705664,
    41949672960,
    41949672960,
    41949672960,
    42949672960,
    42949672960,
];

/// The number of decimal digits of `x`: ada `fast_digit_count` (`helpers.h:217-234`).
#[inline]
pub(crate) fn fast_digit_count(x: u32) -> u32 {
    let int_log2 = 31 - leading_zeroes(x | 1);
    let entry = DIGIT_COUNT_TABLE
        .get(int_log2 as usize)
        .copied()
        .unwrap_or_default();
    // At most 10: the shift leaves a value below 2^32.
    ((u64::from(x) + entry) >> 32) as u32
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A deterministic generator (xorshift64*), so every run tests the same inputs.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
        fn bytes(&mut self, alphabet: &[u8], max_len: usize) -> Vec<u8> {
            let len = self.below(max_len + 1);
            (0..len)
                .map(|_| alphabet[self.below(alphabet.len())])
                .collect()
        }
    }

    #[test]
    fn encode_json_every_byte() {
        for c in 0..=255u8 {
            let mut out = Vec::new();
            encode_json(&[c], &mut out);
            let want = match c {
                b'\\' => b"\\\\".to_vec(),
                b'"' => b"\\\"".to_vec(),
                0..=0x1f => format!("\\u{:04x}", c).into_bytes(),
                _ => vec![c],
            };
            assert_eq!(out, want, "{c:#04x}");
        }
        let mut out = b"pre".to_vec();
        encode_json(b"a\"b\\c\n", &mut out);
        assert_eq!(out, b"prea\\\"b\\\\c\\u000a");
    }

    #[test]
    fn prune_hash_cases() {
        let mut v: &[u8] = b"http://a/b#frag#x";
        assert_eq!(prune_hash(&mut v), Some(&b"frag#x"[..]));
        assert_eq!(v, b"http://a/b");
        let mut v: &[u8] = b"a#";
        assert_eq!(prune_hash(&mut v), Some(&b""[..]));
        assert_eq!(v, b"a");
        let mut v: &[u8] = b"#";
        assert_eq!(prune_hash(&mut v), Some(&b""[..]));
        assert_eq!(v, b"");
        let mut v: &[u8] = b"no hash";
        assert_eq!(prune_hash(&mut v), None);
        assert_eq!(v, b"no hash");
    }

    /// The byte loop that [`find_byte`] replaces (its scalar twin).
    fn position_of(view: &[u8], byte: u8) -> Option<usize> {
        view.iter().position(|&c| c == byte)
    }

    /// The old form of [`find_byte_from`].
    fn find_byte_from_loop(view: &[u8], byte: u8, from: usize) -> Option<usize> {
        let rest = view.get(from..)?;
        rest.iter().position(|&c| c == byte).map(|i| i + from)
    }

    /// `find_byte` equals the byte loop, and `find_byte_from` its old form at every `from`:
    /// lengths 0..=40 with no match, one match at each position and two at each pair; fillers
    /// next to the target (they make the wrong bits above a match); every byte value at each
    /// position of a 17-byte buffer; then seeded buffers of 0..=300 bytes.
    #[test]
    fn find_byte_equals_the_byte_loop() {
        const TARGETS: [u8; 12] = [
            b'#', b'@', b'/', b'?', b':', b']', b'%', 0x00, 0x01, 0x7F, 0x80, 0xFF,
        ];
        let max_len = if cfg!(miri) { 17 } else { 40 };
        let check = |v: &[u8], t: u8| {
            assert_eq!(find_byte(v, t), position_of(v, t), "{v:?} {t:#04x}");
        };
        let check_from = |v: &[u8], t: u8| {
            for from in 0..=v.len() + 1 {
                assert_eq!(
                    find_byte_from(v, t, from),
                    find_byte_from_loop(v, t, from),
                    "{v:?} {t:#04x} from {from}"
                );
            }
        };
        let mut v = Vec::new();
        for t in TARGETS {
            for filler in [b'a', t.wrapping_add(1), t.wrapping_sub(1)] {
                if filler == t {
                    continue;
                }
                for len in 0..=max_len {
                    v.clear();
                    v.resize(len, filler);
                    check(&v, t);
                    check_from(&v, t);
                    for p in 0..len {
                        v[p] = t;
                        check(&v, t);
                        check_from(&v, t);
                        for q in p + 1..len {
                            v[q] = t;
                            check(&v, t);
                            v[q] = filler;
                        }
                        v[p] = filler;
                    }
                }
                v.clear();
                v.resize(17, filler);
                for p in 0..17 {
                    for c in 0..=255u8 {
                        v[p] = c;
                        check(&v, t);
                    }
                    v[p] = filler;
                }
            }
        }
        let mut rng = Rng(0x5eed_f1d0_b7e5_0018);
        let count = if cfg!(miri) { 200 } else { 20_000 };
        for k in 0..count {
            let t = TARGETS[k % TARGETS.len()];
            // Odd k: no `t` in the alphabet, so the scan runs long; then one `t` at a seeded
            // place (or none).
            let alphabet = if k % 2 == 0 {
                [b'a', b'.', t, t.wrapping_add(1), t.wrapping_sub(1), 0x80]
            } else {
                [b'a', b'.', b'/', t.wrapping_add(1), t.wrapping_sub(1), 0x80]
                    .map(|c| if c == t { t.wrapping_add(2) } else { c })
            };
            let mut v = rng.bytes(&alphabet, 300);
            if k % 2 == 1 && !v.is_empty() && k % 4 == 1 {
                let at = rng.below(v.len());
                v[at] = t;
            }
            check(&v, t);
            check(&v, b'#');
            if k % 50 == 0 {
                check_from(&v, t);
            }
        }
    }

    #[test]
    fn shorten_path_cases() {
        for (path, t, after, removed) in [
            ("/a/b", SchemeType::Http, "/a", true),
            ("/a/", SchemeType::Http, "/a", true),
            ("/a", SchemeType::Http, "", true),
            ("/", SchemeType::Http, "", true),
            ("", SchemeType::Http, "", false),
            ("abc", SchemeType::NotSpecial, "abc", false),
            ("/C:", SchemeType::File, "/C:", false),
            ("/C:", SchemeType::Http, "", true),
            ("/C|", SchemeType::File, "", true),
            ("/C:/", SchemeType::File, "/C:", true),
            ("/C:/x", SchemeType::File, "/C:", true),
            ("/x", SchemeType::File, "", true),
        ] {
            let mut owned = path.as_bytes().to_vec();
            assert_eq!(shorten_path(&mut owned, t), removed, "{path:?} {t:?}");
            assert_eq!(owned, after.as_bytes(), "{path:?} {t:?}");
            let mut view = path.as_bytes();
            assert_eq!(shorten_path_view(&mut view, t), removed, "{path:?} {t:?}");
            assert_eq!(view, after.as_bytes(), "{path:?} {t:?}");
        }
    }

    /// ada's form of the drive-letter test (`helpers.cpp:113-119`: `path.find('/', 1)`, then
    /// the 2 bytes after the first), the reference of `is_single_drive_letter`.
    fn is_single_drive_letter_ada(path: &[u8], t: SchemeType) -> bool {
        t == SchemeType::File
            && !path.is_empty()
            && find_byte_from(path, b'/', 1).is_none()
            && checkers::is_normalized_windows_drive_letter(substring_from(path, 1))
    }

    /// The length test gives ada's result for every path of 0 to 6 bytes over the bytes that
    /// matter (`/`, letters, `:`, `|`, a digit, a byte at or above 0x80), and every scheme type.
    #[test]
    fn single_drive_letter_equals_ada_form() {
        const BYTES: [u8; 7] = [b'/', b'a', b'Z', b':', b'|', b'1', 0xC3];
        const TYPES: [SchemeType; 7] = [
            SchemeType::Http,
            SchemeType::NotSpecial,
            SchemeType::Https,
            SchemeType::Ws,
            SchemeType::Ftp,
            SchemeType::Wss,
            SchemeType::File,
        ];
        let (mut paths, mut held) = (0usize, 0usize);
        let mut path = Vec::new();
        for len in 0..=6u32 {
            for n in 0..BYTES.len().pow(len) {
                path.clear();
                let mut k = n;
                for _ in 0..len {
                    path.push(BYTES[k % BYTES.len()]);
                    k /= BYTES.len();
                }
                for t in TYPES {
                    let want = is_single_drive_letter_ada(&path, t);
                    assert_eq!(is_single_drive_letter(&path, t), want, "{path:?} {t:?}");
                    held += usize::from(want);
                }
                paths += 1;
            }
        }
        // 7^0 + 7^1 + ... + 7^6 paths; "?a:" and "?Z:" for each of the 7 first bytes hold.
        assert_eq!((paths, held), (137_257, 14));
    }

    /// A `file` path with a long first segment and many `..` segments, each under a short
    /// segment, scans each byte a bounded number of times: the drive-letter test of each `..`
    /// no longer scans the first segment (ada's `path.find('/', 1)`). The count is of the
    /// bytes that `find_byte_from` reads, so it does not depend on the machine.
    #[test]
    fn file_dot_dot_segments_scan_once() {
        const FIRST: usize = 4096;
        const DOT_DOTS: usize = 2048;
        let mut input = b"file:///".to_vec();
        input.extend(std::iter::repeat_n(b'a', FIRST));
        for _ in 0..DOT_DOTS {
            input.extend_from_slice(b"/x/..");
        }
        scan_count::take();
        let url = crate::parse(&input, None).unwrap();
        let scanned = scan_count::take();
        assert_eq!(url.pathname().len(), FIRST + 2);
        assert!(url.pathname().ends_with("a/"));
        // ada's form reads the first segment once per `..`: about FIRST * DOT_DOTS bytes.
        assert!(
            scanned <= input.len(),
            "{scanned} bytes read for an input of {}",
            input.len()
        );
    }

    #[test]
    fn remove_ascii_tab_or_newline_cases() {
        let mut v = b"a\tb\nc\rd".to_vec();
        remove_ascii_tab_or_newline(&mut v);
        assert_eq!(v, b"abcd");
        let mut v = b"\t\n\r".to_vec();
        remove_ascii_tab_or_newline(&mut v);
        assert!(v.is_empty());
        let mut v = b"no change \x0b\x0c".to_vec();
        remove_ascii_tab_or_newline(&mut v);
        assert_eq!(v, b"no change \x0b\x0c");
    }

    #[test]
    fn substring_and_resize() {
        let s = b"abcdef";
        assert_eq!(substring(s, 1, 3), b"bc");
        assert_eq!(substring(s, 0, 6), s);
        assert_eq!(substring(s, 6, 6), b"");
        assert_eq!(substring(s, 2, 99), b"cdef"); // substr cuts the length at the end
        assert_eq!(substring(s, 7, 9), b""); // ada: substr throws; here empty
        assert_eq!(substring_from(s, 0), s);
        assert_eq!(substring_from(s, 4), b"ef");
        assert_eq!(substring_from(s, 6), b"");
        let mut v: &[u8] = s;
        resize(&mut v, 4);
        assert_eq!(v, b"abcd");
        resize(&mut v, 0);
        assert_eq!(v, b"");
    }

    #[test]
    #[cfg(not(debug_assertions))]
    fn substring_past_its_contract_as_ada_release() {
        // ada's release build: substr(pos1, pos2 - pos1) with a wrapped length gives the rest.
        assert_eq!(substring(b"abcdef", 4, 2), b"ef");
        assert_eq!(substring_from(b"abc", 9), b"");
        let mut v: &[u8] = b"abc";
        resize(&mut v, 9);
        assert_eq!(v, b"abc");
    }

    /// The host end by one pass: skip `[...]` ranges (a `[` with no `]` runs to the end); stop
    /// at `: / ?` and, when special, `\`.
    fn host_end_reference(is_special: bool, view: &[u8]) -> (usize, bool) {
        let mut i = 0;
        while i < view.len() {
            let c = view[i];
            if c == b'[' {
                match view[i..].iter().position(|&x| x == b']') {
                    Some(j) => i += j,
                    None => return (view.len(), false),
                }
            } else if c == b':' || c == b'/' || c == b'?' || (is_special && c == b'\\') {
                return (i, c == b':');
            }
            i += 1;
        }
        (view.len(), false)
    }

    #[test]
    fn host_delimiter_location_equals_one_pass() {
        let cases: [(&str, bool, usize, bool); 9] = [
            ("example.com", true, 11, false),
            ("example.com:8080/x", true, 11, true),
            ("example.com/x", true, 11, false),
            ("ex\\ample", true, 2, false),
            ("ex\\ample", false, 8, false),
            ("[::1]:80", true, 5, true),
            ("[::1/x]?q", true, 7, false),
            ("[::1", true, 4, false),
            ("a[b]c[d:e]f:g", false, 11, true),
        ];
        for (input, special, end, colon) in cases {
            let mut view = input.as_bytes();
            assert_eq!(
                get_host_delimiter_location(special, &mut view),
                (end, colon),
                "{input:?}"
            );
            assert_eq!(view, &input.as_bytes()[..end], "{input:?}");
        }
        let mut rng = Rng(0x40_57D3_11AA_0000);
        let alphabet = b"ab:/?\\[]#.";
        for _ in 0..100_000 {
            let s = rng.bytes(alphabet, 24);
            for special in [false, true] {
                let mut view = &s[..];
                let got = get_host_delimiter_location(special, &mut view);
                assert_eq!(
                    got,
                    host_end_reference(special, &s),
                    "{:?} {special}",
                    String::from_utf8_lossy(&s)
                );
                assert_eq!(view, &s[..got.0]);
            }
        }
    }

    #[test]
    fn delimiter_scans_equal_a_byte_loop() {
        let mut rng = Rng(0x0DE1_1111_2222_3333);
        let alphabet = b"ab@:/?\\[]#";
        for _ in 0..50_000 {
            let s = rng.bytes(alphabet, 40);
            let first = |set: &[u8], from: usize| {
                (from..s.len())
                    .find(|&i| set.contains(&s[i]))
                    .unwrap_or(s.len())
            };
            for from in 0..=s.len() {
                assert_eq!(
                    find_next_host_delimiter_special(&s, from),
                    first(b":/\\?[", from)
                );
                assert_eq!(find_next_host_delimiter(&s, from), first(b":/?[", from));
            }
            assert_eq!(find_authority_delimiter_special(&s), first(b"@/\\?", 0));
            assert_eq!(find_authority_delimiter(&s), first(b"@/?", 0));
        }
        assert_eq!(find_next_host_delimiter(b"abc", 9), 3);
    }

    #[test]
    fn trim_c0_whitespace_cases() {
        for (input, want) in [
            (&b"  a b  "[..], &b"a b"[..]),
            (b"\x00\x1f a \x20\x01", b"a"),
            (b"", b""),
            (b" \t\n ", b""),
            (b"a", b"a"),
            (b"\x7f a \x7f", b"\x7f a \x7f"),
        ] {
            let mut v = input;
            trim_c0_whitespace(&mut v);
            assert_eq!(v, want, "{input:?}");
        }
    }

    #[test]
    fn digit_counts_on_every_edge() {
        // The count changes only at a power of 10, and the table entry only at a power of 2:
        // every value next to one of them covers every case of the formula.
        let mut edges: Vec<u32> = vec![0, 1, u32::MAX];
        for k in 0..32 {
            let p = 1u32 << k;
            edges.extend([p, p - 1, p.saturating_add(1)]);
        }
        let mut p = 1u32;
        while let Some(next) = p.checked_mul(10) {
            edges.extend([next - 1, next, next + 1]);
            p = next;
        }
        for x in edges {
            assert_eq!(fast_digit_count(x) as usize, x.to_string().len(), "{x}");
        }
        assert_eq!(leading_zeroes(0), 32);
        assert_eq!(leading_zeroes(1), 31);
        assert_eq!(leading_zeroes(u32::MAX), 0);
    }

    /// The URL Standard path state on a prepared input, in ada's `/seg/seg` path form.
    fn path_reference(input: &[u8], t: SchemeType, path: &[u8]) -> Vec<u8> {
        let mut segs: Vec<Vec<u8>> = if path.is_empty() {
            Vec::new()
        } else {
            path[1..]
                .split(|&c| c == b'/')
                .map(<[u8]>::to_vec)
                .collect()
        };
        let special = t != SchemeType::NotSpecial;
        let pieces: Vec<&[u8]> = input
            .split(|&c| c == b'/' || (special && c == b'\\'))
            .collect();
        let shorten = |segs: &mut Vec<Vec<u8>>| {
            let keep = t == SchemeType::File
                && segs.len() == 1
                && checkers::is_normalized_windows_drive_letter(&segs[0]);
            if !keep {
                segs.pop();
            }
        };
        for (k, seg) in pieces.iter().enumerate() {
            let last = k + 1 == pieces.len();
            if unicode::is_double_dot_path_segment(seg) {
                shorten(&mut segs);
                if last {
                    segs.push(Vec::new());
                }
            } else if unicode::is_single_dot_path_segment(seg) {
                if last {
                    segs.push(Vec::new());
                }
            } else if t == SchemeType::File
                && segs.is_empty()
                && seg.len() == 2
                && checkers::is_windows_drive_letter(seg)
            {
                segs.push(vec![seg[0], b':']);
            } else {
                segs.push(
                    unicode::percent_encode(seg, &character_sets::PATH_PERCENT_ENCODE).into_owned(),
                );
            }
        }
        segs.iter()
            .flat_map(|s| std::iter::once(b'/').chain(s.iter().copied()))
            .collect()
    }

    const TYPES: [SchemeType; 4] = [
        SchemeType::Http,
        SchemeType::NotSpecial,
        SchemeType::File,
        SchemeType::Wss,
    ];

    #[test]
    fn prepared_path_cases() {
        for (input, t, start, want) in [
            ("a/b", SchemeType::Http, "", "/a/b"),
            ("", SchemeType::Http, "", "/"),
            ("a/./b/../c", SchemeType::Http, "", "/a/c"),
            ("..", SchemeType::Http, "", "/"),
            ("..", SchemeType::Http, "/joe/myfriend", "/joe/"),
            ("..", SchemeType::Http, "/joe/", "/joe/"),
            ("a/..", SchemeType::Http, "", "/"),
            ("a/.", SchemeType::Http, "", "/a/"),
            ("a.b/.c", SchemeType::Http, "", "/a.b/.c"),
            ("a b", SchemeType::Http, "", "/a%20b"),
            ("a\\b", SchemeType::Http, "", "/a/b"),
            ("a\\b", SchemeType::NotSpecial, "", "/a\\b"),
            ("%2e%2E/x", SchemeType::Http, "/p/q", "/p/x"),
            ("C|", SchemeType::File, "", "/C:"),
            ("C|/x", SchemeType::File, "", "/C:/x"),
            ("x/C|", SchemeType::File, "", "/x/C|"),
            ("..", SchemeType::File, "/C:", "/C:/"),
            ("\u{e9}", SchemeType::Http, "", "/%C3%A9"),
            ("a/../..", SchemeType::NotSpecial, "", "/"),
            ("{}", SchemeType::Http, "", "/%7B%7D"),
        ] {
            let mut path = start.as_bytes().to_vec();
            parse_prepared_path(input.as_bytes(), t, &mut path);
            assert_eq!(
                String::from_utf8_lossy(&path),
                want,
                "{input:?} {t:?} on {start:?}"
            );
            assert_eq!(path, path_reference(input.as_bytes(), t, start.as_bytes()));
        }
    }

    #[test]
    fn prepared_path_equals_the_url_standard_on_seeded_inputs() {
        // The trivial, the fast and the general branch must all give the path state's result.
        let mut rng = Rng(0x9A7B_0000_C0DE_0001);
        let alphabet = b"ab./\\%2eE C:|?\x80^#{";
        let starts: [&[u8]; 7] = [b"", b"/", b"/x", b"/x/", b"/C:", b"/a/b", b"/C:/d"];
        for _ in 0..200_000 {
            let input = rng.bytes(alphabet, 12);
            let t = TYPES[rng.below(TYPES.len())];
            let start = starts[rng.below(starts.len())];
            let mut path = start.to_vec();
            parse_prepared_path(&input, t, &mut path);
            assert_eq!(
                path,
                path_reference(&input, t, start),
                "{:?} {t:?} on {:?}",
                String::from_utf8_lossy(&input),
                String::from_utf8_lossy(start)
            );
        }
    }
}
