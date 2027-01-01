//! Which frame slots hold which values, and so what each safepoint writes and what each exit lists.
//! Both halves read it: `lower` writes the stores and the exit records, `regalloc` takes a value
//! from its home.
//!
//! ```text
//!  entry        a<k>, receiver = their Param      r<i> = undefined (the VM fills the frame)
//!   (in a loop) only what the SlotLoads of the entry say
//!  safepoint    every register of the state has its value ; the registers that a step writes are
//!   (hot)       new, and their SlotLoad names them
//!  safepoint    the cold block does the same ; after it a slot is known only if it had the value
//!   (cold)      before (the hot path wrote nothing)
//!  merge        a slot is known if it holds one value on every edge, or if a phi of the block takes
//!               on each edge the value that the slot has there
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | S1 | [`SyncPlan::unsynced`] of a node is the part of its state that is not in the slots. A safepoint writes these registers before the table call, boxed; an exit record lists them, and no other. For a store the exit and the slow arm have the same list |
//! | S2 | Equal means equal as a JS value ([`JsValue`]): a slot with the parameter is in sync with its `CheckInt32` |
//! | S3 | A slot changes only at a safepoint: by a store of the plan, or by the step itself. So between two safepoints a value stays in its home ([`Homes`]) |
//! | S4 | A slot can name a node of a loop only in the round that made it. A header takes from its back edge only what a phi of the header takes, so an old value never looks like a new one |

use ep9_bytecode::Register;

use crate::ir::{BlockId, Graph, JsValue, NodeId, Op, Safepoint};

/// The value that a slot holds; `None` when nothing is known.
type Held = Option<JsValue>;

/// A slot of one block entry that changes more often than this is not known. It bounds the rounds;
/// a loop needs two changes.
const MOST_CHANGES: u8 = 8;

/// The stores of a graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncPlan {
    /// The run of `list` for each node.
    runs: Vec<(u32, u32)>,
    list: Vec<(Register, NodeId)>,
    /// The slots at each block entry.
    entry: Vec<Vec<Held>>,
    parameter_count: u32,
}

impl SyncPlan {
    /// The plan of a graph that `verify` passed.
    pub fn new(g: &Graph) -> SyncPlan {
        let slots = 1 + g.parameter_count as usize + g.register_count as usize;
        let mut plan = SyncPlan {
            runs: vec![(0, 0); g.nodes.len()],
            list: Vec::new(),
            entry: Vec::new(),
            parameter_count: g.parameter_count,
        };
        if g.blocks.is_empty() {
            return plan;
        }
        let mut first: Vec<Held> = vec![None; slots];
        if !g.osr {
            for held in first.iter_mut().skip(1 + g.parameter_count as usize) {
                *held = Some(JsValue::Const(g.values.undefined));
            }
        }
        for &n in &g.block(BlockId(0)).nodes {
            if let Op::Param(r) = g.node(n).op {
                let held = plan.index(r).and_then(|x| first.get_mut(x));
                if let Some(held @ None) = held {
                    *held = Some(JsValue::Node(n));
                }
            }
        }

        // `None` = no path came here yet: a merge then takes only what it knows (optimistic). When
        // nothing changes any more, each entry agrees with every edge into it, so by the number of
        // edges on a path each slot is right.
        let mut entry: Vec<Option<Vec<Held>>> = vec![None; g.blocks.len()];
        let mut exit: Vec<Option<Vec<Held>>> = vec![None; g.blocks.len()];
        let mut changes = vec![0u8; g.blocks.len() * slots];
        let mut again = true;
        while again {
            again = false;
            for b in g.block_ids() {
                let mut now = if b.index() == 0 {
                    first.clone()
                } else {
                    merge(g, b, &exit, slots)
                };
                if let Some(old) = &entry[b.index()] {
                    for (x, held) in now.iter_mut().enumerate() {
                        let count = &mut changes[b.index() * slots + x];
                        if *count > MOST_CHANGES {
                            *held = None;
                        } else if *held != old[x] {
                            *count += 1;
                        }
                    }
                }
                if entry[b.index()].as_ref() == Some(&now) {
                    continue;
                }
                again = true;
                let mut homes = Homes {
                    held: now.clone(),
                    parameter_count: g.parameter_count,
                };
                for &n in &g.block(b).nodes {
                    homes.after(g, n);
                }
                entry[b.index()] = Some(now);
                exit[b.index()] = Some(homes.held);
            }
        }
        plan.entry = entry.into_iter().map(Option::unwrap_or_default).collect();

        for b in g.block_ids() {
            let mut homes = plan.homes(b);
            for &n in &g.block(b).nodes {
                if let Some(state) = g.frame_of(n) {
                    let from = plan.list.len();
                    let regs = state.regs.iter().copied();
                    plan.list
                        .extend(regs.filter(|&(r, v)| homes.get(r) != Some(g.js(v))));
                    plan.runs[n.index()] = (from as u32, plan.list.len() as u32);
                }
                homes.after(g, n);
            }
        }
        plan
    }

    /// The registers of the state of `n` whose slots do not have the value of the state (rule S1),
    /// in the order of the state. Empty for a node with no state.
    pub fn unsynced(&self, n: NodeId) -> &[(Register, NodeId)] {
        let (from, to) = self.runs[n.index()];
        &self.list[from as usize..to as usize]
    }

    /// The slots at the entry of `b`. Walk it with [`Homes::after`].
    pub fn homes(&self, b: BlockId) -> Homes {
        Homes {
            held: self.entry[b.index()].clone(),
            parameter_count: self.parameter_count,
        }
    }

    fn index(&self, r: Register) -> Option<usize> {
        slot(self.parameter_count, r)
    }
}

/// The place of a register: the receiver, the parameters, the locals.
fn slot(params: u32, r: Register) -> Option<usize> {
    match (r.local_index(), r.parameter_index()) {
        (Some(i), _) => Some(1 + params as usize + i as usize),
        (_, Some(k)) => (k < params).then_some(1 + k as usize),
        _ => Some(0),
    }
}

fn register(params: u32, x: usize) -> Register {
    let p = params as usize;
    match x {
        0 => Register::RECEIVER,
        _ if x <= p => Register::parameter((x - 1) as u32),
        _ => Register::local((x - 1 - p) as u32),
    }
}

/// The slots at the entry of `b`, from the exits that are known.
fn merge(g: &Graph, b: BlockId, exit: &[Option<Vec<Held>>], slots: usize) -> Vec<Held> {
    let block = g.block(b);
    let edges: Vec<(usize, &Vec<Held>)> = block
        .preds
        .iter()
        .enumerate()
        .filter_map(|(i, p)| exit[p.index()].as_ref().map(|e| (i, e)))
        .collect();
    let phis: Vec<NodeId> = block
        .nodes
        .iter()
        .copied()
        .take_while(|&n| g.node(n).op == Op::Phi)
        .collect();
    (0..slots)
        .map(|x| {
            let (_, first) = edges.first()?;
            let held = first[x]?;
            if edges.iter().all(|(_, e)| e[x] == Some(held)) {
                return Some(held);
            }
            phis.iter()
                .find(|&&p| {
                    edges
                        .iter()
                        .all(|&(i, e)| e[x] == Some(g.js(g.node(p).ins[i])))
                })
                .map(|&p| JsValue::Node(p))
        })
        .collect()
}

/// The values in the frame slots at one point of a block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Homes {
    held: Vec<Held>,
    parameter_count: u32,
}

impl Homes {
    /// The value in the slot of `r`, if it is known.
    pub fn get(&self, r: Register) -> Option<JsValue> {
        self.held
            .get(slot(self.parameter_count, r)?)
            .copied()
            .flatten()
    }

    /// A register whose slot has the value `v` here.
    pub fn of(&self, v: JsValue) -> Option<Register> {
        self.held
            .iter()
            .position(|&h| h == Some(v))
            .map(|x| register(self.parameter_count, x))
    }

    /// Goes past the node `n`.
    pub fn after(&mut self, g: &Graph, n: NodeId) {
        let op = g.node(n).op;
        if let Some(state) = g.frame_of(n) {
            for &(r, v) in &state.regs {
                let Some(held) = slot(self.parameter_count, r).and_then(|x| self.held.get_mut(x))
                else {
                    continue;
                };
                let now = Some(g.js(v));
                match op.safepoint() {
                    Safepoint::None => {}
                    Safepoint::Hot => *held = now,
                    Safepoint::Cold if *held == now => {}
                    Safepoint::Cold => *held = None,
                }
            }
        }
        let mut write = |r: Register, v: Held| {
            if let Some(held) = slot(self.parameter_count, r).and_then(|x| self.held.get_mut(x)) {
                *held = v;
            }
        };
        match op {
            Op::Step { writes, .. } => writes.iter().for_each(|r| write(r, None)),
            Op::SlotLoad(r) => write(r, Some(JsValue::Node(n))),
            _ => {}
        }
    }
}
