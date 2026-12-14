//! The IDNA step of ep9_url (R38 section 9.5; phase U2): `ep9_url::idna::to_ascii` and
//! `to_unicode`, the mirror of ada-url's `fuzz/idna.cc` on the port's public IDNA API (ada's
//! fuzz also calls its Punycode, map, normalize and transcoding functions direct; in the port
//! they are crate-private, R38 section 4.5, so this target reaches them through the 2 public
//! functions). No ada code is copied. Not in FUZZ_SMOKE: CI builds it and replays its seeds
//! (`-runs=0`); it joins FUZZ_SMOKE only after its first clean mutation run (route
//! URL-FUZZ-FIRST).
//!
//! ```text
//! input: the bytes, the domain (any bytes; to_unicode takes them when they are UTF-8, and
//!        their lossy UTF-8 form too)
//! to_ascii(d) = Ok(a):  a is ASCII; to_ascii(a) = a (a fixed point: ada's "IDNA stability")
//!   d not ASCII:        each "xn--" label l of a decodes: to_unicode(l) != l; and
//!                       to_ascii(to_unicode(l)) = l when to_unicode(l) fits BOUND;
//!                       to_ascii(to_unicode(a)) = a when to_unicode(a) fits BOUND. So encode
//!                       then decode gives the input (an ASCII d is only lowercased, with no
//!                       Punycode check, so its "xn--" labels need not decode). A decode can be
//!                       longer than BOUND, which to_ascii rejects, as ada does: 1,000 x U+3316
//!                       is 3,000 bytes, its ACE label 6,028, the decode 18,000 (the seed
//!                       map-expands-past-bound)
//! to_unicode(t):        no panic (it never fails); to_unicode(to_unicode(t)) = to_unicode(t)
//!                       (ada's "to_unicode stability")
//! the URL form:         parse("https://" + d + "/x"): on a success the href is ASCII and
//!                       validate() holds
//! crash = a panic or an abort anywhere, or a result that breaks a rule above
//! ```
//!
//! The checks print no value (an input byte never reaches the message; fuzz/README.md). A
//! report of a broken rule is first run on ada C++ v4.1.1 (R38 section 9.5, the triage): the
//! same result there keeps the port and weakens the check for that class.
#![no_main]

use ep9_url::idna::{to_ascii, to_unicode};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(ascii) = to_ascii(data) {
        assert!(ascii.is_ascii(), "to_ascii gave a byte above 0x7F");
        assert!(
            to_ascii(ascii.as_bytes()).as_deref() == Ok(ascii.as_str()),
            "to_ascii of its own result is not a fixed point"
        );
        if !data.is_ascii() {
            round_trip(&ascii);
        }
    }

    if let Ok(text) = std::str::from_utf8(data) {
        stable(text);
    } else {
        stable(&String::from_utf8_lossy(data));
    }

    let url = [&b"https://"[..], data, b"/x"].concat();
    if let Ok(u) = ep9_url::parse(&url, None) {
        assert!(u.as_bytes().is_ascii(), "the href is not ASCII (I-1)");
        assert!(u.validate(), "validate() is false (I-2)");
    }
});

/// The longest non-ASCII input of `to_ascii` and the longest input of `to_unicode`, in UTF-8
/// bytes: the crate's `MAX_DOMAIN_INPUT_BYTES` (ada `max_domain_input_bytes`), crate-private,
/// so written out here.
const BOUND: usize = 16_384;

/// Decode then encode gives the ASCII result `ascii` of a non-ASCII input back (the target's
/// doc): per "xn--" label, and for the whole domain, where the decode fits [`BOUND`].
fn round_trip(ascii: &str) {
    for label in ascii.split('.') {
        if !label.starts_with("xn--") || label.len() > BOUND {
            continue;
        }
        let decoded = to_unicode(label);
        assert!(
            decoded != label,
            "an xn-- label of to_ascii's result does not decode"
        );
        if decoded.len() <= BOUND {
            assert!(
                to_ascii(decoded.as_bytes()).as_deref() == Ok(label),
                "to_ascii(to_unicode(l)) is not l for a label l"
            );
        }
    }
    let unicode = to_unicode(ascii);
    if unicode.len() <= BOUND {
        assert!(
            to_ascii(unicode.as_bytes()).as_deref() == Ok(ascii),
            "to_ascii(to_unicode(a)) is not a"
        );
    }
}

/// ada's "to_unicode stability": a second to_unicode changes nothing.
fn stable(text: &str) {
    let once = to_unicode(text);
    assert!(to_unicode(&once) == once, "to_unicode is not idempotent");
}
