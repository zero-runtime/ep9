// MIT License
//
// Copyright (c) Matteo Collina and Undici contributors
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

//! `MessageEvent` (map M4 W6 piece P2 EVT; plan STD-RUST, lane sr-workers): a port of undici's
//! `lib/web/websocket/events.js` (`MessageEvent`, `MessageEventInit`, `createFastMessageEvent`) and
//! `lib/web/webidl/index.js` as bundled in node v24.22.1 (`lib/internal/deps/undici/undici.js`,
//! undici 7.30.1, MIT: `THIRD-PARTY-LICENSE`, "undici") in Rust using `ep9_vm::HostTable`.
//!
//! ```text
//!  MessageEvent extends Event (HostTable class)
//!    fields (fast template): #bits, #timestamp, [type], [kTarget], [kIsBeingDispatched],
//!                            [kInPassiveListener], #eventInit
//!    #eventInit: plain dict { bubbles, cancelable, composed, data, lastEventId, origin, ports, source }
//!                (or the `init` object given to `createFastMessageEvent`, with `??=` defaults)
//!    brandCheck: OrdinaryHasInstance(MessageEvent, this) -> TypeError("Illegal invocation", ERR_INVALID_THIS)
//!                then private #eventInit -> TypeError("Cannot read private member #eventInit ...")
//!    isMessageEvent: private #eventInit present (reads no user property; uncloneable in clone/write.rs)
//! ```
//!
//! `K.mods["ep9:message_event"]` holds `{ __proto__: null, MessageEvent, createFastMessageEvent,
//! isMessageEvent, setMessagePort }`. `worker_threads/io.rs` calls [`create_fast_for_port`] directly
//! and `worker_threads.rs` reads [`brand_of`] for `Brands::is_uncloneable`.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{
    Args, Cx, ErrorKind, HostForm, HostTable, IntrinsicId, JsObject, JsResult, JsStr, JsString,
    Local, ObjectClass, PropertyDescriptor, Throw, WellKnownSymbol,
};

use super::errors::Text;
use super::event_target::data::{Data, Item};
use super::event_target::{Ev, MESSAGE_EVENT, data_of as event_data_of, event, fail, js};
use super::{get, inspect, throw_code};
use crate::keep;

/// The file that a stack trace names, matching node's undici bundle.
const FILE: &str = "node:internal/deps/undici/undici";

/// Items of the MessageEvent record ([`Data`]).
#[derive(Clone, Copy)]
enum Me {
    Events,
    Class,
    Proto,
    InitKey,
    LikeEvent,
    LikeInit,
    LikeFastInit,
    FallbackMap,
    PortClass,
    Empty,
    StrProto,
    ToWellFormedKey,
    ToWellFormedFn,
    Len,
}

impl Item for Me {
    #[inline(always)]
    fn at(self) -> u64 {
        self as u64
    }
}

/// Field indices inside `LikeInit` (alphabetical dict order).
mod init_field {
    pub(super) const DATA: usize = 3;
    pub(super) const LAST_EVENT_ID: usize = 4;
    pub(super) const ORIGIN: usize = 5;
    pub(super) const SOURCE: usize = 7;
}

/// Field indices inside `LikeFastInit` (the 5 fast fields in `createFastMessageEvent` order).
mod fast_field {
    pub(super) const DATA: usize = 0;
    pub(super) const ORIGIN: usize = 1;
    pub(super) const LAST_EVENT_ID: usize = 2;
    pub(super) const SOURCE: usize = 3;
}

/// Index of `#eventInit` in `LikeEvent` (right after Event's 6 fields).
const INIT_SLOT: usize = 6;

const PREFIX_CTOR: &str = "MessageEvent constructor";
const PREFIX_INIT: &str = "MessageEvent.initMessageEvent";

/// True when `Object.prototype` has none of MessageEventInit's 8 keys (0 relocs).
#[inline(never)]
fn lacks_init_fields(cx: &mut Cx<'_>) -> bool {
    let p = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let k0 = cx.key("bubbles");
    let k1 = cx.key("cancelable");
    let k2 = cx.key("composed");
    let k3 = cx.key("data");
    let k4 = cx.key("lastEventId");
    let k5 = cx.key("origin");
    let k6 = cx.key("ports");
    let k7 = cx.key("source");
    cx.reads_undefined(p, k0)
        && cx.reads_undefined(p, k1)
        && cx.reads_undefined(p, k2)
        && cx.reads_undefined(p, k3)
        && cx.reads_undefined(p, k4)
        && cx.reads_undefined(p, k5)
        && cx.reads_undefined(p, k6)
        && cx.reads_undefined(p, k7)
}

fn message_event_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("MessageEvent", 1, new_message_event_class);
    t.getter("data", get_data)
        .enumerable()
        .short_getter::<ShortInit<{ field_kind::DATA }>>();
    t.getter("origin", get_origin)
        .enumerable()
        .short_getter::<ShortInit<{ field_kind::ORIGIN }>>();
    t.getter("lastEventId", get_last_event_id)
        .enumerable()
        .short_getter::<ShortInit<{ field_kind::LAST_EVENT_ID }>>();
    t.getter("source", get_source)
        .enumerable()
        .short_getter::<ShortInit<{ field_kind::SOURCE }>>();
    t.getter("ports", get_ports).enumerable();
    t.method("initMessageEvent", 1, init_message_event)
        .enumerable();
    t.text(WellKnownSymbol::TO_STRING_TAG, "MessageEvent");
}

fn record_table(t: &mut HostTable) {
    t.file(FILE);
    t.item("MessageEvent", Me::Class as u32).enumerable();
    t.method("createFastMessageEvent", 2, host_create_fast)
        .enumerable();
    t.method("isMessageEvent", 1, host_is_message_event)
        .enumerable();
    t.method("setMessagePort", 1, host_set_message_port)
        .enumerable();
}

mod field_kind {
    pub(super) const DATA: u8 = 0;
    pub(super) const ORIGIN: u8 = 1;
    pub(super) const LAST_EVENT_ID: u8 = 2;
    pub(super) const SOURCE: u8 = 3;
}

/// Short getter for `data`, `origin`, `lastEventId`, `source` on a fast-shape MessageEvent.
struct ShortInit<const WHICH: u8>;

impl<const WHICH: u8> HostForm for ShortInit<WHICH> {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        let me = Data::from(data)?;
        let like_ev = me.like(cx, Me::LikeEvent)?;
        // `field_of` confirms exact shape (including prototype === MessageEvent.prototype),
        // which implies OrdinaryHasInstance(MessageEvent, this) is true and `#eventInit` is present.
        let init = cx.field_of(this, like_ev, INIT_SLOT)?;
        let (full_i, fast_i) = match WHICH {
            field_kind::DATA => (init_field::DATA, fast_field::DATA),
            field_kind::ORIGIN => (init_field::ORIGIN, fast_field::ORIGIN),
            field_kind::LAST_EVENT_ID => (init_field::LAST_EVENT_ID, fast_field::LAST_EVENT_ID),
            _ => (init_field::SOURCE, fast_field::SOURCE),
        };
        if let Some(like_init) = me.like(cx, Me::LikeInit)
            && let Some(v) = cx.field_of(init, like_init, full_i)
        {
            return Some(v);
        }
        let like_fast = me.like(cx, Me::LikeFastInit)?;
        cx.field_of(init, like_fast, fast_i)
    }
}

/// Makes `K.mods["ep9:message_event"]`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let ev = event_data_of(cx, k)?;
    let me = Data::make::<{ Me::Len as usize }>(cx);
    me.put(cx, Me::Events, ev.value())?;
    let init_key = cx.new_private_name("#eventInit");
    me.put(cx, Me::InitKey, init_key.value())?;
    let empty = cx.key("").value();
    me.put(cx, Me::Empty, empty)?;

    let str_proto = cx.intrinsic(IntrinsicId::StringPrototype);
    let twf_key = cx.key("toWellFormed");
    let twf_host = super::buffer::check::host_of(IntrinsicId::StringPrototype, "toWellFormed");
    let twf_fn = cx
        .get_own_property(str_proto, twf_key)?
        .filter(|d| d.is_data())
        .and_then(|d| d.value)
        .filter(|f| twf_host.is_some_and(|h| cx.runs_host(*f, h)))
        .unwrap_or_else(Local::undefined);
    me.put(cx, Me::StrProto, str_proto)?;
    me.put(cx, Me::ToWellFormedKey, twf_key.value())?;
    me.put(cx, Me::ToWellFormedFn, twf_fn)?;

    let parent = ev.item(cx, Ev::Event).as_function();
    let class = cx.new_host_class(message_event_table, me.value(), parent)?;
    let proto = js::get(cx, class, "prototype")?;
    me.put(cx, Me::Class, class)?;
    me.put(cx, Me::Proto, proto)?;

    // Fast template for MessageEvent instances (Event's 6 fields + #eventInit).
    if let Some(proto_obj) = proto.as_object() {
        let no = Local::boolean(false);
        let zero = Local::int32(0);
        let null = Local::null();
        let fields = [
            (ev.key(cx, Ev::Bits)?, zero),
            (ev.key(cx, Ev::Time)?, zero),
            (ev.key(cx, Ev::Type)?, empty),
            (ev.key(cx, Ev::Target)?, null),
            (ev.key(cx, Ev::Dispatched)?, no),
            (ev.key(cx, Ev::Passive)?, no),
            (init_key, null),
        ];
        let like_ev = cx.new_template(proto_obj, &fields);
        me.put(cx, Me::LikeEvent, like_ev)?;
    }

    // Fast templates for the `#eventInit` dict objects.
    let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let no = Local::boolean(false);
    let null = Local::null();
    let init_fields = [
        (cx.key("bubbles"), no),
        (cx.key("cancelable"), no),
        (cx.key("composed"), no),
        (cx.key("data"), null),
        (cx.key("lastEventId"), empty),
        (cx.key("origin"), empty),
        (cx.key("ports"), null),
        (cx.key("source"), null),
    ];
    let like_init = cx.new_template(obj_proto, &init_fields);
    me.put(cx, Me::LikeInit, like_init)?;

    let fast_fields = [
        (cx.key("data"), null),
        (cx.key("origin"), empty),
        (cx.key("lastEventId"), empty),
        (cx.key("source"), null),
        (cx.key("ports"), null),
    ];
    let like_fast_init = cx.new_template(obj_proto, &fast_fields);
    me.put(cx, Me::LikeFastInit, like_fast_init)?;

    let record = cx.new_object_with_proto(Local::null());
    cx.define_host_members(record, record_table, me.value())?;
    super::worker_threads::link_message_event(cx, k, record.into())?;
    Ok(record.into())
}

#[cold]
fn broken(cx: &mut Cx<'_>) -> Throw {
    cx.throw_type_error("ep9_rt: the keep table entry ep9:message_event is broken")
}

/// Extracts `Data` from a `K.mods["ep9:message_event"]` record value.
fn data_from_record<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Data<'s>> {
    let Some(obj) = record.as_object() else {
        return Err(broken(cx));
    };
    let class = cx.get(obj, "MessageEvent")?;
    let data = match class.as_function() {
        Some(f) if keep::runs_host_main(cx, f, new_message_event_class)? => {
            Data::from(cx.closure_data(f))
        }
        _ => None,
    };
    match data {
        Some(me) => Ok(me),
        None => Err(broken(cx)),
    }
}

/// Returns the `Data` of `ep9:message_event` if made (for `worker_threads::Brands`), or `Err` if broken.
pub(super) fn brand_of<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Option<Data<'s>>> {
    let Some(record) = keep::mods_get(cx, k, MESSAGE_EVENT)? else {
        return Ok(None);
    };
    data_from_record(cx, record).map(Some)
}

/// True if `o` is a `MessageEvent` (`#eventInit in o`, reads no user property).
#[inline]
pub(super) fn is_brand<'s>(
    cx: &mut Cx<'s>,
    me: Data<'s>,
    o: Local<'s, JsObject>,
) -> JsResult<bool> {
    if let Some(key) = me.short_key(cx, Me::InitKey)
        && cx.private_get(o, key).is_some()
    {
        return Ok(true);
    }
    let map = me.item(cx, Me::FallbackMap);
    if !map.is_undefined() {
        return cx.collection_has(map, ObjectClass::WeakMap, o);
    }
    Ok(false)
}

/// Stores the `MessagePort` class on `K.mods["ep9:message_event"]`.
pub(super) fn set_port_class<'s>(
    cx: &mut Cx<'s>,
    events_record: Local<'s>,
    port_class: Local<'s>,
) -> JsResult<()> {
    let me = data_from_record(cx, events_record)?;
    me.put(cx, Me::PortClass, port_class)
}

/// Fast path used by `worker_threads/io.rs` for `port.onmessage` and `BroadcastChannel`.
pub(super) fn create_fast_for_port<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    ty: Local<'s>,
    data: Local<'s>,
    ports: Option<Local<'s>>,
) -> JsResult<Local<'s>> {
    let record = get(cx, k, MESSAGE_EVENT)?;
    let me = data_from_record(cx, record)?;
    let ev = events_of(cx, me)?;
    let class = me.object(cx, Me::Class)?;
    let proto = me.object(cx, Me::Proto)?;
    let above = cx.get_prototype_of(class)?;
    let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let trust = ev.key(cx, Ev::TrustEvent)?;
    if ty.is_string()
        && above.is_same_bits(&ev.item(cx, Ev::Event))
        && event::is_quiet(cx, ev, proto)?
        && lacks_init_fields(cx)
        && cx.reads_undefined(obj_proto, trust)
        && let Some(like_fast) = me.like(cx, Me::LikeFastInit)
        && let Some(like_ev) = me.like(cx, Me::LikeEvent)
    {
        let data = if data.is_undefined_or_null() {
            Local::null()
        } else {
            data
        };
        let ports = match ports {
            Some(p) if !p.is_undefined_or_null() => p,
            _ => cx.new_array().into(),
        };
        let empty = me.item(cx, Me::Empty);
        let init_vals = [data, empty, empty, Local::null(), ports];
        if let Some(init) = cx.new_object_from(like_fast, &init_vals) {
            let time = event::time_stamp_now(cx)?;
            let no = Local::boolean(false);
            let ev_vals = [
                Local::int32(0),
                time,
                ty,
                Local::null(),
                no,
                no,
                init.into(),
            ];
            if let Some(o) = cx.new_object_from(like_ev, &ev_vals) {
                return Ok(o.into());
            }
        }
    }
    let init = cx.new_object();
    cx.create_data_property_or_throw(init, "data", data)?;
    if let Some(ports) = ports {
        cx.create_data_property_or_throw(init, "ports", ports)?;
    }
    create_fast_event(cx, me, ty, init.into())
}

// ---- helpers ----------------------------------------------------------------------------------------

fn events_of<'s>(cx: &mut Cx<'s>, me: Data<'s>) -> JsResult<Data<'s>> {
    match Data::from(me.item(cx, Me::Events)) {
        Some(d) => Ok(d),
        None => Err(broken(cx)),
    }
}

#[cold]
fn webidl_exception_text(cx: &mut Cx<'_>, text: Text) -> Throw {
    match text.finish(cx) {
        Ok(msg) => {
            let proto = cx.intrinsic(IntrinsicId::TypeErrorPrototype);
            let err = cx.new_thrown_error(proto, Some(msg));
            cx.throw(err)
        }
        Err(t) => t,
    }
}

/// `webidl.argumentLengthCheck({ length }, min, ctx)`.
fn check_arg_len(cx: &mut Cx<'_>, len: usize, min: usize, ctx: &str) -> JsResult<()> {
    if len >= min {
        return Ok(());
    }
    let mut out = Text::new();
    out.push(ctx);
    out.push(": ");
    push_text_u64(&mut out, min as u64);
    out.push(if min != 1 {
        " arguments required, but"
    } else {
        " argument required, but"
    });
    if len != 0 {
        out.push(" only");
    }
    out.push(" ");
    push_text_u64(&mut out, len as u64);
    out.push(" found.");
    Err(webidl_exception_text(cx, out))
}

/// `Function.prototype[Symbol.hasInstance].call(ctor, v)` (`OrdinaryHasInstance`, §7.3.22).
fn ordinary_has_instance<'s>(
    cx: &mut Cx<'s>,
    ctor: Local<'s, JsObject>,
    v: Local<'s>,
) -> JsResult<bool> {
    if !v.is_object() {
        return Ok(false);
    }
    let proto = cx.get(ctor, "prototype")?;
    if !proto.is_object() {
        let mut out = Text::new();
        out.push("Function has non-object prototype '");
        out.push(&cx.shown(proto));
        out.push("' in instanceof check");
        return Err(webidl_exception_text(cx, out));
    }
    let mut cur = v;
    let mut hops = 0u32;
    loop {
        let Some(obj) = cur.as_object() else {
            return Ok(false);
        };
        cur = cx.prototype_walk_step(obj, &mut hops)?;
        if cur.is_same_bits(&proto) {
            return Ok(true);
        }
        if !cur.is_object() {
            return Ok(false);
        }
    }
}

/// `webidl.brandCheck(this, MessageEvent)`.
fn brand_check<'s>(cx: &mut Cx<'s>, me: Data<'s>, this: Local<'s>) -> JsResult<()> {
    // Fast path: exact prototype check for direct/fast instances.
    let proto = me.item(cx, Me::Proto);
    if let Some(obj) = this.as_object()
        && !cx.is_proxy(obj)
        && cx.get_prototype_of(obj)?.is_same_bits(&proto)
    {
        return Ok(());
    }
    let class = me.object(cx, Me::Class)?;
    if ordinary_has_instance(cx, class, this)? {
        return Ok(());
    }
    Err(throw_code(
        cx,
        ErrorKind::TypeError,
        "Illegal invocation",
        "ERR_INVALID_THIS",
    ))
}

/// Reads `#eventInit` from `this` (or throws private member TypeError matching JS).
fn read_init<'s>(cx: &mut Cx<'s>, me: Data<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    let key = me.key(cx, Me::InitKey)?;
    if let Some(v) = cx.private_get(this, key) {
        return Ok(v);
    }
    let map = me.item(cx, Me::FallbackMap);
    if !map.is_undefined()
        && this.is_object()
        && let Some(v) = cx.collection_get(map, ObjectClass::WeakMap, this)?
    {
        return Ok(v);
    }
    Err(fail::no_private_read(cx, this, "#eventInit"))
}

/// Attaches `#eventInit = init` to `o` (using private field when extensible non-proxy, else WeakMap).
fn attach_init<'s>(
    cx: &mut Cx<'s>,
    me: Data<'s>,
    o: Local<'s, JsObject>,
    init: Local<'s>,
) -> JsResult<()> {
    let key = me.key(cx, Me::InitKey)?;
    let map = me.item(cx, Me::FallbackMap);
    if cx.private_get(o, key).is_some()
        || (!map.is_undefined() && cx.collection_has(map, ObjectClass::WeakMap, o)?)
    {
        return Err(cx.throw_type_error("Cannot initialize #eventInit twice on the same object"));
    }
    if !cx.is_proxy(o) && cx.is_extensible(o)? {
        cx.define_property_or_throw(o, key, PropertyDescriptor::data(init, true, false, false))?;
        return Ok(());
    }
    let map = if map.is_undefined() {
        let m = cx.new_collection(Local::null(), ObjectClass::WeakMap);
        me.put(cx, Me::FallbackMap, m)?;
        m.into()
    } else {
        map
    };
    cx.collection_set(map, ObjectClass::WeakMap, o, init)?;
    super::worker_threads::mark_message_event_fallback(cx)
}

/// `webidl.util.Stringify(V)` (message_event.js:79-93), appended to `out`.
fn push_stringify<'s>(cx: &mut Cx<'s>, out: &mut Text, v: Local<'s>) -> JsResult<()> {
    if let Some(sym) = v.as_symbol() {
        out.push("Symbol(");
        let desc = cx.symbol_description(sym);
        if let Some(s) = desc.as_string() {
            out.push_js(cx, s)?;
        } else {
            out.push("undefined");
        }
        out.push(")");
        return Ok(());
    }
    if v.is_null() {
        out.push("null");
        return Ok(());
    }
    if v.is_object() {
        let text = inspect::inspect(cx, v, 2)?;
        out.push(&text);
        return Ok(());
    }
    if let Some(s) = v.as_string() {
        out.push("\"");
        out.push_js(cx, s)?;
        out.push("\"");
        return Ok(());
    }
    if cx.is_bigint(v) {
        let s = cx.bigint_to_string(v, 10)?;
        out.push_js(cx, s)?;
        out.push("n");
        return Ok(());
    }
    out.push_value(cx, v)
}

/// `webidl.converters.DOMString(V, prefix, argument)`.
fn convert_dom_string<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    prefix: &str,
    argument: &str,
) -> JsResult<Local<'s, JsString>> {
    if v.as_symbol().is_some() {
        let mut out = Text::new();
        out.push(prefix);
        out.push(": ");
        out.push(argument);
        out.push(" is a symbol, which cannot be converted to a DOMString.");
        return Err(webidl_exception_text(cx, out));
    }
    if let Some(s) = v.as_string() {
        return Ok(s);
    }
    cx.to_string(v)
}

/// True when `String.prototype.toWellFormed` is still the realm's unmodified built-in method.
#[inline]
fn usv_is_plain<'s>(cx: &Cx<'s>, me: Data<'s>) -> bool {
    let Some(proto) = me.like(cx, Me::StrProto) else {
        return false;
    };
    let Some(key) = me.short_key(cx, Me::ToWellFormedKey) else {
        return false;
    };
    let f = me.item(cx, Me::ToWellFormedFn);
    !f.is_undefined() && cx.own_is_as(proto, key, f, false)
}

/// `webidl.converters.USVString(V)`: ToString then `String.prototype.toWellFormed()`.
fn convert_usv_string<'s>(cx: &mut Cx<'s>, me: Data<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    let s = match v.as_string() {
        Some(s) => s,
        None => cx.to_string(v)?,
    };
    if !usv_is_plain(cx, me) {
        let f = js::get(cx, s, "toWellFormed")?;
        return js::call(cx, f, s.into(), &[]);
    }
    let flat = cx.flatten(s)?;
    let JsStr::Utf16(units) = cx.json_units(flat) else {
        return Ok(s.into());
    };
    let has_lone = has_lone_surrogate(units);
    if !has_lone {
        return Ok(s.into());
    }
    let mut fixed: Vec<u16> = Vec::with_capacity(units.len());
    let mut i = 0;
    while let Some(&u) = units.get(i) {
        if (0xD800..=0xDBFF).contains(&u) {
            if let Some(&next) = units.get(i + 1)
                && (0xDC00..=0xDFFF).contains(&next)
            {
                fixed.push(u);
                fixed.push(next);
                i += 2;
                continue;
            }
            fixed.push(0xFFFD);
        } else if (0xDC00..=0xDFFF).contains(&u) {
            fixed.push(0xFFFD);
        } else {
            fixed.push(u);
        }
        i += 1;
    }
    Ok(cx.new_string_utf16(&fixed)?.into())
}

fn has_lone_surrogate(units: &[u16]) -> bool {
    let mut i = 0;
    while let Some(&u) = units.get(i) {
        if (0xD800..=0xDBFF).contains(&u) {
            if units
                .get(i + 1)
                .is_some_and(|&n| (0xDC00..=0xDFFF).contains(&n))
            {
                i += 2;
                continue;
            }
            return true;
        }
        if (0xDC00..=0xDFFF).contains(&u) {
            return true;
        }
        i += 1;
    }
    false
}

/// `webidl.converters.MessagePort`.
fn convert_message_port<'s>(
    cx: &mut Cx<'s>,
    me: Data<'s>,
    v: Local<'s>,
    prefix: &str,
    argument: &str,
) -> JsResult<Local<'s>> {
    let is_port = match me.item(cx, Me::PortClass).as_object() {
        Some(port_cls) => ordinary_has_instance(cx, port_cls, v)?,
        None => false,
    };
    if is_port {
        return Ok(v);
    }
    let mut out = Text::new();
    out.push(prefix);
    out.push(": Expected ");
    out.push(argument);
    out.push(" (\"");
    push_stringify(cx, &mut out, v)?;
    out.push("\") to be an instance of MessagePort.");
    Err(webidl_exception_text(cx, out))
}

/// `webidl.converters['sequence<MessagePort>']` (message_event.js:95-120).
fn convert_port_sequence<'s>(
    cx: &mut Cx<'s>,
    me: Data<'s>,
    v: Local<'s>,
    prefix: &str,
    argument: &str,
) -> JsResult<Local<'s>> {
    if !v.is_object() {
        let mut out = Text::new();
        out.push(prefix);
        out.push(": ");
        out.push(argument);
        out.push(" (");
        push_stringify(cx, &mut out, v)?;
        out.push(") is not iterable.");
        return Err(webidl_exception_text(cx, out));
    }
    let iter_sym = cx.well_known_symbol(WellKnownSymbol::ITERATOR);
    let iter_fn = cx.get_v(v, iter_sym)?;
    let method = if iter_fn.is_undefined_or_null() {
        Local::undefined()
    } else if !iter_fn.is_callable() {
        return Err(cx.throw_type_error("V?.[Symbol.iterator] is not a function"));
    } else {
        cx.call(iter_fn, v, &[])?
    };
    if method.is_undefined() {
        let mut out = Text::new();
        out.push(prefix);
        out.push(": ");
        out.push(argument);
        out.push(" is not iterable.");
        return Err(webidl_exception_text(cx, out));
    }
    let next = cx.get_v(method, "next")?;
    if !next.is_callable() {
        let mut out = Text::new();
        out.push(prefix);
        out.push(": ");
        out.push(argument);
        out.push(" is not iterable.");
        return Err(webidl_exception_text(cx, out));
    }
    let seq = cx.new_array();
    let mut index: u64 = 0;
    loop {
        cx.poll_interrupt()?;
        let next = cx.get_v(method, "next")?;
        let res = js::call(cx, next, method, &[])?;
        let done = cx.get_v(res, "done")?;
        let value = cx.get_v(res, "value")?;
        if cx.to_boolean(done) {
            break;
        }
        let mut item_arg = String::with_capacity(argument.len() + 8);
        item_arg.push_str(argument);
        item_arg.push('[');
        push_u64(&mut item_arg, index);
        item_arg.push(']');
        let port = convert_message_port(cx, me, value, prefix, &item_arg)?;
        cx.create_data_property_index_or_throw(seq, index, port)?;
        index += 1;
    }
    Ok(seq.into())
}

fn push_text_u64(out: &mut Text, mut n: u64) {
    let mut buf = [0u8; 20];
    let mut at = buf.len();
    loop {
        at -= 1;
        if let Some(slot) = buf.get_mut(at) {
            *slot = b'0' + (n % 10) as u8;
        }
        n /= 10;
        if n == 0 {
            break;
        }
    }
    if let Some(slice) = buf.get(at..)
        && let Ok(s) = std::str::from_utf8(slice)
    {
        out.push(s);
    }
}

fn push_u64(out: &mut String, mut n: u64) {
    let mut buf = [0u8; 20];
    let mut at = buf.len();
    loop {
        at -= 1;
        if let Some(slot) = buf.get_mut(at) {
            *slot = b'0' + (n % 10) as u8;
        }
        n /= 10;
        if n == 0 {
            break;
        }
    }
    if let Some(slice) = buf.get(at..)
        && let Ok(s) = std::str::from_utf8(slice)
    {
        out.push_str(s);
    }
}

/// Reads `name` from a non-Proxy object without invoking JS when it is missing on the prototype
/// chain or an own data property; returns `None` if reading could invoke user JS.
fn read_plain_no_js<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    name: &str,
) -> JsResult<Option<Local<'s>>> {
    let key = cx.key(name);
    if cx.reads_undefined(o, key) {
        return Ok(Some(Local::undefined()));
    }
    if let Some(desc) = cx.get_own_property(o, key)?
        && desc.get.is_none()
        && desc.set.is_none()
    {
        return Ok(Some(desc.value.unwrap_or_else(Local::undefined)));
    }
    Ok(None)
}

#[inline(never)]
fn materialize_dict<'s>(
    cx: &mut Cx<'s>,
    slow: &mut Option<Local<'s, JsObject>>,
    done: usize,
    vals: &[Local<'s>; 8],
) -> JsResult<Local<'s, JsObject>> {
    if let Some(o) = *slow {
        return Ok(o);
    }
    let o = cx.new_object();
    for i in 0..done {
        let k = match i {
            0 => "bubbles",
            1 => "cancelable",
            2 => "composed",
            3 => "data",
            4 => "lastEventId",
            5 => "origin",
            6 => "ports",
            _ => "source",
        };
        if let Some(&v) = vals.get(i) {
            cx.create_data_property_or_throw(o, k, v)?;
        }
    }
    *slow = Some(o);
    Ok(o)
}

/// Converted `MessageEventInit` dictionary fields in alphabetical order.
struct ConvertedInit<'s> {
    bubbles: bool,
    cancelable: bool,
    composed: bool,
    /// True only when `dict` was constructed via `LikeInit` with verified own data properties
    /// (so `Event` reading `bubbles`/`cancelable`/`composed` cannot observe inherited accessors).
    fast_dict: bool,
    dict: Local<'s, JsObject>,
}

/// `webidl.converters.MessageEventInit(dictionary, prefix, argument)`.
fn convert_init<'s>(
    cx: &mut Cx<'s>,
    me: Data<'s>,
    dictionary: Local<'s>,
    prefix: &str,
    argument: &str,
) -> JsResult<ConvertedInit<'s>> {
    if !dictionary.is_undefined_or_null() && !dictionary.is_object() {
        let mut out = Text::new();
        out.push(prefix);
        out.push(": Expected ");
        out.push_value(cx, dictionary)?;
        out.push(" to be one of: Null, Undefined, Object.");
        return Err(webidl_exception_text(cx, out));
    }
    let clean_proto = lacks_init_fields(cx);
    let mut dict_obj = match dictionary.as_object() {
        Some(o) => Some(o),
        None if dictionary.is_undefined() && !clean_proto => Some(cx.new_object()),
        None => None,
    };
    let empty = me.item(cx, Me::Empty);
    let mut vals = [
        Local::boolean(false),
        Local::boolean(false),
        Local::boolean(false),
        Local::null(),
        empty,
        empty,
        Local::null(),
        Local::null(),
    ];

    // Fast path when dictionary is undefined or null and Object.prototype, toWellFormed, and
    // Array iterator are clean (zero JS runs).
    let plain_obj = dict_obj.filter(|o| !cx.is_proxy(*o));
    let mut slow_obj: Option<Local<'s, JsObject>> =
        if !clean_proto || (dict_obj.is_some() && plain_obj.is_none()) {
            Some(cx.new_object())
        } else {
            None
        };

    if dict_obj.is_none()
        && slow_obj.is_none()
        && usv_is_plain(cx, me)
        && cx.array_steps_are_known()
    {
        let ports = cx.new_array();
        vals[6] = ports.into();
        if let Some(like) = me.like(cx, Me::LikeInit)
            && let Some(o) = cx.new_object_from(like, &vals)
        {
            return Ok(ConvertedInit {
                bubbles: false,
                cancelable: false,
                composed: false,
                fast_dict: true,
                dict: o,
            });
        }
    }

    // Read field `idx` (`name`): stays on the zero-JS path while `slow_obj` is `None` and the
    // property is a plain own data property or missing; materializes `slow_obj` with all already
    // converted fields BEFORE running any JS getter or coercion.
    let read_field = |cx: &mut Cx<'s>,
                      slow: &mut Option<Local<'s, JsObject>>,
                      dict_obj: Option<Local<'s, JsObject>>,
                      vals: &[Local<'s>; 8],
                      idx: usize,
                      name: &str|
     -> JsResult<Local<'s>> {
        let Some(o) = dict_obj else {
            return Ok(Local::undefined());
        };
        if slow.is_none()
            && let Some(po) = plain_obj
            && let Some(v) = read_plain_no_js(cx, po, name)?
        {
            return Ok(v);
        }
        materialize_dict(cx, slow, idx, vals)?;
        cx.get(o, name)
    };
    let finish_field = |cx: &mut Cx<'s>,
                        slow: &Option<Local<'s, JsObject>>,
                        vals: &mut [Local<'s>; 8],
                        idx: usize,
                        name: &str,
                        val: Local<'s>|
     -> JsResult<()> {
        if let Some(slot) = vals.get_mut(idx) {
            *slot = val;
        }
        if let Some(o) = *slow {
            cx.put(o, name, val)?;
        }
        Ok(())
    };

    // Exact alphabetical order from dictionaryConverter:
    // bubbles, cancelable, composed, data, lastEventId, origin, ports, source
    let b = read_field(cx, &mut slow_obj, dict_obj, &vals, 0, "bubbles")?;
    let bubbles = cx.to_boolean(b);
    finish_field(
        cx,
        &slow_obj,
        &mut vals,
        0,
        "bubbles",
        Local::boolean(bubbles),
    )?;

    let c = read_field(cx, &mut slow_obj, dict_obj, &vals, 1, "cancelable")?;
    let cancelable = cx.to_boolean(c);
    finish_field(
        cx,
        &slow_obj,
        &mut vals,
        1,
        "cancelable",
        Local::boolean(cancelable),
    )?;

    let cp = read_field(cx, &mut slow_obj, dict_obj, &vals, 2, "composed")?;
    let composed = cx.to_boolean(cp);
    finish_field(
        cx,
        &slow_obj,
        &mut vals,
        2,
        "composed",
        Local::boolean(composed),
    )?;

    let data = match read_field(cx, &mut slow_obj, dict_obj, &vals, 3, "data")? {
        v if v.is_undefined() => Local::null(),
        v => v,
    };
    finish_field(cx, &slow_obj, &mut vals, 3, "data", data)?;

    let raw_id = read_field(cx, &mut slow_obj, dict_obj, &vals, 4, "lastEventId")?;
    let last_event_id = if raw_id.is_undefined() {
        empty
    } else if raw_id.is_string() {
        raw_id
    } else {
        if raw_id.is_object() {
            materialize_dict(cx, &mut slow_obj, 4, &vals)?;
            if dictionary.is_undefined() && dict_obj.is_none() {
                dict_obj = Some(cx.new_object());
            }
        }
        let mut arg = String::with_capacity(argument.len() + 12);
        arg.push_str(argument);
        arg.push_str(".lastEventId");
        convert_dom_string(cx, raw_id, prefix, &arg)?.into()
    };
    finish_field(cx, &slow_obj, &mut vals, 4, "lastEventId", last_event_id)?;

    let raw_origin = read_field(cx, &mut slow_obj, dict_obj, &vals, 5, "origin")?;
    let origin = if raw_origin.is_undefined() && usv_is_plain(cx, me) {
        empty
    } else {
        if raw_origin.is_object() || !usv_is_plain(cx, me) {
            materialize_dict(cx, &mut slow_obj, 5, &vals)?;
            if dictionary.is_undefined() && dict_obj.is_none() {
                dict_obj = Some(cx.new_object());
            }
        }
        let input = if raw_origin.is_undefined() {
            empty
        } else {
            raw_origin
        };
        convert_usv_string(cx, me, input)?
    };
    finish_field(cx, &slow_obj, &mut vals, 5, "origin", origin)?;

    let raw_ports = read_field(cx, &mut slow_obj, dict_obj, &vals, 6, "ports")?;
    let ports = if raw_ports.is_undefined() && cx.array_steps_are_known() {
        cx.new_array().into()
    } else {
        materialize_dict(cx, &mut slow_obj, 6, &vals)?;
        if dictionary.is_undefined() && dict_obj.is_none() {
            dict_obj = Some(cx.new_object());
        }
        let input = if raw_ports.is_undefined() {
            cx.new_array().into()
        } else {
            raw_ports
        };
        let mut arg = String::with_capacity(argument.len() + 6);
        arg.push_str(argument);
        arg.push_str(".ports");
        convert_port_sequence(cx, me, input, prefix, &arg)?
    };
    finish_field(cx, &slow_obj, &mut vals, 6, "ports", ports)?;

    let raw_source = read_field(cx, &mut slow_obj, dict_obj, &vals, 7, "source")?;
    let source = if raw_source.is_undefined() || raw_source.is_null() {
        Local::null()
    } else {
        materialize_dict(cx, &mut slow_obj, 7, &vals)?;
        let mut arg = String::with_capacity(argument.len() + 7);
        arg.push_str(argument);
        arg.push_str(".source");
        convert_message_port(cx, me, raw_source, prefix, &arg)?
    };
    finish_field(cx, &slow_obj, &mut vals, 7, "source", source)?;

    let (dict, fast_dict) = match slow_obj {
        Some(o) => (o, false),
        None => {
            if let Some(like) = me.like(cx, Me::LikeInit)
                && let Some(o) = cx.new_object_from(like, &vals)
            {
                (o, true)
            } else {
                let o = materialize_dict(cx, &mut slow_obj, 8, &vals)?;
                (o, false)
            }
        }
    };
    Ok(ConvertedInit {
        bubbles,
        cancelable,
        composed,
        fast_dict,
        dict,
    })
}

/// Constructs a `MessageEvent` with converted init and `new_target` (matching `super(type, dict); this.#eventInit = dict;`).
fn construct_with_init<'s>(
    cx: &mut Cx<'s>,
    me: Data<'s>,
    callee: Local<'s, JsObject>,
    new_target: Local<'s>,
    ty: Local<'s, JsString>,
    c: &ConvertedInit<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let init_obj = c.dict;
    let ev = events_of(cx, me)?;
    let above = cx.get_prototype_of(callee)?;
    let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let trust = ev.key(cx, Ev::TrustEvent)?;
    if c.fast_dict
        && above.is_same_bits(&ev.item(cx, Ev::Event))
        && cx.reads_undefined(obj_proto, trust)
    {
        let Some(target) = new_target.as_object() else {
            return Err(broken(cx));
        };
        let proto_opt = if target.is_same_bits(&callee) {
            Some(me.object(cx, Me::Proto)?)
        } else if !cx.is_proxy(target)
            && let Some(desc) = cx.get_own_property(target, "prototype")?
            && desc.is_data()
        {
            desc.value.and_then(|v| v.as_object())
        } else {
            None
        };
        if let Some(proto) = proto_opt
            && event::is_quiet(cx, ev, proto)?
            && let Some(like_ev) = me.like(cx, Me::LikeEvent)
        {
            let time = event::time_stamp_now(cx)?;
            let mut bits = 0i32;
            if c.bubbles {
                bits |= event::BUBBLES;
            }
            if c.cancelable {
                bits |= event::CANCELABLE;
            }
            if c.composed {
                bits |= event::COMPOSED;
            }
            let no = Local::boolean(false);
            let vals = [
                Local::int32(bits),
                time,
                ty.into(),
                Local::null(),
                no,
                no,
                init_obj.into(),
            ];
            let made = if proto.is_same_bits(&me.item(cx, Me::Proto)) {
                cx.new_object_from(like_ev, &vals)
            } else {
                cx.new_object_below(proto, like_ev, &vals)
            };
            if let Some(o) = made {
                return Ok(o);
            }
        }
    }
    let o = cx.construct_super(callee, &[ty.into(), init_obj.into()], new_target)?;
    attach_init(cx, me, o, init_obj.into())?;
    Ok(o)
}

// ---- constructor and methods -----------------------------------------------------------------------

fn new_message_event_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if new_target.is_undefined() {
        // node's undici bundle binds the class expression as `_MessageEvent`.
        return Err(fail::no_new(cx, &args, "_MessageEvent"));
    }
    let me = Data::of(cx, &args)?;
    check_arg_len(cx, args.len(), 1, PREFIX_CTOR)?;
    let ty = convert_dom_string(cx, args.get(0), PREFIX_CTOR, "type")?;
    let c = convert_init(cx, me, args.get(1), PREFIX_CTOR, "eventInitDict")?;
    let o = construct_with_init(cx, me, args.callee().into(), new_target, ty, &c)?;
    Ok(o.into())
}

#[inline(never)]
fn get_field_by<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    name: &str,
) -> JsResult<Local<'s>> {
    let me = Data::of(cx, args)?;
    brand_check(cx, me, this)?;
    let init = read_init(cx, me, this)?;
    cx.get_v(init, name)
}

fn get_data<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    get_field_by(cx, this, &args, "data")
}

fn get_origin<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    get_field_by(cx, this, &args, "origin")
}

fn get_last_event_id<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    get_field_by(cx, this, &args, "lastEventId")
}

fn get_source<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    get_field_by(cx, this, &args, "source")
}

fn get_ports<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let me = Data::of(cx, &args)?;
    brand_check(cx, me, this)?;
    let global = cx.global();
    let obj_ctor = js::get(cx, global, "Object")?;
    let is_frozen = js::get(cx, obj_ctor, "isFrozen")?;
    let init = read_init(cx, me, this)?;
    let ports = cx.get_v(init, "ports")?;
    let frozen_v = js::call(cx, is_frozen, obj_ctor, &[ports])?;
    if !cx.to_boolean(frozen_v) {
        let obj_ctor = js::get(cx, global, "Object")?;
        let freeze = js::get(cx, obj_ctor, "freeze")?;
        let ports = cx.get_v(init, "ports")?;
        js::call(cx, freeze, obj_ctor, &[ports])?;
    }
    cx.get_v(init, "ports")
}

/// `initMessageEvent(type, bubbles=false, cancelable=false, data=null, origin='', lastEventId='', source=null, ports=[])`.
fn init_message_event<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let me = Data::of(cx, &args)?;
    brand_check(cx, me, this)?;
    check_arg_len(cx, args.len(), 1, PREFIX_INIT)?;
    let ty = args.get(0);
    let bubbles = match args.get(1) {
        v if v.is_undefined() => Local::boolean(false),
        v => v,
    };
    let cancelable = match args.get(2) {
        v if v.is_undefined() => Local::boolean(false),
        v => v,
    };
    let data = match args.get(3) {
        v if v.is_undefined() => Local::null(),
        v => v,
    };
    let origin = match args.get(4) {
        v if v.is_undefined() => me.item(cx, Me::Empty),
        v => v,
    };
    let last_event_id = match args.get(5) {
        v if v.is_undefined() => me.item(cx, Me::Empty),
        v => v,
    };
    let source = match args.get(6) {
        v if v.is_undefined() => Local::null(),
        v => v,
    };
    let ports = match args.get(7) {
        v if v.is_undefined() => cx.new_array().into(),
        v => v,
    };
    let dict = cx.new_object();
    cx.create_data_property_or_throw(dict, "bubbles", bubbles)?;
    cx.create_data_property_or_throw(dict, "cancelable", cancelable)?;
    cx.create_data_property_or_throw(dict, "data", data)?;
    cx.create_data_property_or_throw(dict, "origin", origin)?;
    cx.create_data_property_or_throw(dict, "lastEventId", last_event_id)?;
    cx.create_data_property_or_throw(dict, "source", source)?;
    cx.create_data_property_or_throw(dict, "ports", ports)?;
    let class = me.object(cx, Me::Class)?;
    Ok(js::construct(cx, class.into(), &[ty, dict.into()])?.into())
}

#[inline(never)]
fn put_if_nullish<'s>(cx: &mut Cx<'s>, o: Local<'s>, name: &str, val: Local<'s>) -> JsResult<()> {
    if cx.get_v(o, name)?.is_undefined_or_null() {
        cx.put(o, name, val)?;
    }
    Ok(())
}

/// `createFastMessageEvent(type, init)` (message_event.js:278-287).
fn create_fast_event<'s>(
    cx: &mut Cx<'s>,
    me: Data<'s>,
    ty: Local<'s>,
    init: Local<'s>,
) -> JsResult<Local<'s>> {
    let class = me.object(cx, Me::Class)?;
    let o = cx.construct_super(class, &[ty, init], class.into())?;
    attach_init(cx, me, o, init)?;
    let empty = me.item(cx, Me::Empty);
    put_if_nullish(cx, init, "data", Local::null())?;
    put_if_nullish(cx, init, "origin", empty)?;
    put_if_nullish(cx, init, "lastEventId", empty)?;
    put_if_nullish(cx, init, "source", Local::null())?;
    if cx.get_v(init, "ports")?.is_undefined_or_null() {
        let arr = cx.new_array();
        cx.put(init, "ports", arr)?;
    }
    Ok(o.into())
}

fn host_create_fast<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let me = Data::of(cx, &args)?;
    create_fast_event(cx, me, args.get(0), args.get(1))
}

fn host_is_message_event<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let me = Data::of(cx, &args)?;
    let v = args.get(0);
    let Some(o) = v.as_object() else {
        let mut out = Text::new();
        out.push("Cannot use 'in' operator to search for '#eventInit' in ");
        out.push(&cx.shown(v));
        return Err(webidl_exception_text(cx, out));
    };
    Ok(Local::boolean(is_brand(cx, me, o)?))
}

fn host_set_message_port<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let me = Data::of(cx, &args)?;
    me.put(cx, Me::PortClass, args.get(0))?;
    Ok(Local::undefined())
}
