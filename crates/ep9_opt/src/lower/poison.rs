//! Rule W5: the frame slots that a safepoint may fill with a bad Value. Only for
//! [`TestControls::poison`](crate::request::TestControls::poison).
//!
//! A slot that the state does not name is dead for the bytecode, but the code may still rely on it: a value
//! has its home there, or a later state finds its value there and the plan writes no store (rule S3 of
//! `pass::sync`: nobody else writes a slot). So the slots that the code relies on go backward over the
//! graph, as live values do, and each other dead slot is free.
//!
//! ```text
//!  relied on before n  =  the slots that a place of n reads
//!                       + the registers of the state of n that the plan does not store
//!                       + (relied on after n  -  the slots that n writes)
//! ```

use ep9_bytecode::Register;

use crate::ir::analysis::BitSet;
use crate::ir::{BlockId, Graph, NodeId, Op, Safepoint};
use crate::pass::Passed;
use crate::regalloc::{Allocation, Loc, Move};

/// Every register of the function: the receiver, the parameters, the locals.
fn registers(g: &Graph) -> Vec<Register> {
    let params = (0..g.parameter_count).map(Register::parameter);
    let locals = (0..g.register_count).map(Register::local);
    [Register::RECEIVER]
        .into_iter()
        .chain(params)
        .chain(locals)
        .collect()
}

/// The place of `r` in [`registers`].
fn number(g: &Graph, r: Register) -> usize {
    match (r.local_index(), r.parameter_index()) {
        (Some(i), _) => 1 + (g.parameter_count + i) as usize,
        (_, Some(k)) => 1 + k as usize,
        _ => 0,
    }
}

/// The registers that each safepoint may fill, by node.
pub fn free_slots(g: &Graph, passed: &Passed, alloc: &Allocation) -> Vec<Vec<Register>> {
    let all = registers(g);
    // The frames of bodies are above them. Nothing here fills a slot of those.
    let width = all.len() + g.room as usize;
    let home = |set: &mut BitSet, l: Loc| {
        if let Loc::Home(r) = l {
            set.insert(number(g, r));
        }
    };
    let moves = |set: &mut BitSet, list: &[Move]| list.iter().for_each(|m| home(set, m.from));
    let mut free = vec![Vec::new(); g.nodes.len()];
    let mut at_start = vec![BitSet::new(width); g.blocks.len()];
    // The sets only grow, so this ends. The lists of the last round are the right ones.
    let mut changed = true;
    while changed {
        changed = false;
        for b in g.block_ids().collect::<Vec<BlockId>>().into_iter().rev() {
            let block = g.block(b);
            let mut set = BitSet::new(width);
            for s in &block.succs {
                set.union_with(&at_start[s.index()]);
            }
            moves(&mut set, &alloc.at_end[b.index()]);
            for &n in block.nodes.iter().rev() {
                before(g, passed, alloc, n, &mut set, &mut free[n.index()], &all);
                let a = &alloc.nodes[n.index()];
                a.state
                    .iter()
                    .chain(&a.ins)
                    .for_each(|&l| home(&mut set, l));
                moves(&mut set, &a.before);
            }
            moves(&mut set, &alloc.at_start[b.index()]);
            changed |= at_start[b.index()].union_with(&set);
        }
    }
    free
}

/// Takes `set` from after `n` to before the stores of `n`, and gives what `n` may fill.
fn before(
    g: &Graph,
    passed: &Passed,
    alloc: &Allocation,
    n: NodeId,
    set: &mut BitSet,
    free: &mut Vec<Register>,
    all: &[Register],
) {
    let op = g.node(n).op;
    match op {
        Op::Step { writes, .. } => writes.iter().for_each(|r| set.remove(number(g, r))),
        Op::SlotLoad(r) => {
            set.insert(number(g, r));
        }
        _ => {}
    }
    debug_assert!(
        alloc.nodes[n.index()]
            .saves
            .iter()
            .all(|m| !matches!(m.to, Loc::Home(_)))
    );
    let Some(state) = g.frame_of(n) else {
        return;
    };
    if op.safepoint() != Safepoint::None {
        // The slow arm of a store reads its accumulator below the stores.
        let acc = (state.acc_place()).and_then(|i| alloc.nodes[n.index()].state.get(i));
        let read = |r: Register| acc == Some(&Loc::Home(r));
        let dead = |x: usize, r: Register| !set.contains(x) && state.get(r).is_none() && !read(r);
        *free = all
            .iter()
            .enumerate()
            .filter(|&(x, &r)| dead(x, r))
            .map(|(_, &r)| r)
            .collect();
    }
    let stored = passed.sync.unsynced(n);
    for &(r, v) in &state.regs {
        if !stored.contains(&(r, v)) {
            set.insert(number(g, r));
        } else if op.safepoint() == Safepoint::Hot {
            set.remove(number(g, r));
        }
    }
}
