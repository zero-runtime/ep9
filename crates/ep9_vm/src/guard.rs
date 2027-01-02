//! The guarded global object of a realm: the host answers its internal methods.
//!
//! ```text
//!   Cx::guard_global(I, hooks, data) ─► W
//!
//!   REALM.GLOBAL_OBJECT ─► W   a PROXY cell. Its handler slot holds an ELEMENTS cell with `data`: no code of a
//!                       │      program can make such a handler, so this kind test tells W from each other proxy.
//!                       ▼
//!                       I      the ordinary object that `create_realm` made: the builtins, the realm key, the
//!                              var bindings of scripts
//! ```
//!
//! Each internal method of W for a key calls one function of [`GlobalHooks`]; the others go to I. All code that reads
//! or writes the global object by its storage takes I ([`storage`]). The inline caches keep no case for W: a global
//! name of the realm is a call of a hook at each use.
//!
//! The one user is `node:vm` (`createContext(sandbox)`): node gives such a context a global object whose properties
//! are those of the sandbox first (V8's property interceptors).

use crate::abi::{self, JsKey, JsObject, Local, PropertyDescriptor};
use crate::descriptor::Desc;
use crate::error::{Part::Key, Part::Text, bounded_message, throw_error};
use crate::frame::NULL;
use crate::interp::Cx;
use crate::object::{self, realmf};
use crate::runtime::{Root, Runtime};
use crate::{IntrinsicId, JsResult, kinds, proxy, realm};

/// The three parts of a guarded global object, for a hook.
#[derive(Clone, Copy, Debug)]
pub struct Guarded<'s> {
    /// The object that the code of the realm has.
    pub outer: Local<'s, JsObject>,
    /// The ordinary object behind it.
    pub inner: Local<'s, JsObject>,
    /// The value of [`abi::Cx::guard_global`].
    pub data: Local<'s>,
}

/// The internal methods of a guarded global object that the host answers (§10.1.5 to §10.1.11).
#[derive(Debug)]
pub struct GlobalHooks {
    /// `[[GetOwnProperty]]`: a complete descriptor.
    pub own: for<'s> fn(
        &mut abi::Cx<'s>,
        &Guarded<'s>,
        Local<'s, JsKey>,
    ) -> JsResult<Option<PropertyDescriptor<'s>>>,
    /// `[[DefineOwnProperty]]`.
    pub define: for<'s> fn(
        &mut abi::Cx<'s>,
        &Guarded<'s>,
        Local<'s, JsKey>,
        PropertyDescriptor<'s>,
    ) -> JsResult<bool>,
    /// `[[HasProperty]]`.
    pub has: for<'s> fn(&mut abi::Cx<'s>, &Guarded<'s>, Local<'s, JsKey>) -> JsResult<bool>,
    /// Whether a name is a binding of the realm: a strict store to one that is none is a ReferenceError.
    pub binds: for<'s> fn(&mut abi::Cx<'s>, &Guarded<'s>, Local<'s, JsKey>) -> JsResult<bool>,
    /// `[[HasProperty]]` and `[[Get]]` in one: `None` if there is no property. The last value is the receiver.
    #[allow(clippy::type_complexity)]
    pub get: for<'s> fn(
        &mut abi::Cx<'s>,
        &Guarded<'s>,
        Local<'s, JsKey>,
        Local<'s>,
    ) -> JsResult<Option<Local<'s>>>,
    /// `[[Set]]`: the value, then the receiver.
    pub set: for<'s> fn(
        &mut abi::Cx<'s>,
        &Guarded<'s>,
        Local<'s, JsKey>,
        Local<'s>,
        Local<'s>,
    ) -> JsResult<bool>,
    /// `[[Delete]]`.
    pub delete: for<'s> fn(&mut abi::Cx<'s>, &Guarded<'s>, Local<'s, JsKey>) -> JsResult<bool>,
    /// `[[OwnPropertyKeys]]`: an array of keys with no key twice.
    pub keys:
        for<'s> fn(&mut abi::Cx<'s>, &Guarded<'s>) -> JsResult<Local<'s, crate::abi::JsArray>>,
}

type Res<T> = JsResult<T>;

/// Whether the handler `h` of a proxy is the mark of a guarded global object.
#[inline(always)]
pub(crate) fn is_mark(h: u64) -> bool {
    h != NULL && kinds::cell_kind(h) == kinds::ELEMENTS.get()
}

/// Whether the object `p` is a guarded global object.
#[inline]
pub(crate) fn is_guarded(p: u64) -> bool {
    proxy::is_proxy(p) && is_mark(proxy::handler(p))
}

/// The object with the storage of the global object `g`: `g`, or the one behind a guarded one.
#[inline]
pub(crate) fn storage(g: u64) -> u64 {
    match is_guarded(g) {
        true => proxy::target(g),
        false => g,
    }
}

/// Runs a hook of the guarded global object `p`. GC point, runs JS.
#[inline(always)]
fn with<R>(
    cx: &mut Cx,
    p: u64,
    f: impl for<'s> FnOnce(&mut abi::Cx<'s>, &GlobalHooks, &Guarded<'s>) -> Res<R>,
) -> Res<R> {
    if !cx.rt().native_stack_ok() {
        return crate::error::stack_overflow(cx);
    }
    let hooks = cx
        .rt()
        .global_hooks
        .get()
        .expect("a guarded global object has hooks");
    let of = Guarded {
        outer: Local::from_bits(p),
        inner: Local::from_bits(proxy::target(p)),
        data: Local::from_bits(object::list_get(proxy::handler(p), 0)),
    };
    f(&mut abi::Cx::new(cx), hooks, &of)
}

/// The value of the property `key` for `receiver`; `None`: there is none. GC point.
pub(crate) fn get(cx: &mut Cx, p: u64, key: u64, receiver: u64) -> Res<Option<u64>> {
    let (key, r) = (Local::from_bits(key), Local::from_bits(receiver));
    with(cx, p, |cx, h, of| {
        Ok((h.get)(cx, of, key, r)?.map(|v| v.bits()))
    })
}

pub(crate) fn has(cx: &mut Cx, p: u64, key: u64) -> Res<bool> {
    with(cx, p, |cx, h, of| (h.has)(cx, of, Local::from_bits(key)))
}

pub(crate) fn binds(cx: &mut Cx, p: u64, key: u64) -> Res<bool> {
    with(cx, p, |cx, h, of| (h.binds)(cx, of, Local::from_bits(key)))
}

pub(crate) fn set(cx: &mut Cx, p: u64, key: u64, v: u64, receiver: u64) -> Res<bool> {
    let (key, v, r) = (
        Local::from_bits(key),
        Local::from_bits(v),
        Local::from_bits(receiver),
    );
    with(cx, p, |cx, h, of| (h.set)(cx, of, key, v, r))
}

pub(crate) fn delete(cx: &mut Cx, p: u64, key: u64) -> Res<bool> {
    with(cx, p, |cx, h, of| (h.delete)(cx, of, Local::from_bits(key)))
}

pub(crate) fn define(cx: &mut Cx, p: u64, key: u64, desc: Desc) -> Res<bool> {
    let desc = PropertyDescriptor::from_desc(desc);
    with(cx, p, |cx, h, of| {
        (h.define)(cx, of, Local::from_bits(key), desc)
    })
}

pub(crate) fn own(cx: &mut Cx, p: u64, key: u64) -> Res<Option<Desc>> {
    with(cx, p, |cx, h, of| {
        Ok((h.own)(cx, of, Local::from_bits(key))?.map(PropertyDescriptor::to_desc))
    })
}

pub(crate) fn keys(cx: &mut Cx, p: u64) -> Res<u64> {
    with(cx, p, |cx, h, of| Ok((h.keys)(cx, of)?.bits()))
}

/// HasProperty and `[[Get]]` of the global object `g` for a name of the code: `None` if it is no binding. GC point.
pub(crate) fn read_name(cx: &mut Cx, g: u64, name: u64) -> Res<Option<u64>> {
    if is_guarded(g) {
        return get(cx, g, name, g);
    }
    match crate::property::try_has_property(cx, g, name)? {
        true => crate::property::get(cx, g, name).map(Some),
        false => Ok(None),
    }
}

/// Whether `name` is a binding of the global object `g`, for a strict store. GC point.
pub(crate) fn has_name(cx: &mut Cx, g: u64, name: u64) -> Res<bool> {
    match is_guarded(g) {
        true => binds(cx, g, name),
        false => crate::property::try_has_property(cx, g, name),
    }
}

/// A store of `v` to the bare name `name` of the guarded global object `g`. GC point.
pub(crate) fn store_name(cx: &mut Cx, g: u64, name: u64, v: u64, strict: bool) -> Res<()> {
    if !set(cx, g, name, v, g)?
        && strict
        && let Some(t) = refused(cx, g, name, Refused::StoreByName)
    {
        return Err(t);
    }
    Ok(())
}

/// The TypeError of a strict store or delete of `key` that the guarded global object `p` refused, or `None`: V8 is
/// silent about a delete that the host refused. GC point.
pub(crate) fn refused(cx: &mut Cx, p: u64, key: u64, op: Refused) -> Option<ep9_value::Throw> {
    let own = crate::object::own_get(proxy::target(p), key);
    let read_only =
        own.is_some_and(|(_, a)| a & (object::attr::WRITABLE | object::attr::ACCESSOR) == 0);
    // (a bare name is of the object behind the one that `this` is)
    let of = match op {
        Refused::StoreByName => "[object Object]",
        _ => "[object global]",
    };
    let parts = match op {
        Refused::Delete if own.is_none() => return None,
        Refused::Delete => [
            Text("Cannot delete property '"),
            Key(key),
            Text("' of "),
            Text(of),
            Text(""),
        ],
        // (the store ends at the receiver, as a definition)
        _ if !read_only => [
            Text("Cannot redefine property: "),
            Key(key),
            Text(""),
            Text(""),
            Text(""),
        ],
        _ => {
            let before = Text("Cannot assign to read only property '");
            [before, Key(key), Text("' of object '"), Text(of), Text("'")]
        }
    };
    let text = bounded_message(&parts);
    Some(throw_error(cx, crate::ErrorKind::TypeError, &text))
}

/// What [`refused`] is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    Store,
    StoreByName,
    Delete,
}

/// CreateGlobalFunctionBinding for a function declaration of a script whose global object `p` is guarded, as V8 does
/// it with interceptors: the value goes through `[[Set]]`, and the var binding on the object behind it. GC point.
pub(crate) fn declare_function(cx: &mut Cx, p: u64, name: u64, f: u64) -> Res<()> {
    let attrs = object::attr::WRITABLE | object::attr::ENUMERABLE;
    let inner = proxy::target(p);
    set(cx, p, name, f, p)?;
    crate::property::define_own_property(cx, inner, name, Desc::data(f, attrs)).map(drop)
}

/// The body of [`abi::Cx::guard_global`]. GC point.
pub(crate) fn guard(
    cx: &mut Cx,
    inner: u64,
    hooks: &'static GlobalHooks,
    data: u64,
) -> Option<u64> {
    let rt = cx.rt();
    let record = realm::of_global(rt, inner).filter(|_| !proxy::is_proxy(inner))?;
    if record == cx.realm {
        return None;
    }
    rt.global_hooks.set(Some(hooks));
    // GC point: `inner`, `data` and `record` live in Rust locals.
    let mark = object::new_list_of(rt, [data]);
    let outer = proxy::new_guarded(rt, inner, mark);
    object::record_set(rt, record, realmf::GLOBAL_OBJECT, outer);
    // (`realm::switch` takes the global object from the list of the intrinsics)
    let list = object::record_get(record, realmf::INTRINSICS);
    object::list_set(rt, list, IntrinsicId::GlobalObject as usize, outer);
    Some(outer)
}

/// Runs `f`, which writes the storage of the current global object through `Root::GlobalObject`.
pub(crate) fn with_storage<R>(rt: &Runtime, f: impl FnOnce() -> R) -> R {
    let g = rt.root(Root::GlobalObject);
    let inner = storage(g);
    if inner == g {
        return f();
    }
    rt.set_root(Root::GlobalObject, inner);
    let r = f();
    rt.set_root(Root::GlobalObject, g);
    r
}
