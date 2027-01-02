//! The evaluator: JS numbers in, JS results out, for hand-made graphs in the form that `build` makes.
//! It shows that the ops mean what JS means, and that the sync plan writes enough.

mod common;

use common::*;
use ep9_facts::{ElementsKind, ElementsKindSet};
use ep9_opt::ir::eval::{Args, End, Options, run};
use ep9_opt::ir::eval::{ArrayInfo, Error, Host, NoHost, POISON, Slots, Stored, T0, same_js};
use ep9_opt::ir::verify::verify;
use ep9_opt::ir::*;
use ep9_opt::pass::sync::SyncPlan;
use ep9_opt::request::MathFn;

fn args(params: &[u64]) -> Args {
    Args {
        receiver: V.undefined,
        params: params.to_vec(),
    }
}

/// Runs `g` with the plan of its safepoints, with poison.
#[track_caller]
fn js(g: &Graph, params: &[u64], host: &mut dyn Host) -> End {
    if let Err(e) = verify(g) {
        panic!("{e}\n{g}");
    }
    let plan = SyncPlan::new(g);
    let options = Options {
        poison: true,
        sync: Some(&plan),
        ..Options::default()
    };
    run(g, &args(params), host, options).unwrap_or_else(|e| panic!("{e:?}\n{g}"))
}

#[test]
fn an_int32_loop() {
    let g = sum_loop();
    for n in [-3, 0, 1, 2, 10, 1000] {
        let want = (0..n).sum::<i32>();
        assert_eq!(
            js(&g, &[V.int32(n)], &mut NoHost),
            End::Return(V.int32(want))
        );
    }
    // The sum of 0 .. 65536 is the first one that is no int32: the add of the last round leaves, and
    // the state is the one before it.
    let sum = |n: i64| (n * (n - 1) / 2) as i32;
    assert_eq!(
        js(&g, &[V.int32(70_000)], &mut NoHost),
        End::Exit {
            index: 1,
            bc: 8,
            regs: vec![
                (a(0), V.int32(70_000)),
                (r(0), V.int32(sum(65_536))),
                (r(1), V.int32(65_536)),
            ],
            acc: None,
        }
    );
    // A limit that is no int32 Value leaves at once.
    let End::Exit {
        index, bc, regs, ..
    } = js(&g, &[V.number(2.5)], &mut NoHost)
    else {
        panic!("no exit");
    };
    assert_eq!((index, bc), (0, 4));
    assert_eq!(regs[0], (a(0), V.number(2.5)));
}

/// Each guard of the loop, forced to fail: the state is that of T0 at the instruction.
#[test]
fn every_guard_can_be_made_to_fail() {
    let g = sum_loop();
    for k in 0..g.guards().len() as u32 {
        let options = Options {
            fail_guard: Some(k),
            ..Options::default()
        };
        let end = run(&g, &args(&[V.int32(5)]), &mut NoHost, options);
        let Ok(End::Exit {
            index, bc, regs, ..
        }) = end
        else {
            panic!("guard {k}: {end:?}");
        };
        assert_eq!((index, bc), (k, [4, 8, 12][k as usize]));
        assert_eq!(regs.len(), 3);
    }
    let options = Options {
        fail_guard: Some(9),
        ..Options::default()
    };
    let end = run(&g, &args(&[V.int32(5)]), &mut NoHost, options);
    assert_eq!(end, Ok(End::Return(V.int32(10))));
}

/// `return <op>(a0, a1)` on two doubles.
fn float_graph(op: impl Fn(&mut Make, NodeId, NodeId) -> NodeId) -> Graph {
    let mut m = Make::new(2, 0);
    let (p, q) = (m.op(Op::Param(a(0)), &[]), m.op(Op::Param(a(1)), &[]));
    let f = m.state(None, &[(a(0), p), (a(1), q)]);
    let x = m.guard(Op::CheckNumber, &[p], f);
    let y = m.guard(Op::CheckNumber, &[q], f);
    let v = op(&mut m, x, y);
    let v = match m.g.node(v).repr {
        Repr::Float64 => m.op(Op::BoxFloat64, &[v]),
        Repr::Bool => m.op(Op::BoxBool, &[v]),
        _ => m.op(Op::BoxInt32, &[v]),
    };
    m.op(Op::Return, &[v]);
    m.g
}

const NUMBERS: [f64; 16] = [
    0.0,
    -0.0,
    1.0,
    -1.0,
    0.5,
    -2.5,
    2147483647.0,
    2147483648.0,
    -2147483648.0,
    -2147483649.0,
    4294967296.0,
    9007199254740993.0,
    1e300,
    f64::INFINITY,
    f64::NEG_INFINITY,
    f64::NAN,
];

#[test]
fn double_operations_and_their_boxes() {
    for op in FloatOp::ALL {
        let g = float_graph(|m, x, y| m.op(Op::Float64(op), &[x, y]));
        for x in NUMBERS {
            for y in NUMBERS {
                let want = match op {
                    FloatOp::Add => x + y,
                    FloatOp::Sub => x - y,
                    FloatOp::Mul => x * y,
                    FloatOp::Div => x / y,
                    FloatOp::Min => common::t0::math(MathFn::Min, &[x, y]),
                    FloatOp::Max => common::t0::math(MathFn::Max, &[x, y]),
                };
                let end = js(&g, &[V.number(x), V.number(y)], &mut NoHost);
                assert_eq!(end, End::Return(V.number(want)), "{x} {op:?} {y}");
            }
        }
    }
    let g = float_graph(|m, x, _| m.op(Op::Float64Neg, &[x]));
    let neg = |x: f64| js(&g, &[V.number(x), V.int32(0)], &mut NoHost);
    assert_eq!(neg(0.0), End::Return(V.number(-0.0)));
    assert_eq!(neg(5.0), End::Return(V.int32(-5)));
    // A Value that is no number leaves.
    let end = js(&g, &[V.null, V.int32(0)], &mut NoHost);
    assert!(matches!(end, End::Exit { index: 0, .. }));
}

/// The numbers in the one form of the VM.
#[test]
fn the_value_of_a_number() {
    assert_eq!(V.number(5.0), V.int32(5));
    assert_eq!(V.number(-2147483648.0), V.int32(i32::MIN));
    assert_eq!(V.number(0.0), V.int32(0));
    for d in [-0.0, 0.5, 2147483648.0, f64::INFINITY] {
        let v = V.number(d);
        assert!(V.is_number(v) && !V.is_int32(v) && !V.is_cell(v), "{d}");
        assert_eq!(V.as_number(v).map(f64::to_bits), Some(d.to_bits()));
    }
    // Each NaN is one Value.
    let other = f64::from_bits(0xFFF8_0000_0000_1234);
    assert_eq!(V.number(other), V.nan);
    assert_eq!(V.number(f64::NAN), V.nan);
    assert!(same_js(&V, 5.0f64.to_bits() + V.double_offset, V.int32(5)));
    assert!(!same_js(&V, V.null, V.undefined));
    for v in [V.undefined, V.null, V.true_, V.false_, V.hole] {
        assert!(!V.is_number(v) && !V.is_cell(v));
    }
}

#[test]
fn double_compares_with_nan() {
    for c in Cond::ALL {
        let g = float_graph(|m, x, y| m.op(Op::CompareFloat64(c), &[x, y]));
        for x in NUMBERS {
            for y in NUMBERS {
                let want = match c {
                    Cond::Lt => x < y,
                    Cond::Gt => x > y,
                    Cond::Le => x <= y,
                    Cond::Ge => x >= y,
                    Cond::Eq => x == y,
                    Cond::Ne => x != y,
                };
                let end = js(&g, &[V.number(x), V.number(y)], &mut NoHost);
                assert_eq!(end, End::Return(V.boolean(want)), "{x} {c:?} {y}");
                assert_eq!(c.swap().float64(y, x), want);
            }
        }
        for (x, y) in [(1, 2), (2, 1), (2, 2), (i32::MIN, 0)] {
            assert_eq!(c.negate_int32().int32(x, y), !c.int32(x, y));
        }
    }
    let g = float_graph(|m, x, _| m.op(Op::Float64ToBool, &[x]));
    for x in NUMBERS {
        let end = js(&g, &[V.number(x), V.int32(0)], &mut NoHost);
        assert_eq!(end, End::Return(V.boolean(!(x == 0.0 || x.is_nan()))));
    }
}

/// `x | 0` of a double: the results are those of the ToInt32 of the language; the values that need the
/// long way leave.
#[test]
fn to_int32() {
    let g = float_graph(|m, x, _| {
        let f = m.g.node(x).frame.unwrap();
        m.guard(Op::TruncateFloat64, &[x], f)
    });
    let cases = [
        (0.0, Some(0)),
        (-0.0, Some(0)),
        (-0.5, Some(0)),
        (2.9, Some(2)),
        (-2.9, Some(-2)),
        (2147483648.0, Some(i32::MIN)),
        (4294967295.0, Some(-1)),
        (4294967296.0, Some(0)),
        (-2147483649.0, Some(i32::MAX)),
        (9223372036854774784.0, Some(-1024)),
        (-9223372036854774784.0, Some(1024)),
        (9223372036854775808.0, None),
        (-9223372036854775808.0, None),
        (1e300, None),
        (f64::INFINITY, None),
        (f64::NEG_INFINITY, None),
        (f64::NAN, None),
    ];
    for (x, want) in cases {
        match (js(&g, &[V.number(x), V.int32(0)], &mut NoHost), want) {
            (End::Return(v), Some(i)) => assert_eq!(v, V.int32(i), "{x}"),
            (End::Exit { index: 2, .. }, None) => {}
            (end, _) => panic!("{x}: {end:?}"),
        }
    }
    // The same on a Value.
    let mut m = Make::new(1, 0);
    let p = m.op(Op::Param(a(0)), &[]);
    let f = m.state(None, &[(a(0), p)]);
    let i = m.guard(Op::TruncateInt32, &[p], f);
    let v = m.op(Op::BoxInt32, &[i]);
    m.op(Op::Return, &[v]);
    for (x, want) in cases {
        let end = js(&m.g, &[V.number(x)], &mut NoHost);
        assert_eq!(matches!(end, End::Return(_)), want.is_some(), "{x}");
    }
    let end = js(&m.g, &[V.true_], &mut NoHost);
    assert!(matches!(end, End::Exit { .. }));
}

/// The tests of one Value.
#[test]
fn tests_of_a_value() {
    let test = |op: Op, v: u64| {
        let mut m = Make::new(1, 0);
        let p = m.op(Op::Param(a(0)), &[]);
        let c = m.op(op, &[p]);
        let c = m.op(Op::BoolNot, &[c]);
        let c = m.op(Op::BoolNot, &[c]);
        let c = m.op(Op::BoxBool, &[c]);
        m.op(Op::Return, &[c]);
        js(&m.g, &[v], &mut NoHost) == End::Return(V.true_)
    };
    let values = [V.undefined, V.null, V.true_, V.false_, V.int32(0), V.hole];
    let of = |op| values.map(|v| test(op, v));
    assert_eq!(of(Op::IsTrue), [false, false, true, false, false, false]);
    assert_eq!(of(Op::IsFalse), [false, false, false, true, false, false]);
    assert_eq!(of(Op::IsNullish), [true, true, false, false, false, false]);
    // The checks of a boolean and of the hole.
    let check = |op: Op, v: u64| {
        let mut m = Make::new(1, 0);
        let p = m.op(Op::Param(a(0)), &[]);
        let f = m.state(None, &[(a(0), p)]);
        let mut c = m.guard(op, &[p], f);
        if op == Op::CheckBool {
            c = m.op(Op::BoxBool, &[c]);
        }
        m.op(Op::Return, &[c]);
        js(&m.g, &[v], &mut NoHost) == End::Return(v)
    };
    let of = |op| values.map(|v| check(op, v));
    assert_eq!(of(Op::CheckBool), [false, false, true, true, false, false]);
    assert_eq!(of(Op::CheckNotHole), [true, true, true, true, true, false]);
}

/// Two phis that take each other's value: both are read before one is written.
#[test]
fn phis_change_places() {
    let mut m = Make::new(1, 0);
    let p = m.op(Op::Param(a(0)), &[]);
    let (zero, one, two) = (
        m.op(Op::ConstInt32(0), &[]),
        m.op(Op::ConstInt32(1), &[]),
        m.op(Op::ConstInt32(2), &[]),
    );
    let (header, body, exit) = (m.g.add_block(4), m.g.add_block(8), m.g.add_block(20));
    m.jump(header);
    (m.b, m.bc) = (header, 4);
    let x = m.phi(Repr::Int32, &[]);
    let y = m.phi(Repr::Int32, &[]);
    let i = m.phi(Repr::Int32, &[]);
    let f = m.state(None, &[(a(0), p)]);
    let n = m.guard(Op::CheckInt32, &[p], f);
    let c = m.op(Op::CompareInt32(Cond::Lt), &[i, n]);
    m.branch(c, body, exit);
    (m.b, m.bc) = (body, 8);
    let f = m.state(None, &[(a(0), p)]);
    let i2 = m.guard(Op::Int32(Int32Op::Add), &[i, one], f);
    m.jump(header);
    m.b = exit;
    let v = m.op(Op::BoxInt32, &[x]);
    m.op(Op::Return, &[v]);
    m.g.set_ins(x, &[one, y]);
    m.g.set_ins(y, &[two, x]);
    m.g.set_ins(i, &[zero, i2]);
    m.g.settle();
    for n in 0..5 {
        let want = V.int32(1 + (n & 1));
        assert_eq!(js(&m.g, &[V.int32(n)], &mut NoHost), End::Return(want));
    }
}

/// A host with one array of Values and one instruction that T0 runs: `r1 = r0 + acc`, or a throw.
#[derive(Default)]
struct World {
    items: Vec<u64>,
    kind: Option<ElementsKind>,
    frozen: bool,
    short: bool,
    seen: Vec<Slots>,
    steps: u32,
}

const ARRAY: u64 = 0x5000;

impl Host for World {
    fn array(&mut self, v: u64) -> Option<Option<ArrayInfo>> {
        Some((v == ARRAY).then(|| ArrayInfo {
            kind: self.kind.unwrap_or(ElementsKind::PackedElements),
            frozen: self.frozen,
        }))
    }

    fn length(&mut self, _: u64) -> Option<i32> {
        Some(self.items.len() as i32)
    }

    fn elements(&mut self, _: u64, _: ElementsKindSet) -> Option<bool> {
        Some(!self.short)
    }

    fn element(&mut self, _: u64, i: i32) -> Option<Option<u64>> {
        let v = usize::try_from(i).ok().and_then(|i| self.items.get(i));
        Some(v.copied().filter(|&v| v != V.hole))
    }

    fn store(&mut self, a: u64, i: i32, v: u64) -> Option<Stored> {
        if self.element(a, i)?.is_none() {
            return Some(Stored::Leaves);
        }
        if !V.is_int32(v) {
            return Some(Stored::Slow);
        }
        self.items[i as usize] = v;
        Some(Stored::Done)
    }

    fn step(&mut self, bc: u32, acc: Option<u64>, frame: &mut Slots) -> Option<T0> {
        self.seen.push(frame.clone());
        self.steps += 1;
        match bc {
            // r1 = r0 + acc ; acc = r1
            10 => {
                let sum = V.as_number(frame.get(r(0))?)? + V.as_number(acc?)?;
                frame.set(r(1), V.number(sum));
                Some(T0::Next(V.number(sum)))
            }
            // A jump to 40 if the accumulator is `true`.
            20 if acc == Some(V.true_) => Some(T0::At { bc: 40, acc: acc? }),
            20 => Some(T0::Next(acc?)),
            // A throw that a handler at 50 takes.
            30 => Some(T0::At {
                bc: 50,
                acc: V.null,
            }),
            _ => Some(T0::Gone),
        }
    }
}

/// `a0[a1]`, then `a0[a1] = a2`.
fn element_graph(repr: Repr, stores: Stores, kinds: ElementsKindSet) -> Graph {
    let mut m = Make::new(3, 0);
    let p = [0, 1, 2].map(|k| m.op(Op::Param(a(k)), &[]));
    let regs = [(a(0), p[0]), (a(1), p[1]), (a(2), p[2])];
    let f = m.state(None, &regs);
    let writable = true;
    let arr = m.guard(Op::CheckArray { kinds, writable }, &[p[0]], f);
    let i = m.guard(Op::CheckInt32, &[p[1]], f);
    let cell = m.guard(
        Op::Elements {
            kinds: Stores::Doubles.kinds(),
        },
        &[arr],
        f,
    );
    let old = m.guard(
        Op::LoadElement {
            stores,
            inside: false,
            kinds: ElementsKindSet::EMPTY,
        },
        &[arr, i, cell],
        f,
    );
    m.g.node_mut(old).repr = repr;
    m.at(4);
    let f = m.state(Some(p[2]), &regs[..2]);
    m.guard(
        Op::StoreElement {
            stores,
            inside: false,
            kinds: ElementsKindSet::EMPTY,
        },
        &[arr, i, p[2], cell],
        f,
    );
    let old = if repr == Repr::Float64 {
        m.op(Op::BoxFloat64, &[old])
    } else {
        old
    };
    m.op(Op::Return, &[old]);
    m.g.settle();
    m.g
}

#[test]
fn elements() {
    let kinds = ElementsKindSet::of(ElementsKind::PackedElements);
    let g = element_graph(Repr::Tagged, Stores::Values, kinds);
    let world = || World {
        items: vec![V.int32(7), V.hole, V.null],
        ..World::default()
    };
    let mut w = world();
    let end = js(&g, &[ARRAY, V.int32(0), V.int32(9)], &mut w);
    assert_eq!(end, End::Return(V.int32(7)));
    assert_eq!((w.items[0], w.steps), (V.int32(9), 0));
    // Out of the bounds on both sides, a hole, a value that is no Array, an index that is no int32.
    let leaves = |x: u64, i: u64, index: u32| {
        let end = js(&g, &[x, i, V.int32(1)], &mut world());
        assert!(
            matches!(end, End::Exit { index: k, .. } if k == index),
            "{end:?}"
        );
    };
    leaves(ARRAY, V.int32(3), 3);
    leaves(ARRAY, V.int32(-1), 3);
    leaves(ARRAY, V.int32(1), 3);
    leaves(V.null, V.int32(0), 0);
    leaves(0x6000, V.int32(0), 0);
    leaves(ARRAY, V.number(0.5), 1);
    // An elements cell with less room than the length, or of the other form.
    let mut w = World {
        short: true,
        ..world()
    };
    let end = js(&g, &[ARRAY, V.int32(0), V.int32(9)], &mut w);
    assert!(matches!(end, End::Exit { index: 2, .. }));
    // A frozen array, and a kind that the check does not take.
    let mut w = World {
        frozen: true,
        ..world()
    };
    let end = js(&g, &[ARRAY, V.int32(0), V.int32(9)], &mut w);
    assert!(matches!(end, End::Exit { index: 0, .. }));
    let mut w = World {
        kind: Some(ElementsKind::PackedDouble),
        ..world()
    };
    let end = js(&g, &[ARRAY, V.int32(0), V.int32(9)], &mut w);
    assert!(matches!(end, End::Exit { index: 0, .. }));
    // A value that needs the slow arm: T0 gets the state before the store. Here T0 ends the frame.
    let mut w = world();
    let end = js(&g, &[ARRAY, V.int32(0), V.true_], &mut w);
    assert_eq!((end, w.steps), (End::Gone, 1));
    // The value is the accumulator of the state, so its parameter is dead: poison.
    assert_eq!(w.seen[0].params, [ARRAY, V.int32(0), POISON]);

    // A double result leaves on an element that is no number.
    let g = element_graph(Repr::Float64, Stores::Values, kinds);
    let end = js(&g, &[ARRAY, V.int32(2), V.int32(1)], &mut world());
    assert!(matches!(end, End::Exit { index: 3, .. }));
    let end = js(&g, &[ARRAY, V.int32(0), V.int32(1)], &mut world());
    assert_eq!(end, End::Return(V.int32(7)));
}

#[test]
fn the_forms_of_the_elements_kinds() {
    let of = |k: &[ElementsKind]| {
        let bits = k.iter().fold(0, |b, &k| b | ElementsKindSet::of(k).bits());
        Stores::of(ElementsKindSet::from_bits_truncate(bits))
    };
    use ElementsKind::*;
    assert_eq!(of(&[]), None);
    assert_eq!(of(&[PackedInt32, HoleyElements]), Some(Stores::Values));
    assert_eq!(of(&[PackedDouble, HoleyDouble]), Some(Stores::Doubles));
    assert_eq!(of(&[PackedDouble, PackedInt32]), Some(Stores::Both));
    assert_eq!(of(&[PackedInt32, Dictionary]), None);
}

/// Steps: the operands are in their slots, the new register comes out of its slot, and a state that T0
/// takes elsewhere ends the run there.
#[test]
fn steps_see_the_frame() {
    let mut m = Make::new(1, 3);
    let p = m.op(Op::Param(a(0)), &[]);
    let f = m.state(None, &[(a(0), p)]);
    let x = m.guard(Op::CheckInt32, &[p], f);
    let two = m.guard(Op::Int32(Int32Op::Add), &[x, x], f);
    m.at(10);
    let f = m.state(Some(p), &[(a(0), p), (r(0), two)]);
    let step = |writes| Op::Step {
        entry: StepEntry::Number,
        writes,
    };
    let sum = m.safe(step(RegRange::one(r(1))), &[p], f);
    let slot = m.op(Op::SlotLoad(r(1)), &[]);
    m.at(20);
    let (next, target) = (m.g.add_block(22), m.g.add_block(40));
    let f = m.state(Some(sum), &[(a(0), p), (r(1), slot)]);
    let entry = StepEntry::Step1;
    m.safe(Op::StepBranch { entry }, &[sum], f);
    m.g.add_edge(m.b, next);
    m.g.add_edge(m.b, target);
    (m.b, m.bc) = (next, 22);
    let same = m.op(Op::RefEqual, &[sum, slot]);
    let same = m.op(Op::BoxBool, &[same]);
    m.at(30);
    let f = m.state(Some(same), &[(r(1), slot)]);
    let v = m.safe(step(RegRange::NONE), &[same], f);
    m.op(Op::Return, &[v]);
    (m.b, m.bc) = (target, 40);
    let f = m.state(Some(sum), &[(r(1), slot)]);
    m.safe(Op::LeaveT0, &[sum], f);
    m.g.settle();

    let mut w = World::default();
    let end = js(&m.g, &[V.int32(5)], &mut w);
    // The step at 30 throws, and a handler of the frame takes it.
    let End::Leave { bc, acc, frame } = end else {
        panic!("{end:?}");
    };
    assert_eq!((bc, acc), (50, Some(V.null)));
    assert_eq!(frame.locals, [POISON, V.int32(15), POISON]);
    assert_eq!(w.seen[0].locals[0], V.int32(10));
}

/// The errors of the evaluator: it never guesses.
#[test]
fn errors() {
    let g = sum_loop();
    let limit = Options {
        limit: 50,
        ..Options::default()
    };
    let end = run(&g, &args(&[V.int32(1000)]), &mut NoHost, limit);
    assert_eq!(end, Err(Error::Limit));
    let end = run(&g, &args(&[]), &mut NoHost, Options::default());
    assert_eq!(end, Err(Error::Graph(BlockId(0))));
    // A question that the host does not answer.
    let mut m = Make::new(0, 0);
    let c = m.op(Op::UnitConst(0), &[]);
    m.op(Op::Return, &[c]);
    let end = run(&m.g, &args(&[]), &mut NoHost, Options::default());
    assert_eq!(end, Err(Error::Host(c)));
    // A plan for another graph forgets a register.
    let build = |same: bool| {
        let mut m = Make::new(1, 1);
        let p = m.op(Op::Param(a(0)), &[]);
        let u = m.op(Op::Const(V.undefined), &[]);
        let f = m.state(None, &[(r(0), if same { u } else { p })]);
        let v = m.safe(Op::CallAny, &[], f);
        m.op(Op::Return, &[v]);
        (m.g, v)
    };
    let (g, call) = build(false);
    let plan = SyncPlan::new(&build(true).0);
    let options = Options {
        sync: Some(&plan),
        ..Options::default()
    };
    let end = run(&g, &args(&[V.null]), &mut NoHost, options);
    assert_eq!(end, Err(Error::Slot(call, r(0))));
}
