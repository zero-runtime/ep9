//! F2 async-iterable `writeFile` flow (`crate::flow::Flow`), `readFileHandle` / `writeFileHandle`
//! (used by both `promises.readFile`/`writeFile` with a `FileHandle` and `lib/fs_handle.js`), and the
//! `op` / `opPromise` bridge for the remaining JS files (`fs_handle.js`, `fs_dir.js`, `fs_cp.js`,
//! `fs_watch.js`).
//!
//! Copyright Joyent, Inc. and other Node contributors (ported from Node.js v24.22.1
//! `lib/internal/fs/promises.js`; MIT: `THIRD-PARTY-LICENSE`).

use std::ffi::OsString;

use ep9_vm::{Args, Cx, IntrinsicId, JsObject, JsResult, Local};

use super::super::buffer::{self, Enc};
use super::super::{process, shared};
use super::checks::{self, Name, Options};
use super::promises::{
    self, AsyncPath, Mode, PendingOp, ReadFileOp, ReadFileStage, WriteFileOp, WriteFileStage,
};
use super::{files, front, parts};
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::keep;
use crate::web::slots;

/// `kWriteFileMaxChunkSize` (512 KiB).
pub(super) const WRITE_CHUNK: u64 = 512 * 1024;

// ---- F2 flow for `writeFile` / `writeFileHandle` from a sync or async iterable -------------------

/// Items in `FlowState` for [`WriteIterableFlow`] (max 16 in `flow.rs`).
const IT: u32 = 0; // 0: iterator, 1: next_method
const REC: u32 = 2; // front record
const DATA: u32 = 3; // iterable
const SIG: u32 = 4; // signal or undefined
const ENC: u32 = 5; // encoding or undefined
const FD: u32 = 6; // open fd (int32) or -1
const FLAGS: u32 = 7; // bit 0 = is_handle, bit 1 = flush
const ERR: u32 = 8; // saved error across close
const CHUNK: u32 = 9; // current chunk view
const OFF: u32 = 10; // current offset in chunk
const REM: u32 = 11; // remaining bytes in chunk
const CLOSES: u32 = 12; // close counter of fd when opened
const OPEN_P: u32 = 13; // pending open promise (step 0 -> step 1)

const FLAG_HANDLE: i32 = 1;
const FLAG_FLUSH: i32 = 2;
const FLAG_ERR: i32 = 4;
const FLAG_DEFER_ENC: i32 = 8;

const STEP_OPENED: u32 = 1;
const STEP_GOT_CHUNK: u32 = 2;
const STEP_WROTE: u32 = 3;
const STEP_ITER_CLOSED: u32 = 4;
const STEP_FLUSHED: u32 = 5;
const STEP_CLOSED: u32 = 6;

pub(super) struct WriteIterableFlow;

/// Arguments for [`start_write_iterable_path`].
pub(super) struct WriteIterArgs<'s> {
    pub(super) origin: (Local<'s>, Local<'s>),
    pub(super) record: Local<'s>,
    pub(super) path: OsString,
    pub(super) flags: i32,
    pub(super) mode: u32,
    pub(super) data: Local<'s>,
    pub(super) signal: Local<'s>,
    pub(super) encoding: Local<'s>,
    pub(super) defer_enc: bool,
    pub(super) flush: bool,
}

/// Starts `promises.writeFile(path, iterable, options)` as an F2 flow.
pub(super) fn start_write_iterable_path<'s>(
    cx: &mut Cx<'s>,
    a: WriteIterArgs<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let WriteIterArgs {
        origin,
        record,
        path,
        flags,
        mode,
        data,
        signal,
        encoding,
        defer_enc,
        flush,
    } = a;
    let ap = AsyncPath::capture(cx, path)?;
    let open_p = promises::schedule_open_promise(cx, record, origin, ap, flags, mode)?;
    let bits = (if flush { FLAG_FLUSH } else { 0 }) | (if defer_enc { FLAG_DEFER_ENC } else { 0 });
    let items = [
        Local::undefined(),
        Local::undefined(),
        record,
        data,
        signal,
        encoding,
        Local::int32(-1),
        Local::int32(bits),
        Local::undefined(),
        Local::undefined(),
        Local::int32(0),
        Local::int32(0),
        Local::int32(0),
        open_p.into(),
    ];
    flow::start::<WriteIterableFlow>(cx, origin, &items)
}

/// Starts `writeFileHandle(fd, iterable, signal, encoding)` as an F2 flow (for `FileHandle`).
pub(super) fn start_write_iterable_handle<'s>(
    cx: &mut Cx<'s>,
    origin: (Local<'s>, Local<'s>),
    record: Local<'s>,
    fd: i32,
    data: Local<'s>,
    signal: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let closes = shared(cx)?.files.closes(fd).cast_signed();
    let items = [
        Local::undefined(),
        Local::undefined(),
        record,
        data,
        signal,
        encoding,
        Local::int32(fd),
        Local::int32(FLAG_HANDLE),
        Local::undefined(),
        Local::undefined(),
        Local::int32(0),
        Local::int32(0),
        Local::int32(closes),
        Local::undefined(),
    ];
    flow::start::<WriteIterableFlow>(cx, origin, &items)
}

impl Flow for WriteIterableFlow {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        let record = s.get(cx, REC);
        let signal = s.get(cx, SIG);
        let bits = s.get(cx, FLAGS).as_int32().unwrap_or(0);
        let is_handle = (bits & FLAG_HANDLE) != 0;
        let flush = (bits & FLAG_FLUSH) != 0;
        match at {
            0 => {
                if !is_handle {
                    let open_p = s.get(cx, OPEN_P);
                    s.set(cx, OPEN_P, Local::undefined());
                    return Ok(flow::wait(open_p, STEP_OPENED));
                }
                checks::throw_if_aborted(cx, record, signal)?;
                let data = s.get(cx, DATA);
                s.iterate(cx, IT, data)?;
                s.next(cx, IT, STEP_GOT_CHUNK)
            }
            STEP_OPENED => {
                let fd_val = got.value(cx)?;
                let fd = fd_val.as_int32().unwrap_or(-1);
                s.set(cx, FD, fd_val);
                let closes = shared(cx)?.files.closes(fd).cast_signed();
                s.set(cx, CLOSES, Local::int32(closes));
                let start_iter = (|| -> JsResult<Next<'s>> {
                    let sig = if (bits & FLAG_DEFER_ENC) != 0 {
                        let opts_v = s.get(cx, ENC);
                        let sig = checks::get_name(cx, record, opts_v, Name::Signal)?;
                        s.set(cx, SIG, sig);
                        let enc = checks::get_name(cx, record, opts_v, Name::Encoding)?;
                        s.set(cx, ENC, enc);
                        s.set(cx, FLAGS, Local::int32(bits & !FLAG_DEFER_ENC));
                        sig
                    } else {
                        signal
                    };
                    checks::throw_if_aborted(cx, record, sig)?;
                    let data = s.get(cx, DATA);
                    s.iterate(cx, IT, data)?;
                    s.next(cx, IT, STEP_GOT_CHUNK)
                })();
                match start_iter {
                    Ok(next) => Ok(next),
                    Err(t) => fail_and_close_fd(cx, s, record, fd, t),
                }
            }
            STEP_GOT_CHUNK => {
                let fd = s.get(cx, FD).as_int32().unwrap_or(-1);
                match flow::step_value(cx, got) {
                    Err(t) => {
                        if is_handle {
                            Err(t)
                        } else {
                            fail_and_close_fd(cx, s, record, fd, t)
                        }
                    }
                    Ok(None) => {
                        if is_handle {
                            return Ok(flow::done(Local::undefined()));
                        }
                        if flush {
                            let p = promises::schedule_sync_promise(cx, record, fd)?;
                            Ok(flow::wait(p, STEP_FLUSHED))
                        } else {
                            let p = promises::schedule_close_promise(cx, record, fd)?;
                            Ok(flow::wait(p, STEP_CLOSED))
                        }
                    }
                    Ok(Some(chunk)) => match prepare_chunk(cx, s, record, signal, chunk, fd) {
                        Ok(Some(next)) => Ok(next),
                        Ok(None) => match s.next(cx, IT, STEP_GOT_CHUNK) {
                            Ok(next) => Ok(next),
                            Err(t) if is_handle => Err(t),
                            Err(t) => fail_and_close_fd(cx, s, record, fd, t),
                        },
                        Err(t) => {
                            let e = cx.catch_exception(t)?;
                            set_flow_err(cx, s, e);
                            s.close(cx, IT, STEP_ITER_CLOSED)
                        }
                    },
                }
            }
            STEP_WROTE => {
                let fd = s.get(cx, FD).as_int32().unwrap_or(-1);
                let written = match got {
                    Got::Fulfilled(v) => v.as_number().unwrap_or(0.0) as u64,
                    Got::Rejected(e) => {
                        set_flow_err(cx, s, e);
                        return s.close(cx, IT, STEP_ITER_CLOSED);
                    }
                };
                if let Err(t) = checks::throw_if_aborted(cx, record, signal) {
                    let e = cx.catch_exception(t)?;
                    set_flow_err(cx, s, e);
                    return s.close(cx, IT, STEP_ITER_CLOSED);
                }
                let off = s.get(cx, OFF).as_number().unwrap_or(0.0) as u64 + written;
                let rem =
                    (s.get(cx, REM).as_number().unwrap_or(0.0) as u64).saturating_sub(written);
                if rem > 0 {
                    let next_chunk = (|| -> JsResult<Next<'s>> {
                        let view = s.get(cx, CHUNK);
                        let (buf, _, _) = super::view_bytes(cx, view)?;
                        if cx.is_detached_buffer(buf) {
                            return Err(cx.throw_type_error(
                                "Cannot perform Construct on a detached ArrayBuffer",
                            ));
                        }
                        s.set(cx, OFF, Local::number(off as f64));
                        s.set(cx, REM, Local::number(rem as f64));
                        let closes = s.get(cx, CLOSES).as_int32().unwrap_or(0).cast_unsigned();
                        let len = rem.min(WRITE_CHUNK);
                        let p = promises::schedule_write_chunk_promise(
                            cx, record, fd, view, off, len, closes,
                        )?;
                        Ok(flow::wait(p, STEP_WROTE))
                    })();
                    match next_chunk {
                        Ok(next) => Ok(next),
                        Err(t) => {
                            let e = cx.catch_exception(t)?;
                            set_flow_err(cx, s, e);
                            s.close(cx, IT, STEP_ITER_CLOSED)
                        }
                    }
                } else {
                    s.set(cx, CHUNK, Local::undefined());
                    match s.next(cx, IT, STEP_GOT_CHUNK) {
                        Ok(next) => Ok(next),
                        Err(t) if is_handle => Err(t),
                        Err(t) => fail_and_close_fd(cx, s, record, fd, t),
                    }
                }
            }
            STEP_ITER_CLOSED => {
                // Original error from the loop body wins over any close error.
                let err = s.get(cx, ERR);
                if is_handle {
                    return Err(cx.throw(err));
                }
                let fd = s.get(cx, FD).as_int32().unwrap_or(-1);
                let p = promises::schedule_close_promise(cx, record, fd)?;
                Ok(flow::wait(p, STEP_CLOSED))
            }
            STEP_FLUSHED => {
                let fd = s.get(cx, FD).as_int32().unwrap_or(-1);
                if let Got::Rejected(e) = got {
                    set_flow_err(cx, s, e);
                }
                let p = promises::schedule_close_promise(cx, record, fd)?;
                Ok(flow::wait(p, STEP_CLOSED))
            }
            STEP_CLOSED => {
                let has_err = (bits & FLAG_ERR) != 0;
                let op_err = s.get(cx, ERR);
                match got {
                    Got::Rejected(close_err) => {
                        if has_err {
                            let agg = checks::aggregate_two_errors(cx, close_err, op_err)?;
                            Err(cx.throw(agg))
                        } else {
                            Err(cx.throw(close_err))
                        }
                    }
                    Got::Fulfilled(_) => {
                        if has_err {
                            Err(cx.throw(op_err))
                        } else {
                            Ok(flow::done(Local::undefined()))
                        }
                    }
                }
            }
            _ => Ok(flow::done(Local::undefined())),
        }
    }
}

fn set_flow_err<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, err: Local<'s>) {
    s.set(cx, ERR, err);
    let bits = s.get(cx, FLAGS).as_int32().unwrap_or(0);
    s.set(cx, FLAGS, Local::int32(bits | FLAG_ERR));
}

fn fail_and_close_fd<'s>(
    cx: &mut Cx<'s>,
    s: FlowState<'s>,
    record: Local<'s>,
    fd: i32,
    t: ep9_vm::Throw,
) -> JsResult<Next<'s>> {
    let e = cx.catch_exception(t)?;
    set_flow_err(cx, s, e);
    let p = promises::schedule_close_promise(cx, record, fd)?;
    Ok(flow::wait(p, STEP_CLOSED))
}

fn prepare_chunk<'s>(
    cx: &mut Cx<'s>,
    s: FlowState<'s>,
    record: Local<'s>,
    signal: Local<'s>,
    chunk: Local<'s>,
    fd: i32,
) -> JsResult<Option<Next<'s>>> {
    checks::throw_if_aborted(cx, record, signal)?;
    let view = if process::is_view(cx, chunk) {
        chunk
    } else {
        let encoding = s.get(cx, ENC);
        let enc_arg = if cx.to_boolean(encoding) {
            encoding
        } else {
            cx.key("utf8").value()
        };
        if let Some(str_val) = chunk.as_string()
            && let Some(enc) = buffer::name_enc(cx, enc_arg)?
            && front::buffer_from_untouched(cx, record)?
        {
            let bytes = buffer::text_bytes(cx, str_val, enc)?;
            checks::new_buffer(cx, record, &bytes)?
        } else {
            let buf_cls = checks::buffer_class(cx, record)?;
            let from = cx.get_v(buf_cls, "from")?;
            cx.call(from, buf_cls, &[chunk, enc_arg])?
        }
    };
    let total = front::byte_length_of(cx, record, view)? as u64;
    if total == 0 {
        return Ok(None);
    }
    s.set(cx, CHUNK, view);
    s.set(cx, OFF, Local::int32(0));
    s.set(cx, REM, Local::number(total as f64));
    let closes = s.get(cx, CLOSES).as_int32().unwrap_or(0).cast_unsigned();
    let len = total.min(WRITE_CHUNK);
    let p = promises::schedule_write_chunk_promise(cx, record, fd, view, 0, len, closes)?;
    Ok(Some(flow::wait(p, STEP_WROTE)))
}

// ---- `readFileHandle` & `writeFileHandle` (shared by `promises.*` and `lib/fs_handle.js`) -------

/// Runs `readFileHandle(fd, options)` returning a Promise.
pub(super) fn read_file_handle<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    origin: (Local<'s>, Local<'s>),
    fd_val: Local<'s>,
    options: &Options<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let started = (|| -> JsResult<()> {
        let encoding = options.get(cx, record, Name::Encoding)?;
        let signal = options.get(cx, record, Name::Signal)?;
        checks::throw_if_aborted(cx, record, signal)?;
        let fd = super::fd_of(cx, fd_val)?;
        let is_utf8 =
            checks::is_text(cx, encoding, "utf8")? || checks::is_text(cx, encoding, "utf-8")?;
        let enc = if is_utf8 {
            Some(Enc::Utf8)
        } else if cx.to_boolean(encoding) {
            buffer::name_enc(cx, encoding)?
        } else {
            None
        };
        let has_enc_val = cx.to_boolean(encoding);
        let op = PendingOp::ReadFile(Box::new(ReadFileOp {
            mode: Mode::Promise,
            stage: ReadFileStage::Stat { fd },
            is_user_fd: true,
            is_handle_promise: true,
            has_signal: !signal.is_undefined_or_null(),
            enc,
            has_enc_val,
            is_utf8,
            defer_enc: false,
        }));
        promises::schedule_op_extra(
            cx,
            record,
            promise.into(),
            origin.0,
            origin.1,
            &[signal, encoding, Local::undefined(), Local::undefined()],
            op,
        )
    })();
    if let Err(t) = started {
        let e = cx.catch_exception(t)?;
        cx.reject_promise(promise, e);
    }
    Ok(promise)
}

/// Runs `writeFileHandle(fd, data, signal, encoding)` returning a Promise.
pub(super) fn write_file_handle<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    origin: (Local<'s>, Local<'s>),
    fd_val: Local<'s>,
    data: Local<'s>,
    signal: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let started = (|| -> JsResult<Option<Local<'s, JsObject>>> {
        checks::throw_if_aborted(cx, record, signal)?;
        let fd = super::fd_of(cx, fd_val)?;
        if checks::is_custom_iterable(cx, record, data)? {
            let p = start_write_iterable_handle(cx, origin, record, fd, data, signal, encoding)?;
            return Ok(Some(p));
        }
        let (buf, _, total) = super::view_bytes(cx, data)?;
        if cx.is_detached_buffer(buf) {
            return Err(cx.throw_type_error("Cannot perform Construct on a detached ArrayBuffer"));
        }
        if total == 0 {
            cx.fulfill_promise(promise, Local::undefined());
            return Ok(None);
        }
        let closes = shared(cx)?.files.closes(fd);
        let op = PendingOp::WriteFile(Box::new(WriteFileOp {
            mode: Mode::Promise,
            stage: WriteFileStage::Write {
                fd,
                offset: 0,
                remaining: total,
                closes,
            },
            is_user_fd: true,
            flush: false,
            has_signal: !signal.is_undefined_or_null(),
            has_opts_obj: false,
            chunk_limit: WRITE_CHUNK,
            bytes: None,
        }));
        promises::schedule_op_extra(
            cx,
            record,
            promise.into(),
            origin.0,
            origin.1,
            &[signal, data, Local::undefined()],
            op,
        )?;
        Ok(None)
    })();
    match started {
        Ok(Some(flow_p)) => Ok(flow_p),
        Ok(None) => Ok(promise),
        Err(t) => {
            let e = cx.catch_exception(t)?;
            cx.reject_promise(promise, e);
            Ok(promise)
        }
    }
}

// ---- `n.whole` host functions for `lib/fs_handle.js` ---------------------------------------------

pub(super) fn whole_is_custom_iterable<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    Ok(Local::boolean(checks::is_custom_iterable(
        cx,
        record,
        args.get(0),
    )?))
}

pub(super) fn whole_refuse_user_buffer<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let opt = match args.get(0).as_object() {
        Some(o) => Options::Given(o),
        None => Options::Empty,
    };
    checks::refuse_user_buffer(cx, record, &opt)?;
    Ok(Local::undefined())
}

pub(super) fn whole_read_file_handle<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let opt = match args.get(1).as_object() {
        Some(o) => Options::Given(o),
        None => Options::Empty,
    };
    read_file_handle(cx, record, (args.callee().into(), this), args.get(0), &opt).map(Into::into)
}

pub(super) fn whole_write_file_handle<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    write_file_handle(
        cx,
        record,
        (args.callee().into(), this),
        args.get(0),
        args.get(1),
        args.get(2),
        args.get(3),
    )
    .map(Into::into)
}

// ---- `op` and `opPromise` bridge for remaining JS files (`fs_handle`, `fs_dir`, `fs_cp`, `fs_watch`)

/// `more.inner.op(work, done)`: runs `work(step, id)` in the next POLL phase, then `done(err)` /
/// `done(null)` / `done(null, result)`.
pub(super) fn host_js_op<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    schedule_js_op(cx, record, args.get(0), args.get(1), false)?;
    Ok(Local::undefined())
}

/// `more.inner.opPromise(work)`: promise form of `op` with async stack trace on rejection.
pub(super) fn host_js_op_promise<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let target = cx.new_record(&[promise.into(), Local::undefined(), Local::undefined()]);
    schedule_js_op(cx, record, args.get(0), target.into(), true)?;
    Ok(promise.into())
}

fn schedule_js_op<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    work: Local<'s>,
    done_or_promise: Local<'s>,
    is_promise: bool,
) -> JsResult<()> {
    let folder = if cfg!(windows) {
        let rt = shared(cx)?;
        Local::number(rt.files.works.folder(rt.proc.cwd.now()) as f64)
    } else {
        Local::undefined()
    };
    let state = cx.new_record(&[
        work,
        done_or_promise,
        Local::boolean(is_promise),
        Local::boolean(false), // made
        Local::boolean(false), // failed
        Local::undefined(),    // result
        folder,
    ]);
    let step = cx.new_builtin_closure(js_op_step, "", 2, state);
    let k = checks::keep(cx, record)?;
    let entry = cx.new_record(&[step.into()]);
    let rt = shared(cx)?;
    let id = rt.lp.next_id();
    keep::store(cx, k, id, entry)?;
    rt.lp.start_op(id);
    Ok(())
}

/// The `step(id, early = false)` closure for the remaining JS files' `op(work, done)`.
fn js_op_step<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let callee: Local<'s> = args.callee().into();
    let state = cx.closure_data(args.callee());
    let Some(state_arr) = state.as_array() else {
        return Ok(Local::undefined());
    };
    let [work, done, is_promise, made, failed, result, folder] = slots(cx, state, 0)?;
    let early = args.get(1).as_bool() == Some(true);
    let id = args.get(0);
    let (mut is_failed, mut res) = (failed.as_bool() == Some(true), result);
    if made.as_bool() != Some(true) {
        let call_r = run_in_folder(cx, folder, |cx| {
            cx.call(work, Local::undefined(), &[callee, id])
        });
        match call_r {
            Ok(v) => {
                is_failed = false;
                res = v;
            }
            Err(t) => {
                let e = cx.catch_exception(t)?;
                if early && parts::is_no_room(cx, e)? {
                    return Err(cx.throw(e));
                }
                is_failed = true;
                res = e;
            }
        }
        front::put_slot(cx, state_arr.into(), 4, Local::boolean(is_failed));
        front::put_slot(cx, state_arr.into(), 5, res);
    }
    let waiting = !is_failed && res.is_same_bits(&callee);
    front::put_slot(cx, state_arr.into(), 3, Local::boolean(early && !waiting));
    if early || waiting {
        return Ok(Local::undefined());
    }
    if is_promise.as_bool() == Some(true) {
        let [promise_v, orig_fn, orig_this] = slots(cx, done, 0)?;
        if let Some(promise) = promise_v.as_object() {
            if is_failed {
                let err_state = cx.new_record(&[promise.into(), orig_fn, orig_this, res]);
                cx.await_host(Local::undefined(), promises::reject_with_stack, err_state)?;
            } else if res.is_object() {
                cx.resolve_pending(promise, res)?;
            } else {
                cx.fulfill_promise(promise, res);
            }
        }
    } else if is_failed {
        cx.call(done, Local::undefined(), &[res])?;
    } else if res.is_undefined() {
        cx.call(done, Local::undefined(), &[Local::null()])?;
    } else {
        cx.call(done, Local::undefined(), &[Local::null(), res])?;
    }
    Ok(Local::undefined())
}

fn run_in_folder<'s, R>(
    cx: &mut Cx<'s>,
    folder: Local<'s>,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<R>,
) -> JsResult<R> {
    if !cfg!(windows) {
        return f(cx);
    }
    let Some(at) = folder.as_number().map(|n| n as usize) else {
        return f(cx);
    };
    let saved = shared(cx)?.files.works.folder_at(at);
    if let Some(dir) = saved {
        shared(cx)?.proc.cwd.fix(Some(dir));
        let r = f(cx);
        shared(cx)?.proc.cwd.fix(None);
        return r;
    }
    f(cx)
}

/// The default open flags for `writeFile` (`w`) or `appendFile` (`a`).
pub(super) const fn write_default_flags(append: bool) -> i32 {
    let f = &files::FLAGS;
    f.creat | f.wronly | if append { f.append } else { f.trunc }
}
