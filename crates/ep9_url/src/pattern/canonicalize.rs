// Ported for ep9 from ada-url include/ada/url_pattern_helpers.h at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// Ported for ep9 from ada-url src/url_pattern_helpers.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! The canonicalizers of URLPattern and the string helpers of "process a URLPatternInit": ada
//! `url_pattern_helpers.cpp:212-615` and `:976-1075` (declared at `url_pattern_helpers.h:274-326,
//! 346-347`).
//!
//! ```text
//!  canonicalize_protocol         scheme code points, lowercased; a special scheme as it is
//!  canonicalize_username         percent-encode, userinfo set
//!  canonicalize_password         percent-encode, userinfo set
//!  canonicalize_hostname         simple and not IPv4-shaped: as it is; else set_hostname on
//!                                "https://dummy.test" (IPv4, IDNA)
//!  canonicalize_ipv6_hostname    [ ] : and hex digits only, lowercased
//!  canonicalize_port             the leading digits, leading zeros cut, at most 65535
//!  canonicalize_port_with_protocol  the leading digits as a u16; a special default port -> ""
//!  canonicalize_pathname         simple: as it is; else set_pathname on "https://dummy.invalid/"
//!  canonicalize_opaque_pathname  tabs and newlines out, percent-encode, C0 control set
//!  canonicalize_search           tabs and newlines out, percent-encode, special-query set
//!  canonicalize_hash             tabs and newlines out, percent-encode, fragment set
//!  process_base_url_string, escape_pattern_string, is_absolute_pathname, is_ipv6_address
//! ```
//!
//! Each canonicalizer is an encoding callback of the pattern parser (ada's
//! `url_pattern_encoding_callback`): a string in, the canonical string or ada's type error out.
//! Every result is ASCII. The 2 that parse a URL (`dummy.test`, `dummy.invalid`) use the URL
//! parser and setters of this crate, with the default options (ada's `parse<url_aggregator>`).
//!
//! **No panic.** ada asserts that the dummy URL parses (it does: a constant), and that the input
//! of `escape_pattern_string` is ASCII; the port escapes the bytes the same way either way.

use super::init::ProcessType;
use crate::character_sets::{
    C0_CONTROL_PERCENT_ENCODE, FRAGMENT_PERCENT_ENCODE, SPECIAL_QUERY_PERCENT_ENCODE,
    USERINFO_PERCENT_ENCODE,
};
use crate::checkers;
use crate::error::ParseError;
use crate::helpers;
use crate::scheme;
use crate::tables;
use crate::unicode;

/// A byte of a scheme: `a-z`, `A-Z`, `0-9`, `+`, `-`, `.` (ada `CHAR_SCHEME`,
/// `url_pattern_helpers.cpp:215`).
const CHAR_SCHEME: u8 = 1;
/// An uppercase letter, which a canonical scheme lowercases (ada `CHAR_UPPER`, `:216`).
const CHAR_UPPER: u8 = 2;
/// A byte of a simple hostname: `a-z`, `0-9`, `-`, `.` (ada `CHAR_SIMPLE_HOSTNAME`, `:217`).
const CHAR_SIMPLE_HOSTNAME: u8 = 4;
/// A byte of a simple pathname: `a-z`, `A-Z`, `0-9`, `/`, `-`, `_`, `~`; not `.`, which a dot
/// segment may need (ada `CHAR_SIMPLE_PATHNAME`, `:218-219`).
const CHAR_SIMPLE_PATHNAME: u8 = 8;

/// ada's `char_class_table` (`url_pattern_helpers.cpp:221-237`): the flags above for each byte.
const CHAR_CLASS_TABLE: [u8; 256] = tables::build!(u8, 0, |c| {
    if c.is_ascii_lowercase() || c.is_ascii_digit() {
        CHAR_SCHEME | CHAR_SIMPLE_HOSTNAME | CHAR_SIMPLE_PATHNAME
    } else if c.is_ascii_uppercase() {
        CHAR_SCHEME | CHAR_UPPER | CHAR_SIMPLE_PATHNAME
    } else if c == b'+' {
        CHAR_SCHEME
    } else if c == b'-' {
        CHAR_SCHEME | CHAR_SIMPLE_HOSTNAME | CHAR_SIMPLE_PATHNAME
    } else if c == b'.' {
        CHAR_SCHEME | CHAR_SIMPLE_HOSTNAME
    } else if tables::has(b"/_~", c) {
        CHAR_SIMPLE_PATHNAME
    } else {
        0
    }
});

/// The flags of `c` in [`CHAR_CLASS_TABLE`].
fn char_class(c: u8) -> u8 {
    tables::at(&CHAR_CLASS_TABLE, c)
}

/// <https://urlpattern.spec.whatwg.org/#canonicalize-a-protocol>: ada `canonicalize_protocol`
/// (`url_pattern_helpers.cpp:240-283`). One trailing `:` is cut; a special scheme is kept as it
/// is; otherwise a letter, then scheme bytes, lowercased.
pub(crate) fn canonicalize_protocol(input: &[u8]) -> Result<Vec<u8>, ParseError> {
    if input.is_empty() {
        return Ok(Vec::new());
    }
    let input = match input.strip_suffix(b":") {
        // A bare ":" is not a scheme (ada #1283).
        Some([]) => return Err(ParseError::Invalid),
        Some(stripped) => stripped,
        None => input,
    };
    // Fast path: special schemes are already canonical.
    if scheme::is_special(input) {
        return Ok(input.to_vec());
    }
    // The first byte must be a letter (not +, -, . or a digit).
    let Some((&first, rest)) = input.split_first() else {
        return Err(ParseError::Invalid);
    };
    let first_flags = char_class(first);
    if first_flags & CHAR_SCHEME == 0
        || matches!(first, b'+' | b'-' | b'.')
        || first.is_ascii_digit()
    {
        return Err(ParseError::Invalid);
    }
    let mut needs_lowercase = first_flags & CHAR_UPPER;
    for &c in rest {
        let flags = char_class(c);
        if flags & CHAR_SCHEME == 0 {
            return Err(ParseError::Invalid);
        }
        needs_lowercase |= flags & CHAR_UPPER;
    }
    let mut result = input.to_vec();
    if needs_lowercase != 0 {
        unicode::to_lower_ascii(&mut result);
    }
    Ok(result)
}

/// The userinfo percent-encoding of ada's `canonicalize_username` and `canonicalize_password`
/// (`url_pattern_helpers.cpp:285-319`, the same body).
fn encode_userinfo(input: &[u8]) -> Vec<u8> {
    if input.is_empty() {
        return Vec::new();
    }
    // Percent-encode from the first byte that needs it; none: the input as it is.
    let idx = unicode::percent_encode_index(input, &USERINFO_PERCENT_ENCODE);
    if idx == input.len() {
        return input.to_vec();
    }
    unicode::percent_encode_from(input, &USERINFO_PERCENT_ENCODE, idx)
}

/// <https://urlpattern.spec.whatwg.org/#canonicalize-a-username>: ada `canonicalize_username`
/// (`url_pattern_helpers.cpp:285-301`). It does not fail.
pub(crate) fn canonicalize_username(input: &[u8]) -> Result<Vec<u8>, ParseError> {
    Ok(encode_userinfo(input))
}

/// <https://urlpattern.spec.whatwg.org/#canonicalize-a-password>: ada `canonicalize_password`
/// (`url_pattern_helpers.cpp:303-319`). It does not fail.
pub(crate) fn canonicalize_password(input: &[u8]) -> Result<Vec<u8>, ParseError> {
    Ok(encode_userinfo(input))
}

/// <https://urlpattern.spec.whatwg.org/#canonicalize-a-hostname>: ada `canonicalize_hostname`
/// (`url_pattern_helpers.cpp:321-361`). A simple hostname that is not IPv4-shaped is canonical
/// as it is (an ASCII `xn--` label too: domain-to-ASCII with beStrict false keeps it); any
/// other goes through the hostname setter of `https://dummy.test` (IPv4, IDNA), whose failure
/// is the error.
pub(crate) fn canonicalize_hostname(input: &[u8]) -> Result<Vec<u8>, ParseError> {
    if input.is_empty() {
        return Ok(Vec::new());
    }
    let needs_processing = input
        .iter()
        .any(|&c| char_class(c) & CHAR_SIMPLE_HOSTNAME == 0);
    if !needs_processing && !checkers::is_ipv4(input) {
        return Ok(input.to_vec());
    }
    // The protocol must be special, or the hostname would not go through IDNA. ada asserts the
    // parse (a constant URL).
    let mut url = crate::parse(b"https://dummy.test", None)?;
    if !url.set_hostname(input) {
        return Err(ParseError::Invalid);
    }
    Ok(url.get_hostname().to_vec())
}

/// <https://urlpattern.spec.whatwg.org/#canonicalize-an-ipv6-hostname>: ada
/// `canonicalize_ipv6_hostname` (`url_pattern_helpers.cpp:363-378`): only `[`, `]`, `:` and
/// hex digits, ASCII-lowercased.
pub(crate) fn canonicalize_ipv6_hostname(input: &[u8]) -> Result<Vec<u8>, ParseError> {
    if input
        .iter()
        .any(|&c| c != b'[' && c != b']' && c != b':' && !c.is_ascii_hexdigit())
    {
        return Err(ParseError::Invalid);
    }
    let mut hostname = input.to_vec();
    unicode::to_lower_ascii(&mut hostname);
    Ok(hostname)
}

/// The leading run of ASCII digits of `input` with its tabs and newlines removed, or `None`
/// when it is empty after the removal (`Some` of an empty run: the first byte is not a digit).
/// The common start of ada's 2 port canonicalizers (`url_pattern_helpers.cpp:387-404,
/// 447-464`).
fn leading_digits(input: &[u8]) -> Option<Vec<u8>> {
    let mut trimmed = input.to_vec();
    helpers::remove_ascii_tab_or_newline(&mut trimmed);
    if trimmed.is_empty() {
        return None;
    }
    let digits = trimmed.iter().take_while(|c| c.is_ascii_digit()).count();
    trimmed.truncate(digits);
    Some(trimmed)
}

/// <https://urlpattern.spec.whatwg.org/#canonicalize-a-port>: ada `canonicalize_port`
/// (`url_pattern_helpers.cpp:380-431`). The leading digits, read as the URL parser's port state
/// reads them: leading zeros are part of the number (`0080` is `80`, all zeros is `0`), and at
/// most 65535. Text after the digits is dropped.
pub(crate) fn canonicalize_port(port_value: &[u8]) -> Result<Vec<u8>, ParseError> {
    if port_value.is_empty() {
        return Ok(Vec::new());
    }
    let Some(digits_to_parse) = leading_digits(port_value) else {
        return Ok(Vec::new());
    };
    // The input should start with a digit.
    if digits_to_parse.is_empty() {
        return Err(ParseError::Invalid);
    }
    // Only the significant digits count toward the 5-digit maximum.
    let Some(first_significant) = digits_to_parse.iter().position(|&c| c != b'0') else {
        return Ok(b"0".to_vec());
    };
    let significant = digits_to_parse.get(first_significant..).unwrap_or_default();
    // More than 5 digits is out of range; 5 digits compare with "65535" as text.
    if significant.len() > 5 || (significant.len() == 5 && significant > b"65535".as_slice()) {
        return Err(ParseError::Invalid);
    }
    Ok(significant.to_vec())
}

/// <https://urlpattern.spec.whatwg.org/#canonicalize-a-port> with the protocol: ada
/// `canonicalize_port_with_protocol` (`url_pattern_helpers.cpp:433-491`). The leading digits
/// as a `u16` (ada's `std::from_chars`: leading zeros are fine, a value over 65535 fails); the
/// default port of a special protocol gives the empty string. An empty protocol is `fake`, and
/// one trailing `:` of the protocol is cut.
pub(crate) fn canonicalize_port_with_protocol(
    port_value: &[u8],
    protocol: &[u8],
) -> Result<Vec<u8>, ParseError> {
    if port_value.is_empty() {
        return Ok(Vec::new());
    }
    let protocol: &[u8] = if protocol.is_empty() {
        b"fake"
    } else {
        protocol.strip_suffix(b":").unwrap_or(protocol)
    };
    let Some(digits_to_parse) = leading_digits(port_value) else {
        return Ok(Vec::new());
    };
    if digits_to_parse.is_empty() {
        return Err(ParseError::Invalid);
    }
    // std::from_chars into a uint16_t: result_out_of_range above 65535.
    let mut parsed_port: u16 = 0;
    for &c in &digits_to_parse {
        parsed_port = parsed_port
            .checked_mul(10)
            .and_then(|p| p.checked_add(u16::from(c - b'0')))
            .ok_or(ParseError::Invalid)?;
    }
    // The default port of a special scheme gives the empty string.
    let default_port = scheme::get_special_port(protocol);
    if default_port != 0 && default_port == parsed_port {
        return Ok(Vec::new());
    }
    Ok(parsed_port.to_string().into_bytes())
}

/// <https://urlpattern.spec.whatwg.org/#canonicalize-a-pathname>: ada `canonicalize_pathname`
/// (`url_pattern_helpers.cpp:493-546`). A simple pathname (no `.`) is canonical as it is; any
/// other is set as the path of `https://dummy.invalid/` (path state override: `?` and `#` are
/// path code points, `\` is `/`, dot segments go), behind `/-` when it does not start with `/`
/// (cut off again after).
pub(crate) fn canonicalize_pathname(input: &[u8]) -> Result<Vec<u8>, ParseError> {
    if input.is_empty() {
        return Ok(Vec::new());
    }
    let needs_processing = input
        .iter()
        .any(|&c| char_class(c) & CHAR_SIMPLE_PATHNAME == 0);
    if !needs_processing {
        return Ok(input.to_vec());
    }
    let leading_slash = input.starts_with(b"/");
    let mut modified_value = Vec::new();
    if !leading_slash {
        modified_value.extend_from_slice(b"/-");
    }
    modified_value.extend_from_slice(input);
    // ada asserts the parse (a constant URL).
    let mut url = crate::parse(b"https://dummy.invalid/", None)?;
    if !url.set_pathname(&modified_value) {
        return Err(ParseError::Invalid);
    }
    let pathname = url.get_pathname();
    if !leading_slash {
        // Dot segments ("../../") can leave "/", shorter than the "/-" to cut.
        return match pathname.get(2..) {
            Some(rest) => Ok(rest.to_vec()),
            None => Err(ParseError::Invalid),
        };
    }
    Ok(pathname.to_vec())
}

/// <https://urlpattern.spec.whatwg.org/#canonicalize-an-opaque-pathname>: ada
/// `canonicalize_opaque_pathname` (`url_pattern_helpers.cpp:548-559`): the opaque-path state,
/// with no authority and no dot segments (ada #1351). It does not fail.
pub(crate) fn canonicalize_opaque_pathname(input: &[u8]) -> Result<Vec<u8>, ParseError> {
    if input.is_empty() {
        return Ok(Vec::new());
    }
    let mut value = input.to_vec();
    helpers::remove_ascii_tab_or_newline(&mut value);
    Ok(unicode::percent_encode(&value, &C0_CONTROL_PERCENT_ENCODE).into_owned())
}

/// Tabs and newlines out, then percent-encoding with `set` from the first byte that needs it:
/// the body of ada's `canonicalize_search` and `canonicalize_hash`
/// (`url_pattern_helpers.cpp:561-615`).
fn encode_query_or_fragment(input: &[u8], set: &[u8; 32]) -> Vec<u8> {
    if input.is_empty() {
        return Vec::new();
    }
    let mut new_value = input.to_vec();
    helpers::remove_ascii_tab_or_newline(&mut new_value);
    if new_value.is_empty() {
        return new_value;
    }
    let idx = unicode::percent_encode_index(&new_value, set);
    if idx == new_value.len() {
        return new_value;
    }
    unicode::percent_encode_from(&new_value, set, idx)
}

/// <https://urlpattern.spec.whatwg.org/#canonicalize-a-search>: ada `canonicalize_search`
/// (`url_pattern_helpers.cpp:561-587`), with the special-query set (the spec's dummy URL is
/// special; ada #1351). A leading `?` is a query code point here: "process a search" cuts the
/// delimiter, not this step. It does not fail.
pub(crate) fn canonicalize_search(input: &[u8]) -> Result<Vec<u8>, ParseError> {
    Ok(encode_query_or_fragment(
        input,
        &SPECIAL_QUERY_PERCENT_ENCODE,
    ))
}

/// <https://urlpattern.spec.whatwg.org/#canonicalize-a-hash>: ada `canonicalize_hash`
/// (`url_pattern_helpers.cpp:589-615`), with the fragment set. A leading `#` is a fragment code
/// point here. It does not fail.
pub(crate) fn canonicalize_hash(input: &[u8]) -> Result<Vec<u8>, ParseError> {
    Ok(encode_query_or_fragment(input, &FRAGMENT_PERCENT_ENCODE))
}

/// Whether ada escapes `c` in a pattern string: its table of `+ * ? : { } ( ) \`
/// (`url_pattern_helpers.cpp:976-988`).
fn should_escape_pattern_char(c: u8) -> bool {
    matches!(
        c,
        b'+' | b'*' | b'?' | b':' | b'{' | b'}' | b'(' | b')' | b'\\'
    )
}

/// `input` with a `\` before each pattern syntax character
/// (<https://urlpattern.spec.whatwg.org/#escape-a-pattern-string>): ada `escape_pattern_string`
/// (`url_pattern_helpers.cpp:990-1013`). ada asserts the input is ASCII (module docs).
pub(crate) fn escape_pattern_string(input: &[u8]) -> Vec<u8> {
    let mut result = Vec::new();
    // ada reserves twice the input (the most escapes); a size hint only.
    let _ = result.try_reserve(input.len().saturating_mul(2));
    for &c in input {
        if should_escape_pattern_char(c) {
            result.push(b'\\');
        }
        result.push(c);
    }
    result
}

/// <https://urlpattern.spec.whatwg.org/#process-a-base-url-string>: ada
/// `process_base_url_string` (`url_pattern_helpers.cpp:1049-1057`): the input as it is for the
/// type "url", escaped as a pattern string for "pattern".
pub(crate) fn process_base_url_string(input: &[u8], process_type: ProcessType) -> Vec<u8> {
    match process_type {
        ProcessType::Url => input.to_vec(),
        ProcessType::Pattern => escape_pattern_string(input),
    }
}

/// <https://urlpattern.spec.whatwg.org/#is-an-absolute-pathname>: ada `is_absolute_pathname`
/// (`url_pattern_helpers.cpp:1059-1075`): starts with `/`; for the type "pattern" also `\/` and
/// `{/`.
pub(crate) fn is_absolute_pathname(input: &[u8], process_type: ProcessType) -> bool {
    match input {
        [] => false,
        [b'/', ..] => true,
        _ if process_type == ProcessType::Url => false,
        [b'\\' | b'{', b'/', ..] => true,
        _ => false,
    }
}

/// <https://urlpattern.spec.whatwg.org/#hostname-pattern-is-an-ipv6-address>: ada
/// `is_ipv6_address` (`url_pattern_helpers.cpp:165-178`): at least 2 bytes, and `[`, `{[` or
/// `\[` first.
pub(crate) fn is_ipv6_address(input: &[u8]) -> bool {
    input.len() >= 2
        && (input.starts_with(b"[") || input.starts_with(b"{[") || input.starts_with(b"\\["))
}

#[cfg(test)]
#[allow(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "test code: a failed check panics"
)]
mod tests {
    use super::*;

    fn ok(r: Result<Vec<u8>, ParseError>) -> String {
        match r {
            Ok(v) => String::from_utf8(v).unwrap(),
            Err(ParseError::Invalid) => "ERR".to_string(),
        }
    }

    /// ada `canonicalize_protocol`: the empty string, `:` cut once, special schemes, the first
    /// byte rule, lowercasing (ada #1283: a bare `:` fails).
    #[test]
    fn protocols() {
        for (input, want) in [
            ("", ""),
            (":", "ERR"),
            ("::", "ERR"),
            ("http:", "http"),
            ("https", "https"),
            ("HTTP", "http"),
            ("a+b-c.d", "a+b-c.d"),
            ("AbC1", "abc1"),
            ("1a", "ERR"),
            ("+a", "ERR"),
            ("-a", "ERR"),
            (".a", "ERR"),
            ("a b", "ERR"),
            ("a_b", "ERR"),
            ("\u{e9}", "ERR"),
        ] {
            assert_eq!(
                ok(canonicalize_protocol(input.as_bytes())),
                want,
                "{input:?}"
            );
        }
    }

    /// ada `canonicalize_hostname` and `canonicalize_ipv6_hostname` (ada's test
    /// `hostname_ipv4_and_idna_canonicalization`, `wpt_urlpattern_tests.cpp:481-530`, on the
    /// canonicalizer).
    #[test]
    fn hostnames() {
        for (input, want) in [
            ("", ""),
            ("example.com", "example.com"),
            ("0", "0.0.0.0"),
            ("0x7f.1", "127.0.0.1"),
            ("xn--a", "xn--a"),
            ("XN--A", "xn--a"),
            ("EXAMPLE.com", "example.com"),
            ("b\u{fc}cher.de", "xn--bcher-kva.de"),
            ("a b", "ERR"),
            ("a%2", "ERR"),
        ] {
            assert_eq!(
                ok(canonicalize_hostname(input.as_bytes())),
                want,
                "{input:?}"
            );
        }
        assert_eq!(ok(canonicalize_ipv6_hostname(b"[::AB]")), "[::ab]");
        assert_eq!(ok(canonicalize_ipv6_hostname(b"")), "");
        assert_eq!(ok(canonicalize_ipv6_hostname(b"[::g]")), "ERR");
    }

    /// ada `canonicalize_port` (ada's test `port_leading_zeros_canonicalization`,
    /// `wpt_urlpattern_tests.cpp:532-557`, on the canonicalizer) and
    /// `canonicalize_port_with_protocol`.
    #[test]
    fn ports() {
        for (input, want) in [
            ("80", "80"),
            ("0080", "80"),
            ("065535", "65535"),
            ("0000001", "1"),
            ("0000000000000", "0"),
            ("0", "0"),
            ("065536", "ERR"),
            ("100000", "ERR"),
            ("8\t0", "80"),
            ("\t\n", ""),
            ("", ""),
            ("80a", "80"),
            ("a80", "ERR"),
        ] {
            assert_eq!(ok(canonicalize_port(input.as_bytes())), want, "{input:?}");
        }
        for (input, protocol, want) in [
            ("80", "http", ""),
            ("80", "http:", ""),
            ("0080", "http", ""),
            ("443", "https", ""),
            ("0", "file", "0"),
            ("80", "", "80"),
            ("21", "ftp", ""),
            ("0000000000065535", "x", "65535"),
            ("65536", "x", "ERR"),
            ("8x", "http", "8"),
            ("x8", "http", "ERR"),
            ("\n", "http", ""),
        ] {
            assert_eq!(
                ok(canonicalize_port_with_protocol(
                    input.as_bytes(),
                    protocol.as_bytes()
                )),
                want,
                "{input:?} {protocol:?}"
            );
        }
    }

    /// ada `canonicalize_pathname` (ada's tests `pathname_encodes_query_and_fragment_delimiters`
    /// and `special_scheme_pathname_converts_backslash`, `wpt_urlpattern_tests.cpp:630-664,
    /// 1675-1714`, on the canonicalizer; ada #1313) and `canonicalize_opaque_pathname` (ada
    /// #1351).
    #[test]
    fn pathnames() {
        for (input, want) in [
            ("/a?b", "/a%3Fb"),
            ("/a#b", "/a%23b"),
            ("/foo?", "/foo%3F"),
            ("foo?bar", "foo%3Fbar"),
            ("/a/../b", "/b"),
            ("/a\\b", "/a/b"),
            ("/a/..\\b", "/b"),
            ("/simple-path_~/X", "/simple-path_~/X"),
            ("../..", "ERR"),
            ("", ""),
            ("a b", "a%20b"),
        ] {
            assert_eq!(
                ok(canonicalize_pathname(input.as_bytes())),
                want,
                "{input:?}"
            );
        }
        for (input, want) in [
            ("//x/y", "//x/y"),
            ("//x/../y", "//x/../y"),
            ("a b\t\u{e9}", "a b%C3%A9"),
            ("", ""),
        ] {
            assert_eq!(
                ok(canonicalize_opaque_pathname(input.as_bytes())),
                want,
                "{input:?}"
            );
        }
    }

    /// ada `canonicalize_search` and `canonicalize_hash` (ada's tests
    /// `search_and_hash_keep_leading_delimiter` and
    /// `search_uses_special_query_percent_encode_set`, `wpt_urlpattern_tests.cpp:586-628,
    /// 799-812`, on the canonicalizers; ada #1351), and the usernames and passwords.
    #[test]
    fn search_hash_userinfo() {
        assert_eq!(ok(canonicalize_search(b"?x")), "?x");
        assert_eq!(ok(canonicalize_hash(b"#h")), "#h");
        assert_eq!(ok(canonicalize_search(b"q='x'")), "q=%27x%27");
        assert_eq!(ok(canonicalize_search(b"\t\n")), "");
        assert_eq!(ok(canonicalize_hash(b"a b`")), "a%20b%60");
        assert_eq!(ok(canonicalize_search(b"a b#")), "a%20b%23");
        assert_eq!(ok(canonicalize_username(b"a:b@c")), "a%3Ab%40c");
        assert_eq!(ok(canonicalize_password(b"p w")), "p%20w");
        assert_eq!(ok(canonicalize_username(b"")), "");
    }

    /// ada `escape_pattern_string`, `process_base_url_string`, `is_absolute_pathname` and
    /// `is_ipv6_address`.
    #[test]
    fn helpers_of_process() {
        assert_eq!(
            escape_pattern_string(b"a+*?:{}()\\b/."),
            b"a\\+\\*\\?\\:\\{\\}\\(\\)\\\\b/.".to_vec()
        );
        assert_eq!(process_base_url_string(b"a:b", ProcessType::Url), b"a:b");
        assert_eq!(
            process_base_url_string(b"a:b", ProcessType::Pattern),
            b"a\\:b"
        );
        for (input, url, pattern) in [
            ("", false, false),
            ("/", true, true),
            ("\\/", false, true),
            ("{/", false, true),
            ("{", false, false),
            ("a/", false, false),
        ] {
            assert_eq!(
                is_absolute_pathname(input.as_bytes(), ProcessType::Url),
                url
            );
            assert_eq!(
                is_absolute_pathname(input.as_bytes(), ProcessType::Pattern),
                pattern
            );
        }
        for (input, want) in [
            ("[", false),
            ("[:", true),
            ("{[", true),
            ("\\[", true),
            ("x[", false),
            ("", false),
        ] {
            assert_eq!(is_ipv6_address(input.as_bytes()), want, "{input:?}");
        }
    }
}
