//! JS source to JS result with no VM: source, bytecode, facts, `cfg`, `build`, the passes, and then the
//! evaluator with the sync plan. The facts are written here, so a row can also have facts that no run
//! of the function gives; `build.rs` has the facts of real runs.

mod common;

use common::*;
use ep9_bytecode::FeedbackSlotKind;
use ep9_facts::{BinaryHint, CompareHint, FactSnapshot, SlotFacts};
use ep9_opt::ir::eval::{Args, End, NoHost, Options, run};
use ep9_opt::{Refusal, cfg, pass};

/// The facts of a function that saw these inputs at each arithmetic and compare site.
fn numbers(function: u32, kinds: &[FeedbackSlotKind], double: bool) -> FactSnapshot {
    let mut facts = no_facts();
    let (mut binary, mut compare) = (BinaryHint::INT32, CompareHint::INT32);
    if double {
        binary |= BinaryHint::NUMBER;
        compare |= CompareHint::NUMBER;
    }
    for (slot, kind) in kinds.iter().enumerate() {
        let fact = match kind {
            FeedbackSlotKind::BinaryOp => SlotFacts::BinaryOp(binary),
            FeedbackSlotKind::CompareOp => SlotFacts::CompareOp(compare),
            _ => continue,
        };
        facts
            .insert(function, slot as u32, fact)
            .expect("a good fact");
    }
    facts
}

/// Function 1 of `src` with `params`, run by the evaluator with a poisoned frame.
fn front(src: &str, double: bool, params: &[f64]) -> Result<End, Refusal> {
    let unit = unit(src);
    let f = &unit.unit().functions[1];
    let facts = numbers(1, &f.feedback_slots, double);
    let mut req = request(1, f, &facts);
    req.force = true;
    let cfg = cfg::build(&req)?;
    let mut g = ep9_opt::build::build(&req, &cfg)?;
    let passed = pass::run(&mut g, &req)?;
    let args = Args {
        receiver: V.undefined,
        params: params.iter().map(|&d| V.number(d)).collect(),
    };
    let options = Options {
        poison: true,
        sync: Some(&passed.sync),
        ..Options::default()
    };
    let end = run(&g, &args, &mut NoHost, options);
    Ok(end.unwrap_or_else(|e| panic!("{src}: {e:?}\n{g}")))
}

/// Source, double facts, arguments, and the result; `None`: a guard leaves.
type Row = (&'static str, bool, &'static [f64], Option<f64>);

const SUM: &str = "function f(n) { var s = 0; for (var i = 0; i < n; i++) s = s + i; return s; }";
const HALF: &str = "function f(n, x) { for (var i = 0; i < n; i++) x = x * 0.5; return x; }";
const FIB: &str = "function f(n) { var a = 0, b = 1; while (n > 0) { var t = a + b; a = b; b = t; n = n - 1; } return a; }";
const NEST: &str = "function f(n) { var s = 0; for (var i = 0; i < n; i++) for (var j = i; j < n; j++) { if (j === 3) continue; s = s + (i ^ j); } return s; }";
const ABS: &str = "function f(x) { if (x < 0) return -x; return x; }";
const HASH: &str =
    "function f(n) { var h = 17; for (var i = 0; i < n; i++) h = (h << 5) - h + i | 0; return h; }";
const MOD: &str = "function f(a, b) { return a % b; }";
const DIV: &str = "function f(a, b) { return a / b; }";
const SHR: &str = "function f(a) { return a >>> 1; }";
const OR: &str = "function f(a) { return a | 0; }";

const ROWS: &[Row] = &[
    (SUM, false, &[10.0], Some(45.0)),
    (SUM, false, &[-1.0], Some(0.0)),
    (SUM, false, &[70_000.0], None),
    (SUM, true, &[70_000.0], Some(2_449_965_000.0)),
    (HALF, true, &[3.0, 1.0], Some(0.125)),
    (HALF, true, &[0.0, 7.0], Some(7.0)),
    (FIB, false, &[40.0], Some(102_334_155.0)),
    (FIB, false, &[60.0], None),
    (FIB, true, &[60.0], Some(1_548_008_755_920.0)),
    // The pairs i <= j < 5 with no j = 3: (0,1) 1, (0,2) 2, (0,4) 4, (1,2) 3, (1,4) 5, (2,4) 6, (3,4) 7.
    (NEST, false, &[5.0], Some(28.0)),
    (ABS, false, &[-5.0], Some(5.0)),
    (ABS, false, &[2_147_483_647.0], Some(2_147_483_647.0)),
    (ABS, false, &[-2_147_483_648.0], None),
    (ABS, true, &[-2_147_483_648.0], Some(2_147_483_648.0)),
    // 17 * 31 = 527 ; 527 * 31 + 1 = 16338 ; 16338 * 31 + 2 = 506480.
    (HASH, true, &[3.0], Some(506_480.0)),
    (MOD, false, &[7.0, 3.0], Some(1.0)),
    (MOD, false, &[-7.0, 7.0], None),
    (MOD, false, &[7.0, 0.0], None),
    (DIV, true, &[1.0, 4.0], Some(0.25)),
    (DIV, true, &[1.0, 0.0], Some(f64::INFINITY)),
    (SHR, true, &[-2.0], Some(2_147_483_647.0)),
    (OR, true, &[-1.5], Some(-1.0)),
    (OR, true, &[4_294_967_297.0], Some(1.0)),
];

#[test]
fn js_results() {
    for (src, double, params, want) in ROWS {
        match (front(src, *double, params), want) {
            (Ok(End::Return(v)), Some(want)) => {
                assert_eq!(v, V.number(*want), "{src} {params:?}");
            }
            (Ok(End::Exit { .. }), None) => {}
            (end, want) => panic!("{src} {params:?}: {end:?}, not {want:?}"),
        }
    }
}
