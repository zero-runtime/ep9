//! The internal methods of ordinary objects (§10.1) on shapes (H17 v0): `[[Get]]`, `[[Set]]`,
//! `[[DefineOwnProperty]]`, `[[Delete]]`, `[[HasProperty]]`, `[[GetOwnProperty]]`,
//! `[[OwnPropertyKeys]]`, `[[GetPrototypeOf]]`, `[[SetPrototypeOf]]`, `[[IsExtensible]]` and
//! `[[PreventExtensions]]`, plus the exotic parts of arrays and String wrappers
//! (`exotic.rs`). Data and accessor properties (`accessor.rs`: an accessor stores an
//! immutable ACCESSOR_PAIR); v0: dense array elements only, and every element is a data
//! property {w, e, c}.
//!
//! ```text
//!  get / set / has / delete
//!    probe(key) once ──> per object on the chain: exotic::get / own_attrs ──> props (shape or table)
//!    an accessor on the chain: get calls its getter, set its setter, with the receiver as `this`
//!  define (CreateDataPropertyOrThrow)
//!    fast path: a new key on an extensible object, or an existing configurable data property
//!    otherwise: define_own_property (ValidateAndApplyPropertyDescriptor), TypeError on false
//! ```
//!
//! | Receiver | Own properties seen before the storage |
//! |---|---|
//! | array | `length` {w}, array-index keys (elements, {w, e, c}) |
//! | constructor function | `prototype` (created on first use, `exotic.rs`) |
//! | primitive wrapper | `wrapper::string_own_property` (String wrappers: `length`, indices) |
//! | arguments object, module namespace | routed hooks (`exotic.rs`): `arguments.rs`, `module.rs` |
//! | proxy (PROXY, PROXY_CALLABLE) | routed hooks (`exotic.rs`): `proxy.rs`, all internal methods |
//! | TypedArray (view kinds 29-40) | a canonical numeric key: the view hooks (`exotic.rs` -> `typed_array.rs`, §10.4.5); no prototype walk for such a key |
//! | string primitive | `length`, array-index keys; then `String.prototype` |
//! | number / boolean primitive | `Number.prototype` / `Boolean.prototype` |
//! | symbol primitive | `Symbol.prototype` (`symbol::prototype`) |
//!
//! The builtin ABI (H20 ObjectOps, abi/mod.rs) calls [`get_own_property`], [`own_property_keys`],
//! [`define_own_property`] (ValidateAndApplyPropertyDescriptor) and [`get_index`] and its kin.
//!
//! The kinds with exotic internal methods (ARGUMENTS, MODULE_NAMESPACE; OBJECT_LAYOUT 3) are
//! routed at the start of `[[Set]]`, `[[DefineOwnProperty]]`, `[[Delete]]` and
//! `[[OwnPropertyKeys]]` (`exotic::set` and its kin: one kind test), and at each routed
//! prototype of the `[[Set]]` walk (§10.1.9.2 step 1.b). The integer-index paths
//! ([`get_index`] and its kin) send a routed object to the key path, and `for-in`
//! ([`for_in_keys`]) asks its `[[OwnPropertyKeys]]` and `[[GetOwnProperty]]`. A hook that answers
//! `None` takes the ordinary method; a hook that needs the ordinary step calls
//! [`ordinary_set_with_receiver`], [`ordinary_define_own_property`], [`ordinary_delete`] or
//! [`ordinary_own_property_keys`].
//!
//! Proxies (M4-P4 PROXY1; plan v9 §6.3, V9-A21). PROXY and PROXY_CALLABLE are routed kinds
//! whose internal methods may run JS (the traps, PROXY2 in month 5) and may throw (a revoked
//! proxy). The ordinary functions keep their infallible signatures and assert in debug
//! builds that they never meet a proxy: [`has_property`], [`has_own_property`],
//! [`is_extensible`], [`prevent_extensions`], [`set_prototype_of`], [`own_property_keys`],
//! [`has_index`] and `exotic::own_attrs`. `[[GetPrototypeOf]]` is `object::proto_of` (no
//! assert: it is in the IC code; a proxy cell's own shape has a null prototype). Each has a
//! fallible form that is a GC point and asks a proxy: [`try_has_property`],
//! [`try_has_own_property`], [`try_is_extensible`], [`try_prevent_extensions`],
//! [`try_set_prototype_of`], [`try_own_property_keys`], [`try_has_index`],
//! `exotic::try_own_attrs` and [`try_get_prototype_of`]. Code that can meet a proxy (any JS
//! object) calls the fallible form; the callers that keep the ordinary form hold an ordinary
//! object by construction, or are on the PROXY2 list (month 5).
//!
//! ```text
//!  get / set / define / delete / [[GetOwnProperty]]: the routed hook (exotic.rs) -> proxy.rs
//!  has / in / has_index ............................: try_has_property, try_has_index
//!  a walk over [[Prototype]] that may meet a proxy  : try_get_prototype_of
//! ```

use crate::conv::{Res, describe, num, to_property_key, to_uint32_of};
use crate::descriptor::Desc;
use crate::error::{
    Part::Key, Part::Text, bounded_message, not_implemented, stack_overflow, throw_error,
};
use crate::exotic::{self, Exotic};
use crate::frame::{HOLE, NULL, UNDEFINED};
use crate::interp::Cx;
use crate::key::{self, Probe, array_index_of, intern_key, is_property_key, is_symbol_key};
use crate::kinds::{self as kind, is_bound, is_callable, is_symbol};
use crate::object::{self, attr, is_array, is_function, is_object, is_string};
use crate::props;
use crate::runtime::{Atom, ErrorKind, Root, Runtime, val};
use crate::{accessor, arguments, bound, elements, shape, string, symbol, wrapper};

fn is_atom(cx: &Cx, key: u64, a: Atom) -> bool {
    object::key_eq(key, cx.rt().atom(a))
}

/// OrdinaryGet over the prototype chain, starting at object `o` (receiver `o`).
pub(crate) fn get_from(cx: &mut Cx, o: u64, key: u64) -> Res<u64> {
    get_with_receiver(cx, o, key, o)
}

/// `o.[[Get]](key, receiver)` (§10.1.8.1 OrdinaryGet) up the prototype chain from the
/// object `o`. The probe is classified once. An accessor found on the chain calls its getter
/// with `receiver` as `this` (any value: a primitive base passes itself). GC point (a lazy
/// `prototype`, a getter).
pub(crate) fn get_with_receiver(cx: &mut Cx, mut o: u64, key: u64, receiver: u64) -> Res<u64> {
    debug_assert!(is_object(o) && is_property_key(key));
    let how = key::probe(key);
    loop {
        // A plain object with an elements cell asks the hook too (its index keys, H18-Q3).
        if kind::cell_kind(o) != kind::OBJECT.get() || object::has_elements_cell(o) {
            if let Some(r) = exotic::get(cx, o, key, how, receiver) {
                return r;
            }
            // An entry of a DICTIONARY array (H18, M5-P2 ELEM2): exotic.rs reads only the
            // dense store.
            if let Some((v, a)) = dict_index(o, key) {
                if a & attr::ACCESSOR == 0 {
                    return Ok(v);
                }
                return accessor::call_getter(cx, v, receiver);
            }
        }
        match props::own_value_or_proto(cx.rt(), o, key, how) {
            // HOLE: a lazy namespace key not installed yet (INTL-I1-D8) swaps on this read.
            Ok((v, a)) if a & attr::ACCESSOR == 0 => {
                if v == HOLE {
                    return Ok(crate::realm::resolve_global(cx.rt(), o, key));
                }
                return Ok(v);
            }
            Ok((pair, _)) => return accessor::call_getter(cx, pair, receiver),
            Err(NULL) => return Ok(UNDEFINED),
            Err(p) => o = p,
        }
    }
}

/// The first property `key` on the chain from the object `o`, read from the property storage
/// only: (value or ACCESSOR_PAIR, attributes), `(undefined, 0)` if no object on the chain has
/// it. `None` if the storage does not tell: a kind whose hooks answer keys (`exotic::is_hooked`:
/// a proxy, an arguments object, a view), a name or an index that an exotic own property may
/// have (`exotic.rs`), a lazy namespace key. Then the caller takes [`get_with_receiver`], which
/// gives the same answer for every other object. `key` is an atom or a symbol. No JS, no
/// allocation, not a GC point (DICT-FRONT, `interp/slow/property.rs`).
///
/// A stored property is the own property for every kind that is not hooked: `exotic::get`
/// answers before the storage only for keys that the storage of that object cannot have
/// (`length` of an Array or a String wrapper, an index with an element, a lazy `prototype`).
#[inline(always)]
pub(crate) fn stored_get(rt: &Runtime, mut o: u64, key: u64) -> Option<(u64, i32)> {
    debug_assert!(is_object(o) && key::probe(key) == Probe::Bits);
    loop {
        let k = kind::cell_kind(o);
        if hooked_blocks_stored(k, key) {
            return None;
        }
        match props::own_value_or_proto(rt, o, key, Probe::Bits) {
            Ok((HOLE, a)) if a & attr::ACCESSOR == 0 => return None,
            Ok(hit) => return Some(hit),
            Err(_) if may_be_exotic(rt, k, o, key) => return None,
            Err(NULL) => return Some((UNDEFINED, 0)),
            Err(p) => o = p,
        }
    }
}

/// The value of `length` or of the element `key` of the Array `a`, as `exotic::get` gives it.
/// `None` for any other key and for an index that the dense store does not have. `key` is an atom
/// or a symbol. No JS, no allocation, not a GC point.
#[inline(always)]
pub(crate) fn array_own(rt: &Runtime, a: u64, key: u64) -> Option<u64> {
    debug_assert!(is_array(a) && key::probe(key) == Probe::Bits);
    if key == rt.atom(Atom::Length) {
        return Some(num(f64::from(object::array_len(a))));
    }
    object::array_get(a, array_index_of(key)?)
}

/// True if the object `o` of the kind `k` (not a hooked one) may have the own property `key`
/// though its property storage has none: an element, `length` of an Array, `length` or an index
/// of a String wrapper, the lazy `prototype` of a function. Not a GC point.
#[inline(always)]
pub(crate) fn may_be_exotic(rt: &Runtime, k: u8, o: u64, key: u64) -> bool {
    if k == kind::OBJECT.get() && !object::has_elements_cell(o) {
        return false;
    }
    if k == kind::FUNCTION.get() && key == rt.atom(Atom::Prototype) {
        return true;
    }
    if k == kind::ARRAY.get() || k == kind::PRIMITIVE_WRAPPER.get() {
        return key == rt.atom(Atom::Length) || array_index_of(key).is_some();
    }
    object::has_elements_cell(o) && array_index_of(key).is_some()
}

/// The value of the first property `key` on the chain from the object `o` if it is a data
/// property; `None` for an accessor (its getter does not run) or no property. For engine
/// text that must run no JS: an error's "Name: message" header (`error::error_header`, made
/// inside `throw_error`, also on stack overflow) and the reported constructor name. GC point
/// (a lazy `prototype`), but runs no JS and cannot throw. A routed object's hooks are not
/// asked: ARGUMENTS and MODULE_NAMESPACE read their ordinary storage, then the prototype; a
/// proxy has none and no prototype of its own, so it reads as empty and ends the walk (its
/// traps run JS). A hook may throw (a namespace binding in its TDZ), and the ReferenceError
/// would read its own header here again (`error_header` -> `get_data_from`) without bound.
pub(crate) fn get_data_from(cx: &mut Cx, mut o: u64, key: u64) -> Option<u64> {
    debug_assert!(is_object(o) && is_property_key(key));
    let how = key::probe(key);
    loop {
        let k = kind::cell_kind(o);
        if (k != kind::OBJECT.get() || object::has_elements_cell(o)) && !exotic::is_routed(k) {
            // Only non-routed kinds get here, and their `exotic::get` never throws; the
            // `Some(Err)` arm is defensive.
            match exotic::get(cx, o, key, how, o) {
                Some(Ok(v)) => return Some(v),
                Some(Err(_)) => {
                    cx.rt().take_pending();
                    return None;
                }
                None => {}
            }
            if let Some((v, a)) = dict_index(o, key) {
                return (a & attr::ACCESSOR == 0).then_some(v);
            }
        }
        match props::own_value_or_proto(cx.rt(), o, key, how) {
            // HOLE: a lazy namespace key swaps on this read (INTL-I1-D8; no JS runs).
            Ok((HOLE, a)) if a & attr::ACCESSOR == 0 => {
                return Some(crate::realm::resolve_global(cx.rt(), o, key));
            }
            Ok((v, a)) => return (a & attr::ACCESSOR == 0).then_some(v),
            Err(NULL) => return None,
            Err(p) => o = p,
        }
    }
}

/// `base[key]` with a property key (GetValue on a property reference).
#[inline]
pub(crate) fn get(cx: &mut Cx, base: u64, key: u64) -> Res<u64> {
    debug_assert!(is_property_key(key));
    if is_object(base) {
        return get_from(cx, base, key);
    }
    get_primitive(cx, base, key)
}

/// [`get`] on a primitive `base`: a string's own `length` and indices, then the chain of its
/// prototype with the primitive as the receiver (undefined / null: TypeError). Out of line,
/// so `get` stays small.
#[inline(never)]
fn get_primitive(cx: &mut Cx, base: u64, key: u64) -> Res<u64> {
    let rt = cx.rt();
    if is_string(base) {
        if is_atom(cx, key, Atom::Length) {
            return Ok(num(object::str_len(base) as f64));
        }
        if let Some(i) = array_index_of(key)
            && (i as usize) < object::str_len(base)
        {
            return Ok(string::char_at(rt, base, i as usize));
        }
    }
    let Some(proto) = primitive_proto(rt, base) else {
        if kind::is_bigint(base) {
            return Err(not_implemented(cx, "BigInt.prototype"));
        }
        return Err(crate::site_text::no_object_for_access(cx, base, key, false));
    };
    get_with_receiver(cx, proto, key, base)
}

/// The `[[Prototype]]` of `ToObject(b)` for a primitive `b` (§7.1.18): where a property
/// access on a string, number, boolean, symbol or BigInt goes after the primitive's own
/// properties. `None` for undefined and null, and for a BigInt when no builtin table made
/// `%BigInt.prototype%` (the callers throw "not implemented" then). Not a GC point.
pub(crate) fn primitive_proto(rt: &Runtime, b: u64) -> Option<u64> {
    if is_string(b) {
        Some(rt.root(Root::StringPrototype))
    } else if val(b).is_number() {
        Some(rt.root(Root::NumberPrototype))
    } else if b == object_bool(true) || b == object_bool(false) {
        Some(rt.root(Root::BooleanPrototype))
    } else if is_symbol(b) {
        // Made by `symbol::install` in realm init, before any script runs.
        Some(symbol::prototype(rt))
    } else if kind::is_bigint(b) {
        crate::bigint::prototype(rt)
    } else {
        None
    }
}

#[inline]
fn object_bool(b: bool) -> u64 {
    crate::conv::boolean(b)
}

/// The start of a string, number, boolean or symbol in V8's message form (`string 'ab'`,
/// `number '1.5'`, `boolean 'true'`, `symbol 'Symbol(x)'`): the type and the opening quote;
/// the value's text is a [`Key`] part (bounded, H19-Q5).
fn primitive_type(b: u64) -> &'static str {
    if is_string(b) {
        "string '"
    } else if is_symbol(b) {
        "symbol '"
    } else if kind::is_bigint(b) {
        "bigint '"
    } else if val(b).is_number() {
        "number '"
    } else {
        "boolean '"
    }
}

/// `base[k]` for any key value (keyed load). An int32 index `>= 0` on an object makes no
/// string key (M4-P3 KEYED, OI-04): an array element, an arguments element ([`get_int`]),
/// then [`get_index`] (a hole, a String wrapper's character, a stored index, the chain).
pub(crate) fn get_keyed(cx: &mut Cx, base: u64, k: u64) -> Res<u64> {
    if let Some(i) = val(k).as_int32()
        && i >= 0
    {
        if is_array(base) {
            if let Some(v) = object::array_get(base, i as u32) {
                return Ok(v);
            }
        } else if is_string(base) && (i as usize) < object::str_len(base) {
            return Ok(string::char_at(cx.rt(), base, i as usize));
        }
        if is_object(base) {
            return get_int(cx, base, i as u32);
        }
    }
    if base == UNDEFINED || base == NULL {
        return Err(crate::site_text::no_object_for_access(cx, base, k, false));
    }
    let key = to_property_key(cx, k)?;
    get(cx, base, key)
}

/// `o[i]` (`[[Get]]` with receiver `o`) for the object `o` and an array index `i`, without a
/// string key: an element of an arguments object (a mapped index reads its parameter), then
/// [`get_index`], which answers an array hole, a String wrapper's character and a missing
/// index without a key, and asks a routed kind with the key. GC point (a getter, the key
/// path).
#[inline]
pub(crate) fn get_int(cx: &mut Cx, o: u64, i: u32) -> Res<u64> {
    if kind::cell_kind(o) == kind::ARGUMENTS.get()
        && let Some(v) = arguments::element_value(o, i)
    {
        return Ok(v);
    }
    get_index(cx, o, u64::from(i))
}

/// PutValue on a property reference (§6.2.5.6): `base[key] = v` with receiver `base`. A
/// failed assignment throws a TypeError in strict code. GC point (a setter runs JS).
pub(crate) fn set(cx: &mut Cx, base: u64, key: u64, v: u64, strict: bool) -> Res<()> {
    debug_assert!(is_property_key(key));
    if is_object(base) {
        // OrdinarySet with the walk inlined: `set` is hot until the ICs.
        if set_walk(cx, base, key, v, base)? {
            return Ok(());
        }
        return fail(cx, base, base, key, strict);
    }
    set_primitive(cx, base, key, v, strict)
}

/// [`set`] on the object `o` for a key that `o` is known not to have, in its storage or as an
/// exotic own property ([`may_be_exotic`]). It is the rest of [`set`] past the search in `o`
/// (§10.1.9.2 step 1): the `[[Set]]` of the prototype, or a new property if there is none. `o` is
/// of a kind with no `[[Set]]` hook. GC point (a setter or a trap runs JS): the values live in
/// Rust locals.
pub(crate) fn set_absent(cx: &mut Cx, o: u64, key: u64, v: u64, strict: bool) -> Res<()> {
    debug_assert!(!exotic::is_hooked(kind::cell_kind(o)));
    debug_assert!(!may_be_exotic(cx.rt(), kind::cell_kind(o), o, key));
    let p = object::proto_of(o);
    let done = if p == NULL {
        define_on_receiver(cx, o, key, v)?
    } else {
        set_with_receiver(cx, p, key, v, o)?
    };
    if done {
        return Ok(());
    }
    fail(cx, o, o, key, strict)
}

/// [`set`] on a primitive `base` (or undefined / null: TypeError). Kept out of line so `set`
/// inlines its one call of [`set_with_receiver`]. GC point.
#[cold]
#[inline(never)]
fn set_primitive(cx: &mut Cx, base: u64, key: u64, v: u64, strict: bool) -> Res<()> {
    let Some(proto) = primitive_proto(cx.rt(), base) else {
        if kind::is_bigint(base) {
            return Err(not_implemented(cx, "BigInt.prototype"));
        }
        return Err(crate::site_text::no_object_for_access(cx, base, key, true));
    };
    // Step 5.a: ToObject(base).[[Set]](key, v, base). The wrapper's own properties come
    // first: a String's `length` and indices are not writable (§10.4.3); the other wrappers
    // have none. Then the prototype chain decides; a setter gets the primitive as `this`, and
    // a data property fails because the receiver is not an object (§10.1.9.2 step 2.c).
    let own = is_string(base)
        && (is_atom(cx, key, Atom::Length)
            || array_index_of(key).is_some_and(|i| (i as usize) < object::str_len(base)));
    if !own && set_with_receiver(cx, proto, key, v, base)? {
        return Ok(());
    }
    fail(cx, base, proto, key, strict)
}

/// `o.[[Set]](key, v, o)` (§10.1.9 OrdinarySet, receiver = `o`) on an object. `Ok(false)`
/// when the assignment fails (a non-writable property on the chain, or a new property on a
/// non-extensible object).
pub(crate) fn ordinary_set(cx: &mut Cx, o: u64, key: u64, v: u64) -> Res<bool> {
    set_with_receiver(cx, o, key, v, o)
}

/// `o.[[Set]](key, v, receiver)` (§10.1.9.1 OrdinarySet and §10.1.9.2
/// OrdinarySetWithOwnDescriptor) on the object `o`. `Ok(false)` when the assignment fails: a
/// non-writable data property or an accessor without a setter on the chain, a receiver that
/// is not an object, or a new property on a non-extensible receiver. An accessor calls its
/// setter with `receiver` as `this`. GC point.
pub(crate) fn set_with_receiver(cx: &mut Cx, o: u64, key: u64, v: u64, receiver: u64) -> Res<bool> {
    set_walk(cx, o, key, v, receiver)
}

/// OrdinarySet (§10.1.9.1) on the object `o`, past the `[[Set]]` hook of `o` (`exotic::set`):
/// the ordinary step of a routed kind's `[[Set]]`. GC point.
#[allow(dead_code)] // first caller: M3-P2 VM-ARGS (arguments.rs)
pub(crate) fn ordinary_set_with_receiver(
    cx: &mut Cx,
    o: u64,
    key: u64,
    v: u64,
    receiver: u64,
) -> Res<bool> {
    ordinary_set_walk(cx, o, key, v, receiver)
}

/// The body of [`set_with_receiver`], inlined into [`set`]: the `[[Set]]` hook of a routed
/// kind (`exotic::set`), then OrdinarySet.
#[inline(always)]
fn set_walk(cx: &mut Cx, o: u64, key: u64, v: u64, receiver: u64) -> Res<bool> {
    debug_assert!(is_object(o) && is_property_key(key));
    if let Some(r) = exotic::set(cx, o, key, v, receiver) {
        return r;
    }
    ordinary_set_walk(cx, o, key, v, receiver)
}

/// OrdinarySet (§10.1.9.1-2) on the object `o`.
#[inline(always)]
fn ordinary_set_walk(cx: &mut Cx, o: u64, key: u64, v: u64, receiver: u64) -> Res<bool> {
    debug_assert!(is_object(o) && is_property_key(key));
    let rt = cx.rt();
    let how = key::probe(key);
    if receiver == o {
        if is_array(o) {
            if exotic::is_key(rt, key, how, Atom::Length) {
                // §10.1.9.2: a non-writable `length` fails before any conversion; else
                // ArraySetLength (§10.4.2.4) through `[[DefineOwnProperty]]`.
                if !elements::length_writable(o) {
                    return Ok(false);
                }
                let desc = Desc {
                    value: Some(v),
                    ..Desc::default()
                };
                return array_define_length(cx, o, desc);
            }
            if let Some(i) = array_index_of(key)
                && array_store(rt, o, i, v)
            {
                return Ok(true);
            }
        } else if elements::plain_elements_kind(kind::cell_kind(o))
            && object::has_elements_cell(o)
            && let Some(i) = array_index_of(key)
            && plain_store(rt, o, i, v)
        {
            return Ok(true);
        } else if is_function(o) && exotic::is_lazy_prototype(rt, o, key, how) {
            // Make `prototype`, so the store below replaces it.
            exotic::function_prototype(rt, o);
        }
    }
    // The first property on the chain decides (§10.1.9.2 steps 1-2 and 4-7).
    let mut cur = o;
    loop {
        let found = match own_attrs(rt, cur, key, how) {
            // An entry of a DICTIONARY array may be an accessor: its pair (M5-P2 ELEM2).
            Some(a) if is_dict_array(cur) => dict_own(cur, key).or(Some((UNDEFINED, a))),
            // Other exotic own properties are data properties: the value is not needed.
            Some(a) => Some((UNDEFINED, a)),
            // The common case, in one lookup: an own data property of the receiver takes the
            // value in place if it is writable (array `length` and elements returned above;
            // a lazy `prototype` is made, so it is stored). A read-only one or an accessor
            // (no WRITABLE bit) is looked up again.
            None if cur == receiver => match props::own_store_if_writable(rt, cur, key, how, v) {
                Some(true) => return Ok(true),
                Some(false) => props::own_get_with(rt, cur, key, how),
                None => None,
            },
            None => props::own_get_with(rt, cur, key, how),
        };
        if let Some((pv, a)) = found {
            if a & attr::ACCESSOR != 0 {
                return accessor::call_setter(cx, pv, receiver, v);
            }
            if a & attr::WRITABLE == 0 {
                return Ok(false);
            }
            break;
        }
        let p = object::proto_of(cur);
        if p == NULL {
            break;
        }
        // Step 1.b: parent.[[Set]](P, V, Receiver). A routed prototype's hook decides, and a
        // view's for a canonical numeric key (§10.4.5.5; one compare, `exotic::is_hooked`).
        if exotic::is_hooked(kind::cell_kind(p)) {
            return routed_proto_set(cx, p, key, v, receiver);
        }
        cur = p;
    }
    define_on_receiver(cx, receiver, key, v)
}

/// §10.1.9.2 step 1.b on a routed prototype `p` (ARGUMENTS, MODULE_NAMESPACE; or a view,
/// §10.4.5.5) of the
/// `[[Set]]` walk: `p.[[Set]](key, v, receiver)`. Its hook decides; `None` is OrdinarySet from
/// `p`. Out of line: it breaks the inlined cycle `set_walk` -> `ordinary_set_walk` ->
/// `set_walk`. GC point: `p`, `key`, `v` and `receiver` live in Rust locals.
#[cold]
#[inline(never)]
fn routed_proto_set(cx: &mut Cx, p: u64, key: u64, v: u64, receiver: u64) -> Res<bool> {
    set_with_receiver(cx, p, key, v, receiver)
}

/// §10.1.9.2 steps 2.c-e: the store lands on `receiver`: an existing writable data property
/// gets the value, a missing one is CreateDataProperty. An array receiver's `length` (which
/// `own_property` does not see) is an existing data property: step 2.c.iii returns false
/// for a non-writable one before any conversion; else step 2.d.iv goes to ArraySetLength (a
/// RangeError for an invalid length). GC point.
fn define_on_receiver(cx: &mut Cx, receiver: u64, key: u64, v: u64) -> Res<bool> {
    if !is_object(receiver) {
        return Ok(false);
    }
    // Steps 2.d.iii-iv: only the value; the attributes stay.
    let desc = Desc {
        value: Some(v),
        ..Desc::default()
    };
    if is_array(receiver) && is_atom(cx, key, Atom::Length) {
        // Step 2.c.iii (Codex M5-P2 r1 elem2 2): no conversion of `v`.
        if !elements::length_writable(receiver) {
            return Ok(false);
        }
        return define_own_property(cx, receiver, key, desc);
    }
    match own_property(cx, receiver, key)? {
        Some((_, a, _)) if a & attr::WRITABLE == 0 => Ok(false),
        Some(_) => define_own_property(cx, receiver, key, desc),
        // Step 2.e: CreateDataProperty(Receiver, P, V). A proxy or a view receiver takes its
        // `[[DefineOwnProperty]]` (a proxy stores no key; a view refuses a numeric one).
        None if crate::proxy::is_proxy(receiver) || kind::is_view(receiver) => {
            define_own_property(cx, receiver, key, Desc::data(v, attr::DEFAULT))
        }
        None => {
            if !is_extensible(receiver) {
                return Ok(false);
            }
            add_own_property(cx, receiver, key, v, attr::DEFAULT)
        }
    }
}

/// `a[i] = v` on the array `a` (receiver `a`) without the walk: an existing element is a
/// writable own data property (§10.1.9.2 step 2.d). A missing one is added (step 2.e) only
/// if `a` is extensible and no prototype has an index key (`shape::proto_index_keys`).
/// Once one has, only if none above `a` has one (`shape::store_walks`). Else the caller takes
/// the walk (step 1.b), where an inherited setter, a getter without a setter or a read-only
/// property `i` decides. False if it stored nothing (also past the v0 dense limit).
fn array_store(rt: &Runtime, a: u64, i: u32, v: u64) -> bool {
    if object::array_get(a, i).is_none() && (!is_extensible(a) || shape::proto_index_keys(rt)) {
        // Some prototype has an index key, but maybe none above `a` (static fuse 11).
        return is_extensible(a) && !shape::store_walks(rt, a) && object::array_set(rt, a, i, v);
    }
    object::array_set(rt, a, i, v)
}

/// [`array_store`] for an object `o` of an `elements::plain_elements_kind` (H18-Q3): a missing
/// element is added to the elements store only if `o` is extensible with a fast shape (no stored
/// index key: one makes a dictionary, OM-10) and no object above `o` has an index key. False if
/// it stored nothing (also an index too far for the elements store, `object::element_set`): the
/// caller takes the key path. GC point.
fn plain_store(rt: &Runtime, o: u64, i: u32, v: u64) -> bool {
    if object::element_get(o, i).is_none()
        && (!shape::refit::takes_adds(shape::shape_of(o)) || shape::store_walks(rt, o))
    {
        return false;
    }
    object::element_set(rt, o, i, v)
}

/// Adds the new element `i` with the value `v` to the plain-elements object `o` for
/// CreateDataProperty (no chain walk): only if `o` has a fast shape (extensible, no stored
/// index key). False if it stored nothing: the caller takes the key path. GC point.
fn plain_define(rt: &Runtime, o: u64, i: u32, v: u64) -> bool {
    if object::element_get(o, i).is_none() && !shape::refit::takes_adds(shape::shape_of(o)) {
        return false;
    }
    object::element_set(rt, o, i, v)
}

// ---- DICTIONARY elements of Arrays (M5-P2 ELEM2; H18-Q2, Q4) ---------------------------------
//
// An Array of kind DICTIONARY keeps its elements in an ELEMENTS_DICT cell
// (`elements::dict`): index -> (value or ACCESSOR_PAIR, attributes), and the flag of a
// non-writable `length`. `exotic.rs` reads only the dense store (the dict cell's dense
// capacity is 0, so its Array hooks find no element), so the paths below ask the cell
// first: [`dict_index`] for `[[Get]]`, [`own_attrs`] and [`dict_own`] for `[[Set]]`,
// HasOwnProperty and CreateDataProperty, `own_property` for `[[GetOwnProperty]]` and
// `[[DefineOwnProperty]]`, [`dict_delete`] for `[[Delete]]`, `own_index` for the
// integer-index paths and the key lists. An Array keeps no index key in its property
// storage.

/// True if `o` is an Array of elements kind DICTIONARY. Not a GC point.
#[inline(always)]
fn is_dict_array(o: u64) -> bool {
    kind::cell_kind(o) == kind::ARRAY.get() && elements::kind_of(o) == elements::kind::DICTIONARY
}

/// Entry `key` (an array index) of the DICTIONARY Array `o`: (value or ACCESSOR_PAIR,
/// attributes). `None` for another object or key. Not a GC point.
#[inline]
fn dict_index(o: u64, key: u64) -> Option<(u64, i32)> {
    if !is_dict_array(o) {
        return None;
    }
    let d = elements::dict_of(o)?;
    elements::dict_get(d, array_index_of(key)?)
}

/// The own property `key` of the DICTIONARY Array `o` that `exotic.rs` does not answer
/// right: an entry of its cell (an index key), as (value or ACCESSOR_PAIR, attributes). The
/// callers know that `o` is a DICTIONARY Array. Its `length` is not here: `exotic::own_attrs`
/// gives the attributes of each Array's `length`, dense or DICTIONARY, from [`length_attrs`]
/// (one source; Codex M7-P3 r2 CX2-1: a FROZEN Array is dense, and the `[[Set]]` walk saw its
/// `length` as writable while only this function gave a read-only one). Not a GC point.
fn dict_own(o: u64, key: u64) -> Option<(u64, i32)> {
    let d = elements::dict_of(o)?;
    elements::dict_get(d, array_index_of(key)?)
}

/// `exotic::own_attrs` with the DICTIONARY entries of an Array (an accessor or other
/// attributes). Not a GC point.
#[inline(always)]
fn own_attrs(rt: &Runtime, o: u64, key: u64, how: Probe) -> Option<i32> {
    if is_dict_array(o)
        && let Some((_, a)) = dict_own(o, key)
    {
        return Some(a);
    }
    exotic::own_attrs(rt, o, key, how)
}

/// The attributes of the Array `a`'s `length` (`elements::length_writable`): {w}, or none
/// (FROZEN, or DICTIONARY with the flag). Each reader of them calls this. Not a GC point.
pub(crate) fn length_attrs(a: u64) -> i32 {
    if elements::length_writable(a) {
        attr::WRITABLE
    } else {
        0
    }
}

/// Element `i` of the Array `a` becomes `v` (a Value or an ACCESSOR_PAIR) with `attrs`: a
/// DICTIONARY entry (the array moves there first, one-way). An index at or past `length`
/// raises it (§10.4.2.1 step 3; the callers checked that `length` is writable). A new entry
/// on a prototype sets `shape::proto_index_keys`; any change of a prototype's element is a
/// structural change (OM-8). GC point: `a` and `v` live in Rust locals.
fn dict_define(rt: &Runtime, a: u64, i: u32, v: u64, attrs: i32) {
    debug_assert!(is_array(a) && i != u32::MAX);
    elements::to_dictionary(rt, a);
    let present = elements::dict_put(rt, a, i, v, attrs);
    if i >= object::array_len(a) {
        object::set_array_len(rt, a, i + 1);
    }
    if shape::is_prototype_object(a) {
        if !present {
            shape::note_proto_index_key(rt, a);
        }
        shape::note_change(rt, a);
    }
}

/// `[[Delete]]` of entry `i` of the DICTIONARY Array `a`: false for a non-configurable entry,
/// else removed (true, also for none). Not a GC point.
fn dict_delete(rt: &Runtime, a: u64, i: u32) -> bool {
    let Some(d) = elements::dict_of(a) else {
        return true;
    };
    match elements::dict_get(d, i) {
        Some((_, at)) if at & attr::CONFIGURABLE == 0 => false,
        Some(_) => {
            elements::dict_remove(d, i);
            shape::note_change(rt, a);
            true
        }
        None => true,
    }
}

/// A failed `base[key] = v`: nothing in sloppy code, a TypeError in strict code. The message
/// names the first property on the chain from `start` (`base`, or the prototype of a
/// primitive `base`), or the proxy `set` trap that said false, as V8 does. GC point.
#[cold]
#[inline(never)]
fn fail(cx: &mut Cx, base: u64, start: u64, key: u64, strict: bool) -> Res<()> {
    if !strict {
        return Ok(());
    }
    let rt = cx.rt();
    if is_object(start)
        && crate::guard::is_guarded(start)
        && let Some(t) = crate::guard::refused(cx, start, key, crate::guard::Refused::Store)
    {
        return Err(t);
    }
    // `what`: the receiver as V8 names it, `#<Object>` or a primitive's `type 'text'`.
    let shown = if is_object(base) {
        crate::site_text::shown(cx, base)
    } else {
        String::new()
    };
    let what = if is_object(base) {
        [Text(&shown), Text(""), Text("")]
    } else {
        [Text(primitive_type(base)), Key(base), Text("'")]
    };
    let own_string = is_string(base)
        && (is_atom(cx, key, Atom::Length)
            || array_index_of(key).is_some_and(|i| (i as usize) < object::str_len(base)));
    let found = if own_string {
        Some(0)
    } else {
        first_attrs_on_chain(rt, start, key)
    };
    let ([w0, w1, w2], k) = (what, Key(key));
    let msg = match found {
        Some(SET_TRAP) => return Err(crate::proxy::falsish(cx, "set", key)),
        Some(a) if a & attr::ACCESSOR != 0 => bounded_message(&[
            Text("Cannot set property "),
            k,
            Text(" of "),
            w0,
            w1,
            w2,
            Text(" which has only a getter"),
        ]),
        Some(a) if a & attr::WRITABLE == 0 && is_object(base) => bounded_message(&[
            Text("Cannot assign to read only property '"),
            k,
            Text("' of object '"),
            w0,
            w1,
            w2,
            Text("'"),
        ]),
        Some(a) if a & attr::WRITABLE == 0 => bounded_message(&[
            Text("Cannot assign to read only property '"),
            k,
            Text("' of "),
            w0,
            w1,
            w2,
        ]),
        // The `length` that ArraySetLength left: one past the element that it could not delete.
        Some(_) if is_array(base) && is_atom(cx, key, Atom::Length) => {
            let left = object::array_len(base).saturating_sub(1).to_string();
            bounded_message(&[
                Text("Cannot delete property '"),
                Text(&left),
                Text("' of "),
                w0,
            ])
        }
        _ if is_object(base) => bounded_message(&[
            Text("Cannot add property "),
            k,
            Text(", object is not extensible"),
        ]),
        _ => bounded_message(&[
            Text("Cannot create property '"),
            k,
            Text("' on "),
            w0,
            w1,
            w2,
        ]),
    };
    Err(throw_error(cx, ErrorKind::TypeError, &msg))
}

/// The attributes of the first property `key` on the chain from the object `o`, if any, for
/// an error message; runs no JS (a lazy `prototype` is not made: it is {w}). A proxy with a
/// data `set` trap gives [`SET_TRAP`] (`proxy::has_data_trap`, a GC point); one with none is
/// not asked: the walk goes on at its target, as the no-trap step does (a revoked proxy ends
/// it). Past [`MAX_PROXY_HOPS`] proxies (a cycle) it gives `None` (Codex PROXY1 P-2).
fn first_attrs_on_chain(rt: &Runtime, mut o: u64, key: u64) -> Option<i32> {
    let how = key::probe(key);
    let mut hops = 0;
    loop {
        while crate::proxy::is_proxy_kind(kind::cell_kind(o)) {
            hops += 1;
            if hops > MAX_PROXY_HOPS || crate::proxy::has_data_trap(rt, o, "set") {
                return (hops <= MAX_PROXY_HOPS).then_some(SET_TRAP);
            }
            o = crate::proxy::target(o);
            if !is_object(o) {
                // Revoked (null, or undefined for one with [[Construct]]).
                return None;
            }
        }
        if let Some(a) = own_attrs(rt, o, key, how)
            .or_else(|| props::own_get_with(rt, o, key, how).map(|(_, a)| a))
        {
            return Some(a);
        }
        o = object::proto_of(o);
        if o == NULL {
            return None;
        }
    }
}

/// `base[k] = v` for any key value (keyed store). An int32 index `>= 0` stores a dense array
/// element ([`array_store`]), a view element or a writable arguments element (its parameter
/// too while mapped, §10.4.4.4) without a string key (M4-P3 KEYED); else the key path.
pub(crate) fn set_keyed(cx: &mut Cx, base: u64, k: u64, v: u64, strict: bool) -> Res<()> {
    if let Some(i) = val(k).as_int32()
        && i >= 0
    {
        let kd = kind::cell_kind(base);
        if kd == kind::ARRAY.get() && array_store(cx.rt(), base, i as u32, v) {
            return Ok(());
        }
        // A view with itself as the receiver (§10.4.5.5): TypedArraySetElement, no key (as
        // `set_index`; a SharedArrayBuffer view is always cold in the keyed IC).
        if kind::is_view_kind(kd) {
            return crate::typed_array::set_element(cx, base, f64::from(i), v);
        }
        if elements::plain_elements_kind(kd) && plain_store(cx.rt(), base, i as u32, v) {
            return Ok(());
        }
        if kd == kind::ARGUMENTS.get() && arguments::set_element_value(cx.rt(), base, i as u32, v) {
            return Ok(());
        }
    }
    if base == UNDEFINED || base == NULL {
        return Err(crate::site_text::no_object_for_access(cx, base, k, true));
    }
    let key = to_property_key(cx, k)?;
    set(cx, base, key, v, strict)
}

/// [`set_keyed`] with `strict` for a rare place: by the key path only, so that `set_keyed` keeps
/// its few callers and stays in line in the keyed store.
#[cold]
#[inline(never)]
pub(crate) fn set_keyed_strict(cx: &mut Cx, base: u64, k: u64, v: u64) -> Res<()> {
    if base == UNDEFINED || base == NULL {
        return Err(crate::site_text::no_object_for_access(cx, base, k, true));
    }
    let key = to_property_key(cx, k)?;
    set(cx, base, key, v, true)
}

/// CreateDataPropertyOrThrow (§7.3.7) on an object: literals, `DefineNamedOwnProperty`,
/// `DefineKeyedOwnProperty`, `StaInArrayLiteral`, CopyDataProperties. The fast path takes a
/// new key on an extensible object and an existing configurable data property; everything
/// else (a routed kind always) goes through `[[DefineOwnProperty]]`, and a rejection throws a
/// TypeError. GC point.
pub(crate) fn define(cx: &mut Cx, o: u64, key: u64, v: u64) -> Res<()> {
    debug_assert!(is_object(o) && is_property_key(key));
    let rt = cx.rt();
    let key = intern_key(rt, key);
    let how = key::probe(key);
    if is_array(o)
        && let Some(i) = array_index_of(key)
    {
        // An existing dense element with no level is {w, e, c}; a new one needs an extensible
        // array ([`fast_element`]). A DICTIONARY array's `array_set` refuses an entry with other
        // attributes and a new index past a non-writable `length`: `[[DefineOwnProperty]]`
        // decides those.
        if fast_element(o, i) && object::array_set(rt, o, i, v) {
            return Ok(());
        }
        let exists = own_attrs(rt, o, key, how).is_some();
        return define_slow(cx, o, key, v, exists);
    }
    // An index key of a plain-elements object that has an elements cell (H18-Q3): its
    // element, or a new one when the property storage has no such key (one place per key).
    // Without a cell, a string index key takes the key path (OM-10), as in v0: the index test
    // is a call, and every named define would pay it (M5-P1 BENCH-SET, ci-v0).
    if elements::plain_elements_kind(kind::cell_kind(o))
        && object::has_elements_cell(o)
        && let Some(i) = array_index_of(key)
        && (object::element_get(o, i).is_some()
            || (is_extensible(o) && props::own_get_with(rt, o, key, how).is_none()))
        && object::element_set(rt, o, i, v)
    {
        return Ok(());
    }
    // A routed kind (ARGUMENTS, MODULE_NAMESPACE, a proxy) takes its `[[DefineOwnProperty]]`
    // hook; so does a view (a canonical numeric key is never stored, §10.4.5.3).
    if exotic::is_hooked(kind::cell_kind(o)) {
        return define_routed(cx, o, key, v);
    }
    let exotic = own_attrs(rt, o, key, how);
    let stored = props::own_get_with(rt, o, key, how);
    if exotic.is_none() {
        match stored {
            None if is_extensible(o) => {
                props::own_add(rt, o, key, v, attr::DEFAULT);
                return Ok(());
            }
            Some((_, a)) if a & attr::CONFIGURABLE != 0 && a & attr::ACCESSOR == 0 => {
                props::own_define(rt, o, key, v, attr::DEFAULT);
                return Ok(());
            }
            _ => {}
        }
    }
    let exists = exotic.is_some() || stored.is_some();
    define_slow(cx, o, key, v, exists)
}

/// [`define`] on a routed kind (out of line: the fast path above stays as it was). The
/// message of a rejection says whether the property existed; a proxy picks its text by trap
/// (V8; M5-P3 PROXY2, H31 PROXY2 list). GC point.
#[cold]
#[inline(never)]
fn define_routed(cx: &mut Cx, o: u64, key: u64, v: u64) -> Res<()> {
    if crate::proxy::is_proxy_kind(kind::cell_kind(o)) {
        // `proxy::define_by_trap`: the first proxy down the target chain whose handler has a
        // `defineProperty` trap answers, and a false result gets the trap text; with no trap
        // on the way, the first target that is not a proxy takes the define and gives its own
        // text ("Cannot define property k, object is not extensible"), as V8 does.
        return match crate::proxy::define_by_trap(cx, o, key, Desc::data(v, attr::DEFAULT))? {
            Ok(true) => Ok(()),
            Ok(false) => Err(crate::proxy::define_falsish(cx, key)),
            Err(target) => define(cx, target, key, v),
        };
    }
    let how = key::probe(key);
    let exists = own_attrs(cx.rt(), o, key, how).is_some()
        || props::own_get_with(cx.rt(), o, key, how).is_some();
    define_slow(cx, o, key, v, exists)
}

/// The `[[DefineOwnProperty]]` step of [`define`]; a rejection throws a TypeError that says
/// whether the property `exists`. GC point.
fn define_slow(cx: &mut Cx, o: u64, key: u64, v: u64, exists: bool) -> Res<()> {
    if define_own_property(cx, o, key, Desc::data(v, attr::DEFAULT))? {
        return Ok(());
    }
    Err(refused(cx, key, exists))
}

/// The TypeError of a `[[DefineOwnProperty]]` that gave false, for a property that `exists` or
/// for a new one of an object that is not extensible.
fn refused(cx: &mut Cx, key: u64, exists: bool) -> ep9_value::Throw {
    let msg = if exists {
        bounded_message(&[Text("Cannot redefine property: "), Key(key)])
    } else {
        bounded_message(&[
            Text("Cannot define property "),
            Key(key),
            Text(", object is not extensible"),
        ])
    };
    throw_error(cx, ErrorKind::TypeError, &msg)
}

/// The TypeError of DefinePropertyOrThrow (§7.3.8) of `key` of `o`, whose `[[DefineOwnProperty]]`
/// gave false. Runs no JS: a proxy counts as an object that has the property. GC point.
#[cold]
#[inline(never)]
pub(crate) fn define_refused(cx: &mut Cx, o: u64, key: u64) -> ep9_value::Throw {
    if kind::is_view(o) && array_index_of(key).is_some() {
        return throw_error(cx, ErrorKind::TypeError, "Invalid typed array index");
    }
    let how = key::probe(key);
    let exists = crate::proxy::is_proxy(o)
        || own_attrs(cx.rt(), o, key, how).is_some()
        || props::own_get_with(cx.rt(), o, key, how).is_some();
    refused(cx, key, exists)
}

/// Keyed define (CreateDataPropertyOrThrow) for any key value.
pub(crate) fn define_keyed(cx: &mut Cx, o: u64, k: u64, v: u64) -> Res<()> {
    if is_array(o)
        && let Some(i) = val(k).as_int32()
        && i >= 0
        && fast_element(o, i as u32)
        && object::array_set(cx.rt(), o, i as u32, v)
    {
        return Ok(());
    }
    if elements::plain_elements_kind(kind::cell_kind(o))
        && let Some(i) = val(k).as_int32()
        && i >= 0
        && plain_define(cx.rt(), o, i as u32, v)
    {
        return Ok(());
    }
    let key = to_property_key(cx, k)?;
    define(cx, o, key, v)
}

/// `delete base[k]` (§13.5.1.2, then `[[Delete]]` §10.1.10). Returns the boolean result.
pub(crate) fn delete(cx: &mut Cx, base: u64, k: u64, strict: bool) -> Res<bool> {
    if base == UNDEFINED || base == NULL {
        return Err(throw_error(
            cx,
            ErrorKind::TypeError,
            "Cannot convert undefined or null to object",
        ));
    }
    let key = to_property_key(cx, k)?;
    if !is_object(base) {
        // `ToObject(base).[[Delete]](key)`: the new wrapper's own properties are a String's
        // indices below its length (§10.4.3.5 StringGetOwnProperty) and `length` (§10.4.3.4
        // StringCreate step 9), and they are not configurable (false; strict code throws).
        // Any other key is not an own property of the wrapper (true).
        let own_string = is_string(base)
            && (is_atom(cx, key, Atom::Length)
                || array_index_of(key).is_some_and(|i| (i as usize) < object::str_len(base)));
        return if own_string {
            deny(cx, base, key, strict)
        } else {
            Ok(true)
        };
    }
    if internal_delete(cx, base, key)? {
        Ok(true)
    } else {
        deny(cx, base, key, strict)
    }
}

/// `o.[[Delete]](key)` (§10.1.10, or a routed kind's hook) on the object `o`. GC point.
pub(crate) fn internal_delete(cx: &mut Cx, o: u64, key: u64) -> Res<bool> {
    match exotic::delete(cx, o, key) {
        Some(r) => r,
        None => Ok(ordinary_delete(cx.rt(), o, key)),
    }
}

/// OrdinaryDelete (§10.1.10.1) of the property key `key` on the object `o`, past the
/// `[[Delete]]` hook of `o`: false for a non-configurable own property. GC point (a
/// dictionary move).
pub(crate) fn ordinary_delete(rt: &Runtime, o: u64, key: u64) -> bool {
    let how = key::probe(key);
    if is_dict_array(o)
        && let Some(i) = array_index_of(key)
    {
        // An entry of a DICTIONARY array (M5-P2 ELEM2): a non-configurable one stays.
        return dict_delete(rt, o, i);
    }
    if is_array(o)
        && let Some(i) = array_index_of(key)
        && object::array_get(o, i).is_some()
    {
        // v0: a dense array keeps a hole; a SEALED or FROZEN one keeps the element (M7-P3
        // ELEMKINDS: `array_set` refuses, false).
        return object::array_set(rt, o, i, crate::frame::HOLE);
    }
    if elements::plain_elements_kind(kind::cell_kind(o))
        && let Some(i) = array_index_of(key)
        && object::element_get(o, i).is_some()
    {
        // An element is {w, e, c}: it becomes a hole.
        object::element_set(rt, o, i, crate::frame::HOLE);
        return true;
    }
    if let Some(a) = exotic::own_attrs(rt, o, key, how) {
        // Array `length`, a constructor's lazy `prototype` and String wrapper properties are
        // not configurable; elements were handled above.
        debug_assert!(a & attr::CONFIGURABLE == 0);
        return false;
    }
    match props::own_get_with(rt, o, key, how) {
        Some((_, a)) if a & attr::CONFIGURABLE == 0 => false,
        Some(_) => {
            object::own_delete(rt, o, key);
            true
        }
        None => true,
    }
}

/// A false `[[Delete]]` of `o` (§13.5.1.2 step 5.d: `delete` in strict code throws when
/// `[[Delete]]` gives false): false in sloppy code, the TypeError of [`delete_failed`] in
/// strict code, whose text names the proxy trap that said false (V8: the trap step throws),
/// or the key and "of object". `Cx::delete_property_or_throw` (DeletePropertyOrThrow) takes
/// this path too; `Reflect.deleteProperty` returns the false. GC point.
fn deny(cx: &mut Cx, o: u64, key: u64, strict: bool) -> Res<bool> {
    if !strict {
        return Ok(false);
    }
    if is_object(o) && crate::guard::is_guarded(o) {
        return match crate::guard::refused(cx, o, key, crate::guard::Refused::Delete) {
            Some(t) => Err(t),
            None => Ok(false),
        };
    }
    Err(delete_failed(cx, o, key))
}

/// HasProperty (§7.3.12) for the `in` operator: `k in o`.
pub(crate) fn has(cx: &mut Cx, o: u64, k: u64) -> Res<bool> {
    if !is_object(o) {
        return Err(crate::site_text::no_object_for_in(cx, k, o));
    }
    // An int32 index `>= 0` needs no string key (M4-P3 KEYED): [`try_has_index`] answers an
    // element, a String wrapper index and a missing index, and asks a routed kind with the
    // key (an arguments element answers first).
    if let Some(i) = val(k).as_int32()
        && i >= 0
    {
        if kind::cell_kind(o) == kind::ARGUMENTS.get()
            && arguments::element_value(o, i as u32).is_some()
        {
            return Ok(true);
        }
        return try_has_index(cx, o, i as u64);
    }
    let key = to_property_key(cx, k)?;
    try_has_property(cx, o, key)
}

/// HasProperty(O, P) (§7.3.12, OrdinaryHasProperty along the chain) for a property key, for
/// a chain with no proxy (a debug assert at each object; [`try_has_property`] takes one).
/// Runs no JS and allocates nothing.
// V9-A21 keeps the ordinary form; since `Cx::has_index` asks [`try_has_index`] (M4-P4 fixer
// B, Codex PROXY1 P-3) only the tests call it.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn has_property(cx: &Cx, o: u64, key: u64) -> bool {
    debug_assert!(is_object(o) && is_property_key(key));
    let how = key::probe(key);
    let mut cur = o;
    loop {
        // A view answers a canonical numeric key itself (§10.4.5.2): no walk.
        if kind::is_view(cur)
            && let Some(b) = crate::typed_array::has(cx.rt(), cur, key)
        {
            return b;
        }
        if has_own_with(cx.rt(), cur, key, how) {
            return true;
        }
        let p = object::proto_of(cur);
        if p == NULL {
            return false;
        }
        cur = p;
    }
}

/// HasProperty(O, P) (§7.3.12) for any object: OrdinaryHasProperty along the chain until a
/// proxy, whose `[[HasProperty]]` (`proxy.rs`) answers for itself and the rest of the
/// chain. GC point (a proxy may run JS from PROXY2 on); a chain with no proxy allocates
/// nothing.
pub(crate) fn try_has_property(cx: &mut Cx, o: u64, key: u64) -> Res<bool> {
    debug_assert!(is_object(o) && is_property_key(key));
    let how = key::probe(key);
    let mut cur = o;
    loop {
        let k = kind::cell_kind(cur);
        if is_proxy_or_view(k) {
            if crate::proxy::is_proxy_kind(k) {
                // GC point: `key` lives in a Rust local.
                return crate::proxy::has_property(cx, cur, key);
            }
            // A view answers a canonical numeric key itself (§10.4.5.2): no walk.
            if let Some(b) = crate::typed_array::has(cx.rt(), cur, key) {
                return Ok(b);
            }
        }
        if has_own_with(cx.rt(), cur, key, how) {
            return Ok(true);
        }
        let p = object::proto_of(cur);
        if p == NULL {
            return Ok(false);
        }
        cur = p;
    }
}

/// HasOwnProperty(O, P) (§7.3.13): `[[GetOwnProperty]]` is not undefined, for an object that
/// is not a proxy (a debug assert; [`try_has_own_property`] takes one). Allocates nothing.
pub(crate) fn has_own_property(cx: &Cx, o: u64, key: u64) -> bool {
    debug_assert!(is_object(o) && is_property_key(key));
    has_own_with(cx.rt(), o, key, key::probe(key))
}

/// HasOwnProperty(O, P) (§7.3.13) for any object. ARGUMENTS and MODULE_NAMESPACE ask their
/// `[[GetOwnProperty]]` hook (a namespace binding in its TDZ throws, §10.4.6.5); a proxy its
/// `[[GetOwnProperty]]` (`exotic::try_own_attrs`). GC point for a routed kind only.
pub(crate) fn try_has_own_property(cx: &mut Cx, o: u64, key: u64) -> Res<bool> {
    debug_assert!(is_object(o) && is_property_key(key));
    let k = kind::cell_kind(o);
    if crate::proxy::is_proxy_kind(k) {
        return Ok(exotic::try_own_attrs(cx, o, key, key::probe(key))?.is_some());
    }
    if exotic::is_routed(k) {
        return Ok(get_own_property(cx, o, key)?.is_some());
    }
    Ok(has_own_property(cx, o, key))
}

/// True for the proxy kinds (27, 28) and the view kinds (29-40): one compare on adjacent ids,
/// so the `[[HasProperty]]` walks test views at no cost over the proxy test.
#[inline(always)]
fn is_proxy_or_view(k: u8) -> bool {
    const _: () = assert!(kind::PROXY_CALLABLE.get() + 1 == kind::INT8_VIEW.get());
    k.wrapping_sub(kind::PROXY.get()) <= kind::FLOAT64_VIEW.get() - kind::PROXY.get()
}

fn has_own_with(rt: &Runtime, o: u64, key: u64, how: Probe) -> bool {
    debug_assert!(
        !crate::proxy::is_proxy_kind(kind::cell_kind(o)),
        "the ordinary HasProperty met a proxy: use try_has_property"
    );
    props::own_get_with(rt, o, key, how).is_some() || own_attrs(rt, o, key, how).is_some()
}

/// InstanceofOperator(V, target) (§13.10.2) for `v instanceof f`:
///
/// ```text
/// f not an object ───────────────────────────────> TypeError
/// h = GetMethod(f, @@hasInstance)
///   h is %Function.prototype%[@@hasInstance] ────> OrdinaryHasInstance(f, v), no call
///   h is another function ───────────────────────> ToBoolean(Call(h, f, « v »))
///   h undefined/null: f not callable ────────────> TypeError
///                     else ──────────────────────> OrdinaryHasInstance(f, v)
/// ```
///
/// OrdinaryHasInstance of a bound function is InstanceofOperator(v, its target); the loop
/// takes that step in place, so a long bound chain costs no native stack (W4-BLTA-BOUND).
/// GC point (the `@@hasInstance` getter and handler run JS): `v` and `f` live in Rust locals.
pub(crate) fn instance_of(cx: &mut Cx, v: u64, f: u64) -> Res<bool> {
    // The InstanceOf IC (M4-P3 IC2, `instance_ic.rs`): the site, read before any JS runs;
    // the case of `f` is recorded once the generic answer is known.
    let site = crate::instance_ic::site(cx);
    let r = instance_of_generic(cx, v, f);
    if r.is_ok()
        && let Some((vector, slot)) = site
    {
        // GC point: `f` lives in a Rust local.
        crate::instance_ic::record(cx.rt(), vector, slot, f);
    }
    r
}

/// InstanceofOperator(v, f) without the IC: the loop of [`instance_of`].
fn instance_of_generic(cx: &mut Cx, v: u64, f: u64) -> Res<bool> {
    let mut f = f;
    loop {
        // 1. If target is not an Object, throw a TypeError exception.
        if !is_object(f) {
            return Err(throw_error(
                cx,
                ErrorKind::TypeError,
                "Right-hand side of 'instanceof' is not an object",
            ));
        }
        // 2. Let instOfHandler be ? GetMethod(target, @@hasInstance).
        let key = symbol::well_known(cx.rt(), symbol::WellKnownSymbol::HasInstance);
        let h = get(cx, f, key)?;
        if h != UNDEFINED && h != NULL {
            if !is_callable(h) {
                let msg = format!("{} is not a function", describe(h));
                return Err(throw_error(cx, ErrorKind::TypeError, &msg));
            }
            // 3. Return ToBoolean(? Call(instOfHandler, target, « V »)). The intrinsic
            //    handler is OrdinaryHasInstance(this value, V): run it here.
            if !is_has_instance_intrinsic(cx.rt(), h) {
                let r = crate::call::call_function(cx, h, f, &[v])?;
                return Ok(crate::conv::to_boolean(r));
            }
            // OrdinaryHasInstance step 1: a non-callable C gives false.
            if !is_callable(f) {
                return Ok(false);
            }
        } else if !is_callable(f) {
            // 4. If IsCallable(target) is false, throw a TypeError exception.
            return Err(throw_error(
                cx,
                ErrorKind::TypeError,
                "Right-hand side of 'instanceof' is not callable",
            ));
        }
        // 5. Return ? OrdinaryHasInstance(target, V). Step 2: a bound function gives
        //    InstanceofOperator(V, [[BoundTargetFunction]]): the next round of the loop.
        if is_bound(f) {
            f = bound::target(f);
            continue;
        }
        return ordinary_has_instance_of_function(cx, f, v);
    }
}

/// OrdinaryHasInstance(C, O) (§7.3.21) for `Function.prototype[@@hasInstance]`
/// (`natives.rs`): false for a non-callable `c`; InstanceofOperator(O, target) for a bound
/// `c`; else the prototype chain walk. GC point: `c` and `o` live in Rust locals.
pub(crate) fn ordinary_has_instance(cx: &mut Cx, c: u64, o: u64) -> Res<bool> {
    // 1. If IsCallable(C) is false, return false.
    if !is_callable(c) {
        return Ok(false);
    }
    // 2. If C has a [[BoundTargetFunction]], return ? InstanceofOperator(O, BC).
    if is_bound(c) {
        return instance_of(cx, o, bound::target(c));
    }
    ordinary_has_instance_of_function(cx, c, o)
}

/// OrdinaryHasInstance(C, O) steps 3-7 for a callable `c` that is not bound.
fn ordinary_has_instance_of_function(cx: &mut Cx, c: u64, o: u64) -> Res<bool> {
    debug_assert!(is_callable(c) && !is_bound(c));
    // 3. If O is not an Object, return false.
    if !is_object(o) {
        return Ok(false);
    }
    // 4. Let P be ? Get(C, "prototype").
    let key = cx.rt().atom(Atom::Prototype);
    let proto = get(cx, c, key)?;
    // 5. If P is not an Object, throw a TypeError exception.
    if !is_object(proto) {
        let shown = crate::site_text::shown(cx, proto);
        let msg = format!("Function has non-object prototype '{shown}' in instanceof check");
        return Err(throw_error(cx, ErrorKind::TypeError, &msg));
    }
    // 6. Repeat: O = ? O.[[GetPrototypeOf]](); null gives false, P gives true. GC point (a
    //    proxy on the chain, the interrupt poll): `proto` lives in a Rust local. A proxy may
    //    make the chain a cycle, so the walk is bounded ([`prototype_walk_step`]).
    let mut hops = 0;
    let mut o = prototype_walk_step(cx, o, &mut hops)?;
    while o != NULL {
        if o == proto {
            return Ok(true);
        }
        o = prototype_walk_step(cx, o, &mut hops)?;
    }
    Ok(false)
}

/// The most proxies one prototype-chain walk passes: V8's `JSProxy::kMaxIterationLimit`
/// (100 × 1024), past which V8's `PrototypeIterator` throws the RangeError "Maximum call
/// stack size exceeded" (node v24.22.1 gives it for `a instanceof C`, `isPrototypeOf` and
/// `__lookupGetter__` when `a`'s prototype is a proxy of `a`). Only a proxy can close a
/// cycle: OrdinarySetPrototypeOf refuses one through ordinary objects and stops its check at
/// a proxy (§10.1.2.1 step 8.c.i), so an ordinary chain of any length is never cut.
pub(crate) const MAX_PROXY_HOPS: u32 = 100 * 1024;

/// One step of a walk up the prototype chain (instanceof, for-in, and through
/// `Cx::prototype_walk_step` the builtins `isPrototypeOf`, `__lookupGetter__` and
/// `__lookupSetter__`; M4-P4 fixer B, Codex PROXY1 P-2, R-VM-P4-2): one interrupt budget unit
/// and a poll when it runs out (the walk has no back edge, M2-P2-POLL), then
/// `o.[[GetPrototypeOf]]()`. `hops` counts the proxies the walk has asked; past
/// [`MAX_PROXY_HOPS`] the step throws the RangeError "Maximum call stack size exceeded"
/// instead. The caller starts `hops` at 0. GC point (a proxy, the poll).
///
/// The hot part is inlined: the budget unit and, for an ordinary object, its shape's
/// prototype; the proxy part is a cold call (M4-P4 verifier B V-B1: the walk had cost about
/// 22 more instructions per step than before fixer B). The instanceof cache's hit walk takes
/// 8 units per full group of 8 steps (none for its last 1 to 8) and leaves the poll to this walk.
#[inline]
pub(crate) fn prototype_walk_step(cx: &mut Cx, o: u64, hops: &mut u32) -> Res<u64> {
    cx.budget -= 1;
    if cx.budget <= 0 && crate::interp::slow::interrupt(cx, core::ptr::null_mut()) == 0 {
        return Err(ep9_value::Throw);
    }
    if !crate::proxy::is_proxy_kind(kind::cell_kind(o)) {
        return Ok(object::proto_of(o));
    }
    proxy_walk_step(cx, o, hops)
}

/// The proxy part of [`prototype_walk_step`]: counts the hop, then the proxy's
/// `[[GetPrototypeOf]]` (`proxy::get_prototype_of`). GC point.
#[cold]
#[inline(never)]
fn proxy_walk_step(cx: &mut Cx, o: u64, hops: &mut u32) -> Res<u64> {
    *hops += 1;
    if *hops > MAX_PROXY_HOPS {
        return stack_overflow(cx);
    }
    crate::proxy::get_prototype_of(cx, o)
}

/// Whether `h` is `%Function.prototype%[@@hasInstance]` (VM builtin 0.30). Allocates nothing.
fn is_has_instance_intrinsic(rt: &Runtime, h: u64) -> bool {
    let id = crate::builtins::BuiltinId::new(
        crate::natives::VM_BLOCK,
        crate::natives::vm::FUNCTION_HAS_INSTANCE,
    );
    crate::builtins::existing_function(rt, id) == Some(h)
}

/// The keys a `for-in` loop visits (§14.7.5.9 EnumerateObjectProperties, v0: own and inherited
/// enumerable string keys, array and String wrapper indices first, no duplicates; symbols are
/// skipped), as a new array. A routed kind lists its keys through `[[OwnPropertyKeys]]` and
/// [`for_in_attrs`] (a proxy's key is a candidate; [`for_in_has`] filters it). GC point.
pub(crate) fn for_in_keys(cx: &mut Cx, o: u64) -> Res<u64> {
    let rt = cx.rt();
    let keys = object::new_array(rt, 0);
    if !is_object(o) {
        if is_string(o) {
            for i in 0..object::str_len(o) {
                let s = crate::conv::number_string(cx, i as f64);
                object::array_set(rt, keys, i as u32, s);
            }
        }
        return Ok(keys);
    }
    // EnumerateObjectProperties (§14.7.5.9): each object's own keys in [[OwnPropertyKeys]]
    // order (§10.1.11: array indices ascending, then strings in creation order), then the
    // prototype's. A key seen before, enumerable or not, is skipped later ([`ForInSeen`]).
    // GC: the seen lists hold only indices, key atoms of property storage (reachable from
    // `o`) and the `length` atom (a runtime root); a new index string goes into `keys` (a Rust
    // local, so a root) at once. A routed kind's keys come from its key array (`own`), and
    // each such array goes into `kept` (a Rust local, so a root) until the loop ends. From
    // the first routed hop on, `kept` also holds every seen string key (an enumerable
    // one is in `keys`): a proxy trap runs JS that may delete a property whose key was seen
    // and then collect, and the atom table is weak (PROXY2).
    let mut seen = ForInSeen::default();
    let mut kept = UNDEFINED;
    let mut hops = 0;
    let mut cur = o;
    // An Array was `cur`: its `length`, which is no entry of its property store, is not enumerable
    // and hides an inherited one.
    let mut hides_length = false;
    let mut index_keys: Vec<(u32, bool)> = Vec::new();
    let mut string_keys: Vec<(u64, bool)> = Vec::new();
    loop {
        // (index, enumerable) and (key, enumerable): empty here, drained below (PREALLOC K13).
        // The key array of a routed kind, kept live until its keys are pushed below.
        let mut own = UNDEFINED;
        let mut is_proxy = false;
        if exotic::is_hooked(kind::cell_kind(cur)) {
            // A proxy's keys stay in the order that its `ownKeys` trap gave, indices too.
            is_proxy = crate::proxy::is_proxy(cur);
            // A routed kind (ARGUMENTS, MODULE_NAMESPACE, a proxy) or a view: its
            // `[[OwnPropertyKeys]]` and, but for a proxy, `[[GetOwnProperty]]`
            // ([`for_in_attrs`]). GC points.
            if kept == UNDEFINED {
                // Before the first hook runs (no JS has run yet, so every seen string key
                // is still in some object's storage): root both lists. A trap
                // may delete those properties and collect, and the atom table is weak.
                kept = object::new_array(cx.rt(), 0);
                for (i, &k) in seen.atoms.iter().chain(&seen.other).enumerate() {
                    object::array_set(cx.rt(), kept, i as u32, k);
                }
            }
            own = try_own_property_keys(cx, cur)?;
            let n = object::array_len(kept);
            object::array_set(cx.rt(), kept, n, own);
            for j in 0..object::array_len(own) {
                let Some(k) = object::array_get(own, j) else {
                    continue;
                };
                if is_symbol_key(k) {
                    continue;
                }
                let Some(a) = for_in_attrs(cx, cur, k)? else {
                    continue;
                };
                let enumerable = a & attr::ENUMERABLE != 0;
                match array_index_of(k) {
                    Some(n) if !is_proxy => index_keys.push((n, enumerable)),
                    _ => string_keys.push((k, enumerable)),
                }
            }
        } else {
            if let Some(d) = elements::dict_of(cur) {
                // A DICTIONARY array's entries keep their own enumerable bits (M5-P2 ELEM2).
                index_keys.extend(
                    elements::dict_entries(d)
                        .into_iter()
                        .map(|(i, a)| (i, a & attr::ENUMERABLE != 0)),
                );
            } else if is_array(cur) || elements::plain_elements_kind(kind::cell_kind(cur)) {
                index_keys.extend(object::element_indices(cur).map(|i| (i, true)));
            }
            // A String wrapper (§10.4.3.3): its indices come first, and its `length` (not
            // enumerable) first among the strings, so it hides an inherited `length`.
            if let Some(s) = wrapper::wrapper_value(cur).filter(|&p| is_string(p)) {
                index_keys.extend((0..object::str_len(s) as u32).map(|i| (i, true)));
                string_keys.push((rt.atom(Atom::Length), false));
            }
            string_keys.reserve(object::own_count(cur) + 1);
            for i in 0..object::own_count(cur) {
                let (k, _, a) = object::own_entry(cur, i);
                if is_symbol_key(k) {
                    continue;
                }
                let enumerable = a & attr::ENUMERABLE != 0;
                match array_index_of(k) {
                    Some(n) => index_keys.push((n, enumerable)),
                    None => string_keys.push((k, enumerable)),
                }
            }
            // The `prototype` of a function that has no property entry yet.
            if let Some(k) = exotic::lazy_prototype_key(rt, cur) {
                string_keys.push((k, false));
            }
        }
        index_keys.sort_by_key(|&(n, _)| n);
        // The seen test of this hop (earlier indices; unique, unseen string keys: `fresh`).
        seen.is_mixed = is_proxy;
        let is_long = seen.begin_hop(cur, string_keys.len(), index_keys.len())
            && seen.needs_sets(&index_keys, &string_keys);
        if is_long || is_proxy {
            // (by value: so nothing but the loops below holds the address of the lists)
            let lists = (
                std::mem::take(&mut seen),
                std::mem::take(&mut index_keys),
                std::mem::take(&mut string_keys),
            );
            seen = for_in_long_hop(cx, (keys, kept), lists, is_long, hides_length);
        }
        for (n, enumerable) in index_keys.drain(..) {
            if !seen.add_index(n, enumerable) {
                continue;
            }
            if enumerable {
                let s = crate::conv::number_string(cx, f64::from(n));
                let len = object::array_len(keys);
                object::array_set(cx.rt(), keys, len, s);
            }
        }
        for (k, enumerable) in string_keys.drain(..) {
            if !seen.add_string(k, enumerable) {
                continue;
            }
            if enumerable {
                if hides_length && k == cx.rt().atom(Atom::Length) {
                    continue;
                }
                let len = object::array_len(keys);
                object::array_set(cx.rt(), keys, len, k);
            } else if kept != UNDEFINED {
                // A key seen after a routed hop: a later trap may delete its property.
                let n = object::array_len(kept);
                object::array_set(cx.rt(), kept, n, k);
            }
        }
        std::hint::black_box(own);
        hides_length |= is_array(cur);
        // GC point (a proxy's [[GetPrototypeOf]], the poll). V8's walk ([`for_in_step`]) ends
        // after the first proxy unless `o` is one; a proxy `o` may make the chain a cycle, so
        // the step is bounded and `kept` holds at most one key array per hop up to the bound.
        let p = for_in_step(cx, o, cur, &mut hops)?;
        if p == NULL {
            break;
        }
        cur = p;
    }
    std::hint::black_box(kept);
    Ok(keys)
}

/// The seen keys, and the index keys and string keys of a hop, each with its enumerable bit.
type HopLists = (ForInSeen, Vec<(u32, bool)>, Vec<(u64, bool)>);

/// The hop of [`for_in_keys`] for a proxy, whose index keys are among the string keys in the order
/// of its trap, and for lists that would take many compares (`is_long`): with the hash sets of
/// [`ForInSeen`].
/// `lists` = the seen keys and this hop's index and string keys; the seen keys come back. `keys` and
/// `kept` as there. GC point: the caller holds both arrays, and what the lists name (its GC note).
#[cold]
#[inline(never)]
fn for_in_long_hop(
    cx: &mut Cx,
    (keys, kept): (u64, u64),
    (mut seen, index_keys, string_keys): HopLists,
    is_long: bool,
    hides_length: bool,
) -> ForInSeen {
    if is_long {
        seen.make_sets();
    }
    let rt = cx.rt();
    let list = |k: u64| object::array_set(rt, keys, object::array_len(keys), k);
    for (n, enumerable) in index_keys {
        if seen.add_index_to_sets(n, enumerable) && enumerable {
            list(crate::conv::number_string(cx, f64::from(n)));
        }
    }
    for (k, enumerable) in string_keys {
        let is_new = match array_index_of(k) {
            Some(n) => seen.add_index_to_sets(n, enumerable),
            None => seen.add_string_to_sets(k, enumerable),
        };
        if !is_new {
            continue;
        }
        if enumerable {
            if !(hides_length && k == rt.atom(Atom::Length)) {
                list(k);
            }
        } else if kept != UNDEFINED {
            object::array_set(rt, kept, object::array_len(kept), k);
        }
    }
    seen
}

// ---- the for-in key cache (FOR-IN-KEYS) ----------------------------------------------------

/// log2 of the entries of a [`ForInCache`].
const FOR_IN_BITS: u32 = 6;

/// The for-in key cache of an isolate: the key array of a receiver shape S, made by the first
/// loop over an object of S and given to every later one until a collection.
///
/// ```text
///  ForInEnumerate(o) --> entry of S = shape_of(o)
///      S, and the validity cell of S's prototype valid, and o has no elements cell
///          HIT  --> its key array   [k0, .., kn-1, S]      every key is an own key of S
///                                   [k0, .., kn-1, S, C]   some prototype has an enumerable
///                                                          key; C is that validity cell
///          MISS --> C --> for_in_keys (the spec) --> for_in_note: may S have an entry, and is C
///                         valid still? then it is that array with S, or S and C, after its last key
///  ForInPrepare(keys) --> the last element is the cache type (S or C), count = n; no S: keys
///  ForInNext(o, i)    --> type S: shape_of(o) == S            \
///                         type C: shape_of(o) == S, C valid   / ki, with no lookup
///                         else for_in_has(o, ki)
///  every GC (a weak source) --> every entry empty
/// ```
///
/// **Which shape has an entry** ([`for_in_note`]): a fast shape, not of a prototype, of the
/// kind OBJECT, while the object has no elements cell, and each object on the prototype chain
/// is of the kind OBJECT with no elements cell. Then the for-in keys are the enumerable string
/// keys of S, then those of each prototype that no object before it has (enumerable or not).
///
/// **Why an entry is right while it lives.** The keys and attributes of a fast shape never
/// change. The validity cell of S's prototype guards the chain (`validity.rs`): a key or an
/// element that appears or goes away, an attribute (such as enumerable) or a prototype that
/// changes on any object of it clears the cell. A Proxy, a typed array and each other kind with
/// keys of its own is not of the kind OBJECT, so no chain with one has an entry. The elements cell
/// is tested at each loop. The ShapeId names S until a collection frees S, and every
/// collection empties the table before its sweep, so the table needs no root.
///
/// **Why the cell is older than the walk.** A trap of a Proxy on the chain runs script in the walk,
/// and it may take that Proxy out: then the chain looks plain after the walk, but the keys are
/// those of the chain before. That change clears a cell that was there before the walk.
///
/// **Why ForInNext may skip the lookup.** `for_in_has` asks if the receiver still has the key
/// (the body may delete it). While its shape is S, it has each key of S. A key of a prototype is
/// there while C is valid too: a delete on the chain, or another prototype, clears C.
///
/// No script sees a key array, so all loops over S may read the same one. The array of a
/// loop that runs is in its registers, so a collection that empties the entry keeps the array.
pub(crate) struct ForInCache(std::rc::Rc<ForInTable>);

struct ForInTable {
    entries: [ForInEntry; 1 << FOR_IN_BITS],
    /// True if an entry was made since the last collection.
    used: std::cell::Cell<bool>,
}

/// An entry: S (0: empty), the validity cell of its prototype and its key array.
#[derive(Default)]
struct ForInEntry {
    shape: std::cell::Cell<u64>,
    chain: std::cell::Cell<u64>,
    keys: std::cell::Cell<u64>,
    /// The index after the key that [`for_in_listed`] found last.
    next: std::cell::Cell<u32>,
}

impl ForInCache {
    /// The empty cache of a new isolate; its weak source empties it at every collection.
    pub(crate) fn new(heap: &ep9_heap::Heap) -> ForInCache {
        let table = std::rc::Rc::new(ForInTable {
            entries: [const {
                ForInEntry {
                    shape: std::cell::Cell::new(0),
                    chain: std::cell::Cell::new(0),
                    keys: std::cell::Cell::new(0),
                    next: std::cell::Cell::new(0),
                }
            }; 1 << FOR_IN_BITS],
            used: std::cell::Cell::new(false),
        });
        let t = std::rc::Rc::clone(&table);
        heap.add_weak_source(move |_| {
            if t.used.replace(false) {
                t.entries.iter().for_each(|e| e.shape.set(0));
            }
        });
        ForInCache(table)
    }

    #[inline]
    fn entry(&self, shape: u64) -> &ForInEntry {
        // ShapeIds are 64-byte aligned offsets.
        let h = (shape as u32 >> 6).wrapping_mul(0x9E37_79B1) >> (32 - FOR_IN_BITS);
        &self.0.entries[h as usize]
    }

    /// The entries in use (tests).
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        let entries = self.0.entries.iter();
        entries.filter(|e| e.shape.get() != 0).count()
    }
}

/// The key array that [`for_in_enumerate`] gives for `o` with no walk. Not a GC point.
#[inline(always)]
pub(crate) fn for_in_cached(rt: &Runtime, o: u64) -> Option<u64> {
    if !kind::is_object(o)
        || kind::cell_kind(o) != kind::OBJECT.get()
        || object::has_elements_cell(o)
        || !crate::call::human_fast_paths(rt)
    {
        return None;
    }
    let s = shape::shape_of(o);
    let e = rt.for_in_cache.entry(s);
    let hit = e.shape.get() == s && crate::validity::valid_cell(e.chain.get());
    hit.then(|| e.keys.get())
}

/// `ForInEnumerate`: [`for_in_keys`] through the key cache ([`ForInCache`]). GC point.
pub(crate) fn for_in_enumerate(cx: &mut Cx, o: u64) -> Res<u64> {
    let plain = kind::is_object(o)
        && kind::cell_kind(o) == kind::OBJECT.get()
        && !object::has_elements_cell(o)
        && crate::call::human_fast_paths(cx.rt());
    if !plain {
        return for_in_keys(cx, o);
    }
    let s = shape::shape_of(o);
    let e = cx.rt().for_in_cache.entry(s);
    if e.shape.get() == s && crate::validity::valid_cell(e.chain.get()) {
        crate::call::fast_hit!(33);
        return Ok(e.keys.get());
    }
    for_in_miss(cx, o, s)
}

/// [`for_in_enumerate`] of `o` with the shape `s` and no entry: the walk, then maybe the entry.
/// Not inline, so a hit saves no register for it. GC point.
#[inline(never)]
fn for_in_miss(cx: &mut Cx, o: u64, s: u64) -> Res<u64> {
    // The cell first: a trap in the walk may change the chain ([`ForInCache`]). GC point; the cell
    // lives in a Rust local.
    let chain = if shape::is_dictionary(s) || shape::is_prototype_object(o) {
        None
    } else {
        crate::validity::cell_for(cx.rt(), shape::proto(s))
    };
    let keys = for_in_keys(cx, o)?;
    if let Some(chain) = chain {
        for_in_note(cx.rt(), o, s, chain, keys);
    }
    Ok(keys)
}

/// After the walk of [`for_in_miss`]: `keys` are the for-in keys of `o`. Before the walk its
/// shape was `s` (fast, not of a prototype), and `chain` was the valid cell of the prototype of `s`.
/// Makes the entry of `s` if both still hold and `s` may have one ([`ForInCache`]). GC point.
fn for_in_note(rt: &Runtime, o: u64, s: u64, chain: u64, keys: u64) {
    if shape::shape_of(o) != s || !crate::validity::valid_cell(chain) {
        return;
    }
    let mut p = shape::proto(s);
    // Some prototype has an enumerable string key (it may be a key of the loop).
    let mut inherits = false;
    while p != NULL {
        if kind::cell_kind(p) != kind::OBJECT.get() || object::has_elements_cell(p) {
            return;
        }
        inherits = inherits
            || (0..object::own_count(p)).any(|i| {
                let (k, _, a) = object::own_entry(p, i);
                a & attr::ENUMERABLE != 0 && !is_symbol_key(k)
            });
        p = object::proto_of(p);
    }
    // `for_in_key` reads PACKED_ELEMENTS only, and the shape makes an empty array that.
    let kind = elements::join(elements::kind_of(keys), elements::kind::PACKED_ELEMENTS);
    if kind != elements::kind::PACKED_ELEMENTS {
        return;
    }
    // GC point (a larger store): `chain` lives in a Rust local.
    object::array_set(rt, keys, object::array_len(keys), s);
    if inherits {
        object::array_set(rt, keys, object::array_len(keys), chain);
    }
    debug_assert_eq!(elements::kind_of(keys), kind, "a packed key array");
    let cache = &rt.for_in_cache;
    let e = cache.entry(s);
    e.shape.set(s);
    e.chain.set(chain);
    e.keys.set(keys);
    e.next.set(0);
    cache.0.used.set(true);
}

/// True if `k` is the key that a loop over an object of the shape of `o` reads now: the entry of
/// that shape ([`ForInCache`]) holds, and `k` is its first key or the key after the last one found
/// here. Each key of an entry that holds is on the chain of `o`. False says nothing (two loops over
/// one shape at the same time, for example): the caller looks the key up. Not a GC point.
#[inline]
fn for_in_listed(rt: &Runtime, o: u64, k: u64) -> bool {
    let s = shape::shape_of(o);
    let e = rt.for_in_cache.entry(s);
    if e.shape.get() != s || !crate::validity::valid_cell(e.chain.get()) {
        return false;
    }
    let keys = e.keys.get();
    let len = object::array_len_dense(keys);
    for i in [e.next.get(), 0] {
        // (a cell after the last key is no key, so it is not `k`)
        if i < len && for_in_key(keys, i) == Some(k) {
            e.next.set(i + 1);
            return true;
        }
    }
    false
}

/// `ForInPrepare` of the key array `keys` with the length `n`: its cache type and its key count.
/// The type is the last element of a cached array ([`ForInCache`]: the shape after the last key,
/// or the validity cell after that shape), else `keys`. Not a GC point.
#[inline(always)]
pub(crate) fn for_in_type(keys: u64, n: u32) -> (u64, u32) {
    if let Some(i) = n.checked_sub(1)
        && let Some(t) = for_in_key(keys, i)
        && is_shape_value(t)
    {
        // (the element before a validity cell is the shape)
        return (t, i - u32::from(is_chain_cell(t) && i > 0));
    }
    (keys, n)
}

/// Element `i` of the key array `keys`, for `i` below its length: a read with no call, so that the
/// `ForInPrepare` and `ForInNext` fast bodies save no register. `None` for an Array that is not
/// PACKED_ELEMENTS (every key array of the VM is). Not a GC point.
#[inline(always)]
fn for_in_key(keys: u64, i: u32) -> Option<u64> {
    if elements::kind_of(keys) != elements::kind::PACKED_ELEMENTS {
        return None;
    }
    // The elements are always a cell. `?` leaves no panic path here: its call makes a stack frame
    // for each run of the handler on Windows (the frame check of `disasm-check`).
    let e = object::rd(object::cell(keys), object::obj::ELEMENTS);
    let e = ep9_heap::CellPtr::from_value(val(e))?;
    Some(object::rd(e, object::elems::DATA + 8 * i as usize))
}

/// `ForInNext` with no lookup: key `index` of the key array `keys`, if the receiver `o` has the
/// shape of that array ([`ForInCache`]): `ty`, the cache type of [`for_in_type`], or, when `ty` is a
/// validity cell, the element before it, while that cell is valid. `None` for index 0 too: its cold
/// body records the receiver's shape. Any operand may be any Value (a verified unit has no
/// register types): the reads are safe then too, and the bytecode of a for-in loop gives a receiver
/// that is an object. The shape test compares the ShapeId in word0 of `o` with the low half of the
/// SHAPE value (a cell's offset in the cage, so no other cell has it): no cage mask in a register.
/// Not a GC point.
#[inline(always)]
pub(crate) fn for_in_next_cached(o: u64, ty: u64, keys: u64, index: u64) -> Option<u64> {
    let i = index as u32;
    if !val(index).is_int32() || i == 0 || !kind::is_cell_bits(o) {
        return None;
    }
    // SAFETY: a cell value the VM holds is live (crate invariant, object.rs).
    let id = unsafe { object::cell(o).header() }.shape_id().get();
    if id != ty as u32 {
        // x86-64: the steps for a validity cell need more registers than a handler has free (each
        // run would save 3 on entry); the cold body has [`for_in_listed`].
        if cfg!(target_arch = "x86_64") {
            return None;
        }
        return for_in_next_chain(id, ty, keys, i);
    }
    // The last element is the shape: not a key.
    if !is_array(keys) || i >= object::array_len_dense(keys).saturating_sub(1) {
        return None;
    }
    for_in_key(keys, i)
}

/// [`for_in_next_cached`] for a key array with keys of a prototype: the receiver has the ShapeId
/// `id`. Not a GC point.
#[inline(always)]
fn for_in_next_chain(id: u32, ty: u64, keys: u64, i: u32) -> Option<u64> {
    if !is_chain_cell(ty) || !crate::validity::valid_cell(ty) || !is_array(keys) {
        return None;
    }
    // The last two elements are the shape and the validity cell: no keys.
    let n = object::array_len_dense(keys).checked_sub(2)?;
    if i >= n || for_in_key(keys, n)? as u32 != id {
        return None;
    }
    for_in_key(keys, i)
}

/// True if `v` is a cell that a cached key array has after its last key ([`ForInCache`]): a SHAPE
/// or a VALIDITY_CELL. No key is one.
#[inline(always)]
pub(crate) fn is_shape_value(v: u64) -> bool {
    if !kind::is_cell_bits(v) {
        return false;
    }
    let k = kind::cell_kind(v);
    k == kind::SHAPE.get() || k == kind::VALIDITY_CELL.get()
}

/// True if `v` is a VALIDITY_CELL (the cache type of a key array with keys of a prototype).
#[inline(always)]
fn is_chain_cell(v: u64) -> bool {
    kind::is_cell_bits(v) && kind::cell_kind(v) == kind::VALIDITY_CELL.get()
}

// ---- [[GetOwnProperty]], [[DefineOwnProperty]], [[OwnPropertyKeys]] (builtin ABI, H20) ------

/// Where an own property lives, for the apply step of `[[DefineOwnProperty]]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OwnSlot {
    /// The object's property storage (`props.rs`: shape slots or the dictionary table).
    Storage,
    /// An exotic own property (`exotic.rs`).
    Exotic(Exotic),
}

/// The own property `key` of the object `o`: (value, attribute bits, where it lives). Array
/// `length` is handled by the callers. Only a routed kind's hook throws (§10.4.6.5 step 4).
/// GC point (a constructor's lazy `prototype` object, a routed hook).
fn own_property(cx: &mut Cx, o: u64, key: u64) -> Res<Option<(u64, i32, OwnSlot)>> {
    let how = key::probe(key);
    if is_dict_array(o)
        && let Some(i) = array_index_of(key)
    {
        // An entry of a DICTIONARY array (M5-P2 ELEM2): its value or ACCESSOR_PAIR and its
        // attributes; an Array keeps no index key in its property storage.
        return Ok(elements::dict_of(o)
            .and_then(|d| elements::dict_get(d, i))
            .map(|(v, a)| (v, a, OwnSlot::Exotic(Exotic::Element(i)))));
    }
    if let Some(r) = exotic::own_property(cx, o, key, how) {
        let (v, a, e) = r?;
        return Ok(Some((v, a, OwnSlot::Exotic(e))));
    }
    match props::own_get_with(cx.rt(), o, key, how) {
        // HOLE: a lazy namespace key swaps on this read (INTL-I1-D8), so [[GetOwnProperty]],
        // [[DefineOwnProperty]] and a proxy's target form see the installed value.
        Some((HOLE, a)) if a & attr::ACCESSOR == 0 => {
            let v = crate::realm::resolve_global(cx.rt(), o, key);
            Ok(Some((v, a, OwnSlot::Storage)))
        }
        found => Ok(found.map(|(v, a)| (v, a, OwnSlot::Storage))),
    }
}

/// `o.[[GetOwnProperty]](key)` in the stored form: (value, attribute bits), where an
/// accessor's value is its ACCESSOR_PAIR; an array's `length` too. The form a proxy's
/// `[[GetOwnProperty]]` returns from its target (`proxy.rs`). GC point.
pub(crate) fn own_property_stored(cx: &mut Cx, o: u64, key: u64) -> Res<Option<(u64, i32)>> {
    debug_assert!(is_object(o) && is_property_key(key));
    if is_array(o) && is_atom(cx, key, Atom::Length) {
        // §10.4.2: {w, e: false, c: false} (as `get_own_property`).
        return Ok(Some((
            num(f64::from(object::array_len(o))),
            length_attrs(o),
        )));
    }
    Ok(own_property(cx, o, key)?.map(|(v, a, _)| (v, a)))
}

/// `o.[[GetOwnProperty]](key)` (§10.1.5.1 OrdinaryGetOwnProperty, plus the exotic
/// properties of arrays, constructors and String wrappers; H20 R6). Only a routed kind's hook
/// throws (a namespace binding in its TDZ, §10.4.6.5). GC point.
pub(crate) fn get_own_property(cx: &mut Cx, o: u64, key: u64) -> Res<Option<Desc>> {
    debug_assert!(is_object(o) && is_property_key(key));
    if is_array(o) && is_atom(cx, key, Atom::Length) {
        // §10.4.2: {w, e: false, c: false}; not writable only on a DICTIONARY array (M5-P2).
        let len = num(f64::from(object::array_len(o)));
        return Ok(Some(Desc::data(len, length_attrs(o))));
    }
    Ok(own_property(cx, o, key)?.map(|(v, a, _)| accessor::stored_desc(v, a)))
}

/// IsExtensible (§7.2.5, ordinary objects): the shape's flag. Not for a proxy (a debug
/// assert; [`try_is_extensible`] takes one).
pub(crate) fn is_extensible(o: u64) -> bool {
    debug_assert!(
        !crate::proxy::is_proxy(o),
        "is_extensible on a proxy: use try_is_extensible"
    );
    shape::is_extensible(shape::shape_of(o))
}

/// IsExtensible(O) (§7.2.5) for any object: a proxy asks its `[[IsExtensible]]`. GC point
/// for a proxy only.
pub(crate) fn try_is_extensible(cx: &mut Cx, o: u64) -> Res<bool> {
    if crate::proxy::is_proxy(o) {
        return crate::proxy::is_extensible(cx, o);
    }
    Ok(is_extensible(o))
}

/// `o.[[PreventExtensions]]()` (§10.1.4.1). Always succeeds for ordinary objects. The
/// object gets a shape that is not extensible (`props::prevent_extensions`). Not for a proxy (a debug
/// assert; [`try_prevent_extensions`] takes one). GC point.
pub(crate) fn prevent_extensions(rt: &Runtime, o: u64) -> bool {
    if is_extensible(o) {
        props::prevent_extensions(rt, o);
    }
    true
}

/// `o.[[PreventExtensions]]()` for any object: a proxy or a view asks its own. GC point.
pub(crate) fn try_prevent_extensions(cx: &mut Cx, o: u64) -> Res<bool> {
    if crate::proxy::is_proxy(o) {
        return crate::proxy::prevent_extensions(cx, o);
    }
    Ok(crate::typed_array::prevent_extensions(o).unwrap_or_else(|| prevent_extensions(cx.rt(), o)))
}

/// `o.[[GetPrototypeOf]]()` for any object: the shape's prototype (§10.1.1.1
/// OrdinaryGetPrototypeOf, `object::proto_of`), or a proxy's `[[GetPrototypeOf]]`
/// (`proxy.rs`). GC point for a proxy only.
#[inline]
pub(crate) fn try_get_prototype_of(cx: &mut Cx, o: u64) -> Res<u64> {
    if crate::proxy::is_proxy_kind(kind::cell_kind(o)) {
        return crate::proxy::get_prototype_of(cx, o);
    }
    Ok(object::proto_of(o))
}

/// `o.[[SetPrototypeOf]](p)` for any object (`p` is an object or null): a proxy asks its
/// own (`proxy.rs`). GC point.
pub(crate) fn try_set_prototype_of(cx: &mut Cx, o: u64, p: u64) -> Res<bool> {
    if crate::proxy::is_proxy(o) {
        return crate::proxy::set_prototype_of(cx, o, p);
    }
    Ok(set_prototype_of(cx.rt(), o, p))
}

/// `o.[[SetPrototypeOf]](p)` (§10.1.2.1 OrdinarySetPrototypeOf; `p` is an object or null).
/// %Object.prototype% is an immutable prototype exotic object (§10.4.7). Not for a proxy (a
/// debug assert; [`try_set_prototype_of`] takes one). GC point.
pub(crate) fn set_prototype_of(rt: &Runtime, o: u64, p: u64) -> bool {
    debug_assert!(is_object(o) && (p == NULL || is_object(p)));
    debug_assert!(
        !crate::proxy::is_proxy(o),
        "set_prototype_of on a proxy: use try_set_prototype_of"
    );
    if object::proto_of(o) == p {
        return true;
    }
    if !is_extensible(o) || o == rt.root(Root::ObjectPrototype) {
        return false;
    }
    object::set_proto(rt, o, p)
}

/// SameValue (§7.2.10).
pub(crate) fn same_value(a: u64, b: u64) -> bool {
    match (val(a).as_number(), val(b).as_number()) {
        (Some(x), Some(y)) => {
            (x.is_nan() && y.is_nan()) || (x == y && x.is_sign_negative() == y.is_sign_negative())
        }
        _ => crate::conv::strict_equals(a, b),
    }
}

/// `o.[[DefineOwnProperty]](key, desc)` (§10.1.6.1 OrdinaryDefineOwnProperty with
/// §10.1.6.3 ValidateAndApplyPropertyDescriptor; §10.4.2.1 for arrays). `Ok(false)` when the
/// definition is rejected. An accessor gets a new ACCESSOR_PAIR on every change (pairs are
/// immutable, `accessor.rs`). v0: a non-writable array `length`, and an array element that
/// would not be a data property {w, e, c}, throw "not implemented". A routed kind's hook
/// (`exotic::define_own_property`) runs first. GC point.
pub(crate) fn define_own_property(cx: &mut Cx, o: u64, key: u64, desc: Desc) -> Res<bool> {
    debug_assert!(is_object(o) && is_property_key(key));
    if let Some(r) = exotic::define_own_property(cx, o, key, desc) {
        return r;
    }
    ordinary_define_own_property(cx, o, key, desc)
}

/// [`define_own_property`] past the hook of `o`: OrdinaryDefineOwnProperty (with the array
/// and String wrapper parts). GC point.
pub(crate) fn ordinary_define_own_property(cx: &mut Cx, o: u64, key: u64, desc: Desc) -> Res<bool> {
    debug_assert!(is_object(o) && is_property_key(key));
    debug_assert!(
        !(desc.is_accessor() && desc.is_data()),
        "ToPropertyDescriptor rejects a descriptor with get or set and value or writable"
    );
    if is_array(o) && is_atom(cx, key, Atom::Length) {
        // ArraySetLength step 1 (no [[Value]]): OrdinaryDefineOwnProperty against the data
        // property {w: true, e: false, c: false}, which rejects an accessor (step 5.c).
        if desc.is_accessor() {
            return Ok(false);
        }
        return array_define_length(cx, o, desc);
    }
    // §10.4.2.1 step 3.b: an index at or past a non-writable `length` (DICTIONARY only).
    if is_array(o)
        && let Some(i) = array_index_of(key)
        && i >= object::array_len(o)
        && !elements::length_writable(o)
    {
        return Ok(false);
    }
    let Some((cur_v, cur_a, slot)) = own_property(cx, o, key)? else {
        // §10.1.6.3 step 2: a new property; absent fields default to undefined / false.
        if !is_extensible(o) {
            return Ok(false);
        }
        if desc.is_accessor() {
            let get = desc.get.unwrap_or(UNDEFINED);
            let set = desc.set.unwrap_or(UNDEFINED);
            return add_accessor(cx, o, key, get, set, desc.new_attrs());
        }
        let v = desc.value.unwrap_or(UNDEFINED);
        return add_own_property(cx, o, key, v, desc.new_attrs());
    };
    let current = accessor::stored_desc(cur_v, cur_a);
    // Steps 4-5.
    if !validate(&desc, &current) {
        return Ok(false);
    }
    // Step 6: the new value slot (a data value or a pair) and attributes.
    let ec = desc.merge_attrs(cur_a) & (attr::ENUMERABLE | attr::CONFIGURABLE);
    let (v, attrs) = if desc.is_accessor() || (current.is_accessor() && !desc.is_data()) {
        // 6.a (data to accessor; absent halves are undefined) or 6.c (an accessor keeps the
        // halves the descriptor does not name).
        let keep = |d: Option<u64>, c: Option<u64>| d.or(c).unwrap_or(UNDEFINED);
        let get = keep(desc.get, current.get);
        let set = keep(desc.set, current.set);
        let attrs = attr::ACCESSOR | ec;
        if current.is_accessor()
            && attrs == cur_a
            && get == current.get.unwrap_or(UNDEFINED)
            && set == current.set.unwrap_or(UNDEFINED)
        {
            return Ok(true);
        }
        if let OwnSlot::Exotic(e) = slot
            && !matches!(e, Exotic::Element(_))
        {
            // Exotic own properties are data properties; a String wrapper's are not
            // configurable, so validation refused them above.
            return Err(not_implemented(cx, "an accessor on an exotic property"));
        }
        // An element becomes an accessor: an Array's goes to its DICTIONARY store, a
        // plain-elements object's to the property storage (H18-Q3), below.
        // GC point: `o`, `key`, `get` and `set` live in Rust locals.
        (accessor::new_pair(cx.rt(), get, set), attrs)
    } else if current.is_accessor() {
        // 6.b: accessor to data; absent fields are undefined / false.
        let w = if desc.writable == Some(true) {
            attr::WRITABLE
        } else {
            0
        };
        (desc.value.unwrap_or(UNDEFINED), w | ec)
    } else {
        // 6.c: data to data.
        (desc.value.unwrap_or(cur_v), desc.merge_attrs(cur_a))
    };
    if attrs == cur_a && v == cur_v {
        return Ok(true);
    }
    let rt = cx.rt();
    match slot {
        // New attributes give a fast object another shape, or dictionary mode (`props/refit.rs`).
        OwnSlot::Storage => props::own_define(rt, o, key, v, attrs),
        // An Array element: a data value with the attributes of the dense array's level stays in
        // place; anything else is a DICTIONARY entry (H18-Q2; M5-P2 ELEM2; M7-P3 ELEMKINDS).
        OwnSlot::Exotic(Exotic::Element(i)) if is_array(o) => {
            if !is_dict_array(o) && attrs == elements::dense_attrs(o) {
                object::array_set(rt, o, i, v);
            } else {
                // GC point: `o` and `v` live in Rust locals.
                dict_define(rt, o, i, v, attrs);
            }
        }
        // An element of a plain-elements object (H18-Q3): a {w, e, c} data value stays an
        // element; anything else (an accessor, other attributes) moves it to the property
        // storage, as a v0 index key (one place per key: the element goes first).
        OwnSlot::Exotic(Exotic::Element(i)) => {
            if attrs == attr::DEFAULT {
                object::element_set(rt, o, i, v);
            } else {
                object::element_set(rt, o, i, crate::frame::HOLE);
                // GC point: `o`, `key` and `v` live in Rust locals.
                props::own_define(rt, o, key, v, attrs);
            }
        }
        // Validation passed on a non-writable, non-configurable property: nothing changes
        // (SameValue held for the value).
        OwnSlot::Exotic(Exotic::Wrapper) => {}
        // A routed kind's own property: its `[[DefineOwnProperty]]` hook applies changes.
        OwnSlot::Exotic(Exotic::Routed) => {
            return Err(not_implemented(
                cx,
                "an ordinary define on a routed exotic property",
            ));
        }
    }
    Ok(true)
}

/// ValidateAndApplyPropertyDescriptor (§10.1.6.3) steps 4-5 (and IsCompatiblePropertyDescriptor
/// for `proxy.rs`): may `desc` change the property `current` (a complete descriptor)?
pub(crate) fn validate(desc: &Desc, current: &Desc) -> bool {
    if current.configurable == Some(true) {
        return true;
    }
    // 5.a-b.
    if desc.configurable == Some(true) {
        return false;
    }
    if desc
        .enumerable
        .is_some_and(|e| Some(e) != current.enumerable)
    {
        return false;
    }
    // 5.c: a non-generic descriptor must keep the kind.
    let generic = !desc.is_accessor() && !desc.is_data();
    if !generic && desc.is_accessor() != current.is_accessor() {
        return false;
    }
    let differs =
        |d: Option<u64>, c: Option<u64>| d.is_some_and(|d| !same_value(d, c.unwrap_or(UNDEFINED)));
    if current.is_accessor() {
        // 5.d.
        return !differs(desc.get, current.get) && !differs(desc.set, current.set);
    }
    // 5.e.
    if current.writable == Some(false) {
        if desc.writable == Some(true) {
            return false;
        }
        if differs(desc.value, current.value) {
            return false;
        }
    }
    true
}

/// Adds the new own accessor property `key` with `get`, `set` (callables or undefined) and
/// the enumerable and configurable bits of `attrs` (the object is extensible). GC point.
fn add_accessor(cx: &mut Cx, o: u64, key: u64, get: u64, set: u64, attrs: i32) -> Res<bool> {
    let rt = cx.rt();
    // GC point: `o`, `key` and the pair live in Rust locals.
    let pair = accessor::new_pair(rt, get, set);
    let attrs = attr::ACCESSOR | (attrs & (attr::ENUMERABLE | attr::CONFIGURABLE));
    if is_array(o)
        && let Some(i) = array_index_of(key)
    {
        // An accessor element of an Array: a DICTIONARY entry (M5-P2 ELEM2).
        dict_define(rt, o, i, pair, attrs);
        return Ok(true);
    }
    props::own_define(rt, o, key, pair, attrs);
    Ok(true)
}

/// Adds the new own property `key` (the object is extensible). GC point.
fn add_own_property(cx: &mut Cx, o: u64, key: u64, v: u64, attrs: i32) -> Res<bool> {
    let rt = cx.rt();
    if is_array(o)
        && let Some(i) = array_index_of(key)
    {
        // §10.4.2.1 step 3: an index at or past `length` raises it (array_set and
        // dict_define do), so a non-writable `length` refuses it (step 3.b). A {w, e, c}
        // element takes the dense path (or DICTIONARY past the dense limit, H18-Q4); other
        // attributes are a DICTIONARY entry (H18-Q2).
        if i >= object::array_len(o) && !elements::length_writable(o) {
            return Ok(false);
        }
        if !(attrs == attr::DEFAULT && object::array_set(rt, o, i, v)) {
            // GC point: `o` and `v` live in Rust locals.
            dict_define(rt, o, i, v, attrs);
        }
        return Ok(true);
    } else if attrs == attr::DEFAULT
        && elements::plain_elements_kind(kind::cell_kind(o))
        && object::has_elements_cell(o)
        && let Some(i) = array_index_of(key)
        && object::element_set(rt, o, i, v)
    {
        // A new {w, e, c} index key of a plain-elements object that has an elements cell
        // (H18-Q3; without one, a string key takes the key path, as in `define`); an index
        // too far for its elements store stays a stored property.
        return Ok(true);
    }
    props::own_define(rt, o, key, v, attrs);
    Ok(true)
}

/// ArraySetLength (§10.4.2.4) for `[[DefineOwnProperty]]("length", desc)`, and the
/// OrdinaryDefineOwnProperty of `length` without a value (step 1). The value is converted
/// first (ToUint32, then ToNumber: a RangeError if they differ), then checked against the
/// current `length` {w, e: false, c: false}. A shorter length deletes the elements from the
/// highest index down; a non-configurable one stops it (`length` = its index + 1) and the
/// result is false. `writable: false` is applied after the deletes (step 13's deferral);
/// it moves the array to DICTIONARY, whose cell holds the flag (M5-P2 ELEM2). GC point.
fn array_define_length(cx: &mut Cx, a: u64, desc: Desc) -> Res<bool> {
    let new_len = match desc.value {
        Some(v) => {
            let n = to_uint32_of(cx, v)?;
            let d = crate::conv::to_number(cx, v)?;
            if f64::from(n) != d {
                return Err(throw_error(
                    cx,
                    ErrorKind::RangeError,
                    "Invalid array length",
                ));
            }
            Some(n)
        }
        None => None,
    };
    let rt = cx.rt();
    let old = object::array_len(a);
    // ValidateAndApplyPropertyDescriptor against {old, w, e: false, c: false}.
    if desc.configurable == Some(true) || desc.enumerable == Some(true) {
        return Ok(false);
    }
    if !elements::length_writable(a) {
        // Steps 10-11: nothing may change but the same value.
        return Ok(desc.writable != Some(true) && new_len.is_none_or(|n| n == old));
    }
    let ok = match new_len {
        Some(n) => object::array_set_length(rt, a, n),
        None => true,
    };
    if desc.writable == Some(false) {
        // GC point: `a` lives in a Rust local.
        elements::set_length_readonly(rt, a);
    }
    Ok(ok)
}

/// `o.[[OwnPropertyKeys]]()` (§10.1.11.1 OrdinaryOwnPropertyKeys, §10.4.2 arrays, §10.4.3.3
/// String wrappers) as a new array: array indices ascending, then strings in creation order,
/// then symbols in creation order. The exotic properties come where the spec creates them:
/// `length` of an array or String wrapper first among the strings; a constructor's lazy
/// `prototype` after its `length` and `name`. A routed kind's hook
/// (`exotic::own_property_keys`) runs first. Not for a proxy (a debug assert;
/// [`try_own_property_keys`] takes one). GC point.
pub(crate) fn own_property_keys(cx: &mut Cx, o: u64) -> u64 {
    debug_assert!(is_object(o));
    if let Some(keys) = exotic::own_property_keys(cx, o) {
        return keys;
    }
    ordinary_own_property_keys(cx, o)
}

/// `o.[[OwnPropertyKeys]]()` for any object: a proxy asks its own (`proxy.rs`), every other
/// kind [`own_property_keys`]. GC point.
pub(crate) fn try_own_property_keys(cx: &mut Cx, o: u64) -> Res<u64> {
    if crate::proxy::is_proxy(o) {
        return crate::proxy::own_property_keys(cx, o);
    }
    Ok(own_property_keys(cx, o))
}

/// [`own_property_keys`] past the hook of `o`: OrdinaryOwnPropertyKeys (with the array and
/// String wrapper parts). GC point.
pub(crate) fn ordinary_own_property_keys(cx: &mut Cx, o: u64) -> u64 {
    debug_assert!(is_object(o));
    let rt = cx.rt();
    // GC: `keys` is a Rust local (a root by the stack scan); the stored keys stay reachable
    // from `o`, and no JS runs here, so the storage does not change under the loops.
    let keys = object::new_array(rt, 0);
    let push = |k: u64| {
        let n = object::array_len(keys);
        object::array_set(rt, keys, n, k);
    };
    // 1. Integer indices ascending: elements, String wrapper indices, stored index keys.
    let mut indices: Vec<u32> = Vec::new();
    if let Some(d) = elements::dict_of(o) {
        indices.extend(elements::dict_entries(d).into_iter().map(|(i, _)| i));
    } else if is_array(o) || elements::plain_elements_kind(kind::cell_kind(o)) {
        indices.extend(object::element_indices(o));
    }
    if let Some(s) = wrapper::wrapper_value(o).filter(|&p| is_string(p)) {
        indices.extend(0..object::str_len(s) as u32);
    }
    let stored = |i: usize| object::own_entry(o, i).0;
    indices.extend((0..object::own_count(o)).filter_map(|i| array_index_of(stored(i))));
    indices.sort_unstable();
    indices.dedup();
    for i in indices {
        // The atom (W4-KEY-EQ): callers compare and look up with these keys.
        push(crate::key::index_key(rt, i));
    }
    // 2. Strings in creation order: an exotic `length` first, a lazy `prototype` last (no
    // stored key is younger than it, `exotic::lazy_prototype_key`).
    if let Some(k) = exotic::virtual_length_key(rt, o) {
        push(k);
    }
    for i in 0..object::own_count(o) {
        let k = stored(i);
        if !is_symbol_key(k) && array_index_of(k).is_none() {
            push(k);
        }
    }
    if let Some(p) = exotic::lazy_prototype_key(rt, o) {
        push(p);
    }
    // 3. Symbols in creation order. A private name is not a property key (§6.2.12): it is
    // never listed.
    for i in 0..object::own_count(o) {
        let k = stored(i);
        if is_symbol_key(k) && !crate::symbol::is_private(k) {
            push(k);
        }
    }
    keys
}

// ---- integer-indexed access without a key (builtin ABI H20 ABI-1, `abi/index.rs`) -----------
//
// `Get`, `HasProperty`, `Set` and `[[Delete]]` with the key `! ToString(𝔽(i))` for an integer
// `i` (a builtin's loop index, up to 2^53 - 1). A dense element and a missing index need no key,
// so these paths make no atom for them (the key path interns one per new index text).
//
// ```text
// i ≤ 2^53 - 1: find_index walks the chain from o, per object own_index(i) without the key:
//   routed kind (ARGUMENTS, MODULE_NAMESPACE,
//                PROXY, PROXY_CALLABLE)          -> Unknown: its hooks, with the key
//   array element / String wrapper index        -> found
//   array-index i: fast shape                    -> absent (OM-10: such a key makes a dictionary)
//   stored keys ≤ INDEX_SCAN_MAX                 -> scan them: array_index_of, or the digits
//   more stored keys                             -> Unknown: the key path from that object
//   array-index i and no proto_index_keys        -> the walk stops after the receiver
//   array-index i and read_ends_at(next object)  -> the walk stops before that object
// i > 2^53 - 1, or Unknown: the key (number_key, an atom) and the ordinary path
// ```

/// The largest own-property count that [`own_index`] scans for a stored integer key; an object
/// with more takes the key path (an atom, found in the table when the key is stored).
const INDEX_SCAN_MAX: usize = 64;

/// The largest integer whose decimal digits are `ToString(𝔽(i))` (2^53 - 1): above it, `𝔽(i)`
/// rounds and the key path makes the key.
const MAX_SAFE_INDEX: u64 = (1 << 53) - 1;

/// Where the own property `! ToString(𝔽(i))` of an object is, found without the key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OwnIndex {
    /// A dense element or a stored property: its value (the ACCESSOR_PAIR of an accessor) and
    /// attribute bits.
    Stored(u64, i32),
    /// Index `i` of a String wrapper: this string (§10.4.3, {e}).
    WrapperChar(u64),
    /// The object has no such own property.
    Absent,
    /// Too many stored keys to scan, or a routed kind (ARGUMENTS, MODULE_NAMESPACE, a proxy)
    /// whose hooks decide: ask this object with the key.
    Unknown,
}

/// The array index `i` names (`i < 2^32 - 1`), if any.
fn array_index_u64(i: u64) -> Option<u32> {
    u32::try_from(i).ok().filter(|&n| n != u32::MAX)
}

/// The decimal digits of `i` in `buf`, as a slice of it: `ToString(𝔽(i))` for
/// `i ≤ 2^53 - 1` (Number::toString writes an integer below 10^21 as its digits).
fn index_digits(i: u64, buf: &mut [u8; 20]) -> &[u8] {
    let mut at = buf.len();
    let mut n = i;
    loop {
        at -= 1;
        buf[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    &buf[at..]
}

/// The own property `! ToString(𝔽(i))` of the object `o` (`text` is that string), found
/// without the key: the exotic ones of `exotic.rs` that an integer key can name (array
/// elements, String wrapper indices), then the stored ones. A routed kind (ARGUMENTS,
/// MODULE_NAMESPACE, PROXY, PROXY_CALLABLE) always answers `Unknown`: its hooks decide, with
/// the key (H31 fast-path row 3: only routed kinds answer an index through hooks). A view
/// (kinds 29-40, OBJECT_LAYOUT 9) answers `Unknown` too, in the same compare
/// (`exotic::is_hooked`; TA-D6): its hooks answer an index. A new exotic kind with integer
/// keys joins `exotic::is_routed` or adds its case here. Not a GC point.
fn own_index(o: u64, i: u64, text: &[u8]) -> OwnIndex {
    let k = kind::cell_kind(o);
    if exotic::is_hooked(k) {
        return OwnIndex::Unknown;
    }
    let index = array_index_u64(i);
    if let Some(n) = index {
        if k == kind::ARRAY.get()
            && let Some(d) = elements::dict_of(o)
        {
            // A DICTIONARY array (M5-P2 ELEM2): its entry, or none (an Array keeps no index
            // key in its property storage).
            return match elements::dict_get(d, n) {
                Some((v, a)) => OwnIndex::Stored(v, a),
                None => OwnIndex::Absent,
            };
        }
        if k == kind::ARRAY.get() || elements::plain_elements_kind(k) {
            if let Some(v) = object::element_get(o, n) {
                return OwnIndex::Stored(v, attr::DEFAULT);
            }
        } else if k == kind::PRIMITIVE_WRAPPER.get()
            && let Some(s) = wrapper::wrapper_value(o).filter(|&p| is_string(p))
            && (n as usize) < object::str_len(s)
        {
            return OwnIndex::WrapperChar(s);
        }
        // An array-index key that is a stored property moves a fast object to dictionary mode
        // (OM-10, `shape::add`); elements were read above.
        if !shape::is_dictionary(shape::shape_of(o)) {
            return OwnIndex::Absent;
        }
    }
    let count = object::own_count(o);
    if count > INDEX_SCAN_MAX {
        return OwnIndex::Unknown;
    }
    for j in 0..count {
        let (key, v, a) = object::own_entry(o, j);
        // Stored keys are atoms (`props::own_add`): an array index answers from its hash
        // field; another integer key compares its digits.
        let hit = match index {
            Some(n) => array_index_of(key) == Some(n),
            None => is_string(key) && string::equals_text(key, string::JsStr::Latin1(text)),
        };
        if hit {
            return OwnIndex::Stored(v, a);
        }
    }
    OwnIndex::Absent
}

/// The first object on the prototype chain from `o` that has the own property
/// `! ToString(𝔽(i))` (`text`), and where it is; `Absent` if none has it, `Unknown` if that
/// object must be asked with the key. An array index stops at the receiver while no prototype
/// has one (`shape::proto_index_keys`), else where `shape::read_ends_at` says. Not a GC point.
fn find_index(rt: &Runtime, o: u64, i: u64, text: &[u8]) -> (u64, OwnIndex) {
    let array_index = array_index_u64(i).is_some();
    let mut cur = o;
    loop {
        let w = own_index(cur, i, text);
        if w != OwnIndex::Absent || (array_index && !shape::proto_index_keys(rt)) {
            return (cur, w);
        }
        cur = object::proto_of(cur);
        if cur == NULL || (array_index && shape::read_ends_at(rt, cur)) {
            return (o, OwnIndex::Absent);
        }
    }
}

/// The key `! ToString(𝔽(i))` (an atom). GC point when the atom is new.
fn index_key_of(rt: &Runtime, i: u64) -> u64 {
    key::number_key(rt, i as f64)
}

/// Element `i` of the Array `o`, if its dense store holds one: an own data property, so the
/// first step of `[[Get]]` and `[[HasProperty]]` ends there and needs no digits of `i`. `None`
/// for a hole, a DICTIONARY array and any other object. Not a GC point.
#[inline(always)]
fn dense_element(o: u64, i: u64) -> Option<u64> {
    let n = u32::try_from(i).ok()?;
    if is_array(o) {
        object::array_get(o, n)
    } else {
        None
    }
}

/// HasProperty(O, ! ToString(𝔽(i))) (§7.3.12) on the object `o`, for a chain with no proxy
/// ([`has_property`]'s debug assert; [`try_has_index`] takes one). No atom for an element or
/// a missing index. GC point only on the key path.
// V9-A21 keeps the ordinary form; since `Cx::has_index` asks [`try_has_index`] (M4-P4 fixer
// B, Codex PROXY1 P-3) only the tests call it.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn has_index(cx: &Cx, o: u64, i: u64) -> bool {
    debug_assert!(is_object(o));
    if i <= MAX_SAFE_INDEX {
        let mut buf = [0u8; 20];
        let text = index_digits(i, &mut buf);
        match find_index(cx.rt(), o, i, text) {
            (_, OwnIndex::Stored(..) | OwnIndex::WrapperChar(_)) => return true,
            (_, OwnIndex::Absent) => return false,
            (cur, OwnIndex::Unknown) => {
                let key = index_key_of(cx.rt(), i);
                return has_property(cx, cur, key);
            }
        }
    }
    let key = index_key_of(cx.rt(), i);
    has_property(cx, o, key)
}

/// [`has_index`] for any object: a proxy on the chain answers `Unknown` in `own_index` (a
/// routed kind), and the key path asks it ([`try_has_property`]). GC point on the key path.
pub(crate) fn try_has_index(cx: &mut Cx, o: u64, i: u64) -> Res<bool> {
    debug_assert!(is_object(o));
    if dense_element(o, i).is_some() {
        return Ok(true);
    }
    if i <= MAX_SAFE_INDEX {
        let mut buf = [0u8; 20];
        let text = index_digits(i, &mut buf);
        match find_index(cx.rt(), o, i, text) {
            (_, OwnIndex::Stored(..) | OwnIndex::WrapperChar(_)) => return Ok(true),
            (_, OwnIndex::Absent) => return Ok(false),
            (cur, OwnIndex::Unknown) => {
                // GC point: `cur` lives in a Rust local.
                let key = index_key_of(cx.rt(), i);
                return try_has_property(cx, cur, key);
            }
        }
    }
    let key = index_key_of(cx.rt(), i);
    try_has_property(cx, o, key)
}

/// Get(O, ! ToString(𝔽(i))) (§7.3.2) on the object `o`. No atom for an element (of a view
/// too) or a missing index. GC point (a getter, a wrapper's character, a BigInt, the key path).
pub(crate) fn get_index(cx: &mut Cx, o: u64, i: u64) -> Res<u64> {
    debug_assert!(is_object(o));
    if let Some(v) = dense_element(o, i) {
        return Ok(v);
    }
    if i <= MAX_SAFE_INDEX {
        // A view: the key `i` is canonical numeric, so §10.4.5.4 reads the element or
        // undefined, with no prototype walk (the hook `typed_array::get` with no key).
        if kind::is_view(o) {
            return Ok(crate::typed_array::get_element(cx.rt(), o, i as f64));
        }
        let mut buf = [0u8; 20];
        let text = index_digits(i, &mut buf);
        match find_index(cx.rt(), o, i, text) {
            (_, OwnIndex::Stored(v, a)) if a & attr::ACCESSOR == 0 => return Ok(v),
            (_, OwnIndex::Stored(pair, _)) => return accessor::call_getter(cx, pair, o),
            (_, OwnIndex::WrapperChar(s)) => return Ok(string::char_at(cx.rt(), s, i as usize)),
            (_, OwnIndex::Absent) => return Ok(UNDEFINED),
            (cur, OwnIndex::Unknown) => {
                // GC point: `cur` and `o` live in Rust locals.
                let key = index_key_of(cx.rt(), i);
                return get_with_receiver(cx, cur, key, o);
            }
        }
    }
    let key = index_key_of(cx.rt(), i);
    get_from(cx, o, key)
}

/// `o.[[Set]](! ToString(𝔽(i)), v, o)` (§10.1.9 OrdinarySet) on the object `o`: `Ok(false)`
/// when the assignment fails. An array element of a dense array is stored without a key
/// (`array_store`, as a keyed store does), and so is an element of a view; everything else
/// takes the key path. GC point.
pub(crate) fn set_index(cx: &mut Cx, o: u64, i: u64, v: u64) -> Res<bool> {
    debug_assert!(is_object(o));
    // A view with itself as the receiver: the key `i` is canonical numeric, so §10.4.5.5 is
    // TypedArraySetElement, then true (the hook `typed_array::set` with no key).
    if i <= MAX_SAFE_INDEX && kind::is_view(o) {
        return crate::typed_array::set_element(cx, o, i as f64, v).map(|()| true);
    }
    if is_array(o)
        && let Some(n) = array_index_u64(i)
        && array_store(cx.rt(), o, n, v)
    {
        return Ok(true);
    }
    if elements::plain_elements_kind(kind::cell_kind(o))
        && let Some(n) = array_index_u64(i)
        && plain_store(cx.rt(), o, n, v)
    {
        return Ok(true);
    }
    // GC point: `o` and `v` live in Rust locals.
    let key = index_key_of(cx.rt(), i);
    ordinary_set(cx, o, key, v)
}

/// CreateDataPropertyOrThrow(O, ! ToString(𝔽(i)), v) (§7.3.7) on the object `o`. A dense
/// array element is stored without a key (as `define_keyed`); else the key path. GC point.
pub(crate) fn define_index(cx: &mut Cx, o: u64, i: u64, v: u64) -> Res<()> {
    debug_assert!(is_object(o));
    if is_array(o)
        && let Some(n) = array_index_u64(i)
        // An existing element with no level is {w, e, c}; a new one needs an extensible array.
        && fast_element(o, n)
        && object::array_set(cx.rt(), o, n, v)
    {
        return Ok(());
    }
    if elements::plain_elements_kind(kind::cell_kind(o))
        && let Some(n) = array_index_u64(i)
        && plain_define(cx.rt(), o, n, v)
    {
        return Ok(());
    }
    // GC point: `o` and `v` live in Rust locals.
    let key = index_key_of(cx.rt(), i);
    define(cx, o, key, v)
}

/// `o.[[Delete]](! ToString(𝔽(i)))` (§10.1.10) on the object `o`, with [`delete`]'s `strict`
/// (a TypeError instead of `false`). An element becomes a hole and a missing index answers
/// true, without a key. GC point.
pub(crate) fn delete_index(cx: &mut Cx, o: u64, i: u64, strict: bool) -> Res<bool> {
    debug_assert!(is_object(o));
    if i <= MAX_SAFE_INDEX {
        if is_array(o)
            && let Some(n) = array_index_u64(i)
            && object::array_get(o, n).is_some()
            && object::array_set(cx.rt(), o, n, crate::frame::HOLE)
        {
            // v0: a dense array keeps a hole (as `delete`); a level refuses: the key path below.
            return Ok(true);
        }
        if elements::plain_elements_kind(kind::cell_kind(o))
            && let Some(n) = array_index_u64(i)
            && object::element_get(o, n).is_some()
        {
            object::element_set(cx.rt(), o, n, crate::frame::HOLE);
            return Ok(true);
        }
        let mut buf = [0u8; 20];
        if own_index(o, i, index_digits(i, &mut buf)) == OwnIndex::Absent {
            return Ok(true);
        }
    }
    let key = index_key_of(cx.rt(), i);
    delete(cx, o, key, strict)
}

/// The step of the `for-in` walk ([`for_in_keys`]) from `cur`, whose keys are listed, for the
/// receiver `o`: [`prototype_walk_step`], except that V8 ends the walk after the first proxy
/// on the chain when `o` is not a proxy (H31, the for-in row; V10-D61). It still asks that
/// proxy's `[[GetPrototypeOf]]` once and drops the answer. Node v24.22.1 lists `x` for
/// `a = {x: 1}; p = new Proxy(a, {}); Object.setPrototypeOf(a, p); for (k in a)` and calls
/// the `getPrototypeOf` trap once; a proxy receiver walks on through proxies, so `for (k in
/// p)` on that cycle throws the RangeError past [`MAX_PROXY_HOPS`]. GC point.
fn for_in_step(cx: &mut Cx, o: u64, cur: u64, hops: &mut u32) -> Res<u64> {
    let p = prototype_walk_step(cx, cur, hops)?;
    if p != NULL && crate::proxy::is_proxy(cur) && !crate::proxy::is_proxy(o) {
        return Ok(NULL);
    }
    Ok(p)
}

/// The `first_attrs_on_chain` answer for a proxy whose data `set` trap said false (no
/// attribute set is negative).
const SET_TRAP: i32 = -1;

/// The TypeError of a strict `delete o[key]` that got false: V8's text for the proxy
/// `deleteProperty` trap that said it (of `o` or of a proxy down its target chain,
/// `proxy::delete_trap_said_false`), else "Cannot delete property 'k' of object". GC point.
#[cold]
#[inline(never)]
fn delete_failed(cx: &mut Cx, o: u64, key: u64) -> ep9_value::Throw {
    if crate::proxy::delete_trap_said_false(cx.rt(), o) {
        return crate::proxy::falsish(cx, "deleteProperty", key);
    }
    let shown = crate::site_text::shown(cx, o);
    let msg = bounded_message(&[
        Text("Cannot delete property '"),
        Key(key),
        Text("' of "),
        Text(&shown),
    ]);
    throw_error(cx, ErrorKind::TypeError, &msg)
}

// ---- for-in: the key attributes of a routed kind and the ForInNext filter ------------------

/// The attributes [`for_in_keys`] lists the own key `k` of the routed object `o` with: an
/// ARGUMENTS or MODULE_NAMESPACE object's `[[GetOwnProperty]]` (`None`: not listed); for a
/// proxy no trap runs and the key is a candidate (enumerable): [`for_in_has`] asks the
/// proxy's `[[GetOwnProperty]]` when the loop reaches the key, as V8 does (its for-in keeps
/// a proxy's keys unfiltered; node lists `ownKeys, getPrototypeOf`, then per key
/// `getOwnPropertyDescriptor` and the body). GC point.
fn for_in_attrs(cx: &mut Cx, o: u64, k: u64) -> Res<Option<i32>> {
    if crate::proxy::is_proxy_kind(kind::cell_kind(o)) {
        return Ok(Some(attr::ENUMERABLE));
    }
    Ok(own_property(cx, o, k)?.map(|(_, a, _)| a))
}

/// The ForInNext filter (V8 `HasEnumerableProperty`; M5-P3-ORCH-8 reversed, Codex M5-P3 r2
/// eng 4): whether the receiver `o` still has the listed key `k` on its chain, so that a key
/// deleted during the loop is skipped (§14.7.5.9). On a chain with no proxy it is the
/// [`try_has_property`] walk (no trap to run). From the first proxy on, the first object
/// that has the key answers with its ENUMERABLE bit, a proxy by `[[GetOwnProperty]]` (the
/// `getOwnPropertyDescriptor` trap), never `[[HasProperty]]`: see [`for_in_has_at_proxy`].
/// The cached keys of the receiver's shape answer first ([`for_in_listed`]). GC point at a proxy
/// only.
pub(crate) fn for_in_has(cx: &mut Cx, o: u64, k: u64) -> Res<bool> {
    debug_assert!(is_object(o));
    if for_in_listed(cx.rt(), o, k) {
        return Ok(true);
    }
    let key = to_property_key(cx, k)?;
    let how = key::probe(key);
    let mut cur = o;
    loop {
        let k = kind::cell_kind(cur);
        if is_proxy_or_view(k) {
            if crate::proxy::is_proxy_kind(k) {
                return for_in_has_at_proxy(cx, cur, key);
            }
            // A view answers a canonical numeric key itself (§10.4.5.2).
            if let Some(b) = crate::typed_array::has(cx.rt(), cur, key) {
                return Ok(b);
            }
        }
        if has_own_with(cx.rt(), cur, key, how) {
            return Ok(true);
        }
        let p = object::proto_of(cur);
        if p == NULL {
            return Ok(false);
        }
        cur = p;
    }
}

/// The part of [`for_in_has`] from the first proxy `p` on: the first object on the chain
/// that has the key as an own property answers with its ENUMERABLE bit, so a non-enumerable
/// property shadows an enumerable one further up (§14.7.5.9: only enumerable properties
/// are visited; Codex M5-P3 r3 eng, medium). A proxy answers by `[[GetOwnProperty]]`; none:
/// the walk goes on at the proxy's `[[GetPrototypeOf]]`, a counted hop, [`MAX_PROXY_HOPS`].
/// Any other object answers by its `[[GetOwnProperty]]` attributes. V8 (node 26) visits a key
/// that a proxy's `ownKeys` lists when an object past it has the key non-enumerable (its DATA
/// case does not read the attributes); ep9 does not. A throwing trap or a revoked proxy throws.
/// GC point: `key` lives in a Rust local.
#[cold]
#[inline(never)]
fn for_in_has_at_proxy(cx: &mut Cx, p: u64, key: u64) -> Res<bool> {
    let (mut cur, mut hops) = (p, 0);
    loop {
        if crate::proxy::is_proxy_kind(kind::cell_kind(cur)) {
            if let Some((_, a)) = crate::proxy::get_own_property(cx, cur, key)? {
                return Ok(a & attr::ENUMERABLE != 0);
            }
            cur = proxy_walk_step(cx, cur, &mut hops)?;
        } else if kind::is_view(cur)
            && let Some(b) = crate::typed_array::has(cx.rt(), cur, key)
        {
            // A view's element is enumerable; another numeric key is not there (no walk).
            return Ok(b);
        } else if let Some((_, a)) = own_property_stored(cx, cur, key)? {
            return Ok(a & attr::ENUMERABLE != 0);
        } else {
            cur = object::proto_of(cur);
        }
        if cur == NULL {
            return Ok(false);
        }
    }
}

/// True if CreateDataProperty may store element `i` of the Array `o` with no key: an existing
/// element of an array with no integrity level ({w, e, c}), or a new one of an extensible array
/// (a level array never is; M7-P3 ELEMKINDS). Not a GC point.
#[inline(always)]
fn fast_element(o: u64, i: u32) -> bool {
    object::array_get(o, i).is_some() && elements::integrity_of(o) == 0 || is_extensible(o)
}

/// The keys [`for_in_keys`] saw (§14.7.5.9: a key seen before, enumerable or not, is skipped
/// later), and its seen test (FORIN-DEDUPE; oxc 30dc517c4 and 7ed27b75f: skip the test the
/// invariant makes useless, and compare bits in place of content):
///
/// - Only an enumerable key is tested. A non-enumerable key is never listed, so it is recorded
///   with no test (a second copy in a list changes no answer).
/// - The string keys are in two lists: `atoms`, tested by bits (two distinct atoms are never
///   equal, `key::key_eq`), and `other`, tested by `key_eq` (content). `other` is usually
///   empty: stored keys and a proxy's keys are atoms.
/// - A hop whose string keys are unique (an ordinary object that is not a String wrapper:
///   one storage entry per key) with no string key seen yet lists them with no test.
/// - A hop's index keys come sorted (a proxy's keys: each at most once), so a repeat in the hop is
///   the last seen index; only the indices of earlier hops (`index[..prior]`) are searched.
/// - When the compares would cost more than hash sets of the atoms and the indices
///   ([`ForInSeen::needs_sets`]), the lists have these too (`sets`), so the time stays linear in the
///   keys.
///
/// The lists hold raw bits; see the GC note in [`for_in_keys`]. Not a GC point.
#[derive(Default)]
struct ForInSeen {
    index: Vec<u32>,
    atoms: Vec<u64>,
    other: Vec<u64>,
    /// `index.len()` when this hop began.
    prior: usize,
    /// This hop's string keys are unique and no string key was seen before it.
    fresh: bool,
    /// This hop is a proxy: its index keys are among its string keys.
    is_mixed: bool,
    /// At most this many compares, with each key taken as enumerable ([`Self::begin_hop`]).
    bound: usize,
    /// At most this many compares in the hops that [`Self::needs_sets`] saw.
    compares: usize,
    /// `atoms` and `index` as sets, for long lists.
    sets: Option<Box<ForInSets>>,
}

/// The atoms and the indices of a [`ForInSeen`] with long lists.
type ForInSets = (
    std::collections::HashSet<u64>,
    std::collections::HashSet<u32>,
);

/// Up to this many compares [`ForInSeen`] does not ask whether its sets would be cheaper.
const FOR_IN_COMPARES: usize = 1 << 14;

/// The compares that take the time of one key in a set: a compare is less than one instruction, a
/// key some 200 (measured on both 64-bit architectures: two lists of 300 names are faster without the
/// sets, two of 400 with them).
const FOR_IN_SET_KEY: usize = 384;

/// The enumerable ones of a hop's index keys and string keys.
#[cold]
#[inline(never)]
fn enumerable_keys(index_keys: &[(u32, bool)], string_keys: &[(u64, bool)]) -> (usize, usize) {
    (
        index_keys.iter().filter(|key| key.1).count(),
        string_keys.iter().filter(|key| key.1).count(),
    )
}

impl ForInSeen {
    /// Starts the hop of `cur` (after its keys are listed, before any is added) with `strings`
    /// string keys: each one goes into `atoms` or `other`, so `atoms` gets room for all. The hop
    /// has `indices` index keys. False if the lists are short: they need no sets.
    #[inline]
    fn begin_hop(&mut self, cur: u64, strings: usize, indices: usize) -> bool {
        self.atoms.reserve(strings);
        self.prior = self.index.len();
        self.fresh = self.atoms.is_empty()
            && self.other.is_empty()
            && !exotic::is_hooked(kind::cell_kind(cur))
            && wrapper::wrapper_value(cur)
                .filter(|&p| is_string(p))
                .is_none();
        self.bound += self.compares_of(strings, strings, indices);
        self.bound > FOR_IN_COMPARES
    }

    /// The most compares of a hop with `strings` string keys, `enumerable` of them enumerable, and
    /// `indices` enumerable index keys: only an enumerable key is compared, and a hop that is not fresh
    /// compares its string keys with each other too. An index takes half the time of an atom.
    #[inline(always)]
    fn compares_of(&self, strings: usize, enumerable: usize, indices: usize) -> usize {
        let atoms = if self.fresh {
            0
        } else {
            self.atoms.len() + strings
        };
        let indices = if self.is_mixed { enumerable } else { indices };
        atoms * enumerable + self.prior * indices / 2
    }

    /// Whether the hop that began, with these keys, is for the sets of [`for_in_long_hop`]: they are
    /// there, or the compares of this hop cost more than they do, or those of all hops up to this one
    /// cost 4 times as much (so a chain of many short lists makes them once). A long list with few
    /// keys behind it, an object with many names, makes no set.
    #[inline(always)]
    fn needs_sets(&mut self, index_keys: &[(u32, bool)], string_keys: &[(u64, bool)]) -> bool {
        if self.sets.is_some() {
            return true;
        }
        let (indices, enumerable) = enumerable_keys(index_keys, string_keys);
        let hop = self.compares_of(string_keys.len(), enumerable, indices);
        self.compares += hop;
        let keys = self.atoms.len() + string_keys.len() + self.prior + index_keys.len();
        let sets = FOR_IN_SET_KEY * keys;
        hop > sets || (hop > 0 && self.compares > 4 * sets)
    }

    /// `sets`, if they are not made yet.
    fn make_sets(&mut self) {
        if self.sets.is_none() {
            let atoms = self.atoms.iter().copied().collect();
            let indices = self.index.iter().copied().collect();
            self.sets = Some(Box::new((atoms, indices)));
        }
    }

    /// Records the index `n`; false if an enumerable `n` was seen before (skip it).
    #[inline(always)]
    fn add_index(&mut self, n: u32, enumerable: bool) -> bool {
        if enumerable && (self.index.last() == Some(&n) || self.index[..self.prior].contains(&n)) {
            return false;
        }
        self.index.push(n);
        true
    }

    /// [`Self::add_index`] by the sets, if there are any.
    fn add_index_to_sets(&mut self, n: u32, enumerable: bool) -> bool {
        let Some(sets) = &mut self.sets else {
            return self.add_index(n, enumerable);
        };
        if !sets.1.insert(n) && enumerable {
            return false;
        }
        self.index.push(n);
        true
    }

    /// [`Self::add_string`] by the sets, if there are any. An atom equals a seen atom only as the
    /// same bits.
    fn add_string_to_sets(&mut self, k: u64, enumerable: bool) -> bool {
        let Some(sets) = self.sets.as_mut().filter(|_| string::is_atom(k)) else {
            return self.add_string(k, enumerable);
        };
        let is_new = sets.0.insert(k) && !self.other.iter().any(|&x| object::key_eq(x, k));
        if !is_new && enumerable {
            return false;
        }
        self.atoms.push(k);
        true
    }

    /// Records the string key `k`; false if an enumerable `k` was seen before (skip it).
    #[inline(always)]
    fn add_string(&mut self, k: u64, enumerable: bool) -> bool {
        let atom = string::is_atom(k);
        if enumerable && !self.fresh && self.has_string(k, atom) {
            return false;
        }
        debug_assert!(
            !(enumerable && self.fresh) || !self.has_string(k, atom),
            "a fresh hop lists a string key twice"
        );
        if atom {
            self.atoms.push(k);
        } else {
            self.other.push(k);
        }
        true
    }

    /// Whether the string key `k` (`atom`: `string::is_atom(k)`) is seen: `key::key_eq` with
    /// each seen key. An atom `k` equals a seen atom only as the same bits.
    #[inline(always)]
    fn has_string(&self, k: u64, atom: bool) -> bool {
        if atom {
            self.atoms.contains(&k) || self.other.iter().any(|&x| object::key_eq(x, k))
        } else {
            self.atoms
                .iter()
                .chain(&self.other)
                .any(|&x| object::key_eq(x, k))
        }
    }
}

/// [`ForInSeen::has_string`] for tests: `atoms` and `other` as the seen lists.
#[cfg(test)]
pub(crate) fn for_in_seen(atoms: &[u64], other: &[u64], k: u64, atom: bool) -> bool {
    let seen = ForInSeen {
        atoms: atoms.to_vec(),
        other: other.to_vec(),
        ..ForInSeen::default()
    };
    seen.has_string(k, atom)
}

/// The first hop that takes the sets of [`ForInSeen`], for tests: `hops` = how many enumerable string
/// keys, other string keys and index keys each has, and whether all of them are new; `o`: an
/// ordinary object.
#[cfg(test)]
pub(crate) fn for_in_sets_from(o: u64, hops: &[(usize, usize, usize, bool)]) -> Option<usize> {
    let mut seen = ForInSeen::default();
    hops.iter().position(|&(names, hidden, indices, new)| {
        let strings: Vec<(u64, bool)> = (0..names + hidden).map(|i| (0, i < names)).collect();
        let index: Vec<(u32, bool)> = (0..indices).map(|_| (0, true)).collect();
        let is_long = seen.begin_hop(o, strings.len(), index.len());
        if is_long && seen.needs_sets(&index, &strings) {
            return true;
        }
        // (an enumerable key that is seen is not recorded again)
        let recorded = strings.iter().filter(|key| new || !key.1);
        seen.atoms.extend(recorded.map(|key| key.0));
        let recorded = index.iter().filter(|_| new);
        seen.index.extend(recorded.map(|key| key.0));
        false
    })
}

// ---- the storage first (DICT-GUESS, and code with no feedback vector) -----------------------
// At the file end: no line above moves.

/// [`stored_get`] on the chain above the object `o`, whose own storage is known not to have `key`. `o`
/// is of a kind that is not hooked. `None` also if an exotic own property of `o` may have the key.
/// Not a GC point.
#[inline(always)]
pub(crate) fn stored_get_above(rt: &Runtime, o: u64, key: u64) -> Option<(u64, i32)> {
    let k = kind::cell_kind(o);
    debug_assert!(!exotic::is_hooked(k));
    debug_assert!(props::own_get_with(rt, o, key, Probe::Bits).is_none());
    if may_be_exotic(rt, k, o, key) {
        return None;
    }
    match object::proto_of(o) {
        NULL => Some((UNDEFINED, 0)),
        p => stored_get(rt, p, key),
    }
}

/// Whether the hooked kind `k` refuses [`stored_get`] for `key`: every routed kind (Proxy, Module
/// namespace), plus canonical numeric index strings on TypedArray views.
#[inline(always)]
fn hooked_blocks_stored(k: u8, key: u64) -> bool {
    exotic::is_hooked(k)
        && (exotic::is_routed(k)
            || (kind::is_string(key) && crate::typed_array::canonical_numeric(key).is_some()))
}

// ---- one walk for HasProperty and [[Get]] --------------------------------------------------------

/// The value of the first property `key` on the chain of `o`, for `receiver`; `None`: no object of the chain has it.
/// An index key, and an object whose internal methods are not the ordinary ones, take HasProperty and then `[[Get]]`.
/// GC point.
pub(crate) fn find(cx: &mut Cx, o: u64, key: u64, receiver: u64) -> Res<Option<u64>> {
    let rt = cx.rt();
    let how = key::probe(key);
    let mut at = o;
    if key::array_index_of(key).is_none() {
        loop {
            if exotic::is_hooked(kind::cell_kind(at)) || own_attrs(rt, at, key, how).is_some() {
                break;
            }
            match props::own_get_with(rt, at, key, how) {
                // (a lazy namespace key)
                Some((HOLE, a)) if a & attr::ACCESSOR == 0 => {
                    return Ok(Some(crate::realm::resolve_global(rt, at, key)));
                }
                Some((v, a)) if a & attr::ACCESSOR == 0 => return Ok(Some(v)),
                Some((pair, _)) => {
                    return crate::accessor::call_getter(cx, pair, receiver).map(Some);
                }
                None => {
                    at = object::proto_of(at);
                    if at == NULL {
                        return Ok(None);
                    }
                }
            }
        }
    }
    match try_has_property(cx, at, key)? {
        true => get_with_receiver(cx, at, key, receiver).map(Some),
        false => Ok(None),
    }
}
