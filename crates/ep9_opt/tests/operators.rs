//! The operators at the edges of int32 and double: overflow, -0, NaN, shifts by 32, a divisor of 0
//! and of -1, the least int32, the uint32 results of `>>>`.
//!
//! | Test | About |
//! |---|---|
//! | `the_results_of_js` | written results: the small T0 (`common/t0.rs`) and the graph must both give them |
//! | `the_opcodes_with_an_operand_in_the_code` | `AddSmi` to `ShiftRightLogicalSmi` in bytecode made by hand, also with the operands that the front end does not emit yet |
//! | `what_the_smi_forms_become` | which of them leave, and which can not |

mod common;

use common::V;
use common::check::{A, A::*, Trained, trained, trained_unit};
use common::t0::Out;
use ep9_bytecode::{
    CodeKind, FeedbackSlotKind, FunctionBuilder, FunctionId, FunctionMeta, Opcode, UnitBuilder,
    UnitOptions, VerifiedUnit,
};
use ep9_opt::ir::eval::{Args, End, NoHost, Options, run};
use ep9_opt::ir::{Graph, Int32Op, Op};

const MAX: f64 = 2_147_483_647.0;
const MIN: f64 = -2_147_483_648.0;
const INF: f64 = f64::INFINITY;
const NAN: f64 = f64::NAN;
/// 2^32.
const TWO32: f64 = 4_294_967_296.0;

/// `a <op> b` and its result.
const BINARY: &[(&str, f64, f64, f64)] = &[
    ("+", MAX, 1.0, 2_147_483_648.0),
    ("+", MIN, -1.0, -2_147_483_649.0),
    ("+", 0.0, -0.0, 0.0),
    ("+", -0.0, -0.0, -0.0),
    ("+", INF, -INF, NAN),
    ("-", MIN, 1.0, -2_147_483_649.0),
    ("-", MAX, -1.0, 2_147_483_648.0),
    ("-", 0.0, 0.0, 0.0),
    ("-", -0.0, 0.0, -0.0),
    ("-", INF, INF, NAN),
    ("*", 0.0, -5.0, -0.0),
    ("*", -5.0, 0.0, -0.0),
    ("*", -0.0, -5.0, 0.0),
    ("*", 65_536.0, 65_536.0, TWO32),
    ("*", 46_341.0, 46_341.0, 2_147_488_281.0),
    ("*", MIN, -1.0, 2_147_483_648.0),
    ("*", MAX, MAX, 4_611_686_014_132_420_609.0),
    ("*", INF, 0.0, NAN),
    ("/", MIN, -1.0, 2_147_483_648.0),
    ("/", 0.0, -3.0, -0.0),
    ("/", 0.0, 3.0, 0.0),
    ("/", 6.0, -3.0, -2.0),
    ("/", 7.0, 2.0, 3.5),
    ("/", 1.0, 0.0, INF),
    ("/", -1.0, 0.0, -INF),
    ("/", 1.0, -0.0, -INF),
    ("/", 0.0, 0.0, NAN),
    ("%", 5.0, 0.0, NAN),
    ("%", 5.0, -1.0, 0.0),
    ("%", -5.0, -1.0, -0.0),
    ("%", MIN, -1.0, -0.0),
    ("%", MIN, 1.0, -0.0),
    ("%", -4.0, 2.0, -0.0),
    ("%", -5.0, 3.0, -2.0),
    ("%", 5.0, -3.0, 2.0),
    ("%", 5.0, MIN, 5.0),
    ("%", MIN, MIN, -0.0),
    ("%", 5.5, 2.0, 1.5),
    ("%", 5.0, INF, 5.0),
    ("%", INF, 5.0, NAN),
    ("%", -0.0, 5.0, -0.0),
    ("|", -0.0, 0.0, 0.0),
    ("|", NAN, 0.0, 0.0),
    ("|", INF, 0.0, 0.0),
    ("|", 2_147_483_648.0, 0.0, MIN),
    ("|", 4_294_967_295.0, 0.0, -1.0),
    ("|", TWO32 + 5.0, 0.0, 5.0),
    ("|", -1.5, 0.0, -1.0),
    ("|", 1e19, 0.0, -1_981_284_352.0),
    ("|", -1e19, 0.0, 1_981_284_352.0),
    ("&", -1.0, TWO32 - 1.0, -1.0),
    ("&", MIN, MAX, 0.0),
    ("^", MIN, -1.0, MAX),
    ("^", 5.5, 5.0, 0.0),
    ("<<", 1.0, 31.0, MIN),
    ("<<", 1.0, 32.0, 1.0),
    ("<<", 3.0, 33.0, 6.0),
    ("<<", 1.0, -1.0, MIN),
    ("<<", 1_073_741_824.0, 1.0, MIN),
    (">>", -8.0, 33.0, -4.0),
    (">>", MIN, 31.0, -1.0),
    (">>", MIN, 32.0, MIN),
    (">>", TWO32 - 1.0, 1.0, -1.0),
    (">>>", -1.0, 0.0, 4_294_967_295.0),
    (">>>", -1.0, 32.0, 4_294_967_295.0),
    (">>>", -1.0, 1.0, MAX),
    (">>>", -1.0, 31.0, 1.0),
    (">>>", -1.0, 33.0, MAX),
    (">>>", MIN, 0.0, 2_147_483_648.0),
    (">>>", MAX, 0.0, MAX),
    (">>>", 0.0, 0.0, 0.0),
    (">>>", -0.5, 0.0, 0.0),
    (">>>", TWO32 - 1.0, 0.0, 4_294_967_295.0),
    (">>>", NAN, 0.0, 0.0),
];

/// An expression of `a` and its result.
const UNARY: &[(&str, f64, f64)] = &[
    ("-a", 0.0, -0.0),
    ("-a", -0.0, 0.0),
    ("-a", MIN, 2_147_483_648.0),
    ("-a", 5.0, -5.0),
    ("-(-a)", MIN, MIN),
    ("~a", -1.0, 0.0),
    ("~a", MAX, MIN),
    ("~a", NAN, -1.0),
    ("~a", 4_294_967_295.0, 0.0),
    ("++a", MAX, 2_147_483_648.0),
    ("--a", MIN, -2_147_483_649.0),
    ("++a", -1.0, 0.0),
    ("--a", 0.0, -1.0),
    ("a++", -0.0, -0.0),
    ("+a", -0.0, -0.0),
];

/// What the sites saw: nothing, int32, an int32 pair whose result is no int32, doubles, a string.
const TRAINING: &[&[&[A]]] = &[
    &[],
    &[&[N(8.0), N(2.0)]],
    &[&[N(MIN), N(-1.0)], &[N(MAX), N(MAX)], &[N(-1.0), N(0.0)]],
    &[&[N(0.5), N(1.5)]],
    &[&[S("a"), N(1.0)]],
];

/// T0 and the graph give `want`: the graph as it is, with each guard made to fail, and with no guard.
fn gives(t: &Trained<'_>, args: &[A], want: f64) {
    let right = t.right(args);
    let text = |d: f64| {
        if d == 0.0 && d.is_sign_negative() {
            "-0".into()
        } else {
            format!("{d}")
        }
    };
    assert_eq!(right.end.0, Out::Return(text(want)), "{} {args:?}", t.src);
    t.check(&[args]);
}

#[test]
fn the_results_of_js() {
    for (i, &(op, a, b, want)) in BINARY.iter().enumerate() {
        for train in TRAINING {
            let vars = format!("function f(a, b) {{ return a {op} b; }}");
            trained(&vars, 1, train, |t| gives(t, &[N(a), N(b)], want));
        }
        // The same with constants in the code.
        let text = |d: f64| match d {
            d if d.is_nan() => "NaN".to_string(),
            d if d.is_infinite() => format!("({}Infinity)", if d < 0.0 { "-" } else { "" }),
            d if d == 0.0 && d.is_sign_negative() => "(-0)".into(),
            d => format!("({d})"),
        };
        let train = TRAINING[i % TRAINING.len()];
        let right = format!("function f(a) {{ return a {op} {}; }}", text(b));
        trained(&right, 1, train, |t| gives(t, &[N(a)], want));
        let left = format!("function f(a, b) {{ return {} {op} b; }}", text(a));
        trained(&left, 1, train, |t| gives(t, &[N(a), N(b)], want));
    }
    for &(e, a, want) in UNARY {
        for train in TRAINING {
            let src = format!("function f(a) {{ return {e}; }}");
            trained(&src, 1, train, |t| gives(t, &[N(a)], want));
        }
    }
}

const SMI: [Opcode; 11] = [
    Opcode::AddSmi,
    Opcode::SubSmi,
    Opcode::MulSmi,
    Opcode::DivSmi,
    Opcode::ModSmi,
    Opcode::BitwiseOrSmi,
    Opcode::BitwiseXorSmi,
    Opcode::BitwiseAndSmi,
    Opcode::ShiftLeftSmi,
    Opcode::ShiftRightSmi,
    Opcode::ShiftRightLogicalSmi,
];

/// A unit with one function of one parameter: `Ldar a0 ; <op> k ; Return`.
fn smi_unit(op: Opcode, k: i32) -> VerifiedUnit {
    let options = UnitOptions {
        code_kind: CodeKind::Script,
        strict: false,
        typescript: None,
        engine_build_id: [0; 16],
        embed_source: false,
    };
    let mut unit = UnitBuilder::new("f", options);
    let mut meta = FunctionMeta::entry(CodeKind::Script, false, 1);
    let mut entry = FunctionBuilder::new(meta.clone());
    entry.set_statement_position(0);
    entry.lda_undefined().return_();
    unit.set_function(FunctionId(0), entry.finish().expect("the entry"));
    meta.kind = ep9_bytecode::FunctionKind::Normal;
    meta.parent = Some(FunctionId(0));
    meta.parameter_count = 1;
    let mut b = FunctionBuilder::new(meta);
    let slot = b.feedback_slot(FeedbackSlotKind::BinaryOp);
    b.set_statement_position(0);
    let a = b.parameter(0);
    b.ldar(a);
    match op {
        Opcode::AddSmi => b.add_smi(k, slot),
        Opcode::SubSmi => b.sub_smi(k, slot),
        Opcode::MulSmi => b.mul_smi(k, slot),
        Opcode::DivSmi => b.div_smi(k, slot),
        Opcode::ModSmi => b.mod_smi(k, slot),
        Opcode::BitwiseOrSmi => b.bitwise_or_smi(k, slot),
        Opcode::BitwiseXorSmi => b.bitwise_xor_smi(k, slot),
        Opcode::BitwiseAndSmi => b.bitwise_and_smi(k, slot),
        Opcode::ShiftLeftSmi => b.shift_left_smi(k, slot),
        Opcode::ShiftRightSmi => b.shift_right_smi(k, slot),
        _ => b.shift_right_logical_smi(k, slot),
    };
    b.return_();
    unit.set_function(FunctionId(1), b.finish().expect("the function"));
    unit.finish().expect("a unit")
}

/// The operator of an opcode in [`BINARY`].
fn sign(op: Opcode) -> &'static str {
    let i = SMI.iter().position(|&o| o == op).expect("a Smi opcode");
    ["+", "-", "*", "/", "%", "|", "^", "&", "<<", ">>", ">>>"][i]
}

#[test]
fn the_opcodes_with_an_operand_in_the_code() {
    const OPERANDS: [i32; 15] = [
        0,
        1,
        -1,
        2,
        -2,
        3,
        7,
        31,
        32,
        33,
        -31,
        -32,
        255,
        i32::MAX,
        i32::MIN,
    ];
    const LEFT: [f64; 20] = [
        0.0,
        -0.0,
        1.0,
        -1.0,
        2.0,
        -2.0,
        5.0,
        -7.0,
        32.0,
        0.5,
        -1.5,
        65_536.0,
        MAX,
        MIN,
        -MAX,
        2_147_483_648.0,
        4_294_967_295.0,
        -1e19,
        INF,
        NAN,
    ];
    let mut written = 0;
    for op in SMI {
        for k in OPERANDS {
            let unit = smi_unit(op, k);
            let name = format!("{op:?} {k}");
            for train in TRAINING {
                trained_unit(&name, &unit, 1, train, |t| {
                    let (g, passed) = t.graph();
                    for a in LEFT
                        .map(N)
                        .into_iter()
                        .chain([U, Null, B(true), S("3"), O(&[])])
                    {
                        t.same(&g, &passed.sync, &t.right(&[a]), None, &String::new);
                    }
                    for &(o, a, b, want) in BINARY {
                        if o == sign(op) && b == f64::from(k) && (b != 0.0 || b.is_sign_positive())
                        {
                            gives(t, &[N(a)], want);
                            written += 1;
                        }
                    }
                });
            }
        }
    }
    assert!(written > 150, "{written} written results");
}

/// An opcode, its operand, the int32 op of its graph, and what that gives for an int32: `None` is an
/// exit.
type SmiRow = (Opcode, i32, Int32Op, &'static [(f64, Option<f64>)]);

#[test]
fn what_the_smi_forms_become() {
    let rows: &[SmiRow] = &[
        (
            Opcode::DivSmi,
            -1,
            Int32Op::Div,
            &[
                (6.0, Some(-6.0)),
                (-6.0, Some(6.0)),
                (0.0, None),
                (MIN, None),
                (MAX, Some(-MAX)),
            ],
        ),
        (
            Opcode::DivSmi,
            2,
            Int32Op::Div,
            &[
                (6.0, Some(3.0)),
                (0.0, Some(0.0)),
                (7.0, None),
                (MIN, Some(-1_073_741_824.0)),
            ],
        ),
        (Opcode::DivSmi, 0, Int32Op::Div, &[(6.0, None), (0.0, None)]),
        (
            Opcode::ModSmi,
            -1,
            Int32Op::Mod,
            &[
                (6.0, Some(0.0)),
                (0.0, Some(0.0)),
                (-6.0, None),
                (MIN, None),
                (MAX, Some(0.0)),
            ],
        ),
        (
            Opcode::ModSmi,
            4,
            Int32Op::Mod,
            &[
                (6.0, Some(2.0)),
                (-6.0, Some(-2.0)),
                (-8.0, None),
                (8.0, Some(0.0)),
            ],
        ),
        (Opcode::ModSmi, 0, Int32Op::Mod, &[(6.0, None), (0.0, None)]),
        (
            Opcode::MulSmi,
            -1,
            Int32Op::Mul,
            &[(6.0, Some(-6.0)), (0.0, None), (MIN, None)],
        ),
        (
            Opcode::ShiftRightLogicalSmi,
            32,
            Int32Op::Shr,
            &[(6.0, Some(6.0)), (-1.0, None)],
        ),
        // The mask in place of a guard.
        (
            Opcode::ShiftRightLogicalSmi,
            1,
            Int32Op::And,
            &[(6.0, Some(3.0)), (-1.0, Some(MAX))],
        ),
        (
            Opcode::ShiftLeftSmi,
            32,
            Int32Op::Shl,
            &[(6.0, Some(6.0)), (MIN, Some(MIN))],
        ),
    ];
    let one = |g: &Graph, a: f64| {
        let args = Args {
            receiver: V.undefined,
            params: vec![V.number(a)],
        };
        run(g, &args, &mut NoHost, Options::default()).expect("a result")
    };
    for &(op, k, int, results) in rows {
        let unit = smi_unit(op, k);
        // A slot with no bit means "int32 or never ran".
        trained_unit(&format!("{op:?} {k}"), &unit, 1, &[], |t| {
            let g = t.graph().0;
            let has = g.order().any(|n| g.node(n).op == Op::Int32(int));
            assert!(has, "{}\n{g}", t.src);
            for &(a, want) in results {
                match (one(&g, a), want) {
                    (End::Return(v), Some(want)) => {
                        assert_eq!(v, V.number(want), "{} {a}\n{g}", t.src);
                    }
                    (End::Exit { bc: 2, .. }, None) => {}
                    (end, want) => panic!("{} {a}: {end:?}, not {want:?}\n{g}", t.src),
                }
            }
        });
    }
}
