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
//! The client of `node:http`: `ClientRequest`, `request`, `get`, `setGlobalProxyFromEnv` (`lib/_http_client.js` of
//! node v24.22.1). Not built yet: each name throws an error that names it.
//!
//! What it stands on:
//!
//! ```text
//!  ClientRequest ─► outgoing::init(cx, h, this, options)     then its own fields
//!      _implicitHeader ─► outgoing::store_head(cx, h, this, "GET / HTTP/1.1\\r\\n", this[kOutHeaders])
//!  tickOnSocket ─► parsers.alloc(), parser::start(.., Kind::Response, ..); parser.onIncoming = parserOnIncomingClient
//!      'data' ─► parser::feed(cx, h, (parser, id), bytes)     answers 1 for a HEAD, 2 for an upgrade
//!      'end'  ─► parser::feed_end
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Cx, HostTable, HostTableFn, JsResult, PropAttrs};

use super::{H, It, make_class, not_built};

not_built! {
    no_client_request "class http.ClientRequest";
    request "http.request()";
    get "http.get()";
    set_global_proxy "http.setGlobalProxyFromEnv()";
    no_web_socket "class http.WebSocket";
    no_close_event "class http.CloseEvent";
}

/// The names that a program can import from `node:_http_client`.
pub(super) const NAMES: &[&str] = &["ClientRequest"];

pub(super) fn exports(t: &mut HostTable) {
    t.file("node:_http_client");
    t.item("ClientRequest", It::ClientRequest as u32)
        .attrs(PropAttrs::ALL);
}

fn table(t: &mut HostTable) {
    t.file("node:_http_client");
    t.function_class("ClientRequest", 3, no_client_request);
}

fn web_socket_table(t: &mut HostTable) {
    t.file("node:http");
    t.class("WebSocket", 1, no_web_socket);
}

fn close_event_table(t: &mut HostTable) {
    t.file("node:http");
    t.class("CloseEvent", 1, no_close_event);
}

pub(super) fn make_classes<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<()> {
    let above = Some(It::Outgoing);
    make_class(cx, h, table, above, (It::ClientRequest, None))?;
    for (at, table) in [
        (It::WebSocket, web_socket_table as HostTableFn),
        (It::CloseEvent, close_event_table),
    ] {
        make_class(cx, h, table, None, (at, None))?;
    }
    Ok(())
}
