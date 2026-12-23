//! `{...source}` and the rest of an object pattern, for a plain source: the fields go into a new
//! object of the final shape in one pass ([`fields`]), or into the object of a literal that has
//! properties already ([`into`]) (CLONE-FIELDS).
//!
//! ```text
//!  source  a plain object in fast mode, no index keys, each property an enumerable data property
//!          with a string key                       ─► its fields, with no look-up         (here)
//!  any other source: a proxy, an accessor, a symbol, a hidden property, a dictionary, an array
//!                                                  ─► CopyDataProperties, key by key
//! ```
//!
//! No JS can run and no object but the target changes, so the order of the steps of §7.3.25
//! (descriptor, Get, CreateDataProperty for each key) cannot be seen.

use crate::conv::Res;
use crate::interp::Cx;
use crate::object::{self, attr, obj};
use crate::runtime::{Root, Runtime};
use crate::shape::{self, Added};
use crate::{field_rep, key, kinds, property, props};

/// The in-object slots of a copy with `n` properties. Up to 4 as for `{}`. Above, room for 2 more: the
/// usual next step adds a property (`{...a, x: 1}`), and one more field costs less than a cell for it.
fn capacity(n: usize) -> usize {
    if n <= 4 { 4 } else { n + 2 }
}

/// The new plain object with the properties of `source`, which has the shape `ss` that [`plain`] gave,
/// whose key `skip` does not name. `None` (with nothing changed): too many properties for the object, or
/// for a shape. GC points: the shapes, the object.
#[inline(always)]
pub(crate) fn fields(
    rt: &Runtime,
    source: u64,
    ss: u64,
    skip: impl Fn(u64) -> bool,
) -> Option<u64> {
    let n = shape::count(ss);
    if capacity(n) > obj::MAX_INOBJECT {
        return None;
    }
    let kept = (0..n).filter(|&i| !skip(shape::key_at(ss, i))).count();
    let cap = capacity(kept);
    // GC points from here: `source`, `s` and `k` live in Rust locals (CSS), and no JS runs, so the
    // shape of `source` stays.
    let mut s = shape::initial_shape(rt, rt.root(Root::ObjectPrototype), kinds::OBJECT, cap as u8);
    for i in 0..n {
        let k = shape::key_at(ss, i);
        if skip(k) {
            continue;
        }
        let v = field(source, ss, i);
        let f = shape::count(s);
        s = match shape::find_transition(s, k, attr::DEFAULT, key::probe(k)) {
            Some(s) => s,
            None => match shape::add_with(rt, s, k, attr::DEFAULT, field_rep::initial(v)) {
                Added::Shape(s) => s,
                // Too many children of one shape: the object would be a dictionary.
                Added::Dictionary => return None,
            },
        };
        field_rep::on_init_store(rt, s, f, v);
    }
    let o = object::alloc_from_shape(rt, kinds::OBJECT, s);
    let mut f = 0;
    for i in 0..n {
        if !skip(shape::key_at(ss, i)) {
            // `o` is the newest cell (E2): no GC point since its allocation.
            object::init(o, object::OBJECT_FIELD0 + 8 * f, field(source, ss, i));
            f += 1;
        }
    }
    Some(o.to_value().to_bits())
}

/// CopyDataProperties(target, source, excluded) for a source as in [`fields`]: true if it is done. No key
/// needs its descriptor or a Get, and a key whose step the shape of the target knows needs no look-up
/// in the target. Else `property::define`, which does each kind of target. GC point.
pub(crate) fn into(cx: &mut Cx, target: u64, source: u64, skip: impl Fn(u64) -> bool) -> Res<bool> {
    let rt = cx.rt();
    if target == source || object::cell_kind(target) != kinds::OBJECT.get() {
        return Ok(false);
    }
    let Some(ss) = plain(source) else {
        return Ok(false);
    };
    // GC points from here: `target`, `source`, `k` and `v` live in Rust locals (CSS). A plain target runs
    // no JS, so `source` stays as it is.
    for i in 0..shape::count(ss) {
        let k = shape::key_at(ss, i);
        if skip(k) {
            continue;
        }
        let v = field(source, ss, i);
        let ts = shape::shape_of(target);
        use shape::flag::{DICTIONARY, EXTENSIBLE, UNIQUE};
        if shape::flags(ts) & (DICTIONARY | EXTENSIBLE | UNIQUE) == EXTENSIBLE
            && let Some(child) = shape::find_transition(ts, k, attr::DEFAULT, key::probe(k))
        {
            props::own_add_on(rt, target, child, v);
        } else {
            property::define(cx, target, k, v)?;
        }
    }
    Ok(true)
}

/// The shape of `source` if it is a plain object in fast mode with enumerable data properties and
/// string keys only. `None`: `runtime::copy_by_key` does the copy, and need not ask again. Not a GC point.
#[inline(always)]
pub(crate) fn plain(source: u64) -> Option<u64> {
    if !kinds::is_object(source) || kinds::cell_kind(source) != kinds::OBJECT.get() {
        return None;
    }
    let ss = shape::shape_of(source);
    // No elements kind: the object has no index key.
    if shape::is_dictionary(ss) || shape::elements_kind(ss) != 0 {
        return None;
    }
    let ok = (0..shape::count(ss)).all(|i| {
        let (k, d) = shape::entry_at(ss, i);
        // A symbol comes after each string in the key order, and a private name is no property.
        !d.is_accessor() && d.attrs() & attr::ENUMERABLE != 0 && object::is_string(k)
    });
    ok.then_some(ss)
}

/// The value of data property `i` of `o`, a plain object in fast mode with the shape `s`.
#[inline(always)]
fn field(o: u64, s: u64, i: usize) -> u64 {
    let f = usize::from(shape::details_at(s, i).field());
    let (cap, _) = shape::field_layout(s);
    let c = object::cell(o);
    if f < cap {
        object::rd(c, object::OBJECT_FIELD0 + 8 * f)
    } else {
        object::rd(
            object::cell(object::rd(c, obj::SLOTS)),
            shape::slf::DATA + 8 * (f - cap),
        )
    }
}
