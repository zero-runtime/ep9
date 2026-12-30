//! Promises.

use ep9_vm::{IntrinsicId, Local};

use crate::call::{js, plain};
use crate::env::{id_ptr, need_id};
use crate::fail::{Fail, Res};
use crate::types::{EnvPtr, Id, Out, Status, Value};

/// The deferred is the record `{ promise, resolve, reject }` of `Promise.withResolvers`, which no JS sees.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_promise(
    env: EnvPtr,
    deferred: Out<Id>,
    promise: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        let place = deferred.need()?;
        promise.need()?;
        let class = cx.intrinsic(IntrinsicId::Promise);
        let record = cx.promise_with_resolvers(class)?;
        let p = cx.get(record, "promise")?;
        let root = cx.new_global(record);
        let id = env.st().deferred.borrow_mut().insert(root);
        let Some(id) = id else {
            cx.drop_global(root);
            return Err(Fail::FULL);
        };
        env.give(cx, promise, p)?;
        place.set(id_ptr(id));
        Ok(())
    })
}

fn conclude(env: EnvPtr, deferred: Id, value: Value, how: &'static str) -> Status {
    js(env, |cx, env| -> Res {
        let v = env.value(cx, value)?;
        let id = need_id(deferred)?;
        // It ends with the first answer, also with one that throws.
        let root = env.st().deferred.borrow_mut().remove(id);
        let root = root.ok_or(Fail::ARG)?;
        let record = cx.global_value(root).ok_or(Fail::ARG)?;
        cx.drop_global(root);
        let f = cx.get_v(record, how)?;
        cx.call(f, Local::undefined(), &[v])?;
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_resolve_deferred(
    env: EnvPtr,
    deferred: Id,
    resolution: Value,
) -> Status {
    conclude(env, deferred, resolution, "resolve")
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_reject_deferred(
    env: EnvPtr,
    deferred: Id,
    rejection: Value,
) -> Status {
    conclude(env, deferred, rejection, "reject")
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_promise(
    env: EnvPtr,
    value: Value,
    is_promise: Out<bool>,
) -> Status {
    plain(env, |cx, env| {
        let v = env.value(cx, value)?;
        is_promise.need()?.set(cx.is_promise(v));
        Ok(())
    })
}
