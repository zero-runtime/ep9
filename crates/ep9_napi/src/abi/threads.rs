//! Thread-safe functions, async work, async contexts and callback scopes.

use ep9_vm::{Cx, Local};

use crate::call::{basic, basic_cx, js, plain};
use crate::env::{Env, id_ptr, need_id};
use crate::fail::{Fail, Res, ensure};
use crate::seam::Resource;
use crate::threads::{self, NewThreadFn};
use crate::types::{CallJs, Complete, Data, EnvPtr, Execute, Finalize, Id, In, Out, Status, Value};

/// The checks of the resource and its name, and what the runtime makes of them. An object that the addon gives to
/// `napi_async_init` (`weak`) is its own to keep alive.
fn resource(
    cx: &mut Cx<'_>,
    env: &Env,
    resource: Value,
    name: Value,
    weak: bool,
) -> Res<Option<Resource>> {
    let object = match resource.is_null() {
        true => None,
        false => Some(env.object(cx, resource)?),
    };
    let name = env.value(cx, name)?;
    let name = cx
        .to_string(name)
        .map_err(Fail::threw(Status::STRING_EXPECTED))?;
    let weak = weak && object.is_some();
    Ok(env.st().host.new_resource(cx, name, object, weak)?)
}

// ---- thread-safe functions ----------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_threadsafe_function(
    env: EnvPtr,
    func: Value,
    async_resource: Value,
    async_resource_name: Value,
    max_queue_size: usize,
    initial_thread_count: usize,
    thread_finalize_data: Data,
    thread_finalize_cb: Option<Finalize>,
    context: Data,
    call_js_cb: Option<CallJs>,
    result: Out<Id>,
) -> Status {
    plain(env, |cx, env| {
        env.value(cx, async_resource_name)?;
        ensure(initial_thread_count > 0, Status::INVALID_ARG)?;
        let place = result.need()?;
        let func = if func.is_null() {
            ensure(call_js_cb.is_some(), Status::INVALID_ARG)?;
            None
        } else {
            Some(env.function(cx, func)?.into())
        };
        let resource = resource(cx, env, async_resource, async_resource_name, false)?;
        let new = NewThreadFn {
            func,
            resource,
            room: max_queue_size,
            threads: initial_thread_count,
            finalizer: thread_finalize_cb,
            finalize_data: thread_finalize_data,
            context,
            call: call_js_cb,
        };
        place.set(id_ptr(threads::new_function(cx, env, new)?));
        Ok(())
    })
}

fn status(r: Result<(), Status>) -> Status {
    r.err().unwrap_or(Status::OK)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_threadsafe_function_context(
    func: Id,
    result: Out<Data>,
) -> Status {
    status(threads::context(func).map(|c| result.give(c)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_call_threadsafe_function(
    func: Id,
    data: Data,
    is_blocking: i32,
) -> Status {
    status(threads::push(func, data, is_blocking != 0))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_acquire_threadsafe_function(func: Id) -> Status {
    status(threads::acquire(func))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_release_threadsafe_function(func: Id, mode: i32) -> Status {
    status(threads::release(func, mode != 0))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_unref_threadsafe_function(env: EnvPtr, func: Id) -> Status {
    basic(env, |env| threads::set_ref(env, func, false))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_ref_threadsafe_function(env: EnvPtr, func: Id) -> Status {
    basic(env, |env| threads::set_ref(env, func, true))
}

// ---- async work ---------------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_async_work(
    env: EnvPtr,
    async_resource: Value,
    async_resource_name: Value,
    execute: Option<Execute>,
    complete: Option<Complete>,
    data: Data,
    result: Out<Id>,
) -> Status {
    plain(env, |cx, env| {
        let execute = execute.ok_or(Fail::ARG)?;
        let place = result.need()?;
        let resource = resource(cx, env, async_resource, async_resource_name, false)?;
        let work = threads::new_work(env, execute, complete, data, resource)?;
        place.set(id_ptr(work));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_delete_async_work(env: EnvPtr, work: Id) -> Status {
    basic_cx(env, |cx, env| threads::delete_work(cx, env, work))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_queue_async_work(env: EnvPtr, work: Id) -> Status {
    basic(env, |env| threads::queue_work(env, work))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_cancel_async_work(env: EnvPtr, work: Id) -> Status {
    basic(env, |env| threads::cancel_work(env, work))
}

/// ep9 has no libuv.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_uv_event_loop(env: EnvPtr, r#loop: Out<Data>) -> Status {
    basic(env, |_| {
        r#loop.need()?;
        Err(Status::GENERIC_FAILURE.into())
    })
}

// ---- async contexts, callback scopes ------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_async_init(
    env: EnvPtr,
    async_resource: Value,
    async_resource_name: Value,
    result: Out<Id>,
) -> Status {
    plain(env, |cx, env| {
        env.value(cx, async_resource_name)?;
        let place = result.need()?;
        let resource = resource(cx, env, async_resource, async_resource_name, true)?;
        let id = env.st().contexts.borrow_mut().insert(resource);
        place.set(id_ptr(id.ok_or(Fail::FULL)?));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_async_destroy(env: EnvPtr, async_context: Id) -> Status {
    plain(env, |cx, env| {
        let id = need_id(async_context)?;
        let ended = env.st().contexts.borrow_mut().remove(id);
        if let Some(resource) = ended.ok_or(Fail::ARG)? {
            env.st().host.resource_ended(cx, resource);
        }
        Ok(())
    })
}

/// The resource of an async context. NULL is one with the ids 0.
fn context(env: &Env, async_context: Id) -> Res<Option<Resource>> {
    if async_context.is_null() {
        return Ok(None);
    }
    let contexts = env.st().contexts.borrow();
    contexts
        .get(need_id(async_context)?)
        .copied()
        .ok_or(Fail::ARG)
}

/// A call from outside of JS. The ticks and the jobs run at the end of the turn that this call is in: ep9
/// has no code of an addon outside of a turn.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_make_callback(
    env: EnvPtr,
    async_context: Id,
    recv: Value,
    func: Value,
    argc: usize,
    argv: In<Value>,
    result: Out<Value>,
) -> Status {
    js(env, |cx, env| {
        env.value(cx, recv)?;
        let list = argv.slice(argc)?;
        let this = env.object(cx, recv)?;
        let f = env.function(cx, func)?;
        let resource = context(env, async_context)?;
        let v = threads::in_resource(cx, env.st(), resource, |cx| {
            super::functions::call(cx, env, f, this.into(), list)
        })?;
        if result.is_null() {
            return Ok(());
        }
        env.give(cx, result, v)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_open_callback_scope(
    env: EnvPtr,
    _resource_object: Value,
    async_context: Id,
    result: Out<Id>,
) -> Status {
    plain(env, |cx, env| {
        let place = result.need()?;
        let st = env.st();
        let before = st.host.enter(cx, context(env, async_context)?)?;
        let before = before.map(|v| cx.new_global(v));
        let id = st.callback_scopes.borrow_mut().insert(before);
        place.set(id_ptr(id.ok_or(Fail::FULL)?));
        env.callback_scopes.set(env.callback_scopes.get() + 1);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_close_callback_scope(env: EnvPtr, scope: Id) -> Status {
    plain(env, |cx, env| {
        let id = need_id(scope)?;
        let open = env.callback_scopes.get();
        let mismatch = Fail::Silent(Status::CALLBACK_SCOPE_MISMATCH);
        let count = open.checked_sub(1).ok_or(mismatch)?;
        let ended = env.st().callback_scopes.borrow_mut().remove(id);
        let before = ended.ok_or(Fail::ARG)?;
        env.callback_scopes.set(count);
        if let Some(before) = before {
            let v = cx.global_value(before);
            cx.drop_global(before);
            // (an exception that waits in the env is no end of the scope: the `after` hooks run)
            let v = v.unwrap_or(Local::undefined());
            env.st().host.leave(cx, v, false)?;
        }
        Ok(())
    })
}
