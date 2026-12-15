//! %AbstractModuleSource% (proposal-source-phase-imports, "Module Source Objects"): module
//! `module_source`, block 48. Owner: MOD-P1 (lane L7 M3 modules). Makes
//! `%AbstractModuleSource%` and `%AbstractModuleSource.prototype%` (`IntrinsicId` 164-165).
//!
//! ```text
//! %AbstractModuleSource%            48.0, length 0, [[Prototype]] %Function.prototype%
//!   call or new -> TypeError        (an abstract class: no host module source class calls it)
//!   .prototype {}                   -> %AbstractModuleSource.prototype%
//! %AbstractModuleSource.prototype%  an ordinary object, [[Prototype]] %Object.prototype%
//!   .constructor {w, c}             -> %AbstractModuleSource%
//!   get [@@toStringTag] {c}         48.1: undefined (ep9 has no module source object yet)
//! ```
//!
//! No global property names the constructor (the proposal: "does not have a global name"), so
//! the module joins no lazy group and realm init makes both objects. The test262 host gives
//! it to tests as `$262.AbstractModuleSource` (`tools/test262`, through `Cx::intrinsic`).
//!
//! The getter: for an object O, the proposal asks HostGetModuleSourceModuleRecord(O); a host
//! module record with a `[[ModuleSource]]` (and so an object with `[[ModuleSourceClassName]]`)
//! comes with the host module source piece (MOD-P5, with WebAssembly). Until then every
//! receiver is ~not-a-source~, so the getter gives undefined.
//!
//! The keys and the error follow V8 (node v26.14.0, `Object.getPrototypeOf(WebAssembly.Module)`):
//! `length`, `name`, `prototype` on the constructor; `constructor`, `@@toStringTag` on the
//! prototype; a call and a `new` throw "TypeError: Illegal invocation".
//!
//! Ids are append-only: definition `i` of [`DEFS`] is `BuiltinId::new(BLOCK, i)`, pinned by
//! `tests/golden/ids-module_source.txt`.

use ep9_vm::{
    Args, Atom, BuiltinDef, BuiltinModule, Cx, IntrinsicDef, IntrinsicId, IntrinsicValue, JsResult,
    Local, ObjectProps, PropAttrs, PropDef, PropKey, WellKnownSymbol,
};

/// This module's block of builtin ids.
pub const BLOCK: u8 = 48;

/// Definition indices (ids `BLOCK.i`).
mod def {
    pub const ABSTRACT_MODULE_SOURCE: u16 = 0;
    pub const TO_STRING_TAG: u16 = 1;
}

/// The builtin functions, in id order (append-only).
pub const DEFS: &[BuiltinDef] = &[
    BuiltinDef::constructor("AbstractModuleSource", 0, abstract_module_source), // 48.0
    BuiltinDef::getter("[Symbol.toStringTag]", to_string_tag),                  // 48.1
];

/// The intrinsics this module makes.
pub const INTRINSICS: &[IntrinsicDef] = &[
    IntrinsicDef {
        id: IntrinsicId::AbstractModuleSourcePrototype,
        value: IntrinsicValue::Object {
            proto: Some(IntrinsicId::ObjectPrototype),
        },
    },
    IntrinsicDef {
        id: IntrinsicId::AbstractModuleSource,
        value: IntrinsicValue::Builtin(def::ABSTRACT_MODULE_SOURCE),
    },
];

/// The properties this module adds, per object (the order of node v26.14.0's own keys).
pub const PROPS: &[ObjectProps] = &[
    ObjectProps {
        target: IntrinsicId::AbstractModuleSource,
        // %AbstractModuleSource%.prototype ({}).
        props: &[PropDef::intrinsic(
            PropKey::Atom(Atom::Prototype),
            IntrinsicId::AbstractModuleSourcePrototype,
            PropAttrs::NONE,
        )],
    },
    ObjectProps {
        target: IntrinsicId::AbstractModuleSourcePrototype,
        props: &[
            // %AbstractModuleSource%.prototype.constructor ({w, c}).
            PropDef::intrinsic(
                PropKey::Atom(Atom::Constructor),
                IntrinsicId::AbstractModuleSource,
                PropAttrs::METHOD,
            ),
            // get %AbstractModuleSource%.prototype [ %Symbol.toStringTag% ] ({c}, no setter).
            PropDef::accessor(
                PropKey::Symbol(WellKnownSymbol::TO_STRING_TAG),
                Some(def::TO_STRING_TAG),
                None,
            ),
        ],
    },
];

/// The module.
pub const MODULE: BuiltinModule = BuiltinModule {
    name: "module_source",
    block: BLOCK,
    defs: DEFS,
    intrinsics: INTRINSICS,
    props: PROPS,
};

/// %AbstractModuleSource% ( ) (`sec-%abstractmodulesource%`): an abstract class constructor.
fn abstract_module_source<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Throw a TypeError exception. (A call and a `new` both come here: V8's text.)
    Err(cx.throw_type_error("Illegal invocation"))
}

/// get %AbstractModuleSource%.prototype [ %Symbol.toStringTag% ]
/// (`sec-get-%abstractmodulesource%.prototype-%symbol.tostringtag%`).
fn to_string_tag<'s>(
    _cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    // 1. Let O be the this value.
    // 2. If O is not an Object, return undefined.
    if this.as_object().is_none() {
        return Ok(Local::undefined());
    }
    // 3. Let module be HostGetModuleSourceModuleRecord(O).
    // 4. If module is ~not-a-source~, return undefined.
    //    ep9 makes no module source object yet (MOD-P5), so every O is ~not-a-source~.
    // 5-7. (name = module.GetModuleSourceKind(); return name.) Not reached.
    Ok(Local::undefined())
}
