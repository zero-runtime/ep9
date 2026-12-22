// Ported for ep9 from ada-url include/ada/url_pattern_helpers-inl.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url include/ada/url_pattern_helpers.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/url_pattern_helpers.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The URLPattern tokenizer (<https://urlpattern.spec.whatwg.org/#tokenizing>): ada's
//! `token_type`, `token_policy`, `token` and `Tokenizer` (`url_pattern_helpers.h:30-166`), the
//! `Tokenizer` methods (`url_pattern_helpers-inl.h:354-496`) and `tokenize`
//! (`url_pattern_helpers.cpp:617-974`).
//!
//! ```text
//!  tokenize(input bytes, policy) -> token list, the last token "end"
//!    *            asterisk                 { }   open, close
//!    + ?          other-modifier           \x    escaped-char (the value is x; the index is the \)
//!    :name        name (the value is name: ID_Start, then ID_Continue; idna::valid_name_code_point)
//!    (regexp)     regexp (the value is between the parentheses; ASCII only, nested groups
//!                 only as "(?", not empty, not "(?" first)
//!    any other    char (one code point)
//!    an error     strict: the tokenize fails (ada's TypeError)
//!                 lenient: an invalid-char token over the bytes in error, and on
//! ```
//!
//! **Bytes, as ada.** The input is bytes that should be UTF-8 (ada: "All strings must be valid
//! UTF-8"), and the tokenizer decodes it itself, as ada does: a malformed or truncated
//! sequence is one invalid code point of one byte (the byte as its value), so a tokenize always
//! moves on and ends. ada's decode does not refuse an overlong 3- or 4-byte form, an encoded
//! surrogate or a value up to U+13FFFF (`F4 BF BF BF`); the port keeps that, and the name test
//! (`valid_name_code_point`) refuses a surrogate and a value above U+10FFFF. A token's index is
//! a byte offset into the input, and its value a sub-slice of the input.
//!
//! **No panic.** ada asserts that each decode starts inside the input
//! (`url_pattern_helpers-inl.h:356`; the assert is on only with `ADA_DEVELOPMENT_CHECKS`). The
//! `index == len - 1` guards of the 3 branches that read one more code point (`\`, and `\` or
//! `(` in a regexp) count a 1-byte code point, so an overlong `\` or `(` as the last code point
//! (`/a` then `E0 81 9C`) makes a decode at `len`. ada then reads `input[size()]`: it aborts
//! (`out_of_range`) on a trailing `\`, and on a trailing `(` in a regexp it reads the byte after
//! the input (the NUL of a `std::string`). The port reads the byte with `.get()`: a decode at
//! or past the end is an invalid code point of value 0 that moves on by one byte. So the port
//! never panics, its lenient tokens there are not ada's, and the end token's index can be
//! `len + 1` (test `overlong_last_code_point`). Valid UTF-8 never gets here.

use crate::error::ParseError;
use crate::idna::valid_name_code_point;
use crate::unicode::is_ascii;

/// The type of a token (<https://urlpattern.spec.whatwg.org/#token>): ada `token_type`
/// (`url_pattern_helpers.h:30-41`), in ada's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TokenType {
    /// `INVALID_CHAR` (0): a code point in error, in the lenient policy.
    InvalidChar,
    /// `OPEN` (1): `{`.
    Open,
    /// `CLOSE` (2): `}`.
    Close,
    /// `REGEXP` (3): `( ... )`; the value is the text between the parentheses.
    Regexp,
    /// `NAME` (4): `:name`; the value is the name.
    Name,
    /// `CHAR` (5): one code point that is not syntax.
    Char,
    /// `ESCAPED_CHAR` (6): `\` and one code point; the value is that code point.
    EscapedChar,
    /// `OTHER_MODIFIER` (7): `+` or `?`.
    OtherModifier,
    /// `ASTERISK` (8): `*`.
    Asterisk,
    /// `END` (9): the last token, empty, at the end of the input.
    End,
}

impl TokenType {
    /// The name of the type: ada `to_string(token_type)` (`url_pattern_helpers-inl.h:24-49`),
    /// which ada builds only with `ADA_TESTING` or `ADA_LOGGING`; here only in the tests (the
    /// goldens of `tests/support/pattern_syntax.rs` print it).
    #[cfg(test)]
    pub(crate) fn to_str(self) -> &'static str {
        match self {
            TokenType::InvalidChar => "INVALID_CHAR",
            TokenType::Open => "OPEN",
            TokenType::Close => "CLOSE",
            TokenType::Regexp => "REGEXP",
            TokenType::Name => "NAME",
            TokenType::Char => "CHAR",
            TokenType::EscapedChar => "ESCAPED_CHAR",
            TokenType::OtherModifier => "OTHER_MODIFIER",
            TokenType::Asterisk => "ASTERISK",
            TokenType::End => "END",
        }
    }
}

/// The tokenize policy (<https://urlpattern.spec.whatwg.org/#tokenize-policy>): ada
/// `token_policy` (`url_pattern_helpers.h:48-51`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TokenPolicy {
    /// `strict`: an error fails the tokenize (the pattern parser).
    Strict,
    /// `lenient`: an error is an invalid-char token (the constructor string parser).
    Lenient,
}

/// A token (<https://urlpattern.spec.whatwg.org/#tokens>): ada `token`
/// (`url_pattern_helpers.h:54-69`). ada's value is a `string_view` into the input; here a
/// sub-slice of it, so a token is `Copy` and the parsers hand tokens out by value where ada
/// hands out a `token*` into the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Token<'a> {
    /// ada `type`.
    pub(crate) token_type: TokenType,
    /// The byte offset in the input of the first code point the token stands for.
    pub(crate) index: usize,
    /// The code points of the input the token stands for (module docs).
    pub(crate) value: &'a [u8],
}

/// The tokenizer (<https://urlpattern.spec.whatwg.org/#tokenizer>): ada `Tokenizer`
/// (`url_pattern_helpers.h:117-166`).
pub(crate) struct Tokenizer<'a> {
    /// The pattern string.
    input: &'a [u8],
    /// The tokenize policy.
    policy: TokenPolicy,
    /// The tokens so far.
    token_list: Vec<Token<'a>>,
    /// The byte offset of the token that is read now.
    index: usize,
    /// The byte offset after the code point read last.
    next_index: usize,
    /// The code point read last (a `u32`, as ada's `char32_t`: the decode can give a surrogate
    /// or a value above U+10FFFF, module docs).
    code_point: u32,
    /// Whether the code point read last was malformed UTF-8.
    invalid_code_point: bool,
}

impl<'a> Tokenizer<'a> {
    /// A tokenizer of `input` with `policy`: ada's constructor (`url_pattern_helpers.h:119-120`).
    pub(crate) fn new(input: &'a [u8], policy: TokenPolicy) -> Tokenizer<'a> {
        Tokenizer {
            input,
            policy,
            // A token stands for 1 byte or more, but the end token. A long input grows the list.
            token_list: Vec::with_capacity(input.len().min(63) + 1),
            index: 0,
            next_index: 0,
            code_point: 0,
            invalid_code_point: false,
        }
    }

    /// Reads the code point at the next index and moves the next index past it
    /// (<https://urlpattern.spec.whatwg.org/#get-the-next-code-point>): ada
    /// `Tokenizer::get_next_code_point` (`url_pattern_helpers-inl.h:354-433`). A malformed or
    /// truncated sequence is an invalid code point of one byte (module docs).
    pub(crate) fn get_next_code_point(&mut self) {
        self.invalid_code_point = false;
        self.code_point = 0;
        let initial_index = self.next_index;
        // ada asserts next_index < input.size() (module docs, "No panic").
        let Some(&first_byte) = self.input.get(initial_index) else {
            self.invalid_code_point = true;
            self.next_index = initial_index.saturating_add(1);
            return;
        };
        if first_byte & 0x80 == 0 {
            // 1-byte character (ASCII).
            self.next_index = initial_index + 1;
            self.code_point = u32::from(first_byte);
            return;
        }
        let (mut code_point, number_bytes) = if first_byte & 0xE0 == 0xC0 {
            (u32::from(first_byte & 0x1F), 2)
        } else if first_byte & 0xF0 == 0xE0 {
            (u32::from(first_byte & 0x0F), 3)
        } else if first_byte & 0xF8 == 0xF0 {
            (u32::from(first_byte & 0x07), 4)
        } else {
            (0, 0)
        };
        // Invalid leading bytes that still match a multi-byte prefix (C0, C1, F5-F7); an
        // invalid leading byte (a continuation byte, F8-FF); a truncated sequence.
        if (number_bytes == 2 && first_byte < 0xC2)
            || (number_bytes == 4 && first_byte > 0xF4)
            || number_bytes == 0
            || number_bytes + initial_index > self.input.len()
        {
            self.invalid_code_point = true;
            self.code_point = u32::from(first_byte);
            self.next_index = initial_index + 1;
            return;
        }
        for i in initial_index + 1..initial_index + number_bytes {
            let byte = self.input.get(i).copied().unwrap_or_default();
            if byte & 0xC0 != 0x80 {
                self.invalid_code_point = true;
                self.code_point = u32::from(first_byte);
                self.next_index = initial_index + 1;
                return;
            }
            code_point = (code_point << 6) | u32::from(byte & 0x3F);
        }
        self.code_point = code_point;
        self.next_index = initial_index + number_bytes;
    }

    /// Whether the code point read last was malformed UTF-8: ada
    /// `Tokenizer::had_invalid_code_point` (`url_pattern_helpers.h:126`).
    pub(crate) fn had_invalid_code_point(&self) -> bool {
        self.invalid_code_point
    }

    /// Sets the next index to `new_index` and reads the code point there
    /// (<https://urlpattern.spec.whatwg.org/#seek-and-get-the-next-code-point>): ada
    /// `Tokenizer::seek_and_get_next_code_point` (`url_pattern_helpers-inl.h:435-442`).
    pub(crate) fn seek_and_get_next_code_point(&mut self, new_index: usize) {
        self.next_index = new_index;
        self.get_next_code_point();
    }

    /// Appends a token of `token_type` at the tokenizer's index whose value is `value_length`
    /// bytes from `value_position`, and sets the index to `next_position`
    /// (<https://urlpattern.spec.whatwg.org/#add-a-token>): ada `Tokenizer::add_token`
    /// (`url_pattern_helpers-inl.h:444-460`). ada takes the value with `substr`, which clamps
    /// the length to the input; the slice clamps the same way (the callers stay inside it,
    /// but on the overlong input of the module docs: there the value position can be `len`
    /// and the value is empty).
    fn add_token(
        &mut self,
        token_type: TokenType,
        next_position: usize,
        value_position: usize,
        value_length: usize,
    ) {
        debug_assert!(next_position >= value_position);
        let value = self
            .input
            .get(value_position..)
            .map(|rest| rest.get(..value_length).unwrap_or(rest))
            .unwrap_or_default();
        self.token_list.push(Token {
            token_type,
            index: self.index,
            value,
        });
        self.index = next_position;
    }

    /// [`Tokenizer::add_token`] with the length `next_position - value_position`
    /// (<https://urlpattern.spec.whatwg.org/#add-a-token-with-default-length>): ada
    /// `Tokenizer::add_token_with_default_length` (`url_pattern_helpers-inl.h:462-470`). Each
    /// caller has `next_position >= value_position`; a smaller one gives an empty value.
    fn add_token_with_default_length(
        &mut self,
        token_type: TokenType,
        next_position: usize,
        value_position: usize,
    ) {
        let computed_length = next_position.saturating_sub(value_position);
        self.add_token(token_type, next_position, value_position, computed_length);
    }

    /// [`Tokenizer::add_token_with_default_length`] from the index to the next index
    /// (<https://urlpattern.spec.whatwg.org/#add-a-token-with-default-position-and-length>): ada
    /// `Tokenizer::add_token_with_defaults` (`url_pattern_helpers-inl.h:472-478`).
    fn add_token_with_defaults(&mut self, token_type: TokenType) {
        self.add_token_with_default_length(token_type, self.next_index, self.index);
    }

    /// The strict policy fails; the lenient one appends an invalid-char token from
    /// `value_position` to `next_position`
    /// (<https://urlpattern.spec.whatwg.org/#process-a-tokenizing-error>): ada
    /// `Tokenizer::process_tokenizing_error` (`url_pattern_helpers-inl.h:480-496`).
    fn process_tokenizing_error(
        &mut self,
        next_position: usize,
        value_position: usize,
    ) -> Result<(), ParseError> {
        // If tokenizer's policy is "strict", then throw a TypeError.
        if self.policy == TokenPolicy::Strict {
            return Err(ParseError::Invalid);
        }
        self.add_token_with_default_length(TokenType::InvalidChar, next_position, value_position);
        Ok(())
    }
}

/// The token list of `input` with `policy` (<https://urlpattern.spec.whatwg.org/#tokenize>):
/// ada `tokenize` (`url_pattern_helpers.cpp:617-974`). The strict policy fails at the first
/// error; the lenient one never fails (module docs).
pub(crate) fn tokenize(input: &[u8], policy: TokenPolicy) -> Result<Vec<Token<'_>>, ParseError> {
    let mut tokenizer = Tokenizer::new(input, policy);
    let len = input.len();
    // While tokenizer's index is less than tokenizer's input's code point length:
    while tokenizer.index < len {
        // Run seek and get the next code point given tokenizer and tokenizer's index.
        tokenizer.seek_and_get_next_code_point(tokenizer.index);

        // Malformed UTF-8 must not stall the tokenize: an invalid-char token (lenient) or a
        // failure (strict), always with progress.
        if tokenizer.had_invalid_code_point() {
            tokenizer.process_tokenizing_error(tokenizer.next_index, tokenizer.index)?;
            continue;
        }

        let code_point = tokenizer.code_point;
        // If tokenizer's code point is U+002A (*): an asterisk.
        if code_point == u32::from(b'*') {
            tokenizer.add_token_with_defaults(TokenType::Asterisk);
            continue;
        }

        // If tokenizer's code point is U+002B (+) or U+003F (?): an other-modifier.
        if code_point == u32::from(b'+') || code_point == u32::from(b'?') {
            tokenizer.add_token_with_defaults(TokenType::OtherModifier);
            continue;
        }

        // If tokenizer's code point is U+005C (\):
        if code_point == u32::from(b'\\') {
            // If tokenizer's index is equal to tokenizer's input's code point length - 1:
            // process a tokenizing error given tokenizer's next index and index.
            if tokenizer.index == len - 1 {
                tokenizer.process_tokenizing_error(tokenizer.next_index, tokenizer.index)?;
                continue;
            }
            // Let escaped index be tokenizer's next index; get the next code point.
            let escaped_index = tokenizer.next_index;
            tokenizer.get_next_code_point();
            if tokenizer.had_invalid_code_point() {
                tokenizer.process_tokenizing_error(tokenizer.next_index, escaped_index)?;
                continue;
            }
            // An escaped-char from the escaped index to the next index.
            tokenizer.add_token_with_default_length(
                TokenType::EscapedChar,
                tokenizer.next_index,
                escaped_index,
            );
            continue;
        }

        // If tokenizer's code point is U+007B ({): an open.
        if code_point == u32::from(b'{') {
            tokenizer.add_token_with_defaults(TokenType::Open);
            continue;
        }

        // If tokenizer's code point is U+007D (}): a close.
        if code_point == u32::from(b'}') {
            tokenizer.add_token_with_defaults(TokenType::Close);
            continue;
        }

        // If tokenizer's code point is U+003A (:):
        if code_point == u32::from(b':') {
            // Let name position be tokenizer's next index; let name start be name position.
            let mut name_position = tokenizer.next_index;
            let name_start = name_position;
            let mut invalid_name = false;
            // While name position is less than tokenizer's input's code point length:
            while name_position < len {
                tokenizer.seek_and_get_next_code_point(name_position);
                if tokenizer.had_invalid_code_point() {
                    tokenizer.process_tokenizing_error(tokenizer.next_index, name_position)?;
                    invalid_name = true;
                    break;
                }
                // Let first code point be true if name position equals name start.
                let first_code_point = name_position == name_start;
                // If the code point is not a valid name code point, break.
                if !valid_name_code_point(tokenizer.code_point, first_code_point) {
                    break;
                }
                // Set name position to tokenizer's next index.
                name_position = tokenizer.next_index;
            }

            if invalid_name {
                continue;
            }

            // If name position is less than or equal to name start: process a tokenizing
            // error given name start and tokenizer's index.
            if name_position <= name_start {
                tokenizer.process_tokenizing_error(name_start, tokenizer.index)?;
                continue;
            }

            // A name from name start to name position.
            tokenizer.add_token_with_default_length(TokenType::Name, name_position, name_start);
            continue;
        }

        // If tokenizer's code point is U+0028 (():
        if code_point == u32::from(b'(') {
            // Let depth be 1; let regexp position be tokenizer's next index; let regexp start
            // be regexp position; let error be false.
            let mut depth: usize = 1;
            let mut regexp_position = tokenizer.next_index;
            let regexp_start = regexp_position;
            let mut error = false;

            // While regexp position is less than tokenizer's input's code point length:
            while regexp_position < len {
                tokenizer.seek_and_get_next_code_point(regexp_position);
                if tokenizer.had_invalid_code_point() {
                    tokenizer.process_tokenizing_error(tokenizer.next_index, regexp_position)?;
                    error = true;
                    break;
                }

                // If the code point is not ASCII: an error from regexp start.
                if !is_ascii(tokenizer.code_point) {
                    tokenizer.process_tokenizing_error(regexp_start, tokenizer.index)?;
                    error = true;
                    break;
                }

                // If regexp position equals regexp start and the code point is U+003F (?):
                // an error from regexp start.
                if regexp_position == regexp_start && tokenizer.code_point == u32::from(b'?') {
                    tokenizer.process_tokenizing_error(regexp_start, tokenizer.index)?;
                    error = true;
                    break;
                }

                // If tokenizer's code point is U+005C (\):
                if tokenizer.code_point == u32::from(b'\\') {
                    // If regexp position equals the input's code point length - 1: an error.
                    if regexp_position == len - 1 {
                        tokenizer.process_tokenizing_error(regexp_start, tokenizer.index)?;
                        error = true;
                        break;
                    }
                    // Get the next code point.
                    let escaped_index = tokenizer.next_index;
                    tokenizer.get_next_code_point();
                    if tokenizer.had_invalid_code_point() {
                        tokenizer.process_tokenizing_error(tokenizer.next_index, escaped_index)?;
                        error = true;
                        break;
                    }
                    // If the code point is not ASCII: an error from regexp start.
                    if !is_ascii(tokenizer.code_point) {
                        tokenizer.process_tokenizing_error(regexp_start, tokenizer.index)?;
                        error = true;
                        break;
                    }
                    // Set regexp position to tokenizer's next index.
                    regexp_position = tokenizer.next_index;
                    continue;
                }

                // If tokenizer's code point is U+0029 ()):
                if tokenizer.code_point == u32::from(b')') {
                    // Decrement depth by 1; if depth is 0: set regexp position to the next
                    // index and break.
                    depth -= 1;
                    if depth == 0 {
                        regexp_position = tokenizer.next_index;
                        break;
                    }
                } else if tokenizer.code_point == u32::from(b'(') {
                    // Otherwise if the code point is U+0028 ((): increment depth by 1.
                    depth += 1;
                    // If regexp position equals the input's code point length - 1: an error.
                    if regexp_position == len - 1 {
                        tokenizer.process_tokenizing_error(regexp_start, tokenizer.index)?;
                        error = true;
                        break;
                    }
                    // Let temporary position be tokenizer's next index; get the next code
                    // point.
                    let temporary_position = tokenizer.next_index;
                    tokenizer.get_next_code_point();
                    if tokenizer.had_invalid_code_point() {
                        tokenizer
                            .process_tokenizing_error(tokenizer.next_index, temporary_position)?;
                        error = true;
                        break;
                    }
                    // If the code point is not U+003F (?): an error from regexp start.
                    if tokenizer.code_point != u32::from(b'?') {
                        tokenizer.process_tokenizing_error(regexp_start, tokenizer.index)?;
                        error = true;
                        break;
                    }
                    // Set tokenizer's next index to temporary position.
                    tokenizer.next_index = temporary_position;
                }
                // Set regexp position to tokenizer's next index.
                regexp_position = tokenizer.next_index;
            }

            // If error is true continue.
            if error {
                continue;
            }
            // If depth is not zero: an error from regexp start.
            if depth != 0 {
                tokenizer.process_tokenizing_error(regexp_start, tokenizer.index)?;
                continue;
            }
            // Let regexp length be regexp position - regexp start - 1. Depth 0 comes only
            // from the break after a ")" at or after regexp start, so the length is not
            // negative.
            let regexp_length = regexp_position
                .checked_sub(regexp_start)
                .and_then(|n| n.checked_sub(1))
                .unwrap_or_default();
            // If regexp length is zero: an error from regexp start.
            if regexp_length == 0 {
                tokenizer.process_tokenizing_error(regexp_start, tokenizer.index)?;
                continue;
            }
            // A regexp from regexp start with regexp length.
            tokenizer.add_token(
                TokenType::Regexp,
                regexp_position,
                regexp_start,
                regexp_length,
            );
            continue;
        }
        // Otherwise a char.
        tokenizer.add_token_with_defaults(TokenType::Char);
    }
    // An end token, empty, at tokenizer's index.
    tokenizer.add_token_with_default_length(TokenType::End, tokenizer.index, tokenizer.index);
    Ok(tokenizer.token_list)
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

    /// The token list as `TYPE:index"value"` words (the golden form of
    /// `tests/support/pattern_syntax.rs`), or `ERR`.
    fn show(input: &[u8], policy: TokenPolicy) -> String {
        match tokenize(input, policy) {
            Err(ParseError::Invalid) => "ERR".to_string(),
            Ok(tokens) => tokens
                .iter()
                .map(|t| {
                    format!(
                        "{}:{}\"{}\"",
                        t.token_type.to_str(),
                        t.index,
                        t.value.escape_ascii()
                    )
                })
                .collect::<Vec<_>>()
                .join(" "),
        }
    }

    /// ada wpt_urlpattern_tests `parser_tokenize_basic_tests` (`wpt_urlpattern_tests.cpp:385-389`).
    #[test]
    fn parser_tokenize_basic_tests() {
        assert!(tokenize(b"*", TokenPolicy::Strict).is_ok());
        assert_eq!(show(b"*", TokenPolicy::Strict), "ASTERISK:0\"*\" END:1\"\"");
    }

    /// ada `parser_tokenize_malformed_utf8_progress` (`wpt_urlpattern_tests.cpp:391-410`).
    #[test]
    fn parser_tokenize_malformed_utf8_progress() {
        let malformed = b"\x80*";
        assert_eq!(
            tokenize(malformed, TokenPolicy::Strict),
            Err(ParseError::Invalid)
        );
        let lenient = tokenize(malformed, TokenPolicy::Lenient).unwrap();
        assert!(lenient.len() >= 3);
        assert_eq!(lenient[0].token_type, TokenType::InvalidChar);
        assert_eq!(lenient[0].value.len(), 1);
        assert_eq!(lenient[1].token_type, TokenType::Asterisk);
        assert_eq!(lenient.last().unwrap().token_type, TokenType::End);
    }

    /// ada `tokenizer_advances_after_invalid_utf8_byte` (`wpt_urlpattern_tests.cpp:412-427`).
    #[test]
    fn tokenizer_advances_after_invalid_utf8_byte() {
        let malformed = b"\x80*";
        let mut tokenizer = Tokenizer::new(malformed, TokenPolicy::Lenient);
        tokenizer.seek_and_get_next_code_point(0);
        assert!(tokenizer.had_invalid_code_point());
        // This second decode only succeeds if the first call made forward progress.
        tokenizer.get_next_code_point();
        assert!(!tokenizer.had_invalid_code_point());
        assert_eq!(tokenizer.code_point, u32::from(b'*'));
    }

    /// ada `malformed_utf8_large_payload_no_nonprogress` (`wpt_urlpattern_tests.cpp:429-450`).
    #[test]
    fn malformed_utf8_large_payload_no_nonprogress() {
        const PAYLOAD_SIZE: usize = 100_000;
        let payload = vec![0x80u8; PAYLOAD_SIZE];
        let result = tokenize(&payload, TokenPolicy::Lenient).unwrap();
        assert!(result.len() >= 2);
        let (end, rest) = result.split_last().unwrap();
        let mut invalid_bytes = 0;
        for token in rest {
            assert_eq!(token.token_type, TokenType::InvalidChar);
            invalid_bytes += token.value.len();
        }
        assert_eq!(invalid_bytes, PAYLOAD_SIZE);
        assert_eq!(end.token_type, TokenType::End);
        assert_eq!(end.index, PAYLOAD_SIZE);
    }

    /// Each token type, read from ada's `tokenize` (`url_pattern_helpers.cpp:640-964`).
    #[test]
    fn token_types() {
        let s = TokenPolicy::Strict;
        assert_eq!(show(b"", s), "END:0\"\"");
        assert_eq!(
            show(b"/a+?{}", s),
            "CHAR:0\"/\" CHAR:1\"a\" OTHER_MODIFIER:2\"+\" OTHER_MODIFIER:3\"?\" OPEN:4\"{\" \
             CLOSE:5\"}\" END:6\"\""
        );
        // An escaped-char: the index is the backslash, the value the code point after it.
        assert_eq!(
            show(b"\\:x", s),
            "ESCAPED_CHAR:0\":\" CHAR:2\"x\" END:3\"\""
        );
        assert_eq!(
            show("\\é".as_bytes(), s),
            "ESCAPED_CHAR:0\"\\xc3\\xa9\" END:3\"\""
        );
        // A name: ID_Start then ID_Continue; it stops at the first code point that is not.
        assert_eq!(
            show(b":foo-bar", s),
            "NAME:0\"foo\" CHAR:4\"-\" CHAR:5\"b\" CHAR:6\"a\" CHAR:7\"r\" END:8\"\""
        );
        assert_eq!(show(b":$_1", s), "NAME:0\"$_1\" END:4\"\"");
        assert_eq!(
            show(":café".as_bytes(), s),
            "NAME:0\"caf\\xc3\\xa9\" END:6\"\""
        );
        // A regexp: the text between the parentheses; a nested group starts with "(?".
        assert_eq!(show(b"(a|b)", s), "REGEXP:0\"a|b\" END:5\"\"");
        assert_eq!(
            show(b"(a(?:b))c", s),
            "REGEXP:0\"a(?:b)\" CHAR:8\"c\" END:9\"\""
        );
        assert_eq!(show(b"(\\))", s), "REGEXP:0\"\\\\)\" END:4\"\"");
        assert_eq!(show(b"*", s), "ASTERISK:0\"*\" END:1\"\"");
    }

    /// The errors of the tokenizer: the strict policy fails, the lenient one makes an
    /// invalid-char token over the bytes ada names and goes on after them.
    #[test]
    fn errors_in_both_policies() {
        let l = TokenPolicy::Lenient;
        for input in [
            &b"\\"[..],
            b"a\\",
            b":",
            b"::",
            b":1",
            b"(",
            b"()",
            b"(?a)",
            b"(a",
            b"(a(b))",
            b"(a(",
            b"(a\\",
            "(é)".as_bytes(),
            "(\\é)".as_bytes(),
            b"\xc3",
            b"\xc3(",
            b"\xf5\x80\x80\x80",
            b"\xc0\xaf",
            b"(\x80)",
            b"\\\x80",
            b":\x80",
        ] {
            assert_eq!(
                tokenize(input, TokenPolicy::Strict),
                Err(ParseError::Invalid),
                "{:?}",
                input.escape_ascii().to_string()
            );
        }
        // A backslash at the end: one invalid-char of it.
        assert_eq!(
            show(b"a\\", l),
            "CHAR:0\"a\" INVALID_CHAR:1\"\\\\\" END:2\"\""
        );
        // A colon with no name: one invalid-char of the colon.
        assert_eq!(show(b"::a", l), "INVALID_CHAR:0\":\" NAME:1\"a\" END:3\"\"");
        // A regexp in error: one invalid-char of the "(", then the rest as tokens.
        assert_eq!(show(b"()", l), "INVALID_CHAR:0\"(\" CHAR:1\")\" END:2\"\"");
        assert_eq!(show(b"(a", l), "INVALID_CHAR:0\"(\" CHAR:1\"a\" END:2\"\"");
        assert_eq!(
            show(b"(?a)", l),
            "INVALID_CHAR:0\"(\" OTHER_MODIFIER:1\"?\" CHAR:2\"a\" CHAR:3\")\" END:4\"\""
        );
        assert_eq!(
            show(b"(a(b))", l),
            "INVALID_CHAR:0\"(\" CHAR:1\"a\" REGEXP:2\"b\" CHAR:5\")\" END:6\"\""
        );
        // Malformed UTF-8 in a name or a regexp: the invalid-char is the bad byte itself, at
        // the tokenizer's index (the ":" or the "("), and the tokenize goes on after the bad
        // byte (the bytes before it in the regexp are skipped).
        assert_eq!(show(b":\x80", l), "INVALID_CHAR:0\"\\x80\" END:2\"\"");
        assert_eq!(
            show(b"(a\xc3)", l),
            "INVALID_CHAR:0\"\\xc3\" CHAR:3\")\" END:4\"\""
        );
        // An escape of a malformed byte: the invalid-char is the byte after the backslash,
        // at the tokenizer's index (the backslash).
        assert_eq!(show(b"\\\x80", l), "INVALID_CHAR:0\"\\x80\" END:2\"\"");
    }

    /// ada's UTF-8 decode (`url_pattern_helpers-inl.h:354-433`): it takes an overlong 3-byte
    /// form, an encoded surrogate and a 4-byte value above U+10FFFF; it refuses C0, C1, F5-FF,
    /// a lone continuation byte and a truncated sequence, one byte at a time.
    #[test]
    fn utf8_decode_as_ada() {
        let cases: &[(&[u8], u32, bool, usize)] = &[
            (b"a", 0x61, false, 1),
            ("é".as_bytes(), 0xE9, false, 2),
            ("€".as_bytes(), 0x20AC, false, 3),
            ("😀".as_bytes(), 0x1F600, false, 4),
            (b"\xe0\x80\xaf", 0x2F, false, 3),
            (b"\xed\xa0\x80", 0xD800, false, 3),
            (b"\xf4\x90\x80\x80", 0x11_0000, false, 4),
            (b"\xf4\xbf\xbf\xbf", 0x13_FFFF, false, 4),
            (b"\xc0\xaf", 0xC0, true, 1),
            (b"\xc1\xbf", 0xC1, true, 1),
            (b"\xf5\x80\x80\x80", 0xF5, true, 1),
            (b"\xf8", 0xF8, true, 1),
            (b"\xff", 0xFF, true, 1),
            (b"\x80", 0x80, true, 1),
            (b"\xe2\x82", 0xE2, true, 1),
            (b"\xe2\x28\xa1", 0xE2, true, 1),
        ];
        for &(input, code_point, invalid, next) in cases {
            let mut t = Tokenizer::new(input, TokenPolicy::Lenient);
            t.seek_and_get_next_code_point(0);
            let what = input.escape_ascii().to_string();
            assert_eq!(t.code_point, code_point, "{what}");
            assert_eq!(t.had_invalid_code_point(), invalid, "{what}");
            assert_eq!(t.next_index, next, "{what}");
        }
        // A surrogate and a value above U+10FFFF are not name code points.
        assert_eq!(
            show(b":\xed\xa0\x80", TokenPolicy::Lenient),
            "INVALID_CHAR:0\":\" CHAR:1\"\\xed\\xa0\\x80\" END:4\"\""
        );
        // A decode at or past the end (the overlong input of the module docs makes one, test
        // `overlong_last_code_point`): invalid, one byte on.
        let mut t = Tokenizer::new(b"a", TokenPolicy::Lenient);
        t.seek_and_get_next_code_point(1);
        assert!(t.had_invalid_code_point());
        assert_eq!((t.code_point, t.next_index), (0, 2));
        t.seek_and_get_next_code_point(usize::MAX);
        assert_eq!(t.next_index, usize::MAX);
    }

    /// An overlong `\` or `(` as the last code point (module docs, "No panic"): the guard
    /// `index == len - 1` counts one byte, so the next decode is at `len`. The strict policy
    /// fails; the lenient one gives an empty invalid-char and an end token at `len + 1`. ada
    /// v4.1.1 reads past the input here (the probes of the ada driver): on a trailing `\` it
    /// aborts (on `(a` + an overlong `\` its strict tokenize fails first, as here); on `(a` + an
    /// overlong `(` its strict tokenize fails, and its lenient one gives `INVALID_CHAR:0"("
    /// CHAR:1"a" INVALID_CHAR:2"\xe0\x80\xa8" END:5""`. So these lines pin the port, not ada.
    /// An overlong `\` before the last code point stays inside the input and gives ada's tokens.
    #[test]
    fn overlong_last_code_point() {
        let l = TokenPolicy::Lenient;
        let cases: &[(&[u8], &str)] = &[
            // `/a` + an overlong 3-byte `\` (E0 81 9C), then a 4-byte one (F0 80 81 9C).
            (
                b"/a\xe0\x81\x9c",
                "CHAR:0\"/\" CHAR:1\"a\" INVALID_CHAR:2\"\" END:6\"\"",
            ),
            (
                b"/a\xf0\x80\x81\x9c",
                "CHAR:0\"/\" CHAR:1\"a\" INVALID_CHAR:2\"\" END:7\"\"",
            ),
            // `(a` + an overlong `\` (the regexp's `\` branch), then `(` (its `(` branch).
            (b"(a\xe0\x81\x9c", "INVALID_CHAR:0\"\" END:6\"\""),
            (b"(a\xe0\x80\xa8", "INVALID_CHAR:0\"\" END:6\"\""),
        ];
        for &(input, lenient) in cases {
            let what = input.escape_ascii().to_string();
            assert_eq!(
                tokenize(input, TokenPolicy::Strict),
                Err(ParseError::Invalid),
                "{what}"
            );
            assert_eq!(show(input, l), lenient, "{what}");
            let tokens = tokenize(input, l).unwrap();
            assert_eq!(tokens.last().unwrap().index, input.len() + 1, "{what}");
        }
        // Not last: the escaped-char of ada (`ESCAPED_CHAR:2"b" END:6""` from the ada driver).
        assert_eq!(
            show(b"/a\xe0\x81\x9cb", l),
            "CHAR:0\"/\" CHAR:1\"a\" ESCAPED_CHAR:2\"b\" END:6\"\""
        );
    }
}
