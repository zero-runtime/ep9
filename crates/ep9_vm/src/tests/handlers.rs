//! The fast bodies of the hot T0 handlers against the generic operations (the lane "handlers"
//! of 2026-12-22).
//!
//! | Test | It proves |
//! |---|---|
//! | [`a_test_and_the_branch_after_it_run_as_two_instructions`] | the dispatch of a test that takes the branch after it (`interp::dsl::branch_ahead`): the same path and the same accumulator for each test, each boolean, one-byte, `Wide` and `ExtraWide` branches, and no branch at all |
//! | [`a_pair_of_cells_of_one_kind_compares_as_the_generic_equality`] | `profile::cell_pair`: the answer of `===` and `==`, and the bits of `profile::compare_bits`, for every pair of the ToBoolean sweep |
//! | [`typeof_answers_and_records_as_the_generic_operation`] | the `TypeOf` fast body: the atom of `conv::type_of`, one `TypeSet` bit |
//! | [`a_store_that_logs_its_host_is_a_hit_of_the_cold_body`] | the quiet stores (`ic::store_quiet`, `ic::store_global_fast`): the first young value in an old host goes through the barrier in the cold body, the next one in the fast body; a minor GC keeps each value |
//! | [`a_keyed_store_does_what_the_generic_store_does`] | `keyed_ic::fast_set` and its cold body against `property::set_keyed` over array kinds, keys, values, slot states and realms with and without a Proxy as a prototype |
//! | [`a_store_at_the_dense_limit_is_not_done_in_place`] | an elements cell with room up to and past the dense limit (`arr::MAX_LENGTH`; with holes `arr::MAX_HOLEY`): the store below the limit is done in place, the one at the limit makes the array a DICTIONARY |
//! | [`a_keyed_store_that_no_hit_takes_skips_the_hit_path`] | `keyed_ic::cold_front` runs the whole hit path only for a store that it can take |

use ep9_bytecode::{
    FeedbackSlotKind, FunctionBuilder, FunctionFlags, FunctionId, TypeOfLiteral, VerifiedUnit,
};
use ep9_value::Value;

use super::ic::{Site, T, int, object_prototype, object_with, own};
use super::to_bool::{SWEEP, make};
use super::{Asm, config, isolate, meta, on_big_stack, unit};
use crate::frame::{FALSE, HOLE, NULL, TRUE, UNDEFINED};
use crate::profile::{self, CellPair};
use crate::runtime::{Runtime, val};
use crate::{
    Dispatch, ExecOptions, Feedback, Isolate, IsolateConfig, array_buffer as ab, conv, elements,
    feedback, ic, kinds, object, property, proxy, string, tier, typed_array,
};

fn dbl(d: f64) -> u64 {
    Value::double(d).to_bits()
}

/// Every feedback mode of a jitless isolate, and no feedback at all (`u32::MAX`).
fn modes() -> [(ExecOptions, u32); 3] {
    [
        (ExecOptions::jitless(), 0),
        (ExecOptions::jitless().feedback(Feedback::FULL), 0),
        (ExecOptions::jitless(), u32::MAX),
    ]
}

/// An isolate of [`modes`] with the globals `f0`, `f1`, … of `u`.
fn load(d: Dispatch, stress: bool, (exec, threshold): (ExecOptions, u32), u: VerifiedUnit) -> T {
    let c = IsolateConfig {
        feedback_threshold: threshold,
        ..config(d, stress)
    };
    let mut iso = Isolate::new_with(c, exec).unwrap();
    iso.with_cx_checkpoint(|cx| cx.run_script(u, "handlers.js").map(|_| ()))
        .unwrap();
    T { iso }
}

/// A script that defines the globals `f0`, `f1`, … from `fns` (functions 1, 2, …).
fn defines(fns: Vec<FunctionBuilder>) -> VerifiedUnit {
    let mut s = Asm::script(0);
    for i in 0..fns.len() {
        let k = s.b.function_constant(FunctionId(i as u32 + 1));
        s.b.create_closure(k, s.closure, 0);
        s.sta_global(&format!("f{i}"));
    }
    s.b.lda_undefined().return_();
    let mut all = vec![s.finish()];
    all.extend(fns.into_iter().map(|f| f.finish().unwrap()));
    unit("", all)
}

// ---- the branch after a test ------------------------------------------------------------------

/// The tests whose dispatch looks at the next instruction (`interp::dsl::looks_ahead`).
#[derive(Clone, Copy, Debug)]
enum Test {
    Equal,
    EqualStrict,
    Less,
    Greater,
    LessEqual,
    GreaterEqual,
    ReferenceEqual,
    Null,
    Undefined,
    TypeOf(TypeOfLiteral),
    Not,
    ToBooleanNot,
}

const TESTS: [Test; 14] = [
    Test::Equal,
    Test::EqualStrict,
    Test::Less,
    Test::Greater,
    Test::LessEqual,
    Test::GreaterEqual,
    Test::ReferenceEqual,
    Test::Null,
    Test::Undefined,
    Test::TypeOf(TypeOfLiteral::Object),
    Test::TypeOf(TypeOfLiteral::Number),
    Test::TypeOf(TypeOfLiteral::String),
    Test::Not,
    Test::ToBooleanNot,
];

impl Test {
    /// The answer for `a <test> b` (`b` in the accumulator), or `None` if the operands are none
    /// that the instruction takes.
    fn answer(self, a: u64, b: u64) -> Option<bool> {
        let n = |v: u64| val(v).as_number();
        let cmp = |f: fn(f64, f64) -> bool| Some(f(n(a)?, n(b)?));
        Some(match self {
            Test::Equal if n(a).is_some() && n(b).is_some() => n(a) == n(b),
            Test::Equal if a == b => true,
            Test::Equal => {
                let nullish = |v: u64| v == UNDEFINED || v == NULL;
                match (nullish(a), nullish(b)) {
                    (true, true) => true,
                    (true, false) | (false, true) => false,
                    _ if kinds::cell_kind(a) == kinds::cell_kind(b) && kinds::is_cell_bits(a) => {
                        conv::strict_equals(a, b)
                    }
                    // Conversions: other tests have them.
                    _ => return None,
                }
            }
            Test::EqualStrict => conv::strict_equals(a, b),
            Test::Less => cmp(|x, y| x < y)?,
            Test::Greater => cmp(|x, y| x > y)?,
            Test::LessEqual => cmp(|x, y| x <= y)?,
            Test::GreaterEqual => cmp(|x, y| x >= y)?,
            Test::ReferenceEqual => a == b,
            Test::Null => b == NULL,
            Test::Undefined => b == UNDEFINED,
            Test::TypeOf(TypeOfLiteral::Object) => b == NULL || kinds::is_object(b),
            Test::TypeOf(TypeOfLiteral::Number) => n(b).is_some(),
            Test::TypeOf(_) => object::is_string(b),
            Test::Not if b == TRUE || b == FALSE => b == FALSE,
            Test::Not => return None,
            Test::ToBooleanNot => !conv::to_boolean(b),
        })
    }

    fn emit(self, f: &mut FunctionBuilder, cmp: ep9_bytecode::FeedbackSlot) {
        let a = f.parameter(0);
        let b = f.parameter(1);
        f.ldar(b);
        match self {
            Test::Equal => f.test_equal(a, cmp),
            Test::EqualStrict => f.test_equal_strict(a, cmp),
            Test::Less => f.test_less_than(a, cmp),
            Test::Greater => f.test_greater_than(a, cmp),
            Test::LessEqual => f.test_less_than_or_equal(a, cmp),
            Test::GreaterEqual => f.test_greater_than_or_equal(a, cmp),
            Test::ReferenceEqual => f.test_reference_equal(a),
            Test::Null => f.test_null(),
            Test::Undefined => f.test_undefined(),
            Test::TypeOf(t) => f.test_type_of(t),
            Test::Not => f.logical_not(),
            Test::ToBooleanNot => f.to_boolean_logical_not(),
        };
    }
}

/// What follows the test in a function of [`branch_unit`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    /// `Return`: no branch.
    Return,
    /// A jump if the boolean is this one, over this many one-byte instructions.
    JumpIf(bool, usize),
}

const NEXTS: [Next; 5] = [
    Next::Return,
    Next::JumpIf(true, 0),
    Next::JumpIf(false, 0),
    Next::JumpIf(true, 300),
    Next::JumpIf(false, 300),
];

/// `f<i>(a, b)`: the test, then `next`. It returns the boolean itself, or 10 (the branch fell
/// through) or 20 (it jumped) plus the accumulator at that place, as a number.
fn test_function(i: usize, t: Test, next: Next) -> FunctionBuilder {
    let mut f = FunctionBuilder::new(meta(&format!("f{i}"), 2, 0, 0, 0));
    let r = f.new_register();
    let cmp = f.feedback_slot(FeedbackSlotKind::CompareOp);
    let bin = f.feedback_slot(FeedbackSlotKind::BinaryOp);
    t.emit(&mut f, cmp);
    if let Next::JumpIf(on, filler) = next {
        let l = f.new_label();
        if on {
            f.jump_if_true(l);
        } else {
            f.jump_if_false(l);
        }
        f.star(r).lda_smi(10).add(r, bin).return_();
        // The verifier wants no dead end: a second way in, never taken.
        for _ in 0..filler {
            f.lda_zero();
        }
        f.bind(l);
        f.star(r).lda_smi(20).add(r, bin);
    }
    f.return_();
    f
}

/// Every test with every follower, then `ToBooleanLogicalNot` with an `ExtraWide` branch.
fn branch_cases() -> Vec<(Test, Next)> {
    let mut v: Vec<_> = TESTS
        .into_iter()
        .flat_map(|t| NEXTS.map(|n| (t, n)))
        .collect();
    v.push((Test::ToBooleanNot, Next::JumpIf(true, 66_000)));
    v
}

#[test]
fn a_test_and_the_branch_after_it_run_as_two_instructions() {
    use ep9_bytecode::{Instructions, OperandScale as S};
    let cases = branch_cases();
    let make_unit = |cases: &[(Test, Next)]| {
        defines(
            cases
                .iter()
                .enumerate()
                .map(|(i, &(t, n))| test_function(i, t, n))
                .collect(),
        )
    };
    // The branches have the widths that the cases name.
    let u = make_unit(&cases);
    for (i, &(t, n)) in cases.iter().enumerate() {
        let Next::JumpIf(_, filler) = n else { continue };
        let scale = Instructions::new(&u.functions[i + 1].bytecode)
            .map(|x| x.unwrap())
            .find(|x| {
                matches!(
                    x.opcode,
                    ep9_bytecode::Opcode::JumpIfTrue | ep9_bytecode::Opcode::JumpIfFalse
                )
            })
            .map(|x| x.scale);
        let want = match filler {
            0 => S::Single,
            300 => S::Wide,
            _ => S::ExtraWide,
        };
        assert_eq!(scale, Some(want), "{t:?} {n:?}");
    }
    for &d in Dispatch::ALL {
        for mode in modes() {
            let (u, cases) = (u.clone(), cases.clone());
            on_big_stack(move || {
                let mut t = load(d, false, mode, u);
                let rt = t.rt();
                let (s, s2) = (string::new_string(rt, "xy"), string::new_string(rt, "xy"));
                let o = object::new_plain_object(rt);
                let vs = [
                    int(1),
                    int(2),
                    dbl(1.5),
                    dbl(f64::NAN),
                    TRUE,
                    FALSE,
                    NULL,
                    UNDEFINED,
                    s,
                    s2,
                    o,
                ];
                let held = t.keep_all(&vs);
                for (i, &(test, next)) in cases.iter().enumerate() {
                    for a in vs {
                        for b in vs {
                            let Some(yes) = test.answer(a, b) else {
                                continue;
                            };
                            let want = match next {
                                Next::Return => conv::boolean(yes),
                                Next::JumpIf(on, _) => {
                                    int(if on == yes { 20 } else { 10 } + i32::from(yes))
                                }
                            };
                            assert_eq!(
                                t.ok(i, a, b),
                                want,
                                "{} {mode:?} {test:?} {next:?} {a:#x} {b:#x}",
                                d.name()
                            );
                        }
                    }
                }
                t.release_all(held);
            });
        }
    }
}

// ---- two cells of one kind ----------------------------------------------------------------------

#[test]
fn a_pair_of_cells_of_one_kind_compares_as_the_generic_equality() {
    on_big_stack(|| {
        let mut iso = isolate(config(Dispatch::DEFAULT, false));
        // Two values of each entry, and two atoms.
        let mut vs = Vec::new();
        for i in 0..SWEEP.len() {
            for _ in 0..2 {
                vs.push(make(&mut iso.cx, i));
            }
        }
        for name in ["one", "two"] {
            vs.push(crate::atoms::intern_str(&iso.rt, name));
        }
        vs.retain(|&v| v != HOLE);
        let held: Vec<_> = vs.iter().map(|&v| iso.rt.heap.new_global(val(v))).collect();
        let (mut bits, mut values) = (0, 0);
        for &l in &vs {
            for &r in &vs {
                let same_kind = kinds::is_cell_bits(l)
                    && kinds::is_cell_bits(r)
                    && kinds::cell_kind(l) == kinds::cell_kind(r);
                let strict = conv::strict_equals(l, r);
                let label = format!("{l:#x} (kind {}) {r:#x}", kinds::cell_kind(l));
                match profile::cell_pair(l, r) {
                    CellPair::Bits(b) => {
                        bits += 1;
                        assert!(same_kind, "{label}");
                        assert_eq!(l == r, strict, "{label}: ===");
                        let loose = conv::loose_equals(&mut iso.cx, l, r).unwrap();
                        assert_eq!(l == r, loose, "{label}: ==");
                        assert_eq!(b, profile::compare_bits(l, r), "{label}: the record");
                    }
                    CellPair::Value => {
                        values += 1;
                        assert!(same_kind && l != r, "{label}");
                        assert!(object::is_string(l) || kinds::is_bigint(l), "{label}");
                    }
                    CellPair::Other => assert!(!same_kind, "{label}"),
                }
            }
        }
        assert!(bits > 100 && values > 10, "{bits} {values}");
        for h in held {
            iso.rt.heap.drop_global(h);
        }
    });
}

// ---- typeof ---------------------------------------------------------------------------------------

/// `f0(a)`: `return typeof a`.
fn typeof_unit() -> VerifiedUnit {
    let mut f = FunctionBuilder::new(meta("f0", 2, 0, 0, 0));
    let a = f.parameter(0);
    let s = f.feedback_slot(FeedbackSlotKind::TypeOf);
    f.ldar(a).type_of(s).return_();
    defines(vec![f])
}

#[test]
fn typeof_answers_and_records_as_the_generic_operation() {
    for &d in Dispatch::ALL {
        for mode in modes() {
            on_big_stack(move || {
                let mut t = load(d, false, mode, typeof_unit());
                let mut seen = 0;
                for (i, &(row, name, _)) in SWEEP.iter().enumerate() {
                    if row == 16 {
                        continue;
                    }
                    let v = make(&mut t.iso.cx, i);
                    let h = t.keep(v);
                    let bits = profile::type_bits(v);
                    assert_eq!(bits.count_ones(), 1, "{name}");
                    seen |= bits;
                    let want = t.rt().atom(conv::type_of(v));
                    let label = format!("{} {mode:?} {name}", d.name());
                    assert_eq!(t.ok(0, v, UNDEFINED), want, "{label}");
                    if mode.1 == 0 {
                        let got = crate::frame::int32_of(feedback::value(t.vector(0), 0)) as u32;
                        // An `ics_only` isolate records nothing.
                        let want = if mode.0.feedback_mode() == Feedback::FULL {
                            seen
                        } else {
                            0
                        };
                        assert_eq!(got, want, "{label}: the record");
                    }
                    t.release(h);
                }
            });
        }
    }
}

// ---- the stores that log their host --------------------------------------------------------------

#[test]
fn a_store_that_logs_its_host_is_a_hit_of_the_cold_body() {
    let logged = || ic::LOGGED_STORES.with(|c| c.get());
    for &d in Dispatch::ALL {
        on_big_stack(move || {
            let sites = [
                Site::Set("x", false),
                Site::Define("y"),
                Site::StoreGlobal("g"),
            ];
            let c = IsolateConfig {
                feedback_threshold: 0,
                ..config(d, false)
            };
            let mut t = T::new(c, &sites);
            let p = object_prototype(t.rt());
            let global = t.rt().global();
            let kg = super::ic::key(t.rt(), "g");
            crate::props::own_define(t.rt(), global, kg, int(0), object::attr::DEFAULT);
            // `x` holds any value from the start, so a store is never a widening.
            let s0 = string::new_string(t.rt(), "s0");
            let (a, b) = (
                object_with(t.rt(), p, &[("x", s0)]),
                object_with(t.rt(), p, &[("x", s0)]),
            );
            let held = t.keep_all(&[s0, a, b]);
            // Warm sites: a field store, an add of `y`, a global store.
            t.ok(0, a, s0);
            t.ok(1, a, s0);
            t.ok(2, s0, UNDEFINED);
            // Old hosts.
            t.collect();
            let young = |t: &T, n: &str| string::new_string(t.rt(), n);
            let text = |t: &T, o: u64, n: &str| own(t.rt(), o, n).map(string::to_rust_string);
            let label = d.name();
            // An int32 or no cell needs no log; the first cell does, the next one does not.
            let n0 = logged();
            t.ok(0, a, UNDEFINED);
            assert_eq!(logged() - n0, 0, "{label}: no cell");
            let y = young(&t, "first");
            t.ok(0, a, y);
            assert_eq!(logged() - n0, 1, "{label}: an old host");
            let y = young(&t, "second");
            t.ok(0, a, y);
            assert_eq!(logged() - n0, 1, "{label}: a remembered host");
            t.rt().heap.collect_minor();
            assert_eq!(text(&t, a, "x").as_deref(), Some("second"), "{label}");
            // An add installs a shape, which logs an old host whatever the value is.
            t.collect();
            let n0 = logged();
            t.ok(1, b, int(1));
            assert!(logged() - n0 <= 1, "{label}: an add");
            assert_eq!(own(t.rt(), b, "y"), Some(int(1)), "{label}");
            let y = young(&t, "third");
            t.ok(0, b, y);
            t.rt().heap.collect_minor();
            assert_eq!(text(&t, b, "x").as_deref(), Some("third"), "{label}");
            // A global.
            t.collect();
            for n in ["g1", "g2"] {
                let y = young(&t, n);
                t.ok(2, y, UNDEFINED);
                t.rt().heap.collect_minor();
                assert_eq!(text(&t, global, "g").as_deref(), Some(n), "{label}");
            }
            t.iso.verify_heap().unwrap();
            t.release_all(held);
        });
    }
}

// ---- the keyed store -------------------------------------------------------------------------------

/// The arrays of [`a_keyed_store_does_what_the_generic_store_does`].
const ARRAYS: [&str; 32] = [
    "empty",
    "int32",
    "int32 with a hole",
    "double",
    "double with a hole",
    "elements",
    "elements with a hole",
    "new Array(5)",
    "frozen",
    "sealed",
    "not extensible",
    "of another prototype",
    "a dictionary",
    "a prototype",
    "with a property",
    "a plain object",
    "a string",
    "a resizable view",
    "a shared view",
    "a detached view",
    // From here on: a view of 4 elements for each of the 12 element types.
    "Int8",
    "Uint8",
    "Uint8Clamped",
    "Int16",
    "Uint16",
    "Int32",
    "Uint32",
    "BigInt64",
    "BigUint64",
    "Float16",
    "Float32",
    "Float64",
];

/// A new array of the kind `i` of [`ARRAYS`]. GC point.
fn array(rt: &Runtime, i: usize) -> u64 {
    let of = |vs: &[(u32, u64)]| {
        let a = object::new_array(rt, 0);
        for &(j, v) in vs {
            assert!(object::array_set(rt, a, j, v));
        }
        a
    };
    let ints = [(0, int(1)), (1, int(2)), (2, int(3))];
    let s = crate::atoms::intern_str(rt, "s");
    match ARRAYS[i] {
        "empty" => of(&[]),
        "int32" => of(&ints),
        "int32 with a hole" => of(&[(0, int(1)), (2, int(3))]),
        "double" => of(&[(0, dbl(0.5)), (1, int(2)), (2, dbl(2.5))]),
        "double with a hole" => of(&[(0, dbl(0.5)), (2, dbl(2.5))]),
        "elements" => of(&[(0, s), (1, TRUE), (2, dbl(0.5))]),
        "elements with a hole" => of(&[(0, s), (2, int(3))]),
        "new Array(5)" => {
            let a = of(&[]);
            assert!(object::array_set_length(rt, a, 5));
            a
        }
        "frozen" | "sealed" => {
            let a = of(&ints);
            assert!(property::prevent_extensions(rt, a));
            assert!(elements::set_integrity(rt, a, ARRAYS[i] == "frozen"));
            a
        }
        "not extensible" => {
            let a = of(&[(0, int(1)), (2, int(3))]);
            assert!(property::prevent_extensions(rt, a));
            a
        }
        "of another prototype" => {
            let a = of(&ints);
            let p = object::new_object(rt, object::proto_of(a));
            assert!(property::set_prototype_of(rt, a, p));
            a
        }
        "a dictionary" => of(&[(0, int(1)), (5_000_000, int(2))]),
        "a prototype" => {
            let a = of(&[]);
            let _child = object::new_object(rt, a);
            a
        }
        "with a property" => {
            let a = of(&ints);
            let k = crate::atoms::intern_str(rt, "x");
            crate::props::own_define(rt, a, k, int(1), object::attr::DEFAULT);
            a
        }
        "a plain object" => object::new_plain_object(rt),
        "a string" => string::new_string(rt, "abc"),
        name => {
            let b = match name {
                "a resizable view" => ab::allocate(rt, NULL, 16, Some(32)),
                "a shared view" => ab::allocate_shared(rt, NULL, 16, None),
                _ => ab::allocate(rt, NULL, 40, None),
            }
            .unwrap();
            let first = ARRAYS.iter().position(|&n| n == "Int8").unwrap();
            let (t, offset) = if i < first {
                (5, 0)
            } else {
                ((i - first) as u8, 8)
            };
            let v = typed_array::new_view(rt, NULL, t, b, offset, Some(4)).unwrap();
            if name == "a detached view" {
                ab::detach(rt, b, UNDEFINED).unwrap();
            }
            v
        }
    }
}

/// `f0(o, k, v)`: `o[k] = v`; `f1`: the same in strict code.
fn store_unit() -> VerifiedUnit {
    let f = |i: usize| {
        let mut m = meta(&format!("f{i}"), 3, 0, 0, 0);
        if i == 1 {
            m.flags = FunctionFlags::STRICT | FunctionFlags::SIMPLE_PARAMETERS;
        }
        let mut f = FunctionBuilder::new(m);
        let (o, k, v) = (f.parameter(0), f.parameter(1), f.parameter(2));
        let s = f.feedback_slot(FeedbackSlotKind::StoreKeyed);
        f.ldar(v).set_keyed_property(o, k, s).return_();
        f
    };
    defines(vec![f(0), f(1)])
}

/// What a store left: whether it threw, the length, the elements kind, the first 12 elements and
/// the own property `x`.
type Left = (bool, Option<u32>, u8, Vec<Option<u64>>, Option<u64>);

fn left(rt: &Runtime, o: u64, threw: bool) -> Left {
    if object::is_string(o) {
        return (threw, None, 0, Vec::new(), None);
    }
    let is_array = kinds::is_array(o);
    let el = |i: u32| {
        if is_array {
            object::array_get(o, i)
        } else if kinds::is_view_kind(kinds::cell_kind(o)) {
            let v = typed_array::get_element(rt, o, f64::from(i));
            // A new cell at each read: no store here writes a BigInt.
            Some(if kinds::is_bigint(v) {
                conv::boolean(conv::to_boolean(v))
            } else {
                v
            })
        } else {
            object::element_get(o, i)
        }
    };
    (
        threw,
        is_array.then(|| object::array_len(o)),
        elements::kind_of(o),
        (0..12).map(el).collect(),
        own(rt, o, "x"),
    )
}

/// The state of the slot before a store.
#[derive(Clone, Copy, Debug)]
enum Slot {
    New,
    /// The key half names the shape of the receiver.
    Mono,
    Mega,
}

/// Every array of [`ARRAYS`], every key and value here, sloppy and strict: the store through the
/// handlers leaves what `property::set_keyed` leaves on a second array of the same kind.
fn keyed_stores(t: &mut T, feedback: bool, label: &str) {
    let rt = t.rt();
    let s = string::new_string(rt, "value");
    let values = [
        int(9),
        int(-1),
        int(300),
        int(i32::MIN),
        dbl(2.25),
        dbl(1e300),
        dbl(f64::NAN),
        dbl(-0.0),
        TRUE,
        UNDEFINED,
        NULL,
        s,
        object::new_plain_object(rt),
    ];
    let keys = [
        int(0),
        int(1),
        int(2),
        int(3),
        int(4),
        int(7),
        int(100),
        int(-1),
        dbl(1.5),
        crate::atoms::intern_str(rt, "x"),
        crate::atoms::intern_str(rt, "1"),
    ];
    let held = t.keep_all(&values);
    // The vector of each function.
    let first = array(t.rt(), 1);
    for f in ["f0", "f1"] {
        let f = t.iso.global_raw(f).unwrap();
        let args = [val(first), val(int(0)), val(int(0))];
        t.iso.call_raw(f, Value::UNDEFINED, &args).unwrap();
    }
    let states: &[Slot] = if feedback {
        &[Slot::New, Slot::Mono, Slot::Mega]
    } else {
        &[Slot::New]
    };
    for (i, &kind) in ARRAYS.iter().enumerate() {
        for k in keys {
            for v in values {
                for &state in states {
                    // No key half names a FROZEN shape (such a store goes cold before), and a
                    // string has none.
                    if ["frozen", "a string"].contains(&kind) && matches!(state, Slot::Mono) {
                        continue;
                    }
                    for strict in [false, true] {
                        let (a, b) = (array(t.rt(), i), array(t.rt(), i));
                        let h = t.keep_all(&[a, b]);
                        if feedback {
                            let vec = t.vector(usize::from(strict));
                            let key = match state {
                                Slot::New => UNDEFINED,
                                Slot::Mono => crate::shape::shape_of(a),
                                Slot::Mega => HOLE,
                            };
                            let at = feedback::fv::SLOTS + feedback::fv::KEY;
                            object::wr(&t.rt().heap, object::cell(vec), at, key);
                        }
                        let f = t.iso.global_raw(["f0", "f1"][usize::from(strict)]).unwrap();
                        let args = [val(a), val(k), val(v)];
                        let threw = t.iso.call_raw(f, Value::UNDEFINED, &args).is_err();
                        let got = left(t.rt(), a, threw);
                        let r = property::set_keyed(&mut t.iso.cx, b, k, v, strict);
                        let want = left(t.rt(), b, r.is_err());
                        if r.is_err() {
                            t.iso.cx.rt().take_pending();
                        }
                        assert_eq!(
                            got, want,
                            "{label} {kind} [{k:#x}] = {v:#x} {state:?} strict={strict}"
                        );
                        if kinds::is_array(a) {
                            elements::check(a).unwrap();
                        }
                        t.release_all(h);
                    }
                }
            }
        }
    }
    t.release_all(held);
    t.collect();
}

#[test]
fn a_keyed_store_does_what_the_generic_store_does() {
    for &d in Dispatch::ALL {
        for mode in modes() {
            on_big_stack(move || {
                let mut t = load(d, false, mode, store_unit());
                let grown = || crate::keyed_ic::GROW_HITS.with(|c| c.replace(0));
                grown();
                let label = format!("{} {mode:?}", d.name());
                keyed_stores(&mut t, mode.1 == 0, &label);
                let before = grown();
                assert!(before > 0, "{label}: no grow case");
                let views = crate::keyed_ic::FIXED_VIEW_HITS.with(|c| c.replace(0));
                assert!(views > 0, "{label}: no view case");
                // A Proxy as a prototype (static fuse 6 pops, fuse 11 does not): the same
                // stores, and as many of them in place.
                let cx = &mut t.iso.cx;
                let (x, y) = (
                    object::new_plain_object(cx.rt()),
                    object::new_plain_object(cx.rt()),
                );
                let p = proxy::proxy_create(cx, x, y).unwrap();
                let o = object::new_plain_object(cx.rt());
                assert!(property::set_prototype_of(cx.rt(), o, p));
                assert!(crate::shape::proto_index_keys(cx.rt()));
                keyed_stores(&mut t, mode.1 == 0, &format!("{label} after a Proxy"));
                let after = grown();
                assert!(after > 0 && after <= before, "{label}: {after} of {before}");
                // An index key on `Array.prototype`: no store in place, the same results.
                let rt = t.rt();
                let ap = rt.root(crate::runtime::Root::ArrayPrototype);
                assert!(object::array_set(rt, ap, 3, int(7)));
                keyed_stores(&mut t, mode.1 == 0, &format!("{label} after an index key"));
                assert_eq!(grown(), 0, "{label}: a grow case under an index key");
            });
        }
    }
}

/// Old arrays that take young values: a present element, a hole, an append; monomorphic and
/// megamorphic. The minor GC after each store keeps the value, and the heap verifier finds no
/// store without the barrier.
#[test]
fn a_keyed_store_into_an_old_array_keeps_a_young_value() {
    for &d in Dispatch::ALL {
        on_big_stack(move || {
            let mode = (ExecOptions::jitless().feedback(Feedback::FULL), 0);
            let mut t = load(d, false, mode, store_unit());
            let s = string::new_string(t.rt(), "old");
            // Room for 2000 elements: a large object, whose stores log each time.
            for n in [4, 2000] {
                let a = object::new_array(t.rt(), 0);
                for i in 0..n {
                    assert!(object::array_set(t.rt(), a, i, s));
                }
                // The last 2 are appends then, with room in the elements cell.
                assert!(object::array_set_length(t.rt(), a, n - 2));
                let h = t.keep_all(&[s, a]);
                t.collect();
                let f = t.iso.global_raw("f0").unwrap();
                for (round, mega) in [(0, false), (1, false), (2, true), (3, true)] {
                    if mega {
                        let at = feedback::fv::SLOTS + feedback::fv::KEY;
                        let vec = t.vector(0);
                        object::wr(&t.rt().heap, object::cell(vec), at, HOLE);
                    }
                    for i in [0, 1, n - 2, n - 1] {
                        let text = format!("{n} {round} {i}");
                        let v = string::new_string(t.rt(), &text);
                        let args = [val(a), val(int(i as i32)), val(v)];
                        t.iso.call_raw(f, Value::UNDEFINED, &args).unwrap();
                        t.rt().heap.collect_minor();
                        let got = object::array_get(a, i).map(string::to_rust_string);
                        assert_eq!(got, Some(text), "{}", d.name());
                    }
                    t.collect();
                }
                t.release_all(h);
            }
        });
    }
}

/// An elements cell can have more slots than the dense limit, but no dense element may be there: a
/// store at the limit moves the array to DICTIONARY, and `delete` finds the element. The store just
/// below the limit is done in place. The limit is `arr::MAX_LENGTH`, and `arr::MAX_HOLEY` for an array
/// with holes whose store is not past that. One dispatch only: the elements cells are 1 GiB and 512
/// MiB.
#[test]
fn a_store_at_the_dense_limit_is_not_done_in_place() {
    use object::arr::{MAX_HOLEY, MAX_LENGTH};
    for (room, limit) in [(MAX_LENGTH + 2, MAX_LENGTH), (MAX_HOLEY, MAX_HOLEY)] {
        on_big_stack(move || store_at_the_dense_limit(room, limit));
    }
}

/// `limit` is the dense limit of an array with holes that has a cell with `room` slots.
fn store_at_the_dense_limit(room: u32, limit: u32) {
    let mode = (ExecOptions::jitless().feedback(Feedback::FULL), 0);
    let mut t = load(Dispatch::RELEASE, false, mode, store_unit());
    // `[0.5, , 0.5]`, then the same elements in a cell with `room` slots.
    let a = object::new_array(t.rt(), 0);
    let h = t.keep_all(&[a]);
    let e = elements::new_double_cell(t.rt(), room as usize);
    let at = |i: u32| object::delems::DATA + 8 * i as usize;
    for i in [0, 2] {
        assert!(object::array_set(t.rt(), a, i, dbl(0.5)));
        object::raw_set(e, at(i), object::double_bits(dbl(0.5)));
    }
    let word = e.to_value().to_bits();
    object::wr(&t.rt().heap, object::cell(a), object::obj::ELEMENTS, word);
    let f = t.iso.global_raw("f0").unwrap();
    let store = |t: &mut T, i: u32, v: u64| {
        crate::keyed_ic::GROW_HITS.with(|c| c.set(0));
        let args = [val(a), val(int(i as i32)), val(v)];
        t.iso.call_raw(f, Value::UNDEFINED, &args).unwrap();
        crate::keyed_ic::GROW_HITS.with(|c| c.get())
    };
    let below = store(&mut t, limit - 1, dbl(1.5));
    assert_eq!(below, 1, "below the limit: in place");
    assert_eq!(object::array_get(a, limit - 1), Some(dbl(1.5)));
    // 3 elements again, so the move to DICTIONARY has few to look at.
    object::raw_set(e, at(limit - 1), object::delems::HOLE);
    object::set_array_len(t.rt(), a, 3);
    let past = store(&mut t, limit, dbl(2.5));
    assert_eq!(past, 0, "at the limit: not in place");
    assert_eq!(elements::kind_of(a), elements::kind::DICTIONARY);
    assert_eq!(object::array_len(a), limit + 1);
    elements::check(a).unwrap();
    let cx = &mut t.iso.cx;
    let i = u64::from(limit);
    assert_eq!(property::get_index(cx, a, i).unwrap(), dbl(2.5));
    assert!(property::delete_index(cx, a, i, false).unwrap());
    assert_eq!(property::get_index(cx, a, i).unwrap(), UNDEFINED);
    assert_eq!(property::get_index(cx, a, 2).unwrap(), dbl(0.5));
    t.release_all(h);
}

// ---- the element of an array literal ---------------------------------------------------------------

/// `f0(a, k, v)`: `v` as element `k` of the array literal `a`; the result is `v`.
fn literal_unit() -> VerifiedUnit {
    let mut f = FunctionBuilder::new(meta("f0", 3, 0, 0, 0));
    let (a, k, v) = (f.parameter(0), f.parameter(1), f.parameter(2));
    let s = f.feedback_slot(FeedbackSlotKind::StoreInArrayLiteral);
    f.ldar(v).sta_in_array_literal(a, k, s).return_();
    defines(vec![f])
}

/// Every array of [`ARRAYS`], every key and value here: the element store of an array literal
/// leaves what CreateDataProperty leaves on a second array of the same kind, and the slot gets the
/// bits that the cold path records. The stores in place (`keyed_ic::literal_element`) are the
/// missing elements inside the capacity of an extensible Array that is no prototype, with a value of
/// its elements kind; an index key on `Array.prototype` changes nothing, because a define asks no
/// prototype.
#[test]
fn an_element_of_an_array_literal_is_what_the_generic_define_leaves() {
    let hits = || crate::keyed_ic::LITERAL_HITS.with(|c| c.replace(0));
    for &d in Dispatch::ALL {
        for mode in modes() {
            on_big_stack(move || {
                let mut t = load(d, false, mode, literal_unit());
                let feedback = mode.1 == 0;
                let rt = t.rt();
                let s = string::new_string(rt, "value");
                let o = object::new_plain_object(rt);
                let x = crate::atoms::intern_str(rt, "x");
                let values = [
                    int(9),
                    int(i32::MIN),
                    dbl(2.25),
                    dbl(f64::NAN),
                    dbl(-0.0),
                    TRUE,
                    UNDEFINED,
                    s,
                    o,
                ];
                let keys = [
                    int(0),
                    int(1),
                    int(2),
                    int(3),
                    int(4),
                    int(7),
                    int(100),
                    int(-1),
                    dbl(1.5),
                    // Its low half is the index 1, which is a hole in some of the arrays.
                    dbl(f64::from_bits(1.5f64.to_bits() + 1)),
                    x,
                ];
                let held = t.keep_all(&values);
                // The vector of the function.
                let (first, f) = (array(t.rt(), 1), t.iso.global_raw("f0").unwrap());
                let args = [val(first), val(int(0)), val(int(0))];
                t.iso.call_raw(f, Value::UNDEFINED, &args).unwrap();
                for round in 0..2 {
                    let (mut in_place, mut double_holes) = (0, 0);
                    hits();
                    for (i, &kind) in ARRAYS.iter().enumerate() {
                        for k in keys {
                            for v in values {
                                let (a, b) = (array(t.rt(), i), array(t.rt(), i));
                                let h = t.keep_all(&[a, b]);
                                let label =
                                    format!("{} {mode:?} {kind} [{k:#x}] = {v:#x}", d.name());
                                let before = left(t.rt(), a, false);
                                let bits = |t: &T| {
                                    let v = t.vector(0);
                                    feedback::value(v, 0) as u32
                                };
                                if feedback {
                                    let at = feedback::fv::SLOTS + feedback::fv::VALUE;
                                    let vec = t.vector(0);
                                    object::wr(&t.rt().heap, object::cell(vec), at, int(0));
                                }
                                let records = feedback && crate::exec::records(t.rt());
                                let want_bits = records.then(|| crate::profile::keyed_bits(a, k));
                                let args = [val(a), val(k), val(v)];
                                let r = t.iso.call_raw(f, Value::UNDEFINED, &args);
                                let got = left(t.rt(), a, r.is_err());
                                if let Ok(r) = r {
                                    assert_eq!(r.to_bits(), v, "{label}: the accumulator");
                                }
                                let cx = &mut t.iso.cx;
                                let r = !object::is_object(b)
                                    || property::define_keyed(cx, b, k, v).is_err();
                                t.iso.cx.rt().take_pending();
                                assert_eq!(got, left(t.rt(), b, r), "{label}");
                                if let Some(want) = want_bits {
                                    assert_eq!(bits(&t), want, "{label}: the record");
                                }
                                if kinds::is_array(a) {
                                    elements::check(a).unwrap();
                                }
                                let n = hits();
                                in_place += n;
                                if kind == "double with a hole" && k == int(1) {
                                    double_holes += n;
                                }
                                // In place: a new element, and the same elements kind.
                                assert!(
                                    n == 0 || (got.3 != before.3 && got.2 == before.2),
                                    "{label}"
                                );
                                assert!(
                                    n == 0
                                        || ![
                                            "frozen",
                                            "sealed",
                                            "not extensible",
                                            "a prototype",
                                            "a dictionary"
                                        ]
                                        .contains(&kind),
                                    "{label}: in place"
                                );
                                t.release_all(h);
                            }
                        }
                    }
                    assert!(
                        in_place >= 40,
                        "{} {in_place}: too few stores in place",
                        d.name()
                    );
                    // The hole of a double array has another word: the 5 numbers of `values` go there.
                    assert_eq!(double_holes, 5, "{}", d.name());
                    if round == 0 {
                        // An index key on `Array.prototype`: a define asks no prototype.
                        let rt = t.rt();
                        let ap = rt.root(crate::runtime::Root::ArrayPrototype);
                        assert!(object::array_set(rt, ap, 1, int(7)));
                    }
                }
                t.release_all(held);
            });
        }
    }
}

/// Old literals that take young values: the minor GC after each store keeps the value.
#[test]
fn an_element_of_an_old_array_literal_keeps_a_young_value() {
    for &d in Dispatch::ALL {
        on_big_stack(move || {
            let mode = (ExecOptions::jitless().feedback(Feedback::FULL), 0);
            let mut t = load(d, false, mode, literal_unit());
            let s = string::new_string(t.rt(), "old");
            // Room for 2000 elements: a large object, whose stores log each time.
            for n in [4, 2000] {
                let a = object::new_array(t.rt(), 0);
                for i in 0..n {
                    assert!(object::array_set(t.rt(), a, i, s));
                }
                for i in [1, n - 1] {
                    assert!(object::array_set(t.rt(), a, i, HOLE));
                }
                let h = t.keep_all(&[s, a]);
                t.collect();
                let f = t.iso.global_raw("f0").unwrap();
                for i in [1, n - 1] {
                    let text = format!("{n} {i}");
                    let v = string::new_string(t.rt(), &text);
                    let args = [val(a), val(int(i as i32)), val(v)];
                    t.iso.call_raw(f, Value::UNDEFINED, &args).unwrap();
                    t.rt().heap.collect_minor();
                    let got = object::array_get(a, i).map(string::to_rust_string);
                    assert_eq!(got, Some(text), "{}", d.name());
                }
                t.iso.verify_heap().unwrap();
                t.release_all(h);
            }
        });
    }
}

/// The cold body runs the whole hit path (`keyed_ic::set_whole`) only for an int32 key on an
/// Array with room or on a view: no other store can hit there.
#[test]
fn a_keyed_store_that_no_hit_takes_skips_the_hit_path() {
    for &d in Dispatch::ALL {
        on_big_stack(move || {
            let mode = (ExecOptions::jitless().feedback(Feedback::FULL), 0);
            let mut t = load(d, false, mode, store_unit());
            let x = crate::atoms::intern_str(t.rt(), "x");
            let cases = [
                ("a plain object", x, 0),
                ("a plain object", int(1), 0),
                ("a plain object", dbl(1.5), 0),
                ("a string", int(1), 0),
                ("int32", x, 0),
                // No room: the store allocates.
                ("empty", int(0), 0),
                ("a dictionary", int(1), 0),
                // A new site: the hit path makes its state.
                ("int32", int(1), 1),
                ("a resizable view", int(1), 1),
            ];
            for (kind, k, runs) in cases {
                let o = array(t.rt(), ARRAYS.iter().position(|&n| n == kind).unwrap());
                let h = t.keep_all(&[o]);
                let f = t.iso.global_raw("f0").unwrap();
                crate::keyed_ic::FRONT_RUNS.with(|c| c.set(0));
                let args = [val(o), val(k), val(int(7))];
                t.iso.call_raw(f, Value::UNDEFINED, &args).unwrap();
                let got = crate::keyed_ic::FRONT_RUNS.with(|c| c.get());
                assert_eq!(got, runs, "{} {kind} [{k:#x}]", d.name());
                if !object::is_string(o) {
                    let cx = &mut t.iso.cx;
                    let r = property::get_keyed(cx, o, k).unwrap();
                    assert_eq!(r, int(7), "{} {kind} [{k:#x}]", d.name());
                }
                t.release_all(h);
            }
        });
    }
}

/// Under the feedback mode `window` the two stores in place of the cold bodies (`keyed_ic::literal_element`,
/// `keyed_ic::cold_front`) leave their record only in a function with the mark.
#[test]
fn a_store_in_place_records_as_its_function_says() {
    static NONE: tier::TierHooks = tier::TierHooks {
        on_hot: |_, _, _| {},
        on_osr: |_, _, _| 0,
        on_invalidate: |_, _| {},
    };
    let exec = ExecOptions::jit().tier_hooks(&NONE, tier::TierStart::Sampled);
    if !exec.preset().available() {
        return;
    }
    let mode = (exec.feedback(Feedback::WINDOW), 0);
    // An element inside the capacity of a literal, and one of a view that the fast body leaves.
    for (u, kind, k) in [
        (literal_unit as fn() -> VerifiedUnit, "int32", 3),
        (store_unit, "a resizable view", 1),
    ] {
        // With code: it records. Refused: not.
        for (word, want) in [(1 << 24, true), (2 << 24, false)] {
            on_big_stack(move || {
                let mut t = load(Dispatch::DEFAULT, false, mode, u());
                let runs =
                    || crate::keyed_ic::LITERAL_HITS.get() + crate::keyed_ic::FRONT_RUNS.get();
                let i = ARRAYS.iter().position(|&n| n == kind).unwrap();
                let (f, a, before) = (t.iso.global_raw("f0").unwrap(), array(t.rt(), i), runs());
                let fi = object::function_info(f.to_bits());
                tier::set_word(t.rt(), fi, word);
                let args = [val(a), val(int(k)), val(int(9))];
                t.iso.call_raw(f, Value::UNDEFINED, &args).unwrap();
                assert_eq!(runs(), before + 1, "the store in place ran");
                let v = feedback::vector(fi).expect("a vector");
                assert_eq!(feedback::value(v, 0) != int(0), want);
            });
        }
    }
}
