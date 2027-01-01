//! Array builtins (§23.1): module `array`, block 3. Targets `%Array%` and `%Array.prototype%`
//! (`IntrinsicId::Array`, `IntrinsicId::ArrayPrototype`), and `%Object%` for the two statics
//! that read an iterable into groups or entries (`Object.fromEntries`, `Object.groupBy`).
//!
//! The `Array` constructor and `Array.prototype.join`/`toString`/`push`/`values`/`keys`/
//! `entries` are VM builtins (block 0, `natives.rs`).
//! Week 4 (P3-BLTA): `Array.isArray`, `Array.prototype.pop`, `indexOf`. M2-P4 (B-ARRAY): the
//! rest of ES2025 §23.1 except `@@unscopables` (it needs an object-valued table entry).
//! M6-P1 (SPEC-A): `Array.fromAsync` (ES2026 §23.1.2.2).
//!
//! | Builtin | Template | Pattern |
//! |---|---|---|
//! | `Array.isArray` | 1 | a pure static predicate |
//! | `pop`, `indexOf` and the other generic methods | 6 | generic over array-likes: every element access goes through the index ObjectOps (`get_index`, `has_index`, `set_index`, `delete_index`), which need no key for an element or a missing index; each loop polls once per pass |
//! | `Array.from`, `Object.fromEntries`, `Object.groupBy` | 7 | an iterable (`get_iterator`, `iterator_step_value`, `iterator_close`) |
//! | `Array.fromAsync` | 7 | an async iterable, an iterable or an array-like, read by an async closure: a state record and one built-in closure pair per Await (`from_async`) |
//! | `map`, `filter`, `slice`, `splice`, `concat`, `flat`, `flatMap` | 6 | ArraySpeciesCreate (`array_species_create`): `@@species` read through `%Symbol%` |
//! | `sort`, `toSorted` | 6 | SortIndexedProperties: the values in a `ScratchList`, a stable sort of indices (`Order::sort`: binary insertion below 64 values, else `merge_sort`) |
//! | `shift`, `indexOf`, `lastIndexOf`, `includes` | 6 | ARRAY-DENSE-FAST: on an Array with a dense store, the VM's fast path first (`Cx::dense_shift`; the loops `Cx::dense_index_of`, `dense_last_index_of`, `dense_includes`, which stop at a hole if a prototype may have an index key); the spec steps for the rest. The fast paths take one budget unit per index, as the spec loop (M2-P2-POLL); a `shift` that moves the start of the store has no loop and takes none |
//! | `slice`, `concat`, `splice`, `reverse` | 6 | ARRAY-DENSE-COPY: the whole result in one pass when no step runs JS (`Cx::dense_concat`, `Cx::dense_slice`), else the elements up to the next hole in one block (`Cx::dense_copy`, `Cx::dense_reverse`), then the spec steps; one budget unit per index |
//! | `map`, `filter` | 6 | the result is made at the end (`Cx::late_array`) when ArraySpeciesCreate gives a plain %Array% |
//! | `get Array[@@species]` | 5 | a getter with a symbol key |
//!
//! Owner of the templates: P3-BLTA (see `TEMPLATES.md`). Ids are append-only: definition `i`
//! of [`DEFS`] is `BuiltinId::new(BLOCK, i)`, pinned by `tests/golden/ids-array.txt`.

use core::cmp::Ordering;

use ep9_vm::abi::{Callback, DenseRead, ObjectClass, PromiseCapability, Walk};
use ep9_vm::{
    Args, BuiltinDef, BuiltinModule, Cx, DenseFind, DenseShift, HostFn, IntrinsicDef, IntrinsicId,
    JsKey, JsObject, JsResult, JsString, JsSymbol, Local, ObjectProps, PropDef, PropKey,
    ScratchList, Throw, WellKnownSymbol,
};

use crate::values::Values;

/// This module's block of builtin ids.
pub const BLOCK: u8 = 3;

/// Definition indices (ids `BLOCK.i`).
mod def {
    pub const IS_ARRAY: u16 = 0;
    pub const POP: u16 = 1;
    pub const INDEX_OF: u16 = 2;
    // ---- M2-P4 (B-ARRAY) ----
    pub const FROM: u16 = 3;
    pub const OF: u16 = 4;
    pub const SPECIES: u16 = 5;
    pub const AT: u16 = 6;
    pub const CONCAT: u16 = 7;
    pub const COPY_WITHIN: u16 = 8;
    pub const EVERY: u16 = 9;
    pub const FILL: u16 = 10;
    pub const FILTER: u16 = 11;
    pub const FIND: u16 = 12;
    pub const FIND_INDEX: u16 = 13;
    pub const FIND_LAST: u16 = 14;
    pub const FIND_LAST_INDEX: u16 = 15;
    pub const FLAT: u16 = 16;
    pub const FLAT_MAP: u16 = 17;
    pub const FOR_EACH: u16 = 18;
    pub const INCLUDES: u16 = 19;
    pub const LAST_INDEX_OF: u16 = 20;
    pub const MAP: u16 = 21;
    pub const REDUCE: u16 = 22;
    pub const REDUCE_RIGHT: u16 = 23;
    pub const REVERSE: u16 = 24;
    pub const SHIFT: u16 = 25;
    pub const SLICE: u16 = 26;
    pub const SOME: u16 = 27;
    pub const SORT: u16 = 28;
    pub const SPLICE: u16 = 29;
    pub const TO_LOCALE_STRING: u16 = 30;
    pub const TO_REVERSED: u16 = 31;
    pub const TO_SORTED: u16 = 32;
    pub const TO_SPLICED: u16 = 33;
    pub const UNSHIFT: u16 = 34;
    pub const WITH: u16 = 35;
    pub const FROM_ENTRIES: u16 = 36;
    pub const GROUP_BY: u16 = 37;
    // ---- M6-P1 (SPEC-A) ----
    pub const FROM_ASYNC: u16 = 38;
}

/// The builtin functions, in id order (append-only).
pub const DEFS: &[BuiltinDef] = &[
    BuiltinDef::method("isArray", 1, is_array), // 3.0
    BuiltinDef::method("pop", 0, pop),          // 3.1
    BuiltinDef::method("indexOf", 1, index_of), // 3.2
    // ---- M2-P4 (B-ARRAY) ----
    BuiltinDef::method("from", 1, from),              // 3.3
    BuiltinDef::method("of", 0, of),                  // 3.4
    BuiltinDef::getter("[Symbol.species]", species),  // 3.5
    BuiltinDef::method("at", 1, at),                  // 3.6
    BuiltinDef::method("concat", 1, concat),          // 3.7
    BuiltinDef::method("copyWithin", 2, copy_within), // 3.8
    BuiltinDef::method("every", 1, every),            // 3.9
    BuiltinDef::method("fill", 1, fill),              // 3.10
    BuiltinDef::method("filter", 1, filter),          // 3.11
    BuiltinDef::method("find", 1, find),              // 3.12
    BuiltinDef::method("findIndex", 1, find_index),   // 3.13
    BuiltinDef::method("findLast", 1, find_last),     // 3.14
    BuiltinDef::method("findLastIndex", 1, find_last_index), // 3.15
    BuiltinDef::method("flat", 0, flat),              // 3.16
    BuiltinDef::method("flatMap", 1, flat_map),       // 3.17
    BuiltinDef::method("forEach", 1, for_each),       // 3.18
    BuiltinDef::method("includes", 1, includes),      // 3.19
    BuiltinDef::method("lastIndexOf", 1, last_index_of), // 3.20
    BuiltinDef::method("map", 1, map),                // 3.21
    BuiltinDef::method("reduce", 1, reduce),          // 3.22
    BuiltinDef::method("reduceRight", 1, reduce_right), // 3.23
    BuiltinDef::method("reverse", 0, reverse),        // 3.24
    BuiltinDef::method("shift", 0, shift),            // 3.25
    BuiltinDef::method("slice", 2, slice),            // 3.26
    BuiltinDef::method("some", 1, some),              // 3.27
    BuiltinDef::method("sort", 1, sort),              // 3.28
    BuiltinDef::method("splice", 2, splice),          // 3.29
    BuiltinDef::method("toLocaleString", 0, to_locale_string), // 3.30
    BuiltinDef::method("toReversed", 0, to_reversed), // 3.31
    BuiltinDef::method("toSorted", 1, to_sorted),     // 3.32
    BuiltinDef::method("toSpliced", 2, to_spliced),   // 3.33
    BuiltinDef::method("unshift", 1, unshift),        // 3.34
    BuiltinDef::method("with", 2, with),              // 3.35
    BuiltinDef::method("fromEntries", 1, object_from_entries), // 3.36
    BuiltinDef::method("groupBy", 2, object_group_by), // 3.37
    // ---- M6-P1 (SPEC-A) ----
    BuiltinDef::method("fromAsync", 1, from_async), // 3.38
];

/// The intrinsics this module makes.
pub const INTRINSICS: &[IntrinsicDef] = &[];

/// The properties this module adds, per object.
pub const PROPS: &[ObjectProps] = &[
    ObjectProps {
        target: IntrinsicId::Array,
        props: &[
            PropDef::method(PropKey::Str("isArray"), def::IS_ARRAY),
            PropDef::method(PropKey::Str("from"), def::FROM),
            PropDef::method(PropKey::Str("fromAsync"), def::FROM_ASYNC),
            PropDef::method(PropKey::Str("of"), def::OF),
            // §23.1.2.5: an accessor {c} with a getter and no setter.
            PropDef::accessor(
                PropKey::Symbol(WellKnownSymbol::SPECIES),
                Some(def::SPECIES),
                None,
            ),
        ],
    },
    ObjectProps {
        target: IntrinsicId::ArrayPrototype,
        props: &[
            PropDef::method(PropKey::Str("pop"), def::POP),
            PropDef::method(PropKey::Str("indexOf"), def::INDEX_OF),
            PropDef::method(PropKey::Str("at"), def::AT),
            PropDef::method(PropKey::Str("concat"), def::CONCAT),
            PropDef::method(PropKey::Str("copyWithin"), def::COPY_WITHIN),
            PropDef::method(PropKey::Str("every"), def::EVERY),
            PropDef::method(PropKey::Str("fill"), def::FILL),
            PropDef::method(PropKey::Str("filter"), def::FILTER),
            PropDef::method(PropKey::Str("find"), def::FIND),
            PropDef::method(PropKey::Str("findIndex"), def::FIND_INDEX),
            PropDef::method(PropKey::Str("findLast"), def::FIND_LAST),
            PropDef::method(PropKey::Str("findLastIndex"), def::FIND_LAST_INDEX),
            PropDef::method(PropKey::Str("flat"), def::FLAT),
            PropDef::method(PropKey::Str("flatMap"), def::FLAT_MAP),
            PropDef::method(PropKey::Str("forEach"), def::FOR_EACH),
            PropDef::method(PropKey::Str("includes"), def::INCLUDES),
            PropDef::method(PropKey::Str("lastIndexOf"), def::LAST_INDEX_OF),
            PropDef::method(PropKey::Str("map"), def::MAP),
            PropDef::method(PropKey::Str("reduce"), def::REDUCE),
            PropDef::method(PropKey::Str("reduceRight"), def::REDUCE_RIGHT),
            PropDef::method(PropKey::Str("reverse"), def::REVERSE),
            PropDef::method(PropKey::Str("shift"), def::SHIFT),
            PropDef::method(PropKey::Str("slice"), def::SLICE),
            PropDef::method(PropKey::Str("some"), def::SOME),
            PropDef::method(PropKey::Str("sort"), def::SORT),
            PropDef::method(PropKey::Str("splice"), def::SPLICE),
            PropDef::method(PropKey::Str("toLocaleString"), def::TO_LOCALE_STRING),
            PropDef::method(PropKey::Str("toReversed"), def::TO_REVERSED),
            PropDef::method(PropKey::Str("toSorted"), def::TO_SORTED),
            PropDef::method(PropKey::Str("toSpliced"), def::TO_SPLICED),
            PropDef::method(PropKey::Str("unshift"), def::UNSHIFT),
            PropDef::method(PropKey::Str("with"), def::WITH),
        ],
    },
    // §20.1.2.7, §20.1.2.12. Several modules may target one intrinsic (builtins.rs); a key
    // defined twice on one object is a table error, so object.rs never defines these.
    ObjectProps {
        target: IntrinsicId::Object,
        props: &[
            PropDef::method(PropKey::Str("fromEntries"), def::FROM_ENTRIES),
            PropDef::method(PropKey::Str("groupBy"), def::GROUP_BY),
        ],
    },
];

/// The module ([`crate::TABLE`] installs it).
pub const MODULE: BuiltinModule = BuiltinModule {
    name: "array",
    block: BLOCK,
    defs: DEFS,
    intrinsics: INTRINSICS,
    props: PROPS,
};

// ---- helpers shared with the other modules of this crate ------------------------------------

/// The property key of the integer index `i` (`! ToString(𝔽(i))`, an atom), for `i` up to
/// 2^53 - 1: decimal digits, the same text as Number::toString for these integers. Formats
/// on the native stack; interning finds an existing atom without allocating.
pub(crate) fn index_key<'s>(cx: &mut Cx<'s>, i: u64) -> Local<'s, JsKey> {
    let mut buf = [0u8; 20];
    let mut at = buf.len();
    let mut n = i;
    loop {
        at -= 1;
        buf[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    let text = core::str::from_utf8(&buf[at..]).expect("ASCII digits");
    cx.key(text)
}

/// LengthOfArrayLike ( obj ) (§7.3.18).
pub(crate) fn length_of_array_like<'s>(cx: &mut Cx<'s>, obj: Local<'s, JsObject>) -> JsResult<u64> {
    // 1. Return ℝ(? ToLength(? Get(obj, "length"))). (The own `length` of an Array needs no Get.)
    if let Some(len) = cx.array_length(obj) {
        return Ok(len);
    }
    let len = cx.get(obj, "length")?;
    cx.to_length(len)
}

// ---- helpers of this module ------------------------------------------------------------------

/// The builtin `get Array [ @@species ]`.
pub(crate) const SPECIES: ep9_vm::BuiltinId = MODULE.id(def::SPECIES);

/// 2^53 - 1, the largest length (§7.1.20 ToLength).
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// 2^32 - 1, the largest array length (§10.4.2.2 ArrayCreate step 1).
const MAX_ARRAY_LENGTH: u64 = u32::MAX as u64;

/// How deep `flat` and `flatMap` recurse into nested arrays before the RangeError a native
/// stack overflow would give (FlattenIntoArray recurses once per level; V8 throws the same
/// RangeError at its stack limit). Each level also calls `Cx::check_native_stack`, which
/// throws first on a small native stack.
const MAX_FLATTEN_DEPTH: u32 = 10_000;

/// 𝔽(n) for an index or a length (at most 2^53 - 1, so exact).
#[inline(always)]
fn number(n: u64) -> Local<'static> {
    match i32::try_from(n) {
        Ok(i) => Local::int32(i),
        Err(_) => Local::number(n as f64),
    }
}

/// The well-known symbol `w`: the value of its property of `%Symbol%`, which is non-writable and
/// non-configurable (§20.4.2), with no read of it.
fn well_known<'s>(cx: &mut Cx<'s>, w: WellKnownSymbol) -> JsResult<Local<'s, JsSymbol>> {
    if !cx.has_intrinsic(IntrinsicId::Symbol) {
        return Err(cx.not_implemented("well-known symbols without the Symbol module"));
    }
    Ok(cx.well_known_symbol(w))
}

/// The callback argument `f` of a method, if IsCallable(f), else a TypeError.
fn callback<'s>(cx: &mut Cx<'s>, f: Local<'s>, _method: &str) -> JsResult<Local<'s>> {
    if cx.is_callable(f) {
        Ok(f)
    } else {
        Err(cx.throw_not_callable(f))
    }
}

/// HasProperty(O, ! ToString(𝔽(k))), then Get of it if it is there: `None` if it is not. An
/// element or a hole of a dense Array takes one read (`Cx::dense_read`: neither step runs JS).
/// After 2 indices in a row that needed the steps and were not there the loop does not try that
/// read up to the next index that is there, so a long run of them takes only the steps.
#[inline(always)]
fn present_index<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    k: u64,
    reads: &mut Reads,
) -> JsResult<Option<Local<'s>>> {
    if reads.absent < 2
        && let Some(slot) = cx.dense_read(&mut reads.seen, o, k)
    {
        reads.absent = 0;
        return Ok(slot);
    }
    if cx.has_index(o, k)? {
        reads.absent = 0;
        cx.get_index(o, k).map(Some)
    } else {
        reads.absent += 1;
        Ok(None)
    }
}

/// What a loop with [`present_index`] keeps from one index to the next.
#[derive(Default)]
struct Reads {
    /// How many indices before this one, in a row, needed the steps and were not there.
    absent: u64,
    seen: DenseRead,
}

/// CreateDataPropertyOrThrow(O, ! ToString(𝔽(k)), v) (§7.3.7).
fn create_index<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, k: u64, v: Local<'s>) -> JsResult<()> {
    cx.create_data_property_index_or_throw(o, k, v)
}

/// Set(O, "length", 𝔽(len), true) (§7.3.4).
fn set_length<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, len: u64) -> JsResult<()> {
    // The Set of the value that a writable `length` has changes nothing.
    if cx.array_length_is(o, len) {
        return Ok(());
    }
    cx.set(o, "length", number(len), true).map(|_| ())
}

/// The relative index of `slice`, `fill`, `copyWithin`, `splice` and the others (for
/// example §23.1.3.28 steps 3-5): ToIntegerOrInfinity(`v`) taken from the end when
/// negative, clamped to [0, len]. `v` undefined gives `default`.
#[inline(always)]
fn relative_index<'s>(cx: &mut Cx<'s>, v: Local<'s>, len: u64, default: u64) -> JsResult<u64> {
    if v.is_undefined() {
        return Ok(default);
    }
    if let Some(i) = v.as_int32() {
        let i = i64::from(i);
        return Ok(if i < 0 {
            len.saturating_sub(i.unsigned_abs())
        } else {
            len.min(i as u64)
        });
    }
    relative_index_slow(cx, v, len)
}

#[inline(never)]
fn relative_index_slow<'s>(cx: &mut Cx<'s>, v: Local<'s>, len: u64) -> JsResult<u64> {
    let rel = cx.to_integer_or_infinity(v)?;
    let len_f = len as f64;
    Ok(if rel == f64::NEG_INFINITY {
        0
    } else if rel < 0.0 {
        (len_f + rel).max(0.0) as u64
    } else {
        rel.min(len_f) as u64
    })
}

/// SameValueZero ( x, y ) (§7.2.11).
fn same_value_zero<'s>(cx: &Cx<'s>, x: Local<'s>, y: Local<'s>) -> bool {
    if let (Some(a), Some(b)) = (x.as_number(), y.as_number()) {
        return a == b || (a.is_nan() && b.is_nan());
    }
    cx.same_value(x, y)
}

/// ArrayCreate ( length ) (§10.4.2.2) with the prototype %Array.prototype%.
fn array_create<'s>(cx: &mut Cx<'s>, length: u64) -> JsResult<Local<'s, JsObject>> {
    // 1. If length > 2^32 - 1, throw a RangeError exception.
    if length > MAX_ARRAY_LENGTH {
        return Err(cx.throw_range_error("Invalid array length"));
    }
    // 2-7. A new Array exotic object with "length" length.
    Ok(cx.new_array_of_length(length as u32).into())
}

/// ArraySpeciesCreate ( originalArray, length ) (§10.4.2.3).
fn array_species_create<'s>(
    cx: &mut Cx<'s>,
    original: Local<'s, JsObject>,
    length: u64,
) -> JsResult<Local<'s, JsObject>> {
    // ARRAY-DENSE-COPY: the steps read `constructor` and `@@species` and give %Array%.
    if cx.array_species_is_intrinsic(original, MODULE.id(def::SPECIES)) {
        return array_create(cx, length);
    }
    // 1. Let isArray be ? IsArray(originalArray).
    // 2. If isArray is false, return ? ArrayCreate(length).
    if !cx.is_array_or_throw(original)? {
        return array_create(cx, length);
    }
    // 3. Let C be ? Get(originalArray, "constructor").
    let mut c = cx.get(original, "constructor")?;
    // 4. If IsConstructor(C) is true, then
    //    a-b. Let thisRealm be the current Realm Record; let realmC be ? GetFunctionRealm(C).
    //    c. If thisRealm and realmC are not the same Realm Record, then: if SameValue(C,
    //       realmC.[[Intrinsics]].[[%Array%]]) is true, set C to undefined. (C is realmC's
    //       %Array% and not the current one: each realm has its own %Array%.)
    if cx.is_constructor(c) {
        let realm_array = cx.try_function_realm_intrinsic(c, IntrinsicId::Array)?;
        if c.is_same_bits(&realm_array) && !c.is_same_bits(&cx.intrinsic(IntrinsicId::Array)) {
            c = Local::undefined();
        }
    }
    // 5. If C is an Object, then
    if let Some(co) = c.as_object() {
        // a. Set C to ? Get(C, %Symbol.species%).
        let species = well_known(cx, WellKnownSymbol::SPECIES)?;
        c = cx.get(co, species)?;
        // b. If C is null, set C to undefined.
        if c.is_null() {
            c = Local::undefined();
        }
    }
    // 6. If C is undefined, return ? ArrayCreate(length).
    if c.is_undefined() {
        return array_create(cx, length);
    }
    // 7. If IsConstructor(C) is false, throw a TypeError exception.
    if !cx.is_constructor(c) {
        return Err(cx.throw_type_error("object.constructor[Symbol.species] is not a constructor"));
    }
    // 8. Return ? Construct(C, « 𝔽(length) »). For %Array% that is ArrayCreate(length) (the
    //    Array constructor with one Number argument, §23.1.1.1 step 6).
    if c.is_same_bits(&cx.intrinsic(IntrinsicId::Array)) {
        return array_create(cx, length);
    }
    cx.construct(c, &[number(length)], c)
}

/// True if ArraySpeciesCreate(`original`, `length`) is a new %Array% and runs no JS.
fn species_is_plain<'s>(cx: &Cx<'s>, original: Local<'s, JsObject>, length: u64) -> bool {
    // The `length` of an Array is a valid one: ArrayCreate(length) does not throw.
    length <= MAX_ARRAY_LENGTH && cx.array_species_is_intrinsic(original, MODULE.id(def::SPECIES))
}

/// ArraySpeciesCreate(`original`, `length`) for a builtin that sets `length` of the result at its
/// end, and whether the result is `plain`: a new %Array% that no JS can reach before the end. A
/// plain one starts empty, so it stays packed.
fn result_array<'s>(
    cx: &mut Cx<'s>,
    original: Local<'s, JsObject>,
    length: u64,
) -> JsResult<(Local<'s, JsObject>, bool)> {
    if species_is_plain(cx, original, length) {
        return Ok((cx.new_array_of_length(0).into(), true));
    }
    Ok((array_species_create(cx, original, length)?, false))
}

/// The first hole of a result `a` that [`result_array`] made empty (`short`): `a` gets the
/// `length` that the builtin sets at its end now, so that the elements behind the hole go in as
/// into an Array of that length. Nothing for another result, or at a later hole.
#[inline(always)]
fn at_hole<'s>(cx: &mut Cx<'s>, short: &mut bool, a: Local<'s, JsObject>, length: u64) {
    if core::mem::take(short)
        && let Some(a) = a.value().as_array()
    {
        cx.set_result_length(a, length);
    }
}

/// The kinds of the loops over an array-like that call a callback per present element.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Test {
    Every,
    Some,
    ForEach,
}

impl Test {
    /// The result of the loop that ran to the end.
    fn at_end<'s>(self) -> Local<'s> {
        match self {
            Test::Every => Local::boolean(true),
            Test::Some => Local::boolean(false),
            Test::ForEach => Local::undefined(),
        }
    }
}

/// `every`, `some` and `forEach` (§23.1.3.6, §23.1.3.29, §23.1.3.15): the same steps with a
/// different result.
fn each<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    kind: Test,
    method: &str,
) -> JsResult<Local<'s>> {
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // 3. If IsCallable(callbackfn) is false, throw a TypeError exception.
    let f = callback(cx, args.get(0), method)?;
    if len == 0 {
        return Ok(kind.at_end());
    }
    let f = cx.callback(f, args.get(1));
    // 4. Let k be 0.
    let (mut k, mut reads) = (0, Reads::default());
    // 5. Repeat, while k < len,
    while k < len {
        cx.poll_interrupt()?;
        // a. Let Pk be ! ToString(𝔽(k)).
        // b. Let kPresent be ? HasProperty(O, Pk).
        // c. If kPresent is true, then
        //    i. Let kValue be ? Get(O, Pk).
        if let Some(k_value) = present_index(cx, o, k, &mut reads)? {
            // ii. Let testResult be ToBoolean(? Call(callbackfn, thisArg, « kValue, 𝔽(k), O »)).
            let r = cx.call_back(&f, [k_value, number(k), o.value()])?;
            // iii. every: if testResult is false, return false. some: if true, return true.
            match kind {
                Test::Every if !cx.to_boolean(r) => return Ok(Local::boolean(false)),
                Test::Some if cx.to_boolean(r) => return Ok(Local::boolean(true)),
                _ => {}
            }
        }
        // d. Set k to k + 1.
        k += 1;
    }
    // 6. every: return true; some: return false; forEach: return undefined.
    Ok(kind.at_end())
}

/// The direction of FindViaPredicate (§23.1.3.12.1).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Ascending,
    Descending,
}

/// FindViaPredicate ( O, len, direction, predicate, thisArg ) (§23.1.3.12.1) after
/// `find`'s steps 1-2: (index, value), index -1 if no element matches.
fn find_via_predicate<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    direction: Direction,
    method: &str,
) -> JsResult<(f64, Local<'s>)> {
    // (find) 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // (find) 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // 1. If IsCallable(predicate) is false, throw a TypeError exception.
    let predicate = callback(cx, args.get(0), method)?;
    let predicate = cx.callback(predicate, args.get(1));
    // 2-3. The indices from 0 to len - 1, or from len - 1 to 0.
    let mut seen = DenseRead::default();
    for i in 0..len {
        cx.poll_interrupt()?;
        let k = match direction {
            Direction::Ascending => i,
            Direction::Descending => len - 1 - i,
        };
        // a. Let Pk be ! ToString(𝔽(k)).
        // b. NOTE: If O is a TypedArray, ... (no TypedArrays in v0).
        // c. Let kValue be ? Get(O, Pk).
        let k_value = match cx.dense_read(&mut seen, o, k) {
            Some(v) => v.unwrap_or(Local::undefined()),
            None => cx.get_index(o, k)?,
        };
        // d. Let testResult be ? Call(predicate, thisArg, « kValue, 𝔽(k), O »).
        let r = cx.call_back(&predicate, [k_value, number(k), o.value()])?;
        // e. If ToBoolean(testResult) is true, return the Record { [[Index]]: 𝔽(k),
        //    [[Value]]: kValue }.
        if cx.to_boolean(r) {
            return Ok((k as f64, k_value));
        }
    }
    // 5. Return the Record { [[Index]]: -1𝔽, [[Value]]: undefined }.
    Ok((-1.0, Local::undefined()))
}

/// The target of FlattenIntoArray, and whether it is `plain`: a new %Array% that no JS can reach ([`result_array`]).
#[derive(Clone, Copy)]
struct FlatTarget<'s> {
    a: Local<'s, JsObject>,
    plain: bool,
}

impl<'s> FlatTarget<'s> {
    /// Steps 4.c.vi.1-2 of FlattenIntoArray: `element` at `index`.
    #[inline(always)]
    fn put(self, cx: &mut Cx<'s>, index: u64, element: Local<'s>) -> JsResult<()> {
        if self.plain
            && let Some(a) = self.a.value().as_array()
        {
            return cx.put_element(a, index, element, 0);
        }
        // 1. If targetIndex ≥ 2^53 - 1, throw a TypeError exception.
        if index >= MAX_SAFE_INTEGER {
            return Err(cx.throw_type_error("the flattened array is too long"));
        }
        // 2. Perform ? CreateDataPropertyOrThrow(target, ! ToString(𝔽(targetIndex)), element).
        create_index(cx, self.a, index, element)
    }
}

/// The first steps of FlattenIntoArray(`target`, `source`, `len`, `index`, 0) from the index `k` of `source` on while
/// they run no JS: the next index of `source` and the next one of the target. (With depth 0 no element is opened.)
fn flatten_run<'s>(
    cx: &mut Cx<'s>,
    target: FlatTarget<'s>,
    source: Local<'s, JsObject>,
    len: u64,
    (mut k, mut index): (u64, u64),
) -> JsResult<(u64, u64)> {
    if k == 0 && len > 8 && target.plain {
        // (up to a hole)
        k = cx.dense_copy(target.a, index, source, 0, len, len)?;
        index += k;
    }
    let mut seen = DenseRead::default();
    while k < len {
        cx.poll_interrupt()?;
        let Some(slot) = cx.dense_read(&mut seen, source, k) else {
            break;
        };
        if let Some(element) = slot {
            target.put(cx, index, element)?;
            index += 1;
        }
        k += 1;
    }
    Ok((k, index))
}

/// FlattenIntoArray ( target, source, sourceLen, start, depth [ , mapperFunction [ ,
/// thisArg ] ] ) (§23.1.3.13.1): the next target index. `start`: the index in `source` that comes
/// next (0, or the elements before it are done) and the one in the target. `level` counts the
/// recursion.
#[allow(clippy::too_many_arguments)]
fn flatten_into_array<'s>(
    cx: &mut Cx<'s>,
    target: FlatTarget<'s>,
    source: Local<'s, JsObject>,
    source_len: u64,
    start: (u64, u64),
    depth: f64,
    mapper: Option<(Local<'s>, Local<'s>)>,
    level: u32,
) -> JsResult<u64> {
    // One recursion step: the native stack check (H23 G6), then the level cap.
    cx.check_native_stack()?;
    if level > MAX_FLATTEN_DEPTH {
        return Err(cx.throw_range_error("Maximum call stack size exceeded"));
    }
    // 1. Assert: If mapperFunction is present, ... and depth is 1.
    // 2. Let targetIndex be start.
    // 3. Let sourceIndex be +0𝔽.
    let ((mut source_index, mut target_index), mut reads) = (start, Reads::default());
    if depth <= 0.0 && mapper.is_none() {
        (source_index, target_index) = flatten_run(cx, target, source, source_len, start)?;
    }
    let mapper = mapper.map(|(f, this_arg)| cx.callback(f, this_arg));
    // 4. Repeat, while ℝ(sourceIndex) < sourceLen,
    while source_index < source_len {
        cx.poll_interrupt()?;
        // a. Let P be ! ToString(sourceIndex).
        // b. Let exists be ? HasProperty(source, P).
        // c. If exists is true, then
        //    i. Let element be ? Get(source, P).
        if let Some(mut element) = present_index(cx, source, source_index, &mut reads)? {
            // ii. If mapperFunction is present, then
            if let Some(f) = &mapper {
                // 1. Set element to ? Call(mapperFunction, thisArg, « element, sourceIndex,
                //    source »).
                element = cx.call_back(f, [element, number(source_index), source.value()])?;
            }
            // iii. Let shouldFlatten be false.
            // iv. If depth > 0, then set shouldFlatten to ? IsArray(element).
            let should_flatten = depth > 0.0 && cx.is_array_or_throw(element)?;
            // v. If shouldFlatten is true, then
            if should_flatten {
                let element = element.as_object().expect("an array is an object");
                // 1. If depth = +∞, let newDepth be +∞.
                // 2. Else, let newDepth be depth - 1.
                let new_depth = if depth == f64::INFINITY {
                    depth
                } else {
                    depth - 1.0
                };
                // 3. Let elementLen be ? LengthOfArrayLike(element).
                let element_len = length_of_array_like(cx, element)?;
                // 4. Set targetIndex to ? FlattenIntoArray(target, element, elementLen,
                //    targetIndex, newDepth).
                target_index = flatten_into_array(
                    cx,
                    target,
                    element,
                    element_len,
                    (0, target_index),
                    new_depth,
                    None,
                    level + 1,
                )?;
            } else {
                // vi. Else, 1-2.
                target.put(cx, target_index, element)?;
                // 3. Set targetIndex to targetIndex + 1.
                target_index += 1;
            }
        }
        // d. Set sourceIndex to sourceIndex + 1𝔽.
        source_index += 1;
    }
    // 5. Return targetIndex.
    Ok(target_index)
}

/// Which elements SortIndexedProperties reads (§23.1.3.30.1 `holes`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Holes {
    SkipHoles,
    ReadThroughHoles,
}

/// SortIndexedProperties ( obj, len, SortCompare, holes ) (§23.1.3.30.1), steps 1-3: the
/// values of `obj` from index 0 to `len - 1` appended to `items` (holes skipped or read).
fn collect_items<'s>(
    cx: &mut Cx<'s>,
    obj: Local<'s, JsObject>,
    len: u64,
    holes: Holes,
    items: &ScratchList<'s>,
) -> JsResult<()> {
    // 1. Let items be a new empty List.
    // 2. Let k be 0.
    // 3. Repeat, while k < len,
    for k in 0..len {
        cx.poll_interrupt()?;
        // An element of a dense Array: steps a-d with no key and no walk.
        if let Some(slot) = cx.dense_slot(obj, k) {
            let undefined = holes == Holes::ReadThroughHoles;
            if let Some(k_value) = slot.or(undefined.then(Local::undefined)) {
                items.push(k_value);
            }
            continue;
        }
        // a. Let Pk be ! ToString(𝔽(k)).
        // b. If holes is skip-holes, then let kRead be ? HasProperty(obj, Pk).
        // c. Else, let kRead be true.
        let k_read = holes == Holes::ReadThroughHoles || cx.has_index(obj, k)?;
        // d. If kRead is true, then
        if k_read {
            // i. Let kValue be ? Get(obj, Pk).
            let k_value = cx.get_index(obj, k)?;
            // ii. Append kValue to items.
            items.push(k_value);
        }
        // e. Set k to k + 1.
    }
    Ok(())
}

/// Lists shorter than this are sorted by insertion ([`insertion_sort`]).
const SHORT: usize = 64;

/// The order of a sorted list ([`sorted_order`]): the indices of its values.
enum Order {
    Short([u8; SHORT], usize),
    Long(Vec<usize>),
}

impl Order {
    /// The order 0, 1, ... of `n` values, without those of which `keep` is false.
    fn of(n: usize, keep: impl Fn(usize) -> bool) -> Order {
        if n >= SHORT {
            // Room for all n (PREALLOC K17).
            let mut order = Vec::with_capacity(n);
            order.extend((0..n).filter(|&i| keep(i)));
            return Order::Long(order);
        }
        let (mut order, mut len) = ([0; SHORT], 0);
        for i in (0..n).filter(|&i| keep(i)) {
            order[len] = i as u8;
            len += 1;
        }
        Order::Short(order, len)
    }

    fn len(&self) -> usize {
        match self {
            Order::Short(_, len) => *len,
            Order::Long(order) => order.len(),
        }
    }

    fn get(&self, j: usize) -> usize {
        match self {
            Order::Short(order, len) => usize::from(order[..*len][j]),
            Order::Long(order) => order[j],
        }
    }

    fn push(&mut self, i: usize) {
        match self {
            Order::Short(order, len) => {
                order[*len] = i as u8;
                *len += 1;
            }
            Order::Long(order) => order.push(i),
        }
    }

    /// Sorts the indices. `before(cx, a, b)`: SortCompare(a, b) is below 0. An `Err` from it ends
    /// the sort.
    fn sort<'s>(
        &mut self,
        cx: &mut Cx<'s>,
        mut before: impl FnMut(&mut Cx<'s>, usize, usize) -> JsResult<bool>,
    ) -> JsResult<()> {
        match self {
            Order::Short(order, len) => insertion_sort(cx, &mut order[..*len], before),
            // (a merge asks whether the left one comes after the right one)
            Order::Long(order) => merge_sort(cx, order, &mut |cx, a, b| before(cx, b, a)),
        }
    }
}

/// SortIndexedProperties step 4 with SortCompare (§23.1.3.30.2) as the comparator: the order
/// of `items` as a list of indices into it. A stable sort ([`Order::sort`]); undefined
/// values go last. Without `comparefn`, SortCompare converts x and then y with ToString at
/// every comparison (§23.1.3.30.2 steps 5-6), so an object's `toString` runs once per
/// comparison it takes part in and a throw ends the sort; only the sequence of SortCompare
/// calls is implementation-defined (§23.1.3.30.1 step 4). When every value is a primitive,
/// ToString runs no user code and its result never changes, so each one is converted once,
/// before the first comparison.
fn sorted_order<'s>(
    cx: &mut Cx<'s>,
    items: &ScratchList<'s>,
    comparefn: Local<'s>,
) -> JsResult<Order> {
    let n = items.len();
    // SortCompare steps 1-3: undefined values come after every other value, and compare
    // equal among themselves (stable: they keep their order).
    let mut order = Order::of(n, |i| !items.get(i).is_undefined());
    let defined = order.len();
    if defined < 2 {
        // No comparison.
    } else if !comparefn.is_undefined() {
        let comparefn = cx.callback(comparefn, Local::undefined());
        order.sort(cx, |cx, a, b| {
            // SortCompare step 4: If comparefn is not undefined, then
            //   a. Let v be ? ToNumber(? Call(comparefn, undefined, « x, y »)).
            //   b. If v is NaN, return +0𝔽.
            //   c. Return v.
            let r = cx.call_back(&comparefn, [items.get(a), items.get(b)])?;
            Ok(match r.as_int32() {
                Some(v) => v < 0,
                None => cx.to_number(r)? < 0.0,
            })
        })?;
    } else if (0..n).any(|i| items.get(i).as_object().is_some()) {
        // SortCompare steps 5-7 at each comparison: ToString(x), then ToString(y), then
        // IsLessThan on the code units. An object's ToString runs user code (counted and
        // ordered as the spec says), and an Err from it ends the sort.
        order.sort(cx, |cx, a, b| {
            let x = cx.to_string(items.get(a))?;
            let y = cx.to_string(items.get(b))?;
            Ok(compare_strings(cx, x, y)? == Ordering::Less)
        })?;
    } else {
        // Only primitives: ToString of each value once (no user code runs, and a Symbol
        // throws the same TypeError before any comparison as at its first one), then
        // IsLessThan on the code units at each comparison. The strings are rooted in a
        // second list (pushed after `items`, dropped before it: LIFO).
        let strings = cx.scratch_list();
        let mut keys = Vec::with_capacity(n);
        for i in 0..n {
            cx.poll_interrupt()?;
            let v = items.get(i);
            // (an undefined value takes no part: any string stands in its place)
            let s = cx.to_string(v)?;
            let s = cx.flatten(s)?;
            strings.push(s);
            keys.push(cx.string_order_key(s));
        }
        order.sort(cx, |cx, a, b| {
            // (most texts differ in their first units)
            if keys[a] != keys[b] {
                return Ok(keys[a] < keys[b]);
            }
            let (x, y) = (strings.get(a), strings.get(b));
            let x: Local<'s, JsString> = x.downcast().expect("a string");
            let y: Local<'s, JsString> = y.downcast().expect("a string");
            Ok(cx.string_order(x, y) == Ordering::Less)
        })?;
    }
    if defined < n {
        for i in (0..n).filter(|&i| items.get(i).is_undefined()) {
            order.push(i);
        }
    }
    Ok(order)
}

/// IsLessThan on two strings (§7.2.13 step 3): the order of their code units.
fn compare_strings<'s>(
    cx: &mut Cx<'s>,
    x: Local<'s, JsString>,
    y: Local<'s, JsString>,
) -> JsResult<Ordering> {
    let x = cx.flatten(x)?;
    let y = cx.flatten(y)?;
    Ok(cx.string_order(x, y))
}

/// A stable sort of a short `order`: the first run that goes up (or strictly down: then it is
/// turned round), then a binary insertion of each later one. It needs few comparisons for the
/// short lists that programs sort, and V8 makes the same comparisons in the same order.
#[inline(always)]
fn insertion_sort<'s>(
    cx: &mut Cx<'s>,
    order: &mut [u8],
    mut before: impl FnMut(&mut Cx<'s>, usize, usize) -> JsResult<bool>,
) -> JsResult<()> {
    let n = order.len();
    if n < 2 {
        return Ok(());
    }
    let mut before = |cx: &mut Cx<'s>, a: u8, b: u8| {
        // A host comparator never polls: one budget unit per comparison.
        cx.poll_interrupt()?;
        before(cx, usize::from(a), usize::from(b))
    };
    let down = before(cx, order[1], order[0])?;
    let mut run = 2;
    while run < n && before(cx, order[run], order[run - 1])? == down {
        run += 1;
    }
    if down {
        order[..run].reverse();
    }
    for i in run..n {
        let one = order[i];
        let (mut lo, mut hi) = (0, i);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if before(cx, one, order[mid])? {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        order.copy_within(lo..i, lo + 1);
        order[lo] = one;
    }
    Ok(())
}

/// A stable bottom-up merge sort of `order`: a list that is sorted takes one comparison per value, and two
/// parts of 8 or more that are in order take one. `after(cx, a, b)` is true when `a` must come
/// after `b` (SortCompare(a, b) > 0); an `Err` from it ends the sort. Only indices are moved:
/// the values stay in their `ScratchList` (rule R2).
fn merge_sort<'s>(
    cx: &mut Cx<'s>,
    order: &mut Vec<usize>,
    after: &mut dyn FnMut(&mut Cx<'s>, usize, usize) -> JsResult<bool>,
) -> JsResult<()> {
    let n = order.len();
    // The first run: up, or strictly down (then it is turned round), as in `insertion_sort`.
    let (mut run, mut down) = (1, false);
    while run < n {
        cx.poll_interrupt()?;
        let falls = after(cx, order[run - 1], order[run])?;
        if run == 1 {
            down = falls;
        }
        if falls != down {
            break;
        }
        run += 1;
    }
    if down {
        order[..run].reverse();
    }
    if run == n {
        return Ok(());
    }
    let mut buf = vec![0usize; n];
    let mut width = 1;
    while width < n {
        let mut lo = 0;
        while lo < n {
            let mid = (lo + width).min(n);
            let hi = (lo + 2 * width).min(n);
            let (mut l, mut r, mut out) = (lo, mid, lo);
            // (sorted up to `run`: no comparison; else one tells if the parts are in order)
            if mid == hi
                || hi <= run
                || (width >= 8 && {
                    cx.poll_interrupt()?;
                    !after(cx, order[mid - 1], order[mid])?
                })
            {
                buf[lo..hi].copy_from_slice(&order[lo..hi]);
                lo = hi;
                continue;
            }
            while l < mid && r < hi {
                // A host comparator never polls: one budget unit per comparison.
                cx.poll_interrupt()?;
                if after(cx, order[l], order[r])? {
                    buf[out] = order[r];
                    r += 1;
                } else {
                    buf[out] = order[l];
                    l += 1;
                }
                out += 1;
            }
            buf[out..out + (mid - l)].copy_from_slice(&order[l..mid]);
            out += mid - l;
            buf[out..out + (hi - r)].copy_from_slice(&order[r..hi]);
            lo = hi;
        }
        core::mem::swap(order, &mut buf);
        width *= 2;
    }
    Ok(())
}

/// The `comparefn` check of `sort` and `toSorted` (§23.1.3.30 step 1, §23.1.3.34 step 1):
/// undefined or callable, else a TypeError.
fn compare_fn<'s>(cx: &mut Cx<'s>, comparefn: Local<'s>, _method: &str) -> JsResult<Local<'s>> {
    if comparefn.is_undefined() || cx.is_callable(comparefn) {
        return Ok(comparefn);
    }
    Err(crate::messages::bad_comparator(cx, comparefn))
}

// ---- builtins: statics -------------------------------------------------------------------------

/// Template 1. Array.isArray ( arg ) (§23.1.2.2).
fn is_array<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Return ? IsArray(arg) (a revoked proxy throws).
    Ok(Local::boolean(cx.is_array_or_throw(args.get(0))?))
}

/// Array.from ( items [ , mapper [ , thisArg ] ] ) (§23.1.2.1).
fn from<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let (items, mapper, this_arg) = (args.get(0), args.get(1), args.get(2));
    // 1. Let C be the this value.
    let c = this;
    // 2. If mapper is undefined, let mapping be false.
    // 3. Else, if IsCallable(mapper) is false, throw a TypeError exception; mapping is true.
    let mapping = !mapper.is_undefined();
    if mapping && !cx.is_callable(mapper) {
        return Err(cx.throw_not_callable(mapper));
    }
    // WALK: %Array% as C, and items that iterate with the realm's own functions
    // (`Cx::walk`): steps 4-5 make no iterator object and no result objects.
    if c.is_undefined() || cx.is_intrinsic(c, IntrinsicId::Array) {
        if !mapping
            && let Some(o) = items.as_object()
            && cx.iterates_as_made(items)
            && let Some(a) = cx.dense_list(o)?
        {
            return Ok(a.value());
        }
        if let Some(walk) = cx.walk(items, &crate::collections::WALK) {
            return from_walk(cx, walk, mapping.then_some((mapper, this_arg)));
        }
    }
    // 4. Let usingIterator be ? GetMethod(items, %Symbol.iterator%).
    let iterator_symbol = well_known(cx, WellKnownSymbol::ITERATOR)?;
    if items.is_undefined_or_null() {
        // GetMethod -> GetV -> ToObject throws for undefined and null.
        return Err(cx.throw_not_iterable(items));
    }
    let using_iterator = cx.get_v(items, iterator_symbol)?;
    let using_iterator = if using_iterator.is_undefined_or_null() {
        None
    } else if cx.is_callable(using_iterator) {
        Some(using_iterator)
    } else {
        return Err(cx.throw_not_callable(using_iterator));
    };
    // 5. If usingIterator is not undefined, then
    if let Some(method) = using_iterator {
        // a. If IsConstructor(C) is true, let A be ? Construct(C).
        // b. Else, let A be ! ArrayCreate(0).
        let a = if cx.is_intrinsic(c, IntrinsicId::Array) || !cx.is_constructor(c) {
            array_create(cx, 0)?
        } else {
            cx.construct(c, &[], c)?
        };
        // c. Let iteratorRecord be ? GetIteratorFromMethod(items, usingIterator).
        let mut iterator_record = cx.get_iterator_from_method(items, method)?;
        // d. Let k be 0.
        let mut k: u64 = 0;
        // e. Repeat,
        loop {
            // i. If k ≥ 2^53 - 1, then let error be ThrowCompletion(a TypeError); return
            //    ? IteratorClose(iteratorRecord, error).
            if k >= MAX_SAFE_INTEGER {
                let error = Err(cx.throw_type_error("Array.from: too many items"));
                return cx.iterator_close(&iterator_record, error);
            }
            // ii. Let Pk be ! ToString(𝔽(k)).
            // iii. Let next be ? IteratorStepValue(iteratorRecord).
            // iv. If next is done, then
            let Some(next) = cx.iterator_step_value(&mut iterator_record)? else {
                // 1. Perform ? Set(A, "length", 𝔽(k), true).
                set_length(cx, a, k)?;
                // 2. Return A.
                return Ok(a.value());
            };
            // v. If mapping is true, then
            //    1. Let mappedValue be Completion(Call(mapper, thisArg, « next, 𝔽(k) »)).
            //    2. IfAbruptCloseIterator(mappedValue, iteratorRecord).
            // vi. Else, let mappedValue be next.
            let mapped_value = if mapping {
                match cx.call(mapper, this_arg, &[next, number(k)]) {
                    Ok(v) => v,
                    Err(e) => return cx.iterator_close(&iterator_record, Err(e)),
                }
            } else {
                next
            };
            // vii. Let defineStatus be Completion(CreateDataPropertyOrThrow(A, Pk,
            //      mappedValue)).
            // viii. IfAbruptCloseIterator(defineStatus, iteratorRecord).
            if let Err(e) = create_index(cx, a, k, mapped_value) {
                return cx.iterator_close(&iterator_record, Err(e));
            }
            // ix. Set k to k + 1.
            k += 1;
        }
    }
    // 6. NOTE: items is not an Iterable, so assume it is an array-like object.
    // 7. Let arrayLike be ! ToObject(items).
    let array_like = cx.to_object(items)?;
    // 8. Let len be ? LengthOfArrayLike(arrayLike).
    let len = length_of_array_like(cx, array_like)?;
    // 9. If IsConstructor(C) is true, let A be ? Construct(C, « 𝔽(len) »).
    // 10. Else, let A be ? ArrayCreate(len).
    // When C is the current realm's %Array% (or not a constructor), A is unreachable until
    // Array.from returns: check the array-length bound upfront (matching ArrayCreate / Array(len))
    // and build a packed Array sequentially instead of creating a permanently HOLEY store via
    // cx.construct. Seed capacity at `len.min(4)` so a throwing early getter/mapper never
    // pre-allocates the full `len` buffer.
    if cx.is_intrinsic(c, IntrinsicId::Array) || !cx.is_constructor(c) {
        if len > MAX_ARRAY_LENGTH {
            return Err(cx.throw_range_error("Invalid array length"));
        }
        if len == 0 {
            return Ok(cx.new_array().value());
        }
        let a = cx.new_array_of_length(0);
        let room = len.min(4);
        let f = mapping.then(|| cx.callback(mapper, this_arg));
        for k in 0..len {
            cx.poll_interrupt()?;
            let k_value = cx.get_index(array_like, k)?;
            let mapped_value = match &f {
                Some(f) => cx.call_back(f, [k_value, number(k)])?,
                None => k_value,
            };
            cx.put_element(a, k, mapped_value, room)?;
        }
        return Ok(a.value());
    }
    let a = cx.construct(c, &[number(len)], c)?;
    // 11. Let k be 0.
    // 12. Repeat, while k < len,
    for k in 0..len {
        cx.poll_interrupt()?;
        // a. Let Pk be ! ToString(𝔽(k)).
        // b. Let kValue be ? Get(arrayLike, Pk).
        let k_value = cx.get_index(array_like, k)?;
        // c. If mapping is true, let mappedValue be ? Call(mapper, thisArg, « kValue, 𝔽(k) »).
        // d. Else, let mappedValue be kValue.
        let mapped_value = if mapping {
            cx.call(mapper, this_arg, &[k_value, number(k)])?
        } else {
            k_value
        };
        // e. Perform ? CreateDataPropertyOrThrow(A, Pk, mappedValue).
        create_index(cx, a, k, mapped_value)?;
        // f. Set k to k + 1.
    }
    // 13. Perform ? Set(A, "length", 𝔽(len), true).
    set_length(cx, a, len)?;
    // 14. Return A.
    Ok(a.value())
}

/// Steps 5.c-5.e of Array.from for the walk over `items`, with %Array% as C: A is a new Array
/// that no JS can reach before the end.
fn from_walk<'s>(
    cx: &mut Cx<'s>,
    mut walk: Walk<'s>,
    mapper: Option<(Local<'s>, Local<'s>)>,
) -> JsResult<Local<'s>> {
    let Some((mapper, this_arg)) = mapper else {
        return cx.walk_to_array(walk).map(|a| a.value());
    };
    let mapper = cx.callback(mapper, this_arg);
    let a = cx.new_array_of_length(0);
    let room = cx.walk_guess(&walk);
    let mut k = 0;
    // iii. Let next be ? IteratorStepValue(iteratorRecord).
    while let Some(next) = cx.walk_next(&mut walk)? {
        // v.1. Let mappedValue be Completion(Call(mapper, thisArg, « next, 𝔽(k) »)).
        // v.2. IfAbruptCloseIterator(mappedValue, iteratorRecord).
        let mapped_value = match cx.call_back(&mapper, [next, number(k)]) {
            Ok(v) => v,
            Err(e) => return cx.walk_close(walk, e),
        };
        // vii-viii. CreateDataPropertyOrThrow(A, Pk, mappedValue).
        if let Err(e) = cx.put_element(a, k, mapped_value, room) {
            return cx.walk_close(walk, e);
        }
        k += 1;
    }
    // iv. Set(A, "length", 𝔽(k), true) (A has it); return A.
    Ok(a.value())
}

/// Array.of ( ...items ) (§23.1.2.3).
fn of<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let len be the number of elements in items.
    let len = args.len() as u64;
    // 2. Let lenNumber be 𝔽(len).
    // 3. Let C be the this value.
    let c = this;
    // 4-9. Fast packed path when C is %Array% (or not a constructor): avoids cx.construct
    // (which makes a HOLEY store) and per-element CreateDataPropertyOrThrow.
    if cx.is_intrinsic(c, IntrinsicId::Array) || !cx.is_constructor(c) {
        let n = args.len();
        if n == 0 {
            return Ok(cx.new_array().value());
        }
        if n <= 32 {
            let mut buf = [Local::undefined(); 32];
            for (slot, item) in buf.iter_mut().zip(args.iter()) {
                *slot = item;
            }
            return Ok(cx.create_array_from_list(&buf[..n])?.value());
        }
        let a = cx.new_array_of_length(0);
        for (k, item) in args.iter().enumerate() {
            cx.put_element(a, k as u64, item, len)?;
        }
        return Ok(a.value());
    }
    // 4. If IsConstructor(C) is true, let A be ? Construct(C, « lenNumber »).
    let a = cx.construct(c, &[number(len)], c)?;
    // 6. Let k be 0.
    // 7. Repeat, while k < len,
    for (k, item) in args.iter().enumerate() {
        // a. Let kValue be items[k].
        // b. Let Pk be ! ToString(𝔽(k)).
        // c. Perform ? CreateDataPropertyOrThrow(A, Pk, kValue).
        create_index(cx, a, k as u64, item)?;
        // d. Set k to k + 1.
    }
    // 8. Perform ? Set(A, "length", lenNumber, true).
    set_length(cx, a, len)?;
    // 9. Return A.
    Ok(a.value())
}

/// Template 5. get Array [ %Symbol.species% ] (§23.1.2.5).
fn species<'s>(
    _cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Return the this value.
    Ok(this)
}

/// Object.fromEntries ( iterable ) (§20.1.2.7), with AddEntriesFromIterable (§24.1.1.2) and
/// CreateDataPropertyOnObject as the adder (TEMPLATES.md Template 7).
fn object_from_entries<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let iterable = args.get(0);
    // 1. Perform ? RequireObjectCoercible(iterable).
    if iterable.is_undefined_or_null() {
        return Err(cx.throw_type_error("undefined is not iterable"));
    }
    // 2. Let obj be OrdinaryObjectCreate(%Object.prototype%).
    let obj = cx.new_object();
    // 3-5. Return ? AddEntriesFromIterable(obj, iterable, adder).
    //   1. Let iteratorRecord be ? GetIterator(iterable, sync).
    let mut values = Values::of(cx, iterable)?;
    if values.are_entries(cx) {
        // (the entries of a Map: steps c-g of a pair that only this loop would see)
        while let Some((k, v)) = values.next_entry(cx)? {
            if let Err(throw) = add_property(cx, obj, k, v) {
                return values.close(cx, throw);
            }
        }
        return Ok(obj.value());
    }
    //   2. Repeat,
    //      a. Let next be ? IteratorStepValue(iteratorRecord).
    //      b. If next is done, return target.
    while let Some(next) = values.next(cx)? {
        //  c-i. Each abrupt completion: return ? IteratorClose(iteratorRecord, completion).
        if let Err(throw) = add_entry(cx, obj, next) {
            return values.close(cx, throw);
        }
    }
    Ok(obj.value())
}

/// AddEntriesFromIterable steps 2.c-2.i for one value of the iterator.
fn add_entry<'s>(cx: &mut Cx<'s>, obj: Local<'s, JsObject>, next: Local<'s>) -> JsResult<()> {
    // c. If next is not an Object, then let error be ThrowCompletion(a TypeError).
    let Some(next) = next.as_object() else {
        return Err(crate::messages::not_an_entry(cx, next));
    };
    // d. Let k be Completion(Get(next, "0")).
    let k = match cx.dense_element(next, 0) {
        Some(k) => k,
        None => cx.get_index(next, 0)?,
    };
    // f. Let v be Completion(Get(next, "1")).
    let v = match cx.dense_element(next, 1) {
        Some(v) => v,
        None => cx.get_index(next, 1)?,
    };
    add_property(cx, obj, k, v)
}

/// h. Let status be Completion(Call(adder, target, « k, v »)): CreateDataPropertyOnObject is
/// ToPropertyKey, then ! CreateDataPropertyOrThrow.
fn add_property<'s>(
    cx: &mut Cx<'s>,
    obj: Local<'s, JsObject>,
    k: Local<'s>,
    v: Local<'s>,
) -> JsResult<()> {
    let key = cx.to_property_key(k)?;
    cx.put_own(obj, key, v)
}

/// Object.groupBy ( items, callback ) (§20.1.2.12), with GroupBy (§7.3.35, property keys)
/// and AddValueToKeyedGroup (§7.3.34). The groups are the result object itself: each key
/// gets its array when its first value comes, so the keys are created in the order of the
/// groups list. Neither the object nor the arrays are visible to `callback`.
fn object_group_by<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let (items, callback) = (args.get(0), args.get(1));
    // GroupBy 1. Perform ? RequireObjectCoercible(items).
    if items.is_undefined_or_null() {
        return Err(cx.throw_type_error("Object.groupBy called on null or undefined"));
    }
    // GroupBy 2. If IsCallable(callback) is false, throw a TypeError exception.
    if !cx.is_callable(callback) {
        return Err(crate::messages::not_callable(cx, callback));
    }
    // 2. Let obj be OrdinaryObjectCreate(null). (Made first: it holds the groups.)
    let obj = cx.new_object_with_proto(Local::null());
    // GroupBy 3. Let groups be a new empty List.
    // GroupBy 4. Let iteratorRecord be ? GetIterator(items, sync).
    let mut values = Values::of(cx, items)?;
    let callback = cx.callback(callback, Local::undefined());
    // GroupBy 5. Let k be 0.
    let mut k: u64 = 0;
    // GroupBy 6. Repeat,
    loop {
        // a. If k ≥ 2^53 - 1, then let error be ThrowCompletion(a TypeError); return
        //    ? IteratorClose(iteratorRecord, error).
        if k >= MAX_SAFE_INTEGER {
            let error = cx.throw_type_error("Object.groupBy: too many items");
            return values.close(cx, error);
        }
        // b. Let next be ? IteratorStepValue(iteratorRecord).
        // c. If next is done, then return groups.
        let Some(value) = values.next(cx)? else {
            break;
        };
        // d. Let value be next.
        // e. Let key be Completion(Call(callback, undefined, « value, 𝔽(k) »)).
        // f. IfAbruptCloseIterator(key, iteratorRecord).
        // g. If keyCoercion is property, then
        //    i. Set key to Completion(ToPropertyKey(key)).
        //    ii. IfAbruptCloseIterator(key, iteratorRecord).
        // i. Perform AddValueToKeyedGroup(groups, key, value).
        if let Err(throw) = group_value(cx, obj, &callback, value, k) {
            return values.close(cx, throw);
        }
        // j. Set k to k + 1.
        k += 1;
    }
    // 3. For each Record { [[Key]], [[Elements]] } g of groups: elements =
    //    CreateArrayFromList(g.[[Elements]]); ! CreateDataPropertyOrThrow(obj, g.[[Key]],
    //    elements). (Done as the groups grew.)
    // 4. Return obj.
    Ok(obj.value())
}

/// GroupBy steps 6.e-6.i for one value: the key, then AddValueToKeyedGroup on the result
/// object `obj`.
fn group_value<'s>(
    cx: &mut Cx<'s>,
    obj: Local<'s, JsObject>,
    callback: &Callback<'s>,
    value: Local<'s>,
    k: u64,
) -> JsResult<()> {
    let key = cx.call_back(callback, [value, number(k)])?;
    let key = cx.to_property_key(key)?;
    // AddValueToKeyedGroup 1. For each Record g of groups: if SameValue(g.[[Key]], key),
    //    append value to g.[[Elements]] and return.
    //    (`obj` has no prototype and only data properties, and no JS has seen it or its groups.)
    if let Some(group) = cx.get(obj, key)?.as_array() {
        let len = cx.array_length(group).unwrap_or(0);
        return cx.put_element(group, len, value, 0);
    }
    // 2. Let group be the Record { [[Key]]: key, [[Elements]]: « value » }.
    // 3. Append group to groups.
    let group = cx.create_array_from_list(&[value])?;
    cx.put_own(obj, key, group.value())
}

// ---- builtins: Array.prototype -----------------------------------------------------------------

/// Array.prototype.at ( index ) (§23.1.3.1).
fn at<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)? as f64;
    // 3. Let relativeIndex be ? ToIntegerOrInfinity(index).
    let relative_index = cx.to_integer_or_infinity(args.get(0))?;
    // 4. If relativeIndex ≥ 0, then let k be relativeIndex.
    // 5. Else, let k be len + relativeIndex.
    let k = if relative_index >= 0.0 {
        relative_index
    } else {
        len + relative_index
    };
    // 6. If k < 0 or k ≥ len, return undefined.
    if k < 0.0 || k >= len {
        return Ok(Local::undefined());
    }
    // 7. Return ? Get(O, ! ToString(𝔽(k))).
    cx.get_index(o, k as u64)
}

/// Array.prototype.concat ( ...items ) (§23.1.3.2).
fn concat<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // ARRAY-DENSE-COPY: steps 2-7 in one pass, when no step runs JS.
    if let Some(a) = cx.dense_concat(o, args, MODULE.id(def::SPECIES))? {
        return Ok(a.value());
    }
    // 2. Let A be ? ArraySpeciesCreate(O, 0).
    let a = array_species_create(cx, o, 0)?;
    // 3. Let n be 0.
    let mut n: u64 = 0;
    // `room`: a guess of what the items after E add (one that does not spread adds 1 element).
    let mut room: u64 = (0..args.len())
        .map(|j| cx.dense_count(args.get(j)).max(1))
        .sum();
    // 4. Prepend O to items.
    // 5. For each element E of items, do
    for i in 0..=args.len() {
        let e = if i == 0 { o.value() } else { args.get(i - 1) };
        if i > 0 {
            room = room.saturating_sub(cx.dense_count(e).max(1));
        }
        // a. Let spreadable be ? IsConcatSpreadable(E).
        // b. If spreadable is true, then
        if let Some(e) = is_concat_spreadable(cx, e)? {
            // i. Let len be ? LengthOfArrayLike(E).
            let len = length_of_array_like(cx, e)?;
            // ii. If n + len > 2^53 - 1, throw a TypeError exception.
            if n + len > MAX_SAFE_INTEGER {
                return Err(cx.throw_type_error("Array.prototype.concat: the result is too long"));
            }
            // iii. Let k be 0.
            let mut k = 0;
            // iv. Repeat, while k < len,
            let mut block = true;
            while k < len {
                // ARRAY-DENSE-COPY: at the start and after a hole, the elements up to the next
                // hole go over in one block.
                if block {
                    let done = cx.dense_copy(a, n, e, k, len - k, room)?;
                    (k, n) = (k + done, n + done);
                    if k >= len {
                        break;
                    }
                }
                cx.poll_interrupt()?;
                // 1. Let Pk be ! ToString(𝔽(k)).
                // 2. Let exists be ? HasProperty(E, Pk).
                let exists = cx.has_index(e, k)?;
                // 3. If exists is true, then
                if exists {
                    // a. Let subElement be ? Get(E, Pk).
                    let sub_element = cx.get_index(e, k)?;
                    // b. Perform ? CreateDataPropertyOrThrow(A, ! ToString(𝔽(n)), subElement).
                    create_index(cx, a, n, sub_element)?;
                }
                block = !exists;
                // 4. Set n to n + 1.
                n += 1;
                // 5. Set k to k + 1.
                k += 1;
            }
        } else {
            // c. Else,
            // i. NOTE: E is added as a single item rather than spread.
            // ii. If n ≥ 2^53 - 1, throw a TypeError exception.
            if n >= MAX_SAFE_INTEGER {
                return Err(cx.throw_type_error("Array.prototype.concat: the result is too long"));
            }
            // iii. Perform ? CreateDataPropertyOrThrow(A, ! ToString(𝔽(n)), E).
            create_index(cx, a, n, e)?;
            // iv. Set n to n + 1.
            n += 1;
        }
    }
    // 6. Perform ? Set(A, "length", 𝔽(n), true).
    set_length(cx, a, n)?;
    // 7. Return A.
    Ok(a.value())
}

/// IsConcatSpreadable ( O ) (§23.1.3.2.1): `Some(O)` when it is true.
fn is_concat_spreadable<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    // 1. If O is not an Object, return false.
    let Some(obj) = o.as_object() else {
        return Ok(None);
    };
    // A plain Array with no such property on its chain: undefined, then IsArray is true.
    if cx.is_plain_spreadable(obj) {
        return Ok(Some(obj));
    }
    // 2. Let spreadable be ? Get(O, %Symbol.isConcatSpreadable%).
    let symbol = well_known(cx, WellKnownSymbol::IS_CONCAT_SPREADABLE)?;
    let spreadable = cx.get(obj, symbol)?;
    // 3. If spreadable is not undefined, return ToBoolean(spreadable).
    // 4. Return ? IsArray(O).
    let yes = if spreadable.is_undefined() {
        cx.is_array_or_throw(obj)?
    } else {
        cx.to_boolean(spreadable)
    };
    Ok(yes.then_some(obj))
}

/// Array.prototype.copyWithin ( target, start [ , end ] ) (§23.1.3.4).
fn copy_within<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // 3-5. Let relativeTarget be ? ToIntegerOrInfinity(target); to from it.
    let to = relative_index(cx, args.get(0), len, 0)?;
    // 6-8. Let relativeStart be ? ToIntegerOrInfinity(start); from from it.
    let from = relative_index(cx, args.get(1), len, 0)?;
    // 9-11. If end is undefined, let relativeEnd be len; final from it.
    let final_ = relative_index(cx, args.get(2), len, len)?;
    // 12. Let count be min(final - from, len - to).
    let count = final_.saturating_sub(from).min(len - to);
    // 13. If from < to and to < from + count, then
    let (mut from, mut to, backward) = if from < to && to < from + count {
        // a. Let direction be -1.
        // b. Set from to from + count - 1.
        // c. Set to to to + count - 1.
        (from + count - 1, to + count - 1, true)
    } else {
        // 14. Else, let direction be 1.
        (from, to, false)
    };
    // 15. Repeat, while count > 0,
    let mut count = count;
    while count > 0 {
        cx.poll_interrupt()?;
        // a. Let fromKey be ! ToString(𝔽(from)).
        // b. Let toKey be ! ToString(𝔽(to)).
        // c. Let fromPresent be ? HasProperty(O, fromKey).
        // d. If fromPresent is true, then
        if cx.has_index(o, from)? {
            // i. Let fromValue be ? Get(O, fromKey).
            let from_value = cx.get_index(o, from)?;
            // ii. Perform ? Set(O, toKey, fromValue, true).
            cx.set_index(o, to, from_value, true)?;
        } else {
            // e. Else,
            // i. Assert: fromPresent is false.
            // ii. Perform ? DeletePropertyOrThrow(O, toKey).
            cx.delete_index(o, to, true)?;
        }
        // f. Set from to from + direction.
        // g. Set to to to + direction.
        // h. Set count to count - 1.
        count -= 1;
        if count > 0 {
            if backward {
                from -= 1;
                to -= 1;
            } else {
                from += 1;
                to += 1;
            }
        }
    }
    // 16. Return O.
    Ok(o.value())
}

/// Array.prototype.every ( callbackfn [ , thisArg ] ) (§23.1.3.6).
fn every<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    each(cx, this, args, Test::Every, "every")
}

/// Array.prototype.fill ( value [ , start [ , end ] ] ) (§23.1.3.7).
fn fill<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let value = args.get(0);
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // 3-5. Let relativeStart be ? ToIntegerOrInfinity(start); k from it.
    let k = relative_index(cx, args.get(1), len, 0)?;
    // 6-8. If end is undefined, let relativeEnd be len; final from it.
    let final_ = relative_index(cx, args.get(2), len, len)?;
    // 9. Repeat, while k < final,
    // (`dense_fill`: a prefix that no JS can see)
    for k in k + cx.dense_fill(o, k, final_, value)?..final_ {
        cx.poll_interrupt()?;
        // a. Let Pk be ! ToString(𝔽(k)).
        // b. Perform ? Set(O, Pk, value, true).
        cx.set_index(o, k, value, true)?;
        // c. Set k to k + 1.
    }
    // 10. Return O.
    Ok(o.value())
}

/// Array.prototype.filter ( callbackfn [ , thisArg ] ) (§23.1.3.8).
fn filter<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // 3. If IsCallable(callbackfn) is false, throw a TypeError exception.
    let f = callback(cx, args.get(0), "filter")?;
    let f = cx.callback(f, args.get(1));
    // 5. Let k be 0.
    // 6. Let to be 0.
    let (mut to, mut reads) = (0, Reads::default());
    // 4. Let A be ? ArraySpeciesCreate(O, 0).
    if species_is_plain(cx, o, 0) {
        // A is made at the end.
        let mut a = cx.late_array(len.min(4));
        for k in 0..len {
            cx.poll_interrupt()?;
            if let Some(k_value) = present_index(cx, o, k, &mut reads)? {
                let r = cx.call_back(&f, [k_value, number(k), o.value()])?;
                if cx.to_boolean(r) {
                    cx.put_late(&mut a, to, k_value)?;
                    to += 1;
                }
            }
        }
        return Ok(cx.end_late_array(a, to).value());
    }
    let a = array_species_create(cx, o, 0)?;
    // 7. Repeat, while k < len,
    for k in 0..len {
        cx.poll_interrupt()?;
        // a. Let Pk be ! ToString(𝔽(k)).
        // b. Let kPresent be ? HasProperty(O, Pk).
        // c. If kPresent is true, then
        //    i. Let kValue be ? Get(O, Pk).
        if let Some(k_value) = present_index(cx, o, k, &mut reads)? {
            // ii. Let selected be ToBoolean(? Call(callbackfn, thisArg, « kValue, 𝔽(k), O »)).
            let r = cx.call_back(&f, [k_value, number(k), o.value()])?;
            // iii. If selected is true, then
            if cx.to_boolean(r) {
                // 1. Perform ? CreateDataPropertyOrThrow(A, ! ToString(𝔽(to)), kValue).
                create_index(cx, a, to, k_value)?;
                // 2. Set to to to + 1.
                to += 1;
            }
        }
        // d. Set k to k + 1.
    }
    // 8. Return A.
    Ok(a.value())
}

/// Array.prototype.find ( predicate [ , thisArg ] ) (§23.1.3.9).
fn find<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 3. Let findRec be ? FindViaPredicate(O, len, ascending, predicate, thisArg).
    // 4. Return findRec.[[Value]].
    Ok(find_via_predicate(cx, this, args, Direction::Ascending, "find")?.1)
}

/// Array.prototype.findIndex ( predicate [ , thisArg ] ) (§23.1.3.10).
fn find_index<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 3. Let findRec be ? FindViaPredicate(O, len, ascending, predicate, thisArg).
    // 4. Return findRec.[[Index]].
    let (index, _) = find_via_predicate(cx, this, args, Direction::Ascending, "findIndex")?;
    Ok(Local::number(index))
}

/// Array.prototype.findLast ( predicate [ , thisArg ] ) (§23.1.3.11).
fn find_last<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 3. Let findRec be ? FindViaPredicate(O, len, descending, predicate, thisArg).
    // 4. Return findRec.[[Value]].
    Ok(find_via_predicate(cx, this, args, Direction::Descending, "findLast")?.1)
}

/// Array.prototype.findLastIndex ( predicate [ , thisArg ] ) (§23.1.3.12).
fn find_last_index<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 3. Let findRec be ? FindViaPredicate(O, len, descending, predicate, thisArg).
    // 4. Return findRec.[[Index]].
    let (index, _) = find_via_predicate(cx, this, args, Direction::Descending, "findLastIndex")?;
    Ok(Local::number(index))
}

/// Array.prototype.flat ( \[ depth \] ) (§23.1.3.13).
fn flat<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let depth = args.get(0);
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let sourceLen be ? LengthOfArrayLike(O).
    let source_len = length_of_array_like(cx, o)?;
    // 3. Let depthNum be 1.
    // 4. If depth is not undefined, then
    let depth_num = if depth.is_undefined() {
        1.0
    } else {
        // a. Set depthNum to ? ToIntegerOrInfinity(depth).
        // b. If depthNum < 0, set depthNum to 0.
        cx.to_integer_or_infinity(depth)?.max(0.0)
    };
    // 5. Let A be ? ArraySpeciesCreate(O, 0).
    // (the elements of an Array up to a hole or a Proxy go in at once. `depth` can have run JS)
    let front = cx.dense_flat(o, source_len, depth_num as u32, MODULE.id(def::SPECIES))?;
    let (target, start) = match front {
        Some((a, done)) => {
            if done == source_len {
                return Ok(a.value());
            }
            let index = cx.array_length(a).expect("an Array");
            let target = FlatTarget {
                a: a.into(),
                plain: true,
            };
            (target, (done, index))
        }
        None => {
            let (a, plain) = result_array(cx, o, 0)?;
            (FlatTarget { a, plain }, (0, 0))
        }
    };
    let a = target.a;
    // 6. Perform ? FlattenIntoArray(A, O, sourceLen, 0, depthNum).
    flatten_into_array(cx, target, o, source_len, start, depth_num, None, 0)?;
    // 7. Return A.
    Ok(a.value())
}

/// Array.prototype.flatMap ( mapperFunction [ , thisArg ] ) (§23.1.3.14).
fn flat_map<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let sourceLen be ? LengthOfArrayLike(O).
    let source_len = length_of_array_like(cx, o)?;
    // 3. If IsCallable(mapperFunction) is false, throw a TypeError exception.
    let mapper = callback(cx, args.get(0), "flatMap")?;
    // 4. Let A be ? ArraySpeciesCreate(O, 0).
    let (a, plain) = result_array(cx, o, 0)?;
    // 5. Perform ? FlattenIntoArray(A, O, sourceLen, 0, 1, mapperFunction, thisArg).
    let target = FlatTarget { a, plain };
    let mapper = Some((mapper, args.get(1)));
    flatten_into_array(cx, target, o, source_len, (0, 0), 1.0, mapper, 0)?;
    // 6. Return A.
    Ok(a.value())
}

/// Array.prototype.forEach ( callbackfn [ , thisArg ] ) (§23.1.3.15).
fn for_each<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    each(cx, this, args, Test::ForEach, "forEach")
}

/// ToIntegerOrInfinity(fromIndex) of `indexOf` and `includes`: 0 when it is not there.
#[inline(always)]
fn from_index<'s>(cx: &mut Cx<'s>, args: Args<'s>) -> JsResult<f64> {
    if args.len() < 2 {
        return Ok(0.0);
    }
    cx.to_integer_or_infinity(args.get(1))
}

/// Array.prototype.includes ( searchElement [ , fromIndex ] ) (§23.1.3.16).
fn includes<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let search_element = args.get(0);
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // 3. If len = 0, return false.
    if len == 0 {
        return Ok(Local::boolean(false));
    }
    // 4. Let n be ? ToIntegerOrInfinity(fromIndex).
    // 5. Assert: If fromIndex is undefined, then n is 0.
    let n = from_index(cx, args)?;
    // 6. If n = +∞, return false.
    // 7. Else if n = -∞, set n to 0.
    // 8-9. k = n if n ≥ 0, else max(len + n, 0).
    let mut k = relative_index(cx, Local::number(n), len, 0)?;
    // 10. Repeat, while k < len,
    while k < len {
        // ARRAY-DENSE-FAST: the indices of a dense Array from k on, up to a hole if a prototype
        // may have an index key (Get of the hole reads it); the steps below for that index.
        match cx.dense_includes(o, search_element, k, len)? {
            DenseFind::Found(_) => return Ok(Local::boolean(true)),
            DenseFind::Absent => return Ok(Local::boolean(false)),
            DenseFind::Stop(at) => k = at,
        }
        cx.poll_interrupt()?;
        // a. Let elementK be ? Get(O, ! ToString(𝔽(k))).
        let element_k = cx.get_index(o, k)?;
        // b. If SameValueZero(searchElement, elementK) is true, return true.
        if same_value_zero(cx, search_element, element_k) {
            return Ok(Local::boolean(true));
        }
        // c. Set k to k + 1.
        k += 1;
    }
    // 11. Return false.
    Ok(Local::boolean(false))
}

/// Array.prototype.lastIndexOf ( searchElement [ , fromIndex ] ) (§23.1.3.20).
fn last_index_of<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let search_element = args.get(0);
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // 3. If len = 0, return -1𝔽.
    if len == 0 {
        return Ok(Local::int32(-1));
    }
    // 4. If fromIndex is present, let n be ? ToIntegerOrInfinity(fromIndex); else let n be
    //    len - 1.
    let n = if args.len() > 1 {
        cx.to_integer_or_infinity(args.get(1))?
    } else {
        (len - 1) as f64
    };
    // 5. If n = -∞, return -1𝔽.
    if n == f64::NEG_INFINITY {
        return Ok(Local::int32(-1));
    }
    // 6. If n ≥ 0, then let k be min(n, len - 1).
    // 7. Else, let k be len + n.
    let k = if n >= 0.0 {
        n.min((len - 1) as f64)
    } else {
        len as f64 + n
    };
    if k < 0.0 {
        return Ok(Local::int32(-1));
    }
    // 8. Repeat, while k ≥ 0,
    let mut k = k as u64;
    loop {
        // ARRAY-DENSE-FAST: the indices of a dense Array from k down, up to a hole or an index
        // past `length` if a prototype may have an index key; the steps below for that index.
        match cx.dense_last_index_of(o, search_element, k)? {
            DenseFind::Found(at) => return Ok(number(at)),
            DenseFind::Absent => return Ok(Local::int32(-1)),
            DenseFind::Stop(at) => k = at,
        }
        cx.poll_interrupt()?;
        // a. Let Pk be ! ToString(𝔽(k)).
        // b. Let kPresent be ? HasProperty(O, Pk).
        // c. If kPresent is true, then
        if cx.has_index(o, k)? {
            // i. Let elementK be ? Get(O, Pk).
            let element_k = cx.get_index(o, k)?;
            // ii. If IsStrictlyEqual(searchElement, elementK) is true, return 𝔽(k).
            if cx.is_strictly_equal(search_element, element_k) {
                return Ok(number(k));
            }
        }
        // d. Set k to k - 1.
        if k == 0 {
            break;
        }
        k -= 1;
    }
    // 9. Return -1𝔽.
    Ok(Local::int32(-1))
}

/// Array.prototype.map ( callbackfn [ , thisArg ] ) (§23.1.3.21).
fn map<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // 3. If IsCallable(callbackfn) is false, throw a TypeError exception.
    let f = callback(cx, args.get(0), "map")?;
    let mut reads = Reads::default();
    // 4. Let A be ? ArraySpeciesCreate(O, len).
    if species_is_plain(cx, o, len) {
        if len == 0 {
            return Ok(cx.new_array_of_length(0).value());
        }
        // A is made at the end, with room for the elements that O has now.
        let mut a = cx.late_array(cx.dense_count(o).min(len));
        let f = cx.callback(f, args.get(1));
        for k in 0..len {
            cx.poll_interrupt()?;
            if let Some(k_value) = present_index(cx, o, k, &mut reads)? {
                let mapped_value = cx.call_back(&f, [k_value, number(k), o.value()])?;
                cx.put_late(&mut a, k, mapped_value)?;
            }
        }
        return Ok(cx.end_late_array(a, len).value());
    }
    let a = array_species_create(cx, o, len)?;
    let f = cx.callback(f, args.get(1));
    // 5. Let k be 0.
    // 6. Repeat, while k < len,
    for k in 0..len {
        cx.poll_interrupt()?;
        // a. Let Pk be ! ToString(𝔽(k)).
        // b. Let kPresent be ? HasProperty(O, Pk).
        // c. If kPresent is true, then
        //    i. Let kValue be ? Get(O, Pk).
        if let Some(k_value) = present_index(cx, o, k, &mut reads)? {
            // ii. Let mappedValue be ? Call(callbackfn, thisArg, « kValue, 𝔽(k), O »).
            let mapped_value = cx.call_back(&f, [k_value, number(k), o.value()])?;
            // iii. Perform ? CreateDataPropertyOrThrow(A, Pk, mappedValue).
            create_index(cx, a, k, mapped_value)?;
        }
        // d. Set k to k + 1.
    }
    // 7. Return A.
    Ok(a.value())
}

/// Array.prototype.reduce and reduceRight ( callbackfn [ , initialValue ] ) (§23.1.3.24,
/// §23.1.3.25): the same steps in the two directions.
fn reduce_with<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    direction: Direction,
    method: &str,
) -> JsResult<Local<'s>> {
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // 3. If IsCallable(callbackfn) is false, throw a TypeError exception.
    let f = callback(cx, args.get(0), method)?;
    let f = cx.callback(f, Local::undefined());
    let mut reads = Reads::default();
    // 4. If len = 0 and initialValue is not present, throw a TypeError exception.
    let has_initial = args.len() >= 2;
    if len == 0 && !has_initial {
        return Err(cx.throw_type_error(crate::messages::EMPTY_REDUCE));
    }
    // The index of step i of the walk: k = 0, 1, ... (reduce) or len - 1, len - 2, ...
    // (reduceRight).
    let index = |i: u64| match direction {
        Direction::Ascending => i,
        Direction::Descending => len - 1 - i,
    };
    // 5. Let k be 0 (reduceRight: len - 1).
    let mut i = 0;
    // 6. Let accumulator be undefined.
    // 7. If initialValue is present, then
    let mut accumulator = if has_initial {
        // a. Set accumulator to initialValue.
        args.get(1)
    } else {
        // 8. Else,
        // a. Let kPresent be false.
        // b. Repeat, while kPresent is false and k < len (reduceRight: k ≥ 0),
        let mut found = None;
        while found.is_none() && i < len {
            cx.poll_interrupt()?;
            let k = index(i);
            // i. Let Pk be ! ToString(𝔽(k)).
            // ii. Set kPresent to ? HasProperty(O, Pk).
            // iii. If kPresent is true, then
            //      1. Set accumulator to ? Get(O, Pk).
            found = present_index(cx, o, k, &mut reads)?;
            // iv. Set k to k + 1 (reduceRight: k - 1).
            i += 1;
        }
        // c. If kPresent is false, throw a TypeError exception.
        match found {
            Some(v) => v,
            None => {
                return Err(cx.throw_type_error(crate::messages::EMPTY_REDUCE));
            }
        }
    };
    // 9. Repeat, while k < len (reduceRight: k ≥ 0),
    while i < len {
        cx.poll_interrupt()?;
        let k = index(i);
        // a. Let Pk be ! ToString(𝔽(k)).
        // b. Let kPresent be ? HasProperty(O, Pk).
        // c. If kPresent is true, then
        //    i. Let kValue be ? Get(O, Pk).
        if let Some(k_value) = present_index(cx, o, k, &mut reads)? {
            // ii. Set accumulator to ? Call(callbackfn, undefined, « accumulator, kValue,
            //     𝔽(k), O »).
            accumulator = cx.call_back(&f, [accumulator, k_value, number(k), o.value()])?;
        }
        // d. Set k to k + 1 (reduceRight: k - 1).
        i += 1;
    }
    // 10. Return accumulator.
    Ok(accumulator)
}

/// Array.prototype.reduce ( callbackfn [ , initialValue ] ) (§23.1.3.24).
fn reduce<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    reduce_with(cx, this, args, Direction::Ascending, "reduce")
}

/// Array.prototype.reduceRight ( callbackfn [ , initialValue ] ) (§23.1.3.25).
fn reduce_right<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    reduce_with(cx, this, args, Direction::Descending, "reduceRight")
}

/// Array.prototype.reverse ( ) (§23.1.3.26).
fn reverse<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // 3. Let middle be floor(len / 2).
    let middle = len / 2;
    // 4. Let lower be 0.
    // 5. Repeat, while lower ≠ middle,
    // (ARRAY-DENSE-COPY: up to the first hole, the passes are swaps in the dense store.)
    for lower in cx.dense_reverse(o, len)?..middle {
        cx.poll_interrupt()?;
        // a. Let upper be len - lower - 1.
        let upper = len - lower - 1;
        // b. Let upperP be ! ToString(𝔽(upper)).
        // c. Let lowerP be ! ToString(𝔽(lower)).
        // d. Let lowerExists be ? HasProperty(O, lowerP).
        let lower_exists = cx.has_index(o, lower)?;
        // e. If lowerExists is true, then let lowerValue be ? Get(O, lowerP).
        let lower_value = if lower_exists {
            cx.get_index(o, lower)?
        } else {
            Local::undefined()
        };
        // f. Let upperExists be ? HasProperty(O, upperP).
        let upper_exists = cx.has_index(o, upper)?;
        // g. If upperExists is true, then let upperValue be ? Get(O, upperP).
        let upper_value = if upper_exists {
            cx.get_index(o, upper)?
        } else {
            Local::undefined()
        };
        match (lower_exists, upper_exists) {
            // h. If lowerExists is true and upperExists is true, then
            (true, true) => {
                // i. Perform ? Set(O, lowerP, upperValue, true).
                cx.set_index(o, lower, upper_value, true)?;
                // ii. Perform ? Set(O, upperP, lowerValue, true).
                cx.set_index(o, upper, lower_value, true)?;
            }
            // i. Else if lowerExists is false and upperExists is true, then
            (false, true) => {
                // i. Perform ? Set(O, lowerP, upperValue, true).
                cx.set_index(o, lower, upper_value, true)?;
                // ii. Perform ? DeletePropertyOrThrow(O, upperP).
                cx.delete_index(o, upper, true)?;
            }
            // j. Else if lowerExists is true and upperExists is false, then
            (true, false) => {
                // i. Perform ? DeletePropertyOrThrow(O, lowerP).
                cx.delete_index(o, lower, true)?;
                // ii. Perform ? Set(O, upperP, lowerValue, true).
                cx.set_index(o, upper, lower_value, true)?;
            }
            // k. Else, no action is required.
            (false, false) => {}
        }
        // l. Set lower to lower + 1.
    }
    // 6. Return O.
    Ok(o.value())
}

/// Array.prototype.shift ( ) (§23.1.3.27).
fn shift<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // ARRAY-DENSE-FAST: an extensible Array with a dense store, a writable `length` and no
    // hole takes steps 2-9 in one move, with the same observable result. If the move stops (a
    // hole past its first chunk, or a change at a poll), step 6 goes on below from that index.
    let (len, first, from) = match cx.dense_shift(o)? {
        Some(DenseShift::Done(first)) => return Ok(first),
        Some(DenseShift::Stop { len, first, k }) => (len, first, k),
        None => {
            // 2. Let len be ? LengthOfArrayLike(O).
            let len = length_of_array_like(cx, o)?;
            // 3. If len = 0, then
            if len == 0 {
                // a. Perform ? Set(O, "length", +0𝔽, true).
                set_length(cx, o, 0)?;
                // b. Return undefined.
                return Ok(Local::undefined());
            }
            // 4. Let first be ? Get(O, "0").
            let first = cx.get_index(o, 0)?;
            // 5. Let k be 1.
            (len, first, 1)
        }
    };
    // 6. Repeat, while k < len,
    for k in from..len {
        cx.poll_interrupt()?;
        // a. Let from be ! ToString(𝔽(k)).
        // b. Let to be ! ToString(𝔽(k - 1)).
        // c. Let fromPresent be ? HasProperty(O, from).
        // d. If fromPresent is true, then
        if cx.has_index(o, k)? {
            // i. Let fromVal be ? Get(O, from).
            let from_val = cx.get_index(o, k)?;
            // ii. Perform ? Set(O, to, fromVal, true).
            cx.set_index(o, k - 1, from_val, true)?;
        } else {
            // e. Else,
            // i. Assert: fromPresent is false.
            // ii. Perform ? DeletePropertyOrThrow(O, to).
            cx.delete_index(o, k - 1, true)?;
        }
        // f. Set k to k + 1.
    }
    // 7. Perform ? DeletePropertyOrThrow(O, ! ToString(𝔽(len - 1))).
    cx.delete_index(o, len - 1, true)?;
    // 8. Perform ? Set(O, "length", 𝔽(len - 1), true).
    set_length(cx, o, len - 1)?;
    // 9. Return first.
    Ok(first)
}

#[inline(always)] // Array.prototype.slice ( start, end ) (§23.1.3.28); its two callers are at the end of the file.
fn slice_steps<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    start: Local<'s>,
    end: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // 3-5. Let relativeStart be ? ToIntegerOrInfinity(start); k from it.
    let mut k = relative_index(cx, start, len, 0)?;
    // 6-8. If end is undefined, let relativeEnd be len; final from it.
    let final_ = relative_index(cx, end, len, len)?;
    // 9. Let count be max(final - k, 0).
    let count = final_.saturating_sub(k);
    // ARRAY-DENSE-COPY: steps 10-14 in one pass, when no step runs JS.
    let species = MODULE.id(def::SPECIES);
    if let Some(a) = cx.dense_run(o, k, count, species) {
        return Ok(a.value());
    }
    if let Some(a) = cx.dense_slice(o, k, count, species)? {
        return Ok(a.value());
    }
    // 10. Let A be ? ArraySpeciesCreate(O, count).
    let (a, mut short) = result_array(cx, o, count)?;
    // 11. Let n be 0.
    let mut n = 0;
    // 12. Repeat, while k < final,
    let mut block = true;
    while k < final_ {
        // ARRAY-DENSE-COPY: at the start and after a hole, the elements up to the next hole go
        // over in one block.
        if block {
            let done = cx.dense_copy(a, n, o, k, final_ - k, 0)?;
            (k, n) = (k + done, n + done);
            if k >= final_ {
                break;
            }
        }
        cx.poll_interrupt()?;
        // a. Let Pk be ! ToString(𝔽(k)).
        // b. Let kPresent be ? HasProperty(O, Pk).
        let present = cx.has_index(o, k)?;
        // c. If kPresent is true, then
        if present {
            // i. Let kValue be ? Get(O, Pk).
            let k_value = cx.get_index(o, k)?;
            // ii. Perform ? CreateDataPropertyOrThrow(A, ! ToString(𝔽(n)), kValue).
            create_index(cx, a, n, k_value)?;
        } else {
            // (n is count at step 13.)
            at_hole(cx, &mut short, a, count);
        }
        block = !present;
        // d. Set k to k + 1.
        k += 1;
        // e. Set n to n + 1.
        n += 1;
    }
    // 13. Perform ? Set(A, "length", 𝔽(n), true).
    set_length(cx, a, n)?;
    // 14. Return A.
    Ok(a.value())
}

/// Array.prototype.some ( callbackfn [ , thisArg ] ) (§23.1.3.29).
fn some<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    each(cx, this, args, Test::Some, "some")
}

/// Array.prototype.sort ( comparefn ) (§23.1.3.30).
fn sort<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. If comparefn is not undefined and IsCallable(comparefn) is false, throw a
    //    TypeError exception.
    let comparefn = compare_fn(cx, args.get(0), "sort")?;
    // 2. Let obj be ? ToObject(this value).
    let obj = cx.to_object(this)?;
    // 3. Let len be ? LengthOfArrayLike(obj).
    let len = length_of_array_like(cx, obj)?;
    if len == 0 {
        // Steps 4-10 do nothing.
        return Ok(obj.value());
    }
    // 4. Let SortCompare be a new Abstract Closure ... (sorted_order).
    // 5. Let sortedList be ? SortIndexedProperties(obj, len, SortCompare, skip-holes).
    let items = cx.scratch_list();
    collect_items(cx, obj, len, Holes::SkipHoles, &items)?;
    let order = sorted_order(cx, &items, comparefn)?;
    // 6. Let itemCount be the number of elements in sortedList.
    let item_count = order.len() as u64;
    // 7. Let j be 0.
    // 8. Repeat, while j < itemCount,
    if !cx.dense_put_all(obj, order.len(), |j| items.get(order.get(j))) {
        for j in 0..order.len() {
            cx.poll_interrupt()?;
            // a. Perform ? Set(obj, ! ToString(𝔽(j)), sortedList[j], true).
            cx.set_index(obj, j as u64, items.get(order.get(j)), true)?;
            // b. Set j to j + 1.
        }
    }
    // 9. NOTE: The call to SortIndexedProperties in step 5 uses skip-holes. The remaining
    //    indices are deleted to preserve the number of holes that were detected and excluded
    //    from the sort.
    // 10. Repeat, while j < len,
    for j in item_count..len {
        cx.poll_interrupt()?;
        // a. Perform ? DeletePropertyOrThrow(obj, ! ToString(𝔽(j))).
        cx.delete_index(obj, j, true)?;
        // b. Set j to j + 1.
    }
    // 11. Return obj.
    Ok(obj.value())
}

/// The actual start and skip count of `splice` and `toSpliced` (§23.1.3.31 steps 3-10,
/// §23.1.3.35 steps 3-10).
#[inline(always)]
fn splice_range<'s>(cx: &mut Cx<'s>, args: Args<'s>, len: u64) -> JsResult<(u64, u64)> {
    // 3-6. Let relativeStart be ? ToIntegerOrInfinity(start); actualStart from it.
    let actual_start = relative_index(cx, args.get(0), len, 0)?;
    let actual_skip = match args.len() {
        // 8. If start is not present, then let actualSkipCount be 0.
        0 => 0,
        // 9. Else if skipCount is not present, then let actualSkipCount be len - actualStart.
        1 => len - actual_start,
        // 10. Else,
        _ => {
            let arg1 = args.get(1);
            if let Some(sc) = arg1.as_int32() {
                if sc <= 0 {
                    0
                } else {
                    (sc as u64).min(len - actual_start)
                }
            } else {
                // a. Let sc be ? ToIntegerOrInfinity(skipCount).
                let sc = cx.to_integer_or_infinity(arg1)?;
                // b. Let actualSkipCount be the result of clamping sc between 0 and
                //    len - actualStart.
                sc.clamp(0.0, (len - actual_start) as f64) as u64
            }
        }
    };
    Ok((actual_start, actual_skip))
}

/// Steps 12-15 of `splice`: a new array A of the `actual_delete_count` elements of `o` from
/// `actual_start` on.
fn splice_deleted<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    actual_start: u64,
    actual_delete_count: u64,
) -> JsResult<Local<'s, JsObject>> {
    // 12. Let A be ? ArraySpeciesCreate(O, actualDeleteCount).
    let (a, mut short) = result_array(cx, o, actual_delete_count)?;
    // 13. Let k be 0.
    // 14. Repeat, while k < actualDeleteCount,
    // (ARRAY-DENSE-COPY: the elements up to the first hole in one block.)
    let done = cx.dense_copy(a, 0, o, actual_start, actual_delete_count, 0)?;
    for k in done..actual_delete_count {
        cx.poll_interrupt()?;
        // a. Let from be ! ToString(𝔽(actualStart + k)).
        let from = actual_start + k;
        // b. If ? HasProperty(O, from) is true, then
        if cx.has_index(o, from)? {
            // i. Let fromValue be ? Get(O, from).
            let from_value = cx.get_index(o, from)?;
            // ii. Perform ? CreateDataPropertyOrThrow(A, ! ToString(𝔽(k)), fromValue).
            create_index(cx, a, k, from_value)?;
        } else {
            at_hole(cx, &mut short, a, actual_delete_count);
        }
        // c. Set k to k + 1.
    }
    // 15. Perform ? Set(A, "length", 𝔽(actualDeleteCount), true).
    set_length(cx, a, actual_delete_count)?;
    Ok(a)
}

/// Array.prototype.splice ( start, deleteCount, ...items ) (§23.1.3.31).
fn splice<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // 3-10. actualStart, actualDeleteCount.
    let (actual_start, actual_delete_count) = splice_range(cx, args, len)?;
    // 7. Let itemCount be the number of elements in items.
    let items = args.rest(2);
    let item_count = items.len() as u64;
    // 11. If len + itemCount - actualDeleteCount > 2^53 - 1, throw a TypeError exception.
    if len + item_count - actual_delete_count > MAX_SAFE_INTEGER {
        return Err(cx.throw_type_error("Array.prototype.splice: the result is too long"));
    }
    // 12-15. A: the deleted elements (ARRAY-DENSE-COPY: in one pass, when no step runs JS).
    let species = MODULE.id(def::SPECIES);
    let a: Local<'s, JsObject> =
        if let Some(a) = cx.dense_run(o, actual_start, actual_delete_count, species) {
            a.into()
        } else if let Some(a) = cx.dense_slice(o, actual_start, actual_delete_count, species)? {
            a.into()
        } else {
            splice_deleted(cx, o, actual_start, actual_delete_count)?
        };
    // ARRAY-DENSE-MOVE: steps 16-20 in one block move, on a dense Array with no hole that a
    // prototype may fill from actualStart on (near index 0 the start of the store moves). (Steps 3-10 `splice_range` or steps 12-15 can run JS and change `length`,
    // so `length` must still be `len`.)
    if cx.array_length(o) == Some(len) {
        let more = actual_delete_count.saturating_sub(item_count);
        let replaced = match items.len() {
            0 => cx
                .dense_replace_run(o, actual_start, actual_delete_count, &[], more)
                .is_some(),
            1 => cx
                .dense_replace_run(o, actual_start, actual_delete_count, &[items.get(0)], more)
                .is_some(),
            n if n <= 4 => {
                let mut buf = [Local::undefined(); 4];
                for (slot, item) in buf.iter_mut().zip(items.iter()) {
                    *slot = item;
                }
                cx.dense_replace_run(o, actual_start, actual_delete_count, &buf[..n], more)
                    .is_some()
            }
            _ => false,
        };
        if replaced {
            return Ok(a.value());
        }
        if cx
            .dense_replace(o, actual_start, actual_delete_count, items)?
            .is_some()
        {
            return Ok(a.value());
        }
    }
    // 16. If itemCount < actualDeleteCount, then
    if item_count < actual_delete_count {
        // a. Set k to actualStart.
        // b. Repeat, while k < (len - actualDeleteCount),
        for k in actual_start..len - actual_delete_count {
            cx.poll_interrupt()?;
            // i. Let from be ! ToString(𝔽(k + actualDeleteCount)).
            // ii. Let to be ! ToString(𝔽(k + itemCount)).
            let (from, to) = (k + actual_delete_count, k + item_count);
            move_or_delete(cx, o, from, to)?;
            // v. Set k to k + 1.
        }
        // c. Set k to len.
        // d. Repeat, while k > (len - actualDeleteCount + itemCount),
        let mut k = len;
        while k > len - actual_delete_count + item_count {
            cx.poll_interrupt()?;
            // i. Perform ? DeletePropertyOrThrow(O, ! ToString(𝔽(k - 1))).
            cx.delete_index(o, k - 1, true)?;
            // ii. Set k to k - 1.
            k -= 1;
        }
    } else if item_count > actual_delete_count {
        // 17. Else if itemCount > actualDeleteCount, then
        // a. Set k to (len - actualDeleteCount).
        // b. Repeat, while k > actualStart,
        //    i. Let from be ! ToString(𝔽(k + actualDeleteCount - 1)).
        //    ii. Let to be ! ToString(𝔽(k + itemCount - 1)).
        //    iii-iv. Move or delete.
        //    v. Set k to k - 1.
        let low = actual_start + actual_delete_count;
        move_up(cx, o, low, len, item_count - actual_delete_count)?;
    }
    // 18. Set k to actualStart.
    // 19. For each element E of items, do
    for (i, e) in items.iter().enumerate() {
        // a. Perform ? Set(O, ! ToString(𝔽(k)), E, true).
        cx.set_index(o, actual_start + i as u64, e, true)?;
        // b. Set k to k + 1.
    }
    // 20. Perform ? Set(O, "length", 𝔽(len - actualDeleteCount + itemCount), true).
    set_length(cx, o, len - actual_delete_count + item_count)?;
    // 21. Return A.
    Ok(a.value())
}

/// [`move_or_delete`] of each index of `low..end` to the one `by` further, the last one first: the loop of `unshift`
/// (§23.1.3.37 step 4.c) and of a `splice` that puts in more than it takes out (§23.1.3.31 step 17.b).
///
/// In a long run of holes it leaves out the steps that do nothing. The step of `k` reads `k` and deletes `k + by`, so
/// it does nothing if neither is there; and with no element in `next..k + by` that holds for each `k` of `next..k`. Such
/// a step costs its interrupt unit only.
fn move_up<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    low: u64,
    end: u64,
    by: u64,
) -> JsResult<()> {
    // The holes in a row, and the run of them at which to look for the element before them.
    let (mut empty, mut ask) = (0u32, HOLE_RUN);
    let mut k = end;
    while k > low {
        cx.poll_interrupt()?;
        k -= 1;
        if move_or_delete(cx, o, k, k + by)? {
            (empty, ask) = (0, HOLE_RUN);
            continue;
        }
        empty = empty.saturating_add(1);
        if empty < ask {
            continue;
        }
        // Not again before the run is twice as long: few searches, whatever they find.
        ask = empty.saturating_mul(2);
        if let Ok(to) = u32::try_from(k + by)
            && let Some(next) = cx.previous_element(o, to, empty)
        {
            let next = u64::from(next).max(low);
            if next < k {
                let holes = (k - next) as u32;
                cx.poll_interrupts(holes)?;
                (k, empty) = (next, empty.saturating_add(holes));
            }
        }
    }
    Ok(())
}

/// The move step of `splice` and `unshift` (for example §23.1.3.31 step 16.b.iii-iv): if
/// `from` is present, Set(O, to, ? Get(O, from), true); else DeletePropertyOrThrow(O, to). Whether it was present.
fn move_or_delete<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    from: u64,
    to: u64,
) -> JsResult<bool> {
    // iii. If ? HasProperty(O, from) is true, then
    let there = cx.has_index(o, from)?;
    if there {
        // 1. Let fromValue be ? Get(O, from).
        let from_value = cx.get_index(o, from)?;
        // 2. Perform ? Set(O, to, fromValue, true).
        cx.set_index(o, to, from_value, true)?;
    } else {
        // iv. Else,
        // 1. Perform ? DeletePropertyOrThrow(O, to).
        cx.delete_index(o, to, true)?;
    }
    Ok(there)
}

/// Array.prototype.toLocaleString ( [ locales [ , options ] ] ) (ECMA-402 §20.5.1; it
/// replaces ECMA-262 §23.1.3.32): each element's toLocaleString gets `locales` and `options`.
fn to_locale_string<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let array be ? ToObject(this value).
    let array = cx.to_object(this)?;
    // 2. Let len be ? LengthOfArrayLike(array).
    let len = length_of_array_like(cx, array)?;
    // As `join` and V8: no Array is that long, and no program could wait for the loop.
    let Ok(len) = u32::try_from(len) else {
        return Err(cx.throw_type_error("Invalid array length"));
    };
    // An array that contains itself: the inner call gives the empty string, as `join` does.
    if len == 0 || !cx.open_join(array) {
        return Ok(cx.new_string("")?.value());
    }
    let text = locale_texts(cx, array, len, [args.get(0), args.get(1)]);
    cx.close_join();
    text
}

/// Steps 3-7 of `toLocaleString` for the object `array` of the length `len`; `options`: locales
/// and options.
fn locale_texts<'s>(
    cx: &mut Cx<'s>,
    array: Local<'s, JsObject>,
    len: u32,
    options: [Local<'s>; 2],
) -> JsResult<Local<'s>> {
    // 3. Let separator be the implementation-defined list-separator String appropriate for
    //    the host environment's current locale (such as ", "). (v0: "," as V8.)
    let separator = u16::from(b',');
    // 4. Let R be the empty String. (Code units; strings are made once, at the end.)
    let mut r: Vec<u16> = Vec::new();
    // The separators that `r` does not have yet, and the elements in a row that gave no text: a
    // long run of holes is counted and not written, so its RangeError costs no memory.
    let (mut owed, mut empty) = (0, 0);
    // The run of them at which to look for the next element.
    let mut ask = HOLE_RUN;
    let check = |cx: &mut Cx<'s>, units: usize| match units <= MAX_TEXT {
        true => Ok(()),
        false => Err(cx.throw_range_error("Invalid string length")),
    };
    // 5. Let k be 0.
    let mut k = 0;
    // 6. Repeat, while k < len,
    while k < len {
        cx.poll_interrupt()?;
        // a. If k > 0, set R to the string-concatenation of R and separator.
        if k > 0 {
            owed += 1;
            check(cx, r.len() + owed)?;
        }
        // b. Let element be ? Get(array, ! ToString(𝔽(k))).
        let element = cx.get_index(array, k.into())?;
        // c. If element is neither undefined nor null, then
        if element.is_undefined_or_null() {
            empty += 1;
            if empty >= ask {
                // Not again before the run is twice as long: few searches, whatever they find.
                ask = empty.saturating_mul(2);
                // (the elements up to `next` are holes: only their separators follow)
                if let Some(next) = cx.next_element(array, k + 1, len, empty) {
                    let holes = next - (k + 1);
                    owed += holes as usize;
                    check(cx, r.len() + owed)?;
                    cx.poll_interrupts(holes)?;
                    (k, empty) = (next, empty + holes);
                    continue;
                }
            }
        } else {
            // i. Let S be ? ToString(? Invoke(element, "toLocaleString", « locales, options
            //    »)).
            let f = cx.get_v(element, "toLocaleString")?;
            if !cx.is_callable(f) {
                return Err(cx.throw_type_error("toLocaleString is not a function"));
            }
            let s = cx.call(f, element, &options)?;
            let s = cx.to_string(s)?;
            let s = cx.flatten(s)?;
            // ii. Set R to the string-concatenation of R and S.
            r.resize(r.len() + owed, separator);
            (owed, empty, ask) = (0, 0, HOLE_RUN);
            let mut i = 0;
            while let Some(u) = cx.code_unit_at(s, i) {
                r.push(u);
                i += 1;
            }
            check(cx, r.len())?;
        }
        // d. Set k to k + 1.
        k += 1;
    }
    // 7. Return R.
    r.resize(r.len() + owed, separator);
    Ok(cx.new_string_utf16(&r)?.value())
}

/// The elements with no text, in a row, after which `toLocaleString` looks for the next element, as
/// `join` does.
const HOLE_RUN: u32 = 64;

/// The string length limit of the VM (`ep9_vm::string`), in code units.
const MAX_TEXT: usize = (1 << 29) - 24;

/// Array.prototype.toReversed ( ) (§23.1.3.33).
fn to_reversed<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // (3-6 at once where no step can run JS)
    if let Some(a) = cx.dense_run_with(o, len, &[], (0, 0), true) {
        return Ok(a.value());
    }
    if let Some(a) = cx.dense_rebuild(o, len, core::iter::empty(), (0, 0), true)? {
        return Ok(a.value());
    }
    // 3. Let A be ? ArrayCreate(len).
    let a = array_create(cx, len)?;
    // 4. Let k be 0.
    // 5. Repeat, while k < len,
    for k in 0..len {
        cx.poll_interrupt()?;
        // a. Let from be ! ToString(𝔽(len - k - 1)).
        // b. Let Pk be ! ToString(𝔽(k)).
        // c. Let fromValue be ? Get(O, from).
        let from_value = cx.get_index(o, len - k - 1)?;
        // d. Perform ! CreateDataPropertyOrThrow(A, Pk, fromValue).
        create_index(cx, a, k, from_value)?;
        // e. Set k to k + 1.
    }
    // 6. Return A.
    Ok(a.value())
}

/// Array.prototype.toSorted ( comparefn ) (§23.1.3.34).
fn to_sorted<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. If comparefn is not undefined and IsCallable(comparefn) is false, throw a
    //    TypeError exception.
    let comparefn = compare_fn(cx, args.get(0), "toSorted")?;
    // 2. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 3. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // 4. Let A be ? ArrayCreate(len).
    // Check length bound before step 6 (SortIndexedProperties), then build a packed Array.
    if len > MAX_ARRAY_LENGTH {
        return Err(cx.throw_range_error("Invalid array length"));
    }
    // 5. Let SortCompare be a new Abstract Closure ... (sorted_order).
    // 6. Let sortedList be ? SortIndexedProperties(O, len, SortCompare, read-through-holes).
    let items = cx.scratch_list();
    collect_items(cx, o, len, Holes::ReadThroughHoles, &items)?;
    let order = sorted_order(cx, &items, comparefn)?;
    // 7. Let j be 0.
    // 8. Repeat, while j < len,
    let a = cx.new_array_of_length(0);
    for j in 0..order.len() {
        cx.poll_interrupt()?;
        // a. Perform ! CreateDataPropertyOrThrow(A, ! ToString(𝔽(j)), sortedList[j]).
        cx.put_element(a, j as u64, items.get(order.get(j)), len)?;
        // b. Set j to j + 1.
    }
    // 9. Return A.
    Ok(a.value())
}

/// Array.prototype.toSpliced ( start, skipCount, ...items ) (§23.1.3.35).
fn to_spliced<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // 3-10. actualStart, actualSkipCount.
    let (actual_start, actual_skip_count) = splice_range(cx, args, len)?;
    // 7. Let insertCount be the number of elements in items.
    let items = args.rest(2);
    let insert_count = items.len() as u64;
    // 11. Let newLen be len + insertCount - actualSkipCount.
    let new_len = len + insert_count - actual_skip_count;
    // 12. If newLen > 2^53 - 1, throw a TypeError exception.
    if new_len > MAX_SAFE_INTEGER {
        return Err(cx.throw_type_error("Array.prototype.toSpliced: the result is too long"));
    }
    // (13-20 at once where no step can run JS)
    let after = actual_start + actual_skip_count;
    let rebuilt = match items.len() {
        0 => cx.dense_run_with(o, actual_start, &[], (after, len - after), false),
        1 => cx.dense_run_with(
            o,
            actual_start,
            &[items.get(0)],
            (after, len - after),
            false,
        ),
        n if n <= 8 => {
            let mut buf = [Local::undefined(); 8];
            for (slot, item) in buf.iter_mut().zip(items.iter()) {
                *slot = item;
            }
            cx.dense_run_with(o, actual_start, &buf[..n], (after, len - after), false)
        }
        _ => None,
    };
    if let Some(a) = rebuilt {
        return Ok(a.value());
    }
    let all = (0..items.len()).map(move |i| items.get(i));
    if let Some(a) = cx.dense_rebuild(o, actual_start, all, (after, len - after), false)? {
        return Ok(a.value());
    }
    // 13. Let A be ? ArrayCreate(newLen).
    let a = array_create(cx, new_len)?;
    // 14. Let i be 0.
    // 15. Let r be actualStart + actualSkipCount.
    let mut r = actual_start + actual_skip_count;
    // 16. Repeat, while i < actualStart,
    for i in 0..actual_start {
        cx.poll_interrupt()?;
        // a. Let Pi be ! ToString(𝔽(i)).
        // b. Let iValue be ? Get(O, Pi).
        let i_value = cx.get_index(o, i)?;
        // c. Perform ! CreateDataPropertyOrThrow(A, Pi, iValue).
        create_index(cx, a, i, i_value)?;
        // d. Set i to i + 1.
    }
    let mut i = actual_start;
    // 17. For each element E of items, do
    for e in items.iter() {
        // a. Let Pi be ! ToString(𝔽(i)).
        // b. Perform ! CreateDataPropertyOrThrow(A, Pi, E).
        create_index(cx, a, i, e)?;
        // c. Set i to i + 1.
        i += 1;
    }
    // 18. Repeat, while i < newLen,
    while i < new_len {
        cx.poll_interrupt()?;
        // a. Let Pi be ! ToString(𝔽(i)).
        // b. Let from be ! ToString(𝔽(r)).
        // c. Let fromValue be ? Get(O, from).
        let from_value = cx.get_index(o, r)?;
        // d. Perform ! CreateDataPropertyOrThrow(A, Pi, fromValue).
        create_index(cx, a, i, from_value)?;
        // e. Set i to i + 1.
        i += 1;
        // f. Set r to r + 1.
        r += 1;
    }
    // 19. Return A.
    Ok(a.value())
}

/// Array.prototype.unshift ( ...items ) (§23.1.3.37).
fn unshift<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // 3. Let argCount be the number of elements in items.
    let arg_count = args.len() as u64;
    // 4. If argCount > 0, then
    if arg_count > 0 {
        // a. If len + argCount > 2^53 - 1, throw a TypeError exception.
        if len + arg_count > MAX_SAFE_INTEGER {
            return Err(cx.throw_type_error("Array.prototype.unshift: the result is too long"));
        }
        // ARRAY-DENSE-MOVE: steps 4.b-5 in one block move, on a dense Array with no hole that
        // a prototype may fill.
        let replaced = match args.len() {
            1 => cx.dense_replace_run(o, 0, 0, &[args.get(0)], 0),
            n if n <= 4 => {
                let mut buf = [Local::undefined(); 4];
                for (slot, item) in buf.iter_mut().zip(args.iter()) {
                    *slot = item;
                }
                cx.dense_replace_run(o, 0, 0, &buf[..n], 0)
            }
            _ => None,
        };
        if let Some(new_len) = replaced {
            return Ok(number(new_len));
        }
        if let Some(new_len) = cx.dense_replace(o, 0, 0, args.rest(0))? {
            return Ok(number(new_len));
        }
        // b. Let k be len.
        // c. Repeat, while k > 0,
        //    i. Let from be ! ToString(𝔽(k - 1)).
        //    ii. Let to be ! ToString(𝔽(k + argCount - 1)).
        //    iii-iv. Move or delete.
        //    v. Set k to k - 1.
        move_up(cx, o, 0, len, arg_count)?;
        // d. Let j be +0𝔽.
        // e. For each element E of items, do
        for (j, e) in args.iter().enumerate() {
            // i. Perform ? Set(O, ! ToString(j), E, true).
            cx.set_index(o, j as u64, e, true)?;
            // ii. Set j to j + 1𝔽.
        }
    }
    // 5. Perform ? Set(O, "length", 𝔽(len + argCount), true).
    set_length(cx, o, len + arg_count)?;
    // 6. Return 𝔽(len + argCount).
    Ok(number(len + arg_count))
}

/// Array.prototype.with ( index, value ) (§23.1.3.39).
fn with<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let value = args.get(1);
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // 3-6. relativeIndex, actualIndex, RangeError check (fast-path int32 index).
    let actual_index = if let Some(i) = args.get(0).as_int32() {
        let i64_idx = i64::from(i);
        let at = if i64_idx >= 0 {
            Some(i64_idx as u64)
        } else {
            len.checked_sub(i64_idx.unsigned_abs())
        };
        match at {
            Some(at) if at < len => at,
            _ => {
                let message = format!("Invalid index : {}", cx.shown(Local::int32(i)));
                return Err(cx.throw_range_error(&message));
            }
        }
    } else {
        // 3. Let relativeIndex be ? ToIntegerOrInfinity(index).
        let relative_index = cx.to_integer_or_infinity(args.get(0))?;
        // 4. If relativeIndex ≥ 0, let actualIndex be relativeIndex.
        // 5. Else, let actualIndex be len + relativeIndex.
        let actual_index = if relative_index >= 0.0 {
            relative_index
        } else {
            len as f64 + relative_index
        };
        // 6. If actualIndex ≥ len or actualIndex < 0, throw a RangeError exception.
        if actual_index >= len as f64 || actual_index < 0.0 {
            let message = format!(
                "Invalid index : {}",
                cx.shown(Local::number(relative_index))
            );
            return Err(cx.throw_range_error(&message));
        }
        actual_index as u64
    };
    // (7-10 at once where no step can run JS)
    let after = actual_index + 1;
    if let Some(a) = cx.dense_run_with(o, actual_index, &[value], (after, len - after), false) {
        return Ok(a.value());
    }
    let one = core::iter::once(value);
    if let Some(a) = cx.dense_rebuild(o, actual_index, one, (after, len - after), false)? {
        return Ok(a.value());
    }
    // 7. Let A be ? ArrayCreate(len).
    let a = array_create(cx, len)?;
    // 8. Let k be 0.
    // 9. Repeat, while k < len,
    for k in 0..len {
        cx.poll_interrupt()?;
        // a. Let Pk be ! ToString(𝔽(k)).
        // b. If k = actualIndex, let fromValue be value.
        // c. Else, let fromValue be ? Get(O, Pk).
        let from_value = if k == actual_index {
            value
        } else {
            cx.get_index(o, k)?
        };
        // d. Perform ! CreateDataPropertyOrThrow(A, Pk, fromValue).
        create_index(cx, a, k, from_value)?;
        // e. Set k to k + 1.
    }
    // 10. Return A.
    Ok(a.value())
}

/// Array.prototype.pop ( ) (§23.1.3.22).
fn pop<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // ARRAY-DENSE-MOVE: steps 2-4 on a dense Array whose last index holds an element.
    if let Some(element) = cx.dense_pop(o) {
        return Ok(element);
    }
    // 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // 3. If len = 0, then
    if len == 0 {
        // a. Perform ? Set(O, "length", +0𝔽, true).
        cx.set(o, "length", Local::int32(0), true)?;
        // b. Return undefined.
        return Ok(Local::undefined());
    }
    // 4. Else,
    //    a. Assert: len > 0.
    //    b. Let newLen be 𝔽(len - 1).
    let new_len = len - 1;
    //    c. Let index be ! ToString(newLen). (`get_index` and `delete_index` take newLen.)
    //    d. Let element be ? Get(O, index).
    let element = cx.get_index(o, new_len)?;
    //    e. Perform ? DeletePropertyOrThrow(O, index).
    cx.delete_index(o, new_len, true)?;
    //    f. Perform ? Set(O, "length", newLen, true).
    cx.set(o, "length", Local::number(new_len as f64), true)?;
    //    g. Return element.
    Ok(element)
}

/// Array.prototype.indexOf ( searchElement [ , fromIndex ] ) (§23.1.3.17).
fn index_of<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let search_element = args.get(0);
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?;
    // 2. Let len be ? LengthOfArrayLike(O).
    let len = length_of_array_like(cx, o)?;
    // 3. If len = 0, return -1𝔽.
    if len == 0 {
        return Ok(Local::int32(-1));
    }
    // 4. Let n be ? ToIntegerOrInfinity(fromIndex).
    // 5. Assert: If fromIndex is undefined, then n is 0.
    let mut n = from_index(cx, args)?;
    // 6. If n = +∞, return -1𝔽.
    if n == f64::INFINITY {
        return Ok(Local::int32(-1));
    }
    // 7. Else if n = -∞, set n to 0.
    if n == f64::NEG_INFINITY {
        n = 0.0;
    }
    // 8. If n ≥ 0, then
    let mut k = if n >= 0.0 {
        // a. Let k be n.
        n
    } else {
        // 9. Else,
        //    a. Let k be len + n.
        //    b. If k < 0, set k to 0.
        (len as f64 + n).max(0.0)
    } as u64;
    // 10. Repeat, while k < len,
    while k < len {
        // ARRAY-DENSE-FAST: the indices of a dense Array from k on, up to a hole or an index
        // past `length` if a prototype may have an index key (HasProperty there reads it); the
        // steps below for that index.
        match cx.dense_index_of(o, search_element, k, len)? {
            DenseFind::Found(at) => return Ok(Local::number(at as f64)),
            DenseFind::Absent => return Ok(Local::int32(-1)),
            DenseFind::Stop(at) => k = at,
        }
        // The loop has no back edge and a hole runs no JS: one budget unit per index, so
        // termination stops a walk to 2^53 - 1.
        cx.poll_interrupt()?;
        // a. Let Pk be ! ToString(𝔽(k)). (`has_index` and `get_index` take k: no key for an
        //    element or a missing index.)
        // b. Let kPresent be ? HasProperty(O, Pk).
        // c. If kPresent is true, then
        if cx.has_index(o, k)? {
            // i. Let elementK be ? Get(O, Pk).
            let element_k = cx.get_index(o, k)?;
            // ii. If IsStrictlyEqual(searchElement, elementK) is true, return 𝔽(k).
            if cx.is_strictly_equal(search_element, element_k) {
                return Ok(Local::number(k as f64));
            }
        }
        // d. Set k to k + 1.
        k += 1;
    }
    // 11. Return -1𝔽.
    Ok(Local::int32(-1))
}

// ---- Array.fromAsync (M6-P1 SPEC-A) -----------------------------------------------------------
//
// The spec runs Array.fromAsync's steps as an async Abstract Closure (AsyncFunctionStart). Here
// the closure is a state machine: the state lives in one internal record, and each Await is
// PromiseResolve(%Promise%, v) plus PerformPromiseThen with a built-in closure pair over the
// record (no result capability), as the spec's Await does, so the job order is the spec's:
//
// ```text
// from_async                 capability, record; run the closure up to its first Await
//   iterable path            fa_iterate -> Await(next result) -> fa_on_next
//                            -> [mapping: Call(mapper) -> Await -> fa_on_mapped] -> fa_define
//                            -> fa_iterate ...    done: Set(A, "length"), resolve A
//   array-like path          fa_like_step -> Await(Get(arrayLike, k)) -> fa_on_like_value
//                            -> [mapping: Call(mapper) -> Await -> fa_on_like_mapped]
//                            -> fa_like_define -> fa_like_step ...
//   abrupt completion        reject; IfAbruptCloseAsyncIterator -> fa_close (AsyncIteratorClose:
//                            Await the `return` result, then reject with the kept error)
// ```
//
// A sync iterable is read through CreateAsyncFromSyncIterator (§27.1.6.1). The async-from-sync
// iterator object is never visible to JS, so its `next` and `return` steps (§27.1.6.2.1-2 and
// AsyncFromSyncIteratorContinuation, §27.1.6.4) run here on the sync iterator directly
// (`afs_next`, `afs_return`); they make the same promises and jobs.
//
// The record is an internal slot object of the class `PromiseReaction` with a null prototype,
// as `promise.rs` keeps its shared records: JS never sees it. The await closures hold it as
// their closure data and the pending promise reactions hold the closures, so every Value of the
// state lives in a traced heap cell (plan rule 8). An Await handler has no result capability,
// so it never throws: each one ends in a resolve, a reject or the next Await (a termination
// passes on).

/// The slots of a fromAsync record.
mod fa {
    /// The `[[Resolve]]` and `[[Reject]]` of the returned promise's capability.
    pub const RESOLVE: usize = 0;
    pub const REJECT: usize = 1;
    /// `mapper`: undefined when mapping is false.
    pub const MAPPER: usize = 2;
    pub const THIS_ARG: usize = 3;
    /// `A`.
    pub const A: usize = 4;
    /// `k`, a Number.
    pub const K: usize = 5;
    /// The iterable path: `[[Iterator]]`. The array-like path: `arrayLike`.
    pub const SOURCE: usize = 6;
    /// The iterable path: `[[NextMethod]]`. The array-like path: `len`, a Number.
    pub const NEXT: usize = 7;
    /// true: `SOURCE` is a sync iterator, read through the async-from-sync steps.
    pub const SYNC: usize = 8;
    /// The thrown value that an AsyncIteratorClose gives back once `return` settled.
    pub const ERROR: usize = 9;
    pub const COUNT: usize = 10;
}

fn fa_get<'s>(cx: &mut Cx<'s>, rec: Local<'s, JsObject>, i: usize) -> JsResult<Local<'s>> {
    cx.slot(rec, ObjectClass::PromiseReaction, i)
}

fn fa_set<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s, JsObject>,
    i: usize,
    v: impl Into<Local<'s>>,
) -> JsResult<()> {
    cx.set_slot(rec, ObjectClass::PromiseReaction, i, v)
}

/// A slot that holds an object (`A`, `SOURCE`).
fn fa_object<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s, JsObject>,
    i: usize,
) -> JsResult<Local<'s, JsObject>> {
    Ok(fa_get(cx, rec, i)?
        .as_object()
        .expect("a fromAsync record slot that holds an object"))
}

/// A slot that holds a Number below 2^53 (`K`, `NEXT` of the array-like path).
fn fa_index<'s>(cx: &mut Cx<'s>, rec: Local<'s, JsObject>, i: usize) -> JsResult<u64> {
    Ok(fa_get(cx, rec, i)?
        .as_number()
        .expect("a fromAsync record slot that holds a number") as u64)
}

/// The record a fromAsync closure captured.
fn fa_record<'s>(cx: &Cx<'s>, args: &Args<'s>) -> Local<'s, JsObject> {
    cx.closure_data(args.callee())
        .as_object()
        .expect("a fromAsync closure has its record")
}

/// `%Promise%` of the current realm.
fn promise_intrinsic<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    if !cx.has_intrinsic(IntrinsicId::Promise) {
        return Err(cx.not_implemented("Array.fromAsync without the Promise module"));
    }
    Ok(cx.intrinsic(IntrinsicId::Promise))
}

/// The closure returns `A`: `Call(promiseCapability.[[Resolve]], undefined, « A »)`.
fn fa_resolve<'s>(cx: &mut Cx<'s>, rec: Local<'s, JsObject>) -> JsResult<()> {
    let resolve = fa_get(cx, rec, fa::RESOLVE)?;
    let a = fa_get(cx, rec, fa::A)?;
    cx.call(resolve, Local::undefined(), &[a]).map(|_| ())
}

/// The closure throws `e`: `Call(promiseCapability.[[Reject]], undefined, « e »)`.
fn fa_reject<'s>(cx: &mut Cx<'s>, rec: Local<'s, JsObject>, e: Local<'s>) -> JsResult<()> {
    let reject = fa_get(cx, rec, fa::REJECT)?;
    cx.call(reject, Local::undefined(), &[e]).map(|_| ())
}

/// The closure ends with the throw completion `t`: reject with its value. A termination passes
/// on.
fn fa_throw<'s>(cx: &mut Cx<'s>, rec: Local<'s, JsObject>, t: Throw) -> JsResult<()> {
    let e = cx.catch_exception(t)?;
    fa_reject(cx, rec, e)
}

/// The end of a resumed step: a throw completion `r` rejects. The value of an Await handler.
fn fa_settle<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s, JsObject>,
    r: JsResult<()>,
) -> JsResult<Local<'s>> {
    if let Err(t) = r {
        fa_throw(cx, rec, t)?;
    }
    Ok(Local::undefined())
}

/// Await(v) (§6.2.3.1): `? PromiseResolve(%Promise%, v)` (a throw is the Await's throw), then
/// PerformPromiseThen(promise, on_fulfilled, on_rejected) with two built-in closures over the
/// record. The closure resumes in a job.
fn fa_await<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s, JsObject>,
    v: Local<'s>,
    on_fulfilled: HostFn,
    on_rejected: HostFn,
) -> JsResult<()> {
    let c = promise_intrinsic(cx)?;
    let p = cx.promise_resolve(c, v)?;
    let p = p.as_object().expect("PromiseResolve gives a promise");
    let f = cx.new_builtin_closure(on_fulfilled, "", 1, rec);
    let r = cx.new_builtin_closure(on_rejected, "", 1, rec);
    cx.perform_promise_then(p, f, r, None);
    Ok(())
}

/// GetMethod(V, @@name) (§7.3.10): `None` for undefined or null, a TypeError for a value that
/// is not callable; GetV throws for undefined and null.
fn get_symbol_method<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    name: WellKnownSymbol,
) -> JsResult<Option<Local<'s>>> {
    let symbol = well_known(cx, name)?;
    if v.is_undefined_or_null() {
        return Err(cx.throw_type_error("Array.fromAsync: the items are undefined or null"));
    }
    let method = cx.get_v(v, symbol)?;
    if method.is_undefined_or_null() {
        return Ok(None);
    }
    if !cx.is_callable(method) {
        let name = if name == WellKnownSymbol::ASYNC_ITERATOR {
            "asyncIterator"
        } else {
            "iterator"
        };
        let msg = format!("Array.fromAsync: items[Symbol.{name}] is not a function");
        return Err(cx.throw_type_error(&msg));
    }
    Ok(Some(method))
}

/// Array.fromAsync ( asyncItems [ , mapper [ , thisArg ] ] ) (ES2026 §23.1.2.2).
fn from_async<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let (items, mapper, this_arg) = (args.get(0), args.get(1), args.get(2));
    // 1. Let C be the this value.
    let c = this;
    // 2. Let promiseCapability be ! NewPromiseCapability(%Promise%).
    let promise = promise_intrinsic(cx)?;
    let cap = cx.new_promise_capability(promise)?;
    // 3. fromAsyncClosure captures C, mapper and thisArg (the record; C is used only before
    //    the first Await).
    let rec = cx.new_object_with_slots(Local::null(), ObjectClass::PromiseReaction, fa::COUNT);
    fa_set(cx, rec, fa::RESOLVE, cap.resolve)?;
    fa_set(cx, rec, fa::REJECT, cap.reject)?;
    fa_set(cx, rec, fa::MAPPER, mapper)?;
    fa_set(cx, rec, fa::THIS_ARG, this_arg)?;
    fa_set(cx, rec, fa::K, Local::int32(0))?;
    fa_set(cx, rec, fa::SYNC, Local::boolean(false))?;
    // 4. Perform AsyncFunctionStart(promiseCapability, fromAsyncClosure): the closure runs now,
    //    up to its first Await; a throw before it rejects.
    let r = from_async_start(cx, rec, c, items, mapper);
    fa_settle(cx, rec, r)?;
    // 5. Return promiseCapability.[[Promise]].
    Ok(cap.promise.value())
}

/// fromAsyncClosure (§23.1.2.2 step 3) up to its first Await.
fn from_async_start<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s, JsObject>,
    c: Local<'s>,
    items: Local<'s>,
    mapper: Local<'s>,
) -> JsResult<()> {
    // a. If mapper is undefined, let mapping be false.
    // b. Else, if IsCallable(mapper) is false, throw a TypeError exception; mapping is true.
    if !mapper.is_undefined() && !cx.is_callable(mapper) {
        return Err(cx.throw_type_error("Array.fromAsync: the mapper is not a function"));
    }
    // c. Let usingAsyncIterator be ? GetMethod(asyncItems, %Symbol.asyncIterator%).
    let using_async_iterator = get_symbol_method(cx, items, WellKnownSymbol::ASYNC_ITERATOR)?;
    // d. If usingAsyncIterator is undefined, then
    //    i. Let usingSyncIterator be ? GetMethod(asyncItems, %Symbol.iterator%).
    let using_sync_iterator = match using_async_iterator {
        Some(_) => None,
        None => get_symbol_method(cx, items, WellKnownSymbol::ITERATOR)?,
    };
    // e. Let iteratorRecord be undefined.
    // f. If usingAsyncIterator is not undefined, then
    //    i. Set iteratorRecord to ? GetIteratorFromMethod(asyncItems, usingAsyncIterator).
    // g. Else if usingSyncIterator is not undefined, then
    //    i. Set iteratorRecord to CreateAsyncFromSyncIterator(? GetIteratorFromMethod(
    //       asyncItems, usingSyncIterator)) (the sync record; `afs_next` and `afs_return` are
    //       the async-from-sync iterator's methods).
    let iterator_record = match (using_async_iterator, using_sync_iterator) {
        (Some(method), _) => Some((cx.get_iterator_from_method(items, method)?, false)),
        (None, Some(method)) => Some((cx.get_iterator_from_method(items, method)?, true)),
        (None, None) => None,
    };
    // h. If iteratorRecord is not undefined, then
    if let Some((iterator_record, sync)) = iterator_record {
        // i. If IsConstructor(C) is true, then let A be ? Construct(C).
        // ii. Else, let A be ! ArrayCreate(0).
        let a = if cx.is_constructor(c) {
            cx.construct(c, &[], c)?
        } else {
            array_create(cx, 0)?
        };
        fa_set(cx, rec, fa::A, a)?;
        fa_set(cx, rec, fa::SOURCE, iterator_record.iterator())?;
        fa_set(cx, rec, fa::NEXT, iterator_record.next_method())?;
        fa_set(cx, rec, fa::SYNC, Local::boolean(sync))?;
        // iii. Let k be 0. (K is 0.)
        // iv. Repeat,
        return fa_iterate(cx, rec);
    }
    // i. Else,
    //    i. NOTE: asyncItems is neither an AsyncIterable nor an Iterable so assume it is an
    //       array-like object.
    //    ii. Let arrayLike be ! ToObject(asyncItems).
    let array_like = cx.to_object(items)?;
    //    iii. Let len be ? LengthOfArrayLike(arrayLike).
    let len = length_of_array_like(cx, array_like)?;
    //    iv. If IsConstructor(C) is true, then let A be ? Construct(C, « 𝔽(len) »).
    //    v. Else, let A be ? ArrayCreate(len).
    let a = if cx.is_constructor(c) {
        cx.construct(c, &[number(len)], c)?
    } else {
        array_create(cx, len)?
    };
    fa_set(cx, rec, fa::A, a)?;
    fa_set(cx, rec, fa::SOURCE, array_like)?;
    fa_set(cx, rec, fa::NEXT, number(len))?;
    //    vi. Let k be 0. (K is 0.)
    //    vii. Repeat, while k < len,
    fa_like_step(cx, rec)
}

// ---- the iterable path (step 3.h.iv) ----

/// Steps 1-4 of one pass: the k limit, the `next` call and the Await of its result.
fn fa_iterate<'s>(cx: &mut Cx<'s>, rec: Local<'s, JsObject>) -> JsResult<()> {
    let k = fa_index(cx, rec, fa::K)?;
    // 1. If k ≥ 2^53 - 1, then
    //    a. Let error be ThrowCompletion(a newly created TypeError object).
    //    b. Return ? AsyncIteratorClose(iteratorRecord, error).
    if k >= MAX_SAFE_INTEGER {
        let t = cx.throw_type_error("Array.fromAsync: too many items");
        return fa_close_throw(cx, rec, t);
    }
    // 2. Let Pk be ! ToString(𝔽(k)). (`create_index` takes k.)
    // 3. Let nextResult be ? Call(iteratorRecord.[[NextMethod]], iteratorRecord.[[Iterator]]).
    let next_result = if fa_get(cx, rec, fa::SYNC)?.as_bool() == Some(true) {
        afs_next(cx, rec)?
    } else {
        let next = fa_get(cx, rec, fa::NEXT)?;
        let iterator = fa_get(cx, rec, fa::SOURCE)?;
        cx.call(next, iterator, &[])?
    };
    // 4. Set nextResult to ? Await(nextResult).
    fa_await(cx, rec, next_result, fa_on_next, fa_on_rejected)
}

/// Resumes step 4 with the awaited next result.
fn fa_on_next<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = fa_record(cx, &args);
    let r = fa_next_result(cx, rec, args.get(0));
    fa_settle(cx, rec, r)
}

/// Steps 5-10 of one pass.
fn fa_next_result<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s, JsObject>,
    next_result: Local<'s>,
) -> JsResult<()> {
    // 5. If nextResult is not an Object, throw a TypeError exception.
    let Some(next_result) = next_result.as_object() else {
        return Err(cx.throw_type_error("Array.fromAsync: the iterator result is not an object"));
    };
    // 6. Let done be ? IteratorComplete(nextResult).
    let done = cx.get(next_result, "done")?;
    // 7. If done is true, then
    if cx.to_boolean(done) {
        // a. Perform ? Set(A, "length", 𝔽(k), true).
        let a = fa_object(cx, rec, fa::A)?;
        let k = fa_index(cx, rec, fa::K)?;
        set_length(cx, a, k)?;
        // b. Return Completion Record { [[Type]]: return, [[Value]]: A, [[Target]]: empty }.
        return fa_resolve(cx, rec);
    }
    // 8. Let nextValue be ? IteratorValue(nextResult).
    let next_value = cx.get(next_result, "value")?;
    // 9. If mapping is true, then
    let mapper = fa_get(cx, rec, fa::MAPPER)?;
    if !mapper.is_undefined() {
        // a. Let mappedValue be Completion(Call(mapper, thisArg, « nextValue, 𝔽(k) »)).
        // b. IfAbruptCloseAsyncIterator(mappedValue, iteratorRecord).
        let this_arg = fa_get(cx, rec, fa::THIS_ARG)?;
        let k = fa_index(cx, rec, fa::K)?;
        let mapped = match cx.call(mapper, this_arg, &[next_value, number(k)]) {
            Ok(v) => v,
            Err(t) => return fa_close_throw(cx, rec, t),
        };
        // c. Set mappedValue to Completion(Await(mappedValue)).
        // d. IfAbruptCloseAsyncIterator(mappedValue, iteratorRecord).
        if let Err(t) = fa_await(cx, rec, mapped, fa_on_mapped, fa_on_mapped_rejected) {
            return fa_close_throw(cx, rec, t);
        }
        return Ok(());
    }
    // 10. Else, let mappedValue be nextValue.
    fa_define(cx, rec, next_value)
}

/// Resumes step 9.c with the awaited mapped value.
fn fa_on_mapped<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = fa_record(cx, &args);
    let r = fa_define(cx, rec, args.get(0));
    fa_settle(cx, rec, r)
}

/// Resumes step 9.c with a throw completion: 9.d IfAbruptCloseAsyncIterator.
fn fa_on_mapped_rejected<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = fa_record(cx, &args);
    let r = fa_close(cx, rec, args.get(0));
    fa_settle(cx, rec, r)
}

/// Steps 11-13 of one pass, then the next pass.
fn fa_define<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s, JsObject>,
    mapped_value: Local<'s>,
) -> JsResult<()> {
    let a = fa_object(cx, rec, fa::A)?;
    let k = fa_index(cx, rec, fa::K)?;
    // 11. Let defineStatus be Completion(CreateDataPropertyOrThrow(A, Pk, mappedValue)).
    // 12. If defineStatus is an abrupt completion, return ? AsyncIteratorClose(iteratorRecord,
    //     defineStatus).
    if let Err(t) = create_index(cx, a, k, mapped_value) {
        return fa_close_throw(cx, rec, t);
    }
    // 13. Set k to k + 1.
    fa_set(cx, rec, fa::K, number(k + 1))?;
    fa_iterate(cx, rec)
}

/// A rejected Await whose throw is the closure's (no iterator close): reject.
fn fa_on_rejected<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = fa_record(cx, &args);
    let r = fa_reject(cx, rec, args.get(0));
    fa_settle(cx, rec, r)
}

/// AsyncIteratorClose(iteratorRecord, completion) (§7.4.13) for the throw completion `t`.
fn fa_close_throw<'s>(cx: &mut Cx<'s>, rec: Local<'s, JsObject>, t: Throw) -> JsResult<()> {
    let e = cx.catch_exception(t)?;
    fa_close(cx, rec, e)
}

/// AsyncIteratorClose(iteratorRecord, ThrowCompletion(e)) (§7.4.13): the completion is a throw
/// in every fromAsync use, so the result is always `e`; only the `return` call and the Await
/// of its result are observable, and the rejection waits for that Await.
fn fa_close<'s>(cx: &mut Cx<'s>, rec: Local<'s, JsObject>, e: Local<'s>) -> JsResult<()> {
    fa_set(cx, rec, fa::ERROR, e)?;
    // 3. Let innerResult be Completion(GetMethod(iterator, "return")).
    // 4. If innerResult is a normal completion, then
    //    a. Let return be innerResult.[[Value]].
    //    b. If return is undefined, return ? completion.
    //    c. Set innerResult to Completion(Call(return, iterator)).
    // (The async-from-sync iterator always has `return`: `afs_return` is its call.)
    let inner = if fa_get(cx, rec, fa::SYNC)?.as_bool() == Some(true) {
        afs_return(cx, rec).map(Some)
    } else {
        let iterator = fa_object(cx, rec, fa::SOURCE)?;
        call_return_method(cx, iterator)
    };
    match inner {
        //    d. If innerResult is a normal completion, set innerResult to
        //       Completion(Await(innerResult.[[Value]])).
        Ok(Some(result)) => match fa_await(cx, rec, result, fa_on_closed, fa_on_closed) {
            Ok(()) => return Ok(()),
            Err(t) => {
                cx.catch_exception(t)?;
            }
        },
        Ok(None) => {}
        Err(t) => {
            cx.catch_exception(t)?;
        }
    }
    // 5. If completion is a throw completion, return ? completion.
    fa_reject(cx, rec, e)
}

/// GetMethod(iterator, "return") and its call: `None` when the method is undefined or null.
fn call_return_method<'s>(
    cx: &mut Cx<'s>,
    iterator: Local<'s, JsObject>,
) -> JsResult<Option<Local<'s>>> {
    let method = cx.get(iterator, "return")?;
    if method.is_undefined_or_null() {
        return Ok(None);
    }
    if !cx.is_callable(method) {
        return Err(cx.throw_type_error("The iterator's 'return' is not a function"));
    }
    cx.call(method, iterator, &[]).map(Some)
}

/// Resumes AsyncIteratorClose step 4.d (fulfilled or rejected): 5. the completion is a throw,
/// so reject with the kept error.
fn fa_on_closed<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = fa_record(cx, &args);
    let r = fa_get(cx, rec, fa::ERROR).and_then(|e| fa_reject(cx, rec, e));
    fa_settle(cx, rec, r)
}

// ---- the array-like path (step 3.i.vii) ----

/// Steps vii.1-3 (or viii-ix once k = len).
fn fa_like_step<'s>(cx: &mut Cx<'s>, rec: Local<'s, JsObject>) -> JsResult<()> {
    let k = fa_index(cx, rec, fa::K)?;
    let len = fa_index(cx, rec, fa::NEXT)?;
    if k < len {
        // 1. Let Pk be ! ToString(𝔽(k)).
        // 2. Let kValue be ? Get(arrayLike, Pk).
        let array_like = fa_object(cx, rec, fa::SOURCE)?;
        let k_value = cx.get_index(array_like, k)?;
        // 3. Set kValue to ? Await(kValue).
        return fa_await(cx, rec, k_value, fa_on_like_value, fa_on_rejected);
    }
    // viii. Perform ? Set(A, "length", 𝔽(len), true).
    let a = fa_object(cx, rec, fa::A)?;
    set_length(cx, a, len)?;
    // ix. Return Completion Record { [[Type]]: return, [[Value]]: A, [[Target]]: empty }.
    fa_resolve(cx, rec)
}

/// Resumes step vii.3 with the awaited kValue: steps 4-5.
fn fa_on_like_value<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = fa_record(cx, &args);
    let k_value = args.get(0);
    let r = (|| {
        let mapper = fa_get(cx, rec, fa::MAPPER)?;
        // 4. If mapping is true, then
        if !mapper.is_undefined() {
            // a. Let mappedValue be ? Call(mapper, thisArg, « kValue, 𝔽(k) »).
            let this_arg = fa_get(cx, rec, fa::THIS_ARG)?;
            let k = fa_index(cx, rec, fa::K)?;
            let mapped = cx.call(mapper, this_arg, &[k_value, number(k)])?;
            // b. Set mappedValue to ? Await(mappedValue).
            return fa_await(cx, rec, mapped, fa_on_like_mapped, fa_on_rejected);
        }
        // 5. Else, let mappedValue be kValue.
        fa_like_define(cx, rec, k_value)
    })();
    fa_settle(cx, rec, r)
}

/// Resumes step vii.4.b with the awaited mapped value.
fn fa_on_like_mapped<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let rec = fa_record(cx, &args);
    let r = fa_like_define(cx, rec, args.get(0));
    fa_settle(cx, rec, r)
}

/// Steps vii.6-7, then the next pass.
fn fa_like_define<'s>(
    cx: &mut Cx<'s>,
    rec: Local<'s, JsObject>,
    mapped_value: Local<'s>,
) -> JsResult<()> {
    let a = fa_object(cx, rec, fa::A)?;
    let k = fa_index(cx, rec, fa::K)?;
    // 6. Perform ? CreateDataPropertyOrThrow(A, Pk, mappedValue).
    create_index(cx, a, k, mapped_value)?;
    // 7. Set k to k + 1.
    fa_set(cx, rec, fa::K, number(k + 1))?;
    fa_like_step(cx, rec)
}

// ---- the async-from-sync iterator steps (§27.1.6) ----

/// Rejects the capability with the throw completion `t` (IfAbruptRejectPromise).
fn afs_reject<'s>(cx: &mut Cx<'s>, cap: PromiseCapability<'s>, t: Throw) -> JsResult<Local<'s>> {
    let e = cx.catch_exception(t)?;
    cx.call(cap.reject, Local::undefined(), &[e])?;
    Ok(cap.promise.value())
}

/// `%AsyncFromSyncIteratorPrototype%.next()` (§27.1.6.2.1) with no value, as fromAsync calls
/// it: a promise for the next `{ value, done }` of the sync iterator.
fn afs_next<'s>(cx: &mut Cx<'s>, rec: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    // 3. Let promiseCapability be ! NewPromiseCapability(%Promise%).
    let promise = promise_intrinsic(cx)?;
    let cap = cx.new_promise_capability(promise)?;
    // 4. Let syncIteratorRecord be O.[[SyncIteratorRecord]].
    let iterator = fa_object(cx, rec, fa::SOURCE)?;
    let next = fa_get(cx, rec, fa::NEXT)?;
    // 5-6. Let result be Completion(IteratorNext(syncIteratorRecord)) (no value);
    //      IfAbruptRejectPromise(result, promiseCapability).
    let result = match cx.call(next, iterator, &[]) {
        Ok(r) => r,
        Err(t) => return afs_reject(cx, cap, t),
    };
    let Some(result) = result.as_object() else {
        let t = cx.throw_type_error("The iterator result is not an object");
        return afs_reject(cx, cap, t);
    };
    // 7. Return AsyncFromSyncIteratorContinuation(result, promiseCapability,
    //    syncIteratorRecord, true).
    afs_continuation(cx, result, cap, iterator, true)
}

/// `%AsyncFromSyncIteratorPrototype%.return()` (§27.1.6.2.2) with no value, as
/// AsyncIteratorClose calls it.
fn afs_return<'s>(cx: &mut Cx<'s>, rec: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    // 2. Let promiseCapability be ! NewPromiseCapability(%Promise%).
    let promise = promise_intrinsic(cx)?;
    let cap = cx.new_promise_capability(promise)?;
    // 3-4. Let syncIterator be syncIteratorRecord.[[Iterator]].
    let iterator = fa_object(cx, rec, fa::SOURCE)?;
    // 5-6. Let return be Completion(GetMethod(syncIterator, "return"));
    //      IfAbruptRejectPromise(return, promiseCapability).
    let method = match cx.get(iterator, "return") {
        Ok(m) => m,
        Err(t) => return afs_reject(cx, cap, t),
    };
    // 7. If return is undefined, then
    if method.is_undefined_or_null() {
        // a. Let iteratorResult be CreateIteratorResultObject(undefined, true).
        let result = cx.create_iterator_result(Local::undefined(), true).value();
        // b. Perform ! Call(promiseCapability.[[Resolve]], undefined, « iteratorResult »).
        cx.call(cap.resolve, Local::undefined(), &[result])?;
        // c. Return promiseCapability.[[Promise]].
        return Ok(cap.promise.value());
    }
    if !cx.is_callable(method) {
        let t = cx.throw_type_error("The iterator's 'return' is not a function");
        return afs_reject(cx, cap, t);
    }
    // 8-9. Let result be Completion(Call(return, syncIterator)) (no value);
    //      IfAbruptRejectPromise(result, promiseCapability).
    let result = match cx.call(method, iterator, &[]) {
        Ok(r) => r,
        Err(t) => return afs_reject(cx, cap, t),
    };
    // 10. If result is not an Object, then reject with a TypeError.
    let Some(result) = result.as_object() else {
        let t = cx.throw_type_error("The iterator result is not an object");
        return afs_reject(cx, cap, t);
    };
    // 11. Return AsyncFromSyncIteratorContinuation(result, promiseCapability,
    //     syncIteratorRecord, false).
    afs_continuation(cx, result, cap, iterator, false)
}

/// AsyncFromSyncIteratorContinuation(result, promiseCapability, syncIteratorRecord,
/// closeOnRejection) (§27.1.6.4).
fn afs_continuation<'s>(
    cx: &mut Cx<'s>,
    result: Local<'s, JsObject>,
    cap: PromiseCapability<'s>,
    iterator: Local<'s, JsObject>,
    close_on_rejection: bool,
) -> JsResult<Local<'s>> {
    // 1-3. Let done be Completion(IteratorComplete(result)); IfAbruptRejectPromise.
    let done = match cx.get(result, "done") {
        Ok(d) => cx.to_boolean(d),
        Err(t) => return afs_reject(cx, cap, t),
    };
    // 4-5. Let value be Completion(IteratorValue(result)); IfAbruptRejectPromise.
    let value = match cx.get(result, "value") {
        Ok(v) => v,
        Err(t) => return afs_reject(cx, cap, t),
    };
    // 6. Let valueWrapper be Completion(PromiseResolve(%Promise%, value)).
    let promise = promise_intrinsic(cx)?;
    let value_wrapper = match cx.promise_resolve(promise, value) {
        Ok(w) => w.as_object().expect("PromiseResolve gives a promise"),
        Err(t) => {
            // 7. If valueWrapper is an abrupt completion, done is false, and closeOnRejection
            //    is true, then set valueWrapper to Completion(IteratorClose(syncIteratorRecord,
            //    valueWrapper)) (the throw stays).
            let e = cx.catch_exception(t)?;
            if !done && close_on_rejection {
                sync_close_quietly(cx, iterator)?;
            }
            // 8. IfAbruptRejectPromise(valueWrapper, promiseCapability).
            cx.call(cap.reject, Local::undefined(), &[e])?;
            return Ok(cap.promise.value());
        }
    };
    // 9-11. onFulfilled: unwrap(v) = CreateIteratorResultObject(v, done) (length 1, name "").
    let on_fulfilled = cx.new_builtin_closure(afs_unwrap, "", 1, Local::boolean(done));
    // 12-13. If done is true, or if closeOnRejection is false, then onRejected is undefined;
    //        else closeIterator(error): IteratorClose(syncIteratorRecord, ThrowCompletion(error)).
    let on_rejected: Local<'s> = if done || !close_on_rejection {
        Local::undefined()
    } else {
        cx.new_builtin_closure(afs_close_iterator, "", 1, iterator)
            .into()
    };
    // 14. Perform PerformPromiseThen(valueWrapper, onFulfilled, onRejected, promiseCapability).
    cx.perform_promise_then(value_wrapper, on_fulfilled, on_rejected, Some(cap));
    // 15. Return promiseCapability.[[Promise]].
    Ok(cap.promise.value())
}

/// unwrap (§27.1.6.4 step 9): CreateIteratorResultObject(v, done).
fn afs_unwrap<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let done = cx.closure_data(args.callee()).as_bool() == Some(true);
    Ok(cx.create_iterator_result(args.get(0), done).value())
}

/// closeIterator (§27.1.6.4 step 13.a): IteratorClose(syncIteratorRecord,
/// ThrowCompletion(error)), which gives the throw back.
fn afs_close_iterator<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let iterator = cx
        .closure_data(args.callee())
        .as_object()
        .expect("closeIterator has the sync iterator");
    let error = args.get(0);
    sync_close_quietly(cx, iterator)?;
    Err(cx.throw(error))
}

/// IteratorClose(iteratorRecord, completion) (§7.4.11) of a sync iterator for a throw
/// completion: whatever `return` does is dropped (the caller keeps its throw); a termination
/// passes on.
fn sync_close_quietly<'s>(cx: &mut Cx<'s>, iterator: Local<'s, JsObject>) -> JsResult<()> {
    if let Err(t) = call_return_method(cx, iterator) {
        cx.catch_exception(t)?;
    }
    Ok(())
}

/// Array.prototype.slice, at the file end: no line above moves.
fn slice<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    slice_steps(cx, this, args.get(0), args.get(1))
}

/// `list.slice()` with the steps of the builtin, also after a program has replaced the method: for modules of a
/// host that are written in Rust. Runs JS. GC point.
#[inline(never)]
pub fn slice_all<'s>(cx: &mut Cx<'s>, list: Local<'s>) -> JsResult<Local<'s>> {
    slice_steps(cx, list, Local::undefined(), Local::undefined())
}

#[cfg(test)]
mod tests {
    use ep9_frontend::{CompileOptions, SourceOpts, Strictness, compile};
    use ep9_heap::HeapConfig;
    use ep9_vm::{Isolate, IsolateConfig};

    fn run_unit(iso: &mut Isolate, expr: &str) -> String {
        let src = format!("globalThis.__r = ({expr});");
        let unit = compile(
            &src,
            SourceOpts::script(Strictness::Sloppy),
            CompileOptions::default(),
        )
        .expect("script compiles");
        iso.with_cx(|cx| {
            cx.run_script(unit, "array_test.js")?;
            let global = cx.global();
            let key = cx.new_string("__r")?;
            let v = cx.get(global, key)?;
            cx.to_rust_string(v)
        })
        .unwrap_or_else(|e| panic!("script threw: {}", e.message))
    }

    #[test]
    fn array_from_throwing_second_getter_does_not_preallocate_full_length() {
        let mut iso = Isolate::new(IsolateConfig {
            builtins: Some(&crate::TABLE),
            heap: HeapConfig {
                max_heap_bytes: 32 << 20,
                ..HeapConfig::default()
            },
            ..IsolateConfig::default()
        })
        .expect("isolate");
        // Warm up script compilation/intrinsics so the measurement isolates `Array.from`.
        assert_eq!(run_unit(&mut iso, "Array.from([1, 2]).length"), "2");
        let before = iso.gc_stats().allocated_bytes;
        let got = run_unit(
            &mut iso,
            "(() => {\
                const src = {\
                    length: 1000000,\
                    get 0() { return 1; },\
                    get 1() { throw new RangeError('boom'); }\
                };\
                try { Array.from(src); return 'ok'; } catch (e) { return e.name + ':' + e.message; }\
            })()",
        );
        let after = iso.gc_stats().allocated_bytes;
        assert_eq!(got, "RangeError:boom");
        // A 65,536-slot pre-allocation would consume > 512 KiB on the first write; growing from 4
        // slots uses well under 64 KiB total for the whole script call.
        assert!(
            after.saturating_sub(before) < 64 * 1024,
            "Array.from allocated {} bytes before second getter threw",
            after.saturating_sub(before)
        );
    }
}
