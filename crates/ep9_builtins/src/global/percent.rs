//! The escapes of a one-byte text (PERCENT-LATIN1): `encodeURI`, `encodeURIComponent` and `escape` with
//! `%XX`, and their inverses, in one pass over the bytes. A text with nothing to do is its own result. The escapes
//! of a two-byte text take one pass over its units. Every other text (a two-byte one or one that the inverse
//! refuses, a lone surrogate for the first two) takes the steps in `global.rs`.

use ep9_vm::{Cx, FlatStr, JsResult, JsStr, Local};

const HEX: &[u8; 16] = b"0123456789ABCDEF";

/// How many bytes each byte of a text gives: 1 (itself), 3 (`%XX`) or 6 (`%XX%XX`, UTF-8).
pub(super) type Widths = [u8; 256];

/// The table of the bytes `stay`, which are kept beside the ASCII letters and digits.
const fn widths(stay: &[u8], utf8: bool) -> Widths {
    let mut t = [3u8; 256];
    let mut b = 0;
    while b < 256 {
        if (b as u8).is_ascii_alphanumeric() {
            t[b] = 1;
        } else if b >= 0x80 && utf8 {
            t[b] = 6;
        }
        b += 1;
    }
    let mut i = 0;
    while i < stay.len() {
        t[stay[i] as usize] = 1;
        i += 1;
    }
    t
}

/// §19.2.6.4 and §19.2.6.3 (Encode), §B.2.1.1 (escape).
pub(super) static COMPONENT: Widths = widths(b"-_.!~*'()", true);
pub(super) static URI: Widths = widths(b"-_.!~*'();/?:@&=+$,#", true);
pub(super) static ESCAPE: Widths = widths(b"_@*+-./", false);

/// The bytes of a result on the stack; a longer one takes a vector.
const SHORT: usize = 256;

/// `v` with an escape for each unit that `t` does not keep. `None`: the caller takes the steps.
pub(super) fn escaped<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    t: &Widths,
) -> JsResult<Option<Local<'s>>> {
    let Some(flat) = flat_of(cx, v)? else {
        return Ok(None);
    };
    let text = match cx.json_units(flat) {
        JsStr::Latin1(text) => text,
        JsStr::Utf16(_) => return escaped_two_byte(cx, flat, t),
    };
    let size: usize = text.iter().map(|&b| usize::from(t[usize::from(b)])).sum();
    if size == text.len() {
        return Ok(Some(v));
    }
    if size > crate::string::MAX_LENGTH {
        return Ok(None);
    }
    let (mut short, mut long) = ([0u8; SHORT], Vec::new());
    let out = room(&mut short, &mut long, size);
    let mut at = 0;
    for &b in text {
        // (UTF-8 of U+0080 to U+00FF: two octets)
        let octets = match t[usize::from(b)] {
            1 => {
                out[at] = b;
                at += 1;
                continue;
            }
            3 => [b, 0],
            _ => [0xC0 | (b >> 6), 0x80 | (b & 0x3F)],
        };
        for &o in &octets[..usize::from(t[usize::from(b)]) / 3] {
            let escape = [b'%', HEX[usize::from(o >> 4)], HEX[usize::from(o & 15)]];
            out[at..at + 3].copy_from_slice(&escape);
            at += 3;
        }
    }
    debug_assert_eq!(at, size);
    cx.new_string_latin1(&out[..at]).map(|s| Some(s.value()))
}

/// [`escaped`] of the two-byte string `s`. (A function of its own: its buffers are not in the frame of the other one.)
#[inline(never)]
fn escaped_two_byte<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, FlatStr>,
    t: &Widths,
) -> JsResult<Option<Local<'s>>> {
    let JsStr::Utf16(text) = cx.json_units(s) else {
        return Ok(None);
    };
    let (mut short, mut long) = ([0u8; SHORT], Vec::new());
    match escaped_wide(text, t, &mut short, &mut long) {
        Some(made) => cx.new_string_latin1(made).map(|s| Some(s.value())),
        None => Ok(None),
    }
}

/// [`escaped`] of the units `text`, in `short`, or in `long` for a long result. `None`: a lone surrogate, which has no
/// UTF-8 form, or a result past the string limit.
fn escaped_wide<'b>(
    text: &[u16],
    t: &Widths,
    short: &'b mut [u8; SHORT],
    long: &'b mut Vec<u8>,
) -> Option<&'b [u8]> {
    // (`escape` has `%uXXXX` for a unit above U+00FF)
    let utf8 = t[0x80] == 6;
    let is = |u: Option<&u16>, first: u16| u.is_some_and(|&u| u & 0xFC00 == first);
    let mut size = 0;
    for (i, &u) in text.iter().enumerate() {
        size += match u {
            0..0x100 => usize::from(t[usize::from(u)]),
            _ if !utf8 => 6,
            0x100..0x800 => 6,
            // Four octets for a pair: six bytes for each half.
            0xD800..0xDC00 if is(text.get(i + 1), 0xDC00) => 6,
            0xDC00..0xE000 if i > 0 && is(text.get(i - 1), 0xD800) => 6,
            0xD800..0xE000 => return None,
            _ => 9,
        };
    }
    if size > crate::string::MAX_LENGTH {
        return None;
    }
    let out = room(short, long, size);
    let mut at = 0;
    // The high half of the pair that is open.
    let mut high = 0;
    for &u in text {
        let six = |u: u16, shift: u32| 0x80 | (u >> shift & 0x3F) as u8;
        let (octets, n) = match u {
            0..0x100 if t[usize::from(u)] == 1 => {
                out[at] = u as u8;
                at += 1;
                continue;
            }
            0x100.. if !utf8 => {
                let digit = |shift: u32| HEX[usize::from(u >> shift & 15)];
                let escape = [b'%', b'u', digit(12), digit(8), digit(4), digit(0)];
                out[at..at + 6].copy_from_slice(&escape);
                at += 6;
                continue;
            }
            0..0x80 => ([u as u8, 0, 0, 0], 1),
            _ if !utf8 => ([u as u8, 0, 0, 0], 1),
            0x80..0x800 => ([0xC0 | (u >> 6) as u8, six(u, 0), 0, 0], 2),
            0xD800..0xDC00 => {
                high = u;
                continue;
            }
            0xDC00..0xE000 => {
                // The bits above the low 10 ones of the code point.
                let top = (high & 0x3FF) + 0x40;
                let octets = [
                    0xF0 | (top >> 8) as u8,
                    six(top, 2),
                    0x80 | ((top & 3) << 4) as u8 | (u >> 6 & 15) as u8,
                    six(u, 0),
                ];
                (octets, 4)
            }
            _ => ([0xE0 | (u >> 12) as u8, six(u, 6), six(u, 0), 0], 3),
        };
        for &o in &octets[..n] {
            let escape = [b'%', HEX[usize::from(o >> 4)], HEX[usize::from(o & 15)]];
            out[at..at + 3].copy_from_slice(&escape);
            at += 3;
        }
    }
    debug_assert_eq!(at, size);
    Some(&out[..at])
}

/// What [`unescaped`] does with an escape.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Inverse {
    /// Decode (§19.2.6.6) that keeps the escapes of `;/?:@&=+$,#`.
    Uri,
    /// Decode with no kept escape.
    Component,
    /// unescape (§B.2.1.2): a `%` with no two digits after it stays.
    Unescape,
}

/// `v` with the character for each `%XX`. `None`: the caller takes the steps.
pub(super) fn unescaped<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    how: Inverse,
) -> JsResult<Option<Local<'s>>> {
    let Some(flat) = flat_of(cx, v)? else {
        return Ok(None);
    };
    let JsStr::Latin1(text) = cx.json_units(flat) else {
        return Ok(None);
    };
    let Some(first) = text.iter().position(|&b| b == b'%') else {
        return Ok(Some(v));
    };
    let (mut short, mut long) = ([0u8; SHORT], Vec::new());
    let out = room(&mut short, &mut long, text.len());
    out[..first].copy_from_slice(&text[..first]);
    let (from, at) = match decode(text, how, out, (first, first)) {
        End::Done(n) => return cx.new_string_latin1(&out[..n]).map(|s| Some(s.value())),
        End::Wide(from, at) => (from, at),
        End::Steps => return Ok(None),
    };
    // A character above U+007F, or a unit of `%uXXXX`: the rest with two bytes per unit.
    let (mut short, mut long) = ([0u16; SHORT], Vec::new());
    let units = room(&mut short, &mut long, text.len());
    for (u, &b) in units.iter_mut().zip(&out[..at]) {
        *u = b.into();
    }
    match decode(text, how, units, (from, at)) {
        End::Done(n) => cx.new_string_utf16(&units[..n]).map(|s| Some(s.value())),
        _ => Ok(None),
    }
}

/// How [`decode`] ends: with the count of units, at an escape (its place, the units before it) that needs units
/// of two bytes, or at one that the steps answer (an error).
enum End {
    Done(usize),
    Wide(usize, usize),
    Steps,
}

/// Decodes `text` from the place `from` on into `out`, which has `at` units.
#[inline(always)]
fn decode<T: Copy + From<u8> + TryFrom<u16>>(
    text: &[u8],
    how: Inverse,
    out: &mut [T],
    (mut from, mut at): (usize, usize),
) -> End {
    let digit = |i: usize| text.get(i).and_then(|&d| char::from(d).to_digit(16));
    let byte = |i: usize| Some(digit(i)? * 16 + digit(i + 1)?);
    while let Some(&b) = text.get(from) {
        let (mut c, mut used) = (b, 1);
        if b == b'%' {
            match byte(from + 1) {
                Some(x) if x < 0x80 || how == Inverse::Unescape => {
                    let x = x as u8;
                    if how != Inverse::Uri || !b";/?:@&=+$,#".contains(&x) {
                        (c, used) = (x, 3);
                    }
                }
                Some(x) => {
                    if size_of::<T>() == 1 {
                        return End::Wide(from, at);
                    }
                    let next = |i: usize| {
                        let x =
                            (text.get(from + 3 * i) == Some(&b'%')).then(|| byte(from + 3 * i + 1));
                        x.flatten().filter(|x| x & 0xC0 == 0x80).map(|x| x & 0x3F)
                    };
                    let Some((c, bytes)) = character(x, next) else {
                        return End::Steps;
                    };
                    for &mut u in c.encode_utf16(&mut [0; 2]) {
                        // (T is u16)
                        let Ok(u) = T::try_from(u) else {
                            return End::Steps;
                        };
                        out[at] = u;
                        at += 1;
                    }
                    from += 3 * bytes;
                    continue;
                }
                None if how != Inverse::Unescape => return End::Steps,
                None => {
                    if text.get(from + 1) == Some(&b'u')
                        && let (Some(h), Some(l)) = (byte(from + 2), byte(from + 4))
                    {
                        let Ok(u) = T::try_from((h * 256 + l) as u16) else {
                            return End::Wide(from, at);
                        };
                        out[at] = u;
                        at += 1;
                        from += 6;
                        continue;
                    }
                }
            }
        }
        out[at] = c.into();
        at += 1;
        from += used;
    }
    End::Done(at)
}

/// The character of the UTF-8 sequence with the first byte `x` (0x80 or more) and the count of its bytes;
/// `next(i)`: the low bits of its byte `i`, if that is there.
#[inline]
fn character(x: u32, next: impl Fn(usize) -> Option<u32>) -> Option<(char, usize)> {
    let (n, least, mut c) = match x {
        0xC0..=0xDF => (2, 0x80, x & 0x1F),
        0xE0..=0xEF => (3, 0x800, x & 0x0F),
        0xF0..=0xF7 => (4, 0x1_0000, x & 0x07),
        _ => return None,
    };
    for i in 1..n {
        c = c << 6 | next(i)?;
    }
    if c < least {
        return None;
    }
    char::from_u32(c).map(|c| (c, n))
}

/// `v` as a flat string, if it is a string.
fn flat_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Local<'s, FlatStr>>> {
    v.as_string().map(|s| cx.flatten(s)).transpose()
}

/// A buffer of at least `size` units.
fn room<'a, T: Copy + Default>(
    short: &'a mut [T; SHORT],
    long: &'a mut Vec<T>,
    size: usize,
) -> &'a mut [T] {
    if size <= SHORT {
        return short;
    }
    long.resize(size, T::default());
    long
}
