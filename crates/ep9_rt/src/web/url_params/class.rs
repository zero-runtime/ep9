//! The class `URLSearchParams`: its table, the constructor, the methods and `util.inspect`; and the
//! iterators of `entries`, `keys` and `values`.
//!
//! ```text
//!  p.get("a") ─► brand check: the private field #list, or node's error
//!   ├─ the arguments are there, each is no object and no symbol, and the list is an Array of an
//!   │  even length with no hole: the steps run here; no code of the program runs in them (but for an
//!   │  index setter on a prototype, which push calls at the same place in both forms)
//!   └─ else ─► steps.rs: node's steps one by one. They convert the arguments, throw node's errors and
//!      read a hole through the prototype chain
//!  a change ─► #text = undefined, and list_changed (url/class.rs) when the list has a URL
//! ```
//!
//! No code of the program runs while a scan runs, so the list stays as it is. `forEach` reads the list
//! again after each call of the callback. `getAll` reads it again after each push to its result: an index
//! setter on a prototype can change it.

use core::cmp::Ordering;

use ep9_vm::{
    Args, Cx, HostForm, HostTable, IntrinsicId, JsArray, JsObject, JsResult, JsStr, JsString,
    Local, ScratchList, Throw, WellKnownSymbol,
};

use super::super::class_data::Data;
use super::super::class_errors::{
    INSPECT, MIXED_BIGINT, invalid_this, no_new, push as push_text, push_items, push_value,
    too_deep, units,
};
use super::super::url::class::{FILE, inspect_with, list_changed};
use super::super::url::record::{Cursor, Item, Params, ParamsField, StepField, new_step};
use super::{
    CHUNK, Made, chunk_of, copy_list, is_plain, list_of, parse_search, plain_usv, push, serialize,
    steps,
};
use crate::node::inspect::copy_data_properties;

pub(in crate::web) fn params_class(t: &mut HostTable) {
    t.file(FILE);
    t.class("URLSearchParams", 0, new_params);
    t.getter("size", size).enumerable().short_getter::<Size>();
    t.method("append", 2, append).enumerable();
    t.method("delete", 1, delete).enumerable();
    t.method("get", 1, get).enumerable();
    t.method("getAll", 1, get_all).enumerable();
    t.method("has", 1, has).enumerable();
    t.method("set", 2, set).enumerable();
    t.method("sort", 0, sort).enumerable();
    t.method("entries", 0, entries).enumerable();
    t.method("forEach", 1, for_each).enumerable();
    t.method("keys", 0, keys).enumerable();
    t.method("values", 0, values).enumerable();
    t.method("toString", 0, to_string)
        .enumerable()
        .short::<Text>(0);
    t.method(INSPECT, 2, inspect);
    t.text(WellKnownSymbol::TO_STRING_TAG, "URLSearchParams");
    t.same(WellKnownSymbol::ITERATOR, "entries");
}

/// The members of the prototype of the iterators.
pub(in crate::web) fn iterator_members(t: &mut HostTable) {
    t.file(FILE);
    t.method("next", 0, next).enumerable().short::<Next>(0);
    t.method(INSPECT, 2, inspect_step);
    t.text(WellKnownSymbol::TO_STRING_TAG, "URLSearchParams Iterator");
}

// ---- the constructor -----------------------------------------------------------------------------------

/// `new URLSearchParams(init)`.
fn new_params<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = new_target.as_object() else {
        return Err(no_new(cx, "URLSearchParams"));
    };
    let data = Data::of(cx, &args)?;
    // (the `prototype` of the class itself cannot change)
    let proto = match target.is_same_bits(&args.callee()) {
        true => None,
        false => Some(cx.get_prototype_from_constructor(target, IntrinsicId::ObjectPrototype)?),
    };
    let (init, no) = (args.get(0), Local::undefined());
    let (list, text) = if let Some(init) = init.as_string() {
        (parse_search(cx, init)?, no)
    } else if init.is_undefined() {
        (cx.new_array(), no)
    } else {
        let made = match init.as_object() {
            Some(init) if proto.is_none() => list_of(cx, data, init)?,
            _ => Made::Steps,
        };
        let copy = match made {
            Made::List(list) => Some((list, no)),
            Made::Copy => match Params::of(cx, data, init, ParamsField::List) {
                Some((other, list)) => {
                    let text = other.get(cx, ParamsField::Text);
                    copy_list(cx, data, list)?.map(|list| (list, text))
                }
                None => None,
            },
            Made::Steps => None,
        };
        match copy {
            Some(made) => made,
            None => {
                let list = cx.new_array();
                let params = Params::make(cx, data, proto, [list.into(), no, no])?;
                steps::fill(cx, params, init)?;
                return Ok(params.o.into());
            }
        }
    };
    Ok(Params::make(cx, data, proto, [list.into(), no, text])?
        .o
        .into())
}

// ---- the receiver and its list --------------------------------------------------------------------------

/// The URLSearchParams `this` and its list, or node's ERR_INVALID_THIS.
#[inline(always)]
fn receiver<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<(Params<'s>, Local<'s>)> {
    let data = Data::of(cx, args)?;
    match Params::of(cx, data, this, ParamsField::List) {
        Some(found) => Ok(found),
        None => Err(invalid_this(cx, "URLSearchParams")),
    }
}

/// A list that a scan can take: an Array of an even length.
#[derive(Clone, Copy)]
struct Pairs<'s> {
    list: Local<'s, JsArray>,
    len: u64,
}

impl<'s> Pairs<'s> {
    #[inline(always)]
    fn of(cx: &Cx<'s>, list: Local<'s>) -> Option<Pairs<'s>> {
        let list = list.as_array()?;
        let len = cx.array_length(list).filter(|n| n.is_multiple_of(2))?;
        Some(Pairs { list, len })
    }
}

impl<'s> Params<'s> {
    pub(super) fn list(self, cx: &Cx<'s>) -> Local<'s> {
        self.get(cx, ParamsField::List)
    }

    /// The end of a change (node's `#markUpdated`): the text goes, and the URL learns of it.
    pub(super) fn changed(self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        self.set(cx, ParamsField::Text, Local::undefined());
        self.tell(cx)
    }

    /// Tells the URL of the list, if it has one, that its search is old.
    pub(super) fn tell(self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        if let Some(url) = self.get(cx, ParamsField::Url).as_object() {
            list_changed(cx, self.data, url)?;
        }
        Ok(Local::undefined())
    }
}

/// The text of the list, which the first `toString` after a change keeps.
pub(in crate::web) fn text_of<'s>(
    cx: &mut Cx<'s>,
    params: Params<'s>,
) -> JsResult<Local<'s, JsString>> {
    if let Some(text) = params.get(cx, ParamsField::Text).as_string() {
        return Ok(text);
    }
    let list = params.list(cx);
    let text = match serialize(cx, list)? {
        Some(text) => text,
        None => steps::serialize(cx, list)?,
    };
    params.set(cx, ParamsField::Text, text);
    Ok(text)
}

/// The name, and the value when there is one, that a scan looks for.
struct Want<'s> {
    name: Local<'s, JsString>,
    value: Option<Local<'s, JsString>>,
}

impl<'s> Want<'s> {
    /// The arguments of `get`, `getAll`, `has` and `delete` (`with_value`: the last 2 have a value
    /// argument, and `undefined` is none). `None`: there is none, or its ToString can run code.
    fn new(cx: &mut Cx<'s>, args: &Args<'s>, with_value: bool) -> JsResult<Option<Want<'s>>> {
        let (name, value) = (args.get(0), args.get(1));
        if args.is_empty() || !is_plain(name) || (with_value && !is_plain(value)) {
            return Ok(None);
        }
        let name = plain_usv(cx, name)?;
        let value = if with_value && !value.is_undefined() {
            Some(plain_usv(cx, value)?)
        } else {
            None
        };
        Ok(Some(Want { name, value }))
    }

    /// Whether the pair (`name`, `value`) of a list is one of these.
    fn is(&self, cx: &Cx<'s>, [name, value]: [Local<'s>; 2]) -> bool {
        cx.is_strictly_equal(name, self.name)
            && self.value.is_none_or(|v| cx.is_strictly_equal(value, v))
    }
}

/// Runs `each` with the index and the values of each pair of the list, until it gives true. `None`
/// when a pair has a hole; else whether `each` gave true. No JS runs.
fn scan<'s>(
    cx: &mut Cx<'s>,
    pairs: Pairs<'s>,
    mut each: impl FnMut(&mut Cx<'s>, u64, [Local<'s>; 2]) -> JsResult<bool>,
) -> JsResult<Option<bool>> {
    let mut items = [Local::undefined(); CHUNK];
    let mut from = 0;
    while from < pairs.len {
        cx.poll_interrupt()?;
        let Some(items) = chunk_of(cx, pairs.list, from, pairs.len, &mut items) else {
            return Ok(None);
        };
        for pair in items.as_chunks::<2>().0 {
            if each(cx, from, *pair)? {
                return Ok(Some(true));
            }
            from += 2;
        }
    }
    Ok(Some(false))
}

/// Whether the list has no hole. A change asks before its first write.
fn is_dense<'s>(cx: &mut Cx<'s>, pairs: Pairs<'s>) -> JsResult<bool> {
    Ok(scan(cx, pairs, |_, _, _| Ok(false))?.is_some())
}

/// `append(name, value)`.
fn append<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (params, list) = receiver(cx, this, &args)?;
    let (name, value) = (args.get(0), args.get(1));
    if args.len() >= 2 && is_plain(name) && is_plain(value) {
        let name = plain_usv(cx, name)?;
        let value = plain_usv(cx, value)?;
        if let Some(pairs) = Pairs::of(cx, list) {
            push(cx, pairs.list, name, value)?;
            return params.changed(cx);
        }
    }
    steps::append(cx, params, &args)
}

/// Keeps the pairs of the list for which `keep` gives true, in place, and gives their count of
/// items. The list has no hole, so each write is the one of an own element.
fn compact<'s>(
    cx: &mut Cx<'s>,
    pairs: Pairs<'s>,
    mut keep: impl FnMut(&mut Cx<'s>, u64, [Local<'s>; 2]) -> JsResult<bool>,
) -> JsResult<u64> {
    let list = pairs.list;
    let mut write = 0;
    scan(cx, pairs, |cx, at, pair| {
        if keep(cx, at, pair)? {
            if write != at {
                cx.set_index(list, write, pair[0], true)?;
                cx.set_index(list, write + 1, pair[1], true)?;
            }
            write += 2;
        }
        Ok(false)
    })?;
    if write != pairs.len {
        cx.set(list, "length", Local::number(write as f64), true)?;
    }
    Ok(write)
}

/// `delete(name, value)`.
fn delete<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (params, list) = receiver(cx, this, &args)?;
    let mut found = false;
    if let Some(want) = Want::new(cx, &args, true)?
        && let Some(pairs) = Pairs::of(cx, list)
        && let Some(_) = scan(cx, pairs, |cx, _, pair| {
            found |= want.is(cx, pair);
            Ok(false)
        })?
    {
        if found {
            compact(cx, pairs, |cx, _, pair| Ok(!want.is(cx, pair)))?;
            return params.changed(cx);
        }
        return params.tell(cx);
    }
    steps::delete(cx, params, &args)
}

/// `get(name)`.
fn get<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (params, list) = receiver(cx, this, &args)?;
    let mut value = Local::null();
    if let Some(want) = Want::new(cx, &args, false)?
        && let Some(pairs) = Pairs::of(cx, list)
        && let Some(_) = scan(cx, pairs, |cx, _, pair| {
            let found = want.is(cx, pair);
            if found {
                value = pair[1];
            }
            Ok(found)
        })?
    {
        return Ok(value);
    }
    steps::get(cx, params, &args)
}

/// `getAll(name)`.
fn get_all<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (params, list) = receiver(cx, this, &args)?;
    if let Some(want) = Want::new(cx, &args, false)?
        && let Some(Pairs { list, len }) = Pairs::of(cx, list)
    {
        let out = cx.new_array();
        let mut items = [Local::undefined(); CHUNK];
        let mut from = 0;
        while from < len {
            cx.poll_interrupt()?;
            let Some(items) = chunk_of(cx, list, from, len, &mut items) else {
                let len = Local::number(len as f64);
                steps::get_all_from(cx, list.into(), want.name, out, (from, len))?;
                return Ok(out.into());
            };
            for &pair in items.as_chunks::<2>().0 {
                from += 2;
                if want.is(cx, pair) {
                    // The steps of push. An index setter on a prototype can change the list there,
                    // so the items after this pair are read again.
                    push_items(cx, out.into(), &[pair[1]])?;
                    break;
                }
            }
        }
        return Ok(out.into());
    }
    steps::get_all(cx, params, &args)
}

/// `has(name, value)`.
fn has<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (params, list) = receiver(cx, this, &args)?;
    if let Some(want) = Want::new(cx, &args, true)?
        && let Some(pairs) = Pairs::of(cx, list)
        && let Some(found) = scan(cx, pairs, |cx, _, pair| Ok(want.is(cx, pair)))?
    {
        return Ok(Local::boolean(found));
    }
    steps::has(cx, params, &args)
}

/// `set(name, value)`.
fn set<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (params, list) = receiver(cx, this, &args)?;
    let value = args.get(1);
    if args.len() >= 2
        && is_plain(value)
        && let Some(want) = Want::new(cx, &args, false)?
    {
        let value = plain_usv(cx, value)?;
        if let Some(pairs) = Pairs::of(cx, list)
            && is_dense(cx, pairs)?
        {
            // The first pair of the name gets the value, the others go.
            let mut found = false;
            compact(cx, pairs, |cx, at, pair| {
                if !want.is(cx, pair) {
                    return Ok(true);
                }
                if found {
                    return Ok(false);
                }
                found = true;
                // No pair before the first one went, so its place is `at`.
                cx.set_index(pairs.list, at + 1, value, true)?;
                Ok(true)
            })?;
            if !found {
                push(cx, pairs.list, want.name, value)?;
            }
            return params.changed(cx);
        }
    }
    steps::set(cx, params, &args)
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

/// From so many pairs on [`sorted`] splits a list; a shorter one takes some 10 ms.
const LONG: usize = if cfg!(test) { 1 << 10 } else { 1 << 18 };
/// The pairs of a part of a long list if the parts are equal, and the most parts.
const PART: usize = LONG / 64;
const PARTS: usize = 256;
/// How many names of the sample stand for a part.
const SAMPLES: usize = 8;

/// The order of the names of the pairs `a` and `b` of `items`.
#[inline(always)]
fn cmp_names<'s>(
    cx: &mut Cx<'s>,
    items: &ScratchList<'s>,
    failed: &mut Option<Throw>,
    [a, b]: [u32; 2],
) -> Ordering {
    let mut flat = |pair: u32| {
        let name = items.get(2 * pair as usize).as_string()?;
        // Flat already: no allocation.
        cx.flatten(name).map_err(|t| *failed = Some(t)).ok()
    };
    let (a, b) = (flat(a), flat(b));
    match (a, b) {
        (Some(a), Some(b)) => cmp_units(cx.json_units(a), cx.json_units(b)),
        _ => Ordering::Equal,
    }
}

/// The numbers of the pairs of `items` (a flat name and a value each) in the order of the names, stable.
/// A list has no limit, so a long sort asks for an interrupt: it splits the list by names of a sample
/// (equal names go to one part, in their order) and sorts each part.
fn sorted<'s>(cx: &mut Cx<'s>, items: &ScratchList<'s>) -> JsResult<Vec<u32>> {
    let mut failed = None;
    let mut order: Vec<u32> = (0..(items.len() / 2) as u32).collect();
    // The start of each part, then its end.
    let mut ends = vec![order.len()];
    if order.len() >= LONG {
        let parts = (order.len() / PART).min(PARTS);
        let every = order.len() / (SAMPLES * parts);
        let mut sample: Vec<u32> = order.iter().copied().step_by(every).collect();
        sample.sort_by(|&a, &b| cmp_names(cx, items, &mut failed, [a, b]));
        let first: Vec<u32> = sample.into_iter().step_by(SAMPLES).skip(1).collect();
        let mut part_of = Vec::with_capacity(order.len());
        ends = vec![0; first.len() + 2];
        for pairs in order.chunks(CHUNK) {
            cx.poll_interrupts(pairs.len() as u32)?;
            for &pair in pairs {
                let part = first.partition_point(|&name| {
                    cmp_names(cx, items, &mut failed, [name, pair]).is_le()
                });
                part_of.push(part as u16);
                if let Some(count) = ends.get_mut(part + 1) {
                    *count += 1;
                }
            }
        }
        let mut start = 0;
        for count in &mut ends {
            start += *count;
            *count = start;
        }
        for (pair, part) in (0..).zip(part_of) {
            if let Some(at) = ends.get_mut(usize::from(part)) {
                if let Some(slot) = order.get_mut(*at) {
                    *slot = pair;
                }
                *at += 1;
            }
        }
    }
    let (mut rest, mut from) = (order.as_mut_slice(), 0);
    for end in ends {
        let Some((part, after)) = rest.split_at_mut_checked(end - from) else {
            break;
        };
        cx.poll_interrupts(part.len() as u32)?;
        part.sort_by(|&a, &b| cmp_names(cx, items, &mut failed, [a, b]));
        (rest, from) = (after, end);
    }
    match failed {
        Some(t) => Err(t),
        None => Ok(order),
    }
}

/// `sort()`: a stable sort of the pairs by name, in code units.
fn sort<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (params, list) = receiver(cx, this, &args)?;
    if let Some(pairs) = Pairs::of(cx, list) {
        // The items of the list with flat names, rooted while the sort moves only their numbers.
        let items = cx.scratch_list();
        let mut in_order = true;
        let mut before = None;
        let whole = scan(cx, pairs, |cx, _, [name, value]| {
            let Some(name) = name.as_string() else {
                return Ok(true);
            };
            let name = cx.flatten(name)?;
            if let Some(before) = before.replace(name) {
                in_order &= cmp_units(cx.json_units(before), cx.json_units(name)).is_le();
            }
            items.push(name);
            items.push(value);
            Ok(false)
        })?;
        if whole == Some(false) {
            if !in_order {
                let order = sorted(cx, &items)?;
                for (to, &pair) in order.iter().enumerate() {
                    if to % 64 == 0 {
                        cx.poll_interrupts(64)?;
                    }
                    let (to, pair) = (2 * to as u64, 2 * pair as usize);
                    cx.set_index(pairs.list, to, items.get(pair), true)?;
                    cx.set_index(pairs.list, to + 1, items.get(pair + 1), true)?;
                }
            }
            return params.changed(cx);
        }
    }
    steps::sort(cx, params)
}

/// `forEach(callback, thisArg)`.
fn for_each<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (params, _) = receiver(cx, this, &args)?;
    let (callback, this_arg) = (args.get(0), args.get(1));
    let mut from = 0u64;
    if cx.is_callable(callback) {
        let call = cx.callback(callback, this_arg);
        // The callback can change the list, or give the URL another one.
        while let Some(pairs) = Pairs::of(cx, params.list(cx)) {
            cx.poll_interrupt()?;
            if from >= pairs.len {
                return Ok(Local::undefined());
            }
            let mut pair = [Local::undefined(); 2];
            if cx.dense_items(pairs.list, from, &mut pair) != 2 {
                break;
            }
            let [name, value] = pair;
            cx.call_back(&call, [value, name, this])?;
            from += 2;
        }
    }
    steps::for_each(cx, params, from, (callback, this_arg))
}

/// `get size`.
fn size<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, list) = receiver(cx, this, &args)?;
    let len = steps::length_of(cx, list)?;
    let len = steps::number_of(cx, len)?;
    Ok(Local::number(len / 2.0))
}

/// The field `field` of the URLSearchParams `this` with the shape that the constructor gives.
#[inline(always)]
fn field_for_form<'s>(
    cx: &Cx<'s>,
    this: Local<'s>,
    data: Local<'s>,
    field: ParamsField,
) -> Option<Local<'s>> {
    let like = Data::from(data)?
        .item(cx, Item::LikeParams as u64)
        .as_object()?;
    cx.field_of(this, like, field as usize)
}

struct Size;

impl HostForm for Size {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let list = field_for_form(cx, this, data, ParamsField::List)?;
        Some(Local::number(cx.array_length(list)? as f64 / 2.0))
    }
}

/// The text of the last `toString`, if the list did not change since.
struct Text;

impl HostForm for Text {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let text = field_for_form(cx, this, data, ParamsField::Text)?;
        text.is_string().then_some(text)
    }
}

/// `toString()`.
fn to_string<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (params, _) = receiver(cx, this, &args)?;
    Ok(text_of(cx, params)?.into())
}

/// Whether the `size` getter of the URLSearchParams `params` and ToString of it are the ones of the class
/// and give what `list` holds, and `list` is not empty: nobody sees when they run.
///
/// | Guard | Why |
/// |---|---|
/// | a plain object with no own property | no `size` or `toString` of its own, no proxy |
/// | its prototypes are the one of the class, then %Object.prototype% | where the 3 names are looked up |
/// | `size` and `toString` of the class are the first ones | no patch |
/// | neither prototype has `Symbol.toPrimitive` | ToString reads it before `toString` |
/// | `list` has strings only, and no hole | a hole reads the prototype chain, and the text of another |
/// |  | value (a getter of a prototype can bring one) throws or runs code |
pub(in crate::web) fn is_plain_list<'s>(
    cx: &mut Cx<'s>,
    params: Params<'s>,
    list: Local<'s>,
) -> JsResult<bool> {
    let Some(pairs) = Pairs::of(cx, list).filter(|pairs| pairs.len != 0) else {
        return Ok(false);
    };
    let data = params.data;
    let proto = data.object(cx, Item::ParamsProto as u64)?;
    let object_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let plain = cx.own_data_fields(params.o, &mut []) == Some(0)
        && cx.get_prototype_of(params.o)?.is_same_bits(&proto)
        && cx.get_prototype_of(proto)?.is_same_bits(&object_proto);
    if !plain {
        return Ok(false);
    }
    let to_primitive = cx.well_known_symbol(WellKnownSymbol::TO_PRIMITIVE);
    let key = data.key(cx, Item::SizeKey as u64)?;
    let size = cx.get_own_property(proto, key)?.and_then(|d| d.get);
    let key = data.key(cx, Item::ToStringKey as u64)?;
    let text = cx.get_own_property(proto, key)?.and_then(|d| d.value);
    let is = |f: Option<Local<'s>>, first: Local<'s>| f.is_some_and(|f| f.is_same_bits(&first));
    let plain = is(size, data.item(cx, Item::Size as u64))
        && is(text, data.item(cx, Item::ToString as u64))
        && !cx.has_own_property(proto, to_primitive)?
        && !cx.has_own_property(object_proto, to_primitive)?;
    let no_string =
        |_: &mut Cx<'s>, _, pair: [Local<'s>; 2]| Ok(!pair.iter().all(|v| v.is_string()));
    Ok(plain && scan(cx, pairs, no_string)? == Some(false))
}

// ---- the iterators --------------------------------------------------------------------------------------

/// The kinds of an iterator ([`StepField::Kind`]).
const NAMES: i32 = 0;
const VALUES: i32 = 1;
const PAIRS: i32 = 2;

/// `keys()`.
fn keys<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (params, _) = receiver(cx, this, &args)?;
    new_step(cx, params, NAMES)
}

/// `values()`.
fn values<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (params, _) = receiver(cx, this, &args)?;
    new_step(cx, params, VALUES)
}

/// `entries()`.
fn entries<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (params, _) = receiver(cx, this, &args)?;
    new_step(cx, params, PAIRS)
}

/// The iterator `this`, its list, its kind and its index.
fn step_receiver<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<(Cursor<'s>, Local<'s>, i32, u64)> {
    let data = Data::of(cx, args)?;
    if let Some((step, params)) = Cursor::of(cx, data, this, StepField::Params)
        && let Some((_, list)) = Params::of(cx, data, params, ParamsField::List)
    {
        let kind = step.get(cx, StepField::Kind).as_int32().unwrap_or(PAIRS);
        let index = step.get(cx, StepField::Index).as_number().unwrap_or(0.0);
        return Ok((step, list, kind, index as u64));
    }
    Err(invalid_this(cx, "URLSearchParamsIterator"))
}

/// [`next`] for a list with no hole: then a step of a loop has no host frame.
struct Next;

impl HostForm for Next {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _: Local<'s>,
    ) -> Option<Local<'s>> {
        let data = Data::from(data)?;
        let (step, params) = Cursor::of(cx, data, this, StepField::Params)?;
        let (_, list) = Params::of(cx, data, params, ParamsField::List)?;
        let len = cx.array_length(list)? as f64;
        let index = step.get(cx, StepField::Index).as_number()?;
        if index >= len {
            return Some(cx.create_iterator_result(Local::undefined(), true).into());
        }
        let mut pair = [Local::undefined(); 2];
        if cx.dense_items(list, index as u64, &mut pair) != 2 {
            return None;
        }
        let [name, value] = pair;
        let v = match step.get(cx, StepField::Kind).as_int32()? {
            NAMES => name,
            VALUES => value,
            // (it throws only for a list that is too long)
            _ => cx.create_array_from_list(&pair).ok()?.into(),
        };
        let result = cx.create_iterator_result(v, false);
        step.set(cx, StepField::Index, Local::number(index + 2.0));
        Some(result.into())
    }
}

/// `next()` of an iterator.
fn next<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (step, list, kind, index) = step_receiver(cx, this, &args)?;
    let len = match cx.array_length(list) {
        Some(len) => len as f64,
        None => {
            let len = steps::length_of(cx, list)?;
            steps::number_of(cx, len)?
        }
    };
    if index as f64 >= len {
        return Ok(cx.create_iterator_result(Local::undefined(), true).into());
    }
    let mut pair = [Local::undefined(); 2];
    if cx.dense_items(list, index, &mut pair) != 2 {
        // A hole, or a list that is no Array: node reads both items for each kind.
        for (i, slot) in (index..).zip(&mut pair) {
            *slot = steps::item(cx, list, i)?;
        }
    }
    // (after the reads: a throw of one of them leaves the iterator where it is)
    step.set(cx, StepField::Index, Local::number((index + 2) as f64));
    let [name, value] = pair;
    let v = match kind {
        NAMES => name,
        VALUES => value,
        _ => cx.create_array_from_list(&pair)?.into(),
    };
    Ok(cx.create_iterator_result(v, false).into())
}

// ---- util.inspect ----------------------------------------------------------------------------------------

/// `ctx.stylize('[Object]', 'special')`: the text of an object below the depth.
fn below_depth<'s>(cx: &mut Cx<'s>, ctx: Local<'s>) -> JsResult<Local<'s>> {
    let stylize = cx.get_v(ctx, "stylize")?;
    if !stylize.is_callable() {
        return Err(cx.throw_type_error("ctx.stylize is not a function"));
    }
    let object = cx.new_string("[Object]")?;
    let special = cx.new_string("special")?;
    cx.call(stylize, ctx, &[object.into(), special.into()])
}

/// `{ ...ctx }`, with one level of depth less.
fn inner_options<'s>(
    cx: &mut Cx<'s>,
    depth: Local<'s>,
    ctx: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let options = cx.new_object();
    if !ctx.is_undefined_or_null() {
        let from = cx.to_object(ctx)?;
        copy_data_properties(cx, options, from)?;
    }
    if !depth.is_null() {
        // `recurseTimes - 1`
        let Some(depth) = cx.to_numeric(depth)?.as_number() else {
            return Err(cx.throw_type_error(MIXED_BIGINT));
        };
        cx.put(options, "depth", Local::number(depth - 1.0))?;
    }
    Ok(options)
}

/// The UTF-16 length of `text` with no color codes (`/\u001b\[\d\d?m/g`).
fn plain_length(text: &str) -> usize {
    let mut length = text.encode_utf16().count();
    for (at, _) in text.match_indices("\u{1b}[") {
        let code = text.as_bytes().get(at + 2..).unwrap_or_default();
        length -= match code {
            [b'0'..=b'9', b'm', ..] => 4,
            [b'0'..=b'9', b'0'..=b'9', b'm', ..] => 5,
            _ => 0,
        };
    }
    length
}

/// `[util.inspect.custom](recurseTimes, ctx)` of a URLSearchParams.
fn inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, list) = receiver(cx, this, &args)?;
    let (depth, ctx) = (args.get(0), args.get(1));
    if too_deep(depth) {
        return below_depth(cx, ctx);
    }
    let options = inner_options(cx, depth, ctx)?;
    let mut shown: Vec<String> = Vec::new();
    let mut at = 0;
    while steps::is_below(cx, at, list)? {
        let mut pair = [const { String::new() }; 2];
        for (i, slot) in (at..).zip(&mut pair) {
            let v = steps::item(cx, list, i)?;
            *slot = inspect_with(cx, v, options.into())?;
        }
        shown.push(pair.join(" => "));
        at += 2;
    }
    // (the separators of the items: ", ")
    let length = shown.iter().map(|s| plain_length(s) + 2).sum::<usize>() as f64 - 2.0;
    let width = cx.get_v(ctx, "breakLength")?;
    let is_long = length > steps::number_of(cx, width)?;
    let class = cx.get_v(this, "constructor")?;
    let name = cx.get_v(class, "name")?;
    let mut text = Vec::new();
    push_value(cx, &mut text, name)?;
    if is_long {
        push_text(&mut text, &format!(" {{\n  {} }}", shown.join(",\n  ")));
    } else if shown.is_empty() {
        push_text(&mut text, " {}");
    } else {
        push_text(&mut text, &format!(" {{ {} }}", shown.join(", ")));
    }
    Ok(cx.new_string_utf16(&text)?.into())
}

/// `[util.inspect.custom](recurseTimes, ctx)` of an iterator: the items that are left.
fn inspect_step<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, list, kind, from) = step_receiver(cx, this, &args)?;
    let (depth, ctx) = (args.get(0), args.get(1));
    if too_deep(depth) {
        return below_depth(cx, ctx);
    }
    let options = inner_options(cx, depth, ctx)?;
    let out = cx.new_array();
    let mut at = from;
    let mut name = Local::undefined();
    while steps::is_below(cx, at, list)? {
        let is_name = (at - from).is_multiple_of(2);
        let v = match (kind, is_name) {
            (NAMES, true) => Some(steps::item(cx, list, at)?),
            (VALUES, false) => Some(steps::item(cx, list, at)?),
            (PAIRS, true) => {
                name = steps::item(cx, list, at)?;
                None
            }
            (PAIRS, false) => {
                let value = steps::item(cx, list, at)?;
                Some(cx.create_array_from_list(&[name, value])?.into())
            }
            _ => None,
        };
        if let Some(v) = v {
            push_items(cx, out.into(), &[v])?;
        }
        at += 1;
    }
    let has_break = inspect_with(cx, out.into(), options.into())?.contains('\n');
    let mut shown: Vec<String> = Vec::new();
    for i in 0..cx.array_length(out).unwrap_or(0) {
        cx.poll_interrupt()?;
        let v = cx.get_index(out, i)?;
        shown.push(inspect_with(cx, v, options.into())?);
    }
    let (before, between) = if has_break {
        ("\n  ", ",\n  ")
    } else {
        (" ", ", ")
    };
    let tag = cx.get_v(this, cx.well_known_symbol(WellKnownSymbol::TO_STRING_TAG))?;
    let mut text = units("");
    push_value(cx, &mut text, tag)?;
    push_text(&mut text, &format!(" {{{before}{} }}", shown.join(between)));
    Ok(cx.new_string_utf16(&text)?.into())
}
