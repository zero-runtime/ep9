//! The string checks of `lib/fetch.js` (R40 W2-1): 8 host functions, most of them plain-Rust scans of
//! the code units of a string. They follow undici 7.30.1 (node v24.22.1): `isValidHTTPToken`
//! (lib/core/util.js), `headerValueNormalize` (lib/web/fetch/headers.js),
//! `isValidHeaderValue` (lib/web/fetch/util.js), and the per-unit step of
//! `webidl.converters.ByteString` (the first unit above 0xFF).
//!
//! ```text
//!  n.headerName(s)   Wide(i) ─► i        a unit above 0xFF at i (the ByteString error)
//!                    Bad     ─► -1       empty, or a unit that is not a token char
//!                    Lower   ─► a new string: the name in lower case (ASCII)
//!                    Normal  ─► s itself (0 allocations)
//!  n.headerValue(s)  Wide(i) ─► i
//!                    Bad     ─► -1       NUL, LF or CR inside the trimmed value
//!                    Trim    ─► a new string: s without the HTTP whitespace (tab, LF, CR,
//!                                space) at its 2 ends
//!                    Normal  ─► s itself
//!  n.wideAt(s)       the index of the first unit above 0xFF, or -1 (0 allocations; a Latin-1
//!                    string has none, so it is not scanned)
//!  n.isToken(s)      true when s is a token (a method name)
//!  n.wellFormed(s)   s itself when it has no lone surrogate (0 allocations), else a new string
//!                    with U+FFFD for each (webidl's USVString; here because it is the same
//!                    kind of scan)
//!
//!  n.setPair(list, length, name, value)      Headers.set on the flat list [name, value, ...]
//!    the 2 classes ─► Bad, Wide ─► false     the lib gives the error (in undici's order)
//!    find(list, length, name)
//!      No        ─► false
//!      At(i)     ─► the value at i + 1       ─► true
//!      Absent    ─► the pair at the end      ─► true
//!
//!  n.findPair(list, length, name)            the walk of Headers.get, has and delete
//!    the class ─► Bad, Wide ─► -2            the lib gives the error
//!    find ─► At(i) ─► i;  Absent ─► -1;  No ─► -2
//!
//!  n.copyList(list, length)                  the copy of the list of a Headers
//!    a new array; 0 when the lib must copy it: over 64 elements, a length that is not the
//!    real one, an element that is no string, or an empty value (undici joins it: combineList)
//!
//!  find   the list is read 1 time (Cx::create_list_from_array_like: the elements go to the VM
//!         stack, no index becomes text); then the names at 0, 2, 4, ...: the length, then the
//!         text. No: a length that is not the real one, a name that is no string, or 2 hits.
//!         A list over 256 elements is not read: the lib runs its own steps
//! ```
//!
//! false means that the list was not changed: all checks and the walk come before the first
//! write. On false and on -2 the lib runs its own steps.
//!
//! Each function flattens its string (a GC point), then reads a view of its units
//! (`Cx::json_units`); the view ends before a new string is made (the gc-lint rule). A Latin-1
//! name of at most 64 chars gets its lower case in a buffer on the Rust stack. No JS runs here:
//! `n.setPair` and `n.copyList` define their elements, so a setter that user code put on
//! `Array.prototype` is not called.

use std::borrow::Cow;

use ep9_vm::{Args, Cx, JsObject, JsResult, JsStr, JsString, Local};

/// The class of a header name.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum NameClass {
    /// A token with no upper-case letter: the name as it is.
    Normal,
    /// A token with an upper-case letter: its lower-case form is the name.
    Lower,
    /// Empty, or a unit that is not a token char.
    Bad,
    /// The index of the first unit above 0xFF.
    Wide(usize),
}

/// The class of a header value.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ValueClass {
    /// No HTTP whitespace at either end, and no NUL, LF or CR: the value as it is.
    Normal,
    /// The value is the units `start..end` (HTTP whitespace at an end), with no NUL, LF or CR.
    Trim(usize, usize),
    /// NUL, LF or CR inside the trimmed value.
    Bad,
    /// The index of the first unit above 0xFF.
    Wide(usize),
}

/// Whether `c` is a token char (RFC 9110 section 5.6.2): `!#$%&'*+-.^_`|~`, digits, letters.
const fn is_token_byte(c: u8) -> bool {
    matches!(
        c,
        0x21 | 0x23..=0x27 | 0x2A | 0x2B | 0x2D | 0x2E | 0x30..=0x39 | 0x41..=0x5A | 0x5E..=0x7A
            | 0x7C
            | 0x7E
    )
}

/// For each byte: 0 when it is not a token char, else the byte in lower case (ASCII).
static TOKEN_LOWER: [u8; 256] = {
    let mut table = [0; 256];
    let mut rest: &mut [u8] = &mut table;
    let mut c = 0u8;
    while let Some((slot, tail)) = rest.split_first_mut() {
        if is_token_byte(c) {
            *slot = c.to_ascii_lowercase();
        }
        rest = tail;
        c = c.wrapping_add(1);
    }
    table
};

/// Whether `c` is HTTP whitespace (tab, LF, CR, space).
fn is_http_space(c: u32) -> bool {
    matches!(c, 0x09 | 0x0A | 0x0D | 0x20)
}

/// The value of the code unit `u`.
fn code<T: Into<u32>>(u: T) -> u32 {
    u.into()
}

/// The index of the first unit of `units` above 0xFF.
fn wide_at(units: &[u16]) -> Option<usize> {
    units.iter().position(|&u| u > 0xFF)
}

/// The class of the header name `units`.
pub(super) fn name_class<T: Copy + Into<u32>>(units: &[T]) -> NameClass {
    let mut bad = units.is_empty();
    let mut upper = false;
    for (i, &u) in units.iter().enumerate() {
        let c = code(u);
        let Some(&lower) = TOKEN_LOWER.get(c as usize) else {
            return NameClass::Wide(i);
        };
        bad |= lower == 0;
        upper |= u32::from(lower) != c;
    }
    if bad {
        NameClass::Bad
    } else if upper {
        NameClass::Lower
    } else {
        NameClass::Normal
    }
}

/// The class of the header value `units`.
pub(super) fn value_class<T: Copy + Into<u32>>(units: &[T]) -> ValueClass {
    if let Some(i) = units.iter().position(|&u| code(u) > 0xFF) {
        return ValueClass::Wide(i);
    }
    let start = units
        .iter()
        .position(|&u| !is_http_space(code(u)))
        .unwrap_or(units.len());
    let end = units
        .iter()
        .rposition(|&u| !is_http_space(code(u)))
        .map_or(start, |i| i + 1);
    let inner = units.get(start..end).unwrap_or_default();
    if inner.iter().any(|&u| matches!(code(u), 0x00 | 0x0A | 0x0D)) {
        return ValueClass::Bad;
    }
    if start == 0 && end == units.len() {
        ValueClass::Normal
    } else {
        ValueClass::Trim(start, end)
    }
}

/// The units `units` (all at most 0xFF) as Rust text, each unit as the char of its value;
/// lower case for ASCII letters when `lower`.
fn text_of<T: Copy + Into<u32>>(units: &[T], lower: bool) -> String {
    units
        .iter()
        .map(|&u| {
            let c = char::from_u32(code(u)).unwrap_or(char::REPLACEMENT_CHARACTER);
            if lower { c.to_ascii_lowercase() } else { c }
        })
        .collect::<String>()
}

/// What a host function gives: the input string, a new string from this text, or a number.
enum Out<'t> {
    Same,
    New(Cow<'t, str>),
    Number(f64),
}

/// The string argument 0, or a `TypeError` (lib/fetch.js passes strings only).
fn string_arg<'s>(cx: &mut Cx<'s>, args: &Args<'s>, what: &str) -> JsResult<Local<'s, JsString>> {
    match args.get(0).as_string() {
        Some(s) => Ok(s),
        None => Err(cx.throw_type_error(&format!("ep9_rt: n.{what} needs a string"))),
    }
}

/// The normal form of a header name or value, or the number that the lib gets in its place.
enum Normal<'s> {
    Text(Local<'s, JsString>),
    Number(f64),
}

impl<'s> Normal<'s> {
    /// The value of `n.headerName` and `n.headerValue`.
    fn value(self) -> Local<'s> {
        match self {
            Normal::Text(s) => s.into(),
            Normal::Number(n) => Local::number(n),
        }
    }
}

/// The form `out` of the input `s`.
fn give<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>, out: Out<'_>) -> JsResult<Normal<'s>> {
    Ok(match out {
        Out::Same => Normal::Text(s),
        Out::New(text) => Normal::Text(cx.new_string(&text)?),
        Out::Number(n) => Normal::Number(n),
    })
}

/// The form of the name `units` of the class `class`.
fn name_out<T: Copy + Into<u32>>(units: &[T], class: NameClass) -> Out<'static> {
    match class {
        NameClass::Normal => Out::Same,
        NameClass::Lower => Out::New(text_of(units, true).into()),
        NameClass::Bad => Out::Number(-1.0),
        NameClass::Wide(i) => Out::Number(i as f64),
    }
}

fn value_out<T: Copy + Into<u32>>(units: &[T]) -> Out<'static> {
    match value_class(units) {
        ValueClass::Normal => Out::Same,
        ValueClass::Trim(start, end) => {
            Out::New(text_of(units.get(start..end).unwrap_or_default(), false).into())
        }
        ValueClass::Bad => Out::Number(-1.0),
        ValueClass::Wide(i) => Out::Number(i as f64),
    }
}

/// The normal form of the header name `s`.
fn normal_name<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<Normal<'s>> {
    let flat = cx.flatten(s)?;
    let mut few = [0u8; 64];
    // The view ends here: no allocation while it lives (a name over 64 chars makes a String).
    let out = match cx.json_units(flat) {
        JsStr::Latin1(b) => match (name_class(b), few.get_mut(..b.len())) {
            (NameClass::Lower, Some(buf)) => {
                buf.copy_from_slice(b);
                buf.make_ascii_lowercase();
                // Token chars are ASCII.
                Out::New(std::str::from_utf8(buf).unwrap_or_default().into())
            }
            (class, _) => name_out(b, class),
        },
        JsStr::Utf16(u) => name_out(u, name_class(u)),
    };
    give(cx, s, out)
}

/// The normal form of the header value `s`.
fn normal_value<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<Normal<'s>> {
    let flat = cx.flatten(s)?;
    // The view ends here: no allocation while it lives.
    let out = match cx.json_units(flat) {
        JsStr::Latin1(b) => value_out(b),
        JsStr::Utf16(u) => value_out(u),
    };
    give(cx, s, out)
}

/// `n.headerName(s)`.
pub(super) fn host_header_name<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = string_arg(cx, &args, "headerName")?;
    Ok(normal_name(cx, s)?.value())
}

/// `n.headerValue(s)`.
pub(super) fn host_header_value<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = string_arg(cx, &args, "headerValue")?;
    Ok(normal_value(cx, s)?.value())
}

/// `n.wideAt(s)`: the index of the first unit above 0xFF (webidl's ByteString step), or -1.
pub(super) fn host_wide_at<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = string_arg(cx, &args, "wideAt")?;
    let flat = cx.flatten(s)?;
    // The view ends here: no allocation while it lives.
    let at = match cx.json_units(flat) {
        JsStr::Latin1(_) => None,
        JsStr::Utf16(u) => wide_at(u),
    };
    Ok(Local::number(at.map_or(-1.0, |i| i as f64)))
}

/// `n.isToken(s)`: whether `s` is a token (undici's `isValidHTTPToken`, for a method name).
pub(super) fn host_is_token<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = string_arg(cx, &args, "isToken")?;
    let flat = cx.flatten(s)?;
    // The view ends here: no allocation while it lives.
    let class = match cx.json_units(flat) {
        JsStr::Latin1(b) => name_class(b),
        JsStr::Utf16(u) => name_class(u),
    };
    Ok(Local::boolean(matches!(
        class,
        NameClass::Normal | NameClass::Lower
    )))
}

/// The most elements of a list that [`find`] reads (128 pairs): they all go to the VM stack.
const MAX_LIST: f64 = 256.0;

/// The length `v` of a flat list of pairs: an even whole number of at most [`MAX_LIST`], else
/// `None`.
fn list_length(v: Local<'_>) -> Option<u64> {
    let n = v.as_number()?;
    ((0.0..=MAX_LIST).contains(&n) && n % 2.0 == 0.0).then_some(n as u64)
}

/// `n.setPair(list, length, name, value)`: the steps of `Headers.set` on the flat list `list` of
/// `length` elements, for the common case. True: done. False: nothing was changed, and the lib
/// must run its own steps (a name or value that is not valid, a name that is in the list more
/// than once, a list over [`MAX_LIST`], or an argument of another type).
pub(super) fn host_set_pair<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (Some(list), Some(len), Some(name), Some(value)) = (
        args.get(0).as_object(),
        list_length(args.get(1)),
        args.get(2).as_string(),
        args.get(3).as_string(),
    ) else {
        return Ok(Local::boolean(false));
    };
    let Normal::Text(name) = normal_name(cx, name)? else {
        return Ok(Local::boolean(false));
    };
    let Normal::Text(value) = normal_value(cx, value)? else {
        return Ok(Local::boolean(false));
    };
    set_normal(cx, list, len, name, value).map(Local::boolean)
}

/// `n.findPair(list, length, name)`: the index of the only pair of `name` in the flat list
/// `list` of `length` elements, -1 when there is none, or -2 when the lib must run its own steps
/// (a name that is not valid, a name that is in the list more than once, a list over
/// [`MAX_LIST`], or an argument of another type). Changes nothing.
pub(super) fn host_find_pair<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let no = Local::number(-2.0);
    let (Some(list), Some(len), Some(name)) = (
        args.get(0).as_object(),
        list_length(args.get(1)),
        args.get(2).as_string(),
    ) else {
        return Ok(no);
    };
    let Normal::Text(name) = normal_name(cx, name)? else {
        return Ok(no);
    };
    Ok(match find(cx, list, len, name)? {
        Find::At(i) => Local::number(i as f64),
        Find::Absent => Local::number(-1.0),
        Find::No => no,
    })
}

/// The write of [`host_set_pair`] for a normal name and value.
fn set_normal<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsObject>,
    len: u64,
    name: Local<'s, JsString>,
    value: Local<'s, JsString>,
) -> JsResult<bool> {
    match find(cx, list, len, name)? {
        Find::At(i) => cx.create_data_property_index_or_throw(list, i + 1, value)?,
        Find::Absent => {
            cx.create_data_property_index_or_throw(list, len, name)?;
            cx.create_data_property_index_or_throw(list, len + 1, value)?;
        }
        Find::No => return Ok(false),
    }
    Ok(true)
}

/// Where a name is in a flat list.
enum Find {
    /// The index of the only pair of the name.
    At(u64),
    /// No pair has the name.
    Absent,
    /// No answer, and the lib must run its own steps: the name 2 times, a name that is no
    /// string, an object that is no Array, or a length that is not the real one.
    No,
}

/// The place of the normal name `name` in the flat list `list` of `len` elements
/// ([`list_length`]). Changes nothing. The elements are on the VM stack only until this returns.
fn find<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsObject>,
    len: u64,
    name: Local<'s, JsString>,
) -> JsResult<Find> {
    let Some(list) = list.as_array() else {
        return Ok(Find::No);
    };
    let items = cx.create_list_from_array_like(list)?;
    if items.len() as u64 != len {
        return Ok(Find::No);
    }
    let name_len = cx.string_len(name);
    let mut hit = Find::Absent;
    for i in (0..items.len()).step_by(2) {
        let Some(other) = items.get(i).as_string() else {
            return Ok(Find::No);
        };
        if cx.string_len(other) == name_len && cx.is_strictly_equal(other, name) {
            if !matches!(hit, Find::Absent) {
                return Ok(Find::No);
            }
            hit = Find::At(i as u64);
        }
    }
    Ok(hit)
}

/// The most elements of a list that `n.copyList` copies (32 pairs): they go to the Rust stack.
const MAX_COPY: usize = 64;

/// `n.copyList(list, length)`: a new array with the elements of the flat list `list` of `length`
/// elements, or 0 when the lib must run its own steps (a list over [`MAX_COPY`], an empty value,
/// an element that is no string, or a length that is not the real one). Changes nothing.
pub(super) fn host_copy_list<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let no = Local::number(0.0);
    let (Some(list), Some(len)) = (args.get(0).as_array(), list_length(args.get(1))) else {
        return Ok(no);
    };
    let mut few = [Local::undefined(); MAX_COPY];
    let Some(copy) = few.get_mut(..len as usize) else {
        return Ok(no);
    };
    let items = cx.create_list_from_array_like(list)?;
    if items.len() != copy.len() {
        return Ok(no);
    }
    for (i, slot) in copy.iter_mut().enumerate() {
        let v = items.get(i);
        match v.as_string() {
            Some(s) if i % 2 == 0 || cx.string_len(s) != 0 => *slot = v,
            _ => return Ok(no),
        }
    }
    Ok(cx.create_array_from_list(copy)?.into())
}

/// The index of the first lone surrogate of `units`.
fn lone_surrogate(units: &[u16]) -> Option<usize> {
    let mut i = 0;
    while let Some(&u) = units.get(i) {
        match u {
            0xD800..=0xDBFF if matches!(units.get(i + 1), Some(0xDC00..=0xDFFF)) => i += 2,
            0xD800..=0xDFFF => return Some(i),
            _ => i += 1,
        }
    }
    None
}

/// `n.wellFormed(s)`: `String.prototype.toWellFormed`, with `s` itself when it is well-formed.
pub(super) fn host_well_formed<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = string_arg(cx, &args, "wellFormed")?;
    let flat = cx.flatten(s)?;
    // The view ends here: no allocation while it lives.
    let fixed = match cx.json_units(flat) {
        JsStr::Utf16(u) if lone_surrogate(u).is_some() => {
            let mut out: Vec<u16> = Vec::with_capacity(u.len());
            let mut buf = [0u16; 2];
            for c in char::decode_utf16(u.iter().copied()) {
                let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
                out.extend_from_slice(c.encode_utf16(&mut buf));
            }
            Some(out)
        }
        JsStr::Latin1(_) | JsStr::Utf16(_) => None,
    };
    match fixed {
        Some(units) => Ok(cx.new_string_utf16(&units)?.into()),
        None => Ok(s.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::{NameClass, ValueClass, name_class, text_of, value_class};

    /// The token chars of RFC 9110 (undici's `tokenRegExp`).
    const TOKEN: &[u8] =
        b"!#$%&'*+-.^_`|~0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

    #[test]
    fn every_byte_at_each_place_of_a_name() {
        for b in 0u8..=255 {
            let token = TOKEN.contains(&b);
            for at in 0..3 {
                let mut name: Vec<u8> = b"abc".to_vec();
                if let Some(slot) = name.get_mut(at) {
                    *slot = b;
                }
                let want = if !token {
                    NameClass::Bad
                } else if b.is_ascii_uppercase() {
                    NameClass::Lower
                } else {
                    NameClass::Normal
                };
                assert_eq!(name_class(&name), want, "byte {b:#04x} at {at}");
                let wide: Vec<u16> = name.iter().map(|&x| u16::from(x)).collect::<Vec<u16>>();
                assert_eq!(name_class(&wide), want, "unit {b:#04x} at {at}");
            }
        }
    }

    #[test]
    fn names_of_note() {
        assert_eq!(name_class::<u8>(b""), NameClass::Bad);
        assert_eq!(name_class::<u8>(b"content-type"), NameClass::Normal);
        assert_eq!(name_class::<u8>(b"Content-Type"), NameClass::Lower);
        assert_eq!(name_class::<u8>(b"a b"), NameClass::Bad);
        assert_eq!(name_class::<u8>(b"a\xe9"), NameClass::Bad);
        // The ByteString step comes first: a wide unit after a bad one gives its index.
        let units: Vec<u16> = vec![0x20, 0x61, 0x100, 0x62];
        assert_eq!(name_class(&units), NameClass::Wide(2));
        let units: Vec<u16> = vec![0x61, 0xFFFF];
        assert_eq!(name_class(&units), NameClass::Wide(1));
        assert_eq!(text_of::<u8>(b"X-Id", true), "x-id");
    }

    #[test]
    fn every_byte_at_each_place_of_a_value() {
        for b in 0u8..=255 {
            for at in 0..3 {
                let mut value: Vec<u8> = b"abc".to_vec();
                if let Some(slot) = value.get_mut(at) {
                    *slot = b;
                }
                let space = matches!(b, 0x09 | 0x0A | 0x0D | 0x20);
                let want = match (at, space, b) {
                    (0, true, _) => ValueClass::Trim(1, 3),
                    (2, true, _) => ValueClass::Trim(0, 2),
                    (1, _, 0x00 | 0x0A | 0x0D) => ValueClass::Bad,
                    (_, _, 0x00) => ValueClass::Bad,
                    _ => ValueClass::Normal,
                };
                assert_eq!(value_class(&value), want, "byte {b:#04x} at {at}");
            }
        }
    }

    #[test]
    fn values_of_note() {
        assert_eq!(value_class::<u8>(b""), ValueClass::Normal);
        assert_eq!(value_class::<u8>(b" \t\r\n"), ValueClass::Trim(4, 4));
        assert_eq!(value_class::<u8>(b"\t x \r\n"), ValueClass::Trim(2, 3));
        assert_eq!(value_class::<u8>(b"x\0y"), ValueClass::Bad);
        assert_eq!(value_class::<u8>(b" x\ny "), ValueClass::Bad);
        assert_eq!(value_class::<u8>(b"a b"), ValueClass::Normal);
        assert_eq!(value_class::<u8>(b"\xe9"), ValueClass::Normal);
        let units: Vec<u16> = vec![0x20, 0x0A, 0x100];
        assert_eq!(value_class(&units), ValueClass::Wide(2));
        assert_eq!(text_of::<u8>(b"\xe9", false), "\u{e9}");
    }
}
