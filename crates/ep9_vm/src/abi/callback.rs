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
//! | the bytecode runs in T0 (the dispatch slot), the budget is above 1 (the call that takes the last unit samples its callee for T1), the native stack has room, the VM stack has room, the end of the scratch area | at each call | a tier-up, a poll or a nested call changes them |
//!
//! Where one of them does not hold, the call goes through [`Cx::call`], which has every other
//! step (a host function, a bound function, a proxy, another realm, a poll, a compiled function,
//! the errors). With the human fast paths off each call goes there. A call takes one interrupt
//! budget unit in both forms.

use ep9_value::{JsResult, Throw};

use super::dense::first_room;
use super::{Cx, JsArray, JsObject, Local};
use crate::dispatch::DispatchKind;
use crate::frame::UNDEFINED;
use crate::function_info::FunctionInfo;
use crate::interp::{self, EXIT_STUB};
use crate::{call, elements, kinds, object};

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
        let (rt, b) = (self.rt(), f.bits());
        if !kinds::is_function(b)
            || !call::human_fast_paths(rt)
            || object::function_realm(b) != self.cx.realm
        {
            return cb;
        }
        let fi = object::function_info(b);
        if fi.host.is_some() || !fi.is_bytecode() || fi.is_class_constructor() {
            return cb;
        }
        if let Some(t) = call::try_bind_this(fi, this.bits(), rt.global()) {
            cb.info = fi;
            cb.bound_this = Self::local(t);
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
        let rt = self.cx.rt();
        if fi.slot.kind_byte() != DispatchKind::Interp as u8
            || self.cx.budget <= 1
            || !rt.native_stack_ok()
        {
            return self.call(cb.f, cb.this, &args);
        }
        let (caller, saved) = (rt.stack().fp(), rt.stack().scratch_top());
        let (f, base) = (cb.f.bits(), call::top_of(self.cx, caller));
        // SAFETY: `base` is the first free slot above the top frame and its scratch area, the
        // limit is the stack end, and each argument is a valid Value.
        let fp = unsafe {
            call::push_frame(
                base,
                self.cx.stack_limit,
                fi,
                f,
                cb.bound_this.bits(),
                N as u32,
                |i| args[i as usize].bits(),
                caller,
                EXIT_STUB.as_ptr(),
                object::function_context(f),
                UNDEFINED,
            )
        };
        let Some(fp) = fp else {
            // The RangeError of a full VM stack. Nothing was written.
            return self.call(cb.f, cb.this, &args);
        };
        self.cx.budget -= 1;
        rt.stack().set_fp(fp);
        rt.stack().clear_scratch();
        // SAFETY: `fp` is a frame for `fi` that `push_frame` just wrote; its code is verified.
        let r = unsafe { interp::run(self.cx, fi.code, fp) };
        rt.stack().set_fp(caller);
        // The scratch top that this host frame had (null: none).
        if saved.is_null() {
            rt.stack().clear_scratch();
        } else {
            rt.stack().set_scratch_top(saved);
        }
        if r == 0 {
            Err(Throw)
        } else {
            Ok(Self::local(r))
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
