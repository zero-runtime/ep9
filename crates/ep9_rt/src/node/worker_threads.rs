//! `node:worker_threads`: MessageChannel, MessagePort, BroadcastChannel (also the lazy globals of these
//! names), `receiveMessageOnPort`, and the marks of `markAsUntransferable` and `markAsUncloneable`. The
//! class Worker and what a worker knows of itself are in `node/worker.rs`.
//!
//! ```text
//!  K.mods["ep9:worker_io"]         lib/worker_io.js (a port of node's lib/internal/worker/io.js) on
//!                                  the host functions here
//!  K.mods["node:worker_threads"]   lib/worker_threads.js: the exports of the module
//!  K.mods["ep9:transfer_marks"]    { untransferable, uncloneable }: 2 WeakSets, made by the first mark
//!
//!  port object ─ private field: the id of its loop handle ─► State::ports (Rust) ─► Arc<End>
//!       ▲                                                     (crate::port: the queue)
//!       └─ inner.ports: Map id ─► the object, until the handle is closed (node's HandleWrap)
//!
//!  a.postMessage(v, list) ─► clone::serialize ─► End::dispatch ─► the other End ─► its Signal
//!  POLL: Task::Wake(id) ─► VmHost::messages (turn.rs): at most max(waiting, 1000) messages,
//!        each one a callback with its drain: next() ─► deliver() ─► `emit` of lib/worker_io.js
//!  CLOSE: Task::Close(id) ─► closed(): the End ends (the other side gets Letter::Close), then the
//!        event 'close'
//! ```
//!
//! | node (src/node_messaging.cc) | here |
//! |---|---|
//! | `data_ == nullptr` (transferred) | `Port::end` is `None` |
//! | `IsHandleClosing()` | `Loop::handle_open` is false |
//! | `receiving_messages_` | `Port::receiving` |
//! | `TriggerAsync` | `Signal::send` |
//!
//! Two differences from node: `receiveMessageOnPort` of a port that was transferred in the same tick
//! gives undefined (node's process ends there), and `prototype` of the 2 classes is not writable.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::Arc;

use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, IntrinsicId, JsKey, JsObject, JsResult, Local, ObjectClass,
    PropertyDescriptor, Throw,
};

use super::event_target::{self, LazyGlobal, MESSAGE_EVENT, lazy_names};
use super::{get, global_value, host_load, object_of, run_lib, shared, throw_code, util};
use crate::clone;
use crate::keep;
use crate::loop_::Signal;
use crate::port::{End, GroupNames, Letter, Message, Sent};
use crate::state::{self, Shared};

/// The `K.mods` key of the record of `lib/worker_io.js`. Not a module id.
pub(crate) const RECORD: &str = "ep9:worker_io";
/// The `K.mods` key of the marks. Not a module id.
const MARKS: &str = "ep9:transfer_marks";

/// The lazy globals.
pub(super) const GLOBALS: [LazyGlobal; 3] = [
    (lazy_names!("MessageChannel"), global_message_channel),
    (lazy_names!("MessagePort"), global_message_port),
    (lazy_names!("BroadcastChannel"), global_broadcast_channel),
];

/// The named exports of `node:worker_threads`.
pub(super) const EXPORTS: &[&str] = &[
    "isInternalThread",
    "isMainThread",
    "MessagePort",
    "MessageChannel",
    "markAsUncloneable",
    "markAsUntransferable",
    "isMarkedAsUntransferable",
    "moveMessagePortToContext",
    "receiveMessageOnPort",
    "resourceLimits",
    "postMessageToThread",
    "threadId",
    "threadName",
    "SHARE_ENV",
    "Worker",
    "parentPort",
    "workerData",
    "BroadcastChannel",
    "setEnvironmentData",
    "getEnvironmentData",
    "locks",
];

/// A POLL runs at least this many messages of one port before the rest waits for the next one
/// (`MessagePort::OnMessage`).
const MIN_LIMIT: usize = 1000;

// ---- the state ---------------------------------------------------------------------------------

/// The ports of a runtime (Rust data by the id of the loop handle, rule G-8).
#[derive(Default)]
pub(crate) struct State {
    ports: RefCell<BTreeMap<u32, Port>>,
    /// The groups of BroadcastChannel. A runtime on another thread that belongs to this one gets a
    /// clone: the same table.
    names: GroupNames,
    /// The records that are made, which [`Brands`] reads: bits of [`made`]. A clone in a program with
    /// none of them pays for one test.
    made: Cell<u8>,
}

/// The bits of [`State::made`]: `lib/worker_io.js`, `lib/message_event.js`, the marks.
mod made {
    pub(super) const IO: u8 = 1;
    pub(super) const EVENTS: u8 = 2;
    pub(super) const MARKS: u8 = 4;
}

fn made_now() -> u8 {
    state::current().map_or(0, |rt| rt.threads.made.get())
}

fn set_made(cx: &mut Cx<'_>, bit: u8) -> JsResult<()> {
    let rt = shared(cx)?;
    rt.threads.made.set(rt.threads.made.get() | bit);
    Ok(())
}

struct Port {
    end: Option<Arc<End>>,
    receiving: bool,
    signal: Signal,
}

impl State {
    /// The state of a runtime that shares the groups `names`.
    pub(crate) fn new(names: GroupNames) -> State {
        State {
            names,
            ..State::default()
        }
    }

    /// The groups of BroadcastChannel, for a runtime that shares them.
    pub(super) fn names(&self) -> GroupNames {
        self.names.clone()
    }

    fn end(&self, id: u32) -> Option<Arc<End>> {
        self.ports.borrow().get(&id).and_then(|p| p.end.clone())
    }
}

/// `inner`: the JS array that the host functions have as closure data, with these entries.
#[derive(Clone, Copy)]
enum Slot {
    /// The keep table.
    K,
    /// An object with the private name of a port.
    Brand,
    /// `MessagePort.prototype`.
    Proto,
    /// Map: id ─► port.
    Ports,
    /// The functions of `lib/worker_io.js`.
    Init,
    Emit,
    Closed,
    Warn,
}

fn broken(cx: &mut Cx<'_>) -> Throw {
    cx.throw_type_error("ep9_rt: the keep table entry ep9:worker_io is broken")
}

fn slot<'s>(cx: &mut Cx<'s>, inner: Local<'s, JsObject>, at: Slot) -> JsResult<Local<'s>> {
    cx.get_index(inner, at as u64)
}

fn object<'s>(
    cx: &mut Cx<'s>,
    inner: Local<'s, JsObject>,
    at: Slot,
) -> JsResult<Local<'s, JsObject>> {
    match slot(cx, inner, at)?.as_object() {
        Some(o) => Ok(o),
        None => Err(broken(cx)),
    }
}

/// Calls a function of `lib/worker_io.js`.
fn call<'s>(
    cx: &mut Cx<'s>,
    inner: Local<'s, JsObject>,
    at: Slot,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let f = slot(cx, inner, at)?;
    if !cx.is_callable(f) {
        return Err(broken(cx));
    }
    cx.call(f, Local::undefined(), args)
}

/// `inner` from the closure data of a host function.
fn inner_of<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsObject>> {
    match cx.closure_data(args.callee()).as_object() {
        Some(o) => Ok(o),
        None => Err(broken(cx)),
    }
}

/// `inner` from `K` (a task of the loop); `None` while the record is not made.
fn inner_of_k<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let Some(record) = keep::mods_get(cx, k, RECORD)? else {
        return Ok(None);
    };
    match cx.get_v(record, "inner")?.as_object() {
        Some(o) => Ok(Some(o)),
        None => Err(broken(cx)),
    }
}

/// The private name of the ports.
fn brand<'s>(cx: &mut Cx<'s>, inner: Local<'s, JsObject>) -> JsResult<Local<'s, JsKey>> {
    let o = object(cx, inner, Slot::Brand)?;
    match cx.private_name(o) {
        Some(name) => Ok(name),
        None => Err(broken(cx)),
    }
}

/// The id of the port `v`; `None` for any other value (also for a proxy of a port).
fn port_id<'s>(cx: &mut Cx<'s>, name: Local<'s, JsKey>, v: Local<'s>) -> Option<u32> {
    let n = cx.private_get(v, name)?.as_number()?;
    Some(n as u32)
}

// ---- what the clone asks -------------------------------------------------------------------------

/// The marks and the brands that a serialization needs. An entry is `None` while nothing can have
/// the mark or the brand.
#[derive(Clone, Copy)]
pub(crate) struct Brands<'s> {
    /// [`State::made`] at the read.
    made: u8,
    port: Option<Local<'s, JsKey>>,
    untransferable: Option<Local<'s, JsObject>>,
    uncloneable: Option<Local<'s, JsObject>>,
    /// `isMessageEvent` of `lib/message_event.js`: node marks each MessageEvent as not cloneable.
    message_event: Option<Local<'s>>,
}

impl<'s> Brands<'s> {
    /// Reads the records of `K` that are made. `old`: a read before this one, good while no other
    /// record is made (a getter of the value can make one).
    pub(crate) fn read(
        cx: &mut Cx<'s>,
        k: Local<'s, JsObject>,
        old: Option<Brands<'s>>,
    ) -> JsResult<Brands<'s>> {
        let made = made_now();
        if let Some(old) = old
            && old.made == made
        {
            return Ok(old);
        }
        let has = |bit: u8| made & bit != 0;
        let port = match has(made::IO) {
            true => match inner_of_k(cx, k)? {
                Some(inner) => Some(brand(cx, inner)?),
                None => None,
            },
            false => None,
        };
        let events = match has(made::EVENTS) {
            true => keep::mods_get(cx, k, MESSAGE_EVENT)?,
            false => None,
        };
        let message_event = match events {
            Some(record) => {
                let f = cx.get_v(record, "isMessageEvent")?;
                if !cx.is_callable(f) {
                    return Err(broken(cx));
                }
                Some(f)
            }
            None => None,
        };
        let marks = match has(made::MARKS) {
            true => keep::mods_get(cx, k, MARKS)?,
            false => None,
        };
        let mut sets = [None, None];
        if let Some(marks) = marks {
            for (set, name) in sets.iter_mut().zip([UNTRANSFERABLE, UNCLONEABLE]) {
                *set = cx.get_v(marks, name)?.as_object();
            }
        }
        let [untransferable, uncloneable] = sets;
        Ok(Brands {
            made,
            port,
            untransferable,
            uncloneable,
            message_event,
        })
    }

    /// The handle id of the port `o`.
    pub(crate) fn port(&self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> Option<u32> {
        port_id(cx, self.port?, o.into())
    }

    pub(crate) fn is_untransferable(
        &self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
    ) -> JsResult<bool> {
        match self.untransferable {
            Some(set) => cx.collection_has(set, ObjectClass::WeakSet, o),
            None => Ok(false),
        }
    }

    /// The marks of `markAsUncloneable` are made, so any object can have one. Else only an object with a
    /// private element can be of interest: each brand is one.
    pub(crate) fn any_object() -> bool {
        made_now() & made::MARKS != 0
    }

    /// `markAsUncloneable(o)` ran, or `o` is a MessageEvent.
    pub(crate) fn is_uncloneable(&self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<bool> {
        if let Some(set) = self.uncloneable
            && cx.collection_has(set, ObjectClass::WeakSet, o)?
        {
            return Ok(true);
        }
        let Some(f) = self.message_event else {
            return Ok(false);
        };
        let r = cx.call(f, Local::undefined(), &[o.into()])?;
        Ok(cx.to_boolean(r))
    }
}

/// The port `id` is not closed, does not close and was not transferred (`!IsDetached()`).
pub(crate) fn is_open(cx: &mut Cx<'_>, id: u32) -> JsResult<bool> {
    let rt = shared(cx)?;
    Ok(rt.lp.handle_open(id) && rt.threads.end(id).is_some())
}

/// `TransferForMessaging`: the port `id` closes, and its end is the caller's now.
pub(crate) fn take_end(cx: &mut Cx<'_>, id: u32) -> JsResult<Option<Arc<End>>> {
    let rt = shared(cx)?;
    rt.lp.close_handle(id);
    let end = match rt.threads.ports.borrow_mut().get_mut(&id) {
        Some(p) => p.end.take(),
        None => None,
    };
    if let Some(end) = &end {
        end.detach();
    }
    Ok(end)
}

/// A JS array of a new port for each of `ends`; `None` if there is none.
pub(crate) fn open_ports<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    ends: Vec<Arc<End>>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    if ends.is_empty() {
        return Ok(None);
    }
    let Some(inner) = inner_of_k(cx, k)? else {
        return Err(broken(cx));
    };
    let list = cx.new_array();
    for (i, end) in (0u64..).zip(ends) {
        let port = new_port(cx, inner, end, true)?;
        cx.create_data_property_index_or_throw(list, i, port)?;
    }
    Ok(Some(list.into()))
}

/// Closes the ports of a message that could not be read: no JS code has them.
pub(crate) fn close_ports<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    ports: Local<'s, JsObject>,
) -> JsResult<()> {
    let Some(inner) = inner_of_k(cx, k)? else {
        return Err(broken(cx));
    };
    let name = brand(cx, inner)?;
    let rt = shared(cx)?;
    for i in 0..clone::array_len(cx, ports)? {
        let port = cx.get_index(ports, i)?;
        if let Some(id) = port_id(cx, name, port) {
            rt.lp.close_handle(id);
        }
    }
    Ok(())
}

// ---- ports ---------------------------------------------------------------------------------------

/// `MessagePort::New`: a port object for `end`, with a loop handle. `moved`: the end was in a transfer
/// list.
fn new_port<'s>(
    cx: &mut Cx<'s>,
    inner: Local<'s, JsObject>,
    end: Arc<End>,
    moved: bool,
) -> JsResult<Local<'s, JsObject>> {
    let rt = shared(cx)?;
    let Some((id, signal)) = rt.lp.open_handle() else {
        return Err(cx.throw_range_error("ep9_rt: no number is left for a new MessagePort"));
    };
    let port = Port {
        end: Some(Arc::clone(&end)),
        receiving: false,
        signal: signal.clone(),
    };
    rt.threads.ports.borrow_mut().insert(id, port);
    let name = brand(cx, inner)?;
    let proto = object(cx, inner, Slot::Proto)?;
    let key = Local::number(f64::from(id));
    let o = cx.new_private_object(proto, name, key);
    let ports = object(cx, inner, Slot::Ports)?;
    cx.collection_set(ports, ObjectClass::Map, key, o)?;
    if let Err(t) = call(cx, inner, Slot::Init, &[o.into()]) {
        rt.lp.close_handle(id);
        return Err(t);
    }
    end.attach(signal, moved);
    Ok(o)
}

/// `this` of a method of the prototype: the id of the port. V8's signature check refuses any other
/// value.
fn this_port<'s>(cx: &mut Cx<'s>, inner: Local<'s, JsObject>, this: Local<'s>) -> JsResult<u32> {
    let name = brand(cx, inner)?;
    match port_id(cx, name, this) {
        Some(id) => Ok(id),
        None => Err(cx.throw_type_error("Illegal invocation")),
    }
}

/// The handle id of a port that the first argument is (`stop`, `receive`).
fn arg_port<'s>(
    cx: &mut Cx<'s>,
    inner: Local<'s, JsObject>,
    args: &Args<'s>,
) -> JsResult<Option<u32>> {
    let name = brand(cx, inner)?;
    Ok(port_id(cx, name, args.get(0)))
}

/// `new MessagePort()`: never.
fn message_port<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let text = "Constructor cannot be called";
    let code = "ERR_CONSTRUCT_CALL_INVALID";
    Err(throw_code(cx, ErrorKind::TypeError, text, code))
}

/// `new MessageChannel()`.
fn message_channel<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(nt) = nt.as_object() else {
        let text = "Cannot call constructor without `new`";
        let code = "ERR_CONSTRUCT_CALL_REQUIRED";
        return Err(throw_code(cx, ErrorKind::TypeError, text, code));
    };
    let inner = inner_of(cx, &args)?;
    let proto = cx.get_prototype_from_constructor(nt, IntrinsicId::ObjectPrototype)?;
    let channel = cx.new_object_with_proto(proto);
    let [a, b] = End::pair();
    let port1 = new_port(cx, inner, a, false)?;
    let port2 = match new_port(cx, inner, b, false) {
        Ok(p) => p,
        Err(t) => {
            let name = brand(cx, inner)?;
            if let Some(id) = port_id(cx, name, port1.into()) {
                shared(cx)?.lp.close_handle(id);
            }
            return Err(t);
        }
    };
    cx.set(channel, "port1", port1, true)?;
    cx.set(channel, "port2", port2, true)?;
    Ok(channel.into())
}

/// `n.broadcast(name)`: a port in the group `name`.
fn host_broadcast<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let inner = inner_of(cx, &args)?;
    let name = cx.to_rust_string(args.get(0))?;
    let end = End::named(&shared(cx)?.threads.names, &name);
    Ok(new_port(cx, inner, end, false)?.into())
}

/// `port.postMessage(value, transfer)`.
fn post_message<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let inner = inner_of(cx, &args)?;
    let id = this_port(cx, inner, this)?;
    if args.is_empty() {
        let text = "Not enough arguments to MessagePort.postMessage";
        return Err(throw_code(
            cx,
            ErrorKind::TypeError,
            text,
            "ERR_MISSING_ARGS",
        ));
    }
    let list = transfer_list(cx, args.get(1))?;
    let rt = shared(cx)?;
    let open = rt.lp.handle_open(id);
    let k = object(cx, inner, Slot::K)?;
    // A closed port too: the errors and the transfer happen (the HTML standard).
    let parcel = clone::serialize(cx, k, args.get(0), list, Some(this))?;
    if !open {
        return Ok(Local::undefined());
    }
    let message = Message::new(parcel.wire, parcel.cargo);
    // (a getter of the value can have moved the port away)
    let Some(end) = rt.threads.end(id) else {
        return Ok(Local::boolean(true));
    };
    Ok(match end.dispatch(message) {
        Sent::Yes => Local::boolean(true),
        Sent::Nobody => Local::boolean(false),
        Sent::ToItself => {
            let text =
                "The target port was posted to itself, and the communication channel was lost";
            let text = cx.new_string(text)?;
            call(cx, inner, Slot::Warn, &[text.into()])?;
            Local::boolean(true)
        }
        // (BroadcastChannel throws then)
        Sent::TooMany => Local::undefined(),
    })
}

/// The second argument of `postMessage` (`GetTransferList`): undefined, null, an iterable, or an object
/// with an iterable `transfer`. A JS array of any values, or `None` for no list.
fn transfer_list<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Local<'s, JsObject>>> {
    if v.is_undefined_or_null() {
        return Ok(None);
    }
    let refuse = |cx: &mut Cx<'s>, text: &str| {
        let e = throw_code(cx, ErrorKind::TypeError, text, "ERR_INVALID_ARG_TYPE");
        Err(e)
    };
    let Some(o) = v.as_object() else {
        return refuse(cx, "Optional transferList argument must be an iterable");
    };
    if let Some(list) = read_iterable(cx, v)? {
        return Ok(Some(list));
    }
    let transfer = cx.get(o, "transfer")?;
    if transfer.is_undefined() {
        return Ok(None);
    }
    match read_iterable(cx, transfer)? {
        Some(list) => Ok(Some(list)),
        None => refuse(cx, "Optional options.transfer argument must be an iterable"),
    }
}

/// `ReadIterable`: the entries of an array by their index, else the steps of an iterator. `None` if `v`
/// is not iterable.
fn read_iterable<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Local<'s, JsObject>>> {
    let Some(o) = v.as_object() else {
        return Ok(None);
    };
    let list = cx.new_array();
    if !cx.is_proxy(o) && cx.is_array(o) {
        for i in 0..clone::array_len(cx, o)? {
            let e = cx.get_index(o, i)?;
            cx.create_data_property_index_or_throw(list, i, e)?;
        }
        return Ok(Some(list.into()));
    }
    let key = cx.well_known_symbol(ep9_vm::WellKnownSymbol::ITERATOR);
    let method = cx.get(o, key)?;
    if !cx.is_callable(method) {
        return Ok(None);
    }
    let Some(iterator) = cx.call(method, o, &[])?.as_object() else {
        return Ok(None);
    };
    let next = cx.get(iterator, "next")?;
    if !cx.is_callable(next) {
        return Ok(None);
    }
    let mut i: u64 = 0;
    loop {
        let Some(r) = cx.call(next, iterator, &[])?.as_object() else {
            return Ok(None);
        };
        let done = cx.get(r, "done")?;
        if cx.to_boolean(done) {
            return Ok(Some(list.into()));
        }
        let e = cx.get(r, "value")?;
        cx.create_data_property_index_or_throw(list, i, e)?;
        i += 1;
    }
}

/// `port.start()`.
fn start<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let inner = inner_of(cx, &args)?;
    let id = this_port(cx, inner, this)?;
    if let Some(p) = shared(cx)?.threads.ports.borrow_mut().get_mut(&id)
        && let Some(end) = &p.end
    {
        p.receiving = true;
        if end.waiting() > 0 {
            p.signal.send();
        }
    }
    Ok(Local::undefined())
}

/// `n.stop(port)`: the messages wait.
fn host_stop<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let inner = inner_of(cx, &args)?;
    if let Some(id) = arg_port(cx, inner, &args)?
        && let Some(p) = shared(cx)?.threads.ports.borrow_mut().get_mut(&id)
        && p.end.is_some()
    {
        p.receiving = false;
    }
    Ok(Local::undefined())
}

/// `io.isOpen(port)`: undefined for a value that is no port.
fn host_is_open<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let inner = inner_of(cx, &args)?;
    let Some(id) = arg_port(cx, inner, &args)? else {
        return Ok(Local::undefined());
    };
    let open = shared(cx)?.lp.handle_open(id);
    Ok(Local::boolean(open))
}

/// `HandleWrap::Close`.
fn close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let inner = inner_of(cx, &args)?;
    let id = this_port(cx, inner, this)?;
    shared(cx)?.lp.close_handle(id);
    Ok(Local::undefined())
}

fn port_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let inner = inner_of(cx, &args)?;
    let id = this_port(cx, inner, this)?;
    shared(cx)?.lp.set_handle_ref(id, true);
    Ok(Local::undefined())
}

fn port_unref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let inner = inner_of(cx, &args)?;
    let id = this_port(cx, inner, this)?;
    shared(cx)?.lp.set_handle_ref(id, false);
    Ok(Local::undefined())
}

/// `HandleWrap::HasRef`: undefined for a closed port.
fn has_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let inner = inner_of(cx, &args)?;
    let id = this_port(cx, inner, this)?;
    let refed = shared(cx)?.lp.handle_ref(id);
    Ok(refed.map_or(Local::undefined(), Local::boolean))
}

// ---- messages --------------------------------------------------------------------------------------

/// The start of `MessagePort::OnMessage` for the port `id`: how many letters this POLL takes at most.
pub(crate) fn limit(rt: &Shared, id: u32) -> usize {
    if !rt.lp.handle_open(id) {
        return 0;
    }
    match rt.threads.end(id) {
        Some(end) => end.waiting().max(MIN_LIMIT),
        None => 0,
    }
}

/// The next message of the port `id`. `None`: the pass ends (no letter, a port that does not receive,
/// a transferred port, or the other side has closed: then this port closes too).
pub(crate) fn next(rt: &Shared, id: u32) -> Option<Arc<Message>> {
    let (end, receiving) = {
        let ports = rt.threads.ports.borrow();
        let p = ports.get(&id)?;
        (p.end.clone()?, p.receiving)
    };
    match end.take(!receiving)? {
        Letter::Message(m) => Some(m),
        Letter::Close => {
            rt.lp.close_handle(id);
            None
        }
    }
}

/// [`next`] for a port that need not receive (node's `MessagePort::Drain`).
pub(super) fn next_forced(rt: &Shared, id: u32) -> Option<Arc<Message>> {
    let end = rt.threads.end(id)?;
    match end.take(false)? {
        Letter::Message(m) => Some(m),
        Letter::Close => {
            rt.lp.close_handle(id);
            None
        }
    }
}

/// The handle id of the port `v`; `None` for any other value.
pub(super) fn id_of<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    v: Local<'s>,
) -> JsResult<Option<u32>> {
    let Some(inner) = inner_of_k(cx, k)? else {
        return Err(broken(cx));
    };
    let name = brand(cx, inner)?;
    Ok(port_id(cx, name, v))
}

/// The value of the message `m`, with its ports and buffers made in this runtime.
pub(super) fn read_message<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    m: &Message,
) -> JsResult<Local<'s>> {
    get(cx, k, RECORD)?;
    let Some(inner) = inner_of_k(cx, k)? else {
        return Err(broken(cx));
    };
    Ok(open(cx, inner, m)?.0)
}

/// The rest of the messages of the port `id` comes in the next POLL (`TriggerAsync`).
pub(crate) fn again(rt: &Shared, id: u32) {
    if let Some(p) = rt.threads.ports.borrow().get(&id)
        && p.end.is_some()
    {
        p.signal.send();
    }
}

/// `Message::Deserialize`: the value, and the JS array of the transferred ports (undefined if the
/// message moved nothing).
fn open<'s>(
    cx: &mut Cx<'s>,
    inner: Local<'s, JsObject>,
    m: &Message,
) -> JsResult<(Local<'s>, Local<'s>)> {
    let k = object(cx, inner, Slot::K)?;
    let cargo = m.take_cargo();
    let ports = open_ports(cx, k, cargo.ends)?;
    let r = match clone::open_stores(cx, cargo.stores) {
        Ok(moved) => clone::read(cx, k, &m.wire.bytes, &m.wire.sabs, moved, ports),
        Err(t) => Err(t),
    };
    match (r, ports) {
        (Ok(v), Some(ports)) => Ok((v, ports.into())),
        (Ok(v), None) => Ok((v, Local::undefined())),
        (Err(t), ports) => {
            if let Some(ports) = ports {
                close_ports(cx, k, ports)?;
            }
            Err(t)
        }
    }
}

/// The callback of one message: the event 'message', or 'messageerror' if the message cannot be read.
/// `failed` is true then, and if the call throws: node leaves the other messages to the next POLL.
pub(crate) fn deliver<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: u32,
    m: &Message,
    failed: &Cell<bool>,
) -> JsResult<()> {
    failed.set(true);
    let Some(inner) = inner_of_k(cx, k)? else {
        return Err(broken(cx));
    };
    let ports = object(cx, inner, Slot::Ports)?;
    let key = Local::number(f64::from(id));
    let Some(port) = cx.collection_get(ports, ObjectClass::Map, key)? else {
        return Err(broken(cx));
    };
    match open(cx, inner, m) {
        Ok((value, ports)) => {
            call(cx, inner, Slot::Emit, &[port, value, ports])?;
            failed.set(false);
        }
        Err(t) => {
            let e = cx.catch_exception(t)?;
            let args = [port, e, Local::undefined(), Local::boolean(true)];
            call(cx, inner, Slot::Emit, &args)?;
        }
    }
    Ok(())
}

/// `n.receive(port)`: `{ message }` with the next message, undefined if there is none.
fn host_receive<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let inner = inner_of(cx, &args)?;
    let Some(id) = arg_port(cx, inner, &args)? else {
        let text = "The \"port\" argument must be a MessagePort instance";
        let code = "ERR_INVALID_ARG_TYPE";
        return Err(throw_code(cx, ErrorKind::TypeError, text, code));
    };
    let rt = shared(cx)?;
    let Some(end) = rt.threads.end(id) else {
        return Ok(Local::undefined());
    };
    match end.take(false) {
        Some(Letter::Message(m)) => {
            let (value, _) = open(cx, inner, &m)?;
            let o = cx.new_object();
            cx.create_data_property_or_throw(o, "message", value)?;
            Ok(o.into())
        }
        Some(Letter::Close) => {
            rt.lp.close_handle(id);
            Ok(Local::undefined())
        }
        None => Ok(Local::undefined()),
    }
}

/// `HandleWrap::OnClose`, before its callback: the port `id` is gone, and its end with it.
/// False: the handle is no port (a child process has handles too).
pub(crate) fn end_port(rt: &Shared, id: u32) -> bool {
    let Some(port) = rt.threads.ports.borrow_mut().remove(&id) else {
        return false;
    };
    if let Some(end) = port.end {
        end.detach();
    }
    true
}

/// The close callback of the port `id`: the event 'close'.
pub(crate) fn closed<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, id: u32) -> JsResult<()> {
    let Some(inner) = inner_of_k(cx, k)? else {
        return Err(broken(cx));
    };
    let ports = object(cx, inner, Slot::Ports)?;
    let key = Local::number(f64::from(id));
    let port = cx.collection_get(ports, ObjectClass::Map, key)?;
    cx.collection_delete(ports, ObjectClass::Map, key)?;
    if let Some(port) = port {
        call(cx, inner, Slot::Closed, &[port])?;
    }
    Ok(())
}

// ---- the marks --------------------------------------------------------------------------------------

/// The names of the 2 sets in `K.mods["ep9:transfer_marks"]`.
const UNTRANSFERABLE: &str = "untransferable";
const UNCLONEABLE: &str = "uncloneable";

/// Marks the object `v` (any other value: nothing).
fn mark<'s>(cx: &mut Cx<'s>, args: &Args<'s>, name: &str) -> JsResult<Local<'s>> {
    let v = args.get(0);
    if !v.is_object() {
        return Ok(Local::undefined());
    }
    let k = keep::of_callee(cx, args)?;
    let marks = match keep::mods_get(cx, k, MARKS)? {
        Some(m) => m,
        None => {
            let m = cx.new_object();
            for name in [UNTRANSFERABLE, UNCLONEABLE] {
                let set = cx.new_collection(Local::null(), ObjectClass::WeakSet);
                cx.create_data_property_or_throw(m, name, set)?;
            }
            keep::mods_set(cx, k, MARKS, m.into())?;
            m.into()
        }
    };
    let Some(set) = cx.get_v(marks, name)?.as_object() else {
        return Err(broken(cx));
    };
    cx.collection_set(set, ObjectClass::WeakSet, v, Local::undefined())?;
    set_made(cx, made::MARKS)?;
    // `ab.transfer()` refuses it too.
    if name == UNTRANSFERABLE && cx.is_array_buffer(v) {
        cx.make_undetachable(v)?;
    }
    Ok(Local::undefined())
}

/// `markAsUntransferable(v)`.
fn mark_untransferable<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    mark(cx, &args, UNTRANSFERABLE)
}

/// `markAsUncloneable(v)`.
fn mark_uncloneable<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    mark(cx, &args, UNCLONEABLE)
}

/// `isMarkedAsUntransferable(v)`.
fn is_marked_untransferable<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = keep::of_callee(cx, &args)?;
    let marked = match args.get(0).as_object() {
        // The pool of `Buffer` has no mark in the set, only the key.
        Some(o) => cx.is_undetachable(o) || Brands::read(cx, k, None)?.is_untransferable(cx, o)?,
        None => false,
    };
    Ok(Local::boolean(marked))
}

// ---- the records -------------------------------------------------------------------------------------

/// Makes `K.mods["ep9:worker_io"]`: `{ MessagePort, MessageChannel, BroadcastChannel,
/// receiveMessageOnPort, setupPortReferencing, isOpen, inner }`.
pub(crate) fn make_io<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let inner: Local<'s, JsObject> = cx.new_array().into();
    let put = |cx: &mut Cx<'s>, at: Slot, v: Local<'s>| {
        cx.create_data_property_index_or_throw(inner, at as u64, v)
    };
    put(cx, Slot::K, k.into())?;
    let name = cx.new_private_name("#port");
    let plain = cx.new_object();
    let sample = cx.new_private_object(plain, name, Local::undefined());
    put(cx, Slot::Brand, sample.into())?;
    let ports = cx.new_collection(Local::null(), ObjectClass::Map);
    put(cx, Slot::Ports, ports.into())?;

    // The two classes, with the keys of their prototypes in node's order.
    let methods: [(&str, u32, HostFn); 2] = [("postMessage", 0, post_message), ("start", 0, start)];
    let proto = object_of(cx, &methods, inner.into())?;
    put(cx, Slot::Proto, proto.into())?;
    let port_class = cx.new_builtin_constructor(message_port, "MessagePort", 0, inner, proto);
    let plain = cx.new_object();
    let channel_class =
        cx.new_builtin_constructor(message_channel, "MessageChannel", 0, inner, plain);
    for (proto, class) in [(proto, port_class), (plain, channel_class)] {
        let hidden = PropertyDescriptor::data(class.into(), true, false, true);
        cx.define_property_or_throw(proto, "constructor", hidden)?;
    }

    // The host functions of lib/worker_io.js.
    let table: [(&str, u32, HostFn); 7] = [
        ("ref", 0, port_ref),
        ("unref", 0, port_unref),
        ("hasRef", 0, has_ref),
        ("close", 0, close),
        ("stop", 1, host_stop),
        ("receive", 1, host_receive),
        ("broadcast", 1, host_broadcast),
    ];
    let n = object_of(cx, &table, inner.into())?;
    let with_k: [(&str, u32, HostFn); 3] = [
        ("load", 1, host_load),
        ("errors", 0, event_target::host_errors),
        ("process", 0, event_target::host_process),
    ];
    let more = object_of(cx, &with_k, k.into())?;
    for (name, ..) in with_k {
        let f = cx.get(more, name)?;
        cx.create_data_property_or_throw(n, name, f)?;
    }
    let inspect = cx.new_builtin_closure(util::util_inspect, "inspect", 2, Local::undefined());
    cx.create_data_property_or_throw(n, "inspect", inspect)?;
    cx.create_data_property_or_throw(n, "MessagePort", port_class)?;
    let f = run_lib(
        cx,
        "node:internal/worker/io",
        include_str!("lib/worker_io.js"),
    )?;
    let made = cx.call(f, Local::undefined(), &[n.into()])?;
    for (at, name) in [
        (Slot::Init, "init"),
        (Slot::Emit, "emit"),
        (Slot::Closed, "closed"),
        (Slot::Warn, "warn"),
    ] {
        let f = cx.get_v(made, name)?;
        put(cx, at, f)?;
    }
    let record = cx.new_object();
    cx.create_data_property_or_throw(record, "MessagePort", port_class)?;
    cx.create_data_property_or_throw(record, "MessageChannel", channel_class)?;
    for name in [
        "BroadcastChannel",
        "receiveMessageOnPort",
        "setupPortReferencing",
    ] {
        let v = cx.get_v(made, name)?;
        cx.create_data_property_or_throw(record, name, v)?;
    }
    let is_open = cx.new_builtin_closure(host_is_open, "isOpen", 1, inner);
    cx.create_data_property_or_throw(record, "isOpen", is_open)?;
    cx.create_data_property_or_throw(record, "inner", inner)?;
    set_made(cx, made::IO)?;
    // The class MessageEvent takes a port as `source` and in `ports`.
    if let Some(events) = keep::mods_get(cx, k, MESSAGE_EVENT)? {
        set_message_port(cx, events, record.into())?;
    }
    Ok(record.into())
}

/// Tells the record of `lib/message_event.js` the class MessagePort, if it is made.
pub(super) fn link_message_event<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    events: Local<'s>,
) -> JsResult<()> {
    set_made(cx, made::EVENTS)?;
    match keep::mods_get(cx, k, RECORD)? {
        Some(record) => set_message_port(cx, events, record),
        None => Ok(()),
    }
}

fn set_message_port<'s>(cx: &mut Cx<'s>, events: Local<'s>, record: Local<'s>) -> JsResult<()> {
    let class = cx.get_v(record, "MessagePort")?;
    let f = cx.get_v(events, "setMessagePort")?;
    if !cx.is_callable(f) {
        return Err(broken(cx));
    }
    cx.call(f, Local::undefined(), &[class])?;
    Ok(())
}

/// Makes the exports of `node:worker_threads`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let table: [(&str, u32, HostFn); 6] = [
        ("load", 1, host_load),
        ("errors", 0, event_target::host_errors),
        ("self", 0, super::worker::host_self),
        ("markAsUntransferable", 1, mark_untransferable),
        ("markAsUncloneable", 1, mark_uncloneable),
        ("isMarkedAsUntransferable", 1, is_marked_untransferable),
    ];
    let n = object_of(cx, &table, k.into())?;
    let io = get(cx, k, RECORD)?;
    let f = run_lib(
        cx,
        "node:worker_threads",
        include_str!("lib/worker_threads.js"),
    )?;
    cx.call(f, Local::undefined(), &[io, n.into()])
}

fn global_message_channel<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    global_value(cx, &args, "MessageChannel", RECORD)
}

fn global_message_port<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    global_value(cx, &args, "MessagePort", RECORD)
}

fn global_broadcast_channel<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    global_value(cx, &args, "BroadcastChannel", RECORD)
}
