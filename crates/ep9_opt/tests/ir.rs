//! The graph: its text, its rules (one broken graph for each), its types, and the passes that are
//! about the graph alone.

mod common;

use common::*;
use ep9_facts::{ElementsKind, ElementsKindSet, FactSource, ObjectKind, ShapeDesc, ShapeFlags};
use ep9_opt::ir::analysis::{Analysis, Liveness};
use ep9_opt::ir::verify::{Rule, verify, verify_all};
use ep9_opt::ir::*;
use ep9_opt::pass::sync::SyncPlan;
use ep9_opt::pass::{dce, worth};
use ep9_opt::request::Policy;

/// The rules that `g` breaks.
fn rules(g: &Graph) -> Vec<Rule> {
    let mut rules: Vec<Rule> = verify_all(g).into_iter().map(|b| b.rule).collect();
    rules.sort();
    rules.dedup();
    rules
}

#[track_caller]
fn good(g: &Graph) {
    if let Err(e) = verify(g) {
        panic!("{e}\n{g}");
    }
}

#[test]
fn the_text_of_a_graph() {
    let g = sum_loop();
    good(&g);
    golden("sum-loop.txt", &g.to_string());
    // The same steps give the same text.
    assert_eq!(g.to_string(), sum_loop().to_string());
}

/// Every op in one graph that is not run: the names and the parameters in the text, and the table of
/// the properties of the ops.
#[test]
fn the_table_of_the_ops() {
    let kinds = ElementsKindSet::of(ElementsKind::PackedInt32);
    let mut ops = vec![
        Op::Param(a(1)),
        Op::Const(V.undefined),
        Op::ConstInt32(-7),
        Op::ConstFloat64(0.5f64.to_bits()),
        Op::UnitConst(3),
        Op::Phi,
        Op::SlotLoad(r(4)),
        Op::FrameWord(FrameWord::Context),
        Op::CheckInt32,
        Op::CheckNumber,
        Op::CheckBool,
        Op::CheckNotHole,
        Op::TruncateInt32,
        Op::TruncateFloat64,
        Op::CheckShape {
            cell: CellRef(0),
            shapes: ShapeSpan { first: 0, len: 2 },
            handler: V.int32(25),
        },
        Op::CheckArray {
            kinds,
            writable: true,
        },
    ];
    ops.extend(Int32Op::ALL.map(Op::Int32));
    ops.extend(FloatOp::ALL.map(Op::Float64));
    ops.extend([Op::Float64Neg, Op::Int32ToFloat64]);
    ops.extend(Cond::ALL.map(Op::CompareInt32));
    ops.extend(Cond::ALL.map(Op::CompareFloat64));
    ops.extend([
        Op::IsTrue,
        Op::IsFalse,
        Op::IsNullish,
        Op::RefEqual,
        Op::BoolNot,
        Op::Float64ToBool,
        Op::BoxInt32,
        Op::BoxFloat64,
        Op::BoxBool,
        Op::LoadField { offset: 24 },
        Op::LoadSlotsField { offset: 8 },
        Op::ArrayLength,
        Op::DoubleElements,
        Op::LoadElement {
            stores: Stores::Both,
        },
        Op::StoreElement {
            stores: Stores::Doubles,
        },
        Op::LoadContextSlot { depth: 1, index: 2 },
        Op::Step {
            entry: StepEntry::Step1,
            writes: RegRange {
                first: r(2),
                count: 3,
            },
        },
        Op::StepBranch {
            entry: StepEntry::Number,
        },
        Op::CallAny,
        Op::Poll { slot: 9 },
        Op::Jump,
        Op::Branch,
        Op::Return,
        Op::LeaveT0,
    ]);
    let mut text =
        String::from("op | gives | guard | safepoint | effect | proven | goes with no use\n");
    for op in &ops {
        text += &format!(
            "{} | {} | {} | {:?} | {} | {} | {}\n",
            op.text(&V),
            op.repr().name(),
            op.is_guard(),
            op.safepoint(),
            op.is_effect(),
            op.proven(),
            op.removable()
        );
        // What the parts of the compiler take from each other's tables.
        assert!(op.gives(op.repr()), "{op:?}");
        // ToInt32 gives an int32 for any number, but its input may be no number.
        let truncates = matches!(op, Op::TruncateInt32 | Op::TruncateFloat64);
        assert_eq!(op.proven() && op.is_guard(), truncates, "{op:?}");
        assert!(!op.is_js_call() || op.safepoint() == Safepoint::Hot);
        assert!(!op.is_effect() || op.safepoint() != Safepoint::None);
        let (min, max) = op.arity();
        assert!(min <= max);
    }
    golden("ops.txt", &text);
}

/// The int32 ops against the JS result: `None` exactly when the result is no int32 or is -0.
#[test]
fn the_int32_ops_are_those_of_js() {
    let v = [
        0,
        1,
        -1,
        2,
        -2,
        3,
        7,
        -7,
        31,
        32,
        33,
        46341,
        65536,
        i32::MAX,
        i32::MAX - 1,
        i32::MIN,
        i32::MIN + 1,
    ];
    for &x in &v {
        for &y in &v {
            let (p, q) = (f64::from(x), f64::from(y));
            // The numbers of JS by doubles: sums and products of int32 are exact below 2^53, and a
            // product above it is no int32 either way.
            let rem = |a: i32, b: i32| match i64::from(a).checked_rem(i64::from(b)) {
                None => f64::NAN,
                Some(0) if a < 0 => -0.0,
                Some(r) => r as f64,
            };
            let want = |op: Int32Op| match op {
                Int32Op::Add => p + q,
                Int32Op::Sub => p - q,
                Int32Op::Mul => p * q,
                Int32Op::Div => p / q,
                Int32Op::Mod => rem(x, y),
                Int32Op::And => f64::from(x & y),
                Int32Op::Or => f64::from(x | y),
                Int32Op::Xor => f64::from(x ^ y),
                Int32Op::Shl => f64::from(x << (y & 31)),
                Int32Op::Sar => f64::from(x >> (y & 31)),
                Int32Op::Shr => f64::from((x as u32) >> (y & 31)),
            };
            for op in Int32Op::ALL {
                let value = V.number(want(op));
                let want = V.is_int32(value).then_some(value as u32 as i32);
                assert_eq!(op.eval(x, y), want, "{x} {} {y}", op.name());
                assert!(!op.proven() || want.is_some());
            }
        }
    }
}

#[test]
fn v1_a_use_with_no_maker_on_one_path() {
    let mut m = Make::new(1, 0);
    let p = m.op(Op::Param(a(0)), &[]);
    let c = m.op(Op::IsTrue, &[p]);
    let (yes, no) = (m.g.add_block(4), m.g.add_block(8));
    let end = m.g.add_block(12);
    m.branch(c, yes, no);
    (m.b, m.bc) = (yes, 4);
    let x = m.op(Op::Const(V.null), &[]);
    m.jump(end);
    m.b = no;
    m.jump(end);
    m.b = end;
    m.op(Op::Return, &[x]);
    assert_eq!(rules(&m.g), [Rule::Dominance]);
}

#[test]
fn v2_a_phi_needs_an_input_for_each_edge() {
    let mut g = sum_loop();
    let phi = g.block(BlockId(1)).nodes[0];
    let first = g.node(phi).ins[0];
    g.set_ins(phi, &[first]);
    assert_eq!(rules(&g), [Rule::Phi]);
}

/// `a[i] = 1` and then a check with the state before the store: T0 would store twice.
#[test]
fn v3_no_guard_after_the_effect_of_its_instruction() {
    let build = |late: u32| {
        let mut m = Make::new(2, 0);
        let (p, i) = (m.op(Op::Param(a(0)), &[]), m.op(Op::ConstInt32(0), &[]));
        let q = m.op(Op::Param(a(1)), &[]);
        m.at(4);
        let f = m.state(None, &[(a(0), p), (a(1), q)]);
        let kinds = ElementsKindSet::of(ElementsKind::PackedInt32);
        let arr = m.guard(
            Op::CheckArray {
                kinds,
                writable: true,
            },
            &[p],
            f,
        );
        m.guard(
            Op::StoreElement {
                stores: Stores::Values,
            },
            &[arr, i, i],
            f,
        );
        m.at(late);
        let f = m.state(None, &[(a(1), q)]);
        m.guard(Op::CheckInt32, &[q], f);
        let u = m.op(Op::Const(V.undefined), &[]);
        m.op(Op::Return, &[u]);
        m.g
    };
    good(&build(8));
    assert_eq!(rules(&build(4)), [Rule::GuardPlace]);
    assert_eq!(rules(&build(2)), [Rule::GuardPlace]);
}

#[test]
fn v4_no_cell_in_the_graph() {
    let mut m = Make::new(0, 0);
    let c = m.op(Op::Const(0x1000), &[]);
    m.op(Op::Return, &[c]);
    assert_eq!(rules(&m.g), [Rule::CellConst]);
}

/// A sum that is live across a call: good if its register is in the state of the call, broken if not.
#[test]
fn v5_a_value_across_a_call_has_a_home() {
    let build = |homed: bool| {
        let mut m = Make::new(1, 1);
        let p = m.op(Op::Param(a(0)), &[]);
        let f = m.state(None, &[(a(0), p)]);
        let x = m.guard(Op::CheckInt32, &[p], f);
        let y = m.guard(Op::Int32(Int32Op::Add), &[x, x], f);
        m.at(4);
        let live: &[_] = if homed { &[(r(0), y)] } else { &[] };
        let f = m.state(None, live);
        m.safe(Op::CallAny, &[], f);
        let v = m.op(Op::BoxInt32, &[y]);
        m.op(Op::Return, &[v]);
        m.g
    };
    good(&build(true));
    assert_eq!(rules(&build(false)), [Rule::CallHome]);
}

#[test]
fn v6_no_inner_address_across_a_poll() {
    let mut g = sum_loop();
    let n = g.block(BlockId(0)).nodes[0];
    g.node_mut(n).repr = Repr::Raw;
    assert!(rules(&g).contains(&Rule::RawLive));
}

#[test]
fn v7_a_narrow_type_needs_a_guard_that_leaves() {
    // A parameter that says it is an int32.
    let mut g = sum_loop();
    let p = g.block(BlockId(0)).nodes[0];
    g.node_mut(p).ty = Ty::INT32;
    assert_eq!(rules(&g), [Rule::Narrow]);
    // A trust that no node gives.
    let mut g = sum_loop();
    g.node_mut(p).trust = Trust::Proven;
    assert_eq!(rules(&g), [Rule::Narrow]);
    // A check that goes on after it failed.
    let mut g = sum_loop();
    let c = g.guards()[0];
    g.node_mut(c).guard = Some(Guard {
        policy: Policy::SlowPath,
        source: FactSource::Runtime,
        slot: None,
    });
    assert!(rules(&g).contains(&Rule::Narrow));
    // A wide type is no error: a pass may forget.
    let mut g = sum_loop();
    g.node_mut(c).ty = Ty::TOP;
    good(&g);
}

/// The check of the limit moves to the end of the pre-header, with the state at the loop entry.
#[test]
fn v8_a_moved_check_has_the_state_of_the_loop_entry() {
    let hoisted = |change: &dyn Fn(&mut Graph, &mut FrameState)| {
        let mut g = sum_loop();
        let (entry, header) = (BlockId(0), BlockId(1));
        let check = g.guards()[0];
        let mut state = g.entry_from(header, entry).expect("an entry state");
        change(&mut g, &mut state);
        g.place_at_end(check, entry);
        let state = g.add_frame(state);
        g.node_mut(check).frame = Some(state);
        g.settle();
        g
    };
    let mut g = hoisted(&|_, _| ());
    good(&g);
    let [n, zero] = g.block(BlockId(0)).nodes[..2] else {
        panic!()
    };
    let moved = g.guards()[0];
    let state = g.frame_of(moved).unwrap();
    assert_eq!(state.regs, [(a(0), n), (r(0), zero), (r(1), zero)]);
    // `dce` takes nothing here, and the state is still the one of the loop.
    assert_eq!(dce::run(&mut g), 0);
    good(&g);

    // Another start of the sum, a register that is not there, and a loop with no entry state.
    let broken = |change: &dyn Fn(&mut Graph, &mut FrameState)| rules(&hoisted(change));
    assert_eq!(broken(&|_, s| s.regs[1].1 = s.regs[0].1), [Rule::Hoist]);
    assert_eq!(broken(&|_, s| s.regs.truncate(2)), [Rule::Hoist]);
    assert_eq!(broken(&|g, _| g.blocks[1].entry = None), [Rule::Hoist]);
}

/// The entry state of a loop is about the loop, and it keeps no phi alive.
#[test]
fn the_entry_state_of_a_loop() {
    let entry = |change: &dyn Fn(&mut Graph)| {
        let mut g = sum_loop();
        change(&mut g);
        rules(&g)
    };
    // A block that is no header, a state of another place, a value made in the loop, no state.
    let f = sum_loop().blocks[1].entry;
    assert_eq!(entry(&|g| g.blocks[2].entry = f), [Rule::State]);
    assert_eq!(
        entry(&|g| g.blocks[1].entry = Some(FrameId(1))),
        [Rule::State]
    );
    let late = |g: &mut Graph| {
        let mut state = g.frame(FrameId(0)).clone();
        state.regs[1].1 = g.guards()[1];
        g.blocks[1].entry = Some(g.add_frame(state));
    };
    assert_eq!(entry(&late), [Rule::State]);
    assert_eq!(
        entry(&|g| g.blocks[1].entry = Some(FrameId(99))),
        [Rule::State]
    );

    // `for (;;) {}` with a phi that only the entry state names.
    let mut m = Make::new(1, 1);
    let p = m.op(Op::Param(a(0)), &[]);
    let header = m.g.add_block(4);
    m.jump(header);
    (m.b, m.bc) = (header, 4);
    let phi = m.phi(Repr::Tagged, &[p]);
    let f = m.state(None, &[(a(0), p), (r(0), phi)]);
    m.g.blocks[header.index()].entry = Some(f);
    let f = m.state(None, &[(a(0), p)]);
    m.safe(Op::Poll { slot: 0 }, &[], f);
    m.jump(header);
    m.g.set_ins(phi, &[p, phi]);
    m.g.settle();
    good(&m.g);
    assert_eq!(dce::run(&mut m.g), 1);
    good(&m.g);
    let left = m.g.frame(m.g.block(header).entry.unwrap());
    assert_eq!(left.regs, [(a(0), p)]);
}

#[test]
fn the_shape_of_the_control_flow() {
    // A critical edge: the branch of the header goes to a block with two predecessors.
    let mut m = Make::new(1, 0);
    let p = m.op(Op::Param(a(0)), &[]);
    let c = m.op(Op::IsTrue, &[p]);
    let (then, end) = (m.g.add_block(4), m.g.add_block(8));
    m.branch(c, then, end);
    m.b = then;
    m.jump(end);
    m.b = end;
    m.op(Op::Return, &[p]);
    assert_eq!(rules(&m.g), [Rule::Shape]);
    // A block with no terminator, an edge that one end does not know, and a block with no path.
    let mut m = Make::new(0, 0);
    m.op(Op::Const(V.null), &[]);
    assert_eq!(rules(&m.g), [Rule::Shape]);
    let mut g = sum_loop();
    g.blocks[1].preds.pop();
    assert!(rules(&g).contains(&Rule::Shape));
    let mut g = sum_loop();
    let b = g.add_block(30);
    let u = g.push(b, 30, Op::Const(V.null), &[]);
    g.push(b, 30, Op::Return, &[u]);
    assert_eq!(rules(&g), [Rule::Shape]);
    // A loop whose header is entered from a branch has no pre-header.
    let mut m = Make::new(1, 0);
    let p = m.op(Op::Param(a(0)), &[]);
    let c = m.op(Op::IsTrue, &[p]);
    let (out, header) = (m.g.add_block(2), m.g.add_block(4));
    m.branch(c, out, header);
    (m.b, m.bc) = (out, 2);
    m.op(Op::Return, &[p]);
    (m.b, m.bc) = (header, 4);
    m.jump(header);
    assert_eq!(rules(&m.g), [Rule::Shape]);
}

#[test]
fn forms_states_and_slot_loads() {
    // An int32 add of a Value.
    let mut g = sum_loop();
    let p = g.block(BlockId(0)).nodes[0];
    let add = g.guards()[1];
    g.node_mut(add).ins[0] = p;
    assert_eq!(rules(&g), [Rule::Form]);
    // A guard with no state, and a state on a node that does not use it.
    let mut g = sum_loop();
    g.node_mut(add).frame = None;
    assert_eq!(rules(&g), [Rule::State]);
    let mut g = sum_loop();
    g.node_mut(p).frame = Some(FrameId(0));
    assert!(rules(&g).contains(&Rule::State));
    // A register that the function does not have.
    let mut g = sum_loop();
    g.frames[0].regs.push((r(9), p));
    assert_eq!(rules(&g), [Rule::State]);
    // The slot of a register that the step did not write, and one below another safepoint.
    let slots = |load: u32, call: bool| {
        let mut m = Make::new(0, 2);
        let f = m.state(None, &[]);
        let writes = RegRange::one(r(1));
        m.safe(
            Op::Step {
                entry: StepEntry::Step1,
                writes,
            },
            &[],
            f,
        );
        if call {
            m.at(2);
            let f = m.state(None, &[]);
            m.safe(Op::CallAny, &[], f);
        }
        let v = m.op(Op::SlotLoad(r(load)), &[]);
        m.op(Op::Return, &[v]);
        m.g
    };
    good(&slots(1, false));
    assert_eq!(rules(&slots(0, false)), [Rule::Slot]);
    assert_eq!(rules(&slots(1, true)), [Rule::Slot]);
    // The accumulator that a step takes is the one of its state.
    let mut m = Make::new(1, 0);
    let p = m.op(Op::Param(a(0)), &[]);
    let u = m.op(Op::Const(V.null), &[]);
    let f = m.state(Some(p), &[]);
    let entry = StepEntry::Step1;
    let writes = RegRange::NONE;
    let v = m.safe(Op::Step { entry, writes }, &[u], f);
    m.op(Op::Return, &[v]);
    assert_eq!(rules(&m.g), [Rule::State]);
}

/// A broken graph is an error, never a panic: each id one past its table.
#[test]
fn bad_ids_are_errors() {
    let far = NodeId(10_000);
    let mut g = sum_loop();
    let add = g.guards()[1];
    g.node_mut(add).ins[0] = far;
    assert_eq!(rules(&g), [Rule::Dominance]);
    let mut g = sum_loop();
    g.node_mut(add).frame = Some(FrameId(99));
    assert_eq!(rules(&g), [Rule::State]);
    let mut g = sum_loop();
    g.blocks[0].succs[0] = BlockId(99);
    assert!(rules(&g).contains(&Rule::Shape));
    let mut g = sum_loop();
    g.blocks[0].nodes.push(far);
    assert!(rules(&g).contains(&Rule::Shape));
    let g = Graph::new(0, 0, 0, V);
    assert_eq!(rules(&g), [Rule::Shape]);
}

#[test]
fn loops_and_liveness() {
    let g = sum_loop();
    let a = Analysis::new(&g);
    let l = a.loop_at(BlockId(1)).expect("a loop");
    assert_eq!(l.preheader, Some(BlockId(0)));
    assert_eq!(l.back_edges, [BlockId(2)]);
    assert_eq!(l.blocks, [BlockId(1), BlockId(2)]);
    assert_eq!(
        g.block_ids().map(|b| a.depth(b)).collect::<Vec<_>>(),
        [0, 1, 1, 0]
    );
    let live = Liveness::new(&g);
    let phis = &g.block(BlockId(1)).nodes[..2];
    // The sum is live out of the loop; the counter is not.
    assert!(live.live_in[3].contains(phis[0].index()));
    assert!(!live.live_in[3].contains(phis[1].index()));
    // The two next values are live out of the body, and not into the header.
    let next: Vec<usize> = phis.iter().map(|&p| g.node(p).ins[1].index()).collect();
    assert!(next.iter().all(|&v| live.live_out[2].contains(v)));
    assert!(next.iter().all(|&v| !live.live_in[1].contains(v)));
}

/// The JS value of a node goes through checks, boxes and `IsTrue` of a boolean.
#[test]
fn the_js_value_of_a_node() {
    let mut m = Make::new(1, 0);
    let p = m.op(Op::Param(a(0)), &[]);
    let f = m.state(None, &[(a(0), p)]);
    let i = m.guard(Op::CheckInt32, &[p], f);
    let d = m.op(Op::Int32ToFloat64, &[i]);
    let x = m.op(Op::BoxFloat64, &[d]);
    assert_eq!(m.g.js(x), JsValue::Node(p));
    let less = m.op(Op::CompareInt32(Cond::Lt), &[i, i]);
    let boxed = m.op(Op::BoxBool, &[less]);
    let again = m.op(Op::IsTrue, &[boxed]);
    assert_eq!(m.g.js(again), JsValue::Node(less));
    let no = m.op(Op::Const(V.false_), &[]);
    let no = m.op(Op::IsTrue, &[no]);
    assert_eq!(m.g.const_value(no), Some(V.false_));
    // The parameter may be no boolean: then the answer is another value. So is `!`.
    let test = m.op(Op::IsTrue, &[p]);
    assert_eq!(m.g.js(test), JsValue::Node(test));
    let not = m.op(Op::BoolNot, &[less]);
    assert_eq!(m.g.js(not), JsValue::Node(not));
}

/// The form of a phi whose input is a check that always leaves: the check is an int32, its constant is
/// `null`. So the phi stays an int32.
#[test]
fn a_check_that_always_leaves_keeps_its_form() {
    let mut m = Make::new(1, 1);
    let p = m.op(Op::Param(a(0)), &[]);
    let (null, one) = (m.op(Op::Const(V.null), &[]), m.op(Op::ConstInt32(1), &[]));
    let f = m.state(None, &[(a(0), p)]);
    let i = m.guard(Op::CheckInt32, &[p], f);
    let test = m.op(Op::CompareInt32(Cond::Lt), &[i, one]);
    let (first, second) = (m.b, m.g.add_block(4));
    let (yes, no) = (m.g.add_block(6), m.g.add_block(8));
    let end = m.g.add_block(10);
    (m.b, m.bc) = (first, 0);
    m.jump(second);
    (m.b, m.bc) = (second, 4);
    m.branch(test, yes, no);
    (m.b, m.bc) = (yes, 6);
    let f = m.state(None, &[(a(0), p)]);
    let leaves = m.guard(Op::CheckInt32, &[null], f);
    m.jump(end);
    (m.b, m.bc) = (no, 8);
    m.jump(end);
    (m.b, m.bc) = (end, 10);
    let phi = m.phi(Repr::Int32, &[leaves, i]);
    let v = m.op(Op::BoxInt32, &[phi]);
    m.op(Op::Return, &[v]);
    m.g.settle();
    good(&m.g);
    let run = ep9_opt::pass::repr::run(&mut m.g);
    assert_eq!(run, Ok(()), "{}", m.g);
    good(&m.g);
    assert_eq!(m.g.node(phi).repr, Repr::Int32);
}

#[test]
fn settle_gives_the_types_of_a_loop() {
    let mut g = sum_loop();
    let phis = [g.block(BlockId(1)).nodes[0], g.block(BlockId(1)).nodes[1]];
    for p in phis {
        assert_eq!(g.node(p).ty, Ty::INT32);
        assert_eq!(g.node(p).trust, Trust::Predicted(FactSource::Runtime));
    }
    // With a parameter as the start the sum is any Value.
    let p = g.block(BlockId(0)).nodes[0];
    let s2 = g.node(phis[0]).ins[1];
    g.set_ins(phis[0], &[p, s2]);
    g.settle();
    assert_eq!(g.node(phis[0]).ty, Ty::ANY);
    assert_eq!(g.node(phis[0]).trust, Trust::Unknown);
    assert_eq!(g.node(phis[1]).ty, Ty::INT32);
}

#[test]
fn dce_keeps_guards_and_takes_boxes_of_states() {
    let mut m = Make::new(1, 1);
    let p = m.op(Op::Param(a(0)), &[]);
    let f = m.state(None, &[(a(0), p)]);
    let x = m.guard(Op::CheckInt32, &[p], f);
    let boxed = m.op(Op::BoxInt32, &[x]);
    m.op(Op::ConstInt32(4), &[]);
    m.at(2);
    let f = m.state(None, &[(a(0), p), (r(0), boxed)]);
    let unused = m.guard(Op::Int32(Int32Op::Add), &[x, x], f);
    m.op(Op::Return, &[p]);
    assert_eq!(dce::run(&mut m.g), 2);
    good(&m.g);
    assert!(m.g.node(unused).live);
    assert_eq!(m.g.frame_of(unused).unwrap().get(r(0)), Some(x));
    assert_eq!(dce::run(&mut m.g), 0);
}

#[test]
fn worth_weighs_loops() {
    let g = sum_loop();
    let s = ep9_opt::product::Stats::of(&g, 1, 22);
    assert_eq!((s.blocks, s.nodes, s.guards, s.loops), (4, 15, 3, 1));
    assert_eq!((s.steps, s.calls, s.leaves, s.bytecode), (0, 0, 0, 22));
    let w = worth::weigh(&g, &Analysis::new(&g));
    // Two adds, a check and a compare in a loop.
    assert_eq!((w.typed, w.generic, w.leaves_in_loop), (40, 0, false));
    assert!(worth::worth(&g, &Analysis::new(&g)));
    // One step in the loop weighs more than the four.
    let mut g = sum_loop();
    let frame = g.node(g.guards()[1]).frame.unwrap();
    let step = g.push_safepoint(
        BlockId(2),
        8,
        Op::Step {
            entry: StepEntry::Number,
            writes: RegRange::NONE,
        },
        &[],
        frame,
    );
    g.place_at_end(step, BlockId(2));
    assert!(!worth::worth(&g, &Analysis::new(&g)));
    // No loop, no code.
    let mut m = Make::new(1, 0);
    let p = m.op(Op::Param(a(0)), &[]);
    m.op(Op::Return, &[p]);
    assert!(!worth::worth(&m.g, &Analysis::new(&m.g)));
}

/// The plan of the loop: a parameter is in its slot from the start, a local is `undefined`, and a poll
/// makes the slots unknown.
#[test]
fn what_a_safepoint_writes() {
    let g = sum_loop();
    let plan = SyncPlan::new(&g);
    let regs = |n: NodeId| plan.unsynced(n).iter().map(|x| x.0).collect::<Vec<_>>();
    for guard in g.guards() {
        assert_eq!(regs(guard), [r(0), r(1)], "the locals, never the parameter");
    }
    let homes = plan.homes(BlockId(1));
    let n = g.block(BlockId(0)).nodes[0];
    assert_eq!(homes.get(a(0)), Some(JsValue::Node(n)));
    assert_eq!(homes.of(JsValue::Node(n)), Some(a(0)));
    assert_eq!(homes.get(r(0)), None);

    // Two steps: the second one writes only what is new, and what a step wrote is in its slot.
    let mut m = Make::new(1, 3);
    let p = m.op(Op::Param(a(0)), &[]);
    let f = m.state(None, &[(a(0), p)]);
    let x = m.guard(Op::CheckInt32, &[p], f);
    let u = m.op(Op::Const(V.undefined), &[]);
    let step = |writes| Op::Step {
        entry: StepEntry::Step1,
        writes,
    };
    m.at(4);
    let f = m.state(None, &[(a(0), x), (r(0), x), (r(1), u)]);
    let s1 = m.safe(step(RegRange::one(r(2))), &[], f);
    let new = m.op(Op::SlotLoad(r(2)), &[]);
    m.at(8);
    let f = m.state(None, &[(a(0), p), (r(0), x), (r(1), x), (r(2), new)]);
    let s2 = m.safe(step(RegRange::one(r(0))), &[], f);
    m.at(12);
    let f = m.state(None, &[(r(0), x)]);
    let s3 = m.safe(step(RegRange::NONE), &[], f);
    m.op(Op::Return, &[p]);
    good(&m.g);
    let plan = SyncPlan::new(&m.g);
    assert_eq!(plan.unsynced(s1), [(r(0), x)]);
    assert_eq!(plan.unsynced(s2), [(r(1), x)]);
    assert_eq!(plan.unsynced(s3), [(r(0), x)]);
}

/// A slot at a merge: the phi of the block is in it if each edge left its input there.
#[test]
fn a_phi_can_be_in_its_slot() {
    let mut m = Make::new(1, 1);
    let p = m.op(Op::Param(a(0)), &[]);
    let c = m.op(Op::IsTrue, &[p]);
    let (yes, no, end) = (m.g.add_block(4), m.g.add_block(8), m.g.add_block(12));
    m.branch(c, yes, no);
    let mut ins = Vec::new();
    for (b, bc, v) in [(yes, 4, 1), (no, 8, 2)] {
        (m.b, m.bc) = (b, bc);
        let k = m.op(Op::ConstInt32(v), &[]);
        let f = m.state(None, &[(r(0), k)]);
        m.safe(Op::CallAny, &[], f);
        ins.push(k);
        m.jump(end);
    }
    (m.b, m.bc) = (end, 12);
    let phi = m.phi(Repr::Int32, &ins);
    let f = m.state(None, &[(r(0), phi)]);
    let call = m.safe(Op::CallAny, &[], f);
    let v = m.op(Op::BoxInt32, &[phi]);
    m.op(Op::Return, &[v]);
    m.g.settle();
    good(&m.g);
    let plan = SyncPlan::new(&m.g);
    assert_eq!(plan.unsynced(call), []);
    assert_eq!(plan.homes(end).get(r(0)), Some(JsValue::Node(phi)));
}

#[test]
fn shapes_and_cells_in_the_text() {
    let mut m = Make::new(1, 0);
    let p = m.op(Op::Param(a(0)), &[]);
    let f = m.state(None, &[(a(0), p)]);
    let cell = m.g.add_cell(6);
    assert_eq!(m.g.add_cell(6), cell);
    let desc = std::sync::Arc::new(ShapeDesc {
        proto: ep9_facts::ProtoRef::Unknown,
        kind: ObjectKind::Ordinary,
        elements: None,
        flags: ShapeFlags::EMPTY,
        capacity: 4,
        keys: Vec::new(),
        fields: Vec::new(),
    });
    let shapes = m.g.add_shapes([ShapeFact {
        desc,
        live_id: None,
    }]);
    let handler = V.int32(1 | 24 << 3);
    let o = m.guard(
        Op::CheckShape {
            cell,
            shapes,
            handler,
        },
        &[p],
        f,
    );
    let v = m.op(Op::LoadField { offset: 24 }, &[o]);
    m.op(Op::Return, &[v]);
    good(&m.g);
    golden("field.txt", &m.g.to_string());
    // A handler that is a cell is a cell in the graph.
    if let Op::CheckShape { handler, .. } = &mut m.g.node_mut(o).op {
        *handler = 0x1000;
    }
    assert_eq!(rules(&m.g), [Rule::CellConst]);
}
