//! `node:cluster` in the process that starts the workers: lib/internal/cluster/primary.js.

use ep9_vm::{Args, Cx, HostFn, HostTable, JsResult, Local, ObjectClass};

use super::super::buffer::check::old_kind;
use super::super::child::spread;
use super::super::errors::{self, host};
use super::super::get;
use super::{
    BoundHandle, C, It, call_m, copy_to, emit, function, handles, is_dead, is_true, listener, on,
    read, send, text, worker_table, write,
};

pub(super) const SCHED_NONE: i32 = 1;
pub(super) const SCHED_RR: i32 = 2;

pub(super) const NAMES: &[&str] = &[
    "SCHED_NONE",
    "SCHED_RR",
    "Worker",
    "_events",
    "_eventsCount",
    "_maxListeners",
    "disconnect",
    "fork",
    "isMaster",
    "isPrimary",
    "isWorker",
    "schedulingPolicy",
    "settings",
    "setupMaster",
    "setupPrimary",
    "workers",
];

old_kind! {
    setup_primary => setup_primary_steps;
    fork => fork_steps;
    disconnect_all => disconnect_all_steps;
    worker_disconnect => worker_disconnect_steps;
    worker_destroy => worker_destroy_steps;
}

fn class_table(t: &mut HostTable) {
    let more: [(&'static str, u32, HostFn); 2] = [
        ("disconnect", 0, worker_disconnect),
        ("destroy", 1, worker_destroy),
    ];
    worker_table(t, more);
}

fn table(t: &mut HostTable) {
    t.file("node:internal/cluster/primary");
    function(t, "setupPrimary", 1, setup_primary);
    t.same("setupMaster", "setupPrimary").enumerable();
    function(t, "fork", 1, fork);
    function(t, "disconnect", 1, disconnect_all);
}

pub(super) fn make<'s>(cx: &mut Cx<'s>, c: C<'s>) -> JsResult<()> {
    let emitter = c.item(cx, It::Emitter);
    let class = cx.new_host_class(class_table, c.0, emitter.as_function())?;
    c.put(cx, It::Worker, class)?;
    let intercom = cx.construct(emitter, &[], emitter)?;
    c.put(cx, It::Intercom, intercom)?;
    let k = c.object(cx, It::Keep)?;
    let module = get(cx, k, "node:child_process")?;
    let fork = read(cx, module, "fork")?;
    c.put(cx, It::Fork, fork)?;
    c.put(cx, It::PortOffset, Local::int32(1))?;

    let process = c.item(cx, It::Process);
    let env = read(cx, process, "env")?;
    let policy = read(cx, env, "NODE_CLUSTER_SCHED_POLICY")?;
    let policy = match policy.as_string() {
        Some(s) => cx.to_rust_string(s)?,
        None => String::new(),
    };
    let policy = match policy.as_str() {
        "rr" => SCHED_RR,
        "none" => SCHED_NONE,
        // (node: round robin is slow there)
        _ if cfg!(windows) => SCHED_NONE,
        _ => SCHED_RR,
    };
    let cluster = c.item(cx, It::Exports);
    let (no, yes) = (Local::boolean(false), Local::boolean(true));
    for (name, v) in [("isWorker", no), ("isMaster", yes), ("isPrimary", yes)] {
        write(cx, cluster, name, v)?;
    }
    write(cx, cluster, "Worker", class)?;
    for name in ["workers", "settings"] {
        let o = cx.new_object();
        write(cx, cluster, name, o)?;
    }
    for (name, n) in [
        ("SCHED_NONE", SCHED_NONE),
        ("SCHED_RR", SCHED_RR),
        ("schedulingPolicy", policy),
    ] {
        write(cx, cluster, name, Local::int32(n))?;
    }
    c.put(cx, It::Policy, Local::int32(policy))?;
    let cluster = cx.to_object(cluster)?;
    cx.define_host_members(cluster, table, c.0)
}

// ---- the settings ----------------------------------------------------------------------------------

fn setup_primary_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let c = C::of(cx, &args)?;
    set_up(cx, c, args.get(0))?;
    Ok(Local::undefined())
}

/// An element of `list` has `part` at its start.
fn some<'s>(cx: &mut Cx<'s>, list: Local<'s>, test: impl Fn(&str) -> bool) -> JsResult<bool> {
    let Some(list) = list.as_object() else {
        return Ok(false);
    };
    for i in 0..cx.array_length(list).unwrap_or(0) {
        let one = cx.get_index(list, i)?;
        if test(&cx.to_rust_string(one)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn set_up<'s>(cx: &mut Cx<'s>, c: C<'s>, options: Local<'s>) -> JsResult<()> {
    let (process, cluster) = (c.item(cx, It::Process), c.item(cx, It::Exports));
    let argv = read(cx, process, "argv")?;
    let arguments = call_m(cx, argv, "slice", &[Local::int32(2)])?;
    let argv = cx.to_object(argv)?;
    let exec = cx.get_index(argv, 1)?;
    let settings = cx.new_object();
    let exec_argv = read(cx, process, "execArgv")?;
    for (name, v) in [
        ("args", arguments),
        ("exec", exec),
        ("execArgv", exec_argv),
        ("silent", Local::boolean(false)),
    ] {
        cx.create_data_property_or_throw(settings, name, v)?;
    }
    let before = read(cx, cluster, "settings")?;
    copy_to(cx, settings, before)?;
    copy_to(cx, settings, options)?;
    // (each worker writes its own file then)
    let exec_argv = cx.get(settings, "execArgv")?;
    if some(cx, exec_argv, |s| s.starts_with("--prof"))?
        && !some(cx, exec_argv, |s| s.starts_with("--logfile="))?
    {
        let more = text(cx, "--logfile=v8-%p.log")?;
        let list = cx.new_array();
        let count = spread(cx, list, exec_argv, "settings.execArgv")?;
        cx.create_data_property_index_or_throw(list, count, more)?;
        cx.put(settings, "execArgv", list)?;
    }
    write(cx, cluster, "settings", settings)?;
    let told = c.closure(cx, setup_later, "setupSettingsNT", 1, &[]);
    if c.item(cx, It::Initialized).as_bool() == Some(true) {
        return c.tick(cx, &[told, settings.into()]);
    }
    c.put(cx, It::Initialized, Local::boolean(true))?;
    let policy = read(cx, cluster, "schedulingPolicy")?;
    c.put(cx, It::Policy, policy)?;
    if ![Some(f64::from(SCHED_NONE)), Some(f64::from(SCHED_RR))].contains(&policy.as_number()) {
        let policy = cx.to_rust_string(policy)?;
        let why = format!("Bad cluster.schedulingPolicy: {policy}");
        return Err(assertion(cx, &why));
    }
    c.tick(cx, &[told, settings.into()])
}

/// An `assert` of node's own code that does not hold.
pub(super) fn assertion(cx: &mut Cx<'_>, why: &str) -> ep9_vm::Throw {
    let text = format!(
        "{why}\nThis is caused by either a bug in Node.js or incorrect usage of Node.js internals.\n\
         Please open an issue with this stack trace at https://github.com/nodejs/node/issues\n"
    );
    match cx.new_string(&text) {
        Ok(text) => match errors::new_error(cx, errors::Code::InternalAssertion, text) {
            Ok(e) => cx.throw(e),
            Err(t) => t,
        },
        Err(t) => t,
    }
}

fn setup_later<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, _) = C::bound(cx, &args)?;
    c.tell(cx, "setup", &[args.get(0)])?;
    Ok(Local::undefined())
}

// ---- the workers -----------------------------------------------------------------------------------

/// `isUsingInspector(execArgv)`.
fn has_inspector<'s>(cx: &mut Cx<'s>, c: C<'s>, exec_argv: Local<'s>) -> JsResult<bool> {
    let is = |s: &str| s.contains("--inspect") || s.contains("--debug-port");
    if some(cx, exec_argv, is)? {
        return Ok(true);
    }
    let process = c.item(cx, It::Process);
    let env = read(cx, process, "env")?;
    let options = read(cx, env, "NODE_OPTIONS")?;
    Ok(options.is_string() && is(&cx.to_rust_string(options)?))
}

/// `getInspectPort(inspectPort)`.
fn inspect_port<'s>(cx: &mut Cx<'s>, c: C<'s>, given: Local<'s>) -> JsResult<Local<'s>> {
    let mut port = given;
    if given.is_callable() {
        port = cx.call(given, Local::undefined(), &[])?;
    } else if given.is_undefined_or_null() {
        let process = c.item(cx, It::Process);
        let first = read(cx, process, "debugPort")?;
        let mut n = cx.to_number(first)? + c.next(cx, It::PortOffset)?;
        if n > 65535.0 {
            n = n - 65535.0 + 1024.0 - 1.0;
        }
        port = Local::number(n);
    }
    let n = cx.to_number(port)?;
    let good = port.is_number() || port.is_string();
    if !good || !(0.0..=65535.0).contains(&n) || n.trunc() != n {
        let e = host::port_error(cx, "Port", port, true)?;
        return Err(cx.throw(e));
    }
    Ok(port)
}

/// `createWorkerProcess(id, env)`.
fn start<'s>(cx: &mut Cx<'s>, c: C<'s>, id: f64, more: Local<'s>) -> JsResult<Local<'s>> {
    let (process, cluster) = (c.item(cx, It::Process), c.item(cx, It::Exports));
    let env = cx.new_object();
    let own = read(cx, process, "env")?;
    copy_to(cx, env, own)?;
    copy_to(cx, env, more)?;
    let number = text(cx, &format!("{id}"))?;
    cx.create_data_property_or_throw(env, super::UNIQUE_ID, number)?;
    let settings = read(cx, cluster, "settings")?;
    let given = read(cx, settings, "execArgv")?;
    let port = read(cx, settings, "inspectPort")?;
    if port.is_null() {
        let e = host::port_error(cx, "Port", port, true)?;
        return Err(cx.throw(e));
    }
    let flag = match has_inspector(cx, c, given)? {
        true => {
            let port = inspect_port(cx, c, port)?;
            let port = cx.to_rust_string(port)?;
            Some(text(cx, &format!("--inspect-port={port}"))?)
        }
        false => None,
    };
    let exec_argv = cx.new_array();
    let count = spread(cx, exec_argv, given, "cluster.settings.execArgv")?;
    if let Some(flag) = flag {
        cx.create_data_property_index_or_throw(exec_argv, count, flag)?;
    }
    let options = cx.new_object();
    for name in [
        "cwd",
        "env",
        "serialization",
        "silent",
        "windowsHide",
        "execArgv",
        "stdio",
        "gid",
        "uid",
    ] {
        let v = match name {
            "env" => env.into(),
            "execArgv" => exec_argv.into(),
            _ => read(cx, settings, name)?,
        };
        cx.create_data_property_or_throw(options, name, v)?;
    }
    let exec = read(cx, settings, "exec")?;
    let arguments = read(cx, settings, "args")?;
    let fork = c.item(cx, It::Fork);
    cx.call(fork, Local::undefined(), &[exec, arguments, options.into()])
}

/// `cluster.fork(env)`.
fn fork_steps<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let c = C::of(cx, &args)?;
    let cluster = c.item(cx, It::Exports);
    call_m(cx, cluster, "setupPrimary", &[])?;
    let id = c.next(cx, It::Ids)? + 1.0;
    let process = start(cx, c, id, args.get(0))?;
    let options = cx.new_object();
    cx.create_data_property_or_throw(options, "id", Local::number(id))?;
    cx.create_data_property_or_throw(options, "process", process)?;
    let class = c.item(cx, It::Worker);
    let worker: Local<'s> = cx.construct(class, &[options.into()], class)?.into();
    let f = c.closure(cx, on_message, "", 2, &[]);
    on(cx, worker, "on", "message", f)?;
    let f = c.closure(cx, on_exit, "", 2, &[worker]);
    on(cx, process, "once", "exit", f)?;
    let f = c.closure(cx, on_disconnect, "", 0, &[worker]);
    on(cx, process, "once", "disconnect", f)?;
    let f = listener(cx, c, worker, on_internal);
    on(cx, process, "on", "internalMessage", f)?;
    let f = c.closure(cx, fork_later, "emitForkNT", 1, &[]);
    c.tick(cx, &[f, worker])?;
    let workers = read(cx, cluster, "workers")?;
    let id = read(cx, worker, "id")?;
    let id = cx.to_property_key(id)?;
    cx.put(workers, id, worker)?;
    Ok(worker)
}

fn fork_later<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, _) = C::bound(cx, &args)?;
    c.tell(cx, "fork", &[args.get(0)])?;
    Ok(Local::undefined())
}

fn on_message<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, _) = C::bound(cx, &args)?;
    c.tell(cx, "message", &[this, args.get(0), args.get(1)])?;
    Ok(Local::undefined())
}

fn end_state<'s>(cx: &mut Cx<'s>, worker: Local<'s>, state: &str) -> JsResult<()> {
    let wanted = is_true(cx, worker, "exitedAfterDisconnect")?;
    write(cx, worker, "exitedAfterDisconnect", Local::boolean(wanted))?;
    let state = text(cx, state)?;
    write(cx, worker, "state", state)
}

fn on_exit<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, state) = C::bound(cx, &args)?;
    let worker = state.item(cx, 1);
    let connected = call_m(cx, worker, "isConnected", &[])?;
    // (a worker that still has its channel can still ask for something)
    if !cx.to_boolean(connected) {
        remove_handles(cx, c, worker)?;
        remove_worker(cx, c, worker)?;
    }
    end_state(cx, worker, "dead")?;
    emit(cx, worker, "exit", &[args.get(0), args.get(1)])?;
    c.tell(cx, "exit", &[worker, args.get(0), args.get(1)])?;
    Ok(Local::undefined())
}

fn on_disconnect<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, state) = C::bound(cx, &args)?;
    let worker = state.item(cx, 1);
    remove_handles(cx, c, worker)?;
    // (one whose process still runs stays in the list)
    if is_dead(cx, worker)? {
        remove_worker(cx, c, worker)?;
    }
    end_state(cx, worker, "disconnected")?;
    emit(cx, worker, "disconnect", &[])?;
    c.tell(cx, "disconnect", &[worker])?;
    Ok(Local::undefined())
}

/// How many workers are in the list.
fn workers_of<'s>(cx: &mut Cx<'s>, c: C<'s>) -> JsResult<(Local<'s>, u64)> {
    let cluster = c.item(cx, It::Exports);
    let workers = read(cx, cluster, "workers")?;
    let object = cx.to_object(workers)?;
    let keys = cx.own_property_keys(object)?;
    let count = cx.array_length(keys).unwrap_or(0);
    Ok((keys.into(), count))
}

fn remove_worker<'s>(cx: &mut Cx<'s>, c: C<'s>, worker: Local<'s>) -> JsResult<()> {
    let cluster = c.item(cx, It::Exports);
    let workers = read(cx, cluster, "workers")?;
    let id = read(cx, worker, "id")?;
    let id = cx.to_property_key(id)?;
    if let Some(workers) = workers.as_object() {
        cx.delete(workers, id)?;
    }
    if workers_of(cx, c)?.1 == 0 {
        let handles = c.item(cx, It::Handles);
        if cx.collection_size(handles, ObjectClass::Map)? != 0 {
            return Err(assertion(cx, "Resource leak detected."));
        }
        let intercom = c.item(cx, It::Intercom);
        emit(cx, intercom, "disconnect", &[])?;
    }
    Ok(())
}

fn remove_handles<'s>(cx: &mut Cx<'s>, c: C<'s>, worker: Local<'s>) -> JsResult<()> {
    let all = c.item(cx, It::Handles);
    let mut cursor = cx.collection_cursor(all, ObjectClass::Map)?;
    while let Some((key, handle)) = cx.collection_next(&mut cursor) {
        if handles::remove(cx, handle, worker)? {
            cx.collection_delete(all, ObjectClass::Map, key)?;
        }
    }
    Ok(())
}

/// `cluster.disconnect(callback)`.
fn disconnect_all_steps<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let c = C::of(cx, &args)?;
    let cluster = c.item(cx, It::Exports);
    let workers = read(cx, cluster, "workers")?;
    let (keys, count) = workers_of(cx, c)?;
    if count == 0 {
        let f = c.closure(cx, none_left, "", 0, &[]);
        c.tick(cx, &[f])?;
    }
    // (each one leaves the list while this runs)
    let (keys, all) = (cx.to_object(keys)?, cx.new_array());
    for i in 0..count {
        let key = cx.get_index(keys, i)?;
        let key = cx.to_property_key(key)?;
        let worker = cx.get_v(workers, key)?;
        cx.create_data_property_index_or_throw(all, i, worker)?;
    }
    for i in 0..count {
        let worker = cx.get_index(all, i)?;
        let connected = call_m(cx, worker, "isConnected", &[])?;
        if cx.to_boolean(connected) {
            call_m(cx, worker, "disconnect", &[])?;
        }
    }
    if args.get(0).is_callable() {
        let intercom = c.item(cx, It::Intercom);
        on(cx, intercom, "once", "disconnect", args.get(0))?;
    }
    Ok(Local::undefined())
}

fn none_left<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, _) = C::bound(cx, &args)?;
    let intercom = c.item(cx, It::Intercom);
    emit(cx, intercom, "disconnect", &[])?;
    Ok(Local::undefined())
}

/// `worker.disconnect()`.
fn worker_disconnect_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let c = C::of(cx, &args)?;
    write(cx, this, "exitedAfterDisconnect", Local::boolean(true))?;
    let process = read(cx, this, "process")?;
    let act = text(cx, "disconnect")?;
    let none = Local::undefined();
    send(cx, c, process, None, &[("act", act)], [none, none])?;
    remove_handles(cx, c, this)?;
    remove_worker(cx, c, this)?;
    Ok(this)
}

/// `worker.destroy(signal)`.
fn worker_destroy_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let mut signal = args.get(0);
    if !cx.to_boolean(signal) {
        signal = text(cx, "SIGTERM")?;
    }
    let process = read(cx, this, "process")?;
    call_m(cx, process, "kill", &[signal])?;
    Ok(Local::undefined())
}

// ---- what a worker asks ----------------------------------------------------------------------------

fn on_internal<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, _) = C::bound(cx, &args)?;
    let (worker, message) = (this, args.get(0));
    let act = read(cx, message, "act")?;
    let act = match act.as_string() {
        Some(s) => cx.to_rust_string(s)?,
        None => return Ok(Local::undefined()),
    };
    match act.as_str() {
        "online" => {
            let state = text(cx, "online")?;
            write(cx, worker, "state", state)?;
            emit(cx, worker, "online", &[])?;
            c.tell(cx, "online", &[worker])?;
        }
        "listening" => {
            let info = cx.new_object();
            for name in ["addressType", "address", "port", "fd"] {
                let v = read(cx, message, name)?;
                cx.create_data_property_or_throw(info, name, v)?;
            }
            let state = text(cx, "listening")?;
            write(cx, worker, "state", state)?;
            emit(cx, worker, "listening", &[info.into()])?;
            c.tell(cx, "listening", &[worker, info.into()])?;
        }
        "exitedAfterDisconnect" => {
            write(cx, worker, "exitedAfterDisconnect", Local::boolean(true))?;
            let seq = read(cx, message, "seq")?;
            let process = read(cx, worker, "process")?;
            let none = Local::undefined();
            send(cx, c, process, None, &[("ack", seq)], [none, none])?;
        }
        "close" => {
            let key = read(cx, message, "key")?;
            let all = c.item(cx, It::Handles);
            if let Some(handle) = cx.collection_get(all, ObjectClass::Map, key)?
                && handles::remove(cx, handle, worker)?
            {
                cx.collection_delete(all, ObjectClass::Map, key)?;
            }
        }
        "queryServer" => query_server(cx, c, worker, message)?,
        _ => {}
    }
    Ok(Local::undefined())
}

/// What a worker that asked for a server waits for: its places in the state of a function.
pub(super) const Q_WORKER: u64 = 1;
pub(super) const Q_KEY: u64 = 2;
pub(super) const Q_SEQ: u64 = 3;
pub(super) const Q_HANDLE: u64 = 4;
/// There was a handle for the key before.
pub(super) const Q_KNOWN: u64 = 5;

fn query_server<'s>(
    cx: &mut Cx<'s>,
    c: C<'s>,
    worker: Local<'s>,
    message: Local<'s>,
) -> JsResult<()> {
    // (one that goes already gets nothing)
    if is_true(cx, worker, "exitedAfterDisconnect")? {
        return Ok(());
    }
    let mut words = Vec::new();
    for name in ["address", "port", "addressType", "fd"] {
        let v = read(cx, message, name)?;
        words.push(cx.to_rust_string(v)?);
    }
    let port = read(cx, message, "port")?;
    if port.as_number() == Some(0.0) {
        let index = read(cx, message, "index")?;
        words.push(cx.to_rust_string(index)?);
    }
    let key = text(cx, &words.join(":"))?;
    let all = c.item(cx, It::Handles);
    let known = cx.collection_get(all, ObjectClass::Map, key)?;
    let mut handle = None;
    if let Some(known) = known
        && !handles::has(cx, known, worker)?
    {
        handle = Some(known);
    }
    let handle = match handle {
        Some(h) => h,
        None => {
            let address = short_path(cx, c, message)?;
            let policy = c.item(cx, It::Policy).as_number();
            let kind = read(cx, message, "addressType")?;
            let is_udp = kind.is_string() && cx.to_rust_string(kind)?.starts_with("udp");
            let h = match policy == Some(f64::from(SCHED_RR)) && !is_udp {
                true => handles::make_round_robin(cx, c, key, address, message)?,
                false => handles::make_shared(cx, c, address, message, is_udp)?,
            };
            if known.is_none() {
                cx.collection_set(all, ObjectClass::Map, key, h)?;
            }
            h
        }
    };
    let data = handles::data(cx, handle);
    if !cx.to_boolean(data) {
        let data = read(cx, message, "data")?;
        handles::set_data(cx, handle, data)?;
    }
    let seq = read(cx, message, "seq")?;
    let query = [worker, key, seq, handle, Local::boolean(known.is_some())];
    handles::add(cx, c, handle, worker, query)
}

/// The shortest text for a local socket: the system has about 100 bytes for it.
fn short_path<'s>(cx: &mut Cx<'s>, c: C<'s>, message: Local<'s>) -> JsResult<Local<'s>> {
    let address = read(cx, message, "address")?;
    let port = read(cx, message, "port")?;
    let is_path = port.as_number().is_some_and(|p| p < 0.0) && address.is_string();
    if !is_path || cfg!(windows) {
        return Ok(address);
    }
    let k = c.object(cx, It::Keep)?;
    let path = get(cx, k, "node:path")?;
    let process = c.item(cx, It::Process);
    let here = call_m(cx, process, "cwd", &[])?;
    let short = call_m(cx, path, "relative", &[here, address])?;
    let length = |cx: &mut Cx<'s>, v: Local<'s>| match v.as_string() {
        Some(s) => cx.string_len(s),
        None => 0,
    };
    Ok(match length(cx, address) < length(cx, short) {
        true => address,
        false => short,
    })
}

/// The answer to a worker that asked for a server: an error, or what its handle is.
pub(super) fn answer<'s>(
    cx: &mut Cx<'s>,
    c: C<'s>,
    query: BoundHandle<'s>,
    (errno, sockname, handle): (Local<'s>, Option<Local<'s>>, Local<'s>),
) -> JsResult<()> {
    let (worker, key) = (query.item(cx, Q_WORKER), query.item(cx, Q_KEY));
    let all = c.item(cx, It::Handles);
    let failed = cx.to_boolean(errno);
    if !failed {
        // (another one can have taken the place meanwhile)
        let own = query.item(cx, Q_HANDLE);
        cx.collection_set(all, ObjectClass::Map, key, own)?;
    }
    let now = cx.collection_get(all, ObjectClass::Map, key)?;
    let data = match now {
        Some(now) => handles::data(cx, now),
        None => Local::undefined(),
    };
    if failed && query.item(cx, Q_KNOWN).as_bool() != Some(true) {
        cx.collection_delete(all, ObjectClass::Map, key)?;
    }
    let ack = query.item(cx, Q_SEQ);
    let mut more = [
        ("errno", errno),
        ("key", key),
        ("ack", ack),
        ("data", data),
        ("sockname", Local::undefined()),
    ];
    let count = match (sockname, more.last_mut()) {
        (Some(name), Some(last)) => {
            last.1 = name;
            5
        }
        _ => 4,
    };
    let process = read(cx, worker, "process")?;
    let more = more.get(..count).unwrap_or_default();
    send(cx, c, process, None, more, [handle, Local::undefined()])?;
    Ok(())
}
