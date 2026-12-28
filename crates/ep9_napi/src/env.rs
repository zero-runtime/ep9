//! The state of a runtime's addons, and `napi_env`.
//!
//! ```text
//!  thread-local CURRENT ──► AddonState (1 per runtime)          Env (1 per load of a library into it)
//!                            cx      the Cx of the running  ◄── st     its AddonState
//!                                    call into an addon         last_error, pending exception
//!                            envs    [Env, ...]                 version, file, instance data
//!                            refs, functions, ...: tables of ids
//! ```
//!
//! `napi_env` is the address of an [`Env`]. An addon can keep it, pass it to another thread, or use it
//! after the end of its runtime, so nothing reads through it before [`current`] found the address in the
//! list of the runtime of the calling thread. The block of an `Env` is never freed and never used again,
//! so an old address never names a newer env.
//!
//! No Value, `Local` or address of a cell is in any of this: only ids of `ep9_vm` roots (H40 rule 3).

use core::cell::{Cell, RefCell, UnsafeCell};
use core::ptr::{self, NonNull};
use std::collections::VecDeque;
use std::ffi::CString;
use std::rc::Rc;

use ep9_vm::{Cx, GlobalId, JsFunction, JsKey, JsObject, Local, Throw};

use crate::call::{CallInfo, NativeFn};
use crate::fail::{Fail, Res};
use crate::refs::Reference;
use crate::seam::Host;
use crate::slab::{Kind, Slab, SlabId};
use crate::types::{EnvPtr, ErrorInfo, Id, Out, Status, Value};

thread_local! {
    /// The state of the runtime of this thread, once it loaded an addon and until its end.
    static CURRENT: Cell<*const AddonState> = const { Cell::new(ptr::null()) };
}

/// The addons of one runtime. It lives on the runtime's thread, from the first load to `seam::end`.
pub(crate) struct AddonState {
    /// The `Cx` of the innermost call into an addon; NULL: no code of an addon runs for JS now. Set only
    /// by [`AddonState::with_cx`], whose caller has the `Cx` borrowed and does not touch it meanwhile.
    cx: Cell<*mut Cx<'static>>,
    /// The address of slot 0 of the handle stack.
    pub(crate) base: usize,
    /// The env that was found last: most programs have one addon. NULL: none, and NULL is no env ([`AddonState::is_last`]).
    last: Cell<*const Env>,
    /// A finalizer of the kind that may not touch the heap runs ([`AddonState::as_basic`]).
    basic: Cell<bool>,
    envs: RefCell<Vec<&'static Env>>,
    pub(crate) host: Rc<dyn Host>,
    /// The innermost running callback of an addon.
    pub(crate) info: Cell<*const CallInfo>,
    /// Counts the calls of functions of addons (`CallInfo::number`).
    pub(crate) calls: Cell<usize>,
    /// The open handle scopes of all envs, innermost last.
    pub(crate) scopes: RefCell<Vec<Scope>>,
    pub(crate) scope_count: Cell<u32>,
    pub(crate) names: Names,
    pub(crate) functions: RefCell<Slab<NativeFn>>,
    pub(crate) refs: RefCell<Slab<Reference>>,
    pub(crate) deferred: RefCell<Slab<GlobalId>>,
    /// References whose value died and finalizers that were posted: `refs::drain` runs them.
    pub(crate) finalizers: RefCell<VecDeque<SlabId>>,
    /// `Host::ask_drain` was called and the drain did not run yet.
    pub(crate) drain_asked: Cell<bool>,
    /// Counts references, so that the end of an env takes the newest first.
    pub(crate) order: Cell<u64>,
    /// The next brand of a class with methods (`call::ClassBrand`).
    pub(crate) brands: Cell<i32>,
    /// `can_call_into_js` of node: false once the runtime ends or was told to stop.
    pub(crate) js_allowed: Cell<bool>,
    /// The runtime was told to stop while JS ran below an addon. No JS code can catch that, and the addon does
    /// not see it: it goes on when the addon returns ([`into_module`](crate::call::into_module)).
    pub(crate) stopped: Cell<Option<Throw>>,
    pub(crate) life: crate::life::Life,
    pub(crate) threads: crate::threads::Threads,
    /// Async contexts and open callback scopes: only their ids say something.
    pub(crate) contexts: RefCell<Slab<()>>,
    pub(crate) callback_scopes: RefCell<Slab<()>>,
}

/// An open handle scope: everything from `top` on ends with it.
pub(crate) struct Scope {
    pub(crate) top: u32,
    /// The slot below `top` for the value that leaves an escapable scope.
    pub(crate) escape: Option<Escape>,
    /// Tells this scope from an older one at the same depth.
    pub(crate) number: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Escape {
    Open,
    Called,
}

/// The private names that every env of the runtime shares, as strong roots.
pub(crate) struct Names {
    /// The number of the [`Reference`] of a wrapped object.
    pub(crate) wrap: GlobalId,
    /// The brand of an instance of a class of an addon.
    pub(crate) brand: GlobalId,
    /// The type tag of an object, as a BigInt.
    pub(crate) tag: GlobalId,
}

/// What `napi_env` leads to.
#[repr(C)]
pub struct Env {
    /// The state it belongs to. Valid while the env is in its list: [`current`] tests that first.
    st: Cell<*const AddonState>,
    pub(crate) last_error: Cell<Status>,
    /// The exception that an addon has not taken and that JS has not seen yet.
    pub(crate) pending: Cell<Option<GlobalId>>,
    pub(crate) version: i32,
    pub(crate) callback_scopes: Cell<u32>,
    /// The `Reference` that carries the instance data; 0: none.
    pub(crate) instance_data: Cell<SlabId>,
    /// The thread-safe functions of the env. It ends after the last one (`Ref`, `Unref` of node).
    pub(crate) users: Cell<u32>,
    /// Its own cleanup hook has run.
    pub(crate) ended: Cell<bool>,
    /// The file URL of the addon.
    pub(crate) file: CString,
    /// What `napi_get_last_error_info` points to.
    info: UnsafeCell<ErrorInfo>,
}

impl AddonState {
    /// The state of the calling thread's runtime, made at the first load. `Err`: no memory for the handle
    /// stack.
    pub(crate) fn of_runtime(
        cx: &mut Cx<'_>,
        host: Rc<dyn Host>,
    ) -> Result<&'static AddonState, Fail> {
        let base = cx.handle_base();
        if base == 0 {
            return Err(Fail::FULL);
        }
        let now = CURRENT.get();
        // SAFETY: CURRENT is NULL or the state that `of_runtime` leaked on this thread and `end` has not
        // taken back.
        if let Some(st) = unsafe { now.as_ref() }
            && st.base == base
        {
            return Ok(st);
        }
        // (`seam::gone`: a runtime that ended took its state away, so this is never one of an older runtime, whose
        // handle stack can have had the same address.)
        let names = Names {
            wrap: name(cx, "#napi.wrap"),
            brand: name(cx, "#napi.class"),
            tag: name(cx, "#napi.tag"),
        };
        let st: &'static AddonState = Box::leak(Box::new(AddonState {
            cx: Cell::new(ptr::null_mut()),
            base,
            last: Cell::new(ptr::null()),
            basic: Cell::new(false),
            envs: RefCell::default(),
            host,
            info: Cell::new(ptr::null()),
            calls: Cell::new(0),
            scopes: RefCell::default(),
            scope_count: Cell::new(0),
            names,
            functions: RefCell::new(Slab::new(Kind::Function)),
            refs: RefCell::new(Slab::new(Kind::Ref)),
            deferred: RefCell::new(Slab::new(Kind::Deferred)),
            finalizers: RefCell::default(),
            drain_asked: Cell::new(false),
            order: Cell::new(0),
            brands: Cell::new(0),
            js_allowed: Cell::new(true),
            stopped: Cell::new(None),
            life: crate::life::Life::default(),
            threads: crate::threads::Threads::default(),
            contexts: RefCell::new(Slab::new(Kind::AsyncContext)),
            callback_scopes: RefCell::new(Slab::new(Kind::CallbackScope)),
        }));
        CURRENT.set(st);
        Ok(st)
    }

    /// The state of the calling thread, if it has one.
    #[inline(always)]
    pub(crate) fn current<'a>() -> Option<&'a AddonState> {
        // SAFETY: as in `of_runtime`. The reference is used inside the running call only, and `end` takes
        // the state back when no call of an addon runs.
        unsafe { CURRENT.get().as_ref() }
    }

    /// Ends the state: no env of this runtime is valid any more.
    pub(crate) fn close(cx: &mut Cx<'_>) {
        let Some(st) = AddonState::current() else {
            return;
        };
        for g in [st.names.wrap, st.names.brand, st.names.tag] {
            cx.drop_global(g);
        }
        AddonState::forget();
    }

    /// Takes the state of the calling thread away: its ids name roots of an isolate that ends.
    pub(crate) fn forget() {
        let Some(st) = AddonState::current() else {
            return;
        };
        st.life.clear_async_hooks();
        for env in st.envs.take() {
            env.st.set(ptr::null());
        }
        let old = CURRENT.replace(ptr::null()).cast_mut();
        // SAFETY: `of_runtime` made it with `Box::leak`; CURRENT was its only name and is NULL now, and
        // the callers (`seam::end`, `seam::gone`) run outside of every call of an addon.
        drop(unsafe { Box::from_raw(old) });
    }

    /// A new env of this runtime.
    pub(crate) fn add_env(&self, version: i32, file: CString) -> &'static Env {
        // Never freed: an addon can keep the address for ever (the head of this file).
        let env: &'static Env = Box::leak(Box::new(Env {
            st: Cell::new(self),
            last_error: Cell::new(Status::OK),
            pending: Cell::new(None),
            version,
            callback_scopes: Cell::new(0),
            instance_data: Cell::new(0),
            users: Cell::new(0),
            ended: Cell::new(false),
            file,
            info: UnsafeCell::new(ErrorInfo {
                error_message: ptr::null(),
                engine_reserved: ptr::null_mut(),
                engine_error_code: 0,
                error_code: Status::OK,
            }),
        }));
        self.envs.borrow_mut().push(env);
        self.last.set(env);
        env
    }

    /// An addon can give NULL as its env, and `last` is NULL behind a finalizer of [`AddonState::as_basic`].
    #[inline(always)]
    fn is_last(&self, env: *const Env) -> bool {
        ptr::eq(env, self.last.get()) && !env.is_null()
    }

    #[inline(always)]
    fn knows(&self, env: *const Env) -> bool {
        self.is_last(env) || self.finds(env)
    }

    /// Runs `f`, a finalizer of a module of the experimental version. node runs it inside the GC, where most
    /// functions of the API end the program; ep9 runs it after the GC with the same rule. `last` is empty
    /// then, so only the slow way of [`current`] asks for it.
    pub(crate) fn as_basic<R>(&self, f: impl FnOnce() -> R) -> R {
        self.last.set(ptr::null());
        self.basic.set(true);
        let r = f();
        self.basic.set(false);
        r
    }

    #[cold]
    #[inline(never)]
    fn finds(&self, env: *const Env) -> bool {
        let found = self.envs.borrow().iter().any(|e| ptr::eq(*e, env));
        if found && !self.basic.get() {
            self.last.set(env);
        }
        found
    }

    /// Runs `f`, code of an addon, with `cx` as the one that its calls of Node-API use.
    #[inline(always)]
    pub(crate) fn with_cx<R>(&self, cx: &mut Cx<'_>, f: impl FnOnce() -> R) -> R {
        let outer = self.cx.replace(ptr::from_mut(cx).cast());
        let r = crate::call::guarded(f);
        self.cx.set(outer);
        r
    }

    /// The place of handle `i`.
    #[inline(always)]
    pub(crate) fn address(&self, i: u32) -> Value {
        ptr::without_provenance_mut(self.base + 8 * i as usize)
    }

    pub(crate) fn next_order(&self) -> u64 {
        let n = self.order.get() + 1;
        self.order.set(n);
        n
    }
}

/// Runs `f`, code of an addon that may not use JS: its calls of Node-API find no `Cx`.
pub(crate) fn without_cx(f: impl FnOnce()) {
    let Some(st) = AddonState::current() else {
        crate::call::guarded(f);
        // (JS of a runtime with no addon goes on here: the last user of shared bytes can be a worker)
        crate::fp::restore();
        return;
    };
    let outer = st.cx.replace(ptr::null_mut());
    crate::call::guarded(f);
    crate::fp::restore();
    st.cx.set(outer);
}

fn name(cx: &mut Cx<'_>, text: &str) -> GlobalId {
    let k = cx.new_private_name(text);
    cx.new_global(k)
}

/// The env of `env` and the `Cx` of the running call, if `env` is one of the calling thread's runtime
/// and code of an addon runs for JS.
///
/// The `Cx` is the one that [`AddonState::with_cx`] has borrowed. Its owner is suspended inside the addon, so
/// nothing else uses it until this call returns; the functions of the C API never call each other.
#[inline(always)]
pub(crate) fn current<'a>(env: EnvPtr) -> Option<(&'a Env, &'a mut Cx<'a>)> {
    let st = AddonState::current()?;
    if !st.is_last(env) {
        if !st.finds(env) {
            return None;
        }
        if st.basic.get() {
            crate::call::heap_in_finalizer();
        }
    }
    // SAFETY: see above; a pointer that is not NULL is the live `Cx` of `with_cx`.
    let cx = unsafe { st.cx.get().cast::<Cx<'a>>().as_mut()? };
    // SAFETY: the address is in the list of the envs, and their blocks are never freed.
    Some((unsafe { &*env }, cx))
}

/// [`current`] for a function that a finalizer inside a GC may call (`node_api_basic_env`).
pub(crate) fn current_basic<'a>(env: EnvPtr) -> Option<(&'a Env, &'a mut Cx<'a>)> {
    let st = AddonState::current()?;
    if !st.knows(env) {
        return None;
    }
    // SAFETY: as in `current`.
    unsafe { Some((&*env, st.cx.get().cast::<Cx<'a>>().as_mut()?)) }
}

/// The env of `env` for a function that needs no `Cx` (`node_api_basic_env`).
#[inline(always)]
pub(crate) fn current_env<'a>(env: EnvPtr) -> Option<&'a Env> {
    // SAFETY: as in `current`.
    AddonState::current()?.knows(env).then(|| unsafe { &*env })
}

impl Env {
    /// The state. Only for an env that [`current`] or a table of the state gave.
    #[inline(always)]
    pub(crate) fn st(&self) -> &AddonState {
        // SAFETY: an env that is in the list of its state points to it (`add_env`, `close`).
        unsafe { &*self.st.get() }
    }

    pub(crate) fn as_ptr(&self) -> EnvPtr {
        ptr::from_ref(self).cast_mut()
    }

    /// The value of the handle `v`: `napi_invalid_arg` for NULL and for each address that is no handle in
    /// use (a scope that closed, a made-up number).
    #[inline(always)]
    pub(crate) fn value<'s>(&self, cx: &Cx<'s>, v: Value) -> Res<Local<'s>> {
        let off = v.addr().wrapping_sub(self.st().base);
        if off & 7 != 0 || off >> 3 > u32::MAX as usize {
            return Err(Fail::ARG);
        }
        cx.handle_get((off >> 3) as u32).ok_or(Fail::ARG)
    }

    /// A handle for `v` in the innermost scope.
    #[inline(always)]
    pub(crate) fn handle<'s>(&self, cx: &mut Cx<'s>, v: impl Into<Local<'s>>) -> Res<Value> {
        match cx.handle_push(v) {
            Some(i) => Ok(self.st().address(i)),
            None => Err(Fail::FULL),
        }
    }

    /// Writes a handle for `v` to `out`, which is not NULL.
    #[inline(always)]
    pub(crate) fn give<'s>(
        &self,
        cx: &mut Cx<'s>,
        out: Out<Value>,
        v: impl Into<Local<'s>>,
    ) -> Res {
        let place = out.need()?;
        place.set(self.handle(cx, v)?);
        Ok(())
    }

    /// CHECK_TO_OBJECT of node: ToObject, and `napi_object_expected` with a pending TypeError for
    /// `undefined` and `null`.
    #[inline]
    pub(crate) fn object<'s>(&self, cx: &mut Cx<'s>, v: Value) -> Res<Local<'s, JsObject>> {
        let v = self.value(cx, v)?;
        match v.as_object() {
            Some(o) => Ok(o),
            None => cx
                .to_object(v)
                .map_err(Fail::threw(Status::OBJECT_EXPECTED)),
        }
    }

    /// CHECK_TO_FUNCTION of node.
    #[inline]
    pub(crate) fn function<'s>(&self, cx: &Cx<'s>, v: Value) -> Res<Local<'s, JsFunction>> {
        self.value(cx, v)?.as_function().ok_or(Fail::ARG)
    }

    /// The private name `g` of [`Names`].
    pub(crate) fn private<'s>(&self, cx: &Cx<'s>, g: GlobalId) -> Res<Local<'s, JsKey>> {
        cx.global_value(g)
            .and_then(|v| cx.as_key(v))
            .ok_or(Fail::FULL)
    }

    /// NAPI_PREAMBLE of node: why a function that can run JS does not run now.
    #[inline(always)]
    pub(crate) fn refuses(&self) -> Option<Status> {
        if self.pending.get().is_some() {
            return Some(Status::PENDING_EXCEPTION);
        }
        if !self.st().js_allowed.get() {
            return Some(if self.version >= 10 {
                Status::CANNOT_RUN_JS
            } else {
                Status::PENDING_EXCEPTION
            });
        }
        None
    }

    /// Catches the throw `t`: the exception stays with the env until the addon takes it, or the callback
    /// returns and JS gets it. A termination cannot be caught: from then on no function runs JS.
    pub(crate) fn catch(&self, cx: &mut Cx<'_>, t: Throw) {
        match cx.catch_exception(t) {
            Ok(v) => self.set_pending(cx, v),
            Err(t) => {
                self.st().js_allowed.set(false);
                self.st().stopped.set(Some(t));
            }
        }
    }

    pub(crate) fn set_pending<'s>(&self, cx: &mut Cx<'s>, v: Local<'s>) {
        let g = cx.new_global(v);
        if let Some(old) = self.pending.replace(Some(g)) {
            cx.drop_global(old);
        }
    }

    /// Takes the pending exception.
    #[inline(always)]
    pub(crate) fn take_pending<'s>(&self, cx: &mut Cx<'s>) -> Option<Local<'s>> {
        let g = self.pending.take()?;
        let v = cx.global_value(g);
        cx.drop_global(g);
        v
    }

    /// The status of a function that failed, after the bookkeeping of `e`.
    #[cold]
    #[inline(never)]
    pub(crate) fn failed(&self, cx: &mut Cx<'_>, e: Fail) -> Status {
        let status = match e {
            Fail::Silent(s) => return s,
            Fail::Status(s) => s,
            Fail::Threw(t, s) => {
                self.catch(cx, t);
                s
            }
        };
        self.last_error.set(status);
        status
    }

    /// The record of the last error. The addon reads it until its next call.
    pub(crate) fn error_info(&self) -> *const ErrorInfo {
        let status = self.last_error.get();
        let info = ErrorInfo {
            error_message: status.message().map_or(ptr::null(), |t| t.as_ptr()),
            engine_reserved: ptr::null_mut(),
            engine_error_code: 0,
            error_code: status,
        };
        // SAFETY: only this function touches the cell, and only on the thread of the runtime; no
        // reference to its content exists.
        unsafe { self.info.get().write(info) };
        self.info.get().cast_const()
    }
}

/// A pointer for the id `id`. Nothing is behind it.
pub(crate) fn id_ptr(id: SlabId) -> Id {
    ptr::without_provenance_mut(id as usize)
}

pub(crate) fn ptr_id(p: Id) -> SlabId {
    p.addr() as SlabId
}

/// NULL is an invalid argument; any other pointer is an id to look up.
pub(crate) fn need_id(p: Id) -> Res<SlabId> {
    NonNull::new(p)
        .map(|p| p.addr().get() as SlabId)
        .ok_or(Fail::ARG)
}
