//! The frames of a pause, and the frames that go on in the debug copy of their function.
//!
//! ```text
//! frame F of O, its callee C (above it)      C[RETURN_PC] in O.code: only the header of C says where F goes on
//!   F[FUNCTION_INFO] = D, C[RETURN_PC] += D.code - O.code    --> F goes on in D
//! a host callee, code of form N, C entered from Rust: Rust code or machine code has the pc of F: F stays on O
//!   (a T1 frame until the call ends: `leave.rs`; a frame of the interpreter until its next poll)
//! ```

use crate::error::FrameRef;
use crate::frame::{UNDEFINED, native_of, slot};
use crate::interp::CONSTRUCT_RETURN_STUB;
use crate::object::{self, realmf};
use crate::runtime::Runtime;
use crate::unit::FunctionInfo;

use super::locations;
use super::twin::{self, Twin};
use super::{DebugState, Debugger, Frame, Script, leave, park};

/// A frame of a program's function.
#[derive(Clone, Copy)]
pub(super) struct RawFrame {
    pub fp: *mut u64,
    /// The function (not its copy).
    pub info: *const FunctionInfo,
    /// The bytecode offset of the instruction that runs, or of a byte of the call that it waits for.
    pub offset: u32,
    /// The id of its script.
    pub script: u32,
    /// Its registers are read again from the frame.
    pub writable: bool,
}

impl RawFrame {
    pub(super) fn info(&self) -> &FunctionInfo {
        // SAFETY: the info of a unit function lives until the isolate drops.
        unsafe { &*self.info }
    }

    /// Word `i` of the frame.
    pub(super) fn word(&self, i: isize) -> u64 {
        // SAFETY: the frame is live as long as its pause, and the callers name a header slot, an
        // argument or a register of it.
        unsafe { *self.fp.offset(i) }
    }

    /// The source offset where the frame is.
    pub(super) fn source(&self, debugger: &Debugger<'_>, script: &Script) -> u32 {
        let info = self.info();
        locations::of(debugger.rt, debugger.d, script, info.function_id)
            .iter()
            .find(|l| l.offset == self.offset && l.kind != super::PlaceKind::Call)
            .map(|l| l.source)
            .or_else(|| info.source_offset(self.offset))
            .unwrap_or(0)
    }

    pub(super) fn describe(&self, debugger: &Debugger<'_>) -> Frame {
        let script = debugger.d.script(self.script).expect("a script of a frame");
        let info = self.info();
        let unit = info.loaded_unit().expect("a unit function");
        let start = unit.unit.functions[info.function_id as usize].source_start;
        let name = if info.function_id == 0 {
            ""
        } else {
            info.name.as_str()
        };
        Frame {
            function: name.to_owned(),
            place: debugger.place(self.script, &script, self.source(debugger, &script)),
            start: debugger.place(self.script, &script, start),
            writable: self.writable,
        }
    }

    /// The realm of the function: its global object and the record of the `let` and `const` of its scripts.
    pub(super) fn globals(&self) -> (u64, u64) {
        let realm = object::function_realm(self.word(slot::CALLEE));
        (
            object::record_get(realm, realmf::GLOBAL_OBJECT),
            object::record_get(realm, realmf::GLOBAL_LEXICAL),
        )
    }

    /// The receiver of the frame, `undefined` before `super()` returns.
    pub(super) fn receiver(&self) -> u64 {
        match self.word(slot::RECEIVER) {
            crate::frame::HOLE => UNDEFINED,
            v => v,
        }
    }
}

/// Whether `info` is a function of a debuggable script that the program wrote.
pub(super) fn is_program(d: &DebugState, info: &FunctionInfo) -> bool {
    info.is_bytecode()
        && info.loaded_unit().is_some_and(|u| {
            d.script_of(u.index)
                .is_some_and(|(_, s)| info.function_id >= s.first_function())
        })
}

/// The bytecode offset of the frame `f`, whose callee returns to `ret`.
pub(super) fn offset_below(f: FrameRef, ret: *const u8) -> u32 {
    f.info()
        .offset_of(ret.wrapping_sub(1))
        .unwrap_or_else(|| f.saved_offset())
}

/// Calls `each(frame, its callee, free)` for the frames from the top down until it gives false.
///
/// `free`: only the header of the callee has the pc where the frame goes on, so a write there decides
/// it. Not free: Rust code or machine code called the callee and goes on after it. Code of form N is
/// called as a function, and its frame has a bytecode return pc all the same; so a callee that can run
/// such code counts only when it is in the interpreter for certain: it runs its copy, or its own callee
/// is there and returns to its bytecode. (A frame of form N that went to the interpreter returns to the
/// `Exit` stub.) Between a construct and its constructor lies a stub frame; the constructor decides for
/// it, because Rust code can push the stub frame and then call machine code (`slow::call`,
/// `past_native`). `d` is `None` with no debugger ([`is_held`]).
fn walk(
    rt: &Runtime,
    d: Option<&DebugState>,
    mut each: impl FnMut(FrameRef, Option<FrameRef>, bool) -> bool,
) {
    let mut callee: Option<FrameRef> = None;
    let mut callee_in_t0 = false;
    // The callee is a stub frame of a constructor that Rust code called.
    let mut held = false;
    let mut f = FrameRef(rt.stack().fp());
    while !f.is_null() {
        let mut in_t0 = f.info().is_debug_twin();
        let mut free = false;
        let mut holds = false;
        if let Some(c) = callee {
            let ret = c.return_pc();
            let to_bytecode = f.info().offset_of(ret.wrapping_sub(1)).is_some();
            let is_called =
                c.info().host.is_none() && (callee_in_t0 || !park::is_nested(d, c.info())) && !held;
            free = is_called && (to_bytecode || leave::is_back(ret));
            in_t0 |= callee_in_t0 && to_bytecode;
            holds = core::ptr::eq(f.info(), &*rt.construct_stub)
                && !(is_called && core::ptr::eq(ret, CONSTRUCT_RETURN_STUB.as_ptr()));
        }
        if !each(f, callee, free) {
            return;
        }
        callee_in_t0 = in_t0;
        held = holds;
        callee = Some(f);
        f = f.caller();
    }
}

/// Whether [`walk`] knows that Rust code goes on behind the machine code that runs the top frame now: it
/// called that code as a function, and has the pc of the frame below (and of the frame below a stub frame,
/// whose work it does). Debug builds ask at each such call (`native::run_entry`), so a new way to make one
/// that `walk` takes for a free frame fails there, with no debugger and no breakpoint.
#[cfg(debug_assertions)]
pub(crate) fn is_held(rt: &Runtime) -> bool {
    let mut is_held = true;
    walk(rt, super::state(rt), |f, callee, free| {
        is_held &= !free;
        callee.is_none() || is_held && f.is_construct_stub(rt)
    });
    is_held
}

/// The frames of the program, the innermost first, at most `limit`.
pub(super) fn collect(rt: &Runtime, d: &DebugState, limit: usize) -> Vec<RawFrame> {
    let mut frames = Vec::new();
    walk(rt, Some(d), |f, callee, _| {
        let info = f.info();
        if !is_program(d, info) {
            return true;
        }
        let unit = info.loaded_unit().expect("a program's function");
        let (script, _) = d.script_of(unit.index).expect("a program's function");
        frames.push(RawFrame {
            fp: f.0,
            info: twin::origin(info),
            offset: callee.map_or_else(
                || f.saved_offset(),
                |callee| offset_below(f, callee.return_pc()),
            ),
            script,
            // (T1 text of the frame does not go on: `leave.rs`)
            writable: info.is_debug_twin() || !park::optimized(d, info),
        });
        frames.len() < limit
    });
    frames
}

/// The units that have a frame on the stack.
pub(super) fn units(rt: &Runtime) -> Vec<u32> {
    let mut units = Vec::new();
    let mut f = FrameRef(rt.stack().fp());
    while !f.is_null() {
        if let Some(unit) = f.info().loaded_unit()
            && !units.contains(&unit.index)
        {
            units.push(unit.index);
        }
        f = f.caller();
    }
    units
}

/// The number of frames that run a debug copy.
pub(super) fn copies(rt: &Runtime) -> usize {
    let mut n = 0;
    walk(rt, super::state(rt), |f, _, _| {
        n += usize::from(f.info().is_debug_twin());
        true
    });
    n
}

/// The script of the innermost frame of the program, for the code that an eval makes.
pub(super) fn nearest_script(rt: &Runtime, d: &DebugState) -> Option<u32> {
    let mut f = FrameRef(rt.stack().fp());
    while !f.is_null() {
        if is_program(d, f.info()) {
            return Some(d.script_of(f.info().loaded_unit()?.index)?.0);
        }
        f = f.caller();
    }
    None
}

/// Whether a top frame of `info` goes on in the copy ([`top_to_copy`]).
pub(super) fn can_move(d: &DebugState, info: &FunctionInfo) -> bool {
    info.slot.is_debug_copy()
        && !info.is_debug_twin()
        && !park::optimized(d, info)
        && is_program(d, info)
}

/// The top frame `fp`, which goes on at `pc` in the interpreter (after a poll, at a handler, or out of
/// T1 text): it runs from here on what calls of its function run now, the copy or the function itself
/// (whose inline caches the copy does not have: a loop must not stay slow when the breakpoint or the
/// client is gone). Gives the pc to go on at.
#[cold]
#[inline(never)]
pub(super) fn top_to_copy(rt: &Runtime, d: &DebugState, fp: *mut u64, pc: *const u8) -> *const u8 {
    let info = FrameRef(fp).info();
    if let Some(t) = Twin::of(info) {
        let origin = t.origin();
        if d.stress.get() || origin.slot.is_debug_copy() {
            return pc;
        }
        let Some(offset) = info.offset_of(pc) else {
            return pc;
        };
        // SAFETY: as below, the other way.
        unsafe { *fp.offset(slot::FUNCTION_INFO) = native_of(origin) };
        return origin.code.wrapping_add(offset as usize);
    }
    if !can_move(d, info) {
        return pc;
    }
    let Some(offset) = info.offset_of(pc) else {
        return pc;
    };
    let to = twin::twin(rt, info);
    // SAFETY: a header slot of the live top frame. The copy has the same registers, constants and
    // instructions as the function.
    unsafe { *fp.offset(slot::FUNCTION_INFO) = native_of(to) };
    to.code.wrapping_add(offset as usize)
}

/// The place `pc` of a throw in the frame `fp`, in the bytes that the frame runs now. Rust code can run JS
/// for a call that it takes apart (the iterator for a `Map` with fields, `slow::call`, `default_fields`):
/// the frame of the call is free then and can get its copy, and the throw still has the old pc.
pub(crate) fn pc_of_throw(fp: *mut u64, pc: *const u8) -> *const u8 {
    let info = FrameRef(fp).info();
    let old = || Twin::of(info)?.origin().offset_of(pc);
    old().map_or(pc, |offset| info.code.wrapping_add(offset as usize))
}

/// Every waiting frame whose function has a copy that calls run now, and whose pc only the header of
/// its callee has, goes on in the copy.
pub(super) fn move_to_copies(rt: &Runtime, d: &DebugState) {
    walk(rt, Some(d), |f, callee, free| {
        let info = f.info();
        if let Some(callee) = callee
            && free
            && info.slot.is_debug_copy()
            && !info.is_debug_twin()
            && let Some(offset) = info.offset_of(callee.return_pc())
        {
            let t: &Twin = twin::get(d, info);
            t.entered();
            let to = t.info();
            // SAFETY: header slots of 2 live frames. The return pc is read from the header when the
            // callee returns (`walk`), and a step entry of T1 code that runs for the callee keeps a
            // word that changed (`native::restore_return_pc`).
            unsafe {
                *f.0.offset(slot::FUNCTION_INFO) = native_of(to);
                *callee.0.offset(slot::RETURN_PC) =
                    native_of(to.code.wrapping_add(offset as usize));
            }
        }
        true
    });
}

/// Whether every frame of the program below the top one runs a copy, or does so when its callee
/// returns: a step that ends in a caller finds its traps.
pub(super) fn all_in_copies(rt: &Runtime, d: &DebugState) -> bool {
    let mut all = true;
    walk(rt, Some(d), |f, callee, _| {
        let info = f.info();
        let goes = |c: FrameRef| leave::is_back(c.return_pc()) && can_move(d, info);
        all = callee.is_none_or(|c| info.is_debug_twin() || !is_program(d, info) || goes(c));
        all
    });
    all
}
