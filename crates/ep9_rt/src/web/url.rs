//! The globals `URL` and `URLSearchParams` and the module `node:url`, over the URL parser `ep9_url` (a
//! port of ada-url v4.1.1). The classes are host functions, a port of node v24.22.1's
//! `lib/internal/url.js` and of the steps of its `src/node_url.cc` (MIT: `THIRD-PARTY-LICENSE`). No JS
//! file runs for them.
//!
//! ```text
//!  install (the bootstrap) ─► url/record.rs: the private names and the model objects = the closure data
//!       ─► Cx::new_host_class(url_class), (params_class) ─► globalThis.URL, .URLSearchParams
//!       ─► K.mods["ep9:url"] = { URL, URLSearchParams, isURLSearchParams, getURLOrigin, URLPattern }
//!  url/class.rs            URL: the state is the href and 9 numbers in private fields; a getter gives a
//!                          part of the href
//!     new URL(input, base) ─► parse ─► the 12 fields | None (the caller throws node's error)
//!     url.x = v            ─► update(href, action, v) ─► the fields | None: the href is parsed again,
//!                             then the setter of ep9_url runs
//!  url_params/             URLSearchParams and its iterators
//!  url/node_url.rs         the functions of node:url
//!  require("node:url") ─► make_node_url (the older half: node/url_legacy.rs) ─► node's 14 exports, in its order
//!
//!  string in:   flatten (a GC point, before the view) ─► view
//!     Latin-1 and ASCII ─► ep9_url gets the view (0 copies)
//!     Latin-1 with a byte >= 0x80, or UTF-16 ─► UTF-8 in a reused scratch buffer (a lone surrogate
//!     becomes U+FFFD, as node's Utf8Value)
//!  string out:  the href equals the ASCII input ─► the input string itself (0 allocations, as node; for
//!     most such inputs ep9_url gives only the offsets and makes no Url); else a new string
//! ```
//!
//! Rust keeps no JS value between calls (H40 rule 4). It keeps bytes: the scratch buffers, and the last
//! base with its parsed form ([`with_base`]).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

pub(super) mod class;
mod node_url;
pub(super) mod record;

use std::cell::RefCell;

use ep9_url::{Parsed, SchemeType, Url, UrlComponents};
use ep9_vm::{
    Args, Cx, FlatStr, HostTable, IntrinsicId, JsKey, JsObject, JsResult, JsStr, JsString, Local,
    PropertyDescriptor,
};

use self::record::{Field, Params, ParamsField, URL_FIELDS};
use super::class_data::Data;
use super::class_errors::{INVALID_URL, binding_error};
use super::{slots, url_params};
use crate::keep::{self, Own};

/// The key of the record of this file in `K.mods` (not a module id).
pub(crate) const RECORD: &str = "ep9:url";

/// A scratch buffer above this many bytes is dropped after its call (a huge URL does not keep
/// its memory for the life of the thread).
const SCRATCH_KEEP: usize = 64 * 1024;

/// A base above this many bytes is not kept for the next parse.
const BASE_KEEP: usize = 1024;

/// The exports of `node:url`, in the order of node's `module.exports` (`lib/url.js` of node v24.22.1).
pub(crate) const NODE_URL: &[&str] = &[
    "Url",
    "parse",
    "resolve",
    "resolveObject",
    "format",
    "URL",
    "URLPattern",
    "URLSearchParams",
    "domainToASCII",
    "domainToUnicode",
    "pathToFileURL",
    "fileURLToPath",
    "fileURLToPathBuffer",
    "urlToHttpOptions",
];

/// The functions of the record that other files call.
fn record_members(t: &mut HostTable) {
    t.file(class::FILE);
    t.method("isURLSearchParams", 1, is_params).enumerable();
    t.method("getURLOrigin", 1, node_url::get_url_origin)
        .enumerable();
}

/// Makes the classes, their record and their globals (node's data properties: writable, not
/// enumerable, configurable). Gives the names of the brands of a URL and of a URLSearchParams.
pub(super) fn install<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<[Local<'s, JsKey>; 2]> {
    let data = record::new_record(cx)?;
    let url = cx.new_host_class(class::url_class, data.value(), None)?;
    let params = cx.new_host_class(url_params::params_class, data.value(), None)?;
    let above = cx.intrinsic(IntrinsicId::IteratorPrototype);
    let step_proto = cx.new_object_with_proto(above);
    cx.define_host_members(step_proto, url_params::iterator_members, data.value())?;
    record::fill(cx, data, [url.into(), params.into()], step_proto)?;
    let out = cx.new_object_with_proto(Local::null());
    for (name, class) in [("URL", url), ("URLSearchParams", params)] {
        cx.create_data_property_or_throw(out, name, class)?;
        let g = cx.global();
        let own = PropertyDescriptor::data(class.into(), true, false, true);
        cx.define_property_or_throw(g, name, own)?;
    }
    cx.define_host_members(out, record_members, data.value())?;
    keep::mods_set(cx, k, RECORD, out.into())?;
    // R39 ticket A-1: the bench global of the boundary steps (cargo feature url-bench only).
    #[cfg(feature = "url-bench")]
    bench::install(cx, k)?;
    let (url, params) = (Field::Href.into(), ParamsField::List.into());
    Ok([data.name(cx, url)?, data.name(cx, params)?])
}

/// Whether `v` is a URLSearchParams of this runtime (a body of a Request).
fn is_params<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let found = Params::of(cx, data, args.get(0), ParamsField::List);
    Ok(Local::boolean(found.is_some()))
}

/// The private names that a URL, a URLSearchParams and a URLPattern have.
pub(crate) type Brands<'s> = [Local<'s, JsKey>; 3];

/// Puts the [`Brands`] into the private record of the realm (the bootstrap). The entries `URL` and
/// `URLPattern` of the record in `K` are no place for them: a program can write and delete these, and the
/// clone asks for the names also for an object that has nothing to do with a URL.
pub(super) fn keep_brands<'s>(cx: &mut Cx<'s>, brands: Brands<'s>) -> JsResult<()> {
    let list = cx.new_record(&brands.map(|name| name.value()));
    keep::set_own(cx, Own::UrlBrands, list)
}

/// Whether `v` is a URL, a URLSearchParams or a URLPattern of this runtime: node marks the first 2 as
/// not cloneable (`markTransferMode(this, false, false)`), and its URLPattern is a C++ BaseObject with
/// no clone step, so structuredClone refuses them. `kept`: the names, read once for all objects of a
/// clone.
pub(crate) fn is_uncloneable<'s>(
    cx: &mut Cx<'s>,
    kept: &mut Option<Brands<'s>>,
    v: Local<'s, JsObject>,
) -> JsResult<bool> {
    let brands = match *kept {
        Some(brands) => brands,
        None => *kept.insert(brands(cx)?),
    };
    Ok(brands.iter().any(|&name| cx.private_get(v, name).is_some()))
}

fn brands<'s>(cx: &mut Cx<'s>) -> JsResult<Brands<'s>> {
    // (each function that clones is one of the main realm, also when code of a context calls it)
    let list = keep::own(cx, Own::UrlBrands)?;
    match slots::<3>(cx, list, 0)?.map(|name| cx.as_key(name)) {
        [Some(url), Some(params), Some(pattern)] => Ok([url, params, pattern]),
        _ => Err(broken_record(cx)),
    }
}

/// Whether `v` is a URL of this runtime.
pub(crate) fn is_url<'s>(cx: &mut Cx<'s>, v: Local<'s, JsObject>) -> JsResult<bool> {
    let [url, ..] = brands(cx)?;
    Ok(cx.private_get(v, url).is_some())
}

/// The record `K.mods["ep9:url"]`.
fn record_object<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s, JsObject>> {
    match keep::mods_get(cx, k, RECORD)?.and_then(|r| r.as_object()) {
        Some(record) => Ok(record),
        None => Err(broken_record(cx)),
    }
}

/// The record of the classes (`url/record.rs`): the closure data of the class `URL` of `record`.
fn class_data<'s>(cx: &mut Cx<'s>, record: Local<'s, JsObject>) -> JsResult<Data<'s>> {
    let url = cx.get(record, "URL")?;
    if let Some(data) = Data::from(cx.closure_data(url))
        && data.is_of(cx, record::Item::Url as u64, url)
    {
        return Ok(data);
    }
    Err(broken_record(cx))
}

/// The `TypeError` of a broken `K.mods["ep9:url"]` (`web/fetch/mod.rs` uses it too).
pub(super) fn broken_record(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    cx.throw_type_error("ep9_rt: the keep table entry ep9:url is broken")
}

/// The body of `node:url` (its first load; `node/mod.rs` keeps it in `K.mods["node:url"]`): a new object
/// with the [`NODE_URL`] entries as data properties (node's `module.exports` is an object literal): the
/// older functions of `node/url_legacy.rs`, the functions of `url/node_url.rs`, and the classes of the record.
/// So `require("url").URL` is the class of the global `URL` even when user code has written the global.
pub(crate) fn make_node_url<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    let record = record_object(cx, k)?;
    let data = class_data(cx, record)?;
    let made = cx.new_object_with_proto(Local::null());
    cx.define_host_members(made, node_url::members, data.value())?;
    node_url::fill(cx, data)?;
    let older = crate::node::older_url(cx, k, made)?;
    let o = cx.new_object();
    for &name in NODE_URL {
        let v = match older.iter().find(|(key, _)| *key == name) {
            Some((_, v)) => *v,
            None if name.starts_with("URL") => cx.get(record, name)?,
            None => cx.get(made, name)?,
        };
        if !cx.is_callable(v) {
            return Err(broken_record(cx));
        }
        cx.create_data_property_or_throw(o, name, v)?;
        if name == "fileURLToPath" {
            // (node:fs calls this one, also after a program wrote another function there)
            keep::set_own(cx, Own::FileUrlToPath, v)?;
        }
    }
    Ok(o)
}

// ---- the string boundary (research 38 section 5.1) ----------------------------------------

/// 2 reused byte buffers for the UTF-8 form of a string that is not ASCII Latin-1 (one per
/// argument that a call reads at the same time). Bytes only: no JS value (H40 rule 3).
#[derive(Default)]
struct Scratch {
    a: Vec<u8>,
    b: Vec<u8>,
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::new(Scratch::default());
}

/// The UTF-8 bytes of the code units `units`: the units themselves for ASCII Latin-1 (`true`:
/// the bytes are the string, so an equal href can give the string back), else their UTF-8 form
/// in `buf` (a lone surrogate becomes U+FFFD). `web/fetch/request.rs` uses it too.
pub(crate) fn utf8_of<'a>(units: JsStr<'a>, buf: &'a mut Vec<u8>) -> (&'a [u8], bool) {
    match units {
        JsStr::Latin1(bytes) if bytes.is_ascii() => (bytes, true),
        JsStr::Latin1(bytes) => {
            buf.clear();
            ep9_url::transcode::latin1_to_utf8(bytes, buf);
            (buf, false)
        }
        JsStr::Utf16(u) => {
            buf.clear();
            ep9_url::transcode::utf16_to_utf8_lossy(u, buf);
            (buf, false)
        }
    }
}

/// Runs `f` with the 2 scratch buffers (fresh ones if a caller holds them: no host function
/// here calls another, so that does not happen), then drops a buffer that grew past
/// [`SCRATCH_KEEP`]. `web/fetch/request.rs` uses it too.
pub(super) fn with_scratch<R>(f: impl FnOnce(&mut Vec<u8>, &mut Vec<u8>) -> R) -> R {
    SCRATCH.with(|cell| match cell.try_borrow_mut() {
        Ok(mut s) => {
            let Scratch { a, b } = &mut *s;
            let r = f(a, b);
            for buf in [a, b] {
                if buf.capacity() > SCRATCH_KEEP {
                    buf.clear();
                    buf.shrink_to_fit();
                }
            }
            r
        }
        Err(_) => {
            let (mut a, mut b): (Vec<u8>, Vec<u8>) = Default::default();
            f(&mut a, &mut b)
        }
    })
}

/// The flat forms of `a` and `b`. Both flattens are GC points: they come before the views of the bytes.
#[inline(always)]
fn flat_both<'s>(
    cx: &mut Cx<'s>,
    a: Local<'s, JsString>,
    b: Option<Local<'s, JsString>>,
) -> JsResult<(Local<'s, FlatStr>, Option<Local<'s, FlatStr>>)> {
    let a = cx.flatten(a)?;
    let b = match b {
        Some(b) => Some(cx.flatten(b)?),
        None => None,
    };
    Ok((a, b))
}

/// Runs `f` with the UTF-8 bytes of `text`.
fn with_text<'s, R>(
    cx: &mut Cx<'s>,
    text: Local<'s, JsString>,
    f: impl FnOnce(&[u8]) -> R,
) -> JsResult<R> {
    let flat = cx.flatten(text)?;
    Ok(with_scratch(
        |buf, _| f(utf8_of(cx.json_units(flat), buf).0),
    ))
}

/// The values of the fields of a URL ([`Field`]).
type Fields<'s> = [Local<'s>; URL_FIELDS];

/// The fields of a new URL with the href `href`.
#[inline(always)]
fn fields_of<'s>(href: Local<'s>, c: &UrlComponents, scheme_type: SchemeType) -> Fields<'s> {
    // An omitted part has the largest number of ada: -1.
    let n = |n: u32| Local::int32(n.cast_signed());
    [
        href,
        Local::undefined(),
        Local::boolean(false),
        n(c.protocol_end),
        n(c.username_end),
        n(c.host_start),
        n(c.host_end),
        n(c.port),
        n(c.pathname_start),
        n(c.search_start),
        n(c.hash_start),
        n(scheme_type as u32),
    ]
}

// ---- node's src/node_url.cc -------------------------------------------------------------

/// The last base that a parse read, with its URL: a program that resolves many paths uses one base.
/// Bytes only, no JS value (H40 rule 4); the URL is a function of the text, so no caller can tell.
#[derive(Default)]
struct LastBase {
    text: Vec<u8>,
    url: Option<Url>,
}

thread_local! {
    static LAST_BASE: RefCell<LastBase> = RefCell::new(LastBase::default());
}

/// Runs `f` with the URL of the base `text`; `None` when the base does not parse. A base of at most
/// [`BASE_KEEP`] bytes stays for the next call.
fn with_base<R>(text: &[u8], f: impl FnOnce(&Url) -> R) -> Option<R> {
    LAST_BASE.with(|cell| {
        let Ok(mut last) = cell.try_borrow_mut() else {
            // A caller holds it: not so today, as `f` runs no JS and calls no host function.
            return ep9_url::parse(text, None).ok().map(|url| f(&url));
        };
        if last.url.is_none() || last.text != text {
            let url = ep9_url::parse(text, None).ok()?;
            if text.len() > BASE_KEEP {
                return Some(f(&url));
            }
            last.text.clear();
            last.text.extend_from_slice(text);
            last.url = Some(url);
        }
        last.url.as_ref().map(f)
    })
}

/// The fields of the URL `url`. `same`: the string whose text is the href, if there is one.
#[inline(always)]
fn fields_in<'s>(
    cx: &mut Cx<'s>,
    url: &Url,
    same: Option<Local<'s, JsString>>,
) -> JsResult<Fields<'s>> {
    let href = match same {
        Some(text) => text,
        None => cx.new_string(url.href())?,
    };
    Ok(fields_of(href.into(), url.components(), url.scheme_type()))
}

/// node's `BindingData::Parse`: the base is parsed first, then the input against it. `None`: one of the
/// two does not parse. (A [`Url`] has its text in itself, about 180 bytes: no step here moves it.)
#[inline(always)]
fn parse<'s>(
    cx: &mut Cx<'s>,
    input: Local<'s, JsString>,
    base: Option<Local<'s, JsString>>,
) -> JsResult<Option<Fields<'s>>> {
    let (flat, flat_base) = flat_both(cx, input, base)?;
    with_scratch(|first, second| {
        let (bytes, ascii) = utf8_of(cx.json_units(flat), first);
        let parsed = match flat_base {
            Some(base) => {
                let (text, _) = utf8_of(cx.json_units(base), second);
                with_base(text, |base| ep9_url::parse_or_same(bytes, Some(base)))
            }
            None => Some(ep9_url::parse_or_same(bytes, None)),
        };
        match &parsed {
            Some(Ok(Parsed::Same {
                components,
                scheme_type,
            })) => Ok(Some(fields_of(input.into(), components, *scheme_type))),
            Some(Ok(Parsed::Url(url))) => {
                // (the view of the input ends here)
                let same = (ascii && url.as_bytes() == bytes).then_some(input);
                fields_in(cx, url, same).map(Some)
            }
            Some(Err(_)) | None => Ok(None),
        }
    })
}

/// node's `BindingData::CanParse`.
fn can_parse<'s>(
    cx: &mut Cx<'s>,
    input: Local<'s, JsString>,
    base: Option<Local<'s, JsString>>,
) -> JsResult<bool> {
    let (flat, flat_base) = flat_both(cx, input, base)?;
    Ok(with_scratch(|first, second| {
        let base = flat_base.map(|base| utf8_of(cx.json_units(base), second).0);
        ep9_url::can_parse(utf8_of(cx.json_units(flat), first).0, base)
    }))
}

/// A setter of a URL (node's `url_update_action`).
#[derive(Clone, Copy)]
enum Action {
    Protocol,
    Host,
    Hostname,
    Port,
    Username,
    Password,
    Pathname,
    Search,
    Hash,
    Href,
}

/// Applies the setter of `action` to `url` with `value`: whether it took the value.
fn apply(url: &mut Url, action: Action, value: &[u8]) -> bool {
    match action {
        Action::Protocol => url.set_protocol(value),
        Action::Host => url.set_host(value),
        Action::Hostname => url.set_hostname(value),
        Action::Port => url.set_port(value),
        Action::Username => url.set_username(value),
        Action::Password => url.set_password(value),
        Action::Pathname => url.set_pathname(value),
        Action::Search => {
            url.set_search(value);
            true
        }
        Action::Hash => {
            url.set_hash(value);
            true
        }
        Action::Href => url.set_href(value),
    }
}

/// node's `BindingData::Update`: the href is parsed again (it can fail: an IDNA label can serialize to a
/// form that the parser refuses), then the setter of `action` runs with `value`. `None` when the href
/// does not parse or the setter refuses the value.
fn update<'s>(
    cx: &mut Cx<'s>,
    href: Local<'s, JsString>,
    action: Action,
    value: Local<'s, JsString>,
) -> JsResult<Option<Fields<'s>>> {
    let (flat, flat_value) = (cx.flatten(href)?, cx.flatten(value)?);
    with_scratch(|first, second| {
        let (bytes, ascii) = utf8_of(cx.json_units(flat), first);
        let mut parsed = ep9_url::parse(bytes, None);
        let Ok(url) = &mut parsed else {
            return Ok(None);
        };
        let (value, _) = utf8_of(cx.json_units(flat_value), second);
        if !apply(url, action, value) {
            return Ok(None);
        }
        let same = (ascii && url.as_bytes() == bytes).then_some(href);
        fields_in(cx, url, same).map(Some)
    })
}

/// node's `ThrowInvalidURL`: `input` and `base` come from their UTF-8 form, so a lone surrogate is U+FFFD
/// in them.
#[cold]
fn invalid_url<'s>(
    cx: &mut Cx<'s>,
    input: Local<'s, JsString>,
    base: Option<Local<'s, JsString>>,
) -> ep9_vm::Throw {
    let mut fields = [("input", Local::undefined()), ("base", Local::undefined())];
    let mut count = 0;
    for ((_, slot), text) in fields.iter_mut().zip([Some(input), base]) {
        let Some(text) = text else { break };
        match super::fetch::well_formed(cx, text) {
            Ok(text) => *slot = text.into(),
            Err(t) => return t,
        }
        count += 1;
    }
    let fields = fields.get(..count).unwrap_or_default();
    binding_error(cx, "Invalid URL", INVALID_URL, fields)
}

/// The last ASCII byte that node's `EncodePathChars` looks up (`LARGEST_ASCII_CHAR_CODE_TO_ENCODE`
/// of `src/node_url.cc`): a byte after it goes to the URL as it is.
const LARGEST_ASCII_CHAR_CODE_TO_ENCODE: u8 = b'~';

/// node's `lookup_table` of `EncodePathChars` (`src/node_url.cc`, the RFC 1738 section 2.2
/// "unsafe" bytes): the 15 bytes up to `~` that pathToFileURL percent-encodes, with their
/// escapes. Every other byte up to `~` stays as it is.
const PATH_ESCAPES: [(u8, &[u8; 3]); 15] = [
    (b'\0', b"%00"),
    (b'\t', b"%09"),
    (b'\n', b"%0A"),
    (b'\r', b"%0D"),
    (b' ', b"%20"),
    (b'"', b"%22"),
    (b'#', b"%23"),
    (b'%', b"%25"),
    (b'?', b"%3F"),
    (b'[', b"%5B"),
    (b'\\', b"%5C"),
    (b']', b"%5D"),
    (b'^', b"%5E"),
    (b'|', b"%7C"),
    (b'~', b"%7E"),
];

/// [`PATH_ESCAPES`] by byte, as node's table (made at compile time, as node's `consteval`): 0
/// for a byte that stays, else 1 + the index of its row.
#[allow(
    clippy::indexing_slicing,
    reason = "a const block: an index out of bounds is a compile error, not a panic"
)]
const PATH_TABLE: [u8; LARGEST_ASCII_CHAR_CODE_TO_ENCODE as usize + 1] = {
    let mut table = [0u8; LARGEST_ASCII_CHAR_CODE_TO_ENCODE as usize + 1];
    let mut i = 0;
    while i < PATH_ESCAPES.len() {
        table[PATH_ESCAPES[i].0 as usize] = i as u8 + 1;
        i += 1;
    }
    table
};

/// node's `EncodePathChars`: `file://`, then each byte of the UTF-8 path: a byte after `~` as
/// it is; with `windows` a `\` as `/`; else the byte or its escape of [`PATH_ESCAPES`].
fn encode_path_chars(input: &[u8], windows: bool, out: &mut Vec<u8>) {
    out.clear();
    out.reserve(input.len() + 7);
    out.extend_from_slice(b"file://");
    for &c in input {
        if c > LARGEST_ASCII_CHAR_CODE_TO_ENCODE {
            out.push(c);
            continue;
        }
        if windows && c == b'\\' {
            out.push(b'/');
            continue;
        }
        let row = PATH_TABLE.get(usize::from(c)).copied().unwrap_or(0);
        match PATH_ESCAPES.get(usize::from(row).wrapping_sub(1)) {
            Some((_, escape)) => out.extend_from_slice(*escape),
            None => out.push(c),
        }
    }
}

/// The result of [`path_to_file_url`]: node's 2 failures throw different errors.
#[derive(Debug, PartialEq)]
enum FileUrl {
    /// The URL.
    Url(Url),
    /// The encoded path does not parse: node's `ThrowInvalidURL(input)` (no base).
    BadPath,
    /// The UNC host does not parse: node's `ThrowInvalidURL(input, hostname)`.
    BadHost,
}

/// node's `BindingData::PathToFileURL` with no exception: [`encode_path_chars`], then the parse
/// with no base, then, for `windows` with a host, `set_hostname`.
fn path_to_file_url(input: &[u8], windows: bool, hostname: Option<&[u8]>) -> FileUrl {
    let mut encoded: Vec<u8> = Vec::new();
    encode_path_chars(input, windows, &mut encoded);
    let Ok(mut url) = ep9_url::parse(&encoded, None) else {
        return FileUrl::BadPath;
    };
    if windows
        && let Some(host) = hostname
        && !url.set_hostname(host)
    {
        return FileUrl::BadHost;
    }
    FileUrl::Url(url)
}

/// The name `domain` as a name server knows it: `""` for one that is no name.
pub(crate) fn domain_to_ascii(domain: &str) -> String {
    domain_to(domain.as_bytes(), false)
}

/// node's `DomainToASCII` and `DomainToUnicode`: `""` for an empty domain; else the hostname
/// setter on the URL `ws://x` (a special scheme: node's comment says the setter needs one),
/// `""` when it refuses the domain, else the hostname (with `unicode`, through
/// `idna::to_unicode`).
fn domain_to(domain: &[u8], unicode: bool) -> String {
    if domain.is_empty() {
        return String::new();
    }
    let Ok(mut url) = ep9_url::parse(b"ws://x", None) else {
        return String::new();
    };
    if !url.set_hostname(domain) {
        return String::new();
    }
    if unicode {
        ep9_url::idna::to_unicode(url.hostname())
    } else {
        url.hostname().to_owned()
    }
}

/// The origin of the URL `input` (node's `BindingData::GetOrigin`); `None` when it does not parse.
fn origin_of<'s>(cx: &mut Cx<'s>, input: Local<'s, JsString>) -> JsResult<Option<String>> {
    with_text(cx, input, |bytes| {
        ep9_url::parse(bytes, None).ok().map(|u| u.origin())
    })
}

/// R39 ticket A-1 (BOUNDARY-SPLIT): the host functions of the boundary steps (cargo feature
/// `url-bench` only; `bench.rs`). Before the test module: clippy's items_after_test_module.
#[cfg(feature = "url-bench")]
mod bench;

#[cfg(test)]
mod tests;
