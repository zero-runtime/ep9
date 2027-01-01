//! No machine code of a program's function starts while a debugger is connected (H24, H14).
//!
//! ```text
//! connect:    slot { Baseline | AotBaseline | AotOpt | Opt, code } --> { Interp, bytecode }   kept aside
//!             tier.rs makes no new code, unit_hot.rs installs none (`debug::connected`)
//!             a frame that runs T1 code goes on in the interpreter (`leave.rs`)
//! disconnect: the kept slot comes back; Opt does not, and its function can get hot again
//! ```
//!
//! Baseline code has no invalidation of its own, so nothing that the session changed can make it
//! wrong. Optimized code can lose a dependency while no slot names it, so it stays out.

use crate::dispatch::DispatchKind;
use crate::runtime::Runtime;
use crate::unit::{FunctionInfo, LoadedUnit};

use super::DebugState;

/// A slot with machine code that waits for the end of the session.
pub(super) struct Parked {
    info: *const FunctionInfo,
    kind: DispatchKind,
    form: u8,
    entry: usize,
}

/// Takes the machine code of the functions of `unit` out of their slots.
pub(super) fn park(d: &DebugState, unit: &LoadedUnit) {
    for info in &unit.infos {
        let Some(kind) = info.slot.kind().filter(|&k| k != DispatchKind::Interp) else {
            continue;
        };
        let slot = Parked {
            info,
            kind,
            form: info.slot.form(),
            entry: info.slot.entry(),
        };
        let key = core::ptr::from_ref(info).addr();
        d.parked.borrow_mut().insert(key, slot);
        info.install_bytecode();
    }
}

/// Puts the slots back.
pub(super) fn unpark(rt: &Runtime, d: &DebugState) {
    for (_, p) in d.parked.take() {
        // SAFETY: the info of a unit function lives until the isolate drops.
        let info = unsafe { &*p.info };
        if info.slot.kind() != Some(DispatchKind::Interp) {
            continue;
        }
        if p.kind == DispatchKind::Opt {
            crate::tier::forget(rt, info);
        } else {
            info.install(p.kind, p.entry, p.form);
        }
    }
    crate::unit_hot::session_ended(rt);
}

/// Whether a frame of `info` can run machine code: it has some, or had some.
pub(super) fn had_code(info: &FunctionInfo) -> bool {
    crate::tier::installed(info) || has_unit_code(info)
}

/// Code that a frame can leave at the end of each call: T1 text of the JIT, where each register of the frame is in
/// its slot, or the code of a unit. T2 code and optimized code of a unit have this kind too: at each call out of it each
/// register that the bytecode still reads is in its slot. One that it reads no more can have an old value, and a
/// client that came while the frame waited sees that one.
fn is_t1_text(kind: DispatchKind) -> bool {
    matches!(kind, DispatchKind::Baseline | DispatchKind::AotBaseline)
}

fn has_unit_code(info: &FunctionInfo) -> bool {
    info.code_set
        .get()
        .is_some_and(|u| !u.set.objects.is_empty())
}

/// Whether that machine code can be another one than T1 code: optimized code or the code of a unit
/// file. A frame of it can have a register in a machine register.
pub(super) fn optimized(d: &DebugState, info: &FunctionInfo) -> bool {
    let parked = d.parked.borrow();
    has_unit_code(info)
        || parked
            .get(&core::ptr::from_ref(info).addr())
            .is_some_and(|p| !is_t1_text(p.kind))
}

/// Whether a caller can have called machine code of `info` as a function of its own: code that is not
/// of form T. Then the caller, not the header of the frame, has the pc where the caller goes on.
pub(super) fn is_nested(d: Option<&DebugState>, info: &FunctionInfo) -> bool {
    let key = core::ptr::from_ref(info).addr();
    match d.and_then(|d| d.parked.borrow().get(&key).map(|p| (p.kind, p.form))) {
        Some((kind, form)) => !is_t1_text(kind) || form != crate::dispatch::FORM_THREADED,
        None => had_code(info) || info.slot.kind().is_some_and(|k| k != DispatchKind::Interp),
    }
}
