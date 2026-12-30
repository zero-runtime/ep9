//! The names of `node:http`, `node:https`, `node:http2`, `node:net`, `node:tls`, `node:dns` and
//! `node:zlib`, from the sources of node v24.22.1 (MIT). No body is built: a call throws an error with the
//! name of the function. A program that only imports them starts.
//!
//! ```text
//!  make(id) ─► a record: K, the name of the module, then the value of each name that is no function
//!           ─► a table of host functions (`ep9_vm::HostTable`), which takes its names from the list
//! ```
//!
//! Real: the constants, `STATUS_CODES`, `METHODS`, `maxHeaderSize`, `MessageEvent` (the class of the global)
//! and `net.isIP`, `isIPv4`, `isIPv6`. A name with a capital is a class that throws at `new`. Each list is one
//! text, read at the first use: a table of pointers costs time at each start of the program.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::OnceLock;

use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, HostTable, HostTableFn, JsObject, JsResult, JsStr, Local,
    PropAttrs, PropertyDescriptor,
};

use super::crypto::calls::{self, own_name};
use super::crypto::checks;
use super::crypto::data::Data;
use super::crypto::lists::{define_numbers, numbers, parts, words};
use super::crypto::webcrypto::no_call;
use super::{coded_error, event_target, get};

/// The modules, in the order of [`LISTS`].
const MODULES: [&str; 7] = ["http", "https", "http2", "net", "tls", "dns", "zlib"];

/// The names that a program can import from each module: made at the first use of the module.
static LISTS: [OnceLock<Box<[&str]>>; 7] = [const { OnceLock::new() }; 7];

/// [`LISTS`] as they are written.
const NAMES: [&str; 7] = [HTTP, HTTPS, HTTP2, NET, TLS, DNS, ZLIB];

const HTTP: &str = "_connectionListener METHODS STATUS_CODES Agent ClientRequest IncomingMessage OutgoingMessage \
     Server ServerResponse createServer validateHeaderName validateHeaderValue get request \
     setMaxIdleHTTPParsers setGlobalProxyFromEnv maxHeaderSize WebSocket CloseEvent MessageEvent";
const HTTPS: &str = "Agent Server createServer get request";
const HTTP2: &str = "connect createServer createSecureServer getDefaultSettings getPackedSettings \
     getUnpackedSettings performServerHandshake sensitiveHeaders Http2ServerRequest \
     Http2ServerResponse";
const NET: &str = "_createServerHandle _normalizeArgs _TransferredBoundSocket BlockList SocketAddress \
     BoundSocket connect createConnection createServer isIP isIPv4 isIPv6 Server Socket Stream \
     getDefaultAutoSelectFamily setDefaultAutoSelectFamily \
     getDefaultAutoSelectFamilyAttemptTimeout setDefaultAutoSelectFamilyAttemptTimeout";
const TLS: &str = "CLIENT_RENEG_LIMIT CLIENT_RENEG_WINDOW DEFAULT_ECDH_CURVE DEFAULT_MIN_VERSION \
     DEFAULT_MAX_VERSION getCiphers getCertificateCompressionAlgorithms getCACertificates \
     setDefaultCACertificates convertALPNProtocols checkServerIdentity createSecureContext \
     SecureContext TLSSocket Server createServer connect";
const DNS: &str = "lookup lookupService Resolver getDefaultResultOrder setDefaultResultOrder setServers \
     ADDRCONFIG ALL V4MAPPED NODATA FORMERR SERVFAIL NOTFOUND NOTIMP REFUSED BADQUERY BADNAME \
     BADFAMILY BADRESP CONNREFUSED TIMEOUT EOF FILE NOMEM DESTRUCTION BADSTR BADFLAGS NONAME \
     BADHINTS NOTINITIALIZED LOADIPHLPAPI ADDRGETNETWORKPARAMS CANCELLED getServers resolve \
     resolve4 resolve6 resolveAny resolveCaa resolveCname resolveMx resolveNaptr resolveNs \
     resolvePtr resolveSoa resolveSrv resolveTlsa resolveTxt reverse promises";
const ZLIB: &str = "crc32 Deflate Inflate Gzip Gunzip DeflateRaw InflateRaw Unzip BrotliCompress BrotliDecompress \
     ZstdCompress ZstdDecompress deflate deflateSync gzip gzipSync deflateRaw deflateRawSync unzip \
     unzipSync inflate inflateSync gunzip gunzipSync inflateRaw inflateRawSync brotliCompress \
     brotliCompressSync brotliDecompress brotliDecompressSync zstdCompress zstdCompressSync \
     zstdDecompress zstdDecompressSync createDeflate createInflate createDeflateRaw \
     createInflateRaw createGzip createGunzip createUnzip createBrotliCompress \
     createBrotliDecompress createZstdCompress createZstdDecompress constants codes";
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

const ZLIB_CODES: &str = "Z_OK=0 Z_STREAM_END=1 Z_NEED_DICT=2 Z_ERRNO=-1 Z_STREAM_ERROR=-2 Z_DATA_ERROR=-3 \
     Z_MEM_ERROR=-4 Z_BUF_ERROR=-5 Z_VERSION_ERROR=-6";
const ZLIB_CONSTANTS: &str = "Z_NO_FLUSH=0 Z_PARTIAL_FLUSH=1 Z_SYNC_FLUSH=2 Z_FULL_FLUSH=3 Z_FINISH=4 Z_BLOCK=5 Z_OK=0 \
     Z_STREAM_END=1 Z_NEED_DICT=2 Z_ERRNO=-1 Z_STREAM_ERROR=-2 Z_DATA_ERROR=-3 Z_MEM_ERROR=-4 \
     Z_BUF_ERROR=-5 Z_VERSION_ERROR=-6 Z_NO_COMPRESSION=0 Z_BEST_SPEED=1 Z_BEST_COMPRESSION=9 \
     Z_DEFAULT_COMPRESSION=-1 Z_FILTERED=1 Z_HUFFMAN_ONLY=2 Z_RLE=3 Z_FIXED=4 Z_DEFAULT_STRATEGY=0 \
     ZLIB_VERNUM=4897 DEFLATE=1 INFLATE=2 GZIP=3 GUNZIP=4 DEFLATERAW=5 INFLATERAW=6 UNZIP=7 \
     BROTLI_DECODE=8 BROTLI_ENCODE=9 ZSTD_DECOMPRESS=11 ZSTD_COMPRESS=10 Z_MIN_WINDOWBITS=8 \
     Z_MAX_WINDOWBITS=15 Z_DEFAULT_WINDOWBITS=15 Z_MIN_CHUNK=64 Z_MAX_CHUNK=Infinity \
     Z_DEFAULT_CHUNK=16384 Z_MIN_MEMLEVEL=1 Z_MAX_MEMLEVEL=9 Z_DEFAULT_MEMLEVEL=8 Z_MIN_LEVEL=-1 \
     Z_MAX_LEVEL=9 Z_DEFAULT_LEVEL=-1 BROTLI_OPERATION_PROCESS=0 BROTLI_OPERATION_FLUSH=1 \
     BROTLI_OPERATION_FINISH=2 BROTLI_OPERATION_EMIT_METADATA=3 BROTLI_PARAM_MODE=0 \
     BROTLI_MODE_GENERIC=0 BROTLI_MODE_TEXT=1 BROTLI_MODE_FONT=2 BROTLI_DEFAULT_MODE=0 \
     BROTLI_PARAM_QUALITY=1 BROTLI_MIN_QUALITY=0 BROTLI_MAX_QUALITY=11 BROTLI_DEFAULT_QUALITY=11 \
     BROTLI_PARAM_LGWIN=2 BROTLI_MIN_WINDOW_BITS=10 BROTLI_MAX_WINDOW_BITS=24 \
     BROTLI_LARGE_MAX_WINDOW_BITS=30 BROTLI_DEFAULT_WINDOW=22 BROTLI_PARAM_LGBLOCK=3 \
     BROTLI_MIN_INPUT_BLOCK_BITS=16 BROTLI_MAX_INPUT_BLOCK_BITS=24 \
     BROTLI_PARAM_DISABLE_LITERAL_CONTEXT_MODELING=4 BROTLI_PARAM_SIZE_HINT=5 \
     BROTLI_PARAM_LARGE_WINDOW=6 BROTLI_PARAM_NPOSTFIX=7 BROTLI_PARAM_NDIRECT=8 \
     BROTLI_DECODER_RESULT_ERROR=0 BROTLI_DECODER_RESULT_SUCCESS=1 \
     BROTLI_DECODER_RESULT_NEEDS_MORE_INPUT=2 BROTLI_DECODER_RESULT_NEEDS_MORE_OUTPUT=3 \
     BROTLI_DECODER_PARAM_DISABLE_RING_BUFFER_REALLOCATION=0 BROTLI_DECODER_PARAM_LARGE_WINDOW=1 \
     BROTLI_DECODER_NO_ERROR=0 BROTLI_DECODER_SUCCESS=1 BROTLI_DECODER_NEEDS_MORE_INPUT=2 \
     BROTLI_DECODER_NEEDS_MORE_OUTPUT=3 BROTLI_DECODER_ERROR_FORMAT_EXUBERANT_NIBBLE=-1 \
     BROTLI_DECODER_ERROR_FORMAT_RESERVED=-2 BROTLI_DECODER_ERROR_FORMAT_EXUBERANT_META_NIBBLE=-3 \
     BROTLI_DECODER_ERROR_FORMAT_SIMPLE_HUFFMAN_ALPHABET=-4 \
     BROTLI_DECODER_ERROR_FORMAT_SIMPLE_HUFFMAN_SAME=-5 BROTLI_DECODER_ERROR_FORMAT_CL_SPACE=-6 \
     BROTLI_DECODER_ERROR_FORMAT_HUFFMAN_SPACE=-7 \
     BROTLI_DECODER_ERROR_FORMAT_CONTEXT_MAP_REPEAT=-8 \
     BROTLI_DECODER_ERROR_FORMAT_BLOCK_LENGTH_1=-9 BROTLI_DECODER_ERROR_FORMAT_BLOCK_LENGTH_2=-10 \
     BROTLI_DECODER_ERROR_FORMAT_TRANSFORM=-11 BROTLI_DECODER_ERROR_FORMAT_DICTIONARY=-12 \
     BROTLI_DECODER_ERROR_FORMAT_WINDOW_BITS=-13 BROTLI_DECODER_ERROR_FORMAT_PADDING_1=-14 \
     BROTLI_DECODER_ERROR_FORMAT_PADDING_2=-15 BROTLI_DECODER_ERROR_FORMAT_DISTANCE=-16 \
     BROTLI_DECODER_ERROR_FORMAT_BLOCK_SWITCH=-17 BROTLI_DECODER_ERROR_DICTIONARY_NOT_SET=-19 \
     BROTLI_DECODER_ERROR_INVALID_ARGUMENTS=-20 BROTLI_DECODER_ERROR_ALLOC_CONTEXT_MODES=-21 \
     BROTLI_DECODER_ERROR_ALLOC_TREE_GROUPS=-22 BROTLI_DECODER_ERROR_ALLOC_CONTEXT_MAP=-25 \
     BROTLI_DECODER_ERROR_ALLOC_RING_BUFFER_1=-26 BROTLI_DECODER_ERROR_ALLOC_RING_BUFFER_2=-27 \
     BROTLI_DECODER_ERROR_ALLOC_BLOCK_TYPE_TREES=-30 BROTLI_DECODER_ERROR_UNREACHABLE=-31 \
     ZSTD_e_continue=0 ZSTD_e_flush=1 ZSTD_e_end=2 ZSTD_fast=1 ZSTD_dfast=2 ZSTD_greedy=3 \
     ZSTD_lazy=4 ZSTD_lazy2=5 ZSTD_btlazy2=6 ZSTD_btopt=7 ZSTD_btultra=8 ZSTD_btultra2=9 \
     ZSTD_c_compressionLevel=100 ZSTD_c_windowLog=101 ZSTD_c_hashLog=102 ZSTD_c_chainLog=103 \
     ZSTD_c_searchLog=104 ZSTD_c_minMatch=105 ZSTD_c_targetLength=106 ZSTD_c_strategy=107 \
     ZSTD_c_enableLongDistanceMatching=160 ZSTD_c_ldmHashLog=161 ZSTD_c_ldmMinMatch=162 \
     ZSTD_c_ldmBucketSizeLog=163 ZSTD_c_ldmHashRateLog=164 ZSTD_c_contentSizeFlag=200 \
     ZSTD_c_checksumFlag=201 ZSTD_c_dictIDFlag=202 ZSTD_c_nbWorkers=400 ZSTD_c_jobSize=401 \
     ZSTD_c_overlapLog=402 ZSTD_d_windowLogMax=100 ZSTD_CLEVEL_DEFAULT=3 ZSTD_error_no_error=0 \
     ZSTD_error_GENERIC=1 ZSTD_error_prefix_unknown=10 ZSTD_error_version_unsupported=12 \
     ZSTD_error_frameParameter_unsupported=14 ZSTD_error_frameParameter_windowTooLarge=16 \
     ZSTD_error_corruption_detected=20 ZSTD_error_checksum_wrong=22 \
     ZSTD_error_literals_headerWrong=24 ZSTD_error_dictionary_corrupted=30 \
     ZSTD_error_dictionary_wrong=32 ZSTD_error_dictionaryCreation_failed=34 \
     ZSTD_error_parameter_unsupported=40 ZSTD_error_parameter_combination_unsupported=41 \
     ZSTD_error_parameter_outOfBound=42 ZSTD_error_tableLog_tooLarge=44 \
     ZSTD_error_maxSymbolValue_tooLarge=46 ZSTD_error_maxSymbolValue_tooSmall=48 \
     ZSTD_error_stabilityCondition_notRespected=50 ZSTD_error_stage_wrong=60 \
     ZSTD_error_init_missing=62 ZSTD_error_memory_allocation=64 ZSTD_error_workSpace_tooSmall=66 \
     ZSTD_error_dstSize_tooSmall=70 ZSTD_error_srcSize_wrong=72 ZSTD_error_dstBuffer_null=74 \
     ZSTD_error_noForwardProgress_destFull=80 ZSTD_error_noForwardProgress_inputEmpty=82";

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

/// The names of `dns.promises`.
fn promise_names() -> impl Iterator<Item = &'static str> {
    let is_other = |name: &str| matches!(name, "ADDRCONFIG" | "ALL" | "V4MAPPED" | "promises");
    words(DNS).filter(move |name| !is_other(name))
}

/// Makes the exports of the module `id` with the names `names`.
pub(super) fn make<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: &str,
    names: &[&'static str],
) -> JsResult<Local<'s>> {
    let tables: [HostTableFn; 7] = [http, https, http2, net, tls, dns, zlib];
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
    if *module == "zlib" {
        // node: the names of the constants on the module itself, not enumerable (deprecated).
        let mut old = numbers(ZLIB_CONSTANTS).filter(|c| !c.0.starts_with("BROTLI"));
        define_numbers(cx, exports, &mut old, false)?;
    }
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
        if kind_of(module, name) == Kind::Item {
            let v = match class_of(module, name) {
                Some(class) => cx.new_host_class(class, data.value(), None)?.into(),
                None => value_of(cx, k, module, name)?,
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
    /// `isIP`, `isIPv4`, `isIPv6`.
    Address,
    /// `MessageEvent`: a getter, as in node, so its class is not made before a program reads it.
    Late,
    /// A class that throws or a value: an item of the record.
    Item,
}

fn kind_of(module: &str, name: &str) -> Kind {
    match name {
        "isIP" | "isIPv4" | "isIPv6" => Kind::Address,
        "MessageEvent" => Kind::Late,
        "maxHeaderSize" | "sensitiveHeaders" | "promises" | "constants" | "codes" => Kind::Item,
        _ if module == "dns" && name == "Resolver" => Kind::Item,
        // (`Agent`, `_TransferredBoundSocket`, `NODATA`)
        _ if name
            .trim_start_matches('_')
            .starts_with(|c: char| c.is_ascii_uppercase()) =>
        {
            Kind::Item
        }
        _ => Kind::Function,
    }
}

/// The members with the names `names` of `module`.
fn members(
    t: &mut HostTable,
    file: &'static str,
    module: &str,
    names: &mut dyn Iterator<Item = &'static str>,
) {
    t.file(file);
    for (i, name) in (VALUES as u32..).zip(names) {
        let member = match kind_of(module, name) {
            Kind::Function => t.method(name, 0, no_function).constructs(),
            Kind::Address => {
                let f: HostFn = match name {
                    "isIPv4" => is_ipv4,
                    "isIPv6" => is_ipv6,
                    _ => is_ip,
                };
                t.method(name, 1, f).constructs()
            }
            Kind::Late => t.getter(name, message_event).named("get"),
            Kind::Item => t.item(name, i),
        }
        .enumerable();
        // (node defines these with `Object.defineProperties`)
        if module == "zlib" && (name.starts_with("create") || matches!(name, "constants" | "codes"))
        {
            member.attrs(PropAttrs {
                writable: false,
                enumerable: true,
                configurable: name.starts_with("create"),
            });
        }
    }
}

fn http(t: &mut HostTable) {
    members(t, "node:http", "http", &mut words(HTTP));
    t.getter("globalAgent", no_global_agent).named("get");
}

fn https(t: &mut HostTable) {
    members(t, "node:https", "https", &mut words(HTTPS));
    t.getter("globalAgent", no_global_agent).named("get");
}

fn http2(t: &mut HostTable) {
    members(t, "node:http2", "http2", &mut words(HTTP2));
    t.getter("constants", no_constants).named("get");
}

fn net(t: &mut HostTable) {
    members(t, "node:net", "net", &mut words(NET));
}

fn tls(t: &mut HostTable) {
    members(t, "node:tls", "tls", &mut words(TLS));
    t.getter("rootCertificates", no_certificates).named("get");
    t.getter("DEFAULT_CIPHERS", no_ciphers).named("get");
}

fn dns(t: &mut HostTable) {
    members(t, "node:dns", "dns", &mut words(DNS));
}

fn dns_promises(t: &mut HostTable) {
    members(t, "node:dns", "dns", &mut promise_names());
}

fn zlib(t: &mut HostTable) {
    members(t, "node:zlib", "zlib", &mut words(ZLIB));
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
    "net" "node:net": "_TransferredBoundSocket" "BlockList" "SocketAddress" "BoundSocket" "Server" "Socket"
        "Stream";
    "tls" "node:tls": "SecureContext" "TLSSocket" "Server";
    "dns" "node:dns": "Resolver";
    "zlib" "node:zlib": "Deflate" "Inflate" "Gzip" "Gunzip" "DeflateRaw" "InflateRaw" "Unzip"
        "BrotliCompress" "BrotliDecompress" "ZstdCompress" "ZstdDecompress";
}

// ---- the values -------------------------------------------------------------------------------------

/// The value of the name `name` of `module`, which is no function and no class.
fn value_of<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    module: &str,
    name: &str,
) -> JsResult<Local<'s>> {
    let text = match (module, name) {
        ("dns", "promises") => {
            return Ok(build(
                cx,
                k,
                "dns.promises",
                "dns",
                &mut promise_names(),
                dns_promises,
            )?
            .into());
        }
        ("dns", _) => return dns_code(cx, name),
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
        ("zlib", "constants") => {
            let o = cx.new_object_with_proto(Local::null());
            define_numbers(cx, o, &mut numbers(ZLIB_CONSTANTS), true)?;
            return Ok(o.into());
        }
        ("zlib", "codes") => return Ok(zlib_codes(cx)?.into()),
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

/// `zlib.codes`: name to number and number to name, frozen.
fn zlib_codes<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object();
    define_numbers(cx, o, &mut numbers(ZLIB_CODES), true)?;
    for (name, n) in numbers(ZLIB_CODES) {
        let key = cx.to_property_key(Local::number(n))?;
        let name = calls::text(cx, name)?;
        calls::define(
            cx,
            o,
            key,
            PropertyDescriptor::data(name, false, true, false),
        )?;
    }
    cx.prevent_extensions(o)?;
    Ok(o)
}

/// The code `name` of `node:dns`.
fn dns_code<'s>(cx: &mut Cx<'s>, name: &str) -> JsResult<Local<'s>> {
    // (the flags of `getaddrinfo` of the system)
    let is_linux = cfg!(target_os = "linux");
    let n = match name {
        "ADDRCONFIG" => [1024, 32],
        "ALL" => [256, 16],
        "V4MAPPED" => [2048, 8],
        "EOF" => return calls::text(cx, name),
        _ => return calls::text(cx, &format!("E{name}")),
    };
    let [other, linux] = n;
    Ok(Local::int32(if is_linux { linux } else { other }))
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

// ---- net.isIP ---------------------------------------------------------------------------------------

/// Whether `text` is an IPv4 address, as node's expression says: 4 numbers with no zero before them.
fn is_v4_text(text: &str) -> bool {
    text.parse::<Ipv4Addr>().is_ok()
}

/// Whether `text` is an IPv6 address, as node's expression says: also with a zone (`fe80::1%eth0`).
fn is_v6_text(text: &str) -> bool {
    let (address, zone) = match text.split_once('%') {
        Some((address, zone)) => (address, Some(zone)),
        None => (text, None),
    };
    let is_fit = |zone: &str| {
        let fits = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b':');
        !zone.is_empty() && zone.bytes().all(fits)
    };
    zone.is_none_or(is_fit) && address.parse::<Ipv6Addr>().is_ok()
}

/// `test(ToString(v))`.
fn test<'s>(cx: &mut Cx<'s>, v: Local<'s>, test: fn(&str) -> bool) -> JsResult<bool> {
    let text = cx.to_string(v)?;
    let flat = cx.flatten(text)?;
    Ok(match cx.json_units(flat) {
        // (no address has a character that is not ASCII)
        JsStr::Latin1(units) => std::str::from_utf8(units).is_ok_and(test),
        JsStr::Utf16(units) => String::from_utf16(units).is_ok_and(|text| test(&text)),
    })
}

fn is_ipv4<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let is = test(cx, args.get(0), is_v4_text)?;
    checks::old_kind(cx, nt, Local::boolean(is))
}

fn is_ipv6<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let is = test(cx, args.get(0), is_v6_text)?;
    checks::old_kind(cx, nt, Local::boolean(is))
}

/// `isIP(s)`: 4, 6 or 0. (node: 2 tests, and each one converts its argument.)
fn is_ip<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = if test(cx, args.get(0), is_v4_text)? {
        4
    } else if test(cx, args.get(0), is_v6_text)? {
        6
    } else {
        0
    };
    checks::old_kind(cx, nt, Local::int32(n))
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
            assert!(names.contains(class) && kind_of(module, class) == Kind::Item);
        }
        let mut values: Vec<String> = Vec::new();
        for module in MODULES {
            for name in names(&format!("node:{module}")).unwrap() {
                let is_code = module == "dns" && *name != "promises";
                let is_item = kind_of(module, name) == Kind::Item;
                if is_item && class_of(module, name).is_none() && !is_code {
                    values.push(format!("{module}.{name}"));
                }
            }
        }
        assert_eq!(
            values.join(" "),
            "http.METHODS http.STATUS_CODES http.maxHeaderSize http2.sensitiveHeaders \
             tls.CLIENT_RENEG_LIMIT tls.CLIENT_RENEG_WINDOW tls.DEFAULT_ECDH_CURVE \
             tls.DEFAULT_MIN_VERSION tls.DEFAULT_MAX_VERSION dns.promises zlib.constants zlib.codes"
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
        for (list, count) in [(ZLIB_CODES, 9), (ZLIB_CONSTANTS, 171)] {
            assert_eq!(numbers(list).count(), count);
            let odd = numbers(list).filter(|c| c.0.is_empty() || c.1.is_infinite());
            assert!(odd.eq(numbers(list).filter(|c| c.0 == "Z_MAX_CHUNK")));
        }
        let most = numbers(ZLIB_CONSTANTS).find(|c| c.0 == "Z_MAX_CHUNK");
        assert_eq!(most, Some(("Z_MAX_CHUNK", f64::INFINITY)));
    }

    #[test]
    fn addresses() {
        for text in ["0.0.0.0", "255.255.255.255", "127.0.0.1"] {
            assert!(is_v4_text(text) && !is_v6_text(text), "{text}");
        }
        for text in [
            "",
            "1.2.3",
            "01.2.3.4",
            "1.2.3.256",
            "1.2.3.4 ",
            "1.2.3.4.5",
            "1.2.3.+4",
            "::1",
        ] {
            assert!(!is_v4_text(text), "{text}");
        }
        for text in [
            "::",
            "1::",
            "::1",
            "1:2:3:4:5:6:7:8",
            "1:2:3:4:5:6:7::",
            "::2:3:4:5:6:7:8",
            "::1.2.3.4",
        ] {
            assert!(
                is_v6_text(text) && is_v6_text(&format!("{text}%a-b.c:0")),
                "{text}"
            );
            assert!(!is_v6_text(&format!("{text}%")) && !is_v6_text(&format!("{text}%a%b")));
        }
        for text in [
            "",
            ":",
            ":::",
            "1:2:3:4:5:6:7",
            "1:2:3:4:5:6:7:8:9",
            "::12345",
            "1.2.3.4::",
            "[::1]",
        ] {
            assert!(!is_v6_text(text), "{text}");
        }
    }
}
