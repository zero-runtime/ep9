//! The order of parallel moves (rule K7 of `regalloc`, rule W8): each place is read before it is
//! written.
//!
//! ```text
//!  a -> b, b -> c        Move 1, Move 0                      a place that nobody reads any more is free
//!  a -> b, b -> a        Swap(a, b)                          both registers of one class
//!  a -> b, b -> s, s -> a   Save(a) ; the others ; Load       a cycle with memory in it: one more slot
//! ```

use crate::regalloc::Loc;

/// One step of a list of moves. `usize` is the place of a move in the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The move, from its own place.
    Move(usize),
    /// The two registers change places. It does one or two moves of a cycle.
    Swap(Loc, Loc),
    /// The 64 bits at this place go to the extra slot.
    Save(Loc),
    /// The move, from the extra slot.
    Load(usize),
}

/// The order of the moves `(from, to)`. No two of them have one `to`.
pub fn order(moves: &[(Loc, Loc)]) -> Vec<Step> {
    let mut left: Vec<usize> = (0..moves.len())
        .filter(|&i| moves[i].0 != moves[i].1)
        .collect();
    let mut steps = Vec::with_capacity(left.len());
    while let Some(&first) = left.first() {
        let ready = left
            .iter()
            .position(|&i| !left.iter().any(|&j| moves[j].0 == moves[i].1));
        if let Some(k) = ready {
            steps.push(Step::Move(left.remove(k)));
            continue;
        }
        // Each place that is written is read by another move, so every move is in a cycle.
        let mut cycle = vec![first];
        let mut at = moves[first].1;
        while at != moves[first].0 {
            let Some(&next) = left.iter().find(|&&i| moves[i].0 == at) else {
                break;
            };
            cycle.push(next);
            at = moves[next].1;
        }
        left.retain(|i| !cycle.contains(i));
        let from = |i: usize| moves[cycle[i]].0;
        let general = (0..cycle.len()).all(|i| matches!(from(i), Loc::Gp(_)));
        let double = (0..cycle.len()).all(|i| matches!(from(i), Loc::Fp(_)));
        if general || double {
            // After the swap with place i, place i has its value, and the first place that of i.
            steps.extend((1..cycle.len()).map(|i| Step::Swap(from(0), from(i))));
        } else {
            steps.push(Step::Save(from(0)));
            steps.extend(cycle[1..].iter().rev().map(|&i| Step::Move(i)));
            steps.push(Step::Load(first));
        }
    }
    steps
}

/// True if the moves need the extra slot.
pub fn needs_slot(moves: &[(Loc, Loc)]) -> bool {
    order(moves).iter().any(|s| matches!(s, Step::Save(_)))
}
