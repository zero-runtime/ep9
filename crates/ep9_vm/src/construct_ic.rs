//! Construct sites (owner M4-P1 OBJ-ALLOC; OI-05, V9-D8, V9-A8): the Call slot (0) of a
//! `Construct*` site keeps the target (weak) and a construct-site handler: an IC_HANDLER cell of
//! handler kind `CONSTRUCT_SITE` (`ic::hk`; +16 int32 count, +24 initial shape (weak), +32
//! int32 `prototype` field index, -1 for a `prototype` that never changes, -2 for a constructor in
//! dictionary mode), or an int32 count (IC_LAYOUT 2, `profile.rs` table). A hit is a callee compare, one field load, a shape-proto compare, the allocation and the
//! frame push with new.target; no `Vec` on a hit.
//!
//! The first shape of each constructor is also in a table of the isolate (FIRST-SHAPE below), which
//! answers a hit first, and the other ways to make an object for a constructor: the cold path, Rust,
//! `super(...)`, entry 25 of T1 text. With the constant fields of a class it also answers the call of
//! its field initializer (FIRST-FIELDS).
//!
//! ```text
//! interp/ops.rs   Construct           -> fast::<false>   (M4-P0 hook)
//!                 ConstructWithSpread -> fast::<true>    (always cold)
//! interp/slow/call.rs construct branch, after `this` exists -> miss
//! ```
//!
//! | State | Key (weak) | Value (strong) |
//! |---|---|---|
//! | new | undefined | int32 0 |
//! | monomorphic, cached | the constructor | a `CONSTRUCT_SITE` handler: count, the initial shape of its instances, the field index of its `prototype` |
//! | monomorphic, not cached | the callee (a bound function, a host function, a derived class, a constructor whose `prototype` is not an object, `new.target` that is not the callee, ...) | int32 count |
//! | megamorphic (sticky) | the hole | int32 count |
//!
//! Rules:
//! - The count counts the constructs of the cold path (saturating); a hit writes nothing
//!   (V9-D6). The key and the initial shape are weak (plan rule 8, H16 K7): a dead
//!   constructor reads undefined after the GC, and the next cold construct records again.
//! - The handler holds for the constructor in the key alone, so a slot that two sites share
//!   gets one right handler.
//! - A hit needs: the callee in the key, new.target = the callee (`new F`), the handler's
//!   initial shape alive, the constructor's `prototype` field (one load at the handler's field
//!   index, in a fast-mode shape) equal to the initial shape's prototype, a T0 (Interp) callee
//!   of the current realm, a budget unit and room on the VM stack. `prototype` of a
//!   constructor is non-configurable, so in fast mode it keeps its field index: a delete of an
//!   earlier property, a prototype change and `preventExtensions` all go to dictionary mode,
//!   which the hit checks. That of a class is also not writable, so its value never changes, and a
//!   derived class, which is in dictionary mode from its start, has a handler too. Another
//!   constructor in dictionary mode (`Object.setPrototypeOf(F, G)` in ES5 class code) hits only
//!   through the table of the isolate, which tests the entry of `prototype` in its property table.
//! - The hit is a GC point (the allocation of `this`): it publishes its frame first, with the
//!   words of `Runtime::enter` (the top frame, and its bytecode offset from the caller's
//!   FunctionInfo that the hit already holds; M7-P3 CONSTRUCT). The callee and the arguments
//!   are in caller registers, the initial shape in a Rust local. It counts the call
//!   (`count_call`, as `call_fast`) and takes one budget unit before the allocation.
//! - The hit pushes the same two frames as the cold path (H14: the stub frame that holds
//!   `this`, then the callee frame with return pc `ConstructReturn`), with one size test for
//!   both before it counts anything (M7-P3 CONSTRUCT): the stub has no arguments and no
//!   registers, so the callee frame starts [`STUB_SLOTS`] slots above this frame's top. If they
//!   do not fit, the hit goes cold before its count and its unit, and the cold path throws the
//!   RangeError. After the allocation it writes both frames in place
//!   ([`write_construct_frames`]): the words of `call::push_construct_stub` and
//!   `call::push_frame` (test `tests::construct::the_hit_frames_equal_the_cold_push`).

use core::cell::{Cell, RefCell};
use core::mem::MaybeUninit;
use std::rc::Rc;

use ep9_value::Word0;

use crate::call::start_pc;
use crate::call::{self, CallSite};
use crate::error::FrameRef;
use crate::feedback;
use crate::frame::{CONSTRUCT_BIT, HEADER, HOLE, UNDEFINED, int32_bits, native_of, slot};
use crate::ic::hk;
use crate::interp::dsl::{Count, FSlot, R, RList};
use crate::interp::{CONSTRUCT_RETURN_STUB, Cx, Flow, St};
use crate::kinds::{self as kind, is_cell_bits};
use crate::object::{self, alloc_from_shape, cell, init, obj, rd, rd_i32};
use crate::runtime::{Atom, Runtime, val};
use crate::shape::{self, slf};
use crate::unit::FunctionInfo;

/// CONSTRUCT_SITE handler fields (an IC_HANDLER cell, kind 70; the `ic.rs` IC_LAYOUT 2 table).
pub(crate) mod cs {
    pub const KIND: usize = 8;
    pub const COUNT: usize = 16;
    pub const SHAPE: usize = 24;
    pub const FIELD: usize = 32;
    pub const SIZE: usize = 40;
}

/// The slots of a `[[Construct]]` stub frame: the receiver and the header. The stub's
/// FunctionInfo (`Runtime::construct_stub`, `FunctionInfo::stub`) has no parameters and no
/// registers, so its frame is these slots alone, and the callee frame starts right above them.
pub(crate) const STUB_SLOTS: usize = 1 + HEADER;

/// `Construct` (`SPREAD` false) or `ConstructWithSpread` (true): the constructor in `ctor`,
/// the arguments in `args` (`argc` registers), new.target in the accumulator, Call slot `s`.
#[inline(always)]
pub(crate) fn fast<const SPREAD: bool>(
    st: &mut St<'_>,
    ctor: R,
    args: RList,
    argc: Count,
    s: FSlot,
) -> Flow {
    if SPREAD {
        return Flow::Cold;
    }
    let f = st.reg(ctor);
    // `new F(...)`: BytecodeGen puts the callee in the accumulator as new.target.
    if st.acc != f {
        return Flow::Cold;
    }
    let caller = st.info();
    let Some(v) = feedback::vector(caller) else {
        return Flow::Cold;
    };
    // A dead constructor's key reads undefined after the GC while its handler stays: never a
    // hit for `new undefined` (the cold path throws the TypeError).
    if feedback::key(v, s.0) != f || f == UNDEFINED {
        return Flow::Cold;
    }
    let h = feedback::value(v, s.0);
    // An int32 count: not cached. A cell: the handler (only `miss` writes a cell here; the
    // key is the constructor, so `f` is a FUNCTION).
    if !is_cell_bits(h) {
        return Flow::Cold;
    }
    let first = st.rt().first_shapes.get(st.rt(), f);
    let Some(shape) = first.map(FirstShape::shape).or_else(|| hit_shape(f, h)) else {
        return Flow::Cold;
    };
    let fi = object::function_info(f);
    let Some(start) = start_pc(fi).filter(|_| object::function_realm(f) == st.cx.realm) else {
        return Flow::Cold;
    };
    // (`start`: the bytecode, or the ENTER stub of form T code; `call::start_pc`.)
    // Both frames, one size test, before the count and the unit (module docs). `frame_top` of
    // this frame from its FunctionInfo, loaded once above.
    let stub = st
        .fp
        .wrapping_add(caller.register_count as usize + STUB_SLOTS);
    let Some(nfp) = call::call_frame_fp(stub, st.cx.stack_limit, fi, argc.0) else {
        return Flow::Cold;
    };
    if !count_call(st, fi) {
        return Flow::Cold;
    }
    st.cx.budget -= 1;
    if st.cx.budget <= 0 {
        st.cx.budget += 1;
        uncount_call(fi);
        return Flow::Cold;
    }
    let rt = st.rt();
    let this = if let Some(this) = first.and_then(|e| e.receiver(rt, f)) {
        this
    } else {
        // `Runtime::enter(fp, pc)`, with the caller's info at hand: `pc` is the current
        // instruction of the running bytecode function `caller`, so its offset is `pc - code`.
        rt.stack().set_fp(st.fp);
        let off = st.pc.addr().wrapping_sub(caller.code.addr());
        debug_assert_eq!(caller.offset_of(st.pc), Some(off as u32));
        // SAFETY: header slot 7 of the live top frame.
        unsafe { *st.fp.offset(slot::BYTECODE_OFFSET) = int32_bits(off as i32) };
        // GC point: `f` and the arguments are in this frame's registers, `shape` in a Rust local.
        let this = alloc_from_shape(rt, kind::OBJECT, shape);
        if first.is_none() {
            put_first(rt, f, shape);
        }
        this.to_value().to_bits()
    };
    let s: &St<'_> = st;
    // SAFETY: `stub` and `nfp` are the frames that the size test above placed right above the
    // live top frame `fp` (bytecode runs with no scratch area) and below the stack limit; the
    // reader reads registers of the current verified instruction; `this` is a new object.
    unsafe {
        write_construct_frames(
            ConstructFrames {
                caller_fp: s.fp,
                next_pc: s.next,
                stub_info: &rt.construct_stub,
                stub,
                fp: nfp,
                fi,
                ctor: f,
                this,
                context: object::function_context(f),
            },
            argc.0,
            |i| s.list(args, i),
        );
    }
    st.fp = nfp;
    st.acc = UNDEFINED;
    Flow::Jump(start)
}

/// The two frames of a construct hit: the stub frame at `stub` (its base is the caller's
/// frame top, [`STUB_SLOTS`] below it) and the callee frame of `fi` at `fp`, the frame that
/// `call::call_frame_fp` places at the stub's top for the call's argument count.
pub(crate) struct ConstructFrames<'a> {
    pub caller_fp: *mut u64,
    pub next_pc: *const u8,
    pub stub_info: &'a FunctionInfo,
    pub stub: *mut u64,
    pub fp: *mut u64,
    pub fi: &'a FunctionInfo,
    /// The constructor: the callee of both frames and new.target (`new F`).
    pub ctor: u64,
    pub this: u64,
    /// The constructor's context.
    pub context: u64,
}

/// Writes the frames of `w` with `argc` arguments that `arg(i)` reads: the words that
/// `call::push_construct_stub(cx, caller_fp, this, ctor, next_pc)` and then
/// `call::push_frame(stub, .., fi, ctor, this, argc, arg, stub, CONSTRUCT_RETURN_STUB,
/// context, ctor)` write (H14 "`[[Construct]]` from JS"). The stub has no arguments and no
/// registers (`stub_info`), so it is 9 stores; the callee frame gets the construct bit and
/// new.target = the constructor.
///
/// # Safety
/// `w.stub` is `w.caller_fp`'s frame top + [`STUB_SLOTS`], `w.fp` is
/// `call::call_frame_fp(w.stub, limit, w.fi, argc)` (not `None`) for a `limit` at most the
/// stack end, every slot of `[frame top of caller, w.fp + register count)` is above every live
/// frame, `w.stub_info` has no parameters and no registers, and `arg(i)` returns valid Value
/// bits for `i < argc`.
#[inline(always)]
pub(crate) unsafe fn write_construct_frames(
    w: ConstructFrames<'_>,
    argc: u32,
    arg: impl Fn(u32) -> u64,
) {
    debug_assert!(w.stub_info.parameter_count == 0 && w.stub_info.register_count == 0);
    let (stub, fp) = (w.stub, w.fp);
    // SAFETY: the slots lie in the two frames that the caller's size test placed above every
    // live frame and below the stack limit (caller contract), so these writes clobber nothing
    // live.
    unsafe {
        *stub.offset(slot::RECEIVER) = w.this;
        *stub.offset(slot::CALLER_FP) = native_of(w.caller_fp);
        *stub.offset(slot::RETURN_PC) = native_of(w.next_pc);
        *stub.offset(slot::CALLEE) = w.ctor;
        *stub.offset(slot::ARGC) = int32_bits(0);
        *stub.offset(slot::FUNCTION_INFO) = native_of(w.stub_info);
        *stub.offset(slot::NEW_TARGET) = UNDEFINED;
        *stub.offset(slot::CONTEXT) = UNDEFINED;
        *stub.offset(slot::BYTECODE_OFFSET) = int32_bits(0);
        *fp.offset(slot::CALLER_FP) = native_of(stub);
        *fp.offset(slot::RETURN_PC) = native_of(CONSTRUCT_RETURN_STUB.as_ptr());
        *fp.offset(slot::CALLEE) = w.ctor;
        *fp.offset(slot::ARGC) = int32_bits((argc | CONSTRUCT_BIT) as i32);
        *fp.offset(slot::FUNCTION_INFO) = native_of(w.fi);
        *fp.offset(slot::NEW_TARGET) = w.ctor;
        *fp.offset(slot::CONTEXT) = w.context;
        *fp.offset(slot::BYTECODE_OFFSET) = int32_bits(0);
        *fp.offset(slot::RECEIVER) = w.this;
        // The arguments (`a<i>` at `PARAM0 - i`), then undefined for the missing ones (from the
        // stub's top, the callee frame's base) and for the registers.
        let mut p = fp.offset(slot::PARAM0);
        let end = p.wrapping_sub(argc as usize);
        let mut i = 0;
        while p > end {
            // Volatile as in `call::write_call_args`: a plain store; LLVM makes no vector loop.
            p.write_volatile(arg(i));
            p = p.wrapping_sub(1);
            i += 1;
        }
        fill_undefined(stub, end.wrapping_add(1));
        fill_undefined(fp, fp.wrapping_add(w.fi.register_count as usize));
    }
}

/// Undefined in every slot of `[from, to)`, one plain store per slot (the loop of
/// `call::push_frame`: these ranges are short, and LLVM's vector loop costs more set-up).
///
/// # Safety
/// `[from, to)` is writable stack memory.
#[inline(always)]
unsafe fn fill_undefined(from: *mut u64, to: *mut u64) {
    let mut p = from;
    while p < to {
        // SAFETY: `p` is in `[from, to)` (caller contract).
        unsafe { p.write_volatile(UNDEFINED) };
        p = p.wrapping_add(1);
    }
}

/// The initial shape of the handler `h` for the constructor `f`, if it is alive and still
/// has `f.prototype` as its prototype.
#[inline(always)]
fn hit_shape(f: u64, h: u64) -> Option<u64> {
    let hc = cell(h);
    let shape = rd(hc, cs::SHAPE);
    if shape == UNDEFINED {
        return None;
    }
    if rd_i32(hc, cs::FIELD) == CONSTANT_PROTOTYPE {
        return Some(shape);
    }
    let fs = shape::shape_of(f);
    if shape::is_dictionary(fs) {
        return None;
    }
    // (A function never leaves dictionary mode, so no DICTIONARY_PROTOTYPE comes here.)
    let field = usize::try_from(rd_i32(hc, cs::FIELD)).ok()?;
    let (cap, k) = shape::field_layout(fs);
    let fc = cell(f);
    let p = if field < cap {
        rd(fc, obj::FIXED + 8 * (object::fixed_count(k) + field))
    } else {
        rd(cell(rd(fc, obj::SLOTS)), slf::DATA + 8 * (field - cap))
    };
    (shape::proto(shape) == p).then_some(shape)
}

/// The T0 count of a call of `fi` while it has no feedback vector (`interp::ops::count_call`):
/// `false` for the call that reaches the threshold, which goes cold so that `slow::call`
/// makes the vector.
#[inline(always)]
fn count_call(st: &St<'_>, fi: &FunctionInfo) -> bool {
    if fi.feedback.get().is_null() {
        // Without a vector, `invocations` is below the threshold, so `+ 1` never overflows.
        let calls = fi.invocations.get() + 1;
        if calls >= st.cx.feedback_threshold {
            return false;
        }
        fi.invocations.set(calls);
    }
    true
}

/// Takes back the count of [`count_call`] before a cold exit (`interp::ops::uncount_call`).
#[inline(always)]
fn uncount_call(fi: &FunctionInfo) {
    if fi.feedback.get().is_null() {
        fi.invocations.set(fi.invocations.get() - 1);
    }
}

/// `value` + 1 as an int32 count (saturating): the value's own count, or a handler's.
pub(crate) fn next_count(value: u64) -> u64 {
    let n = if is_cell_bits(value) {
        rd_i32(cell(value), cs::COUNT)
    } else if val(value).is_int32() {
        crate::frame::int32_of(value)
    } else {
        0
    };
    int32_bits(n.saturating_add(1).max(1))
}

/// The cold construct path of `site` in frame `fp` (`slow::call` construct branch, or for native
/// code `construct_native_cold`, M8-PLAN-D25) made the receiver `this` (the hole for a derived
/// constructor) for `callee` of the current realm with `new_target`. Records the site's state
/// (table above). GC point (a new handler cell): each Value is in a caller register or Rust local.
#[inline]
pub(crate) fn miss(
    cx: &mut Cx,
    fp: *mut u64,
    site: &CallSite,
    callee: u64,
    new_target: u64,
    this: u64,
) {
    let rt = cx.rt();
    let Some(v) = feedback::vector(FrameRef(fp).info()) else {
        return;
    };
    let i = site.slot;
    if i >= feedback::slot_count(v) {
        debug_assert!(false, "a construct slot past the vector");
        return;
    }
    let (key, value) = (feedback::key(v, i), feedback::value(v, i));
    let count = next_count(value);
    let target = site.callee;
    if key == HOLE || (key != UNDEFINED && key != target) {
        // Megamorphic for good.
        feedback::set_slot(rt, v, i, HOLE, count);
        return;
    }
    let Some((shape, field)) = cacheable(cx, site, callee, new_target, this) else {
        feedback::set_slot(rt, v, i, target, count);
        return;
    };
    if is_cell_bits(value) && key == target {
        // The handler of `target` already: the new shape (the old one died, or `prototype`
        // changed) and the count.
        let c = cell(value);
        object::wr(&rt.heap, c, cs::SHAPE, shape);
        object::wr(&rt.heap, c, cs::FIELD, int32_bits(field));
        object::wr(&rt.heap, c, cs::COUNT, count);
        return;
    }
    // GC point: `shape` lives in a Rust local; `target` in the caller's callee register.
    let c = rt.alloc(kind::IC_HANDLER, cs::SIZE);
    init(c, cs::KIND, int32_bits(hk::CONSTRUCT_SITE));
    init(c, cs::COUNT, count);
    init(c, cs::SHAPE, shape);
    init(c, cs::FIELD, int32_bits(field));
    // The GC may have cleared a dead key; the site is still this target's.
    feedback::set_slot(rt, v, i, target, c.to_value().to_bits());
}

/// The `prototype` field index of a handler whose constructor has a constant `prototype`
/// ([`is_constant`]), in fast mode and in dictionary mode: a hit does not look.
const CONSTANT_PROTOTYPE: i32 = -1;
/// The same for another constructor in dictionary mode: a hit comes from the table FIRST-SHAPE alone.
const DICTIONARY_PROTOTYPE: i32 = -2;

/// (initial shape, `prototype` field index) if a hit can make this construct's receiver: the
/// site's callee is `callee` itself (not bound) and new.target too, `this` is a new plain
/// object (not the hole of a derived constructor) whose shape's prototype is the value of
/// `callee`'s own `prototype` data property: a constant one ([`CONSTANT_PROTOTYPE`]), one in its
/// property table ([`DICTIONARY_PROTOTYPE`]), or in its fast-mode shape. Not a GC point.
fn cacheable(
    cx: &Cx,
    site: &CallSite,
    callee: u64,
    new_target: u64,
    this: u64,
) -> Option<(u64, i32)> {
    if site.spread || site.callee != callee || new_target != callee || this == HOLE {
        return None;
    }
    if !kind::is_function(callee) || !kind::is_object(this) {
        return None;
    }
    let mut shape = shape::shape_of(this);
    if !is_first_shape(shape) {
        // The receiver of a class with constant fields has them already (FIRST-FIELDS).
        shape = cx.rt().first_shapes.get(cx.rt(), new_target)?.shape();
    }
    let (p, attrs) = prototype_of(cx.rt(), callee)?;
    if !kind::is_object(p) || shape::proto(shape) != p {
        return None;
    }
    if is_constant(attrs) {
        return Some((shape, CONSTANT_PROTOTYPE));
    }
    let fs = shape::shape_of(callee);
    if shape::is_dictionary(fs) {
        return stays_data(attrs).then_some((shape, DICTIONARY_PROTOTYPE));
    }
    let found = shape::lookup(cx.rt(), fs, cx.rt().atom(Atom::Prototype))?;
    Some((shape, i32::from(found.details.field())))
}

/// The value and the attributes of the own data property `prototype` of the FUNCTION `f`. Not a GC
/// point.
fn prototype_of(rt: &Runtime, f: u64) -> Option<(u64, i32)> {
    object::own_get(f, rt.atom(Atom::Prototype)).filter(|&(_, a)| a & object::attr::ACCESSOR == 0)
}

/// True if the value of a data property with the attributes `attrs` never changes: not writable and
/// not configurable, as the `prototype` of a class, of a frozen function and of the constructors that
/// Babel writes for ES5.
fn is_constant(attrs: i32) -> bool {
    attrs & object::attr::WRITABLE == 0 && stays_data(attrs)
}

/// True if a data property with the attributes `attrs` stays one: not configurable, as the `prototype`
/// of each constructor with bytecode.
fn stays_data(attrs: i32) -> bool {
    attrs & object::attr::CONFIGURABLE == 0
}

// ---- the first shape of each constructor (FIRST-SHAPE) ------------------------------------------
//
// ```text
// Runtime::first_shapes (256 entries, Rust memory)      key: new.target, a FUNCTION cell
//   { key | its `prototype` | word0 of a new object | the shape, the function's ShapeId, size, place
//     | the constant fields }
//
//   the site hit of T0, `call::construct_receiver`           ── hit ──> the object    (T0 and Rust)
//        │ miss: the generic steps, then `put`
//   entry 25 of T1 text (`native::rt_construct_frame`)       ── hit ──> the object, in the TLAB
//        │ miss: the site handler, the object, then `put`, as T0 does; else entry 22
//
//   every GC (a weak source of the heap) ──> every entry empty
// ```
//
// The site handler holds one constructor of one site, and only `new F`. An entry here holds the
// first shape of the objects of a new.target, so it also answers a site with some constructors and
// `super(...)`.
//
// What a hit tests besides the key, by the kind of the function:
//
// | Function | `prototype` | Test |
// |---|---|---|
// | a class, a frozen function | not writable, not configurable: the value never changes | none |
// | another one, in fast mode | a data property | the function has the ShapeId of the entry, so the property is at the same place out of line; the value there is the one of the entry |
// | another one, in dictionary mode | not configurable: it stays a data property | the function has the ShapeId of the entry, so SLOTS is a property table; the words at the place of the entry are the key `prototype` and the value of the entry |
//
// A property table changes with no change of the ShapeId: a store writes the value, and a delete, a
// compaction or a new table moves `prototype` to another place. The key word tells that. The place stays
// inside the table, because the tables of an object only grow (`props::table_place`).
//
// Then the object of the hit is the one that the generic steps make: the read of a data property runs
// no JS, and the capacity of a constructor never changes (`slack.rs`).
//
// Weak: the table keeps nothing alive, and no entry outlives a GC, so no ShapeId and no address of a
// freed cell can match (the rule of `stub_cache.rs`).
//
// **The constant fields** (FIRST-FIELDS). `class C { x = 0; y = null; #z = 1 }` has an initializer that
// runs at the start of the constructor, before any other code of the program sees the object. If it
// only defines fields with constants ([`constant_initializer`]), each object looks the same after it:
//
// ```text
// new C  first time after a GC    an empty object; RunClassFieldsInitializer runs the initializer
//                                 (`slow::class_fields`), then `fields_end` keeps the shape and the values
// new C  later                    the object gets that shape and the values at once;
//                                 RunClassFieldsInitializer sees that it has properties: done
// ```
//
// - Only for a base class: its object is new and nobody has seen it. A derived class runs its
//   initializer after `super(...)` on an object that can come from anywhere.
// - The fields belong to 1 callee: `Reflect.construct(A, [], B)` and `Object.setPrototypeOf(D, B)` give
//   a new.target other callees, and then the object starts empty.
// - A define on such an object cannot throw and calls nothing, so nobody sees that no call was made.
//   (A stack that has no room for the frame of the initializer has room without it.)
// - The values need no root: the entry is gone at every GC.

/// log2 of the entries of [`FirstShapes`].
const FIRST_LOG2: u32 = 8;

/// The most fields of [`FirstFields`].
const FIELDS_MAX: usize = 12;

/// The most [`FirstFields`] between 2 GCs.
const FIELDS_LISTS: usize = 1024;

/// The fields that the initializer of a base class defines with constants (FIRST-FIELDS).
pub(crate) struct FirstFields {
    /// The class.
    callee: u64,
    /// Word0 of a new object with the fields.
    word0: u64,
    /// The fields, all in the object.
    count: usize,
    values: [u64; FIELDS_MAX],
}

/// 1 entry: a cache line. An empty one has key 0, which is no FUNCTION cell.
#[repr(C, align(64))]
pub(crate) struct FirstShape {
    /// The new.target.
    key: Cell<u64>,
    /// Its `prototype`, an object.
    proto: Cell<u64>,
    /// Word0 of a new object of [`FirstShape::shape`] (`Word0::pack`).
    word0: Cell<u64>,
    /// The first shape: a root shape of the kind OBJECT without properties.
    shape: Cell<u64>,
    /// The constant fields of a callee, or null. In [`FirstShapes::lists`] while the entry has its key.
    fields: Cell<*const FirstFields>,
    /// The ShapeId of the function; 0: its `prototype` never changes ([`is_constant`]).
    key_shape: Cell<u32>,
    /// The byte offset of the value of `prototype` in the function's SLOTS cell; with [`IN_TABLE`] that
    /// of its entry (key, value, attributes) in the function's property table.
    at: Cell<u32>,
    /// The size of the cell of a new object.
    size: Cell<u32>,
}

const _: () = assert!(size_of::<FirstShape>() == 64);

/// The bit of [`FirstShape::at`] for a function in dictionary mode. An offset is a multiple of 8.
const IN_TABLE: u32 = 1;

impl FirstShape {
    /// The shape of the entry.
    #[inline(always)]
    pub(crate) fn shape(&self) -> u64 {
        self.shape.get()
    }

    /// The receiver of a `[[Construct]]` of `callee` with the new.target of the entry, from the room of
    /// the TLAB; `None`: there is no room, and nothing changed. The object has the constant fields of
    /// `callee`, if they are known, so `callee` must run next. Not a GC point.
    #[inline(always)]
    pub(crate) fn receiver(&self, rt: &Runtime, callee: u64) -> Option<u64> {
        let size = self.size.get() as usize;
        let fields = self.fields.get();
        // SAFETY: a list lives until the next GC, which empties the entry first.
        let fields = unsafe { fields.as_ref() }.filter(|f| f.callee == callee);
        let word0 = fields.map_or(self.word0.get(), |f| f.word0);
        // SAFETY: `FirstShapes::put` and `fields_end` made the size and the words from live shapes of
        // the kind OBJECT, and a GC empties the entry before it can free them.
        let c = unsafe { rt.heap.alloc_in_tlab(size, word0) }?;
        if let Some(f) = fields {
            let mut i = 0;
            while i < f.count {
                // E2: the newest cell. `fields_end` checked that the fields are in the object.
                init(c, obj::FIXED + 8 * i, f.values[i]);
                i += 1;
            }
        }
        Some(c.to_value().to_bits())
    }

    fn copy_from(&self, e: &FirstShape) {
        self.key.set(e.key.get());
        self.proto.set(e.proto.get());
        self.word0.set(e.word0.get());
        self.shape.set(e.shape.get());
        self.fields.set(e.fields.get());
        self.key_shape.set(e.key_shape.get());
        self.at.set(e.at.get());
        self.size.set(e.size.get());
    }
}

/// 1 of so many requests to replace an entry of [`FirstShapes`] does it. A program with 600 classes at
/// 1 site lost 8% of its cycles with 32, 6% with 128 and 1% with 512: a new entry went before its
/// second use. An entry that a change of its function made wrong waits as long, or until a GC.
const REPLACE: u32 = 512;

/// The first shapes of an isolate (`Runtime::first_shapes`).
pub(crate) struct FirstShapes {
    entries: Rc<[FirstShape; 1 << FIRST_LOG2]>,
    /// The requests of [`FirstShapes::put`] that would replace an entry.
    replaced: Cell<u32>,
    /// The lists that entries have, until the next GC. (`Rc`: an entry keeps the address of its list.)
    lists: Rc<RefCell<Vec<Rc<FirstFields>>>>,
}

impl FirstShapes {
    /// The empty table of a new isolate; registers the flush with `heap`. Not a GC point.
    pub(crate) fn new(heap: &ep9_heap::Heap) -> FirstShapes {
        let all: Rc<MaybeUninit<[FirstShape; 1 << FIRST_LOG2]>> = Rc::new_zeroed();
        // SAFETY: an entry is `Cell`s of integers and a pointer: all zeros is a value of each.
        let entries = unsafe { all.assume_init() };
        let lists = Rc::new(RefCell::new(Vec::new()));
        let (e, l) = (Rc::clone(&entries), Rc::clone(&lists));
        heap.add_weak_source(move |_| {
            for e in e.iter() {
                e.key.set(0);
                e.fields.set(core::ptr::null());
            }
            l.borrow_mut().clear();
        });
        FirstShapes {
            entries,
            replaced: Cell::new(0),
            lists,
        }
    }

    /// The 2 entries for the function `f`: where it comes first, and where another one with the same
    /// place moves it.
    #[inline(always)]
    fn places(&self, f: u64) -> [&FirstShape; 2] {
        // A FUNCTION cell has 64 bytes or more, on 8.
        let i = ((f >> 3) ^ (f >> 9)) as usize & ((1 << FIRST_LOG2) - 1);
        [&self.entries[i], &self.entries[i ^ 1]]
    }

    /// The entry of the new.target `f`, any Value, if its first shape is still right. Not a GC point.
    #[inline(always)]
    pub(crate) fn get(&self, rt: &Runtime, f: u64) -> Option<&FirstShape> {
        let [mut e, second] = self.places(f);
        if e.key.get() != f {
            e = second;
            if e.key.get() != f {
                return None;
            }
        }
        let shape = e.key_shape.get();
        if shape == 0 {
            return Some(e);
        }
        let c = cell(f);
        // SAFETY: `f` is the key of an entry: a live FUNCTION cell.
        if unsafe { c.header() }.shape_id().get() != shape {
            return None;
        }
        // The function has the shape that `put` saw: SLOTS is a SLOTS cell with this field, or a
        // property table that is not smaller than the one that `put` saw.
        let (slots, at) = (cell(rd(c, obj::SLOTS)), e.at.get());
        let p = if at & IN_TABLE == 0 {
            rd(slots, at as usize)
        } else {
            let entry = (at - IN_TABLE) as usize;
            if rd(slots, entry) != rt.atom(Atom::Prototype) {
                return None;
            }
            rd(slots, entry + 8)
        };
        (p == e.proto.get()).then_some(e)
    }

    /// Makes `shape` the first shape of the objects that new.target `f` makes, when the table above
    /// has a test for the function `f`, its `prototype` is the prototype of `shape`, and `shape` is a
    /// fast shape of the kind OBJECT without properties. An entry in use goes only at each
    /// [`REPLACE`]th request: a site with more classes than the table holds, and a function whose
    /// `prototype` changes all the time, would write an entry for each object and never read it. Not a
    /// GC point.
    pub(crate) fn put(&self, rt: &Runtime, f: u64, shape: u64) -> Option<&FirstShape> {
        let [first, second] = self.places(f);
        let (a, b) = (first.key.get(), second.key.get());
        if a == f || b == f || (a != 0 && b != 0) {
            let n = self.replaced.get().wrapping_add(1);
            self.replaced.set(n);
            if !n.is_multiple_of(REPLACE) {
                return None;
            }
        }
        if !object::is_function(f) || !is_first_shape(shape) {
            return None;
        }
        let (p, attrs) = prototype_of(rt, f)?;
        if !kind::is_object(p) || shape::proto(shape) != p {
            return None;
        }
        let (key_shape, at) = if is_constant(attrs) {
            (0, 0)
        } else {
            let (fs, key) = (shape::shape_of(f), rt.atom(Atom::Prototype));
            let at = if !shape::is_dictionary(fs) {
                let found = shape::lookup(rt, fs, key)?;
                let (inside, _) = shape::field_layout(fs);
                let field = usize::from(found.details.field()).checked_sub(inside)?;
                (slf::DATA + 8 * field) as u32
            } else if stays_data(attrs) {
                crate::props::table_place(f, key)? as u32 | IN_TABLE
            } else {
                return None;
            };
            (rt.heap.shape_id_of(cell(fs)).get(), at)
        };
        let (capacity, _) = shape::field_layout(shape);
        let size = ep9_heap::layout::cell_size_for(obj::FIXED + 8 * capacity)?;
        let e = if b == f {
            second
        } else {
            if a != f {
                second.copy_from(first);
            }
            first
        };
        e.key.set(f);
        e.proto.set(p);
        e.word0.set(new_word0(rt, shape));
        e.shape.set(shape);
        e.fields.set(core::ptr::null());
        e.key_shape.set(key_shape);
        e.at.set(at);
        e.size.set(size as u32);
        Some(e)
    }
}

/// True for a fast shape of the kind OBJECT without properties: the first shape of an object.
fn is_first_shape(s: u64) -> bool {
    shape::is_shape(s)
        && shape::field_layout(s).1 == kind::OBJECT.get()
        && !shape::is_dictionary(s)
        && shape::count(s) == 0
}

/// Word0 of a new object with the fast shape `shape` of the kind OBJECT.
fn new_word0(rt: &Runtime, shape: u64) -> u64 {
    let (capacity, k) = shape::field_layout(shape);
    let id = rt.heap.shape_id_of(cell(shape));
    Word0::pack(id, ep9_heap::gc_state::WHITE, k, capacity as u16)
}

/// [`FirstShapes::put`] at a site whose handler has the first `shape` of `f` and the table has not (it
/// is empty after a GC), after the allocation of the object: in T0 ([`fast`]) and in entry 25 alike.
/// Not a GC point.
#[cold]
#[inline(never)]
pub(crate) fn put_first(rt: &Runtime, f: u64, shape: u64) {
    rt.first_shapes.put(rt, f, shape);
}

/// The first shape that the handler of the Call slot `i` of the vector `v` has for its constructor `f`,
/// the key of the slot. Not a GC point.
#[cold]
#[inline(never)]
pub(crate) fn site_shape(v: u64, i: u32, f: u64) -> Option<u64> {
    let h = feedback::value(v, i);
    if feedback::key(v, i) != f || !object::is_function(f) || !is_cell_bits(h) {
        return None;
    }
    hit_shape(f, h)
}

/// True if `receiver` has the fields of the class `callee` already, so that
/// `RunClassFieldsInitializer(callee, receiver)` has nothing left to do ([`FirstShape::receiver`]). The
/// receiver of a base class is a new object, which nothing but its initializer gives a property before
/// that call. Not a GC point.
#[inline(always)]
pub(crate) fn has_first_fields(callee: u64, receiver: u64) -> bool {
    if !object::is_function(callee) || !kind::is_object(receiver) {
        return false;
    }
    let fi = object::function_info(callee);
    fi.is_class_constructor() && !fi.is_derived() && shape::count(shape::shape_of(receiver)) != 0
}

/// True if the run of the initializer `f` of the class `callee` on `receiver` can end in
/// [`fields_end`]: a base class, a receiver with no property, constant fields. Not a GC point.
#[inline(always)]
pub(crate) fn keeps_fields(callee: u64, receiver: u64, f: u64) -> bool {
    if !object::is_function(callee) || !object::is_function(f) || !kind::is_object(receiver) {
        return false;
    }
    let fi = object::function_info(callee);
    fi.is_class_constructor()
        && !fi.is_derived()
        && constant_initializer(object::function_info(f))
        && is_first_shape(shape::shape_of(receiver))
}

/// What [`fields_end`] needs of the time before the initializer.
pub(crate) struct FieldsStart {
    shape: u64,
    new_target: u64,
    /// The initializer.
    f: u64,
}

/// Before the call of the initializer `f` of the class `callee` on `receiver`, from the constructor
/// frame on top of the VM stack: `Some` if [`fields_end`] can keep the fields after it. Not a GC point.
pub(crate) fn fields_start(
    rt: &Runtime,
    callee: u64,
    receiver: u64,
    f: u64,
) -> Option<FieldsStart> {
    let frame = FrameRef(rt.stack().fp());
    if !keeps_fields(callee, receiver, f) || frame.is_null() || frame.callee() != callee {
        return None;
    }
    let shape = shape::shape_of(receiver);
    // SAFETY: the header slot of the live top frame.
    let new_target = unsafe { *frame.0.offset(slot::NEW_TARGET) };
    Some(FieldsStart {
        shape,
        new_target,
        f,
    })
}

/// After the initializer of `callee` ran on `receiver`: the entry of new.target keeps the shape and the
/// values for the next objects. Not a GC point.
pub(crate) fn fields_end(rt: &Runtime, callee: u64, receiver: u64, start: &FieldsStart) {
    let now = shape::shape_of(receiver);
    let (capacity, k) = shape::field_layout(now);
    let count = shape::count(now);
    let c = cell(receiver);
    if shape::is_dictionary(now)
        || k != kind::OBJECT.get()
        || capacity != shape::field_layout(start.shape).0
        || shape::proto(now) != shape::proto(start.shape)
        || shape::elements_kind(now) != shape::elements_kind(start.shape)
        || count == 0
        || count > capacity.min(FIELDS_MAX)
        || rd(c, obj::SLOTS) != UNDEFINED
        || rd(c, obj::ELEMENTS) != UNDEFINED
        || shape::is_prototype_object(receiver)
    {
        // No later object of the class can have its fields at once: do not ask again.
        object::function_info(start.f)
            .slack_capacity
            .set(OTHER_FIELDS);
        return;
    }
    // No entry: the allocation of the object asked for one already.
    let t = &rt.first_shapes;
    let Some(e) = t.get(rt, start.new_target) else {
        return;
    };
    // (The capacity of a constructor never changes, so it is the shape that the object started with.)
    if e.shape() != start.shape {
        return;
    }
    // SAFETY: a list lives until the next GC, which empties the entry first.
    let known = unsafe { e.fields.get().as_ref() }.is_some_and(|f| f.callee == callee);
    let mut lists = t.lists.borrow_mut();
    if known || lists.len() == FIELDS_LISTS {
        return;
    }
    let list = Rc::new(FirstFields {
        callee,
        word0: new_word0(rt, now),
        count,
        values: core::array::from_fn(|i| {
            if i < count {
                rd(c, obj::FIXED + 8 * i)
            } else {
                UNDEFINED
            }
        }),
    });
    e.fields.set(Rc::as_ptr(&list));
    lists.push(list);
}

/// `FunctionInfo::slack_capacity` of a class field initializer, which is no constructor: 0 not read
/// yet, else one of these.
const CONSTANT_FIELDS: u8 = 1;
const OTHER_FIELDS: u8 = 2;

/// True if the field initializer `fi` only defines fields of its receiver, each with a constant: a
/// literal that is no object. The bytecode is read once. Not a GC point.
fn constant_initializer(fi: &FunctionInfo) -> bool {
    match fi.slack_capacity.get() {
        CONSTANT_FIELDS => true,
        OTHER_FIELDS => false,
        // Its first call compiles it (`lazy_eval.rs`).
        _ if fi.slot.kind_byte() == crate::dispatch::LAZY || fi.code.is_null() => false,
        _ => {
            let yes = fi.is_bytecode() && !fi.is_constructor() && only_constant_fields(fi);
            fi.slack_capacity
                .set(if yes { CONSTANT_FIELDS } else { OTHER_FIELDS });
            yes
        }
    }
}

/// The scan of [`constant_initializer`]. The names are constants of the bytecode, or private names:
/// a private name comes from a context slot into a register that is only the key of a private add. No
/// program writes that slot again: the value of a private name is not a value of the language. So every
/// run of 1 closure defines the same names with the same values.
#[cold]
#[inline(never)]
fn only_constant_fields(fi: &FunctionInfo) -> bool {
    use ep9_bytecode::Opcode as O;
    // SAFETY: a bytecode FunctionInfo's code is its unit function's bytecode, which the unit keeps at
    // this address while the info lives (`FunctionInfo::bytecode`).
    let code = unsafe { core::slice::from_raw_parts(fi.code, fi.code_len as usize) };
    #[derive(Clone, Copy, PartialEq)]
    enum Acc {
        /// A literal.
        Constant,
        /// The value of a context slot.
        Slot,
    }
    let mut acc = Acc::Constant; // undefined
    // The register with the value of a context slot.
    let mut name = None;
    let mut done = false;
    for insn in ep9_bytecode::Instructions::new(code) {
        let Ok(insn) = insn else {
            return false;
        };
        if done {
            return false;
        }
        match insn.opcode {
            O::LdaZero
            | O::LdaSmi
            | O::LdaUndefined
            | O::LdaNull
            | O::LdaTrue
            | O::LdaFalse
            | O::LdaConstant => acc = Acc::Constant,
            O::LdaContextSlot
            | O::LdaImmutableContextSlot
            | O::LdaCurrentContextSlot
            | O::LdaImmutableCurrentContextSlot => acc = Acc::Slot,
            O::Star if acc == Acc::Slot => name = Some(insn.register(0)),
            O::LdaCurrentContextSlotStar | O::LdaContextSlotStar => {
                acc = Acc::Slot;
                let to = insn.operand_count() - 1;
                name = Some(insn.register(to));
            }
            O::DefineNamedOwnProperty if insn.register(0).is_receiver() && acc == Acc::Constant => {
            }
            O::DefineKeyedOwnProperty
                if insn.register(0).is_receiver()
                    && Some(insn.register(1)) == name
                    && insn.operand(2) == i64::from(super::ic::private::ADD_FLAGS)
                    && acc == Acc::Constant => {}
            O::Return => done = true,
            _ => return false,
        }
    }
    done
}

/// The int32 at `off` of the handler `h` (tests).
#[cfg(test)]
pub(crate) fn handler_i32(h: u64, off: usize) -> i32 {
    rd_i32(cell(h), off)
}
