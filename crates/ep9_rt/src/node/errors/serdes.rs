//! An uncaught error on its way out of a worker: node's `lib/internal/error_serdes.js` (v24.22.1). MIT
//! (THIRD-PARTY-LICENSE, "Node.js").
//!
//! ```text
//!  worker: serializeError(e)  ─► { kind, data } ─► bytes ─► parent: deserializeError({ kind, data })
//!    0  an Error whose class the parent has: { constructor: 'TypeError', properties: key ─► descriptor }
//!    1  a value that can be cloned           3  a symbol: its text
//!    2  another value: its inspect text      4  its own inspect text      5  a cause that came before
//! ```
//!
//! ep9 change: `{ kind, data }` in place of a Buffer with the kind in its first byte.

use ep9_vm::{
    Args, Cx, HostFn, IntrinsicId, JsObject, JsResult, Local, ObjectClass, PropertyDescriptor,
    WellKnownSymbol,
};

use super::super::{inspect, object_of};
use super::{define, read};
use crate::{clone, keep};

const ERROR: i32 = 0;
const OBJECT: i32 = 1;
const INSPECTED: i32 = 2;
const SYMBOL: i32 = 3;
const CUSTOM: i32 = 4;
const CIRCULAR: i32 = 5;

/// The classes that a parent has.
const CLASSES: [(&str, IntrinsicId); 7] = [
    ("Error", IntrinsicId::ErrorPrototype),
    ("TypeError", IntrinsicId::TypeErrorPrototype),
    ("RangeError", IntrinsicId::RangeErrorPrototype),
    ("URIError", IntrinsicId::UriErrorPrototype),
    ("SyntaxError", IntrinsicId::SyntaxErrorPrototype),
    ("ReferenceError", IntrinsicId::ReferenceErrorPrototype),
    ("EvalError", IntrinsicId::EvalErrorPrototype),
];

/// The record `ep9:error_serdes` of `worker.rs`: `serializeError` and `deserializeError`.
pub(crate) fn make_serdes<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    let table: [(&str, u32, HostFn); 2] = [
        ("serializeError", 1, host_serialize),
        ("deserializeError", 1, host_deserialize),
    ];
    object_of(cx, &table, k.into())
}

fn host_serialize<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = keep::of_callee(cx, &args)?;
    let proto = cx.intrinsic(IntrinsicId::SetPrototype);
    let seen = cx.new_collection(proto, ObjectClass::Set);
    Ok(serialize(cx, k, args.get(0), seen)?.into())
}

fn host_deserialize<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = keep::of_callee(cx, &args)?;
    deserialize(cx, k, args.get(0))
}

// ---- the way out ----------------------------------------------------------------------------------------

fn pair<'s>(cx: &mut Cx<'s>, kind: i32, data: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object();
    define(cx, o, "kind", Local::int32(kind))?;
    define(cx, o, "data", data)?;
    Ok(o)
}

/// `{ kind, data: inspect(v) }`.
fn inspected<'s>(cx: &mut Cx<'s>, kind: i32, v: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let text = super::messages::inspect_default(cx, v)?;
    let text = cx.new_string(&text)?;
    pair(cx, kind, text.into())
}

/// The value of a step, or `None` after a throw of the program: then the next form of the value is tried.
/// (A termination goes on.)
fn tried<'s, T>(cx: &mut Cx<'s>, r: JsResult<T>) -> JsResult<Option<T>> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(t) => {
            cx.catch_exception(t)?;
            Ok(None)
        }
    }
}

/// `serializeError(e, rememberSet)`.
fn serialize<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    e: Local<'s>,
    seen: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    if e.as_symbol().is_some() {
        return inspected(cx, SYMBOL, e);
    }
    if let Some(o) = e.as_object().filter(|_| !e.is_callable()) {
        let r = as_error(cx, k, o, seen);
        if let Some(Some(done)) = tried(cx, r)? {
            return Ok(done);
        }
    }
    if let Some(o) = e.as_object() {
        let r = with_own_text(cx, o);
        if let Some(Some(done)) = tried(cx, r)? {
            return Ok(done);
        }
    }
    let r = bytes(cx, k, e).and_then(|data| pair(cx, OBJECT, data));
    match tried(cx, r)? {
        Some(done) => Ok(done),
        None => inspected(cx, INSPECTED, e),
    }
}

/// The form [`ERROR`] or [`CIRCULAR`], or `None` for no error of a class that the parent has.
fn as_error<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    e: Local<'s, JsObject>,
    seen: Local<'s, JsObject>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    // Object.prototype.toString.call(e) === '[object Error]'
    let tag = cx.well_known_symbol(WellKnownSymbol::TO_STRING_TAG);
    let is_error = match cx.get(e, tag)?.as_string() {
        Some(tag) => cx.to_rust_string(tag)? == "Error",
        None => cx.is_error(e),
    };
    if !is_error {
        return Ok(None);
    }
    if cx.collection_has(seen, ObjectClass::Set, e)? {
        return pair(cx, CIRCULAR, Local::undefined()).map(Some);
    }
    cx.collection_set(seen, ObjectClass::Set, e, Local::undefined())?;
    let Some(class) = class_name(cx, e)? else {
        return Ok(None);
    };
    let o = cx.new_object();
    let class = cx.new_string(class)?;
    define(cx, o, "constructor", class.into())?;
    let properties = properties(cx, k, e, seen)?;
    define(cx, o, "properties", properties.into())?;
    let data = bytes(cx, k, o.into())?;
    pair(cx, ERROR, data).map(Some)
}

/// The first name of the own `constructor` of `e` and of its prototypes that is one of [`CLASSES`].
fn class_name<'s>(cx: &mut Cx<'s>, e: Local<'s, JsObject>) -> JsResult<Option<&'static str>> {
    // (node reads all constructors, then their names)
    let classes = cx.scratch_list();
    // (`hops`: proxies can make a chain with no end; then this step throws, and the next form is taken)
    let (mut at, mut hops) = (Some(e), 0);
    while let Some(o) = at {
        let d = cx.get_own_property(o, "constructor")?;
        if let Some(class) = d.and_then(|d| d.value).filter(|c| cx.to_boolean(*c)) {
            classes.push(class);
        }
        at = cx.prototype_walk_step(o, &mut hops)?.as_object();
    }
    for i in 0..classes.len() {
        let class = classes.get(i);
        let class = cx.to_object(class)?;
        let name = cx.get_own_property(class, "name")?.and_then(|d| d.value);
        let Some(name) = name.and_then(|n| n.as_string()) else {
            continue;
        };
        let name = cx.to_rust_string(name)?;
        if let Some(row) = CLASSES.iter().find(|row| row.0 == name) {
            return Ok(Some(row.0));
        }
    }
    Ok(None)
}

/// `TryGetAllProperties(e, e, rememberSet)`: the descriptors of all string keys of `e` and of its
/// prototypes, those of the last prototype first.
fn properties<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    e: Local<'s, JsObject>,
    seen: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    cx.check_native_stack()?;
    let all = cx.new_object_with_proto(Local::null());
    let chain = cx.scratch_list();
    let (mut at, mut hops) = (Some(e), 0);
    while let Some(o) = at {
        chain.push(o);
        at = cx.prototype_walk_step(o, &mut hops)?.as_object();
    }
    for i in (0..chain.len()).rev() {
        let Some(o) = chain.get(i).as_object() else {
            continue;
        };
        let keys = cx.own_property_keys(o)?;
        for i in 0..cx.array_length(keys).unwrap_or(0) {
            let key = cx.get_index(keys, i)?;
            let Some(name) = key.as_string() else {
                continue;
            };
            let key = cx.to_property_key(key)?;
            let r = cx.get_own_property(o, key);
            let Some(d) = tried(cx, r)? else {
                continue;
            };
            // (a getter deleted it, or a proxy names a key that it does not have: node reads `get` of
            // undefined, so the error goes out in the next form)
            let Some(mut d) = d else {
                return Err(cx.throw_type_error("ep9_rt: a key with no property"));
            };
            let name = cx.to_rust_string(name)?;
            if let Some(get) = d.get.filter(|get| get.is_callable() && name != "__proto__") {
                let r = cx.call(get, e, &[]);
                if let Some(v) = tried(cx, r)? {
                    d = PropertyDescriptor {
                        value: Some(v),
                        get: None,
                        set: None,
                        ..d
                    };
                }
            }
            if name == "cause" {
                let cause = d.value.unwrap_or(Local::undefined());
                d.value = Some(serialize(cx, k, cause, seen)?.into());
            } else if !d
                .value
                .is_some_and(|v| !v.is_callable() && v.as_symbol().is_none())
            {
                continue;
            }
            let d = cx.from_property_descriptor(Some(d))?;
            cx.create_data_property_or_throw(all, key, d)?;
        }
    }
    Ok(all)
}

/// The form [`CUSTOM`] of a value with a function for its inspect text.
fn with_own_text<'s>(
    cx: &mut Cx<'s>,
    e: Local<'s, JsObject>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    let key = inspect::custom_key(cx)?;
    match cx.has_property(e, key)? {
        true => inspected(cx, CUSTOM, e.into()).map(Some),
        false => Ok(None),
    }
}

/// `v8.serialize(v)`: the bytes in an ArrayBuffer.
fn bytes<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, v: Local<'s>) -> JsResult<Local<'s>> {
    let wire = clone::serialize(cx, k, v, None, None)?.wire;
    let what = match (wire.sabs.is_empty(), wire.keys.is_empty()) {
        (true, true) => None,
        (false, _) => Some("#<SharedArrayBuffer>"),
        _ => Some("A key"),
    };
    if let Some(what) = what {
        let text = clone::cannot_clone(what);
        return Err(clone::data_clone_error(cx, k, &text));
    }
    if !wire.shared.is_empty() {
        let text = clone::cannot_clone("#<Histogram>");
        return Err(clone::data_clone_error(cx, k, &text));
    }
    let proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    let buffer = cx.allocate_array_buffer(proto, wire.bytes.len() as u64, None)?;
    cx.write_buffer_bytes(buffer, 0, &wire.bytes)?;
    Ok(buffer.into())
}

// ---- the way in -------------------------------------------------------------------------------------------

/// `v8.deserialize(buffer)`.
fn value<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, buffer: Local<'s>) -> JsResult<Local<'s>> {
    let len = cx.array_buffer_byte_length(buffer)?;
    let mut wire = clone::Wire::default();
    cx.read_buffer_bytes(buffer, 0, len, &mut wire.bytes)?;
    clone::read(cx, k, &wire, None, None)
}

/// `deserializeError({ kind, data })`.
fn deserialize<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    from: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.check_native_stack()?;
    let kind = read(cx, from, "kind")?.as_int32();
    let data = read(cx, from, "data")?;
    match kind {
        Some(ERROR) => error(cx, k, data),
        Some(OBJECT) => value(cx, k, data),
        Some(INSPECTED) => Ok(data),
        Some(SYMBOL) => {
            // Symbol(text)
            let text = cx.to_rust_string(data)?;
            let text = text.strip_prefix("Symbol(").unwrap_or(&text);
            let text = cx.new_string(text.strip_suffix(')').unwrap_or(text))?;
            Ok(cx.symbol_for(text)?.into())
        }
        Some(CUSTOM) => shown_as(cx, data),
        _ => {
            let text = cx.new_string("[Circular object]")?;
            shown_as(cx, text.into())
        }
    }
}

/// The error of the form [`ERROR`]: `Object.create(errors[constructor].prototype, properties)`.
fn error<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>, data: Local<'s>) -> JsResult<Local<'s>> {
    let o = value(cx, k, data)?;
    let class = read(cx, o, "constructor")?;
    let properties = read(cx, o, "properties")?;
    let class = cx.to_rust_string(class)?;
    let row = CLASSES.iter().find(|row| row.0 == class);
    let (Some((_, proto)), Some(properties)) = (row, properties.as_object()) else {
        return Err(cx.throw_type_error("ep9_rt: an error of a worker in no known form"));
    };
    let tag = cx.new_object_with_proto(Local::null());
    let name = cx.new_string("Error")?;
    define(cx, tag, "value", name.into())?;
    define(cx, tag, "configurable", Local::boolean(true))?;
    let tag = PropertyDescriptor::data(tag.into(), false, true, false);
    let key = cx.well_known_symbol(WellKnownSymbol::TO_STRING_TAG);
    cx.define_property_or_throw(properties, key, tag)?;
    if cx.has_property(properties, "cause")?
        && let Some(cause) = read(cx, properties.into(), "cause")?.as_object()
        && cx.has_property(cause, "value")?
    {
        let v = read(cx, cause.into(), "value")?;
        let v = deserialize(cx, k, v)?;
        cx.set(cause, "value", v, true)?;
    }
    let proto = cx.intrinsic(*proto);
    let e = cx.new_object_with_proto(proto);
    let keys = cx.own_property_keys(properties)?;
    // (Object.defineProperties reads all descriptors, then defines them; each one is plain data here)
    for i in 0..cx.array_length(keys).unwrap_or(0) {
        let key = cx.get_index(keys, i)?;
        let key = cx.to_property_key(key)?;
        let d = cx.get(properties, key)?;
        let d = cx.to_property_descriptor(d)?;
        cx.define_property_or_throw(e, key, d)?;
    }
    Ok(e.into())
}

/// An object with no prototype that `util.inspect` shows as `text`.
fn shown_as<'s>(cx: &mut Cx<'s>, text: Local<'s>) -> JsResult<Local<'s>> {
    let o = cx.new_object_with_proto(Local::null());
    let key = inspect::custom_key(cx)?;
    let f = cx.new_builtin_closure(give, "[nodejs.util.inspect.custom]", 0, text);
    cx.create_data_property_or_throw(o, key, f)?;
    Ok(o.into())
}

fn give<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.closure_data(args.callee()))
}
