//! Checked field loads: `o.x` with one shape.
//!
//! ```text
//!  o.x         CheckShape o { cell: word 2s of slot s, shapes, handler } ; LoadField + offset
//!              or, for a field in the SLOTS cell, LoadSlotsField + offset
//!  a.length    CheckArray a { every dense kind } ; ArrayLength
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | P1 | Typed only for a monomorphic record with 1 case whose access is an own field or an array length. The handler of the check is the int32 Value `kind \| offset << shift` of the layout |
//! | P2 | The fact gives the place of the field in the shape; the offset comes from the in-object capacity of its shape and `ObjectFacts`. Only an ordinary object has its fields from [`ObjectFacts::fields`](crate::request::ObjectFacts) on; a field in the SLOTS cell has one place for every kind of object. A place that is wrong fails the check of the handler |
//! | P3 | The `Star` form also sets its register |
//! | P4 | The result may be the hole of a field that is not filled: its type is `TOP` |
//! | P5 | The length does not go through the IC cell: the cell can get another shape later, also that of an array with a dictionary, whose length may be no int32. An Array with dense elements has an int32 length (a dense array has at most 2^26 elements). So this check is the one of the element ops, and is shared with them |

use ep9_bytecode::Opcode;
use ep9_facts::{Access, ElementsKind, IcState, ObjectKind, SlotFacts};

use super::{Builder, Done};
use crate::ir::{Op, ShapeFact, Stores, Ty};
use crate::request::{OptLayout, Refusal};

/// A place of a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    /// In the object, at this byte offset.
    Inside(u32),
    /// In the SLOTS cell, at this byte offset.
    Outside(u32),
}

impl Field {
    /// Field `field` of a shape of kind `kind` with `capacity` fields in the object (rule P2).
    fn of(layout: &OptLayout, kind: ObjectKind, capacity: u16, field: u16) -> Option<Field> {
        let o = &layout.object;
        if let Some(k) = field.checked_sub(capacity) {
            return Some(Field::Outside(o.slots_data + 8 * u32::from(k)));
        }
        (kind == ObjectKind::Ordinary).then(|| Field::Inside(o.fields + 8 * u32::from(field)))
    }

    /// The handler Value of the IC case.
    fn handler(self, layout: &OptLayout) -> u64 {
        let f = &layout.feedback;
        let (kind, offset) = match self {
            Field::Inside(offset) => (f.in_object, offset),
            Field::Outside(offset) => (f.out_of_line, offset),
        };
        layout.values.int32(kind | (offset << f.shift) as i32)
    }
}

/// Builds the instruction of `b`.
pub fn build(b: &mut Builder<'_>) -> Result<Done, Refusal> {
    let insn = b.insn()?;
    let slot = insn.unsigned(2);
    let Some((SlotFacts::LoadNamed(facts), guard)) = b.fact(slot) else {
        return Ok(Done::Generic);
    };
    let (IcState::Monomorphic, [case]) = (facts.state, &facts.cases[..]) else {
        return Ok(Done::Generic);
    };
    let object = b.reg(insn.register(0))?;
    let shape = &case.receiver;
    let v = match case.access {
        Access::ArrayLength => {
            let dense = shape
                .elements
                .is_some_and(|k| k != ElementsKind::Dictionary);
            if shape.kind != ObjectKind::Array || !dense || b.ty(object).disjoint(Ty::ARRAY) {
                return Ok(Done::Generic);
            }
            let object = b.tagged(object);
            let array = b.array(object, Stores::Both, false, guard)?;
            b.op(Op::ArrayLength, &[array])
        }
        Access::OwnField { field } => {
            let layout = b.req.layout;
            let place = Field::of(layout, shape.kind, shape.capacity, field);
            let Some(place) = place.filter(|_| !b.ty(object).disjoint(Ty::RECEIVER)) else {
                return Ok(Done::Generic);
            };
            let f = &layout.feedback;
            let word = (slot * f.slot_size + f.key) / 8;
            let handler = place.handler(layout);
            let object = b.tagged(object);
            let checked = b.shape(object, word, shape, handler, guard)?;
            b.op(
                match place {
                    Field::Inside(offset) => Op::LoadField { offset },
                    Field::Outside(offset) => Op::LoadSlotsField { offset },
                },
                &[checked],
            )
        }
        _ => return Ok(Done::Generic),
    };
    if insn.opcode == Opcode::GetNamedPropertyStar {
        b.set(insn.register(3), v)?;
    }
    b.env.acc = Some(v);
    Ok(Done::Typed)
}

impl Builder<'_> {
    /// The object `v` below a check of its shape against the IC entry at the feedback word `word`.
    fn shape(
        &mut self,
        v: crate::ir::NodeId,
        word: u32,
        shape: &std::sync::Arc<ep9_facts::ShapeDesc>,
        handler: u64,
        guard: crate::ir::Guard,
    ) -> Result<crate::ir::NodeId, Refusal> {
        let cell = self.g.add_cell(word);
        // One run of the shape table for each cell, so that the same check is the same op.
        let at = self.g.cells.iter().position(|&w| w == word).unwrap_or(0);
        let shapes = match self.shapes.iter().find(|s| s.0 == at) {
            Some(&(_, span)) => span,
            None => {
                let span = self.g.add_shapes([ShapeFact {
                    desc: shape.clone(),
                    live_id: None,
                }]);
                self.shapes.push((at, span));
                span
            }
        };
        let op = Op::CheckShape {
            cell,
            shapes,
            handler,
        };
        self.check(op, &[v], guard)
    }
}
