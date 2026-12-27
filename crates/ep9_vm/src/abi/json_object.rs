//! The objects, arrays and strings of a JSON.parse, each made in one step from ready keys and
//! values (H20 part 2; route JSON-OBJECT-BUILD).
//!
//! ```text
//!  text   {"id":1,"name":"a"}  {"id":2,"name":"b","x":[]}
//!
//!  JsonObjects, the key tree: a node is a key after the keys of its parents
//!    ROOT ──"id"──> n1 ──"name"──> n2 ──"x"──> n3
//!                                  │            └ shape {id,name,x}: 3 in-object fields
//!                                  └ shape {id,name}: 2 in-object fields
//!  each node remembers the key that came after it the last time, and the first key of the last
//!  object that was a value under it: so most keys are found by one compare with the text
//!  (no hash, no atom lookup), and the end of an object is one allocation with its last shape
//! ```
//!
//! | Method | What it does | GC point |
//! |---|---|---|
//! | [`Cx::json_objects`], [`Cx::json_objects_keep`] | take the tree of the isolate for one parse; give it back | no |
//! | [`JsonObjects::first_key`], [`JsonObjects::next_key`] | the expected key, if it is the text at a position | no |
//! | [`JsonObjects::find_key`] | the node of another key that the tree has | no |
//! | [`Cx::json_add_key`] | a new node | yes |
//! | [`JsonValues`] | the stack of the values that have no container yet | [`Cx::json_spill`] |
//! | [`Cx::json_object`] | the object with the keys of a node and the last values | yes |
//! | [`Cx::json_array`] | the Array of the last values | yes |
//! | [`Cx::json_known_string`] | the string of a text, if the isolate has one at hand ([`Strings`]) | no |
//! | [`Cx::json_string`] (`json_parse.rs`) | the string of a range of the text | yes |
//!
//! **Why the object is the one of the spec steps.** JSON.parse makes an object with
//! CreateDataProperty for each member, in the order of the text (§25.5.1 step 6, the evaluation
//! of the ObjectLiteral). No JS can see it before its last member, so one allocation with all
//! members gives the same object. The keys of a path in the tree are atoms with no array index
//! among them and no key twice ([`Cx::json_add_key`] refuses both), so the shape is the one that
//! these adds give in this order from an empty object, as for an object literal with these keys
//! (`object_from_boilerplate`): one in-object field per key ([`capacity_for`]). A key that the
//! tree refuses ends the use of the tree for this object: the parser then adds the members one
//! by one.
//!
//! **What keeps the cells of the tree alive.** While a parse runs, the atoms and shapes of the
//! nodes are in one ELEMENTS cell that [`JsonObjects`] names: it is a value on the native stack,
//! which the conservative stack scan reads (H10; the rule of `Local`). [`JsonValues`] is on the
//! native stack too; its older values are in cells that it names. After the parse the tree
//! goes back to the isolate and is no root: the next collection drops it (`shape_cache/json.rs`,
//! the rule of the JSON table of the shapes).
//!
//! The tree and the strings are Rust memory of one isolate with bounds ([`MAX_NODES`],
//! [`PLACES`]). They change no result: with an empty tree the same steps run with more work.

use core::cell::{Cell, OnceCell};
use core::marker::PhantomData;

use ep9_heap::{CellPtr, layout};
use ep9_value::JsResult;

use super::{Cx, JsArray, JsKey, JsObject, JsString, Local};
use crate::arguments::InitStores;
use crate::elements::{self, kind as ek};
use crate::frame::{UNDEFINED, int32_bits};
use crate::interp::keepcall::host_fires;
use crate::key;
use crate::object::{self, arr, attr, delems, elems, init, obj};
use crate::runtime::{Atom, Root, Runtime};
use crate::shape::{self, Added};
use crate::string::json_quote::units_of;
use crate::string::json_scan::{JsonScan, JsonVector};
use crate::string::{self, JsStr};
use crate::{field_rep, kinds, property};

/// The most keys of an object that the tree describes.
const MAX_KEYS: usize = 128;
/// The most nodes of a tree (each 64 bytes, and at most 8 bytes of the index).
const MAX_NODES: usize = 2048;
/// The most keys that can follow one key: more than this and the shape of the keys so far has no
/// free transition (`shape::MAX_TRANSITIONS`).
const MAX_CHILDREN: u16 = shape::MAX_TRANSITIONS as u16;
/// The most first keys (each capacity has its own root shape).
const MAX_FIRST_KEYS: u16 = 512;
/// The longest key of a node, in code units.
const MAX_KEY_LENGTH: usize = 256;
/// The places of the index that a key can have. So keys that somebody made to have one place cost a
/// few looks each, and most of them get no node.
pub(crate) const PROBES: usize = 16;
/// The tree adds no transition to a shape that has so many live ones. The other half of them is for
/// the rest of the program: an object literal with as many keys, or an iterator result, starts at
/// the same root shape as the objects of the tree.
pub(crate) const MAX_TAKEN: usize = shape::MAX_TRANSITIONS / 2;

/// The in-object fields of an object with `n` keys: one per key, as an object literal has. Past
/// 8 keys the next multiple of 8, so that objects with about as many keys share their shapes.
const fn capacity_for(n: usize) -> usize {
    if n <= 8 { n } else { n.next_multiple_of(8) }
}
const _: () = assert!(capacity_for(MAX_KEYS) <= obj::MAX_INOBJECT);

/// A place in the key tree of a parse: a key after the keys before it ([`JsonObjects`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JsonNode(u32);

impl JsonNode {
    /// The place before the first key.
    pub const ROOT: JsonNode = JsonNode(0);
}

/// What the text of a key says without a read of its atom: two keys of at most 16 one-byte units
/// are equal if these are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Parts {
    /// The first 8 bytes (a shorter key: its bytes, then zeros). A key with a unit above 0xFF: a
    /// mix of all units.
    head: u64,
    /// The last 8 bytes; 0 for a key of at most 8 units.
    tail: u64,
    /// The units; with [`WIDE`] if the key has a unit above 0xFF.
    len: u32,
}

/// The bit of [`Parts::len`] of a key with a unit above 0xFF. No text has such a length, so no
/// one-byte text is this key, whatever its first bytes are: `head` is a mix there, and a text can
/// be made whose bytes are equal to it.
const WIDE: u32 = 1 << 31;
const _: () = assert!(string::MAX_STRING_LENGTH + MAX_KEY_LENGTH < WIDE as usize);

/// One step of a hash: an FxHash-style mix.
#[inline(always)]
fn mix(h: u64, x: u64) -> u64 {
    (h.rotate_left(5) ^ x).wrapping_mul(0x517c_c1b7_2722_0a95)
}

/// The 8 bytes at `i` (little-endian: the byte at `i` is the low byte).
#[inline(always)]
fn word(t: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(t[i..i + 8].try_into().expect("8 bytes"))
}

/// The bytes of `b` (fewer than 8), as [`word`] gives them, then zeros.
#[inline(always)]
fn short_word(b: &[u8]) -> u64 {
    let n = b.len();
    debug_assert!(n < 8);
    if n >= 4 {
        // The two halves overlap in equal bytes.
        let half = |i: usize| u64::from(u32::from_le_bytes(b[i..i + 4].try_into().expect("4")));
        return half(0) | half(n - 4) << (8 * (n - 4));
    }
    b.iter().rev().fold(0, |w, &c| w << 8 | u64::from(c))
}

/// The head and the tail of the one-byte text `b` ([`Parts`]).
#[inline(always)]
fn head_tail(b: &[u8]) -> (u64, u64) {
    let n = b.len();
    if n < 8 {
        (short_word(b), 0)
    } else if n == 8 {
        (word(b, 0), 0)
    } else {
        (word(b, 0), word(b, n - 8))
    }
}

impl Parts {
    /// The parts of a key of at most [`MAX_KEY_LENGTH`] units.
    fn of(text: JsStr<'_>) -> Parts {
        match text {
            JsStr::Latin1(b) => {
                let (head, tail) = head_tail(b);
                Parts {
                    head,
                    tail,
                    len: b.len() as u32,
                }
            }
            JsStr::Utf16(u) => {
                debug_assert!(u.len() <= MAX_KEY_LENGTH);
                if u.iter().all(|&c| c <= 0xFF) {
                    // The parts of the same text in one-byte form.
                    let mut b = [0u8; MAX_KEY_LENGTH];
                    for (d, &c) in b.iter_mut().zip(u) {
                        *d = c as u8;
                    }
                    return Parts::of(JsStr::Latin1(&b[..u.len()]));
                }
                Parts {
                    head: u.iter().fold(0, |h, &c| mix(h, c.into())),
                    tail: 0,
                    len: u.len() as u32 | WIDE,
                }
            }
        }
    }

    fn hash(&self, from: u32) -> u64 {
        mix(
            mix(
                mix(u64::from(from) << 32 | u64::from(self.len), self.head),
                self.tail,
            ),
            0,
        )
    }
}

/// A key of the tree after the keys of its parents.
#[derive(Debug)]
struct Node {
    parts: Parts,
    /// The bits of a word of the text that belong to the key: all for 8 units or more.
    mask: u64,
    /// The node that came after this one the last time (0: none).
    next: u32,
    /// The first key of the last object that was a value under this key, or an element of an
    /// array under it (0: none).
    first: u32,
    parent: u32,
    /// The keys up to this one.
    count: u16,
    children: u16,
    /// The key.
    atom: u64,
    /// The shape of an object with these keys; 0 before the first one, or [`REFUSED`].
    shape: u64,
}
const _: () = assert!(size_of::<Node>() == 64);

/// [`Node::shape`] when no shape has these keys: a transition limit ([`MAX_TAKEN`],
/// `shape::add_with`).
const REFUSED: u64 = 1;

impl Node {
    fn root() -> Node {
        Node {
            // No text has this length, so no text is this key.
            parts: Parts {
                head: 1,
                tail: 0,
                len: WIDE - 1,
            },
            mask: 0,
            next: 0,
            first: 0,
            parent: 0,
            count: 0,
            children: 0,
            atom: UNDEFINED,
            shape: 0,
        }
    }

    /// The place after the closing quote, if this key and then `"` are the text `t` at `at`. A
    /// key of the tree has no unit that a JSON string writes with an escape, so the text
    /// is then this key and nothing else.
    #[inline(always)]
    fn read(&self, t: JsStr<'_>, at: usize) -> Option<usize> {
        match t {
            JsStr::Latin1(t) => {
                let end = at + self.parts.len as usize;
                if t.get(end) != Some(&b'"') {
                    return None;
                }
                // The key and its quote are in the text; a word may pass the end of the text.
                let head = match t.get(at..at + 8) {
                    Some(w) => u64::from_le_bytes(w.try_into().expect("8 bytes")) & self.mask,
                    None => short_word(&t[at..end.min(at + 7)]),
                };
                if head != self.parts.head {
                    return None;
                }
                if self.parts.len > 8 && !self.read_rest(t, end) {
                    return None;
                }
                Some(end + 1)
            }
            JsStr::Utf16(t) => self.read_utf16(t, at),
        }
    }

    /// [`Node::read`] of a key of more than 8 units that ends at `end`, after its first word.
    #[inline(always)]
    fn read_rest(&self, t: &[u8], end: usize) -> bool {
        word(t, end - 8) == self.parts.tail
            && (self.parts.len <= 16 || {
                let key = &t[end - self.parts.len as usize..end];
                same_key(self.atom, key)
            })
    }

    fn read_utf16(&self, t: &[u16], at: usize) -> Option<usize> {
        if self.parts.len & WIDE == 0 {
            let n = self.parts.len as usize;
            let end = at + n;
            if t.get(end) != Some(&u16::from(b'"')) {
                return None;
            }
            let word = |i: usize| t.get(i..).and_then(|t| t.first_chunk::<8>());
            if let Some(w) = word(at) {
                // A unit above 0xFF is 0xFF there, as U+00FF is: a key with that one takes the long way.
                let head = JsonVector::word8(w) & self.mask;
                if head != self.parts.head {
                    return None;
                }
                if n <= 8 {
                    if !has_max(head) {
                        return Some(end + 1);
                    }
                } else {
                    let tail = JsonVector::word8(word(end - 8)?);
                    if tail != self.parts.tail {
                        return None;
                    }
                    if n <= 16 && !has_max(head) && !has_max(tail) {
                        return Some(end + 1);
                    }
                }
            }
        }
        let end = at + (self.parts.len & !WIDE) as usize;
        if t.get(end) != Some(&u16::from(b'"')) {
            return None;
        }
        (units_of(self.atom) == JsStr::Utf16(&t[at..end])).then_some(end + 1)
    }
}

/// Is `text` the text of the atom `atom`? Out of line, and with all of it in registers (route
/// JSON-SCAN).
#[inline(never)]
fn same_key(atom: u64, text: &[u8]) -> bool {
    if kinds::cell_kind(atom) == kinds::SEQ_LATIN1.get() {
        string::is_latin1_text(atom, text)
    } else {
        same_other_key(atom, text)
    }
}

/// [`same_key`] of an atom in another form: a name that a program joined from parts of a two-byte
/// text has two-byte units, also if each of them is below 0x100.
#[cold]
#[inline(never)]
fn same_other_key(atom: u64, text: &[u8]) -> bool {
    units_of(atom) == JsStr::Latin1(text)
}

/// Whether a byte of `w` is 0xFF (true also for some other words).
#[inline(always)]
fn has_max(w: u64) -> bool {
    w & !w.wrapping_add(0x0101_0101_0101_0101) & 0x8080_8080_8080_8080 != 0
}

/// The nodes of a tree and where to find them.
#[derive(Debug)]
pub(crate) struct Tree {
    /// Node 0 is the place before the first key.
    nodes: Vec<Node>,
    /// The nodes by parent and key: an open table with a power of 2 places, at most half full (0:
    /// a free place). A key has [`PROBES`] places ([`places`]).
    index: Vec<u16>,
    /// %Object.prototype% of the realm of the shapes.
    proto: u64,
    /// The shapes of a new Array of the kinds PACKED_INT32, PACKED_DOUBLE and PACKED_ELEMENTS (0:
    /// not made yet), at half the kind.
    arrays: [u64; 3],
    /// The ELEMENTS cell with the array shapes (from entry 0) and the atom and the shape of each
    /// node ([`root_of`]); undefined before the first of them. A running parse has it in
    /// [`JsonObjects::roots`].
    roots: u64,
    /// The units of a string with escapes ([`JsonObjects::buffers`]). They hold no cell.
    bytes: Vec<u8>,
    units: Vec<u16>,
}

/// The entry of the atom of node `n` in the list of the roots; the next one is its shape.
const fn root_of(n: usize) -> usize {
    4 + 2 * n
}

const _: () = assert!(MAX_NODES <= u16::MAX as usize && 2 * MAX_NODES <= 1 << PLACE_BITS);

/// The bits of a hash that say where a node is.
const PLACE_BITS: u32 = 12;

/// The places of the key `p` after `from` in an index with `len` places (a power of 2), in the order
/// of a search. The steps grow, so full places next to each other do not make longer searches.
#[inline(always)]
fn places(from: u32, p: &Parts, len: usize) -> impl Iterator<Item = usize> {
    // The high bits: they depend on every byte of the parts, the low ones do not.
    let first = (p.hash(from) >> (64 - PLACE_BITS)) as usize;
    (0..PROBES).map(move |i| (first + i * (i + 1) / 2) & (len - 1))
}

/// The first place of the first key `key`, as in the largest index (tests).
#[cfg(test)]
pub(crate) fn first_place(key: &str) -> usize {
    let p = Parts::of(JsStr::Latin1(key.as_bytes()));
    places(0, &p, 1 << PLACE_BITS).next().expect("a place")
}

impl Tree {
    fn new(proto: u64) -> Tree {
        Tree {
            nodes: vec![Node::root()],
            index: vec![0; 16],
            proto,
            arrays: [0; 3],
            roots: UNDEFINED,
            bytes: Vec::new(),
            units: Vec::new(),
        }
    }

    #[cold]
    #[inline(never)]
    fn drop_buffers(&mut self) {
        (self.bytes, self.units) = (Vec::new(), Vec::new());
    }

    /// The node of the key `text` (its parts are `p`) after `from`.
    fn find(&self, from: u32, p: Parts, text: JsStr<'_>) -> Option<u32> {
        for i in places(from, &p, self.index.len()) {
            let n = u32::from(self.index[i]);
            if n == 0 {
                return None;
            }
            let node = &self.nodes[n as usize];
            if node.parent == from
                && node.parts == p
                && (p.len <= 16 || units_of(node.atom) == text)
            {
                return Some(n);
            }
        }
        None
    }

    /// A free place for a new node of the key `p` after `from`, if one of its places is free.
    fn free_place(&mut self, from: u32, p: &Parts) -> Option<usize> {
        if 2 * (self.nodes.len() + 1) > self.index.len() {
            self.index = vec![0; 4 * self.index.len()];
            for n in 1..self.nodes.len() {
                let node = &self.nodes[n];
                // A node with no place is only found as the expected key.
                if let Some(i) = self.first_free(node.parent, &node.parts) {
                    self.index[i] = n as u16;
                }
            }
        }
        self.first_free(from, p)
    }

    fn first_free(&self, from: u32, p: &Parts) -> Option<usize> {
        places(from, p, self.index.len()).find(|&i| self.index[i] == 0)
    }
}

/// The units of the largest buffer that stays with a tree ([`JsonObjects::buffers`]).
pub(crate) const MAX_BUFFER: usize = 4096;

/// The key tree of a running JSON.parse (module docs). It holds cells as a `Local` does: it stays
/// on the native stack.
pub struct JsonObjects<'s> {
    tree: Box<Tree>,
    /// [`Tree::roots`] while the parse runs: here, on the native stack, it is what keeps the atoms
    /// and the shapes alive.
    roots: u64,
    /// As `Local`: the scope, not `Send`, not `Sync`.
    scope: PhantomData<(&'s (), *const ())>,
}

impl JsonObjects<'_> {
    /// Two buffers for the units of a string that the parser writes itself (one with escapes). They
    /// stay with the key tree, so a small text with such a string needs no allocation of its own; one
    /// that a long string made large does not ([`Cx::json_objects_keep`]).
    ///
    /// # Examples
    ///
    /// ```
    /// use ep9_vm::{Isolate, IsolateConfig};
    ///
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let mut objects = cx.json_objects();
    ///     let (bytes, _) = objects.buffers();
    ///     bytes.clear();
    ///     bytes.extend_from_slice(b"line\nline");
    ///     cx.json_objects_keep(objects);
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn buffers(&mut self) -> (&mut Vec<u8>, &mut Vec<u16>) {
        let Tree { bytes, units, .. } = &mut *self.tree;
        (bytes, units)
    }

    #[inline(always)]
    fn node(&self, n: JsonNode) -> &Node {
        &self.tree.nodes[n.0 as usize]
    }

    /// The number of keys up to `n`: the members of an object that ends there.
    #[inline(always)]
    pub fn key_count(&self, n: JsonNode) -> usize {
        self.node(n).count.into()
    }

    /// If the text `t` at `at` (after the opening quote) is the first key of the last object
    /// under `place`, and its closing quote: its node and the place after that quote. `None`
    /// says nothing.
    #[inline(always)]
    pub fn first_key(&self, place: JsonNode, t: JsStr<'_>, at: usize) -> Option<(JsonNode, usize)> {
        let n = JsonNode(self.node(place).first);
        Some((n, self.node(n).read(t, at)?))
    }

    /// If the text `t` at `at` (after the opening quote) is the key that came after `from` the last
    /// time, and its closing quote: its node and the place after that quote. `None` says nothing.
    #[inline(always)]
    pub fn next_key(&self, from: JsonNode, t: JsStr<'_>, at: usize) -> Option<(JsonNode, usize)> {
        let n = JsonNode(self.node(from).next);
        Some((n, self.node(n).read(t, at)?))
    }

    /// The node of the key `key` (its text, with no escape) after `from`, if the tree has it. It
    /// is the expected key from now on: after `from`, or for a first key (`from` is
    /// [`JsonNode::ROOT`]) under `place`.
    pub fn find_key(
        &mut self,
        from: JsonNode,
        place: JsonNode,
        key: JsStr<'_>,
    ) -> Option<JsonNode> {
        if key.len() > MAX_KEY_LENGTH {
            return None;
        }
        let n = self.tree.find(from.0, Parts::of(key), key)?;
        self.expect(from, place, n);
        Some(JsonNode(n))
    }

    fn expect(&mut self, from: JsonNode, place: JsonNode, n: u32) {
        if from == JsonNode::ROOT {
            self.tree.nodes[place.0 as usize].first = n;
        } else {
            self.tree.nodes[from.0 as usize].next = n;
        }
    }

    /// Makes room for the entry `i` in the list of the roots. GC point.
    fn root(&mut self, rt: &Runtime, i: usize) {
        let old = self.roots;
        let have = if old == UNDEFINED {
            0
        } else {
            object::list_len(old)
        };
        if i < have {
            return;
        }
        // GC point: `old` lives in a Rust local.
        let list = object::new_list(rt, (i + 1).max(2 * have).max(16), UNDEFINED);
        for i in 0..have {
            object::list_set(rt, list, i, object::list_get(old, i));
        }
        self.roots = list;
    }

    /// The shape of the objects with the keys of node `n`, made with the values of the first one
    /// (`field_rep::initial`); `None` at a transition limit. For no key the shape of `{}`. GC
    /// point: the caller keeps the values rooted.
    #[cold]
    #[inline(never)]
    fn make_shape(&mut self, rt: &Runtime, n: u32, values: &[u64]) -> Option<u64> {
        // GC point.
        self.root(rt, root_of(n as usize) + 1);
        let nodes = &self.tree.nodes;
        if nodes[n as usize].shape == REFUSED {
            return None;
        }
        let count = values.len();
        let capacity = if count == 0 {
            EMPTY_CAPACITY
        } else {
            capacity_for(count) as u8
        };
        // The nodes of the keys, and the longest part of them that has a shape already.
        let mut path = [0u32; MAX_KEYS];
        let mut at = n;
        let (mut done, mut s) = (0, 0);
        for i in (0..count).rev() {
            path[i] = at;
            let node = &nodes[at as usize];
            if s == 0 && node.shape > REFUSED && shape::capacity(node.shape) == capacity {
                (done, s) = (i + 1, node.shape);
            }
            at = node.parent;
        }
        debug_assert_eq!(at, 0, "a value for each key");
        if s == 0 {
            // GC point.
            s = shape::initial_shape(rt, self.tree.proto, kinds::OBJECT, capacity);
        }
        for (&p, &v) in path.iter().zip(values).skip(done) {
            let atom = self.tree.nodes[p as usize].atom;
            let known = shape::find_transition(s, atom, attr::DEFAULT, key::probe(atom)).is_some();
            let added = if known || shape::transition_count(s) < MAX_TAKEN {
                // GC point: `s` lives in a Rust local, and a shape keeps its parents.
                shape::add_with(rt, s, atom, attr::DEFAULT, field_rep::initial(v))
            } else {
                Added::Dictionary
            };
            match added {
                Added::Shape(child) => s = child,
                Added::Dictionary => {
                    self.tree.nodes[n as usize].shape = REFUSED;
                    return None;
                }
            }
        }
        object::list_set(rt, self.roots, root_of(n as usize) + 1, s);
        self.tree.nodes[n as usize].shape = s;
        Some(s)
    }

    /// The shape of a new Array of the packed kind `k`. GC point.
    #[inline(always)]
    fn array_shape(&mut self, rt: &Runtime, k: u8) -> u64 {
        match self.tree.arrays[usize::from(k / 2)] {
            0 => self.make_array_shape(rt, k),
            s => s,
        }
    }

    #[cold]
    #[inline(never)]
    fn make_array_shape(&mut self, rt: &Runtime, k: u8) -> u64 {
        // GC points: `s` lives in a Rust local.
        let s = shape::new_array_shape(rt, k);
        self.root(rt, 3);
        object::list_set(rt, self.roots, usize::from(k / 2), s);
        self.tree.arrays[usize::from(k / 2)] = s;
        s
    }
}

/// The in-object slots of `{}` (`object::new_object`).
const EMPTY_CAPACITY: u8 = 4;

const _: () = assert!(
    ek::PACKED_INT32 == 0 && ek::PACKED_DOUBLE == 2 && ek::PACKED_ELEMENTS == 4,
    "half of a packed kind is 0, 1 or 2"
);

// ---- the values --------------------------------------------------------------------------------

/// The values that stay on the native stack.
const WINDOW: usize = 64;
/// The older values go to a cell in steps of this many.
const CHUNK: usize = WINDOW / 2;
/// The most values of a cell: the most steps that fit in a cell of a small page (H09), so no cell
/// is a large object.
pub(crate) const MAX_ROOM: usize = ((layout::MAX_SMALL_SIZE - elems::DATA) / 8 - 1) / CHUNK * CHUNK;
const _: () = assert!(MAX_ROOM == 992);

/// The values of the open containers of a JSON.parse, innermost last.
///
/// ```text
///  oldest values                                                               last values
///  [none, 32] <── ... <── [prev, 32] <── [prev, 64] <──────── [prev, 64]       near: up to 64
///   full           full    full           chunk: 32 used,      spare: empty,    (on the native
///                                         32 free              or there is none  stack)
/// ```
///
/// | Part | Rule |
/// |---|---|
/// | the cells | ELEMENTS cells. A new one has room for an eighth of the values in the cells before it, 32 to 992: so n values need at most 34 + n / 992 allocations, and little room is free |
/// | `chunk` | the only cell with free room. It can be old when the next 32 values go in, so these stores have the barrier |
/// | `spare` | the cell after `chunk`, if the values went back over its start: the next cell is this one. So many short arrays at the end of a full cell do not make a cell each |
/// | free room, and all of the spare | undefined, or values that left. They do no harm in a young cell: it is garbage after the parse, and in the parse such a value is in an object or an array that lives (or a later equal key replaced it) |
/// | `old` | an old cell that got younger values is a root of the next minor collection, also when its parse has ended, and would keep a dead result alive. So from the first such store on, a value that leaves is cleared |
///
/// It holds cells as a `Local` does: it stays on the native stack, where the conservative stack
/// scan reads `near`, `chunk` and `spare` (H10).
pub struct JsonValues<'s> {
    /// The first `n` are the last values; the others are stale.
    near: [u64; WINDOW],
    n: usize,
    /// The newest cell of older values (undefined: none).
    chunk: u64,
    /// The values in the cells, and those in the newest one (0: there is no cell); both in steps
    /// of 32.
    spilled: usize,
    used: u32,
    /// The next cell, empty (undefined: none).
    spare: u64,
    /// 1 after a store into an old cell, else 0.
    old: u32,
    /// As `Local`: the scope, not `Send`, not `Sync`.
    scope: PhantomData<(&'s (), *const ())>,
}

/// The window is at offset 0: the parser, which has this struct at its own offset 0, needs no second
/// address for it (route JSON-SCAN). rustc puts the largest field first.
const _: () = assert!(
    core::mem::offset_of!(JsonValues<'static>, near) == 0,
    "rustc moved `near` away from offset 0. Nothing is wrong, but the loop of the JSON parser then keeps \
     one more address on the native stack, and at some places of the stack a parse can take up to 1.9 \
     times as long on aarch64. Make `near` the first field in memory again (route JSON-SCAN)"
);

impl Default for JsonValues<'_> {
    fn default() -> Self {
        JsonValues {
            near: [UNDEFINED; WINDOW],
            n: 0,
            chunk: UNDEFINED,
            spilled: 0,
            used: 0,
            spare: UNDEFINED,
            old: 0,
            scope: PhantomData,
        }
    }
}

/// The most values of the cell `chunk` (0 for undefined: no cell).
fn room_of(chunk: u64) -> usize {
    if chunk == UNDEFINED {
        0
    } else {
        object::list_len(chunk) - 1
    }
}

/// The room of a new cell after cells with `spilled` values.
fn next_room(spilled: usize) -> usize {
    (spilled / 8).next_multiple_of(CHUNK).clamp(CHUNK, MAX_ROOM)
}

/// The values `from..to` of the cell `chunk`.
#[inline(always)]
fn values_of(chunk: u64, from: usize, to: usize) -> impl Iterator<Item = u64> {
    assert!(to <= room_of(chunk), "value {to} of a cell with less room");
    let c = object::cell(chunk);
    // The cell before this one is entry 0.
    (from + 1..to + 1).map(move |i| object::rd(c, elems::DATA + 8 * i))
}

impl<'s> JsonValues<'s> {
    #[inline(always)]
    pub fn len(&self) -> usize {
        self.spilled + self.n
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// True if `more` values go in with no [`Cx::json_spill`] before (at most half the window).
    #[inline(always)]
    pub fn has_room(&self, more: usize) -> bool {
        debug_assert!(more <= CHUNK);
        self.n + more <= WINDOW
    }

    /// Appends `v`. Panics without room ([`JsonValues::has_room`]).
    #[inline(always)]
    pub fn push(&mut self, v: impl Into<Local<'s>>) {
        self.near[self.n] = v.into().bits();
        self.n += 1;
    }

    /// Value `i` from the end (0: the last one), `i` below [`JsonValues::len`] and 32.
    pub fn last(&mut self, i: usize) -> Local<'s> {
        self.want(i + 1);
        Local::from_bits(self.near[self.n - 1 - i])
    }

    /// Puts `v` in place of the last value.
    pub fn set_last(&mut self, v: impl Into<Local<'s>>) {
        self.want(1);
        self.near[self.n - 1] = v.into().bits();
    }

    /// Removes the last value.
    pub fn pop(&mut self) -> Local<'s> {
        let v = self.last(0);
        self.n -= 1;
        v
    }

    /// Takes the newest 32 values of the cells back if fewer than `k` values are near.
    fn want(&mut self, k: usize) {
        assert!(k <= CHUNK && k <= self.len(), "no value {k} from the end");
        if self.n < k {
            self.near.copy_within(..self.n, CHUNK);
            self.take_chunk(CHUNK);
            self.n += CHUNK;
        }
    }

    /// Takes the newest 32 values out of the cells, and copies the first `k` of them to the window.
    fn take_chunk(&mut self, k: usize) {
        let from = self.used as usize - CHUNK;
        for (near, v) in self
            .near
            .iter_mut()
            .zip(values_of(self.chunk, from, from + k))
        {
            *near = v;
        }
        self.drop_spilled(CHUNK);
    }

    /// Drops the last `count` values of the newest cell; an empty cell is the spare one.
    fn drop_spilled(&mut self, count: usize) {
        let used = self.used as usize;
        assert!(count <= used && used <= room_of(self.chunk));
        self.used -= count as u32;
        self.spilled -= count;
        if self.old != 0 {
            let (c, put) = (object::cell(self.chunk), InitStores::new());
            for i in used - count..used {
                // E1: undefined is not a cell.
                put.init(c, elems::DATA + 8 * (i + 1), UNDEFINED);
            }
        }
        if self.used == 0 {
            self.spare = self.chunk;
            self.chunk = object::list_get(self.chunk, 0);
            self.used = room_of(self.chunk) as u32;
        }
    }

    /// Goes on to the next cell: the spare one, or a new one (true). GC point: the values and the
    /// cells are on the native stack.
    fn next_chunk(&mut self, rt: &Runtime) -> bool {
        debug_assert_eq!(self.used as usize, room_of(self.chunk), "it is full");
        let new = self.spare == UNDEFINED;
        if new {
            let room = next_room(self.spilled);
            // GC point. The heap fills a new cell with undefined.
            let c = rt.alloc(kinds::ELEMENTS, elems::DATA + 8 * (room + 1));
            // E2: `c` is the newest cell.
            init(c, elems::CAPACITY, int32_bits(room as i32 + 1));
            init(c, elems::DATA, self.chunk);
            self.spare = c.to_value().to_bits();
        }
        debug_assert_eq!(object::list_get(self.spare, 0), self.chunk);
        self.chunk = core::mem::replace(&mut self.spare, UNDEFINED);
        self.used = 0;
        new
    }

    /// Drops the last `count` values.
    #[inline(always)]
    fn drop_last(&mut self, count: usize) {
        if count <= self.n {
            self.n -= count;
        } else {
            self.drop_chunks(count);
        }
    }

    #[cold]
    #[inline(never)]
    fn drop_chunks(&mut self, count: usize) {
        let len = self.len() - count;
        while self.spilled >= len + CHUNK {
            let steps = (self.spilled - len) / CHUNK;
            self.drop_spilled((self.used as usize).min(steps * CHUNK));
        }
        // The rest is in the window: nothing, or the first values of the last step.
        self.n = 0;
        if self.spilled > len {
            let k = len + CHUNK - self.spilled;
            self.take_chunk(k);
            self.n = k;
        }
    }

    /// `put(i, v)` for each of the last `count` values, value i of them; the newest cells first.
    fn each_last(&self, count: usize, mut put: impl FnMut(usize, u64)) {
        let from = self.len() - count;
        for (i, &v) in self.near[..self.n].iter().enumerate() {
            if self.spilled + i >= from {
                put(self.spilled + i - from, v);
            }
        }
        let (mut chunk, mut start, mut used) = (self.chunk, self.spilled, self.used as usize);
        while start > from {
            start -= used;
            let first = from.saturating_sub(start);
            for (i, v) in values_of(chunk, first, used).enumerate() {
                put(start + first - from + i, v);
            }
            chunk = object::list_get(chunk, 0);
            used = room_of(chunk);
        }
    }
}

/// True if a JSON string can hold the unit `u` with no escape.
fn is_plain(u: u16) -> bool {
    u >= 0x20 && u != u16::from(b'"') && u != u16::from(b'\\')
}

impl<'s> Cx<'s> {
    /// The key tree for one JSON.parse: the one of the isolate, with the keys and shapes of the
    /// parses since the last collection, or a new one. Not a GC point.
    ///
    /// ```
    /// # use ep9_vm::{Isolate, IsolateConfig, JsStr, JsonNode, JsonValues, Local};
    /// let mut iso = Isolate::new(IsolateConfig::default()).unwrap();
    /// iso.with_cx(|cx| {
    ///     let (mut objects, mut values) = (cx.json_objects(), JsonValues::default());
    ///     let id = cx.key("id");
    ///     let n = cx.json_add_key(&mut objects, JsonNode::ROOT, JsonNode::ROOT, id).unwrap();
    ///     // The text after `{"`.
    ///     let t = JsStr::Latin1(b"id\":7}");
    ///     assert_eq!(objects.first_key(JsonNode::ROOT, t, 0), Some((n, 3)));
    ///     values.push(Local::int32(7));
    ///     let o = cx.json_object(&mut objects, n, &mut values)?;
    ///     assert!(values.is_empty());
    ///     assert_eq!(cx.get(o, id)?.as_int32(), Some(7));
    ///     cx.json_objects_keep(objects);
    ///     Ok(())
    /// })
    /// .unwrap();
    /// ```
    pub fn json_objects(&mut self) -> JsonObjects<'s> {
        let rt = self.rt();
        let proto = rt.root(Root::ObjectPrototype);
        let tree = parses(rt).tree.take();
        // A tree of another realm has its shapes; one that is half full, of keys or of first keys,
        // has little place for new texts.
        let tree = tree.filter(|t| {
            t.proto == proto
                && t.nodes.len() <= MAX_NODES / 2
                && t.nodes[0].children <= MAX_FIRST_KEYS / 2
        });
        let tree = tree.unwrap_or_else(|| Box::new(Tree::new(proto)));
        JsonObjects {
            roots: tree.roots,
            tree,
            scope: PhantomData,
        }
    }

    /// Gives the key tree back to the isolate for the next JSON.parse, until the next collection.
    /// Not a GC point.
    #[inline(always)]
    pub fn json_objects_keep(&mut self, objects: JsonObjects<'s>) {
        let mut tree = objects.tree;
        tree.roots = objects.roots;
        // No memory of the size of a text stays after its parse.
        if tree.bytes.capacity().max(tree.units.capacity()) > MAX_BUFFER {
            tree.drop_buffers();
        }
        parses(self.rt()).tree.set(Some(tree));
    }

    /// The node of the key `key` after `from`, a new one if the tree has none. It is the expected
    /// key from now on ([`JsonObjects::find_key`]). `None` for a key that the tree does not take:
    /// an array index, a key that is on the way to `from` already (a duplicate), a key that a
    /// JSON text writes with an escape or that is very long, and at the bounds of the tree (there
    /// also for a key that it has). The caller then adds the members of this object with
    /// CreateDataProperty. GC point.
    pub fn json_add_key(
        &mut self,
        objects: &mut JsonObjects<'s>,
        from: JsonNode,
        place: JsonNode,
        key: Local<'s, JsKey>,
    ) -> Option<JsonNode> {
        let rt = self.rt();
        let atom = key.bits();
        let parent = objects.node(from);
        let most = if from == JsonNode::ROOT {
            MAX_FIRST_KEYS
        } else {
            MAX_CHILDREN
        };
        // First what needs no look at the text: the parser has looked for most keys already, and a
        // full tree gets here for each object that it does not know.
        if objects.tree.nodes.len() == MAX_NODES
            || usize::from(parent.count) == MAX_KEYS
            || parent.children == most
            || !kinds::is_string(atom)
            || string::str_len(atom) > MAX_KEY_LENGTH
            || key::is_index_key(atom)
        {
            return None;
        }
        // An atom is flat.
        let text = units_of(atom);
        if let Some(n) = objects.find_key(from, place, text) {
            return Some(n);
        }
        if !(0..text.len()).all(|i| is_plain(text.at(i))) {
            return None;
        }
        let nodes = &objects.tree.nodes;
        let mut at = from.0;
        while at != 0 {
            if nodes[at as usize].atom == atom {
                return None;
            }
            at = nodes[at as usize].parent;
        }
        let parts = Parts::of(text);
        let free = objects.tree.free_place(from.0, &parts)?;
        let n = objects.tree.nodes.len();
        let count = objects.node(from).count + 1;
        // GC point: `atom` lives in a Rust local.
        objects.root(rt, root_of(n) + 1);
        object::list_set(rt, objects.roots, root_of(n), atom);
        objects.tree.nodes.push(Node {
            mask: if parts.len >= 8 {
                u64::MAX
            } else {
                (1 << (8 * parts.len)) - 1
            },
            parts,
            next: 0,
            first: 0,
            parent: from.0,
            count,
            children: 0,
            atom,
            shape: 0,
        });
        objects.tree.nodes[from.0 as usize].children += 1;
        objects.tree.index[free] = n as u16;
        objects.expect(from, place, n as u32);
        Some(JsonNode(n as u32))
    }

    /// Makes room for at least 32 more values: the older half of the window goes to a cell. GC
    /// point.
    #[cold]
    #[inline(never)]
    pub fn json_spill(&mut self, values: &mut JsonValues<'s>) {
        let rt = self.rt();
        if values.n < CHUNK {
            return;
        }
        // GC point.
        let new = values.used as usize == room_of(values.chunk) && values.next_chunk(rt);
        let used = values.used as usize;
        assert!(used + CHUNK <= room_of(values.chunk));
        let c = object::cell(values.chunk);
        let older = values.near[..CHUNK].iter().enumerate();
        let at = |i: usize| elems::DATA + 8 * (used + 1 + i);
        if new {
            // E2: `c` is the newest cell.
            let put = InitStores::new();
            for (i, &v) in older {
                put.init(c, at(i), v);
            }
        } else {
            // With the barrier.
            values.old |= u32::from(host_fires(rt, c));
            for (i, &v) in older {
                object::wr(&rt.heap, c, at(i), v);
            }
        }
        values.used += CHUNK as u32;
        values.spilled += CHUNK;
        values.near.copy_within(CHUNK..values.n, 0);
        values.n -= CHUNK;
    }

    /// The object that CreateDataProperty of each key up to `n`, in order, makes from
    /// OrdinaryObjectCreate(%Object.prototype%) with the last values, one per key (module docs).
    /// The values leave `values`. GC point.
    #[inline]
    pub fn json_object(
        &mut self,
        objects: &mut JsonObjects<'s>,
        n: JsonNode,
        values: &mut JsonValues<'s>,
    ) -> JsResult<Local<'s, JsObject>> {
        let count = objects.key_count(n);
        let o = if count <= values.n {
            let near = &values.near[values.n - count..values.n];
            self.json_object_of(objects, n, near)?
        } else {
            self.json_wide_object(objects, n, values)?
        };
        values.drop_last(count);
        Ok(o)
    }

    /// [`Cx::json_object`] with values in the older cells.
    #[cold]
    #[inline(never)]
    fn json_wide_object(
        &mut self,
        objects: &mut JsonObjects<'s>,
        n: JsonNode,
        values: &JsonValues<'s>,
    ) -> JsResult<Local<'s, JsObject>> {
        // On the native stack, as the window.
        let mut all = [UNDEFINED; MAX_KEYS];
        let count = objects.key_count(n);
        values.each_last(count, |i, v| all[i] = v);
        self.json_object_of(objects, n, &all[..count])
    }

    #[inline(always)]
    fn json_object_of(
        &mut self,
        objects: &mut JsonObjects<'s>,
        n: JsonNode,
        values: &[u64],
    ) -> JsResult<Local<'s, JsObject>> {
        let rt = self.rt();
        let mut s = objects.node(n).shape;
        if s <= REFUSED {
            // GC point.
            match objects.make_shape(rt, n.0, values) {
                Some(made) => s = made,
                None => return self.json_object_by_steps(objects, n, values),
            }
        }
        // GC point: `s` lives in a Rust local.
        let o = object::alloc_from_shape(rt, kinds::OBJECT, s);
        for (i, &v) in values.iter().enumerate() {
            // The hook of the first store into the field, then the store (`props::field_init`);
            // E2: `o` is the newest cell.
            field_rep::on_init_store(rt, s, i, v);
            init(o, obj::FIXED + 8 * i, v);
        }
        Ok(Self::local(o.to_value().to_bits()))
    }

    /// [`Cx::json_object`] with the spec steps, for keys that have no shape.
    #[cold]
    #[inline(never)]
    fn json_object_by_steps(
        &mut self,
        objects: &mut JsonObjects<'s>,
        n: JsonNode,
        values: &[u64],
    ) -> JsResult<Local<'s, JsObject>> {
        let o = self.new_object();
        let mut path = [0u32; MAX_KEYS];
        let path = &mut path[..values.len()];
        let mut at = n.0;
        for p in path.iter_mut().rev() {
            *p = at;
            at = objects.tree.nodes[at as usize].parent;
        }
        for (&p, &v) in path.iter().zip(values) {
            let key = objects.tree.nodes[p as usize].atom;
            let value: Local<'s> = Local::from_bits(v);
            if !self.json_member(o, Self::local(key), value) {
                property::define(self.cx, o.bits(), key, v)?;
            }
        }
        Ok(o)
    }

    /// CreateArrayFromList (§7.3.18) of the last `count` values, which leave `values`: one elements
    /// cell of `count` elements, of the kind that adding them one by one gives. GC point.
    #[inline]
    pub fn json_array(
        &mut self,
        objects: &mut JsonObjects<'s>,
        values: &mut JsonValues<'s>,
        count: usize,
    ) -> JsResult<Local<'s, JsArray>> {
        let rt = self.rt();
        if count > values.n {
            return self.json_long_array(objects, values, count);
        }
        let near = &values.near[values.n - count..values.n];
        let k = packed_kind(near);
        // GC points: the values stay in the window; `s` and `e` live in Rust locals.
        let s = objects.array_shape(rt, k);
        let e = if count == 0 {
            UNDEFINED
        } else {
            let e = new_packed(rt, k, count);
            for (i, &v) in near.iter().enumerate() {
                put_packed(e, k, i, v);
            }
            e.to_value().to_bits()
        };
        let a = new_array_with(rt, s, count, e);
        values.n -= count;
        Ok(Self::local(a))
    }

    /// [`Cx::json_array`] with values in the older cells.
    #[cold]
    #[inline(never)]
    fn json_long_array(
        &mut self,
        objects: &mut JsonObjects<'s>,
        values: &mut JsonValues<'s>,
        count: usize,
    ) -> JsResult<Local<'s, JsArray>> {
        let rt = self.rt();
        assert!(
            count <= values.len(),
            "an array of more values than there are"
        );
        let a = if count > arr::MAX_LENGTH as usize {
            // Past the longest dense array: the spec steps, from the last element back (each one is
            // a new element of a new array: the order is not visible).
            let a = self.new_array().bits();
            let mut r = Ok(());
            values.each_last(count, |i, v| {
                if r.is_ok() {
                    r = property::define_index(self.cx, a, i as u64, v);
                }
            });
            r?;
            a
        } else {
            let mut k = ek::PACKED_INT32;
            values.each_last(count, |_, v| k = k.max(elements::value_kind(v)));
            // GC points: the values stay in `values`; `s` and `e` live in Rust locals.
            let s = objects.array_shape(rt, k);
            let e = new_packed(rt, k, count);
            values.each_last(count, |i, v| put_packed(e, k, i, v));
            new_array_with(rt, s, count, e.to_value().to_bits())
        };
        values.drop_last(count);
        Ok(Self::local(a))
    }

    /// The string of the text `t` if no new cell is needed: the empty string, a string of one
    /// one-byte unit, or one of the last strings that [`Cx::json_string`] made.
    /// `None` says nothing. Not a GC point.
    #[inline(always)]
    pub fn json_known_string(&self, t: JsStr<'_>) -> Option<Local<'s, JsString>> {
        let JsStr::Latin1(b) = t else {
            return None;
        };
        let rt = self.rt();
        match b {
            [] => return Some(Self::local(rt.atom(Atom::Empty))),
            &[c] => {
                let a = rt.single_char(c);
                return (a != UNDEFINED).then(|| Self::local(a));
            }
            _ => {}
        }
        let kept = &parses(rt).strings;
        if b.len() > MAX_KEPT || kept.rest.get() != 0 {
            return None;
        }
        let cell = if b.len() <= 16 {
            kept.find(b)
        } else {
            kept.find_long(b)
        };
        (cell != 0).then(|| Self::local(cell))
    }

    /// `n` interrupt polls ([`Cx::poll_interrupt`]) in blocks: a step for each budget that ends in them.
    #[inline]
    pub fn poll_interrupts(&mut self, mut n: u32) -> JsResult<()> {
        while self.cx.budget <= i64::from(n) && n > 0 {
            // The last unit of the budget polls, and that sets a new budget.
            let units = self.cx.budget.max(1);
            self.cx.budget -= units - 1;
            self.poll_interrupt()?;
            n -= units as u32;
        }
        self.cx.budget -= i64::from(n);
        Ok(())
    }
}

/// The packed kind that holds each of `values` (`elements::join`).
#[inline(always)]
fn packed_kind(values: &[u64]) -> u8 {
    let mut k = ek::PACKED_INT32;
    for &v in values {
        // The packed kinds are in the order of the lattice.
        k = k.max(elements::value_kind(v));
        if k == ek::PACKED_ELEMENTS {
            break;
        }
    }
    k
}

/// A new elements cell of the packed kind `k` for `n` values, which [`put_packed`] writes before
/// the next GC point. GC point.
#[inline(always)]
fn new_packed(rt: &Runtime, k: u8, n: usize) -> CellPtr {
    if k == ek::PACKED_DOUBLE {
        return elements::new_double_cell(rt, n);
    }
    // The heap fills a new cell with undefined.
    let e = rt.alloc(kinds::ELEMENTS, elems::DATA + 8 * n);
    init(e, elems::CAPACITY, int32_bits(n as i32));
    e
}

/// Writes element `i` of a new cell of [`new_packed`] (E2: the newest cell).
#[inline(always)]
fn put_packed(e: CellPtr, k: u8, i: usize, v: u64) {
    if k == ek::PACKED_DOUBLE {
        object::raw_set(e, delems::DATA + 8 * i, object::double_bits(v));
    } else {
        init(e, elems::DATA + 8 * i, v);
    }
}

/// A new Array of the shape `s` with `n` elements in the cell `e` (undefined for none). GC point:
/// both live in Rust locals.
#[inline(always)]
fn new_array_with(rt: &Runtime, s: u64, n: usize, e: u64) -> u64 {
    let a = object::alloc_from_shape(rt, kinds::ARRAY, s);
    // E2: `a` is the newest cell.
    init(a, arr::LENGTH, int32_bits(n as i32));
    init(a, obj::ELEMENTS, e);
    a.to_value().to_bits()
}

// ---- what an isolate keeps for the next parse --------------------------------------------------

/// The key tree and the strings of the parses since the last collection. It hangs on the JSON
/// table of the shapes, which every collection empties before the sweep (`shape_cache/json.rs`).
#[derive(Default)]
pub(crate) struct Parses {
    tree: Cell<Option<Box<Tree>>>,
    strings: Strings,
}

fn parses(rt: &Runtime) -> &Parses {
    crate::shape_cache::json::parses(rt)
}

impl Parses {
    /// Every collection calls it, before the sweep frees a cell.
    pub(crate) fn flush(&self) {
        self.tree.set(None);
        self.strings.flush();
    }
}

/// The places of [`Strings`].
const PLACES: usize = 256;
/// The longest string that [`Strings`] keeps.
const MAX_KEPT: usize = 256;
/// So many strings make one round: at its end the hits decide.
const ROUND: u32 = 256;
/// With fewer hits in a round the next [`REST`] strings take no look.
const MIN_HITS: u32 = ROUND / 8;
const REST: u32 = 16 * ROUND;
/// The first strings of an isolate take no look, so a program with a few of them pays nothing.
const FIRST_REST: u32 = 32;

/// The last strings that JSON.parse made, by their text: the values of JSON texts repeat (a type, a
/// state, an address), and one cell serves them all. A string has no identity in JS, so nobody
/// can see that two values are one cell. A text whose strings do not repeat soon stops looking.
pub(crate) struct Strings {
    /// Made at the first look.
    places: OnceCell<Box<[Cell<Kept>; PLACES]>>,
    /// The strings until the next look.
    rest: Cell<u32>,
    looks: Cell<u32>,
    hits: Cell<u32>,
    used: Cell<bool>,
}

/// A SEQ_LATIN1 string and the parts of its text ([`head_tail`]); `cell` 0: a free place.
#[derive(Clone, Copy, Default)]
struct Kept {
    cell: u64,
    head: u64,
    tail: u64,
    len: usize,
}

impl Kept {
    /// The place of the text `b` (2 to [`MAX_KEPT`] bytes), free.
    #[inline(always)]
    fn of(b: &[u8]) -> Kept {
        let (head, tail) = head_tail(b);
        Kept {
            cell: 0,
            head,
            tail,
            len: b.len(),
        }
    }

    /// The index of its place.
    #[inline(always)]
    fn place(&self, b: &[u8]) -> usize {
        // Addresses of one length often have equal ends.
        let middle = if b.len() > 16 {
            word(b, (b.len() - 8) / 2)
        } else {
            0
        };
        let h = mix(mix(mix(self.len as u64, self.head), self.tail), middle);
        (h >> (64 - PLACES.trailing_zeros())) as usize
    }

    /// True if this place has a string with the text `b`, whose parts are `k`.
    #[inline(always)]
    fn is(&self, k: &Kept, b: &[u8]) -> bool {
        self.len == k.len
            && self.head == k.head
            && self.tail == k.tail
            && self.cell != 0
            && (k.len <= 16 || string::is_latin1_text(self.cell, b))
    }
}

impl Default for Strings {
    fn default() -> Strings {
        Strings {
            places: OnceCell::new(),
            rest: Cell::new(FIRST_REST),
            looks: Cell::new(0),
            hits: Cell::new(0),
            used: Cell::new(false),
        }
    }
}

impl Strings {
    /// The string of the text `b` (2 units or more), if it has a place; else 0.
    #[inline(always)]
    fn find(&self, b: &[u8]) -> u64 {
        let Some(places) = self.places.get() else {
            return 0;
        };
        let k = Kept::of(b);
        let place = places[k.place(b)].get();
        if !place.is(&k, b) {
            return 0;
        }
        self.looks.set(self.looks.get() + 1);
        self.hits.set(self.hits.get() + 1);
        place.cell
    }

    /// [`Strings::find`] of a text of more than 16 units, which compares all of them. Out of line, so
    /// the parser holds none of the values of this look across the compare (route JSON-SCAN).
    #[inline(never)]
    fn find_long(&self, b: &[u8]) -> u64 {
        self.find(b)
    }

    fn flush(&self) {
        if self.used.replace(false) {
            for p in self.places.get().into_iter().flat_map(|p| p.iter()) {
                p.set(Kept::default());
            }
        }
    }

    /// The end of a round.
    #[cold]
    fn round(&self) {
        if self.hits.get() < MIN_HITS {
            self.rest.set(REST);
        }
        self.looks.set(0);
        self.hits.set(0);
    }
}

/// A new string of `b`. The bytes of a short one go into the cell in place, with no call of a copy.
#[inline(always)]
fn new_string(rt: &Runtime, b: &[u8]) -> u64 {
    use crate::string::{json_quote, strf};
    if b.len() > json_quote::SMALL {
        return string::new_string_latin1(rt, b);
    }
    let c = rt.alloc(kinds::SEQ_LATIN1, strf::DATA + b.len());
    // SAFETY: the new cell has its length, its hash and room for the bytes; `b` is no part of it.
    unsafe {
        c.field::<u32>(strf::LENGTH).write(b.len() as u32);
        c.field::<u32>(strf::HASH).write(0);
        json_quote::copy_small(b.as_ptr(), c.field::<u8>(strf::DATA), b.len());
    }
    c.to_value().to_bits()
}

/// A string of the one-byte text `b`: a new one, or the cell of an equal one ([`Strings`], the
/// empty string, the strings of one unit). GC point: `b` may be a view of a live string.
#[inline]
pub(crate) fn string_of(rt: &Runtime, b: &[u8]) -> u64 {
    let n = b.len();
    match b {
        [] => return rt.atom(Atom::Empty),
        &[c] => return string::single_char(rt, c),
        _ => {}
    }
    let kept = &parses(rt).strings;
    if n > MAX_KEPT {
        return new_string(rt, b);
    }
    let rest = kept.rest.get();
    if rest != 0 {
        kept.rest.set(rest - 1);
        return new_string(rt, b);
    }
    let places = kept.places.get_or_init(new_places);
    let mut k = Kept::of(b);
    let place = &places[k.place(b)];
    if kept.looks.replace(kept.looks.get() + 1) >= ROUND {
        kept.round();
    }
    let old = place.get();
    if old.is(&k, b) {
        kept.hits.set(kept.hits.get() + 1);
        return old.cell;
    }
    // GC point (it empties the places).
    k.cell = new_string(rt, b);
    kept.used.set(true);
    place.set(k);
    k.cell
}

#[cold]
fn new_places() -> Box<[Cell<Kept>; PLACES]> {
    Box::new(
        [const {
            Cell::new(Kept {
                cell: 0,
                head: 0,
                tail: 0,
                len: 0,
            })
        }; PLACES],
    )
}
