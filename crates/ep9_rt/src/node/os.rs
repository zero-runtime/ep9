//! `node:os`: `lib/os.js` (a port of node's `lib/os.js`, MIT) on the host functions of `sys.rs`.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Cx, JsObject, JsResult, Local};

use super::process::platform;
use super::{object_of, run_lib, sys};

pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let n = object_of(cx, &sys::OS, k.into())?;
    let constants = sys::constants(cx)?;
    cx.create_data_property_or_throw(n, "constants", constants)?;
    let name = cx.new_string(platform())?;
    cx.create_data_property_or_throw(n, "platform", name)?;
    let f = run_lib(cx, "node:os", include_str!("lib/os.js"))?;
    cx.call(f, Local::undefined(), &[n.into()])
}
