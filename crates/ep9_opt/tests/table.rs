//! Which node each bytecode gives for which facts: one row for each line of the table in
//! `src/build/mod.rs`, and the generic form where the facts say no.
//!
//! ```text
//!  source, arguments that T0 ran it with ──> the ops that must be there ; the number of steps and calls
//! ```

mod common;

use common::check::{A, A::*, trained};
use common::*;
use ep9_facts::{ElementsKind, RecordFlags, RecordMeta, SlotFacts};
use ep9_opt::ir::{Graph, Op};
use ep9_opt::request::{GuardTable, Policy};
use ep9_opt::{CompileRequest, Refusal, build, cfg, pass, request as rules};

const INTS: A = L(&[1.0, 2.0, 3.0]);
const DOUBLES: A = L(&[0.5, 1.5, 2.5]);
const EMPTY: A = O(&[]);
const BIG: f64 = 2_147_483_647.0;

/// The graph after the passes.
fn graph(req: &CompileRequest<'_>) -> Graph {
    let cfg = cfg::build(req).expect("blocks");
    let mut g = build::build(req, &cfg).expect("a graph");
    pass::run(&mut g, req).unwrap_or_else(|r| panic!("{r:?}\n{g}"));
    g
}

/// The ops of `g` that leave, load, store, compute or run in T0, by name, in the order of the code.
/// `Step` has its entry.
fn ops(g: &Graph) -> Vec<String> {
    g.order()
        .map(|n| g.node(n).op)
        .filter(|op| {
            !matches!(
                op,
                Op::Param(_)
                    | Op::Const(_)
                    | Op::ConstInt32(_)
                    | Op::ConstFloat64(_)
                    | Op::Phi
                    | Op::Jump
                    | Op::Return
                    | Op::Branch
                    | Op::Poll { .. }
                    | Op::BudgetLoad
                    | Op::BudgetPoll { .. }
                    | Op::BudgetStore
                    | Op::SlotLoad(_)
                    | Op::FrameWord(_)
                    | Op::UnitConst(_)
                    | Op::BoxInt32
                    | Op::BoxFloat64
                    | Op::BoxBool
            )
        })
        .map(|op| {
            let text = op.text(&V).to_string();
            let end = text
                .find(|c| c == '(' && !matches!(op, Op::Step { .. }))
                .unwrap_or(text.len());
            let text = text[..end].to_string();
            match text.split_once(',') {
                Some((step, _)) => format!("{step})"),
                None => text,
            }
        })
        .collect()
}

/// Source, training, the ops.
type Row = (&'static str, &'static [&'static [A]], &'static str);

const NUMBERS: &[Row] = &[
    (
        "a + b",
        &[&[N(1.0), N(2.0)]],
        "CheckInt32 CheckInt32 Int32Add",
    ),
    (
        "a + b",
        &[&[N(0.5), N(2.0)]],
        "CheckNumber CheckNumber Float64Add",
    ),
    (
        "a + b",
        &[&[N(BIG), N(2.0)]],
        "CheckNumber CheckNumber Float64Add",
    ),
    ("a + b", &[&[S("s"), N(2.0)]], "Step(number)"),
    ("a - 1", &[&[N(1.0)]], "CheckInt32 Int32Sub"),
    ("a - 1", &[&[N(1.5)]], "CheckNumber Float64Sub"),
    (
        "a * b",
        &[&[N(1.0), N(2.0)]],
        "CheckInt32 CheckInt32 Int32Mul",
    ),
    (
        "a / b",
        &[&[N(6.0), N(2.0)]],
        "CheckInt32 CheckInt32 Int32Div",
    ),
    (
        "a / b",
        &[&[N(7.0), N(2.0)]],
        "CheckNumber CheckNumber Float64Div",
    ),
    (
        "a % b",
        &[&[N(7.0), N(2.0)]],
        "CheckInt32 CheckInt32 Int32Mod",
    ),
    (
        "a % b",
        &[&[N(7.5), N(2.0)]],
        "CheckNumber CheckNumber CallMod",
    ),
    ("a % b", &[&[S("7"), N(2.0)]], "Step(number)"),
    ("a ** 2", &[&[N(7.5)]], "CheckNumber Float64Mul"),
    (
        "a ** b",
        &[&[N(7.0), N(2.0)]],
        "CheckNumber CheckNumber CallPow",
    ),
    ("-a", &[&[N(7.0)]], "CheckInt32 Int32Mul"),
    ("-a", &[&[N(7.5)]], "CheckNumber Float64Neg"),
    ("~a", &[&[N(7.0)]], "CheckInt32 Int32Xor"),
    (
        "a | b",
        &[&[N(7.0), N(2.0)]],
        "CheckInt32 CheckInt32 Int32Or",
    ),
    (
        "a | b",
        &[&[N(7.5), N(2.0)]],
        "TruncateInt32 TruncateInt32 Int32Or",
    ),
    ("a << 3", &[&[N(7.0)]], "CheckInt32 Int32Shl"),
    (
        "a >> b",
        &[&[N(7.0), N(1.0)]],
        "CheckInt32 CheckInt32 Int32Sar",
    ),
    ("a >>> 3", &[&[N(7.0)]], "CheckInt32 Int32Sar Int32And"),
    (
        "a >>> b",
        &[&[N(7.0), N(1.0)]],
        "CheckInt32 CheckInt32 Int32Shr",
    ),
    ("a >>> b", &[&[N(-7.0), N(0.0)]], "Step(number)"),
    ("a >>> 0", &[&[N(7.0)]], "CheckInt32 Int32Shr"),
    (
        "a >>> 0",
        &[&[N(-7.0)]],
        "TruncateInt32 Int32Sar Int32ToFloat64 Int32ToFloat64 Float64Mul Float64Sub",
    ),
    ("++a", &[&[N(7.0)]], "CheckInt32 Int32Add"),
    ("--a", &[&[N(7.5)]], "CheckNumber Float64Sub"),
    ("+a", &[&[N(7.0)]], "CheckInt32"),
    ("+a", &[&[N(7.5)]], "CheckNumber"),
    ("+a", &[&[S("7")]], "Step(step1)"),
    // The site of `|` saw int32 only, but its input is a double in the graph: no check of it (A6).
    (
        "(a * 0.5) | 0",
        &[&[N(8.0)]],
        "CheckNumber Float64Mul TruncateFloat64 Int32Or",
    ),
    // The number is known: no check, no step.
    (
        "+(a - b)",
        &[&[N(7.5), N(1.0)]],
        "CheckNumber CheckNumber Float64Sub",
    ),
];

const TESTS: &[Row] = &[
    (
        "a < b",
        &[&[N(1.0), N(2.0)]],
        "CheckInt32 CheckInt32 CompareInt32Lt",
    ),
    (
        "a >= b",
        &[&[N(1.5), N(2.0)]],
        "CheckNumber CheckNumber CompareFloat64Ge",
    ),
    ("a < b", &[&[S("a"), S("b")]], "Step(number)"),
    (
        "a === b",
        &[&[N(1.0), N(2.0)]],
        "CheckInt32 CheckInt32 CompareInt32Eq",
    ),
    ("a === b", &[&[S("a"), S("b")]], "Step(number)"),
    (
        "a == b",
        &[&[N(1.0), N(0.5)]],
        "CheckNumber CheckNumber CompareFloat64Eq",
    ),
    ("a == null", &[], "IsNullish"),
    ("a === null", &[], "RefEqual"),
    ("a === void 0", &[&[U]], "RefEqual"),
    ("a === true", &[], "IsTrue"),
    ("!a", &[], "Truthy BoolNot"),
    (
        "!(a < b)",
        &[&[N(1.0), N(2.0)]],
        "CheckInt32 CheckInt32 CompareInt32Ge",
    ),
    (
        "!(a < b)",
        &[&[N(1.5), N(2.0)]],
        "CheckNumber CheckNumber CompareFloat64Lt BoolNot",
    ),
    (
        "a < b ? a : 1",
        &[&[N(1.0), N(2.0)]],
        "CheckInt32 CheckInt32 CompareInt32Lt",
    ),
    ("a ? 1 : 2", &[], "Truthy"),
    (
        "a == b",
        &[&[EMPTY, EMPTY]],
        "CheckObject CheckObject RefEqual",
    ),
    (
        "a === b",
        &[&[EMPTY, INTS]],
        "CheckObject CheckObject RefEqual",
    ),
    ("a == b", &[&[EMPTY, Null]], "Step(number)"),
    (
        "a == b",
        &[&[EMPTY, EMPTY], &[S("a"), S("b")]],
        "Step(number)",
    ),
    (
        "a == b",
        &[&[B(true), B(false)]],
        "CheckBool CheckBool RefEqual",
    ),
    (
        "a - 1 ? 1 : 2",
        &[&[N(1.0)]],
        "CheckInt32 Int32Sub CompareInt32Ne",
    ),
    (
        "a - 1 ? 1 : 2",
        &[&[N(1.5)]],
        "CheckNumber Float64Sub Float64ToBool",
    ),
    ("a ?? b", &[], "IsNullish"),
    ("typeof a", &[], "Step(step1)"),
    ("a in b", &[], "Step(step1)"),
    ("a instanceof b", &[], "Step(step1)"),
];

const MEMORY: &[Row] = &[
    (
        "a[b]",
        &[&[INTS, N(1.0)]],
        "CheckArray CheckInt32 LoadElement",
    ),
    // The number checks of the sum are in the loads.
    (
        "a[0] + a[1]",
        &[&[DOUBLES]],
        "CheckArray LoadElement LoadElement Float64Add",
    ),
    ("a[b]", &[&[INTS, N(9.0)]], "Step(step1)"),
    ("a[b]", &[&[INTS, S("length")]], "Step(step1)"),
    ("a[b]", &[&[S("abc"), N(1.0)]], "Step(step1)"),
    (
        "a[0]",
        &[&[K(ElementsKind::HoleyInt32, &[Hole])]],
        "Step(step1)",
    ),
    (
        "a[0]",
        &[&[K(ElementsKind::HoleyInt32, &[N(1.0), Hole])]],
        "CheckArray LoadElement",
    ),
    ("a[0] = b", &[&[INTS, N(1.0)]], "CheckArray StoreElement"),
    (
        "a[0] = b",
        &[&[DOUBLES, N(1.0)]],
        "CheckArray CheckNumber StoreElement",
    ),
    (
        "a[9] = b",
        &[&[INTS, N(1.0)]],
        "CheckArray CheckGrows GrowElement",
    ),
    (
        "a[a.length] = b",
        &[&[INTS, N(1.0)]],
        "CheckArray ArrayLength CheckArray CheckGrows GrowElement",
    ),
    // A store has no implicit bits: this one never ran.
    ("a[0] = b", &[], "Step(step1)"),
    ("a.x", &[&[O(&[("x", U)])]], "CheckShape LoadField"),
    (
        "a.z",
        &[&[O(&[("x", U), ("y", U), ("z", U)])]],
        "CheckShape LoadSlotsField",
    ),
    (
        "a.x",
        &[&[O(&[("x", U)])], &[O(&[("x", U), ("y", U)])]],
        "Step(access)",
    ),
    ("a.x", &[&[O(&[("y", U)])]], "Step(access)"),
    ("a.x", &[], "Step(access)"),
    ("a.length", &[&[INTS]], "CheckArray ArrayLength"),
    ("a.x = 1", &[&[O(&[("x", U)])]], "Step(access)"),
];

const REST: &[Row] = &[
    ("id(a)", &[&[U]], "Step(access) CallAny"),
    ("a(...b)", &[], "Step(step1) LeaveT0"),
    ("new a(b)", &[], "CallAny"),
    ("[]", &[], "Step(step1)"),
    ("function() {}", &[], "Step(step1)"),
    ("/x/", &[], "Step(step1)"),
    ("this", &[], ""),
    ("new.target", &[], ""),
    ("delete a.x", &[], "Step(step1)"),
];

#[test]
fn the_nodes_of_each_expression() {
    let mut wrong = String::new();
    for row in NUMBERS.iter().chain(TESTS).chain(MEMORY).chain(REST) {
        let (e, train, want) = *row;
        let src = format!("function f(a, b) {{ return {e}; }}");
        trained(&src, 1, train, |t| {
            let g = t.with(|_| (), graph);
            let have = ops(&g).join(" ");
            if have != want {
                wrong += &format!("{e} after {train:?}: {have}, not {want}\n");
            }
        });
    }
    assert!(wrong.is_empty(), "{wrong}");
}

#[test]
fn the_context_slots() {
    for (src, function, want) in [
        (
            "function g() { var c; function f(a) { return c; } }",
            2,
            "LoadContextSlot",
        ),
        (
            "function g() { let c; function f(a) { return c; } }",
            2,
            "LoadContextSlot CheckNotHole",
        ),
        (
            "function g() { var c; function f(a) { c = a; } }",
            2,
            "StoreContextSlot",
        ),
        (
            "function g() { var c; function h() { var d; function f() { return c + d; } } }",
            3,
            "LoadContextSlot LoadContextSlot CheckInt32 CheckInt32 Int32Add",
        ),
    ] {
        trained(src, function, &[], |t| {
            let g = t.with(|_| (), graph);
            assert_eq!(ops(&g).join(" "), want, "{src}\n{g}");
        });
    }
    // Three contexts out is a step.
    let far = "function g() { var c; function h() { var d; function i() { var e; function j() { var k; return () => c + d + e + k; } } } }";
    trained(far, 5, &[], |t| {
        let g = t.with(|_| (), graph);
        let steps = ops(&g).iter().filter(|s| *s == "Step(access)").count();
        let loads = ops(&g).iter().filter(|s| *s == "LoadContextSlot").count();
        assert_eq!((steps, loads), (1, 3), "{g}");
    });
}

#[test]
fn the_control_flow() {
    for (body, want) in [
        ("throw a;", "LeaveT0"),
        (
            "switch (a) { case 1: return 1; case 2: return 2; case 3: return 3; case 4: return 4; case 5: return 5; case 6: return b; case 7: return 7; }",
            "",
        ),
        ("for (var x of a) b = x;", ""),
        ("for (var x in a) b = x;", ""),
        ("try { a(); } catch (e) { b = e; }", ""),
        ("try { a(); } finally { b(); }", ""),
        ("debugger;", "LeaveT0"),
        ("for (;;) { if (a) break; }", "Truthy"),
        ("while (b) b = b - 1;", ""),
        // The second round knows that the counter is an int32.
        (
            "var i = 4; while (i) i = i - 1;",
            "CompareInt32Ne Int32SubIn",
        ),
        (
            "l: for (;;) { for (;;) { if (a === 1) break l; if (b === 1) continue l; b = 1; } }",
            "",
        ),
        ("with (a) b = 1;", ""),
        ("let x = 1; { let x = 2; b = () => x; }", ""),
    ] {
        let src = format!("function f(a, b) {{ {body} }}");
        trained(&src, 1, &[], |t| {
            let g = t.with(|_| (), graph);
            if !want.is_empty() {
                assert_eq!(ops(&g).join(" "), want, "{src}\n{g}");
            }
        });
    }
}

/// The functions that T2 does not take.
#[test]
fn the_refusals() {
    let f = LAYOUT.function;
    let of = |flags: u32| {
        let src = "function f(a) { return a; }";
        trained(src, 1, &[], |t| {
            t.with(|req| req.flags = flags, |req| rules::check(req).err())
        })
    };
    assert_eq!(of(0), None);
    assert_eq!(of(f.flag_generator), Some(Refusal::Generator));
    assert_eq!(of(f.flag_async_generator), Some(Refusal::Generator));
    assert_eq!(of(f.flag_async), Some(Refusal::Async));
    let mapped = "function f(a) { return arguments; }";
    trained(mapped, 1, &[], |t| {
        t.with(
            |_| (),
            |req| assert_eq!(cfg::build(req).err(), Some(Refusal::MappedArguments)),
        );
    });
    // The arguments object of a strict function is a copy: a step.
    let copy = "'use strict'; function f(a) { return arguments; }";
    trained(copy, 1, &[], |t| {
        let g = t.with(|_| (), graph);
        assert_eq!(ops(&g).join(" "), "Step(step1)", "{g}");
    });
}

/// Rule B3 of the builder: with a policy that does not leave, or at an exited slot, there is no guard.
#[test]
fn no_guard_where_the_table_says_no() {
    let src =
        "function f(a, b) { for (var i = 0; i < b; i++) a[i] = a[i] * 0.5 + b; return a.length; }";
    let train: &[&[A]] = &[&[DOUBLES, N(3.0)]];
    trained(src, 1, train, |t| {
        let guards = |g: &Graph| g.guards().len();
        assert!(guards(&t.with(|_| (), graph)) > 4);
        let generic = GuardTable {
            runtime: Policy::Generic,
            ..GuardTable::JIT
        };
        let g = t.with(|req| req.guards = generic, graph);
        // The counter of the loop is an int32 for certain, but its sum may be none: also a step.
        assert_eq!(guards(&g), 0, "{g}");
        let slots: Vec<u32> = (0..20).collect();
        let g = t.with(
            |_| (),
            |req| {
                graph(&CompileRequest {
                    exited: &slots,
                    ..*req
                })
            },
        );
        assert_eq!(guards(&g), 0, "{g}");
        // The same by the flag in the record of one slot.
        let compare = |facts: &ep9_facts::FactSnapshot| {
            (0..20).find(|&s| matches!(facts.get(1, s), Some(SlotFacts::CompareOp(_))))
        };
        let g = t.with(
            |_| (),
            |req| {
                let mut facts = req.facts.clone();
                let slot = compare(&facts).expect("a site");
                let fact = facts.get(1, slot).cloned().expect("its record");
                let meta = RecordMeta {
                    flags: RecordFlags::EXITED,
                    ..RecordMeta::default()
                };
                facts.insert_with(1, slot, fact, meta).expect("the record");
                graph(&CompileRequest {
                    facts: &facts,
                    ..*req
                })
            },
        );
        let has = |g: &Graph, name: &str| ops(g).iter().any(|o| o == name);
        assert!(has(&g, "Step(number)") && has(&g, "LoadElement"), "{g}");
    });
}
