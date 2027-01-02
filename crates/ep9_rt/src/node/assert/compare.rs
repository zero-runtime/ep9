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
// Ported for ep9 from Node.js lib/internal/util/comparisons.js (v24.22.1).

//! Deep value comparisons (`util.isDeepStrictEqual`, `assert.deepEqual`, `assert.deepStrictEqual`,
//! `assert.partialDeepStrictEqual`).
//!
//! Fast paths run directly on VM shapes, dense array slots, collection cursors, and buffer byte
//! chunks with zero heap allocations and zero JS calls; any object that may observe property reads
//! (Proxy, getter, subclass, cross-realm collection, replaced prototype method) runs Node's exact
//! step and trap order.
//!
//! All JS values stay in `Local`s on the Rust stack or in VM objects (never in Rust `Vec`), and
//! every user-controlled loop polls `cx.poll_interrupt()?`.

use ep9_vm::{
    Args, COLLECTION_IDS, Cx, ErrorKind, HostFn, HostTable, IntrinsicId, JsArray, JsKey, JsObject,
    JsResult, JsStr, JsString, Local, ObjectClass, OwnKind, PrimitiveType, PropValue,
    ToPrimitiveHint, WellKnownSymbol,
};

use crate::node::crypto::native;
use crate::node::throw_code;

/// Comparison mode (matches Node's `kLoose`, `kPartial`, `kStrict`, `kStrictWithoutPrototypes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Loose,
    Partial,
    Strict,
    StrictWithoutPrototypes,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum IterType {
    None,
    Array,
    Set,
    Map,
}

const ONLY_ENUMERABLE: u8 = 2;
const SKIP_SYMBOLS: u8 = 16;

/// TypedArray Table 71 element rows for float views (`Float16`, `Float32`, `Float64`).
const FLOAT16: u8 = 9;
const FLOAT32: u8 = 10;
const FLOAT64: u8 = 11;

/// Byte chunk size for comparing ArrayBuffers / TypedArrays / DataViews.
const BYTE_CHUNK: usize = 4096;

/// Max plain-object properties handled in stack buffer before falling back to `Object.keys`.
const PLAIN_CAP: usize = 32;

/// Slots of the comparison record (`JsArray`, closure data of `isDeepEqual` / `isDeepStrictEqual`
/// / `isPartialStrictEqual` and cached inside `assert`'s `Data`).
#[derive(Clone, Copy)]
#[repr(u64)]
enum Slot {
    KeyConstructor = 0,
    KeyToStringTag,
    KeyLength,
    KeySize,
    KeyByteLength,
    KeyByteOffset,
    KeyBuffer,
    KeySource,
    KeyFlags,
    KeyLastIndex,
    KeyMessage,
    KeyName,
    KeyCause,
    KeyErrors,
    KeyHref,
    KeyProtocol,
    KeyAuth,
    KeyPath,
    KeyHas,
    KeyGet,
    KeyValues,
    KeyEntries,
    KeyIterator,
    KeyNext,
    KeyReturn,
    WellKnownCtors,
    ObjProto,
    ObjCtor,
    ArrProto,
    ArrCtor,
    ErrorProto,
    IterProto,
    IterProtoSymIter,
    ObjProtoToString,
    SetProto,
    SetCtor,
    SetTag,
    SetSizeGet,
    SetHas,
    SetValues,
    SetIterProto,
    SetIterNext,
    MapProto,
    MapCtor,
    MapTag,
    MapSizeGet,
    MapHas,
    MapGet,
    MapEntries,
    MapIterProto,
    MapIterNext,
    AbProto,
    AbByteLengthGet,
    SabProto,
    SabByteLengthGet,
    DvProto,
    DvByteLengthGet,
    DvByteOffsetGet,
    DvBufferGet,
    PlainEpoch,
    MapProtoEpoch,
    SetProtoEpoch,
    Count,
}

/// Handle to the comparison record (`JsArray`) for the current realm.
#[derive(Clone, Copy)]
pub(super) struct Cmp<'s>(Local<'s, JsArray>);

impl<'s> Cmp<'s> {
    pub(super) fn from_local(v: Local<'s>) -> Option<Cmp<'s>> {
        v.as_array().map(Cmp)
    }

    pub(super) fn as_local(self) -> Local<'s> {
        self.0.into()
    }

    #[inline(always)]
    fn get(self, cx: &Cx<'s>, slot: Slot) -> Local<'s> {
        cx.dense_element(self.0, slot as u64)
            .unwrap_or(Local::undefined())
    }

    #[inline]
    fn set(self, cx: &mut Cx<'s>, slot: Slot, v: impl Into<Local<'s>>) {
        super::set_record(cx, self.0, slot as u64, v.into());
    }

    #[inline(always)]
    fn key(self, cx: &Cx<'s>, slot: Slot) -> Option<Local<'s, JsKey>> {
        cx.as_key(self.get(cx, slot))
    }

    #[inline(always)]
    fn obj(self, cx: &Cx<'s>, slot: Slot) -> Option<Local<'s, JsObject>> {
        self.get(cx, slot).as_object()
    }

    #[inline(always)]
    fn read(self, cx: &mut Cx<'s>, o: Local<'s, JsObject>, slot: Slot) -> JsResult<Local<'s>> {
        match self.key(cx, slot) {
            Some(k) => cx.get(o, k),
            None => Ok(Local::undefined()),
        }
    }

    #[inline(always)]
    fn read_v(self, cx: &mut Cx<'s>, v: Local<'s>, slot: Slot) -> JsResult<Local<'s>> {
        match self.key(cx, slot) {
            Some(k) => cx.get_v(v, k),
            None => Ok(Local::undefined()),
        }
    }

    fn capture_into(
        self,
        cx: &mut Cx<'s>,
        slot: Slot,
        proto: Local<'s, JsObject>,
        target: IntrinsicId,
        name: &str,
        getter: bool,
    ) -> JsResult<()> {
        let v = capture_untouched(cx, proto, target, name, getter)?;
        self.set(cx, slot, v);
        Ok(())
    }
}

/// Looks up the engine's original host function for a method or getter on `target`.
pub(super) fn host_of(target: IntrinsicId, name: &str) -> Option<HostFn> {
    ep9_builtins::TABLE.modules.iter().find_map(|module| {
        let on = module.props.iter().filter(|on| on.target == target);
        on.flat_map(|on| on.props).find_map(|p| {
            let (PropValue::Builtin(i) | PropValue::Accessor { get: Some(i), .. }) = p.value else {
                return None;
            };
            let def = module.defs.get(usize::from(i))?;
            (def.name == name).then_some(def.f)
        })
    })
}

/// Captures a property of `proto` iff it is still the engine's original builtin (`getter` selects
/// accessor vs data property), else returns `undefined`.
fn capture_untouched<'s>(
    cx: &mut Cx<'s>,
    proto: Local<'s, JsObject>,
    target: IntrinsicId,
    name: &str,
    getter: bool,
) -> JsResult<Local<'s>> {
    let Some(host) = host_of(target, name) else {
        return Ok(Local::undefined());
    };
    let Some(desc) = cx.get_own_property(proto, name)? else {
        return Ok(Local::undefined());
    };
    let f = if getter { desc.get } else { desc.value };
    Ok(f.filter(|v| cx.runs_host(*v, host))
        .unwrap_or(Local::undefined()))
}

/// Creates a startup-frozen primordial builtin closure from `ep9_builtins::TABLE` (falls back to
/// reading the prototype if not found in the table).
pub(in crate::node) fn primordial_method<'s>(
    cx: &mut Cx<'s>,
    target: IntrinsicId,
    name: &str,
    len: u32,
) -> JsResult<Local<'s>> {
    if let Some(f) = host_of(target, name) {
        return Ok(cx
            .new_builtin_closure(f, name, len, Local::undefined())
            .into());
    }
    let proto = cx.intrinsic(target);
    cx.get(proto, name)
}

/// Creates the comparison record (`Cmp`) for the current realm.
#[cold]
#[inline(never)]
pub(super) fn make_data<'s>(cx: &mut Cx<'s>) -> JsResult<Cmp<'s>> {
    let rec = cx.new_record(&[Local::undefined(); Slot::Count as usize]);
    let cmp = Cmp(rec);

    const KEYS: [(Slot, &str); 23] = [
        (Slot::KeyConstructor, "constructor"),
        (Slot::KeyLength, "length"),
        (Slot::KeySize, "size"),
        (Slot::KeyByteLength, "byteLength"),
        (Slot::KeyByteOffset, "byteOffset"),
        (Slot::KeyBuffer, "buffer"),
        (Slot::KeySource, "source"),
        (Slot::KeyFlags, "flags"),
        (Slot::KeyLastIndex, "lastIndex"),
        (Slot::KeyMessage, "message"),
        (Slot::KeyName, "name"),
        (Slot::KeyCause, "cause"),
        (Slot::KeyErrors, "errors"),
        (Slot::KeyHref, "href"),
        (Slot::KeyProtocol, "protocol"),
        (Slot::KeyAuth, "auth"),
        (Slot::KeyPath, "path"),
        (Slot::KeyHas, "has"),
        (Slot::KeyGet, "get"),
        (Slot::KeyValues, "values"),
        (Slot::KeyEntries, "entries"),
        (Slot::KeyNext, "next"),
        (Slot::KeyReturn, "return"),
    ];
    for (slot, text) in KEYS {
        let k = cx.key(text);
        cmp.set(cx, slot, k.value());
    }
    cmp.set(
        cx,
        Slot::KeyToStringTag,
        cx.well_known_symbol(WellKnownSymbol::TO_STRING_TAG),
    );
    cmp.set(
        cx,
        Slot::KeyIterator,
        cx.well_known_symbol(WellKnownSymbol::ITERATOR),
    );

    // wellKnownConstructors (matches Node 24.22.1 lib/internal/util/comparisons.js).
    let ctors = cx.new_collection(Local::null(), ObjectClass::Set);
    const WELL_KNOWN: [IntrinsicId; 30] = [
        IntrinsicId::Array,
        IntrinsicId::ArrayBuffer,
        IntrinsicId::BigInt,
        IntrinsicId::BigInt64Array,
        IntrinsicId::BigUint64Array,
        IntrinsicId::Boolean,
        IntrinsicId::DataView,
        IntrinsicId::Date,
        IntrinsicId::Error,
        IntrinsicId::Float32Array,
        IntrinsicId::Float64Array,
        IntrinsicId::Function,
        IntrinsicId::Int16Array,
        IntrinsicId::Int32Array,
        IntrinsicId::Int8Array,
        IntrinsicId::Map,
        IntrinsicId::Number,
        IntrinsicId::Object,
        IntrinsicId::Promise,
        IntrinsicId::RegExp,
        IntrinsicId::Set,
        IntrinsicId::String,
        IntrinsicId::Symbol,
        IntrinsicId::Uint16Array,
        IntrinsicId::Uint32Array,
        IntrinsicId::Uint8Array,
        IntrinsicId::Uint8ClampedArray,
        IntrinsicId::WeakMap,
        IntrinsicId::WeakSet,
        IntrinsicId::Float16Array,
    ];
    for id in WELL_KNOWN {
        if cx.has_intrinsic(id) {
            let ctor = cx.intrinsic(id);
            cx.collection_set(ctors, ObjectClass::Set, ctor, ctor)?;
        }
    }
    cmp.set(cx, Slot::WellKnownCtors, ctors);

    const INTRINSICS: [(Slot, IntrinsicId); 15] = [
        (Slot::ObjProto, IntrinsicId::ObjectPrototype),
        (Slot::ObjCtor, IntrinsicId::Object),
        (Slot::ArrProto, IntrinsicId::ArrayPrototype),
        (Slot::ArrCtor, IntrinsicId::Array),
        (Slot::ErrorProto, IntrinsicId::ErrorPrototype),
        (Slot::IterProto, IntrinsicId::IteratorPrototype),
        (Slot::SetProto, IntrinsicId::SetPrototype),
        (Slot::SetCtor, IntrinsicId::Set),
        (Slot::SetIterProto, IntrinsicId::SetIteratorPrototype),
        (Slot::MapProto, IntrinsicId::MapPrototype),
        (Slot::MapCtor, IntrinsicId::Map),
        (Slot::MapIterProto, IntrinsicId::MapIteratorPrototype),
        (Slot::AbProto, IntrinsicId::ArrayBufferPrototype),
        (Slot::SabProto, IntrinsicId::SharedArrayBufferPrototype),
        (Slot::DvProto, IntrinsicId::DataViewPrototype),
    ];
    for (slot, id) in INTRINSICS {
        let v = cx.intrinsic(id);
        cmp.set(cx, slot, v);
    }

    // Capture `%IteratorPrototype%[Symbol.iterator]` iff it is still the VM's original builtin,
    // and ensure `%Set.prototype%`, `%Map.prototype%`, `%SetIteratorPrototype%`, and
    // `%MapIteratorPrototype%` are all marked as prototypes so any structural change bumps
    // `cx.prototype_changes()`.
    let tmp_set = cx.new_collection(cmp.get(cx, Slot::SetProto), ObjectClass::Set);
    let tmp_iter = cx.new_collection_iterator(tmp_set, ObjectClass::Set, false, true)?;
    let tmp_map = cx.new_collection(cmp.get(cx, Slot::MapProto), ObjectClass::Map);
    let _ = cx.new_collection_iterator(tmp_map, ObjectClass::Map, true, true)?;
    if cx.walk(tmp_iter, &COLLECTION_IDS).is_some()
        && let Some(iter_proto) = cmp.obj(cx, Slot::IterProto)
        && let Some(key_iter) = cmp.key(cx, Slot::KeyIterator)
        && let Some(val) = cx
            .get_own_property(iter_proto, key_iter)?
            .and_then(|d| d.value)
    {
        cmp.set(cx, Slot::IterProtoSymIter, val);
    }

    let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let to_str = cx.get(obj_proto, "toString")?;
    cmp.set(cx, Slot::ObjProtoToString, to_str);

    const CAPTURES: [(Slot, IntrinsicId, &str, bool); 14] = [
        (Slot::SetSizeGet, IntrinsicId::SetPrototype, "size", true),
        (Slot::SetHas, IntrinsicId::SetPrototype, "has", false),
        (Slot::SetValues, IntrinsicId::SetPrototype, "values", false),
        (
            Slot::SetIterNext,
            IntrinsicId::SetIteratorPrototype,
            "next",
            false,
        ),
        (Slot::MapSizeGet, IntrinsicId::MapPrototype, "size", true),
        (Slot::MapHas, IntrinsicId::MapPrototype, "has", false),
        (Slot::MapGet, IntrinsicId::MapPrototype, "get", false),
        (
            Slot::MapEntries,
            IntrinsicId::MapPrototype,
            "entries",
            false,
        ),
        (
            Slot::MapIterNext,
            IntrinsicId::MapIteratorPrototype,
            "next",
            false,
        ),
        (
            Slot::AbByteLengthGet,
            IntrinsicId::ArrayBufferPrototype,
            "byteLength",
            true,
        ),
        (
            Slot::SabByteLengthGet,
            IntrinsicId::SharedArrayBufferPrototype,
            "byteLength",
            true,
        ),
        (
            Slot::DvByteLengthGet,
            IntrinsicId::DataViewPrototype,
            "byteLength",
            true,
        ),
        (
            Slot::DvByteOffsetGet,
            IntrinsicId::DataViewPrototype,
            "byteOffset",
            true,
        ),
        (
            Slot::DvBufferGet,
            IntrinsicId::DataViewPrototype,
            "buffer",
            true,
        ),
    ];
    for (slot, target, name, getter) in CAPTURES {
        let proto = cx.intrinsic(target);
        cmp.capture_into(cx, slot, proto, target, name, getter)?;
    }
    if let Some(k_tag) = cmp.key(cx, Slot::KeyToStringTag) {
        for (proto_slot, tag_slot) in [
            (Slot::MapProto, Slot::MapTag),
            (Slot::SetProto, Slot::SetTag),
        ] {
            if let Some(proto) = cmp.obj(cx, proto_slot)
                && let Some(desc) = cx.get_own_property(proto, k_tag)?
                && let Some(val) = desc.value
                && val.is_string()
            {
                cmp.set(cx, tag_slot, val);
            }
        }
    }
    cmp.set(cx, Slot::PlainEpoch, Local::int32(-1));
    cmp.set(cx, Slot::MapProtoEpoch, Local::int32(-1));
    cmp.set(cx, Slot::SetProtoEpoch, Local::int32(-1));

    Ok(cmp)
}

/// Creates the `K.mods["ep9:comparisons"]` record: `{ __proto__: null, isDeepEqual,
/// isDeepStrictEqual, isPartialStrictEqual }`.
pub(crate) fn make_comparisons<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let cmp = make_data(cx)?;
    let exports = cx.new_object_with_proto(Local::null());
    cx.define_host_members(exports, comparisons_table, cmp.0)?;
    Ok(exports.into())
}

fn comparisons_table(t: &mut HostTable) {
    t.file("node:internal/util/comparisons");
    t.method("isDeepEqual", 2, host_is_deep_equal).enumerable();
    t.method("isDeepStrictEqual", 3, host_is_deep_strict_equal)
        .enumerable();
    t.method("isPartialStrictEqual", 2, host_is_partial_strict_equal)
        .enumerable();
}

fn host_is_deep_equal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(cmp) = Cmp::from_local(cx.closure_data(args.callee())) else {
        return Err(cx.throw_type_error("ep9_rt: missing comparison state"));
    };
    let eq = deep_equal(cx, cmp, args.get(0), args.get(1), Mode::Loose)?;
    Ok(Local::boolean(eq))
}

fn host_is_deep_strict_equal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(cmp) = Cmp::from_local(cx.closure_data(args.callee())) else {
        return Err(cx.throw_type_error("ep9_rt: missing comparison state"));
    };
    let mode = if cx.to_boolean(args.get(2)) {
        Mode::StrictWithoutPrototypes
    } else {
        Mode::Strict
    };
    let eq = deep_equal(cx, cmp, args.get(0), args.get(1), mode)?;
    Ok(Local::boolean(eq))
}

fn host_is_partial_strict_equal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(cmp) = Cmp::from_local(cx.closure_data(args.callee())) else {
        return Err(cx.throw_type_error("ep9_rt: missing comparison state"));
    };
    let eq = deep_equal(cx, cmp, args.get(0), args.get(1), Mode::Partial)?;
    Ok(Local::boolean(eq))
}

/// Entry point for Rust callers (`node/assert/checks.rs` and `make_comparisons`).
pub(super) fn deep_equal<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    val1: Local<'s>,
    val2: Local<'s>,
    mode: Mode,
) -> JsResult<bool> {
    let mut memos = Memos::new();
    let mut state = State { js_epoch: 0 };
    inner_deep_equal(cx, cmp, val1, val2, mode, &mut memos, &mut state)
}

/// Direct Rust entry point for `util.isDeepStrictEqual(a, b, skipPrototype)` without a nested
/// JS call into `K.mods["ep9:comparisons"]`.
pub(crate) fn is_deep_strict_equal_direct<'s>(
    cx: &mut Cx<'s>,
    cmp_val: Local<'s>,
    val1: Local<'s>,
    val2: Local<'s>,
    skip_prototype: Local<'s>,
) -> JsResult<bool> {
    let Some(cmp) = Cmp::from_local(cmp_val) else {
        return Err(cx.throw_type_error("ep9_rt: missing comparison state"));
    };
    let mode = if cx.to_boolean(skip_prototype) {
        Mode::StrictWithoutPrototypes
    } else {
        Mode::Strict
    };
    deep_equal(cx, cmp, val1, val2, mode)
}

/// Non-generic cycle guard state returned by [`Memos::enter`] and paired with [`Memos::leave`].
enum CycleGuard {
    Early(bool),
    First,
    Deep,
    Set,
}

/// Stack-only cycle tracker matching Node's `handleCycles`. Allocates a VM `Set` only at nesting
/// depth >= 2, keeping depth 0-1 completely allocation-free.
struct Memos<'s> {
    has_ab: bool,
    deep: bool,
    a: Local<'s>,
    b: Local<'s>,
    c: Local<'s>,
    d: Local<'s>,
    set: Option<Local<'s, JsObject>>,
}

impl<'s> Memos<'s> {
    #[inline(always)]
    fn new() -> Memos<'s> {
        let u = Local::undefined();
        Memos {
            has_ab: false,
            deep: false,
            a: u,
            b: u,
            c: u,
            d: u,
            set: None,
        }
    }

    #[inline]
    fn enter(&mut self, cx: &mut Cx<'s>, val1: Local<'s>, val2: Local<'s>) -> JsResult<CycleGuard> {
        if !self.has_ab {
            self.has_ab = true;
            self.a = val1;
            self.b = val2;
            return Ok(CycleGuard::First);
        }
        self.enter_nested(cx, val1, val2)
    }

    #[inline(never)]
    fn enter_nested(
        &mut self,
        cx: &mut Cx<'s>,
        val1: Local<'s>,
        val2: Local<'s>,
    ) -> JsResult<CycleGuard> {
        if self.set.is_none() {
            if !self.deep {
                if cx.is_strictly_equal(self.a, val1) {
                    return Ok(CycleGuard::Early(cx.is_strictly_equal(self.b, val2)));
                }
                if cx.is_strictly_equal(self.b, val2) {
                    return Ok(CycleGuard::Early(false));
                }
                self.c = val1;
                self.d = val2;
                self.deep = true;
                return Ok(CycleGuard::Deep);
            }
            let set = cx.new_collection(Local::null(), ObjectClass::Set);
            cx.collection_set(set, ObjectClass::Set, self.a, self.a)?;
            cx.collection_set(set, ObjectClass::Set, self.b, self.b)?;
            cx.collection_set(set, ObjectClass::Set, self.c, self.c)?;
            cx.collection_set(set, ObjectClass::Set, self.d, self.d)?;
            self.set = Some(set);
        }
        let Some(set) = self.set else {
            return Ok(CycleGuard::Set);
        };
        let orig_size = cx.collection_size(set, ObjectClass::Set)?;
        cx.collection_set(set, ObjectClass::Set, val1, val1)?;
        cx.collection_set(set, ObjectClass::Set, val2, val2)?;
        let new_size = cx.collection_size(set, ObjectClass::Set)?;
        if orig_size + 2 != new_size {
            return Ok(CycleGuard::Early(orig_size == new_size));
        }
        Ok(CycleGuard::Set)
    }

    #[inline]
    fn leave(&mut self, cx: &mut Cx<'s>, val1: Local<'s>, val2: Local<'s>, guard: CycleGuard) {
        match guard {
            CycleGuard::Early(_) => {}
            CycleGuard::First => {
                self.has_ab = false;
                self.set = None;
            }
            CycleGuard::Deep => {
                self.deep = false;
                if let Some(set) = self.set {
                    let _ = cx.collection_delete(set, ObjectClass::Set, self.c);
                    let _ = cx.collection_delete(set, ObjectClass::Set, self.d);
                }
            }
            CycleGuard::Set => {
                if let Some(set) = self.set {
                    let _ = cx.collection_delete(set, ObjectClass::Set, val1);
                    let _ = cx.collection_delete(set, ObjectClass::Set, val2);
                }
            }
        }
    }
}

/// Monotonic counter incremented whenever JS code (getter, Proxy trap, user method, or loose
/// coercion) may have executed, allowing any frame to detect mutations since its own snapshot.
struct State {
    js_epoch: u64,
}

impl State {
    #[inline(always)]
    fn mark_js(&mut self) {
        self.js_epoch = self.js_epoch.wrapping_add(1);
    }
}

#[inline(always)]
fn is_non_fn_object(v: Local<'_>) -> bool {
    v.is_object() && !v.is_callable()
}

/// Checks whether `%Object.prototype%` and `%Array.prototype%` have no `Symbol.toStringTag`,
/// `%Object.prototype%.constructor === %Object%`, and `%Array.prototype%.constructor === %Array%`.
/// Caches the structural part against `cx.prototype_changes()`, and checks the writable
/// `constructor` data properties directly via `cx.own_is_as`.
#[inline]
fn plain_protos_clean<'s>(cx: &mut Cx<'s>, cmp: Cmp<'s>) -> bool {
    let Some(epoch) = cx.prototype_changes() else {
        return false;
    };
    let (Some(obj_proto), Some(arr_proto), Some(key_ctor), Some(key_tag), Some(key_size)) = (
        cmp.obj(cx, Slot::ObjProto),
        cmp.obj(cx, Slot::ArrProto),
        cmp.key(cx, Slot::KeyConstructor),
        cmp.key(cx, Slot::KeyToStringTag),
        cmp.key(cx, Slot::KeySize),
    ) else {
        return false;
    };
    let obj_ctor = cmp.get(cx, Slot::ObjCtor);
    let arr_ctor = cmp.get(cx, Slot::ArrCtor);
    // Writable data properties can be overwritten without bumping `proto_epoch`.
    if !cx.own_is_as(obj_proto, key_ctor, obj_ctor, false)
        || !cx.own_is_as(arr_proto, key_ctor, arr_ctor, false)
    {
        return false;
    }
    let epoch_i32 = epoch as i32;
    if cmp.get(cx, Slot::PlainEpoch).as_int32() == Some(epoch_i32) {
        return true;
    }
    // Also prove `size` is absent from `Object.prototype` and `Array.prototype` because Node's
    // `keyCheck` evaluates `val2.size === 0` for non-empty arrays with no non-index keys.
    let ok = cx.reads_undefined(obj_proto, key_tag)
        && !cx.has_own_property(arr_proto, key_tag).unwrap_or(true)
        && cx.reads_undefined(obj_proto, key_size)
        && !cx.has_own_property(arr_proto, key_size).unwrap_or(true)
        && cx.get_prototype_of(obj_proto).is_ok_and(|p| p.is_null())
        && cx
            .get_prototype_of(arr_proto)
            .is_ok_and(|p| p.is_same_bits(&obj_proto));
    if ok {
        cmp.set(cx, Slot::PlainEpoch, Local::int32(epoch_i32));
    }
    ok
}

/// `innerDeepEqual` (Node `lib/internal/util/comparisons.js`).
#[inline]
fn inner_deep_equal<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    val1: Local<'s>,
    val2: Local<'s>,
    mode: Mode,
    memos: &mut Memos<'s>,
    state: &mut State,
) -> JsResult<bool> {
    // Fast identical-bits check: covers identical objects, same ints/floats (including -0 == -0,
    // +0 == +0, NaN == NaN), booleans, null, undefined, symbols, interned strings.
    if val1.is_same_bits(&val2) {
        return Ok(true);
    }

    // Strict equality (`===`), handling +0/-0 and identical string contents.
    if cx.is_strictly_equal(val1, val2) {
        if let Some(n) = val1.as_number()
            && n == 0.0
        {
            return Ok(cx.same_value(val1, val2) || mode == Mode::Loose);
        }
        return Ok(true);
    }

    if mode != Mode::Loose {
        if let Some(n1) = val1.as_number() {
            return Ok(n1.is_nan() && val2.as_number().is_some_and(f64::is_nan));
        }
        if !is_non_fn_object(val1) || !is_non_fn_object(val2) {
            return Ok(false);
        }
    } else {
        if !is_non_fn_object(val1) {
            if is_non_fn_object(val2) {
                return Ok(false);
            }
            if val1.as_number().is_some_and(f64::is_nan)
                && val2.as_number().is_some_and(f64::is_nan)
            {
                return Ok(true);
            }
            state.mark_js();
            return cx.is_loosely_equal(val1, val2);
        }
        if !is_non_fn_object(val2) {
            return Ok(false);
        }
    }

    let (Some(o1), Some(o2)) = (val1.as_object(), val2.as_object()) else {
        return Ok(false);
    };
    object_comparison_start(cx, cmp, o1, o2, mode, memos, state)
}

/// Fast path for two plain objects (`{ a: 1, b: 2 }`) with `%Object.prototype%`, no symbols,
/// no accessors, no elements, not Errors, and <= `PLAIN_CAP` own properties.
/// Returns `Ok(Some(eq))` if handled completely, `Ok(None)` to fall back to the general path.
fn try_plain_objects<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    o1: Local<'s, JsObject>,
    o2: Local<'s, JsObject>,
    mode: Mode,
    memos: &mut Memos<'s>,
    state: &mut State,
) -> JsResult<Option<bool>> {
    // `own_enumerable_fields` requires pure `OBJECT` kind (rejects Proxies, Arrays, Errors,
    // slot objects, wrappers, etc.) before calling `get_prototype_of`, so no Proxy trap fires.
    let Some(key_ctor) = cmp.key(cx, Slot::KeyConstructor) else {
        return Ok(None);
    };
    let mut f1 = [(key_ctor, Local::undefined()); PLAIN_CAP];
    let Some(n1) = cx.own_enumerable_fields(o1, &mut f1) else {
        return Ok(None);
    };
    let mut f2 = [(key_ctor, Local::undefined()); PLAIN_CAP];
    let Some(n2) = cx.own_enumerable_fields(o2, &mut f2) else {
        return Ok(None);
    };
    let Some(obj_proto) = cmp.obj(cx, Slot::ObjProto) else {
        return Ok(None);
    };
    let (p1, p2) = (cx.get_prototype_of(o1)?, cx.get_prototype_of(o2)?);
    if !p1.is_same_bits(&obj_proto) || !p2.is_same_bits(&obj_proto) {
        return Ok(None);
    }
    if !plain_protos_clean(cx, cmp) {
        return Ok(None);
    }
    // Own `constructor` (even non-enumerable) changes `kStrict` constructor matching.
    if mode == Mode::Strict
        && (cx.has_own_property(o1, key_ctor)? || cx.has_own_property(o2, key_ctor)?)
    {
        return Ok(None);
    }

    if mode != Mode::Partial && n1 != n2 {
        return Ok(Some(false));
    }
    if n2 == 0 {
        return Ok(Some(true));
    }

    let Some(f1_slice) = f1.get(..n1) else {
        return Ok(None);
    };
    let Some(f2_slice) = f2.get(..n2) else {
        return Ok(None);
    };

    let guard = memos.enter(cx, o1.into(), o2.into())?;
    if let CycleGuard::Early(eq) = guard {
        return Ok(Some(eq));
    }
    let res = compare_plain_fields(cx, cmp, o1, o2, f1_slice, f2_slice, mode, memos, state);
    memos.leave(cx, o1.into(), o2.into(), guard);
    res.map(Some)
}

#[allow(clippy::too_many_arguments)]
fn compare_plain_fields<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    o1: Local<'s, JsObject>,
    o2: Local<'s, JsObject>,
    f1: &[(Local<'s, JsKey>, Local<'s>)],
    f2: &[(Local<'s, JsKey>, Local<'s>)],
    mode: Mode,
    memos: &mut Memos<'s>,
    state: &mut State,
) -> JsResult<bool> {
    let snap_epoch = state.js_epoch;
    let n2 = f2.len();
    let mut i = 0usize;

    // Ordered prefix (when not in Partial mode, where `keys1` is not checked in order).
    if mode != Mode::Partial {
        while i < n2 {
            let (Some(&(k1, v1_snap)), Some(&(k2, v2_snap))) = (f1.get(i), f2.get(i)) else {
                break;
            };
            if !k1.is_same_bits(&k2) {
                break;
            }
            let (v1, v2) = if state.js_epoch != snap_epoch {
                (cx.get(o1, k2)?, cx.get(o2, k2)?)
            } else {
                (v1_snap, v2_snap)
            };
            if !v1.is_same_bits(&v2) && !inner_deep_equal(cx, cmp, v1, v2, mode, memos, state)? {
                return Ok(false);
            }
            i += 1;
        }
    }

    // Remaining (unordered or Partial) keys.
    while i < n2 {
        let Some(&(k2, v2_snap)) = f2.get(i) else {
            break;
        };
        if state.js_epoch != snap_epoch {
            let Some(desc) = cx.get_own_property(o1, k2)? else {
                return Ok(false);
            };
            if desc.enumerable != Some(true) {
                return Ok(false);
            }
            let v1 = match desc.value {
                Some(v) => v,
                None => cx.get(o1, k2)?,
            };
            let v2 = cx.get(o2, k2)?;
            if !v1.is_same_bits(&v2) && !inner_deep_equal(cx, cmp, v1, v2, mode, memos, state)? {
                return Ok(false);
            }
        } else {
            let mut found: Option<Local<'s>> = None;
            for &(k1, v1_snap) in f1 {
                if k1.is_same_bits(&k2) {
                    found = Some(v1_snap);
                    break;
                }
            }
            let Some(v1) = found else {
                return Ok(false);
            };
            if !v1.is_same_bits(&v2_snap)
                && !inner_deep_equal(cx, cmp, v1, v2_snap, mode, memos, state)?
            {
                return Ok(false);
            }
        }
        i += 1;
    }
    Ok(true)
}

/// Fast path for two plain Arrays (`[1, 2]`) with `%Array.prototype%`, no extra named keys, and
/// matching length (or `len1 >= len2` in Partial mode).
fn try_plain_arrays<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    o1: Local<'s, JsObject>,
    o2: Local<'s, JsObject>,
    mode: Mode,
    memos: &mut Memos<'s>,
    state: &mut State,
) -> JsResult<Option<bool>> {
    if !cx.is_array(o1) || !cx.is_array(o2) || !cx.has_no_names(o1) || !cx.has_no_names(o2) {
        return Ok(None);
    }
    let Some(arr_proto) = cmp.obj(cx, Slot::ArrProto) else {
        return Ok(None);
    };
    let (p1, p2) = (cx.get_prototype_of(o1)?, cx.get_prototype_of(o2)?);
    if !p1.is_same_bits(&arr_proto) || !p2.is_same_bits(&arr_proto) {
        return Ok(None);
    }
    if !plain_protos_clean(cx, cmp) {
        return Ok(None);
    }
    let (Some(len1), Some(len2)) = (cx.array_length(o1), cx.array_length(o2)) else {
        return Ok(None);
    };
    if len1 != len2 && (mode != Mode::Partial || len1 < len2) {
        return Ok(Some(false));
    }
    if len2 == 0 {
        return Ok(Some(true));
    }
    let guard = memos.enter(cx, o1.into(), o2.into())?;
    if let CycleGuard::Early(eq) = guard {
        return Ok(Some(eq));
    }
    let res = if mode == Mode::Partial {
        partial_array_equiv(cx, cmp, o1, o2, mode, memos, state)
    } else {
        array_equiv(cx, cmp, o1, o2, mode, memos, state)
    };
    memos.leave(cx, o1.into(), o2.into(), guard);
    res.map(Some)
}

/// Fast path for two plain `Map` or `Set` instances with untouched `%Map.prototype%` /
/// `%Set.prototype%` and zero own properties, skipping constructor/toStringTag `[[Get]]`s,
/// `Object.keys`/`Object.getOwnPropertySymbols` array allocations, and redundant prototype checks.
fn try_plain_collections<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    o1: Local<'s, JsObject>,
    o2: Local<'s, JsObject>,
    mode: Mode,
    memos: &mut Memos<'s>,
    state: &mut State,
) -> JsResult<Option<bool>> {
    let Some(class) = cx.object_class(o1) else {
        return Ok(None);
    };
    if !matches!(class, ObjectClass::Map | ObjectClass::Set) || cx.object_class(o2) != Some(class) {
        return Ok(None);
    }
    if !cx.is_quiet_object(o1) || !cx.is_quiet_object(o2) {
        return Ok(None);
    }
    let proto_slot = if class == ObjectClass::Map {
        Slot::MapProto
    } else {
        Slot::SetProto
    };
    let Some(proto) = cmp.obj(cx, proto_slot) else {
        return Ok(None);
    };
    if !cx.get_prototype_of(o1)?.is_same_bits(&proto)
        || !cx.get_prototype_of(o2)?.is_same_bits(&proto)
    {
        return Ok(None);
    }
    if !collection_proto_clean(cx, cmp, class, mode == Mode::Strict, true) {
        return Ok(None);
    }
    let k1 = cx.own_property_keys(o1)?;
    if cx.array_length(k1) != Some(0) {
        return Ok(None);
    }
    let k2 = cx.own_property_keys(o2)?;
    if cx.array_length(k2) != Some(0) {
        return Ok(None);
    }
    let s1 = cx.collection_size(o1, class)?;
    let s2 = cx.collection_size(o2, class)?;
    if s1 != s2 && (mode != Mode::Partial || s1 < s2) {
        return Ok(Some(false));
    }
    if s2 == 0 {
        return Ok(Some(true));
    }
    let guard = memos.enter(cx, o1.into(), o2.into())?;
    if let CycleGuard::Early(eq) = guard {
        return Ok(Some(eq));
    }
    let cf = CollFast {
        a: true,
        b: true,
        epoch: state.js_epoch,
    };
    let res = if class == ObjectClass::Map {
        map_equiv_with_cf(cx, cmp, o1, o2, mode, memos, cf, state)
    } else {
        set_equiv_with_cf(cx, cmp, o1, o2, mode, memos, cf, state)
    };
    memos.leave(cx, o1.into(), o2.into(), guard);
    res.map(Some)
}

/// `objectComparisonStart` (Node `lib/internal/util/comparisons.js`).
fn object_comparison_start<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    val1: Local<'s, JsObject>,
    val2: Local<'s, JsObject>,
    mode: Mode,
    memos: &mut Memos<'s>,
    state: &mut State,
) -> JsResult<bool> {
    cx.check_native_stack()?;
    cx.poll_interrupt()?;

    // Zero-allocation fast paths for plain objects and plain arrays, plus fast plain Map/Set.
    if let Some(eq) = try_plain_objects(cx, cmp, val1, val2, mode, memos, state)? {
        return Ok(eq);
    }
    if let Some(eq) = try_plain_arrays(cx, cmp, val1, val2, mode, memos, state)? {
        return Ok(eq);
    }
    if let Some(eq) = try_plain_collections(cx, cmp, val1, val2, mode, memos, state)? {
        return Ok(eq);
    }

    let Some(key_ctor) = cmp.key(cx, Slot::KeyConstructor) else {
        return Ok(false);
    };
    let Some(key_tag) = cmp.key(cx, Slot::KeyToStringTag) else {
        return Ok(false);
    };

    if mode == Mode::Strict {
        state.mark_js();
        let c1 = cx.get(val1, key_ctor)?;
        let well_known = cmp.get(cx, Slot::WellKnownCtors);
        let in_well_known = cx.collection_has(well_known, ObjectClass::Set, c1)?;
        let check_ctor = if in_well_known {
            true
        } else {
            let c1b = cx.get(val1, key_ctor)?;
            !c1b.is_undefined() && !cx.has_own_property(val1, key_ctor)?
        };
        if check_ctor {
            let c1c = cx.get(val1, key_ctor)?;
            let c2 = cx.get(val2, key_ctor)?;
            if !cx.is_strictly_equal(c1c, c2) {
                return Ok(false);
            }
        } else {
            let p1 = cx.get_prototype_of(val1)?;
            let p2 = cx.get_prototype_of(val2)?;
            if !cx.is_strictly_equal(p1, p2) {
                return Ok(false);
            }
        }
    }

    if cx.is_array_or_throw(val1)? {
        if !cx.is_array_or_throw(val2)? {
            return Ok(false);
        }
        state.mark_js();
        let len1 = cmp.read(cx, val1, Slot::KeyLength)?;
        let len2 = cmp.read(cx, val2, Slot::KeyLength)?;
        if !cx.is_strictly_equal(len1, len2) {
            if mode != Mode::Partial {
                return Ok(false);
            }
            // Match Node's `val1.length < val2.length` (re-reads both properties and applies §7.2.13).
            let len1b = cmp.read(cx, val1, Slot::KeyLength)?;
            let len2b = cmp.read(cx, val2, Slot::KeyLength)?;
            if js_less_than(cx, len1b, len2b)? {
                return Ok(false);
            }
        }
        if has_unequal_tag(cx, key_tag, val1, val2, state)? {
            return Ok(false);
        }
        let filter = if mode != Mode::Loose {
            ONLY_ENUMERABLE
        } else {
            ONLY_ENUMERABLE | SKIP_SYMBOLS
        };
        let keys2 = get_own_non_index_properties(cx, val2, filter, state)?;
        if mode != Mode::Partial {
            let keys1 = get_own_non_index_properties(cx, val1, filter, state)?;
            if cx.array_length(keys2) != cx.array_length(keys1) {
                return Ok(false);
            }
        }
        return key_check(
            cx,
            cmp,
            val1,
            val2,
            mode,
            memos,
            IterType::Array,
            Some(keys2),
            state,
        );
    }

    state.mark_js();
    let tag1_sym = cx.get(val1, key_tag)?;
    let mut val1_tag: Option<Local<'s>> = None;
    if tag1_sym.is_undefined() {
        let s = object_to_string(cx, cmp, val1)?;
        val1_tag = Some(s);
        if is_object_object_tag(cx, s)? {
            if slow_has_unequal_tag(cx, cmp, key_tag, s, val1, val2, state)? {
                return Ok(false);
            }
            return key_check(
                cx,
                cmp,
                val1,
                val2,
                mode,
                memos,
                IterType::None,
                None,
                state,
            );
        }
    }

    let class1 = cx.object_class(val1);
    if class1 == Some(ObjectClass::Set) {
        if cx.object_class(val2) != Some(ObjectClass::Set) {
            return Ok(false);
        }
        let before = state.js_epoch;
        let (s1, s2) = read_collection_sizes(cx, cmp, val1, val2, ObjectClass::Set, state)?;
        if !cx.is_strictly_equal(s1, s2) {
            if mode != Mode::Partial {
                return Ok(false);
            }
            if state.js_epoch == before {
                if s1.as_number().unwrap_or(f64::NAN) < s2.as_number().unwrap_or(f64::NAN) {
                    return Ok(false);
                }
            } else {
                let s1b = cmp.read(cx, val1, Slot::KeySize)?;
                let s2b = cmp.read(cx, val2, Slot::KeySize)?;
                if js_less_than(cx, s1b, s2b)? {
                    return Ok(false);
                }
            }
        }
        if has_unequal_tag(cx, key_tag, val1, val2, state)? {
            return Ok(false);
        }
        return key_check(cx, cmp, val1, val2, mode, memos, IterType::Set, None, state);
    } else if class1 == Some(ObjectClass::Map) {
        if cx.object_class(val2) != Some(ObjectClass::Map) {
            return Ok(false);
        }
        let before = state.js_epoch;
        let (s1, s2) = read_collection_sizes(cx, cmp, val1, val2, ObjectClass::Map, state)?;
        if !cx.is_strictly_equal(s1, s2) {
            if mode != Mode::Partial {
                return Ok(false);
            }
            if state.js_epoch == before {
                if s1.as_number().unwrap_or(f64::NAN) < s2.as_number().unwrap_or(f64::NAN) {
                    return Ok(false);
                }
            } else {
                let s1b = cmp.read(cx, val1, Slot::KeySize)?;
                let s2b = cmp.read(cx, val2, Slot::KeySize)?;
                if js_less_than(cx, s1b, s2b)? {
                    return Ok(false);
                }
            }
        }
        if has_unequal_tag(cx, key_tag, val1, val2, state)? {
            return Ok(false);
        }
        return key_check(cx, cmp, val1, val2, mode, memos, IterType::Map, None, state);
    } else if is_array_buffer_view(cx, val1) {
        if cx.typed_array_element(val1) != cx.typed_array_element(val2) {
            return Ok(false);
        }
        let partial_diff_len = if mode == Mode::Partial {
            let bl1 = read_view_byte_length(cx, cmp, val1, state)?;
            let bl2 = read_view_byte_length(cx, cmp, val2, state)?;
            !cx.is_strictly_equal(bl1, bl2)
        } else {
            false
        };
        if partial_diff_len {
            if !is_partial_array_buffer_view(cx, cmp, val1, val2, state)? {
                return Ok(false);
            }
        } else if mode == Mode::Loose && is_float_typed_array(cx, val1) {
            if !are_similar_float_arrays(cx, val1, val2)? {
                return Ok(false);
            }
        } else if !are_similar_typed_arrays(cx, cmp, val1, val2, state)? {
            return Ok(false);
        }
        let filter = if mode != Mode::Loose {
            ONLY_ENUMERABLE
        } else {
            ONLY_ENUMERABLE | SKIP_SYMBOLS
        };
        let keys2 = get_own_non_index_properties(cx, val2, filter, state)?;
        if mode != Mode::Partial {
            let keys1 = get_own_non_index_properties(cx, val1, filter, state)?;
            if cx.array_length(keys2) != cx.array_length(keys1) {
                return Ok(false);
            }
        }
        return key_check(
            cx,
            cmp,
            val1,
            val2,
            mode,
            memos,
            IterType::None,
            Some(keys2),
            state,
        );
    } else if class1 == Some(ObjectClass::Date) {
        if cx.object_class(val2) != Some(ObjectClass::Date)
            || has_unequal_tag(cx, key_tag, val1, val2, state)?
        {
            return Ok(false);
        }
        let t1 = cx
            .slot(val1, ObjectClass::Date, 0)?
            .as_number()
            .unwrap_or(f64::NAN);
        let t2 = cx
            .slot(val2, ObjectClass::Date, 0)?
            .as_number()
            .unwrap_or(f64::NAN);
        if t1 != t2 && (!t1.is_nan() || !t2.is_nan()) {
            return Ok(false);
        }
    } else if class1 == Some(ObjectClass::RegExp) {
        if cx.object_class(val2) != Some(ObjectClass::RegExp)
            || !are_similar_regexps(cx, cmp, val1, val2)?
            || has_unequal_tag(cx, key_tag, val1, val2, state)?
        {
            return Ok(false);
        }
    } else if is_any_array_buffer(cx, val1) {
        if !is_any_array_buffer(cx, val2) || has_unequal_tag(cx, key_tag, val1, val2, state)? {
            return Ok(false);
        }
        let use_equal = if mode != Mode::Partial {
            true
        } else {
            let bl1 = read_buffer_byte_length(cx, cmp, val1, state)?;
            let bl2 = read_buffer_byte_length(cx, cmp, val2, state)?;
            cx.is_strictly_equal(bl1, bl2)
        };
        if use_equal {
            if !are_equal_array_buffers(cx, cmp, val1, val2, state)? {
                return Ok(false);
            }
        } else if !is_partial_buffer_bytes(cx, val1, val2)? {
            return Ok(false);
        }
    } else {
        let tag1 = match val1_tag {
            Some(t) => t,
            None => object_to_string(cx, cmp, val1)?,
        };
        if slow_has_unequal_tag(cx, cmp, key_tag, tag1, val1, val2, state)?
            || cx.is_array_or_throw(val2)?
            || is_array_buffer_view(cx, val2)
            || matches!(
                cx.object_class(val2),
                Some(ObjectClass::Set | ObjectClass::Map | ObjectClass::Date | ObjectClass::RegExp)
            )
            || is_any_array_buffer(cx, val2)
        {
            return Ok(false);
        } else if is_error(cx, cmp, val1.into())? {
            if !compare_error_objects(cx, cmp, val1, val2, mode, memos, state)? {
                return Ok(false);
            }
        } else if is_boxed_primitive(cx, val1)? {
            if !is_equal_boxed_primitive(cx, val1, val2)? {
                return Ok(false);
            }
        } else if is_url(cx, cmp, val1)? {
            if !is_url(cx, cmp, val2)? {
                return Ok(false);
            }
            let href_key = Slot::KeyHref.key_or(cx, cmp);
            let h1 = cx.get(val1, href_key)?;
            let h2 = cx.get(val2, href_key)?;
            if !cx.is_strictly_equal(h1, h2) {
                return Ok(false);
            }
        } else if cx.may_have_private(val1)
            && let Some(is_same) = native::same_keys(cx, val1.into(), val2.into())?
        {
            if !is_same {
                return Ok(false);
            }
        } else if is_boxed_primitive(cx, val2)?
            || is_error(cx, cmp, val2.into())?
            || matches!(class1, Some(ObjectClass::WeakMap | ObjectClass::WeakSet))
            || cx.is_promise(val1)
        {
            return Ok(false);
        }
    }

    key_check(
        cx,
        cmp,
        val1,
        val2,
        mode,
        memos,
        IterType::None,
        None,
        state,
    )
}

impl Slot {
    #[inline(always)]
    fn key_or<'s>(self, cx: &mut Cx<'s>, cmp: Cmp<'s>) -> Local<'s, JsKey> {
        cmp.key(cx, self).unwrap_or_else(|| cx.key(""))
    }
}

// ---- tag & type helpers ---------------------------------------------------------------------------

/// ECMAScript §7.2.13 `IsLessThan(x, y, true)` (`x < y`), handling Numbers, Strings, BigInts,
/// BigInt-vs-Number, BigInt-vs-String, and Objects via `ToPrimitive(..., Number)`.
#[cold]
#[inline(never)]
pub(super) fn js_less_than<'s>(cx: &mut Cx<'s>, x: Local<'s>, y: Local<'s>) -> JsResult<bool> {
    if let (Some(nx), Some(ny)) = (x.as_number(), y.as_number()) {
        return Ok(nx < ny);
    }
    let px = cx.to_primitive(x, ToPrimitiveHint::Number)?;
    let py = cx.to_primitive(y, ToPrimitiveHint::Number)?;
    if let (Some(sx), Some(sy)) = (px.as_string(), py.as_string()) {
        return str_less_than(cx, sx, sy);
    }
    if cx.is_bigint(px) && py.as_string().is_some() {
        return match cx.to_bigint(py) {
            Ok(by) => Ok(cmp_bigints(cx, px, by)?.is_lt()),
            Err(t) => {
                cx.catch_exception(t)?;
                Ok(false)
            }
        };
    }
    if px.as_string().is_some() && cx.is_bigint(py) {
        return match cx.to_bigint(px) {
            Ok(bx) => Ok(cmp_bigints(cx, bx, py)?.is_lt()),
            Err(t) => {
                cx.catch_exception(t)?;
                Ok(false)
            }
        };
    }
    let nx = cx.to_numeric(px)?;
    let ny = cx.to_numeric(py)?;
    if let (Some(a), Some(b)) = (nx.as_number(), ny.as_number()) {
        return Ok(a < b);
    }
    if cx.is_bigint(nx) && cx.is_bigint(ny) {
        return Ok(cmp_bigints(cx, nx, ny)?.is_lt());
    }
    if cx.is_bigint(nx)
        && let Some(fb) = ny.as_number()
    {
        if fb.is_nan() {
            return Ok(false);
        }
        if fb.is_infinite() {
            return Ok(fb > 0.0);
        }
        let trunc = fb.trunc();
        let tb = cx.number_to_bigint(trunc)?;
        let ord = cmp_bigints(cx, nx, tb)?;
        return Ok(ord.is_lt() || (ord.is_eq() && trunc < fb));
    }
    if let Some(fa) = nx.as_number()
        && cx.is_bigint(ny)
    {
        if fa.is_nan() {
            return Ok(false);
        }
        if fa.is_infinite() {
            return Ok(fa < 0.0);
        }
        let trunc = fa.trunc();
        let ta = cx.number_to_bigint(trunc)?;
        let ord = cmp_bigints(cx, ny, ta)?;
        return Ok(ord.is_gt() || (ord.is_eq() && fa < trunc));
    }
    Ok(false)
}

#[cold]
#[inline(never)]
fn cmp_bigints<'s>(cx: &mut Cx<'s>, a: Local<'s>, b: Local<'s>) -> JsResult<core::cmp::Ordering> {
    if let (Some(ia), Some(ib)) = (cx.bigint_to_i128(a), cx.bigint_to_i128(b)) {
        return Ok(ia.cmp(&ib));
    }
    let sa = cx.bigint_to_string(a, 10)?;
    let sb = cx.bigint_to_string(b, 10)?;
    let ta = cx.to_rust_string(sa)?;
    let tb = cx.to_rust_string(sb)?;
    let na = ta.starts_with('-');
    let nb = tb.starts_with('-');
    Ok(match (na, nb) {
        (true, false) => core::cmp::Ordering::Less,
        (false, true) => core::cmp::Ordering::Greater,
        (false, false) => ta.len().cmp(&tb.len()).then_with(|| ta.cmp(&tb)),
        (true, true) => tb.len().cmp(&ta.len()).then_with(|| tb.cmp(&ta)),
    })
}

#[cold]
#[inline(never)]
fn str_less_than<'s>(
    cx: &mut Cx<'s>,
    a: Local<'s, JsString>,
    b: Local<'s, JsString>,
) -> JsResult<bool> {
    let fa = cx.flatten(a)?;
    let fb = cx.flatten(b)?;
    let ua = cx.json_units(fa);
    let ub = cx.json_units(fb);
    let len_a = match ua {
        JsStr::Latin1(s) => s.len(),
        JsStr::Utf16(s) => s.len(),
    };
    let len_b = match ub {
        JsStr::Latin1(s) => s.len(),
        JsStr::Utf16(s) => s.len(),
    };
    let n = len_a.min(len_b);
    for i in 0..n {
        let ca = match ua {
            JsStr::Latin1(s) => u16::from(s.get(i).copied().unwrap_or(0)),
            JsStr::Utf16(s) => s.get(i).copied().unwrap_or(0),
        };
        let cb = match ub {
            JsStr::Latin1(s) => u16::from(s.get(i).copied().unwrap_or(0)),
            JsStr::Utf16(s) => s.get(i).copied().unwrap_or(0),
        };
        if ca != cb {
            return Ok(ca < cb);
        }
    }
    Ok(len_a < len_b)
}

#[inline(never)]
fn has_unequal_tag<'s>(
    cx: &mut Cx<'s>,
    key_tag: Local<'s, JsKey>,
    val1: Local<'s, JsObject>,
    val2: Local<'s, JsObject>,
    state: &mut State,
) -> JsResult<bool> {
    state.mark_js();
    let t1 = cx.get(val1, key_tag)?;
    let t2 = cx.get(val2, key_tag)?;
    Ok(!cx.is_strictly_equal(t1, t2))
}

#[cold]
#[inline(never)]
fn slow_has_unequal_tag<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    key_tag: Local<'s, JsKey>,
    val1_tag: Local<'s>,
    val1: Local<'s, JsObject>,
    val2: Local<'s, JsObject>,
    state: &mut State,
) -> JsResult<bool> {
    state.mark_js();
    let t1 = cx.get(val1, key_tag)?;
    if !t1.is_undefined() {
        let t2 = cx.get(val2, key_tag)?;
        if !t2.is_undefined() {
            let t1b = cx.get(val1, key_tag)?;
            let t2b = cx.get(val2, key_tag)?;
            return Ok(!cx.is_strictly_equal(t1b, t2b));
        }
    }
    let tag2 = object_to_string(cx, cmp, val2)?;
    Ok(!cx.is_strictly_equal(val1_tag, tag2))
}

#[cold]
#[inline(never)]
fn object_to_string<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    o: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let f = cmp.get(cx, Slot::ObjProtoToString);
    cx.call(f, o, &[])
}

fn is_object_object_tag<'s>(cx: &mut Cx<'s>, tag: Local<'s>) -> JsResult<bool> {
    let Some(s) = tag.as_string() else {
        return Ok(false);
    };
    if cx.string_len(s) != 15 {
        return Ok(false);
    }
    let flat = cx.flatten(s)?;
    Ok(match cx.json_units(flat) {
        ep9_vm::JsStr::Latin1(b) => b == b"[object Object]",
        ep9_vm::JsStr::Utf16(_) => cx.to_rust_string(s)? == "[object Object]",
    })
}

fn is_array_buffer_view(cx: &Cx<'_>, o: Local<'_, JsObject>) -> bool {
    cx.typed_array_element(o).is_some() || cx.is_data_view(o)
}

fn is_any_array_buffer(cx: &Cx<'_>, o: Local<'_, JsObject>) -> bool {
    cx.is_array_buffer(o) || cx.is_shared_array_buffer(o)
}

fn is_float_typed_array(cx: &Cx<'_>, o: Local<'_, JsObject>) -> bool {
    matches!(cx.typed_array_element(o), Some(FLOAT16 | FLOAT32 | FLOAT64))
}

/// Node's `isError(e)`: `isNativeError(e) || FunctionPrototypeSymbolHasInstance(Error, e)`.
/// Because `Error.prototype` is non-writable and non-configurable, `OrdinaryHasInstance(Error, e)`
/// is equivalent to walking `[[GetPrototypeOf]]` (with interrupt polling) against `%Error.prototype%`.
#[inline(never)]
pub(super) fn is_error_with_proto<'s>(
    cx: &mut Cx<'s>,
    error_proto: Option<Local<'s, JsObject>>,
    v: Local<'s>,
) -> JsResult<bool> {
    if cx.is_error(v) {
        return Ok(true);
    }
    let Some(mut cur) = v.as_object() else {
        return Ok(false);
    };
    let Some(error_proto) = error_proto else {
        return Ok(false);
    };
    let mut hops = 0u32;
    loop {
        let next = cx.prototype_walk_step(cur, &mut hops)?;
        let Some(next_obj) = next.as_object() else {
            return Ok(false);
        };
        if next_obj.is_same_bits(&error_proto) {
            return Ok(true);
        }
        cur = next_obj;
    }
}

fn is_error<'s>(cx: &mut Cx<'s>, cmp: Cmp<'s>, v: Local<'s>) -> JsResult<bool> {
    is_error_with_proto(cx, cmp.obj(cx, Slot::ErrorProto), v)
}

#[cold]
#[inline(never)]
fn compare_error_objects<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    val1: Local<'s, JsObject>,
    val2: Local<'s, JsObject>,
    mode: Mode,
    memos: &mut Memos<'s>,
    state: &mut State,
) -> JsResult<bool> {
    if !is_error(cx, cmp, val2.into())? {
        return Ok(false);
    }
    for prop in [
        Slot::KeyMessage,
        Slot::KeyName,
        Slot::KeyCause,
        Slot::KeyErrors,
    ] {
        if !is_enumerable_or_identical(cx, cmp, val1, val2, prop, mode, memos, state)? {
            return Ok(false);
        }
    }
    let cause_key = Slot::KeyCause.key_or(cx, cmp);
    let has2 = cx.has_own_property(val2, cause_key)?;
    let has1 = cx.has_own_property(val1, cause_key)?;
    Ok(has2 == has1 || (mode == Mode::Partial && !has2))
}

#[cold]
#[inline(never)]
fn is_url<'s>(cx: &mut Cx<'s>, cmp: Cmp<'s>, o: Local<'s, JsObject>) -> JsResult<bool> {
    let href = cmp.read(cx, o, Slot::KeyHref)?;
    if !cx.to_boolean(href) {
        return Ok(false);
    }
    let proto = cmp.read(cx, o, Slot::KeyProtocol)?;
    if !cx.to_boolean(proto) {
        return Ok(false);
    }
    let auth = cmp.read(cx, o, Slot::KeyAuth)?;
    if !auth.is_undefined() {
        return Ok(false);
    }
    let path = cmp.read(cx, o, Slot::KeyPath)?;
    Ok(path.is_undefined())
}

#[cold]
#[inline(never)]
fn symbol_primitive_data<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
) -> JsResult<Option<Local<'s>>> {
    match cx.this_primitive_value(o, PrimitiveType::Symbol) {
        Ok(p) => Ok(Some(p)),
        Err(t) => {
            cx.catch_exception(t)?;
            Ok(None)
        }
    }
}

#[cold]
#[inline(never)]
fn is_boxed_primitive<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<bool> {
    if cx.primitive_data(o).is_some() {
        return Ok(true);
    }
    Ok(symbol_primitive_data(cx, o)?.is_some())
}

#[cold]
#[inline(never)]
fn is_equal_boxed_primitive<'s>(
    cx: &mut Cx<'s>,
    val1: Local<'s, JsObject>,
    val2: Local<'s, JsObject>,
) -> JsResult<bool> {
    if let Some(p1) = cx.primitive_data(val1) {
        let Some(p2) = cx.primitive_data(val2) else {
            return Ok(false);
        };
        if p1.is_number() {
            return Ok(p2.is_number() && cx.same_value(p1, p2));
        }
        if p1.is_string() {
            return Ok(p2.is_string() && cx.is_strictly_equal(p1, p2));
        }
        if p1.is_bool() {
            return Ok(p2.is_bool() && cx.is_strictly_equal(p1, p2));
        }
        if cx.is_bigint(p1) {
            return Ok(cx.is_bigint(p2) && cx.is_strictly_equal(p1, p2));
        }
    }
    if let Some(s1) = symbol_primitive_data(cx, val1)? {
        let Some(s2) = symbol_primitive_data(cx, val2)? else {
            return Ok(false);
        };
        return Ok(cx.is_strictly_equal(s1, s2));
    }
    Ok(false)
}

#[cold]
#[inline(never)]
fn are_similar_regexps<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
) -> JsResult<bool> {
    for slot in [Slot::KeySource, Slot::KeyFlags, Slot::KeyLastIndex] {
        let k = slot.key_or(cx, cmp);
        let va = cx.get(a, k)?;
        let vb = cx.get(b, k)?;
        if !cx.is_strictly_equal(va, vb) {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn is_enumerable_or_identical<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    val1: Local<'s, JsObject>,
    val2: Local<'s, JsObject>,
    prop: Slot,
    mode: Mode,
    memos: &mut Memos<'s>,
    state: &mut State,
) -> JsResult<bool> {
    let key = prop.key_or(cx, cmp);
    if is_own_enumerable(cx, val2, key)? {
        return Ok(true);
    }
    if mode == Mode::Partial {
        let v2 = cx.get(val2, key)?;
        if v2.is_undefined() {
            return Ok(true);
        }
        if prop as u64 == Slot::KeyMessage as u64
            && v2.as_string().is_some_and(|s| cx.string_len(s) == 0)
        {
            return Ok(true);
        }
    }
    let v1 = cx.get(val1, key)?;
    let v2 = cx.get(val2, key)?;
    inner_deep_equal(cx, cmp, v1, v2, mode, memos, state)
}

fn is_own_enumerable<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    key: Local<'s, JsKey>,
) -> JsResult<bool> {
    Ok(cx
        .get_own_property(o, key)?
        .is_some_and(|d| d.enumerable == Some(true)))
}

// ---- ArrayBuffer / TypedArray / DataView helpers --------------------------------------------------

/// Verifies that `o` is a quiet object whose `[[Prototype]]` is `proto_slot`, none of the keys in
/// `checks` are shadowed as own properties on `o`, and every `(key, expected, is_getter)` entry
/// still matches on `proto` (plus optional iterator-prototype check
/// `(iter_proto, key, expected, check_sym_iter)`).
#[inline(never)]
fn proto_slots_clean<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    o: Local<'s, JsObject>,
    proto_slot: Slot,
    iter_check: Option<(Slot, Slot, Slot, bool)>,
    checks: &[(Slot, Slot, bool)],
) -> JsResult<bool> {
    if !cx.is_quiet_object(o) {
        return Ok(false);
    }
    let Some(proto) = cmp.obj(cx, proto_slot) else {
        return Ok(false);
    };
    if !cx.get_prototype_of(o)?.is_same_bits(&proto) {
        return Ok(false);
    }
    if let Some((ip_slot, ik_slot, if_slot, check_sym_iter)) = iter_check {
        let (Some(ip), Some(ik), Some(k_ret)) = (
            cmp.obj(cx, ip_slot),
            cmp.key(cx, ik_slot),
            cmp.key(cx, Slot::KeyReturn),
        ) else {
            return Ok(false);
        };
        let expected = cmp.get(cx, if_slot);
        if !expected.is_callable()
            || !cx.own_is_as(ip, ik, expected, false)
            || !cx.reads_undefined(ip, k_ret)
        {
            return Ok(false);
        }
        if check_sym_iter {
            let (Some(iter_proto), Some(k_iter)) =
                (cmp.obj(cx, Slot::IterProto), cmp.key(cx, Slot::KeyIterator))
            else {
                return Ok(false);
            };
            let orig_iter = cmp.get(cx, Slot::IterProtoSymIter);
            if !orig_iter.is_callable()
                || cx.has_own_property(ip, k_iter)?
                || !cx.get_prototype_of(ip)?.is_same_bits(&iter_proto)
                || !cx.own_is_as(iter_proto, k_iter, orig_iter, false)
            {
                return Ok(false);
            }
        }
    }
    for &(k_slot, expected_slot, is_getter) in checks {
        let Some(k) = cmp.key(cx, k_slot) else {
            return Ok(false);
        };
        let expected = cmp.get(cx, expected_slot);
        if !expected.is_callable()
            || !cx.own_is_as(proto, k, expected, is_getter)
            || cx.has_own_property(o, k)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn is_plain_dataview<'s>(cx: &mut Cx<'s>, cmp: Cmp<'s>, o: Local<'s, JsObject>) -> JsResult<bool> {
    const CHECKS: [(Slot, Slot, bool); 3] = [
        (Slot::KeyByteLength, Slot::DvByteLengthGet, true),
        (Slot::KeyByteOffset, Slot::DvByteOffsetGet, true),
        (Slot::KeyBuffer, Slot::DvBufferGet, true),
    ];
    if !cx.is_data_view(o) {
        return Ok(false);
    }
    proto_slots_clean(cx, cmp, o, Slot::DvProto, None, &CHECKS)
}

fn is_plain_buffer<'s>(cx: &mut Cx<'s>, cmp: Cmp<'s>, o: Local<'s, JsObject>) -> JsResult<bool> {
    let (proto_slot, get_slot) = if cx.is_array_buffer(o) {
        (Slot::AbProto, Slot::AbByteLengthGet)
    } else if cx.is_shared_array_buffer(o) {
        (Slot::SabProto, Slot::SabByteLengthGet)
    } else {
        return Ok(false);
    };
    let checks = [(Slot::KeyByteLength, get_slot, true)];
    proto_slots_clean(cx, cmp, o, proto_slot, None, &checks)
}

fn read_view_byte_length<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    o: Local<'s, JsObject>,
    state: &mut State,
) -> JsResult<Local<'s>> {
    if cx.have_plain_view_members([o.into()]) {
        if let Some(elem) = cx.typed_array_element(o) {
            let len = cx.typed_array_length(o)?.unwrap_or(0);
            let bytes = len.saturating_mul(u64::from(element_byte_size(elem)));
            return Ok(Local::number(bytes as f64));
        }
    } else if is_plain_dataview(cx, cmp, o)? {
        // Detached or out-of-bounds DataView (`None`) must throw `TypeError` via the live getter.
        if let Some(len) = cx.data_view_byte_length(o)? {
            return Ok(Local::number(len as f64));
        }
    }
    state.mark_js();
    cmp.read(cx, o, Slot::KeyByteLength)
}

fn read_buffer_byte_length<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    o: Local<'s, JsObject>,
    state: &mut State,
) -> JsResult<Local<'s>> {
    if is_plain_buffer(cx, cmp, o)? {
        let len = cx.array_buffer_byte_length(o)?;
        return Ok(Local::number(len as f64));
    }
    state.mark_js();
    cmp.read(cx, o, Slot::KeyByteLength)
}

fn element_byte_size(row: u8) -> u8 {
    match row {
        0..=2 => 1,
        3 | 4 | 9 => 2,
        5 | 6 | 10 => 4,
        _ => 8,
    }
}

/// Extracts `(buffer, byte_offset, byte_length)` of a TypedArray or DataView directly from its
/// internal slots (0 length for detached/out-of-bounds views, matching Node's `Buffer` compare).
fn view_span<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s, JsObject>,
) -> JsResult<Option<(Local<'s, JsObject>, u64, u64)>> {
    if let Some(elem) = cx.typed_array_element(v) {
        let Some(len) = cx.typed_array_length(v)? else {
            let buf = cx.typed_array_buffer(v)?;
            return Ok(Some((buf, 0, 0)));
        };
        let bytes = len.saturating_mul(u64::from(element_byte_size(elem)));
        let offset = if bytes == 0 {
            0
        } else {
            cx.typed_array_byte_offset(v)?
        };
        let buf = cx.typed_array_buffer(v)?;
        return Ok(Some((buf, offset, bytes)));
    }
    if cx.is_data_view(v) {
        let Some(bytes) = cx.data_view_byte_length(v)? else {
            return Ok(None);
        };
        let Some(offset) = cx.data_view_byte_offset(v)? else {
            return Ok(None);
        };
        let buf = cx.data_view_buffer(v)?;
        return Ok(Some((buf, offset, bytes)));
    }
    Ok(None)
}

/// Compares two buffer byte ranges for exact equality in 4 KiB chunks.
fn equal_buffer_ranges<'s>(
    cx: &mut Cx<'s>,
    buf1: Local<'s, JsObject>,
    off1: u64,
    len1: u64,
    buf2: Local<'s, JsObject>,
    off2: u64,
    len2: u64,
) -> JsResult<bool> {
    if len1 != len2 {
        return Ok(false);
    }
    if len1 == 0 {
        return Ok(true);
    }
    let mut b1: Vec<u8> = Vec::<u8>::with_capacity(BYTE_CHUNK.min(len1 as usize));
    let mut b2: Vec<u8> = Vec::<u8>::with_capacity(BYTE_CHUNK.min(len1 as usize));
    let mut at = 0u64;
    while at < len1 {
        cx.poll_interrupt()?;
        let take = (len1 - at).min(BYTE_CHUNK as u64);
        b1.clear();
        b2.clear();
        cx.read_buffer_bytes(buf1, off1 + at, take, &mut b1)?;
        cx.read_buffer_bytes(buf2, off2 + at, take, &mut b2)?;
        if b1 != b2 {
            return Ok(false);
        }
        at += take;
    }
    Ok(true)
}

/// Subsequence match (`isPartialUint8Array`) over two buffer byte ranges.
fn partial_buffer_ranges<'s>(
    cx: &mut Cx<'s>,
    buf_a: Local<'s, JsObject>,
    off_a: u64,
    len_a: u64,
    buf_b: Local<'s, JsObject>,
    off_b: u64,
    len_b: u64,
) -> JsResult<bool> {
    if len_a < len_b {
        return Ok(false);
    }
    if len_b == 0 {
        return Ok(true);
    }
    let mut chunk_a: Vec<u8> = Vec::<u8>::new();
    let mut chunk_b: Vec<u8> = Vec::<u8>::new();
    let mut pos_a = 0u64;
    let mut a_start = 0u64;
    let mut pos_b = 0u64;
    let mut b_start = 0u64;

    while pos_b < len_b {
        if pos_b >= b_start + chunk_b.len() as u64 {
            cx.poll_interrupt()?;
            b_start = pos_b;
            chunk_b.clear();
            let take = (len_b - b_start).min(BYTE_CHUNK as u64);
            cx.read_buffer_bytes(buf_b, off_b + b_start, take, &mut chunk_b)?;
        }
        let Some(&want) = chunk_b.get((pos_b - b_start) as usize) else {
            return Ok(false);
        };
        let limit_a = len_a - len_b + pos_b;
        loop {
            if pos_a > limit_a {
                return Ok(false);
            }
            if pos_a >= a_start + chunk_a.len() as u64 {
                cx.poll_interrupt()?;
                a_start = pos_a;
                chunk_a.clear();
                let take = (len_a - a_start).min(BYTE_CHUNK as u64);
                cx.read_buffer_bytes(buf_a, off_a + a_start, take, &mut chunk_a)?;
            }
            let Some(&got) = chunk_a.get((pos_a - a_start) as usize) else {
                return Ok(false);
            };
            if got == want {
                pos_a += 1;
                break;
            }
            pos_a += 1;
        }
        pos_b += 1;
    }
    Ok(true)
}

fn are_similar_typed_arrays<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
    state: &mut State,
) -> JsResult<bool> {
    let bl_a = read_view_byte_length(cx, cmp, a, state)?;
    let bl_b = read_view_byte_length(cx, cmp, b, state)?;
    if !cx.is_strictly_equal(bl_a, bl_b) {
        return Ok(false);
    }
    let Some((buf1, off1, len1)) = view_span(cx, a)? else {
        return Err(throw_code(
            cx,
            ErrorKind::TypeError,
            "argument must be a buffer",
            "ERR_INVALID_ARG_TYPE",
        ));
    };
    let Some((buf2, off2, len2)) = view_span(cx, b)? else {
        return Err(throw_code(
            cx,
            ErrorKind::TypeError,
            "argument must be a buffer",
            "ERR_INVALID_ARG_TYPE",
        ));
    };
    equal_buffer_ranges(cx, buf1, off1, len1, buf2, off2, len2)
}

#[cold]
#[inline(never)]
fn is_partial_array_buffer_view<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
    state: &mut State,
) -> JsResult<bool> {
    let plain = cx.have_plain_view_members([a.into(), b.into()])
        || (is_plain_dataview(cx, cmp, a)? && is_plain_dataview(cx, cmp, b)?);
    if plain
        && let (Some((buf_a, off_a, len_a)), Some((buf_b, off_b, len_b))) =
            (view_span(cx, a)?, view_span(cx, b)?)
    {
        if len_a < len_b {
            return Ok(false);
        }
        if !cx.is_detached_buffer(buf_a) && !cx.is_detached_buffer(buf_b) {
            return partial_buffer_ranges(cx, buf_a, off_a, len_a, buf_b, off_b, len_b);
        }
    }
    state.mark_js();
    let bl_key = Slot::KeyByteLength.key_or(cx, cmp);
    let bo_key = Slot::KeyByteOffset.key_or(cx, cmp);
    let buf_key = Slot::KeyBuffer.key_or(cx, cmp);
    let a_bl = cx.get(a, bl_key)?;
    let b_bl = cx.get(b, bl_key)?;
    if cx.to_number(a_bl)? < cx.to_number(b_bl)? {
        return Ok(false);
    }
    let u8_ctor = cx.intrinsic(IntrinsicId::Uint8Array);
    let a_buf = cx.get(a, buf_key)?;
    let a_bo = cx.get(a, bo_key)?;
    let a_bl2 = cx.get(a, bl_key)?;
    let ua = cx.construct(u8_ctor, &[a_buf, a_bo, a_bl2], u8_ctor)?;
    let b_buf = cx.get(b, buf_key)?;
    let b_bo = cx.get(b, bo_key)?;
    let b_bl2 = cx.get(b, bl_key)?;
    let ub = cx.construct(u8_ctor, &[b_buf, b_bo, b_bl2], u8_ctor)?;
    let (Some((ba, oa, la)), Some((bb, ob, lb))) = (view_span(cx, ua)?, view_span(cx, ub)?) else {
        return Ok(false);
    };
    partial_buffer_ranges(cx, ba, oa, la, bb, ob, lb)
}

/// Loose comparison of Float16/32/64Array: compares numeric elements (`-0 == +0`, `NaN != NaN`).
#[cold]
#[inline(never)]
fn are_similar_float_arrays<'s>(
    cx: &mut Cx<'s>,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
) -> JsResult<bool> {
    let elem_a = cx.typed_array_element(a);
    let elem_b = cx.typed_array_element(b);
    let len_a = cx.typed_array_length(a)?.unwrap_or(0);
    let len_b = cx.typed_array_length(b)?.unwrap_or(0);
    let byte_a = len_a.saturating_mul(u64::from(elem_a.map_or(0, element_byte_size)));
    let byte_b = len_b.saturating_mul(u64::from(elem_b.map_or(0, element_byte_size)));
    if byte_a != byte_b {
        return Ok(false);
    }
    let n = len_a.min(len_b);
    let mut ba = [0.0f64; 64];
    let mut bb = [0.0f64; 64];
    let mut i = 0u64;
    while i < n {
        cx.poll_interrupt()?;
        let got_a = cx.typed_numbers(a, i, &mut ba);
        let got_b = cx.typed_numbers(b, i, &mut bb);
        let got = got_a.min(got_b);
        if got == 0 {
            let va = cx.get_index(a, i)?;
            let vb = cx.get_index(b, i)?;
            if !cx.is_strictly_equal(va, vb) {
                return Ok(false);
            }
            i += 1;
            continue;
        }
        for j in 0..got {
            let (Some(&x), Some(&y)) = (ba.get(j), bb.get(j)) else {
                break;
            };
            // Matches JS `a[offset] !== b[offset]`: `-0.0 == 0.0` is true, `NaN != NaN` is true.
            if x != y {
                return Ok(false);
            }
        }
        i += got as u64;
    }
    Ok(len_a == len_b)
}

#[cold]
#[inline(never)]
fn are_equal_array_buffers<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    buf1: Local<'s, JsObject>,
    buf2: Local<'s, JsObject>,
    state: &mut State,
) -> JsResult<bool> {
    let bl1 = read_buffer_byte_length(cx, cmp, buf1, state)?;
    let bl2 = read_buffer_byte_length(cx, cmp, buf2, state)?;
    if !cx.is_strictly_equal(bl1, bl2) {
        return Ok(false);
    }
    if cx.is_detached_buffer(buf1) || cx.is_detached_buffer(buf2) {
        return Err(cx.throw_type_error("Cannot perform Construct on a detached ArrayBuffer"));
    }
    let len1 = cx.array_buffer_byte_length(buf1)?;
    let len2 = cx.array_buffer_byte_length(buf2)?;
    equal_buffer_ranges(cx, buf1, 0, len1, buf2, 0, len2)
}

#[cold]
#[inline(never)]
fn is_partial_buffer_bytes<'s>(
    cx: &mut Cx<'s>,
    buf1: Local<'s, JsObject>,
    buf2: Local<'s, JsObject>,
) -> JsResult<bool> {
    if cx.is_detached_buffer(buf1) || cx.is_detached_buffer(buf2) {
        return Err(cx.throw_type_error("Cannot perform Construct on a detached ArrayBuffer"));
    }
    let len1 = cx.array_buffer_byte_length(buf1)?;
    let len2 = cx.array_buffer_byte_length(buf2)?;
    partial_buffer_ranges(cx, buf1, 0, len1, buf2, 0, len2)
}

// ---- own keys & keyCheck --------------------------------------------------------------------------

/// `getOwnNonIndexProperties(obj, filter)`: skips canonical array indices (`0..u32::MAX`) BEFORE
/// checking enumerability (preserving Proxy trap order).
fn get_own_non_index_properties<'s>(
    cx: &mut Cx<'s>,
    obj: Local<'s, JsObject>,
    filter: u8,
    state: &mut State,
) -> JsResult<Local<'s, JsArray>> {
    if cx.has_no_names(obj) {
        return Ok(cx.new_array());
    }
    state.mark_js();
    get_own_non_index_properties_slow(cx, obj, filter)
}

#[cold]
#[inline(never)]
fn get_own_non_index_properties_slow<'s>(
    cx: &mut Cx<'s>,
    obj: Local<'s, JsObject>,
    filter: u8,
) -> JsResult<Local<'s, JsArray>> {
    let keys = cx.own_property_keys(obj)?;
    let len = cx.array_length(keys).unwrap_or(0);
    let out = cx.new_array();
    let mut out_len = 0u64;
    for i in 0..len {
        cx.poll_interrupt()?;
        let k = cx.get_index(keys, i)?;
        if let Some(s) = k.as_string() {
            let flat = cx.flatten(s)?;
            if cx.json_units(flat).array_index().is_some() {
                continue;
            }
        } else if (filter & SKIP_SYMBOLS) != 0 {
            continue;
        }
        let pk = cx.to_property_key(k)?;
        if (filter & ONLY_ENUMERABLE) != 0 && !is_own_enumerable(cx, obj, pk)? {
            continue;
        }
        cx.create_data_property_index_or_throw(out, out_len, k)?;
        out_len += 1;
    }
    Ok(out)
}

/// Shared `Object.keys(o)` helper returning `(keys, ran_js)` via `Cx::own_enumerable` with slow
/// fallback for Proxies / exotic objects.
#[inline(never)]
pub(super) fn own_enumerable_keys<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
) -> JsResult<(Local<'s, JsArray>, bool)> {
    if let Some(keys) = cx.own_enumerable(o, OwnKind::Keys)? {
        return Ok((keys, false));
    }
    Ok((own_enumerable_keys_slow(cx, o)?, true))
}

#[cold]
#[inline(never)]
fn own_enumerable_keys_slow<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsArray>> {
    let all = cx.own_property_keys(o)?;
    let len = cx.array_length(all).unwrap_or(0);
    let out = cx.new_array();
    let mut out_len = 0u64;
    for i in 0..len {
        cx.poll_interrupt()?;
        let k = cx.get_index(all, i)?;
        if !k.is_string() {
            continue;
        }
        let pk = cx.to_property_key(k)?;
        if is_own_enumerable(cx, o, pk)? {
            cx.create_data_property_index_or_throw(out, out_len, k)?;
            out_len += 1;
        }
    }
    Ok(out)
}

/// `Object.keys(o)` via `Cx::own_enumerable` with fallback to `own_property_keys`.
fn object_keys<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    state: &mut State,
) -> JsResult<Local<'s, JsArray>> {
    let (keys, ran_js) = own_enumerable_keys(cx, o)?;
    if ran_js {
        state.mark_js();
    }
    Ok(keys)
}

/// Appends own enumerable symbols of `o` onto `out`.
#[inline(never)]
fn push_enumerable_symbols<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    out: Local<'s, JsArray>,
    state: &mut State,
) -> JsResult<()> {
    let syms = match cx.own_names(o, true)? {
        Some(s) => s,
        None => {
            state.mark_js();
            let all = cx.own_property_keys(o)?;
            let len = cx.array_length(all).unwrap_or(0);
            let mut out_len = cx.array_length(out).unwrap_or(0);
            for i in 0..len {
                cx.poll_interrupt()?;
                let k = cx.get_index(all, i)?;
                if !k.is_symbol() {
                    continue;
                }
                let pk = cx.to_property_key(k)?;
                if is_own_enumerable(cx, o, pk)? {
                    cx.create_data_property_index_or_throw(out, out_len, k)?;
                    out_len += 1;
                }
            }
            return Ok(());
        }
    };
    let len = cx.array_length(syms).unwrap_or(0);
    if len == 0 {
        return Ok(());
    }
    let mut out_len = cx.array_length(out).unwrap_or(0);
    for i in 0..len {
        cx.poll_interrupt()?;
        let k = cx.get_index(syms, i)?;
        let pk = cx.to_property_key(k)?;
        if is_own_enumerable(cx, o, pk)? {
            cx.create_data_property_index_or_throw(out, out_len, k)?;
            out_len += 1;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn key_check<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    val1: Local<'s, JsObject>,
    val2: Local<'s, JsObject>,
    mode: Mode,
    memos: &mut Memos<'s>,
    iter_type: IterType,
    keys2_opt: Option<Local<'s, JsArray>>,
    state: &mut State,
) -> JsResult<bool> {
    let is_array_like = keys2_opt.is_some();
    let keys2 = match keys2_opt {
        Some(k) => k,
        None => object_keys(cx, val2, state)?,
    };
    let mut keys1: Option<Local<'s, JsArray>> = None;

    if !is_array_like {
        if mode == Mode::Partial {
            push_enumerable_symbols(cx, val2, keys2, state)?;
        } else {
            let k1 = object_keys(cx, val1, state)?;
            if cx.array_length(keys2) != cx.array_length(k1) {
                return Ok(false);
            }
            if matches!(mode, Mode::Strict | Mode::StrictWithoutPrototypes) {
                push_enumerable_symbols(cx, val1, k1, state)?;
                push_enumerable_symbols(cx, val2, keys2, state)?;
                if cx.array_length(k1) != cx.array_length(keys2) {
                    return Ok(false);
                }
            }
            keys1 = Some(k1);
        }
    }

    if cx.array_length(keys2) == Some(0) {
        let empty = match iter_type {
            IterType::None => true,
            IterType::Array => {
                // Note Node's exact expression:
                // `(iterationType === kIsArray && val2.length === 0) || val2.size === 0`
                // When `val2.length !== 0`, JS evaluates `val2.size === 0` (observable on Proxy!).
                let len = cmp.read(cx, val2, Slot::KeyLength)?;
                if len.as_number() == Some(0.0) {
                    true
                } else {
                    let sz = cmp.read(cx, val2, Slot::KeySize)?;
                    sz.as_number() == Some(0.0)
                }
            }
            IterType::Set | IterType::Map => {
                let class = if iter_type == IterType::Set {
                    ObjectClass::Set
                } else {
                    ObjectClass::Map
                };
                let sz = read_single_collection_size(cx, cmp, val2, class, state)?;
                sz.as_number() == Some(0.0)
            }
        };
        if empty {
            return Ok(true);
        }
    }

    let guard = memos.enter(cx, val1.into(), val2.into())?;
    if let CycleGuard::Early(eq) = guard {
        return Ok(eq);
    }
    let res = obj_equiv(
        cx, cmp, val1, val2, mode, keys1, keys2, memos, iter_type, state,
    );
    memos.leave(cx, val1.into(), val2.into(), guard);
    res
}

#[inline(always)]
fn dense_or_index<'s>(cx: &mut Cx<'s>, arr: Local<'s, JsArray>, i: u64) -> JsResult<Local<'s>> {
    match cx.dense_slot(arr, i) {
        Some(Some(v)) => Ok(v),
        _ => cx.get_index(arr, i),
    }
}

#[inline(always)]
fn as_key_or_convert<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s, JsKey>> {
    match cx.as_key(v) {
        Some(k) => Ok(k),
        None => cx.to_property_key(v),
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn obj_equiv<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
    mode: Mode,
    keys1: Option<Local<'s, JsArray>>,
    keys2: Local<'s, JsArray>,
    memos: &mut Memos<'s>,
    iter_type: IterType,
    state: &mut State,
) -> JsResult<bool> {
    let n2 = cx.array_length(keys2).unwrap_or(0);
    if n2 > 0 {
        let mut i = 0u64;
        if let Some(k1_arr) = keys1 {
            while i < n2 {
                cx.poll_interrupt()?;
                let k2 = dense_or_index(cx, keys2, i)?;
                let k1 = dense_or_index(cx, k1_arr, i)?;
                if !k1.is_same_bits(&k2) && !cx.is_strictly_equal(k1, k2) {
                    break;
                }
                let pk = as_key_or_convert(cx, k2)?;
                let va = cx.get(a, pk)?;
                let vb = cx.get(b, pk)?;
                if !va.is_same_bits(&vb) && !inner_deep_equal(cx, cmp, va, vb, mode, memos, state)?
                {
                    return Ok(false);
                }
                i += 1;
            }
        }
        while i < n2 {
            cx.poll_interrupt()?;
            let k2 = dense_or_index(cx, keys2, i)?;
            let pk = as_key_or_convert(cx, k2)?;
            let Some(desc) = cx.get_own_property(a, pk)? else {
                return Ok(false);
            };
            if desc.enumerable != Some(true) {
                return Ok(false);
            }
            let va = match desc.value {
                Some(v) => v,
                None => cx.get(a, pk)?,
            };
            let vb = cx.get(b, pk)?;
            if !va.is_same_bits(&vb) && !inner_deep_equal(cx, cmp, va, vb, mode, memos, state)? {
                return Ok(false);
            }
            i += 1;
        }
    }

    match iter_type {
        IterType::None => Ok(true),
        IterType::Array => {
            if mode == Mode::Partial {
                partial_array_equiv(cx, cmp, a, b, mode, memos, state)
            } else {
                array_equiv(cx, cmp, a, b, mode, memos, state)
            }
        }
        IterType::Set => {
            let cf = CollFast {
                a: can_fast_collection(cx, cmp, a, ObjectClass::Set)?,
                b: can_fast_collection(cx, cmp, b, ObjectClass::Set)?,
                epoch: state.js_epoch,
            };
            set_equiv_with_cf(cx, cmp, a, b, mode, memos, cf, state)
        }
        IterType::Map => {
            let cf = CollFast {
                a: can_fast_collection(cx, cmp, a, ObjectClass::Map)?,
                b: can_fast_collection(cx, cmp, b, ObjectClass::Map)?,
                epoch: state.js_epoch,
            };
            map_equiv_with_cf(cx, cmp, a, b, mode, memos, cf, state)
        }
    }
}

// ---- Array equivalence ----------------------------------------------------------------------------

#[inline(never)]
fn array_equiv<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
    mode: Mode,
    memos: &mut Memos<'s>,
    state: &mut State,
) -> JsResult<bool> {
    let mut i = 0u64;
    loop {
        cx.poll_interrupt()?;
        // Read `a.length` on each iteration (fast when `a` is an Array, live if mutated/Proxy).
        match cx.array_length(a) {
            Some(len) => {
                if i >= len {
                    return Ok(true);
                }
            }
            None => {
                let raw = cmp.read(cx, a, Slot::KeyLength)?;
                if !js_less_than(cx, Local::number(i as f64), raw)? {
                    return Ok(true);
                }
            }
        }

        if let (Some(sb), Some(sa)) = (cx.dense_slot(b, i), cx.dense_slot(a, i)) {
            match sb {
                None => return sparse_array_equiv(cx, cmp, a, b, mode, memos, i, state),
                Some(vb) if vb.is_undefined() => match sa {
                    None => return Ok(false),
                    Some(va) => {
                        if !va.is_undefined() && (mode != Mode::Loose || !va.is_null()) {
                            return Ok(false);
                        }
                    }
                },
                Some(vb) => match sa {
                    None => {
                        if mode != Mode::Loose || !vb.is_null() {
                            return Ok(false);
                        }
                    }
                    Some(va) if va.is_undefined() => {
                        if mode != Mode::Loose || !vb.is_null() {
                            return Ok(false);
                        }
                    }
                    Some(va) => {
                        if !va.is_same_bits(&vb)
                            && !inner_deep_equal(cx, cmp, va, vb, mode, memos, state)?
                            && (mode != Mode::Loose || !vb.is_null())
                        {
                            return Ok(false);
                        }
                    }
                },
            }
            i += 1;
            continue;
        }

        // Slow path: exact Node read order for Proxy / getter / prototype index keys.
        state.mark_js();
        let vb = cx.get_index(b, i)?;
        if vb.is_undefined() {
            if !has_own_index(cx, b, i)? {
                return sparse_array_equiv(cx, cmp, a, b, mode, memos, i, state);
            }
            let va = cx.get_index(a, i)?;
            let not_undef = !va.is_undefined() || !has_own_index(cx, a, i)?;
            if not_undef {
                if mode != Mode::Loose {
                    return Ok(false);
                }
                let va2 = cx.get_index(a, i)?;
                if !va2.is_null() {
                    return Ok(false);
                }
            }
        } else {
            let va = cx.get_index(a, i)?;
            let unequal = if va.is_undefined() {
                true
            } else {
                let va2 = cx.get_index(a, i)?;
                let vb2 = cx.get_index(b, i)?;
                !inner_deep_equal(cx, cmp, va2, vb2, mode, memos, state)?
            };
            if unequal {
                if mode != Mode::Loose {
                    return Ok(false);
                }
                let vb3 = cx.get_index(b, i)?;
                if !vb3.is_null() {
                    return Ok(false);
                }
            }
        }
        i += 1;
    }
}

fn has_own_index<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, i: u64) -> JsResult<bool> {
    let k = cx.new_string(&i.to_string())?;
    let pk = cx.to_property_key(k)?;
    cx.has_own_property(o, pk)
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn sparse_array_equiv<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
    mode: Mode,
    memos: &mut Memos<'s>,
    mut i: u64,
    state: &mut State,
) -> JsResult<bool> {
    let keys_a = object_keys(cx, a, state)?;
    let keys_b = object_keys(cx, b, state)?;
    let len_a = cx.array_length(keys_a).unwrap_or(0);
    let len_b = cx.array_length(keys_b).unwrap_or(0);
    if len_a != len_b {
        return Ok(false);
    }
    while i < len_b {
        cx.poll_interrupt()?;
        let key = cx.get_index(keys_b, i)?;
        let pk = cx.to_property_key(key)?;
        let va = cx.get(a, pk)?;
        if va.is_undefined() && !cx.has_own_property(a, pk)? {
            return Ok(false);
        }
        let va2 = cx.get(a, pk)?;
        let vb = cx.get(b, pk)?;
        if !inner_deep_equal(cx, cmp, va2, vb, mode, memos, state)? {
            return Ok(false);
        }
        i += 1;
    }
    Ok(true)
}

#[inline(never)]
fn partial_array_equiv<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
    mode: Mode,
    memos: &mut Memos<'s>,
    state: &mut State,
) -> JsResult<bool> {
    let mut a_pos = 0u64;
    let mut i = 0u64;
    loop {
        cx.poll_interrupt()?;
        match cx.array_length(b) {
            Some(len_b) => {
                if i >= len_b {
                    return Ok(true);
                }
            }
            None => {
                let raw = cmp.read(cx, b, Slot::KeyLength)?;
                if !js_less_than(cx, Local::number(i as f64), raw)? {
                    return Ok(true);
                }
            }
        }

        let (vb_snap, b_was_dense) = match cx.dense_slot(b, i) {
            Some(None) => {
                return partial_sparse_array_equiv(cx, cmp, a, b, mode, memos, a_pos, i, state);
            }
            Some(Some(v)) => (v, true),
            None => {
                state.mark_js();
                let v = cx.get_index(b, i)?;
                if v.is_undefined() && !has_own_index(cx, b, i)? {
                    return partial_sparse_array_equiv(cx, cmp, a, b, mode, memos, a_pos, i, state);
                }
                (v, false)
            }
        };
        let b_snap_epoch = state.js_epoch;

        loop {
            cx.poll_interrupt()?;
            let va = match cx.dense_slot(a, a_pos) {
                Some(None) => {
                    return partial_sparse_array_equiv(cx, cmp, a, b, mode, memos, a_pos, i, state);
                }
                Some(Some(v)) => v,
                None => {
                    state.mark_js();
                    let probe = cx.get_index(a, a_pos)?;
                    if probe.is_undefined() && !has_own_index(cx, a, a_pos)? {
                        return partial_sparse_array_equiv(
                            cx, cmp, a, b, mode, memos, a_pos, i, state,
                        );
                    }
                    // Node evaluates `innerDeepEqual(a[aPos], b[i])` after the hole check, reading
                    // `a[aPos]` again before reading `b[i]`.
                    cx.get_index(a, a_pos)?
                }
            };
            // Re-read `b[i]` after reading `a[a_pos]` whenever JS may have run since the snapshot
            // (matching JS left-to-right evaluation of `innerDeepEqual(a[aPos], b[i])`).
            let vb = if b_was_dense && state.js_epoch == b_snap_epoch {
                vb_snap
            } else {
                state.mark_js();
                cx.get_index(b, i)?
            };
            if inner_deep_equal(cx, cmp, va, vb, mode, memos, state)? {
                break;
            }
            a_pos += 1;
            let exceeded = match (cx.array_length(a), cx.array_length(b)) {
                (Some(la), Some(lb)) => a_pos as i128 > la as i128 - lb as i128 + i as i128,
                _ => {
                    let la = match cx.array_length(a) {
                        Some(l) => l as f64,
                        None => {
                            let raw = cmp.read(cx, a, Slot::KeyLength)?;
                            cx.to_number(raw)?
                        }
                    };
                    let lb = match cx.array_length(b) {
                        Some(l) => l as f64,
                        None => {
                            let raw = cmp.read(cx, b, Slot::KeyLength)?;
                            cx.to_number(raw)?
                        }
                    };
                    (a_pos as f64) > la - lb + (i as f64)
                }
            };
            if exceeded {
                return Ok(false);
            }
        }
        a_pos += 1;
        i += 1;
    }
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn partial_sparse_array_equiv<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
    mode: Mode,
    memos: &mut Memos<'s>,
    mut a_pos: u64,
    start_b: u64,
    state: &mut State,
) -> JsResult<bool> {
    let keys_a = object_keys(cx, a, state)?;
    let keys_b = object_keys(cx, b, state)?;
    let total_a = cx.array_length(keys_a).unwrap_or(0);
    let total_b = cx.array_length(keys_b).unwrap_or(0);
    if total_a.saturating_sub(a_pos) < total_b.saturating_sub(start_b) {
        return Ok(false);
    }
    let len_b = total_b.saturating_sub(start_b);
    for i in 0..len_b {
        cx.poll_interrupt()?;
        let kb = cx.get_index(keys_b, start_b + i)?;
        let pkb = cx.to_property_key(kb)?;
        loop {
            cx.poll_interrupt()?;
            let ka = cx.get_index(keys_a, a_pos)?;
            let pka = cx.to_property_key(ka)?;
            let va = cx.get(a, pka)?;
            let vb = cx.get(b, pkb)?;
            if inner_deep_equal(cx, cmp, va, vb, mode, memos, state)? {
                break;
            }
            a_pos += 1;
            if a_pos as i128 > total_a as i128 - len_b as i128 + i as i128 {
                return Ok(false);
            }
        }
        a_pos += 1;
    }
    Ok(true)
}

// ---- Set & Map fast-path guards and unified iterator ----------------------------------------------

/// Tracks fast-path eligibility and the `js_epoch` snapshot captured when `fast_a`/`fast_b` were
/// verified. While `state.js_epoch == epoch`, no JS has run since verification, so `coll_has`,
/// `coll_get`, and `coll_size` skip redundant prototype checks on every element.
#[derive(Clone, Copy)]
struct CollFast {
    a: bool,
    b: bool,
    epoch: u64,
}

/// Verifies that `%Map.prototype%` + `%MapIteratorPrototype%` (or `%Set.prototype%` +
/// `%SetIteratorPrototype%` + `%IteratorPrototype%`) are untouched. Structural invariants (accessor
/// `size`, prototype chain, absent `return`, absent own `[Symbol.iterator]` on `%SetIteratorPrototype%`)
/// are cached per `cx.prototype_changes()`, while all data properties (including `[Symbol.toStringTag]`,
/// whose value can be replaced via `Object.defineProperty` without bumping `proto_epoch`) are checked
/// live via `cx.own_is_as`.
#[inline]
fn collection_proto_clean<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    class: ObjectClass,
    check_ctor: bool,
    check_tag: bool,
) -> bool {
    let Some(epoch) = cx.prototype_changes() else {
        return false;
    };
    let epoch_i32 = epoch as i32;
    if class == ObjectClass::Map {
        let (
            Some(proto),
            Some(iter_proto),
            Some(k_has),
            Some(k_get),
            Some(k_entries),
            Some(k_iter),
            Some(k_next),
        ) = (
            cmp.obj(cx, Slot::MapProto),
            cmp.obj(cx, Slot::MapIterProto),
            cmp.key(cx, Slot::KeyHas),
            cmp.key(cx, Slot::KeyGet),
            cmp.key(cx, Slot::KeyEntries),
            cmp.key(cx, Slot::KeyIterator),
            cmp.key(cx, Slot::KeyNext),
        )
        else {
            return false;
        };
        let map_has = cmp.get(cx, Slot::MapHas);
        let map_get = cmp.get(cx, Slot::MapGet);
        let map_entries = cmp.get(cx, Slot::MapEntries);
        let map_iter_next = cmp.get(cx, Slot::MapIterNext);
        if !cx.own_is_as(proto, k_has, map_has, false)
            || !cx.own_is_as(proto, k_get, map_get, false)
            || !cx.own_is_as(proto, k_entries, map_entries, false)
            || !cx.own_is_as(proto, k_iter, map_entries, false)
            || !cx.own_is_as(iter_proto, k_next, map_iter_next, false)
        {
            return false;
        }
        if check_tag {
            let map_tag = cmp.get(cx, Slot::MapTag);
            let Some(k_tag) = cmp.key(cx, Slot::KeyToStringTag) else {
                return false;
            };
            if !map_tag.is_string() || !cx.own_is_as(proto, k_tag, map_tag, false) {
                return false;
            }
        }
        if check_ctor {
            let Some(k_ctor) = cmp.key(cx, Slot::KeyConstructor) else {
                return false;
            };
            if !cx.own_is_as(proto, k_ctor, cmp.get(cx, Slot::MapCtor), false) {
                return false;
            }
        }
        if cmp.get(cx, Slot::MapProtoEpoch).as_int32() == Some(epoch_i32) {
            return true;
        }
        refresh_map_proto_epoch(cx, cmp, proto, iter_proto, epoch_i32)
    } else {
        let (
            Some(proto),
            Some(set_iter_proto),
            Some(base_iter_proto),
            Some(k_has),
            Some(k_values),
            Some(k_iter),
            Some(k_next),
        ) = (
            cmp.obj(cx, Slot::SetProto),
            cmp.obj(cx, Slot::SetIterProto),
            cmp.obj(cx, Slot::IterProto),
            cmp.key(cx, Slot::KeyHas),
            cmp.key(cx, Slot::KeyValues),
            cmp.key(cx, Slot::KeyIterator),
            cmp.key(cx, Slot::KeyNext),
        )
        else {
            return false;
        };
        let set_has = cmp.get(cx, Slot::SetHas);
        let set_values = cmp.get(cx, Slot::SetValues);
        let set_iter_next = cmp.get(cx, Slot::SetIterNext);
        let orig_iter = cmp.get(cx, Slot::IterProtoSymIter);
        if !cx.own_is_as(proto, k_has, set_has, false)
            || !cx.own_is_as(proto, k_values, set_values, false)
            || !cx.own_is_as(proto, k_iter, set_values, false)
            || !cx.own_is_as(set_iter_proto, k_next, set_iter_next, false)
            || !cx.own_is_as(base_iter_proto, k_iter, orig_iter, false)
        {
            return false;
        }
        if check_tag {
            let set_tag = cmp.get(cx, Slot::SetTag);
            let Some(k_tag) = cmp.key(cx, Slot::KeyToStringTag) else {
                return false;
            };
            if !set_tag.is_string() || !cx.own_is_as(proto, k_tag, set_tag, false) {
                return false;
            }
        }
        if check_ctor {
            let Some(k_ctor) = cmp.key(cx, Slot::KeyConstructor) else {
                return false;
            };
            if !cx.own_is_as(proto, k_ctor, cmp.get(cx, Slot::SetCtor), false) {
                return false;
            }
        }
        if cmp.get(cx, Slot::SetProtoEpoch).as_int32() == Some(epoch_i32) {
            return true;
        }
        refresh_set_proto_epoch(cx, cmp, proto, set_iter_proto, base_iter_proto, epoch_i32)
    }
}

#[cold]
#[inline(never)]
fn refresh_map_proto_epoch<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    proto: Local<'s, JsObject>,
    iter_proto: Local<'s, JsObject>,
    epoch_i32: i32,
) -> bool {
    let size_get = cmp.get(cx, Slot::MapSizeGet);
    if !size_get.is_callable()
        || !cmp.get(cx, Slot::MapHas).is_callable()
        || !cmp.get(cx, Slot::MapGet).is_callable()
        || !cmp.get(cx, Slot::MapEntries).is_callable()
        || !cmp.get(cx, Slot::MapIterNext).is_callable()
    {
        return false;
    }
    let (Some(obj_proto), Some(k_size), Some(k_ret)) = (
        cmp.obj(cx, Slot::ObjProto),
        cmp.key(cx, Slot::KeySize),
        cmp.key(cx, Slot::KeyReturn),
    ) else {
        return false;
    };
    let ok = cx.own_is_as(proto, k_size, size_get, true)
        && cx.reads_undefined(iter_proto, k_ret)
        && cx
            .get_prototype_of(proto)
            .is_ok_and(|p| p.is_same_bits(&obj_proto))
        && cx.get_prototype_of(obj_proto).is_ok_and(|p| p.is_null());
    if ok {
        cmp.set(cx, Slot::MapProtoEpoch, Local::int32(epoch_i32));
    }
    ok
}

#[cold]
#[inline(never)]
fn refresh_set_proto_epoch<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    proto: Local<'s, JsObject>,
    set_iter_proto: Local<'s, JsObject>,
    base_iter_proto: Local<'s, JsObject>,
    epoch_i32: i32,
) -> bool {
    let size_get = cmp.get(cx, Slot::SetSizeGet);
    if !size_get.is_callable()
        || !cmp.get(cx, Slot::SetHas).is_callable()
        || !cmp.get(cx, Slot::SetValues).is_callable()
        || !cmp.get(cx, Slot::SetIterNext).is_callable()
        || !cmp.get(cx, Slot::IterProtoSymIter).is_callable()
    {
        return false;
    }
    let (Some(obj_proto), Some(k_size), Some(k_ret), Some(k_iter)) = (
        cmp.obj(cx, Slot::ObjProto),
        cmp.key(cx, Slot::KeySize),
        cmp.key(cx, Slot::KeyReturn),
        cmp.key(cx, Slot::KeyIterator),
    ) else {
        return false;
    };
    let ok = cx.own_is_as(proto, k_size, size_get, true)
        && cx.reads_undefined(set_iter_proto, k_ret)
        && !cx.has_own_property(set_iter_proto, k_iter).unwrap_or(true)
        && cx
            .get_prototype_of(set_iter_proto)
            .is_ok_and(|p| p.is_same_bits(&base_iter_proto))
        && cx
            .get_prototype_of(proto)
            .is_ok_and(|p| p.is_same_bits(&obj_proto))
        && cx.get_prototype_of(obj_proto).is_ok_and(|p| p.is_null());
    if ok {
        cmp.set(cx, Slot::SetProtoEpoch, Local::int32(epoch_i32));
    }
    ok
}

fn can_fast_collection<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    o: Local<'s, JsObject>,
    class: ObjectClass,
) -> JsResult<bool> {
    if cx.object_class(o) != Some(class) || !cx.is_quiet_object(o) {
        return Ok(false);
    }
    let proto_slot = if class == ObjectClass::Set {
        Slot::SetProto
    } else {
        Slot::MapProto
    };
    let Some(proto) = cmp.obj(cx, proto_slot) else {
        return Ok(false);
    };
    if !cx.get_prototype_of(o)?.is_same_bits(&proto) {
        return Ok(false);
    }
    if !collection_proto_clean(cx, cmp, class, false, false) {
        return Ok(false);
    }
    if class == ObjectClass::Set {
        for k_slot in [
            Slot::KeySize,
            Slot::KeyHas,
            Slot::KeyValues,
            Slot::KeyIterator,
        ] {
            let Some(k) = cmp.key(cx, k_slot) else {
                return Ok(false);
            };
            if cx.has_own_property(o, k)? {
                return Ok(false);
            }
        }
    } else {
        for k_slot in [
            Slot::KeySize,
            Slot::KeyHas,
            Slot::KeyGet,
            Slot::KeyEntries,
            Slot::KeyIterator,
        ] {
            let Some(k) = cmp.key(cx, k_slot) else {
                return Ok(false);
            };
            if cx.has_own_property(o, k)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

#[inline(always)]
fn still_fast<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    o: Local<'s, JsObject>,
    class: ObjectClass,
    fast: bool,
    epoch: u64,
    state: &State,
) -> JsResult<bool> {
    if !fast {
        return Ok(false);
    }
    if state.js_epoch == epoch {
        return Ok(true);
    }
    can_fast_collection(cx, cmp, o, class)
}

fn read_single_collection_size<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    o: Local<'s, JsObject>,
    class: ObjectClass,
    state: &mut State,
) -> JsResult<Local<'s>> {
    if can_fast_collection(cx, cmp, o, class)? {
        let n = cx.collection_size(o, class)?;
        return Ok(Local::number(n as f64));
    }
    state.mark_js();
    cmp.read(cx, o, Slot::KeySize)
}

fn read_collection_sizes<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
    class: ObjectClass,
    state: &mut State,
) -> JsResult<(Local<'s>, Local<'s>)> {
    let s1 = read_single_collection_size(cx, cmp, a, class, state)?;
    let s2 = read_single_collection_size(cx, cmp, b, class, state)?;
    Ok((s1, s2))
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn coll_has<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    o: Local<'s, JsObject>,
    class: ObjectClass,
    key: Local<'s>,
    fast: bool,
    epoch: u64,
    state: &mut State,
) -> JsResult<bool> {
    if still_fast(cx, cmp, o, class, fast, epoch, state)? {
        return cx.collection_has(o, class, key);
    }
    state.mark_js();
    let f = cmp.read(cx, o, Slot::KeyHas)?;
    let r = cx.call(f, o, &[key])?;
    Ok(cx.to_boolean(r))
}

#[inline]
fn coll_get<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    o: Local<'s, JsObject>,
    key: Local<'s>,
    fast: bool,
    epoch: u64,
    state: &mut State,
) -> JsResult<Local<'s>> {
    if still_fast(cx, cmp, o, ObjectClass::Map, fast, epoch, state)? {
        return Ok(cx
            .collection_get(o, ObjectClass::Map, key)?
            .unwrap_or(Local::undefined()));
    }
    state.mark_js();
    let f = cmp.read(cx, o, Slot::KeyGet)?;
    cx.call(f, o, &[key])
}

#[inline]
fn coll_size<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    o: Local<'s, JsObject>,
    class: ObjectClass,
    fast: bool,
    epoch: u64,
    state: &mut State,
) -> JsResult<Local<'s>> {
    if still_fast(cx, cmp, o, class, fast, epoch, state)? {
        return Ok(Local::number(cx.collection_size(o, class)? as f64));
    }
    state.mark_js();
    cmp.read(cx, o, Slot::KeySize)
}

/// Unified stack-only iterator over a Set or Map: native `CollectionCursor` when untouched, a
/// materialized `%SetIterator%` object (`Mat`) after `compare_small_sets`, or a JS
/// `(IteratorRecord, iterator_object)` when methods/prototypes were overridden.
enum CollIter<'s> {
    Fast {
        cur: ep9_vm::CollectionCursor<'s>,
        obj: Local<'s, JsObject>,
        class: ObjectClass,
        epoch: u64,
        steps: usize,
    },
    Mat(Local<'s, JsObject>),
    Js(ep9_vm::IteratorRecord<'s>, Local<'s>),
}

impl<'s> CollIter<'s> {
    /// Opens `o.values()` for a Set (matching Node's `setEquiv`: `const iter = b.values()`).
    #[inline(never)]
    fn open_set_values(
        cx: &mut Cx<'s>,
        cmp: Cmp<'s>,
        o: Local<'s, JsObject>,
        fast: bool,
        epoch: u64,
        state: &mut State,
    ) -> JsResult<CollIter<'s>> {
        if still_fast(cx, cmp, o, ObjectClass::Set, fast, epoch, state)? {
            return Ok(CollIter::Fast {
                cur: cx.collection_cursor(o, ObjectClass::Set)?,
                obj: o,
                class: ObjectClass::Set,
                epoch: state.js_epoch,
                steps: 0,
            });
        }
        state.mark_js();
        let vals_fn = cmp.read(cx, o, Slot::KeyValues)?;
        let it = cx.call(vals_fn, o, &[])?;
        Ok(CollIter::Js(cx.get_iterator(it)?, it))
    }

    /// Opens `o[Symbol.iterator]()` for a Set or Map.
    #[inline(never)]
    fn open(
        cx: &mut Cx<'s>,
        cmp: Cmp<'s>,
        o: Local<'s, JsObject>,
        class: ObjectClass,
        fast: bool,
        epoch: u64,
        state: &mut State,
    ) -> JsResult<CollIter<'s>> {
        if still_fast(cx, cmp, o, class, fast, epoch, state)? {
            return Ok(CollIter::Fast {
                cur: cx.collection_cursor(o, class)?,
                obj: o,
                class,
                epoch: state.js_epoch,
                steps: 0,
            });
        }
        state.mark_js();
        Ok(CollIter::Js(cx.get_iterator(o)?, o.into()))
    }

    #[inline]
    fn next_val(&mut self, cx: &mut Cx<'s>) -> JsResult<Option<Local<'s>>> {
        match self {
            CollIter::Fast { cur, steps, .. } => {
                let item = cx.collection_next(cur).map(|(v, _)| v);
                if item.is_some() {
                    *steps += 1;
                }
                Ok(item)
            }
            CollIter::Js(rec, _) => cx.iterator_step_value(rec),
            CollIter::Mat(_) => Ok(None),
        }
    }

    #[inline]
    fn next_entry(&mut self, cx: &mut Cx<'s>) -> JsResult<Option<(Local<'s>, Local<'s>)>> {
        match self {
            CollIter::Fast { cur, steps, .. } => {
                let item = cx.collection_next(cur);
                if item.is_some() {
                    *steps += 1;
                }
                Ok(item)
            }
            CollIter::Js(rec, _) => match cx.iterator_step_value(rec)? {
                None => Ok(None),
                Some(pair) => match destructure_pair(cx, pair) {
                    Ok(kv) => Ok(Some(kv)),
                    Err(t) => cx.iterator_close(rec, Err(t)),
                },
            },
            CollIter::Mat(_) => Ok(None),
        }
    }

    #[inline]
    fn finish<T>(
        &self,
        cx: &mut Cx<'s>,
        cmp: Cmp<'s>,
        state: &State,
        res: JsResult<T>,
    ) -> JsResult<T> {
        match *self {
            CollIter::Fast {
                obj,
                class,
                epoch,
                steps,
                ..
            } => {
                if state.js_epoch == epoch {
                    res
                } else {
                    finish_fast_late(cx, cmp, obj, class, steps, res)
                }
            }
            CollIter::Mat(it) => close_iterator_obj(cx, cmp, it, res),
            CollIter::Js(ref rec, _) => cx.iterator_close(rec, res),
        }
    }
}

/// Runs §7.4.6 `IteratorClose` on an iterator object `it`, preserving throw priority and R4
/// (no pending exception during JS calls, propagating worker termination).
#[cold]
#[inline(never)]
fn close_iterator_obj<'s, T>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    it: Local<'s, JsObject>,
    res: JsResult<T>,
) -> JsResult<T> {
    let k_ret = Slot::KeyReturn.key_or(cx, cmp);
    match res {
        Err(orig) => {
            let saved = cx.catch_exception(orig)?;
            let inner: JsResult<()> = (|| {
                let ret = cx.get(it, k_ret)?;
                if !ret.is_undefined_or_null() && ret.is_callable() {
                    let _ = cx.call(ret, it, &[])?;
                }
                Ok(())
            })();
            if let Err(inner_err) = inner {
                let _ = cx.catch_exception(inner_err)?;
            }
            Err(cx.throw(saved))
        }
        Ok(val) => {
            let ret = cx.get(it, k_ret)?;
            if ret.is_undefined_or_null() {
                return Ok(val);
            }
            if !ret.is_callable() {
                return Err(cx.throw_type_error("Iterator return is not callable"));
            }
            let r = cx.call(ret, it, &[])?;
            if !r.is_object() {
                return Err(cx.throw_type_error("Iterator result is not an object"));
            }
            Ok(val)
        }
    }
}

/// Slow path for `CollIter::Fast::finish` when JS ran during the loop: rechecks whether `.return`
/// became observable on the iterator prototype chain and, if so, materializes the iterator at
/// `steps` and runs `IteratorClose`.
#[cold]
#[inline(never)]
fn finish_fast_late<'s, T>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    obj: Local<'s, JsObject>,
    class: ObjectClass,
    steps: usize,
    res: JsResult<T>,
) -> JsResult<T> {
    let (ip_slot, next_slot) = if class == ObjectClass::Set {
        (Slot::SetIterProto, Slot::SetIterNext)
    } else {
        (Slot::MapIterProto, Slot::MapIterNext)
    };
    if let (Some(ip), Some(k_ret)) = (cmp.obj(cx, ip_slot), cmp.key(cx, Slot::KeyReturn))
        && cx.reads_undefined(ip, k_ret)
    {
        return res;
    }
    match res {
        Err(orig) => {
            let saved = cx.catch_exception(orig)?;
            let made: JsResult<Local<'s, JsObject>> = (|| {
                let it = cx.new_collection_iterator(obj, class, class == ObjectClass::Map, true)?;
                let next_fn = cmp.get(cx, next_slot);
                for _ in 0..steps {
                    cx.poll_interrupt()?;
                    cx.call(next_fn, it, &[])?;
                }
                Ok(it)
            })();
            match made {
                Ok(it) => {
                    let re = Err(cx.throw(saved));
                    close_iterator_obj(cx, cmp, it, re)
                }
                Err(e) => {
                    let _ = cx.catch_exception(e)?;
                    Err(cx.throw(saved))
                }
            }
        }
        Ok(val) => {
            let it = cx.new_collection_iterator(obj, class, class == ObjectClass::Map, true)?;
            let next_fn = cmp.get(cx, next_slot);
            for _ in 0..steps {
                cx.poll_interrupt()?;
                cx.call(next_fn, it, &[])?;
            }
            close_iterator_obj(cx, cmp, it, Ok(val))
        }
    }
}

#[inline(never)]
fn destructure_pair<'s>(cx: &mut Cx<'s>, pair: Local<'s>) -> JsResult<(Local<'s>, Local<'s>)> {
    let k = cx.get_v(pair, "0")?;
    let v = cx.get_v(pair, "1")?;
    Ok((k, v))
}

// ---- loose primitive helper for Set & Map ---------------------------------------------------------

enum LoosePrim<'s> {
    Bool(bool),
    Alt(Local<'s>),
}

#[cold]
#[inline(never)]
fn find_loose_matching_primitives<'s>(cx: &mut Cx<'s>, prim: Local<'s>) -> JsResult<LoosePrim<'s>> {
    if prim.is_undefined() {
        return Ok(LoosePrim::Alt(Local::null()));
    }
    if prim.is_null() {
        return Ok(LoosePrim::Alt(Local::undefined()));
    }
    if prim.is_symbol() {
        return Ok(LoosePrim::Bool(false));
    }
    if prim.is_string() {
        let n = cx.to_number(prim)?;
        return Ok(LoosePrim::Bool(!n.is_nan()));
    }
    if let Some(n) = prim.as_number() {
        return Ok(LoosePrim::Bool(!n.is_nan()));
    }
    Ok(LoosePrim::Bool(true))
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn set_might_have_loose_prim<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
    prim: Local<'s>,
    cf: CollFast,
    state: &mut State,
) -> JsResult<bool> {
    match find_loose_matching_primitives(cx, prim)? {
        LoosePrim::Bool(v) => Ok(v),
        LoosePrim::Alt(alt) => {
            Ok(
                !coll_has(cx, cmp, b, ObjectClass::Set, alt, cf.b, cf.epoch, state)?
                    && coll_has(cx, cmp, a, ObjectClass::Set, alt, cf.a, cf.epoch, state)?,
            )
        }
    }
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn map_might_have_loose_prim<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
    prim: Local<'s>,
    item2: Local<'s>,
    memos: &mut Memos<'s>,
    cf: CollFast,
    state: &mut State,
) -> JsResult<bool> {
    match find_loose_matching_primitives(cx, prim)? {
        LoosePrim::Bool(v) => Ok(v),
        LoosePrim::Alt(alt) => {
            let item1 = coll_get(cx, cmp, a, alt, cf.a, cf.epoch, state)?;
            if (item1.is_undefined()
                && !coll_has(cx, cmp, a, ObjectClass::Map, alt, cf.a, cf.epoch, state)?)
                || !inner_deep_equal(cx, cmp, item1, item2, Mode::Loose, memos, state)?
            {
                return Ok(false);
            }
            Ok(
                !coll_has(cx, cmp, b, ObjectClass::Map, alt, cf.b, cf.epoch, state)?
                    && inner_deep_equal(cx, cmp, item1, item2, Mode::Loose, memos, state)?,
            )
        }
    }
}

// ---- Set equivalence ------------------------------------------------------------------------------

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn set_equiv_with_cf<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
    mode: Mode,
    memos: &mut Memos<'s>,
    cf: CollFast,
    state: &mut State,
) -> JsResult<bool> {
    let mut array: Option<Local<'s, JsArray>> = None;
    let mut array_len = 0u64;
    let mut b_steps: usize = 0;
    // Open `iter_b` as a live JS iterator if either `a` or `b` is not clean, because a custom
    // `a.has`/`a.size` could run JS and mutate `b` or `SetIteratorPrototype.next` before
    // `compare_small_sets` runs.
    let mut iter_b = CollIter::open_set_values(cx, cmp, b, cf.a && cf.b, cf.epoch, state)?;

    while let Some(val) = iter_b.next_val(cx)? {
        cx.poll_interrupt()?;
        b_steps += 1;
        let has_in_a = match coll_has(cx, cmp, a, ObjectClass::Set, val, cf.a, cf.epoch, state) {
            Ok(v) => v,
            Err(t) => return iter_b.finish(cx, cmp, state, Err(t)),
        };
        if has_in_a {
            continue;
        }
        if !is_non_fn_object(val) {
            let loose_ok = if mode != Mode::Loose {
                false
            } else {
                match set_might_have_loose_prim(cx, cmp, a, b, val, cf, state) {
                    Ok(v) => v,
                    Err(t) => return iter_b.finish(cx, cmp, state, Err(t)),
                }
            };
            if !loose_ok {
                return iter_b.finish(cx, cmp, state, Ok(false));
            }
        }
        if array.is_none() {
            let is_small = match coll_size(cx, cmp, a, ObjectClass::Set, cf.a, cf.epoch, state)
                .and_then(|sz_a| js_less_than(cx, sz_a, Local::int32(3)))
            {
                Ok(v) => v,
                Err(t) => return iter_b.finish(cx, cmp, state, Err(t)),
            };
            if is_small {
                let r = compare_small_sets(
                    cx,
                    cmp,
                    a,
                    b,
                    val,
                    &mut iter_b,
                    b_steps,
                    mode,
                    memos,
                    cf,
                    state,
                );
                return iter_b.finish(cx, cmp, state, r);
            }
            array = Some(cx.new_array());
        }
        if let Some(arr) = array
            && let Err(t) = cx.create_data_property_index_or_throw(arr, array_len, val)
        {
            return iter_b.finish(cx, cmp, state, Err(t));
        }
        array_len += 1;
    }

    let Some(arr) = array else {
        return Ok(true);
    };
    if mode == Mode::Partial {
        partial_object_set_equiv(cx, cmp, arr, array_len, a, b, mode, memos, cf, state)
    } else {
        set_object_equiv(cx, cmp, arr, array_len, a, b, mode, memos, cf, state)
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn compare_small_sets<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
    val: Local<'s>,
    iter_b: &mut CollIter<'s>,
    b_steps: usize,
    mode: Mode,
    memos: &mut Memos<'s>,
    cf: CollFast,
    state: &mut State,
) -> JsResult<bool> {
    // Materialize `iter_b` into a live `%SetIterator%` at its current cursor position BEFORE
    // running any element comparison, so getters that mutate `b` or `Set.prototype`/`SetIteratorPrototype`
    // observe the exact live continuation without ever restarting at index 0.
    let iter_b_obj: Local<'s> = match iter_b {
        CollIter::Fast { .. } => {
            debug_assert_eq!(state.js_epoch, cf.epoch);
            let it = cx.new_collection_iterator(b, ObjectClass::Set, false, true)?;
            let next_fn = cmp.get(cx, Slot::SetIterNext);
            for _ in 0..b_steps {
                cx.call(next_fn, it, &[])?;
            }
            *iter_b = CollIter::Mat(it);
            it.into()
        }
        CollIter::Mat(it) => (*it).into(),
        CollIter::Js(_, it) => *it,
    };

    // Keep `iter_a` live so mutations performed while comparing `first_a` (e.g., `a.delete(2);
    // a.add(3)` or overriding `SetIteratorPrototype.next`) are observed when reading `second_a`.
    let iter_a: Local<'s> = if still_fast(cx, cmp, a, ObjectClass::Set, cf.a, cf.epoch, state)? {
        cx.new_collection_iterator(a, ObjectClass::Set, false, true)?
            .into()
    } else {
        state.mark_js();
        let vals_fn = cmp.read(cx, a, Slot::KeyValues)?;
        cx.call(vals_fn, a, &[])?
    };

    let first_a = live_iter_next_value(cx, cmp, iter_a, state)?;
    let first = inner_deep_equal(cx, cmp, first_a, val, mode, memos, state)?;
    if first {
        if coll_size(cx, cmp, b, ObjectClass::Set, cf.b, cf.epoch, state)?.as_number() == Some(1.0)
        {
            return Ok(true);
        }
        let second_a = live_iter_next_value(cx, cmp, iter_a, state)?;
        if coll_has(
            cx,
            cmp,
            b,
            ObjectClass::Set,
            second_a,
            cf.b,
            cf.epoch,
            state,
        )? {
            return Ok(true);
        }
        let b2 = live_iter_next_value(cx, cmp, iter_b_obj, state)?;
        return inner_deep_equal(cx, cmp, second_a, b2, mode, memos, state);
    }
    if coll_size(cx, cmp, a, ObjectClass::Set, cf.a, cf.epoch, state)?.as_number() == Some(1.0) {
        return Ok(false);
    }
    let second_a = live_iter_next_value(cx, cmp, iter_a, state)?;
    if !inner_deep_equal(cx, cmp, second_a, val, mode, memos, state)? {
        return Ok(false);
    }
    if coll_size(cx, cmp, b, ObjectClass::Set, cf.b, cf.epoch, state)?.as_number() == Some(1.0)
        || coll_has(cx, cmp, b, ObjectClass::Set, first_a, cf.b, cf.epoch, state)?
    {
        return Ok(true);
    }
    let b2 = live_iter_next_value(cx, cmp, iter_b_obj, state)?;
    inner_deep_equal(cx, cmp, first_a, b2, mode, memos, state)
}

#[cold]
#[inline(never)]
fn live_iter_next_value<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    iter: Local<'s>,
    state: &mut State,
) -> JsResult<Local<'s>> {
    state.mark_js();
    let next_fn = cmp.read_v(cx, iter, Slot::KeyNext)?;
    let res = cx.call(next_fn, iter, &[])?;
    cx.get_v(res, "value")
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn array_has_equal_element<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    array: Local<'s, JsArray>,
    val1: Local<'s>,
    mode: Mode,
    memos: &mut Memos<'s>,
    obj_only: bool,
    start: u64,
    end: u64,
    state: &mut State,
) -> JsResult<bool> {
    let mut i = end;
    while i > start {
        i -= 1;
        cx.poll_interrupt()?;
        let item = dense_or_index(cx, array, i)?;
        if compare_set_elem(cx, cmp, val1, item, mode, memos, obj_only, state)? {
            let end_item = dense_or_index(cx, array, end)?;
            cx.set_index(array, i, end_item, true)?;
            return Ok(true);
        }
    }
    Ok(false)
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn compare_set_elem<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    val1: Local<'s>,
    val2: Local<'s>,
    mode: Mode,
    memos: &mut Memos<'s>,
    obj_only: bool,
    state: &mut State,
) -> JsResult<bool> {
    if obj_only {
        let (Some(o1), Some(o2)) = (val1.as_object(), val2.as_object()) else {
            return Ok(false);
        };
        if val1.is_callable() || val2.is_callable() {
            return Ok(false);
        }
        object_comparison_start(cx, cmp, o1, o2, mode, memos, state)
    } else {
        inner_deep_equal(cx, cmp, val1, val2, mode, memos, state)
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn set_object_equiv<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    array: Local<'s, JsArray>,
    array_len: u64,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
    mode: Mode,
    memos: &mut Memos<'s>,
    cf: CollFast,
    state: &mut State,
) -> JsResult<bool> {
    let mut direction: i8 = 1;
    let mut start = 0u64;
    let mut end = array_len.saturating_sub(1);
    let obj_only = mode != Mode::Loose;
    let extra_checks = mode == Mode::Loose
        || coll_size(cx, cmp, a, ObjectClass::Set, cf.a, cf.epoch, state)?.as_number()
            != Some(array_len as f64);

    let mut iter_a = CollIter::open(cx, cmp, a, ObjectClass::Set, cf.a, cf.epoch, state)?;
    while let Some(val1) = iter_a.next_val(cx)? {
        cx.poll_interrupt()?;
        let step_res: JsResult<Option<bool>> = (|| {
            if !is_non_fn_object(val1) {
                if coll_has(cx, cmp, b, ObjectClass::Set, val1, cf.b, cf.epoch, state)? {
                    return Ok(None);
                }
                if mode != Mode::Loose {
                    return Ok(Some(false));
                }
            } else if extra_checks
                && coll_has(cx, cmp, b, ObjectClass::Set, val1, cf.b, cf.epoch, state)?
            {
                return Ok(None);
            }

            let mut inner_start = start;
            if direction == 1 {
                let at_start = dense_or_index(cx, array, start)?;
                if compare_set_elem(cx, cmp, val1, at_start, mode, memos, obj_only, state)? {
                    start += 1;
                    return Ok(None);
                }
                if start == end {
                    return Ok(Some(false));
                }
                direction = -1;
                inner_start += 1;
            }
            let at_end = dense_or_index(cx, array, end)?;
            if !compare_set_elem(cx, cmp, val1, at_end, mode, memos, obj_only, state)? {
                direction = 1;
                if !array_has_equal_element(
                    cx,
                    cmp,
                    array,
                    val1,
                    mode,
                    memos,
                    obj_only,
                    inner_start,
                    end,
                    state,
                )? {
                    return Ok(Some(false));
                }
            }
            end = end.saturating_sub(1);
            Ok(None)
        })();
        match step_res {
            Ok(Some(done)) => return iter_a.finish(cx, cmp, state, Ok(done)),
            Ok(None) => {}
            Err(t) => return iter_a.finish(cx, cmp, state, Err(t)),
        }
    }
    Ok(true)
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn partial_object_set_equiv<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    array: Local<'s, JsArray>,
    array_len: u64,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
    mode: Mode,
    memos: &mut Memos<'s>,
    cf: CollFast,
    state: &mut State,
) -> JsResult<bool> {
    let mut a_pos = 0u64;
    let mut direction: i8 = 1;
    let mut start = 0u64;
    let mut end = array_len.saturating_sub(1);

    let mut iter_a = CollIter::open(cx, cmp, a, ObjectClass::Set, cf.a, cf.epoch, state)?;
    while let Some(val1) = iter_a.next_val(cx)? {
        cx.poll_interrupt()?;
        let step_res: JsResult<Option<bool>> = (|| {
            a_pos += 1;
            if !coll_has(cx, cmp, b, ObjectClass::Set, val1, cf.b, cf.epoch, state)? {
                let mut inner_start = start;
                if direction == 1 {
                    let at_start = dense_or_index(cx, array, start)?;
                    if inner_deep_equal(cx, cmp, val1, at_start, mode, memos, state)? {
                        if start == end {
                            return Ok(Some(true));
                        }
                        start += 1;
                        return Ok(None);
                    }
                    if start == end {
                        return Ok(None);
                    }
                    direction = -1;
                    inner_start += 1;
                }
                let at_end = dense_or_index(cx, array, end)?;
                let matched = if inner_deep_equal(cx, cmp, val1, at_end, mode, memos, state)? {
                    true
                } else {
                    direction = 1;
                    array_has_equal_element(
                        cx,
                        cmp,
                        array,
                        val1,
                        mode,
                        memos,
                        false,
                        inner_start,
                        end,
                        state,
                    )?
                };
                if matched {
                    if start == end {
                        return Ok(Some(true));
                    }
                    end = end.saturating_sub(1);
                }
            }
            let sz_raw = coll_size(cx, cmp, a, ObjectClass::Set, cf.a, cf.epoch, state)?;
            let sz_a = cx.to_number(sz_raw)?;
            if sz_a - a_pos as f64 <= (end as f64 - start as f64) {
                return Ok(Some(false));
            }
            Ok(None)
        })();
        match step_res {
            Ok(Some(done)) => return iter_a.finish(cx, cmp, state, Ok(done)),
            Ok(None) => {}
            Err(t) => return iter_a.finish(cx, cmp, state, Err(t)),
        }
    }
    Ok(false)
}

// ---- Map equivalence ------------------------------------------------------------------------------

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn map_equiv_with_cf<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
    mode: Mode,
    memos: &mut Memos<'s>,
    cf: CollFast,
    state: &mut State,
) -> JsResult<bool> {
    let mut array: Option<Local<'s, JsArray>> = None;
    let mut array_len = 0u64;
    let mut iter_b = CollIter::open(cx, cmp, b, ObjectClass::Map, cf.b, cf.epoch, state)?;

    while let Some((key2, item2)) = iter_b.next_entry(cx)? {
        cx.poll_interrupt()?;
        let step_res: JsResult<Option<bool>> = (|| {
            if is_non_fn_object(key2) {
                if array.is_none() {
                    if coll_size(cx, cmp, a, ObjectClass::Map, cf.a, cf.epoch, state)?.as_number()
                        == Some(1.0)
                    {
                        let (key1, item1) = read_first_map_entry(cx, cmp, a, cf, state)?;
                        let eq = inner_deep_equal(cx, cmp, key1, key2, mode, memos, state)?
                            && inner_deep_equal(cx, cmp, item1, item2, mode, memos, state)?;
                        return Ok(Some(eq));
                    }
                    array = Some(cx.new_array());
                }
                if let Some(arr) = array {
                    cx.create_data_property_index_or_throw(arr, array_len, key2)?;
                    array_len += 1;
                }
            } else {
                let missing_or_diff =
                    if still_fast(cx, cmp, a, ObjectClass::Map, cf.a, cf.epoch, state)? {
                        match cx.collection_get(a, ObjectClass::Map, key2)? {
                            None => true,
                            Some(item1) => {
                                !item1.is_same_bits(&item2)
                                    && !inner_deep_equal(cx, cmp, item1, item2, mode, memos, state)?
                            }
                        }
                    } else {
                        let item1 = coll_get(cx, cmp, a, key2, false, cf.epoch, state)?;
                        (item1.is_undefined()
                            && !coll_has(
                                cx,
                                cmp,
                                a,
                                ObjectClass::Map,
                                key2,
                                false,
                                cf.epoch,
                                state,
                            )?)
                            || (!item1.is_same_bits(&item2)
                                && !inner_deep_equal(cx, cmp, item1, item2, mode, memos, state)?)
                    };
                if missing_or_diff {
                    if mode != Mode::Loose {
                        return Ok(Some(false));
                    }
                    if !map_might_have_loose_prim(cx, cmp, a, b, key2, item2, memos, cf, state)? {
                        return Ok(Some(false));
                    }
                    if array.is_none() {
                        array = Some(cx.new_array());
                    }
                    if let Some(arr) = array {
                        cx.create_data_property_index_or_throw(arr, array_len, key2)?;
                        array_len += 1;
                    }
                }
            }
            Ok(None)
        })();
        match step_res {
            Ok(Some(done)) => return iter_b.finish(cx, cmp, state, Ok(done)),
            Ok(None) => {}
            Err(t) => return iter_b.finish(cx, cmp, state, Err(t)),
        }
    }

    let Some(arr) = array else {
        return Ok(true);
    };
    if mode == Mode::Partial {
        partial_object_map_equiv(cx, cmp, arr, array_len, a, b, mode, memos, cf, state)
    } else {
        map_object_equiv(cx, cmp, arr, array_len, a, b, mode, memos, cf, state)
    }
}

#[inline(never)]
fn read_first_map_entry<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    a: Local<'s, JsObject>,
    cf: CollFast,
    state: &mut State,
) -> JsResult<(Local<'s>, Local<'s>)> {
    if still_fast(cx, cmp, a, ObjectClass::Map, cf.a, cf.epoch, state)? {
        let mut cur = cx.collection_cursor(a, ObjectClass::Map)?;
        return Ok(cx
            .collection_next(&mut cur)
            .unwrap_or((Local::undefined(), Local::undefined())));
    }
    state.mark_js();
    let ent_fn = cmp.read(cx, a, Slot::KeyEntries)?;
    let iter = cx.call(ent_fn, a, &[])?;
    let next_fn = cmp.read_v(cx, iter, Slot::KeyNext)?;
    let res = cx.call(next_fn, iter, &[])?;
    let pair = cx.get_v(res, "value")?;
    destructure_pair(cx, pair)
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn array_has_equal_map_element<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    array: Local<'s, JsArray>,
    key1: Local<'s>,
    item1: Local<'s>,
    b: Local<'s, JsObject>,
    mode: Mode,
    memos: &mut Memos<'s>,
    obj_only: bool,
    start: u64,
    end: u64,
    cf: CollFast,
    state: &mut State,
) -> JsResult<bool> {
    let mut i = end;
    while i > start {
        i -= 1;
        cx.poll_interrupt()?;
        let key2 = dense_or_index(cx, array, i)?;
        if compare_set_elem(cx, cmp, key1, key2, mode, memos, obj_only, state)? {
            let item2 = coll_get(cx, cmp, b, key2, cf.b, cf.epoch, state)?;
            if inner_deep_equal(cx, cmp, item1, item2, mode, memos, state)? {
                let end_item = dense_or_index(cx, array, end)?;
                cx.set_index(array, i, end_item, true)?;
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn map_object_equiv<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    array: Local<'s, JsArray>,
    array_len: u64,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
    mode: Mode,
    memos: &mut Memos<'s>,
    cf: CollFast,
    state: &mut State,
) -> JsResult<bool> {
    let mut direction: i8 = 1;
    let mut start = 0u64;
    let mut end = array_len.saturating_sub(1);
    let obj_only = mode != Mode::Loose;

    let mut iter_a = CollIter::open(cx, cmp, a, ObjectClass::Map, cf.a, cf.epoch, state)?;
    while let Some((key1, item1)) = iter_a.next_entry(cx)? {
        cx.poll_interrupt()?;
        let step_res: JsResult<Option<bool>> = (|| {
            if !is_non_fn_object(key1) {
                if coll_has(cx, cmp, b, ObjectClass::Map, key1, cf.b, cf.epoch, state)? {
                    if mode != Mode::Loose {
                        return Ok(None);
                    }
                    let item2 = coll_get(cx, cmp, b, key1, cf.b, cf.epoch, state)?;
                    if inner_deep_equal(cx, cmp, item1, item2, mode, memos, state)? {
                        return Ok(None);
                    }
                } else if mode != Mode::Loose {
                    return Ok(Some(false));
                }
            }

            let mut inner_start = start;
            if direction == 1 {
                let key2 = dense_or_index(cx, array, start)?;
                if compare_set_elem(cx, cmp, key1, key2, mode, memos, obj_only, state)? {
                    let item2 = coll_get(cx, cmp, b, key2, cf.b, cf.epoch, state)?;
                    if inner_deep_equal(cx, cmp, item1, item2, mode, memos, state)? {
                        start += 1;
                        return Ok(None);
                    }
                }
                if start == end {
                    return Ok(Some(false));
                }
                direction = -1;
                inner_start += 1;
            }
            let key2 = dense_or_index(cx, array, end)?;
            let eq_end = if compare_set_elem(cx, cmp, key1, key2, mode, memos, obj_only, state)? {
                let item2 = coll_get(cx, cmp, b, key2, cf.b, cf.epoch, state)?;
                inner_deep_equal(cx, cmp, item1, item2, mode, memos, state)?
            } else {
                false
            };
            if !eq_end {
                direction = 1;
                if !array_has_equal_map_element(
                    cx,
                    cmp,
                    array,
                    key1,
                    item1,
                    b,
                    mode,
                    memos,
                    obj_only,
                    inner_start,
                    end,
                    cf,
                    state,
                )? {
                    return Ok(Some(false));
                }
            }
            end = end.saturating_sub(1);
            Ok(None)
        })();
        match step_res {
            Ok(Some(done)) => return iter_a.finish(cx, cmp, state, Ok(done)),
            Ok(None) => {}
            Err(t) => return iter_a.finish(cx, cmp, state, Err(t)),
        }
    }
    Ok(true)
}

#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn partial_object_map_equiv<'s>(
    cx: &mut Cx<'s>,
    cmp: Cmp<'s>,
    array: Local<'s, JsArray>,
    array_len: u64,
    a: Local<'s, JsObject>,
    b: Local<'s, JsObject>,
    mode: Mode,
    memos: &mut Memos<'s>,
    cf: CollFast,
    state: &mut State,
) -> JsResult<bool> {
    let mut a_pos = 0u64;
    let mut direction: i8 = 1;
    let mut start = 0u64;
    let mut end = array_len.saturating_sub(1);

    let mut iter_a = CollIter::open(cx, cmp, a, ObjectClass::Map, cf.a, cf.epoch, state)?;
    while let Some((key1, item1)) = iter_a.next_entry(cx)? {
        cx.poll_interrupt()?;
        let step_res: JsResult<Option<bool>> = (|| {
            a_pos += 1;
            if is_non_fn_object(key1) {
                let mut inner_start = start;
                if direction == 1 {
                    let key2 = dense_or_index(cx, array, start)?;
                    if compare_set_elem(cx, cmp, key1, key2, mode, memos, true, state)? {
                        let item2 = coll_get(cx, cmp, b, key2, cf.b, cf.epoch, state)?;
                        if inner_deep_equal(cx, cmp, item1, item2, mode, memos, state)? {
                            if start == end {
                                return Ok(Some(true));
                            }
                            start += 1;
                            return Ok(None);
                        }
                    }
                    if start == end {
                        return Ok(None);
                    }
                    direction = -1;
                    inner_start += 1;
                }
                let key2 = dense_or_index(cx, array, end)?;
                let eq_end = if compare_set_elem(cx, cmp, key1, key2, mode, memos, true, state)? {
                    let item2 = coll_get(cx, cmp, b, key2, cf.b, cf.epoch, state)?;
                    inner_deep_equal(cx, cmp, item1, item2, mode, memos, state)?
                } else {
                    false
                };
                let matched = if eq_end {
                    true
                } else {
                    direction = 1;
                    array_has_equal_map_element(
                        cx,
                        cmp,
                        array,
                        key1,
                        item1,
                        b,
                        mode,
                        memos,
                        true,
                        inner_start,
                        end,
                        cf,
                        state,
                    )?
                };
                if matched {
                    if start == end {
                        return Ok(Some(true));
                    }
                    end = end.saturating_sub(1);
                }
            }
            let sz_raw = coll_size(cx, cmp, a, ObjectClass::Map, cf.a, cf.epoch, state)?;
            let sz_a = cx.to_number(sz_raw)?;
            if sz_a - a_pos as f64 <= (end as f64 - start as f64) {
                return Ok(Some(false));
            }
            Ok(None)
        })();
        match step_res {
            Ok(Some(done)) => return iter_a.finish(cx, cmp, state, Ok(done)),
            Ok(None) => {}
            Err(t) => return iter_a.finish(cx, cmp, state, Err(t)),
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies that every builtin name looked up via `host_of` exists in `ep9_builtins::TABLE`.
    #[test]
    fn engine_builtins_for_compare_are_found() {
        for (target, name) in [
            (IntrinsicId::RegExpPrototype, "exec"),
            (IntrinsicId::SetPrototype, "size"),
            (IntrinsicId::SetPrototype, "has"),
            (IntrinsicId::SetPrototype, "values"),
            (IntrinsicId::SetIteratorPrototype, "next"),
            (IntrinsicId::MapPrototype, "size"),
            (IntrinsicId::MapPrototype, "has"),
            (IntrinsicId::MapPrototype, "get"),
            (IntrinsicId::MapPrototype, "entries"),
            (IntrinsicId::MapIteratorPrototype, "next"),
            (IntrinsicId::ArrayBufferPrototype, "byteLength"),
            (IntrinsicId::SharedArrayBufferPrototype, "byteLength"),
            (IntrinsicId::DataViewPrototype, "byteLength"),
            (IntrinsicId::DataViewPrototype, "byteOffset"),
            (IntrinsicId::DataViewPrototype, "buffer"),
        ] {
            assert!(host_of(target, name).is_some(), "{target:?}.{name}");
        }
    }
}
