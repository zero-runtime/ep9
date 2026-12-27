//! The init objects of the fetch classes: the reads of a dictionary, and a HeadersInit as a header
//! list (undici 7.30.1, node v24.22.1: `webidl.dictionaryConverter`, `webidl.converters.HeadersInit`,
//! `fill` and `appendHeader` of lib/web/fetch/headers.js; MIT).
//!
//! ```text
//!  init ─► Dict::get(key), once for each key in undici's order
//!     a plain object ─► its fields, read at once      while no code of the program can have run
//!     else           ─► a [[Get]]
//!
//!  a HeadersInit ─► read v[Symbol.iterator]
//!     a Headers with the first `entries`  ─► its list, shared (copy on write)
//!     a function: a sequence of pairs     ─► the pairs, all converted, then all checked
//!     else: a record                      ─► the same, key by key
//! ```
//!
//! | Short way | Why it gives what the steps give |
//! |---|---|
//! | the fields of a plain object | a data property is read with no code, and [`Dict::stale`] ends it at the first conversion that can run code |
//! | a record of primitives ([`header_record`]), an Array of pairs of strings ([`pairs_of_arrays`]) | no code runs; at the first value that is wrong nothing has changed, and the steps start again and throw |

use ep9_vm::{
    COLLECTION_IDS, Cx, IntrinsicId, JsArray, JsKey, JsObject, JsResult, JsString, Local,
    WellKnownSymbol,
};

use super::class::{Item, Lib, Obj};
use super::headers::{
    FLAG_HAS_EMPTY, FLAG_SHARED, FLAGS, LowerNames, Normal, checked_name, checked_value, list_in,
    normal_value,
};
use super::list::{self, ListBuilder, header_record, is_text};
use super::put_slot;
use super::webidl::{ArgPlace, Within, byte_string, exception};

/// The most fields of an init that are read at once.
const FIELDS: usize = 8;

/// A dictionary: an init object, or none (each key reads undefined).
pub(super) struct Dict<'s> {
    object: Option<Local<'s, JsObject>>,
    proto: Local<'s>,
    fields: [(Local<'s, JsKey>, Local<'s>); FIELDS],
    /// The count of the fields while they stand for the object.
    count: Option<usize>,
}

impl<'s> Dict<'s> {
    /// `init` is undefined, null or an object.
    pub(super) fn of(cx: &mut Cx<'s>, init: Local<'s>) -> JsResult<Dict<'s>> {
        let filler = cx.well_known_symbol(WellKnownSymbol::ITERATOR).into();
        let mut dict = Dict {
            object: init.as_object(),
            proto: Local::null(),
            fields: [(filler, Local::undefined()); FIELDS],
            count: None,
        };
        if let Some(o) = dict.object {
            dict.count = cx.own_data_fields(o, &mut dict.fields);
            if dict.count.is_some() {
                // (a plain object: no trap)
                dict.proto = cx.get_prototype_of(o)?;
            }
        }
        Ok(dict)
    }

    /// `init[key]`
    pub(super) fn get(&mut self, cx: &mut Cx<'s>, key: Local<'s, JsKey>) -> JsResult<Local<'s>> {
        let Some(o) = self.object else {
            return Ok(Local::undefined());
        };
        if let Some(count) = self.count {
            let mut own = self.fields.iter().take(count);
            if let Some(&(_, v)) = own.find(|(k, _)| k.is_same_bits(&key)) {
                return Ok(v);
            }
            let no_such = match self.proto.as_object() {
                Some(proto) => cx.reads_undefined(proto, key),
                None => true,
            };
            if no_such {
                return Ok(Local::undefined());
            }
            // (a getter of a prototype can run)
            self.count = None;
        }
        cx.get(o, key)
    }

    /// Code of the program can have run: from now on each key is a `[[Get]]`.
    pub(super) fn stale(&mut self) {
        self.count = None;
    }

    /// [`Dict::stale`] after the conversion of `v`, which runs code only for an object.
    pub(super) fn converted(&mut self, v: Local<'s>) {
        if v.is_object() {
            self.stale();
        }
    }
}

/// A converted HeadersInit.
pub(super) struct InitList<'s> {
    pub(super) list: Local<'s, JsArray>,
    /// [`FLAG_SHARED`], [`FLAG_HAS_EMPTY`].
    pub(super) flags: u32,
    /// Each name and value is checked and in its normal form; else [`InitList::check`] comes later.
    checked: bool,
    /// The list has the content type of the body.
    pub(super) typed: bool,
    /// No code of the program ran.
    pub(super) quiet: bool,
}

impl<'s> InitList<'s> {
    fn made(list: Local<'s, JsArray>, flags: u32, typed: bool) -> InitList<'s> {
        InitList {
            list,
            flags,
            checked: true,
            typed,
            quiet: true,
        }
    }

    fn raw(list: Local<'s, JsArray>, quiet: bool) -> InitList<'s> {
        InitList {
            list,
            flags: 0,
            checked: false,
            typed: false,
            quiet,
        }
    }

    /// The header list `list` of `o`, whose field `flags_at` has the flags `flags`: both share it from
    /// now on.
    pub(super) fn shared(
        cx: &mut Cx<'s>,
        o: &Obj<'s>,
        list: Local<'s, JsArray>,
        flags_at: usize,
        flags: u32,
    ) -> InitList<'s> {
        if flags & FLAG_SHARED == 0 {
            o.set_int(cx, flags_at, flags | FLAG_SHARED);
        }
        InitList::made(list, FLAG_SHARED | flags & FLAG_HAS_EMPTY, false)
    }

    /// `fill` and `appendHeader` on the converted pairs: checks each pair in order, as `Headers.append`,
    /// and writes its normal form back.
    pub(super) fn check(mut self, cx: &mut Cx<'s>, lib: Lib<'s>) -> JsResult<InitList<'s>> {
        if self.checked {
            return Ok(self);
        }
        let names = lib.names(cx);
        let len = list::len(cx, self.list);
        let mut i = 0;
        while i < len {
            cx.poll_interrupt()?;
            let [name, value] = list::pair(cx, self.list, i)?;
            let (Some(name), Some(value)) = (name.as_string(), value.as_string()) else {
                // The mark of a pair that is not 2 long: its length.
                let count = name.as_number().unwrap_or_default();
                let text = format!("expected name/value pair to be length 2, found {count}.");
                return Err(exception(cx, "Headers constructor", &text));
            };
            // (both ByteStrings; undici tests the name first)
            let name = checked_name(cx, names, name, "Headers.append")?;
            let value = checked_value(cx, value, "Headers.append")?;
            if cx.string_len(value) == 0 {
                self.flags |= FLAG_HAS_EMPTY;
            }
            put_slot(cx, self.list, i, name)?;
            put_slot(cx, self.list, i + 1, value)?;
            i += 2;
        }
        self.checked = true;
        Ok(self)
    }
}

/// `webidl.converters.HeadersInit(v)`, not undefined. `content_type`: the one of a body, which a new list
/// can get at once.
pub(super) fn convert<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    v: Local<'s>,
    place: ArgPlace<'_, 's>,
    content_type: Option<Local<'s, JsString>>,
) -> JsResult<InitList<'s>> {
    let Some(o) = v.as_object() else {
        return Err(exception(
            cx,
            "Headers constructor",
            "Argument 1 could not be converted to one of: sequence<sequence<ByteString>>, \
             record<ByteString, ByteString>.",
        ));
    };
    if let Some((h, list)) = Obj::plain_first(cx, lib, Item::Headers, v)
        && lib.entries_are_first(cx)
    {
        // The iterator is the first `entries`: a data property that nobody changed.
        return of_headers(cx, &h, list);
    }
    // Before the read of the iterator: a getter of the program can put the engine's own iteration back.
    if v.as_array().is_some()
        && lib.has_first_entries(cx)?
        && let Some(pairs) = pairs_of_arrays(cx, lib, v)?
    {
        return Ok(pairs);
    }
    let key = cx.well_known_symbol(WellKnownSymbol::ITERATOR).into();
    let mut quiet = cx.reads_undefined(o, key);
    let iterator = if quiet {
        Local::undefined()
    } else {
        cx.get(o, key)?
    };
    let first = lib.has_first_entries(cx)?;
    quiet &= first;
    // undici reads `Headers.prototype.entries` here, but not for a proxy.
    if !cx.is_proxy(o)
        && (if first {
            iterator.is_same_bits(&lib.item(cx, Item::Entries))
        } else {
            lib.is_entries(cx, iterator)?
        })
        && let Some((h, list)) = Obj::with_first(cx, lib, Item::Headers, v)
    {
        let mut init = of_headers(cx, &h, list)?;
        init.quiet = false;
        return Ok(init);
    }
    if iterator.is_callable() {
        return sequence(cx, v, iterator, place);
    }
    if let Some(list) = header_record(cx, lib.names(cx), o, content_type)? {
        let mut init = InitList::made(list, 0, content_type.is_some());
        init.quiet = quiet;
        return Ok(init);
    }
    record(cx, o, place)
}

/// The list `list` of the Headers `h`. undici takes its sorted entries when a value is empty: the values of a
/// name are joined, and the check trims them again.
fn of_headers<'s>(cx: &mut Cx<'s>, h: &Obj<'s>, list: Local<'s>) -> JsResult<InitList<'s>> {
    let list = list_in(cx, list)?;
    let flags = h.int(cx, FLAGS);
    if flags & FLAG_HAS_EMPTY != 0 && list::has_empty_value(cx, list)? {
        return Ok(InitList::raw(list::combined(cx, list)?, true));
    }
    Ok(InitList::shared(cx, h, list, FLAGS, flags))
}

/// The list of an Array of Arrays of 2 strings, when no code of the program runs and each pair is
/// right; `None`: the steps.
fn pairs_of_arrays<'s>(
    cx: &mut Cx<'s>,
    lib: Lib<'s>,
    v: Local<'s>,
) -> JsResult<Option<InitList<'s>>> {
    let Some(a) = v.as_array() else {
        return Ok(None);
    };
    // The iteration of `a` is the engine's own, also its `next`.
    if cx.walk(a, &COLLECTION_IDS).is_none() {
        return Ok(None);
    }
    let proto = cx.intrinsic(IntrinsicId::ArrayPrototype);
    let names = lib.names(cx);
    let len = cx.array_length(a).unwrap_or_default();
    let mut out = ListBuilder::new();
    let mut flags = 0;
    for i in 0..len {
        cx.poll_interrupt()?;
        // An Array of the same prototype with no name of its own has the same iterator.
        let Some(pair) = cx.dense_element(a, i).and_then(|p| p.as_array()) else {
            return Ok(None);
        };
        let mut items = [Local::undefined(); 2];
        if !cx.has_no_names(pair)
            || !cx.get_prototype_of(pair)?.is_same_bits(&proto)
            || !cx.array_length_is(pair, 2)
            || cx.dense_items(pair, 0, &mut items) != 2
        {
            return Ok(None);
        }
        let (Some(name), Some(value)) = (items[0].as_string(), items[1].as_string()) else {
            return Ok(None);
        };
        let (Normal::Text(name), Normal::Text(value)) = (
            LowerNames::normal(names, cx, name)?,
            normal_value(cx, value)?,
        ) else {
            return Ok(None);
        };
        if cx.string_len(value) == 0 {
            flags = FLAG_HAS_EMPTY;
        }
        out.extend(cx, &[name.into(), value.into()])?;
    }
    Ok(Some(InitList::made(out.finish(cx)?, flags, false)))
}

/// The iterator `iterator` of `v`, when it has a `next`.
fn iterator_of<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    iterator: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    let method = cx.call(iterator, v, &[])?;
    if method.is_undefined() {
        return Ok(None);
    }
    Ok(cx.get_v(method, "next")?.is_callable().then_some(method))
}

/// `const { done, value } = method.next()`: `None` at the end.
fn next_of<'s>(cx: &mut Cx<'s>, method: Local<'s>) -> JsResult<Option<Local<'s>>> {
    cx.poll_interrupt()?;
    let next = cx.get_v(method, "next")?;
    if !next.is_callable() {
        return Err(cx.throw_type_error("method.next is not a function"));
    }
    let step = cx.call(next, method, &[])?;
    if step.is_undefined_or_null() {
        let what = if step.is_null() { "null" } else { "undefined" };
        return Err(cx.throw_type_error(&format!(
            "Cannot destructure property 'done' of 'method.next(...)' as it is {what}."
        )));
    }
    let done = cx.get_v(step, "done")?;
    let value = cx.get_v(step, "value")?;
    Ok((!cx.to_boolean(done)).then_some(value))
}

/// `sequence<sequence<ByteString>>`, not checked as header names and values.
fn sequence<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    iterator: Local<'s>,
    place: ArgPlace<'_, 's>,
) -> JsResult<InitList<'s>> {
    let Some(outer) = iterator_of(cx, v, iterator)? else {
        return Err(place.error(cx, None, " is not iterable."));
    };
    let key = cx.well_known_symbol(WellKnownSymbol::ITERATOR);
    let mut out = ListBuilder::new();
    let mut index = 0;
    while let Some(item) = next_of(cx, outer)? {
        let at = place.at(Within::Item(index));
        if !item.is_object() {
            return Err(at.error(cx, Some(item), " is not iterable."));
        }
        let iterator = cx.get_v(item, key)?;
        let inner = match iterator.is_undefined_or_null() {
            true => None,
            false => iterator_of(cx, item, iterator)?,
        };
        let Some(inner) = inner else {
            return Err(at.error(cx, None, " is not iterable."));
        };
        let mut pair = [Local::undefined(); 2];
        let mut count = 0;
        while let Some(value) = next_of(cx, inner)? {
            let s = byte_string(cx, value, place.at(Within::Part(index, count)))?;
            if let Some(slot) = pair.get_mut(count) {
                *slot = s.into();
            }
            count += 1;
        }
        if count != 2 {
            // `fill` throws here, after all conversions ([`InitList::check`]).
            pair = [Local::number(count as f64), Local::undefined()];
        }
        out.extend(cx, &pair)?;
        index += 1;
    }
    Ok(InitList::raw(out.finish(cx)?, false))
}

/// `record<ByteString, ByteString>`, not checked as header names and values. Each key is converted
/// before its value is read: nothing runs after an entry that is wrong.
fn record<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    place: ArgPlace<'_, 's>,
) -> JsResult<InitList<'s>> {
    // undici: `Reflect.ownKeys` and the enumerable ones for a proxy; else all names, then all symbols,
    // which is the order of the own keys.
    let proxy = cx.is_proxy(o);
    let keys = cx.own_property_keys(o)?;
    let mut out = ListBuilder::new();
    for i in 0..cx.array_length(keys).unwrap_or_default() {
        cx.poll_interrupt()?;
        let key = cx.get_index(keys, i)?;
        let key = cx.to_property_key(key)?;
        if proxy {
            let own = cx.get_own_property(o, key)?;
            if own.is_none_or(|own| own.enumerable != Some(true)) {
                continue;
            }
        }
        let name = match key.value().is_symbol() {
            true => key.value(),
            false => cx.to_string(key.value())?.into(),
        };
        // (undici names no key for a proxy)
        let at = |at: Within<'s>| if proxy { place } else { place.at(at) };
        let name = byte_string(cx, name, at(Within::Key(key)))?;
        let item = cx.get(o, key)?;
        let value = byte_string(cx, item, at(Within::Of(key)))?;
        // undici writes the pairs to a plain object: a "__proto__" key sets nothing there.
        if is_text(cx, name, "__proto__")? {
            continue;
        }
        out.extend(cx, &[name.into(), value.into()])?;
    }
    Ok(InitList::raw(out.finish(cx)?, false))
}
