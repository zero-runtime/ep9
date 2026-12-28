//! The host functions of the VM's own builtin table (`VM_TABLE`, block 0), on the builtin ABI
//! v1 (H20). They live in ep9_vm because they read VM internals (iterator cells, error sites)
//! or are needed before any table: `%Function.prototype%` is the prototype of every function.
//! The other builtins are in `ep9_builtins`.
//!
//! | Function | Spec |
//! |---|---|
//! | `%Function.prototype%` (callable, returns undefined), `Function` (CreateDynamicFunction through the compiler hook, `abi/script.rs`) | §20.2.3, §20.2.1.1 |
//! | `Object`, `Array` (with NewTarget: GetPrototypeFromConstructor) | §20.1.1.1, §23.1.1.1 |
//! | `Error` and the native errors (with InstallErrorCause: an own `cause` from `options.cause`) | §20.5.1.1, §20.5.6.1.1, §20.5.8.1 |
//! | `Object.prototype.toString`, `valueOf` (ToObject) | §20.1.3.6, §20.1.3.7 |
//! | `Error.prototype.toString` | §20.5.3.4 |
//! | `Error.prototype.stack` (an accessor {e: false, c: true}: get, the stack text of an object with `[[ErrorData]]`; set, SetterThatIgnoresPrototypeProperties with a string; form H, see `error_stack_get`) | error-stack-accessor (Stage 3) |
//! | `Array.prototype.join`, `toString` (ToObject, then `join` or %Object.prototype.toString%), `push` (generic: any object, through `[[Set]]`) | §23.1.3.18, §23.1.3.36, §23.1.3.23 |
//! | `Array.prototype.values` = `Array.prototype[@@iterator]`, `keys`, `entries`, %ArrayIteratorPrototype%.next | §23.1.3.38, §23.1.3.40, §23.1.3.19, §23.1.3.5, §23.1.5.2.1 |
//! | `Array.prototype[@@unscopables]` (a null-prototype object of 16 `true` keys; no function) | §23.1.3.41 |
//! | `String.prototype[@@iterator]`, %StringIteratorPrototype%.next | §22.1.3.36, §22.1.5.2.1 |
//! | `%Iterator.prototype%[@@iterator]`; `%Iterator.prototype%[@@toStringTag]` (an accessor: get "Iterator", set SetterThatIgnoresPrototypeProperties, ES2025) | §27.1.2.1, §27.1.4.14 |
//! | `Function.prototype[@@hasInstance]` (OrdinaryHasInstance; `instanceof` runs it without a call, `property::instance_of`) | §20.2.3.6 |
//! | `%GeneratorFunction%`, `%GeneratorPrototype%` `next`/`return`/`throw`, `%AsyncFunction%` (`generator.rs`; `%GeneratorFunction%` compiles through the compiler hook like `Function`, `abi/script.rs`; `%AsyncFunction%` is CreateDynamicFunction of kind async through the same hook, M3-P1 ASYNC) | §27.3.1.1, §27.5.1.2-4, §27.7.1.1 |
//! | `%AsyncGeneratorFunction%`, `%AsyncGeneratorPrototype%` `next`/`return`/`throw`, `%AsyncIteratorPrototype%[@@asyncIterator]`, `%AsyncFromSyncIteratorPrototype%` `next`/`return`/`throw` (`generator.rs`, M3-P2 ASYNCGEN; `%AsyncGeneratorFunction%` compiles through the compiler hook like `Function`) | §27.4.1.1, §27.6.1.2-4, §27.1.3.1, §27.1.6.2.1-3 |
//! | `%eval%`, the global `eval` (indirect eval; direct eval is `interp/slow/eval.rs`), through the compiler hook (`abi/script.rs`) | §19.2.1 |
//! | `%ThrowTypeError%` (the strict arguments `callee` accessor; `arguments.rs` sets its attributes) | §10.2.4.1 |
//! | `Function.prototype.caller`, `Function.prototype.arguments` (accessors; one getter and one setter for both keys, which throw the TypeError of %ThrowTypeError% but for a non-strict ordinary function: there the getter gives the calling function or null, and the setter does nothing) | §10.2.4; web legacy (SpiderMonkey's CallerGetter) |
//!
//! The built-in iterators are ITERATOR cells (object.rs): the iterated value, the next index
//! and the iteration kind (`object::iter_kind`). The iterated value tells an array iterator
//! from a string iterator, so each `next` checks its receiver (GeneratorValidate's brand)
//! from it; the kind field says what an array iterator yields:
//!
//! | Iterator | Iterated value | Kind | Yields | Done | Executing |
//! |---|---|---|---|---|---|
//! | array (`CreateArrayIterator`) | an object: an Array, or any array-like (`LengthOfArrayLike`) | values (`values`, `[@@iterator]`), keys (`keys`), entries (`entries`) | the element; the index; `[index, element]` | undefined | null, while `next` runs user code (getters, `valueOf`) |
//! | string (`CreateStringIterator`) | a string primitive | values | the code point | the empty string | never: its `next` runs no user code |
//!
//! A `next` on an executing iterator throws a TypeError (GeneratorValidate, §27.5.3.2).
//!
//! `interp/slow/iter.rs` (GetIterator, spread) makes the same cells (kind values) without
//! calling `values` or `[@@iterator]` while the method it finds is the intrinsic; the
//! iterators of `keys` and `entries` take the generic protocol there (their `[@@iterator]` is
//! `%Iterator.prototype%[@@iterator]`).

use ep9_value::JsResult;

use crate::abi::{Args, Cx as HostCx, Local, ready};
use crate::atoms::Atom;
use crate::builtins::{
    self, BuiltinDef, BuiltinModule, BuiltinTable, ConstValue, IntrinsicDef, IntrinsicId,
    IntrinsicValue, ObjectProps, PropAttrs, PropDef, PropKey, PropValue, WellKnownSymbol,
};
use crate::conv::{self, num};
use crate::error;
use crate::frame::{FALSE, NULL, TRUE, UNDEFINED, int32_bits, int32_of};
use crate::interp::Cx;
use crate::kinds::{self, is_callable, is_string};
use crate::object::{self, attr, is_array, is_object, own_define};
use crate::property;
use crate::runtime::{ErrorKind, Root, Runtime, val};
use crate::string::{self, MAX_STRING_LENGTH};
use crate::{generator, symbol, wrapper};

// ---- the VM table ------------------------------------------------------------------------------

/// The definition indices of the VM module (block 0). Append-only: the golden
/// `crates/ep9_vm/tests/golden/vm-builtin-ids.txt` pins them (H20, W4-BUILTIN-IDS).
pub(crate) mod vm {
    /// `%Function.prototype%` itself (made by `realm::init`, before every other function).
    pub const FUNCTION_PROTOTYPE: u16 = 0;
    pub const FUNCTION: u16 = 1;
    pub const OBJECT: u16 = 2;
    pub const OBJECT_TO_STRING: u16 = 3;
    pub const OBJECT_VALUE_OF: u16 = 4;
    pub const ARRAY: u16 = 5;
    pub const ARRAY_JOIN: u16 = 6;
    pub const ARRAY_TO_STRING: u16 = 7;
    pub const ARRAY_PUSH: u16 = 8;
    pub const ITERATOR_NEXT: u16 = 9;
    pub const ERROR: u16 = 10;
    pub const TYPE_ERROR: u16 = 11;
    pub const RANGE_ERROR: u16 = 12;
    pub const REFERENCE_ERROR: u16 = 13;
    pub const SYNTAX_ERROR: u16 = 14;
    pub const EVAL_ERROR: u16 = 15;
    pub const URI_ERROR: u16 = 16;
    pub const ERROR_TO_STRING: u16 = 17;
    /// `Array.prototype.values`, also `Array.prototype[@@iterator]` (one function object).
    pub const ARRAY_VALUES: u16 = 18;
    /// `String.prototype[@@iterator]`.
    pub const STRING_ITERATOR: u16 = 19;
    /// `%Iterator.prototype%[@@iterator]`.
    pub const ITERATOR_ITERATOR: u16 = 20;
    pub const STRING_ITERATOR_NEXT: u16 = 21;
    // ---- M2-P0: stubs until their owners fill them (generator.rs, P1-GEN-VM; eval, P3) ----
    /// `%GeneratorFunction%`.
    pub const GENERATOR_FUNCTION: u16 = 22;
    /// `%GeneratorPrototype%.next`.
    pub const GENERATOR_NEXT: u16 = 23;
    /// `%GeneratorPrototype%.return`.
    pub const GENERATOR_RETURN: u16 = 24;
    /// `%GeneratorPrototype%.throw`.
    pub const GENERATOR_THROW: u16 = 25;
    /// `%AsyncFunction%` (month 3).
    pub const ASYNC_FUNCTION: u16 = 26;
    /// `%eval%`, also the global `eval` (P3-EVAL-VM).
    pub const EVAL: u16 = 27;
    // ---- M2-P4 (B-ARRAY) ----
    /// `Array.prototype.keys`.
    pub const ARRAY_KEYS: u16 = 28;
    /// `Array.prototype.entries`.
    pub const ARRAY_ENTRIES: u16 = 29;
    // ---- M2-P5 (VM-SMALL) ----
    /// `Function.prototype[@@hasInstance]` (`property::instance_of` runs it without a call).
    pub const FUNCTION_HAS_INSTANCE: u16 = 30;
    /// The getter of `%Iterator.prototype%[@@toStringTag]`.
    pub const ITERATOR_TO_STRING_TAG_GET: u16 = 31;
    /// The setter of `%Iterator.prototype%[@@toStringTag]`.
    pub const ITERATOR_TO_STRING_TAG_SET: u16 = 32;
    // ---- M3-P2 (ASYNCGEN, step 1 of the shared lines): async generators (§27.4, §27.6) and
    // async iteration (§27.1.3, §27.1.6); `generator.rs` ----
    /// `%AsyncGeneratorFunction%`.
    pub const ASYNC_GENERATOR_FUNCTION: u16 = 33;
    /// `%AsyncGeneratorPrototype%.next`.
    pub const ASYNC_GENERATOR_NEXT: u16 = 34;
    /// `%AsyncGeneratorPrototype%.return`.
    pub const ASYNC_GENERATOR_RETURN: u16 = 35;
    /// `%AsyncGeneratorPrototype%.throw`.
    pub const ASYNC_GENERATOR_THROW: u16 = 36;
    /// `%AsyncIteratorPrototype%[@@asyncIterator]`.
    pub const ASYNC_ITERATOR_ITERATOR: u16 = 37;
    /// `%AsyncFromSyncIteratorPrototype%.next`.
    pub const ASYNC_FROM_SYNC_NEXT: u16 = 38;
    /// `%AsyncFromSyncIteratorPrototype%.return`.
    pub const ASYNC_FROM_SYNC_RETURN: u16 = 39;
    /// `%AsyncFromSyncIteratorPrototype%.throw`.
    pub const ASYNC_FROM_SYNC_THROW: u16 = 40;
    // ---- M3-P2 (VM-ARGS, step 2 of the shared lines) ----
    /// `%ThrowTypeError%` (§10.2.4.1): the `callee` accessor of an unmapped arguments object
    /// (`arguments.rs` gives it its attributes on first use).
    pub const THROW_TYPE_ERROR: u16 = 41;
    // ---- M7-P2 (SPEC-D fixer need F1) ----
    /// The getter of the `%Function.prototype%` accessors `caller` and `arguments` (§10.2.4).
    pub const RESTRICTED_GET: u16 = 42;
    /// The setter of the `%Function.prototype%` accessors `caller` and `arguments`.
    pub const RESTRICTED_SET: u16 = 43;
    // ---- M7-P4 (SPEC-BUILTINS3, route ERROR-STACK) ----
    /// The getter of `%Error.prototype%.stack` (error-stack-accessor).
    pub const ERROR_STACK_GET: u16 = 44;
    /// The setter of `%Error.prototype%.stack`.
    pub const ERROR_STACK_SET: u16 = 45;
}

/// The VM's block.
pub(crate) const VM_BLOCK: u8 = 0;

const VM_DEFS: &[BuiltinDef] = &[
    BuiltinDef::method("", 0, function_prototype),
    BuiltinDef::constructor("Function", 1, function_constructor),
    BuiltinDef::constructor("Object", 1, object_constructor),
    BuiltinDef::method("toString", 0, object_to_string),
    BuiltinDef::method("valueOf", 0, object_value_of),
    BuiltinDef::constructor("Array", 1, array_constructor),
    BuiltinDef::method("join", 1, array_join),
    BuiltinDef::method("toString", 0, array_to_string),
    BuiltinDef::method("push", 1, array_push),
    BuiltinDef::method("next", 0, iterator_next),
    BuiltinDef::constructor("Error", 1, error_ctor),
    BuiltinDef::constructor("TypeError", 1, type_error_ctor),
    BuiltinDef::constructor("RangeError", 1, range_error_ctor),
    BuiltinDef::constructor("ReferenceError", 1, reference_error_ctor),
    BuiltinDef::constructor("SyntaxError", 1, syntax_error_ctor),
    BuiltinDef::constructor("EvalError", 1, eval_error_ctor),
    BuiltinDef::constructor("URIError", 1, uri_error_ctor),
    BuiltinDef::method("toString", 0, error_to_string),
    BuiltinDef::method("values", 0, array_values),
    BuiltinDef::method("[Symbol.iterator]", 0, string_iterator),
    BuiltinDef::method("[Symbol.iterator]", 0, iterator_iterator),
    BuiltinDef::method("next", 0, string_iterator_next),
    BuiltinDef::constructor("GeneratorFunction", 1, generator::generator_function),
    BuiltinDef::method("next", 1, generator::generator_next),
    BuiltinDef::method("return", 1, generator::generator_return),
    BuiltinDef::method("throw", 1, generator::generator_throw),
    BuiltinDef::constructor("AsyncFunction", 1, generator::async_function),
    BuiltinDef::method("eval", 1, eval),
    BuiltinDef::method("keys", 0, array_keys),
    BuiltinDef::method("entries", 0, array_entries),
    BuiltinDef::method("[Symbol.hasInstance]", 1, function_has_instance),
    BuiltinDef::getter("[Symbol.toStringTag]", iterator_to_string_tag_get),
    BuiltinDef::setter("[Symbol.toStringTag]", iterator_to_string_tag_set),
    BuiltinDef::constructor(
        "AsyncGeneratorFunction",
        1,
        generator::async_generator_function,
    ),
    BuiltinDef::method("next", 1, generator::async_generator_next),
    BuiltinDef::method("return", 1, generator::async_generator_return),
    BuiltinDef::method("throw", 1, generator::async_generator_throw),
    BuiltinDef::method(
        "[Symbol.asyncIterator]",
        0,
        generator::async_iterator_iterator,
    ),
    BuiltinDef::method("next", 1, generator::async_from_sync_next),
    BuiltinDef::method("return", 1, generator::async_from_sync_return),
    BuiltinDef::method("throw", 1, generator::async_from_sync_throw),
    BuiltinDef::method("", 0, throw_type_error),
    BuiltinDef::getter("caller", restricted_function_get),
    BuiltinDef::setter("caller", restricted_function_property),
    BuiltinDef::getter("stack", error_stack_get),
    BuiltinDef::setter("stack", error_stack_set),
];

const VM_INTRINSICS: &[IntrinsicDef] = &[
    // Core: `realm::init` makes it from this builtin before any other function.
    IntrinsicDef {
        id: IntrinsicId::FunctionPrototype,
        value: IntrinsicValue::Builtin(vm::FUNCTION_PROTOTYPE),
    },
    IntrinsicDef {
        id: IntrinsicId::Function,
        value: IntrinsicValue::Builtin(vm::FUNCTION),
    },
    IntrinsicDef {
        id: IntrinsicId::Object,
        value: IntrinsicValue::Builtin(vm::OBJECT),
    },
    IntrinsicDef {
        id: IntrinsicId::Array,
        value: IntrinsicValue::Builtin(vm::ARRAY),
    },
    IntrinsicDef {
        id: IntrinsicId::Error,
        value: IntrinsicValue::Builtin(vm::ERROR),
    },
    IntrinsicDef {
        id: IntrinsicId::TypeError,
        value: IntrinsicValue::Builtin(vm::TYPE_ERROR),
    },
    IntrinsicDef {
        id: IntrinsicId::RangeError,
        value: IntrinsicValue::Builtin(vm::RANGE_ERROR),
    },
    IntrinsicDef {
        id: IntrinsicId::ReferenceError,
        value: IntrinsicValue::Builtin(vm::REFERENCE_ERROR),
    },
    IntrinsicDef {
        id: IntrinsicId::SyntaxError,
        value: IntrinsicValue::Builtin(vm::SYNTAX_ERROR),
    },
    IntrinsicDef {
        id: IntrinsicId::EvalError,
        value: IntrinsicValue::Builtin(vm::EVAL_ERROR),
    },
    IntrinsicDef {
        id: IntrinsicId::UriError,
        value: IntrinsicValue::Builtin(vm::URI_ERROR),
    },
    // §22.1.5.2: an ordinary object whose [[Prototype]] is %Iterator.prototype%.
    IntrinsicDef {
        id: IntrinsicId::StringIteratorPrototype,
        value: IntrinsicValue::Object {
            proto: Some(IntrinsicId::IteratorPrototype),
        },
    },
    // M2-P0. Their `[[Prototype]]` is %Function% (§27.3.2, §27.7.2): a table gives a builtin
    // %Function.prototype%, so `builtins::install` sets it after step (2) (M2-P1-GENFN-PROTO).
    IntrinsicDef {
        id: IntrinsicId::GeneratorFunction,
        value: IntrinsicValue::Builtin(vm::GENERATOR_FUNCTION),
    },
    // §27.3.3: an ordinary object whose [[Prototype]] is %Function.prototype%.
    IntrinsicDef {
        id: IntrinsicId::GeneratorFunctionPrototype,
        value: IntrinsicValue::Object {
            proto: Some(IntrinsicId::FunctionPrototype),
        },
    },
    // §27.5.1: an ordinary object whose [[Prototype]] is %Iterator.prototype%.
    IntrinsicDef {
        id: IntrinsicId::GeneratorPrototype,
        value: IntrinsicValue::Object {
            proto: Some(IntrinsicId::IteratorPrototype),
        },
    },
    IntrinsicDef {
        id: IntrinsicId::AsyncFunction,
        value: IntrinsicValue::Builtin(vm::ASYNC_FUNCTION),
    },
    // §27.7.3: an ordinary object whose [[Prototype]] is %Function.prototype%.
    IntrinsicDef {
        id: IntrinsicId::AsyncFunctionPrototype,
        value: IntrinsicValue::Object {
            proto: Some(IntrinsicId::FunctionPrototype),
        },
    },
    IntrinsicDef {
        id: IntrinsicId::Eval,
        value: IntrinsicValue::Builtin(vm::EVAL),
    },
    // M3-P2 (ASYNCGEN). §27.1.3: an ordinary object whose [[Prototype]] is
    // %Object.prototype%.
    IntrinsicDef {
        id: IntrinsicId::AsyncIteratorPrototype,
        value: IntrinsicValue::Object {
            proto: Some(IntrinsicId::ObjectPrototype),
        },
    },
    // Its `[[Prototype]]` is %Function% (§27.4.2): set by `builtins::install` after step (2),
    // as for %GeneratorFunction%.
    IntrinsicDef {
        id: IntrinsicId::AsyncGeneratorFunction,
        value: IntrinsicValue::Builtin(vm::ASYNC_GENERATOR_FUNCTION),
    },
    // §27.4.3: an ordinary object whose [[Prototype]] is %Function.prototype%.
    IntrinsicDef {
        id: IntrinsicId::AsyncGeneratorFunctionPrototype,
        value: IntrinsicValue::Object {
            proto: Some(IntrinsicId::FunctionPrototype),
        },
    },
    // §27.6.1: an ordinary object whose [[Prototype]] is %AsyncIteratorPrototype%.
    IntrinsicDef {
        id: IntrinsicId::AsyncGeneratorPrototype,
        value: IntrinsicValue::Object {
            proto: Some(IntrinsicId::AsyncIteratorPrototype),
        },
    },
    // §27.1.6.2: an ordinary object whose [[Prototype]] is %AsyncIteratorPrototype%.
    IntrinsicDef {
        id: IntrinsicId::AsyncFromSyncIteratorPrototype,
        value: IntrinsicValue::Object {
            proto: Some(IntrinsicId::AsyncIteratorPrototype),
        },
    },
    // M2-P5. §23.1.3.41: OrdinaryObjectCreate(null).
    IntrinsicDef {
        id: IntrinsicId::ArrayUnscopables,
        value: IntrinsicValue::Object { proto: None },
    },
    // M3-P2 (VM-ARGS). §10.2.4.1: an anonymous built-in function.
    IntrinsicDef {
        id: IntrinsicId::ThrowTypeError,
        value: IntrinsicValue::Builtin(vm::THROW_TYPE_ERROR),
    },
    // M9-P4 SPEC-LISTS: the function object of `Array.prototype.toString`, which
    // `%TypedArray.prototype%.toString` also holds (`sec-%typedarray%.prototype.tostring`).
    IntrinsicDef {
        id: IntrinsicId::ArrayPrototypeToString,
        value: IntrinsicValue::Builtin(vm::ARRAY_TO_STRING),
    },
];

const PROTOTYPE: PropKey = PropKey::Atom(Atom::Prototype);
const CONSTRUCTOR: PropKey = PropKey::Atom(Atom::Constructor);
const TO_STRING: PropKey = PropKey::Atom(Atom::ToStringKey);
const NEXT: PropKey = PropKey::Atom(Atom::Next);
const VALUES: PropKey = PropKey::Str("values");
const ITERATOR: PropKey = PropKey::Symbol(WellKnownSymbol::ITERATOR);
const ASYNC_ITERATOR: PropKey = PropKey::Symbol(WellKnownSymbol::ASYNC_ITERATOR);
const TO_STRING_TAG: PropKey = PropKey::Symbol(WellKnownSymbol::TO_STRING_TAG);
const HAS_INSTANCE: PropKey = PropKey::Symbol(WellKnownSymbol::HAS_INSTANCE);
const UNSCOPABLES: PropKey = PropKey::Symbol(WellKnownSymbol::UNSCOPABLES);

/// `key` = true {w, e, c}: one entry of `%Array.prototype%[@@unscopables]` (§23.1.3.41,
/// CreateDataPropertyOrThrow).
const fn unscopable(key: &'static str) -> PropDef {
    PropDef::constant(PropKey::Str(key), ConstValue::Bool(true), PropAttrs::ALL)
}

/// `@@toStringTag` = `tag` ({c}, §18): the tag of `Object.prototype.toString` (step 15).
const fn to_string_tag(tag: &'static str) -> PropDef {
    PropDef::constant(TO_STRING_TAG, ConstValue::Str(tag), PropAttrs::CONFIGURABLE)
}

/// `C.prototype = P` ({}): a builtin constructor's `prototype` (§20.1.2.20 and the others).
const fn prototype_of(p: IntrinsicId) -> [PropDef; 1] {
    [PropDef::intrinsic(PROTOTYPE, p, PropAttrs::NONE)]
}

/// The `name`, `message` and `constructor` of a native error prototype (§20.5.6.3).
const fn native_error_proto(name: &'static str, ctor: u16) -> [PropDef; 3] {
    [
        PropDef::constant(
            PropKey::Atom(Atom::Name),
            ConstValue::Str(name),
            PropAttrs::METHOD,
        ),
        PropDef::constant(
            PropKey::Atom(Atom::Message),
            ConstValue::Str(""),
            PropAttrs::METHOD,
        ),
        PropDef::method(CONSTRUCTOR, ctor),
    ]
}

const VM_PROPS: &[ObjectProps] = &[
    // §19.1 value properties, then the constructors (the week-3 order, then `Function`).
    ObjectProps {
        target: IntrinsicId::GlobalObject,
        props: &[
            PropDef::intrinsic(
                PropKey::Atom(Atom::GlobalThis),
                IntrinsicId::GlobalObject,
                PropAttrs::METHOD,
            ),
            PropDef::constant(
                PropKey::Atom(Atom::Undefined),
                ConstValue::Undefined,
                PropAttrs::NONE,
            ),
            PropDef::constant(
                PropKey::Atom(Atom::NaN),
                ConstValue::Number(f64::NAN),
                PropAttrs::NONE,
            ),
            PropDef::constant(
                PropKey::Atom(Atom::Infinity),
                ConstValue::Number(f64::INFINITY),
                PropAttrs::NONE,
            ),
            PropDef::method(PropKey::Str("Object"), vm::OBJECT),
            PropDef::method(PropKey::Str("Array"), vm::ARRAY),
            PropDef::method(PropKey::Str("Error"), vm::ERROR),
            PropDef::method(PropKey::Str("TypeError"), vm::TYPE_ERROR),
            PropDef::method(PropKey::Str("RangeError"), vm::RANGE_ERROR),
            PropDef::method(PropKey::Str("ReferenceError"), vm::REFERENCE_ERROR),
            PropDef::method(PropKey::Str("SyntaxError"), vm::SYNTAX_ERROR),
            PropDef::method(PropKey::Str("EvalError"), vm::EVAL_ERROR),
            PropDef::method(PropKey::Str("URIError"), vm::URI_ERROR),
            PropDef::method(PropKey::Str("Function"), vm::FUNCTION),
            // §19.2.1: {w, c} (P3-EVAL-VM; C19 kept it out until the VM ran eval code).
            PropDef::method(PropKey::Str("eval"), vm::EVAL),
        ],
    },
    ObjectProps {
        target: IntrinsicId::ObjectPrototype,
        props: &[
            PropDef::method(TO_STRING, vm::OBJECT_TO_STRING),
            PropDef::method(PropKey::Atom(Atom::ValueOf), vm::OBJECT_VALUE_OF),
            PropDef::method(CONSTRUCTOR, vm::OBJECT),
        ],
    },
    ObjectProps {
        target: IntrinsicId::Object,
        props: &prototype_of(IntrinsicId::ObjectPrototype),
    },
    ObjectProps {
        target: IntrinsicId::FunctionPrototype,
        props: &[
            PropDef::method(CONSTRUCTOR, vm::FUNCTION),
            // §20.2.3.6: {w: false, e: false, c: false}.
            PropDef {
                key: HAS_INSTANCE,
                value: PropValue::Builtin(vm::FUNCTION_HAS_INSTANCE),
                attrs: PropAttrs::NONE,
            },
            // §10.2.4 AddRestrictedFunctionProperties(%Function.prototype%) steps 3-4: {e:
            // false, c: true}, one getter and one setter for both keys (the legacy form of
            // `restricted_function_get` and `restricted_function_property`).
            PropDef::accessor(
                PropKey::Str("caller"),
                Some(vm::RESTRICTED_GET),
                Some(vm::RESTRICTED_SET),
            ),
            PropDef::accessor(
                PropKey::Str("arguments"),
                Some(vm::RESTRICTED_GET),
                Some(vm::RESTRICTED_SET),
            ),
        ],
    },
    ObjectProps {
        target: IntrinsicId::Function,
        props: &prototype_of(IntrinsicId::FunctionPrototype),
    },
    ObjectProps {
        target: IntrinsicId::ArrayPrototype,
        props: &[
            PropDef::method(PropKey::Str("join"), vm::ARRAY_JOIN),
            PropDef::method(TO_STRING, vm::ARRAY_TO_STRING),
            PropDef::method(PropKey::Str("push"), vm::ARRAY_PUSH),
            PropDef::method(CONSTRUCTOR, vm::ARRAY),
            PropDef::method(VALUES, vm::ARRAY_VALUES),
            // §23.1.3.40: the same function object as `values`.
            PropDef::alias(ITERATOR, VALUES, PropAttrs::METHOD),
            PropDef::method(PropKey::Str("keys"), vm::ARRAY_KEYS),
            PropDef::method(PropKey::Str("entries"), vm::ARRAY_ENTRIES),
            // §23.1.3.41: {w: false, e: false, c: true}.
            PropDef::intrinsic(
                UNSCOPABLES,
                IntrinsicId::ArrayUnscopables,
                PropAttrs::CONFIGURABLE,
            ),
        ],
    },
    // §23.1.3.41 steps 2-18, in spec (and node) order.
    ObjectProps {
        target: IntrinsicId::ArrayUnscopables,
        props: &[
            unscopable("at"),
            unscopable("copyWithin"),
            unscopable("entries"),
            unscopable("fill"),
            unscopable("find"),
            unscopable("findIndex"),
            unscopable("findLast"),
            unscopable("findLastIndex"),
            unscopable("flat"),
            unscopable("flatMap"),
            unscopable("includes"),
            unscopable("keys"),
            unscopable("toReversed"),
            unscopable("toSorted"),
            unscopable("toSpliced"),
            unscopable("values"),
        ],
    },
    ObjectProps {
        target: IntrinsicId::Array,
        props: &prototype_of(IntrinsicId::ArrayPrototype),
    },
    ObjectProps {
        target: IntrinsicId::IteratorPrototype,
        props: &[
            PropDef::method(ITERATOR, vm::ITERATOR_ITERATOR),
            // §27.1.4.14 (ES2025): an accessor {e: false, c: true}, not a data property.
            PropDef::accessor(
                TO_STRING_TAG,
                Some(vm::ITERATOR_TO_STRING_TAG_GET),
                Some(vm::ITERATOR_TO_STRING_TAG_SET),
            ),
        ],
    },
    ObjectProps {
        target: IntrinsicId::ArrayIteratorPrototype,
        props: &[
            PropDef::method(NEXT, vm::ITERATOR_NEXT),
            to_string_tag("Array Iterator"),
        ],
    },
    ObjectProps {
        target: IntrinsicId::StringIteratorPrototype,
        props: &[
            PropDef::method(NEXT, vm::STRING_ITERATOR_NEXT),
            to_string_tag("String Iterator"),
        ],
    },
    ObjectProps {
        target: IntrinsicId::StringPrototype,
        props: &[PropDef::method(ITERATOR, vm::STRING_ITERATOR)],
    },
    ObjectProps {
        target: IntrinsicId::ErrorPrototype,
        props: &[
            PropDef::method(TO_STRING, vm::ERROR_TO_STRING),
            PropDef::constant(
                PropKey::Atom(Atom::Name),
                ConstValue::Str("Error"),
                PropAttrs::METHOD,
            ),
            PropDef::constant(
                PropKey::Atom(Atom::Message),
                ConstValue::Str(""),
                PropAttrs::METHOD,
            ),
            PropDef::method(CONSTRUCTOR, vm::ERROR),
            // error-stack-accessor: an accessor {e: false, c: true}.
            PropDef::accessor(
                PropKey::Atom(Atom::Stack),
                Some(vm::ERROR_STACK_GET),
                Some(vm::ERROR_STACK_SET),
            ),
        ],
    },
    ObjectProps {
        target: IntrinsicId::Error,
        props: &prototype_of(IntrinsicId::ErrorPrototype),
    },
    ObjectProps {
        target: IntrinsicId::TypeErrorPrototype,
        props: &native_error_proto("TypeError", vm::TYPE_ERROR),
    },
    ObjectProps {
        target: IntrinsicId::TypeError,
        props: &prototype_of(IntrinsicId::TypeErrorPrototype),
    },
    ObjectProps {
        target: IntrinsicId::RangeErrorPrototype,
        props: &native_error_proto("RangeError", vm::RANGE_ERROR),
    },
    ObjectProps {
        target: IntrinsicId::RangeError,
        props: &prototype_of(IntrinsicId::RangeErrorPrototype),
    },
    ObjectProps {
        target: IntrinsicId::ReferenceErrorPrototype,
        props: &native_error_proto("ReferenceError", vm::REFERENCE_ERROR),
    },
    ObjectProps {
        target: IntrinsicId::ReferenceError,
        props: &prototype_of(IntrinsicId::ReferenceErrorPrototype),
    },
    ObjectProps {
        target: IntrinsicId::SyntaxErrorPrototype,
        props: &native_error_proto("SyntaxError", vm::SYNTAX_ERROR),
    },
    ObjectProps {
        target: IntrinsicId::SyntaxError,
        props: &prototype_of(IntrinsicId::SyntaxErrorPrototype),
    },
    ObjectProps {
        target: IntrinsicId::EvalErrorPrototype,
        props: &native_error_proto("EvalError", vm::EVAL_ERROR),
    },
    ObjectProps {
        target: IntrinsicId::EvalError,
        props: &prototype_of(IntrinsicId::EvalErrorPrototype),
    },
    ObjectProps {
        target: IntrinsicId::UriErrorPrototype,
        props: &native_error_proto("URIError", vm::URI_ERROR),
    },
    ObjectProps {
        target: IntrinsicId::UriError,
        props: &prototype_of(IntrinsicId::UriErrorPrototype),
    },
    // ---- M2-P0: generators (§27.3, §27.5) and async functions (§27.7) ----
    ObjectProps {
        target: IntrinsicId::GeneratorFunction,
        props: &prototype_of(IntrinsicId::GeneratorFunctionPrototype),
    },
    ObjectProps {
        target: IntrinsicId::GeneratorFunctionPrototype,
        props: &[
            // §27.3.3.1, §27.3.3.2: {c}.
            PropDef {
                key: CONSTRUCTOR,
                value: PropValue::Builtin(vm::GENERATOR_FUNCTION),
                attrs: PropAttrs::CONFIGURABLE,
            },
            PropDef::intrinsic(
                PROTOTYPE,
                IntrinsicId::GeneratorPrototype,
                PropAttrs::CONFIGURABLE,
            ),
            to_string_tag("GeneratorFunction"),
        ],
    },
    ObjectProps {
        target: IntrinsicId::GeneratorPrototype,
        props: &[
            // §27.5.1.1: {c}.
            PropDef::intrinsic(
                CONSTRUCTOR,
                IntrinsicId::GeneratorFunctionPrototype,
                PropAttrs::CONFIGURABLE,
            ),
            PropDef::method(NEXT, vm::GENERATOR_NEXT),
            PropDef::method(PropKey::Str("return"), vm::GENERATOR_RETURN),
            PropDef::method(PropKey::Str("throw"), vm::GENERATOR_THROW),
            to_string_tag("Generator"),
        ],
    },
    ObjectProps {
        target: IntrinsicId::AsyncFunction,
        props: &prototype_of(IntrinsicId::AsyncFunctionPrototype),
    },
    ObjectProps {
        target: IntrinsicId::AsyncFunctionPrototype,
        props: &[
            // §27.7.3.1: {c}.
            PropDef {
                key: CONSTRUCTOR,
                value: PropValue::Builtin(vm::ASYNC_FUNCTION),
                attrs: PropAttrs::CONFIGURABLE,
            },
            to_string_tag("AsyncFunction"),
        ],
    },
    // ---- M3-P2 (ASYNCGEN): async iteration (§27.1.3, §27.1.6) and async generators (§27.4,
    // §27.6) ----
    ObjectProps {
        target: IntrinsicId::AsyncIteratorPrototype,
        props: &[PropDef::method(ASYNC_ITERATOR, vm::ASYNC_ITERATOR_ITERATOR)],
    },
    ObjectProps {
        target: IntrinsicId::AsyncGeneratorFunction,
        props: &prototype_of(IntrinsicId::AsyncGeneratorFunctionPrototype),
    },
    ObjectProps {
        target: IntrinsicId::AsyncGeneratorFunctionPrototype,
        props: &[
            // §27.4.3.1, §27.4.3.2: {c}.
            PropDef {
                key: CONSTRUCTOR,
                value: PropValue::Builtin(vm::ASYNC_GENERATOR_FUNCTION),
                attrs: PropAttrs::CONFIGURABLE,
            },
            PropDef::intrinsic(
                PROTOTYPE,
                IntrinsicId::AsyncGeneratorPrototype,
                PropAttrs::CONFIGURABLE,
            ),
            to_string_tag("AsyncGeneratorFunction"),
        ],
    },
    ObjectProps {
        target: IntrinsicId::AsyncGeneratorPrototype,
        props: &[
            // §27.6.1.1: {c}.
            PropDef::intrinsic(
                CONSTRUCTOR,
                IntrinsicId::AsyncGeneratorFunctionPrototype,
                PropAttrs::CONFIGURABLE,
            ),
            PropDef::method(NEXT, vm::ASYNC_GENERATOR_NEXT),
            PropDef::method(PropKey::Str("return"), vm::ASYNC_GENERATOR_RETURN),
            PropDef::method(PropKey::Str("throw"), vm::ASYNC_GENERATOR_THROW),
            to_string_tag("AsyncGenerator"),
        ],
    },
    ObjectProps {
        target: IntrinsicId::AsyncFromSyncIteratorPrototype,
        props: &[
            PropDef::method(NEXT, vm::ASYNC_FROM_SYNC_NEXT),
            PropDef::method(PropKey::Str("return"), vm::ASYNC_FROM_SYNC_RETURN),
            PropDef::method(PropKey::Str("throw"), vm::ASYNC_FROM_SYNC_THROW),
        ],
    },
];

/// The VM module: block 0.
pub(crate) const VM_MODULE: BuiltinModule = BuiltinModule {
    name: "vm",
    block: VM_BLOCK,
    defs: VM_DEFS,
    intrinsics: VM_INTRINSICS,
    props: VM_PROPS,
};

/// The VM's own table; realm init walks it before `IsolateConfig::builtins`.
/// (`tests/builtin_ids.rs` `the_vm_table_passes_the_checks` checks it.)
pub(crate) static VM_TABLE: BuiltinTable =
    BuiltinTable::new("vm", &[VM_MODULE]).checked_by_a_test();

// ---- functions ---------------------------------------------------------------------------------

/// A `Local` of VM bits.
fn local<'s>(b: u64) -> Local<'s> {
    Local::from_bits(b)
}

/// %ThrowTypeError% (§10.2.4.1): throws a TypeError (V8's text). Its `length` and `name`
/// attributes and `[[Extensible]]` false are set by `arguments.rs` on first use.
pub(crate) fn throw_type_error<'s>(
    cx: &mut HostCx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(cx.throw_type_error(
        "'caller', 'callee', and 'arguments' properties may not be accessed on strict mode \
         functions or the arguments objects for calls to them",
    ))
}

/// The setter of the `%Function.prototype%` accessors `caller` and `arguments` (§10.2.4
/// AddRestrictedFunctionProperties). The receiver `this` is the function whose key a set
/// reached. A non-strict ordinary function (a `function` declaration or expression, or a
/// function of the `Function` constructor, in non-strict code; [`is_legacy_function`]) has
/// no own `caller` or `arguments`, so for it a set does nothing. Every other receiver gets
/// the TypeError of %ThrowTypeError% (§10.2.4.1): the functions of §17.1 that must not have
/// these own properties (strict, arrow, method, class, generator, async, built-in and bound
/// functions) and every value that is not a function. ECMA-262 makes both halves
/// %ThrowTypeError%, so a non-strict function would throw too; this is the web-legacy form
/// of V8, SpiderMonkey and JavaScriptCore instead (test262 `prop-desc.js` of `caller` and
/// `arguments` fails on it, as on those engines).
///
/// The getter of both keys is [`restricted_function_get`] (M3C-2; before it, this function
/// was the getter too and gave undefined). It takes the same receivers, and for a non-strict
/// ordinary function it follows the VM stack: the calling function, or null. It is one
/// function for both keys, as test262 `caller-arguments/accessor-properties.js` asks, so it
/// cannot tell `f.caller` from `f.arguments`: `f.arguments` of a running function gives the
/// calling function too, not an arguments object (V8 and SpiderMonkey have a getter per key,
/// and fail that file). The 2 `staging/sm` files that read `f.arguments` of a running
/// function stay failing.
/// Not a GC point unless it throws.
pub(crate) fn restricted_function_property<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let f = this.bits();
    if kinds::is_function(f) && is_legacy_function(object::function_info(f)) {
        return Ok(local(UNDEFINED));
    }
    throw_type_error(cx, this, args, nt)
}

/// `%Function.prototype%` (§20.2.3): accepts any arguments and returns undefined.
pub(crate) fn function_prototype<'s>(
    _cx: &mut HostCx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

/// `Function(...params, body)` (§20.2.1.1): CreateDynamicFunction with kind normal, through
/// the compiler hook (`abi/script.rs`; an EvalError on an isolate without hooks, O2).
pub(crate) fn function_constructor<'s>(
    cx: &mut HostCx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.create_dynamic_function(args, nt, ep9_bytecode::FunctionCtorKind::Normal)
}

/// `eval(x)` (§19.2.1), `%eval%`: indirect eval (PerformEval with `direct` false). A direct
/// `eval(...)` call does not reach this function with a string: `ResolvePossiblyDirectEval`
/// (`interp/slow/eval.rs`) runs the code in the caller's scope instead.
pub(crate) fn eval<'s>(
    cx: &mut HostCx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.indirect_eval(args.get(0))
}

/// Object(value) (§20.1.1.1).
pub(crate) fn object_constructor<'s>(
    cx: &mut HostCx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. If NewTarget is neither undefined nor the active function object, return
    //    ? OrdinaryCreateFromConstructor(NewTarget, "%Object.prototype%").
    if let Some(nt) = nt.as_object()
        && !nt.is_same_bits(&args.callee())
    {
        let o = cx.ordinary_create_from_constructor(nt, IntrinsicId::ObjectPrototype)?;
        return Ok(o.value());
    }
    // 2. If value is either undefined or null, return OrdinaryObjectCreate(%Object.prototype%).
    let v = args.get(0);
    if v.is_undefined_or_null() {
        return Ok(cx.new_object().value());
    }
    // 3. Return ! ToObject(value).
    Ok(cx.to_object(v)?.value())
}

/// ArrayCreate(`len`) (§10.4.2.2) of the current realm: an Array of `len` holes, with no elements cell. GC point.
pub(crate) fn new_array_of_holes(rt: &Runtime, len: u32) -> u64 {
    if len == 0 {
        return object::new_array(rt, 0);
    }
    if len > object::arr::MAX_HOLEY {
        let a = object::new_array(rt, 0);
        // (true: it has no element that could stay)
        object::array_set_length(rt, a, len);
        return a;
    }
    // What `array_set_length` makes of a new Array, in one step.
    let kind = crate::elements::holey(crate::elements::kind::PACKED_INT32);
    let s = crate::abi::ready::of(rt).array_shape(rt, kind);
    let a = object::alloc_from_shape(rt, kinds::ARRAY, s);
    // E2: `a` is the newest cell.
    object::init(a, object::obj::ELEMENTS, UNDEFINED);
    object::init(a, object::arr::LENGTH, int32_bits(len as i32));
    a.to_value().to_bits()
}

/// Array(...items) and Array(length) (§23.1.1.1). A NewTarget other than `Array` itself (a
/// subclass `super(...)`, `Reflect.construct`) gives the prototype through
/// GetPrototypeFromConstructor(NewTarget, %Array.prototype%) (step 2), before the length
/// check; `Array` itself or no NewTarget keeps %Array.prototype% (its `prototype` is not
/// writable or configurable).
pub(crate) fn array_constructor<'s>(
    cx: &mut HostCx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // 2. Let proto be ? GetPrototypeFromConstructor(newTarget, "%Array.prototype%"). GC point
    //    (a getter may run): `proto` then lives in a Rust local.
    let proto = match nt.as_object() {
        Some(nt) if !nt.is_same_bits(&args.callee()) => Some(
            cx.get_prototype_from_constructor(nt, IntrinsicId::ArrayPrototype)?
                .bits(),
        ),
        _ => None,
    };
    let rt = cx.inner().rt();
    // ArrayCreate(len, proto) (§10.4.2.2) step 3: the [[Prototype]] of a new array. Not a
    // cycle: the array is new. GC point: `a` and `proto` live in Rust locals.
    let with_proto = |a: u64| {
        if let Some(p) = proto
            && p != rt.root(Root::ArrayPrototype)
        {
            object::set_proto(rt, a, p);
        }
        a
    };
    if args.len() == 1
        && let Some(n) = args.get(0).as_number()
    {
        let len = n as u32;
        if f64::from(len) != n {
            return Err(cx.throw_error(ErrorKind::RangeError, "Invalid array length"));
        }
        return Ok(local(with_proto(new_array_of_holes(rt, len))));
    }
    let a = with_proto(object::new_array(rt, list_fit::host0(args.len())));
    for (i, v) in args.iter().enumerate() {
        object::array_set(rt, a, i as u32, v.bits());
    }
    Ok(local(a))
}

/// The `Error` constructor and the native error constructors (§20.5.1.1, §20.5.6.1.1).
macro_rules! error_ctors {
    ($($f:ident => $kind:ident,)*) => {$(
        pub(crate) fn $f<'s>(
            cx: &mut HostCx<'s>,
            _this: Local<'s>,
            args: Args<'s>,
            new_target: Local<'s>,
        ) -> JsResult<Local<'s>> {
            let (m, o, nt) = (args.get(0).bits(), args.get(1).bits(), new_target.bits());
            construct_error(cx.inner(), ErrorKind::$kind, m, o, nt).map(local)
        }
    )*};
}

error_ctors! {
    error_ctor => Error,
    type_error_ctor => TypeError,
    range_error_ctor => RangeError,
    reference_error_ctor => ReferenceError,
    syntax_error_ctor => SyntaxError,
    eval_error_ctor => EvalError,
    uri_error_ctor => UriError,
}

/// NativeError(message, options) (§20.5.6.1.1; Error is §20.5.1.1). The prototype is
/// OrdinaryCreateFromConstructor's (§10.1.13): `newTarget.prototype` if it is an object,
/// else the error prototype of GetFunctionRealm(newTarget); with no newTarget (a call), the
/// error prototype of the current realm, which is the constructor's (`call_host` switches).
/// Then ToString(message), then InstallErrorCause(O, options) (§20.5.8.1): HasProperty and
/// Get of `options.cause` run before the object is made, as nothing can see O between these
/// steps; the own `cause` is {w, c} and comes after `message` and `stack` in the key order.
fn construct_error(
    cx: &mut Cx,
    kind: ErrorKind,
    message: u64,
    options: u64,
    nt: u64,
) -> JsResult<u64> {
    let rt = cx.rt();
    let mut proto = rt.root(kind.prototype_root());
    if is_callable(nt) {
        let p = property::get(cx, nt, rt.atom(Atom::Prototype))?;
        if is_object(p) {
            proto = p;
        } else {
            // §10.1.14 step 4: the prototype of GetFunctionRealm(newTarget).
            let r = crate::realm::try_get_function_realm(cx, nt)?;
            let rt = cx.rt();
            let id = crate::builtins::IntrinsicId::ALL
                .into_iter()
                .find(|id| id.root() == Some(kind.prototype_root()))
                .expect("an error prototype id");
            proto = crate::realm::intrinsic_in(rt, r, id);
        }
    }
    let msg = if message == UNDEFINED {
        None
    } else {
        Some(conv::to_string(cx, message)?)
    };
    // InstallErrorCause step 1: if options is an Object and ? HasProperty(options, "cause"),
    // then ? Get(options, "cause"). GC points: every value lives in a Rust local (CSS).
    let mut cause = None;
    if is_object(options) {
        let key = crate::atoms::intern_str(cx.rt(), "cause");
        if property::try_has_property(cx, options, key)? {
            cause = Some(property::get(cx, options, key)?);
        }
    }
    // V8 leaves out the frames down to the function that `new` names.
    let e = error::new_error_below(
        cx,
        proto,
        msg,
        crate::stack_frames::Skip::constructor(rt, nt),
    );
    if let Some(c) = cause {
        // CreateNonEnumerableDataPropertyOrThrow on a new error object: it cannot fail.
        let rt = cx.rt();
        let key = crate::atoms::intern_str(rt, "cause");
        own_define(rt, e, key, c, attr::HIDDEN);
    }
    Ok(e)
}

// ---- iterators ---------------------------------------------------------------------------------

/// A new array iterator over the object `o` (CreateArrayIterator, §23.1.5.1, kind "value").
/// GC point: `o` lives in a Rust local.
pub(crate) fn new_array_iterator(rt: &Runtime, o: u64) -> u64 {
    new_array_iterator_of_kind(rt, o, object::iter_kind::VALUES)
}

/// [`new_array_iterator`] with the kind `k` (`object::iter_kind`: key, value or
/// key+value). GC point: `o` and the shape live in Rust locals (CSS).
pub(crate) fn new_array_iterator_of_kind(rt: &Runtime, o: u64, k: i32) -> u64 {
    debug_assert!(is_object(o));
    // The cell of `object::new_iterator_of_kind`, from its first shape, which `ready.rs` keeps.
    let s = crate::abi::ready::of(rt).iterator_shape(rt, rt.root(Root::ArrayIteratorPrototype));
    let c = object::alloc_from_shape(rt, kinds::ITERATOR, s);
    // E2: `c` is the newest cell.
    object::init(c, object::iter::ITERATED, o);
    object::init(c, object::iter::NEXT, int32_bits(0));
    object::init(c, object::iter::KIND, int32_bits(k));
    c.to_value().to_bits()
}

/// A new string iterator over the string `s` (CreateStringIterator, §22.1.5.1). GC point.
pub(crate) fn new_string_iterator(rt: &Runtime, s: u64) -> u64 {
    debug_assert!(is_string(s));
    let proto = builtins::intrinsic(rt, IntrinsicId::StringIteratorPrototype);
    object::new_iterator(rt, proto, s)
}

/// Array.prototype.values (§23.1.3.38), which is also `Array.prototype[@@iterator]`
/// (§23.1.3.40): CreateArrayIterator(? ToObject(this value), value).
pub(crate) fn array_values<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    _: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = cx.to_object(this)?.bits();
    Ok(local(new_array_iterator(cx.inner().rt(), o)))
}

/// Array.prototype.keys (§23.1.3.19): CreateArrayIterator(? ToObject(this value), key).
pub(crate) fn array_keys<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    _: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = cx.to_object(this)?.bits();
    let it = new_array_iterator_of_kind(cx.inner().rt(), o, object::iter_kind::KEYS);
    Ok(local(it))
}

/// Array.prototype.entries (§23.1.3.5): CreateArrayIterator(? ToObject(this value),
/// key+value).
pub(crate) fn array_entries<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    _: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = cx.to_object(this)?.bits();
    let it = new_array_iterator_of_kind(cx.inner().rt(), o, object::iter_kind::ENTRIES);
    Ok(local(it))
}

/// `String.prototype[@@iterator]` (§22.1.3.36): CreateStringIterator(? ToString(?
/// RequireObjectCoercible(this value))).
pub(crate) fn string_iterator<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    _: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    if this.is_undefined_or_null() {
        return Err(
            cx.throw_type_error("String.prototype[Symbol.iterator] called on null or undefined")
        );
    }
    let s = cx.to_string(this)?.bits();
    Ok(local(new_string_iterator(cx.inner().rt(), s)))
}

/// `%Iterator.prototype%[@@iterator]` (§27.1.2.1): the this value.
pub(crate) fn iterator_iterator<'s>(
    _cx: &mut HostCx<'s>,
    this: Local<'s>,
    _: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(this)
}

/// The getter of `%Iterator.prototype%[@@toStringTag]` (§27.1.4.14.1, ES2025): "Iterator".
pub(crate) fn iterator_to_string_tag_get<'s>(
    cx: &mut HostCx<'s>,
    _this: Local<'s>,
    _: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.new_string("Iterator")?.value())
}

/// The setter of `%Iterator.prototype%[@@toStringTag]` (§27.1.4.14.2, ES2025):
/// SetterThatIgnoresPrototypeProperties(this value, %Iterator.prototype%, @@toStringTag, v)
/// (§27.1.3.2.4), then undefined.
pub(crate) fn iterator_to_string_tag_set<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let cx = cx.inner();
    let (o, v) = (this.bits(), args.get(0).bits());
    // 1. If this is not an Object, throw a TypeError exception.
    if !is_object(o) {
        return Err(error::throw_error(
            cx,
            ErrorKind::TypeError,
            "set Iterator.prototype[Symbol.toStringTag] called on non-object",
        ));
    }
    let rt = cx.rt();
    let key = symbol::well_known(rt, symbol::WellKnownSymbol::ToStringTag);
    // 2. If SameValue(this, home) is true, throw a TypeError exception (the strict-mode
    //    write to a non-writable data property on home).
    if o == builtins::intrinsic(rt, IntrinsicId::IteratorPrototype) {
        return Err(error::throw_error(
            cx,
            ErrorKind::TypeError,
            "Cannot assign to read only property 'Symbol(Symbol.toStringTag)' of object",
        ));
    }
    // 3. Let desc be ? this.[[GetOwnProperty]](p). GC point below: `o`, `key` and `v` live in
    //    Rust locals.
    if property::get_own_property(cx, o, key)?.is_none() {
        // 4. If desc is undefined: ? CreateDataPropertyOrThrow(this, p, v).
        let desc = crate::descriptor::Desc::data(v, attr::DEFAULT);
        if !property::define_own_property(cx, o, key, desc)? {
            return Err(error::throw_error(
                cx,
                ErrorKind::TypeError,
                "Cannot define property Symbol(Symbol.toStringTag), object is not extensible",
            ));
        }
    } else {
        // 5. Else: ? Set(this, p, v, true).
        property::set(cx, o, key, v, true)?;
    }
    Ok(Local::undefined())
}

/// `Function.prototype[@@hasInstance](V)` (§20.2.3.6): OrdinaryHasInstance(this value, V).
/// `instanceof` does not call it: `property::instance_of` runs the same steps when it finds
/// this function.
pub(crate) fn function_has_instance<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let (f, v) = (this.bits(), args.get(0).bits());
    let r = property::ordinary_has_instance(cx.inner(), f, v)?;
    Ok(local(if r { TRUE } else { FALSE }))
}

/// The TypeError of a `next` whose receiver is not an iterator of its kind
/// (GeneratorValidate, §27.5.3.2).
fn incompatible_receiver(cx: &mut Cx, what: &str, this: u64) -> ep9_value::Throw {
    crate::site_text::incompatible_receiver(cx, what, this)
}

/// CreateIteratorResultObject(value, done) (§7.4.14). GC point: `value` lives in a Rust local.
fn iter_result(rt: &Runtime, value: u64, done: bool) -> u64 {
    // ITER-RESULT-SHAPE: every native maker of `{ value, done }` (this file, `generator.rs`,
    // the runtime call of `yield`, `abi/iter.rs` for the builtin crates) takes one function. It
    // gives the object the kept shape of the current realm; with the human fast paths off, or
    // with no free place in the shape tree, it defines the 2 properties as the spec does.
    object::new_iter_result(rt, value, done)
}

/// %ArrayIteratorPrototype%.next (§23.1.5.2.1): one step of the CreateArrayIterator closure
/// (§23.1.5.1) of the cell's kind: the index (key), the element (value) or `[index, element]`
/// (key+value). The length is read at every step (`LengthOfArrayLike`). Once the index
/// reaches it, or a step throws (the closure completes), the iterator is done for good. While
/// the step runs (getters, `valueOf` of the length), the cell holds null (executing).
pub(crate) fn iterator_next<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    _: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let cx = cx.inner();
    let it = this.bits();
    // GeneratorResume (§27.5.3.3) step 1: GeneratorValidate (§27.5.3.2), the brand first.
    let state = object::is_iterator(it)
        .then(|| object::iterator_state(it))
        .filter(|&(target, _)| !is_string(target));
    let Some((target, i)) = state else {
        return Err(incompatible_receiver(cx, "Array Iterator", it));
    };
    // GeneratorValidate step 6: executing, so the call comes from the user code of a step
    // (V8 runs it instead: W4-P3FIX-ITER-REENTRY).
    if target == NULL {
        let msg = "Array Iterator is already running";
        return Err(error::throw_error(cx, ErrorKind::TypeError, msg));
    }
    let rt = cx.rt();
    // GeneratorResume step 2: completed.
    if target == UNDEFINED {
        return Ok(local(iter_result(rt, UNDEFINED, true)));
    }
    let kind = object::iterator_kind(it);
    // The common step: an element of an Array, which is an own data property. It runs no JS, so
    // nobody can see the iterator as executing: only its index changes. (A hole reads the
    // prototypes: below.)
    if kind == object::iter_kind::VALUES
        && is_array(target)
        && crate::call::human_fast_paths(rt)
        && let Some(value) = object::array_get(target, i)
    {
        object::set_iterator_next(rt, it, i + 1);
        // GC point: `value` lives in a Rust local.
        return Ok(local(iter_result(rt, value, false)));
    }
    // GeneratorResume step 7: executing until the step ends. GC points below: `target` is
    // only in a Rust local meanwhile.
    object::set_iterator_state(rt, it, NULL, i);
    match array_iterator_step(cx, target, i, kind) {
        Ok(Some(value)) => {
            object::set_iterator_state(rt, it, target, i + 1);
            Ok(local(iter_result(rt, value, false)))
        }
        Ok(None) => {
            object::set_iterator_state(rt, it, UNDEFINED, i);
            Ok(local(iter_result(rt, UNDEFINED, true)))
        }
        Err(e) => {
            object::set_iterator_state(rt, it, UNDEFINED, i);
            Err(e)
        }
    }
}

/// The result of step `i` of an array iterator of kind `kind` over the array-like `o`
/// (§23.1.5.1 steps 2.b.iii-v): the index `i` (key), element `i` (value) or a new Array
/// `[i, element]` (key+value, CreateArrayFromList); `None` past `LengthOfArrayLike(o)`
/// (§7.3.18), or past TypedArrayLength for a TypedArray. A key step reads no element. v0:
/// the cell keeps a u32 index, so an array-like is done at 2^32 - 1 (an Array's length is
/// below that). GC point.
fn array_iterator_step(cx: &mut Cx, o: u64, i: u32, kind: i32) -> JsResult<Option<u64>> {
    let len = if is_array(o) {
        f64::from(object::array_len(o))
    } else if kinds::is_view(o) {
        // 2.b. A TypedArray: TypedArrayLength of MakeTypedArrayWithBufferWitnessRecord(o,
        //      seq-cst); a TypeError if IsTypedArrayOutOfBounds (TypedArray TA-4 R3).
        match crate::typed_array::length(cx.rt(), o) {
            Some(n) => n as f64,
            None => {
                let msg = "Cannot perform this operation on a detached or out-of-bounds TypedArray";
                return Err(error::throw_error(cx, ErrorKind::TypeError, msg));
            }
        }
    } else {
        let rt = cx.rt();
        let len = property::get(cx, o, rt.atom(Atom::Length))?;
        to_length(cx, len)?
    };
    if f64::from(i) >= len || i == u32::MAX {
        return Ok(None);
    }
    let index = num(f64::from(i));
    // iii. If kind is key, then let result be indexNumber.
    if kind == object::iter_kind::KEYS {
        return Ok(Some(index));
    }
    // iv. Else, let elementValue be ? Get(array, ! ToString(indexNumber)).
    let element = property::get_keyed(cx, o, index)?;
    // iv.2. If kind is value, then let result be elementValue.
    if kind == object::iter_kind::VALUES {
        return Ok(Some(element));
    }
    // iv.3. Else, kind is key+value: let result be CreateArrayFromList(« indexNumber,
    //       elementValue »). GC point: `element` lives in a Rust local.
    debug_assert_eq!(kind, object::iter_kind::ENTRIES);
    Ok(Some(pair(cx.rt(), index, element)))
}

/// CreateArrayFromList(« `a`, `b` ») (§7.3.17). GC point: both live in Rust locals.
#[inline(always)]
fn pair(rt: &Runtime, a: u64, b: u64) -> u64 {
    use crate::elements;
    let kind = elements::join(elements::value_kind(a), elements::value_kind(b));
    if elements::storage(kind) == Some(elements::Storage::Values) {
        return crate::abi::dense::new_array_of(rt, kind, 2, [a, b].into_iter());
    }
    let pair = object::new_array(rt, 2);
    object::array_set(rt, pair, 0, a);
    object::array_set(rt, pair, 1, b);
    pair
}

/// ToLength (§7.1.20) as an f64 in [0, 2^53 - 1].
fn to_length(cx: &mut Cx, v: u64) -> JsResult<f64> {
    let d = conv::to_number(cx, v)?;
    Ok(if d.is_nan() || d <= 0.0 {
        0.0
    } else {
        d.trunc().min(9_007_199_254_740_991.0)
    })
}

/// %StringIteratorPrototype%.next (§22.1.5.2.1): one step of the CreateStringIterator closure
/// (§22.1.5.1). A done iterator holds the empty string, so it keeps its brand.
pub(crate) fn string_iterator_next<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    _: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let cx = cx.inner();
    let it = this.bits();
    match string_iterator_step(cx, it) {
        Some(r) => Ok(local(r)),
        None => Err(incompatible_receiver(cx, "String Iterator", it)),
    }
}

/// The step of [`string_iterator_next`], or `None` if `it` is no String Iterator. GC point.
pub(crate) fn string_iterator_step(cx: &mut Cx, it: u64) -> Option<u64> {
    let (s, i) = object::is_iterator(it)
        .then(|| object::iterator_state(it))
        .filter(|&(s, _)| is_string(s))?;
    let rt = cx.rt();
    let (value, done) = match code_point_string(cx, s, i as usize) {
        Some((cp, len)) => {
            object::set_iterator_state(rt, it, s, i + len as u32);
            (cp, false)
        }
        None => {
            object::set_iterator_state(rt, it, rt.atom(Atom::Empty), 0);
            (UNDEFINED, true)
        }
    };
    Some(iter_result(rt, value, done))
}

/// The code point of the string `s` at code unit `i` (CodePointAt, §11.1.4) as a string,
/// and its length in code units: one unit gives `string::char_at` (the single-character atom
/// for a Latin-1 unit), a surrogate pair a new string. `None` at or past the end. GC point.
pub(crate) fn code_point_string(cx: &mut Cx, s: u64, i: usize) -> Option<(u64, usize)> {
    let s = string::flatten(cx, s);
    // The view ends before the allocation below (W4-STRVIEW).
    let pair = {
        let v = string::view(cx, s);
        if i >= v.len() {
            return None;
        }
        let pair = i + 1 < v.len()
            && (0xD800..0xDC00).contains(&v.at(i))
            && (0xDC00..0xE000).contains(&v.at(i + 1));
        pair.then(|| [v.at(i), v.at(i + 1)])
    };
    let rt = cx.rt();
    Some(match pair {
        Some(units) => (string::new_string_utf16(rt, &units), 2),
        None => (string::char_at(rt, s, i), 1),
    })
}

/// Error.prototype.toString (§20.5.3.4).
pub(crate) fn error_to_string<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    _: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let cx = cx.inner();
    let o = this.bits();
    if !is_object(o) {
        return Err(error::throw_error(
            cx,
            ErrorKind::TypeError,
            "Error.prototype.toString called on a non-object",
        ));
    }
    let rt = cx.rt();
    // GC points: `name` and `msg` live in this frame (CSS).
    let name = match ready::get(cx, o, rt.atom(Atom::Name))? {
        UNDEFINED => ready::of(rt).atom_of_text(rt, "Error"),
        name => conv::to_string(cx, name)?,
    };
    let msg = match ready::get(cx, o, rt.atom(Atom::Message))? {
        UNDEFINED => rt.atom(Atom::Empty),
        msg => conv::to_string(cx, msg)?,
    };
    if string::str_len(name) == 0 {
        return Ok(local(msg));
    }
    if string::str_len(msg) == 0 {
        return Ok(local(name));
    }
    let colon = ready::of(rt).atom_of_text(rt, ": ");
    match string::concat_all(rt, &[name, colon, msg]) {
        Some(s) => Ok(local(s)),
        None => Err(error::throw_error(
            cx,
            ErrorKind::RangeError,
            "Invalid string length",
        )),
    }
}

/// The getter of `Error.prototype.stack` (error-stack-accessor, Stage 3; test262
/// `built-ins/Error/prototype/stack`). Steps: a TypeError for a this value that is not an
/// Object; undefined for an object with no `[[ErrorData]]` (a Proxy too: no trap runs); else
/// an implementation-defined string, made with no property read that runs JS: the
/// `error::error_header` text ("Name: message", data properties only) and the `at` line of
/// the error's recorded site, if it has one.
///
/// Form H (M6-ORCH-296): each new error still gets its own `stack` data property at
/// construction (`error::install_stack`), so a property access finds that data property
/// before this accessor. This form is neither the proposal form (no own `stack` on an
/// instance) nor the node v26 form (no `Error.prototype.stack`; an own accessor on each
/// instance). The test262 files that need an instance with no own `stack` fail with it.
pub(crate) fn error_stack_get<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    _: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let cx = cx.inner();
    let e = this.bits();
    // 1-2. If E is not an Object, throw a TypeError exception.
    if !is_object(e) {
        return Err(error::throw_error(
            cx,
            ErrorKind::TypeError,
            "get Error.prototype.stack called on non-object",
        ));
    }
    // 3. If E does not have an [[ErrorData]] internal slot, return undefined.
    if !kinds::is_error(e) {
        return Ok(Local::undefined());
    }
    // 4. An implementation-defined string.
    let mut text = error::error_header(cx, e);
    let rt = cx.rt();
    if let Some((unit, offset)) = object::error_site(e) {
        text.push_str("\n    at ");
        text.push_str(&error::site_text(rt, crate::runtime::Site { unit, offset }));
    }
    Ok(local(error::message_string(rt, &text)))
}

/// The setter of `Error.prototype.stack` (error-stack-accessor): a TypeError for a this value
/// that is not an Object or a value that is not a String; then
/// SetterThatIgnoresPrototypeProperties(this, %Error.prototype%, "stack", v) (§27.1.3.2.4):
/// a TypeError when this is %Error.prototype% of the current realm; else
/// CreateDataPropertyOrThrow when this has no own `stack`, or Set(this, "stack", v, true).
/// Then undefined. The receiver needs no `[[ErrorData]]`.
pub(crate) fn error_stack_set<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let cx = cx.inner();
    let (o, v) = (this.bits(), args.get(0).bits());
    // 1-2. If E is not an Object, throw a TypeError exception.
    if !is_object(o) {
        return Err(error::throw_error(
            cx,
            ErrorKind::TypeError,
            "set Error.prototype.stack called on non-object",
        ));
    }
    // 3. If v is not a String, throw a TypeError exception.
    if !is_string(v) {
        return Err(error::throw_error(
            cx,
            ErrorKind::TypeError,
            "set Error.prototype.stack: the value is not a string",
        ));
    }
    // 4. SetterThatIgnoresPrototypeProperties step 2: if SameValue(this, home) is true, throw
    //    a TypeError exception.
    let rt = cx.rt();
    let key = rt.atom(Atom::Stack);
    if o == builtins::intrinsic(rt, IntrinsicId::ErrorPrototype) {
        return Err(error::throw_error(
            cx,
            ErrorKind::TypeError,
            "Cannot assign to read only property 'stack' of object",
        ));
    }
    // Step 3. Let desc be ? this.[[GetOwnProperty]](p). GC point below: `o`, `key` and `v`
    // live in Rust locals.
    if property::get_own_property(cx, o, key)?.is_none() {
        // Step 4: ? CreateDataPropertyOrThrow(this, p, v).
        let desc = crate::descriptor::Desc::data(v, attr::DEFAULT);
        if !property::define_own_property(cx, o, key, desc)? {
            return Err(error::throw_error(
                cx,
                ErrorKind::TypeError,
                "Cannot define property stack, object is not extensible",
            ));
        }
    } else {
        // Step 5: ? Set(this, p, v, true).
        property::set(cx, o, key, v, true)?;
    }
    // 5. Return undefined.
    Ok(Local::undefined())
}

/// Object.prototype.toString (§20.1.3.6).
pub(crate) fn object_to_string<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    _: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    // (the common kinds with no `@@toStringTag`: the leaf form, `abi/tag.rs`)
    // 1-2.
    if this.is_undefined() {
        return Ok(cx.new_string("[object Undefined]")?.value());
    }
    if this.is_null() {
        return Ok(cx.new_string("[object Null]")?.value());
    }
    // 3. O = ! ToObject(this value). GC point: `o` then lives in a Rust local.
    let o = cx.to_object(this)?.bits();
    // 4-14. builtinTag: a primitive and its wrapper have the same tag, from [[BooleanData]],
    //    [[NumberData]] or [[StringData]]. 4: ? IsArray(O), a revoked proxy throws (PROXY2).
    let data = local(wrapper::wrapper_value(o).unwrap_or(o));
    let builtin_tag = if crate::proxy::is_array(cx.inner(), o)? {
        "Array"
    } else if crate::kinds::cell_kind(o) == crate::kinds::ARGUMENTS.get() {
        // 5. O has a [[ParameterMap]] internal slot (every arguments object: §10.4.4.6 step 3
        //    gives an unmapped one [[ParameterMap]] undefined).
        "Arguments"
    } else if is_callable(o) {
        "Function"
    } else if object::is_error(o) {
        "Error"
    } else if data.is_bool() {
        "Boolean"
    } else if data.is_number() {
        "Number"
    } else if data.is_string() {
        "String"
    } else if cx.object_class(local(o)) == Some(crate::abi::ObjectClass::Date) {
        // 13. Else if O has a [[DateValue]] internal slot, let builtinTag be "Date".
        "Date"
    } else if cx.object_class(local(o)) == Some(crate::abi::ObjectClass::RegExp) {
        // 14. Else if O has a [[RegExpMatcher]] internal slot, let builtinTag be "RegExp".
        "RegExp"
    } else {
        "Object"
    };
    // 15. tag = ? Get(O, @@toStringTag).
    let cx = cx.inner();
    let rt = cx.rt();
    let key = symbol::well_known(rt, symbol::WellKnownSymbol::ToStringTag);
    let tag = property::get(cx, o, key)?;
    // 16-17. "[object " + tag + "]", with builtinTag unless tag is a String.
    if !is_string(tag) {
        // PREALLOC K15: one Latin-1 cell of "[object " + builtinTag + "]" (no format! text).
        let bt = string::JsStr::Latin1(builtin_tag.as_bytes());
        let s = string::new_string_joined(rt, b"[object ", bt, b"]");
        return Ok(local(s));
    }
    let tag = string::flatten(cx, tag);
    if string::str_len(tag) > MAX_STRING_LENGTH - 9 {
        return Err(error::throw_error(
            cx,
            ErrorKind::RangeError,
            "Invalid string length",
        ));
    }
    // One cell of 9 + len units, with the storage of the joined units (no temporary list).
    // GC point: the view keeps `tag` live (an interior pointer; cells never move).
    let s = string::new_string_joined(rt, b"[object ", string::view(cx, tag), b"]");
    Ok(local(s))
}

/// Object.prototype.valueOf (§20.1.3.7): ? ToObject(this value), so a primitive gets its
/// wrapper object.
pub(crate) fn object_value_of<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    _: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(cx.to_object(this)?.value())
}

/// Array.prototype.join (§23.1.3.18): step 1 is ? ToObject(this value).
pub(crate) fn array_join<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    // GC point (a wrapper): `o` then lives in a Rust local, the separator in the arguments.
    let o = cx.to_object(this)?.bits();
    join(cx.inner(), o, args.get(0).bits()).map(local)
}

/// Array.prototype.join steps 2-8 on the object `o` (step 1 made it).
///
/// The implementations agree on a rule that the spec does not have: a `join` or `toLocaleString`
/// of an object that one further out on the stack runs on already gives the empty string. So
/// `a = [1]; a.push(a, 3); a.join()` is "1,,3" and ends.
fn join(cx: &mut Cx, o: u64, sep: u64) -> JsResult<u64> {
    debug_assert!(is_object(o));
    let rt = cx.rt();
    let len = if is_array(o) {
        object::array_len(o)
    } else {
        let len = property::get(cx, o, rt.atom(Atom::Length))?;
        let len = conv::to_number(cx, len)?;
        if len.is_nan() || len <= 0.0 {
            0u32
        } else if len >= f64::from(u32::MAX) + 1.0 {
            // As V8: no Array is that long, and no program could wait for the loop.
            return Err(error::throw_error(
                cx,
                ErrorKind::TypeError,
                "Invalid array length",
            ));
        } else {
            len as u32
        }
    };
    let sep = if sep == UNDEFINED {
        rt.atom(Atom::Comma)
    } else {
        conv::to_string(cx, sep)?
    };
    let ready = crate::abi::ready::of(rt);
    if len == 0 || ready.join_is_open(rt, o) {
        return Ok(rt.atom(Atom::Empty));
    }
    // GC points: `o` and `sep` live in this frame.
    let head = if len == 1 {
        join_one(rt, o)
    } else {
        join_texts(rt, o, sep, len)
    };
    let (done, text) = head.unwrap_or((0, rt.atom(Atom::Empty)));
    if done == len {
        return Ok(text);
    }
    join_rest(cx, o, sep, len, done, text)
}

/// The rest of [`join`] after its first `done` elements, whose text is `text`. Out of line, so that the loop in the
/// body of `join` has the registers.
#[inline(never)]
fn join_rest(
    cx: &mut Cx,
    o: u64,
    sep: u64,
    len: u32,
    mut done: u32,
    mut text: u64,
) -> JsResult<u64> {
    let rt = cx.rt();
    // GC points, and JS below: `o`, `sep` and `text` live in this frame up to the end.
    if stopped_at_a_hole(rt, o, done, len)
        && let Some(more) = join_over_holes(rt, o, sep, len, (done, text))
    {
        (done, text) = more;
        if done == len {
            return Ok(text);
        }
    }
    let ready = crate::abi::ready::of(rt);
    ready.open_join(rt, o);
    let text = join_steps(cx, o, sep, done..len, text);
    ready.close_join();
    text
}

/// The loop of `join` (steps 6-7) over the indices `range` with the separator `sep`, a string;
/// `acc` is the text of the elements before them.
fn join_steps(
    cx: &mut Cx,
    o: u64,
    sep: u64,
    range: core::ops::Range<u32>,
    mut acc: u64,
) -> JsResult<u64> {
    let (mut i, len) = (range.start, range.end);
    // Elements in a row that give no text, and the separators that `acc` does not have yet: a long
    // run of them makes no string, so its RangeError costs no memory.
    let (mut empty, mut owed) = (0, 0);
    // The run of them at which to look for the next element.
    let mut ask = HOLE_RUN;
    while i < len {
        if i > 0 {
            owed += 1;
            check_joined_length(cx, acc, sep, owed)?;
        }
        let own = if is_array(o) {
            object::array_get(o, i)
        } else {
            None
        };
        let e = match own {
            Some(e) => e,
            None => property::get_keyed(cx, o, num(f64::from(i)))?,
        };
        if e != UNDEFINED && e != NULL {
            let s = conv::to_string(cx, e)?;
            acc = concat_many(cx, acc, sep, owed)?;
            acc = concat_or_throw(cx, acc, s)?;
            (empty, owed, ask) = (0, 0, HOLE_RUN);
        } else {
            empty += 1;
            if empty >= ask {
                // Not again before the run is twice as long: few searches, whatever they find.
                ask = empty.saturating_mul(2);
                // `next`: elements `i + 1` to `next - 1` are holes, so only their separators follow.
                if let Some(next) = next_element(cx.rt(), o, i + 1, len, empty) {
                    let holes = next - (i + 1);
                    owed += holes;
                    check_joined_length(cx, acc, sep, owed)?;
                    HostCx::new(cx).poll_interrupts(holes + 1)?;
                    (i, empty) = (next, empty + holes);
                    continue;
                }
            }
        }
        HostCx::new(cx).poll_interrupt()?;
        i += 1;
    }
    concat_many(cx, acc, sep, owed)
}

/// The RangeError of `acc` and `n` times `sep`, if that is past the string length limit.
#[inline(always)]
fn check_joined_length(cx: &mut Cx, acc: u64, sep: u64, n: u32) -> JsResult<()> {
    let units = object::str_len(acc) as u64 + object::str_len(sep) as u64 * u64::from(n);
    if units <= MAX_STRING_LENGTH as u64 {
        return Ok(());
    }
    Err(error::throw_error(
        cx,
        ErrorKind::RangeError,
        "Invalid string length",
    ))
}

/// The elements with no text, in a row, after which [`join_steps`] looks for the next element.
const HOLE_RUN: u32 = 64;

/// An index `next` in `from..=len`: a `[[Get]]` of each index of the object `o` before it, from `from`
/// on, finds nothing and runs no JS. It is that of the next element, own or of the prototype chain, or
/// `len`, or where the search ended. `None` (not known): an object of the chain is not
/// [`is_searchable`]. Not a GC point.
///
/// It looks only at the objects that the `[[Get]]` looks at: at `o` alone while no prototype has an index
/// key (`property.rs` `find_index`), else at the chain up to where [`crate::fuse::no_index_key_from`]
/// says.
///
/// `most` is the run of the caller: the indices in a row with no element, also those that it left out.
/// Of each object the search reads at most `most` names, `most` places of a sparse store, or
/// [`HOLES_READ`] times `most` elements of a dense one. The caller asks again when the run is twice as
/// long, so a run of `n` has at most log2(`n` / 64) + 1 searches. The next search starts where this one
/// ended: with `o` alone each element of its dense store is read once here, and once more by the caller
/// if a search stops at it. An object above `o` can end a search before that point, and then the
/// elements behind it are read again.
///
/// The caller polls after the search, not in it. So the time between two polls is bounded by what the
/// objects hold, not by `len`: about 1 ms for 1,000,000 holes in a dense store.
#[inline(never)]
pub(crate) fn next_element(rt: &Runtime, o: u64, from: u32, len: u32, most: u32) -> Option<u32> {
    if !crate::call::human_fast_paths(rt) {
        return None;
    }
    let own = !crate::shape::proto_index_keys(rt);
    let is_end = |p: u64| p == NULL || (own && p != o) || crate::fuse::no_index_key_from(rt, p);
    #[cfg(test)]
    searches::start(most);
    let mut p = o;
    while !is_end(p) {
        #[cfg(test)]
        searches::object();
        if !is_searchable(p, most) {
            return None;
        }
        p = object::proto_of(p);
    }
    crate::call::fast_hit!(41);
    let (mut next, mut p) = (len, o);
    while !is_end(p) {
        next = next_own_element(p, from, next, most);
        p = object::proto_of(p);
    }
    Some(next)
}

/// [`next_element`] the other way: an index `p` in `0..=to`, where a `[[HasProperty]]` of each index in `p..to`
/// finds nothing and runs no JS. It is the one after the last element before `to`, own or of the prototype chain, or 0,
/// or where the search ended. The rules and the bounds are those of [`next_element`]. Not a GC point.
#[inline(never)]
pub(crate) fn previous_element(rt: &Runtime, o: u64, to: u32, most: u32) -> Option<u32> {
    if !crate::call::human_fast_paths(rt) {
        return None;
    }
    let own = !crate::shape::proto_index_keys(rt);
    let is_end = |p: u64| p == NULL || (p != o && (own || crate::fuse::no_index_key_from(rt, p)));
    #[cfg(test)]
    searches::start(most);
    let (mut after, mut p) = (0, o);
    while !is_end(p) {
        #[cfg(test)]
        searches::object();
        if !is_searchable(p, most) {
            return None;
        }
        after = previous_own_element(p, after, to, most);
        p = object::proto_of(p);
    }
    crate::call::fast_hit!(41);
    Some(after)
}

/// The elements of a dense store that [`next_element`] reads for each index of the run: a `[[Get]]` that
/// finds nothing costs more than that.
const HOLES_READ: u32 = 16;

/// Test only: what each search of [`next_element`] on this thread has read.
#[cfg(test)]
pub(crate) mod searches {
    use core::cell::RefCell;

    /// One search: the run of the caller, the objects, and the most that it read of one object.
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub(crate) struct Search {
        pub most: u32,
        pub objects: u32,
        pub names: u32,
        pub places: u32,
        pub elements: u32,
    }

    thread_local! {
        static LOG: RefCell<Vec<Search>> = const { RefCell::new(Vec::new()) };
    }

    pub(super) fn start(most: u32) {
        let new = Search {
            most,
            ..Search::default()
        };
        LOG.with_borrow_mut(|log| log.push(new));
    }

    pub(super) fn object() {
        note(|s, n| s.objects += n, 1);
    }

    pub(super) fn note(add: impl FnOnce(&mut Search, u32), n: u32) {
        LOG.with_borrow_mut(|log| add(log.last_mut().expect("a search"), n));
    }

    /// The searches since the last call.
    pub(crate) fn take() -> Vec<Search> {
        LOG.take()
    }
}

/// Whether [`next_own_element`] knows the elements of `o`: it is an Array, or an ordinary object with
/// no index key among its names (an accessor, or an index far from the others). A sparse store with
/// more than `most` places, and more than `most` names, are not read: false.
fn is_searchable(o: u64, most: u32) -> bool {
    let array = is_array(o);
    if !array && !crate::elements::plain_elements_kind(crate::kinds::cell_kind(o)) {
        return false;
    }
    let places = crate::elements::dict_of(o).map_or(0, crate::elements::dict_buckets);
    // (an Array has each index in its elements)
    let names = if array { 0 } else { object::own_count(o) };
    let is_name = |i| {
        #[cfg(test)]
        searches::note(|s, n| s.names = s.names.max(n), i as u32 + 1);
        crate::key::array_index_of(object::own_entry(o, i).0).is_none()
    };
    places <= most && names <= most as usize && (0..names).all(is_name)
}

/// The index after the last own element of `o` in `from..to`, or `from`, or the start of what it reads: no index from it
/// up to `to` has an element. `o` [`is_searchable`].
fn previous_own_element(o: u64, from: u32, to: u32, most: u32) -> u32 {
    if let Some(d) = crate::elements::dict_of(o) {
        #[cfg(test)]
        searches::note(
            |s, n| s.places = s.places.max(n),
            crate::elements::dict_buckets(d),
        );
        let entries = crate::elements::dict_entries(d);
        let last = entries.iter().rev().find(|&&(i, _)| i < to);
        return last.map_or(from, |&(i, _)| from.max(i + 1));
    }
    let end = object::dense_end(o).min(to);
    let read = from.max(end.saturating_sub(most.saturating_mul(HOLES_READ)));
    let found = (read..end)
        .rev()
        .find(|&i| object::element_get(o, i).is_some());
    let after = found.map_or(read, |i| i + 1);
    #[cfg(test)]
    searches::note(
        |s, n| s.elements = s.elements.max(n),
        end.saturating_sub(after),
    );
    after.max(from)
}

/// The index of the first own element of `o` in `from..to`, or `to`, or the end of what it reads: no
/// index before it has an element. `o` [`is_searchable`].
fn next_own_element(o: u64, from: u32, to: u32, most: u32) -> u32 {
    if let Some(d) = crate::elements::dict_of(o) {
        #[cfg(test)]
        searches::note(
            |s, n| s.places = s.places.max(n),
            crate::elements::dict_buckets(d),
        );
        let mut entries = crate::elements::dict_entries(d).into_iter();
        return entries
            .find(|&(i, _)| i >= from)
            .map_or(to, |(i, _)| i.min(to));
    }
    let end = object::dense_end(o).min(to);
    let read = end.min(from.saturating_add(most.saturating_mul(HOLES_READ)));
    let found = (from..read).find(|&i| object::element_get(o, i).is_some());
    #[cfg(test)]
    searches::note(
        |s, n| s.elements = s.elements.max(n),
        found.map_or(read, |i| i + 1).saturating_sub(from),
    );
    found.unwrap_or(if read < end { read } else { to })
}

/// `acc` and `n` times `sep`. A few come one by one: pieces of their own would be garbage. RangeError
/// past the string length limit; the callers check the length before. GC point.
#[inline(always)]
fn concat_many(cx: &mut Cx, mut acc: u64, sep: u64, n: u32) -> JsResult<u64> {
    if n > 8 {
        return concat_doubling(cx, acc, sep, n);
    }
    for _ in 0..n {
        acc = concat_or_throw(cx, acc, sep)?;
    }
    Ok(acc)
}

/// [`concat_many`] for more than a few: the pieces are 1, 2, 4, ... separators.
#[inline(never)]
fn concat_doubling(cx: &mut Cx, mut acc: u64, sep: u64, n: u32) -> JsResult<u64> {
    let (mut left, mut piece) = (if object::str_len(sep) == 0 { 0 } else { n }, sep);
    while left > 0 {
        if left & 1 != 0 {
            acc = concat_or_throw(cx, acc, piece)?;
        }
        left >>= 1;
        if left > 0 {
            piece = concat_or_throw(cx, piece, piece)?;
        }
    }
    Ok(acc)
}

/// The most code units per element, on average, that [`join_texts`] writes out. The steps make a
/// rope of 32 bytes per element, or two with a separator. Up to this length the one flat text costs
/// less than the ropes in nearly each use of it: read, joined again or kept for later. A join of
/// longer texts stays a rope: a program that keeps the result and never reads it, as a log does,
/// would hold several times the bytes.
pub(crate) const JOIN_PIECE: usize = 64;

/// The loop of `join` over an Array with one element, a string, an int32 number, undefined or null:
/// 1 and the text. It is the string of the element itself, as in the steps, and no copy: a program
/// that keeps the results, such as the lines of a log, would keep a copy of each text. A number
/// gives the kept string of ToString, or a new one that is kept then. `None` (nothing done) for any
/// other element and with the human fast paths off. No step runs JS. GC point: `o` lives in the
/// caller's frame.
#[inline(always)]
pub(crate) fn join_one(rt: &Runtime, o: u64) -> Option<(u32, u64)> {
    if !is_array(o) || !crate::call::human_fast_paths(rt) {
        return None;
    }
    let v = object::array_get(o, 0)?;
    let text = if is_string(v) {
        v
    } else if val(v).is_int32() {
        let n = int32_of(v);
        crate::atoms::cached_number_string(rt, f64::from(n)).unwrap_or_else(|| {
            let mut digits = [0; 11];
            let digits = decimal(n, &mut digits);
            let s = string::new_latin1_with(rt, digits.len(), |to| put_bytes(to, &mut 0, digits));
            crate::atoms::cache_number_string(rt, f64::from(n), s);
            s
        })
    } else if v == UNDEFINED || v == NULL {
        rt.atom(Atom::Empty)
    } else {
        return None;
    };
    Some((1, text))
}

/// The loop of `join` over the first elements of an Array while they are short Latin-1 texts and
/// int32 numbers (undefined and null give no text): the lengths first, then one new string with
/// all of them. How many elements are in it (`len`, or up to the first other element, a hole too),
/// and the string. No step runs JS or changes the Array, so the steps can go on from there. `None`
/// (nothing done) for fewer than 2 such elements, texts that are long, and with the human fast
/// paths off. GC point: `o` and `sep` live in the caller's frame.
pub(crate) fn join_texts(rt: &Runtime, o: u64, sep: u64, len: u32) -> Option<(u32, u64)> {
    if !is_array(o) || !crate::call::human_fast_paths(rt) || string::is_two_byte(sep) {
        return None;
    }
    let gap = object::str_len(sep);
    let most = (JOIN_PIECE * len as usize).min(MAX_STRING_LENGTH);
    let mut units = gap * (len as usize - 1);
    let mut done = 0;
    while done < len {
        let Some(v) = object::array_get(o, done) else {
            break;
        };
        let Some(n) = short_text_len(v) else {
            break;
        };
        units += n;
        if units > most {
            return None;
        }
        done += 1;
    }
    if done < len {
        if done < 2 {
            return None;
        }
        units -= gap * (len - done) as usize;
    }
    // GC point. The lengths still hold after it: no JS runs in it.
    let text = string::new_latin1_with(rt, units, |text| {
        let mut at = 0;
        for i in 0..done {
            if i > 0 && gap > 0 {
                put_text(text, &mut at, sep);
            }
            let v = object::array_get(o, i).unwrap_or(UNDEFINED);
            put_element(text, &mut at, v);
        }
    });
    Some((done, text))
}

/// The code units of the element `v` in a join: of a Latin-1 string or an int32 number, 0 for undefined and null.
/// `None` for any other element.
#[inline(always)]
fn short_text_len(v: u64) -> Option<usize> {
    if is_string(v) {
        (!string::is_two_byte(v)).then(|| object::str_len(v))
    } else if val(v).is_int32() {
        Some(decimal(int32_of(v), &mut [0; 11]).len())
    } else {
        (v == UNDEFINED || v == NULL).then_some(0)
    }
}

/// Writes the text of `v`, an element that [`short_text_len`] knows, to `text` from `at` on, and moves `at` past it.
#[inline(always)]
fn put_element(text: &mut [u8], at: &mut usize, v: u64) {
    if is_string(v) {
        put_text(text, at, v);
    } else if val(v).is_int32() {
        put_bytes(text, at, decimal(int32_of(v), &mut [0; 11]));
    }
}

/// The index below which [`join_over_holes`] goes over holes: its loops have no poll, and the steps take one interrupt
/// unit for each index.
const HOLES_IN_TEXTS: u32 = 1 << 12;

/// The holes in a row after which [`join_over_holes`] looks for the next element ([`end_of_holes`]).
const HOLES_ONE_BY_ONE: u32 = 16;

/// The longest text that [`join_over_holes`] copies into the text that goes on from it. A longer one becomes the left
/// side of a rope.
const HEAD_COPIED: usize = 1 << 12;

/// [`join_texts`] for an Array that it left at a hole, from there on: a hole gives no text ([`stopped_at_a_hole`]).
/// `head` is what it gave, the count of the elements that are done and their text, and the result is the same for more
/// elements. `None`: nothing new. A run of holes that reaches [`HOLES_IN_TEXTS`] is left to the steps, which find its
/// end without one step for each index ([`next_element`]) and make few strings of its separators. Loops of their own,
/// so that an Array with no hole pays nothing for them. GC point: `o`, `sep` and `head` live in the caller's frame.
#[cold]
#[inline(never)]
fn join_over_holes(
    rt: &Runtime,
    o: u64,
    sep: u64,
    len: u32,
    head: (u32, u64),
) -> Option<(u32, u64)> {
    if string::is_two_byte(sep) || string::is_two_byte(head.1) {
        return None;
    }
    let from = head.0;
    let (gap, head_len) = (object::str_len(sep), object::str_len(head.1));
    let most = (JOIN_PIECE * len as usize).min(MAX_STRING_LENGTH);
    let limit = len.min(HOLES_IN_TEXTS);
    // The units of the elements from `from` on, without the separators; the index after the last element.
    let (mut i, mut units, mut last) = (from, 0, from);
    while i < len {
        let Some(v) = object::array_get(o, i) else {
            i += 1;
            if i - last >= HOLES_ONE_BY_ONE {
                i = end_of_holes(o, i, limit);
            }
            if i >= limit {
                break;
            }
            continue;
        };
        let Some(n) = short_text_len(v) else {
            break;
        };
        units += n;
        if units > most {
            return None;
        }
        i += 1;
        last = i;
    }
    // (a run of holes that the limit ends is not in the text)
    let done = if i >= limit && i < len { last } else { i };
    // (each element but the first one of the Array has a separator in front)
    let gaps = done - from - u32::from(from == 0 && done > 0);
    let units = units + gap * gaps as usize;
    if done == from || done < 2 || head_len + units > most {
        return None;
    }
    let copied = if head_len <= HEAD_COPIED { head_len } else { 0 };
    // GC point. The lengths still hold after it: no JS runs in it.
    let text = string::new_latin1_with(rt, copied + units, |text| {
        let mut at = 0;
        if copied > 0 {
            put_text(text, &mut at, head.1);
        }
        let (mut i, mut holes) = (from, 0);
        while i < last {
            if i > 0 && gap > 0 {
                put_text(text, &mut at, sep);
            }
            let v = object::array_get(o, i);
            i += 1;
            if let Some(v) = v {
                put_element(text, &mut at, v);
                holes = 0;
                continue;
            }
            holes += 1;
            if holes == HOLES_ONE_BY_ONE {
                let next = end_of_holes(o, i, last);
                put_gaps(text, &mut at, sep, next - i);
                (i, holes) = (next, 0);
            }
        }
        put_gaps(text, &mut at, sep, done - last - u32::from(last == 0));
    });
    // GC point: `text` lives in a Rust local (CSS).
    let text = if copied < head_len {
        object::concat(rt, head.1, text)?
    } else {
        text
    };
    Some((done, text))
}

/// The index of the first element of the Array `o` from `i` on, or `to` if there is none before it. `o` has no
/// dictionary of elements. Not a GC point.
fn end_of_holes(o: u64, i: u32, to: u32) -> u32 {
    let end = object::dense_end(o).min(to);
    (i..end)
        .find(|&i| object::array_get(o, i).is_some())
        .unwrap_or(to)
}

/// Writes `n` times the Latin-1 string `sep` to `text` from `at` on, and moves `at` past it.
fn put_gaps(text: &mut [u8], at: &mut usize, sep: u64, n: u32) {
    let gap = object::str_len(sep);
    if gap == 0 {
        return;
    }
    let (start, end) = (*at, *at + gap * n as usize);
    for _ in 0..n.min(4) {
        put_text(text, at, sep);
    }
    // The rest are copies of what is there: 4 separators, then 8, 16 and so on.
    while *at < end {
        let part = (*at - start).min(end - *at);
        text.copy_within(start..start + part, *at);
        *at += part;
    }
}

/// True if [`join_texts`] or [`join_one`], which took `done` elements of `o`, stopped at a hole that
/// [`join_over_holes`] may take for undefined: `o` is an Array, no prototype has an index key, and the elements are no
/// dictionary.
#[cold]
#[inline(never)]
fn stopped_at_a_hole(rt: &Runtime, o: u64, done: u32, len: u32) -> bool {
    if !is_array(o) || !crate::call::human_fast_paths(rt) {
        return false;
    }
    let at = match object::array_get(o, 0) {
        // One text before the hole is 0 elements for `join_texts`, too.
        Some(v) if done == 0 => {
            if short_text_len(v).is_none() {
                return false;
            }
            1
        }
        _ => done,
    };
    at < len.min(HOLES_IN_TEXTS)
        && object::array_get(o, at).is_none()
        && crate::elements::kind_of(o) < crate::elements::kind::DICTIONARY
        && !crate::shape::proto_index_keys(rt)
}

/// Copies the Latin-1 string `s` to `text` from `at` on, and moves `at` past it.
#[inline(always)]
fn put_text(text: &mut [u8], at: &mut usize, s: u64) {
    let end = *at + object::str_len(s);
    string::write_latin1(s, &mut text[*at..end]);
    *at = end;
}

#[inline(always)]
fn put_bytes(text: &mut [u8], at: &mut usize, b: &[u8]) {
    let end = *at + b.len();
    string::copy_bytes(&mut text[*at..end], b);
    *at = end;
}

/// The decimal text of `n` (Number::toString of an int32), at the end of `out`.
fn decimal(n: i32, out: &mut [u8; 11]) -> &[u8] {
    let (mut left, mut at) = (n.unsigned_abs(), out.len());
    loop {
        at -= 1;
        out[at] = b'0' + (left % 10) as u8;
        left /= 10;
        if left == 0 {
            break;
        }
    }
    if n < 0 {
        at -= 1;
        out[at] = b'-';
    }
    &out[at..]
}

#[inline(always)]
fn concat_or_throw(cx: &mut Cx, a: u64, b: u64) -> JsResult<u64> {
    object::concat(cx.rt(), a, b)
        .ok_or_else(|| error::throw_error(cx, ErrorKind::RangeError, "Invalid string length"))
}

/// Array.prototype.toString (§23.1.3.36): ? ToObject(this value), then Call(? Get(array,
/// "join"), array) if that is callable, else %Object.prototype.toString% on the array. The
/// intrinsic `join` runs without a call.
pub(crate) fn array_to_string<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    a: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let array be ? ToObject(this value). GC point: `array` then lives in a Rust local.
    let array = cx.to_object(this)?.bits();
    let cx_in = cx.inner();
    // 2. Let func be ? Get(array, "join").
    let key = crate::atoms::intern_str(cx_in.rt(), "join");
    let func = property::get(cx_in, array, key)?;
    // 3. If IsCallable(func) is false, set func to %Object.prototype.toString%.
    if !is_callable(func) {
        return object_to_string(cx, local(array), a, nt);
    }
    // 4. Return ? Call(func, array).
    let id = builtins::BuiltinId::new(VM_BLOCK, vm::ARRAY_JOIN);
    if builtins::existing_function(cx_in.rt(), id) == Some(func) {
        return join(cx_in, array, UNDEFINED).map(local);
    }
    crate::call::call_function(cx_in, func, array, &[]).map(local)
}

/// Array.prototype.push ( ...items ) (§23.1.3.23). An Array takes the fast loop below (or
/// [`push_with_set`] if its chain may have an index key); any other value takes the spec
/// steps through `[[Set]]` ([`push_generic`]).
pub(crate) fn array_push<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(a) = this.as_array() else {
        return push_generic(cx, this, args);
    };
    let a = a.bits();
    // One item into a store with room for it: one word and `length`.
    if args.len() == 1
        && let Some(n) = crate::abi::dense::push_in_place(cx.inner().rt(), a, args.get(0).bits())
    {
        return Ok(Local::int32(n as i32));
    }
    if crate::shape::push_walks(cx.inner().rt(), a)
        || !crate::elements::length_writable(a)
        || u64::from(object::array_len(a)) + args.len() as u64 > u64::from(u32::MAX)
    {
        // A prototype may have an index key, `length` is read-only (a DICTIONARY array, M5-P2
        // ELEM2), or the new length passes 2^32 - 1: each store is a `[[Set]]` walk, which
        // throws the spec's TypeError or RangeError (§23.1.3.23 steps 5-6).
        let len = f64::from(object::array_len(a));
        return push_with_set(cx.inner(), a, len, args).map(local);
    }
    for v in args.iter() {
        let n = object::array_len(a);
        // Set(O, n, v, true): a non-extensible array rejects the new element.
        if !property::is_extensible(a) {
            let msg = format!("Cannot add property {n}, object is not extensible");
            return Err(cx.throw_type_error(&msg));
        }
        if !object::array_set(cx.inner().rt(), a, n, v.bits()) {
            return Err(cx.throw_error(ErrorKind::RangeError, "Invalid array length"));
        }
    }
    Ok(local(num(f64::from(object::array_len(a)))))
}

/// Array.prototype.push on a value that is not an Array (§23.1.3.23 steps 1-2, then
/// [`push_with_set`]): ToObject, then `LengthOfArrayLike`, which may run a getter or
/// `valueOf`. Out of line, so the fast loop of [`array_push`] stays small.
#[cold]
#[inline(never)]
fn push_generic<'s>(cx: &mut HostCx<'s>, this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    // 1. Let O be ? ToObject(this value).
    let o = cx.to_object(this)?.bits();
    let cx = cx.inner();
    // 2. Let len be ? LengthOfArrayLike(O). GC point: `o` lives in a Rust local.
    let key = cx.rt().atom(Atom::Length);
    let len = property::get(cx, o, key)?;
    let len = to_length(cx, len)?;
    push_with_set(cx, o, len, args).map(local)
}

/// Array.prototype.push steps 3-7 on the object `o` of length `len` (step 2) with `[[Set]]`
/// for every store, so a setter, a getter or a read-only index property decides (an Array for
/// which `shape::push_walks` holds, or any other object). Out of line, so the fast
/// loop of [`array_push`] stays small.
#[cold]
#[inline(never)]
fn push_with_set(cx: &mut Cx, o: u64, mut len: f64, args: Args<'_>) -> JsResult<u64> {
    #[cfg(test)]
    PUSH_WITH_SET_RUNS.with(|c| c.set(c.get() + 1));
    // 3. Let argCount be the number of elements in items.
    let arg_count = args.len() as f64;
    // 4. If len + argCount > 2^53 - 1, throw a TypeError exception.
    if len + arg_count > 9_007_199_254_740_991.0 {
        return Err(error::throw_error(
            cx,
            ErrorKind::TypeError,
            "Pushing the items would make the length exceed 2^53 - 1",
        ));
    }
    // 5. For each element E of items: Set(O, ! ToString(𝔽(len)), E, true); len = len + 1.
    //    (The loop is bounded by the argument count; each Set may run JS, which polls.)
    for v in args.iter() {
        // GC point: `o` lives in a Rust local, `v` in the argument list.
        let key = crate::key::number_key(cx.rt(), len);
        property::set(cx, o, key, v.bits(), true)?;
        len += 1.0;
    }
    // 6. Perform ? Set(O, "length", 𝔽(len), true).
    let key = cx.rt().atom(Atom::Length);
    property::set(cx, o, key, num(len), true)?;
    // 7. Return 𝔽(len).
    Ok(num(len))
}

#[cfg(test)]
thread_local! {
    /// Tests: the runs of [`push_with_set`] on this thread.
    pub(crate) static PUSH_WITH_SET_RUNS: core::cell::Cell<u32> =
        const { core::cell::Cell::new(0) };
}

// ---- the legacy `caller` of a non-strict function (M3C-2) ------------------------------------

/// True for the info of a non-strict ordinary function (a `function` declaration or
/// expression, or a function of the `Function` constructor, in non-strict code): the one kind
/// of function whose `caller` and `arguments` the legacy accessors show. Not a GC point.
fn is_legacy_function(fi: &crate::unit::FunctionInfo) -> bool {
    fi.is_bytecode()
        && !fi.is_strict()
        && fi.kind == Some(ep9_bytecode::FunctionKind::Normal)
        && !fi.is_generator()
        && !fi.is_async_function()
        && !fi.is_async_generator()
}

/// The topmost frame on the VM stack whose callee is the function `f` (its newest
/// activation), if `f` runs. Not a GC point.
fn topmost_activation(rt: &Runtime, f: u64) -> Option<error::FrameRef> {
    let mut fr = error::FrameRef(rt.stack().fp());
    while !fr.is_null() {
        if fr.info().is_bytecode() && fr.callee() == f {
            return Some(fr);
        }
        fr = fr.caller();
    }
    None
}

/// The getter of the `%Function.prototype%` accessors `caller` and `arguments` (one function
/// for both keys, as ECMA-262 has one %ThrowTypeError% for both; web legacy: the steps of
/// SpiderMonkey's CallerGetter and the es-legacy-function-reflection proposal). A receiver
/// that is not a non-strict ordinary function of the getter's realm gets the TypeError of
/// %ThrowTypeError% (see [`restricted_function_property`]). Else: null when the function
/// does not run; else the frame below its topmost activation, past the frames of eval code:
/// its function if that is a non-strict ordinary function, else null (strict, async,
/// generator and class code, a built-in such as `Array.prototype.map` or `Reflect.apply`,
/// and script or module code). A caller of another realm is given, as any other caller.
/// `f.arguments` gives the same value (see [`restricted_function_property`]). Not a GC point.
pub(crate) fn restricted_function_get<'s>(
    cx: &mut HostCx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let f = this.bits();
    // A host function runs in its own realm (H20 R5), so `cx.inner().realm` is the realm of
    // this getter: a receiver of another realm gets the TypeError (the proposal step 4; node
    // v24.22.1 throws there too). A caller of another realm is not hidden (node v24.22.1 and
    // v26.14.0 give it).
    if !(kinds::is_function(f)
        && is_legacy_function(object::function_info(f))
        && object::function_realm(f) == cx.inner().realm)
    {
        return throw_type_error(cx, this, args, nt);
    }
    let rt = cx.inner().rt();
    let Some(fr) = topmost_activation(rt, f) else {
        return Ok(local(NULL));
    };
    let mut c = fr.caller();
    while !c.is_null()
        && c.info().is_bytecode()
        && c.info().kind == Some(ep9_bytecode::FunctionKind::Eval)
    {
        c = c.caller();
    }
    if c.is_null() || !is_legacy_function(c.info()) {
        return Ok(local(NULL));
    }
    Ok(local(c.callee()))
}

// ---- LIST-FIT (car 3, bit 1<<2): the `new Array()` arm (`interp/slow/call.rs` end) ---------
// At the file end: no line above moves (the `path:line` cites of docs/adr and docs/plan).

/// The names of the LIST-FIT arm of `interp/slow/call.rs` (`list_fit_arm`, after the seam in
/// `host_construct`): the builtin test of the seam, the test hit count, and the counts of the
/// route line (feature `ic-stats`; without it [`list_fit::count`] is empty and
/// [`list_fit::host0`] is the identity). Per thread; one line to stderr when the thread ends,
/// if a count is not 0: `ep9 ic-stats: list-fit arm=N host0=N (realm=N stack=N)`.
/// `arm`: the `new Array()` constructs that the arm answered; `host0`: the runs of
/// [`array_constructor`] with no argument (from any path: `host_construct`, `do_call`, a call
/// from Rust), each of which the arm did not answer. The route line (LIST-FIT, on the car 3 read
/// head): `host0` of arm 0 minus `host0` of the arm with the bit = the host calls that the arm
/// removes; `realm`,
/// `stack`: the declines of the arm. This merge head has no arm bit, so no `off` count.
pub(crate) mod list_fit {
    /// Is the host function `h` the builtin `Array` ([`super::array_constructor`], the
    /// `VM_TABLE` row "Array")? The seam reads `h` from the callee's FunctionInfo, so this holds
    /// under any name and in any realm, and is false for every other host function. The
    /// function is not generic, so the program has one copy of it; a compare that failed for a
    /// second copy would only send the call to the base steps. Not a GC point.
    #[inline(always)]
    pub(crate) fn is_array_constructor(h: crate::host::HostFn) -> bool {
        core::ptr::fn_addr_eq(h, super::array_constructor as crate::host::HostFn)
    }

    #[cfg(test)]
    std::thread_local! {
        /// Tests: the `new Array()` constructs that the arm answered on this thread.
        pub(crate) static ARM_HITS: core::cell::Cell<u64> = const { core::cell::Cell::new(0) };
        /// Tests: true turns the arm off on this thread (the base steps take the construct), so
        /// a test can compare the arm with the base steps in one process.
        pub(crate) static ARM_OFF: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
    }

    /// The columns of the line, in order.
    #[derive(Clone, Copy)]
    pub(crate) enum Col {
        /// The arm answered the construct.
        Arm = 0,
        /// A run of `array_constructor` with no argument.
        Host0 = 1,
        /// Declined: the callee is of another realm.
        Realm = 2,
        /// Declined: a stack test (`call::host_call_fits`).
        Stack = 3,
    }

    /// Counts one event of column `col` with feature `ic-stats`; nothing without it.
    #[inline(always)]
    pub(crate) fn count(col: Col) {
        #[cfg(feature = "ic-stats")]
        imp::bump(col);
        #[cfg(not(feature = "ic-stats"))]
        let _ = col;
    }

    /// The argument count `n` of a run of `array_constructor`, given back; with feature
    /// `ic-stats` a run with no argument is counted (`host0`).
    #[inline(always)]
    pub(crate) fn host0(n: usize) -> usize {
        if n == 0 {
            count(Col::Host0);
        }
        n
    }

    #[cfg(feature = "ic-stats")]
    mod imp {
        use core::cell::Cell;

        struct Counters([Cell<u64>; 4]);

        impl Drop for Counters {
            fn drop(&mut self) {
                let n: Vec<u64> = self.0.iter().map(Cell::get).collect();
                if n.iter().all(|&x| x == 0) {
                    return;
                }
                eprintln!(
                    "ep9 ic-stats: list-fit arm={} host0={} (realm={} stack={})",
                    n[0], n[1], n[2], n[3]
                );
            }
        }

        std::thread_local! {
            static C: Counters = const { Counters([const { Cell::new(0) }; 4]) };
        }

        /// Counts one event of column `col`.
        #[inline(never)]
        pub(super) fn bump(col: super::Col) {
            C.with(|c| {
                let x = &c.0[col as usize];
                x.set(x.get() + 1);
            });
        }
    }
}
