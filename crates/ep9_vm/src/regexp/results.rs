//! What a pattern operation made, kept for the next time a program runs it on the same text:
//! the matches of a global replace with a function, the pieces of a split, and the slots cell of
//! `new RegExp(text, flags)`.
//!
//! ```text
//! s.replace(/x/g, f)   kept_matches(re, s) ── hit ──> the spans, the matched texts, the legacy step
//!                        └─ miss: the matcher, then keep_matches: at the second time an entry
//! s.split(sep)         kept_split(s, sep) ─── hit ──> a new Array with the pieces of the entry
//!                        └─ miss: the steps, then keep_split: at the second time an entry
//! new RegExp(p, f)     made_before(p, f) ──── hit ──> a new object with the slots cell of the last
//!                        │                            one that had an equal pattern text
//!                        └─ miss: the steps, then note_made: not if they compiled the program
//! ```
//!
//! | | An entry of `s.replace`, `s.split` |
//! |---|---|
//! | Key | the operation, the cell of the subject (an atom: a constant or a property name), and the cell of the separator (an atom) or the program of the RegExp |
//! | Value | a hidden Array of strings that no script gets; for a RegExp also the spans |
//! | Number | [`ENTRIES`], 2 places per key; [`MIN_KEPT`] to [`MAX_KEPT`] strings per entry, [`MAX_ALL`] in all |
//! | Filled | when the same key comes a second time while its mark in [`Results::seen`] stays, so a loop over many texts fills nothing; its short strings become atoms at the first hit, so work that runs twice pays for no atom |
//! | Emptied | by the first major collection after its first collection; at each collection if the subject or the separator died |
//!
//! Why a wrong entry cannot answer:
//! - A text is an atom, one cell per text, and its units never change. The entry goes when that
//!   cell dies, before the memory can be another string.
//! - A program ([`Compiled`]) is one pattern with one set of flags, and never changes. The entry
//!   holds it, so its address is not reused. `RegExp.prototype.compile` puts another program on
//!   the object, and so does another flag: another key.
//! - The matches of a global replace start at code unit 0, whatever `lastIndex` was, and depend on
//!   the text and the program only. The caller checked that no step can run user code before the
//!   last match is found (`Cx::regexp_fast`), and does the `lastIndex` steps itself.
//!
//! Collections: the first one after an entry was made finds its Array young, and the root source
//! keeps it. After that the entry holds it weakly: a minor collection keeps old cells, and a major
//! one frees it, as V8 empties its cache at each mark-compact. So the cache never makes the heap
//! grow for longer than from one major collection to the next. The slots cell of `new RegExp` is
//! held weakly from the start: it lives while an object has it. The sources are registered at the
//! first use: a program with no such operation pays nothing.

use super::*;
use crate::arguments::InitStores;
use crate::string::strf;

/// The places of the cache (a power of two). A key has 2 of them.
const ENTRIES: usize = 64;

/// The fewest strings of one entry. A small result costs little to make again, and its cells would
/// each hold a part of the heap that is empty else: with every result kept, a program that splits
/// many short constants needed 10% more memory and no fewer instructions.
const MIN_KEPT: usize = 16;

/// The most strings of one entry.
const MAX_KEPT: usize = 1 << 16;

/// The most strings of all entries together (1 MiB of words, and at most 1 MiB of spans).
const MAX_ALL: usize = 1 << 17;

/// The longest string that an entry makes an atom (a longer one is a slice, which becomes a
/// forwarder at its first use as a key).
const MAX_ATOM: usize = string::MIN_SLICE_LENGTH - 1;

/// The most pieces of a split whose strings become atoms (V8's rule: such pieces are often keys).
const MAX_ATOM_PIECES: usize = 100;

/// The places for `new RegExp` (a power of two).
const MADE: usize = 256;

/// The longest pattern that [`made_before`] compares.
const MAX_PATTERN: usize = CACHE_MAX_UNITS;

/// The operation of an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Op {
    /// @@replace with the g flag and a function: `list` has 1 + groups strings per match.
    Replace,
    /// @@split by a RegExp: `spans` has the last match that the steps note, or nothing.
    SplitRegExp,
    /// String.prototype.split by a string.
    Split,
}

/// The key of an entry: the subject (bits), the separator (bits) or the address of the program,
/// and the operation.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key {
    subject: u64,
    by: u64,
    op: Op,
}

impl Key {
    /// A hash for the places. The bits of a cell or an address: it never leaves this file.
    #[inline]
    fn mix(self) -> u64 {
        let h = (self.subject >> 3) ^ (self.by >> 3).rotate_left(29) ^ ((self.op as u64) << 61);
        h.wrapping_mul(0x9E37_79B9_7F4A_7C15)
    }

    /// The first of the 2 places; the other one is `^ 1`.
    #[inline]
    fn place(self) -> usize {
        (self.mix() >> 58) as usize & (ENTRIES - 1)
    }

    /// The mark of the key in [`Results::seen`], never 0: the bits below those of the place. The
    /// low half of the product has only 3 bits of the address of a program.
    #[inline]
    fn mark(self) -> u32 {
        (self.mix() >> 26) as u32 | 1
    }
}

/// The bit of the subject `s` in [`Results::subjects`].
#[inline]
fn subject_bit(s: u64) -> u64 {
    1 << ((s >> 3).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 58)
}

struct Entry {
    key: Key,
    /// The hidden Array of the strings.
    list: u64,
    /// Its length.
    n: usize,
    /// No collection since the entry was made: the root source keeps `list`.
    young: bool,
    /// The first hit makes the short strings atoms ([`make_atoms`]).
    no_atoms: bool,
    /// The spans (Rust memory, no Value).
    spans: MatchBatch,
    /// Holds the program whose address is in the key.
    _program: Option<Rc<Compiled>>,
}

/// `new RegExp(source, flags)` made an object with the slots cell `slots`.
#[derive(Clone, Copy)]
struct Made {
    source: u64,
    /// The flags argument: undefined or an atom.
    flags: u64,
    /// 0: an empty place.
    slots: u64,
}

/// The state (the module doc), in [`Programs`].
#[derive(Default)]
pub(super) struct Results {
    /// The sources are registered.
    on: bool,
    entries: Vec<Option<Entry>>,
    /// The strings of all entries.
    all: usize,
    /// A bit per subject with an entry ([`subject_bit`]; some bits of subjects that lost theirs
    /// too): most subjects have none, and then no key is made.
    subjects: u64,
    /// Where the search for an entry that goes begins, when `all` is over its bound.
    hand: usize,
    /// The marks of the last 2 keys that missed, per place: a second miss makes the entry. (2, so
    /// that two texts in turn do not take each other's mark away. Not a reference: an old mark of a
    /// dead cell only makes an entry one time early.)
    seen: Vec<[u32; 2]>,
    /// %Array.prototype% and the shape of an Array with string elements (0: none yet).
    array: (u64, u64),
    literal: Literal,
    made: Vec<Made>,
}

/// What [`literal_again`] needs of the realm of the last literal (all 0: none yet).
#[derive(Clone, Copy, Default)]
struct Literal {
    /// The REALM cell (`Cx::realm`).
    realm: u64,
    /// Its %RegExp%.
    ctor: u64,
    /// The shape of a new RegExp object with its %RegExp.prototype% ([`object_shape`]).
    shape: u64,
}

impl Results {
    #[inline]
    fn find(&mut self, key: Key) -> Option<&mut Entry> {
        let is = |i: usize| matches!(self.entries.get(i), Some(Some(e)) if e.key == key);
        let i = key.place();
        let i = if is(i) { i } else { i ^ 1 };
        self.entries.get_mut(i)?.as_mut().filter(|e| e.key == key)
    }

    /// Notes a miss of `key`. True if it is the second one: the caller makes the entry.
    fn missed(&mut self, key: Key) -> bool {
        if self.seen.is_empty() {
            self.seen = vec![[0; 2]; ENTRIES];
        }
        let mark = key.mark();
        let marks = &mut self.seen[key.place()];
        if marks.contains(&mark) {
            return true;
        }
        *marks = [mark, marks[0]];
        false
    }

    fn remove(&mut self, i: usize) {
        if let Some(e) = self.entries[i].take() {
            self.all -= e.n;
        }
    }

    fn put(&mut self, e: Entry) {
        if self.entries.is_empty() {
            self.entries.resize_with(ENTRIES, || None);
        }
        let i = e.key.place();
        let i = if self.entries[i].is_some() && self.entries[i ^ 1].is_none() {
            i ^ 1
        } else {
            i
        };
        self.remove(i);
        while self.all + e.n > MAX_ALL {
            self.hand = (self.hand + 1) % ENTRIES;
            self.remove(self.hand);
        }
        self.all += e.n;
        self.subjects |= subject_bit(e.key.subject);
        self.entries[i] = Some(e);
    }

    /// The root source: what no collection has seen yet.
    fn trace(&self, t: &mut ep9_heap::Tracer<'_>) {
        for e in self.entries.iter().flatten().filter(|e| e.young) {
            t.visit_bits(e.list);
        }
    }

    /// The weak source, after marking.
    fn sweep(&mut self, is_live: impl Fn(u64) -> bool) {
        for i in 0..self.entries.len() {
            let Some(e) = &mut self.entries[i] else {
                continue;
            };
            e.young = false;
            let by = e.key.op != Op::Split || is_live(e.key.by);
            if !(by && is_live(e.key.subject) && is_live(e.list)) {
                self.remove(i);
            }
        }
        let left = self.entries.iter().flatten();
        self.subjects = left.fold(0, |bits, e| bits | subject_bit(e.key.subject));
        for m in self.made.iter_mut().filter(|m| m.slots != 0) {
            if !(is_live(m.source) && is_live(m.flags) && is_live(m.slots)) {
                m.slots = 0;
            }
        }
        if self.array.1 != 0 && !(is_live(self.array.0) && is_live(self.array.1)) {
            self.array = (0, 0);
        }
        let Literal { realm, ctor, shape } = self.literal;
        if realm != 0 && !(is_live(realm) && is_live(ctor) && is_live(shape)) {
            self.literal = Literal::default();
        }
    }
}

/// Registers the two sources, once per isolate. Not a GC point.
#[cold]
#[inline(never)]
fn register(rt: &Runtime) {
    let table = &rt.regexp_programs.inner;
    if core::mem::replace(&mut table.borrow_mut().results.on, true) {
        return;
    }
    const BORROWED: &str = "the kept results are borrowed across a GC point";
    let t = Rc::clone(table);
    rt.heap
        .add_root_source(move |v| t.try_borrow().expect(BORROWED).results.trace(v));
    let t = Rc::clone(table);
    rt.heap.add_weak_source(move |w| {
        let mut t = t.try_borrow_mut().expect(BORROWED);
        t.results.sweep(|b| w.is_live(val(b)));
    });
}

// ---- the hidden Arrays ----------------------------------------------------------------------------

/// The shape of a new Array with string elements in the current realm. `None` if it is no fast
/// shape. GC point.
pub(super) fn array_shape(rt: &Runtime) -> Option<u64> {
    let proto = rt.root(crate::runtime::Root::ArrayPrototype);
    let (p, s) = rt.regexp_programs.inner.borrow().results.array;
    if s != 0 && p == proto {
        return Some(s);
    }
    let root = shape::initial_shape(rt, proto, kinds::ARRAY, 0);
    let s = shape::with_elements_kind(rt, root, crate::elements::kind::PACKED_ELEMENTS)?;
    if shape::is_dictionary(s) || shape::count(s) != 0 || shape::proto(s) != proto {
        return None;
    }
    register(rt);
    rt.regexp_programs.inner.borrow_mut().results.array = (proto, s);
    Some(s)
}

/// A new ELEMENTS cell of the `n` Values that `value` gives. GC point before the first `value`,
/// none in it.
#[inline]
fn new_elements(rt: &Runtime, n: usize, value: impl Fn(usize) -> u64) -> u64 {
    let c = rt.alloc(kinds::ELEMENTS, object::elems::DATA + 8 * n);
    let put = InitStores::new();
    put.init(c, object::elems::CAPACITY, int32_bits(n as i32));
    for i in 0..n {
        put.init(c, object::elems::DATA + 8 * i, value(i));
    }
    c.to_value().to_bits()
}

/// A new Array with the ELEMENTS cell `e` of `n` strings and the shape `s` ([`array_shape`]). GC
/// point: `e` and `s` live in this frame.
#[inline]
pub(super) fn new_array(rt: &Runtime, s: u64, e: u64, n: usize) -> u64 {
    let a = object::alloc_from_shape(rt, kinds::ARRAY, s);
    let put = InitStores::new();
    put.init(a, object::arr::LENGTH, int32_bits(n as i32));
    put.init(a, object::obj::ELEMENTS, e);
    a.to_value().to_bits()
}

/// The ELEMENTS cell of the Array `a` that a function of this file made.
#[inline]
fn elements_of(a: u64) -> u64 {
    object::rd(object::cell(a), object::obj::ELEMENTS)
}

/// String `i` (or undefined) of the hidden Array `list`. Not a GC point.
#[inline]
pub(crate) fn text(list: u64, i: usize) -> u64 {
    object::list_get(elements_of(list), i)
}

/// A new Array of the substrings of `s` with the `spans` (as `Cx::push_substrings` adds them to a
/// new Array), in one allocation of the right size: no transition to another elements kind and no
/// growth. `None`, with nothing done: with the human fast paths off, or no such shape. GC point:
/// `s` lives in this frame.
pub(crate) fn substrings(rt: &Runtime, s: u64, spans: &[(u32, u32)]) -> Option<u64> {
    if !crate::call::human_fast_paths(rt) {
        return None;
    }
    let shape = array_shape(rt)?;
    let list = object::new_list(rt, spans.len(), UNDEFINED);
    for (i, &(from, to)) in spans.iter().enumerate() {
        if from != crate::abi::NO_SPAN {
            let v = string::substring(rt, s, from as usize, to as usize);
            object::wr(&rt.heap, object::cell(list), object::elems::DATA + 8 * i, v);
        }
    }
    crate::call::fast_hit!(34);
    Some(new_array(rt, shape, list, spans.len()))
}

/// From this count of units on [`single_units`] asks [`ascii_units`] first.
const MANY_UNITS: usize = 64;

/// A new Array of the first `n` code units of `s`, each a string. The strings of Latin-1 units are in the
/// table of the isolate, so for a Latin-1 string this is one load and one store per unit. `None`, with nothing
/// done, as [`substrings`] says. GC point: `s` lives in this frame.
pub(crate) fn single_units(rt: &Runtime, s: u64, n: usize) -> Option<u64> {
    if n > string::str_len(s) || !crate::call::human_fast_paths(rt) {
        return None;
    }
    let s = string::flatten_rt(rt, s);
    if n >= MANY_UNITS
        && let Some(a) = ascii_units(rt, s, n)
    {
        return Some(a);
    }
    // The first use of a unit makes its string (GC point); after this loop each one is there.
    let made = string::with_text(s, |t| match t {
        JsStr::Latin1(t) => Some(t[..n].iter().all(|&c| rt.single_char(c) != UNDEFINED)),
        JsStr::Utf16(_) => None,
    });
    let Some(made) = made else {
        return two_byte_units(rt, s, n);
    };
    for i in 0..if made { 0 } else { n } {
        let c = string::unit_at(s, i) as u8;
        if rt.single_char(c) == UNDEFINED {
            string::single_char(rt, c);
        }
    }
    let shape = array_shape(rt)?;
    let list = string::with_text(s, |t| match t {
        JsStr::Latin1(t) => new_elements(rt, n, |i| rt.single_char(t[i])),
        JsStr::Utf16(_) => unreachable!("a Latin-1 string"),
    });
    crate::call::fast_hit!(34);
    let a = new_array(rt, shape, list, n);
    core::hint::black_box(&s);
    Some(a)
}

/// [`single_units`] of a flat string `s` with only ASCII in its first `n` units, else `None`: the string of each
/// ASCII character is made at the first use, so there is no look at each unit. GC point: `s` lives in this frame.
#[inline(never)]
fn ascii_units(rt: &Runtime, s: u64, n: usize) -> Option<u64> {
    if !string::with_text(s, |t| matches!(t, JsStr::Latin1(t) if t[..n].is_ascii())) {
        return None;
    }
    crate::abi::ready::of(rt).make_ascii_chars(rt);
    let shape = array_shape(rt)?;
    let list = string::with_text(s, |t| match t {
        JsStr::Latin1(t) => {
            let t = &t[..n];
            new_elements(rt, t.len(), |i| rt.single_char(t[i]))
        }
        JsStr::Utf16(_) => unreachable!("a Latin-1 string"),
    });
    crate::call::fast_hit!(34);
    let a = new_array(rt, shape, list, n);
    core::hint::black_box(&s);
    Some(a)
}

/// [`single_units`] of the flat two-byte string `s`: a unit above U+00FF gets a new string. GC point: `s`, the
/// list and the shape live in this frame.
fn two_byte_units(rt: &Runtime, s: u64, n: usize) -> Option<u64> {
    let shape = array_shape(rt)?;
    let list = object::new_list(rt, n, UNDEFINED);
    for i in 0..n {
        let u = string::unit_at(s, i);
        let v = match u8::try_from(u) {
            Ok(c) => string::single_char(rt, c),
            Err(_) => string::new_seq_utf16(rt, &[u]),
        };
        let at = object::elems::DATA + 8 * i;
        object::wr(&rt.heap, object::cell(list), at, v);
    }
    crate::call::fast_hit!(34);
    Some(new_array(rt, shape, list, n))
}

/// Makes the short ones of the `n` strings of the hidden Array `list` atoms: such a string is often a
/// key next, and then the key needs no hash. At the first hit of the entry, not when it is made: a
/// program that does its work twice would pay for each atom and use none. Not a GC point.
#[cold]
#[inline(never)]
fn make_atoms(rt: &Runtime, list: u64, n: usize) {
    let e = elements_of(list);
    for i in 0..n {
        let v = object::list_get(e, i);
        if v != UNDEFINED && string::is_seq(v) && string::str_len(v) <= MAX_ATOM {
            object::list_set(rt, e, i, atoms::intern(rt, v));
        }
    }
}

/// Whether an entry can have the subject `s` (any Value). Most have none, and then this is all
/// that a look costs. Not a GC point.
#[inline]
fn may_have(rt: &Runtime, s: u64) -> bool {
    may_have_in(&rt.regexp_programs.inner.borrow().results, s)
}

/// [`may_have`] of a table that the caller borrowed.
#[inline(always)]
pub(super) fn may_have_in(r: &Results, s: u64) -> bool {
    r.subjects & subject_bit(s) != 0
}

// ---- replace --------------------------------------------------------------------------------------

/// The program of the RegExp object `re`, if it has one. Not a GC point.
#[inline]
fn program_of(t: &Programs, re: u64) -> Option<&Rc<Compiled>> {
    let m = object::slot_get(re, slot::MATCHER);
    if m == UNDEFINED {
        return None;
    }
    t.entries[int32_of(m) as usize].compiled.as_ref()
}

/// Whether the results for the subject `s` can be kept: an atom, not so short that it can hardly
/// have [`MIN_KEPT`] pieces, and the human fast paths are on. Not a GC point.
#[inline]
fn keeps(rt: &Runtime, s: u64) -> bool {
    string::is_atom(s) && string::str_len(s) >= MIN_KEPT && crate::call::human_fast_paths(rt)
}

/// The key of the operation `op` of the RegExp object `re` on the string `s`, if results of it are
/// kept ([`keeps`]) and the program of the RegExp is made. Not a GC point.
#[inline]
fn regexp_key(rt: &Runtime, re: u64, s: u64, op: Op) -> Option<Key> {
    if !keeps(rt, s) {
        return None;
    }
    let t = rt.regexp_programs.inner.borrow();
    let by = Rc::as_ptr(program_of(&t, re)?).addr() as u64;
    Some(Key { subject: s, by, op })
}

/// All matches of the global RegExp object `re` in `s` from code unit 0 on, if an entry has them:
/// the spans go to `out`, and the legacy step of the last match is done, as [`exec_batch`] does it.
/// The answer is the hidden Array of the matched texts ([`text`]): 1 + groups per match, undefined
/// for a group that took no part. Not a GC point.
pub(crate) fn kept_matches(rt: &Runtime, re: u64, s: u64, out: &mut MatchBatch) -> Option<u64> {
    if !may_have(rt, s) {
        return None;
    }
    let key = regexp_key(rt, re, s, Op::Replace)?;
    let (list, n, first) = {
        let mut t = rt.regexp_programs.inner.borrow_mut();
        let e = t.results.find(key)?;
        out.clear();
        out.append(&e.spans);
        (e.list, e.n, core::mem::take(&mut e.no_atoms))
    };
    if first {
        make_atoms(rt, list, n);
    }
    note_words(rt, re, s, out.last_words());
    Some(list)
}

/// Keeps the matches `m`, which are all matches of the global `re` in `s` (one or more, no names),
/// if this is the second time they are asked for: the hidden Array, as [`kept_matches`]. GC point:
/// `s` lives in this frame.
#[inline]
pub(crate) fn keep_matches(rt: &Runtime, re: u64, s: u64, m: &MatchBatch) -> Option<u64> {
    if !(MIN_KEPT..=MAX_KEPT).contains(&m.strings()) || m.named() {
        return None;
    }
    keep_all_matches(rt, re, s, m)
}

/// [`keep_matches`] of a number of strings that an entry can have.
#[inline(never)]
fn keep_all_matches(rt: &Runtime, re: u64, s: u64, m: &MatchBatch) -> Option<u64> {
    let (per, n) = (1 + m.group_count(), m.strings());
    let key = regexp_key(rt, re, s, Op::Replace)?;
    if !rt.regexp_programs.inner.borrow_mut().results.missed(key) {
        return None;
    }
    // Held here: a GC point can free the entry of a RegExp that nothing holds.
    let program = Rc::clone(program_of(&rt.regexp_programs.inner.borrow(), re)?);
    // GC points: the shape, the list and `s` live in this frame.
    let shape = array_shape(rt)?;
    let list = object::new_list(rt, n, UNDEFINED);
    for i in 0..n {
        if let Some((from, to)) = m.get(i / per, i % per) {
            let v = string::substring(rt, s, from, to);
            object::list_set(rt, list, i, v);
        }
    }
    let list = new_array(rt, shape, list, n);
    register(rt);
    let mut t = rt.regexp_programs.inner.borrow_mut();
    t.results.put(Entry {
        key,
        list,
        n,
        young: true,
        no_atoms: true,
        spans: m.clone(),
        _program: Some(program),
    });
    core::hint::black_box(&s);
    Some(list)
}

// ---- split ----------------------------------------------------------------------------------------

/// The key of `s.split(sep)` for two strings, if results of it are kept. Not a GC point.
#[inline]
fn split_key(rt: &Runtime, s: u64, sep: u64) -> Option<Key> {
    (string::is_atom(sep) && keeps(rt, s)).then_some(Key {
        subject: s,
        by: sep,
        op: Op::Split,
    })
}

/// A new Array with the strings of the entry of `key`; with `re`, the legacy step of the last
/// match that the steps of @@split note runs too. GC point.
#[inline]
fn pieces(rt: &Runtime, key: Key, re: Option<u64>) -> Option<u64> {
    let (list, n, first) = {
        let mut t = rt.regexp_programs.inner.borrow_mut();
        let e = t.results.find(key)?;
        if let Some(re) = re
            && !e.spans.is_empty()
        {
            note_words(rt, re, key.subject, e.spans.last_words());
        }
        (e.list, e.n, core::mem::take(&mut e.no_atoms))
    };
    if first {
        make_atoms(rt, list, n);
    }
    // GC points: `list` and the shape live in this frame.
    let shape = array_shape(rt)?;
    let from = elements_of(list);
    let e = crate::abi::dense::elements_copy(rt, from, n);
    let a = new_array(rt, shape, e, n);
    core::hint::black_box(&list);
    Some(a)
}

/// Keeps the pieces in the Array `a`, the result of the operation of `key` that no script has
/// seen, if this is the second time. GC point: `a` and `key` live in this frame.
fn keep_pieces(rt: &Runtime, key: Key, a: u64, spans: MatchBatch, program: Option<Rc<Compiled>>) {
    let n = object::array_len(a) as usize;
    if !(MIN_KEPT..=MAX_KEPT).contains(&n)
        || crate::elements::kind_of(a) != crate::elements::kind::PACKED_ELEMENTS
        || !rt.regexp_programs.inner.borrow_mut().results.missed(key)
    {
        return;
    }
    let Some(shape) = array_shape(rt) else { return };
    let from = elements_of(a);
    let list = new_elements(rt, n, |i| object::list_get(from, i));
    let list = new_array(rt, shape, list, n);
    register(rt);
    let mut t = rt.regexp_programs.inner.borrow_mut();
    t.results.put(Entry {
        key,
        list,
        n,
        young: true,
        no_atoms: n <= MAX_ATOM_PIECES,
        spans,
        _program: program,
    });
    core::hint::black_box((&key.subject, &key.by, &a));
}

/// `s.split(sep)` (§22.1.3.23) of two Values with no limit, if an entry has its pieces: only for
/// two strings, so no step can run JS. GC point.
#[inline]
pub(crate) fn kept_split(rt: &Runtime, s: u64, sep: u64) -> Option<u64> {
    if !may_have(rt, s) {
        return None;
    }
    pieces(rt, split_key(rt, s, sep)?, None)
}

/// Keeps the Array `a`, the result of `s.split(sep)` with no limit, for [`kept_split`]. GC point.
pub(crate) fn keep_split(rt: &Runtime, s: u64, sep: u64, a: u64) {
    if let Some(key) = split_key(rt, s, sep) {
        keep_pieces(rt, key, a, MatchBatch::new(), None);
    }
}

/// The result of @@split (§22.2.6.14) of the RegExp object `re` on `s` with no limit, if an entry
/// has it, with the legacy step of its last match. The caller checked the receiver
/// (`Cx::regexp_fast` with [`RegExpUse::Split`]). GC point.
#[inline]
pub(crate) fn kept_regexp_split(rt: &Runtime, re: u64, s: u64) -> Option<u64> {
    if !may_have(rt, s) {
        return None;
    }
    pieces(rt, regexp_key(rt, re, s, Op::SplitRegExp)?, Some(re))
}

/// Keeps the Array `a`, the result of @@split of `re` on `s` with no limit, for
/// [`kept_regexp_split`]. `noted`: the steps noted a match, so the static values of the realm of
/// `re` have the last one. GC point.
pub(crate) fn keep_regexp_split(rt: &Runtime, re: u64, s: u64, a: u64, noted: bool) {
    if (object::array_len(a) as usize) < MIN_KEPT {
        return;
    }
    let Some(key) = regexp_key(rt, re, s, Op::SplitRegExp) else {
        return;
    };
    let mut last = MatchBatch::new();
    if noted {
        let Some(ctor) = same_realm_ctor(rt, re) else {
            return;
        };
        let mut legacy = rt.regexp_programs.legacy.borrow_mut();
        let caps = &legacy.realm(ctor).caps;
        if caps.is_empty() {
            return;
        }
        last.push(caps, false);
    }
    let program = program_of(&rt.regexp_programs.inner.borrow(), re).map(Rc::clone);
    keep_pieces(rt, key, a, last, program);
}

// ---- RegExp objects -------------------------------------------------------------------------------

/// [`alloc_regexp`] with every store an initializing one: a new object of the shape `s`
/// ([`object_shape`]) with the slots cell `slots` and `lastIndex` +0. GC point: `s` and `slots`
/// live in this frame.
#[inline(always)]
pub(super) fn alloc_plain(rt: &Runtime, s: u64, slots: u64) -> u64 {
    let o = object::alloc_from_shape(rt, kinds::SLOT_OBJECT, s);
    let put = InitStores::new();
    let class = int32_bits(i32::from(ObjectClass::RegExp.id()));
    put.init(o, object::slot_obj::CLASS, class);
    put.init(o, object::slot_obj::SLOTS, slots);
    // `lastIndex` is field 0, in the object itself. Its representation takes an int32: the add of
    // the field had this value, and a representation only widens.
    debug_assert!(crate::field_rep::fits(
        shape::details_at(s, 0).rep(),
        int32_bits(0)
    ));
    put.init(
        o,
        object::obj::FIXED + 8 * object::slot_obj::FIXED,
        int32_bits(0),
    );
    o.to_value().to_bits()
}

/// Fills [`Literal`] for the current realm, whose cell is `realm`, if the last RegExp object that was
/// made has its %RegExp.prototype%. Not a GC point.
#[cold]
#[inline(never)]
pub(crate) fn note_literal(rt: &Runtime, realm: u64) {
    let proto = builtins::intrinsic(rt, IntrinsicId::RegExpPrototype);
    let ctor = builtins::intrinsic(rt, IntrinsicId::RegExp);
    let (p, shape) = rt.regexp_programs.glue().object;
    if kinds::is_object(proto) && kinds::is_object(ctor) && p == proto && shape != 0 {
        register(rt);
        rt.regexp_programs.inner.borrow_mut().results.literal = Literal { realm, ctor, shape };
    }
}

/// The RegExp object of a literal that was evaluated before in this GC epoch: the shape of the last
/// one in this realm and the slots cell of the pair (`source`, `flags`), from [`Literal`] and
/// [`Glue`], and one allocation. `realm` is `Cx::realm`, and `source` the pattern constant (an atom).
/// `None`, with nothing done: the caller runs [`new_regexp`]. GC point.
#[inline(always)]
pub(crate) fn literal_again(rt: &Runtime, realm: u64, source: u64, flags: u16) -> Option<u64> {
    if !crate::call::human_fast_paths(rt) {
        return None;
    }
    let (shape, slots) = {
        let t = rt.regexp_programs.inner.borrow();
        let l = t.results.literal;
        if l.realm != realm {
            return None;
        }
        // SAFETY: a string constant is a live string cell, with its hash field at +12.
        let hash = unsafe { object::cell(source).field::<u32>(strf::HASH).read() };
        // An atom has its hash. (The text of an array index has another form there.)
        if hash & 3 != 1 {
            return None;
        }
        let e = (t.glue.programs).get(fast_slot(u64::from(hash >> 2), flags as u8))?;
        if e.source != source
            || u16::from(e.flags) != flags
            || e.slots == 0
            || slots_get(e.slots, slot::REALM) != l.ctor
        {
            return None;
        }
        (l.shape, e.slots)
    };
    crate::call::fast_hit!(15);
    Some(match cells::regexp(rt, shape, slots) {
        Some(o) => o,
        None => alloc_plain(rt, shape, slots),
    })
}

/// FNV-1a over the code units of `p` (`len <= 64`), walking leaves of any `CONS` rope
/// iteratively without flattening so a rope of arbitrary shape or depth and its flattened string
/// always hash identically. Not a GC point.
fn hash_short_units(mut p: u64, h: &mut u32) {
    // Every pushed right child has `len >= 1` and is disjoint from `p` (also `len >= 1`), so for
    // `str_len(root) <= 64` at most 63 subtrees are ever pending on `stack`.
    let mut stack = [0u64; 64];
    let mut sp = 0usize;
    loop {
        while kinds::cell_kind(p) == kinds::CONS.get() {
            let c = object::cell(p);
            let (first, second) = (object::rd(c, strf::FIRST), object::rd(c, strf::SECOND));
            if string::str_len(first) == 0 {
                p = second;
                continue;
            }
            if string::str_len(second) == 0 {
                p = first;
                continue;
            }
            debug_assert!(sp < stack.len());
            stack[sp] = second;
            sp += 1;
            p = first;
        }
        string::with_text(p, |t| match t {
            JsStr::Latin1(bytes) => {
                for &b in bytes {
                    *h = (*h ^ u32::from(b)).wrapping_mul(16_777_619);
                }
            }
            JsStr::Utf16(units) => {
                for &u in units {
                    *h = (*h ^ u32::from(u)).wrapping_mul(16_777_619);
                }
            }
        });
        if sp == 0 {
            return;
        }
        sp -= 1;
        p = stack[sp];
    }
}

/// The place of the pattern string `p` (not empty) with the flags `f` (undefined or an atom) in
/// [`Results::made`]: for an atom from its hash, for a short string (`len <= 64`, flat or rope)
/// from FNV-1a over all its code units, else from its length and 8 sampled code units. (Never reads
/// `strf::HASH` of a non-atom: the steps that follow a miss compute it lazily, so the place would
/// differ.) Two-way associative: the buddy slot is `place ^ 1`.
#[inline]
pub(crate) fn made_place(p: u64, f: u64) -> usize {
    // SAFETY: an atom is a live string cell, with its hash field at +12.
    let hash = |atom: u64| unsafe { object::cell(atom).field::<u32>(strf::HASH).read() };
    let flags = if f == UNDEFINED { 0u32 } else { hash(f) >> 2 };
    let text: u32 = if string::is_atom(p) {
        hash(p) >> 2
    } else {
        let n = string::str_len(p);
        // Fast path for flat Latin-1 and flattened `CONS(SEQ_LATIN1, "")`.
        let mut flat = p;
        if kinds::cell_kind(flat) == kinds::CONS.get() {
            let c = object::cell(flat);
            if string::str_len(object::rd(c, strf::SECOND)) == 0 {
                flat = object::rd(c, strf::FIRST);
            }
        } else if kinds::cell_kind(flat) == kinds::THIN.get() {
            flat = object::rd(object::cell(flat), strf::ACTUAL);
        }
        if n <= 64 {
            let mut h = 2_166_136_261u32;
            if kinds::cell_kind(flat) == kinds::SEQ_LATIN1.get() {
                // SAFETY: `flat` is a live `SEQ_LATIN1` cell of `n` bytes from `+strf::DATA`.
                let bytes = unsafe {
                    core::slice::from_raw_parts(object::cell(flat).field::<u8>(strf::DATA), n)
                };
                for &b in bytes {
                    h = (h ^ u32::from(b)).wrapping_mul(16_777_619);
                }
                h
            } else {
                hash_short_units(flat, &mut h);
                h
            }
        } else {
            sample_long_units(flat, n)
        }
    };
    let mixed = text ^ flags.wrapping_mul(0x9E37_79B9);
    ((mixed ^ (mixed >> 16)) as usize) & (MADE - 1)
}

/// Samples 8 positions of a long string (`n > 64`, flat or `CONS` rope) in one left-to-right
/// traversal without flattening so flat strings and ropes of arbitrary depth always hash
/// identically without repeating root-to-leaf walks. Not a GC point.
fn sample_long_units(p: u64, n: usize) -> u32 {
    let positions = [
        0,
        n >> 3,
        n >> 2,
        (n * 3) >> 3,
        n >> 1,
        (n * 5) >> 3,
        (n * 3) >> 2,
        n - 1,
    ];
    let mut h = (n as u32).wrapping_mul(0x9E37_79B9);
    if kinds::cell_kind(p) != kinds::CONS.get() {
        string::with_text(p, |view| {
            for pos in positions {
                h = (h ^ u32::from(view.at(pos))).wrapping_mul(16_777_619);
            }
        });
        return h;
    }
    // Each pushed right subtree owns a non-empty suffix of the remaining <= 8 sample positions,
    // so at most 7 subtrees are ever pending on `stack`, regardless of rope depth.
    let mut stack = [(0u64, 0usize, 0u8, 0u8); 8];
    let mut sp = 0usize;
    let (mut cur, mut start, mut first_k, mut end_k) = (p, 0usize, 0u8, positions.len() as u8);
    loop {
        while kinds::cell_kind(cur) == kinds::CONS.get() {
            let c = object::cell(cur);
            let (first, second) = (object::rd(c, strf::FIRST), object::rd(c, strf::SECOND));
            let mid = start + string::str_len(first);
            let mut split = first_k;
            while split < end_k && positions[split as usize] < mid {
                split += 1;
            }
            if split == first_k {
                cur = second;
                start = mid;
            } else if split == end_k {
                cur = first;
            } else {
                debug_assert!(sp < stack.len());
                stack[sp] = (second, mid, split, end_k);
                sp += 1;
                cur = first;
                end_k = split;
            }
        }
        string::with_text(cur, |t| {
            for &pos in &positions[first_k as usize..end_k as usize] {
                h = (h ^ u32::from(t.at(pos - start))).wrapping_mul(16_777_619);
            }
        });
        if sp == 0 {
            return h;
        }
        sp -= 1;
        (cur, start, first_k, end_k) = stack[sp];
    }
}

/// Whether the string `p` (any kind) has the text of the flat string `q`: leaf by leaf, so a rope
/// is not flattened. A rope of `s += part` is deep on its left side: a loop goes down there, and
/// only a right part that is a rope takes a level of the recursion. Not a GC point.
fn same_text(p: u64, q: u64) -> bool {
    /// Whether `p` is `q[at..at + length of p]`; `depth` bounds the recursion.
    fn part(mut p: u64, q: JsStr<'_>, at: usize, depth: u32) -> bool {
        while kinds::cell_kind(p) == kinds::CONS.get() {
            let Some(depth) = depth.checked_sub(1) else {
                return false;
            };
            let c = object::cell(p);
            let (first, second) = (object::rd(c, strf::FIRST), object::rd(c, strf::SECOND));
            if !part(second, q, at + string::str_len(first), depth) {
                return false;
            }
            p = first;
        }
        string::with_text(p, |t| match (t, q) {
            (JsStr::Latin1(t), JsStr::Latin1(q)) => t == &q[at..at + t.len()],
            (JsStr::Utf16(t), JsStr::Utf16(q)) => t == &q[at..at + t.len()],
            _ => (0..t.len()).all(|i| t.at(i) == q.at(at + i)),
        })
    }
    if p == q || (string::is_atom(p) && string::is_atom(q)) {
        // (two atoms: one cell per text)
        return p == q;
    }
    string::str_len(p) == string::str_len(q) && string::with_text(q, |q| part(p, q, 0, 16))
}

/// Whether [`made_before`] and [`note_made`] take the pattern `p` and the flags `f` (Values).
#[inline]
fn made_key(rt: &Runtime, p: u64, f: u64) -> bool {
    kinds::is_string(p)
        && (f == UNDEFINED || string::is_atom(f))
        && (1..=MAX_PATTERN).contains(&string::str_len(p))
        && crate::call::human_fast_paths(rt)
}

/// The steps of the RegExp constructor (§22.2.4.1) for the NewTarget `ctor` and the Values `p` and
/// `f`, when an object with the same pattern text and the same flags was made in this realm: a new
/// object with the slots cell of that one, as two evaluations of a literal share it. So the text is
/// compared once, and not hashed, copied or looked up. Only for %RegExp% itself (its `prototype`
/// cannot change), a string `p` and flags that are undefined or an atom: no step runs JS and none
/// can throw. `None`, with nothing done: the caller runs the steps. GC point.
#[inline]
pub(crate) fn made_before(rt: &Runtime, ctor: u64, p: u64, f: u64) -> Option<u64> {
    // (first what is cheap: a subclass pays for the compare of the constructor, and a program that
    // makes no pattern a second time has no places)
    if ctor != builtins::intrinsic(rt, IntrinsicId::RegExp) || !kinds::is_object(ctor) {
        return None;
    }
    let proto = builtins::intrinsic(rt, IntrinsicId::RegExpPrototype);
    let (m0, m1, cached_shape) = {
        let t = rt.regexp_programs.inner.borrow();
        let made = &t.results.made;
        if made.is_empty() || !made_key(rt, p, f) {
            return None;
        }
        let i0 = made_place(p, f);
        let (op, os) = t.glue.object;
        let shape = (op == proto && os != 0).then_some(os);
        (made[i0], made[i0 ^ 1], shape)
    };
    let matches = |m: Made| {
        m.slots != 0
            && m.flags == f
            && slots_get(m.slots, slot::REALM) == ctor
            && same_text(p, m.source)
    };
    let slots = if matches(m0) {
        m0.slots
    } else if matches(m1) {
        m1.slots
    } else {
        return None;
    };
    // GC point on miss: `slots` lives in this frame.
    let shape = match cached_shape {
        Some(s) => s,
        None => object_shape(rt, proto)?,
    };
    crate::call::fast_hit!(15);
    Some(match cells::regexp(rt, shape, slots) {
        Some(o) => o,
        None => alloc_plain(rt, shape, slots),
    })
}

/// Notes the RegExp object `re`, which [`create`] just made for the strings of the Values `p` and
/// `f`, for [`made_before`], if a cache had the program: a pattern that was compiled just now is a new
/// one, and most new ones never come again. GC point: `f` and `re` live in this frame.
#[inline]
pub(crate) fn note_made(rt: &Runtime, p: u64, f: u64, re: u64) {
    if !rt.regexp_programs.cache.borrow().new && made_key(rt, p, f) {
        put_made(rt, p, f, re);
    }
}

/// [`note_made`] for a pattern that was seen before.
#[inline(never)]
fn put_made(rt: &Runtime, p: u64, f: u64, re: u64) {
    // Flat: the leaves of a rope would live as long as the entry. (GC point: `re` holds it.)
    let source = string::flatten_rt(rt, object::slot_get(re, slot::SOURCE));
    register(rt);
    let mut t = rt.regexp_programs.inner.borrow_mut();
    let made = &mut t.results.made;
    const NONE: Made = Made {
        source: UNDEFINED,
        flags: UNDEFINED,
        slots: 0,
    };
    if made.is_empty() {
        *made = vec![NONE; MADE];
    }
    let i0 = made_place(p, f);
    let i1 = i0 ^ 1;
    let entry = Made {
        source,
        flags: f,
        slots: slots_cell(re),
    };
    if made[i0].slots == 0 || (made[i0].flags == f && same_text(p, made[i0].source)) {
        made[i0] = entry;
    } else if made[i1].slots == 0 || (made[i1].flags == f && same_text(p, made[i1].source)) {
        made[i1] = entry;
    } else {
        made[i1] = made[i0];
        made[i0] = entry;
    }
    core::hint::black_box((&f, &re));
}

/// The state, for the tests.
#[cfg(test)]
impl ProgramTable {
    /// (entries of `replace` and `split`, strings in them, places of `new RegExp`). Checks that each
    /// entry whose key has the address of a program holds that program.
    pub(crate) fn kept(&self) -> (usize, usize, usize) {
        let r = &self.inner.borrow().results;
        for e in r.entries.iter().flatten().filter(|e| e.key.op != Op::Split) {
            let program = e._program.as_ref().expect("the program of the key");
            assert_eq!(Rc::as_ptr(program).addr() as u64, e.key.by);
        }
        let made = r.made.iter().filter(|m| m.slots != 0).count();
        (r.entries.iter().flatten().count(), r.all, made)
    }
}

#[cfg(test)]
mod tests {
    use super::{Key, Op, Results};

    #[test]
    fn programs_on_one_subject_have_marks_of_their_own() {
        for step in [16, 208, 1024] {
            let marks: std::collections::BTreeSet<u32> = (0..4096)
                .map(|i| Key {
                    subject: 0x12_3456_7890,
                    by: 0x7f12_3456_0000 + i * step,
                    op: Op::Replace,
                })
                .map(Key::mark)
                .collect();
            assert!(marks.len() > 4000, "step {step}: {}", marks.len());
        }
    }

    #[test]
    fn two_keys_of_one_place_do_not_take_each_others_mark_away() {
        let key = |i: u64| Key {
            subject: 8 * i,
            by: 8,
            op: Op::Split,
        };
        let same = (0..).map(key).filter(|k| k.place() == key(0).place());
        let k: Vec<Key> = same.take(3).collect();
        let mut r = Results::default();
        assert_eq!(
            [0, 1, 0, 1].map(|i| r.missed(k[i])),
            [false, false, true, true]
        );
        // A third one takes the older mark.
        let mut r = Results::default();
        assert_eq!([0, 1, 2, 0].map(|i| r.missed(k[i])), [false; 4]);
    }
}
