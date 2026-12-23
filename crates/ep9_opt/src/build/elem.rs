//! Elements of arrays: `a[i]` and `a[i] = v`.
//!
//! ```text
//!  a[i]       CheckArray a {kinds} ; CheckInt32 i ; LoadElement a, i
//!  a[i] = v   CheckArray a {kinds, store} ; CheckInt32 i ; StoreElement a, i, v
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | M1 | Typed only when the key bits are index only, the receiver bits are Array only, no out-of-bounds bit and no hole bit is set, and [`Stores::of`](crate::ir::Stores::of) takes the kinds. A store has no implicit bits: with no bit, no kind and no IC state its site never ran, and it is generic |
//! | M2 | An empty kinds set means "not in the sampled window": then the stores are both forms |
//! | M3 | The kinds of the check are every kind with an elements cell of the forms in [`Stores`]: a kind that the window did not see, and that the code takes as well, does not leave |
//! | M4 | A stored value keeps its form (`Int32`, `Float64`, `Tagged`): the store boxes or converts by the cell. A value for a cell of doubles is checked to be a number, so that no store there has a slow arm that can run (rule H6 of `pass::hoist`) |
//! | M5 | A [`Op::CheckArray`] of a value that has one above it is not made again, if that one also asks for a store where this one does. The kinds need not be equal: each element op tests the cell itself (rule R5 of `memo.rs`) |
//! | M6 | A load from a cell of doubles gives a `Float64` |

use ep9_bytecode::Opcode;
use ep9_facts::{ElementsKind, ElementsKindSet, IcState, KeySet, KeyedFacts, KeyedHint, SlotFacts};

use super::memo::Memo;
use super::num::never;
use super::{Builder, Done};
use crate::ir::{Graph, Guard, NodeId, Op, Repr, Stores, Ty};
use crate::request::Refusal;

const VALUES: [ElementsKind; 4] = [
    ElementsKind::PackedInt32,
    ElementsKind::HoleyInt32,
    ElementsKind::PackedElements,
    ElementsKind::HoleyElements,
];
const DOUBLES: [ElementsKind; 2] = [ElementsKind::PackedDouble, ElementsKind::HoleyDouble];

/// Every kind whose elements cell has a form of `stores` (rule M3).
pub fn kinds_of(stores: Stores) -> ElementsKindSet {
    let set = |kinds: &[ElementsKind]| {
        kinds.iter().fold(ElementsKindSet::EMPTY, |s, &k| {
            s.union(ElementsKindSet::of(k))
        })
    };
    match stores {
        Stores::Values => set(&VALUES),
        Stores::Doubles => set(&DOUBLES),
        Stores::Both => set(&VALUES).union(set(&DOUBLES)),
    }
}

/// The check of the array `v` that holds here (rule M5).
pub(super) fn checked_array(g: &Graph, memo: &Memo, v: NodeId, writable: bool) -> Option<NodeId> {
    let find = |stores: Stores, writable: bool| {
        let kinds = kinds_of(stores);
        memo.find(g, Op::CheckArray { kinds, writable }, &[v])
    };
    let all = [Stores::Values, Stores::Doubles, Stores::Both];
    let store = all.into_iter().find_map(|s| find(s, true));
    if writable {
        return store;
    }
    store.or_else(|| all.into_iter().find_map(|s| find(s, false)))
}

impl Builder<'_> {
    /// `v` as an Array whose elements cell may have a form of `stores`.
    pub fn array(
        &mut self,
        v: NodeId,
        stores: Stores,
        writable: bool,
        guard: Guard,
    ) -> Result<NodeId, Refusal> {
        if let Some(a) = checked_array(&self.g, &self.memo, v, writable) {
            return Ok(a);
        }
        let kinds = kinds_of(stores);
        self.check(Op::CheckArray { kinds, writable }, &[v], guard)
    }
}

/// The forms of the elements cell at a site; `None`: generic (rules M1 and M2).
fn stores(facts: &KeyedFacts, store: bool) -> Option<Stores> {
    let ran = facts.property.state != IcState::Uninitialized || !facts.kinds.is_empty();
    let index = facts.keys == KeySet::INDEX || (store && ran && facts.keys.is_empty());
    let array = facts.hint == KeyedHint::ARRAY || (store && ran && facts.hint.is_empty());
    if !index || !array {
        return None;
    }
    if facts.kinds.is_empty() {
        return Some(Stores::Both);
    }
    Stores::of(facts.kinds)
}

/// Builds the instruction of `b`.
pub fn build(b: &mut Builder<'_>) -> Result<Done, Refusal> {
    let insn = b.insn()?;
    let store = insn.opcode == Opcode::SetKeyedProperty;
    let slot = insn.unsigned(if store { 2 } else { 1 });
    let (stores, guard) = match b.fact(slot) {
        Some((SlotFacts::LoadKeyed(f), guard)) if !store => (stores(f, false), guard),
        Some((SlotFacts::StoreKeyed(f), guard)) if store => (stores(f, true), guard),
        _ => return Ok(Done::Generic),
    };
    let Some(stores) = stores else {
        return Ok(Done::Generic);
    };
    let object = b.reg(insn.register(0))?;
    let acc = b.acc()?;
    let key = if store { b.reg(insn.register(1))? } else { acc };
    if b.ty(object).disjoint(Ty::ARRAY) || never(b, key) {
        return Ok(Done::Generic);
    }
    let object = b.tagged(object);
    let array = b.array(object, stores, store, guard)?;
    let index = b.int32(key, guard)?;
    if !store {
        let v = b.check(
            Op::LoadElement {
                stores,
                inside: false,
            },
            &[array, index],
            guard,
        )?;
        if stores == Stores::Doubles && b.g.node(v).repr != Repr::Float64 {
            b.g.node_mut(v).repr = Repr::Float64;
            let ty = b.g.ty_of(v);
            b.g.node_mut(v).ty = ty;
        }
        b.env.acc = Some(v);
        return Ok(Done::Typed);
    }
    let value = match b.known_int32(acc) {
        Some(i) => i,
        None if stores == Stores::Doubles && !never(b, acc) => b.number(acc, guard)?,
        None => {
            let form = b.form(acc);
            match b.g.node(form).repr {
                Repr::Float64 => form,
                _ => b.tagged(acc),
            }
        }
    };
    let state = b.state()?;
    let (block, bc) = (b.block, b.bc());
    let op = Op::StoreElement {
        stores,
        inside: false,
    };
    let ins = [array, index, value];
    let n = b.g.push_guard(block, bc, op, &ins, state, guard);
    b.memo.store(&b.g, n);
    // The instruction leaves no value in the accumulator.
    b.env.acc = None;
    Ok(Done::Typed)
}
