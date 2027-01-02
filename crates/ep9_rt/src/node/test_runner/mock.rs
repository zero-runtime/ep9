//! `mock`: functions, methods, getters, setters and properties that note each use (node's
//! `lib/internal/test_runner/mock/mock.js`).
//!
//! ```text
//!  mock.fn(f) ─► a proxy of f: each call goes to the implementation of now, and into `f.mock.calls`
//!  mock.method(o, 'm') ─► o.m is such a proxy; `restore()` puts the old descriptor back
//!  mock.property(o, 'p') ─► o.p is an accessor that notes each read and write
//! ```

use ep9_vm::{
    Args, Cx, HostFn, HostTable, IntrinsicId, JsKey, JsObject, JsResult, Local, ObjectClass,
    PropertyDescriptor,
};

use super::tree::{arg_type, arg_value};
use super::{Data, Item, V, at, calls, caught, data, func, invoke, length, none, object, push};
use crate::node::errors::validate;
use crate::node::inspect;

// ---- the private part of an object of this file -----------------------------------------------------------

/// The record of an object of a class of the mocks.
pub(super) fn own<'s>(cx: &mut Cx<'s>, this: V<'s>, class: &str) -> JsResult<Data<'s>> {
    let id = data(cx)?.key(cx, Item::Ctx)?;
    match cx.private_get(this, id).and_then(Data::from) {
        Some(own) => Ok(own),
        None => Err(calls::type_error(
            cx,
            &format!("Receiver must be an instance of class {class}"),
        )),
    }
}

/// `new class()` with the record `own`.
pub(super) fn with_own<'s>(
    cx: &mut Cx<'s>,
    place: Item,
    table: fn(&mut HostTable),
    own: Data<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let d = data(cx)?;
    let mut class = d.item(cx, place);
    if class.is_undefined() {
        class = cx.new_host_class(table, d.value(), None)?.into();
        d.put(cx, place, class)?;
    }
    let proto = calls::read(cx, class, "prototype")?;
    let o = cx.new_object_with_proto(proto);
    let id = d.key(cx, Item::Ctx)?;
    cx.private_define(o, id, own.value());
    Ok(o)
}

/// A list as a new Array.
pub(super) fn copy<'s>(cx: &mut Cx<'s>, list: V<'s>) -> JsResult<V<'s>> {
    let all = cx.new_array();
    for i in 0..length(cx, list) {
        let v = at(cx, list, i)?;
        push(cx, all.into(), v)?;
    }
    Ok(all.into())
}

fn empty<'s>(cx: &mut Cx<'s>) -> V<'s> {
    cx.new_record(&[]).into()
}

/// A property descriptor as a record.
fn keep_descriptor<'s>(cx: &mut Cx<'s>, d: &PropertyDescriptor<'s>) -> V<'s> {
    let flag = |b: Option<bool>| b.map_or(none(), Local::boolean);
    let value = |v: Option<V<'s>>| v.unwrap_or(none());
    let items = [
        Local::boolean(d.is_accessor()),
        value(d.value),
        value(d.get),
        value(d.set),
        flag(d.writable),
        flag(d.enumerable),
        flag(d.configurable),
    ];
    cx.new_record(&items).into()
}

fn kept_descriptor<'s>(cx: &mut Cx<'s>, kept: V<'s>) -> JsResult<PropertyDescriptor<'s>> {
    let Some(kept) = Data::from(kept) else {
        return Err(super::broken(cx));
    };
    let is_accessor = kept.item(cx, 0_u64).as_bool() == Some(true);
    let item = |i: u64, on: bool| on.then(|| kept.item(cx, i));
    Ok(PropertyDescriptor {
        value: item(1, !is_accessor),
        get: item(2, is_accessor),
        set: item(3, is_accessor),
        writable: kept.item(cx, 4_u64).as_bool().filter(|_| !is_accessor),
        enumerable: kept.item(cx, 5_u64).as_bool(),
        configurable: kept.item(cx, 6_u64).as_bool(),
    })
}

// ---- class MockFunctionContext ----------------------------------------------------------------------------

#[derive(Clone, Copy)]
#[repr(u8)]
enum F {
    Calls,
    /// A Map from the number of a call to its implementation.
    Once,
    Implementation,
    Original,
    /// A method: its object, its key and the descriptor of before.
    Object,
    Key,
    Descriptor,
    Times,
    Count,
}

const FUNCTION: &str = "MockFunctionContext";

fn function_table(t: &mut HostTable) {
    t.file("node:internal/test_runner/mock/mock");
    t.class(FUNCTION, 3, no_class);
    t.getter("calls", calls_of);
    t.method("callCount", 0, call_count);
    t.method("mockImplementation", 1, mock_implementation);
    t.method("mockImplementationOnce", 2, mock_implementation_once);
    t.method("restore", 0, restore_function);
    t.method("resetCalls", 0, reset_calls);
}

/// The classes of the contexts: only this file makes them.
pub(super) fn no_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(calls::type_error(cx, "Illegal constructor"))
}

fn calls_of<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let list = own(cx, this, FUNCTION)?.item(cx, F::Calls as u64);
    copy(cx, list)
}

fn call_count<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let list = own(cx, this, FUNCTION)?.item(cx, F::Calls as u64);
    Ok(Local::number(length(cx, list) as f64))
}

fn mock_implementation<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    validate::function(cx, args.get(0), "implementation".into())?;
    own(cx, this, FUNCTION)?.put(cx, F::Implementation as u64, args.get(0))?;
    Ok(none())
}

fn mock_implementation_once<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    validate::function(cx, args.get(0), "implementation".into())?;
    let own = own(cx, this, FUNCTION)?;
    let list = own.item(cx, F::Calls as u64);
    let once = own.item(cx, F::Once as u64);
    set_once(cx, [list, once], args.get(0), args.get(1), "onCall")?;
    Ok(none())
}

/// `onces.set(index ?? list.length, v)`.
fn set_once<'s>(
    cx: &mut Cx<'s>,
    [list, once]: [V<'s>; 2],
    v: V<'s>,
    index: V<'s>,
    name: &str,
) -> JsResult<()> {
    let next = length(cx, list) as f64;
    let index = match index.is_undefined_or_null() {
        true => Local::number(next),
        false => index,
    };
    let index = validate::integer(cx, index, name.into(), (next, validate::SAFE.1))?;
    cx.collection_set(once, ObjectClass::Map, Local::number(index), v)
}

fn restore_function<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let own = own(cx, this, FUNCTION)?;
    restore_of(cx, own)?;
    Ok(none())
}

fn restore_of<'s>(cx: &mut Cx<'s>, own: Data<'s>) -> JsResult<()> {
    let key = own.item(cx, F::Key as u64);
    // (node asks for a string here: a method with a symbol for its name only gets its old function back)
    if key.is_string() {
        let o = own.object(cx, F::Object as u64)?;
        let key = cx.to_property_key(key)?;
        let kept = own.item(cx, F::Descriptor as u64);
        let old = kept_descriptor(cx, kept)?;
        return calls::define(cx, o, key, old);
    }
    let original = own.item(cx, F::Original as u64);
    own.put(cx, F::Implementation as u64, original)
}

fn reset_calls<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let list = empty(cx);
    own(cx, this, FUNCTION)?.put(cx, F::Calls as u64, list)?;
    Ok(none())
}

/// `nextImpl()`.
fn next_implementation<'s>(cx: &mut Cx<'s>, own: Data<'s>) -> JsResult<V<'s>> {
    let list = own.item(cx, F::Calls as u64);
    let n = length(cx, list) as f64;
    let once = own.item(cx, F::Once as u64);
    let found = cx.collection_get(once, ObjectClass::Map, Local::number(n))?;
    let f = match found {
        Some(f) => f,
        None => own.item(cx, F::Implementation as u64),
    };
    if own.item(cx, F::Times as u64).as_number() == Some(n + 1.0) {
        restore_of(cx, own)?;
    }
    cx.collection_delete(once, ObjectClass::Map, Local::number(n))?;
    Ok(f)
}

// ---- the proxy of a function ------------------------------------------------------------------------------

/// `new Proxy(target, { __proto__: null, ...traps })`; the closure data of each trap is the context.
fn proxy<'s>(
    cx: &mut Cx<'s>,
    target: V<'s>,
    context: V<'s>,
    traps: &[(&str, HostFn)],
) -> JsResult<V<'s>> {
    let handler = object(cx, &[])?;
    for (name, f) in traps {
        let f = calls::closure(cx, *f, name, 3, context);
        calls::add(cx, handler, name, f)?;
    }
    Ok(cx.proxy_create(target, handler)?.into())
}

/// `get(target, property, receiver)`: `mock` is the context.
fn trap_get<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (target, key, receiver) = (args.get(0), args.get(1), args.get(2));
    if super::is_text(cx, key, "mock")? {
        return Ok(cx.closure_data(args.callee()));
    }
    let Some(target) = target.as_object() else {
        return Ok(none());
    };
    let key = cx.to_property_key(key)?;
    cx.get_with_receiver(target, key, receiver)
}

fn trap_apply<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let own = own(cx, cx.closure_data(args.callee()), FUNCTION)?;
    let (this, list) = (args.get(1), args.get(2));
    let f = next_implementation(cx, own)?;
    let given = arguments(cx, list)?;
    let r = cx.call_built(f, this, given);
    note_call(cx, own, list, r, |_| [none(), this])
}

fn trap_construct<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let own = own(cx, cx.closure_data(args.callee()), FUNCTION)?;
    let (target, list, new_target) = (args.get(0), args.get(1), args.get(2));
    let f = next_implementation(cx, own)?;
    let given = arguments(cx, list)?;
    let r = match cx.is_constructor(f) {
        true => cx.construct_built(f, given, new_target).map(Into::into),
        false => {
            let text = crate::node::errors::received(cx, f);
            Err(calls::type_error(
                cx,
                &format!("{text} is not a constructor"),
            ))
        }
    };
    note_call(cx, own, list, r, |made| [target, made])
}

/// The items of an Array as the arguments of a call.
fn arguments<'s>(cx: &mut Cx<'s>, list: V<'s>) -> JsResult<ep9_vm::ArgsBuilder<'s>> {
    let mut given = cx.args_builder();
    for i in 0..length(cx, list) {
        let v = at(cx, list, i)?;
        given.push(cx, v)?;
    }
    Ok(given)
}

/// `trackCall({ arguments, error, result, stack, target, this })`, and the result or the throw of the call.
fn note_call<'s>(
    cx: &mut Cx<'s>,
    own: Data<'s>,
    list: V<'s>,
    r: JsResult<V<'s>>,
    more: impl FnOnce(V<'s>) -> [V<'s>; 2],
) -> JsResult<V<'s>> {
    let r = caught(cx, r)?;
    let (result, error) = match r {
        Ok(v) => (v, none()),
        Err(e) => (none(), e),
    };
    let [target, this] = more(result);
    let stack = new_error(cx)?;
    let call = object(
        cx,
        &[
            ("arguments", list),
            ("error", error),
            ("result", result),
            ("stack", stack),
            ("target", target),
            ("this", this),
        ],
    )?;
    let all = own.item(cx, F::Calls as u64);
    push(cx, all, call.into())?;
    r.map_err(|e| cx.throw(e))
}

/// `new Error()`.
fn new_error<'s>(cx: &mut Cx<'s>) -> JsResult<V<'s>> {
    let class = cx.intrinsic(IntrinsicId::Error);
    calls::construct(cx, class.into(), &[])
}

// ---- class MockPropertyContext ----------------------------------------------------------------------------

#[derive(Clone, Copy)]
#[repr(u8)]
enum P {
    Accesses,
    Once,
    Object,
    Key,
    Given,
    Original,
    Descriptor,
    Count,
}

const PROPERTY: &str = "MockPropertyContext";

fn property_table(t: &mut HostTable) {
    t.file("node:internal/test_runner/mock/mock");
    t.class(PROPERTY, 3, no_class);
    t.getter("accesses", accesses);
    t.method("accessCount", 0, access_count);
    t.method("mockImplementation", 1, mock_value);
    t.method("mockImplementationOnce", 2, mock_value_once);
    t.method("resetAccesses", 0, reset_accesses);
    t.method("restore", 0, restore_property);
}

fn accesses<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let list = own(cx, this, PROPERTY)?.item(cx, P::Accesses as u64);
    copy(cx, list)
}

fn access_count<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let list = own(cx, this, PROPERTY)?.item(cx, P::Accesses as u64);
    Ok(Local::number(length(cx, list) as f64))
}

/// Notes one use of the property, and gives the value for it.
fn note_access<'s>(cx: &mut Cx<'s>, own: Data<'s>, kind: &str, v: V<'s>) -> JsResult<V<'s>> {
    let list = own.item(cx, P::Accesses as u64);
    let n = Local::number(length(cx, list) as f64);
    let once = own.item(cx, P::Once as u64);
    let v = match cx.collection_get(once, ObjectClass::Map, n)? {
        Some(v) => {
            cx.collection_delete(once, ObjectClass::Map, n)?;
            v
        }
        None => v,
    };
    let (kind, stack) = (calls::text(cx, kind)?, new_error(cx)?);
    let access = object(cx, &[("type", kind), ("value", v), ("stack", stack)])?;
    push(cx, list, access.into())?;
    Ok(v)
}

fn property_get<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let own = own(cx, cx.closure_data(args.callee()), PROPERTY)?;
    let v = own.item(cx, P::Given as u64);
    note_access(cx, own, "get", v)
}

fn property_set<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let own = own(cx, cx.closure_data(args.callee()), PROPERTY)?;
    set_value(cx, own, args.get(0))
}

fn mock_value<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let own = own(cx, this, PROPERTY)?;
    set_value(cx, own, args.get(0))
}

fn set_value<'s>(cx: &mut Cx<'s>, own: Data<'s>, v: V<'s>) -> JsResult<V<'s>> {
    let kept = own.item(cx, P::Descriptor as u64);
    if kept_descriptor(cx, kept)?.writable != Some(true) {
        let key = own.item(cx, P::Key as u64);
        return Err(arg_value(cx, "propertyName", key, "cannot be set"));
    }
    let v = note_access(cx, own, "set", v)?;
    own.put(cx, P::Given as u64, v)?;
    Ok(none())
}

fn mock_value_once<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let own = own(cx, this, PROPERTY)?;
    let list = own.item(cx, P::Accesses as u64);
    let once = own.item(cx, P::Once as u64);
    set_once(cx, [list, once], args.get(0), args.get(1), "onAccess")?;
    Ok(none())
}

fn reset_accesses<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let list = empty(cx);
    own(cx, this, PROPERTY)?.put(cx, P::Accesses as u64, list)?;
    Ok(none())
}

fn restore_property<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let own = own(cx, this, PROPERTY)?;
    restore_value(cx, own)?;
    Ok(none())
}

fn restore_value<'s>(cx: &mut Cx<'s>, own: Data<'s>) -> JsResult<()> {
    let kept = own.item(cx, P::Descriptor as u64);
    let mut old = kept_descriptor(cx, kept)?;
    // (`{ ...descriptor, value }`: for an accessor the define throws, as in node)
    old.value = Some(own.item(cx, P::Original as u64));
    let o = own.object(cx, P::Object as u64)?;
    let key = own.key(cx, P::Key as u64)?;
    if old.is_accessor() {
        let text = "Invalid property descriptor. Cannot both specify accessors and a value or writable attribute";
        return Err(calls::type_error(cx, text));
    }
    calls::define(cx, o, key, old)
}

// ---- class MockTracker ------------------------------------------------------------------------------------

#[derive(Clone, Copy)]
#[repr(u8)]
enum T {
    /// Pairs: a context and its class ([`Made`]).
    Mocks,
    Timers,
    Count,
}

/// What a context of a tracker is.
#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum Made {
    Function,
    Property,
    Module,
}

const TRACKER: &str = "MockTracker";

fn tracker_table(t: &mut HostTable) {
    t.file("node:internal/test_runner/mock/mock");
    t.class(TRACKER, 0, construct_tracker);
    t.getter("timers", timers);
    t.method("fn", 0, mock_fn);
    t.method("method", 2, method);
    t.method("getter", 2, accessor::<true>);
    t.method("setter", 2, accessor::<false>);
    if super::with(|s| s.options.module_mocks) {
        t.method("module", 1, super::mock_module::module);
    }
    t.method("property", 3, property);
    t.method("reset", 0, reset);
    t.method("restoreAll", 0, restore_all);
}

fn tracker_record<'s>(cx: &mut Cx<'s>) -> JsResult<Data<'s>> {
    let own = Data::new::<{ T::Count as usize }>(cx);
    let list = empty(cx);
    own.put(cx, T::Mocks as u64, list)?;
    Ok(own)
}

pub(super) fn new_tracker<'s>(cx: &mut Cx<'s>) -> JsResult<V<'s>> {
    let own = tracker_record(cx)?;
    Ok(with_own(cx, Item::MockClass, tracker_table, own)?.into())
}

/// `new t.mock.constructor()`.
fn construct_tracker<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = super::new_base(cx, new_target)?;
    let own = tracker_record(cx)?;
    let id = data(cx)?.key(cx, Item::Ctx)?;
    cx.private_define(o, id, own.value());
    Ok(o.into())
}

/// The getter `mock` of `node:test`.
pub(super) fn module_mock<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = data(cx)?;
    let mut mock = d.item(cx, Item::Mock);
    if mock.is_undefined() {
        mock = new_tracker(cx)?;
        d.put(cx, Item::Mock, mock)?;
    }
    Ok(mock)
}

fn timers<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let own = own(cx, this, TRACKER)?;
    let mut timers = own.item(cx, T::Timers as u64);
    if timers.is_undefined() {
        timers = super::mock_timers::make_timers(cx)?;
        own.put(cx, T::Timers as u64, timers)?;
    }
    Ok(timers)
}

/// Notes a context for `restoreAll`.
pub(super) fn add_mock<'s>(
    cx: &mut Cx<'s>,
    tracker: V<'s>,
    context: V<'s>,
    made: Made,
) -> JsResult<()> {
    let list = own(cx, tracker, TRACKER)?.item(cx, T::Mocks as u64);
    let pair = cx.new_record(&[context, Local::int32(made as i32)]);
    push(cx, list, pair.into())
}

/// The options of a mock: in the place of an argument that is an object.
fn is_options(v: V<'_>) -> bool {
    v.is_object() && !v.is_callable()
}

/// `const { times = Infinity } = options`, checked.
fn times<'s>(cx: &mut Cx<'s>, options: V<'s>) -> JsResult<V<'s>> {
    let times = match options.is_undefined() {
        true => none(),
        false => calls::read(cx, options, "times")?,
    };
    if times.is_undefined() || times.as_number() == Some(f64::INFINITY) {
        return Ok(Local::number(f64::INFINITY));
    }
    validate::integer(cx, times, "options.times".into(), (1.0, validate::SAFE.1))?;
    Ok(times)
}

fn function_context<'s>(
    cx: &mut Cx<'s>,
    implementation: V<'s>,
    original: V<'s>,
    times: V<'s>,
) -> JsResult<Data<'s>> {
    let own = Data::new::<{ F::Count as usize }>(cx);
    let list = empty(cx);
    own.put(cx, F::Calls as u64, list)?;
    let once = cx.new_collection(Local::null(), ObjectClass::Map);
    own.put(cx, F::Once as u64, once)?;
    own.put(cx, F::Implementation as u64, implementation)?;
    own.put(cx, F::Original as u64, original)?;
    own.put(cx, F::Times as u64, times)?;
    Ok(own)
}

/// `#setupMock(ctx, fnToMatch)`.
fn set_up<'s>(cx: &mut Cx<'s>, tracker: V<'s>, own: Data<'s>, target: V<'s>) -> JsResult<V<'s>> {
    let context = with_own(cx, Item::MockFunction, function_table, own)?.into();
    let traps: [(&str, HostFn); 3] = [
        ("apply", trap_apply),
        ("construct", trap_construct),
        ("get", trap_get),
    ];
    let mock = proxy(cx, target, context, &traps)?;
    add_mock(cx, tracker, context, Made::Function)?;
    Ok(mock)
}

/// `function() {}`.
fn nothing<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    match new_target.as_object() {
        Some(class) => {
            let made = cx.ordinary_create_from_constructor(class, IntrinsicId::ObjectPrototype)?;
            Ok(made.into())
        }
        None => Ok(none()),
    }
}

fn nothing_table(t: &mut HostTable) {
    t.method("original", 0, nothing).constructs();
}

fn new_nothing<'s>(cx: &mut Cx<'s>) -> JsResult<V<'s>> {
    let o = cx.new_object();
    cx.define_host_members(o, nothing_table, none())?;
    let f = cx.get(o, "original")?;
    if let Some(f) = f.as_object() {
        let proto = cx.new_object();
        calls::define(cx, proto, "constructor", super::tree::hidden(f.into()))?;
        let own = PropertyDescriptor::data(proto.into(), true, false, false);
        calls::define(cx, f, "prototype", own)?;
    }
    Ok(f)
}

fn mock_fn<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (mut original, mut implementation, mut options) = (args.get(0), args.get(1), args.get(2));
    if is_options(original) {
        options = original;
        original = new_nothing(cx)?;
        implementation = original;
    } else {
        if original.is_undefined() {
            original = new_nothing(cx)?;
        }
        if implementation.is_undefined() {
            implementation = original;
        } else if is_options(implementation) {
            options = implementation;
            implementation = original;
        }
    }
    validate::function(cx, original, "original".into())?;
    validate::function(cx, implementation, "implementation".into())?;
    if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
    }
    let times = times(cx, options)?;
    own(cx, this, TRACKER)?;
    let context = function_context(cx, implementation, original, times)?;
    set_up(cx, this, context, original)
}

/// node's `validateStringOrSymbol`.
fn text_or_symbol<'s>(cx: &mut Cx<'s>, v: V<'s>, name: &str) -> JsResult<Local<'s, JsKey>> {
    match v.is_string() || v.as_symbol().is_some() {
        true => cx.to_property_key(v),
        false => Err(arg_type(cx, name, &["string", "symbol"], v)),
    }
}

fn flag<'s>(cx: &mut Cx<'s>, options: V<'s>, name: &str) -> JsResult<(V<'s>, bool)> {
    let v = match options.is_undefined() {
        true => none(),
        false => calls::read(cx, options, name)?,
    };
    if v.is_undefined() {
        return Ok((v, false));
    }
    Ok((v, v.as_bool() == Some(true)))
}

fn method<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (o, name) = (args.get(0), args.get(1));
    let (mut implementation, mut options) = (args.get(2), args.get(3));
    let key = text_or_symbol(cx, name, "methodName")?;
    if !o.is_callable() {
        validate::object(cx, o, "object".into(), 0)?;
    }
    if is_options(implementation) {
        options = implementation;
        implementation = none();
    }
    if !implementation.is_undefined() {
        validate::function(cx, implementation, "implementation".into())?;
    }
    if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
    }
    let (getter, is_getter) = flag(cx, options, "getter")?;
    let (setter, is_setter) = flag(cx, options, "setter")?;
    let times_given = match options.is_undefined() {
        true => none(),
        false => options,
    };
    for (v, name) in [(getter, "options.getter"), (setter, "options.setter")] {
        if !v.is_undefined() {
            validate::boolean(cx, v, name.into())?;
        }
    }
    let times = times(cx, times_given)?;
    if is_setter && is_getter {
        let why = "cannot be used with 'options.getter'";
        return Err(arg_value(cx, "options.setter", setter, why));
    }
    let found = on_chain(cx, o, key)?;
    let original = match &found {
        Some(d) if is_getter => d.get,
        Some(d) if is_setter => d.set,
        Some(d) => d.value,
        None => None,
    };
    let original = original.unwrap_or(none());
    let (Some(old), true, Some(o)) = (found, original.is_callable(), o.as_object()) else {
        return Err(arg_value(cx, "methodName", original, "must be a method"));
    };
    own(cx, this, TRACKER)?;
    let implementation = match implementation.is_undefined() {
        true => original,
        false => implementation,
    };
    let own = function_context(cx, implementation, original, times)?;
    own.put(cx, F::Object as u64, o)?;
    own.put(cx, F::Key as u64, name)?;
    let kept = keep_descriptor(cx, &old);
    own.put(cx, F::Descriptor as u64, kept)?;
    let mock = set_up(cx, this, own, original)?;
    let mut new = old;
    if is_getter {
        new.get = Some(mock);
    } else if is_setter {
        new.set = Some(mock);
    } else {
        new.value = Some(mock);
    }
    calls::define(cx, o, key, new)?;
    Ok(mock)
}

/// node's `findMethodOnPrototypeChain`.
fn on_chain<'s>(
    cx: &mut Cx<'s>,
    o: V<'s>,
    key: Local<'s, JsKey>,
) -> JsResult<Option<PropertyDescriptor<'s>>> {
    let mut host = o.as_object();
    while let Some(o) = host {
        cx.poll_interrupt()?;
        if let Some(own) = cx.get_own_property(o, key)? {
            return Ok(Some(own));
        }
        host = cx.get_prototype_of(o)?.as_object();
    }
    Ok(None)
}

/// `mock.getter(..)` and `mock.setter(..)`: `mock.method` with an option.
fn accessor<'s, const GETTER: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = if GETTER { "getter" } else { "setter" };
    let (mut implementation, mut options) = (args.get(2), args.get(3));
    if is_options(implementation) {
        options = implementation;
        implementation = none();
    } else if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
    }
    let all = object(cx, &[])?;
    let mut on = none();
    if let Some(given) = options.as_object() {
        on = calls::read(cx, options, name)?;
        inspect::copy_data_properties(cx, all, given)?;
    }
    if on.as_bool() == Some(false) {
        let full = format!("options.{name}");
        return Err(arg_value(cx, &full, on, "cannot be false"));
    }
    let on = if on.is_undefined() {
        Local::boolean(true)
    } else {
        on
    };
    calls::add(cx, all, name, on)?;
    let given = [args.get(0), args.get(1), implementation, all.into()];
    invoke(cx, this, "method", &given)
}

fn property<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (o, name) = (args.get(0), args.get(1));
    validate::object(cx, o, "object".into(), 0)?;
    let key = text_or_symbol(cx, name, "propertyName")?;
    let Some(target) = o.as_object() else {
        return Ok(none());
    };
    own(cx, this, TRACKER)?;
    let original = cx.get(target, key)?;
    let Some(old) = cx.get_own_property(target, key)? else {
        let why = "is not a property of the object";
        return Err(arg_value(cx, "propertyName", name, why));
    };
    let own = Data::new::<{ P::Count as usize }>(cx);
    let list = empty(cx);
    own.put(cx, P::Accesses as u64, list)?;
    let once = cx.new_collection(Local::null(), ObjectClass::Map);
    own.put(cx, P::Once as u64, once)?;
    own.put(cx, P::Object as u64, target)?;
    own.put(cx, P::Key as u64, key.value())?;
    let value = if args.len() > 2 {
        args.get(2)
    } else {
        original
    };
    own.put(cx, P::Given as u64, value)?;
    own.put(cx, P::Original as u64, original)?;
    let kept = keep_descriptor(cx, &old);
    own.put(cx, P::Descriptor as u64, kept)?;
    let context: V<'s> = with_own(cx, Item::MockProperty, property_table, own)?.into();
    let get = func(cx, property_get, context);
    let set = func(cx, property_set, context);
    let new = PropertyDescriptor {
        get: Some(get),
        set: Some(set),
        enumerable: old.enumerable,
        configurable: old.configurable,
        ..PropertyDescriptor::default()
    };
    calls::define(cx, target, key, new)?;
    add_mock(cx, this, context, Made::Property)?;
    proxy(cx, o, context, &[("get", trap_get)])
}

fn restore_all<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let tracker = own(cx, this, TRACKER)?;
    restore_each(cx, tracker)?;
    Ok(none())
}

fn restore_each<'s>(cx: &mut Cx<'s>, tracker: Data<'s>) -> JsResult<()> {
    let list = tracker.item(cx, T::Mocks as u64);
    for i in 0..length(cx, list) {
        let pair = at(cx, list, i)?;
        let (context, made) = (at(cx, pair, 0)?, at(cx, pair, 1)?);
        match made.as_int32() {
            Some(0) => {
                let own = own(cx, context, FUNCTION)?;
                restore_of(cx, own)?;
            }
            Some(1) => {
                let own = own(cx, context, PROPERTY)?;
                restore_value(cx, own)?;
            }
            _ => super::mock_module::restore(cx, context)?,
        }
    }
    Ok(())
}

fn reset<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let tracker = own(cx, this, TRACKER)?;
    invoke(cx, this, "restoreAll", &[])?;
    let timers = tracker.item(cx, T::Timers as u64);
    if timers.is_object() {
        invoke(cx, timers, "reset", &[])?;
    }
    let list = empty(cx);
    tracker.put(cx, T::Mocks as u64, list)?;
    Ok(none())
}
