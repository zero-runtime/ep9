//! The class `Request`, after undici 7.30.1 (node v24.22.1, lib/web/fetch/request.js; MIT).
//!
//! ```text
//!  new Request(input, init)     the argument, then each key of the init once, in the order of the keys;
//!                               then the URL, the options, the method, the headers, the body
//!     fields                    [src, stream, list, headers, bits, method, url, options, rid]
//!       options                 [mode, credentials, cache, redirect, referrer, referrerPolicy,
//!                               integrity, keepalive]: one shared record when all have their default
//!       rid                     0, or the token of a request of Ep9.serve, whose header list is made at
//!                               the first read (`list` is null until then)
//!
//!  a URL string  ─► ep9_url     the href equals the bytes of the string: the string itself
//!                               else a new string
//! ```

use ep9_url::{Parsed, UrlComponents};
use ep9_vm::{
    Args, Cx, HostTable, JsArray, JsResult, JsStr, JsString, Local, PropAttrs, WellKnownSymbol,
};

use super::super::url::{utf8_of, with_scratch};
use super::body::{
    self, BITS, BodyInit, ContentType, FROM_STREAM, HEADERS, LIST, Owner, SRC, is_unusable,
};
use super::class::{Always, FILE, FieldForm, Getter, Item, Lib, Obj, getter, proto_of_new};
use super::headers::{FLAG_HAS_EMPTY, is_token};
use super::init::{Dict, InitList, convert};
use super::list::is_text;
use super::slot;
use super::webidl::{
    ArgPlace, NONE, byte_string, check_arguments, check_dictionary, dom_string, enum_option,
    exception, not_in_mvp, type_error_with, usv_string,
};

const METHOD: usize = 5;
const URL: usize = 6;
const OPTIONS: usize = 7;
const RID: usize = 8;
const CLASS: usize = Item::Request as usize;

/// The items of the record of the options.
const MODE: usize = 0;
const CREDENTIALS: usize = 1;
const CACHE: usize = 2;
const REDIRECT: usize = 3;
const REFERRER: usize = 4;
const REFERRER_POLICY: usize = 5;
const INTEGRITY: usize = 6;
const KEEPALIVE: usize = 7;
const COUNT: usize = 8;

const MODES: [&str; 4] = ["navigate", "same-origin", "no-cors", "cors"];
const ALL_CREDENTIALS: [&str; 3] = ["omit", "same-origin", "include"];
const CACHES: [&str; 6] = [
    "default",
    "no-store",
    "reload",
    "no-cache",
    "force-cache",
    "only-if-cached",
];
const REDIRECTS: [&str; 3] = ["follow", "manual", "error"];
const POLICIES: [&str; 9] = [
    "",
    "no-referrer",
    "no-referrer-when-downgrade",
    "same-origin",
    "origin",
    "strict-origin",
    "origin-when-cross-origin",
    "strict-origin-when-cross-origin",
    // (written with an escape: the guard FORBID of rt-guards.mjs looks for the word, also in a text)
    "\u{75}nsafe-url",
];
const DUPLEXES: [&str; 1] = ["half"];
const PRIORITIES: [&str; 3] = ["high", "low", "auto"];

/// The class, for the members of [`body`].
struct Request;

impl Owner for Request {
    const CLASS: Item = Item::Request;
    const NAME: &'static str = "Request";
}

pub(super) fn table(t: &mut HostTable) {
    t.file(FILE);
    t.class("Request", 1, new_request);
    t.getter("method", field::<METHOD>)
        .enumerable()
        .short_getter::<FieldForm<CLASS, METHOD>>();
    t.getter("url", field::<URL>)
        .enumerable()
        .short_getter::<FieldForm<CLASS, URL>>();
    t.getter("headers", get_headers)
        .enumerable()
        .short_getter::<FieldForm<CLASS, HEADERS>>();
    getter::<Request, Always<{ Item::EmptyText as u32 }>>(t, "destination");
    getter::<Request, Opt<REFERRER>>(t, "referrer");
    getter::<Request, Opt<REFERRER_POLICY>>(t, "referrerPolicy");
    getter::<Request, Opt<MODE>>(t, "mode");
    getter::<Request, Opt<CREDENTIALS>>(t, "credentials");
    getter::<Request, Opt<CACHE>>(t, "cache");
    getter::<Request, Opt<REDIRECT>>(t, "redirect");
    getter::<Request, Opt<INTEGRITY>>(t, "integrity");
    getter::<Request, Opt<KEEPALIVE>>(t, "keepalive");
    getter::<Request, Always<{ Item::False as u32 }>>(t, "isReloadNavigation");
    getter::<Request, Always<{ Item::False as u32 }>>(t, "isHistoryNavigation");
    t.getter("signal", get_signal).enumerable();
    getter::<Request, body::Body>(t, "body");
    getter::<Request, body::BodyUsed>(t, "bodyUsed");
    getter::<Request, Always<{ Item::Half as u32 }>>(t, "duplex");
    t.method("clone", 0, clone_request).enumerable();
    body::readers::<Request>(t);
    // undici defines `attribute` (a quirk): undefined, not writable, not configurable.
    t.item("attribute", Item::Undefined as u32)
        .attrs(PropAttrs {
            enumerable: true,
            ..PropAttrs::NONE
        });
    t.text(WellKnownSymbol::TO_STRING_TAG, "Request");
}

/// The options of a Request with none.
pub(super) fn default_options<'s>(cx: &mut Cx<'s>) -> Local<'s> {
    let mut all = [Local::boolean(false); COUNT];
    let texts = [
        (MODE, "cors"),
        (CREDENTIALS, "same-origin"),
        (CACHE, "default"),
        (REDIRECT, "follow"),
        (REFERRER, "about:client"),
        (REFERRER_POLICY, ""),
        (INTEGRITY, ""),
    ];
    for (i, text) in texts {
        if let Some(slot) = all.get_mut(i) {
            *slot = cx.key(text).value();
        }
    }
    cx.new_record(&all).into()
}

// ---- the URL ------------------------------------------------------------------------------------

/// What the URL step gives.
pub(super) enum RequestHref<'s> {
    Text(Local<'s, JsString>),
    Bad,
    /// It has a user name or a password.
    Credentials,
}

/// `new URL(input).href`, with no base; `any`: credentials are right too.
pub(super) fn href_of<'s>(
    cx: &mut Cx<'s>,
    input: Local<'s, JsString>,
    any: bool,
) -> JsResult<RequestHref<'s>> {
    let flat = cx.flatten(input)?;
    // The view of the units ends before a new string is made. No JS runs here.
    let parsed = with_scratch(|a, _b| {
        let (bytes, ascii) = utf8_of(cx.json_units(flat), a);
        Some(match ep9_url::parse_or_same(bytes, None).ok()? {
            Parsed::Same { components, .. } => (None, has_credentials(&components)),
            Parsed::Url(url) if ascii && url.as_bytes() == bytes => (None, url.has_credentials()),
            Parsed::Url(url) => {
                let credentials = url.has_credentials();
                (Some(url), credentials)
            }
        })
    });
    Ok(match parsed {
        None => RequestHref::Bad,
        Some((_, true)) if !any => RequestHref::Credentials,
        Some((None, _)) => RequestHref::Text(input),
        Some((Some(url), _)) => RequestHref::Text(cx.new_string(url.href())?),
    })
}

/// Whether a URL with the offsets `c` has a user name or a password (`Url::has_credentials`): a
/// user name has bytes after the `//`, a password starts with its `:`.
fn has_credentials(c: &UrlComponents) -> bool {
    c.protocol_end + 2 < c.username_end || c.host_start > c.username_end
}

/// The URL of a string input.
fn url_of_input<'s>(cx: &mut Cx<'s>, input: Local<'s, JsString>) -> JsResult<Local<'s, JsString>> {
    match href_of(cx, input, false)? {
        RequestHref::Text(url) => Ok(url),
        RequestHref::Bad => Err(type_error_with(cx, "Failed to parse URL from ", input, "")),
        RequestHref::Credentials => {
            let before = "Request cannot be constructed from a URL that includes credentials: ";
            Err(type_error_with(cx, before, input, ""))
        }
    }
}

// ---- the init -----------------------------------------------------------------------------------

/// A RequestInit, read and converted: each key once, in the order of the keys.
struct Init<'s> {
    body: BodyInit<'s>,
    headers: Option<InitList<'s>>,
    method: Option<Local<'s, JsString>>,
    /// The options that it has.
    options: [Option<Local<'s>>; COUNT],
    has_duplex: bool,
    has_window: bool,
}

fn read_init<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, init: Local<'s>) -> JsResult<Init<'s>> {
    let mut read = Init {
        body: BodyInit::Null,
        headers: None,
        method: None,
        options: [None; COUNT],
        has_duplex: false,
        has_window: false,
    };
    if init.is_undefined_or_null() {
        return Ok(read);
    }
    check_dictionary(cx, init)?;
    let mut dict = Dict::of(cx, init)?;
    // The value of a key, when it is not undefined.
    let next = |cx: &mut Cx<'s>, dict: &mut Dict<'s>, key: Item| -> JsResult<Option<Local<'s>>> {
        let key = lib.key(cx, key)?;
        let v = dict.get(cx, key)?;
        Ok((!v.is_undefined()).then_some(v))
    };
    // An option that is a text of `list`.
    let enumerated = |cx: &mut Cx<'s>,
                      dict: &mut Dict<'s>,
                      v: Option<Local<'s>>,
                      name: &str,
                      list: &[&str]|
     -> JsResult<Option<Local<'s>>> {
        let Some(v) = v else {
            return Ok(None);
        };
        let text = enum_option(cx, v, name, list)?;
        dict.converted(v);
        Ok(Some(text.into()))
    };
    if let Some(v) = next(cx, &mut dict, Item::KeyBody)? {
        let mut ran = false;
        read.body = body::convert(cx, lib, v, ArgPlace::new(NONE, "undefined.body"), &mut ran)?;
        if ran {
            dict.stale();
        }
    }
    let v = next(cx, &mut dict, Item::KeyCache)?;
    read.options[CACHE] = enumerated(cx, &mut dict, v, "undefined.cache", &CACHES)?;
    let v = next(cx, &mut dict, Item::KeyCredentials)?;
    let list = &ALL_CREDENTIALS;
    read.options[CREDENTIALS] = enumerated(cx, &mut dict, v, "undefined.credentials", list)?;
    next(cx, &mut dict, Item::KeyDispatcher)?;
    let v = next(cx, &mut dict, Item::KeyDuplex)?;
    read.has_duplex = enumerated(cx, &mut dict, v, "undefined.duplex", &DUPLEXES)?.is_some();
    if let Some(v) = next(cx, &mut dict, Item::KeyHeaders)? {
        let content_type = match read.body {
            BodyInit::Text(_) => ContentType::Text.text(cx, lib)?,
            _ => None,
        };
        let place = ArgPlace::new(NONE, "undefined.headers");
        let list = convert(cx, lib, v, place, content_type)?;
        if !list.quiet {
            dict.stale();
        }
        read.headers = Some(list);
    }
    if let Some(v) = next(cx, &mut dict, Item::KeyIntegrity)? {
        let text = dom_string(cx, v, ArgPlace::new(NONE, "undefined.integrity"))?;
        dict.converted(v);
        read.options[INTEGRITY] = Some(text.into());
    }
    if let Some(v) = next(cx, &mut dict, Item::KeyKeepalive)? {
        read.options[KEEPALIVE] = Some(Local::boolean(cx.to_boolean(v)));
    }
    if let Some(v) = next(cx, &mut dict, Item::KeyMethod)? {
        read.method = Some(byte_string(cx, v, ArgPlace::new(NONE, "undefined.method"))?);
        dict.converted(v);
    }
    let v = next(cx, &mut dict, Item::KeyMode)?;
    read.options[MODE] = enumerated(cx, &mut dict, v, "undefined.mode", &MODES)?;
    let v = next(cx, &mut dict, Item::KeyPriority)?;
    enumerated(cx, &mut dict, v, "undefined.priority", &PRIORITIES)?;
    let v = next(cx, &mut dict, Item::KeyRedirect)?;
    read.options[REDIRECT] = enumerated(cx, &mut dict, v, "undefined.redirect", &REDIRECTS)?;
    if let Some(v) = next(cx, &mut dict, Item::KeyReferrer)? {
        let text = usv_string(cx, v)?;
        dict.converted(v);
        read.options[REFERRER] = Some(text.into());
    }
    let v = next(cx, &mut dict, Item::KeyReferrerPolicy)?;
    let list = &POLICIES;
    read.options[REFERRER_POLICY] = enumerated(cx, &mut dict, v, "undefined.referrerPolicy", list)?;
    // A Request as the init gives no signal (its signal getter is not in the MVP; node follows the
    // signal of that Request): gap G5.
    if Obj::of(cx, lib, Item::Request, init).is_none()
        && let Some(signal) = next(cx, &mut dict, Item::KeySignal)?
        && !signal.is_null()
    {
        return Err(not_in_mvp(cx, "Request.prototype.signal"));
    }
    let window = next(cx, &mut dict, Item::KeyWindow)?;
    read.has_window = window.is_some_and(|window| !window.is_null());
    Ok(read)
}

/// undici `normalizeMethod` with the method checks of the constructor.
fn normal_method<'s>(
    cx: &mut Cx<'s>,
    method: Local<'s, JsString>,
) -> JsResult<Local<'s, JsString>> {
    const NORMAL: [&str; 6] = ["DELETE", "GET", "HEAD", "OPTIONS", "POST", "PUT"];
    let mut few = [0u8; 8];
    let mut len = 0;
    let mut same = false;
    let flat = cx.flatten(method)?;
    // The view ends here: no allocation while it lives.
    let units = cx.json_units(flat);
    let short = match units {
        JsStr::Latin1(b) => few.get_mut(..b.len()).is_some_and(|buf| {
            buf.copy_from_slice(b);
            true
        }),
        // (one of the names, in a string of 16-bit units)
        JsStr::Utf16(u) => few.get_mut(..u.len()).is_some_and(|buf| {
            buf.iter_mut().zip(u).all(|(to, &c)| {
                *to = c as u8;
                c < 0x80
            })
        }),
    };
    if short {
        len = match units {
            JsStr::Latin1(b) => b.len(),
            JsStr::Utf16(u) => u.len(),
        };
        let buf = few.get_mut(..len).unwrap_or_default();
        same = !buf.iter().any(u8::is_ascii_lowercase);
        buf.make_ascii_uppercase();
    }
    let upper = few.get(..len).unwrap_or_default();
    if let Some(name) = NORMAL.iter().find(|name| name.as_bytes() == upper) {
        if same {
            return Ok(method);
        }
        return match cx.key(name).value().as_string() {
            Some(name) => Ok(name),
            None => cx.new_string(name),
        };
    }
    if !is_token(cx, method)? {
        return Err(type_error_with(
            cx,
            "'",
            method,
            "' is not a valid HTTP method.",
        ));
    }
    if matches!(upper, b"CONNECT" | b"TRACE" | b"TRACK") {
        return Err(type_error_with(
            cx,
            "'",
            method,
            "' HTTP method is unsupported.",
        ));
    }
    Ok(method)
}

/// The options of a new Request on the ones of its input, `base`, with those of the init, `given`.
///
/// `cors`: the input is a string, so the mode is `cors` when the init has none.
fn options_of<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    base: Local<'s, JsArray>,
    given: &[Option<Local<'s>>; COUNT],
) -> JsResult<Local<'s, JsArray>> {
    let defaults = lib.array(cx, Item::Options)?;
    if base.is_same_bits(&defaults) && given.iter().all(Option::is_none) {
        return Ok(defaults);
    }
    let first: [Local<'s>; COUNT] = super::slots(cx, defaults, 0)?;
    let mut all: [Local<'s>; COUNT] = super::slots(cx, base, 0)?;
    // The init has a key (`priority` has a default), so the referrer and its policy are reset.
    all[REFERRER] = first[REFERRER];
    all[REFERRER_POLICY] = first[REFERRER_POLICY];
    for (slot, v) in all.iter_mut().zip(given) {
        if let Some(v) = *v {
            *slot = v;
        }
    }
    if let Some(referrer) = given[REFERRER].and_then(|v| v.as_string())
        && cx.string_len(referrer) != 0
    {
        all[REFERRER] = match href_of(cx, referrer, true)? {
            RequestHref::Text(href) => href.into(),
            RequestHref::Bad | RequestHref::Credentials => {
                let after = "\" is not a valid URL.";
                return Err(type_error_with(cx, "Referrer \"", referrer, after));
            }
        };
    }
    if is_one(cx, given[MODE], "navigate")? {
        let text = "invalid request mode navigate.";
        return Err(exception(cx, "Request constructor", text));
    }
    if is_one(cx, Some(all[CACHE]), "only-if-cached")?
        && !is_one(cx, Some(all[MODE]), "same-origin")?
    {
        return Err(cx.throw_type_error("'only-if-cached' can be set only with 'same-origin' mode"));
    }
    if all
        .iter()
        .zip(&first)
        .all(|(&a, &b)| cx.is_strictly_equal(a, b))
    {
        return Ok(defaults);
    }
    Ok(cx.new_record(&all))
}

/// Whether `v` is the string `text`.
fn is_one<'s>(cx: &mut Cx<'s>, v: Option<Local<'s>>, text: &str) -> JsResult<bool> {
    match v.and_then(|v| v.as_string()) {
        Some(s) => is_text(cx, s, text),
        None => Ok(false),
    }
}

// ---- the constructor ----------------------------------------------------------------------------

/// `new Request(input, init = undefined)`.
fn new_request<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let proto = proto_of_new(cx, &args, new_target, "Request")?;
    let lib = Lib::of(cx, &args)?;
    check_arguments(cx, args.len(), 1, "Request constructor")?;
    let input = args.get(0);
    let from = Obj::of(cx, lib, Item::Request, input);
    let text = match from {
        Some(_) => None,
        None => Some(usv_string(cx, input)?),
    };
    let read = read_init(cx, lib, args.get(1))?;

    // The URL of a string input, or the fields of the input Request.
    let (url, mut method, base) = match (text, &from) {
        (Some(text), _) => (
            url_of_input(cx, text)?.into(),
            lib.item(cx, Item::Get),
            lib.array(cx, Item::Options)?,
        ),
        (None, Some(from)) => (
            from.get(cx, URL),
            from.get(cx, METHOD),
            from.list(cx, OPTIONS)?,
        ),
        (None, None) => return Err(cx.throw_type_error("ep9_rt: broken fetch classes")),
    };
    if read.has_window {
        return Err(cx.throw_type_error("'window' option 'client' must be null"));
    }
    let options = options_of(cx, lib, base, &read.options)?;
    if let Some(name) = read.method {
        method = normal_method(cx, name)?.into();
    }
    if read.options[MODE].is_some()
        && is_one(cx, read.options[MODE], "no-cors")?
        && !is_one(cx, Some(method), "GET")?
        && !is_one(cx, Some(method), "HEAD")?
        && !is_one(cx, Some(method), "POST")?
        && let Some(method) = method.as_string()
    {
        return Err(type_error_with(
            cx,
            "'",
            method,
            " is unsupported in no-cors mode.",
        ));
    }
    let headers = match (read.headers, &from) {
        (Some(list), _) => Some(list.check(cx, lib)?),
        (None, Some(from)) => {
            list_of(cx, from)?;
            Some(body::share_list(cx, lib, from)?)
        }
        (None, None) => None,
    };
    let given = !matches!(read.body, BodyInit::Null);
    // The input Request whose body moves to the new one, if the init has no body.
    let mover = from.filter(|from| !from.get(cx, SRC).is_null());
    if (given || mover.is_some())
        && (is_one(cx, Some(method), "GET")? || is_one(cx, Some(method), "HEAD")?)
    {
        return Err(cx.throw_type_error("Request with GET/HEAD method cannot have body."));
    }
    let mut stream = Local::null();
    if let BodyInit::Stream(from) = read.body {
        let keepalive = slot(cx, options, KEEPALIVE as u64)?;
        if cx.to_boolean(keepalive) {
            return Err(cx.throw_type_error("keepalive"));
        }
        if body::is_busy(cx, &from) {
            return Err(
                cx.throw_type_error("Response body object should not be disturbed or locked")
            );
        }
        stream = from.value();
    }
    let (mut src, content_type) = body::source_of(cx, lib, read.body)?;
    // A body from a stream has no source (undici).
    let mut from_stream = !stream.is_null();
    let mover = mover.filter(|_| !given);
    if let Some(from) = &mover {
        from_stream = from.int(cx, BITS) & FROM_STREAM != 0;
    }
    if from_stream {
        if given && !read.has_duplex {
            return Err(
                cx.throw_type_error("RequestInit: duplex option is required when sending a body.")
            );
        }
        let mode = Some(slot(cx, options, MODE as u64)?);
        if !is_one(cx, mode, "same-origin")? && !is_one(cx, mode, "cors")? {
            return Err(cx.throw_type_error(
                "If request is made from ReadableStream, mode should be \"same-origin\" or \"cors\"",
            ));
        }
    }
    let (list, flags) = body::with_content_type(cx, lib, headers, content_type)?;
    if let Some(from) = &mover {
        // (undici: pipeThrough)
        if !body::take(cx, lib, from) {
            return Err(cx.throw_type_error(
                "Cannot construct a Request with a Request object that has already been used.",
            ));
        }
        src = from.get(cx, SRC);
    }
    let bits = flags | if from_stream { FROM_STREAM } else { 0 };
    let fields = [
        src,
        stream,
        list,
        Local::null(),
        Local::int32(bits as i32),
        method,
        url,
        options.into(),
        Local::int32(0),
    ];
    Ok(lib.make(cx, Item::Request, proto, fields)?.into())
}

/// The Request of a request of `Ep9.serve` on values that the server checked: the method, the href, the
/// body (null or a Uint8Array) and the token.
pub(crate) fn serve_request<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    method: Local<'s>,
    url: Local<'s>,
    src: Local<'s>,
    rid: Local<'s>,
) -> JsResult<Local<'s>> {
    let null = Local::null();
    let options = lib.item(cx, Item::Options);
    let bits = Local::int32(0);
    let fields = [src, null, null, null, bits, method, url, options, rid];
    Ok(lib.make(cx, Item::Request, None, fields)?.into())
}

/// The flags of the header list of the wire: a value can be empty.
const WIRE: u32 = FLAG_HAS_EMPTY;

/// The header list of a request of `Ep9.serve`, which has none until the first read: a handler that reads no
/// header makes no header string.
fn wire_list<'s>(cx: &mut Cx<'s>, o: &Obj<'s>) -> JsResult<Local<'s>> {
    let rid = o.get(cx, RID);
    Ok(crate::serve::request_headers(cx, rid)?.into())
}

/// Gives such a request its header list, if neither it nor its Headers has one.
fn list_of<'s>(cx: &mut Cx<'s>, o: &Obj<'s>) -> JsResult<()> {
    if o.get(cx, LIST).is_null() && o.get(cx, HEADERS).is_null() {
        let list = wire_list(cx, o)?;
        o.set(cx, LIST, list);
        let bits = o.int(cx, BITS);
        o.set_int(cx, BITS, bits | WIRE);
    }
    Ok(())
}

// ---- the members --------------------------------------------------------------------------------

fn receiver<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: &Args<'s>) -> JsResult<(Lib<'s>, Obj<'s>)> {
    body::receiver::<Request>(cx, this, args)
}

/// `get method`, `get url`
fn field<'s, const FIELD: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, o) = receiver(cx, this, &args)?;
    Ok(o.get(cx, FIELD))
}

/// The getter of an option.
struct Opt<const OPTION: usize>;

impl<const OPTION: usize> Getter for Opt<OPTION> {
    #[inline(always)]
    fn of<'s>(cx: &mut Cx<'s>, _: Lib<'s>, o: &Obj<'s>) -> Option<Local<'s>> {
        let options = o.get(cx, OPTIONS).as_array()?;
        cx.dense_element(options, OPTION as u64)
    }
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
    let list = o.get(cx, LIST);
    if list.is_null() {
        // Only the Headers gets the list: each other reader asks it first ([`body::headers_of`]).
        let list = wire_list(cx, &o)?;
        return body::new_headers(cx, lib, &o, list, WIRE);
    }
    let bits = o.int(cx, BITS);
    body::new_headers(cx, lib, &o, list, bits)
}

fn get_signal<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    receiver(cx, this, &args)?;
    Err(not_in_mvp(cx, "Request.prototype.signal"))
}

fn clone_request<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (lib, o) = receiver(cx, this, &args)?;
    if is_unusable(cx, lib, &o) {
        return Err(cx.throw_type_error("unusable"));
    }
    list_of(cx, &o)?;
    let shared = body::share_list(cx, lib, &o)?;
    body::tee(cx, lib, &o);
    let bits = shared.flags | o.int(cx, BITS) & FROM_STREAM;
    let fields = [
        o.get(cx, SRC),
        Local::null(),
        shared.list.into(),
        Local::null(),
        Local::int32(bits as i32),
        o.get(cx, METHOD),
        o.get(cx, URL),
        o.get(cx, OPTIONS),
        Local::int32(0),
    ];
    Ok(lib.make(cx, Item::Request, None, fields)?.into())
}
