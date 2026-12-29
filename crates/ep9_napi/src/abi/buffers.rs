//! ArrayBuffers, typed arrays, DataViews and node's Buffers.
//!
//! An addon gets the address of the bytes (`Cx::buffer_data`). It is good while the addon keeps the buffer
//! alive and nobody detaches it, as in node. In a buffer on bytes of the addon ([`external`]) JS reads and
//! writes them in place.

use ep9_vm::{Cx, IntrinsicId, JsObject, Local, ObjectClass};

use crate::call::{js, plain};
use crate::env::{Env, without_cx};
use crate::fail::{Fail, Res, ensure};
use crate::refs::{self, Carried, Owner};
use crate::threads::Sent;
use crate::types::{Data, EnvPtr, Finalize, In, LastFinalize, Out, Status, Value};

/// The types of `napi_typedarray_type`, in their order.
struct Type {
    /// The row of the VM's list (`ep9_vm`, `abi/typed.rs`).
    element: u8,
    size: usize,
    name: &'static str,
    proto: IntrinsicId,
}

const fn ty(element: u8, size: usize, name: &'static str, proto: IntrinsicId) -> Type {
    Type {
        element,
        size,
        name,
        proto,
    }
}

static TYPES: [Type; 12] = [
    ty(0, 1, "Int8Array", IntrinsicId::Int8ArrayPrototype),
    ty(1, 1, "Uint8Array", IntrinsicId::Uint8ArrayPrototype),
    ty(
        2,
        1,
        "Uint8ClampedArray",
        IntrinsicId::Uint8ClampedArrayPrototype,
    ),
    ty(3, 2, "Int16Array", IntrinsicId::Int16ArrayPrototype),
    ty(4, 2, "Uint16Array", IntrinsicId::Uint16ArrayPrototype),
    ty(5, 4, "Int32Array", IntrinsicId::Int32ArrayPrototype),
    ty(6, 4, "Uint32Array", IntrinsicId::Uint32ArrayPrototype),
    ty(10, 4, "Float32Array", IntrinsicId::Float32ArrayPrototype),
    ty(11, 8, "Float64Array", IntrinsicId::Float64ArrayPrototype),
    ty(7, 8, "BigInt64Array", IntrinsicId::BigInt64ArrayPrototype),
    ty(8, 8, "BigUint64Array", IntrinsicId::BigUint64ArrayPrototype),
    ty(9, 2, "Float16Array", IntrinsicId::Float16ArrayPrototype),
];

/// `Buffer.constants.MAX_LENGTH`.
const MAX_LENGTH: usize = (1 << 53) - 1;

fn is(
    env: EnvPtr,
    value: Value,
    result: Out<bool>,
    f: impl for<'s> FnOnce(&Cx<'s>, Local<'s>) -> bool,
) -> Status {
    plain(env, |cx, env| {
        let v = env.value(cx, value)?;
        result.need()?.set(f(cx, v));
        Ok(())
    })
}

/// The address and the count of the bytes of `v`, which is a buffer or a view.
#[inline(always)]
fn bytes<'s>(cx: &Cx<'s>, v: impl Into<Local<'s>>) -> Res<(Data, usize)> {
    let (data, count) = cx.buffer_data(v).ok_or(Fail::ARG)?;
    Ok((data.cast(), count))
}

fn coded_range(cx: &mut Cx<'_>, code: &str, text: &str, status: Status) -> Fail {
    match super::errors::coded_range_error(cx, code, text) {
        Ok(e) => Fail::Threw(cx.throw(e), status),
        Err(f) => f,
    }
}

// ---- ArrayBuffer, SharedArrayBuffer -------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_arraybuffer(
    env: EnvPtr,
    value: Value,
    result: Out<bool>,
) -> Status {
    is(env, value, result, |cx, v| cx.is_array_buffer(v))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_is_sharedarraybuffer(
    env: EnvPtr,
    value: Value,
    result: Out<bool>,
) -> Status {
    is(env, value, result, |cx, v| cx.is_shared_array_buffer(v))
}

fn new_array_buffer<'s>(cx: &mut Cx<'s>, length: usize) -> Res<Local<'s, JsObject>> {
    let proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    Ok(cx.allocate_array_buffer(proto, length as u64, None)?)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_arraybuffer(
    env: EnvPtr,
    byte_length: usize,
    data: Out<Data>,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        result.need()?;
        let b = new_array_buffer(cx, byte_length)?;
        data.give(bytes(cx, b)?.0);
        env.give(cx, result, b)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_sharedarraybuffer(
    env: EnvPtr,
    byte_length: usize,
    data: Out<Data>,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        result.need()?;
        let proto = cx.intrinsic(IntrinsicId::SharedArrayBufferPrototype);
        let b = cx.allocate_shared_array_buffer(proto, byte_length as u64, None)?;
        data.give(bytes(cx, b)?.0);
        env.give(cx, result, b)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_arraybuffer_info(
    env: EnvPtr,
    arraybuffer: Value,
    data: Out<Data>,
    byte_length: Out<usize>,
) -> Status {
    plain(env, |cx, env| {
        let v = env.value(cx, arraybuffer)?;
        let (at, count) = bytes(cx, v)?;
        // `buffer_data` already verified engine-object ownership; reject views (TypedArray/DataView).
        let buffer = matches!(
            cx.object_class(v),
            Some(ObjectClass::ArrayBuffer | ObjectClass::SharedArrayBuffer)
        );
        ensure(buffer, Status::INVALID_ARG)?;
        data.give(at);
        byte_length.give(count);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_detach_arraybuffer(env: EnvPtr, arraybuffer: Value) -> Status {
    plain(env, |cx, env| {
        let v = env.value(cx, arraybuffer)?;
        ensure(cx.is_array_buffer(v), Status::ARRAYBUFFER_EXPECTED)?;
        // (the key of `Cx::make_undetachable`: node's mark stops a transfer, not this function)
        let key = match cx.is_undetachable(v) {
            true => Local::int32(1),
            false => Local::undefined(),
        };
        cx.detach_array_buffer(v, key)
            .map_err(Fail::threw(Status::DETACHABLE_ARRAYBUFFER_EXPECTED))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_detached_arraybuffer(
    env: EnvPtr,
    arraybuffer: Value,
    result: Out<bool>,
) -> Status {
    is(env, arraybuffer, result, |cx, v| {
        cx.is_array_buffer(v) && cx.is_detached_buffer(v)
    })
}

// ---- views --------------------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_typedarray(
    env: EnvPtr,
    value: Value,
    result: Out<bool>,
) -> Status {
    is(env, value, result, |cx, v| {
        cx.typed_array_element(v).is_some()
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_dataview(env: EnvPtr, value: Value, result: Out<bool>) -> Status {
    is(env, value, result, |cx, v| cx.is_data_view(v))
}

/// Do `length` elements of `size` bytes from `offset` lie in `room` bytes?
fn fits(offset: usize, length: usize, size: usize, room: usize) -> bool {
    length
        .checked_mul(size)
        .and_then(|n| n.checked_add(offset))
        .is_some_and(|end| end <= room)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_typedarray(
    env: EnvPtr,
    r#type: i32,
    length: usize,
    arraybuffer: Value,
    byte_offset: usize,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        let b = env.value(cx, arraybuffer)?;
        result.need()?;
        let buffer = cx.is_array_buffer(b) || cx.is_shared_array_buffer(b);
        ensure(buffer, Status::INVALID_ARG)?;
        let t = usize::try_from(r#type).ok().and_then(|i| TYPES.get(i));
        let t = t.ok_or(Fail::ARG)?;
        if !byte_offset.is_multiple_of(t.size) {
            let (name, size) = (t.name, t.size);
            let text = format!("start offset of {name} should be a multiple of {size}");
            let code = "ERR_NAPI_INVALID_TYPEDARRAY_ALIGNMENT";
            return Err(coded_range(cx, code, &text, Status::GENERIC_FAILURE));
        }
        if !fits(byte_offset, length, t.size, bytes(cx, b)?.1) {
            let code = "ERR_NAPI_INVALID_TYPEDARRAY_LENGTH";
            let text = "Invalid typed array length";
            return Err(coded_range(cx, code, text, Status::GENERIC_FAILURE));
        }
        let proto = cx.intrinsic(t.proto);
        let (offset, length) = (byte_offset as u64, Some(length as u64));
        let v = cx.new_typed_array(proto, t.element, b, offset, length)?;
        env.give(cx, result, v)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_typedarray_info(
    env: EnvPtr,
    typedarray: Value,
    r#type: Out<i32>,
    length: Out<usize>,
    data: Out<Data>,
    arraybuffer: Out<Value>,
    byte_offset: Out<usize>,
) -> Status {
    plain(env, |cx, env| {
        let v = env.value(cx, typedarray)?;
        let element = cx.typed_array_element(v).ok_or(Fail::ARG)?;
        let i = TYPES.iter().position(|t| t.element == element);
        let i = i.ok_or(Fail::ARG)?;
        r#type.give(i32::try_from(i).unwrap_or(0));
        let count = cx.typed_array_length(v)?;
        length.give(count.unwrap_or(0) as usize);
        data.give(bytes(cx, v)?.0);
        if !arraybuffer.is_null() {
            let b = cx.typed_array_buffer(v)?;
            env.give(cx, arraybuffer, b)?;
        }
        let offset = match count {
            Some(_) => cx.typed_array_byte_offset(v)? as usize,
            None => 0,
        };
        byte_offset.give(offset);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_dataview(
    env: EnvPtr,
    byte_length: usize,
    arraybuffer: Value,
    byte_offset: usize,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        let b = env.value(cx, arraybuffer)?;
        result.need()?;
        let buffer = cx.is_array_buffer(b) || cx.is_shared_array_buffer(b);
        ensure(buffer, Status::INVALID_ARG)?;
        if !fits(byte_offset, byte_length, 1, bytes(cx, b)?.1) {
            let text = "byte_offset + byte_length should be less than or equal to the size in bytes of \
                        the array passed in";
            let code = "ERR_NAPI_INVALID_DATAVIEW_ARGS";
            return Err(coded_range(cx, code, text, Status::PENDING_EXCEPTION));
        }
        let proto = cx.intrinsic(IntrinsicId::DataViewPrototype);
        let (offset, length) = (byte_offset as u64, Some(byte_length as u64));
        let v = cx.new_data_view(proto, b, offset, length)?;
        env.give(cx, result, v)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_dataview_info(
    env: EnvPtr,
    dataview: Value,
    byte_length: Out<usize>,
    data: Out<Data>,
    arraybuffer: Out<Value>,
    byte_offset: Out<usize>,
) -> Status {
    plain(env, |cx, env| {
        let v = env.value(cx, dataview)?;
        let (at, count) = bytes(cx, v)?;
        // `buffer_data` already verified engine-object ownership; require DataView.
        ensure(
            cx.object_class(v) == Some(ObjectClass::DataView),
            Status::INVALID_ARG,
        )?;
        byte_length.give(count);
        data.give(at);
        if !arraybuffer.is_null() {
            let b = cx.data_view_buffer(v)?;
            env.give(cx, arraybuffer, b)?;
        }
        byte_offset.give(cx.data_view_byte_offset(v)?.unwrap_or(0) as usize);
        Ok(())
    })
}

// ---- Buffer -------------------------------------------------------------------------------------

/// A new Buffer with its own `length` bytes: those of `from`, or all 0.
fn new_buffer<'s>(
    cx: &mut Cx<'s>,
    env: &Env,
    length: usize,
    from: Option<In<u8>>,
) -> Res<Local<'s>> {
    if length > MAX_LENGTH {
        let text = format!("Cannot create a Buffer larger than 0x{MAX_LENGTH:x} bytes");
        let e = super::errors::coded_error(cx, "ERR_BUFFER_TOO_LARGE", &text)?;
        return Err(Fail::Threw(cx.throw(e), Status::GENERIC_FAILURE));
    }
    let b = match from {
        Some(from) => {
            let proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
            cx.new_array_buffer_with(proto, from.slice(length)?)?
        }
        None => new_array_buffer(cx, length)?,
    };
    Ok(env.st().host.new_buffer(cx, b, 0, length)?)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_buffer(
    env: EnvPtr,
    length: usize,
    data: Out<Data>,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        result.need()?;
        let b = new_buffer(cx, env, length, None)?;
        data.give(bytes(cx, b)?.0);
        env.give(cx, result, b)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_buffer_copy(
    env: EnvPtr,
    length: usize,
    data: In<u8>,
    result_data: Out<Data>,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        result.need()?;
        let b = new_buffer(cx, env, length, Some(data))?;
        result_data.give(bytes(cx, b)?.0);
        env.give(cx, result, b)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_buffer_from_arraybuffer(
    env: EnvPtr,
    arraybuffer: Value,
    byte_offset: usize,
    byte_length: usize,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        let v = env.value(cx, arraybuffer)?;
        result.need()?;
        let b = v.as_object().filter(|b| cx.is_array_buffer(*b));
        let b = b.ok_or(Fail::Silent(Status::INVALID_ARG))?;
        if !fits(byte_offset, byte_length, 1, bytes(cx, b)?.1) {
            let text = "The byte offset + length is out of range";
            // (node answers `napi_ok` here, with the exception pending)
            return Err(coded_range(cx, "ERR_OUT_OF_RANGE", text, Status::OK));
        }
        let v = env.st().host.new_buffer(cx, b, byte_offset, byte_length)?;
        env.give(cx, result, v)
    })
}

/// node: any typed array and any DataView is a Buffer here (`node::Buffer::HasInstance`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_buffer(env: EnvPtr, value: Value, result: Out<bool>) -> Status {
    is(env, value, result, |cx, v| {
        cx.typed_array_element(v).is_some() || cx.is_data_view(v)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_buffer_info(
    env: EnvPtr,
    value: Value,
    data: Out<Data>,
    length: Out<usize>,
) -> Status {
    plain(env, |cx, env| {
        let v = env.value(cx, value)?;
        let (at, count) = bytes(cx, v)?;
        // `buffer_data` accepts TypedArray, DataView, ArrayBuffer, and SharedArrayBuffer; reject
        // raw ArrayBuffer/SharedArrayBuffer without re-checking TypedArray/DataView ownership.
        if matches!(
            cx.object_class(v),
            Some(ObjectClass::ArrayBuffer | ObjectClass::SharedArrayBuffer)
        ) {
            return Err(Fail::ARG);
        }
        data.give(at);
        length.give(count);
        Ok(())
    })
}

// ---- memory of the addon ------------------------------------------------------------------------

/// A new ArrayBuffer on `length` bytes of the addon at `data`. The finalizer runs in a turn of its own after the
/// buffer is dead, or at the end of the env. As in node, nobody can transfer the buffer away, and a NULL
/// `data` gives a detached one.
fn external<'s>(
    cx: &mut Cx<'s>,
    env: &'static Env,
    data: Data,
    length: usize,
    finalizer: Option<Finalize>,
    hint: Data,
) -> Res<Local<'s, JsObject>> {
    let carried = |buffer| Carried {
        owner: Owner::Runtime,
        finalizer,
        data,
        hint,
        buffer,
    };
    let proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    // SAFETY: the C API gives the bytes to ep9 until the finalizer runs; with no finalizer they stay for ever.
    let made = unsafe { cx.new_array_buffer_on(proto, data.cast(), length) };
    let bytes = made.is_ok() && !data.is_null();
    if finalizer.is_some() {
        let v = made.as_ref().ok().filter(|_| bytes).map(|b| (*b).into());
        let id = refs::add(cx, env, v, 0, carried(true))?;
        if !bytes {
            // There is nothing to wait for.
            refs::post(env.st(), id);
        }
    }
    let b = made?;
    match bytes {
        true => cx.make_undetachable(b)?,
        false => cx.detach_array_buffer(b, Local::undefined())?,
    }
    Ok(b)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_external_buffer(
    env: EnvPtr,
    length: usize,
    data: Data,
    finalize_cb: Option<Finalize>,
    finalize_hint: Data,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        result.need()?;
        let b = external(cx, env, data, length, finalize_cb, finalize_hint)?;
        let length = if data.is_null() { 0 } else { length };
        let v = env.st().host.new_buffer(cx, b, 0, length)?;
        env.give(cx, result, v)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_external_arraybuffer(
    env: EnvPtr,
    external_data: Data,
    byte_length: usize,
    finalize_cb: Option<Finalize>,
    finalize_hint: Data,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        result.need()?;
        let b = external(
            cx,
            env,
            external_data,
            byte_length,
            finalize_cb,
            finalize_hint,
        )?;
        env.give(cx, result, b)
    })
}

/// The finalizer gets no env: it runs on the thread that uses the bytes last, and it may use no function of
/// Node-API that needs JS.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_external_sharedarraybuffer(
    env: EnvPtr,
    external_data: Data,
    byte_length: usize,
    finalize_cb: Option<LastFinalize>,
    finalize_hint: Data,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        result.need()?;
        let sent = (Sent(external_data), Sent(finalize_hint));
        let end = move || {
            let (data, hint) = (sent.0.get(), sent.1.get());
            if let Some(f) = finalize_cb {
                // SAFETY: the function pointer that the addon gave for these two, once.
                without_cx(|| unsafe { f(data, hint) });
            }
        };
        let proto = cx.intrinsic(IntrinsicId::SharedArrayBufferPrototype);
        if external_data.is_null() || byte_length == 0 {
            let b = cx.allocate_shared_array_buffer(proto, 0, None)?;
            end();
            return env.give(cx, result, b);
        }
        // SAFETY: as in `external`, and the C API says so for every thread.
        let b = unsafe {
            cx.new_shared_array_buffer_on(proto, external_data.cast(), byte_length, Box::new(end))
        }?;
        env.give(cx, result, b)
    })
}
