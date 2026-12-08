//! The JSON.stringify text on the string payload (H20 part 2; OXC-PERF wave 3 W3-JSON-QUOTE),
//! and the member walk of a plain object (H20 part 2; route JSON-STRINGIFY-FAST).
//!
//! ```text
//! Cx::json_quote_into   QuoteJSONString (§25.5.2.3) of a flat string, appended   quote, keys
//! Cx::json_push_flat    the units of a flat string, appended as they are         numbers, rawJSON
//! Cx::json_text_finish  the string of the text                                   the result
//! Cx::json_members      SerializeJSONObject (§25.5.2.5) steps 6 and 8 with no     the members
//!                       PropertyList: K and the Get of each key, from the shape
//! ```
//!
//! The text is a [`JsonText`]: one-byte until the first code unit above 0xFF, then two-byte
//! (`string/json_quote.rs`). The first two methods take `&self`: they are not GC points; they
//! read the payload in place and run no user code. The quote uses the SIMD body of the CPU
//! (SSE2 or AVX2 on x86-64, NEON on aarch64, simd128 on wasm32, SWAR elsewhere). That body is
//! a human fast path (FASTDIFF row `json-quote`): `Cx::set_human_fast_paths(false)` makes it
//! the per-unit reference loop.
//!
//! The member walk ([`Cx::json_members`]) is a human fast path too (FASTDIFF row
//! `json-members`). For an object it takes, K = EnumerableOwnProperties(O, key) (§7.3.23) is
//! the enumerable string keys of the object's shape S, in shape order, and Get(O, P) of a key
//! is the value in its field while O still has the shape S:
//!
//! | Guard (all read before the walk) | Why it makes K the keys of S |
//! |---|---|
//! | kind OBJECT | no exotic own property (an Array, a String wrapper, a function's lazy `prototype`, a routed kind such as a proxy or an arguments object, a TypedArray view) |
//! | no elements cell (+16) | no array-index key: a fast shape never holds one (OM-10), so O has no integer key and the keys of S are all its keys, in `[[OwnPropertyKeys]]` order (strings, then symbols) |
//! | a fast shape (not DICTIONARY) | the descriptors of S are the keys and attributes in property order |
//! | the switch is on | FASTDIFF compares the walk with the spec steps |
//!
//! Per key of K, in order: one interrupt poll, then Get(O, P). It is the value in the field
//! when O still has the shape S, the property is a data property and the value is not HOLE (a
//! lazy global key, which `[[Get]]` installs on its read); else it is `[[Get]]` itself (an
//! accessor's getter, or a property that the caller's user code changed). The caller's
//! callback then runs SerializeJSONProperty steps 2-12 for it, which may run user code (a
//! `toJSON`, a getter of a nested object, a proxy trap). That code can change O, so the shape
//! test runs again before each read. A shape that O had at the start and has again (a
//! property added and deleted, the last one) has the same keys, attributes and fields. S
//! stays alive (and its id is not reused) while the walk runs: the walk holds it in a Rust
//! local, which the conservative stack scan keeps (H10). Its descriptors never change below
//! its count (`shape.rs`), so K, read from S, is the K of the start.
//!
//! The interrupt polls are those of the spec steps: one per own key of `[[OwnPropertyKeys]]`
//! (every key of S but a private name) before the first Get, as EnumerableOwnProperties step
//! 3 polls, and one before each Get, as the loop of SerializeJSONObject step 8 polls.

use ep9_value::JsResult;

use super::{Cx, FlatStr, JsKey, JsObject, JsString, Local};
use crate::frame::HOLE;
use crate::object::{self, attr};
use crate::string::json_quote::Kernel;
use crate::string::{self, JsonText, MAX_STRING_LENGTH};
use crate::{call, key, kinds, property, props, shape, symbol};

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

    /// SerializeJSONObject ( state, value ) (§25.5.2.5) steps 6 and 8 for a `state` with no
    /// `[[PropertyList]]`: for each key P of K = EnumerableOwnProperties(`o`, key), in order,
    /// `member(cx, P, Get(o, P))`, where `member` runs steps 8.a-b (SerializeJSONProperty steps
    /// 2-12 on the value, then the member's text). `Ok(true)` once every key has had its call;
    /// `Ok(false)` if `o` is not an object the walk takes (module docs): nothing ran, no poll
    /// was taken, and the caller runs the spec steps. K and each Get are read from the shape and
    /// the fields of `o` where that gives the spec's result, else from `[[Get]]` (module docs).
    /// The interrupt polls of the spec steps run here; `Err` if the isolate must stop, or from
    /// `[[Get]]` or `member`. GC point (`[[Get]]`, `member`).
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
        // S, held in this Rust local for the whole walk (module docs).
        let s = shape::shape_of(ob);
        if shape::is_dictionary(s) {
            return Ok(false);
        }
        let n = shape::count(s);
        call::fast_hit!(10);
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
        Ok(true)
    }
}
