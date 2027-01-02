//! The web globals of map M4 W7 that `ep9_rt` makes at the bootstrap. Piece P1 ENC:
//! `TextEncoder` and `TextDecoder` (UTF-8, UTF-16LE, UTF-16BE; the full WHATWG label table).
//! Piece P4a USP and research 38 phases U4 and U4b: `URLSearchParams`, `URL` and the WHATWG part of
//! `node:url`, over the `ep9_url` crate. Phase U6c: `URLPattern`, over the one of `ep9_url` with ep9's
//! RegExp engine as its regex provider. These classes are tables of host functions
//! (`ep9_vm::HostTable`), a port of node's files (MIT): a start runs no JS file for them.
//!
//! ```text
//!  bootstrap (globals.rs) ─► install
//!    ─► encoding::make: globalThis.TextEncoder, .TextDecoder ─► K.mods["ep9:encoding"]
//!    ─► url::install: globalThis.URL, .URLSearchParams ─► K.mods["ep9:url"]
//!    ─► url_pattern::install: globalThis.URLPattern, also in K.mods["ep9:url"]
//!       each global is a data property (writable, not enumerable, configurable), as node's (owner
//!       call OC-W6: no lazy accessor)
//!    ─► base64::install: globalThis.atob, .btoa (R40 W2-2): host functions, data properties
//!       (writable, enumerable, configurable), as node's
//!    ─► performance::install: globalThis.performance (R40 W2-2): node's accessor (enumerable,
//!       configurable; it stays an accessor after a write); the object at the first read,
//!       kept in K.mods["ep9:performance"] = { v }
//!    ─► fetch::install: globalThis.Headers, .Request, .Response (R40 W2-1): lazy globals (the
//!       EventTarget form); the first read of one makes the classes (Rust, after undici 7.30.1,
//!       MIT) ─► K.mods["ep9:fetch"] = { Headers, Request, Response }, then node's data property
//!    ─► crate::serve::install: globalThis.Ep9 (R40 W4-4): a lazy global in the same form
//!       (src/serve/ep9.rs)
//!  require("node:url") (first use) ─► url::make_node_url: a new object, the older part too
//!  class_data.rs    the record that the functions of a host class share, and its private fields
//!  class_errors.rs  the errors of the host classes in node's form
//!  base64.rs     the forgiving-base64 codec of node's atob and btoa (plain Rust) and the 2
//!                host functions
//!  performance.rs  the performance accessor, its object and now()
//!  fetch/        the fetch classes in Rust: mod.rs has the map of its files
//!  codec.rs      the UTF-8 and UTF-16 steps of the Encoding Standard (plain Rust, std only)
//!  encoding.rs   the label table, the byte moves between JS buffers and the codecs
//!  encoding/class.rs  the classes TextEncoder and TextDecoder
//!  url.rs        the steps of node's src/node_url.cc, the string boundary, the refusal of
//!                structuredClone (is_uncloneable), the node:url object
//!  url/record.rs, url/class.rs, url/node_url.rs  the private fields, the class URL, the functions
//!                of node:url
//!  url_params.rs  the parser, the serializer, the record and sequence forms of URLSearchParams
//!  url_params/class.rs, url_params/steps.rs  the class and its iterators, node's slow steps
//!  url_pattern.rs  the steps of node's src/node_url_pattern.cc, the regex provider over
//!                Cx::regexp_create and Cx::regexp_exec, the slab of patterns
//!  url_pattern/class.rs  the class URLPattern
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

pub(crate) mod base64;
mod class_data;
mod class_errors;
mod codec;
mod encoding;
mod fetch;
mod performance;
mod url;
mod url_params;
mod url_pattern;

// The byte moves of the HTTP bridge (`src/serve.rs`).
pub(crate) use codec::encode_into_prefix;
pub(crate) use encoding::{RECORD as ENCODING, buffer_source, new_uint8_array};
#[cfg(test)]
pub(crate) use fetch::forged_response;
pub(crate) use fetch::{
    Lib as FetchLib, ListBuilder, RECORD as FETCH_RECORD, Take, Taken, define_lazy,
    is_uncloneable as is_fetch_uncloneable, lib as fetch_lib, make as make_fetch, serve_request,
    slots, take_response,
};
pub(crate) use performance::define_now;
pub(crate) use url::{
    Brands, NODE_URL, domain_to_ascii, is_uncloneable, is_url, make_node_url, utf8_of,
};
pub(crate) use url_pattern::Patterns;

use ep9_vm::{Cx, JsObject, JsResult, Local, PropertyDescriptor};

use crate::keep;

/// The globals of the record of `encoding.rs`.
const ENCODING_GLOBALS: [&str; 2] = ["TextEncoder", "TextDecoder"];

/// Makes the web globals of this module (the bootstrap: `globals.rs`).
pub(crate) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let record = encoding::make(cx)?;
    keep::mods_set(cx, k, encoding::RECORD, record)?;
    let Some(o) = record.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: no record of the encoding classes"));
    };
    for name in ENCODING_GLOBALS {
        let v = cx.get(o, name)?;
        let g = cx.global();
        cx.define_property_or_throw(g, name, PropertyDescriptor::data(v, true, false, true))?;
    }
    let [url, params] = url::install(cx, k)?;
    let pattern = url_pattern::install(cx, k)?;
    url::keep_brands(cx, [url, params, pattern])?;
    // R40 W2-2: atob and btoa (data properties), performance (node's replaceable accessor).
    base64::install(cx, k)?;
    performance::install(cx, k)?;
    // R40 W2-1: the lazy globals Headers, Request and Response (their classes are made at the first
    // read of one of them).
    fetch::install(cx, k)?;
    // R40 W4-4: the lazy global Ep9 (its object is made at its first read).
    crate::serve::install(cx, k)
}
