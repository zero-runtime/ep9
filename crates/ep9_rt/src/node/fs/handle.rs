//! `FileHandle` and `fs.promises.open` (ported from Node.js v24.22.1 `lib/internal/fs/promises.js`;
//! MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  fs.promises.open(path, flags, mode) ─► PendingOp::OpenHandle (POLL) ─► new FileHandle(fd)
//!  FileHandle extends EventEmitter     ─► #brandCheck (O(1) isFileHandle), own bound `close`,
//!                                         [kHandle], [kFd], [kRefs], [kClosePromise]
//!  fh.read / write / stat / chmod / .. ─► FsCallFlow (crate::flow): check kRefs & fd != -1,
//!                                         kRef(), PendingOp in POLL, finally kUnref()
//!  fh.close()                          ─► kRefs-- == 0 ? close fd now : defer until last kUnref();
//!                                         emit('close')
//!  fh.readLines(opts)                  ─► Lines host class ─► lazy run_lib_ts(lib/fs_lines.ts)
//! ```
//!
//! Only `Lines.prototype[Symbol.asyncIterator]` stays TypeScript (`node/lib/fs_lines.ts`, R2 in
//! `plans/STD-RUST.md` §4 & §8), loaded lazily on first line iteration.

use ep9_vm::{
    Args, Cx, ErrorKind, HostKey, HostTable, JsObject, JsResult, JsStr, Local, Throw,
    WellKnownSymbol,
};

use super::super::buffer::{self, Enc};
use super::super::{get, process, run_lib_ts, shared};
use super::checks::{self, Name, Options};
use super::promises::{
    self, AsyncPath, Mode, OP_FCHMOD, OP_FCHOWN, OP_FDATASYNC, OP_FSYNC, OP_FTRUNCATE, OP_FUTIMES,
    PendingOp, StepCtx, StepOutcome,
};
use super::work::Gave;
use super::{files, front, more, promises_iter};
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::web::slots;

const FILE: &str = "node:internal/fs/promises";
const FS_LINES_TS: &str = include_str!("../lib/fs_lines.ts");

// ---- HandleData record slots ---------------------------------------------------------------------

const H_MORE: u64 = 0;
const H_CLASS: u64 = 1;
const H_BRAND: u64 = 2;
const H_SYM_HANDLE: u64 = 3;
const H_SYM_FD: u64 = 4;
const H_SYM_REFS: u64 = 5;
const H_SYM_CLOSE_PROMISE: u64 = 6;
const H_SYM_CLOSE_RESOLVE: u64 = 7;
const H_SYM_CLOSE_REJECT: u64 = 8;
const H_SYM_REF: u64 = 9;
const H_SYM_UNREF: u64 = 10;
const H_LIKE_READ: u64 = 11;
const H_LIKE_READV: u64 = 12;
const H_LIKE_WRITE: u64 = 13;
const H_LIKE_WRITEV: u64 = 14;
const H_LINES_PROTO: u64 = 15;
const H_LINES_KEY: u64 = 16;
const H_LINES_LIKE: u64 = 17;
const H_LINES_GEN: u64 = 18;
const H_COMPAT: u64 = 19;
const H_SLOTS: usize = 20;

const fn sym_item(slot: u64) -> HostKey {
    HostKey::Item(slot as u32)
}

// ---- FsCall op kinds -----------------------------------------------------------------------------

const FH_APPEND_FILE: i32 = 0;
const FH_CHMOD: i32 = 1;
const FH_CHOWN: i32 = 2;
const FH_DATASYNC: i32 = 3;
const FH_SYNC: i32 = 4;
const FH_READ: i32 = 5;
const FH_READV: i32 = 6;
const FH_READ_FILE: i32 = 7;
const FH_STAT: i32 = 8;
const FH_TRUNCATE: i32 = 9;
const FH_UTIMES: i32 = 10;
const FH_WRITE: i32 = 11;
const FH_WRITEV: i32 = 12;
const FH_WRITE_FILE: i32 = 13;

const fn syscall_name(op: i32) -> &'static str {
    match op {
        FH_APPEND_FILE | FH_WRITE_FILE => "writeFile",
        FH_CHMOD => "fchmod",
        FH_CHOWN => "fchown",
        FH_DATASYNC => "fdatasync",
        FH_SYNC => "fsync",
        FH_READ => "read",
        FH_READV => "readv",
        FH_READ_FILE => "readFile",
        FH_STAT => "fstat",
        FH_TRUNCATE => "ftruncate",
        FH_UTIMES => "futimes",
        FH_WRITE => "write",
        FH_WRITEV => "writev",
        _ => "fsCall",
    }
}

// ---- HostTables & exports ------------------------------------------------------------------------

fn promises_exports_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("open", 3, promises_open).enumerable();
}

fn file_handle_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("FileHandle", 1, fh_ctor);
    // Exact Node v24.22.1 own-key order on FileHandle.prototype:
    t.method("getAsyncId", 0, fh_not_built::<0>);
    t.getter("fd", fh_get_fd);
    t.method("appendFile", 2, fh_call::<FH_APPEND_FILE>);
    t.method("chmod", 1, fh_call::<FH_CHMOD>);
    t.method("chown", 2, fh_call::<FH_CHOWN>);
    t.method("datasync", 0, fh_call::<FH_DATASYNC>);
    t.method("sync", 0, fh_call::<FH_SYNC>);
    t.method("read", 4, fh_call::<FH_READ>);
    t.method("readv", 2, fh_call::<FH_READV>);
    t.method("readFile", 1, fh_call::<FH_READ_FILE>);
    t.method("readLines", 0, fh_read_lines);
    t.method("stat", 1, fh_call::<FH_STAT>);
    t.method("truncate", 0, fh_call::<FH_TRUNCATE>);
    t.method("utimes", 2, fh_call::<FH_UTIMES>);
    t.method("write", 4, fh_call::<FH_WRITE>);
    t.method("writev", 2, fh_call::<FH_WRITEV>);
    t.method("writeFile", 2, fh_call::<FH_WRITE_FILE>);
    t.method("readableWebStream", 0, fh_not_built::<1>);
    t.method("createReadStream", 0, fh_create_read_stream);
    t.method("createWriteStream", 0, fh_create_write_stream);
    t.method(WellKnownSymbol::ASYNC_DISPOSE, 0, fh_async_dispose);
    t.method(sym_item(H_SYM_REF), 0, fh_k_ref).named("[kRef]");
    t.method(sym_item(H_SYM_UNREF), 0, fh_k_unref)
        .named("[kUnref]");
    t.on_class();
    t.method("isFileHandle", 1, fh_static_is_file_handle);
}

fn lines_proto_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("close", 0, lines_close);
    t.method(WellKnownSymbol::ASYNC_ITERATOR, 0, lines_async_iter);
}

fn fs_lines_host_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("createDecoder", 0, lines_host_create_decoder)
        .enumerable();
    t.method("splitLines", 1, lines_host_split_lines)
        .enumerable();
}

/// Attaches `open` to `node:fs/promises`. `HandleData` is built lazily on first `open`.
#[inline(never)]
pub(super) fn add_promises<'s>(
    cx: &mut Cx<'s>,
    promises: Local<'s, JsObject>,
    more_rec: Local<'s>,
) -> JsResult<()> {
    cx.define_host_members(promises, promises_exports_table, more_rec)
}

fn put_sym<'s>(cx: &mut Cx<'s>, rec: Local<'s>, slot: u64, desc: &str) -> JsResult<()> {
    let s = cx.key(desc).value();
    let sym = cx.new_symbol(s)?;
    front::put_slot(cx, rec, slot, sym);
    Ok(())
}

fn make_pair_template<'s>(cx: &mut Cx<'s>, k0: &str, k1: &str) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object_with_proto(Local::null());
    cx.create_data_property_or_throw(o, k0, Local::int32(0))?;
    cx.create_data_property_or_throw(o, k1, Local::undefined())?;
    Ok(o)
}

/// Lazily initializes `HandleData` in `more_rec[HANDLE_DATA]`.
#[inline(never)]
fn ensure_handle_data<'s>(cx: &mut Cx<'s>, more_rec: Local<'s>) -> JsResult<Local<'s>> {
    let [existing] = slots(cx, more_rec, more::HANDLE_DATA)?;
    if !existing.is_undefined() {
        return Ok(existing);
    }
    let front_rec = more::front_of(cx, more_rec)?;
    let k = checks::keep(cx, front_rec)?;
    let ee = get(cx, k, "node:events")?;

    let hdata = cx.new_record(&[Local::undefined(); H_SLOTS]);
    let hv: Local<'s> = hdata.into();
    front::put_slot(cx, hv, H_MORE, more_rec);

    let brand = cx.new_private_name("#brandCheck");
    front::put_slot(cx, hv, H_BRAND, brand.value());

    put_sym(cx, hv, H_SYM_HANDLE, "kHandle")?;
    put_sym(cx, hv, H_SYM_FD, "kFd")?;
    put_sym(cx, hv, H_SYM_REFS, "kRefs")?;
    put_sym(cx, hv, H_SYM_CLOSE_PROMISE, "kClosePromise")?;
    put_sym(cx, hv, H_SYM_CLOSE_RESOLVE, "kCloseResolve")?;
    put_sym(cx, hv, H_SYM_CLOSE_REJECT, "kCloseReject")?;
    put_sym(cx, hv, H_SYM_REF, "kRef")?;
    put_sym(cx, hv, H_SYM_UNREF, "kUnref")?;

    let fh_cls = cx.new_host_class(file_handle_table, hv, ee.as_function())?;
    front::put_slot(cx, hv, H_CLASS, fh_cls);

    let like_read = make_pair_template(cx, "bytesRead", "buffer")?;
    let like_readv = make_pair_template(cx, "bytesRead", "buffers")?;
    let like_write = make_pair_template(cx, "bytesWritten", "buffer")?;
    let like_writev = make_pair_template(cx, "bytesWritten", "buffers")?;
    front::put_slot(cx, hv, H_LIKE_READ, like_read);
    front::put_slot(cx, hv, H_LIKE_READV, like_readv);
    front::put_slot(cx, hv, H_LIKE_WRITE, like_write);
    front::put_slot(cx, hv, H_LIKE_WRITEV, like_writev);

    let lines_key = cx.new_private_name("#input");
    let lines_proto = cx.new_object();
    cx.define_host_members(lines_proto, lines_proto_table, hv)?;
    let lines_like = cx.new_private_object(lines_proto, lines_key, Local::null());
    front::put_slot(cx, hv, H_LINES_PROTO, lines_proto);
    front::put_slot(cx, hv, H_LINES_KEY, lines_key.value());
    front::put_slot(cx, hv, H_LINES_LIKE, lines_like);

    // Compat record for `lib/fs_streams.js`: `{ FileHandle, kRef, kUnref }`.
    let compat = cx.new_object();
    let [k_ref, k_unref] = slots(cx, hv, H_SYM_REF)?;
    cx.create_data_property_or_throw(compat, "FileHandle", fh_cls)?;
    cx.create_data_property_or_throw(compat, "kRef", k_ref)?;
    cx.create_data_property_or_throw(compat, "kUnref", k_unref)?;
    front::put_slot(cx, hv, H_COMPAT, compat);

    front::put_slot(cx, more_rec, more::HANDLE_DATA, hv);
    Ok(hv)
}

fn front_of<'s>(cx: &mut Cx<'s>, hdata: Local<'s>) -> JsResult<Local<'s>> {
    let [more_rec] = slots(cx, hdata, H_MORE)?;
    more::front_of(cx, more_rec)
}

fn sym_key<'s>(cx: &mut Cx<'s>, hdata: Local<'s>, slot: u64) -> JsResult<Local<'s, ep9_vm::JsKey>> {
    let [sym] = slots(cx, hdata, slot)?;
    cx.to_property_key(sym)
}

/// Fast O(1), tamper-proof brand check used by `promises.readFile` / `promises.writeFile`.
pub(super) fn is_file_handle<'s>(
    cx: &mut Cx<'s>,
    front_record: Local<'s>,
    v: Local<'s>,
) -> JsResult<bool> {
    if !v.is_object() {
        return Ok(false);
    }
    let more_rec = more::more_of(cx, front_record)?;
    let [hdata] = slots(cx, more_rec, more::HANDLE_DATA)?;
    if hdata.is_undefined() {
        return Ok(false);
    }
    Ok(has_brand(cx, hdata, v))
}

fn has_brand<'s>(cx: &mut Cx<'s>, hdata: Local<'s>, v: Local<'s>) -> bool {
    if !v.is_object() {
        return false;
    }
    let Ok([brand_v]) = slots::<1>(cx, hdata, H_BRAND) else {
        return false;
    };
    cx.as_key(brand_v)
        .is_some_and(|key| cx.private_get(v, key).is_some())
}

/// Compat object `{ FileHandle, kRef, kUnref }` for `lib/fs_streams.js`'s `m.handles()`.
pub(super) fn compat_object<'s>(
    cx: &mut Cx<'s>,
    more_rec: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    let [hdata] = slots(cx, more_rec, more::HANDLE_DATA)?;
    if hdata.is_undefined() {
        return Ok(None);
    }
    let [compat] = slots(cx, hdata, H_COMPAT)?;
    Ok(Some(compat))
}

/// Builds `{ __proto__: null, [k0]: v0, [k1]: v1 }` using template `like_slot`.
fn make_pair<'s>(
    cx: &mut Cx<'s>,
    hdata: Local<'s>,
    like_slot: u64,
    k0: &str,
    k1: &str,
    v0: Local<'s>,
    v1: Local<'s>,
) -> JsResult<Local<'s>> {
    let [like] = slots(cx, hdata, like_slot)?;
    if let Some(like_obj) = like.as_object()
        && let Some(o) = cx.new_object_from(like_obj, &[v0, v1])
    {
        return Ok(o.into());
    }
    let o = cx.new_object_with_proto(Local::null());
    cx.create_data_property_or_throw(o, k0, v0)?;
    cx.create_data_property_or_throw(o, k1, v1)?;
    Ok(o.into())
}

// ---- `FileHandle` constructor & basic methods ----------------------------------------------------

fn fh_static_is_file_handle<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let hdata = cx.closure_data(args.callee());
    let v = args.get(0);
    // `value != null && typeof value === 'object' && #brandCheck in value`
    Ok(Local::boolean(
        v.is_object() && !v.is_callable() && has_brand(cx, hdata, v),
    ))
}

fn fh_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(
            cx.throw_type_error("Class constructor FileHandle cannot be invoked without 'new'")
        );
    }
    let hdata = cx.closure_data(args.callee());
    let obj = cx.construct_super(args.callee(), &[], nt)?;
    init_file_handle_fields(cx, hdata, obj, args.get(0))?;
    Ok(obj.into())
}

fn init_file_handle_fields<'s>(
    cx: &mut Cx<'s>,
    hdata: Local<'s>,
    obj: Local<'s, JsObject>,
    fd: Local<'s>,
) -> JsResult<()> {
    let [brand_v] = slots(cx, hdata, H_BRAND)?;
    if let Some(brand) = cx.as_key(brand_v) {
        cx.private_define(obj, brand, Local::undefined());
    }
    // Own bound `close = () => { ... }` matching Node v24.22.1 own-key order (right after EventEmitter fields).
    let close_data = cx.new_record(&[hdata, obj.into()]);
    let close_fn = cx.new_builtin_closure(fh_close_bound, "close", 0, close_data);
    cx.create_data_property_or_throw(obj, "close", close_fn)?;

    let k_handle = sym_key(cx, hdata, H_SYM_HANDLE)?;
    let k_fd = sym_key(cx, hdata, H_SYM_FD)?;
    let k_refs = sym_key(cx, hdata, H_SYM_REFS)?;
    let k_cp = sym_key(cx, hdata, H_SYM_CLOSE_PROMISE)?;
    let fd_val = if fd.is_undefined() {
        Local::int32(-1)
    } else {
        fd
    };
    cx.create_data_property_or_throw(obj, k_handle, fd)?;
    cx.create_data_property_or_throw(obj, k_fd, fd_val)?;
    cx.create_data_property_or_throw(obj, k_refs, Local::int32(1))?;
    cx.create_data_property_or_throw(obj, k_cp, Local::null())?;
    Ok(())
}

fn fh_not_built<'s, const WHICH: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = match WHICH {
        0 => "getAsyncId",
        _ => "readableWebStream",
    };
    let msg = format!("ep9_rt has no FileHandle.{name} of node:fs/promises yet");
    Err(cx.throw_error(ErrorKind::Error, &msg))
}

fn fh_get_fd<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let hdata = cx.closure_data(args.callee());
    let k_fd = sym_key(cx, hdata, H_SYM_FD)?;
    cx.get_v(this, k_fd)
}

fn fh_k_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let hdata = cx.closure_data(args.callee());
    let k_refs = sym_key(cx, hdata, H_SYM_REFS)?;
    let cur_v = cx.get_v(this, k_refs)?;
    let cur = cx.to_number(cur_v)?;
    if let Some(obj) = this.as_object() {
        cx.set(obj, k_refs, Local::number(cur + 1.0), true)?;
    }
    Ok(Local::undefined())
}

fn fh_k_unref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let hdata = cx.closure_data(args.callee());
    let k_refs = sym_key(cx, hdata, H_SYM_REFS)?;
    let cur_v = cx.get_v(this, k_refs)?;
    let next = cx.to_number(cur_v)? - 1.0;
    if let Some(obj) = this.as_object() {
        cx.set(obj, k_refs, Local::number(next), true)?;
    }
    if next == 0.0 {
        let k_fd = sym_key(cx, hdata, H_SYM_FD)?;
        if let Some(obj) = this.as_object() {
            cx.set(obj, k_fd, Local::int32(-1), true)?;
        }
        let k_res = sym_key(cx, hdata, H_SYM_CLOSE_RESOLVE)?;
        let k_rej = sym_key(cx, hdata, H_SYM_CLOSE_REJECT)?;
        let res_fn = cx.get_v(this, k_res)?;
        let rej_fn = cx.get_v(this, k_rej)?;
        let front_rec = front_of(cx, hdata)?;
        let work = close_now(cx, front_rec, hdata, this)?;
        let _ =
            flow::start::<SettleFlow>(cx, (args.callee(), this), &[work.into(), res_fn, rej_fn])?;
    }
    Ok(Local::undefined())
}

fn close_now<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    hdata: Local<'s>,
    handle: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let k_handle = sym_key(cx, hdata, H_SYM_HANDLE)?;
    let fd_v = cx.get_v(handle, k_handle)?;
    let promise = promises::new_promise(cx);
    match super::fd_of(cx, fd_v) {
        Ok(fd) => {
            let op = PendingOp::Close {
                mode: Mode::Promise,
                fd,
            };
            promises::schedule_op_extra(
                cx,
                front_rec,
                promise.into(),
                Local::undefined(),
                Local::undefined(),
                &[],
                op,
            )?;
        }
        Err(t) => {
            let _ = promises::reject_thrown(cx, promise, t)?;
        }
    }
    Ok(promise)
}

/// Bound `this.close = () => { ... }` on each `FileHandle` instance.
#[inline(never)]
fn fh_close_bound<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [hdata, handle] = slots(cx, data, 0)?;
    let k_fd = sym_key(cx, hdata, H_SYM_FD)?;
    if cx.get_v(handle, k_fd)?.as_number() == Some(-1.0) {
        let p = promises::new_promise(cx);
        cx.fulfill_promise(p, Local::undefined());
        return Ok(p.into());
    }
    let k_cp = sym_key(cx, hdata, H_SYM_CLOSE_PROMISE)?;
    let existing = cx.get_v(handle, k_cp)?;
    if cx.to_boolean(existing) {
        return Ok(existing);
    }
    let k_refs = sym_key(cx, hdata, H_SYM_REFS)?;
    let refs_v = cx.get_v(handle, k_refs)?;
    let next_refs = cx.to_number(refs_v)? - 1.0;
    if let Some(obj) = handle.as_object() {
        cx.set(obj, k_refs, Local::number(next_refs), true)?;
    }
    let front_rec = front_of(cx, hdata)?;
    let inner_work: Local<'s> = if next_refs == 0.0 {
        if let Some(obj) = handle.as_object() {
            cx.set(obj, k_fd, Local::int32(-1), true)?;
        }
        close_now(cx, front_rec, hdata, handle)?.into()
    } else {
        let deferred = promises::new_promise(cx);
        let res_fn = cx.new_builtin_closure(resolve_deferred, "", 1, deferred);
        let rej_fn = cx.new_builtin_closure(reject_deferred, "", 1, deferred);
        let k_res = sym_key(cx, hdata, H_SYM_CLOSE_RESOLVE)?;
        let k_rej = sym_key(cx, hdata, H_SYM_CLOSE_REJECT)?;
        if let Some(obj) = handle.as_object() {
            cx.set(obj, k_res, res_fn, true)?;
            cx.set(obj, k_rej, rej_fn, true)?;
        }
        deferred.into()
    };
    let close_p =
        flow::start::<ClosedFlow>(cx, (args.callee(), handle), &[hdata, handle, inner_work])?;
    if let Some(obj) = handle.as_object() {
        cx.set(obj, k_cp, close_p, true)?;
    }
    let emit_fn = cx.get_v(handle, "emit")?;
    let ev = cx.key("close").value();
    cx.call(emit_fn, handle, &[ev])?;
    cx.get_v(handle, k_cp)
}

fn resolve_deferred<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(p) = cx.closure_data(args.callee()).as_object() {
        let v = args.get(0);
        if v.is_object() {
            cx.resolve_pending(p, v)?;
        } else {
            cx.fulfill_promise(p, v);
        }
    }
    Ok(Local::undefined())
}

fn reject_deferred<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(p) = cx.closure_data(args.callee()).as_object() {
        cx.reject_promise(p, args.get(0));
    }
    Ok(Local::undefined())
}

struct ClosedFlow;

impl Flow for ClosedFlow {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        match at {
            0 => Ok(flow::wait(s.get(cx, 2), 1)),
            _ => {
                let hdata = s.get(cx, 0);
                let handle = s.get(cx, 1);
                if let Some(obj) = handle.as_object() {
                    let k_cp = sym_key(cx, hdata, H_SYM_CLOSE_PROMISE)?;
                    let k_res = sym_key(cx, hdata, H_SYM_CLOSE_RESOLVE)?;
                    let k_rej = sym_key(cx, hdata, H_SYM_CLOSE_REJECT)?;
                    cx.set(obj, k_cp, Local::undefined(), true)?;
                    cx.set(obj, k_res, Local::undefined(), true)?;
                    cx.set(obj, k_rej, Local::undefined(), true)?;
                }
                got.value(cx)?;
                Ok(flow::done(Local::undefined()))
            }
        }
    }
}

struct SettleFlow;

impl Flow for SettleFlow {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        match at {
            0 => Ok(flow::wait(s.get(cx, 0), 1)),
            _ => {
                match got {
                    Got::Fulfilled(_) => {
                        let res_fn = s.get(cx, 1);
                        if res_fn.is_callable() {
                            cx.call(res_fn, Local::undefined(), &[])?;
                        }
                    }
                    Got::Rejected(err) => {
                        let rej_fn = s.get(cx, 2);
                        if rej_fn.is_callable() {
                            cx.call(rej_fn, Local::undefined(), &[err])?;
                        }
                    }
                }
                Ok(flow::done(Local::undefined()))
            }
        }
    }
}

struct AsyncDisposeFlow;

impl Flow for AsyncDisposeFlow {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        match at {
            0 => {
                let this = s.this(cx);
                let close_fn = cx.get_v(this, "close")?;
                let p = cx.call(close_fn, this, &[])?;
                Ok(flow::wait(p, 1))
            }
            _ => {
                got.value(cx)?;
                Ok(flow::done(Local::undefined()))
            }
        }
    }
}

fn fh_async_dispose<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    flow::start::<AsyncDisposeFlow>(cx, (args.callee(), this), &[]).map(Into::into)
}

// ---- `createReadStream` / `createWriteStream` / `readLines` --------------------------------------

fn fh_create_stream<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    class_name: &str,
) -> JsResult<Local<'s>> {
    let hdata = cx.closure_data(args.callee());
    let [more_rec] = slots(cx, hdata, H_MORE)?;
    let streams = more::streams(cx, more_rec)?;
    let ctor = cx.get_v(streams, class_name)?;
    let opts = cx.new_object();
    let given = args.get(0);
    if !given.is_undefined_or_null() {
        let from_obj = match given.as_object() {
            Some(o) => o,
            None => cx.to_object(given)?,
        };
        front::spread(cx, opts, from_obj)?;
    }
    cx.create_data_property_or_throw(opts, "fd", this)?;
    cx.construct(ctor, &[Local::undefined(), opts.into()], ctor)
        .map(Into::into)
}

fn fh_create_read_stream<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    fh_create_stream(cx, this, args, "FileReadStream")
}

fn fh_create_write_stream<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    fh_create_stream(cx, this, args, "FileWriteStream")
}

fn fh_read_lines<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let hdata = cx.closure_data(args.callee());
    let create_rs = cx.get_v(this, "createReadStream")?;
    let input = cx.call(create_rs, this, &[args.get(0)])?;
    let [lines_proto, lines_key_v, lines_like] = slots(cx, hdata, H_LINES_PROTO)?;
    let Some(lines_key) = cx.as_key(lines_key_v) else {
        return Err(cx.throw_type_error("ep9_rt: Lines missing private key"));
    };
    let obj = if let Some(like_obj) = lines_like.as_object()
        && let Some(o) = cx.new_object_like(like_obj, input)
    {
        o
    } else if let Some(proto_obj) = lines_proto.as_object() {
        cx.new_private_object(proto_obj, lines_key, input)
    } else {
        return Err(cx.throw_type_error("ep9_rt: Lines missing prototype"));
    };
    Ok(obj.into())
}

fn lines_input<'s>(cx: &mut Cx<'s>, hdata: Local<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    let [key_v] = slots(cx, hdata, H_LINES_KEY)?;
    if let Some(key) = cx.as_key(key_v)
        && let Some(input) = cx.private_get(this, key)
    {
        return Ok(input);
    }
    Err(cx.throw_type_error(
        "Cannot read private member #input from an object whose class did not declare it",
    ))
}

fn lines_close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let hdata = cx.closure_data(args.callee());
    let input = lines_input(cx, hdata, this)?;
    let destroy = cx.get_v(input, "destroy")?;
    cx.call(destroy, input, &[])?;
    Ok(Local::undefined())
}

fn lines_async_iter<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let hdata = cx.closure_data(args.callee());
    let input = lines_input(cx, hdata, this)?;
    let [mut gen_fn] = slots(cx, hdata, H_LINES_GEN)?;
    if !gen_fn.is_callable() {
        gen_fn = load_fs_lines_ts(cx, hdata)?;
    }
    cx.call(gen_fn, Local::undefined(), &[input])
}

#[cold]
#[inline(never)]
fn load_fs_lines_ts<'s>(cx: &mut Cx<'s>, hdata: Local<'s>) -> JsResult<Local<'s>> {
    let host = cx.new_object();
    cx.define_host_members(host, fs_lines_host_table, hdata)?;
    let factory = run_lib_ts(cx, FILE, FS_LINES_TS)?;
    let gen_fn = cx.call(factory, Local::undefined(), &[host.into()])?;
    front::put_slot(cx, hdata, H_LINES_GEN, gen_fn);
    Ok(gen_fn)
}

fn lines_host_create_decoder<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let hdata = cx.closure_data(args.callee());
    let front_rec = front_of(cx, hdata)?;
    let k = checks::keep(cx, front_rec)?;
    let sd_mod = get(cx, k, "node:string_decoder")?;
    let ctor = cx.get_v(sd_mod, "StringDecoder")?;
    let utf8 = cx.key("utf8").value();
    cx.construct(ctor, &[utf8], ctor).map(Into::into)
}

/// Pure-Rust equivalent of `text.split(/\r\n|\n|\r(?!$)|\u2028|\u2029/)` (no RegExp).
fn lines_host_split_lines<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = cx.to_string(args.get(0))?;
    let flat = cx.flatten(s)?;
    enum Slices {
        Latin1(Vec<(usize, usize)>),
        Utf16(Vec<(usize, usize)>),
    }
    let slices = match cx.json_units(flat) {
        JsStr::Latin1(bytes) => {
            let mut ranges: Vec<(usize, usize)> = Vec::new();
            let mut start = 0;
            let mut i = 0;
            let len = bytes.len();
            while i < len {
                let b = bytes.get(i).copied().unwrap_or(0);
                if b == b'\n' {
                    ranges.push((start, i));
                    i += 1;
                    start = i;
                } else if b == b'\r' {
                    if i + 1 < len {
                        ranges.push((start, i));
                        if bytes.get(i + 1).copied() == Some(b'\n') {
                            i += 2;
                        } else {
                            i += 1;
                        }
                        start = i;
                    } else {
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            ranges.push((start, len));
            Slices::Latin1(ranges)
        }
        JsStr::Utf16(units) => {
            let mut ranges: Vec<(usize, usize)> = Vec::new();
            let mut start = 0;
            let mut i = 0;
            let len = units.len();
            while i < len {
                let u = units.get(i).copied().unwrap_or(0);
                if u == 0x000A || u == 0x2028 || u == 0x2029 {
                    ranges.push((start, i));
                    i += 1;
                    start = i;
                } else if u == 0x000D {
                    if i + 1 < len {
                        ranges.push((start, i));
                        if units.get(i + 1).copied() == Some(0x000A) {
                            i += 2;
                        } else {
                            i += 1;
                        }
                        start = i;
                    } else {
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            ranges.push((start, len));
            Slices::Utf16(ranges)
        }
    };

    let out = cx.new_array();
    let ranges = match slices {
        Slices::Latin1(r) | Slices::Utf16(r) => r,
    };
    for (idx, (a, b)) in ranges.into_iter().enumerate() {
        let piece = cx.substring(flat, a, b)?;
        cx.create_data_property_index_or_throw(out, idx as u64, piece)?;
    }
    Ok(out.into())
}

// ---- `fsCall` (`FsCallFlow`) ---------------------------------------------------------------------

fn fh_call<'s, const OP: i32>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let hdata = cx.closure_data(args.callee());
    let items = [
        hdata,
        this,
        Local::int32(OP),
        args.get(0),
        args.get(1),
        args.get(2),
        args.get(3),
        Local::undefined(),
    ];
    flow::start::<FsCallFlow>(cx, (args.callee(), this), &items).map(Into::into)
}

const FC_HDATA: u32 = 0;
const FC_HANDLE: u32 = 1;
const FC_OP: u32 = 2;
const FC_A0: u32 = 3;
const FC_A1: u32 = 4;
const FC_A2: u32 = 5;
const FC_A3: u32 = 6;
const FC_WRAP: u32 = 7;

enum OpStart<'s> {
    Immediate(Local<'s>),
    Pending(Local<'s, JsObject>),
}

struct FsCallFlow;

impl Flow for FsCallFlow {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        let hdata = s.get(cx, FC_HDATA);
        let handle = s.get(cx, FC_HANDLE);
        let op = s.get(cx, FC_OP).as_int32().unwrap_or(0);
        match at {
            0 => {
                let k_refs = sym_key(cx, hdata, H_SYM_REFS)?;
                if cx.get_v(handle, k_refs)?.is_undefined() {
                    return Err(cx.throw_error(
                        ErrorKind::Error,
                        "handle must be an instance of FileHandle",
                    ));
                }
                let fd_v = cx.get_v(handle, "fd")?;
                if fd_v.as_number() == Some(-1.0) {
                    return Err(throw_ebadf_closed(cx, syscall_name(op)));
                }
                let k_ref = sym_key(cx, hdata, H_SYM_REF)?;
                let ref_fn = cx.get_v(handle, k_ref)?;
                cx.call(ref_fn, handle, &[])?;

                let front_rec = front_of(cx, hdata)?;
                let started = start_fh_op(cx, s, hdata, front_rec, handle, op);
                match started {
                    Ok(OpStart::Pending(p)) => Ok(flow::wait(p, 1)),
                    Ok(OpStart::Immediate(val)) => {
                        call_unref(cx, hdata, handle)?;
                        Ok(flow::done(val))
                    }
                    Err(t) => {
                        let err = cx.catch_exception(t)?;
                        call_unref(cx, hdata, handle)?;
                        Err(cx.throw(err))
                    }
                }
            }
            _ => {
                call_unref(cx, hdata, handle)?;
                let val = got.value(cx)?;
                let out = match op {
                    FH_READ => make_pair(
                        cx,
                        hdata,
                        H_LIKE_READ,
                        "bytesRead",
                        "buffer",
                        val,
                        s.get(cx, FC_WRAP),
                    )?,
                    FH_READV => make_pair(
                        cx,
                        hdata,
                        H_LIKE_READV,
                        "bytesRead",
                        "buffers",
                        val,
                        s.get(cx, FC_WRAP),
                    )?,
                    FH_WRITE => make_pair(
                        cx,
                        hdata,
                        H_LIKE_WRITE,
                        "bytesWritten",
                        "buffer",
                        val,
                        s.get(cx, FC_WRAP),
                    )?,
                    FH_WRITEV => make_pair(
                        cx,
                        hdata,
                        H_LIKE_WRITEV,
                        "bytesWritten",
                        "buffers",
                        val,
                        s.get(cx, FC_WRAP),
                    )?,
                    _ => val,
                };
                Ok(flow::done(out))
            }
        }
    }
}

fn call_unref<'s>(cx: &mut Cx<'s>, hdata: Local<'s>, handle: Local<'s>) -> JsResult<()> {
    let k_unref = sym_key(cx, hdata, H_SYM_UNREF)?;
    let unref_fn = cx.get_v(handle, k_unref)?;
    cx.call(unref_fn, handle, &[])?;
    Ok(())
}

#[inline(never)]
fn throw_ebadf_closed(cx: &mut Cx<'_>, syscall: &str) -> Throw {
    let t = cx.throw_error(ErrorKind::Error, "file closed");
    let err = match cx.catch_exception(t) {
        Ok(v) => v,
        Err(t) => return t,
    };
    if let Some(o) = err.as_object() {
        if let Ok(c) = cx.new_string("EBADF") {
            let _ = cx.set(o, "code", c, false);
        }
        if let Ok(s) = cx.new_string(syscall) {
            let _ = cx.set(o, "syscall", s, false);
        }
    }
    cx.throw(err)
}

#[inline(never)]
fn start_fh_op<'s>(
    cx: &mut Cx<'s>,
    s: FlowState<'s>,
    hdata: Local<'s>,
    front_rec: Local<'s>,
    handle: Local<'s>,
    op: i32,
) -> JsResult<OpStart<'s>> {
    let origin = (Local::undefined(), handle);
    let a0 = s.get(cx, FC_A0);
    let a1 = s.get(cx, FC_A1);
    let a2 = s.get(cx, FC_A2);
    let a3 = s.get(cx, FC_A3);
    let simple = match op {
        FH_CHMOD => Some((OP_FCHMOD, a0, Local::undefined())),
        FH_CHOWN => Some((OP_FCHOWN, a0, a1)),
        FH_DATASYNC => Some((OP_FDATASYNC, Local::undefined(), Local::undefined())),
        FH_SYNC => Some((OP_FSYNC, Local::undefined(), Local::undefined())),
        FH_TRUNCATE => Some((
            OP_FTRUNCATE,
            if a0.is_undefined() {
                Local::int32(0)
            } else {
                a0
            },
            Local::undefined(),
        )),
        FH_UTIMES => Some((OP_FUTIMES, a0, a1)),
        _ => None,
    };
    if let Some((simple_op, arg1, arg2)) = simple {
        let fd = cx.get_v(handle, "fd")?;
        let p = promises::schedule_simple_fd_promise(
            cx,
            front_rec,
            origin,
            simple_op,
            [fd, arg1, arg2],
        )?;
        return Ok(OpStart::Pending(p));
    }
    match op {
        FH_STAT => {
            let bigint = if a0.is_undefined() {
                false
            } else {
                let big_v = cx.get_v(a0, "bigint")?;
                cx.to_boolean(big_v)
            };
            let fd_v = cx.get_v(handle, "fd")?;
            let fd = super::fd_of(cx, fd_v)?;
            let p = promises::schedule_fstat_promise(cx, front_rec, origin, fd, bigint)?;
            Ok(OpStart::Pending(p))
        }
        FH_READ => start_fh_read(cx, s, hdata, front_rec, handle, origin, a0, a1, a2, a3),
        FH_READV => start_fh_readv(cx, s, front_rec, handle, origin, a0, a1),
        FH_WRITE => start_fh_write(cx, s, hdata, front_rec, handle, origin, a0, a1, a2, a3),
        FH_WRITEV => start_fh_writev(cx, s, hdata, front_rec, handle, origin, a0, a1),
        FH_READ_FILE => start_fh_read_file(cx, front_rec, handle, origin, a0),
        FH_WRITE_FILE | FH_APPEND_FILE => {
            start_fh_write_file(cx, front_rec, handle, origin, a0, a1)
        }
        _ => Ok(OpStart::Immediate(Local::undefined())),
    }
}

#[inline(never)]
fn start_fh_read_file<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    handle: Local<'s>,
    origin: (Local<'s>, Local<'s>),
    a0: Local<'s>,
) -> JsResult<OpStart<'s>> {
    let opts = checks::options(cx, front_rec, a0, Options::Default)?;
    checks::refuse_user_buffer(cx, front_rec, &opts)?;
    let fd_v = cx.get_v(handle, "fd")?;
    let p = promises_iter::read_file_handle(cx, front_rec, origin, fd_v, &opts)?;
    Ok(OpStart::Pending(p))
}

#[inline(never)]
fn start_fh_write_file<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    handle: Local<'s>,
    origin: (Local<'s>, Local<'s>),
    a0: Local<'s>,
    a1: Local<'s>,
) -> JsResult<OpStart<'s>> {
    let opts = checks::options(cx, front_rec, a1, Options::Default)?;
    if let Some(flush_v) = opts.read(cx, front_rec, Name::Flush)?
        && !flush_v.is_undefined_or_null()
    {
        checks::boolean(cx, front_rec, flush_v, "options.flush")?;
    }
    let is_view = process::is_view(cx, a0);
    let is_iter = !is_view && checks::is_custom_iterable(cx, front_rec, a0)?;
    let data = if !is_view && !is_iter {
        checks::string_or_view(cx, front_rec, a0, "data")?;
        let enc_v = opts.get(cx, front_rec, Name::Encoding)?;
        string_to_handle_buffer(cx, front_rec, a0, enc_v)?
    } else {
        a0
    };
    let signal = opts.get(cx, front_rec, Name::Signal)?;
    checks::abort_signal_opt(cx, front_rec, signal)?;
    checks::throw_if_aborted(cx, front_rec, signal)?;
    let fd_v = cx.get_v(handle, "fd")?;
    let enc_v = opts.get(cx, front_rec, Name::Encoding)?;
    let p = promises_iter::write_file_handle(cx, front_rec, origin, fd_v, data, signal, enc_v)?;
    Ok(OpStart::Pending(p))
}

#[inline(never)]
fn string_to_handle_buffer<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    data: Local<'s>,
    enc_v: Local<'s>,
) -> JsResult<Local<'s>> {
    let enc_arg = if cx.to_boolean(enc_v) {
        enc_v
    } else {
        cx.key("utf8").value()
    };
    if let Some(s) = data.as_string()
        && let Some(enc) = buffer::name_enc(cx, enc_arg)?
        && front::buffer_from_untouched(cx, front_rec)?
    {
        let bytes = if enc == Enc::Utf8 {
            buffer::utf8_bytes(cx, s)?
        } else {
            buffer::text_bytes(cx, s, enc)?
        };
        return checks::new_buffer(cx, front_rec, &bytes);
    }
    let buf_cls = checks::buffer_class(cx, front_rec)?;
    let from = cx.get_v(buf_cls, "from")?;
    cx.call(from, buf_cls, &[data, enc_arg])
}

fn alloc_default_read_buf<'s>(cx: &mut Cx<'s>, front_rec: Local<'s>) -> JsResult<Local<'s>> {
    let buf_cls = checks::buffer_class(cx, front_rec)?;
    let alloc = cx.get_v(buf_cls, "alloc")?;
    cx.call(alloc, buf_cls, &[Local::int32(16384)])
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn start_fh_read<'s>(
    cx: &mut Cx<'s>,
    s: FlowState<'s>,
    hdata: Local<'s>,
    front_rec: Local<'s>,
    handle: Local<'s>,
    origin: (Local<'s>, Local<'s>),
    mut buffer: Local<'s>,
    mut offset: Local<'s>,
    mut length: Local<'s>,
    mut position: Local<'s>,
) -> JsResult<OpStart<'s>> {
    if !process::is_view(cx, buffer) {
        checks::validate_object_or_null(cx, front_rec, buffer)?;
        let params = buffer;
        if let Some(p_obj) = params.as_object() {
            let b = cx.get(p_obj, "buffer")?;
            buffer = if b.is_undefined() {
                alloc_default_read_buf(cx, front_rec)?
            } else {
                b
            };
            let o = cx.get(p_obj, "offset")?;
            offset = if o.is_undefined() { Local::int32(0) } else { o };
            let l = cx.get(p_obj, "length")?;
            length = if l.is_undefined() {
                let all = front::byte_length_of(cx, front_rec, buffer)?;
                front::minus_number(cx, all, offset)?
            } else {
                l
            };
            let pos = cx.get(p_obj, "position")?;
            position = if pos.is_undefined() {
                Local::null()
            } else {
                pos
            };
        } else {
            buffer = alloc_default_read_buf(cx, front_rec)?;
            offset = Local::int32(0);
            length = Local::int32(16384);
            position = Local::null();
        }
        checks::validate_buffer(cx, front_rec, buffer)?;
    }

    if !offset.is_null()
        && offset.is_object()
        && !offset.is_callable()
        && let Some(o_obj) = offset.as_object()
    {
        let o = cx.get(o_obj, "offset")?;
        offset = if o.is_undefined() { Local::int32(0) } else { o };
        let l = cx.get(o_obj, "length")?;
        length = if l.is_undefined() {
            let all = front::byte_length_of(cx, front_rec, buffer)?;
            front::minus_number(cx, all, offset)?
        } else {
            l
        };
        let pos = cx.get(o_obj, "position")?;
        position = if pos.is_undefined() {
            Local::null()
        } else {
            pos
        };
    }

    let length_arg = if length.is_undefined_or_null() {
        let all = front::byte_length_of(cx, front_rec, buffer)?;
        let off = if offset.is_undefined_or_null() {
            Local::int32(0)
        } else {
            offset
        };
        front::minus_number(cx, all, off)?
    } else {
        length
    };
    let (off, len, at) = checks::read_range(cx, front_rec, buffer, offset, length_arg, position)?;
    if len == 0 {
        let res = make_pair(
            cx,
            hdata,
            H_LIKE_READ,
            "bytesRead",
            "buffer",
            Local::int32(0),
            buffer,
        )?;
        return Ok(OpStart::Immediate(res));
    }
    let fd_v = cx.get_v(handle, "fd")?;
    let fd = super::fd_of(cx, fd_v)?;
    s.set(cx, FC_WRAP, buffer);
    let p = promises::schedule_read_promise(cx, front_rec, origin, fd, buffer, off, len, at)?;
    Ok(OpStart::Pending(p))
}

#[inline(never)]
fn start_fh_readv<'s>(
    cx: &mut Cx<'s>,
    s: FlowState<'s>,
    front_rec: Local<'s>,
    handle: Local<'s>,
    origin: (Local<'s>, Local<'s>),
    buffers: Local<'s>,
    position: Local<'s>,
) -> JsResult<OpStart<'s>> {
    checks::validate_buffer_array(cx, front_rec, buffers)?;
    let fd_v = cx.get_v(handle, "fd")?;
    let fd = super::fd_of(cx, fd_v)?;
    let (list, _) = checks::take_buffers(cx, front_rec, buffers)?;
    let at = promises::place_of(position);
    s.set(cx, FC_WRAP, buffers);
    let p = promises::schedule_readv_promise(cx, front_rec, origin, fd, list.into(), at)?;
    Ok(OpStart::Pending(p))
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn start_fh_write<'s>(
    cx: &mut Cx<'s>,
    s: FlowState<'s>,
    hdata: Local<'s>,
    front_rec: Local<'s>,
    handle: Local<'s>,
    origin: (Local<'s>, Local<'s>),
    buffer: Local<'s>,
    mut offset: Local<'s>,
    mut length: Local<'s>,
    mut position: Local<'s>,
) -> JsResult<OpStart<'s>> {
    if !buffer.is_undefined_or_null() && cx.get_v(buffer, "byteLength")?.as_number() == Some(0.0) {
        let res = make_pair(
            cx,
            hdata,
            H_LIKE_WRITE,
            "bytesWritten",
            "buffer",
            Local::int32(0),
            buffer,
        )?;
        return Ok(OpStart::Immediate(res));
    }
    let fd_v = cx.get_v(handle, "fd")?;
    let fd = super::fd_of(cx, fd_v)?;
    let (bytes, off, len, at) = if process::is_view(cx, buffer) {
        if offset.is_null() || (offset.is_object() && !offset.is_callable()) {
            if let Some(o_obj) = offset.as_object() {
                let o = cx.get(o_obj, "offset")?;
                offset = if o.is_undefined() { Local::int32(0) } else { o };
                let l = cx.get(o_obj, "length")?;
                length = if l.is_undefined() {
                    let all = front::byte_length_of(cx, front_rec, buffer)?;
                    front::minus_number(cx, all, offset)?
                } else {
                    l
                };
                let pos = cx.get(o_obj, "position")?;
                position = if pos.is_undefined() {
                    Local::null()
                } else {
                    pos
                };
            } else {
                offset = Local::int32(0);
                let all = front::byte_length_of(cx, front_rec, buffer)?;
                length = Local::number(all);
                position = Local::null();
            }
        }
        let (off, len, at) = checks::write_range(cx, front_rec, buffer, offset, length, position)?;
        (buffer, off, len, at)
    } else {
        let (bytes, at) = checks::write_text(cx, front_rec, buffer, offset, length)?;
        let len = front::byte_length_of(cx, front_rec, bytes)? as u64;
        (bytes, 0, len, at)
    };
    let closes = shared(cx)?.files.closes(fd);
    s.set(cx, FC_WRAP, buffer);
    let p =
        promises::schedule_write_promise(cx, front_rec, origin, fd, bytes, off, len, at, closes)?;
    Ok(OpStart::Pending(p))
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn start_fh_writev<'s>(
    cx: &mut Cx<'s>,
    s: FlowState<'s>,
    hdata: Local<'s>,
    front_rec: Local<'s>,
    handle: Local<'s>,
    origin: (Local<'s>, Local<'s>),
    buffers: Local<'s>,
    position: Local<'s>,
) -> JsResult<OpStart<'s>> {
    checks::validate_buffer_array(cx, front_rec, buffers)?;
    if cx.get_v(buffers, "length")?.as_number() == Some(0.0) {
        let res = make_pair(
            cx,
            hdata,
            H_LIKE_WRITEV,
            "bytesWritten",
            "buffers",
            Local::int32(0),
            buffers,
        )?;
        return Ok(OpStart::Immediate(res));
    }
    let fd_v = cx.get_v(handle, "fd")?;
    let fd = super::fd_of(cx, fd_v)?;
    let (list, size) = checks::take_buffers(cx, front_rec, buffers)?;
    let at = promises::place_of(position);
    let closes = shared(cx)?.files.closes(fd);
    s.set(cx, FC_WRAP, buffers);
    let p = promises::schedule_writev_promise(
        cx,
        front_rec,
        origin,
        fd,
        list.into(),
        at,
        closes,
        size,
    )?;
    Ok(OpStart::Pending(p))
}

// ---- `fs.promises.open` --------------------------------------------------------------------------

pub(super) struct OpenHandleOp {
    path: AsyncPath,
    flags: i32,
    file_mode: u32,
}

fn promises_open<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let more_rec = cx.closure_data(args.callee());
    let front_rec = more::front_of(cx, more_rec)?;
    let promise = promises::new_promise(cx);
    let started = (|| -> JsResult<()> {
        let given = checks::given_path(cx, front_rec, args.get(0), "path")?;
        let bits = checks::flags(cx, front_rec, args.get(1))?;
        let mode = checks::mode(cx, front_rec, args.get(2), "mode", Some(0o666))?;
        // Initialize FileHandle class before opening the file so a corrupted EventEmitter.prototype
        // rejects before touching the filesystem or leaking a descriptor.
        let _ = ensure_handle_data(cx, more_rec)?;
        let raw_os = given.name(cx)?;
        let ap = AsyncPath::capture(cx, raw_os)?;
        let op = PendingOp::OpenHandle(Box::new(OpenHandleOp {
            path: ap,
            flags: bits,
            file_mode: mode,
        }));
        promises::schedule_op_extra(
            cx,
            front_rec,
            promise.into(),
            args.callee().into(),
            this,
            &[more_rec],
            op,
        )
    })();
    match started {
        Ok(()) => Ok(promise.into()),
        Err(t) => promises::reject_thrown(cx, promise, t),
    }
}

pub(super) fn step_open_handle<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    op: Box<OpenHandleOp>,
    answer: Option<std::io::Result<Gave>>,
) -> JsResult<StepOutcome<'s>> {
    let [more_rec] = slots(cx, sc.state, promises::S_EXTRA0)?;
    let p = op.path.resolve(cx)?;
    let file = match answer {
        Some(Ok(Gave::File(f))) => Ok(f),
        Some(Err(e)) => Err(e),
        _ if files::open_waits(&p.at, op.flags) => {
            let flags = op.flags;
            let file_mode = op.file_mode;
            let at = p.at.clone();
            match promises::open_via_thread(
                cx,
                sc,
                at,
                flags,
                file_mode,
                PendingOp::OpenHandle(op),
            )? {
                None => return Ok(StepOutcome::Pending),
                Some((_, res)) => res,
            }
        }
        _ => files::open(&p.at, op.flags, op.file_mode),
    };
    let fd = super::opened(cx, &p, file)?;
    let built = (|| -> JsResult<Local<'s, JsObject>> {
        let hdata = ensure_handle_data(cx, more_rec)?;
        let [fh_cls] = slots(cx, hdata, H_CLASS)?;
        cx.construct(fh_cls, &[fd], fh_cls)
    })();
    match built {
        Ok(fh) => sc.finish(Mode::Promise, false, fh.into()),
        Err(t) => {
            if let Some(n) = fd.as_int32()
                && let Ok(rt) = shared(cx)
            {
                let _ = rt.files.close(n);
            }
            Err(t)
        }
    }
}
