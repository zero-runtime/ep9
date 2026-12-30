//! The conversions and the error texts of the fetch classes, after undici 7.30.1 as bundled in node
//! v24.22.1 (lib/web/webidl/index.js, MIT; THIRD-PARTY-LICENSE, "undici").
//!
//! ```text
//!  a value of the program ─► byte_string   ByteString: no unit above 0xFF
//!                         ─► dom_string    DOMString
//!                         ─► usv_string    USVString: U+FFFD for each lone surrogate
//!                         ─► enum_option   a DOMString of a fixed list
//!                         ─► unsigned_short
//!  a wrong value ─► a TypeError "<prefix>: <place> ...". A dictionary has no prefix and no name in
//!                   undici, so its texts start with "undefined: undefined.<key>"
//! ```
//!
//! A text with parts of the program is made of code units ([`Message`]): a lone surrogate stays.

use ep9_vm::{Cx, ErrorKind, IntrinsicId, JsKey, JsResult, JsStr, JsString, Local, Throw};

use super::headers::{well_formed, wide_at};
use super::list::is_text;
use crate::node::buffer::MAX_STRING;

/// The prefix, and the start of the names, of the texts of a dictionary.
pub(super) const NONE: &str = "undefined";

/// The text of an error, in parts.
pub(super) struct Message(Vec<u16>);

impl Message {
    /// `<header>: `, as `webidl.errors.exception`.
    pub(super) fn new(header: &str) -> Message {
        let mut m = Message::plain(header);
        m.text(": ");
        m
    }

    /// A text with no header.
    pub(super) fn plain(text: &str) -> Message {
        let units: Vec<u16> = Vec::new();
        let mut m = Message(units);
        m.text(text);
        m
    }

    pub(super) fn text(&mut self, text: &str) {
        self.0.extend(text.encode_utf16());
    }

    pub(super) fn string<'s>(&mut self, cx: &mut Cx<'s>, s: Local<'s, JsString>) -> JsResult<()> {
        let len = cx.string_len(s);
        if len > MAX_STRING - self.0.len().min(MAX_STRING) {
            return Err(too_long(cx));
        }
        let flat = cx.flatten(s)?;
        cx.push_code_units(flat, 0, len, &mut self.0);
        Ok(())
    }

    /// `webidl.util.Stringify(v)`, for a value that is no object.
    pub(super) fn stringified<'s>(&mut self, cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<()> {
        if let Some(symbol) = v.as_symbol() {
            self.text("Symbol(");
            match cx.symbol_description(symbol).as_string() {
                Some(text) => self.string(cx, text)?,
                None => self.text("undefined"),
            }
            self.text(")");
            return Ok(());
        }
        let around = if v.is_string() { "\"" } else { "" };
        self.text(around);
        let text = cx.to_string(v)?;
        self.string(cx, text)?;
        self.text(if cx.is_bigint(v) { "n" } else { around });
        Ok(())
    }

    /// The TypeError with this text, or the RangeError of a text that no string can hold.
    #[cold]
    pub(super) fn throw(self, cx: &mut Cx<'_>) -> Throw {
        if self.0.len() > MAX_STRING {
            return too_long(cx);
        }
        if let Ok(text) = String::from_utf16(&self.0) {
            return cx.throw_type_error(&text);
        }
        // A lone surrogate. (An error that is made as an object has no line for the class whose
        // constructor runs: `Cx::new_error_object`.)
        let text = match cx.new_string_utf16(&self.0) {
            Ok(text) => text,
            Err(t) => return t,
        };
        let proto = cx.intrinsic(IntrinsicId::TypeErrorPrototype);
        let e = cx.new_error_object(proto, Some(text));
        cx.throw(e)
    }
}

/// The error of a template literal whose text is above the longest string.
#[cold]
fn too_long(cx: &mut Cx<'_>) -> Throw {
    cx.throw_range_error("Invalid string length")
}

/// A TypeError "`header`: `text`".
#[cold]
pub(super) fn exception(cx: &mut Cx<'_>, header: &str, text: &str) -> Throw {
    let mut m = Message::new(header);
    m.text(text);
    m.throw(cx)
}

/// A TypeError "`before``s``after`".
#[cold]
pub(super) fn type_error_with<'s>(
    cx: &mut Cx<'s>,
    before: &str,
    s: Local<'s, JsString>,
    after: &str,
) -> Throw {
    let mut m = Message::plain(before);
    if let Err(t) = m.string(cx, s) {
        return t;
    }
    m.text(after);
    m.throw(cx)
}

/// An error that a program can tell by its `code`: `err.code = code` of node's JS.
#[cold]
pub(super) fn coded(cx: &mut Cx<'_>, text: &str, code: &str) -> Throw {
    fn steps<'s>(cx: &mut Cx<'s>, text: &str, code: &str) -> JsResult<Local<'s>> {
        let t = cx.throw_type_error(text);
        let e = cx.catch_exception(t)?;
        if let Some(o) = e.as_object() {
            let code = cx.new_string(code)?;
            cx.set(o, "code", code, true)?;
        }
        Ok(e)
    }
    match steps(cx, text, code) {
        Ok(e) => cx.throw(e),
        Err(t) => t,
    }
}

/// `webidl.brandCheck`: node's TypeError for a wrong receiver.
#[cold]
pub(super) fn illegal_invocation(cx: &mut Cx<'_>) -> Throw {
    coded(cx, "Illegal invocation", "ERR_INVALID_THIS")
}

/// The TypeError of a part that this runtime does not have.
#[cold]
pub(super) fn not_in_mvp(cx: &mut Cx<'_>, what: &str) -> Throw {
    cx.throw_type_error(&format!("ep9_rt: {what} is not in the MVP"))
}

/// `webidl.argumentLengthCheck`
#[inline(always)]
pub(super) fn check_arguments(
    cx: &mut Cx<'_>,
    len: usize,
    min: usize,
    header: &str,
) -> JsResult<()> {
    if len >= min {
        return Ok(());
    }
    Err(too_few(cx, len, min, header))
}

#[cold]
fn too_few(cx: &mut Cx<'_>, len: usize, min: usize, header: &str) -> Throw {
    let s = if min == 1 { "" } else { "s" };
    let only = if len == 0 { "" } else { " only" };
    exception(
        cx,
        header,
        &format!("{min} argument{s} required, but{only} {len} found."),
    )
}

/// The place of a value in the text of its error: `<argument>`, then the way down from there.
#[derive(Clone, Copy)]
pub(super) struct ArgPlace<'a, 's> {
    pub(super) prefix: &'a str,
    pub(super) argument: &'a str,
    pub(super) at: Within<'s>,
}

#[derive(Clone, Copy)]
pub(super) enum Within<'s> {
    Whole,
    /// `init[2]`
    Item(usize),
    /// `init[2][0]`
    Part(usize, usize),
    /// `Key Symbol(a) in init`
    Key(Local<'s, JsKey>),
    /// `init["a"]`
    Of(Local<'s, JsKey>),
}

impl<'a, 's> ArgPlace<'a, 's> {
    pub(super) fn new(prefix: &'a str, argument: &'a str) -> ArgPlace<'a, 's> {
        let at = Within::Whole;
        ArgPlace {
            prefix,
            argument,
            at,
        }
    }

    pub(super) fn at(self, at: Within<'s>) -> ArgPlace<'a, 's> {
        ArgPlace { at, ..self }
    }

    /// The TypeError "`prefix`: `place``after`"; `v` stands between, in ` (..)`, when there is one.
    #[cold]
    pub(super) fn error(&self, cx: &mut Cx<'s>, v: Option<Local<'s>>, after: &str) -> Throw {
        let steps = |cx: &mut Cx<'s>| -> JsResult<Message> {
            let mut m = Message::new(self.prefix);
            match self.at {
                Within::Whole => m.text(self.argument),
                Within::Item(i) => m.text(&format!("{}[{i}]", self.argument)),
                Within::Part(i, j) => m.text(&format!("{}[{i}][{j}]", self.argument)),
                Within::Key(key) => {
                    m.text("Key ");
                    m.stringified(cx, key.value())?;
                    m.text(" in ");
                    m.text(self.argument);
                }
                Within::Of(key) => {
                    m.text(self.argument);
                    m.text("[");
                    m.stringified(cx, key.value())?;
                    m.text("]");
                }
            }
            if let Some(v) = v {
                m.text(" (");
                m.stringified(cx, v)?;
                m.text(")");
            }
            m.text(after);
            Ok(m)
        };
        match steps(cx) {
            Ok(m) => m.throw(cx),
            Err(t) => t,
        }
    }
}

/// ToString of `v` for a string type: a symbol has the error of its place. It runs code only for an
/// object.
#[inline]
fn string_of<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    place: ArgPlace<'_, 's>,
    to: &str,
) -> JsResult<Local<'s, JsString>> {
    if let Some(s) = v.as_string() {
        return Ok(s);
    }
    if v.is_symbol() {
        let after = format!(" is a symbol, which cannot be converted to a {to}.");
        return Err(place.error(cx, None, &after));
    }
    cx.to_string(v)
}

/// `webidl.converters.ByteString` without the check of the units.
#[inline]
pub(super) fn unchecked_byte_string<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    place: ArgPlace<'_, 's>,
) -> JsResult<Local<'s, JsString>> {
    string_of(cx, v, place, "ByteString")
}

/// The ByteString error of the unit at `i` of `s`.
#[cold]
pub(super) fn wide_error<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>, i: usize) -> Throw {
    let unit = match cx.flatten(s) {
        Ok(flat) => cx.code_unit_at(flat, i).unwrap_or_default(),
        Err(t) => return t,
    };
    cx.throw_type_error(&format!(
        "Cannot convert argument to a ByteString because the character at index {i} has a value of \
         {unit} which is greater than 255."
    ))
}

/// `webidl.converters.ByteString`
pub(super) fn byte_string<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    place: ArgPlace<'_, 's>,
) -> JsResult<Local<'s, JsString>> {
    let s = unchecked_byte_string(cx, v, place)?;
    let flat = cx.flatten(s)?;
    // The view ends here: no allocation while it lives.
    let wide = match cx.json_units(flat) {
        JsStr::Latin1(_) => None,
        JsStr::Utf16(u) => wide_at(u),
    };
    match wide {
        None => Ok(s),
        Some(i) => Err(wide_error(cx, s, i)),
    }
}

/// `webidl.converters.DOMString`
pub(super) fn dom_string<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    place: ArgPlace<'_, 's>,
) -> JsResult<Local<'s, JsString>> {
    string_of(cx, v, place, "DOMString")
}

/// `webidl.converters.USVString`
pub(super) fn usv_string<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s, JsString>> {
    let s = cx.to_string(v)?;
    well_formed(cx, s)
}

/// A DOMString that must be one of `list`.
pub(super) fn enum_option<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    argument: &str,
    list: &[&str],
) -> JsResult<Local<'s, JsString>> {
    let s = dom_string(cx, v, ArgPlace::new(NONE, argument))?;
    for text in list {
        if is_text(cx, s, text)? {
            return Ok(s);
        }
    }
    let after = format!(
        " is not an accepted type. Expected one of {}.",
        list.join(", ")
    );
    Err(type_error_with(cx, "undefined: ", s, &after))
}

/// The check of an init that is neither undefined nor null: it must be an object.
pub(super) fn check_dictionary<'s>(cx: &mut Cx<'s>, init: Local<'s>) -> JsResult<()> {
    if init.is_undefined_or_null() || init.is_object() {
        return Ok(());
    }
    let text = cx.to_string(init)?;
    let after = " to be one of: Null, Undefined, Object.";
    Err(type_error_with(cx, "undefined: Expected ", text, after))
}

/// `webidl.converters['unsigned short']` (no clamp, no range check): 0 to 65535, or the negative of
/// one, which is no status.
pub(super) fn unsigned_short<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<i32> {
    if let Some(n) = v.as_int32()
        && (0..=0xFFFF).contains(&n)
    {
        return Ok(n);
    }
    let v = cx.to_numeric(v)?;
    let x = match v.as_number() {
        Some(x) => x,
        None => cx.bigint_to_number(v),
    };
    if !x.is_finite() {
        return Ok(0);
    }
    // ToUint32 gives the integer part modulo 2^32, and 2^16 divides that.
    let low = (cx.to_uint32(Local::number(x.abs()))? & 0xFFFF) as i32;
    Ok(if x < 0.0 { -low } else { low })
}

/// `webidl.errors` of a status out of its range.
#[cold]
pub(super) fn bad_status(cx: &mut Cx<'_>) -> Throw {
    let text = "init[\"status\"] must be in the range of 200 to 599, inclusive.";
    cx.throw_error(ErrorKind::RangeError, text)
}
