//! The own properties of a plain object in one pass over its shape (OWN-WALK): `Object.keys`,
//! `values`, `entries` and `assign`.
//!
//! ```text
//!  spec    ownKeys = o.[[OwnPropertyKeys]](); per key: [[GetOwnProperty]], Get
//!  here    for i in 0..count(shape): key, attributes and field of property i
//! ```
//!
//! The guards ([`plain_shape`], read before the first step):
//!
//! | Guard | Why |
//! |---|---|
//! | the kind OBJECT | no hook answers its keys (a proxy, an Array, a String wrapper, a function with a lazy `prototype`, a namespace) |
//! | a fast shape | it lists the string and symbol keys in creation order; an index key makes a dictionary (OM-10) |
//! | no element | an index key comes first in the order |
//! | no accessor and no lazy value among the enumerable keys (not for `keys`) | Get of a data property runs no JS |
//!
//! `keys`, `values` and `entries` then run no JS, so the object cannot change in the loop.
//! `assign` calls `[[Set]]` on the target, which can run JS that changes the source: the loop
//! reads the shape again before each key, and goes on with the spec steps for the keys that are
//! left when it is another one (the list of keys is that of the first shape: `[[OwnPropertyKeys]]`
//! ran before the first Set).
//!
//! One interrupt budget unit per own key, as the spec loops. With the human fast paths off no
//! guard holds.

use ep9_value::JsResult;

use super::dense::new_array_of;
use super::{Cx, JsArray, JsObject, Local};
use crate::frame::HOLE;
use crate::object::attr;
use crate::runtime::Runtime;
use crate::{call, elements, kinds, object, property, props, shape, symbol};

/// The kind of EnumerableOwnProperties (§7.3.23): what each own enumerable string key gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnKind {
    /// key: the keys.
    Keys,
    /// value: the values.
    Values,
    /// key+value: a new Array `[key, value]` for each key.
    Entries,
}

/// The shape of `o` if the guards of the module docs hold but the last one. Not a GC point.
fn plain_shape(rt: &Runtime, o: u64) -> Option<u64> {
    if !call::human_fast_paths(rt)
        || kinds::cell_kind(o) != kinds::OBJECT.get()
        || object::may_have_elements(o)
    {
        return None;
    }
    let s = shape::shape_of(o);
    (!shape::is_dictionary(s)).then_some(s)
}

/// The value of property `i` of the shape `s` of `o`, or `None` if Get of it may run JS (an
/// accessor) or makes its value first (a lazy key). Not a GC point.
#[inline(always)]
fn value_at(o: u64, s: u64, i: usize) -> Option<u64> {
    let d = shape::details_at(s, i);
    let v = props::field_get(o, s, usize::from(d.field()));
    (!d.is_accessor() && v != HOLE).then_some(v)
}

/// True if property `i` of the shape `s` is an enumerable one. Not a GC point.
#[inline(always)]
fn is_enumerable(s: u64, i: usize) -> bool {
    shape::details_at(s, i).attrs() & attr::ENUMERABLE != 0
}

impl<'s> Cx<'s> {
    /// CreateArrayFromList(EnumerableOwnProperties(`o`, `kind`)) (§7.3.23): `Object.keys`,
    /// `values` and `entries` for a plain object, or `None` if a guard fails (the module docs):
    /// nothing ran. GC point; runs no JS. `Err` if the isolate must stop.
    pub fn own_enumerable(
        &mut self,
        o: impl Into<Local<'s, JsObject>>,
        kind: OwnKind,
    ) -> JsResult<Option<Local<'s, JsArray>>> {
        let o = o.into().bits();
        let Some(s) = plain_shape(self.rt(), o) else {
            return Ok(None);
        };
        let n = shape::count(s);
        // The units first: a poll can change the object (H23), so its shape is read again.
        if self.own_units(n)? && plain_shape(self.rt(), o) != Some(s) {
            return Ok(None);
        }
        // The key of property `i`, if it is in the list.
        let listed = |i: usize| {
            let (k, d) = shape::entry_at(s, i);
            (d.attrs() & attr::ENUMERABLE != 0 && !kinds::is_symbol(k)).then_some(k)
        };
        let (mut count, mut need) = (0, elements::kind::PACKED_INT32);
        for i in 0..n {
            if let Some(k) = listed(i) {
                let v = match kind {
                    OwnKind::Keys => k,
                    _ => match value_at(o, s, i) {
                        Some(v) => v,
                        None => return Ok(None),
                    },
                };
                need = elements::join(need, elements::value_kind(v));
                count += 1;
            }
        }
        // GC points below: `o`, `s` and `a` live in Rust locals (CSS). No JS runs, so `o` keeps
        // the shape `s` and its values.
        let rt = self.rt();
        let listed = (0..n).filter_map(|i| listed(i).map(|k| (i, k)));
        if kind != OwnKind::Entries && elements::storage(need) == Some(elements::Storage::Values) {
            let word = |(i, k)| match kind {
                OwnKind::Keys => k,
                _ => value_at(o, s, i).unwrap_or(HOLE),
            };
            let a = new_array_of(rt, need, count, listed.map(word));
            return Ok(Some(Self::local(a)));
        }
        let a = object::new_array(rt, count as usize);
        for (at, (i, k)) in (0..count).zip(listed) {
            let mut v = value_at(o, s, i).unwrap_or(HOLE);
            debug_assert!(v != HOLE, "checked above");
            if kind == OwnKind::Entries {
                let pair = [k, v];
                v = new_array_of(rt, elements::kind::PACKED_ELEMENTS, 2, pair.into_iter());
            }
            object::array_set(rt, a, at, v);
        }
        Ok(Some(Self::local(a)))
    }

    /// Steps 3.a.ii-3.a.iii of Object.assign (§20.1.2.1) for the source `from`: each own
    /// enumerable property goes to `to` by Set(`to`, key, value, true). False if a guard fails
    /// (the module docs): nothing ran, and the caller takes the steps. GC point; runs JS (a
    /// setter, a proxy target).
    pub fn assign_own(
        &mut self,
        to: impl Into<Local<'s, JsObject>>,
        from: impl Into<Local<'s, JsObject>>,
    ) -> JsResult<bool> {
        let (to, from) = (to.into().bits(), from.into().bits());
        let Some(s) = plain_shape(self.rt(), from) else {
            return Ok(false);
        };
        let n = shape::count(s);
        // OrdinaryOwnPropertyKeys: the strings, then the symbols (a private name is no key).
        // GC points below: `to`, `from`, `s` and each key and value live in Rust locals (CSS).
        for symbols in [false, true] {
            let mut left = false;
            for i in 0..n {
                let k = shape::key_at(s, i);
                if kinds::is_symbol(k) != symbols {
                    left = true;
                    continue;
                }
                if symbols && symbol::is_private(k) {
                    continue;
                }
                self.poll_interrupt()?;
                let v = if shape::shape_of(from) == s {
                    if !is_enumerable(s, i) {
                        continue;
                    }
                    match value_at(from, s, i) {
                        Some(v) => v,
                        None => property::get(self.cx, from, k)?,
                    }
                } else {
                    // JS changed the source: [[GetOwnProperty]], then Get.
                    match property::get_own_property(self.cx, from, k)? {
                        Some(d) if d.enumerable == Some(true) => property::get(self.cx, from, k)?,
                        _ => continue,
                    }
                };
                property::set(self.cx, to, k, v, true)?;
            }
            if !left {
                break;
            }
        }
        Ok(true)
    }

    /// Takes the interrupt budget units of a loop over `n` keys that runs no JS. True if one of
    /// them polled.
    #[inline(always)]
    fn own_units(&mut self, n: usize) -> JsResult<bool> {
        if self.cx.budget > n as i64 {
            self.cx.budget -= n as i64;
            return Ok(false);
        }
        for _ in 0..n {
            self.poll_interrupt()?;
        }
        Ok(true)
    }
}
