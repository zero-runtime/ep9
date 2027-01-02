//! Which int32 values have a 0 in the high half of their register, on x86-64: an index that has one goes into the
//! address of an element as it is.
//!
//! ```text
//!   add esi, 1        writes 32 bits: the CPU sets the high half to 0       clean
//!   mov rdi, [Value]  the check of an int32 moves the whole Value           not clean: `mov r11d, edi` at each use
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | C1 | Clean are the int32 operations, a constant, a length and an element of a typed array: each of them ends with an instruction that writes a 32-bit register. A shift by the constant 0 is none, so it is as clean as its input |
//! | C2 | A phi is clean if each input is, with the phis of the loop taken as clean: the first value is, and each round keeps it |
//! | C3 | A move keeps the high half: between registers and native slots all 64 bits go. Out of a home only the low half comes ([`Mach::load_unboxed`](crate::mach::Mach::load_unboxed)) |
//! | C4 | With `TestControls::poison` the code tests each clean index ([`Mach::prove_clean`](crate::mach::Mach::prove_clean)) |

use crate::ir::{Graph, Int32Op, NodeId, Op, Repr};

/// By node: rule C1 or C2 holds.
pub fn clean(g: &Graph) -> Vec<bool> {
    let by_0 = |v: NodeId| matches!(g.node(v).op, Op::ConstInt32(i) if i & 31 == 0);
    // The input that says it for the node.
    let input = |n: NodeId| {
        let node = g.node(n);
        let shift = matches!(
            node.op,
            Op::Int32(Int32Op::Shl | Int32Op::Sar | Int32Op::Shr | Int32Op::ShrIn)
        );
        let same = node.op == Op::CheckIndex || shift && node.ins.get(1).is_some_and(|&v| by_0(v));
        same.then(|| node.ins.first().copied()).flatten()
    };
    let mut clean: Vec<bool> = vec![false; g.nodes.len()];
    let mut open: Vec<NodeId> = Vec::new();
    for n in g.order().filter(|&n| g.node(n).repr == Repr::Int32) {
        clean[n.index()] = match g.node(n).op {
            Op::Phi | Op::CheckIndex => {
                open.push(n);
                true
            }
            Op::Int32(_) => {
                if input(n).is_some() {
                    open.push(n);
                }
                true
            }
            Op::ConstInt32(_)
            | Op::ArrayLength
            | Op::ViewLength
            | Op::LoadView { .. }
            | Op::ModMagic
            | Op::ChunkEnd => true,
            _ => false,
        };
    }
    // Each round takes at least one node out.
    loop {
        let mut changed = false;
        for &n in &open {
            let all = match g.node(n).op {
                Op::Phi => g.node(n).ins.iter().all(|v| clean[v.index()]),
                _ => input(n).is_some_and(|v| clean[v.index()]),
            };
            if clean[n.index()] && !all {
                clean[n.index()] = false;
                changed = true;
            }
        }
        if !changed {
            return clean;
        }
    }
}
