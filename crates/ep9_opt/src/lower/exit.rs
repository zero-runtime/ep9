//! The exits of the guards and of the added fields: one call instruction for each, and one shared exit.
//!
//! ```text
//!  exit_17:      [Cx.budget = its register]      only in a loop of `pass/poll.rs`
//!                call shared                     the return address says which guard
//!  shared:       push 32 general words           dump[n] = general register n, dump[31] = text start
//!                push 16 double words            word i = Machine::fp[i]
//!                acc = rt.deopt_code(cx, fp, pc of the stub, dump, native fp)
//!                drop the dumps
//!                the leave seam (Way::Rebuilt), which drops the spill area
//!
//!  native fp ──> +0    16 double words
//!                +128  32 general words          <── dump
//!                +384  spill slot 0 ..           x86-64: +400, the return address and 8 bytes are
//!                                                between
//! ```

use ep9_masm::Label;

use crate::ir::{Graph, NodeId};
use crate::mach::{ExitLoc, Mach, Machine, Place};
use crate::pass::Passed;
use crate::regalloc::{Allocation, Loc};
use crate::request::{CompileRequest, Refusal};

use super::deopt_meta::{ExitRecord, lost_record, record};
use super::seams::{Seams, Way};

/// The bytes from the double words to the general words of the dump.
pub const DUMP_AT: u32 = 128;

/// A guard, or an added field, with the label that its checks jump to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExitSite {
    /// The node.
    pub guard: NodeId,
    /// The label of its stub.
    pub label: Label,
}

/// The stubs of `sites` (in guard order), then those of `lost`, and the shared exit, at the end of the
/// text. `text` is the label of text offset 0. It gives the record of each stub
/// ([`super::deopt_meta::record`]). No code for a graph with no guard.
///
/// `lost` are the added fields whose step gave the object another shape than the graph counts on. The
/// step is done and the frame is right: T0 goes on at the next instruction, and the record has no value.
#[expect(clippy::too_many_arguments, reason = "the record reads all of them")]
pub fn emit<M: Mach>(
    m: &mut M,
    seams: &mut Seams<'_>,
    req: &CompileRequest<'_>,
    g: &Graph,
    passed: &Passed,
    alloc: &Allocation,
    machine: &'static Machine,
    sites: &[ExitSite],
    lost: &[ExitSite],
    text: Label,
) -> Result<Vec<ExitRecord>, Refusal> {
    let mut records = Vec::with_capacity(sites.len());
    if sites.is_empty() && lost.is_empty() {
        return Ok(records);
    }
    let shared = m.new_label();
    for s in sites {
        m.bind(s.label)?;
        // Rule B3 of `pass/poll.rs`.
        if let Some(f) = g.frame_of(s.guard).filter(|f| f.budget.is_some()) {
            let state = &alloc.nodes[s.guard.index()].state;
            let to = Place::Cx(req.layout.cx.budget);
            if f.budget_iv.is_some() && state.len() >= 2 {
                let to_exit = |loc: Loc| match loc {
                    Loc::Gp(r) => Ok(ExitLoc::Reg(r)),
                    Loc::Spill(k) => Ok(ExitLoc::Spill(k)),
                    Loc::Home(r) => Ok(ExitLoc::Frame(req.layout.frame.slot(r))),
                    _ => Err(Refusal::Emit),
                };
                let base = to_exit(state[state.len() - 2])?;
                let iv = to_exit(state[state.len() - 1])?;
                m.exit_chunk_store(base, iv, req.layout.cx.budget)?;
            } else {
                match state.last() {
                    Some(&Loc::Gp(r)) => m.store64(r, to)?,
                    Some(&Loc::Spill(k)) => m.copy(to, Place::Spill(k))?,
                    _ => return Err(Refusal::Emit),
                }
            }
        }
        let pc = m.exit_stub(shared)?;
        records.push(record(g, passed, alloc, machine, req.layout, s.guard, pc)?);
    }
    for s in lost {
        m.bind(s.label)?;
        let pc = m.exit_stub(shared)?;
        records.push(lost_record(g, s.guard, pc)?);
    }
    m.bind(shared)?;
    m.dump(text)?;
    m.deopt_call(req.layout.rt.deopt_code)?;
    seams.out(m, Way::Rebuilt)?;
    Ok(records)
}
