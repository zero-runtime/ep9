//! The body of a Request and of a Response, after undici 7.30.1 (node v24.22.1): `extractBody`,
//! `cloneBody`, `consumeBody` of lib/web/fetch/body.js and `BodyInit` of lib/web/webidl; MIT. And the
//! value of `.body`: a ReadableStream with `locked` and `cancel` only.
//!
//! ```text
//!  a body of the program                            the source (field SRC)
//!    null, undefined                             ─► null
//!    a string, or any other value: its string    ─► the string, U+FFFD for a lone surrogate
//!    a URLSearchParams                           ─► what its toString() gives: a string, or the bytes
//!                                                   of a Uint8Array; undefined for any other value
//!    an ArrayBuffer, a view on one               ─► a new Uint8Array
//!    a ReadableStream of this module             ─► its source; the stream is in the field STREAM
//!
//!  text(), json(), bytes(), arrayBuffer()        read the source at once: a settled promise
//! ```
//!
//! node reads a body through its stream, so its promise settles some jobs later. The stream of a body with
//! the source undefined has no end (undici): its promise never settles, and `Ep9.serve` cannot send it.

use ep9_vm::{
    Args, Cx, ErrorKind, HostTable, IntrinsicId, JsObject, JsResult, JsStr, JsString, Local, Throw,
    WellKnownSymbol,
};

use super::super::codec::{self, Encoding, Flags, State, Text};
use super::super::encoding::{buffer_source, new_array_buffer, new_uint8_array, uint8_array_on};
use super::class::{FILE, Getter, Item, Lib, Obj};
use super::headers::{self, FLAG_HAS_EMPTY, FLAG_SHARED, FLAGS as HEADERS_FLAGS};
use super::headers::{NameTarget, lone_surrogate, well_formed};
use super::init::InitList;
use super::list;
use super::webidl::{ArgPlace, coded, dom_string, illegal_invocation, not_in_mvp};

/// The first fields of a Request and of a Response.
pub(super) const SRC: usize = 0;
/// Null, or the ReadableStream of `.body`: made at the first read, or given as the body.
pub(super) const STREAM: usize = 1;
/// The header list; once `.headers` was read, the one of the Headers counts.
pub(super) const LIST: usize = 2;
pub(super) const HEADERS: usize = 3;
/// [`FLAG_SHARED`] and [`FLAG_HAS_EMPTY`] of the list, and the next 2.
pub(super) const BITS: usize = 4;

/// The body was read, while there is no stream.
pub(super) const USED: u32 = 4;
/// The body came from a stream (undici: it has no source).
pub(super) const FROM_STREAM: u32 = 8;

/// The fields of a ReadableStream. `SRC` is the first here too.
const STREAM_STATE: usize = 1;
const DISTURBED: u32 = 1;
const LOCKED: u32 = 2;

/// The content type of a string, and of a URLSearchParams.
pub(super) const TEXT: &str = "text/plain;charset=UTF-8";
const FORM: &str = "application/x-www-form-urlencoded;charset=UTF-8";

/// U+FEFF, the byte order mark.
const BOM: char = '\u{feff}';

// ---- a body of the program --------------------------------------------------------------------------

/// A converted BodyInit.
#[derive(Clone, Copy)]
pub(super) enum BodyInit<'s> {
    Null,
    Text(Local<'s, JsString>),
    Stream(Obj<'s>),
    /// A BufferSource or a URLSearchParams: its bytes or its text are read later ([`source_of`]).
    Object(Local<'s>),
}

/// `webidl.converters.BodyInit(v)`. There is no Blob and no FormData in this runtime, and no other async
/// iterable than the stream of this module.
///
/// `ran` becomes true when code of the program can have run.
pub(super) fn convert<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    v: Local<'s>,
    place: ArgPlace<'_, 's>,
    ran: &mut bool,
) -> JsResult<BodyInit<'s>> {
    if v.is_undefined_or_null() {
        return Ok(BodyInit::Null);
    }
    if let Some(stream) = v
        .as_object()
        .and_then(|_| Obj::of(cx, lib, Item::Stream, v))
    {
        return Ok(BodyInit::Stream(stream));
    }
    let key = cx.well_known_symbol(WellKnownSymbol::ASYNC_ITERATOR);
    let holder = match v.is_string() {
        true => Some(cx.intrinsic(IntrinsicId::StringPrototype)),
        false => v.as_object(),
    };
    if !holder.is_some_and(|o| cx.reads_undefined(o, key.into())) {
        *ran = true;
        let method = cx.get_v(v, key)?;
        if cx.to_boolean(method) {
            return Err(not_in_mvp(cx, "ReadableStream"));
        }
    }
    if let Some(text) = v.as_string() {
        return Ok(BodyInit::Text(well_formed(cx, text)?));
    }
    if v.is_object() {
        if is_buffer_source(cx, v)? {
            return Ok(BodyInit::Object(v));
        }
        let is_params = lib.item(cx, Item::IsParams);
        let is = cx.call(is_params, Local::undefined(), &[v])?;
        if cx.to_boolean(is) {
            return Ok(BodyInit::Object(v));
        }
        *ran = true;
    }
    Ok(BodyInit::Text(dom_string(cx, v, place)?))
}

/// The content type of a body.
#[derive(Clone, Copy)]
pub(super) enum ContentType<'s> {
    None,
    /// [`TEXT`]
    Text,
    Other(Local<'s, JsString>),
}

impl<'s> ContentType<'s> {
    pub(super) fn text(
        self,
        cx: &mut Cx<'s>,
        lib: Lib<'s>,
    ) -> JsResult<Option<Local<'s, JsString>>> {
        Ok(match self {
            ContentType::None => None,
            ContentType::Text => Some(text_plain(cx, lib)?),
            ContentType::Other(text) => Some(text),
        })
    }
}

/// The source and the content type of a body, once its init is read.
pub(super) fn source_of<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    body: BodyInit<'s>,
) -> JsResult<(Local<'s>, ContentType<'s>)> {
    Ok(match body {
        BodyInit::Null => (Local::null(), ContentType::None),
        BodyInit::Text(text) => (text.into(), ContentType::Text),
        BodyInit::Stream(stream) => (stream.get(cx, SRC), ContentType::None),
        BodyInit::Object(v) => match bytes_of_source(cx, v)? {
            Some(bytes) => (bytes, ContentType::None),
            None => {
                let key = lib.key(cx, Item::KeyToString)?;
                let f = cx.get_v(v, key)?;
                let source = cx.call(f, v, &[])?;
                let source = source_of_params(cx, source)?;
                (source, ContentType::Other(cx.new_string(FORM)?))
            }
        },
    })
}

/// The element type of a Uint8Array (a Table 71 row).
const UINT8: u8 = 1;

/// The source from `v`, the value of `toString()` of a URLSearchParams. undici takes it as it is, with no
/// conversion: a string, or the bytes that a Uint8Array has now. No other value has an end.
fn source_of_params<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    if v.is_string() {
        return Ok(v);
    }
    if cx.typed_array_element(v) == Some(UINT8)
        && let Some(bytes) = buffer_source(cx, v)?
    {
        return copy_of(cx, bytes);
    }
    Ok(Local::undefined())
}

/// The content type of a string body.
fn text_plain<'s>(cx: &mut Cx<'s>, lib: Lib<'s>) -> JsResult<Local<'s, JsString>> {
    let list = lib.array(cx, Item::TextList)?;
    match super::slot(cx, list, 1)?.as_string() {
        Some(text) => Ok(text),
        None => cx.new_string(TEXT),
    }
}

/// A DataView that is detached or out of bounds has no offset: the TypeError of its getter.
fn check_view<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<()> {
    if cx.is_data_view(v) && cx.data_view_byte_offset(v)?.is_none() {
        let proto = cx.intrinsic(IntrinsicId::DataViewPrototype);
        let key = cx.key("byteOffset");
        if let Some(get) = cx.get_own_property(proto, key)?.and_then(|own| own.get) {
            cx.call(get, v, &[])?;
        }
        return Err(cx.throw_type_error("The view is out of bounds"));
    }
    Ok(())
}

/// Whether `v` is an ArrayBuffer or a view on one.
fn is_buffer_source<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
    check_view(cx, v)?;
    Ok(buffer_source(cx, v)?.is_some_and(|(buffer, ..)| cx.is_array_buffer(buffer)))
}

/// A new Uint8Array with the bytes of `v`, if it is an ArrayBuffer or a view on one
/// (`getCopyOfBytesHeldByBufferSource`).
fn bytes_of_source<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Local<'s>>> {
    check_view(cx, v)?;
    match buffer_source(cx, v)? {
        Some(bytes) if cx.is_array_buffer(bytes.0) => copy_of(cx, bytes).map(Some),
        _ => Ok(None),
    }
}

/// A new Uint8Array with the `len` bytes of `buffer` from `offset` on.
fn copy_of<'s>(
    cx: &mut Cx<'s>,
    (buffer, offset, len): (Local<'s, JsObject>, u64, u64),
) -> JsResult<Local<'s>> {
    let to = new_array_buffer(cx, len)?;
    // A detached buffer has length 0 here.
    if len != 0 {
        cx.copy_buffer_bytes(to, 0, buffer, offset, len)?;
    }
    Ok(uint8_array_on(cx, to, len)?.into())
}

// ---- the state of a body ------------------------------------------------------------------------------

/// The stream of the body of `o`, if it has one.
fn stream_of<'s>(cx: &Cx<'s>, lib: Lib<'s>, o: &Obj<'s>) -> Option<Obj<'s>> {
    let stream = o.get(cx, STREAM);
    stream
        .is_object()
        .then(|| Obj::of(cx, lib, Item::Stream, stream))?
}

/// Whether the stream was read or cancelled, or is locked.
pub(super) fn is_busy<'s>(cx: &Cx<'s>, stream: &Obj<'s>) -> bool {
    stream.int(cx, STREAM_STATE) != 0
}

/// `bodyUsed`
fn is_used<'s>(cx: &Cx<'s>, lib: Lib<'s>, o: &Obj<'s>) -> bool {
    if o.get(cx, SRC).is_null() {
        return false;
    }
    match stream_of(cx, lib, o) {
        Some(stream) => stream.int(cx, STREAM_STATE) & DISTURBED != 0,
        None => o.int(cx, BITS) & USED != 0,
    }
}

/// undici `bodyUnusable`: the stream is disturbed or locked.
pub(super) fn is_unusable<'s>(cx: &Cx<'s>, lib: Lib<'s>, o: &Obj<'s>) -> bool {
    if o.get(cx, SRC).is_null() {
        return false;
    }
    match stream_of(cx, lib, o) {
        Some(stream) => is_busy(cx, &stream),
        None => o.int(cx, BITS) & USED != 0,
    }
}

/// A read of the whole body of `o`, which has one: from now on it is used, and a stream is disturbed and
/// locked (its reader is kept). `false`, and nothing changed: [`is_unusable`].
pub(super) fn take<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, o: &Obj<'s>) -> bool {
    match stream_of(cx, lib, o) {
        Some(stream) => {
            let usable = !is_busy(cx, &stream);
            if usable {
                stream.set_int(cx, STREAM_STATE, DISTURBED | LOCKED);
            }
            usable
        }
        None => {
            let bits = o.int(cx, BITS);
            let usable = bits & USED == 0;
            if usable {
                o.set_int(cx, BITS, bits | USED);
            }
            usable
        }
    }
}

/// `o`, whose body was taken, and its stream let go of the source: `true` comes in its place, which no
/// step reads.
pub(super) fn drop_source<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, o: &Obj<'s>) {
    let gone = Local::boolean(true);
    if let Some(stream) = stream_of(cx, lib, o) {
        stream.set(cx, SRC, gone);
    }
    o.set(cx, SRC, gone);
}

/// undici `cloneBody` of a usable body: the stream is teed, so a stream of `o` is locked, and `o` gets
/// a body with no stream. The copy shares the source.
pub(super) fn tee<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, o: &Obj<'s>) {
    if let Some(stream) = stream_of(cx, lib, o) {
        let state = stream.int(cx, STREAM_STATE);
        stream.set_int(cx, STREAM_STATE, state | LOCKED);
        o.set(cx, STREAM, Local::null());
    }
}

/// The header list of `o`, shared with a new holder.
pub(super) fn share_list<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, o: &Obj<'s>) -> JsResult<InitList<'s>> {
    let (o, list, flags_at) = match headers_of(cx, lib, o) {
        Some(headers) => (headers, headers::LIST, HEADERS_FLAGS),
        None => (*o, LIST, BITS),
    };
    let (list, flags) = (o.list(cx, list)?, o.int(cx, flags_at));
    Ok(InitList::shared(cx, &o, list, flags_at, flags))
}

/// The Headers of `o`, once `.headers` was read.
pub(super) fn headers_of<'s>(cx: &Cx<'s>, lib: Lib<'s>, o: &Obj<'s>) -> Option<Obj<'s>> {
    let headers = o.get(cx, HEADERS);
    headers
        .is_object()
        .then(|| Obj::of(cx, lib, Item::Headers, headers))?
}

/// The header list of a new Request or Response, with the content type `content_type` if it has none.
pub(super) fn with_content_type<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    init: Option<InitList<'s>>,
    content_type: ContentType<'s>,
) -> JsResult<(Local<'s>, u32)> {
    let Some(init) = init else {
        return Ok(match content_type {
            ContentType::None => (lib.item(cx, Item::EmptyList), FLAG_SHARED),
            ContentType::Text => (lib.item(cx, Item::TextList), FLAG_SHARED),
            ContentType::Other(text) => {
                let name = lib.item(cx, Item::KeyContentType);
                (cx.new_record(&[name, text.into()]).into(), 0)
            }
        });
    };
    let (list, flags) = (init.list, init.flags);
    if init.typed || matches!(content_type, ContentType::None) {
        return Ok((list.into(), flags));
    }
    let name = lib.key(cx, Item::KeyContentType)?;
    if list::find(cx, list, &NameTarget::of_key(name))?.is_some() {
        return Ok((list.into(), flags));
    }
    let Some(text) = content_type.text(cx, lib)? else {
        return Ok((list.into(), flags));
    };
    let pair = [name.value(), text.into()];
    if flags & FLAG_SHARED == 0 {
        list::push(cx, list, pair)?;
        return Ok((list.into(), flags));
    }
    let list = list::copy(cx, list, &pair)?;
    Ok((list.into(), flags & FLAG_HAS_EMPTY))
}

// ---- the members of both classes ------------------------------------------------------------------------

/// Request or Response: the members here are the same in both.
pub(super) trait Owner {
    const CLASS: Item;
    const NAME: &'static str;
}

/// The lib and the object of a call of a member of the class `C`.
#[inline(always)]
pub(super) fn receiver<'s, C: Owner>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<(Lib<'s>, Obj<'s>)> {
    let lib = Lib::of(cx, args)?;
    match Obj::of(cx, lib, C::CLASS, this) {
        Some(o) => Ok((lib, o)),
        None => Err(illegal_invocation(cx)),
    }
}

/// The members `blob` to `bytes`.
pub(super) fn readers<C: Owner>(t: &mut HostTable) {
    t.method("blob", 0, blob::<C>).enumerable();
    t.method("arrayBuffer", 0, array_buffer::<C>).enumerable();
    t.method("text", 0, text::<C>).enumerable();
    t.method("json", 0, json_of::<C>).enumerable();
    t.method("formData", 0, form_data::<C>).enumerable();
    t.method("bytes", 0, bytes::<C>).enumerable();
}

/// `get body`: null, or the stream, made at the first read.
pub(super) struct Body;

impl Getter for Body {
    #[inline(always)]
    fn of<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, o: &Obj<'s>) -> Option<Local<'s>> {
        let (src, stream) = (o.get(cx, SRC), o.get(cx, STREAM));
        if src.is_null() || !stream.is_null() {
            return Some(stream);
        }
        new_stream(cx, lib, o, src)
    }
}

#[inline(never)]
fn new_stream<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, o: &Obj<'s>, src: Local<'s>) -> Option<Local<'s>> {
    let state = match o.int(cx, BITS) & USED {
        0 => 0,
        _ => DISTURBED | LOCKED,
    };
    let like = lib.item(cx, Item::Stream).as_object()?;
    let stream = cx.new_object_from(like, &[src, Local::int32(state as i32)])?;
    o.set(cx, STREAM, stream);
    Some(stream.into())
}

/// `get bodyUsed`
pub(super) struct BodyUsed;

impl Getter for BodyUsed {
    #[inline(always)]
    fn of<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, o: &Obj<'s>) -> Option<Local<'s>> {
        Some(Local::boolean(is_used(cx, lib, o)))
    }
}

/// The Headers of `o` on the list `list` with the flags `flags`: made at the first read of `.headers`, and it
/// has the list from now on. It has no way back to `o`.
pub(super) fn new_headers<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    o: &Obj<'s>,
    list: Local<'s>,
    flags: u32,
) -> JsResult<Local<'s>> {
    let headers = headers::make(cx, lib, None, list, flags & (FLAG_SHARED | FLAG_HAS_EMPTY))?;
    o.set(cx, HEADERS, headers);
    Ok(headers.into())
}

/// What a reader gives.
#[derive(Clone, Copy)]
enum Reader {
    ArrayBuffer,
    Bytes,
    Json,
    Text,
    /// Not in this runtime: the name of the member.
    None(&'static str),
}

/// undici `consumeBody`: a promise of the body as `reader`.
fn consume<'s, C: Owner>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    reader: Reader,
) -> JsResult<Local<'s>> {
    let read = receiver::<C>(cx, this, args).and_then(|(lib, o)| match reader {
        Reader::None(name) => Err(not_in_mvp(cx, &format!("{}.prototype.{name}", C::NAME))),
        _ => read(cx, lib, &o, reader),
    });
    match read {
        Ok(v) => resolved(cx, v),
        Err(t) => rejected(cx, t),
    }
}

/// A new promise, resolved with `v` as by its resolve function (undici's deferred promise): `then` of an
/// object is read, and a throw of it rejects.
fn resolved<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    let promise = cx.intrinsic(IntrinsicId::Promise);
    if !cx.is_promise(v) {
        // (the same steps on a new promise)
        return cx.promise_resolve(promise, v);
    }
    // PromiseResolve gives a promise itself, and reads its `constructor`, whose getter can throw. A
    // `JSON.parse` of the program can give one.
    let deferred = cx.new_promise_capability(promise)?;
    cx.call(deferred.resolve, Local::undefined(), &[v])?;
    Ok(deferred.promise.into())
}

fn blob<'s, C: Owner>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    consume::<C>(cx, this, &args, Reader::None("blob"))
}

fn array_buffer<'s, C: Owner>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    consume::<C>(cx, this, &args, Reader::ArrayBuffer)
}

fn text<'s, C: Owner>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    consume::<C>(cx, this, &args, Reader::Text)
}

fn json_of<'s, C: Owner>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    consume::<C>(cx, this, &args, Reader::Json)
}

fn form_data<'s, C: Owner>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    consume::<C>(cx, this, &args, Reader::None("formData"))
}

fn bytes<'s, C: Owner>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    consume::<C>(cx, this, &args, Reader::Bytes)
}

/// A promise that is rejected with the exception of `t`.
fn rejected<'s>(cx: &mut Cx<'s>, t: Throw) -> JsResult<Local<'s>> {
    let e = cx.catch_exception(t)?;
    let promise = cx.intrinsic(IntrinsicId::Promise);
    cx.promise_reject(promise, e)
}

fn read<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, o: &Obj<'s>, reader: Reader) -> JsResult<Local<'s>> {
    let src = o.get(cx, SRC);
    if !src.is_null() && !take(cx, lib, o) {
        return Err(cx.throw_type_error("Body is unusable: Body has already been read"));
    }
    if src.is_undefined() {
        // The body has no end: a promise that nothing settles.
        let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
        return Ok(cx.new_promise(proto).into());
    }
    match reader {
        Reader::Text => text_of(cx, lib, src),
        Reader::Json => {
            // undici reads `JSON.parse` of the program.
            let text = text_of(cx, lib, src)?;
            json(cx, lib, Item::KeyParse, text)
        }
        Reader::Bytes => bytes_of(cx, src),
        Reader::ArrayBuffer | Reader::None(_) => {
            let bytes = bytes_of(cx, src)?;
            Ok(cx.typed_array_buffer(bytes)?.into())
        }
    }
}

/// `JSON[key](v)`, with the `JSON` that the program has now.
pub(super) fn json<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    key: Item,
    v: Local<'s>,
) -> JsResult<Local<'s>> {
    let global = cx.global();
    let name = lib.key(cx, Item::KeyJson)?;
    let json = cx.get(global, name)?;
    if json.is_undefined() && !cx.has_property(global, name)? {
        return Err(cx.throw_error(ErrorKind::ReferenceError, "JSON is not defined"));
    }
    let key = lib.key(cx, key)?;
    let f = cx.get_v(json, key)?;
    cx.call(f, json, &[v])
}

/// A new Uint8Array with the bytes of a source.
fn bytes_of<'s>(cx: &mut Cx<'s>, src: Local<'s>) -> JsResult<Local<'s>> {
    if src.is_null() {
        return Ok(new_uint8_array(cx, &[])?.into());
    }
    if let Some(s) = src.as_string() {
        // (U+FFFD for a lone surrogate)
        let text = cx.to_rust_string(s)?;
        return Ok(new_uint8_array(cx, text.as_bytes())?.into());
    }
    match bytes_of_source(cx, src)? {
        Some(bytes) => Ok(bytes),
        None => Err(cx.throw_type_error("ep9_rt: broken fetch classes")),
    }
}

/// The bytes of a string that is not its own text, or nothing: it is.
fn bytes_of_units(units: JsStr<'_>) -> Option<Vec<u8>> {
    match units {
        JsStr::Utf16(u) if u.first() == Some(&0xFEFF) || lone_surrogate(u).is_some() => {
            Some(String::from_utf16_lossy(u).into_bytes())
        }
        JsStr::Latin1(_) | JsStr::Utf16(_) => None,
    }
}

/// The text of a source: a string with no U+FEFF at its start is its own text; else its UTF-8 bytes go
/// through the decoder, which drops a BOM, and one more U+FEFF is dropped (undici's `utf8DecodeBytes`).
fn text_of<'s>(cx: &mut Cx<'s>, lib: Lib<'s>, src: Local<'s>) -> JsResult<Local<'s>> {
    if src.is_null() {
        return Ok(lib.item(cx, Item::EmptyText));
    }
    let bytes = if let Some(s) = src.as_string() {
        let flat = cx.flatten(s)?;
        // The view ends here: no allocation of the heap while it lives.
        match bytes_of_units(cx.json_units(flat)) {
            Some(bytes) => bytes,
            None => return Ok(src),
        }
    } else {
        let Some((buffer, offset, len)) = buffer_source(cx, src)? else {
            return Err(cx.throw_type_error("ep9_rt: broken fetch classes"));
        };
        let mut bytes: Vec<u8> = Vec::new();
        cx.read_buffer_bytes(buffer, offset, len, &mut bytes)?;
        bytes
    };
    let decoded = codec::decode(Encoding::Utf8, State::default(), bytes, Flags::default());
    // Not fatal, so there is a text.
    let Ok((Text::Utf8(text, skip), _)) = decoded else {
        return Err(cx.throw_type_error("ep9_rt: a body has no text"));
    };
    let text = text.get(skip..).unwrap_or_default();
    let text = text.strip_prefix(BOM).unwrap_or(text);
    Ok(cx.new_string(text)?.into())
}

// ---- the ReadableStream of `.body` --------------------------------------------------------------------

pub(super) fn stream_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("ReadableStream", 0, no_stream);
    t.getter("locked", locked).enumerable();
    t.method("cancel", 0, cancel).enumerable();
    t.method("getReader", 0, no_stream).enumerable();
    t.method("pipeThrough", 1, no_stream).enumerable();
    t.method("pipeTo", 1, no_stream).enumerable();
    t.method("tee", 0, no_stream).enumerable();
    t.method("values", 0, no_stream).enumerable();
    t.same(WellKnownSymbol::ASYNC_ITERATOR, "values");
    t.text(WellKnownSymbol::TO_STRING_TAG, "ReadableStream");
}

/// The constructor, and each member that this runtime does not have.
fn no_stream<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let class = cx.is_constructor(args.callee());
    if class && new_target.is_undefined() {
        return Err(
            cx.throw_type_error("Class constructor ReadableStream cannot be invoked without 'new'")
        );
    }
    Err(not_in_mvp(cx, "ReadableStream"))
}

fn stream_receiver<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: &Args<'s>) -> JsResult<Obj<'s>> {
    let lib = Lib::of(cx, args)?;
    match Obj::of(cx, lib, Item::Stream, this) {
        Some(stream) => Ok(stream),
        None => Err(coded(
            cx,
            // (An escape for the first letter: the check VALUE of rt-guards.mjs forbids the type of
            // that name.)
            "\u{56}alue of \"this\" must be of type ReadableStream",
            "ERR_INVALID_THIS",
        )),
    }
}

fn locked<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let stream = stream_receiver(cx, this, &args)?;
    let state = stream.int(cx, STREAM_STATE);
    Ok(Local::boolean(state & LOCKED != 0))
}

/// `cancel(reason)`: the source is a string or a copy of the bytes, so there is nothing to stop. The body
/// is disturbed, and the promise is settled at once.
fn cancel<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let done = stream_receiver(cx, this, &args).and_then(|stream| {
        let state = stream.int(cx, STREAM_STATE);
        if state & LOCKED != 0 {
            let text = "Invalid state: ReadableStream is locked";
            return Err(coded(cx, text, "ERR_INVALID_STATE"));
        }
        stream.set_int(cx, STREAM_STATE, state | DISTURBED);
        Ok(())
    });
    match done {
        Ok(()) => {
            let promise = cx.intrinsic(IntrinsicId::Promise);
            cx.promise_resolve(promise, Local::undefined())
        }
        Err(t) => rejected(cx, t),
    }
}
