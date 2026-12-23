//! The machine code, run on this CPU and compared with the meaning of the graph (`ir::eval`): the
//! result, each step of T0 with its registers, each exit with its state, and the cells after it.
//!
//! A function of form T returns through 2 native words of the frame, so form T runs only when the request
//! has their offset ([`native_feed`]).

#![cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]

mod common;
mod native;

use common::random::{Features, Operand, Plan, graph};
use common::reader::read;
use common::*;
use ep9_opt::ir::eval::{End, Options};
use ep9_opt::ir::*;
use ep9_opt::lower::lower;
use ep9_opt::mach::machine;
use ep9_opt::pass::{Passed, prepare};
use ep9_opt::regalloc::{Allocation, Loc, allocate};
use ep9_opt::request::*;
use ep9_opt::{CompileRequest, Product};
use native::world::{LAYOUT, World, canonical};
use native::{Code, HOST, Ran, run};

fn passed(g: &Graph) -> Passed {
    if let Err(e) = verify::verify(g) {
        panic!("{e}\n{g}");
    }
    prepare(g).expect("a good graph")
}

fn product(
    g: &Graph,
    p: &Passed,
    alloc: &Allocation,
    control: Control,
    tests: TestControls,
) -> Product {
    let facts = no_facts();
    let req = CompileRequest {
        arch: HOST,
        control,
        tests,
        ..by_hand(g, &facts, &LAYOUT)
    };
    match lower(&req, g, p, alloc) {
        Ok(product) => product,
        Err(e) => panic!("{e:?}\n{g}"),
    }
}

/// The forms that can run.
fn forms() -> &'static [Control] {
    if native_feed() {
        &[Control::Nested, Control::Threaded]
    } else {
        eprintln!("skip: form T needs the offset of a native word");
        &[Control::Nested]
    }
}

/// How often each end came, so that a test can say that it saw all of them.
#[derive(Default, Debug)]
struct Seen {
    returns: u32,
    exits: u32,
    leaves: u32,
    gone: u32,
    /// T0 added a field in another way.
    lost: u32,
    steps: u32,
    polls: u32,
}

/// Runs `g` in the world of `seed` twice and compares.
fn compare(
    name: &str,
    (plan, p): (&Plan, &Passed),
    code: &Code,
    w: &mut World<'_>,
    seed: u64,
    tests: TestControls,
    seen: &mut Seen,
) {
    let g = &plan.g;
    let args = w.reset(seed);
    let options = Options {
        fail_guard: tests.fail_guard,
        // Its poison goes to each slot that the state does not name, but the plan may still rely on one
        // (rule S3 of `pass::sync`). The poison of the code spares those.
        poison: false,
        sync: Some(&p.sync),
        limit: 100_000,
        lose_add: tests.lose_add,
    };
    let end = match eval::run(g, &args, w, options) {
        Ok(end) => end,
        Err(e) => {
            let what = format!("{name}, world {seed}, {tests:?}: eval: {e:?}");
            panic!("{what}\n{:?}\n{g}", w.events)
        }
    };
    let (events, cells) = (std::mem::take(&mut w.events), w.cells());
    w.reset(seed);
    let ran = run(code, w);
    let bad = |what: &str| -> ! {
        let file = std::env::temp_dir().join("ep9_opt_run.bin");
        let _ = std::fs::write(&file, code.bytes());
        panic!(
            "{name}, {:?}, world {seed}, {tests:?}: {what}\neval {end:?}\n     {events:?}\ncode {ran:?} {:?} {:?}\n     {:?}\ntext in {}\n{g}",
            w.control,
            w.exit,
            w.left,
            w.events,
            file.display()
        )
    };
    let same = |a: u64, b: u64| canonical(a) == canonical(b);
    match (&end, &ran, &w.exit, &w.left) {
        (End::Return(v), Ran::Return(r), None, None) => {
            if v != r {
                bad("another result");
            }
            seen.returns += 1;
        }
        (
            End::Exit {
                index,
                bc,
                regs,
                acc,
            },
            Ran::Left,
            Some((i, a)),
            Some((to, _, slots)),
        ) => {
            let regs = regs
                .iter()
                .all(|&(r, v)| slots.get(r).is_some_and(|s| same(s, v)));
            let acc = acc.map(canonical) == a.map(canonical);
            if i != index || *to != Some(*bc) || !regs || !acc {
                bad("another exit");
            }
            seen.exits += 1;
        }
        // T0 added a field and gave another shape than the graph counts on.
        (End::Leave { bc, frame, .. }, Ran::Left, Some((i, None)), Some((to, _, slots)))
            if *i as usize >= g.guards().len() =>
        {
            let same = |r| slots.get(r).map(canonical) == frame.get(r).map(canonical);
            let node = g
                .order()
                .find(|&n| matches!(g.node(n).op, Op::AddField { next, .. } if next == *bc));
            let state = node.and_then(|n| g.frame_of(n)).expect("the state");
            if *to != Some(*bc) || !state.regs.iter().all(|&(r, _)| same(r)) {
                bad("T0 goes on at another state");
            }
            seen.lost += 1;
        }
        (End::Leave { bc, acc, frame }, Ran::Left, None, Some((to, a, slots))) => {
            let node = g
                .order()
                .find(|&n| g.node(n).op == Op::LeaveT0 && g.node(n).bc == *bc);
            let regs = node.is_none_or(|n| {
                let state = g.frame_of(n).expect("a state");
                let same = |r| slots.get(r).map(canonical) == frame.get(r).map(canonical);
                state.regs.iter().all(|&(r, _)| same(r))
            });
            if *to != Some(*bc) || !same(acc.unwrap_or(V.undefined), *a) || !regs {
                bad("T0 goes on at another state");
            }
            seen.leaves += 1;
        }
        (End::Gone, Ran::Left, None, Some((None, _, _))) => seen.gone += 1,
        _ => bad("another end"),
    }
    if events != w.events {
        bad("other events");
    }
    let now = w.cells();
    if cells != now {
        let at = cells.iter().zip(&now).position(|(a, b)| a != b);
        let at = at.expect("the same size");
        bad(&format!(
            "word {at} of the cells: {:#x} {:#x}",
            cells[at], now[at]
        ));
    }
    for e in &events {
        match e {
            native::world::Event::Step(..) => seen.steps += 1,
            native::world::Event::Poll(_) => seen.polls += 1,
        }
    }
}

/// Compiles `plan` and runs it in the worlds `worlds`.
fn check(
    name: &str,
    plan: &Plan,
    alloc: &Allocation,
    control: Control,
    worlds: std::ops::Range<u64>,
    seen: &mut Seen,
) {
    let g = &plan.g;
    let p = passed(g);
    let guards = g.guards().len() as u64;
    let mut w = World::new(plan, control);
    for k in 0..3 {
        // As it is; with poison; with a guard that fails, and poison.
        let tests = TestControls {
            fail_guard: (k == 2 && guards > 0)
                .then(|| (random::mix(plan.g.nodes.len() as u64) % guards) as u32),
            poison: k > 0,
            ..TestControls::OFF
        };
        let product = product(g, &p, alloc, control, tests);
        let code = Code::with_cells(&product.desc, &w.live_cells());
        w.records = read(&product.deopt).expect("a good table");
        assert!(w.records.len() >= guards as usize);
        for seed in worlds.clone() {
            compare(name, (plan, &p), &code, &mut w, seed + 100 * k, tests, seen);
        }
    }
}

fn scan(g: &Graph) -> Allocation {
    allocate(g, &passed(g), machine(HOST)).expect("an allocation")
}

#[test]
fn random_graphs() {
    let forms = forms();
    let mut seen = [Seen::default(), Seen::default()];
    for seed in random::seeds() {
        let size = [4, 12, 40, 100][seed as usize % 4];
        let native = forms.len() > 1 && seed % 8 >= 4;
        let plan = graph(seed, Features { native, size });
        let first = 1000 * seed;
        for (&form, seen) in forms.iter().zip(&mut seen) {
            let name = format!("scan, seed {seed}");
            check(&name, &plan, &scan(&plan.g), form, first..first + 6, seen);
            if seed % 4 == 0 {
                let alloc = naive::allocate(&plan.g, machine(HOST));
                let name = format!("naive, seed {seed}");
                check(&name, &plan, &alloc, form, first..first + 3, seen);
            }
        }
    }
    for (_, seen) in forms.iter().zip(&seen) {
        eprintln!("{seen:?}");
        assert!(seen.returns > 100 && seen.exits > 100 && seen.leaves > 10 && seen.gone > 10);
        assert!(seen.steps > 100 && seen.polls > 100);
    }
}

/// Slots that are far from the frame pointer, on both sides of it: each form goes to its slot at a step,
/// and comes back from there after a call.
#[test]
fn far_slots() {
    let (last, near) = (r(900), r(650));
    let mut m = Make::new(100, 901);
    // The parameters are k / 2: a(98) is 49, a(99) is 49.5.
    let (p, q) = (m.op(Op::Param(a(98)), &[]), m.op(Op::Param(a(99)), &[]));
    let f = m.state(None, &[(a(98), p), (a(99), q)]);
    let i = m.guard(Op::CheckInt32, &[p], f);
    let d = m.guard(Op::CheckNumber, &[q], f);
    let b = m.op(Op::CompareInt32(Cond::Gt), &[i, i]);
    m.at(4);
    // The two parameters change places.
    let regs = [(a(98), q), (a(99), i), (r(600), d), (r(601), b), (last, p)];
    let f = m.state(None, &regs);
    let writes = RegRange::one(near);
    m.safe(
        Op::Step {
            entry: StepEntry::Step1,
            writes,
        },
        &[],
        f,
    );
    let w = m.op(Op::SlotLoad(near), &[]);
    m.at(8);
    let regs = [&regs[..], &[(near, w)]].concat();
    let f = m.state(None, &regs);
    m.safe(Op::CallAny, &[], f);
    m.at(12);
    let f = m.state(Some(d), &regs);
    let sum = m.guard(Op::Int32(Int32Op::Add), &[i, i], f);
    let sum = m.op(Op::Int32ToFloat64, &[sum]);
    let sum = m.op(Op::Float64(FloatOp::Add), &[sum, d]);
    let no = m.op(Op::BoolNot, &[b]);
    let no = m.op(Op::BoxBool, &[no]);
    let same = m.op(Op::RefEqual, &[no, w]);
    let (yes, other) = (m.g.add_block(16), m.g.add_block(20));
    m.branch(same, yes, other);
    m.b = yes;
    m.at(16).op(Op::Return, &[p]);
    m.b = other;
    let sum = m.at(20).op(Op::BoxFloat64, &[sum]);
    m.op(Op::Return, &[sum]);
    m.g.settle();
    let plan = Plan {
        g: m.g,
        stores: Default::default(),
    };
    let mut seen = Seen::default();
    for &form in forms() {
        check("far slots", &plan, &scan(&plan.g), form, 0..60, &mut seen);
        let alloc = naive::allocate(&plan.g, machine(HOST));
        check("far slots, naive", &plan, &alloc, form, 0..60, &mut seen);
    }
    assert!(seen.returns > 100 && seen.exits > 100, "{seen:?}");
}

/// `r0` dies at instruction 8 and has its old value again at 12: the plan writes no store there, and the
/// poison of 8 must know that. `r1` stays dead, so T0 finds the bad Value in it.
#[test]
fn a_dead_slot_comes_back() {
    let mut m = Make::new(1, 2);
    let p = m.op(Op::Param(a(0)), &[]);
    let two = m.op(Op::Const(V.int32(2)), &[]);
    let (entry, writes) = (StepEntry::Step1, RegRange::NONE);
    let both = [(a(0), p), (r(0), two), (r(1), two)];
    for (bc, regs) in [(4, &both[..]), (8, &both[..1]), (12, &both[..2])] {
        let f = m.at(bc).state(None, regs);
        m.safe(Op::Step { entry, writes }, &[], f);
    }
    m.at(16).op(Op::Return, &[p]);
    m.g.settle();
    let plan = Plan {
        g: m.g,
        stores: Default::default(),
    };
    let g = &plan.g;
    let p = passed(g);
    let last = g.order().filter(|&n| g.frame_of(n).is_some()).last();
    assert!(p.sync.unsynced(last.expect("the last step")).is_empty());
    let mut seen = Seen::default();
    for &form in forms() {
        check("dead slot", &plan, &scan(g), form, 0..20, &mut seen);
        let tests = TestControls {
            poison: true,
            ..TestControls::OFF
        };
        let code = Code::new(&product(g, &p, &scan(g), form, tests).desc);
        let mut w = World::new(&plan, form);
        let mut whole = 0;
        for seed in 0..20 {
            w.reset(seed);
            if matches!(run(&code, &mut w), Ran::Return(_)) {
                let slot = |r| w.arena.frame(LAYOUT.frame.slot(r));
                assert_eq!((slot(r(0)), slot(r(1))), (V.int32(2), eval::POISON));
                whole += 1;
            }
        }
        assert!(whole > 10, "{whole} runs to the end");
    }
    assert!(seen.returns > 40);
}

/// The accumulator of a store is in the slot of `r0` only, and the slow arm of the store writes another value
/// into that slot (rule W9 of `lower`).
#[test]
fn an_accumulator_in_an_old_slot() {
    let mut m = Make::new(random::PARAMS, 1);
    let p = [0, 1, 2, 3].map(|k| m.op(Op::Param(a(k)), &[]));
    let regs = |v| {
        let params = (0..).zip(p).map(|(k, p)| (a(k), p));
        params.chain([(r(0), v)]).collect::<Vec<_>>()
    };
    let old = m.op(Op::IsTrue, &[p[0]]);
    let f = m.state(None, &regs(old));
    m.safe(Op::CallAny, &[], f);
    m.at(4);
    let new = m.op(Op::ConstInt32(7), &[]);
    let f = m.state(Some(old), &regs(new));
    let ids = m.g.add_ids(&random::OBJECT_SHAPES);
    let o = m.guard(Op::CheckShapes(ids), &[p[3]], f);
    let op = Op::StoreField {
        at: FieldAt::Inside(24),
        barrier: true,
    };
    m.safe(op, &[o, p[2]], f);
    m.at(8).op(Op::Return, &[p[0]]);
    m.g.settle();
    let store = [Operand::Slot(a(3)), Operand::Value(0), Operand::Slot(a(2))];
    let plan = Plan {
        g: m.g,
        stores: [(4, store)].into(),
    };
    let alloc = scan(&plan.g);
    let last = plan.g.order().filter(|&n| plan.g.frame_of(n).is_some());
    let last = last.last().expect("the store");
    let place = alloc.nodes[last.index()].state.last();
    assert_eq!(
        place,
        Some(&Loc::Home(r(0))),
        "the place of the accumulator"
    );
    let mut seen = Seen::default();
    for &form in forms() {
        check("old slot", &plan, &alloc, form, 0..60, &mut seen);
    }
    // 1 step is the call, so more of them say that the slow arm ran.
    assert!(seen.steps > seen.returns + 20, "{seen:?}");
}

/// Each poll sees the state of its loop in the frame, as Values: the collector reads it there.
#[test]
fn the_slots_at_a_poll() {
    let mut m = Make::new(1, 5);
    let p = m.op(Op::Param(a(0)), &[]);
    let zero = m.op(Op::ConstInt32(0), &[]);
    let half = m.op(Op::ConstFloat64(0.5f64.to_bits()), &[]);
    let (header, body, exit) = (m.g.add_block(4), m.g.add_block(8), m.g.add_block(24));
    m.jump(header);

    (m.b, m.bc) = (header, 4);
    let i = m.phi(Repr::Int32, &[]);
    let d = m.phi(Repr::Float64, &[]);
    let ten = m.op(Op::ConstInt32(10), &[]);
    let less = m.op(Op::CompareInt32(Cond::Lt), &[i, ten]);
    m.branch(less, body, exit);

    (m.b, m.bc) = (body, 8);
    let one = m.op(Op::ConstInt32(1), &[]);
    let f = m.state(None, &[(a(0), p), (r(0), i), (r(1), d)]);
    let i2 = m.guard(Op::Int32(Int32Op::Add), &[i, one], f);
    let d2 = m.op(Op::Float64(FloatOp::Add), &[d, d]);
    let odd = m.op(Op::Int32(Int32Op::And), &[i2, one]);
    let odd = m.op(Op::CompareInt32(Cond::Eq), &[odd, one]);
    m.at(16);
    // The parameter also has a second slot, and r3 is a constant.
    let regs = [
        (a(0), p),
        (r(0), i2),
        (r(1), d2),
        (r(2), odd),
        (r(3), half),
        (r(4), p),
    ];
    let f = m.state(None, &regs);
    m.safe(Op::Poll { slot: 7 }, &[], f);
    m.jump(header);

    (m.b, m.bc) = (exit, 24);
    let v = m.op(Op::BoxFloat64, &[d]);
    m.op(Op::Return, &[v]);
    m.g.set_ins(i, &[zero, i2]);
    m.g.set_ins(d, &[half, d2]);
    m.g.settle();
    let plan = Plan {
        g: m.g,
        stores: Default::default(),
    };
    let g = &plan.g;
    let p = passed(g);
    for &form in forms() {
        for alloc in [scan(g), naive::allocate(g, machine(HOST))] {
            let product = product(g, &p, &alloc, form, TestControls::OFF);
            let code = Code::new(&product.desc);
            let mut w = World::new(&plan, form);
            for seed in 0..60 {
                let args = w.reset(seed);
                let ran = run(&code, &mut w);
                // With a budget of 3 the polls are at the ends of the rounds 3, 6 and 9, if none throws.
                for (k, (bc, slots)) in w.polls.iter().enumerate() {
                    let round = 3 * (k as i32 + 1);
                    let want = [
                        (a(0), args.params[0]),
                        (r(0), V.int32(round)),
                        (r(1), V.number(0.5 * f64::from(1 << round))),
                        (r(2), V.boolean(round % 2 == 1)),
                        (r(3), V.number(0.5)),
                        (r(4), args.params[0]),
                    ];
                    assert_eq!(*bc, 16);
                    for (r, v) in want {
                        assert_eq!(slots.get(r), Some(v), "{form:?}, poll {k}: {r}");
                    }
                }
                match ran {
                    Ran::Return(v) => assert_eq!((v, w.polls.len()), (V.number(512.0), 3)),
                    Ran::Left => assert!(matches!(w.left, Some((None, ..)))),
                }
            }
        }
    }
}

/// The native stack is full: the function does not start. Form N gives 0, form T goes to the handlers.
#[test]
fn the_full_native_stack() {
    let mut m = Make::new(4, 12);
    // A value in a native slot, so that there is a spill area.
    let p = m.op(Op::Param(a(1)), &[]);
    let f = m.state(None, &[(a(1), p)]);
    let d = m.guard(Op::CheckNumber, &[p], f);
    let d = m.op(Op::Float64(FloatOp::Add), &[d, d]);
    let f = m.at(4).state(None, &[]);
    let (entry, writes) = (StepEntry::Step1, RegRange::NONE);
    m.safe(Op::Step { entry, writes }, &[], f);
    let v = m.op(Op::BoxFloat64, &[d]);
    m.op(Op::Return, &[v]);
    m.g.settle();
    let plan = Plan {
        g: m.g,
        stores: Default::default(),
    };
    let p = passed(&plan.g);
    for &form in forms() {
        let product = product(&plan.g, &p, &scan(&plan.g), form, TestControls::OFF);
        assert!(product.spills > 0);
        let code = Code::new(&product.desc);
        let mut w = World::new(&plan, form);
        w.stack_limit = u64::MAX;
        w.reset(1);
        let ran = run(&code, &mut w);
        assert_eq!((w.overflows, w.events.len()), (1, 0));
        match form {
            Control::Nested => assert_eq!((ran, &w.left), (Ran::Return(0), &None)),
            Control::Threaded => assert!(matches!(w.left, Some((None, 0, _))), "{ran:?}"),
        }
    }
}
