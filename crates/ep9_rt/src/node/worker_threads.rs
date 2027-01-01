//! `node:worker_threads`: MessageChannel, MessagePort, BroadcastChannel (also the lazy globals of these
//! names), `receiveMessageOnPort`, and the marks of `markAsUntransferable` and `markAsUncloneable`. The
//! class Worker and what a worker knows of itself are in `node/worker.rs`.
//!
//! ```text
//!  K.mods["ep9:worker_io"]         worker_threads/io.rs (node's lib/internal/worker/io.js in Rust) on
//!                                  the functions here
//!  K.mods["node:worker_threads"]   the exports of the module (HostTable + crate::flow in this file)
//!  K.mods["ep9:transfer_marks"]    { untransferable, uncloneable }: 2 WeakSets, made by the first mark
//!
//!  port object ─ private field: the id of its loop handle ─► State::ports (Rust) ─► Arc<End>
//!       ▲                                                     (crate::port: the queue)
//!       └─ Io::Ports: Map id ─► the object, until the handle is closed (node's HandleWrap)
//!
//!  a.postMessage(v, list) ─► clone::serialize ─► End::dispatch ─► the other End ─► its Signal
//!  POLL: Task::Wake(id) ─► VmHost::messages (turn.rs): at most max(waiting, 1000) messages,
//!        each one a callback with its drain: next() ─► deliver() ─► io::emit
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
//! One difference from node: `receiveMessageOnPort` of a port that was transferred in the same tick gives
//! undefined (node's process ends there).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod io;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::Arc;

use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, HostTable, IntrinsicId, JsKey, JsObject, JsResult, Local,
    ObjectClass, PropAttrs, Throw, WellKnownSymbol,
};

use super::async_hooks::scope::{self, Held};
use super::errors::{self, Code, validate};
use super::event_target::data::{Data, Item};
use super::event_target::{LazyGlobal, MESSAGE_EVENT, fail, js, lazy_names};
use super::message_event;
use super::{get, global_value, shared, throw_code};
use crate::clone;
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::keep;
use crate::loop_::Signal;
use crate::port::{End, GroupNames, Letter, Message, Sent};
use crate::state::{self, Shared};

/// The `K.mods` key of the record of `io.rs`. Not a module id.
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

/// The bits of [`State::made`]: `io.rs`, `message_event.rs`, marks, MessageEvent fallback WeakMap,
/// and `DOMException`.
mod made {
    pub(super) const IO: u8 = 1;
    pub(super) const EVENTS: u8 = 2;
    pub(super) const MARKS: u8 = 4;
    pub(super) const EVENTS_FALLBACK: u8 = 8;
    pub(super) const DOM: u8 = 16;
}

fn made_now() -> u8 {
    state::current().map_or(0, |rt| rt.threads.made.get())
}

fn set_made(cx: &mut Cx<'_>, bit: u8) -> JsResult<()> {
    let rt = shared(cx)?;
    rt.threads.made.set(rt.threads.made.get() | bit);
    Ok(())
}

/// Records that `message_event.rs` stored a fallback WeakMap brand on a non-extensible/Proxy object
/// so `clone/write.rs` checks `is_uncloneable` even on objects without private elements.
pub(super) fn mark_message_event_fallback(cx: &mut Cx<'_>) -> JsResult<()> {
    set_made(cx, made::EVENTS_FALLBACK)
}

/// Records that `DOMException` has been instantiated in this runtime.
pub(crate) fn mark_dom_exception_made(cx: &mut Cx<'_>) -> JsResult<()> {
    set_made(cx, made::DOM)
}

/// True if `DOMException` has been made in this runtime (one bit read, no `K.mods` lookup).
#[inline]
pub(crate) fn dom_exception_made() -> bool {
    made_now() & made::DOM != 0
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

/// The items of the record that the functions of the ports have as their closure data ([`Data`]).
#[derive(Clone, Copy)]
enum Io {
    /// The keep table.
    K,
    /// The record of the event classes.
    Events,
    /// The private name of a port: its value is the id of the handle.
    PortName,
    /// Map: id ─► port.
    Ports,
    PortClass,
    PortProto,
    /// The functions that are C++ in node: no stack trace names them.
    FnPost,
    FnStart,
    FnRef,
    FnUnref,
    // symbols
    CreateEvent,
    OnInit,
    HandleOnClose,
    Receiving,
    Type,
    Name,
    Handle,
    OnMessage,
    OnMessageError,
    /// `onMessageEvent` of BroadcastChannel, one for each type.
    PassOn,
    PassOnError,
    // classes and functions that are made or read at their first use
    CloseEvent,
    PlainEvent,
    /// How many items a record has.
    Len,
}

impl Item for Io {
    #[inline(always)]
    fn at(self) -> u64 {
        self as u64
    }
}

fn broken(cx: &mut Cx<'_>) -> Throw {
    cx.throw_type_error("ep9_rt: the keep table entry ep9:worker_io is broken")
}

/// The items from `K` (a task of the loop); `None` while the record is not made.
fn io_of_k<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Option<Data<'s>>> {
    let Some(record) = keep::mods_get(cx, k, RECORD)? else {
        return Ok(None);
    };
    let f = cx.get_v(record, "isOpen")?.as_function();
    let data = f
        .filter(|f| cx.runs_host(*f, host_is_open))
        .and_then(|f| Data::from(cx.closure_data(f)));
    match data {
        Some(io) => Ok(Some(io)),
        None => Err(broken(cx)),
    }
}

/// The private name of the ports.
#[inline]
fn brand<'s>(cx: &mut Cx<'s>, io: Data<'s>) -> JsResult<Local<'s, JsKey>> {
    io.key(cx, Io::PortName)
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
    /// `message_event.rs` record data: node marks each MessageEvent as not cloneable.
    message_event: Option<Data<'s>>,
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
            true => match io_of_k(cx, k)? {
                Some(io) => Some(brand(cx, io)?),
                None => None,
            },
            false => None,
        };
        let message_event = match has(made::EVENTS) {
            true => message_event::brand_of(cx, k)?,
            false => None,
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

    /// The marks of `markAsUncloneable` or a MessageEvent fallback WeakMap are populated, so any
    /// object can carry an uncloneable brand even without a private element.
    pub(crate) fn any_object() -> bool {
        made_now() & (made::MARKS | made::EVENTS_FALLBACK) != 0
    }

    /// `markAsUncloneable(o)` ran, or `o` is a MessageEvent.
    pub(crate) fn is_uncloneable(&self, cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<bool> {
        if let Some(set) = self.uncloneable
            && cx.collection_has(set, ObjectClass::WeakSet, o)?
        {
            return Ok(true);
        }
        let Some(me) = self.message_event else {
            return Ok(false);
        };
        message_event::is_brand(cx, me, o)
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
    let Some(io) = io_of_k(cx, k)? else {
        return Err(broken(cx));
    };
    let list = cx.new_array();
    for (i, end) in (0u64..).zip(ends) {
        let port = new_port(cx, io, end, true)?;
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
    let Some(io) = io_of_k(cx, k)? else {
        return Err(broken(cx));
    };
    let name = brand(cx, io)?;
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
    io: Data<'s>,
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
    let name = brand(cx, io)?;
    let proto = io.object(cx, Io::PortProto)?;
    let key = Local::number(f64::from(id));
    let o = cx.new_private_object(proto, name, key);
    let ports = io.object(cx, Io::Ports)?;
    cx.collection_set(ports, ObjectClass::Map, key, o)?;
    scope::hold(cx, Held::Handle(id), "MESSAGEPORT", o)?;
    if let Err(t) = io::init(cx, io, o.into()) {
        rt.lp.close_handle(id);
        return Err(t);
    }
    end.attach(signal, moved);
    Ok(o)
}

/// `this` of a method of the prototype: the id of the port. V8's signature check refuses any other
/// value.
fn this_port<'s>(cx: &mut Cx<'s>, io: Data<'s>, this: Local<'s>) -> JsResult<u32> {
    let name = brand(cx, io)?;
    match port_id(cx, name, this) {
        Some(id) => Ok(id),
        None => Err(cx.throw_type_error("Illegal invocation")),
    }
}

/// `new MessagePort()`: never.
fn message_port<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let text = "Constructor cannot be called";
    let code = "ERR_CONSTRUCT_CALL_INVALID";
    let t = throw_code(cx, ErrorKind::TypeError, text, code);
    Err(fail::without_frame(cx, &args, t))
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
        let t = throw_code(cx, ErrorKind::TypeError, text, code);
        return Err(fail::without_frame(cx, &args, t));
    };
    let io = Data::of(cx, &args)?;
    let proto = cx.get_prototype_from_constructor(nt, IntrinsicId::ObjectPrototype)?;
    let channel = cx.new_object_with_proto(proto);
    let [a, b] = End::pair();
    let port1 = new_port(cx, io, a, false)?;
    let port2 = match new_port(cx, io, b, false) {
        Ok(p) => p,
        Err(t) => {
            let name = brand(cx, io)?;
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

/// A port in the group `name` of BroadcastChannel.
fn broadcast<'s>(cx: &mut Cx<'s>, io: Data<'s>, name: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let name = cx.to_rust_string(name)?;
    let end = End::named(&shared(cx)?.threads.names, &name);
    new_port(cx, io, end, false)
}

/// `port.postMessage(value, transfer)`.
fn post_message<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let io = Data::of(cx, &args)?;
    let id = this_port(cx, io, this)?;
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
    let k = io.object(cx, Io::K)?;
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
            io::warn(cx, k, text)?;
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
    let Some(iterator) = js::call(cx, method, o.into(), &[])?.as_object() else {
        return Ok(None);
    };
    let next = cx.get(iterator, "next")?;
    if !cx.is_callable(next) {
        return Ok(None);
    }
    let mut i: u64 = 0;
    loop {
        let Some(r) = js::call(cx, next, iterator.into(), &[])?.as_object() else {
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
    let io = Data::of(cx, &args)?;
    start_port(cx, io, this)?;
    Ok(Local::undefined())
}

/// Its steps.
fn start_port<'s>(cx: &mut Cx<'s>, io: Data<'s>, port: Local<'s>) -> JsResult<()> {
    let id = this_port(cx, io, port)?;
    if let Some(p) = shared(cx)?.threads.ports.borrow_mut().get_mut(&id)
        && let Some(end) = &p.end
    {
        p.receiving = true;
        if end.waiting() > 0 {
            p.signal.send();
        }
    }
    Ok(())
}

/// The messages of `port` wait (node's `stopMessagePort`).
fn stop<'s>(cx: &mut Cx<'s>, io: Data<'s>, port: Local<'s>) -> JsResult<()> {
    let name = brand(cx, io)?;
    if let Some(id) = port_id(cx, name, port)
        && let Some(p) = shared(cx)?.threads.ports.borrow_mut().get_mut(&id)
        && p.end.is_some()
    {
        p.receiving = false;
    }
    Ok(())
}

/// `io.isOpen(port)`: undefined for a value that is no port.
fn host_is_open<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let io = Data::of(cx, &args)?;
    let name = brand(cx, io)?;
    let Some(id) = port_id(cx, name, args.get(0)) else {
        return Ok(Local::undefined());
    };
    let open = shared(cx)?.lp.handle_open(id);
    Ok(Local::boolean(open))
}

/// `HandleWrap::Close`.
fn close<'s>(cx: &mut Cx<'s>, io: Data<'s>, port: Local<'s>) -> JsResult<()> {
    let id = this_port(cx, io, port)?;
    shared(cx)?.lp.close_handle(id);
    Ok(())
}

/// `HandleWrap::Ref` and `Unref`.
fn set_ref<'s>(cx: &mut Cx<'s>, io: Data<'s>, port: Local<'s>, on: bool) -> JsResult<()> {
    let id = this_port(cx, io, port)?;
    shared(cx)?.lp.set_handle_ref(id, on);
    Ok(())
}

/// `port.ref()` and `port.unref()`.
fn host_ref<'s, const ON: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let io = Data::of(cx, &args)?;
    set_ref(cx, io, this, ON)?;
    Ok(Local::undefined())
}

/// `HandleWrap::HasRef`: `None` for a closed port.
fn has_ref<'s>(cx: &mut Cx<'s>, io: Data<'s>, port: Local<'s>) -> JsResult<Option<bool>> {
    let id = this_port(cx, io, port)?;
    Ok(shared(cx)?.lp.handle_ref(id))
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
    let Some(io) = io_of_k(cx, k)? else {
        return Err(broken(cx));
    };
    let name = brand(cx, io)?;
    Ok(port_id(cx, name, v))
}

/// The value of the message `m`, with its ports and buffers made in this runtime.
pub(super) fn read_message<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    m: &Message,
) -> JsResult<Local<'s>> {
    get(cx, k, RECORD)?;
    let Some(io) = io_of_k(cx, k)? else {
        return Err(broken(cx));
    };
    Ok(open(cx, io, m)?.0)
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
fn open<'s>(cx: &mut Cx<'s>, io: Data<'s>, m: &Message) -> JsResult<(Local<'s>, Local<'s>)> {
    let k = io.object(cx, Io::K)?;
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
    let Some(io) = io_of_k(cx, k)? else {
        return Err(broken(cx));
    };
    let ports = io.object(cx, Io::Ports)?;
    let key = Local::number(f64::from(id));
    let Some(port) = cx.collection_get(ports, ObjectClass::Map, key)? else {
        return Err(broken(cx));
    };
    scope::run_held(cx, Held::Handle(id), |cx| {
        match open(cx, io, m) {
            Ok((value, ports)) => {
                io::emit(cx, io, port, (value, ports), false)?;
                failed.set(false);
            }
            Err(t) => {
                let e = cx.catch_exception(t)?;
                io::emit(cx, io, port, (e, Local::undefined()), true)?;
            }
        }
        Ok(())
    })
}

/// node's `receiveMessageOnPort` of src/node_messaging.cc: `{ message }` with the next message, undefined if
/// there is none.
fn receive<'s>(cx: &mut Cx<'s>, io: Data<'s>, port: Local<'s>) -> JsResult<Local<'s>> {
    let name = brand(cx, io)?;
    let Some(id) = port_id(cx, name, port) else {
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
            let (value, _) = open(cx, io, &m)?;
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
    let Some(io) = io_of_k(cx, k)? else {
        return Err(broken(cx));
    };
    let ports = io.object(cx, Io::Ports)?;
    let key = Local::number(f64::from(id));
    let port = cx.collection_get(ports, ObjectClass::Map, key)?;
    cx.collection_delete(ports, ObjectClass::Map, key)?;
    if let Some(port) = port {
        scope::run_held(cx, Held::Handle(id), |cx| {
            scope::let_go(cx, Held::Handle(id));
            io::closed(cx, io, port)
        })?;
    }
    Ok(())
}

// ---- the marks --------------------------------------------------------------------------------------

/// The names of the 2 sets in `K.mods["ep9:transfer_marks"]`.
const UNTRANSFERABLE: &str = "untransferable";
const UNCLONEABLE: &str = "uncloneable";

/// Marks the object `v` (any other value: nothing).
fn mark<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, v: Local<'s>, name: &str) -> JsResult<()> {
    if !v.is_object() {
        return Ok(());
    }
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
    Ok(())
}

/// `markAsUntransferable(v)`.
fn mark_untransferable<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, nt)?;
    let wt = Data::of(cx, &args)?;
    let k = wt.object(cx, Wt::K)?;
    mark(cx, k, args.get(0), UNTRANSFERABLE)?;
    Ok(js::made(this, nt, Local::undefined()))
}

/// `markAsUncloneable(v)`.
fn mark_uncloneable<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, nt)?;
    let wt = Data::of(cx, &args)?;
    let k = wt.object(cx, Wt::K)?;
    mark(cx, k, args.get(0), UNCLONEABLE)?;
    Ok(js::made(this, nt, Local::undefined()))
}

/// `isMarkedAsUntransferable(v)`.
fn is_marked_untransferable<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, nt)?;
    let wt = Data::of(cx, &args)?;
    let k = wt.object(cx, Wt::K)?;
    let marked = match args.get(0).as_object() {
        // The pool of `Buffer` has no mark in the set, only the key.
        Some(o) => cx.is_undetachable(o) || Brands::read(cx, k, None)?.is_untransferable(cx, o)?,
        None => false,
    };
    Ok(js::made(this, nt, Local::boolean(marked)))
}

// ---- the module exports (node:worker_threads) -------------------------------------------------------

/// The file that a stack trace names for `node:worker_threads` exports.
const WT_FILE: &str = "node:worker_threads";

/// Items of the `node:worker_threads` module record ([`Data`]).
#[derive(Clone, Copy)]
enum Wt {
    K,
    WorkerData,
    IsMainThread,
    MessagePort,
    MessageChannel,
    ReceiveMessageOnPort,
    ResourceLimits,
    ThreadId,
    ThreadName,
    ShareEnv,
    Worker,
    ParentPort,
    InitialWorkerData,
    BroadcastChannel,
    Locks,
    Len,
}

impl Item for Wt {
    #[inline(always)]
    fn at(self) -> u64 {
        self as u64
    }
}

#[cold]
#[inline(never)]
fn unbuilt(cx: &mut Cx<'_>, name: &str) -> Throw {
    let args = [name];
    errors::throw_with(cx, Code::MethodNotImplemented, &args)
}

fn lock_manager_table(t: &mut HostTable) {
    t.file(WT_FILE);
    t.class("LockManager", 0, new_lock_manager);
    t.method("request", 2, lock_request).enumerable();
    t.method("query", 0, lock_query).enumerable();
    t.text(WellKnownSymbol::TO_STRING_TAG, "LockManager");
}

fn new_lock_manager<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if nt.is_undefined() {
        return Err(fail::no_new(cx, &args, "LockManager"));
    }
    Err(fail::illegal_constructor(cx))
}

fn lock_request<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(flow::promise_of(cx, |cx| Err(unbuilt(cx, "locks.request()")))?.into())
}

fn lock_query<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(flow::promise_of(cx, |cx| Err(unbuilt(cx, "locks.query()")))?.into())
}

/// `setEnvironmentData(key, value)`.
fn set_environment_data<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, nt)?;
    let wt = Data::of(cx, &args)?;
    let Some(wk) = Data::from(wt.item(cx, Wt::WorkerData)) else {
        return Err(broken(cx));
    };
    super::worker::set_environment_data_on(cx, wk, args.get(0), args.get(1))?;
    Ok(js::made(this, nt, Local::undefined()))
}

/// `getEnvironmentData(key)`.
fn get_environment_data<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, nt)?;
    let wt = Data::of(cx, &args)?;
    let Some(wk) = Data::from(wt.item(cx, Wt::WorkerData)) else {
        return Err(broken(cx));
    };
    let val = super::worker::get_environment_data_on(cx, wk, args.get(0))?;
    Ok(js::made(this, nt, val))
}

/// `async function postMessageToThread(id, value, transferList, timeout)` (node's
/// `lib/internal/worker/messaging.js` for a single-thread process; throws `ERR_METHOD_NOT_IMPLEMENTED`
/// when another thread exists).
struct PostMessageToThread;

impl Flow for PostMessageToThread {
    fn step<'s>(
        cx: &mut Cx<'s>,
        state: FlowState<'s>,
        at: u32,
        got: Got<'s>,
    ) -> JsResult<Next<'s>> {
        match at {
            0 => {
                let id = state.get(cx, 0);
                let transfer_list = state.get(cx, 1);
                let mut timeout = state.get(cx, 2);
                let Some(wt) = Data::from(state.get(cx, 3)) else {
                    return Err(broken(cx));
                };
                if transfer_list.is_number() && timeout.is_undefined() {
                    timeout = transfer_list;
                }
                if !timeout.is_undefined() {
                    validate::number(cx, timeout, "timeout".into(), Some(0.0), None)?;
                }
                let thread_id = wt.item(cx, Wt::ThreadId);
                if id.is_number() && id.as_number() == thread_id.as_number() {
                    return Err(errors::throw_with(cx, Code::WorkerMessagingSameThread, &[]));
                }
                let is_main = wt.item(cx, Wt::IsMainThread).as_bool().unwrap_or(true);
                let has_workers = match Data::from(wt.item(cx, Wt::WorkerData)) {
                    Some(wk) => super::worker::has_workers(cx, wk),
                    None => false,
                };
                if !is_main || has_workers {
                    return Err(unbuilt(cx, "postMessageToThread()"));
                }
                Ok(flow::wait(Local::undefined(), 1))
            }
            _ => {
                got.value(cx)?;
                Err(errors::throw_with(cx, Code::WorkerMessagingFailed, &[]))
            }
        }
    }
}

fn post_message_to_thread<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wt = Data::of(cx, &args)?;
    let items = [args.get(0), args.get(2), args.get(3), wt.value()];
    Ok(flow::start::<PostMessageToThread>(cx, (args.callee(), this), &items)?.into())
}

/// The checks of `MessagePort::MoveToContext` (`src/node_messaging.cc`); the move is not built.
fn move_message_port_to_context<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wt = Data::of(cx, &args)?;
    let k = wt.object(cx, Wt::K)?;
    let port = args.get(0);
    let sandbox = args.get(1);
    let Some(io) = io_of_k(cx, k)? else {
        return Err(broken(cx));
    };
    let name = brand(cx, io)?;
    let Some(id) = port_id(cx, name, port) else {
        return Err(throw_code(
            cx,
            ErrorKind::TypeError,
            "The \"port\" argument must be a MessagePort instance",
            "ERR_INVALID_ARG_TYPE",
        ));
    };
    if !shared(cx)?.lp.handle_open(id) {
        return Err(errors::throw_with(cx, Code::ClosedMessagePort, &[]));
    }
    if !sandbox.is_object() || sandbox.is_callable() {
        return Err(throw_code(
            cx,
            ErrorKind::TypeError,
            "Invalid context argument",
            "ERR_INVALID_ARG_TYPE",
        ));
    }
    let vm = get(cx, k, "node:vm")?;
    let is_ctx = js::get(cx, vm, "isContext")?;
    let is_ctx_val = js::call(cx, is_ctx, vm, &[sandbox])?;
    if !cx.to_boolean(is_ctx_val) {
        return Err(throw_code(
            cx,
            ErrorKind::TypeError,
            "Invalid context argument",
            "ERR_INVALID_ARG_TYPE",
        ));
    }
    Err(unbuilt(cx, "moveMessagePortToContext()"))
}

fn exports_table(t: &mut HostTable) {
    t.file(WT_FILE);
    t.boolean("isInternalThread", false).attrs(PropAttrs {
        writable: true,
        enumerable: true,
        configurable: true,
    });
    t.item("isMainThread", Wt::IsMainThread as u32).enumerable();
    t.item("MessagePort", Wt::MessagePort as u32).enumerable();
    t.item("MessageChannel", Wt::MessageChannel as u32)
        .enumerable();
    t.method("markAsUncloneable", 1, mark_uncloneable)
        .enumerable()
        .constructs();
    t.method("markAsUntransferable", 1, mark_untransferable)
        .enumerable()
        .constructs();
    t.method("isMarkedAsUntransferable", 1, is_marked_untransferable)
        .enumerable()
        .constructs();
    t.method("moveMessagePortToContext", 0, move_message_port_to_context)
        .enumerable();
    t.item("receiveMessageOnPort", Wt::ReceiveMessageOnPort as u32)
        .enumerable();
    t.item("resourceLimits", Wt::ResourceLimits as u32)
        .enumerable();
    t.method("postMessageToThread", 4, post_message_to_thread)
        .enumerable();
    t.item("threadId", Wt::ThreadId as u32).enumerable();
    t.item("threadName", Wt::ThreadName as u32).enumerable();
    t.item("SHARE_ENV", Wt::ShareEnv as u32).enumerable();
    t.item("Worker", Wt::Worker as u32).enumerable();
    t.item("parentPort", Wt::ParentPort as u32).enumerable();
    t.item("workerData", Wt::InitialWorkerData as u32)
        .enumerable();
    t.item("BroadcastChannel", Wt::BroadcastChannel as u32)
        .enumerable();
    t.method("setEnvironmentData", 2, set_environment_data)
        .enumerable()
        .constructs();
    t.method("getEnvironmentData", 1, get_environment_data)
        .enumerable()
        .constructs();
    t.item("locks", Wt::Locks as u32).enumerable();
}

// ---- the records -------------------------------------------------------------------------------------

/// Makes `K.mods["ep9:worker_io"]`: `{ MessagePort, MessageChannel, BroadcastChannel,
/// receiveMessageOnPort, setupPortReferencing, isOpen, ports }`. `ports` is the Map of the open ports, for a
/// test that counts them.
pub(crate) fn make_io<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let io = Data::make::<{ Io::Len as usize }>(cx);
    io.put(cx, Io::K, k)?;
    let name = cx.new_private_name("#port");
    io.put(cx, Io::PortName, name.value())?;
    let ports = cx.new_collection(Local::null(), ObjectClass::Map);
    io.put(cx, Io::Ports, ports)?;
    let native: [(Io, &str, HostFn); 4] = [
        (Io::FnPost, "postMessage", post_message),
        (Io::FnStart, "start", start),
        (Io::FnRef, "ref", host_ref::<true>),
        (Io::FnUnref, "unref", host_ref::<false>),
    ];
    for (at, name, f) in native {
        let f = cx.new_builtin_closure(f, name, 0, io.value());
        io.put(cx, at, f)?;
    }
    let record = io::make(cx, k, io)?;
    cx.create_data_property_or_throw(record, "ports", ports)?;
    set_made(cx, made::IO)?;
    // The class MessageEvent takes a port as `source` and in `ports`.
    if let Some(events) = keep::mods_get(cx, k, MESSAGE_EVENT)? {
        set_message_port(cx, events, record.into())?;
    }
    Ok(record.into())
}

/// Tells the record of `message_event.rs` the class MessagePort, if it is made.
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
    message_event::set_port_class(cx, events, class)
}

/// Makes the exports of `node:worker_threads`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let io_rec = get(cx, k, RECORD)?;
    let wk = super::worker::data_of(cx, k)?;
    let (worker_class, share_env) = super::worker::exports_of(cx, wk);
    let self_info = super::worker::take_self(cx, k)?;

    let (is_main, thread_id, thread_name, resource_limits, parent_port, worker_data): (
        bool,
        Local<'s>,
        Local<'s>,
        Local<'s>,
        Local<'s>,
        Local<'s>,
    ) = match self_info {
        Some(info) => {
            super::worker::assign_environment_data(cx, wk, info.environment_data)?;
            let limits = super::worker::make_resource_limits(cx, wk, info.limits)?;
            let name = cx.new_string(&info.thread_name)?;
            (
                false,
                Local::number(f64::from(info.thread_id)),
                name.into(),
                limits.into(),
                info.public_port,
                info.worker_data,
            )
        }
        None => (
            true,
            Local::int32(0),
            cx.new_string("")?.into(),
            cx.new_object().into(),
            Local::null(),
            Local::null(),
        ),
    };

    let wt = Data::make::<{ Wt::Len as usize }>(cx);
    wt.put(cx, Wt::K, k)?;
    wt.put(cx, Wt::WorkerData, wk.value())?;
    wt.put(cx, Wt::IsMainThread, Local::boolean(is_main))?;
    let message_port = cx.get_v(io_rec, "MessagePort")?;
    wt.put(cx, Wt::MessagePort, message_port)?;
    let message_channel = cx.get_v(io_rec, "MessageChannel")?;
    wt.put(cx, Wt::MessageChannel, message_channel)?;
    let receive_on_port = cx.get_v(io_rec, "receiveMessageOnPort")?;
    wt.put(cx, Wt::ReceiveMessageOnPort, receive_on_port)?;
    wt.put(cx, Wt::ResourceLimits, resource_limits)?;
    wt.put(cx, Wt::ThreadId, thread_id)?;
    wt.put(cx, Wt::ThreadName, thread_name)?;
    wt.put(cx, Wt::ShareEnv, share_env)?;
    wt.put(cx, Wt::Worker, worker_class)?;
    wt.put(cx, Wt::ParentPort, parent_port)?;
    wt.put(cx, Wt::InitialWorkerData, worker_data)?;
    let broadcast_channel = cx.get_v(io_rec, "BroadcastChannel")?;
    wt.put(cx, Wt::BroadcastChannel, broadcast_channel)?;

    let lock_class = cx.new_host_class(lock_manager_table, wt.value(), None)?;
    let lock_proto = cx.get(lock_class, "prototype")?;
    let locks = cx.new_object_with_proto(lock_proto);
    wt.put(cx, Wt::Locks, locks)?;

    let exports = cx.new_object();
    cx.define_host_members(exports, exports_table, wt.value())?;
    Ok(exports.into())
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
