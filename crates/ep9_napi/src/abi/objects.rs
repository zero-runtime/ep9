//! Objects, arrays and properties.

use ep9_vm::{Cx, JsKey, JsObject, Local, PropertyDescriptor};

use crate::call::{ClassBrand, js, new_function, plain};
use crate::env::Env;
use crate::fail::{Fail, Res, ensure};
use crate::types::{EnvPtr, In, Out, PropertyItem, Status, Value, attr};

/// The object and the key of a property function, in this order of checks: `key` was tested for NULL by
/// the caller.
fn object_and_key<'s>(
    cx: &mut Cx<'s>,
    env: &Env,
    object: Value,
    key: Local<'s>,
) -> Res<(Local<'s, JsObject>, Local<'s, JsKey>)> {
    let o = env.object(cx, object)?;
    let k = cx.to_property_key(key)?;
    Ok((o, k))
}

/// `V8NameFromPropertyDescriptor` of node.
fn descriptor_key<'s>(cx: &mut Cx<'s>, env: &Env, p: &PropertyItem) -> Res<Local<'s, JsKey>> {
    let text = In::from_ptr(p.utf8name).cast();
    if !text.is_null() {
        return super::strings::c_key(cx, &text);
    }
    let name = env.value(cx, p.name)?;
    ensure(name.is_string() || name.is_symbol(), Status::NAME_EXPECTED)?;
    Ok(cx.to_property_key(name)?)
}

/// `napi_define_properties` for the object `o`: the properties of `list` that `take` names. Also the
/// static ones and the prototype of a class (`functions.rs`), where a method can want a brand.
pub(super) fn define<'s>(
    cx: &mut Cx<'s>,
    env: &'static Env,
    o: Local<'s, JsObject>,
    list: &[PropertyItem],
    take: impl Fn(&PropertyItem) -> bool,
    brand: ClassBrand,
) -> Res {
    for p in list.iter().filter(|p| take(p)) {
        let key = descriptor_key(cx, env, p)?;
        let mut status = Status::INVALID_ARG;
        let mut desc = PropertyDescriptor {
            enumerable: Some(p.has(attr::ENUMERABLE)),
            configurable: Some(p.has(attr::CONFIGURABLE)),
            ..PropertyDescriptor::default()
        };
        if p.getter.is_some() || p.setter.is_some() {
            // (V8 gives the functions of an accessor no name)
            let mut half = |callback| -> Res<Option<Local<'s>>> {
                let Some(c) = callback else { return Ok(None) };
                let f = new_function(cx, env, c, p.data, ClassBrand::None)?;
                Ok(Some(f.into()))
            };
            desc.get = half(p.getter)?;
            desc.set = half(p.setter)?;
        } else if let Some(method) = p.method {
            let f = new_function(cx, env, method, p.data, brand)?;
            if brand != ClassBrand::None {
                cx.set_function_name(f, key, None)?;
            }
            desc.value = Some(f.into());
            desc.writable = Some(p.has(attr::WRITABLE));
            status = Status::GENERIC_FAILURE;
        } else {
            desc.value = Some(env.value(cx, p.value)?);
            desc.writable = Some(p.has(attr::WRITABLE));
        }
        let done = cx.define_own_property(o, key, desc)?;
        ensure(done, status)?;
    }
    Ok(())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_global(env: EnvPtr, result: Out<Value>) -> Status {
    plain(env, |cx, env| {
        let g = cx.global();
        env.give(cx, result, g)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_object(env: EnvPtr, result: Out<Value>) -> Status {
    plain(env, |cx, env| {
        result.need()?;
        let o = cx.new_object();
        env.give(cx, result, o)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_object_with_properties(
    env: EnvPtr,
    prototype_or_null: Value,
    property_names: In<Value>,
    property_values: In<Value>,
    property_count: usize,
    result: Out<Value>,
) -> Status {
    plain(env, |cx, env| {
        result.need()?;
        let names = property_names.slice(property_count)?;
        let values = property_values.slice(property_count)?;
        let proto = match prototype_or_null.is_null() {
            true => Local::null(),
            false => env.value(cx, prototype_or_null)?,
        };
        ensure(
            proto.is_object() || proto.is_null(),
            Status::GENERIC_FAILURE,
        )?;
        for name in names {
            let n = env.value(cx, *name)?;
            ensure(n.is_string() || n.is_symbol(), Status::NAME_EXPECTED)?;
        }
        let o = cx.new_object_with_proto(proto);
        for (name, v) in names.iter().zip(values) {
            let n = env.value(cx, *name)?;
            let key = cx.to_property_key(n)?;
            let v = env.value(cx, *v)?;
            cx.create_data_property(o, key, v)?;
        }
        env.give(cx, result, o)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_array(env: EnvPtr, result: Out<Value>) -> Status {
    plain(env, |cx, env| {
        result.need()?;
        let a = cx.new_array();
        env.give(cx, result, a)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_array_with_length(
    env: EnvPtr,
    length: usize,
    result: Out<Value>,
) -> Status {
    plain(env, |cx, env| {
        result.need()?;
        // V8 takes the length as an int, and a negative one as 0.
        let n = u32::try_from(length as i32).unwrap_or(0);
        let a = cx.new_array_of_length(n);
        env.give(cx, result, a)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_array_length(
    env: EnvPtr,
    value: Value,
    result: Out<u32>,
) -> Status {
    js(env, |cx, env| {
        let v = env.value(cx, value)?;
        let place = result.need()?;
        let n = cx.array_length(v).ok_or(Status::ARRAY_EXPECTED)?;
        place.set(n as u32);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_prototype(
    env: EnvPtr,
    object: Value,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        result.need()?;
        let o = env.object(cx, object)?;
        // (V8's `GetPrototypeV2` runs no trap: the prototype of a proxy is null)
        let p = match cx.is_proxy(o) {
            true => Local::null(),
            false => cx.get_prototype_of(o)?,
        };
        env.give(cx, result, p)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_set_prototype(
    env: EnvPtr,
    object: Value,
    value: Value,
) -> Status {
    js(env, |cx, env| {
        let p = env.value(cx, value)?;
        let o = env.object(cx, object)?;
        ensure(p.is_object() || p.is_null(), Status::GENERIC_FAILURE)?;
        let done = cx.set_prototype_of(o, p)?;
        ensure(done, Status::GENERIC_FAILURE)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_set_property(
    env: EnvPtr,
    object: Value,
    key: Value,
    value: Value,
) -> Status {
    js(env, |cx, env| {
        let (key, value) = (env.value(cx, key)?, env.value(cx, value)?);
        let (o, k) = object_and_key(cx, env, object, key)?;
        // A set that the object refuses is no failure (V8: `kDontThrow`).
        cx.set(o, k, value, false)?;
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_has_property(
    env: EnvPtr,
    object: Value,
    key: Value,
    result: Out<bool>,
) -> Status {
    js(env, |cx, env| {
        let place = result.need()?;
        let key = env.value(cx, key)?;
        let (o, k) = object_and_key(cx, env, object, key)?;
        place.set(cx.has_property(o, k)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_property(
    env: EnvPtr,
    object: Value,
    key: Value,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        let key = env.value(cx, key)?;
        let place = result.need()?;
        let (o, k) = object_and_key(cx, env, object, key)?;
        let v = cx.get(o, k)?;
        place.set(env.handle(cx, v)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_delete_property(
    env: EnvPtr,
    object: Value,
    key: Value,
    result: Out<bool>,
) -> Status {
    js(env, |cx, env| {
        let key = env.value(cx, key)?;
        let (o, k) = object_and_key(cx, env, object, key)?;
        let done = cx.delete(o, k)?;
        result.give(done);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_has_own_property(
    env: EnvPtr,
    object: Value,
    key: Value,
    result: Out<bool>,
) -> Status {
    js(env, |cx, env| {
        let key = env.value(cx, key)?;
        let place = result.need()?;
        let o = env.object(cx, object)?;
        ensure(key.is_string() || key.is_symbol(), Status::NAME_EXPECTED)?;
        let k = cx.to_property_key(key)?;
        place.set(cx.has_own_property(o, k)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_set_named_property(
    env: EnvPtr,
    object: Value,
    utf8name: In<u8>,
    value: Value,
) -> Status {
    js(env, |cx, env| {
        let v = env.value(cx, value)?;
        let o = env.object(cx, object)?;
        let k = super::strings::c_key(cx, &utf8name)?;
        cx.set(o, k, v, false)?;
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_has_named_property(
    env: EnvPtr,
    object: Value,
    utf8name: In<u8>,
    result: Out<bool>,
) -> Status {
    js(env, |cx, env| {
        let place = result.need()?;
        let o = env.object(cx, object)?;
        let k = super::strings::c_key(cx, &utf8name)?;
        place.set(cx.has_property(o, k)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_named_property(
    env: EnvPtr,
    object: Value,
    utf8name: In<u8>,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        let place = result.need()?;
        let k = super::strings::c_key(cx, &utf8name)?;
        let o = env.object(cx, object)?;
        let v = cx.get(o, k)?;
        place.set(env.handle(cx, v)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_set_element(
    env: EnvPtr,
    object: Value,
    index: u32,
    value: Value,
) -> Status {
    js(env, |cx, env| {
        let v = env.value(cx, value)?;
        let o = env.object(cx, object)?;
        cx.set_index(o, u64::from(index), v, false)?;
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_has_element(
    env: EnvPtr,
    object: Value,
    index: u32,
    result: Out<bool>,
) -> Status {
    js(env, |cx, env| {
        let place = result.need()?;
        let o = env.object(cx, object)?;
        place.set(cx.has_index(o, u64::from(index))?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_element(
    env: EnvPtr,
    object: Value,
    index: u32,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        let place = result.need()?;
        let o = env.object(cx, object)?;
        let v = cx.get_index(o, u64::from(index))?;
        place.set(env.handle(cx, v)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_delete_element(
    env: EnvPtr,
    object: Value,
    index: u32,
    result: Out<bool>,
) -> Status {
    js(env, |cx, env| {
        let o = env.object(cx, object)?;
        let done = cx.delete_index(o, u64::from(index), false)?;
        result.give(done);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_define_properties(
    env: EnvPtr,
    object: Value,
    property_count: usize,
    properties: In<PropertyItem>,
) -> Status {
    js(env, |cx, env| {
        let list = properties.slice(property_count)?;
        let o = env.object(cx, object)?;
        define(cx, env, o, list, |_| true, ClassBrand::None)
    })
}

/// SetIntegrityLevel (sec-setintegritylevel).
fn set_integrity(env: EnvPtr, object: Value, freeze: bool) -> Status {
    js(env, |cx, env| {
        let o = env.object(cx, object)?;
        let failed = Fail::Status(Status::GENERIC_FAILURE);
        if !cx.prevent_extensions(o)? {
            return Err(failed);
        }
        let keys = cx.own_property_keys(o)?;
        for i in 0..cx.array_length(keys).unwrap_or(0) {
            let k = cx.get_index(keys, i)?;
            let k = cx.to_property_key(k)?;
            let mut desc = PropertyDescriptor {
                configurable: Some(false),
                ..PropertyDescriptor::default()
            };
            if freeze {
                let Some(now) = cx.get_own_property(o, k)? else {
                    continue;
                };
                if !now.is_accessor() {
                    desc.writable = Some(false);
                }
            }
            if !cx.define_own_property(o, k, desc)? {
                let e = cx.throw_type_error("Cannot redefine property");
                return Err(e.into());
            }
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_object_freeze(env: EnvPtr, object: Value) -> Status {
    set_integrity(env, object, true)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_object_seal(env: EnvPtr, object: Value) -> Status {
    set_integrity(env, object, false)
}

/// `napi_key_filter` (bits) and the two enums beside it.
mod keys {
    pub const WRITABLE: i32 = 1;
    pub const ENUMERABLE: i32 = 1 << 1;
    pub const CONFIGURABLE: i32 = 1 << 2;
    pub const SKIP_STRINGS: i32 = 1 << 3;
    pub const SKIP_SYMBOLS: i32 = 1 << 4;

    pub const INCLUDE_PROTOTYPES: i32 = 0;
    pub const OWN_ONLY: i32 = 1;

    pub const KEEP_NUMBERS: i32 = 0;
    pub const NUMBERS_TO_STRINGS: i32 = 1;
}

/// `v8::Object::GetPropertyNames`: the keys of `o`, and of its prototypes when `mode` says so, each once.
/// A key of a nearer object hides the same key of a farther one, also when `filter` leaves the nearer one
/// out.
fn property_names<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    mode: i32,
    filter: i32,
    conversion: i32,
) -> Res<Local<'s>> {
    let out = cx.new_array();
    let mut count = 0u64;
    // The keys that are done with, as the names of an object: only with prototypes there can be two.
    let seen = cx.new_object_with_proto(Local::null());
    let needs = filter & (keys::WRITABLE | keys::ENUMERABLE | keys::CONFIGURABLE);
    let mut at = Some(o);
    // The proxies that the walk asked: one can make the chain a circle, so there is a limit (as in V8).
    let mut hops = 0;
    while let Some(o) = at {
        let own = cx.own_property_keys(o)?;
        for i in 0..cx.array_length(own).unwrap_or(0) {
            let k = cx.get_index(own, i)?;
            let skip = if k.is_symbol() {
                keys::SKIP_SYMBOLS
            } else {
                keys::SKIP_STRINGS
            };
            if filter & skip != 0 {
                continue;
            }
            let key = cx.to_property_key(k)?;
            if mode == keys::INCLUDE_PROTOTYPES {
                if cx.has_own_property(seen, key)? {
                    continue;
                }
                cx.create_data_property(seen, key, Local::null())?;
            }
            if needs != 0 {
                let Some(d) = cx.get_own_property(o, key)? else {
                    continue;
                };
                // An accessor has no `writable`: V8 takes it as writable.
                let has = |bit, v: Option<bool>| needs & bit == 0 || v != Some(false);
                if !(has(keys::WRITABLE, d.writable)
                    && has(keys::ENUMERABLE, d.enumerable)
                    && has(keys::CONFIGURABLE, d.configurable))
                {
                    continue;
                }
            }
            let name = match conversion {
                keys::KEEP_NUMBERS => index_number(cx, k)?,
                _ => k,
            };
            cx.create_data_property_index_or_throw(out, count, name)?;
            count += 1;
        }
        at = match mode {
            keys::INCLUDE_PROTOTYPES => cx.prototype_walk_step(o, &mut hops)?.as_object(),
            _ => None,
        };
    }
    Ok(out.into())
}

/// The key `k` as a number if it is an array index, else `k`.
fn index_number<'s>(cx: &mut Cx<'s>, k: Local<'s>) -> Res<Local<'s>> {
    let Some(s) = k.as_string() else { return Ok(k) };
    if cx.string_len(s) > 10 {
        return Ok(k);
    }
    let text = cx.to_rust_string(s)?;
    let index = text
        .parse::<u32>()
        .ok()
        .filter(|n| *n != u32::MAX && n.to_string() == text);
    Ok(index.map_or(k, |n| Local::number(f64::from(n))))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_property_names(
    env: EnvPtr,
    object: Value,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        result.need()?;
        let o = env.object(cx, object)?;
        let filter = keys::ENUMERABLE | keys::SKIP_SYMBOLS;
        let names = property_names(
            cx,
            o,
            keys::INCLUDE_PROTOTYPES,
            filter,
            keys::NUMBERS_TO_STRINGS,
        )?;
        env.give(cx, result, names)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_all_property_names(
    env: EnvPtr,
    object: Value,
    key_mode: i32,
    key_filter: i32,
    key_conversion: i32,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        result.need()?;
        let o = env.object(cx, object)?;
        ensure(
            matches!(key_mode, keys::INCLUDE_PROTOTYPES | keys::OWN_ONLY)
                && matches!(
                    key_conversion,
                    keys::KEEP_NUMBERS | keys::NUMBERS_TO_STRINGS
                ),
            Status::INVALID_ARG,
        )?;
        let names = property_names(cx, o, key_mode, key_filter, key_conversion)?;
        env.give(cx, result, names)
    })
}
