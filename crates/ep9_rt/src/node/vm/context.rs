//! The contexts of `node:vm`. A context is a realm. Its global object W is not the sandbox S that the program gives to
//! `createContext` (as in node: `vm.runInContext('this', ctx) !== ctx`). W answers as V8's global object does with the
//! property interceptors of node (`src/node_contextify.cc`, v24.22.1, MIT: `THIRD-PARTY-LICENSE`, "Node.js"):
//!
//! ```text
//!   W   a guarded global object (`Cx::guard_global`): its internal methods are the functions [`HOOKS`]
//!       get, has   S first (with its prototype chain), then I. A read that gives S gives W
//!       set        S, then I too; a name that one of them holds read-only: I alone, where the write fails or adds
//!       define     S and I
//!       delete     S; I too, if S let the property go
//!       own        S, else I
//!       keys       the names of I, then those of S
//!   I   the ordinary global object of the realm behind W: the builtins, and each `var` and function of a script
//! ```
//!
//! So S gets a `var` when the code gives it a value, as in node: `var j` with no value is on I only.
//!
//! | Value | Realm |
//! |---|---|
//! | the record of a context ([`Part`]) | the realm of `node:vm` (no code of a context gets one) |
//! | W, I and what is on it | the realm of the context |

use ep9_vm::{
    Args, Cx, GlobalHooks, Guarded, IntrinsicId, JsArray, JsKey, JsObject, JsResult, Local,
    ObjectClass, PropertyDescriptor,
};

use super::{Data, VmItem, memory};
use crate::node::crypto::calls::type_error;

/// The methods of the console of a new context. A V8 context has a `console` whose methods do nothing when no
/// inspector is attached (node 24 prints nothing for `vm.runInNewContext('console.log(1)')`; the e2e program
/// `vm/new_context_console.js`).
const CONSOLE: &[&str] = &[
    "debug",
    "error",
    "info",
    "log",
    "warn",
    "dir",
    "dirxml",
    "table",
    "trace",
    "group",
    "groupCollapsed",
    "groupEnd",
    "clear",
    "count",
    "countReset",
    "assert",
    "profile",
    "profileEnd",
    "time",
    "timeLog",
    "timeEnd",
    "timeStamp",
    "context",
];

/// A host function that does nothing (the console methods of a new context).
fn noop<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

/// A new realm (all builtin tables) with V8's no-op `console` (writable, not enumerable, configurable) and the
/// stack trace API of the realm (`stack.rs`: its own `Error.captureStackTrace` and `Error.stackTraceLimit`; no
/// `Error.prepareStackTrace`, as in node): its global object. `strings` false: `codeGeneration.strings: false`
/// ([`super::refuse_strings`]).
fn new_realm<'s>(cx: &mut Cx<'s>, strings: bool) -> JsResult<Local<'s, JsObject>> {
    let k = crate::keep::of_global(cx)?;
    let main_global = crate::keep::main_global(cx)?;
    let main = crate::node::stack::Main::of(cx)?;
    let g = cx.create_realm()?;
    cx.with_realm(g, |cx| {
        crate::keep::hide(cx, k)?;
        crate::keep::set_own(cx, crate::keep::Own::MainGlobal, main_global)?;
        crate::node::stack::install(cx, Some(main))?;
        let console = cx.new_object();
        for name in CONSOLE {
            let f = cx.new_builtin_closure(noop, name, 0, Local::undefined());
            cx.create_data_property_or_throw(console, *name, f)?;
        }
        if !strings {
            super::refuse_strings(cx, g)?;
        }
        let hidden = |v: Local<'s>| PropertyDescriptor::data(v, true, false, true);
        if crate::node::v8::has_flag("expose-gc") {
            let gc = cx.new_builtin_closure(crate::globals::gc, "gc", 0, Local::undefined());
            cx.define_property_or_throw(g, "gc", hidden(gc.into()))?;
        }
        cx.define_property_or_throw(g, "console", hidden(console.into()))
    })?;
    Ok(g)
}

/// The places of the record of a context.
#[derive(Clone, Copy)]
enum Part {
    /// W; I for a context of `DONT_CONTEXTIFY`.
    Global = 0,
}

/// The record of a context.
#[derive(Clone, Copy)]
pub(super) struct VmContext<'s>(Local<'s, JsArray>);

impl<'s> VmContext<'s> {
    fn part(self, cx: &Cx<'s>, part: Part) -> Local<'s> {
        let v = cx.dense_element(self.0, part as u64);
        v.unwrap_or(Local::undefined())
    }

    pub(super) fn global(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
        match self.part(cx, Part::Global).as_object() {
            Some(g) => Ok(g),
            None => Err(type_error(cx, "ep9_rt vm: a context with no global object")),
        }
    }
}

fn contexts<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Local<'s>> {
    super::kept(cx, data, VmItem::Contexts, |cx| {
        let proto = cx.intrinsic(IntrinsicId::WeakMapPrototype);
        Ok(cx.new_collection(proto, ObjectClass::WeakMap).into())
    })
}

/// The context of a sandbox, or of the global object of a context of `DONT_CONTEXTIFY`.
pub(super) fn find<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    v: Local<'s>,
) -> JsResult<Option<VmContext<'s>>> {
    if !v.is_object() {
        return Ok(None);
    }
    let contexts = contexts(cx, data)?;
    let record = cx.collection_get(contexts, ObjectClass::WeakMap, v)?;
    Ok(record.and_then(|r| r.as_array()).map(VmContext))
}

/// Makes a context for `sandbox`, or one with no sandbox: the object that `createContext` gives.
pub(super) fn make<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    sandbox: Option<Local<'s, JsObject>>,
    options: super::NewContext,
) -> JsResult<Local<'s, JsObject>> {
    let inner = new_realm(cx, options.strings)?;
    let global = match sandbox {
        None => inner,
        Some(s) => match cx.guard_global(inner, &HOOKS, s) {
            Some(outer) => {
                let itself = PropertyDescriptor::data(outer.into(), true, false, true);
                cx.define_property_or_throw(inner, "globalThis", itself)?;
                outer
            }
            None => return Err(type_error(cx, "ep9_rt vm: a realm with no global object")),
        },
    };
    let context = cx.new_record(&[global.into()]);
    memory::note(cx, global)?;
    let contexts = contexts(cx, data)?;
    let of = sandbox.unwrap_or(global);
    cx.collection_set(contexts, ObjectClass::WeakMap, of, context)?;
    Ok(of)
}

// ---- the hooks ------------------------------------------------------------------------------------

static HOOKS: GlobalHooks = GlobalHooks {
    own,
    define,
    has,
    binds,
    get,
    set,
    delete,
    keys,
};

/// S, the sandbox.
fn sandbox<'s>(cx: &mut Cx<'s>, of: &Guarded<'s>) -> JsResult<Local<'s, JsObject>> {
    match of.data.as_object() {
        Some(s) => Ok(s),
        None => Err(type_error(cx, "ep9_rt vm: a context with no sandbox")),
    }
}

/// `PropertyQueryCallback`: of S the own properties only.
fn has<'s>(cx: &mut Cx<'s>, of: &Guarded<'s>, key: Local<'s, JsKey>) -> JsResult<bool> {
    let s = sandbox(cx, of)?;
    Ok(cx.has_own_property(s, key)? || cx.has_property(of.inner, key)?)
}

/// What `PropertySetterCallback` takes as declared.
fn binds<'s>(cx: &mut Cx<'s>, of: &Guarded<'s>, key: Local<'s, JsKey>) -> JsResult<bool> {
    let s = sandbox(cx, of)?;
    Ok(cx.has_property(s, key)? || cx.has_property(of.inner, key)?)
}

/// `PropertyGetterCallback`.
fn get<'s>(
    cx: &mut Cx<'s>,
    of: &Guarded<'s>,
    key: Local<'s, JsKey>,
    receiver: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    let s = sandbox(cx, of)?;
    match cx.find_property(s, key, s)? {
        Some(v) if v.is_same_bits(&s) => Ok(Some(of.outer.into())),
        Some(v) => Ok(Some(v)),
        None => cx.find_property(of.inner, key, receiver),
    }
}

/// What V8's `GetRealNamedPropertyAttributes` tells of a property on the chain of an object.
#[derive(Clone, Copy, Default)]
struct Found {
    is_declared: bool,
    read_only: bool,
    fixed: bool,
}

/// The first property `key` on the chain of `o`.
fn found<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, key: Local<'s, JsKey>) -> JsResult<Found> {
    let (mut at, mut hops) = (o, 0);
    loop {
        if let Some(d) = cx.get_own_property(at, key)? {
            return Ok(Found {
                is_declared: true,
                read_only: d.writable == Some(false),
                fixed: d.configurable == Some(false),
            });
        }
        match cx.prototype_walk_step(at, &mut hops)?.as_object() {
            Some(above) => at = above,
            None => return Ok(Found::default()),
        }
    }
}

/// `PropertySetterCallback`, then the store to I. (A strict store to a name that is nowhere never comes here.)
fn set<'s>(
    cx: &mut Cx<'s>,
    of: &Guarded<'s>,
    key: Local<'s, JsKey>,
    v: Local<'s>,
    receiver: Local<'s>,
) -> JsResult<bool> {
    if !receiver.is_same_bits(&of.outer) {
        // (W is a prototype of the receiver)
        return cx.set_with_receiver(of.inner, key, v, receiver);
    }
    let s = sandbox(cx, of)?;
    let on_inner = found(cx, of.inner, key)?;
    let on_sandbox = found(cx, s, key)?;
    let is_new = !on_inner.is_declared && !on_sandbox.is_declared;
    let only_inner =
        on_inner.read_only || on_sandbox.read_only || is_new && key.value().is_symbol();
    if !only_inner {
        cx.set(s, key, v, false)?;
        if on_sandbox.is_declared
            && let Some(d) = cx.get_own_property(s, key)?
            && d.is_accessor()
        {
            return Ok(true);
        }
    }
    let own = cx.get_own_property(of.inner, key)?;
    if on_sandbox.read_only
        && own.is_none()
        && let Some(d) = cx.get_own_property(s, key)?
        && d.writable == Some(false)
    {
        return Ok(false);
    }
    // (an own setter of I gets W; no other receiver would keep the store on I)
    let receiver = match own.is_some_and(|d| d.is_accessor()) {
        true => of.outer,
        false => of.inner,
    };
    cx.set_with_receiver(of.inner, key, v, receiver)
}

/// `PropertyDescriptorCallback`.
fn own<'s>(
    cx: &mut Cx<'s>,
    of: &Guarded<'s>,
    key: Local<'s, JsKey>,
) -> JsResult<Option<PropertyDescriptor<'s>>> {
    let s = sandbox(cx, of)?;
    match cx.get_own_property(s, key)? {
        Some(d) => Ok(Some(d)),
        None => cx.get_own_property(of.inner, key),
    }
}

/// `PropertyDefinerCallback`, then the definition on I.
fn define<'s>(
    cx: &mut Cx<'s>,
    of: &Guarded<'s>,
    key: Local<'s, JsKey>,
    d: PropertyDescriptor<'s>,
) -> JsResult<bool> {
    let s = sandbox(cx, of)?;
    let on_inner = found(cx, of.inner, key)?;
    if !(on_inner.is_declared && on_inner.read_only && on_inner.fixed) {
        let undefined = Local::undefined();
        let mut for_sandbox = d;
        // (only `enumerable` or `configurable`: V8 gives a data property its value back)
        let only_flags = !d.is_data() && (d.enumerable.is_some() || d.configurable.is_some());
        if d.is_accessor() {
            for_sandbox.get = Some(d.get.unwrap_or(undefined));
            for_sandbox.set = Some(d.set.unwrap_or(undefined));
        } else if !(only_flags && own(cx, of, key)?.is_some_and(|now| now.is_data())) {
            for_sandbox.value = Some(d.value.unwrap_or(undefined));
        }
        cx.define_own_property(s, key, for_sandbox)?;
    }
    match own(cx, of, key)? {
        Some(now) if !fits(cx, &d, &now) => Ok(false),
        _ => cx.define_own_property(of.inner, key, d),
    }
}

/// Whether the definition `d` can change the property `now` (§10.1.6.3, steps 3 to 5).
fn fits<'s>(cx: &Cx<'s>, d: &PropertyDescriptor<'s>, now: &PropertyDescriptor<'s>) -> bool {
    if now.configurable != Some(false) {
        return true;
    }
    let same = |new: Option<Local<'s>>, old: Option<Local<'s>>| {
        new.is_none_or(|v| cx.same_value(v, old.unwrap_or(Local::undefined())))
    };
    let kind = match (d.is_accessor(), now.is_accessor()) {
        (true, false) => false,
        (false, true) => !d.is_data(),
        (_, true) => same(d.get, now.get) && same(d.set, now.set),
        (_, false) if now.writable == Some(false) => {
            d.writable != Some(true) && same(d.value, now.value)
        }
        _ => true,
    };
    kind && d.configurable != Some(true) && d.enumerable.is_none_or(|e| now.enumerable == Some(e))
}

/// `PropertyDeleterCallback`.
fn delete<'s>(cx: &mut Cx<'s>, of: &Guarded<'s>, key: Local<'s, JsKey>) -> JsResult<bool> {
    let s = sandbox(cx, of)?;
    Ok(cx.delete(s, key)? && cx.delete(of.inner, key)?)
}

/// The own keys of I, and those of S with `PropertyEnumeratorCallback` and `IndexedPropertyEnumeratorCallback`: the
/// indices, the names and then the symbols.
fn keys<'s>(cx: &mut Cx<'s>, of: &Guarded<'s>) -> JsResult<Local<'s, JsArray>> {
    let s = sandbox(cx, of)?;
    let lists = [cx.own_property_keys(of.inner)?, cx.own_property_keys(s)?];
    let proto = cx.intrinsic(IntrinsicId::SetPrototype);
    let seen = cx.new_collection(proto, ObjectClass::Set);
    let all = cx.new_array();
    let mut n = 0;
    for kind in [KeyKind::Index, KeyKind::Name, KeyKind::Symbol] {
        for list in lists {
            for i in 0..cx.array_length(list).unwrap_or(0) {
                cx.poll_interrupt()?;
                let key = cx.dense_element(list, i).unwrap_or(Local::undefined());
                if KeyKind::of(cx, key) != kind || cx.collection_has(seen, ObjectClass::Set, key)? {
                    continue;
                }
                cx.collection_set(seen, ObjectClass::Set, key, key)?;
                cx.put_element(all, n, key, 8)?;
                n += 1;
            }
        }
    }
    Ok(all)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyKind {
    Index,
    Name,
    Symbol,
}

impl KeyKind {
    fn of<'s>(cx: &mut Cx<'s>, key: Local<'s>) -> KeyKind {
        if key.is_symbol() {
            return KeyKind::Symbol;
        }
        match cx.as_key(key).and_then(|k| cx.key_index(k)) {
            Some(_) => KeyKind::Index,
            None => KeyKind::Name,
        }
    }
}
