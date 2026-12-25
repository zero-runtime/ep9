//! Closures, contexts and literals.

use ep9_bytecode::{Constant, ScopeKind};

use crate::abi::dense::new_array_of;
use crate::conv::{self, Res};
use crate::error::{not_implemented, stack_overflow};
use crate::external_ref::ExternalRef;
use crate::frame::{HOLE, UNDEFINED, int32_bits};
use crate::function_info::fi_flags;
use crate::interp::Cx;
use crate::object::{self, fun, init, own_define};
use crate::runtime::{Atom, Root, Runtime, val};
use crate::unit::FunctionInfo;
use crate::{elements, kinds, property, shape};

use super::runtime::{copy_by_key, copy_data_properties};
use super::{context, enter, info, ret, throw_msg_now};

// ---- closures, contexts, literals ----------------------------------------------------------

/// `CreateClosure(function)`: a function cell for nested function `k` with the current context.
#[cold]
#[inline(never)]
pub(crate) fn create_closure(cx: &mut Cx, fp: *mut u64, pc: *const u8, k: u32) -> u64 {
    enter(cx, fp, pc);
    let fi = info(fp);
    let Constant::Function(id) = fi.constant_entry(k) else {
        return throw_msg_now(cx, "CreateClosure constant is not a function");
    };
    let u = fi.loaded_unit().expect("a bytecode function");
    let target = &u.infos[id.index()];
    let rt = cx.rt();
    // CLOSURE-DIRECT: a plain function of this unit (no generator, no async function, no stub of
    // a lazy unit). The steps of `object::new_function` with what this instruction knows: the
    // name is an atom of the unit, and the shape has the 2 slots `length` and `name`.
    if target.flags & (fi_flags::GENERATOR | fi_flags::ASYNC | fi_flags::ASYNC_GENERATOR) != 0
        || target.slot.is_lazy()
    {
        let target = crate::lazy_eval::info_for_closure(target);
        return object::new_function(rt, target, context(fp));
    }
    let name = match u.unit.functions[id.index()].name {
        Some(n) => u.string(n.index()),
        None => rt.atom(Atom::Empty),
    };
    #[cfg(test)]
    CLOSURES_DIRECT.with(|n| n.set(n.get() + 1));
    // GC points: the shape, then the cell. The shape is in a root, the name in the unit.
    let f = object::alloc_from_shape(rt, kinds::FUNCTION, crate::shape::function_shape(rt));
    init(f, fun::INFO, ExternalRef::new(target).to_word());
    init(f, fun::CONTEXT, context(fp));
    init(f, fun::REALM, rt.root(Root::Realm));
    let slots = object::obj::FIXED + 8 * fun::FIXED;
    init(f, slots, int32_bits(target.length as i32));
    init(f, slots + 8, name);
    f.to_value().to_bits()
}

#[cfg(test)]
std::thread_local! {
    /// Tests: the functions that [`create_closure`] and `closure_site::closure` filled in place
    /// (CLOSURE-DIRECT).
    pub(crate) static CLOSURES_DIRECT: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
}

/// The kinds of `Create*Context`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CtxKind {
    Function,
    Block,
    Catch,
    Eval,
    /// `CreateWithContext` (slow/lookup.rs): one slot, the object. Its scope descriptor (kind
    /// With) has no slots, so a name walk never reads names for it (an object environment).
    With,
}

/// `Create{Function,Block,Catch,Eval,With}Context`: a new context whose previous context is
/// the current one. `slots` is the slot count operand (0 for block, catch and with: the scope
/// or the kind says). `first` goes to slot 0 of a catch context (the exception) or a with
/// context (the object).
#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn create_context(
    cx: &mut Cx,
    fp: *mut u64,
    pc: *const u8,
    kind: CtxKind,
    k: u32,
    slots: u32,
    first: u64,
) -> u64 {
    enter(cx, fp, pc);
    let fi = info(fp);
    let Constant::Scope(id) = fi.constant_entry(k) else {
        return throw_msg_now(cx, "context constant is not a scope");
    };
    let u = fi.loaded_unit().expect("a bytecode function");
    let unit_scope = &u.unit.scopes[id.index()];
    // The name walk reads slot 0 of a With scope's context as the binding object.
    if (kind == CtxKind::With) != (unit_scope.kind == ScopeKind::With) {
        return throw_msg_now(cx, "CreateWithContext and With scopes go together");
    }
    let scope_len = unit_scope.slots.len();
    let len = match kind {
        CtxKind::Function | CtxKind::Eval => slots as usize,
        CtxKind::Block => scope_len,
        CtxKind::Catch | CtxKind::With => scope_len.max(1),
    };
    let scope = &u.context_scopes[id.index()];
    let c = object::new_context(cx.rt(), context(fp), scope, len);
    if matches!(kind, CtxKind::Catch | CtxKind::With) {
        object::context_set(cx.rt(), c, 0, first);
    }
    c
}

/// Literal kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lit {
    Array,
    Object,
    Template,
    EmptyArray,
    EmptyObject,
}

/// `Create{Empty,}ArrayLiteral`, `Create{Empty,}ObjectLiteral`, `GetTemplateObject` (the
/// boilerplate or description is constant `k`).
#[cold]
#[inline(never)]
pub(crate) fn literal(cx: &mut Cx, fp: *mut u64, pc: *const u8, kind: Lit, k: u32) -> u64 {
    enter(cx, fp, pc);
    let r = match kind {
        Lit::Array => array_literal(cx, fp, k),
        Lit::Object => object_literal(cx, fp, pc, k),
        Lit::Template => template_object(cx, fp, k),
        Lit::EmptyArray => Ok(object::new_array(cx.rt(), 0)),
        Lit::EmptyObject => Ok(object::new_plain_object(cx.rt())),
    };
    // The literal-site hook (M4-P0; filled by M4-P1 OBJ-ALLOC, `literal_site.rs`): a stub that
    // records nothing. Not for template objects (the realm's template registry keeps them).
    if kind != Lit::Template
        && let Ok(o) = r
    {
        crate::literal_site::miss(cx, fp, pc, kind, k, o);
    }
    ret(r)
}

fn array_literal(cx: &mut Cx, fp: *mut u64, k: u32) -> Res<u64> {
    array_from_boilerplate(cx, info(fp), k)
}

fn object_literal(cx: &mut Cx, fp: *mut u64, pc: *const u8, k: u32) -> Res<u64> {
    // A literal with nested shallow arrays, from the site's recorded shape (M4-P1 OBJ-ALLOC).
    if let Some(o) = crate::literal_site::cold_object(cx, fp, pc, k) {
        return Ok(o);
    }
    object_from_boilerplate(cx, info(fp), k)
}

/// The value of boilerplate element constant `ci`: a primitive constant, or a new array or
/// object for a nested boilerplate (`[[1, 2]]`, `{a: {b: 1}}`; the pool refers to the inner
/// boilerplate by index). `None` = an elision (the hole).
fn boilerplate_value(cx: &mut Cx, fi: &FunctionInfo, ci: u32) -> Res<Option<u64>> {
    match fi.constant_entry(ci) {
        Constant::ArrayBoilerplate(_) => array_from_boilerplate(cx, fi, ci).map(Some),
        Constant::ObjectBoilerplate(_) => object_from_boilerplate(cx, fi, ci).map(Some),
        _ => {
            let v = fi.constant(ci);
            Ok((v != HOLE).then_some(v))
        }
    }
}

fn array_from_boilerplate(cx: &mut Cx, fi: &FunctionInfo, k: u32) -> Res<u64> {
    let rt = cx.rt();
    // Nested boilerplates recurse once per literal level (bounded by the front-end depth cap).
    if !rt.native_stack_ok() {
        return stack_overflow(cx);
    }
    let Constant::ArrayBoilerplate(elems) = fi.constant_entry(k) else {
        return Err(not_implemented(cx, "array literal constant"));
    };
    let n = elems.len();
    // The elements kind first, so the array is born with its last shape and its last store.
    let (mut kind, mut nested) = (elements::kind::PACKED_INT32, false);
    for e in elems.iter() {
        kind = match e {
            // A computed element is a hole until code after the creation stores it.
            None => elements::holey(kind),
            Some(ci) => match fi.constant_entry(ci.0) {
                Constant::ArrayBoilerplate(_) | Constant::ObjectBoilerplate(_) => {
                    nested = true;
                    elements::join(kind, elements::kind::PACKED_ELEMENTS)
                }
                _ => match fi.constant(ci.0) {
                    HOLE => elements::holey(kind),
                    v => elements::join(kind, elements::value_kind(v)),
                },
            },
        };
    }
    if elements::storage(kind) == Some(elements::Storage::Values) {
        let is_nested = |ci: u32| {
            nested
                && matches!(
                    fi.constant_entry(ci),
                    Constant::ArrayBoilerplate(_) | Constant::ObjectBoilerplate(_)
                )
        };
        // The constants go in at once; `undefined` keeps the place of a nested literal up to its
        // turn. GC point: the constants live in the unit.
        let words = elems.iter().map(|e| match e {
            Some(ci) if is_nested(ci.0) => UNDEFINED,
            Some(ci) => fi.constant(ci.0),
            None => HOLE,
        });
        let a = new_array_of(rt, kind, n as u32, words);
        if nested {
            // `a` is a Rust local: the conservative stack scan keeps it alive across the nested
            // allocations. No JS runs, so nobody sees it before it is full.
            let e = object::cell(object::rd(object::cell(a), object::obj::ELEMENTS));
            for (i, ci) in elems.iter().enumerate() {
                if let Some(ci) = ci
                    && is_nested(ci.0)
                    && let Some(v) = boilerplate_value(cx, fi, ci.0)?
                {
                    object::wr(&rt.heap, e, elems_at(i), v);
                }
            }
        }
        return Ok(a);
    }
    let a = object::new_array(rt, n);
    for (i, e) in elems.iter().enumerate() {
        let Some(ci) = e else { continue };
        if let Some(v) = boilerplate_value(cx, fi, ci.0)? {
            object::array_set(rt, a, i as u32, v);
        }
    }
    object::array_set_length(rt, a, n as u32);
    Ok(a)
}

/// The byte offset of element `i` in an ELEMENTS cell.
const fn elems_at(i: usize) -> usize {
    object::elems::DATA + 8 * i
}

fn object_from_boilerplate(cx: &mut Cx, fi: &FunctionInfo, k: u32) -> Res<u64> {
    let rt = cx.rt();
    if !rt.native_stack_ok() {
        return stack_overflow(cx);
    }
    let Constant::ObjectBoilerplate(props) = fi.constant_entry(k) else {
        return Err(not_implemented(cx, "object literal constant"));
    };
    if let Some(shape) = shape_of_keys(rt, fi, props) {
        return object_of_shape(cx, fi, props, shape);
    }
    // One in-object slot per named key (H17 v0); index keys go to dictionary mode anyway.
    let named = props
        .iter()
        .filter(|(kc, _)| {
            let c = fi.constant(kc.0);
            object::is_string(c) && crate::key::array_index_of(c).is_none()
        })
        .count();
    let o = if named == 0 {
        object::new_plain_object(rt)
    } else {
        object::new_object_with_capacity(rt, rt.root(Root::ObjectPrototype), named)
    };
    for (kc, vc) in props.iter() {
        let key = conv::to_property_key(cx, fi.constant(kc.0))?;
        let v = match vc {
            Some(c) => boilerplate_value(cx, fi, c.0)?.unwrap_or(UNDEFINED),
            None => UNDEFINED,
        };
        property::define(cx, o, key, v)?;
    }
    Ok(o)
}

/// The entries of an object boilerplate: the constant of each key, and of its value (`None`: a
/// computed one).
type Props = [(ep9_bytecode::ConstIndex, Option<ep9_bytecode::ConstIndex>)];

/// The shape that the defines of [`object_from_boilerplate`] give the object of `props`, if each
/// step on the way is there already: an object with these keys was made before. `None` too for an
/// index key and for a key that comes twice: no step leads to them. GC point (the first shape).
fn shape_of_keys(rt: &Runtime, fi: &FunctionInfo, props: &Props) -> Option<u64> {
    if props.is_empty() || props.len() > object::obj::MAX_INOBJECT {
        return None;
    }
    let proto = rt.root(Root::ObjectPrototype);
    let mut s = shape::initial_shape(rt, proto, kinds::OBJECT, props.len() as u8);
    for (kc, _) in props {
        let key = fi.constant(kc.0);
        if !object::is_string(key) || !crate::string::is_atom(key) {
            return None;
        }
        s = shape::find_transition(s, key, object::attr::DEFAULT, crate::key::probe(key))?;
    }
    Some(s)
}

/// The object of the boilerplate `props` with its shape ([`shape_of_keys`]):
/// the define of key `i` with no setter and no other object in sight is a store into field `i`.
/// GC point: `shape` and `o` live in Rust locals (CSS).
fn object_of_shape(cx: &mut Cx, fi: &FunctionInfo, props: &Props, shape: u64) -> Res<u64> {
    let rt = cx.rt();
    // Every field is `undefined` first, as a computed value stays.
    let o = object::alloc_from_shape(rt, kinds::OBJECT, shape);
    let mut newest = true;
    for (i, (_, vc)) in props.iter().enumerate() {
        let Some(ci) = vc else { continue };
        let off = object::OBJECT_FIELD0 + 8 * i;
        let entry = fi.constant_entry(ci.0);
        let nested = matches!(
            entry,
            Constant::ArrayBoilerplate(_) | Constant::ObjectBoilerplate(_)
        );
        // A nested literal is a GC point: `o` is the newest cell (E2) only before the first one.
        newest &= !nested;
        let v = boilerplate_value(cx, fi, ci.0)?.unwrap_or(UNDEFINED);
        crate::field_rep::on_init_store(rt, shape, i, v);
        if newest {
            init(o, off, v);
        } else {
            object::wr(&rt.heap, o, off, v);
        }
    }
    Ok(o.to_value().to_bits())
}

/// GetTemplateObject (§13.2.8.4): one frozen array per site (its `raw` is frozen), cached per
/// function and constant. The current realm owns the object (its `[[TemplateMap]]`,
/// `realm::add_template`); the isolate map `Runtime::templates` holds it weakly, so a realm
/// that nothing reachable holds is collected with its template objects (X-REALM2). A cleared
/// handle is a miss.
fn template_object(cx: &mut Cx, fp: *mut u64, k: u32) -> Res<u64> {
    let rt = cx.rt();
    let fi = info(fp);
    // A function and its debug copy have one object (`debug/twin.rs`).
    let key = (crate::debug::origin(fi).addr(), k);
    let hit = rt.templates.borrow().get(&key).copied();
    if let Some(v) = hit.and_then(|h| rt.heap.weak(h)) {
        return Ok(v.to_bits());
    }
    let Constant::TemplateObject(parts) = fi.constant_entry(k) else {
        return Err(not_implemented(cx, "template object constant"));
    };
    let u = fi.loaded_unit().expect("a bytecode function");
    // SetIntegrityLevel(a, frozen) (§7.3.15) of a dense Array that only this function holds:
    // `[[PreventExtensions]]`, then the FROZEN level of its elements and its `length`
    // (`elements::set_integrity`). Its only named key is `raw` (attributes 0). GC point:
    // `a` lives in a Rust local (conservative scan, H10).
    let freeze = |a: u64| {
        property::prevent_extensions(rt, a);
        let done = crate::elements::set_integrity(rt, a, true);
        debug_assert!(done, "a template array has dense elements");
    };
    let cooked = object::new_array(rt, parts.len());
    for (i, (_, c)) in parts.iter().enumerate() {
        let v = c.map_or(UNDEFINED, |s| u.string(s.index()));
        object::array_set(rt, cooked, i as u32, v);
    }
    object::array_set_length(rt, cooked, parts.len() as u32);
    let raw = object::new_array(rt, parts.len());
    for (i, (r, _)) in parts.iter().enumerate() {
        object::array_set(rt, raw, i as u32, u.string(r.index()));
    }
    object::array_set_length(rt, raw, parts.len() as u32);
    // Perform ! SetIntegrityLevel(rawObj, frozen).
    freeze(raw);
    // Perform ! DefinePropertyOrThrow(template, "raw", PropertyDescriptor { [[Value]]:
    // rawObj, [[Writable]]: false, [[Enumerable]]: false, [[Configurable]]: false }).
    own_define(rt, cooked, rt.atom(Atom::Raw), raw, 0);
    // Perform ! SetIntegrityLevel(template, frozen).
    freeze(cooked);
    crate::realm::add_template(rt, cooked);
    let h = rt.heap.new_weak(val(cooked));
    let old = rt.templates.borrow_mut().insert(key, h);
    if let Some(old) = old {
        rt.heap.drop_weak(old);
    }
    Ok(cooked)
}

/// `CloneObject(source)`: `{...source}`.
#[cold]
#[inline(never)]
pub(crate) fn clone_object(cx: &mut Cx, fp: *mut u64, pc: *const u8, source: u64) -> u64 {
    enter(cx, fp, pc);
    let shape = super::clone::plain(source);
    let r = match shape.and_then(|s| super::clone::fields(cx.rt(), source, s, |_| false)) {
        Some(o) => Ok(o),
        None => {
            let o = object::new_plain_object(cx.rt());
            let copy = if shape.is_some() {
                copy_data_properties
            } else {
                copy_by_key
            };
            copy(cx, o, source, UNDEFINED).map(|()| o)
        }
    };
    // The literal-site hook of CloneObject (M4-P0; M4-P1 OBJ-ALLOC): a stub.
    if let Ok(o) = r {
        crate::literal_site::miss_clone(cx, fp, pc, source, o);
    }
    ret(r)
}
