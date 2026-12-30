//! ToPrimitive of a Date with the hint number (§7.1.1), the conversion of `a - b` and `a < b`: its time value,
//! with no call of `Date.prototype[@@toPrimitive]` and `valueOf`.
//!
//! | Guard | Why |
//! |---|---|
//! | a Date with no own property under the realm's %Date.prototype% | both reads get to the prototype |
//! | the prototype has the two functions of the builtin table as data properties | they run no JS and give the time value |

use super::ObjectClass;
use super::ready::{self, At, Builtin};
use crate::builtins::{self, BuiltinId, IntrinsicId};
use crate::runtime::{Atom, Runtime};
use crate::symbol::{self, WellKnownSymbol};
use crate::{call, object, shape};

/// `Date.prototype[@@toPrimitive]` and `Date.prototype.valueOf` of the builtin crate, which checks at compile
/// time that these ids are its own.
pub const DATE_IDS: [BuiltinId; 2] = [BuiltinId::new(12, 49), BuiltinId::new(12, 42)];

/// The time value (a Number) of `b` if the guards hold. Not a GC point; runs no JS.
#[inline(always)]
pub(crate) fn of_plain_date(rt: &Runtime, b: u64) -> Option<u64> {
    if object::slot_class(b) != Some(ObjectClass::Date.id()) {
        return None;
    }
    of_date(rt, b)
}

/// [`of_plain_date`] of a Date.
fn of_date(rt: &Runtime, b: u64) -> Option<u64> {
    if !call::human_fast_paths(rt) {
        return None;
    }
    let s = shape::shape_of(b);
    let proto = builtins::intrinsic(rt, IntrinsicId::DatePrototype);
    if shape::proto(s) != proto || shape::is_dictionary(s) || shape::count(s) != 0 {
        return None;
    }
    let ready = ready::of(rt);
    let has = |at: At, key: u64, b: Builtin, id: BuiltinId| {
        ready
            .builtin(rt, b, id)
            .is_some_and(|f| ready.own(rt, at, proto, key) == Some((f, false)))
    };
    let to_primitive = symbol::well_known(rt, WellKnownSymbol::ToPrimitive);
    (has(
        At::DateToPrimitive,
        to_primitive,
        Builtin::DateToPrimitive,
        DATE_IDS[0],
    ) && has(
        At::DateValueOf,
        rt.atom(Atom::ValueOf),
        Builtin::DateValueOf,
        DATE_IDS[1],
    ))
    .then(|| object::slot_get(b, 0))
}
