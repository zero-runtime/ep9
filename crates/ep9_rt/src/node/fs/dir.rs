//! `fs.Dir`, `fs.opendir`, `fs.opendirSync`, and `fs.promises.opendir` (ported from Node.js v24.22.1
//! `lib/internal/fs/dir.js`; MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  fs.opendirSync(path, opts) ─► open_dir_os ─► Dir { #state: [handle, path, buf, head, closed, ...] }
//!  fs.opendir(path, opts, cb) ─► PendingOp::OpenDir (POLL) ─► new Dir ─► cb(null, dir)
//!  dir.readSync() / read(cb)  ─► bufferedEntries / handlerQueue / read_dir_entries (POLL for async)
//!  dir.entries() / [@@asyncIterator] ─► host DirAsyncIterator class driven by crate::flow (FIFO queue)
//! ```
//!
//! Open OS directory handles (`ReadDir`) live in `Shared::dirs` keyed by int32 id and drop on close or
//! isolate drop. No `RefCell` borrow ever crosses a call into JS (H40 rule 12). Every public method
//! that Node calls by name (`processReadResult`, `readSyncRecursive`, `close`, `closeSync`,
//! `handle.read`, `handle.close`) is checked or read dynamically at each step.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::ReadDir;

use ep9_vm::{
    Args, Cx, HostKey, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, WellKnownSymbol,
};

use super::super::buffer;
use super::super::errors::{self, Code};
use super::super::shared;
use super::checks::{self, Options};
use super::error::{throw_uv, uv, uv_of};
use super::promises::{self, AsyncPath, Mode, PendingOp, StepCtx, StepOutcome};
use super::{Entry, FsPath, below, front, kind_of, more, parts, stats};
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::web::slots;

const FILE: &str = "node:internal/fs/dir";

/// The open folders by their numbers, from 1 on.
#[derive(Default)]
pub(crate) struct Dirs(RefCell<BTreeMap<i32, ReadDir>>);

// ---- DirData record slots ------------------------------------------------------------------------

const D_MORE: u64 = 0;
const D_CLASS: u64 = 1;
const D_PROTO: u64 = 2;
const D_KEY: u64 = 3;
const D_LIKE: u64 = 4;
const D_ITER_PROTO: u64 = 5;
const D_ITER_KEY: u64 = 6;
const D_ITER_LIKE: u64 = 7;
const D_FN_PRR: u64 = 8;
const D_FN_RECUR: u64 = 9;
const D_FN_CLOSE: u64 = 10;
const D_FN_CLOSE_SYNC: u64 = 11;
const D_KEY_PRR: u64 = 12;
const D_KEY_RECUR: u64 = 13;
const D_KEY_CLOSE: u64 = 14;
const D_KEY_CLOSE_SYNC: u64 = 15;
const D_UTF8: u64 = 16;
const D_SLOTS: usize = 17;

// ---- DirState private record slots ---------------------------------------------------------------
// Layout: [handle, path, buf, buf_head, closed, encoding, buffer_size, recursive, op_queue,
//          handlers, handlers_head, custom_close, native]

const ST_HANDLE: u64 = 0;
const ST_PATH: u64 = 1;
const ST_BUF: u64 = 2;
const ST_BUF_HEAD: u64 = 3;
const ST_CLOSED: u64 = 4;
const ST_ENCODING: u64 = 5; // slot 6 is buffer_size (read via slots::<2> at ST_ENCODING)
const ST_RECURSIVE: u64 = 7;
const ST_OP_QUEUE: u64 = 8;
const ST_HANDLERS: u64 = 9;
const ST_HANDLERS_HEAD: u64 = 10;
const ST_CUSTOM_CLOSE: u64 = 11;
const ST_NATIVE: u64 = 12;

// ---- DirAsyncIterator private record slots -------------------------------------------------------
// Layout: [dir, phase, busy, queue, qhead]

const IT_DIR: u64 = 0;
const IT_PHASE: u64 = 1; // 0 = unstarted, 1 = active/suspended, 2 = completed
const IT_BUSY: u64 = 2;
const IT_QUEUE: u64 = 3;
const IT_QHEAD: u64 = 4;

const REQ_NEXT: i32 = 0;
const REQ_RETURN: i32 = 1;
const REQ_THROW: i32 = 2;

const OP_READ_SYNC: i32 = 0;
const OP_READ_ASYNC: i32 = 1;
const OP_CLOSE: i32 = 2;

// ---- OS helpers ----------------------------------------------------------------------------------

/// Registers an already-opened `ReadDir` in `Shared::dirs` and returns its handle id.
#[inline(never)]
pub(super) fn register_read_dir(cx: &mut Cx<'_>, dir: std::fs::ReadDir) -> JsResult<i32> {
    let rt = shared(cx)?;
    let mut dirs = rt.dirs.0.borrow_mut();
    let id = dirs
        .last_key_value()
        .map_or(1, |(id, _)| id.wrapping_add(1));
    dirs.insert(id, dir);
    Ok(id)
}

/// Opens `path` as a directory handle in `Shared::dirs`. `named`: include path in error message.
#[inline(never)]
pub(super) fn open_dir_os(cx: &mut Cx<'_>, path: &FsPath, named: bool) -> JsResult<i32> {
    let here = cfg!(windows) && path.given().is_empty();
    let rt = shared(cx)?;
    let at = if here { &rt.proc.cwd } else { &path.at };
    match std::fs::read_dir(at) {
        Ok(dir) => register_read_dir(cx, dir),
        Err(e) => {
            let file = cfg!(windows) && path.at.is_file();
            let uv = if file { uv("ENOTDIR") } else { uv_of(&e) };
            if named {
                return Err(path.fail_uv(cx, uv, "opendir"));
            }
            Err(throw_uv(cx, uv, "opendir", None))
        }
    }
}

/// Reads up to `count` entry names from open directory `id`. Returns `Ok(None)` at EOF or closed id.
pub(super) fn read_dir_names_batch(
    cx: &mut Cx<'_>,
    id: i32,
    count: usize,
) -> JsResult<Option<Vec<OsString>>> {
    let rt = shared(cx)?;
    let next = {
        let mut dirs = rt.dirs.0.borrow_mut();
        match dirs.get_mut(&id) {
            Some(dir) => dir
                .take(count.max(1))
                .map(|entry| Ok(entry?.file_name()))
                .collect::<std::io::Result<Vec<OsString>>>(),
            None => return Ok(None),
        }
    };
    match next {
        Ok(names) if names.is_empty() => Ok(None),
        Ok(names) => Ok(Some(names)),
        Err(e) => Err(throw_uv(cx, uv_of(&e), "readdir", None)),
    }
}

/// Reads up to `count` entries from open directory `id`. Returns `Ok(None)` at EOF or closed id.
#[inline(never)]
fn read_dir_entries(cx: &mut Cx<'_>, id: i32, count: usize) -> JsResult<Option<Vec<Entry>>> {
    let rt = shared(cx)?;
    let next = {
        let mut dirs = rt.dirs.0.borrow_mut();
        match dirs.get_mut(&id) {
            Some(dir) => dir
                .take(count.max(1))
                .map(|entry| {
                    let entry = entry?;
                    Ok((entry.file_name(), kind_of(entry.file_type()?)))
                })
                .collect::<std::io::Result<Vec<Entry>>>(),
            None => return Ok(None),
        }
    };
    match next {
        Ok(entries) if entries.is_empty() => Ok(None),
        Ok(entries) => Ok(Some(entries)),
        Err(e) => Err(throw_uv(cx, uv_of(&e), "readdir", None)),
    }
}

/// Closes open directory `id` in `Shared::dirs`.
pub(super) fn close_dir_id(cx: &mut Cx<'_>, id: i32) -> JsResult<()> {
    let old = shared(cx)?.dirs.0.borrow_mut().remove(&id);
    drop(old);
    Ok(())
}

/// Closes a native id (only when `is_native` is true) or custom JS handle object.
fn close_handle<'s>(cx: &mut Cx<'s>, handle: Local<'s>, is_native: bool) -> JsResult<()> {
    if is_native && let Some(id) = handle.as_int32() {
        return close_dir_id(cx, id);
    }
    let close_fn = cx.get_v(handle, "close")?;
    cx.call(close_fn, handle, &[])?;
    Ok(())
}

/// Returns the native directory ID only if this `Dir` was constructed by `opendir`/`opendirSync`.
fn native_dir_id<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
    handle: Local<'s>,
) -> JsResult<Option<i32>> {
    let [native_v] = slots(cx, state, ST_NATIVE)?;
    if native_v.as_bool() == Some(true) {
        Ok(handle.as_int32())
    } else {
        Ok(None)
    }
}

/// Formats one OS directory entry name according to `encoding`.
fn format_name<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    name: &OsStr,
    encoding: Local<'s>,
) -> JsResult<Local<'s>> {
    if !cx.to_boolean(encoding)
        || checks::is_text(cx, encoding, "utf8")?
        || checks::is_text(cx, encoding, "utf-8")?
    {
        return match name.to_str() {
            Some(s) => Ok(cx.new_string(s)?.into()),
            None => Ok(cx.new_string(&name.to_string_lossy())?.into()),
        };
    }
    if checks::is_text(cx, encoding, "buffer")? {
        return checks::new_buffer(cx, front_rec, name.as_encoded_bytes());
    }
    if let Some(enc) = buffer::name_enc(cx, encoding)?
        && front::buffer_to_string_untouched(cx, front_rec)?
    {
        return buffer::bytes_text(cx, name.as_encoded_bytes().to_vec(), enc);
    }
    let buf = checks::new_buffer(cx, front_rec, name.as_encoded_bytes())?;
    let to_str = cx.get_v(buf, "toString")?;
    cx.call(to_str, buf, &[encoding])
}

/// Converts raw OS entries into Node's `[name0, kind0, ...]` array (for custom `processReadResult`).
fn entries_to_raw_array<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    entries: &[Entry],
    encoding: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut list = cx.late_array(entries.len() as u64 * 2);
    let mut i = 0;
    for (name, kind) in entries {
        let name_v = format_name(cx, front_rec, name, encoding)?;
        cx.put_late(&mut list, i, name_v)?;
        i += 1;
        cx.put_late(&mut list, i, Local::int32(*kind))?;
        i += 1;
    }
    Ok(cx.end_late_array(list, i).into())
}

// ---- HostTables & exports ------------------------------------------------------------------------

fn dir_class_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("Dir", 3, dir_ctor);
    t.getter("path", dir_get_path);
    t.method("read", 1, dir_read);
    t.method("processReadResult", 2, dir_process_read_result);
    t.method("readSyncRecursive", 1, dir_read_sync_recursive);
    t.method("readSync", 0, dir_read_sync);
    t.method("close", 1, dir_close);
    t.method("closeSync", 0, dir_close_sync);
    t.method("entries", 0, dir_entries);
    t.method(WellKnownSymbol::DISPOSE, 0, dir_dispose);
    t.method(WellKnownSymbol::ASYNC_DISPOSE, 0, dir_async_dispose);
    t.same(HostKey::Symbol(WellKnownSymbol::ASYNC_ITERATOR), "entries");
}

fn dir_iter_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("next", 1, iter_next);
    t.method("return", 1, iter_return);
    t.method("throw", 1, iter_throw);
}

fn fs_exports_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("opendir", 3, fs_opendir).enumerable().constructs();
    t.method("opendirSync", 2, fs_opendir_sync)
        .enumerable()
        .constructs();
}

fn promises_exports_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("opendir", 3, promises_opendir).enumerable();
}

/// Initializes `DirData` in `more_rec[DIR_DATA]` and attaches `Dir`, `opendir`, `opendirSync` to `node:fs`.
#[inline(never)]
pub(super) fn add_fs<'s>(
    cx: &mut Cx<'s>,
    exports: Local<'s, JsObject>,
    more_rec: Local<'s>,
) -> JsResult<()> {
    let ddata = make_dir_data(cx, more_rec)?;
    front::put_slot(cx, more_rec, more::DIR_DATA, ddata);
    let [dir_cls] = slots(cx, ddata, D_CLASS)?;
    cx.create_data_property_or_throw(exports, "Dir", dir_cls)?;
    cx.define_host_members(exports, fs_exports_table, ddata)?;
    Ok(())
}

/// Attaches `opendir` to `node:fs/promises`.
#[inline(never)]
pub(super) fn add_promises<'s>(
    cx: &mut Cx<'s>,
    promises: Local<'s, JsObject>,
    more_rec: Local<'s>,
) -> JsResult<()> {
    let [ddata] = slots(cx, more_rec, more::DIR_DATA)?;
    cx.define_host_members(promises, promises_exports_table, ddata)
}

#[inline(never)]
fn make_dir_data<'s>(cx: &mut Cx<'s>, more_rec: Local<'s>) -> JsResult<Local<'s, JsArray>> {
    let ddata = cx.new_record(&[Local::undefined(); D_SLOTS]);
    let dir_key = cx.new_private_name("#dir");
    let utf8 = cx.new_string("utf8")?;
    front::put_slot(cx, ddata.into(), D_MORE, more_rec);
    front::put_slot(cx, ddata.into(), D_KEY, dir_key.value());
    front::put_slot(cx, ddata.into(), D_UTF8, utf8);

    let dir_cls = cx.new_host_class(dir_class_table, ddata, None)?;
    let dir_proto = cx.get_v(dir_cls, "prototype")?;
    front::put_slot(cx, ddata.into(), D_CLASS, dir_cls);
    front::put_slot(cx, ddata.into(), D_PROTO, dir_proto);
    if let Some(proto_obj) = dir_proto.as_object() {
        let like = cx.new_private_object(proto_obj, dir_key, Local::null());
        front::put_slot(cx, ddata.into(), D_LIKE, like);
        let k_prr = cx.key("processReadResult");
        let k_rec = cx.key("readSyncRecursive");
        let k_cls = cx.key("close");
        let k_clss = cx.key("closeSync");
        let fn_prr = cx.get(proto_obj, k_prr)?;
        let fn_rec = cx.get(proto_obj, k_rec)?;
        let fn_cls = cx.get(proto_obj, k_cls)?;
        let fn_clss = cx.get(proto_obj, k_clss)?;
        front::put_slot(cx, ddata.into(), D_FN_PRR, fn_prr);
        front::put_slot(cx, ddata.into(), D_FN_RECUR, fn_rec);
        front::put_slot(cx, ddata.into(), D_FN_CLOSE, fn_cls);
        front::put_slot(cx, ddata.into(), D_FN_CLOSE_SYNC, fn_clss);
        front::put_slot(cx, ddata.into(), D_KEY_PRR, k_prr.value());
        front::put_slot(cx, ddata.into(), D_KEY_RECUR, k_rec.value());
        front::put_slot(cx, ddata.into(), D_KEY_CLOSE, k_cls.value());
        front::put_slot(cx, ddata.into(), D_KEY_CLOSE_SYNC, k_clss.value());
    }
    Ok(ddata)
}

#[inline(never)]
fn ensure_dir_iter<'s>(cx: &mut Cx<'s>, ddata: Local<'s>) -> JsResult<[Local<'s>; 3]> {
    let [iter_proto, iter_key_v, iter_like] = slots(cx, ddata, D_ITER_PROTO)?;
    if !iter_proto.is_undefined() {
        return Ok([iter_proto, iter_key_v, iter_like]);
    }
    let iter_key = cx.new_private_name("#dirIter");
    let async_iter_proto = cx.intrinsic(IntrinsicId::AsyncIteratorPrototype);
    let proto = cx.new_object_with_proto(async_iter_proto);
    cx.define_host_members(proto, dir_iter_table, ddata)?;
    let like = cx.new_private_object(proto, iter_key, Local::null());
    front::put_slot(cx, ddata, D_ITER_PROTO, proto);
    front::put_slot(cx, ddata, D_ITER_KEY, iter_key.value());
    front::put_slot(cx, ddata, D_ITER_LIKE, like);
    Ok([proto.into(), iter_key.value(), like.into()])
}

fn front_of<'s>(cx: &mut Cx<'s>, ddata: Local<'s>) -> JsResult<Local<'s>> {
    let [more_rec] = slots(cx, ddata, D_MORE)?;
    more::front_of(cx, more_rec)
}

/// Checks if `this.<method>` resolves to the unmodified original `Dir.prototype.<method>`.
fn method_untouched<'s>(
    cx: &mut Cx<'s>,
    ddata: Local<'s>,
    this: Local<'s>,
    fn_slot: u64,
    key_slot: u64,
) -> JsResult<Option<Local<'s>>> {
    let Some(obj) = this.as_object() else {
        return Ok(None);
    };
    let [orig_fn] = slots(cx, ddata, fn_slot)?;
    let [key_v] = slots(cx, ddata, key_slot)?;
    let Some(key) = cx.as_key(key_v) else {
        return Ok(None);
    };
    let [dir_proto] = slots(cx, ddata, D_PROTO)?;
    if !cx.is_proxy(obj)
        && cx.has_no_names(obj)
        && cx.get_prototype_of(obj)?.is_same_bits(&dir_proto)
        && let Some(proto_obj) = dir_proto.as_object()
        && cx.own_is_as(proto_obj, key, orig_fn, false)
    {
        return Ok(None);
    }
    let f = cx.get(obj, key)?;
    if f.is_same_bits(&orig_fn) {
        Ok(None)
    } else {
        Ok(Some(f))
    }
}

fn get_dir_state<'s>(
    cx: &mut Cx<'s>,
    ddata: Local<'s>,
    this: Local<'s>,
    private_name_for_err: &str,
) -> JsResult<Local<'s, JsArray>> {
    let [key_v] = slots(cx, ddata, D_KEY)?;
    if let Some(key) = cx.as_key(key_v)
        && let Some(st) = cx.private_get(this, key)
        && let Some(arr) = st.as_array()
    {
        return Ok(arr);
    }
    Err(cx.throw_type_error(&format!(
        "Cannot read private member #{private_name_for_err} from an object whose class did not declare it"
    )))
}

fn dir_closed_err(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    errors::throw_with(cx, Code::DirClosed, &[])
}

fn dir_concurrent_err(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    errors::throw_with(cx, Code::DirConcurrentOperation, &[])
}

// ---- Options parsing -----------------------------------------------------------------------------

struct ParsedDirOpts<'s> {
    encoding: Local<'s>,
    buffer_size: f64,
    recursive: bool,
}

/// Validates `options` at `opendir` / `opendirSync` entry (`getOptions(options, { encoding: 'utf8' })`).
fn validate_opendir_opts<'s>(
    cx: &mut Cx<'s>,
    ddata: Local<'s>,
    front_rec: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    if options.is_undefined_or_null() || options.is_callable() {
        return Ok(Local::undefined());
    }
    if options.is_string() {
        let obj = cx.new_object();
        cx.create_data_property_or_throw(obj, "encoding", options)?;
        checks::verify(cx, front_rec, &Options::Given(obj))?;
        return Ok(obj.into());
    }
    let Some(obj) = options.as_object() else {
        let _ = checks::options(cx, front_rec, options, Options::Empty)?;
        return Ok(Local::undefined());
    };
    let _ = ddata;
    checks::verify(cx, front_rec, &Options::Given(obj))?;
    Ok(obj.into())
}

/// Parses `Dir` constructor options (`{ bufferSize: 32, ...getOptions(options, { encoding: 'utf8' }) }`).
/// Closes `handle` if `bufferSize` validation throws (matching Node `lib/internal/fs/dir.js`).
#[inline(never)]
fn parse_dir_ctor_opts<'s>(
    cx: &mut Cx<'s>,
    ddata: Local<'s>,
    front_rec: Local<'s>,
    handle: Local<'s>,
    is_native: bool,
    options: Local<'s>,
) -> JsResult<ParsedDirOpts<'s>> {
    let [utf8] = slots(cx, ddata, D_UTF8)?;
    let (encoding, buf_size_v, recursive) =
        if options.is_undefined_or_null() || options.is_callable() {
            (utf8, Local::int32(32), false)
        } else if options.is_string() {
            let tmp = cx.new_object();
            cx.create_data_property_or_throw(tmp, "encoding", options)?;
            checks::verify(cx, front_rec, &Options::Given(tmp))?;
            (options, Local::int32(32), false)
        } else {
            let Some(opts_obj) = options.as_object() else {
                let _ = checks::options(cx, front_rec, options, Options::Empty)?;
                return Ok(ParsedDirOpts {
                    encoding: utf8,
                    buffer_size: 32.0,
                    recursive: false,
                });
            };
            checks::verify(cx, front_rec, &Options::Given(opts_obj))?;
            // Exact `{ bufferSize: 32, ...opts_obj }` semantics (including own enumerable `bufferSize: undefined`).
            let merged = cx.new_object();
            cx.create_data_property_or_throw(merged, "bufferSize", Local::int32(32))?;
            front::spread(cx, merged, opts_obj)?;
            let enc = cx.get(merged, "encoding")?;
            let bs = cx.get(merged, "bufferSize")?;
            let rec_v = cx.get(merged, "recursive")?;
            let rec = cx.to_boolean(rec_v);
            (enc, bs, rec)
        };

    match checks::integer(
        cx,
        front_rec,
        buf_size_v,
        "options.bufferSize",
        1,
        checks::MAX_UINT32,
    ) {
        Ok(n) => Ok(ParsedDirOpts {
            encoding,
            buffer_size: n as f64,
            recursive,
        }),
        Err(t) => {
            let err = cx.catch_exception(t)?;
            let _ = close_handle(cx, handle, is_native);
            Err(cx.throw(err))
        }
    }
}

/// Constructs a `Dir` instance with private `#dir` state.
fn build_dir_instance<'s>(
    cx: &mut Cx<'s>,
    ddata: Local<'s>,
    handle: Local<'s>,
    is_native: bool,
    path: Local<'s>,
    opts: ParsedDirOpts<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let buf = cx.new_array();
    let handlers = cx.new_array();
    let state = cx.new_record(&[
        handle,
        path,
        buf.into(),
        Local::int32(0),
        Local::boolean(false),
        opts.encoding,
        Local::number(opts.buffer_size),
        Local::boolean(opts.recursive),
        Local::null(),
        handlers.into(),
        Local::int32(0),
        Local::undefined(),
        Local::boolean(is_native),
    ]);
    let [dir_cls, dir_proto, dir_key_v, dir_like] = slots(cx, ddata, D_CLASS)?;
    let Some(dir_key) = cx.as_key(dir_key_v) else {
        return Err(cx.throw_type_error("ep9_rt: Dir missing private key"));
    };
    let obj = if nt.is_undefined() || nt.is_same_bits(&dir_cls) {
        if let Some(like_obj) = dir_like.as_object()
            && let Some(o) = cx.new_object_like(like_obj, state)
        {
            o
        } else if let Some(proto_obj) = dir_proto.as_object() {
            cx.new_private_object(proto_obj, dir_key, state)
        } else {
            let p = cx.intrinsic(IntrinsicId::ObjectPrototype);
            cx.new_private_object(p, dir_key, state)
        }
    } else {
        let sub_proto = cx.get_v(nt, "prototype")?;
        let proto_obj = match sub_proto.as_object() {
            Some(p) => p,
            None => match dir_proto.as_object() {
                Some(p) => p,
                None => cx.intrinsic(IntrinsicId::ObjectPrototype),
            },
        };
        cx.new_private_object(proto_obj, dir_key, state)
    };
    // Capture overridden `this.close` at construction time (matching Node's
    // `this[kDirClosePromisified] = bind(promisify(this.close), this)`; `kDirReadPromisified`
    // binds internal `kDirReadImpl`, never `this.read`).
    if let Some(custom_close) = method_untouched(cx, ddata, obj.into(), D_FN_CLOSE, D_KEY_CLOSE)? {
        let front_rec = front_of(cx, ddata)?;
        checks::function(cx, front_rec, custom_close, "original")?;
        front::put_slot(cx, state.into(), ST_CUSTOM_CLOSE, custom_close);
    }
    Ok(obj)
}

// ---- `Dir` methods -------------------------------------------------------------------------------

fn dir_ctor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(cx.throw_type_error("Class constructor Dir cannot be invoked without 'new'"));
    }
    let ddata = cx.closure_data(args.callee());
    let handle = args.get(0);
    if handle.is_undefined_or_null() {
        return Err(errors::missing_args(cx, &["handle"]));
    }
    let path = args.get(1);
    let front_rec = front_of(cx, ddata)?;
    let opts = parse_dir_ctor_opts(cx, ddata, front_rec, handle, false, args.get(2))?;
    build_dir_instance(cx, ddata, handle, false, path, opts, nt).map(Into::into)
}

fn dir_get_path<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ddata = cx.closure_data(args.callee());
    let [key_v] = slots(cx, ddata, D_KEY)?;
    if let Some(key) = cx.as_key(key_v)
        && let Some(st) = cx.private_get(this, key)
    {
        let [path] = slots(cx, st, ST_PATH)?;
        return Ok(path);
    }
    Err(errors::invalid_this(cx, "Dir"))
}

fn buf_len<'s>(cx: &Cx<'s>, state: Local<'s, JsArray>) -> u64 {
    let buf = cx
        .dense_element(state, ST_BUF)
        .unwrap_or(Local::undefined());
    let head = cx
        .dense_element(state, ST_BUF_HEAD)
        .and_then(|v| v.as_int32())
        .unwrap_or(0)
        .max(0) as u64;
    cx.array_length(buf).unwrap_or(0).saturating_sub(head)
}

fn buf_push<'s>(cx: &mut Cx<'s>, state: Local<'s, JsArray>, item: Local<'s>) -> JsResult<()> {
    let [buf_v] = slots(cx, state, ST_BUF)?;
    if let Some(arr) = buf_v.as_array() {
        let len = cx.array_length(arr).unwrap_or(0);
        front::put_slot(cx, arr.into(), len, item);
    }
    Ok(())
}

#[inline(never)]
fn queue_shift<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
    list_slot: u64,
    head_slot: u64,
) -> JsResult<Option<Local<'s>>> {
    let [list_v, head_v] = slots(cx, state, list_slot)?;
    let Some(arr) = list_v.as_array() else {
        return Ok(None);
    };
    let head = head_v.as_int32().unwrap_or(0).max(0) as u64;
    let len = cx.array_length(arr).unwrap_or(0);
    if head >= len {
        return Ok(None);
    }
    let val = cx.dense_element(arr, head).unwrap_or(Local::undefined());
    front::put_slot(cx, arr.into(), head, Local::undefined());
    let next_head = head + 1;
    if next_head >= len {
        let fresh = cx.new_array();
        front::put_slot(cx, state.into(), list_slot, fresh);
        front::put_slot(cx, state.into(), head_slot, Local::int32(0));
    } else if next_head >= 32 && next_head * 2 >= len {
        let fresh = cx.new_array();
        for i in next_head..len {
            let item = cx.dense_element(arr, i).unwrap_or(Local::undefined());
            front::put_slot(cx, fresh.into(), i - next_head, item);
        }
        front::put_slot(cx, state.into(), list_slot, fresh);
        front::put_slot(cx, state.into(), head_slot, Local::int32(0));
    } else {
        front::put_slot(cx, state.into(), head_slot, Local::int32(next_head as i32));
    }
    Ok(Some(val))
}

fn buf_shift<'s>(cx: &mut Cx<'s>, state: Local<'s, JsArray>) -> JsResult<Local<'s>> {
    Ok(queue_shift(cx, state, ST_BUF, ST_BUF_HEAD)?.unwrap_or(Local::undefined()))
}

fn handlers_push<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
    handle: Local<'s>,
    path: Local<'s>,
) -> JsResult<()> {
    let [list_v] = slots(cx, state, ST_HANDLERS)?;
    if let Some(arr) = list_v.as_array() {
        let pair = cx.new_record(&[handle, path]);
        let len = cx.array_length(arr).unwrap_or(0);
        front::put_slot(cx, arr.into(), len, pair);
    }
    Ok(())
}

fn handlers_shift<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
) -> JsResult<Option<(Local<'s>, Local<'s>)>> {
    let Some(pair) = queue_shift(cx, state, ST_HANDLERS, ST_HANDLERS_HEAD)? else {
        return Ok(None);
    };
    let [h, p] = slots(cx, pair, 0)?;
    Ok(Some((h, p)))
}

fn close_handlers<'s>(cx: &mut Cx<'s>, state: Local<'s, JsArray>) -> JsResult<()> {
    while let Some((h, _)) = handlers_shift(cx, state)? {
        cx.poll_interrupt()?;
        close_handle(cx, h, true)?;
    }
    Ok(())
}

/// Pushes OS entries directly into `ST_BUF` as `Dirent`s (fast path) or invokes replaced `processReadResult`.
#[inline(never)]
fn deliver_entries<'s>(
    cx: &mut Cx<'s>,
    ddata: Local<'s>,
    front_rec: Local<'s>,
    this: Local<'s>,
    state: Local<'s, JsArray>,
    path: Local<'s>,
    entries: &[Entry],
) -> JsResult<()> {
    let [encoding] = slots(cx, state, ST_ENCODING)?;
    if let Some(custom_prr) = method_untouched(cx, ddata, this, D_FN_PRR, D_KEY_PRR)? {
        let raw = entries_to_raw_array(cx, front_rec, entries, encoding)?;
        cx.call(custom_prr, this, &[path, raw])?;
        return Ok(());
    }
    let dirent_rec = front::dirent_record(cx, front_rec)?;
    for (name, kind) in entries {
        let name_v = format_name(cx, front_rec, name, encoding)?;
        let dirent = stats::entry(cx, dirent_rec, name_v, Local::int32(*kind), path)?;
        buf_push(cx, state, dirent)?;
    }
    Ok(())
}

/// `Dir.prototype.processReadResult(path, result)`
fn dir_process_read_result<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ddata = cx.closure_data(args.callee());
    let state = get_dir_state(cx, ddata, this, "bufferedEntries")?;
    let front_rec = front_of(cx, ddata)?;
    let dirent_rec = front::dirent_record(cx, front_rec)?;
    let (path, result) = (args.get(0), args.get(1));
    let len = cx.array_length(result).unwrap_or(0) / 2;
    for i in 0..len {
        cx.poll_interrupt()?;
        let [name, kind] = slots(cx, result, 2 * i)?;
        let dirent = stats::entry(cx, dirent_rec, name, kind, path)?;
        buf_push(cx, state, dirent)?;
    }
    Ok(Local::undefined())
}

/// `Dir.prototype.readSyncRecursive(dirent)`
fn dir_read_sync_recursive<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ddata = cx.closure_data(args.callee());
    let state = get_dir_state(cx, ddata, this, "handlerQueue")?;
    let front_rec = front_of(cx, ddata)?;
    do_read_sync_recursive(cx, front_rec, state, args.get(0))?;
    Ok(Local::undefined())
}

fn do_read_sync_recursive<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    state: Local<'s, JsArray>,
    dirent: Local<'s>,
) -> JsResult<()> {
    let parent = cx.get_v(dirent, "parentPath")?;
    let name = cx.get_v(dirent, "name")?;
    let joined_os = join_dirent_path(cx, parent, name)?;
    let joined_js = parts::exact(cx, front_rec, &joined_os)?;
    let fs_path = FsPath::of(cx, joined_os)?;
    let id = open_dir_os(cx, &fs_path, true)?;
    handlers_push(cx, state, Local::int32(id), joined_js)
}

fn join_dirent_path<'s>(cx: &mut Cx<'s>, parent: Local<'s>, name: Local<'s>) -> JsResult<OsString> {
    let to_os = |cx: &mut Cx<'s>, v: Local<'s>| -> JsResult<OsString> {
        #[cfg(unix)]
        if super::super::process::is_view(cx, v) {
            let bytes = super::super::process::chunk_bytes(cx, v)?;
            return Ok(std::os::unix::ffi::OsStringExt::from_vec(bytes));
        }
        Ok(cx.to_rust_string(v)?.into())
    };
    let p_os = to_os(cx, parent)?;
    let n_os = to_os(cx, name)?;
    Ok(below(&p_os, &n_os))
}

fn process_handler_queue<'s>(
    cx: &mut Cx<'s>,
    ddata: Local<'s>,
    front_rec: Local<'s>,
    this: Local<'s>,
    state: Local<'s, JsArray>,
) -> JsResult<bool> {
    while let Some((handle, path)) = handlers_shift(cx, state)? {
        cx.poll_interrupt()?;
        let [encoding, bs_v] = slots(cx, state, ST_ENCODING)?;
        let count = bs_v.as_number().unwrap_or(32.0) as usize;
        if let Some(id) = handle.as_int32() {
            match read_dir_entries(cx, id, count)? {
                Some(entries) => {
                    let non_empty = !entries.is_empty();
                    deliver_entries(cx, ddata, front_rec, this, state, path, &entries)?;
                    if non_empty {
                        handlers_push(cx, state, handle, path)?;
                    }
                }
                None => close_dir_id(cx, id)?,
            }
        } else {
            let read_fn = cx.get_v(handle, "read")?;
            let result = cx.call(read_fn, handle, &[encoding, bs_v])?;
            if !result.is_null() {
                let prr = cx.get_v(this, "processReadResult")?;
                cx.call(prr, this, &[path, result])?;
                let len = cx.get_v(result, "length")?.as_number().unwrap_or(0.0);
                if len > 0.0 {
                    handlers_push(cx, state, handle, path)?;
                }
            } else {
                close_handle(cx, handle, true)?;
            }
        }
        if buf_len(cx, state) > 0 {
            break;
        }
    }
    Ok(buf_len(cx, state) > 0)
}

fn next_entry<'s>(
    cx: &mut Cx<'s>,
    ddata: Local<'s>,
    front_rec: Local<'s>,
    this: Local<'s>,
    state: Local<'s, JsArray>,
) -> JsResult<Local<'s>> {
    let dirent = buf_shift(cx, state)?;
    let [rec_v] = slots(cx, state, ST_RECURSIVE)?;
    if rec_v.as_bool() == Some(true) {
        let is_dir_fn = cx.get_v(dirent, "isDirectory")?;
        let is_dir = cx.call(is_dir_fn, dirent, &[])?;
        if cx.to_boolean(is_dir) {
            if let Some(custom) = method_untouched(cx, ddata, this, D_FN_RECUR, D_KEY_RECUR)? {
                cx.call(custom, this, &[dirent])?;
            } else {
                do_read_sync_recursive(cx, front_rec, state, dirent)?;
            }
        }
    }
    Ok(dirent)
}

fn dir_read_sync<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ddata = cx.closure_data(args.callee());
    let state = get_dir_state(cx, ddata, this, "closed")?;
    let [closed_v] = slots(cx, state, ST_CLOSED)?;
    if closed_v.as_bool() == Some(true) {
        return Err(dir_closed_err(cx));
    }
    let [op_q] = slots(cx, state, ST_OP_QUEUE)?;
    if !op_q.is_null() {
        return Err(dir_concurrent_err(cx));
    }
    let front_rec = front_of(cx, ddata)?;
    if process_handler_queue(cx, ddata, front_rec, this, state)? {
        return next_entry(cx, ddata, front_rec, this, state);
    }
    let [handle, path] = slots(cx, state, ST_HANDLE)?;
    let [encoding, bs_v] = slots(cx, state, ST_ENCODING)?;
    if let Some(id) = native_dir_id(cx, state, handle)? {
        let count = bs_v.as_number().unwrap_or(32.0) as usize;
        let Some(entries) = read_dir_entries(cx, id, count)? else {
            return Ok(Local::null());
        };
        deliver_entries(cx, ddata, front_rec, this, state, path, &entries)?;
        return next_entry(cx, ddata, front_rec, this, state);
    }
    let read_fn = cx.get_v(handle, "read")?;
    let result = cx.call(read_fn, handle, &[encoding, bs_v])?;
    if result.is_null() {
        return Ok(Local::null());
    }
    let prr = cx.get_v(this, "processReadResult")?;
    cx.call(prr, this, &[path, result])?;
    next_entry(cx, ddata, front_rec, this, state)
}

fn dir_read<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ddata = cx.closure_data(args.callee());
    if args.is_empty() {
        return read_promisified(cx, ddata, this);
    }
    read_impl(cx, ddata, this, true, args.get(0))
}

fn read_promisified<'s>(cx: &mut Cx<'s>, ddata: Local<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    let promise = promises::new_promise(cx);
    let cb = cx.new_builtin_closure(promise_settle_cb, "", 2, promise);
    if let Err(t) = read_impl(cx, ddata, this, false, cb.into()) {
        return promises::reject_thrown(cx, promise, t);
    }
    Ok(promise.into())
}

fn close_promisified<'s>(
    cx: &mut Cx<'s>,
    ddata: Local<'s>,
    this: Local<'s>,
) -> JsResult<Local<'s>> {
    let promise = promises::new_promise(cx);
    let cb = cx.new_builtin_closure(promise_settle_cb, "", 2, promise);
    let r = (|| -> JsResult<()> {
        let state = get_dir_state(cx, ddata, this, "closePromisified")?;
        let [custom_close] = slots(cx, state, ST_CUSTOM_CLOSE)?;
        if !custom_close.is_undefined() {
            cx.call(custom_close, this, &[cb.into()])?;
            return Ok(());
        }
        close_impl_with_cb(cx, ddata, this, cb.into())
    })();
    if let Err(t) = r {
        return promises::reject_thrown(cx, promise, t);
    }
    Ok(promise.into())
}

/// `(err, result) => err ? reject(err) : resolve(result)`.
fn promise_settle_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(promise) = cx.closure_data(args.callee()).as_object() else {
        return Ok(Local::undefined());
    };
    let err = args.get(0);
    if cx.to_boolean(err) {
        cx.reject_promise(promise, err);
    } else {
        let res = args.get(1);
        if res.is_object() {
            cx.resolve_pending(promise, res)?;
        } else {
            cx.fulfill_promise(promise, res);
        }
    }
    Ok(Local::undefined())
}

fn push_op_queue<'s>(cx: &mut Cx<'s>, queue: Local<'s>, kind: i32, cb: Local<'s>) -> JsResult<()> {
    if let Some(arr) = queue.as_array() {
        let entry = cx.new_record(&[Local::int32(kind), cb]);
        let len = cx.array_length(arr).unwrap_or(0);
        front::put_slot(cx, arr.into(), len, entry);
    }
    Ok(())
}

fn read_impl<'s>(
    cx: &mut Cx<'s>,
    ddata: Local<'s>,
    this: Local<'s>,
    maybe_sync: bool,
    callback: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = get_dir_state(cx, ddata, this, "closed")?;
    let [closed_v] = slots(cx, state, ST_CLOSED)?;
    if closed_v.as_bool() == Some(true) {
        return Err(dir_closed_err(cx));
    }
    if callback.is_undefined() {
        return read_promisified(cx, ddata, this);
    }
    let front_rec = front_of(cx, ddata)?;
    checks::function(cx, front_rec, callback, "callback")?;

    let [op_q] = slots(cx, state, ST_OP_QUEUE)?;
    if !op_q.is_null() {
        let kind = if maybe_sync {
            OP_READ_SYNC
        } else {
            OP_READ_ASYNC
        };
        push_op_queue(cx, op_q, kind, callback)?;
        return Ok(Local::undefined());
    }

    if process_handler_queue(cx, ddata, front_rec, this, state)? {
        match next_entry(cx, ddata, front_rec, this, state) {
            Ok(dirent) => {
                if maybe_sync {
                    promises::push_next_tick(cx, front_rec, callback, &[Local::null(), dirent])?;
                } else {
                    cx.call(callback, Local::undefined(), &[Local::null(), dirent])?;
                }
            }
            Err(t) => {
                let err = cx.catch_exception(t)?;
                cx.call(callback, Local::undefined(), &[err])?;
            }
        }
        return Ok(Local::undefined());
    }

    let q = cx.new_array();
    front::put_slot(cx, state.into(), ST_OP_QUEUE, q);
    let [handle] = slots(cx, state, ST_HANDLE)?;
    let [_, bs_v] = slots(cx, state, ST_ENCODING)?;
    let op = PendingOp::DirRead(Box::new(DirReadOp {
        id: native_dir_id(cx, state, handle)?,
        count: bs_v.as_number().unwrap_or(32.0) as usize,
    }));
    promises::schedule_op_extra(
        cx,
        front_rec,
        callback,
        Local::undefined(),
        Local::undefined(),
        &[ddata, this, state.into(), handle],
        op,
    )?;
    Ok(Local::undefined())
}

fn dir_close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ddata = cx.closure_data(args.callee());
    let callback = args.get(0);
    if callback.is_undefined() {
        let state = match get_dir_state(cx, ddata, this, "closed") {
            Ok(s) => s,
            Err(t) => {
                let p = promises::new_promise(cx);
                return promises::reject_thrown(cx, p, t);
            }
        };
        let [closed_v] = slots(cx, state, ST_CLOSED)?;
        if closed_v.as_bool() == Some(true) {
            let p = promises::new_promise(cx);
            let t = dir_closed_err(cx);
            return promises::reject_thrown(cx, p, t);
        }
        return close_promisified(cx, ddata, this);
    }
    close_impl_with_cb(cx, ddata, this, callback)?;
    Ok(Local::undefined())
}

fn close_impl_with_cb<'s>(
    cx: &mut Cx<'s>,
    ddata: Local<'s>,
    this: Local<'s>,
    callback: Local<'s>,
) -> JsResult<()> {
    let state = get_dir_state(cx, ddata, this, "closed")?;
    let front_rec = front_of(cx, ddata)?;
    checks::function(cx, front_rec, callback, "callback")?;
    let [closed_v] = slots(cx, state, ST_CLOSED)?;
    if closed_v.as_bool() == Some(true) {
        let t = dir_closed_err(cx);
        let err = cx.catch_exception(t)?;
        promises::push_next_tick(cx, front_rec, callback, &[err])?;
        return Ok(());
    }
    let [op_q] = slots(cx, state, ST_OP_QUEUE)?;
    if !op_q.is_null() {
        push_op_queue(cx, op_q, OP_CLOSE, callback)?;
        return Ok(());
    }
    close_handlers(cx, state)?;
    front::put_slot(cx, state.into(), ST_CLOSED, Local::boolean(true));
    let [handle] = slots(cx, state, ST_HANDLE)?;
    let op = PendingOp::DirClose(DirCloseOp {
        mode: Mode::Callback,
        id: native_dir_id(cx, state, handle)?,
    });
    promises::schedule_op_extra(
        cx,
        front_rec,
        callback,
        Local::undefined(),
        Local::undefined(),
        &[handle],
        op,
    )
}

fn dir_close_sync<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ddata = cx.closure_data(args.callee());
    let state = get_dir_state(cx, ddata, this, "closed")?;
    let [closed_v] = slots(cx, state, ST_CLOSED)?;
    if closed_v.as_bool() == Some(true) {
        return Err(dir_closed_err(cx));
    }
    let [op_q] = slots(cx, state, ST_OP_QUEUE)?;
    if !op_q.is_null() {
        return Err(dir_concurrent_err(cx));
    }
    close_handlers(cx, state)?;
    front::put_slot(cx, state.into(), ST_CLOSED, Local::boolean(true));
    let [handle] = slots(cx, state, ST_HANDLE)?;
    let [native_v] = slots(cx, state, ST_NATIVE)?;
    close_handle(cx, handle, native_v.as_bool() == Some(true))?;
    Ok(Local::undefined())
}

fn dir_dispose<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ddata = cx.closure_data(args.callee());
    let state = get_dir_state(cx, ddata, this, "closed")?;
    let [closed_v] = slots(cx, state, ST_CLOSED)?;
    if closed_v.as_bool() == Some(true) {
        return Ok(Local::undefined());
    }
    if let Some(custom) = method_untouched(cx, ddata, this, D_FN_CLOSE_SYNC, D_KEY_CLOSE_SYNC)? {
        cx.call(custom, this, &[])?;
        return Ok(Local::undefined());
    }
    dir_close_sync(cx, this, args, Local::undefined())
}

fn dir_async_dispose<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ddata = cx.closure_data(args.callee());
    flow::promise_of(cx, |cx| {
        let state = get_dir_state(cx, ddata, this, "closed")?;
        let [closed_v] = slots(cx, state, ST_CLOSED)?;
        if closed_v.as_bool() == Some(true) {
            return Ok(Local::undefined());
        }
        close_promisified(cx, ddata, this)
    })
    .map(Into::into)
}

fn dir_entries<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ddata = cx.closure_data(args.callee());
    let [iter_proto, iter_key_v, iter_like] = ensure_dir_iter(cx, ddata)?;
    let Some(iter_key) = cx.as_key(iter_key_v) else {
        return Err(cx.throw_type_error("ep9_rt: Dir iterator missing private key"));
    };
    let q = cx.new_array();
    let istate = cx.new_record(&[
        this,
        Local::int32(0),
        Local::boolean(false),
        q.into(),
        Local::int32(0),
    ]);
    let obj = if let Some(like_obj) = iter_like.as_object()
        && let Some(o) = cx.new_object_like(like_obj, istate)
    {
        o
    } else if let Some(proto_obj) = iter_proto.as_object() {
        cx.new_private_object(proto_obj, iter_key, istate)
    } else {
        return Err(cx.throw_type_error("ep9_rt: Dir iterator missing prototype"));
    };
    Ok(obj.into())
}

// ---- `DirAsyncIterator` + `DirIterFlow` ----------------------------------------------------------

fn get_iter_state<'s>(
    cx: &mut Cx<'s>,
    ddata: Local<'s>,
    this: Local<'s>,
) -> JsResult<Local<'s, JsArray>> {
    let [key_v] = slots(cx, ddata, D_ITER_KEY)?;
    if let Some(key) = cx.as_key(key_v)
        && let Some(st) = cx.private_get(this, key)
        && let Some(arr) = st.as_array()
    {
        return Ok(arr);
    }
    Err(errors::invalid_this(cx, "DirAsyncIterator"))
}

fn iter_enqueue<'s>(
    cx: &mut Cx<'s>,
    ddata: Local<'s>,
    callee: Local<'s>,
    this: Local<'s>,
    kind: i32,
    arg: Local<'s>,
) -> JsResult<Local<'s>> {
    let istate = match get_iter_state(cx, ddata, this) {
        Ok(s) => s,
        Err(t) => {
            let p = promises::new_promise(cx);
            return promises::reject_thrown(cx, p, t);
        }
    };
    let promise = promises::new_promise(cx);
    let [queue_v] = slots(cx, istate, IT_QUEUE)?;
    if let Some(q) = queue_v.as_array() {
        let req = cx.new_record(&[Local::int32(kind), arg, promise.into()]);
        let len = cx.array_length(q).unwrap_or(0);
        front::put_slot(cx, q.into(), len, req);
    }
    let [busy_v] = slots(cx, istate, IT_BUSY)?;
    if busy_v.as_bool() != Some(true) {
        front::put_slot(cx, istate.into(), IT_BUSY, Local::boolean(true));
        let _ = flow::start::<DirIterFlow>(
            cx,
            (callee, this),
            &[
                ddata,
                istate.into(),
                Local::undefined(),
                Local::undefined(),
                Local::boolean(false),
            ],
        )?;
    }
    Ok(promise.into())
}

fn iter_next<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ddata = cx.closure_data(args.callee());
    iter_enqueue(
        cx,
        ddata,
        args.callee().into(),
        this,
        REQ_NEXT,
        Local::undefined(),
    )
}

fn iter_return<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ddata = cx.closure_data(args.callee());
    iter_enqueue(
        cx,
        ddata,
        args.callee().into(),
        this,
        REQ_RETURN,
        args.get(0),
    )
}

fn iter_throw<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ddata = cx.closure_data(args.callee());
    iter_enqueue(
        cx,
        ddata,
        args.callee().into(),
        this,
        REQ_THROW,
        args.get(0),
    )
}

struct DirIterFlow;

const DIF_DDATA: u32 = 0;
const DIF_ISTATE: u32 = 1;
const DIF_REQ: u32 = 2;
const DIF_ERR: u32 = 3;
const DIF_HAS_ERR: u32 = 4;

const STEP_AFTER_READ: u32 = 1;
const STEP_AFTER_EOF_CLOSE: u32 = 2;
const STEP_AFTER_RETURN_CLOSE: u32 = 3;
const STEP_AFTER_FAIL_CLOSE: u32 = 4;
const STEP_AFTER_RETURN_AWAIT_UNSTARTED: u32 = 5;
const STEP_AFTER_RETURN_AWAIT_STARTED: u32 = 6;

fn pop_iter_req<'s>(
    cx: &mut Cx<'s>,
    istate: Local<'s, JsArray>,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let [q_v, head_v] = slots(cx, istate, IT_QUEUE)?;
    let Some(q) = q_v.as_array() else {
        return Ok(None);
    };
    let head = head_v.as_int32().unwrap_or(0).max(0) as u64;
    let len = cx.array_length(q).unwrap_or(0);
    if head >= len {
        return Ok(None);
    }
    let req = cx.dense_element(q, head).unwrap_or(Local::undefined());
    front::put_slot(cx, q.into(), head, Local::undefined());
    let next_head = head + 1;
    if next_head >= len {
        let fresh = cx.new_array();
        front::put_slot(cx, istate.into(), IT_QUEUE, fresh);
        front::put_slot(cx, istate.into(), IT_QHEAD, Local::int32(0));
    } else {
        front::put_slot(cx, istate.into(), IT_QHEAD, Local::int32(next_head as i32));
    }
    Ok(req.as_array())
}

fn settle_req_value<'s>(
    cx: &mut Cx<'s>,
    req: Local<'s>,
    value: Local<'s>,
    done: bool,
) -> JsResult<()> {
    let [_, _, p_v] = slots(cx, req, 0)?;
    if let Some(p) = p_v.as_object() {
        let res = cx.create_iterator_result(value, done);
        cx.fulfill_promise(p, res);
    }
    Ok(())
}

fn reject_req<'s>(cx: &mut Cx<'s>, req: Local<'s>, err: Local<'s>) -> JsResult<()> {
    let [_, _, p_v] = slots(cx, req, 0)?;
    if let Some(p) = p_v.as_object() {
        cx.reject_promise(p, err);
    }
    Ok(())
}

#[inline(never)]
fn start_next_iter_req<'s>(
    cx: &mut Cx<'s>,
    s: FlowState<'s>,
    ddata: Local<'s>,
    istate: Local<'s, JsArray>,
) -> JsResult<Next<'s>> {
    loop {
        cx.poll_interrupt()?;
        let Some(req) = pop_iter_req(cx, istate)? else {
            front::put_slot(cx, istate.into(), IT_BUSY, Local::boolean(false));
            return Ok(flow::done(Local::undefined()));
        };
        s.set(cx, DIF_REQ, req);
        s.set(cx, DIF_ERR, Local::undefined());
        s.set(cx, DIF_HAS_ERR, Local::boolean(false));
        let [dir_obj, phase_v] = slots(cx, istate, IT_DIR)?;
        let phase = phase_v.as_int32().unwrap_or(0);
        let [kind_v, arg] = slots(cx, req, 0)?;
        let kind = kind_v.as_int32().unwrap_or(REQ_NEXT);
        match kind {
            REQ_NEXT => {
                if phase == 2 {
                    settle_req_value(cx, req.into(), Local::undefined(), true)?;
                    continue;
                }
                front::put_slot(cx, istate.into(), IT_PHASE, Local::int32(1));
                let p = read_promisified(cx, ddata, dir_obj)?;
                return Ok(flow::wait(p, STEP_AFTER_READ));
            }
            REQ_RETURN => {
                if phase == 0 || phase == 2 {
                    front::put_slot(cx, istate.into(), IT_PHASE, Local::int32(2));
                    if arg.is_object() {
                        return Ok(flow::wait(arg, STEP_AFTER_RETURN_AWAIT_UNSTARTED));
                    }
                    settle_req_value(cx, req.into(), arg, true)?;
                    continue;
                }
                front::put_slot(cx, istate.into(), IT_PHASE, Local::int32(2));
                if arg.is_object() {
                    return Ok(flow::wait(arg, STEP_AFTER_RETURN_AWAIT_STARTED));
                }
                s.set(cx, DIF_ERR, arg);
                let p = close_promisified(cx, ddata, dir_obj)?;
                return Ok(flow::wait(p, STEP_AFTER_RETURN_CLOSE));
            }
            _ => {
                if phase == 0 || phase == 2 {
                    front::put_slot(cx, istate.into(), IT_PHASE, Local::int32(2));
                    reject_req(cx, req.into(), arg)?;
                    continue;
                }
                front::put_slot(cx, istate.into(), IT_PHASE, Local::int32(2));
                s.set(cx, DIF_ERR, arg);
                s.set(cx, DIF_HAS_ERR, Local::boolean(true));
                let p = close_promisified(cx, ddata, dir_obj)?;
                return Ok(flow::wait(p, STEP_AFTER_FAIL_CLOSE));
            }
        }
    }
}

impl Flow for DirIterFlow {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        let ddata = s.get(cx, DIF_DDATA);
        let Some(istate) = s.get(cx, DIF_ISTATE).as_array() else {
            return Ok(flow::done(Local::undefined()));
        };
        match at {
            0 => start_next_iter_req(cx, s, ddata, istate),
            STEP_AFTER_READ => {
                let req = s.get(cx, DIF_REQ);
                let [dir_obj] = slots(cx, istate, IT_DIR)?;
                match got {
                    Got::Fulfilled(entry) => {
                        if entry.is_null() {
                            front::put_slot(cx, istate.into(), IT_PHASE, Local::int32(2));
                            let p = close_promisified(cx, ddata, dir_obj)?;
                            return Ok(flow::wait(p, STEP_AFTER_EOF_CLOSE));
                        }
                        settle_req_value(cx, req, entry, false)?;
                        start_next_iter_req(cx, s, ddata, istate)
                    }
                    Got::Rejected(err) => {
                        front::put_slot(cx, istate.into(), IT_PHASE, Local::int32(2));
                        s.set(cx, DIF_ERR, err);
                        s.set(cx, DIF_HAS_ERR, Local::boolean(true));
                        let p = close_promisified(cx, ddata, dir_obj)?;
                        Ok(flow::wait(p, STEP_AFTER_FAIL_CLOSE))
                    }
                }
            }
            STEP_AFTER_EOF_CLOSE => {
                let req = s.get(cx, DIF_REQ);
                match got {
                    Got::Fulfilled(_) => settle_req_value(cx, req, Local::undefined(), true)?,
                    Got::Rejected(err) => reject_req(cx, req, err)?,
                }
                start_next_iter_req(cx, s, ddata, istate)
            }
            STEP_AFTER_RETURN_AWAIT_UNSTARTED => {
                let req = s.get(cx, DIF_REQ);
                match got {
                    Got::Fulfilled(val) => settle_req_value(cx, req, val, true)?,
                    Got::Rejected(err) => reject_req(cx, req, err)?,
                }
                start_next_iter_req(cx, s, ddata, istate)
            }
            STEP_AFTER_RETURN_AWAIT_STARTED => {
                let [dir_obj] = slots(cx, istate, IT_DIR)?;
                match got {
                    Got::Fulfilled(val) => {
                        s.set(cx, DIF_ERR, val);
                        let p = close_promisified(cx, ddata, dir_obj)?;
                        Ok(flow::wait(p, STEP_AFTER_RETURN_CLOSE))
                    }
                    Got::Rejected(err) => {
                        s.set(cx, DIF_ERR, err);
                        s.set(cx, DIF_HAS_ERR, Local::boolean(true));
                        let p = close_promisified(cx, ddata, dir_obj)?;
                        Ok(flow::wait(p, STEP_AFTER_FAIL_CLOSE))
                    }
                }
            }
            STEP_AFTER_RETURN_CLOSE => {
                let req = s.get(cx, DIF_REQ);
                let val = s.get(cx, DIF_ERR);
                match got {
                    Got::Fulfilled(_) => settle_req_value(cx, req, val, true)?,
                    Got::Rejected(err) => reject_req(cx, req, err)?,
                }
                start_next_iter_req(cx, s, ddata, istate)
            }
            STEP_AFTER_FAIL_CLOSE => {
                let req = s.get(cx, DIF_REQ);
                let err = match got {
                    Got::Rejected(close_err) => close_err,
                    Got::Fulfilled(_) => s.get(cx, DIF_ERR),
                };
                reject_req(cx, req, err)?;
                start_next_iter_req(cx, s, ddata, istate)
            }
            _ => Ok(flow::done(Local::undefined())),
        }
    }
}

// ---- `fs.opendirSync`, `fs.opendir`, `fs.promises.opendir` ---------------------------------------

fn exact_path_js<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    raw_arg: Local<'s>,
    os: &OsStr,
) -> JsResult<Local<'s>> {
    if raw_arg.is_string() {
        return Ok(raw_arg);
    }
    parts::exact(cx, front_rec, os)
}

fn fs_opendir_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ddata = cx.closure_data(args.callee());
    let front_rec = front_of(cx, ddata)?;
    let path_arg = args.get(0);
    let given = checks::given_path(cx, front_rec, path_arg, "path")?;
    let opts_v = validate_opendir_opts(cx, ddata, front_rec, args.get(1))?;
    let fs_path = given.at_call(cx)?;
    let path_js = exact_path_js(cx, front_rec, path_arg, fs_path.given())?;
    let id = open_dir_os(cx, &fs_path, false)?;
    match parse_dir_ctor_opts(cx, ddata, front_rec, Local::int32(id), true, opts_v).and_then(
        |opts| {
            build_dir_instance(
                cx,
                ddata,
                Local::int32(id),
                true,
                path_js,
                opts,
                Local::undefined(),
            )
        },
    ) {
        Ok(dir) => Ok(dir.into()),
        Err(t) => {
            let _ = close_dir_id(cx, id);
            Err(t)
        }
    }
}

fn fs_opendir<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ddata = cx.closure_data(args.callee());
    let front_rec = front_of(cx, ddata)?;
    let path_arg = args.get(0);
    let opt_arg = args.get(1);
    let (opts_arg, cb) = if opt_arg.is_callable() {
        (Local::undefined(), opt_arg)
    } else {
        (opt_arg, args.get(2))
    };
    checks::function(cx, front_rec, cb, "callback")?;
    let given = checks::given_path(cx, front_rec, path_arg, "path")?;
    let opts_v = validate_opendir_opts(cx, ddata, front_rec, opts_arg)?;
    let raw_os = given.name(cx)?;
    let path_js = exact_path_js(cx, front_rec, path_arg, &raw_os)?;
    let ap = AsyncPath::capture(cx, raw_os)?;
    let op = PendingOp::OpenDir(Box::new(OpenDirOp {
        mode: Mode::Callback,
        path: ap,
    }));
    promises::schedule_op_extra(
        cx,
        front_rec,
        cb,
        Local::undefined(),
        Local::undefined(),
        &[ddata, path_js, opts_v],
        op,
    )?;
    Ok(Local::undefined())
}

fn promises_opendir<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let ddata = cx.closure_data(args.callee());
    let front_rec = front_of(cx, ddata)?;
    let promise = promises::new_promise(cx);
    let started = (|| -> JsResult<()> {
        let path_arg = args.get(0);
        let given = checks::given_path(cx, front_rec, path_arg, "path")?;
        let opts_v = validate_opendir_opts(cx, ddata, front_rec, args.get(1))?;
        let raw_os = given.name(cx)?;
        let path_js = exact_path_js(cx, front_rec, path_arg, &raw_os)?;
        let ap = AsyncPath::capture(cx, raw_os)?;
        let op = PendingOp::OpenDir(Box::new(OpenDirOp {
            mode: Mode::Promise,
            path: ap,
        }));
        promises::schedule_op_extra(
            cx,
            front_rec,
            promise.into(),
            args.callee().into(),
            this,
            &[ddata, path_js, opts_v],
            op,
        )
    })();
    match started {
        Ok(()) => Ok(promise.into()),
        Err(t) => promises::reject_thrown(cx, promise, t),
    }
}

// ---- `PendingOp` step handlers (called from `promises::step_op`) ---------------------------------

pub(super) struct OpenDirOp {
    pub(super) mode: Mode,
    path: AsyncPath,
}

pub(super) struct DirReadOp {
    id: Option<i32>,
    count: usize,
}

pub(super) struct DirCloseOp {
    pub(super) mode: Mode,
    id: Option<i32>,
}

#[inline(never)]
pub(super) fn step_open_dir<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    op: OpenDirOp,
) -> JsResult<StepOutcome<'s>> {
    let [ddata, path_js, opts_v] = slots(cx, sc.state, promises::S_EXTRA0)?;
    let id = promises::with_async_folder(cx, &op.path, |cx| {
        let fs_path = op.path.resolve(cx)?;
        open_dir_os(cx, &fs_path, true)
    })?;
    let dir = match parse_dir_ctor_opts(cx, ddata, sc.record, Local::int32(id), true, opts_v)
        .and_then(|opts| {
            build_dir_instance(
                cx,
                ddata,
                Local::int32(id),
                true,
                path_js,
                opts,
                Local::undefined(),
            )
        }) {
        Ok(dir) => dir,
        Err(t) => {
            let _ = close_dir_id(cx, id);
            if op.mode == Mode::Callback {
                let err = cx.catch_exception(t)?;
                return Ok(StepOutcome::Uncaught(err));
            }
            return Err(t);
        }
    };
    sc.finish(op.mode, false, dir.into())
}

#[inline(never)]
pub(super) fn step_dir_read<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    op: DirReadOp,
) -> JsResult<StepOutcome<'s>> {
    let [ddata, this, state_v, handle] = slots(cx, sc.state, promises::S_EXTRA0)?;
    let [cb] = slots(cx, sc.state, promises::S_TARGET)?;
    let Some(state) = state_v.as_array() else {
        return Ok(StepOutcome::Pending);
    };

    // Perform the OS/custom handle read first, BEFORE scheduling queue drain and callback.
    enum ReadRes<'s> {
        Native(Option<Vec<Entry>>),
        Custom(Local<'s>),
        Err(Local<'s>),
    }
    let res = match op.id {
        Some(id) => match read_dir_entries(cx, id, op.count) {
            Ok(v) => ReadRes::Native(v),
            Err(t) => ReadRes::Err(cx.catch_exception(t)?),
        },
        None => {
            let [encoding, bs_v] = slots(cx, state_v, ST_ENCODING)?;
            let call_r = (|| -> JsResult<Local<'s>> {
                let read_fn = cx.get_v(handle, "read")?;
                cx.call(read_fn, handle, &[encoding, bs_v])
            })();
            match call_r {
                Ok(v) => ReadRes::Custom(v),
                Err(t) => ReadRes::Err(cx.catch_exception(t)?),
            }
        }
    };

    // Drain queued operations on nextTick (matching `fs_dir.js:167-171`).
    let drain_data = cx.new_record(&[ddata, this, state_v]);
    let drain_fn = cx.new_builtin_closure(drain_op_queue, "", 0, drain_data);
    promises::push_next_tick(cx, sc.record, drain_fn.into(), &[])?;

    let [path] = slots(cx, state_v, ST_PATH)?;
    let call_cb = |cx: &mut Cx<'s>, argv: &[Local<'s>]| -> JsResult<StepOutcome<'s>> {
        match cx.call(cb, Local::undefined(), argv) {
            Ok(_) => Ok(StepOutcome::Pending),
            Err(t) => Ok(StepOutcome::Uncaught(cx.catch_exception(t)?)),
        }
    };
    match res {
        ReadRes::Err(err) => call_cb(cx, &[err]),
        ReadRes::Native(None) => call_cb(cx, &[Local::null(), Local::null()]),
        ReadRes::Native(Some(entries)) => {
            let step_r = deliver_entries(cx, ddata, sc.record, this, state, path, &entries)
                .and_then(|()| next_entry(cx, ddata, sc.record, this, state));
            match step_r {
                Ok(dirent) => call_cb(cx, &[Local::null(), dirent]),
                Err(t) => {
                    let err = cx.catch_exception(t)?;
                    call_cb(cx, &[err])
                }
            }
        }
        ReadRes::Custom(val) => {
            if val.is_null() {
                call_cb(cx, &[Local::null(), Local::null()])
            } else {
                let step_r = (|| -> JsResult<Local<'s>> {
                    let prr = cx.get_v(this, "processReadResult")?;
                    cx.call(prr, this, &[path, val])?;
                    next_entry(cx, ddata, sc.record, this, state)
                })();
                match step_r {
                    Ok(dirent) => call_cb(cx, &[Local::null(), dirent]),
                    Err(t) => {
                        let err = cx.catch_exception(t)?;
                        call_cb(cx, &[err])
                    }
                }
            }
        }
    }
}

fn drain_op_queue<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [ddata, this, state_v] = slots(cx, data, 0)?;
    let [queue_v] = slots(cx, state_v, ST_OP_QUEUE)?;
    front::put_slot(cx, state_v, ST_OP_QUEUE, Local::null());
    let Some(q) = queue_v.as_array() else {
        return Ok(Local::undefined());
    };
    let len = cx.array_length(q).unwrap_or(0);
    for i in 0..len {
        cx.poll_interrupt()?;
        let item = cx.dense_element(q, i).unwrap_or(Local::undefined());
        let [kind_v, cb] = slots(cx, item, 0)?;
        match kind_v.as_int32().unwrap_or(0) {
            OP_READ_SYNC => {
                read_impl(cx, ddata, this, true, cb)?;
            }
            OP_READ_ASYNC => {
                read_impl(cx, ddata, this, false, cb)?;
            }
            _ => {
                if let Some(custom) = method_untouched(cx, ddata, this, D_FN_CLOSE, D_KEY_CLOSE)? {
                    cx.call(custom, this, &[cb])?;
                } else {
                    close_impl_with_cb(cx, ddata, this, cb)?;
                }
            }
        }
    }
    Ok(Local::undefined())
}

#[inline(never)]
pub(super) fn step_dir_close<'s>(
    cx: &mut Cx<'s>,
    sc: StepCtx<'s>,
    op: DirCloseOp,
) -> JsResult<StepOutcome<'s>> {
    match op.id {
        Some(id) => close_dir_id(cx, id)?,
        None => {
            let [handle] = slots(cx, sc.state, promises::S_EXTRA0)?;
            close_handle(cx, handle, false)?;
        }
    }
    sc.finish(op.mode, false, Local::undefined())
}
