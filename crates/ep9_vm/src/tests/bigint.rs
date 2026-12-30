//! BigInt value tests (spec-temporal B2; design §2.1-§2.3): the BIGINT cell (kind 9), the
//! conversions and operators of `conv.rs` on BigInts (each §2.3 row, both operand orders),
//! `===` of two equal cells in T0, `typeof`, the unary operators, Map keys by value, the size
//! and string-length limits, the not-implemented error with no builtin table, and a BigInt
//! held only by a register across collections (GC stress), and the interrupt polls of long
//! BigInt work (MC-SPEC-BIGPOLL). JS-level tests with the builtins are in
//! `crates/ep9_builtins/tests/bigint.rs`.

use ep9_bytecode::{BigIntConst, FeedbackSlotKind, Register, TypeOfLiteral, VerifiedUnit};

use super::{Asm, config, isolate, ok, on_big_stack, run_all, unit};
use crate::abi::ObjectClass;
use crate::atoms;
use crate::bigint;
use crate::conv::{self, BinOp, CompareOp, Numeric};
use crate::frame::{FALSE, NULL, TRUE, UNDEFINED};
use crate::interp::Cx;
use crate::kinds;
use crate::object;
use crate::ordered_table::{self as table, MAP_WIDTH};
use crate::property;
use crate::runtime::{Atom, Root, Runtime};
use crate::{Dispatch, string};

// ---- helpers --------------------------------------------------------------------------------

/// Runs `f` with the interpreter context of a fresh isolate with no builtin table, then
/// collects and verifies the heap. `stress`: a collection before every allocation.
fn with_cx<R>(stress: bool, f: impl FnOnce(&mut Cx) -> R + Send + 'static) -> R
where
    R: Send + 'static,
{
    on_big_stack(move || {
        let mut iso = isolate(config(Dispatch::DEFAULT, stress));
        let r = f(&mut iso.cx);
        iso.collect_garbage();
        iso.verify_heap().unwrap();
        r
    })
}

/// A BIGINT cell from a StringIntegerLiteral.
fn big(cx: &mut Cx, s: &str) -> u64 {
    let b = ep9_bigint::parse_literal(s.as_bytes(), &mut || true)
        .unwrap()
        .unwrap();
    bigint::alloc(cx.rt(), &b)
}

fn s(cx: &mut Cx, text: &str) -> u64 {
    object::new_string(cx.rt(), text)
}

/// ToString of `v` as Rust text.
fn text(cx: &mut Cx, v: u64) -> String {
    conv::to_rust_string(cx, v).unwrap()
}

/// The pending exception as "Name: message".
fn err(cx: &mut Cx) -> String {
    let rt = cx.rt();
    let e = rt.take_pending();
    let name = property::get(cx, e, atoms::intern_str(rt, "name")).unwrap();
    let msg = property::get(cx, e, atoms::intern_str(rt, "message")).unwrap();
    format!(
        "{}: {}",
        string::to_rust_string(name),
        string::to_rust_string(msg)
    )
}

fn num(d: f64) -> u64 {
    conv::num(d)
}

// ---- the cell -------------------------------------------------------------------------------

#[test]
fn the_cell_is_kind_9_with_shape_id_0_and_the_digits() {
    with_cx(true, |cx| {
        let b = big(cx, "-340282366920938463463374607431768211457"); // -(2^128 + 1)
        assert!(kinds::is_bigint(b));
        assert!(!kinds::is_object(b) && !kinds::is_string(b) && !kinds::is_symbol(b));
        let c = object::cell(b);
        // SAFETY: `b` is a live cell of this isolate.
        let h = unsafe { c.header() };
        assert_eq!(h.kind(), 9);
        assert_eq!(h.shape_id().get(), 0);
        assert_eq!(h.flags(), 0);
        // SAFETY: a BIGINT cell has the +8 word and 3 digits.
        let (w, d) = unsafe {
            (
                c.field::<u32>(bigint::bf::LEN).read(),
                core::slice::from_raw_parts(c.field::<u64>(bigint::bf::DATA), 3).to_vec(),
            )
        };
        assert_eq!(w, 3 | bigint::bf::SIGN);
        assert_eq!(d, [1, 0, 1]);
        // SAFETY: `c` is a live cell of this heap.
        assert_eq!(unsafe { cx.rt().heap.cell_size(c) }, 16 + 24);
        let z = big(cx, "-0");
        assert!(bigint::is_zero(z));
        // SAFETY: `z` is a live BIGINT cell; +8 is inside its 16-byte size.
        let w = unsafe { object::cell(z).field::<u32>(bigint::bf::LEN).read() };
        assert_eq!(w, 0);
        assert_eq!(
            conv::describe(b),
            "-340282366920938463463374607431768211457n"
        );
    });
}

// ---- conversions (§7.1) ---------------------------------------------------------------------

#[test]
fn conversions() {
    with_cx(true, |cx| {
        let rt: &Runtime = cx.rt();
        let zero = big(cx, "0");
        let one = big(cx, "1");
        let neg = big(cx, "-123");
        assert_eq!(conv::type_of(one), Atom::Bigint);
        assert!(!conv::to_boolean(zero));
        assert!(conv::to_boolean(one));
        assert!(conv::to_boolean(neg));
        assert!(conv::to_number(cx, one).is_err());
        assert_eq!(
            err(cx),
            "TypeError: Cannot convert a BigInt value to a number"
        );
        assert_eq!(conv::to_numeric(cx, one).unwrap(), Numeric::BigInt(one));
        assert_eq!(text(cx, neg), "-123");
        assert_eq!(text(cx, zero), "0");
        // ToPropertyKey: o[1n] is o["1"].
        let k = conv::to_property_key(cx, one).unwrap();
        assert_eq!(k, atoms::intern_str(rt, "1"));
        // Int32 conversions go through ToNumber: TypeError.
        assert!(conv::to_int32_of(cx, one).is_err());
        assert_eq!(
            err(cx),
            "TypeError: Cannot convert a BigInt value to a number"
        );
        assert_eq!(crate::key::key_text(rt, one), "1n");
    });
}

/// With no builtin table there is no %BigInt.prototype%: ToObject and a property access
/// throw "not implemented", never use undefined as a prototype.
#[test]
fn no_builtin_table_gives_not_implemented() {
    with_cx(false, |cx| {
        let one = big(cx, "1");
        assert!(conv::to_object(cx, one).is_err());
        assert_eq!(
            err(cx),
            "Error: not implemented in ep9 v0: BigInt.prototype"
        );
        let key = atoms::intern_str(cx.rt(), "toString");
        assert!(property::get(cx, one, key).is_err());
        assert_eq!(
            err(cx),
            "Error: not implemented in ep9 v0: BigInt.prototype"
        );
    });
}

// ---- operators (§6.1.6.2, §13.15.3) ---------------------------------------------------------

#[test]
fn binary_operators() {
    with_cx(true, |cx| {
        let cases: &[(BinOp, &str, &str, &str)] = &[
            (BinOp::Add, "7", "-2", "5"),
            (BinOp::Sub, "7", "-2", "9"),
            (BinOp::Mul, "-7", "2", "-14"),
            (BinOp::Div, "-7", "2", "-3"),
            (BinOp::Mod, "-7", "2", "-1"),
            (BinOp::Mod, "7", "-2", "1"),
            (BinOp::Exp, "-3", "3", "-27"),
            (BinOp::Exp, "0", "0", "1"),
            (BinOp::BitAnd, "-5", "3", "3"),
            (BinOp::BitOr, "-5", "3", "-5"),
            (BinOp::BitXor, "-5", "3", "-8"),
            (BinOp::Shl, "-5", "2", "-20"),
            (BinOp::Shl, "-5", "-1", "-3"),
            (BinOp::Sar, "-5", "1", "-3"),
            (BinOp::Sar, "5", "-2", "20"),
            (BinOp::Exp, "2", "64", "18446744073709551616"),
        ];
        for &(op, a, b, want) in cases {
            let (x, y) = (big(cx, a), big(cx, b));
            let r = conv::binary(cx, op, x, y).unwrap();
            assert!(kinds::is_bigint(r), "{op:?}");
            assert_eq!(text(cx, r), want, "{a} {op:?} {b}");
        }
        let one = big(cx, "1");
        let zero = big(cx, "0");
        let errors: &[(BinOp, u64, u64, &str)] = &[
            (
                BinOp::Shr,
                one,
                one,
                "TypeError: BigInts have no unsigned right shift, use >> instead",
            ),
            (BinOp::Div, one, zero, "RangeError: Division by zero"),
            (BinOp::Mod, one, zero, "RangeError: Division by zero"),
            (
                BinOp::Add,
                one,
                num(1.0),
                "TypeError: Cannot mix BigInt and other types, use explicit conversions",
            ),
            (
                BinOp::Mul,
                num(1.0),
                one,
                "TypeError: Cannot mix BigInt and other types, use explicit conversions",
            ),
            (
                BinOp::Sub,
                one,
                UNDEFINED,
                "TypeError: Cannot mix BigInt and other types, use explicit conversions",
            ),
            (
                BinOp::BitOr,
                TRUE,
                one,
                "TypeError: Cannot mix BigInt and other types, use explicit conversions",
            ),
            (
                BinOp::Shr,
                num(1.0),
                one,
                "TypeError: Cannot mix BigInt and other types, use explicit conversions",
            ),
        ];
        for &(op, a, b, want) in errors {
            assert!(conv::binary(cx, op, a, b).is_err(), "{op:?}");
            assert_eq!(err(cx), want, "{op:?}");
        }
        let m1 = big(cx, "-1");
        assert!(conv::binary(cx, BinOp::Exp, one, m1).is_err());
        assert_eq!(err(cx), "RangeError: Exponent must be non-negative");
        // `+` with a String side concatenates, in both orders.
        let a = s(cx, "a");
        let r = conv::binary(cx, BinOp::Add, one, a).unwrap();
        assert_eq!(text(cx, r), "1a");
        let r = conv::binary(cx, BinOp::Add, a, m1).unwrap();
        assert_eq!(text(cx, r), "a-1");
    });
}

#[test]
fn the_size_and_string_length_limits() {
    with_cx(false, |cx| {
        let one = big(cx, "1");
        let max = big(cx, "1073741824"); // MAX_BITS
        assert!(conv::binary(cx, BinOp::Shl, one, max).is_err());
        assert_eq!(err(cx), "RangeError: Maximum BigInt size exceeded");
        let two = big(cx, "2");
        assert!(conv::binary(cx, BinOp::Exp, two, max).is_err());
        assert_eq!(err(cx), "RangeError: Maximum BigInt size exceeded");
        // (1n << 600000000n).toString(2) has 600,000,001 chars: above MAX_STRING_LENGTH.
        let n = big(cx, "600000000");
        let b = conv::binary(cx, BinOp::Shl, one, n).unwrap();
        assert!(bigint::to_string(cx, b, 2).is_err());
        assert_eq!(err(cx), "RangeError: Invalid string length");
        // Radix 16 of the same value fits (150,000,001 chars) but is not made here; a small
        // value converts in every radix.
        let v = big(cx, "-255");
        let r = bigint::to_string(cx, v, 16).unwrap();
        assert_eq!(string::to_rust_string(r), "-ff");
    });
}

/// The digits of a literal of 2^30 + 1 bits (one above `ep9_bigint::MAX_BITS`; 128 MiB) plus
/// `extra` in its low digit.
fn above_the_limit(extra: u64) -> Vec<u64> {
    let mut d = vec![0u64; 1 << 24];
    d[0] = extra;
    d.push(1);
    d
}

/// H23 "BigInt size": a unit literal above the limit is not checked (`alloc_literal`), so each
/// operation whose result stays above the limit must still refuse it, through the one check of
/// `bigint::from_result`. A literal of exactly the limit passes.
#[test]
fn an_oversized_literal_throws_on_every_operation() {
    with_cx(false, |cx| {
        let rt = cx.rt();
        let x = bigint::alloc_literal(rt, false, &above_the_limit(0));
        assert_eq!(bigint::view(&x).bit_len(), ep9_bigint::MAX_BITS + 1);
        let x2 = bigint::alloc_literal(rt, false, &above_the_limit(1)); // x + 1n
        let zero = big(cx, "0");
        let one = big(cx, "1");
        let too_big = "RangeError: Maximum BigInt size exceeded";
        for (name, op, rhs) in [
            ("x / 1n", BinOp::Div, one),
            ("x >> 0n", BinOp::Sar, zero),
            ("x % (x + 1n)", BinOp::Mod, x2),
        ] {
            assert!(conv::binary(cx, op, x, rhs).is_err(), "{name}");
            assert_eq!(err(cx), too_big, "{name}");
        }
        assert!(bigint::unary(cx, bigint::UnaryOp::Negate, x).is_err(), "-x");
        assert_eq!(err(cx), too_big, "-x");
        for signed in [true, false] {
            assert!(
                bigint::as_n(cx, x, 1 << 31, signed).is_err(),
                "asIntN {signed}"
            );
            assert_eq!(err(cx), too_big, "asIntN {signed}");
        }
        // Exactly MAX_BITS bits: x / 1n is the same value.
        let mut d = vec![0u64; (1 << 24) - 1];
        d.push(1 << 63);
        let rt = cx.rt();
        let m = bigint::alloc_literal(rt, false, &d);
        assert_eq!(bigint::view(&m).bit_len(), ep9_bigint::MAX_BITS);
        let q = conv::binary(cx, BinOp::Div, m, one).unwrap();
        assert_eq!(bigint::view(&q).bit_len(), ep9_bigint::MAX_BITS);
    });
}

/// A unit literal above the limit loads with no throw (the loader cannot throw), `typeof` of
/// it is "bigint", and the first operation on it (`x / 1n`, which does not grow) ends the run
/// with the RangeError. One dispatch, no GC stress (the literal is 128 MiB).
#[test]
fn a_unit_literal_above_the_limit_loads() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        let a = s.b.new_register();
        let kx = s.b.bigint_constant(bigc(&above_the_limit(0), false));
        let k1 = s.b.bigint_constant(bigc(&[1], false));
        let tyof = s.b.feedback_slot(FeedbackSlotKind::TypeOf);
        s.b.lda_constant(kx).star(a);
        s.b.ldar(a).type_of(tyof);
        print(&mut s);
        s.b.lda_constant(k1).div(a, s.bin);
        // No print of the quotient: without the check, its toString runs for minutes.
        s.b.lda_undefined().return_();
        unit("", vec![s.finish()])
    }
    let r = on_big_stack(|| super::run_in(config(Dispatch::DEFAULT, false), make()));
    assert_eq!(r.output, ["bigint"]);
    let e = r.result.expect_err("x / 1n throws");
    assert!(
        e.message
            .contains("RangeError: Maximum BigInt size exceeded"),
        "{e}"
    );
}

#[test]
fn equality() {
    with_cx(true, |cx| {
        let a = big(cx, "18446744073709551616");
        let b = big(cx, "18446744073709551616");
        assert_ne!(a, b, "two cells");
        assert!(conv::strict_equals(a, b));
        assert!(conv::strict_equals(b, a));
        let one = big(cx, "1");
        let neg_one = big(cx, "-1");
        assert!(!conv::strict_equals(one, num(1.0)));
        assert!(!conv::strict_equals(num(1.0), one));
        assert!(!conv::strict_equals(one, neg_one));
        let one_s = s(cx, "1");
        let hex = s(cx, " 0x1 ");
        let bad = s(cx, "1n");
        let empty = s(cx, "");
        let zero = big(cx, "0");
        let p64 = num(18446744073709551616.0);
        // (a, b, a == b); each pair is also tested as (b, a).
        let cases: &[(u64, u64, bool)] = &[
            (a, b, true),
            (one, num(1.0), true),
            (one, num(1.5), false),
            (one, num(f64::NAN), false),
            (one, num(f64::INFINITY), false),
            (a, p64, true),
            (one, one_s, true),
            (one, hex, true),
            (one, bad, false),
            (zero, empty, true),
            (one, TRUE, true),
            (zero, FALSE, true),
            (one, UNDEFINED, false),
            (zero, NULL, false),
            (one, neg_one, false),
        ];
        for &(x, y, want) in cases {
            assert_eq!(
                conv::loose_equals(cx, x, y).unwrap(),
                want,
                "{}",
                conv::describe(y)
            );
            assert_eq!(
                conv::loose_equals(cx, y, x).unwrap(),
                want,
                "{}",
                conv::describe(y)
            );
        }
        // SameValue and SameValueZero follow IsStrictlyEqual for BigInts.
        assert!(property::same_value(a, b));
        assert!(!property::same_value(zero, num(0.0)));
    });
}

#[test]
fn relational() {
    with_cx(true, |cx| {
        let one = big(cx, "1");
        let two = big(cx, "2");
        let p53 = big(cx, "9007199254740993"); // 2^53 + 1, not a double
        let two_s = s(cx, "2");
        let x = s(cx, "x");
        // (a, b, a < b): undefined (None) for NaN and a text that is no StringIntegerLiteral.
        let cases: &[(u64, u64, Option<bool>)] = &[
            (one, two, Some(true)),
            (two, one, Some(false)),
            (one, num(2.0), Some(true)),
            (num(2.0), one, Some(false)),
            (one, num(1.5), Some(true)),
            (num(1.5), two, Some(true)),
            (one, num(1.0), Some(false)),
            (one, num(f64::NAN), None),
            (num(f64::NAN), one, None),
            (one, num(f64::INFINITY), Some(true)),
            (num(f64::NEG_INFINITY), one, Some(true)),
            (num(9007199254740992.0), p53, Some(true)),
            (p53, num(9007199254740992.0), Some(false)),
            (one, two_s, Some(true)),
            (two_s, one, Some(false)),
            (one, x, None),
            (x, one, None),
        ];
        for &(a, b, want) in cases {
            assert_eq!(
                conv::less_than(cx, a, b, true).unwrap(),
                want,
                "{} < {}",
                conv::describe(a),
                conv::describe(b)
            );
        }
        assert!(conv::compare(cx, CompareOp::Le, one, num(1.0)).unwrap());
        assert!(conv::compare(cx, CompareOp::Ge, two_s, two).unwrap());
        assert!(!conv::compare(cx, CompareOp::Gt, one, x).unwrap());
        assert!(!conv::compare(cx, CompareOp::Le, one, x).unwrap());
    });
}

/// Map and Set keys are SameValueZero: two cells with one value are one key, and the hash
/// comes from the value (H12-Q2), not the address.
#[test]
fn map_keys_by_value() {
    with_cx(true, |cx| {
        let rt: &Runtime = cx.rt();
        let o =
            object::new_slot_object(rt, rt.root(Root::ObjectPrototype), ObjectClass::Map.id(), 1);
        let h = rt.heap.new_global(crate::runtime::val(o));
        let t = table::new_empty(rt, MAP_WIDTH, false);
        object::slot_set(rt, o, table::TABLE_SLOT, t);
        let k1 = big(cx, "-123456789012345678901234567890");
        table::set(rt, o, k1, num(1.0)).unwrap();
        let k2 = big(cx, "-123456789012345678901234567890");
        assert_ne!(k1, k2);
        assert_eq!(bigint::hash(k1), bigint::hash(k2));
        let t = table::table_of(o);
        assert_eq!(
            table::lookup(rt, t, k2).map(|i| table::value_at(t, i)),
            Some(num(1.0))
        );
        let k3 = big(cx, "123456789012345678901234567890");
        assert_eq!(table::lookup(rt, t, k3), None);
        assert_eq!(table::lookup(rt, t, num(-1.2345678901234568e29)), None);
        rt.heap.drop_global(h);
    });
}

// ---- T0 (bytecode) --------------------------------------------------------------------------

fn bigc(v: &[u64], neg: bool) -> BigIntConst {
    BigIntConst::new(neg, v)
}

/// `print(acc)` keeping the registers.
fn print(s: &mut Asm) {
    s.print_acc();
}

/// `===` of two BigInt cells with one value takes the cold body (the fast body answered false
/// before B2), `switch` too; `typeof` literal tests; `++`, `--`, `-`, `~` on a BigInt.
#[test]
fn interpreter_ops() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        let (a, b, t): (Register, Register, Register) =
            (s.b.new_register(), s.b.new_register(), s.b.new_register());
        let k1 = s.b.bigint_constant(bigc(&[1], false));
        let k0 = s.b.bigint_constant(bigc(&[], false));
        let tyof = s.b.feedback_slot(FeedbackSlotKind::TypeOf);
        // a = 1n; b = 1n + 0n (a new cell); print(a === b)
        s.b.lda_constant(k1).star(a);
        s.b.lda_constant(k0).add(a, s.bin).star(b);
        s.b.ldar(b).test_equal_strict(a, s.cmp);
        print(&mut s);
        // print(a === 1) and print(a == 1)
        s.b.lda_smi(1).test_equal_strict(a, s.cmp);
        print(&mut s);
        s.b.lda_smi(1).test_equal(a, s.cmp);
        print(&mut s);
        // print(typeof a === "bigint"), print(typeof a)
        s.b.ldar(a).test_type_of(TypeOfLiteral::BigInt);
        print(&mut s);
        s.b.ldar(a).test_type_of(TypeOfLiteral::Object);
        print(&mut s);
        s.b.ldar(a).type_of(tyof);
        print(&mut s);
        // t = a; t++ (ToNumeric, Inc); print(t); print(--t); print(-t); print(~t)
        s.b.ldar(a).to_numeric(s.bin).inc(s.bin).star(t);
        print(&mut s);
        s.b.ldar(t).dec(s.bin);
        print(&mut s);
        s.b.ldar(t).negate(s.bin);
        print(&mut s);
        s.b.ldar(t).bitwise_not(s.bin);
        print(&mut s);
        // print(!0n), print(1n < 2)
        s.b.ldar(b).sub(a, s.bin).to_boolean_logical_not();
        print(&mut s);
        s.b.lda_smi(2).test_less_than(a, s.cmp);
        print(&mut s);
        s.b.lda_undefined().return_();
        unit("", vec![s.finish()])
    }
    let r = run_all(make);
    ok(&r);
    assert_eq!(
        r.output,
        [
            "true", "false", "true", "true", "false", "bigint", "2", "1", "-2", "-3", "true",
            "true"
        ]
    );
}

/// A BigInt that only a register holds survives collections: under GC stress (`run_all`
/// runs every dispatch with a collection before every allocation and the heap verifier)
/// `r = 2n ** 100n`, then 50 allocations, then `print(r)` and `print(r + 1n)`.
#[test]
fn a_bigint_held_only_by_a_register_survives_gc() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        let (r, t) = (s.b.new_register(), s.b.new_register());
        let k2 = s.b.bigint_constant(bigc(&[2], false));
        let k100 = s.b.bigint_constant(bigc(&[100], false));
        let k1 = s.b.bigint_constant(bigc(&[1], false));
        s.b.lda_constant(k2).star(t);
        s.b.lda_constant(k100).exp(t, s.bin).star(r);
        for _ in 0..50 {
            // Garbage: a new object and a new BigInt each time.
            s.b.create_empty_object_literal().star(t);
            s.b.lda_constant(k1).add(r, s.bin).star(t);
        }
        s.b.ldar(r);
        print(&mut s);
        s.b.lda_constant(k1).add(r, s.bin);
        print(&mut s);
        s.b.lda_undefined().return_();
        unit("", vec![s.finish()])
    }
    let r = run_all(make);
    ok(&r);
    assert_eq!(
        r.output,
        [
            "1267650600228229401496703205376",
            "1267650600228229401496703205377"
        ]
    );
}

/// A BigInt literal in an array boilerplate is a real cell (the literal site's BigInt arms
/// went with B2).
#[test]
fn a_bigint_in_an_array_literal() {
    fn make() -> VerifiedUnit {
        let mut s = Asm::script(0);
        let t = s.b.new_register();
        let k = s.b.bigint_constant(bigc(&[5], true));
        let k_arr = s.b.array_boilerplate(vec![Some(k), Some(k)]);
        for _ in 0..3 {
            // Three runs of the site: the cold path, then the recorded shape.
            s.b.create_array_literal(k_arr, s.lit, 1).star(t);
        }
        s.b.lda_smi(1);
        s.b.get_keyed_property(t, s.keyed);
        print(&mut s);
        s.b.lda_undefined().return_();
        unit("", vec![s.finish()])
    }
    let r = run_all(make);
    ok(&r);
    assert_eq!(r.output, ["-5"]);
}

/// H23 "BigInt size" (SPECINT-CODEX-FINAL): a result from a unit literal above the limit that
/// shrinks to at most the limit is a value, not a RangeError (`bigint::from_result` checks the
/// result only): `BigInt.asIntN(0, x)`, `BigInt.asUintN(0, x)`, `asIntN(64, x)`, `x * 0n`,
/// `x & 1n` and `x - x` are 0n.
#[test]
fn an_oversized_literal_gives_a_shrinking_result() {
    with_cx(false, |cx| {
        let rt = cx.rt();
        let x = bigint::alloc_literal(rt, false, &above_the_limit(0));
        assert_eq!(bigint::view(&x).bit_len(), ep9_bigint::MAX_BITS + 1);
        let zero = big(cx, "0");
        let one = big(cx, "1");
        for (bits, signed) in [(0, true), (0, false), (64, true), (64, false)] {
            let r = bigint::as_n(cx, x, bits, signed).unwrap();
            assert_eq!(bigint::view(&r).bit_len(), 0, "as_n({bits}, x) {signed}");
        }
        for (name, op, rhs) in [
            ("x * 0n", BinOp::Mul, zero),
            ("x & 1n", BinOp::BitAnd, one),
            ("x - x", BinOp::Sub, x),
        ] {
            let r = conv::binary(cx, op, x, rhs).unwrap();
            assert_eq!(bigint::view(&r).bit_len(), 0, "{name}");
        }
    });
}

// ---- interrupt polls (MC-SPEC-BIGPOLL; H23 "Interrupt poll") -------------------------------

/// `2^bits - 1` (`bits` one bits).
fn ones(cx: &mut Cx, bits: u64) -> u64 {
    let b = ep9_bigint::as_uint_n(ep9_bigint::from_i64(-1).view(), bits).unwrap();
    bigint::alloc(cx.rt(), &b)
}

#[test]
fn long_bigint_work_takes_one_budget_unit_per_poll_words() {
    with_cx(false, |cx| {
        // 2^20 bits = 16,384 digits = 256 units of 64 digits.
        let x = ones(cx, 1 << 20);
        let units = (1 << 20) / 64 / ep9_bigint::POLL_WORDS as i64;
        cx.budget = 1 << 40;
        let s = bigint::to_string(cx, x, 2).unwrap();
        assert_eq!(string::view(cx, s).len(), 1 << 20);
        assert_eq!((1i64 << 40) - cx.budget, units, "toString(2)");
        // An operator: the operands before (x and 1n: 256 units), the result after (256).
        cx.budget = 1 << 40;
        let one = big(cx, "1");
        conv::binary(cx, BinOp::Add, x, one).unwrap();
        assert_eq!((1i64 << 40) - cx.budget, 2 * units, "x + 1n");
        // Small work takes no unit.
        cx.budget = 1 << 40;
        let y = big(cx, "123456789012345678901234567890");
        conv::binary(cx, BinOp::Mul, y, y).unwrap();
        bigint::to_string(cx, y, 10).unwrap();
        assert_eq!(cx.budget, 1 << 40, "small work");
    });
}

/// The watchdog test of MC-SPEC-BIGPOLL: with a termination requested, a huge toString(2), a
/// long `**`, a long StringToBigInt and an operator on huge values stop at their first poll,
/// with the termination pending (no RangeError), and with only a part of the work done.
#[test]
fn long_bigint_work_stops_on_a_termination() {
    on_big_stack(|| {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        let cx = &mut iso.cx;
        // 2^26 bits: toString(2) would make 67,108,864 chars (16,384 units).
        let x = ones(cx, 1 << 26);
        let three = big(cx, "3");
        let e = big(cx, "600000000");
        let nines = s(cx, &"9".repeat(1 << 20));
        type Op = fn(&mut Cx, u64, u64, u64, u64) -> bool;
        let ops: [(&str, Op); 5] = [
            ("toString(2)", |cx, x, _, _, _| {
                bigint::to_string(cx, x, 2).is_err()
            }),
            ("toString(10)", |cx, x, _, _, _| {
                bigint::to_string(cx, x, 10).is_err()
            }),
            ("3n ** 600000000n", |cx, _, t, e, _| {
                conv::binary(cx, BinOp::Exp, t, e).is_err()
            }),
            ("BigInt(9 x 2^20)", |cx, _, _, _, n| {
                bigint::string_to_big(cx, n).is_err()
            }),
            ("x * x", |cx, x, _, _, _| {
                conv::binary(cx, BinOp::Mul, x, x).is_err()
            }),
        ];
        for (name, op) in ops {
            iso.terminate_handle().terminate();
            let cx = &mut iso.cx;
            cx.budget = 1;
            let t = std::time::Instant::now();
            assert!(op(cx, x, three, e, nines), "{name}");
            // Stopped at the first poll: far below the time of the whole work (seconds).
            assert!(
                t.elapsed() < std::time::Duration::from_secs(2),
                "{name}: {:?}",
                t.elapsed()
            );
            assert!(cx.rt().terminating.get(), "{name}");
            assert_eq!(cx.rt().take_pending(), UNDEFINED, "{name}: no RangeError");
            cx.rt().terminating.set(false);
        }
        // The text scans of StringToBigInt poll too (M7-P0 r1 SPEC-POST-2): the white space
        // trim, the ASCII check and the digit check. Each text is valid or invalid only at its
        // end, so with no poll in the scan it would give a result, not stop.
        let texts = [
            ("spaces then 1", " ".repeat(1 << 20) + "1"),
            ("1 then spaces", "1".to_string() + &" ".repeat(1 << 20)),
            ("zeros", "0".repeat(1 << 20)),
            (
                "digits then a non-ASCII unit",
                "1".repeat(1 << 20) + "\u{100}",
            ),
            ("digits then z", "1".repeat(1 << 20) + "z"),
        ];
        for (name, t) in texts {
            let cx = &mut iso.cx;
            let v = s(cx, &t);
            iso.terminate_handle().terminate();
            let cx = &mut iso.cx;
            cx.budget = 1;
            assert!(bigint::string_to_big(cx, v).is_err(), "{name}");
            assert!(cx.rt().terminating.get(), "{name}");
            assert_eq!(cx.rt().take_pending(), UNDEFINED, "{name}");
            cx.rt().terminating.set(false);
        }
    });
}

/// V8's `BigInt::NoSideEffectsToString` rule: a message never converts a value of more than
/// 100 digits (that would be long work with no poll).
#[test]
fn a_message_names_a_very_large_bigint_without_its_digits() {
    with_cx(false, |cx| {
        let small = ones(cx, 64 * 100);
        assert_eq!(bigint::decimal(small).len(), 1927);
        let large = ones(cx, 64 * 100 + 1);
        assert_eq!(bigint::decimal(large), "<a very large BigInt>");
        assert_eq!(conv::describe(large), "<a very large BigInt>n");
    });
}

// ---- the keyed BigInt hash (M10-P0 HASH-SEED, R20 §7 HB-2) --------------------------------------

/// The cache word of the BigInt `b` (+12; 0 = not computed).
fn cached_hash(b: u64) -> u32 {
    // SAFETY: `b` is a live BIGINT cell; +12 is its hash word (`bigint::bf::HASH`).
    unsafe { object::cell(b).field::<u32>(bigint::bf::HASH).read() }
}

/// HB-2: 2 BigInts whose digits differ by a top-bit flip in 2 adjacent digits. The old hash
/// (FNV-1a over words, `ep9_bigint::hash`) gives them one hash for every seed (the 2 flips
/// cancel). The keyed hash gives them different hashes, and a Map finds each one.
#[test]
fn bigints_with_paired_top_bit_flips_hash_apart() {
    with_cx(true, |cx| {
        let top = 1u64 << 63;
        let (x, y) = (0x0123_4567_89AB_CDEF, 0x7EDC_BA98_7654_3210);
        let a = ep9_bigint::Big {
            neg: false,
            digits: vec![x, y, 5],
        };
        let b = ep9_bigint::Big {
            neg: false,
            digits: vec![x ^ top, y ^ top, 5],
        };
        for seed in [0, 1, 0x5EED, u64::MAX] {
            assert_eq!(
                ep9_bigint::hash(a.view(), seed),
                ep9_bigint::hash(b.view(), seed),
                "the old hash collides for seed {seed}"
            );
        }
        let rt: &Runtime = cx.rt();
        let ka = bigint::alloc(rt, &a);
        let kb = bigint::alloc(rt, &b);
        assert!(!bigint::equals(ka, kb));
        assert_ne!(bigint::hash(ka), bigint::hash(kb));
        let o =
            object::new_slot_object(rt, rt.root(Root::ObjectPrototype), ObjectClass::Map.id(), 1);
        let h = rt.heap.new_global(crate::runtime::val(o));
        let t = table::new_empty(rt, MAP_WIDTH, false);
        object::slot_set(rt, o, table::TABLE_SLOT, t);
        table::set(rt, o, ka, num(1.0)).unwrap();
        table::set(rt, o, kb, num(2.0)).unwrap();
        let t = table::table_of(o);
        assert_eq!(table::live_count(t), 2);
        let found = |k: u64| table::lookup(rt, t, k).map(|i| table::value_at(t, i));
        assert_eq!(found(ka), Some(num(1.0)));
        assert_eq!(found(kb), Some(num(2.0)));
        rt.heap.drop_global(h);
    });
}

/// HB-2: the BigInt hash is by value (equal values in other cells have equal hashes, zero
/// too) and cached in the +12 word, which is 0 until the first hash and the hash after it.
#[test]
fn bigint_hash_is_by_value_and_cached() {
    with_cx(true, |cx| {
        for text in ["0", "1", "-1", "-123456789012345678901234567890"] {
            let k1 = big(cx, text);
            assert_eq!(cached_hash(k1), 0, "{text}: not computed");
            let h1 = bigint::hash(k1);
            assert_ne!(h1, 0, "{text}");
            assert_eq!(cached_hash(k1), h1, "{text}: cached");
            assert_eq!(bigint::hash(k1), h1);
            let k2 = big(cx, text);
            assert_ne!(k1, k2, "{text}: 2 cells");
            assert_eq!(bigint::hash(k2), h1, "{text}: by value");
            assert_eq!(cached_hash(k2), h1);
        }
        // The sign is part of the value.
        let (p, n) = (big(cx, "7"), big(cx, "-7"));
        assert_ne!(bigint::hash(p), bigint::hash(n));
    });
}

// ---- the pin to keyed SipHash-1-3 (M10-P0 HASH-SEED re-check F1) -------------------------------

/// The 64-bit words `w` as code units (4 per word, little end first): the `sip13` form of
/// `Sip::word`. With no tail, the last word is (8 * words) << 56, the same as `sip13_bigint`.
fn units_of(w: &[u64]) -> Vec<u16> {
    w.iter()
        .flat_map(|&x| (0..4).map(move |j| (x >> (16 * j)) as u16))
        .collect()
}

/// The reference SipHash-1-3 of the words `w` with the per-process key.
fn keyed_sip13(w: &[u64]) -> u64 {
    string::testing::sip13(string::testing::keys(), &units_of(w))
}

/// The hash that `bigint::hash` must give the BigInt cell `k`: the low 32 bits (0 -> 1) of
/// keyed SipHash-1-3 of the word (sign << 63 | digit count), then each digit.
fn want_hash(k: u64) -> u32 {
    let v = bigint::view(&k);
    let mut w = vec![(u64::from(v.neg) << 63) | v.digits.len() as u64];
    w.extend_from_slice(v.digits);
    (keyed_sip13(&w) as u32).max(1)
}

/// HB-2: `bigint::hash` is SipHash-1-3 with the per-process key, not a fixed-key or unkeyed
/// hash (JS could then find BigInts that share a bucket). The values are those of
/// `bigints_with_paired_top_bit_flips_hash_apart` and `bigint_hash_is_by_value_and_cached`.
/// The asserts hold for any key, so the test does not set `EP9_HASH_SEED`.
#[test]
fn bigint_hash_is_keyed_siphash13_of_sign_length_and_digits() {
    with_cx(true, |cx| {
        let top = 1u64 << 63;
        let (x, y) = (0x0123_4567_89AB_CDEF, 0x7EDC_BA98_7654_3210);
        let rt: &Runtime = cx.rt();
        for digits in [vec![x, y, 5], vec![x ^ top, y ^ top, 5]] {
            let k = bigint::alloc(rt, &ep9_bigint::Big { neg: false, digits });
            assert_eq!(bigint::hash(k), want_hash(k));
        }
        for text in ["0", "1", "-1", "7", "-7", "-123456789012345678901234567890"] {
            let k = big(cx, text);
            assert_eq!(bigint::hash(k), want_hash(k), "{text}");
        }
    });
}

// ---- the short forms (bigint/small.rs) --------------------------------------------------------

/// Every operator on operands of 0 to 33 digits gives the result of the general operator of `ep9_bigint`: with
/// digits that are random, 0, 1, all ones and a top bit alone, and with operands that share their top digits (the
/// steps of the long division that correct a digit).
#[test]
fn short_forms_equal_the_general_operators() {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let runs = if cfg!(miri) { 40 } else { 20_000 };
    with_cx(false, move |cx| {
        for run in 0..runs {
            let mut digits = |most: u64| {
                let n = next() % (most + 1);
                let mut d: Vec<u64> = (0..n)
                    .map(|_| match next() % 8 {
                        0 => 0,
                        1 => 1,
                        2 | 3 => u64::MAX,
                        4 => 1 << 63,
                        5 => next() >> (next() % 64),
                        _ => next(),
                    })
                    .collect();
                while d.last() == Some(&0) {
                    d.pop();
                }
                d
            };
            let most = [1, 2, 4, 17, 33][run % 5];
            let mut a = digits(most);
            let b = digits(if run % 3 == 0 { most } else { most.div_ceil(2) });
            if run % 7 == 0 && !b.is_empty() {
                // The top digits of the divisor.
                a.extend_from_slice(&b);
            }
            let (x, y) = (
                ep9_bigint::View::new(run & 1 != 0 && !a.is_empty(), &a),
                ep9_bigint::View::new(run & 2 != 0 && !b.is_empty(), &b),
            );
            let (p, q) = (
                bigint::alloc(cx.rt(), &x.to_big()),
                bigint::alloc(cx.rt(), &y.to_big()),
            );
            let check = |cx: &mut Cx, op, want: Result<ep9_bigint::Big, _>, q: u64| match (
                bigint::binary(cx, op, p, q),
                want,
            ) {
                (Ok(got), Ok(want)) => {
                    assert_eq!(bigint::view(&got).to_big(), want, "{op:?} {x:x?} {y:x?}")
                }
                (Err(_), Err(_)) => {
                    cx.rt().take_pending();
                }
                (got, _) => panic!("{op:?} {x:x?} {y:x?}: {}", got.is_ok()),
            };
            use ep9_bigint as g;
            check(cx, BinOp::Add, g::add(x, y), q);
            check(cx, BinOp::Sub, g::sub(x, y), q);
            check(cx, BinOp::Mul, g::mul(x, y), q);
            check(cx, BinOp::Div, g::div_trunc(x, y), q);
            check(cx, BinOp::Mod, g::rem_trunc(x, y), q);
            check(cx, BinOp::BitAnd, g::and(x, y), q);
            check(cx, BinOp::BitOr, g::or(x, y), q);
            check(cx, BinOp::BitXor, g::xor(x, y), q);
            let by = g::from_i64((run as i64 * 37) % 2_300 - 1_100);
            let count = bigint::alloc(cx.rt(), &by);
            check(cx, BinOp::Shl, g::shl(x, by.view()), count);
            check(cx, BinOp::Sar, g::shr(x, by.view()), count);
            for (op, want) in [
                (bigint::UnaryOp::Inc, g::add(x, g::View::new(false, &[1]))),
                (bigint::UnaryOp::Dec, g::sub(x, g::View::new(false, &[1]))),
                (bigint::UnaryOp::Negate, Ok(g::neg(x))),
                (bigint::UnaryOp::BitNot, g::not(x)),
            ] {
                let got = bigint::unary(cx, op, p).unwrap();
                assert_eq!(bigint::view(&got).to_big(), want.unwrap(), "{op:?} {x:x?}");
            }
            // The widths: up to 127, around the size of x, and wide ones.
            let size = x.bit_len();
            for bits in [
                run as u64 % 128,
                size.saturating_sub(1),
                size,
                size + 1,
                128,
                256,
                5_000,
            ] {
                for signed in [true, false] {
                    let want = if signed {
                        g::as_int_n(x, bits)
                    } else {
                        g::as_uint_n(x, bits)
                    };
                    let got = bigint::as_n(cx, p, bits, signed).unwrap();
                    assert_eq!(
                        bigint::view(&got).to_big(),
                        want.unwrap(),
                        "{bits} {signed} {x:x?}"
                    );
                }
            }
            // The texts, and the value back.
            for radix in [2, 3, 8, 10, 16, 32, 36] {
                let got = bigint::to_string(cx, p, radix).unwrap();
                let want = g::to_string_radix(x, radix, &mut || true).unwrap();
                assert_eq!(string::to_rust_string(got), want, "{radix}");
                if radix == 10 {
                    let positive = s(cx, want.trim_start_matches('-'));
                    let back = bigint::to_bigint(cx, positive).unwrap();
                    assert_eq!(bigint::view(&back).digits, x.digits);
                }
            }
        }
    });
}

/// 1-digit positive and negative boundary values (`0`, `1`, `2^63 - 1`, `2^63`, `2^64 - 1`)
/// across every fast-path binary operator (`+`, `-`, `*`, `/`, `%`, `&`, `|`, `^`).
#[test]
fn one_digit_boundary_ops() {
    with_cx(false, |cx| {
        use ep9_bigint as g;
        let vals: &[g::Big] = &[
            g::Big::zero(),
            g::Big::from_parts(false, vec![1]),
            g::Big::from_parts(true, vec![1]),
            g::Big::from_parts(false, vec![2]),
            g::Big::from_parts(true, vec![2]),
            g::Big::from_parts(false, vec![(1u64 << 63) - 1]),
            g::Big::from_parts(true, vec![(1u64 << 63) - 1]),
            g::Big::from_parts(false, vec![1u64 << 63]),
            g::Big::from_parts(true, vec![1u64 << 63]),
            g::Big::from_parts(false, vec![u64::MAX - 1]),
            g::Big::from_parts(true, vec![u64::MAX - 1]),
            g::Big::from_parts(false, vec![u64::MAX]),
            g::Big::from_parts(true, vec![u64::MAX]),
        ];
        type RefBin = fn(g::View<'_>, g::View<'_>) -> Result<g::Big, g::Error>;
        let ops: [(BinOp, RefBin); 8] = [
            (BinOp::Add, g::add),
            (BinOp::Sub, g::sub),
            (BinOp::Mul, g::mul),
            (BinOp::Div, g::div_trunc),
            (BinOp::Mod, g::rem_trunc),
            (BinOp::BitAnd, g::and),
            (BinOp::BitOr, g::or),
            (BinOp::BitXor, g::xor),
        ];
        for a in vals {
            for b in vals {
                let pa = bigint::alloc(cx.rt(), a);
                let pb = bigint::alloc(cx.rt(), b);
                for &(op, ref_op) in &ops {
                    match (bigint::binary(cx, op, pa, pb), ref_op(a.view(), b.view())) {
                        (Ok(got), Ok(want)) => {
                            let v = bigint::view(&got);
                            assert_ne!(v.digits.last(), Some(&0), "{op:?} {a:x?} {b:x?}");
                            assert!(!(v.neg && v.digits.is_empty()), "{op:?} {a:x?} {b:x?}");
                            assert_eq!(v.to_big(), want, "{op:?} {a:x?} {b:x?}");
                        }
                        (Err(_), Err(_)) => {
                            cx.rt().take_pending();
                        }
                        (got, want) => panic!("{op:?} {a:x?} {b:x?}: {got:?} vs {want:?}"),
                    }
                }
            }
        }
    });
}

/// 2x2 / 2x1 / 16x16 (`mul_1024`) / 31x31 (`MOST x MOST`) / 32x32 multiplication edge cases
/// compared against `ep9_bigint::mul`.
#[test]
fn mul_2x2_and_wide_limb_boundaries() {
    with_cx(false, |cx| {
        use ep9_bigint as g;
        let check_mul = |cx: &mut Cx, a: &g::Big, b: &g::Big| {
            let pa = bigint::alloc(cx.rt(), a);
            let pb = bigint::alloc(cx.rt(), b);
            let got = bigint::binary(cx, BinOp::Mul, pa, pb).unwrap();
            let want = g::mul(a.view(), b.view()).unwrap();
            let v = bigint::view(&got);
            assert_ne!(v.digits.last(), Some(&0));
            assert!(!(v.neg && v.digits.is_empty()));
            assert_eq!(v.to_big(), want, "mul {a:x?} * {b:x?}");
        };
        // 2x2, 2x1, 1x2, and 0-operand edge cases across all sign combinations.
        let short_mags: &[&[u64]] = &[
            &[],
            &[1],
            &[u64::MAX],
            &[0, 1],
            &[1, 1],
            &[u64::MAX, 1],
            &[0, 1u64 << 63],
            &[u64::MAX, (1u64 << 63) - 1],
            &[u64::MAX, u64::MAX],
        ];
        for &da in short_mags {
            for &db in short_mags {
                for neg_a in [false, true] {
                    if neg_a && da.is_empty() {
                        continue;
                    }
                    for neg_b in [false, true] {
                        if neg_b && db.is_empty() {
                            continue;
                        }
                        let a = g::Big::from_parts(neg_a, da.to_vec());
                        let b = g::Big::from_parts(neg_b, db.to_vec());
                        check_mul(cx, &a, &b);
                    }
                }
            }
        }
        // Wide boundaries: 16x16 (`mul_1024`), 31x31 (`MOST x MOST`), and 32x32 (fallback).
        let mut seed = 0xD1B5_4A32_D192_ED03_u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let make = |n: usize, pat: usize, next: &mut dyn FnMut() -> u64| -> Vec<u64> {
            let mut d = match pat {
                0 => vec![u64::MAX; n],
                1 => {
                    let mut v = vec![0u64; n];
                    if n > 0 {
                        v[n - 1] = 1;
                    }
                    v
                }
                _ => (0..n).map(|_| next()).collect(),
            };
            if let Some(last) = d.last_mut()
                && *last == 0
            {
                *last = 1;
            }
            d
        };
        for &(la, lb) in &[
            (16, 16),
            (16, 1),
            (1, 16),
            (16, 31),
            (31, 16),
            (31, 31),
            (31, 32),
            (32, 31),
            (32, 32),
        ] {
            for pat in 0..3 {
                let a = g::Big::from_parts(pat == 1, make(la, pat, &mut next));
                let b = g::Big::from_parts(pat == 2, make(lb, pat, &mut next));
                check_mul(cx, &a, &b);
            }
        }
    });
}

/// Non-negative and mixed-sign bitwise (`&`, `|`, `^`) and add/sub operations across equal and
/// unequal limb lengths (`0..=33`) compared against `ep9_bigint`.
#[test]
fn bitwise_and_add_sub_limb_boundaries() {
    with_cx(false, |cx| {
        use ep9_bigint as g;
        let mut seed = 0x517C_C1B7_2722_0A95_u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let lengths = [0usize, 1, 2, 3, 4, 15, 16, 17, 30, 31, 32, 33];
        type RefBin = fn(g::View<'_>, g::View<'_>) -> Result<g::Big, g::Error>;
        let ops: [(BinOp, RefBin); 5] = [
            (BinOp::Add, g::add),
            (BinOp::Sub, g::sub),
            (BinOp::BitAnd, g::and),
            (BinOp::BitOr, g::or),
            (BinOp::BitXor, g::xor),
        ];
        for (idx, &la) in lengths.iter().enumerate() {
            for &lb in &lengths {
                if cfg!(miri) && la > 4 && lb > 4 && la != lb {
                    continue;
                }
                let mut da: Vec<u64> = match idx % 3 {
                    0 => vec![u64::MAX; la],
                    1 => (0..la)
                        .map(|k| if k + 1 == la { 1u64 << 63 } else { 0 })
                        .collect(),
                    _ => (0..la).map(|_| next()).collect(),
                };
                if let Some(last) = da.last_mut()
                    && *last == 0
                {
                    *last = 1;
                }
                // Match top limb on equal lengths to exercise cancellation in `^`, `&`, and `-`.
                let db: Vec<u64> = if la == lb && la > 0 && idx.is_multiple_of(2) {
                    let mut v = da.clone();
                    v[0] ^= 0x55AA;
                    v
                } else {
                    let mut v: Vec<u64> = (0..lb).map(|_| next()).collect();
                    if let Some(last) = v.last_mut()
                        && *last == 0
                    {
                        *last = 1;
                    }
                    v
                };
                for (na, nb) in [(false, false), (false, true), (true, false), (true, true)] {
                    if (na && da.is_empty()) || (nb && db.is_empty()) {
                        continue;
                    }
                    let a = g::Big::from_parts(na, da.clone());
                    let b = g::Big::from_parts(nb, db.clone());
                    let pa = bigint::alloc(cx.rt(), &a);
                    let pb = bigint::alloc(cx.rt(), &b);
                    for &(op, ref_op) in &ops {
                        let got = bigint::binary(cx, op, pa, pb).unwrap();
                        let want = ref_op(a.view(), b.view()).unwrap();
                        assert_eq!(
                            bigint::view(&got).to_big(),
                            want,
                            "{op:?} len=({la},{lb}) neg=({na},{nb})"
                        );
                    }
                }
            }
        }
    });
}

/// Decimal `toString(10)` across limb boundaries (`0, 1, 2, 4, 16, 31, 32, 63, 64, 65`) and
/// zero-middle-chunk values (`10^38 + 1`, `10^57`, `2^1024`), verified both against
/// `ep9_bigint::to_string_radix` and via round-trip through `ep9_bigint::parse_literal`.
#[test]
fn to_string_dec_limb_boundaries_and_zero_chunks() {
    with_cx(false, |cx| {
        use ep9_bigint as g;
        let check = |cx: &mut Cx, val: &g::Big, label: &str| {
            let cell = bigint::alloc(cx.rt(), val);
            let got = string::to_rust_string(bigint::to_string(cx, cell, 10).unwrap());
            let want = g::to_string_radix(val.view(), 10, &mut || true).unwrap();
            assert_eq!(got, want, "{label}");
            let body = if val.neg {
                assert!(got.starts_with('-'), "{label}: missing sign in {got}");
                &got[1..]
            } else {
                assert!(!got.starts_with('-'), "{label}: unexpected sign in {got}");
                got.as_str()
            };
            assert!(
                !body.is_empty() && body.bytes().all(|b| b.is_ascii_digit()),
                "{label}: non-digit in {got}"
            );
            if body.len() > 1 {
                assert!(!body.starts_with('0'), "{label}: leading zero in {got}");
            }
            let back = g::parse_literal(got.as_bytes(), &mut || true)
                .unwrap()
                .unwrap();
            assert_eq!(back, *val, "{label}: round-trip failed for {got}");
        };
        let exact = [
            "0",
            "1",
            "-1",
            "9",
            "-9",
            "10",
            "-10",
            "99",
            "100",
            "4294967295",
            "4294967296",
            "9999999999999999999",
            "10000000000000000000",
            "10000000000000000001",
            "18446744073709551615",
            "-18446744073709551615",
            "18446744073709551616",
            "-18446744073709551616",
            "100000000000000000000000000000000000000",
            "100000000000000000000000000000000000001",
            "-100000000000000000000000000000000000001",
            "1000000000000000000000000000000000000000000000000000000000",
            "1000000000000000000000000000000000000000000000000000000001",
            "-1000000000000000000000000000000000000000000000000000000000",
        ];
        for text_val in exact {
            let b = g::parse_literal(text_val.as_bytes(), &mut || true)
                .unwrap()
                .unwrap();
            let cell = bigint::alloc(cx.rt(), &b);
            assert_eq!(
                string::to_rust_string(bigint::to_string(cx, cell, 10).unwrap()),
                text_val
            );
            check(cx, &b, text_val);
        }
        // 2^250 + 123456789 and 2^1024 (both positive and negative).
        let p250 = g::add(
            g::shl(g::from_i64(1).view(), g::from_i64(250).view())
                .unwrap()
                .view(),
            g::from_i64(123_456_789).view(),
        )
        .unwrap();
        check(cx, &p250, "2^250 + 123456789");
        check(cx, &g::neg(p250.view()), "-(2^250 + 123456789)");
        let p1024 = g::shl(g::from_i64(1).view(), g::from_i64(1024).view()).unwrap();
        check(cx, &p1024, "2^1024");
        check(cx, &g::neg(p1024.view()), "-2^1024");

        // Limb-count boundaries across small.rs (<= 31), ep9_bigint fast path (<= 64), and dashu (> 64).
        let mut seed = 0xA24B_AED4_963E_E407_u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for &limbs in &[1usize, 2, 4, 16, 31, 32, 63, 64, 65] {
            let max_d = vec![u64::MAX; limbs];
            let mut pow_d = vec![0u64; limbs];
            pow_d[limbs - 1] = 1;
            let mut rnd_d: Vec<u64> = (0..limbs).map(|_| next()).collect();
            if *rnd_d.last().unwrap() == 0 {
                *rnd_d.last_mut().unwrap() = 1;
            }
            for (tag, d) in [("max", max_d), ("pow", pow_d), ("rnd", rnd_d)] {
                for neg in [false, true] {
                    let b = g::Big::from_parts(neg, d.clone());
                    check(cx, &b, &format!("{limbs} limbs {tag} neg={neg}"));
                }
            }
        }
        // `ep9_bigint::to_string_radix` still polls at `POLL_WORDS` (64 limbs) and not at 63.
        let b63 = g::Big::from_parts(false, vec![u64::MAX; 63]);
        assert!(g::to_string_radix(b63.view(), 10, &mut || false).is_ok());
        let b64 = g::Big::from_parts(false, vec![u64::MAX; 64]);
        assert_eq!(
            g::to_string_radix(b64.view(), 10, &mut || false),
            Err(g::Error::Interrupted)
        );
    });
}

/// SWAR decimal `parse` / `to_bigint` edge cases: lengths `1..=600`, all-zeros, leading zeros,
/// and non-digit bytes (including high-bit and boundary bytes) at every byte position to catch
/// cross-lane borrow/carry bugs.
#[test]
fn parse_swar_decimal_edges() {
    with_cx(false, |cx| {
        use ep9_bigint as g;
        let check_ok = |cx: &mut Cx, text_val: &str| {
            let str_cell = s(cx, text_val);
            let got = bigint::to_bigint(cx, str_cell).unwrap();
            let trimmed = text_val.trim();
            let want = g::parse_literal(trimmed.as_bytes(), &mut || true)
                .unwrap()
                .unwrap();
            assert_eq!(bigint::view(&got).to_big(), want, "len={}", text_val.len());
        };
        // All-zeros and leading-zeros across all length tiers (<=19, <=38, <=589, >589).
        for &n in &[
            1usize, 7, 8, 9, 16, 18, 19, 20, 37, 38, 39, 57, 588, 589, 590, 600,
        ] {
            check_ok(cx, &"0".repeat(n));
            check_ok(cx, &"9".repeat(n));
        }
        check_ok(cx, &format!("{}42", "0".repeat(40)));
        check_ok(cx, &format!("{}{}", "0".repeat(25), "9".repeat(25)));
        // Every length 1..=80 plus 588..=590 and 600 with cycling digits.
        let cycle = |n: usize| -> String {
            (0..n)
                .map(|i| char::from(b'0' + ((i + 1) % 10) as u8))
                .collect()
        };
        for n in (1..=80).chain([588, 589, 590, 600]) {
            check_ok(cx, &cycle(n));
        }
        // Fallback forms (empty, signs, whitespace, hex) still work through `string_to_big`.
        for form in [
            "",
            "-1",
            "+1",
            "-1234567890123456789012345678901234567890",
            "+1234567890123456789012345678901234567890",
            "  12345678  ",
            "0xdeadbeef",
        ] {
            check_ok(cx, form);
        }
        // Non-digit bytes at EVERY position 0..len (verifying zero cross-lane borrow/carry in
        // `parse_8_digits` and scalar tails across all length tiers).
        let bad_bytes = [0x00u8, 0x2F, 0x3A, 0x7F, 0x80, 0xB0, 0xFF];
        let lens: &[usize] = if cfg!(miri) {
            &[8, 19, 39]
        } else {
            &[1, 7, 8, 9, 16, 19, 20, 38, 39, 57]
        };
        let bgs: &[u8] = if cfg!(miri) { b"9" } else { b"09" };
        for &bg in bgs {
            for &len in lens {
                let mut bytes = vec![bg; len];
                for pos in 0..len {
                    for &bad in &bad_bytes {
                        bytes[pos] = bad;
                        let str_cell = string::new_string_latin1(cx.rt(), &bytes);
                        assert!(
                            bigint::to_bigint(cx, str_cell).is_err(),
                            "accepted bad byte 0x{bad:02x} at pos {pos}/{len} (bg=0x{bg:02x})"
                        );
                        cx.rt().take_pending();
                    }
                    bytes[pos] = bg;
                }
            }
        }
    });
}

/// Exhaustive `1..=31 x 1..=31` multiplication parity for `mul_schoolbook` (2-row register-blocked)
/// and `mul_karatsuba` (1-level Karatsuba) against `ep9_bigint::mul`: deterministic PRNG,
/// all-`u64::MAX`, single-bit, Karatsuba zero-sum-with-carry (`x0 = [MAX; k], x1 = [1, ...]`),
/// alternating patterns, exact `16x16` and `31x31`, and asymmetric `m = k + 1, n = 2k - 1` cases.
#[test]
fn mul_schoolbook_and_karatsuba_all_sizes() {
    use ep9_bigint as g;

    fn check_mul(cx: &mut Cx, a: &g::Big, b: &g::Big, tag: &str) {
        let pa = bigint::alloc(cx.rt(), a);
        let pb = bigint::alloc(cx.rt(), b);
        let got = bigint::binary(cx, BinOp::Mul, pa, pb).unwrap();
        let want = g::mul(a.view(), b.view()).unwrap();
        let v = bigint::view(&got);
        assert_ne!(v.digits.last(), Some(&0), "non-canonical top 0: {tag}");
        assert!(!(v.neg && v.digits.is_empty()), "-0n: {tag}");
        assert_eq!(v.to_big(), want, "mul mismatch ({tag})");
    }

    fn make_pat(len: usize, pat: usize, next: &mut dyn FnMut() -> u64) -> Vec<u64> {
        let mut d = match pat {
            0 => vec![u64::MAX; len],
            1 => {
                let mut v = vec![0u64; len];
                v[len - 1] = 1;
                v
            }
            2 => {
                let mut v = vec![0u64; len];
                v[len - 1] = 1u64 << 63;
                v
            }
            3 => {
                // Triggers `sx == [0; k], cx == true` in Karatsuba when `len > k`.
                let k = len.div_ceil(2);
                let mut v = vec![0u64; len];
                for slot in &mut v[..k] {
                    *slot = u64::MAX;
                }
                if len > k {
                    v[k] = 1;
                    v[len - 1] |= 1;
                }
                v
            }
            4 => (0..len)
                .map(|i| {
                    if i.is_multiple_of(2) {
                        0xAAAA_AAAA_AAAA_AAAA
                    } else {
                        0x5555_5555_5555_5555
                    }
                })
                .collect(),
            _ => (0..len).map(|_| next()).collect(),
        };
        if let Some(last) = d.last_mut()
            && *last == 0
        {
            *last = 1;
        }
        d
    }

    with_cx(false, |cx| {
        let mut seed = 0x3C6E_F372_FE94_F82B_u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let sizes: Vec<usize> = if cfg!(miri) {
            vec![1, 2, 3, 4, 6, 7, 11, 12, 15, 16, 30, 31]
        } else {
            (1..=31).collect()
        };
        for &m in &sizes {
            for &n in &sizes {
                let a = g::Big::from_parts(m.is_multiple_of(2), make_pat(m, 5, &mut next));
                let b = g::Big::from_parts(n.is_multiple_of(3), make_pat(n, 5, &mut next));
                check_mul(cx, &a, &b, &format!("prng {m}x{n}"));
                let (lo, hi) = if m <= n { (m, n) } else { (n, m) };
                let k = hi.div_ceil(2);
                let special = m == n
                    || (lo == k + 1 && hi == 2 * k - 1)
                    || (lo == k + 1 && hi == 2 * k)
                    || (m <= 3 && n <= 3)
                    || (lo == 16 && hi == 31);
                if special {
                    for pat in 0..5 {
                        let da = make_pat(m, pat, &mut next);
                        let db = make_pat(n, pat, &mut next);
                        let a = g::Big::from_parts(pat == 1 || pat == 3, da);
                        let b = g::Big::from_parts(pat == 2 || pat == 3, db);
                        check_mul(cx, &a, &b, &format!("pat{pat} {m}x{n}"));
                    }
                }
            }
        }
        // Asymmetric `m = k + 1, n = 2k - 1` (where `out[k..m + n].len() == 2 * k` and `z1_hi`
        // must be 0) in both operand orders across `k = 6..=16`.
        let ks: &[usize] = if cfg!(miri) {
            &[6, 8, 16]
        } else {
            &[6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16]
        };
        let pats: &[usize] = if cfg!(miri) { &[0, 3] } else { &[0, 1, 3, 5] };
        for &k in ks {
            let m = k + 1;
            let n = 2 * k - 1;
            for &pat_a in pats {
                for &pat_b in pats {
                    let a = g::Big::from_parts(false, make_pat(m, pat_a, &mut next));
                    let b = g::Big::from_parts(false, make_pat(n, pat_b, &mut next));
                    check_mul(cx, &a, &b, &format!("asym {m}x{n} ({pat_a},{pat_b})"));
                    check_mul(cx, &b, &a, &format!("asym {n}x{m} ({pat_b},{pat_a})"));
                }
            }
        }
    });

    // GC stress: collection before every allocation across 1x1, 2x1, 2x2, schoolbook, Karatsuba.
    with_cx(true, |cx| {
        let mut seed = 0x94D0_49BB_1331_11EB_u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let stress_pairs: &[(usize, usize)] = if cfg!(miri) {
            &[(2, 2), (16, 16)]
        } else {
            &[(1, 1), (2, 1), (2, 2), (5, 7), (7, 11), (16, 16), (31, 31)]
        };
        for &(m, n) in stress_pairs {
            let a = g::Big::from_parts(false, make_pat(m, 5, &mut next));
            let b = g::Big::from_parts(true, make_pat(n, 0, &mut next));
            check_mul(cx, &a, &b, &format!("gc-stress {m}x{n}"));
        }
    });
}

/// Direct-to-cell linear ops (`+`, `-`, `&`, `|`, `^`) for `1..=63` limbs vs `ep9_bigint`,
/// including top-limb `u64::MAX` / carry-prediction edges, equal-length cancellation to `0n` in
/// `^` and `&`, signed operands, zero-operand identities (including oversized unit literals still
/// throwing `RangeError`), and GC stress.
#[test]
fn direct_linear_ops_1_to_63_limbs_and_edges() {
    use ep9_bigint as g;

    fn check_op(cx: &mut Cx, op: BinOp, a: &g::Big, b: &g::Big, tag: &str) {
        let pa = bigint::alloc(cx.rt(), a);
        let pb = bigint::alloc(cx.rt(), b);
        let got = bigint::binary(cx, op, pa, pb).unwrap();
        let want = match op {
            BinOp::Add => g::add(a.view(), b.view()).unwrap(),
            BinOp::Sub => g::sub(a.view(), b.view()).unwrap(),
            BinOp::BitAnd => g::and(a.view(), b.view()).unwrap(),
            BinOp::BitOr => g::or(a.view(), b.view()).unwrap(),
            BinOp::BitXor => g::xor(a.view(), b.view()).unwrap(),
            _ => unreachable!(),
        };
        let v = bigint::view(&got);
        assert_ne!(v.digits.last(), Some(&0), "non-canonical top 0: {tag}");
        assert!(!(v.neg && v.digits.is_empty()), "-0n: {tag}");
        assert_eq!(v.to_big(), want, "{op:?} mismatch ({tag})");
    }

    let linear_ops = [
        BinOp::Add,
        BinOp::Sub,
        BinOp::BitAnd,
        BinOp::BitOr,
        BinOp::BitXor,
    ];

    with_cx(false, move |cx| {
        let mut seed = 0x7F4A_7C15_9E37_79B9_u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut rand_digits = |len: usize| -> Vec<u64> {
            let mut d: Vec<u64> = (0..len).map(|_| next()).collect();
            if let Some(last) = d.last_mut()
                && *last == 0
            {
                *last = 1;
            }
            d
        };

        // 1. Lengths across 1..=63 (equal, (l, 1), (1, l), (l, l - 1)) with all sign combos.
        let lens: Vec<usize> = if cfg!(miri) {
            vec![1, 2, 3, 4, 16, 31, 32, 62, 63]
        } else {
            (1..=63).collect()
        };
        for &l in &lens {
            let pairs = [(l, l), (l, 1), (1, l), (l, l - 1)];
            for (la, lb) in pairs {
                let da = rand_digits(la);
                let db = rand_digits(lb);
                for (na, nb) in [(false, false), (false, true), (true, false), (true, true)] {
                    if (na && da.is_empty()) || (nb && db.is_empty()) {
                        continue;
                    }
                    let a = g::Big::from_parts(na, da.clone());
                    let b = g::Big::from_parts(nb, db.clone());
                    for op in linear_ops {
                        check_op(cx, op, &a, &b, &format!("len=({la},{lb}) neg=({na},{nb})"));
                    }
                }
            }
        }

        // 2. Top-limb `u64::MAX` / carry-prediction boundary cases for `Add` and `Sub`.
        for &n in &[2usize, 3, 4, 16, 32, 62, 63] {
            let all_max = vec![u64::MAX; n];
            let mut top_max = vec![0u64; n];
            top_max[n - 1] = u64::MAX;
            let mut ripple_no_ov = vec![u64::MAX; n];
            ripple_no_ov[n - 1] = u64::MAX - 1;
            let mut top_max_m1 = vec![0u64; n];
            top_max_m1[n - 1] = u64::MAX - 1;
            let mut top_one = vec![0u64; n];
            top_one[n - 1] = 1;
            let mut low_and_top_one = vec![0u64; n];
            low_and_top_one[0] = 1;
            low_and_top_one[n - 1] = 1;
            let one = vec![1u64];

            let edge_pairs: &[(&str, &[u64], &[u64])] = &[
                ("all_max + 1", &all_max, &one),
                ("1 + all_max", &one, &all_max),
                ("top_max + 1", &top_max, &one),
                ("ripple_no_ov + 1", &ripple_no_ov, &one),
                (
                    "ripple_no_ov + low_and_top_one",
                    &ripple_no_ov,
                    &low_and_top_one,
                ),
                ("top_max_m1 + top_one", &top_max_m1, &top_one),
                ("top_max + top_one", &top_max, &top_one),
                ("all_max + all_max", &all_max, &all_max),
            ];
            for &(label, da, db) in edge_pairs {
                for (na, nb) in [(false, false), (false, true), (true, false), (true, true)] {
                    let a = g::Big::from_parts(na, da.to_vec());
                    let b = g::Big::from_parts(nb, db.to_vec());
                    check_op(
                        cx,
                        BinOp::Add,
                        &a,
                        &b,
                        &format!("{label} n={n} ({na},{nb})"),
                    );
                    check_op(
                        cx,
                        BinOp::Sub,
                        &a,
                        &b,
                        &format!("{label} n={n} ({na},{nb})"),
                    );
                }
            }
        }

        // 3. Equal-length cancellation to 0 and partial top cancellation in `^` and `&`,
        //    plus worst-case negative growth (`-(2^(64n) - 1) & -(2^(64n) - 2)` -> `n + 1` limbs).
        for &n in &[1usize, 2, 4, 16, 32, 62, 63] {
            let da = rand_digits(n);
            let a = g::Big::from_parts(false, da.clone());
            let pa = bigint::alloc(cx.rt(), &a);
            // Same-cell `x ^ x == 0n` and `x & x == x` and `x | x == x`.
            let z = bigint::binary(cx, BinOp::BitXor, pa, pa).unwrap();
            assert!(bigint::is_zero(z), "same-cell x^x n={n}");
            assert_eq!(
                bigint::view(&bigint::binary(cx, BinOp::BitAnd, pa, pa).unwrap()).to_big(),
                a
            );
            assert_eq!(
                bigint::view(&bigint::binary(cx, BinOp::BitOr, pa, pa).unwrap()).to_big(),
                a
            );
            // Distinct equal cells `x ^ x == 0n`.
            check_op(cx, BinOp::BitXor, &a, &a, &format!("cancel-zero n={n}"));
            // Disjoint `x & y == 0n`.
            let even = g::Big::from_parts(false, vec![0xAAAA_AAAA_AAAA_AAAA; n]);
            let odd = g::Big::from_parts(false, vec![0x5555_5555_5555_5555; n]);
            check_op(
                cx,
                BinOp::BitAnd,
                &even,
                &odd,
                &format!("disjoint-and n={n}"),
            );
            // Partial top cancellation (only lowest limb differs or overlaps).
            let mut db = da.clone();
            db[0] ^= 0x1234;
            let b = g::Big::from_parts(false, db);
            check_op(cx, BinOp::BitXor, &a, &b, &format!("partial-xor n={n}"));
            let mut dc = vec![0u64; n];
            dc[0] = da[0] | 1;
            dc[n - 1] = !da[n - 1];
            let c = g::Big::from_parts(false, dc);
            check_op(cx, BinOp::BitAnd, &a, &c, &format!("partial-and n={n}"));
            // Signed bitwise growth to `n + 1` limbs (`n = 62 -> 63`).
            let neg_all_max = g::Big::from_parts(true, vec![u64::MAX; n]);
            let mut m2 = vec![u64::MAX; n];
            m2[0] = u64::MAX - 1;
            let neg_max_m1 = g::Big::from_parts(true, m2);
            for op in [BinOp::BitAnd, BinOp::BitOr, BinOp::BitXor] {
                check_op(
                    cx,
                    op,
                    &neg_all_max,
                    &neg_max_m1,
                    &format!("neg-grow n={n}"),
                );
            }
        }

        // 4. Zero-operand identity fast path (both orders, `0..=63` limbs, both signs).
        let zero_cell = bigint::alloc(cx.rt(), &g::Big::zero());
        for &n in &[0usize, 1, 2, 16, 32, 62, 63] {
            let d = rand_digits(n);
            for neg in [false, true] {
                if neg && d.is_empty() {
                    continue;
                }
                let val = g::Big::from_parts(neg, d.clone());
                let cell = bigint::alloc(cx.rt(), &val);
                // RHS == 0n
                for op in [BinOp::Add, BinOp::Sub, BinOp::BitOr, BinOp::BitXor] {
                    let r = bigint::binary(cx, op, cell, zero_cell).unwrap();
                    assert_eq!(bigint::view(&r).to_big(), val, "rhs0 {op:?} n={n}");
                    if n <= 62 {
                        assert_eq!(r, cell, "rhs0 zero-alloc identity {op:?} n={n}");
                    }
                }
                for op in [BinOp::Mul, BinOp::BitAnd] {
                    let r = bigint::binary(cx, op, cell, zero_cell).unwrap();
                    assert!(bigint::is_zero(r), "rhs0 {op:?} n={n}");
                    if n <= 62 {
                        assert_eq!(r, zero_cell, "rhs0 zero-alloc zero {op:?} n={n}");
                    }
                }
                // LHS == 0n
                for op in [BinOp::Add, BinOp::BitOr, BinOp::BitXor] {
                    let r = bigint::binary(cx, op, zero_cell, cell).unwrap();
                    assert_eq!(bigint::view(&r).to_big(), val, "lhs0 {op:?} n={n}");
                    if (1..=62).contains(&n) {
                        assert_eq!(r, cell, "lhs0 zero-alloc identity {op:?} n={n}");
                    } else if n == 0 {
                        assert!(r == zero_cell || r == cell, "lhs0 zero-alloc 0 {op:?}");
                    }
                }
                for op in [BinOp::Mul, BinOp::BitAnd] {
                    let r = bigint::binary(cx, op, zero_cell, cell).unwrap();
                    assert!(bigint::is_zero(r), "lhs0 {op:?} n={n}");
                    if (1..=62).contains(&n) {
                        assert_eq!(r, zero_cell, "lhs0 zero-alloc zero {op:?} n={n}");
                    } else if n == 0 {
                        assert!(r == zero_cell || r == cell, "lhs0 zero-alloc 0 {op:?}");
                    }
                }
                // 0n - x == -x
                let neg_r = bigint::binary(cx, BinOp::Sub, zero_cell, cell).unwrap();
                assert_eq!(
                    bigint::view(&neg_r).to_big(),
                    g::neg(val.view()),
                    "0 - x n={n} neg={neg}"
                );
            }
        }

        // 5. Oversized unit literal (`> MAX_BITS`) with `0n` must NOT hit the identity fast path:
        //    identity-sized ops throw RangeError, shrinking ops (`* 0n`, `& 0n`) return `0n`.
        if !cfg!(miri) {
            let huge = bigint::alloc_literal(cx.rt(), false, &above_the_limit(0));
            let too_big = "RangeError: Maximum BigInt size exceeded";
            for op in [BinOp::Add, BinOp::Sub, BinOp::BitOr, BinOp::BitXor] {
                assert!(
                    bigint::binary(cx, op, huge, zero_cell).is_err(),
                    "huge {op:?} 0n"
                );
                assert_eq!(err(cx), too_big, "huge {op:?} 0n");
                assert!(
                    bigint::binary(cx, op, zero_cell, huge).is_err(),
                    "0n {op:?} huge"
                );
                assert_eq!(err(cx), too_big, "0n {op:?} huge");
            }
            for op in [BinOp::Mul, BinOp::BitAnd] {
                let r1 = bigint::binary(cx, op, huge, zero_cell).unwrap();
                assert!(bigint::is_zero(r1), "huge {op:?} 0n");
                let r2 = bigint::binary(cx, op, zero_cell, huge).unwrap();
                assert!(bigint::is_zero(r2), "0n {op:?} huge");
            }
        }
    });

    // 6. GC stress (`stress = true`): direct-to-cell `alloc_digits_with` + fresh views survive
    //    a collection before every allocation.
    with_cx(true, move |cx| {
        let mut seed = 0x2545_F491_4F6C_DD1D_u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut make_big = |neg: bool, len: usize| -> g::Big {
            let mut d: Vec<u64> = (0..len).map(|_| next()).collect();
            if let Some(last) = d.last_mut()
                && *last == 0
            {
                *last = 1;
            }
            g::Big::from_parts(neg, d)
        };
        let stress_pairs: &[(usize, usize)] = if cfg!(miri) {
            &[(4, 4), (62, 62)]
        } else {
            &[(4, 4), (16, 16), (32, 32), (62, 62), (62, 1), (0, 32)]
        };
        for &(la, lb) in stress_pairs {
            let a = make_big(false, la);
            let b = make_big(false, lb);
            for op in linear_ops {
                check_op(cx, op, &a, &b, &format!("gc-stress ({la},{lb})"));
            }
        }
    });
}

/// Exact `POLL_WORDS` interrupt-budget parity for the `<= MOST_LINEAR` (62-limb) linear fast path:
/// - `m + n == 63` takes 0 polls
/// - `m + n == 64` (e.g. `32 ^ 32`, `32 + 32`) takes 1 poll
/// - `m + n == 124` (`62 + 62`, max result `63 < 64`) takes 1 poll
/// - `m + n == 64` via `binary_general` (`63 + 1`) takes 1 poll for a 63-limb result and 2 when
///   the result grows to 64 limbs
/// - Termination stops immediately at `m + n == 64` without throwing RangeError.
#[test]
fn linear_fast_path_poll_words_budget_parity() {
    use ep9_bigint as g;

    let poll_words = g::POLL_WORDS as usize;
    assert_eq!(poll_words, 64);

    let expected_polls = move |m: usize, n: usize, res_len: usize| -> i64 {
        ((m + n) / poll_words + res_len / poll_words) as i64
    };

    with_cx(false, move |cx| {
        let make = |cx: &mut Cx, len: usize, fill: u64| -> (g::Big, u64) {
            let b = g::Big::from_parts(false, vec![fill; len]);
            let cell = bigint::alloc(cx.rt(), &b);
            (b, cell)
        };
        let cases: &[(usize, u64, usize, u64, i64)] = &[
            // m + n == 63 -> 0 polls
            (32, 0xAAAA_AAAA_AAAA_AAAA, 31, 0x5555_5555_5555_5555, 0),
            (62, u64::MAX, 1, 1, 0),
            // m + n == 64 -> 1 poll
            (32, 0xAAAA_AAAA_AAAA_AAAA, 32, 0x5555_5555_5555_5555, 1),
            (32, u64::MAX, 32, u64::MAX, 1),
            (62, u64::MAX, 2, 1, 1),
            // m + n == 124 (62 + 62, max result 63 < 64) -> 1 poll
            (62, u64::MAX, 62, u64::MAX, 1),
            (62, 0xAAAA_AAAA_AAAA_AAAA, 62, 0x5555_5555_5555_5555, 1),
        ];
        type RefBin = fn(g::View<'_>, g::View<'_>) -> Result<g::Big, g::Error>;
        let ops: [(BinOp, RefBin); 5] = [
            (BinOp::Add, g::add),
            (BinOp::Sub, g::sub),
            (BinOp::BitAnd, g::and),
            (BinOp::BitOr, g::or),
            (BinOp::BitXor, g::xor),
        ];
        for &(la, fa, lb, fb, want_polls) in cases {
            let (ba, ca) = make(cx, la, fa);
            let (bb, cb) = make(cx, lb, fb);
            for &(op, ref_op) in &ops {
                let want = ref_op(ba.view(), bb.view()).unwrap();
                assert_eq!(
                    expected_polls(la, lb, want.digits.len()),
                    want_polls,
                    "{op:?} ({la},{lb})"
                );
                cx.budget = 1 << 40;
                let got = bigint::binary(cx, op, ca, cb).unwrap();
                let spent = (1i64 << 40) - cx.budget;
                assert_eq!(spent, want_polls, "budget mismatch for {op:?} ({la},{lb})");
                assert_eq!(bigint::view(&got).to_big(), want, "{op:?} ({la},{lb})");
            }
        }
        // Cross-check `binary_general` right above `MOST_LINEAR` (`63 + 1`):
        // - `[1; 63] + [1]` -> 63-limb result -> 1 + 0 = 1 poll
        // - `[u64::MAX; 63] + [1]` -> 64-limb result -> 1 + 1 = 2 polls
        let (b63_low, c63_low) = make(cx, 63, 1);
        let (b63_max, c63_max) = make(cx, 63, u64::MAX);
        let (b1, c1) = make(cx, 1, 1);
        cx.budget = 1 << 40;
        let r1 = bigint::binary(cx, BinOp::Add, c63_low, c1).unwrap();
        assert_eq!((1i64 << 40) - cx.budget, 1);
        assert_eq!(
            bigint::view(&r1).to_big(),
            g::add(b63_low.view(), b1.view()).unwrap()
        );
        cx.budget = 1 << 40;
        let r2 = bigint::binary(cx, BinOp::Add, c63_max, c1).unwrap();
        assert_eq!((1i64 << 40) - cx.budget, 2);
        assert_eq!(
            bigint::view(&r2).to_big(),
            g::add(b63_max.view(), b1.view()).unwrap()
        );
    });

    // Termination check at the exact `POLL_WORDS` boundary (`63` succeeds, `64` stops cleanly).
    on_big_stack(|| {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        let a32 = bigint::alloc(iso.cx.rt(), &g::Big::from_parts(false, vec![0xAA; 32]));
        let b31 = bigint::alloc(iso.cx.rt(), &g::Big::from_parts(false, vec![0x55; 31]));
        let b32 = bigint::alloc(iso.cx.rt(), &g::Big::from_parts(false, vec![0x55; 32]));

        // m + n == 63: 0 polls, succeeds even with termination requested and budget == 1.
        iso.terminate_handle().terminate();
        iso.cx.budget = 1;
        assert!(bigint::binary(&mut iso.cx, BinOp::BitXor, a32, b31).is_ok());
        assert_eq!(iso.cx.budget, 1);
        assert!(!iso.cx.rt().terminating.get());

        // m + n == 64: 1 poll, stops with termination pending and no RangeError.
        for op in [BinOp::BitXor, BinOp::Add] {
            iso.terminate_handle().terminate();
            iso.cx.budget = 1;
            assert!(bigint::binary(&mut iso.cx, op, a32, b32).is_err(), "{op:?}");
            assert!(iso.cx.rt().terminating.get(), "{op:?}");
            assert_eq!(
                iso.cx.rt().take_pending(),
                UNDEFINED,
                "{op:?}: no RangeError"
            );
            iso.cx.rt().terminating.set(false);
        }
        iso.verify_heap().unwrap();
    });
}
