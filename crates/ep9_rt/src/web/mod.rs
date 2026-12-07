//! The web globals of map M4 W7 that `ep9_rt` makes at the bootstrap. Piece P4a USP:
//! `URLSearchParams` (`url.rs`).
//!
//! ```text
//!  bootstrap (globals.rs) ─► install ─► url::install: lib/url.js (a port of the
//!      URLSearchParams part of node's lib/internal/url.js, MIT) ─► the record
//!      K.mods["ep9:url"] = { URLSearchParams, isURLSearchParams, the hooks of the URL class }
//!    ─► globalThis.URLSearchParams: a data property (writable, not enumerable, configurable),
//!       as node's (owner call OC-W6: no lazy accessor)
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod url;

use ep9_vm::{Cx, JsObject, JsResult, Local};

/// Makes the web globals of this module (the bootstrap: `globals.rs`).
pub(crate) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    url::install(cx, k)
}
