//! `URLSearchParams` and its iterators as host functions (a port of the class of node v24.22.1's
//! `lib/internal/url.js` and of the `encodeStr` of its `lib/internal/querystring.js`, MIT), over lists
//! `[name, value, name, value, ..]`.
//!
//! ```text
//!  this file             the parser, the serializer, the lists of a plain object and of an array of arrays
//!  url_params/class.rs   the tables of the class and of its iterators, the constructor, the methods
//!  url_params/steps.rs   node's steps, one by one, for an input that needs code of the program
//!
//!  parse_search("?a=1&b=x+y%21")         the application/x-www-form-urlencoded parser
//!      ─► ["a", "1", "b", "x y!"]        a name or value with no '+' and no '%' is a substring
//!  serialize(["a", "1", "b", "x y!"])    the serializer (ep9_url::form_urlencode_append)
//!      ─► "a=1&b=x+y%21"
//!  list_of({ a: 1, b: "x" })             new URLSearchParams of a plain object
//!  list_of([["a", 1], ["b", "x"]])       new URLSearchParams of an array of arrays
//!      ─► ["a", "1", "b", "x"]
//!  copy_list(["a", "1"])                 new URLSearchParams of a URLSearchParams: list.slice()
//! ```
//!
//! `None` (and [`Made::Steps`]) in place of a result says "take node's steps": nothing that a program can
//! see has run. It is the answer for every input where a step can run code of the program (a getter, a
//! proxy, a `toString`, a hole, a species constructor; for `list_of` also an index key on a prototype) or
//! throw, so the order of such steps and the errors are those of node.
//!
//! One thing of node is not here: its serializer writes the text of 2 or more pairs to a new Array
//! and joins it, and its `sort` of 50 or more pairs has 2 new Arrays as buffers. An index accessor on
//! a prototype takes these writes, so the result there is not the one of the URL Standard.
//! [`serialize`] and `sort` make no Array, and no accessor changes their result.
//!
//! The parser decodes bytes, as the URL Standard does: the text goes to UTF-8, each `%XX` is a byte,
//! then "UTF-8 decode without BOM". For a name or value with a `%` that has no 2 hex digits, or with a
//! `%XX` run that is no UTF-8, node takes the low 8 bits of each code unit, and so loses the
//! characters above U+007F that are there as they are: `new URLSearchParams("a=€%ff")` has 2
//! U+FFFD there, and `€` and one U+FFFD here. Every other text gives node's result.
//!
//! node pushes each name and value to its list. The parser does the steps of push: a `[[Set]]`
//! of each index, then of the length, so an index setter of `Array.prototype` (user code) sees them.
//! So no view of a string lives over a store.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod class;
pub(super) mod steps;

use ep9_vm::{
    Cx, FlatStr, IntrinsicId, JsArray, JsKey, JsObject, JsResult, JsStr, JsString, Local,
    WellKnownSymbol,
};

pub(super) use self::class::{is_plain_list, iterator_members, params_class, text_of};
use super::class_data::Data;
use super::fetch::{ListBuilder, well_formed};
use super::url::record::Item;
use super::url::{utf8_of, with_scratch};

/// The value of the hex digit `c`.
fn hex(c: Option<&u8>) -> Option<u8> {
    let digit = char::from(*c?).to_digit(16)?;
    u8::try_from(digit).ok()
}

/// The percent-decoded form of `s`, with each `+` as a space; a `%` with no 2 hex digits stays.
/// `slots` is a reused buffer for it. It never gets shorter, so its bytes are cleared once only.
fn decode<'a>(s: &[u8], slots: &'a mut Vec<u8>) -> &'a [u8] {
    if slots.len() < s.len() {
        slots.resize(s.len(), 0);
    }
    let mut len = 0;
    if s.contains(&b'%') {
        // No push: it reads and writes the length of the buffer in memory for each byte, and each
        // one waits for the one before.
        let mut rest = s;
        for slot in slots.iter_mut() {
            let Some((&c, tail)) = rest.split_first() else {
                break;
            };
            (rest, len) = (tail, len + 1);
            *slot = match c {
                b'+' => b' ',
                b'%' => match (hex(tail.first()), hex(tail.get(1))) {
                    (Some(high), Some(low)) => {
                        rest = tail.get(2..).unwrap_or_default();
                        high << 4 | low
                    }
                    _ => c,
                },
                _ => c,
            };
        }
    } else {
        // One simple step for each byte: the compiler makes vector code.
        for (slot, &c) in slots.iter_mut().zip(s) {
            *slot = if c == b'+' { b' ' } else { c };
        }
        len = s.len();
    }
    slots.get(..len).unwrap_or_default()
}

/// The code units `from..to` of `units`.
fn part(units: JsStr<'_>, from: usize, to: usize) -> JsStr<'_> {
    match units {
        JsStr::Latin1(b) => JsStr::Latin1(b.get(from..to).unwrap_or_default()),
        JsStr::Utf16(u) => JsStr::Utf16(u.get(from..to).unwrap_or_default()),
    }
}

/// A name or a value in the text: its code units `from..to`, and whether it has a `+` or a `%`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Piece {
    from: usize,
    to: usize,
    encoded: bool,
}

/// The place of the first `&` of `units` from `from` on, or the end.
fn end_of_pair<T: Copy + PartialEq + From<u8>>(units: &[T], from: usize) -> usize {
    let rest = units.get(from..).unwrap_or_default();
    // The compiler makes one vector compare of a block.
    let whole = |block: &&[T; 16]| {
        !block
            .iter()
            .fold(false, |found, &c| found | (c == T::from(b'&')))
    };
    let skip = 16 * rest.as_chunks().0.iter().take_while(whole).count();
    let tail = rest.get(skip..).unwrap_or_default();
    let at = tail.iter().position(|&c| c == T::from(b'&'));
    from + skip + at.unwrap_or(tail.len())
}

/// The pair that starts at the code unit `from` of `units`: the name, the value (empty when there
/// is no `=`), and the place of the `&` after it, or the end.
fn next_pair<T: Copy + PartialEq + From<u8> + Into<u32>>(
    units: &[T],
    from: usize,
) -> (Piece, Piece, usize) {
    let empty = |at| Piece {
        from: at,
        to: at,
        encoded: false,
    };
    let mut one = empty(from);
    let mut name = None;
    let mut end = units.len();
    for (i, &c) in units.iter().enumerate().skip(from) {
        let c: u32 = c.into();
        // Every byte of note is at most '='.
        if c > 0x3D {
            continue;
        }
        if c == u32::from(b'&') {
            end = i;
            break;
        }
        if c == u32::from(b'=') && name.is_none() {
            one.to = i;
            name = Some(one);
            one = empty(i + 1);
        } else if c == u32::from(b'+') || c == u32::from(b'%') {
            one.encoded = true;
            if name.is_some() {
                // In an encoded value only the `&` counts.
                end = end_of_pair(units, i);
                break;
            }
        }
    }
    one.to = end;
    match name {
        Some(name) => (name, one, end),
        None => (one, empty(end), end),
    }
}

/// The string of the piece `p` of `flat`: a substring, or its decoded form (`bytes` and `utf8` are
/// reused buffers).
fn piece_text<'s>(
    cx: &mut Cx<'s>,
    flat: Local<'s, FlatStr>,
    p: Piece,
    bytes: &mut Vec<u8>,
    utf8: &mut Vec<u8>,
) -> JsResult<Local<'s, JsString>> {
    if !p.encoded {
        return cx.substring(flat, p.from, p.to);
    }
    // The view ends here: no allocation of the heap while it lives.
    let text = utf8_of(part(cx.json_units(flat), p.from, p.to), utf8).0;
    cx.new_string(&String::from_utf8_lossy(decode(text, bytes)))
}

/// The steps of `list.push(name, value)`.
fn push<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    name: Local<'s, JsString>,
    value: Local<'s, JsString>,
) -> JsResult<()> {
    let n = cx.array_length(list).unwrap_or(0);
    cx.set_index(list, n, name, true)?;
    cx.set_index(list, n + 1, value, true)?;
    if !cx.array_length_is(list, n + 2) {
        cx.set(list, "length", Local::number((n + 2) as f64), true)?;
    }
    Ok(())
}

/// The list of the text `s`, with no `?` at its start (node's `parseParams`).
pub(super) fn parse_search<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
) -> JsResult<Local<'s, JsArray>> {
    let s = well_formed(cx, s)?;
    let flat = cx.flatten(s)?;
    let question = cx.code_unit_at(flat, 0) == Some(u16::from(b'?'));
    let len = cx.string_len(flat);
    parse_flat(cx, flat, usize::from(question), len)
}

/// The list of the pairs in the code units `from..end` of `s`, a well-formed string.
pub(super) fn parse_part<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
    from: usize,
    end: usize,
) -> JsResult<Local<'s, JsArray>> {
    let flat = cx.flatten(s)?;
    parse_flat(cx, flat, from, end)
}

/// The list of the pairs in the code units `i..len` of `flat`.
#[inline(always)]
fn parse_flat<'s>(
    cx: &mut Cx<'s>,
    flat: Local<'s, ep9_vm::FlatStr>,
    mut i: usize,
    len: usize,
) -> JsResult<Local<'s, JsArray>> {
    let list = cx.new_array();
    let (mut bytes, mut utf8): (Vec<u8>, Vec<u8>) = Default::default();
    while i < len {
        cx.poll_interrupt()?;
        // The view ends here: no store and no allocation of the heap while it lives.
        let (name, value, end) = match part(cx.json_units(flat), 0, len) {
            JsStr::Latin1(b) => next_pair(b, i),
            JsStr::Utf16(u) => next_pair(u, i),
        };
        if end != i {
            let name = piece_text(cx, flat, name, &mut bytes, &mut utf8)?;
            let value = piece_text(cx, flat, value, &mut bytes, &mut utf8)?;
            push(cx, list, name, value)?;
        }
        i = end + 1;
    }
    Ok(list)
}

/// The items that a scan of a list has on the Rust stack at once.
const CHUNK: usize = 8;

/// The next items of `list` from index `from` on (at most [`CHUNK`], and all before `len`), or
/// `None` when one of them is a hole: JS reads a hole through the prototype chain.
fn chunk_of<'a, 's>(
    cx: &Cx<'s>,
    list: Local<'s, JsArray>,
    from: u64,
    len: u64,
    items: &'a mut [Local<'s>; CHUNK],
) -> Option<&'a [Local<'s>]> {
    let count = usize::try_from(len - from).map_or(CHUNK, |rest| rest.min(CHUNK));
    let items = items.get_mut(..count)?;
    (cx.dense_items(list, from, items) == count).then_some(&*items)
}

/// Appends the form-urlencoded text of `s` to `out`. False for a string with a lone surrogate (the
/// lib has the steps).
fn encode_into<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
    out: &mut Vec<u8>,
    utf8: &mut Vec<u8>,
) -> JsResult<bool> {
    let flat = cx.flatten(s)?;
    // The view ends here: no allocation of the heap while it lives.
    let units = cx.json_units(flat);
    if let JsStr::Utf16(u) = units
        && char::decode_utf16(u.iter().copied()).any(|c| c.is_err())
    {
        return Ok(false);
    }
    ep9_url::form_urlencode_append(utf8_of(units, utf8).0, out);
    Ok(true)
}

/// The text of a list of strings with no hole.
fn serialize<'s>(cx: &mut Cx<'s>, list: Local<'s>) -> JsResult<Option<Local<'s, JsString>>> {
    let Some(list) = list.as_array() else {
        return Ok(None);
    };
    let len = cx.array_length(list).unwrap_or(0);
    if !len.is_multiple_of(2) {
        return Ok(None);
    }
    with_scratch(|out, utf8| {
        out.clear();
        let mut items = [Local::undefined(); CHUNK];
        let mut from = 0;
        while from < len {
            cx.poll_interrupt()?;
            let Some(items) = chunk_of(cx, list, from, len, &mut items) else {
                return Ok(None);
            };
            for (i, item) in items.iter().enumerate() {
                if i % 2 == 1 {
                    out.push(b'=');
                } else if from != 0 || i != 0 {
                    out.push(b'&');
                }
                let Some(item) = item.as_string() else {
                    return Ok(None);
                };
                if !encode_into(cx, item, out, utf8)? {
                    return Ok(None);
                }
            }
            from += items.len() as u64;
        }
        // The encoder writes ASCII only.
        let text = std::str::from_utf8(out).unwrap_or_default();
        cx.new_string(text).map(Some)
    })
}

/// Whether ToString of `v` runs no code of the user and does not throw.
fn is_plain(v: Local<'_>) -> bool {
    !v.is_object() && !v.is_symbol()
}

/// The USVString of the value `v`, which [`is_plain`].
fn plain_usv<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s, JsString>> {
    let s = match v.as_string() {
        Some(s) => s,
        None => cx.to_string(v)?,
    };
    well_formed(cx, s)
}

/// Whether no array of this realm finds one of the index keys `0..len` on its prototypes: then the
/// steps of push write own elements only, and run no code.
fn no_index_above<'s>(cx: &mut Cx<'s>, len: usize) -> JsResult<bool> {
    let array_proto = cx.intrinsic(IntrinsicId::ArrayPrototype);
    let object_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    // Array.prototype is an Array: its length is above each of its index keys.
    if cx.array_length(array_proto) != Some(0)
        || !cx
            .get_prototype_of(array_proto)?
            .is_same_bits(&object_proto)
    {
        return Ok(false);
    }
    for i in 0..len as u64 {
        if i % 1024 == 0 {
            cx.poll_interrupts(1024)?;
        }
        if cx.has_index(object_proto, i)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The most fields of a record that [`list_of`] takes.
const FIELDS: usize = 64;

/// What [`list_of`] found.
enum Made<'s> {
    List(Local<'s, JsArray>),
    /// `init` can be another URLSearchParams.
    Copy,
    /// The steps of node (module docs).
    Steps,
}

/// The list for a new URLSearchParams of the class itself of an object `init`, with all steps of the
/// constructor. It reads `init[Symbol.iterator]`, then `this[Symbol.iterator]`, so
/// `URLSearchParams.prototype` must have the second as a data property. Then
///
/// - an Array is a sequence ([`sequence_list`]);
/// - `init` with the prototype of the class and no own property can be a copy (the 2 reads gave the same
///   value);
/// - another plain object whose prototype is null or %Object.prototype% is a record ([`record_list`]).
fn list_of<'s>(cx: &mut Cx<'s>, data: Data<'s>, init: Local<'s, JsObject>) -> JsResult<Made<'s>> {
    let iterator = cx.well_known_symbol(WellKnownSymbol::ITERATOR).into();
    let class_proto = data.object(cx, Item::ParamsProto as u64)?;
    if own_data(cx, class_proto, iterator)?.is_none() {
        return Ok(Made::Steps);
    }
    let any: Local<'s> = init.into();
    let made = if let Some(init) = any.as_array() {
        sequence_list(cx, data, init)?
    } else {
        let mut few = [(iterator, Local::undefined()); 8];
        if let Some(count) = cx.own_data_fields(init, &mut few) {
            let proto = cx.get_prototype_of(init)?;
            if count == 0 && proto.is_same_bits(&class_proto) {
                return Ok(Made::Copy);
            }
            record_list(cx, init, proto, few.get(..count).unwrap_or_default())?
        } else {
            let mut fields = [(iterator, Local::undefined()); FIELDS];
            let Some(count) = cx.own_data_fields(init, &mut fields) else {
                return Ok(Made::Steps);
            };
            let proto = cx.get_prototype_of(init)?;
            record_list(cx, init, proto, fields.get(..count).unwrap_or_default())?
        }
    };
    Ok(made.map_or(Made::Steps, Made::List))
}

/// The list of the plain object `init` with the prototype `proto` and the own properties `fields`,
/// all data properties with string keys: each must be enumerable, with a value that [`is_plain`].
fn record_list<'s>(
    cx: &mut Cx<'s>,
    init: Local<'s, JsObject>,
    proto: Local<'s>,
    fields: &[(Local<'s, JsKey>, Local<'s>)],
) -> JsResult<Option<Local<'s, JsArray>>> {
    let iterator = cx.well_known_symbol(WellKnownSymbol::ITERATOR);
    let object_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let no_iterator = proto.is_null()
        || proto.is_same_bits(&object_proto) && !cx.has_own_property(object_proto, iterator)?;
    // `init` has no accessor, so the walk runs no code; it leaves a key out that is not enumerable.
    let mut enumerable = 0usize;
    let walked = no_iterator
        && cx.json_members(init, |_, _, _| {
            enumerable += 1;
            Ok(())
        })?;
    if !walked || enumerable != fields.len() || !no_index_above(cx, 2 * fields.len())? {
        return Ok(None);
    }
    let mut out = ListBuilder::new();
    for &(key, value) in fields {
        let Some(key) = key.as_string() else {
            return Ok(None);
        };
        let name = well_formed(cx, key)?;
        // Two keys can become one USVString.
        if !is_plain(value) || !name.is_same_bits(&key) {
            return Ok(None);
        }
        let value = plain_usv(cx, value)?;
        out.extend(cx, &[name.into(), value.into()])?;
    }
    out.finish(cx).map(Some)
}

/// The list of the Array `init` with no hole, each element an Array of 2 values that are
/// [`is_plain`]. The iteration must be the one of the engine, with no getter on its way: the first
/// `Array.prototype[Symbol.iterator]` and the first `next` of its iterators.
fn sequence_list<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    init: Local<'s, JsArray>,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let iterator_proto = cx.intrinsic(IntrinsicId::ArrayIteratorPrototype);
    let first_values = data.item(cx, Item::ArrayValues as u64);
    let first_next = data.item(cx, Item::ArrayNext as u64);
    let len = cx.array_length(init).unwrap_or(0);
    let array_proto = cx.intrinsic(IntrinsicId::ArrayPrototype);
    let iterator = cx.well_known_symbol(WellKnownSymbol::ITERATOR);
    if len > 1 << 20
        || !cx.get_prototype_of(init)?.is_same_bits(&array_proto)
        || cx.has_own_property(init, iterator)?
        || !is_data(cx, array_proto, iterator.into(), first_values)?
    {
        return Ok(None);
    }
    let next = cx.key("next");
    if !is_data(cx, iterator_proto, next, first_next)? || !no_index_above(cx, 2 * len as usize)? {
        return Ok(None);
    }
    let mut out = ListBuilder::new();
    let mut items = [Local::undefined(); CHUNK];
    let mut from = 0;
    while from < len {
        cx.poll_interrupt()?;
        let Some(items) = chunk_of(cx, init, from, len, &mut items) else {
            return Ok(None);
        };
        for item in items {
            let mut pair = [Local::undefined(); 2];
            let is_pair = item.as_array().is_some_and(|item| {
                cx.array_length_is(item, 2) && cx.dense_items(item, 0, &mut pair) == 2
            });
            if !is_pair || !pair.iter().all(|&v| is_plain(v)) {
                return Ok(None);
            }
            let [name, value] = pair;
            let name = plain_usv(cx, name)?;
            let value = plain_usv(cx, value)?;
            out.extend(cx, &[name.into(), value.into()])?;
        }
        from += items.len() as u64;
    }
    out.finish(cx).map(Some)
}

/// The most items of a list that [`copy_list`] takes.
const COPY: usize = 64;

/// `list.slice()` for a list with no hole and at most [`COPY`] items, when ArraySpeciesCreate gives a
/// plain Array and runs no code of the program: `list` is an Array of this realm with no own
/// `constructor`, the one of its prototype is %Array%, and `Array[Symbol.species]` has its first getter.
fn copy_list<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    list: Local<'s>,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let Some(list) = list.as_array() else {
        return Ok(None);
    };
    let Some(len) = cx.array_length(list).filter(|&n| n <= COPY as u64) else {
        return Ok(None);
    };
    let mut items = [Local::undefined(); COPY];
    let items = items.get_mut(..len as usize).unwrap_or_default();
    if cx.dense_items(list, 0, items) != items.len() {
        return Ok(None);
    }
    let array = cx.intrinsic(IntrinsicId::Array);
    let array_proto = cx.intrinsic(IntrinsicId::ArrayPrototype);
    let constructor = cx.key("constructor");
    if !cx.get_prototype_of(list)?.is_same_bits(&array_proto)
        || cx.has_own_property(list, constructor)?
        || !is_data(cx, array_proto, constructor, array.into())?
    {
        return Ok(None);
    }
    let species = cx.well_known_symbol(WellKnownSymbol::SPECIES);
    let getter = cx.get_own_property(array, species)?.and_then(|d| d.get);
    let first = data.item(cx, Item::ArraySpecies as u64);
    if !getter.is_some_and(|f| f.is_same_bits(&first)) {
        return Ok(None);
    }
    cx.create_array_from_list(items).map(Some)
}

/// Whether the property `key` of the ordinary object `o` is an own data property with the value
/// `want`.
fn is_data<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    key: Local<'s, JsKey>,
    want: Local<'s>,
) -> JsResult<bool> {
    let found = own_data(cx, o, key)?;
    Ok(found.is_some_and(|v| v.is_same_bits(&want)))
}

/// The value of the own data property `key` of the ordinary object `o`. `None` for an accessor and
/// for no such property.
fn own_data<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    key: Local<'s, JsKey>,
) -> JsResult<Option<Local<'s>>> {
    Ok(cx.get_own_property(o, key)?.and_then(|d| d.value))
}

#[cfg(test)]
mod tests;
