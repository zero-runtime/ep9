//! The RegExp operations with no property step (FASTDIFF rows `regexp-direct` and
//! `regexp-batch`).
//!
//! ```text
//! rx.test(s), rx.exec(s), s.match(rx), s.search(rx), s.split(rx), s.replace(rx, text)
//!     │           Cx::regexp_test_direct, .._exec_direct, .._replace_direct, .._split_direct (with a
//!     │           limit), .._match_all_direct, .._next_direct (a step of its iterator): all in one
//!     │           call, for a RegExp whose code is made. None: nothing is done, go on. (A call
//!     │           instruction tried this before the builtin runs: `leaves.rs`.)
//! s.match(rx), rx.exec(s), ...
//!   Cx::regexp_fast(rx, use) ── None ──> the spec steps (symbols.rs, proto.rs, iter.rs)
//!     │ Some(flags, lastIndex): each Get and Call of the operation up to the next user code
//!     │ gives the builtin value and runs no JS
//!     ├─ one match     Cx::regexp_exec_last: the spans stay in the VM
//!     ├─ /g            Cx::regexp_exec_batch: up to 64 matches in one call
//!     ├─ the results   Cx::regexp_last_array, Cx::push_substrings, Cx::string_splice
//!     └─ kept results  Cx::regexp_kept_matches, Cx::regexp_split_kept: a constant text again
//! ```
//!
//! User code can run at one place inside these operations: the replace function of @@replace,
//! which the spec calls after the last match was found (§22.2.6.11 step 15). ToString of an
//! argument runs before: the callers ask [`ask`] again after it.
//!
//! An operation that finds out late that it does not fit (a pattern with names, more than
//! [`MAX_SPAN_BYTES`] of matches for a replace function, a result near the length limit) returns
//! `None` before any user code ran, and the caller runs the spec steps from the start: they set
//! `lastIndex` and the Annex B static values again, so the first try cannot be seen.

use core::cell::Cell;

use ep9_vm::internals::count_regexp_hit;
use ep9_vm::{
    BatchEnd, Cx, IntrinsicId, JsObject, JsResult, JsString, LastMatch, Local, MatchBatch,
    MatchRecord, NO_SPAN, ObjectClass, RegExpFast, RegExpIds, RegExpUse, WellKnownSymbol,
};

use super::exec::{self, advance_string_index, flag, number, set_last_index, slot, substring};
use super::symbols::{self, FLAG_GETTERS, ReplaceTemplate};
use super::{MODULE, def};

/// The builtins that `Cx::regexp_fast` compares with.
static IDS: RegExpIds = RegExpIds {
    exec: MODULE.id(def::EXEC),
    flags: FLAG_GETTERS,
    species: MODULE.id(def::SPECIES),
    match_: MODULE.id(def::MATCH),
    match_all: MODULE.id(def::MATCH_ALL),
    replace: MODULE.id(def::REPLACE),
    search: MODULE.id(def::SEARCH),
    split: MODULE.id(def::SPLIT),
};

/// The most matches of one batch (`Cx::regexp_exec_batch`), and of one call that makes pieces.
const CHUNK: usize = 64;

/// The most memory for the spans of all matches of a replace with a function: 8 M matches with no
/// group. More of them take the spec steps, which hold a string and a record per match.
const MAX_SPAN_BYTES: usize = 64 << 20;

/// The longest string (code units): `crate::string`'s `MAX_LENGTH` (2^29 - 24).
const MAX_STRING_UNITS: usize = (1 << 29) - 24;

/// Whether the operation `u` on `rx` can run here, and then the flags and `lastIndex` of `rx`
/// (`Cx::regexp_fast`). The answer holds until user code runs.
#[inline]
pub(crate) fn ask<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s, JsObject>,
    u: RegExpUse,
) -> Option<RegExpFast> {
    cx.regexp_fast(rx, &IDS, u)
}

/// [`ask`] for a String method: also the this value is a String, a Number or a Boolean (ToString(O)
/// runs no JS) and the pattern an Object.
#[inline]
pub(crate) fn ask_for_string<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    pattern: Local<'s>,
    u: RegExpUse,
) -> Option<(Local<'s, JsObject>, Local<'s, JsString>, RegExpFast)> {
    let rx = pattern.as_object()?;
    let s = match this.as_string() {
        Some(s) => s,
        None if this.is_number() || this.is_bool() => cx.to_string(this).ok()?,
        None => return None,
    };
    Some((rx, s, ask(cx, rx, u)?))
}

/// `rx.test(s)` in one VM call (`Cx::regexp_test_direct`), for any two Values. `None`: nothing
/// is done.
#[inline]
pub(crate) fn test_direct<'s>(cx: &mut Cx<'s>, rx: Local<'s>, s: Local<'s>) -> Option<bool> {
    cx.regexp_test_direct(rx, s, &IDS)
}

/// `rx.exec(s)`, `s.match(rx)`, `s.search(rx)` or `s.split(rx)` in one VM call
/// (`Cx::regexp_exec_direct`), for any two Values. `None`: nothing is done.
#[inline]
pub(crate) fn exec_direct<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s>,
    s: Local<'s>,
    u: RegExpUse,
) -> Option<Local<'s>> {
    rx.as_object()?;
    cx.regexp_exec_direct(rx, s, &IDS, u)
}

/// `s.split(rx, limit)` in one VM call (`Cx::regexp_split_direct`), for any three Values. `None`:
/// nothing is done; so for a limit that is not an Int32 above 0.
#[inline]
pub(crate) fn split_direct<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s>,
    s: Local<'s>,
    limit: Local<'s>,
) -> Option<Local<'s>> {
    let limit = u32::try_from(limit.as_int32()?).ok().filter(|&n| n > 0)?;
    rx.as_object()?;
    cx.regexp_split_direct(rx, s, limit, &IDS)
}

/// `s.matchAll(rx)` in one VM call (`Cx::regexp_match_all_direct`), for any two Values: the iterator.
/// `None`: nothing is done.
#[inline]
pub(crate) fn match_all_direct<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s>,
    s: Local<'s>,
) -> Option<Local<'s>> {
    rx.as_object()?;
    cx.regexp_match_all_direct(rx, s, &IDS)
}

/// `next` of a RegExp String Iterator in one VM call (`Cx::regexp_next_direct`), for any Value: the
/// result object. `None`: nothing is done.
#[inline]
pub(super) fn next_direct<'s>(cx: &mut Cx<'s>, it: Local<'s>) -> Option<Local<'s>> {
    cx.regexp_next_direct(it, &IDS)
}

/// `s.replace(rx, with)` in one VM call (`Cx::regexp_replace_direct`), for any three Values. `None`:
/// nothing is done.
#[inline]
pub(crate) fn replace_direct<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s>,
    s: Local<'s>,
    with: Local<'s>,
) -> Option<Local<'s>> {
    rx.as_object()?;
    cx.regexp_replace_direct(rx, s, with, &IDS)
}

/// Whether `lastIndex` takes part in RegExpBuiltinExec: the flags have g or y.
fn moves(f: RegExpFast) -> bool {
    f.flags() & (flag::GLOBAL | flag::STICKY) != 0
}

/// RegExpBuiltinExec ( R, S ) (§22.2.7.2) up to the match: the match, whose spans are in the
/// VM, and the index of the exec.
fn step<'s>(
    cx: &mut Cx<'s>,
    r: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    f: RegExpFast,
) -> JsResult<Option<(LastMatch, usize)>> {
    count_regexp_hit(false);
    let at = if moves(f) { f.last_index() } else { 0 };
    let m = if at > cx.string_len(s) {
        None
    } else {
        cx.regexp_exec_last(r, s, at)?
    };
    if moves(f) {
        set_last_index(cx, r, m.map_or(0, |m| u64::from(m.end)))?;
    }
    Ok(m.map(|m| (m, at)))
}

/// RegExpBuiltinExec ( R, S ) (§22.2.7.2) for patterns with the `d` (`hasIndices`) flag:
/// runs `Cx::regexp_exec` once instead of executing twice through `regexp_exec_last` + fallback.
fn exec_with_indices<'s>(
    cx: &mut Cx<'s>,
    r: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    f: RegExpFast,
) -> JsResult<Option<(Local<'s>, bool)>> {
    count_regexp_hit(false);
    let at = if moves(f) { f.last_index() } else { 0 };
    let m = if at > cx.string_len(s) {
        None
    } else {
        cx.regexp_exec(r, s, at)?
    };
    if moves(f) {
        set_last_index(cx, r, m.as_ref().map_or(0, |m| m.end() as u64))?;
    }
    let Some(m) = m else {
        return Ok(None);
    };
    cx.regexp_note_match(r, s, &m);
    let empty = m.start() == m.end();
    Ok(Some((
        exec::result_array(cx, s, &m, f.flags())?.value(),
        empty,
    )))
}

/// RegExpBuiltinExec ( R, S ) (§22.2.7.2): exec, and @@match without the g flag.
pub(crate) fn exec<'s>(
    cx: &mut Cx<'s>,
    r: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    f: RegExpFast,
) -> JsResult<Local<'s>> {
    if f.flags() & flag::HAS_INDICES != 0 {
        return Ok(match exec_with_indices(cx, r, s, f)? {
            Some((a, _)) => a,
            None => Local::null(),
        });
    }
    match step(cx, r, s, f)? {
        None => Ok(Local::null()),
        Some((_, at)) => result(cx, r, s, f, at),
    }
}

/// The result array of the match that [`step`] found with an exec at `at`.
fn result<'s>(
    cx: &mut Cx<'s>,
    r: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    f: RegExpFast,
    at: usize,
) -> JsResult<Local<'s>> {
    if let Some(a) = cx.regexp_last_array(s)? {
        return Ok(a.value());
    }
    // Fallback when human fast paths are off: the same match again, as a record.
    let m = cx.regexp_exec(r, s, at)?.expect("the match of `step`");
    Ok(exec::result_array(cx, s, &m, f.flags())?.value())
}

/// RegExp.prototype.test ( S ) (§22.2.6.16) after ToString(S).
pub(crate) fn test<'s>(
    cx: &mut Cx<'s>,
    r: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    f: RegExpFast,
) -> JsResult<bool> {
    Ok(step(cx, r, s, f)?.is_some())
}

/// One step of a RegExp String Iterator (§22.2.9.1 step 1.a.i-v): the result array, and whether
/// the matched string is empty; `None` for no match.
pub(crate) fn next_match<'s>(
    cx: &mut Cx<'s>,
    r: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    f: RegExpFast,
) -> JsResult<Option<(Local<'s>, bool)>> {
    if f.flags() & flag::HAS_INDICES != 0 {
        return exec_with_indices(cx, r, s, f);
    }
    match step(cx, r, s, f)? {
        None => Ok(None),
        Some((m, at)) => Ok(Some((result(cx, r, s, f, at)?, m.start == m.end))),
    }
}

/// RegExp.prototype [ %Symbol.search% ] ( string ) (§22.2.6.12) after ToString(string).
pub(crate) fn search<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s, JsObject>,
    s: Local<'s, JsString>,
) -> JsResult<Local<'s>> {
    count_regexp_hit(false);
    // Steps 4-5 set lastIndex to 0, and steps 7-8 set it back after the exec: only an error of
    // the exec shows the 0.
    match cx.regexp_exec_last(rx, s, 0) {
        Ok(m) => Ok(m.map_or(Local::int32(-1), |m| number(u64::from(m.start)))),
        Err(e) => {
            set_last_index(cx, rx, 0)?;
            Err(e)
        }
    }
}

// ---- the global loops ---------------------------------------------------------------------------

thread_local! {
    /// The buffer of the last global loop, for the next one (Rust memory, no Value). A loop
    /// that runs inside a replace function finds it empty and makes its own.
    static BUFFER: Cell<MatchBatch> = const { Cell::new(MatchBatch::new()) };
}

/// Gives the buffer back, unless many groups or a kept result ([`replace_calls`]) made it large.
fn give_back(b: MatchBatch) {
    if b.bytes() <= CHUNK * 17 * size_of::<(i32, i32)>() {
        BUFFER.set(b);
    }
}

/// The matches of the global `rx` (flags `f`) in `s` from code unit `at` on, at most
/// [`CHUNK`]. One
/// interrupt budget unit per match, as the loop of the spec steps takes. On an error
/// `lastIndex` is where the exec that failed began, as that loop leaves it.
fn batch<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    f: RegExpFast,
    at: usize,
    out: &mut MatchBatch,
) -> JsResult<BatchEnd> {
    count_regexp_hit(true);
    let mut end = cx.regexp_exec_batch(rx, s, at, out);
    if let Err(e) = cx.poll_interrupts((out.len() + 1) as u32) {
        end = Err(e);
    }
    if end.is_err() {
        let mut next = at as u64;
        if let Some(last) = out.len().checked_sub(1) {
            let (from, to) = out.whole(last);
            next = to as u64;
            if from == to {
                next = advance_string_index(cx, s, next, unicode(f))?;
            }
        }
        set_last_index(cx, rx, next)?;
    }
    end
}

/// Whether AdvanceStringIndex goes by code point (the flags have u or v).
fn unicode(f: RegExpFast) -> bool {
    f.flags() & (flag::UNICODE | flag::UNICODE_SETS) != 0
}

/// Set(rx, "lastIndex", +0𝔽, true) at the start of a global loop. The loop ends with an exec
/// that finds nothing, which sets it to 0 again, so no other write is needed.
fn start<'s>(cx: &mut Cx<'s>, rx: Local<'s, JsObject>, f: RegExpFast) -> JsResult<()> {
    if f.last_index() != 0 {
        set_last_index(cx, rx, 0)?;
    }
    Ok(())
}

/// The spans of the whole matches of `b`, and the end of the last one. `None` if a match starts
/// before `last`, the end of the match before it.
fn spans(b: &MatchBatch, mut last: usize, out: &mut [(u32, u32); CHUNK]) -> Option<usize> {
    for (i, o) in out[..b.len()].iter_mut().enumerate() {
        let (from, to) = b.whole(i);
        if from < last {
            return None;
        }
        *o = (from as u32, to as u32);
        last = to;
    }
    Some(last)
}

/// RegExp.prototype [ %Symbol.match% ] ( string ) (§22.2.6.8) after ToString(string).
pub(crate) fn match_<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    f: RegExpFast,
) -> JsResult<Local<'s>> {
    if f.flags() & flag::GLOBAL == 0 {
        return exec(cx, rx, s, f);
    }
    start(cx, rx, f)?;
    let mut b = BUFFER.take();
    let mut whole = [(0, 0); CHUNK];
    let mut a = None;
    let mut at = 0;
    loop {
        let end = batch(cx, rx, s, f, at, &mut b)?;
        if !b.is_empty() {
            let a = *a.get_or_insert_with(|| cx.new_array());
            for (i, o) in whole[..b.len()].iter_mut().enumerate() {
                let (from, to) = b.whole(i);
                *o = (from as u32, to as u32);
            }
            cx.push_substrings(a, s, &whole[..b.len()])?;
        }
        match end {
            BatchEnd::Done => break,
            BatchEnd::More(next) => at = next,
        }
    }
    give_back(b);
    Ok(a.map_or(Local::null(), |a| a.value()))
}

// ---- @@replace ----------------------------------------------------------------------------------

/// The spans of one match, for the `$` templates and the replace function.
pub(super) trait Captures {
    /// The number of capture groups.
    fn groups(&self) -> usize;
    /// The span of group `i` (0 = the whole match).
    fn span(&self, cx: &Cx<'_>, i: usize) -> Option<(usize, usize)>;
    /// The record with the group names, for a pattern that has some.
    fn named(&self) -> Option<&MatchRecord> {
        None
    }
}

impl Captures for MatchRecord {
    fn groups(&self) -> usize {
        self.group_count()
    }
    fn span(&self, _: &Cx<'_>, i: usize) -> Option<(usize, usize)> {
        self.get(i)
    }
    fn named(&self) -> Option<&MatchRecord> {
        self.has_group_names().then_some(self)
    }
}

/// The last match of the VM (`Cx::regexp_exec_last`).
impl Captures for LastMatch {
    fn groups(&self) -> usize {
        self.groups as usize
    }
    fn span(&self, cx: &Cx<'_>, i: usize) -> Option<(usize, usize)> {
        cx.regexp_last_span(i)
    }
}

/// One match of a batch.
struct OfBatch<'a>(&'a MatchBatch, usize);

impl Captures for OfBatch<'_> {
    fn groups(&self) -> usize {
        self.0.group_count()
    }
    fn span(&self, _: &Cx<'_>, i: usize) -> Option<(usize, usize)> {
        self.0.get(self.1, i)
    }
}

/// Steps 7-17 of RegExp.prototype [ %Symbol.replace% ] ( string, replaceValue )
/// (§22.2.6.11): `with` is the replace function, or the String of step 6. `None`: the caller
/// runs these steps (module doc).
pub(super) fn replace<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    with: Local<'s>,
    f: RegExpFast,
) -> JsResult<Option<Local<'s>>> {
    // (a String is not callable)
    let template = with.as_string();
    if f.flags() & flag::GLOBAL == 0 {
        replace_first(cx, rx, s, with, template, f)
    } else {
        start(cx, rx, f)?;
        let mut b = BUFFER.take();
        let r = match template {
            Some(t) => replace_template(cx, rx, s, t, f, &mut b),
            None => replace_calls(cx, rx, s, with, f, &mut b),
        };
        give_back(b);
        r
    }
}

/// @@replace without the g flag.
fn replace_first<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    with: Local<'s>,
    template: Option<Local<'s, JsString>>,
    f: RegExpFast,
) -> JsResult<Option<Local<'s>>> {
    count_regexp_hit(false);
    let sticky = f.flags() & flag::STICKY != 0;
    let at = if sticky { f.last_index() } else { 0 };
    let m = if at > cx.string_len(s) {
        None
    } else {
        cx.regexp_exec_last(rx, s, at)?
    };
    let Some(m) = m else {
        if sticky {
            set_last_index(cx, rx, 0)?;
        }
        return Ok(Some(s.value()));
    };
    let mut parts = None;
    if let Some(t) = template {
        let mut t = ReplaceTemplate::new(Some(t), cx.string_len(s), false);
        let bound = t.ensure_bound(cx)?;
        if t.dollar() {
            if m.named || m.start as usize + bound > MAX_STRING_UNITS {
                return Ok(None);
            }
            parts = Some(t);
        }
    } else if m.named {
        return Ok(None);
    }
    if sticky {
        set_last_index(cx, rx, u64::from(m.end))?;
    }
    let with = match (template, parts) {
        (_, Some(mut t)) => {
            let mut out = cx.json_text_begin();
            let mut next = 0;
            let flat = cx.flatten(s)?;
            let len = cx.string_len(s);
            symbols::apply_record_template(cx, rx, flat, len, &m, &mut t, &mut out, &mut next)?;
            symbols::push_flat_slice(cx, &mut out, flat, next, len)?;
            return Ok(Some(cx.json_text_end(out)?.value()));
        }
        (Some(t), None) => t,
        (None, None) => call(cx, with, s, m.groups(), m.start as usize, |cx, i| {
            Ok(match m.span(cx, i) {
                Some((from, to)) => substring(cx, s, from, to)?.value(),
                None => Local::undefined(),
            })
        })?,
    };
    Ok(Some(
        cx.string_splice(s, &[(m.start, m.end)], &[with])?.value(),
    ))
}

/// Global @@replace with a String. The steps run no JS, so each match goes to the result as it
/// is found.
fn replace_template<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    with: Local<'s, JsString>,
    f: RegExpFast,
    b: &mut MatchBatch,
) -> JsResult<Option<Local<'s>>> {
    let mut end = batch(cx, rx, s, f, 0, b)?;
    if b.is_empty() {
        // No match: the result is S.
        return Ok(Some(s.value()));
    }
    let len = cx.string_len(s);
    let mut t = ReplaceTemplate::new(Some(with), len, true);
    let bound = t.ensure_bound(cx)?;
    if t.dollar() {
        if b.named() {
            return Ok(None);
        }
    } else if end == BatchEnd::Done {
        let mut whole = [(0, 0); CHUNK];
        return match spans(b, 0, &mut whole) {
            Some(_) => {
                let r = cx.string_splice(s, &whole[..b.len()], &[with])?;
                Ok(Some(r.value()))
            }
            None => Ok(None),
        };
    }
    let flat = cx.flatten(s)?;
    let mut out = cx.json_text_begin();
    let mut next = 0;
    loop {
        for i in 0..b.len() {
            let gap = b.whole(i).0.saturating_sub(next);
            if out.len().saturating_add(gap).saturating_add(bound) > MAX_STRING_UNITS {
                return Ok(None);
            }
            let m = OfBatch(b, i);
            symbols::apply_record_template(cx, rx, flat, len, &m, &mut t, &mut out, &mut next)?;
        }
        match end {
            BatchEnd::Done => break,
            BatchEnd::More(at) => end = batch(cx, rx, s, f, at, b)?,
        }
    }
    symbols::push_flat_slice(cx, &mut out, flat, next.min(len), len)?;
    Ok(Some(cx.json_text_end(out)?.value()))
}

/// Global @@replace with a function `with`. Step 12 finds all matches first (their spans are in
/// Rust memory), then step 15 calls the function for each. So the calls can change `rx`, its
/// prototype and the static values, but not `s` and not the spans.
fn replace_calls<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    with: Local<'s>,
    f: RegExpFast,
    b: &mut MatchBatch,
) -> JsResult<Option<Local<'s>>> {
    if let Some(texts) = cx.regexp_kept_matches(rx, s, b) {
        count_regexp_hit(true);
        return replace_kept(cx, s, with, b, texts).map(Some);
    }
    let end = batch(cx, rx, s, f, 0, b)?;
    if b.is_empty() {
        return Ok(Some(s.value()));
    }
    let mut whole = [(0, 0); CHUNK];
    let last = spans(b, 0, &mut whole);
    let (Some(last), false) = (last, b.named()) else {
        return Ok(None);
    };
    if let BatchEnd::More(at) = end {
        return replace_many_calls(cx, rx, s, with, f, b, (at, last));
    }
    if let Some(texts) = cx.regexp_keep_matches(rx, s, b) {
        return replace_kept(cx, s, with, b, texts).map(Some);
    }
    // The replacement strings: Locals on the native stack, which the collector scans.
    let mut texts = [s; CHUNK];
    let n = b.len();
    for (i, text) in texts[..n].iter_mut().enumerate() {
        *text = call_match(cx, with, s, b, i)?;
    }
    let r = cx.string_splice(s, &whole[..n], &texts[..n])?;
    Ok(Some(r.value()))
}

/// [`replace_calls`] for more than [`CHUNK`] matches: `b` has the first ones, the next search is at
/// `at`, and `last` is the end of the last match of `b`.
#[inline(never)]
fn replace_many_calls<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    with: Local<'s>,
    f: RegExpFast,
    b: &mut MatchBatch,
    (at, last): (usize, usize),
) -> JsResult<Option<Local<'s>>> {
    let mut all = MatchBatch::new();
    all.append(b);
    let (mut end, mut last) = (BatchEnd::More(at), last);
    while let BatchEnd::More(at) = end {
        end = batch(cx, rx, s, f, at, b)?;
        let Some(next) = in_order(b, last) else {
            return Ok(None);
        };
        last = next;
        all.append(b);
        if all.bytes() > MAX_SPAN_BYTES {
            return Ok(None);
        }
    }
    if let Some(texts) = cx.regexp_keep_matches(rx, s, &all) {
        return replace_kept(cx, s, with, &all, texts).map(Some);
    }
    let r = replace_each(cx, s, &all, |cx, m| call_match(cx, with, s, &all, m))?;
    Ok(Some(r))
}

/// [`call`] for match `m` of `all`, with new strings.
#[inline(always)]
fn call_match<'s>(
    cx: &mut Cx<'s>,
    with: Local<'s>,
    s: Local<'s, JsString>,
    all: &MatchBatch,
    m: usize,
) -> JsResult<Local<'s, JsString>> {
    let whole = all.whole(m);
    call(cx, with, s, all.group_count(), whole.0, |cx, g| {
        let span = if g == 0 { Some(whole) } else { all.get(m, g) };
        Ok(match span {
            Some((from, to)) => substring(cx, s, from, to)?.value(),
            None => Local::undefined(),
        })
    })
}

/// The end of the last match of `b`, if no match starts before the end of the one before it
/// (`last` for the first one).
fn in_order(b: &MatchBatch, mut last: usize) -> Option<usize> {
    for i in 0..b.len() {
        let (from, to) = b.whole(i);
        if from < last {
            return None;
        }
        last = to;
    }
    Some(last)
}

/// [`replace_each`] with the strings of the matches from `texts` (`Cx::regexp_kept_text`).
fn replace_kept<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
    with: Local<'s>,
    all: &MatchBatch,
    texts: Local<'s, ep9_vm::JsArray>,
) -> JsResult<Local<'s>> {
    let groups = all.group_count();
    replace_each(cx, s, all, |cx, m| {
        call(cx, with, s, groups, all.whole(m).0, |cx, g| {
            Ok(cx.regexp_kept_text(texts, groups, m, g))
        })
    })
}

/// Steps 13-17 of @@replace for the matches `all` (one or more, in order) of `s`, where
/// `replacement(m)` is the string for match `m` (steps 15.a-k; it runs user code).
fn replace_each<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsString>,
    all: &MatchBatch,
    mut replacement: impl FnMut(&mut Cx<'s>, usize) -> JsResult<Local<'s, JsString>>,
) -> JsResult<Local<'s>> {
    let mut whole = [(0, 0); CHUNK];
    // The replacement strings: Locals on the native stack, which the collector scans.
    let mut texts = [s; CHUNK];
    let n = all.len();
    if n <= CHUNK {
        cx.poll_interrupt()?;
        for i in 0..n {
            let (start, end) = all.whole(i);
            texts[i] = replacement(cx, i)?;
            whole[i] = (start as u32, end as u32);
        }
        return Ok(cx.string_splice(s, &whole[..n], &texts[..n])?.value());
    }
    let mut out = cx.json_text_begin();
    // The length of the result so far, and the place in `s` after the last match in it.
    let (mut length, mut next) = (0, 0);
    for first in (0..n).step_by(CHUNK) {
        // One budget unit per chunk: a function that is a builtin polls nowhere else.
        cx.poll_interrupt()?;
        let k = CHUNK.min(n - first);
        let from = next;
        for i in 0..k {
            let (start, end) = all.whole(first + i);
            texts[i] = replacement(cx, first + i)?;
            whole[i] = (start as u32, end as u32);
            // Step 15.p at this match: a result that is too long ends here, before the next
            // call, and the texts of a chunk are never longer together than one string.
            length += start - next + cx.string_len(texts[i]);
            if length > MAX_STRING_UNITS {
                return Err(cx.throw_range_error("Invalid string length"));
            }
            next = end;
        }
        cx.regexp_push_spliced(&mut out, s, from, &whole[..k], &texts[..k])?;
    }
    let flat = cx.flatten(s)?;
    symbols::push_flat_slice(cx, &mut out, flat, next, cx.string_len(s))?;
    Ok(cx.json_text_end(out)?.value())
}

/// Step 15.k of @@replace for a match at `position` of a pattern with no names: ? ToString(?
/// Call(f, undefined, « matched, captures..., position, S »)), where `text(g)` is the string of
/// group `g` (0 = matched), or undefined.
#[inline(always)]
fn call<'s>(
    cx: &mut Cx<'s>,
    f: Local<'s>,
    s: Local<'s, JsString>,
    groups: usize,
    position: usize,
    text: impl Fn(&mut Cx<'s>, usize) -> JsResult<Local<'s>>,
) -> JsResult<Local<'s, JsString>> {
    const FIXED: usize = 12;
    let n = groups + 3;
    let position = number(position as u64);
    let r = if n <= FIXED {
        let mut args = [Local::undefined(); FIXED];
        for (i, arg) in args[..=groups].iter_mut().enumerate() {
            *arg = text(cx, i)?;
        }
        args[n - 2] = position;
        args[n - 1] = s.value();
        cx.call(f, Local::undefined(), &args[..n])?
    } else {
        let mut args = cx.args_builder();
        for i in 0..=groups {
            let v = text(cx, i)?;
            args.push(cx, v)?;
        }
        args.push(cx, position)?;
        args.push(cx, s)?;
        cx.call_built(f, Local::undefined(), args)?
    };
    match r.as_string() {
        Some(r) => Ok(r),
        None => cx.to_string(r),
    }
}

// ---- @@split and @@matchAll -----------------------------------------------------------------

/// RegExp.prototype [ %Symbol.split% ] ( string, limit ) (§22.2.6.14) after ToString(string),
/// with no splitter: `rx` itself searches (`symbols::split_with`). `None` if the splitter could
/// differ from it, or ToUint32(limit) could run JS.
pub(crate) fn split<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s, JsObject>,
    s: Local<'s, JsString>,
    limit: Local<'s>,
    f: RegExpFast,
) -> JsResult<Option<Local<'s>>> {
    if f.flags() & flag::STICKY != 0 || !copies(cx, rx) {
        return Ok(None);
    }
    if limit.is_undefined()
        && let Some(a) = cx.regexp_split_kept(rx, s)
    {
        count_regexp_hit(false);
        return Ok(Some(a.value()));
    }
    let r = symbols::split_with(cx, rx, s, unicode(f), limit)?;
    if r.is_some() {
        count_regexp_hit(false);
    }
    Ok(r)
}

/// Whether Construct(%RegExp%, « rx, flags ») copies the pattern of `rx` with no JS run, and the
/// copy updates the Annex B static values as `rx` does: @@match (IsRegExp of the constructor) is
/// an own data property of the prototype, and `rx` has `[[LegacyFeaturesEnabled]]`.
fn copies<'s>(cx: &Cx<'s>, rx: Local<'s, JsObject>) -> bool {
    cx.regexp_legacy_features(rx)
        && cx
            .regexp_symbol_method(rx, WellKnownSymbol::MATCH)
            .is_some()
}

/// Steps 4-8 of RegExp.prototype [ %Symbol.matchAll% ] ( string ) (§22.2.6.9): the matcher, a
/// copy of `rx` made with no lookup. `None` if the steps could run JS.
pub(super) fn matcher<'s>(
    cx: &mut Cx<'s>,
    rx: Local<'s, JsObject>,
    f: RegExpFast,
) -> JsResult<Option<Local<'s, JsObject>>> {
    if !copies(cx, rx) {
        return Ok(None);
    }
    count_regexp_hit(false);
    let source = cx.slot(rx, ObjectClass::RegExp, slot::SOURCE)?;
    let source = source.as_string().expect("[[OriginalSource]] is a string");
    let flags = cx.slot(rx, ObjectClass::RegExp, slot::FLAGS)?;
    let flags = flags.as_string().expect("[[OriginalFlags]] is a string");
    let proto = cx.intrinsic(IntrinsicId::RegExpPrototype);
    let m = cx.regexp_create(proto, source, flags)?;
    if f.last_index() != 0 {
        set_last_index(cx, m, f.last_index() as u64)?;
    }
    Ok(Some(m))
}

/// The pieces of a split, in chunks: `Cx::new_substrings` for the first [`CHUNK`] pieces,
/// `Cx::push_substrings` for each chunk after it.
pub(crate) struct Pieces<'s> {
    s: Local<'s, JsString>,
    /// None until the first chunk is full or [`Pieces::finish`].
    array: Option<Local<'s, ep9_vm::JsArray>>,
    spans: [(u32, u32); CHUNK],
    n: usize,
    /// The pieces that the array can still take (the limit).
    left: usize,
}

impl<'s> Pieces<'s> {
    /// No pieces of `s` yet, and at most `limit` of them (more than 0).
    pub(crate) fn new(s: Local<'s, JsString>, limit: u32) -> Pieces<'s> {
        Pieces {
            s,
            array: None,
            spans: [(0, 0); CHUNK],
            n: 0,
            left: limit as usize,
        }
    }

    /// The next piece, `None` for undefined; true if it was the last one of the limit.
    #[inline]
    pub(crate) fn push(&mut self, cx: &mut Cx<'s>, span: Option<(usize, usize)>) -> JsResult<bool> {
        if self.n == CHUNK {
            self.flush(cx)?;
        }
        self.spans[self.n] = span.map_or((NO_SPAN, NO_SPAN), |(a, b)| (a as u32, b as u32));
        self.n += 1;
        self.left -= 1;
        Ok(self.left == 0)
    }

    /// The pieces of the buffer to the array, after one interrupt budget unit per piece (a loop
    /// over the pieces makes one string per pass and has no back edge).
    fn flush(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s, ep9_vm::JsArray>> {
        for _ in 0..self.n {
            cx.poll_interrupt()?;
        }
        let spans = &self.spans[..self.n];
        let array = match self.array {
            None => cx.new_substrings(self.s, spans)?,
            Some(a) => {
                cx.push_substrings(a, self.s, spans)?;
                a
            }
        };
        self.array = Some(array);
        self.n = 0;
        Ok(array)
    }

    /// The array of all pieces.
    pub(crate) fn finish(mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        Ok(self.flush(cx)?.value())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
    use ep9_heap::HeapConfig;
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

    fn run(src: &'static str, stress: bool) -> Vec<String> {
        let f = move || {
            let unit = ep9_frontend::compile(
                src,
                SourceOpts::script(Strictness::Sloppy),
                CompileOptions::default(),
            )
            .expect("the script compiles");
            let mut iso = Isolate::new(IsolateConfig {
                heap: HeapConfig {
                    gc_stress: u32::from(stress),
                    verify_after_gc: stress,
                    ..HeapConfig::default()
                },
                builtins: Some(&crate::TABLE),
                ..IsolateConfig::default()
            })
            .expect("an isolate");
            iso.register_host_function("print", 1, print);
            OUT.with(|o| o.borrow_mut().clear());
            let r = iso.with_cx_checkpoint(|cx| cx.run_script(unit, "test.js").map(|_| ()));
            assert!(
                r.is_ok(),
                "the script throws: {:?}",
                r.err().map(|e| e.message)
            );
            OUT.with(|o| core::mem::take(&mut *o.borrow_mut()))
        };
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn(f)
            .expect("a thread")
            .join()
            .expect("no panic")
    }

    #[test]
    fn reentrant_json_text_duplicate_named_groups_and_match_all_traps() {
        let src = r#"
// 1. Re-entrant replacer (> CHUNK = 64 matches) touching pooled JsonText via nested replace + JSON.stringify,
//    plus abrupt throw mid-way leaving the pool clean for subsequent calls.
var many = "a,".repeat(80);
var reentrant = many.replace(/a/g, function (m, off) {
    var inner = "x1y2".replace(/\d/g, "<$&>");
    var j = JSON.stringify({ k: inner, n: off });
    return j.length > 0 ? "B" : "?";
});
print(reentrant === "B,".repeat(80));

var caught = false;
try {
    many.replace(/a/g, function (m, off) {
        if (off === 140) {
            "p1q2".replace(/\d/g, "[$&]");
            throw new Error("boom");
        }
        return "C";
    });
} catch (e) {
    caught = e.message === "boom";
}
print(caught, "a1b2".replace(/\d/g, "<$&>"), JSON.stringify({ ok: true }));

// 2. Duplicate named capture groups (ES2025) with and without /d, plus distinct named /d groups.
var dup = /(?<x>a)|(?<x>b)/d;
var m1 = dup.exec("a");
var m2 = dup.exec("b");
print(
    m1.groups.x, m1.indices.groups.x.join(","), Object.getPrototypeOf(m1.groups) === null,
    m2.groups.x, m2.indices.groups.x.join(","), Object.getPrototypeOf(m2.indices.groups) === null
);
var dist = /(?<first>[a-z]+)-(?<num>\d+)/d;
var m3 = dist.exec("abc-42");
print(
    m3.groups.first, m3.groups.num,
    m3.indices.groups.first.join(","), m3.indices.groups.num.join(","),
    Object.getPrototypeOf(m3.groups) === null,
    Object.getPrototypeOf(m3.indices.groups) === null
);

// 3. match_all_direct spec traps: warm up direct path, then test non-global, object arg,
//    mutated lastIndex accessor, mutated exec, and mutated Symbol.matchAll.
var rx = /\d+/g;
for (var i = 0; i < 4; i++) {
    [...rx[Symbol.matchAll]("1 22 333")];
}
print([...rx[Symbol.matchAll]("1 22 333")].map(m => m[0]).join(","));
var nonGlobal = /\d+/;
print([...nonGlobal[Symbol.matchAll]("1 22")].map(m => m[0]).join(","));
var log = [];
var argObj = { toString() { log.push("toString"); return "9 8"; } };
print([...rx[Symbol.matchAll](argObj)].map(m => m[0]).join(","), log.join(","));

var rxLi = /a/g;
rxLi.lastIndex = 2;
print([...rxLi[Symbol.matchAll]("aaaa")].length, rxLi.lastIndex);

var liLog = [];
var rxGetter = {
    flags: "g",
    get lastIndex() { liLog.push("get"); return 1; },
    set lastIndex(v) { liLog.push("set:" + v); },
    exec: RegExp.prototype.exec,
    [Symbol.match]: true,
    source: "a",
};
var itG = RegExp.prototype[Symbol.matchAll].call(rxGetter, "ba");
print([...itG].length, liLog.join(","));

var origExec = RegExp.prototype.exec;
var execCalls = 0;
RegExp.prototype.exec = function (s) { execCalls++; return origExec.call(this, s); };
print([...rx[Symbol.matchAll]("7 8")].length, execCalls > 0);
RegExp.prototype.exec = origExec;

var origMatchAll = RegExp.prototype[Symbol.matchAll];
var maCalled = 0;
RegExp.prototype[Symbol.matchAll] = function (s) { maCalled++; return origMatchAll.call(this, s); };
print([..."4 5".matchAll(rx)].length, maCalled);
RegExp.prototype[Symbol.matchAll] = origMatchAll;
"#;
        let want = [
            "true",
            "true a<1>b<2> {\"ok\":true}",
            "a 0,1 true b 0,1 true",
            "abc 42 0,3 4,6 true true",
            "1,22,333",
            "1",
            "9,8 toString",
            "2 2",
            "1 get",
            "2 true",
            "2 1",
        ];
        for stress in [false, true] {
            assert_eq!(run(src, stress), want, "gc stress {stress}");
        }
    }
}
