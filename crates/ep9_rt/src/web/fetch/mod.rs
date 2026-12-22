//! The fetch classes (R40 W2-1): `lib/fetch.js` (own code; the error texts, the init read order
//! and the conversion steps of undici 7.30.1 as bundled in node v24.22.1, MIT) on a few host
//! functions. The classes are lazy globals in the form of the EventTarget globals
//! (`node/event_target.rs`): no JS compile at the bootstrap.
//!
//! ```text
//!  bootstrap ─► install: globalThis.Headers, .Request, .Response: accessors (not enumerable,
//!               configurable)
//!  first read of one of them ─► global_value ─► node::get(K, "ep9:fetch") ─► make:
//!      run lib/fetch.js with n ─► K.mods["ep9:fetch"] = { Headers, Request, Response,
//!      serveRequest, takeResponse }  (the last 2 are for Ep9.serve: src/serve.rs)
//!      ─► the global becomes node's data property (writable, not enumerable, configurable)
//!  a write first ─► set_lazy: the data property with the written value (the lib may never run)
//!
//!  n.headerName, n.headerValue, n.isToken   headers.rs (the checks of a header name, a value,
//!                                           a method name)
//!  n.wideAt                                 headers.rs (the ByteString step of a string)
//!  n.headersMethods, n.copyList             headers.rs (builtin Headers.prototype methods with
//!                                           direct index scans and CoW detach; dense list copy)
//!  n.wellFormed                             headers.rs (the USVString step of a string)
//!  n.headerRecord, n.sortedList             list.rs (a header list from a plain record, and the
//!                                           sort-and-combine view of a list)
//!  n.requestUrl                             request.rs (the URL of a Request, over ep9_url)
//!  n.textSource, n.sourceText,              body.rs (a string body, the text of a body, the
//!  n.bufferSource                           bytes of a BufferSource)
//!  n.encode                                 encoding.rs (the UTF-8 bytes of a string)
//!  n.requestHeaders                         src/serve.rs (the header list of a request of
//!                                           Ep9.serve; R40 W4-4)
//!  n.isURLSearchParams                      the brand check of the record of lib/url.js (a
//!                                           URLSearchParams body), read from K.mods["ep9:url"]
//! ```
//!
//! The state of each object is in JS (a private field); Rust keeps no JS value (H40 rule 3).
//! Every read of `K.mods` checks its value: a broken entry is a `TypeError` (H40 rule 9).

mod body;
mod headers;
mod list;
mod request;
#[cfg(test)]
mod tests;

use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local, PropertyDescriptor};

pub(super) use self::headers::well_formed;
pub(crate) use self::list::ListBuilder;
use crate::keep;
use crate::node::{global_value, object_of, run_lib, set_lazy};

/// The key of the record of `lib/fetch.js` in `K.mods` (not a module id).
pub(crate) const RECORD: &str = "ep9:fetch";

/// The host functions of `lib/fetch.js`: name, `length`, function.
const TABLE: [(&str, u32, HostFn); 15] = [
    ("headerName", 1, headers::host_header_name),
    ("headerValue", 1, headers::host_header_value),
    ("wideAt", 1, headers::host_wide_at),
    ("isToken", 1, headers::host_is_token),
    ("wellFormed", 1, headers::host_well_formed),
    ("headersMethods", 1, headers::host_headers_methods),
    ("copyList", 1, headers::host_copy_list),
    ("headerRecord", 2, list::host_header_record),
    ("sortedList", 1, list::host_sorted_list),
    ("requestUrl", 2, request::host_request_url),
    ("textSource", 1, body::host_text_source),
    ("sourceText", 1, body::host_source_text),
    ("bufferSource", 2, body::host_buffer_source),
    ("encode", 1, super::encoding::host_encode),
    ("requestHeaders", 1, crate::serve::host_request_headers),
];

/// Runs `lib/fetch.js` with its host functions and gives its record (`node/mod.rs` keeps it in
/// `K.mods["ep9:fetch"]`).
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let n = object_of(cx, &TABLE, k.into())?;
    // The brand check of a URLSearchParams body: the record of lib/url.js, read from K (user
    // code can write it, so a broken entry is a TypeError).
    let url_record = keep::mods_get(cx, k, super::url::RECORD)?.and_then(|r| r.as_object());
    let Some(url_record) = url_record else {
        return Err(super::url::broken_record(cx));
    };
    let is_usp = cx.get(url_record, "isURLSearchParams")?;
    if !cx.is_callable(is_usp) {
        return Err(super::url::broken_record(cx));
    }
    cx.create_data_property_or_throw(n, "isURLSearchParams", is_usp)?;
    let f = run_lib(
        cx,
        "node:internal/deps/undici/undici",
        include_str!("../lib/fetch.js"),
    )?;
    let record = cx.call(f, Local::undefined(), &[n.into()])?;
    if record.as_object().is_none() {
        return Err(cx.throw_type_error("ep9_rt: lib/fetch.js gave no record"));
    }
    Ok(record)
}

/// Defines the lazy globals `Headers`, `Request` and `Response` (the bootstrap).
pub(super) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    define_lazy(cx, k, "Headers", global_headers)?;
    define_lazy(cx, k, "Request", global_request)?;
    define_lazy(cx, k, "Response", global_response)
}

/// Defines the lazy global `name`: an accessor (not enumerable, configurable) whose getter
/// (closure data `K`) makes the record and the data property, and whose setter (closure data:
/// the name) is `set_lazy`. `src/serve.rs` uses it for `Ep9`.
pub(crate) fn define_lazy<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    name: &str,
    getter: HostFn,
) -> JsResult<()> {
    let get_fn = cx.new_builtin_closure(getter, &format!("get {name}"), 0, k);
    let name_str = cx.new_string(name)?;
    let set_fn = cx.new_builtin_closure(set_lazy, &format!("set {name}"), 1, name_str);
    let g = cx.global();
    cx.define_property_or_throw(
        g,
        name,
        PropertyDescriptor {
            value: None,
            get: Some(get_fn.into()),
            set: Some(set_fn.into()),
            writable: None,
            enumerable: Some(false),
            configurable: Some(true),
        },
    )
}

fn global_headers<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    global_value(cx, &args, "Headers", RECORD)
}

fn global_request<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    global_value(cx, &args, "Request", RECORD)
}

fn global_response<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    global_value(cx, &args, "Response", RECORD)
}
