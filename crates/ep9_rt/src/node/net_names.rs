//! The names of `node:http`, `node:https`, `node:http2`, `node:net`, `node:tls`, `node:dns` and
//! `node:zlib`: `lib/net_names.js` makes each module from its list here. No body is built: a call
//! throws an error with the name of the function. A program that only imports them starts.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, Local};

use super::{event_target, get, k_of, object_of, run_lib};

const HTTP: &[&str] = &[
    "_connectionListener",
    "METHODS",
    "STATUS_CODES",
    "Agent",
    "ClientRequest",
    "IncomingMessage",
    "OutgoingMessage",
    "Server",
    "ServerResponse",
    "createServer",
    "validateHeaderName",
    "validateHeaderValue",
    "get",
    "request",
    "setMaxIdleHTTPParsers",
    "setGlobalProxyFromEnv",
    "maxHeaderSize",
    "WebSocket",
    "CloseEvent",
    "MessageEvent",
];

const HTTPS: &[&str] = &["Agent", "Server", "createServer", "get", "request"];

const HTTP2: &[&str] = &[
    "connect",
    "createServer",
    "createSecureServer",
    "getDefaultSettings",
    "getPackedSettings",
    "getUnpackedSettings",
    "performServerHandshake",
    "sensitiveHeaders",
    "Http2ServerRequest",
    "Http2ServerResponse",
];

const NET: &[&str] = &[
    "_createServerHandle",
    "_normalizeArgs",
    "_TransferredBoundSocket",
    "BlockList",
    "SocketAddress",
    "BoundSocket",
    "connect",
    "createConnection",
    "createServer",
    "isIP",
    "isIPv4",
    "isIPv6",
    "Server",
    "Socket",
    "Stream",
    "getDefaultAutoSelectFamily",
    "setDefaultAutoSelectFamily",
    "getDefaultAutoSelectFamilyAttemptTimeout",
    "setDefaultAutoSelectFamilyAttemptTimeout",
];

const TLS: &[&str] = &[
    "CLIENT_RENEG_LIMIT",
    "CLIENT_RENEG_WINDOW",
    "DEFAULT_ECDH_CURVE",
    "DEFAULT_MIN_VERSION",
    "DEFAULT_MAX_VERSION",
    "getCiphers",
    "getCertificateCompressionAlgorithms",
    "getCACertificates",
    "setDefaultCACertificates",
    "convertALPNProtocols",
    "checkServerIdentity",
    "createSecureContext",
    "SecureContext",
    "TLSSocket",
    "Server",
    "createServer",
    "connect",
];

const DNS: &[&str] = &[
    "lookup",
    "lookupService",
    "Resolver",
    "getDefaultResultOrder",
    "setDefaultResultOrder",
    "setServers",
    "ADDRCONFIG",
    "ALL",
    "V4MAPPED",
    "NODATA",
    "FORMERR",
    "SERVFAIL",
    "NOTFOUND",
    "NOTIMP",
    "REFUSED",
    "BADQUERY",
    "BADNAME",
    "BADFAMILY",
    "BADRESP",
    "CONNREFUSED",
    "TIMEOUT",
    "EOF",
    "FILE",
    "NOMEM",
    "DESTRUCTION",
    "BADSTR",
    "BADFLAGS",
    "NONAME",
    "BADHINTS",
    "NOTINITIALIZED",
    "LOADIPHLPAPI",
    "ADDRGETNETWORKPARAMS",
    "CANCELLED",
    "getServers",
    "resolve",
    "resolve4",
    "resolve6",
    "resolveAny",
    "resolveCaa",
    "resolveCname",
    "resolveMx",
    "resolveNaptr",
    "resolveNs",
    "resolvePtr",
    "resolveSoa",
    "resolveSrv",
    "resolveTlsa",
    "resolveTxt",
    "reverse",
    "promises",
];

const ZLIB: &[&str] = &[
    "crc32",
    "Deflate",
    "Inflate",
    "Gzip",
    "Gunzip",
    "DeflateRaw",
    "InflateRaw",
    "Unzip",
    "BrotliCompress",
    "BrotliDecompress",
    "ZstdCompress",
    "ZstdDecompress",
    "deflate",
    "deflateSync",
    "gzip",
    "gzipSync",
    "deflateRaw",
    "deflateRawSync",
    "unzip",
    "unzipSync",
    "inflate",
    "inflateSync",
    "gunzip",
    "gunzipSync",
    "inflateRaw",
    "inflateRawSync",
    "brotliCompress",
    "brotliCompressSync",
    "brotliDecompress",
    "brotliDecompressSync",
    "zstdCompress",
    "zstdCompressSync",
    "zstdDecompress",
    "zstdDecompressSync",
    "createDeflate",
    "createInflate",
    "createDeflateRaw",
    "createInflateRaw",
    "createGzip",
    "createGunzip",
    "createUnzip",
    "createBrotliCompress",
    "createBrotliDecompress",
    "createZstdCompress",
    "createZstdDecompress",
    "constants",
    "codes",
];

/// The names of the module `id` that a program can import, or `None` for another module.
pub(super) fn names(id: &str) -> Option<&'static [&'static str]> {
    Some(match id {
        "node:http" => HTTP,
        "node:https" => HTTPS,
        "node:http2" => HTTP2,
        "node:net" => NET,
        "node:tls" => TLS,
        "node:dns" => DNS,
        "node:zlib" => ZLIB,
        _ => return None,
    })
}

/// Makes the exports of the module `id` with the names `names`.
pub(super) fn make<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: &str,
    names: &[&str],
) -> JsResult<Local<'s>> {
    let table: [(&str, u32, HostFn); 2] = [
        ("errors", 0, event_target::host_errors),
        ("messageEvent", 0, host_message_event),
    ];
    let n = object_of(cx, &table, k.into())?;
    let list = cx.new_array();
    for (i, name) in (0..).zip(names) {
        let name = cx.new_string(name)?;
        cx.create_data_property_index_or_throw(list, i, name)?;
    }
    cx.create_data_property_or_throw(n, "names", list)?;
    let id = cx.new_string(id)?;
    cx.create_data_property_or_throw(n, "id", id)?;
    let f = run_lib(cx, "node:net", include_str!("lib/net_names.js"))?;
    cx.call(f, Local::undefined(), &[n.into()])
}

/// `n.messageEvent()`: the class of the global, also when a program wrote the global.
fn host_message_event<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let record = get(cx, k, event_target::MESSAGE_EVENT)?;
    cx.get_v(record, "MessageEvent")
}
