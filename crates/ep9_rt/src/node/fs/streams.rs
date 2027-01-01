// Ported for ep9 from Node.js v24.22.1 lib/internal/fs/streams.js: ReadStream, WriteStream,
// createReadStream, createWriteStream. MIT (THIRD-PARTY-LICENSE, "Node.js"):
//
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

//! `fs.ReadStream`, `fs.WriteStream`, `fs.createReadStream`, and `fs.createWriteStream` in Rust.
//!
//! ```text
//!  fs.createReadStream(p, o)  ─► StreamRec (lazy ReadStream / WriteStream, lazy util/buffer)
//!    plain new + default opts ─► new_object_from(RsInstLike, RsOptsLike) ─► Readable.call
//!    _construct               ─► untouched fs.open (Unix string): cached OpenStepFn (1 POLL)
//!                             ─► monkey-patched stream.open / custom options.fs: dynamic hook
//!    _read(n)                 ─► untouched fs.read + Buffer.allocUnsafeSlow + Buffer.prototype.copy
//!                                on regular file: cached ReadStepFn using Files::take_read_buf
//!                                (0 intermediate 64 KiB ArrayBuffers, 1 exact Buffer, 0 on EOF)
//!                             ─► custom options.fs.read / pipe / FileHandle / fast-paths-off:
//!                                exact Buffer.allocUnsafeSlow -> kFs.read -> shrink-copy path
//!    _destroy / close         ─► untouched fs.close: cached CloseStepFn (1 POLL)
//!                             ─► flush / custom options.fs.close: dynamic hook
//!  FileHandleOperations       ─► cx.await_host (zero JS async functions)
//! ```
//!
//! All replaceable hooks (`options.fs.{open,read,write,writev,close,fsync}`, `fs.{open,read,close}`,
//! `fs.{ReadStream,WriteStream}`, `stream.open =`, `stream.close =`, `Buffer.allocUnsafeSlow`,
//! `Buffer.prototype.copy`, `process.nextTick`, subclasses, getters/Proxies) are read dynamically.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, HostTable, HostTableFn, IntrinsicId, JsArray, JsKey, JsObject,
    JsResult, JsStr, Local, PropAttrs, PropertyDescriptor, Throw, WellKnownSymbol,
};

use super::super::buffer;
use super::super::errors::{self, Code, Text, Word, validate};
use super::super::{get, shared};
use super::checks::{self, Given, Options};
use super::error::{throw_uv, uv_of};
#[cfg(unix)]
use super::{FsPath, files};
use super::{front, more, parts, promises};
use crate::keep;
use crate::web::slots;

const FILE: &str = "node:internal/fs/streams";
const MAX_SAFE_F64: f64 = 9_007_199_254_740_991.0;

/// Internal `ep9:buffer` record slot indices (`node/buffer/mod.rs`), verified by unit test.
const BUF_REC_CTOR: u64 = 3;
const BUF_REC_PROTO: u64 = 21;
const BUF_REC_SLOW_FN: u64 = 22;

// ---- StreamRec layout ----------------------------------------------------------------------------

/// Slots of the per-realm internal record for `fs` streams (closure data of all stream host fns).
#[derive(Clone, Copy)]
#[repr(u64)]
enum Rec {
    Front = 0,
    More = 1,
    Keep = 2,
    FsExports = 3,
    MadeObj = 4,
    // Symbols (contiguous, initialized from SYM_NAMES)
    KIoDone = 5,
    KIsPerformingIo = 6,
    KFs = 7,
    KHandle = 8,
    // Lazy node:stream refs
    Readable = 9,
    Writable = 10,
    Finished = 11,
    // Shared methods & deprecated open noops
    ConstructFn = 12,
    OpenReadFs = 13,
    OpenWriteFs = 14,
    // Classes & prototypes (built lazily on demand)
    ReadStream = 15,
    ReadStreamProto = 16,
    WriteStream = 17,
    WriteStreamProto = 18,
    // Cached POLL step closures (zero closure allocation on hot read/open/close paths)
    #[cfg(unix)]
    OpenStepFn = 19,
    ReadStepFn = 20,
    CloseStepFn = 21,
    // Fast-path templates & prototype-epoch guard
    RsInstLike = 22,
    RsOptsLike = 23,
    RsProtoEpoch = 24,
    // Cached pristine Buffer references (populated lazily when Buffer is first needed)
    BufCtor = 25,
    OrigBufCopy = 26,
    // Realm-wide once-per-code flag for `DEP0135` (`ReadStream`/`WriteStream.prototype.open()`)
    DepWarned = 27,
    // Cached hot keys (contiguous, initialized from HOT_KEY_NAMES; cold paths use get_s/put_s)
    KeyFd = 28,
    KeyPath = 29,
    KeyFlags = 30,
    KeyMode = 31,
    KeyEnd = 32,
    KeyPos = 33,
    KeyBytesRead = 34,
    KeyFlush = 35,
    KeyOpen = 36,
    KeyRead = 37,
    KeyClose = 38,
    KeyEmit = 39,
    KeyPush = 40,
    KeyDestroyed = 41,
    KeyCopy = 42,
    KeyReady = 43,
    KeyR = 44,
    KeyPrototype = 45,
}

const REC_SLOTS: usize = Rec::KeyPrototype as usize + 1;
const SYM_NAMES: &str = "kIoDone kIsPerformingIO kFs kHandle";
const HOT_KEY_NAMES: &str = "fd path flags mode end pos bytesRead flush open read close emit push destroyed copy ready r prototype";
const OPTS_KEYS: &str = "highWaterMark autoDestroy decodeStrings windowsHandle fd fs flags mode autoClose flush start end encoding signal";

// ---- Compact non-generic helpers (minimize monomorphized `.text` growth) -------------------------

#[inline]
fn rec_get<'s>(cx: &Cx<'s>, rec: Local<'s>, slot: Rec) -> Local<'s> {
    rec.as_array()
        .and_then(|a| cx.dense_element(a, slot as u64))
        .unwrap_or(Local::undefined())
}

#[inline(never)]
fn rec_set<'s>(cx: &mut Cx<'s>, rec: Local<'s>, slot: Rec, v: Local<'s>) {
    front::put_slot(cx, rec, slot as u64, v);
}

#[inline(never)]
fn construct_f<'s>(
    cx: &mut Cx<'s>,
    f: Local<'s>,
    args: &[Local<'s>],
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.construct(f, args, nt).map(Into::into)
}

#[inline(never)]
fn anon_closure<'s>(cx: &mut Cx<'s>, f: HostFn, len: u32, data: Local<'s>) -> Local<'s> {
    cx.new_builtin_closure(f, "", len, data).into()
}

#[inline]
fn rec_key<'s>(cx: &Cx<'s>, rec: Local<'s>, slot: Rec) -> Option<Local<'s, JsKey>> {
    cx.as_key(rec_get(cx, rec, slot))
}

#[cold]
#[inline(never)]
fn missing_key<'s>(cx: &mut Cx<'s>) -> Throw {
    cx.throw_type_error("ep9_rt: missing key")
}

#[inline(never)]
fn rec_key_req<'s>(cx: &mut Cx<'s>, rec: Local<'s>, slot: Rec) -> JsResult<Local<'s, JsKey>> {
    match rec_key(cx, rec, slot) {
        Some(k) => Ok(k),
        None => Err(missing_key(cx)),
    }
}

#[inline(never)]
fn rec_obj<'s>(cx: &mut Cx<'s>, rec: Local<'s>, slot: Rec) -> JsResult<Local<'s, JsObject>> {
    match rec_get(cx, rec, slot).as_object() {
        Some(o) => Ok(o),
        None => Err(cx.throw_type_error("ep9_rt: missing internal stream object")),
    }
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
fn truthy_k<'s>(cx: &mut Cx<'s>, v: Local<'s>, k: Local<'s, JsKey>) -> JsResult<bool> {
    let val = cx.get_v(v, k)?;
    Ok(cx.to_boolean(val))
}

#[inline(never)]
fn new_str<'s>(cx: &mut Cx<'s>, s: &str) -> JsResult<Local<'s>> {
    cx.new_string(s).map(Into::into)
}

#[inline(never)]
fn get_fs_k<'s>(
    cx: &mut Cx<'s>,
    inst: Local<'s>,
    k_fs: Local<'s, JsKey>,
    k: Local<'s, JsKey>,
) -> JsResult<Local<'s>> {
    let fs_obj = cx.get_v(inst, k_fs)?;
    cx.get_v(fs_obj, k)
}

#[inline(never)]
fn get_fs_s<'s>(cx: &mut Cx<'s>, rec: Local<'s>, inst: Local<'s>, k: &str) -> JsResult<Local<'s>> {
    let k_fs = rec_key_req(cx, rec, Rec::KFs)?;
    let fs_obj = cx.get_v(inst, k_fs)?;
    cx.get_v(fs_obj, k)
}

#[cold]
#[inline(never)]
fn throw_not_fn<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<()> {
    validate::function(cx, v, name.into())
}

#[inline(never)]
fn validate_fn<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<()> {
    if v.is_callable() {
        return Ok(());
    }
    throw_not_fn(cx, v, name)
}

#[cold]
#[inline(never)]
fn add_proto_method(t: &mut HostTable, name: &'static str, len: u32, f: HostFn) {
    t.method(name, len, f)
        .named("")
        .attrs(PropAttrs::ALL)
        .constructs();
}

/// Ensures the per-realm `StreamRec` exists in `more_rec` and returns it.
fn ensure_rec<'s>(cx: &mut Cx<'s>, more_rec: Local<'s>) -> JsResult<Local<'s>> {
    let existing = more::streams_rec_slot(cx, more_rec)?;
    if existing.is_object() {
        return Ok(existing);
    }
    init_rec(cx, more_rec)
}

#[cold]
#[inline(never)]
fn init_rec<'s>(cx: &mut Cx<'s>, more_rec: Local<'s>) -> JsResult<Local<'s>> {
    let front_rec = more::front_of(cx, more_rec)?;
    let k = checks::keep(cx, front_rec)?;
    let [fs_exports] = slots(cx, front_rec, front::EXPORTS)?;

    let mut items = [Local::undefined(); REC_SLOTS];
    for (dst, v) in items
        .iter_mut()
        .zip([front_rec, more_rec, k.into(), fs_exports])
    {
        *dst = v;
    }
    if let Some(syms) = items.get_mut(Rec::KIoDone as usize..=Rec::KHandle as usize) {
        for (dst, desc) in syms.iter_mut().zip(SYM_NAMES.split(' ')) {
            let s = new_str(cx, desc)?;
            *dst = cx.new_symbol(s)?.into();
        }
    }
    if let Some(keys) = items.get_mut(Rec::KeyFd as usize..=Rec::KeyPrototype as usize) {
        for (dst, name) in keys.iter_mut().zip(HOT_KEY_NAMES.split(' ')) {
            *dst = cx.key(name).value();
        }
    }

    let rec: Local<'s> = cx.new_record(&items).into();
    // Shared `_construct` function (exact `===` identity between ReadStream and WriteStream,
    // writable `.prototype` with own `.constructor === _construct` matching Node 24.22.1).
    let construct_fn = cx.new_host_function(stream_construct, rec);
    let c_name = new_str(cx, "_construct")?;
    cx.set_function_name(construct_fn, c_name, None)?;
    cx.define_property_or_throw(
        construct_fn,
        "length",
        PropertyDescriptor::data(Local::int32(1), false, false, true),
    )?;
    rec_set(cx, rec, Rec::ConstructFn, construct_fn.into());

    more::set_streams_rec(cx, more_rec, rec);
    Ok(rec)
}

/// Ensures `node:stream` (`Readable`, `Writable`, `finished`) has been captured in `rec`.
#[inline]
fn ensure_node_stream<'s>(cx: &mut Cx<'s>, rec: Local<'s>) -> JsResult<()> {
    if !rec_get(cx, rec, Rec::Readable).is_undefined() {
        return Ok(());
    }
    load_node_stream(cx, rec)
}

#[cold]
#[inline(never)]
fn load_node_stream<'s>(cx: &mut Cx<'s>, rec: Local<'s>) -> JsResult<()> {
    let k = rec_obj(cx, rec, Rec::Keep)?;
    let stream_mod = get(cx, k, "node:stream")?;
    // Read all three exports before publishing any slot so a throwing getter on `Writable` or
    // `finished` never leaves `Rec::Readable` set with the remaining slots still undefined.
    let readable = get_s(cx, stream_mod, "Readable")?;
    let writable = get_s(cx, stream_mod, "Writable")?;
    let finished = get_s(cx, stream_mod, "finished")?;
    rec_set(cx, rec, Rec::Readable, readable);
    rec_set(cx, rec, Rec::Writable, writable);
    rec_set(cx, rec, Rec::Finished, finished);
    Ok(())
}

// ---- Lazy deprecated `open()` (`DEP0135`) without eager `node:util` load -------------------------

fn open_noop<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(nt_obj) = nt.as_object() {
        return Ok(cx
            .ordinary_create_from_constructor(nt_obj, IntrinsicId::ObjectPrototype)?
            .into());
    }
    Ok(Local::undefined())
}

/// Makes a constructible `deprecated` function with the exact Node 24.22.1 `util.deprecate` shape
/// (`name: "deprecated"`, `length: 0`, `[[Prototype]] === noop`, writable `.prototype === noop.prototype`
/// with own `.constructor === noop`), emitting `DEP0135` with `args.callee()` as `emitWarning`'s
/// `ctor` without eagerly loading `node:util`.
#[cold]
#[inline(never)]
fn make_deprecated_open<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    is_write: bool,
) -> JsResult<Local<'s>> {
    let noop = cx.new_host_function(open_noop, Local::undefined());
    let noop_proto = get_s(cx, noop.into(), "prototype")?;
    // state = [rec, noop, is_write_bool, warned_this_bool]
    let state = cx.new_record(&[
        rec,
        noop.into(),
        Local::boolean(is_write),
        Local::boolean(false),
    ]);
    let dep = cx.new_host_function(open_deprecated, state);
    let dep_name = new_str(cx, "deprecated")?;
    cx.set_function_name(dep, dep_name, None)?;
    cx.define_property_or_throw(
        dep,
        "prototype",
        PropertyDescriptor::data(noop_proto, true, false, false),
    )?;
    cx.set_prototype_of(dep, noop)?;
    Ok(dep.into())
}

#[cold]
#[inline(never)]
fn open_deprecated<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let callee = args.callee();
    let state = cx.closure_data(callee);
    let [rec, noop, is_write_v, warned_v] = slots(cx, state, 0)?;
    if let Some(nt_obj) = nt.as_object() {
        let _ = cx.get_prototype_from_constructor(nt_obj, IntrinsicId::ObjectPrototype)?;
    }
    let k = rec_obj(cx, rec, Rec::Keep)?;
    let proc_obj = get(cx, k, "node:process")?;
    let no_dep = get_s(cx, proc_obj, "noDeprecation")?;
    if !cx.to_boolean(no_dep) && warned_v.as_bool() != Some(true) {
        front::put_slot(cx, state, 3, Local::boolean(true));
        if rec_get(cx, rec, Rec::DepWarned).as_bool() != Some(true) {
            let msg = if is_write_v.as_bool() == Some(true) {
                "WriteStream.prototype.open() is deprecated"
            } else {
                "ReadStream.prototype.open() is deprecated"
            };
            let msg_s = new_str(cx, msg)?;
            let kind_s = new_str(cx, "DeprecationWarning")?;
            let code_s = new_str(cx, "DEP0135")?;
            call_m(
                cx,
                proc_obj,
                "emitWarning",
                &[msg_s, kind_s, code_s, callee.into()],
            )?;
            rec_set(cx, rec, Rec::DepWarned, Local::boolean(true));
        }
    }
    if nt.is_object() {
        construct_f(cx, noop, &[], nt)
    } else {
        call_f(cx, noop, this, &[])
    }
}

// ---- Class builders (ReadStream & WriteStream, built lazily and independently) -------------------

#[cold]
fn read_stream_class_table(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("ReadStream", 2, read_stream_ctor);
}

#[cold]
fn read_stream_proto_table(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    t.item("open", Rec::OpenReadFs as u32).attrs(all);
    t.item("_construct", Rec::ConstructFn as u32).attrs(all);
    add_proto_method(t, "_read", 1, rs_read);
    add_proto_method(t, "_destroy", 2, stream_destroy);
    add_proto_method(t, "close", 1, rs_close);
    t.getter("pending", stream_get_pending)
        .named("get")
        .attrs(PropAttrs::CONFIGURABLE);
}

#[cold]
fn write_stream_class_table(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("WriteStream", 2, write_stream_ctor);
}

#[cold]
fn write_stream_proto_table(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    t.item("open", Rec::OpenWriteFs as u32).attrs(all);
    t.item("_construct", Rec::ConstructFn as u32).attrs(all);
    add_proto_method(t, "_write", 3, ws_write);
    add_proto_method(t, "_writev", 2, ws_writev);
    add_proto_method(t, "_destroy", 2, stream_destroy);
    add_proto_method(t, "close", 1, ws_close);
    // `WriteStream.prototype.destroySoon = WriteStream.prototype.end` (set right after table)
    t.getter("pending", stream_get_pending)
        .named("get")
        .attrs(PropAttrs::CONFIGURABLE);
}

#[cold]
#[inline(never)]
fn auto_close_accessors<'s>(
    cx: &mut Cx<'s>,
    proto: Local<'s, JsObject>,
    rec: Local<'s>,
    get_fn: HostFn,
    set_fn: HostFn,
) -> JsResult<()> {
    let get = cx.new_builtin_closure(get_fn, "get", 0, rec);
    let set = cx.new_builtin_closure(set_fn, "set", 1, rec);
    let desc = PropertyDescriptor {
        value: None,
        get: Some(get.into()),
        set: Some(set.into()),
        writable: None,
        enumerable: Some(false),
        configurable: Some(false),
    };
    cx.define_property_or_throw(proto, "autoClose", desc)
}

#[inline]
fn ensure_stream_class<'s>(cx: &mut Cx<'s>, rec: Local<'s>, is_write: bool) -> JsResult<Local<'s>> {
    let slot = if is_write {
        Rec::WriteStream
    } else {
        Rec::ReadStream
    };
    let cls = rec_get(cx, rec, slot);
    if cls.is_object() {
        return Ok(cls);
    }
    build_stream_class(cx, rec, is_write)
}

struct StreamClassSpec {
    open_slot: Rec,
    base_slot: Rec,
    cls_slot: Rec,
    proto_slot: Rec,
    cls_tbl: HostTableFn,
    proto_tbl: HostTableFn,
    get_ac: HostFn,
    set_ac: HostFn,
}

#[cold]
#[inline(never)]
fn build_stream_class<'s>(cx: &mut Cx<'s>, rec: Local<'s>, is_write: bool) -> JsResult<Local<'s>> {
    ensure_node_stream(cx, rec)?;
    let spec = if is_write {
        StreamClassSpec {
            open_slot: Rec::OpenWriteFs,
            base_slot: Rec::Writable,
            cls_slot: Rec::WriteStream,
            proto_slot: Rec::WriteStreamProto,
            cls_tbl: write_stream_class_table,
            proto_tbl: write_stream_proto_table,
            get_ac: ws_get_auto_close,
            set_ac: ws_set_auto_close,
        }
    } else {
        StreamClassSpec {
            open_slot: Rec::OpenReadFs,
            base_slot: Rec::Readable,
            cls_slot: Rec::ReadStream,
            proto_slot: Rec::ReadStreamProto,
            cls_tbl: read_stream_class_table,
            proto_tbl: read_stream_proto_table,
            get_ac: rs_get_auto_close,
            set_ac: rs_set_auto_close,
        }
    };

    let Some(base) = rec_get(cx, rec, spec.base_slot).as_function() else {
        return Err(cx.throw_type_error("ep9_rt: stream base is not a function"));
    };
    let cls = cx.new_host_class(spec.cls_tbl, rec, Some(base))?;
    let proto = get_s(cx, cls.into(), "prototype")?
        .as_object()
        .ok_or_else(|| cx.throw_type_error("ep9_rt: stream class has no prototype"))?;
    auto_close_accessors(cx, proto, rec, spec.get_ac, spec.set_ac)?;

    // Read inherited `Writable.prototype.end` *before* mutating any `rec` slot so a reentrant
    // getter cannot overwrite `OpenWriteFs` out from under this class.
    let end_fn = if is_write {
        let f = get_s(cx, proto.into(), "end")?;
        let existing = rec_get(cx, rec, spec.cls_slot);
        if existing.is_object() {
            return Ok(existing);
        }
        Some(f)
    } else {
        None
    };

    // Zero user JS runs between publishing `open_slot` and publishing `cls_slot`/`proto_slot`.
    let open_fn = make_deprecated_open(cx, rec, is_write)?;
    rec_set(cx, rec, spec.open_slot, open_fn);
    cx.define_host_members(proto, spec.proto_tbl, rec)?;
    if let Some(end_fn) = end_fn {
        // Node order: `destroySoon` comes BEFORE `pending` on `WriteStream.prototype`.
        let pending_desc = cx.get_own_property(proto, "pending")?;
        cx.delete_property_or_throw(proto, "pending")?;
        def_s(cx, proto, "destroySoon", end_fn)?;
        if let Some(desc) = pending_desc {
            cx.define_property_or_throw(proto, "pending", desc)?;
        }
    }

    rec_set(cx, rec, spec.cls_slot, cls.into());
    rec_set(cx, rec, spec.proto_slot, proto.into());
    let more_rec = rec_get(cx, rec, Rec::More);
    more::link_stream_light(cx, more_rec, is_write)?;
    Ok(cls.into())
}

// ---- Public entry points called by `more.rs` -----------------------------------------------------

/// Returns the already-built `ReadStream` (`is_write == false`) or `WriteStream` (`true`), or
/// `None` if that class has not been built yet.
pub(super) fn built_class_if_ready<'s>(
    cx: &Cx<'s>,
    more_rec: Local<'s>,
    is_write: bool,
) -> Option<Local<'s>> {
    let rec = more::streams_rec_slot(cx, more_rec).ok()?;
    if !rec.is_object() {
        return None;
    }
    let slot = if is_write {
        Rec::WriteStream
    } else {
        Rec::ReadStream
    };
    let cls = rec_get(cx, rec, slot);
    cls.is_object().then_some(cls)
}

/// Loads `ReadStream` (`is_write == false`) or `WriteStream` (`true`) on demand for the lazy Proxy
/// in `more.rs`.
pub(super) fn load_class<'s>(
    cx: &mut Cx<'s>,
    more_rec: Local<'s>,
    is_write: bool,
) -> JsResult<Local<'s>> {
    let rec = ensure_rec(cx, more_rec)?;
    ensure_stream_class(cx, rec, is_write)
}

/// Builds the compatibility object returned by `more::streams()` (used by `fs/handle.rs`).
#[inline(never)]
pub(super) fn make_made<'s>(cx: &mut Cx<'s>, more_rec: Local<'s>) -> JsResult<Local<'s>> {
    let rec = ensure_rec(cx, more_rec)?;
    let existing = rec_get(cx, rec, Rec::MadeObj);
    if existing.is_object() {
        return Ok(existing);
    }
    let rs = ensure_stream_class(cx, rec, false)?;
    let ws = ensure_stream_class(cx, rec, true)?;

    let classes = cx.new_object();
    def_s(cx, classes, "ReadStream", rs)?;
    def_s(cx, classes, "WriteStream", ws)?;

    let written_rs = more::written_stream_class(cx, more_rec, false)?;
    let written_ws = more::written_stream_class(cx, more_rec, true)?;
    let cur_rs = if cx.to_boolean(written_rs) {
        written_rs
    } else {
        rs
    };
    let cur_ws = if cx.to_boolean(written_ws) {
        written_ws
    } else {
        ws
    };

    let made = cx.new_object();
    for (k, v) in [
        ("classes", classes.into()),
        ("ReadStream", cur_rs),
        ("WriteStream", cur_ws),
        ("FileReadStream", rs),
        ("FileWriteStream", ws),
    ] {
        def_s(cx, made, k, v)?;
    }
    rec_set(cx, rec, Rec::MadeObj, made.into());
    Ok(made.into())
}

/// Keeps `MadeObj.ReadStream` / `MadeObj.WriteStream` in sync if `MadeObj` already exists.
pub(super) fn sync_written<'s>(
    cx: &mut Cx<'s>,
    more_rec: Local<'s>,
    is_write: bool,
    val: Local<'s>,
) -> JsResult<()> {
    let rec = more::streams_rec_slot(cx, more_rec)?;
    if !rec.is_object() {
        return Ok(());
    }
    if let Some(to) = rec_get(cx, rec, Rec::MadeObj).as_object() {
        let name = if is_write {
            "WriteStream"
        } else {
            "ReadStream"
        };
        put_s(cx, to.into(), name, val)?;
    }
    Ok(())
}

/// `fs.createReadStream(path, options)` (constructible host function; closure data = `more_rec`).
pub(super) fn host_create_read_stream<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    host_create_stream(cx, args, false)
}

/// `fs.createWriteStream(path, options)` (constructible host function; closure data = `more_rec`).
pub(super) fn host_create_write_stream<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    host_create_stream(cx, args, true)
}

#[inline(never)]
fn host_create_stream<'s>(cx: &mut Cx<'s>, args: Args<'s>, is_write: bool) -> JsResult<Local<'s>> {
    let more_rec = cx.closure_data(args.callee());
    let path = args.get(0);
    let options = args.get(1);
    let rec = ensure_rec(cx, more_rec)?;
    let orig = ensure_stream_class(cx, rec, is_write)?;
    let light = more::light_stream_slot(cx, more_rec, is_write)?;
    let written = more::written_stream_class(cx, more_rec, is_write)?;
    if cx.to_boolean(written) && !written.is_same_bits(&orig) && !written.is_same_bits(&light) {
        return construct_f(cx, written, &[path, options], written);
    }
    // Honor a lazy class Proxy (`more.rs`) when `fs.ReadStream` / `fs.WriteStream` was accessed before
    // the first factory call (so replacing `fs.ReadStream.prototype = ...` on the proxy is seen).
    let exposed = if light.is_object() { light } else { orig };
    if !is_write {
        let proto_ok = if exposed.is_same_bits(&orig) {
            true
        } else {
            let k_proto = rec_key_req(cx, rec, Rec::KeyPrototype)?;
            let rs_proto = rec_get(cx, rec, Rec::ReadStreamProto);
            get_k(cx, exposed, k_proto)?.is_same_bits(&rs_proto)
        };
        if proto_ok && let Some(inst) = try_fast_new_read_stream(cx, rec, path, options)? {
            return Ok(inst);
        }
    }
    construct_f(cx, exposed, &[path, options], exposed)
}

// ---- Fast-path guards & templates for `ReadStream` -----------------------------------------------

/// Returns `true` when `Object.prototype` has no own enumerable properties and none of the stream
/// option keys.
#[cold]
#[inline(never)]
fn check_opts_proto_clean<'s>(cx: &mut Cx<'s>) -> JsResult<bool> {
    let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let names = cx.own_enumerable(obj_proto, ep9_vm::OwnKind::Keys)?;
    if !names.is_some_and(|n| cx.array_length(n) == Some(0)) {
        return Ok(false);
    }
    for opt_key in OPTS_KEYS.split(' ') {
        let k = cx.key(opt_key);
        if !cx.reads_undefined(obj_proto, k) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Returns `true` when `ReadStream.prototype`, `Object.prototype`, `Readable.prototype`,
/// `Stream.prototype`, and `EventEmitter.prototype` have no setters or `Symbol.hasInstance`
/// overrides that could intercept `ReadStream` construction or default options.
#[inline]
fn is_rs_proto_safe<'s>(cx: &mut Cx<'s>, rec: Local<'s>) -> JsResult<bool> {
    let Some(now) = cx.prototype_changes() else {
        return Ok(false);
    };
    // Assigning `ReadStream.prototype = customProto` is an own write on `ReadStream` and does not
    // bump `prototype_changes()`, so always verify live `ReadStream.prototype === saved_proto`.
    let Some(rs_ctor) = rec_get(cx, rec, Rec::ReadStream).as_object() else {
        return Ok(false);
    };
    let rs_proto = rec_get(cx, rec, Rec::ReadStreamProto);
    let Some(k_proto) = rec_key(cx, rec, Rec::KeyPrototype) else {
        return Ok(false);
    };
    if !cx.own_is(rs_ctor, k_proto, rs_proto) {
        return Ok(false);
    }
    let now_val = Local::number(f64::from(now));
    if rec_get(cx, rec, Rec::RsProtoEpoch).is_same_bits(&now_val) {
        return Ok(true);
    }
    check_rs_proto_safe(cx, rec)
}

#[cold]
#[inline(never)]
fn check_rs_proto_safe<'s>(cx: &mut Cx<'s>, rec: Local<'s>) -> JsResult<bool> {
    let rs_ctor = rec_obj(cx, rec, Rec::ReadStream)?;
    let str_proto = cx.intrinsic(IntrinsicId::StringPrototype);
    // Mark both `String.prototype` and `ReadStream` as prototypes *before* reading
    // `cx.prototype_changes()` so any later mutation to either invalidates `Rec::RsProtoEpoch`.
    let _ = cx.new_object_with_proto(str_proto);
    let _ = cx.new_object_with_proto(rs_ctor);
    let Some(now) = cx.prototype_changes() else {
        return Ok(false);
    };
    let now_val = Local::number(f64::from(now));

    if !check_opts_proto_clean(cx)? {
        return Ok(false);
    }
    let rs_proto = rec_obj(cx, rec, Rec::ReadStreamProto)?;
    let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);

    // Check none of the ReadStream instance keys have setters anywhere up `ReadStream.prototype`.
    let k_start = cx.key("start");
    let mut keys = [k_start; 10];
    let slots_10: [Option<Rec>; 10] = [
        Some(Rec::KeyFd),
        Some(Rec::KFs),
        Some(Rec::KeyPath),
        Some(Rec::KeyFlags),
        Some(Rec::KeyMode),
        None,
        Some(Rec::KeyEnd),
        Some(Rec::KeyPos),
        Some(Rec::KeyBytesRead),
        Some(Rec::KIsPerformingIo),
    ];
    for (dst, slot) in keys.iter_mut().zip(slots_10) {
        if let Some(s) = slot {
            *dst = rec_key_req(cx, rec, s)?;
        }
        if !cx.reads_undefined(rs_proto, *dst) {
            return Ok(false);
        }
    }

    // Walk `ReadStream`'s full prototype chain up to `Function.prototype` checking for own
    // `Symbol.hasInstance` overrides (covering `ReadStream`, `Readable`, `Stream`, `EventEmitter`,
    // and any inserted prototypes) and verify `Function.prototype[Symbol.hasInstance]` is unmodified.
    let has_inst = cx.well_known_symbol(WellKnownSymbol::HAS_INSTANCE);
    let fn_proto = cx.intrinsic(IntrinsicId::FunctionPrototype);
    let mut cur = rs_ctor;
    let mut reached_fn_proto = false;
    for _ in 0..16 {
        if cur.is_same_bits(&fn_proto) {
            reached_fn_proto = true;
            break;
        }
        if cx.is_proxy(cur) {
            return Ok(false);
        }
        if cx.has_own_property(cur, has_inst)? {
            return Ok(false);
        }
        let next = cx.get_prototype_of(cur)?;
        let Some(next_obj) = next.as_object() else {
            break;
        };
        cur = next_obj;
    }
    if !reached_fn_proto {
        return Ok(false);
    }
    let fn_has_inst_ok = cx.get_own_property(fn_proto, has_inst)?.is_some_and(|d| {
        d.get.is_none() && d.writable == Some(false) && d.configurable == Some(false)
    });
    if !fn_has_inst_ok {
        return Ok(false);
    }
    if cx
        .get_own_property(fn_proto, "call")?
        .is_some_and(|d| d.get.is_some())
    {
        return Ok(false);
    }
    // Check `String.prototype` has no `href` (so plain strings are never treated as URLs).
    if !is_plain_string_proto(cx)? {
        return Ok(false);
    }

    // Ensure templates exist.
    if !rec_get(cx, rec, Rec::RsInstLike).is_object() {
        let u = Local::undefined();
        let vals = [
            Local::null(),
            u,
            u,
            u,
            Local::int32(0o666),
            u,
            Local::number(f64::INFINITY),
            u,
            Local::int32(0),
            Local::boolean(false),
        ];
        let mut pairs = [(k_start, u); 10];
        for ((dst, k), v) in pairs.iter_mut().zip(keys).zip(vals) {
            *dst = (k, v);
        }
        let inst_like = cx.new_template(rs_proto, &pairs);
        rec_set(cx, rec, Rec::RsInstLike, inst_like.into());

        let opts_pairs = [
            (cx.key("highWaterMark"), Local::int32(64 * 1024)),
            (cx.key("autoDestroy"), Local::boolean(true)),
        ];
        let opts_like = cx.new_template(obj_proto, &opts_pairs);
        rec_set(cx, rec, Rec::RsOptsLike, opts_like.into());
    }
    rec_set(cx, rec, Rec::RsProtoEpoch, now_val);
    Ok(true)
}

/// Fast path for `new ReadStream(path, undefined)` when `path` is a plain string with no NUL and
/// prototypes are unmodified.
#[inline(never)]
fn try_fast_new_read_stream<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    path: Local<'s>,
    options: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    if !options.is_undefined() || !path.is_string() || !is_rs_proto_safe(cx, rec)? {
        return Ok(None);
    }
    let Some(s) = path.as_string() else {
        return Ok(None);
    };
    let flat = cx.flatten(s)?;
    let has_nul = match cx.json_units(flat) {
        JsStr::Latin1(u) => u.contains(&0),
        JsStr::Utf16(u) => u.contains(&0),
    };
    if has_nul {
        return Ok(None);
    }
    let fs_exports = rec_get(cx, rec, Rec::FsExports);
    // Require side-effect-free callable own data properties for `fs.{open,read,close}` before
    // taking the template fast path; getters or missing functions route through the full ctor.
    for slot in [Rec::KeyOpen, Rec::KeyRead, Rec::KeyClose] {
        let Some(k) = rec_key(cx, rec, slot) else {
            return Ok(None);
        };
        let Some(f) = cx.own_prop(fs_exports, k) else {
            return Ok(None);
        };
        if !f.is_callable() {
            return Ok(None);
        }
    }

    let (Some(inst_like), Some(opts_like)) = (
        rec_get(cx, rec, Rec::RsInstLike).as_object(),
        rec_get(cx, rec, Rec::RsOptsLike).as_object(),
    ) else {
        return Ok(None);
    };
    let flags_r = rec_get(cx, rec, Rec::KeyR);
    let inst_vals: [Local<'s>; 10] = [
        Local::null(),
        fs_exports,
        path,
        flags_r,
        Local::int32(0o666),
        Local::undefined(),
        Local::number(f64::INFINITY),
        Local::undefined(),
        Local::int32(0),
        Local::boolean(false),
    ];
    let Some(inst) = cx.new_object_from(inst_like, &inst_vals) else {
        return Ok(None);
    };
    let Some(opts) =
        cx.new_object_from(opts_like, &[Local::int32(64 * 1024), Local::boolean(true)])
    else {
        return Ok(None);
    };
    let readable = rec_get(cx, rec, Rec::Readable);
    call_f(cx, readable, inst.into(), &[opts.into()])?;
    Ok(Some(inst.into()))
}

// ---- Common validation, constructor & options helpers --------------------------------------------

enum CtorTarget<'s> {
    Done(Local<'s>),
    Init(Local<'s>),
}

#[inline(never)]
fn ctor_setup_inst<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    ctor: Local<'s>,
    nt: Local<'s>,
    path: Local<'s>,
    options_arg: Local<'s>,
) -> JsResult<CtorTarget<'s>> {
    let inst = if let Some(nt_obj) = nt.as_object() {
        cx.ordinary_create_from_constructor(nt_obj, IntrinsicId::ObjectPrototype)?
            .into()
    } else {
        this
    };
    if !cx.instance_of(inst, ctor)? {
        let built = construct_f(cx, ctor, &[path, options_arg], ctor)?;
        return Ok(CtorTarget::Done(built));
    }
    Ok(CtorTarget::Init(inst))
}

/// Node's `copyObject(getOptions(options, kEmptyObject))` preserving exact trap/getter order.
#[inline(never)]
fn copy_stream_options<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    v: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let front_rec = rec_get(cx, rec, Rec::Front);
    if v.is_undefined_or_null() || v.is_callable() {
        return Ok(cx.new_object());
    }
    let got = if v.is_string() {
        let o = cx.new_object();
        def_s(cx, o, "encoding", v)?;
        checks::verify(cx, front_rec, &Options::Given(o))?;
        o.into()
    } else if let Some(o) = v.as_object() {
        checks::verify(cx, front_rec, &Options::Given(o))?;
        o.into()
    } else {
        return Err(checks::invalid_arg_type(
            cx,
            front_rec,
            "options",
            &["string", "Object"],
            v,
        ));
    };
    checks::copy_object(cx, got)
}

/// True when `String.prototype` (and `Object.prototype`) have no `href`, so `checks::given_path`
/// will never rewrite a plain string via `fileURLToPath`.
#[inline(never)]
fn is_plain_string_proto<'s>(cx: &mut Cx<'s>) -> JsResult<bool> {
    let href = cx.key("href");
    let str_proto = cx.intrinsic(IntrinsicId::StringPrototype);
    let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    Ok(cx.get_prototype_of(str_proto)?.is_same_bits(&obj_proto)
        && !cx.has_own_property(str_proto, href)?
        && cx.reads_undefined(obj_proto, href))
}

/// Validates `path` for `ReadStream` / `WriteStream`, preserving `Buffer` and `Uint8Array`
/// identity (matching Node 24.22.1: `rs.path === buf`).
#[inline(never)]
fn validated_stream_path<'s>(cx: &mut Cx<'s>, rec: Local<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    let front_rec = rec_get(cx, rec, Rec::Front);
    // Check before `given_path` so even a one-shot `String.prototype.href` getter that removes
    // itself still yields the URL-converted path rather than the literal string.
    let plain_str = v.is_string() && is_plain_string_proto(cx)?;
    match checks::given_path(cx, front_rec, v, "path")? {
        Given::Bytes(view) => Ok(view),
        Given::Text(os) => {
            if plain_str {
                Ok(v)
            } else {
                parts::exact(cx, front_rec, &os)
            }
        }
    }
}

#[cold]
#[inline(never)]
fn refuse_windows_handle<'s>(cx: &mut Cx<'s>, options: Local<'s, JsObject>) -> JsResult<()> {
    let fd = get_s(cx, options.into(), "fd")?;
    if !fd.is_undefined_or_null() {
        return Err(errors::throw_with(
            cx,
            Code::IncompatibleOptionPair,
            &["windowsHandle", "fd"],
        ));
    }
    if !cfg!(windows) {
        return Err(errors::throw_with(
            cx,
            Code::FeatureUnavailableOnPlatform,
            &["windowsHandle"],
        ));
    }
    Err(cx.throw_error(
        ErrorKind::Error,
        "ep9_rt has no option windowsHandle of the streams of node:fs yet",
    ))
}

#[inline(never)]
fn ctor_init_fd<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    inst: Local<'s>,
    options: Local<'s, JsObject>,
    path: Local<'s>,
    default_flags: Local<'s>,
) -> JsResult<()> {
    let k_fd = rec_key_req(cx, rec, Rec::KeyFd)?;
    let k_fs = rec_key_req(cx, rec, Rec::KFs)?;
    let k_open = rec_key_req(cx, rec, Rec::KeyOpen)?;
    let opts_v: Local<'s> = options.into();

    if get_s(cx, opts_v, "fd")?.is_undefined_or_null() {
        put_k(cx, inst, k_fd, Local::null())?;
        let opts_fs = get_s(cx, opts_v, "fs")?;
        let fs_val = if cx.to_boolean(opts_fs) {
            opts_fs
        } else {
            rec_get(cx, rec, Rec::FsExports)
        };
        put_k(cx, inst, k_fs, fs_val)?;
        let open_fn = get_fs_k(cx, inst, k_fs, k_open)?;
        validate_fn(cx, open_fn, "options.fs.open")?;

        let validated_path = validated_stream_path(cx, rec, path)?;
        put_s(cx, inst, "path", validated_path)?;
        let flags_v = get_s(cx, opts_v, "flags")?;
        let flags_val = if flags_v.is_undefined() {
            default_flags
        } else {
            // Match JS ternary `options.flags === undefined ? default : options.flags` when
            // `flags` is an inherited getter on `options`.
            get_s(cx, opts_v, "flags")?
        };
        put_s(cx, inst, "flags", flags_val)?;
        let mode_v = get_s(cx, opts_v, "mode")?;
        let mode_val = if mode_v.is_undefined() {
            Local::int32(0o666)
        } else {
            get_s(cx, opts_v, "mode")?
        };
        put_s(cx, inst, "mode", mode_val)?;
    } else {
        let front_rec = rec_get(cx, rec, Rec::Front);
        let imported = import_fd(cx, rec, inst, options)?;
        let valid_fd = checks::validated_fd(cx, front_rec, imported)?;
        put_k(cx, inst, k_fd, Local::int32(valid_fd))?;
    }

    let auto_close = get_s(cx, opts_v, "autoClose")?;
    let auto_destroy = if auto_close.is_undefined() {
        Local::boolean(true)
    } else {
        get_s(cx, opts_v, "autoClose")?
    };
    put_s(cx, opts_v, "autoDestroy", auto_destroy)?;
    Ok(())
}

#[inline(never)]
fn init_start_pos<'s>(cx: &mut Cx<'s>, inst: Local<'s>) -> JsResult<()> {
    let cur_start = get_s(cx, inst, "start")?;
    if !cur_start.is_undefined() {
        validate::integer(cx, cur_start, "start".into(), (0.0, MAX_SAFE_F64))?;
        let cur_start = get_s(cx, inst, "start")?;
        put_s(cx, inst, "pos", cur_start)?;
    }
    Ok(())
}

#[cold]
#[inline(never)]
fn call_handle_sym<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    handle: Local<'s>,
    sym_name: &str,
) -> JsResult<()> {
    let more_rec = rec_get(cx, rec, Rec::More);
    if let Some(handles) = more::handles(cx, more_rec)? {
        let sym = get_s(cx, handles, sym_name)?;
        let key = cx.to_property_key(sym)?;
        let f = get_k(cx, handle, key)?;
        call_f(cx, f, handle, &[])?;
    }
    Ok(())
}

#[cold]
#[inline(never)]
fn import_fd<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    stream: Local<'s>,
    options: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let opts_v: Local<'s> = options.into();
    let fd = get_s(cx, opts_v, "fd")?;
    let k_fs = rec_key_req(cx, rec, Rec::KFs)?;
    if fd.is_number() {
        let opts_fs = get_s(cx, opts_v, "fs")?;
        let fs_val = if cx.to_boolean(opts_fs) {
            opts_fs
        } else {
            rec_get(cx, rec, Rec::FsExports)
        };
        put_k(cx, stream, k_fs, fs_val)?;
        return Ok(fd);
    }
    let front_rec = rec_get(cx, rec, Rec::Front);
    if fd.is_object() && !fd.is_callable() && more::is_file_handle(cx, front_rec, fd)? {
        if truthy_s(cx, opts_v, "fs")? {
            return Err(errors::throw_with(
                cx,
                Code::MethodNotImplemented,
                &["FileHandle with fs"],
            ));
        }
        let k_handle = rec_key_req(cx, rec, Rec::KHandle)?;
        put_k(cx, stream, k_handle, fd)?;
        let ops = make_file_handle_ops(cx, rec, fd)?;
        put_k(cx, stream, k_fs, ops)?;
        call_handle_sym(cx, rec, fd, "kRef")?;

        let on_close_state = cx.new_record(&[stream]);
        let on_close = anon_closure(cx, fh_on_handle_close, 0, on_close_state.into());
        let close_s = new_str(cx, "close")?;
        call_m(cx, fd, "on", &[close_s, on_close])?;
        return get_s(cx, fd, "fd");
    }
    let expected: [Word<'_>; 2] = ["number".into(), "FileHandle".into()];
    Err(errors::invalid_arg_type(
        cx,
        &"options.fd".into(),
        &expected,
        fd,
    ))
}

fn fh_on_handle_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [stream] = slots(cx, data, 0)?;
    call_m(cx, stream, "close", &[])
}

// ---- `FileHandleOperations` via `cx.await_host` (zero JS async functions) ------------------------

const FH_KIND_VOID: i32 = 0;
const FH_KIND_READ: i32 = 1;
const FH_KIND_WRITE: i32 = 2;
const FH_KIND_WRITEV: i32 = 3;

#[cold]
fn fh_ops_table(t: &mut HostTable) {
    t.file(FILE);
    let all = PropAttrs::ALL;
    let rows: [(&'static str, u32, HostFn); 6] = [
        ("open", 0, fh_op_open),
        ("close", 2, fh_op_close),
        ("fsync", 2, fh_op_fsync),
        ("read", 6, fh_op_read),
        ("write", 6, fh_op_write),
        ("writev", 4, fh_op_writev),
    ];
    for (name, len, f) in rows {
        t.method(name, len, f).attrs(all);
    }
}

#[cold]
#[inline(never)]
fn make_file_handle_ops<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    handle: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.new_record(&[rec, handle]);
    let obj = cx.new_object();
    cx.define_host_members(obj, fh_ops_table, data)?;
    Ok(obj.into())
}

fn fh_op_open<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(errors::throw_with(
        cx,
        Code::MethodNotImplemented,
        &["open()"],
    ))
}

#[inline(never)]
fn fh_dispatch<'s>(
    cx: &mut Cx<'s>,
    kind: i32,
    handle: Local<'s>,
    method: &str,
    call_args: &[Local<'s>],
    cb: Local<'s>,
    extra: Local<'s>,
) -> JsResult<Local<'s>> {
    // state = [kind, cb, extra, forced_rejected_bool, forced_err]
    let state = cx.new_record(&[
        Local::int32(kind),
        cb,
        extra,
        Local::boolean(false),
        Local::undefined(),
    ]);
    let promise_or_val = match call_m(cx, handle, method, call_args) {
        Ok(v) => v,
        Err(t) => {
            // Route synchronous method throws directly through `await_host(undefined)` without
            // creating a synthetic rejected Promise (which could leak an unhandled rejection if
            // `Promise.prototype.constructor` also throws).
            let e = cx.catch_exception(t)?;
            front::put_slot(cx, state.into(), 3, Local::boolean(true));
            front::put_slot(cx, state.into(), 4, e);
            cx.await_host(Local::undefined(), fh_settle, state)?;
            return Ok(Local::undefined());
        }
    };
    if let Err(t) = cx.await_host(promise_or_val, fh_settle, state) {
        let e = cx.catch_exception(t)?;
        // Enqueue `fh_settle` directly via `await_host(undefined)` (primitive: never reads
        // `Promise.prototype.constructor` or `.then`, so a throwing inherited `constructor`
        // accessor can never escape or strand `kIsPerformingIO`).
        front::put_slot(cx, state.into(), 3, Local::boolean(true));
        front::put_slot(cx, state.into(), 4, e);
        cx.await_host(Local::undefined(), fh_settle, state)?;
    }
    Ok(Local::undefined())
}

fn fh_settle<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
    got: Local<'s>,
    rejected: bool,
) -> JsResult<()> {
    if let Err(t) = fh_settle_body(cx, state, got, rejected) {
        let err = cx.catch_exception(t)?;
        // Match JS `(async () => work())().then(result, cb)`: a throw inside the callback or
        // result property access rejects the derived promise (`unhandledRejection`) rather than
        // escaping `await_host` as an `uncaughtException`.
        let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
        let derived = cx.new_promise(proto);
        cx.reject_promise(derived, err);
    }
    Ok(())
}

#[inline(never)]
fn fh_settle_body<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
    got: Local<'s>,
    rejected: bool,
) -> JsResult<()> {
    let [kind_v, cb, extra, forced_rej, forced_err] = slots(cx, state, 0)?;
    let (got, rejected) = if forced_rej.as_bool() == Some(true) {
        (forced_err, true)
    } else {
        (got, rejected)
    };
    let kind = kind_v.as_int32().unwrap_or(FH_KIND_VOID);
    let u = Local::undefined();
    if kind == FH_KIND_VOID {
        if rejected {
            call_f(cx, cb, u, &[got])?;
        } else {
            call_f(cx, cb, u, &[])?;
        }
        return Ok(());
    }
    if rejected {
        call_f(cx, cb, u, &[got, Local::int32(0), extra])?;
        return Ok(());
    }
    let (bytes_k, data_k) = match kind {
        FH_KIND_READ => ("bytesRead", "buffer"),
        FH_KIND_WRITE => ("bytesWritten", "buffer"),
        _ => ("bytesWritten", "buffers"),
    };
    let bytes = get_s(cx, got, bytes_k)?;
    let data = get_s(cx, got, data_k)?;
    call_f(cx, cb, u, &[Local::null(), bytes, data])?;
    Ok(())
}

fn fh_op_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [rec, handle] = slots(cx, data, 0)?;
    call_handle_sym(cx, rec, handle, "kUnref")?;
    fh_dispatch(
        cx,
        FH_KIND_VOID,
        handle,
        "close",
        &[],
        args.get(1),
        Local::undefined(),
    )
}

fn fh_op_fsync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [_, handle] = slots(cx, data, 0)?;
    fh_dispatch(
        cx,
        FH_KIND_VOID,
        handle,
        "sync",
        &[],
        args.get(1),
        Local::undefined(),
    )
}

fn fh_op_read<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [_, handle] = slots(cx, data, 0)?;
    let buf = args.get(1);
    fh_dispatch(
        cx,
        FH_KIND_READ,
        handle,
        "read",
        &[buf, args.get(2), args.get(3), args.get(4)],
        args.get(5),
        buf,
    )
}

fn fh_op_write<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [_, handle] = slots(cx, data, 0)?;
    let buf = args.get(1);
    fh_dispatch(
        cx,
        FH_KIND_WRITE,
        handle,
        "write",
        &[buf, args.get(2), args.get(3), args.get(4)],
        args.get(5),
        buf,
    )
}

fn fh_op_writev<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [_, handle] = slots(cx, data, 0)?;
    let buffers = args.get(1);
    fh_dispatch(
        cx,
        FH_KIND_WRITEV,
        handle,
        "writev",
        &[buffers, args.get(2)],
        args.get(3),
        buffers,
    )
}

// ---- `ReadStream` constructor & prototype methods ------------------------------------------------

fn read_stream_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = cx.closure_data(args.callee());
    let path = args.get(0);
    let options_arg = args.get(1);
    let rs_ctor = rec_get(cx, rec, Rec::ReadStream);

    if nt.is_same_bits(&rs_ctor)
        && let Some(inst) = try_fast_new_read_stream(cx, rec, path, options_arg)?
    {
        return Ok(inst);
    }

    let inst = match ctor_setup_inst(cx, this, rs_ctor, nt, path, options_arg)? {
        CtorTarget::Done(v) => return Ok(v),
        CtorTarget::Init(v) => v,
    };

    let options = copy_stream_options(cx, rec, options_arg)?;
    let opts_v: Local<'s> = options.into();
    if get_s(cx, opts_v, "highWaterMark")?.is_undefined() {
        put_s(cx, opts_v, "highWaterMark", Local::int32(64 * 1024))?;
    }
    if get_s(cx, opts_v, "autoDestroy")?.is_undefined() {
        put_s(cx, opts_v, "autoDestroy", Local::boolean(false))?;
    }
    if !get_s(cx, opts_v, "windowsHandle")?.is_undefined_or_null() {
        refuse_windows_handle(cx, options)?;
    }

    ctor_init_fd(cx, rec, inst, options, path, rec_get(cx, rec, Rec::KeyR))?;

    let k_fs = rec_key_req(cx, rec, Rec::KFs)?;
    let k_read = rec_key_req(cx, rec, Rec::KeyRead)?;
    let k_close = rec_key_req(cx, rec, Rec::KeyClose)?;
    let read_fn = get_fs_k(cx, inst, k_fs, k_read)?;
    validate_fn(cx, read_fn, "options.fs.read")?;
    if truthy_s(cx, opts_v, "autoDestroy")? {
        let close_fn = get_fs_k(cx, inst, k_fs, k_close)?;
        validate_fn(cx, close_fn, "options.fs.close")?;
    }

    let start_v = get_s(cx, opts_v, "start")?;
    let end_v = get_s(cx, opts_v, "end")?;
    let k_io = rec_key_req(cx, rec, Rec::KIsPerformingIo)?;
    put_s(cx, inst, "start", start_v)?;
    put_s(cx, inst, "end", end_v)?;
    put_s(cx, inst, "pos", Local::undefined())?;
    put_s(cx, inst, "bytesRead", Local::int32(0))?;
    put_k(cx, inst, k_io, Local::boolean(false))?;

    init_start_pos(cx, inst)?;
    let k_end = rec_key_req(cx, rec, Rec::KeyEnd)?;
    let cur_end = get_k(cx, inst, k_end)?;
    if cur_end.is_undefined() {
        put_k(cx, inst, k_end, Local::number(f64::INFINITY))?;
    } else if cur_end.as_number() != Some(f64::INFINITY) {
        validate_rs_end(cx, inst, cur_end)?;
    }

    let readable = rec_get(cx, rec, Rec::Readable);
    call_f(cx, readable, inst, &[opts_v])?;
    Ok(if nt.is_object() {
        inst
    } else {
        Local::undefined()
    })
}

#[cold]
#[inline(never)]
fn validate_rs_end<'s>(cx: &mut Cx<'s>, inst: Local<'s>, cur_end: Local<'s>) -> JsResult<()> {
    let end_n = validate::integer(cx, cur_end, "end".into(), (0.0, MAX_SAFE_F64))?;
    let s = get_s(cx, inst, "start")?;
    if !s.is_undefined() {
        let s_n = cx.to_number(s)?;
        if s_n > end_n {
            let end_str = cx.to_rust_string(cur_end)?;
            let range = format!("<= \"end\" (here: {end_str})");
            return Err(errors::out_of_range(cx, &"start".into(), &range, s));
        }
    }
    Ok(())
}

#[inline(never)]
fn auto_close_op<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    class_name: &str,
    state_key: &str,
    is_set: bool,
) -> JsResult<Local<'s>> {
    let rec = cx.closure_data(args.callee());
    let k_fs = rec_key_req(cx, rec, Rec::KFs)?;
    let ok = match this.as_object() {
        Some(o) if !this.is_callable() => cx.has_own_property(o, k_fs)?,
        _ => false,
    };
    if !ok {
        return Err(errors::invalid_this(cx, class_name));
    }
    let st = get_s(cx, this, state_key)?;
    if is_set {
        put_s(cx, st, "autoDestroy", args.get(0))?;
        Ok(Local::undefined())
    } else {
        get_s(cx, st, "autoDestroy")
    }
}

fn rs_get_auto_close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    auto_close_op(cx, this, args, "ReadStream", "_readableState", false)
}

fn rs_set_auto_close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    auto_close_op(cx, this, args, "ReadStream", "_readableState", true)
}

fn stream_get_pending<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = cx.closure_data(args.callee());
    let k_fd = rec_key_req(cx, rec, Rec::KeyFd)?;
    let fd = get_k(cx, this, k_fd)?;
    Ok(Local::boolean(fd.is_null()))
}

fn rs_close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = cx.closure_data(args.callee());
    let cb = args.get(0);
    if cb.is_callable() {
        let finished = rec_get(cx, rec, Rec::Finished);
        call_f(cx, finished, Local::undefined(), &[this, cb])?;
    }
    call_m(cx, this, "destroy", &[])?;
    Ok(Local::undefined())
}

// ---- Shared `_construct`, `_destroy`, `close`, `_close` ------------------------------------------

#[inline(never)]
fn schedule_step<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    slot: Rec,
    step: HostFn,
    state: Local<'s, JsArray>,
) -> JsResult<()> {
    let mut step_fn = rec_get(cx, rec, slot);
    if step_fn.is_undefined() {
        step_fn = anon_closure(cx, step, 2, rec);
        rec_set(cx, rec, slot, step_fn);
    }
    let k = rec_obj(cx, rec, Rec::Keep)?;
    let rt = shared(cx)?;
    let id = rt.lp.next_id();
    let entry = cx.new_record(&[step_fn, state.into()]);
    keep::store(cx, k, id, "FSREQCALLBACK", entry)?;
    rt.lp.start_op(id);
    Ok(())
}

fn stream_construct<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = cx.closure_data(args.callee());
    let callback = args.get(0);
    let k_fd = rec_key_req(cx, rec, Rec::KeyFd)?;
    if get_k(cx, this, k_fd)?.is_number() {
        call_f(cx, callback, Local::undefined(), &[])?;
        return Ok(Local::undefined());
    }

    let k_open = rec_key_req(cx, rec, Rec::KeyOpen)?;
    // Match Node's exact `if (stream.open !== openWriteFs && stream.open !== openReadFs)` order
    // (including a toggling getter on `stream.open`).
    let open_1 = get_k(cx, this, k_open)?;
    let open_write = rec_get(cx, rec, Rec::OpenWriteFs);
    let is_default_open = if !open_write.is_undefined() && open_1.is_same_bits(&open_write) {
        true
    } else {
        let open_2 = get_k(cx, this, k_open)?;
        let open_read = rec_get(cx, rec, Rec::OpenReadFs);
        !open_read.is_undefined() && open_2.is_same_bits(&open_read)
    };

    if !is_default_open {
        return construct_monkey_open(cx, rec, this, callback);
    }

    let k_fs = rec_key_req(cx, rec, Rec::KFs)?;
    let k_path = rec_key_req(cx, rec, Rec::KeyPath)?;
    let k_flags = rec_key_req(cx, rec, Rec::KeyFlags)?;
    let k_mode = rec_key_req(cx, rec, Rec::KeyMode)?;

    let fs_obj = get_k(cx, this, k_fs)?;
    let open_fn = get_k(cx, fs_obj, k_open)?;
    let path_v = get_k(cx, this, k_path)?;
    let flags_v = get_k(cx, this, k_flags)?;
    let mode_v = get_k(cx, this, k_mode)?;

    // Fast path: untouched `fs.open` on Unix with a string path and non-callable mode -> single
    // cached POLL step closure with zero per-call JS closure allocation. Validates `path`, `mode`,
    // then `flags` (exact `promises::open_cb` / Node 24.22.1 order). `open_step_fn` checks
    // `files::open_waits` right before opening (handling FIFOs via `construct_slow_open` with the
    // already-validated numeric flags/mode and skipping FIFOs during `early`).
    #[cfg(unix)]
    if cx.prototype_changes().is_some()
        && cx.runs_host(open_fn, promises::open_cb)
        && path_v.is_string()
        && !mode_v.is_callable()
    {
        let front_rec = rec_get(cx, rec, Rec::Front);
        let plain_str = is_plain_string_proto(cx)?;
        let validated = checks::given_path(cx, front_rec, path_v, "path")?;
        let mode_bits = checks::mode(cx, front_rec, mode_v, "mode", Some(0o666))?;
        let flag_bits = checks::flags(cx, front_rec, flags_v)?;
        let open_path = match validated {
            Given::Text(os) => {
                if plain_str {
                    path_v
                } else {
                    parts::exact(cx, front_rec, &os)?
                }
            }
            Given::Bytes(view) => view,
        };
        if open_path.is_string() {
            schedule_fast_open(
                cx,
                rec,
                this,
                callback,
                [fs_obj, open_fn, open_path],
                flag_bits,
                mode_bits,
            )?;
            return Ok(Local::undefined());
        }
        return construct_slow_open(
            cx,
            rec,
            this,
            callback,
            [
                fs_obj,
                open_fn,
                open_path,
                Local::int32(flag_bits),
                Local::number(f64::from(mode_bits)),
            ],
            [Local::undefined(), Local::undefined()],
        );
    }

    construct_slow_open(
        cx,
        rec,
        this,
        callback,
        [fs_obj, open_fn, path_v, flags_v, mode_v],
        [Local::undefined(), Local::undefined()],
    )
}

#[cold]
#[inline(never)]
fn construct_monkey_open<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    this: Local<'s>,
    callback: Local<'s>,
) -> JsResult<Local<'s>> {
    // Backwards compat for monkey patching `stream.open = ...`.
    let k_emit = rec_key_req(cx, rec, Rec::KeyEmit)?;
    let k_open = rec_key_req(cx, rec, Rec::KeyOpen)?;
    let org_emit = get_k(cx, this, k_emit)?;
    let emit_state = cx.new_record(&[rec, org_emit, callback]);
    let wrapped = anon_closure(cx, monkey_open_emit, 0, emit_state.into());
    put_k(cx, this, k_emit, wrapped)?;
    let open_now = get_k(cx, this, k_open)?;
    call_f(cx, open_now, this, &[])?;
    Ok(Local::undefined())
}

#[cold]
#[inline(never)]
fn construct_slow_open<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    this: Local<'s>,
    callback: Local<'s>,
    open_args: [Local<'s>; 5],
    err_paths: [Local<'s>; 2],
) -> JsResult<Local<'s>> {
    let [fs_obj, open_fn, path_v, flags_v, mode_v] = open_args;
    let [err_path, open_shown] = err_paths;
    let open_state = cx.new_record(&[rec, this, callback, err_path, open_shown]);
    let on_open = anon_closure(cx, on_open_cb, 2, open_state.into());
    call_f(cx, open_fn, fs_obj, &[path_v, flags_v, mode_v, on_open])?;
    Ok(Local::undefined())
}

fn monkey_open_emit<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [rec, org_emit, callback] = slots(cx, data, 0)?;
    let ev = args.get(0);
    if checks::is_text(cx, ev, "open")? {
        let emit_k = rec_key_req(cx, rec, Rec::KeyEmit)?;
        put_k(cx, this, emit_k, org_emit)?;
        call_f(cx, callback, Local::undefined(), &[])?;
        cx.call_args(org_emit, this, args.rest(0))?;
    } else if checks::is_text(cx, ev, "error")? {
        let emit_k = rec_key_req(cx, rec, Rec::KeyEmit)?;
        put_k(cx, this, emit_k, org_emit)?;
        call_f(cx, callback, Local::undefined(), &[args.get(1)])?;
    } else {
        cx.call_args(org_emit, this, args.rest(0))?;
    }
    Ok(Local::undefined())
}

#[inline(never)]
fn finish_open<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    stream: Local<'s>,
    callback: Local<'s>,
    er: Local<'s>,
    fd: Local<'s>,
) -> JsResult<()> {
    if cx.to_boolean(er) {
        call_f(cx, callback, Local::undefined(), &[er])?;
        return Ok(());
    }
    let k_fd = rec_key_req(cx, rec, Rec::KeyFd)?;
    put_k(cx, stream, k_fd, fd)?;
    call_f(cx, callback, Local::undefined(), &[])?;
    let cur_fd = get_k(cx, stream, k_fd)?;
    let k_emit = rec_key_req(cx, rec, Rec::KeyEmit)?;
    let emit_fn = get_k(cx, stream, k_emit)?;
    call_f(
        cx,
        emit_fn,
        stream,
        &[rec_get(cx, rec, Rec::KeyOpen), cur_fd],
    )?;
    let emit_fn2 = get_k(cx, stream, k_emit)?;
    call_f(cx, emit_fn2, stream, &[rec_get(cx, rec, Rec::KeyReady)])?;
    Ok(())
}

fn on_open_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [rec, stream, callback, err_path, open_shown] = slots(cx, data, 0)?;
    let er = args.get(0);
    if er.is_object() && !err_path.is_undefined() {
        let _ = put_s(cx, er, "path", err_path);
        // Rewrite the resolved absolute path in `er.message` back to the user's relative path.
        if !open_shown.is_undefined()
            && let (Ok(old_s), Ok(new_s)) =
                (cx.to_rust_string(open_shown), cx.to_rust_string(err_path))
            && let Ok(msg_v) = get_s(cx, er, "message")
            && let Ok(msg) = cx.to_rust_string(msg_v)
            && let Some(pos) = msg.rfind(&old_s)
        {
            let mut fixed = String::with_capacity(msg.len() - old_s.len() + new_s.len());
            if let Some(head) = msg.get(..pos) {
                fixed.push_str(head);
            }
            fixed.push_str(&new_s);
            if let Some(tail) = msg.get(pos + old_s.len()..) {
                fixed.push_str(tail);
            }
            if let Ok(s) = new_str(cx, &fixed) {
                let _ = put_s(cx, er, "message", s);
            }
        }
    }
    finish_open(cx, rec, stream, callback, er, args.get(1))?;
    Ok(Local::undefined())
}

#[cfg(unix)]
fn schedule_fast_open<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    stream: Local<'s>,
    callback: Local<'s>,
    open_args: [Local<'s>; 3],
    flags: i32,
    mode: u32,
) -> JsResult<()> {
    let [fs_obj, open_fn, path_v] = open_args;
    // state = [stream, callback, path_v, flags_i32, mode_f64, early_tag, early_val, fs_obj, open_fn]
    let state = cx.new_record(&[
        stream,
        callback,
        path_v,
        Local::int32(flags),
        Local::number(f64::from(mode)),
        Local::int32(0),
        Local::undefined(),
        fs_obj,
        open_fn,
    ]);
    schedule_step(cx, rec, Rec::OpenStepFn, open_step_fn, state)
}

#[cfg(unix)]
fn open_step_fn<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = cx.closure_data(args.callee());
    let Some(state) = args.get(0).as_array() else {
        return Ok(Local::undefined());
    };
    let early = args.get(1).as_bool() == Some(true);
    let [
        stream,
        callback,
        path_v,
        flags_v,
        mode_v,
        early_tag_v,
        early_val,
    ] = slots(cx, state, 0)?;
    let early_tag = early_tag_v.as_int32().unwrap_or(0);
    let (er, fd) = if early_tag != 0 {
        if early {
            return Ok(Local::undefined());
        }
        if early_tag == 1 {
            (Local::null(), early_val)
        } else {
            (early_val, Local::undefined())
        }
    } else {
        let flags = flags_v.as_int32().unwrap_or(0);
        let mode = mode_v.as_number().unwrap_or(0o666 as f64) as u32;
        let given = cx.to_rust_string(path_v)?;
        let fs_path = FsPath::light(cx, given.into())?;
        // Never block the event loop (or process shutdown) on a FIFO: skip during `early` and
        // delegate to `construct_slow_open` (`promises::open_cb` -> worker thread) on normal turns.
        // Pass the already-resolved path from this poll (as UTF-8 string, or lossless Buffer for
        // non-UTF-8 Unix directories) so a `process.chdir()` before the worker open can never
        // redirect to another directory, while preserving `path_v` for `err.path`.
        if files::open_waits(&fs_path.at, flags) {
            if !early {
                use std::os::unix::ffi::OsStrExt as _;
                let [fs_obj, open_fn] = slots(cx, state, 7)?;
                let plain_str = is_plain_string_proto(cx)?;
                let (open_path, err_path, open_shown) = if plain_str && fs_path.same {
                    (path_v, Local::undefined(), Local::undefined())
                } else if plain_str && let Some(s) = fs_path.at.to_str() {
                    let s_v = new_str(cx, s)?;
                    (s_v, path_v, s_v)
                } else {
                    let k = rec_obj(cx, rec, Rec::Keep)?;
                    let b = buffer::new_buffer(cx, k, fs_path.at.as_os_str().as_bytes())?;
                    let shown = new_str(cx, &fs_path.at.to_string_lossy())?;
                    (b, path_v, shown)
                };
                construct_slow_open(
                    cx,
                    rec,
                    stream,
                    callback,
                    [fs_obj, open_fn, open_path, flags_v, mode_v],
                    [err_path, open_shown],
                )?;
            }
            return Ok(Local::undefined());
        }
        let (tag, val) = match files::open(&fs_path.at, flags, mode) {
            Ok(file) => (1, Local::int32(shared(cx)?.files.add(file))),
            Err(e) => {
                let t = fs_path.fail(cx, &e, "open");
                (2, cx.catch_exception(t)?)
            }
        };
        if early {
            front::put_slot(cx, state.into(), 5, Local::int32(tag));
            front::put_slot(cx, state.into(), 6, val);
            return Ok(Local::undefined());
        }
        if tag == 1 {
            (Local::null(), val)
        } else {
            (val, Local::undefined())
        }
    };
    finish_open(cx, rec, stream, callback, er, fd)?;
    Ok(Local::undefined())
}

fn stream_destroy<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = cx.closure_data(args.callee());
    let err = args.get(0);
    let cb = args.get(1);
    let k_io = rec_key_req(cx, rec, Rec::KIsPerformingIo)?;
    if truthy_k(cx, this, k_io)? {
        destroy_wait_io(cx, rec, this, err, cb)?;
    } else {
        close_stream(cx, rec, this, err, cb)?;
    }
    Ok(Local::undefined())
}

#[cold]
#[inline(never)]
fn destroy_wait_io<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    this: Local<'s>,
    err: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    let state = cx.new_record(&[rec, this, err, cb]);
    let on_done = anon_closure(cx, on_io_done_close, 1, state.into());
    let k_io_done = rec_get(cx, rec, Rec::KIoDone);
    call_m(cx, this, "once", &[k_io_done, on_done])?;
    Ok(())
}

fn on_io_done_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [rec, stream, err, cb] = slots(cx, data, 0)?;
    let er = args.get(0);
    let combined = if cx.to_boolean(err) { err } else { er };
    close_stream(cx, rec, stream, combined, cb)?;
    Ok(Local::undefined())
}

#[inline(never)]
fn close_stream<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    stream: Local<'s>,
    err: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    let k_fd = rec_key_req(cx, rec, Rec::KeyFd)?;
    if !truthy_k(cx, stream, k_fd)? {
        call_f(cx, cb, Local::undefined(), &[err])?;
        return Ok(());
    }
    let k_flush = rec_key_req(cx, rec, Rec::KeyFlush)?;
    if truthy_k(cx, stream, k_flush)? {
        flush_before_close(cx, rec, stream, err, cb)?;
    } else {
        do_close_stream(cx, rec, stream, err, cb)?;
    }
    Ok(())
}

#[cold]
#[inline(never)]
fn flush_before_close<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    stream: Local<'s>,
    err: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    let k_fs = rec_key_req(cx, rec, Rec::KFs)?;
    let k_fd = rec_key_req(cx, rec, Rec::KeyFd)?;
    let fs_obj = get_k(cx, stream, k_fs)?;
    let fsync_fn = get_s(cx, fs_obj, "fsync")?;
    let fd = get_k(cx, stream, k_fd)?;
    let state = cx.new_record(&[rec, stream, err, cb]);
    let on_flush = anon_closure(cx, on_flush_done, 1, state.into());
    call_f(cx, fsync_fn, fs_obj, &[fd, on_flush])?;
    Ok(())
}

fn on_flush_done<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [rec, stream, err, cb] = slots(cx, data, 0)?;
    let flush_err = args.get(0);
    let combined = if cx.to_boolean(err) { err } else { flush_err };
    do_close_stream(cx, rec, stream, combined, cb)?;
    Ok(Local::undefined())
}

#[inline(never)]
fn do_close_stream<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    stream: Local<'s>,
    err: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    let k_fs = rec_key_req(cx, rec, Rec::KFs)?;
    let k_close = rec_key_req(cx, rec, Rec::KeyClose)?;
    let k_fd = rec_key_req(cx, rec, Rec::KeyFd)?;

    let fs_obj = get_k(cx, stream, k_fs)?;
    let close_fn = get_k(cx, fs_obj, k_close)?;
    let fd_v = get_k(cx, stream, k_fd)?;

    if cx.prototype_changes().is_some()
        && cx.runs_host(close_fn, promises::close_cb)
        && let Some(fd) = fd_v.as_int32().filter(|&n| n >= 0)
    {
        schedule_fast_close(cx, rec, fd, err, cb)?;
    } else {
        slow_close_stream(cx, fs_obj, close_fn, fd_v, err, cb)?;
    }
    put_k(cx, stream, k_fd, Local::null())?;
    Ok(())
}

#[cold]
#[inline(never)]
fn slow_close_stream<'s>(
    cx: &mut Cx<'s>,
    fs_obj: Local<'s>,
    close_fn: Local<'s>,
    fd_v: Local<'s>,
    err: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    let state = cx.new_record(&[err, cb]);
    let on_close = anon_closure(cx, on_close_cb, 1, state.into());
    call_f(cx, close_fn, fs_obj, &[fd_v, on_close])?;
    Ok(())
}

fn on_close_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [err, cb] = slots(cx, data, 0)?;
    let er = args.get(0);
    let final_err = if cx.to_boolean(er) { er } else { err };
    call_f(cx, cb, Local::undefined(), &[final_err])?;
    Ok(Local::undefined())
}

fn schedule_fast_close<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    fd: i32,
    err: Local<'s>,
    cb: Local<'s>,
) -> JsResult<()> {
    // state = [fd_i32, err, cb, early_tag, early_val]
    let state = cx.new_record(&[
        Local::int32(fd),
        err,
        cb,
        Local::int32(0),
        Local::undefined(),
    ]);
    schedule_step(cx, rec, Rec::CloseStepFn, close_step_fn, state)
}

fn close_step_fn<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(state) = args.get(0).as_array() else {
        return Ok(Local::undefined());
    };
    let early = args.get(1).as_bool() == Some(true);
    let [fd_v, err, cb, early_tag_v, early_val] = slots(cx, state, 0)?;
    let early_tag = early_tag_v.as_int32().unwrap_or(0);
    let er = if early_tag != 0 {
        if early {
            return Ok(Local::undefined());
        }
        if early_tag == 1 {
            Local::null()
        } else {
            early_val
        }
    } else {
        let fd = fd_v.as_int32().unwrap_or(-1);
        let (tag, val) = match shared(cx)?.files.close(fd) {
            Ok(()) => (1, Local::null()),
            Err(e) => {
                let t = throw_uv(cx, uv_of(&e), "close", None);
                (2, cx.catch_exception(t)?)
            }
        };
        if early {
            front::put_slot(cx, state.into(), 3, Local::int32(tag));
            front::put_slot(cx, state.into(), 4, val);
            return Ok(Local::undefined());
        }
        val
    };
    let final_err = if cx.to_boolean(er) { er } else { err };
    call_f(cx, cb, Local::undefined(), &[final_err])?;
    Ok(Local::undefined())
}

// ---- Pristine `Buffer` verification (zero edits to `node/buffer/*`) ------------------------------

/// Ensures `Buffer` is loaded and caches `BufCtor` in `rec`. Does NOT probe `Buffer.prototype.copy`
/// when `node:buffer` was already loaded (probing happens only inside `buffer_fast_untouched` after
/// verifying `have_plain_view_members`, so slow/custom paths never touch TypedArray getters).
fn ensure_buffer_info<'s>(cx: &mut Cx<'s>, rec: Local<'s>) -> JsResult<Local<'s>> {
    let cached = rec_get(cx, rec, Rec::BufCtor);
    if cached.is_object() {
        return Ok(cached);
    }
    load_buffer_info(cx, rec)
}

#[cold]
#[inline(never)]
fn load_buffer_info<'s>(cx: &mut Cx<'s>, rec: Local<'s>) -> JsResult<Local<'s>> {
    let k = rec_obj(cx, rec, Rec::Keep)?;
    let already_loaded = keep::mods_get(cx, k, buffer::RECORD)?.is_some();
    if !already_loaded {
        get(cx, k, "node:buffer")?;
    }
    let Some(buf_rec) = keep::mods_get(cx, k, buffer::RECORD)? else {
        return Err(cx.throw_type_error("ep9_rt: node:buffer record missing"));
    };
    let [ctor] = slots(cx, buf_rec, BUF_REC_CTOR)?;
    let [proto] = slots(cx, buf_rec, BUF_REC_PROTO)?;
    rec_set(cx, rec, Rec::BufCtor, ctor);

    // If `node:buffer` just loaded fresh, `proto.copy` is guaranteed pristine with zero probing.
    // If it was already loaded earlier, leave `OrigBufCopy` undefined until `buffer_fast_untouched`
    // confirms `prototype_changes().is_some()` and `have_plain_view_members`.
    if !already_loaded {
        let copy_key = rec_key_req(cx, rec, Rec::KeyCopy)?;
        if let Some(proto_obj) = proto.as_object()
            && let Some(desc) = cx.get_own_property(proto_obj, copy_key)?
            && desc.get.is_none()
            && let Some(f) = desc.value
            && f.is_callable()
            && cx.closure_data(f).is_same_bits(&buf_rec)
        {
            rec_set(cx, rec, Rec::OrigBufCopy, f);
        }
    }
    Ok(ctor)
}

#[cold]
#[inline(never)]
fn verify_native_buffer_copy<'s>(cx: &mut Cx<'s>, f: Local<'s>) -> JsResult<bool> {
    let Some(f_obj) = f.as_object() else {
        return Ok(false);
    };
    let name_ok = cx
        .get_own_property(f_obj, "name")?
        .and_then(|d| if d.get.is_none() { d.value } else { None })
        .is_some_and(|v| checks::is_text(cx, v, "copy").unwrap_or(false));
    let len_ok = cx
        .get_own_property(f_obj, "length")?
        .and_then(|d| if d.get.is_none() { d.value } else { None })
        .is_some_and(|v| v.as_number() == Some(4.0));
    if !name_ok || !len_ok {
        return Ok(false);
    }
    // Probe on two fresh private 1-byte Uint8Arrays; since `closure_data(f) === ep9:buffer` record,
    // `f` is guaranteed to be a native Rust `node/buffer` function (zero user JS).
    let ab_proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    let u8_proto = cx.intrinsic(IntrinsicId::Uint8ArrayPrototype);
    let src_ab = cx.allocate_array_buffer(ab_proto, 1, None)?;
    let dst_ab = cx.allocate_array_buffer(ab_proto, 1, None)?;
    cx.write_buffer_bytes(src_ab, 0, &[42u8])?;
    cx.write_buffer_bytes(dst_ab, 0, &[0u8])?;
    let src = cx.new_typed_array(u8_proto, buffer::UINT8, src_ab, 0, Some(1))?;
    let dst = cx.new_typed_array(u8_proto, buffer::UINT8, dst_ab, 0, Some(1))?;
    let call_res = call_f(
        cx,
        f,
        src.into(),
        &[
            dst.into(),
            Local::int32(0),
            Local::int32(0),
            Local::int32(1),
        ],
    );
    let ret = match call_res {
        Ok(v) => v,
        Err(t) => {
            let _ = cx.catch_exception(t)?;
            return Ok(false);
        }
    };
    if ret.as_number() != Some(1.0) {
        return Ok(false);
    }
    let mut out: Vec<u8> = Vec::new();
    cx.read_buffer_bytes(dst_ab, 0, 1, &mut out)?;
    Ok(out.first().copied() == Some(42))
}

/// True if `Buffer.allocUnsafeSlow`, `Buffer.prototype.copy`, and TypedArray view getters are all
/// unmodified (so we can bypass intermediate 64 KiB ArrayBuffer allocation and `buf.copy`).
#[inline(never)]
fn buffer_fast_untouched<'s>(cx: &mut Cx<'s>, rec: Local<'s>) -> JsResult<bool> {
    if cx.prototype_changes().is_none() {
        return Ok(false);
    }
    let _ = ensure_buffer_info(cx, rec)?;
    let k = rec_obj(cx, rec, Rec::Keep)?;
    let Some(buf_rec) = keep::mods_get(cx, k, buffer::RECORD)? else {
        return Ok(false);
    };
    let [ctor] = slots(cx, buf_rec, BUF_REC_CTOR)?;
    let [proto] = slots(cx, buf_rec, BUF_REC_PROTO)?;
    let [ours_slow, slow_key] = slots(cx, buf_rec, BUF_REC_SLOW_FN)?;
    let u8_proto: Local<'s> = cx.intrinsic(IntrinsicId::Uint8ArrayPrototype).into();
    let (Some(ctor_obj), Some(proto_obj), Some(slow_k), Some(copy_k)) = (
        ctor.as_object(),
        proto.as_object(),
        cx.as_key(slow_key),
        rec_key(cx, rec, Rec::KeyCopy),
    ) else {
        return Ok(false);
    };
    if !cx.own_is_as(ctor_obj, slow_k, ours_slow, false)
        || !cx.have_plain_view_members([proto, u8_proto])
    {
        return Ok(false);
    }
    let mut orig_copy = rec_get(cx, rec, Rec::OrigBufCopy);
    if orig_copy.is_undefined() {
        // Only probe after `prototype_changes().is_some()` and `have_plain_view_members` hold,
        // guaranteeing `verify_native_buffer_copy` invokes zero user getters.
        orig_copy = Local::null();
        if let Some(desc) = cx.get_own_property(proto_obj, copy_k)?
            && desc.get.is_none()
            && let Some(f) = desc.value
            && f.is_callable()
            && cx.closure_data(f).is_same_bits(&buf_rec)
            && verify_native_buffer_copy(cx, f)?
        {
            orig_copy = f;
        }
        rec_set(cx, rec, Rec::OrigBufCopy, orig_copy);
    }
    if !orig_copy.is_callable() {
        return Ok(false);
    }
    Ok(cx.own_is_as(proto_obj, copy_k, orig_copy, false))
}

// ---- `ReadStream.prototype._read` (guarded direct POLL fast path + full fallback) ----------------

#[cold]
#[inline(never)]
fn emit_io_done<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    stream: Local<'s>,
    er: Local<'s>,
) -> JsResult<()> {
    let k_emit = rec_key_req(cx, rec, Rec::KeyEmit)?;
    let emit_fn = get_k(cx, stream, k_emit)?;
    let k_io_done = rec_get(cx, rec, Rec::KIoDone);
    call_f(cx, emit_fn, stream, &[k_io_done, er])?;
    Ok(())
}

#[cold]
#[inline(never)]
fn error_or_destroy<'s>(cx: &mut Cx<'s>, stream: Local<'s>, err: Local<'s>) -> JsResult<()> {
    let r = get_s(cx, stream, "_readableState")?;
    if truthy_s(cx, r, "destroyed")? {
        return Ok(());
    }
    if truthy_s(cx, r, "autoDestroy")? {
        call_m(cx, stream, "destroy", &[err])?;
        return Ok(());
    }
    let errored = get_s(cx, r, "errored")?;
    if errored.is_undefined_or_null() {
        put_s(cx, r, "errored", err)?;
    }
    if truthy_s(cx, r, "errorEmitted")? {
        return Ok(());
    }
    put_s(cx, r, "errorEmitted", Local::boolean(true))?;
    let err_s = new_str(cx, "error")?;
    call_m(cx, stream, "emit", &[err_s, err])?;
    Ok(())
}

#[inline(never)]
fn alloc_slow_buf<'s>(cx: &mut Cx<'s>, rec: Local<'s>, len_v: Local<'s>) -> JsResult<Local<'s>> {
    let buf_ctor = ensure_buffer_info(cx, rec)?;
    call_m(cx, buf_ctor, "allocUnsafeSlow", &[len_v])
}

#[cold]
#[inline(never)]
fn shrink_buf<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    buf: Local<'s>,
    bytes_read_v: Local<'s>,
) -> JsResult<Local<'s>> {
    let dst = alloc_slow_buf(cx, rec, bytes_read_v)?;
    let k_copy = rec_key_req(cx, rec, Rec::KeyCopy)?;
    let copy_fn = get_k(cx, buf, k_copy)?;
    call_f(
        cx,
        copy_fn,
        buf,
        &[dst, Local::int32(0), Local::int32(0), bytes_read_v],
    )?;
    Ok(dst)
}

#[inline(never)]
fn rs_read_dispatch<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    this: Local<'s>,
    n: f64,
    buf: Local<'s>,
    io: [Local<'s>; 4],
) -> JsResult<Local<'s>> {
    let [fs_obj, read_fn, fd_v, pos_v] = io;
    let state = cx.new_record(&[rec, this]);
    let on_read = anon_closure(cx, on_read_cb, 3, state.into());
    call_f(
        cx,
        read_fn,
        fs_obj,
        &[fd_v, buf, Local::int32(0), Local::number(n), pos_v, on_read],
    )?;
    Ok(Local::undefined())
}

fn rs_read<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = cx.closure_data(args.callee());
    let n_arg = args.get(0);
    let k_pos = rec_key_req(cx, rec, Rec::KeyPos)?;
    let k_end = rec_key_req(cx, rec, Rec::KeyEnd)?;
    let k_br = rec_key_req(cx, rec, Rec::KeyBytesRead)?;
    let k_push = rec_key_req(cx, rec, Rec::KeyPush)?;

    let pos_v = get_k(cx, this, k_pos)?;
    let end_v = get_k(cx, this, k_end)?;
    // Read the second operand *after* `this.end` and *before* numeric coercion, matching JS
    // evaluation order of `this.end - this.pos` / `this.end - this.bytesRead`.
    let base_v = if !pos_v.is_undefined() {
        match cx.stored_prop(this, k_pos) {
            Some(v) => v,
            None => get_k(cx, this, k_pos)?,
        }
    } else {
        get_k(cx, this, k_br)?
    };
    let end_num = cx.to_number(end_v)?;
    let base_num = cx.to_number(base_v)?;
    let n_num = cx.to_number(n_arg)?;
    let rem = end_num - base_num + 1.0;
    let n = if rem.is_nan() || n_num.is_nan() {
        f64::NAN
    } else {
        rem.min(n_num)
    };

    if n <= 0.0 {
        let push_fn = get_k(cx, this, k_push)?;
        call_f(cx, push_fn, this, &[Local::null()])?;
        return Ok(Local::undefined());
    }

    // Fast path: regular open file with plain own data properties (`this[kFs]`, `fs.read`,
    // `this.fd`, `this.pos`) and untouched `fs.read`, `Buffer.allocUnsafeSlow`, and
    // `Buffer.prototype.copy`. Checking via `stored_prop` invokes ZERO user JS getters, so any
    // fallback to `rs_read_slow` preserves Node's exact `allocUnsafeSlow -> kIsPerformingIO ->
    // this[kFs].read(this.fd, ..., this.pos)` ordering.
    if cx.prototype_changes().is_some()
        && (1.0..=65_536.0).contains(&n)
        && n.trunc() == n
        && let Some(k_io) = rec_key(cx, rec, Rec::KIsPerformingIo)
        && cx.own_prop(this, k_io).is_some()
        && let Some(k_fs) = rec_key(cx, rec, Rec::KFs)
        && let Some(k_read) = rec_key(cx, rec, Rec::KeyRead)
        && let Some(k_fd) = rec_key(cx, rec, Rec::KeyFd)
        && let Some(fs_obj) = cx.stored_prop(this, k_fs)
        && let Some(read_fn) = cx.stored_prop(fs_obj, k_read)
        && cx.runs_host(read_fn, promises::read_cb)
        && let Some(fd_v) = cx.stored_prop(this, k_fd)
        && let Some(fd) = fd_v.as_int32().filter(|&x| x >= 0)
        && let Some(pos_now) = cx.stored_prop(this, k_pos)
        && (pos_now.is_undefined()
            || pos_now
                .as_number()
                .is_some_and(|p| (0.0..=MAX_SAFE_F64).contains(&p) && p.trunc() == p))
        && buffer_fast_untouched(cx, rec)?
    {
        let is_regular = {
            let rt = shared(cx)?;
            rt.files
                .get(fd)
                .ok()
                .is_some_and(|f| !rt.files.works.is_pipe((fd, false), &f))
        };
        if is_regular {
            put_k(cx, this, k_io, Local::boolean(true))?;
            schedule_fast_read(cx, rec, this, fd, n as i32, [pos_now, fs_obj, read_fn])?;
            return Ok(Local::undefined());
        }
    }

    rs_read_slow(cx, rec, this, n)
}

#[inline(never)]
fn rs_read_slow<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    this: Local<'s>,
    n: f64,
) -> JsResult<Local<'s>> {
    let buf = alloc_slow_buf(cx, rec, Local::number(n))?;
    let k_io = rec_key_req(cx, rec, Rec::KIsPerformingIo)?;
    let k_fs = rec_key_req(cx, rec, Rec::KFs)?;
    let k_read = rec_key_req(cx, rec, Rec::KeyRead)?;
    let k_fd = rec_key_req(cx, rec, Rec::KeyFd)?;
    let k_pos = rec_key_req(cx, rec, Rec::KeyPos)?;

    put_k(cx, this, k_io, Local::boolean(true))?;
    let fs_obj = get_k(cx, this, k_fs)?;
    let read_fn = get_k(cx, fs_obj, k_read)?;
    let fd_v = get_k(cx, this, k_fd)?;
    let pos_v = get_k(cx, this, k_pos)?;
    rs_read_dispatch(cx, rec, this, n, buf, [fs_obj, read_fn, fd_v, pos_v])
}

fn schedule_fast_read<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    stream: Local<'s>,
    fd: i32,
    n: i32,
    io: [Local<'s>; 3],
) -> JsResult<()> {
    let [pos_v, fs_obj, read_fn] = io;
    let state = cx.new_record(&[
        stream,
        Local::int32(fd),
        Local::int32(n),
        pos_v,
        fs_obj,
        read_fn,
    ]);
    schedule_step(cx, rec, Rec::ReadStepFn, read_step_fn, state)
}

#[cold]
#[inline(never)]
fn read_step_err<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    stream: Local<'s>,
    e: std::io::Error,
) -> JsResult<()> {
    let t = throw_uv(cx, uv_of(&e), "read", None);
    let err = cx.catch_exception(t)?;
    let k_io = rec_key_req(cx, rec, Rec::KIsPerformingIo)?;
    let k_destroyed = rec_key_req(cx, rec, Rec::KeyDestroyed)?;
    put_k(cx, stream, k_io, Local::boolean(false))?;
    if truthy_k(cx, stream, k_destroyed)? {
        emit_io_done(cx, rec, stream, err)?;
    } else {
        error_or_destroy(cx, stream, err)?;
    }
    Ok(())
}

#[cold]
#[inline(never)]
fn read_step_mutated_buf<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    scratch: Vec<u8>,
    got: usize,
    n: usize,
) -> JsResult<Local<'s>> {
    // Mid-flight mutation of `Buffer.allocUnsafeSlow` or `Buffer.prototype.copy`:
    // materialize the full `n`-byte buffer and honor the live shrink-to-fit copy.
    let k = rec_obj(cx, rec, Rec::Keep)?;
    let mut full: Vec<u8> = vec![0; n];
    let src = scratch.get(..got).unwrap_or(&scratch);
    if let Some(dst) = full.get_mut(..src.len()) {
        dst.copy_from_slice(src);
    }
    shared(cx)?.files.keep_read_buf(scratch);
    let mut buf = buffer::new_buffer(cx, k, &full)?;
    let buf_len = get_s(cx, buf, "length")?;
    if buf_len.as_number() != Some(got as f64) {
        buf = shrink_buf(cx, rec, buf, Local::number(got as f64))?;
    }
    Ok(buf)
}

fn read_step_fn<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = cx.closure_data(args.callee());
    let Some(state) = args.get(0).as_array() else {
        return Ok(Local::undefined());
    };
    // Reading has no disk side effect; skip during `last_calls` (`early == true`).
    if args.get(1).as_bool() == Some(true) {
        return Ok(Local::undefined());
    }
    let [stream, fd_v, n_v, pos_v] = slots(cx, state, 0)?;
    let fd = fd_v.as_int32().unwrap_or(-1);
    let n = n_v.as_int32().unwrap_or(0).max(0) as usize;
    let at = pos_v.as_number().map(|p| p as u64);

    // If `fd` was closed and reused as a pipe between `_read` and POLL, dispatch directly through
    // the already-captured native `promises::read_cb` (no re-read of `this[kFs]`/`this.fd`/`this.pos`).
    let became_pipe = {
        let rt = shared(cx)?;
        rt.files
            .get(fd)
            .ok()
            .is_some_and(|f| rt.files.works.is_pipe((fd, false), &f))
    };
    if became_pipe {
        let [fs_obj, read_fn] = slots(cx, state, 4)?;
        let buf = alloc_slow_buf(cx, rec, Local::number(n as f64))?;
        return rs_read_dispatch(
            cx,
            rec,
            stream,
            n as f64,
            buf,
            [fs_obj, read_fn, fd_v, pos_v],
        );
    }

    let (read_res, scratch) = {
        let rt = shared(cx)?;
        let mut scratch: Vec<u8> = rt.files.take_read_buf(n);
        let res = match scratch.get_mut(..n) {
            Some(slice) => rt.files.read(fd, slice, at),
            None => rt.files.read(fd, &mut scratch, at),
        };
        (res, scratch)
    };

    let got = match read_res {
        Err(e) => {
            shared(cx)?.files.keep_read_buf(scratch);
            read_step_err(cx, rec, stream, e)?;
            return Ok(Local::undefined());
        }
        Ok(got) => got,
    };

    let k_io = rec_key_req(cx, rec, Rec::KIsPerformingIo)?;
    let k_destroyed = rec_key_req(cx, rec, Rec::KeyDestroyed)?;
    let k_push = rec_key_req(cx, rec, Rec::KeyPush)?;
    put_k(cx, stream, k_io, Local::boolean(false))?;
    if truthy_k(cx, stream, k_destroyed)? {
        shared(cx)?.files.keep_read_buf(scratch);
        emit_io_done(cx, rec, stream, Local::null())?;
        return Ok(Local::undefined());
    }

    let push_arg = if got == 0 {
        shared(cx)?.files.keep_read_buf(scratch);
        Local::null()
    } else {
        let k_pos = rec_key_req(cx, rec, Rec::KeyPos)?;
        let k_br = rec_key_req(cx, rec, Rec::KeyBytesRead)?;
        let got_val = Local::number(got as f64);
        let cur_pos = get_k(cx, stream, k_pos)?;
        if !cur_pos.is_undefined() {
            let next_pos = add_js(cx, cur_pos, got_val)?;
            put_k(cx, stream, k_pos, next_pos)?;
        }
        let cur_br = get_k(cx, stream, k_br)?;
        let next_br = add_js(cx, cur_br, got_val)?;
        put_k(cx, stream, k_br, next_br)?;

        if buffer_fast_untouched(cx, rec)? {
            let k = rec_obj(cx, rec, Rec::Keep)?;
            let bytes = scratch.get(..got).unwrap_or(&scratch);
            let b_res = buffer::new_buffer(cx, k, bytes);
            shared(cx)?.files.keep_read_buf(scratch);
            b_res?
        } else {
            read_step_mutated_buf(cx, rec, scratch, got, n)?
        }
    };
    let push_fn = get_k(cx, stream, k_push)?;
    call_f(cx, push_fn, stream, &[push_arg])?;
    Ok(Local::undefined())
}

fn on_read_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [rec, stream] = slots(cx, data, 0)?;
    let er = args.get(0);
    let bytes_read_v = args.get(1);
    let mut buf = args.get(2);

    let k_io = rec_key_req(cx, rec, Rec::KIsPerformingIo)?;
    let k_destroyed = rec_key_req(cx, rec, Rec::KeyDestroyed)?;
    put_k(cx, stream, k_io, Local::boolean(false))?;

    if truthy_k(cx, stream, k_destroyed)? {
        emit_io_done(cx, rec, stream, er)?;
        return Ok(Local::undefined());
    }

    if cx.to_boolean(er) {
        error_or_destroy(cx, stream, er)?;
        return Ok(Local::undefined());
    }
    let push_arg = if cx.to_number(bytes_read_v)? > 0.0 {
        let k_pos = rec_key_req(cx, rec, Rec::KeyPos)?;
        let k_br = rec_key_req(cx, rec, Rec::KeyBytesRead)?;
        let cur_pos = get_k(cx, stream, k_pos)?;
        if !cur_pos.is_undefined() {
            let next_pos = add_js(cx, cur_pos, bytes_read_v)?;
            put_k(cx, stream, k_pos, next_pos)?;
        }
        let cur_br = get_k(cx, stream, k_br)?;
        let next_br = add_js(cx, cur_br, bytes_read_v)?;
        put_k(cx, stream, k_br, next_br)?;

        let buf_len = get_s(cx, buf, "length")?;
        if !cx.is_strictly_equal(bytes_read_v, buf_len) {
            buf = shrink_buf(cx, rec, buf, bytes_read_v)?;
        }
        buf
    } else {
        Local::null()
    };
    let k_push = rec_key_req(cx, rec, Rec::KeyPush)?;
    let push_fn = get_k(cx, stream, k_push)?;
    call_f(cx, push_fn, stream, &[push_arg])?;
    Ok(Local::undefined())
}

// ---- `WriteStream` constructor & prototype methods -----------------------------------------------

fn write_stream_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = cx.closure_data(args.callee());
    let path = args.get(0);
    let options_arg = args.get(1);
    let ws_ctor = rec_get(cx, rec, Rec::WriteStream);

    let inst = match ctor_setup_inst(cx, this, ws_ctor, nt, path, options_arg)? {
        CtorTarget::Done(v) => return Ok(v),
        CtorTarget::Init(v) => v,
    };

    let options = copy_stream_options(cx, rec, options_arg)?;
    let opts_v: Local<'s> = options.into();
    put_s(cx, opts_v, "decodeStrings", Local::boolean(true))?;
    if !get_s(cx, opts_v, "windowsHandle")?.is_undefined_or_null() {
        refuse_windows_handle(cx, options)?;
    }

    let default_flags = cx.key("w").value();
    ctor_init_fd(cx, rec, inst, options, path, default_flags)?;

    // Match Node 24.22.1 exact short-circuit and fresh-read validation order:
    // `if (!this[kFs].write && !this[kFs].writev) throw ...`
    // `if (this[kFs].write) validateFunction(this[kFs].write, ...)`
    // `if (this[kFs].writev) validateFunction(this[kFs].writev, ...)`
    let w_check = get_fs_s(cx, rec, inst, "write")?;
    if !cx.to_boolean(w_check) {
        let wv_check = get_fs_s(cx, rec, inst, "writev")?;
        if !cx.to_boolean(wv_check) {
            let cur_w = get_fs_s(cx, rec, inst, "write")?;
            let expected: [Word<'_>; 1] = ["function".into()];
            return Err(errors::invalid_arg_type(
                cx,
                &"options.fs.write".into(),
                &expected,
                cur_w,
            ));
        }
    }
    let w_cond = get_fs_s(cx, rec, inst, "write")?;
    if cx.to_boolean(w_cond) {
        let w = get_fs_s(cx, rec, inst, "write")?;
        validate_fn(cx, w, "options.fs.write")?;
    }
    let wv_cond = get_fs_s(cx, rec, inst, "writev")?;
    if cx.to_boolean(wv_cond) {
        let wv = get_fs_s(cx, rec, inst, "writev")?;
        validate_fn(cx, wv, "options.fs.writev")?;
    }
    if truthy_s(cx, opts_v, "autoDestroy")? {
        let close_fn = get_fs_s(cx, rec, inst, "close")?;
        validate_fn(cx, close_fn, "options.fs.close")?;
    }

    let flush_v = get_s(cx, opts_v, "flush")?;
    put_s(cx, inst, "flush", flush_v)?;
    let cur_flush = get_s(cx, inst, "flush")?;
    if cur_flush.is_undefined_or_null() {
        put_s(cx, inst, "flush", Local::boolean(false))?;
    } else {
        validate_ws_flush(cx, rec, inst, cur_flush)?;
    }

    for (fs_k, m_k) in [("write", "_write"), ("writev", "_writev")] {
        let v = get_fs_s(cx, rec, inst, fs_k)?;
        if !cx.to_boolean(v) {
            put_s(cx, inst, m_k, Local::null())?;
        }
    }

    let start_v = get_s(cx, opts_v, "start")?;
    let k_io = rec_key_req(cx, rec, Rec::KIsPerformingIo)?;
    put_s(cx, inst, "start", start_v)?;
    put_s(cx, inst, "pos", Local::undefined())?;
    put_s(cx, inst, "bytesWritten", Local::int32(0))?;
    put_k(cx, inst, k_io, Local::boolean(false))?;
    init_start_pos(cx, inst)?;

    let writable = rec_get(cx, rec, Rec::Writable);
    call_f(cx, writable, inst, &[opts_v])?;

    let enc = get_s(cx, opts_v, "encoding")?;
    if cx.to_boolean(enc) {
        call_m(cx, inst, "setDefaultEncoding", &[enc])?;
    }
    Ok(if nt.is_object() {
        inst
    } else {
        Local::undefined()
    })
}

#[cold]
#[inline(never)]
fn validate_ws_flush<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    inst: Local<'s>,
    cur_flush: Local<'s>,
) -> JsResult<()> {
    validate::boolean(cx, cur_flush, "options.flush".into())?;
    let fsync_fn = get_fs_s(cx, rec, inst, "fsync")?;
    validate_fn(cx, fsync_fn, "options.fs.fsync")
}

fn ws_get_auto_close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    auto_close_op(cx, this, args, "WriteStream", "_writableState", false)
}

fn ws_set_auto_close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    auto_close_op(cx, this, args, "WriteStream", "_writableState", true)
}

fn ws_close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = cx.closure_data(args.callee());
    let cb = args.get(0);
    if cx.to_boolean(cb) {
        if truthy_s(cx, this, "closed")? {
            let k = rec_obj(cx, rec, Rec::Keep)?;
            let proc_obj = get(cx, k, "node:process")?;
            call_m(cx, proc_obj, "nextTick", &[cb])?;
            return Ok(Local::undefined());
        }
        let close_s = rec_get(cx, rec, Rec::KeyClose);
        call_m(cx, this, "on", &[close_s, cb])?;
    }
    if !truthy_s(cx, this, "autoClose")? {
        let on_fn = get_s(cx, this, "on")?;
        let destroy_fn = get_s(cx, this, "destroy")?;
        let finish_s = new_str(cx, "finish")?;
        call_f(cx, on_fn, this, &[finish_s, destroy_fn])?;
    }
    call_m(cx, this, "end", &[])?;
    Ok(Local::undefined())
}

#[cold]
#[inline(never)]
fn make_stream_destroyed_err<'s>(cx: &mut Cx<'s>, what: &str) -> JsResult<Local<'s>> {
    let t = errors::throw_with(cx, Code::StreamDestroyed, &[what]);
    cx.catch_exception(t)
}

#[cold]
#[inline(never)]
fn make_system_failed_err<'s>(cx: &mut Cx<'s>, msg: &str) -> JsResult<Local<'s>> {
    let mut text = Text::new();
    text.push(msg);
    let t = errors::throw(cx, Code::SystemError, text);
    cx.catch_exception(t)
}

#[inline(never)]
fn is_eagain<'s>(cx: &mut Cx<'s>, er: Local<'s>) -> JsResult<bool> {
    if er.is_undefined_or_null() {
        return Ok(false);
    }
    let code = get_s(cx, er, "code")?;
    checks::is_text(cx, code, "EAGAIN")
}

#[inline(never)]
fn ws_do_write<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    this: Local<'s>,
    payload: Local<'s>,
    size_opt: Option<Local<'s>>,
    cb: Local<'s>,
    is_v: bool,
) -> JsResult<Local<'s>> {
    let k_io = rec_key_req(cx, rec, Rec::KIsPerformingIo)?;
    let k_pos = rec_key_req(cx, rec, Rec::KeyPos)?;
    put_k(cx, this, k_io, Local::boolean(true))?;
    let size_v = match size_opt {
        Some(s) => s,
        None => get_s(cx, payload, "length")?,
    };
    let pos = get_k(cx, this, k_pos)?;
    let done_state = cx.new_record(&[rec, this, cb]);
    let done_cb = anon_closure(cx, ws_io_done_cb, 1, done_state.into());
    write_step(cx, rec, this, [payload, size_v, pos, done_cb], 0, is_v)?;

    let cur_pos = get_k(cx, this, k_pos)?;
    if !cur_pos.is_undefined() {
        let delta = if is_v {
            size_v
        } else {
            get_s(cx, payload, "length")?
        };
        let next_pos = add_js(cx, cur_pos, delta)?;
        put_k(cx, this, k_pos, next_pos)?;
    }
    Ok(Local::undefined())
}

fn ws_write<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = cx.closure_data(args.callee());
    ws_do_write(cx, rec, this, args.get(0), None, args.get(2), false)
}

fn ws_writev<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = cx.closure_data(args.callee());
    let data = args.get(0);
    let cb = args.get(1);

    let data_len_v = get_s(cx, data, "length")?;
    let len_n = cx.to_number(data_len_v)?;
    let len = if len_n.is_nan() || len_n <= 0.0 {
        0u64
    } else {
        len_n.ceil().min(u64::MAX as f64) as u64
    };
    let mut chunks = cx.late_array(len);
    let mut size = 0.0f64;
    for i in 0..len {
        cx.poll_interrupt()?;
        let idx_k = cx.to_property_key(Local::number(i as f64))?;
        let entry = get_k(cx, data, idx_k)?;
        let chunk = get_s(cx, entry, "chunk")?;
        cx.put_late(&mut chunks, i, chunk)?;
        let clen_v = get_s(cx, chunk, "length")?;
        size += cx.to_number(clen_v)?;
    }
    let chunks_arr = cx.end_late_array(chunks, len);
    ws_do_write(
        cx,
        rec,
        this,
        chunks_arr.into(),
        Some(Local::number(size)),
        cb,
        true,
    )
}

fn ws_io_done_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [rec, stream, cb] = slots(cx, data, 0)?;
    let er = args.get(0);
    let k_io = rec_key_req(cx, rec, Rec::KIsPerformingIo)?;
    let k_destroyed = rec_key_req(cx, rec, Rec::KeyDestroyed)?;
    put_k(cx, stream, k_io, Local::boolean(false))?;
    let destroyed = truthy_k(cx, stream, k_destroyed)?;
    call_f(cx, cb, Local::undefined(), &[er])?;
    if destroyed {
        emit_io_done(cx, rec, stream, er)?;
    }
    Ok(Local::undefined())
}

#[inline(never)]
fn write_step<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s>,
    stream: Local<'s>,
    io: [Local<'s>; 4],
    retries: i32,
    is_v: bool,
) -> JsResult<()> {
    let [data, size, pos, cb] = io;
    let k_fs = rec_key_req(cx, rec, Rec::KFs)?;
    let k_fd = rec_key_req(cx, rec, Rec::KeyFd)?;
    let fs_obj = get_k(cx, stream, k_fs)?;
    let write_fn = get_s(cx, fs_obj, if is_v { "writev" } else { "write" })?;
    let fd_v = get_k(cx, stream, k_fd)?;
    let state = cx.new_record(&[
        rec,
        stream,
        size,
        pos,
        cb,
        Local::int32(retries),
        Local::boolean(is_v),
    ]);
    let on_done = anon_closure(cx, on_write_step_cb, 3, state.into());
    if is_v {
        // Node 24.22.1 passes `this.pos` (not the `pos` parameter) to `this[kFs].writev`.
        let k_pos = rec_key_req(cx, rec, Rec::KeyPos)?;
        let this_pos = get_k(cx, stream, k_pos)?;
        call_f(cx, write_fn, fs_obj, &[fd_v, data, this_pos, on_done])?;
    } else {
        call_f(
            cx,
            write_fn,
            fs_obj,
            &[fd_v, data, Local::int32(0), size, pos, on_done],
        )?;
    }
    Ok(())
}

fn on_write_step_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let st = cx.closure_data(args.callee());
    let [rec, stream, size_v, pos_v, cb, retries_v, is_v_val] = slots(cx, st, 0)?;
    let is_v = is_v_val.as_bool() == Some(true);
    let mut er = args.get(0);
    let mut bw_v = args.get(1);
    let buf_arg = args.get(2);

    if is_eagain(cx, er)? {
        er = Local::null();
        bw_v = Local::int32(0);
    }

    let k_destroyed = rec_key_req(cx, rec, Rec::KeyDestroyed)?;
    if truthy_k(cx, stream, k_destroyed)? || cx.to_boolean(er) {
        let err = if cx.to_boolean(er) {
            er
        } else {
            make_stream_destroyed_err(cx, if is_v { "writev" } else { "write" })?
        };
        return call_f(cx, cb, Local::undefined(), &[err]);
    }

    let cur_bw = get_s(cx, stream, "bytesWritten")?;
    let next_bw = add_js(cx, cur_bw, bw_v)?;
    put_s(cx, stream, "bytesWritten", next_bw)?;

    let retries = if cx.to_boolean(bw_v) {
        0
    } else {
        retries_v.as_int32().unwrap_or(0) + 1
    };
    let sz_n = cx.to_number(size_v)?;
    let bw_n = cx.to_number(bw_v)?;
    let next_size = Local::number(sz_n - bw_n);
    let next_pos = add_js(cx, pos_v, bw_v)?;

    if retries > 5 {
        let err = make_system_failed_err(
            cx,
            if is_v {
                "writev failed"
            } else {
                "write failed"
            },
        )?;
        call_f(cx, cb, Local::undefined(), &[err])?;
    } else if cx.to_boolean(next_size) {
        let next_data = if is_v {
            let buf_ctor = ensure_buffer_info(cx, rec)?;
            let joined = call_m(cx, buf_ctor, "concat", &[buf_arg])?;
            let rest = call_m(cx, joined, "slice", &[bw_v])?;
            cx.create_array_from_list(&[rest])?.into()
        } else {
            call_m(cx, buf_arg, "slice", &[bw_v])?
        };
        write_step(
            cx,
            rec,
            stream,
            [next_data, next_size, next_pos, cb],
            retries,
            is_v,
        )?;
    } else {
        call_f(cx, cb, Local::undefined(), &[])?;
    }
    Ok(Local::undefined())
}

// ---- Arithmetic helper ---------------------------------------------------------------------------

/// Numeric `+` matching JS `a + b` for byte/position counters.
#[inline]
fn add_js<'s>(cx: &mut Cx<'s>, a: Local<'s>, b: Local<'s>) -> JsResult<Local<'s>> {
    if let (Some(an), Some(bn)) = (a.as_number(), b.as_number()) {
        return Ok(Local::number(an + bn));
    }
    add_js_slow(cx, a, b)
}

#[cold]
#[inline(never)]
fn add_js_slow<'s>(cx: &mut Cx<'s>, a: Local<'s>, b: Local<'s>) -> JsResult<Local<'s>> {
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

// ---- Unit tests ----------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, PoisonError};

    use super::*;
    use crate::runtime::Runtime;
    use crate::{Entry, EntryKind, RuntimeOptions, Stdio};

    struct FastPathsReset<'a>(&'a mut Runtime);

    impl Drop for FastPathsReset<'_> {
        fn drop(&mut self) {
            let _ = self.0.isolate().with_cx(|cx| {
                cx.set_human_fast_paths(true);
                Ok(())
            });
        }
    }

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

    /// Verifies `fs.createReadStream` / `fs.createWriteStream` produce identical output with
    /// `human_fast_paths(true)` and `human_fast_paths(false)`.
    #[test]
    fn fs_streams_match_with_human_fast_paths_off() {
        const CODE: &str = r#"
            // Pre-load sibling modules whose own init/pool paths rely on set_dense_item before
            // disabling human fast paths so this test isolates fs/streams.rs.
            require('node:events');
            const bAbc = require('node:buffer').Buffer.from('abc');
            const bDef = Buffer.from('def');
            const bGhi = Buffer.from('ghi');
            const bXyz = Buffer.from('xyz');
            const b1234 = Buffer.from('1234');
            new (require('node:string_decoder').StringDecoder)('utf8');
            const fs = require('node:fs');
            const os = require('node:os');
            const path = require('node:path');
            const { Readable, Writable } = require('node:stream');
            __setFastPaths(__fastFlag);
            (async () => {
              const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-streams-fp-'));
              try {
                const f = path.join(dir, 'in.txt');
                const payload = 'hello-fs-streams-'.repeat(80);
                fs.writeFileSync(f, payload);

                // 1. Default ReadStream (exercises fast template + fast open/read/close)
                const chunks = [];
                const rs = fs.createReadStream(f);
                const rEvents = [];
                rs.on('open', (fd) => rEvents.push('open:' + (typeof fd)));
                rs.on('ready', () => rEvents.push('ready'));
                rs.on('data', (c) => chunks.push([c.length, c.byteOffset, c.buffer.byteLength, Buffer.isBuffer(c)]));
                await new Promise((r) => rs.on('close', r));
                const total = chunks.reduce((a, b) => a + b[0], 0);
                console.log('rs1', rEvents.join(','), chunks.length, total === payload.length,
                  chunks.every((x) => x[1] === 0 && x[2] === x[0] && x[3]),
                  rs.bytesRead === payload.length, rs.pending, rs instanceof fs.ReadStream, rs instanceof Readable);

                // 2. Range + Buffer path identity + encoding
                const fBuf = Buffer.from(f);
                const rs2 = fs.createReadStream(fBuf, { start: 6, end: 15, encoding: 'utf8', highWaterMark: 4 });
                let s2 = '';
                for await (const c of rs2) s2 += c;
                console.log('rs2', rs2.path === fBuf, s2, rs2.bytesRead);

                // 3. WriteStream + writev (cork/uncork) + flush
                const out = path.join(dir, 'out.txt');
                const ws = fs.createWriteStream(out, { flush: true });
                ws.cork();
                ws.write(bAbc);
                ws.write(bDef);
                ws.uncork();
                ws.end(bGhi);
                await new Promise((r) => ws.on('close', r));
                console.log('ws', fs.readFileSync(out, 'utf8'), ws.bytesWritten, ws.pending, ws instanceof Writable);

                // 3b. Default WriteStream (undefined options -> exercises default-opts fast path)
                const outDef = path.join(dir, 'out-def.txt');
                const wsDef = fs.createWriteStream(outDef);
                wsDef.end(bXyz);
                await new Promise((r) => wsDef.on('close', r));
                console.log('wsDef', fs.readFileSync(outDef, 'utf8'), wsDef.bytesWritten, wsDef.flags, wsDef.mode, wsDef.flush, wsDef.autoClose);

                // 4. Custom options.fs + EAGAIN retry
                let eagain = 0;
                const wout = [];
                const ws2 = fs.createWriteStream(null, {
                  fd: 1,
                  autoClose: false,
                  fs: {
                    write(_fd, buf, _off, len, _pos, cb) {
                      if (eagain++ === 0) return cb(Object.assign(new Error('again'), { code: 'EAGAIN' }), 0, buf);
                      const half = Math.max(1, len >> 1);
                      wout.push(buf.subarray(0, half).toString());
                      cb(null, half, buf);
                    },
                    close(_fd, cb) { cb(); },
                  },
                });
                ws2.end(b1234);
                await new Promise((r) => ws2.on('finish', r));
                console.log('eagain', eagain, wout.join('|'), ws2.bytesWritten);

                // 5. FileHandle createReadStream
                const fh = await fs.promises.open(f, 'r');
                const fhrs = fh.createReadStream({ start: 0, end: 4, encoding: 'utf8' });
                let fhText = '';
                for await (const c of fhrs) fhText += c;
                console.log('fh', fhText, fh.fd);

                // 6. Replaced Buffer.allocUnsafeSlow & Buffer.prototype.copy
                let allocCalls = 0, copyCalls = 0;
                const origAlloc = Buffer.allocUnsafeSlow;
                const origCopy = Buffer.prototype.copy;
                Buffer.allocUnsafeSlow = function(n) { allocCalls++; return origAlloc.call(this, n); };
                Buffer.prototype.copy = function(...a) { copyCalls++; return origCopy.apply(this, a); };
                try {
                  let n = 0;
                  for await (const c of fs.createReadStream(f)) n += c.length;
                  console.log('patched-buf', n === payload.length, allocCalls >= 2, copyCalls >= 1);
                } finally {
                  Buffer.allocUnsafeSlow = origAlloc;
                  Buffer.prototype.copy = origCopy;
                }
              } finally {
                fs.rmSync(dir, { recursive: true, force: true });
              }
            })();
        "#;

        let (s_on, out_on) = run_with_fast_paths(CODE, true);
        let (s_off, out_off) = run_with_fast_paths(CODE, false);
        assert_eq!(s_on, 0, "fast_paths=true failed:\n{out_on}");
        assert_eq!(s_off, 0, "fast_paths=false failed:\n{out_off}");
        assert_eq!(out_on, out_off);
        assert!(out_on.contains("patched-buf true true true"));
    }

    /// Locks the `ep9:buffer` record slots (`BUF_REC_*`) and `StreamRec` key/symbol tables.
    #[test]
    fn buffer_record_slots_match_streams_constants() {
        assert_eq!(
            SYM_NAMES.split(' ').count(),
            Rec::KHandle as usize - Rec::KIoDone as usize + 1
        );
        assert_eq!(
            HOT_KEY_NAMES.split(' ').count(),
            Rec::KeyPrototype as usize - Rec::KeyFd as usize + 1
        );
        let cap = Arc::new(Mutex::new(Vec::<u8>::new()));
        let opts = RuntimeOptions {
            entry: Entry::Eval {
                code: String::new(),
                kind: EntryKind::Auto,
            },
            stdio: Stdio::Capture(cap),
            ..RuntimeOptions::default()
        };
        let Ok(mut rt) = Runtime::new(opts) else {
            return;
        };
        let ok = rt.isolate().with_cx(|cx| {
            let k = crate::keep::of_global(cx)?;
            let buf_mod = crate::node::get(cx, k, "node:buffer")?;
            let ctor = cx.get_v(buf_mod, "Buffer")?;
            let proto = cx.get_v(ctor, "prototype")?;
            let slow = cx.get_v(ctor, "allocUnsafeSlow")?;
            let rec = crate::keep::mods_get(cx, k, buffer::RECORD)?.unwrap_or(Local::undefined());
            let [r_ctor] = slots(cx, rec, BUF_REC_CTOR)?;
            let [r_proto] = slots(cx, rec, BUF_REC_PROTO)?;
            let [r_slow, r_slow_key] = slots(cx, rec, BUF_REC_SLOW_FN)?;
            let copy_fn = cx.get_v(proto, "copy")?;
            assert!(r_ctor.is_same_bits(&ctor));
            assert!(r_proto.is_same_bits(&proto));
            assert!(r_slow.is_same_bits(&slow));
            assert!(checks::is_text(cx, r_slow_key, "allocUnsafeSlow")?);
            assert!(cx.closure_data(copy_fn).is_same_bits(&rec));
            assert!(verify_native_buffer_copy(cx, copy_fn)?);
            Ok(())
        });
        assert!(ok.is_ok(), "{ok:?}");
    }

    /// Verifies `open_step_fn` never blocks the event loop or process shutdown on a FIFO —
    /// including when the path becomes a FIFO between `createReadStream` and the POLL turn, and
    /// when a relative FIFO path's cwd changes between poll 1 and poll 2.
    #[cfg(unix)]
    #[test]
    fn fs_streams_fifo_does_not_block_loop_or_exit() {
        const CODE: &str = r#"
            const fs = require('node:fs');
            const os = require('node:os');
            const path = require('node:path');
            const { execFileSync } = require('node:child_process');
            (async () => {
              const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fifo-'));
              try {
                // 1. Existing FIFO opened by both ReadStream & WriteStream in one process.
                const f1 = path.join(dir, 'p1');
                execFileSync('mkfifo', [f1]);
                const rs1 = fs.createReadStream(f1, { encoding: 'utf8' });
                const ws1 = fs.createWriteStream(f1);
                ws1.end('hello-fifo-1');
                let got1 = '';
                for await (const c of rs1) got1 += c;

                // 2. Path replaced by a FIFO *after* createReadStream, before POLL runs.
                const f2 = path.join(dir, 'p2');
                fs.writeFileSync(f2, 'regular');
                const rs2 = fs.createReadStream(f2, { encoding: 'utf8' });
                fs.unlinkSync(f2);
                execFileSync('mkfifo', [f2]);
                const ws2 = fs.createWriteStream(f2);
                ws2.end('hello-fifo-2');
                let got2 = '';
                for await (const c of rs2) got2 += c;

                console.log('fifo', got1, got2);
              } finally {
                fs.rmSync(dir, { recursive: true, force: true });
              }
            })();
        "#;
        let (status, out) = run_with_fast_paths(CODE, true);
        assert_eq!(status, 0, "fifo test failed:\n{out}");
        assert_eq!(out.trim(), "fifo hello-fifo-1 hello-fifo-2");

        // 2b. Relative FIFO path whose runtime cwd changes in CHECK 1 (between POLL 1's
        // `open_step_fn` and POLL 2's fallback `step_open`). Uses an isolated Runtime with
        // `RuntimeOptions::cwd` and a runtime-local `proc.cwd.set` helper so it never mutates
        // the test process's global OS cwd across parallel unit tests.
        fn host_set_rt_cwd<'s>(
            cx: &mut Cx<'s>,
            _this: Local<'s>,
            args: Args<'s>,
            _nt: Local<'s>,
        ) -> JsResult<Local<'s>> {
            let dir = cx.to_rust_string(args.get(0))?;
            shared(cx)?.proc.cwd.set(std::path::PathBuf::from(dir));
            Ok(Local::undefined())
        }
        let rel_dir = std::env::temp_dir().join(format!("ep9-fifo-rel-{}", std::process::id()));
        let dir_a = rel_dir.join("a");
        let dir_b = rel_dir.join("b");
        let _ = std::fs::remove_dir_all(&rel_dir);
        let _ = std::fs::create_dir_all(&dir_a);
        let _ = std::fs::create_dir_all(&dir_b);
        let _ = std::fs::write(dir_b.join("shared"), "KEEP-INTACT");
        let rel_code = format!(
            r#"
            const fs = require('node:fs');
            const {{ execFileSync }} = require('node:child_process');
            const fifoA = {fifo_a:?};
            const dirB = {dir_b:?};
            const fileB = {file_b:?};
            execFileSync('mkfifo', [fifoA]);
            // Turn 0: `_construct` queues `open_step_fn` on POLL 1 (cwd = dirA); `setImmediate`
            // runs in CHECK 1 (after POLL 1, before POLL 2) and switches cwd to dirB.
            const wsRel = fs.createWriteStream('shared');
            const rsRel = fs.createReadStream(fifoA, {{ encoding: 'utf8' }});
            const wsClosed = new Promise((r) => wsRel.on('close', r));
            let moved = false;
            setImmediate(() => {{ __setRtCwd(dirB); moved = true; }});
            wsRel.end('rel-fifo-ok');
            (async () => {{
              let gotRel = '';
              for await (const c of rsRel) gotRel += c;
              await wsClosed;
              const kept = fs.readFileSync(fileB, 'utf8');
              // Item 13: Relative FIFO open error keeps relative path in both `err.path` and
              // `err.message` (not the resolved absolute path).
              let relErrOk = true;
              if (!process.getuid || process.getuid() !== 0) {{
                const noacc = dirB + '/noacc';
                execFileSync('mkfifo', [noacc]);
                fs.chmodSync(noacc, 0o000);
                try {{
                  const rsNoAcc = fs.createReadStream('noacc');
                  const e = await new Promise((r) => rsNoAcc.on('error', r));
                  relErrOk = e.path === 'noacc'
                    && e.message.includes("'noacc'")
                    && !e.message.includes(dirB);
                }} finally {{
                  try {{ fs.chmodSync(noacc, 0o600); }} catch {{}}
                }}
              }}
              console.log('fifo-rel', gotRel, kept, moved, process.cwd() === dirB, relErrOk);
            }})();
        "#,
            fifo_a = dir_a.join("shared").to_string_lossy(),
            dir_b = dir_b.to_string_lossy(),
            file_b = dir_b.join("shared").to_string_lossy(),
        );
        let rel_out: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let rel_opts = RuntimeOptions {
            entry: Entry::Eval {
                code: rel_code,
                kind: EntryKind::Auto,
            },
            cwd: Some(dir_a),
            stdio: Stdio::Capture(Arc::clone(&rel_out)),
            ..RuntimeOptions::default()
        };
        let rel_rt = Runtime::new(rel_opts);
        if let Err(e) = &rel_rt {
            let _ = std::fs::remove_dir_all(&rel_dir);
            assert!(rel_rt.is_ok(), "Runtime::new failed: {e}");
        }
        if let Ok(mut rt) = rel_rt {
            let reg = rt.isolate().with_cx(|cx| {
                let g = cx.global();
                let f =
                    cx.new_builtin_closure(host_set_rt_cwd, "__setRtCwd", 1, Local::undefined());
                cx.put(g, "__setRtCwd", f)?;
                Ok(())
            });
            assert!(reg.is_ok(), "{reg:?}");
            let s = rt.run_main();
            let text =
                String::from_utf8_lossy(&rel_out.lock().unwrap_or_else(PoisonError::into_inner))
                    .into_owned();
            let _ = std::fs::remove_dir_all(&rel_dir);
            assert_eq!(s, 0, "fifo rel test failed:\n{text}");
            assert_eq!(
                text.trim(),
                "fifo-rel rel-fifo-ok KEEP-INTACT true true true"
            );
        }

        // 3. Pending FIFO open after `_construct` has queued `open_step_fn` must not hang in
        // `last_calls` (`early = true`) while the FIFO is still present on disk.
        let exit_dir = std::env::temp_dir().join(format!("ep9-fifo-exit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&exit_dir);
        let _ = std::fs::create_dir_all(&exit_dir);
        let exit_fifo = exit_dir.join("p");
        let exit_code = format!(
            r#"
            const fs = require('node:fs');
            const {{ execFileSync }} = require('node:child_process');
            const f = {fifo:?};
            execFileSync('mkfifo', [f]);
            const rs = fs.createReadStream(f);
            rs.on('error', () => {{}});
            // Wait until `_construct` has run on nextTick and queued `open_step_fn`, then exit
            // while the FIFO still exists so `last_calls` runs with `early = true`.
            process.nextTick(() => process.nextTick(() => process.exit(0)));
        "#,
            fifo = exit_fifo.to_string_lossy()
        );
        let (exit_status, exit_out) = run_with_fast_paths(&exit_code, true);
        let _ = std::fs::remove_dir_all(&exit_dir);
        assert_eq!(exit_status, 0, "fifo exit test failed:\n{exit_out}");
    }

    /// Verifies `FileHandleOperations` routes both synchronous throws and `await_host` failures
    /// (own and inherited throwing `Promise.prototype.constructor`) through the async error
    /// callback with zero unhandled rejections, closing the stream and handle cleanly.
    #[test]
    fn fs_streams_fh_throwing_promise_ctor_closes_cleanly() {
        const CODE: &str = r#"
            const fs = require('node:fs');
            const os = require('node:os');
            const path = require('node:path');
            let unhandled = 0;
            process.on('unhandledRejection', () => { unhandled++; });
            (async () => {
              const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fh-ctor-'));
              try {
                const f = path.join(dir, 'a.txt');
                fs.writeFileSync(f, 'abcdef');
                // 1. Own throwing constructor getter on returned Promise
                const fh1 = await fs.promises.open(f, 'r');
                fh1.read = () => {
                  const p = Promise.resolve({ bytesRead: 0, buffer: Buffer.alloc(0) });
                  Object.defineProperty(p, 'constructor', {
                    get() { throw new Error('ctor-boom'); },
                  });
                  return p;
                };
                const rs1 = fh1.createReadStream();
                const evs1 = [];
                rs1.on('error', (e) => evs1.push('err:' + e.message));
                rs1.on('close', () => evs1.push('close'));
                rs1.on('data', () => {});
                await new Promise((r) => rs1.on('close', r));
                await new Promise((r) => setTimeout(r, 10));
                const u1 = unhandled;

                // 2. Inherited throwing Promise.prototype.constructor getter
                const fh2 = await fs.promises.open(f, 'r');
                const origDesc = Object.getOwnPropertyDescriptor(Promise.prototype, 'constructor');
                const evs2 = [];
                try {
                  fh2.read = () => Promise.resolve({ bytesRead: 0, buffer: Buffer.alloc(0) });
                  let resolve2;
                  const closed2 = new Promise((r) => { resolve2 = r; });
                  Object.defineProperty(closed2, 'constructor', { value: Promise, configurable: true });
                  const rs2 = fh2.createReadStream();
                  rs2.on('error', (e) => evs2.push('err:' + e.message));
                  rs2.on('close', () => {
                    Object.defineProperty(Promise.prototype, 'constructor', origDesc);
                    evs2.push('close');
                    resolve2();
                  });
                  Object.defineProperty(Promise.prototype, 'constructor', {
                    configurable: true,
                    get() { throw new Error('proto-ctor-boom'); },
                  });
                  rs2.on('data', () => {});
                  await closed2;
                } finally {
                  Object.defineProperty(Promise.prototype, 'constructor', origDesc);
                }
                await new Promise((r) => setTimeout(r, 10));
                const uBefore3 = unhandled;

                // 3. Synchronous throw from fh.read while Promise.prototype.constructor also throws:
                // must deliver sync-boom once without creating a synthetic rejected promise or
                // emitting unhandledRejection.
                const fh3 = await fs.promises.open(f, 'r');
                const evs3 = [];
                try {
                  fh3.read = () => { throw new Error('sync-boom'); };
                  let resolve3;
                  const closed3 = new Promise((r) => { resolve3 = r; });
                  Object.defineProperty(closed3, 'constructor', { value: Promise, configurable: true });
                  const rs3 = fh3.createReadStream({ autoClose: false });
                  rs3.on('error', (e) => {
                    Object.defineProperty(Promise.prototype, 'constructor', origDesc);
                    evs3.push('err:' + e.message);
                    rs3.destroy();
                  });
                  rs3.on('close', () => {
                    Object.defineProperty(Promise.prototype, 'constructor', origDesc);
                    evs3.push('close');
                    resolve3();
                  });
                  Object.defineProperty(Promise.prototype, 'constructor', {
                    configurable: true,
                    get() { throw new Error('proto-ctor-boom'); },
                  });
                  rs3.on('data', () => {});
                  await closed3;
                } finally {
                  Object.defineProperty(Promise.prototype, 'constructor', origDesc);
                  await fh3.close();
                }

                await new Promise((r) => setTimeout(r, 10));
                const u3 = unhandled - uBefore3;
                console.log('fh-ctor', evs1.join(','), fh1.fd, evs2.join(','), fh2.fd, evs3.join(','), fh3.fd, 'u1:' + u1, 'u3:' + u3);
              } finally {
                fs.rmSync(dir, { recursive: true, force: true });
              }
            })();
        "#;
        let (status, out) = run_with_fast_paths(CODE, true);
        assert_eq!(status, 0, "fh ctor test failed:\n{out}");
        assert_eq!(
            out.trim(),
            "fh-ctor err:ctor-boom,close -1 err:proto-ctor-boom,close -1 err:sync-boom,close -1 u1:0 u3:0"
        );
    }

    /// Verifies (1) `String.prototype.{href,origin,protocol}` URL conversion on actual `file:` URL
    /// strings in both constructor and `_construct` matches Node 24.22.1 under both fast-path
    /// settings, (2) a one-shot `Writable.prototype.end` getter reentering `fs.createWriteStream`
    /// during class init leaves both streams working, and (3) a one-shot throwing
    /// `node:stream.Writable` getter does not poison later `fs.createWriteStream` calls.
    #[test]
    fn fs_streams_url_string_proto_and_reentrant_end_getter() {
        const URL_CODE: &str = r#"
            require('node:events');
            const bA = require('node:buffer').Buffer.from('URL-A');
            const bB = Buffer.from('URL-B');
            const fs = require('node:fs');
            const os = require('node:os');
            const path = require('node:path');
            const { pathToFileURL } = require('node:url');
            __setFastPaths(__fastFlag);
            (async () => {
              const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-url-str-'));
              try {
                // A. Constructor converts file:// URL string while String.prototype URL props are set.
                const target = path.join(dir, 'target.txt');
                fs.writeFileSync(target, 'OLD');
                const url = pathToFileURL(target);
                String.prototype.href = url.href;
                String.prototype.origin = url.origin;
                String.prototype.protocol = url.protocol;
                let ws1;
                try {
                  ws1 = fs.createWriteStream(url.href);
                } finally {
                  delete String.prototype.href;
                  delete String.prototype.origin;
                  delete String.prototype.protocol;
                }
                ws1.end(bA);
                await new Promise((r) => ws1.on('close', r));

                // B. _construct converts file:// URL string written to stream.path before open.
                const target2 = path.join(dir, 'target2.txt');
                const lit2 = path.join(dir, 'lit2.txt');
                fs.writeFileSync(lit2, 'KEEP-LIT2');
                const url2 = pathToFileURL(target2);
                const ws2 = fs.createWriteStream(lit2);
                ws2.path = url2.href;
                String.prototype.href = url2.href;
                String.prototype.origin = url2.origin;
                String.prototype.protocol = url2.protocol;
                try {
                  ws2.end(bB);
                  await new Promise((r) => ws2.on('close', r));
                } finally {
                  delete String.prototype.href;
                  delete String.prototype.origin;
                  delete String.prototype.protocol;
                }
                console.log(
                  'url-str',
                  ws1.path === target,
                  fs.readFileSync(target, 'utf8'),
                  fs.readFileSync(lit2, 'utf8'),
                  fs.readFileSync(target2, 'utf8'),
                );
              } finally {
                fs.rmSync(dir, { recursive: true, force: true });
              }
            })();
        "#;
        let (sa, outa) = run_with_fast_paths(URL_CODE, true);
        let (sb, outb) = run_with_fast_paths(URL_CODE, false);
        assert_eq!(sa, 0, "url-str fast=true failed:\n{outa}");
        assert_eq!(sb, 0, "url-str fast=false failed:\n{outb}");
        assert_eq!(outa, outb);
        assert_eq!(outa.trim(), "url-str true URL-A KEEP-LIT2 URL-B");

        const REENTRANT_CODE: &str = r#"
            const fs = require('node:fs');
            const os = require('node:os');
            const path = require('node:path');
            const { Writable } = require('node:stream');
            (async () => {
              const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-reent-end-'));
              const origDesc = Object.getOwnPropertyDescriptor(Writable.prototype, 'end');
              try {
                const fInner = path.join(dir, 'inner.txt');
                const fOuter = path.join(dir, 'outer.txt');
                let fired = false;
                let innerWs = null;
                let innerClosed = null;
                Object.defineProperty(Writable.prototype, 'end', {
                  configurable: true,
                  get() {
                    if (!fired) {
                      fired = true;
                      Object.defineProperty(Writable.prototype, 'end', origDesc);
                      innerWs = fs.createWriteStream(fInner);
                      innerClosed = new Promise((r) => innerWs.on('close', r));
                      innerWs.end('INNER');
                    }
                    return origDesc.value;
                  },
                });
                const outerWs = fs.createWriteStream(fOuter);
                const outerClosed = new Promise((r) => outerWs.on('close', r));
                outerWs.end('OUTER');
                await Promise.all([innerClosed, outerClosed]);
                console.log(
                  'reent-end',
                  fired,
                  innerWs instanceof fs.WriteStream,
                  outerWs instanceof fs.WriteStream,
                  fs.readFileSync(fInner, 'utf8'),
                  fs.readFileSync(fOuter, 'utf8'),
                );
              } finally {
                Object.defineProperty(Writable.prototype, 'end', origDesc);
                fs.rmSync(dir, { recursive: true, force: true });
              }
            })();
        "#;
        let (sr, outr) = run_with_fast_paths(REENTRANT_CODE, true);
        assert_eq!(sr, 0, "reent-end failed:\n{outr}");
        assert_eq!(outr.trim(), "reent-end true true true INNER OUTER");

        const POISON_CODE: &str = r#"
            const fs = require('node:fs');
            const os = require('node:os');
            const path = require('node:path');
            const streamMod = require('node:stream');
            (async () => {
              const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-stream-poison-'));
              const origW = Object.getOwnPropertyDescriptor(streamMod, 'Writable');
              try {
                const f = path.join(dir, 'retry.txt');
                let threw = '';
                Object.defineProperty(streamMod, 'Writable', {
                  configurable: true,
                  get() { throw new Error('writable-boom'); },
                });
                try {
                  fs.createWriteStream(f);
                } catch (e) {
                  threw = e.message;
                } finally {
                  Object.defineProperty(streamMod, 'Writable', origW);
                }
                const ws = fs.createWriteStream(f);
                ws.end('RETRY-OK');
                await new Promise((r) => ws.on('close', r));
                console.log('poison-retry', threw, fs.readFileSync(f, 'utf8'));
              } finally {
                Object.defineProperty(streamMod, 'Writable', origW);
                fs.rmSync(dir, { recursive: true, force: true });
              }
            })();
        "#;
        let (sp, outp) = run_with_fast_paths(POISON_CODE, true);
        assert_eq!(sp, 0, "poison-retry failed:\n{outp}");
        assert_eq!(outp.trim(), "poison-retry writable-boom RETRY-OK");

        // 4. `_construct` validates `mode` before `flags` and matches JS double-read on `this.open`.
        const OPEN_ORDER_CODE: &str = r#"
            require('node:events');
            const fs = require('node:fs');
            __setFastPaths(__fastFlag);
            (async () => {
              const rsBad = fs.createReadStream('/tmp/ep9-never-opened', {
                flags: 'NO_SUCH_FLAG',
                mode: Symbol('m'),
              });
              const errCode = await new Promise((r) => rsBad.on('error', (e) => r(e.code)));

              let openReads = 0;
              let customRan = false;
              const rsTog = fs.createReadStream('/tmp/ep9-never-opened', { autoClose: false });
              const origOpen = fs.ReadStream.prototype.open;
              Object.defineProperty(rsTog, 'open', {
                configurable: true,
                get() {
                  openReads++;
                  if (openReads === 1) return origOpen;
                  return function() {
                    customRan = true;
                    this.emit('open', 77);
                  };
                },
              });
              const openedFd = await new Promise((r) => rsTog.on('open', r));
              rsTog.destroy();
              console.log('open-order', errCode, customRan, openedFd);
            })();
        "#;
        let (so_on, outo_on) = run_with_fast_paths(OPEN_ORDER_CODE, true);
        let (so_off, outo_off) = run_with_fast_paths(OPEN_ORDER_CODE, false);
        assert_eq!(so_on, 0, "open-order fast=true failed:\n{outo_on}");
        assert_eq!(so_off, 0, "open-order fast=false failed:\n{outo_off}");
        assert_eq!(outo_on, outo_off);
        assert_eq!(outo_on.trim(), "open-order ERR_INVALID_ARG_TYPE true 77");
    }

    /// Verifies (1) replacing `fs.ReadStream.prototype` on the lazy class proxy BEFORE the
    /// first `createReadStream()` is honored, (2) a `kIsPerformingIO` setter switching `this.fd`
    /// reads from the replacement fd identically with fast paths on and off, and (3) `is_rs_proto_safe`
    /// enters the fast path when prototypes are pristine.
    #[test]
    fn fs_streams_lazy_proxy_proto_and_kio_setter() {
        // 1. Lazy proxy prototype replacement before first `createReadStream()`.
        const LAZY_CODE: &str = r#"
            const fs = require('node:fs');
            const os = require('node:os');
            const path = require('node:path');
            (async () => {
              const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-lazy-proto-'));
              try {
                const f = path.join(dir, 'a.txt');
                fs.writeFileSync(f, 'hi');
                const RS = fs.ReadStream; // lazy class proxy before any createReadStream()
                const origProto = RS.prototype;
                const customProto = Object.create(origProto);
                customProto.tag = 'lazy-custom';
                RS.prototype = customProto;
                try {
                  const rs = fs.createReadStream(f);
                  console.log('lazy-proto', Object.getPrototypeOf(rs) === customProto, rs instanceof fs.ReadStream, rs.tag);
                  rs.destroy();
                  await new Promise((r) => rs.on('close', r));
                } finally {
                  RS.prototype = origProto;
                }
              } finally {
                fs.rmSync(dir, { recursive: true, force: true });
              }
            })();
        "#;
        let (s1, out1) = run_with_fast_paths(LAZY_CODE, true);
        assert_eq!(s1, 0, "lazy proto test failed:\n{out1}");
        assert_eq!(out1.trim(), "lazy-proto true true lazy-custom");

        // 2. Setter on `kIsPerformingIO` switching `this.fd` between two real open fds.
        const KIO_CODE: &str = r#"
            require('node:events');
            const _b = require('node:buffer').Buffer.from('pre');
            const fs = require('node:fs');
            const os = require('node:os');
            const path = require('node:path');
            __setFastPaths(__fastFlag);
            (async () => {
              const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-kio-set-'));
              try {
                const f1 = path.join(dir, 'one.txt');
                const f2 = path.join(dir, 'two.txt');
                fs.writeFileSync(f1, 'FIRST');
                fs.writeFileSync(f2, 'SECOND');
                const fd1 = fs.openSync(f1, 'r');
                const fd2 = fs.openSync(f2, 'r');
                const rs = fs.createReadStream(null, { fd: fd1, autoClose: false });
                const kIo = Object.getOwnPropertySymbols(rs).find((s) => s.description === 'kIsPerformingIO');
                let val = rs[kIo];
                let switched = false;
                Object.defineProperty(rs, kIo, {
                  configurable: true,
                  get() { return val; },
                  set(v) {
                    val = v;
                    if (v && !switched) { switched = true; rs.fd = fd2; }
                  },
                });
                let got = '';
                for await (const c of rs) got += c.toString('utf8');
                fs.closeSync(fd1);
                fs.closeSync(fd2);
                console.log('kio-switch', got, switched);
              } finally {
                fs.rmSync(dir, { recursive: true, force: true });
              }
            })();
        "#;
        let (sa, outa) = run_with_fast_paths(KIO_CODE, true);
        let (sb, outb) = run_with_fast_paths(KIO_CODE, false);
        assert_eq!(sa, 0, "kio fast=true failed:\n{outa}");
        assert_eq!(sb, 0, "kio fast=false failed:\n{outb}");
        assert_eq!(outa, outb);
        assert_eq!(outa.trim(), "kio-switch SECOND true");

        // 3. Assert `is_rs_proto_safe` returns `true` when prototypes are pristine.
        let cap = Arc::new(Mutex::new(Vec::<u8>::new()));
        let opts = RuntimeOptions {
            entry: Entry::Eval {
                code: String::from("require('node:fs').createReadStream;"),
                kind: EntryKind::Auto,
            },
            stdio: Stdio::Capture(cap),
            ..RuntimeOptions::default()
        };
        let Ok(mut rt) = Runtime::new(opts) else {
            return;
        };
        assert_eq!(rt.run_main(), 0);
        let safe = rt.isolate().with_cx(|cx| {
            let k = crate::keep::of_global(cx)?;
            let fs_mod = crate::node::get(cx, k, "node:fs")?;
            let crs = cx.get_v(fs_mod, "createReadStream")?;
            let more_rec = cx.closure_data(crs);
            let rec = ensure_rec(cx, more_rec)?;
            let _ = ensure_stream_class(cx, rec, false)?;
            is_rs_proto_safe(cx, rec)
        });
        assert_eq!(
            safe.ok(),
            Some(true),
            "pristine ReadStream fast path must be active"
        );
    }

    /// Second-reader audit regressions:
    /// - B1a: post-warmup mutation of `String.prototype.href` and `ReadStream[Symbol.hasInstance]`
    ///   must invalidate `RsProtoEpoch`.
    /// - B1b: `EventEmitter[Symbol.hasInstance]` on ancestor chain must invalidate fast path.
    /// - B3: throws inside `FileHandleOperations` settlement must trigger `unhandledRejection`
    ///   (not `uncaughtException`).
    /// - B4: slow `ensure_buffer_info` / `Buffer.concat` must NOT invoke user
    ///   `Uint8Array.prototype.byteLength` getter.
    /// - B6: `WriteStream` with invalid `options.fs.write` short-circuits before reading `writev`.
    /// - Items 14/15: `_construct`/`open` `.prototype` descriptors + `emitWarning` `ctor`,
    ///   `Reflect.construct` with non-object `newTarget.prototype`, and JS `+` string concat.
    #[test]
    fn fs_streams_audit_regressions() {
        const CODE: &str = r#"
            const fs = require('node:fs');
            const os = require('node:os');
            const path = require('node:path');
            const EventEmitter = require('node:events');
            const { pathToFileURL } = require('node:url');
            (async () => {
              const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-audit-'));
              try {
                const f = path.join(dir, 'a.txt');
                const t = path.join(dir, 't.txt');
                fs.writeFileSync(f, 'hello!');
                fs.writeFileSync(t, 'TARGET');

                // Warm up RsProtoEpoch cleanly first.
                const warm = fs.createReadStream(f);
                warm.destroy();
                await new Promise((r) => warm.on('close', r));

                // B1a(i): Post-warmup String.prototype.href/protocol must invalidate RsProtoEpoch.
                const url = pathToFileURL(t);
                String.prototype.href = url.href;
                String.prototype.origin = url.origin;
                String.prototype.protocol = url.protocol;
                let rsUrl;
                let urlPath = '';
                try {
                  rsUrl = fs.createReadStream(url.href);
                  urlPath = rsUrl.path;
                } finally {
                  delete String.prototype.href;
                  delete String.prototype.origin;
                  delete String.prototype.protocol;
                }
                rsUrl.destroy();
                await new Promise((r) => rsUrl.on('close', r));

                // B1a(ii): Post-warmup ReadStream[Symbol.hasInstance] must invalidate RsProtoEpoch.
                let hasInstOwnCalls = 0;
                Object.defineProperty(fs.ReadStream, Symbol.hasInstance, {
                  configurable: true,
                  value() { hasInstOwnCalls++; return true; },
                });
                let rsHi;
                try {
                  rsHi = fs.createReadStream(f);
                } finally {
                  delete fs.ReadStream[Symbol.hasInstance];
                }
                rsHi.destroy();
                await new Promise((r) => rsHi.on('close', r));

                // B1b: Ancestor EventEmitter[Symbol.hasInstance] must invalidate fast path.
                let hasInstAncCalls = 0;
                Object.defineProperty(EventEmitter, Symbol.hasInstance, {
                  configurable: true,
                  value() { hasInstAncCalls++; return true; },
                });
                let rsAnc;
                try {
                  rsAnc = fs.createReadStream(f);
                } finally {
                  delete EventEmitter[Symbol.hasInstance];
                }
                rsAnc.destroy();
                await new Promise((r) => rsAnc.on('close', r));

                // B1b(ii): Proxy in ReadStream prototype chain (throwing getOwnPropertyDescriptor
                // trap + virtual Symbol.hasInstance via get trap).
                const origRsProto = Object.getPrototypeOf(fs.ReadStream);
                let proxyGopdOk = false;
                const pGopd = new Proxy(origRsProto, {
                  getOwnPropertyDescriptor() { throw new Error('gopd-boom'); },
                });
                Object.setPrototypeOf(fs.ReadStream, pGopd);
                let rsP1;
                try {
                  rsP1 = fs.createReadStream(f);
                  proxyGopdOk = rsP1 instanceof fs.ReadStream;
                } finally {
                  Object.setPrototypeOf(fs.ReadStream, origRsProto);
                }
                rsP1.destroy();
                await new Promise((r) => rsP1.on('close', r));

                let proxyVirtualHi = 0;
                const pVirt = new Proxy(origRsProto, {
                  get(target, prop, recv) {
                    if (prop === Symbol.hasInstance) {
                      return function() { proxyVirtualHi++; return true; };
                    }
                    return Reflect.get(target, prop, recv);
                  },
                });
                Object.setPrototypeOf(fs.ReadStream, pVirt);
                let rsP2;
                try {
                  rsP2 = fs.createReadStream(f);
                } finally {
                  Object.setPrototypeOf(fs.ReadStream, origRsProto);
                }
                rsP2.destroy();
                await new Promise((r) => rsP2.on('close', r));

                // B3: FileHandle settlement throw -> unhandledRejection, NOT uncaughtException.
                // Case A: throwing `data` listener inside `cb` (stream destroys & fh1.close() settles).
                // Case B: throwing `bytesRead` getter before `cb` (matches Node 24.22.1: cb never
                // runs so unhandledRejection fires without uncaughtException).
                let uncaught = 0;
                const unhandled = [];
                const onUncaught = () => { uncaught++; };
                const onUnhandled = (e) => { unhandled.push(e && e.message ? e.message : String(e)); };
                process.on('uncaughtException', onUncaught);
                process.on('unhandledRejection', onUnhandled);
                let fh1ClosedFd = 0;
                try {
                  const fh1 = await fs.promises.open(f, 'r');
                  const rs1 = fh1.createReadStream({ autoClose: false });
                  rs1.on('data', () => { throw new Error('data-boom'); });
                  await new Promise((r) => setTimeout(r, 20));
                  rs1.destroy();
                  await fh1.close();
                  fh1ClosedFd = fh1.fd;

                  const fh2 = await fs.promises.open(f, 'r');
                  fh2.read = () => Promise.resolve({
                    get bytesRead() { throw new Error('fh-res-boom'); },
                    buffer: Buffer.alloc(0),
                  });
                  const rs2 = fh2.createReadStream({ autoClose: false });
                  rs2.on('data', () => {});
                  await new Promise((r) => setTimeout(r, 20));
                  rs2.destroy();
                  try { fs.closeSync(fh2.fd); } catch {}
                } finally {
                  process.removeListener('uncaughtException', onUncaught);
                  process.removeListener('unhandledRejection', onUnhandled);
                }

                // B4: Slow custom read must NOT invoke Uint8Array.prototype.byteLength getter.
                const origByteLen = Object.getOwnPropertyDescriptor(
                  Object.getPrototypeOf(Uint8Array.prototype),
                  'byteLength',
                );
                let byteLenGets = 0;
                Object.defineProperty(Uint8Array.prototype, 'byteLength', {
                  configurable: true,
                  get() { byteLenGets++; return origByteLen.get.call(this); },
                });
                try {
                  const rsCustom = fs.createReadStream(null, {
                    fd: 9,
                    autoClose: false,
                    fs: {
                      read(_fd, buf, _o, _l, _p, cb) { cb(null, 0, buf); },
                      close(_fd, cb) { cb(); },
                    },
                  });
                  for await (const _ of rsCustom) {}
                } finally {
                  delete Uint8Array.prototype.byteLength;
                }

                // B6: WriteStream with invalid fs.write short-circuits before reading fs.writev.
                let writevRead = 0;
                let wsErr = '';
                try {
                  fs.createWriteStream(path.join(dir, 'nope.txt'), {
                    fs: {
                      open(_p, _fl, _m, cb) { cb(null, 5); },
                      write: 123,
                      get writev() { writevRead++; return () => {}; },
                      close(_fd, cb) { cb(); },
                    },
                  });
                } catch (e) {
                  wsErr = e.code;
                }

                // Item 14: _construct / open .prototype descriptors + emitWarning ctor
                const cFn = fs.ReadStream.prototype._construct;
                const oFn = fs.ReadStream.prototype.open;
                const cProtoDesc = Object.getOwnPropertyDescriptor(cFn, 'prototype');
                const oProtoDesc = Object.getOwnPropertyDescriptor(oFn, 'prototype');
                const cCtorOk = cFn.prototype.constructor === cFn;
                const oCtorOk = oFn.prototype.constructor === Object.getPrototypeOf(oFn);
                let warnCtorMatch = false;
                const origEmitWarning = process.emitWarning;
                process.emitWarning = function(_m, _t, _c, ctor) {
                  warnCtorMatch = ctor === oFn;
                };
                try {
                  oFn();
                } finally {
                  process.emitWarning = origEmitWarning;
                }

                // Item 15: non-object newTarget.prototype falls back via instanceof -> ReadStream,
                // and add_js_slow uses JS '+' semantics (string concat).
                function NullProtoNT() {}
                NullProtoNT.prototype = null;
                const rsNt = Reflect.construct(fs.ReadStream, [f], NullProtoNT);
                const ntOk = Object.getPrototypeOf(rsNt) === fs.ReadStream.prototype;
                rsNt.destroy();
                await new Promise((r) => rsNt.on('close', r));

                const rsStr = fs.createReadStream(f);
                rsStr.bytesRead = '0';
                for await (const _ of rsStr) {}
                const brStr = rsStr.bytesRead;

                console.log(
                  'audit',
                  urlPath === t,
                  hasInstOwnCalls > 0,
                  hasInstAncCalls > 0,
                  proxyGopdOk,
                  proxyVirtualHi > 0,
                  uncaught,
                  fh1ClosedFd,
                  unhandled.join(','),
                  byteLenGets,
                  wsErr,
                  writevRead,
                  cProtoDesc.writable,
                  oProtoDesc.writable,
                  cCtorOk,
                  oCtorOk,
                  warnCtorMatch,
                  ntOk,
                  brStr,
                );
              } finally {
                fs.rmSync(dir, { recursive: true, force: true });
              }
            })();
        "#;
        let (s, out) = run_with_fast_paths(CODE, true);
        assert_eq!(s, 0, "fs_streams_audit_regressions failed:\n{out}");
        assert_eq!(
            out.trim(),
            "audit true true true true true 0 -1 data-boom,fh-res-boom 0 ERR_INVALID_ARG_TYPE 0 true true true true true true 06"
        );
    }
}
