//! Steps: one-shot traps (H24: a step is a breakpoint at each place where it can end).
//!
//! | Step | Traps at the break locations of | It ends at |
//! |---|---|---|
//! | into | the functions of the stack, and each function that a call enters ([`DebugState::all`]) | the first trap |
//! | over | the functions of the stack | the first trap of the same frame or of a caller |
//! | out | the functions of the stack | the first trap of a caller |
//!
//! The same frame: the VM stack grows up, so a deeper frame has a higher `fp`. A frame of a generator
//! or an async function that waits is the same one when it goes on (its generator object says so), so
//! a step into or over a `yield` or an `await` stays in the function, as in V8. A step over a return is
//! a step out, and one over the end of the last frame goes into the next code that runs.
//!
//! A caller that cannot run its copy (`frames.rs`: Rust code has its pc) has no trap. Then calls enter
//! traps too, and the step ends in the next function that this caller calls, at the latest.
//!
//! A location of the kind `Call` ends a step only in another frame than the first one: a step out of
//! `b` in `a(b())` stops at the call of `a`, but a step over the statement does not.

use ep9_bytecode::{Instructions, Opcode};

use crate::error::FrameRef;
use crate::function_info::fi_flags;
use crate::object::{self, genf};
use crate::runtime::Runtime;

use super::frames::{self, RawFrame};
use super::locations;
use super::twin::{self, Twin};
use super::{DebugState, Go, PlaceKind, Step, StepWhy};

/// Starts the step `go` from the frame `top`, which is paused. `alone`: it has no caller that a step
/// can end in.
pub(super) fn begin(rt: &Runtime, d: &DebugState, mut go: Go, top: &RawFrame, alone: bool) {
    match go {
        // A request during the pause stays.
        Go::Resume => return,
        Go::Into => {
            let generator = generator(top.fp);
            enter_all(rt, d, StepWhy::Step);
            d.held.generator.set(generator);
            d.step.update(|s| {
                s.map(|s| Step {
                    fp: top.fp.addr(),
                    ..s
                })
            });
            return;
        }
        Go::Out if alone => return end(rt, d),
        Go::Over if locations::is_return(top) => {
            if alone {
                return enter_all(rt, d, StepWhy::Step);
            }
            go = Go::Out;
        }
        Go::Over | Go::Out => {}
    }
    end(rt, d);
    let generator = generator(top.fp);
    d.held.generator.set(generator);
    d.step.set(Some(Step {
        go,
        why: StepWhy::Step,
        fp: top.fp.addr(),
        polled: false,
    }));
    flood_stack(rt, d);
    if !frames::all_in_copies(rt, d) {
        d.all.set(true);
        for script in d.scripts.borrow().iter() {
            twin::reselect_script(rt, d, script);
        }
    }
}

/// Starts a step into whatever runs next.
pub(super) fn enter_all(rt: &Runtime, d: &DebugState, why: StepWhy) {
    end(rt, d);
    d.step.set(Some(Step {
        go: Go::Into,
        why,
        fp: 0,
        polled: false,
    }));
    d.all.set(true);
    for script in d.scripts.borrow().iter() {
        twin::reselect_script(rt, d, script);
    }
    flood_stack(rt, d);
}

/// Ends the step, if one runs: takes its traps away.
pub(super) fn end(rt: &Runtime, d: &DebugState) {
    if d.step.take().is_none() {
        return;
    }
    d.held.generator.set(0);
    let all = d.all.replace(false);
    for t in d.flooded.take() {
        // SAFETY: a pointer of a live twin (twins live as long as the isolate).
        let t = unsafe { &*t };
        t.flooded.set(false);
        t.remove_all(twin::STEP | twin::STEP_CALL);
        twin::reselect(d, t.origin());
    }
    if all {
        for script in d.scripts.borrow().iter() {
            twin::reselect_script(rt, d, script);
        }
    }
}

/// Arms the locations of `t` for the step.
pub(super) fn flood(rt: &Runtime, d: &DebugState, t: &Twin) {
    if t.flooded.replace(true) {
        return;
    }
    d.flooded.borrow_mut().push(t.address());
    let origin = t.origin();
    let Some(unit) = origin.loaded_unit() else {
        return;
    };
    let Some((_, script)) = d.script_of(unit.index) else {
        return;
    };
    for l in locations::of(rt, d, &script, origin.function_id).iter() {
        let bit = match l.kind {
            PlaceKind::Call => twin::STEP_CALL,
            _ => twin::STEP,
        };
        twin::add_step(t, l.offset, bit);
    }
    twin::reselect(d, origin);
    twin::forget_direct_read(rt, origin);
}

/// [`flood`] for the program's functions of the stack; their frames go on in the copies if they can.
fn flood_stack(rt: &Runtime, d: &DebugState) {
    let mut f = FrameRef(rt.stack().fp());
    while !f.is_null() {
        let info = f.info();
        if frames::is_program(d, info) {
            // SAFETY: the function of a frame, whose unit lives as long as the isolate.
            flood(rt, d, twin::get(d, unsafe { &*twin::origin(info) }));
        }
        f = f.caller();
    }
    frames::move_to_copies(rt, d);
}

/// The generator object of the frame `fp`, if its function is a generator or an async function and has
/// made it; else 0. Every suspend point names the register that holds it.
pub(super) fn generator(fp: *mut u64) -> u64 {
    const RESUMES: u32 = fi_flags::GENERATOR | fi_flags::ASYNC | fi_flags::ASYNC_GENERATOR;
    let info = FrameRef(fp).info();
    if info.flags & RESUMES == 0 {
        return 0;
    }
    let register = Instructions::new(twin::pristine(info))
        .map(|i| i.expect("verified code"))
        .find(|i| i.opcode == Opcode::SuspendGenerator)
        .and_then(|i| i.register(0).local_index());
    let Some(register) = register else {
        return 0;
    };
    // SAFETY: a register of the live frame (verifier).
    let g = unsafe { *fp.add(register as usize) };
    if crate::kinds::is_cell_bits(g) && g != 0 && crate::generator::is_generator(g) {
        g
    } else {
        0
    }
}

/// Whether the step ends at a trap of the top frame `fp`.
pub(super) fn ends(d: &DebugState, step: &Step, fp: *mut u64) -> bool {
    let g = d.held.generator.get();
    if matches!(step.go, Go::Into | Go::Over) && g != 0 {
        if generator(fp) == g {
            return true;
        }
        // It waits: only its own next activation ends the step.
        if object::gen_get_i32(g, genf::STATE) >= 0 {
            return false;
        }
    }
    match step.go {
        Go::Resume => false,
        Go::Into => true,
        Go::Over => fp.addr() <= step.fp,
        Go::Out => fp.addr() < step.fp,
    }
}
