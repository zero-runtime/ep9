//! `fs.watch`, `fs.promises.watch` and `FSWatcher` (ported from Node.js v24.22.1 `lib/fs.js`,
//! `lib/internal/fs/watchers.js` and `src/fs_event_wrap.cc`; MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  fs.watch(path, options, listener) ─► new FSWatcher ─► _handle = new FSEvent
//!     Linux with `recursive`         ─► watcher/tree.rs: another FSWatcher, one for a whole tree
//!     macOS, Windows                 ─► the system watches the tree itself
//!  FSEvent.start(path, ..)           ─► crate::watch (Shared::watches): the system
//!  an event ─► watched() ─► _handle.onchange(status, type, name) ─► ignore? ─► emit('change', type, name)
//!  fs.promises.watch(path, options)  ─► node/lib/fs_watch.ts, an async generator ─► watcher/queue.rs
//! ```
//!
//! `ignore`: a text is a pattern of minimatch (`glob.rs`), else a RegExp or a function.

use std::ffi::OsString;

use ep9_vm::{
    Args, Cx, HostKey, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, ObjectClass,
    PropAttrs,
};

use super::super::assert::primordial_method;
use super::super::async_hooks::scope::{self, Held};
use super::super::errors::{self, Code, Text};
use super::super::{event_target, get, shared};
use super::checks::{self, Name, Names, Options};
use super::error::{Uv, uv, uv_of};
use super::{FsPath, front, glob, more, promises};
use crate::watch::Event;
use crate::web::slots;

mod queue;
#[cfg(target_os = "linux")]
mod tree;

pub(super) use self::queue::promises_watch;
#[cfg(target_os = "linux")]
pub(crate) use self::tree::Trees;

const FILE: &str = "node:internal/fs/watchers";
/// node's text for ENOSPC, which says the wrong thing here.
const NO_ROOM: &str = "System limit for number of file watchers reached";

// ---- the record of this file ---------------------------------------------------------------------

/// The record of `front.rs`.
const FRONT: u64 = 0;
/// The class `FSWatcher`.
const CLASS: u64 = 1;
/// The symbol `kFSWatchStart`.
const START: u64 = 2;
/// The class `FSEvent`, its prototype and the name of its private field.
const EVENT: u64 = 3;
const EVENT_PROTO: u64 = 4;
const EVENT_KEY: u64 = 5;
/// The class `EventEmitter`.
const EMITTER: u64 = 6;
/// `emitCloseNT`.
const CLOSE_NT: u64 = 7;
/// `RegExp.prototype.exec` as it was at the start.
const EXEC: u64 = 8;
/// The class of `tree.rs`, and the name of its private field.
#[cfg(target_os = "linux")]
const TREE: u64 = 9;
#[cfg(target_os = "linux")]
const TREE_KEY: u64 = 10;
/// The async generator of `lib/fs_watch.ts`.
const GENERATOR: u64 = 11;
const SLOTS: usize = 12;

/// The private field of an `FSEvent`: the id of its watcher ([`crate::watch::Watches`]); undefined before the start
/// and after the end.
const E_ID: u64 = 0;
/// `owner`: the FSWatcher.
const E_OWNER: u64 = 1;
const E_SLOTS: usize = 2;

// The root of a watcher, which `watched` reads: `[FSEvent, encoding, the record of this file, undefined]`, or
// `[undefined, encoding, the record of this file, the record of queue.rs]`; that of a tree: tree.rs.

fn watcher_table(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("FSWatcher", 0, fs_watcher);
    t.method(HostKey::Item(START as u32), 5, start)
        .attrs(PropAttrs::ALL)
        .named("")
        .constructs();
    // (an arrow function, which does nothing)
    t.method("start", 0, nothing)
        .attrs(PropAttrs::ALL)
        .named("");
    for (name, f) in [
        ("close", close as ep9_vm::HostFn),
        ("ref", set_ref::<true>),
        ("unref", set_ref::<false>),
    ] {
        t.method(name, 0, f)
            .attrs(PropAttrs::ALL)
            .named("")
            .constructs();
    }
}

fn event_table(t: &mut HostTable) {
    t.file("node:internal/fs_event_wrap");
    t.function_class("FSEvent", 0, fs_event);
    t.method("start", 0, event_start);
    t.getter("initialized", event_initialized)
        .attrs(PropAttrs::NONE);
    t.method("close", 0, event_close);
    t.method("hasRef", 0, event_has_ref);
    t.method("ref", 0, event_ref::<true>);
    t.method("unref", 0, event_ref::<false>);
    t.method("getAsyncId", 0, event_async_id);
    t.accessor("owner", event_owner, event_set_owner);
}

/// The record of this file, made at the first use.
fn data_of<'s>(cx: &mut Cx<'s>, front_rec: Local<'s>) -> JsResult<Local<'s>> {
    let more_rec = more::more_of(cx, front_rec)?;
    let [made] = slots(cx, more_rec, more::FS_WATCH_DATA)?;
    if !made.is_undefined() {
        return Ok(made);
    }
    let k = checks::keep(cx, front_rec)?;
    let emitter = get(cx, k, "node:events")?;
    let data: Local<'s> = cx.new_record(&[Local::undefined(); SLOTS]).into();
    front::put_slot(cx, data, FRONT, front_rec);
    front::put_slot(cx, data, EMITTER, emitter);
    let text = cx.key("kFSWatchStart").value();
    let start = cx.new_symbol(text)?;
    front::put_slot(cx, data, START, start);
    let class = cx.new_host_class(watcher_table, data, emitter.as_function())?;
    front::put_slot(cx, data, CLASS, class);
    let event = cx.new_host_class(event_table, data, None)?;
    let proto = cx.get(event, "prototype")?;
    let key = cx.new_private_name("#watch");
    front::put_slot(cx, data, EVENT, event);
    front::put_slot(cx, data, EVENT_PROTO, proto);
    front::put_slot(cx, data, EVENT_KEY, key.value());
    let close_nt = cx.new_builtin_closure(emit_close, "emitCloseNT", 1, data);
    front::put_slot(cx, data, CLOSE_NT, close_nt);
    front::put_slot(cx, more_rec, more::FS_WATCH_DATA, data);
    Ok(data)
}

fn nothing<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

// ---- FSEvent -------------------------------------------------------------------------------------

fn new_event<'s>(cx: &mut Cx<'s>, data: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let [proto, key] = slots(cx, data, EVENT_PROTO)?;
    let state = cx.new_record(&[Local::undefined(); E_SLOTS]);
    match (proto.as_object(), cx.as_key(key)) {
        (Some(proto), Some(key)) => Ok(cx.new_private_object(proto, key, state)),
        _ => Err(cx.throw_type_error("ep9_rt: FSEvent has no prototype")),
    }
}

fn fs_event<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    if !nt.is_object() {
        return Err(
            cx.throw_type_error("Class constructor FSEvent cannot be invoked without 'new'")
        );
    }
    Ok(new_event(cx, data)?.into())
}

/// The private record of `handle`; `None`: it is no FSEvent.
fn event_state<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s>,
    handle: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    let [key] = slots(cx, data, EVENT_KEY)?;
    Ok(cx.as_key(key).and_then(|key| cx.private_get(handle, key)))
}

/// The id of the watcher of `handle`, which has started and is not closed.
fn event_id<'s>(cx: &mut Cx<'s>, data: Local<'s>, handle: Local<'s>) -> JsResult<Option<u32>> {
    let Some(state) = event_state(cx, data, handle)? else {
        return Err(cx.throw_type_error("Illegal invocation"));
    };
    let [id] = slots(cx, state, E_ID)?;
    Ok(id.as_number().map(|id| id as u32))
}

/// Starts the watch of `name` for `root`; the id, or the error of the system.
fn begin<'s>(
    cx: &mut Cx<'s>,
    root: Local<'s, JsArray>,
    resource: Local<'s>,
    name: OsString,
    persistent: bool,
    recursive: bool,
) -> JsResult<Result<u32, Uv>> {
    let path = FsPath::light(cx, name)?;
    let rt = shared(cx)?;
    let root = cx.new_global(root);
    let Some(id) = rt.watches.open(&rt.lp, root, persistent) else {
        cx.drop_global(root);
        return Ok(Err(uv("ECANCELED")));
    };
    let made = match rt.watches.add(&rt.lp, id, 0, &path.at, recursive) {
        Ok(()) => scope::hold(cx, Held::Handle(id), "FSEVENTWRAP", resource),
        Err(e) => {
            end(cx, id)?;
            return Ok(Err(uv_of(&e)));
        }
    };
    if let Err(t) = made {
        end(cx, id)?;
        return Err(t);
    }
    Ok(Ok(id))
}

/// Ends the watcher `id`.
fn end(cx: &mut Cx<'_>, id: u32) -> JsResult<()> {
    let rt = shared(cx)?;
    if let Some(root) = rt.watches.close(&rt.lp, id) {
        cx.drop_global(root);
    }
    scope::let_go(cx, Held::Handle(id));
    Ok(())
}

/// `handle.start(name, persistent, recursive, encoding)`.
fn begin_event<'s>(
    cx: &mut Cx<'s>,
    data: Local<'s>,
    handle: Local<'s>,
    name: OsString,
    [persistent, recursive, encoding]: [Local<'s>; 3],
) -> JsResult<Option<Uv>> {
    let root = cx.new_record(&[handle, encoding, data, Local::undefined()]);
    let (persistent, recursive) = (
        persistent.as_bool() == Some(true),
        recursive.as_bool() == Some(true),
    );
    match begin(cx, root, handle, name, persistent, recursive)? {
        Ok(id) => {
            if let Some(state) = event_state(cx, data, handle)? {
                front::put_slot(cx, state, E_ID, Local::number(id.into()));
            }
            Ok(None)
        }
        Err(uv) => Ok(Some(uv)),
    }
}

fn event_start<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    if event_id(cx, data, this)?.is_some() {
        return Ok(Local::int32(0));
    }
    let [front_rec] = slots(cx, data, FRONT)?;
    let name = checks::given_path(cx, front_rec, args.get(0), "path")?.name(cx)?;
    let options = [args.get(1), args.get(2), args.get(3)];
    let error = begin_event(cx, data, this, name, options)?;
    Ok(Local::int32(error.map_or(0, |uv| uv.1)))
}

fn event_initialized<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    Ok(Local::boolean(event_id(cx, data, this)?.is_some()))
}

fn event_close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    if let Some(id) = event_id(cx, data, this)? {
        if let Some(state) = event_state(cx, data, this)? {
            front::put_slot(cx, state, E_ID, Local::undefined());
        }
        end(cx, id)?;
    }
    Ok(Local::undefined())
}

fn event_has_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let has = match event_id(cx, data, this)? {
        Some(id) => shared(cx)?.watches.has_ref(id),
        None => false,
    };
    Ok(Local::boolean(has))
}

fn event_ref<'s, const ON: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    if let Some(id) = event_id(cx, data, this)? {
        let rt = shared(cx)?;
        rt.watches.set_ref(&rt.lp, id, ON);
    }
    Ok(Local::undefined())
}

/// (a number for the handle, as those of `node/net/handle.rs`: it is not that of `node:async_hooks`)
fn event_async_id<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let id = event_id(cx, data, this)?;
    Ok(Local::number(id.map_or(-1.0, |id| f64::from(id) + 2.0)))
}

fn event_owner<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let Some(state) = event_state(cx, data, this)? else {
        return Ok(Local::undefined());
    };
    let [owner] = slots(cx, state, E_OWNER)?;
    Ok(owner)
}

fn event_set_owner<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    if let Some(state) = event_state(cx, data, this)? {
        front::put_slot(cx, state, E_OWNER, args.get(0));
    }
    Ok(Local::undefined())
}

/// The object that `process._getActiveHandles()` shows for the root `root` of a watcher; `None`: it has none.
pub(crate) fn owner_of<'s>(cx: &mut Cx<'s>, root: Local<'s>) -> JsResult<Option<Local<'s>>> {
    let [handle, _, data] = slots(cx, root, 0)?;
    let state = match handle.is_object() {
        true => event_state(cx, data, handle)?,
        false => None,
    };
    let Some(state) = state else {
        return Ok(None);
    };
    let [owner] = slots(cx, state, E_OWNER)?;
    Ok(Some(match owner.is_undefined() {
        true => handle,
        false => owner,
    }))
}

// ---- the events ----------------------------------------------------------------------------------

/// One event of a watcher (`turn.rs`).
pub(crate) fn watched<'s>(cx: &mut Cx<'s>, _k: Local<'s, JsObject>, event: Event) -> JsResult<()> {
    let rt = shared(cx)?;
    let Some(root) = rt.watches.root(event.id).and_then(|g| cx.global_value(g)) else {
        return Ok(());
    };
    #[cfg(target_os = "linux")]
    if event.node != 0 {
        return tree::watched(cx, root, event);
    }
    let [handle, encoding, data, waits] = slots(cx, root, 0)?;
    let [front_rec] = slots(cx, data, FRONT)?;
    let (status, kind, name) = match event.what {
        Ok((kind, name)) => {
            let name = match name {
                Some(name) => Names::of(cx, encoding)?.value(cx, front_rec, &name)?,
                None => Local::null(),
            };
            (0, kind_text(cx, kind), name)
        }
        Err(e) => (uv_of(&e).1, cx.key("").value(), Local::null()),
    };
    if handle.is_undefined() {
        return queue::push(cx, data, waits, status, [kind, name]);
    }
    let on_change = cx.get_v(handle, "onchange")?;
    if on_change.is_callable() {
        cx.call(on_change, handle, &[Local::int32(status), kind, name])?;
    }
    Ok(())
}

fn kind_text<'s>(cx: &mut Cx<'s>, kind: ep9_os::watch::Kind) -> Local<'s> {
    let text = match kind {
        ep9_os::watch::Kind::Change => "change",
        ep9_os::watch::Kind::Rename => "rename",
    };
    cx.key(text).value()
}

fn emit<'s>(cx: &mut Cx<'s>, watcher: Local<'s>, event: &str, args: &[Local<'s>]) -> JsResult<()> {
    let emit = cx.get_v(watcher, "emit")?;
    let event = cx.key(event).value();
    match args {
        [a, b] => cx.call(emit, watcher, &[event, *a, *b])?,
        [a] => cx.call(emit, watcher, &[event, *a])?,
        _ => cx.call(emit, watcher, &[event])?,
    };
    Ok(())
}

/// The `UVException` of `watch` for `name`, a value of the program, which is its `filename` too.
fn watch_error<'s>(
    cx: &mut Cx<'s>,
    errno: i32,
    message: Option<&str>,
    name: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let path = match cx.to_boolean(name) {
        true => {
            let text = cx.to_string(name)?;
            Some(cx.to_rust_string(text)?)
        }
        false => None,
    };
    let e = errors::uv_exception_on(cx, errno, message, "watch", path.as_deref())?;
    cx.put(e, "filename", name)?;
    Ok(e)
}

/// [`watch_error`] of a start that failed.
fn start_error<'s>(cx: &mut Cx<'s>, uv: Uv, name: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    watch_error(cx, uv.1, (uv.0 == "ENOSPC").then_some(NO_ROOM), name)
}

// ---- FSWatcher -----------------------------------------------------------------------------------

fn fs_watcher<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let watcher = if nt.is_object() {
        cx.construct_super(args.callee(), &[], nt)?.into()
    } else {
        let [emitter] = slots(cx, data, EMITTER)?;
        cx.call(emitter, this, &[])?;
        this
    };
    let handle = new_event(cx, data)?;
    if let Some(state) = event_state(cx, data, handle.into())? {
        front::put_slot(cx, state, E_OWNER, watcher);
    }
    cx.put(watcher, "_handle", handle)?;
    cx.put(watcher, "_ignoreMatcher", Local::null())?;
    let parts = cx.new_record(&[data, watcher]);
    let on_change = cx.new_builtin_closure(on_change, "", 3, parts);
    cx.put(handle, "onchange", on_change)?;
    Ok(match nt.is_object() {
        true => watcher,
        false => Local::undefined(),
    })
}

/// `_handle.onchange = (status, eventType, filename) => ..`
fn on_change<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = cx.closure_data(args.callee());
    let [_, watcher] = slots(cx, parts, 0)?;
    let (kind, name) = (args.get(1), args.get(2));
    let status = cx.to_number(args.get(0))?;
    if status < 0.0 {
        let handle = cx.get_v(watcher, "_handle")?;
        if !handle.is_null() {
            // (not `watcher.close()`, which gives the event `close`)
            let close = cx.get_v(handle, "close")?;
            cx.call(close, handle, &[])?;
            cx.put(watcher, "_handle", Local::null())?;
        }
        let e = watch_error(cx, status as i32, None, name)?;
        emit(cx, watcher, "error", &[e.into()])?;
        return Ok(Local::undefined());
    }
    if !name.is_undefined_or_null() {
        let matcher = cx.get_v(watcher, "_ignoreMatcher")?;
        if !matcher.is_undefined_or_null() {
            let ignored = cx.call(matcher, watcher, &[name])?;
            if cx.to_boolean(ignored) {
                return Ok(Local::undefined());
            }
        }
    }
    emit(cx, watcher, "change", &[kind, name])?;
    Ok(Local::undefined())
}

/// node's `getValidatedPath(v, name)`: the value, and the path of the system.
fn valid_path<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    v: Local<'s>,
    name: &str,
) -> JsResult<(Local<'s>, OsString)> {
    let given = checks::given_path(cx, front_rec, v, name)?;
    let is_text = matches!(given, checks::Given::Text(_));
    let name = given.name(cx)?;
    let shown = match is_text && !v.is_string() {
        // (a URL)
        true => cx.new_string(&name.to_string_lossy())?.into(),
        false => v,
    };
    Ok((shown, name))
}

/// `assert(handle instanceof FSEvent, 'handle must be a FSEvent')`; true if it has started.
fn check_event<'s>(cx: &mut Cx<'s>, data: Local<'s>, handle: Local<'s>) -> JsResult<bool> {
    if event_state(cx, data, handle)?.is_none() {
        let mut text = Text::new();
        text.push(
            "handle must be a FSEvent\nThis is caused by either a bug in Node.js or incorrect usage of \
             Node.js internals.\nPlease open an issue with this stack trace at \
             https://github.com/nodejs/node/issues\n",
        );
        return Err(errors::throw(cx, Code::InternalAssertion, text));
    }
    Ok(event_id(cx, data, handle)?.is_some())
}

/// `watcher[kFSWatchStart](filename, persistent, recursive, encoding, ignore, throwIfNoEntry = true)`
fn start<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let handle = cx.get_v(this, "_handle")?;
    if handle.is_null() || check_event(cx, data, handle)? {
        return Ok(Local::undefined());
    }
    let [front_rec] = slots(cx, data, FRONT)?;
    let (shown, name) = valid_path(cx, front_rec, args.get(0), "filename")?;
    let matcher = ignore_matcher(cx, data, args.get(4))?;
    cx.put(this, "_ignoreMatcher", matcher)?;
    let options = [args.get(1), args.get(2), args.get(3)];
    if let Some(uv) = begin_event(cx, data, handle, name, options)? {
        let throws = args.get(5).is_undefined() || cx.to_boolean(args.get(5));
        if !throws && uv.0 == "ENOENT" {
            return Ok(Local::undefined());
        }
        let e = start_error(cx, uv, shown)?;
        return Err(cx.throw(e));
    }
    Ok(Local::undefined())
}

fn close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let handle = cx.get_v(this, "_handle")?;
    if handle.is_null() || !check_event(cx, data, handle)? {
        return Ok(Local::undefined());
    }
    let close = cx.get_v(handle, "close")?;
    cx.call(close, handle, &[])?;
    cx.put(this, "_handle", Local::null())?;
    let [front_rec] = slots(cx, data, FRONT)?;
    let [emit_close] = slots(cx, data, CLOSE_NT)?;
    promises::push_next_tick(cx, front_rec, emit_close, &[this])?;
    Ok(Local::undefined())
}

fn emit_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    emit(cx, args.get(0), "close", &[])?;
    Ok(Local::undefined())
}

fn set_ref<'s, const ON: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let handle = cx.get_v(this, "_handle")?;
    if cx.to_boolean(handle) {
        let f = cx.get_v(handle, if ON { "ref" } else { "unref" })?;
        cx.call(f, handle, &[])?;
    }
    Ok(this)
}

// ---- the option `ignore` -------------------------------------------------------------------------

/// `validateIgnoreOption`, then `createIgnoreMatcher(ignore)`: a function that says if a name is ignored, or null.
fn ignore_matcher<'s>(cx: &mut Cx<'s>, data: Local<'s>, ignore: Local<'s>) -> JsResult<Local<'s>> {
    if ignore.is_undefined_or_null() {
        return Ok(Local::null());
    }
    let [front_rec] = slots(cx, data, FRONT)?;
    let list = match ignore.as_object() {
        Some(list) if cx.is_array_or_throw(ignore)? => Some(list),
        _ => None,
    };
    let parts = cx.new_record(&[data]);
    let add = |cx: &mut Cx<'s>, v: Local<'s>, name: &str| -> JsResult<()> {
        if let Some(text) = v.as_string() {
            if cx.string_len(text) == 0 {
                let why = "must be a non-empty string";
                return Err(checks::invalid_arg_value(cx, front_rec, name, v, why));
            }
        } else if cx.object_class(v) != Some(ObjectClass::RegExp) && !v.is_callable() {
            let expected = ["string", "RegExp", "Function"];
            return Err(checks::invalid_arg_type(cx, front_rec, name, &expected, v));
        }
        // (a pattern of `glob.rs`: one with an error throws now)
        if let Some(text) = v.as_string() {
            let text = cx.to_rust_string(text)?;
            let k = checks::keep(cx, front_rec)?;
            glob::cached(cx, k, &text, glob::Rules::IGNORE)?;
        }
        let at = cx.get(parts, "length")?.as_number().unwrap_or(0.0) as u64;
        cx.create_data_property_index_or_throw(parts, at, v)
    };
    match list {
        Some(list) => {
            let mut i = 0;
            while i < checks::array_loop_len(cx, list)? {
                cx.poll_interrupt()?;
                let v = cx.get_index(list, i)?;
                add(cx, v, &format!("options.ignore[{i}]"))?;
                i += 1;
            }
        }
        None => add(cx, ignore, "options.ignore")?,
    }
    Ok(cx.new_builtin_closure(is_ignored, "", 1, parts).into())
}

fn is_ignored<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (parts, name) = (cx.closure_data(args.callee()), args.get(0));
    let [data] = slots(cx, parts, 0)?;
    let Some(list) = parts.as_array() else {
        return Ok(Local::boolean(false));
    };
    for i in 1.. {
        let Some(matcher) = cx.dense_element(list, i) else {
            break;
        };
        let hit = if let Some(pattern) = matcher.as_string() {
            let Some(name) = name.as_string() else {
                return Err(cx.throw_type_error("p.split is not a function"));
            };
            let (name, pattern) = (cx.to_rust_string(name)?, cx.to_rust_string(pattern)?);
            let [front_rec] = slots(cx, data, FRONT)?;
            let k = checks::keep(cx, front_rec)?;
            let (compiled, exps) = glob::cached(cx, k, &pattern, glob::Rules::IGNORE)?;
            glob::matches(cx, &compiled, exps, &name)?
        } else if matcher.is_callable() {
            let hit = cx.call(matcher, Local::undefined(), &[name])?;
            cx.to_boolean(hit)
        } else {
            let [mut exec] = slots(cx, data, EXEC)?;
            if exec.is_undefined() {
                exec = primordial_method(cx, IntrinsicId::RegExpPrototype, "exec", 1)?;
                front::put_slot(cx, data, EXEC, exec);
            }
            !cx.call(exec, matcher, &[name])?.is_null()
        };
        if hit {
            return Ok(Local::boolean(true));
        }
    }
    Ok(Local::boolean(false))
}

/// `matcher?.(name)`: the matcher of [`ignore_matcher`].
#[cfg(target_os = "linux")]
fn ignores<'s>(cx: &mut Cx<'s>, matcher: Local<'s>, name: &str) -> JsResult<bool> {
    if matcher.is_undefined_or_null() {
        return Ok(false);
    }
    let name = cx.new_string(name)?;
    let hit = cx.call(matcher, Local::undefined(), &[name.into()])?;
    Ok(cx.to_boolean(hit))
}

// ---- fs.watch ------------------------------------------------------------------------------------

/// `signal.addEventListener('abort', f, { __proto__: null, once, [kResistStopPropagation]: true })`
fn on_abort<'s>(
    cx: &mut Cx<'s>,
    front_rec: Local<'s>,
    signal: Local<'s>,
    f: Local<'s>,
    once: bool,
) -> JsResult<()> {
    let k = checks::keep(cx, front_rec)?;
    let events = get(cx, k, event_target::EVENT_TARGET)?;
    let resist = cx.get_v(events, "kResistStopPropagation")?;
    let resist = cx.to_property_key(resist)?;
    let options = cx.new_object_with_proto(Local::null());
    if once {
        cx.create_data_property_or_throw(options, "once", Local::boolean(true))?;
    }
    cx.create_data_property_or_throw(options, resist, Local::boolean(true))?;
    let add = cx.get_v(signal, "addEventListener")?;
    let abort = cx.key("abort").value();
    cx.call(add, signal, &[abort, f, options.into()])?;
    Ok(())
}

/// `signal.removeEventListener('abort', f)`
fn off_abort<'s>(cx: &mut Cx<'s>, signal: Local<'s>, f: Local<'s>) -> JsResult<()> {
    let remove = cx.get_v(signal, "removeEventListener")?;
    let abort = cx.key("abort").value();
    cx.call(remove, signal, &[abort, f])?;
    Ok(())
}

/// `fs.watch(filename, options, listener)`
pub(super) fn watch<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let front_rec = cx.closure_data(args.callee());
    let given = args.get(1);
    let listener = match given.is_callable() {
        true => given,
        false => args.get(2),
    };
    let options = match checks::options(cx, front_rec, given, Options::Empty)? {
        Options::Given(o) => checks::copy_object(cx, o.into())?,
        named => {
            let o = cx.new_object();
            let encoding = named.get(cx, front_rec, Name::Encoding)?;
            cx.create_data_property_or_throw(o, "encoding", encoding)?;
            o
        }
    };
    let mut or = |name: &str, default: bool| -> JsResult<Local<'s>> {
        let v = cx.get(options, name)?;
        Ok(match v.is_undefined() {
            true => Local::boolean(default),
            false => v,
        })
    };
    let persistent = or("persistent", true)?;
    let recursive = or("recursive", false)?;
    let throws = or("throwIfNoEntry", true)?;
    let data = data_of(cx, front_rec)?;
    let (path, _) = valid_path(cx, front_rec, args.get(0), "path")?;
    #[cfg(target_os = "linux")]
    let tree = match cx.to_boolean(recursive) {
        true => {
            for (name, v) in [("persistent", persistent), ("throwIfNoEntry", throws)] {
                cx.put(options, name, v)?;
            }
            Some(tree::start_new(cx, data, options.into(), path)?)
        }
        false => None,
    };
    #[cfg(not(target_os = "linux"))]
    let tree = None;
    let watcher: Local<'s> = match tree {
        Some(watcher) => watcher,
        None => {
            let [class, start] = slots(cx, data, CLASS)?;
            let watcher = cx.construct(class, &[], class)?;
            let start = cx.to_property_key(start)?;
            let start = cx.get(watcher, start)?;
            let encoding = cx.get(options, "encoding")?;
            let ignore = cx.get(options, "ignore")?;
            let args = [path, persistent, recursive, encoding, ignore, throws];
            cx.call(start, watcher, &args)?;
            watcher.into()
        }
    };
    if cx.to_boolean(listener) {
        let add = cx.get_v(watcher, "addListener")?;
        let change = cx.key("change").value();
        cx.call(add, watcher, &[change, listener])?;
    }
    let signal = cx.get(options, "signal")?;
    if cx.to_boolean(signal) {
        let parts = cx.new_record(&[watcher, signal, Local::undefined()]);
        let close = cx.new_builtin_closure(close_now, "", 0, parts);
        let aborted = cx.get_v(signal, "aborted")?;
        if cx.to_boolean(aborted) {
            promises::push_next_tick(cx, front_rec, close.into(), &[])?;
        } else {
            on_abort(cx, front_rec, signal, close.into(), false)?;
            front::put_slot(cx, parts.into(), 2, close);
            let forget = cx.new_builtin_closure(forget_signal, "", 0, parts);
            let once = cx.get_v(watcher, "once")?;
            let event = cx.key("close").value();
            cx.call(once, watcher, &[event, forget.into()])?;
        }
    }
    Ok(watcher)
}

/// `() => watcher.close()`
fn close_now<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = cx.closure_data(args.callee());
    let [watcher] = slots(cx, parts, 0)?;
    let close = cx.get_v(watcher, "close")?;
    cx.call(close, watcher, &[])
}

/// `() => signal.removeEventListener('abort', listener)`
fn forget_signal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = cx.closure_data(args.callee());
    let [_, signal, listener] = slots(cx, parts, 0)?;
    off_abort(cx, signal, listener)?;
    Ok(Local::undefined())
}
