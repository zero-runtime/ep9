//! The flat header lists of `lib/fetch.js` that one host call makes (R40 W2-1), after undici
//! 7.30.1 (node v24.22.1): the record form of a HeadersInit (webidl
//! `record<ByteString, ByteString>`, then `fill` and `appendHeader` of lib/web/fetch/headers.js)
//! and `headersListSortAndCombine`.
//!
//! ```text
//!  { 'Content-Type': 'a', 'X-Id': 'b' }
//!     │ n.headerRecord(v, type)     only for a plain object of data properties with primitives
//!     ▼                             (Cx::own_data_fields): the steps would run no code
//!  ['content-type', 'a', 'x-id', 'b']      each name and value checked and in its normal form;
//!     │                                    with a `type`, a list with no content-type gets one
//!     │ n.sortedList(list)
//!     ▼
//!  ['content-type', 'a', 'x-id', 'b']      a new list, sorted by name; the values of a name are
//!                                          joined, each set-cookie value stays a pair
//! ```
//!
//! `undefined` in place of a list says "take the steps in JS": no code of the user ran, so the
//! steps give what they gave without this call. For `n.headerRecord` that is also the way of each
//! input that must throw (a bad name or value), so the errors and their order are those of the lib.
//! The way back of `n.sortedList` is a list with an item that is no string (a hole that a getter of
//! `Array.prototype` fills) or with more than [`PAIRS`] pairs.

use core::cmp::Ordering;

use ep9_vm::{
    Args, Cx, FlatStr, JsArray, JsObject, JsResult, JsStr, JsString, Local, WellKnownSymbol,
};

use super::headers::{Names, Normal, normal_name, normal_value};

/// The items that a [`ListBuilder`] has on the Rust stack.
const FEW: usize = 32;

/// Makes an array item by item: the first [`FEW`] items wait on the Rust stack, so a short list is
/// one array of its exact size. No JS runs: the elements are own data properties.
pub(crate) struct ListBuilder<'s> {
    few: [Local<'s>; FEW],
    /// The number of items: above [`FEW`] from the first one that goes to `all`.
    len: usize,
    /// The array, once there are more items.
    all: Option<Local<'s, JsArray>>,
}

impl<'s> ListBuilder<'s> {
    pub(crate) fn new() -> ListBuilder<'s> {
        ListBuilder {
            few: [Local::undefined(); FEW],
            len: 0,
            all: None,
        }
    }

    /// Adds `items` at the end.
    pub(crate) fn extend(&mut self, cx: &mut Cx<'s>, items: &[Local<'s>]) -> JsResult<()> {
        let end = self.len + items.len();
        if let Some(slots) = self.few.get_mut(self.len..end) {
            slots.copy_from_slice(items);
            self.len = end;
            return Ok(());
        }
        let all = match self.all {
            Some(all) => all,
            None => cx.create_array_from_list(self.few.get(..self.len).unwrap_or_default())?,
        };
        self.all = Some(all);
        for &item in items {
            cx.create_data_property_index_or_throw(all, self.len as u64, item)?;
            self.len += 1;
        }
        Ok(())
    }

    /// The array.
    pub(crate) fn finish(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsArray>> {
        match self.all {
            Some(all) => Ok(all),
            None => Ok(cx.new_record(self.few.get(..self.len).unwrap_or_default())),
        }
    }
}

/// The most fields of a record that `n.headerRecord` takes.
const FIELDS: usize = 16;

/// The most pairs of a list that `n.sortedList` takes.
const PAIRS: usize = 32;

const CONTENT_TYPE: &str = "content-type";
const PROTO: &str = "__proto__";

/// Whether `s` is `text` (ASCII).
pub(super) fn is_text<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>, text: &str) -> JsResult<bool> {
    if cx.string_len(s) != text.len() {
        return Ok(false);
    }
    let flat = cx.flatten(s)?;
    Ok(cmp_units(cx.json_units(flat), JsStr::Latin1(text.as_bytes())).is_eq())
}

/// `n.headerRecord(v, type)`: `type` is a string, or null for none.
pub(super) fn host_header_record<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let list = match args.get(0).as_object() {
        Some(record) => header_record(cx, None, record, args.get(1).as_string())?,
        None => None,
    };
    Ok(list.map_or(Local::undefined(), Into::into))
}

/// ToString of a primitive that is no string, which runs no code; `None` for an object, and for a
/// symbol, which has the TypeError of the lib.
#[cold]
#[inline(never)]
fn text_of_primitive<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Local<'s, JsString>>> {
    if v.is_object() || v.is_symbol() {
        return Ok(None);
    }
    cx.to_string(v).map(Some)
}

/// The header list of `record`, with the content type `content_type` if it has none; `None`: the
/// lib takes the steps. `names`: the lower-case names of the program.
pub(super) fn header_record<'s>(
    cx: &mut Cx<'s>,
    names: Option<Names<'s>>,
    record: Local<'s, JsObject>,
    mut content_type: Option<Local<'s, JsString>>,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let no_key = cx.well_known_symbol(WellKnownSymbol::ITERATOR).into();
    let mut fields = [(no_key, Local::undefined()); FIELDS];
    let Some(count) = cx.own_data_fields(record, &mut fields) else {
        return Ok(None);
    };
    let mut out = [Local::undefined(); 2 * FIELDS + 2];
    let mut slots = out.iter_mut();
    let mut len = 0;
    let mut put = |v: Local<'s>| {
        if let Some(slot) = slots.next() {
            *slot = v;
            len += 1;
        }
    };
    // `content_type`: the one that is still to add.
    for &(key, value) in fields.iter().take(count) {
        let Some(name) = key.as_string() else {
            return Ok(None);
        };
        let value = match value.as_string() {
            Some(value) => value,
            None => match text_of_primitive(cx, value)? {
                Some(value) => value,
                None => return Ok(None),
            },
        };
        let name = match names {
            Some(names) => names.normal(cx, name)?,
            None => normal_name(cx, name)?,
        };
        let (Normal::Text(name), Normal::Text(value)) = (name, normal_value(cx, value)?) else {
            return Ok(None);
        };
        // An empty value is a flag of the list, and "__proto__" is no pair: the lib has the steps.
        if cx.string_len(value) == 0 || is_text(cx, name, PROTO)? {
            return Ok(None);
        }
        if content_type.is_some() && is_text(cx, name, CONTENT_TYPE)? {
            content_type = None;
        }
        put(name.into());
        put(value.into());
    }
    if let Some(value) = content_type {
        put(cx.key(CONTENT_TYPE).into());
        put(value.into());
    }
    Ok(Some(cx.new_record(out.get(..len).unwrap_or_default())))
}

/// The order of two strings by code units (IsLessThan of strings).
fn cmp_units(a: JsStr<'_>, b: JsStr<'_>) -> Ordering {
    let wide = |b: &u8| u16::from(*b);
    match (a, b) {
        (JsStr::Latin1(a), JsStr::Latin1(b)) => a.cmp(b),
        (JsStr::Utf16(a), JsStr::Utf16(b)) => a.cmp(b),
        (JsStr::Latin1(a), JsStr::Utf16(b)) => a.iter().map(wide).cmp(b.iter().copied()),
        (JsStr::Utf16(a), JsStr::Latin1(b)) => a.iter().copied().cmp(b.iter().map(wide)),
    }
}

/// `a`, then the separator of the values of `name`, then `b`.
fn join<'s>(
    cx: &mut Cx<'s>,
    name: Local<'s, FlatStr>,
    a: Local<'s, JsString>,
    b: Local<'s, JsString>,
) -> JsResult<Local<'s, JsString>> {
    let sep = if is_text(cx, name.into(), "cookie")? {
        "; "
    } else {
        ", "
    };
    let sep = cx.new_string(sep)?;
    let left = cx.string_concat(a, sep)?;
    cx.string_concat(left, b)
}

/// `n.sortedList(list)`.
pub(super) fn host_sorted_list<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(list) = args.get(0).as_array() else {
        return Err(cx.throw_type_error("ep9_rt: n.sortedList needs an array"));
    };
    let sorted = sorted_list(cx, list)?;
    Ok(sorted.map_or(Local::undefined(), Into::into))
}

/// The sort-and-combine view of `list`; `None`: the lib takes the steps.
pub(super) fn sorted_list<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let len = cx.array_length(list).unwrap_or(0) as usize;
    if len > 2 * PAIRS || !len.is_multiple_of(2) {
        return Ok(None);
    }
    // The pairs in order: `names[i]` with `values[i]`.
    let empty = cx.new_string("")?;
    let empty = cx.flatten(empty)?;
    let mut names = [empty; PAIRS];
    let mut values = [Local::<'s, JsString>::from(empty); PAIRS];
    let mut count = 0usize;
    for pair in 0..(len / 2) as u64 {
        let name = cx.get_index(list, 2 * pair)?;
        let value = cx.get_index(list, 2 * pair + 1)?;
        let (Some(name), Some(value)) = (name.as_string(), value.as_string()) else {
            return Ok(None);
        };
        let name = cx.flatten(name)?;
        // The place after the last name that is not above `name`: equal names keep their order.
        let mut at = count;
        let mut same = false;
        while let Some(&before) = at.checked_sub(1).and_then(|i| names.get(i)) {
            match cmp_units(cx.json_units(before), cx.json_units(name)) {
                Ordering::Greater => at -= 1,
                order => {
                    same = order.is_eq();
                    break;
                }
            }
        }
        if same && !is_text(cx, name.into(), "set-cookie")? {
            if let Some(slot) = at.checked_sub(1).and_then(|i| values.get_mut(i)) {
                *slot = join(cx, name, *slot, value)?;
            }
            continue;
        }
        count += 1;
        if let Some(moved) = names.get_mut(at..count) {
            moved.rotate_right(1);
        }
        if let Some(moved) = values.get_mut(at..count) {
            moved.rotate_right(1);
        }
        if let (Some(n), Some(v)) = (names.get_mut(at), values.get_mut(at)) {
            (*n, *v) = (name, value);
        }
    }
    let mut out = [Local::undefined(); 2 * PAIRS];
    let pairs = out.as_chunks_mut::<2>().0.iter_mut();
    for (slots, (name, value)) in pairs.zip(names.iter().zip(&values)) {
        *slots = [(*name).into(), (*value).into()];
    }
    Ok(Some(
        cx.new_record(out.get(..2 * count).unwrap_or_default()),
    ))
}
