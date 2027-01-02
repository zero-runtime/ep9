//! Feedback (H16, OM-12 to OM-14): the lazy FeedbackVector of a function and its unit's slots.
//!
//! ```text
//! frame fp-4 ──> FunctionInfo.feedback ──> unit slot (UnitFeedback: a strong root range,
//!                 (null: no vector yet)     │   one Value per function, like `consts`)
//!                                           └─> FEEDBACK cell (kind 68)
//!                                                 +8   slot count (int32)
//!                                                 +16  FunctionInfo (native word)
//!                                                 +24  slot 0: key (weak) | value (strong)
//!                                                 +40  slot 1: ...       16 B per slot
//! ```
//!
//! Frame slot fp-3 keeps `new.target` (H14-Q1); T0 reaches the vector through the
//! FunctionInfo (fp-4), so a frame that is already running sees a new vector at once.
//!
//! When a function gets its vector (OM-13; `t` = `IsolateConfig::feedback_threshold`):
//!
//! | Where | What |
//! |---|---|
//! | T0 call fast path (`interp::ops::call_fast`) | counts the call; the call that reaches `t` goes cold |
//! | `slow::call` (every `Call*`/`Construct*` cold path; since M8-PLAN-D26 also before its native arms `call_native_cold` and `construct_native_cold`) | [`count_call`]: makes the vector before the frame push or the native entry, while the callee and the arguments are in caller registers |
//! | `interp::run` (an entry from Rust: scripts, host callbacks; `slow::count_entry`), and since M8-PLAN-D26 the Rust entry of native code (`native::enter_from_rust_with`, through `call::call_function_object`) | with the entry frame pushed: [`ensure`] for function 0 (a unit's entry code runs once), [`count_call`] for any other |
//! | budget poll at a `JumpLoop` (`slow::interrupt_at`) or at a call (`slow::call`) | [`ensure`]: a running function that has none gets one |
//!
//! `t = 0` makes the vector at the first call; `t = u32::MAX` never makes one (not even at a
//! poll). Every slot starts as (undefined, int32 0), except an IC slot that sites with
//! different names share: it starts megamorphic (`ic::init_vector`). Host functions and VM
//! stubs never get a vector. The key half is weak (cleared to undefined when its cell dies);
//! the value half is strong (OM-14). `ic.rs` reads and writes the slots of the named-property
//! and global sites.

use core::ptr::NonNull;

use ep9_heap::{AllocError, CellKind, CellPtr, CellSize, Heap, RootStrength, Tracer};
use ep9_mem::{CollectKept, KBox};
use ep9_value::Value;

use crate::kinds;
use crate::object::{cell, init, rd, rd_i32, wr};
use crate::runtime::Runtime;
use crate::unit::{FunctionInfo, LoadedUnit};
use crate::{external_ref::ExternalRef, frame::int32_bits};

/// One function's feedback slot: a Value (undefined or its FEEDBACK cell) in the unit's root
/// range.
pub(crate) type Slot = ep9_heap::Slot;

/// FEEDBACK cell layout (byte offsets).
pub(crate) mod fv {
    /// Slot count (int32).
    pub const COUNT: usize = 8;
    /// The FunctionInfo of the vector's function (native word).
    pub const INFO: usize = 16;
    /// First slot.
    pub const SLOTS: usize = 24;
    /// Bytes per slot.
    pub const SLOT_SIZE: usize = 16;
    /// Key word of a slot (weak).
    pub const KEY: usize = 0;
    /// Value word of a slot (strong).
    pub const VALUE: usize = 8;
}

/// A function with more feedback slots than this runs without a vector (a 256 MiB cell).
const MAX_SLOTS: usize = 1 << 24;

/// The feedback slots of one unit (`LoadedUnit::feedback`), one per function. Each holds
/// undefined until that function's vector exists.
pub(crate) struct UnitFeedback {
    slots: KBox<[Slot]>,
}

impl UnitFeedback {
    /// The feedback of a unit with `functions` functions, made in `LoadedUnit::load` before
    /// the unit's first allocation. Registers the slots as a strong root range.
    pub(crate) fn new(rt: &Runtime, functions: usize) -> UnitFeedback {
        let slots: KBox<[Slot]> = (0..functions)
            .map(|_| Slot::new(Value::UNDEFINED))
            .collect_kept()
            .into();
        // SAFETY: the slots live in a box that moves with this value into its LoadedUnit,
        // which the isolate keeps until the Runtime drops (`Runtime::units`). The heap is the
        // Runtime's first field, so it drops (with this range) before the box. Moving the box
        // does not move its slots. They hold `undefined` now and Value bits later (never 0).
        unsafe {
            rt.heap
                .add_root_range(NonNull::from(&slots[..]), RootStrength::Strong);
        }
        UnitFeedback { slots }
    }
}

/// The feedback slot of function `function_id` of `unit`, if it has one.
pub(crate) fn unit_slot(unit: &LoadedUnit, function_id: u32) -> Option<&Slot> {
    unit.feedback.slots.get(function_id as usize)
}

/// The FEEDBACK cell of `fi`, if it has one.
#[inline(always)]
pub(crate) fn vector(fi: &FunctionInfo) -> Option<u64> {
    let p = fi.feedback.get();
    // SAFETY: a non-null `feedback` points at a slot of the UnitFeedback of `fi`'s unit
    // ([`make`]), which lives as long as the isolate.
    (!p.is_null()).then(|| unsafe { (*p).bits() })
}

/// Counts one call of the bytecode function `fi` that has no vector yet, and makes the vector
/// on the call that reaches `threshold` (OM-13). GC point.
///
/// The caller has recorded its frame (`Runtime::enter`), and every Value it still needs is in
/// a frame, a root or a Rust local.
#[inline]
pub(crate) fn count_call(rt: &Runtime, threshold: u32, fi: &FunctionInfo) {
    if !fi.feedback.get().is_null() {
        return;
    }
    // Without a vector, `invocations` is below `threshold` (so at most u32::MAX - 1).
    let calls = fi.invocations.get() + 1;
    if calls < threshold {
        fi.invocations.set(calls);
    } else if threshold == u32::MAX {
        // Never: start the count again. The T0 fast path goes cold once per 2^32 - 1 calls.
        fi.invocations.set(0);
    } else {
        fi.invocations.set(calls);
        make(rt, fi);
    }
}

/// Makes the vector of the running bytecode function `fi` if it has none, unless the
/// threshold is `u32::MAX`. Callers: the budget poll at a `JumpLoop` (OM-13) or at a call
/// (`slow::call`), and the entry of a unit's entry code. GC point; same contract as
/// [`count_call`].
pub(crate) fn ensure(rt: &Runtime, threshold: u32, fi: &FunctionInfo) {
    if threshold != u32::MAX && fi.feedback.get().is_null() {
        make(rt, fi);
    }
}

/// Allocates the vector of the bytecode function `fi` (every slot (undefined, int32 0), a
/// shared IC slot megamorphic), stores it in the unit's slot and links `fi` to that slot. GC
/// point.
///
/// A function with more than [`MAX_SLOTS`] slots, or whose vector is too large for one
/// cell, gets none: its count starts again, so `invocations` stays below the threshold.
fn make(rt: &Runtime, fi: &FunctionInfo) {
    // The links of the optimized code that a unit may have for `fi`: more slots, behind those of `fi`.
    let links = crate::unit_hot::links(fi);
    // A debug copy never gets one: its function has it, and an IC of that one must not see the
    // steps of the copy (`debug/twin.rs`).
    if fi.is_debug_twin() {
        fi.invocations.set(0);
        return;
    }
    let Some(unit) = fi.loaded_unit() else {
        debug_assert!(false, "a feedback vector for a function without a unit");
        return;
    };
    let id = fi.function_id;
    let n = unit.unit.functions[id as usize].feedback_slots.len();
    if n > MAX_SLOTS {
        fi.invocations.set(0);
        return;
    }
    let more = links.map_or(0, crate::unit_links::count);
    let c = match rt
        .heap
        .alloc(kinds::FEEDBACK, fv::SLOTS + fv::SLOT_SIZE * (n + more))
    {
        Ok(c) => c,
        Err(AllocError::TooLarge) => {
            fi.invocations.set(0);
            return;
        }
        // v0: out of memory is fatal, as in `Runtime::alloc`.
        Err(e) => panic!("ep9: heap allocation failed: {e:?}"),
    };
    // E2: `c` is new and no GC point follows until it is linked. Keys stay `undefined` (the
    // allocator's pre-fill).
    init(c, fv::COUNT, int32_bits((n + more) as i32));
    init(c, fv::INFO, ExternalRef::new(fi).to_word());
    for i in 0..n {
        init(c, slot_offset(i) + fv::VALUE, int32_bits(0));
    }
    if let Some(words) = links {
        crate::unit_links::clear(words, c.to_value().to_bits(), n);
    }
    // A slot that sites with different names share gets no IC (still no GC point).
    crate::ic::init_vector(
        fi,
        &unit.unit.functions[id as usize].bytecode,
        c.to_value().to_bits(),
    );
    let slot = unit_slot(unit, id).expect("one feedback slot per unit function");
    // E3: a store into a root takes no barrier.
    slot.init(c.to_value());
    made(rt, fi, slot, c.to_value().to_bits());
}

#[inline(always)]
const fn slot_offset(i: usize) -> usize {
    fv::SLOTS + fv::SLOT_SIZE * i
}

/// The number of slots of the vector `v`.
#[inline(always)]
pub(crate) fn slot_count(v: u64) -> u32 {
    rd_i32(cell(v), fv::COUNT) as u32
}

/// The key word (weak) of slot `i` of the vector `v`.
#[inline(always)]
pub(crate) fn key(v: u64, i: u32) -> u64 {
    debug_assert!(i < slot_count(v));
    rd(cell(v), slot_offset(i as usize) + fv::KEY)
}

/// The value word (strong) of slot `i` of the vector `v`.
#[inline(always)]
pub(crate) fn value(v: u64, i: u32) -> u64 {
    debug_assert!(i < slot_count(v));
    rd(cell(v), slot_offset(i as usize) + fv::VALUE)
}

/// The value word of slot `i` of the vector of `fi`; `None` if there is no such slot.
pub(crate) fn value_at(fi: &FunctionInfo, i: u32) -> Option<u64> {
    vector(fi)
        .filter(|&v| i < slot_count(v))
        .map(|v| value(v, i))
}

/// Sets slot `i` of the vector `v` to (`key`, `value`), with the barrier.
pub(crate) fn set_slot(rt: &Runtime, v: u64, i: u32, key: u64, value: u64) {
    debug_assert!(i < slot_count(v));
    let c = cell(v);
    let off = slot_offset(i as usize);
    wr(&rt.heap, c, off + fv::KEY, key);
    wr(&rt.heap, c, off + fv::VALUE, value);
}

/// Sets the value word of slot `i` of the vector `v` to the int32 Value `count`, which needs no
/// barrier (E1).
#[inline(always)]
pub(crate) fn set_count(v: u64, i: u32, count: u64) {
    debug_assert!(i < slot_count(v) && crate::runtime::val(count).is_int32());
    crate::object::init(cell(v), slot_offset(i as usize) + fv::VALUE, count);
}

// ---- kind ----------------------------------------------------------------------------------
#[cfg(test)]
fn vector_size(c: CellPtr) -> usize {
    slot_offset(rd_i32(c, fv::COUNT) as usize)
}

/// `KEEP`: the keys are strong ([`ExecOptions::stable_facts`](crate::ExecOptions::stable_facts)).
fn trace_vector<const KEEP: bool>(c: CellPtr, t: &mut Tracer<'_>) {
    let n = rd_i32(c, fv::COUNT) as usize;
    // SAFETY: the heap passes a live FEEDBACK cell; its words [24, 24 + 16 n) are n
    // (key, value) Value pairs.
    let slots = unsafe { c.slots(fv::SLOTS, 2 * n) };
    for [key, value] in slots.as_chunks::<2>().0 {
        if KEEP {
            t.visit(key);
        } else {
            t.visit_weak(key);
        }
        t.visit(value);
    }
}

/// Registers the FEEDBACK cell kind.
pub(crate) fn register_kinds(heap: &Heap, keep: bool) {
    heap.register_kind(
        kinds::FEEDBACK,
        CellKind {
            name: "feedback",
            size: VECTOR_SIZE,
            trace: if keep {
                trace_vector::<true>
            } else {
                trace_vector::<false>
            },
        },
    )
    .expect("register the FEEDBACK kind");
}

/// The vector's FunctionInfo (the +16 native word).
#[cfg(test)]
pub(crate) fn info_of<'a>(v: u64) -> &'a FunctionInfo {
    // SAFETY: +16 of a FEEDBACK cell holds the native word of a unit FunctionInfo, which lives
    // as long as the isolate.
    unsafe { &*crate::frame::native_ptr::<FunctionInfo>(rd(cell(v), fv::INFO)) }
}

/// True if `v` is a FEEDBACK cell.
#[cfg(test)]
pub(crate) fn is_vector(v: u64) -> bool {
    kinds::cell_kind(v) == kinds::FEEDBACK.get()
}

// ---- size forms (V9 SWEEP-NOFNPTR) ---------------------------------------------------------

/// `vector_size` (the test reference) with no call: `slot_offset(n)`, `n` = the COUNT
/// slot.
const VECTOR_SIZE: CellSize = CellSize::Field(ep9_heap::FieldSize::int32(
    fv::COUNT,
    fv::SLOTS,
    fv::SLOT_SIZE,
));

/// The size form of this file's kind and the size function it replaces (the size-form test,
/// `tests/gc.rs`).
#[cfg(test)]
pub(crate) fn size_forms() -> Vec<(&'static str, CellSize, ep9_heap::SizeFn)> {
    vec![("feedback-vector", VECTOR_SIZE, vector_size)]
}

// ---- car 3 (the K set; its design 4.2): NL-1 stage 1 -----------------------------------------
// At the file end: no line above moves (the `path:line` cites of docs/adr and docs/plan).

/// The end of [`make`]: links `fi` to its unit slot `slot`, which holds the new vector `v`
/// now, and copies `v` into the vector word `FunctionInfo::vector` (NL-1; in every arm). The
/// only writer of both fields (the constructors set null and UNDEFINED), so the word is the
/// slot value whenever `feedback` is set: a slot keeps its vector for the life of the unit (a
/// strong root), and cells do not move.
#[inline(always)]
fn link(fi: &FunctionInfo, slot: &Slot, v: u64) {
    debug_assert_eq!(slot.bits(), v);
    fi.link_vector(slot, v);
}

// ---- T1 stage S4a: the VectorMade sample (at the file end, so no line above moves) ----

/// The end of [`make`]: [`link`], then the unit code of `fi`, if its unit has some (`unit_hot.rs`), then the
/// tier sample `HotReason::VectorMade` of `fi` (one null test with no tier hooks; `tier.rs`). After the link, so
/// the hook sees the vector, and the new cell is in its unit slot (a root). The unit code first: a forced tier
/// makes no code for a function that has some.
#[inline(always)]
fn made(rt: &Runtime, fi: &FunctionInfo, slot: &Slot, v: u64) {
    link(fi, slot, v);
    crate::unit_hot::vector_made(rt, fi);
    crate::tier::sample(rt, fi, crate::tier::HotReason::VectorMade);
}

// ---- the texts of T1 (`t1_call.rs`), at the file end, so no line above moves ----

/// The byte offset of the first slot from the vector, for the text of a construct: 2 words for each slot.
pub(crate) const FIRST_SLOT: usize = {
    assert!(fv::SLOT_SIZE == 16 && fv::KEY == 0 && fv::VALUE == 8);
    slot_offset(0)
};

/// The value word of slot `i` of the new vector `v`: an initializing store, before `v` is linked.
pub(crate) fn init_value(v: u64, i: u32, value: u64) {
    init(cell(v), slot_offset(i as usize) + fv::VALUE, value);
}

/// Sets the value word of slot `i` of the vector `v`, with the barrier; the key stays.
pub(crate) fn set_value(rt: &Runtime, v: u64, i: u32, value: u64) {
    debug_assert!(i < slot_count(v));
    wr(
        &rt.heap,
        cell(v),
        slot_offset(i as usize) + fv::VALUE,
        value,
    );
}
