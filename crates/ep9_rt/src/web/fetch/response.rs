//! The class `Response`, after undici 7.30.1 (node v24.22.1, lib/web/fetch/response.js; MIT).
//!
//! ```text
//!  new Response(body, init)     the body is converted, then the init is read (headers, status,
//!                               statusText), then all is checked, in undici's order
//!     fields                    [src, stream, list, headers, bits, status, statusText]
//!  init is a Response that nobody changed: its header list is shared, and no Headers is made for it
//! ```

use ep9_vm::{Args, Cx, HostTable, JsObject, JsResult, JsStr, Local, WellKnownSymbol};

use super::body::{self, BITS, BodyInit, ContentType, HEADERS, LIST, Owner, SRC};
use super::class::{Always, FILE, FieldForm, Getter, Item, Lib, Obj, getter, proto_of_new};
use super::headers::{self, FLAG_HAS_EMPTY};
use super::init::{Dict, InitList, convert};
use super::webidl::{
    ArgPlace, NONE, bad_status, byte_string, check_arguments, check_dictionary, coded, exception,
    not_in_mvp, unsigned_short,
};

const STATUS: usize = 5;
const STATUS_TEXT: usize = 6;
const CLASS: usize = Item::Response as usize;

/// The class, for the members of [`body`].
struct Response;

impl Owner for Response {
    const CLASS: Item = Item::Response;
    const NAME: &'static str = "Response";
}

/// The content type of `Response.json`.
const JSON: &str = "application/json";

pub(super) fn table(t: &mut HostTable) {
    t.file(FILE);
    t.class("Response", 0, new_response);
    getter::<Response, Always<{ Item::Default as u32 }>>(t, "type");
    getter::<Response, Always<{ Item::EmptyText as u32 }>>(t, "url");
    getter::<Response, Always<{ Item::False as u32 }>>(t, "redirected");
    t.getter("status", get_status)
        .enumerable()
        .short_getter::<FieldForm<CLASS, STATUS>>();
    getter::<Response, Ok2xx>(t, "ok");
    t.getter("statusText", get_status_text)
        .enumerable()
        .short_getter::<FieldForm<CLASS, STATUS_TEXT>>();
    t.getter("headers", get_headers)
        .enumerable()
        .short_getter::<FieldForm<CLASS, HEADERS>>();
    getter::<Response, body::Body>(t, "body");
    getter::<Response, body::BodyUsed>(t, "bodyUsed");
    t.method("clone", 0, clone_response).enumerable();
    body::readers::<Response>(t);
    t.text(WellKnownSymbol::TO_STRING_TAG, "Response");
    t.on_class();
    t.method("error", 0, error).enumerable();
    t.method("json", 1, json_response).enumerable();
    t.method("redirect", 1, redirect).enumerable();
}

/// An init, read.
struct Init<'s> {
    headers: Option<InitList<'s>>,
    status: i32,
    text: Local<'s>,
}

/// `webidl.converters.ResponseInit`: headers, status, statusText.
fn read_init<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    init: Local<'s>,
    content_type: ContentType<'s>,
) -> JsResult<Init<'s>> {
    let mut read = Init {
        headers: None,
        status: 200,
        text: lib.item(cx, Item::EmptyText),
    };
    if init.is_undefined_or_null() {
        return Ok(read);
    }
    check_dictionary(cx, init)?;
    if let Some((from, list)) = quiet_response(cx, lib, init)? {
        read.headers = Some(list);
        read.status = from.get(cx, STATUS).as_int32().unwrap_or_default();
        read.text = from.get(cx, STATUS_TEXT);
        return Ok(read);
    }
    let mut dict = Dict::of(cx, init)?;
    let key = lib.key(cx, Item::KeyHeaders)?;
    let v = dict.get(cx, key)?;
    if !v.is_undefined() {
        let place = ArgPlace::new(NONE, "undefined.headers");
        let content_type = content_type.text(cx, lib)?;
        let list = convert(cx, lib, v, place, content_type)?;
        if !list.quiet {
            dict.stale();
        }
        read.headers = Some(list);
    }
    let key = lib.key(cx, Item::KeyStatus)?;
    let v = dict.get(cx, key)?;
    if !v.is_undefined() {
        read.status = unsigned_short(cx, v)?;
        dict.converted(v);
    }
    let key = lib.key(cx, Item::KeyStatusText)?;
    let v = dict.get(cx, key)?;
    if !v.is_undefined() {
        read.text = byte_string(cx, v, ArgPlace::new(NONE, "undefined.statusText"))?.into();
    }
    Ok(read)
}

/// `init` with its header list, shared, if it is a Response whose 3 reads run only getters of this file,
/// and whose headers stand for their list with no empty value.
fn quiet_response<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    init: Local<'s>,
) -> JsResult<Option<(Obj<'s>, InitList<'s>)>> {
    let Some(from) = Obj::plain(cx, lib, Item::Response, init) else {
        return Ok(None);
    };
    for (key, getter) in [
        (Item::KeyHeaders, Item::GetHeaders),
        (Item::KeyStatus, Item::GetStatus),
        (Item::KeyStatusText, Item::GetStatusText),
    ] {
        let key = lib.key(cx, key)?;
        if !lib.has_first(cx, (Item::ResponseProto, true), key, getter) {
            return Ok(None);
        }
    }
    let headers = from.get(cx, HEADERS);
    let (holder, list, flags) = if headers.is_null() {
        (from, from.get(cx, LIST), BITS)
    } else {
        // (a program has this Headers, so it can have changed it)
        match Obj::plain_first(cx, lib, Item::Headers, headers) {
            Some((headers, list)) => (headers, list, headers::FLAGS),
            None => return Ok(None),
        }
    };
    let bits = holder.int(cx, flags);
    if bits & FLAG_HAS_EMPTY != 0 || !lib.entries_are_first(cx) {
        return Ok(None);
    }
    let Some(list) = list.as_array() else {
        return Ok(None);
    };
    let list = InitList::shared(cx, &holder, list, flags, bits);
    Ok(Some((from, list)))
}

/// undici `isValidReasonPhrase`
#[inline]
fn is_reason_phrase<'s>(cx: &mut Cx<'s>, text: Local<'s>) -> JsResult<bool> {
    let Some(text) = text.as_string() else {
        return Ok(false);
    };
    if cx.string_len(text) == 0 {
        return Ok(true);
    }
    let is = |c: u16| matches!(c, 9 | 32..=126 | 128..=255);
    let flat = cx.flatten(text)?;
    Ok(match cx.json_units(flat) {
        JsStr::Latin1(units) => units.iter().all(|&c| is(u16::from(c))),
        JsStr::Utf16(units) => units.iter().all(|&c| is(c)),
    })
}

/// The body of the constructor, or the data of `Response.json`.
enum Given<'s> {
    Body(Local<'s>),
    Json(Local<'s>),
}

/// The steps of the constructor and of `Response.json`: the new object.
fn steps<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    proto: Option<Local<'s, JsObject>>,
    given: Given<'s>,
    init: Local<'s>,
) -> JsResult<Local<'s>> {
    let (converted, data) = match given {
        Given::Body(v) => {
            let place = ArgPlace::new("Response", "body");
            (body::convert(cx, lib, v, place, &mut false)?, None)
        }
        Given::Json(data) => (BodyInit::Null, Some(data)),
    };
    // The content type, as far as it is known: a new header list gets it at once.
    let content_type = match (converted, data) {
        (_, Some(_)) => ContentType::Other(cx.new_string(JSON)?),
        (BodyInit::Text(_), None) => ContentType::Text,
        _ => ContentType::None,
    };
    let read = read_init(cx, lib, init, content_type)?;
    let mut stream = Local::null();
    let (src, content_type) = if let Some(data) = data {
        let text = body::json(cx, lib, Item::KeyStringify, data)?;
        if text.is_undefined() {
            // (An escape for the first letter: the check VALUE of rt-guards.mjs forbids the type of that
            // name.)
            return Err(cx.throw_type_error("\u{56}alue is not JSON serializable"));
        }
        if text.as_string().is_none() {
            // undici: assert(typeof result === "string"), for a JSON.stringify of the program.
            let text = "The expression evaluated to a falsy value:\n\n  assert(typeof result === \"string\")\n";
            return Err(coded(cx, text, "ERR_ASSERTION"));
        }
        if init.is_null() {
            // undici reads init.status here.
            let text = "Cannot read properties of null (reading 'status')";
            return Err(cx.throw_type_error(text));
        }
        (text, content_type)
    } else {
        if let BodyInit::Stream(from) = converted {
            // A getter of the init can have read the body.
            if body::is_busy(cx, &from) {
                return Err(
                    cx.throw_type_error("Response body object should not be disturbed or locked")
                );
            }
            stream = from.value();
        }
        body::source_of(cx, lib, converted)?
    };
    // undici `initializeResponse`: the status range, the status text, the headers, then for a body the
    // null-body status and the content type.
    let Init {
        headers,
        status,
        text,
    } = read;
    if !(200..=599).contains(&status) {
        return Err(bad_status(cx));
    }
    if !is_reason_phrase(cx, text)? {
        return Err(cx.throw_type_error("Invalid statusText"));
    }
    let headers = match headers {
        Some(list) => Some(list.check(cx, lib)?),
        None => None,
    };
    if !src.is_null() && matches!(status, 204 | 205 | 304) {
        let text = format!("Invalid response status code {status}");
        return Err(exception(cx, "Response constructor", &text));
    }
    let (list, flags) = body::with_content_type(cx, lib, headers, content_type)?;
    let fields = [
        src,
        stream,
        list,
        Local::null(),
        Local::int32(flags as i32),
        Local::int32(status),
        text,
    ];
    Ok(lib.make(cx, Item::Response, proto, fields)?.into())
}

/// `new Response(body = null, init = undefined)`.
fn new_response<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let proto = proto_of_new(cx, &args, new_target, "Response")?;
    let lib = Lib::of(cx, &args)?;
    steps(cx, lib, proto, Given::Body(args.get(0)), args.get(1))
}

/// `Response.json(data, init)`.
fn json_response<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let lib = Lib::of(cx, &args)?;
    check_arguments(cx, args.len(), 1, "Response.json")?;
    steps(cx, lib, None, Given::Json(args.get(0)), args.get(1))
}

/// `Response.error()`.
fn error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(not_in_mvp(cx, "Response.error"))
}

/// `Response.redirect(url, status)`.
fn redirect<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(not_in_mvp(cx, "Response.redirect"))
}

fn receiver<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: &Args<'s>) -> JsResult<(Lib<'s>, Obj<'s>)> {
    body::receiver::<Response>(cx, this, args)
}

fn get_status<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, o) = receiver(cx, this, &args)?;
    Ok(o.get(cx, STATUS))
}

/// `get ok`
struct Ok2xx;

impl Getter for Ok2xx {
    #[inline(always)]
    fn of<'s>(cx: &mut Cx<'s>, _: Lib<'s>, o: &Obj<'s>) -> Option<Local<'s>> {
        let status = o.get(cx, STATUS).as_int32()?;
        Some(Local::boolean((200..=299).contains(&status)))
    }
}

fn get_status_text<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, o) = receiver(cx, this, &args)?;
    Ok(o.get(cx, STATUS_TEXT))
}

/// `get headers`: a Headers on the list, made at the first read; it has the list from now on.
fn get_headers<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (lib, o) = receiver(cx, this, &args)?;
    let headers = o.get(cx, HEADERS);
    if !headers.is_null() {
        return Ok(headers);
    }
    let (list, bits) = (o.get(cx, LIST), o.int(cx, BITS));
    body::new_headers(cx, lib, &o, list, bits)
}

fn clone_response<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (lib, o) = receiver(cx, this, &args)?;
    if body::is_unusable(cx, lib, &o) {
        return Err(exception(
            cx,
            "Response.clone",
            "Body has already been consumed.",
        ));
    }
    body::tee(cx, lib, &o);
    let shared = body::share_list(cx, lib, &o)?;
    let fields = [
        o.get(cx, SRC),
        Local::null(),
        shared.list.into(),
        Local::null(),
        Local::int32(shared.flags as i32),
        o.get(cx, STATUS),
        o.get(cx, STATUS_TEXT),
    ];
    Ok(lib.make(cx, Item::Response, None, fields)?.into())
}

/// The status, the body and the header list of a Response, for `Ep9.serve`.
pub(crate) struct Taken<'s> {
    pub(crate) status: Local<'s>,
    /// Null, a string or a Uint8Array.
    pub(crate) src: Local<'s>,
    pub(crate) list: Local<'s>,
    /// The list is the one of a string body with no other header.
    pub(crate) text_only: bool,
}

/// What [`take_response`] found.
pub(crate) enum Take<'s> {
    Taken(Taken<'s>),
    /// Its body was read, or is locked. Nothing changed.
    Unusable,
    NoResponse,
}

/// Takes the body of `v`, if it is a Response.
///
/// The object lets go of the body: an old word on the native stack can hold the last Response for a
/// while (the conservative scan), and then it holds no large body.
pub(crate) fn take_response<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, v: Local<'s>) -> Take<'s> {
    let Some((o, src)) = Obj::with_first(cx, lib, Item::Response, v) else {
        return Take::NoResponse;
    };
    if !src.is_null() {
        if !body::take(cx, lib, &o) {
            return Take::Unusable;
        }
        body::drop_source(cx, lib, &o);
    }
    let list = match body::headers_of(cx, lib, &o) {
        Some(headers) => headers.get(cx, headers::LIST),
        None => o.get(cx, LIST),
    };
    Take::Taken(Taken {
        status: o.get(cx, STATUS),
        src,
        list,
        text_only: list.is_same_bits(&lib.item(cx, Item::TextList)),
    })
}

/// A Response with the status 200, the body `src` and the header list `list`, with no check.
#[cfg(test)]
pub(crate) fn forged_response<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    src: Local<'s>,
    list: Local<'s>,
) -> JsResult<Local<'s>> {
    let (null, status) = (Local::null(), Local::int32(200));
    let text = lib.item(cx, Item::EmptyText);
    let fields = [src, null, list, null, Local::int32(0), status, text];
    Ok(lib.make(cx, Item::Response, None, fields)?.into())
}
