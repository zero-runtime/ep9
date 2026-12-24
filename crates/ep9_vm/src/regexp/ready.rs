//! The RegExp operations in one step (FASTDIFF rows `regexp-direct` and `regexp-batch`).
//!
//! Most of them are of an untouched RegExp whose code is made, on a text that is flat. All steps of
//! the builtin then run here, under one borrow of the table:
//!
//! ```text
//! rx.test(s), rx.exec(s)        the call instruction ─> the leaf form (`leaf.rs`): a function here
//! s.match(rx), s.search(rx)       a DECLINE ─> the builtin tells [`learn`], and runs the steps
//! s.replace(rx, text), s.split(rx)  another kind of call ─> the builtin asks the same function first
//! s.replace(text, text), s.split(text)  a search with no RegExp: the forms know these too
//!
//!   [`open`]: the receiver is what the [`Plain`] entry describes, and `exec` (and the symbol method)
//!   is the builtin; the program and its facts
//!     ─> one match, or with g and for a split all matches ([`Open::all`])
//!     ─> lastIndex back ─> the result ─> the static values of %RegExp%
//! ```
//!
//! | A step | What makes it safe |
//! |---|---|
//! | no Get and no Call | the shape of the receiver is [`Plain::object`]: its one own property is a writable `lastIndex`, and its prototype is the %RegExp.prototype% of the realm. `exec` reads nothing else. The others also read `exec` there, and all but `test` a symbol method and the flags: [`learn`] checked them, and [`uses_builtins`] sees that they are the same now |
//! | the slots are not read again | a table entry is of one slots cell, which never changes ([`Facts`]) |
//! | no host frame, no error | no JS runs and nothing throws. A matcher that stops (an interrupt, a full stack) changed nothing that JS can see: `lastIndex` and the static values are written after the last match, and the steps start again |
//!
//! Any other case answers [`DECLINE`] with nothing changed, and the caller runs the steps from the
//! start.

use super::{
    Compiled, Facts, Flags, Input, KEPT_REGS, Method, Names, Plain, Poll, Programs, RESULT_FIELD0,
    has_builtin_species, new_match_array, plain_receiver, results, slot, slots_cell, slots_get,
    with_plain,
};
use crate::abi::{NO_SPAN, RegExpIds, RegExpUse};
use crate::arguments::InitStores;
use crate::atoms::Atom;
use crate::conv::{as_number, to_string};
use crate::frame::{FALSE, NULL, TRUE, UNDEFINED, int32_bits, int32_of};
use crate::interp::Cx;
use crate::kinds;
use crate::leaf::DECLINE;
use crate::object;
use crate::props;
use crate::runtime::{Root, Runtime, val};
use crate::shape;
use crate::string::search::{self, Unit};
use crate::string::{self, JsStr, JsonText, json_quote, strf};
use std::rc::Rc;

/// How an exec of made code ended.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ended {
    Match,
    NoMatch,
    /// Neither: an interrupt, or a full backtrack stack.
    Other,
}

#[cfg(all(feature = "rx1", not(feature = "rx0")))]
use crate::regexp_rx1::Ready;

/// RX0 makes no code at the first exec.
#[cfg(any(not(feature = "rx1"), feature = "rx0"))]
struct Ready<'a>(&'a super::Program, Input<'a>, &'a mut super::Scratch);

#[cfg(any(not(feature = "rx1"), feature = "rx0"))]
impl<'a> Ready<'a> {
    fn new(p: &'a super::Program, i: Input<'a>, s: &'a mut super::Scratch) -> Option<Ready<'a>> {
        Some(Ready(p, i, s))
    }

    fn exec(self, start: usize, regs: &mut Vec<i32>, poll: Poll<'_>) -> Ended {
        self.exec_each(start, regs, poll, |_| None)
    }

    fn exec_each(
        self,
        mut start: usize,
        regs: &mut Vec<i32>,
        poll: Poll<'_>,
        mut each: impl FnMut(&mut Vec<i32>) -> Option<usize>,
    ) -> Ended {
        use ep9_regexp::{Backend, ExecResult};
        loop {
            let poll = &mut || poll.now();
            match super::Engine::exec_regs(self.0, self.1, start, regs, self.2, poll) {
                ExecResult::Match => match each(regs) {
                    Some(next) => start = next,
                    None => return Ended::Match,
                },
                ExecResult::NoMatch => return Ended::NoMatch,
                _ => return Ended::Other,
            }
        }
    }
}

/// Asks the [`Plain`] entry, if it describes the RegExp object `rx`, whether the steps of the use
/// `u` read builtins only ([`plain_receiver`]), and notes the answer for [`run`]: one question per
/// use, until the entry learns something ([`super::Asked`]). So the first exec of a use runs the steps and
/// fills the entry, the second one asks, and the third one is ready. With a no while user code has
/// another function on the prototype, [`run`] stays off for the use, and `fast_receiver` still sees
/// the builtin when it is back. An isolate has one list `ids`, the one of its builtin table: for
/// another one there is no answer. Not a GC point.
pub(super) fn learn(rt: &Runtime, rx: u64, ids: &'static RegExpIds, u: RegExpUse) {
    let bit = 1 << u as u8;
    {
        let g = rt.regexp_programs.glue();
        let Some(p) = &g.plain else { return };
        if p.asked.tried & bit != 0 || shape::shape_of(rx) != p.object {
            return;
        }
    }
    // Such a `lastIndex` needs the steps, and says nothing about the use.
    let last_index = props::field_get(rx, shape::shape_of(rx), 0);
    if !val(last_index).is_int32() || int32_of(last_index) < 0 {
        return;
    }
    if with_plain(rt, rx, |_| Some(())).is_none() {
        return;
    }
    let mut yes = with_plain(rt, rx, |p| plain_receiver(rt, rx, p, ids, u)).is_some();
    let mut g = rt.regexp_programs.glue_mut();
    let Some(p) = &mut g.plain else { return };
    if u == RegExpUse::Split {
        // The constructor asks IsRegExp for a RegExp argument: a data property @@match.
        yes &= p.value(Method::Match).is_some();
    }
    p.asked.tried |= bit;
    if yes && core::ptr::eq(*p.asked.ids.get_or_insert(ids), ids) {
        p.asked.yes |= bit;
        // The one field of the shape is in the object itself, if it has room for one.
        p.asked.index_at = if shape::capacity(p.object) > 0 {
            object::obj::FIXED + 8 * object::slot_obj::FIXED
        } else {
            0
        };
    }
}

/// Whether the steps of the use `u` still read the builtins that [`learn`] saw, for a receiver of
/// the shape [`Plain::object`] in the realm of `p`.
#[inline(always)]
fn uses_builtins(rt: &Runtime, p: &Plain, u: RegExpUse) -> bool {
    if p.asked.yes & (1 << u as u8) == 0 {
        return false;
    }
    if u == RegExpUse::Exec {
        return true;
    }
    // While the prototype has this shape, `exec` is a data property in the same place, and so are
    // the symbol methods.
    if shape::shape_of(p.proto) != p.proto_shape || !p.is_known(Method::Exec) {
        return false;
    }
    // The fuse says that the flag getters are the builtins.
    match u {
        RegExpUse::Test => true,
        RegExpUse::Search => p.is_known(Method::Search),
        RegExpUse::Match => p.is_known(Method::Match) && p.is_armed(),
        RegExpUse::Replace => p.is_known(Method::Replace) && p.is_armed(),
        RegExpUse::Split => {
            p.is_known(Method::Split)
                && p.is_armed()
                && p.value(Method::Constructor) == Some(p.ctor)
                && (p.asked.ids).is_some_and(|ids| has_builtin_species(rt, p.ctor, ids))
        }
        _ => false,
    }
}

/// The flat form of the string `s`. GC point: `s` lives in the frame of the caller.
#[inline(always)]
fn flatten(rt: &Runtime, s: u64) -> u64 {
    if string::is_seq(s) {
        s
    } else {
        string::flatten_rt(rt, s)
    }
}

/// The text of the flat string `flat`.
#[inline(always)]
fn input_of(cx: &Cx, flat: u64) -> Input<'_> {
    match string::view_seq_first(cx, flat) {
        JsStr::Latin1(b) => Input::Latin1(b),
        JsStr::Utf16(u) => Input::Utf16(u),
    }
}

#[inline(always)]
fn len_of(input: Input<'_>) -> usize {
    match input {
        Input::Latin1(b) => b.len(),
        Input::Utf16(u) => u.len(),
    }
}

/// The buffers of [`Open::all`], kept for the next time.
#[derive(Default)]
pub(super) struct Buffers {
    /// The registers of the last match, when the next exec has written to its own.
    last: Vec<i32>,
    /// The spans of the operation.
    spans: Vec<(u32, u32)>,
}

impl Buffers {
    /// Drops a buffer of spans that is too big to keep.
    #[inline(always)]
    fn trim(&mut self) {
        if self.spans.capacity() > KEPT_SPANS {
            self.spans = Vec::new();
        }
    }
}

/// The most spans that the table keeps the buffer of. A replace with more of them, for short pieces,
/// puts its result together part by part ([`Splice::push`]).
const KEPT_SPANS: usize = 1 << 12;

/// The most pieces that `match` and `split` can make here (8 MB of spans), by the length of the text:
/// known before the search, so no work is lost. A longer text takes the steps, 64 matches at a time.
const MAX_PIECES: usize = 1 << 20;

/// A receiver that passed the checks, and what its steps need. The table is borrowed: no GC point.
struct Open<'a> {
    rx: u64,
    plain: &'a mut Plain,
    compiled: &'a Compiled,
    /// %RegExp% of the realm, whose static values a match writes.
    ctor: u64,
    /// [`Facts::bits`].
    bits: u32,
    /// [`super::Entry::groups`].
    groups: u64,
    /// Not below 0.
    last_index: i32,
    match_shapes: &'a (u64, [u64; 2]),
    regs: &'a mut Vec<i32>,
    all: &'a mut Buffers,
}

/// The checks of the use `u` for the RegExp object `rx`. Not a GC point; no JS.
#[inline(always)]
fn open<'a>(cx: &Cx, t: &'a mut Programs, rx: u64, u: RegExpUse) -> Option<Open<'a>> {
    let plain = t.glue.plain.as_mut()?;
    if shape::shape_of(rx) != plain.object
        || plain.realm != cx.realm
        || !uses_builtins(cx.rt(), plain, u)
    {
        return None;
    }
    let (index_at, slots) = (plain.asked.index_at, slots_cell(rx));
    if index_at == 0
        || slots == UNDEFINED
        || object::rd_i32(object::cell(slots), object::elems::CAPACITY) != slot::COUNT as i32
    {
        return None;
    }
    let last_index = object::rd(object::cell(rx), index_at);
    let matcher = slots_get(slots, slot::MATCHER);
    if matcher == UNDEFINED || !val(last_index).is_int32() || int32_of(last_index) < 0 {
        return None;
    }
    let entry = &t.entries[int32_of(matcher) as usize];
    let Facts { ctor, bits } = entry.facts;
    // A RegExp of this realm that writes the static values.
    if ctor == 0 || ctor != plain.ctor {
        return None;
    }
    Some(Open {
        rx,
        plain,
        compiled: entry.compiled.as_deref()?,
        ctor,
        bits,
        groups: entry.groups,
        last_index: int32_of(last_index),
        match_shapes: &t.glue.match_shapes,
        regs: &mut t.regs,
        all: &mut t.all,
    })
}

impl Open<'_> {
    #[inline(always)]
    fn has(&self, f: Flags) -> bool {
        self.bits & u32::from(f.bits()) != 0
    }

    /// Set(R, "lastIndex", 𝔽(i), true): writable, as the shape says.
    #[inline(always)]
    fn set_last_index(&mut self, rt: &Runtime, i: i32) {
        crate::call::fast_hit!(16);
        let v = int32_bits(i);
        let asked = &mut self.plain.asked;
        if !asked.index_stored {
            // A representation only widens, so the next int32 needs no look.
            crate::field_rep::before_field_store(rt, self.plain.object, 0, v);
            asked.index_stored = true;
        }
        object::wr(&rt.heap, object::cell(self.rx), asked.index_at, v);
    }

    /// One exec from code unit `at`: on a match the spans are in [`Programs::regs`].
    #[inline(always)]
    fn exec(&mut self, cx: &Cx, input: Input<'_>, at: usize) -> Ended {
        if at > len_of(input) {
            return Ended::NoMatch;
        }
        let poll = Poll::of(cx);
        let mut scratch = cx.rt().regexp_programs.scratch.borrow_mut();
        if poll.now() {
            return Ended::Other;
        }
        match Ready::new(&self.compiled.program, input, &mut scratch) {
            Some(ready) => ready.exec(at, self.regs, poll),
            None => Ended::Other,
        }
    }

    /// The matches from code unit `at` on: `each` gets the registers of a match and says where the
    /// next exec starts (`None`: no more). False if the matcher did not end: then nothing has
    /// happened.
    #[inline(always)]
    fn all(
        &mut self,
        cx: &Cx,
        input: Input<'_>,
        at: usize,
        mut each: impl FnMut(&mut Vec<i32>, &mut Buffers) -> Option<usize>,
    ) -> bool {
        let poll = Poll::of(cx);
        let mut scratch = cx.rt().regexp_programs.scratch.borrow_mut();
        let Some(ready) = Ready::new(&self.compiled.program, input, &mut scratch) else {
            return false;
        };
        if poll.now() {
            return false;
        }
        self.all.spans.clear();
        let (all, mut matches, mut stop) = (&mut *self.all, 0u32, false);
        let end = ready.exec_each(at, self.regs, poll, |regs| {
            // The matcher polls in its loops only: many short execs need a poll too.
            matches = matches.wrapping_add(1);
            if matches.is_multiple_of(256) {
                stop = poll.now();
                if stop {
                    return None;
                }
            }
            each(regs, all)
        });
        let whole = end != Ended::Other && !stop;
        if !whole {
            self.all.trim();
        }
        whole
    }

    /// The legacy step of the last match of [`Open::all`], whose registers are in
    /// [`Buffers::last`].
    #[inline(always)]
    fn note_last(&mut self, rt: &Runtime, s: u64) {
        let mut legacy = rt.regexp_programs.legacy.borrow_mut();
        legacy.write(self.ctor, s, &mut self.all.last);
        if self.all.last.capacity() > KEPT_REGS {
            self.all.last = Vec::new();
        }
    }
}

/// AdvanceStringIndex ( S, index, unicode ) (§22.2.7.3).
#[inline(always)]
fn advance(input: Input<'_>, at: usize, unicode: bool) -> usize {
    let pair = match input {
        Input::Latin1(_) => false,
        Input::Utf16(u) => {
            unicode
                && u.get(at).is_some_and(|c| (0xD800..0xDC00).contains(c))
                && u.get(at + 1).is_some_and(|c| (0xDC00..0xE000).contains(c))
        }
    };
    at + 1 + usize::from(pair)
}

/// [`DECLINE`] after the checks for a RegExp object: the builtin that runs next does not ask again.
#[inline(never)]
fn decline(cx: &Cx) -> u64 {
    cx.rt().regexp_programs.inner.borrow_mut().declined = true;
    DECLINE
}

// ---- one match ------------------------------------------------------------------------------------

/// How [`run`] ended.
enum End {
    /// Nothing done, for any Values.
    No,
    /// Nothing done, for a RegExp object ([`decline`]).
    Not,
    NoMatch,
    /// `Exec` and `Match`: a match. The legacy step is still to do.
    Array {
        /// The shape of the result array, and %RegExp% of the realm.
        shape: u64,
        ctor: u64,
        /// The flat text.
        flat: u64,
        /// [`Programs::regs`]: it goes back after the array.
        spans: Vec<i32>,
        /// The shape of the `groups` object and the names, for a pattern with names.
        groups: Option<(u64, Names)>,
    },
    /// `Test` and `Search`: a match that starts here.
    At(i32),
}

/// The steps of the use `u` on any two Values, up to the result (the module doc). GC point (a
/// rope) before the first step: `rx` and `s` live in this frame. No JS.
#[inline(always)]
fn run(cx: &mut Cx, rx: u64, s: u64, u: RegExpUse) -> End {
    let rt = cx.rt();
    if !crate::call::human_fast_paths(rt) || !kinds::is_string(s) || !super::is_regexp(rx) {
        return End::No;
    }
    let flat = flatten(rt, s);
    let input = input_of(cx, flat);
    let table = &rt.regexp_programs;
    let mut t = table.inner.borrow_mut();
    let Some(mut o) = open(cx, &mut t, rx, u) else {
        return End::Not;
    };
    let array = matches!(u, RegExpUse::Exec | RegExpUse::Match);
    // A match array of the plain form only, and one match.
    let named = array && o.bits & Facts::NAMES != 0;
    if array
        && (o.has(Flags::HAS_INDICES)
            || (named && o.groups == 0)
            || (u == RegExpUse::Match && o.has(Flags::GLOBAL)))
    {
        return End::Not;
    }
    // @@search starts at 0 and puts `lastIndex` back.
    let moves = u != RegExpUse::Search && o.has(Flags::GLOBAL.union(Flags::STICKY));
    let at = if moves { o.last_index as usize } else { 0 };
    let hit = match o.exec(cx, input, at) {
        Ended::Match => true,
        Ended::NoMatch => false,
        Ended::Other => return End::Not,
    };
    let (proto, [shape, _]) = *o.match_shapes;
    if array && hit && (shape == 0 || proto != rt.root(Root::ArrayPrototype)) {
        // The first match makes the shape: in the steps, with one more exec.
        return End::Not;
    }
    crate::call::fast_hit!(35);
    if u != RegExpUse::Exec {
        crate::call::fast_hit!(17);
    }
    if moves {
        let e = if hit { o.regs[1] } else { 0 };
        o.set_last_index(rt, e);
    }
    if !hit {
        return End::NoMatch;
    }
    if o.regs.capacity() > KEPT_REGS {
        *o.regs = o.regs.as_slice().to_vec();
    }
    if array {
        // The spans leave the table: the array is a GC point, and the weak source borrows it.
        return End::Array {
            shape,
            ctor: o.ctor,
            flat,
            spans: core::mem::take(o.regs),
            groups: named.then(|| (o.groups, Rc::clone(&o.compiled.names))),
        };
    }
    let start = o.regs[0];
    table.legacy.borrow_mut().write(o.ctor, s, o.regs);
    End::At(start)
}

/// Whether ToString of `v` runs no JS and throws nothing: any primitive but a Symbol and a BigInt.
#[inline(always)]
pub(super) fn is_text(v: u64) -> bool {
    kinds::is_string(v) || matches!(v, UNDEFINED | NULL | TRUE | FALSE) || as_number(v).is_some()
}

/// The form `f` again, with ToString of `v` for its last argument, if [`is_text`] is true for `v`;
/// else [`DECLINE`]. The callers come here for no String only. GC point.
#[cold]
#[inline(never)]
fn with_text_of(cx: &mut Cx, v: u64, f: impl FnOnce(&mut Cx, u64) -> u64) -> u64 {
    if !is_text(v) {
        return DECLINE;
    }
    match to_string(cx, v) {
        Ok(text) => f(cx, text),
        Err(_) => DECLINE,
    }
}

/// RegExp.prototype.test ( S ) (§22.2.6.16) with the this value `rx`. A leaf form: any Values; no
/// JS; GC point.
#[inline(never)]
pub(crate) fn test(cx: &mut Cx, rx: u64, s: u64, _: u64) -> u64 {
    if !kinds::is_string(s) {
        return with_text_of(cx, s, |cx, s| test(cx, rx, s, UNDEFINED));
    }
    match run(cx, rx, s, RegExpUse::Test) {
        End::At(_) => TRUE,
        End::NoMatch => FALSE,
        End::Not => decline(cx),
        _ => DECLINE,
    }
}

/// String.prototype.search ( regexp ) (§22.1.3.21) with the this value `s`, for a RegExp. As
/// [`test`](test()). (The forms of the String methods look at the arguments first and call the steps
/// then: a call that they do not know, such as `replace` with a function, ends after a few
/// instructions.)
#[inline(never)]
pub(crate) fn search(cx: &mut Cx, s: u64, rx: u64, _: u64) -> u64 {
    if !super::is_regexp(rx) {
        return DECLINE;
    }
    search_match(cx, s, rx)
}

#[inline(never)]
fn search_match(cx: &mut Cx, s: u64, rx: u64) -> u64 {
    match run(cx, rx, s, RegExpUse::Search) {
        End::At(i) => int32_bits(i),
        End::NoMatch => int32_bits(-1),
        End::Not => decline(cx),
        _ => DECLINE,
    }
}

/// RegExp.prototype.exec ( string ) (§22.2.6.2) with the this value `rx`. As [`test`](test()).
#[inline(never)]
pub(crate) fn exec(cx: &mut Cx, rx: u64, s: u64, _: u64) -> u64 {
    if !kinds::is_string(s) {
        return with_text_of(cx, s, |cx, s| exec(cx, rx, s, UNDEFINED));
    }
    let end = run(cx, rx, s, RegExpUse::Exec);
    result(cx, s, end)
}

/// String.prototype.match ( regexp ) (§22.1.3.13) with the this value `s`, for a RegExp. As
/// [`test`](test()).
#[inline(never)]
pub(crate) fn match_(cx: &mut Cx, s: u64, rx: u64, _: u64) -> u64 {
    if !super::is_regexp(rx) {
        return DECLINE;
    }
    if is_global(rx) {
        return match_all(cx, s, rx);
    }
    match_one(cx, s, rx)
}

#[inline(never)]
fn match_one(cx: &mut Cx, s: u64, rx: u64) -> u64 {
    let end = run(cx, rx, s, RegExpUse::Match);
    result(cx, s, end)
}

/// Whether the flags of the RegExp object `rx` have g.
#[inline(always)]
fn is_global(rx: u64) -> bool {
    slots_cell(rx) != UNDEFINED && {
        let record = object::slot_get(rx, slot::RECORD);
        val(record).is_int32() && int32_of(record) as u8 & Flags::GLOBAL.bits() != 0
    }
}

/// The result of `exec` on `s`, whose [`run`] ended with `end`, and the legacy step. GC point.
#[inline(always)]
fn result(cx: &Cx, s: u64, end: End) -> u64 {
    let (shape, ctor, flat, mut spans, groups) = match end {
        End::NoMatch => return NULL,
        End::Array {
            shape,
            ctor,
            flat,
            spans,
            groups,
        } => (shape, ctor, flat, spans, groups),
        End::Not => return decline(cx),
        _ => return DECLINE,
    };
    crate::call::fast_hit!(18);
    let rt = cx.rt();
    // GC point: `s`, `flat`, `shape` and `ctor` live in this frame.
    let a = new_array(cx, s, flat, shape, &spans, groups);
    // The legacy step after the array: no JS ran in between.
    let table = &rt.regexp_programs;
    table.legacy.borrow_mut().write(ctor, s, &mut spans);
    table.inner.borrow_mut().regs = spans;
    core::hint::black_box((&ctor, &flat));
    a
}

/// The most groups of [`new_array`], group 0 counted.
const FEW: usize = 16;

/// The result array of the match `spans` (2 words per group) in `s`, whose flat form is `flat`,
/// with the shape `shape`: [`new_match_array`] with each cell filled in one go. The strings are
/// made first, and live in this frame until the elements cell has them. GC point: `s`, `flat` and
/// `shape` live in the frame of the caller too.
#[inline(always)]
fn new_array(
    cx: &Cx,
    s: u64,
    flat: u64,
    shape: u64,
    spans: &[i32],
    groups: Option<(u64, Names)>,
) -> u64 {
    let (rt, n) = (cx.rt(), spans.len() / 2);
    let index = int32_bits(spans[0]);
    if n > FEW {
        let a = new_match_array(rt, s, shape, spans, index, None);
        if let Some((gs, names)) = groups {
            // GC point: `a` lives in this frame, and holds the strings.
            let list = object::rd(object::cell(a), object::obj::ELEMENTS);
            let g = groups_object(rt, gs, &names, |i| object::list_get(list, i));
            crate::field_rep::before_field_store(rt, shape, 2, g);
            object::wr(&rt.heap, object::cell(a), RESULT_FIELD0 + 16, g);
        }
        return a;
    }
    let text = match string::view_seq_first(cx, flat) {
        JsStr::Latin1(b) => b,
        JsStr::Utf16(_) => &[],
    };
    let mut strings = [UNDEFINED; FEW];
    for (v, &[from, to]) in strings.iter_mut().zip(spans.as_chunks::<2>().0) {
        // A group that took no part has a negative word.
        if from >= 0 && to >= 0 {
            // GC point: the strings before it live in this frame.
            *v = piece(rt, flat, text, from as usize, to as usize);
        }
    }
    let mut named = UNDEFINED;
    if let Some((gs, names)) = groups {
        // GC point: the strings live in this frame, and then `named` too.
        named = groups_object(rt, gs, &names, |i| strings[i]);
        crate::field_rep::before_field_store(rt, shape, 2, named);
    }
    // GC point. Then no GC point until the cell is full (E2).
    let e = rt.alloc(kinds::ELEMENTS, object::elems::DATA + 8 * n);
    let put = InitStores::new();
    put.init(e, object::elems::CAPACITY, int32_bits(n as i32));
    for (i, &v) in strings.iter().enumerate().take(n) {
        put.init(e, object::elems::DATA + 8 * i, v);
    }
    let e = e.to_value().to_bits();
    // GC point: `e` lives in this frame. Then no GC point: `a` is the newest cell (E2).
    let a = object::alloc_from_shape(rt, kinds::ARRAY, shape);
    let put = InitStores::new();
    put.init(a, object::arr::LENGTH, int32_bits(n as i32));
    put.init(a, object::obj::ELEMENTS, e);
    // RX-RESULT-INLINE, as [`new_match_array`]: `index`, `input` and `groups` are in the object, and
    // `result_shape` widened them.
    debug_assert_eq!(usize::from(shape::capacity(shape)), shape::count(shape));
    for (i, v) in [index, s, named].into_iter().enumerate() {
        debug_assert!(crate::field_rep::fits(shape::details_at(shape, i).rep(), v));
        put.init(a, RESULT_FIELD0 + 8 * i, v);
    }
    a.to_value().to_bits()
}

/// The `groups` object of a match with the group strings `string(1)`, `string(2)`, ..: an object of
/// the shape `shape`, which has one field for each of `names` in the order of the groups
/// (`super::note_groups`). GC point: `shape` and the strings live in the frame of the caller.
#[inline(never)]
fn groups_object(rt: &Runtime, shape: u64, names: &Names, string: impl Fn(usize) -> u64) -> u64 {
    let g = object::alloc_from_shape(rt, kinds::OBJECT, shape);
    // No GC point until the object is full: its shape says what a store does to a field.
    let put = InitStores::new();
    let named = (names.iter().enumerate()).filter(|(_, name)| name.is_some());
    for (field, (group, _)) in named.enumerate() {
        let v = string(group + 1);
        crate::field_rep::before_field_store(rt, shape, field, v);
        put.init(g, object::obj::FIXED + 8 * field, v);
    }
    g.to_value().to_bits()
}

/// `string::substring(rt, flat, from, to)`, with the short pieces of a Latin-1 text inline: `text`
/// is the text of `flat`, or empty for a UTF-16 one. GC point: `flat` lives in the frame of the
/// caller, so its text stays where it is.
#[inline(always)]
fn piece(rt: &Runtime, flat: u64, text: &[u8], from: usize, to: usize) -> u64 {
    if let Some(units) = text.get(from..to)
        && units.len() < string::MIN_SLICE_LENGTH
        && units.len() < text.len()
    {
        match units {
            [] => return rt.atom(Atom::Empty),
            [c] => return string::single_char(rt, *c),
            _ => {}
        }
        let len = units.len();
        let c = rt.alloc(kinds::SEQ_LATIN1, strf::DATA + len);
        const { assert!(string::MIN_SLICE_LENGTH <= json_quote::SMALL) };
        // SAFETY: the new cell has +8 and +12 (its length and hash field) and room for `len` bytes
        // from +16, and `units` is in another cell.
        unsafe {
            c.field::<u32>(strf::LENGTH).write(len as u32);
            c.field::<u32>(strf::HASH).write(0);
            core::hint::assert_unchecked((2..string::MIN_SLICE_LENGTH).contains(&len));
            json_quote::copy_small(units.as_ptr(), c.field::<u8>(strf::DATA), len);
        }
        return c.to_value().to_bits();
    }
    string::substring(rt, flat, from, to)
}

// ---- all matches ----------------------------------------------------------------------------------

/// The interrupt budget that the steps of an operation with `units` of work take: a loop of JS that
/// calls it ends its budget as often as before. The next poll sees a budget that is used up.
#[inline(always)]
fn spend(cx: &mut Cx, units: usize) {
    cx.budget -= units as i64;
}

/// In the spans of [`replace`]: a piece of the replacement text, not of the subject.
const OF_NEW: u32 = 1 << 31;
const _: () = assert!(string::MAX_STRING_LENGTH < OF_NEW as usize);

/// The longest replacement text with a `$` here: it bounds the spans of one match.
const MAX_TEMPLATE: usize = 256;

/// String.prototype.replace ( searchValue, replaceValue ) (§22.1.3.19) with the this value `s`, for a
/// RegExp or a String, and a text to put there ([`is_text`]). As [`test`](test()).
#[inline(never)]
pub(crate) fn replace(cx: &mut Cx, s: u64, what: u64, with: u64) -> u64 {
    if !kinds::is_string(with) {
        // A function, most of the time.
        if kinds::is_object(with) {
            return DECLINE;
        }
        return with_text_of(cx, with, |cx, with| replace(cx, s, what, with));
    }
    if !kinds::is_string(s) || !crate::call::human_fast_paths(cx.rt()) {
        return DECLINE;
    }
    if super::is_regexp(what) {
        replace_matches(cx, s, what, with)
    } else if kinds::is_string(what) {
        replace_text(cx, s, what, with)
    } else {
        DECLINE
    }
}

/// The two texts of a replace.
#[derive(Clone, Copy)]
struct Splice<'a> {
    text: Input<'a>,
    /// The replacement text.
    new: Input<'a>,
    /// `new` has a `$`: the spans are the pieces that [`substitute`] made. Else each is a match.
    template: bool,
}

impl<'a> Splice<'a> {
    /// `None` for a template that is not Latin-1.
    #[inline(always)]
    fn new(text: Input<'a>, new: Input<'a>) -> Option<Splice<'a>> {
        let template = match new {
            Input::Latin1(b) => b.contains(&b'$'),
            Input::Utf16(u) if u.contains(&u16::from(b'$')) => return None,
            Input::Utf16(_) => false,
        };
        Some(Splice {
            text,
            new,
            template,
        })
    }

    /// The bytes of a template.
    #[inline(always)]
    fn bytes(self) -> &'a [u8] {
        match self.new {
            Input::Latin1(b) => b,
            Input::Utf16(_) => &[],
        }
    }

    /// Appends to `out` the pieces of the result up to the end of the last one of `spans`. `last` is
    /// the end of the match before them, and then of the last one.
    #[inline(never)]
    fn push(self, out: &mut JsonText, spans: &[(u32, u32)], last: &mut usize) {
        let mut put = |of: Input<'_>, from: usize, to: usize| match of {
            Input::Latin1(b) => out.push_ascii(&b[from..to]),
            Input::Utf16(u) => out.push_units(&u[from..to]),
        };
        for &(from, to) in spans {
            let (start, to) = ((from & !OF_NEW) as usize, to as usize);
            if self.template {
                let of_new = from & OF_NEW != 0;
                put(if of_new { self.new } else { self.text }, start, to);
            } else {
                put(self.text, *last, start);
                put(self.new, 0, len_of(self.new));
                *last = to;
            }
        }
    }

    /// The result, which has `length` units: `out`, which ends at the end `last` of a match, the
    /// pieces of `spans`, and the text from `end` on. GC point, then none until the text is written:
    /// the strings of the two texts live in the frame of the caller.
    #[inline(always)]
    fn string(
        self,
        rt: &Runtime,
        out: Option<JsonText>,
        last: usize,
        spans: &[(u32, u32)],
        end: usize,
        length: usize,
    ) -> u64 {
        crate::call::fast_hit!(34);
        if length == 0 {
            return rt.atom(Atom::Empty);
        }
        if let (None, Input::Latin1(text), Input::Latin1(new)) = (&out, self.text, self.new) {
            return string::new_latin1_with(rt, length, |mut out| {
                let mut put = |b: &[u8]| {
                    let (head, rest) = core::mem::take(&mut out).split_at_mut(b.len());
                    copy(head, b);
                    out = rest;
                };
                if self.template {
                    for &(from, to) in spans {
                        let of = if from & OF_NEW != 0 { new } else { text };
                        put(&of[(from & !OF_NEW) as usize..to as usize]);
                    }
                } else {
                    let mut last = 0;
                    for &(from, to) in spans {
                        put(&text[last..from as usize]);
                        put(new);
                        last = to as usize;
                    }
                }
                put(&text[end..]);
            });
        }
        self.long_string(rt, out.unwrap_or_default(), last, spans, end)
    }

    /// [`Splice::string`] for a result that is not Latin-1, or with a part in `out` already.
    #[inline(never)]
    fn long_string(
        self,
        rt: &Runtime,
        mut out: JsonText,
        mut last: usize,
        spans: &[(u32, u32)],
        end: usize,
    ) -> u64 {
        self.push(&mut out, spans, &mut last);
        match self.text {
            Input::Latin1(b) => out.push_ascii(&b[end..]),
            Input::Utf16(u) => out.push_units(&u[end..]),
        }
        string::json_text_string(rt, out)
    }
}

/// [`replace`] for the RegExp object `rx` (§22.2.6.11).
#[inline(never)]
fn replace_matches(cx: &mut Cx, s: u64, rx: u64, with: u64) -> u64 {
    let rt = cx.rt();
    // GC points: the strings live in this frame until the end.
    let (with, flat) = (flatten(rt, with), flatten(rt, s));
    let (made, work) = match Splice::new(input_of(cx, flat), input_of(cx, with)) {
        None => (decline(cx), 0),
        // Most texts: a body that is made for Latin-1 alone.
        Some(Splice {
            text: Input::Latin1(text),
            new: Input::Latin1(new),
            template,
        }) => {
            let (text, new) = (Input::Latin1(text), Input::Latin1(new));
            let splice = Splice {
                text,
                new,
                template,
            };
            replace_in(cx, s, rx, splice)
        }
        Some(splice) => replace_wide(cx, s, rx, splice),
    };
    spend(cx, work);
    core::hint::black_box((&flat, &with));
    made
}

#[inline(never)]
fn replace_wide(cx: &Cx, s: u64, rx: u64, splice: Splice<'_>) -> (u64, usize) {
    replace_in(cx, s, rx, splice)
}

/// The matches of [`replace_in`] so far. One value, so that the matcher's loop has one pointer to it.
struct Replacing<'a> {
    splice: Splice<'a>,
    names: &'a [Option<Box<[u16]>>],
    global: bool,
    /// AdvanceStringIndex goes over a surrogate pair.
    unicode: bool,
    /// False: a match before the end of the last one, or a result that is too long. The steps do it.
    fits: bool,
    /// The end of the last match, and the units of the result up to there.
    end: i32,
    length: usize,
    matches: usize,
    /// With many spans: the result up to the end `last` of a match, `put` units.
    out: Option<JsonText>,
    last: usize,
    put: usize,
}

impl Replacing<'_> {
    /// Notes the match `regs`, and gives the start of the next exec.
    #[inline(always)]
    fn add(&mut self, regs: &mut Vec<i32>, all: &mut Buffers) -> Option<usize> {
        let (from, to) = (regs[0], regs[1]);
        if from < self.end || self.length > string::MAX_STRING_LENGTH {
            self.fits = false;
            return None;
        }
        if all.spans.len() >= KEPT_SPANS {
            self.put_spans(&mut all.spans);
        }
        self.matches += 1;
        let mut added = (from - self.end) as usize;
        let size = len_of(self.splice.text);
        if self.splice.template {
            all.spans.push((self.end as u32, from as u32));
            let new = self.splice.bytes();
            added += substitute(new, regs, self.names, size, &mut all.spans);
        } else {
            all.spans.push((from as u32, to as u32));
            added += len_of(self.splice.new);
        }
        self.length += added;
        self.end = to;
        core::mem::swap(regs, &mut all.last);
        let mut next = to as usize;
        if from == to {
            next = advance(self.splice.text, next, self.unicode);
        }
        (self.global && next <= size).then_some(next)
    }

    /// Moves the pieces of `spans` to `out`. Not while the spans are small beside the units that they
    /// stand for: a result that gets too long then ends with no copy.
    #[cold]
    #[inline(never)]
    fn put_spans(&mut self, spans: &mut Vec<(u32, u32)>) {
        if self.length - self.put < 64 * spans.len() {
            let out = self.out.get_or_insert_with(JsonText::new);
            self.splice.push(out, spans, &mut self.last);
            spans.clear();
            self.put = self.length;
        }
    }
}

/// [`replace_matches`] with the two texts, whose strings live in the frame of the caller: the result
/// (or [`DECLINE`]) and the work for [`spend`]. GC point after the last match.
#[inline(always)]
fn replace_in(cx: &Cx, s: u64, rx: u64, splice: Splice<'_>) -> (u64, usize) {
    let (rt, input) = (cx.rt(), splice.text);
    if splice.template && len_of(splice.new) > MAX_TEMPLATE {
        return (decline(cx), 0);
    }
    let size = len_of(input);
    let table = &rt.regexp_programs;
    let mut t = table.inner.borrow_mut();
    let Some(mut o) = open(cx, &mut t, rx, RegExpUse::Replace) else {
        t.declined = true;
        return (DECLINE, 0);
    };
    let (global, sticky) = (o.has(Flags::GLOBAL), o.has(Flags::STICKY));
    let at = if sticky && !global {
        o.last_index as usize
    } else {
        0
    };
    let mut r = Replacing {
        splice,
        names: &o.compiled.names,
        global,
        unicode: o.has(Flags::UNICODE.union(Flags::UNICODE_SETS)),
        fits: true,
        end: 0,
        length: 0,
        matches: 0,
        out: None,
        last: 0,
        put: 0,
    };
    let whole = at > size || o.all(cx, input, at, |regs, all| r.add(regs, all));
    let length = r.length + size - r.end as usize;
    if !whole || !r.fits || length > string::MAX_STRING_LENGTH {
        o.all.trim();
        t.declined = true;
        return (DECLINE, 0);
    }
    crate::call::fast_hit!(17);
    if global {
        crate::call::fast_hit!(36);
        // The loop of the steps starts with a Set of 0, and its last exec finds nothing.
        if o.last_index != 0 {
            o.set_last_index(rt, 0);
        }
    } else {
        crate::call::fast_hit!(35);
        if sticky {
            o.set_last_index(rt, r.end);
        }
    }
    if r.matches == 0 {
        return (s, 1);
    }
    o.note_last(rt, s);
    let spans = core::mem::take(&mut o.all.spans);
    // (The names are in the table.)
    let Replacing {
        out,
        last,
        end,
        matches,
        ..
    } = r;
    drop(t);
    // GC point.
    let made = splice.string(rt, out, last, &spans, end as usize, length);
    let all = &mut table.inner.borrow_mut().all;
    all.spans = spans;
    all.trim();
    (made, 1 + matches + (length >> 9))
}

/// [`replace`] for the String `what`: at its first place, or `s` itself.
#[inline(never)]
fn replace_text(cx: &mut Cx, s: u64, what: u64, with: u64) -> u64 {
    let rt = cx.rt();
    // GC points: the strings live in this frame until the end.
    let (with, flat) = (flatten(rt, with), flatten(rt, s));
    let what = flatten(rt, what);
    let Ok(found) = Finder::new(cx, flat, what).next(0) else {
        return DECLINE;
    };
    let (size, units) = (string::str_len(flat), string::str_len(what));
    let Some(from) = found else {
        spend(cx, 1 + (size >> 8));
        return s;
    };
    let Some(splice) = Splice::new(input_of(cx, flat), input_of(cx, with)) else {
        return DECLINE;
    };
    let to = from + units;
    let (one, mut pieces) = ([(from as u32, to as u32)], Vec::new());
    let (spans, added) = if splice.template {
        pieces.push((0, from as u32));
        let regs = [from as i32, to as i32];
        let added = substitute(splice.bytes(), &regs, &[], size, &mut pieces);
        (&pieces[..], added)
    } else {
        (&one[..], len_of(splice.new))
    };
    let length = size - units + added;
    if length > string::MAX_STRING_LENGTH {
        return DECLINE;
    }
    // GC point.
    let made = splice.string(rt, None, 0, spans, to, length);
    spend(cx, 1 + (from >> 8) + (length >> 9));
    core::hint::black_box((&flat, &with));
    made
}

/// An interrupt waits: the steps handle it.
struct Stopped;

/// StringIndexOf (§6.1.4.1) for one flat String in another one. A loop of its own, and not the one of
/// `Cx::string_index_of`: that one runs the work of a poll, which a leaf form cannot do.
struct Finder<'a> {
    kernel: search::Kernel,
    poll: Poll<'a>,
    text: Input<'a>,
    what: Input<'a>,
}

impl<'a> Finder<'a> {
    #[inline(always)]
    fn new(cx: &'a Cx, text: u64, what: u64) -> Finder<'a> {
        Finder {
            kernel: search::Kernel::detect(),
            poll: Poll::of(cx),
            text: input_of(cx, text),
            what: input_of(cx, what),
        }
    }

    /// The first place at or after `from`, which is in the text or its end. Not a GC point.
    #[inline(always)]
    fn next(&self, from: usize) -> Result<Option<usize>, Stopped> {
        match (self.text, self.what) {
            (Input::Latin1(t), Input::Latin1(w)) => self.find(t, w, from),
            (Input::Latin1(t), Input::Utf16(w)) => self.find(t, w, from),
            (Input::Utf16(t), Input::Latin1(w)) => self.find(t, w, from),
            (Input::Utf16(t), Input::Utf16(w)) => self.find(t, w, from),
        }
    }

    #[inline(always)]
    fn find<T: Unit, W: Unit>(
        &self,
        text: &[T],
        what: &[W],
        from: usize,
    ) -> Result<Option<usize>, Stopped> {
        let Some((first, rest)) = what.split_first() else {
            return Ok(Some(from));
        };
        let Some(last) = text.len().checked_sub(what.len()) else {
            return Ok(None);
        };
        let (mut at, mut work) = (from, 0);
        while at <= last {
            let Some(d) = T::find(self.kernel, &text[at..=last], first.widen()) else {
                break;
            };
            at += d;
            if rest.is_empty() || search::units_eq(&text[at + 1..at + what.len()], rest) {
                return Ok(Some(at));
            }
            at += 1;
            // A look at the interrupts from time to time: each place can cost the length of `what`.
            work += d + what.len();
            if work >= 1 << 13 {
                work = 0;
                if self.poll.now() {
                    return Err(Stopped);
                }
            }
        }
        Ok(None)
    }
}

/// GetSubstitution ( .. ) (§22.1.3.19.1) of the template `new` for the match `regs` in a text of
/// `size` units: its pieces go to `out`, in their order ([`OF_NEW`]). Returns their units. The
/// `groups` object of the steps is a new one with no prototype, so `$<name>` is the group of `names`
/// that took part, or nothing.
#[inline(never)]
fn substitute(
    new: &[u8],
    regs: &[i32],
    names: &[Option<Box<[u16]>>],
    size: usize,
    out: &mut Vec<(u32, u32)>,
) -> usize {
    let (groups, mut units) = (regs.len() / 2 - 1, 0);
    let mut put = |from: usize, to: usize, of: u32| {
        if from < to {
            units += to - from;
            out.push((from as u32 | of, to as u32));
        }
    };
    let digit = |i: usize| {
        let c = new.get(i).filter(|c| c.is_ascii_digit())?;
        Some(usize::from(c - b'0'))
    };
    // `new[text..at]` is text that is not put yet.
    let (mut text, mut at) = (0, 0);
    while let Some(d) = new[at..].iter().position(|&c| c == b'$') {
        at += d;
        let (from, to) = (regs[0] as usize, regs[1] as usize);
        let (span, len) = match new.get(at + 1) {
            // The first `$` is text.
            Some(b'$') => {
                put(text, at + 1, OF_NEW);
                ((0, 0), 2)
            }
            Some(b'&') => ((from, to), 2),
            Some(b'`') => ((0, from), 2),
            Some(b'\'') => ((to, size), 2),
            // (With no names, or with no `>`, `$<` is text.)
            Some(b'<') if !names.is_empty() => {
                let rest = &new[at + 2..];
                let Some(n) = rest.iter().position(|&c| c == b'>') else {
                    at += 1;
                    continue;
                };
                let is =
                    |name: &[u16]| name.iter().copied().eq(rest[..n].iter().map(|&b| b.into()));
                let of_name = names.iter().zip(regs.as_chunks::<2>().0.iter().skip(1));
                let took_part = of_name
                    .filter(|(name, _)| name.as_deref().is_some_and(is))
                    .map(|(_, &[from, to])| (from, to))
                    .find(|&(from, to)| from >= 0 && to >= 0);
                let (from, to) = took_part.unwrap_or((0, 0));
                ((from as usize, to as usize), 3 + n)
            }
            _ => {
                let Some(one) = digit(at + 1) else {
                    at += 1;
                    continue;
                };
                // Two digits, if there are so many groups.
                let two = digit(at + 2).map(|d| 10 * one + d).filter(|&n| n <= groups);
                let n = two.unwrap_or(one);
                if n == 0 || n > groups {
                    at += 1;
                    continue;
                }
                let (from, to) = (regs[2 * n], regs[2 * n + 1]);
                let span = if from < 0 || to < 0 {
                    (0, 0)
                } else {
                    (from, to)
                };
                (
                    (span.0 as usize, span.1 as usize),
                    2 + usize::from(two.is_some()),
                )
            }
        };
        if new[at + 1] != b'$' {
            put(text, at, OF_NEW);
        }
        put(span.0, span.1, 0);
        at += len;
        text = at;
    }
    put(text, new.len(), OF_NEW);
    units
}

/// `dst.copy_from_slice(src)`, inline for a short one.
#[inline(always)]
fn copy(dst: &mut [u8], src: &[u8]) {
    let n = src.len();
    if n > json_quote::SMALL || n != dst.len() {
        dst.copy_from_slice(src);
        return;
    }
    // SAFETY: both have `n <= SMALL` bytes, and a `&mut` does not overlap a `&`.
    unsafe { json_quote::copy_small(src.as_ptr(), dst.as_mut_ptr(), n) };
}

/// [`match_`] with the g flag (§22.2.6.8 step 7): the Array of all matched texts, or null.
#[inline(never)]
fn match_all(cx: &mut Cx, s: u64, rx: u64) -> u64 {
    let rt = cx.rt();
    if !kinds::is_string(s) || !crate::call::human_fast_paths(rt) {
        return DECLINE;
    }
    // GC points: `s` and `flat` live in this frame until the end.
    let flat = flatten(rt, s);
    let Some(shape) = results::array_shape(rt) else {
        return DECLINE;
    };
    let input = input_of(cx, flat);
    let mut t = rt.regexp_programs.inner.borrow_mut();
    if len_of(input) >= MAX_PIECES {
        t.declined = true;
        return DECLINE;
    }
    let Some(mut o) = open(cx, &mut t, rx, RegExpUse::Match) else {
        t.declined = true;
        return DECLINE;
    };
    let unicode = o.has(Flags::UNICODE.union(Flags::UNICODE_SETS));
    let whole = o.all(cx, input, 0, |regs, all| {
        let (from, to) = (regs[0] as u32, regs[1] as u32);
        all.spans.push((from, to));
        core::mem::swap(regs, &mut all.last);
        let mut next = to as usize;
        if from == to {
            next = advance(input, next, unicode);
        }
        (next <= len_of(input)).then_some(next)
    });
    if !whole {
        t.declined = true;
        return DECLINE;
    }
    crate::call::fast_hit!(17);
    crate::call::fast_hit!(36);
    if o.last_index != 0 {
        o.set_last_index(rt, 0);
    }
    let n = o.all.spans.len();
    if n == 0 {
        spend(cx, 1);
        return NULL;
    }
    o.note_last(rt, s);
    let spans = core::mem::take(&mut o.all.spans);
    drop(t);
    // GC point: `flat` and `shape` live in this frame.
    let a = pieces(cx, flat, shape, spans);
    spend(cx, 1 + n);
    core::hint::black_box((&flat, &s));
    a
}

/// String.prototype.split ( separator, limit ) (§22.1.3.23) with the this value `s` and no limit, for
/// a RegExp or a String. As [`test`](test()).
#[inline(never)]
pub(crate) fn split(cx: &mut Cx, s: u64, by: u64, _: u64) -> u64 {
    if super::is_regexp(by) {
        split_matches(cx, s, by)
    } else if kinds::is_string(by) {
        split_text(cx, s, by)
    } else {
        DECLINE
    }
}

/// The longest text that `split('')` cuts here (the steps poll in between for a longer one).
const MAX_SINGLE_UNITS: usize = 1 << 16;

/// [`split`] at each place of the String `by`.
#[inline(never)]
fn split_text(cx: &mut Cx, s: u64, by: u64) -> u64 {
    let rt = cx.rt();
    if !kinds::is_string(s) || !crate::call::human_fast_paths(rt) {
        return DECLINE;
    }
    // Two constant strings that were split before.
    if let Some(a) = results::kept_split(rt, s, by) {
        return a;
    }
    let size = string::str_len(s);
    if string::str_len(by) == 0 {
        if size > MAX_SINGLE_UNITS {
            return DECLINE;
        }
        let Some(a) = results::single_units(rt, s, size) else {
            return DECLINE;
        };
        results::keep_split(rt, s, by, a);
        spend(cx, 1 + (size >> 6));
        return a;
    }
    if size >= MAX_PIECES {
        return DECLINE;
    }
    let Some(shape) = results::array_shape(rt) else {
        return DECLINE;
    };
    // GC points: `s`, `by` and `flat` live in this frame until the end.
    let flat = flatten(rt, s);
    let by_flat = flatten(rt, by);
    let (finder, units) = (Finder::new(cx, flat, by_flat), string::str_len(by));
    let table = &rt.regexp_programs;
    let mut spans = core::mem::take(&mut table.inner.borrow_mut().all.spans);
    spans.clear();
    // The end of the last separator.
    let mut p = 0;
    let whole = loop {
        match finder.next(p) {
            Ok(Some(at)) => {
                spans.push((p as u32, at as u32));
                p = at + units;
                // Many short searches need a poll too.
                if spans.len().is_multiple_of(256) && finder.poll.now() {
                    break false;
                }
            }
            Ok(None) => break true,
            Err(Stopped) => break false,
        }
    };
    if !whole {
        return DECLINE;
    }
    spans.push((p as u32, size as u32));
    let n = spans.len();
    // GC points: `flat`, `shape` and `a` live in this frame.
    let a = pieces(cx, flat, shape, spans);
    results::keep_split(rt, s, by, a);
    spend(cx, n + (size >> 8));
    core::hint::black_box((&flat, &by, &s));
    a
}

/// [`split`] by a RegExp with no y flag: §22.2.6.14 with `rx` itself as the splitter, which has the
/// same matches.
#[inline(never)]
fn split_matches(cx: &mut Cx, s: u64, rx: u64) -> u64 {
    let rt = cx.rt();
    if !kinds::is_string(s) || string::str_len(s) == 0 || !crate::call::human_fast_paths(rt) {
        return DECLINE;
    }
    // GC points: `s`, `rx` and `flat` live in this frame until the end.
    let flat = flatten(rt, s);
    let Some(shape) = results::array_shape(rt) else {
        return DECLINE;
    };
    let input = input_of(cx, flat);
    let size = len_of(input);
    let mut t = rt.regexp_programs.inner.borrow_mut();
    if results::may_have_in(&t.results, s) {
        let checked = open(cx, &mut t, rx, RegExpUse::Split);
        if checked.is_none_or(|o| o.has(Flags::STICKY)) {
            t.declined = true;
            return DECLINE;
        }
        drop(t);
        // The result of the same split before this one.
        if let Some(a) = results::kept_regexp_split(rt, rx, s) {
            crate::call::fast_hit!(35);
            return a;
        }
        t = rt.regexp_programs.inner.borrow_mut();
    }
    let Some(mut o) = open(cx, &mut t, rx, RegExpUse::Split) else {
        t.declined = true;
        return DECLINE;
    };
    if o.has(Flags::STICKY) {
        t.declined = true;
        return DECLINE;
    }
    let unicode = o.has(Flags::UNICODE.union(Flags::UNICODE_SETS));
    // Steps 16-20: `p` is the end of the last piece, and `q` where the exec of this match began.
    let (mut p, mut q, mut matches) = (0, 0, 0);
    let mut fits = size < MAX_PIECES;
    let whole = fits
        && o.all(cx, input, 0, |regs, all| {
            // A match gives a piece for each register pair.
            if matches == 0 && size * (regs.len() / 2) >= MAX_PIECES {
                fits = false;
                return None;
            }
            // Unicode mode starts a search inside a surrogate pair at the pair: never move q back.
            let at = (regs[0] as usize).max(q);
            if at >= size {
                // Not a match of the steps: `last` keeps the one before it.
                return None;
            }
            matches += 1;
            let e = (regs[1] as usize).min(size);
            q = if e == p {
                advance(input, at, unicode)
            } else {
                all.spans.push((p as u32, at as u32));
                for &[from, to] in &regs.as_chunks::<2>().0[1..] {
                    let out = from < 0 || to < 0;
                    let span = (from as u32, to as u32);
                    all.spans.push(if out { (NO_SPAN, NO_SPAN) } else { span });
                }
                p = e;
                e
            };
            core::mem::swap(regs, &mut all.last);
            (q < size).then_some(q)
        });
    if !whole || !fits {
        t.declined = true;
        return DECLINE;
    }
    crate::call::fast_hit!(17);
    crate::call::fast_hit!(35);
    if matches > 0 {
        o.note_last(rt, s);
    }
    o.all.spans.push((p as u32, size as u32));
    let spans = core::mem::take(&mut o.all.spans);
    drop(t);
    // GC points: `flat`, `shape` and `a` live in this frame.
    let a = pieces(cx, flat, shape, spans);
    results::keep_regexp_split(rt, rx, s, a, matches > 0);
    spend(cx, 1 + matches);
    core::hint::black_box((&flat, &rx, &s));
    a
}

/// A new Array of the shape `shape` ([`results::array_shape`]) with the pieces `spans` of the flat
/// string `flat` ([`NO_SPAN`]: undefined). The buffer goes back to the table. GC point: `flat` and
/// `shape` live in the frame of the caller.
#[inline(always)]
fn pieces(cx: &Cx, flat: u64, shape: u64, spans: Vec<(u32, u32)>) -> u64 {
    let (rt, n) = (cx.rt(), spans.len());
    let text = match input_of(cx, flat) {
        Input::Latin1(b) => b,
        Input::Utf16(_) => &[],
    };
    let e = object::new_list(rt, n, UNDEFINED);
    for (i, &(from, to)) in spans.iter().enumerate() {
        if from != NO_SPAN {
            // GC point: `e`, which holds the strings before it, lives in this frame.
            let v = piece(rt, flat, text, from as usize, to as usize);
            object::wr(&rt.heap, object::cell(e), object::elems::DATA + 8 * i, v);
        }
    }
    crate::call::fast_hit!(34);
    let a = results::new_array(rt, shape, e, n);
    let all = &mut rt.regexp_programs.inner.borrow_mut().all;
    all.spans = spans;
    all.trim();
    a
}
