//! The forms of values: what `build` and `repr` share to keep a graph good when a value gets another
//! form or goes away.
//!
//! ```text
//!  insert_blocks       the blocks of a body go to the place of its call
//!  drop_empty_blocks   the blocks that no edge reached
//!  drop_phis           p = Phi(v, p) ───────────────> v
//!  fold                CheckInt32 (BoxInt32 x) ─────> x        a check that cannot fail
//!                      CheckNumber (i : int32) ─────> Int32ToFloat64 i
//!                      TruncateInt32 (d : float64) ─> TruncateFloat64 d
//!                      CheckInt32 (d : float64) ────> Float64ToInt32 d
//!                      CheckInt32 (Uint32ToFloat64 i) ─> CheckUint32 i ; TruncateFloat64 of it ─> i
//!                      Floor (Int32ToFloat64 i) ────> Int32ToFloat64 i
//!                      Branch (BoolNot c) ──────────> Branch c, with the edges changed over
//!  convert             an input of another form than the op takes ─> a box or an Int32ToFloat64 above
//!                      the use ; for a phi at the end of the predecessor
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | F1 | A value takes the place of another one only if the two are the same JS value, and if it is made above every use of the other one |
//! | F2 | `convert` never makes a check. An input that would need one is [`Rule::Form`]: a pass gives a value a form only when every input of it has that form for certain |
//! | F3 | A change of form is made once in a block and used again below |
//! | F4 | `Branch c` for `Branch (BoolNot c)`, and `c` for `BoolNot (BoolNot c)`, read `c` further down than before. It has no home at a JS call (rule V5), so this needs a place with no call between ([`no_call_since`]) |

use core::ops::Range;

use crate::ir::hash::Table;
use crate::ir::{Block, BlockId, FloatFn, Graph, Ins, JsValue, NodeId, Op, Repr, Rule, Takes, Ty};
use crate::request::Refusal;

use super::repr;

/// A value for each node that goes away; the node itself for the others.
#[derive(Clone, Debug)]
pub struct Subst(Vec<NodeId>);

impl Subst {
    /// No change.
    pub fn new(g: &Graph) -> Subst {
        Subst((0..g.nodes.len()).map(NodeId::at).collect())
    }

    /// `old` is `new` from now on.
    pub fn set(&mut self, old: NodeId, new: NodeId) {
        self.0[old.index()] = new;
    }

    /// The value for `n`.
    pub fn get(&self, n: NodeId) -> NodeId {
        // A node made after the table has no entry and stays. Each step goes to a value above the
        // node, so it ends; the count bounds a bad table.
        let mut n = n;
        for _ in 0..self.0.len() {
            match self.0.get(n.index()) {
                Some(&m) if m != n => n = m,
                _ => break,
            }
        }
        n
    }

    /// Writes the values into every input and every state of `g`, and takes the old nodes out.
    pub fn apply(&self, g: &mut Graph) {
        let gone: Vec<bool> = (0..self.0.len())
            .map(|i| self.0[i] != NodeId::at(i))
            .collect();
        if !gone.contains(&true) {
            return;
        }
        let is_gone = |n: NodeId| gone.get(n.index()) == Some(&true);
        for block in &mut g.blocks {
            block.nodes.retain(|&n| !is_gone(n));
        }
        for i in 0..g.nodes.len() {
            if is_gone(NodeId::at(i)) {
                g.nodes[i].live = false;
                continue;
            }
            for v in g.nodes[i].ins.iter_mut() {
                *v = self.get(*v);
            }
        }
        for state in &mut g.frames {
            for (_, v) in &mut state.regs {
                *v = self.get(*v);
            }
            state.acc = state.acc.map(|v| self.get(v));
        }
    }
}

/// Takes away the blocks that have no node, and gives the others new numbers.
pub fn drop_empty_blocks(g: &mut Graph) {
    if g.blocks.iter().all(|b| !b.nodes.is_empty()) {
        return;
    }
    let mut new = Vec::with_capacity(g.blocks.len());
    let mut count = 0;
    for b in &g.blocks {
        new.push(BlockId::at(count));
        count += usize::from(!b.nodes.is_empty());
    }
    g.blocks.retain(|b| !b.nodes.is_empty());
    for (i, block) in g.blocks.iter_mut().enumerate() {
        for e in block.preds.iter_mut().chain(&mut block.succs) {
            *e = new[e.index()];
        }
        for &n in &block.nodes {
            g.nodes[n.index()].block = BlockId::at(i);
        }
    }
}

/// Gives new blocks their place: those of each range come right after the block with it. The ranges of one
/// block come in their order here, each with what comes after its blocks. A range comes after a block that was
/// there before it.
pub fn insert_blocks(g: &mut Graph, after: &[(BlockId, Range<u32>)]) {
    let Some(first) = after.iter().map(|a| a.1.start).min() else {
        return;
    };
    let mut ranges: Vec<Vec<Range<u32>>> = vec![Vec::new(); g.blocks.len()];
    for (b, range) in after {
        ranges[b.index()].push(range.clone());
    }
    let mut order: Vec<u32> = Vec::with_capacity(g.blocks.len());
    let mut open: Vec<Range<u32>> = vec![Range {
        start: 0,
        end: first,
    }];
    while let Some(range) = open.last_mut() {
        let Some(b) = range.next() else {
            open.pop();
            continue;
        };
        order.push(b);
        open.extend(ranges[b as usize].drain(..).rev());
    }
    let mut new = vec![BlockId(0); g.blocks.len()];
    for (i, &b) in order.iter().enumerate() {
        new[b as usize] = BlockId::at(i);
    }
    let mut old: Vec<Option<Block>> = core::mem::take(&mut g.blocks)
        .into_iter()
        .map(Some)
        .collect();
    g.blocks = order
        .iter()
        .filter_map(|&b| old[b as usize].take())
        .collect();
    for (i, block) in g.blocks.iter_mut().enumerate() {
        for e in block.preds.iter_mut().chain(&mut block.succs) {
            *e = new[e.index()];
        }
        for &n in &block.nodes {
            g.nodes[n.index()].block = BlockId::at(i);
        }
    }
}

/// Takes away the phis that are one value: each input is that value or the phi.
pub fn drop_phis(g: &mut Graph) {
    loop {
        let mut subst = Subst::new(g);
        let mut changed = false;
        for b in 0..g.blocks.len() {
            let phis = g.blocks[b].nodes.iter().copied();
            let phis: Vec<NodeId> = phis.take_while(|&n| g.node(n).op == Op::Phi).collect();
            let looped = g.blocks[b].preds.iter().any(|p| p.index() >= b);
            let mut constants = Vec::new();
            for p in phis {
                let first = g.node(p).ins.first().copied();
                match (one_value(g, &subst, p), first) {
                    // The pre-header is above the loop. Its value may also have a better form.
                    (Some(_), Some(v)) if looped || g.node(p).ins.len() == 1 => {
                        subst.set(p, v);
                        changed = true;
                    }
                    // The inputs may be checks of the constant or of the root, and then the phi has a form
                    // that this one does not have.
                    (Some(JsValue::Const(bits)), _) => {
                        let (want, have) =
                            (g.node(p).repr, repr::form_of_constant(&g.values, bits));
                        if repr::join(Some(want), Some(have)) == Some(want) {
                            constants.push((p, bits));
                        }
                    }
                    (Some(JsValue::Node(root)), _) if has_form(g, root, g.node(p).repr) => {
                        subst.set(p, root);
                        changed = true;
                    }
                    (Some(JsValue::Uint32(_)), Some(v))
                        if g.node(p).ins.iter().all(|&i| i == v || i == p)
                            && has_form(g, v, g.node(p).repr) =>
                    {
                        subst.set(p, v);
                        changed = true;
                    }
                    _ => {}
                }
            }
            changed |= !constants.is_empty();
            // A constant is made at the place of the phi, below the other phis.
            for &(p, bits) in &constants {
                let n = g.node_mut(p);
                n.op = Op::Const(bits);
                n.repr = n.op.repr();
                n.ins = Ins::new(&[]);
            }
            if !constants.is_empty() {
                let nodes = core::mem::take(&mut g.blocks[b].nodes);
                let (mut phis, rest): (Vec<NodeId>, Vec<NodeId>) =
                    nodes.into_iter().partition(|&n| g.node(n).op == Op::Phi);
                phis.extend(rest);
                g.blocks[b].nodes = phis;
            }
        }
        if !changed {
            return;
        }
        subst.apply(g);
    }
}

/// True if [`convert`] can give `v` the form `want`.
pub fn has_form(g: &Graph, v: NodeId, want: Repr) -> bool {
    repr::join(Some(want), repr::form_of(g, &[], v)) == Some(want)
}

/// The JS value of a phi whose inputs are all one value or the phi itself. `subst` has the phis that are
/// one value already.
fn one_value(g: &Graph, subst: &Subst, p: NodeId) -> Option<JsValue> {
    let mut one = None;
    for &v in g.node(p).ins.iter() {
        let mut js = g.js(v);
        while let JsValue::Node(n) = js
            && subst.get(n) != n
        {
            js = g.js(subst.get(n));
        }
        if js == JsValue::Node(p) || one == Some(js) {
            continue;
        }
        if one.is_some() {
            return None;
        }
        one = Some(js);
    }
    one
}

/// The value in a box, or `v`.
pub fn unboxed(g: &Graph, v: NodeId) -> NodeId {
    let n = g.node(v);
    match (n.op, n.ins.first()) {
        (Op::BoxInt32 | Op::BoxFloat64 | Op::BoxBool, Some(&i)) => i,
        _ => v,
    }
}

/// True if no JS call runs between `n` and `to`, or the end of `block` for `None` (rule F4). It looks at
/// one block only: for a node of another block the answer is no.
pub fn no_call_since(g: &Graph, block: BlockId, n: NodeId, to: Option<NodeId>) -> bool {
    let above = g.block(block).nodes.iter().rev();
    g.node(n).block == block
        && above
            .skip_while(|&&m| to.is_some_and(|to| m != to))
            .take_while(|&&m| m != n)
            .all(|&m| !g.node(m).op.is_js_call())
}

/// What `fold` does with a node.
enum Fold {
    /// It is this value.
    Is(NodeId),
    /// It is this op on these inputs. A guard that becomes no guard loses its state.
    Op(Op, Vec<NodeId>),
}

/// Takes away the checks that cannot fail and the changes of form that come back to the start.
pub fn fold(g: &mut Graph) {
    let mut subst = Subst::new(g);
    let order: Vec<NodeId> = g.order().collect();
    let calls = order.iter().any(|&n| g.node(n).op.is_js_call());
    // `n` may read the input of `not`, a `BoolNot` above it (rule F4).
    let near = |g: &Graph, n: NodeId, not: NodeId| {
        !calls || no_call_since(g, g.node(n).block, not, Some(n))
    };
    for n in order {
        for i in 0..g.node(n).ins.len() {
            let v = subst.get(g.node(n).ins[i]);
            g.node_mut(n).ins[i] = v;
        }
        match simpler(g, n, &near) {
            Some(Fold::Is(v)) => subst.set(n, v),
            Some(Fold::Op(op, ins)) => {
                g.set_ins(n, &ins);
                let node = g.node_mut(n);
                (node.op, node.repr) = (op, op.repr());
                if !op.is_guard() {
                    (node.frame, node.guard) = (None, None);
                }
            }
            None => {}
        }
        // A branch on the other answer is the branch with its two edges changed over.
        let node = g.node(n);
        if let (Op::Branch, Some(&c)) = (node.op, node.ins.first())
            && g.node(c).op == Op::BoolNot
            && near(g, n, c)
        {
            let (block, c) = (node.block, g.node(c).ins[0]);
            g.set_ins(n, &[c]);
            g.blocks[block.index()].succs.swap(0, 1);
        }
    }
    subst.apply(g);
}

fn simpler(g: &Graph, n: NodeId, near: &dyn Fn(&Graph, NodeId, NodeId) -> bool) -> Option<Fold> {
    let node = g.node(n);
    let &input = node.ins.first()?;
    let x = unboxed(g, input);
    let from = g.node(x);
    let number = || g.values.as_number(g.const_value(x)?);
    let int = || g.const_value(x).filter(|&v| g.values.is_int32(v));
    let is = Some(Fold::Is(x));
    let op = |op: Op, ins: &[NodeId]| Some(Fold::Op(op, ins.to_vec()));
    match node.op {
        Op::CheckInt32
        | Op::TruncateInt32
        | Op::TruncateFloat64
        | Op::Float64ToInt32
        | Op::CheckNumber
            if matches!(
                from.op,
                Op::Const(_) | Op::ConstInt32(_) | Op::ConstFloat64(_)
            ) =>
        {
            match node.op {
                Op::CheckNumber => op(Op::ConstFloat64(number()?.to_bits()), &[]),
                _ if from.repr == Repr::Int32 => is,
                _ => op(Op::ConstInt32(int()? as u32 as i32), &[]),
            }
        }
        Op::CheckInt32 | Op::TruncateInt32 | Op::TruncateFloat64 | Op::Float64ToInt32 => {
            match (from.repr, node.op) {
                (Repr::Int32, _) => is,
                // The bits of a uint32 are its ToInt32; it is an int32 if the highest one is 0.
                (Repr::Float64, _) if from.op == Op::Uint32ToFloat64 => {
                    let bits = *from.ins.first()?;
                    match node.op {
                        Op::TruncateInt32 | Op::TruncateFloat64 => Some(Fold::Is(bits)),
                        _ => op(Op::CheckUint32, &[bits]),
                    }
                }
                (Repr::Float64, _) if from.op == Op::Int32ToFloat64 => {
                    Some(Fold::Is(*from.ins.first()?))
                }
                (Repr::Float64, Op::TruncateInt32) => op(Op::TruncateFloat64, &[x]),
                (Repr::Float64, Op::CheckInt32) => op(Op::Float64ToInt32, &[x]),
                _ => None,
            }
        }
        // An int32 is its own integer.
        Op::Float64Fn(FloatFn::Floor | FloatFn::Ceil | FloatFn::Trunc | FloatFn::Round)
            if from.op == Op::Int32ToFloat64 =>
        {
            is
        }
        Op::Float64Fn(f) if g.const_value(x).is_some() => {
            op(Op::ConstFloat64(f.eval(number()?).to_bits()), &[])
        }
        Op::CheckNumber => match from.repr {
            Repr::Float64 => is,
            Repr::Int32 => op(Op::Int32ToFloat64, &[x]),
            _ => None,
        },
        Op::CheckBool if from.repr == Repr::Bool => is,
        Op::CheckNotHole if from.repr != Repr::Tagged => is,
        Op::CheckNotHole if g.const_value(x).is_some_and(|v| v != g.values.hole) => is,
        Op::Int32ToFloat64 if g.const_value(x).is_some() => {
            op(Op::ConstFloat64(number()?.to_bits()), &[])
        }
        Op::IsTrue if from.repr == Repr::Bool => is,
        Op::IsFalse if from.repr == Repr::Bool => op(Op::BoolNot, &[x]),
        Op::BoolNot if from.op == Op::BoolNot && near(g, n, x) => {
            Some(Fold::Is(*from.ins.first()?))
        }
        Op::BoxInt32 | Op::BoxFloat64 => {
            if let Some(v) = g.const_value(x) {
                return op(Op::Const(v), &[]);
            }
            (from.op == Op::Int32ToFloat64)
                .then(|| Fold::Op(Op::BoxInt32, vec![from.ins.first().copied().unwrap_or(x)]))
        }
        _ => None,
    }
}

/// The changes of form that are made, by value and form.
type Made = Table<(NodeId, Repr), NodeId>;

/// Gives each input the form that its op takes (rules F2 and F3). It needs the types of the booleans.
pub fn convert(g: &mut Graph) -> Result<(), Refusal> {
    let mut made: Vec<Made> = vec![Made::default(); g.blocks.len()];
    for (b, made) in made.iter_mut().enumerate() {
        let nodes = core::mem::take(&mut g.blocks[b].nodes);
        let mut out = Vec::with_capacity(nodes.len());
        for n in nodes {
            if g.node(n).op != Op::Phi {
                for i in 0..g.node(n).ins.len() {
                    let v = g.node(n).ins[i];
                    if let Some(want) = wanted(g, n, i) {
                        let v = change(g, made, &mut out, n, v, want)?;
                        g.node_mut(n).ins[i] = v;
                    }
                }
            }
            out.push(n);
        }
        g.blocks[b].nodes = out;
    }
    // The inputs of the phis: at the end of the predecessors, above the `Jump`.
    for b in 0..g.blocks.len() {
        for at in 0..g.blocks[b].nodes.len() {
            let p = g.blocks[b].nodes[at];
            if g.node(p).op != Op::Phi {
                break;
            }
            for i in 0..g.node(p).ins.len() {
                let v = g.node(p).ins[i];
                let Some(want) = wanted(g, p, i) else {
                    continue;
                };
                let pred = g.blocks[b].preds[i];
                let mut nodes = core::mem::take(&mut g.blocks[pred.index()].nodes);
                let jump = nodes.pop();
                let last = jump.unwrap_or(p);
                let v = change(g, &mut made[pred.index()], &mut nodes, last, v, want);
                nodes.extend(jump);
                g.blocks[pred.index()].nodes = nodes;
                g.node_mut(p).ins[i] = v?;
            }
        }
    }
    Ok(())
}

/// The form that input `i` of `n` must get; `None` if it has it.
fn wanted(g: &Graph, n: NodeId, i: usize) -> Option<Repr> {
    let node = g.node(n);
    let have = g.node(node.ins[i]).repr;
    let want = match node.op.takes(i) {
        Takes::Is(r) => r,
        Takes::Same => node.repr,
        Takes::Number if matches!(have, Repr::Int32 | Repr::Float64) => have,
        Takes::Number => Repr::Tagged,
    };
    (have != want).then_some(want)
}

/// The value `v` in the form `want`, made above the node `user` at the end of `out`.
fn change(
    g: &mut Graph,
    made: &mut Made,
    out: &mut Vec<NodeId>,
    user: NodeId,
    v: NodeId,
    want: Repr,
) -> Result<NodeId, Refusal> {
    let x = unboxed(g, v);
    if g.node(x).repr == want {
        return Ok(x);
    }
    if let Some(&n) = made.get(&(x, want)) {
        return Ok(n);
    }
    let bad = Refusal::Verify(Rule::Form);
    let mut make = |g: &mut Graph, op: Op, ins: &[NodeId]| {
        let (block, bc) = (g.node(user).block, g.node(user).bc);
        let n = g.push(block, bc, op, ins);
        // `push` put it into the block, whose list is in `out` now.
        g.blocks[block.index()].nodes.pop();
        out.push(n);
        n
    };
    let number = |bits: u64| g.values.as_number(bits);
    let constant = g.const_value(x).and_then(|bits| match want {
        Repr::Tagged => Some(Op::Const(bits)),
        Repr::Int32 if g.values.is_int32(bits) => Some(Op::ConstInt32(bits as u32 as i32)),
        Repr::Float64 => number(bits).map(|d| Op::ConstFloat64(d.to_bits())),
        // The way to the form is `IsTrue` of this constant.
        Repr::Bool if g.values.type_of(bits) == Ty::BOOL => Some(Op::Const(bits)),
        _ => None,
    });
    let (op, ins) = if let Some(op) = constant {
        if want == Repr::Bool {
            // The node is no constant for the allocator, so a use further down gets a new one.
            let v = make(g, op, &[]);
            return Ok(make(g, Op::IsTrue, &[v]));
        }
        (op, None)
    } else {
        let from = g.node(x);
        match (from.repr, want) {
            (Repr::Float64, Repr::Int32) if from.op == Op::Int32ToFloat64 => {
                return from.ins.first().copied().ok_or(bad);
            }
            (Repr::Int32, Repr::Float64) => (Op::Int32ToFloat64, Some(x)),
            (Repr::Float64, Repr::Tagged) if from.op == Op::Int32ToFloat64 => {
                (Op::BoxInt32, from.ins.first().copied())
            }
            (Repr::Int32, Repr::Tagged) => (Op::BoxInt32, Some(x)),
            (Repr::Float64, Repr::Tagged) => (Op::BoxFloat64, Some(x)),
            (Repr::Bool, Repr::Tagged) => (Op::BoxBool, Some(x)),
            (Repr::Tagged, Repr::Bool) if from.ty == Ty::BOOL => (Op::IsTrue, Some(x)),
            _ => return Err(bad),
        }
    };
    let n = make(g, op, ins.as_slice());
    made.insert((x, want), n);
    Ok(n)
}
