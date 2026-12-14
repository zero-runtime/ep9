// Ported for ep9 from ada-url src/ada_idna.cpp at 75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).
// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE (entry "ada-url (MIT)").

//! Punycode (RFC 3492) both ways: ada's `punycode.cpp`, a part of the amalgamated
//! `src/ada_idna.cpp` (`:5763-6030`, declared at `:5773-5775`).
//!
//! ```text
//!  punycode_to_utf32(ascii, &mut out)   decode: "bcher-kva" -> "bücher"        :5819-5888
//!  verify_punycode(ascii)               the same checks, no output              :5890-5966
//!  utf32_to_punycode(cps, &mut out)     encode: "bücher" -> "bcher-kva"         :5968-6027
//!  the digits                           a..z = 0..25, 0..9 = 26..35; a decoder takes
//!                                       lower case only (the map step lowered the label)
//!  the overflow checks                  every step that could pass 0x7FFF_FFFF fails instead
//!  "xn--" after a decode                fails (whatwg/url#803: a double-encoded label)
//! ```
//!
//! The arithmetic is ada's, in its types (`i32` and `u32`): each `+` and `*` that could pass
//! `i32::MAX` is behind ada's check, so none overflows (a debug build would panic). A decoded
//! code point can be a surrogate or a value above U+10FFFF; the map step rejects it later
//! (R38 section 4.5).
//!
//! **ada's 2 decoders differ on a leading `-`.** `punycode_to_utf32` takes the ASCII part
//! before the last `-` only when that `-` is not the first byte (RFC 3492 section 6.2), so
//! `-abc` fails (`-` is not a digit). `verify_punycode` takes it at any index, so `-abc`
//! decodes `abc`. The port keeps both as they are; `verify_punycode` has no caller in ada
//! v4.1.1.

/// The Punycode parameters of RFC 3492 section 5 (`ada_idna.cpp:5786-5792`).
const BASE: i32 = 36;
const TMIN: i32 = 1;
const TMAX: i32 = 26;
const SKEW: i32 = 38;
const DAMP: i32 = 700;
const INITIAL_BIAS: i32 = 72;
const INITIAL_N: u32 = 128;

/// The value of a Punycode digit: `a..z` 0..25, `0..9` 26..35, -1 for any other byte (upper
/// case too). ada `char_to_digit_value` (`ada_idna.cpp:5794-5798`).
const fn char_to_digit_value(value: u8) -> i32 {
    match value {
        b'a'..=b'z' => (value - b'a') as i32,
        b'0'..=b'9' => (value - b'0') as i32 + 26,
        _ => -1,
    }
}

/// The byte of a Punycode digit (0..35): `a..z`, then `0..9`. ada `digit_to_char`
/// (`ada_idna.cpp:5800-5802`); the callers pass 0..35, so the cast keeps the value.
const fn digit_to_char(digit: i32) -> u8 {
    if digit < 26 {
        (digit + 97) as u8
    } else {
        (digit + 22) as u8
    }
}

/// The bias adaptation of RFC 3492 section 6.1. ada `adapt` (`ada_idna.cpp:5804-5817`).
const fn adapt(d: i32, n: i32, firsttime: bool) -> i32 {
    let mut d = if firsttime { d / DAMP } else { d / 2 };
    d += d / n;
    let mut k = 0;
    while d > ((BASE - TMIN) * TMAX) / 2 {
        d /= BASE - TMIN;
        k += BASE;
    }
    k + (((BASE - TMIN + 1) * d) / (d + SKEW))
}

/// The threshold `t` of digit position `k` (RFC 3492 section 6.2): `k - bias` clamped to
/// `TMIN..=TMAX`. ada writes it inline in the 3 functions.
const fn threshold(k: i32, bias: i32) -> i32 {
    if k <= bias {
        TMIN
    } else if k >= bias + TMAX {
        TMAX
    } else {
        k - bias
    }
}

/// The index of the last `-` of `input` (ada `find_last_of('-')`).
fn end_of_ascii(input: &[u8]) -> Option<usize> {
    input.iter().rposition(|&c| c == b'-')
}

/// Decodes the Punycode label `input` (without its `xn--`) into code points appended to `out`
/// (the callers pass it empty). Returns false for a byte at or above 0x80 in the ASCII part, a
/// byte that is not a digit, a cut digit run, an overflow past 0x7FFF_FFFF, or a result that
/// starts with `xn--`. ada `punycode_to_utf32` (`ada_idna.cpp:5819-5888`).
pub(crate) fn punycode_to_utf32(input: &[u8], out: &mut Vec<u32>) -> bool {
    let mut input = input;
    let mut written_out: i32 = 0;
    out.reserve(input.len());
    let mut n: u32 = INITIAL_N;
    let mut i: i32 = 0;
    let mut bias: i32 = INITIAL_BIAS;
    // The ASCII part. RFC 3492 section 6.2: copy the code points before the last delimiter,
    // and take the delimiter only "if more than zero code points were consumed". With a
    // leading delimiter (b == 0) the decode starts at the delimiter, which is not a digit, and
    // fails (the reference code of appendix C: `in = b > 0 ? b + 1 : 0`).
    if let Some(end) = end_of_ascii(input)
        && end > 0
    {
        let (ascii, rest) = input.split_at(end);
        for &c in ascii {
            if c >= 0x80 {
                return false;
            }
            out.push(u32::from(c));
            written_out += 1;
        }
        input = rest.get(1..).unwrap_or_default();
    }
    while !input.is_empty() {
        let oldi = i;
        let mut w: i32 = 1;
        let mut k = BASE;
        loop {
            let Some((&code_point, rest)) = input.split_first() else {
                return false;
            };
            input = rest;
            let digit = char_to_digit_value(code_point);
            if digit < 0 {
                return false;
            }
            if digit > (0x7FFF_FFFF - i) / w {
                return false;
            }
            i += digit * w;
            let t = threshold(k, bias);
            if digit < t {
                break;
            }
            if w > 0x7FFF_FFFF / (BASE - t) {
                return false;
            }
            w *= BASE - t;
            k += BASE;
        }
        bias = adapt(i - oldi, written_out + 1, oldi == 0);
        // `n` stays at most 0x7FFF_FFFF (this check), so the cast is exact (ada `int32_t(...)`).
        if i / (written_out + 1) > (0x7FFF_FFFF - n) as i32 {
            return false;
        }
        n += (i / (written_out + 1)) as u32;
        i %= written_out + 1;
        if n < 0x80 {
            return false;
        }
        // 0 <= i <= written_out <= out.len(): written_out counts the code points this call
        // pushed or inserted, so the insert is in bounds.
        out.insert(i as usize, n);
        written_out += 1;
        i += 1;
    }
    // whatwg/url#803: a label whose decoded form starts with "xn--" (a double-encoded ACE)
    // fails.
    !matches!(out.as_slice(), [0x78, 0x6E, 0x2D, 0x2D, ..])
}

/// Whether the Punycode label `input` decodes: the checks of [`punycode_to_utf32`] with no
/// output; only the first 4 decoded code points are kept, for the `xn--` test. ada
/// `verify_punycode` (`ada_idna.cpp:5890-5966`). It takes the ASCII part before a `-` at any
/// index, also 0 (module docs).
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "no caller: ada v4.1.1 declares it in ada_idna.h and calls it nowhere either"
    )
)]
pub(crate) fn verify_punycode(input: &[u8]) -> bool {
    let mut input = input;
    let mut first4 = [0u32; 4];
    let mut written_out: usize = 0;
    let mut n: u32 = INITIAL_N;
    let mut i: i32 = 0;
    let mut bias: i32 = INITIAL_BIAS;
    if let Some(end) = end_of_ascii(input) {
        let (ascii, rest) = input.split_at(end);
        for &c in ascii {
            if c >= 0x80 {
                return false;
            }
            if let Some(slot) = first4.get_mut(written_out) {
                *slot = u32::from(c);
            }
            written_out += 1;
        }
        input = rest.get(1..).unwrap_or_default();
    }
    while !input.is_empty() {
        let oldi = i;
        let mut w: i32 = 1;
        let mut k = BASE;
        loop {
            let Some((&code_point, rest)) = input.split_first() else {
                return false;
            };
            input = rest;
            let digit = char_to_digit_value(code_point);
            if digit < 0 {
                return false;
            }
            if digit > (0x7FFF_FFFF - i) / w {
                return false;
            }
            i += digit * w;
            let t = threshold(k, bias);
            if digit < t {
                break;
            }
            if w > 0x7FFF_FFFF / (BASE - t) {
                return false;
            }
            w *= BASE - t;
            k += BASE;
        }
        // ada converts `written_out + 1` (a size_t) with int32_t(...); it fits (a label of
        // 2^31 code points is not an input here). `i >= 0`, so ada's size_t compare is this
        // u32 one.
        let count = i32::try_from(written_out + 1).unwrap_or(i32::MAX);
        bias = adapt(i - oldi, count, oldi == 0);
        if (i / count) as u32 > 0x7FFF_FFFF - n {
            return false;
        }
        n += (i / count) as u32;
        i %= count;
        if n < 0x80 {
            return false;
        }
        // The insert at i, on the first 4 slots only (ada moves first4[j - 1] to first4[j]
        // for j = 3 down to i + 1, then writes slot i: a rotation of the tail).
        if let Some(tail) = first4.get_mut(i as usize..)
            && !tail.is_empty()
        {
            tail.rotate_right(1);
            if let Some(slot) = tail.first_mut() {
                *slot = n;
            }
        }
        written_out += 1;
        i += 1;
    }
    !(written_out >= 4 && first4 == [0x78, 0x6E, 0x2D, 0x2D])
}

/// Encodes the code points `input` as a Punycode label (without `xn--`) appended to `out`.
/// Returns false for a surrogate or a value above U+10FFFF, or an overflow past 0x7FFF_FFFF.
/// ada `utf32_to_punycode` (`ada_idna.cpp:5968-6027`).
pub(crate) fn utf32_to_punycode(input: &[u32], out: &mut Vec<u8>) -> bool {
    out.reserve(input.len());
    let mut n: u32 = INITIAL_N;
    let mut d: i32 = 0;
    let mut bias: i32 = INITIAL_BIAS;
    let mut h: usize = 0;
    // First the ASCII code points.
    for &c in input {
        if c < 0x80 {
            h += 1;
            // c < 0x80: the cast keeps the value.
            out.push(c as u8);
        }
        if c > 0x10_FFFF || (0xD800..0xE000).contains(&c) {
            return false;
        }
    }
    let b = h;
    if b > 0 {
        out.push(b'-');
    }
    while h < input.len() {
        let mut m: u32 = 0x10_FFFF;
        for &code_point in input {
            if code_point >= n && code_point < m {
                m = code_point;
            }
        }
        // ada compares in size_t: (m - n) against (0x7fffffff - d) / (h + 1), with d >= 0.
        let room = u64::from((0x7FFF_FFFF - d) as u32) / (h as u64 + 1);
        if u64::from(m - n) > room {
            return false;
        }
        // At most 0x7FFF_FFFF - d (the check above), so the sum fits.
        d += (u64::from(m - n) * (h as u64 + 1)) as i32;
        n = m;
        for &c in input {
            if c < n {
                if d == 0x7FFF_FFFF {
                    return false;
                }
                d += 1;
            }
            if c == n {
                let mut q = d;
                let mut k = BASE;
                loop {
                    let t = threshold(k, bias);
                    if q < t {
                        break;
                    }
                    out.push(digit_to_char(t + ((q - t) % (BASE - t))));
                    q = (q - t) / (BASE - t);
                    k += BASE;
                }
                out.push(digit_to_char(q));
                // h < input.len(), at most the 16,384-byte bound of the callers: the cast
                // is exact.
                bias = adapt(d, (h + 1) as i32, h == b);
                d = 0;
                h += 1;
            }
        }
        d += 1;
        n += 1;
    }
    true
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used, reason = "test code")]
mod tests {
    use super::*;

    fn decode(s: &str) -> Option<String> {
        let mut out = Vec::new();
        punycode_to_utf32(s.as_bytes(), &mut out)
            .then(|| out.iter().map(|&c| char::from_u32(c).unwrap()).collect())
    }

    fn encode(s: &str) -> Option<String> {
        let cps: Vec<u32> = s.chars().map(u32::from).collect();
        let mut out = Vec::new();
        utf32_to_punycode(&cps, &mut out).then(|| String::from_utf8(out).unwrap())
    }

    /// Pairs from Python's `punycode` codec (RFC 3492) and from the IdnaTestV2 data.
    const PAIRS: [(&str, &str); 10] = [
        ("bücher", "bcher-kva"),
        ("münchen", "mnchen-3ya"),
        ("straße", "strae-oqa"),
        ("faß", "fa-hia"),
        ("à", "0ca"),
        ("ü", "tda"),
        ("\u{5D0}\u{308}", "ssa73l"),
        ("株式会社", "6oqv20b1zgzxr"), // ada tests/max_input_length.cpp:236-253 (U+337F mapped)
        ("abc", "abc-"),
        ("", ""),
    ];

    #[test]
    fn known_pairs() {
        for (unicode, puny) in PAIRS {
            assert_eq!(encode(unicode).as_deref(), Some(puny), "{unicode:?}");
            if !unicode.is_empty() && !unicode.is_ascii() {
                assert_eq!(decode(puny).as_deref(), Some(unicode), "{puny:?}");
                assert!(verify_punycode(puny.as_bytes()), "{puny:?}");
            }
        }
        // "abc-": the ASCII part, a delimiter, no digits.
        assert_eq!(decode("abc-").as_deref(), Some("abc"));
    }

    #[test]
    fn mixed_label_spelling_xn_dash_dash() {
        // ada's test idna_mixed_label_xn_prefix_regression (tests/basic_tests.cpp:1477-1489):
        // the encoded form starts with "xn--", the decoded label does not, so it decodes.
        let label = "\u{33FF}\u{33FD}xn--";
        let puny = encode(label).unwrap();
        assert!(puny.starts_with("xn--"), "{puny}");
        assert_eq!(decode(&puny).as_deref(), Some(label));
        assert!(verify_punycode(puny.as_bytes()));
        // A decoded label that starts with "xn--" fails (whatwg/url#803).
        let double = encode("xn--ü").unwrap();
        assert_eq!(double, "xn---3ra"); // Python's punycode codec
        assert_eq!(decode(&double), None);
        assert!(!verify_punycode(double.as_bytes()));
    }

    #[test]
    fn decode_failures() {
        for bad in [
            "ü-abc",      // a byte at or above 0x80 in the ASCII part
            "abc-ü",      // and after it
            "A",          // upper case is not a digit here
            "a!",         // not a digit
            "b",          // a cut digit run: 1 is not below t = 1, and the input ends
            "9999999999", // 35 is never below t: w passes 0x7FFF_FFFF first
        ] {
            let mut out = Vec::new();
            assert!(!punycode_to_utf32(bad.as_bytes(), &mut out), "{bad:?}");
            assert!(!verify_punycode(bad.as_bytes()), "{bad:?}");
        }
        // The decoder does not check the range: Python's punycode codec encodes a lone
        // U+D800 as "ib9b", and it decodes (the map step rejects it later).
        let mut out = Vec::new();
        assert!(punycode_to_utf32(b"ib9b", &mut out));
        assert_eq!(out, [0xD800]);
        assert!(verify_punycode(b"ib9b"));
        let mut out = Vec::new();
        assert!(punycode_to_utf32(b"ab-ge4l", &mut out));
        assert_eq!(out, [0x61, 0xDFFF, 0x62]);
    }

    #[test]
    fn the_2_decoders_differ_on_a_leading_delimiter() {
        // punycode_to_utf32 starts the digits at the '-' (not a digit): a failure.
        // verify_punycode drops the '-' and decodes the rest.
        let mut out = Vec::new();
        assert!(!punycode_to_utf32(b"-tda", &mut out));
        assert!(verify_punycode(b"-tda"));
        assert!(!punycode_to_utf32(b"-", &mut Vec::new()));
        assert!(verify_punycode(b"-"));
        // Elsewhere they agree.
        for s in [
            "tda",
            "bcher-kva",
            "a-b-tda",
            "--tda",
            "",
            "a-",
            "b",
            "ib9b",
        ] {
            let mut out = Vec::new();
            assert_eq!(
                punycode_to_utf32(s.as_bytes(), &mut out),
                verify_punycode(s.as_bytes()),
                "{s:?}"
            );
        }
    }

    #[test]
    fn encode_failures() {
        let mut out = Vec::new();
        assert!(!utf32_to_punycode(&[0x61, 0xD800], &mut out));
        assert!(!utf32_to_punycode(&[0xDFFF], &mut out));
        assert!(!utf32_to_punycode(&[0x11_0000], &mut out));
        assert!(utf32_to_punycode(
            &[0x10_FFFF, 0xE000, 0xD7FF],
            &mut Vec::new()
        ));
    }

    #[test]
    fn round_trips_on_seeded_labels() {
        // Encode then decode gives the input, and verify_punycode agrees (the url_idna fuzz
        // check of R38 section 9.5, here on a fixed seed). Labels that start with "xn--"
        // are left out: their decode fails by design.
        let pool: Vec<u32> = [
            0x61, 0x7A, 0x30, 0x2D, 0xDF, 0xE0, 0x3B1, 0x5D0, 0x627, 0x915, 0x4E00, 0xAC00,
            0x1F600, 0x10_FFFF, 0x20000, 0xFFFD,
        ]
        .to_vec();
        let mut state = 0x1234_5678_9ABC_DEF1u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..20_000 {
            let len = (next() % 24) as usize;
            let label: Vec<u32> = (0..len)
                .map(|_| pool[(next() % pool.len() as u64) as usize])
                .collect();
            if label.starts_with(&[0x78, 0x6E, 0x2D, 0x2D]) {
                continue;
            }
            let mut puny = Vec::new();
            assert!(utf32_to_punycode(&label, &mut puny), "{label:X?}");
            let mut back = Vec::new();
            assert!(
                punycode_to_utf32(&puny, &mut back),
                "{label:X?} -> {:?}",
                String::from_utf8_lossy(&puny)
            );
            assert_eq!(back, label, "{:?}", String::from_utf8_lossy(&puny));
            assert!(
                verify_punycode(&puny),
                "{:?}",
                String::from_utf8_lossy(&puny)
            );
        }
    }
}
