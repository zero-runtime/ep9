// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// Ported for ep9 from Node.js lib/zlib.js and src/node_zlib.cc (v24.22.1).

//! `gzip(data, options, callback)`, `gzipSync(data, options)` and the other 20 functions that take all the data at once.
//!
//! ```text
//!  options are none, or an object of the program's own with known names only ([`Opts::is_plain`]), and the data are bytes
//!      yes ─► the codec alone, with no stream: here, or on a thread of pool.rs
//!      no  ─► node's way: a stream, `end(data)`, its events `data`, `error` and `end`
//! ```
//!
//! The short way is for speed: a stream for 1 KiB costs more than its bytes. The checks and their order are the same
//! (`options.rs`), and so are the results and the errors. Nobody sees the difference but a program that puts its own
//! functions on the prototypes of the streams: it does not get to see a stream that is not there.

use std::sync::{Arc, Mutex, PoisonError};

use ep9_vm::{Args, Cx, HostFn, JsResult, Local};
use ep9_zlib::{Codec, PackZstd, Problem, Step, ZstdSettings};

use super::options::{self, Maker, Name, Opts, codec_of};
use super::{D, It, Kind, stream};
use crate::keep;
use crate::loop_::Task;
use crate::node::buffer::{
    self,
    check::{invalid_type, run_by_new},
};
use crate::node::crypto::calls::{self, read};
use crate::node::crypto::data::Data;
use crate::node::errors::{Code, host, validate};
use crate::node::net::{call_m, write as put};
use crate::node::{pool, shared};
use crate::web::buffer_source;

/// The least room for the output of one call of a codec.
const ROOM: usize = 16 << 10;

/// The work for one call.
struct Job {
    codec: AnyCodec,
    /// The flush for all data; then that of one more call with no byte, which a stream makes at its end. (With the usual
    /// numbers, `Z_NO_FLUSH` and `Z_FINISH`, one call does both.)
    flush: u32,
    last: Option<u32>,
    /// `_maxOutputLength`.
    most: f64,
    /// `_rejectGarbageAfterEnd`.
    is_strict: bool,
}

enum AnyCodec {
    Codec(Box<Codec>),
    Zstd(Box<ZstdSettings>),
}

/// Why there is no output.
pub(super) enum Failure {
    Codec(Problem),
    TooLarge(f64),
    Trailing,
}

impl Job {
    /// All of `input` through the codec.
    fn run(self, input: &[u8]) -> Result<Vec<u8>, Failure> {
        let mut codec: Box<dyn Step> = match self.codec {
            AnyCodec::Codec(codec) => codec,
            AnyCodec::Zstd(settings) => Box::new(PackZstd::new(*settings)),
        };
        let mut out = Vec::new();
        let (mut flush, mut last) = (self.flush, self.last);
        let (mut left, mut end) = (input.len(), 0);
        loop {
            // (twice the size at each step, so the copies of a large output cost no more than its bytes)
            let room = ROOM.max(end);
            out.resize(end + room, 0);
            let rest = input.get(input.len() - left..).unwrap_or_default();
            let place = out.get_mut(end..).unwrap_or_default();
            let now = codec.run(flush, rest, place);
            if let Some(problem) = codec.problem() {
                return Err(Failure::Codec(problem));
            }
            left = now.input;
            end += room - now.output;
            if end as f64 > self.most {
                return Err(Failure::TooLarge(self.most));
            }
            if now.output != 0 {
                match last.take().filter(|_| left == 0) {
                    Some(next) => flush = next,
                    None => break,
                }
            }
        }
        if left > 0 && self.is_strict {
            return Err(Failure::Trailing);
        }
        out.truncate(end);
        Ok(out)
    }
}

impl Failure {
    fn error<'s>(self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        match self {
            Failure::Codec(problem) => stream::error_of(cx, &problem),
            Failure::TooLarge(most) => stream::too_large(cx, Local::number(most)),
            Failure::Trailing => host::error_of(cx, Code::TrailingJunkAfterStreamEnd, &[]),
        }
    }
}

/// The steps of the constructor of `kind`, with no stream. `is_later`: for `x(data, callback)`, which in node writes the
/// data with `options.flush` first.
fn job_of<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    kind: Kind,
    opts: &mut Opts<'s>,
    is_later: bool,
) -> JsResult<Job> {
    options::fix_window(cx, kind, opts)?;
    let own = options::of_kind(cx, kind, opts)?;
    let all = options::of_all(cx, d, kind, opts)?;
    let is_strict = all.has_some && {
        let v = opts.get(cx, Name::RejectGarbageAfterEnd)?;
        v.as_bool() == Some(true)
    };
    let maker = match own.maker {
        Maker::Word(word) => codec_of(word),
        maker => maker,
    };
    let codec = match maker {
        Maker::Codec(codec) => AnyCodec::Codec(codec),
        Maker::Zstd(settings) => AnyCodec::Zstd(settings),
        Maker::Word(_) => return Err(calls::type_error(cx, "ep9_rt: a kind with no codec")),
    };
    let [first, finish] =
        [all.flush, all.finish_flush].map(|v| v.as_number().unwrap_or(0.0) as u32);
    // (`Z_FINISH`, and the `END` of brotli and zstd)
    let end = match kind {
        Kind::BrotliCompress | Kind::BrotliDecompress => 2,
        Kind::ZstdCompress | Kind::ZstdDecompress => 2,
        _ => 4,
    };
    let (flush, last) = match is_later && (first != 0 || finish != end) {
        true => (first, Some(stream::stronger(first, finish))),
        false => (finish, None),
    };
    Ok(Job {
        codec,
        flush,
        last,
        most: all.most_output.as_number().unwrap_or(f64::MAX),
        is_strict,
    })
}

/// The bytes of `data`: a string, a view or an ArrayBuffer. `None` for another value.
fn bytes_of<'s>(cx: &mut Cx<'s>, data: Local<'s>) -> JsResult<Option<Vec<u8>>> {
    if let Some(text) = data.as_string() {
        return Ok(Some(buffer::utf8_bytes(cx, text)?));
    }
    let Some((from, at, len)) = buffer_source(cx, data)? else {
        return Ok(None);
    };
    let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    cx.read_buffer_bytes(from, at, len, &mut bytes)?;
    Ok(Some(bytes))
}

/// Whether `data` are bytes, and as many as a program sees: `byteLength` of an own name can say something else, and node's
/// stream finds that out.
fn is_bytes<'s>(cx: &mut Cx<'s>, data: Local<'s>) -> JsResult<bool> {
    if data.is_string() {
        return Ok(true);
    }
    let Some((_, _, len)) = buffer_source(cx, data)? else {
        return Ok(false);
    };
    Ok(read(cx, data, "byteLength")?.as_number() == Some(len as f64))
}

// ---- xSync(data, options) --------------------------------------------------------------------------

pub(super) fn at_once<'s, const KIND: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_undefined() {
        return run_by_new(cx, args, nt, |cx, this, args| {
            at_once::<KIND>(cx, this, args, Local::undefined())
        });
    }
    let d = Data::of(cx, &args)?;
    at_once_steps(cx, d, Kind::of(KIND), args.get(0), args.get(1))
}

fn at_once_steps<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    kind: Kind,
    data: Local<'s>,
    opts: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = d.object(cx, It::Keep)?;
    let mut opts = Opts::of(cx, d, opts)?;
    if !opts.is_plain(cx)? || !is_bytes(cx, data)? {
        let class = kind.class(cx, d);
        let engine = calls::construct(cx, class, &[opts.v])?;
        return with_stream(cx, d, engine, data);
    }
    let job = job_of(cx, d, kind, &mut opts, false)?;
    let bytes = bytes_of(cx, data)?.unwrap_or_default();
    match job.run(&bytes) {
        Ok(out) => buffer::new_buffer(cx, k, &out),
        Err(failure) => {
            let e = failure.error(cx)?;
            Err(cx.throw(e))
        }
    }
}

#[cold]
fn no_data<'s>(cx: &mut Cx<'s>, data: Local<'s>) -> ep9_vm::Throw {
    let want = ["string", "Buffer", "TypedArray", "DataView", "ArrayBuffer"];
    invalid_type(cx, "buffer", &want, data)
}

/// `zlibBufferSync(engine, buffer)`.
fn with_stream<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    engine: Local<'s>,
    data: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = d.object(cx, It::Keep)?;
    let chunk = match super::super::process::is_view(cx, data) {
        true => data,
        false => match bytes_of(cx, data)? {
            Some(bytes) => buffer::new_buffer(cx, k, &bytes)?,
            None => return Err(no_data(cx, data)),
        },
    };
    let flag = read(cx, engine, "_finishFlushFlag")?;
    let out = stream::process_chunk_sync(cx, d, engine, chunk, flag)?;
    let info = read(cx, engine, "_info")?;
    match cx.to_boolean(info) {
        true => with_engine(cx, out, engine),
        false => Ok(out),
    }
}

/// `{ buffer, engine }`.
fn with_engine<'s>(cx: &mut Cx<'s>, out: Local<'s>, engine: Local<'s>) -> JsResult<Local<'s>> {
    let both = cx.new_object();
    calls::add(cx, both, "buffer", out)?;
    calls::add(cx, both, "engine", engine)?;
    Ok(both.into())
}

// ---- x(data, options, callback) --------------------------------------------------------------------

pub(super) fn later<'s, const KIND: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_undefined() {
        return run_by_new(cx, args, nt, |cx, this, args| {
            later::<KIND>(cx, this, args, Local::undefined())
        });
    }
    let d = Data::of(cx, &args)?;
    let (data, mut opts, mut callback) = (args.get(0), args.get(1), args.get(2));
    if opts.is_callable() {
        callback = opts;
        opts = cx.new_object().into();
    }
    later_steps(cx, d, Kind::of(KIND), data, opts, callback)?;
    Ok(Local::undefined())
}

/// The output of a thread, or why there is none.
pub(super) type Place = Arc<Mutex<Option<Result<Vec<u8>, Failure>>>>;

fn later_steps<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    kind: Kind,
    data: Local<'s>,
    opts: Local<'s>,
    callback: Local<'s>,
) -> JsResult<()> {
    let mut opts = Opts::of(cx, d, opts)?;
    if !opts.is_plain(cx)? || !is_bytes(cx, data)? {
        return by_stream(cx, d, kind, data, opts.v, callback);
    }
    let job = job_of(cx, d, kind, &mut opts, true)?;
    validate::function(cx, callback, "callback".into())?;
    let bytes = bytes_of(cx, data)?.unwrap_or_default();
    let rt = shared(cx)?;
    let k = d.object(cx, It::Keep)?;
    let op = rt.lp.next_id();
    let finish = match d.item(cx, It::FinishOneshot) {
        made if !made.is_undefined() => made,
        _ => {
            let made = cx.new_builtin_closure(finish as HostFn, "", 2, d.value());
            d.put(cx, It::FinishOneshot, made)?;
            made.into()
        }
    };
    let kept = cx.new_record(&[Local::number(f64::from(op)), callback]);
    let entry = cx.new_record(&[finish, kept.into()]);
    keep::store(cx, k, op, "ZLIB", entry)?;
    let place = Place::default();
    rt.zlib.oneshots.borrow_mut().insert(op, Arc::clone(&place));
    rt.lp.begin_op(op);
    let waker = rt.lp.waker();
    pool::run(Box::new(move || {
        let done = job.run(&bytes);
        *place.lock().unwrap_or_else(PoisonError::into_inner) = Some(done);
        waker.post(Task::Completion { op, result: Ok(0) });
    }));
    Ok(())
}

/// The answer for the entry `args.get(0)` came. With `args.get(1)` the program ends: nobody gets it.
fn finish<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    let d = Data::of(cx, &args)?;
    let is_end = args.get(1).as_bool() == Some(true);
    let Some(kept) = args.get(0).as_array().filter(|_| !is_end) else {
        return Ok(none);
    };
    let [op, callback] = [0, 1].map(|i| cx.dense_element(kept, i).unwrap_or(none));
    let op = cx.to_uint32(op)?;
    let place = shared(cx)?.zlib.oneshots.borrow_mut().remove(&op);
    let done = place.and_then(|p| p.lock().unwrap_or_else(PoisonError::into_inner).take());
    match done {
        None => {}
        Some(Ok(out)) => {
            let k = d.object(cx, It::Keep)?;
            let out = buffer::new_buffer(cx, k, &out)?;
            cx.call(callback, none, &[Local::null(), out])?;
        }
        Some(Err(failure)) => {
            let e = failure.error(cx)?;
            cx.call(callback, none, &[e])?;
        }
    }
    Ok(none)
}

/// `zlibBuffer(new X(opts), buffer, callback)`.
fn by_stream<'s>(
    cx: &mut Cx<'s>,
    d: D<'s>,
    kind: Kind,
    data: Local<'s>,
    opts: Local<'s>,
    callback: Local<'s>,
) -> JsResult<()> {
    let class = kind.class(cx, d);
    let engine = calls::construct(cx, class, &[opts])?;
    validate::function(cx, callback, "callback".into())?;
    // Streams take strings and Uint8Arrays: the bytes of another view or of a buffer come as a Buffer.
    let data = match !data.is_string() && buffer_source(cx, data)?.is_some() {
        true => {
            let k = d.object(cx, It::Keep)?;
            let bytes = bytes_of(cx, data)?.unwrap_or_default();
            buffer::new_buffer(cx, k, &bytes)?
        }
        false => data,
    };
    put(cx, engine, "buffers", Local::null())?;
    put(cx, engine, "nread", Local::int32(0))?;
    put(cx, engine, "cb", callback)?;
    for (at, event, f, length) in [
        (It::OnData, "data", on_data as HostFn, 1),
        (It::OnFail, "error", on_fail, 1),
        (It::OnEnd, "end", on_end, 0),
    ] {
        if d.item(cx, at).is_undefined() {
            let made = cx.new_builtin_closure(f, "", length, d.value());
            d.put(cx, at, made)?;
        }
        let (event, f) = (cx.key(event).value(), d.item(cx, at));
        call_m(cx, engine, "on", &[event, f])?;
    }
    call_m(cx, engine, "end", &[data])?;
    Ok(())
}

/// `zlibBufferOnData(chunk)`.
fn on_data<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let chunk = args.get(0);
    let parts = read(cx, this, "buffers")?;
    match parts.as_array() {
        Some(_) => {
            call_m(cx, parts, "push", &[chunk])?;
        }
        None => {
            let parts = cx.new_array();
            cx.create_data_property_index_or_throw(parts, 0, chunk)?;
            put(cx, this, "buffers", parts)?;
        }
    }
    let (n, len) = (read(cx, this, "nread")?, read(cx, chunk, "length")?);
    let n = cx.to_number(n)? + cx.to_number(len)?;
    put(cx, this, "nread", Local::number(n))?;
    let most = read(cx, this, "_maxOutputLength")?;
    if n > cx.to_number(most)? {
        call_m(cx, this, "close", &[])?;
        no_end(cx, this)?;
        let e = stream::too_large(cx, most)?;
        call_m(cx, this, "cb", &[e])?;
    }
    Ok(Local::undefined())
}

fn no_end<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<()> {
    let end = cx.key("end").value();
    call_m(cx, this, "removeAllListeners", &[end])?;
    Ok(())
}

/// `zlibBufferOnError(err)`.
fn on_fail<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    no_end(cx, this)?;
    call_m(cx, this, "cb", &[args.get(0)])?;
    Ok(Local::undefined())
}

/// `zlibBufferOnEnd()`.
fn on_end<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let n = read(cx, this, "nread")?;
    let out = if n.as_number() == Some(0.0) {
        let k = d.object(cx, It::Keep)?;
        buffer::new_buffer(cx, k, &[])?
    } else {
        let parts = read(cx, this, "buffers")?;
        let count = read(cx, parts, "length")?.as_number();
        match (parts.as_array(), count) {
            (Some(list), Some(1.0)) => cx.get_index(list, 0)?,
            _ => {
                let class = d.item(cx, It::Buffer);
                call_m(cx, class, "concat", &[parts, n])?
            }
        }
    };
    call_m(cx, this, "close", &[])?;
    let info = read(cx, this, "_info")?;
    let out = match cx.to_boolean(info) {
        true => with_engine(cx, out, this)?,
        false => out,
    };
    call_m(cx, this, "cb", &[Local::null(), out])?;
    Ok(Local::undefined())
}
