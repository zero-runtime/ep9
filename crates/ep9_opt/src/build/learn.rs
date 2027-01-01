//! What the first round of `build` says about the loop phis, so that a second round knows them before
//! it builds the bodies.
//!
//! ```text
//!  while (b) { t = b; b = a % b; a = t }        a, b: parameters
//!
//!  round 1   a, b: a type that is not known ; `while (b)` has a Truthy ; the body checks that
//!            a and b are int32
//!  learn     each value that comes back is an int32, and each round checks the first one too
//!  round 2   above the loop: CheckInt32 a, CheckInt32 b ; phis of int32 ; `b != 0` ; no step
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | N1 | A phi gets a form if each value that comes back to it has the form for certain ([`forms_of_phis`]), and so has its first value; or else if a check of the phi runs in every round (rule H2 of `pass::hoist`): then a check of the first value goes above the loop, with the guard of that check and the state at the entry of the loop. A first value that can not pass gets none |
//! | N2 | There is a second round only if it is better: a first value gets a check, or a step or a `Truthy` has such a phi as its input (`JumpIfToBoolean` has no feedback, so only the form of its input makes it a compare) |
//! | N3 | The form is no guess in round 2: an input with another form has no change of form and breaks the round ([`Rule::Form`](crate::ir::Rule::Form)). The graph of round 1 is then the result |

use ep9_bytecode::Register;

use crate::ir::analysis::{Analysis, BitSet};
use crate::ir::{BlockId, Graph, Guard, JsValue, NodeId, Op, Repr, Ty};
use crate::pass::repr::{form_of, forms_of_phis};

/// What round 2 knows about the phi of one register at one loop header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hint {
    /// The offset of the header.
    pub header: u32,
    /// Which copy of the header it is (rule L4 of `cfg.rs`).
    pub copy: u32,
    /// The register.
    pub register: Register,
    /// The form of the phi.
    pub form: Repr,
    /// The guard of the check of the first value, if it may need one.
    pub guard: Option<Guard>,
}

/// A check of a value that runs in a block.
#[derive(Clone, Copy, Debug)]
struct Check {
    block: BlockId,
    value: JsValue,
    /// The form that the value has when it passes.
    form: Repr,
    guard: Guard,
}

/// The hints for round 2; none when a second round is no better (rule N2).
pub fn learn(g: &Graph) -> Vec<Hint> {
    let a = Analysis::new(g);
    if a.loops.is_empty() {
        return Vec::new();
    }
    let mut checks: Vec<Check> = Vec::new();
    for n in g.order() {
        let node = g.node(n);
        let form = match node.op {
            Op::CheckInt32 => Repr::Int32,
            Op::CheckNumber | Op::TruncateInt32 => Repr::Float64,
            _ => continue,
        };
        if let (Some(guard), Some(&v)) = (node.guard, node.ins.first()) {
            checks.push(Check {
                block: node.block,
                value: g.js(v),
                form,
                guard,
            });
        }
    }

    // The checks of the first values, inner loops first: the check above an inner loop is one more
    // check in the outer loop.
    let mut loops: Vec<_> = a.loops.iter().collect();
    loops.sort_by_key(|l| core::cmp::Reverse(l.depth));
    let mut first: Vec<Option<(Repr, Guard)>> = vec![None; g.nodes.len()];
    for l in loops {
        let Some(pre) = l.preheader else { continue };
        let mut inside = BitSet::new(g.blocks.len());
        for b in &l.blocks {
            inside.insert(b.index());
        }
        for &p in &g.block(l.header).nodes {
            if g.node(p).op != Op::Phi {
                break;
            }
            let v = g.node(p).ins[0];
            if form_of(g, &[], v).is_some_and(|f| f != Repr::Tagged) {
                continue;
            }
            let check = checks.iter().find(|c| {
                c.value == JsValue::Node(p)
                    && inside.contains(c.block.index())
                    && l.back_edges.iter().all(|&e| a.dominates(c.block, e))
            });
            // Rule B8: no check that leaves for certain.
            let can = |c: &&Check| match g.const_value(v) {
                Some(bits) if c.form == Repr::Int32 => g.values.is_int32(bits),
                _ => !g.node(v).ty.disjoint(Ty::NUMBER),
            };
            if let Some(&check) = check.filter(can) {
                first[p.index()] = Some((check.form, check.guard));
                checks.push(Check {
                    block: pre,
                    value: g.js(v),
                    ..check
                });
            }
        }
    }

    // A phi that a value of another form comes back to needs no check of the first one. Each turn
    // takes one check out, so this ends.
    let forms = loop {
        let forms = forms_of_phis(g, &|p| first[p.index()].map(|(form, _)| form));
        let bad = (0..first.len()).find(|&p| {
            first[p].is_some_and(|(form, _)| {
                forms[p] == Some(Repr::Tagged)
                    || form == Repr::Int32 && forms[p] != Some(Repr::Int32)
            })
        });
        match bad {
            Some(p) => first[p] = None,
            None => break forms,
        }
    };

    let known = |v: NodeId| match g.js(v) {
        JsValue::Node(p) if g.node(p).op == Op::Phi => {
            forms[p.index()].is_some_and(|f| f != Repr::Tagged)
        }
        _ => false,
    };
    let step = |n: NodeId| {
        matches!(
            g.node(n).op,
            Op::Step { .. } | Op::StepBranch { .. } | Op::Truthy
        ) && g.node(n).ins.iter().any(|&v| known(v))
    };
    if first.iter().all(Option::is_none) && !g.order().any(step) {
        return Vec::new();
    }
    let mut hints = Vec::new();
    for l in &a.loops {
        let Some(entry) = g.block(l.header).entry else {
            continue;
        };
        for &(register, p) in &g.frame(entry).regs {
            let phi = g.node(p).op == Op::Phi && g.node(p).block == l.header;
            if let (true, Some(form)) = (phi && known(p), forms[p.index()]) {
                hints.push(Hint {
                    header: g.block(l.header).bc,
                    copy: g.block(l.header).copy,
                    register,
                    form,
                    guard: first[p.index()].map(|(_, guard)| guard),
                });
            }
        }
    }
    hints
}
