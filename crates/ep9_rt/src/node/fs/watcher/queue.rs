//! `fs.promises.watch`: the steps of node's async generator `watch` that are not its loop. The loop is
//! `node/lib/fs_watch.ts`.
//!
//! ```text
//!  open(filename, options) ─► node's checks ─► the watcher ─► a record: the events that wait, the promise of wait()
//!  an event ─► push ─► the list ─► the promise                (above maxQueue: a warning, or the error of the overflow)
//!  wait()   ─► a promise: an event came, or the signal did
//!  take()   ─► the first event; undefined: none; an error is thrown
//!  end()    ─► the watcher closes
//! ```

use ep9_vm::{Args, Cx, HostTable, IntrinsicId, JsObject, JsResult, Local};

use super::super::super::errors::{self, Code};
use super::super::super::run_lib_ts;
use super::{
    FRONT, GENERATOR, checks, data_of, end, front, ignore_matcher, off_abort, on_abort, slots,
    start_error, valid_path, watch_error,
};

const WATCH_TS: &str = include_str!("../../lib/fs_watch.ts");
const FILE: &str = "node:internal/fs/watchers";

/// The id of the watcher; undefined: it is closed.
const Q_ID: u64 = 0;
/// An Array of `{ eventType, filename }` and errors; the place of its first item.
const Q_LIST: u64 = 1;
const Q_FIRST: u64 = 2;
/// The `resolve` of the promise that waits.
const Q_RESOLVE: u64 = 3;
const Q_MAX: u64 = 4;
/// `overflow` is `error`.
const Q_STRICT: u64 = 5;
const Q_MATCHER: u64 = 6;
const Q_SIGNAL: u64 = 7;
const Q_ON_ABORT: u64 = 8;
const Q_SLOTS: usize = 9;

fn host_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("open", 2, open).enumerable();
    t.method("wait", 1, wait).enumerable();
    t.method("take", 1, take).enumerable();
    t.method("end", 1, close).enumerable();
    t.method("aborted", 2, aborted).enumerable();
    t.method("tree", 2, tree).enumerable();
}

/// `fs.promises.watch(filename, options)`: calls the generator, which does nothing before its first `next()`.
pub(in super::super) fn promises_watch<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let front_rec = cx.closure_data(args.callee());
    let data = data_of(cx, front_rec)?;
    let [mut generator] = slots(cx, data, GENERATOR)?;
    if generator.is_undefined() {
        let host = cx.new_object();
        cx.define_host_members(host, host_table, data)?;
        let make = run_lib_ts(cx, FILE, WATCH_TS)?;
        generator = cx.call(make, Local::undefined(), &[host.into()])?;
        front::put_slot(cx, data, GENERATOR, generator);
    }
    cx.call(generator, Local::undefined(), &[args.get(0), args.get(1)])
}

/// `tree(filename, options)`: the watcher of a whole tree on Linux; undefined: the other form. (node's `_watch`, which
/// macOS and Windows do not have.)
fn tree<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    #[cfg(target_os = "linux")]
    if !args.get(1).is_undefined() {
        let data = cx.closure_data(args.callee());
        let [front_rec] = slots(cx, data, FRONT)?;
        let options = checks::object(cx, front_rec, args.get(1), "options")?;
        // (3 reads, as node has them)
        if !cx.get(options, "recursive")?.is_undefined_or_null() {
            let recursive = cx.get(options, "recursive")?;
            checks::boolean(cx, front_rec, recursive, "options.recursive")?;
            let recursive = cx.get(options, "recursive")?;
            if cx.to_boolean(recursive) {
                return super::tree::start_new(cx, data, options.into(), args.get(0));
            }
        }
    }
    let _ = (cx, args);
    Ok(Local::undefined())
}

fn open<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [front_rec] = slots(cx, data, FRONT)?;
    let (_, name) = valid_path(cx, front_rec, args.get(0), "path")?;
    let options = match args.get(1) {
        v if v.is_undefined() => cx.new_object_with_proto(Local::null()),
        v => checks::object(cx, front_rec, v, "options")?,
    };
    const NAMES: [&str; 7] = [
        "persistent",
        "recursive",
        "encoding",
        "maxQueue",
        "overflow",
        "signal",
        "ignore",
    ];
    let mut values = [Local::undefined(); NAMES.len()];
    for (name, v) in NAMES.iter().zip(&mut values) {
        *v = cx.get(options, *name)?;
    }
    let [
        persistent,
        recursive,
        encoding,
        max,
        overflow,
        signal,
        ignore,
    ] = values;
    let mut boolean = |v: Local<'s>, name: &str, default: bool| match v.is_undefined() {
        true => Ok(default),
        false => checks::boolean(cx, front_rec, v, name),
    };
    let persistent = boolean(persistent, "options.persistent", true)?;
    let recursive = boolean(recursive, "options.recursive", false)?;
    let max = match max.is_undefined() {
        true => 2048,
        false => {
            let safe = checks::MAX_SAFE;
            checks::integer(cx, front_rec, max, "options.maxQueue", -safe, safe)?
        }
    };
    let strict = checks::is_text(cx, overflow, "error")?;
    if !strict && !overflow.is_undefined() && !checks::is_text(cx, overflow, "ignore")? {
        let why = "must be one of: 'ignore', 'error'";
        let name = "options.overflow";
        return Err(checks::invalid_arg_value(
            cx, front_rec, name, overflow, why,
        ));
    }
    checks::abort_signal_opt(cx, front_rec, signal)?;
    let matcher = ignore_matcher(cx, data, ignore)?;
    if cx.to_boolean(encoding) && !is_encoding(cx, encoding)? {
        let why = "is invalid encoding";
        return Err(checks::invalid_arg_value(
            cx, front_rec, "encoding", encoding, why,
        ));
    }
    checks::throw_if_aborted(cx, front_rec, signal)?;

    let list = cx.new_array();
    let waits = cx.new_record(&[Local::undefined(); Q_SLOTS]);
    let state: Local<'s> = waits.into();
    front::put_slot(cx, state, Q_LIST, list);
    front::put_slot(cx, state, Q_FIRST, Local::int32(0));
    front::put_slot(cx, state, Q_MAX, Local::number(max as f64));
    front::put_slot(cx, state, Q_STRICT, Local::boolean(strict));
    front::put_slot(cx, state, Q_MATCHER, matcher);
    front::put_slot(cx, state, Q_SIGNAL, signal);
    if cx.to_boolean(signal) {
        let f = cx.new_builtin_closure(on_cancel, "oncancel", 0, waits);
        front::put_slot(cx, state, Q_ON_ABORT, f);
        on_abort(cx, front_rec, signal, f.into(), true)?;
    }
    let root = cx.new_record(&[Local::undefined(), encoding, data, state]);
    let error = match super::begin(cx, root, state, name, persistent, recursive) {
        Ok(Ok(id)) => {
            front::put_slot(cx, state, Q_ID, Local::number(id.into()));
            return Ok(state);
        }
        Ok(Err(uv)) => {
            let e = start_error(cx, uv, args.get(0))?;
            cx.throw(e)
        }
        Err(t) => t,
    };
    shut(cx, state)?;
    Err(error)
}

/// `Buffer.isEncoding(v)`
fn is_encoding<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
    Ok(checks::is_text(cx, v, "utf8")? || super::super::super::buffer::name_enc(cx, v)?.is_some())
}

/// The watcher closes, and the signal is forgotten (the `finally` of node's generator).
fn shut<'s>(cx: &mut Cx<'s>, state: Local<'s>) -> JsResult<()> {
    stop(cx, state)?;
    let [signal, f] = slots(cx, state, Q_SIGNAL)?;
    if !signal.is_undefined_or_null() {
        off_abort(cx, signal, f)?;
    }
    Ok(())
}

/// `handle.close()`
fn stop<'s>(cx: &mut Cx<'s>, state: Local<'s>) -> JsResult<()> {
    let [id] = slots(cx, state, Q_ID)?;
    if let Some(id) = id.as_number() {
        front::put_slot(cx, state, Q_ID, Local::undefined());
        end(cx, id as u32)?;
    }
    Ok(())
}

/// `resolve()`
fn wake<'s>(cx: &mut Cx<'s>, state: Local<'s>) -> JsResult<()> {
    let [resolve] = slots(cx, state, Q_RESOLVE)?;
    if resolve.is_callable() {
        front::put_slot(cx, state, Q_RESOLVE, Local::undefined());
        cx.call(resolve, Local::undefined(), &[])?;
    }
    Ok(())
}

fn on_cancel<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = cx.closure_data(args.callee());
    stop(cx, state)?;
    wake(cx, state)?;
    Ok(Local::undefined())
}

/// The list, and how many of its items wait.
fn list_of<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s>,
) -> JsResult<Option<(Local<'s, JsObject>, u64, u64)>> {
    let [list, first] = slots(cx, state, Q_LIST)?;
    let Some(list) = list.as_object() else {
        return Ok(None);
    };
    let first = first.as_number().unwrap_or(0.0) as u64;
    let length = cx.get(list, "length")?.as_number().unwrap_or(0.0) as u64;
    Ok(Some((list, first, length)))
}

/// One event (node's `handle.onchange`).
pub(super) fn push<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s>,
    state: Local<'s>,
    status: i32,
    [kind, name]: [Local<'s>; 2],
) -> JsResult<()> {
    let Some((list, first, length)) = list_of(cx, state)? else {
        return Ok(());
    };
    if status < 0 {
        let e = watch_error(cx, status, None, name)?;
        stop(cx, state)?;
        cx.create_data_property_index_or_throw(list, length, e)?;
        return wake(cx, state);
    }
    let [max, strict, matcher] = slots(cx, state, Q_MAX)?;
    if !name.is_null() && !matcher.is_null() {
        let hit = cx.call(matcher, Local::undefined(), &[name])?;
        if cx.to_boolean(hit) {
            return Ok(());
        }
    }
    let max = max.as_number().unwrap_or(0.0);
    if ((length - first) as f64) < max {
        let event = cx.new_object_with_proto(Local::null());
        cx.create_data_property_or_throw(event, "eventType", kind)?;
        cx.create_data_property_or_throw(event, "filename", name)?;
        cx.create_data_property_index_or_throw(list, length, event)?;
        return wake(cx, state);
    }
    if strict.as_bool() == Some(true) {
        let t = errors::throw_with(cx, Code::FsWatchQueueOverflow, &[&format!("{max}")]);
        let e = cx.catch_exception(t)?;
        let list = cx.new_record(&[e]);
        front::put_slot(cx, state, Q_LIST, list);
        front::put_slot(cx, state, Q_FIRST, Local::int32(0));
        return wake(cx, state);
    }
    let [front_rec] = slots(cx, data, FRONT)?;
    checks::emit_warning(cx, front_rec, "fs.watch maxQueue exceeded", None, None)
}

fn wait<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = args.get(0);
    let class: Local<'s, JsObject> = cx.intrinsic(IntrinsicId::Promise);
    let made = cx.new_promise_capability(class)?;
    front::put_slot(cx, state, Q_RESOLVE, made.resolve);
    if list_of(cx, state)?.is_some_and(|(_, first, length)| first < length) {
        wake(cx, state)?;
    }
    Ok(made.promise.into())
}

fn take<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = args.get(0);
    let Some((list, first, length)) = list_of(cx, state)? else {
        return Ok(Local::undefined());
    };
    if first == length {
        if length > 0 {
            let list = cx.new_array();
            front::put_slot(cx, state, Q_LIST, list);
            front::put_slot(cx, state, Q_FIRST, Local::int32(0));
        }
        return Ok(Local::undefined());
    }
    let item = cx.get_index(list, first)?;
    cx.set_dense_item(list, first, Local::undefined());
    front::put_slot(cx, state, Q_FIRST, Local::number((first + 1) as f64));
    if cx.is_error(item) {
        return Err(cx.throw(item));
    }
    Ok(item)
}

fn close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    shut(cx, args.get(0))?;
    Ok(Local::undefined())
}

/// `aborted(state, throws)`: `signal?.aborted`; with `throws` its AbortError.
fn aborted<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [front_rec] = slots(cx, data, FRONT)?;
    let [signal] = slots(cx, args.get(0), Q_SIGNAL)?;
    if signal.is_undefined_or_null() {
        return Ok(Local::boolean(false));
    }
    if args.get(1).as_bool() == Some(true) {
        checks::throw_if_aborted(cx, front_rec, signal)?;
    }
    let is = cx.get_v(signal, "aborted")?;
    Ok(Local::boolean(cx.to_boolean(is)))
}
