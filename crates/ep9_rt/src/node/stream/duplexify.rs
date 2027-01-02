//! `Duplex.from(body)`: a port of Node.js v24.22.1 `lib/internal/streams/duplexify.js` (MIT: `THIRD-PARTY-LICENSE`).
//!
//! ```text
//!  a Duplex                            ─► itself
//!  a Readable, a Writable, a pair      ─► [`join`]: a Duplex that reads from one and writes to the other
//!  async function*(source)             ─► `fromAsyncGen` of lib/stream_operators.ts: each write is an item of `source`
//!  async function(source)              ─► the same, and only its writable half
//!  an iterable                         ─► Readable.from with the class Duplexify
//!  a promise                           ─► one chunk
//! ```
//!
//! ep9 has no web streams and no Blob: a body that is one throws as any other object does.

use ep9_vm::{Args, Cx, HostTable, JsArray, JsObject, JsResult, Local};

use super::compose::{call_once, closure, on, on_state};
use super::data::{
    StreamData, StreamItem, call_method, invoke_key, invoke_name, new_abort_error, next_tick,
    opt_read_key, read_key, read_name, read_rstate, read_wstate, set_slot, slot, write_key,
};
use super::destroy::destroyer_steps;
use super::eos::eos_call;
use super::operators::generator;
use super::pipeline::{from_class, is_iterable};
use super::utils::{
    is_node_stream, is_readable_node_stream, is_readable_val, is_writable_node_stream,
    is_writable_val,
};
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::node::errors;

const FILE: &str = "node:internal/streams/duplexify";

// ---- class Duplexify -------------------------------------------------------------------------------------

#[cold]
fn duplexify_class(t: &mut HostTable) {
    t.file(FILE);
    t.class("Duplexify", 1, new_duplexify);
}

fn class_of<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<Local<'s>> {
    let class = d.item(cx, StreamItem::DuplexifyClass);
    if !class.is_undefined() {
        return Ok(class);
    }
    let parent = d.item(cx, StreamItem::DuplexClass).as_function();
    let class = cx
        .new_host_class(duplexify_class, d.value(), parent)?
        .into();
    d.put(cx, StreamItem::DuplexifyClass, class)?;
    Ok(class)
}

fn new_duplexify<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    if nt.is_undefined() {
        let text = "Class constructor Duplexify cannot be invoked without 'new'";
        return Err(cx.throw_type_error(text));
    }
    let options = args.get(0);
    let parent = d.item(cx, StreamItem::DuplexClass);
    let made: Local<'s> = cx.construct(parent, &[options], nt)?.into();
    let (no, yes) = (Local::boolean(false), Local::boolean(true));
    if opt_read_key(cx, d, options, StreamItem::KeyReadable)?.as_bool() == Some(false) {
        let state = read_rstate(cx, d, made)?;
        write_key(cx, d, state, StreamItem::KeyReadable, no)?;
        write_key(cx, d, state, StreamItem::KeyEnded, yes)?;
        write_key(cx, d, state, StreamItem::KeyEndEmitted, yes)?;
    }
    if opt_read_key(cx, d, options, StreamItem::KeyWritable)?.as_bool() == Some(false) {
        let state = read_wstate(cx, d, made)?;
        write_key(cx, d, state, StreamItem::KeyWritable, no)?;
        cx.put(state, "ending", yes)?;
        write_key(cx, d, state, StreamItem::KeyEnded, yes)?;
        write_key(cx, d, state, StreamItem::KeyFinished, yes)?;
    }
    Ok(made)
}

/// `new Duplexify({ [name]: value, .. })`.
fn new_with<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    options: &[(&str, Local<'s>)],
) -> JsResult<Local<'s>> {
    let options = literal(cx, options)?;
    let class = class_of(cx, d)?;
    Ok(cx.construct(class, &[options.into()], class)?.into())
}

fn literal<'s>(cx: &mut Cx<'s>, fields: &[(&str, Local<'s>)]) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object();
    for &(name, v) in fields {
        cx.create_data_property_or_throw(o, name, v)?;
    }
    Ok(o)
}

// ---- duplexify -------------------------------------------------------------------------------------------

/// node's `isDuplexNodeStream(obj)`.
fn is_duplex<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, v: Local<'s>) -> JsResult<bool> {
    if !cx.to_boolean(v) {
        return Ok(false);
    }
    let is_pipe = read_name(cx, v, "pipe")?.is_callable();
    let state = read_rstate(cx, d, v)?;
    Ok(is_pipe
        && cx.to_boolean(state)
        && read_key(cx, d, v, StreamItem::KeyOn)?.is_callable()
        && read_key(cx, d, v, StreamItem::KeyWrite)?.is_callable())
}

/// `duplexify(body, name)`.
pub(super) fn duplexify<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    body: Local<'s>,
    name: &str,
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    let (no, yes) = (Local::boolean(false), Local::boolean(true));
    if is_duplex(cx, d, body)? {
        return Ok(body);
    }
    if is_readable_node_stream(cx, d, body, false)? {
        return join(cx, d, body, none);
    }
    if is_writable_node_stream(cx, d, body)? {
        return join(cx, d, none, body);
    }
    if is_node_stream(cx, d, body)? {
        return join(cx, d, no, no);
    }
    if body.is_callable() {
        return from_function(cx, d, body, name);
    }
    if is_iterable(cx, body, None)? {
        let options = literal(cx, &[("objectMode", yes), ("writable", no)])?;
        let class = class_of(cx, d)?;
        return from_class(cx, d, class, body, options.into());
    }
    let reads = opt_read_key(cx, d, body, StreamItem::KeyReadable)?;
    let writes = opt_read_key(cx, d, body, StreamItem::KeyWritable)?;
    // (`typeof null` is 'object')
    let is_half = |v: Local<'s>| v.is_null() || v.is_object() && !v.is_callable();
    if is_half(reads) || is_half(writes) {
        let reads = match cx.to_boolean(reads) {
            false => none,
            true if is_readable_node_stream(cx, d, reads, false)? => reads,
            true => duplexify(cx, d, reads, "body")?,
        };
        let writes = match cx.to_boolean(writes) {
            false => none,
            true if is_writable_node_stream(cx, d, writes)? => writes,
            true => duplexify(cx, d, writes, "body")?,
        };
        return join(cx, d, reads, writes);
    }
    let then = opt_read_key(cx, d, body, StreamItem::KeyThen)?;
    if then.is_callable() {
        let s = cx.new_record(&[d.value(), none]);
        let (got, failed) = (closure(cx, s, on_value, 1), closure(cx, s, on_reason, 1));
        cx.call(then, body, &[got, failed])?;
        let read = d.item(cx, StreamItem::NopFn);
        let made = new_with(
            cx,
            d,
            &[("objectMode", yes), ("writable", no), ("read", read)],
        )?;
        set_slot(cx, s, 1, made)?;
        return Ok(made);
    }
    let want = [
        "Blob",
        "ReadableStream",
        "WritableStream",
        "Stream",
        "Iterable",
        "AsyncIterable",
        "Function",
        "{ readable, writable } pair",
        "Promise",
    ]
    .map(Into::into);
    Err(errors::invalid_arg_type(cx, &name.into(), &want, body))
}

on_state! {
    on_value = on_value_steps;
    on_reason = on_reason_steps;
    on_nothing = on_nothing_steps;
    last = last_steps;
}

/// The promise of `Duplex.from(promise)` has a value. State: 1 the stream.
fn on_value_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    args: Args<'s>,
) -> JsResult<()> {
    let (stream, v) = (slot(cx, s, 1), args.get(0));
    if !v.is_undefined_or_null() {
        invoke_key(cx, d, stream, StreamItem::KeyPush, "d.push", &[v])?;
    }
    let null = [Local::null()];
    invoke_key(cx, d, stream, StreamItem::KeyPush, "d.push", &null)?;
    Ok(())
}

fn on_reason_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    args: Args<'s>,
) -> JsResult<()> {
    let stream = slot(cx, s, 1);
    destroyer_steps(cx, d, stream, args.get(0))
}

// ---- a function ------------------------------------------------------------------------------------------

/// The state of a stream around an async function: 1 the stream, 2 its promise, 3 `final` has begun, 4 `final` of
/// `fromAsyncGen`.
mod fs {
    pub(super) const STREAM: u64 = 1;
    pub(super) const PROMISE: u64 = 2;
    pub(super) const IS_LAST: u64 = 3;
    pub(super) const FINAL: u64 = 4;
}

fn from_function<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    body: Local<'s>,
    name: &str,
) -> JsResult<Local<'s>> {
    let parts = generator(cx, d, "fromAsyncGen", &[body])?;
    let value = read_key(cx, d, parts, StreamItem::KeyValue)?;
    if is_duplex(cx, d, value)? {
        return Ok(value);
    }
    let write = read_key(cx, d, parts, StreamItem::KeyWrite)?;
    let end = read_key(cx, d, parts, StreamItem::KeyFinal)?;
    let destroy = read_key(cx, d, parts, StreamItem::KeyDestroy)?;
    let yes = Local::boolean(true);
    if is_iterable(cx, value, None)? {
        let options = literal(
            cx,
            &[
                ("objectMode", yes),
                ("write", write),
                ("final", end),
                ("destroy", destroy),
            ],
        )?;
        let class = class_of(cx, d)?;
        return from_class(cx, d, class, value, options.into());
    }
    let then = opt_read_key(cx, d, value, StreamItem::KeyThen)?;
    if !then.is_callable() {
        let want = "Iterable, AsyncIterable or AsyncFunction";
        return Err(errors::invalid_return_value(cx, want, name, value));
    }
    let (none, no) = (Local::undefined(), Local::boolean(false));
    let s = cx.new_record(&[d.value(), none, none, no, end]);
    let (got, failed) = (closure(cx, s, on_nothing, 1), closure(cx, s, on_reason, 1));
    let promise = cx.call(then, value, &[got, failed])?;
    set_slot(cx, s, fs::PROMISE, promise)?;
    let end = closure(cx, s, last, 1);
    let made = new_with(
        cx,
        d,
        &[
            ("objectMode", yes),
            ("readable", no),
            ("write", write),
            ("final", end),
            ("destroy", destroy),
        ],
    )?;
    set_slot(cx, s, fs::STREAM, made)?;
    Ok(made)
}

/// The function has returned.
fn on_nothing_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    args: Args<'s>,
) -> JsResult<()> {
    let v = args.get(0);
    if !v.is_undefined_or_null() {
        return Err(errors::invalid_return_value(cx, "nully", "body", v));
    }
    // (it has not read all of its input: the streams before this one end too)
    if slot(cx, s, fs::IS_LAST).as_bool() != Some(true) {
        let stream = slot(cx, s, fs::STREAM);
        destroyer_steps(cx, d, stream, Local::undefined())?;
    }
    Ok(())
}

/// `final(cb)`: `cb` after the end of the function.
fn last_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    args: Args<'s>,
) -> JsResult<()> {
    set_slot(cx, s, fs::IS_LAST, Local::boolean(true))?;
    let promise = slot(cx, s, fs::PROMISE);
    let state = cx.new_record(&[d.value(), promise, args.get(0)]);
    let f = closure(cx, state, wait_last, 0);
    let end = slot(cx, s, fs::FINAL);
    call_method(cx, end, Local::undefined(), "final", &[f])?;
    Ok(())
}

fn wait_last<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let items = [0, 1, 2].map(|i| slot(cx, s, i));
    Ok(flow::start::<Last>(cx, (args.callee(), this), &items)?.into())
}

/// Items: 0 the data, 1 the promise, 2 the callback.
struct Last;

impl Flow for Last {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        if at == 0 {
            return Ok(flow::wait(s.get(cx, 1), 1));
        }
        let e = match got {
            Got::Fulfilled(_) => Local::null(),
            Got::Rejected(e) => e,
        };
        let d = StreamData::from_local(cx, s.get(cx, 0))?;
        let callback = s.get(cx, 2);
        next_tick(cx, d, callback, &[e])?;
        Ok(flow::done(Local::undefined()))
    }
}

// ---- a Readable and a Writable ---------------------------------------------------------------------------

/// The items of the state of a joined stream.
mod js {
    pub(super) const DUPLEX: u64 = 1;
    pub(super) const READ: u64 = 2;
    pub(super) const WRITE: u64 = 3;
    pub(super) const ON_DRAIN: u64 = 4;
    pub(super) const ON_FINISH: u64 = 5;
    pub(super) const ON_READABLE: u64 = 6;
    /// undefined, the callback of `_destroy`, or null after the end.
    pub(super) const ON_CLOSE: u64 = 7;
}

/// `_duplexify({ readable, writable })`.
fn join<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    mut r: Local<'s>,
    w: Local<'s>,
) -> JsResult<Local<'s>> {
    if cx.to_boolean(r) && !read_key(cx, d, r, StreamItem::KeyRead)?.is_callable() {
        let class = d.item(cx, StreamItem::ReadableClass);
        r = invoke_name(cx, class, "wrap", "Readable.wrap", &[r])?;
    }
    let (reads, writes) = (is_readable_val(cx, d, r)?, is_writable_val(cx, d, w)?);
    let (reads, writes) = (cx.to_boolean(reads), cx.to_boolean(writes));
    let r_mode = opt_read_key(cx, d, r, StreamItem::KeyReadableObjectMode)?;
    let w_mode = opt_read_key(cx, d, w, StreamItem::KeyWritableObjectMode)?;
    let options = [
        ("readableObjectMode", Local::boolean(cx.to_boolean(r_mode))),
        ("writableObjectMode", Local::boolean(cx.to_boolean(w_mode))),
        ("readable", Local::boolean(reads)),
        ("writable", Local::boolean(writes)),
    ];
    let duplex = new_with(cx, d, &options)?;
    let none = Local::undefined();
    let s = cx.new_record(&[d.value(), duplex, r, w, none, none, none, none]);
    if writes {
        let f = closure(cx, s, write_over, 1);
        eos_call(cx, d, w, none, f, false)?;
        let f = closure(cx, s, write, 3);
        write_key(cx, d, duplex, StreamItem::KeyUnderWrite, f)?;
        let f = closure(cx, s, finish, 1);
        write_key(cx, d, duplex, StreamItem::KeyUnderFinal, f)?;
        on(cx, d, w, StreamItem::KeyDrain, (s, on_drain, 0))?;
        on(cx, d, w, StreamItem::KeyFinish, (s, on_finish, 0))?;
    }
    if reads {
        let f = closure(cx, s, read_over, 1);
        eos_call(cx, d, r, none, f, false)?;
        on(cx, d, r, StreamItem::KeyReadable, (s, on_readable, 0))?;
        on(cx, d, r, StreamItem::KeyEnd, (s, on_end, 0))?;
        let f = closure(cx, s, read, 0);
        write_key(cx, d, duplex, StreamItem::KeyUnderRead, f)?;
    }
    let f = closure(cx, s, destroy, 2);
    write_key(cx, d, duplex, StreamItem::KeyUnderDestroy, f)?;
    Ok(duplex)
}

on_state! {
    write_over = write_over_steps;
    read_over = read_over_steps;
    write = write_steps;
    finish = finish_steps;
    on_drain = on_drain_steps;
    on_finish = on_finish_steps;
    on_readable = on_readable_steps;
    on_end = on_end_steps;
    read = read_steps;
    destroy = destroy_steps;
}

/// `onfinished(err)`, and the other half ends with an error too.
fn over<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    other: u64,
    e: Local<'s>,
) -> JsResult<()> {
    if cx.to_boolean(e) {
        let other = slot(cx, s, other);
        destroyer_steps(cx, d, other, e)?;
    }
    let f = slot(cx, s, js::ON_CLOSE);
    set_slot(cx, s, js::ON_CLOSE, Local::null())?;
    if cx.to_boolean(f) {
        cx.call(f, Local::undefined(), &[e])?;
    } else if cx.to_boolean(e) {
        let duplex = slot(cx, s, js::DUPLEX);
        invoke_key(cx, d, duplex, StreamItem::KeyDestroy, "d.destroy", &[e])?;
    }
    Ok(())
}

fn write_over_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    args: Args<'s>,
) -> JsResult<()> {
    over(cx, d, s, js::READ, args.get(0))
}

fn read_over_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    args: Args<'s>,
) -> JsResult<()> {
    over(cx, d, s, js::WRITE, args.get(0))
}

fn write_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    args: Args<'s>,
) -> JsResult<()> {
    let (w, callback) = (slot(cx, s, js::WRITE), args.get(2));
    let chunk = [args.get(0), args.get(1)];
    let more = invoke_key(cx, d, w, StreamItem::KeyWrite, "w.write", &chunk)?;
    if cx.to_boolean(more) {
        call_method(cx, callback, Local::undefined(), "callback", &[])?;
        return Ok(());
    }
    set_slot(cx, s, js::ON_DRAIN, callback)
}

fn finish_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    args: Args<'s>,
) -> JsResult<()> {
    let w = slot(cx, s, js::WRITE);
    invoke_key(cx, d, w, StreamItem::KeyEnd, "w.end", &[])?;
    set_slot(cx, s, js::ON_FINISH, args.get(0))
}

fn on_drain_steps<'s>(
    cx: &mut Cx<'s>,
    _d: StreamData<'s>,
    s: Local<'s, JsArray>,
    _args: Args<'s>,
) -> JsResult<()> {
    call_once(cx, s, js::ON_DRAIN, &[]).map(|_| ())
}

fn on_finish_steps<'s>(
    cx: &mut Cx<'s>,
    _d: StreamData<'s>,
    s: Local<'s, JsArray>,
    _args: Args<'s>,
) -> JsResult<()> {
    call_once(cx, s, js::ON_FINISH, &[]).map(|_| ())
}

fn on_readable_steps<'s>(
    cx: &mut Cx<'s>,
    _d: StreamData<'s>,
    s: Local<'s, JsArray>,
    _args: Args<'s>,
) -> JsResult<()> {
    call_once(cx, s, js::ON_READABLE, &[]).map(|_| ())
}

fn on_end_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    _args: Args<'s>,
) -> JsResult<()> {
    let duplex = slot(cx, s, js::DUPLEX);
    let null = [Local::null()];
    invoke_key(cx, d, duplex, StreamItem::KeyPush, "d.push", &null)?;
    Ok(())
}

fn read_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    _args: Args<'s>,
) -> JsResult<()> {
    let (duplex, r) = (slot(cx, s, js::DUPLEX), slot(cx, s, js::READ));
    loop {
        let chunk = invoke_key(cx, d, r, StreamItem::KeyRead, "r.read", &[])?;
        if chunk.is_null() {
            let f = read_key(cx, d, duplex, StreamItem::KeyUnderRead)?;
            return set_slot(cx, s, js::ON_READABLE, f);
        }
        let more = invoke_key(cx, d, duplex, StreamItem::KeyPush, "d.push", &[chunk])?;
        if !cx.to_boolean(more) {
            return Ok(());
        }
        cx.poll_interrupt()?;
    }
}

fn destroy_steps<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    s: Local<'s, JsArray>,
    args: Args<'s>,
) -> JsResult<()> {
    let (mut e, callback) = (args.get(0), args.get(1));
    let is_over = slot(cx, s, js::ON_CLOSE).is_null();
    if !cx.to_boolean(e) && !is_over {
        e = new_abort_error(cx, d, None)?;
    }
    for at in [js::ON_READABLE, js::ON_DRAIN, js::ON_FINISH] {
        set_slot(cx, s, at, Local::null())?;
    }
    if is_over {
        call_method(cx, callback, Local::undefined(), "callback", &[e])?;
        return Ok(());
    }
    set_slot(cx, s, js::ON_CLOSE, callback)?;
    for at in [js::WRITE, js::READ] {
        let half = slot(cx, s, at);
        destroyer_steps(cx, d, half, e)?;
    }
    Ok(())
}
