//! Elements and the length of typed arrays.
//!
//! ```text
//!  a[i]        v = CheckView a {type} ; n = ViewLength v ; d = ViewData v ;
//!              CheckInt32 i ; CheckIndex i, n ; LoadView d, i
//!  a[i] = x    the same ; the int32 or the double of x ; StoreView d, i, x
//!  a.length    CheckGetter a {IC cell, the getter of %TypedArray%.prototype.length} ; CheckView a {any} ;
//!              ViewLength
//!
//!  in a loop   the checks, the length and the address go in front of it (`pass::hoist`) ; the test of the
//!              index goes away where the loop proves it (`pass::range`)
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | W1 | Typed only when the record says: index keys only, one element type ([`ViewType::of`]), no index outside, no array and no other receiver. A load has the bit of an array always, so there the empty set of elements kinds says that none came. A type with BigInt elements, Float16, shared bytes and a view that follows the length of its buffer have no plain form |
//! | W2 | The type, that the length is fixed and that the bytes are not shared never change for one object. So [`Op::CheckView`] reads no memory, and one check holds for the whole function |
//! | W3 | Only JS and the host can detach a buffer. Then the length is 0 and the address is null. So [`Op::ViewLength`] and [`Op::ViewData`] hold until the next step or call |
//! | W4 | The value of a store: an integer type takes the low bits of ToInt32 of any number; Uint8Clamped takes ToUint8Clamp; the types of doubles take the number, with one NaN. A value that is no number leaves before the store: T0 runs its `valueOf` |
//! | W5 | An element of a Uint32Array is a number that may be no int32: the double of its bits. Where the next instruction wants an int32 the pass `repr` makes a test of the sign of it, and where it wants the low bits nothing |
//! | W6 | **The bytes stay where they are and live long enough.** At each safepoint T0 can go on with the state there, and it would read the same view to come to this element. So the state or the heap below it names the view, which holds its buffer and the bytes. The collector moves nothing |
//! | W7 | `length` is no own property of a typed array: a getter of `%TypedArray%.prototype` gives it. Any script can change that, so the check asks the IC entry of the site at each run, in front of the loop. In a body the entry is the one of its own function |

use ep9_facts::{
    Access, FunctionRef, IcState, KeySet, KeyedFacts, KeyedHint, ObjectKind, PropertyFacts,
};

use super::num::never;
use super::{Builder, Done};
use crate::ir::{Guard, Int32Op, NodeId, Op, Repr, Ty, ViewType};
use crate::request::Refusal;

/// The one element type at a site (rule W1).
pub(super) fn of(facts: &KeyedFacts, store: bool) -> Option<ViewType> {
    let array = if store {
        KeyedHint::EMPTY
    } else {
        KeyedHint::ARRAY
    };
    let views = facts.hint.union(array) == KeyedHint::OBJECT.union(array);
    let index = facts.keys == KeySet::INDEX;
    let one = ViewType::of(facts.views).filter(|_| views && index);
    one.filter(|_| facts.kinds.is_empty())
}

/// `object[key]`, or `object[key] = value`.
pub(super) fn element(
    b: &mut Builder<'_>,
    ty: ViewType,
    (object, key): (NodeId, NodeId),
    value: Option<NodeId>,
    guard: Guard,
) -> Result<Done, Refusal> {
    if b.ty(object).disjoint(Ty::OBJECT)
        || never(b, key)
        || value.is_some_and(|value| never(b, value))
    {
        return Ok(Done::Generic);
    }
    let object = b.tagged(object);
    let view = b.check(Op::CheckView(Some(ty)), &[object], guard)?;
    let index = b.int32(key, guard)?;
    let length = b.op(Op::ViewLength, &[view]);
    let index = b.check(Op::CheckIndex, &[index, length], guard)?;
    let Some(value) = value else {
        let data = b.op(Op::ViewData, &[view]);
        let load = Op::LoadView { ty, inside: false };
        let mut v = b.op(load, &[data, index]);
        if ty == ViewType::Uint32 {
            v = b.op(Op::Uint32ToFloat64, &[v]);
        }
        b.env.acc = Some(v);
        return Ok(Done::Typed);
    };
    let value = stored(b, ty, value, guard)?;
    let data = b.op(Op::ViewData, &[view]);
    let (block, bc) = (b.block, b.bc());
    let store = Op::StoreView { ty, inside: false };
    let n = b.g.push(block, bc, store, &[data, index, value]);
    b.memo.store(&b.g, n);
    // The instruction leaves no value in the accumulator.
    b.env.acc = None;
    Ok(Done::Typed)
}

/// Rule W4.
fn stored(
    b: &mut Builder<'_>,
    ty: ViewType,
    value: NodeId,
    guard: Guard,
) -> Result<NodeId, Refusal> {
    if ty.repr() == Repr::Float64 {
        return b.number(value, guard);
    }
    if ty != ViewType::Uint8Clamped {
        return b.truncated(value, guard);
    }
    let Some(i) = b.known_int32(value) else {
        let d = b.number(value, guard)?;
        return Ok(b.op(Op::ClampToUint8, &[d]));
    };
    let (least, most) = (b.int(0), b.int(255));
    let i = b.op(Op::Int32(Int32Op::Max), &[i, least]);
    Ok(b.op(Op::Int32(Int32Op::Min), &[i, most]))
}

/// `object.length` at the site `slot`, if the record says that the getter of the typed arrays gave it.
pub(super) fn length(
    b: &mut Builder<'_>,
    slot: u32,
    facts: &PropertyFacts,
    object: NodeId,
    guard: Guard,
) -> Result<Option<NodeId>, Refusal> {
    let layout = b.req.layout;
    let getter = layout.getter.view_length;
    let good = match (facts.state, &facts.cases[..]) {
        (IcState::Monomorphic, [case]) => {
            case.receiver.kind == ObjectKind::TypedArray
                && matches!(
                    case.access,
                    Access::Getter {
                        getter: FunctionRef::Builtin(id),
                        ..
                    } if u32::from(id) == getter
                )
        }
        _ => false,
    };
    if !good || b.ty(object).disjoint(Ty::OBJECT) {
        return Ok(None);
    }
    let object = b.tagged(object);
    // Rule W7.
    let word = b.word((slot * layout.feedback.slot_size + layout.feedback.key) / 8)?;
    let cell = b.g.add_cell(word);
    b.check(Op::CheckGetter { cell, getter }, &[object], guard)?;
    // A check for an element says more.
    let all = ViewType::ALL.map(|ty| Op::CheckView(Some(ty)));
    let known = all
        .into_iter()
        .find_map(|op| b.memo.find(&b.g, op, &[object]));
    let view = match known {
        Some(view) => view,
        None => b.check(Op::CheckView(None), &[object], guard)?,
    };
    Ok(Some(b.op(Op::ViewLength, &[view])))
}
