//! The nodes for `Math`, bit for bit against the functions that T0 calls: those of `ep9_math` and of the
//! standard library. Each node runs in the evaluator and as machine code of this CPU.
//!
//! ```text
//!  the values   the edges (zeros, NaN, halves, the ends of int32, 2^52, 2^53, 2^63), and by a seed:
//!               any bits ; k / 2 and its neighbours ; a random double of each size
//!  EP9_OPT_SEEDS=<n>   so many random values for each node (2,000)
//! ```

#![cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]

mod common;
mod native;

use common::random::{Plan, Rng};
use common::reader::read;
use common::*;
use ep9_opt::CompileRequest;
use ep9_opt::ir::eval::{Args, End, Host, Options, Slots, run as eval};
use ep9_opt::ir::*;
use ep9_opt::request::*;
use native::world::{LAYOUT, World};
use native::{Code, HOST, Ran, run};

const EDGES: [f64; 34] = [
    0.0,
    0.5,
    0.499_999_999_999_999_94,
    0.500_000_000_000_000_1,
    0.3,
    1.0,
    1.5,
    2.5,
    3.499_999_999_999_999_6,
    1e-300,
    5e-324,
    2_147_483_646.5,
    2_147_483_647.0,
    2_147_483_647.5,
    2_147_483_648.0,
    2_147_483_648.5,
    2_147_483_649.0,
    4_294_967_295.5,
    4_294_967_296.0,
    16_777_217.0,
    2_251_799_813_685_247.8,
    4_503_599_627_370_495.0,
    4_503_599_627_370_495.5,
    4_503_599_627_370_496.0,
    4_503_599_627_370_497.0,
    9_007_199_254_740_991.0,
    9_007_199_254_740_992.0,
    9.223_372_036_854_775e18,
    9_223_372_036_854_775_808.0,
    1.9e19,
    3.402_823_567_797_336_6e38,
    1.797_693_134_862_315_7e308,
    f64::INFINITY,
    f64::NAN,
];

/// The edges and the doubles next to them with both signs, and `count` random values.
fn values(rng: &mut Rng, count: u64) -> Vec<f64> {
    let next = |&d: &f64| [d, d.next_up(), d.next_down()];
    let mut out: Vec<f64> = EDGES.iter().flat_map(next).flat_map(|d| [d, -d]).collect();
    for _ in 0..count {
        let bits = rng.next();
        out.push(match bits % 4 {
            0 => f64::from_bits(rng.next()),
            1 | 2 => {
                // A half and its neighbours, of each size.
                let half = (rng.next() as i64 >> rng.below(64)) as f64 / 2.0;
                let step = rng.below(3) as i64 - 1;
                f64::from_bits(half.to_bits().wrapping_add_signed(step))
            }
            _ => {
                // The exponents where a double has a fraction.
                let exponent = 1023 - 3 + rng.below(70) as u64;
                f64::from_bits(rng.next() & !(0x7FF << 52) | exponent << 52)
            }
        });
    }
    out
}

fn count() -> u64 {
    let n = std::env::var("EP9_OPT_SEEDS").ok();
    n.map_or(2000, |n| n.parse().expect("a number"))
}

/// A graph of two parameters: doubles, or int32 values.
fn graph(int: bool, make: impl FnOnce(&mut Make, NodeId, NodeId, FrameId) -> NodeId) -> Graph {
    let mut m = Make::new(2, 0);
    let (p, q) = (m.op(Op::Param(a(0)), &[]), m.op(Op::Param(a(1)), &[]));
    let f = m.state(None, &[(a(0), p), (a(1), q)]);
    let check = if int { Op::CheckInt32 } else { Op::CheckNumber };
    let (x, y) = (m.guard(check, &[p], f), m.guard(check, &[q], f));
    let v = make(&mut m, x, y, f);
    let form = match m.g.node(v).repr {
        Repr::Int32 => Op::BoxInt32,
        _ => Op::BoxFloat64,
    };
    let v = m.op(form, &[v]);
    m.op(Op::Return, &[v]);
    m.g.settle();
    m.g
}

/// The functions of the VM.
struct Vm;

impl Host for Vm {
    fn math(&mut self, f: FloatCall, x: f64, y: f64) -> Option<f64> {
        Some(t0::called(f, x, y))
    }
}

/// Runs the graph on each pair in the evaluator and as code; `None` in `want` is an exit.
fn check(name: &str, g: Graph, pairs: &[(u64, u64)], want: impl Fn(u64, u64) -> Option<u64>) {
    let bad = verify::verify_all(&g);
    assert!(bad.is_empty(), "{name}: {}\n{g}", bad[0]);
    let facts = no_facts();
    let req = CompileRequest {
        arch: HOST,
        ..by_hand(&g, &facts, &LAYOUT)
    };
    let product = ep9_opt::compile_graph(&req, &g).expect("code");
    let plan = Plan {
        g,
        stores: Default::default(),
    };
    let mut w = World::new(&plan, Control::Nested);
    w.records = read(&product.deopt).expect("a good table");
    let code = Code::new(&product.desc);
    let receiver = V.undefined;
    for &(x, y) in pairs {
        let want = want(x, y);
        let params = vec![x, y];
        let args = Args {
            receiver,
            params: params.clone(),
        };
        let end = eval(&plan.g, &args, &mut Vm, Options::default()).expect("a result");
        let end = match end {
            End::Return(v) => Some(v),
            End::Exit { .. } => None,
            end => panic!("{name}: {end:?}"),
        };
        assert_eq!(end, want, "{name}({x:#x}, {y:#x}) in the evaluator");
        w.clear();
        w.arena.set_header();
        let locals = Vec::new();
        w.set_slots(&Slots {
            receiver,
            params,
            locals,
        });
        let ran = match run(&code, &mut w) {
            Ran::Return(v) => Some(v),
            Ran::Left => None,
        };
        assert_eq!(ran, want, "{name}({x:#x}, {y:#x}) as code");
        w.left = None;
    }
}

/// The function of the VM, for a number.
fn right(f: FloatFn, x: f64) -> f64 {
    match f {
        FloatFn::Sqrt => x.sqrt(),
        FloatFn::Abs => x.abs(),
        FloatFn::Floor => x.floor(),
        FloatFn::Ceil => x.ceil(),
        FloatFn::Trunc => x.trunc(),
        FloatFn::Round => ep9_math::round_js(x),
        FloatFn::Fround => ep9_math::fround(x),
        FloatFn::Sign if x > 0.0 => 1.0,
        FloatFn::Sign if x < 0.0 => -1.0,
        FloatFn::Sign => x,
    }
}

#[test]
fn functions_of_one_double() {
    let mut rng = Rng(1);
    for f in FloatFn::ALL {
        let pairs: Vec<(u64, u64)> = values(&mut rng, count())
            .into_iter()
            .map(|x| (V.number(x), V.int32(0)))
            .collect();
        let g = graph(false, |m, x, _, _| m.op(Op::Float64Fn(f), &[x]));
        check(f.name(), g, &pairs, |x, _| {
            Some(V.number(right(f, V.as_number(x)?)))
        });
        // The small T0 has functions of its own.
        let own = MathFn::ALL
            .iter()
            .find(|m| f.name() == format!("{:?}", m.1));
        let (_, own) = own.expect("the function of the request");
        for (x, _) in pairs {
            let x = V.as_number(x).expect("a number");
            let (a, b) = (t0::math(*own, &[x]), right(f, x));
            assert_eq!(V.number(a), V.number(b), "{own:?} {x}");
        }
    }
}

/// The functions of the VM: the call, and what lives over it. The third number of the sum is in a register
/// before the call.
#[test]
fn functions_of_the_vm() {
    let mut rng = Rng(3);
    let mut ys = values(&mut rng, count() / 4);
    for f in FloatCall::ALL
        .map(|f| f.1)
        .into_iter()
        .chain([FloatCall::Mod])
    {
        let xs = values(&mut rng, count() / 4);
        ys.rotate_left(1);
        let pairs: Vec<(u64, u64)> = xs
            .iter()
            .zip(&ys)
            .map(|(&x, &y)| (V.number(x), V.number(y)))
            .collect();
        let g = graph(false, |m, x, y, _| {
            let args: &[NodeId] = if f.two() { &[x, y] } else { &[x] };
            let sum = m.op(Op::Float64(FloatOp::Add), &[x, y]);
            let v = m.op(Op::Float64Call(f), args);
            let v = m.op(Op::Float64(FloatOp::Sub), &[v, sum]);
            m.op(Op::Float64(FloatOp::Mul), &[v, y])
        });
        check(f.name(), g, &pairs, |x, y| {
            let (x, y) = (V.as_number(x)?, V.as_number(y)?);
            Some(V.number((t0::called(f, x, y) - (x + y)) * y))
        });
        if f == FloatCall::Mod {
            for (x, y) in xs.iter().zip(&ys) {
                let (a, b) = (t0::remainder(*x, *y), ep9_math::fmod(*x, *y));
                assert_eq!(V.number(a), V.number(b), "{x} % {y}");
            }
        }
    }
}

#[test]
fn the_smaller_and_the_larger_double() {
    let mut rng = Rng(2);
    let (xs, mut ys) = (values(&mut rng, count()), values(&mut rng, count()));
    let mut pairs: Vec<(u64, u64)> = Vec::new();
    for x in EDGES.iter().flat_map(|&d| [d, -d]) {
        for y in EDGES.iter().flat_map(|&d| [d, -d]) {
            pairs.push((V.number(x), V.number(y)));
        }
    }
    // Two equal ones too.
    ys.iter_mut().zip(&xs).step_by(7).for_each(|(y, x)| *y = *x);
    pairs.extend(
        xs.iter()
            .zip(&ys)
            .map(|(&x, &y)| (V.number(x), V.number(y))),
    );
    for (op, f) in [(FloatOp::Min, MathFn::Min), (FloatOp::Max, MathFn::Max)] {
        let g = graph(false, |m, x, y, _| m.op(Op::Float64(op), &[x, y]));
        check(&format!("{op:?}"), g, &pairs, |x, y| {
            Some(V.number(t0::math(f, &[V.as_number(x)?, V.as_number(y)?])))
        });
    }
}

#[test]
fn the_int32_of_a_double() {
    let mut rng = Rng(3);
    let xs = values(&mut rng, count()).into_iter();
    let pairs: Vec<(u64, u64)> = xs.map(|x| (V.number(x), V.int32(0))).collect();
    let g = graph(false, |m, x, _, f| m.guard(Op::Float64ToInt32, &[x], f));
    // A number is an int32 Value exactly if it is one (rule N1 of the values).
    check("Float64ToInt32", g, &pairs, |x, _| {
        V.is_int32(x).then_some(x)
    });
}

#[test]
fn functions_of_int32() {
    let mut rng = Rng(4);
    let mut xs: Vec<i32> = common::random::INT32S.to_vec();
    xs.extend((0..count()).map(|_| (rng.next() as i32) >> rng.below(32)));
    let mut pairs = Vec::new();
    for (i, &x) in xs.iter().enumerate() {
        pairs.push((V.int32(x), V.int32(xs[(i * 7 + 3) % xs.len()])));
        pairs.push((V.int32(x), V.int32(x)));
    }
    let int = |v: u64| v as u32 as i32;
    let g = graph(true, |m, x, _, _| m.op(Op::Clz32, &[x]));
    check("Clz32", g, &pairs, |x, _| {
        Some(V.int32((x as u32).leading_zeros() as i32))
    });
    type F = fn(i32, i32) -> i32;
    let ops: [(Int32Op, F); 3] = [
        (Int32Op::Min, |x, y| x.min(y)),
        (Int32Op::Max, |x, y| x.max(y)),
        (Int32Op::Imul, i32::wrapping_mul),
    ];
    for (op, f) in ops {
        let g = graph(true, |m, x, y, _| m.op(Op::Int32(op), &[x, y]));
        check(op.name(), g, &pairs, |x, y| {
            Some(V.int32(f(int(x), int(y))))
        });
        // One register for both, and a constant.
        let g = graph(true, |m, x, _, _| m.op(Op::Int32(op), &[x, x]));
        check(op.name(), g, &pairs, |x, _| {
            Some(V.int32(f(int(x), int(x))))
        });
        let g = graph(true, |m, x, _, _| {
            let c = m.op(Op::ConstInt32(-5), &[]);
            m.op(Op::Int32(op), &[c, x])
        });
        check(op.name(), g, &pairs, |x, _| Some(V.int32(f(-5, int(x)))));
    }
}
