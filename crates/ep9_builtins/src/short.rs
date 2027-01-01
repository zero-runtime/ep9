//! The short forms that this crate writes on the ABI (`ep9_vm` `leaf::Short`): the common case of a builtin
//! for a call with at most two arguments, run with no host frame.
//!
//! ```text
//!  a.slice(1) ─> the form ─ Some(v) ───────────────> v
//!                         └ None (nothing is done) ─> the builtin with all its steps
//! ```
//!
//! | Rule | Why |
//! |---|---|
//! | a form gives the result of the builtin, or `None` before anything changes that JS can see | the builtin then runs every step |
//! | it runs no JS and throws nothing: the types are tested first, and nothing is converted | no frame is there for a stack text or a handler |
//! | it polls nowhere: `Cx::has_units` first, for a function that takes interrupt units | a poll reads the top frame |
//!
//! `leaves.rs` has the marks: which builtin has which form, and for which argument counts. A missing argument
//! is undefined here, so a builtin that tells the two apart has a form for one count only, or one that reads
//! its arguments as a list.

use ep9_vm::abi::JsObject;
use ep9_vm::{Cx, IntrinsicId, Local, ObjectClass, TypedFind};

use crate::{array, typed_array};

/// The result of a form.
type Answer<'s> = Option<Local<'s>>;

/// The index of an argument that is an int32 or undefined (`missing`): from the end if it is negative, and
/// in 0..=`len`.
#[inline(always)]
fn index(v: Local<'_>, len: u64, missing: u64) -> Option<u64> {
    if v.is_undefined() {
        return Some(missing);
    }
    let i = i64::from(v.as_int32()?);
    Some(if i < 0 {
        len.saturating_sub(i.unsigned_abs())
    } else {
        len.min(i as u64)
    })
}

fn number<'s>(n: u64) -> Local<'s> {
    Local::number(n as f64)
}

// ---- Array (§23.1) ---------------------------------------------------------------------------

/// The receiver as an Array with its `length`.
#[inline(always)]
fn an_array<'s>(cx: &Cx<'s>, this: Local<'s>) -> Option<(Local<'s, JsObject>, u64)> {
    let o = this.as_object()?;
    Some((o, cx.array_length(o)?))
}

/// Array.prototype.slice ( start, end ).
pub(crate) fn array_slice<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    a: Local<'s>,
    b: Local<'s>,
) -> Answer<'s> {
    let (o, len) = an_array(cx, this)?;
    let from = index(a, len, 0)?;
    let count = index(b, len, len)?.saturating_sub(from);
    if let Some(a) = cx.dense_run(o, from, count, array::SPECIES) {
        return Some(a.value());
    }
    if !cx.has_units(count) {
        return None;
    }
    cx.dense_slice(o, from, count, array::SPECIES)
        .ok()?
        .map(|a| a.value())
}

/// Array.prototype.concat ( ...items ).
pub(crate) fn array_concat<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    items: &[Local<'s>],
) -> Answer<'s> {
    let (o, mut units) = an_array(cx, this)?;
    for v in items {
        units += v.as_object().and_then(|o| cx.array_length(o)).unwrap_or(1);
    }
    if !cx.has_units(units) {
        return None;
    }
    cx.dense_concat_list(o, items, array::SPECIES)
        .ok()?
        .map(|a| a.value())
}

/// The start and the count that `splice` and `toSpliced` take out, and the items that they put there.
#[inline(always)]
fn splice_range<'a, 's>(args: &'a [Local<'s>], len: u64) -> Option<(u64, u64, &'a [Local<'s>])> {
    let from = index(*args.first()?, len, 0)?;
    Some(match args {
        [_, count, items @ ..] => {
            let count = u64::try_from(count.as_int32()?).unwrap_or(0);
            (from, count.min(len - from), items)
        }
        _ => (from, len - from, &[]),
    })
}

/// Array.prototype.splice ( start, deleteCount, ...items ).
pub(crate) fn array_splice<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: &[Local<'s>]) -> Answer<'s> {
    let (o, len) = an_array(cx, this)?;
    let (from, count, items) = splice_range(args, len)?;
    // (one unit for each element that goes out, and one for each that moves or comes in: a change near the start
    // moves few, and `dense_replace_run` counts them)
    let moves = len - from + items.len() as u64;
    let more = count.saturating_sub(items.len() as u64);
    let gone = match cx.dense_run(o, from, count, array::SPECIES) {
        Some(gone) => gone,
        None if !cx.has_units(moves + count) => return None,
        None => cx.dense_slice(o, from, count, array::SPECIES).ok()??,
    };
    // (the slice before it changed nothing that JS can see)
    if cx.dense_replace_run(o, from, count, items, more).is_none() {
        if !cx.has_units(moves) {
            return None;
        }
        cx.dense_replace_list(o, from, count, items).ok()??;
    }
    Some(gone.value())
}

/// Array.prototype.toSpliced ( start, skipCount, ...items ).
pub(crate) fn array_to_spliced<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &[Local<'s>],
) -> Answer<'s> {
    let (o, len) = an_array(cx, this)?;
    let (from, count, items) = splice_range(args, len)?;
    if !cx.has_units(len) {
        return None;
    }
    let tail = (from + count, len - from - count);
    if let Some(a) = cx.dense_run_with(o, from, items, tail, false) {
        return Some(a.value());
    }
    cx.dense_rebuild(o, from, items.iter().copied(), tail, false)
        .ok()?
        .map(|a| a.value())
}

/// Array.prototype.reverse ( ) of an Array with no hole that a prototype may fill.
pub(crate) fn array_reverse<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _: Local<'s>,
    _: Local<'s>,
) -> Answer<'s> {
    cx.dense_reverse_all(this.as_object()?).then_some(this)
}

/// Array.prototype.shift ( ) of an Array with no hole that a prototype may fill.
pub(crate) fn array_shift<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _: Local<'s>,
    _: Local<'s>,
) -> Answer<'s> {
    if let Some(first) = cx.dense_shift_run(this) {
        return Some(first);
    }
    let len = cx.dense_length(this)?;
    if !cx.has_units(len) {
        return None;
    }
    match cx.dense_shift(this.as_object()?).ok()?? {
        ep9_vm::DenseShift::Done(first) => Some(first),
        ep9_vm::DenseShift::Stop { .. } => unreachable!("a packed Array and enough units"),
    }
}

/// Array.prototype.unshift ( item ).
pub(crate) fn array_unshift<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    item: Local<'s>,
    _: Local<'s>,
) -> Answer<'s> {
    let (o, len) = an_array(cx, this)?;
    if let Some(n) = cx.dense_replace_run(o, 0, 0, &[item], 0) {
        return Some(number(n));
    }
    if !cx.has_units(len) {
        return None;
    }
    cx.dense_replace_one(o, 0, 0, Some(item)).ok()?.map(number)
}

/// Array.from ( items ) of an Array, a Set, a Map, an iterator of the last two, a TypedArray or a string that
/// iterates as it was made.
pub(crate) fn array_from<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    items: Local<'s>,
    map: Local<'s>,
) -> Answer<'s> {
    if !map.is_undefined() || !cx.is_intrinsic(this, IntrinsicId::Array) {
        return None;
    }
    let Some((o, len)) = an_array(cx, items) else {
        return array_from_walk(cx, items);
    };
    if !cx.has_units(len) || !cx.iterates_as_made(items) {
        return None;
    }
    if let Some(a) = cx.dense_list(o).ok()? {
        return Some(a.value());
    }
    cx.dense_rebuild(o, len, core::iter::empty(), (0, 0), false)
        .ok()?
        .map(|a| a.value())
}

/// [`array_from`] of the others: a function of its own, so that an Array pays nothing for it.
#[inline(never)]
fn array_from_walk<'s>(cx: &mut Cx<'s>, items: Local<'s>) -> Answer<'s> {
    let walk = cx.walk(items, &crate::collections::WALK)?;
    let len = cx.walk_count(&walk);
    // (a step for each value, and the one that finds the end)
    if !cx.has_units(len + 1) {
        return None;
    }
    cx.walk_to_array(walk).ok().map(|a| a.value())
}

/// Array.prototype.with ( index, value ).
pub(crate) fn array_with<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    i: Local<'s>,
    v: Local<'s>,
) -> Answer<'s> {
    let (o, len) = an_array(cx, this)?;
    let i = i64::from(i.as_int32()?);
    let at = if i < 0 {
        len.checked_sub(i.unsigned_abs())?
    } else {
        i as u64
    };
    if at >= len || !cx.has_units(len) {
        return None;
    }
    let tail = (at + 1, len - at - 1);
    if let Some(a) = cx.dense_run_with(o, at, &[v], tail, false) {
        return Some(a.value());
    }
    cx.dense_rebuild(o, at, core::iter::once(v), tail, false)
        .ok()?
        .map(|a| a.value())
}

/// Array.prototype.toReversed ( ).
pub(crate) fn array_to_reversed<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _: Local<'s>,
    _: Local<'s>,
) -> Answer<'s> {
    let (o, len) = an_array(cx, this)?;
    if !cx.has_units(len) {
        return None;
    }
    if let Some(a) = cx.dense_run_with(o, len, &[], (0, 0), true) {
        return Some(a.value());
    }
    cx.dense_rebuild(o, len, core::iter::empty(), (0, 0), true)
        .ok()?
        .map(|a| a.value())
}

// ---- Object (§20.1), Function (§20.2) ----------------------------------------------------------

/// Object.create ( O ).
pub(crate) fn object_create<'s>(
    cx: &mut Cx<'s>,
    _: Local<'s>,
    proto: Local<'s>,
    more: Local<'s>,
) -> Answer<'s> {
    if !more.is_undefined() || !(proto.is_object() || proto.is_null()) {
        return None;
    }
    Some(cx.new_object_with_proto(proto).value())
}

/// Object.isFrozen ( O ) and Object.isSealed ( O ): false for an extensible object, true for no object.
pub(crate) fn object_is_closed<'s>(
    cx: &mut Cx<'s>,
    _: Local<'s>,
    o: Local<'s>,
    _: Local<'s>,
) -> Answer<'s> {
    if !o.is_object() {
        return Some(Local::boolean(true));
    }
    (cx.is_quiet_object(o) && cx.is_extensible(o.as_object()?).ok()?).then(|| Local::boolean(false))
}

/// Whether `key` is a property key that no conversion is needed for.
#[inline(always)]
fn is_key(key: Local<'_>) -> bool {
    key.is_string() || key.is_symbol() || key.as_int32().is_some_and(|i| i >= 0)
}

/// Object.getOwnPropertyDescriptor ( O, P ).
pub(crate) fn object_descriptor<'s>(
    cx: &mut Cx<'s>,
    _: Local<'s>,
    o: Local<'s>,
    key: Local<'s>,
) -> Answer<'s> {
    if !cx.is_quiet_object(o) || !is_key(key) {
        return None;
    }
    let key = cx.to_property_key(key).ok()?;
    let desc = cx.get_own_property(o.as_object()?, key).ok()?;
    cx.from_property_descriptor(desc).ok()
}

/// Object.prototype.propertyIsEnumerable ( V ).
pub(crate) fn object_is_enumerable<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    key: Local<'s>,
    _: Local<'s>,
) -> Answer<'s> {
    if !cx.is_quiet_object(this) || !is_key(key) {
        return None;
    }
    let key = cx.to_property_key(key).ok()?;
    let desc = cx.get_own_property(this.as_object()?, key).ok()?;
    Some(Local::boolean(
        desc.is_some_and(|d| d.enumerable == Some(true)),
    ))
}

/// Function.prototype.bind ( thisArg ).
pub(crate) fn function_bind<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    to: Local<'s>,
    _: Local<'s>,
) -> Answer<'s> {
    Some(cx.bind_plain_this(this.as_function()?, to)?.value())
}

// ---- Date (§21.4) --------------------------------------------------------------------------------

/// Date.now ( ).
pub(crate) fn date_now<'s>(
    cx: &mut Cx<'s>,
    _: Local<'s>,
    _: Local<'s>,
    _: Local<'s>,
) -> Answer<'s> {
    Some(Local::number(crate::date::now_ms(cx)))
}

/// Date.UTC ( year, month, ... ).
pub(crate) fn date_utc<'s>(_: &mut Cx<'s>, _: Local<'s>, args: &[Local<'s>]) -> Answer<'s> {
    crate::date::utc_short(args)
}

/// The setters of a Date (§21.4.4.20-34) with Numbers.
macro_rules! date_setters {
    ($($name:ident = $which:ident, $local:literal;)*) => {$(
        pub(crate) fn $name<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: &[Local<'s>]) -> Answer<'s> {
            crate::date::set_short(cx, this, args, crate::date::Set::$which, $local)
        }
    )*};
}
date_setters! {
    set_date = Date, true;
    set_full_year = FullYear, true;
    set_hours = Hours, true;
    set_milliseconds = Ms, true;
    set_minutes = Minutes, true;
    set_month = Month, true;
    set_seconds = Seconds, true;
    set_utc_date = Date, false;
    set_utc_full_year = FullYear, false;
    set_utc_hours = Hours, false;
    set_utc_milliseconds = Ms, false;
    set_utc_minutes = Minutes, false;
    set_utc_month = Month, false;
    set_utc_seconds = Seconds, false;
}

// ---- RegExp (§22.2) ------------------------------------------------------------------------------

/// get RegExp.prototype.source: the text itself, when nothing in it is escaped.
pub(crate) fn regexp_source<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _: Local<'s>,
    _: Local<'s>,
) -> Answer<'s> {
    crate::regexp::plain_source(cx, this)
}

/// get RegExp.prototype.flags of an unmodified RegExp.
pub(crate) fn regexp_flags<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _: Local<'s>,
    _: Local<'s>,
) -> Answer<'s> {
    crate::regexp::plain_flags(cx, this)
}

// ---- TypedArray, ArrayBuffer (§23.2, §25.1) --------------------------------------------------------

/// The receiver as a TypedArray that is in bounds, with its length.
#[inline(always)]
fn a_view<'s>(cx: &mut Cx<'s>, this: Local<'s>) -> Option<(Local<'s, JsObject>, u64)> {
    cx.typed_array_element(this)?;
    let len = cx.typed_array_length(this).ok()??;
    Some((this.as_object()?, len))
}

/// The most elements of a form that writes them.
const MOST: u64 = 1 << 12;

/// %TypedArray%.prototype.slice ( start, end ).
pub(crate) fn typed_slice<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    a: Local<'s>,
    b: Local<'s>,
) -> Answer<'s> {
    let (o, len) = a_view(cx, this)?;
    let from = index(a, len, 0)?;
    let count = index(b, len, len)?.saturating_sub(from);
    if count > MOST {
        return None;
    }
    typed_array::slice_plain(cx, o, from, count).map(|a| a.value())
}

/// %TypedArray%.prototype.with ( index, value ).
pub(crate) fn typed_with<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    i: Local<'s>,
    v: Local<'s>,
) -> Answer<'s> {
    let i = i.as_int32()?;
    typed_array::with_plain(cx, this, i, v, MOST).map(|a| a.value())
}

/// %TypedArray%.prototype.subarray ( start, end ) of a view with a fixed length.
pub(crate) fn typed_subarray<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    a: Local<'s>,
    b: Local<'s>,
) -> Answer<'s> {
    let (o, len) = a_view(cx, this)?;
    cx.typed_array_fixed_length(o).ok()??;
    let from = index(a, len, 0)?;
    let count = index(b, len, len)?.saturating_sub(from);
    typed_array::part_of(cx, o, from, count).map(|a| a.value())
}

/// %TypedArray%.from ( items ) of a short Array of values that convert with no JS and no error.
pub(crate) fn typed_from<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    items: Local<'s>,
    map: Local<'s>,
) -> Answer<'s> {
    if !map.is_undefined() {
        return None;
    }
    typed_array::from_numbers(cx, this, items).map(|a| a.value())
}

/// %TypedArray%.of ( ...items ) with Numbers.
pub(crate) fn typed_of<'s>(cx: &mut Cx<'s>, this: Local<'s>, items: &[Local<'s>]) -> Answer<'s> {
    typed_array::of_numbers(cx, this, items).map(|a| a.value())
}

/// %TypedArray%.prototype.set ( source ) for a source that fits: a TypedArray of the same type, or a short Array
/// of values that convert with no JS and no error ([`typed_array::store_list`]).
pub(crate) fn typed_set<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    source: Local<'s>,
    to: Local<'s>,
) -> Answer<'s> {
    let (_, len) = a_view(cx, this)?;
    let to = u64::try_from(if to.is_undefined() { 0 } else { to.as_int32()? }).ok()?;
    if let Some((source, n)) = an_array(cx, source) {
        if n > typed_array::AT_ONCE || to + n > len || !cx.has_units(n) {
            return None;
        }
        typed_array::store_list(cx, this, to, source, n)?;
        return Some(Local::undefined());
    }
    let (source, n) = a_view(cx, source)?;
    if n > MOST {
        return None;
    }
    cx.typed_move_short(this, to, source, 0, n)
        .then(Local::undefined)
}

/// %TypedArray%.prototype.fill ( value ) with a Number.
pub(crate) fn typed_fill<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    v: Local<'s>,
    _: Local<'s>,
) -> Answer<'s> {
    let (o, len) = a_view(cx, this)?;
    // (no element: nothing would tell a Number from a BigInt, which must throw)
    if len == 0 || len > MOST || !v.is_number() || !cx.has_units(len) {
        return None;
    }
    let n = cx.typed_fill(o, 0, len, v);
    if n < len {
        return None;
    }
    cx.typed_poll(n).ok()?;
    Some(this)
}

/// %TypedArray%.prototype.indexOf ( searchElement ), and `includes`.
#[inline(always)]
fn typed_place<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    v: Local<'s>,
    nan: bool,
) -> Option<Option<u64>> {
    let (o, len) = a_view(cx, this)?;
    if len > MOST || !cx.has_units(len) {
        return None;
    }
    let (at, units) = match cx.typed_find(o, v, 0, len, true, nan) {
        TypedFind::Found(at) => (Some(at), at),
        TypedFind::Absent => (None, len),
        TypedFind::Steps => return None,
    };
    cx.typed_poll(units).ok()?;
    Some(at)
}

pub(crate) fn typed_index_of<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    v: Local<'s>,
    _: Local<'s>,
) -> Answer<'s> {
    Some(typed_place(cx, this, v, false)?.map_or(Local::int32(-1), number))
}

pub(crate) fn typed_includes<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    v: Local<'s>,
    _: Local<'s>,
) -> Answer<'s> {
    Some(Local::boolean(typed_place(cx, this, v, true)?.is_some()))
}

/// ArrayBuffer.isView ( arg ).
pub(crate) fn is_view<'s>(cx: &mut Cx<'s>, _: Local<'s>, v: Local<'s>, _: Local<'s>) -> Answer<'s> {
    let is = cx.typed_array_element(v).is_some()
        || v.as_object().is_some_and(|o| {
            cx.object_class(o) == Some(ObjectClass::DataView) && cx.is_data_view(o)
        });
    Some(Local::boolean(is))
}

// ---- Atomics (§25.4) ---------------------------------------------------------------------------

/// The function with the op `OP` of [`Cx::typed_atomic`]; a missing argument is undefined.
#[inline(always)]
fn atomic<'s, const OP: u8>(cx: &mut Cx<'s>, args: &[Local<'s>]) -> Answer<'s> {
    let arg = |i: usize| args.get(i).copied().unwrap_or(Local::undefined());
    cx.typed_atomic(arg(0), arg(1), OP, arg(2), arg(3))
}

macro_rules! atomics {
    ($($(#[$doc:meta])* $name:ident = $op:literal;)*) => {$(
        $(#[$doc])*
        pub(crate) fn $name<'s>(cx: &mut Cx<'s>, _: Local<'s>, args: &[Local<'s>]) -> Answer<'s> {
            atomic::<$op>(cx, args)
        }
    )*};
}

atomics! {
    /// Atomics.add ( typedArray, index, value ).
    atomics_add = 0;
    /// Atomics.and ( typedArray, index, value ).
    atomics_and = 1;
    /// Atomics.exchange ( typedArray, index, value ).
    atomics_exchange = 2;
    /// Atomics.or ( typedArray, index, value ).
    atomics_or = 3;
    /// Atomics.sub ( typedArray, index, value ).
    atomics_sub = 4;
    /// Atomics.xor ( typedArray, index, value ).
    atomics_xor = 5;
    /// Atomics.load ( typedArray, index ).
    atomics_load = 6;
    /// Atomics.store ( typedArray, index, value ).
    atomics_store = 7;
    /// Atomics.compareExchange ( typedArray, index, expectedValue, replacementValue ).
    atomics_compare_exchange = 8;
}
