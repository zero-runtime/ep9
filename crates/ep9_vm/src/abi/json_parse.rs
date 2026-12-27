//! The JSON.parse text, keys, strings and members on the string payload and the shape tree
//! (H20 part 2; route JSON-PARSE-FAST).
//!
//! ```text
//! Cx::json_parse_text  the text of a fast parse: a SEQ string; None for a SLICED one (no copy)
//!                      and with the human fast paths off (FASTDIFF row `json-parse`)
//! Cx::json_units       the code units of a flat string in place: a view that borrows the Cx
//!                      (H20 R3), so the parser takes it again after each `&mut Cx` call
//! Cx::json_key         the atom of the units from..to of a flat string: no string is made when
//!                      the atom exists
//! Cx::json_string      the string of the units from..to of a flat string (never a slice of the
//!                      text): a copy, or an equal string of the last time (`json_object.rs`)
//! Cx::json_member      CreateDataProperty of a new key on a plain object through the
//!                      transition of its shape: no own-property lookup, then the field store
//! ```
//!
//! The text stays live while the parse runs: the builtin holds it in a `Local` (H10), and a
//! cell never moves (H19). A SEQ string keeps its kind and its code units for its whole life
//! (`string.rs`: only a CONS or SLICED cell turns THIN), so each view of the text that the
//! parser takes reads the same units in the same encoding.

use super::{Cx, FlatStr, JsKey, JsObject, JsString, Local, json_object};
use crate::object::attr;
use crate::string::{self, JsStr, json_scan};
use crate::{atoms, call, key, kinds, props, shape};

impl<'s> Cx<'s> {
    /// The text that a JSON.parse fast parse reads: the flat form of `s` when it is a SEQ
    /// string (a CONS, its flat SEQ form; a THIN string, its SEQ atom). `None` for a SLICED
    /// string, and when the human fast paths are off (`Cx::set_human_fast_paths`): the caller
    /// runs the spec steps. GC point.
    ///
    /// A human fast path (FASTDIFF row `json-parse`): the builtin parses the units in place
    /// ([`Cx::json_units`]), makes keys and strings from ranges of them ([`Cx::json_key`],
    /// [`Cx::json_string`]), and adds the members of an object with [`Cx::json_member`].
    pub fn json_parse_text(
        &mut self,
        s: impl Into<Local<'s, JsString>>,
    ) -> Option<Local<'s, FlatStr>> {
        if !call::human_fast_paths(self.rt()) {
            return None;
        }
        // GC point (the flat form of a CONS): `s` lives in the caller's Local.
        let f = string::flatten(self.cx, s.into().bits());
        // A SLICED string (its flat form is itself): the spec steps, which read its units
        // through a Rust buffer that the heap limit does not count. A view of the slice could
        // read a cell that dies (atomize can turn a SLICED cell THIN in place), and a SEQ copy
        // on the JS heap could pass `max_heap_bytes` where the spec steps do not (the slice
        // keeps its parent live).
        if !string::is_seq(f) {
            return None;
        }
        call::fast_hit!(14);
        Some(Self::local(f))
    }

    /// The code units of the flat string `s`, read in place (no copy): Latin-1 bytes or UTF-16
    /// code units. The view borrows the `Cx`, so it ends before the next `&mut Cx` call (H20
    /// R3). Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, JsStr};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let n = iso
    ///     .with_cx(|cx| {
    ///         let s = cx.new_string("{\"a\":1}")?;
    ///         let flat = cx.flatten(s)?;
    ///         Ok(match cx.json_units(flat) {
    ///             JsStr::Latin1(b) => b.iter().filter(|&&c| c == b'"').count(),
    ///             JsStr::Utf16(_) => 0,
    ///         })
    ///     })
    ///     .unwrap();
    /// assert_eq!(n, 2);
    /// ```
    #[inline(always)]
    pub fn json_units(&self, s: Local<'s, FlatStr>) -> JsStr<'_> {
        string::view_seq_first(self.cx, s.bits())
    }

    /// The property key (atom) whose text is the code units `from..to` of the flat string
    /// `s`: the atom of that text if it exists (a hash, a table probe and a compare: no
    /// string is made), else a new atom. Panics on a range that is not inside `s`. GC point
    /// (a new atom).
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// let same = iso
    ///     .with_cx(|cx| {
    ///         let s = cx.new_string("{\"length\":1}")?;
    ///         let flat = cx.flatten(s)?;
    ///         let k = cx.json_key(flat, 2, 8);
    ///         let length = cx.key("length");
    ///         Ok(k.is_same_bits(&length))
    ///     })
    ///     .unwrap();
    /// assert!(same);
    /// ```
    pub fn json_key(&mut self, s: Local<'s, FlatStr>, from: usize, to: usize) -> Local<'s, JsKey> {
        let rt = self.rt();
        // The view reads `s`, which the caller's Local keeps alive across the allocation of a
        // new atom (cells never move).
        let a = match string::view(self.cx, s.bits()) {
            JsStr::Latin1(b) => atoms::intern_latin1(rt, &b[from..to]),
            JsStr::Utf16(u) => atoms::intern_utf16(rt, &u[from..to]),
        };
        Self::local(a)
    }

    /// The string of the code units `from..to` of the flat string `s` (Latin-1 storage when every
    /// unit fits), never a slice that keeps `s` alive: a copy, or a cell with this text that the
    /// isolate knows (the empty string, a string of one unit, one of the last strings that this
    /// method made: `json_object.rs` `Strings`). Panics on a range that is not inside `s`. GC
    /// point.
    pub fn json_string(
        &mut self,
        s: Local<'s, FlatStr>,
        from: usize,
        to: usize,
    ) -> Local<'s, JsString> {
        let rt = self.rt();
        // As in `json_key`: the view of `s` outlives the allocation safely.
        let c = match string::view(self.cx, s.bits()) {
            JsStr::Latin1(b) => json_object::string_of(rt, &b[from..to]),
            JsStr::Utf16(u) => {
                let u = &u[from..to];
                // A short one-byte string in a two-byte text: its bytes on the stack.
                let mut b = [0u8; 64];
                let short = u.len() <= b.len();
                if short && json_scan::narrow(u, &mut b) {
                    json_object::string_of(rt, &b[..u.len()])
                } else if !short && json_scan::is_narrow(u) {
                    string::new_latin1_from_units(rt, u)
                } else {
                    string::new_seq_utf16(rt, u)
                }
            }
        };
        Self::local(c)
    }

    /// The string of the units `text`, as [`Cx::json_string`] makes it. GC point.
    pub fn json_string_of(&mut self, text: JsStr<'_>) -> Local<'s, JsString> {
        Self::local(match text {
            JsStr::Latin1(b) => json_object::string_of(self.rt(), b),
            JsStr::Utf16(u) => string::new_string_utf16(self.rt(), u),
        })
    }

    /// CreateDataProperty(`o`, `key`, `v`) (§7.3.5) when `o` is a plain object (kind OBJECT)
    /// with a tree shape S (extensible, not dictionary, not unique, not a prototype) that has a transition
    /// for `key` with the attributes {writable, enumerable, configurable}: `o` gets the child
    /// shape and `v` in the new field, and the call gives true. Else false, and nothing
    /// changed: the caller runs CreateDataProperty. Also false when the human fast paths are
    /// off. No JS runs. GC point (a SLOTS cell that grows).
    ///
    /// Why the result is CreateDataProperty's: a transition of S for `key` exists only if S
    /// has no property `key` (`shape::add_with`), and a plain object's only own properties
    /// with a string key that is not an array index are those of its shape (an index key never
    /// has a transition: it goes to the elements or to dictionary mode). So OrdinaryGetOwnProperty
    /// gives undefined, the object is extensible (its shape says so), and
    /// ValidateAndApplyPropertyDescriptor adds the property: the same steps as `props::own_add`
    /// after `shape::add_with` found the transition (`props::own_add_on`).
    ///
    /// A JSON text whose objects have the same keys in the same order (an array of records)
    /// takes the transition that the first object made for every later object: the shape tree
    /// is the cache.
    pub fn json_member(
        &mut self,
        o: Local<'s, JsObject>,
        key: Local<'s, JsKey>,
        v: impl Into<Local<'s>>,
    ) -> bool {
        let rt = self.rt();
        let (ob, k, vb) = (o.bits(), key.bits(), v.into().bits());
        if kinds::cell_kind(ob) != kinds::OBJECT.get() || !call::human_fast_paths(rt) {
            return false;
        }
        let s = shape::shape_of(ob);
        let not_tree = shape::flag::DICTIONARY | shape::flag::UNIQUE | shape::flag::PROTOTYPE;
        if shape::flags(s) & (not_tree | shape::flag::EXTENSIBLE) != shape::flag::EXTENSIBLE {
            return false;
        }
        debug_assert!(
            !shape::is_prototype_object(ob),
            "a prototype has a unique shape"
        );
        let Some(child) = shape::find_transition(s, k, attr::DEFAULT, key::probe(k)) else {
            return false;
        };
        // GC point (a SLOTS cell): `o`, `v` and `child` live in Rust locals (CSS); `child` is
        // also a (weak) transition of S, and S is the shape of `o`.
        props::own_add_on(rt, ob, child, vb);
        true
    }
}
