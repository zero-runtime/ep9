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

use ep9_vm::{Args, Cx, GlobalId, JsFunction, JsKey, JsObject, Local, Throw};

use crate::call::{CallInfo, FnTable};
use crate::fail::{Fail, Res};
use crate::refs::Reference;
use crate::seam::{Host, Resource};
use crate::slab::{Kind, Slab, SlabId};
use crate::types::{EnvPtr, ErrorInfo, Id, Out, Status, Value};

thread_local! {
    /// The state of the runtime of this thread, once it loaded an addon and until its end.
    static CURRENT: Cell<*const AddonState> = const { Cell::new(ptr::null()) };
}

/// The addons of one runtime. It lives on the runtime's thread, from the first load to `seam::end`.
///
/// `#[repr(C)]` keeps every field touched by `trampoline`, `into_module`, `env::current`, and leaf
/// `napi_*` calls in the first 64-byte cache line (`cx`..`stopped`), with `scopes` and `functions.hot`
/// immediately following in cache line 1.
#[repr(C)]
pub(crate) struct AddonState {
    /// The `Cx` of the innermost call into an addon; NULL: no code of an addon runs for JS now. Set only
    /// by [`AddonState::with_cx`], whose caller has the `Cx` borrowed and does not touch it meanwhile.
    cx: Cell<*mut Cx<'static>>,
    /// The env that was found last: most programs have one addon. NULL: none, and NULL is never a valid env.
    last: Cell<*const Env>,
    /// Cached pointer to this isolate's `ep9_vm` handle-stack `Block`, eliminating the 6-hop
    /// `Cx -> Runtime -> OnceCell -> Block` chase on every `value()`/`handle()`/`trampoline`.
    /// Valid while the isolate is alive; only dereferenced with a live `Cx` of this isolate.
    pub(crate) block: *const (),
    /// The address of slot 0 of the handle stack.
    pub(crate) base: usize,
    /// The innermost running callback of an addon.
    pub(crate) info: Cell<*const CallInfo>,
    /// Counts the calls of functions of addons (`CallInfo::number`).
    pub(crate) calls: Cell<usize>,
    /// Cached length of `scopes`, maintained in lockstep by `abi/life.rs` so `into_module` checks
    /// handle-scope balance with a plain `u32` load instead of two `RefCell` borrows.
    pub(crate) scope_depth: Cell<u32>,
    pub(crate) scope_count: Cell<u32>,
    /// `can_call_into_js` of node: false once the runtime ends or was told to stop.
    pub(crate) js_allowed: Cell<bool>,
    /// A finalizer of the kind that may not touch the heap runs ([`AddonState::as_basic`]).
    basic: Cell<bool>,
    /// The runtime was told to stop while JS ran below an addon. No JS code can catch that, and the addon does
    /// not see it: it goes on when the addon returns ([`into_module`](crate::call::into_module)).
    pub(crate) stopped: Cell<Option<Throw>>,
    /// The open handle scopes of all envs, innermost last. Single-threaded, never borrowed across
    /// addon or JS calls; accessed only in `abi/life.rs` (and debug assertions in `into_module`).
    pub(crate) scopes: UnsafeCell<Vec<Scope>>,
    /// Addon JS functions: power-of-2 hot table + cold weak/generation metadata.
    pub(crate) functions: FnTable,
    envs: RefCell<Vec<&'static Env>>,
    pub(crate) host: Rc<dyn Host>,
    pub(crate) names: Names,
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
    pub(crate) life: crate::life::Life,
    pub(crate) threads: crate::threads::Threads,
    /// Async contexts: what the runtime knows of each.
    pub(crate) contexts: RefCell<Slab<Option<Resource>>>,
    /// Open callback scopes: what each one puts back at its end.
    pub(crate) callback_scopes: RefCell<Slab<Option<GlobalId>>>,
}

/// Packed 8-byte open handle scope: everything from `top` on ends with it.
///
/// `meta` packs: low 20 bits = `number & 0xf_ffff` (tells this scope from an older one at the same
/// depth), bits 20..22 = escape state (`0` = plain, `1` = escapable open, `2` = escapable called).
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Scope {
    pub(crate) top: u32,
    meta: u32,
}

const _: () = assert!(size_of::<Scope>() == 8);

const SCOPE_NUMBER_MASK: u32 = 0xf_ffff;
const SCOPE_ESCAPE_SHIFT: u32 = 20;
const SCOPE_ESCAPE_NONE: u32 = 0;
const SCOPE_ESCAPE_OPEN: u32 = 1;
const SCOPE_ESCAPE_CALLED: u32 = 2;

impl Scope {
    #[inline(always)]
    pub(crate) fn new(top: u32, number: u32, escapable: bool) -> Scope {
        let esc = if escapable {
            SCOPE_ESCAPE_OPEN
        } else {
            SCOPE_ESCAPE_NONE
        };
        Scope {
            top,
            meta: (number & SCOPE_NUMBER_MASK) | (esc << SCOPE_ESCAPE_SHIFT),
        }
    }

    #[inline(always)]
    pub(crate) fn number(self) -> u32 {
        self.meta & SCOPE_NUMBER_MASK
    }

    #[inline(always)]
    pub(crate) fn is_escapable(self) -> bool {
        (self.meta >> SCOPE_ESCAPE_SHIFT) != SCOPE_ESCAPE_NONE
    }

    #[inline(always)]
    pub(crate) fn escape_state(self) -> Option<Escape> {
        match self.meta >> SCOPE_ESCAPE_SHIFT {
            SCOPE_ESCAPE_OPEN => Some(Escape::Open),
            SCOPE_ESCAPE_CALLED => Some(Escape::Called),
            _ => None,
        }
    }

    #[inline(always)]
    pub(crate) fn mark_escaped(&mut self) {
        self.meta = (self.meta & SCOPE_NUMBER_MASK) | (SCOPE_ESCAPE_CALLED << SCOPE_ESCAPE_SHIFT);
    }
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
    /// Cached handle-stack block pointer of `st`, cleared in [`AddonState::forget`].
    block: Cell<*const ()>,
    pub(crate) last_error: Cell<Status>,
    pub(crate) callback_scopes: Cell<u32>,
    /// The exception that an addon has not taken and that JS has not seen yet.
    pub(crate) pending: Cell<Option<GlobalId>>,
    pub(crate) version: i32,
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
        let block = cx.handle_block();
        let base = cx.handle_base();
        if block.is_null() || base == 0 {
            return Err(Fail::FULL);
        }
        let now = CURRENT.get();
        // SAFETY: CURRENT is NULL or the state that `of_runtime` leaked on this thread and `end` has not
        // taken back.
        if let Some(st) = unsafe { now.as_ref() }
            && st.base == base
            && st.block == block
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
            last: Cell::new(ptr::null()),
            block,
            base,
            info: Cell::new(ptr::null()),
            calls: Cell::new(0),
            scope_depth: Cell::new(0),
            scope_count: Cell::new(0),
            js_allowed: Cell::new(true),
            basic: Cell::new(false),
            stopped: Cell::new(None),
            scopes: UnsafeCell::new(Vec::new()),
            functions: FnTable::new(),
            envs: RefCell::default(),
            host,
            names,
            refs: RefCell::new(Slab::new(Kind::Ref)),
            deferred: RefCell::new(Slab::new(Kind::Deferred)),
            finalizers: RefCell::default(),
            drain_asked: Cell::new(false),
            order: Cell::new(0),
            brands: Cell::new(0),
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

    /// The state of the calling thread, if it belongs to the isolate of `cx`.
    #[inline]
    pub(crate) fn current_for<'a>(cx: &mut Cx<'_>) -> Option<&'a AddonState> {
        let st = AddonState::current()?;
        let block = cx.handle_block();
        (!block.is_null() && st.block == block).then_some(st)
    }

    /// Ends the state: no env of this runtime is valid any more.
    pub(crate) fn close(cx: &mut Cx<'_>) {
        let Some(st) = AddonState::current_for(cx) else {
            return;
        };
        st.functions.drop_weaks(cx);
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
            env.block.set(ptr::null());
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
            block: Cell::new(self.block),
            last_error: Cell::new(Status::OK),
            callback_scopes: Cell::new(0),
            pending: Cell::new(None),
            version,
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
        #[cfg(debug_assertions)]
        debug_assert_eq!(self.block, cx.handle_block());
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

    /// Reads handle `v` through the cached handle-stack block of this isolate (`None` if invalid).
    #[inline(always)]
    pub(crate) fn value_fast<'s>(&self, cx: &Cx<'s>, v: Value) -> Option<Local<'s>> {
        // SAFETY: `self.block` is the non-null `HandleBlock` of `cx`'s isolate (`of_runtime`).
        unsafe { cx.handle_get_at(self.block, v.addr()) }
    }

    /// Reads handle `v` through the cached handle-stack block of this isolate.
    #[inline(always)]
    pub(crate) fn value<'s>(&self, cx: &Cx<'s>, v: Value) -> Res<Local<'s>> {
        self.value_fast(cx, v).ok_or(Fail::ARG)
    }

    /// Fast-path handle push into committed capacity (zero calls; `None` if block needs to grow).
    #[inline(always)]
    pub(crate) fn handle_fast<'s>(
        &self,
        cx: &mut Cx<'s>,
        v: impl Into<Local<'s>>,
    ) -> Option<Value> {
        // SAFETY: `self.block` is the non-null `HandleBlock` of `cx`'s isolate (`of_runtime`).
        unsafe { cx.handle_push_at(self.block, v) }.map(ptr::without_provenance_mut)
    }

    /// Pushes `v` through the cached handle-stack block of this isolate, growing on demand.
    #[inline(always)]
    pub(crate) fn handle<'s>(&self, cx: &mut Cx<'s>, v: impl Into<Local<'s>>) -> Res<Value> {
        let v = v.into();
        match self.handle_fast(cx, v) {
            Some(h) => Ok(h),
            None => self.handle_grow(cx, v),
        }
    }

    #[cold]
    #[inline(never)]
    fn handle_grow<'s>(&self, cx: &mut Cx<'s>, v: Local<'s>) -> Res<Value> {
        let i = cx.handle_push(v).ok_or(Fail::FULL)?;
        Ok(self.address(i))
    }

    /// Reads the current handle-stack top through the cached block.
    #[inline(always)]
    pub(crate) fn handle_top(&self, cx: &Cx<'_>) -> u32 {
        // SAFETY: `self.block` is the non-null `HandleBlock` of `cx`'s isolate (`of_runtime`).
        unsafe { cx.handle_top_at(self.block) }
    }

    /// Cuts the handle stack back to `top` through the cached block.
    #[inline(always)]
    pub(crate) fn handle_cut(&self, cx: &mut Cx<'_>, top: u32) {
        // SAFETY: `self.block` is the non-null `HandleBlock` of `cx`'s isolate (`of_runtime`).
        unsafe { cx.handle_cut_at(self.block, top) };
    }

    /// Writes `v` into an active non-fixed slot `i` through the cached block.
    #[inline(always)]
    pub(crate) fn handle_set<'s>(&self, cx: &mut Cx<'s>, i: u32, v: impl Into<Local<'s>>) -> bool {
        // SAFETY: `self.block` is the non-null `HandleBlock` of `cx`'s isolate (`of_runtime`).
        unsafe { cx.handle_set_at(self.block, i, v) }
    }

    /// Bulk-pushes `this`, `args`, and optional `new_target` in one capacity check and `top` update.
    #[inline(always)]
    pub(crate) fn handle_push_call<'s>(
        &self,
        cx: &mut Cx<'s>,
        this: Local<'s>,
        args: Args<'s>,
        new_target: Option<Local<'s>>,
    ) -> Option<u32> {
        // SAFETY: `self.block` is the non-null `HandleBlock` of `cx`'s isolate (`of_runtime`).
        unsafe { cx.handle_push_call(self.block, this, args, new_target) }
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

/// Zero-call fast path of [`current`]: succeeds when `env` matches the single-entry `st.last`
/// cache and a live `Cx` is active. Leaf `napi_*` functions use this so their fast path has zero
/// calls and needs no stack frame or callee-saved register spills.
#[inline(always)]
pub(crate) fn current_fast<'a>(env: EnvPtr) -> Option<(&'a AddonState, &'a Env, &'a mut Cx<'a>)> {
    if env.is_null() {
        return None;
    }
    let st = AddonState::current()?;
    if !ptr::eq(env, st.last.get()) {
        return None;
    }
    // SAFETY: a pointer that is not NULL is the live `Cx` of `with_cx`.
    let cx = unsafe { st.cx.get().cast::<Cx<'a>>().as_mut()? };
    // SAFETY: `env` equals `st.last` (non-null), which is in `st.envs` and never freed.
    Some((st, unsafe { &*env }, cx))
}

/// Zero-call fast path of [`current_env`].
#[inline(always)]
pub(crate) fn current_env_fast<'a>(env: EnvPtr) -> Option<(&'a AddonState, &'a Env)> {
    if env.is_null() {
        return None;
    }
    let st = AddonState::current()?;
    if !ptr::eq(env, st.last.get()) {
        return None;
    }
    // SAFETY: `env` equals `st.last` (non-null), which is in `st.envs` and never freed.
    Some((st, unsafe { &*env }))
}

/// The state, env of `env`, and `Cx` of the running call, if `env` is one of the calling thread's
/// runtime and code of an addon runs for JS.
///
/// The `Cx` is the one that [`AddonState::with_cx`] has borrowed. Its owner is suspended inside the addon, so
/// nothing else uses it until this call returns; the functions of the C API never call each other.
#[inline(always)]
pub(crate) fn current<'a>(env: EnvPtr) -> Option<(&'a AddonState, &'a Env, &'a mut Cx<'a>)> {
    // Reject NULL once up front so `ptr::eq(env, st.last.get())` never matches a NULL `st.last`.
    if env.is_null() {
        return None;
    }
    let st = AddonState::current()?;
    if !ptr::eq(env, st.last.get()) && !current_slow(st, env) {
        return None;
    }
    // SAFETY: see above; a pointer that is not NULL is the live `Cx` of `with_cx`.
    let cx = unsafe { st.cx.get().cast::<Cx<'a>>().as_mut()? };
    // SAFETY: `env` equals `st.last` (non-null) or was found in `st.envs`, whose blocks are never freed.
    Some((st, unsafe { &*env }, cx))
}

#[cold]
#[inline(never)]
fn current_slow(st: &AddonState, env: EnvPtr) -> bool {
    if !st.finds(env) {
        return false;
    }
    if st.basic.get() {
        crate::call::heap_in_finalizer();
    }
    true
}

/// [`current`] for a function that a finalizer inside a GC may call (`node_api_basic_env`).
#[inline(always)]
pub(crate) fn current_basic<'a>(env: EnvPtr) -> Option<(&'a AddonState, &'a Env, &'a mut Cx<'a>)> {
    if env.is_null() {
        return None;
    }
    let st = AddonState::current()?;
    if !ptr::eq(env, st.last.get()) && !st.finds(env) {
        return None;
    }
    // SAFETY: as in `current`.
    let cx = unsafe { st.cx.get().cast::<Cx<'a>>().as_mut()? };
    // SAFETY: as in `current`.
    Some((st, unsafe { &*env }, cx))
}

/// The state and env of `env` for a function that needs no `Cx` (`node_api_basic_env`).
#[inline(always)]
pub(crate) fn current_env<'a>(env: EnvPtr) -> Option<(&'a AddonState, &'a Env)> {
    if env.is_null() {
        return None;
    }
    let st = AddonState::current()?;
    if !ptr::eq(env, st.last.get()) && !st.finds(env) {
        return None;
    }
    // SAFETY: as in `current`.
    Some((st, unsafe { &*env }))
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
        // SAFETY: `self.block` is the live `HandleBlock` of `self`'s isolate (validated by `current`).
        unsafe { cx.handle_get_at(self.block.get(), v.addr()) }.ok_or(Fail::ARG)
    }

    /// A handle for `v` in the innermost scope.
    #[inline(always)]
    pub(crate) fn handle<'s>(&self, cx: &mut Cx<'s>, v: impl Into<Local<'s>>) -> Res<Value> {
        let v = v.into();
        // SAFETY: `self.block` is the live `HandleBlock` of `self`'s isolate (validated by `current`).
        match unsafe { cx.handle_push_at(self.block.get(), v) } {
            Some(addr) => Ok(ptr::without_provenance_mut(addr)),
            None => self.st().handle_grow(cx, v),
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
    #[inline(always)]
    pub(crate) fn object<'s>(&self, cx: &mut Cx<'s>, v: Value) -> Res<Local<'s, JsObject>> {
        let v = self.value(cx, v)?;
        match v.as_object() {
            Some(o) => Ok(o),
            None => to_object_slow(cx, v),
        }
    }

    /// CHECK_TO_FUNCTION of node.
    #[inline(always)]
    pub(crate) fn function<'s>(&self, cx: &Cx<'s>, v: Value) -> Res<Local<'s, JsFunction>> {
        self.value(cx, v)?.as_function().ok_or(Fail::ARG)
    }

    /// The private name `g` of [`Names`].
    pub(crate) fn private<'s>(&self, cx: &Cx<'s>, g: GlobalId) -> Res<Local<'s, JsKey>> {
        cx.global_value(g)
            .and_then(|v| cx.as_key(v))
            .ok_or(Fail::FULL)
    }

    /// Cold path of NAPI_PREAMBLE: records and returns the refusal status when an exception is
    /// pending or JS is no longer allowed to run.
    #[cold]
    #[inline(never)]
    pub(crate) fn refused(&self, st: &AddonState) -> Status {
        let s = if self.pending.get().is_some() {
            Status::PENDING_EXCEPTION
        } else {
            debug_assert!(!st.js_allowed.get());
            if self.version >= 10 {
                Status::CANNOT_RUN_JS
            } else {
                Status::PENDING_EXCEPTION
            }
        };
        self.last_error.set(s);
        s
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

    /// Takes the pending exception, avoiding a write and global lookup on the common `None` path.
    #[inline(always)]
    pub(crate) fn take_pending<'s>(&self, cx: &mut Cx<'s>) -> Option<Local<'s>> {
        self.pending.get()?;
        self.take_pending_slow(cx)
    }

    #[cold]
    #[inline(never)]
    fn take_pending_slow<'s>(&self, cx: &mut Cx<'s>) -> Option<Local<'s>> {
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

#[cold]
#[inline(never)]
fn to_object_slow<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> Res<Local<'s, JsObject>> {
    cx.to_object(v)
        .map_err(Fail::threw(Status::OBJECT_EXPECTED))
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
