//! The names of `node:https`, `node:http2` and `node:tls`, from the sources of node v24.22.1 (MIT). No body is built: a
//! call throws an error with the name of the function. A program that only imports them starts.
//!
//! ```text
//!  make(id) ─► a record: K, the name of the module, then the value of each name that is no function
//!           ─► a table of host functions (`ep9_vm::HostTable`), which takes its names from the list
//! ```
//!
//! Real: the constants. A name with a capital is a class that throws at `new`. Each list is one text, read at the
//! first use: a table of pointers costs time at each start of the program.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::sync::OnceLock;

use ep9_vm::{
    Args, Cx, ErrorKind, HostTable, HostTableFn, JsObject, JsResult, Local, PropertyDescriptor,
};

use super::coded_error;
use super::crypto::calls::{self, own_name};
use super::crypto::data::Data;
use super::crypto::lists::{define_numbers, numbers, words};
use super::crypto::webcrypto::no_call;

/// The modules, in the order of [`LISTS`].
const MODULES: [&str; 3] = ["https", "http2", "tls"];

/// The names that a program can import from each module: made at the first use of the module.
static LISTS: [OnceLock<Box<[&str]>>; 3] = [const { OnceLock::new() }; 3];

/// [`LISTS`] as they are written.
const NAMES: [&str; 3] = [HTTPS, HTTP2, TLS];

const HTTPS: &str = "Agent Server createServer get request";
const HTTP2: &str = "connect constants createServer createSecureServer getDefaultSettings \
     getPackedSettings getUnpackedSettings performServerHandshake sensitiveHeaders \
     Http2ServerRequest Http2ServerResponse";
const TLS: &str = "CLIENT_RENEG_LIMIT CLIENT_RENEG_WINDOW DEFAULT_ECDH_CURVE DEFAULT_MIN_VERSION \
     DEFAULT_MAX_VERSION getCiphers getCertificateCompressionAlgorithms getCACertificates \
     setDefaultCACertificates convertALPNProtocols checkServerIdentity createSecureContext \
     SecureContext TLSSocket Server createServer connect";
/// The first part of `http2.constants`.
const HTTP2_NUMBERS: &str = "NGHTTP2_ERR_FRAME_SIZE_ERROR=-522 NGHTTP2_SESSION_SERVER=0 NGHTTP2_SESSION_CLIENT=1 \
     NGHTTP2_STREAM_STATE_IDLE=1 NGHTTP2_STREAM_STATE_OPEN=2 NGHTTP2_STREAM_STATE_RESERVED_LOCAL=3 \
     NGHTTP2_STREAM_STATE_RESERVED_REMOTE=4 NGHTTP2_STREAM_STATE_HALF_CLOSED_LOCAL=5 \
     NGHTTP2_STREAM_STATE_HALF_CLOSED_REMOTE=6 NGHTTP2_STREAM_STATE_CLOSED=7 NGHTTP2_FLAG_NONE=0 \
     NGHTTP2_FLAG_END_STREAM=1 NGHTTP2_FLAG_END_HEADERS=4 NGHTTP2_FLAG_ACK=1 NGHTTP2_FLAG_PADDED=8 \
     NGHTTP2_FLAG_PRIORITY=32 DEFAULT_SETTINGS_HEADER_TABLE_SIZE=4096 DEFAULT_SETTINGS_ENABLE_PUSH=1 \
     DEFAULT_SETTINGS_MAX_CONCURRENT_STREAMS=4294967295 DEFAULT_SETTINGS_INITIAL_WINDOW_SIZE=65535 \
     DEFAULT_SETTINGS_MAX_FRAME_SIZE=16384 DEFAULT_SETTINGS_MAX_HEADER_LIST_SIZE=65535 \
     DEFAULT_SETTINGS_ENABLE_CONNECT_PROTOCOL=0 MAX_MAX_FRAME_SIZE=16777215 MIN_MAX_FRAME_SIZE=16384 \
     MAX_INITIAL_WINDOW_SIZE=2147483647 NGHTTP2_SETTINGS_HEADER_TABLE_SIZE=1 NGHTTP2_SETTINGS_ENABLE_PUSH=2 \
     NGHTTP2_SETTINGS_MAX_CONCURRENT_STREAMS=3 NGHTTP2_SETTINGS_INITIAL_WINDOW_SIZE=4 \
     NGHTTP2_SETTINGS_MAX_FRAME_SIZE=5 NGHTTP2_SETTINGS_MAX_HEADER_LIST_SIZE=6 \
     NGHTTP2_SETTINGS_ENABLE_CONNECT_PROTOCOL=8 PADDING_STRATEGY_NONE=0 PADDING_STRATEGY_ALIGNED=1 \
     PADDING_STRATEGY_MAX=2 PADDING_STRATEGY_CALLBACK=1 NGHTTP2_NO_ERROR=0 NGHTTP2_PROTOCOL_ERROR=1 \
     NGHTTP2_INTERNAL_ERROR=2 NGHTTP2_FLOW_CONTROL_ERROR=3 NGHTTP2_SETTINGS_TIMEOUT=4 NGHTTP2_STREAM_CLOSED=5 \
     NGHTTP2_FRAME_SIZE_ERROR=6 NGHTTP2_REFUSED_STREAM=7 NGHTTP2_CANCEL=8 NGHTTP2_COMPRESSION_ERROR=9 \
     NGHTTP2_CONNECT_ERROR=10 NGHTTP2_ENHANCE_YOUR_CALM=11 NGHTTP2_INADEQUATE_SECURITY=12 \
     NGHTTP2_HTTP_1_1_REQUIRED=13 NGHTTP2_DEFAULT_WEIGHT=16";
/// `HTTP2_HEADER_ACCEPT_RANGES` is "accept-ranges"; the first six begin with a colon.
const HTTP2_HEADERS: &str = "STATUS METHOD AUTHORITY SCHEME PATH PROTOCOL ACCEPT_ENCODING ACCEPT_LANGUAGE \
     ACCEPT_RANGES ACCEPT ACCESS_CONTROL_ALLOW_CREDENTIALS ACCESS_CONTROL_ALLOW_HEADERS ACCESS_CONTROL_ALLOW_METHODS \
     ACCESS_CONTROL_ALLOW_ORIGIN ACCESS_CONTROL_EXPOSE_HEADERS ACCESS_CONTROL_REQUEST_HEADERS \
     ACCESS_CONTROL_REQUEST_METHOD AGE AUTHORIZATION CACHE_CONTROL CONNECTION CONTENT_DISPOSITION CONTENT_ENCODING \
     CONTENT_LENGTH CONTENT_TYPE COOKIE DATE ETAG FORWARDED HOST IF_MODIFIED_SINCE IF_NONE_MATCH IF_RANGE \
     LAST_MODIFIED LINK LOCATION RANGE REFERER SERVER SET_COOKIE STRICT_TRANSPORT_SECURITY TRANSFER_ENCODING TE \
     UPGRADE_INSECURE_REQUESTS UPGRADE USER_AGENT VARY X_CONTENT_TYPE_OPTIONS X_FRAME_OPTIONS KEEP_ALIVE \
     PROXY_CONNECTION X_XSS_PROTECTION ALT_SVC CONTENT_SECURITY_POLICY EARLY_DATA EXPECT_CT ORIGIN PURPOSE \
     TIMING_ALLOW_ORIGIN X_FORWARDED_FOR PRIORITY ACCEPT_CHARSET ACCESS_CONTROL_MAX_AGE ALLOW CONTENT_LANGUAGE \
     CONTENT_LOCATION CONTENT_MD5 CONTENT_RANGE DNT EXPECT EXPIRES FROM IF_MATCH IF_UNMODIFIED_SINCE MAX_FORWARDS \
     PREFER PROXY_AUTHENTICATE PROXY_AUTHORIZATION REFRESH RETRY_AFTER TRAILER TK VIA WARNING WWW_AUTHENTICATE \
     HTTP2_SETTINGS";
/// `HTTP2_METHOD_VERSION_CONTROL` is "VERSION-CONTROL".
const HTTP2_METHODS: &str = "ACL BASELINE_CONTROL BIND CHECKIN CHECKOUT CONNECT COPY DELETE GET HEAD LABEL LINK LOCK \
     MERGE MKACTIVITY MKCALENDAR MKCOL MKREDIRECTREF MKWORKSPACE MOVE OPTIONS ORDERPATCH PATCH POST PRI PROPFIND \
     PROPPATCH PUT REBIND REPORT SEARCH TRACE UNBIND UNCHECKOUT UNLINK UNLOCK UPDATE UPDATEREDIRECTREF \
     VERSION_CONTROL";
/// `HTTP_STATUS_OK` is 200.
const HTTP2_STATUSES: &str = "CONTINUE=100 SWITCHING_PROTOCOLS=101 PROCESSING=102 EARLY_HINTS=103 OK=200 CREATED=201 \
     ACCEPTED=202 NON_AUTHORITATIVE_INFORMATION=203 NO_CONTENT=204 RESET_CONTENT=205 PARTIAL_CONTENT=206 \
     MULTI_STATUS=207 ALREADY_REPORTED=208 IM_USED=226 MULTIPLE_CHOICES=300 MOVED_PERMANENTLY=301 FOUND=302 \
     SEE_OTHER=303 NOT_MODIFIED=304 USE_PROXY=305 TEMPORARY_REDIRECT=307 PERMANENT_REDIRECT=308 BAD_REQUEST=400 \
     UNAUTHORIZED=401 PAYMENT_REQUIRED=402 FORBIDDEN=403 NOT_FOUND=404 METHOD_NOT_ALLOWED=405 NOT_ACCEPTABLE=406 \
     PROXY_AUTHENTICATION_REQUIRED=407 REQUEST_TIMEOUT=408 CONFLICT=409 GONE=410 LENGTH_REQUIRED=411 \
     PRECONDITION_FAILED=412 PAYLOAD_TOO_LARGE=413 URI_TOO_LONG=414 UNSUPPORTED_MEDIA_TYPE=415 \
     RANGE_NOT_SATISFIABLE=416 EXPECTATION_FAILED=417 TEAPOT=418 MISDIRECTED_REQUEST=421 UNPROCESSABLE_ENTITY=422 \
     LOCKED=423 FAILED_DEPENDENCY=424 TOO_EARLY=425 UPGRADE_REQUIRED=426 PRECONDITION_REQUIRED=428 \
     TOO_MANY_REQUESTS=429 REQUEST_HEADER_FIELDS_TOO_LARGE=431 UNAVAILABLE_FOR_LEGAL_REASONS=451 \
     INTERNAL_SERVER_ERROR=500 NOT_IMPLEMENTED=501 BAD_GATEWAY=502 SERVICE_UNAVAILABLE=503 GATEWAY_TIMEOUT=504 \
     HTTP_VERSION_NOT_SUPPORTED=505 VARIANT_ALSO_NEGOTIATES=506 INSUFFICIENT_STORAGE=507 LOOP_DETECTED=508 \
     BANDWIDTH_LIMIT_EXCEEDED=509 NOT_EXTENDED=510 NETWORK_AUTHENTICATION_REQUIRED=511";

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
    let tables: [HostTableFn; 3] = [https, http2, tls];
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
    /// A class that throws or a value: an item of the record.
    Item,
}

fn kind_of(name: &str) -> Kind {
    match name {
        "sensitiveHeaders" | "constants" => Kind::Item,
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
            Kind::Item => t.item(name, i),
        }
        .enumerable();
    }
}

fn https(t: &mut HostTable) {
    members(t, "node:https", &mut words(HTTPS));
    t.getter("globalAgent", no_global_agent).named("get");
}

fn http2(t: &mut HostTable) {
    members(t, "node:http2", &mut words(HTTP2));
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
    "https" "node:https": "Agent" "Server";
    "http2" "node:http2": "Http2ServerRequest" "Http2ServerResponse";
    "tls" "node:tls": "SecureContext" "TLSSocket" "Server";
}

// ---- the values -------------------------------------------------------------------------------------

/// `http2.constants`: numbers, and texts that follow from their names.
fn http2_constants<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object();
    let fixed = |value: Local<'s>| PropertyDescriptor::data(value, false, true, false);
    define_numbers(cx, o, &mut numbers(HTTP2_NUMBERS), true)?;
    for (i, name) in words(HTTP2_HEADERS).enumerate() {
        let colon = if i < 6 { ":" } else { "" };
        let value = format!("{colon}{}", name.to_ascii_lowercase().replace('_', "-"));
        let value = calls::text(cx, &value)?;
        cx.define_property_or_throw(o, format!("HTTP2_HEADER_{name}").as_str(), fixed(value))?;
    }
    for name in words(HTTP2_METHODS) {
        let value = calls::text(cx, &name.replace('_', "-"))?;
        cx.define_property_or_throw(o, format!("HTTP2_METHOD_{name}").as_str(), fixed(value))?;
    }
    for (name, value) in numbers(HTTP2_STATUSES) {
        let value = Local::number(value);
        cx.define_property_or_throw(o, format!("HTTP_STATUS_{name}").as_str(), fixed(value))?;
    }
    Ok(o)
}

/// The value of the name `name` of `module`, which is no function and no class.
fn value_of<'s>(cx: &mut Cx<'s>, module: &str, name: &str) -> JsResult<Local<'s>> {
    let text = match (module, name) {
        ("http2", "sensitiveHeaders") => {
            let text = calls::text(cx, name)?;
            return Ok(cx.new_symbol(text)?.into());
        }
        ("http2", "constants") => return Ok(http2_constants(cx)?.into()),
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
            "http2.constants http2.sensitiveHeaders tls.CLIENT_RENEG_LIMIT tls.CLIENT_RENEG_WINDOW tls.DEFAULT_ECDH_CURVE \
             tls.DEFAULT_MIN_VERSION tls.DEFAULT_MAX_VERSION"
        );
        assert!(names("node:dgram").is_none() && names("https").is_none());
    }
}
