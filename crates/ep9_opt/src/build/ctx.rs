//! Context slots and the test for a binding before its declaration.
//!
//! ```text
//!  LdaCurrentContextSlot i       LoadContextSlot(^0, i) of FrameWord(Context), in a body of ContextOf(callee)
//!  LdaContextSlot r, i, d        LoadContextSlot(^d, i) of the value of r
//!  ThrowReferenceErrorIfHole     CheckNotHole of the accumulator ; nothing if its type has no hole
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | C1 | Typed for a depth of at most [`DEPTH`]; else generic |
//! | C2 | No fact is behind these guards. Their source is `Runtime`, their slot is none, and `exited` cannot name them: a function where one leaves again and again goes back to T1 by its exit count |
//! | C3 | A load is never moved over a node that writes `Mem::CONTEXT`. So also the immutable forms: their binding is written once, and before that the slot has the hole |
//! | C4 | The `Star` forms also set their register |

use ep9_bytecode::Opcode;

use super::{Builder, Done};
use crate::ir::{Op, Ty};
use crate::request::Refusal;

/// The most steps outward of a typed load.
pub const DEPTH: u32 = 2;

/// Builds the instruction of `b`.
pub fn build(b: &mut Builder<'_>) -> Result<Done, Refusal> {
    use Opcode as O;
    let insn = b.insn()?;
    let Some(guard) = b.no_fact() else {
        return Ok(Done::Generic);
    };
    // The register of the context, the slot, the depth, the register of the `Star` form.
    let (context, index, depth, star) = match insn.opcode {
        O::ThrowReferenceErrorIfHole => {
            let v = b.acc()?;
            if b.ty(v).disjoint(Ty::HOLE) {
                return Ok(Done::Typed);
            }
            if b.ty(v).is(Ty::HOLE) {
                return Ok(Done::Generic);
            }
            // The value stays the same, so a register that holds it is checked too.
            let v = b.tagged(v);
            let v = b.check(Op::CheckNotHole, &[v], guard)?;
            b.env.acc = Some(v);
            return Ok(Done::Typed);
        }
        O::LdaCurrentContextSlot | O::LdaImmutableCurrentContextSlot => {
            (None, insn.unsigned(0), 0, None)
        }
        O::StaCurrentContextSlot => (None, insn.unsigned(0), 0, None),
        O::StaContextSlot => (
            Some(insn.register(0)),
            insn.unsigned(1),
            insn.unsigned(2),
            None,
        ),
        O::LdaCurrentContextSlotStar => (None, insn.unsigned(0), 0, Some(insn.register(1))),
        O::LdaContextSlot | O::LdaImmutableContextSlot => (
            Some(insn.register(0)),
            insn.unsigned(1),
            insn.unsigned(2),
            None,
        ),
        _ => (
            Some(insn.register(0)),
            insn.unsigned(1),
            insn.unsigned(2),
            Some(insn.register(3)),
        ),
    };
    if depth > DEPTH {
        return Ok(Done::Generic);
    }
    let context = match context {
        Some(r) => {
            let c = b.reg(r)?;
            if b.ty(c).disjoint(Ty::OTHER) {
                return Ok(Done::Generic);
            }
            b.tagged(c)
        }
        None => match b.context() {
            Some(c) => c,
            None => return Ok(Done::Generic),
        },
    };
    if matches!(insn.opcode, O::StaContextSlot | O::StaCurrentContextSlot) {
        // A store of a leaf waits for the end of the body (rule T2 of `leaf.rs`), and this one has a check.
        if b.in_leaf() {
            return Ok(Done::Generic);
        }
        let v = b.acc()?;
        let v = b.form(v);
        let op = Op::StoreContextSlot {
            depth,
            index,
            barrier: b.may_be_cell(v),
        };
        let (block, bc, state) = (b.block, b.bc(), b.state()?);
        let n = b.g.push_guard(block, bc, op, &[context, v], state, guard);
        b.memo.store(&b.g, n);
        return Ok(Done::Typed);
    }
    let v = b.check(Op::LoadContextSlot { depth, index }, &[context], guard)?;
    if let Some(r) = star {
        b.set(r, v)?;
    }
    b.env.acc = Some(v);
    Ok(Done::Typed)
}
