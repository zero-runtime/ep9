//! `AbortController` and `AbortSignal` (map M4 W7; M4 exit 3): node v24.22.1
//! lib/internal/abort_controller.js in Rust (MIT, THIRD-PARTY-LICENSE "Node.js"; "Modeled very closely on the
//! AbortController implementation in <https://github.com/mysticatea/abort-controller> (MIT license)"), on the
//! EventTarget of `event_target/`. A signal cannot be transferred.
//!
//! ```text
//!  the first read of one of the 2 globals ─► K.mods["ep9:abort_controller"] = { AbortController, AbortSignal }
//!  controller  #signal ─► a signal (made at the first read of `signal`, or by `abort`)
//!  signal      the 4 fields of an EventTarget, then [kAborted] [kReason] [kComposite] #brand
//!              [kTimeout]           AbortSignal.timeout, and `any` of one of them
//!              [kSourceSignals]     `any`: Set of WeakRef ─► the signals that it follows
//!              [kDependantSignals]  Set of WeakRef ─► the signals of `any` that follow this one
//!  the record  Persistent           Set: signals that must live although nobody holds them: a timeout or a
//!   (`Ev`)                          composite signal with a listener
//!              ClearTimeouts, DependantGone, SourceGone     the 3 FinalizationRegistries, made at first use
//! ```
//!
//! The symbols are properties, as in node: `Object.create(signal)` is a signal for `aborted` and `reason` there
//! too. A field is one load while it is the signal's own data property in the place of the model, else a `[[Get]]` of
//! the symbol.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{
    Args, CollectionCursor, Cx, HostForm, HostTable, IntrinsicId, JsArray, JsObject, JsResult,
    Local, ObjectClass, WellKnownSymbol,
};

use super::errors::validate;
use super::event_target::data::Data;
use super::event_target::target::{self, slot};
use super::event_target::{Ev, INSPECT, LazyGlobal, data_of, event, fail, item, js, lazy_names};
use super::{global_value, k_of, timers};
use crate::{clone, keep};

/// The `K.mods` key of the record of the 2 classes. Not a module id.
pub(crate) const RECORD: &str = "ep9:abort_controller";
/// The file that a stack trace names.
const FILE: &str = "node:internal/abort_controller";

/// The globals.
pub(super) const GLOBALS: [LazyGlobal; 2] = [
    (lazy_names!("AbortController"), global_abort_controller),
    (lazy_names!("AbortSignal"), global_abort_signal),
];

/// The fields of the model of a signal, by their place: first those of a target (`target::slot`).
mod field {
    pub(super) const ABORTED: usize = 4;
    pub(super) const REASON: usize = 5;
    pub(super) const COMPOSITE: usize = 6;
}

const FIELDS: [Ev; 8] = [
    Ev::Events,
    Ev::Max,
    Ev::MaxWarned,
    Ev::Handlers,
    Ev::Aborted,
    Ev::Reason,
    Ev::Composite,
    Ev::Brand,
];

fn signal_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("AbortSignal", 0, new_signal_class);
    t.getter("aborted", aborted)
        .enumerable()
        .short_getter::<ShortAborted>();
    t.getter("reason", reason).short_getter::<ShortReason>();
    t.method("throwIfAborted", 0, throw_if_aborted);
    t.method(INSPECT, 2, signal_inspect);
    t.method(item(Ev::NewListener), 7, signal_new_listener)
        .named("[kNewListener]");
    t.method(item(Ev::RemoveListener), 4, signal_removed_listener)
        .named("[kRemoveListener]");
    t.text(WellKnownSymbol::TO_STRING_TAG, "AbortSignal");
    t.on_class();
    t.method("abort", 0, abort_static);
    t.method("timeout", 1, timeout);
    t.method("any", 1, any);
}

/// node's `defineEventHandler(AbortSignal.prototype, 'abort')`: 2 functions of the old kind.
fn handler_table(t: &mut HostTable) {
    t.file("node:internal/event_target");
    t.accessor("onabort", get_onabort, set_onabort)
        .enumerable()
        .constructs();
}

fn controller_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("AbortController", 0, new_controller_class);
    t.getter("signal", controller_signal)
        .enumerable()
        .short_getter::<ShortSignal>();
    t.method("abort", 0, controller_abort).enumerable();
    t.method(INSPECT, 2, controller_inspect);
    t.text(WellKnownSymbol::TO_STRING_TAG, "AbortController");
}

/// Makes the record: `{ AbortController, AbortSignal }`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let d = data_of(cx, k)?;
    for (at, text) in [
        (Ev::Aborted, "kAborted"),
        (Ev::Reason, "kReason"),
        (Ev::Timeout, "kTimeout"),
        (Ev::Composite, "kComposite"),
        (Ev::Following, "kFollowing"),
        (Ev::ResultRef, "kResultSignalWeakRef"),
        (Ev::Sources, "kSourceSignals"),
        (Ev::Dependants, "kDependantSignals"),
    ] {
        let text = cx.key(text).value();
        let symbol = cx.new_symbol(text)?;
        d.put(cx, at, symbol)?;
    }
    for (at, name) in [(Ev::ControllerSignal, "#signal"), (Ev::Brand, "#brand")] {
        let name = cx.new_private_name(name);
        d.put(cx, at, name.value())?;
    }
    let none = Local::undefined();
    let parent = d.item(cx, Ev::EventTarget).as_function();
    let class = cx.new_host_class(signal_table, d.value(), parent)?;
    d.put(cx, Ev::Signal, class)?;
    let proto = js::get(cx, class, "prototype")?;
    d.put(cx, Ev::SignalProto, proto)?;
    if let Some(proto) = proto.as_object() {
        cx.define_host_members(proto, handler_table, d.value())?;
        for (at, name) in [
            (Ev::SignalNew, Ev::NewListener),
            (Ev::SignalRemove, Ev::RemoveListener),
        ] {
            let name = d.key(cx, name)?;
            let hook = js::get_key(cx, proto.into(), name)?;
            d.put(cx, at, hook)?;
        }
        // The object has room for 2 more fields: the ones of `followed_model`.
        let (one, two) = (d.key(cx, Ev::Dependants)?, d.key(cx, Ev::Timeout)?);
        let mut fields = [(one, none); FIELDS.len() + 2];
        for (slot, at) in fields.iter_mut().zip(FIELDS) {
            slot.0 = d.key(cx, at)?;
        }
        if let Some(last) = fields.last_mut() {
            last.0 = two;
        }
        let like = cx.new_template(proto, &fields);
        cx.delete(like, two)?;
        cx.delete(like, one)?;
        d.put(cx, Ev::LikeSignal, like)?;
        let abort = cx.key("abort").value();
        d.put(cx, Ev::KeyAbort, abort)?;
    }
    let controller = cx.new_host_class(controller_table, d.value(), None)?;
    let proto = js::get(cx, controller, "prototype")?;
    d.put(cx, Ev::ControllerProto, proto)?;
    if let Some(proto) = proto.as_object() {
        let name = d.key(cx, Ev::ControllerSignal)?;
        let like = cx.new_template(proto, &[(name, none)]);
        d.put(cx, Ev::LikeController, like)?;
    }
    let record = cx.new_object();
    cx.create_data_property_or_throw(record, "AbortController", controller)?;
    cx.create_data_property_or_throw(record, "AbortSignal", class)?;
    Ok(record.into())
}

/// `aborted(signal, resource)` of `node:util`: a promise that the abort resolves, as long as `resource` lives.
pub(super) fn when_aborted<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    signal: Local<'s>,
    resource: Local<'s>,
) -> JsResult<Local<'s>> {
    super::get(cx, k, RECORD)?;
    let d = data_of(cx, k)?;
    if !is_signal(cx, d, signal)? {
        return Err(fail::webidl(cx, "signal is not of type AbortSignal."));
    }
    let any = validate::ALLOW_ARRAY | validate::ALLOW_FUNCTION;
    validate::object(cx, resource, "resource".into(), any)?;
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let is_over = js::get(cx, signal, "aborted")?;
    if js::truthy(cx, is_over) {
        cx.resolve_pending(promise, Local::undefined())?;
        return Ok(promise.into());
    }
    let f = cx.new_builtin_closure(resolve_first, "", 1, promise);
    let abort = d.item(cx, Ev::KeyAbort);
    let options = target::Options::weak_once(resource);
    target::add(cx, d, signal, (abort, f.into()), &options)?;
    Ok(promise.into())
}

/// An abort of `signal` aborts `controller` too, as long as `owner` lives.
pub(super) fn forward<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    signal: Local<'s>,
    controller: Local<'s>,
    owner: Local<'s>,
) -> JsResult<()> {
    let d = data_of(cx, k)?;
    let data = cx.new_record(&[controller]);
    let f = cx.new_builtin_closure(abort_it, "", 0, data);
    let abort = d.item(cx, Ev::KeyAbort);
    target::add(
        cx,
        d,
        signal,
        (abort, f.into()),
        &target::Options::weak_once(owner),
    )?;
    Ok(())
}

/// The closure data has the controller.
fn abort_it<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee()).as_array();
    let Some(controller) = record.and_then(|r| cx.record_item(r, 0)) else {
        return Ok(Local::undefined());
    };
    let f = js::get(cx, controller, "abort")?;
    fail::call(cx, f, controller, &[], "ac.abort")
}

/// The closure data is the promise; the argument is its value.
fn resolve_first<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(promise) = cx.closure_data(args.callee()).as_object() {
        cx.resolve_pending(promise, args.get(0))?;
    }
    Ok(Local::undefined())
}

/// `transferableAbortSignal(signal)`: the check, and the mark.
pub(super) fn make_transferable<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    signal: Local<'s>,
) -> JsResult<()> {
    super::get(cx, k, RECORD)?;
    let d = data_of(cx, k)?;
    if signal.is_undefined_or_null() || !is_signal(cx, d, signal)? {
        return Err(fail::arg_type(cx, "signal", "AbortSignal", signal));
    }
    Ok(())
}

/// `n.unref(timeout)`: the timer does not keep the event loop alive (the option `ref: false` of
/// `lib/timers_interval.ts`).
pub(super) fn host_unref<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    timers::set_ref_from(cx, k, args.get(0), false)?;
    Ok(Local::undefined())
}

/// Returns `Some(stamp)` when creating an internal `AbortController` that never escapes to user JS
/// and calling `ac.abort()` at the end of `pipelineImpl` cannot invoke any user hook.
/// `cached_stamp` caches ONLY structural/prototype/accessor/absent-property checks per
/// `prototype_changes()` epoch (`now * 2` when `AbortController` is not yet loaded;
/// `now * 2 + 1` when loaded). Writable data properties (`AbortController.prototype.abort`,
/// `EventTarget.prototype.dispatchEvent`, `EventTarget.prototype[kHybridDispatch]`,
/// `AbortSignal.prototype.constructor`, `EventTarget[kIsEventTarget]`,
/// `Function.prototype[Symbol.hasInstance]`) and lazy `K.mods` presence are ALWAYS checked live
/// so overwriting an existing data property on a prototype is detected immediately.
pub(super) fn controller_unmodified<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    cached_stamp: Local<'s>,
) -> JsResult<Option<f64>> {
    let Some(now) = cx.prototype_changes() else {
        return Ok(None);
    };
    let Some(ac_rec) = keep::mods_get(cx, k, RECORD)? else {
        // AbortController is not yet instantiated; also ensure EventTarget and DOMException
        // have not been loaded and patched.
        if keep::mods_get(cx, k, super::event_target::EVENT_TARGET)?.is_some()
            || keep::mods_get(cx, k, clone::DOMEXCEPTION)?.is_some()
        {
            return Ok(None);
        }
        let stamp = f64::from(now) * 4.0;
        if Local::number(stamp).is_same_bits(&cached_stamp) {
            return Ok(Some(stamp));
        }
        if !obj_proto_clean_for_abort(cx) {
            return Ok(None);
        }
        return Ok(Some(stamp));
    };
    let Some(ac_rec) = ac_rec.as_object() else {
        return Ok(None);
    };
    let k_ac = cx.key("AbortController");
    let Some(ac_ctor) = cx
        .stored_prop(ac_rec.into(), k_ac)
        .and_then(|v| v.as_object())
    else {
        return Ok(None);
    };
    if !cx.runs_host(ac_ctor, new_controller_class) {
        return Ok(None);
    }
    let k_proto = cx.key("prototype");
    let Some(ac_proto) = cx
        .stored_prop(ac_ctor.into(), k_proto)
        .and_then(|v| v.as_object())
    else {
        return Ok(None);
    };
    // Live check on writable data property `AbortController.prototype.abort`.
    let k_abort = cx.key("abort");
    let Some(abort_fn) = cx.kept_prop(ac_proto.into(), k_abort) else {
        return Ok(None);
    };
    if !cx.runs_host(abort_fn, controller_abort) {
        return Ok(None);
    }
    let Some(d) = Data::from(cx.closure_data(abort_fn)) else {
        return Ok(None);
    };
    if !ac_proto.is_same_bits(&d.item(cx, Ev::ControllerProto)) {
        return Ok(None);
    }
    // Live checks on all other writable data properties reachable from `ac.abort()`.
    let Some(sig_ctor) = d.item(cx, Ev::Signal).as_object() else {
        return Ok(None);
    };
    let Some(sig_proto) = d.item(cx, Ev::SignalProto).as_object() else {
        return Ok(None);
    };
    let Some(target_proto) = d.item(cx, Ev::TargetProto).as_object() else {
        return Ok(None);
    };
    let hybrid_key = d.key(cx, Ev::HybridDispatch)?;
    let is_et_key = d.key(cx, Ev::IsEventTarget)?;
    let k_dispatch = cx.key("dispatchEvent");
    let k_ctor = cx.key("constructor");
    if !cx
        .kept_prop(target_proto.into(), k_dispatch)
        .is_some_and(|f| cx.runs_host(f, target::dispatch_event))
        || !cx
            .kept_prop(target_proto.into(), hybrid_key)
            .is_some_and(|f| cx.runs_host(f, target::hybrid_dispatch))
        || !cx
            .kept_prop(sig_proto.into(), k_ctor)
            .is_some_and(|v| v.is_same_bits(&sig_ctor))
    {
        return Ok(None);
    }
    let Some(et_ctor) = d.item(cx, Ev::EventTarget).as_object() else {
        return Ok(None);
    };
    // `sig_ctor` (`AbortSignal`) and `event_ctor` (`Event`) are non-prototype constructor objects
    // without `FLAG_IS_PROTOTYPE`, so mutations to their own properties or `[[Prototype]]` do not
    // bump `prototype_changes()` and MUST be checked live before consulting `cached_stamp`.
    if cx
        .kept_prop(et_ctor.into(), is_et_key)
        .and_then(|v| v.as_bool())
        != Some(true)
        || cx.has_own_property(sig_ctor, is_et_key)?
        || cx
            .kept_prop(sig_ctor.into(), is_et_key)
            .and_then(|v| v.as_bool())
            != Some(true)
        || !cx.get_prototype_of(sig_ctor)?.is_same_bits(&et_ctor)
    {
        return Ok(None);
    }
    let event_opt = d.item(cx, Ev::Event).as_object();
    if let Some(event_ctor) = event_opt {
        let has_inst = cx.well_known_symbol(WellKnownSymbol::HAS_INSTANCE);
        let fn_proto = cx.intrinsic(IntrinsicId::FunctionPrototype);
        let expected_hi = d.item(cx, Ev::HasInstance);
        if !cx
            .kept_prop(fn_proto.into(), has_inst.into())
            .is_some_and(|v| v.is_same_bits(&expected_hi))
            || !cx
                .kept_prop(event_ctor.into(), has_inst.into())
                .is_some_and(|v| v.is_same_bits(&expected_hi))
            || !cx.get_prototype_of(event_ctor)?.is_same_bits(&fn_proto)
        {
            return Ok(None);
        }
    }

    let stamp = f64::from(now) * 4.0 + if event_opt.is_some() { 3.0 } else { 1.0 };
    if Local::number(stamp).is_same_bits(&cached_stamp) {
        return Ok(Some(stamp));
    }
    if !controller_structure_unmodified(cx, d, ac_proto, sig_proto, target_proto)? {
        return Ok(None);
    }
    Ok(Some(stamp))
}

#[cold]
#[inline(never)]
fn obj_proto_clean_for_abort<'s>(cx: &mut Cx<'s>) -> bool {
    const NAMES: &[&str] = &[
        "abort",
        "signal",
        "aborted",
        "dispatchEvent",
        "type",
        "bubbles",
        "cancelable",
        "composed",
    ];
    let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    for &name in NAMES {
        let key = cx.key(name);
        if !cx.reads_undefined(obj_proto, key) {
            return false;
        }
    }
    true
}

#[cold]
#[inline(never)]
fn controller_structure_unmodified<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    ac_proto: Local<'s, JsObject>,
    sig_proto: Local<'s, JsObject>,
    target_proto: Local<'s, JsObject>,
) -> JsResult<bool> {
    if !obj_proto_clean_for_abort(cx) {
        return Ok(false);
    }
    let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    if cx
        .get_prototype_of(ac_proto)?
        .as_object()
        .is_none_or(|p| !p.is_same_bits(&obj_proto))
    {
        return Ok(false);
    }
    let Some(sig_get) = cx.get_own_property(ac_proto, "signal")?.and_then(|d| d.get) else {
        return Ok(false);
    };
    if !cx.runs_host(sig_get, controller_signal) {
        return Ok(false);
    }
    if cx
        .get_prototype_of(sig_proto)?
        .as_object()
        .is_none_or(|p| !p.is_same_bits(&target_proto))
        || cx
            .get_prototype_of(target_proto)?
            .as_object()
            .is_none_or(|p| !p.is_same_bits(&obj_proto))
    {
        return Ok(false);
    }
    let Some(aborted_get) = cx
        .get_own_property(sig_proto, "aborted")?
        .and_then(|d| d.get)
    else {
        return Ok(false);
    };
    if !cx.runs_host(aborted_get, aborted) {
        return Ok(false);
    }
    let hybrid_key = d.key(cx, Ev::HybridDispatch)?;
    let dep_key = d.key(cx, Ev::Dependants)?;
    if cx.get_own_property(sig_proto, "dispatchEvent")?.is_some()
        || cx.get_own_property(sig_proto, hybrid_key)?.is_some()
        || !cx.reads_undefined(sig_proto, dep_key)
    {
        return Ok(false);
    }
    if let Some(event_proto) = d.item(cx, Ev::EventProto).as_object() {
        if cx
            .get_prototype_of(event_proto)?
            .as_object()
            .is_none_or(|p| !p.is_same_bits(&obj_proto))
        {
            return Ok(false);
        }
        let type_key = d.key(cx, Ev::KeyType)?;
        let Some(type_get) = cx
            .get_own_property(event_proto, type_key)?
            .and_then(|d| d.get)
        else {
            return Ok(false);
        };
        if !type_get.is_same_bits(&d.item(cx, Ev::GetType)) {
            return Ok(false);
        }
        let prev_key = d.key(cx, Ev::KeyPrevented)?;
        let Some(prev_get) = cx
            .get_own_property(event_proto, prev_key)?
            .and_then(|d| d.get)
        else {
            return Ok(false);
        };
        if !prev_get.is_same_bits(&d.item(cx, Ev::GetPrevented)) {
            return Ok(false);
        }
        if !event::is_quiet(cx, d, event_proto)? {
            return Ok(false);
        }
    }
    is_quiet(cx, d, sig_proto)
}

fn global_abort_controller<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    global_value(cx, &args, "AbortController", RECORD)
}

fn global_abort_signal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    global_value(cx, &args, "AbortSignal", RECORD)
}

// ---- the fields of a signal ------------------------------------------------------------------------

/// The model of a signal that another one follows: a hash, which is a hidden field that each target of a WeakRef gets
/// (`[[KeptAlive]]` is a Set), then `kDependantSignals`.
fn followed_model<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<()> {
    let (like, none) = (d.object(cx, Ev::LikeSignal)?, Local::undefined());
    if let Some(o) = cx.new_object_from(like, &[none; FIELDS.len()]) {
        weak_ref(cx, o);
        let key = d.key(cx, Ev::Dependants)?;
        cx.create_data_property_or_throw(o, key, none)?;
        d.put(cx, Ev::LikeFollowed, o)?;
    }
    Ok(())
}

/// Field `i` of a signal that has the fields of a signal in their places, also when it follows another one, has a
/// timeout or got a property of the program: then a read of it runs no code.
#[inline(always)]
fn short_field<'s>(cx: &Cx<'s>, d: Data<'s>, signal: Local<'s>, i: usize) -> Option<Local<'s>> {
    let key = d.short_key(cx, *FIELDS.get(i)?)?;
    cx.field_at(signal, key, i)
}

/// `signal[FIELDS[i]]`.
#[inline(never)]
fn get<'s>(cx: &mut Cx<'s>, d: Data<'s>, signal: Local<'s>, i: usize) -> JsResult<Local<'s>> {
    if let Some(v) = short_field(cx, d, signal, i) {
        return Ok(v);
    }
    let key = d.key(cx, FIELDS.get(i).copied().unwrap_or(Ev::Aborted))?;
    js::get_key(cx, signal, key)
}

/// `!!signal[FIELDS[i]]`.
#[inline(never)]
fn is_on<'s>(cx: &mut Cx<'s>, d: Data<'s>, signal: Local<'s>, i: usize) -> JsResult<bool> {
    let v = get(cx, d, signal, i)?;
    Ok(js::truthy(cx, v))
}

/// `signal[FIELDS[i]] = v`.
#[inline(never)]
fn put<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    signal: Local<'s>,
    i: usize,
    v: Local<'s>,
) -> JsResult<()> {
    if let Some(like) = d.like(cx, Ev::LikeSignal)
        && cx.set_field_of(signal, like, i, v)
    {
        return Ok(());
    }
    let key = d.key(cx, FIELDS.get(i).copied().unwrap_or(Ev::Aborted))?;
    cx.put(signal, key, v)
}

/// `signal[at]` for a symbol that a signal gets later.
#[inline(never)]
fn late<'s>(cx: &mut Cx<'s>, d: Data<'s>, signal: Local<'s>, at: Ev) -> JsResult<Local<'s>> {
    let key = d.key(cx, at)?;
    js::get_key(cx, signal, key)
}

#[inline(never)]
fn put_late<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    signal: Local<'s>,
    at: Ev,
    v: Local<'s>,
) -> JsResult<()> {
    let key = d.key(cx, at)?;
    cx.put(signal, key, v)
}

/// `signal[kSourceSignals]?.size`, as a truth value.
#[inline(never)]
fn has_sources<'s>(cx: &mut Cx<'s>, d: Data<'s>, signal: Local<'s>) -> JsResult<bool> {
    let sources = late(cx, d, signal, Ev::Sources)?;
    if sources.is_undefined_or_null() {
        return Ok(false);
    }
    if cx.object_class(sources) != Some(ObjectClass::Set) {
        let size = js::get(cx, sources, "size")?;
        return Ok(js::truthy(cx, size));
    }
    Ok(cx.collection_size(sources, ObjectClass::Set)? != 0)
}

fn new_set<'s>(cx: &mut Cx<'s>) -> Local<'s> {
    let proto = cx.intrinsic(IntrinsicId::SetPrototype);
    cx.new_collection(proto, ObjectClass::Set).into()
}

fn weak_ref<'s>(cx: &mut Cx<'s>, target: Local<'s, JsObject>) -> Local<'s> {
    let proto = cx.intrinsic(IntrinsicId::WeakRefPrototype);
    cx.new_weak_ref(proto, target).into()
}

// ---- new signals -----------------------------------------------------------------------------------

/// The `init` of `new AbortSignal(kDontThrowSymbol, init)`.
struct Init<'s> {
    aborted: Local<'s>,
    reason: Local<'s>,
    composite: Local<'s>,
    /// The names that node's literal does not have: `Object.prototype` can give them. (None for `kEmptyObject`,
    /// which has no prototype.)
    open: &'static [&'static str],
}

impl<'s> Init<'s> {
    fn none() -> Init<'s> {
        let no = Local::boolean(false);
        Init {
            aborted: no,
            reason: Local::undefined(),
            composite: no,
            open: &[],
        }
    }

    /// The reads of the constructor: `v` for a name that the literal has, else what a prototype gives.
    fn read(&self, cx: &mut Cx<'s>, name: &str, v: Local<'s>) -> JsResult<Local<'s>> {
        if !self.open.contains(&name) {
            return Ok(v);
        }
        let literal = cx.new_object();
        let found = js::get(cx, literal, name)?;
        Ok(if found.is_undefined() { v } else { found })
    }
}

/// Whether no object of the prototype chain of a signal has a key that the constructor writes.
#[inline(never)]
fn is_quiet<'s>(cx: &mut Cx<'s>, d: Data<'s>, proto: Local<'s, JsObject>) -> JsResult<bool> {
    for at in [Ev::Aborted, Ev::Reason, Ev::Composite] {
        let key = d.key(cx, at)?;
        if !cx.reads_undefined(proto, key) {
            return Ok(false);
        }
    }
    target::is_quiet(cx, d, proto)
}

/// The constructor of node:239-258 for its own callers.
fn new_signal<'s>(cx: &mut Cx<'s>, d: Data<'s>, init: &Init<'s>) -> JsResult<Local<'s, JsObject>> {
    let class = d.object(cx, Ev::Signal)?;
    let proto = d.object(cx, Ev::SignalProto)?;
    let above = cx.get_prototype_of(class)?;
    let (zero, none) = (Local::int32(0), Local::undefined());
    if above.is_same_bits(&d.item(cx, Ev::EventTarget))
        && is_quiet(cx, d, proto)?
        && event::literal_lacks(cx, init.open)
    {
        let no = Local::boolean(false);
        let values = [
            none,
            zero,
            no,
            none,
            init.aborted,
            init.reason,
            init.composite,
            none,
        ];
        let like = d.object(cx, Ev::LikeSignal)?;
        if let Some(o) = cx.new_object_from(like, &values) {
            return Ok(o);
        }
    }
    let o = js::above(cx, class, &[], class.into())?;
    // `#brand`: such a signal is in a WeakSet, for [`is_signal`].
    if d.item(cx, Ev::Branded).is_undefined() {
        let set = cx.new_collection(Local::null(), ObjectClass::WeakSet);
        d.put(cx, Ev::Branded, set)?;
    }
    let branded = d.item(cx, Ev::Branded);
    cx.collection_set(branded, ObjectClass::WeakSet, o, none)?;
    let this = o.into();
    target::put_state(cx, d, this, slot::MAX, zero)?;
    let aborted = init.read(cx, "aborted", init.aborted)?;
    let reason = init.read(cx, "reason", init.reason)?;
    // (a program sees no more of it than the read)
    init.read(cx, "transferable", none)?;
    let composite = init.read(cx, "composite", init.composite)?;
    put(cx, d, this, field::ABORTED, aborted)?;
    put(cx, d, this, field::REASON, reason)?;
    put(cx, d, this, field::COMPOSITE, composite)?;
    Ok(o)
}

/// `#brand in value`.
fn is_signal<'s>(cx: &mut Cx<'s>, d: Data<'s>, value: Local<'s>) -> JsResult<bool> {
    let brand = d.key(cx, Ev::Brand)?;
    if cx.private_get(value, brand).is_some() {
        return Ok(true);
    }
    let branded = d.item(cx, Ev::Branded);
    if branded.is_undefined() || !value.is_object() {
        return Ok(false);
    }
    cx.collection_has(branded, ObjectClass::WeakSet, value)
}

/// A program cannot make a signal.
fn new_signal_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if new_target.is_undefined() {
        return Err(fail::no_new(cx, &args, "AbortSignal"));
    }
    Err(fail::illegal_constructor(cx))
}

/// `new DOMException('This operation was aborted', 'AbortError')`: the first value of `reason`.
fn reason_of<'s>(cx: &mut Cx<'s>, reason: Local<'s>) -> JsResult<Local<'s>> {
    if !reason.is_undefined() {
        return Ok(reason);
    }
    let k = keep::of_global(cx)?;
    clone::new_dom_exception(cx, k, "This operation was aborted", "AbortError")
}

/// `AbortSignal.abort(reason)`.
fn abort_static<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let reason = reason_of(cx, args.get(0))?;
    let init = Init {
        aborted: Local::boolean(true),
        reason,
        composite: Local::boolean(false),
        open: &["transferable", "composite"],
    };
    Ok(new_signal(cx, d, &init)?.into())
}

// ---- timeout -----------------------------------------------------------------------------------------

/// The registry at the item `at`, made at the first use with the cleanup function `f`.
fn registry<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    at: Ev,
    f: ep9_vm::HostFn,
    data: Local<'s>,
) -> JsResult<Local<'s>> {
    let made = d.item(cx, at);
    if !made.is_undefined() {
        return Ok(made);
    }
    let cleanup = cx.new_builtin_closure(f, "", 1, data);
    let proto = cx.intrinsic(IntrinsicId::FinalizationRegistryPrototype);
    let made = cx.new_finalization_registry(proto, cleanup).into();
    d.put(cx, at, made)?;
    Ok(made)
}

fn clear_timeouts<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Local<'s>> {
    let k = keep::of_global(cx)?;
    let data = keep::timers(cx, k)?;
    registry(cx, d, Ev::ClearTimeouts, timers::clear_timeout, data)
}

/// validateUint32(value, 'delay').
fn check_delay<'s>(cx: &mut Cx<'s>, value: Local<'s>) -> JsResult<()> {
    let Some(n) = value.as_number() else {
        return Err(fail::arg_type(cx, "delay", "number", value));
    };
    let range = if n.trunc() != n || !n.is_finite() {
        "an integer"
    } else if !(0.0..=f64::from(u32::MAX)).contains(&n) {
        ">= 0 && <= 4294967295"
    } else {
        return Ok(());
    };
    Err(fail::out_of_range(cx, "delay", range, value))
}

/// `AbortSignal.timeout(delay)`: the timer has a WeakRef of the signal, does not keep the process open, and is
/// cleared when the signal is collected (node:202-217, 305-314).
fn timeout<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let delay = args.get(0);
    check_delay(cx, delay)?;
    let signal = new_signal(cx, d, &Init::none())?;
    put_late(cx, d, signal.into(), Ev::Timeout, Local::boolean(true))?;
    let weak = weak_ref(cx, signal);
    let data = cx.new_record(&[d.value(), weak]);
    let expired = cx.new_builtin_closure(timeout_expired, "", 0, data);
    let k = keep::of_global(cx)?;
    let timers_of = keep::timers(cx, k)?;
    let set_timeout = cx.new_builtin_closure(timers::set_timeout, "setTimeout", 2, timers_of);
    let timer = js::call(
        cx,
        set_timeout.into(),
        Local::undefined(),
        &[expired.into(), delay],
    )?;
    timers::set_ref_from(cx, k, timer, false)?;
    let registry = clear_timeouts(cx, d)?;
    cx.finalization_registry_register(registry, signal, timer, signal)?;
    Ok(signal.into())
}

fn timeout_expired<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut parts = [Local::undefined(); 2];
    if let Some(data) = cx.closure_data(args.callee()).as_array() {
        cx.dense_items(data, 0, &mut parts);
    }
    let [d, weak] = parts;
    let Some(d) = Data::from(d) else {
        return Ok(Local::undefined());
    };
    let signal = js::deref(cx, weak, "weakRef")?;
    if signal.is_undefined() {
        return Ok(signal);
    }
    let registry = clear_timeouts(cx, d)?;
    cx.finalization_registry_unregister(registry, signal)?;
    release(cx, d, signal)?;
    let k = keep::of_global(cx)?;
    let text = "The operation was aborted due to timeout";
    let reason = clone::new_dom_exception(cx, k, text, "TimeoutError")?;
    abort_signal(cx, d, signal, reason)?;
    Ok(Local::undefined())
}

// ---- signals that live although nobody holds them --------------------------------------------------------

/// `gcPersistentSignals.add(signal)`.
fn persist<'s>(cx: &mut Cx<'s>, d: Data<'s>, signal: Local<'s>) -> JsResult<()> {
    if d.item(cx, Ev::Persistent).is_undefined() {
        let set = new_set(cx);
        d.put(cx, Ev::Persistent, set)?;
    }
    let set = d.item(cx, Ev::Persistent);
    cx.collection_set(set, ObjectClass::Set, signal, Local::undefined())
}

/// `gcPersistentSignals.delete(signal)`.
fn release<'s>(cx: &mut Cx<'s>, d: Data<'s>, signal: Local<'s>) -> JsResult<()> {
    let set = d.item(cx, Ev::Persistent);
    if !set.is_undefined() {
        cx.collection_delete(set, ObjectClass::Set, signal)?;
    }
    Ok(())
}

// ---- signals that follow others ------------------------------------------------------------------------------

/// The cleanup of `dependantSignalsCleanupRegistry` (node:88-97): a signal of `any` was collected.
fn dependant_gone<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let none = Local::undefined();
    let mut held = [none; 2];
    if let Some(list) = args.get(0).as_array() {
        cx.dense_items(list, 0, &mut held);
    }
    let [source_ref, dependant_ref] = held;
    let registry = sources_registry(cx, d)?;
    // (the WeakRef of the source is the token)
    if cx.can_be_held_weakly(source_ref) {
        cx.finalization_registry_unregister(registry, source_ref)?;
    }
    let source = js::deref(cx, source_ref, "sourceSignalRef")?;
    if !source.is_undefined() {
        let set = late(cx, d, source, Ev::Dependants)?;
        cx.collection_delete(set, ObjectClass::Set, dependant_ref)?;
    }
    Ok(none)
}

/// The cleanup of `sourceSignalsCleanupRegistry` (node:101-111): a source was collected.
fn source_gone<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let none = Local::undefined();
    let mut held = [none; 2];
    if let Some(list) = args.get(0).as_array() {
        cx.dense_items(list, 0, &mut held);
    }
    let [source_ref, composed_ref] = held;
    let composed = js::deref(cx, composed_ref, "composedSignalRef")?;
    if !composed.is_undefined() {
        let set = late(cx, d, composed, Ev::Sources)?;
        cx.collection_delete(set, ObjectClass::Set, source_ref)?;
        if cx.collection_size(set, ObjectClass::Set)? == 0 {
            // It will no longer abort: nothing keeps it alive for that.
            release(cx, d, composed)?;
        }
    }
    Ok(none)
}

fn sources_registry<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Local<'s>> {
    registry(cx, d, Ev::SourceGone, source_gone, d.value())
}

/// `for (const sourceSignalWeakRef of signal[kSourceSignals])`.
fn sources_of<'s>(cx: &mut Cx<'s>, sources: Local<'s>) -> JsResult<CollectionCursor<'s>> {
    if cx.object_class(sources) != Some(ObjectClass::Set) {
        return Err(cx.throw_type_error("signal[kSourceSignals] is not iterable"));
    }
    cx.collection_cursor(sources, ObjectClass::Set)
}

/// node's `refreshCompositeSignal(signal)`: a source that is aborted aborts it now.
fn refresh<'s>(cx: &mut Cx<'s>, d: Data<'s>, signal: Local<'s>) -> JsResult<()> {
    if !is_on(cx, d, signal, field::COMPOSITE)?
        || is_on(cx, d, signal, field::ABORTED)?
        || !has_sources(cx, d, signal)?
    {
        return Ok(());
    }
    let sources = late(cx, d, signal, Ev::Sources)?;
    let mut cursor = sources_of(cx, sources)?;
    while let Some((weak, _)) = cx.collection_next(&mut cursor) {
        cx.poll_interrupt()?;
        let source = js::deref(cx, weak, "sourceSignalWeakRef")?;
        if source.is_undefined() {
            let sources = late(cx, d, signal, Ev::Sources)?;
            cx.collection_delete(sources, ObjectClass::Set, weak)?;
            continue;
        }
        if is_on(cx, d, source, field::ABORTED)? {
            let reason = get(cx, d, source, field::REASON)?;
            return abort_signal(cx, d, signal, reason);
        }
    }
    Ok(())
}

/// node's `followCompositeSignal(signal)`: its sources know it.
fn follow<'s>(cx: &mut Cx<'s>, d: Data<'s>, signal: Local<'s>) -> JsResult<()> {
    let following = late(cx, d, signal, Ev::Following)?;
    if js::truthy(cx, following)
        || is_on(cx, d, signal, field::ABORTED)?
        || !has_sources(cx, d, signal)?
    {
        return Ok(());
    }
    let Some(this) = signal.as_object() else {
        return Ok(());
    };
    let mut result_ref = late(cx, d, signal, Ev::ResultRef)?;
    if result_ref.is_undefined_or_null() {
        result_ref = weak_ref(cx, this);
        put_late(cx, d, signal, Ev::ResultRef, result_ref)?;
    }
    let sources = late(cx, d, signal, Ev::Sources)?;
    let mut cursor = sources_of(cx, sources)?;
    while let Some((weak, _)) = cx.collection_next(&mut cursor) {
        cx.poll_interrupt()?;
        let source = js::deref(cx, weak, "sourceSignalWeakRef")?;
        if source.is_undefined() {
            let sources = late(cx, d, signal, Ev::Sources)?;
            cx.collection_delete(sources, ObjectClass::Set, weak)?;
            continue;
        }
        if is_on(cx, d, source, field::ABORTED)? {
            let reason = get(cx, d, source, field::REASON)?;
            return abort_signal(cx, d, signal, reason);
        }
        if late(cx, d, source, Ev::Dependants)?.is_undefined_or_null() {
            let set = new_set(cx);
            put_late(cx, d, source, Ev::Dependants, set)?;
            if d.item(cx, Ev::LikeFollowed).is_undefined() {
                followed_model(cx, d)?;
            }
        }
        let set = late(cx, d, source, Ev::Dependants)?;
        let name = "sourceSignal[kDependantSignals].add";
        js::expect(cx, set, ObjectClass::Set, "add", name)?;
        cx.collection_set(set, ObjectClass::Set, result_ref, Local::undefined())?;
        let held = cx.new_record(&[weak, result_ref]);
        let registry_of = registry(cx, d, Ev::DependantGone, dependant_gone, d.value())?;
        cx.finalization_registry_register(registry_of, signal, held, Local::undefined())?;
        let registry_of = sources_registry(cx, d)?;
        cx.finalization_registry_register(registry_of, source, held, weak)?;
    }
    put_late(cx, d, signal, Ev::Following, Local::boolean(true))
}

/// The Web IDL conversion of the argument of `any` to `sequence<AbortSignal>`.
fn signal_list<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    signals: Local<'s>,
) -> JsResult<Local<'s, JsArray>> {
    const REFUSED: &str = "signals cannot be converted to sequence.";
    let mut next = Local::undefined();
    let mut iterator = Local::undefined();
    if signals.is_object() {
        let key = cx.well_known_symbol(WellKnownSymbol::ITERATOR);
        let method = js::get_key(cx, signals, key.into())?;
        if method.is_callable() {
            iterator = js::call(cx, method, signals, &[])?;
        }
    }
    if iterator.is_object() {
        next = js::get(cx, iterator, "next")?;
    }
    if !next.is_callable() {
        return Err(fail::webidl(cx, REFUSED));
    }
    let list = cx.new_array();
    let mut n = 0;
    loop {
        // (`next` can be a host function, so nothing in this loop is sure to poll)
        cx.poll_interrupt()?;
        let result = js::call(cx, next, iterator, &[])?;
        let Some(result) = result.as_object() else {
            return Err(fail::webidl(cx, REFUSED));
        };
        let done = js::get(cx, result, "done")?;
        if js::truthy(cx, done) {
            return Ok(list);
        }
        let signal = js::get(cx, result, "value")?;
        if !is_signal(cx, d, signal)? {
            let text = format!("signals[{n}] is not of type AbortSignal.");
            return Err(fail::webidl(cx, &text));
        }
        cx.create_data_property_index_or_throw(list, n, signal)?;
        n += 1;
    }
}

/// The TypeError of `resultSignal[kSourceSignals].add(..)` when a setter on a prototype took the Set.
fn add_to<'s>(cx: &mut Cx<'s>, set: Local<'s>) -> JsResult<()> {
    let name = "resultSignal[kSourceSignals].add";
    js::expect(cx, set, ObjectClass::Set, "add", name)
}

/// `AbortSignal.any(signals)` (node:320-389).
fn any<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let list = signal_list(cx, d, args.get(0))?;
    let yes = Local::boolean(true);
    let init = Init {
        composite: yes,
        open: &["aborted", "reason", "transferable"],
        ..Init::none()
    };
    let result: Local<'s> = new_signal(cx, d, &init)?.into();
    let n = cx.array_length(list).unwrap_or(0);
    if n == 0 {
        return Ok(result);
    }
    let set = new_set(cx);
    put_late(cx, d, result, Ev::Sources, set)?;
    let mut has_timeout = false;
    for i in 0..n {
        cx.poll_interrupt()?;
        let Some(signal) = cx.dense_element(list, i) else {
            continue;
        };
        let timeout = late(cx, d, signal, Ev::Timeout)?;
        if js::truthy(cx, timeout) {
            has_timeout = true;
            // It lives from now on, as with a listener.
            persist(cx, d, signal)?;
        }
        refresh(cx, d, signal)?;
        if is_on(cx, d, signal, field::ABORTED)? {
            let reason = get(cx, d, signal, field::REASON)?;
            abort_signal(cx, d, result, reason)?;
            return Ok(result);
        }
        if !is_on(cx, d, signal, field::COMPOSITE)? {
            if let Some(signal) = signal.as_object() {
                let weak = weak_ref(cx, signal);
                let set = late(cx, d, result, Ev::Sources)?;
                add_to(cx, set)?;
                cx.collection_set(set, ObjectClass::Set, weak, Local::undefined())?;
            }
            continue;
        }
        let sources = late(cx, d, signal, Ev::Sources)?;
        if !js::truthy(cx, sources) {
            continue;
        }
        let sources = late(cx, d, signal, Ev::Sources)?;
        let mut cursor = sources_of(cx, sources)?;
        while let Some((weak, _)) = cx.collection_next(&mut cursor) {
            cx.poll_interrupt()?;
            let source = js::deref(cx, weak, "sourceSignalWeakRef")?;
            if !js::truthy(cx, source) {
                continue;
            }
            if is_on(cx, d, source, field::ABORTED)? {
                let reason = get(cx, d, source, field::REASON)?;
                abort_signal(cx, d, result, reason)?;
                return Ok(result);
            }
            let set = late(cx, d, result, Ev::Sources)?;
            add_to(cx, set)?;
            cx.collection_set(set, ObjectClass::Set, weak, Local::undefined())?;
        }
    }
    if has_timeout && has_sources(cx, d, result)? {
        put_late(cx, d, result, Ev::Timeout, yes)?;
    }
    // The state stays right when a source is collected before anybody looks at this signal.
    follow(cx, d, result)?;
    Ok(result)
}

// ---- the members of a signal ------------------------------------------------------------------------------------

/// `validateThisAbortSignal(this)`, then `refreshCompositeSignal(this)`.
fn check<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> JsResult<()> {
    if this.is_undefined_or_null() || get(cx, d, this, field::ABORTED)?.is_undefined() {
        return Err(fail::invalid_this(cx, "AbortSignal"));
    }
    refresh(cx, d, this)
}

fn aborted<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    check(cx, d, this)?;
    is_on(cx, d, this, field::ABORTED).map(Local::boolean)
}

/// `aborted` of a signal that follows no other one, or is aborted; `None` says nothing. (As in node, the 2 properties
/// say all: whether `signal` is a signal is no question.)
#[inline(always)]
fn short_aborted<'s>(cx: &Cx<'s>, d: Data<'s>, signal: Local<'s>) -> Option<bool> {
    let aborted = short_field(cx, d, signal, field::ABORTED)?.as_bool()?;
    let composite = short_field(cx, d, signal, field::COMPOSITE)?.as_bool()?;
    (aborted || !composite).then_some(aborted)
}

/// [`aborted`] with no host frame.
struct ShortAborted;

impl HostForm for ShortAborted {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let d = Data::from(data)?;
        short_aborted(cx, d, this).map(Local::boolean)
    }
}

/// [`reason`] with no host frame, for a signal whose `aborted` needs no more steps.
struct ShortReason;

impl HostForm for ShortReason {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let d = Data::from(data)?;
        short_aborted(cx, d, this)?;
        short_field(cx, d, this, field::REASON)
    }
}

fn reason<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    check(cx, d, this)?;
    get(cx, d, this, field::REASON)
}

fn throw_if_aborted<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    if short_aborted(cx, d, this) == Some(false) {
        return Ok(Local::undefined());
    }
    check(cx, d, this)?;
    if is_on(cx, d, this, field::ABORTED)? {
        let reason = get(cx, d, this, field::REASON)?;
        return Err(cx.throw(reason));
    }
    Ok(Local::undefined())
}

/// node's `customInspect(self, { [name]: value }, depth, options)`.
fn custom_inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    (name, value): (&str, Local<'s>),
    args: &Args<'s>,
) -> JsResult<Local<'s>> {
    if event::below_zero(cx, args.get(0))? {
        return Ok(this);
    }
    let options = args.get(1);
    let depth = event::less_depth(cx, options, false)?;
    let options = event::with_depth(cx, options, depth)?;
    let class = js::get(cx, this, "constructor")?;
    let class = js::get(cx, class, "name")?;
    let shown = cx.new_object();
    cx.create_data_property_or_throw(shown, name, value)?;
    event::named_text(cx, class, shown, options)
}

fn signal_inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let aborted = js::get(cx, this, "aborted")?;
    custom_inspect(cx, this, ("aborted", aborted), &args)
}

/// `super[key]` of a method of AbortSignal, read for the receiver `this`.
fn above<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>, at: Ev) -> JsResult<Local<'s>> {
    let proto = d.object(cx, Ev::SignalProto)?;
    let above = cx.get_prototype_of(proto)?;
    let key = d.key(cx, at)?;
    match above.as_object() {
        Some(above) => cx.get_with_receiver(above, key, this),
        None => js::get_key(cx, above, key),
    }
}

/// `this[kTimeout] || (this[kComposite] && this[kSourceSignals]?.size)`.
fn is_long_lived<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> JsResult<bool> {
    let timeout = late(cx, d, this, Ev::Timeout)?;
    Ok(js::truthy(cx, timeout)
        || is_on(cx, d, this, field::COMPOSITE)? && has_sources(cx, d, this)?)
}

/// Whether the hooks of `this` do no more than the ones of EventTarget (`removes`: `kRemoveListener`; `adds`:
/// `kNewListener`): a signal with the shape of a model that follows no other one, and node's own hooks on both
/// prototypes, with no `kTimeout` above. Runs no JS.
pub(super) fn has_plain_hooks<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    (removes, adds): (bool, bool),
) -> JsResult<bool> {
    let read = |at| cx.field_of(this, d.like(cx, at)?, field::COMPOSITE);
    let composite = read(Ev::LikeSignal).or_else(|| read(Ev::LikeFollowed));
    if composite.and_then(|v| v.as_bool()) != Some(false) {
        return Ok(false);
    }
    let (proto, above) = (
        d.object(cx, Ev::SignalProto)?,
        d.object(cx, Ev::TargetProto)?,
    );
    if !cx.get_prototype_of(proto)?.is_same_bits(&above) {
        return Ok(false);
    }
    let has = |cx: &mut Cx<'s>, name, own, over| {
        let name = d.key(cx, name)?;
        Ok(cx.own_is_as(proto, name, d.item(cx, own), false)
            && cx.own_is_as(above, name, d.item(cx, over), false))
    };
    if removes && !has(cx, Ev::RemoveListener, Ev::SignalRemove, Ev::HookRemove)?
        || adds && !has(cx, Ev::NewListener, Ev::SignalNew, Ev::HookNew)?
    {
        return Ok(false);
    }
    let timeout = d.key(cx, Ev::Timeout)?;
    Ok(cx.reads_undefined(proto, timeout))
}

fn is_abort<'s>(cx: &Cx<'s>, d: Data<'s>, ty: Local<'s>) -> bool {
    let abort = d.item(cx, Ev::KeyAbort);
    ty.is_same_bits(&abort) || js::same(cx, ty, abort)
}

/// `!this.aborted`, by the public name.
fn is_open<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<bool> {
    let aborted = js::get(cx, this, "aborted")?;
    Ok(!js::truthy(cx, aborted))
}

/// `[kNewListener](size, type, listener, once, capture, passive, weak)` (node:391-410).
pub(super) fn signal_new_listener<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let list = core::array::from_fn(|i| args.get(i));
    new_listener(cx, d, this, list)?;
    Ok(Local::undefined())
}

/// Its steps.
pub(super) fn new_listener<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: [Local<'s>; 7],
) -> JsResult<()> {
    let f = above(cx, d, this, Ev::NewListener)?;
    let [size, ty, _, _, _, _, weak] = args;
    if cx.runs_host(f, target::new_listener) {
        target::warn_of_leak(cx, d, this, size, ty)?;
    } else {
        fail::call(cx, f, this, &args, "(intermediate value)[kNewListener]")?;
    }
    let is_first = size.as_number() == Some(1.0);
    if is_on(cx, d, this, field::COMPOSITE)?
        && is_abort(cx, d, ty)
        && is_open(cx, this)?
        && is_first
    {
        follow(cx, d, this)?;
    }
    if is_long_lived(cx, d, this)?
        && is_abort(cx, d, ty)
        && is_open(cx, this)?
        && !js::truthy(cx, weak)
        && is_first
    {
        persist(cx, d, this)?;
    }
    Ok(())
}

/// `[kRemoveListener](size, type, listener, capture)` (node:412-418).
pub(super) fn signal_removed_listener<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let list = core::array::from_fn(|i| args.get(i));
    removed_listener(cx, d, this, list)?;
    Ok(Local::undefined())
}

/// Its steps.
pub(super) fn removed_listener<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    args: [Local<'s>; 4],
) -> JsResult<()> {
    let f = above(cx, d, this, Ev::RemoveListener)?;
    if !cx.runs_host(f, target::removed_listener) {
        fail::call(cx, f, this, &args, "(intermediate value)[kRemoveListener]")?;
    }
    let [size, ty, ..] = args;
    if is_long_lived(cx, d, this)? && is_abort(cx, d, ty) && size.as_number() == Some(0.0) {
        release(cx, d, this)?;
    }
    Ok(())
}

fn get_onabort<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let abort = d.item(cx, Ev::KeyAbort);
    target::get_handler(cx, d, this, abort)
}

fn set_onabort<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let abort = d.item(cx, Ev::KeyAbort);
    target::set_handler(cx, d, this, abort, args.get(0))?;
    Ok(Local::undefined())
}

// ---- abort -----------------------------------------------------------------------------------------------------------

/// <https://dom.spec.whatwg.org/#dom-abortsignal-abort> (node:499-562).
fn abort_signal<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    signal: Local<'s>,
    reason: Local<'s>,
) -> JsResult<()> {
    let yes = Local::boolean(true);
    if is_on(cx, d, signal, field::ABORTED)? {
        return Ok(());
    }
    put(cx, d, signal, field::ABORTED, yes)?;
    put(cx, d, signal, field::REASON, reason)?;
    // The signals that follow it are aborted before the first listener runs.
    let dependants = late(cx, d, signal, Ev::Dependants)?;
    let mut list = None;
    if !dependants.is_undefined_or_null() {
        let name = "signal[kDependantSignals]?.forEach";
        js::expect(cx, dependants, ObjectClass::Set, "forEach", name)?;
        let to_abort = cx.new_array();
        let mut n = 0;
        let mut cursor = cx.collection_cursor(dependants, ObjectClass::Set)?;
        while let Some((weak, _)) = cx.collection_next(&mut cursor) {
            cx.poll_interrupt()?;
            let dependant = js::deref(cx, weak, "s")?;
            if js::truthy(cx, dependant) && !is_on(cx, d, dependant, field::ABORTED)? {
                put(cx, d, dependant, field::REASON, reason)?;
                put(cx, d, dependant, field::ABORTED, yes)?;
                cx.create_data_property_index_or_throw(to_abort, n, dependant)?;
                n += 1;
            }
        }
        list = Some((to_abort, n));
    }
    run_abort(cx, d, signal)?;
    if let Some((to_abort, n)) = list {
        for i in 0..n {
            cx.poll_interrupt()?;
            if let Some(dependant) = cx.dense_element(to_abort, i) {
                run_abort(cx, d, dependant)?;
                // It never aborts again: it can be collected, and then its WeakRef leaves the Sets of its sources.
                release(cx, d, dependant)?;
            }
        }
    }
    release(cx, d, signal)?;
    if is_on(cx, d, signal, field::COMPOSITE)? {
        let sources = late(cx, d, signal, Ev::Sources)?;
        if js::truthy(cx, sources) {
            let sources = late(cx, d, signal, Ev::Sources)?;
            let name = "signal[kSourceSignals].forEach";
            js::expect(cx, sources, ObjectClass::Set, "forEach", name)?;
            let mut cursor = cx.collection_cursor(sources, ObjectClass::Set)?;
            while let Some((weak, _)) = cx.collection_next(&mut cursor) {
                cx.poll_interrupt()?;
                let source = js::deref(cx, weak, "sourceWeakRef")?;
                if js::truthy(cx, source) {
                    release(cx, d, source)?;
                }
            }
        }
    }
    Ok(())
}

/// The event `abort` of a signal.
fn run_abort<'s>(cx: &mut Cx<'s>, d: Data<'s>, signal: Local<'s>) -> JsResult<()> {
    let ty = d.item(cx, Ev::KeyAbort);
    let event = event::new_trusted(cx, d, ty)?;
    target::dispatch_public(cx, signal, event.into(), "signal.dispatchEvent")
}

// ---- AbortController ---------------------------------------------------------------------------------------------------

fn new_controller_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(class) = new_target.as_object() else {
        return Err(fail::no_new(cx, &args, "AbortController"));
    };
    let d = Data::of(cx, &args)?;
    let none = Local::undefined();
    let proto = cx.get_prototype_from_constructor(class, IntrinsicId::ObjectPrototype)?;
    if proto.is_same_bits(&d.item(cx, Ev::ControllerProto)) {
        let like = d.object(cx, Ev::LikeController)?;
        if let Some(o) = cx.new_object_from(like, &[none]) {
            return Ok(o.into());
        }
    }
    let name = d.key(cx, Ev::ControllerSignal)?;
    Ok(cx.new_private_object(proto, name, none).into())
}

/// `this.#signal ??= new AbortSignal(kDontThrowSymbol)`.
fn signal_of<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    let name = d.key(cx, Ev::ControllerSignal)?;
    match cx.private_get(this, name) {
        Some(signal) if !signal.is_undefined() => Ok(signal),
        Some(_) => {
            let signal = new_signal(cx, d, &Init::none())?.into();
            cx.private_set(this, name, signal);
            Ok(signal)
        }
        None => Err(fail::no_private_read(cx, this, "#signal")),
    }
}

fn controller_signal<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    signal_of(cx, d, this)
}

/// `signal` of a controller of the model that has made its signal.
struct ShortSignal;

/// Materializes an internal `AbortController` and its `AbortSignal` directly (without invoking
/// any user-installed `AbortController` constructor override or `AbortController.prototype.signal`
/// getter) for a `pipeline` that elided controller creation when prototypes were unmodified.
/// When `already_aborted` is `true`, the signal is initialized already aborted with the standard
/// `AbortError` reason without replaying `AbortController.prototype.abort`.
#[cold]
#[inline(never)]
pub(super) fn materialize_controller<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    already_aborted: bool,
) -> JsResult<(Local<'s>, Local<'s>)> {
    let rec = super::get(cx, k, RECORD)?;
    let ac_ctor = cx.get_v(rec, "AbortController")?;
    let d = Data::from(cx.closure_data(ac_ctor))
        .ok_or_else(|| cx.throw_type_error("ep9_rt: AbortController data missing"))?;
    let (none, zero, no) = (Local::undefined(), Local::int32(0), Local::boolean(false));
    let aborted = Local::boolean(already_aborted);
    let reason = if already_aborted {
        reason_of(cx, none)?
    } else {
        none
    };
    let ac: Local<'s> = if let Some(like) = d.like(cx, Ev::LikeController)
        && let Some(o) = cx.new_object_from(like, &[none])
    {
        o.into()
    } else {
        let proto = d.object(cx, Ev::ControllerProto)?;
        let name = d.key(cx, Ev::ControllerSignal)?;
        cx.new_private_object(proto, name, none).into()
    };
    let sig: Local<'s> = if let Some(sig_like) = d.like(cx, Ev::LikeSignal)
        && let Some(s) =
            cx.new_object_from(sig_like, &[none, zero, no, none, aborted, reason, no, none])
    {
        let name = d.key(cx, Ev::ControllerSignal)?;
        cx.private_set(ac, name, s);
        s.into()
    } else {
        let init = Init {
            aborted,
            reason,
            composite: no,
            open: &[],
        };
        let s: Local<'s> = new_signal(cx, d, &init)?.into();
        let name = d.key(cx, Ev::ControllerSignal)?;
        cx.private_set(ac, name, s);
        s
    };
    Ok((ac, sig))
}

impl HostForm for ShortSignal {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let like = Data::from(data)?.like(cx, Ev::LikeController)?;
        let signal = cx.field_of(this, like, 0)?;
        (!signal.is_undefined()).then_some(signal)
    }
}

/// `abort(reason)`: the reason is made before anything is read.
fn controller_abort<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let reason = reason_of(cx, args.get(0))?;
    let signal = signal_of(cx, d, this)?;
    abort_signal(cx, d, signal, reason)?;
    Ok(Local::undefined())
}

fn controller_inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let signal = js::get(cx, this, "signal")?;
    custom_inspect(cx, this, ("signal", signal), &args)
}
