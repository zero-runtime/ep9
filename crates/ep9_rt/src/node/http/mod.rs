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
// Ported for ep9 from Node.js lib/http.js, lib/_http_*.js, lib/internal/http.js and lib/internal/freelist.js (v24.22.1).

//! `node:http`: a port of `lib/http.js`, `lib/_http_common.js`, `lib/_http_incoming.js`,
//! `lib/_http_outgoing.js` and `src/node_http_parser.cc` of node v24.22.1 (MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  bytes of a socket ─► HTTPParser (parser.rs) ─► ep9_http::node::Parser      the grammar: Rust only
//!                           │ onIncoming(req, keepAlive), push(body), push(null)
//!                           ▼
//!                       IncomingMessage (incoming.rs: a Readable)
//!  OutgoingMessage (outgoing.rs: a Stream) ─► socket.write
//!        ├─ ServerResponse (server/)          ├─ ClientRequest (client.rs, agent.rs)
//! ```
//!
//! | File | What |
//! |---|---|
//! | `mod.rs` | the record of the module, the exports of `node:http` and of the `_http_*` ids, small helpers |
//! | `common.rs` | the checks of names and values, the pool of parsers, what a parser does with its events |
//! | `parser.rs` | the classes `HTTPParser` and `ConnectionsList` |
//! | `incoming.rs`, `outgoing.rs` | the two messages |
//! | `server/` | `Server`, `ServerResponse`, `createServer`, `_connectionListener` |
//! | `client.rs` | `ClientRequest`, `request`, `get`; `WebSocket` and `CloseEvent` are names that throw |
//! | `agent.rs` | `Agent`, `globalAgent`: the pool of the sockets of a client |
//! | `proxy.rs` | the option `proxyEnv` of an agent |
//! | `https/` | `node:https` |
//!
//! All JS values live in one record ([`H`], items [`It`]), the closure data of each function here (H40 rule 4),
//! kept as `K.mods["ep9:http"]`. The state of a parser is Rust data by its id ([`State`]); no borrow of it lives
//! across a call into JS (H40 rule 12).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod agent;
mod client;
mod common;
mod https;
mod incoming;
mod outgoing;
mod parser;
mod proxy;
mod server;

use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, HostTable, HostTableFn, JsFunction, JsObject, JsResult, Local,
    PropAttrs, Throw,
};

pub(crate) use parser::{State, go_on, on_bytes};

use super::crypto::data::Data;
use super::{errors, event_target, get, net};
use crate::keep;

/// The record of this module among the modules: no id of a module.
const RECORD: &str = "ep9:http";

/// The record of the module: [`It`] names its items.
type H<'s> = Data<'s>;

macro_rules! items {
    ($($name:ident)*) => {
        /// The places of the record.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u8)]
        enum It { $($name),* }
        const ITEMS: usize = [$(It::$name),*].len();
        impl From<It> for u64 {
            fn from(i: It) -> u64 {
                i as u64
            }
        }
    };
}

macro_rules! names {
    ($($name:ident $text:literal)*) => {
        /// The property names that these files read and write, as keys behind the items of the record: a key by its
        /// text is a look into the table of all texts.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(u16)]
        enum Nm { $($name),* }
        const TEXTS: &[&str] = &[$($text),*];
        impl From<Nm> for u64 {
            fn from(i: Nm) -> u64 {
                ITEMS as u64 + i as u64
            }
        }
    };
}

items! {
    Keep Process
    // symbols of an outgoing message
    KCorked KSocket KChunkedBuffer KChunkedLength KUniqueHeaders KBytesWritten KErrored KWritableFinished
    KEndCallbacks KFlushError KHighWaterMark KRejectBody KOutHeaders KNeedDrain
    // symbols of an incoming message
    KHeaders KHeadersDistinct KHeadersCount KTrailers KTrailersDistinct KTrailersCount KAbortController
    KAbortSocket KAbortListener KAbortDetached KAttachAbort KDetachAbort KSkipPending KIncomingMessage
    // private names of a parser and of a list of connections
    PId PList PKept PHandle
    // classes and prototypes
    Stream Readable Parser ParserProto ConnectionsList Incoming IncomingProto Outgoing OutgoingProto
    // id of a parser ─► the parser, if it is in a list of connections
    Listed
    // the pool of parsers, and its functions
    FreeList Parsers OnHeaders OnHeadersComplete OnBody OnMessageComplete CloseParser
    // values of _http_common
    ChunkExpression ContinueExpression ParserMethods
    // functions that are made once: ours, and those of other modules
    ValidateName ValidateValue Nop EmitDestroyNt ConnectionCorkNt EmitErrorNt OnErrorNt GetHighWaterMark Finished ToBuffer
    // the fields of a new message: `fill`
    IncomingFields OutgoingFields
    // two bytes: CR LF, as a Buffer
    Crlf
    // the text of the Date header and its second
    Date DateSecond
    // header names as the parser found them before: common.rs
    Names
    // the module
    MaxHeaderSize Methods StatusCodes WarnedLenient
    // --- of server.rs only ---
    ServerResponse Server Net NetServer None
    // symbols
    KServerResponse KOptimizeEmpty KConnections KChecking
    // functions
    ConnectionListener SetupTracking ShouldUpgrade EmitCloseNt OnResponseClose OnSocketTimeout OnSocketError
    OnSocketResume OnSocketPause SocketOn SocketAddListener SocketPrependListener SocketSetEncoding ClearIncoming OnParserTimeout
    Quiet
    AsyncResourceProto
    // the parser that has bytes left for the next turn: parser.rs
    Rest
    // --- of client.rs and agent.rs only ---
    ClientRequest Agent WebSocket CloseEvent Emitter Url UrlOptions GlobalAgent
    // symbols of a request and of an agent
    KError KPath KAuthority KProxyRewritten KOnKeylog KRequestOptions KRequestResource KFreeGuard KProxyConfig KWaitForTunnel
    // the fields of a new request, in two parts
    ClientFieldsA ClientFieldsB
    // the listeners and the steps of the next tick: one function each
    OnDrain SocketClose SocketError SocketEnd SocketData ResponseEnd ResponseTimeout RequestFinish RequestTimeout
    EmitFreeNt EmitAbortNt OnSocketNt ParserIncoming FreeSocketError EnableKeylog
    // the last name of a pool, as a key
    PoolName
    // --- of https/ only ---
    Tls TlsServer HttpsServer HttpsAgent HttpsExports HttpsPoolName KCheckIdentity CheckCount OnTlsClientError
}

names! {
    // --- of server.rs only ---
    Timeout "timeout" MaxHeaderSize "maxHeaderSize" RequestTimeout "requestTimeout" HeadersTimeout "headersTimeout"
    KeepAliveTimeout "keepAliveTimeout" KeepAliveTimeoutBuffer "keepAliveTimeoutBuffer"
    ConnectionsCheckingInterval "connectionsCheckingInterval" RequireHostHeader "requireHostHeader"
    RejectNonStandardBodyWrites "rejectNonStandardBodyWrites" ShouldUpgradeCallback "shouldUpgradeCallback"
    HttpAllowHalfOpen "httpAllowHalfOpen" MaxHeadersCount "maxHeadersCount"
    MaxRequestsPerSocket "maxRequestsPerSocket" Sent100_ "_sent100" ExpectContinue_ "_expect_continue"
    Handle_ "_handle" Reading "reading" UnrefTimer_ "_unrefTimer" AddListener "addListener"
    PrependListener "prependListener" SetEncoding "setEncoding" NeedDrain "needDrain" Headers "headers" Te "te"
    Host "host" Expect "expect" WriteHead "writeHead" WriteInformation "writeInformation" End "end"
    AssignSocket "assignSocket" DetachSocket "detachSocket" DestroySoon "destroySoon" Dump_ "_dump"
    ResumeScheduled "resumeScheduled" Flush_ "_flush" StoreHeader_ "_storeHeader" RemoveHeader "removeHeader"
    AppendHeader "appendHeader"

    Empty ""

    // of a parser
    Headers_ "_headers" Url_ "_url" Socket "socket" Incoming "incoming" Outgoing "outgoing"
    MaxHeaderPairs "maxHeaderPairs" Consumed_ "_consumed" OnIncoming "onIncoming"
    JoinDuplicateHeaders "joinDuplicateHeaders" Parser "parser" List "list" Max "max"
    // of an incoming message
    VersionMajor "httpVersionMajor" VersionMinor "httpVersionMinor" Version "httpVersion" Complete "complete"
    RawHeaders "rawHeaders" RawTrailers "rawTrailers" Aborted "aborted" Upgrade "upgrade" Url "url"
    Method "method" StatusCode "statusCode" StatusMessage "statusMessage" Client "client"
    Consuming_ "_consuming" Dumped_ "_dumped" ReadableState_ "_readableState" ReadingMore "readingMore"
    AddHeaderLines_ "_addHeaderLines" AddHeaderLine_ "_addHeaderLine"
    AddHeaderLineDistinct_ "_addHeaderLineDistinct" ReadableEnded "readableEnded" Signal "signal"
    // of an outgoing message
    OutputData "outputData" OutputSize "outputSize" Writable "writable" Destroyed "destroyed" Last_ "_last"
    ChunkedEncoding "chunkedEncoding" ShouldKeepAlive "shouldKeepAlive"
    MaxRequestsReached "maxRequestsOnConnectionReached" DefaultKeepAlive_ "_defaultKeepAlive"
    ChunkedByDefault "useChunkedEncodingByDefault" SendDate "sendDate" RemovedConnection_ "_removedConnection"
    RemovedContLen_ "_removedContLen" RemovedTe_ "_removedTE" StrictContentLength "strictContentLength"
    ContentLength_ "_contentLength" HasBody_ "_hasBody" Trailer_ "_trailer" Finished "finished"
    HeaderSent_ "_headerSent" Closed_ "_closed" Header_ "_header" KeepAliveTimeout_ "_keepAliveTimeout"
    OnPendingData_ "_onPendingData" Agent "agent" MaxRequestsPerSocket_ "_maxRequestsPerSocket"
    Send_ "_send" WriteRaw_ "_writeRaw" ImplicitHeader_ "_implicitHeader" Finish_ "_finish"
    FlushOutput_ "_flushOutput" IsLenient_ "_isLenientHeaderValidation" SetHeader "setHeader"
    WritableLength "writableLength" WritableHighWaterMark "writableHighWaterMark" HttpValidation "httpValidation"
    InsecureHttpParser "insecureHTTPParser" Req "req" HttpMessage_ "_httpMessage"
    // of a socket
    Server "server" Paused_ "_paused" Readable "readable" Errored "errored" HadError_ "_hadError"
    WritableState_ "_writableState" Corked "corked" WritableCorked "writableCorked"
    ReadableHighWaterMark "readableHighWaterMark"
    // methods
    Push "push" Pause "pause" Resume "resume" Cork "cork" Uncork "uncork" Write "write" Emit "emit" On "on"
    Once "once" SetTimeout "setTimeout" Destroy "destroy" RemoveListener "removeListener" Has "has"
    ListenerCount "listenerCount" NextTick "nextTick" Read "read"
    // fields of an entry of outputData
    Data "data" Encoding "encoding" Callback "callback"

    // --- of client.rs and agent.rs only ---

    // options of a request
    Hostname "hostname" Port "port" Path "path" Protocol "protocol" DefaultPort "defaultPort"
    DefaultAgent_ "_defaultAgent" CreateConnection "createConnection" SetHost "setHost"
    SetDefaultHeaders "setDefaultHeaders" SocketPath "socketPath"
    Auth "auth" UniqueHeaders "uniqueHeaders" HighWaterMark "highWaterMark"
    LocalAddress "localAddress" Family "family" Servername "servername" AgentKey_ "_agentKey"
    KeepAlive "keepAlive" KeepAliveDelay "keepAliveInitialDelay" Href "href" NoDelay "noDelay" ProxyEnv "proxyEnv"
    // of a request
    Ended_ "_ended" Res "res" TimeoutCb "timeoutCb" UpgradeOrConnect "upgradeOrConnect"
    ReusedSocket "reusedSocket" OnSocket "onSocket"
    WritableFinished "writableFinished" GetHeader "getHeader"
    DeferToConnect_ "_deferToConnect"
    // of a socket and its handle
    Connecting "connecting" ReadableFlowing "readableFlowing" ReadableLength "readableLength"
    SetKeepAlive "setKeepAlive" Ref "ref" Unref "unref" Onread "onread"
    ReadStart "readStart" HasPendingRead "hasPendingRead" AsyncReset "asyncReset"
    // of an agent
    Options "options" Requests "requests" Sockets "sockets" FreeSockets "freeSockets" KeepAliveMsecs "keepAliveMsecs"
    MaxSockets "maxSockets" MaxFreeSockets "maxFreeSockets" Scheduling "scheduling" MaxTotalSockets "maxTotalSockets"
    TotalSocketCount "totalSocketCount" TimeoutBuffer "agentKeepAliveTimeoutBuffer" AddRequest "addRequest"
    CreateSocket "createSocket" GetName "getName" RemoveSocket "removeSocket" KeepSocketAlive "keepSocketAlive"
    ReuseSocket "reuseSocket" DefaultMaxSockets "defaultMaxSockets"
    // methods
    Execute "execute" Finish "finish" Alloc "alloc" Shift "shift" Pop "pop" Splice "splice"
    // events
    Response "response" Close "close" Error "error" Drain "drain" Free "free" AgentRemove "agentRemove"
    Connect "connect" Abort "abort" Continue "continue" Information "information" NewListener "newListener"
    Keylog "keylog" Session "session"
}

// ---- small helpers: one copy of the code for this folder ----------------------------------------------------

use net::{define, read, text};

/// `v[key]` for a symbol or a name of the module.
#[inline(never)]
fn at<'s>(cx: &mut Cx<'s>, h: H<'s>, v: Local<'s>, key: impl Into<u64>) -> JsResult<Local<'s>> {
    let key = h.key(cx, key)?;
    cx.read_prop(v, key)
}

/// `v[key] = to` for a symbol or a name of the module.
#[inline(never)]
fn put<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    v: Local<'s>,
    key: impl Into<u64>,
    to: impl Into<Local<'s>>,
) -> JsResult<()> {
    let (key, to) = (h.key(cx, key)?, to.into());
    cx.write_prop(v, key, to)
}

/// `!!v[key]`.
fn is_on<'s>(cx: &mut Cx<'s>, h: H<'s>, v: Local<'s>, key: impl Into<u64>) -> JsResult<bool> {
    let v = at(cx, h, v, key)?;
    Ok(cx.to_boolean(v))
}

/// `v?.[key]`.
fn at_if<'s>(cx: &mut Cx<'s>, h: H<'s>, v: Local<'s>, key: impl Into<u64>) -> JsResult<Local<'s>> {
    if v.is_undefined_or_null() {
        return Ok(Local::undefined());
    }
    at(cx, h, v, key)
}

/// `v[key]` as a number.
fn number_at<'s>(cx: &mut Cx<'s>, h: H<'s>, v: Local<'s>, key: impl Into<u64>) -> JsResult<f64> {
    let v = at(cx, h, v, key)?;
    match v.as_number() {
        Some(n) => Ok(n),
        None => cx.to_number(v),
    }
}

/// `v.name(...args)`.
#[inline(never)]
fn send<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    v: Local<'s>,
    name: Nm,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let f = at(cx, h, v, name)?;
    send_to(cx, f, v, name, args)
}

/// [`send`] with the function that was read.
fn send_to<'s>(
    cx: &mut Cx<'s>,
    f: Local<'s>,
    v: Local<'s>,
    name: Nm,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    if !f.is_callable() {
        let name = TEXTS.get(name as usize).copied().unwrap_or_default();
        return Err(cx.throw_type_error(&format!("{name} is not a function")));
    }
    cx.call(f, v, args)
}

/// `v.emit(event, ...args)`, with at most 3 arguments.
fn emit<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    v: Local<'s>,
    event: &str,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let mut all = [Local::undefined(); 4];
    if let Some(first) = all.first_mut() {
        *first = cx.key(event).value();
    }
    let n = args.len().min(3);
    for (to, v) in all.iter_mut().skip(1).zip(args) {
        *to = *v;
    }
    send(cx, h, v, Nm::Emit, all.get(..=n).unwrap_or_default())
}

/// The most fields that go into an object with one step ([`fill`]).
const FIELDS: usize = 8;

/// Keeps the keys of the fields of a new message at `i`: a list of objects with 8 of them each. Each has a prototype of
/// its own: below `Object.prototype` a large program has so many shapes that a new one is a dictionary, with no fields.
fn keep_fields<'s>(cx: &mut Cx<'s>, h: H<'s>, i: It, keys: &[u64]) -> JsResult<()> {
    let list = cx.new_array();
    for (n, part) in (0u64..).zip(keys.chunks(FIELDS)) {
        let above = cx.new_object_with_proto(Local::null());
        let mut fields = [(cx.key("a"), Local::undefined()); FIELDS];
        for (to, key) in fields.iter_mut().zip(part) {
            to.0 = h.key(cx, *key)?;
        }
        let like = cx.new_template(above, fields.get(..part.len()).unwrap_or_default());
        cx.create_data_property_index_or_throw(list, n, like)?;
    }
    h.put(cx, i, list)
}

/// `this[key] = value` for all fields of a new message, in the order of [`keep_fields`]: 8 at a time with one test
/// of the object, or one after the other where a class of the program has something of its own for a key.
fn fill<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    i: It,
    this: Local<'s>,
    values: &[Local<'s>],
) -> JsResult<()> {
    let list = h.object(cx, i)?;
    for (n, part) in (0u64..).zip(values.chunks(FIELDS)) {
        let Some(like) = cx.dense_element(list, n).and_then(|v| v.as_object()) else {
            continue;
        };
        if let Some(puts) = cx.plan_puts(this, like, 0)
            && cx.run_puts(&puts, part)
        {
            continue;
        }
        for (i, v) in part.iter().enumerate() {
            if let Some(key) = cx.field_key(like, i) {
                cx.put(this, key, *v)?;
            }
        }
    }
    Ok(())
}

/// The steps of a method of node's JS, which also runs with `new`.
type Steps = for<'s> fn(&mut Cx<'s>, H<'s>, Local<'s>, Args<'s>) -> JsResult<Local<'s>>;

/// Host functions with the given steps, for [`ep9_vm::HostMember::constructs`].
macro_rules! methods {
    ($($name:ident => $steps:path;)*) => {$(
        pub(super) fn $name<'s>(
            cx: &mut ep9_vm::Cx<'s>,
            this: ep9_vm::Local<'s>,
            args: ep9_vm::Args<'s>,
            nt: ep9_vm::Local<'s>,
        ) -> ep9_vm::JsResult<ep9_vm::Local<'s>> {
            $crate::node::http::run_steps(cx, this, args, nt, $steps)
        }
    )*};
}
use methods;

#[inline(never)]
fn run_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
    steps: Steps,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    if nt.is_undefined() {
        return steps(cx, h, this, args);
    }
    let this = this_of(cx, this, nt)?;
    let v = steps(cx, h, this, args)?;
    Ok(if v.is_object() { v } else { this })
}

/// `f(...args)`.
fn call<'s>(cx: &mut Cx<'s>, f: Local<'s>, args: &[Local<'s>]) -> JsResult<Local<'s>> {
    if !f.is_callable() {
        return Err(cx.throw_type_error("callback is not a function"));
    }
    cx.call(f, Local::undefined(), args)
}

/// `process.nextTick(...args)`.
#[inline(never)]
fn tick<'s>(cx: &mut Cx<'s>, h: H<'s>, args: &[Local<'s>]) -> JsResult<()> {
    let process = h.item(cx, It::Process);
    send(cx, h, process, Nm::NextTick, args)?;
    Ok(())
}

/// The function `i` of the module, made at its first use.
fn function<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    i: It,
    (name, length): (&'static str, u32),
    f: HostFn,
) -> JsResult<Local<'s>> {
    let v = h.item(cx, i);
    if !v.is_undefined() {
        return Ok(v);
    }
    let made: Local<'s> = cx.new_builtin_closure(f, name, length, h.value()).into();
    h.put(cx, i, made)?;
    Ok(made)
}

/// A new function with the record and `state` (at most 7 values): [`bound`].
fn closure<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    f: HostFn,
    (name, length): (&'static str, u32),
    state: &[Local<'s>],
) -> Local<'s> {
    // (on the stack: the GC looks for values there, and not in a Vec)
    let mut all = [Local::undefined(); 8];
    let n = state.len().min(7);
    for (to, v) in all.iter_mut().zip([h.value()].iter().chain(state)) {
        *to = *v;
    }
    let data = cx.new_record(all.get(..=n).unwrap_or_default());
    cx.new_builtin_closure(f, name, length, data).into()
}

/// The record of a [`closure`], and its state: the items count from 1.
fn bound<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<(H<'s>, Data<'s>)> {
    let state = Data::of(cx, args)?;
    let first = state.item(cx, 0u64);
    match Data::from(first) {
        Some(h) => Ok((h, state)),
        None => Err(cx.throw_type_error("ep9_rt: the record of node:http is missing")),
    }
}

/// K of the record.
fn keep_of<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<Local<'s, JsObject>> {
    h.object(cx, It::Keep)
}

/// The `this` of a constructor of the old kind: a new object below `new.target.prototype`, or the one that a
/// child class gave (`OutgoingMessage.call(this)`).
fn this_of<'s>(cx: &mut Cx<'s>, this: Local<'s>, nt: Local<'s>) -> JsResult<Local<'s>> {
    match nt.as_object() {
        Some(nt) => {
            let proto = ep9_vm::IntrinsicId::ObjectPrototype;
            Ok(cx.ordinary_create_from_constructor(nt, proto)?.into())
        }
        None => Ok(this),
    }
}

/// Makes the class `table`, a child of the class at `above`, and puts it and its prototype into the record.
fn make_class<'s>(
    cx: &mut Cx<'s>,
    h: H<'s>,
    table: HostTableFn,
    above: Option<It>,
    (class, proto): (It, Option<It>),
) -> JsResult<Local<'s, JsFunction>> {
    let above = above.and_then(|a| h.item(cx, a).as_function());
    let made = cx.new_host_class(table, h.value(), above)?;
    h.put(cx, class, made)?;
    if let Some(proto) = proto {
        let v = cx.get(made, "prototype")?;
        h.put(cx, proto, v)?;
    }
    Ok(made)
}

/// The error of a name that is not built yet: `name` is that of the text.
#[cold]
fn missing(cx: &mut Cx<'_>, name: &str) -> Throw {
    let text = format!("ep9 has no {name} yet");
    let code = "ERR_METHOD_NOT_IMPLEMENTED";
    errors::coded_error(cx, ErrorKind::Error, &text, code)
}

/// Functions and classes that are not built yet, each with its name in the error.
macro_rules! not_built {
    ($($f:ident $name:literal;)*) => {$(
        pub(super) fn $f<'s>(
            cx: &mut ep9_vm::Cx<'s>,
            _this: ep9_vm::Local<'s>,
            _args: ep9_vm::Args<'s>,
            _nt: ep9_vm::Local<'s>,
        ) -> ep9_vm::JsResult<ep9_vm::Local<'s>> {
            Err($crate::node::http::missing(cx, $name))
        }
    )*};
}
use not_built;

// ---- the module ---------------------------------------------------------------------------------------------

/// `STATUS_CODES` of `lib/_http_server.js`.
const STATUS: &str = "100 Continue;101 Switching Protocols;102 Processing;103 Early Hints;200 OK;201 Created;\
     202 Accepted;203 Non-Authoritative Information;204 No Content;205 Reset Content;\
     206 Partial Content;207 Multi-Status;208 Already Reported;226 IM Used;300 Multiple Choices;\
     301 Moved Permanently;302 Found;303 See Other;304 Not Modified;305 Use Proxy;\
     307 Temporary Redirect;308 Permanent Redirect;400 Bad Request;401 Unauthorized;\
     402 Payment Required;403 Forbidden;404 Not Found;405 Method Not Allowed;406 Not Acceptable;\
     407 Proxy Authentication Required;408 Request Timeout;409 Conflict;410 Gone;\
     411 Length Required;412 Precondition Failed;413 Payload Too Large;414 URI Too Long;\
     415 Unsupported Media Type;416 Range Not Satisfiable;417 Expectation Failed;\
     418 I'm a Teapot;421 Misdirected Request;422 Unprocessable Entity;423 Locked;\
     424 Failed Dependency;425 Too Early;426 Upgrade Required;428 Precondition Required;\
     429 Too Many Requests;431 Request Header Fields Too Large;\
     451 Unavailable For Legal Reasons;500 Internal Server Error;501 Not Implemented;\
     502 Bad Gateway;503 Service Unavailable;504 Gateway Timeout;505 HTTP Version Not Supported;\
     506 Variant Also Negotiates;507 Insufficient Storage;508 Loop Detected;\
     509 Bandwidth Limit Exceeded;510 Not Extended;511 Network Authentication Required";

/// The text of a status of node's list; the empty one for another number.
fn status_name(code: u16) -> &'static str {
    let rows = STATUS.split(';').filter_map(|s| s.split_once(' '));
    let mut found = rows.filter(|(n, _)| n.parse() == Ok(code));
    found.next().map_or("", |(_, text)| text)
}

/// `http.STATUS_CODES`.
fn status_codes<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let o = cx.new_object();
    for (n, name) in STATUS.split(';').filter_map(|s| s.split_once(' ')) {
        let name = text(cx, name)?;
        let n = n.parse::<u64>().unwrap_or(0);
        cx.create_data_property_index_or_throw(o, n, name)?;
    }
    Ok(o.into())
}

/// The names that a program can import from `node:http`, in the order of node.
pub(super) const NAMES: &[&str] = &[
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

fn exports(t: &mut HostTable) {
    t.file("node:http");
    let all = PropAttrs::ALL;
    t.item("_connectionListener", It::ConnectionListener as u32)
        .attrs(all);
    t.item("METHODS", It::Methods as u32).attrs(all);
    t.item("STATUS_CODES", It::StatusCodes as u32).attrs(all);
    t.item("Agent", It::Agent as u32).attrs(all);
    t.item("ClientRequest", It::ClientRequest as u32).attrs(all);
    t.item("IncomingMessage", It::Incoming as u32).attrs(all);
    t.item("OutgoingMessage", It::Outgoing as u32).attrs(all);
    t.item("Server", It::Server as u32).attrs(all);
    t.item("ServerResponse", It::ServerResponse as u32)
        .attrs(all);
    t.method("createServer", 2, server::create_server)
        .attrs(all)
        .constructs();
    t.item("validateHeaderName", It::ValidateName as u32)
        .attrs(all);
    t.item("validateHeaderValue", It::ValidateValue as u32)
        .attrs(all);
    t.method("get", 3, client::get).attrs(all).constructs();
    t.method("request", 3, client::request)
        .attrs(all)
        .constructs();
    t.method("setMaxIdleHTTPParsers", 1, common::set_max_idle)
        .attrs(all);
    t.method("setGlobalProxyFromEnv", 0, client::set_global_proxy)
        .attrs(all)
        .constructs();
    let shown = PropAttrs {
        writable: false,
        enumerable: true,
        configurable: true,
    };
    t.getter("maxHeaderSize", get_max_header_size)
        .named("get")
        .attrs(shown);
    agent::export_global_agent(t);
    t.item("WebSocket", It::WebSocket as u32).attrs(all);
    t.item("CloseEvent", It::CloseEvent as u32).attrs(all);
    t.getter("MessageEvent", get_message_event)
        .named("get")
        .attrs(shown);
}

/// The ids of this folder and the names that a program can import from each.
pub(super) fn names(id: &str) -> Option<&'static [&'static str]> {
    Some(match id {
        "node:http" => NAMES,
        "node:https" => https::NAMES,
        "node:_http_common" => common::NAMES,
        "node:_http_incoming" => incoming::NAMES,
        "node:_http_outgoing" => outgoing::NAMES,
        "node:_http_server" => server::NAMES,
        "node:_http_client" => client::NAMES,
        "node:_http_agent" => agent::NAMES,
        _ => return None,
    })
}

/// Makes the exports of `id`, one of [`names()`].
pub(super) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, id: &str) -> JsResult<Local<'s>> {
    let h = record(cx, k)?;
    let out = cx.new_object();
    let table: HostTableFn = match id {
        "node:_http_common" => {
            common::make_values(cx, h)?;
            common::exports
        }
        "node:_http_incoming" => incoming::exports,
        "node:_http_outgoing" => outgoing::exports,
        _ => {
            make_module_values(cx, h)?;
            match id {
                "node:https" => return https::make(cx, h),
                "node:_http_server" => server::exports,
                "node:_http_client" => client::exports,
                "node:_http_agent" => agent::exports,
                _ => exports,
            }
        }
    };
    cx.define_host_members(out, table, h.value())?;
    Ok(out.into())
}

/// The values that a program with messages alone does not need: made once.
fn make_module_values<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<()> {
    if !h.item(cx, It::StatusCodes).is_undefined() {
        return Ok(());
    }
    server::make_classes(cx, h)?;
    client::make_classes(cx, h)?;
    agent::make_classes(cx, h)?;
    let methods = common::method_names(cx, true)?;
    h.put(cx, It::Methods, methods)?;
    let codes = status_codes(cx)?;
    h.put(cx, It::StatusCodes, codes)
}

/// A connection of `node:http` goes to another process: it leaves its parser and its response here.
pub(super) fn leave_socket<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    socket: Local<'s>,
) -> JsResult<()> {
    let Some(h) = loaded(cx, k)? else {
        return Ok(());
    };
    let p = cx.get_v(socket, "parser")?;
    if !cx.to_boolean(p) || parser::id_of(cx, h, p)?.is_none() {
        return Ok(());
    }
    common::free_parser(cx, h, p, Local::null(), socket)?;
    let response = cx.get_v(socket, "_httpMessage")?;
    if cx.to_boolean(response) {
        let f = cx.get_v(response, "detachSocket")?;
        cx.call(f, response, &[socket])?;
    }
    Ok(())
}

/// The record, if the module is made.
fn loaded<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Option<H<'s>>> {
    Ok(keep::mods_get(cx, k, RECORD)?.and_then(Data::from))
}

/// The record with the symbols, the private names and the classes, made at the first use of an id.
fn record<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<H<'s>> {
    if let Some(h) = loaded(cx, k)? {
        return Ok(h);
    }
    let h = Data::new::<{ ITEMS + TEXTS.len() }>(cx);
    for (i, name) in (ITEMS as u64..).zip(TEXTS) {
        let key = cx.key(name);
        h.put(cx, i, key.value())?;
    }
    h.put(cx, It::Keep, k)?;
    let process = get(cx, k, "node:process")?;
    h.put(cx, It::Process, process)?;
    for (at, name) in [
        (It::KCorked, "corked"),
        (It::KSocket, "kSocket"),
        (It::KChunkedBuffer, "kChunkedBuffer"),
        (It::KChunkedLength, "kChunkedLength"),
        (It::KUniqueHeaders, "kUniqueHeaders"),
        (It::KBytesWritten, "kBytesWritten"),
        (It::KErrored, "errored"),
        (It::KWritableFinished, "kWritableFinished"),
        (It::KEndCallbacks, "kEndCallbacks"),
        (It::KFlushError, "kFlushError"),
        (It::KHighWaterMark, "kHighWaterMark"),
        (It::KRejectBody, "kRejectNonStandardBodyWrites"),
        (It::KOutHeaders, "kOutHeaders"),
        (It::KNeedDrain, "kNeedDrain"),
        (It::KHeaders, "kHeaders"),
        (It::KHeadersDistinct, "kHeadersDistinct"),
        (It::KHeadersCount, "kHeadersCount"),
        (It::KTrailers, "kTrailers"),
        (It::KTrailersDistinct, "kTrailersDistinct"),
        (It::KTrailersCount, "kTrailersCount"),
        (It::KAbortController, "kAbortController"),
        (It::KAbortSocket, "kAbortSignalSocket"),
        (It::KAbortListener, "kAbortSignalListener"),
        (It::KAbortDetached, "kAbortSignalDetached"),
        (It::KAttachAbort, "kAttachAbortSignal"),
        (It::KDetachAbort, "kDetachAbortSignal"),
        (It::KSkipPending, "SkipPendingData"),
        (It::KIncomingMessage, "IncomingMessage"),
    ] {
        let name = cx.new_string(name)?;
        let symbol = cx.new_symbol(name)?;
        h.put(cx, at, symbol)?;
    }
    for (at, name) in [
        (It::PId, "#id"),
        (It::PList, "#list"),
        (It::PKept, "#kept"),
        (It::PHandle, "#handle"),
    ] {
        let name = cx.new_private_name(name);
        h.put(cx, at, name.value())?;
    }
    let listed = cx.new_array();
    h.put(cx, It::Listed, listed)?;
    let names = common::new_names(cx);
    h.put(cx, It::Names, names)?;
    let stream = get(cx, k, "node:stream")?;
    h.put(cx, It::Stream, stream)?;
    let readable = read(cx, stream, "Readable")?;
    h.put(cx, It::Readable, readable)?;
    for (at, name) in [
        (It::GetHighWaterMark, "getDefaultHighWaterMark"),
        (It::Finished, "finished"),
        (It::ToBuffer, "_uint8ArrayToBuffer"),
    ] {
        let f = read(cx, stream, name)?;
        h.put(cx, at, f)?;
    }
    let crlf = super::buffer::new_buffer(cx, k, b"\r\n")?;
    h.put(cx, It::Crlf, crlf)?;
    parser::make_classes(cx, h)?;
    incoming::make(cx, h)?;
    outgoing::make(cx, h)?;
    common::make_pool(cx, h)?;
    keep::mods_set(cx, k, RECORD, h.value())?;
    Ok(h)
}

/// `http.maxHeaderSize`: the value of `--max-http-header-size`.
fn get_max_header_size<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let v = h.item(cx, It::MaxHeaderSize);
    if !v.is_undefined() {
        return Ok(v);
    }
    let v = Local::number(parser::max_header_size(&*super::shared(cx)?) as f64);
    h.put(cx, It::MaxHeaderSize, v)?;
    Ok(v)
}

/// `http.MessageEvent`: the class of the global, also when a program wrote the global.
fn get_message_event<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = H::of(cx, &args)?;
    let k = keep_of(cx, h)?;
    let record = get(cx, k, event_target::MESSAGE_EVENT)?;
    read(cx, record, "MessageEvent")
}

/// `utcDate()`: the text of the `Date` header, one for each second.
fn utc_date<'s>(cx: &mut Cx<'s>, h: H<'s>) -> JsResult<Local<'s>> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let seconds = now.map_or(0, |d| d.as_secs());
    let is_new = h.item(cx, It::DateSecond).as_number() != Some(seconds as f64);
    if is_new {
        let date = cx.new_string_latin1(&ep9_http::imf_fixdate(seconds))?;
        h.put(cx, It::Date, date)?;
        h.put(cx, It::DateSecond, Local::number(seconds as f64))?;
    }
    Ok(h.item(cx, It::Date))
}

// ---- the entries of 'http' for an observer of node:perf_hooks --------------------------------------------

/// `{ [part]: { .. } }`.
fn perf_part<'s>(
    cx: &mut Cx<'s>,
    part: &str,
    fields: [(&str, Local<'s>); 3],
) -> JsResult<Local<'s, JsObject>> {
    let (o, inner) = (cx.new_object(), cx.new_object());
    for (name, v) in fields {
        cx.create_data_property_or_throw(inner, name, v)?;
    }
    cx.create_data_property_or_throw(o, part, inner)?;
    Ok(o)
}

/// Adds `res: { statusCode, statusMessage, headers }` to `detail`.
fn perf_answer<'s>(
    cx: &mut Cx<'s>,
    detail: Local<'s, JsObject>,
    [status, message, headers]: [Local<'s>; 3],
) -> JsResult<()> {
    let names = ["statusCode", "statusMessage", "headers"];
    let inner = cx.new_object();
    for (name, v) in names.into_iter().zip([status, message, headers]) {
        cx.create_data_property_or_throw(inner, name, v)?;
    }
    cx.create_data_property_or_throw(detail, "res", inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_has_its_name() {
        assert_eq!(status_name(200), "OK");
        assert_eq!(status_name(431), "Request Header Fields Too Large");
        assert_eq!(status_name(299), "");
    }

    #[test]
    fn each_status_has_a_number_and_a_text() {
        assert_eq!(STATUS.split(';').count(), 63);
        let is_good = |s: &str| {
            s.split_once(' ').is_some_and(|(n, text)| {
                n.parse::<u16>().is_ok_and(|n| n < 600) && !text.is_empty()
            })
        };
        assert!(STATUS.split(';').all(is_good));
    }
}
