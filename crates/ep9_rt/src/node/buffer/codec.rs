//! The 7 text encodings of `Buffer` (node's `lib/buffer.js` over its `src/string_bytes.cc`,
//! simdutf and `src/base64-inl.h`): plain Rust, no `Cx` and no JS value.
//!
//! ```text
//!  byte_len(text, enc)       the bytes that node makes room for (`Buffer.byteLength`): exact for
//!                            utf8, utf16le, latin1 and ascii; an upper limit for base64 and hex
//!  encode(text, enc, room)   the bytes of the text, at most `room`; a char is never cut in two
//!  decode(bytes, enc)        the text of the bytes: Latin-1 bytes or UTF-16 units
//!
//!   encoding            to bytes                                   to text
//!   utf8                a lone surrogate is EF BF BD               a bad part is U+FFFD
//!   utf16le (ucs2)      2 bytes per unit                           an odd last byte is dropped
//!   latin1 (binary)     the low byte of each unit                  a unit per byte
//!   ascii               as latin1                                  the low 7 bits of each byte
//!   hex                 stops at the first pair that is not hex    2 lower-case digits per byte
//!   base64, base64url   both alphabets; a char that is in no       base64: + / and = at the end;
//!                       alphabet is skipped; a = ends the text     base64url: - _ and no =
//!                       (hex and base64: the low byte of a unit)
//! ```
//!
//! Every length is checked before a byte is written, and no function panics on any input (the
//! lints of `node/mod.rs`; the random test of this file against a slow form of each rule).

use ep9_vm::JsStr;

/// An encoding of `Buffer`. The numbers are the ids that `lib/buffer.js` passes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Enc {
    Utf8 = 0,
    Utf16le = 1,
    Latin1 = 2,
    Ascii = 3,
    Base64 = 4,
    Base64url = 5,
    Hex = 6,
}

impl Enc {
    /// The encoding with the id `id`.
    pub(crate) fn of_id(id: i32) -> Option<Enc> {
        Some(match id {
            0 => Enc::Utf8,
            1 => Enc::Utf16le,
            2 => Enc::Latin1,
            3 => Enc::Ascii,
            4 => Enc::Base64,
            5 => Enc::Base64url,
            6 => Enc::Hex,
            _ => return None,
        })
    }

    /// The encoding that the name `name` means (node's `getEncodingOps`: any case).
    pub(crate) fn of_name(name: JsStr<'_>) -> Option<Enc> {
        let JsStr::Latin1(name) = name else {
            return None;
        };
        // (no name is longer than 9 bytes)
        let mut lower = [0u8; 9];
        let lower = lower.get_mut(..name.len())?;
        lower.copy_from_slice(name);
        lower.make_ascii_lowercase();
        Some(match &*lower {
            b"utf8" | b"utf-8" => Enc::Utf8,
            b"utf16le" | b"utf-16le" | b"ucs2" | b"ucs-2" => Enc::Utf16le,
            b"latin1" | b"binary" => Enc::Latin1,
            b"ascii" => Enc::Ascii,
            b"base64" => Enc::Base64,
            b"base64url" => Enc::Base64url,
            b"hex" => Enc::Hex,
            _ => return None,
        })
    }
}

/// The text of a decode.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Text {
    Latin1(Vec<u8>),
    Utf16(Vec<u16>),
}

impl Text {
    /// The length in UTF-16 units.
    pub(crate) fn len(&self) -> usize {
        match self {
            Text::Latin1(b) => b.len(),
            Text::Utf16(u) => u.len(),
        }
    }
}

// ---- lengths -------------------------------------------------------------------------------------

fn is_lead(u: u16) -> bool {
    u & 0xFC00 == 0xD800
}

fn is_trail(u: u16) -> bool {
    u & 0xFC00 == 0xDC00
}

/// The UTF-8 length of a text. A lone surrogate has the 3 bytes of U+FFFD; a pair has 4, so 2 less
/// than two units of 3. The loops have no branch, and the count of a run fits in the type of an
/// item (255 bytes of at most 1; 16,384 units of at most 3), so the compiler uses vector code with
/// a full lane for each item.
pub(crate) fn utf8_len(text: JsStr<'_>) -> usize {
    match text {
        JsStr::Latin1(b) => {
            let high = |run: &[u8]| usize::from(run.iter().map(|&c| c >> 7).sum::<u8>());
            b.len() + b.chunks(255).map(high).sum::<usize>()
        }
        JsStr::Utf16(u) => {
            let size = |c: u16| 1 + u16::from(c >= 0x80) + u16::from(c >= 0x800);
            let units = |run: &[u16]| usize::from(run.iter().map(|&c| size(c)).sum::<u16>());
            // (one more unit than the run: the second half of a pair)
            let pair = |w: (&u16, &u16)| u16::from(is_lead(*w.0) & is_trail(*w.1));
            let next = u.get(1..).unwrap_or_default();
            let pairs =
                |(a, b): (&[u16], &[u16])| usize::from(a.iter().zip(b).map(pair).sum::<u16>());
            u.chunks(1 << 14).map(units).sum::<usize>()
                - 2 * u
                    .chunks(1 << 14)
                    .zip(next.chunks(1 << 14))
                    .map(pairs)
                    .sum::<usize>()
        }
    }
}

fn len_of(text: JsStr<'_>) -> usize {
    match text {
        JsStr::Latin1(b) => b.len(),
        JsStr::Utf16(u) => u.len(),
    }
}

fn unit(text: JsStr<'_>, i: usize) -> u16 {
    match text {
        JsStr::Latin1(b) => b.get(i).map_or(0, |&c| u16::from(c)),
        JsStr::Utf16(u) => u.get(i).copied().unwrap_or(0),
    }
}

/// `Buffer.byteLength(text, enc)`.
pub(crate) fn byte_len(text: JsStr<'_>, enc: Enc) -> usize {
    let n = len_of(text);
    match enc {
        Enc::Utf8 => utf8_len(text),
        Enc::Utf16le => n * 2,
        Enc::Latin1 | Enc::Ascii => n,
        Enc::Hex => n / 2,
        Enc::Base64 | Enc::Base64url => {
            // node's base64ByteLength: at most 2 `=` at the end do not count.
            let pad = u16::from(b'=');
            let mut n = n;
            if n > 0 && unit(text, n - 1) == pad {
                n -= 1;
            }
            if n > 1 && unit(text, n - 1) == pad {
                n -= 1;
            }
            // (a string has less than 2^29 units)
            n * 3 / 4
        }
    }
}

// ---- text to bytes -------------------------------------------------------------------------------

/// The bytes of `text` in `enc`, at most `room` of them.
pub(crate) fn encode(text: JsStr<'_>, enc: Enc, room: usize) -> Vec<u8> {
    match (enc, text) {
        (Enc::Utf8, _) => to_utf8(text, room),
        (Enc::Latin1 | Enc::Ascii, JsStr::Latin1(b)) => head(b, room).to_vec(),
        (Enc::Latin1 | Enc::Ascii, JsStr::Utf16(u)) => {
            head(u, room).iter().map(|&c| c as u8).collect::<Vec<u8>>()
        }
        (Enc::Utf16le, JsStr::Latin1(b)) => {
            let b = head(b, room / 2);
            let mut out: Vec<u8> = vec![0; b.len() * 2];
            for (d, &c) in out.as_chunks_mut::<2>().0.iter_mut().zip(b) {
                *d = [c, 0];
            }
            out
        }
        (Enc::Utf16le, JsStr::Utf16(u)) => {
            let u = head(u, room / 2);
            let mut out: Vec<u8> = vec![0; u.len() * 2];
            for (d, &c) in out.as_chunks_mut::<2>().0.iter_mut().zip(u) {
                *d = c.to_le_bytes();
            }
            out
        }
        (Enc::Hex, JsStr::Latin1(b)) => hex_to_bytes(b, room),
        (Enc::Hex, JsStr::Utf16(u)) => hex_to_bytes(u, room),
        (Enc::Base64 | Enc::Base64url, JsStr::Latin1(b)) => base64_to_bytes(b, room),
        (Enc::Base64 | Enc::Base64url, JsStr::Utf16(u)) => base64_to_bytes(u, room),
    }
}

/// The first `n` items, or all if there are fewer.
fn head<T>(s: &[T], n: usize) -> &[T] {
    s.get(..n).unwrap_or(s)
}

/// The UTF-8 bytes of the chars that fit in `room` (the transcoder of the URL code, which has a
/// fast form for ASCII).
fn to_utf8(text: JsStr<'_>, room: usize) -> Vec<u8> {
    // Each unit has at least 1 byte, so the units behind `room` are never read.
    let near = match text {
        JsStr::Latin1(b) => JsStr::Latin1(head(b, room)),
        JsStr::Utf16(u) => JsStr::Utf16(head(u, room)),
    };
    let mut buf: Vec<u8> = Vec::new();
    let (bytes, same) = crate::web::utf8_of(near, &mut buf);
    let (fits, same) = (bytes.len() <= room, same.then(|| bytes.to_vec()));
    match (fits, same, near) {
        (true, Some(bytes), _) => bytes,
        (true, None, _) => buf,
        (false, _, JsStr::Latin1(b)) => latin1_to_utf8(b, room),
        (false, _, JsStr::Utf16(u)) => crate::web::encode_into_prefix(u, room).1,
    }
}

fn latin1_to_utf8(b: &[u8], room: usize) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(room.min(b.len() * 2));
    for &c in b {
        if c < 0x80 {
            if out.len() == room {
                break;
            }
            out.push(c);
        } else {
            if out.len() + 2 > room {
                break;
            }
            out.extend_from_slice(&[0xC0 | (c >> 6), 0x80 | (c & 0x3F)]);
        }
    }
    out
}

/// No digit of the hex and base64 tables.
const NONE: u8 = 0xFF;

/// The value of each ASCII hex digit, else [`NONE`].
static HEX_VALUE: [u8; 256] = {
    let mut t = [NONE; 256];
    let mut i = 0;
    #[allow(clippy::indexing_slicing)] // (a constant: checked by the compiler)
    while i < 16 {
        t[b"0123456789abcdef"[i] as usize] = i as u8;
        t[b"0123456789ABCDEF"[i] as usize] = i as u8;
        i += 1;
    }
    t
};

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const BASE64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// The value of each char of the 2 base64 alphabets, else [`NONE`].
static BASE64_VALUE: [u8; 256] = {
    let mut t = [NONE; 256];
    let mut i = 0;
    #[allow(clippy::indexing_slicing)] // (a constant: checked by the compiler)
    while i < 64 {
        t[BASE64[i] as usize] = i as u8;
        t[BASE64URL[i] as usize] = i as u8;
        i += 1;
    }
    t
};

/// The value of the unit `c`. As in node, only its low byte counts: U+0142 is `B` here.
fn value_in(table: &[u8; 256], c: impl Into<u32>) -> u8 {
    let c: u32 = c.into();
    table.get(usize::from(c as u8)).copied().unwrap_or(NONE)
}

fn hex_to_bytes<T: Copy + Into<u32>>(text: &[T], room: usize) -> Vec<u8> {
    let (pairs, _) = text.as_chunks::<2>();
    let pairs = head(pairs, room);
    let mut out: Vec<u8> = Vec::with_capacity(pairs.len());
    for &[a, b] in pairs {
        let (a, b) = (value_in(&HEX_VALUE, a), value_in(&HEX_VALUE, b));
        // (both are below 16 or NONE)
        if a | b > 15 {
            break;
        }
        out.push(a << 4 | b);
    }
    out
}

/// node's base64 decode (see the table of the module docs).
fn base64_to_bytes<T: Copy + Into<u32>>(text: &[T], room: usize) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(room.min(text.len() / 4 * 3 + 3));
    let (quads, _) = text.as_chunks::<4>();
    let mut done = 0;
    for &[a, b, c, d] in head(quads, room / 3) {
        let v = [a, b, c, d].map(|c| value_in(&BASE64_VALUE, c));
        let [a, b, c, d] = v.map(u32::from);
        if a | b | c | d > 63 {
            break;
        }
        let word = a << 18 | b << 12 | c << 6 | d;
        out.extend_from_slice(&[(word >> 16) as u8, (word >> 8) as u8, word as u8]);
        done += 4;
    }
    // The rest char by char: a char of no alphabet, the end of the text or the end of the room.
    let (mut word, mut bits) = (0u32, 0u32);
    for &c in text.get(done..).unwrap_or_default() {
        let c: u32 = c.into();
        if c as u8 == b'=' {
            break;
        }
        let v = value_in(&BASE64_VALUE, c);
        if v == NONE {
            continue;
        }
        word = (word << 6 | u32::from(v)) & 0xFFFF;
        bits += 6;
        if bits >= 8 {
            if out.len() == room {
                break;
            }
            bits -= 8;
            out.push((word >> bits) as u8);
        }
    }
    out
}

// ---- bytes to text -------------------------------------------------------------------------------

/// The length of the text of `n` bytes in UTF-16 units, or `None` for utf8 (only the decode
/// knows it; it is at most `n`). `None` in the option means that the number has no place in a
/// `usize`.
pub(crate) fn text_len(n: usize, enc: Enc) -> Option<Option<usize>> {
    Some(match enc {
        Enc::Utf8 => return None,
        Enc::Utf16le => Some(n / 2),
        Enc::Latin1 | Enc::Ascii => Some(n),
        Enc::Hex => n.checked_mul(2),
        Enc::Base64 => n.div_ceil(3).checked_mul(4),
        Enc::Base64url => (n / 3).checked_mul(4).map(|q| match n % 3 {
            0 => q,
            1 => q + 2,
            _ => q + 3,
        }),
    })
}

/// The text of `bytes` in `enc`.
pub(crate) fn decode(bytes: Vec<u8>, enc: Enc) -> Text {
    match enc {
        Enc::Utf8 => utf8_to_text(bytes),
        Enc::Latin1 => Text::Latin1(bytes),
        Enc::Ascii => {
            let mut bytes = bytes;
            for b in &mut bytes {
                *b &= 0x7F;
            }
            Text::Latin1(bytes)
        }
        Enc::Utf16le => {
            let (pairs, _) = bytes.as_chunks::<2>();
            Text::Utf16(
                pairs
                    .iter()
                    .map(|p| u16::from_le_bytes(*p))
                    .collect::<Vec<u16>>(),
            )
        }
        Enc::Hex => {
            let mut out: Vec<u8> = vec![0; bytes.len() * 2];
            let digit = |v: u8| v + b'0' + if v > 9 { b'a' - b'0' - 10 } else { 0 };
            for (d, &b) in out.as_chunks_mut::<2>().0.iter_mut().zip(&bytes) {
                *d = [digit(b >> 4), digit(b & 15)];
            }
            Text::Latin1(out)
        }
        Enc::Base64 => Text::Latin1(bytes_to_base64(&bytes, BASE64, true)),
        Enc::Base64url => Text::Latin1(bytes_to_base64(&bytes, BASE64URL, false)),
    }
}

fn utf8_to_text(bytes: Vec<u8>) -> Text {
    if bytes.is_ascii() {
        return Text::Latin1(bytes);
    }
    // `encode_utf16` of the lossy text: a bad part is U+FFFD, as in the standard's decoder.
    let text = String::from_utf8_lossy(&bytes);
    let mut out: Vec<u16> = Vec::with_capacity(text.len());
    out.extend(text.encode_utf16());
    Text::Utf16(out)
}

fn bytes_to_base64(bytes: &[u8], alphabet: &[u8; 64], pad: bool) -> Vec<u8> {
    let digit = |word: u32, shift: u32| {
        let i = (word >> shift & 63) as usize;
        alphabet.get(i).copied().unwrap_or(b'A')
    };
    let (threes, rest) = bytes.as_chunks::<3>();
    let mut out: Vec<u8> = vec![0; threes.len() * 4];
    for (d, &[a, b, c]) in out.as_chunks_mut::<4>().0.iter_mut().zip(threes) {
        let word = u32::from(a) << 16 | u32::from(b) << 8 | u32::from(c);
        *d = [
            digit(word, 18),
            digit(word, 12),
            digit(word, 6),
            digit(word, 0),
        ];
    }
    match *rest {
        [a] => {
            let word = u32::from(a) << 16;
            out.extend_from_slice(&[digit(word, 18), digit(word, 12)]);
            if pad {
                out.extend_from_slice(b"==");
            }
        }
        [a, b] => {
            let word = u32::from(a) << 16 | u32::from(b) << 8;
            out.extend_from_slice(&[digit(word, 18), digit(word, 12), digit(word, 6)]);
            if pad {
                out.push(b'=');
            }
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const ALL: [Enc; 7] = [
        Enc::Utf8,
        Enc::Utf16le,
        Enc::Latin1,
        Enc::Ascii,
        Enc::Base64,
        Enc::Base64url,
        Enc::Hex,
    ];

    /// The base64 rule char by char, with no table and no group of 4.
    fn slow_base64(text: &[u16]) -> Vec<u8> {
        let mut bits: Vec<bool> = Vec::new();
        for &c in text {
            let c = c as u8;
            let v = match c {
                b'=' => break,
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' | b'-' => 62,
                b'/' | b'_' => 63,
                _ => continue,
            };
            bits.extend((0..6).rev().map(|i| v >> i & 1 == 1));
        }
        let (bytes, _) = bits.as_chunks::<8>();
        bytes
            .iter()
            .map(|b| b.iter().fold(0u8, |n, &bit| n << 1 | u8::from(bit)))
            .collect::<Vec<u8>>()
    }

    /// The bytes of `text` by the rule of each encoding, with room for all.
    fn slow(text: &[u16], enc: Enc) -> Vec<u8> {
        match enc {
            Enc::Utf8 => char::decode_utf16(text.iter().copied())
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect::<String>()
                .into_bytes(),
            Enc::Utf16le => text
                .iter()
                .flat_map(|c| c.to_le_bytes())
                .collect::<Vec<u8>>(),
            Enc::Latin1 | Enc::Ascii => text.iter().map(|&c| c as u8).collect::<Vec<u8>>(),
            Enc::Hex => text
                .as_chunks::<2>()
                .0
                .iter()
                .map_while(|p| {
                    let [a, b] = p.map(|c| char::from(c as u8).to_digit(16));
                    Some((a? << 4 | b?) as u8)
                })
                .collect::<Vec<u8>>(),
            Enc::Base64 | Enc::Base64url => slow_base64(text),
        }
    }

    /// The part of the bytes of a text that fits in `room`: a char stays whole.
    fn cut(text: &[u16], enc: Enc, all: &[u8], room: usize) -> Vec<u8> {
        let mut n = room.min(all.len());
        match enc {
            Enc::Utf16le => n -= n % 2,
            Enc::Utf8 => {
                let mut fits = 0;
                for c in char::decode_utf16(text.iter().copied()) {
                    let len = c.map_or(3, char::len_utf8);
                    if fits + len > n {
                        break;
                    }
                    fits += len;
                }
                n = fits;
            }
            _ => {}
        }
        all.get(..n).unwrap().to_vec()
    }

    struct Random(u64);

    impl Random {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }

        /// A text of up to 70 units from one of 6 kinds of chars.
        fn text(&mut self) -> Vec<u16> {
            const NEAR: [&str; 4] = [
                "0123456789abcdefABCDEF",
                "ABCxyz0189+/-_",
                "AZaz09+/-_= \n%",
                "0aF g\u{142}\u{130}",
            ];
            let len = self.below(70);
            let kind = self.below(6) as usize;
            (0..len)
                .map(|_| match NEAR.get(kind) {
                    Some(set) => {
                        let set = set.encode_utf16().collect::<Vec<u16>>();
                        let i = self.below(set.len() as u64) as usize;
                        *set.get(i).unwrap()
                    }
                    None if kind == 4 => self.below(256) as u16,
                    None => match self.below(6) {
                        0 => 0xD800 + self.below(0x400) as u16,
                        1 => 0xDC00 + self.below(0x400) as u16,
                        2 => self.below(0x800) as u16,
                        3 => self.below(0x1_0000) as u16,
                        _ => self.below(0x80) as u16,
                    },
                })
                .collect::<Vec<u16>>()
        }
    }

    /// Random texts: each encoding against its rule, for each room up to the full length.
    #[test]
    fn encode_against_the_slow_form() {
        let mut random = Random(0x9E37_79B9_7F4A_7C15);
        for _ in 0..3_000 {
            let text = random.text();
            let bytes = text.iter().map(|&c| c as u8).collect::<Vec<u8>>();
            let narrow = text.iter().all(|&c| c < 0x100);
            for enc in ALL {
                let all = slow(&text, enc);
                let len = byte_len(JsStr::Utf16(&text), enc);
                match enc {
                    Enc::Base64 | Enc::Base64url | Enc::Hex => assert!(len >= all.len()),
                    _ => assert_eq!(len, all.len(), "{enc:?} {text:?}"),
                }
                let rooms = [
                    all.len(),
                    usize::MAX,
                    random.below(all.len() as u64 + 2) as usize,
                ];
                for room in rooms {
                    let want = cut(&text, enc, &all, room);
                    let got = encode(JsStr::Utf16(&text), enc, room);
                    assert_eq!(got, want, "{enc:?} {room} {text:?}");
                    if narrow {
                        let got = encode(JsStr::Latin1(&bytes), enc, room);
                        assert_eq!(got, want, "Latin-1 {enc:?} {room} {bytes:?}");
                        assert_eq!(byte_len(JsStr::Latin1(&bytes), enc), len);
                    }
                }
            }
        }
    }

    /// Random bytes: the text has the length that `text_len` says, and it gives the bytes back.
    #[test]
    fn decode_and_back() {
        let mut random = Random(77);
        for _ in 0..3_000 {
            let len = random.below(70);
            let limit = if random.below(2) == 0 { 128 } else { 256 };
            let bytes = (0..len)
                .map(|_| random.below(limit) as u8)
                .collect::<Vec<u8>>();
            for enc in ALL {
                let text = decode(bytes.clone(), enc);
                if let Some(n) = text_len(bytes.len(), enc) {
                    assert_eq!(n, Some(text.len()), "{enc:?}");
                }
                let units = match &text {
                    Text::Latin1(b) => b.iter().map(|&c| u16::from(c)).collect::<Vec<u16>>(),
                    Text::Utf16(u) => u.clone(),
                };
                let back = slow(&units, enc);
                match enc {
                    Enc::Utf8 => assert_eq!(
                        String::from_utf16(&units).unwrap(),
                        String::from_utf8_lossy(&bytes)
                    ),
                    Enc::Ascii => {
                        let low = bytes.iter().map(|b| b & 0x7F).collect::<Vec<u8>>();
                        assert_eq!(back, low);
                    }
                    Enc::Utf16le => assert_eq!(back, bytes.get(..bytes.len() / 2 * 2).unwrap()),
                    _ => assert_eq!(back, bytes, "{enc:?}"),
                }
            }
        }
        assert_eq!(text_len(usize::MAX, Enc::Hex), Some(None));
        assert_eq!(text_len(usize::MAX, Enc::Base64), Some(None));
    }

    #[test]
    fn names() {
        for (name, enc) in [
            ("UTF-8", Some(Enc::Utf8)),
            ("utf-16LE", Some(Enc::Utf16le)),
            ("ucs2", Some(Enc::Utf16le)),
            ("Binary", Some(Enc::Latin1)),
            ("base64url", Some(Enc::Base64url)),
            ("base64urls", None),
            ("", None),
            ("utf 8", None),
        ] {
            assert_eq!(Enc::of_name(JsStr::Latin1(name.as_bytes())), enc, "{name}");
        }
        for enc in ALL {
            assert_eq!(Enc::of_id(enc as i32), Some(enc));
        }
        assert_eq!(Enc::of_id(7), None);
        assert_eq!(Enc::of_id(-1), None);
    }

    /// The counts of `utf8_len` run over more units than one run of its loops has, with a pair on
    /// each side of the end of a run.
    #[test]
    fn utf8_len_of_long_texts() {
        for n in [0, 1, 254, 255, 256, 511, 1000] {
            let high = [0xE9].repeat(n);
            assert_eq!(utf8_len(JsStr::Latin1(&high)), 2 * n);
            assert_eq!(utf8_len(JsStr::Latin1(&b"a".repeat(n))), n);
        }
        for n in [16_382, 16_383, 16_384, 16_385, 40_000] {
            let mut text: Vec<u16> = [0x20AC].repeat(n);
            text.extend_from_slice(&[0xD83D, 0xDE00, 0xD83D, 0x61, 0xDE00]);
            // (a pair; a lone lead, an "a", a lone trail)
            assert_eq!(utf8_len(JsStr::Utf16(&text)), 3 * n + 4 + 3 + 1 + 3);
            let pairs = [0xD83D, 0xDE00].repeat(n);
            assert_eq!(utf8_len(JsStr::Utf16(&pairs)), 4 * n);
        }
    }
}
