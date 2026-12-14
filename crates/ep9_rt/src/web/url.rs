//! Map M4 W7: the globals `URL` (research 38 phase U4, route URL-U4-RT) and `URLSearchParams`
//! (piece P4a USP), embedded JS on 3 host functions over the URL parser `ep9_url` (the port of
//! ada-url v4.1.1).
//!
//! `lib/url.js` is a port of node v24.22.1's `lib/internal/url.js`: the URL class (its state is
//! in JS: the href and 9 numbers; the getters slice the href) and the URLSearchParams part (with
//! the `lib/internal/querystring.js` and `lib/querystring.js` helpers it uses; MIT:
//! `THIRD-PARTY-LICENSE`). The host functions here are a port of the `Parse`, `CanParse` and
//! `Update` steps of node's `src/node_url.cc` (MIT); they run no JS and throw nothing for a bad
//! URL: the JS throws node's error (research 38 section 8.1). A 4th entry, `n.inspect`, is the
//! builtin of `util.inspect` (`node/util.rs`): the custom inspect methods call it, as node's call
//! their own `inspect`, not one that a caller passes. The file runs once, at the bootstrap; its
//! record stays in `K.mods["ep9:url"]`:
//!
//! | Key | What |
//! |---|---|
//! | `URL` | the class (the global) |
//! | `URLSearchParams` | the class (the global) |
//! | `isURL(v)` | the brand check of a URL (node's `isURLInstance`; structuredClone refuses a URL) |
//! | `isURLSearchParams(v)` | the brand check of a URLSearchParams (structuredClone refuses it) |
//!
//! The hooks of node's static blocks (the list and the URL context of a URLSearchParams, the
//! "modified" mark of a URL) are not in the record: user code can reach `K` (debt KEEP-SYM).
//!
//! ```text
//!  lib/url.js  new URL(input, base) ─► n.parse(input, base, out) ─► href | undefined
//!              URL.canParse(input, base) ─► n.canParse(input, base) ─► bool
//!              url.x = v ─► n.update(href, action, v, out) ─► href | false
//!                      (actions: 0 protocol, 1 host, 2 hostname, 3 port, 4 username,
//!                       5 password, 6 pathname, 7 search, 8 hash, 9 href)
//!              x[util.inspect.custom](depth, opts) ─► n.inspect(obj, opts) (util.inspect)
//!  out: the array of 9 numbers that lib/url.js keeps in its closure (node's urlComponents, a
//!       Uint32Array there; a plain array was the fastest of 3 forms, lib/url.js):
//!       protocol_end, username_end, host_start, host_end, port, pathname_start,
//!       search_start, hash_start, scheme_type (ada's numbers; 4294967295 = omitted)
//!
//!  string in (research 38 section 5.1):  flatten (a GC point, before the view) ─► view
//!     Latin-1 and ASCII ─► ep9_url gets the view (0 copies)
//!     Latin-1 with a byte >= 0x80, or UTF-16 ─► UTF-8 in a reused scratch buffer (a lone
//!     surrogate becomes U+FFFD, as node's Utf8Value)
//!  string out: the href equals the ASCII input ─► the input string itself (0 allocations, as
//!     node); else a new string from the href (ASCII)
//! ```
//!
//! Rust keeps no JS value and no URL between calls (H40 rule 4): the scratch buffers hold bytes
//! only, and each call parses its href again (node's flow).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::RefCell;

use ep9_url::Url;
use ep9_vm::{Args, Cx, HostFn, JsObject, JsResult, JsStr, JsString, Local, PropertyDescriptor};

use crate::keep;
use crate::node::{object_of, run_lib};

/// The key of the record of `lib/url.js` in `K.mods` (not a module id).
pub(crate) const RECORD: &str = "ep9:url";

/// The globals of the record (node's: data properties, writable, not enumerable, configurable).
const GLOBALS: [&str; 2] = ["URL", "URLSearchParams"];

/// The number of values in the holder `out` (node's `kURLComponentsLength`).
const COMPONENTS: usize = 9;

/// A scratch buffer above this many bytes is dropped after its call (a huge URL does not keep
/// its memory for the life of the thread).
const SCRATCH_KEEP: usize = 64 * 1024;

/// The host functions of `lib/url.js`: name, `length`, function.
const TABLE: [(&str, u32, HostFn); 4] = [
    ("parse", 3, host_parse),
    ("canParse", 2, host_can_parse),
    ("update", 4, host_update),
    ("inspect", 2, crate::node::util_inspect),
];

/// Runs `lib/url.js` with its host functions, keeps its record and defines the globals `URL`
/// and `URLSearchParams` (node's data properties: writable, not enumerable, configurable).
pub(super) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let n = object_of(cx, &TABLE, k.into())?;
    let f = run_lib(cx, "node:internal/url", include_str!("lib/url.js"))?;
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
    Ok(())
}

/// Whether `v` is a URL or a URLSearchParams of this runtime (the brand checks of the record):
/// node marks both as not cloneable (`markTransferMode(this, false, false)`), so
/// structuredClone refuses them. The record is read from `K` (user code can write it): a broken
/// entry is a `TypeError`.
pub(crate) fn is_uncloneable<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    v: Local<'s, JsObject>,
) -> JsResult<bool> {
    let Some(record) = keep::mods_get(cx, k, RECORD)?.and_then(|r| r.as_object()) else {
        return Err(broken_record(cx));
    };
    for check in ["isURL", "isURLSearchParams"] {
        let f = cx.get(record, check)?;
        if !cx.is_callable(f) {
            return Err(broken_record(cx));
        }
        let r = cx.call(f, Local::undefined(), &[v.into()])?;
        if cx.to_boolean(r) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn broken_record(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    cx.throw_type_error("ep9_rt: the keep table entry ep9:url is broken")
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
/// in `buf` (a lone surrogate becomes U+FFFD).
fn utf8_of<'a>(units: JsStr<'a>, buf: &'a mut Vec<u8>) -> (&'a [u8], bool) {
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
/// [`SCRATCH_KEEP`].
fn with_scratch<R>(f: impl FnOnce(&mut Vec<u8>, &mut Vec<u8>) -> R) -> R {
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

/// The string argument `i`, or a `TypeError` (lib/url.js passes strings only).
fn string_arg<'s>(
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

/// Writes the 8 offsets and the scheme type of `url` to the holder `out` (node's
/// `UpdateComponents`).
fn write_components<'s>(cx: &mut Cx<'s>, out: Local<'s>, url: &Url) -> JsResult<()> {
    let Some(out) = out.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: the URL holder is not an object"));
    };
    let c = url.components();
    let values: [u32; COMPONENTS] = [
        c.protocol_end,
        c.username_end,
        c.host_start,
        c.host_end,
        c.port,
        c.pathname_start,
        c.search_start,
        c.hash_start,
        url.scheme_type() as u32,
    ];
    for (i, v) in values.into_iter().enumerate() {
        cx.set_index(out, i as u64, Local::number(f64::from(v)), true)?;
    }
    Ok(())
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
    let input = string_arg(cx, &args, 0, "parse")?;
    let base = opt_string_arg(&args, 1);
    // Both flattens (GC points) come before the views.
    let flat_input = cx.flatten(input)?;
    let flat_base = match base {
        Some(b) => Some(cx.flatten(b)?),
        None => None,
    };
    let parsed = with_scratch(|a, b| {
        let base_url = match flat_base {
            Some(fb) => {
                let (bytes, _) = utf8_of(cx.json_units(fb), b);
                match ep9_url::parse(bytes, None) {
                    Ok(u) => Some(u),
                    Err(_) => return None,
                }
            }
            None => None,
        };
        let (bytes, ascii) = utf8_of(cx.json_units(flat_input), a);
        let url = ep9_url::parse(bytes, base_url.as_ref()).ok()?;
        let reuse = ascii && url.as_bytes() == bytes;
        Some((url, reuse))
    });
    let Some((url, reuse)) = parsed else {
        return Ok(Local::undefined());
    };
    write_components(cx, args.get(2), &url)?;
    href_string(cx, &url, input, reuse)
}

/// `n.canParse(input, base)`: node's `BindingData::CanParse`: `ep9_url::can_parse` of the
/// input and the base (a string, else none).
fn host_can_parse<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let input = string_arg(cx, &args, 0, "canParse")?;
    let base = opt_string_arg(&args, 1);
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
    write_components(cx, args.get(3), &url)?;
    href_string(cx, &url, href, reuse)
}

#[cfg(test)]
mod tests;
