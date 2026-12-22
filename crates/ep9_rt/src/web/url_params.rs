//! The string steps of `lib/url.js` that one host call does (map M4 W7 piece P4a USP; a port of
//! `parseParams` and `decodeFormComponent` of node v24.22.1's `lib/internal/url.js`, MIT):
//!
//! ```text
//!  n.parseParams("?a=1&b=x+y%21")            the application/x-www-form-urlencoded parser
//!      ─► ["a", "1", "b", "x y!"]            a name or value with no '+' and no '%' is a substring
//!      ─► undefined                          a string that is not ASCII and has a '+' or a '%':
//!                                            node's byte path keeps 8 bits of a unit, lib/url.js
//!                                            has its steps
//!  n.slice(v, from, to)                      String.prototype.slice.call(v, from, to)
//!  n.toUSVString(s)                          s with U+FFFD for each lone surrogate; s itself when
//!                                            it has none
//! ```
//!
//! node pushes each name and value to its list. `n.parseParams` does the steps of push: a `[[Set]]`
//! of each index, then of the length, so an index setter of `Array.prototype` (user code) sees them.
//! So no view of a string lives over a store.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, FlatStr, JsArray, JsResult, JsStr, JsString, Local};

use super::fetch::well_formed;
use super::url::string_arg;

/// The value of the hex digit `c`.
fn hex(c: Option<&u8>) -> Option<u8> {
    let digit = char::from(*c?).to_digit(16)?;
    u8::try_from(digit).ok()
}

/// The percent-decoded form of `s` with each `+` as a space; a `%` with no 2 hex digits stays.
fn decode(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut rest = s;
    while let Some((&c, tail)) = rest.split_first() {
        rest = tail;
        out.push(match c {
            b'+' => b' ',
            b'%' => match (hex(tail.first()), hex(tail.get(1))) {
                (Some(high), Some(low)) => {
                    rest = tail.get(2..).unwrap_or_default();
                    high << 4 | low
                }
                _ => c,
            },
            _ => c,
        });
    }
    out
}

/// What the parser needs to know of a string.
struct FormText<'s> {
    flat: Local<'s, FlatStr>,
    len: usize,
    /// It has a `+` or a `%` (then it is ASCII).
    encoded: bool,
}

impl<'s> FormText<'s> {
    /// The place of the first unit `c` in `from..to`.
    fn find(&self, cx: &Cx<'s>, c: u8, from: usize, to: usize) -> Option<usize> {
        let at = match cx.json_units(self.flat) {
            JsStr::Latin1(b) => b.get(from..to)?.iter().position(|&x| x == c),
            JsStr::Utf16(u) => u.get(from..to)?.iter().position(|&x| x == u16::from(c)),
        };
        at.map(|i| from + i)
    }

    /// The name or value at `from..to`.
    fn piece(&self, cx: &mut Cx<'s>, from: usize, to: usize) -> JsResult<Local<'s, JsString>> {
        if self.encoded {
            // The view ends here: no allocation of the heap while it lives.
            let decoded = match cx.json_units(self.flat) {
                JsStr::Latin1(b) => b
                    .get(from..to)
                    .filter(|b| b.iter().any(|&c| c == b'+' || c == b'%'))
                    .map(decode),
                JsStr::Utf16(_) => None,
            };
            if let Some(bytes) = decoded {
                return cx.new_string(&String::from_utf8_lossy(&bytes));
            }
        }
        cx.substring(self.flat, from, to)
    }
}

/// The steps of `list.push(name, value)`.
fn push<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    name: Local<'s, JsString>,
    value: Local<'s, JsString>,
) -> JsResult<()> {
    let n = cx.array_length(list).unwrap_or(0);
    cx.set_index(list, n, name, true)?;
    cx.set_index(list, n + 1, value, true)?;
    if !cx.array_length_is(list, n + 2) {
        cx.set(list, "length", Local::number((n + 2) as f64), true)?;
    }
    Ok(())
}

/// `n.parseParams(s)`.
pub(super) fn host_parse_params<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = string_arg(cx, &args, 0, "parseParams")?;
    let flat = cx.flatten(s)?;
    let (ascii, encoded, question) = match cx.json_units(flat) {
        JsStr::Latin1(b) => (
            b.is_ascii(),
            b.iter().any(|&c| c == b'+' || c == b'%'),
            b.first() == Some(&b'?'),
        ),
        JsStr::Utf16(u) => (
            false,
            u.iter()
                .any(|&c| c == u16::from(b'+') || c == u16::from(b'%')),
            u.first() == Some(&u16::from(b'?')),
        ),
    };
    if encoded && !ascii {
        return Ok(Local::undefined());
    }
    let text = FormText {
        flat,
        len: cx.string_len(flat),
        encoded,
    };
    let list = cx.new_array();
    let mut i = usize::from(question);
    while i < text.len {
        cx.poll_interrupt()?;
        let end = text.find(cx, b'&', i, text.len).unwrap_or(text.len);
        if end != i {
            let eq = text.find(cx, b'=', i, end);
            let name = text.piece(cx, i, eq.unwrap_or(end))?;
            let value = text.piece(cx, eq.map_or(end, |eq| eq + 1), end)?;
            push(cx, list, name, value)?;
        }
        i = end + 1;
    }
    Ok(list.into())
}

/// The relative index `v` (String.prototype.slice, steps 4 to 9) in a string of `len` units.
fn relative<'s>(cx: &mut Cx<'s>, v: Local<'s>, len: usize) -> JsResult<usize> {
    let i = match v.as_int32() {
        Some(i) => f64::from(i),
        None => cx.to_integer_or_infinity(v)?,
    };
    let len = len as f64;
    Ok(if i < 0.0 {
        (len + i).max(0.0) as usize
    } else {
        i.min(len) as usize
    })
}

/// `n.slice(v, from, to)`: String.prototype.slice (sec-string.prototype.slice) of `v`.
pub(super) fn host_slice<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let v = args.get(0);
    let s = match v.as_string() {
        Some(s) => s,
        None if v.is_undefined() || v.is_null() => {
            return Err(cx.throw_type_error("String.prototype.slice called on null or undefined"));
        }
        None => cx.to_string(v)?,
    };
    let len = cx.string_len(s);
    let from = relative(cx, args.get(1), len)?;
    let to = args.get(2);
    let to = if to.is_undefined() {
        len
    } else {
        relative(cx, to, len)?
    };
    Ok(cx.substring(s, from, to.max(from))?.into())
}

/// `n.toUSVString(s)`.
pub(super) fn host_to_usv_string<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = string_arg(cx, &args, 0, "toUSVString")?;
    Ok(well_formed(cx, s)?.into())
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn the_form_decoder() {
        let rows: [(&str, &[u8]); 12] = [
            ("", b""),
            ("a+b", b"a b"),
            ("%41%2b%2B+", b"A++ "),
            ("%", b"%"),
            ("%4", b"%4"),
            ("%zz", b"%zz"),
            ("%4z", b"%4z"),
            ("%%41", b"%A"),
            ("%4%41", b"%4A"),
            ("%+1", b"% 1"),
            ("%ff%00", b"\xff\0"),
            ("%E2%82%AC", "\u{20ac}".as_bytes()),
        ];
        for (input, want) in rows {
            assert_eq!(decode(input.as_bytes()), want, "{input}");
        }
    }
}
