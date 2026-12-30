//! Scopes, references, finalizers, instance data, hooks at the end.

use crate::call::{basic, basic_cx, plain, plain_st};
use crate::env::{self, Escape, Scope, id_ptr, need_id, ptr_id};
use crate::fail::{Fail, Res, ensure};
use crate::refs::{self, Carried, Owner};
use crate::slab::{Kind, SlabId};
use crate::types::{AsyncCleanupHook, CleanupHook, Data, EnvPtr, Finalize, Id, Out, Status, Value};

// ---- handle scopes ------------------------------------------------------------------------------
//
// The id of a scope: its depth, and a number that tells it from an older scope at the same depth.

#[inline(always)]
fn scope_id(depth: usize, number: u32) -> SlabId {
    Kind::Scope.prefix() | u64::from(number & 0xf_ffff) << 32 | depth as u64
}

fn open(env: EnvPtr, result: Out<Id>, escapable: bool) -> Status {
    plain_st(env, |cx, st, _| {
        let place = result.need()?;
        if escapable {
            // The slot of the value that leaves: it belongs to the scope outside.
            st.handle(cx, ep9_vm::Local::undefined())?;
        }
        let number = st.scope_count.get().wrapping_add(1);
        st.scope_count.set(number);
        let top = st.handle_top(cx);
        // SAFETY: single-threaded runtime; `st.scopes` is only accessed in `open`, `close`, and
        // `napi_escape_handle`, none of which re-enter.
        let scopes = unsafe { &mut *st.scopes.get() };
        scopes.push(Scope::new(top, number, escapable));
        let depth = scopes.len();
        st.scope_depth.set(depth as u32);
        place.set(id_ptr(scope_id(depth, number)));
        Ok(())
    })
}

#[cold]
#[inline(never)]
fn open_handle_scope_slow(env: EnvPtr, result: Out<Id>) -> Status {
    open(env, result, false)
}

/// The answer of node for a close with no open scope, which leaves the last error as it was; also for a
/// scope that is not the innermost one, where node has no defined answer.
const MISMATCH: Fail = Fail::Silent(Status::HANDLE_SCOPE_MISMATCH);

fn close(env: EnvPtr, scope: Id, escapable: bool) -> Status {
    plain_st(env, |cx, st, _| {
        let id = need_id(scope)?;
        // SAFETY: single-threaded runtime; `st.scopes` is never re-entrantly borrowed.
        let scopes = unsafe { &mut *st.scopes.get() };
        let depth = scopes.len();
        let s = scopes
            .pop_if(|s| scope_id(depth, s.number()) == id && s.is_escapable() == escapable)
            .ok_or(MISMATCH)?;
        st.scope_depth.set((depth - 1) as u32);
        st.handle_cut(cx, s.top);
        Ok(())
    })
}

#[cold]
#[inline(never)]
fn close_handle_scope_slow(env: EnvPtr, scope: Id) -> Status {
    close(env, scope, false)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_open_handle_scope(env: EnvPtr, result: Out<Id>) -> Status {
    if let Some((st, e, cx)) = env::current_fast::<'static>(env)
        && let Some(place) = result.get()
    {
        // SAFETY: single-threaded runtime; `st.scopes` is never re-entrantly borrowed.
        let scopes = unsafe { &mut *st.scopes.get() };
        let len = scopes.len();
        if len < scopes.capacity() {
            let number = st.scope_count.get().wrapping_add(1);
            st.scope_count.set(number);
            let top = st.handle_top(cx);
            // SAFETY: `len < scopes.capacity()`, so `as_mut_ptr().add(len)` is valid for one write
            // and `set_len(len + 1)` publishes the initialized `Scope`.
            unsafe {
                scopes
                    .as_mut_ptr()
                    .add(len)
                    .write(Scope::new(top, number, false));
                scopes.set_len(len + 1);
            }
            let depth = len + 1;
            st.scope_depth.set(depth as u32);
            e.last_error.set(Status::OK);
            place.set(id_ptr(scope_id(depth, number)));
            return Status::OK;
        }
    }
    open_handle_scope_slow(env, result)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_close_handle_scope(env: EnvPtr, scope: Id) -> Status {
    if let Some((st, e, cx)) = env::current_fast::<'static>(env)
        && let Ok(id) = need_id(scope)
    {
        // SAFETY: single-threaded runtime; `st.scopes` is never re-entrantly borrowed.
        let scopes = unsafe { &mut *st.scopes.get() };
        let depth = scopes.len();
        if let Some(&s) = scopes.last()
            && scope_id(depth, s.number()) == id
            && !s.is_escapable()
        {
            // SAFETY: `scopes.last()` was `Some`, so `depth >= 1`, and `Scope` is `Copy`.
            unsafe { scopes.set_len(depth - 1) };
            st.scope_depth.set((depth - 1) as u32);
            st.handle_cut(cx, s.top);
            e.last_error.set(Status::OK);
            return Status::OK;
        }
    }
    close_handle_scope_slow(env, scope)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_open_escapable_handle_scope(env: EnvPtr, result: Out<Id>) -> Status {
    open(env, result, true)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_close_escapable_handle_scope(env: EnvPtr, scope: Id) -> Status {
    close(env, scope, true)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_escape_handle(
    env: EnvPtr,
    scope: Id,
    escapee: Value,
    result: Out<Value>,
) -> Status {
    plain_st(env, |cx, st, _| {
        let id = need_id(scope)?;
        let v = st.value(cx, escapee)?;
        let place = result.need()?;
        // Any open scope: an addon can escape from an outer one.
        let depth = (id & 0xffff_ffff) as usize;
        // SAFETY: single-threaded runtime; `st.scopes` is never re-entrantly borrowed.
        let scopes = unsafe { &mut *st.scopes.get() };
        let s = depth
            .checked_sub(1)
            .and_then(|i| scopes.get_mut(i))
            .filter(|s| scope_id(depth, s.number()) == id)
            .ok_or(Fail::ARG)?;
        match s.escape_state() {
            Some(Escape::Open) => {}
            Some(Escape::Called) => return Err(Status::ESCAPE_CALLED_TWICE.into()),
            None => return Err(Fail::ARG),
        }
        s.mark_escaped();
        let slot = s.top - 1;
        ensure(st.handle_set(cx, slot, v), Status::GENERIC_FAILURE)?;
        place.set(st.address(slot));
        Ok(())
    })
}

// ---- references ---------------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_reference(
    env: EnvPtr,
    value: Value,
    initial_refcount: u32,
    result: Out<Id>,
) -> Status {
    plain(env, |cx, env| {
        let v = env.value(cx, value)?;
        let place = result.need()?;
        let any = env.version >= 10 || v.is_object() || v.is_symbol();
        ensure(any, Status::INVALID_ARG)?;
        let id = refs::add(cx, env, Some(v), initial_refcount, Carried::NOTHING)?;
        place.set(id_ptr(id));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_delete_reference(env: EnvPtr, r#ref: Id) -> Status {
    basic_cx(env, |cx, env| {
        let id = need_id(r#ref)?;
        ensure(refs::delete(cx, env.st(), id), Status::INVALID_ARG)
    })
}

fn step(env: EnvPtr, r: Id, result: Out<u32>, up: bool) -> Status {
    plain(env, |cx, env| {
        let n = refs::step(cx, env, need_id(r)?, up)?;
        result.give(n);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_reference_ref(env: EnvPtr, r#ref: Id, result: Out<u32>) -> Status {
    step(env, r#ref, result, true)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_reference_unref(env: EnvPtr, r#ref: Id, result: Out<u32>) -> Status {
    step(env, r#ref, result, false)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_reference_value(
    env: EnvPtr,
    r#ref: Id,
    result: Out<Value>,
) -> Status {
    plain(env, |cx, env| {
        let id = need_id(r#ref)?;
        let place = result.need()?;
        // A dead one gives NULL, as node.
        let v = match refs::value(cx, env, id)? {
            Some(v) => env.handle(cx, v)?,
            None => core::ptr::null_mut(),
        };
        place.set(v);
        Ok(())
    })
}

// ---- finalizers and instance data ---------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_add_finalizer(
    env: EnvPtr,
    js_object: Value,
    finalize_data: Data,
    finalize_cb: Option<Finalize>,
    finalize_hint: Data,
    result: Out<Id>,
) -> Status {
    plain(env, |cx, env| {
        let v = env.value(cx, js_object)?;
        ensure(finalize_cb.is_some(), Status::INVALID_ARG)?;
        ensure(v.is_object(), Status::INVALID_ARG)?;
        let carried = Carried {
            owner: match result.is_null() {
                true => Owner::Runtime,
                false => Owner::Addon,
            },
            finalizer: finalize_cb,
            data: finalize_data,
            hint: finalize_hint,
            buffer: false,
        };
        let id = refs::add(cx, env, Some(v), 0, carried)?;
        result.give(id_ptr(id));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_post_finalizer(
    env: EnvPtr,
    finalize_cb: Option<Finalize>,
    finalize_data: Data,
    finalize_hint: Data,
) -> Status {
    basic_cx(env, |cx, env| {
        let carried = Carried {
            owner: Owner::Runtime,
            finalizer: finalize_cb,
            data: finalize_data,
            hint: finalize_hint,
            buffer: false,
        };
        let id = refs::add(cx, env, None, 0, carried)?;
        refs::post(env.st(), id);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_set_instance_data(
    env: EnvPtr,
    data: Data,
    finalize_cb: Option<Finalize>,
    finalize_hint: Data,
) -> Status {
    basic_cx(env, |cx, env| {
        // The finalizer of the older data does not run (node).
        refs::delete(cx, env.st(), env.instance_data.get());
        let carried = Carried {
            owner: Owner::Runtime,
            finalizer: finalize_cb,
            data,
            hint: finalize_hint,
            buffer: false,
        };
        env.instance_data.set(refs::add(cx, env, None, 0, carried)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_instance_data(env: EnvPtr, data: Out<Data>) -> Status {
    basic(env, |env| {
        let place = data.need()?;
        let r = refs::find(env, env.instance_data.get()).ok();
        place.set(r.map_or(core::ptr::null_mut(), |r| r.data));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_adjust_external_memory(
    env: EnvPtr,
    change_in_bytes: i64,
    adjusted_value: Out<i64>,
) -> Status {
    basic_cx(env, |cx, env| {
        let place = adjusted_value.need()?;
        place.set(env.st().life.adjust_memory(cx, change_in_bytes));
        Ok(())
    })
}

// ---- cleanup hooks ------------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_add_async_cleanup_hook(
    env: EnvPtr,
    hook: Option<AsyncCleanupHook>,
    arg: Data,
    remove_handle: Out<Id>,
) -> Status {
    basic(env, |env| {
        let hook = hook.ok_or(Fail::ARG)?;
        let id = env.st().life.add_async_hook(env, hook, arg);
        remove_handle.give(id_ptr(id.ok_or(Fail::FULL)?));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_remove_async_cleanup_hook(remove_handle: Id) -> Status {
    if crate::life::remove_async_hook(ptr_id(remove_handle)) {
        Status::OK
    } else {
        Status::INVALID_ARG
    }
}

fn hook(
    env: EnvPtr,
    fun: Option<CleanupHook>,
    f: impl FnOnce(&crate::life::Life, CleanupHook),
) -> Status {
    basic(env, |env| -> Res {
        let fun = fun.ok_or(Fail::ARG)?;
        f(&env.st().life, fun);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_add_env_cleanup_hook(
    env: EnvPtr,
    fun: Option<CleanupHook>,
    arg: Data,
) -> Status {
    hook(env, fun, |life, fun| life.add_hook(fun, arg))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_remove_env_cleanup_hook(
    env: EnvPtr,
    fun: Option<CleanupHook>,
    arg: Data,
) -> Status {
    hook(env, fun, |life, fun| life.remove_hook(fun, arg))
}
