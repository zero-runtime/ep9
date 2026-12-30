//! `s.matchAll(rx)` (§22.1.3.14, §22.2.6.9) and `next` of its iterator (§22.2.9), each in one step
//! (FASTDIFF row `regexp-direct`): the leaf forms of the two builtins, and what they ask first.
//!
//! ```text
//! for (const m of s.matchAll(rx))
//!   matchAll ─> [`match_all`]: rx is untouched ─> its copy, which has the same slots cell and so the
//!   │                          same made code ─> the iterator
//!   next ─────> [`next`]: the exec of `ready` ─> lastIndex past an empty match ─> { value, done }
//!   └─ a DECLINE ─> the builtin (`ep9_builtins` `regexp/iter.rs`) asks the same function, which
//!                   learns about the receiver, and then runs the steps
//! ```
//!
//! | A step | What makes it safe |
//! |---|---|
//! | the copy is made with no Get and no Call | `uses_builtins`: `flags`, `constructor` with its @@species, @@match and @@matchAll are the builtins. The `prototype` of %RegExp% never changes |
//! | the copy takes the slots cell of `rx` | a slots cell never changes (`compile` puts a new one on the object); two literals of one text share it too |
//! | `next` never marks the iterator as running | no JS runs in it. The steps mark it, since `exec` can be user code there |

use super::ready::{count_hits, exec, uses_builtins};
use super::{Flags, RegExpUse, results, slots_cell, slots_get};
use crate::abi::ObjectClass;
use crate::builtins::{self, IntrinsicId};
use crate::frame::{NULL, UNDEFINED, int32_bits, int32_of};
use crate::interp::Cx;
use crate::kinds;
use crate::leaf::DECLINE;
use crate::object;
use crate::runtime::{Runtime, val};
use crate::shape;
use crate::string;

/// The internal slots of a RegExp String Iterator, and the bits of its state.
pub mod iterator {
    /// `[[IteratingRegExp]]`.
    pub const REGEXP: usize = 0;
    /// `[[IteratedString]]`.
    pub const STRING: usize = 1;
    /// The state bits, an int32.
    pub const STATE: usize = 2;
    /// The slot count.
    pub const COUNT: usize = 3;
    /// `[[Global]]`.
    pub const GLOBAL: i32 = 1 << 0;
    /// `[[Unicode]]` (fullUnicode).
    pub const UNICODE: i32 = 1 << 1;
    /// `[[Done]]`: the closure returned.
    pub const DONE: i32 = 1 << 2;
    /// The closure runs (GeneratorState executing).
    pub const RUNNING: i32 = 1 << 3;
}

/// String.prototype.matchAll ( regexp ) (§22.1.3.14) with the this value `s`, for a RegExp with the g
/// flag. A leaf form: any Values; no JS; GC point.
#[inline(never)]
pub(crate) fn match_all(cx: &mut Cx, s: u64, rx: u64, _: u64) -> u64 {
    let rt = cx.rt();
    if !kinds::is_string(s) || !crate::call::human_fast_paths(rt) {
        return DECLINE;
    }
    let proto = builtins::intrinsic(rt, IntrinsicId::RegExpStringIteratorPrototype);
    let (shape, seen) = {
        let t = &mut *rt.regexp_programs.inner.borrow_mut();
        let seen = (t.glue.plain.as_ref())
            .and_then(|p| {
                Some((
                    p.object,
                    super::ready::look(cx, p, &t.entries, rx, RegExpUse::MatchAll)?,
                ))
            })
            .filter(|(_, seen)| seen.has(Flags::GLOBAL) && kinds::is_object(proto));
        let Some(seen) = seen else {
            // (With no g flag the builtin throws.)
            t.declined = super::is_regexp(rx);
            return DECLINE;
        };
        seen
    };
    count_hits(RegExpUse::MatchAll, false);
    // GC points: `rx`, `s`, `shape`, `proto` and the copy live in this frame.
    let copy = results::alloc_plain(rt, shape, slots_cell(rx));
    if seen.last_index != 0 {
        crate::props::field_set(rt, copy, shape, 0, int32_bits(seen.last_index));
    }
    let mut state = iterator::GLOBAL;
    if seen.has(Flags::UNICODE.union(Flags::UNICODE_SETS)) {
        state |= iterator::UNICODE;
    }
    const { assert!(iterator::REGEXP == 0 && iterator::STRING == 1 && iterator::STATE == 2) }
    let slots: [u64; iterator::COUNT] = [copy, s, int32_bits(state)];
    let first = shape::initial_shape(rt, proto, kinds::SLOT_OBJECT, 0);
    let it = object::new_slot_object_from(rt, first, CLASS.id(), slots);
    core::hint::black_box(&rx);
    it
}

const CLASS: ObjectClass = ObjectClass::RegExpStringIterator;

/// The slots of the RegExp String Iterator `it` (any Value), if they are as [`match_all`] and the
/// builtin fill them: an embedder can make an object of the class with others. Not a GC point.
#[inline(always)]
fn slots_of(it: u64) -> Option<(u64, u64, i32)> {
    if object::slot_class(it) != Some(CLASS.id()) {
        return None;
    }
    let slots = slots_cell(it);
    if slots == UNDEFINED
        || object::rd_i32(object::cell(slots), object::elems::CAPACITY) != iterator::COUNT as i32
    {
        return None;
    }
    let state = slots_get(slots, iterator::STATE);
    let (rx, s) = (
        slots_get(slots, iterator::REGEXP),
        slots_get(slots, iterator::STRING),
    );
    (val(state).is_int32() && kinds::is_object(rx) && kinds::is_string(s))
        .then(|| (rx, s, int32_of(state)))
}

/// The `[[IteratingRegExp]]` of the RegExp String Iterator `it`, any Value. Not a GC point.
pub(super) fn regexp_of(it: u64) -> Option<u64> {
    slots_of(it).map(|(rx, ..)| rx)
}

/// %RegExpStringIteratorPrototype%.next ( ) (§22.2.9.2.1) with the this value `it`: a result object. A
/// leaf form, as [`match_all`].
#[inline(never)]
pub(crate) fn next(cx: &mut Cx, it: u64, _: u64, _: u64) -> u64 {
    let rt = cx.rt();
    let Some((rx, s, state)) = slots_of(it) else {
        return DECLINE;
    };
    if !crate::call::human_fast_paths(rt) || state & iterator::RUNNING != 0 {
        return DECLINE;
    }
    if state & iterator::DONE != 0 {
        return object::new_iter_result(rt, UNDEFINED, true);
    }
    {
        // RegExpExec ( R, S ) finds the builtin `exec`. (A species can give any object.)
        let t = rt.regexp_programs.inner.borrow();
        let Some(p) = &t.glue.plain else {
            return DECLINE;
        };
        if shape::shape_of(rx) != p.object || !uses_builtins(rt, p, RegExpUse::Test) {
            return DECLINE;
        }
    }
    // GC points: `it`, the receiver, holds both, and the match lives in this frame.
    let m = exec(cx, rx, s, UNDEFINED);
    let rt = cx.rt();
    if m == DECLINE {
        return DECLINE;
    }
    if m == NULL {
        set_state(rt, it, state | iterator::DONE);
        return object::new_iter_result(rt, UNDEFINED, true);
    }
    if state & iterator::GLOBAL == 0 {
        set_state(rt, it, state | iterator::DONE);
    } else {
        // The array is new: element 0 is the matched text.
        let list = object::rd(object::cell(m), object::obj::ELEMENTS);
        if string::str_len(object::rd(object::cell(list), object::elems::DATA)) == 0 {
            step_past_empty(rt, rx, s, state & iterator::UNICODE != 0);
        }
    }
    object::new_iter_result(rt, m, false)
}

#[inline(always)]
fn set_state(rt: &Runtime, it: u64, state: i32) {
    let at = object::elems::DATA + 8 * iterator::STATE;
    object::wr(
        &rt.heap,
        object::cell(slots_cell(it)),
        at,
        int32_bits(state),
    );
}

/// Step 1.a.v of the closure (§22.2.9.1): `lastIndex` of `rx`, an int32 of 0 or more, one step on. `s`
/// is the text of the exec before, so it is flat. Not a GC point: `lastIndex` is known by its shape.
#[inline(never)]
fn step_past_empty(rt: &Runtime, rx: u64, s: u64, unicode: bool) {
    let shape = shape::shape_of(rx);
    let at = int32_of(crate::props::field_get(rx, shape, 0)) as usize;
    let next = super::ready::advance_in(rt, s, at, unicode);
    let next = match i32::try_from(next) {
        Ok(i) => int32_bits(i),
        Err(_) => ep9_value::Value::number(next as f64).to_bits(),
    };
    crate::props::field_set(rt, rx, shape, 0, next);
}
