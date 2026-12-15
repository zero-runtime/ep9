// Ported for ep9 from ada-url include/ada/implementation-inl.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/implementation.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/url_pattern-inl.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/url_pattern.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! URLPattern (<https://urlpattern.spec.whatwg.org/>): the port of ada's `url_pattern` (R38
//! section 7, block C), with no JS layer. It is built in 3 phases (R38 section 12.1):
//!
//! ```text
//!  phase  module            ada source (v4.1.1)                              what
//!  U6a    tokenizer         url_pattern_helpers.h, -inl.h, .cpp (tokenize)   the token list
//!         parser            url_pattern_helpers.h, -inl.h, .cpp              the pattern parser
//!                           (parse_pattern_string, generate_segment_         (pattern string ->
//!                           wildcard_regexp, escape_regexp_string;           part list) and the
//!                           constructor_string_parser)                       constructor string
//!                                                                            parser (string ->
//!                                                                            URLPatternInit)
//!         init              url_pattern_init.h; operator== of                the URLPatternInit
//!                           url_pattern-inl.h                                record
//!         (this file)       url_pattern.h: the part, its type and            the types of the
//!                           modifier, the compile options; their getters     pattern parser
//!                           in url_pattern-inl.h
//!  U6b    regex             url_pattern_regex.h (the concept)                RegexProvider
//!         canonicalize      url_pattern_helpers.h, .cpp (canonicalize_*,     the encoding
//!                           escape_pattern_string, process_base_url_string,  callbacks and the
//!                           is_absolute_pathname, is_ipv6_address)           helpers of process
//!         component         url_pattern.h, url_pattern-inl.h (the            compile, the fast
//!                           component); url_pattern_helpers.cpp (the 2       paths, the match
//!                           generators); -inl.h (the special scheme test)    result
//!         init              src/url_pattern.cpp                              process
//!         parser            parser-inl.h (parse_url_pattern_impl)            the constructor
//!         (this file)       url_pattern.h, url_pattern-inl.h (url_pattern,   UrlPattern<R>: new,
//!                           its result types, exec, test, match, the         exec, test, match,
//!                           getters); implementation-inl.h                   the getters
//!                           (parse_url_pattern)
//!  U6c    the URLPattern global of ep9_rt (R38 section 8)
//! ```
//!
//! ```text
//!  UrlPattern::new(provider, string or init, base, options)
//!    string: ConstructorStringParser::parse (its special scheme test compiles a protocol
//!            component and drops it) -> URLPatternInit; init: as it is
//!    process(init, "pattern") -> missing fields "*" -> a special default port cut
//!    8 x UrlPatternComponent::compile(provider, field, canonicalizer, options)
//!        EMPTY, EXACT_MATCH, FULL_WILDCARD: no regex; REGEXP: provider.create
//!  exec / match(provider, string or init, base) -> the 8 inputs (a parsed URL's parts, or the
//!            init processed as "url") -> 8 x fast_match -> UrlPatternResult, or None
//!  test(provider, ...) -> the same inputs -> 8 x fast_test (up to the first false)
//! ```
//!
//! **The regex.** The pattern code runs no regular expression: a [`RegexProvider`] compiles and
//! runs them (R38 section 7, decisions 1 to 3), and its error passes out as
//! [`UrlPatternError::Regex`] (ada v4.1.1, #1309). One pattern makes 0 to 9 regexes: one for
//! each REGEXP component, and one for the protocol test of the constructor string parser,
//! which is dropped after the test.
//!
//! **Bytes, as ada.** ada's pattern strings are `std::string` / `std::string_view`, bytes that
//! must be UTF-8; the tokenizer decodes them itself (`tokenizer` module docs). The port keeps
//! bytes (`&[u8]` in, `Vec<u8>` out), the form of the URL parser's input. The provider gets
//! `&str` (the `regex` module docs say why the text is ASCII there).
//!
//! **The result types.** ada's `url_pattern_result` holds `string_view` inputs into strings it
//! owns, with the copy and move code that keeps them valid; here the result owns its inputs
//! ([`UrlPatternResultInput`]), which needs none of that code. ada's `groups` is an
//! `unordered_map`; here it is a list in the order of the group names (the names are unique).
//!
//! **The ledger.** The 6 result changes of ada's v4.1 cycle in the URLPattern code (class K7 of
//! the node difference ledger, R38 section 2.3) are written in `PORT.md`, "The K7 lines", with
//! the place of each in this port.

use std::fmt;

pub(crate) mod canonicalize;
pub(crate) mod component;
pub(crate) mod init;
pub(crate) mod parser;
pub(crate) mod regex;
pub(crate) mod tokenizer;

use component::UrlPatternComponent;
use init::ProcessType;
pub use init::UrlPatternInit;
pub use regex::RegexProvider;

use crate::error::ParseError;

/// The type of a part (<https://urlpattern.spec.whatwg.org/#part-type>): ada
/// `url_pattern_part_type` (`url_pattern.h:37-49`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UrlPatternPartType {
    /// `FIXED_TEXT`: a fixed text string.
    FixedText,
    /// `REGEXP`: a matching group with a custom regular expression.
    Regexp,
    /// `SEGMENT_WILDCARD`: a matching group up to the next separator (a `:name` with no
    /// regular expression).
    SegmentWildcard,
    /// `FULL_WILDCARD`: a matching group that takes everything (`*`).
    FullWildcard,
}

/// The modifier of a part (<https://urlpattern.spec.whatwg.org/#part-modifier>): ada
/// `url_pattern_part_modifier` (`url_pattern.h:64-75`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UrlPatternPartModifier {
    /// `none`.
    None,
    /// `optional`: `?`.
    Optional,
    /// `zero_or_more`: `*`.
    ZeroOrMore,
    /// `one_or_more`: `+`.
    OneOrMore,
}

/// A part (<https://urlpattern.spec.whatwg.org/#part>): ada `url_pattern_part`
/// (`url_pattern.h:78-108`). ada's 2 constructors are the struct literal here: a fixed-text
/// part leaves the name, the prefix and the suffix empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UrlPatternPart {
    /// ada `type`.
    pub(crate) part_type: UrlPatternPartType,
    /// The fixed text, or the regular expression of a regexp part (empty for the 2
    /// wildcards).
    pub(crate) value: Vec<u8>,
    /// The modifier.
    pub(crate) modifier: UrlPatternPartModifier,
    /// The group name (empty for fixed text).
    pub(crate) name: Vec<u8>,
    /// The prefix (encoded).
    pub(crate) prefix: Vec<u8>,
    /// The suffix (encoded).
    pub(crate) suffix: Vec<u8>,
}

/// The options of a component compile (<https://urlpattern.spec.whatwg.org/#options-header>):
/// ada `url_pattern_compile_component_options` (`url_pattern.h:111-148`), with its 3 statics
/// as consts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UrlPatternCompileComponentOptions {
    /// The ignore case property (<https://urlpattern.spec.whatwg.org/#options-ignore-case>).
    pub(crate) ignore_case: bool,
    /// The delimiter code point: none or one ASCII byte.
    delimiter: Option<u8>,
    /// The prefix code point: none or one ASCII byte.
    prefix: Option<u8>,
}

impl UrlPatternCompileComponentOptions {
    /// The default options: no delimiter, no prefix (`url_pattern.h:135-138`).
    pub(crate) const DEFAULT: UrlPatternCompileComponentOptions =
        UrlPatternCompileComponentOptions::new(None, None);

    /// The hostname options: delimiter `.`, no prefix (`url_pattern.h:140-143`).
    pub(crate) const HOSTNAME: UrlPatternCompileComponentOptions =
        UrlPatternCompileComponentOptions::new(Some(b'.'), None);

    /// The pathname options: delimiter `/`, prefix `/` (`url_pattern.h:145-148`).
    pub(crate) const PATHNAME: UrlPatternCompileComponentOptions =
        UrlPatternCompileComponentOptions::new(Some(b'/'), Some(b'/'));

    /// Options with a delimiter and a prefix code point, ignore case off: ada's explicit
    /// constructor (`url_pattern.h:113-116`).
    const fn new(delimiter: Option<u8>, prefix: Option<u8>) -> UrlPatternCompileComponentOptions {
        UrlPatternCompileComponentOptions {
            ignore_case: false,
            delimiter,
            prefix,
        }
    }

    /// The delimiter code point as a string: empty or one byte. ada `get_delimiter`
    /// (`url_pattern-inl.h:250-256`).
    pub(crate) fn get_delimiter(&self) -> &[u8] {
        self.delimiter.as_slice()
    }

    /// The prefix code point as a string: empty or one byte. ada `get_prefix`
    /// (`url_pattern-inl.h:258-264`).
    pub(crate) fn get_prefix(&self) -> &[u8] {
        self.prefix.as_slice()
    }
}

/// The options of a URLPattern (<https://urlpattern.spec.whatwg.org/#dictdef-urlpatternoptions>):
/// ada `url_pattern_options` (`url_pattern.h:286-294`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UrlPatternOptions {
    /// `ignoreCase`: the regular expressions of the pathname, search and hash components are
    /// case-insensitive (the provider's `i` flag).
    pub ignore_case: bool,
}

/// The input of a constructor, of `exec`, `test` and `match`: ada `url_pattern_input`
/// (`url_pattern.h:237-239`), a string or a URLPatternInit. The string should be UTF-8.
#[derive(Clone, Copy, Debug)]
pub enum UrlPatternInput<'a> {
    /// A pattern string (a constructor) or a URL (a match).
    String(&'a [u8]),
    /// A URLPatternInit.
    Init(&'a UrlPatternInit),
}

/// An input of a match result, owned (module docs): an element of ada's
/// `url_pattern_result::inputs` (`url_pattern.h:248-249`).
#[derive(Clone, Debug, PartialEq)]
pub enum UrlPatternResultInput {
    /// The URL string, or the base URL string.
    String(Vec<u8>),
    /// The URLPatternInit.
    Init(UrlPatternInit),
}

/// The match result of one component
/// (<https://urlpattern.spec.whatwg.org/#dictdef-urlpatterncomponentresult>): ada
/// `url_pattern_component_result` (`url_pattern.h:155-171`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UrlPatternComponentResult {
    /// The input of the component.
    pub input: Vec<u8>,
    /// The groups: each group name and its value, `None` when the group took no part in the
    /// match. In the order of the group names (ada: an `unordered_map`; module docs).
    pub groups: Vec<(Vec<u8>, Option<Vec<u8>>)>,
}

/// The result of a match (<https://urlpattern.spec.whatwg.org/#dictdef-urlpatternresult>): ada
/// `url_pattern_result` (`url_pattern.h:248-284`).
#[derive(Clone, Debug, PartialEq)]
pub struct UrlPatternResult {
    /// The inputs: the input, then the base URL string when one was given.
    pub inputs: Vec<UrlPatternResultInput>,
    /// The protocol result.
    pub protocol: UrlPatternComponentResult,
    /// The username result.
    pub username: UrlPatternComponentResult,
    /// The password result.
    pub password: UrlPatternComponentResult,
    /// The hostname result.
    pub hostname: UrlPatternComponentResult,
    /// The port result.
    pub port: UrlPatternComponentResult,
    /// The pathname result.
    pub pathname: UrlPatternComponentResult,
    /// The search result.
    pub search: UrlPatternComponentResult,
    /// The hash result.
    pub hash: UrlPatternComponentResult,
}

/// An error of URLPattern: ada's `errors::type_error`, or an error of the regex provider that
/// passes through (ada v4.1.1, #1309; the `regex` module docs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UrlPatternError<E> {
    /// ada `errors::type_error`: the spec's TypeError.
    Type,
    /// An error of the regex provider, as it is.
    Regex(E),
}

impl<E> From<ParseError> for UrlPatternError<E> {
    /// The parse errors of the pattern code are ada's type error.
    fn from(_: ParseError) -> UrlPatternError<E> {
        UrlPatternError::Type
    }
}

impl<E: fmt::Display> fmt::Display for UrlPatternError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UrlPatternError::Type => f.write_str("Invalid URL pattern"),
            UrlPatternError::Regex(e) => write!(f, "regular expression error: {e}"),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for UrlPatternError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            UrlPatternError::Type => None,
            UrlPatternError::Regex(e) => Some(e),
        }
    }
}

/// A URL pattern (<https://urlpattern.spec.whatwg.org/#url-pattern>): ada
/// `url_pattern<regex_provider>` (`url_pattern.h:319-449`), over a [`RegexProvider`] `R`. It
/// holds the 8 components, each with its regex when its type is REGEXP (module docs). The
/// provider that made a pattern is the one to pass to its `exec`, `test` and `match` (or one
/// with the same handles, [`with_provider`](Self::with_provider)): a regex is the provider's
/// handle.
pub struct UrlPattern<R: RegexProvider> {
    /// The protocol component.
    protocol_component: UrlPatternComponent<R::Regex>,
    /// The username component.
    username_component: UrlPatternComponent<R::Regex>,
    /// The password component.
    password_component: UrlPatternComponent<R::Regex>,
    /// The hostname component.
    hostname_component: UrlPatternComponent<R::Regex>,
    /// The port component.
    port_component: UrlPatternComponent<R::Regex>,
    /// The pathname component.
    pathname_component: UrlPatternComponent<R::Regex>,
    /// The search component.
    search_component: UrlPatternComponent<R::Regex>,
    /// The hash component.
    hash_component: UrlPatternComponent<R::Regex>,
    /// The ignore case option it was made with (ada `ignore_case_`).
    ignore_case: bool,
}

impl<R: RegexProvider> fmt::Debug for UrlPattern<R> {
    /// The 8 pattern strings and the option, as ada's `PrintTo` (`url_pattern.h:378-387`).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = |v: &[u8]| String::from_utf8_lossy(v).into_owned();
        f.debug_struct("UrlPattern")
            .field("protocol", &text(self.get_protocol()))
            .field("username", &text(self.get_username()))
            .field("password", &text(self.get_password()))
            .field("hostname", &text(self.get_hostname()))
            .field("port", &text(self.get_port()))
            .field("pathname", &text(self.get_pathname()))
            .field("search", &text(self.get_search()))
            .field("hash", &text(self.get_hash()))
            .field("ignore_case", &self.ignore_case)
            .finish()
    }
}

impl<R: RegexProvider> UrlPattern<R> {
    /// <https://urlpattern.spec.whatwg.org/#dom-urlpattern-urlpattern>: ada
    /// `parse_url_pattern` (`implementation-inl.h:24-31`; declared in `implementation.h`), which
    /// calls `parser::parse_url_pattern_impl` (`parser.rs`). `base_url` goes with a string
    /// input only; `options` absent and `ignoreCase` false differ only in [`Self::ignore_case`]
    /// (as ada: the option is recorded when it is given).
    ///
    /// # Errors
    ///
    /// [`UrlPatternError::Type`] for a pattern the spec refuses (a string with no protocol and
    /// no base URL, an init with a base URL, a component that does not parse, a regex the
    /// provider refuses); [`UrlPatternError::Regex`] for an error of the provider.
    pub fn new(
        provider: &mut R,
        input: UrlPatternInput<'_>,
        base_url: Option<&[u8]>,
        options: Option<&UrlPatternOptions>,
    ) -> Result<UrlPattern<R>, UrlPatternError<R::Error>> {
        parser::parse_url_pattern_impl(provider, input, base_url, options)
    }

    /// The same pattern with the provider type `S`, which has the same regex handles: no regex
    /// is made or dropped. The caller states that the handles of this pattern stay valid with
    /// the provider it passes later (the provider of `ep9_rt` keeps a pattern apart from its
    /// engine context, R38 section 7 decision 4: the stored type is a tag, and each call passes
    /// a provider that holds the context of that call).
    pub fn with_provider<S: RegexProvider<Regex = R::Regex>>(self) -> UrlPattern<S> {
        let UrlPattern {
            protocol_component,
            username_component,
            password_component,
            hostname_component,
            port_component,
            pathname_component,
            search_component,
            hash_component,
            ignore_case,
        } = self;
        UrlPattern {
            protocol_component,
            username_component,
            password_component,
            hostname_component,
            port_component,
            pathname_component,
            search_component,
            hash_component,
            ignore_case,
        }
    }

    /// <https://urlpattern.spec.whatwg.org/#dom-urlpattern-exec>: ada `exec`
    /// (`url_pattern-inl.h:392-398`), the result of [`match`](Self::match). The provider is
    /// any one with the regex handles of `R` (the one that made the pattern, or one of the
    /// same handles: [`with_provider`](Self::with_provider)).
    ///
    /// # Errors
    ///
    /// As [`match`](Self::match).
    pub fn exec<P: RegexProvider<Regex = R::Regex>>(
        &self,
        provider: &mut P,
        input: UrlPatternInput<'_>,
        base_url: Option<&[u8]>,
    ) -> Result<Option<UrlPatternResult>, UrlPatternError<P::Error>> {
        self.r#match(provider, input, base_url)
    }

    /// Whether each component matches its input, up to the first that does not: ada
    /// `test_components` (`url_pattern-inl.h:400-412`). The inputs are in the URL order
    /// (protocol, username, password, hostname, port, pathname, search, hash), with no
    /// delimiters.
    ///
    /// # Errors
    ///
    /// An error of the provider, as it is.
    pub fn test_components<P: RegexProvider<Regex = R::Regex>>(
        &self,
        provider: &mut P,
        inputs: [&[u8]; 8],
    ) -> Result<bool, P::Error> {
        let [
            protocol,
            username,
            password,
            hostname,
            port,
            pathname,
            search,
            hash,
        ] = inputs;
        Ok(self.protocol_component.fast_test(provider, protocol)?
            && self.username_component.fast_test(provider, username)?
            && self.password_component.fast_test(provider, password)?
            && self.hostname_component.fast_test(provider, hostname)?
            && self.port_component.fast_test(provider, port)?
            && self.pathname_component.fast_test(provider, pathname)?
            && self.search_component.fast_test(provider, search)?
            && self.hash_component.fast_test(provider, hash)?)
    }

    /// <https://urlpattern.spec.whatwg.org/#dom-urlpattern-test>: ada `test`
    /// (`url_pattern-inl.h:415-485`). An init is processed as "url" (a failure: false); a
    /// string is parsed against the base URL string when one is given (a failure of either:
    /// false). Then [`Self::test_components`] on the 8 parts.
    ///
    /// # Errors
    ///
    /// [`UrlPatternError::Type`] for an init with a base URL; [`UrlPatternError::Regex`] for
    /// an error of the provider.
    pub fn test<P: RegexProvider<Regex = R::Regex>>(
        &self,
        provider: &mut P,
        input: UrlPatternInput<'_>,
        base_url_string: Option<&[u8]>,
    ) -> Result<bool, UrlPatternError<P::Error>> {
        let url = match input {
            // If input is a URLPatternInit.
            UrlPatternInput::Init(init) => {
                if base_url_string.is_some() {
                    return Err(UrlPatternError::Type);
                }
                let Ok(apply_result) =
                    UrlPatternInit::process(init, ProcessType::Url, [Some(b"".as_slice()); 8])
                else {
                    return Ok(false);
                };
                let field = |v: &Option<Vec<u8>>| v.as_deref().unwrap_or_default().to_vec();
                let search = field(&apply_result.search);
                let search = search.strip_prefix(b"?").unwrap_or(&search);
                return self
                    .test_components(
                        provider,
                        [
                            &field(&apply_result.protocol),
                            &field(&apply_result.username),
                            &field(&apply_result.password),
                            &field(&apply_result.hostname),
                            &field(&apply_result.port),
                            &field(&apply_result.pathname),
                            search,
                            &field(&apply_result.hash),
                        ],
                    )
                    .map_err(UrlPatternError::Regex);
            }
            // The URL string input path. Let baseURL be null (not an empty URL).
            UrlPatternInput::String(input) => {
                let base_url = match base_url_string {
                    Some(text) => match crate::parse(text, None) {
                        Ok(url) => Some(url),
                        Err(_) => return Ok(false),
                    },
                    None => None,
                };
                match crate::parse(input, base_url.as_ref()) {
                    Ok(url) => url,
                    Err(_) => return Ok(false),
                }
            }
        };
        let protocol = url.get_protocol();
        let protocol = protocol.strip_suffix(b":").unwrap_or(protocol);
        let search = url.get_search();
        let search = search.strip_prefix(b"?").unwrap_or(search);
        let hash = url.get_hash();
        let hash = hash.strip_prefix(b"#").unwrap_or(hash);
        self.test_components(
            provider,
            [
                protocol,
                url.get_username(),
                url.get_password(),
                url.get_hostname(),
                url.get_port(),
                url.get_pathname(),
                search,
                hash,
            ],
        )
        .map_err(UrlPatternError::Regex)
    }

    /// <https://urlpattern.spec.whatwg.org/#url-pattern-match>: ada `match`
    /// (`url_pattern-inl.h:487-757`). The 8 inputs: an init processed as "url" (a failure:
    /// `None`; one more leading `?` cut from the search), or the parts of the URL the string
    /// parses to against the base URL string (a failure of either: `None`; the protocol without
    /// its `:`, the search and hash without their delimiters). Then each component's
    /// `fast_match` in the URL order, up to the first that does not match (`None`); else the
    /// result, with the input and the base URL string copied into it.
    ///
    /// # Errors
    ///
    /// [`UrlPatternError::Type`] for an init with a base URL; [`UrlPatternError::Regex`] for
    /// an error of the provider.
    pub fn r#match<P: RegexProvider<Regex = R::Regex>>(
        &self,
        provider: &mut P,
        input: UrlPatternInput<'_>,
        base_url_string: Option<&[u8]>,
    ) -> Result<Option<UrlPatternResult>, UrlPatternError<P::Error>> {
        let [
            protocol,
            username,
            password,
            hostname,
            port,
            pathname,
            search,
            hash,
        ] = match input {
            // If input is a URLPatternInit then:
            UrlPatternInput::Init(init) => {
                // If baseURLString was given, throw a TypeError.
                if base_url_string.is_some() {
                    return Err(UrlPatternError::Type);
                }
                // Let applyResult be the result of process a URLPatternInit given input,
                // "url", and 8 empty strings; if this throws, return null.
                let Ok(apply_result) =
                    UrlPatternInit::process(init, ProcessType::Url, [Some(b"".as_slice()); 8])
                else {
                    return Ok(None);
                };
                // Every field exists (8 start values); ada asserts so, and that the hash does
                // not start with "#" (the `init` module docs).
                let UrlPatternInit {
                    protocol,
                    username,
                    password,
                    hostname,
                    port,
                    pathname,
                    search,
                    hash,
                    base_url: _,
                } = apply_result;
                let mut search = search.unwrap_or_default();
                if search.starts_with(b"?") {
                    search.remove(0);
                }
                [
                    protocol.unwrap_or_default(),
                    username.unwrap_or_default(),
                    password.unwrap_or_default(),
                    hostname.unwrap_or_default(),
                    port.unwrap_or_default(),
                    pathname.unwrap_or_default(),
                    search,
                    hash.unwrap_or_default(),
                ]
            }
            UrlPatternInput::String(text) => {
                // Let baseURL be null (not an empty URL); if baseURLString was given, parse it
                // (a failure: return null).
                let base_url = match base_url_string {
                    Some(base) => match crate::parse(base, None) {
                        Ok(url) => Some(url),
                        Err(_) => return Ok(None),
                    },
                    None => None,
                };
                // Set url to the result of parsing input given baseURL (a failure: null).
                let Ok(url) = crate::parse(text, base_url.as_ref()) else {
                    return Ok(None);
                };
                // The protocol without its ":" (not in the spec; ada as workerd); the search
                // and hash without their delimiters, when the URL has them.
                let protocol = url.get_protocol();
                let protocol = protocol
                    .get(..protocol.len().saturating_sub(1))
                    .unwrap_or_default();
                let mut search = Vec::new();
                if url.has_search() {
                    let view = url.get_search();
                    search = view.strip_prefix(b"?").unwrap_or(view).to_vec();
                }
                let mut hash = Vec::new();
                if url.has_hash() {
                    let view = url.get_hash();
                    hash = view.strip_prefix(b"#").unwrap_or(view).to_vec();
                }
                [
                    protocol.to_vec(),
                    url.get_username().to_vec(),
                    url.get_password().to_vec(),
                    url.get_hostname().to_vec(),
                    url.get_port().to_vec(),
                    url.get_pathname().to_vec(),
                    search,
                    hash,
                ]
            }
        };

        // fast_match skips the regex for EMPTY, EXACT_MATCH and FULL_WILDCARD.
        let regex = UrlPatternError::Regex;
        let Some(protocol_exec_result) = self
            .protocol_component
            .fast_match(provider, &protocol)
            .map_err(regex)?
        else {
            return Ok(None);
        };
        let Some(username_exec_result) = self
            .username_component
            .fast_match(provider, &username)
            .map_err(regex)?
        else {
            return Ok(None);
        };
        let Some(password_exec_result) = self
            .password_component
            .fast_match(provider, &password)
            .map_err(regex)?
        else {
            return Ok(None);
        };
        let Some(hostname_exec_result) = self
            .hostname_component
            .fast_match(provider, &hostname)
            .map_err(regex)?
        else {
            return Ok(None);
        };
        let Some(port_exec_result) = self
            .port_component
            .fast_match(provider, &port)
            .map_err(regex)?
        else {
            return Ok(None);
        };
        let Some(pathname_exec_result) = self
            .pathname_component
            .fast_match(provider, &pathname)
            .map_err(regex)?
        else {
            return Ok(None);
        };
        let Some(search_exec_result) = self
            .search_component
            .fast_match(provider, &search)
            .map_err(regex)?
        else {
            return Ok(None);
        };
        let Some(hash_exec_result) = self
            .hash_component
            .fast_match(provider, &hash)
            .map_err(regex)?
        else {
            return Ok(None);
        };

        // Set result["inputs"] to inputs: copies of the input and of the base URL string
        // (ada's store_inputs, url_pattern-inl.h:76-93).
        let mut inputs = vec![match input {
            UrlPatternInput::String(text) => UrlPatternResultInput::String(text.to_vec()),
            UrlPatternInput::Init(init) => UrlPatternResultInput::Init(init.clone()),
        }];
        if let Some(base) = base_url_string {
            inputs.push(UrlPatternResultInput::String(base.to_vec()));
        }
        Ok(Some(UrlPatternResult {
            inputs,
            protocol: self
                .protocol_component
                .create_component_match_result(protocol, protocol_exec_result),
            username: self
                .username_component
                .create_component_match_result(username, username_exec_result),
            password: self
                .password_component
                .create_component_match_result(password, password_exec_result),
            hostname: self
                .hostname_component
                .create_component_match_result(hostname, hostname_exec_result),
            port: self
                .port_component
                .create_component_match_result(port, port_exec_result),
            pathname: self
                .pathname_component
                .create_component_match_result(pathname, pathname_exec_result),
            search: self
                .search_component
                .create_component_match_result(search, search_exec_result),
            hash: self
                .hash_component
                .create_component_match_result(hash, hash_exec_result),
        }))
    }

    /// The protocol component's pattern string
    /// (<https://urlpattern.spec.whatwg.org/#dom-urlpattern-protocol>): ada `get_protocol`
    /// (`url_pattern-inl.h:182-187`).
    pub fn get_protocol(&self) -> &[u8] {
        &self.protocol_component.pattern
    }

    /// The username component's pattern string: ada `get_username`
    /// (`url_pattern-inl.h:188-193`).
    pub fn get_username(&self) -> &[u8] {
        &self.username_component.pattern
    }

    /// The password component's pattern string: ada `get_password`
    /// (`url_pattern-inl.h:194-199`).
    pub fn get_password(&self) -> &[u8] {
        &self.password_component.pattern
    }

    /// The hostname component's pattern string: ada `get_hostname`
    /// (`url_pattern-inl.h:200-205`).
    pub fn get_hostname(&self) -> &[u8] {
        &self.hostname_component.pattern
    }

    /// The port component's pattern string: ada `get_port` (`url_pattern-inl.h:206-211`).
    pub fn get_port(&self) -> &[u8] {
        &self.port_component.pattern
    }

    /// The pathname component's pattern string: ada `get_pathname`
    /// (`url_pattern-inl.h:212-217`).
    pub fn get_pathname(&self) -> &[u8] {
        &self.pathname_component.pattern
    }

    /// The search component's pattern string: ada `get_search`
    /// (`url_pattern-inl.h:218-223`).
    pub fn get_search(&self) -> &[u8] {
        &self.search_component.pattern
    }

    /// The hash component's pattern string: ada `get_hash` (`url_pattern-inl.h:224-229`).
    pub fn get_hash(&self) -> &[u8] {
        &self.hash_component.pattern
    }

    /// The ignore case option the pattern was made with (false when no options were given):
    /// ada `ignore_case` (`url_pattern-inl.h:230-233`).
    pub fn ignore_case(&self) -> bool {
        self.ignore_case
    }

    /// The 8 components in the URL order, for the goldens of `tests/support/pattern_compile.rs`
    /// (ada's components are public members; here they are private).
    #[cfg(test)]
    pub(crate) fn components(&self) -> [&UrlPatternComponent<R::Regex>; 8] {
        [
            &self.protocol_component,
            &self.username_component,
            &self.password_component,
            &self.hostname_component,
            &self.port_component,
            &self.pathname_component,
            &self.search_component,
            &self.hash_component,
        ]
    }

    /// Whether a component has a regexp group
    /// (<https://urlpattern.spec.whatwg.org/#url-pattern-has-regexp-groups>): ada
    /// `has_regexp_groups` (`url_pattern-inl.h:234-245`).
    pub fn has_regexp_groups(&self) -> bool {
        self.protocol_component.has_regexp_groups
            || self.username_component.has_regexp_groups
            || self.password_component.has_regexp_groups
            || self.hostname_component.has_regexp_groups
            || self.port_component.has_regexp_groups
            || self.pathname_component.has_regexp_groups
            || self.search_component.has_regexp_groups
            || self.hash_component.has_regexp_groups
    }
}

#[cfg(test)]
#[allow(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a failed check panics"
)]
mod tests {
    use super::regex::test_providers::{Recorder, Throwing};
    use super::*;

    type P = UrlPattern<Recorder>;
    type Error = UrlPatternError<&'static str>;

    /// The pattern of a string, with no base and no options.
    fn from_string(provider: &mut Recorder, input: &str) -> Result<P, Error> {
        UrlPattern::new(
            provider,
            UrlPatternInput::String(input.as_bytes()),
            None,
            None,
        )
    }

    /// The init of `(member, value)` pairs.
    fn init(pairs: &[(&str, &str)]) -> UrlPatternInit {
        let mut init = UrlPatternInit::default();
        for (name, value) in pairs {
            let value = Some(value.as_bytes().to_vec());
            match *name {
                "protocol" => init.protocol = value,
                "username" => init.username = value,
                "password" => init.password = value,
                "hostname" => init.hostname = value,
                "port" => init.port = value,
                "pathname" => init.pathname = value,
                "search" => init.search = value,
                "hash" => init.hash = value,
                "baseURL" => init.base_url = value,
                _ => panic!("no member {name}"),
            }
        }
        init
    }

    /// The pattern of an init, with no base and no options.
    fn from_init(provider: &mut Recorder, pairs: &[(&str, &str)]) -> Result<P, Error> {
        UrlPattern::new(provider, UrlPatternInput::Init(&init(pairs)), None, None)
    }

    fn text(bytes: &[u8]) -> &str {
        std::str::from_utf8(bytes).unwrap()
    }

    fn string_input(s: &str) -> UrlPatternInput<'_> {
        UrlPatternInput::String(s.as_bytes())
    }

    fn wildcard_groups(input: &str) -> Vec<(Vec<u8>, Option<Vec<u8>>)> {
        vec![(b"0".to_vec(), Some(input.as_bytes().to_vec()))]
    }

    /// ada `basic_tests` (`wpt_urlpattern_tests.cpp:460-475`).
    #[test]
    fn basic_tests() {
        let url = from_init(&mut Recorder::default(), &[("pathname", "/books")]).unwrap();
        for getter in [
            url.get_protocol(),
            url.get_hostname(),
            url.get_username(),
            url.get_password(),
            url.get_port(),
            url.get_search(),
            url.get_hash(),
        ] {
            assert_eq!(getter, b"*");
        }
        assert_eq!(url.get_pathname(), b"/books");
        assert!(!url.has_regexp_groups());
    }

    /// ada `test_std_out_of_range` (`:89-96`), `test_regex_difference` (`:257-285`),
    /// `wildcard_empty_string_capture` (`:291-356`) and `wildcard_nonempty_string_capture`
    /// (`:359-383`): the FULL_WILDCARD components capture their input, even empty, and the
    /// EXACT_MATCH pathname gives no group; none asks the provider.
    #[test]
    fn wildcard_captures() {
        let mut provider = Recorder::default();
        let base: &[u8] = b"http://example.com";
        let u = UrlPattern::new(&mut provider, string_input("/foo"), Some(base), None).unwrap();
        assert_eq!(u.exec(&mut provider, string_input("?"), None), Ok(None));

        let pattern = init(&[("pathname", "/foo/bar")]);
        let u =
            UrlPattern::new(&mut provider, UrlPatternInput::Init(&pattern), None, None).unwrap();
        let m = u
            .exec(&mut provider, UrlPatternInput::Init(&pattern), None)
            .unwrap()
            .unwrap();
        for c in [
            &m.protocol,
            &m.username,
            &m.password,
            &m.hostname,
            &m.port,
            &m.search,
            &m.hash,
        ] {
            assert_eq!(c.input, b"");
            assert_eq!(c.groups, wildcard_groups(""));
        }
        assert_eq!(m.pathname.input, b"/foo/bar");
        assert!(m.pathname.groups.is_empty());
        assert_eq!(m.inputs, [UrlPatternResultInput::Init(pattern.clone())]);

        let m = u
            .exec(
                &mut provider,
                string_input("https://example.com/foo/bar"),
                None,
            )
            .unwrap()
            .unwrap();
        assert_eq!(m.protocol.input, b"https");
        assert_eq!(m.protocol.groups, wildcard_groups("https"));
        assert_eq!(m.hostname.input, b"example.com");
        assert_eq!(m.hostname.groups, wildcard_groups("example.com"));
        assert!(provider.created.is_empty() && provider.asked.is_empty());
        assert!(provider.searched.is_empty());
    }

    /// ada `nested_parens_patterns_rejected` (`:230-255`).
    #[test]
    fn nested_parens_patterns_rejected() {
        for pathname in ["/:id((.))", "/((.))", "/:id(a(b)c)"] {
            let got = from_init(&mut Recorder::default(), &[("pathname", pathname)]);
            assert_eq!(got.err(), Some(UrlPatternError::Type), "{pathname}");
        }
    }

    /// ada `hostname_ipv4_and_idna_canonicalization` (`:481-530`).
    #[test]
    fn hostname_ipv4_and_idna_canonicalization() {
        let mut provider = Recorder::default();
        let url = from_init(&mut provider, &[("hostname", "0")]).unwrap();
        assert_eq!(url.get_hostname(), b"0.0.0.0");
        let input = init(&[("hostname", "0.0.0.0")]);
        assert_eq!(
            url.test(&mut provider, UrlPatternInput::Init(&input), None),
            Ok(true)
        );
        for (hostname, want) in [
            ("0x7f.1", "127.0.0.1"),
            ("xn--a", "xn--a"),
            ("XN--A", "xn--a"),
            ("example.com", "example.com"),
        ] {
            let url = from_init(&mut provider, &[("hostname", hostname)]).unwrap();
            assert_eq!(text(url.get_hostname()), want);
        }
    }

    /// ada `port_leading_zeros_canonicalization` (`:532-557`) and
    /// `file_zero_port_not_dropped_as_default` (`:559-584`, ada #1215).
    #[test]
    fn ports() {
        let mut provider = Recorder::default();
        for (port, want) in [
            ("80", "80"),
            ("0080", "80"),
            ("065535", "65535"),
            ("0000001", "1"),
            ("0000000000000", "0"),
            ("0", "0"),
        ] {
            let url = from_init(&mut provider, &[("port", port)]).unwrap();
            assert_eq!(text(url.get_port()), want, "{port}");
        }
        assert!(from_init(&mut provider, &[("port", "065536")]).is_err());
        for (protocol, port, want) in [
            ("file", "0", "0"),
            ("file", "80", "80"),
            ("http", "0", "0"),
            ("http", "80", ""),
            ("https", "443", ""),
            ("ftp", "21", ""),
        ] {
            let url = from_init(&mut provider, &[("protocol", protocol), ("port", port)]).unwrap();
            assert_eq!(text(url.get_port()), want, "{protocol}:{port}");
        }
        let url = from_string(&mut provider, "file://example.com:0/").unwrap();
        assert_eq!(url.get_port(), b"0");
    }

    /// ada `search_and_hash_keep_leading_delimiter` (`:586-628`) and
    /// `pathname_encodes_query_and_fragment_delimiters` (`:630-664`, the pattern part; the
    /// canonicalizer parts are in `canonicalize.rs`).
    #[test]
    fn escaped_delimiters() {
        let mut provider = Recorder::default();
        for (member, value, yes, no) in [
            (
                "search",
                "\\?x",
                "https://example.com/??x",
                "https://example.com/?x",
            ),
            (
                "hash",
                "\\#h",
                "https://example.com/##h",
                "https://example.com/#h",
            ),
            (
                "pathname",
                "/a\\?b",
                "https://example.com/a%3Fb",
                "https://example.com/a",
            ),
        ] {
            let url = from_init(&mut provider, &[(member, value)]).unwrap();
            assert_eq!(
                url.test(&mut provider, string_input(yes), None),
                Ok(true),
                "{yes}"
            );
            assert_eq!(
                url.test(&mut provider, string_input(no), None),
                Ok(false),
                "{no}"
            );
        }
        let url = from_init(&mut provider, &[("pathname", "/a\\?b")]).unwrap();
        assert_eq!(url.get_pathname(), b"/a%3Fb");
        assert!(provider.created.is_empty());
    }

    /// ada `grouped_part_keeps_braces_without_prefix_option` (`:666-710`) and
    /// `grouped_part_keeps_braces_with_longer_prefix` (`:712-756`, ada #1329): the pattern
    /// strings and their round trip. The match results need a regex engine: phase U6c.
    #[test]
    fn grouped_parts() {
        let mut provider = Recorder::default();
        let url = from_init(&mut provider, &[("hostname", "{-:e}?.example.com")]).unwrap();
        assert_eq!(url.get_hostname(), b"{-:e}?.example.com");
        let url = from_init(&mut provider, &[("search", "{a:x}?")]).unwrap();
        assert_eq!(url.get_search(), b"{a:x}?");
        let again = from_init(&mut provider, &[("search", text(url.get_search()))]).unwrap();
        assert_eq!(again.get_search(), url.get_search());
        let url = from_init(&mut provider, &[("pathname", "/a{/:b}?")]).unwrap();
        assert_eq!(url.get_pathname(), b"/a/:b?");
        for pattern in ["{/9*}", "/a{/9*}?", "/a{/ab:id}?"] {
            let url = from_init(&mut provider, &[("pathname", pattern)]).unwrap();
            assert_eq!(text(url.get_pathname()), pattern);
            let again =
                from_init(&mut provider, &[("pathname", text(url.get_pathname()))]).unwrap();
            assert_eq!(again.get_pathname(), url.get_pathname());
        }
    }

    /// ada `constructor_string_unterminated_group` (`:758-776`), in full now that the
    /// constructor runs (U6a had the parser part).
    #[test]
    fn constructor_string_unterminated_group() {
        let mut provider = Recorder::default();
        for input in [
            "https://example.com/a{",
            "https://example.com/{",
            "https://example.com{",
            "https://example.com:80/a{",
            "https://example.com/a?q{",
            "https://example.com/a#f{",
        ] {
            assert_eq!(
                from_string(&mut provider, input).err(),
                Some(UrlPatternError::Type),
                "{input}"
            );
        }
        let url = from_string(&mut provider, "https://example.com/a{b}").unwrap();
        assert_eq!(url.get_hostname(), b"example.com");
        assert_eq!(url.get_pathname(), b"/ab");
    }

    /// ada `protocol_bare_colon_is_rejected` (`:778-785`, ada #1283),
    /// `opaque_pathname_keeps_leading_slashes` (`:787-797`) and
    /// `search_uses_special_query_percent_encode_set` (`:799-812`, ada #1351).
    #[test]
    fn k7_canonicalize_cases() {
        let mut provider = Recorder::default();
        for protocol in ["\\:", "\\:?"] {
            assert!(
                from_init(&mut provider, &[("protocol", protocol)]).is_err(),
                "{protocol}"
            );
        }
        for pathname in ["//x/y", "//x/../y"] {
            let p = from_init(
                &mut provider,
                &[("protocol", "foo"), ("pathname", pathname)],
            )
            .unwrap();
            assert_eq!(text(p.get_pathname()), pathname);
        }
        let p = from_init(&mut provider, &[("search", "q='x'")]).unwrap();
        assert_eq!(p.get_search(), b"q=%27x%27");
        assert_eq!(
            p.test(&mut provider, string_input("https://h/?q='x'"), None),
            Ok(true)
        );
    }

    /// ada `file_protocol_matches_special_scheme` (`:814-838`): `file` is special, so the
    /// pathname gets the pathname options (a segment wildcard stops at `/`: the regex source
    /// shows it) and an absent pathname is `/`. The match results need a regex engine: U6c.
    #[test]
    fn file_protocol_matches_special_scheme() {
        for input in ["file://host/:x", "{file}://host/:x"] {
            let mut provider = Recorder::default();
            let url = from_string(&mut provider, input).unwrap();
            assert_eq!(url.get_protocol(), b"file");
            assert_eq!(
                provider.created,
                [("^(?:\\/([^\\/]+?))$".to_string(), false)],
                "{input}"
            );
        }
        let url = from_string(&mut Recorder::default(), "file://host?q").unwrap();
        assert_eq!(url.get_pathname(), b"/");
    }

    /// ada `exec_owns_temporary_string_input`, `match_owns_temporary_string_input`,
    /// `exec_owns_temporary_base_url`, `match_owns_temporary_base_url` and
    /// `exec_owns_short_input_with_base_url` (`:857-983`): the result owns copies of the input
    /// and of the base URL string, which outlive them.
    #[test]
    fn results_own_their_inputs() {
        let mut provider = Recorder::default();
        let route = from_init(
            &mut provider,
            &[
                ("protocol", "https"),
                ("hostname", "example.com"),
                ("pathname", "*"),
            ],
        )
        .unwrap();
        let expected = format!("https://example.com/{}", "a".repeat(100));
        let result = {
            let temporary = expected.clone();
            route.exec(&mut provider, string_input(&temporary), None)
        };
        let result = result.unwrap().unwrap();
        assert_eq!(
            result.inputs,
            [UrlPatternResultInput::String(expected.clone().into_bytes())]
        );
        let copied = result.clone();
        assert_eq!(copied, result);
        let matched = route
            .r#match(&mut provider, string_input(&expected), None)
            .unwrap()
            .unwrap();
        assert_eq!(matched, result);

        let input = format!("/foo/{}", "b".repeat(100));
        let mut provider = Recorder {
            matches: vec![input.clone()],
            ..Recorder::default()
        };
        let route = from_init(
            &mut provider,
            &[
                ("protocol", "https"),
                ("hostname", "example.com"),
                ("pathname", "/foo/*"),
            ],
        )
        .unwrap();
        let base = format!("https://example.com/{}", "c".repeat(80));
        let owned = {
            let base = base.clone();
            let input = input.clone();
            route
                .exec(&mut provider, string_input(&input), Some(base.as_bytes()))
                .unwrap()
                .unwrap()
        };
        assert_eq!(
            owned.inputs,
            [
                UrlPatternResultInput::String(input.into_bytes()),
                UrlPatternResultInput::String(base.into_bytes())
            ]
        );

        let mut provider = Recorder::default();
        let route = from_init(&mut provider, &[("pathname", "/foo/bar")]).unwrap();
        let base: &[u8] = b"https://example.com";
        let result = route
            .exec(&mut provider, string_input("./foo/bar"), Some(base))
            .unwrap()
            .unwrap();
        assert_eq!(
            result.inputs,
            [
                UrlPatternResultInput::String(b"./foo/bar".to_vec()),
                UrlPatternResultInput::String(base.to_vec())
            ]
        );
    }

    /// ada `has_regexp_groups` (`:985-1037`): a property of the part lists, so no regex
    /// engine is needed.
    #[test]
    fn has_regexp_groups() {
        let mut provider = Recorder::default();
        let fields = [
            "protocol", "username", "password", "hostname", "port", "pathname", "search", "hash",
        ];
        for field in fields {
            for (value, want) in [
                ("*", false),
                (":foo", false),
                (":foo?", false),
                (":foo(hi)", true),
                ("(hi)", true),
            ] {
                let p = from_init(&mut provider, &[(field, value)]).unwrap();
                assert_eq!(p.has_regexp_groups(), want, "{field} {value}");
            }
            if field != "protocol" && field != "port" {
                for (value, want) in [("a-{:hello}-z-*-a", false), ("a-(hi)-z-(lo)-a", true)] {
                    let p = from_init(&mut provider, &[(field, value)]).unwrap();
                    assert_eq!(p.has_regexp_groups(), want, "{field} {value}");
                }
            }
        }
        for (pathname, want) in [
            ("/a/:foo/:baz?/b/*", false),
            ("/a/:foo/:baz([a-z]+)?/b/*", true),
        ] {
            let p = from_init(&mut provider, &[("pathname", pathname)]).unwrap();
            assert_eq!(p.has_regexp_groups(), want, "{pathname}");
        }
    }

    /// ada `throwing_regex_provider_fast_test_propagates_exception` (`:1642-1673`, ada
    /// #1297, #1309), the pattern part: the provider's errors pass out of `test`, `exec` and
    /// `match` as they are. (The `url_pattern_list` part is not ported: R38 D-2.)
    #[test]
    fn throwing_provider_errors_pass_through() {
        let mut provider = Throwing;
        let pattern = init(&[("pathname", "/foo/(bar)")]);
        let p =
            UrlPattern::new(&mut provider, UrlPatternInput::Init(&pattern), None, None).unwrap();
        let input = init(&[("pathname", "/foo/bar")]);
        assert_eq!(
            p.test(&mut provider, UrlPatternInput::Init(&input), None),
            Err(UrlPatternError::Regex("custom regex match exception"))
        );
        assert_eq!(
            p.exec(&mut provider, UrlPatternInput::Init(&input), None),
            Err(UrlPatternError::Regex("custom regex search exception"))
        );
        assert_eq!(
            p.r#match(&mut provider, UrlPatternInput::Init(&input), None),
            Err(UrlPatternError::Regex("custom regex search exception"))
        );
        // The special scheme tests of the constructor ask the provider too (a REGEXP
        // protocol), so its error passes out of the constructor.
        let got = UrlPattern::new(&mut provider, string_input("(a|b)://x"), None, None);
        assert_eq!(
            got.err(),
            Some(UrlPatternError::Regex("custom regex match exception"))
        );
        let protocol = init(&[("protocol", "(a|b)")]);
        let got = UrlPattern::new(&mut provider, UrlPatternInput::Init(&protocol), None, None);
        assert_eq!(
            got.err(),
            Some(UrlPatternError::Regex("custom regex match exception"))
        );
    }

    /// ada `special_scheme_pathname_converts_backslash` (`:1675-1714`, ada #1313).
    #[test]
    fn special_scheme_pathname_converts_backslash() {
        let mut provider = Recorder::default();
        for (protocol, pathname, want, url) in [
            ("https", "/a\\\\b", "/a/b", "https://h/a/b"),
            ("ftp", "/a\\\\b", "/a/b", "ftp://h/a/b"),
            ("https", "/a/..\\\\b", "/b", "https://h/b"),
            ("https", "/a/../b", "/b", "https://h/b"),
        ] {
            let p = from_init(
                &mut provider,
                &[
                    ("protocol", protocol),
                    ("hostname", "h"),
                    ("pathname", pathname),
                ],
            )
            .unwrap();
            assert_eq!(text(p.get_pathname()), want, "{pathname}");
            assert_eq!(
                p.test(&mut provider, string_input(url), None),
                Ok(true),
                "{url}"
            );
        }
    }

    /// ada `string_input_without_base_must_parse_alone` (`:1716-1760`, ada #1312; its first
    /// pathname with "user" for ada's plural, as U6a: the repo text avoids the form of a
    /// local home path): a relative string with no base is not a URL. With the base the
    /// input reaches the provider (its answer is the engine's: phase U6c).
    #[test]
    fn string_input_without_base_must_parse_alone() {
        let mut provider = Recorder::default();
        for (pathname, input) in [("/user/:id", "/user/1"), ("/admin/*", "/admin/x")] {
            let p = from_init(&mut provider, &[("pathname", pathname)]).unwrap();
            assert_eq!(p.test(&mut provider, string_input(input), None), Ok(false));
            assert_eq!(p.exec(&mut provider, string_input(input), None), Ok(None));
        }
        let star = from_string(&mut provider, "*://*").unwrap();
        assert_eq!(
            star.test(&mut provider, string_input("not a url"), None),
            Ok(false)
        );
        assert_eq!(
            star.exec(&mut provider, string_input("not a url"), None),
            Ok(None)
        );
        assert!(provider.asked.is_empty() && provider.searched.is_empty());
        let p = from_init(&mut provider, &[("pathname", "/user/:id")]).unwrap();
        let base: &[u8] = b"https://example.com";
        let _ = p.test(&mut provider, string_input("/user/1"), Some(base));
        assert_eq!(
            provider.asked,
            [("/user/1".to_string(), provider.created.len() - 1)]
        );
    }

    /// `parse_url_pattern_impl` (`parser-inl.h:20-277`): the type errors, the options and
    /// the recorded `ignore_case`, the hostname IPv6 rule, and the regex count (R38 section 7,
    /// decision 2: 0 to 9, the protocol test's own regex dropped).
    #[test]
    fn the_constructor() {
        let mut provider = Recorder::default();
        // A string with no protocol needs a base URL; an init takes none.
        assert_eq!(
            from_string(&mut provider, "/foo").err(),
            Some(UrlPatternError::Type)
        );
        let base: &[u8] = b"https://example.com";
        let p = UrlPattern::new(&mut provider, string_input("/foo"), Some(base), None).unwrap();
        assert_eq!(p.get_protocol(), b"https");
        assert_eq!(p.get_hostname(), b"example.com");
        let i = init(&[("pathname", "/x")]);
        let got = UrlPattern::new(&mut provider, UrlPatternInput::Init(&i), Some(base), None);
        assert_eq!(got.err(), Some(UrlPatternError::Type));
        // A base URL in the init that does not parse.
        assert!(from_init(&mut provider, &[("baseURL", "not a url")]).is_err());
        // An empty init: 8 FULL_WILDCARD components, no regex.
        let p = from_init(&mut provider, &[]).unwrap();
        assert!(!p.ignore_case() && !p.has_regexp_groups());
        // ignore_case: recorded only when options are given; it makes fixed text of the
        // pathname, search and hash a regex with the flag (the other 5 are as without).
        let mut provider = Recorder::default();
        let options = UrlPatternOptions { ignore_case: true };
        let p = UrlPattern::new(
            &mut provider,
            string_input("https://example.com/a?b#c"),
            None,
            Some(&options),
        )
        .unwrap();
        assert!(p.ignore_case());
        assert_eq!(
            provider.created,
            [
                ("^\\/a$".to_string(), true),
                ("^b$".to_string(), true),
                ("^c$".to_string(), true)
            ]
        );
        let off = UrlPatternOptions { ignore_case: false };
        let p =
            UrlPattern::new(&mut provider, string_input("https://x"), None, Some(&off)).unwrap();
        assert!(!p.ignore_case());
        // An IPv6 hostname pattern: canonicalize an IPv6 hostname, lowercased.
        let p = from_init(&mut provider, &[("hostname", "[\\:\\:AB]")]).unwrap();
        assert_eq!(p.get_hostname(), b"[\\:\\:ab]");
        // 9 regexes: the protocol test of the constructor string, then the 8 components.
        let mut provider = Recorder::default();
        let p = from_string(&mut provider, "(a)://(b):(c)@(d):(1)/(e)x?(f)#(g)").unwrap();
        assert_eq!(provider.created.len(), 9);
        assert_eq!(provider.created[0], provider.created[1]);
        assert!(p.has_regexp_groups());
        // The protocol test asks the provider about the 6 special schemes twice (once for
        // the constructor string parser, once for the pathname options), up to a match.
        assert_eq!(provider.asked.len(), 12);
        // A refused regex is the type error.
        let mut provider = Recorder {
            refuse: Some("x".into()),
            ..Recorder::default()
        };
        assert!(from_init(&mut provider, &[("pathname", "/(x)")]).is_err());
    }

    /// `test` and `match` on inits (`url_pattern-inl.h:415-757`): a base URL string with an
    /// init is the type error; a process failure is false and null; the `?` of a search is
    /// cut once by the process step and once more by `test` and `match`.
    #[test]
    fn init_inputs() {
        let mut provider = Recorder::default();
        let p = from_init(&mut provider, &[("search", "x")]).unwrap();
        let base: &[u8] = b"https://example.com";
        let i = init(&[("search", "??x")]);
        assert_eq!(
            p.test(&mut provider, UrlPatternInput::Init(&i), Some(base)),
            Err(Error::Type)
        );
        assert_eq!(
            p.exec(&mut provider, UrlPatternInput::Init(&i), Some(base)),
            Err(Error::Type)
        );
        assert_eq!(
            p.test(&mut provider, UrlPatternInput::Init(&i), None),
            Ok(true)
        );
        let m = p
            .exec(&mut provider, UrlPatternInput::Init(&i), None)
            .unwrap()
            .unwrap();
        assert_eq!(m.search.input, b"x");
        let bad = init(&[("hostname", "a b")]);
        assert_eq!(
            p.test(&mut provider, UrlPatternInput::Init(&bad), None),
            Ok(false)
        );
        assert_eq!(
            p.exec(&mut provider, UrlPatternInput::Init(&bad), None),
            Ok(None)
        );
        // A hash "##x": one "#" cut (ada asserts here; the port does not).
        let p = from_init(&mut provider, &[("hash", "\\#x")]).unwrap();
        let i = init(&[("hash", "##x")]);
        assert_eq!(
            p.test(&mut provider, UrlPatternInput::Init(&i), None),
            Ok(true)
        );
        // test_components: the 8 inputs in order, up to the first false.
        let p = from_init(&mut provider, &[("protocol", "https"), ("pathname", "/a")]).unwrap();
        assert_eq!(
            p.test_components(
                &mut provider,
                [b"https", b"", b"", b"h", b"", b"/a", b"", b""]
            ),
            Ok(true)
        );
        assert_eq!(
            p.test_components(
                &mut provider,
                [b"http", b"", b"", b"h", b"", b"/a", b"", b""]
            ),
            Ok(false)
        );
        assert!(format!("{p:?}").contains("pathname: \"/a\""));
    }

    /// `with_provider` keeps the handles: a pattern made by one provider type runs its exec,
    /// test and match with another of the same regex type (the form of `ep9_rt`, phase U6c),
    /// and the handles it passes are the ones the first provider made.
    #[test]
    fn a_pattern_moves_to_a_provider_of_the_same_handles() {
        /// A second provider of `usize` handles: it records the handles it gets and matches
        /// every input with one empty capture group.
        #[derive(Default)]
        struct Second {
            used: Vec<usize>,
        }
        impl RegexProvider for Second {
            type Regex = usize;
            type Error = ();
            fn create(&mut self, _: &str, _: bool) -> Result<Option<usize>, ()> {
                Ok(None)
            }
            fn search(&mut self, _: &str, re: &usize) -> Result<Option<Vec<Option<String>>>, ()> {
                self.used.push(*re);
                Ok(Some(vec![Some(String::new())]))
            }
            fn is_match(&mut self, _: &str, re: &usize) -> Result<bool, ()> {
                self.used.push(*re);
                Ok(true)
            }
        }
        let mut recorder = Recorder::default();
        let p = from_init(&mut recorder, &[("pathname", "/(a)"), ("search", "(b)")]).unwrap();
        assert_eq!(recorder.created.len(), 2);
        let p: UrlPattern<Second> = p.with_provider();
        assert_eq!(p.get_pathname(), b"/(a)");
        let mut second = Second::default();
        let input = init(&[("pathname", "/a"), ("search", "b")]);
        assert_eq!(
            p.test(&mut second, UrlPatternInput::Init(&input), None),
            Ok(true)
        );
        let m = p
            .exec(&mut second, UrlPatternInput::Init(&input), None)
            .unwrap()
            .unwrap();
        assert_eq!(m.pathname.groups, vec![(b"0".to_vec(), Some(Vec::new()))]);
        assert_eq!(second.used, vec![0, 1, 0, 1]);
        // And back: the same pattern strings and handles.
        let p: UrlPattern<Recorder> = p.with_provider();
        assert_eq!(p.get_search(), b"(b)");
        assert_eq!(
            p.test(&mut recorder, UrlPatternInput::Init(&input), None),
            Ok(false)
        );
        assert_eq!(recorder.asked, vec![("/a".to_string(), 0)]);
    }

    /// The 3 statics of ada (`url_pattern.h:135-148`) and their getters
    /// (`url_pattern-inl.h:250-264`).
    #[test]
    fn the_three_option_sets() {
        type O = UrlPatternCompileComponentOptions;
        for (options, delimiter, prefix) in [
            (O::DEFAULT, &b""[..], &b""[..]),
            (O::HOSTNAME, b".", b""),
            (O::PATHNAME, b"/", b"/"),
        ] {
            assert_eq!(options.get_delimiter(), delimiter);
            assert_eq!(options.get_prefix(), prefix);
            assert!(!options.ignore_case);
        }
    }
}
