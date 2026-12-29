//! The short path of a named access that runs an accessor.
//!
//! ```text
//! GetNamedProperty, SetNamedProperty (fast handler)
//!   the case of the site for the shape of the object is a GETTER or a SETTER cell
//!   (`ic::load_case_len_k`, `ic::store_case_k`)
//!     ──tail jump, with the case──> `get_named`, `set_named`
//!          the case holds (`ic::setter::accessor_of`), the accessor is a FUNCTION of this realm, its call
//!          word fits (`dispatch::call_word`: one compare), room on the VM stack, more than 1 budget
//!          unit; for a store, the next instruction writes the accumulator
//!            ├─ all hold ──> the frame, one budget unit, the first instruction of the accessor
//!            ├─ a getter that only reads a field ──tail jump──> `field`: the field, with no frame, or
//!            │                                                          `enter`, if no cache has it
//!            ├─ an accessor, but one of the others fails ──tail jump──> `getter`, `setter`: a frame, or
//!            │                                                          the call from Rust
//!            │                                                          (`ops::access_getter`,
//!            │                                                          `ops::access_setter`)
//!            └─ anything else ──tail jump──> the cold handler of the opcode
//! ```
//!
//! `get_named`, `set_named` and `enter` make no call, so they save few registers or none. Nothing is
//! written before the last test but slots above the top frame, where no GC root scan and no reader looks:
//! the other paths start from the state of the instruction.
//!
//! The call word says in one compare what `slow::access::push` asks one by one: bytecode that runs in
//! T0, no class constructor, a feedback vector, at most as many parameters as arguments. The receiver is
//! an object (a string can have a case too: the cold handler), so sloppy code needs no wrap.
//!
//! The match loop, the `become` expansion and a build with no optimization run the general path alone
//! (`ops::access_load`, `ops::access_store`), with the same result.

use ep9_heap::CellPtr;

use super::dsl::{self, Operand, S1, kind};
use super::slow::access;
use super::tag::Tag;
use super::{Cx, Done, St, ops, sibling};
use crate::call;
use crate::dispatch::call_word;
use crate::external_ref::ExternalRef;
use crate::frame::{HEADER, UNDEFINED, slot};
use crate::ic::known_cell;
use crate::ic::setter::{getter_of_case, setter_of_case};
use crate::kinds::{FUNCTION, OBJECT};
use crate::object::{fun, rd};
use crate::unit::FunctionInfo;

/// Defines a part of a handler that is out of line, with the ABI of the handlers and one word more (in a
/// register on every target).
macro_rules! part {
    ($(#[$doc:meta])* $name:ident($cx:ident, $pc:ident, $fp:ident, $a:ident, $b:ident) $body:block) => {
        part!{@each [$(#[$doc])*] $name($cx, $pc, $fp, $a, $b) $body
            "sysv64-unwind" => all(target_arch = "x86_64", panic = "unwind");
            "sysv64" => all(target_arch = "x86_64", not(panic = "unwind"));
            "Rust" => not(target_arch = "x86_64");
        }
    };
    (@each $doc:tt $name:ident $args:tt $body:block $($abi:literal => $cfg:meta;)*) => {
        $(part!{@one [$abi, $cfg] $doc $name $args $body})*
    };
    (@one [$abi:literal, $cfg:meta] [$($doc:tt)*]
     $name:ident($cx:ident, $pc:ident, $fp:ident, $a:ident, $b:ident) $body:block) => {
        $($doc)*
        ///
        /// # Safety
        /// The state of the threaded handler of the instruction at `pc`, at one-byte scale, which is the
        /// only caller.
        #[cfg($cfg)]
        #[inline(never)]
        pub(crate) unsafe extern $abi fn $name(
            $cx: &mut Cx,
            $pc: *const u8,
            $fp: *mut u64,
            $a: u64,
            $b: u64,
        ) -> u64 $body
    };
}

part! {
    /// `GetNamedProperty` with the `GETTER` case `h` of its site.
    get_named(cx, pc, fp, _acc, h) {
        let k = Tag::new();
        // SAFETY: caller contract.
        unsafe {
            let o = object(pc, fp);
            if k.kind(o) >= OBJECT.get()
                && let Some(g) = getter_of_case(cx.rt(), known_cell(h), o, || name(pc, fp))
            {
                let Some(callee) = callee(cx, k, g, 0) else {
                    return getter(cx, pc, fp, g, o);
                };
                if crate::accessor::may_read_field(callee.info) {
                    return field(cx, pc, fp, g, o);
                }
                let next = pc.add(access::GET_NAMED_LEN);
                let Some((fp, start)) = push::<false>(cx, k, fp, next, callee, o, 0) else {
                    return getter(cx, pc, fp, g, o);
                };
                let h = cx.table[*start as usize];
                return h(cx, start, fp, k.1);
            }
            // The accumulator is dead (`acc: Write`).
            sibling::cold::GetNamedProperty(cx, pc, fp, UNDEFINED)
        }
    }
}

part! {
    /// `SetNamedProperty` of the value `v` with the `SETTER` case `h` of its site.
    set_named(cx, pc, fp, v, h) {
        let k = Tag::new();
        // SAFETY: caller contract.
        unsafe {
            let o = object(pc, fp);
            let next = pc.add(access::SET_NAMED_LEN);
            if k.kind(o) >= OBJECT.get()
                && let Some(f) = setter_of_case(cx.rt(), known_cell(h), o, || name(pc, fp))
            {
                if !access::next_writes(next) {
                    return setter(cx, pc, fp, v, f);
                }
                let Some(callee) = callee(cx, k, f, 1) else {
                    return setter(cx, pc, fp, v, f);
                };
                let Some((fp, start)) = push::<true>(cx, k, fp, next, callee, o, v) else {
                    return setter(cx, pc, fp, v, f);
                };
                let h = cx.table[*start as usize];
                return h(cx, start, fp, k.1);
            }
            sibling::cold::SetNamedProperty(cx, pc, fp, v)
        }
    }
}

part! {
    /// `GetNamedProperty` with the getter `g` of its site, a [`callee`] whose body only reads a field of
    /// `this`, for the receiver `o`: the field, if a cache has the case.
    field(cx, pc, fp, g, o) {
        let f = known_cell(g);
        let fi = Tag::new().info(info_word(f));
        // SAFETY: caller contract; the instruction after this one is in verified code too.
        unsafe {
            let Some(v) = crate::accessor::direct_read_of(cx.rt(), fi, f, o) else {
                return enter(cx, pc, fp, g, o);
            };
            let next = pc.add(access::GET_NAMED_LEN);
            let h = cx.table[*next as usize];
            h(cx, next, fp, v)
        }
    }
}

part! {
    /// `GetNamedProperty` with the getter `g` of its site, for the receiver `o`: the frame of `g`, which only
    /// reads a field of `this` that no cache has (it can be an accessor too). `getter` would look for the
    /// field a second time.
    enter(cx, pc, fp, g, o) {
        let k = Tag::new();
        // SAFETY: caller contract.
        unsafe {
            let next = pc.add(access::GET_NAMED_LEN);
            if let Some(callee) = callee(cx, k, g, 0)
                && let Some((fp, start)) = push::<false>(cx, k, fp, next, callee, o, 0)
            {
                let h = cx.table[*start as usize];
                return h(cx, start, fp, k.1);
            }
            getter(cx, pc, fp, g, o)
        }
    }
}

part! {
    /// `GetNamedProperty` with the getter `g` of its site that gets no frame here, for the receiver `o`.
    getter(cx, pc, fp, g, o) {
        let k = Tag::new();
        // SAFETY: caller contract; the instruction after this one is in verified code too.
        unsafe {
            if g != UNDEFINED && k.kind(g) == FUNCTION.get() {
                let fi = k.info(info_word(known_cell(g)));
                if fi.leaf_key & !crate::leaf::GC_BIT == crate::leaf::GETTER {
                    let v = call::try_getter_leaf(cx, fp, pc, g, fi, o);
                    if v != 0 {
                        let next = pc.add(access::GET_NAMED_LEN);
                        let h = cx.table[*next as usize];
                        return h(cx, next, fp, v);
                    }
                }
            }
            let mut st = St::new(cx, pc, fp, UNDEFINED, pc.add(access::GET_NAMED_LEN));
            let next = match ops::access_getter(&mut st, g, o) {
                Done::Next => st.next,
                Done::Jump(to) => to,
            };
            let St { cx, fp, acc, .. } = st;
            let h = cx.table[*next as usize];
            h(cx, next, fp, acc)
        }
    }
}

part! {
    /// `SetNamedProperty` of the value `v` with the setter `f` of its site that gets no frame here.
    setter(cx, pc, fp, v, f) {
        // SAFETY: caller contract; the instruction after this one is in verified code too.
        unsafe {
            let o = object(pc, fp);
            let mut st = St::new(cx, pc, fp, v, pc.add(access::SET_NAMED_LEN));
            let next = match ops::access_setter(&mut st, f, o) {
                Done::Next => st.next,
                Done::Jump(to) => to,
            };
            let St { cx, fp, acc, .. } = st;
            let h = cx.table[*next as usize];
            h(cx, next, fp, acc)
        }
    }
}

/// The object of the access at `pc`.
///
/// # Safety
/// `pc` is a one-byte `GetNamedProperty` or `SetNamedProperty` in verified code of the live top frame `fp`.
#[inline(always)]
unsafe fn object(pc: *const u8, fp: *mut u64) -> u64 {
    // SAFETY: caller contract.
    unsafe { *fp.offset(kind::Reg::read::<S1>(pc.add(1)).0) }
}

/// The name of the access at `pc`, for the checks of a debug build.
///
/// # Safety
/// As [`object`].
#[inline(always)]
unsafe fn name(pc: *const u8, fp: *mut u64) -> u64 {
    // SAFETY: caller contract.
    unsafe { info(Tag::new(), fp).constant(u32::from(*pc.add(2))) }
}

/// The FunctionInfo of the live top frame `fp`.
///
/// # Safety
/// As [`object`].
#[inline(always)]
unsafe fn info<'a>(k: Tag, fp: *mut u64) -> &'a FunctionInfo {
    // SAFETY: caller contract.
    k.info(ExternalRef::from_word(unsafe {
        *fp.offset(slot::FUNCTION_INFO)
    }))
}

/// The word of the FunctionInfo of the FUNCTION `f`.
#[inline(always)]
fn info_word(f: CellPtr) -> ExternalRef<FunctionInfo> {
    ExternalRef::from_word(rd(f, fun::INFO))
}

/// An accessor that can have a frame of the loop: see [`callee`]. Its FunctionInfo lives as long as the isolate.
struct Callee<'a> {
    function: u64,
    word: ExternalRef<FunctionInfo>,
    info: &'a FunctionInfo,
}

/// The accessor `f` (a callable or undefined) if it is a FUNCTION of this realm whose call word fits a call
/// with `argc` arguments. No JS, no allocation: not a GC point.
#[inline(always)]
fn callee<'a>(cx: &Cx, k: Tag, f: u64, argc: u32) -> Option<Callee<'a>> {
    if f == UNDEFINED || k.kind(f) != FUNCTION.get() {
        return None;
    }
    let c = known_cell(f);
    let word = info_word(c);
    let fi = k.info(word);
    if fi.slot.call_word() > call_word::limit(argc) || rd(c, fun::REALM) != cx.realm {
        return None;
    }
    debug_assert!(call::start_pc(fi) == Some(fi.code) && !fi.is_class_constructor());
    debug_assert!(fi.vector.get() != UNDEFINED && fi.parameter_count <= argc);
    Some(Callee {
        function: f,
        word,
        info: fi,
    })
}

/// The frame of `callee` with `this` and, for a `STORE`, the value `v`; it returns to `next`. Gives the frame
/// and its first instruction. `None`, with nothing changed: the general path. No JS, no allocation: not a GC
/// point.
///
/// # Safety
/// `fp` is the live top frame with no scratch area above it, `next` the instruction after the access in its
/// code, `callee` from [`callee`] with 1 argument for a `STORE` and else 0, `this` an object.
#[inline(always)]
unsafe fn push<const STORE: bool>(
    cx: &mut Cx,
    k: Tag,
    fp: *mut u64,
    next: *const u8,
    callee: Callee<'_>,
    this: u64,
    v: u64,
) -> Option<(*mut u64, *const u8)> {
    debug_assert!(crate::object::is_object(this));
    let Callee {
        function: f,
        word,
        info: fi,
    } = callee;
    let argc = u32::from(STORE);
    let budget = cx.budget;
    // The unit of this call would use up the budget (X-PF1).
    if budget <= 1 {
        return None;
    }
    // SAFETY: the frame `[base, top)` lies right above the live top frame `fp` and, by the test of the
    // limit, below the VM stack cap. `new` is 8-byte aligned.
    unsafe {
        let base = fp.wrapping_add(info(k, fp).register_count as usize);
        let new = dsl::one_register(base.wrapping_add(argc as usize + 1 + HEADER));
        let registers = fi.register_count;
        if new.wrapping_add(registers as usize).addr() > cx.stack_limit.addr() {
            return None;
        }
        cx.budget = budget - 1;
        *new.offset(slot::RECEIVER) = this;
        *new.offset(slot::RETURN_PC) = k.native(next);
        *new.offset(slot::CALLER_FP) = k.native(fp);
        *new.offset(slot::CALLEE) = f;
        *new.offset(slot::ARGC) = k.int32(argc);
        *new.offset(slot::FUNCTION_INFO) = word.to_word();
        *new.offset(slot::NEW_TARGET) = k.1;
        *new.offset(slot::CONTEXT) = rd(known_cell(f), fun::CONTEXT);
        *new.offset(slot::BYTECODE_OFFSET) = k.int32(0);
        if STORE {
            *new.offset(slot::PARAM0) = v;
        }
        call::fill_with(new, registers, k.1);
        #[cfg(test)]
        {
            access::PUSHED.with(|n| n.set(n.get() + 1));
            SHORT.with(|n| n.set(n.get() + 1));
        }
        Some((new, fi.code))
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: how many frames [`push`] pushed on this thread (they count in `slow::access::PUSHED` too).
    pub(crate) static SHORT: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}
