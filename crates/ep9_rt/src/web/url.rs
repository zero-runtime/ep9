//! Map M4 W7: the globals `URL` (research 38 phase U4, route URL-U4-RT) and `URLSearchParams`
//! (piece P4a USP), embedded JS on host functions over the URL parser `ep9_url` (the port of
//! ada-url v4.1.1), and the WHATWG part of `node:url` (phase U4b, route URL-U4B-NODEURL).
//!
//! `lib/url.js` is a port of node v24.22.1's `lib/internal/url.js`: the URL class (its state is
//! in JS: the href and 9 numbers; the getters slice the href), the URLSearchParams part (with
//! the `lib/internal/querystring.js` and `lib/querystring.js` helpers it uses) and the
//! functions of `node:url` (`domainToASCII`, `domainToUnicode`, `fileURLToPath`,
//! `pathToFileURL`, `urlToHttpOptions`; MIT: `THIRD-PARTY-LICENSE`). The host functions here are
//! a port of the `Parse`, `CanParse`, `Update`, `PathToFileURL`, `DomainToASCII`,
//! `DomainToUnicode` and `GetOrigin` steps of node's `src/node_url.cc` (MIT); they run no JS and
//! throw nothing for a bad URL: the JS throws node's error (research 38 section 8.1). 3 more
//! entries are builtins of `node/`: `n.inspect` (`util.inspect`: the custom inspect methods call
//! it, as node's call their own `inspect`, not one that a caller passes), `n.resolvePosix` and
//! `n.resolveWin32` (`path.posix.resolve`, `path.win32.resolve`: node's pathToFileURL resolves
//! the path first); `n.platform` is node's `process.platform`. The file runs once, at the
//! bootstrap; its record stays in `K.mods["ep9:url"]`:
//!
//! | Key | What |
//! |---|---|
//! | `URL` | the class (the global) |
//! | `URLSearchParams` | the class (the global) |
//! | `isURL(v)` | the brand check of a URL (node's `isURLInstance`; structuredClone refuses a URL) |
//! | `isURLSearchParams(v)` | the brand check of a URLSearchParams (structuredClone refuses it) |
//! | `domainToASCII`, `domainToUnicode`, `fileURLToPath`, `pathToFileURL`, `urlToHttpOptions` | the functions of `node:url` ([`make_node_url`] copies them) |
//! | `getURLOrigin(s)` | node's internal `getURLOrigin` (its one caller is `node:http2`, not built yet) |
//! | `URLPattern` | the class (the global; phase U6c: `url_pattern.rs` adds it after this file ran) |
//! | `isURLPattern(v)` | the brand check of a URLPattern (phase U6c, `url_pattern.rs`; structuredClone refuses it) |
//!
//! The hooks of node's static blocks (the list and the URL context of a URLSearchParams, the
//! "modified" mark of a URL) and the 3 private symbols of the URL constructor are not in the
//! record: user code can reach `K` (debt KEEP-SYM). The functions of the record read no state
//! of an instance (they use the public getters).
//!
//! ```text
//!  lib/url.js  new URL(input, base) ─► n.parse(input, base, out) ─► href | undefined
//!              URL.canParse is a host function itself (n.canParseMethod makes it) ─► bool
//!              url.x = v ─► n.update(href, action, v, out) ─► href | false
//!                      (actions: 0 protocol, 1 host, 2 hostname, 3 port, 4 username,
//!                       5 password, 6 pathname, 7 search, 8 hash, 9 href)
//!              pathToFileURL(p, opts) ─► n.resolvePosix(p) | n.resolveWin32(p) ─► new URL(
//!                  resolved, unc host, a path symbol) ─► n.pathToFileURL(resolved, windows,
//!                  host, out) ─► href | undefined (the path does not parse) | false (the
//!                  UNC host does not parse)
//!              domainToASCII(d) ─► n.domainToASCII(d) ─► string ("" on failure)
//!              domainToUnicode(d) ─► n.domainToUnicode(d) ─► string ("" on failure)
//!              getURLOrigin(s) ─► n.getOrigin(s) ─► string | undefined
//!              the getters ─► n.slice(href, from, to); a URLSearchParams ─► n.parseParams(s),
//!                      n.serializeParams(list), its methods and more (url_params.rs)
//!              x[util.inspect.custom](depth, opts) ─► n.inspect(obj, opts) (util.inspect)
//!  out: the array of 9 numbers that lib/url.js keeps in its closure (node's urlComponents, a
//!       Uint32Array there; a plain array was the fastest of 3 forms, lib/url.js):
//!       protocol_end, username_end, host_start, host_end, port, pathname_start,
//!       search_start, hash_start, scheme_type (ada's numbers; 4294967295 = omitted)
//!  require("node:url") ─► make_node_url (the older half: node/more.rs) ─► { Url, parse, resolve,
//!       resolveObject, format, URL, URLPattern, URLSearchParams, domainToASCII, domainToUnicode,
//!       pathToFileURL, fileURLToPath, fileURLToPathBuffer, urlToHttpOptions } (node's order)
//!
//!  string in (research 38 section 5.1):  flatten (a GC point, before the view) ─► view
//!     Latin-1 and ASCII ─► ep9_url gets the view (0 copies)
//!     Latin-1 with a byte >= 0x80, or UTF-16 ─► UTF-8 in a reused scratch buffer (a lone
//!     surrogate becomes U+FFFD, as node's Utf8Value)
//!  string out: the href equals the ASCII input ─► the input string itself (0 allocations, as
//!     node; for most such inputs ep9_url gives only the offsets and makes no Url); else a new
//!     string from the href (ASCII)
//! ```
//!
//! Rust keeps no JS value between calls (H40 rule 4). It keeps bytes: the scratch buffers, and the
//! last base with its parsed form ([`with_base`]). Each call parses its href again (node's flow).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::RefCell;

use ep9_url::{Parsed, SchemeType, Url, UrlComponents};
use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, JsStr, JsString, Local, PropertyDescriptor};

use super::url_params;
use crate::keep;
use crate::node::{object_of, path_resolve, process::platform, run_lib};

/// The key of the record of `lib/url.js` in `K.mods` (not a module id).
pub(crate) const RECORD: &str = "ep9:url";

/// The globals of the record (node's: data properties, writable, not enumerable, configurable).
const GLOBALS: [&str; 2] = ["URL", "URLSearchParams"];

/// The number of values in the holder `out` (node's `kURLComponentsLength`).
const COMPONENTS: usize = 9;

/// A scratch buffer above this many bytes is dropped after its call (a huge URL does not keep
/// its memory for the life of the thread).
const SCRATCH_KEEP: usize = 64 * 1024;

/// A base above this many bytes is not kept for the next parse.
const BASE_KEEP: usize = 1024;

/// The host functions of `lib/url.js`: name, `length`, function.
const TABLE: [(&str, u32, HostFn); 18] = [
    ("parse", 3, host_parse),
    ("canParseMethod", 1, host_can_parse_method),
    ("update", 4, host_update),
    ("pathToFileURL", 4, host_path_to_file_url),
    ("domainToASCII", 1, host_domain_to_ascii),
    ("domainToUnicode", 1, host_domain_to_unicode),
    ("getOrigin", 1, host_get_origin),
    ("parseParams", 3, url_params::host_parse_params),
    ("serializeParams", 1, url_params::host_serialize_params),
    ("listOf", 5, url_params::host_list_of),
    ("copyList", 3, url_params::host_copy_list),
    ("paramsMethods", 1, url_params::host_params_methods),
    ("plainParams", 5, url_params::host_plain_params),
    ("slice", 3, url_params::host_slice),
    ("toUSVString", 1, url_params::host_to_usv_string),
    ("inspect", 2, crate::node::util_inspect),
    ("resolvePosix", 0, path_resolve::<false>),
    ("resolveWin32", 0, path_resolve::<true>),
];

/// The exports of `node:url` (research 38 phase U4b), in the order of node's `module.exports`
/// (`lib/url.js` of node v24.22.1).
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

/// The host object `n` of `lib/url.js`: [`TABLE`] and `n.platform` (node's `process.platform`,
/// which node's `fileURLToPath` reads).
pub(super) fn host_object<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    let n = object_of(cx, &TABLE, k.into())?;
    let p = cx.new_string(platform())?;
    cx.create_data_property_or_throw(n, "platform", p)?;
    Ok(n)
}

/// The text of `lib/url.js`.
pub(super) static SOURCE: &str = include_str!("lib/url.js");

/// Runs `lib/url.js` with its host functions, keeps its record and defines the globals `URL`
/// and `URLSearchParams` (node's data properties: writable, not enumerable, configurable).
pub(super) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let n = host_object(cx, k)?;
    let f = run_lib(cx, "node:internal/url", SOURCE)?;
    let record = cx.call(f, Local::undefined(), &[n.into()])?;
    keep::mods_set(cx, k, RECORD, record)?;
    let Some(o) = record.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: lib/url.js gave no record"));
    };
    for name in GLOBALS {
        let class = cx.get(o, name)?;
        let g = cx.global();
        cx.define_property_or_throw(g, name, PropertyDescriptor::data(class, true, false, true))?;
    }
    // R39 ticket A-1: the bench global of the boundary steps (cargo feature url-bench only).
    #[cfg(feature = "url-bench")]
    bench::install(cx, k)?;
    Ok(())
}

/// The brand checks of the record: `isURL`, `isURLSearchParams`, `isURLPattern`.
pub(crate) type BrandChecks<'s> = [Local<'s>; 3];

/// Whether `v` is a URL, a URLSearchParams or a URLPattern of this runtime (the brand checks of
/// the record): node marks the first 2 as not cloneable (`markTransferMode(this, false,
/// false)`), and its URLPattern is a C++ BaseObject with no clone step, so structuredClone
/// refuses them. The record is read from `K` (user code can write it): a broken entry is a
/// `TypeError`. `kept`: the checks, read once for all objects of a clone.
pub(crate) fn is_uncloneable<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    kept: &mut Option<BrandChecks<'s>>,
    v: Local<'s, JsObject>,
) -> JsResult<bool> {
    let checks = match *kept {
        Some(checks) => checks,
        None => {
            let Some(record) = keep::mods_get(cx, k, RECORD)?.and_then(|r| r.as_object()) else {
                return Err(broken_record(cx));
            };
            let mut checks = [Local::undefined(); 3];
            for (f, name) in checks
                .iter_mut()
                .zip(["isURL", "isURLSearchParams", "isURLPattern"])
            {
                *f = cx.get(record, name)?;
                if !cx.is_callable(*f) {
                    return Err(broken_record(cx));
                }
            }
            *kept.insert(checks)
        }
    };
    for f in checks {
        let r = cx.call(f, Local::undefined(), &[v.into()])?;
        if cx.to_boolean(r) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The `TypeError` of a broken `K.mods["ep9:url"]` (`web/fetch/mod.rs` uses it too).
pub(super) fn broken_record(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    cx.throw_type_error("ep9_rt: the keep table entry ep9:url is broken")
}

/// The body of `node:url` (its first load; `node/mod.rs` keeps it in `K.mods["node:url"]`): a
/// new object with the [`NODE_URL`] entries as data properties (node's `module.exports` is an
/// object literal): the older functions of `node/more.rs`, and the entries of the same name of the
/// record of `lib/url.js` (`URLPattern`, phase U6c: `url_pattern.rs` adds it to the record). So
/// `require("url").URL` is the class of the global `URL` even when user code has written the
/// global. The record is read from `K` (user code can write it): a broken entry is a `TypeError`.
pub(crate) fn make_node_url<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    let Some(record) = keep::mods_get(cx, k, RECORD)?.and_then(|r| r.as_object()) else {
        return Err(broken_record(cx));
    };
    let older = crate::node::older_url(cx, k, record)?;
    let o = cx.new_object();
    for &name in NODE_URL {
        let v = match older.iter().find(|(key, _)| *key == name) {
            Some((_, v)) => *v,
            None => cx.get(record, name)?,
        };
        if !cx.is_callable(v) {
            return Err(broken_record(cx));
        }
        cx.create_data_property_or_throw(o, name, v)?;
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

/// The string argument `i`, or a `TypeError` (lib/url.js passes strings only; so does
/// lib/fetch.js to `web/fetch/request.rs`).
pub(super) fn string_arg<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    i: usize,
    what: &str,
) -> JsResult<Local<'s, JsString>> {
    match args.get(i).as_string() {
        Some(s) => Ok(s),
        None => Err(cx.throw_type_error(&format!("ep9_rt: n.{what} needs a string"))),
    }
}

/// The optional string argument `i`: a string, or `None` for any other value (node's binding
/// reads a base only when it is a string).
fn opt_string_arg<'s>(args: &Args<'s>, i: usize) -> Option<Local<'s, JsString>> {
    args.get(i).as_string()
}

/// Writes the 8 offsets and the scheme type of a URL to the holder `out` (node's
/// `UpdateComponents`), in one `Cx::set_index_numbers` call.
fn write_components<'s>(
    cx: &mut Cx<'s>,
    out: Local<'s>,
    c: &UrlComponents,
    scheme_type: SchemeType,
) -> JsResult<()> {
    let Some(out) = out.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: the URL holder is not an object"));
    };
    // One call for the 9 numbers (H40 hook HH-10, form B-1): the set_index loop of node's
    // UpdateComponents, with the dense-store fast path that lib/url.js's urlComponents takes.
    let values: [f64; COMPONENTS] = [
        f64::from(c.protocol_end),
        f64::from(c.username_end),
        f64::from(c.host_start),
        f64::from(c.host_end),
        f64::from(c.port),
        f64::from(c.pathname_start),
        f64::from(c.search_start),
        f64::from(c.hash_start),
        f64::from(scheme_type as u32),
    ];
    cx.set_index_numbers(out, 0, &values)
}

/// The href of `url` as a JS string: `input` itself when `reuse` (the href is the input's
/// ASCII bytes), else a new string.
fn href_string<'s>(
    cx: &mut Cx<'s>,
    url: &Url,
    input: Local<'s, JsString>,
    reuse: bool,
) -> JsResult<Local<'s>> {
    if reuse {
        return Ok(input.into());
    }
    Ok(cx.new_string(url.href())?.into())
}

// ---- the host functions (node's src/node_url.cc) ------------------------------------------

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

/// The steps of `n.parse`; `write` gets the offsets and the scheme type of the URL. (The bench form
/// in `url/bench.rs` has another `write`.)
fn parse_with<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    what: &str,
    write: impl FnOnce(&mut Cx<'s>, &UrlComponents, SchemeType) -> JsResult<()>,
) -> JsResult<Local<'s>> {
    let input = string_arg(cx, args, 0, what)?;
    // Both flattens (GC points) come before the views.
    let flat_input = cx.flatten(input)?;
    let flat_base = match opt_string_arg(args, 1) {
        Some(b) => Some(cx.flatten(b)?),
        None => None,
    };
    with_scratch(|a, b| {
        let (bytes, ascii) = utf8_of(cx.json_units(flat_input), a);
        let parsed = match flat_base {
            Some(fb) => {
                let (text, _) = utf8_of(cx.json_units(fb), b);
                with_base(text, |base| ep9_url::parse_or_same(bytes, Some(base)))
            }
            None => Some(ep9_url::parse_or_same(bytes, None)),
        };
        match parsed {
            Some(Ok(Parsed::Same {
                components,
                scheme_type,
            })) => write(cx, &components, scheme_type)?,
            Some(Ok(Parsed::Url(url))) => {
                // The view of the input ends here.
                let same = ascii && url.as_bytes() == bytes;
                write(cx, url.components(), url.scheme_type())?;
                return href_string(cx, &url, input, same);
            }
            Some(Err(_)) | None => return Ok(Local::undefined()),
        }
        Ok(input.into())
    })
}

/// `n.parse(input, base, out)`: node's `BindingData::Parse` with no exception: the base (a
/// string, else none) is parsed first, then the input against it. On success the 9 numbers go
/// to `out` and the href comes back (the input string itself when the href equals its ASCII
/// text); on a failure of either parse, undefined (the caller throws `ERR_INVALID_URL`).
fn host_parse<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    parse_with(cx, &args, "parse", |cx, components, scheme_type| {
        write_components(cx, args.get(2), components, scheme_type)
    })
}

/// `n.canParseMethod(missing)`: the function `URL.canParse` (no constructor, no `prototype`).
/// `missing` throws node's ERR_MISSING_ARGS.
fn host_can_parse_method<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let missing = args.get(0);
    if !cx.is_callable(missing) {
        return Err(cx.throw_type_error("ep9_rt: n.canParseMethod needs a function"));
    }
    Ok(cx
        .new_builtin_closure(can_parse, "canParse", 1, missing)
        .into())
}

/// `URL.canParse(url, base)`: ToString of the URL, then of a base that is not undefined, then node's
/// `BindingData::CanParse` (`ep9_url::can_parse`).
fn can_parse<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if args.is_empty() {
        let missing = cx.closure_data(args.callee());
        return cx.call(missing, Local::undefined(), &[]);
    }
    let input = match args.get(0).as_string() {
        Some(s) => s,
        None => cx.to_string(args.get(0))?,
    };
    let base = match args.get(1) {
        b if b.is_undefined() => None,
        b => Some(match b.as_string() {
            Some(s) => s,
            None => cx.to_string(b)?,
        }),
    };
    let flat_input = cx.flatten(input)?;
    let flat_base = match base {
        Some(b) => Some(cx.flatten(b)?),
        None => None,
    };
    let ok = with_scratch(|a, b| {
        let (input_bytes, _) = utf8_of(cx.json_units(flat_input), a);
        match flat_base {
            Some(fb) => {
                let (base_bytes, _) = utf8_of(cx.json_units(fb), b);
                ep9_url::can_parse(input_bytes, Some(base_bytes))
            }
            None => ep9_url::can_parse(input_bytes, None),
        }
    });
    Ok(Local::boolean(ok))
}

/// The update actions of node's `url_update_action` (`lib/internal/url.js` `updateActions`).
const PROTOCOL: u32 = 0;
const HOST: u32 = 1;
const HOSTNAME: u32 = 2;
const PORT: u32 = 3;
const USERNAME: u32 = 4;
const PASSWORD: u32 = 5;
const PATHNAME: u32 = 6;
const SEARCH: u32 = 7;
const HASH: u32 = 8;
const HREF: u32 = 9;

/// Applies the setter of `action` to `url` with `value`: whether it took the value (node's
/// `result`; `set_search` and `set_hash` always do). `None` for an unknown action.
fn apply(url: &mut Url, action: u32, value: &[u8]) -> Option<bool> {
    Some(match action {
        PROTOCOL => url.set_protocol(value),
        HOST => url.set_host(value),
        HOSTNAME => url.set_hostname(value),
        PORT => url.set_port(value),
        USERNAME => url.set_username(value),
        PASSWORD => url.set_password(value),
        PATHNAME => url.set_pathname(value),
        SEARCH => {
            url.set_search(value);
            true
        }
        HASH => {
            url.set_hash(value);
            true
        }
        HREF => url.set_href(value),
        _ => return None,
    })
}

/// `n.update(href, action, value, out)`: node's `BindingData::Update`: the href is parsed
/// again (it can fail: an IDNA label can serialize to a form the parser refuses), then the
/// setter of `action` runs with `value`. On success the 9 numbers go to `out` and the new href
/// comes back (the `href` string itself when nothing changed); `false` when the href does not
/// parse or the setter refuses the value.
fn host_update<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let href = string_arg(cx, &args, 0, "update")?;
    let action = match args.get(1).as_number() {
        Some(a) if (0.0..=f64::from(HREF)).contains(&a) && a.fract() == 0.0 => a as u32,
        _ => return Err(cx.throw_type_error("ep9_rt: n.update has no such action")),
    };
    let value = string_arg(cx, &args, 2, "update")?;
    let flat_href = cx.flatten(href)?;
    let flat_value = cx.flatten(value)?;
    let updated = with_scratch(|a, b| {
        let (href_bytes, ascii) = utf8_of(cx.json_units(flat_href), a);
        let mut url = ep9_url::parse(href_bytes, None).ok()?;
        let (value_bytes, _) = utf8_of(cx.json_units(flat_value), b);
        if !apply(&mut url, action, value_bytes)? {
            return None;
        }
        let reuse = ascii && url.as_bytes() == href_bytes;
        Some((url, reuse))
    });
    let Some((url, reuse)) = updated else {
        return Ok(Local::boolean(false));
    };
    write_components(cx, args.get(3), url.components(), url.scheme_type())?;
    href_string(cx, &url, href, reuse)
}

// ---- the node:url host functions (phase U4b) ----------------------------------------------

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

/// `n.pathToFileURL(input, windows, hostname, out)`: node's `BindingData::PathToFileURL` (the
/// constructor's path forms; `input` is the resolved path, `hostname` the UNC host, a string,
/// else none). On success the 9 numbers go to `out` and the href comes back; `undefined` when
/// the encoded path does not parse and `false` when the host does not (the caller throws node's
/// `ERR_INVALID_URL`, with the host as `base` only for the second). node checks that the path
/// is not empty (it cannot be: the caller resolves it); here an empty path is the URL
/// `file:///`.
fn host_path_to_file_url<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let input = string_arg(cx, &args, 0, "pathToFileURL")?;
    let windows = cx.to_boolean(args.get(1));
    let hostname = opt_string_arg(&args, 2);
    let flat_input = cx.flatten(input)?;
    let flat_host = match hostname {
        Some(h) => Some(cx.flatten(h)?),
        None => None,
    };
    let made = with_scratch(|a, b| {
        let (path, _) = utf8_of(cx.json_units(flat_input), a);
        let host = flat_host.map(|h| utf8_of(cx.json_units(h), b).0);
        path_to_file_url(path, windows, host)
    });
    match made {
        FileUrl::Url(url) => {
            write_components(cx, args.get(3), url.components(), url.scheme_type())?;
            Ok(cx.new_string(url.href())?.into())
        }
        FileUrl::BadPath => Ok(Local::undefined()),
        FileUrl::BadHost => Ok(Local::boolean(false)),
    }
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

/// `n.domainToASCII(domain)` and `n.domainToUnicode(domain)`: [`domain_to`] on the string
/// argument (the caller converts it, as node's `${domain}`).
fn domain_host<'s>(cx: &mut Cx<'s>, args: &Args<'s>, unicode: bool) -> JsResult<Local<'s>> {
    let what = if unicode {
        "domainToUnicode"
    } else {
        "domainToASCII"
    };
    let domain = string_arg(cx, args, 0, what)?;
    let flat = cx.flatten(domain)?;
    let text = with_scratch(|a, _| {
        let (bytes, _) = utf8_of(cx.json_units(flat), a);
        domain_to(bytes, unicode)
    });
    Ok(cx.new_string(&text)?.into())
}

/// `n.domainToASCII(domain)`: node's `BindingData::DomainToASCII` ([`domain_to`]).
fn host_domain_to_ascii<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    domain_host(cx, &args, false)
}

/// `n.domainToUnicode(domain)`: node's `BindingData::DomainToUnicode` ([`domain_to`]).
fn host_domain_to_unicode<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    domain_host(cx, &args, true)
}

/// `n.getOrigin(input)`: node's `BindingData::GetOrigin` with no exception: the origin of the
/// URL `input` (no base; `Url::origin`), or `undefined` when it does not parse (the caller
/// throws node's `ERR_INVALID_URL`).
fn host_get_origin<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let input = string_arg(cx, &args, 0, "getOrigin")?;
    let flat = cx.flatten(input)?;
    let origin = with_scratch(|a, _| {
        let (bytes, _) = utf8_of(cx.json_units(flat), a);
        ep9_url::parse(bytes, None).ok().map(|u| u.origin())
    });
    match origin {
        Some(o) => Ok(cx.new_string(&o)?.into()),
        None => Ok(Local::undefined()),
    }
}

/// R39 ticket A-1 (BOUNDARY-SPLIT): the host functions of the boundary steps (cargo feature
/// `url-bench` only; `bench.rs`). Before the test module: clippy's items_after_test_module.
#[cfg(feature = "url-bench")]
mod bench;

#[cfg(test)]
mod tests;
