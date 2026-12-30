//! JSON.stringify ( value [ , replacer [ , space ] ] ) (§25.5.2) with SerializeJSONProperty
//! (§25.5.2.2), QuoteJSONString (§25.5.2.3), SerializeJSONObject (§25.5.2.5) and
//! SerializeJSONArray (§25.5.2.6).
//!
//! ```text
//! stringify   replacer: a function, or an array -> PropertyList (a ScratchList of keys)
//!             space -> gap (at most 10 code units)
//!             SerializeJSONProperty(wrapper, "") ─┐   (no wrapper with no function)
//!   property    Get, toJSON, the replacer, unwrap ├─ object -> serialize_object ─┐
//!               primitives -> the text            └─ array  -> serialize_array  ─┴─ property
//!               a raw JSON object -> its `rawJSON` string, as it is (json-parse-with-source)
//!   object      no PropertyList, no ReplacerFunction, a plain object: K and each Get from the
//!               shape and the fields, the quoted key from the shape's text
//!               (Cx::json_shape_members); else EnumerableOwnProperties and Get (or the
//!               PropertyList); then the same member steps for each key (`member`)
//!               no replacer function: a member or an element with a primitive value is written by the VM in
//!               one step (Cx::json_write_members_with, Cx::json_write_elements_with)
//! state       out: the text so far (a JsonText: one-byte until the first code unit above
//!             0xFF, then two-byte; no Values; its buffer stays for the next call), indent depth,
//!             the cycle stack (the objects being serialized, innermost last: the first NEAR in
//!             the state, the others in a ScratchList)
//! ```
//!
//! The text is written into one buffer as it is made, not as the spec's list of partial
//! strings: a member's `"key":` is written after its value is resolved (Get, toJSON, the
//! replacer) and only when the value has a text. A text longer than a string can be is not
//! an error at once: the buffer is dropped, the walk goes on (user code still runs, and its
//! throws and the cycle TypeError come first), and the RangeError is thrown at the end, as
//! V8 does. Each object or array level checks the native stack (a RangeError at the limit,
//! as in V8) and every loop over properties polls.
//!
//! A string is quoted by `Cx::json_quote_into` (OXC-PERF wave 3 W3-JSON-QUOTE): the VM reads
//! the flat payload in place and writes the escapes into the text with a SIMD body (no call
//! per code unit); toJSON is not read while `Cx::json_lacks_to_json` says that the object and
//! its prototype chain have none (JSON-KEY-FAST); the digits of a number go into the text with no string cell
//! (`Cx::json_push_number`), raw JSON text goes in with `Cx::json_push_flat`, and the result is
//! one copy of the one-byte text (`Cx::json_text_end`).

use ep9_vm::{
    Args, Callback, Cx, FlatStr, JsKey, JsObject, JsResult, JsStr, JsString, JsonText, Local,
    ObjectClass, ScratchList,
};

use crate::array::{index_key, length_of_array_like};

use super::{MAX_DEPTH, enumerable_own_keys, primitive_data, too_deep};

/// The longest string (2^29 - 24 code units, the VM's limit): a longer text is a RangeError.
/// The unit tests use 64, so that they reach the limit fast.
const MAX_STRING_LENGTH: usize = if cfg!(test) { 64 } else { (1 << 29) - 24 };

/// The objects of `[[Stack]]` on the native stack: each object looks at all of them, and few texts
/// are deeper.
const NEAR: usize = 32;

/// The JSON Serialization Record (§25.5.2.1) and the text being made.
struct State<'s, 'l> {
    /// `[[ReplacerFunction]]`: a callable or undefined.
    replacer_function: Local<'s>,
    /// `[[PropertyList]]`: the keys of an array replacer (entries `0..n` of the list), or
    /// `None`. (`ScratchList::len` of an outer list also counts the entries of the lists
    /// made after it, so the count is kept here.)
    property_list: Option<(&'l ScratchList<'s>, usize)>,
    /// Pre-quoted `,` + `"` + plain ASCII key + `"` + `:` bytes for `[[PropertyList]]` entries,
    /// indexed by `prop_spans` (`(0, 0)` when a key needs escaping or is non-ASCII).
    prop_text: &'l [u8],
    prop_spans: &'l [(u32, u32)],
    /// `[[Stack]]`: the objects being serialized, the first NEAR of them (the entries from
    /// `depth` on are stale). The state stays on the native stack, as a `Local` must.
    near: [Local<'s>; NEAR],
    /// The others: object NEAR + i is entry i (the entries from `depth` on are stale).
    stack: &'l ScratchList<'s>,
    /// The entries `stack` holds.
    stack_len: usize,
    /// The number of objects on `stack`; `[[Indent]]` is `gap` repeated `depth` times.
    depth: usize,
    /// `[[Gap]]`.
    gap: Vec<u16>,
    /// The start of a line: `,`, a newline and the gap as often as [`LONGEST_LINE`] allows; `,` alone with no gap;
    /// nothing if the gap has a unit above U+00FF ([`State::line_at`]).
    line: &'l [u8],
    /// The key `toJSON`, made at its first use.
    to_json: Option<Local<'s, JsKey>>,
    /// The key `rawJSON`, made at its first use.
    raw_json: Option<Local<'s, JsKey>>,
    /// The text.
    out: JsonText,
    /// The text grew longer than MAX_STRING_LENGTH (`out` is then dropped). It stays set;
    /// `stringify` throws the RangeError at the end.
    overflow: bool,
}

/// JSON.stringify ( value [ , replacer [ , space ] ] ) (§25.5.2).
pub(super) fn stringify<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let (value, replacer) = (args.get(0), args.get(1));
    let mut space = args.get(2);
    // 1. Let stack be a new empty List. 2. Let indent be the empty String.
    // 3. Let PropertyList be undefined. 4. Let ReplacerFunction be undefined.
    let mut replacer_function = Local::undefined();
    let property_list = cx.scratch_list();
    let mut property_count = 0;
    let mut has_property_list = false;
    let mut prop_text: Vec<u8> = Vec::new();
    let mut prop_spans: Vec<(u32, u32)> = Vec::new();
    // 5. If replacer is an Object, then
    if let Some(r) = replacer.as_object() {
        if r.is_callable() {
            // a. If IsCallable(replacer) is true, set ReplacerFunction to replacer.
            replacer_function = r.value();
        } else if cx.is_array_or_throw(r)? {
            // b. Else, let isArray be ? IsArray(replacer); if isArray is true, then
            //    i. Set PropertyList to a new empty List.
            has_property_list = true;
            // FASTDIFF gate: `Cx::dense_length` returns `None` when human fast paths are off,
            // so `Cx::set_human_fast_paths(false)` exercises the standard `quote` path.
            let prequote_fast = cx.dense_length(r).is_some();
            //    ii. Let len be ? LengthOfArrayLike(replacer).
            let len = length_of_array_like(cx, r)?;
            //    iii. Let k be 0. iv. Repeat, while k < len,
            for k in 0..len {
                cx.poll_interrupt()?;
                // 1. Let prop be ! ToString(𝔽(k)). 2. Let v be ? Get(replacer, prop).
                let v = match cx.dense_element(r, k) {
                    Some(v) => v,
                    None => cx.get_index(r, k)?,
                };
                // 3. Let item be undefined.
                let item = if v.is_string() {
                    // 4. If v is a String, set item to v.
                    Some(cx.to_property_key(v)?)
                } else if v.is_number() {
                    // 5. Else if v is a Number, set item to ! ToString(v).
                    Some(cx.to_property_key(v)?)
                } else if let Some(o) = v.as_object() {
                    // 6. Else if v is an Object, then: if v has a [[StringData]] or
                    //    [[NumberData]] internal slot, set item to ? ToString(v).
                    match primitive_data(cx, o)? {
                        Some(p) if p.is_string() || p.is_number() => {
                            let s = cx.to_string(o)?;
                            Some(cx.intern(s))
                        }
                        _ => None,
                    }
                } else {
                    None
                };
                // 7. If item is not undefined and PropertyList does not contain item, then
                //    append item to PropertyList.
                if let Some(item) = item {
                    let present =
                        (0..property_count).any(|i| property_list.get(i).is_same_bits(&item));
                    if !present {
                        const MAX_PREQUOTED_PROP_TEXT: usize = 64 * 1024;
                        property_list.push(item);
                        property_count += 1;
                        if prequote_fast {
                            let span = if let Some(flat) = item.value().downcast::<FlatStr>()
                                && let JsStr::Latin1(bytes) = cx.json_units(flat)
                                && prop_text.len().saturating_add(bytes.len() + 4)
                                    <= MAX_PREQUOTED_PROP_TEXT
                                && bytes
                                    .iter()
                                    .all(|&b| (0x20..=0x7E).contains(&b) && b != b'"' && b != b'\\')
                            {
                                let start = prop_text.len() as u32;
                                prop_text.extend_from_slice(b",\"");
                                prop_text.extend_from_slice(bytes);
                                prop_text.extend_from_slice(b"\":");
                                (start, prop_text.len() as u32)
                            } else {
                                (0, 0)
                            };
                            prop_spans.push(span);
                        }
                    }
                }
            }
        }
    }
    // 6. If space is an Object, then
    if let Some(o) = space.as_object() {
        match primitive_data(cx, o)? {
            // a. If space has a [[NumberData]] internal slot, set space to ? ToNumber(space).
            Some(p) if p.is_number() => space = Local::number(cx.to_number(o)?),
            // b. Else if space has a [[StringData]] internal slot, set space to
            //    ? ToString(space).
            Some(p) if p.is_string() => space = cx.to_string(o)?.value(),
            _ => {}
        }
    }
    // 7. If space is a Number, then
    let gap: Vec<u16> = if space.is_number() {
        // a. Let spaceMV be ! ToIntegerOrInfinity(space). b. Set spaceMV to min(10, spaceMV).
        let space_mv = cx.to_integer_or_infinity(space)?.min(10.0);
        // c. If spaceMV < 1, let gap be the empty String; else let gap be the String of
        //    spaceMV code units 0x0020 (SPACE).
        if space_mv < 1.0 {
            Vec::new()
        } else {
            vec![0x20; space_mv as usize]
        }
    } else if let Some(s) = space.as_string() {
        // 8. Else if space is a String, then: if the length of space ≤ 10, let gap be space;
        //    else let gap be the substring of space from 0 to 10.
        let len = cx.string_len(s).min(10);
        let flat = cx.flatten(s)?;
        (0..len)
            .map(|i| cx.code_unit_at(flat, i).expect("i < length"))
            .collect()
    } else {
        // 9. Else, let gap be the empty String.
        Vec::new()
    };
    // 10. Let wrapper be OrdinaryObjectCreate(%Object.prototype%).
    // 11. Perform ! CreateDataPropertyOrThrow(wrapper, the empty String, value).
    // Only a ReplacerFunction sees the wrapper (it is the `this` of its first call), so with
    // none no wrapper is made: the Get of step 13 gives value.
    let (root_cb, root_name) = if replacer_function.is_undefined() {
        (None, Name::Root)
    } else {
        let wrapper = cx.new_object();
        let empty = cx.key("");
        cx.put_own(wrapper, empty, value)?;
        (
            Some(cx.callback(replacer_function, wrapper)),
            Name::Key(empty),
        )
    };
    // 12. Let state be the JSON Serialization Record { [[ReplacerFunction]]: ReplacerFunction,
    //     [[Stack]]: stack, [[Indent]]: indent, [[Gap]]: gap, [[PropertyList]]: PropertyList }.
    // The stack list comes after the property list (both LIFO), and only the stack gets
    // pushes from here on.
    let stack = cx.scratch_list();
    let mut buffer;
    let line = if gap.is_empty() {
        &SPACES[..1]
    } else {
        buffer = [0; LONGEST_LINE];
        line_of(&gap, &mut buffer)
    };
    let mut state = State {
        replacer_function,
        property_list: has_property_list.then_some((&property_list, property_count)),
        prop_text: &prop_text,
        prop_spans: &prop_spans,
        near: [Local::undefined(); NEAR],
        stack: &stack,
        stack_len: 0,
        depth: 0,
        gap,
        line,
        to_json: None,
        raw_json: None,
        out: cx.json_text_begin(),
        overflow: false,
    };
    // 13. Return ? SerializeJSONProperty(state, the empty String, wrapper).
    let value = resolve(cx, &mut state, root_name, root_cb.as_ref(), value)?;
    if !write_value(cx, &mut state, value)? {
        return Ok(Local::undefined());
    }
    if state.overflow {
        return Err(cx.throw_range_error("Invalid string length"));
    }
    Ok(cx.json_text_end(state.out)?.value())
}

/// The bytes of [`State::line`]: some 15 levels of a gap of 4 spaces.
const LONGEST_LINE: usize = 64;

/// The line of a gap of spaces, and the one of a gap of tabs.
static SPACES: [u8; LONGEST_LINE] = line_with(b' ');
static TABS: [u8; LONGEST_LINE] = line_with(b'\t');

const fn line_with(unit: u8) -> [u8; LONGEST_LINE] {
    let mut line = [unit; LONGEST_LINE];
    line[0] = b',';
    line[1] = b'\n';
    line
}

/// [`State::line`] for `gap`, which is not empty; in `buffer` if it is another gap.
fn line_of<'b>(gap: &[u16], buffer: &'b mut [u8; LONGEST_LINE]) -> &'b [u8] {
    let only = |unit: u8| gap.iter().all(|&u| u == u16::from(unit));
    if only(b' ') {
        return &SPACES;
    }
    if only(b'\t') {
        return &TABS;
    }
    *buffer = SPACES;
    for (to, &u) in buffer[2..].iter_mut().zip(gap.iter().cycle()) {
        let Ok(u) = u8::try_from(u) else {
            return &[];
        };
        *to = u;
    }
    buffer
}

impl<'l> State<'_, 'l> {
    /// `,`, and with a gap a newline and the gap `depth` times behind it. `None` for a gap that is not one-byte text,
    /// or an indent that is too long for [`State::line`].
    #[inline(always)]
    fn line_at(&self, depth: usize) -> Option<&'l [u8]> {
        self.line.get(
            ..if self.gap.is_empty() {
                1
            } else {
                2 + self.gap.len() * depth
            },
        )
    }

    /// With no ReplacerFunction a member or an element with a primitive value is its text and nothing else
    /// (`Cx::json_write_members`): what goes between two of them.
    #[inline(always)]
    fn separator(&self, depth: usize) -> Option<&'l [u8]> {
        self.line_at(depth)
            .filter(|_| self.replacer_function.is_undefined())
    }
}

/// The name of a property: a key, the empty String of the wrapper, or an array index (the
/// last two are made into a key only when JS sees it).
#[derive(Clone, Copy)]
enum Name<'s> {
    Root,
    Key(Local<'s, JsKey>),
    Index(u64),
}

impl<'s> Name<'s> {
    fn key(self, cx: &mut Cx<'s>) -> Local<'s, JsKey> {
        match self {
            Name::Root => cx.key(""),
            Name::Key(k) => k,
            Name::Index(i) => index_key(cx, i),
        }
    }
}

/// SerializeJSONProperty ( state, ! ToString(𝔽(index)), holder ) (§25.5.2.2): appends the text
/// of the value and gives true, or appends nothing and gives false (the spec's undefined).
fn serialize_index<'s>(
    cx: &mut Cx<'s>,
    state: &mut State<'s, '_>,
    index: u64,
    holder: Local<'s, JsObject>,
    replacer: Option<&Callback<'s>>,
) -> JsResult<bool> {
    // 1. Let value be ? Get(holder, key).
    let value = match cx.dense_element(holder, index) {
        Some(v) => v,
        None => cx.get_index(holder, index)?,
    };
    let value = resolve(cx, state, Name::Index(index), replacer, value)?;
    write_value(cx, state, value)
}

/// What SerializeJSONProperty steps 1-4 give: a value for steps 5-12, or the text of a raw
/// JSON object (step 4.a returns it as it is).
#[derive(Clone, Copy)]
enum Resolved<'s> {
    Value(Local<'s>),
    /// A plain object or an Array (`Cx::json_lacks_to_json`): no wrapper, no raw JSON object,
    /// not callable, no proxy. So steps 4-10 do nothing with it, and step 11 takes it.
    Plain(Local<'s, JsObject>),
    Raw(Local<'s, JsString>),
}

/// SerializeJSONProperty steps 2-4 on `value`, the result of step 1 (Get(holder, key)): the
/// value after toJSON, the replacer and the unwrap of a Number, String or Boolean object, or
/// the text of a raw JSON object. `replacer` is `Some` iff `state.replacer_function` is defined.
fn resolve<'s>(
    cx: &mut Cx<'s>,
    state: &mut State<'s, '_>,
    key: Name<'s>,
    replacer: Option<&Callback<'s>>,
    mut value: Local<'s>,
) -> JsResult<Resolved<'s>> {
    // 2. If value is an Object or value is a BigInt, then (steps a-b do nothing for an object
    //    that has no toJSON, and JSON-KEY-FAST knows most of them by the shape)
    let mut plain = None;
    if let Some(o) = value.as_object() {
        if !cx.json_lacks_to_json(value) {
            value = apply_to_json(cx, state, key, value)?;
        } else if replacer.is_none() {
            return Ok(Resolved::Plain(o));
        } else {
            plain = Some(o);
        }
    } else if cx.is_bigint(value) {
        value = apply_to_json(cx, state, key, value)?;
    }
    // 3. If state.[[ReplacerFunction]] is not undefined, then set value to
    //    ? Call(state.[[ReplacerFunction]], holder, « key, value »).
    if let Some(cb) = replacer {
        let k = key.key(cx);
        value = cx.call_back(cb, [k.into(), value])?;
        // A plain object or Array keeps its cell kind (never becomes a RawJson, wrapper, or
        // callable), so returning the same object skips step 4's slot/callable checks.
        if let Some(o) = plain
            && value.is_same_bits(&o)
        {
            return Ok(Resolved::Plain(o));
        }
    }
    // 4. If value is an Object, then
    //    a. If value has an [[IsRawJSON]] internal slot, return ! Get(value, "rawJSON")
    //       (json-parse-with-source; the object is frozen, so it is the string it was made
    //       with).
    if let Some(o) = value.as_object()
        && cx.object_class(o) == Some(ObjectClass::RawJson)
    {
        let name = *state.raw_json.get_or_insert_with(|| cx.key("rawJSON"));
        let raw = cx.get(o, name)?;
        let raw = raw
            .as_string()
            .expect("the rawJSON property of a raw JSON object");
        return Ok(Resolved::Raw(raw));
    }
    if let Some(o) = value.as_object()
        && let Some(p) = primitive_data(cx, o)?
    {
        if p.is_number() {
            // a. If value has a [[NumberData]] internal slot, set value to ? ToNumber(value).
            value = Local::number(cx.to_number(o)?);
        } else if p.is_string() {
            // b. Else if value has a [[StringData]] internal slot, set value to
            //    ? ToString(value).
            value = cx.to_string(o)?.value();
        } else {
            // c. Else if value has a [[BooleanData]] internal slot, set value to
            //    value.[[BooleanData]].
            // d. Else if value has a [[BigIntData]] internal slot, set value to
            //    value.[[BigIntData]].
            value = p;
        }
    }
    Ok(Resolved::Value(value))
}

/// SerializeJSONProperty steps 2.a-b on the Object or BigInt `value`.
fn apply_to_json<'s>(
    cx: &mut Cx<'s>,
    state: &mut State<'s, '_>,
    key: Name<'s>,
    value: Local<'s>,
) -> JsResult<Local<'s>> {
    // a. Let toJSON be ? GetV(value, "toJSON").
    let name = *state.to_json.get_or_insert_with(|| cx.key("toJSON"));
    let to_json = cx.get_v(value, name)?;
    // b. If IsCallable(toJSON) is true, then set value to ? Call(toJSON, value, « key »).
    if to_json.is_callable() {
        let k = key.key(cx);
        return cx.call(to_json, value, &[k.into()]);
    }
    Ok(value)
}

/// True if SerializeJSONProperty gives a text for `value` (from `resolve`), not
/// undefined: what `write_value` gives true for. A BigInt counts: `write_value` throws its
/// TypeError (step 10), which must not be skipped as an undefined member.
fn has_text(cx: &Cx<'_>, value: Resolved<'_>) -> bool {
    let value = match value {
        Resolved::Raw(_) | Resolved::Plain(_) => return true,
        Resolved::Value(v) => v,
    };
    value.is_null()
        || value.as_bool().is_some()
        || value.is_string()
        || value.is_number()
        || cx.is_bigint(value)
        || value.as_object().is_some_and(|o| !o.is_callable())
}

/// SerializeJSONProperty step 4.a's text, or steps 5-12: appends the text of `value` (from
/// `resolve`) and gives true, or appends nothing and gives false (the spec's
/// undefined).
fn write_value<'s>(
    cx: &mut Cx<'s>,
    state: &mut State<'s, '_>,
    value: Resolved<'s>,
) -> JsResult<bool> {
    let value = match value {
        Resolved::Raw(s) => {
            push_string(cx, state, s)?;
            return Ok(true);
        }
        Resolved::Plain(o) => {
            serialize_container(cx, state, o)?;
            return Ok(true);
        }
        Resolved::Value(v) => v,
    };
    // 5. If value is null, return "null".
    if value.is_null() {
        push_ascii(cx, state, "null")?;
        return Ok(true);
    }
    // 6. If value is true, return "true". 7. If value is false, return "false".
    if let Some(b) = value.as_bool() {
        push_ascii(cx, state, if b { "true" } else { "false" })?;
        return Ok(true);
    }
    // 8. If value is a String, return QuoteJSONString(value).
    if let Some(s) = value.as_string() {
        quote(cx, state, s)?;
        return Ok(true);
    }
    // 9. If value is a Number, then
    if let Some(n) = value.as_number() {
        // a. If value is finite, return ! ToString(value). b. Return "null".
        if n.is_finite() {
            if !cx.json_push_number(value, &mut state.out) {
                let s = cx.to_string(value)?;
                let flat = cx.flatten(s)?;
                cx.json_push_flat(flat, &mut state.out);
            }
        } else {
            push_ascii(cx, state, "null")?;
        }
        return Ok(true);
    }
    // 10. If value is a BigInt, throw a TypeError exception.
    if cx.is_bigint(value) {
        return Err(cx.throw_type_error("Do not know how to serialize a BigInt"));
    }
    // 11. If value is an Object and IsCallable(value) is false, then
    if let Some(o) = value.as_object()
        && !o.is_callable()
    {
        serialize_container(cx, state, o)?;
        return Ok(true);
    }
    // 12. Return undefined.
    Ok(false)
}

/// SerializeJSONProperty step 11 on the object `value`, which is not callable.
fn serialize_container<'s>(
    cx: &mut Cx<'s>,
    state: &mut State<'s, '_>,
    value: Local<'s, JsObject>,
) -> JsResult<()> {
    // a. Let isArray be ? IsArray(value).
    // b. If isArray is true, return ? SerializeJSONArray(state, value).
    // c. Return ? SerializeJSONObject(state, value).
    if cx.is_array_or_throw(value)? {
        serialize_array(cx, state, value)
    } else {
        serialize_object(cx, state, value)
    }
}

/// The cycle check and push of SerializeJSONObject and SerializeJSONArray steps 1-2, after
/// the native stack check: a TypeError if `value` is already on the stack.
fn enter<'s>(
    cx: &mut Cx<'s>,
    state: &mut State<'s, '_>,
    value: Local<'s, JsObject>,
) -> JsResult<()> {
    cx.check_native_stack()?;
    if state.depth >= MAX_DEPTH {
        return Err(too_deep(cx));
    }
    // 1. If state.[[Stack]] contains value, throw a TypeError exception because the
    //    structure is cyclical.
    let near = &state.near[..state.depth.min(NEAR)];
    let far = state.depth.saturating_sub(NEAR);
    if near.iter().any(|o| o.is_same_bits(&value))
        || (0..far).any(|i| state.stack.get(i).is_same_bits(&value))
    {
        return Err(cx.throw_type_error("Converting circular structure to JSON"));
    }
    // 2. Append value to state.[[Stack]].
    if state.depth < NEAR {
        state.near[state.depth] = value.value();
    } else if far < state.stack_len {
        state.stack.set(far, value);
    } else {
        state.stack.push(value);
        state.stack_len += 1;
    }
    state.depth += 1;
    Ok(())
}

/// A newline and `[[Indent]]` (the gap `depth` times), for a non-empty gap.
fn newline_indent<'s>(cx: &mut Cx<'s>, state: &mut State<'s, '_>, depth: usize) -> JsResult<()> {
    if let Some(line) = state.line_at(depth) {
        state.out.push_ascii(&line[1..]);
        return Ok(());
    }
    state.out.push_ascii(b"\n");
    for _ in 0..depth {
        let gap = core::mem::take(&mut state.gap);
        let r = push_units(cx, state, &gap);
        state.gap = gap;
        r?;
    }
    Ok(())
}

/// SerializeJSONObject ( state, value ) (§25.5.2.5).
fn serialize_object<'s>(
    cx: &mut Cx<'s>,
    state: &mut State<'s, '_>,
    value: Local<'s, JsObject>,
) -> JsResult<()> {
    // 1-2. The cycle check; append value to state.[[Stack]].
    enter(cx, state, value)?;
    // 3. Let stepback be state.[[Indent]].
    // 4. Set state.[[Indent]] to the string-concatenation of state.[[Indent]] and
    //    state.[[Gap]]. (The depth is the indent.)
    let indent = state.depth;
    // 7. Let partial be a new empty List. (The text of K's steps is empty, so "{" goes in
    //    first.)
    state.out.push_ascii(b"{");
    let mut any = false;
    // Steps 6 and 8 from the shape (JSON-STRINGIFY-FAST and JSON-KEY-FAST,
    // `Cx::json_shape_members`): K and each Get(value, P) are read from the shape and the
    // fields of a plain object, and the quoted key from the shape's text; each member then
    // takes the steps below (`member`). A member with a primitive value goes into the
    // text with no step here (JSON-PLAIN, `Cx::json_write_members`). Not with a PropertyList (its
    // K is the list); `json_shape_members` also works with a ReplacerFunction (it roots the shape
    // snapshot of K and re-checks the shape before every Get).
    if state.property_list.is_none()
        && let Some(separator) = state.separator(indent)
        && let Some(any) = cx.json_write_members_with(
            value,
            MAX_STRING_LENGTH,
            separator,
            state,
            |state| &mut state.out,
            |cx, state, key, text, v, mut any| {
                member(
                    cx,
                    state,
                    None,
                    indent,
                    &mut any,
                    MemberKey { key, text },
                    v,
                )?;
                Ok(any)
            },
        )?
    {
        return close_object(cx, state, indent, any);
    }
    let cb = (!state.replacer_function.is_undefined())
        .then(|| cx.callback(state.replacer_function, value));
    if state.property_list.is_none()
        && cx.json_shape_members(value, |cx, key, text, v| {
            let p = MemberKey { key, text };
            member(cx, state, cb.as_ref(), indent, &mut any, p, v)
        })?
    {
        return close_object(cx, state, indent, any);
    }
    // 5. If state.[[PropertyList]] is not undefined, let K be state.[[PropertyList]].
    // 6. Else, let K be ? EnumerableOwnProperties(value, key).
    let own = match state.property_list {
        Some(_) => None,
        None => Some(enumerable_own_keys(cx, value)?),
    };
    let count = match (own, state.property_list) {
        (Some((_, n)), _) => n,
        (None, Some((_, n))) => n as u64,
        (None, None) => unreachable!("K is one of the two"),
    };
    // 8. For each element P of K, do
    for i in 0..count {
        cx.poll_interrupt()?;
        let (p, text) = match (own, state.property_list) {
            (Some((keys, _)), _) => {
                let p = cx.get_index(keys, i)?;
                (cx.to_property_key(p)?, None)
            }
            (None, Some((list, _))) => {
                let idx = i as usize;
                let p = cx
                    .as_key(list.get(idx))
                    .expect("PropertyList entry is an interned key");
                let text = state
                    .prop_spans
                    .get(idx)
                    .filter(|&&(s, e)| s != e)
                    .map(|&(s, e)| &state.prop_text[s as usize..e as usize]);
                (p, text)
            }
            (None, None) => unreachable!("K is one of the two"),
        };
        // a. Let strP be ? SerializeJSONProperty(state, P, value): step 1, Get(value, P).
        let v = cx.get(value, p)?;
        let p = MemberKey { key: p, text };
        member(cx, state, cb.as_ref(), indent, &mut any, p, v)?;
    }
    close_object(cx, state, indent, any)
}

/// The key P of a member, and `,` + QuoteJSONString(P) + `:` if the shape has that text
/// (`Cx::json_shape_members`).
#[derive(Clone, Copy)]
struct MemberKey<'s, 't> {
    key: Local<'s, JsKey>,
    text: Option<&'t [u8]>,
}

/// SerializeJSONObject step 8.a after its Get (SerializeJSONProperty steps 2-12 on `v`, the
/// value of P), and step 8.b: the member's text, if strP is not undefined. `any` says if a
/// member is in the text already.
fn member<'s>(
    cx: &mut Cx<'s>,
    state: &mut State<'s, '_>,
    replacer: Option<&Callback<'s>>,
    indent: usize,
    any: &mut bool,
    p: MemberKey<'s, '_>,
    v: Local<'s>,
) -> JsResult<()> {
    // a. Let strP be ? SerializeJSONProperty(state, P, value).
    // b. If strP is not undefined, then
    //    i. Let member be QuoteJSONString(P).
    //    ii. Set member to the string-concatenation of member and ":".
    //    iii. If state.[[Gap]] is not the empty String, set member to the
    //         string-concatenation of member and the code unit 0x0020 (SPACE).
    //    iv. Set member to the string-concatenation of member and strP.
    //    v. Append member to partial.
    // The value is resolved first (steps 1-4 of strP: the user code); then, if strP is
    // not undefined, the separator of steps 10-11, the member's key and strP's text go
    // into the buffer.
    let v = resolve(cx, state, Name::Key(p.key), replacer, v)?;
    if !has_text(cx, v) {
        return Ok(());
    }
    let gap = !state.gap.is_empty();
    if let Some(text) = p.text
        && !gap
        && !state.overflow
    {
        // The separator, the quoted key and the colon in one copy.
        state.out.push_ascii(&text[usize::from(!*any)..]);
        check_length(cx, state)?;
    } else {
        if gap && let Some(line) = state.line_at(indent) {
            state.out.push_ascii(&line[usize::from(!*any)..]);
        } else {
            if *any {
                state.out.push_ascii(b",");
            }
            if gap {
                newline_indent(cx, state, indent)?;
            }
        }
        if let Some(text) = p.text
            && !state.overflow
        {
            state.out.push_ascii(&text[1..]);
            check_length(cx, state)?;
        } else {
            let s = p.key.value().as_string().expect("a key of K is a string");
            quote(cx, state, s)?;
            state.out.push_ascii(b":");
        }
        if gap {
            state.out.push_ascii(b" ");
        }
    }
    let wrote = write_value(cx, state, v)?;
    debug_assert!(wrote, "has_text and write_value agree");
    *any = true;
    Ok(())
}

/// SerializeJSONObject steps 9-13: the end of the text, then the stack and indent of the
/// caller.
fn close_object<'s>(
    cx: &mut Cx<'s>,
    state: &mut State<'s, '_>,
    indent: usize,
    any: bool,
) -> JsResult<()> {
    // 9. If partial is empty, let final be "{}".
    // 10. Else if state.[[Gap]] is the empty String: "{" + the members joined by "," + "}".
    // 11. Else: "{" + LF + indent + the members joined by "," + LF + indent + LF + stepback
    //     + "}".
    if any && !state.gap.is_empty() {
        newline_indent(cx, state, indent - 1)?;
    }
    state.out.push_ascii(b"}");
    // 12. Remove the last element of state.[[Stack]]. 13. Set state.[[Indent]] to stepback.
    state.depth -= 1;
    check_length(cx, state)
}

/// SerializeJSONArray ( state, value ) (§25.5.2.6).
fn serialize_array<'s>(
    cx: &mut Cx<'s>,
    state: &mut State<'s, '_>,
    value: Local<'s, JsObject>,
) -> JsResult<()> {
    // 1-2. The cycle check; append value to state.[[Stack]].
    enter(cx, state, value)?;
    // 3-4. stepback and the new indent (the depth).
    let indent = state.depth;
    // 5. Let partial be a new empty List.
    // 6. Let len be ? LengthOfArrayLike(value).
    let len = length_of_array_like(cx, value)?;
    state.out.push_ascii(b"[");
    // 7. Let index be 0. 8. Repeat, while index < len, (JSON-PLAIN: an Array with no ReplacerFunction)
    let written = if let Some(separator) = state.separator(indent) {
        cx.json_write_elements_with(
            value,
            len,
            MAX_STRING_LENGTH,
            separator,
            state,
            |state| &mut state.out,
            |cx, state, index, v| {
                let v = resolve(cx, state, Name::Index(index), None, v)?;
                if !write_value(cx, state, v)? {
                    push_ascii(cx, state, "null")?;
                }
                check_length(cx, state)
            },
        )?
    } else {
        false
    };
    if !written {
        let cb = (!state.replacer_function.is_undefined())
            .then(|| cx.callback(state.replacer_function, value));
        for index in 0..len {
            cx.poll_interrupt()?;
            if index > 0 {
                state.out.push_ascii(b",");
            }
            if !state.gap.is_empty() {
                newline_indent(cx, state, indent)?;
            }
            // a. Let strP be ? SerializeJSONProperty(state, ! ToString(𝔽(index)), value).
            // b. If strP is undefined, append "null" to partial. c. Else, append strP.
            if !serialize_index(cx, state, index, value, cb.as_ref())? {
                push_ascii(cx, state, "null")?;
            }
            check_length(cx, state)?;
        }
    }
    // 9. If partial is empty, let final be "[]".
    // 10. Else if state.[[Gap]] is the empty String: "[" + the elements joined by "," + "]".
    // 11. Else: "[" + LF + indent + the elements joined by ("," + LF + indent) + LF +
    //     stepback + "]".
    if len > 0 && !state.gap.is_empty() {
        newline_indent(cx, state, indent - 1)?;
    }
    state.out.push_ascii(b"]");
    // 12. Remove the last element of state.[[Stack]]. 13. Set state.[[Indent]] to stepback.
    state.depth -= 1;
    check_length(cx, state)
}

/// QuoteJSONString ( value ) (§25.5.2.3), appended to the text: `"`, the code units of
/// `value` with the escapes of Table 77 (`\u00xx` for the other units below 0x20, `\udxxx`
/// for a lone surrogate, lowercase hex; a valid surrogate pair as it is), `"`. The VM does the
/// steps on the flat payload (`Cx::json_quote_into`; not a GC point, no user code).
fn quote<'s>(
    cx: &mut Cx<'s>,
    state: &mut State<'s, '_>,
    value: Local<'s, ep9_vm::JsString>,
) -> JsResult<()> {
    // The text is already too long: nothing to add (and no long copy of a long string).
    if state.overflow {
        return Ok(());
    }
    // The quoted form has at least len + 2 units: a text that it makes too long overflows
    // now, with no reserve for the escapes of a long string.
    if state.out.len() + cx.string_len(value) + 2 > MAX_STRING_LENGTH {
        state.overflow = true;
        state.out = JsonText::new();
        return Ok(());
    }
    // The only GC point, before the steps.
    let flat = cx.flatten(value)?;
    cx.json_quote_into(flat, &mut state.out);
    check_length(cx, state)
}

/// Appends the code units of `s`, as they are.
fn push_string<'s>(
    cx: &mut Cx<'s>,
    state: &mut State<'s, '_>,
    s: Local<'s, JsString>,
) -> JsResult<()> {
    // The text is already too long: nothing to add (and no long copy of a long string).
    if state.overflow {
        return Ok(());
    }
    let flat = cx.flatten(s)?;
    cx.json_push_flat(flat, &mut state.out);
    check_length(cx, state)
}

/// Appends ASCII text.
fn push_ascii<'s>(cx: &mut Cx<'s>, state: &mut State<'s, '_>, text: &str) -> JsResult<()> {
    state.out.push_ascii(text.as_bytes());
    check_length(cx, state)
}

/// Appends code units.
fn push_units<'s>(cx: &mut Cx<'s>, state: &mut State<'s, '_>, units: &[u16]) -> JsResult<()> {
    state.out.push_units(units);
    check_length(cx, state)
}

/// Marks the overflow once the text is longer than a string can be, and drops the text;
/// `stringify` throws the RangeError after the walk (V8 also runs the rest of the user code
/// first, so its throws and the cycle TypeError win).
fn check_length<'s>(_cx: &mut Cx<'s>, state: &mut State<'s, '_>) -> JsResult<()> {
    if state.out.len() > MAX_STRING_LENGTH {
        state.overflow = true;
        state.out = JsonText::new();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::mpsc;
    use std::time::Duration;

    use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
    use ep9_vm::{Args, Cx, Isolate, IsolateConfig, JsResult, Local};

    thread_local! {
        static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    fn print<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        let mut parts = Vec::new();
        for v in args.iter() {
            parts.push(cx.to_rust_string(v)?);
        }
        OUT.with(|o| o.borrow_mut().push(parts.join(" ")));
        Ok(Local::undefined())
    }

    /// X-JSON2: a key that alone makes the text too long (here MAX_STRING_LENGTH is 64; the
    /// node v24.22.1 results are for a key of 2^29 - 25 units). The key is not written before
    /// its value is resolved, and the RangeError comes after the rest of the user code: an
    /// undefined or function value gives "{}", a throwing getter or replacer throws first, a
    /// later throw or a cycle wins over the overflow, and only the overflow alone is a
    /// RangeError.
    #[test]
    fn output_limit_comes_after_user_code() {
        let src = r#"
var k = 'a'.repeat(63);
function t(f) { try { return String(f()); } catch (e) { return e === 'S' ? 'sentinel' : e.name; } }
var o1 = {}; o1[k] = undefined;
var o2 = {}; Object.defineProperty(o2, k, { get: function () { throw 'S'; }, enumerable: true });
var big = {}; big[k] = 1;
var o3 = {}; o3[k] = function () {};
print(t(function () { return JSON.stringify(o1); }), t(function () { return JSON.stringify(o2); }), t(function () { return JSON.stringify(o3); }));
print(t(function () { return JSON.stringify(big, function (key, v) { return key === k ? undefined : v; }); }));
print(t(function () { return JSON.stringify(big, function (key, v) { if (key === k) throw 'S'; return v; }); }));
print(t(function () { return JSON.stringify([big, { get x() { throw 'S'; } }]); }));
var nested = {}; nested[k] = { get x() { throw 'S'; } };
print(t(function () { return JSON.stringify(nested); }));
var cyc = [big]; cyc.push(cyc);
print(t(function () { return JSON.stringify(cyc); }), t(function () { return JSON.stringify([big]); }), t(function () { return JSON.stringify(k + 'aa'); }));
print(JSON.stringify({ a: 1, b: undefined, c: 'x' }, null, 1).split('\n').join('|'));
"#;
        let unit = ep9_frontend::compile(
            src,
            SourceOpts::script(Strictness::Sloppy),
            CompileOptions::default(),
        )
        .expect("compiles");
        let mut iso = Isolate::new(IsolateConfig {
            builtins: Some(&crate::TABLE),
            ..IsolateConfig::default()
        })
        .expect("an isolate");
        iso.register_host_function("print", 1, print);
        OUT.with(|o| o.borrow_mut().clear());
        iso.with_cx_checkpoint(|cx| cx.run_script(unit, "t.js").map(|_| ()))
            .map_err(|e| e.message)
            .expect("no uncaught exception");
        let out = OUT.with(|o| core::mem::take(&mut *o.borrow_mut()));
        assert_eq!(
            out,
            [
                "{} sentinel {}",
                "{}",
                "sentinel",
                "sentinel",
                "sentinel",
                "TypeError RangeError RangeError",
                "{| \"a\": 1,| \"c\": \"x\"|}",
            ]
        );
    }

    /// W3-JSON-QUOTE: the quote's length check before the escapes (MAX_STRING_LENGTH is 64
    /// here). A text of 64 units is a string; one more unit, from the quotes or from an
    /// escape, is the RangeError; a key or a value, a Latin-1 or a two-byte string; an
    /// overflow in a quote of a long string does not reserve its escapes.
    #[test]
    fn quote_checks_the_length_before_the_escapes() {
        let src = r#"
function t(f) { try { var s = f(); return s.length + ':' + s.charCodeAt(s.length - 2); } catch (e) { return e.name; } }
var a = function (n) { return 'a'.repeat(n); }, w62 = '\u4e2d'.repeat(62);
print(t(function () { return JSON.stringify(a(62)); }), t(function () { return JSON.stringify(a(62) + 'b'); }));
print(t(function () { return JSON.stringify(a(60) + '\n'); }), t(function () { return JSON.stringify(a(61) + '\n'); }));
print(t(function () { return JSON.stringify(a(56) + '\u0001'); }), t(function () { return JSON.stringify(a(57) + '\u0001'); }));
print(t(function () { return JSON.stringify(w62); }), t(function () { return JSON.stringify(w62 + '\u4e2d'); }));
var o = {}; o['k'.repeat(56)] = 1;
print(t(function () { return JSON.stringify(o); }), t(function () { return JSON.stringify([o]); }));
print(t(function () { return JSON.stringify('\u0001'.repeat(10000)); }));
"#;
        let unit = ep9_frontend::compile(
            src,
            SourceOpts::script(Strictness::Sloppy),
            CompileOptions::default(),
        )
        .expect("compiles");
        let mut iso = Isolate::new(IsolateConfig {
            builtins: Some(&crate::TABLE),
            ..IsolateConfig::default()
        })
        .expect("an isolate");
        iso.register_host_function("print", 1, print);
        OUT.with(|o| o.borrow_mut().clear());
        iso.with_cx_checkpoint(|cx| cx.run_script(unit, "t.js").map(|_| ()))
            .map_err(|e| e.message)
            .expect("no uncaught exception");
        let out = OUT.with(|o| core::mem::take(&mut *o.borrow_mut()));
        assert_eq!(
            out,
            [
                "64:97 RangeError",
                "64:110 RangeError",
                "64:49 RangeError",
                "64:20013 RangeError",
                "62:49 64:125",
                "RangeError",
            ]
        );
    }

    /// JSON-KEY-FAST: the length limit (MAX_STRING_LENGTH is 64 here) with the key text of the
    /// shape (from its second walk on): the results of `output_limit_comes_after_user_code`
    /// and `quote_checks_the_length_before_the_escapes`. Each line has the answers of 4 walks
    /// of one shape, then how many walks had the text (3 for 3 or more: the first walk quotes
    /// the key). With the human fast paths off no walk has it, and the answers are the same.
    #[test]
    fn the_length_limit_is_the_same_with_the_key_text_of_a_shape() {
        let src = r#"
function t(f) { try { var s = f(); return s.length + ':' + s.charCodeAt(s.length - 2); } catch (e) { return e === 'S' ? 'sentinel' : e.name; } }
function four(f) { var a = []; keyTexts(); for (var i = 0; i < 4; i++) a.push(t(f)); print(a.join(' '), Math.min(keyTexts(), 3)); }
function of(k, v) { return function () { var o = {}; o[k] = v; return JSON.stringify(o); }; }
four(of('a'.repeat(58), 1)); four(of('b'.repeat(59), 1));
four(of('\n'.repeat(29), 1)); four(of('\n'.repeat(29) + 'x', 1));
four(of('c'.repeat(63), undefined)); four(of('d'.repeat(63), 1));
four(function () { var o = {}; Object.defineProperty(o, 'e'.repeat(63), { get: function () { throw 'S'; }, enumerable: true }); return JSON.stringify(o); });
four(function () { var o = {}; o['f'.repeat(63)] = { get x() { throw 'S'; } }; return JSON.stringify(o); });
four(function () { var o = {}; o['g'.repeat(63)] = 1; o.h = 2; o.i = { get x() { throw 'S'; } }; return JSON.stringify(o); });
four(function () { var o = {}; o['j'.repeat(63)] = 1; var a = [o]; a.push(a); return JSON.stringify(a); });
four(function () { var o = { k: 1 }; o['l'.repeat(45)] = 2; return JSON.stringify(o, null, 1); });
four(function () { var o = { k: 1 }; o['m'.repeat(46)] = 2; return JSON.stringify(o, null, 1); });
four(function () { var o = { k: 1 }; o['n'.repeat(52)] = 2; return JSON.stringify(o); });
four(function () { var o = { k: 1 }; o['o'.repeat(53)] = 2; return JSON.stringify(o); });
"#;
        let want = [
            "64:49",
            "RangeError",
            "64:49",
            "RangeError",
            "2:123",
            "RangeError",
            "sentinel",
            "sentinel",
            "sentinel",
            "TypeError",
            "64:10",
            "RangeError",
            "64:50",
            "RangeError",
        ];
        for (on, walks) in [(true, 3), (false, 0)] {
            // On its own thread: a run that does not end is a failure, not a hang.
            let (tx, rx) = mpsc::channel();
            std::thread::Builder::new()
                .stack_size(256 << 20)
                .spawn(move || tx.send(lines_and_key_texts(src, on)))
                .expect("a thread");
            let out = rx
                .recv_timeout(Duration::from_secs(120))
                .unwrap_or_else(|e| panic!("fast paths {on}: {e}"));
            let want = want.map(|w| format!("{} {walks}", [w; 4].join(" ")));
            assert_eq!(out, want, "fast paths {on}");
        }
    }

    /// `keyTexts()`: the walks with the key text of the shape on this thread since the last
    /// call (the FASTDIFF counter of `json-key-text`).
    fn key_texts<'s>(
        _cx: &mut Cx<'s>,
        _this: Local<'s>,
        _args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        let hits = ep9_vm::internals::take_fastdiff_hits();
        let row = hits.iter().find(|(name, _)| *name == "json-key-text");
        Ok(Local::number(row.expect("a row").1 as f64))
    }

    /// The lines that the script `src` prints with the human fast paths `on` or off.
    fn lines_and_key_texts(src: &str, on: bool) -> Vec<String> {
        let unit = ep9_frontend::compile(
            src,
            SourceOpts::script(Strictness::Sloppy),
            CompileOptions::default(),
        )
        .expect("compiles");
        let mut iso = Isolate::new(IsolateConfig {
            builtins: Some(&crate::TABLE),
            ..IsolateConfig::default()
        })
        .expect("an isolate");
        iso.register_host_function("print", 1, print);
        iso.register_host_function("keyTexts", 0, key_texts);
        iso.with_cx_checkpoint(|cx| {
            cx.set_human_fast_paths(on);
            let r = cx.run_script(unit, "t.js").map(|_| ());
            // The switch is process-wide and keyed by the isolate id: on again.
            cx.set_human_fast_paths(true);
            r
        })
        .map_err(|e| e.message)
        .expect("no uncaught exception");
        OUT.with(|o| core::mem::take(&mut *o.borrow_mut()))
    }
}
