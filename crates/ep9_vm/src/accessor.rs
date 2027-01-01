//! Accessor properties (§6.2.6, H17): the immutable ACCESSOR_PAIR cell, and the getter and
//! setter calls of `[[Get]]` and `[[Set]]`.
//!
//! ```text
//!  own property with attr::ACCESSOR      value slot (shape field or dictionary entry)
//!    attrs = ACCESSOR | e | c  ──────────>  ACCESSOR_PAIR  +8 getter  +16 setter
//! ```
//!
//! | Kind | Id | Layout (byte offsets) | Size |
//! |---|---|---|---|
//! | ACCESSOR_PAIR | 67 | +8 `[[Get]]`, +16 `[[Set]]`: a callable, or undefined when absent | 24 |
//!
//! Rules (JSC style, plan §2 row 6):
//! - A pair never changes after it is made. `[[DefineOwnProperty]]` builds a new pair from
//!   the old halves and the descriptor, and stores it in place of the old one
//!   (`property::define_own_property`). So a pair that some code has read stays a true
//!   snapshot of the property it came from.
//! - An accessor property has no `WRITABLE` bit. Code that reads raw property storage
//!   (`props::own_get`, `own_entry`, `own_value_or_proto`) gets the pair for an accessor and
//!   must test `attr::ACCESSOR` before it uses the value as a JS value. A pair never reaches
//!   JS: `[[Get]]` calls its getter and `[[GetOwnProperty]]` splits it into `get` and `set`.
//! - Replacing the pair of a prototype bumps the epoch (`shape::note_change`), so an IC that
//!   caches a getter or setter found on a prototype is valid while the epoch holds.

use ep9_bytecode::{Opcode, OperandScale};
use ep9_heap::{CellKind, CellPtr, CellSize, Heap, Tracer};
use ep9_value::Throw;

use crate::call;
use crate::conv::Res;
use crate::descriptor::Desc;
use crate::frame::UNDEFINED;
use crate::ic::{self, known_cell};
use crate::interp::Cx;
use crate::kinds::{self as kind, is_callable};
use crate::object::{self, attr, cell, init, rd, trace_from_8};
use crate::runtime::Runtime;

pub(crate) mod pairf {
    pub const GET: usize = 8;
    pub const SET: usize = 16;
    pub const SIZE: usize = 24;
}

fn trace_pair(c: ep9_heap::CellPtr, t: &mut Tracer<'_>) {
    trace_from_8(c, t, pairf::SIZE);
}

/// Registers the ACCESSOR_PAIR cell kind.
pub(crate) fn register_kinds(heap: &Heap) {
    heap.register_kind(
        kind::ACCESSOR_PAIR,
        CellKind {
            name: "accessor-pair",
            size: CellSize::Fixed(pairf::SIZE),
            trace: trace_pair,
        },
    )
    .expect("register a VM cell kind");
}

/// A new pair of `get` and `set` (each a callable or undefined). GC point: both live in Rust
/// locals (conservative scan) across the allocation.
pub(crate) fn new_pair(rt: &Runtime, get: u64, set: u64) -> u64 {
    debug_assert!(get == UNDEFINED || is_callable(get));
    debug_assert!(set == UNDEFINED || is_callable(set));
    let c = rt.alloc(kind::ACCESSOR_PAIR, pairf::SIZE);
    init(c, pairf::GET, get);
    init(c, pairf::SET, set);
    c.to_value().to_bits()
}

/// True if `v` is an ACCESSOR_PAIR cell.
#[inline]
pub(crate) fn is_pair(v: u64) -> bool {
    kind::cell_kind(v) == kind::ACCESSOR_PAIR.get()
}

/// `[[Get]]` of a pair: a callable or undefined.
#[inline]
pub(crate) fn getter(pair: u64) -> u64 {
    debug_assert!(is_pair(pair));
    rd(cell(pair), pairf::GET)
}

/// `[[Set]]` of a pair: a callable or undefined.
#[inline]
pub(crate) fn setter(pair: u64) -> u64 {
    debug_assert!(is_pair(pair));
    rd(cell(pair), pairf::SET)
}

/// The complete descriptor of a stored property: an accessor descriptor (`get`, `set`,
/// `enumerable`, `configurable`) if `attrs` has `attr::ACCESSOR`, else a data descriptor.
pub(crate) fn stored_desc(v: u64, attrs: i32) -> Desc {
    if attrs & attr::ACCESSOR == 0 {
        return Desc::data(v, attrs);
    }
    Desc {
        get: Some(getter(v)),
        set: Some(setter(v)),
        enumerable: Some(attrs & attr::ENUMERABLE != 0),
        configurable: Some(attrs & attr::CONFIGURABLE != 0),
        ..Desc::default()
    }
}

/// The getter step of OrdinaryGet (§10.1.8.1 steps 4-7): undefined without a getter, else
/// `Call(getter, receiver)`. Runs JS (GC point).
#[cold]
#[inline(never)]
pub(crate) fn call_getter(cx: &mut Cx, pair: u64, receiver: u64) -> Res<u64> {
    let g = getter(pair);
    if g == UNDEFINED {
        return Ok(UNDEFINED);
    }
    // A primitive receiver has neither the direct read nor the short call.
    if !kind::is_object(receiver) {
        return call::call_function(cx, g, receiver, &[]);
    }
    // A getter that only reads a field of its receiver: the read, with no call.
    if let Some(v) = direct_read(cx.rt(), g, receiver) {
        return Ok(v);
    }
    // GC: `g` and `receiver` live in Rust locals; the call copies them into its frame.
    match call::call_accessor(cx, g, receiver, None) {
        0 => Err(Throw),
        v => Ok(v),
    }
}

/// The setter step of OrdinarySetWithOwnDescriptor (§10.1.9.2 steps 4-7): false without a
/// setter, else `Call(setter, receiver, «v»)` and true. Runs JS (GC point).
#[cold]
#[inline(never)]
pub(crate) fn call_setter(cx: &mut Cx, pair: u64, receiver: u64, v: u64) -> Res<bool> {
    let s = setter(pair);
    if s == UNDEFINED {
        return Ok(false);
    }
    match call::call_accessor(cx, s, receiver, Some(v)) {
        0 => Err(Throw),
        _ => Ok(true),
    }
}

// ---- a getter that only reads a field (GETTER-DIRECT) -------------------------------------------
//
// `get x() { return this._x }` and `get x() { return this.#x }` are the usual getters of a class.
// Their whole run is one load that the feedback of the getter knows already:
//
// ```text
//  body of the getter                            the answer comes from
//  GetNamedProperty <this>, name, slot; Return   the IC entry `slot` of the getter's own vector
//  LdaCurrentContextSlot i;                      the private name in slot i of the getter's context,
//    GetKeyedProperty <this>, slot; Return         then its load case in the stub cache (ic/private.rs)
//
//  a hit of that cache  ─► the value: no frame, no call
//  anything else        ─► the call, as before (it also fills the caches)
// ```
//
// Why the result is the one of the call:
// - A hit of either cache reads a data property (or says that no object of the chain has the
//   name): it runs no JS, does not throw and does not allocate. So no step is left out that JS can
//   see, and no error needs a stack line of the getter.
// - The receiver is an object, so OrdinaryCallBindThis (§10.2.1.2) gives it to the body as it is,
//   in sloppy and in strict code. A primitive receiver takes the call.
// - A class constructor has code too, but its [[Call]] throws (§10.2.1 step 2): it takes the call.
// - The test reads bytecode, which never changes. So nothing is kept beside the pair: the caller
//   reads the pair of the property at each load, as for the call (H17 "Accessor ICs").
// - A hit has no code of its realm to run, so a getter of another realm needs no switch.
// - A proxy, a changed shape, a missing private name, a getter that has not run often enough to
//   have a vector: no case, so the call.

/// The one-byte register operand of `this`.
const THIS: u8 = 0xFF;
const _: () = {
    use crate::frame::slot;
    use crate::interp::dsl::R;
    assert!(R::from_operand(THIS as i8 as i32).0 == slot::RECEIVER);
    let s = OperandScale::Single;
    assert!(Opcode::GetNamedProperty.info().size(s) == 4);
    assert!(Opcode::LdaCurrentContextSlot.info().size(s) == 2);
    assert!(Opcode::GetKeyedProperty.info().size(s) == 3);
};

/// `[[Get]]` of the ACCESSOR_PAIR cell `pair`: [`getter`] with no test of the word.
#[inline(always)]
pub(crate) fn getter_of(pair: CellPtr) -> u64 {
    rd(pair, pairf::GET)
}

/// `[[Set]]` of the ACCESSOR_PAIR cell `pair`: [`setter`] with no test of the word.
#[inline(always)]
pub(crate) fn setter_of(pair: CellPtr) -> u64 {
    rd(pair, pairf::SET)
}

/// What the call of `g` with `this` = `o` gives, if the body of `g` only reads a field of `this`
/// and a cache has the case (above); `None`: call it. `g` is a callable or undefined, `o` an object
/// (both callers know it). The first opcode of `g` is the first test that most other getters fail, so
/// they lose little time here. No allocation, no JS, no call: not a GC point.
#[inline(always)]
pub(crate) fn direct_read(rt: &Runtime, g: u64, o: u64) -> Option<u64> {
    debug_assert!(kind::is_object(o), "a primitive receiver takes the call");
    if g == UNDEFINED {
        return None;
    }
    debug_assert!(is_callable(g));
    let f = known_cell(g);
    // SAFETY: `f` is live (crate invariant, object.rs).
    if unsafe { f.header() }.kind() != kind::FUNCTION.get() {
        return None;
    }
    let fi = object::function_info(g);
    // A function with a vector ran before: it has bytecode, and it is compiled.
    if fi.vector.get() == UNDEFINED {
        return None;
    }
    direct_read_of(rt, fi, f, o)
}

/// [`direct_read`] of the FUNCTION cell `f`, whose info `fi` has a vector.
#[inline(always)]
pub(crate) fn direct_read_of(
    rt: &Runtime,
    fi: &crate::unit::FunctionInfo,
    f: CellPtr,
    o: u64,
) -> Option<u64> {
    debug_assert!(fi.is_bytecode() && fi.vector.get() != UNDEFINED);
    let code = fi.code;
    // SAFETY: `code` is verified bytecode. Each byte that is read lies in an instruction whose
    // start is known, or it is the opcode byte after an instruction that does not end the
    // function (`&&` stops at the first byte that does not fit). Every opcode here is a one-byte
    // form, whose sizes the asserts above check.
    let at = |i: usize| unsafe { *code.add(i) };
    const NAMED: u8 = Opcode::GetNamedProperty as u8;
    const CONTEXT: u8 = Opcode::LdaCurrentContextSlot as u8;
    const KEYED: u8 = Opcode::GetKeyedProperty as u8;
    const RETURN: u8 = Opcode::Return as u8;
    let v = match at(0) {
        // The [[Call]] of a class constructor throws.
        NAMED if at(1) == THIS && at(4) == RETURN && !fi.is_class_constructor() => {
            ic::load_this(rt, fi, o, u32::from(at(3)), u32::from(at(2)))
        }
        CONTEXT
            if at(2) == KEYED && at(3) == THIS && at(5) == RETURN && !fi.is_class_constructor() =>
        {
            // A step or a breakpoint in the getter needs its frame (`debug/`).
            if fi.slot.is_debug_copy() {
                return None;
            }
            // While the getter records, its keyed load does (`profile::record_keyed_cold`), so it runs
            // until the bits are there.
            if crate::profile::records_now(fi) && !ic::private::recorded(fi, u32::from(at(4)), o) {
                return None;
            }
            let c = known_cell(rd(f, object::fun::CONTEXT));
            ic::private::load_this(rt, o, object::context_slot(c, u32::from(at(1)))?)
        }
        _ => None,
    };
    #[cfg(test)]
    DIRECT_READS.with(|n| n.set(n.get() + u32::from(v.is_some())));
    v
}

/// The first 2 bytes of the body `return this.name`, and its last one, at 4 (`t1_call::access_text`): the slot
/// is at 3.
pub(crate) const FIELD_READ: (u32, u8) = (
    Opcode::GetNamedProperty as u32 | (THIS as u32) << 8,
    Opcode::Return as u8,
);

/// The first byte of the body `return this.#name`, and the 2 at 2: its last one is at 5.
pub(crate) const PRIVATE_READ: (u32, u32) = (
    Opcode::LdaCurrentContextSlot as u32,
    Opcode::GetKeyedProperty as u32 | (THIS as u32) << 8,
);

/// False if [`direct_read`] has no answer for a getter `fi`: its code is neither of the 2 bodies. Two or
/// three bytes are read, so a caller that pushes the frame of the getter itself asks this first
/// (`interp::access_short`, `native::rt_access_frame`; the text of a site asks for the same bytes).
///
/// # Safety
/// `fi` has bytecode.
#[inline(always)]
pub(crate) unsafe fn may_read_field(fi: &crate::unit::FunctionInfo) -> bool {
    // SAFETY: caller contract; the bytes are those of `direct_read`: an opcode, and the one after 1 or 2
    // instructions that do not end the function.
    let at = |i: usize| unsafe { *fi.code.add(i) };
    match at(0) {
        op if op == Opcode::GetNamedProperty as u8 => at(4) == Opcode::Return as u8,
        op if op == Opcode::LdaCurrentContextSlot as u8 => {
            at(2) == Opcode::GetKeyedProperty as u8 && at(5) == Opcode::Return as u8
        }
        _ => false,
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: how many getters [`direct_read`] answered with no call.
    pub(crate) static DIRECT_READS: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}
