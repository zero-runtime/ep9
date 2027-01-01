//! `node:events` (a port of node v24.22.1's `lib/events.js` and `lib/internal/events/abort_listener.js`, MIT:
//! `THIRD-PARTY-LICENSE`). Copyright Joyent, Inc. and other Node contributors.
//!
//! ```text
//!  make ─► the record of the symbols, keys and the model object (data.rs) = the closure data
//!       ─► Cx::new_host_class(class) = EventEmitter, the exports of the module
//!  an emitter      { _events, _eventsCount, [shapeMode], _maxListeners, [kCapture] }: node's properties
//!  _events         { __proto__: null, name: listener | [listeners] }
//! ```
//!
//! All state is in properties that a program can read, write and replace, as in node, so each step reads
//! them again after a call into JS. A field of an emitter that nobody changed is one load behind one test
//! of its shape (`emitter::field`); any other object takes the `[[Get]]` and the `[[Set]]` of node.
//!
//! | File | What |
//! |---|---|
//! | `emitter.rs` | the constructor, `init`, the members of the prototype |
//! | `capture.rs` | `captureRejections` |
//! | `statics.rs` | `once`, `addAbortListener`, `getEventListeners`, `getMaxListeners`, `listenerCount`, `setMaxListeners` |
//! | `on.rs` | `on`: the async iterator |
//! | `errors.rs` | the errors, the checks, the warning of a listener leak |
//!
//! `EventEmitterAsyncResource` is in `node/async_hooks/emitter.rs`. Not as in node: the second part of the stack of an
//! 'error' event that nobody handles (`Emitted 'error' event at:`).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod capture;
mod data;
mod emitter;
mod errors;
mod on;
mod statics;

use ep9_vm::{
    Args, Cx, HostFn, HostKey, HostMember, HostTable, JsFunction, JsKey, JsObject, JsResult, Local,
    PropAttrs, PropertyDescriptor,
};

use self::data::{Data, Item};
use self::emitter::cold_members;
pub(in crate::node) use self::emitter::{
    direct_add_listener_if_quiet, direct_remove_listener_if_quiet, fast_stream_init_capture,
    is_first_on, stream_symbols,
};

/// What a stack trace names for the functions, as node.
const FILE: &str = "node:events";
const FILE_ABORT: &str = "node:internal/events/abort_listener";

/// node's first `defaultMaxListeners`.
const DEFAULT_MAX: i32 = 10;

/// The members of the class, up to the first accessor with node's names `get` and `set`.
#[cold]
fn class(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("EventEmitter", 1, emitter::event_emitter);
    t.constructor();
    t.item(HostKey::Item(Item::Capture as u32), Item::False as u32)
        .attrs(PropAttrs {
            writable: true,
            enumerable: false,
            configurable: false,
        });
    items(
        t,
        PropAttrs::ALL,
        &[
            ("_events", Item::Undefined),
            ("_eventsCount", Item::Zero),
            ("_maxListeners", Item::Undefined),
        ],
    );
    let members: [(&str, u32, Option<HostFn>); 15] = [
        ("setMaxListeners", 1, Some(emitter::set_max_listeners)),
        ("getMaxListeners", 0, Some(emitter::get_max_listeners)),
        ("emit", 1, Some(emitter::emit)),
        ("addListener", 2, Some(emitter::add_listener)),
        ("on", 2, None),
        ("prependListener", 2, Some(emitter::prepend_listener)),
        ("once", 2, Some(emitter::once)),
        (
            "prependOnceListener",
            2,
            Some(emitter::prepend_once_listener),
        ),
        ("removeListener", 2, Some(emitter::remove_listener)),
        ("off", 2, None),
        ("removeAllListeners", 1, Some(emitter::remove_all_listeners)),
        ("listeners", 1, Some(emitter::listeners)),
        ("rawListeners", 1, Some(emitter::raw_listeners)),
        ("listenerCount", 2, Some(emitter::listener_count)),
        ("eventNames", 0, Some(emitter::event_names)),
    ];
    let mut last = "";
    for (name, length, f) in members {
        let Some(f) = f else {
            // (the function of the member before it)
            t.same(name, last).attrs(PropAttrs::ALL);
            continue;
        };
        last = name;
        let member = old(t, name, length, f);
        if name == "listenerCount" {
            member.short::<emitter::CountOf>(1);
        } else if name == "removeListener" {
            member.short_with_data::<emitter::OffShort>(2);
        }
    }
}

/// `target.name = function name() {}` of node: an enumerable member with a `prototype` of its own.
#[inline(never)]
fn old<'t>(t: &'t mut HostTable, name: &'static str, length: u32, f: HostFn) -> &'t mut HostMember {
    t.method(name, length, f).attrs(PropAttrs::ALL).constructs()
}

/// Members whose values are items of the record.
#[inline(never)]
fn items(t: &mut HostTable, attrs: PropAttrs, items: &[(&'static str, Item)]) {
    for &(name, item) in items {
        t.item(name, item as u32).attrs(attrs);
    }
}

/// The functions of the 2 accessors of the class, the one that `once` adds, and the one for a rejection.
#[cold]
fn accessors(t: &mut HostTable) {
    t.file(FILE);
    t.method("captureRejections", 0, get_capture).named("get");
    t.method("setCaptureRejections", 1, set_capture)
        .named("set");
    t.method("wrapper", 0, emitter::once_wrapper).constructs();
    t.method("emitUnhandledRejectionOrErr", 4, capture::emit_rejection)
        .constructs();
    t.method("defaultMaxListeners", 0, get_default_max)
        .named("get")
        .constructs();
    t.method("setDefaultMaxListeners", 1, set_default_max)
        .named("set")
        .constructs();
}

/// The first static member: node has it in a file of its own.
#[cold]
fn abort_listener(t: &mut HostTable) {
    t.file(FILE_ABORT);
    old(t, "addAbortListener", 2, add_abort_listener);
}

/// The static members up to the first accessor, in node's order.
#[cold]
fn statics(t: &mut HostTable) {
    t.file(FILE);
    // (node's `once` is an async function: it has no `prototype`)
    t.method("once", 2, statics::once).attrs(PropAttrs::ALL);
    let members: [(&str, u32, HostFn); 4] = [
        ("on", 2, on),
        ("getEventListeners", 2, get_event_listeners),
        ("getMaxListeners", 1, get_max_listeners),
        ("listenerCount", 2, listener_count),
    ];
    for (name, length, f) in members {
        old(t, name, length, f);
    }
    items(
        t,
        PropAttrs::ALL,
        &[
            ("EventEmitter", Item::Class),
            ("usingDomains", Item::False),
            ("captureRejectionSymbol", Item::Rejection),
        ],
    );
}

/// `EventEmitterAsyncResource`: the class is made at the first read.
#[cold]
fn async_resource(t: &mut HostTable) {
    t.file(FILE);
    t.getter("EventEmitterAsyncResource", get_async_resource)
        .enumerable()
        .named("lazyEventEmitterAsyncResource")
        .constructs();
}

/// The one behind it.
#[cold]
fn monitor(t: &mut HostTable) {
    items(t, PropAttrs::ALL, &[("errorMonitor", Item::ErrorMonitor)]);
}

/// The ones after them.
#[cold]
fn late_statics(t: &mut HostTable) {
    t.file(FILE);
    items(
        t,
        PropAttrs::NONE,
        &[
            ("kMaxEventTargetListeners", Item::MaxOfTarget),
            ("kMaxEventTargetListenersWarned", Item::MaxOfTargetWarned),
        ],
    );
    old(t, "setMaxListeners", 0, set_max_listeners).named("");
    old(t, "init", 1, emitter::init).named("");
}

/// The symbol of an option of `EventEmitter.on`: with it the iterator gives the first argument of an event and not
/// the list of them. `emitter` is the class.
pub(in crate::node) fn first_param_key<'s>(
    cx: &mut Cx<'s>,
    emitter: Local<'s>,
) -> JsResult<Local<'s, JsKey>> {
    let data = match emitter.as_function() {
        Some(class) => cx.closure_data(class),
        None => Local::undefined(),
    };
    Data::from(cx, data)?.key(cx, Item::FirstParam)
}

/// The exports of `node:events`: the class `EventEmitter`.
#[cold]
pub(super) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let d = Data::new(cx);
    for (item, text) in [
        (Item::ShapeMode, "shapeMode"),
        (Item::Capture, "kCapture"),
        (Item::ErrorMonitor, "events.errorMonitor"),
        (Item::Emitting, "events.emitting"),
        (Item::FirstParam, "kFirstEventParam"),
        (Item::MaxOfTarget, "events.maxEventTargetListeners"),
        (
            Item::MaxOfTargetWarned,
            "events.maxEventTargetListenersWarned",
        ),
    ] {
        let text = cx.new_string(text)?;
        let symbol = cx.new_symbol(text)?;
        d.put(cx, item, symbol);
    }
    // (`Symbol.for`)
    for (item, text) in [
        (Item::Rejection, "nodejs.rejection"),
        (Item::Watermark, "nodejs.watermarkData"),
    ] {
        let text = cx.new_string(text)?;
        let symbol = cx.symbol_for(text)?;
        d.put(cx, item, symbol);
    }
    for (item, text) in [
        (Item::Events, "_events"),
        (Item::Count, "_eventsCount"),
        (Item::MaxListeners, "_maxListeners"),
        (Item::KeyError, "error"),
        (Item::KeyNewListener, "newListener"),
        (Item::KeyRemoveListener, "removeListener"),
        (Item::KeyListener, "listener"),
        (Item::KeyWarned, "warned"),
        (Item::KeyInit, "init"),
        (Item::KeyCapture, "captureRejections"),
        (Item::KeyOn, "on"),
        (Item::KeyPrependListener, "prependListener"),
        (Item::KeyEmit, "emit"),
        (Item::KeyPrototype, "prototype"),
        (Item::KeyApply, "apply"),
        (Item::KeyCall, "call"),
    ] {
        let key = cx.key(text);
        d.put(cx, item, key.value());
    }
    let (zero, no) = (Local::int32(0), Local::boolean(false));
    d.put(cx, Item::DefaultMax, Local::int32(DEFAULT_MAX));
    d.put(cx, Item::Keep, k);
    d.put(cx, Item::Zero, zero);
    d.put(cx, Item::False, no);
    let parts = cx.new_object();
    cx.define_host_members(parts, accessors, d.value())?;
    let (wrapper, key) = (cx.get(parts, "wrapper")?, d.key(cx, Item::KeyListener)?);
    let wrapper = wrapper.as_function();
    if let Some(model) = wrapper.and_then(|f| cx.closure_model(f, key)) {
        d.put(cx, Item::Wrapper, model);
    }
    let on_rejection = cx.get(parts, "emitUnhandledRejectionOrErr")?;
    d.put(cx, Item::OnRejection, on_rejection);
    let class = cx.new_host_class(class, d.value(), None)?;
    d.put(cx, Item::Class, class);
    // The model objects. The first one is an emitter as `init` makes it, so a new emitter has its shape.
    let proto = cx.get(class, "prototype")?;
    let like = cx.new_instance(proto);
    let rest = cx.new_instance(proto);
    for (item, v) in [
        (Item::Events, Local::undefined()),
        (Item::Count, zero),
        (Item::ShapeMode, no),
        (Item::MaxListeners, Local::undefined()),
        (Item::Capture, no),
    ] {
        let key = d.key(cx, item)?;
        cx.write_prop(like.into(), key, v)?;
        if !matches!(item, Item::Count) {
            cx.write_prop(rest.into(), key, v)?;
        }
    }
    d.put(cx, Item::Like, like);
    d.put(cx, Item::LikeRest, rest);
    cx.define_host_members(class, abort_listener, d.value())?;
    cx.define_host_members(class, statics, d.value())?;
    accessor(
        cx,
        class,
        parts,
        ["captureRejections", "setCaptureRejections"],
    )?;
    cx.define_host_members(class, async_resource, d.value())?;
    cx.define_host_members(class, monitor, d.value())?;
    accessor(
        cx,
        class,
        parts,
        ["defaultMaxListeners", "setDefaultMaxListeners"],
    )?;
    cx.define_host_members(class, late_statics, d.value())?;
    Ok(class.into())
}

/// The accessor `name` of the class, with the functions `name` and `setter` of `parts`.
#[cold]
fn accessor<'s>(
    cx: &mut Cx<'s>,
    class: Local<'s, JsFunction>,
    parts: Local<'s, JsObject>,
    [name, setter]: [&str; 2],
) -> JsResult<()> {
    let (get, set) = (cx.get(parts, name)?, cx.get(parts, setter)?);
    let accessor = PropertyDescriptor {
        value: None,
        get: Some(get),
        set: Some(set),
        writable: None,
        enumerable: Some(true),
        configurable: Some(false),
    };
    cx.define_property_or_throw(class, name, accessor)
}

/// `EventEmitter.prototype[kCapture]`.
fn default_capture<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Local<'s>> {
    let class = d.item(cx, Item::Class);
    let key = d.key(cx, Item::KeyPrototype)?;
    let proto = cx.read_prop(class, key)?;
    let key = d.key(cx, Item::Capture)?;
    cx.read_prop(proto, key)
}

fn get_capture<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    default_capture(cx, d)
}

fn set_capture<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let v = args.get(0);
    errors::check_boolean(cx, v, "EventEmitter.captureRejections")?;
    let class = d.item(cx, Item::Class);
    let proto = cx.get_v(class, "prototype")?;
    let key = d.key(cx, Item::Capture)?;
    cx.put(proto, key, v)?;
    Ok(Local::undefined())
}

fn get_async_resource<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let k = d.object(cx, Item::Keep)?;
    super::async_hooks::emitter_class(cx, k)
}

cold_members! {
    add_abort_listener = statics::add_abort_listener_body;
    on = on::on_body;
    get_event_listeners = statics::get_event_listeners_body;
    get_max_listeners = statics::get_max_listeners_body;
    listener_count = statics::listener_count_body;
    set_max_listeners = statics::set_max_listeners_body;
    get_default_max = get_default_max_body;
    set_default_max = set_default_max_body;
}

fn get_default_max_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
) -> JsResult<Local<'s>> {
    Ok(d.item(cx, Item::DefaultMax))
}

fn set_default_max_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let n = args.get(0);
    errors::check_count(cx, d, n, "defaultMaxListeners")?;
    d.put(cx, Item::DefaultMax, n);
    Ok(Local::undefined())
}
