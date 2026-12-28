// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// (The header above is the one of lib/querystring.js, whose encodeStr is here.)

//! The steps of node's `URLSearchParams`, one by one, for an input that `class.rs` does not take: an
//! argument that is not there or needs code of the program to become a string, a list with a hole, and a
//! list that is no Array (a species constructor of the program made it).
//!
//! Each read and each write of the list is a `[[Get]]` or a `[[Set]]`, and the length is read where node
//! reads it: user code can see all of them.

use ep9_vm::{
    Args, Cx, JsArray, JsObject, JsResult, JsString, Local, ObjectClass, Throw, ToPrimitiveHint,
    WellKnownSymbol,
};

use super::super::class_errors::{Code, bad_arg, missing_args, plain, push_items, push_value};
use super::super::fetch::well_formed;
use super::super::url::record::{Item, Params, ParamsField};
use super::parse_search;

const NAME: &str = "\"name\" argument";
const NAME_AND_VALUE: &str = "\"name\" and \"value\" arguments";

// ---- values ---------------------------------------------------------------------------------------------

/// node's `toUSVString`.
fn usv<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s, JsString>> {
    let s = cx.to_string(v)?;
    well_formed(cx, s)
}

/// `list.length`, any value.
pub(super) fn length_of<'s>(cx: &mut Cx<'s>, list: Local<'s>) -> JsResult<Local<'s>> {
    match cx.array_length(list) {
        Some(len) => Ok(Local::number(len as f64)),
        None => cx.get_v(list, "length"),
    }
}

/// ToNumeric(`v`), a BigInt as the nearest number: for a comparison.
pub(in crate::web) fn number_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
    let n = cx.to_numeric(v)?;
    match n.as_number() {
        Some(n) => Ok(n),
        None => Ok(cx.to_rust_string(n)?.parse().unwrap_or(f64::NAN)),
    }
}

/// `i < length`
fn below<'s>(cx: &mut Cx<'s>, i: u64, length: Local<'s>) -> JsResult<bool> {
    cx.poll_interrupt()?;
    Ok((i as f64) < number_of(cx, length)?)
}

/// `i < list.length`
pub(in crate::web) fn is_below<'s>(cx: &mut Cx<'s>, i: u64, list: Local<'s>) -> JsResult<bool> {
    let length = length_of(cx, list)?;
    below(cx, i, length)
}

/// `list[i]`
pub(in crate::web) fn item<'s>(cx: &mut Cx<'s>, list: Local<'s>, i: u64) -> JsResult<Local<'s>> {
    let list = cx.to_object(list)?;
    cx.get_index(list, i)
}

fn is_same<'s>(cx: &Cx<'s>, v: Local<'s>, text: Local<'s, JsString>) -> bool {
    cx.is_strictly_equal(v, text)
}

/// The list of `params`, an object.
fn list_of<'s>(cx: &mut Cx<'s>, params: Params<'s>) -> JsResult<Local<'s, JsObject>> {
    let list = params.list(cx);
    cx.to_object(list)
}

fn set_length<'s>(cx: &mut Cx<'s>, list: Local<'s, JsObject>, n: u64) -> JsResult<()> {
    cx.put(list, "length", Local::number(n as f64))
}

/// `list[to] = list[from]`, for the 2 items of a pair.
fn move_pair<'s>(cx: &mut Cx<'s>, list: Local<'s, JsObject>, from: u64, to: u64) -> JsResult<()> {
    for i in 0..2 {
        let v = cx.get_index(list, from + i)?;
        cx.set_index(list, to + i, v, true)?;
    }
    Ok(())
}

// ---- the constructor -------------------------------------------------------------------------------------

/// The steps of the constructor for `init`, which is not undefined and no string. The list of `params` is
/// empty: a getter of the program can see the object already.
pub(super) fn fill<'s>(cx: &mut Cx<'s>, params: Params<'s>, init: Local<'s>) -> JsResult<()> {
    let Some(object) = init.as_object() else {
        let text = cx.to_string(init)?;
        let list = parse_search(cx, text)?;
        params.set(cx, ParamsField::List, list);
        return Ok(());
    };
    let data = params.data;
    let iterator = cx.well_known_symbol(WellKnownSymbol::ITERATOR);
    let method = cx.get(object, iterator)?;
    let mine = cx.get(params.o, iterator)?;
    if cx.is_strictly_equal(method, mine)
        && let Some((other, list)) = Params::of(cx, data, init, ParamsField::List)
    {
        // node: "While the spec does not have this branch, we can use it as a shortcut to avoid having to
        // go through the costly generic iterator."
        let slice = data.item(cx, Item::ArraySlice as u64);
        let copy = cx.call(slice, list, &[])?;
        params.set(cx, ParamsField::List, copy);
        let text = other.get(cx, ParamsField::Text);
        params.set(cx, ParamsField::Text, text);
        return Ok(());
    }
    if method.is_undefined_or_null() {
        return fill_from_record(cx, params, object);
    }
    if !method.is_callable() {
        let text = "Query pairs must be iterable";
        return Err(plain(cx, Code::ArgNotIterable, text));
    }
    let list = list_of(cx, params)?;
    for_each_of(cx, init, |cx, pair| push_pair(cx, list, pair))
}

/// `for (const v of iterable) each(v)`
fn for_each_of<'s>(
    cx: &mut Cx<'s>,
    iterable: Local<'s>,
    mut each: impl FnMut(&mut Cx<'s>, Local<'s>) -> JsResult<()>,
) -> JsResult<()> {
    let mut iterator = cx.get_iterator(iterable)?;
    while let Some(v) = cx.iterator_step_value(&mut iterator)? {
        if let Err(t) = each(cx, v) {
            return cx.iterator_close(&iterator, Err(t));
        }
    }
    Ok(())
}

fn bad_tuple<'s>(cx: &mut Cx<'s>) -> Throw {
    let text = "Each query pair must be an iterable [name, value] tuple";
    plain(cx, Code::InvalidTuple, text)
}

/// Appends one item of a sequence, an iterable of 2 values.
fn push_pair<'s>(cx: &mut Cx<'s>, list: Local<'s, JsObject>, pair: Local<'s>) -> JsResult<()> {
    let Some(object) = pair.as_object() else {
        return Err(bad_tuple(cx));
    };
    if cx.is_array_or_throw(pair)? {
        let length = cx.get(object, "length")?;
        if length.as_number() != Some(2.0) {
            return Err(bad_tuple(cx));
        }
        let name = cx.get_index(object, 0)?;
        let name = usv(cx, name)?;
        let value = cx.get_index(object, 1)?;
        let value = usv(cx, value)?;
        push_items(cx, list, &[name.into(), value.into()])?;
        return Ok(());
    }
    let iterator = cx.well_known_symbol(WellKnownSymbol::ITERATOR);
    if !cx.get(object, iterator)?.is_callable() {
        return Err(bad_tuple(cx));
    }
    let mut length = 0;
    for_each_of(cx, pair, |cx, element| {
        length += 1;
        let element = usv(cx, element)?;
        push_items(cx, list, &[element.into()]).map(|_| ())
    })?;
    match length {
        2 => Ok(()),
        _ => Err(bad_tuple(cx)),
    }
}

/// Appends the own enumerable properties of `init`.
fn fill_from_record<'s>(
    cx: &mut Cx<'s>,
    params: Params<'s>,
    init: Local<'s, JsObject>,
) -> JsResult<()> {
    let list = list_of(cx, params)?;
    // Two different keys can become the same USVString: the later one stays, at the place of the first.
    let visited = cx.new_collection(Local::null(), ObjectClass::Map);
    let keys = cx.own_property_keys(init)?;
    for i in 0..cx.array_length(keys).unwrap_or(0) {
        cx.poll_interrupt()?;
        let key = cx.get_index(keys, i)?;
        let name = cx.to_property_key(key)?;
        let own = cx.get_own_property(init, name)?;
        if own.is_none_or(|own| own.enumerable != Some(true)) {
            continue;
        }
        let typed = usv(cx, key)?;
        let value = cx.get(init, name)?;
        let value = usv(cx, value)?;
        let seen = cx.collection_get(visited, ObjectClass::Map, typed)?;
        if let Some(at) = seen.and_then(|at| at.as_number()) {
            cx.set_index(list, at as u64, value, true)?;
        } else {
            let end = push_items(cx, list, &[typed.into(), value.into()])?;
            let at = Local::number((end - 1) as f64);
            cx.collection_set(visited, ObjectClass::Map, typed, at)?;
        }
    }
    Ok(())
}

// ---- the methods -----------------------------------------------------------------------------------------

pub(super) fn append<'s>(
    cx: &mut Cx<'s>,
    params: Params<'s>,
    args: &Args<'s>,
) -> JsResult<Local<'s>> {
    if args.len() < 2 {
        return Err(missing_args(cx, NAME_AND_VALUE));
    }
    let name = usv(cx, args.get(0))?;
    let value = usv(cx, args.get(1))?;
    let list = list_of(cx, params)?;
    push_items(cx, list, &[name.into(), value.into()])?;
    params.changed(cx)
}

pub(super) fn delete<'s>(
    cx: &mut Cx<'s>,
    params: Params<'s>,
    args: &Args<'s>,
) -> JsResult<Local<'s>> {
    if args.is_empty() {
        return Err(missing_args(cx, NAME));
    }
    let list = list_of(cx, params)?;
    let name = usv(cx, args.get(0))?;
    let length = length_of(cx, list.into())?;
    let value = match args.get(1) {
        v if v.is_undefined() => None,
        v => Some(usv(cx, v)?),
    };
    let (mut i, mut write) = (0, 0);
    while below(cx, i, length)? {
        let at = cx.get_index(list, i)?;
        let mut is_wanted = is_same(cx, at, name);
        if is_wanted && let Some(value) = value {
            let at = cx.get_index(list, i + 1)?;
            is_wanted = is_same(cx, at, value);
        }
        if !is_wanted {
            if write != i {
                move_pair(cx, list, i, write)?;
            }
            write += 2;
        }
        i += 2;
    }
    if !cx.is_strictly_equal(Local::number(write as f64), length) {
        set_length(cx, list, write)?;
        params.set(cx, ParamsField::Text, Local::undefined());
    }
    params.tell(cx)
}

pub(super) fn get<'s>(cx: &mut Cx<'s>, params: Params<'s>, args: &Args<'s>) -> JsResult<Local<'s>> {
    if args.is_empty() {
        return Err(missing_args(cx, NAME));
    }
    let list = list_of(cx, params)?;
    let name = usv(cx, args.get(0))?;
    let length = length_of(cx, list.into())?;
    let mut i = 0;
    while below(cx, i, length)? {
        let at = cx.get_index(list, i)?;
        if is_same(cx, at, name) {
            return cx.get_index(list, i + 1);
        }
        i += 2;
    }
    Ok(Local::null())
}

pub(super) fn get_all<'s>(
    cx: &mut Cx<'s>,
    params: Params<'s>,
    args: &Args<'s>,
) -> JsResult<Local<'s>> {
    if args.is_empty() {
        return Err(missing_args(cx, NAME));
    }
    let list = list_of(cx, params)?;
    let out = cx.new_array();
    let name = usv(cx, args.get(0))?;
    let length = length_of(cx, list.into())?;
    get_all_from(cx, list, name, out, (0, length))?;
    Ok(out.into())
}

/// The loop of `getAll` from the item `i` of the list on.
pub(super) fn get_all_from<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsObject>,
    name: Local<'s, JsString>,
    out: Local<'s, JsArray>,
    (mut i, length): (u64, Local<'s>),
) -> JsResult<()> {
    while below(cx, i, length)? {
        let at = cx.get_index(list, i)?;
        if is_same(cx, at, name) {
            let value = cx.get_index(list, i + 1)?;
            push_items(cx, out.into(), &[value])?;
        }
        i += 2;
    }
    Ok(())
}

pub(super) fn has<'s>(cx: &mut Cx<'s>, params: Params<'s>, args: &Args<'s>) -> JsResult<Local<'s>> {
    if args.is_empty() {
        return Err(missing_args(cx, NAME));
    }
    let list = list_of(cx, params)?;
    let name = usv(cx, args.get(0))?;
    let value = match args.get(1) {
        v if v.is_undefined() => None,
        v => Some(usv(cx, v)?),
    };
    let length = length_of(cx, list.into())?;
    let mut i = 0;
    while below(cx, i, length)? {
        let at = cx.get_index(list, i)?;
        if is_same(cx, at, name) {
            let Some(value) = value else {
                return Ok(Local::boolean(true));
            };
            let at = cx.get_index(list, i + 1)?;
            if is_same(cx, at, value) {
                return Ok(Local::boolean(true));
            }
        }
        i += 2;
    }
    Ok(Local::boolean(false))
}

pub(super) fn set<'s>(cx: &mut Cx<'s>, params: Params<'s>, args: &Args<'s>) -> JsResult<Local<'s>> {
    if args.len() < 2 {
        return Err(missing_args(cx, NAME_AND_VALUE));
    }
    let list = list_of(cx, params)?;
    let name = usv(cx, args.get(0))?;
    let value = usv(cx, args.get(1))?;
    let length = length_of(cx, list.into())?;
    // node: "If there are any name-value pairs whose name is `name`, in `list`, set the value of the first
    // such name-value pair to `value` and remove the others."
    let mut found = false;
    let (mut i, mut write) = (0, 0);
    while below(cx, i, length)? {
        let at = cx.get_index(list, i)?;
        let mut keep = true;
        if is_same(cx, at, name) {
            keep = !found;
            if keep {
                cx.set_index(list, write, at, true)?;
                cx.set_index(list, write + 1, value, true)?;
                found = true;
            }
        } else if write != i {
            cx.set_index(list, write, at, true)?;
            let v = cx.get_index(list, i + 1)?;
            cx.set_index(list, write + 1, v, true)?;
        }
        if keep {
            write += 2;
        }
        i += 2;
    }
    if !found {
        push_items(cx, list, &[name.into(), value.into()])?;
    } else if !cx.is_strictly_equal(Local::number(write as f64), length) {
        set_length(cx, list, write)?;
    }
    params.changed(cx)
}

/// The loop of `forEach` from the item `i` of the list on.
pub(super) fn for_each<'s>(
    cx: &mut Cx<'s>,
    params: Params<'s>,
    mut i: u64,
    (callback, this_arg): (Local<'s>, Local<'s>),
) -> JsResult<Local<'s>> {
    if !callback.is_callable() {
        let of = [&["function"][..], &[]];
        return Err(bad_arg(cx, "callback", of, callback));
    }
    let mut list = params.list(cx);
    while is_below(cx, i, list)? {
        let name = item(cx, list, i)?;
        let value = item(cx, list, i + 1)?;
        cx.call(callback, this_arg, &[value, name, params.o.into()])?;
        // (the URL can have another search now)
        list = params.list(cx);
        i += 2;
    }
    Ok(Local::undefined())
}

// ---- sort ------------------------------------------------------------------------------------------------

/// `a < b`, or `None` for values with no order. ToPrimitive of `a` runs first, or, with `b_first`, of `b`.
fn is_less<'s>(
    cx: &mut Cx<'s>,
    a: Local<'s>,
    b: Local<'s>,
    b_first: bool,
) -> JsResult<Option<bool>> {
    let hint = ToPrimitiveHint::Number;
    let (a, b) = if b_first {
        let b = cx.to_primitive(b, hint)?;
        (cx.to_primitive(a, hint)?, b)
    } else {
        let a = cx.to_primitive(a, hint)?;
        (a, cx.to_primitive(b, hint)?)
    };
    if let (Some(x), Some(y)) = (a.as_string(), b.as_string()) {
        let (mut left, mut right) = (Vec::new(), Vec::new());
        push_value(cx, &mut left, x)?;
        push_value(cx, &mut right, y)?;
        return Ok(Some(left < right));
    }
    let (a, b) = (number_of(cx, a)?, number_of(cx, b)?);
    Ok(a.partial_cmp(&b).map(|order| order.is_lt()))
}

/// The most items of a list that the insertion sort takes.
const INSERTION: f64 = 100.0;

pub(super) fn sort<'s>(cx: &mut Cx<'s>, params: Params<'s>) -> JsResult<Local<'s>> {
    let list = list_of(cx, params)?;
    let length = length_of(cx, list.into())?;
    let len = number_of(cx, length)?;
    if len > 2.0 && len < INSERTION {
        insertion_sort(cx, list, length)?;
    } else if len >= INSERTION {
        merge_sort(cx, list, len)?;
    }
    params.changed(cx)
}

/// A stable insertion sort of the pairs by name.
fn insertion_sort<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsObject>,
    length: Local<'s>,
) -> JsResult<()> {
    let mut i = 2;
    while below(cx, i, length)? {
        let name = cx.get_index(list, i)?;
        let value = cx.get_index(list, i + 1)?;
        // The place of the pair: `j` is one pair after node's.
        let mut j = i;
        while j > 0 {
            let before = cx.get_index(list, j - 2)?;
            // `before > name`
            if is_less(cx, name, before, true)? != Some(true) {
                break;
            }
            move_pair(cx, list, j - 2, j)?;
            j -= 2;
        }
        cx.set_index(list, j, name, true)?;
        cx.set_index(list, j + 1, value, true)?;
        i += 2;
    }
    Ok(())
}

/// `new Array(len)`
fn new_array_of<'s>(cx: &mut Cx<'s>, len: f64) -> JsResult<Local<'s, JsArray>> {
    if len.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(&len) {
        return Ok(cx.new_array_of_length(len as u32));
    }
    Err(cx.throw_range_error("Invalid array length"))
}

/// A bottom-up stable merge sort of the pairs by name.
fn merge_sort<'s>(cx: &mut Cx<'s>, list: Local<'s, JsObject>, len: f64) -> JsResult<()> {
    let left = new_array_of(cx, len)?;
    let right = new_array_of(cx, len)?;
    let len = len as u64;
    let mut step = 2;
    while step < len {
        let mut start = 0;
        while start + 2 < len {
            let mid = start + step;
            let end = (mid + step).min(len);
            if mid <= end {
                merge(cx, list, (start, mid, end), left, right)?;
            }
            start += 2 * step;
        }
        step *= 2;
    }
    Ok(())
}

fn merge<'s>(
    cx: &mut Cx<'s>,
    out: Local<'s, JsObject>,
    (start, mid, end): (u64, u64, u64),
    left: Local<'s, JsArray>,
    right: Local<'s, JsArray>,
) -> JsResult<()> {
    let (left_len, right_len) = (mid - start, end - mid);
    for (buffer, from, len) in [(left, start, left_len), (right, mid, right_len)] {
        for i in 0..len {
            cx.poll_interrupt()?;
            let v = cx.get_index(out, from + i)?;
            cx.set_index(buffer, i, v, true)?;
        }
    }
    let (mut l, mut r, mut o) = (0, 0, start);
    while l < left_len && r < right_len {
        cx.poll_interrupt()?;
        let a = cx.get_index(left, l)?;
        let b = cx.get_index(right, r)?;
        // `a <= b`
        let (buffer, i) = match is_less(cx, b, a, true)? {
            Some(false) => (left, &mut l),
            _ => (right, &mut r),
        };
        for _ in 0..2 {
            let v = cx.get_index(buffer, *i)?;
            cx.set_index(out, o, v, true)?;
            *i += 1;
            o += 1;
        }
    }
    for (buffer, from, len) in [(left, l, left_len), (right, r, right_len)] {
        for i in from..len {
            cx.poll_interrupt()?;
            let v = cx.get_index(buffer, i)?;
            cx.set_index(out, o, v, true)?;
            o += 1;
        }
    }
    Ok(())
}

// ---- the serializer --------------------------------------------------------------------------------------

/// node's `serializeParams`.
pub(super) fn serialize<'s>(cx: &mut Cx<'s>, list: Local<'s>) -> JsResult<Local<'s, JsString>> {
    let list = cx.to_object(list)?;
    let length = length_of(cx, list.into())?;
    match length.as_number() {
        Some(0.0) => return cx.new_string(""),
        Some(2.0) => return pair_text(cx, list, 0),
        _ => {}
    }
    let count = number_of(cx, length)? / 2.0;
    let pairs = new_array_of(cx, count)?;
    let mut i = 0;
    while below(cx, i, length)? {
        let text = pair_text(cx, list, i)?;
        cx.set_index(pairs, i / 2, text, true)?;
        i += 2;
    }
    // Array.prototype.join
    let mut parts: Vec<u16> = Vec::new();
    for i in 0..cx.array_length(pairs).unwrap_or(0) {
        cx.poll_interrupt()?;
        if i > 0 {
            parts.push(u16::from(b'&'));
        }
        let v = cx.get_index(pairs, i)?;
        if !v.is_undefined_or_null() {
            push_value(cx, &mut parts, v)?;
        }
    }
    cx.new_string_utf16(&parts)
}

/// `encodeStr(list[i]) + '=' + encodeStr(list[i + 1])`
fn pair_text<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsObject>,
    i: u64,
) -> JsResult<Local<'s, JsString>> {
    let mut parts = [cx.new_string("=")?; 3];
    for (slot, i) in [(0, i), (2, i + 1)] {
        let v = cx.get_index(list, i)?;
        let v = encode(cx, v)?;
        let v = cx.to_primitive(v, ToPrimitiveHint::Default)?;
        let text = cx.to_string(v)?;
        if let Some(part) = parts.get_mut(slot) {
            *part = text;
        }
    }
    cx.concat_all(&parts)
}

/// node's `encodeStr` for any value: a string gives its form-urlencoded text; `v` itself when it has no
/// unit to encode. A high surrogate at the end is node's `ERR_INVALID_URI`; one before another unit takes
/// the unit as its low half.
fn encode<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    let length = cx.get_v(v, "length")?;
    let len = number_of(cx, length)?;
    if length.as_number() == Some(0.0) {
        return Ok(cx.new_string("")?.into());
    }
    if len.is_nan() || len <= 0.0 {
        return Ok(v);
    }
    let mut text: Vec<u16> = Vec::new();
    push_value(cx, &mut text, v)?;
    let mut out = String::with_capacity(text.len());
    let mut is_changed = false;
    let mut i = 0;
    while (i as f64) < len {
        cx.poll_interrupt()?;
        // (past the text of an object with a longer `length`: as a high surrogate)
        let mut c = u32::from(text.get(i).copied().unwrap_or(0xD800));
        i += 1;
        if (0xD800..0xE000).contains(&c) {
            if i as f64 >= len {
                return Err(plain(cx, Code::InvalidUri, "URI malformed"));
            }
            let low = u32::from(text.get(i).copied().unwrap_or(0));
            i += 1;
            c = 0x10000 + (((c & 0x3FF) << 10) | (low & 0x3FF));
        }
        // (each value here is a scalar value: no surrogate is left)
        let c = char::from_u32(c).unwrap_or(char::REPLACEMENT_CHARACTER);
        if c.is_ascii_alphanumeric() || matches!(c, '*' | '-' | '.' | '_') {
            out.push(c);
            continue;
        }
        is_changed = true;
        push_escape(c, &mut out);
    }
    match is_changed {
        true => Ok(cx.new_string(&out)?.into()),
        false => Ok(v),
    }
}

fn push_escape(c: char, out: &mut String) {
    let mut bytes: Vec<u8> = Vec::with_capacity(12);
    ep9_url::form_urlencode_append(c.encode_utf8(&mut [0; 4]).as_bytes(), &mut bytes);
    out.extend(bytes.into_iter().map(char::from));
}
