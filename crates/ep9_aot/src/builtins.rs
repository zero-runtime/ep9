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

use crate::value::{
    ANY, BIGINT, BOOLEAN, FRACTION, FULL, INT, NULL, OBJECT, STRING, SYMBOL, UNDEFINED, WIDE,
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
}

const fn row(owner: Owner, name: &'static str, gives: Gives, does: Does) -> Builtin {
    Builtin {
        owner,
        name,
        gives,
        does,
        members: None,
        id: None,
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
}

use Does as D;
use Gives as G;
use Owner as O;

/// Every row (rules B1 to B3).
pub(crate) static BUILTINS: &[Builtin] = &[
    // The global object.
    with(is(O::Global, "Math", OBJECT), O::Math),
    with(is(O::Global, "JSON", OBJECT), O::Json),
    with(is(O::Global, "Object", ANY), O::Object).id(0x0002),
    with(is(O::Global, "Array", ANY), O::ArrayFn).id(0x0005),
    with(is(O::Global, "String", STRING), O::StringFn).id(0x0c00),
    with(is(O::Global, "Number", INT | FRACTION), O::NumberFn).id(0x0800),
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
    is(O::Global, "Uint8ClampedArray", ANY).id(0x520a),
    is(O::Global, "RegExp", OBJECT).id(0x2000),
    is(O::Global, "parseInt", INT).id(0x0808),
    is(O::Global, "parseFloat", INT | FRACTION).id(0x0807),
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
    is(O::Math, "imul", FULL).id(0x100d),
    is(O::Math, "clz32", INT).id(0x100b),
    is(O::Math, "sign", INT).id(0x1008),
    is(O::Math, "random", FRACTION).id(0x100f),
    is(O::Math, "pow", FRACTION).id(0x1006),
    is(O::Math, "sin", FRACTION).id(0x101f),
    is(O::Math, "cos", FRACTION).id(0x1018),
    is(O::Math, "tan", FRACTION).id(0x1021),
    is(O::Math, "asin", FRACTION).id(0x1012),
    is(O::Math, "acos", FRACTION).id(0x1010),
    is(O::Math, "atan", FRACTION).id(0x1014),
    is(O::Math, "atan2", FRACTION).id(0x1016),
    is(O::Math, "exp", FRACTION).id(0x100c),
    is(O::Math, "expm1", FRACTION).id(0x101a),
    is(O::Math, "log", FRACTION).id(0x100e),
    is(O::Math, "log1p", FRACTION).id(0x101c),
    is(O::Math, "log2", FRACTION).id(0x101e),
    is(O::Math, "log10", FRACTION).id(0x101d),
    is(O::Math, "hypot", FRACTION).id(0x101b),
    is(O::Math, "cbrt", FRACTION).id(0x1017),
    is(O::Math, "fround", FRACTION).id(0x1003),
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
    is(O::NumberFn, "parseInt", INT).id(0x0808),
    is(O::NumberFn, "parseFloat", INT | FRACTION).id(0x0807),
    is(O::NumberFn, "MAX_SAFE_INTEGER", WIDE),
    is(O::NumberFn, "MIN_SAFE_INTEGER", WIDE),
    is(O::NumberFn, "MAX_VALUE", FRACTION),
    is(O::NumberFn, "EPSILON", FRACTION),
    is(O::BigIntFn, "asUintN", BIGINT).id(0x2402),
    is(O::BigIntFn, "asIntN", BIGINT).id(0x2401),
    is(O::DateFn, "now", WIDE).id(0x1801),
    row(O::PromiseFn, "resolve", G::Promise, D::Nothing).id(0x1405),
    row(O::PromiseFn, "all", G::AllPromises, D::Nothing).id(0x1401),
    is(O::Reflect, "has", BOOLEAN).id(0x1607),
    is(O::Performance, "now", FRACTION),
    // Strings.
    is(O::Str, "charCodeAt", INT).id(0x0c02),
    is(O::Str, "codePointAt", INT).id(0x0c09),
    is(O::Str, "indexOf", INT).id(0x0c0d),
    is(O::Str, "lastIndexOf", INT).id(0x0c0e),
    is(O::Str, "search", INT).id(0x2014),
    is(O::Str, "localeCompare", INT).id(0x0c11),
    is(O::Str, "startsWith", BOOLEAN).id(0x0c17),
    is(O::Str, "endsWith", BOOLEAN).id(0x0c0b),
    is(O::Str, "includes", BOOLEAN).id(0x0c0c),
    is(O::Str, "charAt", STRING).id(0x0c08),
    is(O::Str, "at", STRING | UNDEFINED).id(0x0c07),
    is(O::Str, "slice", STRING).id(0x0c15),
    is(O::Str, "substring", STRING).id(0x0c18),
    is(O::Str, "substr", STRING).id(0x0c22),
    is(O::Str, "trim", STRING).id(0x0c1d),
    is(O::Str, "trimStart", STRING).id(0x0c1e),
    is(O::Str, "trimEnd", STRING).id(0x0c1f),
    is(O::Str, "toLowerCase", STRING).id(0x0c19),
    is(O::Str, "toUpperCase", STRING).id(0x0c1a),
    is(O::Str, "padStart", STRING).id(0x0c12),
    is(O::Str, "padEnd", STRING).id(0x0c13),
    is(O::Str, "repeat", STRING).id(0x0c14),
    is(O::Str, "concat", STRING).id(0x0c0a),
    is(O::Str, "normalize", STRING).id(0x0c30),
    is(O::Str, "toString", STRING).id(0x0c03),
    is(O::Str, "replace", STRING).id(0x0c20),
    is(O::Str, "replaceAll", STRING).id(0x0c21),
    is(O::Str, "match", OBJECT | NULL).id(0x2013),
    row(O::Str, "split", G::Strings, D::Nothing).id(0x0c16),
    // Numbers.
    is(O::Num, "toFixed", STRING).id(0x080a),
    is(O::Num, "toString", STRING).id(0x0801),
    is(O::Num, "toPrecision", STRING).id(0x080b),
    is(O::Num, "toExponential", STRING).id(0x0809),
    is(O::Num, "toLocaleString", STRING).id(0x080c),
    is(O::Big, "toString", STRING).id(0x2403),
    // Arrays.
    row(O::Arr, "push", G::Is(INT), D::Adds).id(0x0008),
    row(O::Arr, "unshift", G::Is(INT), D::Adds).id(0x0622),
    row(O::Arr, "pop", G::Element, D::Nothing).id(0x0601),
    row(O::Arr, "shift", G::Element, D::Nothing).id(0x0619),
    row(O::Arr, "at", G::Element, D::Nothing).id(0x0606),
    row(O::Arr, "find", G::Element, D::Each).id(0x060c),
    row(O::Arr, "findLast", G::Element, D::Each).id(0x060e),
    row(O::Arr, "findIndex", G::Is(INT), D::Each).id(0x060d),
    row(O::Arr, "findLastIndex", G::Is(INT), D::Each).id(0x060f),
    row(O::Arr, "forEach", G::Is(UNDEFINED), D::Each).id(0x0612),
    row(O::Arr, "some", G::Is(BOOLEAN), D::Each).id(0x061b),
    row(O::Arr, "every", G::Is(BOOLEAN), D::Each).id(0x0609),
    row(O::Arr, "map", G::Mapped, D::Each).id(0x0615),
    row(O::Arr, "flatMap", G::Mapped, D::Each).id(0x0611),
    row(O::Arr, "filter", G::Copy, D::Each).id(0x060b),
    row(O::Arr, "slice", G::Copy, D::Nothing).id(0x061a),
    row(O::Arr, "concat", G::Copy, D::Nothing).id(0x0607),
    row(O::Arr, "toReversed", G::Copy, D::Nothing).id(0x061f),
    row(O::Arr, "toSorted", G::Copy, D::Compare).id(0x0620),
    row(O::Arr, "splice", G::Copy, D::AddsFrom(2)).id(0x061d),
    row(O::Arr, "reverse", G::This, D::Nothing).id(0x0618),
    row(O::Arr, "sort", G::This, D::Compare).id(0x061c),
    row(O::Arr, "fill", G::This, D::Adds).id(0x060a),
    row(O::Arr, "copyWithin", G::This, D::Nothing).id(0x0608),
    row(O::Arr, "reduce", G::Folded, D::Fold).id(0x0616),
    row(O::Arr, "reduceRight", G::Folded, D::Fold).id(0x0617),
    is(O::Arr, "indexOf", INT).id(0x0602),
    is(O::Arr, "lastIndexOf", INT).id(0x0614),
    is(O::Arr, "includes", BOOLEAN).id(0x0613),
    is(O::Arr, "join", STRING).id(0x0006),
    is(O::Arr, "toString", STRING),
    row(O::Arr, "keys", G::Keys, D::Nothing).id(0x001c),
    row(O::Arr, "values", G::Values, D::Nothing).id(0x0012),
    row(O::Arr, "entries", G::Entries, D::Nothing).id(0x001d),
    // Typed arrays.
    row(O::Typed, "fill", G::This, D::Nothing).id(0x5406),
    row(O::Typed, "sort", G::This, D::Nothing).id(0x5418),
    row(O::Typed, "reverse", G::This, D::Nothing).id(0x5412),
    row(O::Typed, "subarray", G::This, D::Nothing).id(0x5419),
    row(O::Typed, "slice", G::This, D::Nothing).id(0x5416),
    row(O::Typed, "set", G::Is(UNDEFINED), D::Nothing).id(0x5415),
    row(O::Typed, "forEach", G::Is(UNDEFINED), D::Each).id(0x540c),
    row(O::Typed, "reduce", G::Folded, D::Fold).id(0x5413),
    is(O::Typed, "indexOf", INT).id(0x540e),
    is(O::Typed, "includes", BOOLEAN).id(0x540d),
    is(O::Typed, "join", STRING).id(0x540f),
    // Maps and sets.
    row(O::Map, "get", G::Value, D::Nothing).id(0x1a03),
    row(O::Map, "set", G::This, D::Sets).id(0x1a04),
    row(O::Map, "forEach", G::Is(UNDEFINED), D::Each).id(0x1a09),
    row(O::Map, "keys", G::Keys, D::Nothing).id(0x1a0a),
    row(O::Map, "values", G::Values, D::Nothing).id(0x1a0c),
    row(O::Map, "entries", G::Entries, D::Nothing).id(0x1a08),
    is(O::Map, "has", BOOLEAN).id(0x1a05),
    is(O::Map, "delete", BOOLEAN).id(0x1a06),
    is(O::Map, "clear", UNDEFINED).id(0x1a07),
    row(O::Set, "add", G::This, D::Adds).id(0x1a11),
    row(O::Set, "forEach", G::Is(UNDEFINED), D::Each).id(0x1a16),
    row(O::Set, "keys", G::Values, D::Nothing),
    row(O::Set, "values", G::Values, D::Nothing).id(0x1a1e),
    is(O::Set, "has", BOOLEAN).id(0x1a10),
    is(O::Set, "delete", BOOLEAN).id(0x1a12),
    is(O::Set, "clear", UNDEFINED).id(0x1a14),
    // Promises, functions, regular expressions.
    row(O::Promise, "then", G::Promise, D::Then).id(0x140a),
    row(O::Promise, "catch", G::This, D::Nothing).id(0x140b),
    row(O::Promise, "finally", G::This, D::Nothing).id(0x140c),
    row(O::Function, "call", G::Is(0), D::Calls).id(0x0400),
    row(O::Function, "apply", G::Is(0), D::Applies).id(0x0401),
    is(O::Function, "toString", STRING).id(0x0403),
    is(O::RegExp, "test", BOOLEAN).id(0x2002),
    is(O::RegExp, "exec", OBJECT | NULL).id(0x2001),
    is(O::RegExp, "toString", STRING).id(0x2003),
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
/// `get %TypedArray%.prototype.length`.
pub(crate) const VIEW_LENGTH: u16 = 0x5207;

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
    (Owner::NumberFn, "MIN_SAFE_INTEGER", WIDE),
    (Owner::NumberFn, "MIN_VALUE", FRACTION),
    (Owner::NumberFn, "NEGATIVE_INFINITY", FRACTION),
    (Owner::NumberFn, "NaN", FRACTION),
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
            let names = [at, format!("%{}%", b.name), format!("%Number%.{}", b.name)];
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
