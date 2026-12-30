//! The values of an iterable for the builtins that run a step for each: a walk with no iterator object where
//! `Cx::walk` allows one (nothing can see the difference), else the iterator of the spec steps.
//!
//! ```text
//! Values::of(x)      GetIterator(x, sync)          walk: an Array, Set, Map, String or TypedArray that
//! next               IteratorStepValue                   iterates with the realm's own functions
//! next_entry         the two halves of an entry of a Map, with no Array for the pair
//! close(throw)       ? IteratorClose(record, throw)
//! ```

use ep9_vm::abi::{IteratorRecord, Walk};
use ep9_vm::{Cx, JsResult, Local, Throw};

use crate::collections::WALK;

/// The rest of the values of an iterable (the module docs).
pub(crate) enum Values<'s> {
    Walk(Walk<'s>),
    Iterator(IteratorRecord<'s>),
}

impl<'s> Values<'s> {
    /// GetIterator(`x`, sync) (§7.4.4).
    pub(crate) fn of(cx: &mut Cx<'s>, x: Local<'s>) -> JsResult<Values<'s>> {
        Ok(match cx.walk(x, &WALK) {
            Some(walk) => Values::Walk(walk),
            None => Values::Iterator(cx.get_iterator(x)?),
        })
    }

    /// IteratorStepValue (§7.4.10): `None` at the end. After an `Err` there is no close.
    #[inline]
    pub(crate) fn next(&mut self, cx: &mut Cx<'s>) -> JsResult<Option<Local<'s>>> {
        match self {
            Values::Walk(walk) => cx.walk_next(walk),
            Values::Iterator(record) => cx.iterator_step_value(record),
        }
    }

    /// True if each value is a new entry of a Map: then [`Values::next_entry`] gives its key and its value.
    pub(crate) fn are_entries(&self, cx: &Cx<'s>) -> bool {
        matches!(self, Values::Walk(walk) if cx.walk_is_map(walk))
    }

    pub(crate) fn next_entry(
        &mut self,
        cx: &mut Cx<'s>,
    ) -> JsResult<Option<(Local<'s>, Local<'s>)>> {
        match self {
            Values::Walk(walk) => cx.walk_next_entry(walk),
            Values::Iterator(_) => Ok(None),
        }
    }

    /// IteratorClose(record, `throw`) (§7.4.11) after a step of the caller that threw.
    pub(crate) fn close<T>(self, cx: &mut Cx<'s>, throw: Throw) -> JsResult<T> {
        match self {
            Values::Walk(walk) => cx.walk_close(walk, throw),
            Values::Iterator(record) => cx.iterator_close(&record, Err(throw)),
        }
    }
}
