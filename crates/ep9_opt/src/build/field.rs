//! The named loads and stores: the way to `prop.rs`, the `length` of an array, and the load with no live
//! ids: `o.x` with one shape, checked with the IC cell.
//!
//! ```text
//!  a.length    CheckArray a { every dense kind } ; ArrayLength
//!              the one of a typed array: view.rs
//!  live ids    prop.rs
//!  else  o.x   CheckShape o { cell: word 2s of slot s, shapes, handler } ; LoadField + offset
//!              or, for a field in the SLOTS cell, LoadSlotsField + offset
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | P1 | A record whose cases are all the `length` of an array with dense elements is typed. With no live ids also a monomorphic record with 1 case whose access is an own field. The handler of the check is the int32 Value `kind \| offset << shift` of the layout |
//! | P2 | The fact gives the place of the field in the shape; the offset comes from the in-object capacity of its shape and `ObjectFacts`. Only an ordinary object has its fields from [`ObjectFacts::fields`](crate::request::ObjectFacts) on; a field in the SLOTS cell has one place for every kind of object. A place that is wrong fails the check of the handler |
//! | P3 | The `Star` form also sets its register |
//! | P4 | The result may be the hole of a field that is not filled: its type is `TOP` |
//! | P5 | The length does not go through the IC cell: the cell can get another shape later, also that of an array with a dictionary, whose length may be no int32. An Array with dense elements has an int32 length (a dense array has at most 2^26 elements). So this check is the one of the element ops, and is shared with them |

use ep9_bytecode::Opcode;
use ep9_facts::{Access, ElementsKind, IcState, ObjectKind, SlotFacts};

use super::{Builder, Done, iter, prop, view};
use crate::ir::{FieldAt, Guard, NodeId, Op, ShapeFact, Stores, Ty};
use crate::request::{OptLayout, Refusal};

/// The place of field `field` of a shape of kind `kind` with `capacity` fields in the object (rule P2).
pub(super) fn place(
    layout: &OptLayout,
    kind: ObjectKind,
    capacity: u16,
    field: u16,
) -> Option<FieldAt> {
    let o = &layout.object;
    if let Some(k) = field.checked_sub(capacity) {
        return Some(FieldAt::Outside(o.slots_data + 8 * u32::from(k)));
    }
    (kind == ObjectKind::Ordinary).then(|| FieldAt::Inside(o.fields + 8 * u32::from(field)))
}

/// The handler Value of the IC case.
fn handler(layout: &OptLayout, at: FieldAt) -> u64 {
    let f = &layout.feedback;
    let (kind, offset) = match at {
        FieldAt::Inside(offset) => (f.in_object, offset),
        FieldAt::Outside(offset) => (f.out_of_line, offset),
    };
    layout.values.int32(kind | (offset << f.shift) as i32)
}

/// Builds the instruction of `b`.
pub fn build(b: &mut Builder<'_>) -> Result<Done, Refusal> {
    let insn = b.insn()?;
    if !matches!(
        insn.opcode,
        Opcode::GetNamedProperty | Opcode::GetNamedPropertyStar
    ) {
        return prop::store(b);
    }
    if iter::read(b, &insn)? {
        return Ok(Done::Typed);
    }
    let slot = insn.unsigned(2);
    let Some((SlotFacts::LoadNamed(facts), guard)) = b.fact(slot) else {
        return Ok(Done::Generic);
    };
    let object = b.reg(insn.register(0))?;
    let length = |c: &ep9_facts::PropertyCase| {
        let elements = c.receiver.elements;
        c.access == Access::ArrayLength
            && c.receiver.kind == ObjectKind::Array
            && elements.is_some_and(|k| k != ElementsKind::Dictionary)
    };
    let v = if !facts.cases.is_empty() && facts.cases.iter().all(length) {
        if b.ty(object).disjoint(Ty::ARRAY) {
            return Ok(Done::Generic);
        }
        let object = b.tagged(object);
        let array = b.array(object, Stores::Both, false, guard)?;
        Some(b.op(Op::ArrayLength, &[array]))
    } else if let Some(v) = view::length(b, slot, facts, object, guard)? {
        Some(v)
    } else if b.req.live.is_some() {
        prop::load(b, slot, facts, object, guard)?
    } else if let (IcState::Monomorphic, [case]) = (facts.state, &facts.cases[..]) {
        by_cell(b, slot, case, object, guard)?
    } else {
        None
    };
    let Some(v) = v else {
        return Ok(Done::Generic);
    };
    if insn.opcode == Opcode::GetNamedPropertyStar {
        b.set(insn.register(3), v)?;
    }
    b.env.acc = Some(v);
    Ok(Done::Typed)
}

/// The load of an own field below a check with the IC cell.
fn by_cell(
    b: &mut Builder<'_>,
    slot: u32,
    case: &ep9_facts::PropertyCase,
    object: NodeId,
    guard: Guard,
) -> Result<Option<NodeId>, Refusal> {
    let (shape, layout) = (&case.receiver, b.req.layout);
    let Access::OwnField { field } = case.access else {
        return Ok(None);
    };
    let at = place(layout, shape.kind, shape.capacity, field);
    let Some(at) = at.filter(|_| !b.ty(object).disjoint(Ty::RECEIVER)) else {
        return Ok(None);
    };
    let f = &layout.feedback;
    let word = (slot * f.slot_size + f.key) / 8;
    let object = b.tagged(object);
    let checked = b.shape(object, word, shape, handler(layout, at), guard)?;
    Ok(Some(b.field(checked, at)))
}

impl Builder<'_> {
    /// The object `v` below a check of its shape against the IC entry at the feedback word `word`.
    fn shape(
        &mut self,
        v: NodeId,
        word: u32,
        shape: &std::sync::Arc<ep9_facts::ShapeDesc>,
        handler: u64,
        guard: Guard,
    ) -> Result<NodeId, Refusal> {
        // The feedback of a body is that of its own function (rule T9 of `leaf.rs`).
        let word = self.word(word)?;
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
        self.g.asked.shapes += 1;
        self.check(op, &[v], guard)
    }

    /// The field `at` of `object`, which is below its check.
    pub(super) fn field(&mut self, object: NodeId, at: FieldAt) -> NodeId {
        self.g.asked.loads += 1;
        self.op(at.load(), &[object])
    }
}
