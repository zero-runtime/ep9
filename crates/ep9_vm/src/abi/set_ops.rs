//! The Set methods of ES2025 (§24.2.4) on two Sets, with no call of `has` and no iterator (SET-OPS).
//!
//! ```text
//!  spec   GetSetRecord(other): Get size, has, keys; then per element a call of `has`, or a step of the
//!         iterator that `keys` gives
//!  here   one pass over the table of one Set, with a lookup in the other one (`ordered_table::combine`);
//!         a table keeps the hash of each key, so no key is read twice
//! ```
//!
//! `other` is an ordinary Set of this realm ([`is_plain`]): it has no own property, its prototype is
//! %Set.prototype%, whose `size`, `has` and `keys` are the realm's own, and so is the `next` of the Set
//! iterators. Then the steps run no JS, so neither Set changes in them, and the size that they compare is the
//! count of the elements. In every other case (a Map, a subclass, a set-like object, a later realm, the human
//! fast paths off) there is no answer, and the builtin takes its steps.
//!
//! One interrupt budget unit per element of both Sets, after the pass (nothing can see the new Set).

use ep9_value::{JsResult, Throw};

use super::ready::{self, At, Builtin, Name};
use super::{Cx, JsObject, Local, ObjectClass};
use crate::builtins::{self, BuiltinId, IntrinsicId};
use crate::ordered_table::{self as table, Class, Combine};
use crate::runtime::{Atom, Runtime};
use crate::{accessor, call, interp, kinds, object, props, shape};

/// The builtins of `Set.prototype` that these steps stand for.
#[derive(Clone, Copy, Debug)]
pub struct SetIds {
    pub has: BuiltinId,
    /// `values`, which is `keys` too.
    pub keys: BuiltinId,
    /// The getter `size`.
    pub size: BuiltinId,
    /// `%SetIteratorPrototype%.next`.
    pub next: BuiltinId,
}

/// The Set method of a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetOp {
    Union,
    Intersection,
    Difference,
    SymmetricDifference,
    IsSubsetOf,
    IsSupersetOf,
    IsDisjointFrom,
}

/// The module docs. GC point (the names).
fn is_plain(rt: &Runtime, o: u64, ids: &SetIds) -> bool {
    if !call::human_fast_paths(rt) || object::slot_class(o) != Some(ObjectClass::Set.id()) {
        return false;
    }
    let (s, ready) = (shape::shape_of(o), ready::of(rt));
    let proto = builtins::intrinsic(rt, IntrinsicId::SetPrototype);
    let next = builtins::intrinsic(rt, IntrinsicId::SetIteratorPrototype);
    let is = |at, o, key, b, id, getter: bool| {
        let f = match ready.own(rt, at, o, key) {
            Some((pair, true)) if getter => accessor::getter(pair),
            Some((v, false)) if !getter => v,
            _ => return false,
        };
        ready.builtin(rt, b, id) == Some(f)
    };
    shape::proto(s) == proto
        && !shape::is_dictionary(s)
        && shape::count(s) == 0
        && is(
            At::SetHas,
            proto,
            ready.name(rt, Name::Has),
            Builtin::SetHas,
            ids.has,
            false,
        )
        && is(
            At::SetKeys,
            proto,
            ready.name(rt, Name::Keys),
            Builtin::SetValues,
            ids.keys,
            false,
        )
        && is(
            At::SetSize,
            proto,
            ready.name(rt, Name::Size),
            Builtin::SetSize,
            ids.size,
            true,
        )
        && is(
            At::SetNext,
            next,
            rt.atom(Atom::Next),
            Builtin::SetNext,
            ids.next,
            false,
        )
}

/// True if a Set iterator has no `return` method: IteratorClose runs nothing. Not a GC point.
fn no_return(rt: &Runtime) -> bool {
    let mut o = builtins::intrinsic(rt, IntrinsicId::SetIteratorPrototype);
    while kinds::is_object(o) {
        if kinds::cell_kind(o) != kinds::OBJECT.get()
            || props::own_get(o, rt.atom(Atom::Return)).is_some()
        {
            return false;
        }
        o = object::proto_of(o);
    }
    true
}

impl<'s> Cx<'s> {
    /// The result of the Set method `op` of the Set `this` with the argument `other`, if both are Sets as the
    /// module docs say; `None`: nothing ran. `Err` if the isolate must stop. Runs no JS. GC point.
    pub fn set_op(
        &mut self,
        op: SetOp,
        this: impl Into<Local<'s>>,
        other: impl Into<Local<'s>>,
        ids: &SetIds,
    ) -> JsResult<Option<Local<'s>>> {
        let (rt, a, b) = (self.rt(), this.into().bits(), other.into().bits());
        if !kinds::is_object(b) || !is_plain(rt, b, ids) {
            return Ok(None);
        }
        let set = Class::SET;
        let (Some(na), Some(nb)) = (table::size_of(a, set), table::size_of(b, set)) else {
            return Ok(None);
        };
        let how = match op {
            SetOp::Union => Combine::Union,
            SetOp::Intersection => Combine::Intersection,
            SetOp::Difference => Combine::Difference,
            SetOp::SymmetricDifference => Combine::SymmetricDifference,
            _ => {
                // Which one is walked, and whether that is the walk of an iterator, which a result before
                // its end closes.
                let (answer, iterator) = match op {
                    SetOp::IsSubsetOf if na > nb => (Some(false), false),
                    SetOp::IsSubsetOf => (table::all_in(a, b, true), false),
                    SetOp::IsSupersetOf if na < nb => (Some(false), false),
                    SetOp::IsSupersetOf => (table::all_in(b, a, true), true),
                    _ if na <= nb => (table::all_in(a, b, false), false),
                    _ => (table::all_in(b, a, false), true),
                };
                if iterator && answer == Some(false) && !no_return(rt) {
                    return Ok(None);
                }
                let Some(answer) = answer else {
                    return Ok(None);
                };
                self.set_units(na.min(nb))?;
                return Ok(Some(Local::boolean(answer)));
            }
        };
        let proto: Local<'s, JsObject> = self.intrinsic(IntrinsicId::SetPrototype);
        // GC points: `a`, `b` and the new Set live in Rust locals (CSS).
        let to = self.new_collection(proto, ObjectClass::Set);
        if !table::combine(self.rt(), how, to.bits(), a, b) {
            return Ok(None);
        }
        self.set_units(na + nb)?;
        Ok(Some(to.value()))
    }

    /// The interrupt budget units of `n` elements, as [`Cx::collection_copy`] takes them.
    fn set_units(&mut self, n: usize) -> JsResult<()> {
        self.cx.budget -= n as i64 + 1;
        if self.cx.budget <= 0 && interp::slow::interrupt(self.cx, core::ptr::null_mut()) == 0 {
            return Err(Throw);
        }
        Ok(())
    }
}
