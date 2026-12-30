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

use super::cells::{self, Cells, Text, slice_parts, text_of};
use super::{
    Compiled, Entry, Facts, Flags, Input, KEPT_REGS, Method, Names, Plain, Poll, Programs,
    RESULT_FIELD0, has_builtin_species, new_match_array, plain_receiver, results, slot, slots_cell,
    slots_get, with_plain,
};
use crate::abi::{NO_SPAN, ObjectClass, RegExpIds, RegExpUse};
use crate::arguments::InitStores;
use crate::atoms::Atom;
use crate::conv::{as_number, to_string};
use crate::frame::{FALSE, NULL, TRUE, UNDEFINED, int32_bits, int32_of};
use crate::interp::Cx;
use crate::kinds;
use crate::leaf::DECLINE;
use crate::object;
use crate::props;
use crate::runtime::{Runtime, val};
use crate::shape;
use crate::string::search::{self, Unit};
use crate::string::{self, JsStr, JsonText, json_quote, strf};
use core::cell::RefMut;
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
use crate::regexp_rx1::Made;

/// RX0 makes no code at the first exec.
#[cfg(any(not(feature = "rx1"), feature = "rx0"))]
struct Made<'a>(&'a super::Program, Input<'a>);

#[cfg(any(not(feature = "rx1"), feature = "rx0"))]
impl<'a> Made<'a> {
    fn of(program: &'a super::Program, input: Input<'a>) -> Option<Made<'a>> {
        Some(Made(program, input))
    }

    fn rejects(&self, _: usize) -> bool {
        false
    }

    fn with(self, scratch: &'a mut super::Scratch) -> Option<Ready<'a>> {
        Some(Ready(self.0, self.1, scratch))
    }
}

#[cfg(any(not(feature = "rx1"), feature = "rx0"))]
struct Ready<'a>(&'a super::Program, Input<'a>, &'a mut super::Scratch);

#[cfg(any(not(feature = "rx1"), feature = "rx0"))]
impl Ready<'_> {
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
/// `u` read builtins only ([`plain_receiver`]), and notes the answer for [`first`]: one question per
/// use, until the entry learns something ([`super::Asked`]). So the first exec of a use runs the steps and
/// fills the entry, the second one asks, and the third one is ready. With a no while user code has
/// another function on the prototype, [`first`] stays off for the use, and `fast_receiver` still sees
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
    if matches!(u, RegExpUse::Split | RegExpUse::MatchAll) {
        // `matchAll` and the constructor ask IsRegExp for a RegExp argument: a data property @@match.
        // (Its value says nothing here: with a no, the constructor still copies the RegExp, and
        // `matchAll` does not look for the g flag.)
        yes &= p.value(Method::Match).is_some();
    }
    p.asked.tried |= bit;
    // The one field of the shape is in the object itself, if it has room for one.
    yes &= shape::capacity(p.object) > 0 && p.ctor != 0;
    if yes && core::ptr::eq(*p.asked.ids.get_or_insert(ids), ids) {
        p.asked.yes |= bit;
        p.asked.index_at = object::obj::FIXED + 8 * object::slot_obj::FIXED;
    }
}

/// Whether the steps of the use `u` still read the builtins that [`learn`] saw, for a receiver of
/// the shape [`Plain::object`] in the realm of `p`.
#[inline(always)]
pub(super) fn uses_builtins(rt: &Runtime, p: &Plain, u: RegExpUse) -> bool {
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
        RegExpUse::Exec | RegExpUse::Test => true,
        RegExpUse::Search => p.is_known(Method::Search),
        RegExpUse::Match => p.is_known(Method::Match) && p.is_armed(),
        RegExpUse::Replace => p.is_known(Method::Replace) && p.is_armed(),
        RegExpUse::Split | RegExpUse::MatchAll => {
            let method = if u == RegExpUse::Split {
                Method::Split
            } else {
                Method::MatchAll
            };
            p.is_known(method)
                && p.is_armed()
                && p.value(Method::Constructor) == Some(p.ctor)
                && (p.asked.ids).is_some_and(|ids| has_builtin_species(rt, p.ctor, ids))
        }
    }
}

/// The flat form of the string `s`. GC point: `s` lives in the frame of the caller.
#[inline(always)]
fn flatten(rt: &Runtime, s: u64) -> u64 {
    if string::is_seq(s) || slice_parts(s).is_some() {
        s
    } else {
        string::flatten_rt(rt, s)
    }
}

/// The text of the flat string `flat`.
#[inline(always)]
fn input_of(cx: &Cx, flat: u64) -> Input<'_> {
    match text_of(cx.rt(), flat) {
        Text::Latin1(_, b) => Input::Latin1(b),
        Text::Utf16(_, u) => Input::Utf16(u),
        Text::Not => unreachable!("a string that is not flat"),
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

/// A receiver that passed the checks ([`look`]).
#[derive(Clone, Copy)]
pub(super) struct Seen {
    /// The place of its program in [`Programs::entries`].
    entry: u32,
    /// [`Facts::bits`].
    bits: u32,
    /// Not below 0.
    pub(super) last_index: i32,
}

impl Seen {
    #[inline(always)]
    pub(super) fn has(self, f: Flags) -> bool {
        self.bits & u32::from(f.bits()) != 0
    }
}

/// The checks of the use `u` for the receiver `rx`, any Value. Not a GC point; no JS.
#[inline(always)]
pub(super) fn look(
    cx: &Cx,
    plain: &Plain,
    entries: &[Entry],
    rx: u64,
    u: RegExpUse,
) -> Option<Seen> {
    // First: a sweep can leave [`Plain::object`] 0, which is the shape id of each string too. It takes
    // the answers back then, so with a yes there is a shape.
    if plain.asked.yes & (1 << u as u8) == 0 {
        return None;
    }
    debug_assert_ne!(plain.object, 0);
    // The shape says that the kind is SLOT_OBJECT, whose every cell has a class.
    // (A shape is its id in the cage of the heap.)
    if !kinds::is_cell_bits(rx)
        // SAFETY: a cell Value that the VM holds is live (crate invariant).
        || unsafe { object::cell(rx).header() }.shape_id().get() != plain.object as u32
        || object::rd_i32(object::cell(rx), object::slot_obj::CLASS) as u16
            != ObjectClass::RegExp.id()
        || plain.realm != cx.realm
        || !uses_builtins(cx.rt(), plain, u)
    {
        return None;
    }
    let slots = slots_cell(rx);
    // (An embedder can make an object of the class with other slots.)
    if slots == UNDEFINED
        || object::rd_i32(object::cell(slots), object::elems::CAPACITY) != slot::COUNT as i32
    {
        return None;
    }
    let last_index = object::rd(object::cell(rx), plain.asked.index_at);
    let matcher = slots_get(slots, slot::MATCHER);
    if matcher == UNDEFINED || !val(last_index).is_int32() || int32_of(last_index) < 0 {
        return None;
    }
    let entry = int32_of(matcher) as u32;
    let Facts { ctor, bits } = entries[entry as usize].facts;
    // A RegExp of this realm that writes the static values. ([`learn`] says yes only with a
    // %RegExp% that is an object, so a 0 is not equal.)
    (ctor == plain.ctor).then_some(Seen {
        entry,
        bits,
        last_index: int32_of(last_index),
    })
}

/// Counts an operation of the use `u` that is done in one step (`all`: with a loop of matches).
#[inline(always)]
pub(super) fn count_hits(u: RegExpUse, all: bool) {
    let _ = (u, all);
    #[cfg(feature = "fastdiff-hits")]
    {
        crate::call::fast_hits::hit(if all { 36 } else { 35 });
        if u != RegExpUse::Exec {
            crate::call::fast_hits::hit(17);
        }
    }
}

/// The use `u` of the receiver `rx` on the string `s`, both any Values: the first exec, which is the
/// only one but for `match` and `replace` with the g flag, and the result. A program asks for a miss
/// most of the time, and the way to it is the same for all uses:
///
/// ```text
/// checks of rx ─> the first units ─> the matcher ─ a match ─> the array | true | the place
///      │               └─ no match can start here ─┐   │        └─ replace, match with g: the rest
///      │                                           └───┴ no match ─> null | false | -1 | s
///      └─ DECLINE: nothing is done, the steps of the builtin run
/// ```
///
/// `with` is the replacement text (a flat String), else not read. `U` is the use ([`use_of`]). GC point:
/// `rx`, `s` and `with` live in the frame of the caller. No JS.
#[inline(always)]
fn once<const U: u8>(cx: &mut Cx, rx: u64, s: u64, with: u64) -> u64 {
    let mut s = s;
    loop {
        match text_of(cx.rt(), s) {
            Text::Latin1(flat, text) => {
                return first::<U>(cx, rx, flat, Input::Latin1(text), with);
            }
            Text::Utf16(flat, text) => return once_wide::<U>(cx, rx, flat, text, with),
            // GC point. What a flat rope points at is no rope, so this ends.
            Text::Not if kinds::is_string(s) => {
                let flat = string::flatten_rt(cx.rt(), s);
                if flat == s {
                    return DECLINE;
                }
                s = flat;
                // The copy takes as much memory as many small steps. So the next poll comes as soon as
                // after them: a collection that waits for a poll runs there, over a clear stack.
                spend(cx, string::str_len(s) >> 6);
            }
            Text::Not => return once_text(cx, rx, s, use_of(U)),
        }
    }
}

/// [`RegExpUse`] as a const parameter.
const fn use_of(u: u8) -> RegExpUse {
    match u {
        EXEC => RegExpUse::Exec,
        TEST => RegExpUse::Test,
        MATCH => RegExpUse::Match,
        REPLACE => RegExpUse::Replace,
        SEARCH => RegExpUse::Search,
        _ => panic!("a use of `once`"),
    }
}

const EXEC: u8 = RegExpUse::Exec as u8;
const TEST: u8 = RegExpUse::Test as u8;
const MATCH: u8 = RegExpUse::Match as u8;
const REPLACE: u8 = RegExpUse::Replace as u8;
const SEARCH: u8 = RegExpUse::Search as u8;

/// [`once`] for the flat UTF-16 string `flat` with the units `text`.
#[inline(never)]
fn once_wide<const U: u8>(cx: &mut Cx, rx: u64, flat: u64, text: &[u16], with: u64) -> u64 {
    first::<U>(cx, rx, flat, Input::Utf16(text), with)
}

/// [`once`] for a Value `s` that is no String: ToString of it is a step of `exec` and `test` only.
#[cold]
#[inline(never)]
fn once_text(cx: &mut Cx, rx: u64, s: u64, u: RegExpUse) -> u64 {
    match u {
        RegExpUse::Exec => with_text_of(cx, s, |cx, s| exec(cx, rx, s, UNDEFINED)),
        RegExpUse::Test => with_text_of(cx, s, |cx, s| test(cx, rx, s, UNDEFINED)),
        _ => DECLINE,
    }
}

/// [`once`] with the text `input` of the flat string `s`.
#[inline(always)]
fn first<const U: u8>(cx: &mut Cx, rx: u64, s: u64, input: Input<'_>, with: u64) -> u64 {
    let u = use_of(U);
    let rt = cx.rt();
    if !crate::call::human_fast_paths(rt) {
        return DECLINE;
    }
    let table = &rt.regexp_programs;
    let mut borrow = table.inner.borrow_mut();
    let Programs {
        glue,
        entries,
        regs,
        declined,
        ..
    } = &mut *borrow;
    let Some(plain) = &mut glue.plain else {
        return DECLINE;
    };
    let Some(seen) = look(cx, plain, entries, rx, u) else {
        // The builtin that runs next does not ask again. (With a String for the pattern it asks for the
        // RegExp that it makes of it.)
        *declined = super::is_regexp(rx);
        return DECLINE;
    };
    // @@match and @@replace with g start at 0. @@search does too, and puts `lastIndex` back.
    let all = matches!(u, RegExpUse::Match | RegExpUse::Replace) && seen.has(Flags::GLOBAL);
    let moves = u != RegExpUse::Search && seen.has(Flags::GLOBAL.union(Flags::STICKY));
    let array = matches!(u, RegExpUse::Exec | RegExpUse::Match) && !all;
    let at = if moves && !all {
        seen.last_index as usize
    } else {
        0
    };
    let entry = &entries[seen.entry as usize];
    let end = 'end: {
        if at > len_of(input) {
            break 'end Ended::NoMatch;
        }
        let Some(compiled) = entry.compiled.as_deref() else {
            break 'end Ended::Other;
        };
        let Some(made) = Made::of(&compiled.program, input) else {
            break 'end Ended::Other;
        };
        // Many execs end here: a tokenizer tries each of its patterns at each place.
        if made.rejects(at) {
            break 'end Ended::NoMatch;
        }
        // A `groups` object can have no shape here (its first match, two groups of one name,
        // too many names); `/d` with named groups also runs the spec steps (`indices.groups`).
        if array
            && seen.bits & Facts::NAMES != 0
            && (entry.groups == 0 || seen.has(Flags::HAS_INDICES))
        {
            break 'end Ended::Other;
        }
        if all && u == RegExpUse::Match && len_of(input) >= MAX_PIECES {
            break 'end Ended::Other;
        }
        let poll = Poll::of(cx);
        let mut scratch = table.scratch.borrow_mut();
        if poll.now() {
            break 'end Ended::Other;
        }
        match made.with(&mut scratch) {
            Some(ready) => ready.exec(at, regs, poll),
            None => Ended::Other,
        }
    };
    match end {
        Ended::Match => {}
        Ended::NoMatch => {
            count_hits(u, all);
            if moves {
                plain.set_last_index(rt, rx, 0);
            }
            return match u {
                RegExpUse::Test => FALSE,
                RegExpUse::Search => int32_bits(-1),
                RegExpUse::Replace => {
                    drop(borrow);
                    spend(cx, 1);
                    s
                }
                _ => NULL,
            };
        }
        Ended::Other => {
            *declined = true;
            return DECLINE;
        }
    }
    if regs.capacity() > KEPT_REGS {
        // (A buffer that is too big to keep.)
        *regs = regs.as_slice().to_vec();
    }
    if u == RegExpUse::Replace {
        if !all {
            // The one match of a text that is not a template, in a short text.
            let (from, to) = (regs[0] as usize, regs[1] as usize);
            let made = match (input, text_of(rt, with)) {
                (Input::Latin1(text), Text::Latin1(_, new)) => replace_one(rt, text, new, from, to),
                (_, Text::Latin1(_, new)) => {
                    replace_one_wide(rt, input, Input::Latin1(new), from, to)
                }
                (_, Text::Utf16(_, new)) => {
                    replace_one_wide(rt, input, Input::Utf16(new), from, to)
                }
                (_, Text::Not) => None,
            };
            if let Some(v) = made {
                count_hits(u, false);
                if moves {
                    plain.set_last_index(rt, rx, regs[1]);
                }
                let ctor = plain.ctor;
                table.legacy.borrow_mut().write(ctor, s, regs);
                drop(borrow);
                spend(cx, 2);
                return v;
            }
        }
        drop(borrow);
        return replace_rest(cx, rx, s, with, seen);
    }
    if all {
        drop(borrow);
        return match_rest(cx, rx, s, seen);
    }
    let named = seen.bits & Facts::NAMES != 0;
    let has_indices = seen.has(Flags::HAS_INDICES);
    let (shape, indices_shapes) = if has_indices {
        (
            plain.match_shapes[1],
            Some((plain.match_shapes[2], plain.match_shapes[3])),
        )
    } else {
        (plain.match_shapes[0], None)
    };
    let groups = entry.groups;
    debug_assert!(
        !array || !named || (groups != 0 && !has_indices),
        "tested before the exec"
    );
    // The first match makes the shape(s): in the steps, with one more exec.
    if array
        && has_indices
        && (shape == 0 || matches!(indices_shapes, Some((is, ps)) if is == 0 || ps == 0))
    {
        *declined = true;
        drop(borrow);
        let _ = super::warm_indices_shapes(rt);
        return DECLINE;
    }
    if array && shape == 0 {
        *declined = true;
        return DECLINE;
    }
    count_hits(u, false);
    if moves {
        plain.set_last_index(rt, rx, regs[1]);
    }
    let ctor = plain.ctor;
    let v = match u {
        RegExpUse::Test => TRUE,
        RegExpUse::Search => int32_bits(regs[0]),
        _ => {
            crate::call::fast_hit!(18);
            let quick = if named {
                None
            } else if let Some((is, ps)) = indices_shapes {
                quick_array_indices(rt, s, input, shape, is, ps, regs)
            } else {
                quick_array(rt, s, input, shape, regs)
            };
            let Some(a) = quick else {
                // The spans leave the table: the array is a GC point, and the weak source borrows it.
                let spans = core::mem::take(regs);
                let groups = (entry.compiled.as_ref())
                    .filter(|_| named)
                    .map(|c| (groups, Rc::clone(&c.names)));
                drop(borrow);
                return slow_array(cx, s, shape, ctor, spans, groups, indices_shapes);
            };
            a
        }
    };
    table.legacy.borrow_mut().write(ctor, s, regs);
    v
}

/// A receiver that passed the checks, and what its loop of matches needs. The table is borrowed: no GC
/// point.
struct Open<'a> {
    plain: &'a mut Plain,
    compiled: &'a Compiled,
    regs: &'a mut Vec<i32>,
    all: &'a mut Buffers,
}

/// The receiver that [`look`] saw, with nothing changed since. Not a GC point; no JS.
#[inline(always)]
fn open(t: &mut Programs, seen: Seen) -> Option<Open<'_>> {
    Some(Open {
        plain: t.glue.plain.as_mut()?,
        compiled: t.entries[seen.entry as usize].compiled.as_deref()?,
        regs: &mut t.regs,
        all: &mut t.all,
    })
}

impl Plain {
    /// Set(R, "lastIndex", 𝔽(i), true) of the RegExp object `rx` with the shape [`Plain::object`]:
    /// writable, as the shape says.
    #[inline(always)]
    fn set_last_index(&mut self, rt: &Runtime, rx: u64, i: i32) {
        crate::call::fast_hit!(16);
        let v = int32_bits(i);
        if !self.asked.index_stored {
            // A representation only widens, so the next int32 needs no look.
            crate::field_rep::before_field_store(rt, self.object, 0, v);
            self.asked.index_stored = true;
        }
        object::wr(&rt.heap, object::cell(rx), self.asked.index_at, v);
    }
}

/// What a loop of matches does with each of them. (A trait, not a closure: [`Open::all`] has two calls,
/// and both are to be inline.)
trait Each {
    /// Takes the registers of a match, and gives the start of the next exec (`None`: no more).
    fn each(&mut self, regs: &mut Vec<i32>, all: &mut Buffers) -> Option<usize>;
}

impl<F: FnMut(&mut Vec<i32>, &mut Buffers) -> Option<usize>> Each for F {
    #[inline(always)]
    fn each(&mut self, regs: &mut Vec<i32>, all: &mut Buffers) -> Option<usize> {
        self(regs, all)
    }
}

impl Open<'_> {
    /// The matches of a loop: the one in [`Programs::regs`], if [`first`] found it (`found`), and
    /// the ones after it; else all from the start of the text on. `each` gets the registers of a match
    /// and says where the next exec starts (`None`: no more). False if the matcher did not end: then
    /// nothing has happened.
    #[inline(always)]
    fn all(&mut self, cx: &Cx, input: Input<'_>, found: bool, each: &mut impl Each) -> bool {
        self.all.spans.clear();
        let mut from = Some(0);
        if found {
            from = each.each(self.regs, self.all);
        }
        let Some(from) = from else { return true };
        let poll = Poll::of(cx);
        let mut scratch = cx.rt().regexp_programs.scratch.borrow_mut();
        let made = Made::of(&self.compiled.program, input);
        let Some(ready) = made.and_then(|m| m.with(&mut scratch)) else {
            return false;
        };
        if poll.now() {
            return false;
        }
        let (all, mut matches, mut stop) = (&mut *self.all, 0u32, false);
        let end = ready.exec_each(from, self.regs, poll, |regs| {
            // The matcher polls in its loops only: many short execs need a poll too.
            matches = matches.wrapping_add(1);
            if matches.is_multiple_of(256) {
                stop = poll.now();
                if stop {
                    return None;
                }
            }
            each.each(regs, all)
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
        legacy.write(self.plain.ctor, s, &mut self.all.last);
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

/// [`advance`] in the flat string `s`, or one that a flat string stands for ([`text_of`]).
pub(super) fn advance_in(rt: &Runtime, s: u64, at: usize, unicode: bool) -> usize {
    match text_of(rt, s) {
        Text::Utf16(_, text) => advance(Input::Utf16(text), at, unicode),
        _ => advance(Input::Latin1(&[]), at, unicode),
    }
}

// ---- one match ------------------------------------------------------------------------------------

/// The array of [`first`] for the match `spans` in the text `text` of `s`, made with no GC
/// ([`Cells`]). `None`: nothing is done.
#[inline(always)]
fn quick_array(rt: &Runtime, s: u64, text: Input<'_>, shape: u64, spans: &[i32]) -> Option<u64> {
    let n = spans.len() / 2;
    let mut cells = Cells::new(rt, n, 3)?;
    let list = cells.list(n);
    for (i, &[from, to]) in spans.as_chunks::<2>().0.iter().enumerate() {
        // A group that took no part has a negative word.
        if from >= 0 && to >= 0 {
            let v = cells.piece(s, text, from as usize, to as usize)?;
            cells.set(list, i, v);
        }
    }
    // RX-RESULT-INLINE, as [`new_match_array`]: `index`, `input` and `groups` are in the object, and
    // `result_shape` widened them.
    Some(cells.array(shape, list, n, [int32_bits(spans[0]), s, UNDEFINED]))
}

/// The `/d` (`hasIndices`) array of [`first`] for the match `spans` in `text` of `s`, built in
/// one TLAB bump ([`Cells::new_with_indices`]). `None`: nothing is done.
#[inline(always)]
fn quick_array_indices(
    rt: &Runtime,
    s: u64,
    text: Input<'_>,
    shape: u64,
    indices_shape: u64,
    pair_shape: u64,
    spans: &[i32],
) -> Option<u64> {
    let n = spans.len() / 2;
    let mut cells = Cells::new_with_indices(rt, n)?;
    let list = cells.list(n);
    for (i, &[from, to]) in spans.as_chunks::<2>().0.iter().enumerate() {
        if from >= 0 && to >= 0 {
            let v = cells.piece(s, text, from as usize, to as usize)?;
            cells.set(list, i, v);
        }
    }
    let idx_list = cells.list(n);
    for (i, &[from, to]) in spans.as_chunks::<2>().0.iter().enumerate() {
        if from >= 0 && to >= 0 {
            let pair = cells.pair(pair_shape, from, to);
            cells.set(idx_list, i, pair);
        }
    }
    let indices = cells.array_more(indices_shape, idx_list, n, [UNDEFINED]);
    Some(cells.array(
        shape,
        list,
        n,
        [int32_bits(spans[0]), s, UNDEFINED, indices],
    ))
}

/// The array of [`first`] for any flat `s`, and the legacy step. GC point: `s`, `shape` and `ctor`
/// live in this frame.
#[inline(never)]
fn slow_array(
    cx: &Cx,
    s: u64,
    shape: u64,
    ctor: u64,
    mut spans: Vec<i32>,
    groups: Option<(u64, Names)>,
    indices_shapes: Option<(u64, u64)>,
) -> u64 {
    let a = new_array(cx, s, shape, &spans, groups, indices_shapes);
    // The legacy step after the array: no JS ran in between.
    let table = &cx.rt().regexp_programs;
    table.legacy.borrow_mut().write(ctor, s, &mut spans);
    table.inner.borrow_mut().regs = spans;
    core::hint::black_box(&ctor);
    a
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
    once::<TEST>(cx, rx, s, UNDEFINED)
}

/// RegExp.prototype.exec ( string ) (§22.2.6.2) with the this value `rx`. As [`test`](test()).
#[inline(never)]
pub(crate) fn exec(cx: &mut Cx, rx: u64, s: u64, _: u64) -> u64 {
    once::<EXEC>(cx, rx, s, UNDEFINED)
}

/// String.prototype.search ( regexp ) (§22.1.3.21) with the this value `s`, for a RegExp. As
/// [`test`](test()). (The forms of the String methods look at the arguments first: a call that they do
/// not know, such as `replace` with a function, ends after a few instructions.)
#[inline(never)]
pub(crate) fn search(cx: &mut Cx, s: u64, rx: u64, _: u64) -> u64 {
    once::<SEARCH>(cx, rx, s, UNDEFINED)
}

/// String.prototype.match ( regexp ) (§22.1.3.13) with the this value `s`, for a RegExp. As
/// [`test`](test()).
#[inline(never)]
pub(crate) fn match_(cx: &mut Cx, s: u64, rx: u64, _: u64) -> u64 {
    once::<MATCH>(cx, rx, s, UNDEFINED)
}

/// The most groups of [`new_array`], group 0 counted.
const FEW: usize = 16;

/// The result array of the match `spans` (2 words per group) in the flat string `s`, with the shape
/// `shape`: [`new_match_array`] with each cell filled in one go. The strings are made first, and live
/// in this frame until the elements cell has them. GC point: `s` and `shape` live in the frame of the
/// caller too.
#[inline(always)]
fn new_array(
    cx: &Cx,
    s: u64,
    shape: u64,
    spans: &[i32],
    groups: Option<(u64, Names)>,
    indices_shapes: Option<(u64, u64)>,
) -> u64 {
    debug_assert!(
        groups.is_none() || indices_shapes.is_none(),
        "/d with named groups declines before matching"
    );
    let (rt, n) = (cx.rt(), spans.len() / 2);
    let index = int32_bits(spans[0]);
    if n > FEW {
        let indices = indices_shapes.map(|(is, ps)| super::new_indices_array(rt, spans, is, ps));
        let a = new_match_array(rt, s, shape, spans, index, indices);
        if let Some((gs, names)) = groups {
            // GC point: `a` lives in this frame, and holds the strings.
            let list = object::rd(object::cell(a), object::obj::ELEMENTS);
            let g = groups_object(rt, gs, &names, |i| object::list_get(list, i));
            crate::field_rep::before_field_store(rt, shape, 2, g);
            object::wr(&rt.heap, object::cell(a), RESULT_FIELD0 + 16, g);
        }
        return a;
    }
    let text = match string::view_seq_first(cx, s) {
        JsStr::Latin1(b) => b,
        JsStr::Utf16(_) => &[],
    };
    let mut strings = [UNDEFINED; FEW];
    for (v, &[from, to]) in strings.iter_mut().zip(spans.as_chunks::<2>().0) {
        // A group that took no part has a negative word.
        if from >= 0 && to >= 0 {
            // GC point: the strings before it live in this frame.
            *v = piece(rt, s, text, from as usize, to as usize);
        }
    }
    let mut named = UNDEFINED;
    if let Some((gs, ref names)) = groups {
        // GC point: the strings live in this frame, and then `named` too.
        named = groups_object(rt, gs, names, |i| strings[i]);
        crate::field_rep::before_field_store(rt, shape, 2, named);
    }
    let indices = indices_shapes.map(|(is, ps)| super::new_indices_array(rt, spans, is, ps));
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
    // RX-RESULT-INLINE, as [`new_match_array`]: `index`, `input`, `groups` (and `indices` with
    // `/d`) are in the object, and `result_shape` widened them.
    debug_assert_eq!(usize::from(shape::capacity(shape)), shape::count(shape));
    for (i, v) in [index, s, named].into_iter().enumerate() {
        debug_assert!(crate::field_rep::fits(shape::details_at(shape, i).rep(), v));
        put.init(a, RESULT_FIELD0 + 8 * i, v);
    }
    if let Some(ix) = indices {
        debug_assert!(crate::field_rep::fits(
            shape::details_at(shape, 3).rep(),
            ix
        ));
        put.init(a, RESULT_FIELD0 + 24, ix);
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
        let short = kinds::cell_kind(with) == kinds::SEQ_LATIN1.get()
            && string::str_len(with) <= MAX_TEMPLATE;
        match if short {
            Some(with)
        } else {
            long_template(cx, with)
        } {
            Some(with) => replace_matches(cx, what, s, with),
            None => DECLINE,
        }
    } else if kinds::is_string(what) {
        replace_text(cx, s, what, with)
    } else {
        DECLINE
    }
}

/// [`replace`] for a RegExp. (A function of its own: a call with a function ends in [`replace`] after a
/// few instructions.)
#[inline(never)]
fn replace_matches(cx: &mut Cx, rx: u64, s: u64, with: u64) -> u64 {
    once::<REPLACE>(cx, rx, s, with)
}

/// The flat form of the replacement text `with` of [`replace_matches`]. `None`: a template that only
/// the steps take ([`Replacing::new`]), known before the matcher runs. GC point: the strings of the
/// caller live in its frame.
#[inline(never)]
fn long_template(cx: &Cx, with: u64) -> Option<u64> {
    let with = flatten(cx.rt(), with);
    let fits = match input_of(cx, with) {
        Input::Latin1(b) => b.len() <= MAX_TEMPLATE || !b.contains(&b'$'),
        Input::Utf16(u) => !u.contains(&u16::from(b'$')),
    };
    if !fits {
        cx.rt().regexp_programs.inner.borrow_mut().declined = true;
    }
    fits.then_some(with)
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
            return string::new_latin1_with(rt, length, |out| {
                self.write(text, new, spans, end, out);
            });
        }
        if out.is_none() && self.has_wide(spans, end) {
            return string::new_utf16_with(rt, length, |out| self.write_wide(spans, end, out));
        }
        self.long_string(rt, out.unwrap_or_default(), last, spans, end)
    }

    /// True if a unit of the pieces is above U+00FF.
    fn has_wide(self, spans: &[(u32, u32)], end: usize) -> bool {
        let mut wide = false;
        self.each_piece(spans, end, |p| {
            if let Input::Utf16(u) = p {
                wide = wide || string::any_wide(u);
            }
        });
        wide
    }

    /// Writes the pieces, which have the length of `out`.
    #[inline(always)]
    fn write_wide(self, spans: &[(u32, u32)], end: usize, mut out: &mut [u16]) {
        self.each_piece(spans, end, |p| {
            let (to, rest) = core::mem::take(&mut out).split_at_mut(len_of(p));
            match p {
                Input::Latin1(b) => to.iter_mut().zip(b).for_each(|(t, &c)| *t = c.into()),
                Input::Utf16(u) => to.copy_from_slice(u),
            }
            out = rest;
        });
    }

    /// [`Splice::string`] with no GC ([`Cells`]), for a short result with no part in an `out`. `None`:
    /// nothing is done.
    #[inline(always)]
    fn quick_string(
        self,
        rt: &Runtime,
        spans: &[(u32, u32)],
        end: usize,
        length: usize,
    ) -> Option<u64> {
        if length == 0 {
            return None;
        }
        match (self.text, self.new) {
            (Input::Latin1(text), Input::Latin1(new)) => {
                cells::latin1(rt, length, |out| self.write(text, new, spans, end, out))
            }
            _ => self.quick_wide(rt, spans, end, length),
        }
    }

    /// [`Splice::quick_string`] when a text is UTF-16.
    #[inline(never)]
    fn quick_wide(
        self,
        rt: &Runtime,
        spans: &[(u32, u32)],
        end: usize,
        length: usize,
    ) -> Option<u64> {
        if length == 0 || length > cells::MAX_TEXT {
            return None;
        }
        // A result that fits Latin-1 is stored so.
        if !self.has_wide(spans, end) {
            return cells::latin1(rt, length, |mut out| {
                self.each_piece(spans, end, |p| {
                    let (to, rest) = core::mem::take(&mut out).split_at_mut(len_of(p));
                    match p {
                        Input::Latin1(b) => copy(to, b),
                        Input::Utf16(u) => to.iter_mut().zip(u).for_each(|(t, &c)| *t = c as u8),
                    }
                    out = rest;
                });
            });
        }
        cells::utf16(rt, length, |out| self.write_wide(spans, end, out))
    }

    /// Gives `put` the pieces of the result: those of `spans`, and the text from `end` on.
    #[inline(always)]
    fn each_piece(self, spans: &[(u32, u32)], end: usize, mut put: impl FnMut(Input<'a>)) {
        let part = |of: Input<'a>, from: usize, to: usize| match of {
            Input::Latin1(b) => Input::Latin1(&b[from..to]),
            Input::Utf16(u) => Input::Utf16(&u[from..to]),
        };
        if self.template {
            for &(from, to) in spans {
                let of_new = from & OF_NEW != 0;
                let of = if of_new { self.new } else { self.text };
                put(part(of, (from & !OF_NEW) as usize, to as usize));
            }
        } else {
            let mut last = 0;
            for &(from, to) in spans {
                put(part(self.text, last, from as usize));
                put(self.new);
                last = to as usize;
            }
        }
        put(part(self.text, end, len_of(self.text)));
    }

    /// Writes the pieces of `spans`, and the text from `end` on, to `out`, which has just the room.
    /// `text` and `new` are the two texts.
    #[inline(always)]
    fn write(self, text: &[u8], new: &[u8], spans: &[(u32, u32)], end: usize, out: &mut [u8]) {
        let mut out = out;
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

/// `text` with `new` for the units from `from` to `to`, made with no GC ([`cells::latin1`]). `None`:
/// nothing is done, since the result is empty or long, or `new` has a `$`.
#[inline(always)]
fn replace_one(rt: &Runtime, text: &[u8], new: &[u8], from: usize, to: usize) -> Option<u64> {
    let (head, tail) = (text.get(..from)?, text.get(to..)?);
    let length = head.len() + new.len() + tail.len();
    if length == 0 || length > cells::MAX_TEXT || new.contains(&b'$') {
        return None;
    }
    cells::latin1(rt, length, |out| {
        let (a, out) = out.split_at_mut(head.len());
        let (b, c) = out.split_at_mut(new.len());
        copy(a, head);
        copy(b, new);
        copy(c, tail);
    })
}

/// As [`replace_one`], when a text is UTF-16.
#[inline(never)]
fn replace_one_wide(
    rt: &Runtime,
    text: Input<'_>,
    new: Input<'_>,
    from: usize,
    to: usize,
) -> Option<u64> {
    let splice = Splice::new(text, new).filter(|s| !s.template)?;
    let length = from + len_of(new) + (len_of(text) - to);
    splice.quick_wide(rt, &[(from as u32, to as u32)], to, length)
}

/// [`replace`] for the RegExp object `rx` (§22.2.6.11) from the first match on, which [`first`]
/// found: its registers are in the table. GC point: the cells live in this frame.
#[inline(never)]
fn replace_rest(cx: &mut Cx, rx: u64, s: u64, with: u64, seen: Seen) -> u64 {
    // GC points: the strings, which are flat, live in this frame until the end.
    let (made, work) = match (input_of(cx, s), input_of(cx, with)) {
        // Most texts: a body that is made for Latin-1 alone.
        (Input::Latin1(text), Input::Latin1(new)) => {
            replace_in(cx, rx, s, seen, Input::Latin1(text), Input::Latin1(new))
        }
        (text, new) => replace_wide(cx, rx, s, seen, text, new),
    };
    spend(cx, work);
    core::hint::black_box((&s, &with));
    match made {
        Some(v) => v,
        None => {
            cx.rt().regexp_programs.inner.borrow_mut().declined = true;
            DECLINE
        }
    }
}

#[inline(never)]
fn replace_wide(
    cx: &Cx,
    rx: u64,
    s: u64,
    seen: Seen,
    text: Input<'_>,
    new: Input<'_>,
) -> (Option<u64>, usize) {
    replace_in(cx, rx, s, seen, text, new)
}

/// The matches of [`replace_in`] so far. One value, so that the matcher's loop has one pointer to it.
struct Replacing<'t, 'n> {
    splice: Splice<'t>,
    names: &'n [Option<Box<[u16]>>],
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

impl<'t, 'n> Replacing<'t, 'n> {
    /// No match yet, for the replacement text `new`. `None`: a template for the steps.
    #[inline(always)]
    fn new(
        text: Input<'t>,
        new: Input<'t>,
        names: &'n [Option<Box<[u16]>>],
        seen: Seen,
    ) -> Option<Replacing<'t, 'n>> {
        let splice = Splice::new(text, new)?;
        if splice.template && len_of(new) > MAX_TEMPLATE {
            return None;
        }
        Some(Replacing {
            splice,
            names,
            global: seen.has(Flags::GLOBAL),
            unicode: seen.has(Flags::UNICODE.union(Flags::UNICODE_SETS)),
            fits: true,
            end: 0,
            length: 0,
            matches: 0,
            out: None,
            last: 0,
            put: 0,
        })
    }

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

impl Each for Replacing<'_, '_> {
    #[inline(always)]
    fn each(&mut self, regs: &mut Vec<i32>, all: &mut Buffers) -> Option<usize> {
        self.add(regs, all)
    }
}

/// [`replace_rest`] with the two texts, whose strings live in the frame of the caller: the result
/// (`None`: the steps of the builtin run) and the work for [`spend`]. GC point after the last match.
#[inline(always)]
fn replace_in(
    cx: &Cx,
    rx: u64,
    s: u64,
    seen: Seen,
    text: Input<'_>,
    new: Input<'_>,
) -> (Option<u64>, usize) {
    let (rt, size) = (cx.rt(), len_of(text));
    let table = &rt.regexp_programs;
    let mut t = table.inner.borrow_mut();
    let Some(mut o) = open(&mut t, seen) else {
        return (None, 0);
    };
    let names: &[_] = &o.compiled.names;
    let r = Replacing::new(text, new, names, seen);
    debug_assert!(r.is_some(), "a template for the steps: `long_template`");
    let Some(mut r) = r else {
        return (None, 0);
    };
    let whole = o.all(cx, text, true, &mut r);
    let (length, end) = (r.length + size - r.end as usize, r.end);
    if !whole || !r.fits || length > string::MAX_STRING_LENGTH {
        o.all.trim();
        return (None, 0);
    }
    count_hits(RegExpUse::Replace, seen.has(Flags::GLOBAL));
    if seen.has(Flags::GLOBAL) {
        // The loop of the steps starts with a Set of 0, and its last exec finds nothing.
        if seen.last_index != 0 {
            o.plain.set_last_index(rt, rx, 0);
        }
    } else if seen.has(Flags::STICKY) {
        o.plain.set_last_index(rt, rx, end);
    }
    // (The names are in the table.)
    let Replacing {
        splice,
        out,
        last,
        matches,
        ..
    } = r;
    o.note_last(rt, s);
    let (end, work) = (end as usize, 1 + matches + (length >> 9));
    if out.is_none()
        && let Some(v) = splice.quick_string(rt, &o.all.spans, end, length)
    {
        crate::call::fast_hit!(34);
        o.all.trim();
        return (Some(v), work);
    }
    let spans = core::mem::take(&mut o.all.spans);
    drop(t);
    // GC point.
    let made = splice.string(rt, out, last, &spans, end, length);
    let all = &mut table.inner.borrow_mut().all;
    all.spans = spans;
    all.trim();
    (Some(made), work)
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

/// The matches of [`match_rest`]: a span each.
struct Matched<'t> {
    input: Input<'t>,
    unicode: bool,
}

impl Each for Matched<'_> {
    #[inline(always)]
    fn each(&mut self, regs: &mut Vec<i32>, all: &mut Buffers) -> Option<usize> {
        let (from, to) = (regs[0] as u32, regs[1] as u32);
        all.spans.push((from, to));
        core::mem::swap(regs, &mut all.last);
        let mut next = to as usize;
        if from == to {
            next = advance(self.input, next, self.unicode);
        }
        (next <= len_of(self.input)).then_some(next)
    }
}

/// [`match_`] with the g flag (§22.2.6.8 step 7) from the first match on, as [`replace_rest`]: the
/// Array of all matched texts.
#[inline(never)]
fn match_rest(cx: &mut Cx, rx: u64, s: u64, seen: Seen) -> u64 {
    let rt = cx.rt();
    // GC points: `rx` and `s` live in this frame until the end.
    let Some(shape) = results::array_shape(rt) else {
        return DECLINE;
    };
    let input = input_of(cx, s);
    debug_assert!(len_of(input) < MAX_PIECES, "`first` tested it");
    let mut t = rt.regexp_programs.inner.borrow_mut();
    let Some(mut o) = open(&mut t, seen) else {
        return DECLINE;
    };
    let unicode = seen.has(Flags::UNICODE.union(Flags::UNICODE_SETS));
    let whole = o.all(cx, input, true, &mut Matched { input, unicode });
    if !whole {
        t.declined = true;
        return DECLINE;
    }
    count_hits(RegExpUse::Match, true);
    if seen.last_index != 0 {
        o.plain.set_last_index(rt, rx, 0);
    }
    let n = o.all.spans.len();
    o.note_last(rt, s);
    // GC point: `s` and `shape` live in this frame.
    let a = pieces(cx, t, s, shape);
    spend(cx, 1 + n);
    core::hint::black_box((&s, &rx));
    a
}

/// String.prototype.split ( separator, limit ) (§22.1.3.23) with the this value `s` and no limit, for
/// a RegExp or a String. As [`test`](test()).
#[inline(never)]
pub(crate) fn split(cx: &mut Cx, s: u64, by: u64, _: u64) -> u64 {
    if super::is_regexp(by) {
        split_matches::<false>(cx, s, by, usize::MAX)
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
    let table = &rt.regexp_programs.inner;
    let mut spans = core::mem::take(&mut table.borrow_mut().all.spans);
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
    let mut t = table.borrow_mut();
    t.all.spans = spans;
    // GC points: `flat`, `shape` and `a` live in this frame.
    let a = pieces(cx, t, flat, shape);
    results::keep_split(rt, s, by, a);
    spend(cx, n + (size >> 8));
    core::hint::black_box((&flat, &by, &s));
    a
}

/// [`split`] for the RegExp object `by` with a `limit` of 1 or more.
#[inline(never)]
pub(crate) fn split_up_to(cx: &mut Cx, s: u64, by: u64, limit: u32) -> u64 {
    split_matches::<true>(cx, s, by, limit as usize)
}

/// [`split`] by a RegExp with no y flag: §22.2.6.14 with `rx` itself as the splitter, which has the
/// same matches. `LIMITED`: at most `limit` pieces.
#[inline(never)]
fn split_matches<const LIMITED: bool>(cx: &mut Cx, s: u64, rx: u64, limit: usize) -> u64 {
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
    let seen = (t.glue.plain.as_ref())
        .and_then(|p| look(cx, p, &t.entries, rx, RegExpUse::Split))
        .filter(|seen| !seen.has(Flags::STICKY));
    let Some(seen) = seen else {
        t.declined = true;
        return DECLINE;
    };
    if !LIMITED && results::may_have_in(&t.results, s) {
        drop(t);
        // The result of the same split before this one.
        if let Some(a) = results::kept_regexp_split(rt, rx, s) {
            crate::call::fast_hit!(35);
            return a;
        }
        t = rt.regexp_programs.inner.borrow_mut();
    }
    let Some(mut o) = open(&mut t, seen) else {
        return DECLINE;
    };
    let unicode = seen.has(Flags::UNICODE.union(Flags::UNICODE_SETS));
    // Steps 16-20: `p` is the end of the last piece, and `q` where the exec of this match began.
    let (mut p, mut q, mut matches) = (0, 0, 0);
    let (mut fits, mut full) = (size < MAX_PIECES, false);
    let whole = fits
        && o.all(
            cx,
            input,
            false,
            &mut |regs: &mut Vec<i32>, all: &mut Buffers| {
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
                // The steps count after each piece, and the match of the last one is the last exec.
                if LIMITED && all.spans.len() >= limit {
                    all.spans.truncate(limit);
                    full = true;
                    return None;
                }
                (q < size).then_some(q)
            },
        );
    if !whole || !fits {
        t.declined = true;
        return DECLINE;
    }
    count_hits(RegExpUse::Split, false);
    if matches > 0 {
        o.note_last(rt, s);
    }
    if !full {
        o.all.spans.push((p as u32, size as u32));
    }
    // GC points: `flat`, `shape` and `a` live in this frame.
    let a = pieces(cx, t, flat, shape);
    if !LIMITED {
        results::keep_regexp_split(rt, rx, s, a, matches > 0);
    }
    spend(cx, 1 + matches);
    core::hint::black_box((&flat, &rx, &s));
    a
}

/// A new Array of the shape `shape` ([`results::array_shape`]) with the pieces [`Buffers::spans`] of
/// the flat string `flat` ([`NO_SPAN`]: undefined). `t` is the table. GC point: `flat` and `shape`
/// live in the frame of the caller.
#[inline(always)]
fn pieces(cx: &Cx, mut t: RefMut<'_, Programs>, flat: u64, shape: u64) -> u64 {
    crate::call::fast_hit!(34);
    if let Some(a) = quick_pieces(cx.rt(), flat, input_of(cx, flat), shape, &t.all.spans) {
        t.all.trim();
        return a;
    }
    let spans = core::mem::take(&mut t.all.spans);
    drop(t);
    slow_pieces(cx, flat, shape, spans)
}

/// [`pieces`] of the text `text` of `flat`, made with no GC ([`Cells`]). `None`: nothing is done.
#[inline(always)]
fn quick_pieces(
    rt: &Runtime,
    flat: u64,
    text: Input<'_>,
    shape: u64,
    spans: &[(u32, u32)],
) -> Option<u64> {
    let n = spans.len();
    let mut cells = Cells::new(rt, n, 0)?;
    let list = cells.list(n);
    for (i, &(from, to)) in spans.iter().enumerate() {
        if from != NO_SPAN {
            let v = cells.piece(flat, text, from as usize, to as usize)?;
            cells.set(list, i, v);
        }
    }
    Some(cells.array(shape, list, n, []))
}

/// [`pieces`] with any text. The buffer goes back to the table. GC point: `flat` and `shape` live in
/// the frame of the caller.
#[inline(never)]
fn slow_pieces(cx: &Cx, flat: u64, shape: u64, spans: Vec<(u32, u32)>) -> u64 {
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
    let a = results::new_array(rt, shape, e, n);
    let all = &mut rt.regexp_programs.inner.borrow_mut().all;
    all.spans = spans;
    all.trim();
    core::hint::black_box((&flat, &shape));
    a
}
