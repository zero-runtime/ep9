//! The child-process pipe `Socket extends Duplex` (`node:net` subset used for child stdio pipes).
//!
//! Ported from Node.js v24.22.1 `lib/net.js` (MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//! Created lazily on the first spawned child pipe so `require('child_process')` never loads
//! `node:stream`.
//!
//! All hidden per-socket state lives in a single 8-slot JS record stored under private name
//! `Cp::PrivSockState` on each `Socket` instance:
//! `[child_id_or_null, index, reading, on_closed_had_err, on_written_arr, on_shut_or_null, bytes, kept]`; `kept` is
//! what its events run in (`scope::keep`).

use ep9_vm::{Args, Cx, HostTable, JsArray, JsResult, Local};

use super::super::async_hooks::scope;
use super::super::{buffer, get, shared};
use super::data::{
    ChildData, Cp, FILE_NET, assign_prop, call_fn, call_method, call_timer, emit_ev,
    get_buffer_ctor, get_idx, get_prop, get_slot, js_str, keep_of, key_d, make_errno_exception,
    mk_cb, mk_rec, next_tick, object_from_template, on_ev, put_d, put_props, set_idx, set_slot,
    shared_fn, throw_not_built,
};
use super::{system_code, uv_of};

/// Slots in a `Socket` instance's private state record (`Cp::PrivSockState`).
const ST_CHILD: u64 = 0;
const ST_INDEX: u64 = 1;
const ST_READING: u64 = 2;
const ST_ON_CLOSED: u64 = 3;
const ST_ON_WRITTEN: u64 = 4;
const ST_ON_SHUT: u64 = 5;
const ST_BYTES: u64 = 6;
const ST_KEPT: u64 = 7;

const HANDLE_KEYS: [&str; 2] = ["fd", "reading"];

fn socket_table(t: &mut HostTable) {
    t.file(FILE_NET);
    t.class("Socket", 2, socket_ctor);
    t.getter("_handle", get_handle);
    t.getter("bytesRead", get_bytes_read);
    t.getter("bytesWritten", get_bytes_written);
    t.getter("pending", get_pending);
    t.getter("readyState", get_ready_state);
    t.method("_read", 0, socket_read);
    t.method("_write", 3, socket_write);
    t.method("_final", 1, socket_final);
    t.method("_destroy", 2, socket_destroy);
    t.method("destroySoon", 0, socket_destroy_soon);
    t.method("ref", 0, socket_ref);
    t.method("unref", 0, socket_unref);
    t.method("setTimeout", 0, socket_set_timeout);
}

/// Lazily constructs `class Socket extends Duplex` and caches it in `d`.
#[cold]
#[inline(never)]
pub(super) fn ensure_socket_class<'s>(cx: &mut Cx<'s>, d: ChildData<'s>) -> JsResult<Local<'s>> {
    let existing = d.item(cx, Cp::SocketClass);
    if !existing.is_undefined() {
        return Ok(existing);
    }
    let k = keep_of(cx, d)?;
    let stream_mod = get(cx, k, "node:stream")?;
    let duplex = cx.get_v(stream_mod, "Duplex")?;
    let priv_state = cx.new_private_name("#socketState");
    put_d(cx, d, Cp::PrivSockState, priv_state.value())?;
    let cls = cx.new_host_class(socket_table, d.value(), duplex.as_function())?;
    let proto = cx.get(cls, "prototype")?;
    put_d(cx, d, Cp::SocketClass, cls.into())?;
    put_d(cx, d, Cp::SocketProto, proto)?;
    Ok(cls.into())
}

/// Returns `true` if `v` is an instance of our child `Socket` class (when created).
#[inline(never)]
pub(super) fn is_socket<'s>(cx: &mut Cx<'s>, d: ChildData<'s>, v: Local<'s>) -> JsResult<bool> {
    let cls = d.item(cx, Cp::SocketClass);
    if cls.is_undefined() || !v.is_object() {
        return Ok(false);
    }
    cx.instance_of(v, cls)
}

/// Reads the private state record of a `Socket` instance.
#[inline(never)]
fn sock_state<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    this: Local<'s>,
) -> JsResult<Local<'s, JsArray>> {
    let key = key_d(cx, d, Cp::PrivSockState)?;
    if let Some(arr) = cx.private_get(this, key).and_then(|v| v.as_array()) {
        return Ok(arr);
    }
    Err(cx.throw_type_error("Invalid Socket receiver"))
}

/// `new Socket(child, index)`.
fn socket_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if !new_target.is_object() {
        return Err(cx.throw_type_error("Class constructor Socket cannot be invoked without 'new'"));
    }
    let d = ChildData::of(cx, &args)?;
    let child_id = args.get(0);
    let index = args.get(1);
    let idx = index.as_int32().unwrap_or(0);
    let readable = idx > 0;

    let opts = cx.new_object();
    put_props(
        cx,
        opts,
        &[
            ("allowHalfOpen", Local::boolean(false)),
            ("autoDestroy", Local::boolean(true)),
            ("emitClose", Local::boolean(false)),
            ("decodeStrings", Local::boolean(false)),
            ("readable", Local::boolean(readable)),
        ],
    )?;

    let this = cx.construct_super(args.callee(), &[opts.into()], new_target)?;
    assign_prop(cx, this.into(), "connecting", Local::boolean(false))?;

    let on_written = cx.new_array();
    let kept = scope::keep(cx, "PIPEWRAP", this.into())?;
    let st = mk_rec(
        cx,
        &[
            child_id,
            Local::int32(idx),
            Local::boolean(readable),
            Local::boolean(false),
            on_written.into(),
            Local::null(),
            Local::number(0.0),
            kept,
        ],
    );
    let priv_key = key_d(cx, d, Cp::PrivSockState)?;
    cx.private_define(this, priv_key, st);

    if readable {
        call_method(cx, this.into(), "read", &[Local::int32(0)])?;
    }
    Ok(this.into())
}

/// `get _handle()`.
fn get_handle<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let st = sock_state(cx, d, this)?;
    let child = get_slot(cx, st, ST_CHILD);
    if child.is_null() {
        return Ok(Local::null());
    }
    let reading = get_slot(cx, st, ST_READING);
    let o = object_from_template(
        cx,
        d,
        Cp::LikeSocketHandle,
        &HANDLE_KEYS,
        &[Local::int32(-1), reading],
    )?;
    Ok(o.into())
}

/// `get bytesRead()`.
fn get_bytes_read<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let st = sock_state(cx, d, this)?;
    let idx = get_slot(cx, st, ST_INDEX).as_int32().unwrap_or(0);
    Ok(if idx > 0 {
        get_slot(cx, st, ST_BYTES)
    } else {
        Local::int32(0)
    })
}

/// `get bytesWritten()`.
fn get_bytes_written<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let st = sock_state(cx, d, this)?;
    let idx = get_slot(cx, st, ST_INDEX).as_int32().unwrap_or(0);
    Ok(if idx > 0 {
        Local::int32(0)
    } else {
        get_slot(cx, st, ST_BYTES)
    })
}

/// `get pending()`.
fn get_pending<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let st = sock_state(cx, d, this)?;
    Ok(Local::boolean(get_slot(cx, st, ST_CHILD).is_null()))
}

/// `get readyState()`.
fn get_ready_state<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let readable_v = get_prop(cx, this, "readable")?;
    let readable = cx.to_boolean(readable_v);
    let writable_v = get_prop(cx, this, "writable")?;
    let writable = cx.to_boolean(writable_v);
    let text = if readable && writable {
        "open"
    } else if readable {
        "readOnly"
    } else if writable {
        "writeOnly"
    } else {
        "closed"
    };
    js_str(cx, text)
}

/// `_read()`.
fn socket_read<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let st = sock_state(cx, d, this)?;
    let child = get_slot(cx, st, ST_CHILD);
    let reading = get_slot(cx, st, ST_READING).as_bool() == Some(true);
    if !child.is_null() && !reading {
        set_slot(cx, st, ST_READING, Local::boolean(true))?;
        let id = child.as_number().unwrap_or(0.0) as u32;
        let idx = get_slot(cx, st, ST_INDEX).as_int32().unwrap_or(0);
        if let Ok(i) = usize::try_from(idx)
            && (1..3).contains(&i)
        {
            let rt = shared(cx)?;
            rt.children.read(&rt.lp, id, i, true);
        }
    }
    Ok(Local::undefined())
}

/// `_write(chunk, encoding, cb)`.
fn socket_write<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let st = sock_state(cx, d, this)?;
    let chunk = args.get(0);
    let encoding = args.get(1);
    let cb = args.get(2);

    let child = get_slot(cx, st, ST_CHILD);
    if child.is_null() {
        let proto = cx.intrinsic(ep9_vm::IntrinsicId::ErrorPrototype);
        let msg = cx.new_string("This socket has been ended by the other party")?;
        let err = cx.new_error_object(proto, Some(msg));
        let code = js_str(cx, "EPIPE")?;
        assign_prop(cx, err.into(), "code", code)?;
        call_fn(cx, cb, Local::undefined(), &[err.into()])?;
        return Ok(Local::undefined());
    }
    let idx = get_slot(cx, st, ST_INDEX).as_int32().unwrap_or(0);
    if idx > 0 {
        let (code, errno) = system_code("EPIPE");
        let err = make_errno_exception(cx, code, errno, "write")?;
        call_fn(cx, cb, Local::undefined(), &[err.into()])?;
        return Ok(Local::undefined());
    }

    let raw_bytes = if let Some(s) = chunk.as_string() {
        let k = keep_of(cx, d)?;
        if buffer::from_untouched(cx, k)?
            && let Some(enc) = enc_for_write(cx, encoding)?
        {
            buffer::text_bytes(cx, s, enc)?
        } else {
            let buf_ctor = get_buffer_ctor(cx, d)?;
            let buf = call_method(cx, buf_ctor, "from", &[chunk, encoding])?;
            read_view_bytes(cx, buf)?
        }
    } else {
        read_view_bytes(cx, chunk)?
    };
    let byte_len = raw_bytes.len();
    // Re-read child id in case Buffer.from ran JS.
    let child_after = get_slot(cx, st, ST_CHILD);
    let id = child_after.as_number().unwrap_or(0.0) as u32;
    let written = {
        let rt = shared(cx)?;
        rt.children.write(&rt.lp, id, raw_bytes)
    };
    match written {
        Err(e) => {
            let (code, errno) = uv_of(&e);
            let err = make_errno_exception(cx, code, errno, "write")?;
            call_fn(cx, cb, Local::undefined(), &[err.into()])?;
        }
        Ok(sync_done) => {
            let prev = get_slot(cx, st, ST_BYTES).as_number().unwrap_or(0.0);
            set_slot(cx, st, ST_BYTES, Local::number(prev + byte_len as f64))?;
            if sync_done {
                call_fn(cx, cb, Local::undefined(), &[])?;
            } else if let Some(queue) = get_slot(cx, st, ST_ON_WRITTEN).as_array() {
                let cb = scope::bind(cx, "WRITEWRAP", cb)?;
                let len = cx.array_length(queue).unwrap_or(0);
                set_idx(cx, queue.into(), len, cb)?;
            }
        }
    }
    Ok(Local::undefined())
}

fn enc_for_write<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<buffer::Enc>> {
    if v.is_undefined() {
        return Ok(Some(buffer::Enc::Utf8));
    }
    buffer::name_enc(cx, v)
}

fn read_view_bytes<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Vec<u8>> {
    let mut out = Vec::new();
    if let Some((buf, start, len)) = crate::web::buffer_source(cx, v)? {
        cx.read_buffer_bytes(buf, start, len, &mut out)?;
    }
    Ok(out)
}

/// `_final(cb)`.
fn socket_final<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let st = sock_state(cx, d, this)?;
    let cb = scope::bind(cx, "SHUTDOWNWRAP", args.get(0))?;
    set_slot(cx, st, ST_ON_SHUT, cb)?;
    let child = get_slot(cx, st, ST_CHILD);
    let idx = get_slot(cx, st, ST_INDEX).as_int32().unwrap_or(0);
    if !child.is_null() && idx == 0 {
        let id = child.as_number().unwrap_or(0.0) as u32;
        let rt = shared(cx)?;
        rt.children.shut(&rt.lp, id);
    }
    let shut_data = mk_rec(cx, &[d.value(), this]);
    let shut_cb = mk_cb(cx, socket_on_shut_imm, "", 0, shut_data.into());
    scope::quiet(cx, |cx| call_timer(cx, d, Cp::FnSetImmediate, &[shut_cb]))?;
    Ok(Local::undefined())
}

fn socket_on_shut_imm<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(rec) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let Some(d) = ChildData::from(get_slot(cx, rec, 0)) else {
        return Ok(Local::undefined());
    };
    let stream = get_slot(cx, rec, 1);
    on_shut(cx, d, stream)?;
    Ok(Local::undefined())
}

/// `_destroy(exception, cb)`.
fn socket_destroy<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let st = sock_state(cx, d, this)?;
    let exception = args.get(0);
    let cb = args.get(1);

    assign_prop(cx, this, "connecting", Local::boolean(false))?;
    let child = get_slot(cx, st, ST_CHILD);
    if !child.is_null() {
        set_slot(cx, st, ST_CHILD, Local::null())?;
        let had_err = cx.to_boolean(exception);
        set_slot(cx, st, ST_ON_CLOSED, Local::boolean(had_err))?;
        let id = child.as_number().unwrap_or(0.0) as u32;
        let idx = get_slot(cx, st, ST_INDEX).as_int32().unwrap_or(0);
        if let Ok(i) = usize::try_from(idx)
            && i < 3
        {
            let rt = shared(cx)?;
            rt.children.close(&rt.lp, id, i);
        }
        call_fn(cx, cb, Local::undefined(), &[exception])?;
    } else {
        call_fn(cx, cb, Local::undefined(), &[exception])?;
        let emit_close = shared_fn(
            cx,
            d,
            Cp::FnSocketCloseFalseNt,
            "",
            1,
            socket_emit_close_false_nt,
        )?;
        next_tick(cx, d, emit_close, &[this])?;
    }
    Ok(Local::undefined())
}

fn socket_emit_close_false_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = ChildData::of(cx, &args)?;
    let stream = args.get(0);
    emit_ev(cx, d, stream, "close", &[Local::boolean(false)])?;
    Ok(Local::undefined())
}

/// `destroySoon()`.
fn socket_destroy_soon<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let w = get_prop(cx, this, "writable")?;
    if cx.to_boolean(w) {
        call_method(cx, this, "end", &[])?;
    }
    let wf = get_prop(cx, this, "writableFinished")?;
    if cx.to_boolean(wf) {
        call_method(cx, this, "destroy", &[])?;
    } else {
        let destroy_fn = get_prop(cx, this, "destroy")?;
        on_ev(cx, this, "once", "finish", destroy_fn)?;
    }
    Ok(Local::undefined())
}

/// `ref()`.
fn socket_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    socket_set_ref(cx, this, &args, true)?;
    Ok(this)
}

/// `unref()`.
fn socket_unref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    socket_set_ref(cx, this, &args, false)?;
    Ok(this)
}

#[inline(never)]
fn socket_set_ref<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: &Args<'s>, on: bool) -> JsResult<()> {
    let d = ChildData::of(cx, args)?;
    let st = sock_state(cx, d, this)?;
    let child = get_slot(cx, st, ST_CHILD);
    if !child.is_null() {
        let id = child.as_number().unwrap_or(0.0) as u32;
        let idx = get_slot(cx, st, ST_INDEX).as_int32().unwrap_or(0);
        let stream_i = usize::try_from(idx).ok().filter(|i| *i < 3);
        let rt = shared(cx)?;
        rt.children.set_ref(&rt.lp, id, stream_i, on);
    }
    Ok(())
}

/// `setTimeout()`.
fn socket_set_timeout<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(throw_not_built(
        cx,
        "the method setTimeout() of a stream of a child process",
    ))
}

// ---- event handlers invoked from `child::turn` / `child::close_turn` ------------------------------

/// Runs `f`, an event of `stream`, in the async context that made it.
pub(super) fn in_scope<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    stream: Local<'s>,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<()>,
) -> JsResult<()> {
    let st = sock_state(cx, d, stream)?;
    let kept = get_slot(cx, st, ST_KEPT);
    scope::run(cx, kept, f)
}

/// `stream` has no more events.
pub(super) fn over<'s>(cx: &mut Cx<'s>, d: ChildData<'s>, stream: Local<'s>) -> JsResult<()> {
    let st = sock_state(cx, d, stream)?;
    let kept = get_slot(cx, st, ST_KEPT);
    scope::over(cx, kept);
    Ok(())
}

/// Delivers `Event::Data(i, bytes)` to `stream`.
#[inline(never)]
pub(super) fn on_data<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    stream: Local<'s>,
    buf: Local<'s>,
    len: usize,
) -> JsResult<()> {
    let st = sock_state(cx, d, stream)?;
    if get_slot(cx, st, ST_CHILD).is_null() {
        return Ok(());
    }
    let prev = get_slot(cx, st, ST_BYTES).as_number().unwrap_or(0.0);
    set_slot(cx, st, ST_BYTES, Local::number(prev + len as f64))?;
    let pushed = call_method(cx, stream, "push", &[buf])?;
    if !cx.to_boolean(pushed) && get_slot(cx, st, ST_READING).as_bool() == Some(true) {
        set_slot(cx, st, ST_READING, Local::boolean(false))?;
        let destroyed_v = get_prop(cx, stream, "destroyed")?;
        let destroyed = cx.to_boolean(destroyed_v);
        if !destroyed {
            let child = get_slot(cx, st, ST_CHILD);
            let idx = get_slot(cx, st, ST_INDEX).as_int32().unwrap_or(0);
            if !child.is_null()
                && let Ok(i) = usize::try_from(idx)
                && (1..3).contains(&i)
            {
                let id = child.as_number().unwrap_or(0.0) as u32;
                let rt = shared(cx)?;
                rt.children.read(&rt.lp, id, i, false);
            }
        }
    }
    Ok(())
}

/// Delivers `Event::Closed(i, res)` to `stream`.
#[inline(never)]
pub(super) fn on_end<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    stream: Local<'s>,
    err: Option<(&'static str, i32)>,
) -> JsResult<()> {
    let st = sock_state(cx, d, stream)?;
    if get_slot(cx, st, ST_CHILD).is_null() {
        return Ok(());
    }
    if let Some((code, errno)) = err {
        let ex = make_errno_exception(cx, code, errno, "read")?;
        call_method(cx, stream, "destroy", &[ex.into()])?;
        return Ok(());
    }
    call_method(cx, stream, "push", &[Local::null()])?;
    call_method(cx, stream, "read", &[Local::int32(0)])?;
    Ok(())
}

/// Delivers `Event::Written(res)` or `Closing::Write` to stdin `stream`.
#[inline(never)]
pub(super) fn on_written<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    stream: Local<'s>,
    err: Option<(&'static str, i32)>,
) -> JsResult<()> {
    let st = sock_state(cx, d, stream)?;
    let Some(queue) = get_slot(cx, st, ST_ON_WRITTEN).as_array() else {
        return Ok(());
    };
    let len = cx.array_length(queue).unwrap_or(0);
    if len == 0 {
        return Ok(());
    }
    let cb = get_idx(cx, queue.into(), 0)?;
    for i in 1..len {
        let v = get_idx(cx, queue.into(), i)?;
        set_slot(cx, queue, i - 1, v)?;
    }
    cx.set(queue, "length", Local::number((len - 1) as f64), true)?;
    if cb.is_undefined() {
        return Ok(());
    }
    if let Some((code, errno)) = err {
        let ex = make_errno_exception(cx, code, errno, "write")?;
        call_fn(cx, cb, Local::undefined(), &[ex.into()])?;
    } else {
        call_fn(cx, cb, Local::undefined(), &[])?;
    }
    Ok(())
}

/// Delivers `Event::Shut` or the `_final` `setImmediate` callback.
#[inline(never)]
pub(super) fn on_shut<'s>(cx: &mut Cx<'s>, d: ChildData<'s>, stream: Local<'s>) -> JsResult<()> {
    let st = sock_state(cx, d, stream)?;
    let cb = get_slot(cx, st, ST_ON_SHUT);
    set_slot(cx, st, ST_ON_SHUT, Local::null())?;
    if !cb.is_null() && !cb.is_undefined() {
        call_fn(cx, cb, Local::undefined(), &[])?;
    }
    Ok(())
}

/// Delivers `Closing::Stream(i)` (`'close'` event after `_destroy`).
#[inline(never)]
pub(super) fn on_closed<'s>(cx: &mut Cx<'s>, d: ChildData<'s>, stream: Local<'s>) -> JsResult<()> {
    let st = sock_state(cx, d, stream)?;
    let had_err = get_slot(cx, st, ST_ON_CLOSED).as_bool() == Some(true);
    emit_ev(cx, d, stream, "close", &[Local::boolean(had_err)])
}
