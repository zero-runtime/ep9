//! The check of an allocation: a walk with a symbolic machine that knows which value each register
//! and each native slot holds. It is the meaning of the lists of [`Allocation`].
//!
//! ```text
//!  machine   Gp, Fp, Spill -> value ;  the homes come from pass::sync::Homes
//!
//!  block     start = what all predecessors agree on ; phi p is in out(p) if each predecessor has the
//!            input of p there ; at_start moves
//!  node      before moves (parallel) ; inputs and state read ; the op ; out
//!            hot safepoint : no register holds a value
//!            cold safepoint: only the registers of `saves` hold their values ; a slot of `saves` is
//!                            unknown (the hot path did not write it), but if it had the value before
//!  Jump      at_end moves, then the edge
//! ```
//!
//! | Error | When |
//! |---|---|
//! | [`Wrong::Value`] | a place that a node, a state or a move reads does not hold the value: as a JS value for a home, as the node for the others |
//! | [`Wrong::Class`] | a register of the wrong class or not of [`Machine`], or no register where the op needs one |
//! | [`Wrong::Clash`] | a result, a temp or a changed register that holds a value which the node still needs (rule K6), an input that is not the fixed one in a register that the op changes, or two moves to one place |
//! | [`Wrong::Shape`] | a list with a wrong length, a slot that is not below `spills`, a move to a home, or moves at the wrong end of an edge |

use std::collections::BTreeMap;

use crate::ir::{BlockId, Graph, NodeId, Op, Repr, Safepoint};
use crate::mach::{Machine, Out};
use crate::pass::Passed;
use crate::pass::sync::Homes;

use super::{Allocation, Loc, Move, needs, takes_const};

/// What is wrong with an allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrong {
    /// The place does not hold the value that the node reads.
    Value {
        /// The reader.
        node: NodeId,
        /// The value.
        value: NodeId,
        /// The place.
        loc: Loc,
    },
    /// A register that the node may not have there.
    Class(NodeId, Loc),
    /// A place that holds something else that the node needs.
    Clash(NodeId, Loc),
    /// The form of the lists at this node.
    Shape(NodeId),
}

/// What each place holds.
type Held = BTreeMap<Loc, NodeId>;

/// The first error of `alloc`, an allocation of `g` for `machine`.
pub fn verify(
    g: &Graph,
    passed: &Passed,
    machine: &'static Machine,
    alloc: &Allocation,
) -> Result<(), Wrong> {
    if alloc.nodes.len() != g.nodes.len()
        || alloc.at_start.len() != g.blocks.len()
        || alloc.at_end.len() != g.blocks.len()
    {
        return Err(Wrong::Shape(NodeId(0)));
    }
    let walk = Walk {
        g,
        passed,
        machine,
        alloc,
    };
    // Each round takes entries out of the start of a block and adds none, so it ends. The errors
    // count only in the last round: before it a loop header may know too much.
    let mut starts: Vec<Option<Held>> = vec![None; g.blocks.len()];
    let mut ends: Vec<Option<Held>> = vec![None; g.blocks.len()];
    loop {
        let mut changed = false;
        let mut first = None;
        for b in g.block_ids() {
            let start = walk.merge(b, &ends);
            let end = match &start {
                Ok(held) => walk.block(b, held.clone()),
                Err(e) => Err(*e),
            };
            match end {
                Ok(end) => {
                    changed |= starts[b.index()].as_ref() != start.as_ref().ok();
                    starts[b.index()] = start.ok();
                    ends[b.index()] = Some(end);
                }
                Err(e) => {
                    first = first.or(Some(e));
                    break;
                }
            }
        }
        match first {
            // A block with less knowledge is never right again, so the error is real.
            Some(e) => return Err(e),
            None if !changed => return Ok(()),
            None => {}
        }
    }
}

struct Walk<'a> {
    g: &'a Graph,
    passed: &'a Passed,
    machine: &'static Machine,
    alloc: &'a Allocation,
}

impl Walk<'_> {
    /// The places at the entry of `b`, with its phis.
    fn merge(&self, b: BlockId, ends: &[Option<Held>]) -> Result<Held, Wrong> {
        let block = self.g.block(b);
        let mut known = block
            .preds
            .iter()
            .enumerate()
            .filter_map(|(i, p)| ends[p.index()].as_ref().map(|h| (i, h)));
        let Some((_, first)) = known.next() else {
            return Ok(Held::new());
        };
        let rest: Vec<(usize, &Held)> = known.collect();
        let mut held: Held = first
            .iter()
            .filter(|(l, v)| rest.iter().all(|(_, h)| h.get(l) == Some(v)))
            .map(|(l, v)| (*l, *v))
            .collect();
        let mut phis = Held::new();
        for &p in &block.nodes {
            if self.g.node(p).op != Op::Phi {
                break;
            }
            let Some(out) = self.alloc.nodes[p.index()].out else {
                continue;
            };
            // A phi may start in a native slot: the edge moves write it there.
            if !matches!(out, Loc::Spill(k) if k < self.alloc.spills) {
                self.class(p, out, self.g.node(p).repr)?;
            }
            for (i, pred) in block.preds.iter().enumerate() {
                let Some(h) = &ends[pred.index()] else {
                    continue;
                };
                let v = self.g.node(p).ins[i];
                if h.get(&out) != Some(&v) {
                    return Err(Wrong::Value {
                        node: p,
                        value: v,
                        loc: out,
                    });
                }
            }
            if phis.insert(out, p).is_some() {
                return Err(Wrong::Clash(p, out));
            }
        }
        held.extend(phis);
        Ok(held)
    }

    fn block(&self, b: BlockId, mut held: Held) -> Result<Held, Wrong> {
        let block = self.g.block(b);
        let mut homes = self.passed.sync.homes(b);
        let first = block.nodes.first().copied().unwrap_or(NodeId(0));
        let (start, end) = (
            &self.alloc.at_start[b.index()],
            &self.alloc.at_end[b.index()],
        );
        if !start.is_empty() && block.preds.len() != 1 {
            return Err(Wrong::Shape(first));
        }
        self.moves(first, start, &mut held, &homes)?;
        for &n in &block.nodes {
            let op = self.g.node(n).op;
            if op == Op::Phi {
                continue;
            }
            if op.is_terminator() && op != Op::Jump && !end.is_empty() {
                return Err(Wrong::Shape(n));
            }
            self.node(n, &mut held, &homes)?;
            homes.after(self.g, n);
            if op == Op::Jump {
                self.moves(n, end, &mut held, &homes)?;
            }
        }
        Ok(held)
    }

    fn node(&self, n: NodeId, held: &mut Held, homes: &Homes) -> Result<(), Wrong> {
        let (node, a) = (self.g.node(n), &self.alloc.nodes[n.index()]);
        let state: Vec<NodeId> = self
            .g
            .frame_of(n)
            .into_iter()
            .flat_map(|s| s.words())
            .collect();
        if a.ins.len() != node.ins.len() || a.state.len() != state.len() {
            return Err(Wrong::Shape(n));
        }
        self.moves(n, &a.before, held, homes)?;
        for (i, (&v, &loc)) in node.ins.iter().zip(&a.ins).enumerate() {
            // Rule K12.
            if loc == Loc::Const && self.g.unread(n, i) {
                continue;
            }
            self.holds(n, v, loc, held, homes)?;
            if loc != Loc::Const {
                self.class(n, loc, self.g.node(v).repr)?;
            }
        }
        for (i, &loc) in a.ins.iter().enumerate() {
            if loc == Loc::Const && !takes_const(&node.op, i) && !self.g.unread(n, i) {
                return Err(Wrong::Class(n, loc));
            }
        }
        for (&v, &loc) in state.iter().zip(&a.state) {
            self.holds(n, v, loc, held, homes)?;
        }

        // What the op takes for itself.
        let needs = needs(self.machine, self.g, n);
        let temps = a.gp_temps.len() == usize::from(needs.gp_temps)
            && a.fp_temps.len() == usize::from(needs.fp_temps);
        if !temps {
            return Err(Wrong::Shape(n));
        }
        if let Some((i, r)) = needs.fixed
            && let Some(&loc) = a.ins.get(usize::from(i))
            && loc != Loc::Gp(r)
            && !(loc == Loc::Const && i > 0)
        {
            return Err(Wrong::Class(n, loc));
        }
        let mut own: Vec<Loc> = Vec::new();
        for &r in &a.gp_temps {
            self.class(n, Loc::Gp(r), Repr::Tagged)?;
            own.push(Loc::Gp(r));
        }
        for &r in &a.fp_temps {
            self.class(n, Loc::Fp(r), Repr::Float64)?;
            own.push(Loc::Fp(r));
        }
        for (i, l) in own.iter().enumerate() {
            if own[..i].contains(l) || a.ins.contains(l) || a.state.contains(l) || a.out == Some(*l)
            {
                return Err(Wrong::Clash(n, *l));
            }
        }
        for l in needs.clobbers.iter().map(|&r| Loc::Gp(r)) {
            // The op changes the register before it has read every input.
            let fixed = needs.fixed.map(|f| usize::from(f.0));
            if (0..a.ins.len()).any(|i| a.ins[i] == l && fixed != Some(i)) {
                return Err(Wrong::Clash(n, l));
            }
            own.push(l);
        }
        let same = a
            .out
            .filter(|&l| node.op.in_place() && a.ins.first() == Some(&l));
        let protects_state =
            node.op.is_guard() || matches!(node.op, Op::BudgetPoll { .. } | Op::ChunkPoll { .. });
        for l in own.iter().chain(a.out.iter().filter(|&&l| same != Some(l))) {
            // The exit stub and the cold block read the state after the op began.
            if a.state.contains(l) && node.frame.is_some() && protects_state {
                return Err(Wrong::Clash(n, *l));
            }
        }
        for l in &own {
            held.remove(l);
        }

        match node.op.safepoint() {
            Safepoint::None if !node.op.calls_out() => {
                if !a.saves.is_empty() {
                    return Err(Wrong::Shape(n));
                }
            }
            Safepoint::Hot => {
                if !a.saves.is_empty() {
                    return Err(Wrong::Shape(n));
                }
                // Rule K11.
                let stay = self.g.site(n).is_none();
                held.retain(|l, _| stay && matches!(l, Loc::Spill(_)));
            }
            Safepoint::None | Safepoint::Cold => {
                let mut slots = held.clone();
                self.moves(n, &a.saves, &mut slots, homes)?;
                for m in &a.saves {
                    if !matches!((m.from, m.to), (Loc::Gp(_) | Loc::Fp(_), Loc::Spill(_))) {
                        return Err(Wrong::Shape(n));
                    }
                    // The cold block writes what is there already.
                    if held.get(&m.to) != Some(&m.value) {
                        held.remove(&m.to);
                    }
                }
                held.retain(|l, _| {
                    matches!(l, Loc::Spill(_)) || a.saves.iter().any(|m| m.from == *l)
                });
            }
        }

        match a.out {
            Some(out) => {
                self.class(n, out, node.repr)?;
                if let Out::Fixed(r) = needs.out
                    && out != Loc::Gp(r)
                {
                    return Err(Wrong::Class(n, out));
                }
                held.insert(out, n);
            }
            // A fixed result register changes also when nothing uses the result.
            None => {
                if let Out::Fixed(r) = needs.out {
                    held.remove(&Loc::Gp(r));
                }
            }
        }
        Ok(())
    }

    /// Parallel moves (rule K7).
    fn moves(&self, n: NodeId, list: &[Move], held: &mut Held, homes: &Homes) -> Result<(), Wrong> {
        for (i, m) in list.iter().enumerate() {
            self.holds(n, m.value, m.from, held, homes)?;
            match m.to {
                Loc::Spill(k) if k < self.alloc.spills => {}
                Loc::Gp(_) | Loc::Fp(_) => self.class(n, m.to, self.g.node(m.value).repr)?,
                _ => return Err(Wrong::Shape(n)),
            }
            if list[..i].iter().any(|o| o.to == m.to) {
                return Err(Wrong::Clash(n, m.to));
            }
        }
        for m in list {
            held.insert(m.to, m.value);
        }
        Ok(())
    }

    /// `v` is in `loc`.
    fn holds(
        &self,
        node: NodeId,
        v: NodeId,
        loc: Loc,
        held: &Held,
        homes: &Homes,
    ) -> Result<(), Wrong> {
        let ok = match loc {
            Loc::Const => self.g.const_node(v),
            // The form of the value comes out of its Value with no check.
            Loc::Home(r) => homes.get(r) == Some(self.g.js(v)) && self.g.may_be_in_state(v),
            _ => held.get(&loc) == Some(&v),
        };
        if ok {
            Ok(())
        } else {
            Err(Wrong::Value {
                node,
                value: v,
                loc,
            })
        }
    }

    /// `loc` is a register for a value of the form `r`.
    fn class(&self, n: NodeId, loc: Loc, r: Repr) -> Result<(), Wrong> {
        let ok = match loc {
            Loc::Gp(x) => r != Repr::Float64 && self.machine.gp.contains(&x),
            Loc::Fp(x) => r == Repr::Float64 && self.machine.fp.contains(&x),
            _ => false,
        };
        if ok {
            Ok(())
        } else {
            Err(Wrong::Class(n, loc))
        }
    }
}
