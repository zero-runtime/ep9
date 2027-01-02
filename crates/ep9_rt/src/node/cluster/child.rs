//! `node:cluster` in a process that `cluster.fork` started: lib/internal/cluster/child.js.

use ep9_vm::{Args, Cx, HostFn, HostTable, JsObject, JsResult, Local, ObjectClass};

use super::super::buffer::check::old_kind;
use super::super::dgram::child as dgram;
use super::super::net::child as net;
use super::super::{get, timers};
use super::primary::assertion;
use super::{
    BoundHandle, C, It, UNIQUE_ID, call_m, copy_to, emit, function, is_true, listener, new_map, on,
    read, send, text, worker_table, write,
};
use crate::keep;

pub(super) const NAMES: &[&str] = &[
    "Worker",
    "_events",
    "_eventsCount",
    "_getServer",
    "_maxListeners",
    "_setupWorker",
    "isMaster",
    "isPrimary",
    "isWorker",
    "worker",
];

/// The longest time of a timer.
const TIMEOUT_MAX: f64 = 2_147_483_647.0;

old_kind! {
    setup_worker => setup_worker_steps;
    get_server => get_server_steps;
    worker_disconnect => worker_disconnect_steps;
    worker_destroy => worker_destroy_steps;
    shared_close => shared_close_steps;
}

fn class_table(t: &mut HostTable) {
    let more: [(&'static str, u32, HostFn); 2] = [
        ("disconnect", 0, worker_disconnect),
        ("destroy", 0, worker_destroy),
    ];
    worker_table(t, more);
}

fn table(t: &mut HostTable) {
    t.file("node:internal/cluster/child");
    function(t, "_setupWorker", 0, setup_worker);
    function(t, "_getServer", 3, get_server);
}

pub(super) fn make<'s>(cx: &mut Cx<'s>, c: C<'s>) -> JsResult<()> {
    let emitter = c.item(cx, It::Emitter);
    let class = cx.new_host_class(class_table, c.0, emitter.as_function())?;
    c.put(cx, It::Worker, class)?;
    let cluster = c.item(cx, It::Exports);
    let (no, yes) = (Local::boolean(false), Local::boolean(true));
    for (name, v) in [
        ("isWorker", yes),
        ("isMaster", no),
        ("isPrimary", no),
        ("worker", Local::null()),
    ] {
        write(cx, cluster, name, v)?;
    }
    write(cx, cluster, "Worker", class)?;
    let cluster = cx.to_object(cluster)?;
    cx.define_host_members(cluster, table, c.0)
}

/// `initializeClusterIPC()` at the start of a process.
pub(in crate::node) fn set_up_worker<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let process = get(cx, k, "node:process")?;
    let argv = read(cx, process, "argv")?;
    let env = read(cx, process, "env")?;
    let (argv, env) = (cx.to_object(argv)?, cx.to_object(env)?);
    let file = cx.get_index(argv, 1)?;
    let id = cx.get(env, UNIQUE_ID)?;
    if cx.to_boolean(file) && cx.to_boolean(id) {
        let cluster = get(cx, k, "node:cluster")?;
        call_m(cx, cluster, "_setupWorker", &[])?;
        // (no child of this process is a worker by chance)
        cx.delete(env, UNIQUE_ID)?;
    }
    Ok(())
}

/// `send(message, callback)`.
fn tell<'s>(
    cx: &mut Cx<'s>,
    c: C<'s>,
    message: Option<Local<'s>>,
    more: &[(&str, Local<'s>)],
    callback: Local<'s>,
) -> JsResult<()> {
    let process = c.item(cx, It::Process);
    send(cx, c, process, message, more, [Local::null(), callback])?;
    Ok(())
}

fn tell_act<'s>(cx: &mut Cx<'s>, c: C<'s>, act: &str, callback: Local<'s>) -> JsResult<()> {
    let act = text(cx, act)?;
    tell(cx, c, None, &[("act", act)], callback)
}

// ---- the worker ------------------------------------------------------------------------------------

fn setup_worker_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let c = C::of(cx, &args)?;
    let process = c.item(cx, It::Process);
    let env = read(cx, process, "env")?;
    let id = read(cx, env, UNIQUE_ID)?;
    let id = cx.to_number(id)?;
    let id = cx.to_int32(Local::number(id))?;
    let options = cx.new_object();
    let state = text(cx, "online")?;
    for (name, v) in [
        ("id", Local::int32(id)),
        ("process", process),
        ("state", state),
    ] {
        cx.create_data_property_or_throw(options, name, v)?;
    }
    let class = c.item(cx, It::Worker);
    let worker: Local<'s> = cx.construct(class, &[options.into()], class)?.into();
    let cluster = c.item(cx, It::Exports);
    write(cx, cluster, "worker", worker)?;
    let f = c.closure(cx, on_disconnect, "", 0, &[worker]);
    on(cx, process, "once", "disconnect", f)?;
    let f = listener(cx, c, worker, on_message);
    on(cx, process, "on", "internalMessage", f)?;
    tell_act(cx, c, "online", Local::undefined())?;
    Ok(Local::undefined())
}

fn exit<'s>(cx: &mut Cx<'s>, c: C<'s>) -> JsResult<()> {
    let process = c.item(cx, It::Process);
    call_m(cx, process, "exit", &[Local::int32(0)])?;
    Ok(())
}

fn on_disconnect<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, state) = C::bound(cx, &args)?;
    let worker = state.item(cx, 1);
    emit(cx, worker, "disconnect", &[])?;
    // (the primary has gone)
    if !is_true(cx, worker, "exitedAfterDisconnect")? {
        exit(cx, c)?;
    }
    Ok(Local::undefined())
}

fn on_message<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, _) = C::bound(cx, &args)?;
    let (message, handle) = (args.get(0), args.get(1));
    let act = read(cx, message, "act")?;
    let act = match act.as_string() {
        Some(s) => cx.to_rust_string(s)?,
        None => return Ok(Local::undefined()),
    };
    match act.as_str() {
        "newconn" => on_connection(cx, c, message, handle)?,
        "disconnect" => leave(cx, c, this, true)?,
        _ => {}
    }
    Ok(Local::undefined())
}

/// `_disconnect(primaryInitiated)`: all servers close, and then the channel.
fn leave<'s>(cx: &mut Cx<'s>, c: C<'s>, worker: Local<'s>, by_primary: bool) -> JsResult<()> {
    write(cx, worker, "exitedAfterDisconnect", Local::boolean(true))?;
    let count = cx.new_record(&[Local::int32(1)]);
    let by_primary = Local::boolean(by_primary);
    let done = c.closure(
        cx,
        one_closed,
        "checkWaitingCount",
        0,
        &[count.into(), by_primary],
    );
    let all = c.item(cx, It::Handles);
    let mut cursor = cx.collection_cursor(all, ObjectClass::Map)?;
    while let Some((_, handle)) = cx.collection_next(&mut cursor) {
        let n = BoundHandle(count).item(cx, 0).as_int32().unwrap_or(0);
        BoundHandle(count).put(cx, 0, Local::int32(n + 1))?;
        let owner = owner_of(cx, c, handle)?;
        let to = if cx.to_boolean(owner) { owner } else { handle };
        call_m(cx, to, "close", &[done])?;
    }
    cx.collection_clear(all, ObjectClass::Map)?;
    cx.call(done, Local::undefined(), &[])?;
    Ok(())
}

fn owner_of<'s>(cx: &mut Cx<'s>, c: C<'s>, handle: Local<'s>) -> JsResult<Local<'s>> {
    let k = c.object(cx, It::Keep)?;
    let owner = net::owner(cx, k, handle)?;
    match owner.is_undefined() {
        true => dgram::owner(cx, k, handle),
        false => Ok(owner),
    }
}

fn one_closed<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, state) = C::bound(cx, &args)?;
    let Some(count) = state.item(cx, 1).as_array() else {
        return Ok(Local::undefined());
    };
    let n = BoundHandle(count).item(cx, 0).as_int32().unwrap_or(0) - 1;
    BoundHandle(count).put(cx, 0, Local::int32(n))?;
    if n != 0 {
        return Ok(Local::undefined());
    }
    if state.item(cx, 2).as_bool() == Some(true) {
        let process = c.item(cx, It::Process);
        call_m(cx, process, "disconnect", &[])?;
    } else {
        // (the primary must know first that the worker wanted it)
        let f = c.closure(cx, disconnect_now, "", 0, &[]);
        tell_act(cx, c, "exitedAfterDisconnect", f)?;
    }
    Ok(Local::undefined())
}

fn disconnect_now<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, _) = C::bound(cx, &args)?;
    let process = c.item(cx, It::Process);
    call_m(cx, process, "disconnect", &[])
}

fn state_is<'s>(cx: &mut Cx<'s>, worker: Local<'s>, names: &[&str]) -> JsResult<bool> {
    let state = read(cx, worker, "state")?;
    Ok(state.is_string() && names.contains(&cx.to_rust_string(state)?.as_str()))
}

fn worker_disconnect_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let c = C::of(cx, &args)?;
    if !state_is(cx, this, &["disconnecting", "destroying"])? {
        let state = text(cx, "disconnecting")?;
        write(cx, this, "state", state)?;
        leave(cx, c, this, false)?;
    }
    Ok(this)
}

fn worker_destroy_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let c = C::of(cx, &args)?;
    if state_is(cx, this, &["destroying"])? {
        return Ok(Local::undefined());
    }
    write(cx, this, "exitedAfterDisconnect", Local::boolean(true))?;
    let connected = call_m(cx, this, "isConnected", &[])?;
    if !cx.to_boolean(connected) {
        exit(cx, c)?;
        return Ok(Local::undefined());
    }
    let state = text(cx, "destroying")?;
    write(cx, this, "state", state)?;
    let f = c.closure(cx, disconnect_now, "", 0, &[]);
    tell_act(cx, c, "exitedAfterDisconnect", f)?;
    let process = c.item(cx, It::Process);
    let f = c.closure(cx, exit_now, "", 0, &[]);
    on(cx, process, "once", "disconnect", f)?;
    Ok(Local::undefined())
}

fn exit_now<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, _) = C::bound(cx, &args)?;
    exit(cx, c)?;
    Ok(Local::undefined())
}

// ---- servers ---------------------------------------------------------------------------------------

// The places of the state of a question for a server.
const S_KEY: u64 = 1;
const S_INDEX: u64 = 2;
const S_CALLBACK: u64 = 3;
const S_SERVER: u64 = 4;
const S_MESSAGE: u64 = 5;

/// `cluster._getServer(server, options, callback)`.
fn get_server_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let c = C::of(cx, &args)?;
    let [server, options, callback] = [0, 1, 2].map(|i| args.get(i));
    let mut address = read(cx, options, "address")?;
    let port = read(cx, options, "port")?;
    let is_path = port.as_number().is_some_and(|p| p < 0.0) && address.is_string();
    if is_path && !cfg!(windows) {
        let k = c.object(cx, It::Keep)?;
        let path = get(cx, k, "node:path")?;
        address = call_m(cx, path, "resolve", &[address])?;
    }
    let mut words = Vec::new();
    for v in [address, port] {
        words.push(word(cx, v)?);
    }
    for name in ["addressType", "fd"] {
        let v = read(cx, options, name)?;
        words.push(word(cx, v)?);
    }
    let key = text(cx, &words.join(":"))?;
    let indexes = c.item(cx, It::Indexes);
    let set = match cx.collection_get(indexes, ObjectClass::Map, key)? {
        Some(set) => set,
        None => {
            let numbers = new_map(cx);
            let set = cx.new_record(&[Local::int32(0), numbers.into()]).into();
            cx.collection_set(indexes, ObjectClass::Map, key, set)?;
            set
        }
    };
    let Some(set) = set.as_array().map(BoundHandle) else {
        return Ok(Local::undefined());
    };
    let index = set.item(cx, 0);
    let next = index.as_number().unwrap_or(0.0) + 1.0;
    set.put(cx, 0, Local::number(next))?;
    let numbers = set.item(cx, 1);
    cx.collection_set(numbers, ObjectClass::Map, index, Local::boolean(true))?;

    let message = cx.new_object();
    let act = text(cx, "queryServer")?;
    for (name, v) in [("act", act), ("index", index), ("data", Local::null())] {
        cx.create_data_property_or_throw(message, name, v)?;
    }
    copy_to(cx, message, options)?;
    cx.put(message, "address", address)?;
    let f = read(cx, server, "_getServerData")?;
    if cx.to_boolean(f) {
        let data = cx.call(f, server, &[])?;
        cx.put(message, "data", data)?;
    }
    let state = [key, index, callback, server, message.into()];
    let f = c.closure(cx, on_server, "", 2, &state);
    tell(cx, c, Some(message.into()), &[], f)?;
    let f = c.closure(cx, on_listening, "", 0, &state);
    on(cx, server, "once", "listening", f)?;
    Ok(Local::undefined())
}

/// A part of `[..].join(':')`.
fn word<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    match v.is_undefined_or_null() {
        true => Ok(String::new()),
        false => cx.to_rust_string(v),
    }
}

fn on_listening<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, state) = C::bound(cx, &args)?;
    let (indexes, key) = (c.item(cx, It::Indexes), state.item(cx, S_KEY));
    // (a server that did not live long is closed already)
    if !cx.collection_has(indexes, ObjectClass::Map, key)? {
        return Ok(Local::undefined());
    }
    let cluster = c.item(cx, It::Exports);
    let worker = read(cx, cluster, "worker")?;
    let listening = text(cx, "listening")?;
    write(cx, worker, "state", listening)?;
    let server = state.item(cx, S_SERVER);
    let address = call_m(cx, server, "address", &[])?;
    let message = state.item(cx, S_MESSAGE);
    write(cx, message, "act", listening)?;
    if !address.is_undefined_or_null() {
        let port = read(cx, address, "port")?;
        if cx.to_boolean(port) {
            write(cx, message, "port", port)?;
        }
    }
    tell(cx, c, Some(message), &[], Local::undefined())?;
    Ok(Local::undefined())
}

/// The primary has answered: a listening socket that all workers share, or the word that connections will come.
fn on_server<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, state) = C::bound(cx, &args)?;
    let (reply, handle) = (args.get(0), args.get(1));
    let server = state.item(cx, S_SERVER);
    let f = read(cx, server, "_setServerData")?;
    if f.is_callable() {
        let data = read(cx, reply, "data")?;
        cx.call(f, server, &[data])?;
    }
    let callback = state.item(cx, S_CALLBACK);
    let errno = read(cx, reply, "errno")?;
    let key = read(cx, reply, "key")?;
    let all = c.item(cx, It::Handles);
    let places = [key, state.item(cx, S_KEY), state.item(cx, S_INDEX)];
    let none = Local::undefined();
    let (errno, handle) = if cx.to_boolean(handle) {
        // (`close` tells the primary)
        let close = read(cx, handle, "close")?;
        let [a, b, d] = places;
        let f = c.closure(cx, shared_close, "", 0, &[a, b, d, close, handle]);
        write(cx, handle, "close", f)?;
        (errno, handle)
    } else if cx.to_boolean(errno) {
        cx.call(callback, none, &[errno, Local::null()])?;
        return Ok(none);
    } else {
        let sockname = read(cx, reply, "sockname")?;
        (Local::int32(0), stand_in(cx, c, places, sockname)?)
    };
    if cx.collection_has(all, ObjectClass::Map, key)? {
        return Err(assertion(cx, "assert(handles.has(key) === false)"));
    }
    cx.collection_set(all, ObjectClass::Map, key, handle)?;
    cx.call(callback, none, &[errno, handle])?;
    Ok(none)
}

/// The server with the key `places[0]` closes here.
fn forget<'s>(cx: &mut Cx<'s>, c: C<'s>, [key, name, index]: [Local<'s>; 3]) -> JsResult<()> {
    let act = text(cx, "close")?;
    let none = Local::undefined();
    tell(cx, c, None, &[("act", act), ("key", key)], none)?;
    let (all, indexes) = (c.item(cx, It::Handles), c.item(cx, It::Indexes));
    cx.collection_delete(all, ObjectClass::Map, key)?;
    let set = cx.collection_get(indexes, ObjectClass::Map, name)?;
    if let Some(set) = set.and_then(|set| set.as_array()).map(BoundHandle) {
        let numbers = set.item(cx, 1);
        cx.collection_delete(numbers, ObjectClass::Map, index)?;
        if cx.collection_size(numbers, ObjectClass::Map)? == 0 {
            cx.collection_delete(indexes, ObjectClass::Map, name)?;
        }
    }
    Ok(())
}

/// `handle.close` of a shared handle.
fn shared_close_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (c, state) = C::bound(cx, &args)?;
    let places = [1, 2, 3].map(|i| state.item(cx, i));
    forget(cx, c, places)?;
    let (close, handle) = (state.item(cx, 4), state.item(cx, 5));
    cx.call(close, handle, &[args.get(0)])
}

/// Round robin: an object in the place of the handle of a server. An interval holds the process while it listens.
fn stand_in<'s>(
    cx: &mut Cx<'s>,
    c: C<'s>,
    [key, name, index]: [Local<'s>; 3],
    sockname: Local<'s>,
) -> JsResult<Local<'s>> {
    let handle = cx.new_object();
    let none = Local::undefined();
    // (the functions have one state: the interval, and the key until the close)
    let state = cx.new_record(&[none, key, name, index, sockname]);
    let all: [(&'static str, u32, HostFn); 4] = [
        ("close", 0, f_close),
        ("listen", 1, f_listen),
        ("ref", 0, f_ref),
        ("unref", 0, f_unref),
    ];
    for (name, length, f) in all {
        let f = c.closure(cx, f, name, length, &[state.into()]);
        cx.create_data_property_or_throw(handle, name, f)?;
    }
    call_m(cx, handle.into(), "ref", &[])?;
    if cx.to_boolean(sockname) {
        let f = c.closure(cx, f_name, "getsockname", 1, &[state.into()]);
        cx.create_data_property_or_throw(handle, "getsockname", f)?;
    }
    Ok(handle.into())
}

const F_TIMER: u64 = 0;
const F_KEY: u64 = 1;
const F_SOCKNAME: u64 = 4;

fn stand_in_state<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<(C<'s>, BoundHandle<'s>)> {
    let (c, state) = C::bound(cx, args)?;
    match state.item(cx, 1).as_array() {
        Some(a) => Ok((c, BoundHandle(a))),
        None => Err(cx.throw_type_error("ep9_rt: the state of a server is missing")),
    }
}

/// A function of `node:timers` that no program can replace.
fn timer<'s>(cx: &mut Cx<'s>, c: C<'s>, f: HostFn, args: &[Local<'s>]) -> JsResult<Local<'s>> {
    let k = c.object(cx, It::Keep)?;
    let data = keep::timers(cx, k)?;
    let f = cx.new_builtin_closure(f, "", args.len() as u32, data);
    cx.call(f, Local::undefined(), args)
}

fn f_ref<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, state) = stand_in_state(cx, &args)?;
    if !state.item(cx, F_TIMER).is_object() {
        let nothing = c.closure(cx, nothing, "", 0, &[]);
        let all = [nothing, Local::number(TIMEOUT_MAX)];
        let t = timer(cx, c, timers::set_interval, &all)?;
        state.put(cx, F_TIMER, t)?;
    }
    Ok(Local::undefined())
}

fn nothing<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

fn let_go<'s>(cx: &mut Cx<'s>, c: C<'s>, state: BoundHandle<'s>) -> JsResult<()> {
    let t = state.item(cx, F_TIMER);
    if t.is_object() {
        timer(cx, c, timers::clear_timeout, &[t])?;
        state.put(cx, F_TIMER, Local::undefined())?;
    }
    Ok(())
}

fn f_unref<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, state) = stand_in_state(cx, &args)?;
    let_go(cx, c, state)?;
    Ok(Local::undefined())
}

fn f_listen<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::int32(0))
}

/// A connection can still come until the primary has read this: [`on_connection`] sends it back.
fn f_close<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, state) = stand_in_state(cx, &args)?;
    if state.item(cx, F_KEY).is_undefined() {
        return Ok(Local::undefined());
    }
    let_go(cx, c, state)?;
    let places = [1, 2, 3].map(|i| state.item(cx, i));
    forget(cx, c, places)?;
    state.put(cx, F_KEY, Local::undefined())?;
    Ok(Local::undefined())
}

fn f_name<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = stand_in_state(cx, &args)?;
    let key = state.item(cx, F_KEY);
    if cx.to_boolean(key) {
        let from = state.item(cx, F_SOCKNAME);
        for name in ["address", "family", "port"] {
            let v = read(cx, from, name)?;
            write(cx, args.get(0), name, v)?;
        }
    }
    Ok(Local::int32(0))
}

/// The primary has a connection for a server of this process.
fn on_connection<'s>(
    cx: &mut Cx<'s>,
    c: C<'s>,
    message: Local<'s>,
    handle: Local<'s>,
) -> JsResult<()> {
    let key = read(cx, message, "key")?;
    let all = c.item(cx, It::Handles);
    let found = cx.collection_get(all, ObjectClass::Map, key)?;
    let mut accepted = None;
    if let Some(server) = found {
        accepted = Some(server);
        let owner = owner_of(cx, c, server)?;
        if cx.to_boolean(owner) && is_full(cx, owner)? {
            accepted = None;
        }
    }
    let seq = read(cx, message, "seq")?;
    let more = [
        ("ack", seq),
        ("accepted", Local::boolean(accepted.is_some())),
    ];
    tell(cx, c, None, &more, Local::undefined())?;
    match accepted {
        Some(server) => {
            call_m(cx, server, "onconnection", &[Local::int32(0), handle])?;
        }
        None => {
            call_m(cx, handle, "close", &[])?;
        }
    }
    Ok(())
}

/// The server has as many connections as it wants, and another worker should get this one.
fn is_full<'s>(cx: &mut Cx<'s>, server: Local<'s>) -> JsResult<bool> {
    let most = read(cx, server, "maxConnections")?;
    if most.is_undefined_or_null() {
        return Ok(false);
    }
    let now = read(cx, server, "_connections")?;
    let (now, most) = (cx.to_number(now)?, cx.to_number(most)?);
    Ok(now >= most && !is_true(cx, server, "dropMaxConnection")?)
}
