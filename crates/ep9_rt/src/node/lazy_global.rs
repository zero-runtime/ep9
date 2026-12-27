//! The step that turns a lazy global (an accessor, until its first read or write) into a data
//! property, with the global object still in a fast shape.
//!
//! ```text
//!  a define of a data property over the accessor ─► the engine makes a new shape for each key
//!        behind it (`ep9_vm` `props/refit.rs`). With more than 64 keys, or after many such defines,
//!        it moves the object to dictionary mode, and each later read of any global is a slow read
//!        (no inline cache)
//!  settle ─► take off the keys behind the accessor, last one first, then the accessor
//!            (each is the last property then: the object goes back to its parent shape)
//!         ─► add the data property, then the same keys again, in the same order
//! ```
//!
//! The own keys, their order, values and attributes are the same as after the define. No JS runs
//! between the first delete and the last add (the global is an ordinary object), so no code can
//! see the steps. All checks are before the first delete.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

#[cfg(test)]
mod tests;

use ep9_vm::{Cx, JsArray, JsObject, JsResult, Local, PropertyDescriptor};

/// The most keys behind the lazy global that [`settle`] takes off and adds again. A global with
/// more gets the plain define (correct, but the later reads are slow), so the first read stays cheap.
const MAX_TAIL: u64 = 256;

/// The keys behind a lazy global: `keys[first..end]` in property order, and an object with the
/// descriptor of each one.
struct Tail<'s> {
    keys: Local<'s, JsArray>,
    first: u64,
    end: u64,
    saved: Local<'s, JsObject>,
}

/// Defines the global `name` with `desc`, a complete data descriptor: the result of
/// DefinePropertyOrThrow (§7.3.8). Where `name` is still an accessor, the global object stays in
/// a fast shape (module docs).
pub(crate) fn settle<'s>(
    cx: &mut Cx<'s>,
    name: &str,
    desc: PropertyDescriptor<'s>,
) -> JsResult<()> {
    let g = cx.global();
    let Some(tail) = tail_of(cx, g, name)? else {
        return cx.define_property_or_throw(g, name, desc);
    };
    for i in (tail.first..tail.end).rev() {
        if let Some(key) = cx.get_index(tail.keys, i)?.as_string() {
            cx.delete_property_or_throw(g, key)?;
        }
    }
    cx.delete_property_or_throw(g, name)?;
    cx.define_property_or_throw(g, name, desc)?;
    for i in tail.first..tail.end {
        if let Some(key) = cx.get_index(tail.keys, i)?.as_string()
            && let Some(own) = cx.get_own_property(tail.saved, key)?
        {
            cx.define_property_or_throw(g, key, own)?;
        }
    }
    Ok(())
}

/// The keys behind the accessor `name` of the global `g`. `None` when the plain define is the
/// right step: `name` is absent, a data property or not configurable, `g` is not extensible, a
/// key behind it is not configurable, or there are more than [`MAX_TAIL`] of them. Changes
/// nothing.
fn tail_of<'s>(cx: &mut Cx<'s>, g: Local<'s, JsObject>, name: &str) -> JsResult<Option<Tail<'s>>> {
    let lazy = cx
        .get_own_property(g, name)?
        .is_some_and(|d| d.is_accessor() && d.configurable == Some(true));
    if !lazy || !cx.is_extensible(g)? {
        return Ok(None);
    }
    let name = cx.new_string(name)?;
    // Array indices, then the strings in property order, then the symbols (§10.1.11.1).
    let keys = cx.own_property_keys(g)?;
    let saved = cx.new_object_with_proto(Local::null());
    let mut end = cx.get(keys, "length")?.as_number().unwrap_or(0.0) as u64;
    while end > 0 && !cx.get_index(keys, end - 1)?.is_string() {
        end -= 1;
    }
    let mut first = end;
    while first > 0 {
        let Some(key) = cx.get_index(keys, first - 1)?.as_string() else {
            return Ok(None);
        };
        if cx.same_value(key, name) {
            return Ok(Some(Tail {
                keys,
                first,
                end,
                saved,
            }));
        }
        match cx.get_own_property(g, key)? {
            Some(own) if own.configurable == Some(true) && end - first < MAX_TAIL => {
                cx.define_property_or_throw(saved, key, own)?;
            }
            _ => return Ok(None),
        }
        first -= 1;
    }
    Ok(None)
}
