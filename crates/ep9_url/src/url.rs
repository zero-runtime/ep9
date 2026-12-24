// Ported for ep9 from ada-url include/ada/url_base.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/url_base-inl.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/url_aggregator.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/url_aggregator-inl.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/url_aggregator.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/helpers.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/helpers.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The URL type: ada's `url_aggregator`, the href in one buffer and 8 offsets into it
//! (`url_base.h`, `url_base-inl.h`, `url_aggregator.h`, `url_aggregator-inl.h`,
//! `url_aggregator.cpp`; R38 sections 4.2 and 4.3).
//!
//! ```text
//!  Url { buffer: Href                the href, inline up to 126 bytes (href.rs, lever
//!                                    UP-29); invariant I-1: every byte < 0x80
//!        components: UrlComponents   8 x u32, ada's meaning and order (components.rs)
//!        max_len: u32                the length limit the Url was parsed with (ada: a global)
//!        scheme_type, host_type, has_opaque_path }                    168 bytes on 64-bit
//!
//!  read    get_href .. get_hash (ada names, bytes) --> href(), protocol() .. hash() (&str)
//!          has_credentials, has_hostname, has_port, ... ; validate, to_diagram, Display
//!  edit    update_base_*, append_base_*, clear_*, set_scheme*, copy_scheme, parse_port,
//!          consume_prepared_path, ... : each takes the Flow of its parse or setter call
//!  offset  shift / moved / offset_of / offsets_of: the only code that writes a computed
//!          offset (P-1)
//! ```
//!
//! **Rule P-1, the offset shift.** ada keeps the length change of an edit as a `uint32_t` that
//! wraps when the new text is shorter, and adds it to the later offsets ("unsigned arithmetic
//! has well-defined overflows", `url_aggregator.cpp:152, 177, 198`). Here a change is an `i64`
//! (`new_len - old_len`), and [`shift`] adds it: it skips [`OMITTED`], and a result outside
//! `0 ..= max_offset` sets [`Flow::too_long`] (rule P-3). No other code adds to or subtracts
//! from a component offset, and no offset code uses the saturating or wrapping operations
//! (`tests/guards.rs` reads this file). A read of `offset + k` is done on `usize` or `u64`, so
//! it cannot wrap.
//!
//! **Rule P-3, the length limit.** The limit of ada's global `get_max_input_length()` is the
//! `max_len` of this `Url` (DL URL-CRATE, D-15): `needs_rollback_snapshot` reads it. Every
//! write of a buffer length into an offset goes through [`offset_of`] (the fast paths: through
//! [`offsets_of`], one check of the largest position of a hit). [`MAX_OFFSET`] is the hard
//! bound: [`OMITTED`] (`u32::MAX`) marks a missing part, so an offset stops one below it. A
//! parse that sets `too_long` ends as `Err` (U1c); a setter restores its snapshot (U3).
//!
//! A shift that fails leaves its offset where it was, so a break can leave the offsets of an
//! edit moved in part (a later one behind an earlier one). Two sub-rules keep them from being
//! read in that state:
//!
//! ```text
//!  a broken flow     every edit that changes the buffer or an offset returns at once
//!                    (add_authority_slashes_if_needed returns false), so neither changes
//!                    between the break and the end of the parse or setter
//!  insert, then read an edit whose next buffer change reads the offsets that its insert
//!                    moves checks every move first (Flow::fits): the "/." of
//!                    update_base_pathname, the "//" of add_authority_slashes_if_needed (its
//!                    6 callers stop on false); when one does not fit, the URL stays as it was
//! ```
//!
//! ada has neither: it checks no offset inside an edit (its `uint32_t` offsets wrap past
//! 4 GiB), and compares `buffer.size()` with `get_max_input_length()` only at the end of a
//! setter (then restores its snapshot) and at the exits of the parser. Those checks of
//! `max_len` port 1:1 (U1c, U3); `max_offset` is the extra bound of the `u32` offsets.
//!
//! The C++ forms and their Rust forms (R38 section 4.3):
//!
//! ```text
//!  url_base (virtual base of 2 types)        folded into Url: there is one URL type
//!  is_valid (a flag in the URL)              no flag: a parse fails with Err; parse_port
//!                                            returns Result (rule P-2)
//!  friend parser / url_pattern               pub(crate)
//!  buffer.insert / erase / replace / memmove replace_range (copy_within, copy_from_slice)
//!                                            and drain through insert_at, erase_range,
//!                                            replace_and_resize (positions past the end are
//!                                            clamped: no panic)
//!  buffer[i] at i == size() (the NUL)        byte(i) gives 0 at and past the end
//!  ADA_ASSERT_TRUE(validate()) (ada's debug  debug_assert!(flow.too_long || validate()): a
//!  builds: ADA_DEVELOPMENT_CHECKS)           broken flow skips it, its result is discarded
//!  std::from_chars into a uint16_t           a hand parse of the digits (parse_port)
//!  helpers::overlaps (an input inside the    cannot happen: &mut self and &[u8] do not alias
//!  buffer)
//! ```
//!
//! Phases (R38 section 3, `PORT.md`):
//!
//! - U1b (here): the struct and `url_base`; everything of `url_aggregator.h` and
//!   `url_aggregator-inl.h` but the setter declarations; of `url_aggregator.cpp`:
//!   `apply_shifted_non_scheme_offsets` (:26-38), `parse_scheme_with_colon` (:43-147),
//!   `copy_scheme` (:149-168), `set_scheme_from_view_with_colon` (:170-192), `set_scheme`
//!   (:194-214), `needs_rollback_snapshot` (:216-221), `parse_path` (:406-445), the getters
//!   (:922-1022), `to_string` (:1024-1115), `has_valid_domain` (:1117-1129), `to_diagram`
//!   (:1385-1540), `delete_dash_dot` (:1542-1556), `consume_prepared_path` (:1558-1731); and
//!   `strip_trailing_spaces_from_opaque_path` of `helpers.cpp` (:1029-1041, declared at
//!   `helpers.h:151-152`).
//! - U1b, `host.rs`: `parse_host`, `parse_ipv4`, `parse_ipv6`, `parse_opaque_host`
//!   (`url_aggregator.cpp:547-683, 1131-1383`).
//! - U3, `setters.rs`: the 10 setters, `set_host_or_hostname` and `get_origin`
//!   (`url_aggregator.cpp:223-404, 447-545, 685-920`).

use core::fmt;
use std::borrow::Cow;

use crate::character_sets;
use crate::checkers;
use crate::components::{OMITTED, UrlComponents};
use crate::error::ParseError;
use crate::helpers;
use crate::href::Href;
use crate::scheme::{self, SchemeType};
use crate::unicode;

/// The largest value of a component offset (R38 rule P-3): [`OMITTED`] (`u32::MAX`) marks a
/// missing port, search or hash, so an offset stops one below it.
pub(crate) const MAX_OFFSET: u32 = OMITTED - 1;

/// The state that the buffer edits of one parse, or of one setter call, share (R38 rules P-1
/// and P-3). ada has no such value: its offsets wrap at 4 GiB.
#[derive(Debug)]
pub(crate) struct Flow {
    /// An offset left `0 ..= max_offset` (an href past 4 GiB, or a port bug). The parse ends as
    /// `Err` (U1c), a setter restores its snapshot (U3); until then every edit returns at once,
    /// so the offsets are not used.
    pub(crate) too_long: bool,
    /// The hard bound of an offset: [`MAX_OFFSET`], or a small bound in the unit tests (no test
    /// input can reach 4 GiB).
    max_offset: u32,
}

impl Flow {
    /// A flow with the bound [`MAX_OFFSET`].
    pub(crate) const fn new() -> Flow {
        Flow {
            too_long: false,
            max_offset: MAX_OFFSET,
        }
    }

    /// A flow with a small hard bound, for the tests of rule P-3.
    #[cfg(test)]
    pub(crate) const fn with_max_offset(max_offset: u32) -> Flow {
        Flow {
            too_long: false,
            max_offset,
        }
    }

    /// A new flow with the bound of this one. The fast entries of the parser (`fast.rs`,
    /// phase U5a) run on it: an offset past the bound there declines the fast path, and the
    /// general parser runs on this flow, which is not broken.
    pub(crate) const fn same_bound(&self) -> Flow {
        Flow {
            too_long: false,
            max_offset: self.max_offset,
        }
    }

    /// Whether every offset of `offsets` can move by `delta` (rule P-3). An edit that inserts
    /// bytes and then reads the offsets the insert moves asks this before the insert: when an
    /// offset cannot move, `too_long` is set and the edit returns with the URL as it was, so no
    /// later buffer change of the edit reads offsets that moved only in part.
    pub(crate) fn fits(&mut self, offsets: &[u32], delta: i64) -> bool {
        let max_offset = self.max_offset;
        let fits = offsets
            .iter()
            .all(|&offset| checked_move(offset, delta, max_offset).is_some());
        if !fits {
            self.too_long = true;
        }
        fits
    }

    /// Whether a setter that writes `input_len` bytes of input into a URL of `buffer_len` bytes
    /// can move an offset past the hard bound (R38 rule P-3): ada's growth bound of
    /// `needs_rollback_snapshot` (3 bytes per input byte for percent-encoding, 16 delimiter
    /// bytes; `url_aggregator.cpp:216-221`) against `max_offset` instead of the length limit.
    /// A setter takes its snapshot when this is true too, so a broken flow always has one to
    /// restore. The sum is a `u128`, so it cannot wrap.
    pub(crate) fn may_pass(&self, buffer_len: usize, input_len: usize) -> bool {
        buffer_len as u128 + input_len as u128 * 3 + 16 > u128::from(self.max_offset)
    }
}

/// `offset + delta` when the result is in `0 ..= max_offset`, else `None`. [`OMITTED`] stays
/// [`OMITTED`].
fn checked_move(offset: u32, delta: i64, max_offset: u32) -> Option<u32> {
    if offset == OMITTED {
        return Some(OMITTED);
    }
    i64::from(offset)
        .checked_add(delta)
        .and_then(|t| u32::try_from(t).ok())
        .filter(|&t| t <= max_offset)
}

/// `offset + delta`, the one form of an offset change (R38 rule P-1). [`OMITTED`] stays
/// [`OMITTED`]. A result outside `0 ..= max_offset` sets `flow.too_long` and gives `offset`
/// back unchanged.
pub(crate) fn moved(offset: u32, delta: i64, flow: &mut Flow) -> u32 {
    checked_move(offset, delta, flow.max_offset).unwrap_or_else(|| {
        flow.too_long = true;
        offset
    })
}

/// Adds `delta` to the offset `offset` in place: the shift helper of R38 rule P-1 (`moved`).
pub(crate) fn shift(offset: &mut u32, delta: i64, flow: &mut Flow) {
    *offset = moved(*offset, delta, flow);
}

/// `positions` (each a buffer position, none [`OMITTED`], in order: each at most the next) as
/// offsets, with one rule P-3 check: [`offset_of`] of the last, which is the largest (a position
/// past `max_offset` sets `flow.too_long`), then each position as a `u32` (exact when the check
/// passed: each is at most the last). A broken flow (now or before the call) gives the values
/// of one `u32::try_from` per position, with the bound for a position past `u32::MAX`; the
/// caller does not use them. The fast paths (`fast.rs`) write their offsets with it (lever
/// UP-15: ada stores `static_cast<uint32_t>` values with no check, `parser.cpp:1584-1604`; the
/// port keeps its one check).
#[inline(always)]
pub(crate) fn offsets_of<const N: usize>(positions: [usize; N], flow: &mut Flow) -> [u32; N] {
    debug_assert!(positions.is_sorted(), "offsets_of takes positions in order");
    let Some(&last) = positions.last() else {
        return [0; N];
    };
    let bound = offset_of(last, flow);
    if flow.too_long {
        return positions.map(|p| u32::try_from(p).unwrap_or(bound));
    }
    // Each position is at most last <= max_offset <= u32::MAX: the cast is exact.
    positions.map(|p| p as u32)
}

/// A buffer length as an offset (R38 rule P-3): a length above `max_offset` sets
/// `flow.too_long` (ada's `uint32_t(buffer.size())` drops the high bits).
pub(crate) fn offset_of(len: usize, flow: &mut Flow) -> u32 {
    match u32::try_from(len) {
        Ok(v) if v <= flow.max_offset => v,
        _ => {
            flow.too_long = true;
            flow.max_offset
        }
    }
}

/// A length as an `i64`: a `Vec` holds at most `isize::MAX` bytes, so it fits.
fn len_i64(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// The change of an edit that puts `new_len` bytes where `old_len` were: ada's
/// `input_size - current_length`, as an `i64` (rule P-1).
fn delta(new_len: usize, old_len: usize) -> i64 {
    len_i64(new_len) - len_i64(old_len)
}

/// An offset as a buffer index (a `u32` fits in the `usize` of every ep9 target).
pub(crate) const fn ix(offset: u32) -> usize {
    offset as usize
}

/// `offset + k` as a buffer index, with no overflow (the sum is a `u64`; `usize::MAX`, past
/// every buffer, when it does not fit).
fn ix_add(offset: u32, k: u32) -> usize {
    usize::try_from(u64::from(offset) + u64::from(k)).unwrap_or(usize::MAX)
}

/// `end - start` of 2 offsets as an `i64`: exact, never wraps (ada: a `uint32_t` difference).
fn span(start: u32, end: u32) -> i64 {
    i64::from(end) - i64::from(start)
}

/// Room for a `buffer` of `capacity` bytes when the target can give it; else no change. The
/// parser's size is a hint that changes no result, and it can pass what the href needs: up to
/// twice the input. On a 32-bit target (wasm32) a `Vec` holds at most `isize::MAX` bytes, and
/// the hint for an input of 1 GiB or more is 2 GiB, so `Vec::reserve` would panic there for an
/// input whose href fits. `try_reserve` skips such a size (and an allocation that fails); the
/// buffer then grows as the parse appends.
///
/// The href is an [`Href`] (lever UP-29): inline, a hint up to 252 bytes changes nothing and a
/// larger one moves the bytes to a block of that size now ([`Href::reserve_hint`]).
fn reserve_hint(buffer: &mut Href, capacity: usize) {
    buffer.reserve_hint(capacity);
}

/// Puts `first` and then `second` in place of `buffer[start..end]`: ada's `std::string::insert`
/// and `replace`. Positions past the end are clamped, and an `end` before `start` replaces
/// nothing. With nothing after `end` (the parser's edits: it writes the href from left to
/// right), it truncates and appends, inline; else [`replace_inside`] moves the tail once.
/// `Vec::splice` with a slice iterator fills its gap one byte at a time in its drop. An empty
/// part is not copied (a `memcpy` of 0 bytes is still a call).
#[inline]
fn replace_range(buffer: &mut Href, start: usize, end: usize, first: &[u8], second: &[u8]) {
    let len = buffer.len();
    let end = end.min(len);
    let start = start.min(end);
    if end == len {
        buffer.truncate(start);
        buffer.extend_from_slice(first);
        if !second.is_empty() {
            buffer.extend_from_slice(second);
        }
        return;
    }
    replace_inside(buffer, start, end, first, second);
}

/// [`replace_range`] with bytes after `end` (`start <= end < len`): one move of the tail with
/// `copy_within` (a `memmove`), then the new bytes with `copy_from_slice` (a `memcpy`).
#[inline(never)]
fn replace_inside(buffer: &mut Href, start: usize, end: usize, first: &[u8], second: &[u8]) {
    let len = buffer.len();
    let mid = first.len() + second.len();
    let old_mid = end - start;
    if mid > old_mid {
        let grow = mid - old_mid;
        buffer.resize(len + grow, 0);
        buffer.copy_within(end..len, end + grow);
    } else if mid < old_mid {
        let cut = old_mid - mid;
        buffer.copy_within(end..len, end - cut);
        buffer.truncate(len - cut);
    }
    let at = start + first.len();
    if let Some(dst) = buffer.get_mut(start..at) {
        dst.copy_from_slice(first);
    }
    if !second.is_empty()
        && let Some(dst) = buffer.get_mut(at..start + mid)
    {
        dst.copy_from_slice(second);
    }
}

/// `:` and the decimal digits of `port`, written at the end of `out` (a `u32` has at most 10
/// digits): ada's `helpers::concat(":", std::to_string(port))` with no heap block.
fn colon_and_digits(port: u32, out: &mut [u8; 11]) -> &[u8] {
    let mut at = out.len();
    let mut rest = port;
    loop {
        at -= 1;
        if let Some(b) = out.get_mut(at) {
            *b = b'0' + (rest % 10) as u8;
        }
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    at -= 1;
    if let Some(b) = out.get_mut(at) {
        *b = b':';
    }
    out.get(at..).unwrap_or_default()
}

/// A slice of the ASCII href as `&str` (invariant I-1; `from_utf8` is one ASCII pass).
fn ascii(bytes: &[u8]) -> &str {
    debug_assert!(bytes.is_ascii(), "invariant I-1: the href is ASCII");
    core::str::from_utf8(bytes).unwrap_or_default()
}

/// The type of a URL's host: ada `url_host_type` (`include/ada/url_base.h:24-31`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(crate) enum HostType {
    /// A domain, an opaque host, or no host (ada `DEFAULT`).
    #[default]
    Default = 0,
    /// An IPv4 address (ada `IPV4`).
    Ipv4 = 1,
    /// An IPv6 address (ada `IPV6`).
    Ipv6 = 2,
}

/// A parsed URL: ada's `url_aggregator` (`include/ada/url_aggregator.h:47-461`) with the
/// fields of its base `url_base` (`include/ada/url_base.h:49-146`). The href is one ASCII
/// buffer; [`UrlComponents`] holds the 8 offsets of its parts (R38 section 4.2).
///
/// ```text
///  https://user:pass@example.com:1234/foo/bar?baz#quux
///        |     |    |          | ^^^^|       |   |
///        |     |    |          | |   |       |   `- hash_start
///        |     |    |          | |   |       `----- search_start
///        |     |    |          | |   `------------- pathname_start
///        |     |    |          | `----------------- port (the number)
///        |     |    |          `------------------- host_end
///        |     |    `------------------------------ host_start (at the '@' with credentials)
///        |     `----------------------------------- username_end
///        `----------------------------------------- protocol_end (after ':')
/// ```
///
/// The getters are views of the buffer: no getter allocates. A `Url` is always a URL that
/// parsed (ada's `is_valid` flag is not here: a failed parse is an `Err`).
#[derive(Clone, PartialEq, Eq)]
pub struct Url {
    /// The href (ada `buffer`, `url_aggregator.h:345`): inline up to 126 bytes, else on the
    /// heap (lever UP-29, `href.rs`). Invariant I-1: every byte is below 0x80.
    pub(crate) buffer: Href,
    /// The 8 offsets (ada `components`, `url_aggregator.h:344`).
    pub(crate) components: UrlComponents,
    /// The length limit this `Url` was parsed with: ada's global `get_max_input_length()`
    /// (R38 D-15). The setters read it.
    pub(crate) max_len: u32,
    /// The scheme type (ada `url_base::type`, `url_base.h:70`).
    pub(crate) scheme_type: SchemeType,
    /// The host type (ada `url_base::host_type`, `url_base.h:64`).
    pub(crate) host_type: HostType,
    /// Whether the path is opaque, as in `mailto:x` (ada `url_base::has_opaque_path`,
    /// `url_base.h:59`).
    pub(crate) has_opaque_path: bool,
}

// The struct and url_base.
impl Url {
    /// An empty URL with the length limit `max_len`: ada's `url_aggregator()`
    /// (`url_aggregator.h:48`, the initial values of `url_base.h:53-70`). The parser (U1c)
    /// fills it.
    pub(crate) fn new(max_len: u32) -> Url {
        Url {
            buffer: Href::new(),
            components: UrlComponents::default(),
            max_len,
            scheme_type: SchemeType::NotSpecial,
            host_type: HostType::Default,
            has_opaque_path: false,
        }
    }

    /// Whether the scheme is special: ada `url_base::is_special` (`url_base-inl.h:20-23`).
    pub(crate) fn is_special(&self) -> bool {
        self.scheme_type != SchemeType::NotSpecial
    }

    /// The default port of the scheme, 0 for none: ada `url_base::get_special_port`
    /// (`url_base-inl.h:25-27`).
    pub(crate) fn get_special_port(&self) -> u16 {
        scheme::get_special_port_of_type(self.scheme_type)
    }

    /// The default port of the scheme, 0 for none: ada `url_base::scheme_default_port`
    /// (`url_base-inl.h:29-32`; the same value as [`Url::get_special_port`]).
    pub(crate) fn scheme_default_port(&self) -> u16 {
        scheme::get_special_port_of_type(self.scheme_type)
    }

    /// The byte at `i`, or 0 at and past the end: ada reads `buffer[i]`, where `i ==
    /// size()` is the NUL of the `std::string`.
    fn byte(&self, i: usize) -> u8 {
        self.buffer.get(i).copied().unwrap_or(0)
    }

    /// Inserts `bytes` at `at` (clamped to the end): ada `buffer.insert(at, bytes)`.
    pub(crate) fn insert_at(&mut self, at: usize, bytes: &[u8]) {
        replace_range(&mut self.buffer, at, at, bytes, &[]);
    }

    /// Inserts the byte `first` and then `rest` at `at` (clamped to the end), with one move of
    /// the tail: ada's `buffer.insert(at, rest.size() + 1, first)` and `memmove`.
    fn insert_byte_and(&mut self, at: usize, first: u8, rest: &[u8]) {
        replace_range(&mut self.buffer, at, at, &[first], rest);
    }

    /// Erases the bytes `start..end`: ada `buffer.erase(start, end - start)`. Positions past
    /// the end are clamped, and an `end` before `start` erases nothing.
    fn erase_range(&mut self, start: usize, end: usize) {
        let end = end.min(self.buffer.len());
        let start = start.min(end);
        self.buffer.erase(start, end);
    }
}

// The getters (ada names, bytes).
impl Url {
    /// The href: ada `get_href` (`url_aggregator-inl.h:852-856`).
    pub(crate) fn get_href(&self) -> &[u8] {
        &self.buffer
    }

    /// The length of the href: ada `get_href_size` (`url_aggregator-inl.h:858-860`).
    pub(crate) fn get_href_size(&self) -> usize {
        self.buffer.len()
    }

    /// The end of the pathname: the search start, else the hash start, else the end of the
    /// buffer (ada's `ending_index` in `get_pathname`, `get_pathname_length`,
    /// `append_base_pathname` and `clear_pathname`). ada takes `uint32_t(buffer.size())`;
    /// here the length is not cut.
    fn pathname_end(&self) -> usize {
        let c = &self.components;
        if c.search_start != OMITTED {
            ix(c.search_start)
        } else if c.hash_start != OMITTED {
            ix(c.hash_start)
        } else {
            self.buffer.len()
        }
    }

    /// The username: ada `get_username` (`url_aggregator.cpp:922-930`).
    pub(crate) fn get_username(&self) -> &[u8] {
        if self.has_non_empty_username() {
            let c = &self.components;
            return helpers::substring(&self.buffer, ix_add(c.protocol_end, 2), ix(c.username_end));
        }
        b""
    }

    /// The password: ada `get_password` (`url_aggregator.cpp:932-940`).
    pub(crate) fn get_password(&self) -> &[u8] {
        if self.has_non_empty_password() {
            let c = &self.components;
            return helpers::substring(&self.buffer, ix_add(c.username_end, 1), ix(c.host_start));
        }
        b""
    }

    /// The port digits, empty with no port: ada `get_port` (`url_aggregator.cpp:942-950`).
    pub(crate) fn get_port(&self) -> &[u8] {
        let c = &self.components;
        if c.port == OMITTED {
            return b"";
        }
        helpers::substring(&self.buffer, ix_add(c.host_end, 1), ix(c.pathname_start))
    }

    /// `#` and the fragment, empty when the fragment is null or empty: ada `get_hash`
    /// (`url_aggregator.cpp:952-964`).
    pub(crate) fn get_hash(&self) -> &[u8] {
        let hash_start = self.components.hash_start;
        if hash_start == OMITTED {
            return b"";
        }
        if self
            .buffer
            .len()
            .checked_sub(ix(hash_start))
            .is_none_or(|n| n <= 1)
        {
            return b"";
        }
        helpers::substring_from(&self.buffer, ix(hash_start))
    }

    /// The host and the port (`host:port`): ada `get_host` (`url_aggregator.cpp:966-983`).
    pub(crate) fn get_host(&self) -> &[u8] {
        let c = &self.components;
        let mut start = ix(c.host_start);
        if c.host_end > c.host_start && self.byte(ix(c.host_start)) == b'@' {
            start += 1;
        }
        // With an empty host, the bytes between host_end and pathname_start can be "/.".
        if start == ix(c.host_end) {
            return b"";
        }
        helpers::substring(&self.buffer, start, ix(c.pathname_start))
    }

    /// The host without the port: ada `get_hostname` (`url_aggregator.cpp:985-998`).
    pub(crate) fn get_hostname(&self) -> &[u8] {
        let c = &self.components;
        let mut start = ix(c.host_start);
        // host_start is at the '@' when there are credentials.
        if c.host_end > c.host_start && self.byte(ix(c.host_start)) == b'@' {
            start += 1;
        }
        helpers::substring(&self.buffer, start, ix(c.host_end))
    }

    /// `?` and the query, empty when the query is null or empty: ada `get_search`
    /// (`url_aggregator.cpp:1000-1016`).
    pub(crate) fn get_search(&self) -> &[u8] {
        let c = &self.components;
        if c.search_start == OMITTED {
            return b"";
        }
        let ending_index = if c.hash_start != OMITTED {
            ix(c.hash_start)
        } else {
            self.buffer.len()
        };
        if ending_index
            .checked_sub(ix(c.search_start))
            .is_none_or(|n| n <= 1)
        {
            return b"";
        }
        helpers::substring(&self.buffer, ix(c.search_start), ending_index)
    }

    /// The scheme and its `:`: ada `get_protocol` (`url_aggregator.cpp:1018-1022`).
    pub(crate) fn get_protocol(&self) -> &[u8] {
        helpers::substring(&self.buffer, 0, ix(self.components.protocol_end))
    }

    /// The pathname: ada `get_pathname` (`url_aggregator-inl.h:1101-1114`).
    pub(crate) fn get_pathname(&self) -> &[u8] {
        helpers::substring(
            &self.buffer,
            ix(self.components.pathname_start),
            self.pathname_end(),
        )
    }

    /// The length of the pathname: ada `get_pathname_length` (`url_aggregator-inl.h:159-169`).
    pub(crate) fn get_pathname_length(&self) -> u32 {
        u32::try_from(self.get_pathname().len()).unwrap_or(u32::MAX)
    }

    /// The port number, or [`OMITTED`]: ada `retrieve_base_port`
    /// (`url_aggregator-inl.h:594-597`).
    pub(crate) fn retrieve_base_port(&self) -> u32 {
        self.components.port
    }
}

// The has_* tests.
impl Url {
    /// Whether the href has `//` after the scheme: ada `has_authority`
    /// (`url_aggregator-inl.h:739-747`).
    pub(crate) fn has_authority(&self) -> bool {
        let c = &self.components;
        u64::from(c.protocol_end) + 2 <= u64::from(c.host_start)
            && self.byte(ix(c.protocol_end)) == b'/'
            && self.byte(ix_add(c.protocol_end, 1)) == b'/'
    }

    /// Whether the path is guarded by `/.` (a URL with no host whose path starts with `//`):
    /// ada `has_dash_dot` (`url_aggregator-inl.h:820-850`). ada's development-check block
    /// (`:825-842`) is not ported: [`Url::validate`] checks the same form.
    pub(crate) fn has_dash_dot(&self) -> bool {
        let c = &self.components;
        u64::from(c.pathname_start) == u64::from(c.host_end) + 2
            && !self.has_opaque_path
            && self.byte(ix(c.host_end)) == b'/'
            && self.byte(ix_add(c.host_end, 1)) == b'.'
    }

    /// Whether the URL cannot have a username, a password or a port (its host is null or
    /// empty, or its scheme is `file`): ada `cannot_have_credentials_or_port`
    /// (`url_aggregator-inl.h:728-732`).
    pub(crate) fn cannot_have_credentials_or_port(&self) -> bool {
        self.scheme_type == SchemeType::File
            || self.components.host_start == self.components.host_end
    }

    /// Whether the buffer ends at the start of an empty path (no search and no hash): ada
    /// `is_at_path` (`url_aggregator-inl.h:171-174`).
    pub(crate) fn is_at_path(&self) -> bool {
        self.buffer.len() == ix(self.components.pathname_start)
    }

    /// Whether a snapshot is needed to undo a setter at the length limit: the buffer grows by
    /// at most 3 bytes per input byte (percent-encoding) and 16 delimiter bytes. ada
    /// `needs_rollback_snapshot` (`url_aggregator.cpp:216-221`), with `self.max_len` for
    /// ada's global limit (rule P-3). The sum is a `u128`, so it cannot wrap.
    pub(crate) fn needs_rollback_snapshot(&self, input_len: usize) -> bool {
        self.buffer.len() as u128 + input_len as u128 * 3 + 16 > u128::from(self.max_len)
    }
}

// Rule P-2 and the port: the port parser.
impl Url {
    /// Parses the port digits at the start of `view` and sets or clears the port; returns the
    /// number of digits. ada `parse_port(std::string_view, bool)` (`url_aggregator-inl.h:
    /// 862-899`); ada's one-argument overload (`url_aggregator.h:356-358`) is
    /// `check_trailing_content = false`.
    ///
    /// ada writes `is_valid = false` and returns 0 (or the digit count); here that is `Err`
    /// (rule P-2), and the URL is not changed. The digits are read as `std::from_chars` into
    /// a `uint16_t` reads them: no sign, no space; above 65535 is out of range. With no digit
    /// the port is cleared. With `check_trailing_content`, the byte after the digits must be
    /// the end, `/`, `?`, or `\` in a special URL. A scheme's default port clears the port.
    pub(crate) fn parse_port(
        &mut self,
        view: &[u8],
        check_trailing_content: bool,
        flow: &mut Flow,
    ) -> Result<usize, ParseError> {
        if view.first() == Some(&b'-') {
            // P-2: ada `is_valid = false; return 0;` (url_aggregator-inl.h:867-868).
            return Err(ParseError::Invalid);
        }
        let consumed = view.iter().take_while(|c| c.is_ascii_digit()).count();
        let mut parsed_port: u32 = 0;
        for &c in view.get(..consumed).unwrap_or_default() {
            parsed_port = parsed_port * 10 + u32::from(c - b'0');
            if parsed_port > 0xFFFF {
                // P-2: std::errc::result_out_of_range; ada `is_valid = false; return 0;`
                // (url_aggregator-inl.h:874-875).
                return Err(ParseError::Invalid);
            }
        }
        // std::errc() needs one digit or more; else invalid_argument, and the port stays 0.
        let parsed = consumed > 0;
        if check_trailing_content {
            let next = view.get(consumed).copied();
            let trailing_ok = next.is_none()
                || next == Some(b'/')
                || next == Some(b'?')
                || (self.is_special() && next == Some(b'\\'));
            if !trailing_ok {
                // P-2: ada `is_valid &= ...` (url_aggregator-inl.h:881-883), then no change
                // and `return consumed`; every caller stops on is_valid == false.
                return Err(ParseError::Invalid);
            }
        }
        // A default port of 0 (a scheme with none) allows the port 0.
        let default_port = u32::from(self.scheme_default_port());
        let is_port_valid = (default_port == 0 && parsed_port == 0) || default_port != parsed_port;
        if parsed && is_port_valid {
            self.update_base_port(parsed_port, flow);
        } else {
            self.clear_port_in(flow);
        }
        Ok(consumed)
    }
}

// The buffer edits (url_aggregator-inl.h). Each one takes the flow of its parse or setter.
impl Url {
    /// Adds `delta` to every offset after the scheme: ada `apply_shifted_non_scheme_offsets`
    /// (`url_aggregator.cpp:26-38`).
    fn apply_shifted_non_scheme_offsets(&mut self, delta: i64, flow: &mut Flow) {
        let c = &mut self.components;
        shift(&mut c.username_end, delta, flow);
        shift(&mut c.host_start, delta, flow);
        shift(&mut c.host_end, delta, flow);
        shift(&mut c.pathname_start, delta, flow);
        shift(&mut c.search_start, delta, flow);
        shift(&mut c.hash_start, delta, flow);
    }

    /// Adds `delta` to `host_end` and the offsets after it: the tail of most host and
    /// credential edits in ada.
    fn shift_from_host_end(&mut self, delta: i64, flow: &mut Flow) {
        let c = &mut self.components;
        shift(&mut c.host_end, delta, flow);
        shift(&mut c.pathname_start, delta, flow);
        shift(&mut c.search_start, delta, flow);
        shift(&mut c.hash_start, delta, flow);
    }

    /// Adds `delta` to `pathname_start` and the offsets after it.
    pub(crate) fn shift_from_pathname(&mut self, delta: i64, flow: &mut Flow) {
        let c = &mut self.components;
        shift(&mut c.pathname_start, delta, flow);
        shift(&mut c.search_start, delta, flow);
        shift(&mut c.hash_start, delta, flow);
    }

    /// Adds `delta` to `search_start` and `hash_start` (each skipped when omitted).
    fn shift_from_search(&mut self, delta: i64, flow: &mut Flow) {
        let c = &mut self.components;
        shift(&mut c.search_start, delta, flow);
        shift(&mut c.hash_start, delta, flow);
    }

    /// Puts `input` in place of the bytes `start..end` and returns the length change: ada
    /// `replace_and_resize` (`url_aggregator-inl.h:108-129`). ada's 4 branches (insert,
    /// overwrite, shrink, grow) are one [`replace_range`] here; the change is an `i64` (rule
    /// P-1). Positions past the end are clamped (ada's callers give `start <= end <= size()`).
    pub(crate) fn replace_and_resize(&mut self, start: usize, end: usize, input: &[u8]) -> i64 {
        debug_assert!(
            start <= end && end <= self.buffer.len(),
            "replace_and_resize: {start}..{end} in {}",
            self.buffer.len()
        );
        let end = end.min(self.buffer.len());
        let start = start.min(end);
        replace_range(&mut self.buffer, start, end, input, &[]);
        delta(input.len(), end - start)
    }

    /// Copies the credentials of a base URL (`base_buffer` and its offsets `base`) into this
    /// URL, after its scheme: ada `update_base_authority` (`url_aggregator-inl.h:26-83`). The
    /// parser calls it right after `copy_scheme`, when `host_start == protocol_end`.
    pub(crate) fn update_base_authority(
        &mut self,
        base_buffer: &[u8],
        base: &UrlComponents,
        flow: &mut Flow,
    ) {
        if flow.too_long {
            return;
        }
        let mut input = helpers::substring(base_buffer, ix(base.protocol_end), ix(base.host_start));
        let input_starts_with_dash = input.starts_with(b"//");
        let protocol_end = self.components.protocol_end;
        let host_start = self.components.host_start;
        let mut diff = span(protocol_end, host_start);

        self.erase_range(ix(protocol_end), ix(host_start));
        self.components.username_end = protocol_end;

        if input_starts_with_dash {
            input = input.get(2..).unwrap_or_default();
            diff += 2; // add "//"
            self.insert_at(ix(protocol_end), b"//");
            shift(&mut self.components.username_end, 2, flow);
        }

        // Both a username and a password when there is a ':' ("user:pass").
        if let Some(password_delimiter) = input.iter().position(|&c| c == b':') {
            let username = input.get(..password_delimiter).unwrap_or_default();
            let password = input.get(password_delimiter + 1..).unwrap_or_default();

            self.insert_at(ix(moved(protocol_end, diff, flow)), username);
            diff += len_i64(username.len());
            let at = moved(protocol_end, diff, flow);
            self.insert_at(ix(at), b":");
            self.components.username_end = at;
            self.insert_at(ix_add(at, 1), password);
            diff += len_i64(password.len()) + 1;
        } else if !input.is_empty() {
            // Only a username.
            self.insert_at(ix(moved(protocol_end, diff, flow)), input);
            self.components.username_end = moved(protocol_end, diff + len_i64(input.len()), flow);
            diff += len_i64(input.len());
        }

        shift(&mut self.components.host_start, diff, flow);

        if self.buffer.len() > ix(base.host_start) && self.byte(ix(base.host_start)) != b'@' {
            self.insert_at(ix(self.components.host_start), b"@");
            diff += 1;
        }
        self.shift_from_host_end(diff, flow);
    }

    /// Replaces the fragment with `input`, percent-encoded with the fragment set: ada
    /// `update_unencoded_base_hash` (`url_aggregator-inl.h:85-106`).
    pub(crate) fn update_unencoded_base_hash(&mut self, input: &[u8], flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        if self.components.hash_start != OMITTED {
            self.buffer.truncate(ix(self.components.hash_start));
        }
        self.components.hash_start = offset_of(self.buffer.len(), flow);
        self.buffer.push(b'#');
        unicode::percent_encode_append(
            input,
            &character_sets::FRAGMENT_PERCENT_ENCODE,
            &mut self.buffer,
        );
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Replaces the host with `input` (adds `//` when there is no authority, keeps the `@` of
    /// the credentials): ada `update_base_hostname` (`url_aggregator-inl.h:131-157`).
    ///
    /// When the empty host is the end of the buffer (the parser, which writes the href from left
    /// to right; step S4), the host is appended, and each offset is a length of the buffer.
    pub(crate) fn update_base_hostname(&mut self, input: &[u8], flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if !flow.too_long && ix(self.components.host_start) == self.buffer.len() {
            self.append_hostname(input, flow);
            debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
            return;
        }
        // Needed for a URL like `foo://`.
        if !self.add_authority_slashes_if_needed(flow) {
            return;
        }

        let c = self.components;
        let has_credentials = u64::from(c.protocol_end) + 2 < u64::from(c.host_start);
        let mut new_difference = self.replace_and_resize(ix(c.host_start), ix(c.host_end), input);

        if has_credentials {
            self.insert_at(ix(c.host_start), b"@");
            new_difference += 1;
        }
        self.shift_from_host_end(new_difference, flow);
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// [`Url::update_base_hostname`] for a host that starts at the end of the buffer: so the host,
    /// the port and the path are empty, and there is no query and no fragment (each comes after
    /// the host start, and a `?` or a `#` takes a byte). Before it is the scheme alone (then the
    /// `//` goes in), the scheme and the `//`, or the credentials (then the `@` goes in).
    fn append_hostname(&mut self, input: &[u8], flow: &mut Flow) {
        let c = self.components;
        if c.host_start == c.protocol_end {
            self.buffer.extend_from_slice(b"//");
            let start = offset_of(self.buffer.len(), flow);
            self.components.username_end = start;
            self.components.host_start = start;
        } else if u64::from(c.protocol_end) + 2 < u64::from(c.host_start) {
            self.buffer.push(b'@');
        }
        self.buffer.extend_from_slice(input);
        let end = offset_of(self.buffer.len(), flow);
        self.components.host_end = end;
        self.components.pathname_start = end;
    }

    /// Writes the credentials of a URL that holds only its scheme (`scheme:`), each part
    /// percent-encoded with the userinfo set straight into the end of the buffer (step S8): what
    /// `append_base_username` and `append_base_password` give for the pieces of the userinfo, one
    /// after the other (ada `parser.cpp:2164-2245`). The host comes next
    /// ([`Url::update_base_hostname`] adds the `@`). 2 empty parts write nothing.
    pub(crate) fn write_credentials(&mut self, username: &[u8], password: &[u8], flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        debug_assert!(flow.too_long || ix(self.components.protocol_end) == self.buffer.len());
        if flow.too_long || (username.is_empty() && password.is_empty()) {
            return;
        }
        let set = &character_sets::USERINFO_PERCENT_ENCODE;
        self.buffer.extend_from_slice(b"//");
        unicode::percent_encode_append(username, set, &mut self.buffer);
        self.components.username_end = offset_of(self.buffer.len(), flow);
        if !password.is_empty() {
            self.buffer.push(b':');
            unicode::percent_encode_append(password, set, &mut self.buffer);
        }
        let end = offset_of(self.buffer.len(), flow);
        self.components.host_start = end;
        self.components.host_end = end;
        self.components.pathname_start = end;
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// The offsets of a URL that holds its scheme (`scheme:`) and nothing else: the end of the 4
    /// scheme edits on an empty buffer (step S4: the parser; a setter's buffer is not empty).
    fn only_the_scheme(&mut self, flow: &mut Flow) {
        let end = offset_of(self.buffer.len(), flow);
        self.components = UrlComponents {
            protocol_end: end,
            username_end: end,
            host_start: end,
            host_end: end,
            port: OMITTED,
            pathname_start: end,
            search_start: OMITTED,
            hash_start: OMITTED,
        };
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Makes this URL (nothing in it but a scheme and an empty host) the first `end` bytes of
    /// `base`, a URL with an authority, with their offsets (step S4): the scheme, the
    /// credentials, the host and the port of `base` when `end` is its path start, the path and
    /// the query too when it is past them. ada writes each part on its own (`copy_scheme`,
    /// `update_base_authority`, `update_host_to_base_host`, `update_base_port`,
    /// `update_base_pathname`, `update_base_search`), with the same bytes and offsets. As there,
    /// the host type stays as it is.
    pub(crate) fn copy_base_prefix(&mut self, base: &Url, end: usize, flow: &mut Flow) {
        debug_assert!(base.has_authority() && ix(base.components.pathname_start) <= end);
        if flow.too_long {
            return;
        }
        self.buffer.truncate(0);
        self.buffer
            .extend_from_slice(base.buffer.get(..end).unwrap_or_default());
        self.scheme_type = base.scheme_type;
        let c = base.components;
        // A query or a fragment that starts at or after the end is not copied.
        let copied = |start: u32| if ix(start) < end { start } else { OMITTED };
        self.components = UrlComponents {
            search_start: copied(c.search_start),
            hash_start: copied(c.hash_start),
            ..c
        };
        // P-3: each offset is at most the end.
        offset_of(end, flow);
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Replaces the query with `input` as it is (a leading `?` is dropped; an empty input
    /// clears the query): ada `update_base_search(std::string_view)`
    /// (`url_aggregator-inl.h:176-213`).
    pub(crate) fn update_base_search(&mut self, input: &[u8], flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        if input.is_empty() {
            self.clear_search_in(flow);
            return;
        }
        let input = input.strip_prefix(b"?").unwrap_or(input);
        self.put_search(input, flow);
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// The query edit of the 2 `update_base_search` forms once the query text is known
    /// (`url_aggregator-inl.h:189-210` and `:248-261`): after the buffer, or before the hash.
    fn put_search(&mut self, input: &[u8], flow: &mut Flow) {
        let c = self.components;
        if c.hash_start == OMITTED {
            if c.search_start == OMITTED {
                self.components.search_start = offset_of(self.buffer.len(), flow);
                self.buffer.push(b'?');
            } else {
                self.buffer.truncate(ix_add(c.search_start, 1));
            }
            self.buffer.extend_from_slice(input);
        } else if c.search_start != OMITTED {
            let difference =
                self.replace_and_resize(ix_add(c.search_start, 1), ix(c.hash_start), input);
            shift(&mut self.components.hash_start, difference, flow);
        } else {
            self.components.search_start = c.hash_start;
            self.insert_byte_and(ix(c.hash_start), b'?', input);
            // Do not forget the '?'.
            shift(
                &mut self.components.hash_start,
                len_i64(input.len()) + 1,
                flow,
            );
        }
    }

    /// Replaces the query with `input` percent-encoded with `query_percent_encode_set`: ada
    /// `update_base_search(std::string_view, const uint8_t[])`
    /// (`url_aggregator-inl.h:215-265`). Unlike the plain form, an empty input gives an empty
    /// query and a leading `?` is kept.
    pub(crate) fn update_base_search_encoded(
        &mut self,
        input: &[u8],
        query_percent_encode_set: &[u8; 32],
        flow: &mut Flow,
    ) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        let c = self.components;
        if c.hash_start == OMITTED {
            if c.search_start == OMITTED {
                self.components.search_start = offset_of(self.buffer.len(), flow);
                self.buffer.push(b'?');
            } else {
                self.buffer.truncate(ix_add(c.search_start, 1));
            }
            unicode::percent_encode_append(input, query_percent_encode_set, &mut self.buffer);
        } else {
            let idx = unicode::percent_encode_index(input, query_percent_encode_set);
            let replacement: Cow<'_, [u8]> = if idx == input.len() {
                Cow::Borrowed(input)
            } else {
                Cow::Owned(unicode::percent_encode_from(
                    input,
                    query_percent_encode_set,
                    idx,
                ))
            };
            self.put_search(&replacement, flow);
        }
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Replaces the pathname with `input`; adds or removes the `/.` that guards a path starting
    /// with `//` in a URL with no host: ada `update_base_pathname`
    /// (`url_aggregator-inl.h:267-304`).
    pub(crate) fn update_base_pathname(&mut self, input: &[u8], flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        let begins_with_dashdash = input.starts_with(b"//");
        if !begins_with_dashdash && self.has_dash_dot() {
            // The "/." must go.
            self.delete_dash_dot(flow);
        }

        if begins_with_dashdash
            && !self.has_opaque_path
            && !self.has_authority()
            && !self.has_dash_dot()
        {
            // The URL Standard: if url's host is null, url does not have an opaque path, and
            // url's path's size is greater than 1 (and path[0] is the empty string), then
            // append "/." to the output.
            let c = self.components;
            // P-3: the "/." moves 3 offsets that the replace below reads; when one cannot
            // move, nothing changes (ada adds with no check).
            if !flow.fits(&[c.pathname_start, c.search_start, c.hash_start], 2) {
                return;
            }
            self.insert_at(ix(c.pathname_start), b"/.");
            self.shift_from_pathname(2, flow);
        }

        let difference = self.replace_and_resize(
            ix(self.components.pathname_start),
            self.pathname_end(),
            input,
        );
        self.shift_from_search(difference, flow);
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Appends `input` to the pathname: ada `append_base_pathname`
    /// (`url_aggregator-inl.h:306-337`, with its development check).
    pub(crate) fn append_base_pathname(&mut self, input: &[u8], flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        #[cfg(debug_assertions)]
        let path_expected = [self.get_pathname(), input].concat();
        let ending_index = self.pathname_end();
        self.insert_at(ending_index, input);
        self.shift_from_search(len_i64(input.len()), flow);
        #[cfg(debug_assertions)]
        debug_assert!(
            flow.too_long || self.get_pathname() == path_expected,
            "append_base_pathname problem after inserting {input:?}"
        );
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Replaces the username with `input` (adds `//`; adds the `@`, or removes it when no
    /// credentials are left): ada `update_base_username` (`url_aggregator-inl.h:339-375`).
    pub(crate) fn update_base_username(&mut self, input: &[u8], flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if !self.add_authority_slashes_if_needed(flow) {
            return;
        }

        let has_password = self.has_non_empty_password();
        let c = self.components;
        let host_starts_with_at =
            self.buffer.len() > ix(c.host_start) && self.byte(ix(c.host_start)) == b'@';
        let mut diff =
            self.replace_and_resize(ix_add(c.protocol_end, 2), ix(c.username_end), input);

        shift(&mut self.components.username_end, diff, flow);
        shift(&mut self.components.host_start, diff, flow);

        if !input.is_empty() && !host_starts_with_at {
            self.insert_at(ix(self.components.host_start), b"@");
            diff += 1;
        } else if input.is_empty() && host_starts_with_at && !has_password {
            // An empty username and no password: the '@' of the host goes.
            let at = self.components.host_start;
            self.erase_range(ix(at), ix_add(at, 1));
            diff -= 1;
        }
        self.shift_from_host_end(diff, flow);
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Appends `input` to the username (adds `//` and the `@`): ada `append_base_username`
    /// (`url_aggregator-inl.h:377-419`, with its development check).
    pub(crate) fn append_base_username(&mut self, input: &[u8], flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        #[cfg(debug_assertions)]
        let username_expected = [self.get_username(), input].concat();
        if !self.add_authority_slashes_if_needed(flow) {
            return;
        }

        // An empty input changes nothing.
        if input.is_empty() {
            return;
        }

        let mut difference = len_i64(input.len());
        self.insert_at(ix(self.components.username_end), input);
        shift(&mut self.components.username_end, difference, flow);
        shift(&mut self.components.host_start, difference, flow);

        let c = self.components;
        if self.byte(ix(c.host_start)) != b'@' && c.host_start != c.host_end {
            self.insert_at(ix(c.host_start), b"@");
            difference += 1;
        }
        self.shift_from_host_end(difference, flow);
        #[cfg(debug_assertions)]
        debug_assert!(
            flow.too_long || self.get_username() == username_expected,
            "append_base_username problem after inserting {input:?}"
        );
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Removes the `:` and the password (the `@` stays): ada `clear_password`
    /// (`url_aggregator-inl.h:421-439`).
    pub(crate) fn clear_password(&mut self, flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        if !self.has_password() {
            return;
        }
        let c = self.components;
        let diff = span(c.username_end, c.host_start);
        self.erase_range(ix(c.username_end), ix(c.host_start));
        shift(&mut self.components.host_start, -diff, flow);
        self.shift_from_host_end(-diff, flow);
    }

    /// Replaces the password with `input` (adds `//`, the `:` and the `@`); an empty input
    /// clears it, and the username's `@` too when the username is empty: ada
    /// `update_base_password` (`url_aggregator-inl.h:441-491`).
    pub(crate) fn update_base_password(&mut self, input: &[u8], flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if !self.add_authority_slashes_if_needed(flow) {
            return;
        }

        // ada: "TODO: Optimization opportunity. Merge the following removal functions."
        if input.is_empty() {
            self.clear_password(flow);
            // The username goes too when it is empty.
            if !self.has_non_empty_username() {
                self.update_base_username(b"", flow);
            }
            return;
        }

        let password_exists = self.has_password();
        let c = self.components;
        let mut difference = len_i64(input.len());

        if password_exists {
            difference =
                self.replace_and_resize(ix_add(c.username_end, 1), ix(c.host_start), input);
        } else {
            self.insert_byte_and(ix(c.username_end), b':', input);
            difference += 1;
        }
        shift(&mut self.components.host_start, difference, flow);

        // The '@' before the host is this function's to add.
        if self.byte(ix(self.components.host_start)) != b'@' {
            self.insert_at(ix(self.components.host_start), b"@");
            difference += 1;
        }
        self.shift_from_host_end(difference, flow);
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Appends `input` to the password (adds `//`, the `:` and the `@`): ada
    /// `append_base_password` (`url_aggregator-inl.h:493-543`, with its development check).
    pub(crate) fn append_base_password(&mut self, input: &[u8], flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        #[cfg(debug_assertions)]
        let password_expected = [self.get_password(), input].concat();
        if !self.add_authority_slashes_if_needed(flow) {
            return;
        }

        // An empty input changes nothing.
        if input.is_empty() {
            return;
        }

        let mut difference = len_i64(input.len());
        let c = self.components;
        if self.has_password() {
            self.insert_at(ix(c.host_start), input);
        } else {
            difference += 1; // the ':'
            self.insert_at(ix(c.username_end), b":");
            self.insert_at(ix_add(c.username_end, 1), input);
        }
        shift(&mut self.components.host_start, difference, flow);

        // The '@' before the host is this function's to add.
        if self.byte(ix(self.components.host_start)) != b'@' {
            self.insert_at(ix(self.components.host_start), b"@");
            difference += 1;
        }
        self.shift_from_host_end(difference, flow);
        #[cfg(debug_assertions)]
        debug_assert!(
            flow.too_long || self.get_password() == password_expected,
            "append_base_password problem after inserting {input:?}"
        );
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Sets the port to `input`, or clears it for [`OMITTED`]: ada `update_base_port`
    /// (`url_aggregator-inl.h:545-573`).
    pub(crate) fn update_base_port(&mut self, input: u32, flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        if input == OMITTED {
            self.clear_port_in(flow);
            return;
        }
        // ada: helpers::concat(":", std::to_string(input)); here in a stack array.
        let mut text = [0u8; 11];
        let value = colon_and_digits(input, &mut text);
        let mut difference = len_i64(value.len());

        let c = self.components;
        if c.port != OMITTED {
            difference -= span(c.host_end, c.pathname_start);
            self.erase_range(ix(c.host_end), ix(c.pathname_start));
        }

        self.insert_at(ix(c.host_end), value);
        self.shift_from_pathname(difference, flow);
        self.components.port = input;
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Removes the port: ada `clear_port` (`url_aggregator-inl.h:575-592`), with the flow of
    /// the caller. The public [`Url::clear_port`] runs it with a fresh flow.
    pub(crate) fn clear_port_in(&mut self, flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        let c = self.components;
        if c.port == OMITTED {
            return;
        }
        let length = span(c.host_end, c.pathname_start);
        self.erase_range(ix(c.host_end), ix(c.pathname_start));
        self.shift_from_pathname(-length, flow);
        self.components.port = OMITTED;
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Removes the query and its `?`: ada `clear_search` (`url_aggregator-inl.h:599-622`, with
    /// its development check), with the flow of the caller. The public [`Url::clear_search`]
    /// runs it with a fresh flow.
    pub(crate) fn clear_search_in(&mut self, flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        let c = self.components;
        if c.search_start == OMITTED {
            return;
        }

        if c.hash_start == OMITTED {
            self.buffer.truncate(ix(c.search_start));
        } else {
            self.erase_range(ix(c.search_start), ix(c.hash_start));
            self.components.hash_start = c.search_start;
        }

        self.components.search_start = OMITTED;
        debug_assert!(
            flow.too_long || self.get_search().is_empty(),
            "search should have been cleared: {}",
            self.to_diagram()
        );
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Removes the fragment and its `#`: ada `clear_hash` (`url_aggregator-inl.h:624-639`,
    /// with its development check), with the flow of the caller. The public
    /// [`Url::clear_hash`] runs it with a fresh flow.
    pub(crate) fn clear_hash_in(&mut self, flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        if self.components.hash_start == OMITTED {
            return;
        }
        self.buffer.truncate(ix(self.components.hash_start));
        self.components.hash_start = OMITTED;
        debug_assert!(
            flow.too_long || self.get_hash().is_empty(),
            "hash should have been cleared: {}",
            self.to_diagram()
        );
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Removes the pathname, and a `/.` before it: ada `clear_pathname`
    /// (`url_aggregator-inl.h:641-674`, with its development check).
    pub(crate) fn clear_pathname(&mut self, flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        let pathname_start = self.components.pathname_start;
        let ending_index = self.pathname_end();
        let mut difference = len_i64(ending_index) - i64::from(pathname_start);
        self.erase_range(ix(pathname_start), ending_index);
        let host_end = self.components.host_end;
        if u64::from(pathname_start) == u64::from(host_end) + 2
            && self.byte(ix(host_end)) == b'/'
            && self.byte(ix_add(host_end, 1)) == b'.'
        {
            shift(&mut self.components.pathname_start, -2, flow);
            self.erase_range(ix(host_end), ix_add(host_end, 2));
            difference += 2;
        }
        self.shift_from_search(-difference, flow);
        debug_assert!(
            flow.too_long || self.get_pathname().is_empty(),
            "pathname should have been cleared: {}",
            self.to_diagram()
        );
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Empties the host (the `@` of the credentials stays): ada `clear_hostname`
    /// (`url_aggregator-inl.h:676-711`, with its development checks).
    pub(crate) fn clear_hostname(&mut self, flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        if !self.has_authority() {
            return;
        }
        let c = self.components;
        let mut hostname_length = span(c.host_start, c.host_end);
        let mut start = c.host_start;

        // A host that starts with '@' keeps it.
        if hostname_length > 0 && self.byte(ix(start)) == b'@' {
            start = moved(start, 1, flow);
            hostname_length -= 1;
        }
        // ada: buffer.erase(start, hostname_length), which ends at host_end.
        self.erase_range(ix(start), ix(c.host_end));
        self.components.host_end = start;
        self.shift_from_pathname(-hostname_length, flow);
        debug_assert!(
            flow.too_long || self.get_hostname().is_empty(),
            "hostname should have been cleared: {}",
            self.to_diagram()
        );
        debug_assert!(flow.too_long || self.has_authority());
        debug_assert!(
            flow.too_long || self.has_empty_hostname(),
            "hostname should have been cleared: {}",
            self.to_diagram()
        );
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Inserts `//` after the scheme when there is no authority: ada
    /// `add_authority_slashes_if_needed` (`url_aggregator-inl.h:749-773`). The protocol
    /// setter writes only `scheme:`; the `//` comes with a host.
    ///
    /// Returns whether the URL has its `//` (ada returns nothing). P-3: on a broken flow, or
    /// when one of the 6 offsets after the scheme cannot move by 2 (then `flow.too_long` is
    /// set), nothing changes and it returns false; each caller then returns too, because its
    /// next buffer change reads the offsets of the `//`.
    pub(crate) fn add_authority_slashes_if_needed(&mut self, flow: &mut Flow) -> bool {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return false;
        }
        if self.has_authority() {
            return true;
        }
        let c = self.components;
        let after_scheme = [
            c.username_end,
            c.host_start,
            c.host_end,
            c.pathname_start,
            c.search_start,
            c.hash_start,
        ];
        if !flow.fits(&after_scheme, 2) {
            return false;
        }
        self.insert_at(ix(c.protocol_end), b"//");
        self.apply_shifted_non_scheme_offsets(2, flow);
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        true
    }

    /// Reserves room for a buffer of `capacity` bytes: ada `reserve`
    /// (`url_aggregator-inl.h:775-777`, `std::string::reserve(capacity)`), through
    /// [`reserve_hint`]: the size is a hint, so a size the target cannot give is skipped.
    pub(crate) fn reserve(&mut self, capacity: u32) {
        reserve_hint(&mut self.buffer, ix(capacity));
    }

    /// Makes the scheme `file:`: ada `set_protocol_as_file` (`url_aggregator-inl.h:901-929`).
    pub(crate) fn set_protocol_as_file(&mut self, flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        self.scheme_type = SchemeType::File;
        if self.buffer.is_empty() {
            self.buffer.extend_from_slice(b"file:");
            self.only_the_scheme(flow);
            return;
        }
        let protocol_end = self.components.protocol_end;
        // ada: "next line could overflow but unsigned arithmetic has well-defined overflows";
        // here an i64 (rule P-1).
        let new_difference = 5 - i64::from(protocol_end);

        self.erase_range(0, ix(protocol_end));
        self.insert_at(0, b"file:");
        self.components.protocol_end = 5;

        // The rest of the offsets.
        self.apply_shifted_non_scheme_offsets(new_difference, flow);
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Sets the host to the host of a base URL (`input`), as the parser does for a relative
    /// URL: ada `update_host_to_base_host` (`url_aggregator-inl.h:1121-1140`).
    pub(crate) fn update_host_to_base_host(&mut self, input: &[u8], flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if self.scheme_type != SchemeType::File {
            // The URL Standard: host parsing with "not special".
            if input.is_empty() && !self.is_special() {
                if self.has_hostname() {
                    self.clear_hostname(flow);
                } else if self.has_dash_dot() {
                    // P-3: with no room for the "//", the "/." stays too.
                    if self.add_authority_slashes_if_needed(flow) {
                        self.delete_dash_dot(flow);
                    }
                }
                return;
            }
        }
        self.update_base_hostname(input, flow);
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Removes the `/.` before the path: ada `delete_dash_dot` (`url_aggregator.cpp:
    /// 1542-1556`).
    pub(crate) fn delete_dash_dot(&mut self, flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        debug_assert!(flow.too_long || self.has_dash_dot());
        let host_end = self.components.host_end;
        self.erase_range(ix(host_end), ix_add(host_end, 2));
        self.shift_from_pathname(-2, flow);
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        debug_assert!(flow.too_long || !self.has_dash_dot());
    }

    /// Removes the trailing spaces of an opaque path when the URL has no query and no
    /// fragment (the URL Standard "potentially strip trailing spaces from an opaque path"):
    /// ada `helpers::strip_trailing_spaces_from_opaque_path` (`src/helpers.cpp:1029-1041`,
    /// declared at `include/ada/helpers.h:151-152`).
    pub(crate) fn strip_trailing_spaces_from_opaque_path(&mut self, flow: &mut Flow) {
        if flow.too_long {
            return;
        }
        if !self.has_opaque_path || self.has_hash() || self.has_search() {
            return;
        }
        let path = self.get_pathname();
        let keep = path.len() - path.iter().rev().take_while(|&&c| c == b' ').count();
        self.truncate_pathname(keep, flow);
    }
}

// The scheme edits (url_aggregator.cpp).
impl Url {
    /// Sets the scheme from `input_with_colon` (`scheme:`; the parser and the protocol setter
    /// give lower or upper case): ada `parse_scheme_with_colon<has_state_override>`
    /// (`url_aggregator.cpp:43-147`). With `HAS_STATE_OVERRIDE` (the protocol setter) it
    /// returns false and changes nothing when the URL Standard's scheme state says "return":
    /// special to not special or back, `file` with credentials or a port, or a `file` URL
    /// with an empty host; and a port equal to the new default port is cleared.
    pub(crate) fn parse_scheme_with_colon<const HAS_STATE_OVERRIDE: bool>(
        &mut self,
        input_with_colon: &[u8],
        flow: &mut Flow,
    ) -> bool {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        let input = input_with_colon
            .split_last()
            .map_or(&b""[..], |(_, rest)| rest);
        let parsed_type = scheme::get_scheme_type(input);
        let is_input_special = parsed_type != SchemeType::NotSpecial;
        // The common case: a special scheme is known at once.
        if is_input_special {
            if HAS_STATE_OVERRIDE {
                // Special to not special: return.
                if self.is_special() != is_input_special {
                    return false;
                }
                // Credentials or a port, and the new scheme is "file": return.
                if (self.has_credentials() || self.components.port != OMITTED)
                    && parsed_type == SchemeType::File
                {
                    return false;
                }
                // A "file" URL with an empty host: return.
                if self.scheme_type == SchemeType::File
                    && self.components.host_start == self.components.host_end
                {
                    return false;
                }
            }

            self.scheme_type = parsed_type;
            self.set_scheme_from_view_with_colon(input_with_colon, flow);

            if HAS_STATE_OVERRIDE {
                self.clear_default_port(flow);
            }
        } else {
            // The slow path. ada: to_lower_ascii is valid only on ASCII input; the input is
            // always ASCII here, so its result is not read. ada's copy is a std::string (no
            // heap block up to 15 bytes); here a stack array of 16 bytes, the heap above.
            let mut stack = [0u8; 16];
            let mut heap = Vec::new();
            let lowered = unicode::lowered_copy(input, &mut stack, &mut heap);

            if HAS_STATE_OVERRIDE {
                // The "return" steps leave the URL as it is, and the setter returns false,
                // as on the fast path.
                if self.is_special() != scheme::is_special(lowered) {
                    return false;
                }
                if (self.has_credentials() || self.components.port != OMITTED) && lowered == b"file"
                {
                    return false;
                }
                if self.scheme_type == SchemeType::File
                    && self.components.host_start == self.components.host_end
                {
                    return false;
                }
            }

            self.set_scheme(lowered, flow);

            if HAS_STATE_OVERRIDE {
                self.clear_default_port(flow);
            }
        }
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        true
    }

    /// Clears a port that equals the scheme's default port (the tail of the 2 paths of
    /// `parse_scheme_with_colon<true>`, `url_aggregator.cpp:83-94` and `:132-143`).
    fn clear_default_port(&mut self, flow: &mut Flow) {
        let urls_scheme_port = self.get_special_port();
        if urls_scheme_port != 0 && self.components.port == u32::from(urls_scheme_port) {
            self.clear_port_in(flow);
        }
    }

    /// Sets the scheme (and its type) to the scheme of `u`: ada `copy_scheme`
    /// (`url_aggregator.cpp:149-168`).
    pub(crate) fn copy_scheme(&mut self, u: &Url, flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        self.scheme_type = u.scheme_type;
        if self.buffer.is_empty() {
            self.buffer.extend_from_slice(u.get_protocol());
            self.only_the_scheme(flow);
            return;
        }
        // ada: "next line could overflow but unsigned arithmetic has well-defined overflows";
        // here an i64 (rule P-1).
        let new_difference =
            i64::from(u.components.protocol_end) - i64::from(self.components.protocol_end);

        self.erase_range(0, ix(self.components.protocol_end));
        self.insert_at(0, u.get_protocol());
        self.components.protocol_end = u.components.protocol_end;

        // The other offsets stay when the length is the same.
        if new_difference == 0 {
            return;
        }
        self.apply_shifted_non_scheme_offsets(new_difference, flow);
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Sets the scheme from `new_scheme_with_colon` (ends with `:`), with no change of the
    /// scheme type: ada `set_scheme_from_view_with_colon` (`url_aggregator.cpp:170-192`).
    pub(crate) fn set_scheme_from_view_with_colon(
        &mut self,
        new_scheme_with_colon: &[u8],
        flow: &mut Flow,
    ) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        debug_assert!(new_scheme_with_colon.last() == Some(&b':'));
        if self.buffer.is_empty() {
            self.buffer.extend_from_slice(new_scheme_with_colon);
            self.only_the_scheme(flow);
            return;
        }
        // ada: "next line could overflow but unsigned arithmetic has well-defined overflows";
        // here an i64 (rule P-1).
        let new_difference = delta(
            new_scheme_with_colon.len(),
            ix(self.components.protocol_end),
        );

        self.erase_range(0, ix(self.components.protocol_end));
        self.insert_at(0, new_scheme_with_colon);
        shift(&mut self.components.protocol_end, new_difference, flow);

        self.apply_shifted_non_scheme_offsets(new_difference, flow);
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Sets the scheme to `new_scheme` (no `:`) and its type: ada `set_scheme`
    /// (`url_aggregator.cpp:194-214`).
    pub(crate) fn set_scheme(&mut self, new_scheme: &[u8], flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        debug_assert!(new_scheme.last() != Some(&b':'));
        self.scheme_type = scheme::get_scheme_type(new_scheme);
        // ada: helpers::concat(new_scheme, ":"), then the copy into the buffer; here the 2 parts
        // go into the buffer with no temporary.
        if self.buffer.is_empty() {
            self.buffer.extend_from_slice(new_scheme);
            self.buffer.push(b':');
            self.only_the_scheme(flow);
            return;
        }
        // ada: "next line could overflow but unsigned arithmetic has well-defined overflows";
        // here an i64 (rule P-1).
        let new_difference = delta(new_scheme.len() + 1, ix(self.components.protocol_end));
        replace_range(
            &mut self.buffer,
            0,
            ix(self.components.protocol_end),
            new_scheme,
            b":",
        );
        self.components.protocol_end = offset_of(new_scheme.len() + 1, flow);

        self.apply_shifted_non_scheme_offsets(new_difference, flow);
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }
}

// The path edits.
impl Url {
    /// Parses `input` as a path, from scratch: ada `parse_path` (`url_aggregator.cpp:
    /// 406-445`), the path step of the pathname setter (U3). Tabs and newlines are removed
    /// first.
    pub(crate) fn parse_path(&mut self, input: &[u8], flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        let internal_input: Cow<'_, [u8]> = if unicode::has_tabs_or_newline(input) {
            // ada: "Optimization opportunity: Instead of copying and then pruning, we could
            // just directly build the string from user_input."
            let mut tmp_buffer = input.to_vec();
            helpers::remove_ascii_tab_or_newline(&mut tmp_buffer);
            Cow::Owned(tmp_buffer)
        } else {
            Cow::Borrowed(input)
        };
        let internal_input: &[u8] = &internal_input;

        if self.is_special() {
            match internal_input.first() {
                None => self.update_base_pathname(b"/", flow),
                Some(b'/' | b'\\') => {
                    self.consume_prepared_path(internal_input.get(1..).unwrap_or_default(), flow);
                }
                Some(_) => self.consume_prepared_path(internal_input, flow),
            }
        } else if let Some(&first) = internal_input.first() {
            if first == b'/' {
                self.consume_prepared_path(internal_input.get(1..).unwrap_or_default(), flow);
            } else {
                self.consume_prepared_path(internal_input, flow);
            }
        } else if self.components.host_start == self.components.host_end && !self.has_authority() {
            // A URL that is not special and has an empty host may lose its path; a URL that
            // is only a path may not.
            self.update_base_pathname(b"/", flow);
        }
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Parses `input` (no tab or newline) as path segments and appends them to the path: ada
    /// `consume_prepared_path` (`url_aggregator.cpp:1558-1731`). It is ada's
    /// `helpers::parse_prepared_path` on the URL: the trivial path is appended to the buffer
    /// when the path is at its end. Else ([`build_path`]) the new path is built in place when
    /// the pathname is the end of the buffer (the parser's case), or in a copy of the pathname
    /// that `update_base_pathname` puts back (a search or a hash follows: the setters).
    ///
    /// ```text
    ///  path_signature(input) -> trivial and at the path end : buffer += "/" + input
    ///                        -> fast (special, not file; no encode, '\' or '%'; dots only)
    ///                        -> general: segment by segment, dot segments, drive letters, encode
    /// ```
    ///
    /// Two more inputs than in ada are trivial (step S2), as their segments stay as they are
    /// (but for the encoding, which writes no '/', '\', '.' or '%2e' that was not there): one
    /// with bytes to encode, which is encoded in one call, and one with a '%' but no "%2e", the
    /// only escape that a dot segment can hold.
    pub(crate) fn consume_prepared_path(&mut self, input: &[u8], flow: &mut Flow) {
        const NEED_ENCODING: u8 = 1;
        const BACKSLASH_CHAR: u8 = 2;
        const DOT_CHAR: u8 = 4;
        const PERCENT_CHAR: u8 = 8;
        if flow.too_long {
            return;
        }
        let mut accumulator = checkers::path_signature(input);
        if accumulator & PERCENT_CHAR != 0 && !has_encoded_dot(input) {
            accumulator &= !PERCENT_CHAR;
        }
        let needs_percent_encoding = accumulator & NEED_ENCODING != 0;
        let t = self.scheme_type;
        let special = t != SchemeType::NotSpecial;
        let may_need_slow_file_handling =
            t == SchemeType::File && checkers::is_windows_drive_letter(input);
        let mut trivial_path = (if special {
            accumulator & !NEED_ENCODING == 0
        } else {
            accumulator & (DOT_CHAR | PERCENT_CHAR) == 0
        }) && !may_need_slow_file_handling;
        if accumulator & !NEED_ENCODING == DOT_CHAR && !may_need_slow_file_handling {
            // At least one dot, and no '\' and no "%2e": only "./", "/./", "/.." and a final
            // "/." can matter. The input is not empty (it holds a '.').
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
        if trivial_path && self.is_at_path() {
            self.buffer.push(b'/');
            if needs_percent_encoding {
                unicode::percent_encode_append(
                    input,
                    &character_sets::PATH_PERCENT_ENCODE,
                    &mut self.buffer,
                );
            } else {
                self.buffer.extend_from_slice(input);
            }
            return;
        }
        // No percent-encoding, no '\', no '%' and not file: only plain '.' segments to handle.
        let fast_path = (special
            && accumulator & (NEED_ENCODING | BACKSLASH_CHAR | PERCENT_CHAR) == 0)
            && t != SchemeType::File;
        let split_at_backslash = special && accumulator & BACKSLASH_CHAR != 0;
        if self.pathname_end() == self.buffer.len() {
            // The path is the end of the buffer (no search, no hash; the parser's case): the new
            // path is built there, in place, with no copy (ada copies it into a std::string).
            let base = ix(self.components.pathname_start);
            let mut path = PathOut {
                buf: &mut self.buffer,
                base,
            };
            build_path(
                &mut path,
                input,
                t,
                fast_path,
                needs_percent_encoding,
                split_at_backslash,
            );
            self.finish_pathname_in_place(flow);
        } else {
            let mut copy = Href::from_slice(self.get_pathname());
            let mut path = PathOut {
                buf: &mut copy,
                base: 0,
            };
            build_path(
                &mut path,
                input,
                t,
                fast_path,
                needs_percent_encoding,
                split_at_backslash,
            );
            self.update_base_pathname(&copy, flow);
        }
    }

    /// The end of [`Url::update_base_pathname`] for a pathname that was written in place at the
    /// end of the buffer (no search, no hash): the new path is already there, so only the `/.`
    /// guard is left. It goes when the path does not start with `//`; it comes when the path
    /// starts with `//` in a URL with no authority and no opaque path. ada's order is the guard
    /// first and then the path; the result is the same, as the guard sits before the path. The
    /// guard is removed here without `delete_dash_dot`, whose first check reads the old path.
    fn finish_pathname_in_place(&mut self, flow: &mut Flow) {
        debug_assert!(
            self.pathname_end() == self.buffer.len(),
            "{}",
            self.to_diagram()
        );
        let path_start = ix(self.components.pathname_start);
        let begins_with_dashdash = self
            .buffer
            .get(path_start..)
            .is_some_and(|p| p.starts_with(b"//"));
        if !begins_with_dashdash && self.has_dash_dot() {
            // The "/." must go.
            let host_end = self.components.host_end;
            self.erase_range(ix(host_end), ix_add(host_end, 2));
            self.shift_from_pathname(-2, flow);
        } else if begins_with_dashdash
            && !self.has_opaque_path
            && !self.has_authority()
            && !self.has_dash_dot()
        {
            let c = self.components;
            // P-3, as update_base_pathname: when an offset cannot move, nothing more changes
            // (the flow is broken, so the parse fails and a setter restores its snapshot).
            if !flow.fits(&[c.pathname_start, c.search_start, c.hash_start], 2) {
                return;
            }
            self.insert_at(ix(c.pathname_start), b"/.");
            self.shift_from_pathname(2, flow);
        }
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }

    /// Cuts the pathname to its first `keep` bytes: [`Url::update_base_pathname`] with that
    /// prefix of the pathname, with no copy of it (the "shorten a URL's path" step of the parser
    /// and the trailing spaces of an opaque path; ada copies the prefix into a `std::string`).
    pub(crate) fn truncate_pathname(&mut self, keep: usize, flow: &mut Flow) {
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
        if flow.too_long {
            return;
        }
        let path = self.get_pathname();
        let keep = keep.min(path.len());
        let begins_with_dashdash = path.get(..keep).is_some_and(|p| p.starts_with(b"//"));
        if !begins_with_dashdash && self.has_dash_dot() {
            // The "/." must go (the pathname still holds its old bytes here).
            self.delete_dash_dot(flow);
        }
        if begins_with_dashdash
            && !self.has_opaque_path
            && !self.has_authority()
            && !self.has_dash_dot()
        {
            let c = self.components;
            // P-3: as update_base_pathname.
            if !flow.fits(&[c.pathname_start, c.search_start, c.hash_start], 2) {
                return;
            }
            self.insert_at(ix(c.pathname_start), b"/.");
            self.shift_from_pathname(2, flow);
        }
        let path_start = ix(self.components.pathname_start);
        let path_end = self.pathname_end();
        let cut = path_start
            .checked_add(keep)
            .unwrap_or(path_end)
            .min(path_end);
        self.erase_range(cut, path_end);
        self.shift_from_search(delta(cut, path_end), flow);
        debug_assert!(flow.too_long || self.validate(), "{}", self.to_diagram());
    }
}

/// The path that [`Url::consume_prepared_path`] builds: the bytes `buf[base..]`. In place,
/// `buf` is the href buffer and `base` the pathname start (the pathname is the end of the
/// buffer); else `buf` is a copy of the pathname and `base` is 0. ada's `std::string path`.
struct PathOut<'a> {
    buf: &'a mut Href,
    base: usize,
}

impl PathOut<'_> {
    /// The path.
    fn bytes(&self) -> &[u8] {
        self.buf.get(self.base..).unwrap_or_default()
    }

    fn is_empty(&self) -> bool {
        self.buf.len() <= self.base
    }

    fn last(&self) -> Option<u8> {
        self.bytes().last().copied()
    }

    fn push(&mut self, byte: u8) {
        self.buf.push(byte);
    }

    fn extend(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// Keeps the first `len` bytes of the path.
    fn truncate(&mut self, len: usize) {
        // A sum past usize::MAX is past the end: nothing to cut.
        if let Some(end) = self.base.checked_add(len) {
            self.buf.truncate(end);
        }
    }

    /// The index of the last '/' of the path.
    fn rfind_slash(&self) -> Option<usize> {
        self.bytes().iter().rposition(|&c| c == b'/')
    }

    /// ada `helpers::shorten_path` on the path (through its view form, the same steps).
    fn shorten(&mut self, t: SchemeType) {
        let mut view = self.bytes();
        if helpers::shorten_path_view(&mut view, t) {
            let len = view.len();
            self.truncate(len);
        }
    }
}

/// Whether `input` holds "%2e" in any case: the only escape that counts in a dot segment
/// (`unicode::is_double_dot_path_segment`, `unicode::is_single_dot_path_segment`).
fn has_encoded_dot(input: &[u8]) -> bool {
    input
        .windows(3)
        .any(|w| matches!(w, [b'%', b'2', b'e' | b'E']))
}

/// The new path of [`Url::consume_prepared_path`] after its trivial case (ada
/// `url_aggregator.cpp:1583-1729`): `input` (no tab or newline) segment by segment onto `path`.
/// `fast_path`: special, not file, nothing to encode, no '\' and no "%2e" (only '.' segments);
/// `split_at_backslash`: a special URL whose input holds a '\'.
fn build_path(
    path: &mut PathOut<'_>,
    input: &[u8],
    t: SchemeType,
    fast_path: bool,
    needs_percent_encoding: bool,
    split_at_backslash: bool,
) {
    if fast_path {
        let mut previous_location = 0usize;
        loop {
            match helpers::find_byte_from(input, b'/', previous_location) {
                None => {
                    // The last segment.
                    let path_view = helpers::substring_from(input, previous_location);
                    if path_view == b".." {
                        // ".." on an empty path gives "/".
                        if path.is_empty() {
                            path.push(b'/');
                            return;
                        }
                        // Nothing to do when the path already ends with '/'.
                        if path.last() == Some(b'/') {
                            return;
                        }
                        // "/joe/myfriend" -> "/joe/". ada: path.resize(path.rfind('/') + 1),
                        // where npos + 1 is 0.
                        let keep = path.rfind_slash().map_or(0, |i| i + 1);
                        path.truncate(keep);
                        return;
                    }
                    path.push(b'/');
                    if path_view != b"." {
                        path.extend(path_view);
                    }
                    return;
                }
                Some(new_location) => {
                    // A segment that is not the last.
                    let path_view = helpers::substring(input, previous_location, new_location);
                    previous_location = new_location + 1;
                    if path_view == b".." {
                        if let Some(last_delimiter) = path.rfind_slash() {
                            path.truncate(last_delimiter);
                        }
                    } else if path_view != b"." {
                        path.push(b'/');
                        path.extend(path_view);
                    }
                }
            }
        }
    }
    // The general case.
    let mut input = input;
    loop {
        let location = if split_at_backslash {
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
            path.shorten(t);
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
                path.extend(path_view.get(..1).unwrap_or_default());
                path.push(b':');
                path.extend(path_view.get(2..).unwrap_or_default());
            } else {
                // Append the encoded bytes to the path.
                path.push(b'/');
                if needs_percent_encoding {
                    unicode::percent_encode_append(
                        path_view,
                        &character_sets::PATH_PERCENT_ENCODE,
                        path.buf,
                    );
                } else {
                    path.extend(path_view);
                }
            }
        }
        if location.is_none() {
            return;
        }
    }
}

// The checks and the debug texts.
impl Url {
    /// Whether the offsets are consistent with each other and with the buffer: ada `validate`
    /// (`url_aggregator-inl.h:931-1099`, its `check_offset_consistency` and the buffer
    /// checks). ada's first line (`if (!is_valid) return true;`) has no counterpart: a `Url`
    /// is a URL that parsed. Tests and fuzz targets call it; the edits `debug_assert!` it.
    pub fn validate(&self) -> bool {
        let c = &self.components;
        if !c.check_offset_consistency() {
            return false;
        }
        if c.protocol_end == OMITTED
            || c.username_end == OMITTED
            || c.host_start == OMITTED
            || c.host_end == OMITTED
            || c.pathname_start == OMITTED
        {
            return false;
        }
        let size = self.buffer.len();
        if ix(c.protocol_end) > size
            || ix(c.username_end) > size
            || ix(c.host_start) > size
            || ix(c.host_end) > size
            || ix(c.pathname_start) > size
        {
            return false;
        }
        // The protocol ends with ':'.
        if c.protocol_end > 0 && self.byte(ix(c.protocol_end) - 1) != b':' {
            return false;
        }
        // The username ends at ':' or '@'.
        if ix(c.username_end) != size
            && u64::from(c.username_end) > u64::from(c.protocol_end) + 2
            && self.byte(ix(c.username_end)) != b':'
            && self.byte(ix(c.username_end)) != b'@'
        {
            return false;
        }
        if ix(c.host_start) != size {
            if c.host_start > c.username_end {
                // The password ends at '@'.
                if self.byte(ix(c.host_start)) != b'@' {
                    return false;
                }
            } else if c.host_start == c.username_end && c.host_end > c.host_start {
                if u64::from(c.host_start) == u64::from(c.protocol_end) + 2 {
                    // "//" between the protocol and the host.
                    if self.byte(ix(c.protocol_end)) != b'/'
                        || self.byte(ix_add(c.protocol_end, 1)) != b'/'
                    {
                        return false;
                    }
                } else if c.host_start > c.protocol_end && self.byte(ix(c.host_start)) != b'@' {
                    // The username ends at '@'.
                    return false;
                }
            } else if c.host_end != c.host_start {
                // An omitted host is expected.
                return false;
            }
        }
        if ix(c.host_end) != size && c.pathname_start > c.host_end {
            if u64::from(c.pathname_start) == u64::from(c.host_end) + 2
                && self.byte(ix(c.host_end)) == b'/'
                && self.byte(ix_add(c.host_end, 1)) == b'.'
            {
                // The path after "/." starts with "//".
                if ix_add(c.pathname_start, 1) >= size
                    || self.byte(ix(c.pathname_start)) != b'/'
                    || self.byte(ix_add(c.pathname_start, 1)) != b'/'
                {
                    return false;
                }
            } else if self.byte(ix(c.host_end)) != b':' {
                // The port starts with ':'.
                return false;
            }
        }
        if ix(c.pathname_start) != size
            && c.pathname_start < c.search_start
            && c.pathname_start < c.hash_start
            && !self.has_opaque_path
            && self.byte(ix(c.pathname_start)) != b'/'
        {
            // The path starts with '/'.
            return false;
        }
        if c.search_start != OMITTED && self.byte(ix(c.search_start)) != b'?' {
            return false;
        }
        if c.hash_start != OMITTED && self.byte(ix(c.hash_start)) != b'#' {
            return false;
        }
        true
    }

    /// Whether the host is a domain of DNS lengths (1 to 253 bytes, labels of 1 to 63): ada
    /// `has_valid_domain` (`url_aggregator.cpp:1117-1129`, declared at `url_base.h:84`).
    pub fn has_valid_domain(&self) -> bool {
        let c = &self.components;
        if c.host_start == c.host_end {
            return false;
        }
        let mut start = ix(c.host_start);
        if c.host_end > c.host_start && self.byte(ix(c.host_start)) == b'@' {
            start += 1;
        }
        checkers::verify_dns_length(helpers::substring(&self.buffer, start, ix(c.host_end)))
    }

    /// A drawing of the href with a line per offset, for debugging: ada `to_diagram`
    /// (`url_aggregator.cpp:1385-1540`).
    ///
    /// ```text
    ///  https://h/p?q#f [15 bytes]
    ///        | ||  | |
    ///        | ||  | `-- hash_start
    ///        ...
    /// ```
    pub fn to_diagram(&self) -> String {
        let c = &self.components;
        let size = self.buffer.len();
        let mut answer: Vec<u8> = Vec::new();
        answer.extend_from_slice(&self.buffer);
        answer.extend_from_slice(format!(" [{size} bytes]\n").as_bytes());

        let mark = |line: &mut Vec<u8>, at: usize, b: u8| {
            if let Some(slot) = line.get_mut(at) {
                *slot = b;
            }
        };
        // The first line: a '|' at each offset.
        let mut line1 = vec![b' '; size];
        if c.hash_start != OMITTED {
            mark(&mut line1, ix(c.hash_start), b'|');
        }
        if c.search_start != OMITTED {
            mark(&mut line1, ix(c.search_start), b'|');
        }
        for offset in [
            c.pathname_start,
            c.host_end,
            c.host_start,
            c.username_end,
            c.protocol_end,
        ] {
            if ix(offset) != size {
                mark(&mut line1, ix(offset), b'|');
            }
        }
        answer.extend_from_slice(&line1);
        answer.push(b'\n');

        // One line per offset, from the last: a '`' and dashes to the end.
        let rows: [(u32, bool, &str); 7] = [
            (c.hash_start, c.hash_start != OMITTED, " hash_start"),
            (c.search_start, c.search_start != OMITTED, " search_start "),
            (
                c.pathname_start,
                ix(c.pathname_start) != size,
                " pathname_start ",
            ),
            (c.host_end, ix(c.host_end) != size, " host_end "),
            (c.host_start, ix(c.host_start) != size, " host_start "),
            (c.username_end, ix(c.username_end) != size, " username_end "),
            (c.protocol_end, ix(c.protocol_end) != size, " protocol_end "),
        ];
        for (i, (offset, shown, name)) in rows.into_iter().enumerate() {
            let mut line = line1.clone();
            if !shown {
                continue;
            }
            mark(&mut line, ix(offset), b'`');
            mark(&mut line1, ix(offset), b' ');
            for slot in line.iter_mut().skip(ix_add(offset, 1)) {
                *slot = b'-';
            }
            line.extend_from_slice(name.as_bytes());
            // ada writes no number on the hash_start line.
            if i > 0 {
                line.extend_from_slice(offset.to_string().as_bytes());
            }
            answer.extend_from_slice(&line);
            answer.push(b'\n');
        }

        if c.hash_start == OMITTED {
            answer.extend_from_slice(b"note: hash omitted\n");
        }
        if c.search_start == OMITTED {
            answer.extend_from_slice(b"note: search omitted\n");
        }
        for (offset, name) in [
            (c.protocol_end, "protocol_end"),
            (c.username_end, "username_end"),
            (c.host_start, "host_start"),
            (c.host_end, "host_end"),
            (c.pathname_start, "pathname_start"),
        ] {
            if ix(offset) > size {
                answer.extend_from_slice(format!("warning: {name} overflows\n").as_bytes());
            }
        }
        String::from_utf8_lossy(&answer).into_owned()
    }
}

// The public API of R38 section 4.5 (the setters and the origin are in `setters.rs`).
impl Url {
    /// The href, ASCII bytes (no pass): ada `get_href` (`url_aggregator-inl.h:852-856`).
    pub fn as_bytes(&self) -> &[u8] {
        &self.buffer
    }

    /// The href: ada `get_href` (`url_aggregator-inl.h:852-856`). The buffer is ASCII
    /// (invariant I-1), so this is one ASCII pass of `from_utf8`.
    pub fn href(&self) -> &str {
        ascii(&self.buffer)
    }

    /// The 8 offsets: ada `get_components` (`url_aggregator-inl.h:734-737`).
    pub fn components(&self) -> &UrlComponents {
        &self.components
    }

    /// The scheme type: ada `url_base::type` (`url_base.h:70`).
    pub fn scheme_type(&self) -> SchemeType {
        self.scheme_type
    }

    /// The length limit this `Url` was parsed with; the setters keep it (R38 D-15).
    pub fn max_input_length(&self) -> u32 {
        self.max_len
    }

    /// The scheme and its `:` (the `protocol` getter of the URL Standard): ada
    /// `get_protocol` (`url_aggregator.cpp:1018-1022`).
    pub fn protocol(&self) -> &str {
        ascii(self.get_protocol())
    }

    /// The username: ada `get_username` (`url_aggregator.cpp:922-930`).
    pub fn username(&self) -> &str {
        ascii(self.get_username())
    }

    /// The password: ada `get_password` (`url_aggregator.cpp:932-940`).
    pub fn password(&self) -> &str {
        ascii(self.get_password())
    }

    /// The host and the port (`host:port`): ada `get_host` (`url_aggregator.cpp:966-983`).
    pub fn host(&self) -> &str {
        ascii(self.get_host())
    }

    /// The host without the port: ada `get_hostname` (`url_aggregator.cpp:985-998`).
    pub fn hostname(&self) -> &str {
        ascii(self.get_hostname())
    }

    /// The port digits, empty with no port: ada `get_port` (`url_aggregator.cpp:942-950`).
    pub fn port(&self) -> &str {
        ascii(self.get_port())
    }

    /// The pathname: ada `get_pathname` (`url_aggregator-inl.h:1101-1114`).
    pub fn pathname(&self) -> &str {
        ascii(self.get_pathname())
    }

    /// `?` and the query, empty when the query is null or empty: ada `get_search`
    /// (`url_aggregator.cpp:1000-1016`).
    pub fn search(&self) -> &str {
        ascii(self.get_search())
    }

    /// `#` and the fragment, empty when the fragment is null or empty: ada `get_hash`
    /// (`url_aggregator.cpp:952-964`).
    pub fn hash(&self) -> &str {
        ascii(self.get_hash())
    }

    /// Removes the port: ada `clear_port` (`url_aggregator-inl.h:575-592`).
    pub fn clear_port(&mut self) {
        let mut flow = Flow::new();
        self.clear_port_in(&mut flow);
        debug_assert!(!flow.too_long);
    }

    /// Removes the query and its `?`: ada `clear_search` (`url_aggregator-inl.h:599-622`).
    pub fn clear_search(&mut self) {
        let mut flow = Flow::new();
        self.clear_search_in(&mut flow);
        debug_assert!(!flow.too_long);
    }

    /// Removes the fragment and its `#`: ada `clear_hash` (`url_aggregator-inl.h:624-639`).
    pub fn clear_hash(&mut self) {
        let mut flow = Flow::new();
        self.clear_hash_in(&mut flow);
        debug_assert!(!flow.too_long);
    }

    /// Whether the username or the password is not empty: ada `has_credentials`
    /// (`url_aggregator-inl.h:723-726`).
    pub fn has_credentials(&self) -> bool {
        self.has_non_empty_username() || self.has_non_empty_password()
    }

    /// Whether the username is not empty: ada `has_non_empty_username`
    /// (`url_aggregator-inl.h:779-782`).
    pub fn has_non_empty_username(&self) -> bool {
        u64::from(self.components.protocol_end) + 2 < u64::from(self.components.username_end)
    }

    /// Whether the password is not empty: ada `has_non_empty_password`
    /// (`url_aggregator-inl.h:784-787`).
    pub fn has_non_empty_password(&self) -> bool {
        self.components.host_start > self.components.username_end
    }

    /// Whether there is a password, empty or not: ada `has_password`
    /// (`url_aggregator-inl.h:789-794`).
    pub fn has_password(&self) -> bool {
        self.components.host_start > self.components.username_end
            && self.byte(ix(self.components.username_end)) == b':'
    }

    /// Whether there is a host and it is empty: ada `has_empty_hostname`
    /// (`url_aggregator-inl.h:796-807`).
    pub fn has_empty_hostname(&self) -> bool {
        if !self.has_hostname() {
            return false;
        }
        let c = &self.components;
        if c.host_start == c.host_end {
            return true;
        }
        if u64::from(c.host_end) > u64::from(c.host_start) + 1 {
            return false;
        }
        c.username_end != c.host_start
    }

    /// Whether there is a host, empty or not: ada `has_hostname`
    /// (`url_aggregator-inl.h:809-811`).
    pub fn has_hostname(&self) -> bool {
        self.has_authority()
    }

    /// Whether there is a port: ada `has_port` (`url_aggregator-inl.h:813-818`).
    pub fn has_port(&self) -> bool {
        self.has_hostname() && self.components.pathname_start != self.components.host_end
    }

    /// Whether there is a fragment, empty or not: ada `has_hash`
    /// (`url_aggregator-inl.h:713-716`).
    pub fn has_hash(&self) -> bool {
        self.components.hash_start != OMITTED
    }

    /// Whether there is a query, empty or not: ada `has_search`
    /// (`url_aggregator-inl.h:718-721`).
    pub fn has_search(&self) -> bool {
        self.components.search_start != OMITTED
    }

    /// Whether the path is opaque, as in `mailto:x` (no `/` after the scheme): ada's public
    /// field `url_base::has_opaque_path` (`url_base.h:64`), which node reads.
    pub fn has_opaque_path(&self) -> bool {
        self.has_opaque_path
    }
}

/// ada `url_aggregator::to_string` (`url_aggregator.cpp:1024-1115`): a JSON-like text of the
/// buffer, the parts and the 8 numbers, for debugging (ada's `operator<<` prints it,
/// `url_aggregator-inl.h:1116-1119`).
impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut answer: Vec<u8> = Vec::new();
        let field = |answer: &mut Vec<u8>, name: &str, value: &[u8]| {
            answer.extend_from_slice(b"\t\"");
            answer.extend_from_slice(name.as_bytes());
            answer.extend_from_slice(b"\":\"");
            helpers::encode_json(value, answer);
            answer.extend_from_slice(b"\",\n");
        };
        answer.extend_from_slice(b"{\n");
        field(&mut answer, "buffer", &self.buffer);
        field(&mut answer, "protocol", self.get_protocol());
        if self.has_credentials() {
            field(&mut answer, "username", self.get_username());
            field(&mut answer, "password", self.get_password());
        }
        field(&mut answer, "host", self.get_host());
        field(&mut answer, "path", self.get_pathname());
        answer.extend_from_slice(b"\t\"opaque path\":");
        answer.extend_from_slice(if self.has_opaque_path {
            b"true"
        } else {
            b"false"
        });
        answer.extend_from_slice(b",\n");
        let c = &self.components;
        if c.search_start != OMITTED {
            field(&mut answer, "query", self.get_search());
        }
        if c.hash_start != OMITTED {
            field(&mut answer, "fragment", self.get_hash());
        }
        let numbers = [
            ("protocol_end", c.protocol_end),
            ("username_end", c.username_end),
            ("host_start", c.host_start),
            ("host_end", c.host_end),
            ("port", c.port),
            ("pathname_start", c.pathname_start),
            ("search_start", c.search_start),
            ("hash_start", c.hash_start),
        ];
        for (i, (name, offset)) in numbers.into_iter().enumerate() {
            answer.extend_from_slice(b"\t\"");
            answer.extend_from_slice(name.as_bytes());
            answer.extend_from_slice(b"\":");
            if offset == OMITTED {
                answer.extend_from_slice(b"null");
            } else {
                answer.extend_from_slice(offset.to_string().as_bytes());
            }
            answer.extend_from_slice(if i + 1 == numbers.len() {
                b"\n}"
            } else {
                b",\n"
            });
        }
        f.write_str(&String::from_utf8_lossy(&answer))
    }
}

/// The href, the offsets and the flags (ada has no such text: `Display` is ada's
/// `to_string`).
impl fmt::Debug for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Url")
            .field("href", &String::from_utf8_lossy(&self.buffer))
            .field("components", &self.components)
            .field("scheme_type", &self.scheme_type)
            .field("host_type", &self.host_type)
            .field("has_opaque_path", &self.has_opaque_path)
            .field("max_len", &self.max_len)
            .finish()
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used)]
mod tests {
    use super::*;

    const OM: u32 = OMITTED;

    /// A URL from its href and its offsets `[protocol_end, username_end, host_start,
    /// host_end, port, pathname_start, search_start, hash_start]`; it must validate.
    fn mk(href: &str, c: [u32; 8], t: SchemeType, opaque: bool) -> Url {
        let [
            protocol_end,
            username_end,
            host_start,
            host_end,
            port,
            pathname_start,
            search_start,
            hash_start,
        ] = c;
        let u = Url {
            buffer: Href::from_slice(href.as_bytes()),
            components: UrlComponents {
                protocol_end,
                username_end,
                host_start,
                host_end,
                port,
                pathname_start,
                search_start,
                hash_start,
            },
            max_len: u32::MAX,
            scheme_type: t,
            host_type: HostType::Default,
            has_opaque_path: opaque,
        };
        assert!(u.validate(), "{href}\n{}", u.to_diagram());
        u
    }

    // The fixtures. Each offset is written out by hand; `mk` checks them with validate().
    fn full() -> Url {
        mk(
            "https://user:pass@example.com:1234/foo/bar?baz#quux",
            [6, 12, 17, 29, 1234, 34, 42, 46],
            SchemeType::Https,
            false,
        )
    }
    fn http() -> Url {
        mk(
            "http://example.com/",
            [5, 7, 7, 18, OM, 18, OM, OM],
            SchemeType::Http,
            false,
        )
    }
    fn foo() -> Url {
        mk(
            "foo://host/path?q#f",
            [4, 6, 6, 10, OM, 10, 15, 17],
            SchemeType::NotSpecial,
            false,
        )
    }
    fn no_authority() -> Url {
        mk(
            "foo:/path",
            [4, 4, 4, 4, OM, 4, OM, OM],
            SchemeType::NotSpecial,
            false,
        )
    }
    fn opaque() -> Url {
        mk(
            "mailto:x@y",
            [7, 7, 7, 7, OM, 7, OM, OM],
            SchemeType::NotSpecial,
            true,
        )
    }
    fn dash_dot() -> Url {
        mk(
            "non-spec:/.//p",
            [9, 9, 9, 9, OM, 11, OM, OM],
            SchemeType::NotSpecial,
            false,
        )
    }
    fn file() -> Url {
        mk(
            "file:///C:/x",
            [5, 7, 7, 7, OM, 7, OM, OM],
            SchemeType::File,
            false,
        )
    }
    fn user_only() -> Url {
        mk(
            "http://a@b/",
            [5, 8, 8, 10, OM, 10, OM, OM],
            SchemeType::Http,
            false,
        )
    }
    fn password_only() -> Url {
        mk(
            "http://:p@h/",
            [5, 7, 9, 11, OM, 11, OM, OM],
            SchemeType::Http,
            false,
        )
    }
    fn with_port() -> Url {
        mk(
            "http://h:8080/p",
            [5, 7, 7, 8, 8080, 13, OM, OM],
            SchemeType::Http,
            false,
        )
    }
    fn search_only() -> Url {
        mk(
            "http://h/p?q",
            [5, 7, 7, 8, OM, 8, 10, OM],
            SchemeType::Http,
            false,
        )
    }
    fn hash_only() -> Url {
        mk(
            "http://h/p#f",
            [5, 7, 7, 8, OM, 8, OM, 10],
            SchemeType::Http,
            false,
        )
    }
    fn empty_host() -> Url {
        mk(
            "foo://",
            [4, 6, 6, 6, OM, 6, OM, OM],
            SchemeType::NotSpecial,
            false,
        )
    }
    fn scheme_only() -> Url {
        mk(
            "foo:",
            [4, 4, 4, 4, OM, 4, OM, OM],
            SchemeType::NotSpecial,
            false,
        )
    }
    fn empty_query_hash() -> Url {
        mk(
            "http://h/?#",
            [5, 7, 7, 8, OM, 8, 9, 10],
            SchemeType::Http,
            false,
        )
    }
    fn host_only() -> Url {
        mk(
            "http://h",
            [5, 7, 7, 8, OM, 8, OM, OM],
            SchemeType::Http,
            false,
        )
    }
    fn foo_host() -> Url {
        mk(
            "foo://host",
            [4, 6, 6, 10, OM, 10, OM, OM],
            SchemeType::NotSpecial,
            false,
        )
    }
    fn file_empty() -> Url {
        mk(
            "file://",
            [5, 7, 7, 7, OM, 7, OM, OM],
            SchemeType::File,
            false,
        )
    }
    fn authority_start() -> Url {
        mk(
            "http://",
            [5, 7, 7, 7, OM, 7, OM, OM],
            SchemeType::Http,
            false,
        )
    }
    fn opaque_spaces() -> Url {
        mk(
            "data:abc  ",
            [5, 5, 5, 5, OM, 5, OM, OM],
            SchemeType::NotSpecial,
            true,
        )
    }
    fn port_443() -> Url {
        mk(
            "http://h:443/p",
            [5, 7, 7, 8, 443, 12, OM, OM],
            SchemeType::Http,
            false,
        )
    }
    fn foo_credentials() -> Url {
        mk(
            "foo://u:p@h:1/",
            [4, 7, 9, 11, 1, 13, OM, OM],
            SchemeType::NotSpecial,
            false,
        )
    }

    /// The 8 parts: protocol, username, password, hostname, port, pathname, search, hash.
    fn parts(u: &Url) -> [String; 8] {
        [
            u.protocol(),
            u.username(),
            u.password(),
            u.hostname(),
            u.port(),
            u.pathname(),
            u.search(),
            u.hash(),
        ]
        .map(String::from)
    }

    /// `u` after an edit: its href, validate(), its 8 parts, and host = hostname[:port].
    #[track_caller]
    fn check(u: &Url, href: &str, want: [&str; 8]) {
        assert_eq!(u.href(), href, "\n{}", u.to_diagram());
        assert!(u.validate(), "{}", u.to_diagram());
        assert_eq!(
            parts(u),
            want.map(String::from),
            "{href}\n{}",
            u.to_diagram()
        );
        let host = if want[4].is_empty() {
            want[3].to_string()
        } else {
            format!("{}:{}", want[3], want[4])
        };
        assert_eq!(u.host(), host, "{href}");
    }

    /// Runs `edit` with a fresh flow; the flow must stay sound.
    #[track_caller]
    fn run(u: &mut Url, edit: impl FnOnce(&mut Url, &mut Flow)) {
        let mut flow = Flow::new();
        edit(u, &mut flow);
        assert!(!flow.too_long, "{}", u.to_diagram());
    }

    #[test]
    fn fixtures_and_getters() {
        let all = [
            (
                full(),
                [
                    "https:",
                    "user",
                    "pass",
                    "example.com",
                    "1234",
                    "/foo/bar",
                    "?baz",
                    "#quux",
                ],
            ),
            (http(), ["http:", "", "", "example.com", "", "/", "", ""]),
            (foo(), ["foo:", "", "", "host", "", "/path", "?q", "#f"]),
            (no_authority(), ["foo:", "", "", "", "", "/path", "", ""]),
            (opaque(), ["mailto:", "", "", "", "", "x@y", "", ""]),
            (dash_dot(), ["non-spec:", "", "", "", "", "//p", "", ""]),
            (file(), ["file:", "", "", "", "", "/C:/x", "", ""]),
            (user_only(), ["http:", "a", "", "b", "", "/", "", ""]),
            (password_only(), ["http:", "", "p", "h", "", "/", "", ""]),
            (with_port(), ["http:", "", "", "h", "8080", "/p", "", ""]),
            (search_only(), ["http:", "", "", "h", "", "/p", "?q", ""]),
            (hash_only(), ["http:", "", "", "h", "", "/p", "", "#f"]),
            (empty_host(), ["foo:", "", "", "", "", "", "", ""]),
            (scheme_only(), ["foo:", "", "", "", "", "", "", ""]),
            // "?" and "#" alone read as empty.
            (empty_query_hash(), ["http:", "", "", "h", "", "/", "", ""]),
            (foo_credentials(), ["foo:", "u", "p", "h", "1", "/", "", ""]),
        ];
        for (u, want) in all {
            let href = u.href().to_string();
            check(&u, &href, want);
            assert_eq!(u.as_bytes(), href.as_bytes());
            assert_eq!(u.get_href(), href.as_bytes());
            assert_eq!(u.get_href_size(), href.len());
            assert_eq!(u.get_pathname_length() as usize, want[5].len());
            assert_eq!(u.retrieve_base_port(), u.components.port);
            assert_eq!(u.components(), &u.components);
            assert_eq!(u.max_input_length(), u32::MAX);
        }
        assert_eq!(full().scheme_type(), SchemeType::Https);
        assert!(empty_query_hash().has_search() && empty_query_hash().has_hash());
    }

    #[test]
    fn has_tests_per_fixture() {
        // credentials, non-empty username, non-empty password, password, empty hostname,
        // hostname, port, hash, search, authority, dash dot, cannot have credentials or port
        let all: [(Url, [bool; 12]); 10] = [
            (
                full(),
                [
                    true, true, true, true, false, true, true, true, true, true, false, false,
                ],
            ),
            (
                http(),
                [
                    false, false, false, false, false, true, false, false, false, true, false,
                    false,
                ],
            ),
            (no_authority(), [false; 12].map(|_| false)).map_last(true),
            (
                dash_dot(),
                [
                    false, false, false, false, false, false, false, false, false, false, true,
                    true,
                ],
            ),
            (
                file(),
                [
                    false, false, false, false, true, true, false, false, false, true, false, true,
                ],
            ),
            (
                user_only(),
                [
                    true, true, false, false, false, true, false, false, false, true, false, false,
                ],
            ),
            (
                password_only(),
                [
                    true, false, true, true, false, true, false, false, false, true, false, false,
                ],
            ),
            (
                with_port(),
                [
                    false, false, false, false, false, true, true, false, false, true, false, false,
                ],
            ),
            (
                empty_host(),
                [
                    false, false, false, false, true, true, false, false, false, true, false, true,
                ],
            ),
            (
                empty_query_hash(),
                [
                    false, false, false, false, false, true, false, true, true, true, false, false,
                ],
            ),
        ];
        for (u, want) in all {
            let have = [
                u.has_credentials(),
                u.has_non_empty_username(),
                u.has_non_empty_password(),
                u.has_password(),
                u.has_empty_hostname(),
                u.has_hostname(),
                u.has_port(),
                u.has_hash(),
                u.has_search(),
                u.has_authority(),
                u.has_dash_dot(),
                u.cannot_have_credentials_or_port(),
            ];
            assert_eq!(have, want, "{}", u.href());
        }
        // A file URL cannot have credentials or a port even with a host.
        let f = mk(
            "file://h/",
            [5, 7, 7, 8, OM, 8, OM, OM],
            SchemeType::File,
            false,
        );
        assert!(f.cannot_have_credentials_or_port());
        assert!(!http().is_at_path() && host_only().is_at_path());
        // Only an empty host after the credentials reads as empty.
        let at_empty = mk(
            "http://:p@/",
            [5, 7, 9, 10, OM, 10, OM, OM],
            SchemeType::Http,
            false,
        );
        assert!(at_empty.has_empty_hostname());
    }

    /// `[false; 12]` with its last value set (a test table helper).
    trait MapLast {
        fn map_last(self, v: bool) -> Self;
    }
    impl MapLast for (Url, [bool; 12]) {
        fn map_last(mut self, v: bool) -> Self {
            self.1[11] = v;
            self
        }
    }

    #[test]
    fn url_base_and_host_type() {
        assert!(full().is_special() && !foo().is_special() && file().is_special());
        assert_eq!(full().get_special_port(), 443);
        assert_eq!(http().scheme_default_port(), 80);
        assert_eq!(foo().get_special_port(), 0);
        assert_eq!(file().scheme_default_port(), 0);
        // ada url_host_type: DEFAULT 0, IPV4 1, IPV6 2.
        assert_eq!(
            [HostType::Default, HostType::Ipv4, HostType::Ipv6].map(|h| h as u8),
            [0, 1, 2]
        );
        assert_eq!(HostType::default(), HostType::Default);
        let u = Url::new(77);
        assert_eq!(u.max_input_length(), 77);
        assert_eq!(u.components, UrlComponents::default());
        assert_eq!(
            (
                u.scheme_type,
                u.host_type,
                u.has_opaque_path,
                u.buffer.len()
            ),
            (SchemeType::NotSpecial, HostType::Default, false, 0)
        );
        assert!(u.validate());
        // Lever UP-29 (by design): the inline href (128 bytes) in place of a `Vec` (24).
        #[cfg(target_pointer_width = "64")]
        assert_eq!(size_of::<Url>(), 168);
    }

    #[test]
    fn offset_helpers() {
        assert_eq!(MAX_OFFSET, 0xFFFF_FFFE);
        let mut flow = Flow::new();
        assert_eq!(moved(10, 5, &mut flow), 15);
        assert_eq!(moved(10, -10, &mut flow), 0);
        assert_eq!(moved(OMITTED, 5, &mut flow), OMITTED);
        assert_eq!(moved(OMITTED, -5, &mut flow), OMITTED);
        assert_eq!(moved(MAX_OFFSET - 1, 1, &mut flow), MAX_OFFSET);
        assert_eq!(offset_of(MAX_OFFSET as usize, &mut flow), MAX_OFFSET);
        let mut o = 7;
        shift(&mut o, -3, &mut flow);
        assert_eq!(o, 4);
        let mut o = OMITTED;
        shift(&mut o, 3, &mut flow);
        assert_eq!(o, OMITTED);
        assert!(!flow.too_long);
        // Below 0: the flow breaks, the offset stays.
        let mut flow = Flow::new();
        assert_eq!(moved(3, -4, &mut flow), 3);
        assert!(flow.too_long);
        // Past the bound (OMITTED itself is not an offset).
        let mut flow = Flow::new();
        assert_eq!(moved(MAX_OFFSET, 1, &mut flow), MAX_OFFSET);
        assert!(flow.too_long);
        let mut flow = Flow::new();
        assert_eq!(moved(1, i64::MAX, &mut flow), 1);
        assert!(flow.too_long);
        let mut flow = Flow::new();
        assert_eq!(moved(1, i64::MIN, &mut flow), 1);
        assert!(flow.too_long);
        // A length above the bound.
        let mut flow = Flow::with_max_offset(20);
        assert_eq!(offset_of(20, &mut flow), 20);
        assert!(!flow.too_long);
        assert_eq!(offset_of(21, &mut flow), 20);
        assert!(flow.too_long);
        let mut flow = Flow::new();
        if let Ok(big) = usize::try_from(u64::from(u32::MAX)) {
            offset_of(big, &mut flow);
            assert!(flow.too_long);
        }
        // The read helpers.
        assert_eq!(span(3, 10), 7);
        assert_eq!(span(10, 3), -7);
        assert_eq!(ix_add(7, 2), 9);
        assert_eq!(delta(2, 5), -3);
        assert_eq!(len_i64(9), 9);
    }

    /// The form of `offsets_of` before lever UP-15 (any order: the bound of the largest, then
    /// one `u32::try_from` per position).
    fn offsets_of_any_order<const N: usize>(positions: [usize; N], flow: &mut Flow) -> [u32; N] {
        let last = positions.iter().copied().max().unwrap_or(0);
        let bound = offset_of(last, flow);
        positions.map(|p| u32::try_from(p).unwrap_or(bound))
    }

    /// `offsets_of` (DL URL-SPEED-P3; positions in order since lever UP-15) against one
    /// `offset_of` per position: the same offsets, and the flow breaks exactly when one
    /// position is past the bound. Against its form before UP-15: the same values and flow in
    /// every case, a flow broken before the call too.
    #[test]
    fn offsets_of_equals_one_offset_of_each() {
        for bound in [0, 5, 20] {
            for a in 0..=22usize {
                for b in [0, 3, 21, 22] {
                    let (lo, hi) = (a.min(b), a.max(b));
                    for positions in [[lo, lo, hi], [lo, hi, hi]] {
                        let mut each_flow = Flow::with_max_offset(bound);
                        let each = positions.map(|p| offset_of(p, &mut each_flow));
                        let mut all_flow = Flow::with_max_offset(bound);
                        let all = offsets_of(positions, &mut all_flow);
                        assert_eq!(
                            all_flow.too_long, each_flow.too_long,
                            "{positions:?} {bound}"
                        );
                        if !each_flow.too_long {
                            assert_eq!(all, each, "{positions:?} {bound}");
                        }
                        for broken in [false, true] {
                            let mut old_flow = Flow::with_max_offset(bound);
                            old_flow.too_long = broken;
                            let mut new_flow = Flow::with_max_offset(bound);
                            new_flow.too_long = broken;
                            let old = offsets_of_any_order(positions, &mut old_flow);
                            let new = offsets_of(positions, &mut new_flow);
                            assert_eq!(new, old, "{positions:?} {bound} {broken}");
                            assert_eq!(new_flow.too_long, old_flow.too_long);
                        }
                    }
                }
            }
        }
        let mut flow = Flow::new();
        assert_eq!(offsets_of([], &mut flow), [0u32; 0]);
        assert!(!flow.too_long);
        if let Ok(big) = usize::try_from(u64::from(u32::MAX) + 1) {
            let mut flow = Flow::new();
            let got = offsets_of([3, big], &mut flow);
            assert!(flow.too_long);
            assert_eq!(got, [3, MAX_OFFSET]);
        }
    }

    /// One edit of the P-1 test: `edit` puts `text` into the part `span` of the base URL.
    struct Case {
        name: &'static str,
        base: fn() -> Url,
        /// The bytes of the href the edit replaces.
        span: fn(&Url) -> (usize, usize),
        edit: fn(&mut Url, &[u8], &mut Flow),
        /// The index of the part in `parts` that the edit changes.
        part: usize,
        /// The part's text for an edit text (`?` + query, `#` + fragment, scheme + `:`).
        shown: fn(&str) -> String,
        /// A shorter, an equal and a longer text.
        texts: [&'static str; 3],
    }

    fn same(t: &str) -> String {
        t.to_string()
    }

    fn port_of(t: &[u8]) -> u32 {
        std::str::from_utf8(t).unwrap().parse().unwrap()
    }

    fn cases() -> Vec<Case> {
        vec![
            Case {
                name: "update_base_hostname (credentials)",
                base: full,
                span: |u| (ix(u.components.host_start) + 1, ix(u.components.host_end)),
                edit: |u, t, f| u.update_base_hostname(t, f),
                part: 3,
                shown: same,
                texts: ["ex.com", "example.org", "www.example.com"],
            },
            Case {
                name: "update_base_hostname (no path)",
                base: foo_host,
                span: |u| (ix(u.components.host_start), ix(u.components.host_end)),
                edit: |u, t, f| u.update_base_hostname(t, f),
                part: 3,
                shown: same,
                texts: ["h", "abcd", "longer.host"],
            },
            Case {
                name: "update_host_to_base_host",
                base: http,
                span: |u| (ix(u.components.host_start), ix(u.components.host_end)),
                edit: |u, t, f| u.update_host_to_base_host(t, f),
                part: 3,
                shown: same,
                texts: ["e.com", "example.org", "www.example.com"],
            },
            Case {
                name: "update_base_username",
                base: full,
                span: |u| {
                    (
                        ix(u.components.protocol_end) + 2,
                        ix(u.components.username_end),
                    )
                },
                edit: |u, t, f| u.update_base_username(t, f),
                part: 1,
                shown: same,
                texts: ["u", "abcd", "username"],
            },
            Case {
                name: "update_base_password",
                base: full,
                span: |u| {
                    (
                        ix(u.components.username_end) + 1,
                        ix(u.components.host_start),
                    )
                },
                edit: |u, t, f| u.update_base_password(t, f),
                part: 2,
                shown: same,
                texts: ["p", "word", "password"],
            },
            Case {
                name: "update_base_port",
                base: full,
                span: |u| {
                    (
                        ix(u.components.host_end) + 1,
                        ix(u.components.pathname_start),
                    )
                },
                edit: |u, t, f| u.update_base_port(port_of(t), f),
                part: 4,
                shown: same,
                texts: ["1", "4321", "65535"],
            },
            Case {
                name: "update_base_pathname",
                base: full,
                span: |u| {
                    (
                        ix(u.components.pathname_start),
                        ix(u.components.search_start),
                    )
                },
                edit: |u, t, f| u.update_base_pathname(t, f),
                part: 5,
                shown: same,
                texts: ["/", "/abc/xyz", "/a/b/c/d/e/f"],
            },
            Case {
                name: "update_base_pathname (path at the end)",
                base: http,
                span: |u| (ix(u.components.pathname_start), u.buffer.len()),
                edit: |u, t, f| u.update_base_pathname(t, f),
                part: 5,
                shown: same,
                // The base path "/" is 1 byte: no shorter path keeps the '/'.
                texts: ["/", "/", "/longer/path"],
            },
            Case {
                name: "update_base_search",
                base: full,
                span: |u| {
                    (
                        ix(u.components.search_start) + 1,
                        ix(u.components.hash_start),
                    )
                },
                edit: |u, t, f| u.update_base_search(t, f),
                part: 6,
                shown: |t| format!("?{t}"),
                texts: ["q", "abc", "longer=query"],
            },
            Case {
                name: "update_base_search (no hash)",
                base: search_only,
                span: |u| (ix(u.components.search_start) + 1, u.buffer.len()),
                edit: |u, t, f| u.update_base_search(t, f),
                part: 6,
                shown: |t| format!("?{t}"),
                texts: ["q", "x", "longer"],
            },
            Case {
                name: "update_base_search_encoded",
                base: full,
                span: |u| {
                    (
                        ix(u.components.search_start) + 1,
                        ix(u.components.hash_start),
                    )
                },
                edit: |u, t, f| {
                    u.update_base_search_encoded(
                        t,
                        &character_sets::SPECIAL_QUERY_PERCENT_ENCODE,
                        f,
                    );
                },
                part: 6,
                shown: |t| format!("?{t}"),
                texts: ["q", "abc", "longer=query"],
            },
            Case {
                name: "update_base_search_encoded (no hash)",
                base: search_only,
                span: |u| (ix(u.components.search_start) + 1, u.buffer.len()),
                edit: |u, t, f| {
                    u.update_base_search_encoded(t, &character_sets::QUERY_PERCENT_ENCODE, f);
                },
                part: 6,
                shown: |t| format!("?{t}"),
                texts: ["", "x", "longer"],
            },
            Case {
                name: "update_unencoded_base_hash",
                base: full,
                span: |u| (ix(u.components.hash_start) + 1, u.buffer.len()),
                edit: |u, t, f| u.update_unencoded_base_hash(t, f),
                part: 7,
                shown: |t| format!("#{t}"),
                texts: ["h", "abcd", "fragment"],
            },
            Case {
                name: "set_scheme",
                base: full,
                span: |u| (0, ix(u.components.protocol_end) - 1),
                edit: |u, t, f| u.set_scheme(t, f),
                part: 0,
                shown: |t| format!("{t}:"),
                texts: ["ws", "abcde", "scheme"],
            },
            Case {
                name: "set_scheme_from_view_with_colon",
                base: full,
                span: |u| (0, ix(u.components.protocol_end)),
                edit: |u, t, f| u.set_scheme_from_view_with_colon(t, f),
                part: 0,
                shown: same,
                texts: ["ws:", "wxyzs:", "scheme:"],
            },
        ]
    }

    /// R38 rule P-1: every buffer edit with a shorter, an equal and a longer text. The href
    /// must be the base href with the span replaced, the other parts must stay, validate()
    /// must hold, and the edit back to the old text must give the base URL again (every
    /// offset included).
    #[test]
    fn p1_shorter_equal_longer() {
        for case in cases() {
            let base = (case.base)();
            let (s, e) = (case.span)(&base);
            let old = base.buffer[s..e].to_vec();
            let lengths = case.texts.map(str::len);
            assert!(
                lengths[0] <= old.len() && lengths[1] == old.len() && lengths[2] > old.len(),
                "{}: the texts are shorter, equal, longer than {:?}",
                case.name,
                String::from_utf8_lossy(&old)
            );
            for text in case.texts {
                let mut u = base.clone();
                run(&mut u, |u, f| (case.edit)(u, text.as_bytes(), f));
                let want = [&base.buffer[..s], text.as_bytes(), &base.buffer[e..]].concat();
                assert_eq!(
                    u.href(),
                    String::from_utf8(want).unwrap(),
                    "{} {text:?}\n{}",
                    case.name,
                    u.to_diagram()
                );
                assert!(u.validate(), "{} {text:?}\n{}", case.name, u.to_diagram());
                let mut want_parts = parts(&base);
                want_parts[case.part] = (case.shown)(text);
                if case.part == 6 && text.is_empty() {
                    // An empty query reads as "".
                    want_parts[6] = String::new();
                }
                assert_eq!(parts(&u), want_parts, "{} {text:?}", case.name);
                // Back to the old text: the base URL, every offset included.
                run(&mut u, |u, f| (case.edit)(u, &old, f));
                assert_eq!(
                    u,
                    base,
                    "{} {text:?} and back\n{}",
                    case.name,
                    u.to_diagram()
                );
            }
        }
    }

    #[test]
    fn replace_and_resize_cases() {
        // (start, end, input) on "abcdef" -> (buffer, change)
        let all: [(usize, usize, &str, &str, i64); 7] = [
            (2, 2, "XY", "abXYcdef", 2),   // insert (an empty range)
            (2, 4, "XY", "abXYef", 0),     // overwrite, same length
            (2, 4, "", "abef", -2),        // erase
            (1, 5, "X", "aXf", -3),        // shorter
            (1, 3, "WXYZ", "aWXYZdef", 2), // longer
            (0, 6, "", "", -6),            // everything
            (6, 6, "gh", "abcdefgh", 2),   // at the end
        ];
        for (start, end, input, want, change) in all {
            let mut u = Url::new(u32::MAX);
            u.buffer = Href::from_slice(b"abcdef");
            assert_eq!(u.replace_and_resize(start, end, input.as_bytes()), change);
            assert_eq!(
                u.buffer.as_slice(),
                want.as_bytes(),
                "{start}..{end} {input:?}"
            );
        }
    }

    #[test]
    fn buffer_primitives_clamp() {
        let mut u = Url::new(u32::MAX);
        u.buffer = Href::from_slice(b"abc");
        u.insert_at(10, b"Z");
        assert_eq!(u.buffer.as_slice(), b"abcZ");
        u.insert_byte_and(1, b'?', b"xy");
        assert_eq!(u.buffer.as_slice(), b"a?xybcZ");
        u.insert_byte_and(99, b'#', b"");
        assert_eq!(u.buffer.as_slice(), b"a?xybcZ#");
        u.erase_range(5, 99);
        assert_eq!(u.buffer.as_slice(), b"a?xyb");
        u.erase_range(3, 1);
        assert_eq!(u.buffer.as_slice(), b"a?xyb");
        u.erase_range(0, 2);
        assert_eq!(u.buffer.as_slice(), b"xyb");
        assert_eq!((u.byte(0), u.byte(3), u.byte(usize::MAX)), (b'x', 0, 0));
        u.reserve(100);
        assert!(u.buffer.capacity() >= 100);
        u.reserve(1);
        assert_eq!(u.buffer.as_slice(), b"xyb");
    }

    /// The port text of `update_base_port` is ada's `":" + std::to_string(port)` for every
    /// digit count of a `u32`.
    #[test]
    fn colon_and_digits_is_decimal() {
        let mut ports = vec![
            0u32,
            1,
            9,
            10,
            80,
            99,
            100,
            443,
            5432,
            65535,
            65536,
            u32::MAX - 1,
            u32::MAX,
        ];
        let mut p = 1u32;
        while let Some(next) = p.checked_mul(10) {
            ports.extend([p - 1, p, p + 1]);
            p = next;
        }
        for port in ports {
            let mut text = [0u8; 11];
            assert_eq!(
                colon_and_digits(port, &mut text),
                format!(":{port}").as_bytes(),
                "{port}"
            );
        }
    }

    /// `replace_range` against `Vec::splice` (the form it replaced) on every position pair,
    /// clamped and reversed ones too, for buffers of 0 to 5 bytes and 2 parts of 0 to 3 bytes.
    #[test]
    fn replace_range_is_splice() {
        let parts: [&[u8]; 4] = [b"", b"P", b"QR", b"STU"];
        for len in 0..6usize {
            let base: Vec<u8> = (b'a'..).take(len).collect();
            for start in 0..len + 2 {
                for end in 0..len + 2 {
                    for first in parts {
                        for second in parts {
                            let mut got = Href::from_slice(&base);
                            replace_range(&mut got, start, end, first, second);
                            let e = end.min(len);
                            let s = start.min(e);
                            let mut want = base.clone();
                            want.splice(s..e, first.iter().chain(second).copied());
                            assert_eq!(
                                got.as_slice(),
                                want.as_slice(),
                                "{len} {start}..{end} {first:?} {second:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    /// The reserve is a hint: a size past what a `Vec` can hold (`isize::MAX` bytes; on wasm32
    /// the parser's size for an input of 1 GiB or more) leaves the buffer as it was, with no
    /// panic. The sizes past `isize::MAX` stand for the wasm32 case on any target, and
    /// `try_reserve` refuses them before it allocates. Lever UP-29 (by design): the href is an
    /// `Href`; inline (the first loop) a hint up to 252 bytes keeps it inline, on the heap (the
    /// second) the `Vec` rule holds.
    #[test]
    fn reserve_hint_past_the_target_limit() {
        for mut buffer in [Href::from_slice(b"xyb"), Href::Heap(b"xyb".to_vec())] {
            let capacity = buffer.capacity();
            for size in [usize::MAX, isize::MAX.unsigned_abs() + 1] {
                reserve_hint(&mut buffer, size);
                assert_eq!(buffer.as_slice(), b"xyb", "{size}");
                assert_eq!(buffer.capacity(), capacity, "{size}");
            }
            reserve_hint(&mut buffer, 64);
            assert!(buffer.capacity() >= 64);
            reserve_hint(&mut buffer, 1);
            assert_eq!(buffer.as_slice(), b"xyb");
        }
        let mut inline = Href::from_slice(b"xyb");
        reserve_hint(&mut inline, 252);
        assert!(!inline.is_heap());
        reserve_hint(&mut inline, 253);
        assert!(inline.is_heap() && inline.capacity() == 253 && inline.as_slice() == b"xyb");
    }

    #[test]
    fn hostname_goldens() {
        // No authority: the "//" comes first.
        let mut u = no_authority();
        run(&mut u, |u, f| u.update_base_hostname(b"h", f));
        check(
            &u,
            "foo://h/path",
            ["foo:", "", "", "h", "", "/path", "", ""],
        );
        // An empty host after the credentials keeps the '@'.
        let mut u = password_only();
        run(&mut u, |u, f| u.update_base_hostname(b"", f));
        check(&u, "http://:p@/", ["http:", "", "p", "", "", "/", "", ""]);
        // A file URL takes the host as it is, empty or not.
        let mut u = file();
        run(&mut u, |u, f| u.update_host_to_base_host(b"", f));
        assert_eq!(u, file());
        run(&mut u, |u, f| u.update_host_to_base_host(b"srv", f));
        check(
            &u,
            "file://srv/C:/x",
            ["file:", "", "", "srv", "", "/C:/x", "", ""],
        );
        // Not special, empty input: the host is cleared ...
        let mut u = foo();
        run(&mut u, |u, f| u.update_host_to_base_host(b"", f));
        check(
            &u,
            "foo:///path?q#f",
            ["foo:", "", "", "", "", "/path", "?q", "#f"],
        );
        // ... or the "/." of a host-less URL becomes an empty authority ...
        let mut u = dash_dot();
        run(&mut u, |u, f| u.update_host_to_base_host(b"", f));
        check(
            &u,
            "non-spec:////p",
            ["non-spec:", "", "", "", "", "//p", "", ""],
        );
        assert!(u.has_hostname() && !u.has_dash_dot());
        // ... or nothing changes.
        let mut u = no_authority();
        run(&mut u, |u, f| u.update_host_to_base_host(b"", f));
        assert_eq!(u, no_authority());
    }

    #[test]
    fn credential_goldens() {
        // A username on a URL with none adds the '@'.
        let mut u = http();
        run(&mut u, |u, f| u.update_base_username(b"u", f));
        check(
            &u,
            "http://u@example.com/",
            ["http:", "u", "", "example.com", "", "/", "", ""],
        );
        // An empty username with no password removes the '@'.
        let mut u = user_only();
        run(&mut u, |u, f| u.update_base_username(b"", f));
        check(&u, "http://b/", ["http:", "", "", "b", "", "/", "", ""]);
        // An empty username with a password keeps it.
        let mut u = full();
        run(&mut u, |u, f| u.update_base_username(b"", f));
        check(
            &u,
            "https://:pass@example.com:1234/foo/bar?baz#quux",
            [
                "https:",
                "",
                "pass",
                "example.com",
                "1234",
                "/foo/bar",
                "?baz",
                "#quux",
            ],
        );
        // A username with no authority adds "//".
        let mut u = no_authority();
        run(&mut u, |u, f| u.update_base_username(b"u", f));
        assert_eq!(u.href(), "foo://u@/path");
        assert!(u.validate());
        // A password on a URL with none adds ':' and '@'.
        let mut u = http();
        run(&mut u, |u, f| u.update_base_password(b"p", f));
        check(
            &u,
            "http://:p@example.com/",
            ["http:", "", "p", "example.com", "", "/", "", ""],
        );
        let mut u = user_only();
        run(&mut u, |u, f| u.update_base_password(b"pw", f));
        check(
            &u,
            "http://a:pw@b/",
            ["http:", "a", "pw", "b", "", "/", "", ""],
        );
        // An empty password: the ':' goes, and the '@' too when the username is empty.
        let mut u = full();
        run(&mut u, |u, f| u.update_base_password(b"", f));
        check(
            &u,
            "https://user@example.com:1234/foo/bar?baz#quux",
            [
                "https:",
                "user",
                "",
                "example.com",
                "1234",
                "/foo/bar",
                "?baz",
                "#quux",
            ],
        );
        let mut u = password_only();
        run(&mut u, |u, f| u.update_base_password(b"", f));
        check(&u, "http://h/", ["http:", "", "", "h", "", "/", "", ""]);
        // clear_password keeps the '@'.
        let mut u = password_only();
        run(&mut u, |u, f| u.clear_password(f));
        assert_eq!(u.href(), "http://@h/");
        assert!(u.validate() && !u.has_credentials());
        let mut u = http();
        run(&mut u, |u, f| u.clear_password(f));
        assert_eq!(u, http());
    }

    /// The authority state of the parser: the credentials are appended before the host.
    #[test]
    fn append_credentials_goldens() {
        let mut u = authority_start();
        run(&mut u, |u, f| u.append_base_username(b"us", f));
        check(&u, "http://us@", ["http:", "us", "", "", "", "", "", ""]);
        run(&mut u, |u, f| u.append_base_username(b"er", f));
        check(
            &u,
            "http://user@",
            ["http:", "user", "", "", "", "", "", ""],
        );
        run(&mut u, |u, f| u.append_base_username(b"", f));
        check(
            &u,
            "http://user@",
            ["http:", "user", "", "", "", "", "", ""],
        );
        run(&mut u, |u, f| u.append_base_password(b"pa", f));
        check(
            &u,
            "http://user:pa@",
            ["http:", "user", "pa", "", "", "", "", ""],
        );
        run(&mut u, |u, f| u.append_base_password(b"ss", f));
        check(
            &u,
            "http://user:pass@",
            ["http:", "user", "pass", "", "", "", "", ""],
        );
        run(&mut u, |u, f| u.append_base_password(b"", f));
        run(&mut u, |u, f| u.append_base_password(b"%40", f));
        check(
            &u,
            "http://user:pass%40@",
            ["http:", "user", "pass%40", "", "", "", "", ""],
        );
        run(&mut u, |u, f| u.update_base_hostname(b"h", f));
        check(
            &u,
            "http://user:pass%40@h",
            ["http:", "user", "pass%40", "h", "", "", "", ""],
        );
        // A password first, with an empty username.
        let mut u = authority_start();
        run(&mut u, |u, f| u.append_base_password(b"p", f));
        check(&u, "http://:p@", ["http:", "", "p", "", "", "", "", ""]);
        // On a URL with no authority, the "//" comes first.
        let mut u = scheme_only();
        run(&mut u, |u, f| u.append_base_username(b"x", f));
        check(&u, "foo://x@", ["foo:", "x", "", "", "", "", "", ""]);
    }

    #[test]
    fn update_base_authority_goldens() {
        // (base, the URL after copy_scheme + update_base_authority + update_host_to_base_host)
        let all: [(Url, &str, &str); 5] = [
            (
                full(),
                "https://user:pass",
                "https://user:pass@example.com:1234",
            ),
            (http(), "http://", "http://example.com"),
            (user_only(), "http://a", "http://a@b"),
            (password_only(), "http://:p", "http://:p@h"),
            (no_authority(), "foo:", "foo:"),
        ];
        for (base, after_authority, after_host) in all {
            let mut u = Url::new(u32::MAX);
            run(&mut u, |u, f| u.copy_scheme(&base, f));
            assert_eq!(u.get_protocol(), base.get_protocol());
            assert_eq!(u.scheme_type, base.scheme_type);
            run(&mut u, |u, f| {
                u.update_base_authority(base.get_href(), base.components(), f);
            });
            assert_eq!(u.href(), after_authority, "{}", u.to_diagram());
            assert!(u.validate(), "{}", u.to_diagram());
            assert_eq!(u.username(), base.username());
            assert_eq!(u.password(), base.password());
            run(&mut u, |u, f| {
                u.update_host_to_base_host(base.get_hostname(), f)
            });
            run(&mut u, |u, f| {
                u.update_base_port(base.retrieve_base_port(), f)
            });
            assert_eq!(u.href(), after_host, "{}", u.to_diagram());
            assert!(u.validate(), "{}", u.to_diagram());
            assert_eq!(
                (u.username(), u.password(), u.hostname()),
                (base.username(), base.password(), base.hostname())
            );
        }
        // ada calls it only when protocol_end == host_start (just after copy_scheme). Off that
        // path, ada's arithmetic is kept as it is: `diff` starts as the erased length (2 for
        // "//") and is both the insert position and the shift, so "user" goes in at
        // 6 + 2 + 2 = 10, ':' at 14, "pass" at 15, host_start becomes 8 + 13 = 21, and the
        // byte at the base's host_start (17) is 's', so an '@' goes in at 21.
        let base = full();
        let mut u = mk(
            "https://www.example.org/foo/bar/baz",
            [6, 8, 8, 23, OM, 23, OM, OM],
            SchemeType::Https,
            false,
        );
        let mut flow = Flow::new();
        u.update_base_authority(base.get_href(), base.components(), &mut flow);
        assert_eq!(u.href(), "https://wwuser:passw.@example.org/foo/bar/baz");
        assert_eq!(
            (u.components.username_end, u.components.host_start),
            (14, 21)
        );
    }

    /// Step S4: `copy_base_prefix` is the 6 calls of ada, for every fixture with an authority and
    /// each of its 3 ends: the path start, the query start (or the end) and the fragment start.
    #[test]
    fn copy_base_prefix_equals_the_calls_of_ada() {
        let mut copies = 0;
        for base in [
            full(),
            http(),
            foo(),
            file(),
            user_only(),
            password_only(),
            with_port(),
            search_only(),
            hash_only(),
            empty_host(),
            empty_query_hash(),
            host_only(),
            port_443(),
            foo_credentials(),
        ] {
            let c = *base.components();
            let len = base.buffer.len();
            let or_end = |at: u32| if at == OM { len } else { ix(at) };
            for (end, path, search) in [
                (ix(c.pathname_start), false, false),
                (
                    or_end(c.search_start).min(or_end(c.hash_start)),
                    true,
                    false,
                ),
                (or_end(c.hash_start), true, true),
            ] {
                let mut want = Url::new(u32::MAX);
                run(&mut want, |u, f| u.copy_scheme(&base, f));
                run(&mut want, |u, f| {
                    u.update_base_authority(base.get_href(), base.components(), f);
                    u.update_host_to_base_host(base.get_hostname(), f);
                    u.update_base_port(base.retrieve_base_port(), f);
                });
                if path {
                    run(&mut want, |u, f| {
                        u.update_base_pathname(base.get_pathname(), f)
                    });
                }
                if search && c.search_start != OM {
                    let s = base.get_search();
                    run(&mut want, |u, f| {
                        u.update_base_search(if s.is_empty() { b"?" } else { s }, f);
                    });
                }
                // From an empty URL and from one with a scheme (the 2 states of the parser).
                let mut with_scheme = Url::new(u32::MAX);
                run(&mut with_scheme, |u, f| u.copy_scheme(&base, f));
                for mut u in [Url::new(u32::MAX), with_scheme] {
                    run(&mut u, |u, f| u.copy_base_prefix(&base, end, f));
                    assert_eq!(u, want, "{} to {end}\n{}", base.href(), u.to_diagram());
                    copies += 1;
                }
            }
        }
        assert_eq!(copies, 14 * 3 * 2);
    }

    /// Steps S4 and S8: the appended forms of the scheme, the credentials and the host against the
    /// edits in the middle of a buffer that ada makes (here: with the path "/x" after them).
    #[test]
    fn appended_parts_equal_the_edits() {
        for (username, password) in [("", ""), ("u", ""), ("", "p"), ("u:@", "p @/"), ("%4", ":")] {
            for host in ["", "h", "example.com"] {
                let mut u = Url::new(u32::MAX);
                run(&mut u, |u, f| u.set_scheme(b"https", f));
                assert_eq!(u, {
                    let mut other = Url::new(u32::MAX);
                    run(&mut other, |u, f| u.copy_scheme(&full(), f));
                    other
                });
                run(&mut u, |u, f| {
                    u.write_credentials(username.as_bytes(), password.as_bytes(), f);
                });
                run(&mut u, |u, f| u.update_base_hostname(host.as_bytes(), f));

                let mut edits = Url::new(u32::MAX);
                run(&mut edits, |u, f| u.set_scheme(b"https", f));
                run(&mut edits, |u, f| u.update_base_pathname(b"/x", f));
                let set = &character_sets::USERINFO_PERCENT_ENCODE;
                run(&mut edits, |u, f| {
                    u.append_base_username(&unicode::percent_encode(username.as_bytes(), set), f);
                });
                run(&mut edits, |u, f| {
                    u.append_base_password(&unicode::percent_encode(password.as_bytes(), set), f);
                });
                run(&mut edits, |u, f| {
                    u.update_base_hostname(host.as_bytes(), f)
                });

                run(&mut u, |u, f| u.update_base_pathname(b"/x", f));
                assert_eq!(u, edits, "{username} {password} {host}\n{}", u.to_diagram());
            }
        }
    }

    #[test]
    fn port_goldens() {
        let mut u = http();
        run(&mut u, |u, f| u.update_base_port(8080, f));
        check(
            &u,
            "http://example.com:8080/",
            ["http:", "", "", "example.com", "8080", "/", "", ""],
        );
        run(&mut u, |u, f| u.update_base_port(0, f));
        check(
            &u,
            "http://example.com:0/",
            ["http:", "", "", "example.com", "0", "/", "", ""],
        );
        run(&mut u, |u, f| u.update_base_port(OMITTED, f));
        assert_eq!(u, http());
        let mut u = with_port();
        u.clear_port();
        check(&u, "http://h/p", ["http:", "", "", "h", "", "/p", "", ""]);
        u.clear_port();
        check(&u, "http://h/p", ["http:", "", "", "h", "", "/p", "", ""]);
        let mut u = full();
        u.clear_port();
        check(
            &u,
            "https://user:pass@example.com/foo/bar?baz#quux",
            [
                "https:",
                "user",
                "pass",
                "example.com",
                "",
                "/foo/bar",
                "?baz",
                "#quux",
            ],
        );
    }

    #[test]
    fn parse_port_cases() {
        // (base, view, check_trailing_content, result, href after)
        type Row = (
            fn() -> Url,
            &'static str,
            bool,
            Result<usize, ParseError>,
            &'static str,
        );
        let all: [Row; 18] = [
            (http, "8080", false, Ok(4), "http://example.com:8080/"),
            (http, "80", false, Ok(2), "http://example.com/"),
            (http, "00080", false, Ok(5), "http://example.com/"),
            (http, "0", false, Ok(1), "http://example.com:0/"),
            (http, "65535", false, Ok(5), "http://example.com:65535/"),
            (
                http,
                "65536",
                false,
                Err(ParseError::Invalid),
                "http://example.com/",
            ),
            (
                http,
                "99999999999999999999",
                false,
                Err(ParseError::Invalid),
                "http://example.com/",
            ),
            (
                http,
                "-1",
                false,
                Err(ParseError::Invalid),
                "http://example.com/",
            ),
            (http, "", false, Ok(0), "http://example.com/"),
            (http, "x", false, Ok(0), "http://example.com/"),
            (http, "81x", false, Ok(2), "http://example.com:81/"),
            (
                http,
                "81x",
                true,
                Err(ParseError::Invalid),
                "http://example.com/",
            ),
            (http, "81/a", true, Ok(2), "http://example.com:81/"),
            (http, "81?a", true, Ok(2), "http://example.com:81/"),
            (http, "81\\a", true, Ok(2), "http://example.com:81/"),
            (
                foo_host,
                "81\\a",
                true,
                Err(ParseError::Invalid),
                "foo://host",
            ),
            (foo_host, "0", true, Ok(1), "foo://host:0"),
            // A port of 443 on http stays; a port of 80 clears the old one.
            (with_port, "80", true, Ok(2), "http://h/p"),
        ];
        for (base, view, trailing, result, href) in all {
            let mut u = base();
            let mut flow = Flow::new();
            assert_eq!(
                u.parse_port(view.as_bytes(), trailing, &mut flow),
                result,
                "{view:?}"
            );
            assert_eq!(u.href(), href, "{view:?}");
            assert!(u.validate() && !flow.too_long);
        }
        // An empty or digit-free view with a trailing check clears the port.
        let mut u = with_port();
        let mut flow = Flow::new();
        assert_eq!(u.parse_port(b"/x", true, &mut flow), Ok(0));
        assert_eq!(u.href(), "http://h/p");
        // The scheme's default port 0 (file) allows the port 0.
        let mut u = file_empty();
        let mut flow = Flow::new();
        assert_eq!(u.parse_port(b"0", false, &mut flow), Ok(1));
        assert_eq!(u.retrieve_base_port(), 0);
    }

    #[test]
    fn pathname_goldens() {
        // A path starting with "//" in a URL with no host gets the "/." guard ...
        let mut u = no_authority();
        run(&mut u, |u, f| u.update_base_pathname(b"//p", f));
        check(&u, "foo:/.//p", ["foo:", "", "", "", "", "//p", "", ""]);
        assert!(u.has_dash_dot());
        // ... which goes with the next path that does not need it.
        run(&mut u, |u, f| u.update_base_pathname(b"/q", f));
        check(&u, "foo:/q", ["foo:", "", "", "", "", "/q", "", ""]);
        // A URL with a host, or an opaque path, takes no guard.
        let mut u = foo();
        run(&mut u, |u, f| u.update_base_pathname(b"//x", f));
        check(
            &u,
            "foo://host//x?q#f",
            ["foo:", "", "", "host", "", "//x", "?q", "#f"],
        );
        let mut u = opaque();
        run(&mut u, |u, f| u.update_base_pathname(b"//y", f));
        assert_eq!(u.href(), "mailto://y");
        // An existing guard stays for a new "//" path.
        let mut u = dash_dot();
        run(&mut u, |u, f| u.update_base_pathname(b"//z/z", f));
        check(
            &u,
            "non-spec:/.//z/z",
            ["non-spec:", "", "", "", "", "//z/z", "", ""],
        );
        // append_base_pathname
        let mut u = search_only();
        run(&mut u, |u, f| u.append_base_pathname(b"/x", f));
        check(
            &u,
            "http://h/p/x?q",
            ["http:", "", "", "h", "", "/p/x", "?q", ""],
        );
        let mut u = hash_only();
        run(&mut u, |u, f| u.append_base_pathname(b"/y", f));
        check(
            &u,
            "http://h/p/y#f",
            ["http:", "", "", "h", "", "/p/y", "", "#f"],
        );
        let mut u = host_only();
        run(&mut u, |u, f| u.append_base_pathname(b"/z", f));
        check(&u, "http://h/z", ["http:", "", "", "h", "", "/z", "", ""]);
        // clear_pathname, also with the guard
        let mut u = full();
        run(&mut u, |u, f| u.clear_pathname(f));
        check(
            &u,
            "https://user:pass@example.com:1234?baz#quux",
            [
                "https:",
                "user",
                "pass",
                "example.com",
                "1234",
                "",
                "?baz",
                "#quux",
            ],
        );
        let mut u = dash_dot();
        run(&mut u, |u, f| u.clear_pathname(f));
        check(&u, "non-spec:", ["non-spec:", "", "", "", "", "", "", ""]);
        // delete_dash_dot
        let mut u = dash_dot();
        run(&mut u, |u, f| u.delete_dash_dot(f));
        assert_eq!(u.href(), "non-spec://p");
        assert_eq!(u.components.pathname_start, 9);
    }

    #[test]
    fn search_and_hash_goldens() {
        let mut u = http();
        run(&mut u, |u, f| u.update_base_search(b"q", f));
        check(
            &u,
            "http://example.com/?q",
            ["http:", "", "", "example.com", "", "/", "?q", ""],
        );
        let mut u = http();
        run(&mut u, |u, f| u.update_base_search(b"?q", f));
        assert_eq!(u.href(), "http://example.com/?q");
        // "?" alone is an empty query; "" clears it.
        run(&mut u, |u, f| u.update_base_search(b"?", f));
        assert_eq!(u.href(), "http://example.com/?");
        assert!(u.has_search() && u.search().is_empty());
        run(&mut u, |u, f| u.update_base_search(b"", f));
        assert_eq!(u, http());
        // Before the hash, with no query yet.
        let mut u = hash_only();
        run(&mut u, |u, f| u.update_base_search(b"q", f));
        check(
            &u,
            "http://h/p?q#f",
            ["http:", "", "", "h", "", "/p", "?q", "#f"],
        );
        let mut u = hash_only();
        run(&mut u, |u, f| u.update_base_search(b"?", f));
        assert_eq!(u.href(), "http://h/p?#f");
        // The encoded form encodes, keeps a leading '?', and keeps an empty query.
        let mut u = http();
        run(&mut u, |u, f| {
            u.update_base_search_encoded(b"a b'", &character_sets::SPECIAL_QUERY_PERCENT_ENCODE, f);
        });
        assert_eq!(u.href(), "http://example.com/?a%20b%27");
        let mut u = foo();
        run(&mut u, |u, f| {
            u.update_base_search_encoded(b"a b'", &character_sets::QUERY_PERCENT_ENCODE, f);
        });
        check(
            &u,
            "foo://host/path?a%20b'#f",
            ["foo:", "", "", "host", "", "/path", "?a%20b'", "#f"],
        );
        let mut u = hash_only();
        run(&mut u, |u, f| {
            u.update_base_search_encoded(b"?x y", &character_sets::QUERY_PERCENT_ENCODE, f);
        });
        assert_eq!(u.href(), "http://h/p??x%20y#f");
        let mut u = search_only();
        run(&mut u, |u, f| {
            u.update_base_search_encoded(b"", &character_sets::QUERY_PERCENT_ENCODE, f);
        });
        assert_eq!(u.href(), "http://h/p?");
        // The hash
        let mut u = http();
        run(&mut u, |u, f| u.update_unencoded_base_hash(b"a b<", f));
        check(
            &u,
            "http://example.com/#a%20b%3C",
            ["http:", "", "", "example.com", "", "/", "", "#a%20b%3C"],
        );
        run(&mut u, |u, f| u.update_unencoded_base_hash(b"", f));
        assert_eq!(u.href(), "http://example.com/#");
        assert!(u.has_hash() && u.hash().is_empty());
        // clear_search and clear_hash
        let mut u = full();
        u.clear_search();
        check(
            &u,
            "https://user:pass@example.com:1234/foo/bar#quux",
            [
                "https:",
                "user",
                "pass",
                "example.com",
                "1234",
                "/foo/bar",
                "",
                "#quux",
            ],
        );
        u.clear_hash();
        check(
            &u,
            "https://user:pass@example.com:1234/foo/bar",
            [
                "https:",
                "user",
                "pass",
                "example.com",
                "1234",
                "/foo/bar",
                "",
                "",
            ],
        );
        u.clear_search();
        u.clear_hash();
        assert_eq!(u.href(), "https://user:pass@example.com:1234/foo/bar");
        let mut u = search_only();
        u.clear_search();
        assert_eq!(u.href(), "http://h/p");
        assert!(u.validate());
    }

    #[test]
    fn hostname_and_authority_goldens() {
        let mut u = foo();
        run(&mut u, |u, f| u.clear_hostname(f));
        check(
            &u,
            "foo:///path?q#f",
            ["foo:", "", "", "", "", "/path", "?q", "#f"],
        );
        // The '@' of a password stays.
        let mut u = password_only();
        run(&mut u, |u, f| u.clear_hostname(f));
        check(&u, "http://:p@/", ["http:", "", "p", "", "", "/", "", ""]);
        // No authority: nothing to clear.
        let mut u = no_authority();
        run(&mut u, |u, f| u.clear_hostname(f));
        assert_eq!(u, no_authority());
        // add_authority_slashes_if_needed
        let mut u = no_authority();
        run(&mut u, |u, f| assert!(u.add_authority_slashes_if_needed(f)));
        check(&u, "foo:///path", ["foo:", "", "", "", "", "/path", "", ""]);
        run(&mut u, |u, f| assert!(u.add_authority_slashes_if_needed(f)));
        assert_eq!(u.href(), "foo:///path");
    }

    #[test]
    fn scheme_goldens() {
        // set_protocol_as_file from a shorter, an equal and a longer scheme, and from nothing.
        for (base, href) in [
            (
                mk(
                    "ws://h/",
                    [3, 5, 5, 6, OM, 6, OM, OM],
                    SchemeType::Ws,
                    false,
                ),
                "file://h/",
            ),
            (http(), "file://example.com/"),
            (full(), "file://user:pass@example.com:1234/foo/bar?baz#quux"),
        ] {
            let mut u = base.clone();
            run(&mut u, |u, f| u.set_protocol_as_file(f));
            assert_eq!(u.href(), href);
            assert!(u.validate());
            assert_eq!(u.scheme_type, SchemeType::File);
            let mut want = parts(&base);
            want[0] = "file:".to_string();
            assert_eq!(parts(&u), want);
        }
        let mut u = Url::new(u32::MAX);
        run(&mut u, |u, f| u.set_protocol_as_file(f));
        assert_eq!(u.href(), "file:");
        assert_eq!(u.components.pathname_start, 5);
        assert!(u.validate());
        // copy_scheme: longer, shorter, equal (no shift).
        let mut u = http();
        run(&mut u, |u, f| u.copy_scheme(&full(), f));
        check(
            &u,
            "https://example.com/",
            ["https:", "", "", "example.com", "", "/", "", ""],
        );
        assert_eq!(u.scheme_type, SchemeType::Https);
        run(&mut u, |u, f| u.copy_scheme(&foo(), f));
        check(
            &u,
            "foo://example.com/",
            ["foo:", "", "", "example.com", "", "/", "", ""],
        );
        run(&mut u, |u, f| u.copy_scheme(&no_authority(), f));
        assert_eq!(u.href(), "foo://example.com/");
        // set_scheme sets the type; set_scheme_from_view_with_colon does not.
        let mut u = foo();
        run(&mut u, |u, f| u.set_scheme(b"wss", f));
        assert_eq!(
            (u.href(), u.scheme_type),
            ("wss://host/path?q#f", SchemeType::Wss)
        );
        run(&mut u, |u, f| u.set_scheme_from_view_with_colon(b"ab:", f));
        assert_eq!(
            (u.href(), u.scheme_type),
            ("ab://host/path?q#f", SchemeType::Wss)
        );
        let mut u = Url::new(u32::MAX);
        run(&mut u, |u, f| u.set_scheme(b"x", f));
        assert_eq!(u.href(), "x:");
        let mut u = Url::new(u32::MAX);
        run(&mut u, |u, f| {
            u.set_scheme_from_view_with_colon(b"http:", f)
        });
        assert_eq!((u.href(), u.components.pathname_start), ("http:", 5));
    }

    #[test]
    fn parse_scheme_with_colon_cases() {
        // The parser (no state override): the fast and the slow path.
        let mut u = Url::new(u32::MAX);
        let mut flow = Flow::new();
        assert!(u.parse_scheme_with_colon::<false>(b"https:", &mut flow));
        assert_eq!((u.href(), u.scheme_type), ("https:", SchemeType::Https));
        let mut u = Url::new(u32::MAX);
        assert!(u.parse_scheme_with_colon::<false>(b"HTTP:", &mut flow));
        assert_eq!((u.href(), u.scheme_type), ("http:", SchemeType::Http));
        let mut u = Url::new(u32::MAX);
        assert!(u.parse_scheme_with_colon::<false>(b"Foo+Bar:", &mut flow));
        assert_eq!(
            (u.href(), u.scheme_type),
            ("foo+bar:", SchemeType::NotSpecial)
        );
        assert!(!flow.too_long);
        // The protocol setter (state override): (base, input, result, href after)
        type Row = (fn() -> Url, &'static str, bool, &'static str);
        let all: [Row; 12] = [
            (http, "https:", true, "https://example.com/"),
            (http, "HTTPS:", true, "https://example.com/"),
            (http, "foo:", false, "http://example.com/"),
            (foo, "http:", false, "foo://host/path?q#f"),
            (foo, "BAR:", true, "bar://host/path?q#f"),
            (
                full,
                "file:",
                false,
                "https://user:pass@example.com:1234/foo/bar?baz#quux",
            ),
            (
                full,
                "FILE:",
                false,
                "https://user:pass@example.com:1234/foo/bar?baz#quux",
            ),
            (with_port, "file:", false, "http://h:8080/p"),
            (file, "http:", false, "file:///C:/x"),
            (file, "HTTP:", false, "file:///C:/x"),
            // The new default port clears the port.
            (port_443, "https:", true, "https://h/p"),
            (port_443, "WSS:", true, "wss://h/p"),
        ];
        for (base, input, result, href) in all {
            let mut u = base();
            let mut flow = Flow::new();
            assert_eq!(
                u.parse_scheme_with_colon::<true>(input.as_bytes(), &mut flow),
                result,
                "{input}"
            );
            assert_eq!(u.href(), href, "{input}");
            assert!(u.validate() && !flow.too_long);
            if !result {
                assert_eq!(u, base(), "{input}: a refused scheme changes nothing");
            }
        }
        // A port that is not the new default stays.
        let mut u = with_port();
        let mut flow = Flow::new();
        assert!(u.parse_scheme_with_colon::<true>(b"ws:", &mut flow));
        assert_eq!(u.href(), "ws://h:8080/p");
        // file to file with a host is allowed.
        let mut u = mk(
            "file://h/x",
            [5, 7, 7, 8, OM, 8, OM, OM],
            SchemeType::File,
            false,
        );
        assert!(u.parse_scheme_with_colon::<true>(b"file:", &mut flow));
        assert_eq!(u.href(), "file://h/x");
    }

    #[test]
    fn parse_path_cases() {
        // (base, input, href after); each starts from a cleared path, as set_pathname does.
        type Row = (fn() -> Url, &'static str, &'static str);
        let all: [Row; 11] = [
            (http, "", "http://example.com/"),
            (http, "a/b", "http://example.com/a/b"),
            (http, "/a/b", "http://example.com/a/b"),
            (http, "\\a\\b", "http://example.com/a/b"),
            (http, "a\tb\n/c", "http://example.com/ab/c"),
            (http, "a/../b", "http://example.com/b"),
            (foo, "", "foo://host?q#f"),
            (foo, "/x y", "foo://host/x%20y?q#f"),
            (foo, "\\x", "foo://host/\\x?q#f"),
            // A host-less URL that is not special keeps a path.
            (scheme_only, "", "foo:/"),
            (scheme_only, "a", "foo:/a"),
        ];
        for (base, input, href) in all {
            let mut u = base();
            run(&mut u, |u, f| {
                u.clear_pathname(f);
                u.parse_path(input.as_bytes(), f);
            });
            assert_eq!(u.href(), href, "{input:?}\n{}", u.to_diagram());
            assert!(u.validate());
        }
    }

    #[test]
    fn consume_prepared_path_cases() {
        // (base, input, href after)
        type Row = (fn() -> Url, &'static str, &'static str);
        let all: [Row; 16] = [
            // Trivial at the path end: appended to the buffer.
            (host_only, "a/b", "http://h/a/b"),
            (host_only, "a.b/c.d", "http://h/a.b/c.d"),
            (foo_host, "a/b", "foo://host/a/b"),
            // Trivial, but not at the path end: the path is rebuilt.
            (search_only, "y", "http://h/p/y?q"),
            // Fast (dots only).
            (host_only, "a/./b", "http://h/a/b"),
            (host_only, "a/../b", "http://h/b"),
            (host_only, "..", "http://h/"),
            (with_port, "..", "http://h:8080/"),
            (with_port, "q/..", "http://h:8080/p/"),
            (search_only, ".", "http://h/p/?q"),
            // General: encoding, '\', '%' and file.
            (host_only, "a b", "http://h/a%20b"),
            (host_only, "a\\b", "http://h/a/b"),
            (host_only, "%2e%2E/x", "http://h/x"),
            (file_empty, "C|/x", "file:///C:/x"),
            (file, "..", "file:///C:/"),
            (foo_host, "./a", "foo://host/a"),
        ];
        for (base, input, href) in all {
            let mut u = base();
            run(&mut u, |u, f| u.consume_prepared_path(input.as_bytes(), f));
            assert_eq!(u.href(), href, "{input:?}\n{}", u.to_diagram());
            assert!(u.validate());
        }
        // The same path as the helper of U1a (helpers::parse_prepared_path) gives.
        for input in [
            "a/./b/../c",
            "x%2e/y",
            "a b/c",
            "C:/x",
            "..",
            "./..",
            "a\\b",
        ] {
            for base in [host_only as fn() -> Url, foo_host, file_empty] {
                let mut u = base();
                run(&mut u, |u, f| u.consume_prepared_path(input.as_bytes(), f));
                let mut want = Vec::new();
                helpers::parse_prepared_path(input.as_bytes(), u.scheme_type, &mut want);
                assert_eq!(u.get_pathname(), want, "{input:?} on {}", base().href());
            }
        }
    }

    /// Step S2: a path with bytes to encode, or with a '%' that starts no "%2e", takes the same
    /// 3 cases as any other. Every path over `. / \ % 2 e space` of 0-5 bytes (19,608; 0-3 under
    /// Miri), and the same after 16 plain bytes, on a special URL, a file URL and one that is not
    /// special, against the rule of the URL Standard written out here.
    #[test]
    fn consume_prepared_path_equals_the_segment_rule() {
        const ALPHABET: &[u8; 7] = b"./\\%2e ";
        fn rule(input: &[u8], special: bool) -> String {
            let segments: Vec<&[u8]> = input
                .split(|&c| c == b'/' || (special && c == b'\\'))
                .collect();
            let mut path: Vec<String> = Vec::new();
            for (i, segment) in segments.iter().enumerate() {
                let text = String::from_utf8(segment.to_vec()).unwrap();
                let last = i + 1 == segments.len();
                match text.to_lowercase().replace("%2e", ".").as_str() {
                    ".." => {
                        path.pop();
                    }
                    "." => {}
                    _ => {
                        path.push(text.replace(' ', "%20"));
                        continue;
                    }
                }
                if last {
                    path.push(String::new());
                }
            }
            path.iter().map(|segment| format!("/{segment}")).collect()
        }
        let max = if cfg!(miri) { 3 } else { 5 };
        for len in 0..=max {
            for mut n in 0..7usize.pow(len) {
                let mut path = Vec::new();
                for _ in 0..len {
                    path.push(ALPHABET[n % 7]);
                    n /= 7;
                }
                let long = [&b"0123456789/abcde"[..], &path].concat();
                for input in [path, long] {
                    for base in [host_only as fn() -> Url, foo_host, file_empty] {
                        let mut u = base();
                        run(&mut u, |u, f| u.consume_prepared_path(&input, f));
                        assert_eq!(
                            u.pathname(),
                            rule(&input, u.is_special()),
                            "{} on {}",
                            input.escape_ascii(),
                            base().href()
                        );
                        assert!(u.validate(), "{}", u.to_diagram());
                    }
                }
            }
        }
    }

    /// The 2 forms of `consume_prepared_path` give one path: in place (the pathname is the end
    /// of the buffer) and in a copy (a search follows). The bases cover the "/." guard: kept,
    /// removed and added.
    #[test]
    fn consume_prepared_path_in_place_equals_copy() {
        let bases = [
            "http://h/a/b/c",
            "http://h",
            "file:///C:/a",
            "foo://host/a/b",
            "foo:/a",
            "foo:/.//a/b",
            "foo:/",
            "web+demo:/.//not-a-host/",
        ];
        let inputs = [
            "x", "a/./b", "..", "../..", "../../b", "..//b", "a b/c", "a\\b", "%2e%2E/x", "C|/x",
            "./", "", "/", "//", ".//x",
        ];
        for base in bases {
            for input in inputs {
                let mut in_place = crate::parse(base.as_bytes(), None).unwrap();
                let with_search = format!("{base}?q");
                let mut copy = crate::parse(with_search.as_bytes(), None).unwrap();
                assert!(in_place.pathname_end() == in_place.buffer.len());
                assert!(copy.pathname_end() < copy.buffer.len());
                run(&mut in_place, |u, f| {
                    u.consume_prepared_path(input.as_bytes(), f)
                });
                run(&mut copy, |u, f| {
                    u.consume_prepared_path(input.as_bytes(), f)
                });
                assert!(
                    in_place.validate(),
                    "{base} {input:?}\n{}",
                    in_place.to_diagram()
                );
                assert!(copy.validate(), "{base} {input:?}\n{}", copy.to_diagram());
                assert_eq!(
                    format!("{}?q", in_place.href()),
                    copy.href(),
                    "{base} {input:?}"
                );
                assert_eq!(
                    in_place.has_dash_dot(),
                    copy.has_dash_dot(),
                    "{base} {input:?}"
                );
            }
        }
        // The guard comes: "/a" + "..//b" is "//b" in a URL with no authority.
        let mut u = crate::parse(b"foo:/a", None).unwrap();
        run(&mut u, |u, f| u.consume_prepared_path(b"..//b", f));
        assert_eq!(u.href(), "foo:/.//b");
        // The guard goes: "//a/b" + "../../b" is "/b".
        let mut u = crate::parse(b"foo:/.//a/b", None).unwrap();
        assert!(u.has_dash_dot());
        run(&mut u, |u, f| u.consume_prepared_path(b"../../../c", f));
        assert_eq!(u.href(), "foo:/c");
    }

    /// `truncate_pathname` is `update_base_pathname` with a prefix of the pathname.
    #[test]
    fn truncate_pathname_is_update_with_a_prefix() {
        for href in [
            "http://h/a/b/c",
            "http://h/a/b/c?q#f",
            "foo:/.//a/b",
            "foo:/.//a/b#f",
            "foo:////a",
            "data:abc  ",
            "file:///C:/x/y",
        ] {
            let base = crate::parse(href.as_bytes(), None).unwrap();
            for keep in 0..=base.get_pathname().len() + 1 {
                let mut cut = base.clone();
                run(&mut cut, |u, f| u.truncate_pathname(keep, f));
                let mut want = base.clone();
                let prefix = base.get_pathname()[..keep.min(base.get_pathname().len())].to_vec();
                run(&mut want, |u, f| u.update_base_pathname(&prefix, f));
                assert_eq!(cut, want, "{href} {keep}\n{}", cut.to_diagram());
            }
        }
    }

    #[test]
    fn strip_trailing_spaces_cases() {
        let mut u = opaque_spaces();
        run(&mut u, |u, f| u.strip_trailing_spaces_from_opaque_path(f));
        assert_eq!(u.href(), "data:abc");
        assert!(u.validate());
        // Not opaque, or a query or a fragment: no change.
        let with_query = mk(
            "data:abc  ?q",
            [5, 5, 5, 5, OM, 5, 10, OM],
            SchemeType::NotSpecial,
            true,
        );
        let with_hash = mk(
            "data:abc  #f",
            [5, 5, 5, 5, OM, 5, OM, 10],
            SchemeType::NotSpecial,
            true,
        );
        let spaces = mk(
            "foo:/a  ",
            [4, 4, 4, 4, OM, 4, OM, OM],
            SchemeType::NotSpecial,
            false,
        );
        for base in [with_query, with_hash, spaces] {
            let mut u = base.clone();
            run(&mut u, |u, f| u.strip_trailing_spaces_from_opaque_path(f));
            assert_eq!(u, base);
        }
    }

    #[test]
    fn needs_rollback_snapshot_bound() {
        let mut u = http(); // 19 bytes
        u.max_len = 19 + 3 * 10 + 16;
        assert!(!u.needs_rollback_snapshot(10));
        assert!(u.needs_rollback_snapshot(11));
        u.max_len = u32::MAX;
        assert!(!u.needs_rollback_snapshot(1 << 20));
        assert!(u.needs_rollback_snapshot(usize::MAX));
    }

    /// R38 rule P-3 with a small hard bound: an edit that moves an offset past it breaks the
    /// flow; an edit that shrinks does not; edits after a break return at once.
    #[test]
    fn p3_small_hard_bound() {
        let base = http(); // 19 bytes, pathname_start 18
        let mut u = base.clone();
        let mut flow = Flow::with_max_offset(20);
        u.update_base_hostname(b"example.org", &mut flow);
        assert!(!flow.too_long);
        u.update_base_hostname(b"example.org.x", &mut flow);
        assert!(!flow.too_long, "host_end and pathname_start 20 = the bound");
        u.update_base_hostname(b"example.org.xy", &mut flow);
        assert!(flow.too_long, "host_end 21 > 20");
        // The chain goes on with no panic and no change.
        let broken = u.clone();
        u.update_base_search(b"q", &mut flow);
        u.update_unencoded_base_hash(b"h", &mut flow);
        u.update_base_port(8080, &mut flow);
        u.clear_port_in(&mut flow);
        u.update_base_username(b"u", &mut flow);
        u.update_base_password(b"", &mut flow);
        u.clear_search_in(&mut flow);
        u.clear_hash_in(&mut flow);
        u.clear_pathname(&mut flow);
        assert!(flow.too_long);
        assert_eq!(u, broken);
        // A shrink under the bound.
        let mut u = base.clone();
        let mut flow = Flow::with_max_offset(19);
        u.update_base_hostname(b"e.com", &mut flow);
        assert!(!flow.too_long);
        assert_eq!(u.href(), "http://e.com/");
        // The offset of a new '?' or '#' at the buffer end.
        let mut u = base.clone();
        let mut flow = Flow::with_max_offset(18);
        u.update_base_search(b"q", &mut flow);
        assert!(flow.too_long, "search_start 19 > 18");
        let mut u = base.clone();
        let mut flow = Flow::with_max_offset(19);
        u.update_unencoded_base_hash(b"f", &mut flow);
        assert!(!flow.too_long, "hash_start 19 = the bound");
        // A longer scheme moves every offset.
        let mut u = base;
        let mut flow = Flow::with_max_offset(18);
        u.set_scheme(b"https", &mut flow);
        assert!(flow.too_long, "pathname_start 19 > 18");
    }

    /// R38 rule P-3 and an insert that moves several offsets before a later buffer change of
    /// the same edit: every move is checked before the insert. When one does not fit, the flow
    /// breaks and the URL is left as it was; the edit never splices with offsets out of step.
    #[test]
    fn p3_insert_checks_its_moves_first() {
        type Edit = fn(&mut Url, &mut Flow);
        // update_base_pathname: "//p" in "foo:/?" needs "/." (pathname_start 4 -> 6, search_start
        // 5 -> 7). The bound 6 holds the first move, not the second.
        let base = mk(
            "foo:/?",
            [4, 4, 4, 4, OM, 4, 5, OM],
            SchemeType::NotSpecial,
            false,
        );
        let path_edits: [(&str, Edit); 3] = [
            ("update_base_pathname", |u, f| {
                u.update_base_pathname(b"//p", f)
            }),
            ("consume_prepared_path", |u, f| {
                u.consume_prepared_path(b"p", f)
            }),
            ("parse_path", |u, f| u.parse_path(b"/p", f)),
        ];
        for (what, edit) in path_edits {
            let mut u = base.clone();
            let mut flow = Flow::with_max_offset(6);
            edit(&mut u, &mut flow);
            assert!(flow.too_long, "{what}: search_start 7 > 6");
            assert_eq!(u, base, "{what}: the URL is kept\n{}", u.to_diagram());
            // With room for the result ("foo:/.//p?", search_start 9) the edit is done.
            let mut u = base.clone();
            let mut flow = Flow::with_max_offset(9);
            edit(&mut u, &mut flow);
            assert!(!flow.too_long, "{what}");
            check(&u, "foo:/.//p?", ["foo:", "", "", "", "", "//p", "", ""]);
        }

        // add_authority_slashes_if_needed: the "//" moves the 6 offsets after the scheme (4 -> 6
        // in "foo:/path"). Each edit that adds it stops when it does not fit.
        let auth_edits: [(&str, Edit); 9] = [
            ("add_authority_slashes_if_needed", |u, f| {
                assert!(!u.add_authority_slashes_if_needed(f));
            }),
            ("update_base_username", |u, f| {
                u.update_base_username(b"u", f)
            }),
            ("update_base_username (empty)", |u, f| {
                u.update_base_username(b"", f)
            }),
            ("append_base_username", |u, f| {
                u.append_base_username(b"u", f)
            }),
            ("update_base_password", |u, f| {
                u.update_base_password(b"p", f)
            }),
            ("update_base_password (empty)", |u, f| {
                u.update_base_password(b"", f)
            }),
            ("append_base_password", |u, f| {
                u.append_base_password(b"p", f)
            }),
            ("update_base_hostname", |u, f| {
                u.update_base_hostname(b"h", f)
            }),
            ("update_host_to_base_host", |u, f| {
                u.update_host_to_base_host(b"h", f)
            }),
        ];
        for (what, edit) in auth_edits {
            for bound in [4, 5] {
                let mut u = no_authority();
                let mut flow = Flow::with_max_offset(bound);
                edit(&mut u, &mut flow);
                assert!(flow.too_long, "{what}: 6 > {bound}");
                assert_eq!(
                    u,
                    no_authority(),
                    "{what}: the URL is kept\n{}",
                    u.to_diagram()
                );
            }
        }
        // A URL with "/." and no host: the "//" (pathname_start 11 -> 13) comes before the "/."
        // goes; neither happens with the bound 12.
        let mut u = dash_dot();
        let mut flow = Flow::with_max_offset(12);
        u.update_host_to_base_host(b"", &mut flow);
        assert!(flow.too_long, "pathname_start 13 > 12");
        assert_eq!(u, dash_dot(), "{}", u.to_diagram());
        let mut u = dash_dot();
        let mut flow = Flow::with_max_offset(13);
        u.update_host_to_base_host(b"", &mut flow);
        assert!(!flow.too_long);
        check(
            &u,
            "non-spec:////p",
            ["non-spec:", "", "", "", "", "//p", "", ""],
        );
    }

    /// R38 rule P-3 at every small bound: each edit of each fixture gives the URL it gives
    /// with no bound, or breaks the flow. After a break, every edit returns at once (the buffer
    /// and the offsets stay), so the offsets that a break moved in part are never read.
    ///
    /// ```text
    ///  fixture x edit --(no bound)--> want
    ///  fixture x edit --(bound b)---> want, or a break --> each edit again: no change
    /// ```
    #[test]
    fn p3_every_bound_matches_or_breaks() {
        type Edit = fn(&mut Url, &mut Flow);
        // Each edit runs only where ada calls it (the guard in front of it).
        let edits: [(&str, Edit); 37] = [
            ("update_unencoded_base_hash", |u, f| {
                u.update_unencoded_base_hash(b"fr ag", f);
            }),
            ("update_base_search", |u, f| {
                u.update_base_search(b"?q=1", f)
            }),
            ("update_base_search_encoded", |u, f| {
                u.update_base_search_encoded(b"a b", &character_sets::QUERY_PERCENT_ENCODE, f);
            }),
            ("clear_search_in", |u, f| u.clear_search_in(f)),
            ("clear_hash_in", |u, f| u.clear_hash_in(f)),
            ("update_base_pathname", |u, f| {
                if !u.has_opaque_path {
                    u.update_base_pathname(b"/a/b", f);
                }
            }),
            ("update_base_pathname (//)", |u, f| {
                if !u.has_opaque_path {
                    u.update_base_pathname(b"//p", f);
                }
            }),
            ("append_base_pathname", |u, f| {
                if !u.has_opaque_path {
                    u.append_base_pathname(b"/x", f);
                }
            }),
            ("clear_pathname", |u, f| u.clear_pathname(f)),
            ("parse_path", |u, f| {
                if !u.has_opaque_path {
                    u.parse_path(b"/a/../b/./c d", f);
                }
            }),
            ("consume_prepared_path", |u, f| {
                if !u.has_opaque_path {
                    u.consume_prepared_path(b"x//y", f);
                }
            }),
            ("strip_trailing_spaces_from_opaque_path", |u, f| {
                u.strip_trailing_spaces_from_opaque_path(f);
            }),
            ("delete_dash_dot", |u, f| {
                if u.has_dash_dot() {
                    u.delete_dash_dot(f);
                }
            }),
            ("add_authority_slashes_if_needed", |u, f| {
                if !u.has_opaque_path {
                    u.add_authority_slashes_if_needed(f);
                }
            }),
            ("update_base_hostname", |u, f| {
                if !u.has_opaque_path {
                    u.update_base_hostname(b"example.org", f);
                }
            }),
            ("update_host_to_base_host", |u, f| {
                if !u.has_opaque_path {
                    u.update_host_to_base_host(b"h", f);
                }
            }),
            ("update_host_to_base_host (empty)", |u, f| {
                if !u.has_opaque_path && !u.has_credentials() && !u.has_port() {
                    u.update_host_to_base_host(b"", f);
                }
            }),
            ("clear_hostname", |u, f| {
                if !u.is_special() && !u.has_credentials() && !u.has_port() {
                    u.clear_hostname(f);
                }
            }),
            ("parse_host (domain)", |u, f| {
                if !u.has_opaque_path {
                    u.parse_host(b"example.com", f).unwrap();
                }
            }),
            ("parse_host (IPv6)", |u, f| {
                if !u.has_opaque_path {
                    u.parse_host(b"[1:0::2]", f).unwrap();
                }
            }),
            ("update_base_username", |u, f| {
                if !u.has_opaque_path && !u.cannot_have_credentials_or_port() {
                    u.update_base_username(b"user", f);
                }
            }),
            ("update_base_username (empty)", |u, f| {
                if !u.has_opaque_path && !u.cannot_have_credentials_or_port() {
                    u.update_base_username(b"", f);
                }
            }),
            ("append_base_username", |u, f| {
                if !u.has_opaque_path && !u.cannot_have_credentials_or_port() {
                    u.append_base_username(b"u@", f);
                }
            }),
            ("update_base_password", |u, f| {
                if !u.has_opaque_path && !u.cannot_have_credentials_or_port() {
                    u.update_base_password(b"pw", f);
                }
            }),
            ("update_base_password (empty)", |u, f| {
                if !u.has_opaque_path && !u.cannot_have_credentials_or_port() {
                    u.update_base_password(b"", f);
                }
            }),
            ("append_base_password", |u, f| {
                if !u.has_opaque_path && !u.cannot_have_credentials_or_port() {
                    u.append_base_password(b"p", f);
                }
            }),
            ("clear_password", |u, f| u.clear_password(f)),
            ("update_base_authority", |u, f| {
                if u.components.host_start == u.components.protocol_end
                    && !u.has_opaque_path
                    && !u.has_search()
                    && !u.has_hash()
                {
                    let base = full();
                    u.update_base_authority(&base.buffer, &base.components, f);
                }
            }),
            ("update_base_port", |u, f| {
                if !u.cannot_have_credentials_or_port() {
                    u.update_base_port(8080, f);
                }
            }),
            ("parse_port", |u, f| {
                if !u.cannot_have_credentials_or_port() {
                    u.parse_port(b"65535", true, f).unwrap();
                }
            }),
            ("clear_port_in", |u, f| u.clear_port_in(f)),
            ("parse_scheme_with_colon<true>", |u, f| {
                u.parse_scheme_with_colon::<true>(b"WSS:", f);
            }),
            ("parse_scheme_with_colon<false>", |u, f| {
                u.parse_scheme_with_colon::<false>(b"abcdefgh:", f);
            }),
            ("set_scheme", |u, f| u.set_scheme(b"a", f)),
            ("set_scheme_from_view_with_colon", |u, f| {
                u.set_scheme_from_view_with_colon(b"abcdefghij:", f);
            }),
            ("copy_scheme", |u, f| u.copy_scheme(&http(), f)),
            ("set_protocol_as_file", |u, f| u.set_protocol_as_file(f)),
        ];
        let f1 = || {
            mk(
                "foo:/?",
                [4, 4, 4, 4, OM, 4, 5, OM],
                SchemeType::NotSpecial,
                false,
            )
        };
        let fixtures: [fn() -> Url; 23] = [
            full,
            http,
            foo,
            no_authority,
            opaque,
            dash_dot,
            file,
            user_only,
            password_only,
            with_port,
            search_only,
            hash_only,
            empty_host,
            scheme_only,
            empty_query_hash,
            host_only,
            foo_host,
            file_empty,
            authority_start,
            opaque_spaces,
            port_443,
            foo_credentials,
            f1,
        ];
        let top = |u: &Url| {
            let c = &u.components;
            [c.pathname_start, c.search_start, c.hash_start]
                .into_iter()
                .filter(|&o| o != OM)
                .max()
                .unwrap()
        };
        let mut breaks = 0;
        for fixture in fixtures {
            let base = fixture();
            for (what, edit) in edits {
                let mut want = base.clone();
                let mut flow = Flow::new();
                edit(&mut want, &mut flow);
                assert!(!flow.too_long, "{what}");
                let last = u32::try_from(base.buffer.len().max(want.buffer.len())).unwrap() + 2;
                for bound in top(&base)..=last {
                    let mut u = base.clone();
                    let mut flow = Flow::with_max_offset(bound);
                    edit(&mut u, &mut flow);
                    if !flow.too_long {
                        assert_eq!(u, want, "{what}, bound {bound}\n{}", u.to_diagram());
                        continue;
                    }
                    assert!(bound < last, "{what}: a break at the bound {bound}");
                    breaks += 1;
                    for (next, again) in edits {
                        let mut v = u.clone();
                        let mut broken = Flow::with_max_offset(bound);
                        broken.too_long = true;
                        again(&mut v, &mut broken);
                        assert!(
                            v.buffer == u.buffer && v.components == u.components,
                            "{what}, bound {bound}, then {next}: {}",
                            v.href()
                        );
                    }
                }
            }
        }
        assert!(breaks > 1000, "{breaks} breaks");
    }

    #[test]
    fn validate_rejects() {
        // (base, change) -> validate() is false
        type Change = fn(&mut Url);
        let all: [(fn() -> Url, Change); 14] = [
            (http, |u| u.components.username_end = 4),
            (http, |u| u.components.host_end = OM),
            (http, |u| u.components.pathname_start = 40),
            (http, |u| u.buffer[4] = b'/'),
            (user_only, |u| u.buffer[8] = b'x'),
            (password_only, |u| u.buffer[9] = b'x'),
            (http, |u| u.buffer[5] = b'x'),
            (http, |u| u.components.host_end = 6),
            (dash_dot, |u| u.buffer[12] = b'x'),
            (with_port, |u| u.buffer[8] = b'x'),
            (http, |u| u.buffer[18] = b'x'),
            (search_only, |u| u.buffer[10] = b'x'),
            (hash_only, |u| u.buffer[10] = b'x'),
            (http, |u| u.components.search_start = 30),
        ];
        for (i, (base, change)) in all.into_iter().enumerate() {
            let mut u = base();
            change(&mut u);
            assert!(!u.validate(), "row {i}: {}", u.to_diagram());
        }
        // An opaque path need not start with '/'.
        assert!(opaque().validate());
        let mut u = opaque();
        u.has_opaque_path = false;
        assert!(!u.validate());
    }

    #[test]
    fn has_valid_domain_cases() {
        assert!(http().has_valid_domain());
        assert!(full().has_valid_domain());
        assert!(user_only().has_valid_domain());
        assert!(!no_authority().has_valid_domain());
        assert!(!empty_host().has_valid_domain());
        let long = format!("http://{}/", "a".repeat(64));
        let u = mk(
            &long,
            [5, 7, 7, 71, OM, 71, OM, OM],
            SchemeType::Http,
            false,
        );
        assert!(!u.has_valid_domain());
    }

    #[test]
    fn to_string_is_ada_text() {
        let text = "{\n\t\"buffer\":\"https://user:pass@example.com:1234/foo/bar?baz#quux\",\n\
                    \t\"protocol\":\"https:\",\n\t\"username\":\"user\",\n\t\"password\":\"pass\",\n\
                    \t\"host\":\"example.com:1234\",\n\t\"path\":\"/foo/bar\",\n\
                    \t\"opaque path\":false,\n\t\"query\":\"?baz\",\n\t\"fragment\":\"#quux\",\n\
                    \t\"protocol_end\":6,\n\t\"username_end\":12,\n\t\"host_start\":17,\n\
                    \t\"host_end\":29,\n\t\"port\":1234,\n\t\"pathname_start\":34,\n\
                    \t\"search_start\":42,\n\t\"hash_start\":46\n}";
        assert_eq!(full().to_string(), text);
        let text = "{\n\t\"buffer\":\"mailto:x@y\",\n\t\"protocol\":\"mailto:\",\n\t\"host\":\"\",\n\
                    \t\"path\":\"x@y\",\n\t\"opaque path\":true,\n\t\"protocol_end\":7,\n\
                    \t\"username_end\":7,\n\t\"host_start\":7,\n\t\"host_end\":7,\n\
                    \t\"port\":null,\n\t\"pathname_start\":7,\n\t\"search_start\":null,\n\
                    \t\"hash_start\":null\n}";
        assert_eq!(opaque().to_string(), text);
        let debug = format!("{:?}", http());
        assert!(
            debug.starts_with("Url { href: \"http://example.com/\""),
            "{debug}"
        );
    }

    #[test]
    fn to_diagram_is_ada_text() {
        let u = mk(
            "http://h/p?q#f",
            [5, 7, 7, 8, OM, 8, 10, 12],
            SchemeType::Http,
            false,
        );
        let want = "http://h/p?q#f [14 bytes]\n\
                    \x20    | || | | \n\
                    \x20    | || | `- hash_start\n\
                    \x20    | || `--- search_start 10\n\
                    \x20    | |`----- pathname_start 8\n\
                    \x20    | |`----- host_end 8\n\
                    \x20    | `------ host_start 7\n\
                    \x20    | `------ username_end 7\n\
                    \x20    `-------- protocol_end 5\n";
        assert_eq!(u.to_diagram(), want);
        // The notes, and an offset at the end of the buffer is not drawn.
        let want = "foo: [4 bytes]\n    \nnote: hash omitted\nnote: search omitted\n";
        assert_eq!(scheme_only().to_diagram(), want);
        let mut u = scheme_only();
        u.components.host_end = 9;
        assert!(u.to_diagram().ends_with("warning: host_end overflows\n"));
    }

    /// A model of a special URL with a host: its parts, and the href they make (the URL
    /// Standard's serializer). It is the oracle of the random edit chains below, written
    /// apart from the offset code.
    #[derive(Clone, Debug)]
    struct Model {
        scheme: String,
        username: String,
        password: String,
        host: String,
        port: Option<u32>,
        path: String,
        query: Option<String>,
        fragment: Option<String>,
    }

    impl Model {
        fn href(&self) -> String {
            let mut s = format!("{}://", self.scheme);
            if !self.username.is_empty() || !self.password.is_empty() {
                s += &self.username;
                if !self.password.is_empty() {
                    s.push(':');
                    s += &self.password;
                }
                s.push('@');
            }
            s += &self.host;
            if let Some(p) = self.port {
                s += &format!(":{p}");
            }
            s += &self.path;
            if let Some(q) = &self.query {
                s.push('?');
                s += q;
            }
            if let Some(f) = &self.fragment {
                s.push('#');
                s += f;
            }
            s
        }

        #[track_caller]
        fn check(&self, u: &Url, step: &str) {
            let ctx = || format!("{step}\n{}", u.to_diagram());
            assert_eq!(u.href(), self.href(), "{}", ctx());
            assert!(u.validate(), "{}", ctx());
            let shown = |v: &Option<String>, mark: char| {
                v.as_ref()
                    .filter(|t| !t.is_empty())
                    .map(|t| format!("{mark}{t}"))
                    .unwrap_or_default()
            };
            let want = [
                format!("{}:", self.scheme),
                self.username.clone(),
                self.password.clone(),
                self.host.clone(),
                self.port.map(|p| p.to_string()).unwrap_or_default(),
                self.path.clone(),
                shown(&self.query, '?'),
                shown(&self.fragment, '#'),
            ];
            assert_eq!(parts(u), want, "{}", ctx());
            let flags = [
                u.has_credentials(),
                u.has_non_empty_username(),
                u.has_password(),
                u.has_port(),
                u.has_search(),
                u.has_hash(),
                u.has_hostname(),
            ];
            let want_flags = [
                !self.username.is_empty() || !self.password.is_empty(),
                !self.username.is_empty(),
                !self.password.is_empty(),
                self.port.is_some(),
                self.query.is_some(),
                self.fragment.is_some(),
                true,
            ];
            assert_eq!(flags, want_flags, "{}", ctx());
        }
    }

    /// A deterministic generator (xorshift64; no multiply, so this file has no wrapping
    /// operation for `tests/guards.rs` to find), so every run tests the same inputs.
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
        fn word(&mut self, alphabet: &[u8], min: usize, max: usize) -> String {
            let len = min + self.below(max - min + 1);
            (0..len)
                .map(|_| char::from(alphabet[self.below(alphabet.len())]))
                .collect()
        }
    }

    /// Random chains of edits on special URLs, checked after each step against the model
    /// (rule P-1 on every edit form, with every part present or not).
    #[test]
    fn edit_chains_match_the_model() {
        const HOST: &[u8] = b"abcxyz019-.";
        const WORD: &[u8] = b"abcxyz019-._~%";
        const QUERY: &[u8] = b"abz09=&?/";
        const FRAGMENT: &[u8] = b"abz09?#/";
        let starts = [
            (
                http(),
                Model {
                    scheme: "http".into(),
                    username: String::new(),
                    password: String::new(),
                    host: "example.com".into(),
                    port: None,
                    path: "/".into(),
                    query: None,
                    fragment: None,
                },
            ),
            (
                full(),
                Model {
                    scheme: "https".into(),
                    username: "user".into(),
                    password: "pass".into(),
                    host: "example.com".into(),
                    port: Some(1234),
                    path: "/foo/bar".into(),
                    query: Some("baz".into()),
                    fragment: Some("quux".into()),
                },
            ),
        ];
        let schemes = ["http", "https", "ws", "wss", "ftp", "file"];
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for chain in 0..40 {
            let (mut u, mut m) = starts[chain % 2].clone();
            for step in 0..400 {
                let mut flow = Flow::new();
                let what: String;
                match rng.below(20) {
                    0 => {
                        let h = rng.word(HOST, 1, 12);
                        u.update_base_hostname(h.as_bytes(), &mut flow);
                        what = format!("update_base_hostname({h:?})");
                        m.host = h;
                    }
                    1 => {
                        let h = rng.word(HOST, 1, 12);
                        u.update_host_to_base_host(h.as_bytes(), &mut flow);
                        what = format!("update_host_to_base_host({h:?})");
                        m.host = h;
                    }
                    2 => {
                        let w = rng.word(WORD, 0, 6);
                        u.update_base_username(w.as_bytes(), &mut flow);
                        what = format!("update_base_username({w:?})");
                        m.username = w;
                    }
                    3 => {
                        let w = rng.word(WORD, 0, 6);
                        u.update_base_password(w.as_bytes(), &mut flow);
                        what = format!("update_base_password({w:?})");
                        m.password = w;
                    }
                    4 => {
                        // With an empty username, ada keeps the '@' (the "http://@h/" of
                        // credential_goldens), a form the model has no field for.
                        if m.username.is_empty() && !m.password.is_empty() {
                            u.update_base_password(b"", &mut flow);
                            what = "update_base_password(\"\")".into();
                        } else {
                            u.clear_password(&mut flow);
                            what = "clear_password".into();
                        }
                        m.password.clear();
                    }
                    5 => {
                        let p = if rng.below(5) == 0 {
                            OMITTED
                        } else {
                            rng.below(65536) as u32
                        };
                        u.update_base_port(p, &mut flow);
                        what = format!("update_base_port({p})");
                        m.port = (p != OMITTED).then_some(p);
                    }
                    6 => {
                        u.clear_port_in(&mut flow);
                        what = "clear_port".into();
                        m.port = None;
                    }
                    7 => {
                        let p = match rng.below(4) {
                            0 => String::new(),
                            1 => format!("//{}", rng.word(WORD, 0, 4)),
                            _ => format!("/{}", rng.word(WORD, 0, 8)),
                        };
                        u.update_base_pathname(p.as_bytes(), &mut flow);
                        what = format!("update_base_pathname({p:?})");
                        m.path = p;
                    }
                    8 => {
                        let p = format!("/{}", rng.word(WORD, 0, 5));
                        u.append_base_pathname(p.as_bytes(), &mut flow);
                        what = format!("append_base_pathname({p:?})");
                        m.path += &p;
                    }
                    9 => {
                        u.clear_pathname(&mut flow);
                        what = "clear_pathname".into();
                        m.path.clear();
                    }
                    10 => {
                        let q = rng.word(QUERY, 0, 8);
                        u.update_base_search(q.as_bytes(), &mut flow);
                        what = format!("update_base_search({q:?})");
                        m.query = if q.is_empty() {
                            None
                        } else {
                            Some(q.strip_prefix('?').unwrap_or(&q).to_string())
                        };
                    }
                    11 => {
                        let q = rng.word(QUERY, 0, 8);
                        u.update_base_search_encoded(
                            q.as_bytes(),
                            &character_sets::SPECIAL_QUERY_PERCENT_ENCODE,
                            &mut flow,
                        );
                        what = format!("update_base_search_encoded({q:?})");
                        m.query = Some(q);
                    }
                    12 => {
                        u.clear_search_in(&mut flow);
                        what = "clear_search".into();
                        m.query = None;
                    }
                    13 => {
                        let f = rng.word(FRAGMENT, 0, 8);
                        u.update_unencoded_base_hash(f.as_bytes(), &mut flow);
                        what = format!("update_unencoded_base_hash({f:?})");
                        m.fragment = Some(f);
                    }
                    14 => {
                        u.clear_hash_in(&mut flow);
                        what = "clear_hash".into();
                        m.fragment = None;
                    }
                    15 => {
                        let s = schemes[rng.below(schemes.len())];
                        u.set_scheme(s.as_bytes(), &mut flow);
                        what = format!("set_scheme({s:?})");
                        m.scheme = s.into();
                    }
                    16 => {
                        let s = schemes[rng.below(schemes.len())];
                        let with_colon = format!("{s}:");
                        u.set_scheme_from_view_with_colon(with_colon.as_bytes(), &mut flow);
                        u.scheme_type = scheme::get_scheme_type(s.as_bytes());
                        what = format!("set_scheme_from_view_with_colon({with_colon:?})");
                        m.scheme = s.into();
                    }
                    17 => {
                        let from = if rng.below(2) == 0 { http() } else { full() };
                        u.copy_scheme(&from, &mut flow);
                        what = format!("copy_scheme({})", from.href());
                        m.scheme = from.protocol().trim_end_matches(':').into();
                    }
                    18 => {
                        u.add_authority_slashes_if_needed(&mut flow);
                        what = "add_authority_slashes_if_needed".into();
                    }
                    _ => {
                        u.strip_trailing_spaces_from_opaque_path(&mut flow);
                        what = "strip_trailing_spaces_from_opaque_path".into();
                    }
                }
                assert!(!flow.too_long, "{what}");
                m.check(&u, &format!("chain {chain} step {step}: {what}"));
            }
        }
    }
}
