// Ported for ep9 from ada-url include/ada/implementation.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/implementation.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The WHATWG URL parser of ep9: a Rust port of ada-url (DL URL-ADA-PORT, URL-PORT-BASE,
//! URL-CRATE; the plan is `docs/research/38-ada-url-port.md`, R38).
//!
//! The port base is ada tag v4.1.1 (`third_party/ada-url.commit`). The port has one URL type,
//! ada's `url_aggregator`: the href as one ASCII buffer and 8 offsets into it. Bytes come in
//! (`&[u8]`, UTF-8), an owned result goes out; the crate holds no JS value type and calls no
//! engine code, so `ep9_rt` can parse a zero-copy view of a VM string (R38 section 5.1).
//!
//! ```text
//!  ep9_rt (from phase U4)    host functions parse / canParse / update; the URL class in JS
//!          | &[u8] in, owned Url out
//!          v
//!  ep9_url (this crate)      parser (state machine) | Url = href buffer + 8 x u32 + limit
//!                            host: IPv4, IPv6, opaque, IDNA (tables generated from UCD 17.0.0)
//!                            fast paths + SIMD bodies (run-time test, scalar twin each)
//!                            URLPattern (last)
//! ```
//!
//! `PORT.md` maps every file of ada's `include/` and `src/` to its Rust module and its phase
//! (U1a .. U6c, R38 section 12.1). Phase U1a is this crate, its guards and CI steps, and the
//! leaf modules; the modules land with their phases, each with the ada file header of R38
//! section 11.
//!
//! ```text
//!  module            ada source (v4.1.1)                                  phase
//!  error             include/ada/errors.h                                 U1a
//!  character_sets    include/ada/character_sets.h, -inl.h                 U1a
//!  scheme            include/ada/scheme.h, -inl.h                         U1a
//!  components        include/ada/url_components.h, -inl.h, src/url_components.cpp   U1a
//!  checkers          include/ada/checkers.h, -inl.h, src/checkers.cpp     U1a (no AVX-512 body)
//!  unicode           include/ada/unicode.h, -inl.h, src/unicode.cpp       U1a (to_ascii: host;
//!                                                                         SIMD bodies: U5b)
//!  helpers           include/ada/helpers.h, src/helpers.cpp               U1a (the state names
//!                                                                         and the opaque-path
//!                                                                         strip: U1b; SIMD: U5b)
//!  ip                include/ada/url_ip-inl.h                             U1a (no AVX-512 body)
//!  serializers       include/ada/serializers.h, src/serializers.cpp       U1a
//!  transcode         not in ada: Latin-1 and UTF-16 to UTF-8 (the VM string boundary)   U1a
//!  state             include/ada/state.h; get_state of src/helpers.cpp    U1b
//!  url               include/ada/url_base.h, -inl.h, url_aggregator.h,    U1b (host: host.rs,
//!                    -inl.h, src/url_aggregator.cpp; the opaque-path      U1b; setters: U3)
//!                    strip of include/ada/helpers.h, src/helpers.cpp
//!  setters           src/url_aggregator.cpp (the 10 setters,              U3
//!                    set_host_or_hostname, get_origin)
//!  host              src/url_aggregator.cpp (parse_host, parse_ipv4,      U1b; U2 (the call of
//!                    parse_ipv6, parse_opaque_host); to_ascii of          the IDNA step for a
//!                    include/ada/unicode.h, src/unicode.cpp (the IDNA     non-ASCII host)
//!                    step itself: idna)
//!  parser            include/ada/parser.h, src/parser.cpp:1840-2897       U1c (the fast entries
//!                    (parse_url_impl, both store_values forms)            of :1-1839: U5a)
//!  (this file)       include/ada/implementation.h, src/implementation.cpp U1c, U3 (the can_parse
//!                    (parse, can_parse; the limit as Options;             fast fronts: U5a)
//!                    href_from_file: U3)
//!  idna              src/ada_idna.cpp, include/ada/ada_idna.h; tables     U2
//!                    generated from Unicode 17.0.0 in ada's layout
//! ```
//!
//! The parser (U1c) and the setters (U3) are the callers of the crate items from the public
//! API. The items whose callers come later (URLPattern in U6) or are not ported have no user
//! outside their unit tests, so each module with such items carries an `expect` of
//! `dead_code` outside `cfg(test)`. The expectation fails the build when a module has no
//! unused item left, so it is removed as the callers arrive.
//!
//! The rules of every module (R38 sections 4.3, 4.4):
//!
//! - `#![forbid(unsafe_code)]` until phase U5b (SIMD). Then `deny`, with `unsafe` only in the
//!   module `simd`, for one form: the call of a `#[target_feature]` body after the run-time test
//!   of its feature.
//! - A URL is user input, and a release build aborts on a panic (H23). So the crate denies the
//!   lint set of `ep9_rt`'s `web/` (`unwrap_used`, `expect_used`, `indexing_slicing`, `panic`,
//!   `unreachable`): slices use `.get()`.
//! - The 2 workspace lints of the root `Cargo.toml` (`unsafe_op_in_unsafe_fn`,
//!   `undocumented_unsafe_blocks`) do not reach an own workspace, so they are set here.
#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(clippy::undocumented_unsafe_blocks)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "U1c: the form-urlencoded set has no caller: url_search_params is not ported (R38 D-2)"
    )
)]
mod character_sets;
mod checkers;
mod components;
mod error;
mod helpers;
mod host;
pub mod idna;
mod ip;
mod parser;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "U1c: get_special_port by name and its table have their caller in U6a (URLPattern)"
    )
)]
mod scheme;
mod serializers;
mod setters;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "U1c: no state enters ada's FRAGMENT state (the parser cuts the fragment off first)"
    )
)]
mod state;
pub mod transcode;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "U3: the items left have callers in U6 (URLPattern: is_ascii of a code point) or none (url_search_params: R38 D-2)"
    )
)]
mod unicode;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "U3: get_href_size and get_pathname_length are ada getters that no port code calls (the tests read get_href_size)"
    )
)]
mod url;

/// The L1 data tests and the seeded mutation test of R38 sections 9.2 and 9.5 (phase U1c), in
/// `tests/support/`: crate unit tests, so the urltestdata run can read the IDNA count of
/// `host.rs` (its skip rule; `tests/support/mod.rs` says why).
#[cfg(test)]
#[path = "../tests/support/mod.rs"]
#[allow(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a failed check panics"
)]
mod l1;

use std::borrow::Cow;

pub use components::{OMITTED, UrlComponents};
pub use error::ParseError;
pub use scheme::SchemeType;
pub use url::Url;

/// The options of a parse: ada's one process-wide setting, the length limit of
/// `set_max_input_length` / `get_max_input_length` (`implementation.h`,
/// `implementation.cpp:23-32`), as a value that each call takes (R38 section 4.5, D-15). A
/// [`Url`] keeps the limit it was parsed with ([`Url::max_input_length`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Options {
    /// The longest input, and the longest href, that a parse accepts, in bytes: a parse whose
    /// input or whose result is longer fails. ada's default is `u32::MAX`.
    pub max_input_length: u32,
}

impl Default for Options {
    /// ada's default limit: `u32::MAX` (`implementation.cpp:23-24`).
    fn default() -> Options {
        Options {
            max_input_length: u32::MAX,
        }
    }
}

/// Parses `input` (UTF-8 bytes) as a URL, against `base` when it is given, with the default
/// [`Options`]: ada `ada::parse<url_aggregator>` (`implementation.cpp:407-415`).
///
/// ```
/// let base = ep9_url::parse(b"https://example.com/dir/", None).unwrap();
/// let url = ep9_url::parse(b"../other/page?q#h", Some(&base)).unwrap();
/// assert_eq!(url.href(), "https://example.com/other/page?q#h");
/// assert_eq!(url.pathname(), "/other/page");
/// assert!(ep9_url::parse(b"page", None).is_err());
/// ```
pub fn parse(input: &[u8], base: Option<&Url>) -> Result<Url, ParseError> {
    parse_with(input, base, &Options::default())
}

/// [`parse`] with the given [`Options`]: the input and the href must each fit in
/// `options.max_input_length` bytes (ada's limit, R38 rule P-3).
pub fn parse_with(input: &[u8], base: Option<&Url>, options: &Options) -> Result<Url, ParseError> {
    parser::parse_url_impl::<true>(input, base, options.max_input_length)
}

/// Whether `input` parses as a URL against the URL `base` (a text, parsed first when given),
/// with the default [`Options`]: ada `ada::can_parse` (`implementation.cpp:457-537`), the
/// `URL.canParse` of the URL Standard. It equals `parse` of the 2 texts succeeding, but it
/// skips the work that cannot fail (module `parser`, `STORE_VALUES`).
///
/// ```
/// assert!(ep9_url::can_parse(b"https://example.com", None));
/// assert!(ep9_url::can_parse(b"/a", Some(b"https://example.com")));
/// assert!(!ep9_url::can_parse(b"/a", Some(b"not a url")));
/// ```
pub fn can_parse(input: &[u8], base: Option<&[u8]>) -> bool {
    can_parse_with(input, base, &Options::default())
}

/// [`can_parse`] with the given [`Options`].
///
/// ```text
///  input or base longer than the limit                    -> false
///  input + base <= limit / 5: the validation-only parses  (an href grows at most 4.5 times:
///    (the base first; it fails -> false)                    3 for percent-encoding, 4.5 for
///                                                           an IDNA label, so it fits)
///  else: the full parses, so the href length is checked
/// ```
pub fn can_parse_with(input: &[u8], base: Option<&[u8]>, options: &Options) -> bool {
    // U5a: the fast fronts for a call with no base (try_can_parse_clean_http,
    // try_can_parse_absolute_fast; implementation.cpp:467-489) go here. Each gives the result
    // of the general path below, or none.
    let max_length = options.max_input_length;
    if input.len() as u64 > u64::from(max_length) {
        return false;
    }
    if base.is_some_and(|base| base.len() as u64 > u64::from(max_length)) {
        return false;
    }

    // The sum of the 2 lengths bounds the href of a relative URL (u64: it cannot wrap).
    let combined = input.len() as u64 + base.map_or(0, |base| base.len() as u64);
    if combined <= u64::from(max_length) / 5 {
        // Validation-only: no buffer for the path, the query or the fragment; the host is
        // still parsed in full.
        return can_parse_impl::<false>(input, base, max_length);
    }
    // Near the limit: the full parses, so the length of the href is checked as parse does.
    can_parse_impl::<true>(input, base, max_length)
}

/// The `file:` URL of a file path: ada `ada::href_from_file` (`implementation.cpp:422-455`,
/// declared at `implementation.h:195-209`), with the default [`Options`]. The path is parsed as
/// the path of a `file:` URL (tabs and newlines removed, one leading `/` or `\` dropped, `\` as
/// `/`, dot segments, a drive letter, percent-encoding); the result is `file://` and that
/// path, ASCII. `None` (ada: an empty string) when the input or the result is longer than the
/// limit.
///
/// ```
/// let href = ep9_url::href_from_file(b"/srv/data/a b.txt").unwrap();
/// assert_eq!(href, b"file:///srv/data/a%20b.txt");
/// assert_eq!(ep9_url::href_from_file(b"C:\\dir\\..\\x").unwrap(), b"file:///C:/x");
/// assert_eq!(ep9_url::href_from_file(b"").unwrap(), b"file:///");
/// ```
pub fn href_from_file(path: &[u8]) -> Option<Vec<u8>> {
    href_from_file_with(path, &Options::default())
}

/// [`href_from_file`] with the given [`Options`]: the input and the result must each fit in
/// `options.max_input_length` bytes.
pub fn href_from_file_with(input: &[u8], options: &Options) -> Option<Vec<u8>> {
    // As parse and the setters: refuse an input that already passes the limit. The
    // percent-encoding of the path can still grow it, so the result is checked too.
    let max_length = options.max_input_length;
    if input.len() as u64 > u64::from(max_length) {
        return None; // ada :427-429
    }

    // ada: a copy when there is a tab or a newline, else a view of the input.
    let internal_input: Cow<'_, [u8]> = if unicode::has_tabs_or_newline(input) {
        let mut tmp_buffer = input.to_vec();
        helpers::remove_ascii_tab_or_newline(&mut tmp_buffer);
        Cow::Owned(tmp_buffer)
    } else {
        Cow::Borrowed(input)
    };
    let mut path = Vec::new();
    match internal_input.first() {
        None => path.push(b'/'),
        Some(b'/' | b'\\') => helpers::parse_prepared_path(
            internal_input.get(1..).unwrap_or_default(),
            SchemeType::File,
            &mut path,
        ),
        Some(_) => helpers::parse_prepared_path(&internal_input, SchemeType::File, &mut path),
    }
    let result = [b"file://".as_slice(), &path].concat();
    if result.len() as u64 > u64::from(max_length) {
        return None; // ada :451-453
    }
    Some(result)
}

/// The base, then the input, with one `STORE_VALUES` form (`implementation.cpp:505-536`).
fn can_parse_impl<const STORE_VALUES: bool>(
    input: &[u8],
    base: Option<&[u8]>,
    max_length: u32,
) -> bool {
    let base_url = match base {
        Some(base) => match parser::parse_url_impl::<STORE_VALUES>(base, None, max_length) {
            Ok(base_url) => Some(base_url),
            Err(_) => return false,
        },
        None => None,
    };
    parser::parse_url_impl::<STORE_VALUES>(input, base_url.as_ref(), max_length).is_ok()
}

/// The byte tables of the crate (R38 section 4.4). The crate denies `clippy::indexing_slicing`;
/// `at` is the one helper that indexes (a `u8` index into a 256-entry table cannot fail), and
/// no other code outside the tests does. `build!` and `has` fill the `const` tables with no
/// index (a `const fn` cannot call `get_mut`).
mod tables {
    /// `table[i]` for a 256-entry table.
    #[inline(always)]
    #[allow(
        clippy::indexing_slicing,
        reason = "a u8 index into a 256-entry array cannot fail"
    )]
    pub(crate) const fn at<T: Copy>(table: &[T; 256], i: u8) -> T {
        table[i as usize]
    }

    /// A 256-entry table whose entry `c` is `$value` (an expression of the byte `$c`), built
    /// in a `const` with no index: a slice pattern walks the entries in order.
    macro_rules! build {
        ($t:ty, $init:expr, |$c:ident| $value:expr) => {{
            let mut table: [$t; 256] = [$init; 256];
            let mut rest: &mut [$t] = &mut table;
            let mut $c: u8 = 0;
            while let [slot, tail @ ..] = rest {
                *slot = $value;
                rest = tail;
                $c = $c.wrapping_add(1);
            }
            table
        }};
    }
    pub(crate) use build;

    /// Whether `list` holds `c` (for the `const` table builders).
    pub(crate) const fn has(list: &[u8], c: u8) -> bool {
        let mut rest = list;
        while let [x, tail @ ..] = rest {
            if *x == c {
                return true;
            }
            rest = tail;
        }
        false
    }
}
