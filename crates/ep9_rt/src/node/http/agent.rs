// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
//! The agent of `node:http`: `Agent`, `globalAgent` (`lib/_http_agent.js` of node v24.22.1). Not built yet: each name
//! throws an error that names it.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Cx, HostTable, JsResult, PropAttrs};

use super::{H, It, make_class, not_built};

not_built! {
    no_agent "class http.Agent";
    get_global_agent "http.globalAgent";
    set_global_agent "http.globalAgent";
}

/// The names that a program can import from `node:_http_agent`.
pub(super) const NAMES: &[&str] = &["Agent", "globalAgent"];

pub(super) fn exports(t: &mut HostTable) {
    t.file("node:_http_agent");
    t.item("Agent", It::Agent as u32).attrs(PropAttrs::ALL);
    export_global_agent(t);
}

/// `globalAgent`, also of `node:http`. (Not enumerable while it throws: a copy of the module must not read it.)
pub(super) fn export_global_agent(t: &mut HostTable) {
    t.accessor("globalAgent", get_global_agent, set_global_agent);
}

fn table(t: &mut HostTable) {
    t.file("node:_http_agent");
    t.function_class("Agent", 1, no_agent);
}

pub(super) fn make_classes<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<()> {
    make_class(cx, h, table, None, (It::Agent, None))?;
    Ok(())
}
