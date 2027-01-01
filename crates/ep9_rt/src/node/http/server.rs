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
//! The server of `node:http`: `ServerResponse`, `Server`, `createServer`, `_connectionListener`
//! (`lib/_http_server.js` of node v24.22.1). Not built yet: each name throws an error that names it.
//!
//! What it stands on:
//!
//! ```text
//!  a socket of node:net ─► parsers.alloc(), parser::start(.., Kind::Request, .., list)
//!      'data' ─► parser::feed(cx, h, (parser, id), bytes) ─► parser.onIncoming(req, keepAlive)
//!      'end'  ─► parser::feed_end                             answers 0, or 2 for an upgrade
//!  ServerResponse ─► outgoing::init(cx, h, this, options)    then its own fields
//!      _implicitHeader ─► writeHead ─► outgoing::store_head(cx, h, this, first line, headers)
//! ```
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
    no_server_response "class http.ServerResponse";
    no_server "class http.Server";
    create_server "http.createServer()";
    connection_listener "http._connectionListener()";
}

/// The names that a program can import from `node:_http_server`. Those of node that are missing here:
/// `setupConnectionsTracking`, `storeHTTPOptions`, `kServerResponse`, `httpServerPreClose`,
/// `kConnectionsCheckingInterval`.
pub(super) const NAMES: &[&str] = &[
    "STATUS_CODES",
    "Server",
    "ServerResponse",
    "_connectionListener",
];

pub(super) fn exports(t: &mut HostTable) {
    t.file("node:_http_server");
    let all = PropAttrs::ALL;
    t.item("STATUS_CODES", It::StatusCodes as u32).attrs(all);
    t.item("Server", It::Server as u32).attrs(all);
    t.item("ServerResponse", It::ServerResponse as u32)
        .attrs(all);
    t.method("_connectionListener", 1, connection_listener)
        .named("connectionListener")
        .attrs(all)
        .constructs();
}

fn response_table(t: &mut HostTable) {
    t.file("node:_http_server");
    t.function_class("ServerResponse", 2, no_server_response);
}

fn server_table(t: &mut HostTable) {
    t.file("node:_http_server");
    t.function_class("Server", 2, no_server);
}

pub(super) fn make_classes<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<()> {
    let above = Some(It::Outgoing);
    make_class(cx, h, response_table, above, (It::ServerResponse, None))?;
    make_class(cx, h, server_table, None, (It::Server, None))?;
    Ok(())
}
