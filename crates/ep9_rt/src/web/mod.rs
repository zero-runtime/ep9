//! The web globals of map M4 W7 that `ep9_rt` makes at the bootstrap. Piece P1 ENC:
//! `TextEncoder` and `TextDecoder` (UTF-8, UTF-16LE, UTF-16BE; the full WHATWG label table).
//! Piece P4a USP and research 38 phases U4 and U4b: `URLSearchParams` and `URL` (`url.rs`:
//! lib/url.js, a port of the URL part of node's lib/internal/url.js, MIT, on host functions over
//! the `ep9_url` crate; the record `K.mods["ep9:url"]`; data properties as node's), and the
//! body of `node:url` (its WHATWG part). Research 38 phase U6c: `URLPattern` (`url_pattern.rs`:
//! lib/url_pattern.js on host functions over the URLPattern of `ep9_url`, ep9's RegExp engine as
//! its regex provider; a port of node's src/node_url_pattern.cc, MIT).
//!
//! ```text
//!  bootstrap (globals.rs) ─► install ─► encoding::make: lib/encoding.js (a port of node's
//!      lib/internal/encoding.js, MIT) on the host functions of encoding.rs ─► the record
//!      K.mods["ep9:encoding"] = { TextEncoder, TextDecoder, getEncodingFromLabel }
//!    ─► globalThis.TextEncoder, .TextDecoder: data properties (writable, not enumerable,
//!       configurable), as node's (owner call OC-W6: no lazy accessor)
//!    ─► url::install: lib/url.js called with n (url.rs: parse, canParseMethod, update,
//!       pathToFileURL, domainToASCII, domainToUnicode, getOrigin over ep9_url, and 3
//!       builtins of node/) ─► K.mods["ep9:url"] = { URL, URLSearchParams, isURL,
//!       isURLSearchParams, the 5 functions of node:url, getURLOrigin }
//!    ─► globalThis.URL, .URLSearchParams: data properties, as above
//!    ─► url_pattern::install: lib/url_pattern.js called with n (url_pattern.rs: make, exec,
//!       test, get, free; the patterns in a slab of the runtime, Shared::patterns)
//!       ─► K.mods["ep9:url"].URLPattern and .isURLPattern, globalThis.URLPattern (a data
//!          property, as above)
//!    ─► base64::install: globalThis.atob, .btoa (R40 W2-2): host functions, data properties
//!       (writable, enumerable, configurable), as node's
//!    ─► performance::install: globalThis.performance (R40 W2-2): node's accessor (enumerable,
//!       configurable; it stays an accessor after a write); the object at the first read,
//!       kept in K.mods["ep9:performance"] = { v }
//!    ─► fetch::install: globalThis.Headers, .Request, .Response (R40 W2-1): lazy globals (the
//!       EventTarget form); the first read of one runs lib/fetch.js (own code; undici 7.30.1
//!       texts and steps, MIT) ─► K.mods["ep9:fetch"] = { Headers, Request, Response }, then
//!       node's data property
//!    ─► crate::serve::install: globalThis.Ep9 (R40 W4-4): a lazy global in the same form
//!       (lib/serve.js; its host functions are in src/serve.rs)
//!  require("node:url") (first use) ─► url::make_node_url: a new object, the older part too
//!  base64.rs     the forgiving-base64 codec of node's atob and btoa (plain Rust) and the 2
//!                host functions
//!  performance.rs  the performance accessor, its object and now()
//!  fetch/        the fetch classes: mod.rs (the record, the lazy globals), headers.rs (the
//!                header checks), request.rs (the URL of a Request), tests.rs
//!  codec.rs      the UTF-8 and UTF-16 steps of the Encoding Standard (plain Rust, std only)
//!  encoding.rs   the label table, the byte moves between JS buffers and the codecs
//!  url.rs        the host functions of lib/url.js, its string boundary, the brand check of
//!                the structuredClone refusal (is_uncloneable), the node:url object
//!  url_params.rs  the parser, the serializer, the record and sequence forms and the methods
//!                (url_params/methods.rs) of URLSearchParams
//!  url_pattern.rs  the host functions of lib/url_pattern.js, the regex provider over
//!                Cx::regexp_create and Cx::regexp_exec, the slab of patterns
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
pub(crate) use fetch::{
    ListBuilder, RECORD as FETCH_RECORD, ServeParts, define_lazy, make as make_fetch,
    request_state, serve_parts, slot, slots, take_response,
};
pub(crate) use performance::object as performance_object;
pub(crate) use url::{BrandChecks, NODE_URL, is_uncloneable, make_node_url, utf8_of};
pub(crate) use url_pattern::Patterns;

use ep9_vm::{Cx, JsObject, JsResult, Local, PropertyDescriptor};

use crate::keep;

/// The JS files that [`install`] runs, in its order: every start of a runtime needs them.
pub(crate) static START_SOURCES: [&str; 3] = [encoding::SOURCE, url::SOURCE, url_pattern::SOURCE];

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
    url::install(cx, k)?;
    url_pattern::install(cx, k)?;
    // R40 W2-2: atob and btoa (data properties), performance (node's replaceable accessor).
    base64::install(cx, k)?;
    performance::install(cx, k)?;
    // R40 W2-1: the lazy globals Headers, Request and Response (lib/fetch.js runs at the first
    // read of one of them).
    fetch::install(cx, k)?;
    // R40 W4-4: the lazy global Ep9 (web/lib/serve.js runs at its first read).
    crate::serve::install(cx, k)
}
