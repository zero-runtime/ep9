//! The ranges of int32 values: the table of the operations against their meaning, the rules V11 to V13 on
//! graphs made by hand, and functions in the small T0 and in the evaluator.

mod common;

use common::check::{A, A::*, trained_live};
use common::random::{INT32S, Rng};
use common::ranges::RANGES;
use common::*;
use ep9_facts::{ElementsKind, ElementsKindSet};
use ep9_opt::ir::range::{Leaves, Range};
use ep9_opt::ir::verify::{Rule, verify_all};
use ep9_opt::ir::*;

/// Every value that an operation gives is in its range, and an operation that the table lets go never
/// leaves. The ranges have the ends of int32 and small values, and the values in them come at random.
#[test]
fn the_range_of_an_operation() {
    let mut rng = Rng(7);
    let end = |rng: &mut Rng| match rng.below(4) {
        0 => rng.pick(&INT32S),
        1 => rng.below(9) as i32 - 4,
        2 => rng.pick(&[
            i32::MIN,
            i32::MIN + 1,
            i32::MAX,
            i32::MAX - 1,
            46_341,
            -46_341,
        ]),
        _ => rng.next() as i32 >> rng.below(32),
    };
    let (mut free, mut given) = (0u32, 0u32);
    for _ in 0..200_000 {
        let range = |rng: &mut Rng| {
            let x = end(rng);
            let y = if rng.chance(20) { x } else { end(rng) };
            Range::new(x.min(y), x.max(y))
        };
        let (a, b) = (range(&mut rng), range(&mut rng));
        let inside = |rng: &mut Rng, r: Range| match rng.below(4) {
            0 => r.lo,
            1 => r.hi,
            2 if r.has(0) => 0,
            _ => {
                let size = (i64::from(r.hi) - i64::from(r.lo) + 1) as u64;
                (i64::from(r.lo) + (rng.next() % size) as i64) as i32
            }
        };
        let (x, y) = (inside(&mut rng, a), inside(&mut rng, b));
        for op in Int32Op::ALL.into_iter().filter(|o| *o == o.checked()) {
            let (r, l) = (Range::of(op, a, b), Leaves::of(op, a, b));
            assert!(r.lo <= r.hi, "{op:?} {a:?} {b:?}");
            let what = || format!("{x} {op:?} {y}, {a:?} {b:?}: {r:?} {l:?}");
            if let Some(v) = op.eval(x, y) {
                assert!(r.has(v), "{v} = {}", what());
                given += 1;
            } else {
                assert!(l.outside || l.zero, "{}", what());
            }
            let forms = match (op, l.outside, l.zero) {
                (Int32Op::Mul, false, true) => vec![Int32Op::MulZero],
                (Int32Op::Mul, true, false) => vec![Int32Op::MulWide],
                (_, false, false) => vec![op.free()],
                _ => vec![],
            };
            for f in forms {
                assert_eq!(f.eval(x, y), op.eval(x, y), "{f:?}: {}", what());
                free += 1;
            }
        }
    }
    assert!(free > 100_000 && given > free, "{free} {given}");
}

fn rules(g: &Graph) -> Vec<Rule> {
    let mut out: Vec<Rule> = verify_all(g).into_iter().map(|b| b.rule).collect();
    out.dedup();
    out
}

/// `for (i = first; i cond a.length; i += step) [call]; b[i]; [call]`, as a graph.
struct Shape {
    first: i32,
    cond: Cond,
    step: i32,
    /// The element is of the other array.
    other: bool,
    /// A call before the element, or below it.
    call: Option<bool>,
    /// The length is read above the loop.
    old: bool,
    claim: Option<Range>,
    add: Int32Op,
    inside: bool,
    /// There is an element op.
    load: bool,
}

const GOOD: Shape = Shape {
    first: 0,
    cond: Cond::Lt,
    step: 1,
    other: false,
    call: None,
    old: false,
    claim: Some(Range::LENGTH),
    add: Int32Op::AddIn,
    inside: true,
    load: true,
};

fn count(s: Shape) -> Graph {
    let mut m = Make::new(2, 2);
    let (p, q) = (m.op(Op::Param(a(0)), &[]), m.op(Op::Param(a(1)), &[]));
    let first = m.op(Op::ConstInt32(s.first), &[]);
    let step = m.op(Op::ConstInt32(s.step), &[]);
    let regs = [(a(0), p), (a(1), q)];
    let f = m.state(None, &regs);
    let check = |m: &mut Make, v, f| {
        let op = Op::CheckArray {
            kinds: ElementsKindSet::of(ElementsKind::PackedInt32),
            writable: false,
        };
        m.guard(op, &[v], f)
    };
    let above = s.old.then(|| {
        let array = check(&mut m, p, f);
        m.op(Op::ArrayLength, &[array])
    });
    let entry = m.b;
    let (head, body, end) = (m.g.add_block(4), m.g.add_block(8), m.g.add_block(40));
    m.jump(head);
    m.b = head;
    m.at(4);
    let i = m.phi(Repr::Int32, &[first]);
    let all = |i| {
        // An old length lives over a call in a register.
        let old = above.map(|l| (r(1), l));
        [(a(0), p), (a(1), q), (r(0), i)]
            .into_iter()
            .chain(old)
            .collect::<Vec<_>>()
    };
    let f = m.state(None, &all(i));
    let length = above.unwrap_or_else(|| {
        let array = check(&mut m, p, f);
        m.op(Op::ArrayLength, &[array])
    });
    let c = m.op(Op::CompareInt32(s.cond), &[i, length]);
    m.branch(c, body, end);
    m.b = body;
    let call = |m: &mut Make, bc: u32, i| {
        let f = m.at(bc).state(None, &all(i));
        m.safe(Op::CallAny, &[], f);
    };
    if s.call == Some(true) {
        call(&mut m, 8, i);
    }
    let f = m.at(12).state(None, &all(i));
    let array = check(&mut m, if s.other { q } else { p }, f);
    let load = Op::LoadElement {
        stores: Stores::Values,
        inside: s.inside,
        kinds: ElementsKindSet::EMPTY,
    };
    if s.load {
        m.guard(load, &[array, i], f);
    }
    if s.call == Some(false) {
        call(&mut m, 16, i);
    }
    m.at(20);
    let f = m.state(None, &all(i));
    let next = if s.add.proven() {
        m.op(Op::Int32(s.add), &[i, step])
    } else {
        m.guard(Op::Int32(s.add), &[i, step], f)
    };
    m.jump(head);
    m.g.set_ins(i, &[first, next]);
    m.b = end;
    let v = m.at(40).op(Op::BoxInt32, &[i]);
    m.op(Op::Return, &[v]);
    m.g.claims = s.claim.map(|r| (i, r)).into_iter().collect();
    m.g.settle();
    assert_eq!(m.g.block(head).preds, [entry, body]);
    m.g
}

#[test]
fn v13_an_index_inside_the_array() {
    assert_eq!(rules(&count(GOOD)), []);
    assert_eq!(
        rules(&count(Shape {
            call: Some(false),
            ..GOOD
        })),
        []
    );
    assert_eq!(rules(&count(Shape { first: 3, ..GOOD })), []);
    assert_eq!(rules(&count(Shape { old: true, ..GOOD })), []);
    let bad = |s: Shape| {
        // Without the word of the element op all is good.
        assert_eq!(rules(&count(Shape { inside: false, ..s })), []);
        assert_eq!(rules(&count(Shape { inside: true, ..s })), [Rule::Bounds]);
    };
    let full = Shape {
        claim: None,
        add: Int32Op::Add,
        ..GOOD
    };
    // The index can be negative.
    let claim = Some(Range::new(-1, i32::MAX));
    bad(Shape { first: -1, ..full });
    bad(Shape {
        first: -1,
        claim,
        ..full
    });
    // It is never negative, but it can be the length.
    let claim = Some(Range::LENGTH);
    for cond in [Cond::Le, Cond::Ne, Cond::Ge, Cond::Gt, Cond::Eq] {
        bad(Shape {
            cond,
            claim,
            ..full
        });
    }
    // It is the length of another array, or an old one.
    bad(Shape {
        other: true,
        ..GOOD
    });
    bad(Shape {
        call: Some(true),
        ..GOOD
    });
    bad(Shape {
        old: true,
        call: Some(true),
        ..GOOD
    });
    bad(Shape {
        old: true,
        call: Some(false),
        ..GOOD
    });
}

#[test]
fn v11_a_claim_holds_in_every_round() {
    let claim = |lo, hi| Some(Range::new(lo, hi));
    let full = Shape {
        inside: false,
        add: Int32Op::Add,
        ..GOOD
    };
    let with = |claim| rules(&count(Shape { claim, ..full }));
    assert_eq!(with(claim(0, i32::MAX)), []);
    assert_eq!(with(claim(-7, i32::MAX)), []);
    // The entry, and the next round.
    assert_eq!(with(claim(1, i32::MAX)), [Rule::Claim]);
    assert_eq!(with(claim(0, 1000)), [Rule::Claim]);
    assert_eq!(with(claim(0, i32::MAX - 1)), [Rule::Claim]);
    let down = Shape { step: -1, ..full };
    assert_eq!(
        rules(&count(Shape {
            claim: claim(0, i32::MAX),
            ..down
        })),
        [Rule::Claim]
    );
}

#[test]
fn v12_an_operation_with_no_check() {
    // The add of a counter below a length can not leave; with another compare it can.
    let free = Shape {
        inside: false,
        claim: None,
        ..GOOD
    };
    assert_eq!(
        rules(&count(Shape {
            cond: Cond::Lt,
            ..free
        })),
        []
    );
    // Below an element op its index is below 2^31 - 1 (rule R8 of the ranges).
    for cond in [Cond::Le, Cond::Ge, Cond::Gt, Cond::Ne] {
        for (load, want) in [(false, &[Rule::Inside][..]), (true, &[])] {
            let shape = Shape { cond, load, ..free };
            assert_eq!(rules(&count(shape)), want, "{cond:?} {load}");
        }
    }
    assert_eq!(rules(&count(Shape { step: 2, ..free })), [Rule::Inside]);
    assert_eq!(rules(&count(Shape { step: -2, ..free })), []);

    // `v = (x & left) op (y & right)` for these masks, and `v then right`; `None`: `v` is the result.
    let two = |op: Int32Op, left: i32, right: i32, then: Option<Int32Op>| {
        let mut m = Make::new(2, 0);
        let (p, q) = (m.op(Op::Param(a(0)), &[]), m.op(Op::Param(a(1)), &[]));
        let f = m.state(None, &[(a(0), p), (a(1), q)]);
        let (x, y) = (
            m.guard(Op::CheckInt32, &[p], f),
            m.guard(Op::CheckInt32, &[q], f),
        );
        let (l, r) = (
            m.op(Op::ConstInt32(left), &[]),
            m.op(Op::ConstInt32(right), &[]),
        );
        let (x, y) = (
            m.op(Op::Int32(Int32Op::And), &[x, l]),
            m.op(Op::Int32(Int32Op::And), &[y, r]),
        );
        let mut make = |op: Int32Op, x, y| match Op::Int32(op) {
            op if op.is_guard() => m.guard(op, &[x, y], f),
            op => m.op(op, &[x, y]),
        };
        let mut v = make(op, x, y);
        if let Some(then) = then {
            v = make(then, v, r);
        }
        let v = m.op(Op::BoxInt32, &[v]);
        m.op(Op::Return, &[v]);
        m.g.settle();
        rules(&m.g)
    };
    use Int32Op as O;
    let inside = [Rule::Inside];
    for (op, left, right, good) in [
        (O::AddIn, 0x3fff_ffff, 0x3fff_ffff, true),
        (O::AddIn, 0x7fff_ffff, 1, false),
        (O::SubIn, 0x7fff_ffff, 0x7fff_ffff, true),
        (O::SubIn, -1, 1, false),
        (O::ShrIn, 0x7fff_ffff, -1, true),
        (O::ShrIn, -1, 7, false),
        (O::ModIn, 255, 7, false),
        (O::ModIn, -1, 7, false),
        (O::MulIn, 0xffff, 0x7fff, true),
        (O::MulIn, 0xffff, 0xffff, false),
        (O::MulZero, 0xffff, 0xffff, false),
        (O::MulWide, 0xffff, 0xffff, true),
    ] {
        let want: &[Rule] = if good { &[] } else { &inside };
        assert_eq!(
            two(op, left, right, None),
            want,
            "{op:?} {left:#x} {right:#x}"
        );
    }
    // A factor that can be negative: only a use that can not tell -0 from 0 lets the test go.
    let small = !0x3f;
    assert_eq!(two(O::MulWide, small, 3, None), inside);
    for then in [
        O::Or,
        O::And,
        O::Xor,
        O::Imul,
        O::Shl,
        O::Sar,
        O::Shr,
        O::Add,
    ] {
        assert_eq!(two(O::MulWide, small, 3, Some(then)), [], "{then:?}");
    }
    for then in [O::Sub, O::Mul, O::Div, O::Mod, O::Min, O::Max] {
        assert_eq!(two(O::MulWide, small, 3, Some(then)), inside, "{then:?}");
    }
}

/// V16: `v = (x & left) op (y & right)` with the low bits only, and what reads `v`.
#[test]
fn v16_an_operation_with_the_low_bits_only() {
    use Int32Op as O;
    let make = |op: O, left: i32, right: i32, then: O, named: bool| {
        let mut m = Make::new(2, 1);
        let (p, q) = (m.op(Op::Param(a(0)), &[]), m.op(Op::Param(a(1)), &[]));
        let f = m.state(None, &[(a(0), p), (a(1), q)]);
        let (x, y) = (
            m.guard(Op::CheckInt32, &[p], f),
            m.guard(Op::CheckInt32, &[q], f),
        );
        let (l, k) = (
            m.op(Op::ConstInt32(left), &[]),
            m.op(Op::ConstInt32(right), &[]),
        );
        let x = m.op(Op::Int32(O::And), &[x, l]);
        let y = m.op(Op::Int32(O::And), &[y, k]);
        let v = m.op(Op::Int32(op), &[x, y]);
        let f = match named {
            true => m.state(None, &[(a(0), p), (a(1), q), (r(0), v)]),
            false => f,
        };
        let w = match Op::Int32(then) {
            op if op.is_guard() => m.guard(op, &[v, k], f),
            op => m.op(op, &[v, k]),
        };
        let z = m.guard(Op::CheckInt32, &[q], f);
        let w = m.op(Op::Int32(O::And), &[w, z]);
        let w = m.op(Op::BoxInt32, &[w]);
        m.op(Op::Return, &[w]);
        m.g.settle();
        rules(&m.g)
    };
    let low = [Rule::Low];
    for op in [O::AddLow, O::SubLow, O::MulLow] {
        // A product of 2^31 and 2^22 is exact.
        for then in [
            O::And,
            O::Or,
            O::Xor,
            O::Shl,
            O::Sar,
            O::Shr,
            O::Imul,
            O::AddLow,
        ] {
            assert_eq!(make(op, -1, 0x3f_ffff, then, false), [], "{op:?} {then:?}");
        }
        for then in [O::Add, O::Sub, O::Mul, O::Div, O::Mod, O::Min, O::Max] {
            assert_eq!(make(op, -1, 0x3f_ffff, then, false), low, "{op:?} {then:?}");
        }
        assert_eq!(make(op, -1, 0x3f_ffff, O::And, true), low, "{op:?}");
    }
    assert_eq!(make(O::MulLow, -1, 0x7f_ffff, O::And, false), low);
    assert_eq!(make(O::AddLow, -1, -1, O::And, false), []);
    // The next product of a product: 2^31 * 2^16 * 2^16.
    assert_eq!(make(O::MulLow, -1, 0xffff, O::MulLow, false), low);
    assert_eq!(make(O::MulLow, 0xffff, 0xffff, O::MulLow, false), []);
}

#[test]
fn functions_with_fewer_checks() {
    let mut wrong = Vec::new();
    for (src, train, more, want) in RANGES {
        trained_live(src, 1, train, |t| {
            let (g, _) = t.graph();
            let mut have = [0; 2];
            for n in g.order() {
                match g.node(n).op {
                    Op::Int32(op) => have[0] += usize::from(op != op.checked()),
                    Op::LoadElement { inside, .. } | Op::StoreElement { inside, .. } => {
                        have[1] += usize::from(inside);
                    }
                    _ => {}
                }
            }
            if have != *want {
                wrong.push(format!("{src}: {have:?}, not {want:?}\n{g}"));
            }
            t.check(train);
            t.check(more);
        });
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Rule R6: the walks from the elements to the length have a bound together. The first elements have no bounds
/// check, those after the bound keep it.
#[test]
fn many_walks_to_a_length() {
    // Each store has the same way up to the length: over the blocks of all the `if`s.
    let ifs = "if (x > 1) s = s + 1 | 0; ".repeat(40);
    let stores = "p[n] = s; ".repeat(60);
    let src = format!(
        "function f(p, n, x) {{ var s = 0; if (n >= 0 && n < p.length) {{ if (x > 0) {{ {ifs}}} {stores}}} return s; }}"
    );
    let train: &[&[A]] = &[&[L(&[1.0, 2.0, 3.0]), N(1.0), N(5.0)]];
    trained_live(&src, 1, train, |t| {
        let (g, _) = t.graph();
        let (mut inside, mut all) = (0, 0);
        for n in g.order() {
            if let Op::StoreElement { inside: free, .. } = g.node(n).op {
                all += 1;
                inside += usize::from(free);
            }
        }
        assert_eq!(all, 60);
        assert!((20..55).contains(&inside), "{inside} stores with no check");
        t.sample(train, 41);
        t.sample(&[&[L(&[1.0]), N(1.0), N(0.0)]], 97);
    });
}
