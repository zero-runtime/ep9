// MIT License
//
// Copyright (c) Matteo Collina and Undici contributors
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

//! The fetch classes (R40 W2-1) `Headers`, `Request` and `Response` in Rust, after undici 7.30.1 as
//! bundled in node v24.22.1 (MIT, the notice above, for each file of this folder; THIRD-PARTY-LICENSE,
//! "undici"): its order of reads, its steps and its error texts. The classes are
//! lazy globals: nothing of them is made at the bootstrap.
//!
//! ```text
//!  bootstrap ─► install: globalThis.Headers, .Request, .Response: accessors (not enumerable,
//!               configurable)
//!  first read of one of them ─► global_value ─► node::get(K, "ep9:fetch") ─► make ─► lib: once,
//!      class::make: the class tables (ep9_vm::HostTable), kept in the private record (keep::Own)
//!      ─► K.mods["ep9:fetch"] = { Headers, Request, Response }
//!      ─► the global becomes node's data property (writable, not enumerable, configurable)
//!  a write first ─► set_lazy: the data property with the written value (no class is made)
//!
//!  class.rs     the record behind each function, the model objects, the access to the private fields
//!  webidl.rs    the conversions and the error texts
//!  init.rs      the reads of an init object, a HeadersInit as a header list
//!  headers.rs   Headers and its iterator; the checks of a name and a value
//!  list.rs      a flat header list: search, copy, join, the sort-and-combine view
//!  body.rs      the body of a Request and of a Response, the ReadableStream of `.body`
//!  response.rs, request.rs     the two classes; the entries for Ep9.serve (src/serve.rs)
//! ```
//!
//! The state of each object is in its private fields; Rust keeps no JS value (H40 rule 3). No borrow
//! and no view of a string lives across a call into JS.
//! Rust code gets the classes from [`lib`] and never from `K.mods`: a program can delete or replace what is
//! there.

mod body;
mod class;
mod headers;
mod init;
mod list;
mod request;
mod response;
#[cfg(test)]
mod tests;
mod webidl;

use ep9_vm::{Args, Cx, HostFn, JsArray, JsObject, JsResult, Local, PropertyDescriptor};

use self::class::Item;
pub(crate) use self::class::Lib;
pub(super) use self::headers::well_formed;
pub(crate) use self::list::ListBuilder;
pub(crate) use self::request::serve_request;
#[cfg(test)]
pub(crate) use self::response::forged_response;
pub(crate) use self::response::{Take, Taken, take_response};
use crate::keep::{self, Own};
use crate::node::{global_value, set_lazy};

/// The key of the record of the classes in `K.mods` (not a module id).
pub(crate) const RECORD: &str = "ep9:fetch";

/// The `N` items of the Array `a` from index `from` on: a header list, or another Array that only
/// Rust writes. It has no hole, so no JS runs. A `TypeError` when `a` is no Array.
pub(crate) fn slots<'s, const N: usize>(
    cx: &mut Cx<'s>,
    a: impl Into<Local<'s>>,
    from: u64,
) -> JsResult<[Local<'s>; N]> {
    let a = a.into();
    let mut out = [Local::undefined(); N];
    if cx.dense_items(a, from, &mut out) == N {
        return Ok(out);
    }
    let Some(a) = a.as_array() else {
        return Err(cx.throw_type_error("ep9_rt: an internal record is not an array"));
    };
    for (i, slot) in (from..).zip(&mut out) {
        *slot = cx.get_index(a, i)?;
    }
    Ok(out)
}

/// The item `i` of such an Array.
pub(crate) fn slot<'s>(cx: &mut Cx<'s>, a: Local<'s, JsArray>, i: u64) -> JsResult<Local<'s>> {
    match cx.dense_element(a, i) {
        Some(v) => Ok(v),
        None => cx.get_index(a, i),
    }
}

/// Writes the item `i`, which such an Array has.
pub(crate) fn put_slot<'s>(
    cx: &mut Cx<'s>,
    a: Local<'s, JsArray>,
    i: u64,
    v: impl Into<Local<'s>>,
) -> JsResult<()> {
    let v = v.into();
    if cx.set_dense_item(a, i, v) {
        return Ok(());
    }
    cx.create_data_property_index_or_throw(a, i, v)
}

/// True if `v` is a `Headers`, `Request`, or `Response` of this runtime (all refused by `structuredClone`).
pub(crate) fn is_uncloneable<'s>(cx: &mut Cx<'s>, v: Local<'s, JsObject>) -> JsResult<bool> {
    let kept = keep::in_main_realm(cx, |cx| keep::own(cx, Own::Fetch))?;
    let Some(lib) = Lib::from(kept) else {
        return Ok(false);
    };
    Ok(class::is_uncloneable(cx, lib, v.into()))
}

/// The classes of the runtime: made at the first call.
pub(crate) fn lib<'s>(cx: &mut Cx<'s>) -> JsResult<Lib<'s>> {
    let kept = keep::own(cx, Own::Fetch)?;
    if let Some(lib) = Lib::from(kept) {
        return Ok(lib);
    }
    let is_params = keep::own(cx, Own::IsParams)?;
    let lib = class::make(cx, is_params)?;
    keep::set_own(cx, Own::Fetch, lib.value())?;
    Ok(lib)
}

/// The record `{ Headers, Request, Response }` (`node/mod.rs` keeps it in `K.mods["ep9:fetch"]`).
pub(crate) fn make<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let lib = lib(cx)?;
    let out = cx.new_object_with_proto(Local::null());
    for (name, class) in [
        ("Headers", Item::HeadersClass),
        ("Request", Item::RequestClass),
        ("Response", Item::ResponseClass),
    ] {
        let class = lib.item(cx, class);
        cx.create_data_property_or_throw(out, name, class)?;
    }
    Ok(out.into())
}

/// Keeps the brand check of a URLSearchParams, and defines the lazy globals `Headers`, `Request` and
/// `Response` (the bootstrap: the record of the URL classes is there, and no code of a program ran).
pub(super) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let urls = keep::mods_get(cx, k, super::url::RECORD)?.and_then(|r| r.as_object());
    let is_params = match urls {
        Some(urls) => cx.get(urls, "isURLSearchParams")?,
        None => Local::undefined(),
    };
    if !cx.is_callable(is_params) {
        return Err(super::url::broken_record(cx));
    }
    keep::set_own(cx, Own::IsParams, is_params)?;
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
