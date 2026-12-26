//! `node:crypto`, the part with hash functions and random values, and the global `crypto`: what
//! bundlers and their plugins call. `lib/crypto.js` is a port of parts of node's files (MIT). Each
//! other function of node's module is there and throws an error with its name.
//!
//! ```text
//!  hash.update(text) ─► lib/crypto.js keeps the string, up to 1 MiB and 1,024 strings; then
//!  hash.update(view) ─► n.fold(id, state, texts, view): the state after them ([`digest::STATE`] bytes)
//!  hash.digest(enc)  ─► n.digest(id, state, chunks, hex) ─► the digest: a Buffer, or its hex text
//!  crypto.hash(..)   ─► n.digest(id, undefined, [input], hex)
//!  random values     ─► random.rs
//! ```
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod digest;
mod random;

use ep9_vm::{Args, Cx, ErrorKind, HostFn, JsObject, JsResult, JsStr, Local, PropertyDescriptor};

use self::digest::{Alg, MAX_DIGEST, Sum};
use super::{buffer, event_target, get, host_load, k_of, object_of, run_lib, throw_code, util};
use crate::web::buffer_source;

/// Makes `node:crypto`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let table: [(&str, u32, HostFn); 9] = [
        ("errors", 0, event_target::host_errors),
        ("load", 1, host_load),
        ("fold", 3, host_fold),
        ("digest", 4, host_digest),
        ("fill", 3, host_fill),
        ("random48", 0, host_random48),
        ("uuid", 1, host_uuid),
        ("equal", 2, host_equal),
        ("domException", 0, host_dom_exception),
    ];
    let n = object_of(cx, &table, k.into())?;
    let types = util::types_object(cx)?;
    cx.create_data_property_or_throw(n, "types", types)?;
    let f = run_lib(cx, "node:crypto", include_str!("lib/crypto.js"))?;
    cx.call(f, Local::undefined(), &[n.into()])
}

// ---- the global ----------------------------------------------------------------------------------

/// Defines `globalThis.crypto`: node's accessor (enumerable, configurable, with no setter). The module
/// is made at the first read. Not here: the globals `Crypto`, `CryptoKey` and `SubtleCrypto`, which cost
/// each start of a program 3 times as much as this one.
pub(super) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let get_fn = cx.new_builtin_closure(global_crypto, "get crypto", 0, k);
    let g = cx.global();
    cx.define_property_or_throw(
        g,
        "crypto",
        PropertyDescriptor {
            value: None,
            get: Some(get_fn.into()),
            set: Some(Local::undefined()),
            writable: None,
            enumerable: Some(true),
            configurable: Some(true),
        },
    )
}

fn global_crypto<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let exports = get(cx, k, "node:crypto")?;
    cx.get_v(exports, "webcrypto")
}

/// `n.domException()`: the class DOMException.
fn host_dom_exception<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let dom = get(cx, k, crate::clone::DOMEXCEPTION)?;
    cx.get_v(dom, "DOMException")
}

// ---- hash functions --------------------------------------------------------------------------------

/// The bytes that one read of a shared buffer or one write of random bytes takes.
const PIECE: u64 = 1 << 16;

/// Gives `f` the `len` bytes of `buffer` from `start` on, in their place. Those of a SharedArrayBuffer,
/// which another thread may write, come as copies of at most [`PIECE`] bytes.
fn each_piece<'s>(
    cx: &mut Cx<'s>,
    (buffer, start, len): (Local<'s, JsObject>, u64, u64),
    mut f: impl FnMut(&[u8]),
) -> JsResult<()> {
    if !cx.is_shared_array_buffer(buffer) {
        return cx.fill_buffer_bytes(buffer, start, len, |bytes| f(bytes));
    }
    let mut bytes: Vec<u8> = Vec::new();
    let mut at = 0;
    while at < len {
        let count = (len - at).min(PIECE);
        bytes.clear();
        cx.read_buffer_bytes(buffer, start + at, count, &mut bytes)?;
        f(&bytes);
        at += count;
    }
    Ok(())
}

/// Copies the bytes of a place to `to`, which has its length.
fn copy_bytes<'s>(
    cx: &mut Cx<'s>,
    place: (Local<'s, JsObject>, u64, u64),
    mut to: &mut [u8],
) -> JsResult<()> {
    each_piece(cx, place, |bytes| {
        let (now, rest) = std::mem::take(&mut to).split_at_mut(bytes.len());
        now.copy_from_slice(bytes);
        to = rest;
    })
}

/// Adds the bytes of `chunk` to `sum`: a view, or a string as UTF-8. Another value has none.
fn add_chunk<'s>(cx: &mut Cx<'s>, chunk: Local<'s>, sum: &mut Sum) -> JsResult<()> {
    if let Some(text) = chunk.as_string() {
        let flat = cx.flatten(text)?;
        if let JsStr::Latin1(b) = cx.json_units(flat)
            && b.is_ascii()
        {
            sum.update(b);
        } else {
            sum.update(&buffer::utf8_bytes(cx, text)?);
        }
        return Ok(());
    }
    match buffer_source(cx, chunk)? {
        Some(place) => each_piece(cx, place, |bytes| sum.update(bytes)),
        None => Ok(()),
    }
}

/// Adds each item of the Array `chunks`, in order (undefined: none).
fn add_chunks<'s>(cx: &mut Cx<'s>, chunks: Local<'s>, sum: &mut Sum) -> JsResult<()> {
    let Some(chunks) = chunks.as_object() else {
        return Ok(());
    };
    let n = cx.get(chunks, "length")?.as_number().unwrap_or(0.0) as u64;
    for i in 0..n {
        let chunk = cx.get_index(chunks, i)?;
        add_chunk(cx, chunk, sum)?;
    }
    Ok(())
}

/// The hash function with the number `id`.
fn alg_of<'s>(cx: &mut Cx<'s>, id: Local<'s>) -> JsResult<Alg> {
    match id.as_int32().and_then(Alg::of_id) {
        Some(alg) => Ok(alg),
        None => Err(cx.throw_type_error("ep9_rt: no hash function with this number")),
    }
}

fn no_state(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    cx.throw_type_error("ep9_rt: this is not the state of a hash")
}

/// The sum of the function `id` that goes on from the saved `state` (undefined: from the start), with
/// the bytes of `chunks`.
fn sum_of<'s>(
    cx: &mut Cx<'s>,
    id: Local<'s>,
    state: Local<'s>,
    chunks: Local<'s>,
) -> JsResult<Sum> {
    let alg = alg_of(cx, id)?;
    let mut sum = match buffer_source(cx, state)? {
        None => Sum::new(alg),
        Some((buffer, start, len)) => {
            match cx.fill_buffer_bytes(buffer, start, len, |bytes| Sum::load(alg, bytes))? {
                Some(sum) => sum,
                None => return Err(no_state(cx)),
            }
        }
    };
    add_chunks(cx, chunks, &mut sum)?;
    Ok(sum)
}

/// `n.fold(id, state, chunks, last)`: the state after the chunks and the view `last` (undefined: no
/// more). It is `state` itself with new bytes, and a new Buffer when that is undefined.
fn host_fold<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let state = buffer_source(cx, args.get(1))?;
    // A small view alone, as many updates in a row are: the state is changed in its place.
    let mut few = [0u8; 256];
    if let Some((buffer, start, len)) = state
        && args.get(2).is_undefined()
        && let Some(view) = buffer_source(cx, args.get(3))?
        && let Some(few) = few.get_mut(..view.2 as usize)
    {
        let alg = alg_of(cx, args.get(0))?;
        copy_bytes(cx, view, few)?;
        let done = cx.fill_buffer_bytes(buffer, start, len, |state| {
            let mut sum = Sum::load(alg, state)?;
            sum.update(few);
            state.copy_from_slice(&sum.save());
            Some(())
        })?;
        return match done {
            Some(()) => Ok(args.get(1)),
            None => Err(no_state(cx)),
        };
    }
    let mut sum = sum_of(cx, args.get(0), args.get(1), args.get(2))?;
    add_chunk(cx, args.get(3), &mut sum)?;
    match state {
        None => buffer::new_buffer(cx, k, &sum.save()),
        Some((buffer, start, _)) => {
            cx.write_buffer_bytes(buffer, start, &sum.save())?;
            Ok(args.get(1))
        }
    }
}

/// `n.digest(id, state, chunks, hex)`: the digest after the chunks: with `hex` true its text, else a
/// new Buffer.
fn host_digest<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let sum = sum_of(cx, args.get(0), args.get(1), args.get(2))?;
    let (bytes, size) = sum.finish();
    let bytes = bytes.get(..size).unwrap_or_default();
    if args.get(3).as_bool() != Some(true) {
        return buffer::new_buffer(cx, k, bytes);
    }
    let digit = |d: u8| if d < 10 { b'0' + d } else { b'a' + d - 10 };
    let mut text = [0u8; 2 * MAX_DIGEST];
    for (to, b) in text.as_chunks_mut::<2>().0.iter_mut().zip(bytes) {
        *to = [digit(b >> 4), digit(b & 15)];
    }
    Ok(cx
        .new_string_latin1(text.get(..2 * size).unwrap_or_default())?
        .into())
}

// ---- random values ---------------------------------------------------------------------------------

/// The error of the random source of the system.
fn no_random(cx: &mut Cx<'_>, e: &std::io::Error) -> ep9_vm::Throw {
    let msg = format!("The random source of the system failed: {e}");
    throw_code(cx, ErrorKind::Error, &msg, "ERR_OPERATION_FAILED")
}

/// `n.fill(buffer, offset, size)`: random bytes into `size` bytes of a buffer or of the bytes of a
/// view, from the byte `offset` on. A place past its end is an error, and so is a detached buffer.
fn host_fill<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((buffer, start, len)) = buffer_source(cx, args.get(0))? else {
        return Err(cx.throw_type_error("ep9_rt: this is no buffer"));
    };
    let number = |v: Local<'s>| v.as_number().unwrap_or(0.0) as u64;
    let (offset, size) = (number(args.get(1)), number(args.get(2)));
    if offset.saturating_add(size) > len {
        return Err(cx.throw_range_error("ep9_rt: a random fill past the end of the buffer"));
    }
    let mut bytes = [0u8; 1024];
    let mut large: Vec<u8> = Vec::new();
    let piece: &mut [u8] = if size <= bytes.len() as u64 {
        &mut bytes
    } else {
        large.resize(PIECE.min(size) as usize, 0);
        &mut large
    };
    let mut at = 0;
    while at < size {
        let count = (size - at).min(piece.len() as u64);
        let part = piece.get_mut(..count as usize).unwrap_or_default();
        if let Err(e) = ep9_os::random::fill(part) {
            return Err(no_random(cx, &e));
        }
        cx.write_buffer_bytes(buffer, start + offset + at, part)?;
        at += count;
    }
    Ok(Local::undefined())
}

/// `n.random48()`: a random whole number below 2^48.
fn host_random48<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    match random::take::<6>() {
        Ok([a, b, c, d, e, f]) => {
            let n = u64::from_be_bytes([0, 0, a, b, c, d, e, f]);
            Ok(Local::number(n as f64))
        }
        Err(e) => Err(no_random(cx, &e)),
    }
}

/// `n.uuid(ms)`: the text of a new UUID, version 4, or version 7 with a time.
fn host_uuid<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ms = args.get(0).as_number().map(|ms| ms as u64);
    match random::uuid(ms) {
        Ok(text) => Ok(cx.new_string_latin1(&text)?.into()),
        Err(e) => Err(no_random(cx, &e)),
    }
}

/// `n.equal(a, b)`: whether 2 buffers of the same length have the same bytes, in a time that does not
/// depend on the bytes. `null`: the lengths differ; 1 or 2: that argument is no buffer.
fn host_equal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut places = [None, None];
    for (i, place) in places.iter_mut().enumerate() {
        *place = buffer_source(cx, args.get(i))?;
        if place.is_none() {
            return Ok(Local::int32(i as i32 + 1));
        }
    }
    let [Some(a), Some(b)] = places else {
        return Ok(Local::undefined());
    };
    if a.2 != b.2 {
        return Ok(Local::null());
    }
    // The bytes of the first one are copied: only one buffer can be read in its place at a time.
    let mut few = [0u8; 64];
    let mut many: Vec<u8> = Vec::new();
    let first = match few.get_mut(..a.2 as usize) {
        Some(first) => first,
        None => {
            many.resize(a.2 as usize, 0);
            &mut many
        }
    };
    copy_bytes(cx, a, first)?;
    let mut rest = &*first;
    let mut differs = 0u64;
    each_piece(cx, b, |bytes| {
        let (now, later) = rest.split_at(bytes.len());
        differs |= random::difference(now, bytes);
        rest = later;
    })?;
    Ok(Local::boolean(differs == 0))
}
