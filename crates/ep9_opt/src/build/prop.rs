//! Named properties by the ShapeIds of this isolate ([`LiveIds`](crate::request::LiveIds)).
//!
//! ```text
//!  o.x                 CheckShapes o {S} ; LoadField                      a field of the object
//!  o.m                 CheckShapes o {S} ; h = CheckValid ; LoadField h   a field of a prototype
//!  o.none              CheckShapes o {S} ; CheckValid ; undefined         no object has it
//!  s.length            CheckString s ; StringLength
//!  s.m                 CheckString s ; h = CheckValid ; LoadField h       a field of a prototype of strings
//!  o.x, 2 to 4 shapes  CheckShapes o {S, T} ; LoadField                   one place for all of them
//!                      LoadCases o                                        different places
//!
//!  o.g, a getter       CheckShapes o {S} ; [h = CheckValid] ; LoadField ; CheckIs the pair ; its body
//!  o.x = v             CheckShapes o {S} ; the value fits ; StoreField
//!                      CheckShapes o {S} ; the value fits ; StoreCases    different places
//!  o.new = v           CheckShapes o {S} ; CheckValid ; the value fits ; AddField S -> T
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | L1 | Typed only if each case of the fact has a row and each row agrees with its case: the same kind of access, and the same place where the fact gives one. Else the site is generic (rule I6 of the ids) |
//! | L2 | A field takes the values that the kind of its handler says. The check of the value comes before the store. A field only takes more values later, so the check stays right |
//! | L3 | The value of a store keeps its form: an int32 and a double have no box before the store. A value that is no cell for certain needs no barrier, and its store is no safepoint |
//! | L4 | A site that adds a field is typed for 1 shape of an object that is no array (rule K2 of `ir/keep.rs`). A site that adds at one shape and stores at another one is generic |
//! | L5 | A check that leaves for certain is not made (rule B8): the site is generic |
//! | L6 | A value is `undefined` or the hole of a field that is not filled: the type of a load is `TOP` |
//! | L8 | A getter or a setter is typed for 1 shape, if its function is a leaf. The pair of the accessor is a cell that never changes; a new definition of the property puts another pair into the field. So the code loads the field and compares it with the pair: it does not count on the validity cell for that |
//! | L7 | The kind in the handler of an added field may take no more than the fact says of that field (`FieldHint::rep` of the shape `to`). The ADD handler of the VM has a plain place, and T0 asks the shape at each hit: a row with that handler as it is would store any value into a field of int32 values. Such a site is generic, and so is one with no representation in the fact |
//! | L9 | A field whose representation is int32 in every case of the fact has had int32 values only. The field may take others later, so no code counts on it. But it says where the guess of an int32 is a good one, with a check (`is_int_field`) |

use ep9_bytecode::Opcode;
use ep9_facts::{Access, FieldRep, ObjectKind, PropertyCase, PropertyFacts, SlotFacts};

use super::{Builder, Done, field, leaf, make};
use crate::ir::{Case, FieldAt, Get, Guard, IdSet, NodeId, Op, Repr, Ty};
use crate::request::{LiveAccess, LiveCase, OptLayout, Refusal, Target};

/// The most rows of a typed site: the IC has at most 4 cases.
const MOST: usize = 4;

/// The values that a field takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fits {
    /// Any Value.
    Any,
    /// An int32 Value.
    Int32,
    /// A number.
    Number,
    /// A Value that is no number.
    Heap,
}

impl Fits {
    /// What a field with this representation takes; `None` if it holds no value yet.
    fn of(rep: FieldRep) -> Option<Fits> {
        Some(match rep {
            FieldRep::Unset => return None,
            FieldRep::Int32 => Fits::Int32,
            FieldRep::Double => Fits::Number,
            FieldRep::Heap => Fits::Heap,
            FieldRep::Any => Fits::Any,
        })
    }

    /// The values that fit both; `None` if there is none.
    fn both(self, other: Fits) -> Option<Fits> {
        match (self, other) {
            (a, b) if a == b => Some(a),
            (Fits::Any, x) | (x, Fits::Any) => Some(x),
            (Fits::Int32, Fits::Number) | (Fits::Number, Fits::Int32) => Some(Fits::Int32),
            _ => None,
        }
    }
}

/// The field that a handler names, and what it takes.
pub(super) fn field_of(layout: &OptLayout, handler: u64) -> Option<(FieldAt, Fits)> {
    let f = &layout.feedback;
    let h = u32::try_from(handler as u32 as i32).ok()?;
    if !layout.values.is_int32(handler) {
        return None;
    }
    let (kind, offset) = ((h as i32) & f.kind_mask, h >> f.shift);
    let places = [
        (f.in_object, f.out_of_line, Fits::Any),
        (f.store_int32, f.store_int32 + 1, Fits::Int32),
        (f.store_number, f.store_number + 1, Fits::Number),
        (f.store_heap, f.store_heap + 1, Fits::Heap),
    ];
    places.into_iter().find_map(|(inside, outside, fits)| {
        if kind == inside {
            Some((FieldAt::Inside(offset), fits))
        } else {
            (kind == outside).then_some((FieldAt::Outside(offset), fits))
        }
    })
}

/// Rule L1. The rows of the slot, if they are the cases of `facts`.
fn rows<'a>(b: &Builder<'a>, slot: u32, facts: &PropertyFacts) -> Option<&'a [LiveCase]> {
    let rows = b.req.live?.of(slot);
    let agrees = |row: &LiveCase| agrees(b.req.layout, facts, row);
    let every = (0..facts.cases.len()).all(|i| rows.iter().any(|r| r.case as usize == i));
    let good = (1..=MOST).contains(&rows.len()) && every && rows.iter().all(agrees);
    good.then_some(rows)
}

/// Rule L1 for one row.
pub(super) fn agrees(layout: &OptLayout, facts: &PropertyFacts, row: &LiveCase) -> bool {
    let Some(case) = facts.cases.get(row.case as usize) else {
        return false;
    };
    let shape = &case.receiver;
    let (at, takes) = field_of(layout, row.handler).unzip();
    let same = |capacity: u16, field: u16| {
        at.is_some()
            && field::place(layout, shape.kind, capacity, field).is_none_or(|p| Some(p) == at)
    };
    let string = matches!(
        row.access,
        LiveAccess::StringLength | LiveAccess::OfString { .. }
    );
    if string != (shape.kind == ObjectKind::String) {
        return false;
    }
    match (&case.access, row.access) {
        (Access::OwnField { field }, LiveAccess::Own) => same(shape.capacity, *field),
        (Access::ProtoField { .. }, LiveAccess::Proto { .. } | LiveAccess::OfString { .. }) => {
            at.is_some()
        }
        (Access::Missing { .. }, LiveAccess::Missing { .. }) => true,
        (Access::StringLength, LiveAccess::StringLength) => true,
        (Access::AddField { to, field }, LiveAccess::Add { .. }) => {
            let hint = to.fields.get(usize::from(*field));
            let rep = hint.and_then(|h| Fits::of(h.rep));
            // Rule L7.
            let narrow = matches!((rep, takes), (Some(r), Some(t)) if r.both(t) == Some(t));
            shape.kind == ObjectKind::Ordinary && same(to.capacity, *field) && narrow
        }
        _ => false,
    }
}

/// The value of the load of slot `slot` from `object`; `None`: generic.
pub(super) fn load(
    b: &mut Builder<'_>,
    slot: u32,
    facts: &PropertyFacts,
    object: NodeId,
    guard: Guard,
) -> Result<Option<NodeId>, Refusal> {
    if b.is_made(object) {
        return make::load(b, slot, facts, guard);
    }
    if let Some(v) = accessor(b, slot, facts, object, None, guard)? {
        return Ok(Some(v));
    }
    let Some(rows) = rows(b, slot, facts) else {
        return Ok(None);
    };
    if facts
        .cases
        .iter()
        .any(|c| c.receiver.kind == ObjectKind::String)
    {
        return of_string(b, rows, object, guard);
    }
    if b.ty(object).disjoint(Ty::RECEIVER) {
        return Ok(None);
    }
    arrays(b, rows, facts);
    let ints = facts.cases.iter().all(has_int);
    let mut cases: Vec<(Get, Vec<u32>)> = Vec::new();
    for row in rows {
        let at = field_of(b.req.layout, row.handler);
        let get = match (row.access, at) {
            (LiveAccess::Own, Some((at, Fits::Any))) => Get::Own(at),
            (LiveAccess::Proto { holder, valid }, Some((at, Fits::Any))) => Get::Holder {
                holder,
                cell: valid,
                at,
            },
            (LiveAccess::Missing { valid }, _) => Get::Missing { cell: valid },
            _ => return Ok(None),
        };
        match cases.iter_mut().find(|c| c.0 == get) {
            Some(c) => c.1.push(row.shape_id),
            None => cases.push((get, vec![row.shape_id])),
        }
    }
    if let [(get, ids)] = &cases[..] {
        let ids = b.g.add_ids(ids);
        let object = b.shapes(object, ids, guard)?;
        return Ok(Some(match *get {
            Get::Own(at) => {
                let v = b.field(object, at);
                b.int_field(v, ints);
                v
            }
            Get::Holder { holder, cell, at } => {
                let holder = b.valid(cell, holder, guard)?;
                b.field(holder, at)
            }
            Get::Missing { cell } => {
                b.valid(cell, cell, guard)?;
                let undefined = b.g.values.undefined;
                b.constant(undefined)
            }
        }));
    }
    let list = case_list(b, cases);
    b.g.asked.shapes += 1;
    b.g.asked.loads += 1;
    let object = b.tagged(object);
    let v = b.check(Op::LoadCases(list), &[object], guard)?;
    b.int_field(v, ints);
    Ok(Some(v))
}

/// The value of the load from a string; `None` for a site that has seen an object too.
fn of_string(
    b: &mut Builder<'_>,
    rows: &[LiveCase],
    object: NodeId,
    guard: Guard,
) -> Result<Option<NodeId>, Refusal> {
    let [row] = rows else {
        return Ok(None);
    };
    if b.ty(object).disjoint(Ty::STRING) {
        return Ok(None);
    }
    let at = field_of(b.req.layout, row.handler);
    let field = match (row.access, at) {
        (LiveAccess::StringLength, _) => None,
        (LiveAccess::OfString { holder, valid }, Some((at, Fits::Any))) => {
            Some((holder, valid, at))
        }
        _ => return Ok(None),
    };
    let v = b.tagged(object);
    let v = b.check(Op::CheckString, &[v], guard)?;
    let Some((holder, cell, at)) = field else {
        return Ok(Some(b.op(Op::StringLength, &[v])));
    };
    let holder = b.valid(cell, holder, guard)?;
    Ok(Some(b.field(holder, at)))
}

/// True if the field of `case` had int32 values only (rule L9).
fn has_int(case: &PropertyCase) -> bool {
    let Access::OwnField { field } = case.access else {
        return false;
    };
    let hint = case.receiver.fields.get(usize::from(field));
    hint.is_some_and(|h| h.rep == FieldRep::Int32)
}

/// The value of a getter, or of the setter that gets `value`, whose body goes into the graph (rule L8).
/// `None`: the site has no accessor, or its function is no leaf.
fn accessor(
    b: &mut Builder<'_>,
    slot: u32,
    facts: &PropertyFacts,
    object: NodeId,
    value: Option<NodeId>,
    guard: Guard,
) -> Result<Option<NodeId>, Refusal> {
    let (Some([row]), [case]) = (b.req.live.map(|l| l.of(slot)), &facts.cases[..]) else {
        return Ok(None);
    };
    let LiveAccess::Accessor { chain, pair, body } = row.access else {
        return Ok(None);
    };
    let (depth, function) = match (&case.access, value) {
        (Access::Getter { depth, getter }, None) => (*depth, *getter),
        (Access::Setter { depth, setter }, Some(_)) => (*depth, *setter),
        _ => return Ok(None),
    };
    let at = field_of(b.req.layout, row.handler);
    let Some((at, Fits::Any)) = at.filter(|_| (depth == 0) == chain.is_none()) else {
        return Ok(None);
    };
    if !leaf::is(b, body, function) || b.ty(object).disjoint(Ty::RECEIVER) {
        return Ok(None);
    }
    let Some(plan) = leaf::plan(b, body, false) else {
        return Ok(None);
    };
    b.attempt(|b| {
        let ids = b.g.add_ids(&[row.shape_id]);
        let object = b.shapes(object, ids, guard)?;
        let host = match chain {
            Some((holder, cell)) => b.valid(cell, holder, guard)?,
            None => object,
        };
        let have = b.field(host, at);
        let have = b.tagged(have);
        b.check(Op::CheckIs(pair), &[have], guard)?;
        leaf::build(b, &plan, None, (Some(object), value.as_slice()), slot)
    })
}

/// The shapes of arrays are loose (rule K6 of `ir/keep.rs`).
fn arrays(b: &mut Builder<'_>, rows: &[LiveCase], facts: &PropertyFacts) {
    for row in rows {
        let case = facts.cases.get(row.case as usize);
        if case.is_none_or(|c| c.receiver.kind != ObjectKind::Ordinary) {
            b.g.add_loose(&[row.shape_id]);
        }
    }
}

fn case_list(b: &mut Builder<'_>, cases: Vec<(Get, Vec<u32>)>) -> crate::ir::CaseList {
    let cases = cases.into_iter().map(|(get, ids)| Case {
        ids: b.g.add_ids(&ids),
        get,
    });
    let cases = cases.collect();
    b.g.add_cases(cases)
}

/// Builds `SetNamedProperty` and `DefineNamedOwnProperty`.
pub(super) fn store(b: &mut Builder<'_>) -> Result<Done, Refusal> {
    let insn = b.insn()?;
    let slot = insn.unsigned(2);
    let set = insn.opcode == Opcode::SetNamedProperty;
    let (facts, guard) = match b.fact(slot) {
        Some((SlotFacts::StoreNamed(f), guard)) if set => (f, guard),
        Some((SlotFacts::DefineNamedOwn(f), guard)) if !set => (f, guard),
        _ => return Ok(Done::Generic),
    };
    let object = b.reg(insn.register(0))?;
    let value = b.acc()?;
    if b.is_made(object) {
        let did = make::store(b, slot, facts, value, guard)?;
        b.env.acc = None;
        return Ok(if did { Done::Typed } else { Done::Generic });
    }
    if set && accessor(b, slot, facts, object, Some(value), guard)?.is_some() {
        b.env.acc = None;
        return Ok(Done::Typed);
    }
    let Some(rows) = rows(b, slot, facts) else {
        return Ok(Done::Generic);
    };
    if b.ty(object).disjoint(Ty::RECEIVER) {
        return Ok(Done::Generic);
    }
    arrays(b, rows, facts);
    let mut cases: Vec<(Get, Vec<u32>)> = Vec::new();
    let mut fits = Fits::Any;
    let mut add = None;
    for row in rows {
        let Some((at, takes)) = field_of(b.req.layout, row.handler) else {
            return Ok(Done::Generic);
        };
        let Some(both) = fits.both(takes) else {
            return Ok(Done::Generic);
        };
        fits = both;
        match row.access {
            LiveAccess::Own => {}
            LiveAccess::Add { to, valid } if rows.len() == 1 => add = Some((to, valid)),
            _ => return Ok(Done::Generic),
        }
        let get = Get::Own(at);
        match cases.iter_mut().find(|c| c.0 == get) {
            Some(c) => c.1.push(row.shape_id),
            None => cases.push((get, vec![row.shape_id])),
        }
    }
    if !b.can_fit(value, fits) {
        return Ok(Done::Generic);
    }
    if let [(Get::Own(at), ids)] = &cases[..] {
        let (at, ids) = (*at, b.g.add_ids(ids));
        let object = b.shapes(object, ids, guard)?;
        if let Some((to, valid)) = add {
            if let Some(cell) = valid {
                b.valid(cell, cell, guard)?;
            }
            // In a unit the link of the next shape can have none yet.
            if b.req.target != Target::Jit {
                b.check(Op::CheckKnown(to), &[], guard)?;
            }
            let value = b.fitting(value, fits, guard)?;
            let from = b.g.ids_of(ids).to_vec();
            b.g.add_loose(&from);
            let op = Op::AddField {
                from: ids,
                to: b.g.add_ids(&[to]),
                at,
                next: insn.next_offset(),
            };
            let (block, bc, state) = (b.block, b.bc(), b.state()?);
            let n = b.g.push_safepoint(block, bc, op, &[object, value], state);
            b.memo.store(&b.g, n);
        } else {
            let value = b.fitting(value, fits, guard)?;
            b.store_field(object, at, value)?;
        }
    } else {
        let object = b.tagged(object);
        let value = b.fitting(value, fits, guard)?;
        let op = Op::StoreCases {
            barrier: b.may_be_cell(value),
            cases: case_list(b, cases),
        };
        b.g.asked.shapes += 1;
        b.settle();
        let (block, bc, state) = (b.block, b.bc(), b.state()?);
        let n =
            b.g.push_guard(block, bc, op, &[object, value], state, guard);
        b.memo.store(&b.g, n);
    }
    // The instruction leaves no value in the accumulator.
    b.env.acc = None;
    Ok(Done::Typed)
}

impl Builder<'_> {
    /// `v` as an object with one of the shapes `ids`: the check that is there, or a new one.
    pub(super) fn shapes(
        &mut self,
        v: NodeId,
        ids: IdSet,
        guard: Guard,
    ) -> Result<NodeId, Refusal> {
        self.g.asked.shapes += 1;
        if let Some(n) = self.memo.shape(&self.g, v, ids) {
            return Ok(n);
        }
        let v = self.tagged(v);
        let state = self.state()?;
        let (block, bc, op) = (self.block, self.bc(), Op::CheckShapes(ids));
        let n = self.g.push_guard(block, bc, op, &[v], state, guard);
        self.memo.add_shape(&self.g, v, ids, n);
        Ok(n)
    }

    /// `v` is the load of a field, which is one of rule L9 if `ints`.
    fn int_field(&mut self, v: NodeId, ints: bool) {
        // A value that is there already, from a load or a store, can have a lower number than the last one. Then
        // it is in the list, or the guess is lost.
        if ints && self.ints.last().is_none_or(|&last| last < v) {
            self.ints.push(v);
        }
    }

    /// True if `v` is the value of a field that had int32 values only (rule L9).
    pub(super) fn is_int_field(&self, mut v: NodeId) -> bool {
        while self.g.node(v).op.same_js_value() {
            v = self.g.node(v).ins[0];
        }
        self.ints.binary_search(&v).is_ok()
    }

    /// The cell `holder` while the validity cell `cell` is valid.
    pub(super) fn valid(
        &mut self,
        cell: u32,
        holder: u32,
        guard: Guard,
    ) -> Result<NodeId, Refusal> {
        self.g.asked.chains += 1;
        self.check(Op::CheckValid { cell, holder }, &[], guard)
    }

    /// Rule L5: false if `v` fits for certain not.
    pub(super) fn can_fit(&self, v: NodeId, fits: Fits) -> bool {
        let ty = self.ty(self.form(v));
        match fits {
            Fits::Any => true,
            Fits::Int32 => !ty.disjoint(Ty::INT32),
            Fits::Number => !ty.disjoint(Ty::NUMBER),
            Fits::Heap => !ty.is(Ty::NUMBER),
        }
    }

    /// `v` in the form of a store, below the check that it fits (rules L2 and L3).
    pub(super) fn fitting(
        &mut self,
        v: NodeId,
        fits: Fits,
        guard: Guard,
    ) -> Result<NodeId, Refusal> {
        if let Some(i) = self.known_int32(v)
            && fits != Fits::Heap
        {
            return Ok(i);
        }
        if fits == Fits::Int32 {
            return self.int32(v, guard);
        }
        let form = self.form(v);
        if self.g.node(form).repr == Repr::Float64 && fits != Fits::Heap {
            return Ok(form);
        }
        let (ty, v) = (self.ty(form), self.tagged(v));
        let certain = match fits {
            Fits::Any | Fits::Int32 => true,
            Fits::Number => ty.is(Ty::NUMBER),
            Fits::Heap => ty.disjoint(Ty::NUMBER),
        };
        if certain {
            return Ok(v);
        }
        self.check(Op::CheckTag(fits == Fits::Number), &[v], guard)
    }

    /// True if a store of `v` can need the barrier.
    pub(super) fn may_be_cell(&self, v: NodeId) -> bool {
        self.g.node(v).repr == Repr::Tagged && !self.ty(v).disjoint(Ty::CELL)
    }

    /// `object.at = value` for an object below its check.
    pub(super) fn store_field(
        &mut self,
        object: NodeId,
        at: FieldAt,
        value: NodeId,
    ) -> Result<(), Refusal> {
        let barrier = self.may_be_cell(value);
        let op = Op::StoreField { at, barrier };
        if self.in_leaf() && !barrier {
            self.store_late(op, object, value);
            return Ok(());
        }
        let (block, bc, ins) = (self.block, self.bc(), [object, value]);
        let n = if barrier {
            let state = self.state()?;
            self.g.push_safepoint(block, bc, op, &ins, state)
        } else {
            self.g.push(block, bc, op, &ins)
        };
        self.memo.store(&self.g, n);
        Ok(())
    }
}
