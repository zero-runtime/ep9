//! Map M4 W7 piece P4a USP: the global `URLSearchParams`, embedded JS with no host function.
//!
//! `lib/url.js` is a port of the URLSearchParams part of node v24.22.1's `lib/internal/url.js`
//! (with the `lib/internal/querystring.js` and `lib/querystring.js` helpers it uses; MIT:
//! `THIRD-PARTY-LICENSE`): the parser and the serializer of
//! `application/x-www-form-urlencoded`, the stable sort by UTF-16 code units, the iterators,
//! node's error codes, and U+FFFD for a lone surrogate. It runs once, at the bootstrap; its
//! record stays in `K.mods["ep9:url"]`:
//!
//! | Key | What |
//! |---|---|
//! | `URLSearchParams` | the class (the global) |
//! | `isURLSearchParams(v)` | the brand check (for a later structuredClone refusal) |
//!
//! The hooks of node's static blocks (the list and the URL context of an instance) are not in
//! the record: user code can reach `K` (debt KEEP-SYM). The URL class of piece P4b
//! (`url.searchParams`) gets them inside `lib/url.js`. Until P4b no URLSearchParams has a URL
//! context.

use ep9_vm::{Cx, JsObject, JsResult, Local, PropertyDescriptor};

use crate::keep;
use crate::node::run_lib;

/// The key of the record of `lib/url.js` in `K.mods` (not a module id).
pub(crate) const RECORD: &str = "ep9:url";

/// Runs `lib/url.js`, keeps its record and defines the global `URLSearchParams` (node's data
/// property: writable, not enumerable, configurable).
pub(super) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let f = run_lib(cx, "node:internal/url", include_str!("lib/url.js"))?;
    let record = cx.call(f, Local::undefined(), &[])?;
    keep::mods_set(cx, k, RECORD, record)?;
    let Some(o) = record.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: lib/url.js gave no record"));
    };
    let class = cx.get(o, "URLSearchParams")?;
    let g = cx.global();
    cx.define_property_or_throw(
        g,
        "URLSearchParams",
        PropertyDescriptor::data(class, true, false, true),
    )?;
    Ok(())
}
