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
// Ported for ep9 from Node.js v24.22.1 lib/tty.js, parts of lib/net.js and
// lib/internal/stream_base_commons.js, lib/internal/fs/sync_write_stream.js, and the stream part
// of lib/internal/bootstrap/switches/is_main_thread.js (MIT: THIRD-PARTY-LICENSE).

//! `node:tty` and the standard streams (`process.stdin`, `process.stdout`, `process.stderr`) in
//! Rust (`HostTable` form) over [`super::stdio`].
//!
//! ```text
//!  ep9:stdio record ─► TtyData (symbols, private names, handles Map, lazy classes)
//!    kind of fd        stdout, stderr             stdin
//!    TTY               WriteStream (sync)         ReadStream
//!    PIPE / TCP        Socket (async if full)     Socket
//!    FILE              SyncWriteStream (sync)     fs.ReadStream (fallback: FileReadStream)
//!    UNKNOWN           dummy Writable             dummy Readable (EOF)
//!    worker            WritableWorkerStdio        ReadableWorkerStdio (EOF)
//! ```
//!
//! Every stream class is constructed lazily on first use so `process.stdout.write` and
//! `require('node:tty')` never build unused classes or eagerly load `node:buffer`, `node:timers`,
//! `node:readline`, `ep9:colors`, or `ep9:uv`.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_os::{FdKind, TtyMode};
use ep9_vm::{
    Args, Cx, HostFn, HostForm, HostTable, HostTableFn, IntrinsicId, JsArray, JsFunction, JsKey,
    JsObject, JsResult, JsStr, Local, ObjectClass, PropAttrs, PropertyDescriptor,
};

use super::async_hooks::scope::{self, Held};
use super::buffer::check::old_kind;
use super::errors::{self, Code, validate};
use super::stdio::{self, WriteStatus};
use super::{get, shared, stream as stream_mod, uv};

const FILE_TTY: &str = "node:tty";
const FILE_NET: &str = "node:net";
const FILE_SYNC_WRITE: &str = "node:internal/fs/sync_write_stream";
const FILE_STDIO: &str = "node:internal/bootstrap/switches/is_main_thread";

const EPIPE: i32 = if cfg!(windows) { -4047 } else { -32 };
const EINVAL: i32 = if cfg!(windows) { -4071 } else { -22 };

// ---- TtyData record slots ------------------------------------------------------------------------

const D_KEEP: u64 = 0;
const D_PROCESS: u64 = 1;
const D_HANDLES: u64 = 2;
const D_LAST_TOKEN: u64 = 3;
// Symbols
const D_K_HANDLE: u64 = 4;
const D_K_OWNER: u64 = 5;
const D_K_TIMEOUT: u64 = 6;
const D_K_BYTES_READ: u64 = 7;
const D_K_BYTES_WRITTEN: u64 = 8;
// Private names (LibuvStreamWrap & WritableWorkerStdio)
const D_P_ID: u64 = 9;
const D_P_REFED: u64 = 10;
const D_P_WRITES: u64 = 11;
const D_P_QUEUE_SIZE: u64 = 12;
const D_P_SHUT: u64 = 13;
const D_P_WORKER_HANDLE: u64 = 14;
// Cached closures / objects (built lazily)
const D_NOOP: u64 = 15;
const D_ON_READABLE_END: u64 = 16;
const D_ON_STREAM_READ: u64 = 17;
const D_WRITE_AFTER_FIN: u64 = 18;
const D_SYNC_WRITE: u64 = 19;
const D_DUMMY_DESTROY: u64 = 20;
const D_EMIT_CLOSE_NT: u64 = 21;
// Lazy classes & modules
const D_FAST_WRITES: u64 = 22;
const D_WRAP_CLASS: u64 = 23;
const D_PIPE_CLASS: u64 = 24;
const D_TTY_CLASS: u64 = 25;
const D_SOCKET_CLASS: u64 = 26;
const D_READ_STREAM_CLASS: u64 = 27;
const D_WRITE_STREAM_CLASS: u64 = 28;
const D_SYNC_WRITE_CLASS: u64 = 29;
const D_FILE_READ_CLASS: u64 = 30;
const D_WORKER_WRITABLE_CLASS: u64 = 31;
const D_WORKER_READABLE_CLASS: u64 = 32;
const D_TTY_EXPORTS: u64 = 33;
const D_DUPLEX_CLASS: u64 = 34;
const D_DUPLEX_PROTO: u64 = 35;
const D_READABLE_CLASS: u64 = 36;
const D_WRITABLE_CLASS: u64 = 37;
const D_COLORS_MOD: u64 = 38;
const D_GET_COLOR_DEPTH: u64 = 39;
const D_HAS_COLORS: u64 = 40;
const D_SLOTS: usize = 41;

// ---- Record, property & HostTable helpers --------------------------------------------------------

#[inline(never)]
fn data_of<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsArray>> {
    cx.closure_data(args.callee())
        .as_array()
        .ok_or_else(|| cx.throw_type_error("ep9_rt: stdio data missing"))
}

#[inline]
fn slot<'s>(cx: &Cx<'s>, data: Local<'s, JsArray>, idx: u64) -> Local<'s> {
    cx.dense_element(data, idx).unwrap_or(Local::undefined())
}

#[inline(never)]
fn set_slot<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>, idx: u64, v: Local<'s>) -> JsResult<()> {
    if cx.set_dense_item(data, idx, v) {
        return Ok(());
    }
    cx.create_data_property_index_or_throw(data, idx, v)
}

#[inline(never)]
fn keep_of<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>) -> JsResult<Local<'s, JsObject>> {
    slot(cx, data, D_KEEP)
        .as_object()
        .ok_or_else(|| cx.throw_type_error("ep9_rt: stdio keep table missing"))
}

#[inline(never)]
fn key_slot<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>, idx: u64) -> JsResult<Local<'s, JsKey>> {
    let v = slot(cx, data, idx);
    if let Some(k) = cx.as_key(v) {
        return Ok(k);
    }
    cx.to_property_key(v)
}

#[inline(never)]
fn get_s<'s>(cx: &mut Cx<'s>, v: Local<'s>, k: &str) -> JsResult<Local<'s>> {
    cx.get_v(v, k)
}

#[inline(never)]
fn put_s<'s>(cx: &mut Cx<'s>, v: Local<'s>, k: &str, val: Local<'s>) -> JsResult<()> {
    cx.put(v, k, val)
}

#[inline(never)]
fn def_s<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, k: &str, val: Local<'s>) -> JsResult<()> {
    cx.create_data_property_or_throw(o, k, val)
}

#[inline(never)]
fn put_str<'s>(cx: &mut Cx<'s>, v: Local<'s>, k: &str, s: &str) -> JsResult<()> {
    let val = cx.new_string(s)?;
    cx.put(v, k, val)
}

#[inline(never)]
fn get_k<'s>(cx: &mut Cx<'s>, v: Local<'s>, k: Local<'s, JsKey>) -> JsResult<Local<'s>> {
    cx.get_v(v, k)
}

#[inline(never)]
fn put_k<'s>(cx: &mut Cx<'s>, v: Local<'s>, k: Local<'s, JsKey>, val: Local<'s>) -> JsResult<()> {
    cx.put(v, k, val)
}

#[inline(never)]
fn call_f<'s>(
    cx: &mut Cx<'s>,
    f: Local<'s>,
    this: Local<'s>,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    cx.call(f, this, args)
}

#[inline(never)]
fn call_m<'s>(cx: &mut Cx<'s>, o: Local<'s>, m: &str, args: &[Local<'s>]) -> JsResult<Local<'s>> {
    let f = cx.get_v(o, m)?;
    cx.call(f, o, args)
}

#[inline(never)]
fn truthy_s<'s>(cx: &mut Cx<'s>, v: Local<'s>, k: &str) -> JsResult<bool> {
    let val = cx.get_v(v, k)?;
    Ok(cx.to_boolean(val))
}

#[inline(never)]
fn new_str<'s>(cx: &mut Cx<'s>, s: &str) -> JsResult<Local<'s>> {
    Ok(cx.new_string(s)?.into())
}

#[inline(never)]
fn construct_new<'s>(cx: &mut Cx<'s>, ctor: Local<'s>, args: &[Local<'s>]) -> JsResult<Local<'s>> {
    cx.construct(ctor, args, ctor).map(Into::into)
}

#[inline(never)]
fn new_closure<'s>(
    cx: &mut Cx<'s>,
    f: HostFn,
    name: &'static str,
    len: u32,
    data: Local<'s>,
) -> Local<'s> {
    cx.new_builtin_closure(f, name, len, data).into()
}

#[inline(never)]
fn ctor_inst<'s>(cx: &mut Cx<'s>, nt: Local<'s>, name: &str) -> JsResult<Local<'s>> {
    let Some(nt_obj) = nt.as_object() else {
        return Err(cx.throw_type_error(&format!(
            "Class constructor {name} cannot be invoked without 'new'"
        )));
    };
    Ok(cx
        .ordinary_create_from_constructor(nt_obj, IntrinsicId::ObjectPrototype)?
        .into())
}

#[inline(never)]
fn ctor_inst_or_call<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    callee: Local<'s, JsFunction>,
    nt: Local<'s>,
    call_args: &[Local<'s>],
    name: &str,
) -> JsResult<(Local<'s>, bool)> {
    let inst = if nt.is_object() {
        ctor_inst(cx, nt, name)?
    } else {
        this
    };
    if !cx.instance_of(inst, callee)? {
        return Ok((construct_new(cx, callee.into(), call_args)?, true));
    }
    Ok((inst, false))
}

#[inline(never)]
fn priv_bool<'s>(cx: &Cx<'s>, v: Local<'s>, k: Local<'s, JsKey>) -> bool {
    cx.private_get(v, k).and_then(|x| x.as_bool()) == Some(true)
}

#[inline(never)]
fn priv_num<'s>(cx: &Cx<'s>, v: Local<'s>, k: Local<'s, JsKey>) -> f64 {
    cx.private_get(v, k)
        .and_then(|x| x.as_number())
        .unwrap_or(0.0)
}

#[inline(never)]
fn add_plain_method(t: &mut HostTable, key: &'static str, len: u32, attrs: PropAttrs, f: HostFn) {
    t.method(key, len, f).attrs(attrs);
}

#[inline(never)]
fn add_anon_ctor(t: &mut HostTable, key: &'static str, len: u32, f: HostFn) {
    t.method(key, len, f)
        .named("")
        .attrs(PropAttrs::ALL)
        .constructs();
}

#[inline(never)]
fn add_named_ctor(t: &mut HostTable, key: &'static str, name: &'static str, len: u32, f: HostFn) {
    t.method(key, len, f)
        .named(name)
        .attrs(PropAttrs::ALL)
        .constructs();
}

#[inline(never)]
fn add_getter(
    t: &mut HostTable,
    key: &'static str,
    name: &'static str,
    attrs: PropAttrs,
    f: HostFn,
) {
    t.getter(key, f).named(name).attrs(attrs);
}

#[inline(never)]
fn build_class<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    table: HostTableFn,
    parent: Option<Local<'s, JsFunction>>,
) -> JsResult<Local<'s, JsFunction>> {
    cx.new_host_class(table, data, parent)
}

#[inline(never)]
fn ensure_stream_subclass<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    idx: u64,
    parent_idx: u64,
    parent_name: &str,
    table: HostTableFn,
) -> JsResult<Local<'s, JsFunction>> {
    if let Some(cls) = slot(cx, data, idx).as_function() {
        return Ok(cls);
    }
    ensure_stream_classes(cx, data)?;
    let Some(parent) = slot(cx, data, parent_idx).as_function() else {
        return Err(cx.throw_type_error(&format!("ep9_rt: {parent_name} is not a function")));
    };
    let cls = build_class(cx, data, table, Some(parent))?;
    set_slot(cx, data, idx, cls.into())?;
    Ok(cls)
}

#[inline(never)]
fn is_ascii_eq<'s>(cx: &mut Cx<'s>, v: Local<'s>, want: &str) -> JsResult<bool> {
    let Some(s) = v.as_string() else {
        return Ok(false);
    };
    if cx.string_len(s) != want.len() {
        return Ok(false);
    }
    let flat = cx.flatten(s)?;
    Ok(match cx.json_units(flat) {
        JsStr::Latin1(u) => u == want.as_bytes(),
        JsStr::Utf16(u) => u.iter().copied().eq(want.bytes().map(u16::from)),
    })
}

#[inline(never)]
fn next_tick<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>, args: &[Local<'s>]) -> JsResult<()> {
    let proc = slot(cx, data, D_PROCESS);
    call_m(cx, proc, "nextTick", args)?;
    Ok(())
}

#[inline(never)]
fn ensure_stream_classes<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>) -> JsResult<()> {
    if !slot(cx, data, D_DUPLEX_CLASS).is_undefined() {
        return Ok(());
    }
    let k = keep_of(cx, data)?;
    let stream_mod = get(cx, k, "node:stream")?;
    let duplex = get_s(cx, stream_mod, "Duplex")?;
    let duplex_proto = get_s(cx, duplex, "prototype")?;
    let readable = get_s(cx, stream_mod, "Readable")?;
    let writable = get_s(cx, stream_mod, "Writable")?;
    let fw = crate::keep::mods_get(cx, k, stream_mod::FAST)?.unwrap_or(Local::undefined());
    set_slot(cx, data, D_DUPLEX_CLASS, duplex)?;
    set_slot(cx, data, D_DUPLEX_PROTO, duplex_proto)?;
    set_slot(cx, data, D_READABLE_CLASS, readable)?;
    set_slot(cx, data, D_WRITABLE_CLASS, writable)?;
    set_slot(cx, data, D_FAST_WRITES, fw)?;
    Ok(())
}

#[cold]
#[inline(never)]
fn ensure_colors<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>) -> JsResult<()> {
    let k = keep_of(cx, data)?;
    let colors = get(cx, k, stdio::COLORS)?;
    let get_depth = get_s(cx, colors, "getColorDepth")?;
    let has_colors = get_s(cx, colors, "hasColors")?;
    set_slot(cx, data, D_COLORS_MOD, colors)?;
    set_slot(cx, data, D_GET_COLOR_DEPTH, get_depth)?;
    set_slot(cx, data, D_HAS_COLORS, has_colors)?;
    Ok(())
}

#[inline(never)]
fn fast_writes_set<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    stream: Local<'s>,
    write_fn: Local<'s>,
) -> JsResult<()> {
    ensure_stream_classes(cx, data)?;
    let fw = slot(cx, data, D_FAST_WRITES);
    call_m(cx, fw, "set", &[stream, write_fn])?;
    Ok(())
}

#[inline(never)]
fn errno_err<'s>(cx: &mut Cx<'s>, errno: i32, syscall: &str) -> JsResult<Local<'s>> {
    let t = errors::throw_errno_exception(cx, errno, syscall);
    cx.catch_exception(t)
}

#[inline(never)]
fn uv_err<'s>(cx: &mut Cx<'s>, errno: i32, syscall: &str) -> JsResult<Local<'s>> {
    let t = errors::throw_uv_exception(cx, errno, syscall, None, None);
    cx.catch_exception(t)
}

#[inline(never)]
fn socket_closed_err<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let t = errors::throw_with(cx, Code::SocketClosed, &[]);
    cx.catch_exception(t)
}

#[inline(never)]
fn copy_own_enumerable<'s>(
    cx: &mut Cx<'s>,
    to: Local<'s, JsObject>,
    from: Local<'s>,
) -> JsResult<()> {
    let Some(from_obj) = from.as_object() else {
        return Ok(());
    };
    // Always use `CreateDataPropertyOrThrow` (matching object spread `{ ...from }`) so setters
    // on `Object.prototype` never run and own enumerable `'__proto__'` stays a data property.
    let keys = cx.own_property_keys(from_obj)?;
    let len = cx.array_length(keys).unwrap_or(0);
    for i in 0..len {
        cx.poll_interrupt()?;
        let key_v = cx.get_index(keys, i)?;
        let pk = cx.to_property_key(key_v)?;
        if let Some(d) = cx.get_own_property(from_obj, pk)?
            && d.enumerable == Some(true)
        {
            let v = get_k(cx, from_obj.into(), pk)?;
            cx.create_data_property_or_throw(to, pk, v)?;
        }
    }
    Ok(())
}

/// Converts a string chunk with non-UTF-8 encoding into a Buffer via `node:buffer`.
#[inline(never)]
fn bytes_of<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    chunk: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<Local<'s>> {
    if !chunk.is_string()
        || is_ascii_eq(cx, encoding, "utf8")?
        || is_ascii_eq(cx, encoding, "utf-8")?
    {
        return Ok(chunk);
    }
    let k = keep_of(cx, data)?;
    let buf_mod = get(cx, k, "node:buffer")?;
    let buf_ctor = get_s(cx, buf_mod, "Buffer")?;
    call_m(cx, buf_ctor, "from", &[chunk, encoding])
}

fn noop_fn<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

#[inline(never)]
fn noop_obj<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>) -> JsResult<Local<'s>> {
    get_or_make_closure(cx, data, D_NOOP, "noop", 0, noop_fn)
}

// ---- LibuvStreamWrap, Pipe, TTY ------------------------------------------------------------------

#[cold]
fn wrap_class_table(t: &mut HostTable) {
    t.file(FILE_TTY);
    t.class("LibuvStreamWrap", 1, wrap_ctor);
    let cfg = PropAttrs::CONFIGURABLE;
    let m = PropAttrs::METHOD;
    add_getter(
        t,
        "bytesWritten",
        "get bytesWritten",
        cfg,
        wrap_bytes_written,
    );
    add_getter(
        t,
        "writeQueueSize",
        "get writeQueueSize",
        cfg,
        wrap_write_queue_size,
    );
    add_plain_method(t, "readStart", 0, m, wrap_read_start);
    add_plain_method(t, "readStop", 0, m, wrap_read_stop);
    add_plain_method(t, "ref", 0, m, wrap_ref);
    add_plain_method(t, "unref", 0, m, wrap_unref);
    add_plain_method(t, "hasRef", 0, m, wrap_has_ref);
    add_plain_method(t, "setBlocking", 1, m, wrap_set_blocking);
    add_plain_method(t, "write", 2, m, wrap_write);
    add_plain_method(t, "shutdown", 1, m, wrap_shutdown);
    add_plain_method(t, "close", 1, m, wrap_close);
    add_plain_method(t, "getWindowSize", 1, m, wrap_get_window_size);
    add_plain_method(t, "setRawMode", 1, m, wrap_set_raw_mode);
    add_plain_method(t, "getAsyncId", 0, m, wrap_get_async_id);
}

#[cold]
fn pipe_class_table(t: &mut HostTable) {
    t.file(FILE_TTY);
    t.class("Pipe", 0, sub_wrap_ctor);
}

#[cold]
fn tty_handle_class_table(t: &mut HostTable) {
    t.file(FILE_TTY);
    t.class("TTY", 0, sub_wrap_ctor);
}

fn ensure_wrap_class<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsFunction>> {
    if let Some(cls) = slot(cx, data, D_WRAP_CLASS).as_function() {
        return Ok(cls);
    }
    let cls = build_class(cx, data, wrap_class_table, None)?;
    set_slot(cx, data, D_WRAP_CLASS, cls.into())?;
    Ok(cls)
}

fn ensure_pipe_class<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsFunction>> {
    if let Some(cls) = slot(cx, data, D_PIPE_CLASS).as_function() {
        return Ok(cls);
    }
    let base = ensure_wrap_class(cx, data)?;
    let cls = build_class(cx, data, pipe_class_table, Some(base))?;
    set_slot(cx, data, D_PIPE_CLASS, cls.into())?;
    Ok(cls)
}

fn ensure_tty_handle_class<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsFunction>> {
    if let Some(cls) = slot(cx, data, D_TTY_CLASS).as_function() {
        return Ok(cls);
    }
    let base = ensure_wrap_class(cx, data)?;
    let cls = build_class(cx, data, tty_handle_class_table, Some(base))?;
    set_slot(cx, data, D_TTY_CLASS, cls.into())?;
    Ok(cls)
}

fn sub_wrap_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(cx.throw_type_error("Class constructor cannot be invoked without 'new'"));
    }
    cx.construct_super(args.callee(), &[args.get(0)], nt)
        .map(Into::into)
}

fn wrap_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let inst = ctor_inst(cx, nt, "LibuvStreamWrap")?;
    let data = data_of(cx, &args)?;

    let fd_val = args.get(0);
    let fd = uv::int(fd_val);
    put_s(cx, inst, "fd", fd_val)?;
    put_s(cx, inst, "reading", Local::boolean(false))?;
    put_s(cx, inst, "onread", Local::null())?;
    put_s(cx, inst, "bytesRead", Local::int32(0))?;
    put_s(cx, inst, "isStreamBase", Local::boolean(true))?;

    let id = {
        let rt = shared(cx)?;
        stdio::open_stream(&rt, fd)
    };
    scope::hold(cx, Held::Stream(id), "PIPEWRAP", inst)?;
    let writes = cx.new_collection(Local::null(), ObjectClass::Map);
    let p_id = key_slot(cx, data, D_P_ID)?;
    let p_refed = key_slot(cx, data, D_P_REFED)?;
    let p_writes = key_slot(cx, data, D_P_WRITES)?;
    let p_qsize = key_slot(cx, data, D_P_QUEUE_SIZE)?;
    let p_shut = key_slot(cx, data, D_P_SHUT)?;

    let id_val = Local::number(f64::from(id));
    cx.private_define(inst, p_id, id_val);
    cx.private_define(inst, p_refed, Local::boolean(true));
    cx.private_define(inst, p_writes, writes);
    cx.private_define(inst, p_qsize, Local::number(0.0));
    cx.private_define(inst, p_shut, Local::boolean(false));

    let handles = slot(cx, data, D_HANDLES);
    cx.collection_set(handles, ObjectClass::Map, id_val, inst)?;
    Ok(inst)
}

#[inline(never)]
fn wrap_id<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>, this: Local<'s>) -> JsResult<u32> {
    let p_id = key_slot(cx, data, D_P_ID)?;
    let Some(v) = cx.private_get(this, p_id) else {
        return Err(cx.throw_type_error(
            "Cannot read private member #id from an object whose class did not declare it",
        ));
    };
    Ok(v.as_number().unwrap_or(0.0) as u32)
}

fn wrap_bytes_written<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let id = wrap_id(cx, data, this)?;
    let rt = shared(cx)?;
    Ok(Local::number(stdio::bytes_written_stream(&rt, id) as f64))
}

fn wrap_write_queue_size<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let p_qsize = key_slot(cx, data, D_P_QUEUE_SIZE)?;
    let Some(v) = cx.private_get(this, p_qsize) else {
        return Err(cx.throw_type_error(
            "Cannot read private member #writes from an object whose class did not declare it",
        ));
    };
    Ok(v)
}

fn wrap_read_start<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let id = wrap_id(cx, data, this)?;
    let rt = shared(cx)?;
    stdio::read_start_stream(&rt, id);
    Ok(Local::int32(0))
}

fn wrap_read_stop<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let id = wrap_id(cx, data, this)?;
    let rt = shared(cx)?;
    stdio::read_stop_stream(&rt, id);
    Ok(Local::int32(0))
}

fn wrap_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let id = wrap_id(cx, data, this)?;
    let p_refed = key_slot(cx, data, D_P_REFED)?;
    cx.private_set(this, p_refed, Local::boolean(true));
    let rt = shared(cx)?;
    stdio::set_ref_stream(&rt, id, true);
    Ok(Local::undefined())
}

fn wrap_unref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let id = wrap_id(cx, data, this)?;
    let p_refed = key_slot(cx, data, D_P_REFED)?;
    cx.private_set(this, p_refed, Local::boolean(false));
    let rt = shared(cx)?;
    stdio::set_ref_stream(&rt, id, false);
    Ok(Local::undefined())
}

fn wrap_has_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let id = wrap_id(cx, data, this)?;
    let p_refed = key_slot(cx, data, D_P_REFED)?;
    let refed = priv_bool(cx, this, p_refed);
    let handles = slot(cx, data, D_HANDLES);
    let alive =
        refed && cx.collection_has(handles, ObjectClass::Map, Local::number(f64::from(id)))?;
    Ok(Local::boolean(alive))
}

fn wrap_set_blocking<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let id = wrap_id(cx, data, this)?;
    let on = cx.to_boolean(args.get(0));
    let rt = shared(cx)?;
    stdio::set_blocking_stream(&rt, id, on);
    Ok(Local::int32(0))
}

#[inline(never)]
fn next_token<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>) -> JsResult<u32> {
    let cur = slot(cx, data, D_LAST_TOKEN).as_number().unwrap_or(0.0) as u32;
    let next = cur.wrapping_add(1);
    set_slot(cx, data, D_LAST_TOKEN, Local::number(f64::from(next)))?;
    Ok(next)
}

fn wrap_write<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let id = wrap_id(cx, data, this)?;
    let p_shut = key_slot(cx, data, D_P_SHUT)?;
    if priv_bool(cx, this, p_shut) && !cfg!(windows) {
        return Ok(Local::int32(EPIPE));
    }
    let token = next_token(cx, data)?;
    let chunk = args.get(0);
    let done = args.get(1);
    let status = {
        let rt = shared(cx)?;
        stdio::write_stream(cx, &rt, id, chunk, token)?
    };
    match status {
        WriteStatus::Done => Ok(Local::int32(0)),
        WriteStatus::Err(errno) => Ok(Local::int32(errno)),
        WriteStatus::Pending(byte_len) => {
            let p_writes = key_slot(cx, data, D_P_WRITES)?;
            let p_qsize = key_slot(cx, data, D_P_QUEUE_SIZE)?;
            let done = scope::bind(cx, "WRITEWRAP", done)?;
            if let Some(writes) = cx.private_get(this, p_writes) {
                let entry = cx.new_record(&[Local::number(byte_len as f64), done]);
                cx.collection_set(
                    writes,
                    ObjectClass::Map,
                    Local::number(f64::from(token)),
                    entry,
                )?;
            }
            let cur_q = priv_num(cx, this, p_qsize);
            cx.private_set(this, p_qsize, Local::number(cur_q + byte_len as f64));
            Ok(Local::undefined())
        }
    }
}

fn wrap_shutdown<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let id = wrap_id(cx, data, this)?;
    let p_shut = key_slot(cx, data, D_P_SHUT)?;
    cx.private_set(this, p_shut, Local::boolean(true));
    if !cfg!(windows) {
        let k_owner = key_slot(cx, data, D_K_OWNER)?;
        let owner = get_k(cx, this, k_owner)?;
        if !owner.is_undefined() {
            fast_writes_set(cx, data, owner, Local::undefined())?;
        }
    }
    let token = next_token(cx, data)?;
    let p_writes = key_slot(cx, data, D_P_WRITES)?;
    if let Some(writes) = cx.private_get(this, p_writes) {
        let done = scope::bind(cx, "SHUTDOWNWRAP", args.get(0))?;
        let entry = cx.new_record(&[Local::number(0.0), done]);
        cx.collection_set(
            writes,
            ObjectClass::Map,
            Local::number(f64::from(token)),
            entry,
        )?;
    }
    let rt = shared(cx)?;
    stdio::shutdown_stream(&rt, id, token);
    Ok(Local::int32(0))
}

fn close_cb_invoker<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let cb = slot(cx, st, 0);
    let this = slot(cx, st, 1);
    if cb.is_callable() {
        call_f(cx, cb, this, &[])?;
    }
    Ok(Local::undefined())
}

fn wrap_close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let id = wrap_id(cx, data, this)?;
    let handles = slot(cx, data, D_HANDLES);
    if !cx.collection_delete(handles, ObjectClass::Map, Local::number(f64::from(id)))? {
        return Ok(Local::undefined());
    }
    let p_writes = key_slot(cx, data, D_P_WRITES)?;
    if let Some(writes) = cx.private_get(this, p_writes) {
        let _ = cx.collection_clear(writes, ObjectClass::Map);
    }
    let p_qsize = key_slot(cx, data, D_P_QUEUE_SIZE)?;
    cx.private_set(this, p_qsize, Local::number(0.0));

    let k_owner = key_slot(cx, data, D_K_OWNER)?;
    let owner = get_k(cx, this, k_owner)?;
    if !owner.is_undefined() {
        fast_writes_set(cx, data, owner, Local::undefined())?;
    }
    {
        let rt = shared(cx)?;
        stdio::close_stream(&rt, id);
        scope::let_go(cx, Held::Stream(id));
    }
    let fd_v = get_s(cx, this, "fd")?;
    let fd = fd_v.as_number().unwrap_or(0.0);
    if fd > 2.0 {
        let close_res: JsResult<()> = (|| {
            let k = keep_of(cx, data)?;
            let fs_mod = get(cx, k, "node:fs")?;
            let close_sync = get_s(cx, fs_mod, "closeSync")?;
            let _ = call_f(cx, close_sync, fs_mod, &[fd_v])?;
            Ok(())
        })();
        if let Err(t) = close_res {
            let _ = cx.catch_exception(t)?;
        }
    }
    let cb = args.get(0);
    let st = cx.new_record(&[cb, this]);
    let imm_cb = new_closure(cx, close_cb_invoker, "", 0, st.into());
    call_internal_timer(cx, data, super::timers::set_immediate, &[imm_cb])?;
    Ok(Local::undefined())
}

/// Calls an internal `node:timers` host function using `keep::timers` directly, without loading
/// or reading the mutable `node:timers` export object (matching libuv handle close / timer
/// scheduling so user timer mocks cannot suppress socket `close` events).
#[cold]
#[inline(never)]
fn call_internal_timer<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    f: HostFn,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let k = keep_of(cx, data)?;
    let t_rec = crate::keep::timers(cx, k)?;
    let func = new_closure(cx, f, "", args.len() as u32, t_rec);
    call_f(cx, func, Local::undefined(), args)
}

fn wrap_get_window_size<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let fd = uv::int(get_s(cx, this, "fd")?);
    match ep9_os::window_size(fd) {
        Err(e) => Ok(Local::int32(uv::of(&e).1)),
        Ok((cols, rows)) => {
            let size = args.get(0);
            if let Some(o) = size.as_object() {
                cx.set_index(o, 0, Local::number(f64::from(cols)), true)?;
                cx.set_index(o, 1, Local::number(f64::from(rows)), true)?;
            } else {
                put_s(cx, size, "0", Local::number(f64::from(cols)))?;
                put_s(cx, size, "1", Local::number(f64::from(rows)))?;
            }
            Ok(Local::int32(0))
        }
    }
}

fn wrap_set_raw_mode<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let fd = uv::int(get_s(cx, this, "fd")?);
    let mode = match uv::int(args.get(0)) {
        0 => TtyMode::Normal,
        1 => TtyMode::Raw,
        _ => TtyMode::Io,
    };
    let rt = shared(cx)?;
    Ok(Local::int32(stdio::set_mode_stream(&rt, fd, mode)))
}

fn wrap_get_async_id<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::int32(-1))
}

/// Loop event dispatcher (`ep9:stdio.event(id, kind, value, data)`).
fn stdio_event<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let id_v = args.get(0);
    let kind = uv::int(args.get(1));
    let val = args.get(2);
    let payload = args.get(3);
    let handles = slot(cx, data, D_HANDLES);
    let Some(h) = cx.collection_get(handles, ObjectClass::Map, id_v)? else {
        return Ok(Local::undefined());
    };
    if kind == 3 {
        let p_writes = key_slot(cx, data, D_P_WRITES)?;
        let p_qsize = key_slot(cx, data, D_P_QUEUE_SIZE)?;
        if let Some(writes) = cx.private_get(h, p_writes) {
            let entry = cx.collection_get(writes, ObjectClass::Map, val)?;
            let _ = cx.collection_delete(writes, ObjectClass::Map, val);
            if let Some(arr) = entry.and_then(|e| e.as_array()) {
                let bytes = slot(cx, arr, 0).as_number().unwrap_or(0.0);
                let cur_q = priv_num(cx, h, p_qsize);
                cx.private_set(h, p_qsize, Local::number((cur_q - bytes).max(0.0)));
                let done = slot(cx, arr, 1);
                if done.is_callable() {
                    call_f(cx, done, Local::undefined(), &[payload])?;
                }
            }
        }
        return Ok(Local::undefined());
    }
    if kind == 0 {
        let cur = get_s(cx, h, "bytesRead")?.as_number().unwrap_or(0.0);
        let len = get_s(cx, payload, "length")?.as_number().unwrap_or(0.0);
        put_s(cx, h, "bytesRead", Local::number(cur + len))?;
    }
    let onread = get_s(cx, h, "onread")?;
    if onread.is_callable() {
        call_f(cx, onread, h, &[Local::int32(kind), val, payload])?;
    }
    Ok(Local::undefined())
}

// ---- net.Socket on a handle ----------------------------------------------------------------------

old_kind! {
    socket_connect_fn => socket_connect_steps;
    socket_reset_fn => socket_reset_steps;
    socket_unref_timer_fn => socket_unref_timer_steps;
    socket_set_timeout_fn => socket_set_timeout_steps;
    socket_on_timeout_fn => socket_on_timeout_steps;
    socket_set_no_delay_fn => socket_set_no_delay_steps;
    socket_set_keep_alive_fn => socket_set_keep_alive_steps;
    socket_final_fn => socket_final_steps;
    socket_address_fn => socket_address_steps;
    socket_getpeername_fn => socket_getpeername_steps;
    socket_getsockname_fn => socket_getsockname_steps;
    socket_read_fn => socket_read_steps;
    socket_end_fn => socket_end_steps;
    socket_destroy_soon_fn => socket_destroy_soon_steps;
    socket_destroy_fn => socket_destroy_steps;
    socket_writev_fn => socket_writev_steps;
    socket_write_fn => socket_write_steps;
    socket_ref_fn => socket_ref_steps;
    socket_unref_fn => socket_unref_steps;
}

#[cold]
fn socket_class_table(t: &mut HostTable) {
    t.file(FILE_NET);
    t.function_class("Socket", 1, socket_ctor);
    let non_enum = PropAttrs::NONE;
    let cfg_only = PropAttrs::CONFIGURABLE;
    let enum_only = PropAttrs {
        writable: false,
        enumerable: true,
        configurable: false,
    };

    add_named_ctor(t, "connect", "connect", 0, socket_connect_fn);
    add_named_ctor(t, "resetAndDestroy", "resetAndDestroy", 0, socket_reset_fn);
    add_named_ctor(t, "_unrefTimer", "_unrefTimer", 0, socket_unref_timer_fn);
    add_named_ctor(
        t,
        "setTimeout",
        "setStreamTimeout",
        2,
        socket_set_timeout_fn,
    );
    add_anon_ctor(t, "_onTimeout", 0, socket_on_timeout_fn);
    add_anon_ctor(t, "setNoDelay", 1, socket_set_no_delay_fn);
    add_anon_ctor(t, "setKeepAlive", 4, socket_set_keep_alive_fn);
    add_anon_ctor(t, "_final", 1, socket_final_fn);
    add_anon_ctor(t, "address", 0, socket_address_fn);
    add_anon_ctor(t, "_getpeername", 0, socket_getpeername_fn);
    add_anon_ctor(t, "_getsockname", 0, socket_getsockname_fn);
    add_getter(t, "_connecting", "get", non_enum, socket_get_connecting);
    add_getter(t, "pending", "get", cfg_only, socket_get_pending);
    add_getter(t, "readyState", "get", non_enum, socket_get_ready_state);
    add_getter(t, "bufferSize", "get", non_enum, socket_get_buffer_size);
    add_getter(
        t,
        "bytesRead",
        "bytesRead",
        enum_only,
        socket_get_bytes_read,
    );
    add_getter(
        t,
        "remoteAddress",
        "remoteAddress",
        enum_only,
        socket_get_remote_address,
    );
    add_getter(
        t,
        "remoteFamily",
        "remoteFamily",
        enum_only,
        socket_get_remote_family,
    );
    add_getter(
        t,
        "remotePort",
        "remotePort",
        enum_only,
        socket_get_remote_port,
    );
    add_getter(
        t,
        "localAddress",
        "localAddress",
        enum_only,
        socket_get_local_address,
    );
    add_getter(
        t,
        "localPort",
        "localPort",
        enum_only,
        socket_get_local_port,
    );
    add_getter(
        t,
        "localFamily",
        "localFamily",
        enum_only,
        socket_get_local_family,
    );
    add_getter(
        t,
        "_bytesDispatched",
        "_bytesDispatched",
        enum_only,
        socket_get_bytes_dispatched,
    );
    add_getter(
        t,
        "bytesWritten",
        "bytesWritten",
        enum_only,
        socket_get_bytes_written,
    );
    add_anon_ctor(t, "_read", 1, socket_read_fn);
    add_anon_ctor(t, "end", 3, socket_end_fn);
    add_anon_ctor(t, "destroySoon", 0, socket_destroy_soon_fn);
    add_anon_ctor(t, "_destroy", 2, socket_destroy_fn);
    add_anon_ctor(t, "_writev", 2, socket_writev_fn);
    add_anon_ctor(t, "_write", 3, socket_write_fn);
    add_anon_ctor(t, "ref", 0, socket_ref_fn);
    add_anon_ctor(t, "unref", 0, socket_unref_fn);
}

fn ensure_socket_class<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsFunction>> {
    if let Some(cls) = slot(cx, data, D_SOCKET_CLASS).as_function() {
        return Ok(cls);
    }
    ensure_stream_classes(cx, data)?;
    let Some(duplex) = slot(cx, data, D_DUPLEX_CLASS).as_function() else {
        return Err(cx.throw_type_error("ep9_rt: Duplex is not a function"));
    };
    let cls = build_class(cx, data, socket_class_table, Some(duplex))?;
    if let Some(proto) = get_s(cx, cls.into(), "prototype")?.as_object() {
        let get_h = new_closure(cx, socket_get_handle, "get", 0, data.into());
        let set_h = new_closure(cx, socket_set_handle, "set", 1, data.into());
        let desc = PropertyDescriptor {
            value: None,
            get: Some(get_h),
            set: Some(set_h),
            writable: None,
            enumerable: Some(false),
            configurable: Some(false),
        };
        cx.define_property_or_throw(proto, "_handle", desc)?;
    }
    set_slot(cx, data, D_SOCKET_CLASS, cls.into())?;
    Ok(cls)
}

fn socket_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let callee = args.callee();
    let opts_arg = args.get(0);

    let (inst, early) = ctor_inst_or_call(cx, this, callee, nt, &[opts_arg], "Socket")?;
    if early {
        return Ok(inst);
    }

    let k_handle = key_slot(cx, data, D_K_HANDLE)?;
    let k_timeout = key_slot(cx, data, D_K_TIMEOUT)?;
    put_s(cx, inst, "connecting", Local::boolean(false))?;
    put_s(cx, inst, "_hadError", Local::boolean(false))?;
    put_k(cx, inst, k_handle, Local::null())?;
    put_s(cx, inst, "_parent", Local::null())?;
    put_s(cx, inst, "_host", Local::null())?;
    put_k(cx, inst, k_timeout, Local::null())?;
    put_s(cx, inst, "_closeAfterHandlingError", Local::boolean(false))?;

    let opts = cx.new_object();
    if opts_arg.is_number() {
        def_s(cx, opts, "fd", opts_arg)?;
    } else {
        copy_own_enumerable(cx, opts, opts_arg)?;
    }
    let opts_v: Local<'s> = opts.into();
    let handle_opt = get_s(cx, opts_v, "handle")?;
    let fd_opt = get_s(cx, opts_v, "fd")?;
    if handle_opt.is_undefined() && fd_opt.is_undefined() {
        return Err(errors::throw_not_built(
            cx,
            "new net.Socket() without a handle",
        ));
    }
    let allow_half = truthy_s(cx, opts_v, "allowHalfOpen")?;
    put_s(cx, opts_v, "allowHalfOpen", Local::boolean(allow_half))?;
    put_s(cx, opts_v, "emitClose", Local::boolean(false))?;
    put_s(cx, opts_v, "autoDestroy", Local::boolean(true))?;
    put_s(cx, opts_v, "decodeStrings", Local::boolean(false))?;

    let duplex = slot(cx, data, D_DUPLEX_CLASS);
    call_f(cx, duplex, inst, &[opts_v])?;

    let fd = get_s(cx, opts_v, "fd")?;
    let handle = if !handle_opt.is_undefined_or_null() {
        handle_opt
    } else {
        let pipe = ensure_pipe_class(cx, data)?;
        construct_new(cx, pipe.into(), &[fd])?
    };
    put_s(cx, inst, "_handle", handle)?;

    if cfg!(windows) && matches!(fd.as_number(), Some(1.0 | 2.0)) {
        let h = get_s(cx, inst, "_handle")?;
        call_m(cx, h, "setBlocking", &[Local::boolean(true)])?;
        put_s(cx, inst, "_writev", Local::null())?;
        let sw = get_or_make_closure(cx, data, D_SYNC_WRITE, "syncWrite", 3, sync_write_fn)?;
        put_s(cx, inst, "_write", sw)?;
    }

    let on_end = get_or_make_closure(
        cx,
        data,
        D_ON_READABLE_END,
        "onReadableStreamEnd",
        0,
        on_readable_stream_end,
    )?;
    let end_ev = new_str(cx, "end")?;
    call_m(cx, inst, "on", &[end_ev, on_end])?;

    put_s(cx, inst, "_sockname", Local::null())?;
    let cur_h = get_s(cx, inst, "_handle")?;
    let k_owner = key_slot(cx, data, D_K_OWNER)?;
    put_k(cx, cur_h, k_owner, inst)?;
    let on_read = get_or_make_closure(
        cx,
        data,
        D_ON_STREAM_READ,
        "onStreamRead",
        3,
        on_stream_read,
    )?;
    put_s(cx, cur_h, "onread", on_read)?;

    put_s(cx, inst, "_pendingData", Local::null())?;
    put_str(cx, inst, "_pendingEncoding", "")?;

    let readable_opt = get_s(cx, opts_v, "readable")?;
    let manual_start = get_s(cx, opts_v, "manualStart")?;
    if readable_opt.as_bool() != Some(false) && !cx.to_boolean(manual_start) {
        call_m(cx, inst, "read", &[Local::int32(0)])?;
    }

    put_s(cx, inst, "server", Local::null())?;
    put_s(cx, inst, "_server", Local::null())?;
    let k_br = key_slot(cx, data, D_K_BYTES_READ)?;
    let k_bw = key_slot(cx, data, D_K_BYTES_WRITTEN)?;
    put_k(cx, inst, k_br, Local::int32(0))?;
    put_k(cx, inst, k_bw, Local::int32(0))?;

    Ok(if nt.is_undefined() {
        Local::undefined()
    } else {
        inst
    })
}

#[inline(never)]
fn get_or_make_closure<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    idx: u64,
    name: &'static str,
    len: u32,
    f: HostFn,
) -> JsResult<Local<'s>> {
    let cur = slot(cx, data, idx);
    if !cur.is_undefined() {
        return Ok(cur);
    }
    let made = new_closure(cx, f, name, len, data.into());
    set_slot(cx, data, idx, made)?;
    Ok(made)
}

fn socket_get_handle<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let k_handle = key_slot(cx, data, D_K_HANDLE)?;
    get_k(cx, this, k_handle)
}

fn socket_set_handle<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let k_handle = key_slot(cx, data, D_K_HANDLE)?;
    put_k(cx, this, k_handle, args.get(0))?;
    Ok(Local::undefined())
}

fn socket_connect_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    Err(errors::throw_not_built(cx, "net.Socket.prototype.connect"))
}

fn socket_reset_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    Err(errors::throw_not_built(
        cx,
        "net.Socket.prototype.resetAndDestroy",
    ))
}

fn timeout_fire<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let sock = cx.closure_data(args.callee());
    call_m(cx, sock, "_onTimeout", &[])
}

#[inline(never)]
fn clear_socket_timeout<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    socket: Local<'s>,
) -> JsResult<()> {
    let k_timeout = key_slot(cx, data, D_K_TIMEOUT)?;
    let cur = get_k(cx, socket, k_timeout)?;
    if cur.is_undefined_or_null() {
        return Ok(());
    }
    let id = get_s(cx, cur, "id")?;
    call_internal_timer(cx, data, super::timers::clear_timeout, &[id])?;
    Ok(())
}

#[inline(never)]
fn start_timeout<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    socket: Local<'s>,
    msecs: f64,
) -> JsResult<()> {
    clear_socket_timeout(cx, data, socket)?;
    let cb = new_closure(cx, timeout_fire, "", 0, socket);
    let timer = call_internal_timer(
        cx,
        data,
        super::timers::set_timeout,
        &[cb, Local::number(msecs)],
    )?;
    let id = call_m(cx, timer, "unref", &[])?;
    let rec = cx.new_object();
    def_s(cx, rec, "id", id)?;
    def_s(cx, rec, "msecs", Local::number(msecs))?;
    let k_timeout = key_slot(cx, data, D_K_TIMEOUT)?;
    put_k(cx, socket, k_timeout, rec.into())?;
    Ok(())
}

fn socket_unref_timer_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let k_timeout = key_slot(cx, data, D_K_TIMEOUT)?;
    let mut s = this;
    while !s.is_undefined_or_null() {
        cx.poll_interrupt()?;
        let t = get_k(cx, s, k_timeout)?;
        if cx.to_boolean(t) {
            let msecs = get_s(cx, t, "msecs")?.as_number().unwrap_or(0.0);
            start_timeout(cx, data, s, msecs)?;
        }
        s = get_s(cx, s, "_parent")?;
    }
    Ok(Local::undefined())
}

fn socket_set_timeout_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    if truthy_s(cx, this, "destroyed")? {
        return Ok(this);
    }
    if truthy_s(cx, this, "_isStdio")? {
        fast_writes_set(cx, data, this, Local::undefined())?;
    }
    let msecs_v = args.get(0);
    let cb = args.get(1);
    put_s(cx, this, "timeout", msecs_v)?;
    let msecs = validate::number(cx, msecs_v, "msecs".into(), None, None)?;
    if msecs < 0.0 || !msecs.is_finite() {
        return Err(errors::out_of_range(
            cx,
            &"msecs".into(),
            "a non-negative finite number",
            msecs_v,
        ));
    }
    if !cb.is_undefined() {
        validate::function(cx, cb, "callback".into())?;
    }
    clear_socket_timeout(cx, data, this)?;
    let timeout_ev = new_str(cx, "timeout")?;
    if msecs == 0.0 {
        let k_timeout = key_slot(cx, data, D_K_TIMEOUT)?;
        put_k(cx, this, k_timeout, Local::null())?;
        if !cb.is_undefined() {
            call_m(cx, this, "removeListener", &[timeout_ev, cb])?;
        }
    } else {
        start_timeout(cx, data, this, msecs.min(2_147_483_647.0))?;
        if !cb.is_undefined() {
            call_m(cx, this, "once", &[timeout_ev, cb])?;
        }
    }
    Ok(this)
}

fn socket_on_timeout_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let ev = new_str(cx, "timeout")?;
    call_m(cx, this, "emit", &[ev])?;
    Ok(Local::undefined())
}

fn socket_set_no_delay_steps<'s>(
    _cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(this)
}

fn socket_set_keep_alive_steps<'s>(
    _cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(this)
}

fn call_cb_no_args<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let cb = cx.closure_data(args.callee());
    call_f(cx, cb, Local::undefined(), &[])
}

fn socket_final_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let cb = args.get(0);
    let handle = get_s(cx, this, "_handle")?;
    if !cx.to_boolean(handle) {
        return call_f(cx, cb, Local::undefined(), &[]);
    }
    let done = new_closure(cx, call_cb_no_args, "", 0, cb);
    call_m(cx, handle, "shutdown", &[done])?;
    Ok(Local::undefined())
}

fn write_after_fin<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let chunk = args.get(0);
    let encoding = args.get(1);
    let mut cb = args.get(2);
    if !truthy_s(cx, this, "writableEnded")? {
        let d_proto = slot(cx, data, D_DUPLEX_PROTO);
        let write = get_s(cx, d_proto, "write")?;
        return call_f(cx, write, this, &[chunk, encoding, cb]);
    }
    if encoding.is_callable() {
        cb = encoding;
    }
    let er_t = cx.throw_error(
        ep9_vm::ErrorKind::Error,
        "This socket has been ended by the other party",
    );
    let er = cx.catch_exception(er_t)?;
    put_str(cx, er, "code", "EPIPE")?;
    if cb.is_callable() {
        next_tick(cx, data, &[cb, er])?;
    }
    call_m(cx, this, "destroy", &[er])?;
    Ok(Local::boolean(false))
}

fn socket_address_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    call_m(cx, this, "_getsockname", &[])
}

fn socket_getpeername_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let p = get_s(cx, this, "_peername")?;
    Ok(if cx.to_boolean(p) {
        p
    } else {
        cx.new_object().into()
    })
}

fn socket_getsockname_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.new_object().into())
}

fn socket_get_connecting<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    get_s(cx, this, "connecting")
}

fn socket_get_pending<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = get_s(cx, this, "_handle")?;
    if !cx.to_boolean(h) {
        return Ok(Local::boolean(true));
    }
    get_s(cx, this, "connecting")
}

fn socket_get_ready_state<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = if truthy_s(cx, this, "connecting")? {
        "opening"
    } else {
        let r = truthy_s(cx, this, "readable")?;
        let w = truthy_s(cx, this, "writable")?;
        match (r, w) {
            (true, true) => "open",
            (true, false) => "readOnly",
            (false, true) => "writeOnly",
            (false, false) => "closed",
        }
    };
    new_str(cx, state)
}

fn socket_get_buffer_size<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let h = get_s(cx, this, "_handle")?;
    if cx.to_boolean(h) {
        return get_s(cx, this, "writableLength");
    }
    Ok(Local::undefined())
}

fn socket_get_bytes_read<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let h = get_s(cx, this, "_handle")?;
    if cx.to_boolean(h) {
        return get_s(cx, h, "bytesRead");
    }
    let k_br = key_slot(cx, data, D_K_BYTES_READ)?;
    get_k(cx, this, k_br)
}

#[inline(never)]
fn socket_name_field<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    method: &str,
    field: &str,
) -> JsResult<Local<'s>> {
    let obj = call_m(cx, this, method, &[])?;
    get_s(cx, obj, field)
}

fn socket_get_remote_address<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    socket_name_field(cx, this, "_getpeername", "address")
}

fn socket_get_remote_family<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    socket_name_field(cx, this, "_getpeername", "family")
}

fn socket_get_remote_port<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    socket_name_field(cx, this, "_getpeername", "port")
}

fn socket_get_local_address<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    socket_name_field(cx, this, "_getsockname", "address")
}

fn socket_get_local_port<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    socket_name_field(cx, this, "_getsockname", "port")
}

fn socket_get_local_family<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    socket_name_field(cx, this, "_getsockname", "family")
}

fn socket_get_bytes_dispatched<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let h = get_s(cx, this, "_handle")?;
    if cx.to_boolean(h) {
        return get_s(cx, h, "bytesWritten");
    }
    let k_bw = key_slot(cx, data, D_K_BYTES_WRITTEN)?;
    get_k(cx, this, k_bw)
}

#[inline(never)]
fn add_js_vals<'s>(cx: &mut Cx<'s>, a: Local<'s>, b: Local<'s>) -> JsResult<Local<'s>> {
    if let (Some(an), Some(bn)) = (a.as_number(), b.as_number()) {
        return Ok(Local::number(an + bn));
    }
    let lp = cx.to_primitive(a, ep9_vm::ToPrimitiveHint::Default)?;
    let rp = cx.to_primitive(b, ep9_vm::ToPrimitiveHint::Default)?;
    if lp.is_string() || rp.is_string() {
        let ls = cx.to_string(lp)?;
        let rs = cx.to_string(rp)?;
        let lf = cx.flatten(ls)?;
        let rf = cx.flatten(rs)?;
        let l_len = cx.string_len(ls);
        let r_len = cx.string_len(rs);
        let Some(total) = l_len.checked_add(r_len) else {
            return Err(cx.throw_range_error("Invalid string length"));
        };
        let mut units = Vec::new();
        if units.try_reserve_exact(total).is_err() {
            return Err(cx.throw_range_error("Invalid string length"));
        }
        cx.push_code_units(lf, 0, l_len, &mut units);
        cx.push_code_units(rf, 0, r_len, &mut units);
        return Ok(cx.new_string_utf16(&units)?.into());
    }
    let ln = cx.to_numeric(lp)?;
    let rn = cx.to_numeric(rp)?;
    let lb = cx.is_bigint(ln);
    let rb = cx.is_bigint(rn);
    if lb != rb {
        return Err(
            cx.throw_type_error("Cannot mix BigInt and other types, use explicit conversions")
        );
    }
    if lb {
        if let (Some(x), Some(y)) = (cx.bigint_to_i128(ln), cx.bigint_to_i128(rn))
            && let Some(sum) = x.checked_add(y)
        {
            return cx.bigint_from_i128(sum);
        }
        return Err(cx.throw_range_error("Maximum BigInt size exceeded"));
    }
    Ok(Local::number(
        ln.as_number().unwrap_or(f64::NAN) + rn.as_number().unwrap_or(f64::NAN),
    ))
}

fn socket_get_bytes_written<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let mut bytes = get_s(cx, this, "_bytesDispatched")?;
    let wb = get_s(cx, this, "writableBuffer")?;
    if !cx.to_boolean(wb) {
        return Ok(Local::undefined());
    }
    let mut iter = cx.get_iterator(wb)?;
    while let Some(el) = cx.iterator_step_value(&mut iter)? {
        cx.poll_interrupt()?;
        let chunk = get_s(cx, el, "chunk")?;
        let delta = if chunk.is_string() {
            let enc = get_s(cx, el, "encoding")?;
            let k = keep_of(cx, data)?;
            let buf_mod = get(cx, k, "node:buffer")?;
            let buf_ctor = get_s(cx, buf_mod, "Buffer")?;
            call_m(cx, buf_ctor, "byteLength", &[chunk, enc])?
        } else {
            get_s(cx, chunk, "length")?
        };
        bytes = add_js_vals(cx, bytes, delta)?;
    }
    Ok(bytes)
}

fn socket_read_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    let h = get_s(cx, this, "_handle")?;
    if cx.to_boolean(h) && !truthy_s(cx, h, "reading")? {
        put_s(cx, h, "reading", Local::boolean(true))?;
        call_m(cx, h, "readStart", &[])?;
    }
    Ok(Local::undefined())
}

fn socket_end_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let d_proto = slot(cx, data, D_DUPLEX_PROTO);
    let end = get_s(cx, d_proto, "end")?;
    call_f(cx, end, this, &[args.get(0), args.get(1), args.get(2)])?;
    Ok(this)
}

fn on_readable_stream_end<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    if !truthy_s(cx, this, "allowHalfOpen")? {
        let waf = get_or_make_closure(
            cx,
            data,
            D_WRITE_AFTER_FIN,
            "writeAfterFIN",
            3,
            write_after_fin,
        )?;
        put_s(cx, this, "write", waf)?;
    }
    Ok(Local::undefined())
}

fn socket_destroy_soon_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    if truthy_s(cx, this, "writable")? {
        call_m(cx, this, "end", &[])?;
    }
    if truthy_s(cx, this, "writableFinished")? {
        call_m(cx, this, "destroy", &[])?;
    } else {
        let once = get_s(cx, this, "once")?;
        let destroy = get_s(cx, this, "destroy")?;
        let fin = new_str(cx, "finish")?;
        call_f(cx, once, this, &[fin, destroy])?;
    }
    Ok(Local::undefined())
}

fn emit_close_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let self_v = args.get(0);
    let ev = new_str(cx, "close")?;
    call_m(cx, self_v, "emit", &[ev, Local::boolean(false)])?;
    Ok(Local::undefined())
}

fn on_handle_close_emit<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let sock = slot(cx, st, 0);
    let is_exc = slot(cx, st, 1);
    let ev = new_str(cx, "close")?;
    call_m(cx, sock, "emit", &[ev, is_exc])?;
    Ok(Local::undefined())
}

fn socket_destroy_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let exception = args.get(0);
    let cb = args.get(1);
    put_s(cx, this, "connecting", Local::boolean(false))?;
    let mut s = this;
    while !s.is_undefined_or_null() {
        cx.poll_interrupt()?;
        clear_socket_timeout(cx, data, s)?;
        s = get_s(cx, s, "_parent")?;
    }
    let handle = get_s(cx, this, "_handle")?;
    if cx.to_boolean(handle) {
        let is_exc = cx.to_boolean(exception);
        let br = get_s(cx, handle, "bytesRead")?;
        let bw = get_s(cx, handle, "bytesWritten")?;
        let k_br = key_slot(cx, data, D_K_BYTES_READ)?;
        let k_bw = key_slot(cx, data, D_K_BYTES_WRITTEN)?;
        put_k(cx, this, k_br, br)?;
        put_k(cx, this, k_bw, bw)?;

        let st = cx.new_record(&[this, Local::boolean(is_exc)]);
        let on_close = new_closure(cx, on_handle_close_emit, "", 0, st.into());
        call_m(cx, handle, "close", &[on_close])?;

        let noop = noop_obj(cx, data)?;
        put_s(cx, handle, "onread", noop)?;
        put_s(cx, this, "_handle", Local::null())?;
        put_s(cx, this, "_sockname", Local::null())?;
        call_f(cx, cb, Local::undefined(), &[exception])?;
    } else {
        call_f(cx, cb, Local::undefined(), &[exception])?;
        let nt_fn =
            get_or_make_closure(cx, data, D_EMIT_CLOSE_NT, "emitCloseNT", 1, emit_close_nt)?;
        next_tick(cx, data, &[nt_fn, this])?;
    }
    Ok(Local::undefined())
}

fn on_dispatch_done<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let sock = slot(cx, st, 0);
    let cb = slot(cx, st, 1);
    let err_v = args.get(0);
    if cx.to_boolean(err_v) {
        let e = errno_err(cx, uv::int(err_v), "write")?;
        return call_f(cx, cb, Local::undefined(), &[e]);
    }
    if truthy_s(cx, sock, "destroyed")? {
        return call_f(cx, cb, Local::undefined(), &[Local::null()]);
    }
    call_m(cx, sock, "_unrefTimer", &[])?;
    call_f(cx, cb, Local::undefined(), &[Local::null()])
}

#[inline(never)]
fn dispatch_write<'s>(
    cx: &mut Cx<'s>,
    socket: Local<'s>,
    payload: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    let handle = get_s(cx, socket, "_handle")?;
    if !cx.to_boolean(handle) {
        let e = socket_closed_err(cx)?;
        call_f(cx, cb, Local::undefined(), &[e])?;
        return Ok(());
    }
    call_m(cx, socket, "_unrefTimer", &[])?;
    // Re-read `_handle` after the replaceable `_unrefTimer` hook in case it closed or swapped it.
    let handle = get_s(cx, socket, "_handle")?;
    if !cx.to_boolean(handle) {
        let e = socket_closed_err(cx)?;
        call_f(cx, cb, Local::undefined(), &[e])?;
        return Ok(());
    }
    let st = cx.new_record(&[socket, cb]);
    let done = new_closure(cx, on_dispatch_done, "", 1, st.into());
    let r = call_m(cx, handle, "write", &[payload, done])?;
    if r.is_undefined() {
        return Ok(());
    }
    let code = uv::int(r);
    if code != 0 {
        let e = errno_err(cx, code, "write")?;
        call_f(cx, cb, Local::undefined(), &[e])?;
    } else {
        call_f(cx, cb, Local::undefined(), &[])?;
    }
    Ok(())
}

fn socket_writev_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let chunks_v = args.get(0);
    let cb = args.get(1);
    let handle = get_s(cx, this, "_handle")?;
    let large_batch = if cx.to_boolean(handle) {
        let wlen_v = get_s(cx, this, "writableLength")?;
        let wlen = cx.to_number(wlen_v)?;
        let len_v = get_s(cx, chunks_v, "length")?;
        let len_n = cx.to_number(len_v)?;
        wlen > len_n * 4096.0
    } else {
        false
    };
    let Some(chunks) = chunks_v.as_object() else {
        return Err(cx.throw_type_error("chunks must be an array-like object"));
    };
    let len_v = get_s(cx, chunks.into(), "length")?;
    let len = cx.to_uint32(len_v)? as u64;
    if len == 0 {
        let k = keep_of(cx, data)?;
        let buf_mod = get(cx, k, "node:buffer")?;
        let buf_ctor = get_s(cx, buf_mod, "Buffer")?;
        let empty = cx.new_array();
        let all = call_m(cx, buf_ctor, "concat", &[empty.into()])?;
        dispatch_write(cx, this, all, cb)?;
        return Ok(Local::undefined());
    }

    if large_batch {
        let last = len - 1;
        let noop = noop_obj(cx, data)?;
        for i in 0..last {
            cx.poll_interrupt()?;
            let el = cx.get_index(chunks, i)?;
            let ch = get_s(cx, el, "chunk")?;
            let enc = get_s(cx, el, "encoding")?;
            let b = bytes_of(cx, data, ch, enc)?;
            // Re-read `_handle` and its `write` method on each chunk in case an earlier write
            // swapped or closed `_handle`.
            let h = get_s(cx, this, "_handle")?;
            if !cx.to_boolean(h) {
                let e = socket_closed_err(cx)?;
                call_f(cx, cb, Local::undefined(), &[e])?;
                return Ok(Local::undefined());
            }
            call_m(cx, h, "write", &[b, noop])?;
        }
        let last_el = cx.get_index(chunks, last)?;
        let ch = get_s(cx, last_el, "chunk")?;
        let enc = get_s(cx, last_el, "encoding")?;
        let b = bytes_of(cx, data, ch, enc)?;
        dispatch_write(cx, this, b, cb)?;
        return Ok(Local::undefined());
    }

    let k = keep_of(cx, data)?;
    let buf_mod = get(cx, k, "node:buffer")?;
    let buf_ctor = get_s(cx, buf_mod, "Buffer")?;
    let from = get_s(cx, buf_ctor, "from")?;
    let concat = get_s(cx, buf_ctor, "concat")?;
    let list = cx.new_array();
    for i in 0..len {
        cx.poll_interrupt()?;
        let el = cx.get_index(chunks, i)?;
        let ch = get_s(cx, el, "chunk")?;
        let part = if ch.is_string() {
            let enc = get_s(cx, el, "encoding")?;
            call_f(cx, from, buf_ctor, &[ch, enc])?
        } else {
            ch
        };
        cx.create_data_property_index_or_throw(list, i, part)?;
    }
    let all = call_f(cx, concat, buf_ctor, &[list.into()])?;
    dispatch_write(cx, this, all, cb)?;
    Ok(Local::undefined())
}

fn socket_write_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let b = bytes_of(cx, data, args.get(0), args.get(1))?;
    dispatch_write(cx, this, b, args.get(2))?;
    Ok(Local::undefined())
}

fn sync_write_fn<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let b = bytes_of(cx, data, args.get(0), args.get(1))?;
    let cb = args.get(2);
    let handle = get_s(cx, this, "_handle")?;
    let noop = noop_obj(cx, data)?;
    let r = call_m(cx, handle, "write", &[b, noop])?;
    let code = uv::int(r);
    if code < 0 {
        let e = uv_err(cx, code, "write")?;
        return call_f(cx, cb, Local::undefined(), &[e]);
    }
    call_f(cx, cb, Local::undefined(), &[])
}

fn socket_ref_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    let h = get_s(cx, this, "_handle")?;
    if !h.is_undefined_or_null() {
        call_m(cx, h, "ref", &[])?;
    }
    Ok(this)
}

fn socket_unref_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let h = get_s(cx, this, "_handle")?;
    if !h.is_undefined_or_null() {
        call_m(cx, h, "unref", &[])?;
    }
    Ok(this)
}

fn on_stream_read<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let kind = uv::int(args.get(0));
    let value = args.get(1);
    let chunk = args.get(2);

    let k_owner = key_slot(cx, data, D_K_OWNER)?;
    let socket = get_k(cx, this, k_owner)?;
    call_m(cx, socket, "_unrefTimer", &[])?;

    if kind == 0 {
        if truthy_s(cx, socket, "destroyed")? {
            return Ok(Local::undefined());
        }
        let more = call_m(cx, socket, "push", &[chunk])?;
        if !cx.to_boolean(more) {
            put_s(cx, this, "reading", Local::boolean(false))?;
            if !truthy_s(cx, socket, "destroyed")? {
                call_m(cx, this, "readStop", &[])?;
            }
        }
        return Ok(Local::undefined());
    }
    if kind == 2 {
        let e = errno_err(cx, uv::int(value), "read")?;
        call_m(cx, socket, "destroy", &[e])?;
        return Ok(Local::undefined());
    }
    let rstate = get_s(cx, socket, "_readableState")?;
    if !truthy_s(cx, rstate, "endEmitted")? {
        call_m(cx, socket, "push", &[Local::null()])?;
        call_m(cx, socket, "read", &[Local::int32(0)])?;
    }
    Ok(Local::undefined())
}

// ---- node:tty (isatty, ReadStream, WriteStream) --------------------------------------------------

#[inline(always)]
fn is_tty_fd(fd: i32) -> bool {
    if fd < 0 {
        return false;
    }
    #[cfg(unix)]
    {
        use std::io::IsTerminal;
        match fd {
            0 => std::io::stdin().is_terminal(),
            1 => std::io::stdout().is_terminal(),
            2 => std::io::stderr().is_terminal(),
            _ => ep9_os::fd_kind(fd) == FdKind::Tty,
        }
    }
    #[cfg(not(unix))]
    {
        ep9_os::fd_kind(fd) == FdKind::Tty
    }
}

/// Zero-frame T0 fast path for `tty.isatty(fd)`.
struct ShortIsatty;

impl HostForm for ShortIsatty {
    #[inline(always)]
    fn answer<'s>(
        _cx: &mut Cx<'s>,
        _this: Local<'s>,
        fd_val: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        if let Some(fd) = fd_val.as_int32() {
            return Some(Local::boolean(is_tty_fd(fd)));
        }
        if !fd_val.is_number() {
            return Some(Local::boolean(false));
        }
        None
    }
}

old_kind! {
    tty_isatty_fn => tty_isatty_steps;
    read_stream_set_raw_mode_fn => read_stream_set_raw_mode_steps;
    write_stream_get_color_depth_fn => write_stream_get_color_depth_steps;
    write_stream_has_colors_fn => write_stream_has_colors_steps;
    write_stream_refresh_size_fn => write_stream_refresh_size_steps;
    write_stream_cursor_to_fn => write_stream_cursor_to_steps;
    write_stream_move_cursor_fn => write_stream_move_cursor_steps;
    write_stream_clear_line_fn => write_stream_clear_line_steps;
    write_stream_clear_screen_down_fn => write_stream_clear_screen_down_steps;
    write_stream_get_window_size_fn => write_stream_get_window_size_steps;
}

fn tty_isatty_steps<'s>(_cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let fd_val = args.get(0);
    if let Some(fd) = fd_val.as_int32() {
        return Ok(Local::boolean(is_tty_fd(fd)));
    }
    if let Some(n) = fd_val.as_number()
        && n.is_finite()
        && n.trunc() == n
        && (0.0..=2_147_483_647.0).contains(&n)
    {
        return Ok(Local::boolean(is_tty_fd(n as i32)));
    }
    Ok(Local::boolean(false))
}

/// Validates `fd` (`fd >> 0 !== fd || fd < 0`) and opens a `TTY` handle (throwing Node's
/// `ERR_INVALID_FD` or `ERR_TTY_INIT_FAILED` with exact SystemError shape).
#[inline(never)]
fn open_tty<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    fd_val: Local<'s>,
) -> JsResult<(i32, Local<'s>)> {
    let num = cx.to_numeric(fd_val)?;
    if cx.is_bigint(num) {
        return Err(
            cx.throw_type_error("Cannot mix BigInt and other types, use explicit conversions")
        );
    }
    let shifted = cx.to_int32(num)?;
    let valid = fd_val
        .as_number()
        .is_some_and(|n| n == f64::from(shifted) && n >= 0.0);
    if !valid {
        let k = keep_of(cx, data)?;
        let uv_rec = get(cx, k, uv::RECORD)?;
        let ctor = get_s(cx, uv_rec, "ERR_INVALID_FD")?;
        let err = construct_new(cx, ctor, &[fd_val])?;
        return Err(cx.throw(err));
    }
    if ep9_os::fd_kind(shifted) != FdKind::Tty {
        let k = keep_of(cx, data)?;
        let uv_rec = get(cx, k, uv::RECORD)?;
        let syscall = new_str(cx, "uv_tty_init")?;
        let ctx = call_m(cx, uv_rec, "context", &[Local::int32(EINVAL), syscall])?;
        let ctor = get_s(cx, uv_rec, "ERR_TTY_INIT_FAILED")?;
        let err = construct_new(cx, ctor, &[ctx])?;
        return Err(cx.throw(err));
    }
    let tty_cls = ensure_tty_handle_class(cx, data)?;
    let handle = construct_new(cx, tty_cls.into(), &[Local::int32(shifted)])?;
    Ok((shifted, handle))
}

#[cold]
fn read_stream_table(t: &mut HostTable) {
    t.file(FILE_TTY);
    t.function_class("ReadStream", 2, read_stream_ctor);
    add_anon_ctor(t, "setRawMode", 1, read_stream_set_raw_mode_fn);
}

fn ensure_read_stream_class<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsFunction>> {
    if let Some(cls) = slot(cx, data, D_READ_STREAM_CLASS).as_function() {
        return Ok(cls);
    }
    let socket = ensure_socket_class(cx, data)?;
    let cls = build_class(cx, data, read_stream_table, Some(socket))?;
    set_slot(cx, data, D_READ_STREAM_CLASS, cls.into())?;
    Ok(cls)
}

fn read_stream_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let callee = args.callee();
    let fd_val = args.get(0);
    let opts_arg = args.get(1);

    let (inst, early) = ctor_inst_or_call(cx, this, callee, nt, &[fd_val, opts_arg], "ReadStream")?;
    if early {
        return Ok(inst);
    }

    let (_, handle) = open_tty(cx, data, fd_val)?;
    let opts = cx.new_object();
    def_s(cx, opts, "readableHighWaterMark", Local::int32(0))?;
    def_s(cx, opts, "handle", handle)?;
    def_s(cx, opts, "manualStart", Local::boolean(true))?;
    copy_own_enumerable(cx, opts, opts_arg)?;

    let socket = ensure_socket_class(cx, data)?;
    call_f(cx, socket.into(), inst, &[opts.into()])?;
    put_s(cx, inst, "isRaw", Local::boolean(false))?;
    put_s(cx, inst, "rawMode", Local::boolean(false))?;
    put_s(cx, inst, "isTTY", Local::boolean(true))?;

    Ok(if nt.is_undefined() {
        Local::undefined()
    } else {
        inst
    })
}

fn read_stream_set_raw_mode_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let mode_arg = args.get(0);
    let (raw_mode_v, code, is_raw) = if is_ascii_eq(cx, mode_arg, "io")? {
        (mode_arg, 2, true)
    } else if is_ascii_eq(cx, mode_arg, "raw")? {
        (mode_arg, 1, true)
    } else if mode_arg.is_string() {
        return Err(errors::invalid_arg_value(
            cx,
            &"mode".into(),
            mode_arg,
            &"must be true, false, 'raw', or 'io'".into(),
        ));
    } else if cx.to_boolean(mode_arg) {
        (new_str(cx, "raw")?, 1, true)
    } else {
        (Local::boolean(false), 0, false)
    };
    let h = get_s(cx, this, "_handle")?;
    let err_v = if h.is_undefined_or_null() {
        Local::undefined()
    } else {
        call_m(cx, h, "setRawMode", &[Local::int32(code)])?
    };
    if cx.to_boolean(err_v) {
        let e = errno_err(cx, uv::int(err_v), "setRawMode")?;
        let ev = new_str(cx, "error")?;
        call_m(cx, this, "emit", &[ev, e])?;
        return Ok(this);
    }
    put_s(cx, this, "isRaw", Local::boolean(is_raw))?;
    put_s(cx, this, "rawMode", raw_mode_v)?;
    Ok(this)
}

#[cold]
fn write_stream_table(t: &mut HostTable) {
    t.file(FILE_TTY);
    t.function_class("WriteStream", 1, write_stream_ctor);
    t.boolean("isTTY", true).attrs(PropAttrs::ALL);
    add_named_ctor(
        t,
        "getColorDepth",
        "getColorDepth",
        0,
        write_stream_get_color_depth_fn,
    );
    add_named_ctor(t, "hasColors", "hasColors", 2, write_stream_has_colors_fn);
    add_anon_ctor(t, "_refreshSize", 0, write_stream_refresh_size_fn);
    add_anon_ctor(t, "cursorTo", 3, write_stream_cursor_to_fn);
    add_anon_ctor(t, "moveCursor", 3, write_stream_move_cursor_fn);
    add_anon_ctor(t, "clearLine", 2, write_stream_clear_line_fn);
    add_anon_ctor(t, "clearScreenDown", 1, write_stream_clear_screen_down_fn);
    add_anon_ctor(t, "getWindowSize", 0, write_stream_get_window_size_fn);
}

fn ensure_write_stream_class<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsFunction>> {
    if let Some(cls) = slot(cx, data, D_WRITE_STREAM_CLASS).as_function() {
        return Ok(cls);
    }
    let socket = ensure_socket_class(cx, data)?;
    let cls = build_class(cx, data, write_stream_table, Some(socket))?;
    set_slot(cx, data, D_WRITE_STREAM_CLASS, cls.into())?;
    Ok(cls)
}

fn write_stream_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let callee = args.callee();
    let fd_val = args.get(0);

    let (inst, early) = ctor_inst_or_call(cx, this, callee, nt, &[fd_val], "WriteStream")?;
    if early {
        return Ok(inst);
    }

    let (fd, handle) = open_tty(cx, data, fd_val)?;
    ep9_os::prepare_terminal(fd);

    let opts = cx.new_object();
    def_s(cx, opts, "readableHighWaterMark", Local::int32(0))?;
    def_s(cx, opts, "handle", handle)?;
    def_s(cx, opts, "manualStart", Local::boolean(true))?;

    let socket = ensure_socket_class(cx, data)?;
    call_f(cx, socket.into(), inst, &[opts.into()])?;

    let h = get_s(cx, inst, "_handle")?;
    call_m(cx, h, "setBlocking", &[Local::boolean(true)])?;

    let win_size = cx.create_array_from_list(&[Local::int32(0), Local::int32(0)])?;
    let err = call_m(cx, h, "getWindowSize", &[win_size.into()])?;
    if !cx.to_boolean(err) {
        let cols = cx.get_index(win_size, 0)?;
        let rows = cx.get_index(win_size, 1)?;
        put_s(cx, inst, "columns", cols)?;
        put_s(cx, inst, "rows", rows)?;
    }

    Ok(if nt.is_undefined() {
        Local::undefined()
    } else {
        inst
    })
}

fn write_stream_get_color_depth_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let env = if args.get(0).is_undefined() {
        get_s(cx, slot(cx, data, D_PROCESS), "env")?
    } else {
        args.get(0)
    };
    let mut f = slot(cx, data, D_GET_COLOR_DEPTH);
    if f.is_undefined() {
        ensure_colors(cx, data)?;
        f = slot(cx, data, D_GET_COLOR_DEPTH);
    }
    let colors = slot(cx, data, D_COLORS_MOD);
    call_f(cx, f, colors, &[env])
}

fn write_stream_has_colors_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let mut f = slot(cx, data, D_HAS_COLORS);
    if f.is_undefined() {
        ensure_colors(cx, data)?;
        f = slot(cx, data, D_HAS_COLORS);
    }
    call_f(cx, f, this, &[args.get(0), args.get(1)])
}

fn write_stream_refresh_size_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let old_cols = get_s(cx, this, "columns")?;
    let old_rows = get_s(cx, this, "rows")?;
    let win_size = cx.create_array_from_list(&[Local::int32(0), Local::int32(0)])?;
    let h = get_s(cx, this, "_handle")?;
    let err = call_m(cx, h, "getWindowSize", &[win_size.into()])?;
    if cx.to_boolean(err) {
        let e = errno_err(cx, uv::int(err), "getWindowSize")?;
        let ev = new_str(cx, "error")?;
        call_m(cx, this, "emit", &[ev, e])?;
        return Ok(Local::undefined());
    }
    let new_cols = cx.get_index(win_size, 0)?;
    let new_rows = cx.get_index(win_size, 1)?;
    if !cx.is_strictly_equal(old_cols, new_cols) || !cx.is_strictly_equal(old_rows, new_rows) {
        put_s(cx, this, "columns", new_cols)?;
        put_s(cx, this, "rows", new_rows)?;
        let ev = new_str(cx, "resize")?;
        call_m(cx, this, "emit", &[ev])?;
    }
    Ok(Local::undefined())
}

#[inline(never)]
fn call_readline<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    name: &str,
    call_args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let k = keep_of(cx, data)?;
    let rl = get(cx, k, "node:readline")?;
    call_m(cx, rl, name, call_args)
}

fn write_stream_cursor_to_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    call_readline(
        cx,
        data,
        "cursorTo",
        &[this, args.get(0), args.get(1), args.get(2)],
    )
}

fn write_stream_move_cursor_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    call_readline(
        cx,
        data,
        "moveCursor",
        &[this, args.get(0), args.get(1), args.get(2)],
    )
}

fn write_stream_clear_line_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    call_readline(cx, data, "clearLine", &[this, args.get(0), args.get(1)])
}

fn write_stream_clear_screen_down_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    call_readline(cx, data, "clearScreenDown", &[this, args.get(0)])
}

fn write_stream_get_window_size_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let cols = get_s(cx, this, "columns")?;
    let rows = get_s(cx, this, "rows")?;
    Ok(cx.create_array_from_list(&[cols, rows])?.into())
}

#[cold]
fn tty_exports_table(t: &mut HostTable) {
    t.file(FILE_TTY);
    let all = PropAttrs::ALL;
    t.method("isatty", 1, tty_isatty_fn)
        .attrs(all)
        .constructs()
        .short::<ShortIsatty>(1);
    t.item("ReadStream", D_READ_STREAM_CLASS as u32).attrs(all);
    t.item("WriteStream", D_WRITE_STREAM_CLASS as u32)
        .attrs(all);
}

fn ensure_tty_exports<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>) -> JsResult<Local<'s>> {
    let existing = slot(cx, data, D_TTY_EXPORTS);
    if !existing.is_undefined() {
        return Ok(existing);
    }
    ensure_read_stream_class(cx, data)?;
    ensure_write_stream_class(cx, data)?;
    let exports = cx.new_object();
    cx.define_host_members(exports, tty_exports_table, data)?;
    set_slot(cx, data, D_TTY_EXPORTS, exports.into())?;
    Ok(exports.into())
}

// ---- SyncWriteStream & FileReadStream ------------------------------------------------------------

old_kind! {
    sync_write_stream_write_fn => sync_write_stream_write_steps;
    sync_write_stream_destroy_fn => sync_write_stream_destroy_steps;
    file_read_stream_read_fn => file_read_stream_read_steps;
}

#[cold]
fn sync_write_stream_table(t: &mut HostTable) {
    t.file(FILE_SYNC_WRITE);
    t.function_class("SyncWriteStream", 2, sync_write_stream_ctor);
    add_anon_ctor(t, "_write", 3, sync_write_stream_write_fn);
    add_anon_ctor(t, "_destroy", 2, sync_write_stream_destroy_fn);
}

fn ensure_sync_write_stream_class<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsFunction>> {
    if let Some(cls) = slot(cx, data, D_SYNC_WRITE_CLASS).as_function() {
        return Ok(cls);
    }
    ensure_stream_classes(cx, data)?;
    let Some(writable) = slot(cx, data, D_WRITABLE_CLASS).as_function() else {
        return Err(cx.throw_type_error("ep9_rt: Writable is not a function"));
    };
    let cls = build_class(cx, data, sync_write_stream_table, Some(writable))?;
    if let Some(proto) = get_s(cx, cls.into(), "prototype")?.as_object() {
        let destroy = get_s(cx, proto.into(), "destroy")?;
        def_s(cx, proto, "destroySoon", destroy)?;
    }
    set_slot(cx, data, D_SYNC_WRITE_CLASS, cls.into())?;
    Ok(cls)
}

fn sync_write_stream_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let inst = if nt.is_object() {
        ctor_inst(cx, nt, "SyncWriteStream")?
    } else {
        this
    };

    let writable = slot(cx, data, D_WRITABLE_CLASS);
    let wopts = cx.new_object();
    def_s(cx, wopts, "autoDestroy", Local::boolean(true))?;
    call_f(cx, writable, inst, &[wopts.into()])?;

    let fd = args.get(0);
    let opts_v = args.get(1);
    let auto_close = if cx.to_boolean(opts_v) {
        let v = get_s(cx, opts_v, "autoClose")?;
        if v.is_undefined() {
            Local::boolean(true)
        } else {
            v
        }
    } else {
        Local::boolean(true)
    };
    put_s(cx, inst, "fd", fd)?;
    put_s(cx, inst, "readable", Local::boolean(false))?;
    put_s(cx, inst, "autoClose", auto_close)?;

    Ok(if nt.is_undefined() {
        Local::undefined()
    } else {
        inst
    })
}

fn sync_write_stream_write_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let chunk = args.get(0);
    let cb = args.get(2);
    let fd = uv::int(get_s(cx, this, "fd")?);
    let r = {
        let rt = shared(cx)?;
        stdio::write_file_chunk(cx, &rt, fd, chunk)?
    };
    if r < 0 {
        let e = uv_err(cx, r, "write")?;
        call_f(cx, cb, Local::undefined(), &[e])?;
    } else {
        call_f(cx, cb, Local::undefined(), &[])?;
    }
    Ok(Local::undefined())
}

fn sync_write_stream_destroy_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let err = args.get(0);
    let cb = args.get(1);
    let fd = get_s(cx, this, "fd")?;
    if fd.is_null() {
        return call_f(cx, cb, Local::undefined(), &[err]);
    }
    if truthy_s(cx, this, "autoClose")? {
        let k = keep_of(cx, data)?;
        let fs_mod = get(cx, k, "node:fs")?;
        call_m(cx, fs_mod, "closeSync", &[fd])?;
    }
    put_s(cx, this, "fd", Local::null())?;
    call_f(cx, cb, Local::undefined(), &[err])
}

#[cold]
fn file_read_stream_table(t: &mut HostTable) {
    t.file(FILE_STDIO);
    t.function_class("ReadStream", 1, file_read_stream_ctor);
    add_anon_ctor(t, "_read", 0, file_read_stream_read_fn);
}

fn ensure_file_read_stream_class<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsFunction>> {
    ensure_stream_subclass(
        cx,
        data,
        D_FILE_READ_CLASS,
        D_READABLE_CLASS,
        "Readable",
        file_read_stream_table,
    )
}

fn file_read_stream_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let inst = if nt.is_object() {
        ctor_inst(cx, nt, "ReadStream")?
    } else {
        this
    };

    let readable = slot(cx, data, D_READABLE_CLASS);
    let ropts = cx.new_object();
    def_s(cx, ropts, "autoDestroy", Local::boolean(false))?;
    call_f(cx, readable, inst, &[ropts.into()])?;

    put_s(cx, inst, "fd", args.get(0))?;
    put_s(cx, inst, "start", Local::undefined())?;
    put_s(cx, inst, "end", Local::number(f64::INFINITY))?;
    put_s(cx, inst, "pos", Local::undefined())?;
    put_s(cx, inst, "bytesRead", Local::int32(0))?;

    Ok(if nt.is_undefined() {
        Local::undefined()
    } else {
        inst
    })
}

fn file_read_onread<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let data = slot(cx, st, 0)
        .as_array()
        .ok_or_else(|| cx.throw_type_error("ep9_rt: stdio data missing"))?;
    let stream = slot(cx, st, 1);
    let kind = uv::int(args.get(0));
    let value = args.get(1);
    let chunk = args.get(2);

    let k_handle = key_slot(cx, data, D_K_HANDLE)?;
    let handle = get_k(cx, stream, k_handle)?;
    call_m(cx, handle, "readStop", &[])?;

    if kind == 2 {
        let e = uv_err(cx, uv::int(value), "read")?;
        call_m(cx, stream, "destroy", &[e])?;
    } else if kind == 1 {
        call_m(cx, stream, "push", &[Local::null()])?;
    } else {
        let cur = get_s(cx, stream, "bytesRead")?.as_number().unwrap_or(0.0);
        let len = get_s(cx, chunk, "length")?.as_number().unwrap_or(0.0);
        put_s(cx, stream, "bytesRead", Local::number(cur + len))?;
        call_m(cx, stream, "push", &[chunk])?;
    }
    Ok(Local::undefined())
}

fn file_read_stream_read_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let k_handle = key_slot(cx, data, D_K_HANDLE)?;
    let mut handle = get_k(cx, this, k_handle)?;
    if handle.is_undefined() {
        let wrap = ensure_wrap_class(cx, data)?;
        let fd = get_s(cx, this, "fd")?;
        handle = construct_new(cx, wrap.into(), &[fd])?;
        put_k(cx, this, k_handle, handle)?;
        let st = cx.new_record(&[data.into(), this]);
        let onread = new_closure(cx, file_read_onread, "", 3, st.into());
        put_s(cx, handle, "onread", onread)?;
    }
    call_m(cx, handle, "readStart", &[])?;
    Ok(Local::undefined())
}

// ---- Worker stdio streams ------------------------------------------------------------------------

#[cold]
fn worker_writable_table(t: &mut HostTable) {
    t.file(FILE_STDIO);
    t.class("WritableWorkerStdio", 0, worker_writable_ctor);
    add_plain_method(t, "_write", 3, PropAttrs::METHOD, worker_writable_write);
}

#[cold]
fn worker_readable_table(t: &mut HostTable) {
    t.file(FILE_STDIO);
    t.class("ReadableWorkerStdio", 0, worker_readable_ctor);
    add_plain_method(t, "_read", 0, PropAttrs::METHOD, noop_fn);
}

fn ensure_worker_writable_class<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsFunction>> {
    ensure_stream_subclass(
        cx,
        data,
        D_WORKER_WRITABLE_CLASS,
        D_WRITABLE_CLASS,
        "Writable",
        worker_writable_table,
    )
}

fn ensure_worker_readable_class<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsFunction>> {
    ensure_stream_subclass(
        cx,
        data,
        D_WORKER_READABLE_CLASS,
        D_READABLE_CLASS,
        "Readable",
        worker_readable_table,
    )
}

fn worker_writable_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(cx.throw_type_error(
            "Class constructor WritableWorkerStdio cannot be invoked without 'new'",
        ));
    }
    let opts = cx.new_object();
    def_s(cx, opts, "decodeStrings", Local::boolean(false))?;
    cx.construct_super(args.callee(), &[opts.into()], nt)
        .map(Into::into)
}

fn worker_readable_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(cx.throw_type_error(
            "Class constructor ReadableWorkerStdio cannot be invoked without 'new'",
        ));
    }
    cx.construct_super(args.callee(), &[], nt).map(Into::into)
}

fn worker_write_done<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let cb = cx.closure_data(args.callee());
    let errno = uv::int(args.get(0));
    let arg = if errno == 0 {
        Local::null()
    } else {
        errno_err(cx, errno, "write")?
    };
    call_f(cx, cb, Local::undefined(), &[arg])
}

fn worker_writable_write<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let cb = args.get(2);
    let p_wh = key_slot(cx, data, D_P_WORKER_HANDLE)?;
    let Some(handle) = cx.private_get(this, p_wh).filter(|v| !v.is_undefined()) else {
        return call_f(cx, cb, Local::undefined(), &[]);
    };
    let done = new_closure(cx, worker_write_done, "", 1, cb);
    let b = bytes_of(cx, data, args.get(0), args.get(1))?;
    let r = call_m(cx, handle, "write", &[b, done])?;
    if !r.is_undefined() {
        call_f(cx, done, Local::undefined(), &[r])?;
    }
    Ok(Local::undefined())
}

// ---- makeOutput, makeInput, consoleWrite, handOver, active, owner --------------------------------

fn emit_close_self<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = cx.closure_data(args.callee());
    let ev = new_str(cx, "close")?;
    call_m(cx, s, "emit", &[ev])?;
    Ok(Local::undefined())
}

fn dummy_destroy<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let err = args.get(0);
    let cb = args.get(1);
    call_f(cx, cb, Local::undefined(), &[err])?;
    call_m(cx, this, "_undestroy", &[])?;
    let ws = get_s(cx, this, "_writableState")?;
    if !truthy_s(cx, ws, "emitClose")? {
        let cb_nt = new_closure(cx, emit_close_self, "", 0, this);
        next_tick(cx, data, &[cb_nt])?;
    }
    Ok(Local::undefined())
}

fn dummy_write_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let cb = args.get(2);
    call_f(cx, cb, Local::undefined(), &[])
}

fn sigwinch_refresh<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = cx.closure_data(args.callee());
    call_m(cx, s, "_refreshSize", &[])
}

fn make_worker_output<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s, JsArray>,
    fd: i32,
) -> JsResult<Local<'s>> {
    let cls = ensure_worker_writable_class(cx, data)?;
    let s = construct_new(cx, cls.into(), &[])?;
    let kind = {
        let rt = shared(cx)?;
        stdio::kind_of(&rt, fd)
    };
    if !matches!(kind, FdKind::Udp | FdKind::Unknown) {
        let pipe = ensure_pipe_class(cx, data)?;
        let handle = construct_new(cx, pipe.into(), &[Local::int32(fd)])?;
        if !matches!(kind, FdKind::Pipe | FdKind::Tcp) || cfg!(windows) {
            call_m(cx, handle, "setBlocking", &[Local::boolean(true)])?;
        }
        call_m(cx, handle, "unref", &[])?;
        let p_wh = key_slot(cx, data, D_P_WORKER_HANDLE)?;
        cx.private_define(s, p_wh, handle);
        let fast = {
            let rt = shared(cx)?;
            stdio::make_fast_fn(cx, &rt, fd)
        };
        fast_writes_set(cx, data, s, fast)?;
    }
    {
        let rt = shared(cx)?;
        stdio::record_made_stream(&rt, fd);
    }
    Ok(s)
}

fn make_worker_input<'s>(cx: &mut Cx<'s>, data: Local<'s, JsArray>) -> JsResult<Local<'s>> {
    let cls = ensure_worker_readable_class(cx, data)?;
    let s = construct_new(cx, cls.into(), &[])?;
    call_m(cx, s, "push", &[Local::null()])?;
    Ok(s)
}

fn stdio_make_output<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let fd = uv::int(args.get(0));
    let (is_worker, kind) = {
        let rt = shared(cx)?;
        (rt.workers.is_worker(), stdio::kind_of(&rt, fd))
    };
    if is_worker {
        return make_worker_output(cx, data, fd);
    }
    let s = match kind {
        FdKind::Tty => {
            let ws = ensure_write_stream_class(cx, data)?;
            let inst = construct_new(cx, ws.into(), &[Local::int32(fd)])?;
            put_str(cx, inst, "_type", "tty")?;
            inst
        }
        FdKind::File => {
            let sws = ensure_sync_write_stream_class(cx, data)?;
            let opts = cx.new_object();
            def_s(cx, opts, "autoClose", Local::boolean(false))?;
            let inst = construct_new(cx, sws.into(), &[Local::int32(fd), opts.into()])?;
            put_str(cx, inst, "_type", "fs")?;
            inst
        }
        FdKind::Pipe | FdKind::Tcp => {
            let sock = ensure_socket_class(cx, data)?;
            let opts = cx.new_object();
            def_s(cx, opts, "fd", Local::int32(fd))?;
            def_s(cx, opts, "readable", Local::boolean(false))?;
            def_s(cx, opts, "writable", Local::boolean(true))?;
            let inst = construct_new(cx, sock.into(), &[opts.into()])?;
            put_str(cx, inst, "_type", "pipe")?;
            inst
        }
        FdKind::Udp | FdKind::Unknown => {
            ensure_stream_classes(cx, data)?;
            let writable = slot(cx, data, D_WRITABLE_CLASS);
            let opts = cx.new_object();
            let wf = new_closure(cx, dummy_write_cb, "write", 3, Local::undefined());
            def_s(cx, opts, "write", wf)?;
            construct_new(cx, writable, &[opts.into()])?
        }
    };
    put_s(cx, s, "fd", Local::int32(fd))?;
    put_s(cx, s, "_isStdio", Local::boolean(true))?;
    let destroy = get_s(cx, s, "destroy")?;
    put_s(cx, s, "destroySoon", destroy)?;
    let dd = get_or_make_closure(cx, data, D_DUMMY_DESTROY, "dummyDestroy", 2, dummy_destroy)?;
    put_s(cx, s, "_destroy", dd)?;
    if truthy_s(cx, s, "isTTY")? {
        let proc = slot(cx, data, D_PROCESS);
        let ev = new_str(cx, "SIGWINCH")?;
        let cb = new_closure(cx, sigwinch_refresh, "", 0, s);
        call_m(cx, proc, "on", &[ev, cb])?;
    }
    if !matches!(kind, FdKind::Udp | FdKind::Unknown) {
        let fast = {
            let rt = shared(cx)?;
            stdio::make_fast_fn(cx, &rt, fd)
        };
        fast_writes_set(cx, data, s, fast)?;
    }
    {
        let rt = shared(cx)?;
        stdio::record_made_stream(&rt, fd);
    }
    Ok(s)
}

fn stdin_on_pause_nt<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let stdin = cx.closure_data(args.callee());
    let handle = get_s(cx, stdin, "_handle")?;
    if !cx.to_boolean(handle) {
        return Ok(Local::undefined());
    }
    if truthy_s(cx, handle, "reading")? && !truthy_s(cx, stdin, "readableFlowing")? {
        let rstate = get_s(cx, stdin, "_readableState")?;
        put_s(cx, rstate, "reading", Local::boolean(false))?;
        put_s(cx, handle, "reading", Local::boolean(false))?;
        call_m(cx, handle, "readStop", &[])?;
    }
    Ok(Local::undefined())
}

fn stdin_pause_listener<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let data = slot(cx, st, 0)
        .as_array()
        .ok_or_else(|| cx.throw_type_error("ep9_rt: stdio data missing"))?;
    let onpause = slot(cx, st, 1);
    next_tick(cx, data, &[onpause])?;
    Ok(Local::undefined())
}

fn stdio_make_input<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let (is_worker, kind) = {
        let rt = shared(cx)?;
        (rt.workers.is_worker(), stdio::kind_of(&rt, 0))
    };
    if is_worker {
        return make_worker_input(cx, data);
    }
    let stdin = match kind {
        FdKind::Tty => {
            let rs = ensure_read_stream_class(cx, data)?;
            construct_new(cx, rs.into(), &[Local::int32(0)])?
        }
        FdKind::File => {
            let k = keep_of(cx, data)?;
            let fs_mod = get(cx, k, "node:fs")?;
            let fs_rs = get_s(cx, fs_mod, "ReadStream")?;
            if fs_rs.is_undefined() {
                let frs = ensure_file_read_stream_class(cx, data)?;
                construct_new(cx, frs.into(), &[Local::int32(0)])?
            } else {
                let opts = cx.new_object();
                def_s(cx, opts, "fd", Local::int32(0))?;
                def_s(cx, opts, "autoClose", Local::boolean(false))?;
                construct_new(cx, fs_rs, &[Local::null(), opts.into()])?
            }
        }
        FdKind::Pipe | FdKind::Tcp => {
            let sock = ensure_socket_class(cx, data)?;
            let opts = cx.new_object();
            def_s(cx, opts, "fd", Local::int32(0))?;
            def_s(cx, opts, "readable", Local::boolean(true))?;
            def_s(cx, opts, "writable", Local::boolean(false))?;
            def_s(cx, opts, "manualStart", Local::boolean(true))?;
            let inst = construct_new(cx, sock.into(), &[opts.into()])?;
            let ws = get_s(cx, inst, "_writableState")?;
            put_s(cx, ws, "ended", Local::boolean(true))?;
            inst
        }
        FdKind::Udp | FdKind::Unknown => {
            ensure_stream_classes(cx, data)?;
            let readable = slot(cx, data, D_READABLE_CLASS);
            let opts = cx.new_object();
            let rf = new_closure(cx, noop_fn, "read", 0, Local::undefined());
            def_s(cx, opts, "read", rf)?;
            let inst = construct_new(cx, readable, &[opts.into()])?;
            call_m(cx, inst, "push", &[Local::null()])?;
            inst
        }
    };
    put_s(cx, stdin, "fd", Local::int32(0))?;
    let onpause = new_closure(cx, stdin_on_pause_nt, "onpause", 0, stdin);
    let st = cx.new_record(&[data.into(), onpause]);
    let listener = new_closure(cx, stdin_pause_listener, "", 0, st.into());
    let ev = new_str(cx, "pause")?;
    call_m(cx, stdin, "on", &[ev, listener])?;
    Ok(stdin)
}

fn console_write_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let s = slot(cx, st, 0);
    let noop = slot(cx, st, 1);
    let err = args.get(0);
    if !err.is_null() {
        let ws = get_s(cx, s, "_writableState")?;
        let emitted = if ws.is_undefined_or_null() {
            false
        } else {
            truthy_s(cx, ws, "errorEmitted")?
        };
        if !emitted {
            let ev = new_str(cx, "error")?;
            let cnt = call_m(cx, s, "listenerCount", &[ev])?;
            if cnt.as_number() == Some(0.0) {
                call_m(cx, s, "once", &[ev, noop])?;
            }
        }
    }
    Ok(Local::undefined())
}

fn stdio_console_write<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let s = args.get(0);
    let text = args.get(1);
    let noop = noop_obj(cx, data)?;
    let err_ev = new_str(cx, "error")?;

    let mut rethrow_val: Option<Local<'s>> = None;
    let body = (|| -> JsResult<()> {
        let cnt = call_m(cx, s, "listenerCount", &[err_ev])?;
        if cnt.as_number() == Some(0.0) {
            call_m(cx, s, "once", &[err_ev, noop])?;
        }
        let st = cx.new_record(&[s, noop]);
        let cb = new_closure(cx, console_write_cb, "", 1, st.into());
        call_m(cx, s, "write", &[text, cb])?;
        Ok(())
    })();
    if let Err(t) = body {
        let e = cx.catch_exception(t)?;
        let inspect: JsResult<Option<Local<'s>>> = (|| {
            let range_ctor = cx.intrinsic(IntrinsicId::RangeError);
            if cx.instance_of(e, range_ctor)? {
                let msg = get_s(cx, e, "message")?;
                if is_ascii_eq(cx, msg, "Maximum call stack size exceeded")? {
                    return Ok(Some(e));
                }
            }
            Ok(None)
        })();
        // Clear any pending VM exception before calling `removeListener` in `finally`;
        // uncatchable VM termination (`worker.terminate()`) propagates immediately.
        rethrow_val = match inspect {
            Ok(v) => v,
            Err(t2) => Some(cx.catch_exception(t2)?),
        };
    }
    // `finally { s.removeListener('error', noop); }` runs even if inspecting the caught error threw.
    call_m(cx, s, "removeListener", &[err_ev, noop])?;
    if let Some(val) = rethrow_val {
        return Err(cx.throw(val));
    }
    Ok(Local::undefined())
}

fn stdio_hand_over<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let s = args.get(0);
    ensure_stream_classes(cx, data)?;
    let fw = slot(cx, data, D_FAST_WRITES);
    let rest = call_m(cx, fw, "rest", &[s])?;
    let mut iter = cx.get_iterator(rest)?;
    let noop = noop_obj(cx, data)?;
    let p_wh = key_slot(cx, data, D_P_WORKER_HANDLE)?;
    while let Some(el) = cx.iterator_step_value(&mut iter)? {
        cx.poll_interrupt()?;
        let chunk = get_s(cx, el, "chunk")?;
        let enc = get_s(cx, el, "encoding")?;
        let payload = bytes_of(cx, data, chunk, enc)?;
        let mut handle = get_s(cx, s, "_handle")?;
        if handle.is_undefined_or_null()
            && let Some(wh) = cx.private_get(s, p_wh)
        {
            handle = wh;
        }
        if cx.to_boolean(handle) {
            call_m(cx, handle, "write", &[payload, noop])?;
        } else {
            let fd = uv::int(get_s(cx, s, "fd")?);
            let rt = shared(cx)?;
            let _ = stdio::write_file_chunk(cx, &rt, fd, payload)?;
        }
    }
    Ok(Local::undefined())
}

fn stdio_active<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let handles = slot(cx, data, D_HANDLES);
    let out = cx.new_array();
    let mut cursor = cx.collection_cursor(handles, ObjectClass::Map)?;
    let mut idx: u64 = 0;
    while let Some((_, h)) = cx.collection_next(&mut cursor) {
        cx.poll_interrupt()?;
        let active = call_m(cx, h, "hasRef", &[])?;
        if cx.to_boolean(active) {
            cx.create_data_property_index_or_throw(out, idx, h)?;
            idx += 1;
        }
    }
    Ok(out.into())
}

fn stdio_owner<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    let h = args.get(0);
    let k_owner = key_slot(cx, data, D_K_OWNER)?;
    let owner = get_k(cx, h, k_owner)?;
    Ok(if owner.is_undefined_or_null() {
        h
    } else {
        owner
    })
}

fn stdio_get_tty<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    ensure_tty_exports(cx, data)
}

fn stdio_get_socket<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    ensure_socket_class(cx, data).map(Into::into)
}

fn stdio_get_sync_write_stream<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, &args)?;
    ensure_sync_write_stream_class(cx, data).map(Into::into)
}

#[cold]
fn stdio_record_table(t: &mut HostTable) {
    t.file(FILE_STDIO);
    let enum_cfg = PropAttrs {
        writable: false,
        enumerable: true,
        configurable: true,
    };
    let all = PropAttrs::ALL;
    add_getter(t, "tty", "get tty", enum_cfg, stdio_get_tty);
    add_getter(t, "Socket", "get Socket", enum_cfg, stdio_get_socket);
    add_getter(
        t,
        "SyncWriteStream",
        "get SyncWriteStream",
        enum_cfg,
        stdio_get_sync_write_stream,
    );
    add_plain_method(t, "makeInput", 0, all, stdio_make_input);
    add_plain_method(t, "makeOutput", 1, all, stdio_make_output);
    add_plain_method(t, "consoleWrite", 2, all, stdio_console_write);
    add_plain_method(t, "handOver", 1, all, stdio_hand_over);
    add_plain_method(t, "event", 4, all, stdio_event);
    add_plain_method(t, "active", 0, all, stdio_active);
    add_plain_method(t, "owner", 1, all, stdio_owner);
}

/// Builds the internal `ep9:stdio` record (zero JS compiled or evaluated).
pub(super) fn make_stdio<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let process = get(cx, k, "node:process")?;
    let handles = cx.new_collection(Local::null(), ObjectClass::Map);

    let sym = |cx: &mut Cx<'s>, desc: &str| -> JsResult<Local<'s>> {
        let s = new_str(cx, desc)?;
        Ok(cx.new_symbol(s)?.into())
    };
    let k_handle = sym(cx, "kHandle")?;
    let k_owner = sym(cx, "owner_symbol")?;
    let k_timeout = sym(cx, "kTimeout")?;
    let k_br = sym(cx, "kBytesRead")?;
    let k_bw = sym(cx, "kBytesWritten")?;

    let p_id = cx.new_private_name("#id").value();
    let p_refed = cx.new_private_name("#refed").value();
    let p_writes = cx.new_private_name("#writes").value();
    let p_qsize = cx.new_private_name("#queueSize").value();
    let p_shut = cx.new_private_name("#shut").value();
    let p_wh = cx.new_private_name("#workerHandle").value();

    let mut items = [Local::undefined(); D_SLOTS];
    let pairs: [(u64, Local<'s>); 15] = [
        (D_KEEP, k.into()),
        (D_PROCESS, process),
        (D_HANDLES, handles.into()),
        (D_LAST_TOKEN, Local::number(0.0)),
        (D_K_HANDLE, k_handle),
        (D_K_OWNER, k_owner),
        (D_K_TIMEOUT, k_timeout),
        (D_K_BYTES_READ, k_br),
        (D_K_BYTES_WRITTEN, k_bw),
        (D_P_ID, p_id),
        (D_P_REFED, p_refed),
        (D_P_WRITES, p_writes),
        (D_P_QUEUE_SIZE, p_qsize),
        (D_P_SHUT, p_shut),
        (D_P_WORKER_HANDLE, p_wh),
    ];
    for (idx, val) in pairs {
        if let Some(s) = items.get_mut(idx as usize) {
            *s = val;
        }
    }
    let data = cx.new_record(&items);
    ensure_stream_classes(cx, data)?;
    let rec = cx.new_object();
    cx.define_host_members(rec, stdio_record_table, data)?;
    Ok(rec.into())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, PoisonError};

    use ep9_vm::{Args, Cx, JsResult, Local};

    use crate::runtime::Runtime;
    use crate::{Entry, EntryKind, RuntimeOptions, Stdio};

    fn host_set_fast_paths<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        let on = cx.to_boolean(args.get(0));
        cx.set_human_fast_paths(on);
        Ok(Local::undefined())
    }

    struct FastPathsReset<'a>(&'a mut Runtime);

    impl Drop for FastPathsReset<'_> {
        fn drop(&mut self) {
            let _ = self.0.isolate().with_cx(|cx| {
                cx.set_human_fast_paths(true);
                Ok(())
            });
        }
    }

    fn run_with_fast_paths(code: &str, fast: bool) -> (u8, String) {
        let out: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let opts = RuntimeOptions {
            entry: Entry::Eval {
                code: code.to_owned(),
                kind: EntryKind::Auto,
            },
            stdio: Stdio::Capture(Arc::clone(&out)),
            ..RuntimeOptions::default()
        };
        let Ok(mut rt) = Runtime::new(opts) else {
            return (1, String::from("Runtime::new failed"));
        };
        let guard = FastPathsReset(&mut rt);
        let defined = guard.0.isolate().with_cx(|cx| {
            let g = cx.global();
            let f = cx.new_builtin_closure(
                host_set_fast_paths,
                "__setFastPaths",
                1,
                Local::undefined(),
            );
            cx.put(g, "__setFastPaths", f)?;
            cx.put(g, "__fastFlag", Local::boolean(fast))?;
            Ok(())
        });
        assert!(defined.is_ok(), "{defined:?}");
        let status = guard.0.run_main();
        drop(guard);
        let text = String::from_utf8_lossy(&out.lock().unwrap_or_else(PoisonError::into_inner))
            .into_owned();
        (status, text)
    }

    /// Verifies `node:tty`, `tty.isatty`, `WriteStream` color/cursor helpers, `Socket` methods,
    /// and `process.stdout.write` behave identically with `human_fast_paths(true)` and `(false)`.
    #[test]
    fn tty_matches_with_human_fast_paths_off() {
        const CODE: &str = r#"
            require('node:events');
            require('node:buffer');
            __setFastPaths(__fastFlag);
            const tty = require('node:tty');
            const out = [];
            out.push('keys:' + Object.keys(tty).join(','));
            out.push('isatty:' + [0, 1, 2, -1, 1.5, NaN, Infinity, -0, 2**31, '1', null, undefined, {}]
              .map((v) => String(tty.isatty(v))).join(','));
            const errs = [];
            for (const v of [-1, 1.5, 'a', Symbol('x'), 1n]) {
              try { new tty.ReadStream(v); } catch (e) { errs.push(e.name + ':' + (e.code || 'none')); }
            }
            out.push('errs:' + errs.join(','));
            out.push('depth:' + [
              tty.WriteStream.prototype.getColorDepth({ NO_COLOR: '1' }),
              tty.WriteStream.prototype.getColorDepth({ FORCE_COLOR: '1' }),
              tty.WriteStream.prototype.getColorDepth({ FORCE_COLOR: '2' }),
              tty.WriteStream.prototype.getColorDepth({ FORCE_COLOR: '3' }),
            ].join(','));
            out.push('hasColors:' + [
              tty.WriteStream.prototype.hasColors(16, { FORCE_COLOR: '1' }),
              tty.WriteStream.prototype.hasColors(256, { FORCE_COLOR: '1' }),
              tty.WriteStream.prototype.hasColors(256, { FORCE_COLOR: '2' }),
            ].join(','));
            const writes = [];
            const mock = {
              write(chunk, cb) { writes.push(chunk); if (cb) cb(); return true; },
            };
            Object.setPrototypeOf(mock, tty.WriteStream.prototype);
            mock.cursorTo(3, 4);
            mock.moveCursor(-1, 2);
            mock.clearLine(0);
            mock.clearScreenDown();
            out.push('esc:' + JSON.stringify(writes));
            const Socket = Object.getPrototypeOf(tty.ReadStream);
            for (const m of ['connect', 'resetAndDestroy']) {
              try { Socket.prototype[m].call({}); } catch (e) { out.push(m + ':' + e.name); }
            }
            process.stdout.write(out.join('\n') + '\n');
        "#;

        let (s_on, out_on) = run_with_fast_paths(CODE, true);
        let (s_off, out_off) = run_with_fast_paths(CODE, false);
        assert_eq!(s_on, 0, "fast_paths=true failed:\n{out_on}");
        assert_eq!(s_off, 0, "fast_paths=false failed:\n{out_off}");
        assert_eq!(out_on, out_off);
        assert!(out_on.contains("keys:isatty,ReadStream,WriteStream"));
        assert!(out_on.contains("depth:1,4,8,24"));
    }

    /// Verifies `Socket.prototype._write` re-reads `_handle` after `_unrefTimer` so closing or
    /// swapping `_handle` inside `_unrefTimer` produces `ERR_SOCKET_CLOSED` or writes to the new
    /// handle rather than writing to the stale handle.
    #[test]
    fn tty_dispatch_write_rechecks_handle_after_unref_timer() {
        const CODE: &str = r#"
            const tty = require('node:tty');
            const Socket = Object.getPrototypeOf(tty.ReadStream);
            const log = [];

            // 1. _unrefTimer closes/clears _handle -> cb receives ERR_SOCKET_CLOSED, old handle not written.
            const s1 = Object.create(Socket.prototype);
            s1._handle = { write() { log.push('old-1'); return 0; } };
            s1._unrefTimer = function() { this._handle = null; };
            Socket.prototype._write.call(s1, Buffer.from('a'), 'buffer', (e) => {
              log.push('s1:' + (e ? e.code : 'ok'));
            });

            // 2. _unrefTimer replaces _handle -> writes to the new handle.
            const s2 = Object.create(Socket.prototype);
            s2._handle = { write() { log.push('old-2'); return 0; } };
            const replacement = { write(buf) { log.push('new-2:' + buf.toString()); return 0; } };
            s2._unrefTimer = function() { this._handle = replacement; };
            Socket.prototype._write.call(s2, Buffer.from('hi'), 'buffer', (e) => {
              log.push('s2:' + (e ? e.code : 'ok'));
            });

            // 3. Large-batch _writev (> len * 4096): chunk 0 swaps _handle -> chunk 1 and chunk 2 go to new handle.
            const s3 = Object.create(Socket.prototype);
            Object.defineProperty(s3, 'writableLength', { value: 20000, configurable: true });
            if (s3.writableLength !== 20000) throw new Error('s3 writableLength not set');
            const rep3 = { write(buf) { log.push('rep3:' + buf.toString()); return 0; } };
            s3._handle = {
              write(buf) {
                log.push('old3:' + buf.toString());
                s3._handle = rep3;
                return 0;
              },
            };
            s3._unrefTimer = () => {};
            Socket.prototype._writev.call(
              s3,
              [
                { chunk: Buffer.from('c0'), encoding: 'buffer' },
                { chunk: Buffer.from('c1'), encoding: 'buffer' },
                { chunk: Buffer.from('c2'), encoding: 'buffer' },
              ],
              (e) => log.push('s3:' + (e ? e.code : 'ok')),
            );

            // 4. Large-batch _writev: chunk 0 clears _handle -> stops with ERR_SOCKET_CLOSED.
            const s4 = Object.create(Socket.prototype);
            Object.defineProperty(s4, 'writableLength', { value: 20000, configurable: true });
            if (s4.writableLength !== 20000) throw new Error('s4 writableLength not set');
            s4._handle = {
              write(buf) {
                log.push('old4:' + buf.toString());
                s4._handle = null;
                return 0;
              },
            };
            s4._unrefTimer = () => {};
            Socket.prototype._writev.call(
              s4,
              [
                { chunk: Buffer.from('d0'), encoding: 'buffer' },
                { chunk: Buffer.from('d1'), encoding: 'buffer' },
                { chunk: Buffer.from('d2'), encoding: 'buffer' },
              ],
              (e) => log.push('s4:' + (e ? e.code : 'ok')),
            );

            process.stdout.write(log.join(',') + '\n');
        "#;
        let (s_on, out_on) = run_with_fast_paths(CODE, true);
        let (s_off, out_off) = run_with_fast_paths(CODE, false);
        assert_eq!(s_on, 0, "fast=true failed:\n{out_on}");
        assert_eq!(s_off, 0, "fast=false failed:\n{out_off}");
        assert_eq!(out_on, out_off);
        assert_eq!(
            out_on.trim(),
            "s1:ERR_SOCKET_CLOSED,new-2:hi,s2:ok,old3:c0,rep3:c1,rep3:c2,s3:ok,old4:d0,s4:ERR_SOCKET_CLOSED"
        );
    }

    /// Verifies handle-backed `Socket` teardown still emits `close` once even when
    /// `require('node:timers').setImmediate` is replaced with a throwing or no-op mock.
    #[test]
    fn tty_socket_close_survives_replaced_timers_export() {
        const CODE: &str = r#"
            const fs = require('node:fs');
            const os = require('node:os');
            const path = require('node:path');
            const tty = require('node:tty');
            const timers = require('node:timers');
            const Socket = Object.getPrototypeOf(tty.ReadStream);
            (async () => {
              const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-tty-close-'));
              const origImm = timers.setImmediate;
              try {
                const f1 = path.join(dir, 'a.txt');
                const f2 = path.join(dir, 'b.txt');
                const fd1 = fs.openSync(f1, 'w');
                const fd2 = fs.openSync(f2, 'w');

                // 1. Throwing setImmediate mock installed after tty init.
                const s1 = new Socket({ fd: fd1 });
                let closes1 = 0;
                const done1 = new Promise((r) => s1.on('close', () => { closes1++; r(); }));
                timers.setImmediate = () => { throw new Error('mock-imm-throw'); };
                s1.destroy();
                await done1;

                // 2. Dropping no-op setImmediate mock installed after tty init.
                const s2 = new Socket({ fd: fd2 });
                let closes2 = 0;
                const done2 = new Promise((r) => s2.on('close', () => { closes2++; r(); }));
                timers.setImmediate = () => {};
                s2.destroy();
                await done2;

                // 3. Throwing fs.closeSync getter during wrap.close still schedules 'close' once.
                const f3 = path.join(dir, 'c.txt');
                const fd3 = fs.openSync(f3, 'w');
                const origCloseSync = Object.getOwnPropertyDescriptor(fs, 'closeSync');
                let closes3 = 0;
                try {
                  const s3 = new Socket({ fd: fd3 });
                  const done3 = new Promise((r) => s3.on('close', () => { closes3++; r(); }));
                  Object.defineProperty(fs, 'closeSync', {
                    configurable: true,
                    get() { throw new Error('closeSync-getter-boom'); },
                  });
                  s3.destroy();
                  await done3;
                } finally {
                  Object.defineProperty(fs, 'closeSync', origCloseSync);
                  try { fs.closeSync(fd3); } catch {}
                }

                process.stdout.write(`sock-close ${closes1} ${closes2} ${closes3}\n`);
              } finally {
                timers.setImmediate = origImm;
                fs.rmSync(dir, { recursive: true, force: true });
              }
            })();
        "#;
        let (s, out) = run_with_fast_paths(CODE, true);
        assert_eq!(s, 0, "socket close test failed:\n{out}");
        assert_eq!(out.trim(), "sock-close 1 1 1");
    }

    /// Second-reader audit regressions for `node:tty` / `Socket`:
    /// - B2: `copy_own_enumerable` uses `CreateDataPropertyOrThrow` (no `Object.prototype` setter
    ///   invocation; own enumerable `'__proto__'` stays data property).
    /// - Items 8-12: `bytesWritten` without eager `to_number`, `pending` without boolean coercion,
    ///   `_writev` throws `TypeError` on non-object `chunks` & skips `writableLength` when `!_handle`,
    ///   `Pipe.length === 0`, `Reflect.construct(Socket, ..., Unrelated)` falls back cleanly.
    #[test]
    fn tty_audit_regressions() {
        const CODE: &str = r#"
            const fs = require('node:fs');
            const os = require('node:os');
            const path = require('node:path');
            const tty = require('node:tty');
            const Socket = Object.getPrototypeOf(tty.ReadStream);
            (async () => {
              const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-tty-audit-'));
              try {
                // B2: Object.prototype setter must NOT fire when copying Socket options,
                // and own enumerable '__proto__' must stay an own data property on opts.
                const f = path.join(dir, 's.txt');
                const fd = fs.openSync(f, 'w');
                let setterFired = 0;
                Object.defineProperty(Object.prototype, 'ep9AuditProp', {
                  configurable: true,
                  set() { setterFired++; },
                });
                let sock;
                try {
                  const opts = { fd, ep9AuditProp: 42 };
                  Object.defineProperty(opts, '__proto__', {
                    value: { evil: 1 },
                    enumerable: true,
                    configurable: true,
                    writable: true,
                  });
                  sock = new Socket(opts);
                } finally {
                  delete Object.prototype.ep9AuditProp;
                }
                const pipeLen = sock._handle.constructor.length;
                sock.destroy();
                await new Promise((r) => sock.on('close', r));

                // Item 8: Socket.prototype.bytesWritten without eager to_number coercion
                const bwGet = Object.getOwnPropertyDescriptor(Socket.prototype, 'bytesWritten').get;
                const bw1 = bwGet.call({ _bytesDispatched: Symbol('s'), writableBuffer: undefined });
                const bw2 = bwGet.call({ _bytesDispatched: undefined, writableBuffer: [] });
                const bw3 = bwGet.call({ _bytesDispatched: 5, writableBuffer: [] });

                // Item 9: Socket.prototype.pending returns `this.connecting` uncoerced
                const pendGet = Object.getOwnPropertyDescriptor(Socket.prototype, 'pending').get;
                const p1 = pendGet.call({ _handle: {}, connecting: undefined });
                const p2 = pendGet.call({ _handle: {}, connecting: 'yes' });

                // Item 10: Socket.prototype._writev throws TypeError on non-object chunks and
                // skips `writableLength` when `!_handle`.
                let wlReads = 0;
                let wvErr1 = '';
                let wvErr2 = '';
                const fakeNoHandle = {
                  _handle: null,
                  get writableLength() { wlReads++; return 999999; },
                };
                try { Socket.prototype._writev.call(fakeNoHandle, null, () => {}); } catch (e) { wvErr1 = e.name; }
                try { Socket.prototype._writev.call(fakeNoHandle, 42, () => {}); } catch (e) { wvErr2 = e.name; }

                // Item 12: Reflect.construct(Socket, [{ fd }], Unrelated) falls back cleanly.
                const f2 = path.join(dir, 's2.txt');
                const fd2 = fs.openSync(f2, 'w');
                function Unrelated() {}
                const rsUnrel = Reflect.construct(Socket, [{ fd: fd2 }], Unrelated);
                const unrelOk = rsUnrel instanceof Socket && !(rsUnrel instanceof Unrelated);
                rsUnrel.destroy();
                await new Promise((r) => rsUnrel.on('close', r));

                // Item 7: stdio_console_write removes its temporary 'error' listener even when a
                // caught RangeError's `.message` getter throws during inspection.
                const stdout = process.stdout;
                const origStdoutWrite = stdout.write;
                const errListenersBefore = stdout.listenerCount('error');
                stdout.write = () => {
                  const err = new RangeError('boom');
                  Object.defineProperty(err, 'message', {
                    get() { throw new Error('msg-getter-boom'); },
                  });
                  throw err;
                };
                let consoleErr = '';
                try {
                  console.log('hi');
                } catch (e) {
                  consoleErr = e.message;
                } finally {
                  stdout.write = origStdoutWrite;
                }
                const errListenersLeft = stdout.listenerCount('error') - errListenersBefore;

                // Item 5: wrap_close propagates uncatchable worker.terminate() from fs.closeSync.
                const { Worker } = require('node:worker_threads');
                const f3 = path.join(dir, 'term.txt');
                fs.writeFileSync(f3, '');
                const termCode = await new Promise((resolve, reject) => {
                  const w = new Worker(`
                    const fs = require('node:fs');
                    const tty = require('node:tty');
                    const { parentPort, workerData } = require('node:worker_threads');
                    const Socket = Object.getPrototypeOf(tty.ReadStream);
                    const fd = fs.openSync(workerData, 'r');
                    const s = new Socket({ fd });
                    Object.defineProperty(fs, 'closeSync', {
                      configurable: true,
                      get() {
                        parentPort.postMessage('spin');
                        for (;;) {}
                      },
                    });
                    s.destroy();
                  `, { eval: true, workerData: f3 });
                  w.on('message', () => { w.terminate().then(resolve, reject); });
                  w.on('error', reject);
                });

                process.stdout.write([
                  'tty-audit',
                  setterFired,
                  pipeLen,
                  String(bw1),
                  String(bw2),
                  String(bw3),
                  String(p1),
                  String(p2),
                  wlReads,
                  wvErr1,
                  wvErr2,
                  unrelOk,
                  consoleErr,
                  errListenersLeft,
                  termCode,
                ].join(' ') + '\n');
              } finally {
                fs.rmSync(dir, { recursive: true, force: true });
              }
            })();
        "#;
        let (s, out) = run_with_fast_paths(CODE, true);
        assert_eq!(s, 0, "tty_audit_regressions failed:\n{out}");
        assert_eq!(
            out.trim(),
            "tty-audit 0 0 undefined undefined 5 undefined yes 0 TypeError TypeError true msg-getter-boom 0 1"
        );
    }
}
