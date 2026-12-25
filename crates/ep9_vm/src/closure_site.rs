//! The fast bodies of `CreateClosure`, `CreateFunctionContext` and `CreateBlockContext`
//! (CLOSURE-SITE): the cell is made in the handler, from the first run of the instruction on.
//!
//! ```text
//!  CreateClosure          a function with code, no generator, not async  ─► a FUNCTION cell   (closure)
//!  Create{Function,Block}Context                                         ─► a CONTEXT cell    (context)
//!  every other case                                                      ─► slow::create_*    (cold)
//! ```
//!
//! Neither body reads a feedback vector: a function that runs once makes its closures as fast as a hot
//! one. The lazy `prototype` of a function stays lazy (`exotic.rs`).
//!
//! A debug build keeps the bodies out of the handlers: its match loop would get their locals into its
//! own native frame (`ep9_tier` t1_run nests one loop per call). So they take and give words only: a
//! handler that passes the address of a local makes no tail call (`call::forward_frame`).

use ep9_bytecode::ScopeKind;

use crate::error::FrameRef;
use crate::external_ref::ExternalRef;
use crate::frame::{int32_bits, slot};
use crate::function_info::fi_flags;
use crate::interp::Cx;
use crate::object::{ctxf, fun, init, obj};
use crate::runtime::{Atom, Root};
use crate::{kinds, shape};

/// The in-object slots `length` and `name` of a FUNCTION cell, and its size.
const SLOTS: usize = obj::FIXED + 8 * fun::FIXED;
const SIZE: usize = SLOTS + 8 * fun::CAPACITY as usize;

/// `CreateClosure` of function constant `k` at `pc` of the live top frame `fp`: `object::new_function`
/// for a plain function of the running unit. 0 for the cold body: a generator or an async function (they
/// have another shape), the first closure of the realm. A stub of a lazy unit has the length and the
/// name of its function; the closure gets the compiled function if there is one (`lazy_eval` Z3).
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn closure(cx: &mut Cx, fp: *mut u64, pc: *const u8, k: u32) -> u64 {
    const OTHER: u32 = fi_flags::GENERATOR | fi_flags::ASYNC | fi_flags::ASYNC_GENERATOR;
    let fi = FrameRef(fp).info();
    let Some(u) = fi.loaded_unit() else {
        return 0;
    };
    // The verifier checks that `k` is a function constant; the slot has its id (`unit.rs`).
    let id = fi.constant(k) as u32 as usize;
    let Some(target) = u.infos.get(id) else {
        return 0;
    };
    let rt = cx.rt();
    if target.flags & OTHER != 0 {
        return 0;
    }
    let Some(shape) = shape::made_function_shape(rt) else {
        return 0;
    };
    let name = match u.unit.functions[id].name {
        Some(n) => u.string(n.index()),
        None => rt.atom(Atom::Empty),
    };
    rt.enter(fp, pc);
    // GC point: the shape is in a root, the name in the unit, the context in the frame.
    let f = rt.alloc(kinds::FUNCTION, SIZE);
    // The size function reads the in-object count: set it before the next GC point.
    // SAFETY: `f` is the new live cell.
    unsafe { f.header() }.set_flags(u16::from(fun::CAPACITY));
    shape::install(rt, f.to_value().to_bits(), shape);
    // The cell is the newest one (E2).
    let info = crate::lazy_eval::info_for_closure(target);
    init(f, fun::INFO, ExternalRef::new(info).to_word());
    init(f, fun::CONTEXT, context_of(fp));
    init(f, fun::REALM, rt.root(Root::Realm));
    init(f, SLOTS, int32_bits(target.length as i32));
    init(f, SLOTS + 8, name);
    let f = f.to_value().to_bits();
    #[cfg(test)]
    crate::interp::slow::CLOSURES_DIRECT.with(|n| n.set(n.get() + 1));
    f
}

/// `CreateFunctionContext` (`slots`: its slot count) and `CreateBlockContext` (`block`: the scope has the
/// count) of scope constant `k`: `object::new_context`. 0 for the cold body: a With scope (it refuses it).
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) fn context(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    k: u32,
    slots: u32,
    block: bool,
) -> u64 {
    let fi = FrameRef(fp).info();
    let Some(u) = fi.loaded_unit() else {
        return 0;
    };
    let id = fi.constant(k) as u32 as usize;
    let (Some(record), Some(scope)) = (u.context_scopes.get(id), u.unit.scopes.get(id)) else {
        return 0;
    };
    if scope.kind == ScopeKind::With {
        return 0;
    }
    let len = if block {
        scope.slots.len()
    } else {
        slots as usize
    };
    let rt = cx.rt();
    rt.enter(fp, pc);
    // GC point: the previous context is in the frame. Each slot is `undefined`.
    let c = rt.alloc(kinds::CONTEXT, ctxf::SLOTS + 8 * len);
    init(c, ctxf::PREVIOUS, context_of(fp));
    init(c, ctxf::SCOPE, ExternalRef::new(record).to_word());
    init(c, ctxf::LENGTH, int32_bits(len as i32));
    #[cfg(test)]
    CONTEXTS.with(|n| n.set(n.get() + 1));
    c.to_value().to_bits()
}

/// The current context of the live frame `fp`.
#[inline(always)]
fn context_of(fp: *mut u64) -> u64 {
    // SAFETY: header slots lie below `fp` of the live frame.
    unsafe { *fp.offset(slot::CONTEXT) }
}

#[cfg(test)]
thread_local! {
    /// Tests: the contexts that [`context`] made.
    pub(crate) static CONTEXTS: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}
