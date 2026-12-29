//! Port of Node.js v24.22.1 `lib/stream/consumers.js` (`text()`, MIT: `THIRD-PARTY-LICENSE`),
//! implemented as an F2 [`crate::flow::Flow`] state machine over `Cx::get_async_iterator`,
//! `Cx::await_host`, and `Cx::async_iterator_close`.

use ep9_vm::{
    Args, Cx, HostTable, JsObject, JsResult, JsString, Local, PropAttrs, ToPrimitiveHint,
};

use super::data::{StreamData, StreamItem, call_method, make_literal};
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::keep;

const FILE_CONSUMERS: &str = "node:stream/consumers";

#[cold]
fn consumers_table(t: &mut HostTable) {
    t.file(FILE_CONSUMERS);
    t.method("text", 1, consumers_text).attrs(PropAttrs::ALL);
}

/// Builds the `node:stream/consumers` exports object (`{ text }`).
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
