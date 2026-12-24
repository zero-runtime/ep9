//! The string and list steps of URLSearchParams that `lib/url.js` gives to one host call each (map
//! M4 W7 piece P4a USP; after `parseParams`, `serializeParams` and the constructor of node
//! v24.22.1's `lib/internal/url.js`, MIT). The methods are in `url_params/methods.rs`.
//!
//! ```text
//!  n.parseParams("?a=1&b=x+y%21")            the application/x-www-form-urlencoded parser
//!      ─► ["a", "1", "b", "x y!"]            a name or value with no '+' and no '%' is a substring
//!  n.parseParams(href, from, to)             the same for the code units from..to, with no '?' to skip
//!  n.serializeParams(["a", "1", "b", "x y!"])   the serializer (ep9_url::form_urlencode_append)
//!      ─► "a=1&b=x+y%21"
//!  n.listOf({ a: 1, b: "x" }, ..)            new URLSearchParams of a plain object
//!  n.listOf([["a", 1], ["b", "x"]], ..)      new URLSearchParams of an array of arrays
//!      ─► ["a", "1", "b", "x"]
//!  n.copyList(["a", "1"], ..)                new URLSearchParams of a URLSearchParams: list.slice()
//!      ─► ["a", "1"]
//!  n.slice(v, from, to)                      String.prototype.slice.call(v, from, to)
//!  n.toUSVString(s)                          s with U+FFFD for each lone surrogate; s itself when
//!                                            it has none
//! ```
//!
//! `undefined` in place of a result says "take the steps in JS": nothing that a program can see has
//! run. `n.serializeParams`, `n.listOf` and `n.copyList` give it for every input where a step can run
//! code of the user (a getter, a proxy, a `toString`, a hole, a species constructor; for `n.listOf`
//! also an index key on a prototype) or throw, so the order of such steps and the errors are those of
//! the lib.
//!
//! One thing of node is not here: its serializer writes the text of 2 or more pairs to a new Array
//! and joins it, and its `sort` of 50 or more pairs has 2 new Arrays as buffers. An index accessor on
//! a prototype takes these writes, so the result there is not the one of the URL Standard.
//! `n.serializeParams` and `sort` make no Array, and no accessor changes their result.
//!
//! The parser decodes bytes, as the URL Standard does: the text goes to UTF-8, each `%XX` is a byte,
//! then "UTF-8 decode without BOM". For a name or value with a `%` that has no 2 hex digits, or with a
//! `%XX` run that is no UTF-8, node takes the low 8 bits of each code unit, and so loses the
//! characters above U+007F that are there as they are: `new URLSearchParams("a=€%ff")` has 2
//! U+FFFD there, and `€` and one U+FFFD here. Every other text gives node's result.
//!
//! node pushes each name and value to its list. `n.parseParams` does the steps of push: a `[[Set]]`
//! of each index, then of the length, so an index setter of `Array.prototype` (user code) sees them.
//! So no view of a string lives over a store.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod methods;

use ep9_vm::{
    Args, Cx, FlatStr, IntrinsicId, JsArray, JsKey, JsObject, JsResult, JsStr, JsString, Local,
    WellKnownSymbol,
};

pub(super) use self::methods::{host_params_methods, host_plain_params};
use super::fetch::{ListBuilder, well_formed};
use super::url::{string_arg, utf8_of, with_scratch};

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

/// The offset argument `i`, or `none` when it is not a number.
fn offset_arg(args: &Args<'_>, i: usize, none: usize) -> usize {
    args.get(i).as_number().map_or(none, |n| n as usize)
}

/// `n.parseParams(s)` and `n.parseParams(s, from, to)`.
pub(super) fn host_parse_params<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = string_arg(cx, &args, 0, "parseParams")?;
    let s = well_formed(cx, s)?;
    let flat = cx.flatten(s)?;
    let len = cx.string_len(flat);
    let whole = args.len() < 2;
    let len = offset_arg(&args, 2, len).min(len);
    let question = whole && cx.code_unit_at(flat, 0) == Some(u16::from(b'?'));
    let mut i = offset_arg(&args, 1, usize::from(question));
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
    Ok(list.into())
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

/// `n.serializeParams(list)`: the text of a list of strings with no hole.
pub(super) fn host_serialize_params<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(list) = args.get(0).as_array() else {
        return Ok(Local::undefined());
    };
    let len = cx.array_length(list).unwrap_or(0);
    if !len.is_multiple_of(2) {
        return Ok(Local::undefined());
    }
    with_scratch(|out, utf8| {
        out.clear();
        let mut items = [Local::undefined(); CHUNK];
        let mut from = 0;
        while from < len {
            cx.poll_interrupt()?;
            let Some(items) = chunk_of(cx, list, from, len, &mut items) else {
                return Ok(Local::undefined());
            };
            for (i, item) in items.iter().enumerate() {
                if i % 2 == 1 {
                    out.push(b'=');
                } else if from != 0 || i != 0 {
                    out.push(b'&');
                }
                let Some(item) = item.as_string() else {
                    return Ok(Local::undefined());
                };
                if !encode_into(cx, item, out, utf8)? {
                    return Ok(Local::undefined());
                }
            }
            from += items.len() as u64;
        }
        // The encoder writes ASCII only.
        Ok(cx
            .new_string(std::str::from_utf8(out).unwrap_or_default())?
            .into())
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
        if cx.has_index(object_proto, i)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The most fields of a record that `n.listOf` takes.
const FIELDS: usize = 64;

/// `n.listOf(init, p, proto, values, iteratorPrototype, next)`: the list for the new URLSearchParams
/// `p` of an object `init`, with all steps of the constructor. It reads `init[Symbol.iterator]`, then
/// `p[Symbol.iterator]`, so `p` must be a plain object with no own property, whose prototype is
/// `proto` (`URLSearchParams.prototype`: no proxy, which has a trap for the question) with the second
/// as a data property. Then
///
/// - an Array is a sequence ([`sequence_list`]);
/// - `init` with the same prototype as `p` and no own property can be a copy: null (the 2 reads
///   gave the same value; only the lib can see the state of `init`);
/// - another plain object whose prototype is null or %Object.prototype% is a record
///   ([`record_list`]).
pub(super) fn host_list_of<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (Some(init), Some(p)) = (args.get(0).as_object(), args.get(1).as_object()) else {
        return Ok(Local::undefined());
    };
    let iterator = cx.well_known_symbol(WellKnownSymbol::ITERATOR).into();
    if cx.own_data_fields(p, &mut []) != Some(0) {
        return Ok(Local::undefined());
    }
    let Some(p_proto) = args.get(2).as_object() else {
        return Ok(Local::undefined());
    };
    if !cx.get_prototype_of(p)?.is_same_bits(&p_proto) || own_data(cx, p_proto, iterator)?.is_none()
    {
        return Ok(Local::undefined());
    }
    if let Some(init) = args.get(0).as_array() {
        return sequence_list(cx, init, &args);
    }
    let mut few = [(iterator, Local::undefined()); 8];
    if let Some(count) = cx.own_data_fields(init, &mut few) {
        let proto = cx.get_prototype_of(init)?;
        if count == 0 && proto.is_same_bits(&p_proto) {
            return Ok(Local::null());
        }
        return record_list(cx, init, proto, few.get(..count).unwrap_or_default());
    }
    let mut fields = [(iterator, Local::undefined()); FIELDS];
    let Some(count) = cx.own_data_fields(init, &mut fields) else {
        return Ok(Local::undefined());
    };
    let proto = cx.get_prototype_of(init)?;
    record_list(cx, init, proto, fields.get(..count).unwrap_or_default())
}

/// The list of the plain object `init` with the prototype `proto` and the own properties `fields`,
/// all data properties with string keys: each must be enumerable, with a value that [`is_plain`].
fn record_list<'s>(
    cx: &mut Cx<'s>,
    init: Local<'s, JsObject>,
    proto: Local<'s>,
    fields: &[(Local<'s, JsKey>, Local<'s>)],
) -> JsResult<Local<'s>> {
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
        return Ok(Local::undefined());
    }
    let mut out = ListBuilder::new();
    for &(key, value) in fields {
        let Some(key) = key.as_string() else {
            return Ok(Local::undefined());
        };
        let name = well_formed(cx, key)?;
        // Two keys can become one USVString: the lib has the steps.
        if !is_plain(value) || !name.is_same_bits(&key) {
            return Ok(Local::undefined());
        }
        let value = plain_usv(cx, value)?;
        out.extend(cx, &[name.into(), value.into()])?;
    }
    Ok(out.finish(cx)?.into())
}

/// The list of the Array `init` with no hole, each element an Array of 2 values that are
/// [`is_plain`]. In `args` (of [`host_list_of`]) `values` is the first
/// `Array.prototype[Symbol.iterator]`, `iteratorPrototype` is %ArrayIteratorPrototype% and `next` its
/// first `next`: the iteration must be the one of the engine, with no getter on its way.
fn sequence_list<'s>(
    cx: &mut Cx<'s>,
    init: Local<'s, JsArray>,
    args: &Args<'s>,
) -> JsResult<Local<'s>> {
    let Some(iterator_proto) = args.get(4).as_object() else {
        return Ok(Local::undefined());
    };
    let len = cx.array_length(init).unwrap_or(0);
    let array_proto = cx.intrinsic(IntrinsicId::ArrayPrototype);
    let iterator = cx.well_known_symbol(WellKnownSymbol::ITERATOR);
    if len > 1 << 20
        || !cx.get_prototype_of(init)?.is_same_bits(&array_proto)
        || cx.has_own_property(init, iterator)?
        || !is_data(cx, array_proto, iterator.into(), args.get(3))?
    {
        return Ok(Local::undefined());
    }
    let next = cx.key("next");
    if !is_data(cx, iterator_proto, next, args.get(5))? || !no_index_above(cx, 2 * len as usize)? {
        return Ok(Local::undefined());
    }
    let mut out = ListBuilder::new();
    let mut items = [Local::undefined(); CHUNK];
    let mut from = 0;
    while from < len {
        cx.poll_interrupt()?;
        let Some(items) = chunk_of(cx, init, from, len, &mut items) else {
            return Ok(Local::undefined());
        };
        for item in items {
            let mut pair = [Local::undefined(); 2];
            let is_pair = item.as_array().is_some_and(|item| {
                cx.array_length_is(item, 2) && cx.dense_items(item, 0, &mut pair) == 2
            });
            if !is_pair || !pair.iter().all(|&v| is_plain(v)) {
                return Ok(Local::undefined());
            }
            let [name, value] = pair;
            let name = plain_usv(cx, name)?;
            let value = plain_usv(cx, value)?;
            out.extend(cx, &[name.into(), value.into()])?;
        }
        from += items.len() as u64;
    }
    Ok(out.finish(cx)?.into())
}

/// The most items of a list that `n.copyList` takes.
const COPY: usize = 64;

/// `n.copyList(list, Array, species)`: `list.slice()` for a list with no hole and at most [`COPY`]
/// items, when ArraySpeciesCreate gives a plain Array and runs no code of the user: `list` is an
/// Array of this realm with no own `constructor`, the one of its prototype is `Array` (%Array%), and
/// `Array[Symbol.species]` has its first getter, `species`.
pub(super) fn host_copy_list<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (Some(list), Some(array)) = (args.get(0).as_array(), args.get(1).as_object()) else {
        return Ok(Local::undefined());
    };
    let Some(len) = cx.array_length(list).filter(|&n| n <= COPY as u64) else {
        return Ok(Local::undefined());
    };
    let mut items = [Local::undefined(); COPY];
    let items = items.get_mut(..len as usize).unwrap_or_default();
    if cx.dense_items(list, 0, items) != items.len() {
        return Ok(Local::undefined());
    }
    let array_proto = cx.intrinsic(IntrinsicId::ArrayPrototype);
    let constructor = cx.key("constructor");
    if !cx.get_prototype_of(list)?.is_same_bits(&array_proto)
        || cx.has_own_property(list, constructor)?
        || !is_data(cx, array_proto, constructor, args.get(1))?
    {
        return Ok(Local::undefined());
    }
    let species = cx.well_known_symbol(WellKnownSymbol::SPECIES);
    let getter = cx.get_own_property(array, species)?.and_then(|d| d.get);
    if !getter.is_some_and(|f| f.is_same_bits(&args.get(2))) {
        return Ok(Local::undefined());
    }
    Ok(cx.create_array_from_list(items)?.into())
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

/// The relative index `v` (String.prototype.slice, steps 4 to 9) in a string of `len` units.
fn relative<'s>(cx: &mut Cx<'s>, v: Local<'s>, len: usize) -> JsResult<usize> {
    let i = match v.as_int32() {
        Some(i) => f64::from(i),
        None => cx.to_integer_or_infinity(v)?,
    };
    let len = len as f64;
    Ok(if i < 0.0 {
        (len + i).max(0.0) as usize
    } else {
        i.min(len) as usize
    })
}

/// `n.slice(v, from, to)`: String.prototype.slice (sec-string.prototype.slice) of `v`.
pub(super) fn host_slice<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let v = args.get(0);
    let s = match v.as_string() {
        Some(s) => s,
        None if v.is_undefined() || v.is_null() => {
            return Err(cx.throw_type_error("String.prototype.slice called on null or undefined"));
        }
        None => cx.to_string(v)?,
    };
    let len = cx.string_len(s);
    let from = relative(cx, args.get(1), len)?;
    let to = args.get(2);
    let to = if to.is_undefined() {
        len
    } else {
        relative(cx, to, len)?
    };
    Ok(cx.substring(s, from, to.max(from))?.into())
}

/// `n.toUSVString(s)`.
pub(super) fn host_to_usv_string<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let s = string_arg(cx, &args, 0, "toUSVString")?;
    Ok(well_formed(cx, s)?.into())
}

#[cfg(test)]
mod tests;
