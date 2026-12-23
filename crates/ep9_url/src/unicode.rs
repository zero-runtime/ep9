// Ported for ep9 from ada-url include/ada/unicode.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/unicode-inl.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/unicode.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! Byte-level text steps of the URL parser (`unicode.h`, `unicode-inl.h`, `unicode.cpp`).
//!
//! ```text
//!  case          to_lower_ascii (SWAR, 8 bytes a step)
//!  scans         has_tabs_or_newline (table url-tabs; the SWAR body here), percent_encode_index,
//!                contains_forbidden_domain_*
//!  byte classes  is_forbidden_host_code_point, is_forbidden_domain_code_point, is_alnum_plus,
//!                is_ascii_hex_digit, is_ascii_digit, is_ascii, is_c0_control_or_space,
//!                is_ascii_tab_or_newline, is_lowercase_hex, convert_hex_to_binary
//!  path dots     is_double_dot_path_segment, is_single_dot_path_segment
//!  percent       percent_decode, form_urlencoded_decode,
//!                percent_encode (3 forms: new buffer; from an index; into a buffer, <APPEND>)
//! ```
//!
//! Phases (R38 section 3, `PORT.md`):
//!
//! - U1a (here): the scalar and SWAR bodies, as ada builds them on a target with no SIMD (the
//!   `#else` branch of `has_tabs_or_newline`, `unicode.cpp:229-256`). R38 section 4.4 allows
//!   only scalar and SWAR code before U5b.
//! - U1b: `to_ascii` (`unicode.cpp:678-694`) is in `host.rs` (R38 section 3: the host module
//!   holds `to_ascii`); U2 put in its IDNA step for a non-ASCII host (`idna/`).
//! - U5b: the SIMD bodies of `has_tabs_or_newline` (`unicode.cpp:70-227`, `simd/tabs.rs`,
//!   table url-tabs; the SWAR body stays here) and of `percent_encode_suffix`
//!   (`src/unicode_percent_encode.cpp`, `simd/pct.rs`, table url-pct). As in ada, 2 of the 3
//!   `percent_encode` forms ([`percent_encode`], [`percent_encode_from`]) send the rest to the
//!   suffix encoder when 48 or more bytes are left; the third keeps the byte loop.
//!
//! ada's `is_tabs_or_newline` (`unicode.cpp:37-39`) is used only by the SIMD bodies; it is
//! [`is_ascii_tab_or_newline`] under another name.

use std::borrow::Cow;

use crate::character_sets::{self, bit_at};
use crate::href::Sink;
use crate::simd;
use crate::tables;

/// `v` in each of the 8 bytes of a word: ada `broadcast` (`unicode.cpp:41-43`).
const fn broadcast(v: u8) -> u64 {
    0x0101_0101_0101_0101u64.wrapping_mul(v as u64)
}

/// The SWAR step of [`to_lower_ascii`] on one little-endian word (`unicode.cpp:54-58`): a byte
/// in `A..=Z` gets bit 5 set. The sums carry across bytes only out of a byte at or above
/// 0x80, where ada's result is not used (the function returns false).
const fn lower_word(word: u64) -> u64 {
    const B80: u64 = broadcast(0x80);
    const B_AP: u64 = broadcast(128 - b'A');
    const B_ZP: u64 = broadcast(128 - b'Z' - 1);
    word ^ ((((word.wrapping_add(B_AP)) ^ (word.wrapping_add(B_ZP))) & B80) >> 2)
}

/// A copy of `input` with its ASCII letters lowered ([`to_lower_ascii`]): in `stack` when it
/// fits, else in `heap`. ada copies into a `std::string` first, whose inline buffer holds 15
/// bytes with no heap block; the stack array keeps a short copy off the heap here too.
pub(crate) fn lowered_copy<'a, const N: usize>(
    input: &[u8],
    stack: &'a mut [u8; N],
    heap: &'a mut Vec<u8>,
) -> &'a [u8] {
    match stack.get_mut(..input.len()) {
        Some(copy) => {
            copy.copy_from_slice(input);
            to_lower_ascii(copy);
            copy
        }
        None => {
            heap.clear();
            heap.extend_from_slice(input);
            to_lower_ascii(heap);
            heap
        }
    }
}

/// Lowers the ASCII letters of `input` in place, 8 bytes a step; returns whether every byte is
/// ASCII. ada `to_lower_ascii` (`unicode.cpp:45-69`, declared at `unicode.h:251`). ada loads
/// the words with `memcpy` on a little-endian host; this uses little-endian loads on every
/// host, so the bytes come out as ada's on its targets also for non-ASCII input.
pub(crate) fn to_lower_ascii(input: &mut [u8]) -> bool {
    let b80 = broadcast(0x80);
    let mut non_ascii = 0u64;
    let (words, tail) = input.as_chunks_mut::<8>();
    for chunk in words {
        let word = u64::from_le_bytes(*chunk);
        non_ascii |= word & b80;
        *chunk = lower_word(word).to_le_bytes();
    }
    if !tail.is_empty() {
        // ada: memcpy of the `length - i` tail bytes into a zeroed word, and back.
        let mut buf = [0u8; 8];
        for (b, t) in buf.iter_mut().zip(tail.iter()) {
            *b = *t;
        }
        let word = u64::from_le_bytes(buf);
        non_ascii |= word & b80;
        let out = lower_word(word).to_le_bytes();
        for (t, b) in tail.iter_mut().zip(out) {
            *t = b;
        }
    }
    non_ascii == 0
}

/// Whether a word has a zero byte (`unicode.cpp:231-233`): exact as a yes or no.
const fn has_zero_byte(v: u64) -> bool {
    (v.wrapping_sub(0x0101_0101_0101_0101) & !v & 0x8080_8080_8080_8080) != 0
}

/// Whether one of the 3 ASCII bytes `\r \n \t` is in a word.
pub(crate) const fn word_has_tabs_or_newline(word: u64) -> bool {
    const CR: u64 = broadcast(b'\r');
    const LF: u64 = broadcast(b'\n');
    const TAB: u64 = broadcast(b'\t');
    has_zero_byte(word ^ CR) | has_zero_byte(word ^ LF) | has_zero_byte(word ^ TAB)
}

/// Whether `user_input` holds a tab, LF or CR: ada `has_tabs_or_newline` (declared at
/// `unicode.h:78`), with the body of table url-tabs (`simd::tabs`).
pub(crate) fn has_tabs_or_newline(user_input: &[u8]) -> bool {
    simd::tabs::has_tabs_or_newline(user_input)
}

/// The SWAR body of [`has_tabs_or_newline`] (the `swar` body of table url-tabs): ada's body
/// for a target with no SIMD (`unicode.cpp:229-256`). The tail word is zero-padded; a zero
/// byte matches none of the 3. Never inline: on x86-64 and aarch64 it is not the picked body,
/// so the dispatcher holds no copy of it (lever UP-20).
#[inline(never)]
pub(crate) fn has_tabs_or_newline_swar(user_input: &[u8]) -> bool {
    let (words, tail) = user_input.as_chunks::<8>();
    let mut running = false;
    for chunk in words {
        running |= word_has_tabs_or_newline(u64::from_le_bytes(*chunk));
    }
    if !tail.is_empty() {
        let mut buf = [0u8; 8];
        for (b, t) in buf.iter_mut().zip(tail.iter()) {
            *b = *t;
        }
        running |= word_has_tabs_or_newline(u64::from_le_bytes(buf));
    }
    running
}

/// 1 for a forbidden host code point: U+0000, tab, LF, CR, space, `# / : < > ? @ [ \ ] ^ |`.
/// ada `is_forbidden_host_code_point_table` (`unicode.cpp:263-271`).
const IS_FORBIDDEN_HOST_CODE_POINT_TABLE: [u8; 256] =
    tables::build!(u8, 0, |c| tables::has(FORBIDDEN_HOST, c) as u8);

/// The forbidden host code points (the list of ada's 2 forbidden tables, `%` aside).
const FORBIDDEN_HOST: &[u8] = b"\0\x09\x0a\x0d #/:<>?@[\\]^|";

/// Whether `c` is a forbidden host code point: ada `is_forbidden_host_code_point`
/// (`unicode.cpp:273-276`).
#[inline]
pub(crate) const fn is_forbidden_host_code_point(c: u8) -> bool {
    tables::at(&IS_FORBIDDEN_HOST_CODE_POINT_TABLE, c) != 0
}

/// 1 for a forbidden domain code point: the forbidden host code points, `%`, the C0 controls
/// and space (0 ..= 32), and 127 ..= 255. ada `is_forbidden_domain_code_point_table`
/// (`unicode.cpp:278-292`).
const IS_FORBIDDEN_DOMAIN_CODE_POINT_TABLE: [u8; 256] =
    tables::build!(u8, 0, |c| forbidden_domain(c) as u8);

/// Whether `c` is a forbidden domain code point, as ada's 2 domain tables set it.
const fn forbidden_domain(c: u8) -> bool {
    tables::has(FORBIDDEN_HOST, c) || c == b'%' || c <= 32 || c >= 127
}

/// Whether `c` is a forbidden domain code point: ada `is_forbidden_domain_code_point`
/// (`unicode.cpp:296-299`).
#[inline]
pub(crate) const fn is_forbidden_domain_code_point(c: u8) -> bool {
    tables::at(&IS_FORBIDDEN_DOMAIN_CODE_POINT_TABLE, c) != 0
}

/// Whether `input` holds a forbidden domain code point: ada
/// `contains_forbidden_domain_code_point` (`unicode.cpp:301-315`; ada unrolls by 4 and ORs the
/// table values, the result is the same).
pub(crate) fn contains_forbidden_domain_code_point(input: &[u8]) -> bool {
    input.iter().fold(0u8, |acc, &c| {
        acc | tables::at(&IS_FORBIDDEN_DOMAIN_CODE_POINT_TABLE, c)
    }) != 0
}

/// 1 for a forbidden domain code point, 2 for `A..=Z`: ada
/// `is_forbidden_domain_code_point_table_or_upper` (`unicode.cpp:317-334`).
const IS_FORBIDDEN_DOMAIN_CODE_POINT_TABLE_OR_UPPER: [u8; 256] = tables::build!(u8, 0, |c| {
    if forbidden_domain(c) {
        1
    } else if c.is_ascii_uppercase() {
        2
    } else {
        0
    }
});

/// Bit 1: `input` holds a forbidden domain code point; bit 2: it holds an upper-case ASCII
/// letter. ada `contains_forbidden_domain_code_point_or_upper` (`unicode.cpp:336-356`).
pub(crate) fn contains_forbidden_domain_code_point_or_upper(input: &[u8]) -> u8 {
    input.iter().fold(0u8, |acc, &c| {
        acc | tables::at(&IS_FORBIDDEN_DOMAIN_CODE_POINT_TABLE_OR_UPPER, c)
    })
}

/// True for ASCII letters and digits, `+`, `-` and `.`: ada `is_alnum_plus_table`
/// (`unicode.cpp:359-366`).
const IS_ALNUM_PLUS_TABLE: [bool; 256] = tables::build!(bool, false, |c| {
    c.is_ascii_alphanumeric() || c == b'+' || c == b'-' || c == b'.'
});

/// Whether `c` is an ASCII letter or digit, `+`, `-` or `.` (a scheme byte after the first):
/// ada `is_alnum_plus` (`unicode.cpp:368-373`).
#[inline]
pub(crate) const fn is_alnum_plus(c: u8) -> bool {
    tables::at(&IS_ALNUM_PLUS_TABLE, c)
}

/// Whether `c` is an ASCII hex digit: ada `is_ascii_hex_digit` (`unicode.cpp:375-378`).
#[inline]
pub(crate) const fn is_ascii_hex_digit(c: u8) -> bool {
    c.is_ascii_hexdigit()
}

/// Whether `c` is an ASCII digit: ada `is_ascii_digit` (`unicode.cpp:380-384`).
#[inline]
pub(crate) const fn is_ascii_digit(c: u8) -> bool {
    c.is_ascii_digit()
}

/// Whether the code point `c` is ASCII (at most U+007F): ada `is_ascii(char32_t)`
/// (`unicode.cpp:386-389`).
#[inline]
pub(crate) const fn is_ascii(c: u32) -> bool {
    c <= 0x7F
}

/// Whether `c` is a C0 control or space (at most U+0020): ada `is_c0_control_or_space`
/// (`unicode.cpp:391-393`).
#[inline]
pub(crate) const fn is_c0_control_or_space(c: u8) -> bool {
    c <= b' '
}

/// Whether `c` is tab, LF or CR: ada `is_ascii_tab_or_newline` (`unicode.cpp:395-398`).
#[inline]
pub(crate) const fn is_ascii_tab_or_newline(c: u8) -> bool {
    matches!(c, b'\t' | b'\n' | b'\r')
}

/// The 4 lower-case double-dot segments by hash index: ada
/// `table_is_double_dot_path_segment` (`unicode.cpp:400-401`).
const TABLE_IS_DOUBLE_DOT_PATH_SEGMENT: [&[u8]; 4] = [b"..", b"%2e.", b".%2e", b"%2e%2e"];

/// Whether `input` is `..` or an ASCII case-insensitive match of `.%2e`, `%2e.` or `%2e%2e`:
/// ada `is_double_dot_path_segment` (`unicode.cpp:403-450`).
pub(crate) fn is_double_dot_path_segment(input: &[u8]) -> bool {
    // The length must be 2, 4 or 6: half of it in 1 ..= 3 (ada: uint64_t arithmetic).
    let half_length = input.len() as u64 / 2;
    if half_length.wrapping_sub(1) > 2 {
        return false;
    }
    let Some(&first) = input.first() else {
        return false;
    };
    if first != b'.' && first != b'%' {
        return false;
    }
    let hash_value = (input.len() + usize::from(first)) & 3;
    let Some(&target) = TABLE_IS_DOUBLE_DOT_PATH_SEGMENT.get(hash_value) else {
        return false;
    };
    if target.len() != input.len() {
        return false;
    }
    // ada: the first 2 bytes compared as one uint16_t.
    if input.get(..2) != target.get(..2) {
        return false;
    }
    input.iter().zip(target).skip(2).all(|(&c, &t)| {
        let lower = c | 0x20;
        let folded = if lower.wrapping_sub(0x61) <= 25 {
            lower
        } else {
            c
        };
        folded == t
    })
}

/// Whether `input` is `.`, `%2e` or `%2E`: ada `is_single_dot_path_segment`
/// (`unicode.cpp:452-455`).
pub(crate) fn is_single_dot_path_segment(input: &[u8]) -> bool {
    matches!(input, b"." | b"%2e" | b"%2E")
}

/// Whether `c` is `0..=9` or `a..=f`: ada `is_lowercase_hex` (`unicode.cpp:457-459`).
#[inline]
pub(crate) const fn is_lowercase_hex(c: u8) -> bool {
    c.is_ascii_digit() || (c >= b'a' && c <= b'f')
}

/// The value of a hex digit: ada `convert_hex_to_binary` (`unicode.cpp:461-467`). The caller
/// gives a hex digit; ada reads a table at `c - '0'`, which gives 0 for the bytes between the
/// digits and the letters, and this gives 0 for every byte that is not a hex digit.
#[inline]
pub(crate) const fn convert_hex_to_binary(c: u8) -> u32 {
    match c {
        b'0'..=b'9' => (c - b'0') as u32,
        b'A'..=b'F' => (c - b'A' + 10) as u32,
        b'a'..=b'f' => (c - b'a' + 10) as u32,
        _ => 0,
    }
}

/// Decodes the `%XX` escapes of `input`: a `%` that does not start 2 hex digits is copied.
/// `first_percent` is the index of the first `%` (`None`: no `%`, the input comes back as it
/// is). ada `percent_decode` (`unicode.cpp:469-520`, declared at `unicode.h:200`); ada's
/// `std::string_view::npos` is `None`.
pub(crate) fn percent_decode(input: &[u8], first_percent: Option<usize>) -> Vec<u8> {
    let Some(first_percent) = first_percent else {
        return input.to_vec();
    };
    let end = input.len();
    let first = first_percent.min(end);
    let mut out = Vec::with_capacity(end);
    out.extend_from_slice(input.get(..first).unwrap_or_default());
    let mut p = first;
    while p < end {
        if input.get(p) == Some(&b'%') {
            // Decode runs of valid %XX tightly.
            while p + 2 < end && input.get(p) == Some(&b'%') {
                let (Some(&hi), Some(&lo)) = (input.get(p + 1), input.get(p + 2)) else {
                    break;
                };
                if !is_ascii_hex_digit(hi) || !is_ascii_hex_digit(lo) {
                    break;
                }
                // Both are hex digits: the value is at most 255.
                out.push((convert_hex_to_binary(hi) * 16 + convert_hex_to_binary(lo)) as u8);
                p += 3;
            }
            if p < end && input.get(p) == Some(&b'%') {
                // Not a valid escape: copy the '%' and go on after it.
                out.push(b'%');
                p += 1;
            }
        } else {
            let run = input.get(p..).unwrap_or_default();
            let n = run.iter().position(|&c| c == b'%').unwrap_or(run.len());
            out.extend_from_slice(run.get(..n).unwrap_or_default());
            p += n;
        }
    }
    out
}

/// 0 ..= 15 for a hex digit, 0xFF otherwise: ada `unhex_table` (`unicode.cpp:523-536`).
const UNHEX_TABLE: [u8; 256] = tables::build!(u8, 0xFF, |c| match c {
    b'0'..=b'9' => c - b'0',
    b'A'..=b'F' => c - b'A' + 10,
    b'a'..=b'f' => c - b'a' + 10,
    _ => 0xFF,
});

/// Decodes an `application/x-www-form-urlencoded` component: `+` becomes a space, then the
/// `%XX` escapes are decoded. ada `form_urlencoded_decode` (`unicode.cpp:538-602`, declared at
/// `unicode.h:210`). ada calls it only from `url_search_params`, which the port leaves out
/// (ep9 has node's JS form of it); it is here because its file is ported whole.
pub(crate) fn form_urlencoded_decode(input: &[u8]) -> Vec<u8> {
    let len = input.len();
    // Advance over the prefix that needs no change.
    let prefix = input
        .iter()
        .position(|&c| c == b'+' || c == b'%')
        .unwrap_or(len);
    if prefix == len {
        return input.to_vec();
    }
    let mut out = Vec::with_capacity(len);
    out.extend_from_slice(input.get(..prefix).unwrap_or_default());
    let mut p = prefix;
    while let Some(&c) = input.get(p) {
        if c == b'+' {
            out.push(b' ');
            p += 1;
        } else if c == b'%' {
            while p + 2 < len && input.get(p) == Some(&b'%') {
                let (Some(&h), Some(&l)) = (input.get(p + 1), input.get(p + 2)) else {
                    break;
                };
                let hi = tables::at(&UNHEX_TABLE, h);
                let lo = tables::at(&UNHEX_TABLE, l);
                if (hi | lo) >= 16 {
                    break;
                }
                out.push((hi << 4) | lo);
                p += 3;
            }
            if input.get(p) == Some(&b'%') {
                // An invalid escape: copy the '%' and go on.
                out.push(b'%');
                p += 1;
            }
        } else {
            // Copy a plain run up to the next '+' or '%'.
            let run = input.get(p..).unwrap_or_default();
            let n = run
                .iter()
                .skip(1)
                .position(|&c| c == b'+' || c == b'%')
                .map_or(run.len(), |i| i + 1);
            out.extend_from_slice(run.get(..n).unwrap_or_default());
            p += n;
        }
    }
    out
}

/// Appends `rest` to `out`, each byte of `set` as `%XX`: the loop of ada's 3 `percent_encode`
/// forms (`unicode.cpp:623-631, 659-665, 704-712`).
fn encode_rest<S: Sink>(rest: &[u8], set: &[u8; 32], out: &mut S) {
    out.reserve(rest.len());
    for &c in rest {
        if bit_at(set, c) {
            out.extend_from_slice(&tables::at(&character_sets::HEX, c));
        } else {
            out.push(c);
        }
    }
}

/// `input` with each byte of `set` as `%XX`: ada `percent_encode(std::string_view, const
/// uint8_t[])` (`unicode.cpp:607-634`, declared at `unicode.h:217`). ada returns a
/// `std::string` copy of the input when no byte needs encoding (no heap block up to 15 bytes);
/// here that case borrows the input (no copy at all), and only an encoded result is a new
/// buffer.
pub(crate) fn percent_encode<'a>(input: &'a [u8], set: &[u8; 32]) -> Cow<'a, [u8]> {
    let Some(first) = input.iter().position(|&c| bit_at(set, c)) else {
        return Cow::Borrowed(input);
    };
    let mut result = Vec::with_capacity(input.len());
    result.extend_from_slice(input.get(..first).unwrap_or_default());
    encode_rest_or_suffix(input.get(first..).unwrap_or_default(), set, &mut result);
    Cow::Owned(result)
}

/// The rest of [`percent_encode`] and [`percent_encode_from`]: a rest of
/// `PERCENT_ENCODE_SIMD_MIN` (16) bytes or more goes to `percent_encode_suffix` (table url-pct,
/// `simd::pct`), a shorter one to the byte loop (`unicode.cpp:621-631, 702-712`; ada's limit is
/// 48, lever UP-21). Both write the same bytes.
fn encode_rest_or_suffix(rest: &[u8], set: &[u8; 32], out: &mut Vec<u8>) {
    if rest.len() >= simd::pct::PERCENT_ENCODE_SIMD_MIN {
        simd::pct::percent_encode_suffix(rest, set, out);
    } else {
        encode_rest(rest, set, out);
    }
}

/// `input` with each byte of `set` from `index` on as `%XX`; the bytes before `index` are
/// copied as they are. ada `percent_encode(std::string_view, const uint8_t[], size_t index)`
/// (`unicode.cpp:696-715`, declared at `unicode.h:225`). ada's caller gives the index of
/// [`percent_encode_index`]; an index past the end copies the input.
pub(crate) fn percent_encode_from(input: &[u8], set: &[u8; 32], index: usize) -> Vec<u8> {
    let index = index.min(input.len());
    let mut out = Vec::with_capacity(input.len());
    out.extend_from_slice(input.get(..index).unwrap_or_default());
    encode_rest_or_suffix(input.get(index..).unwrap_or_default(), set, &mut out);
    out
}

/// Appends `input` to `out`, each byte of `set` as `%XX`: ada `template <bool append>
/// percent_encode(std::string_view, const uint8_t[], std::string&)` (`unicode.cpp:636-669`,
/// declared at `unicode.h:235`) with `append = true`, and the caller's "else append the input"
/// (lever UP-21). From 16 bytes on, the body of table url-pct from byte 0, with no `3 * n`
/// reserve (the caller sized the href; `simd::pct::percent_encode_append_with`; like the
/// scalar form it reserves the rest at its first byte to encode); under 16 bytes, or
/// with the scalar body, ada's form: the first byte to encode by `bit_at`, then
/// [`encode_rest`]. Both write the same bytes. ada's `append = false` form has no caller here.
#[inline]
pub(crate) fn percent_encode_append<S: Sink>(input: &[u8], set: &[u8; 32], out: &mut S) {
    if input.len() >= simd::pct::PERCENT_ENCODE_SIMD_MIN {
        simd::pct::percent_encode_append(input, set, out);
    } else {
        percent_encode_append_scalar(input, set, out);
    }
}

/// [`percent_encode_append`] with no SIMD body: the first byte to encode by `bit_at`, the bytes
/// before it copied, then [`encode_rest`] (ada `unicode.cpp:641-666`).
pub(crate) fn percent_encode_append_scalar<S: Sink>(input: &[u8], set: &[u8; 32], out: &mut S) {
    match input.iter().position(|&c| bit_at(set, c)) {
        None => out.extend_from_slice(input),
        Some(first) => {
            out.extend_from_slice(input.get(..first).unwrap_or_default());
            encode_rest(input.get(first..).unwrap_or_default(), set, out);
        }
    }
}

/// Appends `text` to `out` as `application/x-www-form-urlencoded` writes a name or a value
/// (`crate::form_urlencode_append`): the bytes of the form-urlencoded set as `%XX`, then each
/// space as `+`. The set has no space, and an encoded byte gives none, so the spaces of the new
/// bytes are those of `text`. ada has this in `url_search_params` (`url_search_params-inl.h`,
/// `to_string`: the encode, then `std::ranges::replace`), which the port leaves out.
pub(crate) fn form_urlencode_append(text: &[u8], out: &mut Vec<u8>) {
    let start = out.len();
    percent_encode_append(
        text,
        &character_sets::WWW_FORM_URLENCODED_PERCENT_ENCODE,
        out,
    );
    for byte in out.get_mut(start..).unwrap_or_default() {
        if *byte == b' ' {
            *byte = b'+';
        }
    }
}

/// The index of the first byte of `input` in `set` (the length of the prefix that needs no
/// encoding), or the input length: ada `percent_encode_index` (`unicode-inl.h:24-52`, declared
/// at `unicode.h:242`; ada checks 8 bytes a step, the result is the same).
pub(crate) fn percent_encode_index(input: &[u8], set: &[u8; 32]) -> usize {
    input
        .iter()
        .position(|&c| bit_at(set, c))
        .unwrap_or(input.len())
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::character_sets::{
        C0_CONTROL_PERCENT_ENCODE, FRAGMENT_PERCENT_ENCODE, PATH_PERCENT_ENCODE,
        QUERY_PERCENT_ENCODE, SPECIAL_QUERY_PERCENT_ENCODE, USERINFO_PERCENT_ENCODE,
        WWW_FORM_URLENCODED_PERCENT_ENCODE,
    };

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
    }

    // ada tests/basic_tests.cpp:740-757, TEST(basic_tests, percent_decode_direct).
    #[test]
    fn ada_percent_decode_direct() {
        // No percent sign: first_percent == npos returns the input unchanged.
        assert_eq!(percent_decode(b"no percent here", None), b"no percent here");
        assert_eq!(percent_decode(b"", None), b"");
        // Valid escapes are decoded.
        assert_eq!(percent_decode(b"a%2Eb", Some(1)), b"a.b");
        assert_eq!(percent_decode(b"%41%42%43", Some(0)), b"ABC");
        assert_eq!(percent_decode(b"caf%C3%A9", Some(3)), b"caf\xc3\xa9");
        // A plain run followed by an escape exercises the run copy.
        assert_eq!(percent_decode(b"hello%20world", Some(5)), b"hello world");
        // Invalid escapes are copied literally.
        assert_eq!(percent_decode(b"%zz", Some(0)), b"%zz");
        assert_eq!(percent_decode(b"x%2", Some(1)), b"x%2");
        assert_eq!(percent_decode(b"100%", Some(3)), b"100%");
        assert_eq!(percent_decode(b"%%41", Some(0)), b"%A");
    }

    // ada tests/basic_tests.cpp:759-781 (the scalar references of the next test).
    fn scalar_percent_encode_index(input: &[u8], set: &[u8; 32]) -> usize {
        (0..input.len())
            .find(|&i| bit_at(set, input[i]))
            .unwrap_or(input.len())
    }

    fn scalar_percent_encode(input: &[u8], set: &[u8; 32]) -> Vec<u8> {
        let mut out = Vec::new();
        for &c in input {
            if bit_at(set, c) {
                out.extend_from_slice(format!("%{c:02X}").as_bytes());
            } else {
                out.push(c);
            }
        }
        out
    }

    // ada tests/basic_tests.cpp:783-791.
    const PERCENT_ENCODE_SETS: [&[u8; 32]; 7] = [
        &C0_CONTROL_PERCENT_ENCODE,
        &FRAGMENT_PERCENT_ENCODE,
        &QUERY_PERCENT_ENCODE,
        &SPECIAL_QUERY_PERCENT_ENCODE,
        &USERINFO_PERCENT_ENCODE,
        &PATH_PERCENT_ENCODE,
        &WWW_FORM_URLENCODED_PERCENT_ENCODE,
    ];

    /// The form-urlencoded writer against its definition (the URL Standard, "urlencoded
    /// serializer"), byte by byte: every byte alone, and seeded texts of 0 to 80 bytes after a
    /// prefix that holds a space, which stays.
    #[test]
    fn form_urlencode_equals_the_definition() {
        let want = |text: &[u8]| {
            let mut out = Vec::new();
            for &c in text {
                match c {
                    b' ' => out.push(b'+'),
                    b'*' | b'-' | b'.' | b'_' => out.push(c),
                    _ if c.is_ascii_alphanumeric() => out.push(c),
                    _ => out.extend_from_slice(format!("%{c:02X}").as_bytes()),
                }
            }
            out
        };
        let check = |text: &[u8]| {
            let mut out = b"a b=".to_vec();
            form_urlencode_append(text, &mut out);
            assert_eq!(out.strip_prefix(b"a b="), Some(&want(text)[..]), "{text:?}");
        };
        for c in 0..=255u8 {
            check(&[c]);
        }
        let mut rng = Rng(0xf0e1);
        let cases = if cfg!(miri) { 50 } else { 5000 };
        for _ in 0..cases {
            let dense = rng.below(3) == 0;
            let text: Vec<u8> = (0..rng.below(81))
                .map(|_| {
                    if dense {
                        rng.below(256) as u8
                    } else {
                        b"abcXYZ019 *-._ &=\xc3"[rng.below(18)]
                    }
                })
                .collect();
            check(&text);
        }
    }

    // ada tests/basic_tests.cpp:794-857, TEST(basic_tests,
    // percent_encode_index_and_encode_match_scalar).
    #[test]
    fn ada_percent_encode_index_and_encode_match_scalar() {
        for set in PERCENT_ENCODE_SETS {
            for len in 0..=80usize {
                let clean = vec![b'a'; len];
                assert_eq!(
                    percent_encode_index(&clean, set),
                    clean.len(),
                    "clean len={len}"
                );
                assert_eq!(percent_encode(&clean, set), clean, "clean len={len}");
                // Nothing to encode: a borrow of the input, no new buffer.
                assert!(matches!(percent_encode(&clean, set), Cow::Borrowed(_)));
                for pos in 0..len {
                    let mut one_space = clean.clone();
                    one_space[pos] = b' ';
                    assert_eq!(
                        percent_encode_index(&one_space, set),
                        scalar_percent_encode_index(&one_space, set),
                        "space at {pos} len={len}"
                    );
                    assert_eq!(
                        percent_encode(&one_space, set),
                        scalar_percent_encode(&one_space, set),
                        "space at {pos} len={len}"
                    );
                    let mut one_high = clean.clone();
                    one_high[pos] = 0xE1;
                    assert_eq!(
                        percent_encode_index(&one_high, set),
                        pos,
                        "high at {pos} len={len}"
                    );
                    assert_eq!(
                        percent_encode(&one_high, set),
                        scalar_percent_encode(&one_high, set),
                        "high at {pos} len={len}"
                    );
                }
            }
            let dense = vec![b'"'; 32];
            assert_eq!(
                percent_encode_index(&dense, set),
                scalar_percent_encode_index(&dense, set)
            );
            assert_eq!(
                percent_encode(&dense, set),
                scalar_percent_encode(&dense, set)
            );
            let long_dense = vec![b'"'; 64];
            assert_eq!(
                percent_encode(&long_dense, set),
                scalar_percent_encode(&long_dense, set)
            );
            for len in [96usize, 128, 256] {
                let mut clean = vec![b'a'; len];
                assert_eq!(percent_encode(&clean, set), clean, "clean len={len}");
                clean[len / 2] = b' ';
                clean[len - 1] = 0x7F;
                assert_eq!(
                    percent_encode(&clean, set),
                    scalar_percent_encode(&clean, set),
                    "wide len={len}"
                );
            }
            let mut mixed = vec![b'a'; 15];
            mixed.push(b'|');
            mixed.extend_from_slice(&[b'b'; 16]);
            mixed.push(0x7F);
            mixed.extend_from_slice(&[b'c'; 17]);
            assert_eq!(
                percent_encode_index(&mixed, set),
                scalar_percent_encode_index(&mixed, set)
            );
            assert_eq!(
                percent_encode(&mixed, set),
                scalar_percent_encode(&mixed, set)
            );
            let idx = percent_encode_index(&mixed, set);
            assert_eq!(
                percent_encode_from(&mixed, set, idx),
                percent_encode(&mixed, set).into_owned()
            );
        }
    }

    // ada tests/basic_tests.cpp:859-890, TEST(basic_tests,
    // percent_encode_template_append_and_replace): the append form (lever UP-21: the one form
    // here, it always appends; ada's replace form has no caller).
    #[test]
    fn ada_percent_encode_template_append_and_replace() {
        let query = &QUERY_PERCENT_ENCODE;
        let clean = vec![b'n'; 24];
        let mut dirty = vec![b'n'; 16];
        dirty.push(b' ');
        dirty.extend_from_slice(&[b'n'; 16]);
        let mut long_dirty = vec![b'n'; 16];
        long_dirty.push(b' ');
        long_dirty.extend_from_slice(&[b'n'; 48]);

        let mut append_out = b"pre:".to_vec();
        percent_encode_append(&clean, query, &mut append_out);
        let mut want = b"pre:".to_vec();
        want.extend_from_slice(&clean);
        assert_eq!(append_out, want);

        percent_encode_append(&dirty, query, &mut append_out);
        want.extend(scalar_percent_encode(&dirty, query));
        assert_eq!(append_out, want);

        percent_encode_append(&long_dirty, query, &mut append_out);
        want.extend(scalar_percent_encode(&long_dirty, query));
        assert_eq!(append_out, want);

        let mut out = b"old".to_vec();
        percent_encode_append(b"a b", query, &mut out);
        assert_eq!(out, b"olda%20b");
        let mut out = Vec::new();
        percent_encode_append(b"", query, &mut out);
        assert!(out.is_empty());
        // The scalar form writes the same bytes at every length.
        for input in [&clean[..], &dirty, &long_dirty, b"a b", b""] {
            let mut have = b"x".to_vec();
            percent_encode_append_scalar(input, query, &mut have);
            let mut want = b"x".to_vec();
            want.extend(scalar_percent_encode(input, query));
            assert_eq!(have, want);
        }
    }

    #[test]
    fn percent_encode_from_copies_the_prefix() {
        // The bytes before the index are not encoded, even when they are in the set.
        assert_eq!(
            percent_encode_from(b"a b c", &QUERY_PERCENT_ENCODE, 2),
            b"a b%20c"
        );
        assert_eq!(
            percent_encode_from(b"a b", &QUERY_PERCENT_ENCODE, 0),
            b"a%20b"
        );
        assert_eq!(
            percent_encode_from(b"a b", &QUERY_PERCENT_ENCODE, 3),
            b"a b"
        );
        assert_eq!(
            percent_encode_from(b"a b", &QUERY_PERCENT_ENCODE, 9),
            b"a b"
        );
    }

    #[test]
    fn to_lower_ascii_equals_a_byte_loop() {
        let mut rng = Rng(0x0BAD_CAFE_1234_5678);
        for len in 0..=41usize {
            for _ in 0..200 {
                let input: Vec<u8> = (0..len).map(|_| rng.below(128) as u8).collect();
                let mut got = input.clone();
                assert!(to_lower_ascii(&mut got), "{input:?}");
                assert_eq!(got, input.to_ascii_lowercase(), "{input:?}");
            }
        }
        // Every ASCII byte at every position of 0 ..= 17 bytes of 'A'.
        for len in 1..=17usize {
            for pos in 0..len {
                for c in 0..128u8 {
                    let mut input = vec![b'A'; len];
                    input[pos] = c;
                    let mut got = input.clone();
                    assert!(to_lower_ascii(&mut got));
                    assert_eq!(got, input.to_ascii_lowercase());
                }
            }
        }
    }

    /// The lowered copy is the byte-loop lowering of the input, in the stack array up to its
    /// size and on the heap above it.
    #[test]
    fn lowered_copy_stack_then_heap() {
        for len in 0..=20usize {
            let input: Vec<u8> = (0..len).map(|i| b"AbC-Z.9"[i % 7]).collect();
            let mut stack = [0u8; 16];
            let mut heap = Vec::new();
            let got = lowered_copy(&input, &mut stack, &mut heap).to_vec();
            assert_eq!(got, input.to_ascii_lowercase(), "{len}");
            assert_eq!(heap.is_empty(), len <= 16, "{len}");
        }
    }

    #[test]
    fn to_lower_ascii_reports_non_ascii() {
        for len in 1..=17usize {
            for pos in 0..len {
                for c in 0x80..=0xFFu8 {
                    let mut input = vec![b'Q'; len];
                    input[pos] = c;
                    assert!(
                        !to_lower_ascii(&mut input),
                        "len {len} pos {pos} byte {c:#04x}"
                    );
                }
            }
        }
        // The SWAR carry out of a high byte reaches the next byte, as in ada (the bytes are
        // not used when the result is false): 0xFF + 0x3F carries into the 'Q' after it.
        let mut input = [0xFF, b'Q', b'Q', b'Q', b'Q', b'Q', b'Q', b'Q'];
        assert!(!to_lower_ascii(&mut input));
        let word = u64::from_le_bytes([0xFF, b'Q', b'Q', b'Q', b'Q', b'Q', b'Q', b'Q']);
        assert_eq!(input, lower_word(word).to_le_bytes());
    }

    #[test]
    fn has_tabs_or_newline_equals_a_byte_loop() {
        // Every byte value at every position of buffers of 0 ..= 33 bytes (4 words + a tail).
        assert!(!has_tabs_or_newline(b""));
        for len in 1..=33usize {
            let clean = vec![b'a'; len];
            assert!(!has_tabs_or_newline(&clean));
            for pos in 0..len {
                for c in 0..=255u8 {
                    let mut input = clean.clone();
                    input[pos] = c;
                    let want = input.iter().any(|&b| is_ascii_tab_or_newline(b));
                    assert_eq!(
                        has_tabs_or_newline(&input),
                        want,
                        "len {len} pos {pos} byte {c:#04x}"
                    );
                }
            }
        }
        // Seeded buffers of mixed bytes, with the 3 bytes and their neighbours (8, 11, 12, 14).
        let mut rng = Rng(0x7AB5_0000_0000_0001);
        let pool = [
            b'\t', b'\n', b'\r', 8, 11, 12, 14, 0, b'a', 0x89, 0x8A, 0x8D, 0xFF,
        ];
        for _ in 0..50_000 {
            let len = rng.below(70);
            let input: Vec<u8> = (0..len)
                .map(|_| {
                    if rng.below(8) == 0 {
                        pool[rng.below(pool.len())]
                    } else {
                        rng.below(256) as u8
                    }
                })
                .collect();
            let want = input.iter().any(|&b| is_ascii_tab_or_newline(b));
            assert_eq!(has_tabs_or_newline(&input), want, "{input:?}");
        }
    }

    #[test]
    fn byte_classes_equal_the_url_standard() {
        let host_forbidden = b"\0\t\n\r #/:<>?@[\\]^|";
        for c in 0..=255u8 {
            let host = host_forbidden.contains(&c);
            assert_eq!(is_forbidden_host_code_point(c), host, "{c:#04x}");
            // A forbidden domain code point: a forbidden host code point, a C0 control, '%',
            // or U+007F; here also every byte above (the bytes of non-ASCII text).
            let domain = host || c <= 0x20 || c == b'%' || c >= 0x7F;
            assert_eq!(is_forbidden_domain_code_point(c), domain, "{c:#04x}");
            assert_eq!(
                contains_forbidden_domain_code_point(&[b'a', c, b'b']),
                domain
            );
            let or_upper = u8::from(domain) | if c.is_ascii_uppercase() { 2 } else { 0 };
            assert_eq!(
                contains_forbidden_domain_code_point_or_upper(&[c]),
                or_upper,
                "{c:#04x}"
            );
            assert_eq!(
                is_alnum_plus(c),
                c.is_ascii_alphanumeric() || b"+-.".contains(&c)
            );
            assert_eq!(is_ascii_hex_digit(c), c.is_ascii_hexdigit());
            assert_eq!(is_ascii_digit(c), c.is_ascii_digit());
            assert_eq!(is_c0_control_or_space(c), c <= 0x20);
            assert_eq!(is_ascii_tab_or_newline(c), b"\t\n\r".contains(&c));
            assert_eq!(
                is_lowercase_hex(c),
                c.is_ascii_digit() || (b'a'..=b'f').contains(&c)
            );
            let hex = match c {
                b'0'..=b'9' => u32::from(c - b'0'),
                b'a'..=b'f' => u32::from(c - b'a') + 10,
                b'A'..=b'F' => u32::from(c - b'A') + 10,
                _ => 0,
            };
            assert_eq!(convert_hex_to_binary(c), hex, "{c:#04x}");
            assert_eq!(
                tables::at(&UNHEX_TABLE, c),
                if c.is_ascii_hexdigit() {
                    hex as u8
                } else {
                    0xFF
                }
            );
        }
        assert!(is_ascii(0) && is_ascii(0x7F) && !is_ascii(0x80) && !is_ascii(0x10FFFF));
        assert!(!contains_forbidden_domain_code_point(b"example.com"));
        assert_eq!(
            contains_forbidden_domain_code_point_or_upper(b"Example.COM"),
            2
        );
        assert_eq!(
            contains_forbidden_domain_code_point_or_upper(b"Ex ample"),
            3
        );
        assert_eq!(contains_forbidden_domain_code_point_or_upper(b""), 0);
    }

    #[test]
    fn dot_segments_every_case_form() {
        // Every string of length 1 ..= 6 over the bytes that matter, against the definition.
        let alphabet = b".%2eEx";
        let lower = |s: &[u8]| s.to_ascii_lowercase();
        let mut stack: Vec<Vec<u8>> = vec![Vec::new()];
        while let Some(s) = stack.pop() {
            let l = lower(&s);
            let double = s == b".." || [&b".%2e"[..], b"%2e.", b"%2e%2e"].contains(&l.as_slice());
            assert_eq!(
                is_double_dot_path_segment(&s),
                double,
                "{:?}",
                String::from_utf8_lossy(&s)
            );
            let single = s == b"." || l == b"%2e";
            assert_eq!(
                is_single_dot_path_segment(&s),
                single,
                "{:?}",
                String::from_utf8_lossy(&s)
            );
            if s.len() < 6 {
                for &c in alphabet {
                    let mut t = s.clone();
                    t.push(c);
                    stack.push(t);
                }
            }
        }
        // Bytes that fold to a letter of the target only through `| 0x20` must not match.
        assert!(!is_double_dot_path_segment(b".%2\x45\x00"));
        assert!(!is_double_dot_path_segment(b".%2\xc5"));
        assert!(!is_double_dot_path_segment(b""));
    }

    /// The %XX decoder of the URL Standard ("percent-decode a byte sequence").
    fn decode_reference(input: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < input.len() {
            let c = input[i];
            if c == b'%'
                && i + 2 < input.len()
                && input[i + 1].is_ascii_hexdigit()
                && input[i + 2].is_ascii_hexdigit()
            {
                let v = u8::from_str_radix(std::str::from_utf8(&input[i + 1..i + 3]).unwrap(), 16)
                    .unwrap();
                out.push(v);
                i += 3;
            } else {
                out.push(c);
                i += 1;
            }
        }
        out
    }

    #[test]
    fn percent_decode_equals_the_url_standard_on_seeded_inputs() {
        let mut rng = Rng(0x00C0_FFEE_0000_0042);
        let alphabet = b"%%%02aAfFgG+z \xff";
        for _ in 0..100_000 {
            let len = rng.below(14);
            let s: Vec<u8> = (0..len)
                .map(|_| alphabet[rng.below(alphabet.len())])
                .collect();
            let first = s.iter().position(|&c| c == b'%');
            assert_eq!(percent_decode(&s, first), decode_reference(&s), "{s:?}");
            let form: Vec<u8> = s
                .iter()
                .map(|&c| if c == b'+' { b' ' } else { c })
                .collect();
            assert_eq!(form_urlencoded_decode(&s), decode_reference(&form), "{s:?}");
        }
        // percent_decode starts at first_percent: what is before it is copied as it is.
        assert_eq!(percent_decode(b"%41%42", Some(3)), b"%41B");
        assert_eq!(percent_decode(b"%41", Some(9)), b"%41");
    }

    #[test]
    fn form_urlencoded_decode_cases() {
        assert_eq!(form_urlencoded_decode(b""), b"");
        assert_eq!(form_urlencoded_decode(b"abc"), b"abc");
        assert_eq!(form_urlencoded_decode(b"a+b"), b"a b");
        assert_eq!(form_urlencoded_decode(b"+%2B+"), b" + ");
        assert_eq!(form_urlencoded_decode(b"%zz+%4"), b"%zz %4");
        assert_eq!(form_urlencoded_decode(b"x%e2%82%ACy"), b"x\xe2\x82\xacy");
        assert_eq!(form_urlencoded_decode(b"%"), b"%");
    }
}
