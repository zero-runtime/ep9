// Copyright Joyent, Inc. and other Node contributors.
//
// Permission is hereby granted, free of charge, to any person obtaining a
// copy of this software and associated documentation files (the
// "Software"), to deal in the Software without restriction, including
// without limitation the rights to use, copy, modify, merge, publish,
// distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the
// following conditions:
//
// The above copyright notice and this permission notice shall be included
// in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS
// OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
// MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN
// NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
// DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE
// USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// Ported for ep9 from Node.js lib/internal/util/types.js (v24.22.1). MIT (THIRD-PARTY-LICENSE,
// "Node.js").

//! `node:util/types`: the 43 type checks in node's key order, on `HostTable` with zero static
//! pointer relocations.

use ep9_vm::{
    Args, Cx, HostFn, HostTable, IntrinsicId, JsObject, JsResult, Local, ObjectClass, PropAttrs,
    PropertyDescriptor,
};

use crate::node::crypto::native::{self, SharedKey};
use crate::node::inspect;

/// The `util.types` exports object (`node:util/types`).
pub(crate) fn types_object<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let ab = cx.intrinsic(IntrinsicId::ArrayBuffer);
    let is_view = cx.get(ab, "isView")?;
    let data = cx.new_record(&[is_view]);
    let o = cx.new_object();
    // All 16 constructible JS checks use `.constructs()`, so `ep9_vm`'s lazy `prototype`
    // (`exotic::is_lazy_prototype`) provides exact own `.prototype` (`w--`) on demand.
    cx.define_host_members(o, types_table, data)?;
    Ok(o)
}

/// Indices of the 42 host checks (excluding `isArrayBufferView`, which is `ArrayBuffer.isView`).
#[repr(u8)]
enum Kind {
    ArgumentsObject = 0,
    ArrayBuffer = 1,
    AsyncFunction = 2,
    BigIntObject = 3,
    BooleanObject = 4,
    Date = 5,
    External = 6,
    GeneratorFunction = 7,
    GeneratorObject = 8,
    Map = 9,
    MapIterator = 10,
    ModuleNamespaceObject = 11,
    NativeError = 12,
    NumberObject = 13,
    Promise = 14,
    Proxy = 15,
    RegExp = 16,
    Set = 17,
    SetIterator = 18,
    SharedArrayBuffer = 19,
    StringObject = 20,
    SymbolObject = 21,
    WeakMap = 22,
    WeakSet = 23,
    AnyArrayBuffer = 24,
    BoxedPrimitive = 25,
    DataView = 26,
    TypedArray = 27,
    Uint8Array = 28,
    Uint8ClampedArray = 29,
    Uint16Array = 30,
    Uint32Array = 31,
    Int8Array = 32,
    Int16Array = 33,
    Int32Array = 34,
    Float16Array = 35,
    Float32Array = 36,
    Float64Array = 37,
    BigInt64Array = 38,
    BigUint64Array = 39,
    KeyObject = 40,
    CryptoKey = 41,
}

#[inline(never)]
fn add_native(t: &mut HostTable, name: &'static str, f: HostFn) {
    t.method(name, 0, f).named("").attrs(PropAttrs::ALL);
}

#[inline(never)]
fn add_js_check(t: &mut HostTable, name: &'static str, f: HostFn, fixed: bool) {
    let attrs = if fixed {
        PropAttrs {
            writable: false,
            enumerable: true,
            configurable: false,
        }
    } else {
        PropAttrs::ALL
    };
    t.method(name, 1, f).attrs(attrs).constructs();
}

fn types_table(t: &mut HostTable) {
    t.file("node:internal/util/types");
    // 26 C++ checks: name "", length 0, not constructible, enumerable/writable/configurable.
    macro_rules! native {
        ($name:literal, $k:ident) => {
            add_native(t, $name, native_check::<{ Kind::$k as u8 }>);
        };
    }
    macro_rules! js_check {
        ($name:literal, $k:ident, $fixed:expr) => {
            add_js_check(t, $name, js_kind_check::<{ Kind::$k as u8 }>, $fixed);
        };
    }
    native!("isArgumentsObject", ArgumentsObject);
    native!("isArrayBuffer", ArrayBuffer);
    native!("isAsyncFunction", AsyncFunction);
    native!("isBigIntObject", BigIntObject);
    native!("isBooleanObject", BooleanObject);
    native!("isDate", Date);
    native!("isExternal", External);
    native!("isGeneratorFunction", GeneratorFunction);
    native!("isGeneratorObject", GeneratorObject);
    native!("isMap", Map);
    native!("isMapIterator", MapIterator);
    native!("isModuleNamespaceObject", ModuleNamespaceObject);
    native!("isNativeError", NativeError);
    native!("isNumberObject", NumberObject);
    native!("isPromise", Promise);
    native!("isProxy", Proxy);
    native!("isRegExp", RegExp);
    native!("isSet", Set);
    native!("isSetIterator", SetIterator);
    native!("isSharedArrayBuffer", SharedArrayBuffer);
    native!("isStringObject", StringObject);
    native!("isSymbolObject", SymbolObject);
    native!("isWeakMap", WeakMap);
    native!("isWeakSet", WeakSet);
    native!("isAnyArrayBuffer", AnyArrayBuffer);
    native!("isBoxedPrimitive", BoxedPrimitive);
    // `isArrayBufferView: ArrayBuffer.isView`
    t.item("isArrayBufferView", 0).attrs(PropAttrs::ALL);
    // 14 regular JS checks + 2 fixed (not writable, not configurable) crypto checks.
    js_check!("isDataView", DataView, false);
    js_check!("isTypedArray", TypedArray, false);
    js_check!("isUint8Array", Uint8Array, false);
    js_check!("isUint8ClampedArray", Uint8ClampedArray, false);
    js_check!("isUint16Array", Uint16Array, false);
    js_check!("isUint32Array", Uint32Array, false);
    js_check!("isInt8Array", Int8Array, false);
    js_check!("isInt16Array", Int16Array, false);
    js_check!("isInt32Array", Int32Array, false);
    js_check!("isFloat16Array", Float16Array, false);
    js_check!("isFloat32Array", Float32Array, false);
    js_check!("isFloat64Array", Float64Array, false);
    js_check!("isBigInt64Array", BigInt64Array, false);
    js_check!("isBigUint64Array", BigUint64Array, false);
    js_check!("isKeyObject", KeyObject, true);
    js_check!("isCryptoKey", CryptoKey, true);
}

fn native_check<'s, const K: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    check_bool(cx, K, args.get(0))
}

fn js_kind_check<'s, const K: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    js_kind_dispatch(cx, K, args.get(0), nt)
}

#[inline(never)]
fn js_kind_dispatch<'s>(
    cx: &mut Cx<'s>,
    kind: u8,
    v: Local<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if nt.is_undefined() {
        return check_bool(cx, kind, v);
    }
    let Some(target) = nt.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: a new.target that is no object"));
    };
    let this = cx.ordinary_create_from_constructor(target, IntrinsicId::ObjectPrototype)?;
    let _ = check(cx, kind, v)?;
    Ok(this.into())
}

#[inline(never)]
fn check_bool<'s>(cx: &mut Cx<'s>, kind: u8, v: Local<'s>) -> JsResult<Local<'s>> {
    Ok(Local::boolean(check(cx, kind, v)?))
}

/// The Table 71 row of each element check.
fn element_row(kind: u8) -> Option<u8> {
    Some(match kind {
        k if k == Kind::Int8Array as u8 => 0,
        k if k == Kind::Uint8Array as u8 => 1,
        k if k == Kind::Uint8ClampedArray as u8 => 2,
        k if k == Kind::Int16Array as u8 => 3,
        k if k == Kind::Uint16Array as u8 => 4,
        k if k == Kind::Int32Array as u8 => 5,
        k if k == Kind::Uint32Array as u8 => 6,
        k if k == Kind::BigInt64Array as u8 => 7,
        k if k == Kind::BigUint64Array as u8 => 8,
        k if k == Kind::Float16Array as u8 => 9,
        k if k == Kind::Float32Array as u8 => 10,
        k if k == Kind::Float64Array as u8 => 11,
        _ => return None,
    })
}

fn check<'s>(cx: &mut Cx<'s>, kind: u8, v: Local<'s>) -> JsResult<bool> {
    let Some(o) = v.as_object() else {
        return Ok(false);
    };
    if let Some(row) = element_row(kind) {
        return Ok(cx.typed_array_element(o) == Some(row));
    }
    let class = cx.object_class(o);
    let boxed = cx.primitive_data(o);
    Ok(match kind {
        k if k == Kind::ArgumentsObject as u8 => is_arguments_like(cx, o)?,
        k if k == Kind::ArrayBuffer as u8 => cx.is_array_buffer(o),
        k if k == Kind::SharedArrayBuffer as u8 => cx.is_shared_array_buffer(o),
        k if k == Kind::AnyArrayBuffer as u8 => {
            cx.is_array_buffer(o) || cx.is_shared_array_buffer(o)
        }
        k if k == Kind::AsyncFunction as u8 => function_kind(cx, o)?.is_async,
        k if k == Kind::GeneratorFunction as u8 => function_kind(cx, o)?.is_generator,
        k if k == Kind::GeneratorObject as u8 => is_generator_like(cx, o)?,
        k if k == Kind::ModuleNamespaceObject as u8 => is_namespace_like(cx, o)?,
        k if k == Kind::Date as u8 => class == Some(ObjectClass::Date),
        k if k == Kind::Map as u8 => class == Some(ObjectClass::Map),
        k if k == Kind::Set as u8 => class == Some(ObjectClass::Set),
        k if k == Kind::MapIterator as u8 => class == Some(ObjectClass::MapIterator),
        k if k == Kind::SetIterator as u8 => class == Some(ObjectClass::SetIterator),
        k if k == Kind::RegExp as u8 => class == Some(ObjectClass::RegExp),
        k if k == Kind::WeakMap as u8 => class == Some(ObjectClass::WeakMap),
        k if k == Kind::WeakSet as u8 => class == Some(ObjectClass::WeakSet),
        k if k == Kind::Promise as u8 => cx.is_promise(o),
        k if k == Kind::Proxy as u8 => cx.is_proxy(o),
        k if k == Kind::NativeError as u8 => cx.is_error(o),
        k if k == Kind::NumberObject as u8 => boxed.is_some_and(|p| p.is_number()),
        k if k == Kind::StringObject as u8 => boxed.is_some_and(|p| p.is_string()),
        k if k == Kind::BooleanObject as u8 => boxed.is_some_and(|p| p.is_bool()),
        k if k == Kind::BigIntObject as u8 => boxed.is_some_and(|p| cx.type_of(p) == "bigint"),
        k if k == Kind::SymbolObject as u8 => inspect::is_symbol_object(cx, o)?,
        k if k == Kind::BoxedPrimitive as u8 => {
            boxed.is_some() || inspect::is_symbol_object(cx, o)?
        }
        k if k == Kind::DataView as u8 => cx.is_data_view(o),
        k if k == Kind::TypedArray as u8 => cx.typed_array_element(o).is_some(),
        k if k == Kind::External as u8 => class == Some(ObjectClass::External),
        k if k == Kind::KeyObject as u8 => {
            matches!(native::shared_key(cx, v)?, Some(SharedKey::KeyObject(_)))
        }
        k if k == Kind::CryptoKey as u8 => {
            matches!(native::shared_key(cx, v)?, Some(SharedKey::CryptoKey(_)))
        }
        _ => false,
    })
}

/// `types.isAsyncFunction(f)`.
pub(in crate::node) fn is_async<'s>(cx: &mut Cx<'s>, f: Local<'s, JsObject>) -> JsResult<bool> {
    Ok(function_kind(cx, f)?.is_async)
}

fn function_kind<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<inspect::FunctionKind> {
    if cx.is_proxy(o) {
        return Ok(inspect::FunctionKind::default());
    }
    match cx.function_source_text(o)? {
        Some(s) => {
            let text = cx.to_rust_string(s)?;
            Ok(inspect::function_kind(&text))
        }
        None => Ok(inspect::FunctionKind::default()),
    }
}

fn own<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    key: &str,
) -> JsResult<Option<PropertyDescriptor<'s>>> {
    cx.get_own_property(o, key)
}

pub(in crate::node) fn is_arguments_like<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
) -> JsResult<bool> {
    if cx.is_proxy(o) || o.is_callable() || cx.is_array(o) {
        return Ok(false);
    }
    let not_enum = |d: &PropertyDescriptor<'s>| d.enumerable == Some(false);
    let Some(len) = own(cx, o, "length")? else {
        return Ok(false);
    };
    if !not_enum(&len) || len.value.is_none() {
        return Ok(false);
    }
    let Some(callee) = own(cx, o, "callee")? else {
        return Ok(false);
    };
    if !not_enum(&callee) {
        return Ok(false);
    }
    let callee_ok = match (callee.value, callee.get) {
        (Some(_), _) => true,
        (None, Some(g)) => {
            let thrower = cx.intrinsic(IntrinsicId::ThrowTypeError);
            cx.is_strictly_equal(g, thrower)
        }
        _ => false,
    };
    if !callee_ok {
        return Ok(false);
    }
    let symbol = cx.intrinsic(IntrinsicId::Symbol);
    let iter = cx.get(symbol, "iterator")?;
    let key = cx.to_property_key(iter)?;
    let it = cx.get_own_property(o, key)?;
    Ok(it.is_some_and(|d| d.enumerable == Some(false) && d.value.is_some()))
}

fn is_generator_like<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<bool> {
    if cx.is_proxy(o) || o.is_callable() {
        return Ok(false);
    }
    let gen_proto = cx.intrinsic(IntrinsicId::GeneratorPrototype);
    let async_proto = cx.intrinsic(IntrinsicId::AsyncGeneratorPrototype);
    let mut p = o;
    for _ in 0..10_000 {
        match cx.get_prototype_of(p)?.as_object() {
            Some(next) => {
                if cx.is_strictly_equal(next, gen_proto) || cx.is_strictly_equal(next, async_proto)
                {
                    return Ok(true);
                }
                if cx.is_proxy(next) {
                    return Ok(false);
                }
                p = next;
            }
            None => return Ok(false),
        }
    }
    Ok(false)
}

pub(in crate::node) fn is_namespace_like<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
) -> JsResult<bool> {
    if cx.is_proxy(o) || o.is_callable() {
        return Ok(false);
    }
    if !cx.get_prototype_of(o)?.is_null() || cx.is_extensible(o)? {
        return Ok(false);
    }
    let symbol = cx.intrinsic(IntrinsicId::Symbol);
    let tag = cx.get(symbol, "toStringTag")?;
    let key = cx.to_property_key(tag)?;
    let Some(d) = cx.get_own_property(o, key)? else {
        return Ok(false);
    };
    let is_module = match d.value.and_then(|v| v.as_string()) {
        Some(s) => cx.to_rust_string(s)? == "Module",
        None => false,
    };
    Ok(is_module
        && d.writable == Some(false)
        && d.enumerable == Some(false)
        && d.configurable == Some(false))
}
