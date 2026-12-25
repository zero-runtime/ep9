//! The builtins with a leaf form (`ep9_vm` `leaf.rs`): a call instruction answers them with no
//! host frame when nothing can see the difference. The function of the table stays the
//! definition: a form gives the same result for the cases that it takes, and gives every other
//! case back.
//!
//! `Function.prototype.apply` and `call` have a mark with no form: T1 code then leaves such a call
//! to the T0 call path at its first test.
//!
//! The first list below has the constructors, the second the getters, then the methods.
//!
//! Each mark names the place where the table installs the function (`Math.floor`), and the
//! compiler looks the id up there, so a mark cannot lie on another function.

use ep9_vm::internals::{Leaf, leaf};
use ep9_vm::{BuiltinId, BuiltinModule, IntrinsicId, IntrinsicValue, PropKey, PropValue};

use crate::{array, collections, function, math, object, promise, reflect, regexp, string};

/// The id of the method `name` that `module` installs on `target`. A name that is not there does
/// not compile.
const fn method(module: &BuiltinModule, target: IntrinsicId, name: &str) -> BuiltinId {
    let mut i = 0;
    while i < module.props.len() {
        let on = &module.props[i];
        i += 1;
        if on.target as usize != target as usize {
            continue;
        }
        let mut j = 0;
        while j < on.props.len() {
            let p = &on.props[j];
            j += 1;
            if let (PropKey::Str(key), PropValue::Builtin(def)) = (p.key, p.value)
                && same(key, name)
            {
                return module.id(def);
            }
        }
    }
    panic!("no such method")
}

/// The id of the getter of the accessor `name` that `module` installs on `target`.
const fn getter(module: &BuiltinModule, target: IntrinsicId, name: &str) -> BuiltinId {
    let mut i = 0;
    while i < module.props.len() {
        let on = &module.props[i];
        i += 1;
        if on.target as usize != target as usize {
            continue;
        }
        let mut j = 0;
        while j < on.props.len() {
            let p = &on.props[j];
            j += 1;
            if let (PropKey::Str(key), PropValue::Accessor { get: Some(def), .. }) =
                (p.key, p.value)
                && same(key, name)
            {
                return module.id(def);
            }
        }
    }
    panic!("no such getter")
}

/// The id of the constructor `target` that `module` makes.
const fn constructor(module: &BuiltinModule, target: IntrinsicId) -> BuiltinId {
    let mut i = 0;
    while i < module.intrinsics.len() {
        let made = &module.intrinsics[i];
        i += 1;
        if let (true, IntrinsicValue::Builtin(def)) =
            (made.id as usize == target as usize, made.value)
        {
            return module.id(def);
        }
    }
    panic!("no such constructor")
}

const fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

macro_rules! leaves {
    ([$($ctors:path, $ctor:ident => $of:ident;)*]
     [$($gets:path, $on:ident, $get:literal => $read:ident;)*]
     $($module:path, $target:ident: { $($name:literal => $form:ident),* $(,)? })*) => {
        &[$((
            const { constructor(&$ctors, IntrinsicId::$ctor) },
            leaf::$of,
        ),)* $((
            const { getter(&$gets, IntrinsicId::$on, $get) },
            leaf::$read,
        ),)* $($((
            const { method(&$module, IntrinsicId::$target, $name) },
            leaf::$form,
        ),)*)*]
    };
}

/// The marks of [`crate::TABLE`].
pub(crate) const LEAVES: &[(BuiltinId, Leaf)] = leaves! {
    [string::MODULE, String => STRING;
     collections::MODULE, Map => NEW_MAP;
     collections::MODULE, Set => NEW_SET;
     collections::MODULE, WeakMap => NEW_WEAK_MAP;
     collections::MODULE, WeakSet => NEW_WEAK_SET;]
    [collections::MODULE, MapPrototype, "size" => MAP_SIZE;
     collections::MODULE, SetPrototype, "size" => SET_SIZE;]
    function::MODULE, FunctionPrototype: { "apply" => FUNCTION_FORWARD, "call" => FUNCTION_FORWARD }
    reflect::MODULE, Reflect: { "construct" => REFLECT_CONSTRUCT }
    math::MODULE, Math: {
        "abs" => MATH_ABS,
        "ceil" => MATH_CEIL,
        "floor" => MATH_FLOOR,
        "imul" => MATH_IMUL,
        "max" => MATH_MAX,
        "min" => MATH_MIN,
        "random" => MATH_RANDOM,
        "round" => MATH_ROUND,
        "sign" => MATH_SIGN,
        "sqrt" => MATH_SQRT,
        "trunc" => MATH_TRUNC,
    }
    collections::MODULE, MapPrototype: {
        "get" => MAP_GET,
        "has" => MAP_HAS,
        "set" => MAP_SET,
        "delete" => MAP_DELETE,
        "clear" => MAP_CLEAR,
        "keys" => MAP_KEYS,
        "values" => MAP_VALUES,
        "entries" => MAP_ENTRIES,
    }
    collections::MODULE, SetPrototype: {
        "has" => SET_HAS,
        "add" => SET_ADD,
        "delete" => SET_DELETE,
        "clear" => SET_CLEAR,
        "values" => SET_VALUES,
        "entries" => SET_ENTRIES,
    }
    collections::MODULE, WeakMapPrototype: {
        "get" => WEAK_MAP_GET,
        "has" => WEAK_MAP_HAS,
        "set" => WEAK_MAP_SET,
        "delete" => WEAK_MAP_DELETE,
    }
    collections::MODULE, WeakSetPrototype: {
        "has" => WEAK_SET_HAS,
        "add" => WEAK_SET_ADD,
        "delete" => WEAK_SET_DELETE,
    }
    collections::MODULE, MapIteratorPrototype: { "next" => MAP_ITERATOR_NEXT }
    collections::MODULE, SetIteratorPrototype: { "next" => SET_ITERATOR_NEXT }
    string::MODULE, StringPrototype: {
        "charAt" => STRING_CHAR_AT,
        "codePointAt" => STRING_CODE_POINT_AT,
        "replace" => STRING_REPLACE,
        "split" => STRING_SPLIT,
        "toLowerCase" => STRING_TO_LOWER_CASE,
        "toUpperCase" => STRING_TO_UPPER_CASE,
    }
    string::MODULE, String: { "fromCharCode" => STRING_FROM_CHAR_CODE }
    array::MODULE, Array: { "isArray" => ARRAY_IS_ARRAY }
    array::MODULE, ArrayPrototype: { "pop" => ARRAY_POP }
    object::MODULE, ObjectPrototype: { "hasOwnProperty" => OBJECT_HAS_OWN_PROPERTY }
    regexp::MODULE, RegExpPrototype: { "exec" => REGEXP_EXEC, "test" => REGEXP_TEST }
    regexp::MODULE, StringPrototype: { "match" => STRING_MATCH, "search" => STRING_SEARCH }
    regexp::MODULE, StringPrototype: { "matchAll" => STRING_MATCH_ALL }
    regexp::MODULE, RegExpStringIteratorPrototype: { "next" => REGEXP_ITERATOR_NEXT }
    promise::MODULE, Promise: { "resolve" => PROMISE_RESOLVE }
    promise::MODULE, PromisePrototype: { "catch" => PROMISE_CATCH, "then" => PROMISE_THEN }
};
