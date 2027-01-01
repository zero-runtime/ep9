//! The names of `node:http`, `node:https`, `node:http2` and `node:tls`, from the sources of node v24.22.1 (MIT). No body is built: a call throws an error with the
//! name of the function. A program that only imports them starts.
//!
//! ```text
//!  make(id) ─► a record: K, the name of the module, then the value of each name that is no function
//!           ─► a table of host functions (`ep9_vm::HostTable`), which takes its names from the list
//! ```
//!
//! Real: the constants, `STATUS_CODES`, `METHODS`, `maxHeaderSize`, `MessageEvent` (the class of the global).
//! A name with a capital is a class that throws at `new`. Each list is one
//! text, read at the first use: a table of pointers costs time at each start of the program.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::sync::OnceLock;

use ep9_vm::{Args, Cx, ErrorKind, HostTable, HostTableFn, JsObject, JsResult, Local};

use super::crypto::calls::{self, own_name};
use super::crypto::data::Data;
use super::crypto::lists::{parts, words};
use super::crypto::webcrypto::no_call;
use super::{coded_error, event_target, get};

/// The modules, in the order of [`LISTS`].
const MODULES: [&str; 4] = ["http", "https", "http2", "tls"];

/// The names that a program can import from each module: made at the first use of the module.
static LISTS: [OnceLock<Box<[&str]>>; 4] = [const { OnceLock::new() }; 4];

/// [`LISTS`] as they are written.
const NAMES: [&str; 4] = [HTTP, HTTPS, HTTP2, TLS];

const HTTP: &str = "_connectionListener METHODS STATUS_CODES Agent ClientRequest IncomingMessage OutgoingMessage \
     Server ServerResponse createServer validateHeaderName validateHeaderValue get request \
     setMaxIdleHTTPParsers setGlobalProxyFromEnv maxHeaderSize WebSocket CloseEvent MessageEvent";
const HTTPS: &str = "Agent Server createServer get request";
const HTTP2: &str = "connect createServer createSecureServer getDefaultSettings getPackedSettings \
     getUnpackedSettings performServerHandshake sensitiveHeaders Http2ServerRequest \
     Http2ServerResponse";
const TLS: &str = "CLIENT_RENEG_LIMIT CLIENT_RENEG_WINDOW DEFAULT_ECDH_CURVE DEFAULT_MIN_VERSION \
     DEFAULT_MAX_VERSION getCiphers getCertificateCompressionAlgorithms getCACertificates \
     setDefaultCACertificates convertALPNProtocols checkServerIdentity createSecureContext \
     SecureContext TLSSocket Server createServer connect";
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
const METHODS: &str = "ACL BIND CHECKOUT CONNECT COPY DELETE GET HEAD LINK LOCK M-SEARCH MERGE MKACTIVITY MKCALENDAR \
     MKCOL MOVE NOTIFY OPTIONS PATCH POST PROPFIND PROPPATCH PURGE PUT QUERY REBIND REPORT SEARCH \
     SOURCE SUBSCRIBE TRACE UNBIND UNLINK UNLOCK UNSUBSCRIBE";

/// The place of the module `id` in [`MODULES`].
fn place_of(id: &str) -> Option<usize> {
    let name = id.strip_prefix("node:")?;
    MODULES.iter().position(|m| *m == name)
}

/// The names of the module `id` that a program can import, or `None` for another module.
pub(super) fn names(id: &str) -> Option<&'static [&'static str]> {
    let i = place_of(id)?;
    let (made, list) = (LISTS.get(i)?, NAMES.get(i)?);
    Some(made.get_or_init(|| words(list).collect::<Box<[&str]>>()))
}

/// The items of a record; the values of the names come after them, by the place of the name.
const KEEP: u64 = 0;
/// The name of the module in an error text.
const MODULE: u64 = 1;
const VALUES: u64 = 2;

/// Makes the exports of the module `id` with the names `names`.
pub(super) fn make<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: &str,
    names: &[&'static str],
) -> JsResult<Local<'s>> {
    let tables: [HostTableFn; 4] = [http, https, http2, tls];
    let place = place_of(id);
    let (Some(module), Some(table)) = (
        place.and_then(|i| MODULES.get(i)),
        place.and_then(|i| tables.get(i)),
    ) else {
        return Err(calls::type_error(
            cx,
            "ep9_rt: no list of names for this module",
        ));
    };
    let exports = build(cx, k, module, module, &mut names.iter().copied(), *table)?;
    Ok(exports.into())
}

/// An object with the members of `table`, whose names are `names` of `module`. `label` is the module in an
/// error text.
fn build<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    label: &str,
    module: &str,
    names: &mut dyn Iterator<Item = &'static str>,
    table: HostTableFn,
) -> JsResult<Local<'s, JsObject>> {
    let data = Data::new::<{ VALUES as usize }>(cx);
    data.put(cx, KEEP, k)?;
    let label = calls::text(cx, label)?;
    data.put(cx, MODULE, label)?;
    for (i, name) in (VALUES..).zip(names) {
        if kind_of(name) == Kind::Item {
            let v = match class_of(module, name) {
                Some(class) => cx.new_host_class(class, data.value(), None)?.into(),
                None => value_of(cx, module, name)?,
            };
            data.put(cx, i, v)?;
        }
    }
    let o = cx.new_object();
    cx.define_host_members(o, table, data.value())?;
    Ok(o)
}

// ---- the tables ------------------------------------------------------------------------------------

/// What a name is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A function that throws.
    Function,
    /// `MessageEvent`: a getter, as in node, so its class is not made before a program reads it.
    Late,
    /// A class that throws or a value: an item of the record.
    Item,
}

fn kind_of(name: &str) -> Kind {
    match name {
        "MessageEvent" => Kind::Late,
        "maxHeaderSize" | "sensitiveHeaders" => Kind::Item,
        // (`Agent`)
        _ if name.starts_with(|c: char| c.is_ascii_uppercase()) => Kind::Item,
        _ => Kind::Function,
    }
}

/// The members with the names `names` of the module `file`.
fn members(t: &mut HostTable, file: &'static str, names: &mut dyn Iterator<Item = &'static str>) {
    t.file(file);
    for (i, name) in (VALUES as u32..).zip(names) {
        match kind_of(name) {
            Kind::Function => t.method(name, 0, no_function).constructs(),
            Kind::Late => t.getter(name, message_event).named("get"),
            Kind::Item => t.item(name, i),
        }
        .enumerable();
    }
}

fn http(t: &mut HostTable) {
    members(t, "node:http", &mut words(HTTP));
    t.getter("globalAgent", no_global_agent).named("get");
}

fn https(t: &mut HostTable) {
    members(t, "node:https", &mut words(HTTPS));
    t.getter("globalAgent", no_global_agent).named("get");
}

fn http2(t: &mut HostTable) {
    members(t, "node:http2", &mut words(HTTP2));
    t.getter("constants", no_constants).named("get");
}

fn tls(t: &mut HostTable) {
    members(t, "node:tls", &mut words(TLS));
    t.getter("rootCertificates", no_certificates).named("get");
    t.getter("DEFAULT_CIPHERS", no_ciphers).named("get");
}

/// The table of each class: a table has its own function, whose address names it.
macro_rules! classes {
    ($($module:literal $file:literal: $($class:literal)*;)*) => {
        fn class_of(module: &str, name: &str) -> Option<HostTableFn> {
            Some(match (module, name) {
                $($(($module, $class) => |t| {
                    t.file($file);
                    t.class($class, 0, no_class);
                },)*)*
                _ => return None,
            })
        }

        /// Each class with its module.
        #[cfg(test)]
        const CLASSES: &[(&str, &str)] = &[$($(($module, $class),)*)*];
    };
}

classes! {
    "http" "node:http": "Agent" "ClientRequest" "IncomingMessage" "OutgoingMessage" "Server"
        "ServerResponse" "WebSocket" "CloseEvent";
    "https" "node:https": "Agent" "Server";
    "http2" "node:http2": "Http2ServerRequest" "Http2ServerResponse";
    "tls" "node:tls": "SecureContext" "TLSSocket" "Server";
}

// ---- the values -------------------------------------------------------------------------------------

/// The value of the name `name` of `module`, which is no function and no class.
fn value_of<'s>(cx: &mut Cx<'s>, module: &str, name: &str) -> JsResult<Local<'s>> {
    let text = match (module, name) {
        ("http", "maxHeaderSize") => return Ok(Local::int32(16384)),
        ("http", "METHODS") => {
            return Ok(calls::texts(cx, &mut words(METHODS))?.into());
        }
        ("http", "STATUS_CODES") => {
            let o = cx.new_object();
            for (n, text) in parts(STATUS, b';').filter_map(|s| s.split_once(' ')) {
                let text = calls::text(cx, text)?;
                let n = n.parse::<u64>().unwrap_or(0);
                cx.create_data_property_index_or_throw(o, n, text)?;
            }
            return Ok(o.into());
        }
        ("http2", "sensitiveHeaders") => {
            let text = calls::text(cx, name)?;
            return Ok(cx.new_symbol(text)?.into());
        }
        ("tls", "CLIENT_RENEG_LIMIT") => return Ok(Local::int32(3)),
        ("tls", "CLIENT_RENEG_WINDOW") => return Ok(Local::int32(600)),
        ("tls", "DEFAULT_ECDH_CURVE") => "auto",
        ("tls", "DEFAULT_MIN_VERSION") => "TLSv1.2",
        ("tls", "DEFAULT_MAX_VERSION") => "TLSv1.3",
        _ => {
            return Err(calls::type_error(
                cx,
                "ep9_rt: a name of a module with no value",
            ));
        }
    };
    calls::text(cx, text)
}

/// `http.MessageEvent`: the class of the global, also when a program wrote the global.
fn message_event<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = Data::of(cx, &args)?.object(cx, KEEP)?;
    let record = get(cx, k, event_target::MESSAGE_EVENT)?;
    calls::read(cx, record, "MessageEvent")
}

// ---- what is not built ------------------------------------------------------------------------------

/// `throw new ERR_METHOD_NOT_IMPLEMENTED(..)` for the name `name` of the module of `data`.
fn missing<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    before: &str,
    name: &str,
    after: &str,
) -> JsResult<Local<'s>> {
    let module = data.item(cx, MODULE);
    let module = cx.to_rust_string(module)?;
    let text = format!("ep9 has no {before}{module}.{name}{after} yet");
    let code = "ERR_METHOD_NOT_IMPLEMENTED";
    Err(coded_error(cx, ErrorKind::Error, &text, code))
}

fn no_function<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (data, name) = (Data::of(cx, &args)?, own_name(cx, &args)?);
    missing(cx, data, "", &name, "()")
}

fn no_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(no_call(cx, &args));
    }
    let (data, name) = (Data::of(cx, &args)?, own_name(cx, &args)?);
    missing(cx, data, "class ", &name, "")
}

/// A getter for a value with work behind it: no named export, and not enumerable (node: it is), so a copy of
/// the module does not read it.
macro_rules! no_value {
    ($($f:ident $name:literal;)*) => {$(
        fn $f<'s>(
            cx: &mut Cx<'s>,
            _this: Local<'s>,
            args: Args<'s>,
            _nt: Local<'s>,
        ) -> JsResult<Local<'s>> {
            let data = Data::of(cx, &args)?;
            missing(cx, data, "", $name, "")
        }
    )*};
}

no_value! {
    no_global_agent "globalAgent";
    no_constants "constants";
    no_certificates "rootCertificates";
    no_ciphers "DEFAULT_CIPHERS";
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// Each class of the macro is a name of its module, and each name with a capital that has no class has a
    /// value ([`value_of`] knows it).
    #[test]
    fn each_name_has_a_kind() {
        for (module, class) in CLASSES {
            let names = names(&format!("node:{module}")).unwrap();
            assert!(names.contains(class) && kind_of(class) == Kind::Item);
        }
        let mut values: Vec<String> = Vec::new();
        for module in MODULES {
            for name in names(&format!("node:{module}")).unwrap() {
                let is_item = kind_of(name) == Kind::Item;
                if is_item && class_of(module, name).is_none() {
                    values.push(format!("{module}.{name}"));
                }
            }
        }
        assert_eq!(
            values.join(" "),
            "http.METHODS http.STATUS_CODES http.maxHeaderSize http2.sensitiveHeaders \
             tls.CLIENT_RENEG_LIMIT tls.CLIENT_RENEG_WINDOW tls.DEFAULT_ECDH_CURVE \
             tls.DEFAULT_MIN_VERSION tls.DEFAULT_MAX_VERSION"
        );
        assert!(names("node:dgram").is_none() && names("http").is_none());
    }

    #[test]
    fn the_lists_are_read_as_they_are_written() {
        assert_eq!(STATUS.split(';').count(), 63);
        assert!(STATUS.split(';').all(|s| {
            s.split_once(' ').is_some_and(|(n, text)| {
                n.parse::<u16>().is_ok_and(|n| n < 600) && !text.is_empty()
            })
        }));
        assert_eq!(words(METHODS).count(), 35);
    }
}
