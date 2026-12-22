// Ported for ep9 from ada-url include/ada/parser-inl.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/url_pattern_helpers-inl.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/url_pattern_helpers.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/url_pattern_helpers.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The 2 URLPattern parsers, on the token list of `tokenizer.rs`, and the constructor of a
//! URLPattern that runs them (`parse_url_pattern_impl`, ada `parser-inl.h`):
//!
//! ```text
//!  parse_pattern_string(pattern, options, encoding callback)       the pattern parser
//!    tokenize(strict) -> parts: fixed text (encoded), and groups   (spec "parse a pattern
//!    (:name, (regexp), *) with prefix, suffix and modifier          string")
//!  ConstructorStringParser::parse(string, special scheme test)     the constructor string
//!    tokenize(lenient) -> a state machine over the tokens          parser (spec "parse a
//!    (init, protocol, authority, username, password, hostname,      constructor string")
//!    port, pathname, search, hash, done) -> URLPatternInit
//!  parse_url_pattern_impl(provider, string or init, base, options)  the URLPattern
//!    the constructor string parser (a string), process "pattern",   constructor (spec
//!    "*" for each missing field, 8 component compiles                "create")
//! ```
//!
//! ada sources: `url_pattern_parser` (`url_pattern_helpers.h:72-114`, methods
//! `url_pattern_helpers-inl.h:498-713`), `parse_pattern_string` (`-inl.h:715-839`),
//! `constructor_string_parser` (`url_pattern_helpers.h:169-272`, methods `-inl.h:52-352`,
//! `873-1152`), and from `url_pattern_helpers.cpp` the 2 helpers the pattern parser needs:
//! `generate_segment_wildcard_regexp` (`:198-210`) and `escape_regexp_string`
//! (`:1015-1047`).
//!
//! **The special scheme test of the constructor string parser.** ada's
//! `compute_protocol_matches_special_scheme_flag` (`-inl.h:873-899`) compiles the protocol
//! component (`url_pattern_component::compile` with `canonicalize_protocol` and the default
//! options) and runs `protocol_component_matches_special_scheme` on it (`-inl.h:841-871`): the
//! regex provider is the only reason the parser is a template of it. Both are U6b's
//! (`component.rs`, `canonicalize.rs`). So the port's parser takes that step as an argument: a
//! function of the protocol string that gives the flag, or the compile's error (a type error,
//! or from v4.1.1 an error of the regex engine that passes through, ada #1309). U6b's
//! `parse_url_pattern_impl` passes the compile and the test (that protocol component is dropped
//! after the test, R38 section 7, decision 2); the U6a tests pass the answers of ada (the
//! goldens of `tests/support/pattern_syntax.rs`). The parser asks it once at most, with the
//! input up to the first protocol suffix (`:`).
//!
//! **No panic.** ada indexes `token_list[token_index]` directly in 4 places
//! (`is_search_prefix`, `is_group_open`, `is_group_close`, `make_component_string`) and
//! asserts the index is inside the list. It is: the main loop runs only while it is, and
//! `rewind` sets it to the component start, which a change of state sets inside the list (a
//! skip of 1 or 3 passes only tokens that are not the end token). The port reads those tokens
//! with `get_safe_token`, which gives the same token there. ada's `size_t` IPv6 bracket depth
//! wraps below 0 (a `]` before any `[`); the port keeps the wrap.

use std::borrow::Cow;
use std::collections::HashSet;

use super::canonicalize::{
    canonicalize_hash, canonicalize_hostname, canonicalize_ipv6_hostname,
    canonicalize_opaque_pathname, canonicalize_password, canonicalize_pathname, canonicalize_port,
    canonicalize_protocol, canonicalize_search, canonicalize_username, is_ipv6_address,
};
use super::component::{UrlPatternComponent, protocol_component_matches_special_scheme};
use super::init::{ProcessType, UrlPatternInit};
use super::regex::RegexProvider;
use super::tokenizer::{Token, TokenPolicy, TokenType, tokenize};
use super::{
    UrlPattern, UrlPatternCompileComponentOptions, UrlPatternError, UrlPatternInput,
    UrlPatternOptions, UrlPatternPart, UrlPatternPartModifier, UrlPatternPartType,
};
use crate::error::ParseError;
use crate::scheme;

/// The pattern parser (<https://urlpattern.spec.whatwg.org/#pattern-parser>): ada
/// `url_pattern_parser<F>` (`url_pattern_helpers.h:72-114`). `F` is the encoding callback,
/// ada's `url_pattern_encoding_callback` (`url_pattern_init.h:28-31`): a string in, the
/// encoded string or a type error out.
struct UrlPatternParser<'a, 'f, F> {
    /// The token list.
    tokens: Vec<Token<'a>>,
    /// The encoding callback.
    encoding_callback: &'f mut F,
    /// The options (for the segment wildcard regexp, which only a regexp token needs).
    options: &'f UrlPatternCompileComponentOptions,
    /// The part list.
    parts: Vec<UrlPatternPart>,
    /// The pending fixed value.
    pending_fixed_value: Vec<u8>,
    /// The index of the next token.
    index: usize,
    /// The next numeric name.
    next_numeric_name: usize,
    /// The names already taken by a part, for the "is a duplicate name" check of `add_part`
    /// (ada keeps a set so the check is O(1), ada #1290). Empty up to [`FEW_PARTS`] parts: the
    /// check reads the names of the parts then, with no hash and no copy of a name.
    seen_names: HashSet<Vec<u8>>,
}

/// The most parts whose names a duplicate check reads one by one.
const FEW_PARTS: usize = 16;

impl<'a, 'f, F> UrlPatternParser<'a, 'f, F>
where
    F: FnMut(&[u8]) -> Result<Vec<u8>, ParseError>,
{
    /// A parser with the encoding callback and the options of the segment wildcard regexp: ada's
    /// constructor (`url_pattern_helpers.h:75-78`), which takes the regexp.
    fn new(encoding_callback: &'f mut F, options: &'f UrlPatternCompileComponentOptions) -> Self {
        UrlPatternParser {
            tokens: Vec::new(),
            encoding_callback,
            options,
            parts: Vec::new(),
            pending_fixed_value: Vec::new(),
            index: 0,
            next_numeric_name: 0,
            seen_names: HashSet::new(),
        }
    }

    /// Whether a token is left: ada `can_continue` (`url_pattern_helpers.h:80`).
    fn can_continue(&self) -> bool {
        self.index < self.tokens.len()
    }

    /// The next token, consumed, when it has `token_type`
    /// (<https://urlpattern.spec.whatwg.org/#try-to-consume-a-token>): ada `try_consume_token`
    /// (`url_pattern_helpers-inl.h:526-540`). ada asserts the index is inside the list: the
    /// end token is consumed only by the last step of the loop, so it is; past the list the
    /// port gives `None`.
    fn try_consume_token(&mut self, token_type: TokenType) -> Option<Token<'a>> {
        let next_token = *self.tokens.get(self.index)?;
        if next_token.token_type != token_type {
            return None;
        }
        self.index += 1;
        Some(next_token)
    }

    /// An other-modifier or an asterisk token, consumed
    /// (<https://urlpattern.spec.whatwg.org/#try-to-consume-a-modifier-token>): ada
    /// `try_consume_modifier_token` (`url_pattern_helpers-inl.h:498-509`).
    fn try_consume_modifier_token(&mut self) -> Option<Token<'a>> {
        if let Some(token) = self.try_consume_token(TokenType::OtherModifier) {
            return Some(token);
        }
        self.try_consume_token(TokenType::Asterisk)
    }

    /// A regexp token, or with no name token an asterisk token, consumed
    /// (<https://urlpattern.spec.whatwg.org/#try-to-consume-a-regexp-or-wildcard-token>): ada
    /// `try_consume_regexp_or_wildcard_token` (`url_pattern_helpers-inl.h:511-524`).
    fn try_consume_regexp_or_wildcard_token(
        &mut self,
        name_token: Option<Token<'a>>,
    ) -> Option<Token<'a>> {
        let token = self.try_consume_token(TokenType::Regexp);
        if name_token.is_none() && token.is_none() {
            return self.try_consume_token(TokenType::Asterisk);
        }
        token
    }

    /// The values of the char and escaped-char tokens from here, consumed
    /// (<https://urlpattern.spec.whatwg.org/#consume-text>): ada `consume_text`
    /// (`url_pattern_helpers-inl.h:542-561`).
    fn consume_text(&mut self) -> Vec<u8> {
        let mut result = Vec::new();
        loop {
            let token = match self.try_consume_token(TokenType::Char) {
                Some(token) => token,
                None => match self.try_consume_token(TokenType::EscapedChar) {
                    Some(token) => token,
                    None => break,
                },
            };
            result.extend_from_slice(token.value);
        }
        result
    }

    /// Whether a token of `token_type` was consumed
    /// (<https://urlpattern.spec.whatwg.org/#consume-a-required-token>): ada
    /// `consume_required_token` (`url_pattern_helpers-inl.h:563-570`); the caller fails when
    /// it was not.
    fn consume_required_token(&mut self, token_type: TokenType) -> bool {
        self.try_consume_token(token_type).is_some()
    }

    /// A fixed-text part of the encoded pending fixed value, when it is not empty
    /// (<https://urlpattern.spec.whatwg.org/#maybe-add-a-part-from-the-pending-fixed-value>):
    /// ada `maybe_add_part_from_the_pending_fixed_value` (`url_pattern_helpers-inl.h:572-596`).
    fn maybe_add_part_from_the_pending_fixed_value(&mut self) -> Result<(), ParseError> {
        if self.pending_fixed_value.is_empty() {
            return Ok(());
        }
        let encoded_value = (self.encoding_callback)(&self.pending_fixed_value)?;
        self.pending_fixed_value.clear();
        self.parts.push(UrlPatternPart {
            part_type: UrlPatternPartType::FixedText,
            value: encoded_value,
            modifier: UrlPatternPartModifier::None,
            name: Vec::new(),
            prefix: Vec::new(),
            suffix: Vec::new(),
        });
        Ok(())
    }

    /// Whether a part has the name (<https://urlpattern.spec.whatwg.org/#is-a-duplicate-name>).
    /// With many parts the name is taken from here on: ada's `seen_names` (`url_pattern_helpers.h:113`).
    fn is_duplicate_name(&mut self, name: &[u8]) -> bool {
        if name.is_empty() {
            return false;
        }
        if self.parts.len() < FEW_PARTS {
            return self.parts.iter().any(|part| part.name == name);
        }
        if self.seen_names.is_empty() {
            self.seen_names = self.parts.iter().map(|part| part.name.clone()).collect();
        }
        !self.seen_names.insert(name.to_vec())
    }

    /// Adds a part of the prefix, name, regexp or wildcard, suffix and modifier
    /// (<https://urlpattern.spec.whatwg.org/#add-a-part>): ada `add_part`
    /// (`url_pattern_helpers-inl.h:598-713`).
    fn add_part(
        &mut self,
        prefix: &[u8],
        name_token: Option<Token<'a>>,
        regexp_or_wildcard_token: Option<Token<'a>>,
        suffix: &[u8],
        modifier_token: Option<Token<'a>>,
    ) -> Result<(), ParseError> {
        // Let modifier be "none"; "?", "*" and "+" set it.
        let mut modifier = UrlPatternPartModifier::None;
        if let Some(modifier_token) = modifier_token {
            if modifier_token.value == b"?" {
                modifier = UrlPatternPartModifier::Optional;
            } else if modifier_token.value == b"*" {
                modifier = UrlPatternPartModifier::ZeroOrMore;
            } else if modifier_token.value == b"+" {
                modifier = UrlPatternPartModifier::OneOrMore;
            }
        }
        // If name token is null and regexp or wildcard token is null and modifier is "none":
        // append prefix to the pending fixed value.
        if name_token.is_none()
            && regexp_or_wildcard_token.is_none()
            && modifier == UrlPatternPartModifier::None
        {
            self.pending_fixed_value.extend_from_slice(prefix);
            return Ok(());
        }
        self.maybe_add_part_from_the_pending_fixed_value()?;
        // If name token is null and regexp or wildcard token is null: a fixed-text part of the
        // encoded prefix with the modifier (none when the prefix is empty).
        if name_token.is_none() && regexp_or_wildcard_token.is_none() {
            // Assert: suffix is the empty string (the caller's second consume text found no
            // char token after the first one).
            debug_assert!(suffix.is_empty());
            if prefix.is_empty() {
                return Ok(());
            }
            let encoded_value = (self.encoding_callback)(prefix)?;
            self.parts.push(UrlPatternPart {
                part_type: UrlPatternPartType::FixedText,
                value: encoded_value,
                modifier,
                name: Vec::new(),
                prefix: Vec::new(),
                suffix: Vec::new(),
            });
            return Ok(());
        }
        // The regexp value: the segment wildcard regexp, the full wildcard regexp value ".*",
        // or the regexp token's value. Let type be "regexp"; the 2 wildcard values make the 2
        // wildcard types, with an empty value.
        let (part_type, regexp_value) = match regexp_or_wildcard_token {
            None => (UrlPatternPartType::SegmentWildcard, Vec::new()),
            Some(token) if token.token_type == TokenType::Asterisk || token.value == b".*" => {
                (UrlPatternPartType::FullWildcard, Vec::new())
            }
            Some(token) if token.value == generate_segment_wildcard_regexp(self.options) => {
                (UrlPatternPartType::SegmentWildcard, Vec::new())
            }
            Some(token) => (UrlPatternPartType::Regexp, token.value.to_vec()),
        };
        // The name: the name token's value, else the next numeric name, serialized.
        let mut name = Vec::new();
        if let Some(name_token) = name_token {
            name = name_token.value.to_vec();
        } else if regexp_or_wildcard_token.is_some() {
            name = self.next_numeric_name.to_string().into_bytes();
            self.next_numeric_name += 1;
        }
        // If the name is a duplicate name, then throw a TypeError.
        if self.is_duplicate_name(&name) {
            return Err(ParseError::Invalid);
        }
        let encoded_prefix = (self.encoding_callback)(prefix)?;
        let encoded_suffix = (self.encoding_callback)(suffix)?;
        self.parts.push(UrlPatternPart {
            part_type,
            value: regexp_value,
            modifier,
            name,
            prefix: encoded_prefix,
            suffix: encoded_suffix,
        });
        Ok(())
    }
}

/// The part list of a pattern string (<https://urlpattern.spec.whatwg.org/#parse-a-pattern-string>):
/// ada `parse_pattern_string` (`url_pattern_helpers-inl.h:715-839`). The tokenize is strict;
/// fixed text, prefixes and suffixes go through `encoding_callback`.
pub(crate) fn parse_pattern_string<F>(
    input: &[u8],
    options: &UrlPatternCompileComponentOptions,
    encoding_callback: &mut F,
) -> Result<Vec<UrlPatternPart>, ParseError>
where
    F: FnMut(&[u8]) -> Result<Vec<u8>, ParseError>,
{
    // Let parser be a new pattern parser whose encoding callback is encoding callback and
    // segment wildcard regexp is the result of running generate a segment wildcard regexp
    // given options.
    let mut parser = UrlPatternParser::new(encoding_callback, options);
    // Set parser's token list to the result of running tokenize given input and "strict".
    parser.tokens = tokenize(input, TokenPolicy::Strict)?;

    // While parser's index is less than parser's token list's size:
    while parser.can_continue() {
        let char_token = parser.try_consume_token(TokenType::Char);
        let name_token = parser.try_consume_token(TokenType::Name);
        let regexp_or_wildcard_token = parser.try_consume_regexp_or_wildcard_token(name_token);
        // If name token is not null or regexp or wildcard token is not null:
        if name_token.is_some() || regexp_or_wildcard_token.is_some() {
            // The prefix is the char token's value; one that is not options's prefix code
            // point goes to the pending fixed value instead.
            let mut prefix: &[u8] = char_token.map_or(&[], |token| token.value);
            if !prefix.is_empty() && prefix != options.get_prefix() {
                parser.pending_fixed_value.extend_from_slice(prefix);
                prefix = &[];
            }
            parser.maybe_add_part_from_the_pending_fixed_value()?;
            let modifier_token = parser.try_consume_modifier_token();
            parser.add_part(
                prefix,
                name_token,
                regexp_or_wildcard_token,
                &[],
                modifier_token,
            )?;
            continue;
        }

        // Let fixed token be char token, else an escaped-char token: its value goes to the
        // pending fixed value.
        let fixed_token = match char_token {
            Some(token) => Some(token),
            None => parser.try_consume_token(TokenType::EscapedChar),
        };
        if let Some(fixed_token) = fixed_token {
            parser
                .pending_fixed_value
                .extend_from_slice(fixed_token.value);
            continue;
        }

        // An open token: a group "{ prefix name regexp-or-wildcard suffix }" and a modifier.
        if parser.try_consume_token(TokenType::Open).is_some() {
            let prefix = parser.consume_text();
            let name_token = parser.try_consume_token(TokenType::Name);
            let regexp_or_wildcard_token = parser.try_consume_regexp_or_wildcard_token(name_token);
            let suffix = parser.consume_text();
            // Run consume a required token given parser and "close".
            if !parser.consume_required_token(TokenType::Close) {
                return Err(ParseError::Invalid);
            }
            let modifier_token = parser.try_consume_modifier_token();
            parser.add_part(
                &prefix,
                name_token,
                regexp_or_wildcard_token,
                &suffix,
                modifier_token,
            )?;
            continue;
        }
        parser.maybe_add_part_from_the_pending_fixed_value()?;
        // Run consume a required token given parser and "end".
        if !parser.consume_required_token(TokenType::End) {
            return Err(ParseError::Invalid);
        }
    }
    Ok(parser.parts)
}

/// `[^` + the escaped delimiter code point + `]+?`
/// (<https://urlpattern.spec.whatwg.org/#generate-a-segment-wildcard-regexp>): ada
/// `generate_segment_wildcard_regexp` (`url_pattern_helpers.cpp:198-210`).
pub(crate) fn generate_segment_wildcard_regexp(
    options: &UrlPatternCompileComponentOptions,
) -> Vec<u8> {
    let mut result = b"[^".to_vec();
    result.extend_from_slice(&escape_regexp_string(options.get_delimiter()));
    result.extend_from_slice(b"]+?");
    result
}

/// Whether ada escapes `c` in a regexp string: its table of `. + * ? ^ $ { } ( ) [ ] | / \`
/// (`url_pattern_helpers.cpp:1015-1028`).
fn should_escape_regexp_char(c: u8) -> bool {
    matches!(
        c,
        b'.' | b'+'
            | b'*'
            | b'?'
            | b'^'
            | b'$'
            | b'{'
            | b'}'
            | b'('
            | b')'
            | b'['
            | b']'
            | b'|'
            | b'/'
            | b'\\'
    )
}

/// `input` with a `\` before each regexp syntax character
/// (<https://urlpattern.spec.whatwg.org/#escape-a-regexp-string>): ada `escape_regexp_string`
/// (`url_pattern_helpers.cpp:1030-1047`). ada asserts that the input is ASCII (its callers pass
/// a delimiter or a canonicalized value); the port escapes bytes the same way either way.
pub(crate) fn escape_regexp_string(input: &[u8]) -> Vec<u8> {
    let mut result = Vec::new();
    // ada reserves twice the input (the most escapes); a size hint, so a failed reservation
    // only means the buffer grows as it goes.
    let _ = result.try_reserve(input.len().saturating_mul(2));
    for &c in input {
        if should_escape_regexp_char(c) {
            result.push(b'\\');
        }
        result.push(c);
    }
    result
}

/// The state of the constructor string parser
/// (<https://urlpattern.spec.whatwg.org/#constructor-string-parser-state>): ada
/// `constructor_string_parser::State` (`url_pattern_helpers.h:178-190`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    /// `INIT`.
    Init,
    /// `PROTOCOL`.
    Protocol,
    /// `AUTHORITY`.
    Authority,
    /// `USERNAME`.
    Username,
    /// `PASSWORD`.
    Password,
    /// `HOSTNAME`.
    Hostname,
    /// `PORT`.
    Port,
    /// `PATHNAME`.
    Pathname,
    /// `SEARCH`.
    Search,
    /// `HASH`.
    Hash,
    /// `DONE`.
    Done,
}

/// The constructor string parser
/// (<https://urlpattern.spec.whatwg.org/#constructor-string-parser>): ada
/// `constructor_string_parser<regex_provider>` (`url_pattern_helpers.h:169-272`), with the
/// special scheme test as an argument of [`ConstructorStringParser::parse`] instead of the
/// template argument (module docs).
pub(crate) struct ConstructorStringParser<'a> {
    /// The input.
    input: &'a [u8],
    /// The token list (lenient).
    token_list: Vec<Token<'a>>,
    /// The result.
    result: UrlPatternInit,
    /// The component start (a token index).
    component_start: usize,
    /// The token index.
    token_index: usize,
    /// The token increment.
    token_increment: usize,
    /// The group depth.
    group_depth: usize,
    /// The hostname IPv6 bracket depth (it wraps as ada's `size_t`, module docs).
    hostname_ipv6_bracket_depth: usize,
    /// The protocol matches a special scheme flag.
    protocol_matches_a_special_scheme_flag: bool,
    /// The state.
    state: State,
}

impl<'a> ConstructorStringParser<'a> {
    /// A parser of `input` with its token list: ada's constructor
    /// (`url_pattern_helpers.h:171-173`) and its initial values (`:251-271`).
    fn new(input: &'a [u8], token_list: Vec<Token<'a>>) -> ConstructorStringParser<'a> {
        ConstructorStringParser {
            input,
            token_list,
            result: UrlPatternInit::default(),
            component_start: 0,
            token_index: 0,
            token_increment: 1,
            group_depth: 0,
            hostname_ipv6_bracket_depth: 0,
            protocol_matches_a_special_scheme_flag: false,
            state: State::Init,
        }
    }

    /// The URLPatternInit of a constructor string
    /// (<https://urlpattern.spec.whatwg.org/#parse-a-constructor-string>): ada
    /// `constructor_string_parser::parse` (`url_pattern_helpers-inl.h:901-1152`).
    ///
    /// `protocol_matches_special_scheme` is ada's step "compile a component given the protocol
    /// string, canonicalize a protocol and the default options; protocol component matches a
    /// special scheme" (module docs): it gets the input up to the protocol suffix and gives
    /// the flag, or the compile's error, which the parse returns as it is.
    pub(crate) fn parse<E, F>(
        input: &'a [u8],
        mut protocol_matches_special_scheme: F,
    ) -> Result<UrlPatternInit, E>
    where
        E: From<ParseError>,
        F: FnMut(&[u8]) -> Result<bool, E>,
    {
        // Let parser be a new constructor string parser whose input is input and token list
        // is the result of running tokenize given input and "lenient".
        let token_list = tokenize(input, TokenPolicy::Lenient).map_err(E::from)?;
        let mut parser = ConstructorStringParser::new(input, token_list);

        // While parser's token index is less than parser's token list size:
        while let Some(token) = parser.token_list.get(parser.token_index).copied() {
            parser.token_increment = 1;

            // If parser's token list[parser's token index]'s type is "end" then:
            if token.token_type == TokenType::End {
                // If parser's state is "init": rewind, then change to hash, search or
                // pathname.
                if parser.state == State::Init {
                    parser.rewind();
                    if parser.is_hash_prefix() {
                        parser.change_state(State::Hash, 1);
                    } else if parser.is_search_prefix() {
                        parser.change_state(State::Search, 1);
                    } else {
                        parser.change_state(State::Pathname, 0);
                    }
                    parser.token_index += parser.token_increment;
                    continue;
                }

                // If parser's state is "authority": rewind and set state to "hostname".
                if parser.state == State::Authority {
                    parser.rewind();
                    parser.change_state(State::Hostname, 0);
                    parser.token_index += parser.token_increment;
                    continue;
                }

                // Run change state given parser, "done" and 0; break.
                parser.change_state(State::Done, 0);
                break;
            }

            // If the result of running is a group open given parser is true: increment the
            // group depth.
            if parser.is_group_open() {
                parser.group_depth += 1;
                parser.token_index += parser.token_increment;
                continue;
            }

            // If parser's group depth is greater than 0: a group close decrements it (and the
            // close token goes on to the state steps); any other token is skipped.
            if parser.group_depth > 0 {
                if parser.is_group_close() {
                    parser.group_depth -= 1;
                } else {
                    parser.token_index += parser.token_increment;
                    continue;
                }
            }

            // Switch on parser's state and run the associated steps:
            match parser.state {
                State::Init => {
                    // A protocol suffix: rewind and set state to "protocol".
                    if parser.is_protocol_suffix() {
                        parser.rewind();
                        parser.change_state(State::Protocol, 0);
                    }
                }
                State::Protocol => {
                    if parser.is_protocol_suffix() {
                        // Run compute protocol matches a special scheme flag given parser.
                        parser.compute_protocol_matches_special_scheme_flag(
                            &mut protocol_matches_special_scheme,
                        )?;
                        // Next state "pathname" with skip 1; "authority" with skip 3 after
                        // "//"; "authority" with skip 1 for a special scheme.
                        let mut next_state = State::Pathname;
                        let mut skip = 1;
                        if parser.next_is_authority_slashes() {
                            next_state = State::Authority;
                            skip = 3;
                        } else if parser.protocol_matches_a_special_scheme_flag {
                            next_state = State::Authority;
                        }
                        parser.change_state(next_state, skip);
                    }
                }
                State::Authority => {
                    // An identity terminator: rewind and set state to "username"; a pathname
                    // start, search prefix or hash prefix: rewind and set state to
                    // "hostname".
                    if parser.is_an_identity_terminator() {
                        parser.rewind();
                        parser.change_state(State::Username, 0);
                    } else if parser.is_pathname_start()
                        || parser.is_search_prefix()
                        || parser.is_hash_prefix()
                    {
                        parser.rewind();
                        parser.change_state(State::Hostname, 0);
                    }
                }
                State::Username => {
                    if parser.is_password_prefix() {
                        parser.change_state(State::Password, 1);
                    } else if parser.is_an_identity_terminator() {
                        parser.change_state(State::Hostname, 1);
                    }
                }
                State::Password => {
                    if parser.is_an_identity_terminator() {
                        parser.change_state(State::Hostname, 1);
                    }
                }
                State::Hostname => {
                    if parser.is_an_ipv6_open() {
                        parser.hostname_ipv6_bracket_depth =
                            parser.hostname_ipv6_bracket_depth.wrapping_add(1);
                    } else if parser.is_an_ipv6_close() {
                        parser.hostname_ipv6_bracket_depth =
                            parser.hostname_ipv6_bracket_depth.wrapping_sub(1);
                    } else if parser.is_port_prefix() && parser.hostname_ipv6_bracket_depth == 0 {
                        parser.change_state(State::Port, 1);
                    } else if parser.is_pathname_start() {
                        parser.change_state(State::Pathname, 0);
                    } else if parser.is_search_prefix() {
                        parser.change_state(State::Search, 1);
                    } else if parser.is_hash_prefix() {
                        parser.change_state(State::Hash, 1);
                    }
                }
                State::Port => {
                    if parser.is_pathname_start() {
                        parser.change_state(State::Pathname, 0);
                    } else if parser.is_search_prefix() {
                        parser.change_state(State::Search, 1);
                    } else if parser.is_hash_prefix() {
                        parser.change_state(State::Hash, 1);
                    }
                }
                State::Pathname => {
                    if parser.is_search_prefix() {
                        parser.change_state(State::Search, 1);
                    } else if parser.is_hash_prefix() {
                        parser.change_state(State::Hash, 1);
                    }
                }
                State::Search => {
                    if parser.is_hash_prefix() {
                        parser.change_state(State::Hash, 1);
                    }
                }
                // "hash": do nothing. "done" is not reached here (ada: unreachable), as the
                // loop breaks right after the change to it.
                State::Hash | State::Done => {}
            }

            // Increment parser's token index by parser's token increment.
            parser.token_index += parser.token_increment;
        }

        // If parser's result contains "hostname" and not "port", then set parser's
        // result["port"] to the empty string.
        if parser.result.hostname.is_some() && parser.result.port.is_none() {
            parser.result.port = Some(Vec::new());
        }
        Ok(parser.result)
    }

    /// Sets the token index back to the component start
    /// (<https://urlpattern.spec.whatwg.org/#rewind>): ada `rewind`
    /// (`url_pattern_helpers-inl.h:52-58`).
    fn rewind(&mut self) {
        self.token_index = self.component_start;
        self.token_increment = 0;
    }

    /// <https://urlpattern.spec.whatwg.org/#is-a-hash-prefix>: ada `is_hash_prefix`
    /// (`url_pattern_helpers-inl.h:60-65`).
    fn is_hash_prefix(&self) -> bool {
        self.is_non_special_pattern_char(self.token_index, b'#')
    }

    /// <https://urlpattern.spec.whatwg.org/#is-a-search-prefix>: ada `is_search_prefix`
    /// (`url_pattern_helpers-inl.h:67-98`): a `?` char, or a `?` other-modifier that does not
    /// follow a name, a regexp, a close or an asterisk.
    fn is_search_prefix(&self) -> bool {
        if self.is_non_special_pattern_char(self.token_index, b'?') {
            return true;
        }
        // If parser's token list[parser's token index]'s value is not "?", then return false.
        if self.get_safe_token(self.token_index).map(|t| t.value) != Some(&b"?"[..]) {
            return false;
        }
        // If previous index is less than 0, then return true.
        let Some(previous_index) = self.token_index.checked_sub(1) else {
            return true;
        };
        // ada asserts the previous token exists (the list is not empty: it holds this one).
        let Some(previous_token) = self.get_safe_token(previous_index) else {
            return true;
        };
        !matches!(
            previous_token.token_type,
            TokenType::Name | TokenType::Regexp | TokenType::Close | TokenType::Asterisk
        )
    }

    /// Whether the token at `index` is a char, escaped-char or invalid-char whose value starts
    /// with `value` (<https://urlpattern.spec.whatwg.org/#is-a-non-special-pattern-char>): ada
    /// `is_non_special_pattern_char` (`url_pattern_helpers-inl.h:100-124`). As ada, only the
    /// first byte of the value is compared, and an empty value is not compared (a token of
    /// these 3 types has a value, but on the overlong input of the tokenizer module docs: there
    /// an empty invalid-char passes the test for any `value`; ada's "TODO" names it).
    fn is_non_special_pattern_char(&self, index: usize, value: u8) -> bool {
        let Some(token) = self.get_safe_token(index) else {
            return false;
        };
        if let Some(&first) = token.value.first()
            && first != value
        {
            return false;
        }
        matches!(
            token.token_type,
            TokenType::Char | TokenType::EscapedChar | TokenType::InvalidChar
        )
    }

    /// The token at `index`, or the last token (the end token) past the list
    /// (<https://urlpattern.spec.whatwg.org/#get-a-safe-token>): ada `get_safe_token`
    /// (`url_pattern_helpers-inl.h:126-144`). ada asserts the list is not empty and ends with
    /// the end token: the tokenize always appends it, so `None` is not reached.
    fn get_safe_token(&self, index: usize) -> Option<Token<'a>> {
        self.token_list
            .get(index)
            .or_else(|| self.token_list.last())
            .copied()
    }

    /// <https://urlpattern.spec.whatwg.org/#is-a-group-open>: ada `is_group_open`
    /// (`url_pattern_helpers-inl.h:146-152`).
    fn is_group_open(&self) -> bool {
        self.get_safe_token(self.token_index)
            .is_some_and(|t| t.token_type == TokenType::Open)
    }

    /// <https://urlpattern.spec.whatwg.org/#is-a-group-close>: ada `is_group_close`
    /// (`url_pattern_helpers-inl.h:154-160`).
    fn is_group_close(&self) -> bool {
        self.get_safe_token(self.token_index)
            .is_some_and(|t| t.token_type == TokenType::Close)
    }

    /// Whether the 2 tokens after this one are `/`
    /// (<https://urlpattern.spec.whatwg.org/#next-is-authority-slashes>): ada
    /// `next_is_authority_slashes` (`url_pattern_helpers-inl.h:162-176`).
    fn next_is_authority_slashes(&self) -> bool {
        self.is_non_special_pattern_char(self.token_index + 1, b'/')
            && self.is_non_special_pattern_char(self.token_index + 2, b'/')
    }

    /// <https://urlpattern.spec.whatwg.org/#is-a-protocol-suffix>: ada `is_protocol_suffix`
    /// (`url_pattern_helpers-inl.h:178-184`).
    fn is_protocol_suffix(&self) -> bool {
        self.is_non_special_pattern_char(self.token_index, b':')
    }

    /// Changes the state: stores the component string of the state that ends, fills the
    /// components the URL Standard implies, and moves the token index on by `skip`
    /// (<https://urlpattern.spec.whatwg.org/#change-state>): ada `change_state`
    /// (`url_pattern_helpers-inl.h:186-284`).
    fn change_state(&mut self, new_state: State, skip: usize) {
        // If parser's state is not "init", not "authority", and not "done", then set parser's
        // result[parser's state] to the result of running make a component string.
        if !matches!(self.state, State::Init | State::Authority | State::Done) {
            let value = Some(self.make_component_string().to_vec());
            match self.state {
                State::Protocol => self.result.protocol = value,
                State::Username => self.result.username = value,
                State::Password => self.result.password = value,
                State::Hostname => self.result.hostname = value,
                State::Port => self.result.port = value,
                State::Pathname => self.result.pathname = value,
                State::Search => self.result.search = value,
                State::Hash => self.result.hash = value,
                // ada: unreachable (the condition above).
                State::Init | State::Authority | State::Done => {}
            }
        }

        // If parser's state is not "init" and new state is not "done": an authority state that
        // goes to port, pathname, search or hash with no hostname sets the hostname to "".
        if self.state != State::Init
            && new_state != State::Done
            && matches!(
                self.state,
                State::Protocol | State::Authority | State::Username | State::Password
            )
            && matches!(
                new_state,
                State::Port | State::Pathname | State::Search | State::Hash
            )
            && self.result.hostname.is_none()
        {
            self.result.hostname = Some(Vec::new());
        }

        // A state up to port that goes to search or hash with no pathname sets the pathname to
        // "/" for a special scheme, else to "".
        if matches!(
            self.state,
            State::Protocol
                | State::Authority
                | State::Username
                | State::Password
                | State::Hostname
                | State::Port
        ) && matches!(new_state, State::Search | State::Hash)
            && self.result.pathname.is_none()
        {
            self.result.pathname = Some(if self.protocol_matches_a_special_scheme_flag {
                b"/".to_vec()
            } else {
                Vec::new()
            });
        }

        // A state up to pathname that goes to hash with no search sets the search to "".
        if matches!(
            self.state,
            State::Protocol
                | State::Authority
                | State::Username
                | State::Password
                | State::Hostname
                | State::Port
                | State::Pathname
        ) && new_state == State::Hash
            && self.result.search.is_none()
        {
            self.result.search = Some(Vec::new());
        }

        self.state = new_state;
        self.token_index += skip;
        self.component_start = self.token_index;
        self.token_increment = 0;
    }

    /// The input from the component start token to this token
    /// (<https://urlpattern.spec.whatwg.org/#make-a-component-string>): ada
    /// `make_component_string` (`url_pattern_helpers-inl.h:286-304`). ada's `substr` clamps the
    /// length to the input; its `end - start` cannot go below 0, as the component start is not
    /// after the token index (a wrapped `size_t` would take the rest of the input, as here).
    fn make_component_string(&self) -> &'a [u8] {
        let end_index = self
            .get_safe_token(self.token_index)
            .map_or(self.input.len(), |t| t.index);
        let component_start_input_index = self
            .get_safe_token(self.component_start)
            .map_or(0, |t| t.index);
        let rest = self
            .input
            .get(component_start_input_index..)
            .unwrap_or_default();
        match end_index.checked_sub(component_start_input_index) {
            Some(length) => rest.get(..length).unwrap_or(rest),
            None => rest,
        }
    }

    /// <https://urlpattern.spec.whatwg.org/#is-an-identity-terminator>: ada
    /// `is_an_identity_terminator` (`url_pattern_helpers-inl.h:306-312`).
    fn is_an_identity_terminator(&self) -> bool {
        self.is_non_special_pattern_char(self.token_index, b'@')
    }

    /// <https://urlpattern.spec.whatwg.org/#is-a-pathname-start>: ada `is_pathname_start`
    /// (`url_pattern_helpers-inl.h:314-320`).
    fn is_pathname_start(&self) -> bool {
        self.is_non_special_pattern_char(self.token_index, b'/')
    }

    /// <https://urlpattern.spec.whatwg.org/#is-a-password-prefix>: ada `is_password_prefix`
    /// (`url_pattern_helpers-inl.h:322-328`).
    fn is_password_prefix(&self) -> bool {
        self.is_non_special_pattern_char(self.token_index, b':')
    }

    /// <https://urlpattern.spec.whatwg.org/#is-an-ipv6-open>: ada `is_an_ipv6_open`
    /// (`url_pattern_helpers-inl.h:330-336`).
    fn is_an_ipv6_open(&self) -> bool {
        self.is_non_special_pattern_char(self.token_index, b'[')
    }

    /// <https://urlpattern.spec.whatwg.org/#is-an-ipv6-close>: ada `is_an_ipv6_close`
    /// (`url_pattern_helpers-inl.h:338-344`).
    fn is_an_ipv6_close(&self) -> bool {
        self.is_non_special_pattern_char(self.token_index, b']')
    }

    /// <https://urlpattern.spec.whatwg.org/#is-a-port-prefix>: ada `is_port_prefix`
    /// (`url_pattern_helpers-inl.h:346-352`).
    fn is_port_prefix(&self) -> bool {
        self.is_non_special_pattern_char(self.token_index, b':')
    }

    /// Asks the special scheme test with the protocol string and sets the flag on a match
    /// (<https://urlpattern.spec.whatwg.org/#compute-protocol-matches-a-special-scheme-flag>):
    /// ada `compute_protocol_matches_special_scheme_flag` (`url_pattern_helpers-inl.h:873-899`),
    /// whose compile and test are the argument here (module docs).
    fn compute_protocol_matches_special_scheme_flag<E, F>(
        &mut self,
        protocol_matches_special_scheme: &mut F,
    ) -> Result<(), E>
    where
        F: FnMut(&[u8]) -> Result<bool, E>,
    {
        // Let protocol string be the result of running make a component string given parser.
        let protocol_string = self.make_component_string();
        if protocol_matches_special_scheme(protocol_string)? {
            self.protocol_matches_a_special_scheme_flag = true;
        }
        Ok(())
    }
}

/// <https://urlpattern.spec.whatwg.org/#url-pattern-create>: ada `parse_url_pattern_impl`
/// (`parser-inl.h:20-277`). A string goes through the constructor string parser (its special
/// scheme test compiles the protocol and drops it), and needs a protocol or a base URL; an init
/// takes no base URL. Then "process a URLPatternInit" as "pattern", `*` for each field that
/// does not exist, the default port of a special protocol cut, and the 8 compiles in the URL
/// order, each with its canonicalizer and options.
///
/// # Errors
///
/// ada's type error ([`UrlPatternError::Type`]), or an error of the provider as it is.
pub(crate) fn parse_url_pattern_impl<R: RegexProvider>(
    provider: &mut R,
    input: UrlPatternInput<'_>,
    base_url: Option<&[u8]>,
    options: Option<&UrlPatternOptions>,
) -> Result<UrlPattern<R>, UrlPatternError<R::Error>> {
    type O = UrlPatternCompileComponentOptions;

    // Let processedInit be the result of process a URLPatternInit given init, "pattern", and
    // 8 nulls. Let init be null; if input is a scalar value string then:
    let processed_init = match input {
        UrlPatternInput::String(text) => {
            // Set init to the result of running parse a constructor string given input. The
            // special scheme test compiles a component given the protocol string,
            // canonicalize a protocol, and the default options (ada
            // compute_protocol_matches_special_scheme_flag, url_pattern_helpers-inl.h:
            // 873-899); the component goes when the test ends.
            let mut init = ConstructorStringParser::parse(text, |protocol_string| {
                let protocol_component = UrlPatternComponent::compile(
                    &mut *provider,
                    protocol_string,
                    &mut canonicalize_protocol,
                    &O::DEFAULT,
                )?;
                protocol_component_matches_special_scheme(&mut *provider, &protocol_component)
                    .map_err(UrlPatternError::Regex)
            })?;
            // If baseURL is null and init["protocol"] does not exist, then throw a TypeError.
            if base_url.is_none() && init.protocol.is_none() {
                return Err(UrlPatternError::Type);
            }
            // If baseURL is not null, set init["baseURL"] to baseURL.
            if let Some(base) = base_url {
                init.base_url = Some(base.to_vec());
            }
            UrlPatternInit::process(&init, ProcessType::Pattern, [None; 8])?
        }
        UrlPatternInput::Init(init) => {
            // If baseURL is not null, then throw a TypeError.
            if base_url.is_some() {
                return Err(UrlPatternError::Type);
            }
            UrlPatternInit::process(init, ProcessType::Pattern, [None; 8])?
        }
    };

    // For each component name: if processedInit[componentName] does not exist, set it to
    // "*".
    let field = |value: Option<Vec<u8>>| value.map_or(Cow::Borrowed(&b"*"[..]), Cow::Owned);
    let protocol = field(processed_init.protocol);
    let username = field(processed_init.username);
    let password = field(processed_init.password);
    let hostname = field(processed_init.hostname);
    let mut port = field(processed_init.port);
    let pathname = field(processed_init.pathname);
    let search = field(processed_init.search);
    let hash = field(processed_init.hash);

    // If processedInit["protocol"] is a special scheme and processedInit["port"] is its
    // default port in radix-10 ASCII digits, set processedInit["port"] to the empty string.
    // file has no default port: get_special_port gives 0 for it, which a port "0" must not
    // match (ada #1215).
    if scheme::is_special(&protocol) {
        let default_port = scheme::get_special_port(&protocol);
        if default_port != 0 && default_port.to_string().as_bytes() == &*port {
            port = Cow::Borrowed(b"");
        }
    }

    // The protocol, username and password components: their canonicalizers, default options.
    let protocol_component =
        UrlPatternComponent::compile(provider, &protocol, &mut canonicalize_protocol, &O::DEFAULT)?;
    let username_component =
        UrlPatternComponent::compile(provider, &username, &mut canonicalize_username, &O::DEFAULT)?;
    let password_component =
        UrlPatternComponent::compile(provider, &password, &mut canonicalize_password, &O::DEFAULT)?;

    // The hostname component: an IPv6 pattern canonicalizes as an IPv6 hostname, with the
    // default options as ada (the spec says the hostname options); any other with the
    // hostname options.
    let hostname_component = if is_ipv6_address(&hostname) {
        UrlPatternComponent::compile(
            provider,
            &hostname,
            &mut canonicalize_ipv6_hostname,
            &O::DEFAULT,
        )?
    } else {
        UrlPatternComponent::compile(
            provider,
            &hostname,
            &mut canonicalize_hostname,
            &O::HOSTNAME,
        )?
    };

    // The port component: canonicalize a port, default options.
    let port_component =
        UrlPatternComponent::compile(provider, &port, &mut canonicalize_port, &O::DEFAULT)?;

    // Let compileOptions be a copy of the default options with the ignore case property set to
    // options["ignoreCase"]; the pattern records the option only when it is given.
    let mut compile_options = O::DEFAULT;
    let mut ignore_case = false;
    if let Some(options) = options {
        compile_options.ignore_case = options.ignore_case;
        ignore_case = options.ignore_case;
    }

    // The pathname component: a protocol component that matches a special scheme gives a
    // pathname with the pathname options (and ignore case); any other an opaque pathname with
    // compileOptions.
    let pathname_component =
        if protocol_component_matches_special_scheme(provider, &protocol_component)
            .map_err(UrlPatternError::Regex)?
        {
            let mut path_compile_options = O::PATHNAME;
            if let Some(options) = options {
                path_compile_options.ignore_case = options.ignore_case;
            }
            UrlPatternComponent::compile(
                provider,
                &pathname,
                &mut canonicalize_pathname,
                &path_compile_options,
            )?
        } else {
            UrlPatternComponent::compile(
                provider,
                &pathname,
                &mut canonicalize_opaque_pathname,
                &compile_options,
            )?
        };

    // The search and hash components: their canonicalizers, compileOptions.
    let search_component = UrlPatternComponent::compile(
        provider,
        &search,
        &mut canonicalize_search,
        &compile_options,
    )?;
    let hash_component =
        UrlPatternComponent::compile(provider, &hash, &mut canonicalize_hash, &compile_options)?;

    Ok(UrlPattern {
        protocol_component,
        username_component,
        password_component,
        hostname_component,
        port_component,
        pathname_component,
        search_component,
        hash_component,
        ignore_case,
    })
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
    use super::*;

    type O = UrlPatternCompileComponentOptions;

    /// The encoding callback of the U6a tests: the value as it is (the canonicalizers are
    /// U6b's).
    fn identity(value: &[u8]) -> Result<Vec<u8>, ParseError> {
        Ok(value.to_vec())
    }

    /// A part as `TYPE modifier "name" "prefix" "value" "suffix"` (the golden form of
    /// `tests/support/pattern_syntax.rs`).
    fn show_parts(parts: &[UrlPatternPart]) -> String {
        parts
            .iter()
            .map(|p| {
                format!(
                    "{:?} {:?} \"{}\" \"{}\" \"{}\" \"{}\"",
                    p.part_type,
                    p.modifier,
                    p.name.escape_ascii(),
                    p.prefix.escape_ascii(),
                    p.value.escape_ascii(),
                    p.suffix.escape_ascii()
                )
            })
            .collect::<Vec<_>>()
            .join(" | ")
    }

    fn parts(input: &str, options: &O) -> String {
        match parse_pattern_string(input.as_bytes(), options, &mut identity) {
            Ok(parts) => show_parts(&parts),
            Err(ParseError::Invalid) => "ERR".to_string(),
        }
    }

    /// ada wpt_urlpattern_tests `parse_pattern_string_basic_tests`
    /// (`wpt_urlpattern_tests.cpp:452-458`), with the identity callback in place of
    /// `canonicalize_protocol` (U6b).
    #[test]
    fn parse_pattern_string_basic_tests() {
        assert!(parse_pattern_string(b"*", &O::DEFAULT, &mut identity).is_ok());
        assert_eq!(
            parts("*", &O::DEFAULT),
            "FullWildcard None \"0\" \"\" \"\" \"\""
        );
    }

    /// The duplicate name check on both sides of [`FEW_PARTS`]: a list of the parts, then a set.
    #[test]
    fn duplicate_names() {
        for n in [1, FEW_PARTS - 1, FEW_PARTS, FEW_PARTS + 1, 3 * FEW_PARTS] {
            let names = |last: &str| {
                let all: String = (0..n).map(|i| format!("/:n{i}")).collect();
                all + last
            };
            let ok = |pattern: String| {
                parse_pattern_string(pattern.as_bytes(), &O::PATHNAME, &mut identity).is_ok()
            };
            assert!(ok(names("/:x/y/(z)/*")), "{n}");
            for twice in [0, n / 2, n - 1] {
                assert!(!ok(names(&format!("/:n{twice}"))), "{n} {twice}");
                assert!(!ok(names(&format!("/:x/:n{twice}"))), "{n} {twice}");
            }
            assert!(!ok(names("/:x/:y/:x")), "{n}");
        }
    }

    /// The part list (spec "parse a pattern string"), read from ada's `parse_pattern_string`
    /// and `add_part` (`url_pattern_helpers-inl.h:598-839`).
    #[test]
    fn part_lists() {
        // A prefix that is the options's prefix code point stays the group's prefix; other
        // text is fixed text.
        assert_eq!(
            parts("/foo/:bar", &O::PATHNAME),
            "FixedText None \"\" \"\" \"/foo\" \"\" | SegmentWildcard None \"bar\" \"/\" \"\" \"\""
        );
        assert_eq!(
            parts("/foo/:bar", &O::DEFAULT),
            "FixedText None \"\" \"\" \"/foo/\" \"\" | SegmentWildcard None \"bar\" \"\" \"\" \"\""
        );
        // A regexp equal to the segment wildcard regexp is a segment wildcard; ".*" is a full
        // wildcard; other regexps keep their value (an unescaped "/" in "[^/]+?" is not the
        // pathname segment wildcard "[^\/]+?"). Numeric names count the groups with no name.
        assert_eq!(
            parts("/([^\\/]+?)/(.*)/(\\d+)", &O::PATHNAME),
            "SegmentWildcard None \"0\" \"/\" \"\" \"\" | FullWildcard None \"1\" \"/\" \"\" \"\" \
             | Regexp None \"2\" \"/\" \"\\\\d+\" \"\""
        );
        assert_eq!(
            parts("([^\\.]+?)", &O::HOSTNAME),
            "SegmentWildcard None \"0\" \"\" \"\" \"\""
        );
        // A group: prefix, name, suffix and modifier; a group of text alone with a modifier is
        // fixed text with the modifier; with no modifier it joins the pending fixed value.
        assert_eq!(
            parts("{a:b(x)c}+", &O::DEFAULT),
            "Regexp OneOrMore \"b\" \"a\" \"x\" \"c\""
        );
        assert_eq!(
            parts("{ab}?", &O::DEFAULT),
            "FixedText Optional \"\" \"\" \"ab\" \"\""
        );
        assert_eq!(
            parts("x{ab}y", &O::DEFAULT),
            "FixedText None \"\" \"\" \"xaby\" \"\""
        );
        assert_eq!(parts("{}", &O::DEFAULT), "");
        assert_eq!(parts("{}*", &O::DEFAULT), "");
        // Modifiers on groups with no braces; an asterisk after a name is a modifier.
        assert_eq!(
            parts(":a?:b*:c+", &O::DEFAULT),
            "SegmentWildcard Optional \"a\" \"\" \"\" \"\" | SegmentWildcard ZeroOrMore \"b\" \
             \"\" \"\" \"\" | SegmentWildcard OneOrMore \"c\" \"\" \"\" \"\""
        );
        // An escaped char is fixed text, never a prefix.
        assert_eq!(
            parts("\\/:a", &O::PATHNAME),
            "FixedText None \"\" \"\" \"/\" \"\" | SegmentWildcard None \"a\" \"\" \"\" \"\""
        );
        // The errors: a duplicate name, an open group, a modifier with nothing before it, a
        // close with no open, a tokenize error (strict).
        for bad in [
            ":a:a", "(x):0", "{a", "{a:b", "?", "+a", "}", "a}", "(", ":", "\\",
        ] {
            assert_eq!(parts(bad, &O::DEFAULT), "ERR", "{bad}");
        }
    }

    /// Each place where ada calls the encoding callback (`url_pattern_helpers-inl.h:582, 639,
    /// 700, 704`) passes its error out, and the callback sees the strings ada gives it.
    #[test]
    fn the_encoding_callback() {
        let mut seen: Vec<Vec<u8>> = Vec::new();
        let mut record = |value: &[u8]| {
            seen.push(value.to_vec());
            Ok(value.to_ascii_uppercase())
        };
        let got = parse_pattern_string(b"ab{c:d(x)e}?{fg}*", &O::DEFAULT, &mut record).unwrap();
        assert_eq!(
            show_parts(&got),
            "FixedText None \"\" \"\" \"AB\" \"\" | Regexp Optional \"d\" \"C\" \"x\" \"E\" \
             | FixedText ZeroOrMore \"\" \"\" \"FG\" \"\""
        );
        assert_eq!(seen, [&b"ab"[..], b"c", b"e", b"fg"]);
        // Fail on one string: the parse fails with the callback's error.
        for (input, bad) in [
            ("ab:x", &b"ab"[..]), // the pending fixed value before a group
            ("{fg}*", b"fg"),     // the fixed text of a group with a modifier
            ("{c:x}", b"c"),      // a group's prefix
            ("{:x e}", b" e"),    // a group's suffix
            ("ab", b"ab"),        // the pending fixed value at the end
        ] {
            let mut fail_on = |value: &[u8]| {
                if value == bad {
                    Err(ParseError::Invalid)
                } else {
                    Ok(value.to_vec())
                }
            };
            assert_eq!(
                parse_pattern_string(input.as_bytes(), &O::DEFAULT, &mut fail_on),
                Err(ParseError::Invalid),
                "{input}"
            );
        }
    }

    /// ada `generate_segment_wildcard_regexp` and `escape_regexp_string`
    /// (`url_pattern_helpers.cpp:198-210, 1015-1047`).
    #[test]
    fn segment_wildcard_and_regexp_escape() {
        assert_eq!(generate_segment_wildcard_regexp(&O::DEFAULT), b"[^]+?");
        assert_eq!(generate_segment_wildcard_regexp(&O::HOSTNAME), b"[^\\.]+?");
        assert_eq!(generate_segment_wildcard_regexp(&O::PATHNAME), b"[^\\/]+?");
        assert_eq!(
            escape_regexp_string(b".+*?^${}()[]|/\\a-:"),
            b"\\.\\+\\*\\?\\^\\$\\{\\}\\(\\)\\[\\]\\|\\/\\\\a-:".to_vec()
        );
        assert_eq!(escape_regexp_string(b""), b"");
    }

    /// The protocol string the parser asks the special scheme test about, and the flag's
    /// effect: a missing pathname before a search is "/" with the flag and "" without.
    fn ctor(input: &str, special: bool) -> (Result<UrlPatternInit, ParseError>, Vec<Vec<u8>>) {
        let mut asked = Vec::new();
        let got = ConstructorStringParser::parse(input.as_bytes(), |protocol: &[u8]| {
            asked.push(protocol.to_vec());
            Ok::<bool, ParseError>(special)
        });
        (got, asked)
    }

    fn init(fields: [Option<&str>; 8]) -> UrlPatternInit {
        let f = |i: usize| fields[i].map(|s| s.as_bytes().to_vec());
        UrlPatternInit {
            protocol: f(0),
            username: f(1),
            password: f(2),
            hostname: f(3),
            port: f(4),
            pathname: f(5),
            search: f(6),
            hash: f(7),
            base_url: None,
        }
    }

    /// The constructor string parser (spec "parse a constructor string"), read from ada's
    /// `constructor_string_parser::parse` and `change_state` (`url_pattern_helpers-inl.h:186-284,
    /// 901-1152`).
    #[test]
    fn constructor_strings() {
        // The password prefix is an escaped ":" here: an unescaped ":p" is a name token, so
        // "u:x" would be the username.
        let (got, asked) = ctor("https://u\\:x@example.com:8080/a/b?q=1#frag", true);
        assert_eq!(
            got.unwrap(),
            init([
                Some("https"),
                Some("u"),
                Some("x"),
                Some("example.com"),
                Some("8080"),
                Some("/a/b"),
                Some("q=1"),
                Some("frag"),
            ])
        );
        assert_eq!(asked, [b"https".to_vec()]);
        let (got, _) = ctor("https://u:x@example.com", true);
        let got = got.unwrap();
        assert_eq!((got.username, got.password), (Some(b"u:x".to_vec()), None));
        // A special scheme with no "//" still goes to the authority; with no pathname before
        // the search, the pathname is "/" (with the flag). The ":" must not start a name
        // (":host" is a name token, and then the whole string is a pathname).
        let (got, _) = ctor("foo:host?q", true);
        assert_eq!(
            got.unwrap(),
            init([None, None, None, None, None, Some("foo:host?q"), None, None])
        );
        for special in [true, false] {
            let (got, _) = ctor("foo:8host?q", special);
            let want = if special {
                init([
                    Some("foo"),
                    None,
                    None,
                    Some("8host"),
                    Some(""),
                    Some("/"),
                    Some("q"),
                    None,
                ])
            } else {
                // Not special: "8host" is the pathname, and the protocol state going to the
                // pathname state sets the hostname to "" (then the port to "").
                init([
                    Some("foo"),
                    None,
                    None,
                    Some(""),
                    Some(""),
                    Some("8host"),
                    Some("q"),
                    None,
                ])
            };
            assert_eq!(got.unwrap(), want, "special {special}");
        }
        let (got, _) = ctor("https://example.com?q", true);
        assert_eq!(got.unwrap().pathname, Some(b"/".to_vec()));
        let (got, _) = ctor("https://example.com?q", false);
        assert_eq!(got.unwrap().pathname, Some(Vec::new()));
        // No protocol: a relative string is a pathname, "#x" a hash, "?x" a search; nothing
        // is asked.
        for (input, want) in [
            (
                "/foo",
                init([None, None, None, None, None, Some("/foo"), None, None]),
            ),
            (
                "#x",
                init([None, None, None, None, None, None, None, Some("x")]),
            ),
            (
                "?x",
                init([None, None, None, None, None, None, Some("x"), None]),
            ),
            (
                "",
                init([None, None, None, None, None, Some(""), None, None]),
            ),
        ] {
            let (got, asked) = ctor(input, true);
            assert_eq!(got.unwrap(), want, "{input}");
            assert!(asked.is_empty(), "{input}");
        }
        // A ":" in a group is not a protocol suffix; an escaped one is.
        let (got, asked) = ctor("{a:b}c", true);
        assert_eq!(got.unwrap().pathname, Some(b"{a:b}c".to_vec()));
        assert!(asked.is_empty());
        let (_, asked) = ctor("ab\\:cd", false);
        assert_eq!(asked, [b"ab".to_vec()]);
        // IPv6 brackets: the ":" inside them is not a port prefix.
        let (got, _) = ctor("https://[::1]:8080/x", true);
        let got = got.unwrap();
        assert_eq!(
            (got.hostname, got.port),
            (Some(b"[::1]".to_vec()), Some(b"8080".to_vec()))
        );
        // A "]" before any "[": ada's size_t depth wraps, so no ":" after it is a port prefix.
        let (got, _) = ctor("https://]:8080/x", true);
        let got = got.unwrap();
        assert_eq!(
            (got.hostname, got.port, got.pathname),
            (
                Some(b"]:8080".to_vec()),
                Some(Vec::new()),
                Some(b"/x".to_vec())
            )
        );
        // The test's error passes out as it is.
        let failed = ConstructorStringParser::parse(b"x://y", |_: &[u8]| {
            Err::<bool, ParseError>(ParseError::Invalid)
        });
        assert_eq!(failed, Err(ParseError::Invalid));
    }

    /// The overlong input of the tokenizer module docs (`/a` + an overlong `\`, E0 81 9C): the
    /// lenient tokens are `/`, `a`, an empty invalid-char and the end, and the empty
    /// invalid-char passes the protocol suffix test (`is_non_special_pattern_char` skips an
    /// empty value), so `/a` becomes the protocol. ada aborts on this input (tokenizer test
    /// `overlong_last_code_point`); these lines pin the port.
    #[test]
    fn constructor_string_overlong_last_code_point() {
        for special in [false, true] {
            let mut asked = Vec::new();
            let got = ConstructorStringParser::parse(b"/a\xe0\x81\x9c", |protocol: &[u8]| {
                asked.push(protocol.to_vec());
                Ok::<bool, ParseError>(special)
            });
            let pathname = if special { None } else { Some("") };
            assert_eq!(
                got.unwrap(),
                init([
                    Some("/a"),
                    None,
                    None,
                    Some(""),
                    Some(""),
                    pathname,
                    None,
                    None
                ]),
                "special {special}"
            );
            assert_eq!(asked, [b"/a".to_vec()]);
        }
    }

    /// ada `constructor_string_unterminated_group` (`wpt_urlpattern_tests.cpp:758-776`), in
    /// the form U6a can run: the constructor string parser keeps the "{" in the last
    /// component, and the pattern parser then refuses that component (ada's
    /// `parse_url_pattern` fails in its compile, U6b); a balanced group parses.
    #[test]
    fn constructor_string_unterminated_group() {
        for (input, component) in [
            ("https://example.com/a{", "pathname"),
            ("https://example.com/{", "pathname"),
            ("https://example.com{", "hostname"),
            ("https://example.com:80/a{", "pathname"),
            ("https://example.com/a?q{", "search"),
            ("https://example.com/a#f{", "hash"),
        ] {
            let (got, _) = ctor(input, true);
            let got = got.unwrap();
            let (value, options) = match component {
                "pathname" => (got.pathname, O::PATHNAME),
                "hostname" => (got.hostname, O::HOSTNAME),
                "search" => (got.search, O::DEFAULT),
                _ => (got.hash, O::DEFAULT),
            };
            let value = value.unwrap();
            assert!(value.ends_with(b"{"), "{input}");
            assert_eq!(
                parse_pattern_string(&value, &options, &mut identity),
                Err(ParseError::Invalid),
                "{input}"
            );
        }
        let (got, _) = ctor("https://example.com/a{b}", true);
        let got = got.unwrap();
        assert_eq!(got.hostname, Some(b"example.com".to_vec()));
        assert_eq!(got.pathname, Some(b"/a{b}".to_vec()));
        assert_eq!(
            parts("/a{b}", &O::PATHNAME),
            "FixedText None \"\" \"\" \"/ab\" \"\""
        );
    }
}
