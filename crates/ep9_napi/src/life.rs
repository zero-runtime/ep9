//! The end of a runtime, and what an addon wants to know about it.
//!
//! node (`Environment::RunCleanup`) runs its cleanup hooks newest first. The first hook of an env is node's
//! own one, which ends the env, and it is older than each hook that the addon adds, so an addon frees its
//! things before its finalizers run:
//!
//! ```text
//!  load A   load B   A adds h1   B adds h2                  the order at the end
//!  [Env A] [Env B]   [h1]        [h2]             ────►     h2, h1, end of Env B, end of Env A
//! ```

use core::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, RwLock};
use std::time::Duration;

use ep9_vm::Cx;

use crate::env::{AddonState, Env, id_ptr};
use crate::slab::{Kind, Slab, SlabId};
use crate::types::{AsyncCleanupHook, CleanupHook, Data};
use crate::{refs, threads};

/// Active async cleanup hooks of all runtimes, so `napi_remove_async_cleanup_hook` works from any thread.
static ASYNC_HOOKS: RwLock<Slab<Arc<AsyncSignal>>> = RwLock::new(Slab::new(Kind::AsyncHook));

struct AsyncGate {
    /// Serializes `removed` updates with `wait_async_hook` so no wakeup is lost.
    lock: Mutex<()>,
    wake: Condvar,
}

struct AsyncSignal {
    gate: Arc<AsyncGate>,
    removed: AtomicBool,
}

struct AsyncHook {
    env: &'static Env,
    started: bool,
    sig: Arc<AsyncSignal>,
}

pub(crate) struct Life {
    /// Oldest first.
    hooks: RefCell<Vec<Hook>>,
    /// Async cleanup hooks registered on this runtime, keyed by their `ASYNC_HOOKS` id.
    async_hooks: RefCell<HashMap<SlabId, AsyncHook>>,
    /// Shared condvar woken when `napi_remove_async_cleanup_hook` completes on any thread.
    gate: Arc<AsyncGate>,
    /// The bytes that addons reported with `napi_adjust_external_memory`.
    external: Cell<i64>,
}

#[derive(Clone, Copy)]
enum Hook {
    /// The end of an env.
    Env(&'static Env),
    Addon(CleanupHook, Data),
    /// The end of the thread-safe function with this handle.
    ThreadFn(u32),
    /// `napi_add_async_cleanup_hook`: retains its env from registration until `napi_remove_async_cleanup_hook`.
    Async(SlabId, AsyncCleanupHook, Data),
}

impl Hook {
    fn is(&self, fun: CleanupHook, arg: Data) -> bool {
        matches!(self, Hook::Addon(f, a) if core::ptr::fn_addr_eq(*f, fun) && *a == arg)
    }
}

impl Default for Life {
    fn default() -> Life {
        Life {
            hooks: Default::default(),
            async_hooks: Default::default(),
            gate: Arc::new(AsyncGate {
                lock: Mutex::new(()),
                wake: Condvar::new(),
            }),
            external: Cell::new(0),
        }
    }
}

impl Life {
    pub(crate) fn add_thread_fn(&self, handle: u32) {
        self.hooks.borrow_mut().push(Hook::ThreadFn(handle));
    }

    pub(crate) fn remove_thread_fn(&self, handle: u32) {
        let mine = |h: &Hook| matches!(h, Hook::ThreadFn(i) if *i == handle);
        self.hooks.borrow_mut().retain(|h| !mine(h));
    }

    pub(crate) fn add_async_hook(
        &self,
        env: &'static Env,
        f: AsyncCleanupHook,
        arg: Data,
    ) -> Option<SlabId> {
        let sig = Arc::new(AsyncSignal {
            gate: Arc::clone(&self.gate),
            removed: AtomicBool::new(false),
        });
        let id = {
            let mut table = ASYNC_HOOKS.write().unwrap_or_else(PoisonError::into_inner);
            table.insert(Arc::clone(&sig))?
        };
        self.async_hooks.borrow_mut().insert(
            id,
            AsyncHook {
                env,
                started: false,
                sig,
            },
        );
        env.users.set(env.users.get() + 1);
        self.hooks.borrow_mut().push(Hook::Async(id, f, arg));
        Some(id)
    }

    /// Detaches an unstarted async hook immediately when removed on the runtime thread before `Hook::Env`
    /// has run (`!env.ended`). Once `env.ended` is set, reaping stays in `reap_async_hooks` so `refs::end_env`
    /// runs with a live `Cx` if this was the last retained user.
    fn detach_unstarted(&self, id: SlabId) {
        let mut hooks = self.async_hooks.borrow_mut();
        if hooks
            .get(&id)
            .is_some_and(|h| !h.started && !h.env.ended.get())
        {
            let h = hooks.remove(&id);
            drop(hooks);
            if let Some(h) = h {
                h.env.users.set(h.env.users.get().saturating_sub(1));
            }
            let mine = |h: &Hook| matches!(h, Hook::Async(i, ..) if *i == id);
            self.hooks.borrow_mut().retain(|h| !mine(h));
        }
    }

    /// Marks `id` started (`env.users` was already retained at registration). Returns `false` if already
    /// removed; `reap_async_hooks` releases its `env.users` retain.
    fn start_async_hook(&self, id: SlabId) -> bool {
        let mut hooks = self.async_hooks.borrow_mut();
        let Some(h) = hooks.get_mut(&id) else {
            return false;
        };
        if h.sig.removed.load(Ordering::Acquire) {
            return false;
        }
        h.started = true;
        true
    }

    /// Reaps async hooks removed on any thread; releases retained envs and runs deferred finalizers when last user ends.
    fn reap_async_hooks(&self, cx: &mut Cx<'_>, st: &AddonState) -> bool {
        let done: Vec<(SlabId, &'static Env, bool)> = {
            let mut hooks = self.async_hooks.borrow_mut();
            let ids: Vec<SlabId> = hooks
                .iter()
                .filter_map(|(&id, h)| h.sig.removed.load(Ordering::Acquire).then_some(id))
                .collect();
            ids.into_iter()
                .filter_map(|id| hooks.remove(&id).map(|h| (id, h.env, h.started)))
                .collect()
        };
        if done.is_empty() {
            return false;
        }
        for (id, env, started) in done {
            if !started {
                let mine = |h: &Hook| matches!(h, Hook::Async(i, ..) if *i == id);
                self.hooks.borrow_mut().retain(|h| !mine(h));
            }
            let users = env.users.get().saturating_sub(1);
            env.users.set(users);
            if users == 0 && env.ended.get() {
                refs::end_env(cx, st, env);
            }
        }
        true
    }

    fn has_started_async_hooks(&self) -> bool {
        self.async_hooks.borrow().values().any(|h| h.started)
    }

    fn wait_async_hook(&self, limit: Duration) {
        let guard = self
            .gate
            .lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let ready = self
            .async_hooks
            .borrow()
            .values()
            .any(|h| h.started && h.sig.removed.load(Ordering::Acquire));
        if !ready {
            let _ = self.gate.wake.wait_timeout(guard, limit);
        }
    }

    /// Removes any remaining async hook ids of this runtime from the global table (at end or abrupt forget).
    pub(crate) fn clear_async_hooks(&self) {
        let ids: Vec<SlabId> = self
            .async_hooks
            .borrow_mut()
            .drain()
            .map(|(id, _)| id)
            .collect();
        if !ids.is_empty() {
            let mut table = ASYNC_HOOKS.write().unwrap_or_else(PoisonError::into_inner);
            for id in ids {
                table.remove(id);
            }
        }
    }

    pub(crate) fn add_env(&self, env: &'static Env) {
        self.hooks.borrow_mut().push(Hook::Env(env));
    }

    /// The same function with the same argument counts once (node ends the process at the second one).
    pub(crate) fn add_hook(&self, fun: CleanupHook, arg: Data) {
        let mut hooks = self.hooks.borrow_mut();
        if !hooks.iter().any(|h| h.is(fun, arg)) {
            hooks.push(Hook::Addon(fun, arg));
        }
    }

    pub(crate) fn remove_hook(&self, fun: CleanupHook, arg: Data) {
        self.hooks.borrow_mut().retain(|h| !h.is(fun, arg));
    }

    /// The new sum of the bytes. The heap gets the changes, so a GC comes when they grow.
    pub(crate) fn adjust_memory(&self, cx: &mut Cx<'_>, change: i64) -> i64 {
        let sum = self.external.get().saturating_add(change);
        self.external.set(sum);
        let n = usize::try_from(change.unsigned_abs()).unwrap_or(usize::MAX);
        if change > 0 {
            cx.add_external_bytes(n);
        } else {
            cx.remove_external_bytes(n);
        }
        sum
    }
}

/// Removes an async cleanup hook by handle; safe to call from any thread. False: unknown or already removed.
pub(crate) fn remove_async_hook(id: SlabId) -> bool {
    let sig = {
        let mut table = ASYNC_HOOKS.write().unwrap_or_else(PoisonError::into_inner);
        table.remove(id)
    };
    let Some(sig) = sig else {
        return false;
    };
    let guard = sig.gate.lock.lock().unwrap_or_else(PoisonError::into_inner);
    sig.removed.store(true, Ordering::Release);
    sig.gate.wake.notify_all();
    drop(guard);
    if let Some(st) = AddonState::current() {
        st.life.detach_unstarted(id);
    }
    true
}

/// Runs the hooks and ends every env of the runtime. JS cannot run any more.
pub(crate) fn end(cx: &mut Cx<'_>, st: &AddonState) {
    st.js_allowed.set(false);
    // What waits for the next immediate comes first, as in `CleanupHandles`. An exception has nobody to go
    // to, and no JS can throw one.
    let _ = refs::drain(cx);
    threads::finish_works(cx, st);
    loop {
        let mut closing = Vec::new();
        let mut any = false;
        loop {
            if st.life.reap_async_hooks(cx, st) {
                any = true;
            }
            // One at a time: a hook can add and remove others.
            let Some(hook) = st.life.hooks.borrow_mut().pop() else {
                break;
            };
            any = true;
            match hook {
                // Its last thread-safe function or async cleanup hook ends it, below.
                Hook::Env(env) if env.users.get() > 0 => env.ended.set(true),
                Hook::Env(env) => refs::end_env(cx, st, env),
                Hook::Addon(f, arg) => {
                    // SAFETY: the function pointer that the addon gave with `arg`, once, on its thread.
                    st.with_cx(cx, || unsafe { f(arg) });
                    crate::fp::restore();
                }
                Hook::ThreadFn(handle) => {
                    threads::stop_function(st, handle);
                    closing.push(handle);
                }
                Hook::Async(id, f, arg) => {
                    if !st.life.start_async_hook(id) {
                        continue;
                    }
                    // SAFETY: as above.
                    st.with_cx(cx, || unsafe { f(id_ptr(id), arg) });
                    crate::fp::restore();
                    st.life.reap_async_hooks(cx, st);
                }
            }
        }
        // node closes the handles after all hooks (`CleanupHandles`), then looks for new hooks.
        for handle in closing {
            threads::finish_function(cx, st, handle);
        }
        let _ = refs::drain(cx);
        threads::finish_works(cx, st);
        if st.life.reap_async_hooks(cx, st) {
            any = true;
        }
        if st.life.has_started_async_hooks() {
            st.life.wait_async_hook(Duration::from_millis(2));
            any = true;
        }
        if !any && st.life.hooks.borrow().is_empty() && !st.life.has_started_async_hooks() {
            break;
        }
    }
    st.life.clear_async_hooks();
}
