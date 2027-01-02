//! `node:cluster`: a port of Node.js v24.22.1 `lib/cluster.js` and `lib/internal/cluster/*.js` (MIT:
//! `THIRD-PARTY-LICENSE`, "Node.js"). A process that `cluster.fork` started has the variable `NODE_UNIQUE_ID`, and
//! gets the other form of the module.
//!
//! ```text
//!  the primary                                        a worker
//!  cluster.fork ─► child_process.fork ──────────────► _setupWorker ─ { act: 'online' } ─►
//!                                                     server.listen ─► _getServer ─ { act: 'queryServer' } ─►
//!  handles.rs  round robin: it listens itself, and each connection goes to the next free worker ─ 'newconn' ─►
//!              shared:      the listening socket itself goes to the worker
//! ```
//!
//! | File | What |
//! |---|---|
//! | `mod.rs` | `Worker`, and the messages between the two (`utils.js`, `worker.js`) |
//! | `primary.rs` | `primary.js` |
//! | `handles.rs` | `round_robin_handle.js`, `shared_handle.js` |
//! | `child.rs` | `child.js` |
//!
//! A message is `{ cmd: 'NODE_CLUSTER', .., seq }`; the answer to it has its `seq` as `ack`.
//!
//! UDP sockets are shared between workers via `handles.rs` `make_shared` (Linux, macOS; `dgram::bound_handle`).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod child;
mod handles;
mod primary;

use ep9_vm::{
    Args, Cx, HostFn, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, ObjectClass,
    PropAttrs,
};

use super::buffer::check::old_kind;
use super::event_target::js as event_target_js;
use super::{get, shared};
use crate::{keep, state};

pub(super) use child::set_up_worker;

/// The `K.mods` key of the record.
const RECORD: &str = "ep9:cluster";

/// The variable of a worker: its number.
pub(super) const UNIQUE_ID: &str = "NODE_UNIQUE_ID";

/// The places of the record of the module.
#[derive(Clone, Copy)]
enum It {
    Keep,
    Process,
    Emitter,
    Exports,
    Worker,
    /// `child_process.fork`.
    Fork,
    /// number of a message ─► the callback for its answer
    Callbacks,
    Seq,
    /// key of a server ─► its handle (`handles.rs`; in a worker the handle itself)
    Handles,
    /// The primary: tells `cluster.disconnect` that the last worker has gone.
    Intercom,
    Ids,
    Initialized,
    Policy,
    PortOffset,
    /// A worker: key of a server ─► `[next number, Map of the numbers]`.
    Indexes,
    Len,
}

/// The record of the module.
#[derive(Clone, Copy)]
struct C<'s>(Local<'s, JsArray>);

/// The state of a function: its items count from 1.
#[derive(Clone, Copy)]
struct BoundHandle<'s>(Local<'s, JsArray>);

impl<'s> BoundHandle<'s> {
    fn item(self, cx: &Cx<'s>, i: u64) -> Local<'s> {
        cx.dense_element(self.0, i).unwrap_or(Local::undefined())
    }

    fn put(self, cx: &mut Cx<'s>, i: u64, v: impl Into<Local<'s>>) -> JsResult<()> {
        let v = v.into();
        if cx.set_dense_item(self.0, i, v) {
            return Ok(());
        }
        cx.create_data_property_index_or_throw(self.0, i, v)
    }
}

impl<'s> C<'s> {
    fn from(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<C<'s>> {
        match v.as_array() {
            Some(a) => Ok(C(a)),
            None => Err(cx.throw_type_error("ep9_rt: the record of node:cluster is missing")),
        }
    }

    /// The record of a function of this module.
    fn of(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<C<'s>> {
        C::from(cx, cx.closure_data(args.callee()))
    }

    /// The record of a [`C::closure`], and its own state.
    fn bound(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<(C<'s>, BoundHandle<'s>)> {
        let Some(state) = cx.closure_data(args.callee()).as_array() else {
            return Err(cx.throw_type_error("ep9_rt: the state of a function is missing"));
        };
        let state = BoundHandle(state);
        let first = state.item(cx, 0);
        Ok((C::from(cx, first)?, state))
    }

    fn item(self, cx: &Cx<'s>, i: It) -> Local<'s> {
        BoundHandle(self.0).item(cx, i as u64)
    }

    fn put(self, cx: &mut Cx<'s>, i: It, v: impl Into<Local<'s>>) -> JsResult<()> {
        BoundHandle(self.0).put(cx, i as u64, v)
    }

    fn object(self, cx: &mut Cx<'s>, i: It) -> JsResult<Local<'s, JsObject>> {
        let v = self.item(cx, i);
        cx.to_object(v)
    }

    /// The number in `i`, which is one more for the next call.
    fn next(self, cx: &mut Cx<'s>, i: It) -> JsResult<f64> {
        let n = self.item(cx, i).as_number().unwrap_or(0.0);
        self.put(cx, i, Local::number(n + 1.0))?;
        Ok(n)
    }

    /// A new function with the record and `state`: [`C::bound`].
    fn closure(
        self,
        cx: &mut Cx<'s>,
        f: HostFn,
        name: &'static str,
        length: u32,
        state: &[Local<'s>],
    ) -> Local<'s> {
        // (on the stack: the GC looks for values there, and not in a Vec)
        let mut all = [Local::undefined(); 8];
        let n = state.len().min(7);
        for (to, v) in all.iter_mut().zip([self.0.into()].iter().chain(state)) {
            *to = *v;
        }
        let data = cx.new_record(all.get(..=n).unwrap_or_default());
        cx.new_builtin_closure(f, name, length, data).into()
    }

    /// `process.nextTick(...args)`.
    fn tick(self, cx: &mut Cx<'s>, args: &[Local<'s>]) -> JsResult<()> {
        let process = self.item(cx, It::Process);
        call_m(cx, process, "nextTick", args)?;
        Ok(())
    }

    /// `cluster.emit(event, ...args)`.
    fn tell(self, cx: &mut Cx<'s>, event: &str, args: &[Local<'s>]) -> JsResult<()> {
        let cluster = self.item(cx, It::Exports);
        emit(cx, cluster, event, args)
    }
}

// ---- small helpers ---------------------------------------------------------------------------------

#[inline(never)]
fn read<'s>(cx: &mut Cx<'s>, v: Local<'s>, key: &str) -> JsResult<Local<'s>> {
    cx.get_v(v, key)
}

#[inline(never)]
fn write<'s>(cx: &mut Cx<'s>, v: Local<'s>, key: &str, to: impl Into<Local<'s>>) -> JsResult<()> {
    cx.put(v, key, to.into())
}

#[inline(never)]
fn is_true<'s>(cx: &mut Cx<'s>, v: Local<'s>, key: &str) -> JsResult<bool> {
    let v = cx.get_v(v, key)?;
    Ok(cx.to_boolean(v))
}

#[inline(never)]
fn text<'s>(cx: &mut Cx<'s>, s: &str) -> JsResult<Local<'s>> {
    Ok(cx.new_string(s)?.into())
}

/// `o.name(...args)`.
#[inline(never)]
fn call_m<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s>,
    name: &str,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let f = cx.get_v(o, name)?;
    cx.call(f, o, args)
}

/// `o.emit(event, ...args)`.
#[inline(never)]
fn emit<'s>(cx: &mut Cx<'s>, o: Local<'s>, event: &str, args: &[Local<'s>]) -> JsResult<()> {
    let mut all = [Local::undefined(); 4];
    let n = args.len().min(3);
    for (to, v) in all
        .iter_mut()
        .zip([cx.key(event).value()].iter().chain(args))
    {
        *to = *v;
    }
    call_m(cx, o, "emit", all.get(..=n).unwrap_or_default())?;
    Ok(())
}

/// `o.on(event, f)`, or `once`.
#[inline(never)]
fn on<'s>(cx: &mut Cx<'s>, o: Local<'s>, how: &str, event: &str, f: Local<'s>) -> JsResult<()> {
    let event = cx.key(event).value();
    call_m(cx, o, how, &[event, f])?;
    Ok(())
}

/// `{ ...from }`: its properties go to `to`.
fn copy_to<'s>(cx: &mut Cx<'s>, to: Local<'s, JsObject>, from: Local<'s>) -> JsResult<()> {
    let Some(from) = from.as_object() else {
        return Ok(());
    };
    let keys = cx.own_property_keys(from)?;
    for i in 0..cx.array_length(keys).unwrap_or(0) {
        let key = cx.get_index(keys, i)?;
        let key = cx.to_property_key(key)?;
        let listed = cx.get_own_property(from, key)?.and_then(|d| d.enumerable);
        if listed == Some(true) {
            let v = cx.get(from, key)?;
            cx.create_data_property_or_throw(to, key, v)?;
        }
    }
    Ok(())
}

fn new_map<'s>(cx: &mut Cx<'s>) -> Local<'s, JsObject> {
    let proto = cx.intrinsic(IntrinsicId::MapPrototype);
    cx.new_collection(proto, ObjectClass::Map)
}

/// The first entry of a Map.
fn first_of<'s>(cx: &mut Cx<'s>, map: Local<'s>) -> JsResult<Option<(Local<'s>, Local<'s>)>> {
    let mut cursor = cx.collection_cursor(map, ObjectClass::Map)?;
    Ok(cx.collection_next(&mut cursor))
}

// ---- the messages ----------------------------------------------------------------------------------

/// `sendHelper(proc, { ...message, ...more }, handle, callback)`.
fn send<'s>(
    cx: &mut Cx<'s>,
    c: C<'s>,
    proc: Local<'s>,
    message: Option<Local<'s>>,
    more: &[(&str, Local<'s>)],
    [handle, callback]: [Local<'s>; 2],
) -> JsResult<Local<'s>> {
    if !is_true(cx, proc, "connected")? {
        return Ok(Local::boolean(false));
    }
    let o = cx.new_object();
    let cmd = text(cx, CMD)?;
    cx.create_data_property_or_throw(o, "cmd", cmd)?;
    for (key, v) in more {
        cx.create_data_property_or_throw(o, *key, *v)?;
    }
    if let Some(message) = message {
        copy_to(cx, o, message)?;
    }
    let seq = Local::number(c.next(cx, It::Seq)?);
    cx.create_data_property_or_throw(o, "seq", seq)?;
    if callback.is_callable() {
        let callbacks = c.item(cx, It::Callbacks);
        cx.collection_set(callbacks, ObjectClass::Map, seq, callback)?;
    }
    call_m(cx, proc, "send", &[o.into(), handle])
}

const CMD: &str = "NODE_CLUSTER";

/// `internal(worker, callback)`: a listener for the messages of this module.
fn listener<'s>(cx: &mut Cx<'s>, c: C<'s>, worker: Local<'s>, callback: HostFn) -> Local<'s> {
    let callback = c.closure(cx, callback, "onmessage", 2, &[]);
    c.closure(cx, on_internal, "onInternalMessage", 2, &[worker, callback])
}

fn on_internal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (c, state) = C::bound(cx, &args)?;
    let message = args.get(0);
    let cmd = read(cx, message, "cmd")?;
    let name = cx.key(CMD).value();
    if !cx.is_strictly_equal(cmd, name) {
        return Ok(Local::undefined());
    }
    let (worker, mut f) = (state.item(cx, 1), state.item(cx, 2));
    let ack = read(cx, message, "ack")?;
    if !ack.is_undefined() {
        let callbacks = c.item(cx, It::Callbacks);
        if let Some(callback) = cx.collection_get(callbacks, ObjectClass::Map, ack)? {
            f = callback;
            cx.collection_delete(callbacks, ObjectClass::Map, ack)?;
        }
    }
    cx.call(f, worker, &[message, args.get(1)])?;
    Ok(Local::undefined())
}

// ---- class Worker ----------------------------------------------------------------------------------

old_kind! {
    worker_kill => kill_steps;
    worker_send => send_steps;
    worker_is_dead => is_dead_steps;
    worker_is_connected => is_connected_steps;
}

/// The methods of `Worker` that both forms have, and then those of one of them.
fn worker_table(t: &mut HostTable, more: [(&'static str, u32, HostFn); 2]) {
    t.file("node:internal/cluster/worker");
    t.function_class("Worker", 1, worker_ctor);
    let all: [(&'static str, u32, HostFn); 4] = [
        ("kill", 0, worker_kill),
        ("send", 0, worker_send),
        ("isDead", 0, worker_is_dead),
        ("isConnected", 0, worker_is_connected),
    ];
    for (name, length, f) in all.into_iter().chain(more) {
        function(t, name, length, f);
    }
}

/// `object[name] = function() { .. }` of node.
fn function(t: &mut HostTable, name: &'static str, length: u32, f: HostFn) {
    t.method(name, length, f)
        .named("")
        .attrs(PropAttrs::ALL)
        .constructs();
}

/// `new Worker(options)`.
fn worker_ctor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let c = C::of(cx, &args)?;
    let class = args.callee();
    let this: Local<'s> = match nt.as_object() {
        Some(nt) => cx
            .ordinary_create_from_constructor(nt, IntrinsicId::ObjectPrototype)?
            .into(),
        None => this,
    };
    if !cx.instance_of(this, class)? {
        return Ok(cx.construct(class, &[args.get(0)], class)?.into());
    }
    let emitter = c.item(cx, It::Emitter);
    cx.call(emitter, this, &[])?;
    let options = match args.get(0).is_object() && !args.get(0).is_callable() {
        true => args.get(0),
        false => cx.new_object().into(),
    };
    write(cx, this, "exitedAfterDisconnect", Local::undefined())?;
    let mut state = read(cx, options, "state")?;
    if !cx.to_boolean(state) {
        state = text(cx, "none")?;
    }
    write(cx, this, "state", state)?;
    let id = read(cx, options, "id")?;
    let id = cx.to_int32(id)?;
    write(cx, this, "id", Local::int32(id))?;
    let process = read(cx, options, "process")?;
    if cx.to_boolean(process) {
        write(cx, this, "process", process)?;
        for event in ["error", "message"] {
            let name = cx.key(event).value();
            let f = c.closure(cx, pass_on, "", 2, &[this, name]);
            on(cx, process, "on", event, f)?;
        }
    }
    Ok(if nt.is_undefined() {
        Local::undefined()
    } else {
        this
    })
}

/// An event of the process of a worker is one of the worker.
fn pass_on<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = C::bound(cx, &args)?;
    let (worker, event) = (state.item(cx, 1), state.item(cx, 2));
    call_m(cx, worker, "emit", &[event, args.get(0), args.get(1)])
}

fn kill_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let f = read(cx, this, "destroy")?;
    event_target_js::pass_on(cx, f, this, args)?;
    Ok(Local::undefined())
}

fn send_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let process = read(cx, this, "process")?;
    let f = read(cx, process, "send")?;
    event_target_js::pass_on(cx, f, process, args)
}

fn is_dead_steps<'s>(cx: &mut Cx<'s>, this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    is_dead(cx, this).map(Local::boolean)
}

fn is_dead<'s>(cx: &mut Cx<'s>, worker: Local<'s>) -> JsResult<bool> {
    let process = read(cx, worker, "process")?;
    Ok(!read(cx, process, "exitCode")?.is_undefined_or_null()
        || !read(cx, process, "signalCode")?.is_undefined_or_null())
}

fn is_connected_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    let process = read(cx, this, "process")?;
    read(cx, process, "connected")
}

// ---- the module ------------------------------------------------------------------------------------

/// Is this process one that `cluster.fork` started? The first load of the module asks, as in node.
fn is_child<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<bool> {
    let process = get(cx, k, "node:process")?;
    let env = read(cx, process, "env")?;
    match env.as_object() {
        Some(env) => cx.has_own_property(env, UNIQUE_ID),
        None => Ok(false),
    }
}

/// Makes `node:cluster`.
#[cold]
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let c = C(cx.new_record(&[Local::undefined(); It::Len as usize]));
    c.put(cx, It::Keep, k)?;
    let process = get(cx, k, "node:process")?;
    c.put(cx, It::Process, process)?;
    let emitter = get(cx, k, "node:events")?;
    c.put(cx, It::Emitter, emitter)?;
    for i in [It::Callbacks, It::Handles, It::Indexes] {
        let map = new_map(cx);
        c.put(cx, i, map)?;
    }
    let cluster = cx.construct(emitter, &[], emitter)?;
    c.put(cx, It::Exports, cluster)?;
    match is_child(cx, k)? {
        true => {
            shared(cx)?.children.set_cluster_worker();
            child::make(cx, c)?;
        }
        false => primary::make(cx, c)?,
    }
    keep::mods_set(cx, k, RECORD, c.0.into())?;
    Ok(cluster.into())
}

/// The record of the module, if a program has loaded it.
fn loaded<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Option<C<'s>>> {
    let v = keep::mods_get(cx, k, RECORD)?;
    Ok(v.and_then(|v| v.as_array()).map(C))
}

/// `listenInCluster`: true if a server of this process has to ask the primary for its handle.
pub(super) fn is_worker<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<bool> {
    // (a worker has loaded the module at its start)
    match loaded(cx, k)? {
        Some(c) => {
            let cluster = c.item(cx, It::Exports);
            Ok(!is_true(cx, cluster, "isPrimary")?)
        }
        None => Ok(false),
    }
}

/// `cluster._getServer(server, options, callback)`.
pub(super) fn get_server<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    args: [Local<'s>; 3],
) -> JsResult<()> {
    if let Some(c) = loaded(cx, k)? {
        let cluster = c.item(cx, It::Exports);
        call_m(cx, cluster, "_getServer", &args)?;
    }
    Ok(())
}

/// The names of the exports, for an `import`. (A worker has loaded the module at its start.)
pub(crate) fn names() -> &'static [&'static str] {
    match state::with_current(|rt| rt.children.is_cluster_worker()) {
        Some(true) => child::NAMES,
        _ => primary::NAMES,
    }
}
