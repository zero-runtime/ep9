//! The form of each phi: an int32 or a double where every input is one, so that a loop counter and a
//! sum stay in registers with no box.
//!
//! ```text
//!  before   p = Phi(BoxInt32 a, BoxInt32 b) : tagged ; x = CheckInt32 p ; ..
//!  after    p = Phi(a, b) : int32           ;          x = p            ; ..
//!
//!  form     not known ──> int32 ──> float64 ──> tagged
//!                    └──> bool ───────────────────┘
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | R1 | Optimistic, to a fixed point: the form of a phi is not known at the start and only goes to the right. An input is int32 if its JS value is an int32 for certain, a number if it has a double form, and a boolean if it has a boolean form or type |
//! | R2 | A phi that a hole or a value of an unknown type can reach stays `Tagged` |
//! | R3 | The change of form of an input goes to the end of the predecessor (rule G3), before its `Jump` ([`forms::convert`]) |
//! | R4 | A check of a phi that is now proven goes away: its uses take the phi. A frame state may name the phi in its new form (rule F5) |
//! | R5 | An element load that only number checks read gives a `Float64`: the load makes the check. One from a cell of Values that only int32 checks read gives an `Int32` in the same way |
//! | R6 | A loop phi whose first value has an unknown type is the work of `build/learn.rs`: it puts a check above the loop |

use super::forms::{self, unboxed};
use crate::ir::{Graph, NodeId, Op, Repr, Stores, Ty};
use crate::request::{Refusal, ValueBits};

/// Gives the phis and the element loads their forms.
pub fn run(g: &mut Graph) -> Result<(), Refusal> {
    number_loads(g);
    let form = forms_of_phis(g, &|_| None);
    for (node, form) in g.nodes.iter_mut().zip(&form) {
        if node.live && node.op == Op::Phi {
            node.repr = form.unwrap_or(Repr::Tagged);
        }
    }
    forms::fold(g);
    forms::convert(g)?;
    g.settle();
    Ok(())
}

/// The form of each phi, by node (rule R1). `entry` gives the form that input 0 of a phi will have,
/// where that is better than the one that it has.
pub fn forms_of_phis(g: &Graph, entry: &dyn Fn(NodeId) -> Option<Repr>) -> Vec<Option<Repr>> {
    let phis: Vec<NodeId> = g.order().filter(|&n| g.node(n).op == Op::Phi).collect();
    let mut form = vec![None; g.nodes.len()];
    // A form changes at most 3 times, so this ends.
    loop {
        let mut changed = false;
        for &p in &phis {
            let mut f = form[p.index()];
            for (i, &v) in g.node(p).ins.iter().enumerate() {
                let better = if i == 0 { entry(p) } else { None };
                f = join(f, better.or_else(|| form_of(g, &form, v)));
            }
            if f != form[p.index()] {
                form[p.index()] = f;
                changed = true;
            }
        }
        if !changed {
            return form;
        }
    }
}

/// The form of the constant `bits`.
pub fn form_of_constant(values: &ValueBits, bits: u64) -> Repr {
    let ty = values.type_of(bits);
    if values.is_int32(bits) {
        Repr::Int32
    } else if ty.is(Ty::NUMBER) {
        Repr::Float64
    } else if ty == Ty::BOOL {
        Repr::Bool
    } else {
        Repr::Tagged
    }
}

/// The form that the JS value of `v` can have with no check. `form` has the forms of the phis; a phi
/// that it does not have keeps its own.
///
/// It is never wider than the form of `v`: a check of a constant that always leaves (`CheckInt32` of
/// `null`) has a form that its constant does not have.
pub fn form_of(g: &Graph, form: &[Option<Repr>], v: NodeId) -> Option<Repr> {
    let x = unboxed(g, v);
    let node = g.node(x);
    if let Some(bits) = g.const_value(x) {
        let constant = form_of_constant(&g.values, bits);
        let narrower = join(Some(node.repr), Some(constant)) == Some(node.repr);
        return Some(if narrower { constant } else { node.repr });
    }
    match node.repr {
        _ if node.op == Op::Phi && !form.is_empty() => form[x.index()],
        _ if node.op == Op::Int32ToFloat64 => Some(Repr::Int32),
        Repr::Tagged if node.ty == Ty::BOOL => Some(Repr::Bool),
        r => Some(r),
    }
}

/// The form that holds the values of both.
pub fn join(a: Option<Repr>, b: Option<Repr>) -> Option<Repr> {
    match (a, b) {
        (None, r) | (r, None) => r,
        (Some(x), Some(y)) if x == y => a,
        (Some(Repr::Int32 | Repr::Float64), Some(Repr::Int32 | Repr::Float64)) => {
            Some(Repr::Float64)
        }
        _ => Some(Repr::Tagged),
    }
}

/// Rule R5. A load whose value is only truncated stays a Value: most of its elements are int32.
fn number_loads(g: &mut Graph) {
    let mut numbers = vec![false; g.nodes.len()];
    let mut ints = vec![false; g.nodes.len()];
    let mut others = vec![false; g.nodes.len()];
    for n in g.order() {
        for &v in g.node(n).ins.iter() {
            match g.node(n).op {
                Op::CheckNumber => numbers[v.index()] = true,
                Op::CheckInt32 => ints[v.index()] = true,
                Op::TruncateInt32 => {}
                _ => others[v.index()] = true,
            }
        }
    }
    for n in g.order().collect::<Vec<NodeId>>() {
        let Op::LoadElement { stores, .. } = g.node(n).op else {
            continue;
        };
        let form = match (numbers[n.index()], ints[n.index()], others[n.index()]) {
            (true, false, false) => Repr::Float64,
            (false, true, false) if stores == Stores::Values => Repr::Int32,
            _ => continue,
        };
        g.node_mut(n).repr = form;
        let ty = g.ty_of(n);
        g.node_mut(n).ty = ty;
    }
}
