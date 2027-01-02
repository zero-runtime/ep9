//! Port of Node.js v24.22.1 `lib/stream/consumers.js` (MIT: `THIRD-PARTY-LICENSE`),
//! implemented as F2 [`crate::flow::Flow`] state machines over `Cx::get_async_iterator`,
//! `Cx::await_host`, and `Cx::async_iterator_close`.
//!
//! node collects the chunks in a `Blob`. ep9 has none yet: [`Collect`] makes the same bytes, and `blob()` throws.

use ep9_vm::{
    Args, Cx, HostTable, IntrinsicId, JsArray, JsObject, JsResult, JsString, Local, PropAttrs,
    ToPrimitiveHint,
};

use super::data::{StreamData, StreamItem, call_method, make_literal};
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::node::buffer;
use crate::node::errors::{self, Code};
use crate::{keep, web};

const FILE_CONSUMERS: &str = "node:stream/consumers";

#[cold]
fn consumers_table(t: &mut HostTable) {
    t.file(FILE_CONSUMERS);
    let all = PropAttrs::ALL;
    t.method("arrayBuffer", 1, collect::<ARRAY_BUFFER>)
        .attrs(all);
    t.method("blob", 1, blob).attrs(all);
    t.method("buffer", 1, collect::<BUFFER>).attrs(all);
    t.method("bytes", 1, collect::<BYTES>).attrs(all);
    t.method("text", 1, consumers_text).attrs(all);
    t.method("json", 1, json).attrs(all);
}

/// Builds the `node:stream/consumers` exports object.
#[cold]
pub(super) fn make_consumers<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let consumers = cx.new_object();
    cx.define_host_members(consumers, consumers_table, d.value())?;
    Ok(consumers)
}

/// `acc += val` with exact JS `+` conversion (`ToPrimitive(Default)` -> `ToString` -> concat).
#[inline(never)]
fn append_str<'s>(
    cx: &mut Cx<'s>,
    acc: Local<'s, JsString>,
    val: Local<'s>,
) -> JsResult<Local<'s, JsString>> {
    let part = match val.as_string() {
        Some(s) => s,
        None => {
            let prim = cx.to_primitive(val, ToPrimitiveHint::Default)?;
            cx.to_string(prim)?
        }
    };
    if cx.string_len(part) == 0 {
        return Ok(acc);
    }
    if cx.string_len(acc) == 0 {
        return Ok(part);
    }
    cx.string_concat(acc, part)
}

/// Calls `dec.decode(chunk, { stream })` dynamically (respecting patched `TextDecoder.prototype.decode`).
#[inline(never)]
fn decode_chunk<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    dec: Local<'s>,
    chunk: Local<'s>,
    streaming: bool,
) -> JsResult<Local<'s>> {
    let opts = make_literal(
        cx,
        d,
        StreamItem::StreamOptLike,
        &[Local::boolean(streaming)],
    )?;
    let k_decode = d.key_here(cx, StreamItem::KeyDecode)?;
    let f = match cx.kept_prop(dec, k_decode) {
        Some(f) => f,
        None => cx.read_prop(dec, k_decode)?,
    };
    call_method(cx, f, dec, "dec.decode", &[chunk, opts.into()])
}

/// Lazily caches the internal `TextDecoder` constructor from `K.mods["ep9:encoding"]`.
#[inline]
fn text_decoder_ctor<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<Local<'s>> {
    let v = d.item(cx, StreamItem::TextDecoderCtor);
    if !v.is_undefined() {
        return Ok(v);
    }
    load_text_decoder_ctor(cx, d)
}

#[cold]
#[inline(never)]
fn load_text_decoder_ctor<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<Local<'s>> {
    let k = d.object(cx, StreamItem::Keep)?;
    let td_ctor = if let Some(enc_mod) = keep::mods_get(cx, k, crate::web::ENCODING)?
        && enc_mod.is_object()
    {
        cx.get_v(enc_mod, "TextDecoder")?
    } else {
        let g = cx.global();
        cx.get(g, "TextDecoder")?
    };
    d.put(cx, StreamItem::TextDecoderCtor, td_ctor)?;
    Ok(td_ctor)
}

/// `async function text(stream)` (`lib/stream/consumers.js`).
///
/// Flow items:
/// - `0`: `StreamData`
/// - `1`: `stream`
/// - `2`: `dec` (`new TextDecoder()`)
/// - `3`: accumulated `str` (`JsString`)
/// - `4`: async iterator object
/// - `5`: async iterator `next` method
/// - `6`: saved loop-body error across `AsyncIteratorClose`
struct ConsumersText;

impl Flow for ConsumersText {
    fn step<'s>(
        cx: &mut Cx<'s>,
        state: FlowState<'s>,
        at: u32,
        got: Got<'s>,
    ) -> JsResult<Next<'s>> {
        match at {
            0 => {
                let d = StreamData::from_local(cx, state.get(cx, 0))?;
                let stream = state.get(cx, 1);
                let td_ctor = text_decoder_ctor(cx, d)?;
                let dec: Local<'s> = cx.construct(td_ctor, &[], td_ctor)?.into();
                state.set(cx, 2, dec);
                state.set(cx, 3, d.item(cx, StreamItem::KeyEmptyStr));
                state.iterate(cx, 4, stream)?;
                state.next(cx, 4, 1)
            }
            1 => {
                let d = StreamData::from_local(cx, state.get(cx, 0))?;
                let dec = state.get(cx, 2);
                let Some(acc) = state.get(cx, 3).as_string() else {
                    return Err(cx.throw_type_error("ep9_rt: consumers.text state corrupted"));
                };
                match flow::step_value(cx, got)? {
                    Some(chunk) => {
                        let step_res: JsResult<Local<'s, JsString>> = if chunk.is_string() {
                            append_str(cx, acc, chunk)
                        } else {
                            match decode_chunk(cx, d, dec, chunk, true) {
                                Ok(decoded) => append_str(cx, acc, decoded),
                                Err(t) => Err(t),
                            }
                        };
                        match step_res {
                            Ok(next_acc) => {
                                state.set(cx, 3, next_acc);
                                state.next(cx, 4, 1)
                            }
                            Err(t) => {
                                let err = cx.catch_exception(t)?;
                                state.set(cx, 6, err);
                                state.close(cx, 4, 2)
                            }
                        }
                    }
                    None => {
                        let tail = decode_chunk(cx, d, dec, Local::undefined(), false)?;
                        let final_str = append_str(cx, acc, tail)?;
                        Ok(flow::done(final_str))
                    }
                }
            }
            // After AsyncIteratorClose for a throw completion, the original throw wins (§7.4.13).
            _ => {
                let err = state.get(cx, 6);
                Err(cx.throw(err))
            }
        }
    }
}

fn consumers_text<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let u = Local::undefined();
    let p = flow::start::<ConsumersText>(
        cx,
        (args.callee(), this),
        &[d.value(), args.get(0), u, u, u, u, u],
    )?;
    Ok(p.into())
}

// ---- the bytes -------------------------------------------------------------------------------------------

const ARRAY_BUFFER: u8 = 0;
const BUFFER: u8 = 1;
const BYTES: u8 = 2;

/// `arrayBuffer(stream)`, `buffer(stream)` and `bytes(stream)`.
fn collect<'s, const KIND: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let none = Local::undefined();
    let kind = Local::int32(i32::from(KIND));
    let items = [d.value(), args.get(0), none, none, none, kind];
    Ok(flow::start::<Collect>(cx, (args.callee(), this), &items)?.into())
}

/// Items: 0 the data, 1 the stream, 2 the chunks, 3 and 4 the loop, 5 the kind.
struct Collect;

impl Flow for Collect {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        if at == 0 {
            let chunks = cx.new_array();
            s.set(cx, 2, chunks);
            let stream = s.get(cx, 1);
            s.iterate(cx, 3, stream)?;
            return s.next(cx, 3, 1);
        }
        let Some(chunks) = s.get(cx, 2).as_array() else {
            return Ok(flow::done(Local::undefined()));
        };
        if let Some(chunk) = flow::step_value(cx, got)? {
            let n = cx.array_length(chunks).unwrap_or(0);
            cx.create_data_property_index_or_throw(chunks, n, chunk)?;
            return s.next(cx, 3, 1);
        }
        let d = StreamData::from_local(cx, s.get(cx, 0))?;
        let kind = s.get(cx, 5).as_int32().unwrap_or(0);
        let made = join(cx, d, chunks, u8::try_from(kind).unwrap_or(0))?;
        Ok(flow::done(made))
    }
}

/// The bytes of all chunks: those of a buffer or a view, and the UTF-8 of each other value.
fn join<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    chunks: Local<'s, JsArray>,
    kind: u8,
) -> JsResult<Local<'s>> {
    let mut all: Vec<u8> = Vec::new();
    for i in 0..cx.array_length(chunks).unwrap_or(0) {
        let chunk = cx.get_index(chunks, i)?;
        if let Some((from, at, len)) = web::buffer_source(cx, chunk)? {
            let mut part: Vec<u8> = Vec::new();
            cx.read_buffer_bytes(from, at, len, &mut part)?;
            all.extend_from_slice(&part);
            continue;
        }
        let text = cx.to_string(chunk)?;
        let flat = cx.flatten(text)?;
        let mut part: Vec<u8> = Vec::new();
        let (bytes, _) = web::utf8_of(cx.string_units(flat), &mut part);
        all.extend_from_slice(bytes);
    }
    if kind == BUFFER {
        let k = d.object(cx, StreamItem::Keep)?;
        return buffer::new_buffer(cx, k, &all);
    }
    let proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    let len = all.len() as u64;
    let made = cx.allocate_array_buffer(proto, len, None)?;
    cx.write_buffer_bytes(made, 0, &all)?;
    if kind == ARRAY_BUFFER {
        return Ok(made.into());
    }
    let proto = cx.intrinsic(IntrinsicId::Uint8ArrayPrototype);
    Ok(cx.new_typed_array(proto, UINT8, made, 0, Some(len))?.into())
}

/// The element type of `Cx::new_typed_array`.
const UINT8: u8 = 1;

// ---- json, blob ------------------------------------------------------------------------------------------

/// `json(stream)`.
fn json<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    let items = [d.value(), args.get(0)];
    Ok(flow::start::<Json>(cx, (args.callee(), this), &items)?.into())
}

/// Items: 0 the data, 1 the stream.
struct Json;

impl Flow for Json {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        let (data, stream, u) = (s.get(cx, 0), s.get(cx, 1), Local::undefined());
        if at == 0 {
            let origin = (stream, u);
            let items = [data, stream, u, u, u, u, u];
            return Ok(flow::wait(
                flow::start::<ConsumersText>(cx, origin, &items)?,
                1,
            ));
        }
        let text = got.value(cx)?;
        let d = StreamData::from_local(cx, data)?;
        let k = d.object(cx, StreamItem::Keep)?;
        let parse = keep::json_parse(cx, k)?;
        Ok(flow::done(cx.call(parse, u, &[text])?))
    }
}

fn blob<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let p = flow::promise_of(cx, |cx| {
        let what = ["stream/consumers.blob()"];
        Err(errors::throw_with(cx, Code::MethodNotImplemented, &what))
    })?;
    Ok(p.into())
}
