//! Bindings of the scripts and properties of the global object, by the ShapeIds of this isolate.
//!
//! ```text
//!  let x        l = Realm(Lexical) ; CheckShapes l {L} ; LoadField l ; CheckNotHole
//!  var x        l = Realm(Lexical) ; CheckShapes l {L} ; g = Realm(Global) ; CheckShapes g {G} ;
//!               LoadField g ; CheckNotHole
//!  x = v        the same with the load of the old value, then StoreField
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | G1 | Typed for 1 row. A new binding in the lexical record changes the shape of the record, so a `let` that hides a property of the global object fails the check |
//! | G2 | The hole is a binding before its declaration: the load leaves, and T0 throws. A store reads the old value first, for the same reason |
//! | G3 | A global takes any value: its store row has the plain kind of handler |

use ep9_bytecode::Opcode;
use ep9_facts::SlotFacts;

use super::prop::{Fits, field_of};
use super::{Builder, Done};
use crate::ir::{Op, RealmCell, Ty};
use crate::request::{LiveAccess, Refusal};

/// Builds the instruction of `b`.
pub fn build(b: &mut Builder<'_>) -> Result<Done, Refusal> {
    let insn = b.insn()?;
    let slot = insn.unsigned(1);
    let store = insn.opcode == Opcode::StaGlobal;
    let guard = match b.fact(slot) {
        Some((SlotFacts::LoadGlobal(_) | SlotFacts::LoadGlobalInsideTypeof(_), g)) if !store => g,
        Some((SlotFacts::StoreGlobal(_), guard)) if store => guard,
        _ => return Ok(Done::Generic),
    };
    let Some([row]) = b.req.live.map(|l| l.of(slot)) else {
        return Ok(Done::Generic);
    };
    let Some((at, Fits::Any)) = field_of(b.req.layout, row.handler) else {
        return Ok(Done::Generic);
    };
    let (cell, record) = match row.access {
        LiveAccess::Lexical => (RealmCell::Lexical, None),
        LiveAccess::Global { lexical } => (RealmCell::Global, Some(lexical)),
        _ => return Ok(Done::Generic),
    };
    if let Some(id) = record {
        let l = b.op(Op::Realm(RealmCell::Lexical), &[]);
        let ids = b.g.add_ids(&[id]);
        b.shapes(l, ids, guard)?;
    }
    let object = b.op(Op::Realm(cell), &[]);
    let ids = b.g.add_ids(&[row.shape_id]);
    let object = b.shapes(object, ids, guard)?;
    let v = b.field(object, at);
    // A value that a store above put there is no hole.
    let v = if b.ty(v).disjoint(Ty::HOLE) {
        v
    } else {
        let v = b.tagged(v);
        b.check(Op::CheckNotHole, &[v], guard)?
    };
    if store {
        let value = b.acc()?;
        let value = b.fitting(value, Fits::Any, guard)?;
        b.store_field(object, at, value)?;
        b.env.acc = None;
    } else {
        b.env.acc = Some(v);
    }
    Ok(Done::Typed)
}
