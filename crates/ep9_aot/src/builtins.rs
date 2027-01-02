//! What the built-in functions give, and what they do with the functions that they get.
//!
//! ```text
//!  a name of the global object ──> Global  ──name──> Math.sqrt, Array.isArray, ..
//!  a string, an array, a map   ──> its prototype ──name──> charCodeAt, push, get, ..
//! ```
//!
//! | # | Rule |
//! |---|---|
//! | B1 | A row says what a call gives when nobody replaced the function. That is a guess as every fact of the step: a program that replaces one has a store of that name, and rule O5 of [`crate::heap`] says what a read gives then |
//! | B2 | A function that is no row gives [`ANY`], and what it gets may be called from outside |
//! | B3 | `id` is the stable id of the function (`FunctionRef::Builtin`). The test at the end compares the ids with the lists of `ep9_builtins` and `ep9_vm`. A row with no id gives no call target |
//! | B4 | `at` and [`GLOBAL_PLACES`] hold the field index and [`FieldPlace`] in the engine's initial realm. `tests/places.rs` checks every entry against a live isolate so a VM layout change fails the test instead of silently slowing AOT units |

use ep9_facts::FieldPlace;

use crate::value::{
    ANY, BIGINT, BOOLEAN, FRACTION, FULL, INT, NEG, NULL, OBJECT, STRING, SYMBOL, UNDEFINED, WIDE,
};

/// What a call of a row gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Gives {
    /// These kinds.
    Is(u32),
    /// The first argument with its fraction cut (`Math.floor`).
    Whole,
    /// A number of the kinds of the first argument (`Math.abs`).
    Same,
    /// One of the arguments (`Math.max`).
    OneOf,
    /// The receiver.
    This,
    /// An element of the receiver, or `undefined`.
    Element,
    /// A new array with the elements of the receiver (`slice`, `filter`, `concat`).
    Copy,
    /// A new array of strings (`split`, `Object.keys`).
    Strings,
    /// A new array with the results of the callback (`map`), or with what it returns in arrays (`flatMap`).
    Mapped,
    /// The value of the accumulator (`reduce`).
    Folded,
    /// A new array of the arguments (`Array.of`).
    List,
    /// `Array.from`.
    FromIterable,
    /// The value of a map (`get`).
    Value,
    /// An iterator: of keys, of values, or of pairs.
    Keys,
    Values,
    Entries,
    /// A promise of the first argument, or of what the callback gives.
    Promise,
    /// A promise of an array with the elements that the promises of the argument give.
    AllPromises,
    /// The object that the argument is (`Object.freeze`), or was made with (`Object.assign`).
    First,
    /// The values of the fields of the argument (`Object.values`).
    FieldValues,
}

/// What a row does with its arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Does {
    /// Nothing that the step follows.
    Nothing,
    /// The arguments are new elements of the receiver (`push`).
    Adds,
    /// The arguments from this one on are new elements (`splice`).
    AddsFrom(u8),
    /// The first argument is a key and the second one a value of the receiver (`set`).
    Sets,
    /// Calls the first argument with (element, index, receiver).
    Each,
    /// Calls the first argument with (accumulator, element, index, receiver).
    Fold,
    /// Calls the first argument with two elements (`sort`).
    Compare,
    /// Calls the arguments with the value of the promise (`then`).
    Then,
    /// Calls the first argument with this receiver and the other arguments (`call`).
    Calls,
    /// The same with a list of arguments that the step does not follow (`apply`).
    Applies,
}

/// The kind of thing that has the function.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(crate) enum Owner {
    Global,
    Math,
    Json,
    Object,
    ObjectProto,
    ArrayFn,
    StringFn,
    NumberFn,
    BigIntFn,
    DateFn,
    PromiseFn,
    Reflect,
    Performance,
    Str,
    Num,
    Big,
    Arr,
    Typed,
    Map,
    Set,
    Promise,
    Function,
    RegExp,
    Iterator,
}

/// One built-in.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Builtin {
    pub owner: Owner,
    pub name: &'static str,
    pub gives: Gives,
    pub does: Does,
    /// The members, if it is an object with functions of its own.
    pub members: Option<Owner>,
    /// Rule B3.
    pub id: Option<u16>,
    /// Rule B4: the field index and [`FieldPlace`] on its holder prototype in the initial realm.
    pub at: Option<(u16, FieldPlace)>,
}

const fn row(owner: Owner, name: &'static str, gives: Gives, does: Does) -> Builtin {
    Builtin {
        owner,
        name,
        gives,
        does,
        members: None,
        id: None,
        at: None,
    }
}

const fn is(owner: Owner, name: &'static str, bits: u32) -> Builtin {
    row(owner, name, Gives::Is(bits), Does::Nothing)
}

const fn with(mut b: Builtin, members: Owner) -> Builtin {
    b.members = Some(members);
    b
}

impl Builtin {
    const fn id(mut self, id: u16) -> Builtin {
        self.id = Some(id);
        self
    }

    const fn at(mut self, field: u16, place: FieldPlace) -> Builtin {
        self.at = Some((field, place));
        self
    }
}

const fn inside(w: u16) -> FieldPlace {
    FieldPlace::Inside(w)
}

const fn outside(w: u16) -> FieldPlace {
    FieldPlace::Outside(w)
}

use Does as D;
use Gives as G;
use Owner as O;

/// Core built-in properties of `globalThis` and their [`FieldPlace`] in the initial realm (rule B4).
///
/// Fields 0..=66 are installed by `ep9_vm` and `ep9_builtins` before any host/runtime globals (and lazy
/// groups reserve their slot in place), so these places hold in both bare `ep9_vm` and `ep9_rt` isolates.
pub(crate) static GLOBAL_PLACES: &[(&str, FieldPlace)] = &[
    ("globalThis", inside(4)),
    ("undefined", inside(5)),
    ("NaN", inside(6)),
    ("Infinity", outside(2)),
    ("Object", outside(3)),
    ("Array", outside(4)),
    ("Error", outside(5)),
    ("TypeError", outside(6)),
    ("RangeError", outside(7)),
    ("ReferenceError", outside(8)),
    ("SyntaxError", outside(9)),
    ("EvalError", outside(10)),
    ("URIError", outside(11)),
    ("Function", outside(12)),
    ("eval", outside(13)),
    ("Number", outside(14)),
    ("parseFloat", outside(15)),
    ("parseInt", outside(16)),
    ("Boolean", outside(17)),
    ("String", outside(18)),
    ("Symbol", outside(19)),
    ("Math", outside(20)),
    ("decodeURI", outside(21)),
    ("decodeURIComponent", outside(22)),
    ("encodeURI", outside(23)),
    ("encodeURIComponent", outside(24)),
    ("isFinite", outside(27)),
    ("isNaN", outside(28)),
    ("AggregateError", outside(29)),
    ("Promise", outside(30)),
    ("Reflect", outside(31)),
    ("Date", outside(32)),
    ("Map", outside(33)),
    ("Set", outside(34)),
    ("WeakMap", outside(35)),
    ("WeakSet", outside(36)),
    ("JSON", outside(37)),
    ("Proxy", outside(38)),
    ("RegExp", outside(39)),
    ("WeakRef", outside(40)),
    ("FinalizationRegistry", outside(41)),
    ("BigInt", outside(42)),
    ("Temporal", outside(43)),
    ("Iterator", outside(44)),
    ("SuppressedError", outside(45)),
    ("DisposableStack", outside(46)),
    ("AsyncDisposableStack", outside(47)),
    ("Intl", outside(48)),
    ("ArrayBuffer", outside(49)),
    ("SharedArrayBuffer", outside(50)),
    ("DataView", outside(51)),
    ("Int8Array", outside(52)),
    ("Uint8Array", outside(53)),
    ("Uint8ClampedArray", outside(54)),
    ("Int16Array", outside(55)),
    ("Uint16Array", outside(56)),
    ("Int32Array", outside(57)),
    ("Uint32Array", outside(58)),
    ("BigInt64Array", outside(59)),
    ("BigUint64Array", outside(60)),
    ("Float16Array", outside(61)),
    ("Float32Array", outside(62)),
    ("Float64Array", outside(63)),
    ("Atomics", outside(64)),
];

/// Every row (rules B1 to B4).
pub(crate) static BUILTINS: &[Builtin] = &[
    // The global object.
    with(is(O::Global, "Math", OBJECT), O::Math),
    with(is(O::Global, "JSON", OBJECT), O::Json),
    with(is(O::Global, "Object", ANY), O::Object).id(0x0002),
    with(is(O::Global, "Array", ANY), O::ArrayFn).id(0x0005),
    with(is(O::Global, "String", STRING), O::StringFn).id(0x0c00),
    with(is(O::Global, "Number", INT | FRACTION | NEG), O::NumberFn).id(0x0800),
    with(is(O::Global, "BigInt", BIGINT), O::BigIntFn).id(0x2400),
    with(is(O::Global, "Date", STRING), O::DateFn).id(0x1800),
    with(is(O::Global, "Promise", ANY), O::PromiseFn).id(0x1400),
    with(is(O::Global, "Reflect", OBJECT), O::Reflect),
    with(is(O::Global, "performance", OBJECT), O::Performance),
    is(O::Global, "Boolean", BOOLEAN).id(0x0a00),
    is(O::Global, "Symbol", SYMBOL).id(0x0e00),
    is(O::Global, "Map", ANY).id(0x1a00),
    is(O::Global, "Set", ANY).id(0x1a0e),
    is(O::Global, "WeakMap", ANY).id(0x1a20),
    is(O::Global, "WeakSet", ANY).id(0x1a25),
    is(O::Global, "Float64Array", ANY).id(0x5213),
    is(O::Global, "Float32Array", ANY).id(0x5212),
    is(O::Global, "Int32Array", ANY).id(0x520d),
    is(O::Global, "Uint32Array", ANY).id(0x520e),
    is(O::Global, "Int16Array", ANY).id(0x520b),
    is(O::Global, "Uint16Array", ANY).id(0x520c),
    is(O::Global, "Int8Array", ANY).id(0x5208),
    is(O::Global, "Uint8ClampedArray", ANY).id(0x520a),
    is(O::Global, "BigInt64Array", ANY).id(0x520f),
    is(O::Global, "BigUint64Array", ANY).id(0x5210),
    is(O::Global, "Float16Array", ANY).id(0x5211),
    is(O::Global, "Uint8Array", ANY).id(0x5209),
    is(O::Global, "RegExp", OBJECT).id(0x2000),
    is(O::Global, "parseInt", INT | NEG).id(0x0808),
    is(O::Global, "parseFloat", INT | FRACTION | NEG).id(0x0807),
    is(O::Global, "isNaN", BOOLEAN).id(0x1201),
    is(O::Global, "isFinite", BOOLEAN).id(0x1200),
    is(O::Global, "encodeURIComponent", STRING).id(0x1205),
    is(O::Global, "decodeURIComponent", STRING).id(0x1203),
    // Math. The ids are those of the functions that `ep9_opt` has a node for.
    row(O::Math, "abs", G::Same, D::Nothing).id(0x1000),
    row(O::Math, "ceil", G::Whole, D::Nothing).id(0x1001),
    row(O::Math, "floor", G::Whole, D::Nothing).id(0x1002),
    row(O::Math, "round", G::Whole, D::Nothing).id(0x1007),
    row(O::Math, "trunc", G::Whole, D::Nothing).id(0x100a),
    row(O::Math, "max", G::OneOf, D::Nothing).id(0x1004),
    row(O::Math, "min", G::OneOf, D::Nothing).id(0x1005),
    is(O::Math, "sqrt", FRACTION).id(0x1009),
    is(O::Math, "imul", FULL | NEG).id(0x100d),
    is(O::Math, "clz32", INT).id(0x100b),
    is(O::Math, "sign", INT | NEG).id(0x1008),
    is(O::Math, "random", FRACTION).id(0x100f),
    is(O::Math, "pow", FRACTION | NEG).id(0x1006),
    is(O::Math, "sin", FRACTION | NEG).id(0x101f),
    is(O::Math, "cos", FRACTION | NEG).id(0x1018),
    is(O::Math, "tan", FRACTION | NEG).id(0x1021),
    is(O::Math, "asin", FRACTION | NEG).id(0x1012),
    is(O::Math, "acos", FRACTION).id(0x1010),
    is(O::Math, "atan", FRACTION | NEG).id(0x1014),
    is(O::Math, "atan2", FRACTION | NEG).id(0x1016),
    is(O::Math, "exp", FRACTION).id(0x100c),
    is(O::Math, "expm1", FRACTION | NEG).id(0x101a),
    is(O::Math, "log", FRACTION | NEG).id(0x100e),
    is(O::Math, "log1p", FRACTION | NEG).id(0x101c),
    is(O::Math, "log2", FRACTION | NEG).id(0x101e),
    is(O::Math, "log10", FRACTION | NEG).id(0x101d),
    is(O::Math, "hypot", FRACTION).id(0x101b),
    is(O::Math, "cbrt", FRACTION | NEG).id(0x1017),
    is(O::Math, "fround", FRACTION | NEG).id(0x1003),
    is(O::Math, "PI", FRACTION),
    is(O::Math, "E", FRACTION),
    // Other objects with functions.
    is(O::Json, "stringify", STRING | UNDEFINED).id(0x1c01),
    is(O::Json, "parse", ANY).id(0x1c00),
    row(O::Object, "keys", G::Strings, D::Nothing).id(0x0205),
    row(O::Object, "getOwnPropertyNames", G::Strings, D::Nothing).id(0x0203),
    row(O::Object, "values", G::FieldValues, D::Nothing).id(0x0211),
    row(O::Object, "freeze", G::First, D::Nothing).id(0x020a),
    row(O::Object, "assign", G::First, D::Nothing).id(0x0212),
    // Object.prototype.
    is(O::ObjectProto, "toString", STRING)
        .id(0x0003)
        .at(0, inside(3)),
    is(O::ObjectProto, "valueOf", ANY)
        .id(0x0004)
        .at(1, inside(4)),
    is(O::ObjectProto, "hasOwnProperty", BOOLEAN)
        .id(0x0200)
        .at(3, inside(6)),
    is(O::ArrayFn, "isArray", BOOLEAN).id(0x0600),
    row(O::ArrayFn, "from", G::FromIterable, D::Nothing).id(0x0603),
    row(O::ArrayFn, "of", G::List, D::Nothing).id(0x0604),
    is(O::StringFn, "fromCharCode", STRING).id(0x0c01),
    is(O::StringFn, "fromCodePoint", STRING).id(0x0c06),
    is(O::StringFn, "raw", STRING).id(0x0c05),
    is(O::NumberFn, "isInteger", BOOLEAN).id(0x0804),
    is(O::NumberFn, "isSafeInteger", BOOLEAN).id(0x0806),
    is(O::NumberFn, "isFinite", BOOLEAN).id(0x0803),
    is(O::NumberFn, "isNaN", BOOLEAN).id(0x0805),
    is(O::NumberFn, "parseInt", INT | NEG).id(0x0808),
    is(O::NumberFn, "parseFloat", INT | FRACTION | NEG).id(0x0807),
    is(O::NumberFn, "MAX_SAFE_INTEGER", WIDE),
    is(O::NumberFn, "MIN_SAFE_INTEGER", WIDE | NEG),
    is(O::NumberFn, "MAX_VALUE", FRACTION),
    is(O::NumberFn, "EPSILON", FRACTION),
    is(O::BigIntFn, "asUintN", BIGINT).id(0x2402),
    is(O::BigIntFn, "asIntN", BIGINT).id(0x2401),
    is(O::DateFn, "now", WIDE).id(0x1801),
    row(O::PromiseFn, "resolve", G::Promise, D::Nothing).id(0x1405),
    row(O::PromiseFn, "all", G::AllPromises, D::Nothing).id(0x1401),
    is(O::Reflect, "has", BOOLEAN).id(0x1607),
    is(O::Performance, "now", FRACTION),
    // Strings (%String.prototype%, PRIMITIVE_WRAPPER cap=0 -> Outside(2 + field)).
    is(O::Str, "charCodeAt", INT).id(0x0c02).at(2, outside(4)),
    is(O::Str, "codePointAt", INT).id(0x0c09).at(7, outside(9)),
    is(O::Str, "indexOf", INT | NEG)
        .id(0x0c0d)
        .at(11, outside(13)),
    is(O::Str, "lastIndexOf", INT | NEG)
        .id(0x0c0e)
        .at(13, outside(15)),
    is(O::Str, "search", INT | NEG)
        .id(0x2014)
        .at(50, outside(52)),
    is(O::Str, "localeCompare", INT | NEG)
        .id(0x0c11)
        .at(14, outside(16)),
    is(O::Str, "startsWith", BOOLEAN)
        .id(0x0c17)
        .at(22, outside(24)),
    is(O::Str, "endsWith", BOOLEAN)
        .id(0x0c0b)
        .at(9, outside(11)),
    is(O::Str, "includes", BOOLEAN)
        .id(0x0c0c)
        .at(10, outside(12)),
    is(O::Str, "charAt", STRING).id(0x0c08).at(6, outside(8)),
    is(O::Str, "at", STRING | UNDEFINED)
        .id(0x0c07)
        .at(5, outside(7)),
    is(O::Str, "slice", STRING).id(0x0c15).at(20, outside(22)),
    is(O::Str, "substring", STRING)
        .id(0x0c18)
        .at(23, outside(25)),
    is(O::Str, "substr", STRING).id(0x0c22).at(32, outside(34)),
    is(O::Str, "trim", STRING).id(0x0c1d).at(29, outside(31)),
    is(O::Str, "trimStart", STRING)
        .id(0x0c1e)
        .at(31, outside(33)),
    is(O::Str, "trimEnd", STRING).id(0x0c1f).at(30, outside(32)),
    is(O::Str, "toLowerCase", STRING)
        .id(0x0c19)
        .at(26, outside(28)),
    is(O::Str, "toUpperCase", STRING)
        .id(0x0c1a)
        .at(27, outside(29)),
    is(O::Str, "padStart", STRING)
        .id(0x0c12)
        .at(16, outside(18)),
    is(O::Str, "padEnd", STRING).id(0x0c13).at(15, outside(17)),
    is(O::Str, "repeat", STRING).id(0x0c14).at(17, outside(19)),
    is(O::Str, "concat", STRING).id(0x0c0a).at(8, outside(10)),
    is(O::Str, "normalize", STRING)
        .id(0x0c30)
        .at(46, outside(48)),
    is(O::Str, "toString", STRING).id(0x0c03).at(3, outside(5)),
    is(O::Str, "valueOf", STRING).id(0x0c04).at(4, outside(6)),
    is(O::Str, "replace", STRING).id(0x0c20).at(18, outside(20)),
    is(O::Str, "replaceAll", STRING)
        .id(0x0c21)
        .at(19, outside(21)),
    is(O::Str, "match", OBJECT | NULL)
        .id(0x2013)
        .at(49, outside(51)),
    row(O::Str, "split", G::Strings, D::Nothing)
        .id(0x0c16)
        .at(21, outside(23)),
    // Numbers.
    is(O::Num, "toFixed", STRING).id(0x080a),
    is(O::Num, "toString", STRING).id(0x0801),
    is(O::Num, "toPrecision", STRING).id(0x080b),
    is(O::Num, "toExponential", STRING).id(0x0809),
    is(O::Num, "toLocaleString", STRING).id(0x080c),
    is(O::Big, "toString", STRING).id(0x2403),
    // Arrays (%Array.prototype%, ARRAY cap=0 -> Outside(2 + field)).
    row(O::Arr, "push", G::Is(INT), D::Adds)
        .id(0x0008)
        .at(2, outside(4)),
    row(O::Arr, "unshift", G::Is(INT), D::Adds)
        .id(0x0622)
        .at(39, outside(41)),
    row(O::Arr, "pop", G::Element, D::Nothing)
        .id(0x0601)
        .at(9, outside(11)),
    row(O::Arr, "shift", G::Element, D::Nothing)
        .id(0x0619)
        .at(30, outside(32)),
    row(O::Arr, "at", G::Element, D::Nothing)
        .id(0x0606)
        .at(11, outside(13)),
    row(O::Arr, "find", G::Element, D::Each)
        .id(0x060c)
        .at(17, outside(19)),
    row(O::Arr, "findLast", G::Element, D::Each)
        .id(0x060e)
        .at(19, outside(21)),
    row(O::Arr, "findIndex", G::Is(INT | NEG), D::Each)
        .id(0x060d)
        .at(18, outside(20)),
    row(O::Arr, "findLastIndex", G::Is(INT | NEG), D::Each)
        .id(0x060f)
        .at(20, outside(22)),
    row(O::Arr, "forEach", G::Is(UNDEFINED), D::Each)
        .id(0x0612)
        .at(23, outside(25)),
    row(O::Arr, "some", G::Is(BOOLEAN), D::Each)
        .id(0x061b)
        .at(32, outside(34)),
    row(O::Arr, "every", G::Is(BOOLEAN), D::Each)
        .id(0x0609)
        .at(14, outside(16)),
    row(O::Arr, "map", G::Mapped, D::Each)
        .id(0x0615)
        .at(26, outside(28)),
    row(O::Arr, "flatMap", G::Mapped, D::Each)
        .id(0x0611)
        .at(22, outside(24)),
    row(O::Arr, "filter", G::Copy, D::Each)
        .id(0x060b)
        .at(16, outside(18)),
    row(O::Arr, "slice", G::Copy, D::Nothing)
        .id(0x061a)
        .at(31, outside(33)),
    row(O::Arr, "concat", G::Copy, D::Nothing)
        .id(0x0607)
        .at(12, outside(14)),
    row(O::Arr, "toReversed", G::Copy, D::Nothing)
        .id(0x061f)
        .at(36, outside(38)),
    row(O::Arr, "toSorted", G::Copy, D::Compare)
        .id(0x0620)
        .at(37, outside(39)),
    row(O::Arr, "splice", G::Copy, D::AddsFrom(2))
        .id(0x061d)
        .at(34, outside(36)),
    row(O::Arr, "reverse", G::This, D::Nothing)
        .id(0x0618)
        .at(29, outside(31)),
    row(O::Arr, "sort", G::This, D::Compare)
        .id(0x061c)
        .at(33, outside(35)),
    row(O::Arr, "fill", G::This, D::Adds)
        .id(0x060a)
        .at(15, outside(17)),
    row(O::Arr, "copyWithin", G::This, D::Nothing)
        .id(0x0608)
        .at(13, outside(15)),
    row(O::Arr, "reduce", G::Folded, D::Fold)
        .id(0x0616)
        .at(27, outside(29)),
    row(O::Arr, "reduceRight", G::Folded, D::Fold)
        .id(0x0617)
        .at(28, outside(30)),
    is(O::Arr, "indexOf", INT | NEG)
        .id(0x0602)
        .at(10, outside(12)),
    is(O::Arr, "lastIndexOf", INT | NEG)
        .id(0x0614)
        .at(25, outside(27)),
    is(O::Arr, "includes", BOOLEAN)
        .id(0x0613)
        .at(24, outside(26)),
    is(O::Arr, "join", STRING).id(0x0006).at(0, outside(2)),
    is(O::Arr, "toString", STRING).id(0x0007).at(1, outside(3)),
    row(O::Arr, "keys", G::Keys, D::Nothing)
        .id(0x001c)
        .at(6, outside(8)),
    row(O::Arr, "values", G::Values, D::Nothing)
        .id(0x0012)
        .at(4, outside(6)),
    row(O::Arr, "entries", G::Entries, D::Nothing)
        .id(0x001d)
        .at(7, outside(9)),
    // Typed arrays (%TypedArray.prototype%, OBJECT cap=4, depth 2 from view instances).
    row(O::Typed, "fill", G::This, D::Adds)
        .id(0x5406)
        .at(11, outside(9)),
    row(O::Typed, "sort", G::This, D::Nothing)
        .id(0x5418)
        .at(29, outside(27)),
    row(O::Typed, "reverse", G::This, D::Nothing)
        .id(0x5412)
        .at(23, outside(21)),
    row(O::Typed, "subarray", G::This, D::Nothing)
        .id(0x5419)
        .at(30, outside(28)),
    row(O::Typed, "slice", G::This, D::Nothing)
        .id(0x5416)
        .at(27, outside(25)),
    row(O::Typed, "set", G::Is(UNDEFINED), D::Nothing)
        .id(0x5415)
        .at(26, outside(24)),
    row(O::Typed, "forEach", G::Is(UNDEFINED), D::Each)
        .id(0x540c)
        .at(17, outside(15)),
    row(O::Typed, "reduce", G::Folded, D::Fold)
        .id(0x5413)
        .at(24, outside(22)),
    is(O::Typed, "indexOf", INT | NEG)
        .id(0x540e)
        .at(19, outside(17)),
    is(O::Typed, "includes", BOOLEAN)
        .id(0x540d)
        .at(18, outside(16)),
    is(O::Typed, "join", STRING).id(0x540f).at(20, outside(18)),
    // Maps and sets (%Map.prototype%, %Set.prototype%, OBJECT cap=4).
    row(O::Map, "get", G::Value, D::Nothing)
        .id(0x1a03)
        .at(1, inside(4)),
    row(O::Map, "set", G::This, D::Sets)
        .id(0x1a04)
        .at(2, inside(5)),
    row(O::Map, "forEach", G::Is(UNDEFINED), D::Each)
        .id(0x1a09)
        .at(7, outside(5)),
    row(O::Map, "keys", G::Keys, D::Nothing)
        .id(0x1a0a)
        .at(8, outside(6)),
    row(O::Map, "values", G::Values, D::Nothing)
        .id(0x1a0c)
        .at(10, outside(8)),
    row(O::Map, "entries", G::Entries, D::Nothing)
        .id(0x1a08)
        .at(6, outside(4)),
    is(O::Map, "has", BOOLEAN).id(0x1a05).at(3, inside(6)),
    is(O::Map, "delete", BOOLEAN).id(0x1a06).at(4, outside(2)),
    is(O::Map, "clear", UNDEFINED).id(0x1a07).at(5, outside(3)),
    row(O::Set, "add", G::This, D::Adds)
        .id(0x1a11)
        .at(2, inside(5)),
    row(O::Set, "forEach", G::Is(UNDEFINED), D::Each)
        .id(0x1a16)
        .at(7, outside(5)),
    row(O::Set, "keys", G::Values, D::Nothing)
        .id(0x1a1e)
        .at(16, outside(14)),
    row(O::Set, "values", G::Values, D::Nothing)
        .id(0x1a1e)
        .at(15, outside(13)),
    row(O::Set, "entries", G::Entries, D::Nothing)
        .id(0x1a15)
        .at(6, outside(4)),
    is(O::Set, "has", BOOLEAN).id(0x1a10).at(1, inside(4)),
    is(O::Set, "delete", BOOLEAN).id(0x1a12).at(3, inside(6)),
    is(O::Set, "clear", UNDEFINED).id(0x1a14).at(5, outside(3)),
    // Promises, functions, regular expressions.
    row(O::Promise, "then", G::Promise, D::Then)
        .id(0x140a)
        .at(1, inside(4)),
    row(O::Promise, "catch", G::This, D::Nothing)
        .id(0x140b)
        .at(2, inside(5)),
    row(O::Promise, "finally", G::This, D::Nothing)
        .id(0x140c)
        .at(3, inside(6)),
    row(O::Function, "call", G::Is(0), D::Calls)
        .id(0x0400)
        .at(8, outside(8)),
    row(O::Function, "apply", G::Is(0), D::Applies)
        .id(0x0401)
        .at(6, outside(6)),
    is(O::Function, "toString", STRING)
        .id(0x0403)
        .at(9, outside(9)),
    is(O::RegExp, "test", BOOLEAN)
        .id(0x2002)
        .at(13, outside(11)),
    is(O::RegExp, "exec", OBJECT | NULL)
        .id(0x2001)
        .at(1, inside(4)),
    is(O::RegExp, "toString", STRING)
        .id(0x2003)
        .at(12, outside(10)),
];

/// Own-property names of built-in namespace and constructor objects, in field order (`tests/places.rs`
/// verifies every table against a live isolate).
pub(crate) static JSON_KEYS: &[&str] = &["parse", "stringify", "rawJSON", "isRawJSON"];
pub(crate) static BIGINT_KEYS: &[&str] = &["length", "name", "prototype", "asIntN", "asUintN"];
pub(crate) static ARRAY_FN_KEYS: &[&str] = &[
    "length",
    "name",
    "prototype",
    "isArray",
    "from",
    "fromAsync",
    "of",
];
pub(crate) static STRING_FN_KEYS: &[&str] = &[
    "length",
    "name",
    "prototype",
    "fromCharCode",
    "fromCodePoint",
    "raw",
];
pub(crate) static DATE_FN_KEYS: &[&str] = &["length", "name", "prototype", "now", "parse", "UTC"];
pub(crate) static NUMBER_FN_KEYS: &[&str] = &[
    "length",
    "name",
    "prototype",
    "isFinite",
    "isInteger",
    "isNaN",
    "isSafeInteger",
    "parseFloat",
    "parseInt",
    "MAX_VALUE",
    "MIN_VALUE",
    "NaN",
    "NEGATIVE_INFINITY",
    "POSITIVE_INFINITY",
    "MAX_SAFE_INTEGER",
    "MIN_SAFE_INTEGER",
    "EPSILON",
];
pub(crate) static OBJECT_FN_KEYS: &[&str] = &[
    "length",
    "name",
    "prototype",
    "getOwnPropertyDescriptor",
    "getOwnPropertyNames",
    "defineProperty",
    "keys",
    "assign",
    "create",
    "defineProperties",
    "entries",
    "freeze",
    "getOwnPropertyDescriptors",
    "getOwnPropertySymbols",
    "getPrototypeOf",
    "hasOwn",
    "is",
    "isExtensible",
    "isFrozen",
    "isSealed",
    "preventExtensions",
    "seal",
    "setPrototypeOf",
    "values",
    "fromEntries",
    "groupBy",
];
pub(crate) static PROMISE_FN_KEYS: &[&str] = &[
    "length",
    "name",
    "prototype",
    "all",
    "allSettled",
    "allKeyed",
    "allSettledKeyed",
    "any",
    "race",
    "resolve",
    "reject",
    "withResolvers",
    "try",
];
pub(crate) static REFLECT_KEYS: &[&str] = &[
    "defineProperty",
    "deleteProperty",
    "apply",
    "construct",
    "get",
    "getOwnPropertyDescriptor",
    "getPrototypeOf",
    "has",
    "isExtensible",
    "ownKeys",
    "preventExtensions",
    "set",
    "setPrototypeOf",
];

/// The names of `Math` in the order of its fields. The test `tests/run.rs` compares it with a run.
pub(crate) static MATH: &[&str] = &[
    "abs",
    "acos",
    "acosh",
    "asin",
    "asinh",
    "atan",
    "atanh",
    "atan2",
    "ceil",
    "cbrt",
    "expm1",
    "clz32",
    "cos",
    "cosh",
    "exp",
    "floor",
    "f16round",
    "fround",
    "hypot",
    "imul",
    "log",
    "log1p",
    "log2",
    "log10",
    "max",
    "min",
    "pow",
    "random",
    "round",
    "sign",
    "sin",
    "sinh",
    "sqrt",
    "sumPrecise",
    "tan",
    "tanh",
    "trunc",
    "E",
    "LN10",
    "LN2",
    "LOG10E",
    "LOG2E",
    "PI",
    "SQRT1_2",
    "SQRT2",
];

/// The `next` of the iterators: of arrays, strings, maps, sets and generators.
pub(crate) const NEXT_ARRAY: u16 = 0x0009;
pub(crate) const NEXT_STRING: u16 = 0x0015;
pub(crate) const NEXT_MAP: u16 = 0x1a0d;
pub(crate) const NEXT_SET: u16 = 0x1a1f;
pub(crate) const NEXT_GENERATOR: u16 = 0x0017;
/// `get %TypedArray%.prototype.length`, `get %Map%.prototype.size`, `get %Set%.prototype.size`.
pub(crate) const VIEW_LENGTH: u16 = 0x5207;
pub(crate) const MAP_SIZE: u16 = 0x1a0b;
pub(crate) const SET_SIZE: u16 = 0x1a1b;

/// The numbers that a built-in object has: the object, the name, the kind.
pub(crate) const NUMBERS: &[(Owner, &str, u32)] = &[
    (Owner::Math, "E", FRACTION),
    (Owner::Math, "LN10", FRACTION),
    (Owner::Math, "LN2", FRACTION),
    (Owner::Math, "LOG10E", FRACTION),
    (Owner::Math, "LOG2E", FRACTION),
    (Owner::Math, "PI", FRACTION),
    (Owner::Math, "SQRT1_2", FRACTION),
    (Owner::Math, "SQRT2", FRACTION),
    (Owner::NumberFn, "EPSILON", FRACTION),
    (Owner::NumberFn, "MAX_SAFE_INTEGER", WIDE),
    (Owner::NumberFn, "MAX_VALUE", FRACTION),
    (Owner::NumberFn, "MIN_SAFE_INTEGER", WIDE | NEG),
    (Owner::NumberFn, "MIN_VALUE", FRACTION),
    (Owner::NumberFn, "NEGATIVE_INFINITY", FRACTION | NEG),
    (Owner::NumberFn, "NaN", FRACTION | NEG),
    (Owner::NumberFn, "POSITIVE_INFINITY", FRACTION),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The lists of the ids: `0x1000  8.0  method  1  "abs"  (%Math%.abs w-c)`.
    fn lists() -> std::io::Result<Vec<(u16, String)>> {
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = vec![crates.join("ep9_vm/tests/golden/vm-builtin-ids.txt")];
        for e in std::fs::read_dir(crates.join("ep9_builtins/tests/golden"))? {
            let path = e?.path();
            if path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("ids-"))
            {
                files.push(path);
            }
        }
        let mut out = Vec::new();
        for f in files {
            for line in std::fs::read_to_string(f)?.lines() {
                let id = line
                    .strip_prefix("0x")
                    .and_then(|l| u16::from_str_radix(l.get(..4)?, 16).ok());
                let place = line
                    .rsplit_once('(')
                    .and_then(|(_, p)| p.split([' ', ')']).next());
                if let (Some(id), Some(place)) = (id, place) {
                    out.push((id, place.to_string()));
                }
            }
        }
        Ok(out)
    }

    fn holder(o: Owner) -> &'static str {
        match o {
            Owner::Global => "globalThis",
            Owner::Math => "%Math%",
            Owner::Json => "%JSON%",
            Owner::Object => "%Object%",
            Owner::ObjectProto => "%Object.prototype%",
            Owner::ArrayFn => "%Array%",
            Owner::StringFn => "%String%",
            Owner::NumberFn => "%Number%",
            Owner::BigIntFn => "%BigInt%",
            Owner::DateFn => "%Date%",
            Owner::PromiseFn => "%Promise%",
            Owner::Reflect => "%Reflect%",
            Owner::Performance => "performance",
            Owner::Str => "%String.prototype%",
            Owner::Num => "%Number.prototype%",
            Owner::Big => "%BigInt.prototype%",
            Owner::Arr => "%Array.prototype%",
            Owner::Typed => "%TypedArray.prototype%",
            Owner::Map => "%Map.prototype%",
            Owner::Set => "%Set.prototype%",
            Owner::Promise => "%Promise.prototype%",
            Owner::Function => "%Function.prototype%",
            Owner::RegExp => "%RegExp.prototype%",
            Owner::Iterator => "%IteratorPrototype%",
        }
    }

    /// Rule B3.
    #[test]
    fn each_id_is_the_one_of_the_engine() -> std::io::Result<()> {
        let lists = lists()?;
        assert!(lists.len() > 800, "{}", lists.len());
        let mut with = 0;
        for b in BUILTINS {
            let Some(id) = b.id else { continue };
            with += 1;
            let at = format!("{}.{}", holder(b.owner), b.name);
            let names = [
                at,
                format!("%{}%", b.name),
                format!("%Number%.{}", b.name),
                format!("%Array.prototype.{}%", b.name),
                if b.owner == Owner::Set && b.name == "keys" {
                    "%Set.prototype%.values".to_string()
                } else {
                    String::new()
                },
            ];
            assert!(
                lists.iter().any(|(i, p)| *i == id && names.contains(p)),
                "{:?} {} has the id {id:#06x}, which is {:?}",
                b.owner,
                b.name,
                lists.iter().filter(|x| x.0 == id).collect::<Vec<_>>()
            );
        }
        assert!(with > 100, "{with}");
        Ok(())
    }
}
