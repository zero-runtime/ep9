// Ported for ep9 from ada-url src/ada_idna.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! UTS 46 ToUnicode as ada applies it to a domain (node's `url.domainToUnicode`): ada's
//! `to_unicode.cpp`, a part of the amalgamated `src/ada_idna.cpp` (`:6704-6934`, declared at
//! `:6718-6723`).
//!
//! ```text
//!  to_unicode(domain)                                                     :6815-6922
//!   over 16,384 bytes         -> the input as it is
//!   a Bidi domain with an ASCII label (not "xn--") that fails RFC 5893 only because the
//!   domain is a Bidi domain   -> the input as it is (UTS 46: the whole ToUnicode fails)
//!   per label (split on '.'):
//!     "xn--" + ASCII          -> decode; kept decoded when the decode is not ASCII, maps to
//!                                itself, is NFC and passes check_label; else the label as it is
//!     other                   -> the label as it is (no map: the input is a host that
//!                                to_ascii made)
//! ```
//!
//! ToUnicode never fails: a step that fails keeps the label (or the input) as it is. So the
//! result is the input with some ACE labels decoded, and it is UTF-8 when the input is.
//!
//! Not ported: the simdutf branch (`ADA_USE_SIMDUTF`, R38 section 2.2).

use super::map::map;
use super::normalize::normalize;
use super::punycode::punycode_to_utf32;
use super::to_ascii::{MAX_DOMAIN_INPUT_BYTES, is_ascii};
use super::unicode_transcoding::{
    utf8_length_from_utf32, utf8_to_utf32, utf32_length_from_utf8, utf32_to_utf8,
};
use super::validity::{check_label, label_contains_rtl};

/// The labels of `input`, split on `.`, as ada's loop gives them (`find('.', label_start)`
/// until `label_start` reaches the end): a final `.` gives no empty label after it. Each item
/// is the label, its start in `input`, and whether it is the last label.
fn labels(input: &[u8]) -> impl Iterator<Item = (&[u8], usize, bool)> {
    let mut label_start = 0usize;
    std::iter::from_fn(move || {
        if label_start >= input.len() {
            return None;
        }
        let rest = input.get(label_start..).unwrap_or_default();
        let start = label_start;
        match rest.iter().position(|&c| c == b'.') {
            Some(dot) => {
                label_start += dot + 1;
                Some((rest.get(..dot).unwrap_or_default(), start, false))
            }
            None => {
                label_start = input.len();
                Some((rest, start, true))
            }
        }
    })
}

/// Whether the all-ASCII label `label` is valid on its own but breaks RFC 5893 because the
/// domain holds an RTL label (a label that starts with a digit, for one); ToUnicode then gives
/// the input as it is (UTS 46). ada `ascii_label_fails_bidi_domain`
/// (`ada_idna.cpp:6772-6778`).
fn ascii_label_fails_bidi_domain(label: &[u8]) -> bool {
    let utf32: Vec<u32> = label.iter().map(|&c| u32::from(c)).collect();
    check_label(&utf32, false) && !check_label(&utf32, true)
}

/// Whether the domain `input` is a Bidi domain name: a label holds a character of Bidi_Class
/// R, AL or AN, an ACE label after its decode. ada `utf8_domain_is_bidi`
/// (`ada_idna.cpp:6780-6813`).
fn utf8_domain_is_bidi(input: &[u8]) -> bool {
    let mut decoded = Vec::new();
    for (label, _, _) in labels(input) {
        if label.starts_with(b"xn--") && label.is_ascii() {
            decoded.clear();
            if label.len() > 4
                && punycode_to_utf32(label.get(4..).unwrap_or_default(), &mut decoded)
                && label_contains_rtl(&decoded)
            {
                return true;
            }
        } else if !label.is_ascii() {
            let utf32_length = utf32_length_from_utf8(label);
            if utf32_length != 0 {
                decoded.clear();
                decoded.reserve(utf32_length);
                let written = utf8_to_utf32(label, &mut decoded);
                if written == utf32_length && label_contains_rtl(&decoded) {
                    return true;
                }
            }
        }
    }
    false
}

/// Converts the domain `domain` to Unicode by UTS 46 ToUnicode as ada applies it (module
/// docs): each ACE label (`xn--` + ASCII) that decodes to a valid label is replaced by its
/// decode; every other label is kept as it is. It never fails: an input longer than 16,384
/// bytes, or one that UTS 46 rejects as a whole, comes back as it is.
///
/// ada `to_unicode(std::string_view, std::string&)` (`ada_idna.cpp:6815-6922`) and its string
/// form `to_unicode(std::string_view)` (`:6924-6932`). It takes a `&str` (R38 section 4.5): a
/// label that a step rejects is kept as it is, and a `String` can keep only UTF-8.
///
/// ```
/// use ep9_url::idna::to_unicode;
/// assert_eq!(to_unicode("xn--strae-oqa.de"), "straße.de");
/// assert_eq!(to_unicode("xn--zz.example"), "xn--zz.example"); // a bad decode is kept
/// ```
pub fn to_unicode(domain: &str) -> String {
    let mut output = Vec::new();
    if !to_unicode_into(domain.as_bytes(), &mut output) {
        // Over the bound: the input as it is (ToUnicode gives an answer for every input).
        return domain.to_owned();
    }
    // The output is the input's labels or the UTF-8 of decoded code points that the map
    // accepted (scalar values only), so it is UTF-8 when the input is.
    String::from_utf8(output).unwrap_or_else(|_| domain.to_owned())
}

/// The body of [`to_unicode`]: writes the result into `output` and returns true; returns false
/// only for an input over the bound (`output` empty). ada `to_unicode(std::string_view,
/// std::string&)` (`ada_idna.cpp:6815-6922`).
pub(crate) fn to_unicode_into(input: &[u8], output: &mut Vec<u8>) -> bool {
    output.clear();
    if input.len() > MAX_DOMAIN_INPUT_BYTES {
        return false;
    }
    // An ASCII label that is invalid only because the domain is a Bidi domain fails ToUnicode
    // for the whole input (UTS 46), not only that label.
    let bidi_domain = utf8_domain_is_bidi(input);
    if bidi_domain {
        for (label, _, _) in labels(input) {
            if !label.is_empty()
                && label.is_ascii()
                && !label.starts_with(b"xn--")
                && ascii_label_fails_bidi_domain(label)
            {
                output.extend_from_slice(input);
                return true;
            }
        }
    }
    output.reserve(input.len());

    let mut tmp_buffer = Vec::new();
    let mut post_map = Vec::new();
    for (label_view, label_start, is_last_label) in labels(input) {
        // The label as it is in the input (ada appends input[label_start, label_size]).
        let original = input
            .get(label_start..label_start + label_view.len())
            .unwrap_or_default();
        if label_view.starts_with(b"xn--") && label_view.is_ascii() {
            let puny = label_view.get(4..).unwrap_or_default();
            tmp_buffer.clear();
            if punycode_to_utf32(puny, &mut tmp_buffer) {
                // UTS 46: the decoded label is checked again. A decode that is all ASCII (the
                // xn-- form of an ASCII label), one that the map or NFC changes, and one that
                // fails check_label are not taken.
                let mut accept_decoded = true;
                if is_ascii(&tmp_buffer) {
                    accept_decoded = false;
                } else {
                    if !map(&tmp_buffer, &mut post_map) || post_map != tmp_buffer {
                        accept_decoded = false;
                    } else {
                        normalize(&mut post_map);
                        if post_map != tmp_buffer
                            || post_map.is_empty()
                            || !check_label(&post_map, bidi_domain)
                        {
                            accept_decoded = false;
                        }
                    }
                }
                if accept_decoded {
                    let utf8_size = utf8_length_from_utf32(&tmp_buffer);
                    let old_size = output.len();
                    let written = utf32_to_utf8(&tmp_buffer, output);
                    if written != utf8_size {
                        output.truncate(old_size);
                        output.extend_from_slice(original);
                    }
                } else {
                    // ToUnicode never fails: a step that fails keeps the label as it is.
                    output.extend_from_slice(original);
                }
            } else {
                output.extend_from_slice(original);
            }
        } else {
            output.extend_from_slice(label_view);
        }
        if !is_last_label {
            output.push(b'.');
        }
    }
    true
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::*;
    use crate::idna::to_ascii;

    #[test]
    fn label_walk() {
        let walk = |s: &str| -> Vec<(String, usize, bool)> {
            labels(s.as_bytes())
                .map(|(l, at, last)| (String::from_utf8(l.to_vec()).unwrap(), at, last))
                .collect()
        };
        assert!(walk("").is_empty());
        assert_eq!(
            walk("a.bc"),
            [("a".into(), 0, false), ("bc".into(), 2, true)]
        );
        assert_eq!(walk("a."), [("a".into(), 0, false)]);
        assert_eq!(walk(".."), [("".into(), 0, false), ("".into(), 1, false)]);
    }

    #[test]
    fn ported_ada_cases() {
        // tests/ada_c.cpp:178-192 (ada_idna, the to_unicode half).
        assert_eq!(to_unicode("xn--strae-oqa.de"), "stra\u{DF}e.de");
    }

    #[test]
    fn decodes_valid_ace_labels_only() {
        assert_eq!(to_unicode("xn--fa-hia.de"), "fa\u{DF}.de");
        assert_eq!(to_unicode("xn--0ca.xn--ssa73l"), "\u{E0}.\u{5D0}\u{308}");
        // Kept as they are: a bad decode, an ASCII decode, a decode that the map changes
        // (U+0082 is disallowed), a decode with a leading combining mark, upper case XN--
        // (not an ACE label for ada), an empty Punycode part.
        for kept in [
            "xn--zz!.de",
            "xn--abc-.de",
            "xn--ca.de",
            "xn--ssa.de",
            "XN--FA-HIA.de",
            "xn--.de",
            "xn--",
        ] {
            assert_eq!(to_unicode(kept), kept, "{kept:?}");
        }
        // Labels that are not ACE are not mapped (the input is a host that to_ascii made).
        assert_eq!(to_unicode("EXAMPLE.Com"), "EXAMPLE.Com");
        assert_eq!(to_unicode("caf\u{E9}.FA\u{DF}"), "caf\u{E9}.FA\u{DF}");
        assert_eq!(to_unicode(""), "");
        assert_eq!(to_unicode("a."), "a.");
        assert_eq!(to_unicode("."), ".");
    }

    #[test]
    fn bidi_domains() {
        // An ASCII label that breaks RFC 5893 in a Bidi domain: the whole input is kept.
        assert_eq!(to_unicode("1.xn--mgb"), "1.xn--mgb");
        assert_eq!(to_unicode("xn--mgb.1a"), "xn--mgb.1a");
        // A valid Bidi domain decodes.
        assert_eq!(to_unicode("example.xn--mgb"), "example.\u{627}");
        // A non-ASCII RTL label makes a Bidi domain too.
        assert_eq!(to_unicode("1.\u{627}"), "1.\u{627}");
        // An ACE label that fails the Bidi rules is kept (0à: rule 1, a digit first), the
        // others decode.
        assert_eq!(to_unicode("xn--0-sfa.xn--4db"), "xn--0-sfa.\u{5D0}");
        assert_eq!(to_unicode("xn--0ca.xn--4db"), "\u{E0}.\u{5D0}");
    }

    #[test]
    fn the_length_bound() {
        let at = format!("xn--strae-oqa.{}", "a".repeat(MAX_DOMAIN_INPUT_BYTES - 14));
        assert_eq!(at.len(), MAX_DOMAIN_INPUT_BYTES);
        assert!(to_unicode(&at).starts_with("stra\u{DF}e."));
        let over = format!("{at}a");
        assert_eq!(to_unicode(&over), over);
        let mut out = vec![1];
        assert!(!to_unicode_into(over.as_bytes(), &mut out));
        assert!(out.is_empty());
    }

    #[test]
    fn to_unicode_inverts_to_ascii() {
        for s in [
            "stra\u{DF}e.de",
            "\u{E0}.\u{5D0}\u{308}",
            "\u{4E2D}\u{6587}.\u{E9}x",
            "a.b",
        ] {
            let a = to_ascii(s.as_bytes()).unwrap();
            assert_eq!(to_unicode(&a), s, "{a}");
        }
    }
}
