//! The flat header lists of the fetch classes, after undici 7.30.1 (node v24.22.1): the record form of a
//! HeadersInit (webidl `record<ByteString, ByteString>`, then `fill` and `appendHeader` of
//! lib/web/fetch/headers.js) and `headersListSortAndCombine`; MIT.
//!
//! ```text
//!  { 'Content-Type': 'a', 'X-Id': 'b' }
//!     │ header_record        only for a plain object of data properties with primitives
//!     ▼                      (Cx::own_data_fields): the steps would run no code
//!  ['content-type', 'a', 'x-id', 'b']      each name and value checked and in its normal form;
//!     │                                    with a content type, a list that has none gets it
//!     │ sorted
//!     ▼
//!  ['content-type', 'a', 'x-id', 'b']      a new list, sorted by name; the values of a name are
//!                                          joined, each set-cookie value stays a pair
//! ```
//!
//! `None` of [`header_record`] says "take the steps" (`init.rs`): no code of the program ran, so the
//! steps give what they give without this call. That is also the way of each input that must throw, so
//! there is one place for the errors and their order. A list has strings only, and no hole.

use core::cmp::Ordering;
use core::ops::Range;

use ep9_vm::{
    Cx, FlatStr, JsArray, JsObject, JsResult, JsStr, JsString, Local, Throw, WellKnownSymbol,
};

use super::headers::{LowerNames, NameTarget, Normal, matches_target, normal_value, poll_units};

/// The items that a [`ListBuilder`] has on the Rust stack.
pub(super) const FEW: usize = 32;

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

/// The most fields of a record that [`header_record`] takes.
const FIELDS: usize = 16;

/// The most pairs of a list that [`sorted`] sorts on the Rust stack.
const PAIRS: usize = 32;

/// How many items of a list a scan or a copy has on the Rust stack at once (few: a list is short,
/// and each slot is written before the read).
const CHUNK: usize = 8;

pub(super) const CONTENT_TYPE: &str = "content-type";
pub(super) const SET_COOKIE: &str = "set-cookie";
const PROTO: &str = "__proto__";

/// Whether `s` is `text` (ASCII).
pub(super) fn is_text<'s>(cx: &mut Cx<'s>, s: Local<'s, JsString>, text: &str) -> JsResult<bool> {
    if cx.string_len(s) != text.len() {
        return Ok(false);
    }
    let flat = cx.flatten(s)?;
    Ok(cmp_units(cx.json_units(flat), JsStr::Latin1(text.as_bytes())).is_eq())
}

/// ToString of a primitive that is no string, which runs no code; `None` for an object, and for a
/// symbol, which has a TypeError.
#[cold]
#[inline(never)]
fn text_of_primitive<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Local<'s, JsString>>> {
    if v.is_object() || v.is_symbol() {
        return Ok(None);
    }
    cx.to_string(v).map(Some)
}

/// The header list of `record`, with the content type `content_type` if it has none; `None`: the
/// steps. `names`: the lower-case names of the program.
pub(super) fn header_record<'s>(
    cx: &mut Cx<'s>,
    names: Option<LowerNames<'s>>,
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
        let name = LowerNames::normal(names, cx, name)?;
        let (Normal::Text(name), Normal::Text(value)) = (name, normal_value(cx, value)?) else {
            return Ok(None);
        };
        // An empty value is a flag of the list, and "__proto__" is no pair: the steps.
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
fn join_strings<'s>(
    cx: &mut Cx<'s>,
    name: Local<'s, JsString>,
    a: Local<'s, JsString>,
    b: Local<'s, JsString>,
) -> JsResult<Local<'s, JsString>> {
    let sep = if is_text(cx, name, "cookie")? {
        "; "
    } else {
        ", "
    };
    let sep = cx.new_string(sep)?;
    cx.concat_all(&[a, sep, b])
}

/// The same for items of a list.
pub(super) fn join<'s>(
    cx: &mut Cx<'s>,
    name: Local<'s>,
    a: Local<'s>,
    b: Local<'s>,
) -> JsResult<Local<'s>> {
    match (name.as_string(), a.as_string(), b.as_string()) {
        (Some(name), Some(a), Some(b)) => Ok(join_strings(cx, name, a, b)?.into()),
        _ => Err(no_string(cx)),
    }
}

#[cold]
fn no_string(cx: &mut Cx<'_>) -> Throw {
    cx.throw_type_error("ep9_rt: a header list has strings only")
}

// ---- a list -------------------------------------------------------------------------------------------

/// The length of `list`, which is even.
pub(super) fn len<'s>(cx: &Cx<'s>, list: Local<'s, JsArray>) -> u64 {
    cx.array_length(list).unwrap_or_default()
}

/// The pair at `i`.
#[inline(always)]
pub(super) fn pair<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    i: u64,
) -> JsResult<[Local<'s>; 2]> {
    super::slots(cx, list, i)
}

/// Adds `pair` at the end of `list`, in place.
pub(super) fn push<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    [name, value]: [Local<'s>; 2],
) -> JsResult<()> {
    let end = len(cx, list);
    cx.create_data_property_index_or_throw(list, end, name)?;
    cx.create_data_property_index_or_throw(list, end + 1, value)
}

/// A new list with the items of `list`, then `more`.
pub(super) fn copy<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    more: &[Local<'s>],
) -> JsResult<Local<'s, JsArray>> {
    let end = len(cx, list);
    let mut out = ListBuilder::new();
    let mut items = [Local::undefined(); CHUNK];
    let mut from = 0;
    while from < end {
        cx.poll_interrupt()?;
        let count = cx.dense_items(list, from, &mut items);
        if count == 0 {
            // (the human fast paths are off)
            let item = cx.get_index(list, from)?;
            out.extend(cx, &[item])?;
            from += 1;
            continue;
        }
        out.extend(cx, items.get(..count).unwrap_or_default())?;
        from += count as u64;
    }
    out.extend(cx, more)?;
    out.finish(cx)
}

/// A search for the pairs with one name, from the start of a list to its end. The list does not change
/// while it runs.
pub(super) struct Search<'a, 's, 'b> {
    list: Local<'s, JsArray>,
    target: &'a NameTarget<'s, 'b>,
    /// The index of the next pair.
    at: u64,
    /// Once a name of the list is not interned, [`Cx::find_key`] does not go on: the texts are compared.
    texts: Option<Texts<'s>>,
}

/// Items of the list of a [`Search`], and the pairs of them that it did not look at yet.
struct Texts<'s> {
    items: [Local<'s>; CHUNK],
    pairs: Range<usize>,
}

impl<'a, 's, 'b> Search<'a, 's, 'b> {
    #[inline(always)]
    pub(super) fn new(
        list: Local<'s, JsArray>,
        target: &'a NameTarget<'s, 'b>,
    ) -> Search<'a, 's, 'b> {
        Search {
            list,
            target,
            at: 0,
            texts: None,
        }
    }

    /// The index of the next pair of the name.
    #[inline(always)]
    pub(super) fn next(&mut self, cx: &mut Cx<'s>) -> JsResult<Option<u64>> {
        if self.texts.is_none()
            && let NameTarget::Key(_, key) = self.target
            && let Some(found) = cx.find_key(self.list, self.at, *key)
        {
            self.at = found.map_or(u64::MAX, |at| at + 2);
            return Ok(found);
        }
        self.next_text(cx)
    }

    #[inline(never)]
    fn next_text(&mut self, cx: &mut Cx<'s>) -> JsResult<Option<u64>> {
        let texts = self.texts.get_or_insert_with(|| Texts {
            items: [Local::undefined(); CHUNK],
            pairs: 0..0,
        });
        let len = self.target.len(cx);
        loop {
            for i in texts.pairs.by_ref() {
                let at = self.at;
                self.at += 2;
                if let Some(&[name, _]) = texts.items.as_chunks::<2>().0.get(i)
                    && let Some(name) = name.as_string()
                    && cx.string_len(name) == len
                    && matches_target(cx, name, self.target)?
                {
                    return Ok(Some(at));
                }
            }
            if self.at >= self::len(cx, self.list) {
                return Ok(None);
            }
            cx.poll_interrupt()?;
            let mut count = cx.dense_items(self.list, self.at, &mut texts.items);
            if count < 2 {
                // (the human fast paths are off)
                let one = pair(cx, self.list, self.at)?;
                for (slot, v) in texts.items.iter_mut().zip(one) {
                    *slot = v;
                }
                count = 2;
            }
            texts.pairs = 0..count / 2;
        }
    }
}

/// The index of the first pair of `list` with the name `target`.
pub(super) fn find<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    target: &NameTarget<'s, '_>,
) -> JsResult<Option<u64>> {
    Search::new(list, target).next(cx)
}

/// Whether a value of `list` is empty.
pub(super) fn has_empty_value<'s>(cx: &mut Cx<'s>, list: Local<'s, JsArray>) -> JsResult<bool> {
    let mut i = 0;
    while i < len(cx, list) {
        cx.poll_interrupt()?;
        let [_, value] = pair(cx, list, i)?;
        if value.as_string().is_some_and(|v| cx.string_len(v) == 0) {
            return Ok(true);
        }
        i += 2;
    }
    Ok(false)
}

/// undici `HeadersList.entriesList` of `list`: a new list with one pair per name and its values joined, in
/// the order of the first pair of each name; each set-cookie value its own pair.
pub(super) fn combined<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsArray>> {
    let order = order_of(cx, list)?;
    // Where each pair goes: `heads[i]` is the first pair of the name of pair `i`.
    let mut heads: Vec<u32> = (0..order.len() as u32).collect::<Vec<u32>>();
    let mut run: Option<u32> = None;
    for &at in &order {
        cx.poll_interrupt()?;
        let same = match run {
            Some(head) => {
                let [a, _] = pair(cx, list, 2 * u64::from(head))?;
                let [b, _] = pair(cx, list, 2 * u64::from(at))?;
                let cookie = b
                    .as_string()
                    .map(|b| is_text(cx, b, SET_COOKIE))
                    .transpose()?;
                cx.is_strictly_equal(a, b) && cookie != Some(true)
            }
            None => false,
        };
        match run {
            Some(head) if same => {
                if let Some(slot) = heads.get_mut(at as usize) {
                    *slot = head;
                }
            }
            _ => run = Some(at),
        }
    }
    let out = cx.new_array();
    // The place of the pair with the head `i` in `out`.
    let mut places: Vec<u64> = vec![0; heads.len()];
    for (i, &head) in heads.iter().enumerate() {
        cx.poll_interrupt()?;
        let [name, value] = pair(cx, list, 2 * i as u64)?;
        if head as usize == i {
            if let Some(place) = places.get_mut(i) {
                *place = len(cx, out);
            }
            push(cx, out, [name, value])?;
            continue;
        }
        let place = places.get(head as usize).copied().unwrap_or_default();
        let [_, before] = pair(cx, out, place)?;
        let all = join(cx, name, before, value)?;
        super::put_slot(cx, out, place + 1, all)?;
    }
    Ok(out)
}

/// The pairs of `list` in the order of their names; pairs with one name keep their order.
fn order_of<'s>(cx: &mut Cx<'s>, list: Local<'s, JsArray>) -> JsResult<Vec<u32>> {
    let count = (len(cx, list) / 2) as u32;
    let mut order: Vec<u32> = (0..count).collect::<Vec<u32>>();
    let mut spare: Vec<u32> = Vec::with_capacity(order.len());
    sort_names(cx, list, &mut order, &mut spare)?;
    Ok(order)
}

/// Puts the pairs `order` in order: a merge sort, and not the one of the standard library. A program can make
/// a list with no limit and with long names, so each comparison takes its part of the interrupt budget, and a
/// termination ends the sort.
fn sort_names<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    order: &mut [u32],
    spare: &mut Vec<u32>,
) -> JsResult<()> {
    if order.len() < 2 {
        return Ok(());
    }
    let (a, b) = order.split_at_mut(order.len() / 2);
    sort_names(cx, list, a, spare)?;
    sort_names(cx, list, b, spare)?;
    let (mut a, mut b) = (&*a, &*b);
    if let (Some(&last), Some(&first)) = (a.last(), b.first())
        && order_of_names(cx, list, last, first)?.is_le()
    {
        // In order as they are: a sorted list takes 1 comparison for each pair.
        return Ok(());
    }
    spare.clear();
    while let (Some((&first, rest_a)), Some((&second, rest_b))) = (a.split_first(), b.split_first())
    {
        if order_of_names(cx, list, first, second)?.is_gt() {
            spare.push(second);
            b = rest_b;
        } else {
            spare.push(first);
            a = rest_a;
        }
    }
    spare.extend_from_slice(a);
    spare.extend_from_slice(b);
    order.copy_from_slice(spare);
    Ok(())
}

/// The order of the names of the pairs `a` and `b`.
fn order_of_names<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    a: u32,
    b: u32,
) -> JsResult<Ordering> {
    let (a, b) = (flat_name(cx, list, a)?, flat_name(cx, list, b)?);
    cx.poll_interrupt()?;
    poll_units(cx, cx.string_len(a).min(cx.string_len(b)))?;
    Ok(cmp_units(cx.json_units(a), cx.json_units(b)))
}

/// The name of the pair `i`, flat.
fn flat_name<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    i: u32,
) -> JsResult<Local<'s, FlatStr>> {
    let name = super::slot(cx, list, 2 * u64::from(i))?;
    match name.as_string() {
        Some(name) => cx.flatten(name),
        None => Err(no_string(cx)),
    }
}

/// undici `headersListSortAndCombine` of `list`: a new list.
pub(super) fn sorted<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsArray>> {
    let count = (len(cx, list) / 2) as usize;
    if count <= PAIRS {
        return sorted_few(cx, list, count);
    }
    let mut out = ListBuilder::new();
    let mut last: Option<[Local<'s>; 2]> = None;
    for at in order_of(cx, list)? {
        cx.poll_interrupt()?;
        let [name, value] = pair(cx, list, 2 * u64::from(at))?;
        if let Some([before, all]) = last {
            let cookie = name
                .as_string()
                .map(|s| is_text(cx, s, SET_COOKIE))
                .transpose()?;
            if cx.is_strictly_equal(before, name) && cookie != Some(true) {
                last = Some([before, join(cx, name, all, value)?]);
                continue;
            }
            out.extend(cx, &[before, all])?;
        }
        last = Some([name, value]);
    }
    out.extend(cx, last.as_ref().map_or(&[], |pair| pair.as_slice()))?;
    out.finish(cx)
}

/// [`sorted`] of at most [`PAIRS`] pairs.
fn sorted_few<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    pairs: usize,
) -> JsResult<Local<'s, JsArray>> {
    // The pairs in order: `names[i]` with `values[i]`.
    let empty = cx.new_string("")?;
    let empty = cx.flatten(empty)?;
    let mut names = [empty; PAIRS];
    let mut values = [Local::<'s, JsString>::from(empty); PAIRS];
    let mut count = 0usize;
    for i in 0..pairs as u32 {
        let name = flat_name(cx, list, i)?;
        let Some(value) = super::slot(cx, list, 2 * u64::from(i) + 1)?.as_string() else {
            return Err(no_string(cx));
        };
        // The place after the last name that is not above `name`: equal names keep their order.
        let units = cx.string_len(name);
        let mut at = count;
        let mut same = false;
        while let Some(&before) = at.checked_sub(1).and_then(|i| names.get(i)) {
            poll_units(cx, units)?;
            match cmp_units(cx.json_units(before), cx.json_units(name)) {
                Ordering::Greater => at -= 1,
                order => {
                    same = order.is_eq();
                    break;
                }
            }
        }
        if same && !is_text(cx, name.into(), SET_COOKIE)? {
            if let Some(slot) = at.checked_sub(1).and_then(|i| values.get_mut(i)) {
                *slot = join_strings(cx, name.into(), *slot, value)?;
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
    Ok(cx.new_record(out.get(..2 * count).unwrap_or_default()))
}
