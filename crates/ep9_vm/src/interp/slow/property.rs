//! Globals and property access.
//!
//! ```text
//! 0x21 GetNamedProperty, 0x22 GetNamedPropertyFromSuper,      fast handler: ic::load / ic::store
//! 0x24 SetNamedProperty, 0x25 DefineNamedOwnProperty           miss: get_named, get_super, set_named
//!                                                              = case (ic.rs), generic op, ic::record
//! the other *Property opcodes                                  prop (generic only)
//! 0x10 LdaGlobal, 0x11 LdaGlobalInsideTypeof, 0x12 StaGlobal    fast handler: ic::load_global_fast /
//!                                                              ic::store_global_fast; miss:
//!                                                              load_global, store_global
//! ```
//!
//! The front of a miss (DICT-FRONT), before the frame record and the IC work:
//!
//! ```text
//!  get_named        a dictionary-mode receiver whose case the slot has (SLOW)   the walk over the
//!  prop GetKeyed    any object, a key that is an atom or a symbol               stored properties
//!                     (an Array: `length` and a dense element first, property::array_own)
//!                     a data property, or none ─► the value                     (property::stored_get)
//!                     an accessor ─► enter, the getter
//!                     anything the storage does not tell ─► the path as before
//!                     a symbol: the same walk in get_symbol, which gives an own data property a
//!                     case for the next load (ic/private.rs)
//!  get_named        a GETTER case ─► the getter; a PROTO_DICT_LOAD case ─► the table of the
//!                     holder; any other SLOW case ─► `[[Get]]`                (ic::front)
//!  set_named_miss   0x24 with a SETTER case ─► the setter                     (ic::setter::store_front;
//!                   a handler of T0 reads it itself, `ops::access_store`)
//!  set_named_dictionary   0x24 on such a dictionary-mode receiver: its own writable data
//!                   property, or its own accessor with a setter (props::dictionary_store); a new
//!                   key goes on at the prototype (property::set_absent)
//!  both             a dictionary-mode receiver: first the entry that this instruction found last
//!                   time, if it is still the one of the name (DICT-GUESS, shape_cache/guess.rs)
//! ```
//!
//! A function that has no feedback vector yet has no case to look for, to compute or to record. Most
//! code of a program runs only like that, so its loads and stores ask the storage first
//! (`get_named_first`, `set_named_first`, `stored_global`); what the storage does not tell takes
//! the path as before.

use crate::abi::ready;
use crate::accessor;
use crate::conv::{self, Res, describe};
use crate::error::{not_implemented, throw_error};
use crate::exotic;
use crate::feedback;
use crate::frame::{FALSE, HOLE, NULL, TRUE, UNDEFINED};
use crate::ic;
use crate::interp::Cx;
use crate::key;
use crate::kinds::{is_function, is_symbol};
use crate::object::{self, attr, is_object, own_get};
use crate::property;
use crate::props;
use crate::runtime::{Atom, ErrorKind, Root, Runtime, val};
use crate::shape;
use crate::shape_cache::above::Use;
use crate::string;
use crate::symbol;

use super::{NameMsg, enter, info, ret, strict, throw_name_now};

// ---- globals and properties ----------------------------------------------------------------

/// `LdaGlobal` / `LdaGlobalInsideTypeof` after an IC miss (or with no vector): the binding's
/// value, then the IC update of feedback slot `slot` (`ic::global_case`, computed before the
/// load). GC point.
///
/// W4-P1-GLOBAL-ONE-SCAN: a found global costs one scan of the global object's table. A case
/// gives the value from its own lookup (`ic::global_case_value`); otherwise
/// [`global_value`] scans once.
#[cold]
#[inline(never)]
pub(crate) fn load_global(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    name: u64,
    in_typeof: bool,
    slot: u32,
) -> u64 {
    let rt = cx.rt();
    let vector = feedback::vector(info(fp));
    if vector.is_none()
        && let Some(v) = stored_global(rt, name, in_typeof)
    {
        storage_answers();
        return v;
    }
    // `typeof` of a name that is nowhere: no case holds that answer.
    if in_typeof && vector.is_some() && ready::nowhere(rt, name) {
        return UNDEFINED;
    }
    let wanted = vector.is_some_and(|v| !ic::skip_global_miss(rt, v, slot));
    let case = if wanted {
        ic::global_case(rt, name, false)
    } else {
        if in_typeof
            && vector.is_some()
            && let Some(v) = stored_global(rt, name, true)
        {
            return v;
        }
        None
    };
    // `typeof` of a name that neither record has (no case): the chain of the global object tells it.
    if in_typeof
        && wanted
        && case.is_none()
        && let Some(v) = stored_above_global(rt, name)
    {
        if v == UNDEFINED {
            ready::note_nowhere(rt, name);
        }
        return v;
    }
    enter(cx, fp, pc);
    // A case gives no HOLE (`ic::global_case_value`), so a lazy namespace key that is not
    // installed (INTL-I1-D8) takes `global_value`, which installs it; the install moves no
    // shape, so the case stays valid for the record below.
    let r = match case.as_ref().and_then(|c| ic::global_case_value(rt, c)) {
        Some(v) => v,
        None => global_value(cx, name, in_typeof),
    };
    if r != 0
        && let (Some(v), Some(c)) = (vector, case)
    {
        // GC point: the loaded value lives in `r` (a Rust local).
        ic::record(rt, v, slot, c);
    }
    r
}

/// The value of the global `name` if the storage of the 2 records tells it: a binding of the lexical
/// record, else an own data property of the global object. In `typeof` the chain of the global object
/// too, where a missing name and one with the value undefined are the same answer (`typeof define` at
/// the start of a module). `None`: a TDZ, a lazy namespace key, an accessor, any other name that is not
/// there, an object with hooks or whose exotic own properties can have the name. Then the caller takes
/// [`global_value`]. `name` is an atom. No JS, no allocation: not a GC point.
#[inline(always)]
fn stored_global(rt: &crate::runtime::Runtime, name: u64, in_typeof: bool) -> Option<u64> {
    let how = key::Probe::Bits;
    debug_assert!(key::probe(name) == how);
    let (v, a) = match props::own_get_with(rt, rt.root(Root::Lexical), name, how) {
        Some(hit) => hit,
        None => {
            let g = plain_global(rt, name)?;
            match props::own_get_with(rt, g, name, how) {
                Some(hit) => hit,
                None if in_typeof => property::stored_get_above(rt, g, name)?,
                None => return None,
            }
        }
    };
    (a & attr::ACCESSOR == 0 && v != HOLE).then_some(v)
}

/// The global object, if its storage tells all about its own property `name`. Not a GC point.
#[inline(always)]
fn plain_global(rt: &crate::runtime::Runtime, name: u64) -> Option<u64> {
    let g = rt.global();
    let k = crate::kinds::cell_kind(g);
    (!exotic::is_hooked(k) && !property::may_be_exotic(rt, k, g, name)).then_some(g)
}

/// [`stored_global`] in `typeof` for a name that is a binding of neither record.
#[inline(always)]
fn stored_above_global(rt: &crate::runtime::Runtime, name: u64) -> Option<u64> {
    let (v, a) = property::stored_get_above(rt, plain_global(rt, name)?, name)?;
    (a & attr::ACCESSOR == 0 && v != HOLE).then_some(v)
}

/// GetBindingValue of the global environment (§9.1.1.4.6, v0): the script lexical record
/// first, then the global object. Returns the value, or 0 with a pending ReferenceError (a
/// TDZ, or a missing name outside `typeof`). Records no feedback: native code's
/// `RuntimeTable::load_global` (`native.rs`) shares it (R6-4).
pub(crate) fn global_value(cx: &mut Cx, name: u64, in_typeof: bool) -> u64 {
    let rt = cx.rt();
    if let Some((v, _)) = own_get(rt.root(Root::Lexical), name) {
        if v == HOLE {
            throw_name_now(cx, NameMsg::Tdz, name);
            return 0;
        }
        return v;
    }
    let g = rt.global();
    // One lookup per object on the chain, and a data property ends the walk. An accessor or
    // an exotic property takes HasProperty and `[[Get]]` (the getter gets the global object as
    // `this`).
    let how = key::probe(name);
    let mut o = g;
    loop {
        // A hooked object on the chain (Proxy, ModuleNamespace, TypedArray, Arguments — e.g.
        // `Object.setPrototypeOf(globalThis, p)`) takes HasProperty and `[[Get]]` below, which ask
        // its exotic traps (including TypedArray canonical numeric short-circuiting).
        if exotic::is_hooked(crate::kinds::cell_kind(o))
            || exotic::own_attrs(rt, o, name, how).is_some()
        {
            break;
        }
        match props::own_get_with(rt, o, name, how) {
            // HOLE: a lazy namespace key swaps on this read (INTL-I1-D8).
            Some((HOLE, a)) if a & attr::ACCESSOR == 0 => {
                return crate::realm::resolve_global(rt, o, name);
            }
            Some((v, a)) if a & attr::ACCESSOR == 0 => return v,
            Some((pair, _)) => {
                // No proxy or exotic own property appeared before `o`, so HasProperty(g, name) is
                // true and [[Get]](g, name, g) invokes this pair's getter directly (reusing
                // `accessor::call_getter` so warmed field getters keep their frame-free path).
                return crate::accessor::call_getter(cx, pair, g).unwrap_or(0);
            }
            None => {
                o = object::proto_of(o);
                if o == NULL {
                    if in_typeof {
                        return UNDEFINED;
                    }
                    throw_name_now(cx, NameMsg::NotDefined, name);
                    return 0;
                }
            }
        }
    }
    let r = (|| -> Res<u64> {
        match crate::guard::read_name(cx, g, name)? {
            Some(v) => Ok(v),
            None if in_typeof => Ok(UNDEFINED),
            None => Err(throw_name_now(cx, NameMsg::NotDefined, name)),
        }
    })();
    ret(r)
}

/// `StaGlobal` after an IC miss with no vector (T0's cold arm; a miss with a vector goes to
/// `ic::store_global_miss`): SetMutableBinding of the global environment (v0), then the IC
/// update of feedback slot `slot` (`ic::global_case`, computed before the store). Returns the
/// stored value. GC point.
#[cold]
#[inline(never)]
pub(crate) fn store_global(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    name: u64,
    v: u64,
    slot: u32,
) -> u64 {
    let rt = cx.rt();
    let vector = feedback::vector(info(fp));
    let case = vector
        .filter(|&vec| !ic::skip_global_miss(rt, vec, slot))
        .and_then(|_| ic::global_case(rt, name, true));
    store_global_with(cx, fp, pc, name, v, slot, vector, case)
}

/// [`store_global`] with the feedback vector of the frame and the case that the caller
/// computed before the store (`None` if the entry needs none, [`ic::skip_global_miss`], or if
/// there is no case):
/// SetMutableBinding of the global environment, then the case is recorded in slot `slot` if
/// the store succeeded. `ic::store_global_miss` calls it, so a miss checks the entry and
/// computes the case once (P4F-R1). Returns the stored value, or 0 with a pending exception.
/// GC point: `vector` is a root of its unit, and the case's key and references live in Rust
/// locals until `ic::record` stores them (conservative scan, H10).
#[allow(clippy::too_many_arguments)]
#[inline(always)]
pub(crate) fn store_global_with(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    name: u64,
    v: u64,
    slot: u32,
    vector: Option<u64>,
    case: Option<ic::Case>,
) -> u64 {
    enter(cx, fp, pc);
    let r = set_global(cx, fp, name, v);
    if r != 0
        && let (Some(vec), Some(c)) = (vector, case)
    {
        ic::record(cx.rt(), vec, slot, c);
    }
    r
}

/// SetMutableBinding of the global environment (v0): `v`, or 0 with a pending exception.
fn set_global(cx: &mut Cx, fp: *mut u64, name: u64, v: u64) -> u64 {
    let rt = cx.rt();
    let lexical = rt.root(Root::Lexical);
    if let Some((old, a)) = own_get(lexical, name) {
        if old == HOLE {
            throw_name_now(cx, NameMsg::Tdz, name);
            return 0;
        }
        if a & attr::WRITABLE == 0 {
            throw_error(cx, ErrorKind::TypeError, "Assignment to constant variable.");
            return 0;
        }
        object::own_replace(rt, lexical, name, v);
        return v;
    }
    let g = rt.global();
    // One scan for the common case: a writable own data property of the global object
    // (what `[[Set]]` does first, property::set_with_receiver).
    if props::own_store_if_writable(rt, g, name, key::probe(name), v) == Some(true) {
        return v;
    }
    let s = strict(fp);
    let r = (|| -> Res<u64> {
        if s && !crate::guard::has_name(cx, g, name)? {
            return Err(throw_name_now(cx, NameMsg::NotDefined, name));
        }
        if crate::guard::is_guarded(g) {
            crate::guard::store_name(cx, g, name, v, s)?;
            return Ok(v);
        }
        property::set(cx, g, name, v, s)?;
        Ok(v)
    })();
    ret(r)
}

/// Property operations of the `*Property` opcodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PropOp {
    /// `o[k]`, any key.
    GetKeyed,
    /// `o[k] = v` (strict mode of the function).
    SetKeyed,
    /// CreateDataPropertyOrThrow (`StaInArrayLiteral`).
    DefineKeyed,
    /// `DefineKeyedOwnProperty` and `DefineKeyedOwnPropertyInLiteral` with their flags (bit 0:
    /// set the function name; bit 1: private add, ABI 3): CreateDataPropertyOrThrow, or a
    /// private field add for a private key.
    DefineKeyedOwn(u8),
    /// `delete o[k]` in strict code.
    DeleteStrict,
    DeleteSloppy,
}

/// `super[key]` (§13.3.7.1 MakeSuperPropertyReference, then GetValue): `[[Get]]` on the
/// prototype of the home object with `receiver` (the `this` value).
pub(crate) fn super_get_with_receiver(cx: &mut Cx, home: u64, key: u64, receiver: u64) -> Res<u64> {
    let p = super_base(cx, home, key, "reading")?;
    property::get_with_receiver(cx, p, key, receiver)
}

/// `super[k]` with the key value `k` (§13.3.7.1, then GetValue): GetSuperBase, then
/// ToPropertyKey of `k` (GetValue step 3.c), then `[[Get]]` on the base with `receiver`.
pub(crate) fn super_get_keyed(cx: &mut Cx, home: u64, k: u64, receiver: u64) -> Res<u64> {
    let p = super_base(cx, home, k, "reading")?;
    let key = conv::to_property_key(cx, k)?;
    property::get_with_receiver(cx, p, key, receiver)
}

/// `super[k] = v` and `super.x = v` with the key value `k` (§13.3.7.1, then PutValue):
/// GetSuperBase, then ToPropertyKey of `k` (PutValue step 3.c), then `[[Set]]` on the base with
/// `receiver` (§10.1.9.2). A failed assignment throws in strict code.
pub(crate) fn super_set(
    cx: &mut Cx,
    home: u64,
    k: u64,
    v: u64,
    receiver: u64,
    strict: bool,
) -> Res<()> {
    let p = super_base(cx, home, k, "setting")?;
    let key = conv::to_property_key(cx, k)?;
    if property::set_with_receiver(cx, p, key, v, receiver)? || !strict {
        return Ok(());
    }
    let msg = format!(
        "Cannot assign to read only property '{}' of object",
        crate::key::key_text(cx.rt(), key)
    );
    Err(throw_error(cx, ErrorKind::TypeError, &msg))
}

/// GetSuperBase (§9.1.1.3.5): the prototype of the home object, which must be an object.
fn super_base(cx: &mut Cx, home: u64, key: u64, doing: &str) -> Res<u64> {
    if !is_object(home) {
        return Err(not_implemented(
            cx,
            "super property access without a home object",
        ));
    }
    let p = object::proto_of(home);
    if p == NULL {
        let msg = format!(
            "Cannot read properties of null ({doing} '{}')",
            describe(key).trim_matches('"')
        );
        return Err(throw_error(cx, ErrorKind::TypeError, &msg));
    }
    Ok(p)
}

/// Runs `op`. Returns the accumulator: the loaded value, the stored value or the boolean.
#[cold]
#[inline(never)]
pub(crate) fn prop(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    op: PropOp,
    o: u64,
    k: u64,
    v: u64,
) -> u64 {
    // A private name (`#x`, symbol.rs) goes to the private paths (C7).
    let private = symbol::is_private_key(k);
    if op == PropOp::GetKeyed && !private && is_object(o) {
        if string::is_atom(k) {
            // The storage has no `length` and no element: an Array gives them before the walk.
            if object::is_array(o)
                && let Some(x) = property::array_own(cx.rt(), o, k)
            {
                return x;
            }
            if let Some(hit) = property::stored_get(cx.rt(), o, k) {
                return stored_value(cx, fp, pc, o, hit);
            }
        } else if is_symbol(k) {
            return match ic::private::symbol_hit(cx.rt(), o, k) {
                Some(x) => x,
                None => get_symbol(cx, fp, pc, o, k),
            };
        }
    }
    enter(cx, fp, pc);
    let r = match op {
        PropOp::GetKeyed if private => super::private::keyed_get(cx, o, k),
        PropOp::GetKeyed => property::get_keyed(cx, o, k),
        PropOp::SetKeyed if private => {
            super::private::keyed_set(cx, o, k, v, strict(fp)).map(|_| v)
        }
        PropOp::SetKeyed => property::set_keyed(cx, o, k, v, strict(fp)).map(|_| v),
        PropOp::DefineKeyed => define_checked(cx, o, k, v, true).map(|_| v),
        PropOp::DefineKeyedOwn(flags) if private => {
            super::private::keyed_define(cx, o, k, v, flags).map(|_| v)
        }
        // Bit 0 (set the function name) is applied by class_fields.rs (D15).
        PropOp::DefineKeyedOwn(flags) => {
            super::class_fields::define_keyed_own(cx, o, k, v, flags).map(|_| v)
        }
        PropOp::DeleteStrict => property::delete(cx, o, k, true).map(conv::boolean),
        PropOp::DeleteSloppy => property::delete(cx, o, k, false).map(conv::boolean),
    };
    ret(r)
}

// ---- named property ICs (H16, ic.rs): the miss paths -----------------------------------------

/// `GetNamedProperty` (0x21) after an IC miss: `o[key]`, then the IC update of feedback slot
/// `slot`. The case is computed before the load (no GC point, no JS) and recorded only if the
/// load succeeded. GC point.
#[inline(always)]
pub(crate) fn get_named(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    o: u64,
    key: u64,
    slot: u32,
) -> u64 {
    get_named_as::<false>(cx, fp, pc, o, key, slot)
}

/// [`get_named`], with the way to call a getter that the case names: from Rust, or in a frame of the
/// loop of the handler (`FRAME`, `slow/access.rs`; then the result is 0 with no pending exception).
#[cold]
#[inline(never)]
pub(crate) fn get_named_as<const FRAME: bool>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    o: u64,
    key: u64,
    slot: u32,
) -> u64 {
    match load_front(cx.rt(), info(fp), o, slot, key) {
        Some(ic::Front::Dictionary) if props::dict_guess_absent(cx.rt(), pc) => {
            get_named_inherited(cx, fp, pc, o, key)
        }
        Some(ic::Front::Dictionary) => match props::dict_guess_get(cx.rt(), o, key, pc) {
            Some((v, a)) if a & attr::ACCESSOR == 0 && v != HOLE => v,
            Some(hit) => get_named_entry::<FRAME>(cx, fp, pc, o, key, hit),
            None => get_named_dictionary(cx, fp, pc, o, key),
        },
        Some(ic::Front::Getter(g)) => match accessor::direct_read(cx.rt(), g, o) {
            Some(v) => v,
            None if FRAME => super::access::getter(cx, fp, pc, g, o),
            None => get_cached(cx, fp, pc, g, o),
        },
        Some(ic::Front::Holder(h)) => get_from_holder(cx, fp, pc, o, key, h),
        Some(ic::Front::Generic) => get_generic(cx, fp, pc, o, key),
        None if let Some(v) = kept_of_primitive(cx.rt(), o, key) => v,
        None if info(fp).vector.get() == UNDEFINED && is_object(o) => {
            get_named_first::<FRAME>(cx, fp, pc, o, key)
        }
        None => get_named_miss(cx, fp, pc, o, key, slot),
    }
}

/// [`ic::front`], and at a megamorphic site [`mega_front`]: all that a named load `o.key` asks before the miss
/// path, in T0 ([`get_named_as`]) and in the entry of T1 code (`native::push_access`). The miss path makes
/// the entries that `mega_front` reads, so each caller of it asks here first. Not a GC point.
#[inline(always)]
pub(crate) fn load_front(
    rt: &crate::runtime::Runtime,
    fi: &crate::unit::FunctionInfo,
    o: u64,
    slot: u32,
    key: u64,
) -> Option<ic::Front> {
    match ic::front(rt, fi, o, slot, key) {
        None if ic::is_mega_object(fi, slot, o) => mega_front(rt, o, key),
        front => front,
    }
}

/// [`ic::front`] for the object `o` at a megamorphic site, whose slot has no case: an object in dictionary
/// mode has the case `SLOW` for each name, and the getter of a prototype has its place in the cache of the
/// names above (`shape_cache/above.rs`). `None`: the miss path. Not a GC point.
#[inline(always)]
fn mega_front(rt: &crate::runtime::Runtime, o: u64, key: u64) -> Option<ic::Front> {
    let k = crate::kinds::cell_kind(o);
    if shape::is_dictionary(shape::shape_of(o)) {
        let stored = k != crate::kinds::ARRAY.get() && !exotic::is_hooked(k);
        return stored.then_some(ic::Front::Dictionary);
    }
    match rt.shape_cache.above().get(rt, o, key, Use::Getter) {
        Some((pair, a)) if a & attr::ACCESSOR != 0 => {
            Some(ic::Front::Getter(accessor::getter(pair)))
        }
        _ => None,
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: how many loads and stores of this thread, in code with no feedback vector, got their
    /// answer from the storage ([`get_named_first`], [`set_named_first`], [`stored_global`]).
    pub(crate) static STORAGE_FIRST: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
    /// Tests: how many getters of the engine ran on this thread through [`get_from_host`].
    pub(crate) static HOST_GETTERS: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}

/// Counts an answer for the tests (`STORAGE_FIRST`), because no result shows which path gave it.
#[inline(always)]
fn storage_answers() {
    #[cfg(test)]
    STORAGE_FIRST.with(|n| n.set(n.get() + 1));
}

/// [`get_named`] in a function that has no feedback vector yet, of the object `o`: `length` of an
/// Array, which no storage has; then the walk over the stored properties, or `[[Get]]` if they do not
/// tell. There is no case to look for, to compute or to record. Most code of a program runs only like
/// this. GC point.
#[inline(never)]
fn get_named_first<const FRAME: bool>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    o: u64,
    key: u64,
) -> u64 {
    if object::is_array(o) && key == cx.rt().atom(Atom::Length) {
        storage_answers();
        return conv::num(f64::from(object::array_len(o)));
    }
    match property::stored_get(cx.rt(), o, key) {
        Some(hit) => {
            storage_answers();
            stored_value_as::<FRAME>(cx, fp, pc, o, hit)
        }
        None => get_generic(cx, fp, pc, o, key),
    }
}

/// [`get_named`] when the guess of the load found an entry whose value is not the answer: the getter
/// of an accessor runs, and a lazy namespace key (the hole) takes `[[Get]]`. GC point.
#[inline(never)]
fn get_named_entry<const FRAME: bool>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    o: u64,
    key: u64,
    (v, a): (u64, i32),
) -> u64 {
    if a & attr::ACCESSOR == 0 {
        return get_generic(cx, fp, pc, o, key);
    }
    stored_value_as::<FRAME>(cx, fp, pc, o, (v, a))
}

/// The method (or other data property) `key` of the number or boolean `b`, if its prototype has it itself and
/// [`get_named_miss`] found it there before (`Ready::on_primitive`). Not a GC point.
#[inline(always)]
fn kept_of_primitive(rt: &Runtime, b: u64, key: u64) -> Option<u64> {
    let of = if val(b).is_number() {
        Root::NumberPrototype
    } else if b == TRUE || b == FALSE {
        Root::BooleanPrototype
    } else {
        return None;
    };
    crate::abi::ready::of(rt).on_primitive(rt.root(of), key)
}

/// [`get_named`] with no answer from its front ([`ic::front`]). GC point.
#[inline(never)]
fn get_named_miss(cx: &mut Cx, fp: *mut u64, pc: *const u8, o: u64, key: u64, slot: u32) -> u64 {
    let rt = cx.rt();
    let vector = feedback::vector(info(fp));
    // The front has answered this (with no vector: [`get_named_first`]).
    debug_assert!(!dictionary_case_known(vector, slot, o));
    // A number, a boolean, a symbol or a BigInt has no case: GetV (§7.3.3) walks from its prototype, and a name
    // that no object there has is undefined.
    if !is_object(o)
        && !object::is_string(o)
        && let Some(p) = property::primitive_proto(rt, o)
        && let Some(hit) = if val(o).is_number() || o == TRUE || o == FALSE {
            crate::abi::ready::of(rt).find_on_primitive(rt, p, key)
        } else {
            // ([`kept_of_primitive`] does not ask for these)
            property::stored_get(rt, p, key)
        }
    {
        return stored_value(cx, fp, pc, o, hit);
    }
    enter(cx, fp, pc);
    // The GETTER or PROTO_DICT_LOAD case of a string receiver (M6-P1 ACCIC; the front takes those of
    // an object): no lookup and no chain walk. A megamorphic slot has none, so the order of the two
    // tests does not matter.
    // GC point (a getter runs JS): the pair and `o` live in Rust locals.
    match vector.and_then(|v| ic::cold_load(rt, v, slot, o, key)) {
        Some(ic::ColdLoad::Value(x)) => return ret(Ok(x)),
        Some(ic::ColdLoad::Getter(pair)) => return ret(accessor::call_getter(cx, pair, o)),
        None => {}
    }
    // A megamorphic slot: the stub cache (M4-P3 IC2, stub_cache.rs).
    if let Some(r) = vector.and_then(|v| ic::mega_load(rt, v, slot, o, key)) {
        return ret(Ok(r));
    }
    let case = vector
        .filter(|&v| !ic::skip_miss(v, slot, o))
        .and_then(|_| ic::load_case(rt, o, key));
    // The getter of a prototype gets no case at a megamorphic site: the next load finds it above.
    if !rt.shape_cache.above().rests(Use::Getter)
        && let Some(c) = &case
        && let ic::Handler::Accessor { chain: Some(_), .. } = c.handler
        && ic::is_mega_object(info(fp), slot, o)
        && !exotic::is_hooked(crate::kinds::cell_kind(o))
        && rt.shape_cache.above().wants(rt, o, key, Use::Getter)
    {
        rt.shape_cache.above().fill(rt, o, key, Use::Getter);
    }
    let r = property::get(cx, o, key);
    if r.is_ok()
        && let (Some(v), Some(c)) = (vector, case)
    {
        // GC point: the loaded value lives in `r` (a Rust local).
        ic::record(rt, v, slot, c);
    }
    ret(r)
}

/// [`get_named`] of a dictionary-mode receiver whose case the slot has ([`dictionary_case_known`]),
/// when the guess of the load was wrong: the search of its table, which gives the next guess. No
/// case to compute or to record: a dictionary-mode receiver has only `SLOW`. GC point.
#[inline(never)]
fn get_named_dictionary(cx: &mut Cx, fp: *mut u64, pc: *const u8, o: u64, key: u64) -> u64 {
    match props::dict_get_at(cx.rt(), o, key, pc) {
        Some((v, a)) if a & attr::ACCESSOR == 0 && v != HOLE => v,
        Some(hit) => get_named_entry::<false>(cx, fp, pc, o, key, hit),
        None => get_named_above(cx, fp, pc, o, key),
    }
}

/// [`get_named_dictionary`] at a load that did not find its name in the table last time, as a method
/// of the prototype: the search and the walk in one function. GC point.
#[inline(never)]
fn get_named_inherited(cx: &mut Cx, fp: *mut u64, pc: *const u8, o: u64, key: u64) -> u64 {
    if let Some((v, a)) = props::dict_get_found(cx.rt(), o, key, pc) {
        return if a & attr::ACCESSOR == 0 && v != HOLE {
            v
        } else {
            get_named_entry::<false>(cx, fp, pc, o, key, (v, a))
        };
    }
    let rt = cx.rt();
    match rt.shape_cache.above().find(rt, o, key, Use::Name) {
        Some(hit) => stored_value(cx, fp, pc, o, hit),
        None => get_generic(cx, fp, pc, o, key),
    }
}

/// [`get_named_dictionary`] when the table of `o` does not have the name: the walk over the stored
/// properties of the chain, or `[[Get]]` if they do not tell. GC point.
#[inline(never)]
fn get_named_above(cx: &mut Cx, fp: *mut u64, pc: *const u8, o: u64, key: u64) -> u64 {
    let rt = cx.rt();
    match rt.shape_cache.above().find(rt, o, key, Use::Name) {
        Some(hit) => stored_value(cx, fp, pc, o, hit),
        None => get_generic(cx, fp, pc, o, key),
    }
}

/// `GetNamedPropertyFromSuper` (0x22) after an IC miss: `super[key]` with the home object
/// `home` and `receiver` as `this` (W4-P3-SUPER-SPLIT), then the IC update. The IC is keyed
/// on the lookup start, the prototype of `home`. GC point.
#[cold]
#[inline(never)]
pub(crate) fn get_super(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    home: u64,
    key: u64,
    receiver: u64,
    slot: u32,
) -> u64 {
    enter(cx, fp, pc);
    let rt = cx.rt();
    let start = if is_object(home) {
        object::proto_of(home)
    } else {
        NULL
    };
    let vector = feedback::vector(info(fp));
    // The lookup start's case serves `receiver` too: a prototype load reads the holder's field
    // and a missing name gives undefined, whatever the receiver.
    if let Some(r) = vector.and_then(|v| ic::mega_load(rt, v, slot, start, key)) {
        return ret(Ok(r));
    }
    // A GETTER or PROTO_DICT_LOAD case of the lookup start (M6-P1 ACCIC); a getter gets
    // `receiver` as `this`.
    match vector.and_then(|v| ic::cold_load(rt, v, slot, start, key)) {
        Some(ic::ColdLoad::Value(x)) => return ret(Ok(x)),
        Some(ic::ColdLoad::Getter(pair)) => return ret(accessor::call_getter(cx, pair, receiver)),
        None => {}
    }
    let case = vector
        .filter(|&v| !ic::skip_miss(v, slot, start))
        .and_then(|_| ic::load_case(rt, start, key));
    let r = super_get_with_receiver(cx, home, key, receiver);
    if r.is_ok()
        && let (Some(v), Some(c)) = (vector, case)
    {
        ic::record(rt, v, slot, c);
    }
    ret(r)
}

/// `SetNamedProperty` (0x24, `define` false: `o[key] = v`, a TypeError on failure in strict
/// code) or `DefineNamedOwnProperty` (0x25, `define` true: CreateDataPropertyOrThrow) after
/// an IC miss, then the IC update. An add-property case is checked against the shape the
/// store produced (`ic::store_case_after`). Returns `v`, or 0 if an exception is pending. GC
/// point (the runtime call); the probe is not one.
///
/// M8-P0 TS-STORE: this front is inlined into the cold bodies of the 0x24 and 0x25 handlers
/// (`ops.rs`). It runs the stub cache probe of a megamorphic site first
/// (`ic::handler_mega_store`, the store form of `ic::get_named_cold`); a hit skips the frame
/// record and the runtime call ([`set_named_miss`]).
#[inline(always)]
#[allow(clippy::too_many_arguments)]
#[expect(dead_code, reason = "car 3 merge head: the op! bodies call the V form")]
pub(crate) fn set_named(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    o: u64,
    key: u64,
    v: u64,
    slot: u32,
    define: bool,
) -> u64 {
    if ic::handler_mega_store(cx.rt(), info(fp), o, slot, key, v, define) {
        return v;
    }
    set_named_miss(cx, fp, pc, o, key, v, slot, define)
}

/// The runtime call of [`set_named`]. First what the case of the slot says ([`ic::setter::store_front`]):
/// a `SETTER` case calls the setter ([`set_cached`]), a receiver in dictionary mode is asked for its own
/// property ([`set_named_guessed`]), and with no such case [`set_named_unknown`] goes on. The paths are
/// out of line, so that this one saves no registers for them. GC point.
#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn set_named_miss(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    o: u64,
    key: u64,
    v: u64,
    slot: u32,
    define: bool,
) -> u64 {
    if define {
        return set_named_rest(cx, fp, pc, o, key, v, slot, true);
    }
    match ic::setter::store_front(cx.rt(), info(fp), o, slot, key) {
        Some(ic::setter::StoreFront::Setter(s)) => set_cached(cx, fp, pc, s, o, v),
        Some(ic::setter::StoreFront::Dictionary) => {
            set_named_guessed::<false>(cx, fp, pc, o, key, v, slot)
        }
        None => set_named_unknown(cx, fp, pc, o, key, v, slot),
    }
}

/// The 0x24 store of a receiver in dictionary mode whose case is known
/// (`ic::setter::StoreFront::Dictionary`): the entry of its table that this store found last time
/// (DICT-GUESS), else [`set_named_dictionary`]. `FRAME`: the setter of the entry gets a frame of the loop of
/// the handler if it can (`slow/access.rs`; then the result is 0 with no pending exception). GC point.
#[cold]
#[inline(never)]
pub(crate) fn set_named_guessed<const FRAME: bool>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    o: u64,
    key: u64,
    v: u64,
    slot: u32,
) -> u64 {
    if props::dict_guess_store(cx.rt(), o, key, v, pc) {
        return v;
    }
    set_named_dictionary::<FRAME>(cx, fp, pc, o, key, v, slot)
}

/// The 0x24 store for which `ic::setter::store_front` has no answer: a function with no feedback vector
/// yet has no case ([`set_named_first`]), all others take the rest ([`set_named_rest`]). GC point.
#[cold]
#[inline(never)]
pub(crate) fn set_named_unknown(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    o: u64,
    key: u64,
    v: u64,
    slot: u32,
) -> u64 {
    if info(fp).vector.get() == UNDEFINED && is_object(o) {
        return set_named_first(cx, fp, pc, o, key, v);
    }
    set_named_rest(cx, fp, pc, o, key, v, slot, false)
}

/// [`set_named_miss`] of a dictionary-mode receiver whose case is known ([`dictionary_case_known`];
/// DICT-FRONT): its own writable data property or its own accessor with a setter; a new key goes on at
/// the prototype. Anything else takes [`set_named_rest`]. GC point.
#[inline(never)]
fn set_named_dictionary<const FRAME: bool>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    o: u64,
    key: u64,
    v: u64,
    slot: u32,
) -> u64 {
    let rt = cx.rt();
    match props::dictionary_store(rt, o, key, v, pc) {
        props::DictStore::Done => v,
        props::DictStore::Accessor(pair) if accessor::setter(pair) != UNDEFINED => {
            let s = accessor::setter(pair);
            if FRAME && is_function(s) && super::access::setter(cx, fp, pc, s, o, v) {
                return 0;
            }
            enter(cx, fp, pc);
            // GC point (the setter runs JS): `o` and `v` live in Rust locals.
            ret(accessor::call_setter(cx, pair, o, v).map(|_| v))
        }
        props::DictStore::Absent
            if !property::may_be_exotic(rt, crate::kinds::cell_kind(o), o, key) =>
        {
            enter(cx, fp, pc);
            // GC point (a setter on the chain, a larger table): `o` and `v` as above.
            ret(property::set_absent(cx, o, key, v, strict(fp)).map(|()| v))
        }
        _ => set_named_rest(cx, fp, pc, o, key, v, slot, false),
    }
}

/// [`set_named_miss`] of the object `o` in a function that has no feedback vector yet, so there is no
/// case to look for, to compute or to record. One lookup in the storage of `o` (`props::own_store`): its
/// own writable data property takes the value, its own accessor calls the setter, and a new key goes on
/// at the prototype. A kind with hooks, a name that an exotic own property may have (`length` of an
/// Array, a lazy `prototype`) and a store that fails take `[[Set]]`. GC point.
#[inline(never)]
fn set_named_first(cx: &mut Cx, fp: *mut u64, pc: *const u8, o: u64, key: u64, v: u64) -> u64 {
    let rt = cx.rt();
    let k = crate::kinds::cell_kind(o);
    if !exotic::is_hooked(k) && !property::may_be_exotic(rt, k, o, key) {
        match props::own_store(rt, o, key, v) {
            props::DictStore::Done => {
                storage_answers();
                return v;
            }
            props::DictStore::Accessor(pair) if accessor::setter(pair) != UNDEFINED => {
                storage_answers();
                enter(cx, fp, pc);
                // GC point (the setter runs JS): `o` and `v` live in Rust locals.
                return ret(accessor::call_setter(cx, pair, o, v).map(|_| v));
            }
            props::DictStore::Absent => {
                storage_answers();
                enter(cx, fp, pc);
                // GC point (a setter on the chain, a larger object): `o` and `v` as above.
                return ret(property::set_absent(cx, o, key, v, strict(fp)).map(|()| v));
            }
            _ => {}
        }
    }
    enter(cx, fp, pc);
    ret(property::set(cx, o, key, v, strict(fp)).map(|()| v))
}

/// The call of the setter `s` that the case of a named store gave ([`set_named_miss`]):
/// `Call(s, o, «v»)`. GC point (JS runs): `s`, `o` and `v` go into the callee frame, and `v` lives in
/// a Rust local for the answer.
#[inline(never)]
pub(crate) fn set_cached(cx: &mut Cx, fp: *mut u64, pc: *const u8, s: u64, o: u64, v: u64) -> u64 {
    enter(cx, fp, pc);
    match crate::call::call_accessor(cx, s, o, Some(v)) {
        0 => 0,
        _ => v,
    }
}

/// [`set_named_miss`] with no answer from its front: a SETTER case with no setter or a changed chain;
/// then the stub cache entry of a megamorphic site again
/// (`ic::mega_store`), or the add with growth of a monomorphic or polymorphic `ADD` case
/// (`ic::grow_store`; M8-P0 TS-STORE: an add that needs a larger SLOTS cell grows it here,
/// after the frame record, instead of the generic store); else the generic store and the IC
/// update. GC point.
#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn set_named_rest(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    o: u64,
    key: u64,
    v: u64,
    slot: u32,
    define: bool,
) -> u64 {
    let rt = cx.rt();
    let vector = feedback::vector(info(fp));
    enter(cx, fp, pc);
    // A SETTER case of a 0x24 store (M6-P1 ACCIC): the setter runs with no lookup and no
    // chain walk. A pair with no setter takes the generic store, which fails; its case is
    // known, so no case is computed again. A slot has one case for a shape and a megamorphic
    // slot has no SETTER case, so this test and the next one never both answer.
    let known = !define
        && match vector.and_then(|vec| ic::cold_setter(rt, vec, slot, o, key)) {
            Some(pair) if accessor::setter(pair) != UNDEFINED => {
                return ret(accessor::call_setter(cx, pair, o, v).map(|_| v));
            }
            Some(_) => true,
            None => false,
        };
    if vector.is_some_and(|vec| {
        ic::mega_store(rt, vec, slot, o, key, v, define)
            || ic::grow_store(rt, vec, slot, o, key, v, define)
    }) {
        return ret(Ok(v));
    }
    let pre = vector
        .filter(|&vec| !known && !ic::skip_miss(vec, slot, o))
        .and_then(|_| ic::store_pre(rt, o, key, define));
    // The store is a GC point, and an add that moves `o` to dictionary mode drops the shape in
    // `pre`. The optimizer may keep only its 32-bit id, which the conservative scan does not see:
    // the 2 holds keep the full address on the stack.
    core::hint::black_box(&pre);
    let r = if define {
        define_checked(cx, o, key, v, false)
    } else {
        property::set(cx, o, key, v, strict(fp))
    };
    if r.is_ok()
        && let (Some(vec), Some(pre)) = (vector, pre)
        && let Some(c) = ic::store_case_after(rt, pre, o, key)
    {
        ic::record(rt, vec, slot, c);
    }
    core::hint::black_box(&pre);
    ret(r.map(|()| v))
}

/// True if `o` is an object in dictionary mode and slot `slot` of the feedback vector has the
/// case of its shape, which is `SLOW` (DICT-FRONT): the miss path has nothing to record. With no
/// vector it never has. So a caller that answers from the storage leaves the slot as the miss
/// path would. A megamorphic slot keeps no such case: it takes the miss path, which probes the
/// stub cache. False for the kinds whose hooks answer keys (`exotic::is_hooked`), and for an
/// Array: its `length` has a case in dictionary mode too. Not a GC point.
#[inline(always)]
fn dictionary_case_known(vector: Option<u64>, slot: u32, o: u64) -> bool {
    if !is_object(o) {
        return false;
    }
    let s = shape::shape_of(o);
    if !shape::is_dictionary(s) {
        return false;
    }
    let kind = crate::kinds::cell_kind(o);
    kind != crate::kinds::ARRAY.get()
        && !exotic::is_hooked(kind)
        && vector.is_none_or(|v| ic::find_raw(v, slot, s).is_some())
}

/// The result of a load whose property `property::stored_get` found: the value, or the
/// getter's result with `o` as `this`. GC point for an accessor (the getter runs JS).
#[inline(always)]
fn stored_value(cx: &mut Cx, fp: *mut u64, pc: *const u8, o: u64, (v, attrs): (u64, i32)) -> u64 {
    if attrs & attr::ACCESSOR == 0 {
        return v;
    }
    enter(cx, fp, pc);
    ret(accessor::call_getter(cx, v, o))
}

/// [`stored_value`], where the getter of an object gets a frame of the loop if it can (`FRAME`,
/// [`get_named_as`]; then the result is 0 with no pending exception). GC point for an accessor.
#[inline(always)]
fn stored_value_as<const FRAME: bool>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    o: u64,
    (v, attrs): (u64, i32),
) -> u64 {
    if !FRAME || attrs & attr::ACCESSOR == 0 || !is_object(o) {
        return stored_value(cx, fp, pc, o, (v, attrs));
    }
    let g = accessor::getter(v);
    // No getter, a bound function, a proxy, a host function: never a frame of the loop.
    if !is_function(g) || !object::function_info(g).is_bytecode() {
        return get_cached(cx, fp, pc, g, o);
    }
    stored_getter(cx, fp, pc, g, o)
}

/// [`stored_value_as`] for the getter `g`, a function with bytecode. Out of line, so the other getters do not
/// pay for its frame. GC point.
#[inline(never)]
fn stored_getter(cx: &mut Cx, fp: *mut u64, pc: *const u8, g: u64, o: u64) -> u64 {
    match accessor::direct_read(cx.rt(), g, o) {
        Some(v) => v,
        None => super::access::getter(cx, fp, pc, g, o),
    }
}

pub(super) fn define_checked(cx: &mut Cx, o: u64, k: u64, v: u64, keyed: bool) -> Res<()> {
    if !is_object(o) {
        return Err(throw_error(
            cx,
            ErrorKind::TypeError,
            "Cannot define a property on a non-object",
        ));
    }
    if keyed {
        property::define_keyed(cx, o, k, v)
    } else {
        property::define(cx, o, k, v)
    }
}

// ---- car 3 MEGA-LEAN (the read head; car 3 design 2.1 rule S, 3.5) ----------------------------
// At the file end: no line above moves.

/// [`set_named`] with the const `V` of a K handler set (bit 0 = the lean stub cache): the
/// front of the lean `_cold` handlers of 0x24 and 0x25 (`ops::k_side`, V = 1). The probe is
/// `ic::handler_mega_store_k::<V>` (no run-time arm test, rule S-1); a miss makes the same
/// runtime call ([`set_named_miss`], whose probe `ic::mega_store` reads the arm out of line).
/// GC point (the runtime call); the probe is not one.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn set_named_k<const V: u8>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    o: u64,
    key: u64,
    v: u64,
    slot: u32,
    define: bool,
) -> u64 {
    if ic::handler_mega_store_k::<V>(cx.rt(), info(fp), o, slot, key, v, define) {
        return v;
    }
    set_named_miss(cx, fp, pc, o, key, v, slot, define)
}

/// [`set_named`] for a prefixed (`Wide`, `ExtraWide`) 0x24 or 0x25 (`interp::scaled::step_cold`
/// through `ops::k_side`; car 3 design rule S-3 place 3): the probe is
/// `ic::prefixed_mega_store` (the tests of today, then `stub_cache::probe_full`, which reads the
/// arm). `step_cold` is not a handler. GC point (the runtime call); the probe is not one.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn set_named_prefixed(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    o: u64,
    key: u64,
    v: u64,
    slot: u32,
    define: bool,
) -> u64 {
    if ic::prefixed_mega_store(cx.rt(), info(fp), o, slot, key, v, define) {
        return v;
    }
    set_named_miss(cx, fp, pc, o, key, v, slot, define)
}

/// The call of the getter `g` that the case of a named load gave ([`get_named`]): `Call(g, o)`, or
/// undefined for a pair with no getter. GC point (JS runs): `g` and `o` go into the callee frame.
#[inline(never)]
pub(crate) fn get_cached(cx: &mut Cx, fp: *mut u64, pc: *const u8, g: u64, o: u64) -> u64 {
    if g == UNDEFINED {
        return UNDEFINED;
    }
    // A getter with a leaf form (`leaf.rs`: `size` of a Map, `global` of a RegExp, or an allocating
    // `GETTER_GC` form): it runs no JS and throws nothing. Check `GETTER` directly first so
    // non-allocating getters pay no realm check or frame publish.
    if is_function(g) {
        let fi = object::function_info(g);
        if fi.leaf_key == crate::leaf::GETTER {
            if let Some(v) = crate::call::getter_form(
                cx,
                fi,
                crate::runtime::frame_top(fp),
                o,
                object::function_context(g),
            ) {
                return v;
            }
        } else if fi.leaf_key == crate::leaf::GETTER_GC {
            let off = || (pc.addr() - info(fp).code.addr()) as u32;
            // SAFETY: `fp` is the live top frame and `pc` lies in its bytecode.
            if let Some(v) = unsafe {
                crate::call::getter_leaf(cx, fp, off, g, fi, crate::runtime::frame_top(fp), o)
            } {
                return v;
            }
        }
    }
    enter(cx, fp, pc);
    // A getter of the engine (`size` of a Map or a Set): the host call itself, past the tests of
    // `call_function` that say again what is known here.
    if is_function(g) {
        let fi = object::function_info(g);
        if fi.host.is_some() {
            return get_from_host(cx, fp, g, fi, o);
        }
    }
    crate::call::call_accessor(cx, g, o, None)
}

/// The call of the host function `g` (its info `fi`) as a getter of `o`, from the frame `fp` that is
/// the top frame. GC point.
#[inline(never)]
fn get_from_host(cx: &mut Cx, fp: *mut u64, g: u64, fi: &crate::unit::FunctionInfo, o: u64) -> u64 {
    debug_assert!(cx.rt().stack().fp() == fp);
    #[cfg(test)]
    HOST_GETTERS.with(|n| n.set(n.get() + 1));
    let back = crate::interp::EXIT_STUB.as_ptr();
    ret(crate::call::call_host(
        cx,
        g,
        fi,
        o,
        0,
        |_| UNDEFINED,
        UNDEFINED,
        fp,
        back,
    ))
}

/// The data property `key` that the case of the slot names in `holder`, an object in dictionary mode
/// on the chain of `o` ([`ic::Front::Holder`]). A change of the chain or of the table pops the cell
/// that the front has tested, so the property is there; if not, `[[Get]]` gives the answer. GC point
/// (that `[[Get]]`).
#[inline(never)]
fn get_from_holder(cx: &mut Cx, fp: *mut u64, pc: *const u8, o: u64, key: u64, holder: u64) -> u64 {
    debug_assert!(key::probe(key) == key::Probe::Bits);
    match props::own_get_with(cx.rt(), holder, key, key::Probe::Bits) {
        Some((v, a)) if a & attr::ACCESSOR == 0 && v != HOLE => v,
        _ => get_generic(cx, fp, pc, o, key),
    }
}

/// `[[Get]]` of `o` for a load that has nothing to compute and nothing to record: the case of the
/// slot is `SLOW` ([`ic::Front::Generic`]: a proxy, `length` of a String wrapper, a lazy
/// `prototype`). GC point.
#[inline(never)]
fn get_generic(cx: &mut Cx, fp: *mut u64, pc: *const u8, o: u64, key: u64) -> u64 {
    enter(cx, fp, pc);
    ret(property::get(cx, o, key))
}

/// `o[k]` for the object `o` and the public symbol `k`: the answer of `property::stored_get`, or
/// `[[Get]]` where the storage does not tell. The first step is here and not in that walk, because an
/// own data property gets a case for the next load ([`ic::private::learn_symbol`]). One lookup for
/// each object of the chain, so a symbol of the prototype (`a[Symbol.iterator]`) or a missing one
/// costs what it did with no such case. `property::may_be_exotic` has no answer to ask for: its keys
/// are strings. GC point (a getter, a trap).
#[inline(never)]
pub(crate) fn get_symbol(cx: &mut Cx, fp: *mut u64, pc: *const u8, o: u64, k: u64) -> u64 {
    let rt = cx.rt();
    let above = rt.shape_cache.above();
    if above.skips(Use::Symbol) {
        return get_symbol_walk::<false>(cx, fp, pc, o, k);
    }
    // `a[Symbol.iterator]`: an entry of a fast shape also says that `o` does not have the symbol itself.
    if !shape::is_dictionary(shape::shape_of(o))
        && let Some(hit) = above.search(rt, o, k, Use::Symbol)
    {
        return stored_value(cx, fp, pc, o, hit);
    }
    get_symbol_walk::<true>(cx, fp, pc, o, k)
}

/// [`get_symbol`] with no entry in the cache of the names above. `KEEP`: the pair can get one. GC point.
#[inline(never)]
fn get_symbol_walk<const KEEP: bool>(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    o: u64,
    k: u64,
) -> u64 {
    let rt = cx.rt();
    if !exotic::is_hooked(crate::kinds::cell_kind(o)) {
        let hit = match props::own_value_or_proto(rt, o, k, key::Probe::Bits) {
            Ok((v, a)) => {
                let data = a & attr::ACCESSOR == 0;
                if data && v != HOLE {
                    ic::private::learn_symbol(rt, o, k);
                    return v;
                }
                // The hole: a lazy key of a namespace object, which `[[Get]]` makes.
                (!data).then_some((v, a))
            }
            Err(NULL) => return UNDEFINED,
            Err(p) if !KEEP => property::stored_get(rt, p, k),
            // The entry of an object in dictionary mode is read after the search of its table.
            Err(_) if shape::is_dictionary(shape::shape_of(o)) => {
                rt.shape_cache.above().find(rt, o, k, Use::Symbol)
            }
            Err(_) => rt.shape_cache.above().miss(rt, o, k, Use::Symbol),
        };
        if let Some(hit) = hit {
            return stored_value(cx, fp, pc, o, hit);
        }
    }
    get_generic(cx, fp, pc, o, k)
}

/// [`get_named`] after its front, for a caller that asked it (`native::rt_access_push`): `case` is the
/// answer, and a getter is no direct read. GC point.
#[inline(always)]
pub(crate) fn get_named_case(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    o: u64,
    key: u64,
    slot: u32,
    case: Option<ic::Front>,
) -> u64 {
    match case {
        Some(ic::Front::Dictionary) => get_named_dictionary(cx, fp, pc, o, key),
        Some(ic::Front::Getter(g)) => get_cached(cx, fp, pc, g, o),
        Some(ic::Front::Holder(h)) => get_from_holder(cx, fp, pc, o, key, h),
        Some(ic::Front::Generic) => get_generic(cx, fp, pc, o, key),
        None => get_named_miss(cx, fp, pc, o, key, slot),
    }
}
