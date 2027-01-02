//! The simplest allocation that fits the contract of `regalloc`: each value has a native slot of its
//! own, and is in a register only at the node that makes it and at the nodes that read it. It is the
//! proof that every good graph has an allocation, and `lower` can be tested with it.

use ep9_opt::ir::{BlockId, Graph, NodeId, Op, Repr, Safepoint};
use ep9_opt::mach::{Machine, Out};
use ep9_opt::regalloc::{Allocation, Loc, Move, NodeAlloc};

/// The allocation of `g`.
pub fn allocate(g: &Graph, machine: &'static Machine) -> Allocation {
    let mut n = Naive {
        g,
        machine,
        out: Allocation {
            nodes: vec![NodeAlloc::default(); g.nodes.len()],
            at_start: vec![Vec::new(); g.blocks.len()],
            at_end: vec![Vec::new(); g.blocks.len()],
            entry_regs: vec![Vec::new(); g.blocks.len()],
            spills: g.nodes.len() as u32,
        },
    };
    for b in g.block_ids() {
        n.block(b);
    }
    n.out
}

struct Naive<'a> {
    g: &'a Graph,
    machine: &'static Machine,
    out: Allocation,
}

impl Naive<'_> {
    fn home(&self, v: NodeId) -> Loc {
        if self.g.const_node(v) {
            Loc::Const
        } else {
            Loc::Spill(v.0)
        }
    }

    fn block(&mut self, b: BlockId) {
        // The result of the node before, still in its register.
        let mut last: Option<Move> = None;
        for &n in &self.g.block(b).nodes {
            let node = self.g.node(n);
            if node.op == Op::Phi {
                self.out.nodes[n.index()].out = Some(Loc::Spill(n.0));
                continue;
            }
            let needs = (self.machine.needs)(&node.op);
            let mut a = NodeAlloc::default();
            a.before.extend(last.take());
            let mut gp = self
                .machine
                .gp
                .iter()
                .copied()
                .filter(|r| !needs.clobbers.contains(r))
                .filter(|r| needs.fixed.is_none_or(|(_, f)| f != *r))
                .filter(|r| needs.out != Out::Fixed(*r));
            let mut fp = self.machine.fp.iter().copied();
            for (i, &v) in node.ins.iter().enumerate() {
                let to = match needs.fixed {
                    Some((k, f)) if usize::from(k) == i => Loc::Gp(f),
                    _ if self.g.node(v).repr == Repr::Float64 => Loc::Fp(fp.next().unwrap()),
                    _ => Loc::Gp(gp.next().unwrap()),
                };
                // The value that the node before made is in its register, not in its slot yet.
                let from = match a.before.first() {
                    Some(m) if m.value == v => m.from,
                    _ => self.home(v),
                };
                a.before.push(Move { value: v, from, to });
                a.ins.push(to);
            }
            if let Some(state) = self.g.frame_of(n) {
                a.state = state.values().map(|v| self.home(v)).collect();
            }
            a.gp_temps = gp.by_ref().take(usize::from(needs.gp_temps)).collect();
            a.fp_temps = fp.by_ref().take(usize::from(needs.fp_temps)).collect();
            if node.repr != Repr::None && !self.g.const_node(n) {
                let out = match (needs.out, node.repr) {
                    (Out::Fixed(r), _) => Loc::Gp(r),
                    (_, Repr::Float64) => Loc::Fp(fp.next().unwrap()),
                    _ => Loc::Gp(gp.next().unwrap()),
                };
                a.out = Some(out);
                last = Some(Move {
                    value: n,
                    from: out,
                    to: Loc::Spill(n.0),
                });
            }
            // Nothing is live in a register here, so a cold block has nothing to save.
            debug_assert!(a.saves.is_empty() || node.op.safepoint() == Safepoint::Cold);
            self.out.nodes[n.index()] = a;
        }
        let g = self.g;
        for &s in &g.block(b).succs {
            let edge = g.block(s).preds.iter().position(|&p| p == b);
            for &p in &g.block(s).nodes {
                if g.node(p).op != Op::Phi {
                    break;
                }
                let v = g.node(p).ins[edge.unwrap()];
                let from = self.home(v);
                self.out.at_end[b.index()].push(Move {
                    value: v,
                    from,
                    to: Loc::Spill(p.0),
                });
            }
        }
    }
}
