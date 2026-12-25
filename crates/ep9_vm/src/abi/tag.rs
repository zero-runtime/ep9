//! Object.prototype.toString (§20.1.3.6) with no JS run: the kept text of the builtin tag.
//!
//! | Guard | Why |
//! |---|---|
//! | a primitive (no symbol, no BigInt), a plain object, an error, an Array, a function, a Date, a RegExp | the steps 4-14 give the tag from the kind alone; a Proxy, an arguments object and the others take the steps |
//! | no own `@@toStringTag`, and none on the prototype chain ([`ready::untagged`]) | step 15 gives undefined and runs nothing |

use super::ObjectClass;
use super::ready::{self, Name};
use crate::frame::{NULL, UNDEFINED};
use crate::key::Probe;
use crate::kinds;
use crate::runtime::Runtime;
use crate::symbol::{self, WellKnownSymbol};
use crate::{call, object, property, props};

/// The text "\[object Tag\]" of `v` if the guards hold. GC point only when the text is not kept.
pub(crate) fn of(rt: &Runtime, v: u64) -> Option<u64> {
    if !call::human_fast_paths(rt) {
        return None;
    }
    let (name, proto) = if kinds::is_object(v) {
        let kind = kinds::cell_kind(v);
        let name = if kind == kinds::OBJECT.get() {
            if object::is_error(v) {
                Name::TagError
            } else {
                Name::TagObject
            }
        } else if kind == kinds::ARRAY.get() {
            Name::TagArray
        } else if kind == kinds::FUNCTION.get() {
            Name::TagFunction
        } else {
            let class = object::slot_class(v);
            if class == Some(ObjectClass::Date.id()) {
                Name::TagDate
            } else if class == Some(ObjectClass::RegExp.id()) {
                Name::TagRegExp
            } else {
                return None;
            }
        };
        // (the prototypes first: they are kept, and most tags are there)
        if !ready::untagged(rt, object::proto_of(v)) {
            return None;
        }
        let key = symbol::well_known(rt, WellKnownSymbol::ToStringTag);
        if props::own_get_with(rt, v, key, Probe::Bits).is_some() {
            return None;
        }
        (name, NULL)
    } else if v == UNDEFINED {
        (Name::TagUndefined, NULL)
    } else if v == NULL {
        (Name::TagNull, NULL)
    } else {
        let x = crate::runtime::val(v);
        let name = if x.is_number() {
            Name::TagNumber
        } else if kinds::is_string(v) {
            Name::TagString
        } else if x.is_bool() {
            Name::TagBoolean
        } else {
            return None;
        };
        (name, property::primitive_proto(rt, v)?)
    };
    ready::untagged(rt, proto).then(|| ready::of(rt).name(rt, name))
}
