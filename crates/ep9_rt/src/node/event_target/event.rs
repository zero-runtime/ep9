//! `Event` and `CustomEvent` (node v24.22.1 lib/internal/event_target.js:99-430, MIT) as host functions.
//!
//! ```text
//!  an event  #bits  int32: cancelable, bubbles, composed, defaultPrevented, propagationStopped, isTrusted
//!            #timestamp                                            (node: 6 private fields and a WeakSet)
//!            [type] [kTarget] [kIsBeingDispatched] [kInPassiveListener]   node's own symbol properties
//!            [detail]                                              a CustomEvent only
//! ```
//!
//! | Way | When | What |
//! |---|---|---|
//! | short read | the field is the own data property in its place: also in a subclass, and in an event with more properties | one load behind the test of the key |
//! | short write, and `event.type` of node's own code | the object has the shape of the model of its class: nobody added, removed or redefined a property | one test of the shape |
//! | long | any other object: a Proxy, one that inherits from an event, one whose field was deleted or redefined | node's `[[Get]]` and `[[Set]]`, one by one |
//!
//! `isEvent(this)` is node's test: a `[[Get]]` of the symbol `type` gives a string. So an object that inherits
//! from an event passes it, and the private field after it throws the TypeError of a class.

use ep9_vm::{
    Args, Cx, HostForm, HostTable, IntrinsicId, JsFunction, JsObject, JsResult, Local, PropAttrs,
    WellKnownSymbol,
};

use super::super::{inspect, shared};
use super::data::Data;
use super::{Ev, FILE, INSPECT, fail, js};

/// The bits of `#bits`.
pub(crate) const CANCELABLE: i32 = 1;
pub(crate) const BUBBLES: i32 = 2;
pub(crate) const COMPOSED: i32 = 4;
const PREVENTED: i32 = 8;
const STOPPED: i32 = 16;
const TRUSTED: i32 = 32;

/// The fields of the model objects, by their place.
pub(super) mod field {
    pub(in super::super) const BITS: usize = 0;
    pub(in super::super) const TIME: usize = 1;
    pub(in super::super) const TYPE: usize = 2;
    pub(in super::super) const TARGET: usize = 3;
    pub(in super::super) const DISPATCHED: usize = 4;
    pub(in super::super) const PASSIVE: usize = 5;
    pub(in super::super) const DETAIL: usize = 6;
}

/// The items with the keys of the fields.
const FIELDS: [Ev; 7] = [
    Ev::Bits,
    Ev::Time,
    Ev::Type,
    Ev::Target,
    Ev::Dispatched,
    Ev::Passive,
    Ev::Detail,
];

fn event_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("Event", 1, new_event_class);
    t.method("initEvent", 1, init_event).enumerable();
    t.method(INSPECT, 2, event_inspect);
    t.method("stopImmediatePropagation", 0, stop_immediate)
        .enumerable();
    t.method("preventDefault", 0, prevent_default).enumerable();
    getter::<{ what::TARGET }>(t, "target");
    getter::<{ what::CURRENT_TARGET }>(t, "currentTarget");
    getter::<{ what::TARGET }>(t, "srcElement");
    getter::<{ what::TYPE }>(t, "type");
    getter::<{ what::CANCELABLE }>(t, "cancelable");
    getter::<{ what::DEFAULT_PREVENTED }>(t, "defaultPrevented");
    getter::<{ what::TIME_STAMP }>(t, "timeStamp");
    t.method("composedPath", 0, composed_path).enumerable();
    let get = event_getter::<{ what::RETURN_VALUE }>;
    t.accessor("returnValue", get, set_return_value)
        .enumerable()
        .short_getter::<Short<{ what::RETURN_VALUE }>>();
    getter::<{ what::BUBBLES }>(t, "bubbles");
    getter::<{ what::COMPOSED }>(t, "composed");
    getter::<{ what::EVENT_PHASE }>(t, "eventPhase");
    let get = event_getter::<{ what::CANCEL_BUBBLE }>;
    t.accessor("cancelBubble", get, set_cancel_bubble)
        .enumerable()
        .short_getter::<Short<{ what::CANCEL_BUBBLE }>>();
    t.method("stopPropagation", 0, stop_propagation)
        .enumerable();
    t.text(WellKnownSymbol::TO_STRING_TAG, "Event");
    t.getter("isTrusted", is_trusted).attrs(ENUMERABLE);
    t.on_class();
    for (name, value) in [
        ("NONE", 0.0),
        ("CAPTURING_PHASE", 1.0),
        ("AT_TARGET", 2.0),
        ("BUBBLING_PHASE", 3.0),
    ] {
        t.number(name, value).attrs(ENUMERABLE);
    }
}

/// {enumerable} alone: `isTrusted` and the constants.
const ENUMERABLE: PropAttrs = PropAttrs {
    writable: false,
    enumerable: true,
    configurable: false,
};

fn getter<const WHAT: u8>(t: &mut HostTable, name: &'static str) {
    t.getter(name, event_getter::<WHAT>)
        .enumerable()
        .short_getter::<Short<WHAT>>();
}

fn custom_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("CustomEvent", 1, new_custom_class);
    t.getter("detail", detail)
        .enumerable()
        .short_getter::<ShortDetail>();
    t.text(WellKnownSymbol::TO_STRING_TAG, "CustomEvent");
}

/// Makes the 2 classes and their model objects in the record `d`, which has the keys.
pub(super) fn make<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<()> {
    let event = cx.new_host_class(event_table, d.value(), None)?;
    put_class(cx, d, event, (Ev::Event, Ev::EventProto, Ev::LikeEvent), 6)?;
    // What `event.type` and `event.defaultPrevented` run while nobody replaced them.
    let proto = d.object(cx, Ev::EventProto)?;
    for (name, key_at, get_at) in [
        ("type", Ev::KeyType, Ev::GetType),
        ("defaultPrevented", Ev::KeyPrevented, Ev::GetPrevented),
    ] {
        let key = cx.key(name);
        d.put(cx, key_at, key.value())?;
        if let Some(get) = cx.get_own_property(proto, key)?.and_then(|own| own.get) {
            d.put(cx, get_at, get)?;
        }
    }
    Ok(())
}

// ---- the fields ----------------------------------------------------------------------------------

/// The value of field `i` if `event` has the shape of a model: an event of node's own classes with nothing added, so a
/// getter of a subclass or of the event itself cannot be in the way ([`is_ours`]).
#[inline(always)]
fn model_field<'s>(cx: &Cx<'s>, d: Data<'s>, event: Local<'s>, i: usize) -> Option<Local<'s>> {
    let like = d.like(cx, Ev::LikeEvent)?;
    if let Some(v) = cx.field_of(event, like, i) {
        return Some(v);
    }
    cx.field_of(event, d.like(cx, Ev::LikeCustom)?, i)
}

/// The value of field `i` if `event` has the fields of an event in their places: then a read of `event[key]` runs no
/// code. It has them too when its class is a subclass, or when it got more properties. This says nothing about the
/// public names of `event`.
#[inline(always)]
fn short_field<'s>(cx: &Cx<'s>, d: Data<'s>, event: Local<'s>, i: usize) -> Option<Local<'s>> {
    let key = d.short_key(cx, *FIELDS.get(i)?)?;
    cx.field_at(event, key, i)
}

/// `event[key]` for the symbol of the field `i`.
#[inline(never)]
pub(super) fn get<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    event: Local<'s>,
    i: usize,
) -> JsResult<Local<'s>> {
    if let Some(v) = short_field(cx, d, event, i) {
        return Ok(v);
    }
    let key = d.key(cx, FIELDS.get(i).copied().unwrap_or(Ev::Type))?;
    js::get_key(cx, event, key)
}

/// `event[key] = v` for the symbol of the field `i`.
#[inline(never)]
pub(super) fn put<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    event: Local<'s>,
    i: usize,
    v: Local<'s>,
) -> JsResult<()> {
    for like in [Ev::LikeEvent, Ev::LikeCustom] {
        if let Some(like) = d.like(cx, like)
            && cx.set_field_of(event, like, i, v)
        {
            return Ok(());
        }
    }
    let key = d.key(cx, FIELDS.get(i).copied().unwrap_or(Ev::Type))?;
    cx.put(event, key, v)
}

/// `#bits` of `this`, or the TypeError of a read of the private field `name`.
#[inline(never)]
fn bits<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>, name: &str) -> JsResult<i32> {
    let v = match short_field(cx, d, this, field::BITS) {
        Some(v) => Some(v),
        None => {
            let key = d.key(cx, Ev::Bits)?;
            cx.private_get(this, key)
        }
    };
    match v.and_then(|v| v.as_int32()) {
        Some(bits) => Ok(bits),
        None => Err(fail::no_private_read(cx, this, name)),
    }
}

/// Sets the bits of `mask` to those of `to`; `name` is the private field that node writes.
#[inline(never)]
fn set_bits<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    (mask, to): (i32, i32),
    name: &str,
) -> JsResult<()> {
    let key = d.key(cx, Ev::Bits)?;
    let old = cx.private_get(this, key).and_then(|v| v.as_int32());
    if let Some(old) = old
        && cx.private_set(this, key, Local::int32(old & !mask | to & mask))
    {
        return Ok(());
    }
    Err(fail::no_private_write(cx, name))
}

/// node's `isEvent(this)`, or its `ERR_INVALID_THIS`.
#[inline(never)]
fn check<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>, class: &str) -> JsResult<()> {
    if !this.is_undefined_or_null() && get(cx, d, this, field::TYPE)?.is_string() {
        return Ok(());
    }
    Err(fail::invalid_this(cx, class))
}

// ---- the constructors ------------------------------------------------------------------------------

/// What an event is made of.
struct Parts<'s> {
    bits: i32,
    time: Local<'s>,
    ty: Local<'s>,
}

impl<'s> Parts<'s> {
    /// The values of the 7 fields of a new event.
    fn values(&self, detail: Local<'s>) -> [Local<'s>; 7] {
        let no = Local::boolean(false);
        let bits = Local::int32(self.bits);
        [bits, self.time, self.ty, Local::null(), no, no, detail]
    }
}

fn flag(on: bool, bit: i32) -> i32 {
    if on { bit } else { 0 }
}

/// `!!options[name]`.
fn option<'s>(cx: &mut Cx<'s>, options: Option<Local<'s, JsObject>>, name: &str) -> JsResult<bool> {
    match options {
        Some(o) => {
            let v = js::get(cx, o, name)?;
            Ok(js::truthy(cx, v))
        }
        None => Ok(false),
    }
}

/// `performance.now()`.
#[inline(never)]
pub(crate) fn time_stamp_now<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    Ok(Local::number(
        rt.proc.start.elapsed().as_secs_f64() * 1000.0,
    ))
}

/// Whether no object of the prototype chain of `proto` has one of the 4 symbols of an event, so that a write of
/// one is a new property of the event.
#[inline(never)]
pub(crate) fn is_quiet<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    proto: Local<'s, JsObject>,
) -> JsResult<bool> {
    for item in [Ev::Type, Ev::Target, Ev::Dispatched, Ev::Passive] {
        let key = d.key(cx, item)?;
        if !cx.reads_undefined(proto, key) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `new Event(type, options)` for `proto`, the prototype of the new object (node:116-133). `custom`: the object
/// is a CustomEvent, whose `detail` comes after it (node:403-408).
fn construct<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    proto: Local<'s, JsObject>,
    (ty, options): (Local<'s>, Local<'s>),
    custom: bool,
) -> JsResult<Local<'s, JsObject>> {
    let time = time_stamp_now(cx)?;
    // validateObject(options, 'options'): no null, no array, no function
    let list = match options.as_object() {
        Some(o) => {
            // (IsArray goes first, and through a Proxy: it throws for a revoked one)
            if cx.is_array_or_throw(o)? || options.is_callable() {
                return Err(fail::arg_type(cx, "options", "Object", options));
            }
            Some(o)
        }
        None if options.is_undefined_or_null() => None,
        None => return Err(fail::arg_type(cx, "options", "Object", options)),
    };
    let mut bits = 0;
    for (name, bit) in [
        ("bubbles", BUBBLES),
        ("cancelable", CANCELABLE),
        ("composed", COMPOSED),
    ] {
        bits |= flag(option(cx, list, name)?, bit);
    }
    let ty: Local<'s> = cx.to_string(ty)?.into();
    let mut parts = Parts { bits, time, ty };
    if !is_quiet(cx, d, proto)? || custom && !lacks_detail(cx, d, proto)? {
        // A prototype has a key of an event: node's steps, one by one.
        return construct_slow(cx, d, proto, &parts, list, custom);
    }
    let mut detail = Local::null();
    if let Some(o) = list {
        parts.bits |= flag(trusts(cx, d, o)?, TRUSTED);
        if custom {
            detail = detail_of(cx, o)?;
        }
        // (a getter of the options can give a prototype such a key)
        if !is_quiet(cx, d, proto)? || custom && !lacks_detail(cx, d, proto)? {
            return construct_late(cx, d, proto, &parts, (o, detail), custom);
        }
    }
    let (like, own, n) = match custom {
        true => (Ev::LikeCustom, Ev::CustomProto, 7),
        false => (Ev::LikeEvent, Ev::EventProto, 6),
    };
    if proto.is_same_bits(&d.item(cx, own)) {
        return event_from(cx, d, like, &parts, detail);
    }
    // A subclass: the same properties, each a new one.
    let values = parts.values(detail);
    let mut fields = [(d.key(cx, Ev::Bits)?, values[0]); 7];
    for (slot, (at, v)) in fields.iter_mut().zip(FIELDS.into_iter().zip(values)) {
        *slot = (d.key(cx, at)?, v);
    }
    Ok(cx.new_template(proto, fields.get(..n).unwrap_or(&fields)))
}

/// `!!options[kTrustEvent]`.
fn trusts<'s>(cx: &mut Cx<'s>, d: Data<'s>, options: Local<'s, JsObject>) -> JsResult<bool> {
    let key = d.key(cx, Ev::TrustEvent)?;
    let v = js::get_key(cx, options.into(), key)?;
    Ok(js::truthy(cx, v))
}

/// `options.detail ?? null`.
fn detail_of<'s>(cx: &mut Cx<'s>, options: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let v = js::get(cx, options, "detail")?;
    Ok(if v.is_undefined() { Local::null() } else { v })
}

/// A new object of the class with the model `like`.
#[inline(never)]
fn event_from<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    like: Ev,
    p: &Parts<'s>,
    detail: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let values = p.values(detail);
    let values = match like {
        Ev::LikeCustom => &values[..],
        _ => values.get(..6).unwrap_or(&values),
    };
    let like = d.object(cx, like)?;
    match cx.new_object_from(like, values) {
        Some(o) => Ok(o),
        None => Err(cx.throw_type_error("ep9_rt: the model of an event was changed")),
    }
}

/// A new object with the private fields of an event.
fn private_part<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    proto: Local<'s, JsObject>,
    p: &Parts<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let (bits, time) = (d.key(cx, Ev::Bits)?, d.key(cx, Ev::Time)?);
    Ok(cx.new_template(proto, &[(bits, Local::int32(p.bits)), (time, p.time)]))
}

/// `this[kTarget] = null`, `this[kIsBeingDispatched] = false`, `this[kInPassiveListener] = false`.
fn put_more<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> JsResult<()> {
    let no = Local::boolean(false);
    put(cx, d, this, field::TARGET, Local::null())?;
    put(cx, d, this, field::DISPATCHED, no)?;
    put(cx, d, this, field::PASSIVE, no)
}

/// The steps of node from `this[kType] = type` on, for any prototype.
fn construct_slow<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    proto: Local<'s, JsObject>,
    p: &Parts<'s>,
    options: Option<Local<'s, JsObject>>,
    custom: bool,
) -> JsResult<Local<'s, JsObject>> {
    let o = private_part(cx, d, proto, p)?;
    let this = o.into();
    put(cx, d, this, field::TYPE, p.ty)?;
    if let Some(options) = options
        && trusts(cx, d, options)?
    {
        let bits = d.key(cx, Ev::Bits)?;
        cx.private_set(o, bits, Local::int32(p.bits | TRUSTED));
    }
    put_more(cx, d, this)?;
    if custom {
        let detail = match options {
            Some(options) => detail_of(cx, options)?,
            None => Local::null(),
        };
        put(cx, d, this, field::DETAIL, detail)?;
    }
    Ok(o)
}

/// The end of [`construct`] when a getter of the options gave a prototype a key of an event. node writes `type`, reads
/// `options[kTrustEvent]`, writes 3 fields, reads `options.detail` and writes it. So the fields that node wrote before
/// that getter are own properties of the event, and a write behind it takes the steps of `[[Set]]`.
#[cold]
#[inline(never)]
fn construct_late<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    proto: Local<'s, JsObject>,
    p: &Parts<'s>,
    (options, detail): (Local<'s, JsObject>, Local<'s>),
    custom: bool,
) -> JsResult<Local<'s, JsObject>> {
    let trust = d.key(cx, Ev::TrustEvent)?;
    // (options that have this key, or a Proxy: nothing tells which read it was, so it counts as this one)
    let by_detail = custom && cx.reads_undefined(options, trust);
    let own = match by_detail {
        true => field::DETAIL,
        false => field::TARGET,
    };
    let o = private_part(cx, d, proto, p)?;
    let written = FIELDS.into_iter().zip(p.values(detail));
    for (at, v) in written.take(own).skip(field::TYPE) {
        let key = d.key(cx, at)?;
        cx.create_data_property_or_throw(o, key, v)?;
    }
    if !by_detail {
        put_more(cx, d, o.into())?;
    }
    if custom {
        put(cx, d, o.into(), field::DETAIL, detail)?;
    }
    Ok(o)
}

/// The same for the key that only a CustomEvent has.
fn lacks_detail<'s>(cx: &mut Cx<'s>, d: Data<'s>, proto: Local<'s, JsObject>) -> JsResult<bool> {
    let key = d.key(cx, Ev::Detail)?;
    Ok(cx.reads_undefined(proto, key))
}

/// Whether `{}` has none of `names` from `Object.prototype`: node's own option objects are literals.
pub(crate) fn literal_lacks<'s>(cx: &mut Cx<'s>, names: &[&str]) -> bool {
    let proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    names.iter().all(|name| {
        let key = cx.key(name);
        cx.reads_undefined(proto, key)
    })
}

const FLAGS: [&str; 3] = ["bubbles", "cancelable", "composed"];

/// `new Event(type, { [kTrustEvent]: true })` of node's own code; `ty` is a string.
pub(crate) fn new_trusted<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    ty: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let proto = d.object(cx, Ev::EventProto)?;
    if is_quiet(cx, d, proto)? && literal_lacks(cx, &FLAGS) {
        let time = time_stamp_now(cx)?;
        let bits = TRUSTED;
        let parts = Parts { bits, time, ty };
        return event_from(cx, d, Ev::LikeEvent, &parts, Local::null());
    }
    let options = cx.new_object();
    let key = d.key(cx, Ev::TrustEvent)?;
    cx.create_data_property_or_throw(options, key, Local::boolean(true))?;
    let class = d.object(cx, Ev::Event)?;
    js::construct(cx, class.into(), &[ty, options.into()])
}

/// Keeps a class, its prototype and the model of its objects, which have the first `n` fields.
fn put_class<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    class: Local<'s, JsFunction>,
    (class_at, proto_at, like_at): (Ev, Ev, Ev),
    n: usize,
) -> JsResult<()> {
    let (no, none) = (Local::boolean(false), Local::undefined());
    let values = [Local::int32(0), Local::int32(0), none, none, no, no, none];
    let proto = js::get(cx, class, "prototype")?;
    d.put(cx, class_at, class)?;
    d.put(cx, proto_at, proto)?;
    let mut fields = [(d.key(cx, Ev::Bits)?, none); 7];
    for (slot, (item, v)) in fields.iter_mut().zip(FIELDS.into_iter().zip(values)) {
        *slot = (d.key(cx, item)?, v);
    }
    if let Some(proto) = proto.as_object() {
        let like = cx.new_template(proto, fields.get(..n).unwrap_or(&fields));
        d.put(cx, like_at, like)?;
    }
    Ok(())
}

/// The class CustomEvent, made at its first use: many programs need only Event and EventTarget.
pub(super) fn custom_class<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Local<'s, JsObject>> {
    if d.item(cx, Ev::Custom).is_undefined() {
        let event = d.item(cx, Ev::Event).as_function();
        let class = cx.new_host_class(custom_table, d.value(), event)?;
        put_class(
            cx,
            d,
            class,
            (Ev::Custom, Ev::CustomProto, Ev::LikeCustom),
            7,
        )?;
    }
    d.object(cx, Ev::Custom)
}

/// `new CustomEvent(type, { detail })` of node's own code (`[kCreateEvent]`, node:890-892).
pub(crate) fn new_custom<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    ty: Local<'s>,
    detail: Local<'s>,
) -> JsResult<Local<'s>> {
    let (class, proto) = (custom_class(cx, d)?, d.object(cx, Ev::CustomProto)?);
    let above = cx.get_prototype_of(class)?;
    let trust = d.key(cx, Ev::TrustEvent)?;
    let literal = cx.intrinsic(IntrinsicId::ObjectPrototype);
    if ty.is_string()
        && above.is_same_bits(&d.item(cx, Ev::Event))
        && is_quiet(cx, d, proto)?
        && lacks_detail(cx, d, proto)?
        && literal_lacks(cx, &FLAGS)
        && cx.reads_undefined(literal, trust)
    {
        let time = time_stamp_now(cx)?;
        let parts = Parts { bits: 0, time, ty };
        let detail = if detail.is_undefined() {
            Local::null()
        } else {
            detail
        };
        return Ok(event_from(cx, d, Ev::LikeCustom, &parts, detail)?.into());
    }
    let options = cx.new_object();
    cx.create_data_property_or_throw(options, "detail", detail)?;
    Ok(js::construct(cx, class.into(), &[ty, options.into()])?.into())
}

fn new_event_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = new_target.as_object() else {
        return Err(fail::no_new(cx, &args, "Event"));
    };
    let d = Data::of(cx, &args)?;
    let proto = cx.get_prototype_from_constructor(target, IntrinsicId::ObjectPrototype)?;
    if args.is_empty() {
        return Err(fail::missing_args(cx, &["type"]));
    }
    let list = (args.get(0), args.get(1));
    Ok(construct(cx, d, proto, list, false)?.into())
}

/// `new CustomEvent(type, options)`: its `super(type, options)` runs here while the class above it is Event.
fn new_custom_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = new_target.as_object() else {
        return Err(fail::no_new(cx, &args, "CustomEvent"));
    };
    let d = Data::of(cx, &args)?;
    if args.is_empty() {
        return Err(fail::missing_args(cx, &["type"]));
    }
    let above = cx.get_prototype_of(args.callee())?;
    if above.is_same_bits(&d.item(cx, Ev::Event)) {
        let proto = cx.get_prototype_from_constructor(target, IntrinsicId::ObjectPrototype)?;
        let list = (args.get(0), args.get(1));
        return Ok(construct(cx, d, proto, list, true)?.into());
    }
    let options = match args.get(1) {
        v if v.is_undefined() => cx.new_object_with_proto(Local::null()).into(),
        v => v,
    };
    let o = js::above(
        cx,
        args.callee().into(),
        &[args.get(0), options],
        new_target,
    )?;
    let detail = match args.get(1) {
        v if v.is_undefined_or_null() => Local::null(),
        v => {
            let detail = js::get(cx, v, "detail")?;
            if detail.is_undefined() {
                Local::null()
            } else {
                detail
            }
        }
    };
    put(cx, d, o.into(), field::DETAIL, detail)?;
    Ok(o.into())
}

// ---- the getters ---------------------------------------------------------------------------------

/// What a getter gives.
mod what {
    pub(super) const TARGET: u8 = 0;
    pub(super) const CURRENT_TARGET: u8 = 1;
    pub(super) const TYPE: u8 = 2;
    pub(super) const CANCELABLE: u8 = 3;
    pub(super) const DEFAULT_PREVENTED: u8 = 4;
    pub(super) const TIME_STAMP: u8 = 5;
    pub(super) const RETURN_VALUE: u8 = 6;
    pub(super) const BUBBLES: u8 = 7;
    pub(super) const COMPOSED: u8 = 8;
    pub(super) const EVENT_PHASE: u8 = 9;
    pub(super) const CANCEL_BUBBLE: u8 = 10;
}

/// The answer of a getter that needs `#bits` only, and the private field that node reads first.
const fn from_bits(what: u8, bits: i32) -> Option<(bool, &'static str)> {
    let cancelable = bits & CANCELABLE != 0;
    let prevented = bits & PREVENTED != 0;
    Some(match what {
        what::CANCELABLE => (cancelable, "#cancelable"),
        what::DEFAULT_PREVENTED => (cancelable && prevented, "#cancelable"),
        what::RETURN_VALUE => (!cancelable || !prevented, "#cancelable"),
        what::BUBBLES => (bits & BUBBLES != 0, "#bubbles"),
        what::COMPOSED => (bits & COMPOSED != 0, "#composed"),
        what::CANCEL_BUBBLE => (bits & STOPPED != 0, "#propagationStopped"),
        _ => return None,
    })
}

/// The form of a getter with no host frame.
struct Short<const WHAT: u8>;

impl<const WHAT: u8> HostForm for Short<WHAT> {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        short_getter(cx, this, data, WHAT)
    }
}

/// Its answer.
#[inline(never)]
fn short_getter<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    data: Local<'s>,
    what: u8,
) -> Option<Local<'s>> {
    let d = Data::from(data)?;
    let read = |cx: &Cx<'s>, i| short_field(cx, d, this, i);
    // (the type of an event of the model is a string, but a program can write each symbol)
    let ty = read(cx, field::TYPE)?;
    if !ty.is_string() {
        return None;
    }
    if from_bits(what, 0).is_some() {
        let bits = read(cx, field::BITS)?.as_int32()?;
        return from_bits(what, bits).map(|(on, _)| Local::boolean(on));
    }
    let dispatched = || Some(js::truthy(cx, read(cx, field::DISPATCHED)?));
    match what {
        what::TYPE => Some(ty),
        what::TIME_STAMP => read(cx, field::TIME),
        what::EVENT_PHASE => dispatched().map(|on| Local::int32(if on { 2 } else { 0 })),
        what::CURRENT_TARGET => match dispatched()? {
            true => read(cx, field::TARGET),
            false => Some(Local::null()),
        },
        _ => read(cx, field::TARGET),
    }
}

/// The getters of node:191-331.
fn event_getter<'s, const WHAT: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    getter_steps(cx, d, this, WHAT)
}

/// Their steps.
fn getter_steps<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    what: u8,
) -> JsResult<Local<'s>> {
    check(cx, d, this, "Event")?;
    if let Some((_, name)) = from_bits(what, 0) {
        let bits = bits(cx, d, this, name)?;
        return Ok(from_bits(what, bits).map_or(Local::undefined(), |(on, _)| Local::boolean(on)));
    }
    match what {
        what::TYPE => get(cx, d, this, field::TYPE),
        what::TIME_STAMP => {
            let key = d.key(cx, Ev::Time)?;
            match cx.private_get(this, key) {
                Some(v) => Ok(v),
                None => Err(fail::no_private_read(cx, this, "#timestamp")),
            }
        }
        what::EVENT_PHASE => {
            let on = get(cx, d, this, field::DISPATCHED)?;
            Ok(Local::int32(if js::truthy(cx, on) { 2 } else { 0 }))
        }
        what::CURRENT_TARGET => {
            let on = get(cx, d, this, field::DISPATCHED)?;
            match js::truthy(cx, on) {
                true => get(cx, d, this, field::TARGET),
                false => Ok(Local::null()),
            }
        }
        _ => get(cx, d, this, field::TARGET),
    }
}

/// `get isTrusted`: false for any other value.
fn is_trusted<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let key = Data::of(cx, &args)?.key(cx, Ev::Bits)?;
    let bits = cx.private_get(this, key).and_then(|v| v.as_int32());
    Ok(Local::boolean(bits.is_some_and(|b| b & TRUSTED != 0)))
}

/// node's `isCustomEvent(this)` and the field.
fn detail<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    if this.is_undefined_or_null()
        || !get(cx, d, this, field::TYPE)?.is_string()
        || get_detail(cx, d, this)?.is_undefined()
    {
        return Err(fail::invalid_this(cx, "CustomEvent"));
    }
    get_detail(cx, d, this)
}

/// `event[kDetail]`: a plain event has no such field.
#[inline(never)]
fn get_detail<'s>(cx: &mut Cx<'s>, d: Data<'s>, event: Local<'s>) -> JsResult<Local<'s>> {
    if let Some(v) = short_field(cx, d, event, field::DETAIL) {
        return Ok(v);
    }
    let key = d.key(cx, Ev::Detail)?;
    js::get_key(cx, event, key)
}

struct ShortDetail;

impl HostForm for ShortDetail {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let d = Data::from(data)?;
        if !short_field(cx, d, this, field::TYPE)?.is_string() {
            return None;
        }
        short_field(cx, d, this, field::DETAIL).filter(|v| !v.is_undefined())
    }
}

/// `event.type` of node's own code: node calls the getter by its public name.
#[inline(never)]
pub(super) fn public_type<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    event: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(v) = model_field(cx, d, event, field::TYPE)
        && v.is_string()
        && is_ours(cx, d, event, (Ev::KeyType, Ev::GetType))?
    {
        return Ok(v);
    }
    let key = d.key(cx, Ev::KeyType)?;
    js::get_key(cx, event, key)
}

/// `event.defaultPrevented` in the same way.
#[inline(never)]
pub(super) fn public_prevented<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    event: Local<'s>,
) -> JsResult<Local<'s>> {
    if model_field(cx, d, event, field::TYPE).is_some_and(|v| v.is_string())
        && let Some(bits) = model_field(cx, d, event, field::BITS).and_then(|v| v.as_int32())
        && is_ours(cx, d, event, (Ev::KeyPrevented, Ev::GetPrevented))?
    {
        let both = CANCELABLE | PREVENTED;
        return Ok(Local::boolean(bits & both == both));
    }
    let key = d.key(cx, Ev::KeyPrevented)?;
    js::get_key(cx, event, key)
}

/// Whether the getter of `key`, for an event with the shape of a model ([`model_field`]), is still the one of this file.
/// The prototype of a CustomEvent has none of the 2 keys while it is as it was made.
#[inline(always)]
fn is_ours<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    event: Local<'s>,
    (key, getter): (Ev, Ev),
) -> JsResult<bool> {
    let (key, getter) = (d.key(cx, key)?, d.item(cx, getter));
    let proto = d.object(cx, Ev::EventProto)?;
    if !cx.own_is_as(proto, key, getter, true) {
        return Ok(false);
    }
    let like = d.object(cx, Ev::LikeEvent)?;
    if cx.field_of(event, like, field::TYPE).is_some() {
        return Ok(true);
    }
    let Some(custom) = d.like(cx, Ev::CustomProto) else {
        return Ok(false);
    };
    Ok(cx.get_own_property(custom, key)?.is_none()
        && cx.get_prototype_of(custom)?.is_same_bits(&proto))
}

// ---- the methods ---------------------------------------------------------------------------------

/// `initEvent(type, bubbles = false, cancelable = false)` (node:140-150).
fn init_event<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    if args.is_empty() {
        return Err(fail::missing_args(cx, &["type"]));
    }
    let on = get(cx, d, this, field::DISPATCHED)?;
    if js::truthy(cx, on) {
        return Ok(Local::undefined());
    }
    let ty = cx.to_string(args.get(0))?;
    put(cx, d, this, field::TYPE, ty.into())?;
    for (i, bit, name) in [(1, BUBBLES, "#bubbles"), (2, CANCELABLE, "#cancelable")] {
        let to = flag(js::truthy(cx, args.get(i)), bit);
        set_bits(cx, d, this, (bit, to), name)?;
    }
    Ok(Local::undefined())
}

/// Is `depth` below 0, by the `<` of JS?
pub(crate) fn below_zero<'s>(cx: &mut Cx<'s>, depth: Local<'s>) -> JsResult<bool> {
    Ok(js::number_of(cx, depth)? < 0.0)
}

/// `${name} ${inspect(shown, opts)}`, the text of node's custom inspect functions.
pub(crate) fn named_text<'s>(
    cx: &mut Cx<'s>,
    name: Local<'s>,
    shown: Local<'s, JsObject>,
    opts: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    let name = cx.to_string(name)?;
    let opts = inspect::Options::from_call(cx, 2, opts.into(), none, none)?;
    let text = inspect::inspect_with(cx, shown.into(), &opts)?;
    let text = cx.new_string(&format!(" {text}"))?;
    Ok(cx.string_concat(name, text)?.into())
}

/// `Object.assign(to, from)`.
#[inline(never)]
pub(crate) fn assign<'s>(
    cx: &mut Cx<'s>,
    to: Local<'s, JsObject>,
    from: Local<'s>,
) -> JsResult<()> {
    let Some(from) = from.as_object() else {
        return Ok(());
    };
    if cx.assign_own(to, from)? {
        return Ok(());
    }
    let keys = cx.own_property_keys(from)?;
    for i in 0..cx.array_length(keys).unwrap_or(0) {
        cx.poll_interrupt()?;
        let key = cx.get_index(keys, i)?;
        let key = cx.to_property_key(key)?;
        if let Some(own) = cx.get_own_property(from, key)?
            && own.enumerable == Some(true)
        {
            let v = js::get_key(cx, from.into(), key)?;
            cx.put(to, key, v)?;
        }
    }
    Ok(())
}

/// `Object.assign({}, options, { depth })`.
pub(crate) fn with_depth<'s>(
    cx: &mut Cx<'s>,
    options: Local<'s>,
    depth: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let opts = cx.new_object();
    assign(cx, opts, options)?;
    cx.put(opts, "depth", depth)?;
    Ok(opts)
}

/// `options.depth === null ? null : options.depth - 1`; `loose`: `== null`.
pub(crate) fn less_depth<'s>(
    cx: &mut Cx<'s>,
    options: Local<'s>,
    loose: bool,
) -> JsResult<Local<'s>> {
    let depth = js::get(cx, options, "depth")?;
    if depth.is_null() || loose && depth.is_undefined() {
        return Ok(Local::null());
    }
    let depth = js::get(cx, options, "depth")?;
    js::one_less(cx, depth).map(Local::number)
}

/// `Number.isInteger(options.depth) ? options.depth - 1 : options.depth`.
fn next_depth<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<Local<'s>> {
    let depth = js::get(cx, options, "depth")?;
    let depth_now = js::get(cx, options, "depth")?;
    let whole = depth
        .as_number()
        .is_some_and(|n| n.is_finite() && n.trunc() == n);
    match (whole, depth_now.as_number()) {
        (true, Some(n)) => Ok(Local::number(n - 1.0)),
        _ => Ok(depth_now),
    }
}

/// The head of the custom inspect functions of Event and EventTarget: the name of the class for a negative depth
/// (`Err`), else the name and the options of the level below.
pub(super) fn inspect_head<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<Result<(Local<'s>, Local<'s, JsObject>), Local<'s>>> {
    let class = js::get(cx, this, "constructor")?;
    let name = js::get(cx, class, "name")?;
    if below_zero(cx, args.get(0))? {
        return Ok(Err(name));
    }
    let depth = next_depth(cx, args.get(1))?;
    Ok(Ok((name, with_depth(cx, args.get(1), depth)?)))
}

/// node:152-169.
fn event_inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    check(cx, d, this, "Event")?;
    let (name, opts) = match inspect_head(cx, this, &args)? {
        Ok(head) => head,
        Err(name) => return Ok(name),
    };
    let ty = get(cx, d, this, field::TYPE)?;
    let bits = bits(cx, d, this, "#defaultPrevented")?;
    let time = d.key(cx, Ev::Time)?;
    let time = cx.private_get(this, time).unwrap_or(Local::undefined());
    let shown = cx.new_object();
    for (key, v) in [
        ("type", ty),
        ("defaultPrevented", Local::boolean(bits & PREVENTED != 0)),
        ("cancelable", Local::boolean(bits & CANCELABLE != 0)),
        ("timeStamp", time),
    ] {
        cx.create_data_property_or_throw(shown, key, v)?;
    }
    named_text(cx, name, shown, opts)
}

/// `stopImmediatePropagation()`: it calls `this.stopPropagation()` by its public name (node:171-179).
fn stop_immediate<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    check(cx, d, this, "Event")?;
    let stop = js::get(cx, this, "stopPropagation")?;
    fail::call(cx, stop, this, &[], "this.stopPropagation")?;
    let key = d.key(cx, Ev::Stop)?;
    cx.put(this, key, Local::boolean(true))?;
    Ok(Local::undefined())
}

fn stop_propagation<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    if quick_stop(cx, d, this).is_none() {
        check(cx, d, this, "Event")?;
        set_bits(cx, d, this, (STOPPED, STOPPED), "#propagationStopped")?;
    }
    Ok(Local::undefined())
}

/// `#propagationStopped = true` for an event with the fields of a model, with its check; `None`, and nothing changed:
/// take the steps.
#[inline(always)]
fn quick_stop<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> Option<()> {
    let bits = checked_bits(cx, d, this)?;
    write_bits(cx, d, this, bits | STOPPED)
}

/// [`prevent`] in the same way.
#[inline(always)]
fn quick_prevent<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> Option<()> {
    let bits = checked_bits(cx, d, this)?;
    if bits & CANCELABLE == 0 || short_field(cx, d, this, field::PASSIVE)?.as_bool()? {
        return Some(());
    }
    write_bits(cx, d, this, bits | PREVENTED)
}

/// `#bits` of an event ([`check`]) with the fields of a model.
#[inline(always)]
fn checked_bits<'s>(cx: &Cx<'s>, d: Data<'s>, this: Local<'s>) -> Option<i32> {
    let bits = short_field(cx, d, this, field::BITS)?.as_int32()?;
    short_field(cx, d, this, field::TYPE)?
        .is_string()
        .then_some(bits)
}

/// `this.#bits = bits`; `None`, and nothing changed, if `this` has no such field.
#[inline(always)]
fn write_bits<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>, bits: i32) -> Option<()> {
    let (like, bits) = (d.like(cx, Ev::LikeEvent)?, Local::int32(bits));
    if cx.set_field_of(this, like, field::BITS, bits) {
        return Some(());
    }
    let key = d.short_key(cx, Ev::Bits)?;
    cx.private_set(this, key, bits).then_some(())
}

/// The steps of `preventDefault()` and of `returnValue = false`.
fn prevent<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>) -> JsResult<()> {
    let bits = bits(cx, d, this, "#cancelable")?;
    if bits & CANCELABLE == 0 {
        return Ok(());
    }
    let passive = get(cx, d, this, field::PASSIVE)?;
    if js::truthy(cx, passive) {
        return Ok(());
    }
    let new = Local::int32(bits | PREVENTED);
    if let Some(like) = d.like(cx, Ev::LikeEvent)
        && cx.set_field_of(this, like, field::BITS, new)
    {
        return Ok(());
    }
    // (a getter of a subclass can have changed another bit)
    set_bits(cx, d, this, (PREVENTED, PREVENTED), "#defaultPrevented")
}

fn prevent_default<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    if quick_prevent(cx, d, this).is_none() {
        check(cx, d, this, "Event")?;
        prevent(cx, d, this)?;
    }
    Ok(Local::undefined())
}

fn set_return_value<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let off = !js::truthy(cx, args.get(0));
    if off && quick_prevent(cx, d, this).is_some() {
        return Ok(Local::undefined());
    }
    check(cx, d, this, "Event")?;
    if off {
        prevent(cx, d, this)?;
    }
    Ok(Local::undefined())
}

fn set_cancel_bubble<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    check(cx, d, this, "Event")?;
    if js::truthy(cx, args.get(0)) {
        set_bits(cx, d, this, (STOPPED, STOPPED), "#propagationStopped")?;
    }
    Ok(Local::undefined())
}

/// `composedPath()`: `[target]` while a listener runs, else `[]`.
fn composed_path<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    check(cx, d, this, "Event")?;
    let on = get(cx, d, this, field::DISPATCHED)?;
    if !js::truthy(cx, on) {
        return Ok(cx.new_array().into());
    }
    let target = get(cx, d, this, field::TARGET)?;
    Ok(cx.create_array_from_list(&[target])?.into())
}
