//! One test for each rule that makes a fact, and one for the programs where the rule must stay silent.

mod common;

use common::{module, modules, script};
use ep9_bytecode::UnitString;
use ep9_facts::{
    Access, BinaryHint, CompareHint, ElementsKind, ElementsKindSet, FieldRep, FunctionRef, IcState,
    KeyRef, KeyedHint, PropertyFacts, SlotFacts, TypeSet, ViewSet,
};

const INT: BinaryHint = BinaryHint::INT32;
const PAST: BinaryHint = BinaryHint::INT32_OVERFLOW;
const NUMBER: BinaryHint = BinaryHint::NUMBER;

fn property(f: &Option<SlotFacts>) -> &PropertyFacts {
    match f {
        Some(SlotFacts::LoadNamed(p) | SlotFacts::StoreNamed(p) | SlotFacts::DefineNamedOwn(p)) => {
            p
        }
        other => panic!("no property record: {other:?}"),
    }
}

/// The place (index, room) of the only case.
fn place(f: &Option<SlotFacts>) -> (u16, u16) {
    let p = property(f);
    assert_eq!(p.state, IcState::Monomorphic);
    match &p.cases[0].access {
        Access::OwnField { field } => (*field, p.cases[0].receiver.capacity),
        Access::AddField { field, to } => (*field, to.capacity),
        other => panic!("no field: {other:?}"),
    }
}

fn hint(f: &Option<SlotFacts>) -> BinaryHint {
    match f {
        Some(SlotFacts::BinaryOp(h)) => *h,
        other => panic!("no operator record: {other:?}"),
    }
}

/// The functions that a call goes to, by their number.
fn targets(f: &Option<SlotFacts>) -> Vec<u32> {
    match f {
        Some(SlotFacts::Call(c)) => c
            .callees
            .targets
            .iter()
            .map(|t| match t {
                FunctionRef::Js { function, .. } => *function,
                FunctionRef::Builtin(id) => 0x1_0000 + u32::from(*id),
            })
            .collect(),
        other => panic!("no call record: {other:?}"),
    }
}

// ---- fields ---------------------------------------------------------------------------------------

#[test]
fn the_fields_of_a_class_have_a_place_and_a_kind() {
    let l = module(
        "class P { constructor(x, y) { this.x = x; this.y = y; } sum() { return this.x + this.y; } }
         let t = 0; for (let i = 0; i < 9; i++) t = new P(i, 0.5).sum(); print(t);",
    );
    assert_eq!(place(&l.stores("P", "x")[0]), (0, 2));
    assert_eq!(place(&l.stores("P", "y")[0]), (1, 2));
    let (x, y) = (&l.loads("sum", "x")[0], &l.loads("sum", "y")[0]);
    assert_eq!((place(x), place(y)), ((0, 2), (1, 2)));
    assert_eq!(property(x).values, TypeSet::INT32);
    assert_eq!(property(y).values, TypeSet::DOUBLE);
    assert_eq!(hint(&l.ops("sum", "Add")[0]), INT | NUMBER);
    // The first store finds an object with no field, and gives one with `x`.
    match &property(&l.stores("P", "x")[0]).cases[0] {
        c if c.receiver.keys.is_empty() => {}
        c => panic!("the object before the store has {:?}", c.receiver.keys),
    }
}

/// The store of optimized code must fit the field of the live object, which has the kind of all values that it got.
#[test]
fn a_field_has_the_kind_of_its_values() {
    let l = module(
        "class P { late; constructor(i) { this.int = i; this.part = i * 0.5; this.text = i ? 'a' : null; this.both = i ? 1 : 'b'; this.late = i; } \
           get() { return this.int; } }
         let t = 0; for (let i = 0; i < 9; i++) t += new P(i).get(); print(t);",
    );
    let load = &l.loads("get", "int")[0];
    let s = &property(load).cases[0].receiver;
    let kind = |name: &str| {
        let key = |k: &KeyRef| matches!(k, KeyRef::String(t) if *t == UnitString::new(name));
        let i = s.keys.iter().position(|(k, _)| key(k)).expect("the name");
        s.fields[i].rep
    };
    assert_eq!(kind("int"), FieldRep::Int32);
    assert_eq!(kind("part"), FieldRep::Double);
    assert_eq!(kind("text"), FieldRep::Heap);
    assert_eq!(kind("both"), FieldRep::Any);
    // `undefined` first, then a number.
    assert_eq!(kind("late"), FieldRep::Any);
}

#[test]
fn a_derived_class_has_the_names_of_its_parent_first_and_the_wide_room() {
    let l = module(
        "class A { constructor() { this.a = 1; } }
         class B extends A { b = 2; constructor() { super(); this.c = 3; } get() { return this.c + this.b + this.a; } }
         print(new B().get());",
    );
    assert_eq!(place(&l.loads("get", "a")[0]), (0, 8));
    assert_eq!(place(&l.loads("get", "b")[0]), (1, 8));
    assert_eq!(place(&l.loads("get", "c")[0]), (2, 8));
}

#[test]
fn a_name_after_a_line_that_may_not_run_has_no_place() {
    let l = module(
        "class A { constructor(k) { this.a = 1; if (k) this.b = 2; this.c = 3; } get() { return this.a + this.c; } }
         print(new A(1).get() + new A(0).get());",
    );
    assert_eq!(place(&l.loads("get", "a")[0]).0, 0);
    assert_eq!(l.loads("get", "c")[0], None);
}

#[test]
fn a_name_has_a_place_where_the_lines_before_it_ran_too() {
    let l = module(
        "class P { constructor(x) { this.a = 1; if (x > 1) { this.b = 2; this.c = 3; } this.d = 4; } \
           get() { return this.a + this.b + this.c + this.d; } }
         print(new P(1).get());",
    );
    // An object that has `c` went through the block, so it has `b` too. `d` comes with and without them.
    assert_eq!(place(&l.loads("get", "a")[0]), (0, 4));
    assert_eq!(place(&l.loads("get", "c")[0]), (2, 4));
    assert_eq!(l.loads("get", "d"), [None]);
}

#[test]
fn the_names_that_one_method_adds_come_after_the_constructor() {
    let l = module(
        "class P { constructor() { this.a = 1; } start() { this.b = 2; this.c = 3; } \
           get() { return this.c; } }
         const p = new P(); p.start(); print(p.get());",
    );
    assert_eq!(place(&l.loads("get", "c")[0]).0, 2);
    // Two methods may run in any order.
    let l = module(
        "class P { constructor() { this.a = 1; } one(x) { if (x) this.b = 2; } two() { this.c = 3; } \
           get() { return this.c; } }
         const p = new P(); p.one(0); p.two(); print(p.get());",
    );
    assert_eq!(l.loads("get", "c"), [None]);
}

#[test]
fn classes_of_the_old_style_have_the_names_and_the_room_of_their_parents() {
    let class = |name: &str, parent: &str, own: &str| {
        format!(
            "var {name} = (function (_super) {{ extend({name}, _super); \
               function {name}(k) {{ _super.call(this, k); {own} }} return {name}; }})({parent});\n"
        )
    };
    let mut text = "function extend(d, b) { function T() { this.constructor = d; } T.prototype = b.prototype; \
           d.prototype = new T(); }
         function Base(k) { this.k = k; this.a = 1; this.b = 2; this.c = 3; this.d = 4; this.e = 5; this.f = 6; \
           this.g = 7; }\n"
        .to_string();
    // More classes than a value names.
    for i in 0..7 {
        text += &class(&format!("C{i}"), "Base", "");
    }
    text += &class("Last", "C6", "this.x = 1; this.y = 2;");
    text += "function read(o) { return o.y + o.k; } print(read(new Last(1)));";
    let l = script(&text);
    assert_eq!(place(&l.loads("read", "y")[0]), (9, 11));
    assert_eq!(place(&l.loads("read", "k")[0]), (0, 11));
}

#[test]
fn a_namespace_in_parts_is_one_object() {
    let l = script(
        "var N; (function (N) { N.one = 1; (function (E) { E.a = 1; E.b = 2; })(N.E || (N.E = {})); N.two = 2; }) \
           (N || (N = {}));
         (function (N) { N.three = 3; })(N || (N = {}));
         function read() { return N.three + N.E.b; } print(read());",
    );
    // one, E, two, three
    assert_eq!(place(&l.loads("read", "three")[0]), (3, 4));
    assert_eq!(place(&l.loads("read", "b")[0]), (1, 4));
}

#[test]
fn an_unknown_receiver_is_the_class_that_has_the_field() {
    let text = "class Cpu { constructor() { this.pc = 0; this.memory = [0]; } } \
         export function step(cpu) { return cpu.pc + 1; } export function get(o) { return o.length; } \
         export const cpu = new Cpu();";
    let l = module(text);
    assert_eq!(place(&l.loads("step", "pc")[0]), (0, 2));
    // A built-in object can have it as well.
    assert_eq!(l.loads("get", "length"), [None]);
    // Five classes: no guess.
    let many: String = (0..5)
        .map(|i| {
            format!("class C{i} {{ constructor() {{ this.z{i} = 0; this.pc = 0; }} }} new C{i}();")
        })
        .collect();
    let l = module(&(many + "export function step(cpu) { return cpu.pc + 1; } step(new C0());"));
    assert_eq!(l.loads("step", "pc"), [None]);
}

/// Rule O6 of `heap.rs`: only code that nothing calls stores `late`, so its value comes from outside.
#[test]
fn a_field_with_no_value_in_the_program_may_be_anything() {
    let l = module(
        "export function f(o) { return o.late | 0; } function g(o, v) { o.late = v; } print(f({}));",
    );
    assert_eq!(hint(&l.ops("f", "BitwiseOrSmi")[0]), INT);
}

#[test]
fn a_method_after_one_that_may_not_be_there_has_no_place_in_the_prototype() {
    let text = |test: &str| {
        format!(
            "function P() {{ this.v = 1; }} function setup(k) {{ {test} P.prototype.a = function () {{ return 1; }}; \
               P.prototype.b = function () {{ return 2; }}; }} setup(0); function use(p) {{ return p.b(); }} print(use(new P()));"
        )
    };
    let depth = |f: &Option<SlotFacts>| match &property(f).cases[0].access {
        Access::ProtoField { depth, field, .. } => (*depth, *field),
        other => panic!("{other:?}"),
    };
    assert_eq!(depth(&module(&text("")).loads("use", "b")[0]), (1, 2));
    assert_eq!(module(&text("if (k)")).loads("use", "b"), [None]);
}

#[test]
fn an_accessor_of_a_literal_has_a_place_and_no_value() {
    let l = module(
        "const o = { get a() { return 1; }, b: 2 }; function f(p) { return p.a + p.b; } print(f(o));",
    );
    assert_eq!(place(&l.loads("f", "b")[0]).0, 1);
    let load = &l.loads("f", "a")[0];
    let access = &property(load).cases[0].access;
    assert!(
        matches!(access, Access::Getter { depth: 0, .. }),
        "{access:?}"
    );
}

/// `value` is a field of what `next()` gives and of a property descriptor too.
#[test]
fn a_name_that_an_object_of_the_engine_has_names_no_class() {
    let l = module(
        "class Box { constructor() { this.value = 1; this.own = 2; } } export const box = new Box(); \
         export function f(it) { return it.next().value; } export function g(o) { return o.own; }",
    );
    assert_eq!(l.loads("f", "value"), [None]);
    assert_eq!(place(&l.loads("g", "own")[0]), (1, 2));
}

#[test]
fn a_copy_of_an_object_has_the_kinds_but_no_places() {
    let l = module(
        "const o = { a: 1, b: 2 }; function f(p) { return p.a * 2; } print(f({ ...o, c: 3 }));",
    );
    assert_eq!(l.loads("f", "a"), [None]);
    assert_eq!(hint(&l.ops("f", "MulSmi")[0]), INT);
}

#[test]
fn a_helper_that_the_constructor_calls_adds_its_names() {
    let l = module(
        "function Base(x) { this.x = x; }
         function Sub(x) { Base.call(this, x); this.init(); }
         Sub.prototype.init = function init() { this.y = 1; };
         Sub.prototype.get = function get() { return this.x + this.y; };
         print(new Sub(2).get());",
    );
    assert_eq!(place(&l.loads("get", "x")[0]).0, 0);
    assert_eq!(place(&l.loads("get", "y")[0]).0, 1);
}

#[test]
fn an_object_literal_has_its_names_in_order() {
    let l = module(
        "function f(o) { return o.b; }
         let t = 0; for (let i = 0; i < 9; i++) t += f({ a: 1, b: i }); print(t);
         function g(o) { return o.y; } function make() { const o = {}; o.x = 1; o.y = 2; return o; } print(g(make()));",
    );
    assert_eq!(place(&l.loads("f", "b")[0]), (1, 2));
    assert_eq!(place(&l.loads("g", "y")[0]), (1, 4));
}

#[test]
fn a_site_with_two_classes_has_two_cases_and_one_with_five_has_none() {
    let class = |n: u32| format!("class C{n} {{ constructor() {{ this.v = {n}; }} }}\n");
    let all: String = (0..5).map(class).collect();
    let l = module(&format!(
        "{all} function two(o) {{ return o.v; }} function five(o) {{ return o.v; }}
         print(two(new C0()) + two(new C1()));
         print(five(new C0()) + five(new C1()) + five(new C2()) + five(new C3()) + five(new C4()));"
    ));
    let p = l.loads("two", "v");
    assert_eq!(
        (property(&p[0]).state, property(&p[0]).cases.len()),
        (IcState::Polymorphic, 2)
    );
    assert_eq!(l.loads("five", "v")[0], None);
}

#[test]
fn a_method_gets_only_the_receivers_that_find_it() {
    let l = module(
        "class A { constructor() { this.a = 1; } area() { return this.a; } }
         class B { constructor() { this.x = 0; this.b = 2; } area() { return this.b; } }
         const list = [new A(), new B()];
         let t = 0; for (let i = 0; i < list.length; i++) t += list[i].area(); print(t);",
    );
    // The two functions have one name: the first is that of A.
    assert_eq!(place(&l.loads("area", "a")[0]), (0, 1));
}

// ---- numbers ----------------------------------------------------------------------------------------

#[test]
fn a_counter_is_int32_and_a_sum_is_not() {
    let l = module(
        "function f(n) { let s = 0; for (let i = 0; i < n; i++) { s += i; } return s; } print(f(9));",
    );
    assert_eq!(hint(&l.ops("f", "Inc")[0]), INT);
    assert_eq!(hint(&l.ops("f", "Add")[0]), INT | NUMBER);
}

#[test]
fn a_hash_leaves_int32_in_its_parts() {
    let l = module(
        "function h(a) { let x = 0; for (let i = 0; i < a.length; i++) { x = (x * 31 + a[i]) | 0; } return x; }
         print(h([1, 2, 3]));",
    );
    assert_eq!(hint(&l.ops("h", "MulSmi")[0]), INT | PAST);
    assert_eq!(hint(&l.ops("h", "BitwiseOrSmi")[0]), INT | NUMBER);
}

#[test]
fn a_field_that_sums_up_is_wide() {
    let l = module(
        "class S { constructor() { this.t = 0; this.n = 0; } add(x) { this.t += x; this.n += 1; } }
         const s = new S(); for (let i = 0; i < 9; i++) s.add(i); print(s.t);",
    );
    assert_eq!(hint(&l.ops("add", "Add")[0]), INT | NUMBER);
    assert_eq!(hint(&l.ops("add", "AddSmi")[0]), INT);
}

#[test]
fn compares_know_their_kinds() {
    let l = module(
        "function f(a, b) { return a < b; } function g(a, b) { return a === b; }
         print(f(1, 2)); print(g('x', 'y'));",
    );
    let at = |f: &str, op: &str| match &l.ops(f, op)[0] {
        Some(SlotFacts::CompareOp(h)) => *h,
        other => panic!("{other:?}"),
    };
    assert_eq!(at("f", "TestLessThan"), CompareHint::INT32);
    assert!(at("g", "TestEqualStrict").contains(CompareHint::STRING));
}

// ---- calls ------------------------------------------------------------------------------------------

#[test]
fn a_call_knows_its_function_its_built_in_and_the_kinds_it_passes_on() {
    let l = module(
        "const twice = (x) => x * 2; function f(a) { return twice(a) + Math.sqrt(a); } print(f(3));",
    );
    let call = targets(&l.ops("f", "CallUndefinedReceiver1")[0]);
    assert_eq!(call, [l.function(0, "twice")]);
    assert_eq!(
        targets(&l.ops("f", "CallProperty1")[0]),
        [0x1_0000 + (8 << 9) + 9]
    );
    assert_eq!(hint(&l.ops("twice", "MulSmi")[0]), INT);
    assert_eq!(hint(&l.ops("f", "Add")[0]), INT | NUMBER);
}

#[test]
fn a_replaced_built_in_is_no_built_in() {
    let l = module("Math.sqrt = (x) => x; function f(a) { return Math.sqrt(a); } print(f(3));");
    assert_ne!(
        targets_or_none(&l.ops("f", "CallProperty1")[0]),
        Some(vec![0x1_0000 + (8 << 9) + 9])
    );
}

#[test]
fn a_store_on_the_prototype_of_a_built_in_is_the_function_of_the_program() {
    let l = module(
        "String.prototype.trim = function mine() { return this.length; }; \
         if (!String.prototype.at) String.prototype.at = function no(i) { return i; }; \
         Array.prototype.last = function last() { return this[0]; }; \
         function f(s) { return s.trim(); } function g(s) { return s.at(0); } function h(a) { return a.last(); } \
         function k(s) { return s.slice(1); } function m(a) { return Array.prototype.slice.call(a, 1); } \
         f('a'); g('a'); h([1]); k('ab'); m([1]);",
    );
    let call = |f: &str, op: &str| targets(&l.ops(f, op)[0]);
    assert_eq!(call("f", "CallProperty0"), [l.function(0, "mine")]);
    assert_eq!(call("h", "CallProperty0"), [l.function(0, "last")]);
    // Not replaced, and a store that this engine does not run.
    assert_eq!(call("k", "CallProperty1"), [0x1_0000 + 0x0c15]);
    assert_eq!(call("g", "CallProperty1"), [0x1_0000 + 0x0c07]);
    assert_eq!(call("m", "CallProperty2"), [0x1_0000 + 0x0400]);
}

fn targets_or_none(f: &Option<SlotFacts>) -> Option<Vec<u32>> {
    f.as_ref().map(|_| targets(f))
}

#[test]
fn a_callback_gets_the_elements() {
    let l = module(
        "const r = [1, 2, 3].map(function cb(x, i) { return x + i; });
         const s = r.reduce(function add(a, b) { return a + b; }, 0); print(s);",
    );
    assert_eq!(hint(&l.ops("cb", "Add")[0]), INT);
    assert_eq!(hint(&l.ops("add", "Add")[0]), INT | NUMBER);
}

#[test]
fn an_exported_function_can_get_anything() {
    let l = module("export function f(a) { return a + 1; } print(f(1));");
    assert_eq!(l.ops("f", "AddSmi")[0], None);
}

#[test]
fn bit_operations_and_counts_on_unknown_values_are_int32() {
    let l = module(
        "export function f(x, y) { x++; return (y & 255) | (y >> 2); } export function g(x, y) { return x * y - x ** y; } \
         export function h(n) { let t = 0; for (let i = 0; i < n; i++) t++; return t; }",
    );
    for op in ["Inc", "BitwiseAndSmi", "ShiftRightSmi"] {
        assert_eq!(hint(&l.ops("f", op)[0]), INT, "{op}");
    }
    assert_eq!(l.ops("g", "Mul"), [None]);
    assert_eq!(l.ops("g", "Exp"), [None]);
    let compare = &l.ops("h", "TestLessThan")[0];
    assert_eq!(compare, &Some(SlotFacts::CompareOp(CompareHint::INT32)));
}

#[test]
fn a_function_that_no_line_calls_takes_no_fact_away() {
    let l = module(
        "class A { constructor() { this.n = 1; } get() { return this.n + 1; } set(x) { this.n = x; } }
         print(new A().get());",
    );
    // `set` is never called: `n` stays int32. The reads in `set` have the class all the same.
    assert_eq!(hint(&l.ops("get", "AddSmi")[0]), INT);
    assert_eq!(place(&l.stores("set", "n")[0]), (0, 1));
}

/// A bundle: a table of functions, and a key that the step does not know. What the functions make has facts,
/// and what they store takes no fact away from the lines that the step can follow (rule A4).
#[test]
fn code_that_no_line_reaches_has_facts_and_takes_none_away() {
    let l = module(
        "const table = { a(m) { m.f = function sum(k) { const p = new P(k); p.n = 2; return p.n + p.x; }; \
             class P { constructor(x) { this.x = x; this.n = 1; } } }, \
           b(m) { shared.count = 'text'; m.b = add(0.5); }, \
           c(m) { m.c = function more() { return shared.count + 1; }; }, d() {}, e() {}, f() {} }; \
         const shared = { count: 1 }; function add(x) { return shared.count + x; } \
         export function load(key) { const m = {}; table[key](m); return m; } print(add(1));",
    );
    assert_eq!(place(&l.stores("P", "x")[0]), (0, 2));
    assert_eq!(place(&l.loads("sum", "n")[0]), (1, 2));
    assert_eq!(property(&l.loads("sum", "n")[0]).values, TypeSet::INT32);
    assert_eq!(targets(&l.ops("sum", "Construct")[0]), [l.function(0, "P")]);
    // `add` gets an int32 from the line that the step knows, and a double and a string from the table.
    assert_eq!(hint(&l.ops("add", "Add")[0]), INT);
    assert_eq!(property(&l.loads("add", "count")[0]).values, TypeSet::INT32);
    assert_eq!(hint(&l.ops("more", "AddSmi")[0]), INT);
}

// ---- arrays -----------------------------------------------------------------------------------------

fn keyed(f: &Option<SlotFacts>) -> (Vec<ElementsKind>, KeyedHint) {
    match f {
        Some(SlotFacts::LoadKeyed(k) | SlotFacts::StoreKeyed(k)) => {
            (k.kinds.kinds().collect(), k.hint)
        }
        other => panic!("no keyed record: {other:?}"),
    }
}

#[test]
fn arrays_have_the_kinds_of_what_the_program_stores() {
    let l = module(
        "function f(a, i) { return a[i]; } function g(a, i) { return a[i]; } function h(a, i) { return a[i]; }
         const d = []; d.push(0.5); const m = []; m.push(0); m.push(0.5);
         print(f([1, 2], 1) + g(d, 0) + h(m, 1));",
    );
    let array = KeyedHint::ARRAY;
    assert_eq!(
        keyed(&l.ops("f", "GetKeyedProperty")[0]),
        (vec![ElementsKind::PackedInt32], array)
    );
    assert_eq!(
        keyed(&l.ops("g", "GetKeyedProperty")[0]),
        (vec![ElementsKind::PackedDouble], array)
    );
    // It starts with int32 values and changes at the first other number.
    let both = vec![ElementsKind::PackedInt32, ElementsKind::PackedDouble];
    assert_eq!(keyed(&l.ops("h", "GetKeyedProperty")[0]), (both, array));
}

#[test]
fn a_store_past_the_end_or_in_a_hole_is_said() {
    let l = module(
        "function grow(n) { const a = []; for (let i = 0; i < n; i++) a[i] = i; return a; }
         function fill(n) { const a = new Array(n); for (let i = 0; i < n; i++) a[i] = i; return a; }
         print(grow(3).length + fill(3).length);",
    );
    let at = |f: &str| keyed(&l.ops(f, "SetKeyedProperty")[0]).1;
    assert_eq!(at("grow"), KeyedHint::ARRAY | KeyedHint::OUT_OF_BOUNDS);
    assert_eq!(at("fill"), KeyedHint::ARRAY | KeyedHint::HOLE);
}

/// `new Array(n)` is an array of int32 values until the first other one comes, and the store meets both.
#[test]
fn a_store_into_an_array_with_no_value_yet_has_the_first_kind_too() {
    let l = module(
        "function half(n) { const a = new Array(n); for (let i = 0; i < n; i++) a[i] = i * 0.5; return a; }
         function text(n) { const a = new Array(n); for (let i = 0; i < n; i++) a[i] = 'x'; return a; }
         print(half(3).length + text(3).length);",
    );
    let kinds = |f: &str| match &l.ops(f, "SetKeyedProperty")[0] {
        Some(SlotFacts::StoreKeyed(k)) => k.kinds,
        other => panic!("{other:?}"),
    };
    let first = ElementsKindSet::of(ElementsKind::HoleyInt32);
    assert_eq!(
        kinds("half"),
        first | ElementsKindSet::of(ElementsKind::HoleyDouble)
    );
    assert_eq!(
        kinds("text"),
        first | ElementsKindSet::of(ElementsKind::HoleyElements)
    );
}

#[test]
fn a_typed_array_is_no_array() {
    let l = module(
        "function f(a, i) { a[i] = a[i] + 1; } f(new Float64Array(4), 1); \
         function g(a, i) { a[i] = a[i] + 1; } g([1, 2], 1); g(new Uint8Array(4), 1);",
    );
    let (load, store) = (
        &l.ops("f", "GetKeyedProperty")[0],
        &l.ops("f", "SetKeyedProperty")[0],
    );
    assert_eq!(keyed(load), (vec![], KeyedHint::ARRAY | KeyedHint::OBJECT));
    assert_eq!(keyed(store), (vec![], KeyedHint::OBJECT));
    assert_eq!(
        keyed(&l.ops("g", "SetKeyedProperty")[0]).1,
        KeyedHint::ARRAY | KeyedHint::OBJECT
    );
}

#[test]
fn a_typed_array_has_the_type_of_its_elements() {
    let l = module(
        "function one(a, i) { return a[i]; } one(new Uint8ClampedArray(4), 1); \
         function two(a, i) { return a[i]; } two(new Int8Array(4), 1); two(new Float32Array(4), 1); \
         function big(a, i) { return a[i]; } big(new BigInt64Array(4), 1);",
    );
    let views = |f: &str| match &l.ops(f, "GetKeyedProperty")[0] {
        Some(SlotFacts::LoadKeyed(k)) => k.views,
        other => panic!("{other:?}"),
    };
    assert_eq!(views("one"), ViewSet::UINT8_CLAMPED);
    assert_eq!(views("two"), ViewSet::MANY);
    assert_eq!(views("big"), ViewSet::MANY);
}

#[test]
fn a_pattern_takes_the_places_of_a_pair_apart() {
    let l = module(
        "const m = new Map([['a', 1]]); m.set('b', 2);
         function f() { let s = 0; for (const [k, v] of m) { s = v + 1; print(k.length + 1); } return s; } print(f());",
    );
    for h in l.ops("f", "AddSmi") {
        assert_eq!(hint(&h), INT);
    }
}

// ---- graphs -----------------------------------------------------------------------------------------

#[test]
fn a_program_of_many_files_is_one_program() {
    let l = modules(&[
        (
            "main",
            "import { make, twice as two } from 'lib'; import * as all from 'lib'; print(two(make(2).v) + all.twice(1));",
        ),
        (
            "lib",
            "export { twice } from 'deep'; export class V { constructor(v) { this.v = v; } } export const make = (n) => new V(n);",
        ),
        ("deep", "export function twice(x) { return x * 2; }"),
    ]);
    assert_eq!(hint(&l.ops_in(2, "twice", "MulSmi")[0]), INT);
    let p = property(&l.loads_in(0, "", "v")[0]).clone();
    assert_eq!((p.state, p.values), (IcState::Monomorphic, TypeSet::INT32));
    // The target is a function of the unit of `deep`.
    let deep = l.facts.snapshots[2].header().unit_hash;
    let calls = l.ops_in(0, "", "CallUndefinedReceiver1");
    let of_deep = |c: &SlotFacts| match c {
        SlotFacts::Call(c) => {
            matches!(c.callees.targets[..], [FunctionRef::Js { unit, .. }] if unit == deep)
        }
        _ => false,
    };
    assert!(calls.iter().flatten().any(of_deep));
}

#[test]
fn an_import_from_outside_is_unknown() {
    let l = modules(&[(
        "main",
        "import { n } from 'node:x'; print(n + 1); print(1 + 2 * n);",
    )]);
    assert_eq!(l.ops("", "AddSmi")[0], None);
}

// ---- programs that change under the feet of the step ---------------------------------------------------

#[test]
fn eval_and_with_lower_the_confidence() {
    let text = "function f(a) { return a + 1; } print(f(1));";
    let sure = script(text);
    let eval = script(&format!("{text} function g(s) {{ eval(s); }} g('1');"));
    let confidence = |l: &common::Linked| {
        let s = &l.facts.snapshots[0];
        s.records_with_meta().map(|r| r.2.confidence).max()
    };
    assert_eq!(
        (confidence(&sure), confidence(&eval)),
        (Some(120), Some(60))
    );
}

#[test]
fn a_remainder_of_a_negative_number_has_the_overflow_bit_and_a_non_negative_one_does_not() {
    let l = module(
        "function neg(x, z) { return (Math.floor(x) + Math.floor(z)) % 2 !== 0; }
         function pos(n, u) { let t = 0; for (let j = 0; j < n; j++) t = j % u; return t; }
         print(neg(-1.5, 0.5), pos(20, 7));",
    );
    assert_eq!(hint(&l.ops("neg", "ModSmi")[0]), INT | PAST);
    assert_eq!(
        l.ops("neg", "TestEqualStrict")[0],
        Some(SlotFacts::CompareOp(
            CompareHint::INT32 | CompareHint::NUMBER
        ))
    );
    assert_eq!(hint(&l.ops("pos", "Mod")[0]), INT);
}

#[test]
fn an_even_product_divided_by_two_stays_int32() {
    let l = module(
        "function tri(i, j) { return 1 / (((i + j) * (i + j + 1)) / 2 + i + 1); }
         let s = 0; for (let i = 0; i < 10; i++) for (let j = 0; j < 10; j++) s += tri(i, j); print(s);",
    );
    let divs = l.ops("tri", "Div");
    assert_eq!(divs.len(), 2);
    assert_eq!(hint(&l.ops("tri", "DivSmi")[0]), INT);
    assert_eq!(hint(&divs[0]), INT);
    assert_eq!(hint(&divs[1]), INT | PAST);
}

#[test]
fn a_counted_uint32_array_and_bounded_byte_sum_stay_int32() {
    let l = module(
        "const SIZE = 32768;
         function makeData(seed) { const d = new Uint8Array(SIZE); for (let i = 0; i < SIZE; i++) d[i] = (i + seed) & 255; return d; }
         function sumBytes(data) { let s = 0; for (let i = 0; i < data.length; i++) s += data[i]; return s; }
         function countBytes(data, counts) { for (let i = 0; i < data.length; i++) counts[data[i]]++; }
         function runSum(data) { let s = 0; for (let r = 0; r < 4000; r++) s += sumBytes(data); return s; }
         function wideU32() { const c = new Uint32Array(4); c[0] = -1; return c[0] + 1; }
         const d = makeData(1), c = new Uint32Array(256);
         countBytes(d, c); print(runSum(d) + wideU32());",
    );
    assert!(l.facts.report.complete);
    assert_eq!(hint(&l.ops("sumBytes", "Add")[0]), INT);
    assert_eq!(hint(&l.ops("countBytes", "Inc")[0]), INT);
    assert_eq!(hint(&l.ops("runSum", "Add")[0]), INT | NUMBER);
    assert_eq!(hint(&l.ops("wideU32", "AddSmi")[0]), INT | NUMBER);
}

#[test]
fn a_right_shift_of_a_non_negative_full_int32_stays_non_negative() {
    let l = module(
        "function next(x) { return (Math.imul(x, 1103515245) + 12345) & 0x7fffffff; }
         function fill(n) { const out = []; let x = 19; for (let i = 0; i < n; i++) { x = next(x); out.push((x >> 8) % 50000); } return out; }
         function use(a) { return a[0]; }
         print(use(fill(100)));",
    );
    assert!(l.facts.report.complete);
    assert_eq!(hint(&l.ops("fill", "ModSmi")[0]), INT);
    assert_eq!(
        keyed(&l.ops("use", "GetKeyedProperty")[0]).0,
        vec![ElementsKind::PackedInt32]
    );
}

#[test]
fn a_bounded_nested_array_accumulation_stays_packed_int32() {
    let l = module(
        "const OUTER = 1000, INNER = 100000;
         function good(u) {
           const a = []; for (let i = 0; i < OUTER; i++) a.push(0);
           for (let i = 0; i < OUTER; i++) {
             for (let j = 0; j < INNER; j++) a[i] = a[i] + (j % u);
             a[i] = a[i] + i;
           }
           let sum = 0; for (let i = 0; i < OUTER; i++) sum += a[i]; return sum;
         }
         function overflows(u) {
           const a = []; for (let i = 0; i < OUTER; i++) a.push(0);
           for (let i = 0; i < OUTER; i++) {
             for (let j = 0; j < INNER; j++) a[0] = a[0] + (j % u);
           }
           return a[0];
         }
         for (let r = 0; r < 5; r++) print(good(40 + r) + overflows(40 + r));",
    );
    assert!(l.facts.report.complete);
    assert_eq!(
        keyed(&l.ops("good", "GetKeyedProperty")[0]).0,
        vec![ElementsKind::PackedInt32]
    );
    // Final sum over 1000 elements (~2B+) must still widen to NUMBER.
    let adds = l.ops("good", "Add");
    assert_eq!(adds.len(), 3);
    assert_eq!(hint(&adds[2]), INT | NUMBER);
    // Same slot `a[0]` updated OUTER * INNER = 10^8 times must widen to PackedDouble.
    assert!(
        keyed(&l.ops("overflows", "GetKeyedProperty")[0])
            .0
            .contains(&ElementsKind::PackedDouble)
    );
}

#[test]
fn an_empty_array_that_transitions_has_both_shapes_on_loads() {
    let l = module(
        "function len(v) { return v.length; }
         function build(n) { const a = []; for (let i = 0; i < n; i++) a.push({ x: i }); return a; }
         const u = []; u.push(1); u[0] = 0.5;
         print(len(u) + build(5).length);",
    );
    let len_loads = l.loads("len", "length");
    let len_cases = &property(&len_loads[0]).cases;
    assert_eq!(len_cases.len(), 2);
    assert_eq!(
        len_cases[0].receiver.elements,
        Some(ElementsKind::PackedInt32)
    );
    assert_eq!(
        len_cases[1].receiver.elements,
        Some(ElementsKind::PackedDouble)
    );
    let push_loads = l.loads("build", "push");
    let push_cases = &property(&push_loads[0]).cases;
    assert_eq!(push_cases.len(), 2);
    assert_eq!(
        push_cases[0].receiver.elements,
        Some(ElementsKind::PackedInt32)
    );
    assert_eq!(
        push_cases[1].receiver.elements,
        Some(ElementsKind::PackedElements)
    );
}

#[test]
fn cyclic_heap_bounds_widen_and_converge_before_round_cap() {
    let cases = [
        (
            "closure counter",
            "function make() { let c = 0; return () => ++c; }
             const next = make(); print(next() + next());",
        ),
        (
            "module counter",
            "let id = 0; function next() { return ++id; }
             print(next() + next());",
        ),
        (
            "recursive depth",
            "function walk(n, d) { return n > 0 ? walk(n - 1, d + 1) : d; }
             print(walk(10, 0));",
        ),
        (
            "array counter",
            "const a = []; a.push(0);
             function bump() { a[0]++; return a[0]; }
             print(bump());",
        ),
        (
            "self-referential self_add",
            "function f() {
               const a = []; a.push(2);
               const k = 0;
               for (let i = 0; i < 2; i++) a[k] = a[k] + (i % a[k]);
               return a[0];
             }
             print(f());",
        ),
        (
            "length feedback",
            "function grow(a) { return a.length < 4 ? grow(new Uint8Array(a.length + 1)) : a.length; }
             print(grow(new Uint8Array(1)));",
        ),
    ];
    for (name, js) in cases {
        let l = module(js);
        assert!(
            l.facts.report.complete,
            "{name}: failed to converge ({:?})",
            l.facts.report
        );
        assert!(
            l.facts.report.rounds < ep9_aot::ROUNDS,
            "{name}: took {} rounds (cap {})",
            l.facts.report.rounds,
            ep9_aot::ROUNDS
        );
    }
}

#[test]
fn uint32_array_fill_set_buffer_and_escape_widen_elements() {
    let l = module(
        "function byFill() { const a = new Uint32Array(4); a.fill(-1); return a[0] + 1; }
         function bySet() { const a = new Uint32Array(4); a.set([0xffffffff]); return a[0] + 1; }
         function bySetArrayLike() {
           const a = new Uint32Array(4);
           const src = { length: 1, 0: 0xffffffff, [Symbol.iterator]() { return [1][Symbol.iterator](); } };
           a.set(src);
           return a[0] + 1;
         }
         function bySetHoley() {
           Array.prototype[1] = 0xffffffff;
           const a = new Uint32Array(2);
           a.set([0, ,]);
           return a[1] + 1;
         }
         function bySetDeletedElem() {
           Array.prototype[1] = 0xffffffff;
           const src = [1, 2];
           delete src[1];
           const a = new Uint32Array(2);
           a.set(src);
           return a[1] + 1;
         }
         function bySetMixedString() {
           const a = new Uint32Array(2);
           a.set([1, '4294967295']);
           return a[1] + 1;
         }
         function byFillMixed(v) {
           const a = new Uint32Array(1);
           a.fill(v);
           return a[0] + 1;
         }
         function byConditionalGlobalDelete(flag) {
           if (flag) delete globalThis.Array;
           const a = [1];
           Array.prototype.push.call(a, 0xffffffff);
           return a[1] + 1;
         }
         function byBuf() { const a = new Uint32Array(4); new Uint8Array(a.buffer)[3] = 255; return a[0] + 1; }
         function byEscape(ext) { const a = new Uint32Array(4); ext(a); return a[0] + 1; }
         function byFillAfterUnrelatedDelete() {
           delete Uint32Array.prototype.join;
           const a = new Uint32Array(4);
           a.fill(-1);
           return a[0] + 1;
         }
         function byFillAfterInheritedDelete() {
           delete Uint32Array.prototype.fill;
           const a = new Uint32Array(4);
           a.fill(-1);
           return a[0] + 1;
         }
         function arrPushAfterUnrelatedDelete(flag) {
           delete Array.prototype.join;
           if (flag) delete Array.prototype.push;
           const a = [1, 2];
           a.push('hello');
           return a[0];
         }
         function bySelfAccum(step) {
           const a = new Uint32Array(1);
           for (let i = 0; i < 20; i++) a[0] = a[0] + step;
           return a[0] + 1;
         }
         function byCondMapToString(flag) {
           if (flag) Map.prototype.toString = function () { return 7; };
           return new Map().toString() + 1;
         }
         print(
           byFill() + bySet() + bySetArrayLike() + bySetHoley() + bySetDeletedElem()
             + bySetMixedString() + byFillMixed(1) + byFillMixed('4294967295')
             + bySelfAccum(150000000)
             + byConditionalGlobalDelete(false)
             + byBuf() + byEscape(globalThis.unknownHost)
             + byFillAfterUnrelatedDelete() + byFillAfterInheritedDelete(),
           arrPushAfterUnrelatedDelete(false),
           byCondMapToString(false),
           byCondMapToString(true),
         );",
    );
    assert!(l.facts.report.complete);
    for fname in [
        "byFill",
        "bySet",
        "bySetArrayLike",
        "bySetHoley",
        "bySetDeletedElem",
        "bySetMixedString",
        "byFillMixed",
        "bySelfAccum",
        "byConditionalGlobalDelete",
        "byBuf",
        "byEscape",
        "byFillAfterUnrelatedDelete",
        "byFillAfterInheritedDelete",
    ] {
        assert_eq!(
            hint(&l.ops(fname, "AddSmi")[0]),
            INT | NUMBER,
            "{fname}: Uint32Array element must widen to NUMBER"
        );
    }
    assert_ne!(
        l.ops("byCondMapToString", "AddSmi")[0],
        Some(SlotFacts::BinaryOp(INT)),
        "conditional Map.prototype.toString override must not narrow to INT32-only"
    );
    assert_eq!(
        keyed(&l.ops("arrPushAfterUnrelatedDelete", "GetKeyedProperty")[0]).0,
        vec![ElementsKind::PackedElements]
    );
    assert!(
        l.loads("arrPushAfterUnrelatedDelete", "push")[0].is_none(),
        "deleted Array.prototype.join must suppress static ProtoField on a.push"
    );
}

#[test]
fn hostile_numeric_edge_cases_do_not_narrow_to_int32() {
    let l = module(
        "function modZero(x) { return x % 0; }
         function negHalf(x) { return (x * (x + 1)) / 2; }
         function absFull(x) { return Math.abs(x | 0) + 1; }
         function unboundedWhile(data, cond) {
           let s = 0, i = 0;
           while (cond()) {
             if (i < 10) s += data[i];
             i = (i + 1) & 7;
           }
           return s;
         }
         function doubleAdd(data) {
           let s = 0;
           for (let i = 0; i < data.length; i++) {
             s += data[i];
             s += 100000000;
           }
           return s;
         }
         function innerBranchLoop(gate, u, n) {
           const a = []; a.push(0);
           let j = 0;
           for (;;) {
             if (gate < 1) a[0] = a[0] + (u & 4095);
             if (++j === n) break;
           }
           return a[0];
         }
         function conditionalInc(data, cond) {
           let s = 0;
           for (let i = 0; i < data.length; ) {
             s += data[i];
             if (cond()) i++;
           }
           return s;
         }
         const d = new Uint8Array(16);
         print(
           modZero(5),
           negHalf(-1),
           absFull(-2147483648),
           unboundedWhile(d, () => false),
           doubleAdd(d),
           innerBranchLoop(0, 4095, 600000),
           conditionalInc(d, () => true),
         );",
    );
    assert!(l.facts.report.complete);
    assert_eq!(hint(&l.ops("modZero", "ModSmi")[0]), INT | PAST);
    assert_eq!(hint(&l.ops("negHalf", "DivSmi")[0]), INT | PAST);
    assert_eq!(hint(&l.ops("absFull", "AddSmi")[0]), INT | NUMBER);
    assert_eq!(hint(&l.ops("unboundedWhile", "Add")[0]), INT | NUMBER);
    assert_eq!(hint(&l.ops("doubleAdd", "Add")[0]), INT | NUMBER);
    assert!(
        keyed(&l.ops("innerBranchLoop", "GetKeyedProperty")[0])
            .0
            .contains(&ElementsKind::PackedDouble)
    );
    assert_eq!(hint(&l.ops("conditionalInc", "Add")[0]), INT | NUMBER);
}

#[test]
fn the_same_program_gives_the_same_bytes_and_records_that_fit_the_unit() {
    let text = "class A { constructor(x) { this.x = x; } get() { return this.x; } }
        const list = []; for (let i = 0; i < 9; i++) list.push(new A(i)); print(list.map((a) => a.get()).join());";
    let (a, b) = (module(text), module(text));
    let bytes = |l: &common::Linked| ep9_facts::encode_set(&l.facts.snapshots).expect("a set");
    assert_eq!(bytes(&a), bytes(&b));
    let back = ep9_facts::decode_set(&bytes(&a)).expect("the file");
    let (kept, dropped) = back[0]
        .clone()
        .validate(&a.units[0])
        .expect("the facts of this unit");
    assert!(dropped.is_empty() && !kept.is_empty());
}
