//! A callback that a builtin calls once per element (CALLBACK-READY): `map`, `filter`,
//! `forEach`, `some`, `every`, `find`, `reduce`, `sort` and the `forEach` of Map and Set, and
//! the element read and the result Array of those loops.
//!
//! ```text
//! let cb = cx.callback(f, this_arg);          one look at f and this
//! for k in 0..len {
//!     let v = cx.dense_element(o, k)          the element, with no key and no walk; or the
//!         .map_or_else(|| spec steps)?;       spec steps of the index
//!     cx.call_back(&cb, &[v, k, o])?;         Call(f, thisArg, args)
//! }
//! ```
//!
//! | Checked | When | Why it stays true |
//! |---|---|---|
//! | `f` is a FUNCTION with bytecode, is no class constructor, is of the current realm; `this` needs no wrapper | once ([`Cx::callback`]) | these are facts of the function object and of the Value; the current realm of a host function is the same after each call that it makes |
//! | the bytecode runs in T0 or as form T code of T1 (the dispatch slot), the budget is above 1 (the call that takes the last unit samples its callee for T1), the native stack has room, the VM stack has room, the end of the scratch area | at each call | a tier-up, a poll or a nested call changes them |
//!
//! Where one of them does not hold, the call goes through [`Cx::call`], which has every other
//! step (a host function, a bound function, a proxy, another realm, a poll, a compiled function,
//! the errors). With the human fast paths off each call goes there. A call takes one interrupt
//! budget unit in both forms.

use ep9_value::{JsResult, Throw};

use super::dense::first_room;
use super::{Cx, JsArray, JsObject, JsString, Local};
use crate::dispatch::DispatchKind;
use crate::frame::UNDEFINED;
use crate::function_info::FunctionInfo;
use crate::interp::{self, EXIT_STUB};
use crate::{call, elements, kinds, native, object, string};

/// A function and its `this` value for many calls ([`Cx::callback`]). Stack-only (H20 R2): it
/// holds `Local`s.
#[derive(Debug)]
pub struct Callback<'s> {
    f: Local<'s>,
    this: Local<'s>,
    /// The function of the short call; null: [`Cx::call`] for each call.
    info: *const FunctionInfo,
    /// `this` as the callee's frame gets it (OrdinaryCallBindThis).
    bound_this: Local<'s>,
}

/// The FunctionInfo and the frame's `this` of a call of `f` with `this` that [`run_direct`] can
/// make: `f` is a FUNCTION of the current realm with bytecode, no class constructor, and `this`
/// needs no wrapper. `None` with the human fast paths off too. Not a GC point.
#[inline(always)]
fn direct<'a>(cx: &interp::Cx, f: u64, this: u64) -> Option<(&'a FunctionInfo, u64)> {
    let rt = cx.rt();
    if !kinds::is_function(f)
        || !call::human_fast_paths(rt)
        || object::function_realm(f) != cx.realm
    {
        return None;
    }
    let fi = object::function_info(f);
    if fi.host.is_some() || !fi.is_bytecode() || fi.is_class_constructor() {
        return None;
    }
    let bound = call::try_bind_this(fi, this, rt.global())?;
    Some((fi, bound))
}

/// Call(`f`, `this`, `args`) (§7.3.14) for a call that [`direct`] took. `None` (nothing done): one
/// of the checks "at each call" of the module docs fails, and the caller takes the general call.
/// GC point; runs JS.
#[inline(always)]
fn run_direct<const N: usize>(
    cx: &mut interp::Cx,
    fi: &FunctionInfo,
    f: u64,
    this: u64,
    args: [u64; N],
) -> Option<JsResult<u64>> {
    let rt = cx.rt();
    // T0 runs the bytecode, or the code of T1 in the same run (form T): then from the ENTER stub, as
    // `native::run_entry` does. A function with no vector yet has its calls counted by the general way.
    let pc = if fi.slot.kind_byte() == DispatchKind::Interp as u8 {
        fi.code
    } else if native::is_threaded(fi) && !fi.feedback.get().is_null() {
        interp::ENTER_NATIVE_STUB.as_ptr()
    } else {
        return None;
    };
    if cx.budget <= 1 || !rt.native_stack_ok() {
        return None;
    }
    let (caller, saved) = (rt.stack().fp(), rt.stack().scratch_top());
    let base = call::top_of(cx, caller);
    // SAFETY: `base` is the first free slot above the top frame and its scratch area, the
    // limit is the stack end, and each argument is a valid Value.
    let fp = unsafe {
        call::push_frame(
            base,
            cx.stack_limit,
            fi,
            f,
            this,
            N as u32,
            |i| args[i as usize],
            caller,
            EXIT_STUB.as_ptr(),
            object::function_context(f),
            UNDEFINED,
        )
    };
    // `None`: the RangeError of a full VM stack. Nothing was written.
    let fp = fp?;
    cx.budget -= 1;
    rt.stack().set_fp(fp);
    rt.stack().clear_scratch();
    native::no_call_mark(cx);
    // SAFETY: `fp` is a frame for `fi` that `push_frame` just wrote; its code is verified.
    let r = unsafe { interp::run(cx, pc, fp) };
    rt.stack().set_fp(caller);
    // The scratch top that this host frame had (null: none).
    if saved.is_null() {
        rt.stack().clear_scratch();
    } else {
        rt.stack().set_scratch_top(saved);
    }
    Some(if r == 0 { Err(Throw) } else { Ok(r) })
}

/// Call(`f`, `this`, `args`) (§7.3.14) of the VM itself, with the short form of
/// [`Cx::call_back`] when `f` allows it (a trap of a proxy). GC point; runs JS.
#[inline]
pub(crate) fn call_with_args<const N: usize>(
    cx: &mut interp::Cx,
    f: u64,
    this: u64,
    args: [u64; N],
) -> JsResult<u64> {
    call_in_place(cx, f, this, args)
}

/// [`call_with_args`] inside its caller, for the job loop (`Cx::run_jobs`), which tested most of
/// what [`direct`] tests. GC point; runs JS.
#[inline(always)]
pub(super) fn call_in_place<const N: usize>(
    cx: &mut interp::Cx,
    f: u64,
    this: u64,
    args: [u64; N],
) -> JsResult<u64> {
    if let Some((fi, bound)) = direct(cx, f, this)
        && let Some(r) = run_direct(cx, fi, f, bound, args)
    {
        return r;
    }
    call::call_function(cx, f, this, &args)
}

impl<'s> Cx<'s> {
    /// Prepares the calls Call(`f`, `this`, ...) of a loop (the module docs). `f` is any Value:
    /// a call of one that is not callable throws the TypeError of [`Cx::call`]. Not a GC point.
    pub fn callback(&self, f: impl Into<Local<'s>>, this: impl Into<Local<'s>>) -> Callback<'s> {
        let (f, this) = (f.into(), this.into());
        let mut cb = Callback {
            f,
            this,
            info: core::ptr::null(),
            bound_this: this,
        };
        if let Some((fi, bound)) = direct(self.cx, f.bits(), this.bits()) {
            cb.info = fi;
            cb.bound_this = Self::local(bound);
        }
        cb
    }

    /// Call(F, thisArg, args) (§7.3.14) with the F and thisArg of `cb`. GC point; runs JS.
    #[inline]
    pub fn call_back<const N: usize>(
        &mut self,
        cb: &Callback<'s>,
        args: [Local<'s>; N],
    ) -> JsResult<Local<'s>> {
        if cb.info.is_null() {
            return self.call(cb.f, cb.this, &args);
        }
        // SAFETY: the FunctionInfo of a function lives as long as the isolate (`function_info`).
        let fi = unsafe { &*cb.info };
        let words = args.map(|a| a.bits());
        match run_direct(self.cx, fi, cb.f.bits(), cb.bound_this.bits(), words) {
            Some(r) => r.map(Self::local),
            None => self.call(cb.f, cb.this, &args),
        }
    }

    /// Get(`o`, `k`) when index `k` of `o` is an element of the dense store of an Array: an own
    /// data property, so HasProperty(`o`, `k`) is true and the read runs no JS. `None` for a
    /// hole, an index at or past `length` and any other object: the caller takes the spec
    /// steps for the index. Not a GC point.
    #[inline]
    pub fn dense_element(&self, o: impl Into<Local<'s, JsObject>>, k: u64) -> Option<Local<'s>> {
        let a = o.into().bits();
        if !kinds::is_array(a) || elements::kind_of(a) >= elements::kind::DICTIONARY {
            return None;
        }
        let k = u32::try_from(k).ok()?;
        object::array_get(a, k).map(Self::local)
    }

    /// The order of the code units of `x` and `y` (IsLessThan on two Strings, §7.2.13 step 3). Not a
    /// GC point.
    pub fn string_order(
        &self,
        x: impl Into<Local<'s, JsString>>,
        y: impl Into<Local<'s, JsString>>,
    ) -> core::cmp::Ordering {
        string::compare(x.into().bits(), y.into().bits())
    }

    /// CreateDataPropertyOrThrow(`a`, `k`, `v`) for a result Array that no JS has seen (made by
    /// [`Cx::new_array_of_length`]): it is extensible, no prototype, and its elements are data
    /// properties, so the define succeeds and runs no JS. A `k` past `length` leaves holes. The
    /// first element makes a store for `room` elements (a guess of the caller, taken up to
    /// 2^16). A RangeError at 2^32 - 1. GC point.
    #[inline]
    pub fn put_element(
        &mut self,
        a: impl Into<Local<'s, JsArray>>,
        k: u64,
        v: Local<'s>,
        room: u64,
    ) -> JsResult<()> {
        let a = a.into().bits();
        let rt = self.rt();
        debug_assert!(!crate::shape::is_prototype_object(a));
        if k == 0 && room > 1 {
            // GC point: `a` and `v` live in Rust locals (CSS).
            first_room(rt, a, v.bits(), room.min(1 << 16) as u32);
        }
        if let Ok(k) = u32::try_from(k)
            && object::array_set(rt, a, k, v.bits())
        {
            return Ok(());
        }
        Err(self.throw_range_error("Invalid array length"))
    }

    /// Set(`a`, "length", 𝔽(`len`), true) for a result Array that no JS has seen, as
    /// [`Cx::put_element`], with a `len` that is a valid length: `length` is writable and each
    /// element can go, so the Set succeeds and runs no JS. GC point.
    pub fn set_result_length(&mut self, a: impl Into<Local<'s, JsArray>>, len: u64) {
        let len = u32::try_from(len).expect("a valid length of an Array");
        let done = object::array_set_length(self.rt(), a.into().bits(), len);
        debug_assert!(done, "a result Array has only {{w, e, c}} elements");
    }
}
