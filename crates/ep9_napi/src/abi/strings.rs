//! Texts and symbols, in and out.

use core::ffi::c_void;

use ep9_vm::{Cx, JsKey, JsStr, JsString, Local};

use crate::call::{js, plain};
use crate::env::Env;
use crate::fail::{Fail, Res};
use crate::refs::{self, Carried, Owner};
use crate::text::{is_ascii, utf8_len, write_utf8};
use crate::types::{Data, EnvPtr, Finalize, In, Out, Status, Value};

/// A string of the UTF-8 `bytes`; bad bytes become U+FFFD, one for each part that no character starts
/// with (the WHATWG decoder, as V8). `napi_generic_failure`: longer than a string can be.
#[inline]
pub(super) fn from_utf8<'s>(cx: &mut Cx<'s>, bytes: &[u8]) -> Res<Local<'s, JsString>> {
    // Pure ASCII is valid UTF-8 and identical in Latin-1: one scan + direct Latin-1 copy instead
    // of `str::from_utf8` + `str::is_ascii` + copy.
    let made = if is_ascii(bytes) {
        cx.new_string_latin1(bytes)
    } else {
        from_utf8_non_ascii(cx, bytes)
    };
    too_long(cx, made)
}

#[cold]
#[inline(never)]
fn from_utf8_non_ascii<'s>(cx: &mut Cx<'s>, bytes: &[u8]) -> ep9_vm::JsResult<Local<'s, JsString>> {
    match core::str::from_utf8(bytes) {
        Ok(s) => cx.new_string(s),
        Err(_) => cx.new_string(&String::from_utf8_lossy(bytes)),
    }
}

/// From here on the length of the text of a key is tested: far above the names of programs, far below the
/// longest string.
const LONG_KEY: usize = 1 << 20;

/// The property key of the C text `text`, which ends with a 0 and must not be NULL. `napi_generic_failure`:
/// longer than a string can be.
#[inline]
pub(super) fn c_key<'s>(cx: &mut Cx<'s>, text: &In<u8>) -> Res<Local<'s, JsKey>> {
    let (bytes, ascii) = text.c_bytes_ascii()?;
    if bytes.len() > LONG_KEY {
        return c_key_long(cx, bytes);
    }
    if ascii {
        // SAFETY: `c_bytes_ascii` verified every byte in `bytes` is `< 0x80` (valid UTF-8).
        return Ok(cx.key(unsafe { core::str::from_utf8_unchecked(bytes) }));
    }
    Ok(c_key_non_ascii(cx, bytes))
}

#[cold]
#[inline(never)]
fn c_key_long<'s>(cx: &mut Cx<'s>, bytes: &[u8]) -> Res<Local<'s, JsKey>> {
    // (`Cx::key` does not test the length.)
    let s = from_utf8(cx, bytes)?;
    Ok(cx.intern(s))
}

#[cold]
#[inline(never)]
fn c_key_non_ascii<'s>(cx: &mut Cx<'s>, bytes: &[u8]) -> Local<'s, JsKey> {
    match core::str::from_utf8(bytes) {
        Ok(s) => cx.key(s),
        Err(_) => cx.key(&String::from_utf8_lossy(bytes)),
    }
}

/// A string that ep9 refused for its length: V8 gives no string and throws nothing.
#[inline(always)]
fn too_long<'s>(
    cx: &mut Cx<'s>,
    made: ep9_vm::JsResult<Local<'s, JsString>>,
) -> Res<Local<'s, JsString>> {
    match made {
        Ok(s) => Ok(s),
        Err(t) => Err(too_long_slow(cx, t)),
    }
}

#[cold]
#[inline(never)]
fn too_long_slow(cx: &mut Cx<'_>, t: ep9_vm::Throw) -> Fail {
    let _ = cx.catch_exception(t);
    Fail::Status(Status::GENERIC_FAILURE)
}

fn from_latin1<'s>(cx: &mut Cx<'s>, bytes: &[u8]) -> Res<Local<'s, JsString>> {
    let made = cx.new_string_latin1(bytes);
    too_long(cx, made)
}

fn from_utf16<'s>(cx: &mut Cx<'s>, units: &[u16]) -> Res<Local<'s, JsString>> {
    let made = cx.new_string_utf16(units);
    too_long(cx, made)
}

/// `CHECK_NEW_STRING_ARGS` of node, then the string that `make` gives for the text.
#[inline(always)]
fn create<T: crate::types::Unit>(
    env: EnvPtr,
    text: In<T>,
    len: usize,
    result: Out<Value>,
    make: impl for<'s> FnOnce(&mut Cx<'s>, &[T]) -> Res<Local<'s, JsString>>,
) -> Status {
    plain(env, |cx, env| {
        let text = text.text(len)?;
        let place = result.need()?;
        let s = make(cx, text)?;
        place.set(env.handle(cx, s)?);
        Ok(())
    })
}

/// [`create`] for a property key: the string is interned, so it needs no lookup later.
fn create_key<T: crate::types::Unit>(
    env: EnvPtr,
    text: In<T>,
    len: usize,
    result: Out<Value>,
    make: impl for<'s> FnOnce(&mut Cx<'s>, &[T]) -> Res<Local<'s, JsString>>,
) -> Status {
    create(env, text, len, result, |cx, t| {
        let s = make(cx, t)?;
        let key = cx.intern(s);
        // A key that a string gave is a string.
        key.value().as_string().ok_or(Fail::FULL)
    })
}

/// A string of `text` that the addon gave away. ep9 has no strings on memory of another owner: it copies the
/// text, and the finalizer gives the memory back in the next round of the loop. `*copied` is false, as in
/// node: true would say that the finalizer has run.
#[allow(clippy::too_many_arguments)] // The arguments of the C function, and `make`.
fn create_external<T: crate::types::Unit>(
    env: EnvPtr,
    text: In<T>,
    len: usize,
    finalizer: Option<Finalize>,
    hint: Data,
    result: Out<Value>,
    copied: Out<bool>,
    make: impl for<'s> FnOnce(&mut Cx<'s>, &[T]) -> Res<Local<'s, JsString>>,
) -> Status {
    let memory: Data = text.as_data();
    plain(env, |cx, env| {
        let text = text.text(len)?;
        result.need()?;
        let s = make(cx, text)?;
        env.give(cx, result, s)?;
        copied.give(false);
        if finalizer.is_some() {
            let carried = Carried {
                owner: Owner::Runtime,
                finalizer,
                data: memory,
                hint,
                buffer: false,
            };
            let id = refs::add(cx, env, None, 0, carried)?;
            refs::post(env.st(), id);
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_string_latin1(
    env: EnvPtr,
    str: In<u8>,
    length: usize,
    result: Out<Value>,
) -> Status {
    create(env, str, length, result, from_latin1)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_string_utf8(
    env: EnvPtr,
    str: In<u8>,
    length: usize,
    result: Out<Value>,
) -> Status {
    create(env, str, length, result, from_utf8)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_string_utf16(
    env: EnvPtr,
    str: In<u16>,
    length: usize,
    result: Out<Value>,
) -> Status {
    create(env, str, length, result, from_utf16)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_property_key_latin1(
    env: EnvPtr,
    str: In<u8>,
    length: usize,
    result: Out<Value>,
) -> Status {
    create_key(env, str, length, result, from_latin1)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_property_key_utf8(
    env: EnvPtr,
    str: In<u8>,
    length: usize,
    result: Out<Value>,
) -> Status {
    create_key(env, str, length, result, from_utf8)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_property_key_utf16(
    env: EnvPtr,
    str: In<u16>,
    length: usize,
    result: Out<Value>,
) -> Status {
    create_key(env, str, length, result, from_utf16)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_external_string_latin1(
    env: EnvPtr,
    str: In<u8>,
    length: usize,
    finalize_callback: Option<Finalize>,
    finalize_hint: *mut c_void,
    result: Out<Value>,
    copied: Out<bool>,
) -> Status {
    let (f, hint) = (finalize_callback, finalize_hint);
    create_external(env, str, length, f, hint, result, copied, from_latin1)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_external_string_utf16(
    env: EnvPtr,
    str: In<u16>,
    length: usize,
    finalize_callback: Option<Finalize>,
    finalize_hint: *mut c_void,
    result: Out<Value>,
    copied: Out<bool>,
) -> Status {
    let (f, hint) = (finalize_callback, finalize_hint);
    create_external(env, str, length, f, hint, result, copied, from_utf16)
}

/// The 3 functions that read a text. A NULL buffer asks for the length. Else `size` counts the buffer
/// with the 0 at its end: `fill` writes what fits below it and says how much that was.
#[inline(always)]
fn read<T: crate::types::Unit>(
    env: EnvPtr,
    value: Value,
    buf: Out<T>,
    size: usize,
    result: Out<usize>,
    length: impl FnOnce(JsStr<'_>) -> usize,
    fill: impl FnOnce(JsStr<'_>, &mut [T]) -> usize,
) -> Status {
    plain(env, |cx, env| {
        let s = env.value(cx, value)?;
        let s = s.as_string().ok_or(Status::STRING_EXPECTED)?;
        let Some(place) = buf.get() else {
            let out = result.need()?;
            // GC point (a rope); a string that is too long is none.
            let s = cx.flatten(s)?;
            out.set(length(cx.string_units(s)));
            return Ok(());
        };
        if size == 0 {
            result.give(0);
            return Ok(());
        }
        let s = cx.flatten(s)?;
        let text = cx.string_units(s);
        // A unit of the text gives at most 3 bytes of UTF-8, so the slice never needs to be longer: a
        // caller that says a larger size than it has is safe while its text fits, as in node.
        let room = (size - 1).min(3 * text.len());
        // SAFETY: the contract of the C API: `buf` holds `size` units, and `room` is below it.
        let out = unsafe { place.slice(room + 1) };
        let n = fill(text, &mut out[..room]);
        out[n] = T::END;
        result.give(n);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_string_latin1(
    env: EnvPtr,
    value: Value,
    buf: Out<u8>,
    bufsize: usize,
    result: Out<usize>,
) -> Status {
    read(
        env,
        value,
        buf,
        bufsize,
        result,
        |s| s.len(),
        |s, out| {
            let n = s.len().min(out.len());
            match s {
                JsStr::Latin1(b) => out[..n].copy_from_slice(&b[..n]),
                // V8 keeps the low byte of each unit.
                JsStr::Utf16(u) => {
                    for (o, u) in out.iter_mut().zip(u) {
                        *o = *u as u8;
                    }
                }
            }
            n
        },
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_string_utf8(
    env: EnvPtr,
    value: Value,
    buf: Out<u8>,
    bufsize: usize,
    result: Out<usize>,
) -> Status {
    read(env, value, buf, bufsize, result, utf8_len, write_utf8)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_string_utf16(
    env: EnvPtr,
    value: Value,
    buf: Out<u16>,
    bufsize: usize,
    result: Out<usize>,
) -> Status {
    read(
        env,
        value,
        buf,
        bufsize,
        result,
        |s| s.len(),
        |s, out| {
            let n = s.len().min(out.len());
            match s {
                JsStr::Latin1(b) => {
                    for (o, b) in out.iter_mut().zip(b) {
                        *o = u16::from(*b);
                    }
                }
                JsStr::Utf16(u) => out[..n].copy_from_slice(&u[..n]),
            }
            n
        },
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_symbol(
    env: EnvPtr,
    description: Value,
    result: Out<Value>,
) -> Status {
    plain(env, |cx, env| {
        result.need()?;
        let text = match description.is_null() {
            true => Local::undefined(),
            false => {
                let d = env.value(cx, description)?;
                d.as_string().ok_or(Status::STRING_EXPECTED)?.into()
            }
        };
        let s = cx.new_symbol(text)?;
        env.give(cx, result, s)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_symbol_for(
    env: EnvPtr,
    utf8description: In<u8>,
    length: usize,
    result: Out<Value>,
) -> Status {
    plain(env, |cx, env| {
        result.need()?;
        let text = from_utf8(cx, utf8description.text(length)?)?;
        let s = cx.symbol_for(text)?;
        env.give(cx, result, s)
    })
}

/// `napi_run_script`: a script in the global scope, as `vm.runInThisContext` without a file name.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_run_script(env: EnvPtr, script: Value, result: Out<Value>) -> Status {
    js(env, |cx, env: &Env| {
        let s = env.value(cx, script)?;
        result.need()?;
        let s = s.as_string().ok_or(Status::STRING_EXPECTED)?;
        let failure = Fail::threw(Status::GENERIC_FAILURE);
        let text = cx.to_rust_string(s).map_err(&failure)?;
        let v = cx.evaluate_script(&text, "<anonymous>").map_err(&failure)?;
        env.give(cx, result, v)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_get_module_file_name(
    env: EnvPtr,
    result: Out<*const core::ffi::c_char>,
) -> Status {
    crate::call::basic(env, |env| {
        result.need()?.set(env.file.as_ptr());
        Ok(())
    })
}
