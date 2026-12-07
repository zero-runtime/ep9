//! The web globals of map M4 W7 that `ep9_rt` makes at the bootstrap. Piece P1 ENC:
//! `TextEncoder` and `TextDecoder` (UTF-8, UTF-16LE, UTF-16BE; the full WHATWG label table).
//! Piece P4a USP: `URLSearchParams` (`url.rs`: lib/url.js, a port of the URLSearchParams part of
//! node's lib/internal/url.js, MIT; the record `K.mods["ep9:url"]`; a data property as node's).
//!
//! ```text
//!  bootstrap (globals.rs) ─► install ─► encoding::make: lib/encoding.js (a port of node's
//!      lib/internal/encoding.js, MIT) on the host functions of encoding.rs ─► the record
//!      K.mods["ep9:encoding"] = { TextEncoder, TextDecoder, getEncodingFromLabel }
//!    ─► globalThis.TextEncoder, .TextDecoder: data properties (writable, not enumerable,
//!       configurable), as node's (owner call OC-W6: no lazy accessor)
//!  codec.rs      the UTF-8 and UTF-16 steps of the Encoding Standard (plain Rust, std only)
//!  encoding.rs   the label table, the byte moves between JS buffers and the codecs
//! ```
//!
//! A label of another encoding of the table (a single-byte or a CJK one, `replacement`,
//! `x-user-defined`) throws node's `ERR_ENCODING_NOT_SUPPORTED` RangeError with the encoding's
//! name (map M4 W7 piece P1b adds the legacy encodings).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod codec;
mod encoding;
mod url;

use ep9_vm::{Cx, JsObject, JsResult, Local, PropertyDescriptor};

use crate::keep;

/// The globals of the record of `lib/encoding.js`.
const ENCODING_GLOBALS: [&str; 2] = ["TextEncoder", "TextDecoder"];

/// Makes the web globals of this module (the bootstrap: `globals.rs`).
pub(crate) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let record = encoding::make(cx, k)?;
    keep::mods_set(cx, k, encoding::RECORD, record)?;
    let Some(o) = record.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: lib/encoding.js gave no record"));
    };
    for name in ENCODING_GLOBALS {
        let v = cx.get(o, name)?;
        let g = cx.global();
        cx.define_property_or_throw(g, name, PropertyDescriptor::data(v, true, false, true))?;
    }
    url::install(cx, k)
}
