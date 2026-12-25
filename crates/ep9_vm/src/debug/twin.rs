//! The debug copy of a function (H24 Q3 "debug copy": an Interp variant that exists only for a
//! debugger).
//!
//! ```text
//! closure +32 --> O  FunctionInfo of the unit          O.slot = { DEBUG_COPY, address of D }
//! frame  fp-4 --> D  Twin { info, code, arms }         D.slot = { Interp, D.code }
//!                    D.code: the bytes of O, OP_DEBUG_TRAP at each armed location
//! ```
//!
//! Only frames name D. It has the function id, the constants, the handlers and the position table of
//! O through its unit, so every reader of a frame finds the same things. It has no feedback vector
//! (`feedback::make`), so no inline cache of O sees a step of the copy, and no tier takes it
//! (`FunctionInfo::debug_twin`). A reader of the bytes at `FunctionInfo::code` meets trap bytes in D:
//! the pristine bytes are those of the unit ([`Twin::original`]).

use core::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use ep9_bytecode::{Instructions, Opcode};

use crate::feedback;
use crate::frame::{UNDEFINED, int32_bits};
use crate::interp::OP_DEBUG_TRAP;
use crate::runtime::Runtime;
use crate::select::{self, CodeSet, Pick, Policy, Session};
use crate::unit::FunctionInfo;

use super::{DebugState, Script, state};

/// Why a location is armed: a bit each.
pub(super) const USER: u8 = 1;
/// A `debugger` statement.
pub(super) const STATEMENT: u8 = 2;
/// A one-shot trap of a step.
pub(super) const STEP: u8 = 4;
/// The test mode.
const STRESS: u8 = 8;
/// A one-shot trap at a call, for a step that ends in another frame than its first one.
pub(super) const STEP_CALL: u8 = 16;
/// A one-shot trap at the first instruction, for a request that waits ([`to_serve`]).
pub(super) const POLL: u8 = 32;

/// The debug copy of a function. `info` is the first field: a frame of the copy has the address of
/// the twin.
#[repr(C)]
pub(super) struct Twin {
    info: FunctionInfo,
    origin: *const FunctionInfo,
    code: *mut u8,
    arms: RefCell<BTreeMap<u32, u8>>,
    /// The armed instructions that run now: their bytes are pristine ([`Twin::start`]).
    running: RefCell<Vec<u32>>,
    /// It has the traps of a step (`step::flood`).
    pub flooded: Cell<bool>,
}

impl Drop for Twin {
    fn drop(&mut self) {
        let bytes = core::ptr::slice_from_raw_parts_mut(self.code, self.info.code_len as usize);
        // SAFETY: the pointer and the length of the box that `make` took apart.
        drop(unsafe { Box::from_raw(bytes) });
    }
}

impl Twin {
    /// The twin whose info `info` is, for the info of a frame.
    pub(super) fn of(info: &FunctionInfo) -> Option<&Twin> {
        if !info.is_debug_twin() {
            return None;
        }
        let at = core::ptr::from_ref(info).addr();
        // SAFETY: only `make` gives an info the bit, as the first field of a twin whose address it
        // exposed; twins live as long as the isolate.
        Some(unsafe { &*core::ptr::with_exposed_provenance::<Twin>(at) })
    }

    /// The function.
    pub(super) fn origin(&self) -> &FunctionInfo {
        // SAFETY: the info of a unit function lives until the isolate drops, as the twin.
        unsafe { &*self.origin }
    }

    /// The bytes with no trap.
    pub(super) fn original(&self) -> &[u8] {
        pristine(self.origin())
    }

    /// What armed the location.
    pub(super) fn arms_at(&self, offset: u32) -> u8 {
        self.arms.borrow().get(&offset).copied().unwrap_or(0)
    }

    /// Puts the byte that the copy must have at `offset`: a trap if it is armed.
    pub(super) fn set_byte(&self, offset: u32, trap: bool) {
        let byte = if trap {
            OP_DEBUG_TRAP
        } else {
            self.original()[offset as usize]
        };
        // SAFETY: `offset` is below `code_len` (the read above, or an armed offset), and nobody
        // holds a reference into the bytes across a call.
        unsafe { self.code.add(offset as usize).write(byte) };
    }

    /// Before the instruction at the armed `offset` runs: its byte is the pristine one.
    pub(super) fn start(&self, offset: u32) {
        self.running.borrow_mut().push(offset);
        self.set_byte(offset, false);
    }

    /// After it ran: a trap again, if it is still armed.
    pub(super) fn finish(&self, offset: u32) {
        let mut running = self.running.borrow_mut();
        if let Some(i) = running.iter().rposition(|&o| o == offset) {
            running.remove(i);
        }
        drop(running);
        self.set_byte(offset, self.arms_at(offset) != 0);
    }

    /// A new frame of the copy, also one that an armed instruction of the copy reached through Rust
    /// code (a callback): it must meet that trap too. The instruction has read its byte.
    pub(super) fn entered(&self) {
        for offset in self.running.take() {
            self.set_byte(offset, self.arms_at(offset) != 0);
        }
    }

    pub(super) fn info(&self) -> &FunctionInfo {
        &self.info
    }

    pub(super) fn address(&self) -> *const Twin {
        self
    }

    fn add(&self, offset: u32, bit: u8) {
        *self.arms.borrow_mut().entry(offset).or_insert(0) |= bit;
        self.set_byte(offset, true);
    }

    /// Takes `bit` from every location.
    pub(super) fn remove_all(&self, bit: u8) {
        let mut gone = Vec::new();
        self.arms.borrow_mut().retain(|&offset, bits| {
            *bits &= !bit;
            if *bits == 0 {
                gone.push(offset);
            }
            *bits != 0
        });
        for offset in gone {
            self.set_byte(offset, false);
        }
    }

    fn is_armed(&self) -> bool {
        !self.arms.borrow().is_empty()
    }
}

/// The verified bytes of the unit function `info` (or of its copy), with no trap.
pub(super) fn pristine(info: &FunctionInfo) -> &[u8] {
    let unit = info.loaded_unit().expect("a function of a unit");
    &unit.unit.functions[info.function_id as usize].bytecode
}

/// [`pristine`], `None` for a function that has no bytecode.
pub(super) fn pristine_of(info: &FunctionInfo) -> Option<&[u8]> {
    (info.is_bytecode() && info.loaded_unit().is_some()).then(|| pristine(info))
}

/// The function whose info a frame has: `info` itself, or the function of a copy.
pub(crate) fn origin(info: &FunctionInfo) -> *const FunctionInfo {
    Twin::of(info).map_or(core::ptr::from_ref(info), |t| t.origin)
}

/// Whether a frame with the info `running` runs `function`: its own bytes, or its debug copy.
#[inline(always)]
pub(crate) fn runs(running: &FunctionInfo, function: &FunctionInfo) -> bool {
    core::ptr::eq(running, function) || is_copy(running, function)
}

#[cold]
#[inline(never)]
fn is_copy(running: &FunctionInfo, function: &FunctionInfo) -> bool {
    running.is_debug_twin() && core::ptr::eq(origin(running), function)
}

/// The info for a frame of `info`, a function whose slot has the kind `DEBUG_COPY` or which must not run
/// its machine code now: that of its copy, made by the first call. Not a GC point.
#[cold]
#[inline(never)]
pub(crate) fn twin<'a>(rt: &'a Runtime, info: &FunctionInfo) -> &'a FunctionInfo {
    let d = state(rt).expect("only the debugger gives a slot this kind, or asks");
    let t = get(d, info);
    t.entered();
    if d.all.get() && !d.stress.get() {
        super::step::flood(rt, d, t);
    }
    &t.info
}

/// The info for the frame of `info` that Rust code pushes next, with the last budget unit: `info`, or its
/// copy while a request of the client waits. The function may have no poll of its own (`x => x + 1`), and
/// the loop around it can be the one of a builtin. So its first instruction is a trap, which serves the
/// request with the frame on the stack (`trap::trap`). Not a GC point.
#[inline(always)]
pub(crate) fn to_serve<'a>(rt: &'a Runtime, info: &'a FunctionInfo) -> &'a FunctionInfo {
    if state(rt).is_none() || !super::is_asked(rt) {
        return info;
    }
    copy_to_serve(rt, info)
}

#[cold]
#[inline(never)]
fn copy_to_serve<'a>(rt: &'a Runtime, info: &'a FunctionInfo) -> &'a FunctionInfo {
    let d = state(rt).expect("tested by the caller");
    // SAFETY: the info of a unit function lives until the isolate drops.
    let function = unsafe { &*origin(info) };
    if pristine_of(function).is_none() {
        return info;
    }
    let t = get(d, function);
    t.entered();
    t.add(0, POLL);
    &t.info
}

/// The copy of `info`, made at the first use.
pub(super) fn get<'a>(d: &'a DebugState, info: &FunctionInfo) -> &'a Twin {
    let key = core::ptr::from_ref(info).addr();
    if let Some(&t) = d.twins.borrow().get(&key) {
        // SAFETY: a pointer of the map is a live twin.
        return unsafe { &*t };
    }
    let bytes: Box<[u8]> = pristine(info).into();
    let code = Box::into_raw(bytes).cast::<u8>();
    let t = Box::into_raw(Box::new(Twin {
        info: info.debug_twin(code),
        origin: info,
        code,
        arms: RefCell::default(),
        running: RefCell::default(),
        flooded: Cell::new(false),
    }));
    // A frame has the address as a native word, and `Twin::of` starts from an info of it.
    let _ = t.expose_provenance();
    d.twins.borrow_mut().insert(key, t);
    // SAFETY: new, and the map keeps it.
    let t = unsafe { &*t };
    if d.stress.get() {
        for insn in Instructions::new(pristine(info)) {
            t.add(insn.expect("verified code").offset, STRESS);
        }
    }
    reselect(d, info);
    t
}

/// Writes the slot of `info`: its copy if the rule of the code sets says so (`select()`), else its
/// bytecode. No other code writes a slot of the kind `DEBUG_COPY`.
pub(super) fn reselect(d: &DebugState, info: &FunctionInfo) {
    if info.slot.is_lazy() {
        return;
    }
    let twin = d
        .twins
        .borrow()
        .get(&core::ptr::from_ref(info).addr())
        .copied();
    // SAFETY: a pointer of the map is a live twin.
    let armed = d.all.get() || twin.is_some_and(|t| unsafe { &*t }.is_armed());
    let set = CodeSet {
        breakpoint: armed || d.stress.get(),
        debug_copy: false,
        ..CodeSet::default()
    };
    let session = Session {
        connected: d.connected.get() || d.stress.get(),
        cpu: 0,
    };
    match select::select(&set, &INTERPRETED, &session) {
        Pick::InterpDebug => info
            .slot
            .set_debug_copy(twin.map_or(0, |t| t.expose_provenance())),
        Pick::Interp | Pick::Code(_) => {
            if info.slot.is_debug_copy() {
                info.slot.install(
                    crate::dispatch::DispatchKind::Interp,
                    info.code.expose_provenance(),
                );
            }
        }
    }
}

/// The policy of a function of a script while a debugger is connected: `park.rs` took its machine
/// code out of the slot.
const INTERPRETED: Policy = Policy {
    install: &[crate::dispatch::DispatchKind::Interp],
    accept: &[],
};

/// [`reselect`] for every function of a script.
pub(super) fn reselect_script(rt: &Runtime, d: &DebugState, script: &Script) {
    // SAFETY: a unit lives until the isolate drops, and its box does not move.
    let unit = unsafe { &*rt.unit(script.unit.get()) };
    for info in unit.infos.iter().skip(script.first_function() as usize) {
        reselect(d, info);
        if d.all.get() {
            forget_direct_read(rt, info);
        }
    }
}

/// The inline cache of a getter `return this.x` answers for it with no call
/// (`accessor::direct_read`). It starts again, so the next read calls the getter, and the copy that
/// runs then fills no cache.
pub(super) fn forget_direct_read(rt: &Runtime, info: &FunctionInfo) {
    let vector = info.vector.get();
    if vector == UNDEFINED {
        return;
    }
    let code = pristine(info);
    if code[0] == Opcode::GetNamedProperty as u8 && code.get(4) == Some(&(Opcode::Return as u8)) {
        feedback::set_slot(rt, vector, u32::from(code[3]), UNDEFINED, int32_bits(0));
    }
}

/// Arms `offset` of `info` for `bit`.
pub(super) fn arm(rt: &Runtime, d: &DebugState, info: &FunctionInfo, offset: u32, bit: u8) {
    let t = get(d, info);
    t.add(offset, bit);
    reselect(d, info);
    forget_direct_read(rt, info);
}

/// Takes `bit` from `offset` of `info`.
pub(super) fn disarm(d: &DebugState, info: &FunctionInfo, offset: u32, bit: u8) {
    let t = get(d, info);
    let left = {
        let mut arms = t.arms.borrow_mut();
        let Some(bits) = arms.get_mut(&offset) else {
            return;
        };
        *bits &= !bit;
        let left = *bits;
        if left == 0 {
            arms.remove(&offset);
        }
        left
    };
    t.set_byte(offset, left != 0);
    reselect(d, info);
}

/// Arms the location `offset` of a copy for a step; `bit`: [`STEP`] or [`STEP_CALL`].
pub(super) fn add_step(t: &Twin, offset: u32, bit: u8) {
    t.add(offset, bit);
}

/// The end of a session: no location is armed. The copies stay (frames can run them).
pub(super) fn disarm_all(d: &DebugState) {
    for &t in d.twins.borrow().values() {
        // SAFETY: a pointer of the map is a live twin.
        unsafe { &*t }.remove_all(USER | STATEMENT | STEP | STEP_CALL | POLL);
    }
}

/// Arms the `debugger` statements of a script.
pub(super) fn arm_debugger_statements(rt: &Runtime, d: &DebugState, script: &Script) {
    // SAFETY: a unit lives until the isolate drops, and its box does not move.
    let unit = unsafe { &*rt.unit(script.unit.get()) };
    for info in unit.infos.iter().skip(script.first_function() as usize) {
        let code = pristine(info);
        // Most functions have no such byte at all, not even as an operand.
        if !code.contains(&(Opcode::Debugger as u8)) {
            continue;
        }
        for insn in Instructions::new(code) {
            let insn = insn.expect("verified code");
            if insn.opcode == Opcode::Debugger {
                arm(rt, d, info, insn.offset, STATEMENT);
            }
        }
    }
}
