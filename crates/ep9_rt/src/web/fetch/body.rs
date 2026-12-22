//! The body steps of `lib/fetch.js` that read a string or bytes (R40 W2-1): each does in one host
//! call what took a bound call per step (undici 7.30.1, node v24.22.1: `extractBody` and
//! `utf8DecodeBytes` of lib/web/fetch/body.js, `getCopyOfBytesHeldByBufferSource` of
//! lib/web/webidl).
//!
//! ```text
//!  n.textSource(s)          a string body   s[Symbol.asyncIterator] is read (it can run a getter)
//!                             truthy ─► undefined   (an async iterable: the lib throws)
//!                             else   ─► n.wellFormed(s): s itself, or a new string
//!  n.sourceText(src)        the text of a body source, a string or a Uint8Array
//!                             a string with no U+FEFF at the start and no lone surrogate ─► itself
//!                             else its UTF-8 bytes ─► the UTF-8 decoder (it drops a BOM), and
//!                             one more U+FEFF at the start is dropped, as undici
//!  n.bufferSource(v, copy)  an ArrayBuffer, or a TypedArray on one ─► true, or with `copy` a new
//!                             Uint8Array with its bytes
//!                           a DataView ─► undefined   (its getters can throw: the lib reads them)
//!                           any other value ─► null
//! ```
//!
//! Only `n.textSource` can run JS (the getter), before it looks at the units of the string.

use ep9_vm::{Args, Cx, JsResult, JsStr, Local, WellKnownSymbol};

use super::super::codec::{self, Encoding, Flags, State, Text};
use super::super::encoding::{buffer_source, new_array_buffer, uint8_array_on};
use super::headers::{lone_surrogate, string_arg, well_formed};

/// U+FEFF, the byte order mark.
const BOM: char = '\u{feff}';

/// `n.textSource(s)`.
pub(super) fn host_text_source<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = string_arg(cx, &args, "textSource")?;
    let key = cx.well_known_symbol(WellKnownSymbol::ASYNC_ITERATOR);
    let method = cx.get_v(s, key)?;
    if cx.to_boolean(method) {
        return Ok(Local::undefined());
    }
    Ok(well_formed(cx, s)?.into())
}

/// The bytes of a string that is not its own text, or nothing: it is.
fn bytes_of_units(units: JsStr<'_>) -> Option<Vec<u8>> {
    match units {
        JsStr::Utf16(u) if u.first() == Some(&0xFEFF) || lone_surrogate(u).is_some() => {
            Some(String::from_utf16_lossy(u).into_bytes())
        }
        JsStr::Latin1(_) | JsStr::Utf16(_) => None,
    }
}

/// `n.sourceText(src)`.
pub(super) fn host_source_text<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let src = args.get(0);
    let bytes = if let Some(s) = src.as_string() {
        let flat = cx.flatten(s)?;
        // The view ends here: no allocation of the heap while it lives.
        match bytes_of_units(cx.json_units(flat)) {
            Some(bytes) => bytes,
            None => return Ok(src),
        }
    } else {
        let Some((buffer, offset, len)) = buffer_source(cx, src)? else {
            return Err(cx.throw_type_error("ep9_rt: n.sourceText needs a string or bytes"));
        };
        let mut bytes = Vec::new();
        cx.read_buffer_bytes(buffer, offset, len, &mut bytes)?;
        bytes
    };
    let decoded = codec::decode(Encoding::Utf8, State::default(), bytes, Flags::default());
    // Not fatal, so there is a text.
    let Ok((Text::Utf8(text, skip), _)) = decoded else {
        return Err(cx.throw_type_error("ep9_rt: n.sourceText has no text"));
    };
    let text = text.get(skip..).unwrap_or_default();
    let text = text.strip_prefix(BOM).unwrap_or(text);
    Ok(cx.new_string(text)?.into())
}

/// `n.bufferSource(v, copy)`.
pub(super) fn host_buffer_source<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let v = args.get(0);
    if cx.is_data_view(v) {
        return Ok(Local::undefined());
    }
    let Some((buffer, offset, len)) = buffer_source(cx, v)? else {
        return Ok(Local::null());
    };
    if !cx.is_array_buffer(buffer) {
        return Ok(Local::null());
    }
    if !cx.to_boolean(args.get(1)) {
        return Ok(Local::boolean(true));
    }
    let to = new_array_buffer(cx, len)?;
    // A detached buffer has length 0 here.
    if len != 0 {
        cx.copy_buffer_bytes(to, 0, buffer, offset, len)?;
    }
    Ok(uint8_array_on(cx, to, len)?.into())
}
