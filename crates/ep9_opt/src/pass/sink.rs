//! Takes away the new objects that only an exit needs.
//!
//! ```text
//!  p = NewObject(S) ; InitField(x) p, a ; InitField(y) p, b
//!  d = .. a * b ..                     the fields are read from `a` and `b` (`build/make.rs`)
//!  guard  state: r3 p, r4 d     ──>    guard  state: r4 d, r3 = new S (x a, y b)
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | O1 | An object goes if its uses are its own [`Op::InitField`]s and states. A phi, a return, a store of it, a call and a compare need it |
//! | O2 | Each of these states is the one of a guard with no safepoint, or of a new object or a code unit of a string: the VM makes the object at the exit, and nobody reads the frame before. At any other safepoint T0 or a handler can read the slot of the register |
//! | O3 | The values of the fields are made above each such state: the [`Op::InitField`]s are below the object with no guard between them, and the state is below them |
//! | O4 | The pass writes the states only. The object and its stores have no use then, and `dce` takes them away |
//! | O5 | A record has at most [`MOST_OBJECTS`] objects with [`MOST_FIELDS`] fields together. With more, all of them stay |

use crate::ir::{FieldAt, FrameState, Graph, NodeId, Op, Safepoint, Sunk};

/// The most objects of a state, as in the reader of the VM.
pub const MOST_OBJECTS: usize = 16;
/// The most fields of all objects of a state, as in the reader of the VM.
pub const MOST_FIELDS: usize = 64;

/// A new object that can go.
struct Object {
    node: NodeId,
    shape: u32,
    capacity: u16,
    fields: Vec<(u32, NodeId)>,
}

/// Takes the objects out of the states of `g`. It gives their number.
pub fn run(g: &mut Graph) -> usize {
    let objects = find(g);
    if objects.is_empty() {
        return 0;
    }
    for i in 0..g.frames.len() {
        let mut state = core::mem::take(&mut g.frames[i]);
        for o in &objects {
            let mut to = Vec::new();
            state.regs.retain(|&(r, v)| {
                let is = v == o.node;
                if is {
                    to.push(Some(r));
                }
                !is
            });
            if state.acc == Some(o.node) {
                state.acc = None;
                to.push(None);
            }
            if !to.is_empty() {
                state.objects.push(Sunk {
                    shape: o.shape,
                    capacity: o.capacity,
                    to,
                    fields: o.fields.clone(),
                });
            }
        }
        g.frames[i] = state;
    }
    objects.len()
}

/// Rule O2: nobody reads the frame at `op`, only after an exit.
pub fn is_quiet(op: Op) -> bool {
    match op {
        Op::NewObject { .. } | Op::CodeUnit => true,
        _ => op.safepoint() == Safepoint::None,
    }
}

/// The objects of rules O1 to O3, all of them or none (rule O5).
fn find(g: &Graph) -> Vec<Object> {
    let mut all: Vec<Object> = Vec::new();
    for n in g.order() {
        if let Op::NewObject {
            shape, capacity, ..
        } = g.node(n).op
            && let &[shape] = g.ids_of(shape)
        {
            all.push(Object {
                node: n,
                shape,
                capacity,
                fields: Vec::new(),
            });
        }
    }
    for n in g.order() {
        if all.is_empty() {
            return all;
        }
        let node = g.node(n);
        // The first input of an `InitField` is its object, and the second one can be another new object.
        let used = match (node.op, &node.ins[..]) {
            (Op::InitField { at }, &[object, v]) => {
                if let Some(o) = all.iter_mut().find(|o| o.node == object) {
                    match at {
                        FieldAt::Inside(offset) => o.fields.push((offset, v)),
                        FieldAt::Outside(_) => return Vec::new(),
                    }
                }
                &node.ins[1..]
            }
            (_, ins) => ins,
        };
        all.retain(|o| !used.contains(&o.node));
        if let Some(state) = g.frame_of(n).filter(|_| !is_quiet(node.op)) {
            all.retain(|o| !names(state, o.node));
        }
    }
    all.retain(|o| is_whole(g, o));
    let most = g.order().filter_map(|n| g.frame_of(n)).any(|s| {
        let here = all.iter().filter(|o| names(s, o.node));
        let (count, fields) = here.fold((0, 0), |(n, f), o| (n + 1, f + o.fields.len()));
        count > MOST_OBJECTS || fields > MOST_FIELDS
    });
    if most { Vec::new() } else { all }
}

fn names(state: &FrameState, object: NodeId) -> bool {
    state.values().any(|v| v == object)
}

/// Rule O3: no state names the object before it has all its fields, which are in its block.
fn is_whole(g: &Graph, o: &Object) -> bool {
    let nodes = &g.block(g.node(o.node).block).nodes;
    let mut left = o.fields.len();
    for &n in nodes.iter().skip_while(|&&n| n != o.node).skip(1) {
        let node = g.node(n);
        if left == 0 {
            break;
        }
        if matches!(node.op, Op::InitField { .. }) && node.ins.first() == Some(&o.node) {
            left -= 1;
        } else if g.frame_of(n).is_some_and(|s| names(s, o.node)) {
            return false;
        }
    }
    left == 0
}
