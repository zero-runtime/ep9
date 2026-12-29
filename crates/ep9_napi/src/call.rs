//! The two borders: JS calls an addon ([`trampoline`]), and an addon calls ep9 ([`js`], [`plain`],
//! [`basic`]).
//!
//! ```text
//!  JS ──► trampoline (a HostFn)                                     addon
//!          handles: this, arguments                 ┐
//!          into_module: Cx, clean last error        ├──► cb(env, info) ──► napi_xxx(env, ...)
//!          FP state back, scope counts, exception   ┘                        js / plain / basic:
//!          cut the handles; the value, or throw                              env and Cx of the thread,
//!                                                                            the body, the status
//! ```

use core::cell::{RefCell, UnsafeCell};
use core::ffi::c_void;
use core::ptr;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use ep9_vm::{Args, Cx, IntrinsicId, JsFunction, JsResult, Local, WeakId};

use crate::env::{self, AddonState, Env};
use crate::fail::{Fail, Res};
use crate::fp;
use crate::slab::{Kind, NUMBER_BITS, SlabId};
use crate::types::{CCallback, Data, EnvPtr, InfoPtr, Status, Value};

const BRAND_NONE: u8 = 0;
const BRAND_MAKES: u8 = 1;
const BRAND_WANTS: u8 = 2;

/// Compact `Local::int32` token layout for [`FnTable`]: low 20 bits = slot index (up to 1,048,576
/// live addon functions per isolate), high 12 bits = non-zero `state_tag` (`1..=4095`), unique per
/// `AddonState` and never modified by slot reuse. States above 4,095 (`state_tag == 0`) and slots
/// at or above `1 << 20` use a process-unique monotonic `f64` token (`>= 2^32`, disjoint from
/// `Local::int32`).
const FN_INDEX_BITS: u32 = 20;
const FN_INDEX_MASK: u32 = (1 << FN_INDEX_BITS) - 1;
const FN_TAGS: u64 = (1 << (32 - FN_INDEX_BITS)) - 1;
const FN_SEQ_MAX: u64 = (1u64 << NUMBER_BITS) - 1;
/// Base offset added to slow `f64` tokens so every slow token is `> i32::MAX` (never encoded as
/// `Local::int32`) while staying exact in IEEE-754 `f64` (`(1 << 32) + FN_SEQ_MAX < (1 << 53)`).
const FN_SLOW_BASE: u64 = 1u64 << 32;

/// Process-wide monotonic state counter (`1, 2, ...`): the first `FN_TAGS` (4,095) states get a
/// unique non-zero 12-bit `state_tag`; later states get `state_tag == 0` and use slow `f64` tokens.
static NEXT_STATE_ID: AtomicU64 = AtomicU64::new(0);

/// Process-wide monotonic callback identity (`1..=FN_SEQ_MAX`) used for every weak cleanup key and
/// every slow `f64` token, so neither stale JS functions nor dead weaks from a forgotten state can
/// ever collide with a later state.
static NEXT_FN_SEQ: AtomicU64 = AtomicU64::new(0);

/// Hot 32-byte record read on every call through [`trampoline`]. Power-of-2 size so indexing is a
/// single shift (`shl 5`), with no multiply and no cold `WeakId` / sequence fields on the hot line.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct HotFn {
    /// `None` marks a vacant slot.
    pub(crate) env: Option<&'static Env>,
    pub(crate) callback: CCallback,
    pub(crate) data: Data,
    pub(crate) brand: i32,
    pub(crate) brand_kind: u8,
}

const _: () = assert!(size_of::<HotFn>() == 32);

/// Cold per-slot metadata touched only at function creation (`new_function`), GC death
/// (`refs::take_dead`), teardown (`drop_weaks`), or slow lookup.
struct FnMeta {
    seq: u64,
    weak: Option<WeakId>,
}

struct FnMetaTable {
    entries: Vec<FnMeta>,
    free: Vec<u32>,
    by_seq: HashMap<u64, u32>,
}

/// Table of addon JS functions belonging to one [`AddonState`].
///
/// `hot` and `state_tag` sit first (`#[repr(C)]`) in an `UnsafeCell<Vec<HotFn>>` so `trampoline`
/// validates the state tag and reads slot fields directly without a `RefCell` borrow flag write or
/// branch. `AddonState` is single-threaded (`!Send + !Sync`), and neither lookup nor
/// `insert`/`remove` invokes user code while borrowing `hot`.
#[repr(C)]
pub(crate) struct FnTable {
    hot: UnsafeCell<Vec<HotFn>>,
    /// Unique `1..=4095` tag for the first 4,095 states; `0` for states above 4,095 (rejects every
    /// `int32` token, since every `int32` token carries a non-zero `state_tag`).
    state_tag: u32,
    meta: RefCell<FnMetaTable>,
}

impl FnTable {
    pub(crate) fn new() -> FnTable {
        let state_id = NEXT_STATE_ID.fetch_add(1, Ordering::Relaxed) + 1;
        let state_tag = if state_id <= FN_TAGS {
            state_id as u32
        } else {
            0
        };
        Self::with_state_tag(state_tag)
    }

    fn with_state_tag(state_tag: u32) -> FnTable {
        FnTable {
            hot: UnsafeCell::new(Vec::new()),
            state_tag,
            meta: RefCell::new(FnMetaTable {
                entries: Vec::new(),
                free: Vec::new(),
                by_seq: HashMap::new(),
            }),
        }
    }

    #[cfg(test)]
    pub(crate) fn new_slow_for_test() -> FnTable {
        Self::with_state_tag(0)
    }

    pub(crate) fn insert<'s>(
        &self,
        env: &'static Env,
        callback: CCallback,
        data: Data,
        brand: ClassBrand,
    ) -> Option<(SlabId, Local<'s>)> {
        let seq = NEXT_FN_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
        if seq > FN_SEQ_MAX {
            return None;
        }
        let (brand_kind, brand_id) = match brand {
            ClassBrand::None => (BRAND_NONE, 0),
            ClassBrand::Makes(b) => (BRAND_MAKES, b),
            ClassBrand::Wants(b) => (BRAND_WANTS, b),
        };
        let mut meta = self.meta.borrow_mut();
        // SAFETY: single-threaded runtime; no other reference to `self.hot` exists during this
        // non-reentrant mutation.
        let hot = unsafe { &mut *self.hot.get() };
        let idx = if let Some(i) = meta.free.pop() {
            let idx = i as usize;
            let m = meta.entries.get_mut(idx)?;
            let h = hot.get_mut(idx)?;
            *h = HotFn {
                env: Some(env),
                callback,
                data,
                brand: brand_id,
                brand_kind,
            };
            m.seq = seq;
            m.weak = None;
            idx
        } else {
            let i = u32::try_from(hot.len()).ok()?;
            let idx = i as usize;
            hot.push(HotFn {
                env: Some(env),
                callback,
                data,
                brand: brand_id,
                brand_kind,
            });
            meta.entries.push(FnMeta { seq, weak: None });
            idx
        };
        meta.by_seq.insert(seq, idx as u32);
        let id = Kind::Function.prefix() | seq;
        let token = if self.state_tag != 0 && idx <= FN_INDEX_MASK as usize {
            let packed = (self.state_tag << FN_INDEX_BITS) | (idx as u32);
            Local::int32(packed as i32)
        } else {
            Local::number((FN_SLOW_BASE + seq) as f64)
        };
        Some((id, token))
    }

    pub(crate) fn set_weak(&self, id: SlabId, weak: WeakId) {
        if (id >> NUMBER_BITS) != Kind::Function as u64 {
            return;
        }
        let seq = id & FN_SEQ_MAX;
        let mut meta = self.meta.borrow_mut();
        if let Some(&idx) = meta.by_seq.get(&seq)
            && let Some(m) = meta.entries.get_mut(idx as usize)
            && m.seq == seq
        {
            m.weak = Some(weak);
        }
    }

    #[cfg(test)]
    #[inline(always)]
    pub(crate) fn get_by_token(&self, data: Local<'_>) -> Option<HotFn> {
        match data.as_int32() {
            Some(packed) => {
                let raw = packed as u32;
                if (raw >> FN_INDEX_BITS) != self.state_tag {
                    return None;
                }
                let idx = (raw & FN_INDEX_MASK) as usize;
                self.get_fast(idx)
            }
            None => self.get_slow(data),
        }
    }

    #[cfg(test)]
    #[inline(always)]
    fn get_fast(&self, idx: usize) -> Option<HotFn> {
        // SAFETY: single-threaded runtime; no `&mut` borrow of `self.hot` is active while this
        // non-reentrant copy runs.
        let hot = unsafe { &*self.hot.get() };
        let f = *hot.get(idx)?;
        f.env.is_some().then_some(f)
    }

    #[cold]
    #[inline(never)]
    fn get_slow(&self, data: Local<'_>) -> Option<HotFn> {
        let n = data.as_number()?;
        if !n.is_finite() || n.fract() != 0.0 || n < FN_SLOW_BASE as f64 {
            return None;
        }
        let raw = n as u64;
        let seq = raw.checked_sub(FN_SLOW_BASE)?;
        if seq == 0 || seq > FN_SEQ_MAX {
            return None;
        }
        let meta = self.meta.borrow();
        let idx = *meta.by_seq.get(&seq)? as usize;
        let m = meta.entries.get(idx)?;
        if m.seq != seq {
            return None;
        }
        // SAFETY: single-threaded runtime; no `&mut` borrow of `self.hot` is active here.
        let hot = unsafe { &*self.hot.get() };
        let f = *hot.get(idx)?;
        f.env.is_some().then_some(f)
    }

    pub(crate) fn remove(&self, id: SlabId) -> Option<WeakId> {
        if (id >> NUMBER_BITS) != Kind::Function as u64 {
            return None;
        }
        let seq = id & FN_SEQ_MAX;
        let mut meta = self.meta.borrow_mut();
        let idx = meta.by_seq.remove(&seq)? as usize;
        let m = meta.entries.get_mut(idx)?;
        if m.seq != seq {
            return None;
        }
        // SAFETY: single-threaded runtime; no other reference to `self.hot` exists during this
        // non-reentrant mutation.
        let hot = unsafe { &mut *self.hot.get() };
        let h = hot.get_mut(idx)?;
        h.env?;
        h.env = None;
        m.seq = 0;
        let weak = m.weak.take();
        meta.free.push(idx as u32);
        weak
    }

    /// Drops all remaining VM weak handles on normal isolate shutdown (`AddonState::close`).
    pub(crate) fn drop_weaks(&self, cx: &mut Cx<'_>) {
        let mut meta = self.meta.borrow_mut();
        for m in &mut meta.entries {
            if let Some(w) = m.weak.take() {
                cx.drop_weak(w);
            }
        }
        meta.by_seq.clear();
    }
}

/// The `v8::Signature` of node: a method of a class of `napi_define_class` takes only instances that the
/// constructor of the class made.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClassBrand {
    None,
    /// The constructor of a class with methods: its instances get the brand.
    Makes(i32),
    /// A method of that class.
    Wants(i32),
}

/// What `napi_callback_info` leads to: the running call. It is on the stack of [`trampoline`].
pub(crate) struct CallInfo {
    outer: *const CallInfo,
    /// What the addon has in the place of an address, which an older call can have had: 1, 2, 3, ... (no id of a
    /// table is that small, `slab.rs`).
    number: usize,
    pub(crate) this: Value,
    /// The handle of argument 0; the others follow.
    pub(crate) first: Value,
    pub(crate) argc: usize,
    pub(crate) new_target: Value,
    pub(crate) data: Data,
}

/// Zero-call fast path of [`call_info`]: matches the innermost running callback.
#[inline(always)]
pub(crate) fn call_info_fast(st: &AddonState, info: InfoPtr) -> Option<&CallInfo> {
    let at = st.info.get();
    // SAFETY: `at` is NULL or points to the innermost live `CallInfo` on `trampoline`'s stack.
    let c = unsafe { at.as_ref() }?;
    (c.number == info.addr()).then_some(c)
}

/// The running call that `info` names, if it is one: a call that returned is not in the list.
#[inline(always)]
pub(crate) fn call_info(st: &AddonState, info: InfoPtr) -> Res<&CallInfo> {
    let at = st.info.get();
    // SAFETY: the list holds the calls that run now, innermost first; each is on the stack of its
    // `trampoline`, which waits for the addon.
    if let Some(c) = unsafe { at.as_ref() } {
        if c.number == info.addr() {
            return Ok(c);
        }
        return call_info_outer(c.outer, info.addr());
    }
    Err(Fail::ARG)
}

#[cold]
#[inline(never)]
fn call_info_outer<'a>(mut at: *const CallInfo, want: usize) -> Res<&'a CallInfo> {
    // SAFETY: as in `call_info`.
    while let Some(c) = unsafe { at.as_ref() } {
        if c.number == want {
            return Ok(c);
        }
        at = c.outer;
    }
    Err(Fail::ARG)
}

/// A new JS function that runs `callback`. GC point.
pub(crate) fn new_function<'s>(
    cx: &mut Cx<'s>,
    env: &'static Env,
    callback: CCallback,
    data: Data,
    brand: ClassBrand,
) -> Res<Local<'s, JsFunction>> {
    let st = env.st();
    let (id, token) = st
        .functions
        .insert(env, callback, data, brand)
        .ok_or(Fail::FULL)?;
    // GC point: an int32 or number token needs no root.
    let f = cx.new_host_function(trampoline, token);
    let weak = cx.new_weak(f, id);
    st.functions.set_weak(id, weak);
    Ok(f)
}

#[cold]
#[inline(never)]
fn addon_ended(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    cx.throw_type_error("The addon of this function has ended")
}

#[cold]
#[inline(never)]
fn stack_full(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    cx.throw_range_error("Maximum call stack size exceeded")
}

/// The `[[Call]]` and the `[[Construct]]` of every function of an addon.
///
/// Every VM entry point that calls a `HostFn` (`call_host`, `call_host_from_bytecode`, `run_host`)
/// checks `Runtime::native_stack_ok()` immediately before calling `trampoline`, so `trampoline`
/// does not repeat `cx.check_native_stack()`.
fn trampoline<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(st) = AddonState::current() else {
        return Err(addon_ended(cx));
    };
    let token = cx.closure_data(args.callee());
    let Some(packed) = token.as_int32() else {
        return trampoline_slow(cx, st, token, this, args, new_target);
    };
    let raw = packed as u32;
    if (raw >> FN_INDEX_BITS) != st.functions.state_tag {
        return Err(addon_ended(cx));
    }
    let idx = (raw & FN_INDEX_MASK) as usize;
    let (env, callback, data, brand, brand_kind) = {
        // SAFETY: single-threaded runtime; no `&mut` borrow of `hot` exists while reading this slot.
        let hot = unsafe { &*st.functions.hot.get() };
        let Some(h) = hot.get(idx) else {
            return Err(addon_ended(cx));
        };
        let Some(env) = h.env else {
            return Err(addon_ended(cx));
        };
        (env, h.callback, h.data, h.brand, h.brand_kind)
    };
    if args.is_construct_call() {
        return trampoline_construct(
            cx, st, env, callback, data, brand, brand_kind, args, new_target,
        );
    }
    run_trampoline::<false>(
        cx, st, env, callback, data, brand, brand_kind, this, args, new_target,
    )
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn trampoline_construct<'s>(
    cx: &mut Cx<'s>,
    st: &AddonState,
    env: &'static Env,
    callback: CCallback,
    data: Data,
    brand: i32,
    brand_kind: u8,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    run_trampoline::<true>(
        cx,
        st,
        env,
        callback,
        data,
        brand,
        brand_kind,
        Local::undefined(),
        args,
        new_target,
    )
}

#[cold]
#[inline(never)]
fn trampoline_slow<'s>(
    cx: &mut Cx<'s>,
    st: &AddonState,
    token: Local<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(f) = st.functions.get_slow(token) else {
        return Err(addon_ended(cx));
    };
    let Some(env) = f.env else {
        return Err(addon_ended(cx));
    };
    if args.is_construct_call() {
        run_trampoline::<true>(
            cx,
            st,
            env,
            f.callback,
            f.data,
            f.brand,
            f.brand_kind,
            this,
            args,
            new_target,
        )
    } else {
        run_trampoline::<false>(
            cx,
            st,
            env,
            f.callback,
            f.data,
            f.brand,
            f.brand_kind,
            this,
            args,
            new_target,
        )
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn run_trampoline<'s, const CONSTRUCT: bool>(
    cx: &mut Cx<'s>,
    st: &AddonState,
    env: &'static Env,
    callback: CCallback,
    data: Data,
    brand: i32,
    brand_kind: u8,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = if CONSTRUCT {
        instance(cx, st, env, brand_kind, brand, new_target)?
    } else {
        receiver(cx, st, env, brand_kind, brand, this)?
    };
    let Some(first) = st.handle_push_call(cx, this, args, CONSTRUCT.then_some(new_target)) else {
        return Err(stack_full(cx));
    };
    let argc = args.len();
    let top = first - 1;
    let number = st.calls.get() + 1;
    st.calls.set(number);
    let info = CallInfo {
        outer: st.info.get(),
        number,
        this: st.address(top),
        first: st.address(first),
        argc,
        new_target: if CONSTRUCT {
            st.address(first + argc as u32)
        } else {
            ptr::null_mut()
        },
        data,
    };
    st.info.set(&raw const info);
    let done = into_module_st(cx, st, env, |env| {
        // SAFETY: the function pointer that the addon gave for this function, called as the C API says:
        // on the thread of the env, with the env and the number of the call.
        unsafe { callback(env, ptr::without_provenance_mut(number)) }
    });
    st.info.set(info.outer);
    match done {
        Ok((result, None)) => {
            // A handle that is none gives undefined, as NULL does.
            let value = if result.is_null() {
                Local::undefined()
            } else {
                st.value(cx, result).unwrap_or(Local::undefined())
            };
            st.handle_cut(cx, top);
            Ok(if CONSTRUCT && !value.is_object() {
                this
            } else {
                value
            })
        }
        other => {
            st.handle_cut(cx, top);
            finish_trampoline_slow(cx, other)
        }
    }
}

#[cold]
#[inline(never)]
fn finish_trampoline_slow<'s>(
    cx: &mut Cx<'s>,
    done: JsResult<(Value, Option<Local<'s>>)>,
) -> JsResult<Local<'s>> {
    let (_, thrown) = done?;
    match thrown {
        Some(e) => Err(cx.throw(e)),
        None => Ok(Local::undefined()),
    }
}

/// `this` of a call, as node gives it: a function of an addon is not strict, and a method of a class
/// takes an instance only.
#[inline(always)]
fn receiver<'s>(
    cx: &mut Cx<'s>,
    st: &AddonState,
    env: &Env,
    brand_kind: u8,
    brand: i32,
    this: Local<'s>,
) -> JsResult<Local<'s>> {
    if brand_kind == BRAND_WANTS {
        return check_brand(cx, st, env, brand, this);
    }
    if this.is_object() {
        Ok(this)
    } else if this.is_undefined_or_null() {
        Ok(cx.global().into())
    } else {
        receiver_to_object(cx, this)
    }
}

#[cold]
#[inline(never)]
fn check_brand<'s>(
    cx: &mut Cx<'s>,
    st: &AddonState,
    env: &Env,
    brand: i32,
    this: Local<'s>,
) -> JsResult<Local<'s>> {
    let has = env
        .private(cx, st.names.brand)
        .ok()
        .and_then(|k| cx.private_get(this, k));
    if has.and_then(|v| v.as_int32()) != Some(brand) {
        return Err(cx.throw_type_error("Illegal invocation"));
    }
    Ok(this)
}

#[cold]
#[inline(never)]
fn receiver_to_object<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> JsResult<Local<'s>> {
    cx.to_object(this).map(Into::into)
}

/// `this` of a construct call: a new object with the prototype of new.target. GC point; it can run JS (a
/// getter of `prototype`).
#[cold]
#[inline(never)]
fn instance<'s>(
    cx: &mut Cx<'s>,
    st: &AddonState,
    env: &Env,
    brand_kind: u8,
    brand: i32,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = new_target.as_object() else {
        return Err(cx.throw_type_error("Illegal constructor"));
    };
    let brand = if brand_kind == BRAND_MAKES {
        env.private(cx, st.names.brand).ok().map(|k| (k, brand))
    } else {
        None
    };
    if let Some((key, brand)) = brand {
        let proto = cx.get_prototype_from_constructor(target, IntrinsicId::ObjectPrototype)?;
        let o = cx.new_private_object(proto, key, Local::int32(brand));
        return Ok(o.into());
    }
    let o = cx.ordinary_create_from_constructor(target, IntrinsicId::ObjectPrototype)?;
    Ok(o.into())
}

/// CallIntoModule of node: runs `f`, code of the addon of `env`, and gives its result and the exception
/// that it left behind. `Err`: the runtime was told to stop meanwhile. The caller owns the handles that `f`
/// makes ([`Cx::handle_cut`]).
#[inline]
pub(crate) fn into_module<'s, R>(
    cx: &mut Cx<'s>,
    env: &Env,
    f: impl FnOnce(EnvPtr) -> R,
) -> JsResult<(R, Option<Local<'s>>)> {
    into_module_st(cx, env.st(), env, f)
}

#[inline(always)]
fn into_module_st<'s, R>(
    cx: &mut Cx<'s>,
    st: &AddonState,
    env: &Env,
    f: impl FnOnce(EnvPtr) -> R,
) -> JsResult<(R, Option<Local<'s>>)> {
    let scopes = st.scope_depth.get();
    // SAFETY: single-threaded runtime; `scopes` is not mutably borrowed here.
    debug_assert_eq!(scopes as usize, unsafe { (*st.scopes.get()).len() });
    let callback_scopes = env.callback_scopes.get();
    env.last_error.set(Status::OK);
    // No borrow of a table of the state is held here: the addon calls back in.
    let r = st.with_cx(cx, || f(env.as_ptr()));
    fp::restore();
    // SAFETY: single-threaded runtime; `scopes` is not mutably borrowed here.
    debug_assert_eq!(st.scope_depth.get() as usize, unsafe {
        (*st.scopes.get()).len()
    });
    if st.scope_depth.get() != scopes || env.callback_scopes.get() != callback_scopes {
        scope_mismatch(st.scope_depth.get() != scopes);
    }
    let thrown = env.take_pending(cx);
    if st.stopped.get().is_some() {
        return Err(st.stopped.take().unwrap_or(ep9_vm::Throw));
    }
    Ok((r, thrown))
}

#[cold]
#[inline(never)]
fn scope_mismatch(handle_scope: bool) -> ! {
    if handle_scope {
        assertion("(open_handle_scopes) == (open_handle_scopes_before)");
    }
    assertion("(open_callback_scopes) == (open_callback_scopes_before)");
}

/// Runs `f`, code of an addon. An exception of C++ or a panic of Rust that leaves it must not go through the
/// frames of ep9 and of JS, so it ends the process (node: `std::terminate`).
#[inline(always)]
pub(crate) fn guarded<R>(f: impl FnOnce() -> R) -> R {
    struct Unwinds;
    impl Drop for Unwinds {
        fn drop(&mut self) {
            assertion("an exception left a function of an addon");
        }
    }
    let unwinds = Unwinds;
    let r = f();
    core::mem::forget(unwinds);
    r
}

/// node's end of the program for a finalizer of the experimental version that uses the heap.
#[cold]
#[inline(never)]
pub(crate) fn heap_in_finalizer() -> ! {
    eprintln!(
        "FATAL ERROR:  Finalizer is calling a function that may affect GC state.\n\
         The finalizers are run directly from GC and must not affect GC state.\n\
         Use `node_api_post_finalizer` from inside of the finalizer to work around this issue.\n\
         It schedules the call as a new task in the event loop."
    );
    abort()
}

/// The end of the process as `node::Abort` does it: SIGABRT, or the status 134 on Windows.
pub(crate) fn abort() -> ! {
    #[cfg(windows)]
    crate::loader::end_process(134);
    #[cfg(not(windows))]
    std::process::abort()
}

/// Ends the process as a failed CHECK of node does: the addon broke a rule after which nothing is sure.
#[cold]
#[inline(never)]
fn assertion(text: &str) -> ! {
    eprintln!(
        "\n\n  #  ep9[{}]: Node-API\n  #  Assertion failed: {text}\n",
        std::process::id()
    );
    abort()
}

/// A function of the C API with node's NAPI_PREAMBLE: it does nothing while an exception is pending or
/// JS cannot run.
#[inline(always)]
pub(crate) fn js(env: EnvPtr, f: impl for<'s> FnOnce(&mut Cx<'s>, &'static Env) -> Res) -> Status {
    let Some((st, env, cx)) = env::current::<'static>(env) else {
        return Status::INVALID_ARG;
    };
    if env.pending.get().is_some() || !st.js_allowed.get() {
        return env.refused(st);
    }
    let theirs = fp::enter();
    let s = finish(env, cx, f);
    fp::leave(theirs);
    s
}

/// A function of the C API that works in every state of the env (node: no preamble).
#[inline(always)]
pub(crate) fn plain(
    env: EnvPtr,
    f: impl for<'s> FnOnce(&mut Cx<'s>, &'static Env) -> Res,
) -> Status {
    match env::current::<'static>(env) {
        Some((_, env, cx)) => finish(env, cx, f),
        None => Status::INVALID_ARG,
    }
}

/// [`plain`] that also passes the already-loaded `&AddonState` so hot leaf functions avoid
/// reloading `env.st()`.
#[inline(always)]
pub(crate) fn plain_st(
    env: EnvPtr,
    f: impl for<'s> FnOnce(&mut Cx<'s>, &'static AddonState, &'static Env) -> Res,
) -> Status {
    match env::current::<'static>(env) {
        Some((st, env, cx)) => {
            env.last_error.set(Status::OK);
            match f(cx, st, env) {
                Ok(()) => Status::OK,
                Err(e) => env.failed(cx, e),
            }
        }
        None => Status::INVALID_ARG,
    }
}

/// [`plain`] for a function that every finalizer may call.
#[inline(always)]
pub(crate) fn basic_cx(
    env: EnvPtr,
    f: impl for<'s> FnOnce(&mut Cx<'s>, &'static Env) -> Res,
) -> Status {
    match env::current_basic::<'static>(env) {
        Some((_, env, cx)) => finish(env, cx, f),
        None => Status::INVALID_ARG,
    }
}

#[inline(always)]
fn finish(
    env: &'static Env,
    cx: &mut Cx<'static>,
    f: impl for<'s> FnOnce(&mut Cx<'s>, &'static Env) -> Res,
) -> Status {
    env.last_error.set(Status::OK);
    match f(cx, env) {
        Ok(()) => Status::OK,
        Err(e) => env.failed(cx, e),
    }
}

/// A function of the C API that touches no value (`node_api_basic_env`): it needs only the env.
#[inline(always)]
pub(crate) fn basic(env: EnvPtr, f: impl FnOnce(&'static Env) -> Res) -> Status {
    let Some((_, env)) = env::current_env::<'static>(env) else {
        return Status::INVALID_ARG;
    };
    env.last_error.set(Status::OK);
    match f(env) {
        Ok(()) => Status::OK,
        Err(e) => basic_failed(env, e),
    }
}

/// [`basic`] that also passes the already-loaded `&AddonState`.
#[inline(always)]
pub(crate) fn basic_st(
    env: EnvPtr,
    f: impl FnOnce(&'static AddonState, &'static Env) -> Res,
) -> Status {
    let Some((st, env)) = env::current_env::<'static>(env) else {
        return Status::INVALID_ARG;
    };
    env.last_error.set(Status::OK);
    match f(st, env) {
        Ok(()) => Status::OK,
        Err(e) => basic_failed(env, e),
    }
}

#[cold]
#[inline(never)]
fn basic_failed(env: &Env, e: Fail) -> Status {
    match e {
        Fail::Silent(s) => s,
        Fail::Status(s) | Fail::Threw(_, s) => {
            env.last_error.set(s);
            s
        }
    }
}

const _: () = assert!(size_of::<*mut c_void>() == 8);
