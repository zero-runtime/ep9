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

use core::ffi::c_void;
use core::ptr;

use ep9_vm::{Args, Cx, IntrinsicId, JsFunction, JsResult, Local, WeakId};

use crate::env::{self, AddonState, Env};
use crate::fail::{Fail, Res};
use crate::fp;
use crate::slab::{Kind, id_of, number_of};
use crate::types::{CCallback, Data, EnvPtr, InfoPtr, Status, Value};

/// A function of an addon: what the closure of a JS function leads to.
#[derive(Clone, Copy)]
pub(crate) struct NativeFn {
    pub(crate) env: &'static Env,
    pub(crate) callback: CCallback,
    pub(crate) data: Data,
    pub(crate) brand: ClassBrand,
    /// Ends the record when the JS function dies.
    pub(crate) weak: Option<WeakId>,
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
    first: Value,
    pub(crate) argc: usize,
    pub(crate) new_target: Value,
    pub(crate) data: Data,
}

impl CallInfo {
    pub(crate) fn arg(&self, i: usize) -> Value {
        self.first.wrapping_byte_add(8 * i)
    }
}

/// The running call that `info` names, if it is one: a call that returned is not in the list.
pub(crate) fn call_info(env: &Env, info: InfoPtr) -> Res<&CallInfo> {
    let mut at = env.st().info.get();
    // SAFETY: the list holds the calls that run now, innermost first; each is on the stack of its
    // `trampoline`, which waits for the addon.
    while let Some(c) = unsafe { at.as_ref() } {
        if c.number == info.addr() {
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
    let record = NativeFn {
        env,
        callback,
        data,
        brand,
        weak: None,
    };
    let id = st.functions.borrow_mut().insert(record).ok_or(Fail::FULL)?;
    // GC point: a number needs no root.
    let f = cx.new_host_function(trampoline, Local::number(number_of(id)));
    let weak = cx.new_weak(f, id);
    if let Some(r) = st.functions.borrow_mut().get_mut(id) {
        r.weak = Some(weak);
    }
    Ok(f)
}

/// The `[[Call]]` and the `[[Construct]]` of every function of an addon.
fn trampoline<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let id = cx.closure_data(args.callee()).as_number().unwrap_or(0.0);
    let record = AddonState::current().and_then(|st| {
        let f = *st.functions.borrow().get(id_of(Kind::Function, id))?;
        Some((st, f))
    });
    let Some((st, f)) = record else {
        // The runtime has ended its addons: nothing of theirs may run.
        return Err(cx.throw_type_error("The addon of this function has ended"));
    };
    cx.check_native_stack()?;
    let this = match args.is_construct_call() {
        true => instance(cx, st, &f, new_target)?,
        false => receiver(cx, st, &f, this)?,
    };
    let top = cx.handle_top();
    let r = invoke(cx, st, &f, this, args, new_target);
    cx.handle_cut(top);
    r
}

/// `this` of a call, as node gives it: a function of an addon is not strict, and a method of a class
/// takes an instance only.
#[inline]
fn receiver<'s>(
    cx: &mut Cx<'s>,
    st: &AddonState,
    f: &NativeFn,
    this: Local<'s>,
) -> JsResult<Local<'s>> {
    if let ClassBrand::Wants(brand) = f.brand {
        let has = f
            .env
            .private(cx, st.names.brand)
            .ok()
            .and_then(|k| cx.private_get(this, k));
        if has.and_then(|v| v.as_int32()) != Some(brand) {
            return Err(cx.throw_type_error("Illegal invocation"));
        }
        return Ok(this);
    }
    if this.is_object() {
        Ok(this)
    } else if this.is_undefined_or_null() {
        Ok(cx.global().into())
    } else {
        cx.to_object(this).map(Into::into)
    }
}

/// `this` of a construct call: a new object with the prototype of new.target. GC point; it can run JS (a
/// getter of `prototype`).
fn instance<'s>(
    cx: &mut Cx<'s>,
    st: &AddonState,
    f: &NativeFn,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = new_target.as_object() else {
        return Err(cx.throw_type_error("Illegal constructor"));
    };
    let brand = match f.brand {
        ClassBrand::Makes(b) => f.env.private(cx, st.names.brand).ok().map(|k| (k, b)),
        _ => None,
    };
    if let Some((key, brand)) = brand {
        let proto = cx.get_prototype_from_constructor(target, IntrinsicId::ObjectPrototype)?;
        let o = cx.new_private_object(proto, key, Local::int32(brand));
        return Ok(o.into());
    }
    let o = cx.ordinary_create_from_constructor(target, IntrinsicId::ObjectPrototype)?;
    Ok(o.into())
}

fn invoke<'s>(
    cx: &mut Cx<'s>,
    st: &AddonState,
    f: &NativeFn,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let argc = args.len();
    let mut place = cx.handle_push(this);
    let first = cx.handle_top();
    for i in 0..argc {
        place = place.and(cx.handle_push(args.get(i)));
    }
    let construct = args.is_construct_call();
    if construct {
        place = place.and(cx.handle_push(new_target));
    }
    if place.is_none() {
        return Err(cx.throw_range_error("Maximum call stack size exceeded"));
    }
    let number = st.calls.get() + 1;
    st.calls.set(number);
    let info = CallInfo {
        outer: st.info.get(),
        number,
        this: st.address(first - 1),
        first: st.address(first),
        argc,
        new_target: match construct {
            true => st.address(first + argc as u32),
            false => ptr::null_mut(),
        },
        data: f.data,
    };
    st.info.set(&raw const info);
    let callback = f.callback;
    let done = into_module(cx, f.env, |env| {
        // SAFETY: the function pointer that the addon gave for this function, called as the C API says:
        // on the thread of the env, with the env and the number of the call.
        unsafe { callback(env, ptr::without_provenance_mut(number)) }
    });
    st.info.set(info.outer);
    let (result, thrown) = done?;
    if let Some(e) = thrown {
        return Err(cx.throw(e));
    }
    // A handle that is none gives undefined, as NULL does.
    let value = match result.is_null() {
        true => Local::undefined(),
        false => f.env.value(cx, result).unwrap_or(Local::undefined()),
    };
    Ok(match construct && !value.is_object() {
        true => this,
        false => value,
    })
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
    let st = env.st();
    let scopes = st.scopes.borrow().len();
    let callback_scopes = env.callback_scopes.get();
    env.last_error.set(Status::OK);
    // No borrow of a table of the state is held here: the addon calls back in.
    let r = st.with_cx(cx, || f(env.as_ptr()));
    fp::restore();
    if st.scopes.borrow().len() != scopes {
        assertion("(open_handle_scopes) == (open_handle_scopes_before)");
    }
    if env.callback_scopes.get() != callback_scopes {
        assertion("(open_callback_scopes) == (open_callback_scopes_before)");
    }
    let thrown = env.take_pending(cx);
    match st.stopped.take() {
        Some(t) => Err(t),
        None => Ok((r, thrown)),
    }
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
    let Some((env, cx)) = env::current::<'static>(env) else {
        return Status::INVALID_ARG;
    };
    if let Some(s) = env.refuses() {
        env.last_error.set(s);
        return s;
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
        Some((env, cx)) => finish(env, cx, f),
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
        Some((env, cx)) => finish(env, cx, f),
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
    let Some(env) = env::current_env::<'static>(env) else {
        return Status::INVALID_ARG;
    };
    env.last_error.set(Status::OK);
    match f(env) {
        Ok(()) => Status::OK,
        Err(Fail::Silent(s)) => s,
        Err(Fail::Status(s) | Fail::Threw(_, s)) => {
            env.last_error.set(s);
            s
        }
    }
}

const _: () = assert!(size_of::<*mut c_void>() == 8);
