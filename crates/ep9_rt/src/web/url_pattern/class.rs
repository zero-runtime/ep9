//! The class `URLPattern`: node's C++ BaseObject as a function of the old kind, with the shape of node
//! v24.22.1's (`src/node_url_pattern.cc`, MIT).
//!
//! ```text
//!  new URLPattern(..) ─► the prototype of new.target ─► make (../url_pattern.rs) ─► the instance with
//!      its state in the private field #state ─► the registry frees the slab entry of the state once the
//!      instance is collected (a throw before that frees it at once)
//!  the prototype: 8 getters and hasRegExpGroups (enumerable, not configurable, name ''), exec and test
//!      (enumerable), constructor, @@toStringTag
//! ```
//!
//! A receiver that is no URLPattern throws V8's TypeError "Illegal invocation": node's signature check.

use ep9_vm::{
    Args, Cx, HostTable, IntrinsicId, JsKey, JsObject, JsResult, Local, PropAttrs,
    PropertyDescriptor, Throw, WellKnownSymbol,
};

use super::super::class_data::{Data, first_object};
use super::super::class_errors::binding_error;
use super::{Match, exec, free, get, make, test};
use crate::keep;

/// The items of the record.
#[derive(Clone, Copy)]
enum Item {
    Class,
    /// The private name `#state`.
    State,
    Registry,
    /// The model objects of a component `{ groups, input }` and of a result.
    LikeComponent,
    LikeResult,
}

const ITEMS: usize = Item::LikeResult as usize + 1;

/// The key of a result for each component of [`Match`], and its place in the result: node's dictionary
/// template has its keys in the order of their names, with `inputs` at [`INPUTS`].
const RESULT: [(&str, usize); 8] = [
    ("protocol", 6),
    ("username", 8),
    ("password", 3),
    ("hostname", 1),
    ("port", 5),
    ("pathname", 4),
    ("search", 7),
    ("hash", 0),
];
const INPUTS: usize = 2;
const KEYS: usize = RESULT.len() + 1;

fn pattern_class(t: &mut HostTable) {
    const GETTER: PropAttrs = PropAttrs {
        writable: false,
        enumerable: true,
        configurable: false,
    };
    t.function_class("URLPattern", 0, new_pattern);
    // (the order of the arms of `get`)
    getter::<0>(t, "protocol", GETTER);
    getter::<1>(t, "username", GETTER);
    getter::<2>(t, "password", GETTER);
    getter::<3>(t, "hostname", GETTER);
    getter::<4>(t, "port", GETTER);
    getter::<5>(t, "pathname", GETTER);
    getter::<6>(t, "search", GETTER);
    getter::<7>(t, "hash", GETTER);
    getter::<8>(t, "hasRegExpGroups", GETTER);
    t.method("exec", 0, exec_method).enumerable();
    t.method("test", 0, test_method).enumerable();
    t.constructor();
    t.text(WellKnownSymbol::TO_STRING_TAG, "URLPattern");
}

fn getter<const WHICH: usize>(t: &mut HostTable, name: &'static str, attrs: PropAttrs) {
    t.getter(name, get_part::<WHICH>)
        .attrs(attrs)
        .named("")
        .constructs();
}

/// Makes the class, puts it in the record `K.mods["ep9:url"]` (`node:url` exports it, and structuredClone
/// refuses an instance) and defines the global (node's data property: writable, not enumerable,
/// configurable). After `url::install`: the record is there. Gives the private name that each instance has.
pub(in crate::web) fn install<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsKey>> {
    let data = Data::new::<ITEMS>(cx);
    let name = cx.new_private_name("#state");
    data.put(cx, Item::State as u64, name.value())?;
    let class = cx.new_host_class(pattern_class, data.value(), None)?;
    data.put(cx, Item::Class as u64, class)?;
    let record = keep::mods_get(cx, k, super::super::url::RECORD)?;
    let Some(record) = record.and_then(|r| r.as_object()) else {
        return Err(super::super::url::broken_record(cx));
    };
    cx.create_data_property_or_throw(record, "URLPattern", class)?;
    let g = cx.global();
    let own = PropertyDescriptor::data(class.into(), true, false, true);
    cx.define_property_or_throw(g, "URLPattern", own)?;
    Ok(name)
}

/// The state of the instance `this`.
fn state_of<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: &Args<'s>) -> JsResult<Local<'s>> {
    let name = Data::of(cx, args)?.key(cx, Item::State as u64)?;
    match cx.private_get(this, name) {
        Some(state) => Ok(state),
        None => Err(cx.throw_type_error("Illegal invocation")),
    }
}

/// `new URLPattern(..)`.
fn new_pattern<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(new_target) = new_target.as_object() else {
        let text = "Cannot call constructor without `new`";
        return Err(binding_error(cx, text, "ERR_CONSTRUCT_CALL_REQUIRED", &[]));
    };
    let data = Data::of(cx, &args)?;
    let proto = cx.get_prototype_from_constructor(new_target, IntrinsicId::ObjectPrototype)?;
    let registry = registry(cx, data)?;
    let name = data.key(cx, Item::State as u64)?;
    let state = make(cx, &args)?;
    match instance(cx, (proto, name, state), registry) {
        Ok(o) => Ok(o.into()),
        Err(t) => Err(free_after(cx, state, t)),
    }
}

/// The instance with the state `state`; no code of the program runs.
fn instance<'s>(
    cx: &mut Cx<'s>,
    (proto, name, state): (Local<'s, JsObject>, Local<'s, JsKey>, Local<'s>),
    registry: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_private_object(proto, name, state);
    let id = match state.as_array() {
        Some(list) => cx.get_index(list, 0)?,
        None => state,
    };
    cx.finalization_registry_register(registry, o, id, Local::undefined())?;
    Ok(o)
}

/// Frees the slab entry of `state` after the throw `t`: no callback would.
#[cold]
fn free_after<'s>(cx: &mut Cx<'s>, state: Local<'s>, t: Throw) -> Throw {
    let e = match cx.catch_exception(t) {
        Ok(e) => e,
        // A termination: the entry stays, memory only.
        Err(t) => return t,
    };
    match free(cx, state) {
        Ok(()) => cx.throw(e),
        Err(t) => t,
    }
}

/// The place of the registry: an object that each realm has and that no JS code gets (ECMA-262
/// 27.1.6.2), as for `K` of `keep.rs`, which has another symbol. A dead registry runs no callback, and a
/// program can drop each holder of the class: the slab entries of its last instances would stay.
const HIDDEN: IntrinsicId = IntrinsicId::AsyncFromSyncIteratorPrototype;
const HIDDEN_KEY: WellKnownSymbol = WellKnownSymbol::MATCH;

/// The registry that frees the slab entry of a collected instance, made with the first instance.
fn registry<'s>(cx: &mut Cx<'s>, data: Data<'s>) -> JsResult<Local<'s, JsObject>> {
    if let Some(registry) = data.item(cx, Item::Registry as u64).as_object() {
        return Ok(registry);
    }
    let cleanup = cx.new_builtin_closure(collected, "", 1, Local::undefined());
    let proto = cx.intrinsic(IntrinsicId::FinalizationRegistryPrototype);
    let registry = cx.new_finalization_registry(proto, cleanup);
    let hidden = cx.intrinsic(HIDDEN);
    let key = cx.well_known_symbol(HIDDEN_KEY);
    let fixed = PropertyDescriptor::data(registry.into(), false, false, false);
    cx.define_property_or_throw(hidden, key, fixed)?;
    data.put(cx, Item::Registry as u64, registry)?;
    Ok(registry)
}

/// The callback of the registry; its argument is the id.
fn collected<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    free(cx, args.get(0))?;
    Ok(Local::undefined())
}

fn get_part<'s, const WHICH: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = state_of(cx, this, &args)?;
    get(cx, state, WHICH)
}

/// `test(input, baseURL)`.
fn test_method<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = state_of(cx, this, &args)?;
    Ok(Local::boolean(test(cx, state, &args)?))
}

/// `exec(input, baseURL)`: null, or the object of node's `URLPatternResult::ToJSValue`: a null prototype,
/// and the keys in the order of node's dictionary template.
fn exec_method<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = state_of(cx, this, &args)?;
    let Some(Match { components, inputs }) = exec(cx, state, &args)? else {
        return Ok(Local::null());
    };
    let data = Data::of(cx, &args)?;
    let mut values = [inputs; KEYS];
    for ((_, place), pair) in RESULT.into_iter().zip(components) {
        let part = component(cx, data, pair)?;
        if let Some(slot) = values.get_mut(place) {
            *slot = part.into();
        }
    }
    let like = data.item(cx, Item::LikeResult as u64).as_object();
    if let Some(o) = like.and_then(|like| cx.new_object_from(like, &values)) {
        return Ok(o.into());
    }
    let mut names = ["inputs"; KEYS];
    for (name, place) in RESULT {
        if let Some(slot) = names.get_mut(place) {
            *slot = name;
        }
    }
    debug_assert_eq!(names.get(INPUTS), Some(&"inputs"));
    let mut fields = [(cx.key("inputs"), inputs); KEYS];
    for ((slot, name), v) in fields.iter_mut().zip(names).zip(values) {
        *slot = (cx.key(name), v);
    }
    let o = first_object(cx, Local::null(), &fields)?;
    model(cx, data, Item::LikeResult, o)?;
    Ok(o.into())
}

/// One component of a result (node's `URLPatternComponentResult::ToJSObject`).
fn component<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    pair: [Local<'s>; 2],
) -> JsResult<Local<'s, JsObject>> {
    let like = data.item(cx, Item::LikeComponent as u64).as_object();
    if let Some(o) = like.and_then(|like| cx.new_object_from(like, &pair)) {
        return Ok(o);
    }
    let [groups, input] = pair;
    let proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let fields = [(cx.key("groups"), groups), (cx.key("input"), input)];
    let o = cx.new_template(proto, &fields);
    model(cx, data, Item::LikeComponent, o)?;
    Ok(o)
}

/// Keeps a model object with the form of `o`, which no program gets. (With `o` itself a program could
/// change its shape, and its values would live on.)
fn model<'s>(cx: &mut Cx<'s>, data: Data<'s>, item: Item, o: Local<'s, JsObject>) -> JsResult<()> {
    let no = [Local::undefined(); KEYS];
    let count = match item {
        Item::LikeComponent => 2,
        _ => KEYS,
    };
    if let Some(like) = cx.new_object_from(o, no.get(..count).unwrap_or_default()) {
        data.put(cx, item as u64, like)?;
    }
    Ok(())
}
