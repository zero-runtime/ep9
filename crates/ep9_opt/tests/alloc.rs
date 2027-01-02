//! The contract of the allocator, with the simplest allocation (`common/naive.rs`): the check passes
//! it, and finds each kind of wrong allocation. And the live ranges.

mod common;

use common::*;
use ep9_masm::Arch;
use ep9_opt::ir::*;
use ep9_opt::mach::{Fp, Gp, Machine, Out, machine};
use ep9_opt::pass::{Passed, prepare};
use ep9_opt::regalloc::intervals::{Range, intervals};
use ep9_opt::regalloc::verify::{Wrong, verify};
use ep9_opt::regalloc::{Allocation, Loc, Move, NodeAlloc, allocate};

const ARCHS: [Arch; 2] = [Arch::A64, Arch::X64];

/// Every form, a division, a step, a call and a store in one loop.
fn mixed() -> Graph {
    use ep9_facts::{ElementsKind, ElementsKindSet};
    let mut m = Make::new(2, 3);
    let p = m.op(Op::Param(a(0)), &[]);
    let q = m.op(Op::Param(a(1)), &[]);
    let f = m.state(None, &[(a(0), p), (a(1), q)]);
    let kinds = ElementsKindSet::of(ElementsKind::PackedDouble);
    let writable = true;
    let arr = m.guard(Op::CheckArray { kinds, writable }, &[p], f);
    let n = m.guard(Op::CheckInt32, &[q], f);
    let d0 = m.op(Op::ConstFloat64(0.5f64.to_bits()), &[]);
    let (header, body, exit) = (m.g.add_block(4), m.g.add_block(8), m.g.add_block(40));
    m.jump(header);
    (m.b, m.bc) = (header, 4);
    let i = m.phi(Repr::Int32, &[]);
    let x = m.phi(Repr::Float64, &[]);
    let zero = m.op(Op::ConstInt32(0), &[]);
    let c = m.op(Op::CompareInt32(Cond::Gt), &[i, zero]);
    m.branch(c, body, exit);
    (m.b, m.bc) = (body, 8);
    let regs = [(a(0), p), (r(0), i), (r(1), x)];
    let f = m.state(None, &regs);
    let stores = Stores::Doubles;
    let e = m.guard(
        Op::LoadElement {
            stores,
            inside: false,
            kinds: ElementsKindSet::EMPTY,
        },
        &[arr, i],
        f,
    );
    m.g.node_mut(e).repr = Repr::Float64;
    let x2 = m.op(Op::Float64(FloatOp::Mul), &[x, e]);
    m.at(12);
    let f = m.state(None, &[(a(0), p), (r(0), i), (r(1), x2)]);
    m.guard(
        Op::StoreElement {
            stores,
            inside: false,
            kinds: ElementsKindSet::EMPTY,
        },
        &[arr, i, x2],
        f,
    );
    m.at(16);
    let f = m.state(None, &[(a(0), p), (r(0), i), (r(1), x2)]);
    let h = m.guard(Op::Int32(Int32Op::Div), &[i, i], f);
    let h = m.guard(Op::Int32(Int32Op::Mod), &[h, i], f);
    let h = m.op(Op::Int32(Int32Op::Shl), &[i, h]);
    let boxed = m.op(Op::BoxInt32, &[h]);
    m.at(20);
    let f = m.state(Some(boxed), &[(a(0), p), (r(0), i), (r(1), x2)]);
    let step = Op::Step {
        entry: StepEntry::Step1,
        writes: RegRange::one(r(2)),
    };
    let s = m.safe(step, &[boxed], f);
    let l = m.op(Op::SlotLoad(r(2)), &[]);
    let same = m.op(Op::RefEqual, &[s, l]);
    let same = m.op(Op::BoxBool, &[same]);
    m.at(24);
    let f = m.state(None, &[(a(0), arr), (r(0), i), (r(1), x2), (r(2), same)]);
    m.safe(Op::CallAny, &[], f);
    m.at(28);
    let one = m.op(Op::ConstInt32(1), &[]);
    let f = m.state(None, &[(a(0), arr), (r(0), i), (r(1), x2)]);
    let i2 = m.guard(Op::Int32(Int32Op::Sub), &[i, one], f);
    m.at(32);
    let f = m.state(None, &[(a(0), arr), (r(0), i2), (r(1), x2)]);
    m.safe(Op::Poll { slot: 1 }, &[], f);
    m.jump(header);
    (m.b, m.bc) = (exit, 40);
    let v = m.op(Op::BoxFloat64, &[x]);
    m.op(Op::Return, &[v]);
    m.g.set_ins(i, &[n, i2]);
    m.g.set_ins(x, &[d0, x2]);
    m.g.settle();
    m.g
}

#[track_caller]
fn passed(g: &Graph) -> Passed {
    if let Err(e) = ep9_opt::ir::verify::verify(g) {
        panic!("{e}\n{g}");
    }
    prepare(g).expect("a good graph")
}

#[test]
fn the_simplest_allocation_is_good() {
    for g in [sum_loop(), mixed()] {
        let p = passed(&g);
        for arch in ARCHS {
            let m = machine(arch);
            let alloc = naive::allocate(&g, m);
            assert_eq!(verify(&g, &p, m, &alloc), Ok(()), "{arch:?}\n{g}");
        }
    }
}

/// An allocation as text, for a message.
fn text(g: &Graph, alloc: &Allocation) -> String {
    let moves = |list: &[Move]| {
        let list = list.iter();
        list.map(|m| format!("{}: {:?} -> {:?}", m.value, m.from, m.to))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut out = String::new();
    for b in g.block_ids() {
        out += &format!("{b}: {}\n", moves(&alloc.at_start[b.index()]));
        for &n in &g.block(b).nodes {
            let a = &alloc.nodes[n.index()];
            out += &format!("  {n} [{}] {:?} {:?}", moves(&a.before), a.ins, a.state);
            out += &format!(" {:?} {:?} -> {:?}", a.gp_temps, a.fp_temps, a.out);
            out += &format!(" saves [{}]\n", moves(&a.saves));
        }
        out += &format!("  end: {}\n", moves(&alloc.at_end[b.index()]));
    }
    out
}

/// The scan, on the graphs made by hand and on random ones. The check knows nothing of the scan.
#[test]
fn the_scan_is_good() {
    let check = |g: &Graph, name: &str| {
        let p = passed(g);
        for arch in ARCHS {
            let m = machine(arch);
            let alloc = match allocate(g, &p, m) {
                Ok(alloc) => alloc,
                Err(e) => panic!("{name} {arch:?}: {e:?}\n{g}"),
            };
            if let Err(e) = verify(g, &p, m, &alloc) {
                panic!("{name} {arch:?}: {e:?}\n{g}\n{}", text(g, &alloc));
            }
            assert_eq!(
                allocate(g, &p, m),
                Ok(alloc),
                "the same graph, the same places"
            );
        }
    };
    check(&sum_loop(), "sum");
    check(&mixed(), "mixed");
    for seed in random::seeds() {
        let native = seed % 3 == 0;
        let size = [8, 30, 120][seed as usize % 3];
        let plan = random::graph(seed, random::Features { native, size });
        check(&plan.g, &format!("seed {seed}"));
    }
}

/// A change of a good allocation, and the error that it must give.
#[track_caller]
fn broken(change: impl Fn(&Graph, &mut Allocation, &'static Machine)) -> Vec<Wrong> {
    let g = mixed();
    let p = passed(&g);
    let mut errors = Vec::new();
    for arch in ARCHS {
        let m = machine(arch);
        let mut alloc = naive::allocate(&g, m);
        change(&g, &mut alloc, m);
        errors.push(verify(&g, &p, m, &alloc).expect_err("a wrong allocation"));
    }
    errors
}

fn find(g: &Graph, f: impl Fn(&Op) -> bool) -> NodeId {
    g.order().find(|&n| f(&g.node(n).op)).expect("the node")
}

#[test]
fn a_wrong_allocation_is_found() {
    let is_value = |w: &Wrong| matches!(w, Wrong::Value { .. });
    let is_class = |w: &Wrong| matches!(w, Wrong::Class(..));
    let is_clash = |w: &Wrong| matches!(w, Wrong::Clash(..));
    let is_shape = |w: &Wrong| matches!(w, Wrong::Shape(_));
    let float = |g: &Graph| find(g, |o| matches!(o, Op::Float64(_)));
    let load = |g: &Graph| find(g, |o| matches!(o, Op::LoadElement { .. }));
    let check = |g: &Graph| find(g, |o| *o == Op::CheckInt32);

    // An input that no move brought: the phi, from its slot.
    let w = broken(|g, a, _| {
        let n = float(g);
        let phi = g.node(n).ins[0];
        a.nodes[n.index()].before.retain(|m| m.value != phi);
    });
    assert!(w.iter().all(is_value), "{w:?}");
    // A register that a call took: the input of the subtraction, not loaded again.
    let w = broken(|g, a, _| {
        let sub = find(g, |o| *o == Op::Int32(Int32Op::Sub));
        a.nodes[sub.index()].before.clear();
    });
    assert!(w.iter().all(is_value), "{w:?}");
    // The phi moves of the back edge.
    let w = broken(|_, a, _| a.at_end[2].clear());
    assert!(w.iter().all(is_value), "{w:?}");
    // A state that names the slot of another value.
    let w = broken(|g, a, _| a.nodes[load(g).index()].state[1] = Loc::Spill(0));
    assert!(w.iter().all(is_value), "{w:?}");
    // A home that the slot does not have: `r1` before the first sync.
    let w = broken(|g, a, _| a.nodes[load(g).index()].state[2] = Loc::Home(r(1)));
    assert!(w.iter().all(is_value), "{w:?}");
    // A constant that is none.
    let w = broken(|g, a, _| a.nodes[load(g).index()].state[1] = Loc::Const);
    assert!(w.iter().all(is_value), "{w:?}");

    // A double in a general register, a register that is not ours, a result in the wrong place.
    let w = broken(|g, a, _| a.nodes[float(g).index()].out = Some(Loc::Gp(Gp(1))));
    assert!(w.iter().all(is_class), "{w:?}");
    let w = broken(|g, a, _| a.nodes[check(g).index()].out = Some(Loc::Gp(Gp(12 + 16))));
    assert!(w.iter().all(is_class), "{w:?}");
    let w = broken(|g, a, _| {
        let step = find(g, |o| matches!(o, Op::Step { .. }));
        a.nodes[step.index()].out = Some(Loc::Gp(Gp(2)));
    });
    assert!(w.iter().all(is_class), "{w:?}");

    // The result of a guard in a register of its state. For a check that gives its input as it is that is
    // right, and only the next reader does not find the result.
    let in_state = |a: &mut Allocation, m: &Machine, n: NodeId| {
        let n = &mut a.nodes[n.index()];
        let reg = n.ins[0];
        n.state[1] = reg;
        n.out = Some(reg);
        assert!(matches!(reg, Loc::Gp(r) if m.gp.contains(&r)));
    };
    let w = broken(|g, a, m| {
        let sub = find(g, |o| *o == Op::Int32(Int32Op::Sub));
        in_state(a, m, sub);
    });
    assert!(w.iter().all(is_clash), "{w:?}");
    let w = broken(|g, a, m| in_state(a, m, check(g)));
    assert!(w.iter().all(is_value), "{w:?}");
    // A temp that is an input, and two moves to one place.
    let w = broken(|g, a, _| {
        let n = &mut a.nodes[load(g).index()];
        let Loc::Gp(input) = n.ins[0] else { panic!() };
        n.gp_temps[0] = input;
    });
    assert!(w.iter().all(is_clash), "{w:?}");
    let w = broken(|g, a, _| {
        let n = &mut a.nodes[float(g).index()];
        let last = *n.before.last().unwrap();
        n.before.push(last);
    });
    assert!(w.iter().all(is_clash), "{w:?}");

    // A slot past the end, a move to a home, moves at the wrong end of an edge, a missing temp.
    let w = broken(|_, a, _| a.spills = 1);
    assert!(w.iter().all(|w| is_shape(w) || is_class(w)), "{w:?}");
    let w = broken(|g, a, _| {
        let n = &mut a.nodes[float(g).index()];
        n.before[0].to = Loc::Home(r(0));
    });
    assert!(w.iter().all(is_shape), "{w:?}");
    let w = broken(|_, a, _| a.at_end[1] = a.at_end[0].clone());
    assert!(w.iter().all(is_shape), "{w:?}");
    let w = broken(|g, a, _| a.nodes[load(g).index()].gp_temps.clear());
    assert!(w.iter().all(is_shape), "{w:?}");
    let w = broken(|_, a, _| a.nodes.truncate(3));
    assert!(w.iter().all(is_shape), "{w:?}");
}

/// The cold block of a poll: a value that stays in its register must be in `saves`.
#[test]
fn a_poll_keeps_what_it_saves() {
    let mut m = Make::new(1, 0);
    let p = m.op(Op::Param(a(0)), &[]);
    let f = m.state(None, &[(a(0), p)]);
    let x = m.guard(Op::CheckInt32, &[p], f);
    m.safe(Op::Poll { slot: 0 }, &[], f);
    let v = m.op(Op::BoxInt32, &[x]);
    m.op(Op::Return, &[v]);
    let g = m.g;
    let passed = passed(&g);
    let machine = machine(Arch::A64);
    let (acc, one, two) = (Loc::Gp(Gp(0)), Loc::Gp(Gp(1)), Loc::Gp(Gp(2)));
    let node = |ins: &[Loc], state: &[Loc], out: Option<Loc>| NodeAlloc {
        ins: ins.to_vec(),
        state: state.to_vec(),
        out,
        ..NodeAlloc::default()
    };
    let mut alloc = Allocation {
        nodes: vec![
            node(&[], &[], Some(one)),
            node(&[one], &[one], Some(two)),
            node(&[], &[Loc::Home(a(0))], None),
            node(&[two], &[], Some(acc)),
            node(&[acc], &[], None),
        ],
        at_start: vec![Vec::new()],
        at_end: vec![Vec::new()],
        entry_regs: vec![Vec::new()],
        spills: 1,
    };
    let gone = Wrong::Value {
        node: NodeId(3),
        value: x,
        loc: two,
    };
    assert_eq!(verify(&g, &passed, machine, &alloc), Err(gone));
    alloc.nodes[2].saves.push(Move {
        value: x,
        from: two,
        to: Loc::Spill(0),
    });
    assert_eq!(verify(&g, &passed, machine, &alloc), Ok(()));
    // The hot path did not write the slot.
    alloc.nodes[3].before.push(Move {
        value: x,
        from: Loc::Spill(0),
        to: two,
    });
    let unknown = Wrong::Value {
        node: NodeId(3),
        value: x,
        loc: Loc::Spill(0),
    };
    assert_eq!(verify(&g, &passed, machine, &alloc), Err(unknown));
}

/// The registers of the two machines: no scratch, no fixed and no callee-saved register, and each
/// need can be met.
#[test]
fn the_register_files() {
    for arch in ARCHS {
        let m = machine(arch);
        let (never, saved): (&[u8], &[u8]) = match arch {
            Arch::A64 => (
                &[16, 17, 18, 26, 27, 28, 29, 30, 31],
                &[8, 9, 10, 11, 12, 13, 14, 15],
            ),
            Arch::X64 => (&[3, 4, 5, 11, 12, 13, 14, 15], &[]),
        };
        assert!(m.gp.iter().all(|r| !never.contains(&r.0)));
        assert!(m.fp.iter().all(|r| !saved.contains(&r.0)));
        assert!(m.gp.contains(&m.acc));
        // The dump has 16 double words.
        assert!(m.fp.len() <= 16);
        assert_eq!(m.dump_word(m.fp[3]), Some(3));
        assert_eq!(m.dump_word(Fp(31)), None);
        for g in [sum_loop(), mixed()] {
            for n in g.order() {
                let needs = (m.needs)(&g.node(n).op);
                let fixed = needs.fixed.iter().map(|f| &f.1);
                let mut all: Vec<&Gp> = needs.clobbers.iter().chain(fixed).collect();
                if let Out::Fixed(r) = &needs.out {
                    all.push(r);
                }
                assert!(all.iter().all(|r| m.gp.contains(r)));
                let free = m.gp.iter().filter(|r| !all.contains(r)).count();
                let ins = g.node(n).ins.len();
                assert!(free >= usize::from(needs.gp_temps) + ins, "{arch:?} {n}");
            }
        }
    }
}

#[test]
fn live_ranges_of_a_loop() {
    let g = sum_loop();
    let p = passed(&g);
    let live = intervals(&g, &p.liveness);
    // Block 0: 3 nodes, block 1: 5, block 2: 5, block 3: 2.
    let number = |b: usize| (live.blocks[b].from, live.blocks[b].to);
    assert_eq!(
        [0, 1, 2, 3].map(number),
        [(0, 6), (6, 16), (16, 26), (26, 30)]
    );
    let of = |v: NodeId| {
        live.list
            .iter()
            .find(|i| i.value == v)
            .expect("an interval")
    };
    let [s, i] = g.block(BlockId(1)).nodes[..2] else {
        panic!()
    };
    // The parameter lives in the whole loop: the check at its top reads it again.
    let n = g.block(BlockId(0)).nodes[0];
    assert_eq!(of(n).ranges, [Range { from: 1, to: 26 }]);
    // The sum: from the start of the header, to the add and its exit, and from the exit block to the
    // box: there is a hole while the next sum lives.
    assert_eq!(
        of(s).ranges,
        [Range { from: 6, to: 18 }, Range { from: 26, to: 27 }]
    );
    let next = g.node(s).ins[1];
    assert_eq!(of(next).ranges, [Range { from: 17, to: 26 }]);
    assert_eq!(
        of(next).uses.last(),
        Some(&26),
        "the phi at the end of the body"
    );
    assert!(of(i).ranges[0].to < 26);
    // No interval for a constant, and they are sorted.
    assert!(live.list.iter().all(|i| !g.const_node(i.value)));
    assert!(
        live.list
            .windows(2)
            .all(|w| w[0].ranges[0].from <= w[1].ranges[0].from)
    );
    for i in &live.list {
        assert!(i.ranges.windows(2).all(|w| w[0].to < w[1].from), "{i:?}");
        assert!(i.ranges.iter().all(|r| r.from < r.to), "{i:?}");
    }
}
