//! The JSON.stringify text on the string payload (H20 part 2; OXC-PERF wave 3 W3-JSON-QUOTE).
//!
//! ```text
//! Cx::json_quote_into   QuoteJSONString (§25.5.2.3) of a flat string, appended   quote, keys
//! Cx::json_push_flat    the units of a flat string, appended as they are         rawJSON
//! Cx::json_text_finish  the string of the text                                   the result
//! ```
//!
//! The text is a [`JsonText`]: one-byte until the first code unit above 0xFF, then two-byte
//! (`string/json_quote.rs`). The first two methods take `&self`: they are not GC points; they
//! read the payload in place and run no user code. The quote uses the SIMD body of the CPU
//! (SSE2 or AVX2 on x86-64, NEON on aarch64, simd128 on wasm32, SWAR elsewhere). That body is
//! a human fast path (FASTDIFF row `json-quote`): `Cx::set_human_fast_paths(false)` makes it
//! the per-unit reference loop.

use ep9_value::JsResult;

use super::{Cx, FlatStr, JsString, Local};
use crate::string::json_quote::Kernel;
use crate::string::{self, JsonText, MAX_STRING_LENGTH};

impl<'s> Cx<'s> {
    /// Appends QuoteJSONString(`s`) (§25.5.2.3) to `out`: `"`, the code units of `s` with the
    /// JSON escapes (Table 77; `\u00xx` for the other units below 0x20; `\udxxx` for a lone
    /// surrogate; lowercase hex), `"`. Not a GC point (flatten first: [`Cx::flatten`]).
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, JsonText};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let t = iso
    ///     .with_cx(|cx| {
    ///         let s = cx.new_string("a\"b\n")?;
    ///         let flat = cx.flatten(s)?;
    ///         let mut out = JsonText::new();
    ///         cx.json_quote_into(flat, &mut out);
    ///         let r = cx.json_text_finish(out)?;
    ///         cx.to_rust_string(r)
    ///     })
    ///     .unwrap();
    /// assert_eq!(t, r#""a\"b\n""#);
    /// ```
    pub fn json_quote_into(&self, s: Local<'s, FlatStr>, out: &mut JsonText) {
        let k = if crate::call::human_fast_paths(self.rt()) {
            Kernel::detect()
        } else {
            Kernel::scalar()
        };
        if k != Kernel::scalar() {
            crate::call::fast_hit!(8);
        }
        string::json_quote(k, s.bits(), out);
    }

    /// Appends the code units of `s` to `out` as they are (a unit above 0xFF makes the text
    /// two-byte). Not a GC point.
    pub fn json_push_flat(&self, s: Local<'s, FlatStr>, out: &mut JsonText) {
        string::json_push(s.bits(), out);
    }

    /// The string of the text `text`. RangeError past the string length limit (2^29 - 24).
    /// A one-byte text is one copy, with no scan. GC point.
    pub fn json_text_finish(&mut self, text: JsonText) -> JsResult<Local<'s, JsString>> {
        if text.len() > MAX_STRING_LENGTH {
            return Err(self.throw_range_error("Invalid string length"));
        }
        Ok(Self::local(string::json_text_string(self.rt(), text)))
    }
}

// ---- the member walk of SerializeJSONObject (H20 part 2; route JSON-STRINGIFY-FAST) ---------
//
// Below the W3-JSON-QUOTE methods, so no cited line of this file moves.

use super::{JsKey, JsObject};
use crate::frame::HOLE;
use crate::object::{self, attr};
use crate::runtime::Runtime;
use crate::string::json_quote::Repr;
use crate::{call, key, kinds, property, props, shape, shape_cache, symbol};

impl<'s> Cx<'s> {
    /// SerializeJSONObject ( state, value ) (§25.5.2.5) steps 6 and 8 for a `state` with no
    /// `[[PropertyList]]`: for each key P of K = EnumerableOwnProperties(`o`, key), in order,
    /// `member(cx, P, Get(o, P))`, where `member` runs steps 8.a-b (SerializeJSONProperty steps
    /// 2-12 on the value, then the member's text). `Ok(true)` once every key has had its call;
    /// `Ok(false)` if `o` is not an object the walk takes (below): nothing ran, no poll was
    /// taken, and the caller runs the spec steps. The interrupt polls of the spec steps run
    /// here; `Err` if the isolate must stop, or from `[[Get]]` or `member`. GC point (`[[Get]]`,
    /// `member`).
    ///
    /// A human fast path (FASTDIFF row `json-members`). For an object it takes, K is the
    /// enumerable string keys of the object's shape S, in shape order, and Get(O, P) of a key
    /// is the value in its field while O still has the shape S:
    ///
    /// | Guard (all read before the walk) | Why it makes K the keys of S |
    /// |---|---|
    /// | kind OBJECT | no exotic own property (an Array, a String wrapper, a function's lazy `prototype`, a routed kind such as a proxy or an arguments object, a TypedArray view) |
    /// | no elements cell (+16) | no array-index key: a fast shape never holds one (OM-10), so O has no integer key and the keys of S are all its keys, in `[[OwnPropertyKeys]]` order (strings, then symbols) |
    /// | a fast shape (not DICTIONARY) | the descriptors of S are the keys and attributes in property order |
    /// | the switch is on | FASTDIFF compares the walk with the spec steps (`Cx::set_human_fast_paths`) |
    ///
    /// Per key of K, in order: one interrupt poll, then Get(O, P). It is the value in the
    /// field when O still has the shape S, the property is a data property and the value is
    /// not HOLE (a lazy global key, which `[[Get]]` installs on its read); else it is `[[Get]]`
    /// itself (an accessor's getter, or a property that user code changed). `member` may run
    /// user code (a `toJSON`, a getter of a nested object, a proxy trap), and that code can
    /// change O, so the shape test runs again before each read. A shape that O had at the
    /// start and has again (a property added and deleted, the last one) has the same keys,
    /// attributes and fields. S stays alive (and its id is not reused) while the walk runs: the
    /// walk holds it in a stack slot, which the conservative stack scan keeps (H10). Its
    /// descriptors never change below its count (`shape.rs`), so K, read from S, is the K of
    /// the start.
    ///
    /// The interrupt polls are those of the spec steps: one per own key of
    /// `[[OwnPropertyKeys]]` (every key of S but a private name) before the first Get, as
    /// EnumerableOwnProperties step 3 polls, and one before each Get, as the loop of
    /// SerializeJSONObject step 8 polls.
    pub fn json_members(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        mut member: impl FnMut(&mut Self, Local<'s, JsKey>, Local<'s>) -> JsResult<()>,
    ) -> JsResult<bool> {
        let o = o.into();
        let ob = o.bits();
        if kinds::cell_kind(ob) != kinds::OBJECT.get()
            || object::has_elements_cell(ob)
            || !call::human_fast_paths(self.rt())
        {
            return Ok(false);
        }
        // S, held in a stack slot for the whole walk (module docs). A plain local is not enough:
        // `shape_of` makes S from `ob` and the 32-bit ShapeId, so an optimized build can keep the
        // id alone, and the stack scan does not see S. The two `black_box(&s)` keep the slot.
        let s = shape::shape_of(ob);
        core::hint::black_box(&s);
        if shape::is_dictionary(s) {
            return Ok(false);
        }
        let n = shape::count(s);
        call::fast_hit!(13);
        // EnumerableOwnProperties step 3: a poll per key of `[[OwnPropertyKeys]]`.
        for i in 0..n {
            if !symbol::is_private_key(shape::key_at(s, i)) {
                self.poll_interrupt()?;
            }
        }
        for i in 0..n {
            let k = shape::key_at(s, i);
            let d = shape::details_at(s, i);
            // K: the string keys whose property was enumerable at the start.
            if !kinds::is_string(k) || d.attrs() & attr::ENUMERABLE == 0 {
                continue;
            }
            debug_assert!(
                key::array_index_of(k).is_none(),
                "an index key in a fast shape"
            );
            // SerializeJSONObject step 8: the poll of each key of K.
            self.poll_interrupt()?;
            // Step 8.a, SerializeJSONProperty step 1: Get(O, P).
            let fast = if shape::shape_of(ob) == s && d.attrs() & attr::ACCESSOR == 0 {
                Some(props::field_get(ob, s, usize::from(d.field())))
            } else {
                None
            };
            let v = match fast {
                Some(v) if v != HOLE => v,
                _ => property::get(self.cx, ob, k)?,
            };
            member(self, Self::local(k), Self::local(v))?;
        }
        core::hint::black_box(&s);
        Ok(true)
    }
}

// ---- numbers (H20 part 2; route JSON-NUM-DIRECT) --------------------------------------------

impl<'s> Cx<'s> {
    /// Appends Number::toString(`n`, 10) (§6.1.6.1.20) to `out`: the text that the steps
    /// [`Cx::to_string`], [`Cx::flatten`] and [`Cx::json_push_flat`] append, with no string
    /// cell. The digits of an int32 go in place; a double goes through a buffer on the stack,
    /// and the isolate keeps the texts of some doubles for the next time.
    /// `false`, and nothing is appended, if `n` is not a Number or the human fast paths are off
    /// (FASTDIFF row `json-number`): the caller runs those steps. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, JsonText, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let t = iso
    ///     .with_cx(|cx| {
    ///         let mut out = JsonText::new();
    ///         assert!(cx.json_push_number(Local::int32(-120), &mut out));
    ///         out.push_ascii(b" ");
    ///         assert!(cx.json_push_number(Local::number(1.5e-7), &mut out));
    ///         let r = cx.json_text_finish(out)?;
    ///         cx.to_rust_string(r)
    ///     })
    ///     .unwrap();
    /// assert_eq!(t, "-120 1.5e-7");
    /// ```
    pub fn json_push_number(&self, n: Local<'s>, out: &mut JsonText) -> bool {
        if !call::human_fast_paths(self.rt()) {
            return false;
        }
        if let Some(i) = n.as_int32() {
            out.push_int(i);
        } else if let Some(d) = n.as_number() {
            shape_cache::json::push_double(self.rt(), d, out);
        } else {
            return false;
        }
        call::fast_hit!(24);
        true
    }
}

// ---- the member walk with the key text of the shape (H20 part 2; route JSON-KEY-FAST) -------

impl<'s> Cx<'s> {
    /// [`Cx::json_members`], with the finished text of each key: `member(cx, P, text, Get(o,
    /// P))`, where `text` is `,` + QuoteJSONString(P) (§25.5.2.3) + `:` in one-byte units, or
    /// `None` if there is no such text (then `member` quotes P itself). K, each Get, the
    /// polls, the errors and the objects that the walk declines are those of `json_members`.
    /// GC point (`[[Get]]`, `member`).
    ///
    /// A human fast path (FASTDIFF row `json-key-text`). The isolate keeps K and the text per
    /// shape from the second object of a shape on, until the next collection; the first one,
    /// a shape with more than 256 keys or 8 KiB of key text, and a full table take
    /// `json_members` (every `text` is `None`). `text` stays readable while `member` runs,
    /// whatever user code it calls.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let texts = iso
    ///     .with_cx(|cx| {
    ///         let o = cx.new_object();
    ///         cx.set(o, "a\"b", Local::int32(1), true)?;
    ///         let mut texts = Vec::new();
    ///         for _ in 0..2 {
    ///             assert!(cx.json_shape_members(o, |_, _, text, _| {
    ///                 texts.push(text.map(<[u8]>::to_vec));
    ///                 Ok(())
    ///             })?);
    ///         }
    ///         Ok(texts)
    ///     })
    ///     .unwrap();
    /// assert_eq!(texts, [None, Some(br#","a\"b":"#.to_vec())]);
    /// ```
    pub fn json_shape_members(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        mut member: impl FnMut(&mut Self, Local<'s, JsKey>, Option<&[u8]>, Local<'s>) -> JsResult<()>,
    ) -> JsResult<bool> {
        let o = o.into();
        let ob = o.bits();
        // The guards of `json_members`.
        if kinds::cell_kind(ob) != kinds::OBJECT.get()
            || object::has_elements_cell(ob)
            || !call::human_fast_paths(self.rt())
        {
            return Ok(false);
        }
        // S, held in a stack slot for the whole walk, as in `json_members`: its ShapeId and its
        // keys stay.
        let s = shape::shape_of(ob);
        if shape::is_dictionary(s) {
            return Ok(false);
        }
        // This walk's own reference: user code in `member` can collect, which empties the table.
        let Some(text) = shape_cache::json::text_of(self.rt(), s) else {
            return self.json_members(o, |cx, k, v| member(cx, k, None, v));
        };
        core::hint::black_box(&s);
        call::fast_hit!(13);
        call::fast_hit!(25);
        // EnumerableOwnProperties step 3: the polls of the keys, in one step when the budget
        // does not end in them.
        let polls = text.polls;
        if self.cx.budget > polls.into() {
            self.cx.budget -= i64::from(polls);
        } else {
            for _ in 0..polls {
                self.poll_interrupt()?;
            }
        }
        for key in &text.keys {
            // SerializeJSONObject step 8: the poll of each key of K.
            self.poll_interrupt()?;
            let k = shape::key_at(s, key.index.into());
            // Step 8.a, SerializeJSONProperty step 1: Get(O, P), as in `json_members`.
            let fast = if shape::shape_of(ob) == s && !key.accessor {
                props::field_get(ob, s, key.field.into())
            } else {
                HOLE
            };
            let v = if fast != HOLE {
                fast
            } else {
                property::get(self.cx, ob, k)?
            };
            member(self, Self::local(k), text.of(key), Self::local(v))?;
        }
        core::hint::black_box(&s);
        Ok(true)
    }
}

// ---- the toJSON that is not there (H20 part 2; route JSON-KEY-FAST) -------------------------

impl<'s> Cx<'s> {
    /// True if GetV(`v`, "toJSON") (SerializeJSONProperty step 2.a, §25.5.2.2) is surely
    /// undefined and runs no user code, so the caller can leave steps 2.a-b out for this value
    /// now. `v` is then a plain object or an Array, so it has none of the internal slots of
    /// step 4 and is not callable. `false` says nothing: the caller takes the steps. GC point.
    ///
    /// A human fast path (FASTDIFF row `json-no-tojson`), for a plain object or an Array that
    /// is not in dictionary mode: from the second object of a shape on, the isolate knows per
    /// shape that the object and its prototype chain have no "toJSON". It is true until a
    /// prototype on the chain changes, or the next collection; then the chain is looked at
    /// again. A key that user code adds to `v` gives it another shape.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let proto = cx.new_object();
    ///     let o = cx.new_object_with_proto(proto);
    ///     assert!(!cx.json_lacks_to_json(o.value()));
    ///     assert!(cx.json_lacks_to_json(o.value()));
    ///     cx.set(proto, "toJSON", o, true)?;
    ///     assert!(!cx.json_lacks_to_json(o.value()));
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn json_lacks_to_json(&mut self, v: Local<'s>) -> bool {
        let b = v.bits();
        let k = kinds::cell_kind(b);
        let lacks = (k == kinds::OBJECT.get() || k == kinds::ARRAY.get())
            && call::human_fast_paths(self.rt())
            && shape_cache::json::lacks_to_json(self.rt(), shape::shape_of(b));
        if lacks {
            call::fast_hit!(26);
        }
        lacks
    }
}

// ---- the members and elements that need no step of the caller (H20 part 2; JSON-PLAIN) ------
//
// ```text
//  serialize_object ─> json_write_members ─┬─ null, a Boolean, a Number, a flat string: its text here
//  serialize_array  ─> json_write_elements ┘  any other value: the closure `other` of the caller
// ```
//
// A value of the first line has no toJSON, no wrapper and no user code (SerializeJSONProperty
// steps 2-10 do nothing but give its text), so the caller has no step for it. The rows of FASTDIFF
// are those of the parts: `json-key-text`, `json-num-direct`, `json-quote`.

/// The longest string that [`Cx::json_write_members`] writes itself: past it the caller looks at
/// the length limit first.
const PLAIN_STRING: usize = 1024;

/// The elements between two looks at the poll budget.
const POLLS: u32 = 32;

/// What goes before the text of a value: the separator and the key of a member.
trait Before {
    fn push(&self, out: &mut JsonText);
}

impl Before for &[u8] {
    #[inline(always)]
    fn push(&self, out: &mut JsonText) {
        out.push_ascii(self);
    }
}

/// A line of an indented text: the separator (`,`, a newline and the indent), then the quoted key and its colon.
struct Line<'a> {
    separator: &'a [u8],
    key: &'a [u8],
}

impl Before for Line<'_> {
    #[inline(always)]
    fn push(&self, out: &mut JsonText) {
        out.push_ascii(self.separator);
        out.push_ascii(self.key);
        out.push_ascii(b" ");
    }
}

/// Appends `before` and the JSON text of `v` if `v` is null, a Boolean, a Number or a flat string of
/// at most [`PLAIN_STRING`] units; else appends nothing and gives false. Not a GC point.
#[inline(always)]
fn push_plain(
    rt: &Runtime,
    kernel: Kernel,
    before: impl Before,
    v: u64,
    out: &mut JsonText,
) -> bool {
    if kinds::is_string(v) {
        // A string made with `+` is flat from its first use on.
        if !(string::is_seq(v) || string::is_flat(v)) || string::str_len(v) > PLAIN_STRING {
            return false;
        }
        call::fast_hit!(8);
        before.push(out);
        string::json_quote(kernel, v, out);
        return true;
    }
    let l: Local<'_> = Local::from_bits(v);
    if let Some(i) = l.as_int32() {
        call::fast_hit!(24);
        before.push(out);
        out.push_int(i);
    } else if let Some(d) = l.as_number() {
        before.push(out);
        if d.is_finite() {
            call::fast_hit!(24);
            shape_cache::json::push_double(rt, d, out);
        } else {
            out.push_ascii(b"null");
        }
    } else if let Some(b) = l.as_bool() {
        before.push(out);
        out.push_ascii(if b { b"true" } else { b"false" });
    } else if l.is_null() {
        before.push(out);
        out.push_ascii(b"null");
    } else {
        return false;
    }
    true
}

impl<'s> Cx<'s> {
    /// An empty text for one JSON.stringify call, with the room of the last one
    /// ([`Cx::json_text_end`]). Not a GC point.
    pub fn json_text_begin(&self) -> JsonText {
        shape_cache::json::take_text(self.rt())
    }

    /// [`Cx::json_text_finish`] of `text`; its buffer stays for the next text of this isolate, up to
    /// 16 MiB, until a collection finds it too large for the texts since the one before. GC point.
    pub fn json_text_end(&mut self, text: JsonText) -> JsResult<Local<'s, JsString>> {
        match &text.repr {
            Repr::One(v) if v.len() <= MAX_STRING_LENGTH => {
                let s = string::new_string_latin1(self.rt(), v);
                shape_cache::json::keep_text(self.rt(), text);
                Ok(Self::local(s))
            }
            _ => self.json_text_finish(text),
        }
    }

    /// SerializeJSONObject (§25.5.2.5) steps 6 and 8 on `o` with no PropertyList, no
    /// ReplacerFunction and no gap, for the text `out(state)` that already has the `{`:
    /// [`Cx::json_shape_members`], where the members with a plain value (above) go into the text
    /// here. `other(cx, state, key, text, value, any)` writes any other member (`any`: one is in
    /// the text already) and says if a member is in the text then; it also gets each member that
    /// comes while the text is longer than `limit`.
    ///
    /// `Ok(None)` when `o` is no plain object in a fast shape (the spec steps do the work): nothing
    /// ran, nothing was written. Else true if a member is in the text. GC point.
    pub fn json_write_members<T>(
        &mut self,
        o: Local<'s, JsObject>,
        limit: usize,
        state: &mut T,
        out: impl Fn(&mut T) -> &mut JsonText,
        other: impl FnMut(
            &mut Self,
            &mut T,
            Local<'s, JsKey>,
            Option<&[u8]>,
            Local<'s>,
            bool,
        ) -> JsResult<bool>,
    ) -> JsResult<Option<bool>> {
        self.json_write_members_with(o, limit, b",", state, out, other)
    }

    /// [`Cx::json_write_members`] for a text with a gap: `separator` goes between two members. It is `,`, a newline and
    /// the indent. The part behind the `,` also goes before the first member, and a space follows each key. With `,`
    /// alone there is no gap. GC point.
    pub fn json_write_members_with<T>(
        &mut self,
        o: Local<'s, JsObject>,
        limit: usize,
        separator: &[u8],
        state: &mut T,
        out: impl Fn(&mut T) -> &mut JsonText,
        other: impl FnMut(
            &mut Self,
            &mut T,
            Local<'s, JsKey>,
            Option<&[u8]>,
            Local<'s>,
            bool,
        ) -> JsResult<bool>,
    ) -> JsResult<Option<bool>> {
        // (a loop of its own for each: a member with no gap is one copy)
        if separator.len() == 1 {
            self.write_members::<T, false>(o, limit, separator, state, out, other)
        } else {
            self.write_members::<T, true>(o, limit, separator, state, out, other)
        }
    }

    /// [`Cx::json_write_members_with`]; `GAP`: `separator` is more than the `,`.
    fn write_members<T, const GAP: bool>(
        &mut self,
        o: Local<'s, JsObject>,
        limit: usize,
        separator: &[u8],
        state: &mut T,
        out: impl Fn(&mut T) -> &mut JsonText,
        mut other: impl FnMut(
            &mut Self,
            &mut T,
            Local<'s, JsKey>,
            Option<&[u8]>,
            Local<'s>,
            bool,
        ) -> JsResult<bool>,
    ) -> JsResult<Option<bool>> {
        let ob = o.bits();
        // The guards of `json_members`.
        if kinds::cell_kind(ob) != kinds::OBJECT.get()
            || object::has_elements_cell(ob)
            || !call::human_fast_paths(self.rt())
        {
            return Ok(None);
        }
        // S, held in a stack slot for the whole walk, as in `json_members`.
        let s = shape::shape_of(ob);
        if shape::is_dictionary(s) {
            return Ok(None);
        }
        // This walk's own reference, as in `json_shape_members`. (A second look at the shape here
        // would build the text of a shape that has one object.)
        let Some(text) = shape_cache::json::text_of(self.rt(), s) else {
            let mut any = false;
            let walked = self.json_members(o, |cx, k, v| {
                any = other(cx, state, k, None, v, any)?;
                Ok(())
            })?;
            return Ok(walked.then_some(any));
        };
        core::hint::black_box(&s);
        call::fast_hit!(13);
        call::fast_hit!(25);
        // The polls of EnumerableOwnProperties step 3 and of each key of K, in one step.
        self.poll_interrupts(text.polls + text.keys.len() as u32)?;
        let (kernel, mut any) = (Kernel::detect(), false);
        for key in &text.keys {
            // Step 8.a, SerializeJSONProperty step 1: Get(O, P), as in `json_members`.
            let fast = if shape::shape_of(ob) == s && !key.accessor {
                props::field_get(ob, s, key.field.into())
            } else {
                HOLE
            };
            let v = if fast != HOLE {
                fast
            } else {
                property::get(self.cx, ob, shape::key_at(s, key.index.into()))?
            };
            let bytes = text.of(key);
            let to = out(state);
            let skip = usize::from(!any);
            if let Some(bytes) = bytes
                && to.len() <= limit
                && if GAP {
                    let line = Line {
                        separator: &separator[skip..],
                        key: &bytes[1..],
                    };
                    push_plain(self.rt(), kernel, line, v, to)
                } else {
                    push_plain(self.rt(), kernel, &bytes[skip..], v, to)
                }
            {
                any = true;
                continue;
            }
            let k = Self::local(shape::key_at(s, key.index.into()));
            any = other(self, state, k, bytes, Self::local(v), any)?;
        }
        core::hint::black_box(&s);
        Ok(Some(any))
    }

    /// SerializeJSONArray (§25.5.2.6) step 8 on `a` with the length `len`, no ReplacerFunction and
    /// no gap, for the text `out(state)` that already has the `[`: the separators, and the elements
    /// with a plain value ([`Cx::json_write_members`]). `other(cx, state, index, value)` writes
    /// any other element (after its separator); it also gets each element that comes while the text
    /// is longer than `limit`.
    ///
    /// `Ok(false)` when `a` is no Array: nothing ran, nothing was written. GC point.
    pub fn json_write_elements<T>(
        &mut self,
        a: Local<'s, JsObject>,
        len: u64,
        limit: usize,
        state: &mut T,
        out: impl Fn(&mut T) -> &mut JsonText,
        other: impl FnMut(&mut Self, &mut T, u64, Local<'s>) -> JsResult<()>,
    ) -> JsResult<bool> {
        self.json_write_elements_with(a, len, limit, b",", state, out, other)
    }

    /// [`Cx::json_write_elements`] for a text with a gap: `separator` as in [`Cx::json_write_members_with`]. GC point.
    #[allow(clippy::too_many_arguments)]
    pub fn json_write_elements_with<T>(
        &mut self,
        a: Local<'s, JsObject>,
        len: u64,
        limit: usize,
        separator: &[u8],
        state: &mut T,
        out: impl Fn(&mut T) -> &mut JsonText,
        other: impl FnMut(&mut Self, &mut T, u64, Local<'s>) -> JsResult<()>,
    ) -> JsResult<bool> {
        // (a loop of its own for each, as for the members)
        if separator.len() == 1 {
            self.write_elements::<T, false>(a, len, limit, separator, state, out, other)
        } else {
            self.write_elements::<T, true>(a, len, limit, separator, state, out, other)
        }
    }

    /// [`Cx::json_write_elements_with`]; `GAP`: `separator` is more than the `,`.
    #[allow(clippy::too_many_arguments)]
    fn write_elements<T, const GAP: bool>(
        &mut self,
        a: Local<'s, JsObject>,
        len: u64,
        limit: usize,
        separator: &[u8],
        state: &mut T,
        out: impl Fn(&mut T) -> &mut JsonText,
        mut other: impl FnMut(&mut Self, &mut T, u64, Local<'s>) -> JsResult<()>,
    ) -> JsResult<bool> {
        let ab = a.bits();
        if kinds::cell_kind(ab) != kinds::ARRAY.get() || !call::human_fast_paths(self.rt()) {
            return Ok(false);
        }
        let kernel = Kernel::detect();
        for i in 0..len {
            if i % u64::from(POLLS) == 0 {
                self.poll_interrupts((len - i).min(POLLS.into()) as u32)?;
            }
            // Step 8.a, SerializeJSONProperty step 1: Get(O, ! ToString(𝔽(index))). User code in
            // `other` can change the Array, so each element looks again.
            let v = match u32::try_from(i).ok().and_then(|i| object::array_get(ab, i)) {
                Some(v) => v,
                None => property::get_index(self.cx, ab, i)?,
            };
            let before: &[u8] = match (GAP, i) {
                (false, 0) => b"",
                (false, _) => b",",
                (true, _) => &separator[usize::from(i == 0)..],
            };
            let to = out(state);
            if to.len() <= limit && push_plain(self.rt(), kernel, before, v, to) {
                continue;
            }
            to.push_ascii(before);
            other(self, state, i, Self::local(v))?;
        }
        Ok(true)
    }
}
