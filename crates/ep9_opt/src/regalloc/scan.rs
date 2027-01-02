//! The scan: one walk over the number line that knows what each register holds.
//!
//! ```text
//!  block   entry registers: of the one predecessor | chosen here (a merge, a loop header)
//!  node    1  empty the registers that the op takes for itself
//!          2  a register for each input ; for each temp ; for the result
//!          3  the places of the state
//!          4  before = the registers that changed, each from its old place
//!          5  what dies goes ; a safepoint empties or saves the registers
//!  end     the moves into a merge or back to a loop header: at_end
//!  slots   a value that was read from a slot gets one, and one store below its definition
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | A1 | A value that is not in a register is a constant, or in its home, or in its slot. So to take a register away costs nothing at that place: the next reader finds the value |
//! | A2 | A slot is written once, just below the definition: it is right at each later place. In a loop that is one store in a round, and no store at each reader |
//! | A3 | The register that goes is the one whose value has the farthest next use in a register. A use past a table call counts as far: no register lives over it. A use behind the loop counts as farther than one in the next round |
//! | A4 | A loop header has the values in registers that its loop reads most, but some registers stay free for the body: as many as the values and the temps of the body take at one node, and at most `RESERVE` ([`Scan::body`]). A loop with a table call in each round has only phis there: any other value would be loaded again anyway |
//! | A5 | Two values share a slot if their intervals, taken with no holes, do not meet |
//! | A6 | Every choice is by a number and then by the order of the registers or of the nodes (rule K9) |

use ep9_bytecode::Register;

use crate::ir::analysis::BitSet;
use crate::ir::{BlockId, Graph, NodeId, Op, Repr, Rule, Safepoint};
use crate::mach::{Fp, Gp, Machine, Out};
use crate::pass::Passed;
use crate::pass::sync::Homes;
use crate::request::Refusal;

use super::intervals::{Intervals, Range, intervals};
use super::{Allocation, Loc, MAX_SPILLS, Move, needs, takes_const};

/// The most general and double registers that a loop header leaves to the body.
const RESERVE: (usize, usize) = (3, 3);
/// Added to the distance of a use that a table call comes before.
const LOST: u32 = 1 << 24;

/// The one answer to a register that is not there: the graph or the needs of an op are wrong.
const BROKEN: Refusal = Refusal::Verify(Rule::Alloc);

/// The two classes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Gp,
    Fp,
}

/// What each register holds, by its number. Only registers of [`Machine`] ever hold a value.
#[derive(Clone, Copy, PartialEq, Eq)]
struct File {
    gp: [Option<NodeId>; 16],
    fp: [Option<NodeId>; 32],
}

impl File {
    const EMPTY: File = File {
        gp: [None; 16],
        fp: [None; 32],
    };

    fn get(&self, l: Loc) -> Option<NodeId> {
        match l {
            Loc::Gp(r) => *self.gp.get(usize::from(r.0))?,
            Loc::Fp(r) => *self.fp.get(usize::from(r.0))?,
            _ => None,
        }
    }

    fn set(&mut self, l: Loc, v: Option<NodeId>) {
        let slot = match l {
            Loc::Gp(r) => self.gp.get_mut(usize::from(r.0)),
            Loc::Fp(r) => self.fp.get_mut(usize::from(r.0)),
            _ => None,
        };
        if let Some(slot) = slot {
            *slot = v;
        }
    }
}

/// The allocation of `g`.
pub(super) fn scan(
    g: &Graph,
    passed: &Passed,
    machine: &'static Machine,
) -> Result<Allocation, Refusal> {
    let mut s = Scan::new(g, passed, machine);
    for b in g.block_ids() {
        s.block(b)?;
    }
    s.finish()
}

struct Scan<'a> {
    g: &'a Graph,
    passed: &'a Passed,
    machine: &'static Machine,
    live: Intervals,
    /// The nodes in the order of the code: node k has the number 2k.
    order: Vec<NodeId>,
    /// The numbers where a value is read in a register, sorted.
    uses: Vec<Vec<u32>>,
    /// The numbers of the hot safepoints, sorted.
    hot: Vec<u32>,
    /// The numbers of each loop, by its first and its last block.
    spans: Vec<Range>,
    /// A register that saves a move, for the inputs of the phis that have one.
    hint: Vec<Option<Loc>>,
    /// The values that something reads from their slot.
    read: Vec<bool>,
    /// The values that a cold block saves.
    saved: Vec<bool>,
    /// The registers at each block entry that was chosen, and at each block end.
    entry: Vec<Option<File>>,
    end: Vec<Option<(File, Homes)>>,
    out: Allocation,
}

impl<'a> Scan<'a> {
    fn new(g: &'a Graph, passed: &'a Passed, machine: &'static Machine) -> Scan<'a> {
        let live = intervals(g, &passed.liveness);
        let mut uses: Vec<Vec<u32>> = vec![Vec::new(); g.nodes.len()];
        let mut hot = Vec::new();
        for b in g.block_ids() {
            for &n in &g.block(b).nodes {
                let op = &g.node(n).op;
                if *op == Op::Phi {
                    for (&p, &v) in g.block(b).preds.iter().zip(g.node(n).ins.iter()) {
                        // The number of the edge: the end of the `Jump`. A constant goes there with
                        // no register of its own.
                        if !g.const_node(v) {
                            uses[v.index()].push(live.blocks[p.index()].to - 1);
                        }
                    }
                    continue;
                }
                let at = live.at[n.index()];
                if op.safepoint() == Safepoint::Hot {
                    hot.push(at);
                }
                for (i, &v) in g.node(n).ins.iter().enumerate() {
                    if !(takes_const(op, i) && g.const_node(v) || g.unread(n, i)) {
                        uses[v.index()].push(at);
                    }
                }
            }
        }
        for u in &mut uses {
            u.sort_unstable();
            u.dedup();
        }
        let spans = passed
            .analysis
            .loops
            .iter()
            .map(|l| {
                let all = l.blocks.iter().map(|b| live.blocks[b.index()]);
                all.fold(
                    Range {
                        from: u32::MAX,
                        to: 0,
                    },
                    |a, b| Range {
                        from: a.from.min(b.from),
                        to: a.to.max(b.to),
                    },
                )
            })
            .collect();
        let blocks = g.blocks.len();
        Scan {
            g,
            passed,
            machine,
            live,
            order: g.order().collect(),
            uses,
            hot,
            spans,
            hint: vec![None; g.nodes.len()],
            read: vec![false; g.nodes.len()],
            saved: vec![false; g.nodes.len()],
            entry: vec![None; blocks],
            end: vec![None; blocks],
            out: Allocation {
                nodes: vec![Default::default(); g.nodes.len()],
                at_start: vec![Vec::new(); blocks],
                at_end: vec![Vec::new(); blocks],
                entry_regs: vec![Vec::new(); blocks],
                spills: 0,
            },
        }
    }

    // ---- registers ----

    fn class(&self, v: NodeId) -> Class {
        match self.g.node(v).repr {
            Repr::Float64 => Class::Fp,
            _ => Class::Gp,
        }
    }

    /// The registers of a class. The last ones of the list come first: the first ones are the
    /// accumulator and the arguments of the table calls.
    fn regs(&self, class: Class) -> impl Iterator<Item = Loc> + use<> {
        let m = self.machine;
        let gp = m.gp.iter().rev().map(|&r| Loc::Gp(r));
        let fp = m.fp.iter().rev().map(|&r| Loc::Fp(r));
        gp.filter(move |_| class == Class::Gp)
            .chain(fp.filter(move |_| class == Class::Fp))
    }

    fn all_regs(&self) -> impl Iterator<Item = Loc> + use<> {
        self.regs(Class::Gp).chain(self.regs(Class::Fp))
    }

    /// The register of `v`, but none of `not`.
    fn find(&self, f: &File, v: NodeId, not: &[Loc]) -> Option<Loc> {
        self.regs(self.class(v))
            .find(|&l| f.get(l) == Some(v) && !not.contains(&l))
    }

    /// Rule A1: where a reader finds `v`. A slot that is read gets its store at the end.
    fn place(&mut self, v: NodeId, f: &File, homes: &Homes) -> Loc {
        if let Some(l) = self.find(f, v, &[]) {
            return l;
        }
        if self.g.const_node(v) {
            return Loc::Const;
        }
        // A double comes out of its home with a test and a change of form, so a slot that is there
        // is better.
        let cheap = self.class(v) == Class::Gp || !self.read[v.index()];
        match self.home(v, homes) {
            Some(r) if cheap => Loc::Home(r),
            _ => {
                self.read[v.index()] = true;
                Loc::Spill(v.0)
            }
        }
    }

    fn home(&self, v: NodeId, homes: &Homes) -> Option<Register> {
        if self.g.may_be_in_state(v) {
            homes.of(self.g.js(v))
        } else {
            None
        }
    }

    // ---- distances ----

    /// How far the next use of `v` in a register is after `at`, a number in block `b` (rule A3).
    /// `None`: no such use.
    fn distance(&self, v: NodeId, at: u32, b: BlockId) -> Option<u32> {
        let uses = &self.uses[v.index()];
        let after = |n: u32| uses.get(uses.partition_point(|&u| u < n)).copied();
        let far = |from: u32, to: u32| {
            let next = self.hot.get(self.hot.partition_point(|&h| h < from));
            if next.is_some_and(|&h| h < to) {
                LOST
            } else {
                0
            }
        };
        let ahead = after(at);
        let mut best = ahead.map(|u| u - at + far(at, u));
        let mut next = self.passed.analysis.loop_of[b.index()];
        while let Some(i) = next {
            let (l, span) = (&self.passed.analysis.loops[i], self.spans[i]);
            next = l.parent;
            // Behind the loop: every round in between is work too.
            if ahead.is_some_and(|u| u >= span.to) {
                best = best.map(|d| d.saturating_add(8 * (span.to - span.from)));
            }
            // The phis of the header are new in each round.
            let phi = self.g.node(v).op == Op::Phi && self.g.node(v).block == l.header;
            let round = self.g.const_node(v)
                || !phi && self.passed.liveness.live_in[l.header.index()].contains(v.index());
            if let Some(u) = after(span.from)
                && round
                && u < span.to
            {
                let d = span.to - at + (u - span.from) + far(at, span.to).max(far(span.from, u));
                best = Some(best.map_or(d, |b| b.min(d)));
            }
        }
        best
    }

    /// True if `v` is read below the node at `at` of block `b`. `after` are the live nodes there; a
    /// constant can be made at any place, so only its uses count.
    fn wanted(&self, v: NodeId, at: u32, b: BlockId, after: &BitSet) -> bool {
        if self.g.const_node(v) {
            self.distance(v, at + 1, b).is_some()
        } else {
            after.contains(v.index())
        }
    }

    /// A register of `class` that is in no list of `locked`: an empty one, one with a value that
    /// another register has too, or the one of rule A3.
    fn free(
        &self,
        f: &File,
        class: Class,
        locked: &[Loc],
        at: u32,
        b: BlockId,
        homes: &Homes,
    ) -> Result<Loc, Refusal> {
        let open = || self.regs(class).filter(|l| !locked.contains(l));
        if let Some(l) = open().find(|&l| f.get(l).is_none()) {
            return Ok(l);
        }
        let twice = |l: Loc| f.get(l).is_some_and(|v| self.find(f, v, &[l]).is_some());
        if let Some(l) = open().find(|&l| twice(l)) {
            return Ok(l);
        }
        let mut best: Option<((u32, bool), Loc)> = None;
        for l in open() {
            let Some(v) = f.get(l) else { continue };
            let known =
                self.g.const_node(v) || self.read[v.index()] || self.home(v, homes).is_some();
            let key = (self.distance(v, at + 1, b).unwrap_or(u32::MAX), known);
            if best.is_none_or(|(k, _)| key > k) {
                best = Some((key, l));
            }
        }
        best.map(|(_, l)| l).ok_or(BROKEN)
    }

    // ---- blocks ----

    fn block(&mut self, b: BlockId) -> Result<(), Refusal> {
        let g = self.g;
        let block = g.block(b);
        let mut file = self.enter(b)?;
        let mut homes = self.passed.sync.homes(b);
        // From the end: the values that each node reads last. So one set goes forward with the nodes.
        let mut live = self.passed.liveness.live_out[b.index()].clone();
        let mut last: Vec<NodeId> = Vec::new();
        let mut nodes: Vec<(NodeId, bool, usize)> = Vec::with_capacity(block.nodes.len());
        for &n in block.nodes.iter().rev() {
            if g.node(n).op == Op::Phi {
                break;
            }
            let read = live.contains(n.index());
            live.remove(n.index());
            nodes.push((n, read, last.len()));
            last.extend(g.uses(n).filter(|v| live.insert(v.index())));
        }
        while let Some((n, read, from)) = nodes.pop() {
            for v in last.drain(from..) {
                live.remove(v.index());
            }
            if read {
                live.insert(n.index());
            }
            self.node(n, b, &mut file, &live, &homes)?;
            homes.after(g, n);
        }
        self.end[b.index()] = Some((file, homes));
        if let [s] = block.succs[..]
            && self.entry[s.index()].is_some()
        {
            // A back edge: the header has its registers already.
            self.edge(b, s)?;
        }
        Ok(())
    }

    /// The registers at the entry of `b`.
    fn enter(&mut self, b: BlockId) -> Result<File, Refusal> {
        let g = self.g;
        let block = g.block(b);
        match block.preds[..] {
            [] => Ok(File::EMPTY),
            [p] => {
                let mut file = self.end[p.index()].as_ref().ok_or(BROKEN)?.0;
                let live = &self.passed.liveness.live_in[b.index()];
                let at = self.live.blocks[b.index()].from;
                for l in self.all_regs() {
                    if let Some(v) = file.get(l)
                        && !live.contains(v.index())
                        && !(g.const_node(v) && self.distance(v, at, b).is_some())
                    {
                        file.set(l, None);
                    }
                }
                Ok(file)
            }
            _ => {
                let header = self
                    .passed
                    .analysis
                    .loops
                    .iter()
                    .position(|l| l.header == b);
                let file = self.choose(b, header);
                self.entry[b.index()] = Some(file);
                for &p in &block.preds {
                    if self.end[p.index()].is_some() {
                        self.edge(p, b)?;
                    }
                }
                Ok(file)
            }
        }
    }

    fn phis(&self, b: BlockId) -> impl Iterator<Item = NodeId> + use<'a> {
        let g = self.g;
        let nodes = &g.block(b).nodes;
        nodes
            .iter()
            .copied()
            .take_while(move |&n| g.node(n).op == Op::Phi)
    }

    /// Chooses the registers at a block with more than one predecessor. `header`: its loop. It sets
    /// the places of the phis.
    fn choose(&mut self, b: BlockId, header: Option<usize>) -> File {
        let g = self.g;
        let phis: Vec<NodeId> = self.phis(b).collect();
        let live = &self.passed.liveness.live_in[b.index()];
        let used: Vec<NodeId> = phis
            .iter()
            .copied()
            .filter(|p| live.contains(p.index()))
            .collect();
        let known: Vec<(usize, &File)> = g
            .block(b)
            .preds
            .iter()
            .enumerate()
            .filter_map(|(i, p)| self.end[p.index()].as_ref().map(|e| (i, &e.0)))
            .collect();
        let mut wanted: Vec<(u64, u32, NodeId)> = match header {
            Some(l) => self.loop_values(b, l, &used),
            None => self.merge_values(b, &used, &known),
        };
        wanted.sort_by_key(|&(score, near, v)| (core::cmp::Reverse(score), near, v));

        // How many predecessors have the value, or the input of the phi, in this register.
        let votes = |v: NodeId, l: Loc| {
            known
                .iter()
                .filter(|(i, f)| {
                    let v = if phis.contains(&v) {
                        g.node(v).ins[*i]
                    } else {
                        v
                    };
                    f.get(l) == Some(v)
                })
                .count()
        };
        let mut file = File::EMPTY;
        let mut later = Vec::new();
        let keep = header.map_or((0, 0), |l| self.body(l));
        let limit = |class: Class| match class {
            Class::Gp => self.machine.gp.len() - keep.0,
            Class::Fp => self.machine.fp.len() - keep.1,
        };
        let mut count = [0usize; 2];
        for &(_, _, v) in &wanted {
            let class = self.class(v);
            let c = &mut count[usize::from(class == Class::Fp)];
            if *c == limit(class) {
                continue;
            }
            *c += 1;
            let mut best: Option<(usize, Loc)> = None;
            for l in self.regs(class) {
                let n = votes(v, l);
                if file.get(l).is_none() && n > 0 && best.is_none_or(|(m, _)| n > m) {
                    best = Some((n, l));
                }
            }
            match best {
                Some((_, l)) => file.set(l, Some(v)),
                None => later.push(v),
            }
        }
        for v in later {
            // An empty register that no predecessor uses for another value is a free move; any empty
            // one is right.
            let used_in_pred = |l: Loc| known.iter().any(|(_, f)| f.get(l).is_some());
            let mut open = self.regs(self.class(v));
            let pick = open
                .find(|&l| file.get(l).is_none() && !used_in_pred(l))
                .or_else(|| self.regs(self.class(v)).find(|&l| file.get(l).is_none()));
            if let Some(l) = pick {
                file.set(l, Some(v));
            }
        }

        let homes = self.passed.sync.homes(b);
        for &p in &phis {
            let reg = self.find(&file, p, &[]);
            self.out.nodes[p.index()].out = match reg {
                Some(l) => Some(l),
                None if !used.contains(&p) => None,
                None if self.home(p, &homes).is_some() => None,
                None => Some(Loc::Spill(p.0)),
            };
            if let Some(l) = reg {
                for &v in g.node(p).ins.iter() {
                    let hint = &mut self.hint[v.index()];
                    *hint = hint.or(Some(l));
                    // 2-hop hint propagation for loop-carried arithmetic chains (e.g. x64 SSE2 2-addr).
                    if header.is_some()
                        && matches!(g.node(v).op, Op::Float64(_) | Op::Int32(_))
                        && let Some(&a) = g.node(v).ins.first()
                        && !g.const_node(a)
                        && g.node(a).op != Op::Phi
                    {
                        let h2 = &mut self.hint[a.index()];
                        *h2 = h2.or(Some(l));
                    }
                }
            }
        }
        file
    }

    /// Rule A4: the general and the double registers that the values and the temps of the body of the loop `l`
    /// take at one node, next to the values of the header.
    fn body(&self, l: usize) -> (usize, usize) {
        let (g, span) = (self.g, self.spans[l]);
        let of = &self.passed.analysis.loops[l];
        let hot = self.hot.partition_point(|&h| h < span.from);
        if self.hot.get(hot).is_some_and(|&h| h < span.to) {
            return RESERVE;
        }
        // Each phi of the header with the end of its last range.
        let phis: Vec<(NodeId, u32)> = (self.live.list.iter())
            .filter(|x| g.node(x.value).op == Op::Phi && g.node(x.value).block == of.header)
            .map(|x| (x.value, x.ranges.last().map_or(0, |r| r.to)))
            .collect();
        // By number: the values that the body made and that live there.
        let mut live = vec![[0i32; 2]; (span.to - span.from) as usize + 1];
        let place = |n: u32| (n.clamp(span.from, span.to) - span.from) as usize;
        for x in &self.live.list {
            let node = g.node(x.value);
            let inside = of.blocks.contains(&node.block);
            if !inside || node.op == Op::Phi && node.block == of.header {
                continue;
            }
            // Fused branch tests never write a GP register in `lower` (rule W3).
            if self.is_fused_test(x.value) {
                continue;
            }
            // The next value of a phi takes the register of the phi if nothing reads the old one any more.
            let made = self.live.at[x.value.index()] + 2;
            let takes = |&(p, end): &(NodeId, u32)| end <= made && g.node(p).ins.contains(&x.value);
            if phis.iter().any(takes) {
                continue;
            }
            let class = usize::from(self.class(x.value) == Class::Fp);
            for r in &x.ranges {
                live[place(r.from)][class] += 1;
                live[place(r.to)][class] -= 1;
            }
        }
        let (mut now, mut most) = ([0i32; 2], [0i32; 2]);
        let mut from = 0;
        for &b in &of.blocks {
            for &n in &g.block(b).nodes {
                let at = self.live.at[n.index()];
                let (read, written) = (place(at), place(at + 1));
                // The blocks of a loop are in order, and so are the numbers.
                for d in live.get(from..=read).unwrap_or_default() {
                    now = [now[0] + d[0], now[1] + d[1]];
                }
                from = from.max(read + 1);
                let needs = needs(self.machine, g, n);
                let fixed = usize::from(needs.fixed.is_some()) + needs.clobbers.len();
                let own = [usize::from(needs.gp_temps) + fixed, needs.fp_temps.into()];
                // The result lives with the inputs that live on, and with the temps.
                let after = live.get(from..=written).unwrap_or_default();
                let after = after.iter().fold(now, |a, d| [a[0] + d[0], a[1] + d[1]]);
                for (k, most) in most.iter_mut().enumerate() {
                    *most = (*most).max(now[k].max(after[k]) + own[k] as i32);
                }
            }
        }
        let most = most.map(|m| usize::try_from(m).unwrap_or(0));
        (most[0].min(RESERVE.0), most[1].min(RESERVE.1))
    }

    /// Rule A4: each value with how often its loop reads it, and its first use there.
    fn loop_values(&self, b: BlockId, l: usize, phis: &[NodeId]) -> Vec<(u64, u32, NodeId)> {
        let a = &self.passed.analysis;
        let (of, span) = (&a.loops[l], self.spans[l]);
        // The first table call that every round makes.
        let cut = of
            .blocks
            .iter()
            .filter(|&&h| of.back_edges.iter().all(|&e| a.dominates(h, e)))
            .filter_map(|h| {
                let r = self.live.blocks[h.index()];
                let next = self.hot.get(self.hot.partition_point(|&h| h < r.from));
                next.copied().filter(|&h| h < r.to)
            })
            .min();
        let mut depth_at: Vec<(Range, u32)> = Vec::new();
        for &x in &of.blocks {
            depth_at.push((
                self.live.blocks[x.index()],
                a.depth(x).saturating_sub(of.depth),
            ));
        }
        let score = |v: NodeId| -> Option<(u64, u32)> {
            let uses = &self.uses[v.index()];
            let first = uses.partition_point(|&u| u < span.from);
            let mut sum = 0;
            for &u in uses[first..].iter().take_while(|&&u| u < span.to) {
                if let Some((_, d)) = depth_at.iter().find(|(r, _)| r.from <= u && u < r.to) {
                    sum += 1u64 << (3 * (*d).min(6));
                }
            }
            (sum > 0).then(|| (sum, uses[first]))
        };
        let mut out = Vec::new();
        for &p in phis {
            match (score(p), cut) {
                (Some((_, near)), Some(cut)) if near > cut => {}
                // A spilled loop phi pays both a load and a back-edge store each turn; prefer it
                // over a 1-use read-only invariant.
                (Some((sum, near)), _) => out.push((sum.saturating_add(1), near, p)),
                // Only states read it: a register, if there is one, saves the store of each round.
                (None, None) if self.home(p, &self.passed.sync.homes(b)).is_none() => {
                    out.push((0, u32::MAX, p));
                }
                (None, _) => {}
            }
        }
        if cut.is_none() {
            let live = &self.passed.liveness.live_in[b.index()];
            for i in 0..self.g.nodes.len() {
                let v = NodeId::at(i);
                let there = live.contains(i) || self.g.const_node(v);
                if there
                    && !phis.contains(&v)
                    && let Some((sum, near)) = score(v)
                {
                    out.push((sum, near, v));
                }
            }
        }
        out
    }

    /// At a merge: the phis, and the values that a predecessor has in a register. The nearest use is
    /// the best.
    fn merge_values(
        &self,
        b: BlockId,
        phis: &[NodeId],
        known: &[(usize, &File)],
    ) -> Vec<(u64, u32, NodeId)> {
        let at = self.live.blocks[b.index()].from;
        let live = &self.passed.liveness.live_in[b.index()];
        let mut out = Vec::new();
        for &p in phis {
            let near = self.distance(p, at, b).unwrap_or(LOST);
            if near < LOST || self.home(p, &self.passed.sync.homes(b)).is_none() {
                out.push((0, near, p));
            }
        }
        let mut seen = phis.to_vec();
        for l in self.all_regs() {
            for (_, f) in known {
                let Some(v) = f.get(l) else { continue };
                if seen.contains(&v) {
                    continue;
                }
                seen.push(v);
                let constant = self.g.const_node(v);
                if !constant && !live.contains(v.index()) {
                    continue;
                }
                let there = known.iter().all(|(_, f)| self.find(f, v, &[]).is_some());
                match self.distance(v, at, b) {
                    Some(near) if near < LOST => out.push((0, near, v)),
                    // Only a state reads it, or a node far away: it stays if that costs no load.
                    _ if there && !constant => out.push((0, LOST, v)),
                    _ => {}
                }
            }
        }
        out
    }

    /// The moves of the edge from `p` to `b`: each register that `b` starts with, and the slots of its
    /// phis.
    fn edge(&mut self, p: BlockId, b: BlockId) -> Result<(), Refusal> {
        let g = self.g;
        let (file, homes) = self.end[p.index()].clone().ok_or(BROKEN)?;
        let entry = self.entry[b.index()].ok_or(BROKEN)?;
        let i = g.block(b).preds.iter().position(|&x| x == p);
        let i = i.ok_or(BROKEN)?;
        let input = |v: NodeId| {
            let n = g.node(v);
            if n.op == Op::Phi && n.block == b {
                n.ins.get(i).copied()
            } else {
                Some(v)
            }
        };
        let mut moves = Vec::new();
        for l in self.all_regs() {
            if let Some(v) = entry.get(l) {
                let value = input(v).ok_or(BROKEN)?;
                if file.get(l) != Some(value) {
                    let from = self.place(value, &file, &homes);
                    moves.push(Move { value, from, to: l });
                }
            }
        }
        for phi in self.phis(b) {
            if let Some(to @ Loc::Spill(_)) = self.out.nodes[phi.index()].out {
                let value = input(phi).ok_or(BROKEN)?;
                let from = self.place(value, &file, &homes);
                moves.push(Move { value, from, to });
            }
        }
        self.out.at_end[p.index()] = moves;
        Ok(())
    }

    // ---- nodes ----

    fn node(
        &mut self,
        n: NodeId,
        b: BlockId,
        file: &mut File,
        after: &BitSet,
        homes: &Homes,
    ) -> Result<(), Refusal> {
        let g = self.g;
        if g.const_node(n) {
            return Ok(());
        }
        let node = g.node(n);
        let op = &node.op;
        let needs = needs(self.machine, g, n);
        let at = self.live.at[n.index()];
        let guard = op.is_guard();
        let hot = op.safepoint() == Safepoint::Hot;
        let state: Vec<NodeId> = g.frame_of(n).into_iter().flat_map(|s| s.words()).collect();
        let old = *file;
        let clobbers: Vec<Loc> = needs.clobbers.iter().map(|&r| Loc::Gp(r)).collect();
        let fixed = needs
            .fixed
            .map(|(i, r)| (usize::from(i), Loc::Gp(r)))
            .filter(|&(i, _)| {
                let v = node.ins.get(i);
                v.is_some_and(|&v| !(takes_const(op, i) && g.const_node(v)))
            });

        // 1. The registers that the op takes for itself.
        let mut taken = clobbers.clone();
        taken.extend(fixed.map(|f| f.1));
        if let Out::Fixed(r) = needs.out {
            taken.push(Loc::Gp(r));
        }
        let mut homeless = Vec::new();
        for (k, &l) in taken.iter().enumerate() {
            if taken[..k].contains(&l) {
                continue;
            }
            if let Some(v) = file.get(l) {
                homeless.push(v);
                file.set(l, None);
            }
        }
        let mut ins = vec![Loc::Const; node.ins.len()];
        if let Some((i, l)) = fixed {
            let v = node.ins[i];
            homeless.push(v);
            file.set(l, Some(v));
            ins[i] = l;
        }
        for (k, &v) in homeless.iter().enumerate() {
            // After a table call no register has a value, so there only the sync needs it.
            let stays = if hot {
                state.contains(&v) && self.home(v, homes).is_none() && !g.const_node(v)
            } else {
                self.wanted(v, at, b, after) || state.contains(&v)
            };
            if !stays || homeless[..k].contains(&v) || self.find(file, v, &taken).is_some() {
                continue;
            }
            // The fixed input may stay where it is, if the op does not change that register.
            if let Some((i, l)) = fixed
                && node.ins[i] == v
                && !clobbers.contains(&l)
            {
                continue;
            }
            let mut open = self.regs(self.class(v));
            let open = open.find(|&l| file.get(l).is_none() && !taken.contains(&l));
            if let Some(l) = open {
                file.set(l, Some(v));
            }
        }

        // 2. The other inputs, first those that are in a register.
        let mut locked = taken.clone();
        for pass in 0..2 {
            for (i, &v) in node.ins.iter().enumerate() {
                let constant = takes_const(op, i) && g.const_node(v);
                if fixed.is_some_and(|f| f.0 == i) || constant || g.unread(n, i) {
                    continue;
                }
                let found = self.find(file, v, &clobbers);
                let l = match found {
                    Some(l) => l,
                    None if pass == 0 => continue,
                    None => {
                        let l = self.free(file, self.class(v), &locked, at, b, homes)?;
                        file.set(l, Some(v));
                        l
                    }
                };
                ins[i] = l;
                locked.push(l);
            }
        }
        let mut gp_temps: Vec<Gp> = Vec::new();
        let mut fp_temps: Vec<Fp> = Vec::new();
        for (class, count) in [(Class::Gp, needs.gp_temps), (Class::Fp, needs.fp_temps)] {
            for _ in 0..count {
                let l = self.free(file, class, &locked, at, b, homes)?;
                file.set(l, None);
                locked.push(l);
                match l {
                    Loc::Gp(r) => gp_temps.push(r),
                    Loc::Fp(r) => fp_temps.push(r),
                    _ => return Err(BROKEN),
                }
            }
        }

        // The result: not in a register of the state, if the op can leave (rule K6).
        // The code of a guard writes its result also when nothing reads it.
        let read = after.contains(n.index());
        let used = node.repr != Repr::None && (read || guard);
        let lazy = matches!(op, Op::Param(_) | Op::SlotLoad(_)) && {
            let mut later = homes.clone();
            later.after(g, n);
            self.home(n, &later).is_some()
        };
        let protects_state = guard || matches!(op, Op::BudgetPoll { .. } | Op::ChunkPoll { .. });
        let out = match needs.out {
            _ if !used || lazy => None,
            Out::Fixed(r) => Some(Loc::Gp(r)),
            Out::Any => {
                let class = self.class(n);
                let temp = |l: Loc| match l {
                    Loc::Gp(r) => gp_temps.contains(&r),
                    Loc::Fp(r) => fp_temps.contains(&r),
                    _ => false,
                };
                let same = ins.first().copied().filter(|_| op.in_place());
                let open = |l: Loc| {
                    !temp(l)
                        && !clobbers.contains(&l)
                        && match file.get(l) {
                            None => !fixed.is_some_and(|f| f.1 == l),
                            Some(v) => {
                                let named = protects_state && state.contains(&v) && same != Some(l);
                                !(self.wanted(v, at, b, after) || named)
                                    || (!ins.contains(&l) && self.find(file, v, &[l]).is_some())
                            }
                        }
                };
                let first = ins.first().copied();
                let second = is_commutative(*op).then(|| ins.get(1).copied()).flatten();
                let l = [self.wish(n, at), first, second]
                    .into_iter()
                    .flatten()
                    .filter(|&l| self.regs(class).any(|r| r == l))
                    .chain(self.regs(class))
                    .find(|&l| open(l));
                match l {
                    Some(l) => Some(l),
                    None => {
                        let l = self.free(file, class, &locked, at, b, homes)?;
                        file.set(l, None);
                        Some(l)
                    }
                }
            }
        };

        // 3. The places of the state, while the op runs.
        let mut places = Vec::with_capacity(state.len());
        for &v in &state {
            let mut not = clobbers.clone();
            if protects_state && !(op.in_place() && out == ins.first().copied()) {
                not.extend(out);
            }
            let l = match self.find(file, v, &not) {
                Some(l) => l,
                None => self.place(v, &File::EMPTY, homes),
            };
            places.push(l);
        }

        // 4. The moves.
        let mut before = Vec::new();
        for l in self.all_regs() {
            if let Some(value) = file.get(l)
                && old.get(l) != Some(value)
            {
                let from = self.place(value, &old, homes);
                before.push(Move { value, from, to: l });
            }
        }

        // 5. After the op.
        for &l in &clobbers {
            file.set(l, None);
        }
        for l in self.all_regs() {
            if let Some(v) = file.get(l) {
                let gone = hot || !self.wanted(v, at, b, after);
                // A copy in the register of the op is in the way of the next op.
                let copy = taken.contains(&l) && self.find(file, v, &[l]).is_some();
                if gone || copy {
                    file.set(l, None);
                }
            }
        }
        let mut saves = Vec::new();
        if op.safepoint() == Safepoint::Cold || op.calls_out() {
            for l in self.all_regs() {
                // The register of the result can have a copy of a value that is in another one too.
                if let Some(value) = file.get(l).filter(|_| Some(l) != out) {
                    self.saved[value.index()] = true;
                    let to = Loc::Spill(value.0);
                    saves.push(Move { value, from: l, to });
                }
            }
        }
        if let Some(l) = out {
            file.set(l, read.then_some(n));
        }
        let a = &mut self.out.nodes[n.index()];
        a.before = before;
        a.ins = ins;
        a.state = places;
        a.out = out;
        a.gp_temps = gp_temps;
        a.fp_temps = fp_temps;
        a.saves = saves;
        Ok(())
    }

    /// The register that saves a move of the result of `n`: that of the phi that takes it, or the one
    /// that its next reader needs.
    fn wish(&self, n: NodeId, at: u32) -> Option<Loc> {
        if let Some(l) = self.hint[n.index()] {
            return Some(l);
        }
        let next = *self.uses[n.index()].first()?;
        // The number of an edge is odd: it is no node.
        if next <= at || next % 2 != 0 {
            return None;
        }
        let node = self.g.node(*self.order.get(next as usize / 2)?);
        let (i, r) = (self.machine.needs)(&node.op).fixed?;
        (node.ins.get(usize::from(i)) == Some(&n)).then_some(Loc::Gp(r))
    }

    // ---- slots ----

    /// Rule K11: the slots of the values that live over the call `n` get them again from their homes, before the
    /// first node of `next` that has code.
    fn slots_again(&mut self, n: NodeId, next: &[NodeId], homes: &Homes) -> Result<(), Refusal> {
        let g = self.g;
        let at = self.live.at[n.index()];
        let next = next.iter().find(|&&m| !g.const_node(m)).ok_or(BROKEN)?;
        for x in &self.live.list {
            let v = x.value;
            let own = self.out.nodes[v.index()].out == Some(Loc::Spill(v.0));
            let over = |r: &Range| r.from <= at && at + 1 < r.to;
            if v == n || !(self.read[v.index()] || own) || !x.ranges.iter().any(over) {
                continue;
            }
            let from = Loc::Home(self.home(v, homes).ok_or(BROKEN)?);
            let before = &mut self.out.nodes[next.index()].before;
            for m in before.iter_mut().filter(|m| m.from == Loc::Spill(v.0)) {
                m.from = from;
            }
            before.push(Move {
                value: v,
                from,
                to: Loc::Spill(v.0),
            });
        }
        Ok(())
    }

    /// The stores of rule A2, and the numbers of the slots (rule A5). Until here the slot of a value
    /// has the number of its node.
    fn finish(mut self) -> Result<Allocation, Refusal> {
        let g = self.g;
        for b in g.block_ids() {
            let mut homes = self.passed.sync.homes(b);
            let nodes = &g.block(b).nodes;
            for (k, &v) in nodes.iter().enumerate() {
                homes.after(g, v);
                if g.site(v).is_some() {
                    self.slots_again(v, &nodes[k + 1..], &homes)?;
                }
                let out = self.out.nodes[v.index()].out;
                if !self.read[v.index()] || out == Some(Loc::Spill(v.0)) {
                    continue;
                }
                let from = match out {
                    Some(l) => l,
                    None => Loc::Home(self.home(v, &homes).ok_or(BROKEN)?),
                };
                let next = nodes[k + 1..]
                    .iter()
                    .find(|&&m| g.node(m).op != Op::Phi && !g.const_node(m));
                let next = next.ok_or(BROKEN)?;
                self.out.nodes[next.index()].before.push(Move {
                    value: v,
                    from,
                    to: Loc::Spill(v.0),
                });
            }
        }

        let all = Range {
            from: 0,
            to: u32::MAX,
        };
        let mut spans = vec![all; g.nodes.len()];
        for x in &self.live.list {
            if let (Some(a), Some(b)) = (x.ranges.first(), x.ranges.last()) {
                spans[x.value.index()] = Range {
                    from: a.from,
                    to: b.to,
                };
            }
        }
        let mut need: Vec<(Range, NodeId)> = Vec::new();
        for (i, &span) in spans.iter().enumerate() {
            let v = NodeId::at(i);
            let own = self.out.nodes[i].out == Some(Loc::Spill(v.0));
            if self.read[i] || self.saved[i] || own {
                need.push((span, v));
            }
        }
        need.sort_by_key(|&(r, v)| (r.from, v));
        let mut ends: Vec<u32> = Vec::new();
        let mut number: Vec<u32> = vec![u32::MAX; g.nodes.len()];
        for (r, v) in need {
            let k = ends.iter().position(|&end| end <= r.from);
            let k = k.unwrap_or(ends.len());
            if k == ends.len() {
                ends.push(0);
            }
            ends[k] = r.to;
            number[v.index()] = k as u32;
        }
        if ends.len() > MAX_SPILLS as usize {
            return Err(Refusal::TooLarge);
        }

        let slot = |l: &mut Loc| {
            if let Loc::Spill(v) = l {
                *v = number[*v as usize];
            }
        };
        let moves = |list: &mut Vec<Move>| {
            for m in list.iter_mut() {
                slot(&mut m.from);
                slot(&mut m.to);
            }
            list.retain(|m| m.from != m.to);
        };
        for a in &mut self.out.nodes {
            moves(&mut a.before);
            moves(&mut a.saves);
            a.ins.iter_mut().chain(&mut a.state).for_each(slot);
            a.out.iter_mut().for_each(slot);
        }
        self.out.at_end.iter_mut().for_each(moves);
        for (b, file) in self.entry.iter().enumerate() {
            if let Some(f) = file {
                let mut regs = Vec::new();
                for &r in self.machine.gp {
                    if let Some(v) = f.gp[usize::from(r.0)] {
                        regs.push((v, Loc::Gp(r)));
                    }
                }
                for &r in self.machine.fp {
                    if let Some(v) = f.fp[usize::from(r.0)] {
                        regs.push((v, Loc::Fp(r)));
                    }
                }
                self.out.entry_regs[b] = regs;
            }
        }
        self.out.spills = ends.len() as u32;
        Ok(self.out)
    }

    /// True if `n` is a boolean test that `lower` fuses directly into the block's `Branch`
    /// without writing a GP result register (rule W3).
    fn is_fused_test(&self, n: NodeId) -> bool {
        let g = self.g;
        let test = matches!(
            g.node(n).op,
            Op::CompareInt32(_)
                | Op::CompareFloat64(_)
                | Op::IsTrue
                | Op::IsFalse
                | Op::IsNullish
                | Op::RefEqual
                | Op::Is(_)
                | Op::IsTarget(_)
                | Op::BoolNot
        );
        if !test || self.uses[n.index()].len() != 1 {
            return false;
        }
        let nodes = &g.block(g.node(n).block).nodes;
        let Some(pos) = nodes.iter().position(|&m| m == n) else {
            return false;
        };
        let Some(&below) = nodes[pos + 1..].iter().find(|&&m| !g.const_node(m)) else {
            return false;
        };
        g.node(below).op == Op::Branch && g.node(below).ins.first() == Some(&n)
    }
}

/// True for binary ops where `dst == ins[1]` avoids a 2-address copy on x86-64.
fn is_commutative(op: Op) -> bool {
    use crate::ir::{FloatOp, Int32Op};
    matches!(
        op,
        Op::Int32(
            Int32Op::Add
                | Int32Op::AddIn
                | Int32Op::AddLow
                | Int32Op::Mul
                | Int32Op::MulIn
                | Int32Op::MulWide
                | Int32Op::MulZero
                | Int32Op::MulLow
                | Int32Op::Imul
                | Int32Op::And
                | Int32Op::Or
                | Int32Op::Xor
                | Int32Op::Min
                | Int32Op::Max
        ) | Op::Float64(FloatOp::Add | FloatOp::Mul)
    )
}
