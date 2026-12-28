//! The builtins with a leaf form (`ep9_vm` `leaf.rs`): a call instruction answers them with no
//! host frame when nothing can see the difference. The function of the table stays the
//! definition: a form gives the same result for the cases that it takes, and gives every other
//! case back.
//!
//! `Function.prototype.apply` and `call` have a mark with no form: T1 code then leaves such a call
//! to the T0 call path at its first test.
//!
//! The first list below has the constructors, the second the getters, the third the fields of a Date (local
//! time or not, and the function that the getter of `date.rs` uses), the fourth the forms of `short.rs` with
//! their argument counts (`any`: 0, 1 or 2; `list`: any count; `get`: a getter), then the methods.
//!
//! Each mark names the place where the table installs the function (`Math.floor`), and the
//! compiler looks the id up there, so a mark cannot lie on another function.

use core::marker::PhantomData;

use ep9_vm::internals::{DateField, Leaf, Short, ShortList, leaf};
use ep9_vm::{
    BuiltinId, BuiltinModule, Cx, IntrinsicId, IntrinsicValue, Local, PropKey, PropValue,
};

use crate::date::math as fields;
use crate::{
    array, array_buffer, atomics, bigint, boolean, collections, data_view, date, function, global,
    math, number, object, promise, reflect, regexp, short, string, symbol, typed_array,
};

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
            if let (Some(key), PropValue::Builtin(def)) = (text(p.key), p.value)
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

/// The name `key`, if it is one.
const fn text(key: PropKey) -> Option<&'static str> {
    match key {
        PropKey::Str(key) => Some(key),
        PropKey::Atom(atom) => Some(atom.text()),
        PropKey::Symbol(_) => None,
    }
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

/// `forms` in the order of the ids, as [`ep9_vm::BuiltinTable::with_leaves`] asks for.
const fn sorted<const N: usize>(mut forms: [(BuiltinId, Leaf); N]) -> [(BuiltinId, Leaf); N] {
    let mut i = 1;
    while i < N {
        let form = forms[i];
        let mut j = i;
        while j > 0 && forms[j - 1].0.bits() > form.0.bits() {
            forms[j] = forms[j - 1];
            j -= 1;
        }
        forms[j] = form;
        i += 1;
    }
    forms
}

/// The id of the builtin of a line of the fourth list, and its form.
macro_rules! short {
    ($module:path, $target:ident, $name:literal, $form:ident, list) => {{
        struct Form;
        impl ShortList for Form {
            fn answer<'s>(
                cx: &mut Cx<'s>,
                this: Local<'s>,
                args: &[Local<'s>],
            ) -> Option<Local<'s>> {
                short::$form(cx, this, args)
            }
        }
        (
            const { method(&$module, IntrinsicId::$target, $name) },
            Leaf::short_list(PhantomData::<Form>),
        )
    }};
    ($module:path, $target:ident, $name:literal, $form:ident, $count:tt) => {{
        struct Form;
        impl Short for Form {
            fn answer<'s>(
                cx: &mut Cx<'s>,
                this: Local<'s>,
                a: Local<'s>,
                b: Local<'s>,
            ) -> Option<Local<'s>> {
                short::$form(cx, this, a, b)
            }
        }
        short!(@$count, $module, $target, $name)
    }};
    (@any, $module:path, $target:ident, $name:literal) => {
        (
            const { method(&$module, IntrinsicId::$target, $name) },
            Leaf::short_any(PhantomData::<Form>),
        )
    };
    (@get, $module:path, $target:ident, $name:literal) => {
        (
            const { getter(&$module, IntrinsicId::$target, $name) },
            Leaf::short_getter(PhantomData::<Form>),
        )
    };
    (@$count:literal, $module:path, $target:ident, $name:literal) => {
        (
            const { method(&$module, IntrinsicId::$target, $name) },
            Leaf::short($count, PhantomData::<Form>),
        )
    };
}

macro_rules! leaves {
    ([$($ctors:path, $ctor:ident => $of:ident;)*]
     [$($gets:path, $on:ident, $get:literal => $read:ident;)*]
     [$($date:literal, $local:literal, $field:path;)*]
     [$($shorts:path, $short_on:ident, $short_name:literal, $count:tt => $answer:ident;)*]
     $($module:path, $target:ident: { $($name:literal => $form:ident),* $(,)? })*) => {
        &sorted([(ep9_vm::DATE_IDS[0], leaf::DATE_TO_PRIMITIVE), $((
            const { constructor(&$ctors, IntrinsicId::$ctor) },
            leaf::$of,
        ),)* $((
            const { getter(&$gets, IntrinsicId::$on, $get) },
            leaf::$read,
        ),)* $((
            const { method(&date::MODULE, IntrinsicId::DatePrototype, $date) },
            {
                struct Field;
                impl DateField for Field {
                    const LOCAL: bool = $local;
                    fn of(t: f64) -> f64 {
                        $field(t)
                    }
                }
                Leaf::date(PhantomData::<Field>)
            },
        ),)* $(short!($shorts, $short_on, $short_name, $answer, $count),)* $($((
            const { method(&$module, IntrinsicId::$target, $name) },
            leaf::$form,
        ),)*)*])
    };
}

/// The marks of [`crate::TABLE`].
pub(crate) const LEAVES: &[(BuiltinId, Leaf)] = leaves! {
    [string::MODULE, String => STRING;
     number::MODULE, Number => NUMBER;
     collections::MODULE, Map => NEW_MAP;
     collections::MODULE, Set => NEW_SET;
     collections::MODULE, WeakMap => NEW_WEAK_MAP;
     collections::MODULE, WeakSet => NEW_WEAK_SET;]
    [collections::MODULE, MapPrototype, "size" => MAP_SIZE;
     collections::MODULE, SetPrototype, "size" => SET_SIZE;
     regexp::MODULE, RegExpPrototype, "dotAll" => REGEXP_DOT_ALL;
     regexp::MODULE, RegExpPrototype, "global" => REGEXP_GLOBAL;
     regexp::MODULE, RegExpPrototype, "hasIndices" => REGEXP_HAS_INDICES;
     regexp::MODULE, RegExpPrototype, "ignoreCase" => REGEXP_IGNORE_CASE;
     regexp::MODULE, RegExpPrototype, "multiline" => REGEXP_MULTILINE;
     regexp::MODULE, RegExpPrototype, "sticky" => REGEXP_STICKY;
     regexp::MODULE, RegExpPrototype, "unicode" => REGEXP_UNICODE;
     regexp::MODULE, RegExpPrototype, "unicodeSets" => REGEXP_UNICODE_SETS;
     symbol::MODULE, SymbolPrototype, "description" => SYMBOL_DESCRIPTION;
     array_buffer::MODULE, ArrayBufferPrototype, "byteLength" => BUFFER_BYTE_LENGTH;
     array_buffer::MODULE, ArrayBufferPrototype, "detached" => BUFFER_DETACHED;
     data_view::MODULE, DataViewPrototype, "buffer" => VIEW_BUFFER;
     data_view::MODULE, DataViewPrototype, "byteLength" => VIEW_BYTE_LENGTH;
     data_view::MODULE, DataViewPrototype, "byteOffset" => VIEW_BYTE_OFFSET;
     typed_array::MODULE, TypedArrayPrototype, "buffer" => TYPED_BUFFER;
     typed_array::MODULE, TypedArrayPrototype, "byteLength" => TYPED_BYTE_LENGTH;
     typed_array::MODULE, TypedArrayPrototype, "byteOffset" => TYPED_BYTE_OFFSET;
     typed_array::MODULE, TypedArrayPrototype, "length" => TYPED_LENGTH;]
    ["getDate", true, fields::date_from_time;
     "getDay", true, fields::week_day;
     "getFullYear", true, fields::year_from_time;
     "getHours", true, fields::hour_from_time;
     "getMilliseconds", true, fields::ms_from_time;
     "getMinutes", true, fields::min_from_time;
     "getMonth", true, fields::month_from_time;
     "getSeconds", true, fields::sec_from_time;
     "getUTCDate", false, fields::date_from_time;
     "getUTCDay", false, fields::week_day;
     "getUTCFullYear", false, fields::year_from_time;
     "getUTCHours", false, fields::hour_from_time;
     "getUTCMilliseconds", false, fields::ms_from_time;
     "getUTCMinutes", false, fields::min_from_time;
     "getUTCMonth", false, fields::month_from_time;
     "getUTCSeconds", false, fields::sec_from_time;]
    [array::MODULE, Array, "from", any => array_from;
     array::MODULE, ArrayPrototype, "concat", list => array_concat;
     array::MODULE, ArrayPrototype, "reverse", 0 => array_reverse;
     array::MODULE, ArrayPrototype, "shift", 0 => array_shift;
     array::MODULE, ArrayPrototype, "slice", any => array_slice;
     array::MODULE, ArrayPrototype, "splice", list => array_splice;
     array::MODULE, ArrayPrototype, "toReversed", 0 => array_to_reversed;
     array::MODULE, ArrayPrototype, "toSpliced", list => array_to_spliced;
     array::MODULE, ArrayPrototype, "unshift", 1 => array_unshift;
     array::MODULE, ArrayPrototype, "with", 2 => array_with;
     array_buffer::MODULE, ArrayBuffer, "isView", 1 => is_view;
     atomics::MODULE, Atomics, "add", list => atomics_add;
     atomics::MODULE, Atomics, "and", list => atomics_and;
     atomics::MODULE, Atomics, "compareExchange", list => atomics_compare_exchange;
     atomics::MODULE, Atomics, "exchange", list => atomics_exchange;
     atomics::MODULE, Atomics, "load", list => atomics_load;
     atomics::MODULE, Atomics, "or", list => atomics_or;
     atomics::MODULE, Atomics, "store", list => atomics_store;
     atomics::MODULE, Atomics, "sub", list => atomics_sub;
     atomics::MODULE, Atomics, "xor", list => atomics_xor;
     date::MODULE, Date, "UTC", list => date_utc;
     date::MODULE, Date, "now", 0 => date_now;
     date::MODULE, DatePrototype, "setDate", list => set_date;
     date::MODULE, DatePrototype, "setFullYear", list => set_full_year;
     date::MODULE, DatePrototype, "setHours", list => set_hours;
     date::MODULE, DatePrototype, "setMilliseconds", list => set_milliseconds;
     date::MODULE, DatePrototype, "setMinutes", list => set_minutes;
     date::MODULE, DatePrototype, "setMonth", list => set_month;
     date::MODULE, DatePrototype, "setSeconds", list => set_seconds;
     date::MODULE, DatePrototype, "setUTCDate", list => set_utc_date;
     date::MODULE, DatePrototype, "setUTCFullYear", list => set_utc_full_year;
     date::MODULE, DatePrototype, "setUTCHours", list => set_utc_hours;
     date::MODULE, DatePrototype, "setUTCMilliseconds", list => set_utc_milliseconds;
     date::MODULE, DatePrototype, "setUTCMinutes", list => set_utc_minutes;
     date::MODULE, DatePrototype, "setUTCMonth", list => set_utc_month;
     date::MODULE, DatePrototype, "setUTCSeconds", list => set_utc_seconds;
     function::MODULE, FunctionPrototype, "bind", 1 => function_bind;
     object::MODULE, Object, "create", any => object_create;
     object::MODULE, Object, "getOwnPropertyDescriptor", 2 => object_descriptor;
     object::MODULE, Object, "isFrozen", 1 => object_is_closed;
     object::MODULE, Object, "isSealed", 1 => object_is_closed;
     object::MODULE, ObjectPrototype, "propertyIsEnumerable", 1 => object_is_enumerable;
     regexp::MODULE, RegExpPrototype, "flags", get => regexp_flags;
     regexp::MODULE, RegExpPrototype, "source", get => regexp_source;
     typed_array::MODULE, TypedArray, "from", any => typed_from;
     typed_array::MODULE, TypedArray, "of", list => typed_of;
     typed_array::proto::MODULE, TypedArrayPrototype, "fill", 1 => typed_fill;
     typed_array::proto::MODULE, TypedArrayPrototype, "includes", 1 => typed_includes;
     typed_array::proto::MODULE, TypedArrayPrototype, "indexOf", 1 => typed_index_of;
     typed_array::proto::MODULE, TypedArrayPrototype, "set", any => typed_set;
     typed_array::proto::MODULE, TypedArrayPrototype, "slice", any => typed_slice;
     typed_array::proto::MODULE, TypedArrayPrototype, "subarray", any => typed_subarray;
     typed_array::proto::MODULE, TypedArrayPrototype, "with", 2 => typed_with;]
    function::MODULE, FunctionPrototype: { "apply" => FUNCTION_FORWARD, "call" => FUNCTION_FORWARD }
    reflect::MODULE, Reflect: { "construct" => REFLECT_CONSTRUCT }
    math::MODULE, Math: {
        "abs" => MATH_ABS,
        "acos" => MATH_ACOS,
        "acosh" => MATH_ACOSH,
        "asin" => MATH_ASIN,
        "asinh" => MATH_ASINH,
        "atan" => MATH_ATAN,
        "atan2" => MATH_ATAN2,
        "atanh" => MATH_ATANH,
        "cbrt" => MATH_CBRT,
        "ceil" => MATH_CEIL,
        "clz32" => MATH_CLZ32,
        "cos" => MATH_COS,
        "cosh" => MATH_COSH,
        "exp" => MATH_EXP,
        "expm1" => MATH_EXPM1,
        "floor" => MATH_FLOOR,
        "fround" => MATH_FROUND,
        "hypot" => MATH_HYPOT,
        "imul" => MATH_IMUL,
        "log" => MATH_LOG,
        "log10" => MATH_LOG10,
        "log1p" => MATH_LOG1P,
        "log2" => MATH_LOG2,
        "max" => MATH_MAX,
        "min" => MATH_MIN,
        "pow" => MATH_POW,
        "random" => MATH_RANDOM,
        "round" => MATH_ROUND,
        "sign" => MATH_SIGN,
        "sin" => MATH_SIN,
        "sinh" => MATH_SINH,
        "sqrt" => MATH_SQRT,
        "tan" => MATH_TAN,
        "tanh" => MATH_TANH,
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
        "at" => STRING_AT,
        "charAt" => STRING_CHAR_AT,
        "codePointAt" => STRING_CODE_POINT_AT,
        "concat" => STRING_CONCAT,
        "endsWith" => STRING_ENDS_WITH,
        "includes" => STRING_INCLUDES,
        "indexOf" => STRING_INDEX_OF,
        "isWellFormed" => STRING_IS_WELL_FORMED,
        "lastIndexOf" => STRING_LAST_INDEX_OF,
        "padEnd" => STRING_PAD_END,
        "padStart" => STRING_PAD_START,
        "repeat" => STRING_REPEAT,
        "replace" => STRING_REPLACE,
        "slice" => STRING_SLICE,
        "split" => STRING_SPLIT,
        "startsWith" => STRING_STARTS_WITH,
        "substr" => STRING_SUBSTR,
        "substring" => STRING_SUBSTRING,
        "toLowerCase" => STRING_TO_LOWER_CASE,
        "toString" => STRING_VALUE,
        "toUpperCase" => STRING_TO_UPPER_CASE,
        "trim" => STRING_TRIM,
        "trimEnd" => STRING_TRIM_END,
        "trimStart" => STRING_TRIM_START,
        "valueOf" => STRING_VALUE,
    }
    number::MODULE, Number: {
        "isFinite" => NUMBER_IS_FINITE,
        "isInteger" => NUMBER_IS_INTEGER,
        "isNaN" => NUMBER_IS_NAN,
        "isSafeInteger" => NUMBER_IS_SAFE_INTEGER,
        "parseFloat" => PARSE_FLOAT,
        "parseInt" => PARSE_INT,
    }
    number::MODULE, NumberPrototype: { "toString" => NUMBER_TO_STRING, "valueOf" => NUMBER_VALUE }
    global::MODULE, GlobalObject: { "isFinite" => IS_FINITE, "isNaN" => IS_NAN }
    global::MODULE, Error: { "isError" => ERROR_IS_ERROR }
    symbol::MODULE, Symbol: { "for" => SYMBOL_FOR, "keyFor" => SYMBOL_KEY_FOR }
    symbol::MODULE, SymbolPrototype: { "toString" => SYMBOL_TO_STRING }
    bigint::MODULE, BigInt: { "asIntN" => BIGINT_AS_INT_N, "asUintN" => BIGINT_AS_UINT_N }
    boolean::MODULE, BooleanPrototype: { "toString" => BOOLEAN_TO_STRING, "valueOf" => BOOLEAN_VALUE }
    string::MODULE, String: { "fromCharCode" => STRING_FROM_CHAR_CODE }
    array::MODULE, Array: { "isArray" => ARRAY_IS_ARRAY }
    array::MODULE, ArrayPrototype: {
        "at" => ARRAY_AT,
        "includes" => ARRAY_INCLUDES,
        "indexOf" => ARRAY_INDEX_OF,
        "pop" => ARRAY_POP,
    }
    object::MODULE, Object: {
        "assign" => OBJECT_ASSIGN,
        "entries" => OBJECT_ENTRIES,
        "getOwnPropertyNames" => OBJECT_NAMES,
        "getOwnPropertySymbols" => OBJECT_SYMBOLS,
        "getPrototypeOf" => OBJECT_GET_PROTOTYPE_OF,
        "hasOwn" => OBJECT_HAS_OWN,
        "is" => OBJECT_IS,
        "keys" => OBJECT_KEYS,
        "values" => OBJECT_VALUES,
    }
    data_view::MODULE, DataViewPrototype: {
        "getBigInt64" => VIEW_GET_BIGINT64,
        "getBigUint64" => VIEW_GET_BIGUINT64,
        "getFloat16" => VIEW_GET_FLOAT16,
        "getFloat32" => VIEW_GET_FLOAT32,
        "getFloat64" => VIEW_GET_FLOAT64,
        "getInt16" => VIEW_GET_INT16,
        "getInt32" => VIEW_GET_INT32,
        "getInt8" => VIEW_GET_INT8,
        "getUint16" => VIEW_GET_UINT16,
        "getUint32" => VIEW_GET_UINT32,
        "getUint8" => VIEW_GET_UINT8,
        "setBigInt64" => VIEW_SET_BIGINT64,
        "setBigUint64" => VIEW_SET_BIGUINT64,
        "setFloat16" => VIEW_SET_FLOAT16,
        "setFloat32" => VIEW_SET_FLOAT32,
        "setFloat64" => VIEW_SET_FLOAT64,
        "setInt16" => VIEW_SET_INT16,
        "setInt32" => VIEW_SET_INT32,
        "setInt8" => VIEW_SET_INT8,
        "setUint16" => VIEW_SET_UINT16,
        "setUint32" => VIEW_SET_UINT32,
        "setUint8" => VIEW_SET_UINT8,
    }
    date::MODULE, DatePrototype: { "getTime" => DATE_VALUE, "setTime" => DATE_SET_TIME, "valueOf" => DATE_VALUE }
    object::MODULE, ObjectPrototype: { "hasOwnProperty" => OBJECT_HAS_OWN_PROPERTY }
    regexp::MODULE, RegExpPrototype: { "exec" => REGEXP_EXEC, "test" => REGEXP_TEST }
    regexp::MODULE, StringPrototype: { "match" => STRING_MATCH, "search" => STRING_SEARCH }
    regexp::MODULE, StringPrototype: { "matchAll" => STRING_MATCH_ALL }
    regexp::MODULE, RegExpStringIteratorPrototype: { "next" => REGEXP_ITERATOR_NEXT }
    promise::MODULE, Promise: { "resolve" => PROMISE_RESOLVE }
    promise::MODULE, PromisePrototype: { "catch" => PROMISE_CATCH, "then" => PROMISE_THEN }
};
