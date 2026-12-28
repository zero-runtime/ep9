//! `MessagePort`, `MessageChannel`, `BroadcastChannel`, `receiveMessageOnPort` and `setupPortReferencing` (node
//! v24.22.1 lib/internal/worker/io.js, and `emitMessage` of lib/internal/per_context/messageport.js, MIT) in Rust.
//! The native half, node's src/node_messaging.cc, is the file above.
//!
//! ```text
//!  a new port   #port, the 4 fields of an EventTarget (init), port.unref(), 2 listeners of its own
//!               ('newListener', 'removeListener'), own [kNewListener] and [kRemoveListener]
//!                  └─ the first listener of 'message': port.ref(), start; the last one goes: stop, port.unref()
//!  a message    deliver ─► emit ─► port[kHybridDispatch](data, 'message') ─► [kCreateEvent] ─► a MessageEvent
//!  a channel    BroadcastChannel holds a port of the group of its name in [kHandle] and passes its messages on
//! ```
//!
//! What a program can replace is read by its public name at each step, as in node: `port.ref`, `port.unref`,
//! `port.on`, `port.once`, `emitter.listenerCount`, `target.dispatchEvent`, and the members of `channel[kHandle]`.

use ep9_vm::{Args, Cx, HostKey, HostTable, IntrinsicId, JsObject, JsResult, Local, PropAttrs};

use super::super::event_target::data::Data;
use super::super::event_target::target;
use super::super::event_target::{Ev, INSPECT, MESSAGE_EVENT, data_of, event, fail, js};
use super::super::get;
use super::{Io, broken};
use crate::clone;

/// The file that a stack trace names.
const FILE: &str = "node:internal/worker/io";

const fn item(i: Io) -> HostKey {
    HostKey::Item(i as u32)
}

/// The record of the event classes.
#[inline(never)]
fn events<'s>(cx: &mut Cx<'s>, io: Data<'s>) -> JsResult<Data<'s>> {
    match Data::from(io.item(cx, Io::Events)) {
        Some(d) => Ok(d),
        None => Err(broken(cx)),
    }
}

/// {enumerable} alone.
const ENUMERABLE: PropAttrs = PropAttrs {
    writable: false,
    enumerable: true,
    configurable: false,
};

/// `MessagePort`. The functions are of the old kind (node writes them with `function`), but for the 4 of C++.
fn port_table(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("MessagePort", 0, super::message_port);
    t.item("postMessage", Io::FnPost as u32).enumerable();
    t.item("start", Io::FnStart as u32).enumerable();
    t.constructor();
    t.item("ref", Io::FnRef as u32).enumerable();
    t.item("unref", Io::FnUnref as u32).enumerable();
    t.method("hasRef", 0, has_ref).enumerable().constructs();
}

/// The members of its prototype behind the handlers.
fn port_more_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("close", 1, close).enumerable().constructs();
    t.method(item(Io::CreateEvent), 2, create_event)
        .named("[kCreateEvent]")
        .attrs(PropAttrs::NONE)
        .constructs();
    t.method(item(Io::OnInit), 0, on_init)
        .named("oninit")
        .attrs(ENUMERABLE)
        .constructs();
    t.method(item(Io::HandleOnClose), 0, on_close)
        .named("onclose")
        .attrs(PropAttrs::NONE)
        .constructs();
    t.method(INSPECT, 0, port_inspect)
        .named("inspect")
        .attrs(PropAttrs::NONE)
        .constructs();
}

/// node's `defineEventHandler` for 'message' and 'messageerror'.
fn handler_table(t: &mut HostTable) {
    t.file("node:internal/event_target");
    t.accessor("onmessage", get_on::<false>, set_on::<false>)
        .enumerable()
        .constructs();
    t.accessor("onmessageerror", get_on::<true>, set_on::<true>)
        .enumerable()
        .constructs();
}

fn channel_table(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("MessageChannel", 0, super::message_channel);
}

fn broadcast_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("BroadcastChannel", 1, new_broadcast_class);
    t.method(INSPECT, 2, broadcast_inspect);
    t.getter("name", broadcast_name).enumerable();
    t.method("close", 0, broadcast_close).enumerable();
    t.method("postMessage", 1, broadcast_post).enumerable();
    t.method("ref", 0, broadcast_ref::<true>);
    t.method("unref", 0, broadcast_ref::<false>);
}

fn pass_on_table(t: &mut HostTable) {
    t.file(FILE);
    // (`onMessageEvent(type, data)` with the first argument of node's `bind`)
    t.method("message", 1, pass_on::<false>)
        .named("onMessageEvent")
        .constructs();
    t.method("messageerror", 1, pass_on::<true>)
        .named("onMessageEvent")
        .constructs();
}

fn close_event_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("MessagePortCloseEvent", 0, new_close_event_class);
}

fn plain_event_table(t: &mut HostTable) {
    t.file("node:internal/per_context/messageport");
    t.class("MessageEvent", 4, new_plain_event_class);
}

fn record_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("receiveMessageOnPort", 1, receive_message_on_port)
        .enumerable()
        .constructs();
    t.method("setupPortReferencing", 3, setup_port_referencing)
        .enumerable()
        .constructs();
    t.method("isOpen", 1, super::host_is_open).enumerable();
}

/// The 4 functions that a port, or a Worker, gets of its own: their closure data is a [`Hook`] record.
fn hook_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("added", 1, listener_added).named("").constructs();
    t.method("gone", 1, listener_gone).named("").constructs();
    t.method("new", 2, new_listener).named("").constructs();
    t.method("remove", 2, removed_listener)
        .named("")
        .constructs();
}

/// Makes the classes and the record of the module.
pub(super) fn make<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    io: Data<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let d = data_of(cx, k)?;
    io.put(cx, Io::Events, d.value())?;
    let create = d.item(cx, Ev::CreateEvent);
    io.put(cx, Io::CreateEvent, create)?;
    for (at, text) in [
        (Io::OnInit, "oninit"),
        (Io::HandleOnClose, "handle_onclose"),
        (Io::Type, "kType"),
        (Io::Name, "kName"),
        (Io::Handle, "kHandle"),
        (Io::OnMessage, "kOnMessage"),
        (Io::OnMessageError, "kOnMessageError"),
    ] {
        let text = cx.key(text).value();
        let symbol = cx.new_symbol(text)?;
        io.put(cx, at, symbol)?;
    }
    let text = cx.new_string("nodejs.internal.kCurrentlyReceivingPorts")?;
    let receiving = cx.symbol_for(text)?;
    io.put(cx, Io::Receiving, receiving)?;
    let node_target = target::node_class(cx, d)?.as_function();
    let port = cx.new_host_class(port_table, io.value(), node_target)?;
    let proto = js::get(cx, port, "prototype")?;
    io.put(cx, Io::PortClass, port)?;
    io.put(cx, Io::PortProto, proto)?;
    if let Some(proto) = proto.as_object() {
        cx.define_host_members(proto, handler_table, io.value())?;
        cx.define_host_members(proto, port_more_table, io.value())?;
    }
    let channel = cx.new_host_class(channel_table, io.value(), None)?;
    let target = d.item(cx, Ev::EventTarget).as_function();
    let broadcast = cx.new_host_class(broadcast_table, io.value(), target)?;
    if let Some(proto) = js::get(cx, broadcast, "prototype")?.as_object() {
        cx.define_host_members(proto, handler_table, io.value())?;
    }
    // The functions of a BroadcastChannel are bound to it.
    let inner = cx.new_object();
    cx.define_host_members(inner, pass_on_table, io.value())?;
    for (at, name) in [(Io::PassOn, "message"), (Io::PassOnError, "messageerror")] {
        let f = js::get(cx, inner, name)?;
        io.put(cx, at, f)?;
    }
    let record = cx.new_object();
    for (name, class) in [
        ("MessagePort", port),
        ("MessageChannel", channel),
        ("BroadcastChannel", broadcast),
    ] {
        cx.create_data_property_or_throw(record, name, class)?;
    }
    cx.define_host_members(record, record_table, io.value())?;
    Ok(record)
}

// ---- a port ------------------------------------------------------------------------------------------

/// `port[at]` for a symbol of this file.
#[inline(never)]
fn read<'s>(cx: &mut Cx<'s>, io: Data<'s>, of: Local<'s>, at: Io) -> JsResult<Local<'s>> {
    let key = io.key(cx, at)?;
    js::get_key(cx, of, key)
}

#[inline(never)]
fn write<'s>(cx: &mut Cx<'s>, io: Data<'s>, of: Local<'s>, at: Io, v: Local<'s>) -> JsResult<()> {
    let key = io.key(cx, at)?;
    cx.put(of, key, v)
}

/// node's `oninit`, for each new port.
pub(super) fn init<'s>(cx: &mut Cx<'s>, io: Data<'s>, port: Local<'s>) -> JsResult<()> {
    let d = events(cx, io)?;
    target::init(cx, d, port)?;
    let message = cx.key("message").value();
    set_up(cx, io, d, (port, port, message))?;
    write(cx, io, port, Io::Receiving, Local::undefined())
}

fn on_init<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, new_target)?;
    let io = Data::of(cx, &args)?;
    init(cx, io, this)?;
    Ok(js::made(this, new_target, Local::undefined()))
}

fn has_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let io = Data::of(cx, &args)?;
    let on = super::has_ref(cx, io, this)?;
    Ok(Local::boolean(on.unwrap_or(false)))
}

/// `close(cb)`.
fn close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, new_target)?;
    let io = Data::of(cx, &args)?;
    let cb = args.get(0);
    if cb.is_callable() {
        let once = js::get(cx, this, "once")?;
        let close = cx.key("close").value();
        fail::call(cx, once, this, &[close, cb], "this.once")?;
    }
    super::close(cx, io, this)?;
    Ok(js::made(this, new_target, Local::undefined()))
}

/// `port.ref()` or `port.unref()` by its public name.
fn set_ref<'s>(
    cx: &mut Cx<'s>,
    io: Data<'s>,
    (port, name): (Local<'s>, &str),
    on: bool,
) -> JsResult<()> {
    let f = js::get(cx, port, if on { "ref" } else { "unref" })?;
    let native = match on {
        true => cx.runs_host(f, super::host_ref::<true>),
        false => cx.runs_host(f, super::host_ref::<false>),
    };
    if native {
        return super::set_ref(cx, io, port, on);
    }
    let member = if on { "ref" } else { "unref" };
    fail::call(cx, f, port, &[], &format!("{name}.{member}"))?;
    Ok(())
}

/// `[inspect]()`: the state of the port and its own properties, with its prototype.
fn port_inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, new_target)?;
    let io = Data::of(cx, &args)?;
    let on = match super::has_ref(cx, io, this) {
        Ok(on) => on,
        Err(t) => {
            // (the prototype itself, or another object that is no port)
            cx.catch_exception(t)?;
            return Ok(this);
        }
    };
    let class = io.object(cx, Io::PortClass)?;
    let proto = match js::get(cx, class, "prototype")? {
        p if p.is_object() || p.is_null() => p,
        _ => cx.intrinsic(IntrinsicId::ObjectPrototype).into(),
    };
    let shown = cx.new_object_with_proto(proto);
    cx.put(shown, "active", Local::boolean(on.is_some()))?;
    if let Some(on) = on {
        cx.put(shown, "refed", Local::boolean(on))?;
    }
    event::assign(cx, shown, this)?;
    Ok(shown.into())
}

/// The closure data of a class whose handlers these are: `this` record and the name of the event.
fn handler_of<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    is_error: bool,
) -> JsResult<(Data<'s>, Local<'s>)> {
    let io = Data::of(cx, args)?;
    let name = if is_error { "messageerror" } else { "message" };
    Ok((events(cx, io)?, cx.key(name).value()))
}

fn get_on<'s, const ERROR: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, name) = handler_of(cx, &args, ERROR)?;
    target::get_handler(cx, d, this, name)
}

fn set_on<'s, const ERROR: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, name) = handler_of(cx, &args, ERROR)?;
    target::set_handler(cx, d, this, name, args.get(0))?;
    Ok(Local::undefined())
}

// ---- the listeners of 'message' keep the port open --------------------------------------------------------

/// The items of the closure data of the 4 functions of [`hook_table`].
struct Hook<'s> {
    io: Data<'s>,
    port: Local<'s>,
    emitter: Local<'s>,
    event: Local<'s>,
    /// The `[kNewListener]` and the `[kRemoveListener]` that the emitter had.
    new: Local<'s>,
    remove: Local<'s>,
}

impl<'s> Hook<'s> {
    fn of(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Hook<'s>> {
        let mut parts = [Local::undefined(); 6];
        if let Some(data) = cx.closure_data(args.callee()).as_array() {
            cx.dense_items(data, 0, &mut parts);
        }
        let [io, port, emitter, event, new, remove] = parts;
        match Data::from(io) {
            Some(io) => Ok(Hook {
                io,
                port,
                emitter,
                event,
                new,
                remove,
            }),
            None => Err(broken(cx)),
        }
    }

    fn is_mine(&self, cx: &Cx<'s>, name: Local<'s>) -> bool {
        js::same(cx, name, self.event)
    }

    /// `emitter.listenerCount(name)`.
    fn count(&self, cx: &mut Cx<'s>, name: Local<'s>) -> JsResult<Local<'s>> {
        let f = js::get(cx, self.emitter, "listenerCount")?;
        fail::call(cx, f, self.emitter, &[name], "eventEmitter.listenerCount")
    }

    /// node's inner `newListener(size)`.
    fn first(&self, cx: &mut Cx<'s>) -> JsResult<()> {
        set_ref(cx, self.io, (self.port, "port"), true)?;
        super::start_port(cx, self.io, self.port)
    }

    /// node's inner `removeListener(size)`.
    fn last(&self, cx: &mut Cx<'s>) -> JsResult<()> {
        super::stop(cx, self.io, self.port)?;
        set_ref(cx, self.io, (self.port, "port"), false)
    }
}

/// `setupPortReferencing(port, eventEmitter, eventName)`: the port is referenced, and receives, as long as
/// `eventEmitter` has a listener of `eventName`.
fn set_up<'s>(
    cx: &mut Cx<'s>,
    io: Data<'s>,
    d: Data<'s>,
    (port, emitter, event): (Local<'s>, Local<'s>, Local<'s>),
) -> JsResult<()> {
    set_ref(cx, io, (port, "port"), false)?;
    let none = Local::undefined();
    let data = cx.new_record(&[io.value(), port, emitter, event, none, none]);
    let hooks = cx.new_object();
    cx.define_host_members(hooks, hook_table, data)?;
    for (name, hook) in [("newListener", "added"), ("removeListener", "gone")] {
        let f = js::get(cx, hooks, hook)?;
        let on = js::get(cx, emitter, "on")?;
        let name = cx.key(name).value();
        fail::call(cx, on, emitter, &[name, f], "eventEmitter.on")?;
    }
    for (at, hook, i) in [
        (Ev::NewListener, "new", 4),
        (Ev::RemoveListener, "remove", 5),
    ] {
        let key = d.key(cx, at)?;
        let old = js::get_key(cx, emitter, key)?;
        cx.set_dense_item(data, i, old);
        let f = js::get(cx, hooks, hook)?;
        let Some(emitter) = emitter.as_object() else {
            return Err(cx.throw_type_error("Object.defineProperty called on non-object"));
        };
        cx.create_data_property_or_throw(emitter, key, f)?;
    }
    Ok(())
}

fn setup_port_referencing<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, new_target)?;
    let io = Data::of(cx, &args)?;
    let d = events(cx, io)?;
    set_up(cx, io, d, (args.get(0), args.get(1), args.get(2)))?;
    Ok(js::made(this, new_target, Local::undefined()))
}

fn listener_added<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, new_target)?;
    let hook = Hook::of(cx, &args)?;
    let name = args.get(0);
    if hook.is_mine(cx, name) && hook.count(cx, name)?.as_number() == Some(0.0) {
        hook.first(cx)?;
    }
    Ok(js::made(this, new_target, Local::undefined()))
}

fn listener_gone<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, new_target)?;
    let hook = Hook::of(cx, &args)?;
    let name = args.get(0);
    if hook.is_mine(cx, name) && hook.count(cx, name)?.as_number() == Some(0.0) {
        hook.last(cx)?;
    }
    Ok(js::made(this, new_target, Local::undefined()))
}

/// `[kNewListener](size, type, ...args)` of its own.
fn new_listener<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, new_target)?;
    let hook = Hook::of(cx, &args)?;
    if hook.is_mine(cx, args.get(1)) && js::one_less(cx, args.get(0))? == 0.0 {
        hook.first(cx)?;
    }
    let r = js::pass_on(cx, hook.new, this, args)?;
    Ok(js::made(this, new_target, r))
}

/// `[kRemoveListener](size, type, ...args)` of its own.
fn removed_listener<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, new_target)?;
    let hook = Hook::of(cx, &args)?;
    if hook.is_mine(cx, args.get(1)) && args.get(0).as_number() == Some(0.0) {
        hook.last(cx)?;
    }
    let r = js::pass_on(cx, hook.remove, this, args)?;
    Ok(js::made(this, new_target, r))
}

// ---- the messages of a port ------------------------------------------------------------------------------------

/// `createFastMessageEvent(type, { data, ports })` of `lib/message_event.js`; `ports: None` leaves the key out.
fn message_event<'s>(
    cx: &mut Cx<'s>,
    io: Data<'s>,
    ty: Local<'s>,
    data: Local<'s>,
    ports: Option<Local<'s>>,
) -> JsResult<Local<'s>> {
    if io.item(cx, Io::FastEvent).is_undefined() {
        let k = io.object(cx, Io::K)?;
        let record = get(cx, k, MESSAGE_EVENT)?;
        let f = js::get(cx, record, "createFastMessageEvent")?;
        io.put(cx, Io::FastEvent, f)?;
    }
    let init = cx.new_object();
    cx.create_data_property_or_throw(init, "data", data)?;
    if let Some(ports) = ports {
        cx.create_data_property_or_throw(init, "ports", ports)?;
    }
    let f = io.item(cx, Io::FastEvent);
    js::call(cx, f, Local::undefined(), &[ty, init.into()])
}

/// `[kCreateEvent](data, type)` of a port.
pub(crate) fn create_event<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, new_target)?;
    let io = Data::of(cx, &args)?;
    let (data, ty) = (args.get(0), args.get(1));
    let ours = ["message", "messageerror"].into_iter().any(|name| {
        let name = cx.key(name).value();
        js::same(cx, ty, name)
    });
    if !ours {
        let d = events(cx, io)?;
        return event::new_custom(cx, d, ty, data);
    }
    let ports = read(cx, io, this, Io::Receiving)?;
    write(cx, io, this, Io::Receiving, Local::undefined())?;
    message_event(cx, io, ty, data, Some(ports))
}

/// `emitMessage(port, data, ports, isError)` of lib/internal/per_context/messageport.js.
pub(super) fn emit<'s>(
    cx: &mut Cx<'s>,
    io: Data<'s>,
    port: Local<'s>,
    (data, ports): (Local<'s>, Local<'s>),
    is_error: bool,
) -> JsResult<()> {
    let d = events(cx, io)?;
    let ty = if is_error { "messageerror" } else { "message" };
    let ty = cx.key(ty).value();
    let key = d.key(cx, Ev::HybridDispatch)?;
    if js::get_key(cx, port, key)?.is_callable() {
        write(cx, io, port, Io::Receiving, ports)?;
        let f = js::get_key(cx, port, key)?;
        let r = js::call(cx, f, port, &[data, ty, Local::undefined()]);
        // finally
        return match r {
            Ok(_) => write(cx, io, port, Io::Receiving, Local::undefined()),
            Err(t) => {
                let e = cx.catch_exception(t)?;
                write(cx, io, port, Io::Receiving, Local::undefined())?;
                Err(cx.throw(e))
            }
        };
    }
    // A program took the EventTarget away.
    if io.item(cx, Io::PlainEvent).is_undefined() {
        let class = cx.new_host_class(plain_event_table, Local::undefined(), None)?;
        io.put(cx, Io::PlainEvent, class)?;
    }
    let class = io.object(cx, Io::PlainEvent)?;
    let event = js::construct(cx, class.into(), &[data, port, ty, ports])?;
    let name = if is_error {
        "onmessageerror"
    } else {
        "onmessage"
    };
    if js::get(cx, port, name)?.is_callable() {
        let f = js::get(cx, port, name)?;
        js::call(cx, f, port, &[event.into()])?;
    }
    Ok(())
}

/// The `MessageEvent` of a port with no EventTarget.
fn new_plain_event_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(class) = new_target.as_object() else {
        return Err(fail::no_new(cx, &args, "MessageEvent"));
    };
    let o = cx.ordinary_create_from_constructor(class, IntrinsicId::ObjectPrototype)?;
    let ports = match args.get(3) {
        v if v.is_undefined_or_null() => cx.new_array().into(),
        v => v,
    };
    for (name, v) in [
        ("data", args.get(0)),
        ("target", args.get(1)),
        ("type", args.get(2)),
        ("ports", ports),
    ] {
        cx.put(o, name, v)?;
    }
    Ok(o.into())
}

/// `HandleWrap::OnClose`: the callback of a closed port, if it (still) has one.
pub(super) fn closed<'s>(cx: &mut Cx<'s>, io: Data<'s>, port: Local<'s>) -> JsResult<()> {
    let key = io.key(cx, Io::HandleOnClose)?;
    let Some(o) = port.as_object() else {
        return Err(broken(cx));
    };
    if cx.has_property(o, key)? {
        let f = js::get_key(cx, o.into(), key)?;
        fail::call(cx, f, port, &[], "port[handleOnCloseSymbol]")?;
    }
    Ok(())
}

/// `this.dispatchEvent(new MessagePortCloseEvent())`.
fn on_close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, new_target)?;
    let io = Data::of(cx, &args)?;
    let d = events(cx, io)?;
    if io.item(cx, Io::CloseEvent).is_undefined() {
        let parent = d.item(cx, Ev::Event).as_function();
        let class = cx.new_host_class(close_event_table, io.value(), parent)?;
        io.put(cx, Io::CloseEvent, class)?;
    }
    let class = io.object(cx, Io::CloseEvent)?;
    let event = js::construct(cx, class.into(), &[])?;
    target::dispatch_public(cx, this, event.into(), "this.dispatchEvent")?;
    Ok(js::made(this, new_target, Local::undefined()))
}

/// `constructor() { super('close'); }`.
fn new_close_event_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if new_target.is_undefined() {
        return Err(fail::no_new(cx, &args, "MessagePortCloseEvent"));
    }
    let close = cx.key("close").value();
    Ok(cx
        .construct_super(args.callee(), &[close], new_target)?
        .into())
}

/// `process.emitWarning(text)`.
pub(super) fn warn<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, text: &str) -> JsResult<()> {
    let process = get(cx, k, "node:process")?;
    let f = js::get(cx, process, "emitWarning")?;
    let text = cx.new_string(text)?;
    fail::call(cx, f, process, &[text.into()], "process.emitWarning")?;
    Ok(())
}

/// `receiveMessageOnPort(port)`: the port of a BroadcastChannel too.
fn receive_message_on_port<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, new_target)?;
    let io = Data::of(cx, &args)?;
    let mut port = args.get(0);
    if !port.is_undefined_or_null() {
        let handle = read(cx, io, port, Io::Handle)?;
        if !handle.is_undefined_or_null() {
            port = handle;
        }
    }
    let r = super::receive(cx, io, port)?;
    Ok(js::made(this, new_target, r))
}

// ---- BroadcastChannel ---------------------------------------------------------------------------------------------

const BROADCAST: &str = "BroadcastChannel";

/// node's `isBroadcastChannel(this)`, or its `ERR_INVALID_THIS`.
fn check<'s>(cx: &mut Cx<'s>, args: &Args<'s>, this: Local<'s>) -> JsResult<Data<'s>> {
    let io = Data::of(cx, args)?;
    if !this.is_undefined_or_null() {
        let ty = read(cx, io, this, Io::Type)?;
        let name = cx.key(BROADCAST).value();
        if js::same(cx, ty, name) {
            return Ok(io);
        }
    }
    Err(fail::invalid_this(cx, BROADCAST))
}

fn new_broadcast_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if new_target.is_undefined() {
        return Err(fail::no_new(cx, &args, BROADCAST));
    }
    let io = Data::of(cx, &args)?;
    if args.is_empty() {
        return Err(fail::missing_args(cx, &["name"]));
    }
    let this = js::above(cx, args.callee().into(), &[], new_target)?.into();
    let ty = cx.key(BROADCAST).value();
    write(cx, io, this, Io::Type, ty)?;
    let name = cx.to_string(args.get(0))?;
    write(cx, io, this, Io::Name, name.into())?;
    let name = read(cx, io, this, Io::Name)?;
    let port = super::broadcast(cx, io, name)?;
    write(cx, io, this, Io::Handle, port.into())?;
    for (at, f) in [
        (Io::OnMessage, Io::PassOn),
        (Io::OnMessageError, Io::PassOnError),
    ] {
        // onMessageEvent.bind(this, type): a program can replace `Function.prototype.bind`, so nobody reads it.
        let Some(f) = io.item(cx, f).as_function() else {
            continue;
        };
        let bound = match cx.bind_plain_this(f, this) {
            Some(bound) => bound,
            None => {
                let bound = cx.new_bound_function(f, this, args.rest(args.len()))?;
                cx.set_function_length(bound, 1.0)?;
                let name = cx.key("onMessageEvent").value();
                cx.set_function_name(bound, name, Some("bound"))?;
                bound
            }
        };
        write(cx, io, this, at, bound.into())?;
    }
    for (at, ty) in [
        (Io::OnMessage, "message"),
        (Io::OnMessageError, "messageerror"),
    ] {
        let f = read(cx, io, this, at)?;
        call_handle(cx, io, this, "on", (ty, f))?;
    }
    Ok(this)
}

/// `this[kHandle][method](type, f)`.
fn call_handle<'s>(
    cx: &mut Cx<'s>,
    io: Data<'s>,
    this: Local<'s>,
    method: &str,
    (ty, f): (&str, Local<'s>),
) -> JsResult<()> {
    let handle = read(cx, io, this, Io::Handle)?;
    let on = js::get(cx, handle, method)?;
    let ty = cx.key(ty).value();
    let name = format!("this[kHandle].{method}");
    fail::call(cx, on, handle, &[ty, f], &name)?;
    Ok(())
}

/// `onMessageEvent(type, data)`: the event of the port goes to the channel `this`.
fn pass_on<'s, const ERROR: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, new_target)?;
    let io = Data::of(cx, &args)?;
    let f = js::get(cx, this, "dispatchEvent")?;
    let ty = cx.key(if ERROR { "messageerror" } else { "message" });
    let event = message_event(cx, io, ty.value(), args.get(0), None)?;
    fail::call(cx, f, this, &[event], "this.dispatchEvent")?;
    Ok(js::made(this, new_target, Local::undefined()))
}

fn broadcast_inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let io = check(cx, &args, this)?;
    if event::below_zero(cx, args.get(0))? {
        return Ok(cx.key(BROADCAST).value());
    }
    // { ...options, depth }: the depth is read behind the copy
    let options = args.get(1);
    let opts = cx.new_object();
    event::assign(cx, opts, options)?;
    let depth = event::less_depth(cx, options, true)?;
    cx.put(opts, "depth", depth)?;
    let shown = cx.new_object();
    let name = read(cx, io, this, Io::Name)?;
    cx.create_data_property_or_throw(shown, "name", name)?;
    let active = !read(cx, io, this, Io::Handle)?.is_undefined();
    cx.create_data_property_or_throw(shown, "active", Local::boolean(active))?;
    let class = cx.key(BROADCAST).value();
    event::named_text(cx, class, shown, opts)
}

fn broadcast_name<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let io = check(cx, &args, this)?;
    read(cx, io, this, Io::Name)
}

fn broadcast_close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let io = check(cx, &args, this)?;
    let none = Local::undefined();
    if read(cx, io, this, Io::Handle)?.is_undefined() {
        return Ok(none);
    }
    for (at, ty) in [
        (Io::OnMessage, "message"),
        (Io::OnMessageError, "messageerror"),
    ] {
        let f = read(cx, io, this, at)?;
        call_handle(cx, io, this, "off", (ty, f))?;
    }
    write(cx, io, this, Io::OnMessage, none)?;
    write(cx, io, this, Io::OnMessageError, none)?;
    let handle = read(cx, io, this, Io::Handle)?;
    let close = js::get(cx, handle, "close")?;
    fail::call(cx, close, handle, &[], "this[kHandle].close")?;
    write(cx, io, this, Io::Handle, none)?;
    Ok(none)
}

fn broadcast_post<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let io = check(cx, &args, this)?;
    if args.is_empty() {
        return Err(fail::missing_args(cx, &["message"]));
    }
    let (text, name) = if read(cx, io, this, Io::Handle)?.is_undefined() {
        ("BroadcastChannel is closed.", "InvalidStateError")
    } else {
        let handle = read(cx, io, this, Io::Handle)?;
        let post = js::get(cx, handle, "postMessage")?;
        let sent = fail::call(
            cx,
            post,
            handle,
            &[args.get(0)],
            "this[kHandle].postMessage",
        )?;
        if !sent.is_undefined() {
            return Ok(Local::undefined());
        }
        ("Message could not be posted.", "Error")
    };
    let k = io.object(cx, Io::K)?;
    let e = clone::new_dom_exception(cx, k, text, name)?;
    Err(cx.throw(e))
}

/// `ref()` and `unref()`.
fn broadcast_ref<'s, const ON: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let io = check(cx, &args, this)?;
    let handle = read(cx, io, this, Io::Handle)?;
    if js::truthy(cx, handle) {
        let handle = read(cx, io, this, Io::Handle)?;
        set_ref(cx, io, (handle, "this[kHandle]"), ON)?;
    }
    Ok(this)
}
