// Ported for ep9 from ada-url src/ada_idna.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! UTS 46 ToASCII with the flags of the URL Standard (domain to ASCII, beStrict = false):
//! ada's `to_ascii.cpp`, a part of the amalgamated `src/ada_idna.cpp` (`:6356-6703`, declared
//! at `:6395-6407`; the limit of `limits.h` at `:6376`).
//!
//! ```text
//!  to_ascii(domain)                                                       :6558-6693
//!   all ASCII                -> lowercased, any length, no other check (the URL Standard:
//!                               an ASCII domain is the input lowercased)
//!   over 16,384 bytes        -> fail
//!   UTF-8 -> code points     (bad UTF-8 fails)
//!   map                      (a disallowed code point fails)
//!   NFC                      (skipped when already NFC)
//!   bidi_domain              = some label (an ACE label decoded) holds R, AL or AN
//!   per label (split on '.'):
//!     ""                     -> kept (an empty label)
//!     "xn--" + ASCII         -> decode; the decode must not be ASCII, must map to itself and
//!                               be NFC, and must pass check_label; the label is kept
//!     ASCII                  -> kept; in a Bidi domain it must pass check_label
//!     other                  -> check_label, then "xn--" + Punycode
//! ```
//!
//! The flags (URL Standard, "domain to ASCII"): CheckHyphens false, CheckBidi true,
//! CheckJoiners true, UseSTD3ASCIIRules false, Transitional_Processing false, VerifyDnsLength
//! false. The URL host parser (`host.rs`, `unicode.cpp` `to_ascii`) percent-decodes before this
//! step, and refuses an empty result and a forbidden domain code point after it.
//!
//! Not ported: ada's `contains_forbidden_domain_code_point` of this file (`:6462-6483`), a
//! copy of the table of `unicode.cpp` that ada's URL code does not call (the host parser calls
//! `unicode::contains_forbidden_domain_code_point`); `is_ascii` of a byte string (`:6453-6460`)
//! is `<[u8]>::is_ascii`; the simdutf branches (`ADA_USE_SIMDUTF`, not set in node's build of
//! ada, R38 section 2.2).

use super::IdnaError;
use super::map::{ascii_map, map};
use super::normalize::{is_already_nfc, normalize};
use super::punycode::{punycode_to_utf32, utf32_to_punycode};
use super::unicode_transcoding::{utf8_to_utf32, utf32_length_from_utf8};
use super::validity::{check_label, label_contains_rtl};

/// The longest non-ASCII domain that [`to_ascii`] takes, and the longest input of
/// `to_unicode`, in UTF-8 bytes: a bound on the work an untrusted input can cause (DNS names
/// are shorter; this leaves room for the long labels of the test data). ada
/// `max_domain_input_bytes` (`limits.h`, `ada_idna.cpp:6376`).
pub(crate) const MAX_DOMAIN_INPUT_BYTES: usize = 16384;

/// The full stop that separates labels after the map step (U+002E).
const DOT: u32 = 0x2E;

/// Whether every code point of `view` is ASCII. ada `is_ascii(std::u32string_view)`
/// (`ada_idna.cpp:6444-6451`).
pub(crate) fn is_ascii(view: &[u32]) -> bool {
    view.iter().all(|&c| c < 0x80)
}

/// An ASCII domain, lowercased (the URL Standard: with beStrict false an ASCII domain gives
/// the input lowercased, whatever ToASCII says). ada `from_ascii_to_ascii`
/// (`ada_idna.cpp:6490-6493`).
fn from_ascii_to_ascii(ut8_string: &[u8], out: &mut Vec<u8>) {
    out.clear();
    out.extend_from_slice(ut8_string);
    ascii_map(out);
}

/// Appends the code points of an ASCII label (each below 0x80) as bytes. ada
/// `append_ascii_label` (`ada_idna.cpp:6496-6503`).
fn append_ascii_label(out: &mut Vec<u8>, label: &[u32]) {
    // Each value is below 0x80 (the callers check), so the cast keeps it.
    out.extend(label.iter().map(|&c| c as u8));
}

/// Whether `label` starts with `xn--` (the map step lowered it). ada `is_ace_prefix`
/// (`ada_idna.cpp:6506-6509`).
fn is_ace_prefix(label: &[u32]) -> bool {
    matches!(label, [0x78, 0x6E, 0x2D, 0x2D, ..])
}

/// The labels of `s`, split on `sep`, as ada's pointer walk gives them: a final `sep` ends the
/// walk with no empty label after it. Each item is the label and whether it is the last one.
/// ada writes the walk inline (`ada_idna.cpp:6520-6528`, `:6621-6631`).
fn labels<T: PartialEq + Copy>(s: &[T], sep: T) -> impl Iterator<Item = (&[T], bool)> {
    let mut rest = Some(s).filter(|s| !s.is_empty());
    std::iter::from_fn(move || {
        let r = rest?;
        match r.iter().position(|&c| c == sep) {
            Some(dot) => {
                let (label, tail) = r.split_at(dot);
                // The tail starts with the separator: skip it. ada's walk ends when the
                // pointer reaches the end, so an empty tail gives no more label.
                rest = tail.get(1..).filter(|t| !t.is_empty());
                Some((label, false))
            }
            None => {
                rest = None;
                Some((r, true))
            }
        }
    })
}

/// Whether the mapped domain `mapped` is a Bidi domain name: a label holds a character of
/// Bidi_Class R, AL or AN (RFC 5893), an ACE label after its decode. A decode failure is left
/// to the conversion pass, which rejects the domain. ada `mapped_domain_is_bidi`
/// (`ada_idna.cpp:6515-6556`).
fn mapped_domain_is_bidi(mapped: &[u32]) -> bool {
    let mut puny = Vec::new();
    let mut decoded = Vec::new();
    for (label, _) in labels(mapped, DOT) {
        if label.is_empty() {
            continue;
        }
        if is_ace_prefix(label) {
            if !is_ascii(label) {
                continue;
            }
            puny.clear();
            append_ascii_label(&mut puny, label.get(4..).unwrap_or_default());
            decoded.clear();
            if punycode_to_utf32(&puny, &mut decoded) && label_contains_rtl(&decoded) {
                return true;
            }
        } else if label_contains_rtl(label) {
            return true;
        }
    }
    false
}

/// Converts the domain `domain` (UTF-8 bytes, already percent-decoded; tabs, spaces and
/// control characters are not removed here) to ASCII by UTS 46 ToASCII with the flags of the
/// URL Standard (module docs). Returns the ASCII domain, or [`IdnaError`] when a step fails.
///
/// An all-ASCII input is only lowercased, at any length; a non-ASCII input longer than
/// 16,384 bytes fails. The result can be empty (an input of ignored code points only): the URL
/// host parser refuses that, as ada's (ada's string form of this function gives "" for both a
/// failure and an empty result).
///
/// ada `to_ascii(std::string_view, std::string&)` (`ada_idna.cpp:6558-6693`) and its string
/// form `to_ascii(std::string_view)` (`:6695-6701`).
///
/// ```
/// use ep9_url::idna::to_ascii;
/// assert_eq!(to_ascii("Straße.DE".as_bytes()).as_deref(), Ok("xn--strae-oqa.de"));
/// assert_eq!(to_ascii(b"EXAMPLE.com").as_deref(), Ok("example.com"));
/// assert!(to_ascii("a\u{FFFD}b".as_bytes()).is_err());
/// ```
pub fn to_ascii(domain: &[u8]) -> Result<String, IdnaError> {
    let mut out = Vec::new();
    if !to_ascii_into(domain, &mut out) {
        return Err(IdnaError::Invalid);
    }
    // Every byte of `out` is ASCII (an ASCII input, ASCII labels, "xn--" + Punycode digits).
    String::from_utf8(out).map_err(|_| IdnaError::Invalid)
}

/// The body of [`to_ascii`]: writes the ASCII domain into `out` and returns true, or returns
/// false (`out` empty). ada `to_ascii(std::string_view, std::string&)`
/// (`ada_idna.cpp:6558-6693`).
pub(crate) fn to_ascii_into(ut8_string: &[u8], out: &mut Vec<u8>) -> bool {
    out.clear();
    // The ASCII path is one copy of the same size, so it needs no length bound. A bound first
    // would reject the (longer) ASCII output of an accepted non-ASCII input, and break
    // to_ascii(to_ascii(x)) == to_ascii(x).
    if ut8_string.is_ascii() {
        from_ascii_to_ascii(ut8_string, out);
        return true;
    }
    if ut8_string.len() > MAX_DOMAIN_INPUT_BYTES {
        return false;
    }
    let utf32_length = utf32_length_from_utf8(ut8_string);
    if utf32_length == 0 && !ut8_string.is_empty() {
        return false;
    }
    let mut working = Vec::with_capacity(utf32_length);
    let actual_utf32_length = utf8_to_utf32(ut8_string, &mut working);
    if actual_utf32_length == 0 || actual_utf32_length != utf32_length {
        return false;
    }

    // Map into a second buffer of the exact size.
    let mut mapped = Vec::new();
    if !map(&working, &mut mapped) {
        return false;
    }
    // The UTF-32 input is done; `working` is the scratch of the ACE checks below.
    working.clear();

    // Skip NFC when the string is already normalized (ASCII is a quick case of the test).
    if !is_ascii(&mapped) && !is_already_nfc(&mapped) {
        normalize(&mut mapped);
    }

    // CheckBidi applies to every label once any label is RTL (RFC 5893).
    let bidi_domain = mapped_domain_is_bidi(&mapped);

    // Punycode can make a label longer: a guess of the size.
    out.reserve(mapped.len() + 8);

    let mut post_map = Vec::new();
    for (label_view, is_last_label) in labels(&mapped, DOT) {
        if label_view.is_empty() {
            // An empty label.
        } else if is_ace_prefix(label_view) {
            if !is_ascii(label_view) {
                out.clear();
                return false;
            }
            let label_start = out.len();
            append_ascii_label(out, label_view);
            // The Punycode part: the label after its "xn--", as appended.
            let puny_segment_ascii = out.get(label_start + 4..).unwrap_or_default();
            working.clear();
            if !punycode_to_utf32(puny_segment_ascii, &mut working) {
                out.clear();
                return false;
            }
            if is_ascii(&working) {
                out.clear();
                return false;
            }
            if !map(&working, &mut post_map) || working != post_map {
                out.clear();
                return false;
            }
            // The map must keep it, and NFC must not change the mapped form either.
            if !is_ascii(&post_map) && !is_already_nfc(&post_map) {
                normalize(&mut post_map);
                if post_map != working {
                    out.clear();
                    return false;
                }
            }
            if post_map.is_empty() || !check_label(&post_map, bidi_domain) {
                out.clear();
                return false;
            }
        } else if is_ascii(label_view) {
            // An all-ASCII domain does not reach here (it returned above). An ASCII label of
            // a Bidi domain must still meet rules 1, 5 and 6 of RFC 5893.
            if bidi_domain && !check_label(label_view, true) {
                out.clear();
                return false;
            }
            append_ascii_label(out, label_view);
        } else {
            if !check_label(label_view, bidi_domain) {
                out.clear();
                return false;
            }
            out.extend_from_slice(b"xn--");
            if !utf32_to_punycode(label_view, out) {
                out.clear();
                return false;
            }
        }
        if !is_last_label {
            out.push(b'.');
        }
    }
    true
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::*;

    fn ascii(s: &str) -> Option<String> {
        to_ascii(s.as_bytes()).ok()
    }

    #[test]
    fn label_walk() {
        let walk = |s: &str| -> Vec<(String, bool)> {
            let b = s.as_bytes();
            labels(b, b'.')
                .map(|(l, last)| (String::from_utf8(l.to_vec()).unwrap(), last))
                .collect()
        };
        let own = |v: &[(&str, bool)]| -> Vec<(String, bool)> {
            v.iter().map(|&(l, last)| (l.to_string(), last)).collect()
        };
        assert_eq!(walk(""), own(&[]));
        assert_eq!(walk("a"), own(&[("a", true)]));
        assert_eq!(walk("a.b"), own(&[("a", false), ("b", true)]));
        // A final dot: no empty label after it, and the output keeps the dot.
        assert_eq!(walk("a."), own(&[("a", false)]));
        assert_eq!(walk("."), own(&[("", false)]));
        assert_eq!(walk(".."), own(&[("", false), ("", false)]));
        assert_eq!(walk(".a"), own(&[("", false), ("a", true)]));
    }

    #[test]
    fn ascii_inputs_are_lowercased_only() {
        assert_eq!(ascii("EXAMPLE.COM").as_deref(), Some("example.com"));
        assert_eq!(ascii("").as_deref(), Some(""));
        // No check at all: ada v4.1.1 decodes no Punycode in an ASCII input.
        assert_eq!(ascii("XN--A.xn--zz").as_deref(), Some("xn--a.xn--zz"));
        assert_eq!(ascii("1.-").as_deref(), Some("1.-"));
        // Any length.
        let long = "A".repeat(MAX_DOMAIN_INPUT_BYTES * 2);
        assert_eq!(ascii(&long), Some("a".repeat(MAX_DOMAIN_INPUT_BYTES * 2)));
    }

    #[test]
    fn ported_ada_cases() {
        // tests/ada_c.cpp:178-192 (ada_idna, the to_ascii half).
        assert_eq!(ascii("stra\u{DF}e.de").as_deref(), Some("xn--strae-oqa.de"));
        // tests/max_input_length.cpp:236-253: U+337F (3 bytes) becomes a 17-byte label.
        assert_eq!(ascii("\u{337F}").as_deref(), Some("xn--6oqv20b1zgzxr"));
        // tests/basic_tests.cpp:310-323 (host_nfc_reorders_precomposed_starter), after the
        // percent-decode of the host parser: U+00E1 U+0323 and U+015A U+0327.
        assert_eq!(ascii("\u{E1}\u{323}").as_deref(), Some("xn--lsa752l"));
        assert_eq!(
            ascii("\u{15A}\u{327}.example").as_deref(),
            Some("xn--nga05f.example")
        );
        // tests/basic_tests.cpp:1477-1489 (idna_mixed_label_xn_prefix_regression): a label
        // that ends in "xn--" converts, and its result converts to itself. U+33FF maps to
        // "gal" and U+33FD to "30" U+65E5 (IdnaMappingTable.txt), so the label is
        // "gal30日xn--" (Python's punycode codec: "gal30xn---p55s"; the comment of ada's test
        // names another form, which its asserts do not check).
        let once = ascii("\u{33FF}\u{33FD}xn--.").unwrap();
        assert_eq!(once, "xn--gal30xn---p55s.");
        assert_eq!(ascii(&once).as_deref(), Some(once.as_str()));
        // tests/basic_tests.cpp:1851-1867 (idna_bidi_domain_rejects_ascii_labels_that_break_
        // rfc5893): RFC 5893 applies to the ASCII labels of a Bidi domain.
        assert_eq!(ascii("1.\u{627}"), None);
        assert_eq!(ascii("\u{627}.1a"), None);
        assert_eq!(ascii("example.\u{627}").as_deref(), Some("example.xn--mgb"));
    }

    #[test]
    fn the_length_bound() {
        // 16,384 bytes of non-ASCII input pass the bound; one more byte fails.
        let at = "\u{E9}".repeat(MAX_DOMAIN_INPUT_BYTES / 2); // 2 bytes each
        assert_eq!(at.len(), MAX_DOMAIN_INPUT_BYTES);
        assert!(to_ascii(at.as_bytes()).is_ok());
        let over = format!("{at}a");
        assert_eq!(to_ascii(over.as_bytes()), Err(IdnaError::Invalid));
    }

    #[test]
    fn failures() {
        assert_eq!(ascii("a\u{FFFD}"), None); // disallowed
        assert_eq!(to_ascii(b"\xC3"), Err(IdnaError::Invalid)); // bad UTF-8
        assert_eq!(to_ascii(b"\xFF\xFE"), Err(IdnaError::Invalid));
        assert_eq!(to_ascii(b"a\xED\xA0\x80"), Err(IdnaError::Invalid)); // a surrogate
        assert_eq!(ascii("\u{300}a.\u{E9}"), None); // a leading combining mark
        assert_eq!(ascii("a\u{200D}b.\u{E9}"), None); // ContextJ
        // ACE labels in a non-ASCII domain: a decode that is ASCII, a decode that the map
        // rejects (U+0082, Python's punycode codec), a bad decode, an empty decode, a decode
        // that fails check_label.
        assert_eq!(ascii("xn--abc-.\u{E9}"), None);
        assert_eq!(ascii("xn--ca.\u{E9}"), None);
        assert_eq!(ascii("xn--!.\u{E9}"), None);
        assert_eq!(ascii("xn--.\u{E9}"), None); // the empty decode is ASCII
        assert_eq!(ascii("xn--ssa.\u{E9}"), None); // U+0308 first: a combining mark
    }

    #[test]
    fn ace_labels_that_pass() {
        // A valid ACE label next to a non-ASCII label is kept as it is (lowered by the map).
        assert_eq!(ascii("XN--0CA.\u{E9}").as_deref(), Some("xn--0ca.xn--9ca"));
        assert_eq!(
            ascii("xn--fa-hia.\u{DF}").as_deref(),
            Some("xn--fa-hia.xn--zca")
        );
    }

    #[test]
    fn mapping_and_empty_results() {
        // Ignored code points only: an empty result, which is not an error here.
        assert_eq!(ascii("\u{AD}").as_deref(), Some(""));
        assert_eq!(ascii("\u{AD}.\u{AD}").as_deref(), Some("."));
        // IDEOGRAPHIC FULL STOP is a label dot; deviations are kept (nontransitional).
        assert_eq!(ascii("a\u{3002}b\u{E9}").as_deref(), Some("a.xn--b-bga"));
        assert_eq!(ascii("fa\u{DF}.de").as_deref(), Some("xn--fa-hia.de"));
        assert_eq!(ascii("\u{3C2}").as_deref(), Some("xn--3xa"));
        // A trailing dot stays.
        assert_eq!(ascii("\u{E9}.").as_deref(), Some("xn--9ca."));
    }
}
