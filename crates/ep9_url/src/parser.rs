// Ported for ep9 from ada-url include/ada/parser.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/parser.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The URL parser: ada's `parser::parse_url_impl<url_aggregator, store_values>`
//! (`parser.cpp:1840-2863`), the state machine of the URL Standard's basic URL parser
//! (<https://url.spec.whatwg.org/#concept-basic-url-parser>) on the one URL type (R38 section 3).
//!
//! ```text
//!  parse_url_impl::<STORE_VALUES>(input, base, limit)               parser.cpp:1840-2863
//!   input longer than the limit                    -> Err            :1886-1891
//!   STORE_VALUES: the simple absolute and relative fast entries      :1902-1946
//!     (parse_fast_first, fast.rs); a hit: its href against the limit, the URL out
//!     (parse_or_same: a hit whose href is the input gives only the offsets)
//!   tabs and newlines out (a copy only when there is one)            :1950-1960
//!   C0 controls and spaces off both ends                             :1964
//!   STORE_VALUES: reserve the next power of two of the input length  :1966-1983
//!   the fragment cut off first, appended last                        :1986
//!   the state machine, 19 of the 20 states (FRAGMENT is never entered)
//!   every exit of a URL that parsed: finish (the limit, rule P-3)    :1870-1884, 2856-2862
//! ```
//!
//! **`STORE_VALUES`.** ada's template has 2 forms: `true` builds the URL (`ada::parse`);
//! `false` only decides whether the input parses (`ada::can_parse`). The `false` form still
//! writes the scheme, the host and the port (the host parser is the part that can fail), but
//! not the credentials, the path, the query or the fragment; it returns at the opaque path, the
//! path start and the path state, because nothing after them can fail. Its `Url` is used only
//! as the base of the next `false` parse inside `can_parse` (`lib.rs`): it never leaves the
//! crate. (ada appends the `%40` of a second `@` in the credentials in both forms,
//! `parser.cpp:2177-2191`; the port writes no credentials in the `false` form.)
//!
//! **Rule P-2.** ada keeps the result in the URL's `is_valid` flag and returns the URL. Here
//! each `is_valid = false` line is an `Err` that names its ada line, and each `return url`
//! after a call that failed is the `?` of a call that returns `Result` (the host and port
//! parsers). `tests/guards.rs` checks the marks.
//!
//! **Rule P-3.** Every edit takes the [`Flow`] of this parse. An offset that leaves `0 ..=
//! MAX_OFFSET` sets `flow.too_long`; the parse then ends as `Err` at the top of the next
//! state, or at `finish`. ada lets its 32-bit offsets wrap there and rejects at its final
//! length check; the results differ only for an href that passes 4 GiB and shrinks again
//! (R38 section 2.3, the limit note).
//!
//! The C++ forms and their Rust forms:
//!
//! ```text
//!  switch with [[fallthrough]]                 the next state and `continue` (the loop
//!  (SPECIAL_AUTHORITY_SLASHES, PORT)           condition holds: the position did not pass
//!                                              the end)
//!  default: unreachable() (FRAGMENT)           Err: no state goes to FRAGMENT
//!  tmp_buffer + a view into it                 Cow<[u8]>
//!  url_data[i] guarded by i != input_size      url_data.get(i) == Some(&c)
//!  base_url->x (a pointer that is not null)    a base that is Some
//!  ada_log, ADA_ASSERT_TRUE(validate())        none; debug_assert!
//! ```
//!
//! Not here: the simple absolute and relative fast paths and their scanners
//! (`parser.cpp:1-1839`) are in `fast.rs` (phase U5a, R38 section 3); this file has their
//! call (`:1902-1946`, [`parse_fast_first`]). Each gives the result of the general parser below, or
//! declines; [`parse_fast_first`] runs one of them and, on a miss, the general parser
//! ([`parse_general`]), each into the parse's own result (lever UP-30, DL URL-SPEED-SLOT).
//! [`parse_url_body`] with `FAST_ENTRIES = false` is the general parser alone: the
//! tests and the fuzz target `url_fast_paths` compare the 2. The `ada::url` form of the
//! template (`result_type_is_ada_url`) is out (R38 D-2). `parse_url` (`parser.h:59`,
//! `parser.cpp:2888-2891`) is `parse_url_impl::<true>`; `lib.rs` calls that.
//!
//! The reserve size is ada's formula, not R38's `checked_next_power_of_two` (the two differ
//! for a power of two: ada reserves the next one up). The size changes no result, so a size the
//! target cannot give (2 GiB on wasm32, for an input of 1 GiB or more) is skipped
//! (`Url::reserve`), not a panic. A relative input with a base also counts the part of the
//! base href that the parse copies ([`reserve_relative`]).

use std::borrow::Cow;

use crate::Parsed;
use crate::character_sets;
use crate::checkers;
use crate::components::OMITTED;
use crate::error::ParseError;
use crate::fast;
use crate::helpers;
use crate::href::Href;
use crate::scheme::SchemeType;
use crate::simd::{self, Table};
use crate::state::State;
use crate::unicode;
use crate::url::{Flow, Url, ix};

/// Parses `user_input` (UTF-8 bytes) against `base_url` into a URL with the length limit
/// `max_input_length`: ada `parser::parse_url_impl<url_aggregator, store_values>`
/// (`parser.cpp:1840-2863`, declared at `parser.h:67-69`). With `STORE_VALUES = false` the
/// result only tells whether the input parses (module docs).
pub(crate) fn parse_url_impl<const STORE_VALUES: bool>(
    user_input: &[u8],
    base_url: Option<&Url>,
    max_input_length: u32,
) -> Result<Url, ParseError> {
    parse_url_with_flow::<STORE_VALUES>(user_input, base_url, max_input_length, Flow::new())
}

/// The reserve size of the href buffer: ada's `(0xFFFFFFFF >> leading_zeroes(uint32_t(1 |
/// size))) + 1` (`parser.cpp:1978-1981`), the power of two above the highest bit of `1 |
/// size`. ada's sum wraps to 0 for a size of 2 GiB or more; here that size is the input length
/// (R38 section 4.3). The length check before it keeps `size` below 2^32.
fn reserve_capacity(input_len: usize) -> u32 {
    let size = u32::try_from(input_len).unwrap_or(u32::MAX);
    (u32::MAX >> helpers::leading_zeroes(1 | size))
        .checked_add(1)
        .unwrap_or(size)
}

/// The reserve size of a parse with a base; `input` = the input after the tab and newline
/// removal and the trim (with its fragment). The test of the scheme state comes first: an
/// ASCII letter, then letters, digits, `+`, `-` and `.`, then `:` (the state reads the same
/// bytes again; the size is a hint, so a test that differed would change no result). With no
/// scheme, the relative or file state copies parts of the base: [`reserve_relative`] of the
/// input. With the scheme of a special base and no `//` after it, the special relative or
/// authority state (or the file state with a file base) copies the same parts:
/// [`reserve_relative`] of the bytes after the `:`. Any other input reserves ada's size
/// ([`reserve_capacity`]), so an absolute input does not take the size of the base. The byte
/// compare of the scheme comes last ([`reserve_same_scheme`]): most inputs with a scheme have
/// the `//`. Out of line: the fast entry shares the body of [`parse_url_body`].
#[inline(never)]
fn reserve_with_base(input_len: usize, base: &Url, input: &[u8]) -> u32 {
    let scheme_end = match input.split_first() {
        Some((&first, tail)) if checkers::is_alpha(first) => {
            1 + tail
                .iter()
                .take_while(|&&b| unicode::is_alnum_plus(b))
                .count()
        }
        _ => 0,
    };
    let (scheme, rest) = match input.split_at_checked(scheme_end + 1) {
        Some(parts) if scheme_end != 0 && parts.0.last() == Some(&b':') => parts,
        _ => return reserve_relative(input_len, base, input),
    };
    if base.is_special() && !rest.starts_with(b"//") {
        reserve_same_scheme(input_len, base, scheme, rest)
    } else {
        reserve_capacity(input_len)
    }
}

/// The last test of [`reserve_with_base`]: whether `scheme` (with its `:`, any case) is the
/// scheme of the special `base`. Out of line: few inputs come here, and without the call
/// [`reserve_with_base`] saves no register.
#[inline(never)]
fn reserve_same_scheme(input_len: usize, base: &Url, scheme: &[u8], rest: &[u8]) -> u32 {
    if scheme.eq_ignore_ascii_case(base.get_protocol()) {
        reserve_relative(input_len, base, rest)
    } else {
        reserve_capacity(input_len)
    }
}

/// The reserve size of a parse with a base that copies parts of it ([`reserve_with_base`]):
/// [`reserve_capacity`] of the input, or the part of the base href that the parse copies plus
/// the input length when that is larger. ada reserves for the input alone
/// (`parser.cpp:1978-1982`), and its buffer starts in the 15-byte inline buffer of a
/// `std::string`. A relative input takes parts of the base href, so with the input's size
/// alone the buffer here grows during the parse (each growth is a heap block). The part
/// copied, by the first 2 bytes of `rest` (a slash is `/`, or `\` with a special base):
///
/// ```text
///  2 slashes   //h/x   the base scheme                        (the authority or file host
///                                                              state takes the rest)
///  1 slash     /x      the base scheme and authority          (pathname_start)
///  else        x ?q    the base href before its hash: the     (relative or file state; it
///  (or empty)  #f      relative and file states copy it all   then cuts the query and the
///                      before they cut the query and path     last path segment)
/// ```
///
/// So the size is ada's size, or at most the longest the buffer gets in the parse plus the
/// input length (2 more in the 1-slash row when the base has the `/.` path prefix of a URL with
/// no host): never more than a buffer that grows from ada's size holds, plus the input (and
/// those 2). The size is a hint ([`Url::reserve`]); a sum that does not fit a `u32` gives
/// `u32::MAX`.
fn reserve_relative(input_len: usize, base: &Url, rest: &[u8]) -> u32 {
    let is_slash = |c: Option<&u8>| match c {
        Some(b'/') => true,
        Some(b'\\') => base.is_special(),
        _ => false,
    };
    let c = &base.components;
    let copied = if is_slash(rest.first()) {
        if is_slash(rest.get(1)) {
            ix(c.protocol_end)
        } else {
            ix(c.pathname_start)
        }
    } else if c.hash_start != OMITTED {
        ix(c.hash_start)
    } else {
        base.get_href_size()
    };
    let with_base = copied
        .checked_add(input_len)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(u32::MAX);
    reserve_capacity(input_len).max(with_base)
}

/// The end of a parse whose URL is valid: ada's `enforce_max_input_length` lambda
/// (`parser.cpp:1870-1884`), which only the `STORE_VALUES` form checks, and rule P-3's
/// `flow.too_long`. Invariants I-1 (an ASCII href) and I-2 (`validate`) are checked in debug
/// builds (R38 section 4.2).
fn finish<const STORE_VALUES: bool>(
    url: &Url,
    flow: &Flow,
    max_input_length: u32,
) -> Result<(), ParseError> {
    if flow.too_long {
        return Err(ParseError::Invalid); // P-3
    }
    if STORE_VALUES && url.buffer.len() as u64 > u64::from(max_input_length) {
        return Err(ParseError::Invalid); // ada :1875
    }
    debug_assert!(url.validate(), "{}", url.to_diagram());
    debug_assert!(url.buffer.is_ascii(), "invariant I-1: {}", url.to_diagram());
    Ok(())
}

/// The body of [`parse_url_impl`] with the flow of the parse given: the tests of rule P-3 give
/// a flow with a small hard bound.
pub(crate) fn parse_url_with_flow<const STORE_VALUES: bool>(
    user_input: &[u8],
    base_url: Option<&Url>,
    max_input_length: u32,
    flow: Flow,
) -> Result<Url, ParseError> {
    parse_url_body::<STORE_VALUES, true>(user_input, base_url, max_input_length, flow)
}

/// What a parse that stores values gives: the [`Url`] ([`parse_url_impl`]), or [`Parsed`], which
/// holds no `Url` when the href is the input ([`parse_or_same`], step C1). [`parse_fast_first`]
/// makes it in place, so there is one body of the fast entries for the 2 forms (and one
/// `unsafe` call per SIMD body: the type of the result picks the form).
pub(crate) trait Answer: Sized {
    /// A hit whose href is `input`.
    fn same(input: &[u8], same: fast::Same, max_len: u32) -> Self;
    /// A hit of the simple absolute path with another href.
    fn built(url: Url, max_len: u32) -> Self;
    /// A hit whose href is `text`, which is not the input (`fast::ipv6_hit`).
    fn rewritten(text: &[u8], same: fast::Same, max_len: u32) -> Self;
    /// A hit of the simple relative path.
    fn relative(base: &Url, input: &[u8], hit: &fast::RelativeHit, max_len: u32) -> Self;
    /// The general parser ([`parse_general`]), after a miss: its `Url` is made in the result.
    fn general(input: &[u8], base: Option<&Url>, max_len: u32, flow: Flow) -> Self;
    /// A failure.
    fn failed(e: ParseError) -> Self;
}

impl Answer for Result<Url, ParseError> {
    /// The `Url` is made here, in the parse's result, from the input (lever UP-31), with the 6
    /// fields of `fast::hit_url`; debug builds check that `Url`, the one returned (one href, one
    /// heap block past 126 bytes). The href is the input, at most `max_len` bytes (the caller
    /// checked it): ada :1931 holds.
    #[inline(always)]
    fn same(input: &[u8], same: fast::Same, max_len: u32) -> Self {
        debug_assert!(input.len() as u64 <= u64::from(max_len));
        let url = Url {
            buffer: Href::from_slice(input),
            components: same.components,
            max_len,
            scheme_type: same.scheme_type,
            host_type: same.host_type,
            has_opaque_path: false,
        };
        debug_check(&url);
        Ok(url)
    }

    #[inline(always)]
    fn built(url: Url, max_len: u32) -> Self {
        check_href_len(url.buffer.len(), max_len)?;
        debug_check(&url);
        Ok(url)
    }

    #[inline(always)]
    fn rewritten(text: &[u8], same: fast::Same, max_len: u32) -> Self {
        check_href_len(text.len(), max_len)?;
        let url = fast::Hit::Input(same).into_url(text, max_len);
        debug_check(&url);
        Ok(url)
    }

    /// Out of line: the 3 bodies of the parse share it, and its `Url` is made in the result.
    #[inline(never)]
    fn relative(base: &Url, input: &[u8], hit: &fast::RelativeHit, max_len: u32) -> Self {
        check_href_len(hit.href_len(input), max_len)?;
        let url = hit.url(base, input, max_len);
        debug_check(&url);
        Ok(url)
    }

    #[inline(always)]
    fn general(input: &[u8], base: Option<&Url>, max_len: u32, flow: Flow) -> Self {
        general_url::<true>(input, base, max_len, flow)
    }

    #[inline(always)]
    fn failed(e: ParseError) -> Self {
        Err(e)
    }
}

impl Answer for Result<Parsed, ParseError> {
    /// The offsets and the scheme type: no `Url`, no copy of the input. Debug builds make the
    /// `Url` and check it.
    #[inline(always)]
    fn same(input: &[u8], same: fast::Same, max_len: u32) -> Self {
        debug_assert!(<Result<Url, ParseError> as Answer>::same(input, same, max_len).is_ok());
        Ok(Parsed::Same {
            components: same.components,
            scheme_type: same.scheme_type,
        })
    }

    #[inline(always)]
    fn built(url: Url, max_len: u32) -> Self {
        check_href_len(url.buffer.len(), max_len)?;
        debug_check(&url);
        Ok(Parsed::Url(url))
    }

    #[inline(always)]
    fn rewritten(text: &[u8], same: fast::Same, max_len: u32) -> Self {
        check_href_len(text.len(), max_len)?;
        let url = fast::Hit::Input(same).into_url(text, max_len);
        debug_check(&url);
        Ok(Parsed::Url(url))
    }

    /// As for the `Url` form, and written out here for the same reason: a `map` of that result moves
    /// the `Url` once more.
    #[inline(never)]
    fn relative(base: &Url, input: &[u8], hit: &fast::RelativeHit, max_len: u32) -> Self {
        check_href_len(hit.href_len(input), max_len)?;
        let url = hit.url(base, input, max_len);
        debug_check(&url);
        Ok(Parsed::Url(url))
    }

    /// Out of line, as [`general_url`]: the 2 differ only in the type around the `Url`.
    #[inline(never)]
    fn general(input: &[u8], base: Option<&Url>, max_len: u32, flow: Flow) -> Self {
        if has_no_scheme(input, base) {
            return Err(ParseError::Invalid);
        }
        let mut out = Ok(Parsed::Url(Url::new(max_len)));
        if let Ok(Parsed::Url(url)) = &mut out
            && let Err(e) = parse_general::<true>(input, base, max_len, flow, url)
        {
            out = Err(e);
        }
        out
    }

    #[inline(always)]
    fn failed(e: ParseError) -> Self {
        Err(e)
    }
}

/// The limit of the parse for the href of a fast hit, `len` bytes long (ada `parser.cpp:1931`).
#[inline(always)]
fn check_href_len(len: usize, max_len: u32) -> Result<(), ParseError> {
    if over_the_limit(len, max_len) {
        return Err(ParseError::Invalid); // ada :1931
    }
    Ok(())
}

/// Whether the general parser would fail in its no scheme state (ada `parser.cpp:2100`): there is
/// no base, and no `:` in the input (the tabs, newlines, spaces and controls that the parser drops
/// first are none). Tested before it, so such a text costs no `Url`.
#[inline(always)]
fn has_no_scheme(input: &[u8], base: Option<&Url>) -> bool {
    base.is_none() && helpers::find_byte(input, b':').is_none()
}

/// [`parse_url_impl`] in the form of [`crate::parse_or_same`].
pub(crate) fn parse_or_same(
    user_input: &[u8],
    base_url: Option<&Url>,
    max_input_length: u32,
) -> Result<Parsed, ParseError> {
    parse_stored(user_input, base_url, max_input_length, Flow::new())
}

/// The scheme of an input that takes the simple absolute path; any other input with a base takes the
/// simple relative path (ada `parser.cpp:1902-1926`). The absolute path runs with no base, and with a
/// base for an input that starts with one of its 5 schemes and `//` (step C4: such an input does not
/// read the base, so the base changes nothing; ada runs its relative path, which declines, and then
/// the general parser). ada skips the absolute path for a host that starts with a digit or `[` and
/// for an `@` in the first 16 bytes of the authority (`authority_has_at`); here the path takes the
/// IPv4 hosts that are their own serialization and the IPv6 hosts (steps U1 and U3), and declines
/// any other form of an IPv4 host and an `@` itself. So a URL with no `@` (most URLs) does not pay
/// for a gate, and one with credentials pays for a miss of the path.
#[inline(always)]
pub(crate) fn absolute_scheme(input: &[u8], base: Option<&Url>) -> Option<fast::SimpleScheme> {
    // Most inputs with a base have no scheme: the first byte tells.
    if base.is_none() || matches!(input.first(), Some(b'h' | b'w' | b'f')) {
        fast::simple_special_scheme(input)
    } else {
        None
    }
}

/// A parse that stores values with the fast entries on: the simple absolute or the simple relative
/// path ([`absolute_scheme`]) with body `scan`, and on a miss the general parser
/// ([`parse_general`]). Each writes this function's result (lever UP-30, DL URL-SPEED-SLOT): the
/// `Url` is not moved again into another `Result` (on x86-64 a move of its 168 bytes is a libc
/// call). A hit whose href is the input (lever UP-31) and a hit of the relative path give no `Url`:
/// it is made in the result ([`Answer`]). The 2 paths have their own branches, so a hit of one does
/// not carry the result type of the other. The fast paths run on a new flow with the bound of the
/// parse: a break there is a miss, and `flow` stays as it is. ada `parser.cpp:1902-1946`, then
/// `:1948-2863` on a miss. The caller has checked the input length (ada :1890). `scan` is the body
/// of table url-scan for every scanner call of the paths: [`parse_stored`] picks it once and calls
/// `simd::scan::parse_fast_first_with`, which on x86-64 and aarch64 runs this function inside the
/// function of the SIMD body (lever UP-7; so inline there, as the fast paths are); the general
/// parser stays one call there.
#[cfg_attr(any(target_arch = "x86_64", target_arch = "aarch64"), inline(always))]
pub(crate) fn parse_fast_first<R: Answer>(
    scan: impl fast::Scan,
    user_input: &[u8],
    base_url: Option<&Url>,
    max_input_length: u32,
    flow: Flow,
) -> R {
    // Each arm is in tail place and writes the result in place (a Result kept in a local and
    // returned later is copied again).
    let bound = flow.same_bound();
    if let Some(scheme) = absolute_scheme(user_input, base_url) {
        return match fast::after_simple_scheme(scan, user_input, scheme, max_input_length, bound) {
            Some(fast::Hit::Input(same)) => R::same(user_input, same, max_input_length),
            Some(fast::Hit::Built(url)) => R::built(url, max_input_length),
            None if scheme.host_starts_with_bracket(user_input) => {
                parse_ipv6_url(user_input, base_url, scheme, max_input_length, flow)
            }
            None => R::general(user_input, base_url, max_input_length, flow),
        };
    }
    if let Some(base) = base_url
        && let Some(hit) = fast::try_parse_simple_relative(scan, user_input, base, bound)
    {
        return R::relative(base, user_input, &hit, max_input_length);
    }
    R::general(user_input, base_url, max_input_length, flow)
}

/// [`parse_fast_first`] for an input whose host starts with a `[` (step U3): [`fast::ipv6_hit`], and on
/// a miss the general parser. Out of line: few URLs have such a host, and the bodies of the parse share
/// this copy.
#[inline(never)]
fn parse_ipv6_url<R: Answer>(
    user_input: &[u8],
    base_url: Option<&Url>,
    scheme: fast::SimpleScheme,
    max_input_length: u32,
    flow: Flow,
) -> R {
    let mut text = Href::new();
    let bound = flow.same_bound();
    match fast::ipv6_hit(user_input, scheme, max_input_length, bound, &mut text) {
        Some(fast::Hit::Input(same)) if text.is_empty() => {
            R::same(user_input, same, max_input_length)
        }
        Some(fast::Hit::Input(same)) => R::rewritten(&text, same, max_input_length),
        Some(fast::Hit::Built(url)) => R::built(url, max_input_length),
        None => R::general(user_input, base_url, max_input_length, flow),
    }
}

/// The fast part of [`parse_fast_first`] alone, for the tests and the fuzz hook: the hit, or `None` on
/// a miss. A relative hit comes as the `Url` that the parse makes of it.
#[allow(
    dead_code,
    reason = "the tests and the fuzz hook (a cargo fuzz build only) call it; the parse does not"
)]
pub(crate) fn fast_entry(
    scan: impl fast::Scan,
    user_input: &[u8],
    base_url: Option<&Url>,
    max_input_length: u32,
    flow: &Flow,
) -> Option<fast::Hit> {
    let bound = flow.same_bound();
    if let Some(scheme) = absolute_scheme(user_input, base_url) {
        return fast::after_simple_scheme(scan, user_input, scheme, max_input_length, bound)
            .or_else(|| {
                fast::ipv6_hit_built(user_input, scheme, max_input_length, flow.same_bound())
            });
    }
    let base = base_url?;
    let hit = fast::try_parse_simple_relative(scan, user_input, base, bound)?;
    Some(fast::Hit::Built(hit.url(
        base,
        user_input,
        max_input_length,
    )))
}

/// Whether an input of `len` bytes is longer than the limit of the parse (the limit of the
/// Options, ada's `ada::get_max_input_length()`; `u64`, so a 32-bit `usize` cannot cut it).
#[inline(always)]
fn over_the_limit(len: usize, max_input_length: u32) -> bool {
    len as u64 > u64::from(max_input_length)
}

/// A parse that stores values with the fast entries on, in the form `R`: the length check
/// (ada :1890), then the simple absolute and relative fast paths (before the tab and newline
/// scan) and the general parser on a miss, both writing this function's result (lever UP-30):
/// one dispatch on the body of table url-scan, picked once.
#[inline]
fn parse_stored<R: Answer>(
    user_input: &[u8],
    base_url: Option<&Url>,
    max_input_length: u32,
    flow: Flow,
) -> R {
    if over_the_limit(user_input.len(), max_input_length) {
        return R::failed(ParseError::Invalid);
    }
    simd::scan::parse_fast_first_with(
        simd::pick(Table::Scan),
        user_input,
        base_url,
        max_input_length,
        flow,
    )
}

/// The invariants of a fast hit, in debug builds: `validate` (I-2) and an ASCII href (I-1).
#[inline(always)]
fn debug_check(url: &Url) {
    debug_assert!(url.validate(), "{}", url.to_diagram());
    debug_assert!(url.buffer.is_ascii(), "invariant I-1: {}", url.to_diagram());
}

/// The body of the parser: [`parse_url_with_flow`] with `FAST_ENTRIES = true` (ada's code);
/// with `false`, the general parser alone (no fast entry), which the tests of `fast.rs` and
/// the fuzz target `url_fast_paths` compare with the fast paths.
pub(crate) fn parse_url_body<const STORE_VALUES: bool, const FAST_ENTRIES: bool>(
    user_input: &[u8],
    base_url: Option<&Url>,
    max_input_length: u32,
    flow: Flow,
) -> Result<Url, ParseError> {
    if STORE_VALUES && FAST_ENTRIES {
        return parse_stored(user_input, base_url, max_input_length, flow);
    }
    // We refuse to parse URL strings that exceed the maximum input length.
    if over_the_limit(user_input.len(), max_input_length) {
        return Err(ParseError::Invalid); // ada :1890
    }
    // ada :1895-1897 `url.is_valid &= base_url->is_valid`: a Url is always a URL that parsed.
    general_url::<STORE_VALUES>(user_input, base_url, max_input_length, flow)
}

/// The general parser ([`parse_general`]) with its `Url` in this function's result. ada makes
/// the URL first; here it is made after the fast entry, which builds its own.
#[inline(never)]
fn general_url<const STORE_VALUES: bool>(
    user_input: &[u8],
    base_url: Option<&Url>,
    max_input_length: u32,
    flow: Flow,
) -> Result<Url, ParseError> {
    if has_no_scheme(user_input, base_url) {
        return Err(ParseError::Invalid);
    }
    let mut out = Ok(Url::new(max_input_length));
    if let Ok(url) = &mut out
        && let Err(e) =
            parse_general::<STORE_VALUES>(user_input, base_url, max_input_length, flow, url)
    {
        out = Err(e);
    }
    out
}

/// The general parser: the state machine of ada `parser.cpp:1948-2863` (the part of
/// `parse_url_impl` after the fast entries). `url` is a new `Url` with the limit of the parse,
/// in the place where the caller wants the result (ada builds its result in place too): no
/// move of the 168 bytes at the end, and one body for the 2 forms of the result ([`Answer`]).
/// On an `Err` it holds a part of a URL, which the caller drops. Out of line, so the SSE2, SSSE3
/// and picked bodies of the parse (`simd::scan::parse_fast_first_with`) share one copy of it.
/// The caller has checked the input length (ada :1890).
#[inline(never)]
fn parse_general<const STORE_VALUES: bool>(
    user_input: &[u8],
    base_url: Option<&Url>,
    max_input_length: u32,
    mut flow: Flow,
    url: &mut Url,
) -> Result<(), ParseError> {
    let mut state = State::SchemeStart;

    let tmp_buffer: Cow<'_, [u8]> = if unicode::has_tabs_or_newline(user_input) {
        // ada: "Optimization opportunity: Instead of copying and then pruning, we could just
        // directly build the string from user_input."
        let mut owned = user_input.to_vec();
        helpers::remove_ascii_tab_or_newline(&mut owned);
        Cow::Owned(owned)
    } else {
        Cow::Borrowed(user_input)
    };
    let mut url_data: &[u8] = &tmp_buffer;

    // Leading and trailing control characters are uncommon and easy to deal with.
    helpers::trim_c0_whitespace(&mut url_data);

    if STORE_VALUES {
        // ada: "This is *very* important. This line should *not* be removed hastily."
        url.reserve(match base_url {
            None => reserve_capacity(user_input.len()),
            Some(base) => reserve_with_base(user_input.len(), base, url_data),
        });
    }

    // Most URLs have no fragment. It is added last, so the buffer only grows at its end.
    let fragment = helpers::prune_hash(&mut url_data);

    // url_data no longer has its fragment. input_position runs from 0 to input_size; a read at
    // input_size is the EOF code point (url_data.get gives None).
    let mut input_position: usize = 0;
    let input_size = url_data.len();
    while input_position <= input_size {
        if flow.too_long {
            return Err(ParseError::Invalid); // P-3
        }
        let c = url_data.get(input_position).copied();
        match state {
            State::SchemeStart => {
                // If c is an ASCII alpha, append c, lowercased, to buffer, and set state to
                // scheme state.
                if c.is_some_and(checkers::is_alpha) {
                    state = State::Scheme;
                    input_position += 1;
                } else {
                    // Otherwise, if state override is not given, set state to no scheme state
                    // and decrease pointer by 1.
                    state = State::NoScheme;
                }
            }
            State::Scheme => {
                // If c is an ASCII alphanumeric, U+002B (+), U+002D (-), or U+002E (.),
                // append c, lowercased, to buffer.
                while url_data
                    .get(input_position)
                    .is_some_and(|&b| unicode::is_alnum_plus(b))
                {
                    input_position += 1;
                }
                // Otherwise, if c is U+003A (:), then:
                if url_data.get(input_position) == Some(&b':') {
                    // The colon goes along instead of being added back.
                    let with_colon = url_data.get(..=input_position).unwrap_or_default();
                    if !url.parse_scheme_with_colon::<false>(with_colon, &mut flow) {
                        // ada :2039-2041 returns the URL as it is; without a state override
                        // the call always returns true (url_aggregator.cpp:43-147).
                        return finish::<STORE_VALUES>(url, &flow, max_input_length);
                    }

                    if url.scheme_type == SchemeType::File {
                        // If url's scheme is "file", set state to file state.
                        state = State::File;
                    } else if url.is_special()
                        && base_url.is_some_and(|base| base.scheme_type == url.scheme_type)
                    {
                        // Otherwise, if url is special, base is non-null, and base's scheme is
                        // url's scheme: set state to special relative or authority state.
                        state = State::SpecialRelativeOrAuthority;
                    } else if url.is_special() {
                        // Otherwise, if url is special, set state to special authority
                        // slashes state.
                        state = State::SpecialAuthoritySlashes;
                    } else if input_position + 1 < input_size
                        && url_data.get(input_position + 1) == Some(&b'/')
                    {
                        // Otherwise, if remaining starts with an U+002F (/), set state to path
                        // or authority state and increase pointer by 1.
                        state = State::PathOrAuthority;
                        input_position += 1;
                    } else {
                        // Otherwise, set url's path to the empty string and set state to
                        // opaque path state.
                        state = State::OpaquePath;
                    }
                    input_position += 1;
                } else {
                    // Otherwise, if state override is not given, set buffer to the empty
                    // string, state to no scheme state, and start over (from the first code
                    // point in input).
                    state = State::NoScheme;
                    input_position = 0;
                }
            }
            State::NoScheme => {
                // The fragment was cut off before the state machine ran, so "c is U+0023 (#)"
                // holds exactly when a fragment was found and nothing else is before it.
                let c_is_hash = fragment.is_some() && input_position == input_size;
                // If base is null, or base has an opaque path and c is not U+0023 (#),
                // validation error, return failure.
                let Some(base) = base_url.filter(|base| !base.has_opaque_path || c_is_hash) else {
                    return Err(ParseError::Invalid); // ada :2100
                };
                if base.has_opaque_path && c_is_hash {
                    // Otherwise, if base has an opaque path and c is U+0023 (#), set url's
                    // scheme to base's scheme, url's path to base's path, url's query to
                    // base's query, and set state to fragment state.
                    url.copy_scheme(base, &mut flow);
                    url.has_opaque_path = base.has_opaque_path;
                    url.update_base_pathname(base.get_pathname(), &mut flow);
                    copy_base_search(url, base, &mut flow);
                    url.update_unencoded_base_hash(fragment.unwrap_or_default(), &mut flow);
                    return finish::<STORE_VALUES>(url, &flow, max_input_length);
                } else if base.scheme_type != SchemeType::File {
                    // Otherwise, if base's scheme is not "file", set state to relative state
                    // and decrease pointer by 1.
                    state = State::RelativeScheme;
                } else {
                    // Otherwise, set state to file state and decrease pointer by 1.
                    state = State::File;
                }
            }
            State::Authority => {
                // Most URLs have no '@': then there is no userinfo to read.
                if helpers::find_byte_from(url_data, b'@', input_position).is_none() {
                    state = State::Host;
                    continue;
                }
                // https://user:pass@example.com:1234/foo/bar?baz#quux
                // --------^
                // The userinfo ends at the last '@' of the authority, and its first ':' splits it.
                // '@' and ':' are in the userinfo percent-encode set, so each part is encoded in
                // one step (step S8). ada walks the '@' one by one and appends each piece to the
                // username or the password, with "%40" between 2 of them (:2146-2264): the same
                // bytes.
                let view = helpers::substring_from(url_data, input_position);
                let mut last_at = None;
                let mut from = 0;
                let end_of_authority = loop {
                    let rest = view.get(from..).unwrap_or_default();
                    // The delimiters are @, /, ? and \ (special).
                    let found = from
                        + if url.is_special() {
                            helpers::find_authority_delimiter_special(rest)
                        } else {
                            helpers::find_authority_delimiter(rest)
                        };
                    if view.get(found) != Some(&b'@') {
                        break found;
                    }
                    last_at = Some(found);
                    from = found + 1;
                };
                if let Some(at) = last_at {
                    // If atSignSeen is true and the bytes after the last '@' are the empty string,
                    // validation error, return failure.
                    if at + 1 >= end_of_authority {
                        return Err(ParseError::Invalid); // ada :2249
                    }
                    if STORE_VALUES {
                        let userinfo = view.get(..at).unwrap_or_default();
                        let (username, password) = match helpers::find_byte(userinfo, b':') {
                            Some(colon) => (
                                userinfo.get(..colon).unwrap_or_default(),
                                userinfo.get(colon + 1..).unwrap_or_default(),
                            ),
                            None => (userinfo, &b""[..]),
                        };
                        url.write_credentials(username, password, &mut flow);
                    }
                    input_position += at + 1;
                }
                state = State::Host;
            }
            State::SpecialRelativeOrAuthority => {
                // If c is U+002F (/) and remaining starts with U+002F (/), then set state to
                // special authority ignore slashes state and increase pointer by 1.
                if starts_with_two_slashes(url_data, input_position) {
                    state = State::SpecialAuthorityIgnoreSlashes;
                    input_position += 2;
                } else {
                    // Otherwise, validation error, set state to relative state and decrease
                    // pointer by 1.
                    state = State::RelativeScheme;
                }
            }
            State::PathOrAuthority => {
                // If c is U+002F (/), then set state to authority state.
                if c == Some(b'/') {
                    state = State::Authority;
                    input_position += 1;
                } else {
                    // Otherwise, set state to path state, and decrease pointer by 1.
                    state = State::Path;
                }
            }
            State::RelativeScheme => {
                // Reached only from the no scheme state and the special relative or authority
                // state, both with a base.
                let Some(base) = base_url else {
                    return Err(ParseError::Invalid);
                };
                if c == Some(b'/') || (base.is_special() && c == Some(b'\\')) {
                    // Set url's scheme to base's scheme. If c is U+002F (/), or url is special
                    // and c is U+005C (\) (a validation error), then set state to relative slash
                    // state.
                    url.copy_scheme(base, &mut flow);
                    state = State::RelativeSlash;
                } else {
                    // Set url's scheme to base's scheme, url's username to base's username, url's
                    // password to base's password, url's host to base's host, url's port to
                    // base's port, url's path to a clone of base's path, and url's query to
                    // base's query.
                    if base.has_authority() {
                        url.copy_base_prefix(base, copied_of_base(base, c), &mut flow);
                    } else {
                        url.copy_scheme(base, &mut flow);
                        copy_base_authority(url, base, &mut flow);
                        // Cloning the base path includes cloning the has_opaque_path flag.
                        url.has_opaque_path = base.has_opaque_path;
                        url.update_base_pathname(base.get_pathname(), &mut flow);
                        copy_base_search(url, base, &mut flow);
                    }
                    url.has_opaque_path = base.has_opaque_path;

                    if c == Some(b'?') {
                        // If c is U+003F (?), then set url's query to the empty string, and
                        // state to query state.
                        state = State::Query;
                    } else if c.is_some() {
                        // Otherwise, if c is not the EOF code point: set url's query to null.
                        url.clear_search_in(&mut flow);
                        // Shorten url's path.
                        shorten_pathname(url, &mut flow);
                        // Set state to path state and decrease pointer by 1.
                        state = State::Path;
                        continue;
                    }
                }
                input_position += 1;
            }
            State::RelativeSlash => {
                // Reached only from the relative state, with a base.
                let Some(base) = base_url else {
                    return Err(ParseError::Invalid);
                };
                if url.is_special() && (c == Some(b'/') || c == Some(b'\\')) {
                    // If url is special and c is U+002F (/) or U+005C (\), then set state to
                    // special authority ignore slashes state.
                    state = State::SpecialAuthorityIgnoreSlashes;
                } else if c == Some(b'/') {
                    // Otherwise, if c is U+002F (/), then set state to authority state.
                    state = State::Authority;
                } else {
                    // Otherwise, set url's username to base's username, url's password to
                    // base's password, url's host to base's host, url's port to base's port,
                    // state to path state, and then, decrease pointer by 1.
                    if base.has_authority() {
                        url.copy_base_prefix(base, ix(base.components.pathname_start), &mut flow);
                    } else {
                        copy_base_authority(url, base, &mut flow);
                    }
                    state = State::Path;
                    continue;
                }
                input_position += 1;
            }
            State::SpecialAuthoritySlashes => {
                // If c is U+002F (/) and remaining starts with U+002F (/), then set state to
                // special authority ignore slashes state and increase pointer by 1.
                if starts_with_two_slashes(url_data, input_position) {
                    input_position += 2;
                }
                // ada: [[fallthrough]] to the special authority ignore slashes state.
                state = State::SpecialAuthorityIgnoreSlashes;
            }
            State::SpecialAuthorityIgnoreSlashes => {
                // If c is neither U+002F (/) nor U+005C (\), then set state to authority state
                // and decrease pointer by 1.
                while matches!(url_data.get(input_position), Some(b'/' | b'\\')) {
                    input_position += 1;
                }
                state = State::Authority;
            }
            State::Query => {
                if STORE_VALUES {
                    // Let queryPercentEncodeSet be the special-query percent-encode set if url
                    // is special; otherwise the query percent-encode set.
                    let query_percent_encode_set = if url.is_special() {
                        &character_sets::SPECIAL_QUERY_PERCENT_ENCODE
                    } else {
                        &character_sets::QUERY_PERCENT_ENCODE
                    };
                    // Percent-encode after encoding, with encoding, buffer, and
                    // queryPercentEncodeSet, and append the result to url's query.
                    url.update_base_search_encoded(
                        helpers::substring_from(url_data, input_position),
                        query_percent_encode_set,
                        &mut flow,
                    );
                    if let Some(hash) = fragment {
                        url.update_unencoded_base_hash(hash, &mut flow);
                    }
                }
                return finish::<STORE_VALUES>(url, &flow, max_input_length);
            }
            State::Host => {
                let mut host_view = helpers::substring_from(url_data, input_position);
                let (location, found_colon) =
                    helpers::get_host_delimiter_location(url.is_special(), &mut host_view);
                // ada: npos gives input_size; the location is never npos (it is at most the
                // length of the view, which ends at input_size).
                input_position += location;
                // Otherwise, if c is U+003A (:) and insideBrackets is false, then: (found_colon
                // is true if and only if a colon was found outside brackets.)
                if found_colon {
                    // If buffer is the empty string, validation error, return failure. Let
                    // host be the result of host parsing buffer with url is not special.
                    url.parse_host(host_view, &mut flow)?; // ada :2495-2497
                    // Set url's host to host, buffer to the empty string, and state to port
                    // state.
                    state = State::Port;
                    input_position += 1;
                } else {
                    // Otherwise, if c is the EOF code point, U+002F (/), U+003F (?), or U+0023
                    // (#), or url is special and c is U+005C (\): get_host_delimiter_location
                    // stops at a colon outside brackets or at one of those.
                    if host_view.is_empty() && url.is_special() {
                        // If url is special and host_view is the empty string, validation
                        // error, return failure.
                        return Err(ParseError::Invalid); // ada :2513
                    }
                    // Let host be the result of host parsing host_view with url is not
                    // special.
                    if host_view.is_empty() {
                        url.update_base_hostname(b"", &mut flow);
                    } else {
                        url.parse_host(host_view, &mut flow)?; // ada :2521-2523
                    }
                    // Set url's host to host, and state to path start state.
                    state = State::PathStart;
                }
            }
            State::OpaquePath => {
                // Opaque path, query, and fragment are always valid: the parser would only
                // percent-encode them. So the validation-only form returns here, after it sets
                // has_opaque_path: when this URL is the base of a validation-only parse in
                // can_parse, the no scheme state must refuse a relative input
                // (can_parse("", "W:") is false).
                if !STORE_VALUES {
                    url.has_opaque_path = true;
                    return finish::<STORE_VALUES>(url, &flow, max_input_length);
                }
                let mut view = helpers::substring_from(url_data, input_position);
                // If c is U+003F (?), then set url's query to the empty string and state to
                // query state.
                match helpers::find_byte(view, b'?') {
                    Some(location) => {
                        view = view.get(..location).unwrap_or(view);
                        state = State::Query;
                        input_position += location + 1;
                    }
                    None => input_position = input_size + 1,
                }
                url.has_opaque_path = true;

                // A final space is written as "%20". The buffer holds only the scheme, and an
                // opaque path takes no "/." guard, so the path is encoded straight into its end
                // (step S5; ada: update_base_pathname with an encoded copy).
                debug_assert!(flow.too_long || url.is_at_path());
                let (view, final_space) = match view.split_last() {
                    Some((&b' ', head)) => (head, true),
                    _ => (view, false),
                };
                unicode::percent_encode_append(
                    view,
                    &character_sets::C0_CONTROL_PERCENT_ENCODE,
                    &mut url.buffer,
                );
                if final_space {
                    url.buffer.extend_from_slice(b"%20");
                }
            }
            State::Port => {
                let port_view = helpers::substring_from(url_data, input_position);
                input_position += url.parse_port(port_view, true, &mut flow)?; // ada :2575-2578
                // ada: [[fallthrough]] to the path start state.
                state = State::PathStart;
            }
            State::PathStart => {
                // Path, query, and fragment are always valid: the parser would only
                // percent-encode them. So the validation-only form returns here.
                if !STORE_VALUES {
                    return finish::<STORE_VALUES>(url, &flow, max_input_length);
                }

                if url.is_special() {
                    // If url is special, then set state to path state.
                    state = State::Path;

                    // A URL that ends at its path start (as "https://host") skips the path
                    // state. ada: update_base_pathname("/"); the path start is the end of the
                    // buffer, so the '/' is appended (step S4).
                    if c.is_none() {
                        debug_assert!(flow.too_long || url.is_at_path());
                        url.buffer.push(b'/');
                        if let Some(hash) = fragment {
                            url.update_unencoded_base_hash(hash, &mut flow);
                        }
                        return finish::<STORE_VALUES>(url, &flow, max_input_length);
                    }
                    // If c is neither U+002F (/) nor U+005C (\), then decrease pointer by 1.
                    if c != Some(b'/') && c != Some(b'\\') {
                        continue;
                    }
                } else if c == Some(b'?') {
                    // Otherwise, if state override is not given and c is U+003F (?), set url's
                    // query to the empty string and state to query state.
                    state = State::Query;
                } else if c.is_some() {
                    // Otherwise, if c is not the EOF code point: set state to path state.
                    state = State::Path;

                    // If c is not U+002F (/), then decrease pointer by 1.
                    if c != Some(b'/') {
                        continue;
                    }
                }

                input_position += 1;
            }
            State::Path => {
                // Path, query, and fragment are always valid: the parser would only
                // percent-encode them. So the validation-only form returns here.
                if !STORE_VALUES {
                    return finish::<STORE_VALUES>(url, &flow, max_input_length);
                }
                let mut view = helpers::substring_from(url_data, input_position);

                // Most of the time no percent-encoding is needed, and the '?' is found at
                // once.
                match helpers::find_byte(view, b'?') {
                    Some(location) => {
                        state = State::Query;
                        view = view.get(..location).unwrap_or(view);
                        input_position += location + 1;
                    }
                    None => input_position = input_size + 1,
                }
                url.consume_prepared_path(view, &mut flow);
                debug_assert!(flow.too_long || url.validate(), "{}", url.to_diagram());
            }
            State::FileSlash => {
                if c == Some(b'/') || c == Some(b'\\') {
                    // If c is U+002F (/) or U+005C (\), then set state to file host state.
                    state = State::FileHost;
                    input_position += 1;
                } else {
                    // If base is non-null and base's scheme is "file", then:
                    if let Some(base) = base_url.filter(|base| base.scheme_type == SchemeType::File)
                    {
                        // Set url's host to base's host (ada passes get_host(), the host with
                        // its port; a file URL has no port).
                        url.update_host_to_base_host(base.get_host(), &mut flow);
                        // If the code point substring from pointer to the end of input does
                        // not start with a Windows drive letter and base's path[0] is a
                        // normalized Windows drive letter, then append base's path[0] to url's
                        // path.
                        let base_pathname = base.get_pathname();
                        if !base_pathname.is_empty()
                            && !checkers::is_windows_drive_letter(helpers::substring_from(
                                url_data,
                                input_position,
                            ))
                        {
                            let mut first_base_url_path = helpers::substring_from(base_pathname, 1);
                            if let Some(loc) = helpers::find_byte(first_base_url_path, b'/') {
                                helpers::resize(&mut first_base_url_path, loc);
                            }
                            if checkers::is_normalized_windows_drive_letter(first_base_url_path) {
                                url.append_base_pathname(
                                    &[b"/", first_base_url_path].concat(),
                                    &mut flow,
                                );
                            }
                        }
                    }

                    // Set state to path state, and decrease pointer by 1.
                    state = State::Path;
                }
            }
            State::FileHost => {
                let view = helpers::substring_from(url_data, input_position);

                let location = view.iter().position(|&b| matches!(b, b'/' | b'\\' | b'?'));
                let file_host_buffer = view.get(..location.unwrap_or(view.len())).unwrap_or(view);

                if checkers::is_windows_drive_letter(file_host_buffer) {
                    state = State::Path;
                } else if file_host_buffer.is_empty() {
                    // Set url's host to the empty string.
                    url.update_base_hostname(b"", &mut flow);
                    // Set state to path start state.
                    state = State::PathStart;
                } else {
                    input_position += file_host_buffer.len();
                    // Let host be the result of host parsing buffer with url is not special.
                    url.parse_host(file_host_buffer, &mut flow)?; // ada :2748-2750

                    // If host is "localhost", then set host to the empty string.
                    if url.get_hostname() == b"localhost" {
                        url.update_base_hostname(b"", &mut flow);
                    }

                    // Set buffer to the empty string and state to path start state.
                    state = State::PathStart;
                }
            }
            State::File => {
                let file_view = helpers::substring_from(url_data, input_position);

                url.set_protocol_as_file(&mut flow);
                // Set url's host to the empty string.
                url.update_base_hostname(b"", &mut flow);
                if c == Some(b'/') || c == Some(b'\\') {
                    // If c is U+002F (/) or U+005C (\), then set state to file slash state.
                    state = State::FileSlash;
                } else if let Some(base) =
                    base_url.filter(|base| base.scheme_type == SchemeType::File)
                {
                    // Otherwise, if base is non-null and base's scheme is "file": set url's
                    // host to base's host, url's path to a clone of base's path, and url's
                    // query to base's query. A file URL always has its "//".
                    url.copy_base_prefix(base, copied_of_base(base, c), &mut flow);
                    url.has_opaque_path = base.has_opaque_path;

                    if c == Some(b'?') {
                        // If c is U+003F (?), then set url's query to the empty string and
                        // state to query state.
                        state = State::Query;
                    } else if c.is_some() {
                        // Otherwise, if c is not the EOF code point: set url's query to null.
                        url.clear_search_in(&mut flow);
                        if !checkers::is_windows_drive_letter(file_view) {
                            // If the code point substring from pointer to the end of input
                            // does not start with a Windows drive letter, then shorten url's
                            // path.
                            shorten_pathname(url, &mut flow);
                        } else {
                            // Otherwise: set url's path to an empty list.
                            url.clear_pathname(&mut flow);
                        }

                        // Set state to path state and decrease pointer by 1.
                        state = State::Path;
                        continue;
                    }
                } else {
                    // Otherwise, set state to path state, and decrease pointer by 1.
                    state = State::Path;
                    continue;
                }

                input_position += 1;
            }
            State::Fragment => {
                // ada's `default: unreachable()`: no state goes to the fragment state (the
                // fragment is cut off before the loop and appended after it).
                return Err(ParseError::Invalid);
            }
        }
    }
    if STORE_VALUES && let Some(hash) = fragment {
        url.update_unencoded_base_hash(hash, &mut flow);
    }
    finish::<STORE_VALUES>(url, &flow, max_input_length)
}

/// Whether `url_data` holds `//` at `input_position`: ada's `url_data.substr(input_position,
/// 2) == "//"` (`parser.cpp:2276, 2436`).
fn starts_with_two_slashes(url_data: &[u8], input_position: usize) -> bool {
    url_data
        .get(input_position..)
        .is_some_and(|rest| rest.starts_with(b"//"))
}

/// How much of `base` (a URL with an authority) a path-relative input copies
/// ([`Url::copy_base_prefix`]): up to its fragment, with the query, for an empty input (`c`, its
/// first byte, is `None`); else up to its query, which the caller would cut again.
fn copied_of_base(base: &Url, c: Option<u8>) -> usize {
    let b = &base.components;
    if c.is_some() && b.search_start != OMITTED {
        ix(b.search_start)
    } else if b.hash_start != OMITTED {
        ix(b.hash_start)
    } else {
        base.buffer.len()
    }
}

/// Copies the query of `base` (the `?` too, for an empty query): 2 of the 3 copies of
/// `parser.cpp:2116-2122, 2349-2355, 2800-2806` (the 3rd: [`Url::copy_base_prefix`]).
/// `get_search()` gives "" for an empty query (a URL that ends with `?`), and
/// `update_base_search("")` would clear the query, so `?` is passed to keep it.
fn copy_base_search(url: &mut Url, base: &Url, flow: &mut Flow) {
    if base.has_search() {
        let s = base.get_search();
        url.update_base_search(if s.is_empty() { b"?" } else { s }, flow);
    }
}

/// Sets the credentials, the host and the port of `url` to those of `base`: the 3 calls of
/// `parser.cpp:2342-2345` and `2417-2420` (`update_base_authority`, `update_host_to_base_host`
/// with the hostname, `update_base_port`).
fn copy_base_authority(url: &mut Url, base: &Url, flow: &mut Flow) {
    url.update_base_authority(base.get_href(), &base.components, flow);
    url.update_host_to_base_host(base.get_hostname(), flow);
    url.update_base_port(base.retrieve_base_port(), flow);
}

/// Shortens the path of `url` (the URL Standard "shorten a URL's path"): ada's view of
/// `get_pathname()`, `helpers::shorten_path` on it, and `update_base_pathname` with a copy when
/// a segment went (`parser.cpp:2374-2377, 2825-2828`). The shorter path is a prefix of the
/// pathname, so `truncate_pathname` cuts it with no copy.
fn shorten_pathname(url: &mut Url, flow: &mut Flow) {
    let t = url.scheme_type;
    let mut path: &[u8] = url.get_pathname();
    if helpers::shorten_path_view(&mut path, t) {
        let keep = path.len();
        url.truncate_pathname(keep, flow);
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::url::HostType;

    /// A full parse with no limit.
    fn parse(input: &str, base: Option<&Url>) -> Result<Url, ParseError> {
        parse_url_impl::<true>(input.as_bytes(), base, u32::MAX)
    }

    /// The validation-only parse with no limit.
    fn check(input: &str, base: Option<&Url>) -> bool {
        parse_url_impl::<false>(input.as_bytes(), base, u32::MAX).is_ok()
    }

    /// The 9 getters and the href, in the order of the WPT data.
    fn parts(u: &Url) -> [&str; 10] {
        [
            u.href(),
            u.protocol(),
            u.username(),
            u.password(),
            u.host(),
            u.hostname(),
            u.port(),
            u.pathname(),
            u.search(),
            u.hash(),
        ]
    }

    #[test]
    fn reserve_capacity_is_ada_formula() {
        // (0xFFFFFFFF >> clz(1 | size)) + 1: the power of two above the highest bit.
        for (size, want) in [
            (0usize, 2u32),
            (1, 2),
            (2, 4),
            (3, 4),
            (5, 8),
            (7, 8),
            (8, 16),
            (100, 128),
            (1 << 20, 1 << 21),
            ((1 << 31) - 1, 1 << 31),
        ] {
            assert_eq!(reserve_capacity(size), want, "{size}");
        }
        // ada wraps to 0 at 2 GiB and above; the port takes the input length.
        assert_eq!(reserve_capacity(1 << 31), 1 << 31);
        assert_eq!(reserve_capacity(u32::MAX as usize), u32::MAX);
    }

    #[test]
    fn reserve_relative_counts_the_part_copied() {
        // protocol_end 5, pathname_start 27, search_start 33, hash_start 37, href 42.
        let base = parse("http://u:x@example.org:8080/a/b/c?q=1#frag", None).unwrap();
        let c = base.components;
        assert_eq!(
            (c.protocol_end, c.pathname_start, c.hash_start),
            (5, 27, 37)
        );
        assert_eq!(base.get_href_size(), 42);
        for (rest, input_len, want) in [
            // 2 slashes: the scheme.
            (&b"//h/x"[..], 5, 5 + 5),
            (b"\\\\h", 3, 5 + 3),
            (b"/\\h", 3, 5 + 3),
            // 1 slash: the scheme and the authority.
            (b"/x", 2, 27 + 2),
            (b"\\x", 2, 27 + 2),
            // Else, and empty: the href before the hash.
            (b"x", 1, 37 + 1),
            (b"?z", 2, 37 + 2),
            (b"#f", 2, 37 + 2),
            (b"", 0, 37),
            // ada's formula when it is larger (input 40: 64 > 5 + 40).
            (b"//", 40, 64),
            // A sum past u32::MAX gives u32::MAX (a hint only).
            (b"x", usize::MAX, u32::MAX),
        ] {
            assert_eq!(
                reserve_relative(input_len, &base, rest),
                want,
                "{:?}",
                String::from_utf8_lossy(rest)
            );
        }
        // A base with no hash: the whole href.
        let base = parse("http://example.org/a", None).unwrap();
        assert_eq!(reserve_relative(1, &base, b"x"), 20 + 1);
        // A base that is not special: `\` is not a slash. pathname_start 7, href 11.
        let base = parse("foo://h/a/b", None).unwrap();
        assert_eq!(reserve_relative(2, &base, b"\\x"), 11 + 2);
        assert_eq!(reserve_relative(2, &base, b"/x"), 7 + 2);
        assert_eq!(reserve_relative(3, &base, b"//x"), 4 + 3);
        assert_eq!(reserve_relative(3, &base, b"/\\x"), 7 + 3);
        // A file base (special; the file states): protocol_end 5, pathname_start 7, href 14.
        let base = parse("file:///C:/a/b", None).unwrap();
        assert_eq!(reserve_relative(5, &base, b"\\\\h/x"), 5 + 5);
        assert_eq!(reserve_relative(2, &base, b"\\x"), 7 + 2);
        assert_eq!(reserve_relative(1, &base, b"x"), 14 + 1);
    }

    /// The scheme decision of `reserve_with_base`: no scheme, or the scheme of a special base
    /// (any case) with no `//` after it, reserves `reserve_relative` (of the bytes after the
    /// `:`); another scheme, `//` after the scheme, or the scheme of a base that is not special
    /// (no relative form), ada's size.
    #[test]
    fn reserve_with_base_picks_by_the_scheme() {
        // pathname_start 18, hash_start 26.
        let base = parse("http://example.org/foo/bar", None).unwrap();
        for (input, want) in [
            // No scheme: the test of the scheme state fails.
            (&b"x"[..], 26 + 1),
            (b"1a:b", 26 + 4),
            (b"a#b:c", 26 + 5),
            (b"/x:y", 18 + 4),
            (b"a b:", 26 + 4),
            // The base's scheme with no `//`: as relative, from the bytes after the `:`.
            (b"http:x", 26 + 6),
            (b"HTTP:/x", 18 + 7),
            (b"http:\\\\h/xyz", 5 + 12),
            (b"http:", 26 + 5),
            // Another scheme, or `//` after the scheme: ada's size.
            (b"https:x", 8),
            (b"ws:x", 8),
            (b"a+b-c.d:x", 16),
            (b"http://h/x", 16),
        ] {
            assert_eq!(
                reserve_with_base(input.len(), &base, input),
                want,
                "{:?}",
                String::from_utf8_lossy(input)
            );
        }
        let base = parse("file:///tmp/mock/path", None).unwrap();
        assert_eq!(reserve_with_base(9, &base, b"file:test"), 21 + 9);
        let base = parse("foo://h/a/b", None).unwrap();
        assert_eq!(reserve_with_base(5, &base, b"foo:x"), 8);
        assert_eq!(reserve_with_base(1, &base, b"x"), 11 + 1);
    }

    /// The reserve of a parse with a base follows what the result takes from the base: an
    /// input with another scheme, `//host` and `/path` (also after the base's own scheme) keep
    /// a small buffer when the base is large (a 64 KiB path and a query). A relative path takes
    /// the base href before its hash: the relative state copies all of it before it cuts the
    /// query and the last segment, so the buffer reaches that size anyway; it is reserved once
    /// (a buffer that grows from ada's size would pass it). The general parser alone (the fast
    /// entry sizes its own buffer).
    #[test]
    fn reserve_with_a_large_base_follows_the_input() {
        let long = "a".repeat(64 * 1024);
        let base_text = format!("https://e.com/{long}?q#h");
        let base = parse(&base_text, None).unwrap();
        let before_hash = base_text.len() - 2;
        let general = |input: &str| {
            parse_url_body::<true, false>(input.as_bytes(), Some(&base), u32::MAX, Flow::new())
                .unwrap()
        };
        for (input, href) in [
            ("https://A.example/x", "https://a.example/x"),
            ("https://a.example/x\t", "https://a.example/x"),
            ("foo://h/x", "foo://h/x"),
            ("http:/x", "http://x/"),
            ("//h.example/x", "https://h.example/x"),
            ("/x", "https://e.com/x"),
            ("HTTPS://h.example/x", "https://h.example/x"),
            ("https:\\\\h.example/x", "https://h.example/x"),
            ("https:/x", "https://e.com/x"),
        ] {
            let url = general(input);
            assert_eq!(url.href(), href, "{input}");
            assert!(
                url.buffer.capacity() < 1024,
                "{input}: capacity {} for an href of {}",
                url.buffer.capacity(),
                url.buffer.len()
            );
        }
        for input in ["x", "?z", "#f", "", "https:x", "Https:?z", "https:"] {
            let url = general(input);
            assert!(
                url.buffer.capacity() >= url.buffer.len()
                    && url.buffer.capacity() <= before_hash + input.len(),
                "{input}: capacity {} for an href of {}",
                url.buffer.capacity(),
                url.buffer.len()
            );
        }
    }

    /// Hand-derived results of the state machine, one row or more per state and branch (from
    /// the code of parser.cpp and the URL Standard): input, base, the 10 parts (or None for a
    /// failure).
    #[test]
    fn every_state_and_branch() {
        type Row = (
            &'static str,
            Option<&'static str>,
            Option<[&'static str; 10]>,
        );
        let rows: &[Row] = &[
            // SCHEME_START -> NO_SCHEME with no base: failure.
            ("1http://x", None, None),
            ("", None, None),
            // SCHEME: upper case, then a special scheme with a matching base ->
            // SPECIAL_RELATIVE_OR_AUTHORITY -> RELATIVE_SCHEME (no "//").
            (
                "HTTP:x",
                Some("http://h/a/b"),
                Some([
                    "http://h/a/x",
                    "http:",
                    "",
                    "",
                    "h",
                    "h",
                    "",
                    "/a/x",
                    "",
                    "",
                ]),
            ),
            // SPECIAL_RELATIVE_OR_AUTHORITY with "//" -> IGNORE_SLASHES -> AUTHORITY.
            (
                "http://Y",
                Some("http://h/a"),
                Some(["http://y/", "http:", "", "", "y", "y", "", "/", "", ""]),
            ),
            // SCHEME with no ':' -> NO_SCHEME, starting over from position 0.
            (
                "ab/c",
                Some("http://h/a/b"),
                Some([
                    "http://h/a/ab/c",
                    "http:",
                    "",
                    "",
                    "h",
                    "h",
                    "",
                    "/a/ab/c",
                    "",
                    "",
                ]),
            ),
            // SPECIAL_AUTHORITY_SLASHES without "//", and the extra slashes skipped.
            (
                "ws:\\\\//h:1/p",
                None,
                Some(["ws://h:1/p", "ws:", "", "", "h:1", "h", "1", "/p", "", ""]),
            ),
            // PATH_OR_AUTHORITY -> AUTHORITY with credentials: a second '@' gives "%40", the
            // ':' splits once.
            (
                "foo://a:b@c@d/p",
                None,
                Some([
                    "foo://a:b%40c@d/p",
                    "foo:",
                    "a",
                    "b%40c",
                    "d",
                    "d",
                    "",
                    "/p",
                    "",
                    "",
                ]),
            ),
            (
                "http://a@b@c:d@e",
                None,
                Some([
                    "http://a%40b%40c:d@e/",
                    "http:",
                    "a%40b%40c",
                    "d",
                    "e",
                    "e",
                    "",
                    "/",
                    "",
                    "",
                ]),
            ),
            // AUTHORITY: '@' and then an empty host -> failure (atSignSeen, empty view).
            ("http://a@/x", None, None),
            ("foo://a@", None, None),
            // AUTHORITY: the userinfo is percent-encoded.
            (
                "foo://a b:c\"d@h",
                None,
                Some([
                    "foo://a%20b:c%22d@h",
                    "foo:",
                    "a%20b",
                    "c%22d",
                    "h",
                    "h",
                    "",
                    "",
                    "",
                    "",
                ]),
            ),
            // PATH_OR_AUTHORITY -> PATH ("foo:/x").
            (
                "foo:/x/../y",
                None,
                Some(["foo:/y", "foo:", "", "", "", "", "", "/y", "", ""]),
            ),
            // OPAQUE_PATH: a query, a final space before the query, a fragment.
            (
                "mailto:a b ?q r#f g",
                None,
                Some([
                    "mailto:a b%20?q%20r#f%20g",
                    "mailto:",
                    "",
                    "",
                    "",
                    "",
                    "",
                    "a b%20",
                    "?q%20r",
                    "#f%20g",
                ]),
            ),
            (
                "mailto:\u{7f}x",
                None,
                Some(["mailto:%7Fx", "mailto:", "", "", "", "", "", "%7Fx", "", ""]),
            ),
            // NO_SCHEME with an opaque base: only "#..." parses.
            (
                "#f",
                Some("mailto:a?q"),
                Some([
                    "mailto:a?q#f",
                    "mailto:",
                    "",
                    "",
                    "",
                    "",
                    "",
                    "a",
                    "?q",
                    "#f",
                ]),
            ),
            (
                "#f",
                Some("mailto:a?"),
                Some(["mailto:a?#f", "mailto:", "", "", "", "", "", "a", "", "#f"]),
            ),
            ("x", Some("mailto:a"), None),
            ("", Some("mailto:a"), None),
            // RELATIVE_SCHEME: EOF (a copy of the base, its query kept, no fragment), '?',
            // and a path (the query cleared, the path shortened).
            (
                "",
                Some("http://u:p@h:8/a/b?q#f"),
                Some([
                    "http://u:p@h:8/a/b?q",
                    "http:",
                    "u",
                    "p",
                    "h:8",
                    "h",
                    "8",
                    "/a/b",
                    "?q",
                    "",
                ]),
            ),
            (
                "?z",
                Some("http://h/a/b?q"),
                Some([
                    "http://h/a/b?z",
                    "http:",
                    "",
                    "",
                    "h",
                    "h",
                    "",
                    "/a/b",
                    "?z",
                    "",
                ]),
            ),
            (
                "",
                Some("http://h/a?"),
                Some(["http://h/a?", "http:", "", "", "h", "h", "", "/a", "", ""]),
            ),
            // RELATIVE_SCHEME -> RELATIVE_SLASH: '/' then a path (the authority copied), and
            // "\" in a special URL.
            (
                "/x",
                Some("http://u@h:9/a/b"),
                Some([
                    "http://u@h:9/x",
                    "http:",
                    "u",
                    "",
                    "h:9",
                    "h",
                    "9",
                    "/x",
                    "",
                    "",
                ]),
            ),
            (
                "\\x",
                Some("http://h/a/b"),
                Some(["http://h/x", "http:", "", "", "h", "h", "", "/x", "", ""]),
            ),
            // RELATIVE_SLASH: "//" in a special URL -> IGNORE_SLASHES; in a non-special URL
            // -> AUTHORITY; "\" is a path byte there.
            (
                "\\/y/z",
                Some("http://h/a"),
                Some(["http://y/z", "http:", "", "", "y", "y", "", "/z", "", ""]),
            ),
            (
                "//y/z",
                Some("foo://h/a"),
                Some(["foo://y/z", "foo:", "", "", "y", "y", "", "/z", "", ""]),
            ),
            (
                "/\\y",
                Some("foo://h/a"),
                Some(["foo://h/\\y", "foo:", "", "", "h", "h", "", "/\\y", "", ""]),
            ),
            // A relative URL against a non-special base with no host.
            (
                "x",
                Some("foo:/a/b"),
                Some(["foo:/a/x", "foo:", "", "", "", "", "", "/a/x", "", ""]),
            ),
            // HOST: a port, an empty port, a port equal to the default, an empty host.
            (
                "http://h:/p",
                None,
                Some(["http://h/p", "http:", "", "", "h", "h", "", "/p", "", ""]),
            ),
            (
                "https://h:443?q",
                None,
                Some([
                    "https://h/?q",
                    "https:",
                    "",
                    "",
                    "h",
                    "h",
                    "",
                    "/",
                    "?q",
                    "",
                ]),
            ),
            ("http://:80/", None, None),
            ("http:///", None, None),
            (
                "foo://?q#f",
                None,
                Some(["foo://?q#f", "foo:", "", "", "", "", "", "", "?q", "#f"]),
            ),
            (
                "foo://",
                None,
                Some(["foo://", "foo:", "", "", "", "", "", "", "", ""]),
            ),
            // HOST: brackets hide the ':' of an IPv6 address.
            (
                "http://[::1]:81/",
                None,
                Some([
                    "http://[::1]:81/",
                    "http:",
                    "",
                    "",
                    "[::1]:81",
                    "[::1]",
                    "81",
                    "/",
                    "",
                    "",
                ]),
            ),
            // PORT: trailing bytes are a failure; too large a port too.
            ("http://h:8x/", None, None),
            ("http://h:65536/", None, None),
            // PATH_START: a special URL at EOF, with "\" and with a byte that is not a slash;
            // a non-special URL with '?' and with a path byte.
            (
                "http://h#f",
                None,
                Some(["http://h/#f", "http:", "", "", "h", "h", "", "/", "", "#f"]),
            ),
            (
                "http://h\\a\\b",
                None,
                Some([
                    "http://h/a/b",
                    "http:",
                    "",
                    "",
                    "h",
                    "h",
                    "",
                    "/a/b",
                    "",
                    "",
                ]),
            ),
            (
                "foo://h?q",
                None,
                Some(["foo://h?q", "foo:", "", "", "h", "h", "", "", "?q", ""]),
            ),
            (
                "foo:///a b",
                None,
                Some(["foo:///a%20b", "foo:", "", "", "", "", "", "/a%20b", "", ""]),
            ),
            // PATH: a query in the special query set ("'" is encoded), in the plain one (not).
            (
                "http://h/p?a'b",
                None,
                Some([
                    "http://h/p?a%27b",
                    "http:",
                    "",
                    "",
                    "h",
                    "h",
                    "",
                    "/p",
                    "?a%27b",
                    "",
                ]),
            ),
            (
                "foo://h/p?a'b",
                None,
                Some([
                    "foo://h/p?a'b",
                    "foo:",
                    "",
                    "",
                    "h",
                    "h",
                    "",
                    "/p",
                    "?a'b",
                    "",
                ]),
            ),
            // FILE: no base; "\"; a base with a drive letter; "localhost".
            (
                "file:x",
                None,
                Some(["file:///x", "file:", "", "", "", "", "", "/x", "", ""]),
            ),
            (
                "file:\\\\h\\p",
                None,
                Some(["file://h/p", "file:", "", "", "h", "h", "", "/p", "", ""]),
            ),
            (
                "file://localhost/p",
                None,
                Some(["file:///p", "file:", "", "", "", "", "", "/p", "", ""]),
            ),
            (
                "file://LocalHost/p",
                None,
                Some(["file:///p", "file:", "", "", "", "", "", "/p", "", ""]),
            ),
            // FILE_HOST: a drive letter is a path, not a host.
            (
                "file://c:/x",
                None,
                Some(["file:///c:/x", "file:", "", "", "", "", "", "/c:/x", "", ""]),
            ),
            // FILE with a file base: EOF, '?', a path (shortened), a drive letter (path
            // cleared).
            (
                "",
                Some("file://h/a/b?q#f"),
                Some([
                    "file://h/a/b?q",
                    "file:",
                    "",
                    "",
                    "h",
                    "h",
                    "",
                    "/a/b",
                    "?q",
                    "",
                ]),
            ),
            (
                "?z",
                Some("file://h/a/b?q"),
                Some([
                    "file://h/a/b?z",
                    "file:",
                    "",
                    "",
                    "h",
                    "h",
                    "",
                    "/a/b",
                    "?z",
                    "",
                ]),
            ),
            (
                "x",
                Some("file://h/a/b?q"),
                Some([
                    "file://h/a/x",
                    "file:",
                    "",
                    "",
                    "h",
                    "h",
                    "",
                    "/a/x",
                    "",
                    "",
                ]),
            ),
            (
                "C|/x",
                Some("file://h/a/b"),
                Some([
                    "file://h/C:/x",
                    "file:",
                    "",
                    "",
                    "h",
                    "h",
                    "",
                    "/C:/x",
                    "",
                    "",
                ]),
            ),
            // FILE_SLASH with a file base whose path starts with a drive letter.
            (
                "/x",
                Some("file:///C:/a/b"),
                Some(["file:///C:/x", "file:", "", "", "", "", "", "/C:/x", "", ""]),
            ),
            (
                "/d:/x",
                Some("file:///C:/a/b"),
                Some(["file:///d:/x", "file:", "", "", "", "", "", "/d:/x", "", ""]),
            ),
            (
                "/x",
                Some("file://h/a/b"),
                Some(["file://h/x", "file:", "", "", "h", "h", "", "/x", "", ""]),
            ),
            // A file URL against a base that is not file: no base path.
            (
                "file:x",
                Some("http://h/a"),
                Some(["file:///x", "file:", "", "", "", "", "", "/x", "", ""]),
            ),
            // Tabs, newlines and C0 controls.
            (
                "\u{1} h\tt\ntp://h/\r#x \u{1f}",
                None,
                Some(["http://h/#x", "http:", "", "", "h", "h", "", "/", "", "#x"]),
            ),
            // Only a fragment against a hierarchical base.
            (
                "#x",
                Some("http://h/a?q#f"),
                Some([
                    "http://h/a?q#x",
                    "http:",
                    "",
                    "",
                    "h",
                    "h",
                    "",
                    "/a",
                    "?q",
                    "#x",
                ]),
            ),
            // An empty fragment is kept as "#".
            (
                "http://h/#",
                None,
                Some(["http://h/#", "http:", "", "", "h", "h", "", "/", "", ""]),
            ),
        ];
        for (input, base, want) in rows {
            let base_url = base.map(|b| parse(b, None).unwrap());
            let got = parse(input, base_url.as_ref());
            match (want, &got) {
                (Some(want), Ok(u)) => {
                    assert_eq!(&parts(u), want, "{input:?} against {base:?}");
                    assert!(u.validate(), "{input:?}: {}", u.to_diagram());
                }
                (None, Err(_)) => {}
                _ => panic!("{input:?} against {base:?}: {got:?}"),
            }
            // The validation-only form agrees.
            assert_eq!(
                check(input, base_url.as_ref()),
                got.is_ok(),
                "{input:?} against {base:?}"
            );
        }
    }

    #[test]
    fn has_opaque_path_and_host_type() {
        // ada basic_tests url_host_type and last_label_may_be_a_number_gate (the host_type
        // asserts), node_issue_47889 and empty_host_dash_dash_path (has_opaque_path).
        for (input, want) in [
            ("http://localhost:3000", HostType::Default),
            ("http://0.0.0.0", HostType::Ipv4),
            (
                "http://[2001:db8:3333:4444:5555:6666:7777:8888]",
                HostType::Ipv6,
            ),
            ("http://192.168.1.1/", HostType::Ipv4),
            ("http://127.0.0.1:8080/", HostType::Ipv4),
            ("http://0x7f.0.0.1/", HostType::Ipv4),
            ("foo://h/", HostType::Default),
        ] {
            assert_eq!(parse(input, None).unwrap().host_type, want, "{input}");
        }
        assert!(parse("a:b", None).unwrap().has_opaque_path);
        assert!(parse("a:b#", None).unwrap().has_opaque_path);
        assert!(!parse("something:/.//", None).unwrap().has_opaque_path);
        let base = parse("a:b", None).unwrap();
        let u = parse("#f", Some(&base)).unwrap();
        assert!(u.has_opaque_path);
        assert_eq!(u.href(), "a:b#f");
        // A relative URL takes the flag of its base (a file base with a drive letter has
        // none: ada issue 1278, K4).
        let file = parse("file:", None).unwrap();
        let drive = parse("C|", Some(&file)).unwrap();
        assert_eq!(drive.href(), "file:///C:");
        assert!(!drive.has_opaque_path);
    }

    #[test]
    fn get_href_size() {
        // ada basic_tests get_href_size_matches_get_href and the parse-only get_href_size_*
        // tests (no_port, no_credentials, empty_components before its setters,
        // non_special_scheme, percent_encoded, opaque_path, password_no_password); the setter
        // ones are in setters.rs.
        for input in [
            "https://www.google.com/",
            "https://user:pass@example.com:8080/path?query=1#hash",
            "http://localhost/",
            "http://localhost:3000/",
            "ftp://ftp.example.com/pub/file.txt",
            "ws://echo.websocket.org/",
            "wss://secure.example.com:8443/chat",
            "file:///tmp/test.txt",
            "data:text/html,<h1>Hello</h1>",
            "mailto:user@example.com",
            "http://[::1]:8080/path",
            "http://example.com/?q=hello%20world#section",
            "https://example.com/path/to/resource",
            "https://example.com/",
            "https://example.com:443/path?q=1#h",
            "http://x",
            "foo://bar/baz?q#f",
            "http://example.com/hello%20world?q=%23#f",
            "data:text/html,content",
            "http://user@example.com/",
            "http://user:pass@example.com/",
        ] {
            let url = parse(input, None).unwrap();
            assert_eq!(url.get_href_size(), url.href().len(), "{input}");
        }
    }

    #[test]
    fn max_input_length_at_each_exit() {
        // The limit is checked on the input and at every exit of a URL that parsed: the end,
        // the query state, the authority state (unreachable), the path start state and the
        // no scheme state with an opaque base (ada :1870-1884).
        let cases: &[(&str, Option<&str>)] = &[
            ("http://h/p q", None),      // the end
            ("file://h/?q r", None),     // the query state
            ("http://u@h#f g", None),    // the path start state at EOF (with a fragment)
            ("#f g", Some("mailto:a")),  // the no scheme state, opaque base
            ("foo://h/p?q r#s t", None), // the query state, then the fragment
            ("mailto:a b c", None),      // the opaque path, at the end
        ];
        for (input, base) in cases {
            let base_url = base.map(|b| parse(b, None).unwrap());
            let full = parse(input, base_url.as_ref()).unwrap();
            let len = u32::try_from(full.href().len()).unwrap();
            // At the href length it parses; one below it fails.
            let at = parse_url_impl::<true>(input.as_bytes(), base_url.as_ref(), len).unwrap();
            assert_eq!(at.href(), full.href());
            assert_eq!(at.max_len, len);
            assert!(
                parse_url_impl::<true>(input.as_bytes(), base_url.as_ref(), len - 1).is_err(),
                "{input}"
            );
            // The validation-only form does not check the href length (ada's lambda is
            // `if constexpr (store_values)`), only the input length.
            assert!(
                parse_url_impl::<false>(input.as_bytes(), base_url.as_ref(), len - 1).is_ok()
                    || input.len() > (len - 1) as usize
            );
        }
        // The input check comes first: one byte over fails, before any state.
        let input = b"http://h/";
        assert!(parse_url_impl::<true>(input, None, 9).is_ok());
        assert!(parse_url_impl::<true>(input, None, 8).is_err());
        assert!(parse_url_impl::<false>(input, None, 8).is_err());
        // An input with spaces that trim off still counts them.
        assert!(parse_url_impl::<true>(b" http://h/ ", None, 10).is_err());
    }

    #[test]
    fn fast_entries_are_wired() {
        // The parse that stores values runs the fast entries (ada :1902-1946); the 2 results
        // that show it. A relative hit holds the part of the base it keeps and the input, in
        // a buffer with room for the result and no more (fast.rs RelativeKeep; an upper
        // bound, as the reserve gives at least what it asks); the general parser reserves
        // more first. The 2 are equal as URLs: the host type of a hit is the default, as the
        // general parser leaves it (ada's fast path keeps the base's).
        let base = parse("http://1.2.3.4/a/b", None).unwrap();
        let hit = parse("c", Some(&base)).unwrap();
        assert_eq!(hit.href(), "http://1.2.3.4/a/c");
        // Lever UP-29 (by design): up to 126 bytes the href is inline (capacity 126).
        assert!(hit.buffer.capacity() <= hit.href().len().max(crate::href::INLINE));
        let general = parse_url_body::<true, false>(b"c", Some(&base), u32::MAX, Flow::new());
        let general = general.unwrap();
        assert!(general.buffer.capacity() > hit.href().len());
        assert_eq!(hit.host_type, HostType::Default);
        assert_eq!(hit, general);
        // So 2 spellings of one URL, one on a fast path and one not, are equal URLs.
        for base_text in ["http://1.2.3.4/a/b?q#h", "http://[::1]/a/b?q#h"] {
            let base = parse(base_text, None).unwrap();
            for (fast, slow) in [("c", "./c"), ("/c", "/./c"), ("?c", "?c\t"), ("#c", "#c\t")] {
                let fast = parse(fast, Some(&base)).unwrap();
                let slow = parse(slow, Some(&base)).unwrap();
                assert_eq!(fast.href(), slow.href(), "{base_text}");
                assert_eq!(fast, slow, "{base_text}");
            }
        }
        // An absolute hit holds a copy of the input; the general parser reserves the next
        // power of two of the input length first (ada :1966-1983). Lever UP-29 (by design):
        // up to 126 bytes both hrefs are inline (no heap block); past 252 the copy is exact
        // and the reserve of the general parser is its power of two.
        let input = b"https://example.com/a";
        let hit = parse_url_impl::<true>(input, None, u32::MAX).unwrap();
        assert!(!hit.buffer.is_heap());
        let general = parse_url_body::<true, false>(input, None, u32::MAX, Flow::new()).unwrap();
        assert!(!general.buffer.is_heap());
        assert_eq!(hit, general);
        let long = format!("https://example.com/{}", "a".repeat(300));
        let input = long.as_bytes();
        let hit = parse_url_impl::<true>(input, None, u32::MAX).unwrap();
        assert_eq!(hit.buffer.capacity(), input.len());
        let general = parse_url_body::<true, false>(input, None, u32::MAX, Flow::new()).unwrap();
        assert_eq!(general.buffer.capacity(), 512);
        assert_eq!(hit, general);
        // The validation-only form has no fast entry (ada: `if constexpr (store_values)`).
        let checked = parse_url_impl::<false>(input, None, u32::MAX).unwrap();
        assert_eq!(checked.href(), "https://example.com");
        // The entry takes a plain host, a dotted IPv4 host in its own form and an IPv6 host;
        // another number form and an '@' before the first / ? # go to the general parser.
        let gate = |s: &str| {
            let scan = simd::pick(Table::Scan);
            fast_entry(scan, s.as_bytes(), None, u32::MAX, &Flow::new()).is_some()
        };
        assert!(gate("wss://h/") && gate("http://h/") && gate("https://h/u@x"));
        assert!(gate("http://1.2.3.4/") && gate("http://[::1]/") && gate("http://[::01]/"));
        assert!(!gate("http://1.2.3/") && !gate("http://[::1") && !gate("http://u@h/"));
        // A hit over the limit fails at :1931, with no general parse after it.
        assert!(parse_url_impl::<true>(b"http://h", None, 8).is_err());
        assert!(parse_url_impl::<true>(b"http://h", None, 9).is_ok());
    }

    /// Step C4: with a base, an input that starts with one of the 5 schemes and `//` takes the
    /// simple absolute path, whose result does not depend on the base; each way out of that path
    /// is a miss, and the parse is the general one. `parse_or_same` is the parse in each case:
    /// the 8 offsets, the scheme type, the URL, the failure, and the limit.
    #[test]
    fn an_absolute_input_with_a_base() {
        let bases = [
            "https://example.com/a/b/c?query#hash",
            "http://u:p@h.example:81/d/f?q",
            "http://[::1]/a",
            "file:///C:/d",
            "mailto:x",
        ]
        .map(|b| parse(b, None).unwrap());
        // The kind of the entry: an input hit, a built hit, a miss.
        let rows = [
            ("http://h.example/p?q#f", 'I'),
            ("https://h.example/", 'I'),
            ("ws://h.example/chat", 'I'),
            ("wss://h.example:81/chat", 'I'),
            ("ftp://h.example/a", 'I'),
            ("http://127.0.0.1:3000/x", 'I'),
            ("http://h.example", 'B'),
            ("http://H.example/p", 'B'),
            ("https://h.example/a b", 'B'),
            ("https://10.0.0.1", 'B'),
            // The ways out: a miss of the absolute path, then the general parser.
            ("hxyz://h.example/", '-'),
            ("wx://h.example/", '-'),
            ("fxx://h.example/", '-'),
            ("http://", '-'),
            ("http:///h.example/", '-'),
            ("http://u@h.example/", '-'),
            ("http://u:p@h.example/", '-'),
            ("http://[::1]:81/", 'I'),
            ("http://[::1]?q", 'B'),
            // An IPv6 host in another form, and its ways out.
            ("http://[::01]/", 'B'),
            ("http://[::01]:81/a?q#f", 'B'),
            ("http://[::1.2.3.4]/a b", 'B'),
            ("http://[1::3:4:5:6:7:8]", 'B'),
            ("http://[::01", '-'),
            ("http://[::g]/", '-'),
            ("http://[::01]x/", '-'),
            ("http://[::01]\\x", '-'),
            ("http://[::01]@h.example/", '-'),
            ("http://[::01]:x/", '-'),
            ("http://[::01]/a b ", '-'),
            ("http://127.1/", '-'),
            ("http://1.2.3.4./", '-'),
            ("http://1.2.3.256/", '-'),
            ("http://h.example:99999/", '-'),
            ("http://a%41.example/", '-'),
            ("http://h.example/a b ", '-'),
        ];
        for (input, want) in rows {
            let bytes = input.as_bytes();
            for base in bases.iter().map(Some).chain([None]) {
                let scan = simd::pick(Table::Scan);
                let kind = match fast_entry(scan, bytes, base, u32::MAX, &Flow::new()) {
                    Some(fast::Hit::Input(_)) => 'I',
                    Some(fast::Hit::Built(_)) => 'B',
                    None => '-',
                };
                assert_eq!(kind, want, "{input}");
                let general = parse_url_body::<true, false>(bytes, base, u32::MAX, Flow::new());
                assert_eq!(parse(input, base), general, "{input}");
                match (parse_or_same(bytes, base, u32::MAX), &general) {
                    (
                        Ok(Parsed::Same {
                            components,
                            scheme_type,
                        }),
                        Ok(url),
                    ) => {
                        assert_eq!(want, 'I', "{input}");
                        assert_eq!(url.href(), input);
                        assert_eq!(components, url.components, "{input}");
                        assert_eq!(scheme_type, url.scheme_type, "{input}");
                    }
                    (Ok(Parsed::Url(got)), Ok(url)) => {
                        assert_ne!(want, 'I', "{input}");
                        assert_eq!(got, *url, "{input}");
                    }
                    (got, general) => assert_eq!((got.is_err(), general.is_err()), (true, true)),
                }
            }
        }
        // An input with no "://" at its place takes the relative path, as before.
        for input in [
            "http",
            "h/a/://x",
            "h12/x",
            "ws",
            "w",
            "x",
            "/http://h.example/",
        ] {
            let got = parse(input, Some(&bases[0]));
            let scan = simd::pick(Table::Scan);
            let hit = fast_entry(
                scan,
                input.as_bytes(),
                Some(&bases[0]),
                u32::MAX,
                &Flow::new(),
            );
            assert!(matches!(hit, Some(fast::Hit::Built(_))), "{input}");
            assert_eq!(
                hit.unwrap().into_url(input.as_bytes(), u32::MAX),
                got.unwrap()
            );
        }
        // The limit holds for the input, and for a href that is longer.
        for (input, fits) in [("http://h.example/", 17), ("http://h.example", 17)] {
            assert!(parse_or_same(input.as_bytes(), None, fits).is_ok());
            assert!(parse_or_same(input.as_bytes(), None, fits - 1).is_err());
        }
    }

    #[test]
    fn p3_small_hard_bound() {
        // Rule P-3: an offset past the hard bound ends the parse as Err. A flow with a small
        // bound stands for the 4 GiB edge (no test input can reach it).
        let input = b"http://user:pass@host.invalid/path?query#frag";
        let ok = parse_url_with_flow::<true>(input, None, u32::MAX, Flow::new()).unwrap();
        // The largest offset of the result is the start of the hash (40); no offset holds the
        // href length.
        let top = ok.components.hash_start;
        assert_eq!(top, 40);
        for bound in [0, 5, 10, 20, top / 2, top - 1] {
            assert!(
                parse_url_with_flow::<true>(input, None, u32::MAX, Flow::with_max_offset(bound))
                    .is_err(),
                "bound {bound}"
            );
        }
        // At the largest offset every offset fits.
        let at = parse_url_with_flow::<true>(input, None, u32::MAX, Flow::with_max_offset(top));
        assert_eq!(at.unwrap().href(), ok.href());
        // The validation-only form stores no credentials and stops before the path: its
        // href is "http://host.invalid", its largest offset the path start (19).
        let fast = parse_url_with_flow::<false>(input, None, u32::MAX, Flow::new()).unwrap();
        assert_eq!(fast.href(), "http://host.invalid");
        let top = fast.components.pathname_start;
        assert_eq!(top, 19);
        assert!(
            parse_url_with_flow::<false>(input, None, u32::MAX, Flow::with_max_offset(top - 1))
                .is_err()
        );
        assert!(
            parse_url_with_flow::<false>(input, None, u32::MAX, Flow::with_max_offset(top)).is_ok()
        );
        // With a base: the copies of the base go through the flow too.
        let base = parse("http://u:p@h.invalid:81/a/b/c?q", None).unwrap();
        for input in [&b"d"[..], b"", b"?x", b"/x"] {
            assert!(
                parse_url_with_flow::<true>(input, Some(&base), u32::MAX, Flow::with_max_offset(8))
                    .is_err()
            );
        }
    }

    /// Step S8: the userinfo is cut at the last `@` of the authority and at its first `:`, and
    /// each part is encoded. Every authority over `@ : a % / \ space` of 0-5 bytes (19,608; 0-3
    /// under Miri), special and not, against that rule written out here.
    #[test]
    fn credentials_equal_the_split_rule() {
        const ALPHABET: &[u8; 7] = b"@:a%/\\ ";
        let encode = |part: &[u8]| {
            let mut out = String::new();
            for &c in part {
                match c {
                    b'a' | b'%' => out.push(char::from(c)),
                    _ => out.push_str(&format!("%{c:02X}")),
                }
            }
            out
        };
        let max = if cfg!(miri) { 3 } else { 5 };
        let (mut parsed, mut with_credentials) = (0, 0);
        let mut buf = Vec::new();
        for len in 0..=max {
            for mut n in 0..7usize.pow(len) {
                buf.clear();
                for _ in 0..len {
                    buf.push(ALPHABET[n % 7]);
                    n /= 7;
                }
                for special in [true, false] {
                    let scheme = if special { "http://" } else { "foo://" };
                    let input = [scheme.as_bytes(), &buf[..], b"h/p"].concat();
                    // The slashes after a special scheme are skipped.
                    let skipped = buf
                        .iter()
                        .take_while(|&&c| special && matches!(c, b'/' | b'\\'))
                        .count();
                    let view = &input[scheme.len() + skipped..];
                    let end = view
                        .iter()
                        .position(|&c| c == b'/' || (special && c == b'\\'))
                        .unwrap();
                    let Some(at) = view[..end].iter().rposition(|&c| c == b'@') else {
                        continue;
                    };
                    let got = parse_url_impl::<true>(&input, None, u32::MAX);
                    let checked = parse_url_impl::<false>(&input, None, u32::MAX);
                    assert_eq!(got.is_ok(), checked.is_ok(), "{}", input.escape_ascii());
                    if at + 1 == end {
                        assert!(got.is_err(), "{}", input.escape_ascii());
                    }
                    // Any other failure is one of the host (a space, a '%', a port).
                    let Ok(got) = got else {
                        continue;
                    };
                    parsed += 1;
                    let mut parts = view[..at].splitn(2, |&c| c == b':');
                    let username = encode(parts.next().unwrap());
                    let password = encode(parts.next().unwrap_or_default());
                    assert_eq!(got.username(), username, "{}", input.escape_ascii());
                    assert_eq!(got.password(), password, "{}", input.escape_ascii());
                    let credentials = match (username.is_empty(), password.is_empty()) {
                        (true, true) => String::new(),
                        (false, true) => format!("{username}@"),
                        _ => format!("{username}:{password}@"),
                    };
                    with_credentials += usize::from(!credentials.is_empty());
                    assert!(
                        got.href().starts_with(&format!("{scheme}{credentials}"))
                            && got.has_credentials() != credentials.is_empty()
                            && got.validate(),
                        "{}: {}",
                        input.escape_ascii(),
                        got.to_diagram()
                    );
                }
            }
        }
        assert!(cfg!(miri) || (parsed > 2_000 && with_credentials > 1_500));
    }

    /// An input with no ':' and no base fails before the general parser, which fails too: every
    /// text over `a / ? # tab space` of 0-5 bytes (9,331; 0-3 under Miri). With one ':' in it, or
    /// with a base, the general parser decides.
    #[test]
    fn no_colon_and_no_base_fails() {
        const ALPHABET: &[u8; 6] = b"a/?#\t ";
        let base = parse("http://h.example/a", None).unwrap();
        let max = if cfg!(miri) { 3 } else { 5 };
        let mut buf = Vec::new();
        for len in 0..=max {
            for mut n in 0..6usize.pow(len) {
                buf.clear();
                for _ in 0..len {
                    buf.push(ALPHABET[n % 6]);
                    n /= 6;
                }
                assert!(has_no_scheme(&buf, None) && !has_no_scheme(&buf, Some(&base)));
                let mut url = Url::new(u32::MAX);
                let general = parse_general::<true>(&buf, None, u32::MAX, Flow::new(), &mut url);
                assert!(general.is_err(), "{}", buf.escape_ascii());
                assert!(crate::parse(&buf, None).is_err());
                assert!(crate::parse_or_same(&buf, None).is_err());
                let general =
                    parse_url_body::<true, false>(&buf, Some(&base), u32::MAX, Flow::new());
                assert_eq!(crate::parse(&buf, Some(&base)), general);
            }
        }
        for (input, ok) in [
            ("a:", true),
            ("\ta\n: ", true),
            (":", false),
            ("/a:", false),
        ] {
            assert_eq!(
                crate::parse(input.as_bytes(), None).is_ok(),
                ok,
                "{input:?}"
            );
        }
    }

    /// Step S5: an opaque path is encoded into the end of the href; its final space is "%20".
    #[test]
    fn opaque_path_goldens() {
        for (input, href, pathname) in [
            ("data:", "data:", ""),
            ("data:a b", "data:a b", "a b"),
            ("data:a ?x", "data:a%20?x", "a%20"),
            ("data:a  #x", "data:a %20#x", "a %20"),
            ("data: ?x", "data:%20?x", "%20"),
            ("data:?x", "data:?x", ""),
            ("data:a\u{7f}\u{e9} b", "data:a%7F%C3%A9 b", "a%7F%C3%A9 b"),
            (
                "data:0123456789abcdef\u{1} ?",
                "data:0123456789abcdef%01%20?",
                "0123456789abcdef%01%20",
            ),
        ] {
            let url = parse(input, None).unwrap();
            assert_eq!((url.href(), url.pathname()), (href, pathname), "{input:?}");
            assert!(url.has_opaque_path && url.validate(), "{input:?}");
            assert!(parse_url_impl::<false>(input.as_bytes(), None, u32::MAX).is_ok());
        }
    }

    #[test]
    fn validation_only_form() {
        // The validation-only form agrees with the full parse, keeps the scheme, the host and
        // the port, and its URL is a valid base for the next validation-only parse (ada's
        // can_parse); it stores no path, query or fragment.
        let inputs = [
            "https://user:pass@example.com:8080/path?q=1#frag",
            "http://a@b@c/",
            "foo://a:b@c@d:1/p",
            "http://[::1]:81/",
            "file:///C:/x",
            "file://h/p",
            "mailto:x",
            "W:",
            "http://h:99999/",
            "http://1.2.3.256/",
            "http://h/a b",
            "foo:/x",
            "foo://",
        ];
        for input in inputs {
            let full = parse(input, None);
            let fast = parse_url_impl::<false>(input.as_bytes(), None, u32::MAX);
            assert_eq!(full.is_ok(), fast.is_ok(), "{input}");
            let (Ok(full), Ok(fast)) = (full, fast) else {
                continue;
            };
            assert!(fast.validate(), "{input}: {}", fast.to_diagram());
            assert_eq!(fast.protocol(), full.protocol(), "{input}");
            assert_eq!(fast.hostname(), full.hostname(), "{input}");
            assert_eq!(fast.port(), full.port(), "{input}");
            assert_eq!(fast.has_opaque_path, full.has_opaque_path, "{input}");
            assert!(
                fast.search().is_empty() && fast.hash().is_empty(),
                "{input}"
            );
        }
        // An opaque base from the validation-only form still refuses a relative input
        // (ada basic_tests can_parse_consistency_opaque_path).
        let base = parse_url_impl::<false>(b"W:", None, u32::MAX).unwrap();
        assert!(base.has_opaque_path);
        assert!(parse_url_impl::<false>(b"", Some(&base), u32::MAX).is_err());
        assert!(parse_url_impl::<false>(b"#x", Some(&base), u32::MAX).is_ok());
        // A file base with a drive letter: the validation-only base has no path, the
        // relative result is still valid.
        let base = parse_url_impl::<false>(b"file:///C:/a", None, u32::MAX).unwrap();
        assert!(parse_url_impl::<false>(b"/x", Some(&base), u32::MAX).is_ok());
    }

    /// A deterministic generator (plain xorshift64, as in url.rs: no wrapping operation in a
    /// file under the P-1 guard), so every run tests the same inputs.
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

    #[test]
    fn seeded_inputs_keep_the_invariants() {
        // Random inputs from URL pieces: no panic; on a success the href is ASCII, validate()
        // holds, the href parses again to itself (with the same parts), and the
        // validation-only form agrees; with a base too.
        const PIECES: &[&str] = &[
            "http:",
            "https:",
            "file:",
            "foo:",
            "ws:",
            "mailto:",
            "//",
            "/",
            "\\",
            "?",
            "#",
            "@",
            ":",
            "[",
            "]",
            "::1",
            "1.2.3.4",
            "0x7f",
            "%2e",
            "%41",
            "%",
            ".",
            "..",
            "a",
            "B",
            "xn--a",
            " ",
            "\t",
            "\n",
            "\u{1}",
            "\u{e9}",
            "%C3%A9",
            "C:",
            "C|",
            "80",
            "65536",
            "localhost",
            "user",
            "pass",
            "\"",
            "'",
            "{",
            "^",
            "|",
            "\u{7f}",
        ];
        let bases: Vec<Url> = [
            "http://h/a/b?q#f",
            "file:///C:/a/b",
            "file://h/a",
            "foo://u:p@h:1/a/b",
            "foo:/a/b",
            "mailto:x",
        ]
        .iter()
        .map(|b| parse(b, None).unwrap())
        .collect();
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let mut ok = 0;
        for i in 0..20_000 {
            let n = rng.below(9);
            let input: String = (0..n).map(|_| PIECES[rng.below(PIECES.len())]).collect();
            let base = (i % 2 == 1).then(|| &bases[rng.below(bases.len())]);
            let got = parse(&input, base);
            assert_eq!(check(&input, base), got.is_ok(), "{input:?} {base:?}");
            let Ok(u) = got else { continue };
            ok += 1;
            assert!(u.href().is_ascii(), "{input:?}");
            assert!(u.validate(), "{input:?}: {}", u.to_diagram());
            let again = parse(u.href(), None)
                .unwrap_or_else(|_| panic!("{input:?} -> {} does not parse", u.href()));
            assert_eq!(parts(&again), parts(&u), "{input:?}");
        }
        assert!(ok > 5_000, "{ok}");
    }
}
