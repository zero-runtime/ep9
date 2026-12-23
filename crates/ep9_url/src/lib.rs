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
//!  parser            include/ada/parser.h, src/parser.cpp:1840-2897       U1c (the call of the
//!                    (parse_url_impl, both store_values forms)            fast entries: U5a)
//!  fast              src/parser.cpp:1-1839 (the class tables, the scalar  U5a (the SIMD bodies:
//!                    scanners, the 3 fast paths; parser.h:79-95); the     U5b)
//!                    can_parse fronts of src/implementation.cpp:35-397
//!  (this file)       include/ada/implementation.h, src/implementation.cpp U1c, U3 (the call of
//!                    (parse, can_parse; the limit as Options;             the can_parse fast
//!                    href_from_file: U3)                                  fronts: U5a)
//!  idna              src/ada_idna.cpp, include/ada/ada_idna.h; tables     U2
//!                    generated from Unicode 17.0.0 in ada's layout
//!  simd              the SIMD bodies of src/unicode.cpp (simd/tabs),      U5b (simd/mod.rs: not
//!                    src/helpers.cpp (simd/delim), src/parser.cpp         in ada; the pick, the
//!                    (simd/scan), src/unicode_percent_encode.cpp          force, the report)
//!                    (simd/pct)
//!  pattern           URLPattern: the url_pattern files of include/ada/    U6a (tokenizer, the 2
//!                    and src/ but url_pattern_list, parser-inl.h          parsers, the init
//!                    (pattern/mod.rs names the files of each module)      record); U6b (the rest)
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
//! - `#![deny(unsafe_code)]` (phase U5b; `forbid` before it), with `unsafe` allowed only in the
//!   module [`simd`], for one form: the call of a `#[target_feature]` body after the run-time
//!   test of its feature (rule U-1; `tests/guards.rs` holds the form).
//! - A URL is user input, and a release build aborts on a panic (H23). So the crate denies the
//!   lint set of `ep9_rt`'s `web/` (`unwrap_used`, `expect_used`, `indexing_slicing`, `panic`,
//!   `unreachable`): slices use `.get()`.
//! - The 2 workspace lints of the root `Cargo.toml` (`unsafe_op_in_unsafe_fn`,
//!   `undocumented_unsafe_blocks`) reach this crate since the join; the lines here stay.
#![deny(unsafe_code)]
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

mod character_sets;
mod checkers;
mod components;
mod error;
mod fast;
mod helpers;
mod host;
mod href;
pub mod idna;
mod ip;
mod parser;
pub mod pattern;
mod scheme;
mod serializers;
mod setters;
#[allow(
    unsafe_code,
    reason = "R38 D-5, rule U-1: the SIMD bodies (the call of a target-feature body after the run-time test of its feature)"
)]
pub mod simd;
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

/// The result of [`parse_or_same`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "a box for the Url would be the heap block that this form is there to avoid"
)]
pub enum Parsed {
    /// The href is the input, byte for byte (so the input is ASCII). The input is the text of
    /// the URL; here is the rest.
    Same {
        /// The 8 offsets of the parts, as [`Url::components`].
        components: UrlComponents,
        /// The scheme type, as [`Url::scheme_type`].
        scheme_type: SchemeType,
    },
    /// Any other URL. Its href can still equal the input (a form that only the general parser
    /// reads, such as `file:///a`): a caller that wants to know compares the 2.
    Url(Url),
}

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

/// [`parse`] for a caller that keeps the input: when the href is the input it gives only the
/// offsets and the scheme type ([`Parsed::Same`]), with no [`Url`] and no copy of the bytes; else
/// the URL. The offsets, the scheme type and the failures are those of [`parse`].
///
/// ```
/// use ep9_url::Parsed;
/// let input = b"https://example.com/a?b#c";
/// let Ok(Parsed::Same { components, .. }) = ep9_url::parse_or_same(input, None) else {
///     panic!("the href is the input");
/// };
/// assert_eq!(components, *ep9_url::parse(input, None).unwrap().components());
/// let Ok(Parsed::Url(url)) = ep9_url::parse_or_same(b"https://example.com/a b", None) else {
///     panic!("the href is not the input");
/// };
/// assert_eq!(url.href(), "https://example.com/a%20b");
/// ```
pub fn parse_or_same(input: &[u8], base: Option<&Url>) -> Result<Parsed, ParseError> {
    parser::parse_or_same(input, base, Options::default().max_input_length)
}

/// Appends `text` (UTF-8 bytes) to `out` in the form of `application/x-www-form-urlencoded`
/// (the URL Standard's serializer for one name or value): an ASCII letter or digit and
/// `* - . _` as they are, a space as `+`, every other byte as `%XX`. The `=` and the `&` are the
/// caller's.
///
/// ```
/// let mut out = b"a=".to_vec();
/// ep9_url::form_urlencode_append("1 é&~".as_bytes(), &mut out);
/// assert_eq!(out, b"a=1+%C3%A9%26%7E");
/// ```
pub fn form_urlencode_append(text: &[u8], out: &mut Vec<u8>) {
    unicode::form_urlencode_append(text, out);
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
///  input longer than the limit                            -> false (before the fronts, so
///                                                           they do not scan it; ada checks
///                                                           after them: same result)
///  no base: the 2 fast fronts (module fast)               a front that decides:
///    try_can_parse_clean_http, then                         false -> false
///    try_can_parse_absolute_fast                            true: input <= limit / 5 -> true;
///                                                           else the full parse
///  base longer than the limit                             -> false
///  input + base <= limit / 5: the validation-only parses  (an href grows at most 4.5 times:
///    (the base first; it fails -> false)                    3 for percent-encoding, 4.5 for
///                                                           an IDNA label, so it fits)
///  else: the full parses, so the href length is checked
/// ```
pub fn can_parse_with(input: &[u8], base: Option<&[u8]>, options: &Options) -> bool {
    let max_length = options.max_input_length;
    // ada checks this after its fronts (:491-494, to read its global limit only when it needs
    // it); here the limit is at hand, and the fronts would scan the whole input. Every path
    // gives false for such an input, so the result is the same.
    if input.len() as u64 > u64::from(max_length) {
        return false;
    }
    // Hot path first: absolute special URLs, no base (ada :467-489). A front gives the result
    // of the general path below, or none.
    if base.is_none()
        && let Some(r) = can_parse_front(input)
    {
        if !r {
            return false;
        }
        // size <= max/5: the normalized href cannot pass the limit (4.5 times at most).
        if input.len() as u64 <= u64::from(max_length) / 5 {
            return true;
        }
        return parser::parse_url_impl::<true>(input, None, max_length).is_ok();
    }
    can_parse_general(input, base, max_length)
}

/// The 2 `can_parse` fronts in ada's order: `try_can_parse_clean_http`, then
/// `try_can_parse_absolute_fast` when the first gives none (`implementation.cpp:468-471`).
fn can_parse_front(input: &[u8]) -> Option<bool> {
    #[cfg(test)]
    FRONT_RUNS.with(|runs| runs.set(runs.get() + 1));
    fast::try_can_parse_clean_http(input).or_else(|| fast::try_can_parse_absolute_fast(input))
}

#[cfg(test)]
std::thread_local! {
    /// The calls of [`can_parse_front`] on this thread, for a test that an input over the
    /// limit is not scanned (tests/support/fast_paths.rs).
    static FRONT_RUNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The calls of [`can_parse_front`] on this thread so far (test only).
#[cfg(test)]
fn front_runs() -> u64 {
    FRONT_RUNS.with(std::cell::Cell::get)
}

/// The general `can_parse` (`implementation.cpp:491-536`): what [`can_parse_with`] does when
/// no front decides, and what each front must equal.
fn can_parse_general(input: &[u8], base: Option<&[u8]>, max_length: u32) -> bool {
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

// The hooks of the fuzz targets `url_fast_paths` and `url_can_parse` (R38 section 9.5, phase
// U5a): the general parser and `can_parse` with no fast path, and each fast path alone, so a
// target can compare the 2. Only `cargo fuzz build` sets `cfg(fuzzing)`; every other build has
// this impl block empty, so no public item changes. The `allow` is on the impl block (the form
// of ep9_frontend's `fuzz_compile_small_stack`): no check-cfg list names `fuzzing`.
#[allow(
    unexpected_cfgs,
    reason = "cfg(fuzzing) comes only from cargo fuzz build"
)]
impl Options {
    /// [`parse_with`] with no fast entry: the general parser alone.
    ///
    /// # Errors
    ///
    /// As [`parse_with`].
    #[cfg(fuzzing)]
    #[doc(hidden)]
    pub fn fuzz_parse_general(&self, input: &[u8], base: Option<&Url>) -> Result<Url, ParseError> {
        parser::parse_url_body::<true, false>(input, base, self.max_input_length, url::Flow::new())
    }

    /// The fast entry of [`parse_with`] alone (the simple absolute path, or with a base the
    /// simple relative path for an input that does not start as an absolute one): `None` when it
    /// declines. A hit is the URL before the limit check of the parse (`ada :1931`).
    #[cfg(fuzzing)]
    #[doc(hidden)]
    pub fn fuzz_fast_entry(&self, input: &[u8], base: Option<&Url>) -> Option<Url> {
        parser::fast_entry(
            simd::pick(simd::Table::Scan),
            input,
            base,
            self.max_input_length,
            &url::Flow::new(),
        )
        .map(|hit| hit.into_url(input, self.max_input_length))
    }

    /// The 2 `can_parse` fronts, each alone: `try_can_parse_clean_http`,
    /// `try_can_parse_absolute_fast`.
    #[cfg(fuzzing)]
    #[doc(hidden)]
    pub fn fuzz_can_parse_fronts(input: &[u8]) -> [Option<bool>; 2] {
        [
            fast::try_can_parse_clean_http(input),
            fast::try_can_parse_absolute_fast(input),
        ]
    }

    /// [`can_parse_with`] with no front: the general `can_parse`.
    #[cfg(fuzzing)]
    #[doc(hidden)]
    pub fn fuzz_can_parse_general(&self, input: &[u8], base: Option<&[u8]>) -> bool {
        can_parse_general(input, base, self.max_input_length)
    }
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
