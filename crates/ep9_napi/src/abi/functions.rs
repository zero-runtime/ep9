//! Functions, classes, wraps, externals and type tags.

use ep9_vm::{Cx, JsFunction, JsObject, JsResult, Local, ObjectClass};

use crate::call::{ClassBrand, call_info, call_info_fast, js, new_function, plain, plain_st};
use crate::env::{self, Env, id_ptr};
use crate::fail::{Fail, Res, ensure};
use crate::refs::{self, Carried, Owner};
use crate::types::{
    CCallback, Data, EnvPtr, Finalize, Id, In, InfoPtr, Out, PropertyItem, Status, TypeTag, Value,
    attr,
};

/// How many arguments of a call go through an array on the native stack.
const FEW: usize = 8;

/// Runs `f` with the values of `list` as the arguments of a call. A handle that is none is an invalid
/// argument.
#[inline(always)]
fn call_with<'s>(
    cx: &mut Cx<'s>,
    env: &Env,
    list: &[Value],
    few: impl FnOnce(&mut Cx<'s>, &[Local<'s>]) -> JsResult<Local<'s>>,
    many: impl FnOnce(&mut Cx<'s>, ep9_vm::ArgsBuilder<'s>) -> JsResult<Local<'s>>,
) -> Res<JsResult<Local<'s>>> {
    match list {
        [] => return Ok(few(cx, &[])),
        [a0] => {
            let v0 = env.value(cx, *a0)?;
            return Ok(few(cx, &[v0]));
        }
        [a0, a1] => {
            let v0 = env.value(cx, *a0)?;
            let v1 = env.value(cx, *a1)?;
            return Ok(few(cx, &[v0, v1]));
        }
        _ if list.len() <= FEW => {
            let mut args = [Local::undefined(); FEW];
            for (a, v) in args.iter_mut().zip(list) {
                *a = env.value(cx, *v)?;
            }
            return Ok(few(cx, &args[..list.len()]));
        }
        _ => {}
    }
    call_with_many(cx, env, list, many)
}

#[cold]
#[inline(never)]
fn call_with_many<'s>(
    cx: &mut Cx<'s>,
    env: &Env,
    list: &[Value],
    many: impl FnOnce(&mut Cx<'s>, ep9_vm::ArgsBuilder<'s>) -> JsResult<Local<'s>>,
) -> Res<JsResult<Local<'s>>> {
    let mut args = cx.args_builder();
    for v in list {
        let v = env.value(cx, *v)?;
        args.push(cx, v)?;
    }
    Ok(many(cx, args))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_function(
    env: EnvPtr,
    utf8name: In<u8>,
    length: usize,
    cb: Option<CCallback>,
    data: Data,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        result.need()?;
        let cb = cb.ok_or(Fail::ARG)?;
        let f = new_function(cx, env, cb, data, ClassBrand::None)?;
        if !utf8name.is_null() {
            let name = super::strings::from_utf8(cx, utf8name.text(length)?)?;
            cx.set_function_name(f, name, None)?;
        }
        env.give(cx, result, f)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_define_class(
    env: EnvPtr,
    utf8name: In<u8>,
    length: usize,
    constructor: Option<CCallback>,
    data: Data,
    property_count: usize,
    properties: In<PropertyItem>,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        result.need()?;
        let constructor = constructor.ok_or(Fail::ARG)?;
        let list = properties.slice(property_count)?;
        if utf8name.is_null() {
            return Err(Fail::ARG);
        }
        let name = super::strings::from_utf8(cx, utf8name.text(length)?)?;
        let st = env.st();
        let is_static = |p: &PropertyItem| p.has(attr::STATIC);
        // Only a class with methods has something that tests its instances.
        let methods = list.iter().any(|p| !is_static(p) && p.method.is_some());
        let brand = methods.then(|| {
            let b = st.brands.get().wrapping_add(1);
            st.brands.set(b);
            b
        });
        let made = brand.map_or(ClassBrand::None, ClassBrand::Makes);
        let class = new_function(cx, env, constructor, data, made)?;
        cx.set_function_name(class, name, None)?;
        let proto = cx.get(class, "prototype")?;
        let proto = proto.as_object().ok_or(Fail::FULL)?;
        let wants = ClassBrand::Wants(brand.unwrap_or(0));
        super::objects::define(cx, env, proto, list, |p| !is_static(p), wants)?;
        super::objects::define(cx, env, class.into(), list, is_static, ClassBrand::None)?;
        env.give(cx, result, class)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_cb_info(
    env: EnvPtr,
    cbinfo: InfoPtr,
    argc: Out<usize>,
    argv: Out<Value>,
    this_arg: Out<Value>,
    data: Out<Data>,
) -> Status {
    if let Some((st, e, _)) = env::current_fast::<'static>(env)
        && let Some(info) = call_info_fast(st, cbinfo)
    {
        // Hoist all `CallInfo` fields into locals before writing through C out pointers so the
        // compiler knows stores to `argv`/`argc`/`this_arg`/`data` cannot alias `info`.
        let n = info.argc;
        let first = info.first;
        let this = info.this;
        let cb_data = info.data;
        if let Some(argv_place) = argv.get() {
            let Some(argc_place) = argc.get() else {
                return get_cb_info_slow(env, cbinfo, argc, argv, this_arg, data);
            };
            let room = argc_place.read();
            if room > 4 {
                return get_cb_info_slow(env, cbinfo, argc, argv, this_arg, data);
            }
            // Straight-line unrolled stores for `room <= 4` so LLVM never emits NEON/SSE vector
            // setup or spills callee-saved registers on the hot 1..4 argument path.
            let p = argv_place.as_ptr();
            let copy = room.min(n);
            // SAFETY: the contract of the C API: `argv` holds `room` (`<= 4`) writable slots.
            unsafe {
                if copy >= 1 {
                    p.write(first);
                    if copy >= 2 {
                        p.add(1).write(first.wrapping_byte_add(8));
                        if copy >= 3 {
                            p.add(2).write(first.wrapping_byte_add(16));
                            if copy == 4 {
                                p.add(3).write(first.wrapping_byte_add(24));
                            }
                        }
                    }
                }
                if copy < room {
                    // The fixed handle of `undefined`.
                    let undef = st.address(0);
                    if copy == 0 {
                        p.write(undef);
                    }
                    if copy <= 1 && room >= 2 {
                        p.add(1).write(undef);
                    }
                    if copy <= 2 && room >= 3 {
                        p.add(2).write(undef);
                    }
                    if room == 4 {
                        p.add(3).write(undef);
                    }
                }
            }
            argc_place.set(n);
        } else {
            argc.give(n);
        }
        this_arg.give(this);
        data.give(cb_data);
        e.last_error.set(Status::OK);
        return Status::OK;
    }
    get_cb_info_slow(env, cbinfo, argc, argv, this_arg, data)
}

#[cold]
#[inline(never)]
fn get_cb_info_slow(
    env: EnvPtr,
    cbinfo: InfoPtr,
    argc: Out<usize>,
    argv: Out<Value>,
    this_arg: Out<Value>,
    data: Out<Data>,
) -> Status {
    plain_st(env, |_, st, _| {
        let info = call_info(st, cbinfo)?;
        let n = info.argc;
        let first = info.first;
        let this = info.this;
        let cb_data = info.data;
        if let Some(argv) = argv.get() {
            let argc_place = argc.need()?;
            let room = argc_place.read();
            // SAFETY: the contract of the C API: `argv` holds `*argc` values.
            let out = unsafe { argv.slice(room) };
            let copy = room.min(n);
            for (i, a) in out[..copy].iter_mut().enumerate() {
                *a = first.wrapping_byte_add(8 * i);
            }
            if copy < room {
                // The fixed handle of `undefined`.
                out[copy..].fill(st.address(0));
            }
            argc_place.set(n);
        } else {
            argc.give(n);
        }
        this_arg.give(this);
        data.give(cb_data);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_new_target(
    env: EnvPtr,
    cbinfo: InfoPtr,
    result: Out<Value>,
) -> Status {
    plain_st(env, |_, st, _| {
        let info = call_info(st, cbinfo)?;
        result.need()?.set(info.new_target);
        Ok(())
    })
}

/// The call of `napi_call_function` and `napi_make_callback`.
#[inline(always)]
pub(super) fn call<'s>(
    cx: &mut Cx<'s>,
    env: &Env,
    f: Local<'s, JsFunction>,
    this: Local<'s>,
    list: &[Value],
) -> Res<Local<'s>> {
    let r = call_with(
        cx,
        env,
        list,
        |cx, args| cx.call(f, this, args),
        |cx, args| cx.call_built(f, this, args),
    )?;
    Ok(r?)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_call_function(
    env: EnvPtr,
    recv: Value,
    func: Value,
    argc: usize,
    argv: In<Value>,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        let this = env.value(cx, recv)?;
        let list = argv.slice(argc)?;
        let f = env.function(cx, func)?;
        let v = call(cx, env, f, this, list)?;
        if let Some(place) = result.get() {
            place.set(env.handle(cx, v)?);
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_new_instance(
    env: EnvPtr,
    constructor: Value,
    argc: usize,
    argv: In<Value>,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        env.value(cx, constructor)?;
        let list = argv.slice(argc)?;
        result.need()?;
        let f = env.function(cx, constructor)?;
        if !cx.is_constructor(f) {
            return Err(cx.throw_type_error("The value is not a constructor").into());
        }
        let o = call_with(
            cx,
            env,
            list,
            |cx, args| cx.construct(f, args, f).map(Into::into),
            |cx, args| cx.construct_built(f, args, f).map(Into::into),
        )??;
        env.give(cx, result, o)
    })
}

/// The reference of the wrap of `o`, if it has one.
fn wrap_of<'s>(cx: &Cx<'s>, env: &Env, o: Local<'s>) -> Res<Option<crate::slab::SlabId>> {
    let key = env.private(cx, env.st().names.wrap)?;
    Ok(cx.private_get(o, key).and_then(refs::from_token))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_wrap(
    env: EnvPtr,
    js_object: Value,
    native_object: Data,
    finalize_cb: Option<Finalize>,
    finalize_hint: Data,
    result: Out<Id>,
) -> Status {
    js(env, |cx, env| {
        let o = env.value(cx, js_object)?;
        ensure(o.is_object(), Status::INVALID_ARG)?;
        ensure(wrap_of(cx, env, o)?.is_none(), Status::INVALID_ARG)?;
        let owner = if result.is_null() {
            Owner::Runtime
        } else {
            ensure(finalize_cb.is_some(), Status::INVALID_ARG)?;
            Owner::Addon
        };
        let carried = Carried {
            owner,
            finalizer: finalize_cb,
            data: native_object,
            hint: finalize_hint,
            buffer: false,
        };
        let id = refs::add(cx, env, Some(o), 0, carried)?;
        let key = env.private(cx, env.st().names.wrap)?;
        let token = refs::token(id);
        // An object whose wrap was removed still has the field.
        if !cx.private_set(o, key, token) {
            cx.private_define(o, key, token);
        }
        result.give(id_ptr(id));
        Ok(())
    })
}

fn unwrap(env: EnvPtr, js_object: Value, result: Out<Data>, remove: bool) -> Status {
    js(env, |cx, env| {
        let o = env.value(cx, js_object)?;
        if !remove {
            result.need()?;
        }
        let id = wrap_of(cx, env, o)?.ok_or(Fail::ARG)?;
        let r = refs::find(env, id)?;
        result.give(r.data);
        if remove {
            let key = env.private(cx, env.st().names.wrap)?;
            cx.private_set(o, key, Local::undefined());
            refs::forget(cx, env, id, &r);
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_unwrap(env: EnvPtr, js_object: Value, result: Out<Data>) -> Status {
    unwrap(env, js_object, result, false)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_remove_wrap(
    env: EnvPtr,
    js_object: Value,
    result: Out<Data>,
) -> Status {
    unwrap(env, js_object, result, true)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_external(
    env: EnvPtr,
    data: Data,
    finalize_cb: Option<Finalize>,
    finalize_hint: Data,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        result.need()?;
        let o = cx.new_object_with_slots(Local::null(), ObjectClass::External, 1);
        // (in V8 nobody can add a property to an external or give it a prototype)
        cx.prevent_extensions(o)?;
        let carried = Carried {
            owner: Owner::Runtime,
            finalizer: finalize_cb,
            data,
            hint: finalize_hint,
            buffer: false,
        };
        let id = refs::add(cx, env, Some(o.into()), 0, carried)?;
        if let Some(s) = cx.slots(o, ObjectClass::External) {
            cx.put_slot(&s, 0, refs::token(id));
        }
        env.give(cx, result, o)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_external(
    env: EnvPtr,
    value: Value,
    result: Out<Data>,
) -> Status {
    plain(env, |cx, env| {
        let v = env.value(cx, value)?;
        let place = result.need()?;
        let slots = cx.slots(v, ObjectClass::External).ok_or(Fail::ARG)?;
        let id = refs::from_token(slots.get(0)).ok_or(Fail::ARG)?;
        place.set(refs::find(env, id)?.data);
        Ok(())
    })
}

/// The two words of a type tag as the number that the private field holds.
fn tag_number(t: TypeTag) -> i128 {
    (u128::from(t.upper) << 64 | u128::from(t.lower)).cast_signed()
}

/// CHECK_TO_OBJECT_WITH_PREAMBLE of node, which only these two functions have: for `undefined` and `null` the status is
/// that of the exception.
fn tag_owner<'s>(cx: &mut Cx<'s>, env: &Env, value: Value) -> Res<Local<'s, JsObject>> {
    env.object(cx, value).map_err(|e| match e {
        Fail::Threw(t, _) => t.into(),
        e => e,
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_type_tag_object(
    env: EnvPtr,
    value: Value,
    type_tag: In<TypeTag>,
) -> Status {
    js(env, |cx, env| {
        let o = tag_owner(cx, env, value)?;
        let tag = type_tag.one()?;
        let key = env.private(cx, env.st().names.tag)?;
        let n = cx.bigint_from_i128(tag_number(tag))?;
        ensure(cx.private_define(o, key, n), Status::INVALID_ARG)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_check_object_type_tag(
    env: EnvPtr,
    value: Value,
    type_tag: In<TypeTag>,
    result: Out<bool>,
) -> Status {
    js(env, |cx, env| {
        let o = tag_owner(cx, env, value)?;
        let tag = type_tag.one()?;
        let place = result.need()?;
        let key = env.private(cx, env.st().names.tag)?;
        let has = cx
            .private_get(o, key)
            .filter(|v| cx.is_bigint(*v))
            .and_then(|v| cx.bigint_to_i128(v));
        place.set(has == Some(tag_number(tag)));
        Ok(())
    })
}
