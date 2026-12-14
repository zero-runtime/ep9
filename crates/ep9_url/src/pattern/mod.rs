// Ported for ep9 from ada-url include/ada/url_pattern-inl.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/url_pattern.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! URLPattern (<https://urlpattern.spec.whatwg.org/>): the port of ada's `url_pattern` (R38
//! section 7, block C). It is built in 3 phases (R38 section 12.1):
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
//!  U6b    component, canonicalize, regex, the URLPattern type here; init's
//!         process (src/url_pattern.cpp); parse_url_pattern_impl (parser-inl.h)
//!  U6c    the URLPattern global of ep9_rt (R38 section 8)
//! ```
//!
//! In U6a the module is the syntax layer only, crate-private: its callers (the component
//! compile and `parse_url_pattern_impl`) come in U6b, so outside the tests nothing calls it yet
//! (the `expect(dead_code)` on the module in `lib.rs`). The public API of R38 section 7 (the
//! `RegexProvider` trait and `UrlPattern<R>`) is U6b's.
//!
//! **Bytes, as ada.** ada's pattern strings are `std::string` / `std::string_view`, bytes that
//! must be UTF-8; the tokenizer decodes them itself (`tokenizer` module docs). The port keeps
//! bytes (`&[u8]` in, `Vec<u8>` out), the form of the URL parser's input.
//!
//! **The ledger.** The 6 result changes of ada's v4.1 cycle in the URLPattern code (class K7 of
//! the node difference ledger, R38 section 2.3) are written in `PORT.md`, "The K7 lines". None
//! of them is in the code of U6a.

pub(crate) mod init;
pub(crate) mod parser;
pub(crate) mod tokenizer;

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

#[cfg(test)]
mod tests {
    use super::*;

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
