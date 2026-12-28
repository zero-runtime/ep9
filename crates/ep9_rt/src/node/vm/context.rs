//! The contexts of `node:vm`. A context is a realm. Its global object G is not the sandbox S that the program
//! gives to `createContext` (as in node: `vm.runInContext('this', ctx) !== ctx`). They are joined so:
//!
//! ```text
//!   own key k of S       G.k is an accessor that reads and writes S.k (a forwarder), made or
//!                        removed on each entry into the context; `var k` keeps it
//!   any other name       G's prototype is a Proxy P: its traps look in S (with S's prototype
//!                        chain) first, then in the realm's Object.prototype; a write of a name
//!                        that neither has goes to S, as node writes it to the sandbox
//!   var, function,       an own property of G (non-configurable for var and function): copied
//!   defineProperty       to S on each exit from the context, and from S back to G on entry
//! ```
//!
//! | Value | Realm |
//! |---|---|
//! | the record of a context ([`Part`]), P's handler and its traps, the lists of keys | the realm of `node:vm` (no code of a context gets one) |
//! | G, what is on it, and the two functions of a forwarder (a context can read them from the descriptor of G.k) | the realm of the context |
//!
//! The entry and the exit skip their walks over the keys of S and of G when nothing that the walk reads changed
//! since the last walk ([`enter`], [`exit`]).
//!
//! Gaps against node, which uses V8 interceptors: a built-in global that the context writes (`Array = 1`) stays
//! on G and does not go to S; a function of the context that runs outside vm sees its var and function names as
//! of the last exit; `Object.getPrototypeOf(globalThis)` in a context is P (no own keys); a key of S is an
//! accessor on G; a var name goes to S at the exit (see [`exit`]: the key order of S and `var j` with no value
//! differ); after `delete x` of a key of S, the same run still reads S.x through P (S loses x at the exit).

use ep9_vm::{
    Args, Cx, HostForm, HostTable, IntrinsicId, JsArray, JsKey, JsObject, JsResult, Local,
    ObjectClass, PropertyDescriptor,
};

use super::{Data, VmItem};
use crate::node::crypto::calls::{closure, type_error};
use crate::node::source_map::items;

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
    let main = crate::node::stack::Main::of(cx)?;
    let g = cx.create_realm()?;
    cx.with_realm(g, |cx| {
        crate::keep::hide(cx, k)?;
        crate::node::stack::install(cx, Some(main))?;
        let console = cx.new_object();
        for name in CONSOLE {
            let f = cx.new_builtin_closure(noop, name, 0, Local::undefined());
            cx.create_data_property_or_throw(console, *name, f)?;
        }
        if !strings {
            super::refuse_strings(cx, g)?;
        }
        let console = PropertyDescriptor::data(console.into(), true, false, true);
        cx.define_property_or_throw(g, "console", console)
    })?;
    Ok(g)
}

/// The places of the record of a context.
#[derive(Clone, Copy)]
enum Part {
    /// G.
    Global = 0,
    /// S; undefined for a context of `DONT_CONTEXTIFY`.
    Sandbox,
    /// The own keys of G when it was made, a Set. Contexts share it while each new global has the same keys.
    /// Read only.
    Base,
    /// A Map: key -> the forwarder on G, its getter; or a list of the getter and the values of
    /// [`kept_descriptor`], if G has a built-in that the forwarder hides.
    Forwards,
    /// The count of the changes of `Forwards`.
    Version,
    /// Whether S is a proxy.
    IsProxy,
    // The snapshot of the last walks: see `enter`. The first three are those of the entry, the others of the
    // exit.
    /// `Version` then; undefined: there is no snapshot.
    Seen,
    /// The own keys of S.
    Keys,
    /// The keys of S with a var or a function on G.
    Linked,
    /// `Version` then.
    SeenGlobal,
    /// The own keys of G.
    GlobalKeys,
    /// Those that are neither built-ins nor forwarders.
    Own,
}

const PARTS: usize = Part::Own as usize + 1;

/// The record of a context.
#[derive(Clone, Copy)]
pub(super) struct VmContext<'s>(Local<'s, JsArray>);

impl<'s> VmContext<'s> {
    #[inline(never)]
    fn part(self, cx: &Cx<'s>, part: Part) -> Local<'s> {
        let v = cx.dense_element(self.0, part as u64);
        v.unwrap_or(Local::undefined())
    }

    fn put(self, cx: &mut Cx<'s>, part: Part, v: impl Into<Local<'s>>) -> JsResult<()> {
        self.put_value(cx, part, v.into())
    }

    #[inline(never)]
    fn put_value(self, cx: &mut Cx<'s>, part: Part, v: Local<'s>) -> JsResult<()> {
        let i = part as u64;
        if cx.set_dense_item(self.0, i, v) {
            return Ok(());
        }
        cx.create_data_property_index_or_throw(self.0, i, v)
    }

    pub(super) fn global(self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
        match self.part(cx, Part::Global).as_object() {
            Some(g) => Ok(g),
            None => Err(type_error(cx, "ep9_rt vm: a context with no global object")),
        }
    }

    /// One more change of the forwarders.
    fn bump(self, cx: &mut Cx<'s>) -> JsResult<()> {
        let n = self.part(cx, Part::Version).as_number().unwrap_or(0.0);
        self.put(cx, Part::Version, Local::number(n + 1.0))
    }

    /// Whether the snapshot of `seen` was made at this count.
    fn is_as_seen(self, cx: &Cx<'s>, seen: Part) -> bool {
        let seen = self.part(cx, seen).as_number();
        seen.is_some() && seen == self.part(cx, Part::Version).as_number()
    }
}

// ---- the table of the contexts ---------------------------------------------------------------------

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
    strings: bool,
) -> JsResult<Local<'s, JsObject>> {
    let g = new_realm(cx, strings)?;
    let keys = cx.own_property_keys(g)?;
    let base = base_of(cx, data, keys)?;
    let context = VmContext(cx.new_record(&[Local::undefined(); PARTS]));
    context.put(cx, Part::Global, g)?;
    context.put(cx, Part::Base, base)?;
    context.put(cx, Part::Version, Local::int32(0))?;
    if let Some(s) = sandbox {
        let above = cx.get_prototype_of(g)?;
        let scope = scope_proxy(cx, g, s, above)?;
        if !cx.set_prototype_of(g, scope)? {
            return Err(type_error(
                cx,
                "ep9_rt vm: the global object of a context is fixed",
            ));
        }
        let proto = cx.intrinsic(IntrinsicId::MapPrototype);
        let forwards = cx.new_collection(proto, ObjectClass::Map);
        context.put(cx, Part::Sandbox, s)?;
        context.put(cx, Part::Forwards, forwards)?;
        let is_proxy = Local::boolean(cx.is_proxy(s));
        context.put(cx, Part::IsProxy, is_proxy)?;
    }
    let contexts = contexts(cx, data)?;
    let of = sandbox.unwrap_or(g);
    cx.collection_set(contexts, ObjectClass::WeakMap, of, context.0)?;
    Ok(of)
}

/// The Set of `keys`, the own keys of a new global: the last one, if it has the same keys.
fn base_of<'s>(cx: &mut Cx<'s>, data: Data<'s>, keys: Local<'s, JsArray>) -> JsResult<Local<'s>> {
    let last = data.item(cx, VmItem::LastKeys).as_array();
    if last.is_some_and(|last| is_same_list(cx, keys, last)) {
        return Ok(data.item(cx, VmItem::LastBase));
    }
    let base = set_of(cx, keys)?;
    data.put(cx, VmItem::LastKeys, keys)?;
    data.put(cx, VmItem::LastBase, base)?;
    Ok(base)
}

fn set_of<'s>(cx: &mut Cx<'s>, keys: Local<'s, JsArray>) -> JsResult<Local<'s>> {
    let proto = cx.intrinsic(IntrinsicId::SetPrototype);
    let set: Local<'s> = cx.new_collection(proto, ObjectClass::Set).into();
    let mut i = 0;
    while let Some(key) = cx.dense_element(keys, i) {
        cx.poll_interrupt()?;
        cx.collection_set(set, ObjectClass::Set, key, key)?;
        i += 1;
    }
    Ok(set)
}

/// Whether two lists of keys are the same ones in the same order.
fn is_same_list<'s>(cx: &Cx<'s>, a: Local<'s, JsArray>, b: Local<'s, JsArray>) -> bool {
    let n = cx.array_length(a).unwrap_or(0);
    n == cx.array_length(b).unwrap_or(0)
        && (0..n).all(|i| match (cx.dense_element(a, i), cx.dense_element(b, i)) {
            (Some(a), Some(b)) => a.is_same_bits(&b) || cx.is_strictly_equal(a, b),
            _ => false,
        })
}

// ---- P, the prototype of G -------------------------------------------------------------------------

/// P: the names of the sandbox first (with its prototype chain, as node's interceptors read it), then the realm's
/// `Object.prototype` `above`. The target of P is an empty object whose prototype is `above`, so P's prototype is
/// `above` with no trap, and no invariant of a proxy ties the result of a trap to the own properties of `above`
/// (which can be frozen).
fn scope_proxy<'s>(
    cx: &mut Cx<'s>,
    g: Local<'s, JsObject>,
    s: Local<'s, JsObject>,
    above: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let of = cx.new_record(&[s.into(), above, g.into()]);
    let handler = cx.new_object_with_proto(Local::null());
    let has = closure(cx, scope_has, "has", 2, of.into());
    cx.create_data_property_or_throw(handler, "has", has)?;
    let get = closure(cx, scope_get, "get", 3, of.into());
    cx.create_data_property_or_throw(handler, "get", get)?;
    let set = closure(cx, scope_set, "set", 4, of.into());
    cx.create_data_property_or_throw(handler, "set", set)?;
    let target = cx.new_object_with_proto(above);
    cx.proxy_create(target, handler)
}

/// The sandbox, the `Object.prototype` of the context and its global object, for the trap that runs.
fn scope_of<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<[Local<'s, JsObject>; 3]> {
    let of = cx.closure_data(args.callee());
    match items(cx, of, 0).map(|o| o.as_object()) {
        [Some(s), Some(above), Some(g)] => Ok([s, above, g]),
        _ => Err(type_error(cx, "ep9_rt vm: a trap with no context")),
    }
}

fn scope_has<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let [s, above, _] = scope_of(cx, &args)?;
    let key = cx.to_property_key(args.get(1))?;
    let has = cx.has_property(s, key)? || cx.has_property(above, key)?;
    Ok(Local::boolean(has))
}

fn scope_get<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let [s, above, _] = scope_of(cx, &args)?;
    let key = cx.to_property_key(args.get(1))?;
    match cx.has_property(s, key)? {
        true => cx.get(s, key),
        false => cx.get_with_receiver(above, key, args.get(2)),
    }
}

fn scope_set<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let [s, above, g] = scope_of(cx, &args)?;
    let key = cx.to_property_key(args.get(1))?;
    let (v, receiver) = (args.get(2), args.get(3));
    if !receiver.is_same_bits(&g) || (!cx.has_property(s, key)? && cx.has_property(above, key)?) {
        return Ok(Local::boolean(
            cx.set_with_receiver(above, key, v, receiver)?,
        ));
    }
    cx.set(s, key, v, false)?;
    Ok(Local::boolean(true))
}

// ---- the forwarders --------------------------------------------------------------------------------

/// The getter and the setter of a forwarder. Their data ([`push_forward`]): the sandbox, the key, and the number of its
/// field in a sandbox with a [`FEW`] plain properties, else undefined.
fn forwarder(t: &mut HostTable) {
    t.accessor(PAIR, forward_get, forward_set).named("");
}

/// The same for a sandbox with a [`FEW`] properties.
fn forwarder_of_few(t: &mut HostTable) {
    t.accessor(PAIR, forward_get, forward_set)
        .named("")
        .short_getter::<ForwardedField>();
}

const PAIR: &str = "forwarder";

/// Up to here the read of all fields costs less than the frame of a host function.
const FEW: usize = 8;

/// `S[k]` with no host frame.
struct ForwardedField;

impl HostForm for ForwardedField {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        of: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        let mut item = [Local::undefined(); 3];
        cx.dense_items(of, 0, &mut item);
        let [s, key, field] = item;
        let field = usize::try_from(field.as_int32()?).ok()?;
        let (s, key) = (s.as_object()?, cx.as_key(key)?);
        let mut fields = [(key, Local::undefined()); FEW];
        // (the places behind `n` hold the key too)
        let n = cx.own_data_fields(s, &mut fields).unwrap_or(0);
        match fields.get(field) {
            Some((k, v)) if field < n && k.is_same_bits(&key) => Some(*v),
            _ => {
                // (the sandbox has other properties now: from here on its reads take the function)
                cx.set_dense_item(of, 2, Local::undefined());
                None
            }
        }
    }
}

/// The number of the field `key` of a sandbox with a [`FEW`] plain properties, else undefined.
fn field_number<'s>(cx: &Cx<'s>, s: Local<'s, JsObject>, key: Local<'s, JsKey>) -> Local<'s> {
    let mut fields = [(key, Local::undefined()); FEW];
    let n = cx.own_data_fields(s, &mut fields).unwrap_or(0);
    let mut keys = (0..).zip(fields.iter().take(n));
    match keys.find(|(_, (k, _))| k.is_same_bits(&key)) {
        Some((i, _)) => Local::int32(i),
        None => Local::undefined(),
    }
}

/// The sandbox and the key of the forwarder that runs.
#[inline(always)]
fn forwarded<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
) -> JsResult<(Local<'s, JsObject>, Local<'s, JsKey>)> {
    let of = cx.closure_data(args.callee());
    let mut item = [Local::undefined(); 2];
    if cx.dense_items(of, 0, &mut item) < 2 {
        // (the fast paths of the engine are off)
        item = items(cx, of, 0);
    }
    let [s, key] = item;
    match (s.as_object(), cx.as_key(key)) {
        (Some(s), Some(key)) => Ok((s, key)),
        _ => Err(type_error(cx, "ep9_rt vm: a forwarder with no sandbox")),
    }
}

/// The getter of a forwarder: `S[k]`.
fn forward_get<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (s, key) = forwarded(cx, &args)?;
    cx.get(s, key)
}

/// The setter of a forwarder: `Reflect.set(S, k, v)`, so a refused write is dropped, as a sloppy write is.
fn forward_set<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (s, key) = forwarded(cx, &args)?;
    cx.set(s, key, args.get(0), false)?;
    Ok(Local::undefined())
}

/// The attributes in [`kept_descriptor`].
const WRITABLE: i32 = 1;
const ENUMERABLE: i32 = 2;
const CONFIGURABLE: i32 = 4;
const ACCESSOR: i32 = 8;

/// A complete descriptor as 3 values: its attributes, then the value, or the getter and the setter.
fn kept_descriptor<'s>(d: &PropertyDescriptor<'s>) -> [Local<'s>; 3] {
    let bit = |on: Option<bool>, bit: i32| if on == Some(true) { bit } else { 0 };
    let attributes = bit(d.writable, WRITABLE)
        | bit(d.enumerable, ENUMERABLE)
        | bit(d.configurable, CONFIGURABLE)
        | bit(Some(d.is_accessor()), ACCESSOR);
    let undefined = Local::undefined();
    let (a, b) = match d.is_accessor() {
        true => (d.get, d.set),
        false => (d.value, None),
    };
    [
        Local::int32(attributes),
        a.unwrap_or(undefined),
        b.unwrap_or(undefined),
    ]
}

/// The descriptor of 3 values of [`kept_descriptor`].
fn descriptor_of<'s>([attributes, a, b]: [Local<'s>; 3]) -> PropertyDescriptor<'s> {
    let attributes = attributes.as_int32().unwrap_or(0);
    let has = |bit: i32| attributes & bit != 0;
    if has(ACCESSOR) {
        return PropertyDescriptor {
            get: Some(a),
            set: Some(b),
            enumerable: Some(has(ENUMERABLE)),
            configurable: Some(has(CONFIGURABLE)),
            ..PropertyDescriptor::default()
        };
    }
    PropertyDescriptor::data(a, has(WRITABLE), has(ENUMERABLE), has(CONFIGURABLE))
}

/// The getter of a forwarder from its value in the Map.
fn getter_of<'s>(cx: &Cx<'s>, forwarder: Local<'s>) -> Local<'s> {
    match forwarder.as_array() {
        Some(list) => cx.dense_element(list, 0).unwrap_or(Local::undefined()),
        None => forwarder,
    }
}

/// Whether the property `d` of G is still the forwarder with this value in the Map.
fn is_forwarder<'s>(cx: &Cx<'s>, d: &Option<PropertyDescriptor<'s>>, forwarder: Local<'s>) -> bool {
    let get = d.as_ref().and_then(|d| d.get);
    get.is_some_and(|get| get.is_same_bits(&getter_of(cx, forwarder)))
}

/// Adds the key `key` of S to the list of [`forward`]. `hidden`: the built-in of G that the forwarder hides.
fn push_forward<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    s: Local<'s, JsObject>,
    key: Local<'s, JsKey>,
    hidden: Option<PropertyDescriptor<'s>>,
    enumerable: bool,
) -> JsResult<()> {
    let field = field_number(cx, s, key);
    let of = cx.new_record(&[s.into(), key.value(), field]);
    let hidden = hidden.map(|d| {
        let [attributes, a, b] = kept_descriptor(&d);
        cx.new_record(&[Local::undefined(), attributes, a, b])
            .into()
    });
    push(cx, list, of.into())?;
    push(cx, list, hidden.unwrap_or(Local::undefined()))?;
    push(cx, list, Local::boolean(enumerable))
}

/// Makes G.k a forwarder to S.k for each entry of `list` ([`push_forward`]), and empties the list.
fn forward<'s>(
    cx: &mut Cx<'s>,
    context: VmContext<'s>,
    g: Local<'s, JsObject>,
    list: Local<'s, JsArray>,
) -> JsResult<()> {
    let n = cx.array_length(list).unwrap_or(0);
    if n == 0 {
        return Ok(());
    }
    context.bump(cx)?;
    // Functions of the context's realm: a sandbox of plain data gives the context no function of the main
    // realm. No code of the program can see the function that reads G.k through them: a function of the engine
    // has no `caller`. (One switch of the realm for all: it empties the caches of the engine.)
    let pairs = cx.with_realm(g, |cx| {
        let pairs = cx.new_array();
        for i in (0..n).step_by(3) {
            cx.poll_interrupt()?;
            let [of] = items(cx, list.into(), i);
            let [_, _, field] = items(cx, of, 0);
            let table = match field.is_undefined() {
                true => forwarder,
                false => forwarder_of_few,
            };
            let pair = cx.new_object();
            cx.define_host_members(pair, table, of)?;
            push(cx, pairs, pair.into())?;
        }
        Ok(pairs)
    })?;
    let forwards = context.part(cx, Part::Forwards);
    for (i, at) in (0..n).step_by(3).zip(0..) {
        cx.poll_interrupt()?;
        let [of, hidden, enumerable] = items(cx, list.into(), i);
        let ([_, key], [pair]) = (items(cx, of, 0), items(cx, pairs.into(), at));
        let (Some(key), Some(pair)) = (cx.as_key(key), pair.as_object()) else {
            continue;
        };
        let Some(pair) = cx.get_own_property(pair, PAIR)? else {
            continue;
        };
        let own = PropertyDescriptor {
            enumerable: Some(enumerable.as_bool() == Some(true)),
            configurable: Some(true),
            ..pair
        };
        cx.define_property_or_throw(g, key, own)?;
        let get = pair.get.unwrap_or(Local::undefined());
        let forwarder = match hidden.as_array() {
            Some(list) => {
                if !cx.set_dense_item(list, 0, get) {
                    cx.create_data_property_index_or_throw(list, 0, get)?;
                }
                hidden
            }
            None => get,
        };
        cx.collection_set(forwards, ObjectClass::Map, key.value(), forwarder)?;
    }
    cx.set(list, "length", Local::int32(0), true).map(drop)
}

/// Takes `key` out of the Map of the forwarders.
fn forget<'s>(cx: &mut Cx<'s>, context: VmContext<'s>, key: Local<'s, JsKey>) -> JsResult<()> {
    context.bump(cx)?;
    let forwards = context.part(cx, Part::Forwards);
    cx.collection_delete(forwards, ObjectClass::Map, key.value())?;
    Ok(())
}

/// Removes the forwarder of `key` (if G still has it) and puts back the built-in that it hid.
fn unforward<'s>(
    cx: &mut Cx<'s>,
    context: VmContext<'s>,
    g: Local<'s, JsObject>,
    key: Local<'s, JsKey>,
    forwarder: Local<'s>,
) -> JsResult<()> {
    let d = cx.get_own_property(g, key)?;
    if is_forwarder(cx, &d, forwarder) {
        cx.delete(g, key)?;
        if let Some(list) = forwarder.as_array() {
            let hidden = descriptor_of(items(cx, list.into(), 1));
            cx.define_property_or_throw(g, key, hidden)?;
        }
    }
    forget(cx, context, key)
}

/// Whether each forwarder of the context is still the own property of G that it was made as.
fn is_in_place<'s>(
    cx: &mut Cx<'s>,
    context: VmContext<'s>,
    g: Local<'s, JsObject>,
) -> JsResult<bool> {
    let forwards = context.part(cx, Part::Forwards);
    let mut at = cx.collection_cursor(forwards, ObjectClass::Map)?;
    while let Some((key, forwarder)) = cx.collection_next(&mut at) {
        cx.poll_interrupt()?;
        let key = cx.to_property_key(key)?;
        let d = cx.get_own_property(g, key)?;
        if !is_forwarder(cx, &d, forwarder) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn forwarder_of<'s>(
    cx: &mut Cx<'s>,
    context: VmContext<'s>,
    key: Local<'s, JsKey>,
) -> JsResult<Option<Local<'s>>> {
    let forwards = context.part(cx, Part::Forwards);
    cx.collection_get(forwards, ObjectClass::Map, key.value())
}

fn is_base<'s>(cx: &mut Cx<'s>, context: VmContext<'s>, key: Local<'s, JsKey>) -> JsResult<bool> {
    let base = context.part(cx, Part::Base);
    cx.collection_has(base, ObjectClass::Set, key.value())
}

// ---- the entry -------------------------------------------------------------------------------------

/// The value of S goes to G, where `was` is a var or a function of the same name.
fn write_linked<'s>(
    cx: &mut Cx<'s>,
    [g, s]: [Local<'s, JsObject>; 2],
    key: Local<'s, JsKey>,
    was: Local<'s>,
) -> JsResult<()> {
    let v = cx.get(s, key)?;
    if !cx.same_value(v, was) {
        cx.set(g, key, v, false)?;
    }
    Ok(())
}

/// The last case of [`walk_sandbox`] for the keys of S whose property on G is a non-configurable writable data
/// property (a var or a function of the context): the value of S goes to G. False, before any read, at a key
/// whose property on S is not an own data property (a getter of S could change what the walk reads; the walk runs
/// instead).
fn sync_linked<'s>(
    cx: &mut Cx<'s>,
    [g, s]: [Local<'s, JsObject>; 2],
    linked: Local<'s>,
) -> JsResult<bool> {
    let Some(linked) = linked.as_array() else {
        return Ok(true);
    };
    let n = cx.array_length(linked).unwrap_or(0);
    for i in 0..n {
        cx.poll_interrupt()?;
        let key = key_at(cx, linked, i)?;
        let own = cx.get_own_property(s, key)?;
        if !own.is_some_and(|d| d.is_data()) {
            return Ok(false);
        }
    }
    for i in 0..n {
        cx.poll_interrupt()?;
        let key = key_at(cx, linked, i)?;
        if let Some(d) = cx.get_own_property(g, key)?
            && let (Some(was), Some(true)) = (d.value, d.writable)
        {
            write_linked(cx, [g, s], key, was)?;
        }
    }
    Ok(true)
}

/// Item `i` of a list of keys.
fn key_at<'s>(cx: &mut Cx<'s>, keys: Local<'s, JsArray>, i: u64) -> JsResult<Local<'s, JsKey>> {
    let key = cx.dense_element(keys, i).unwrap_or(Local::undefined());
    match cx.as_key(key) {
        Some(key) => Ok(key),
        None => cx.to_property_key(key),
    }
}

/// Adds `v` at the end of a list.
fn push<'s>(cx: &mut Cx<'s>, list: Local<'s, JsArray>, v: Local<'s>) -> JsResult<()> {
    let n = cx.array_length(list).unwrap_or(0);
    cx.put_element(list, n, v, 8)
}

/// The entry into a context: a forwarder for each own key of S; the value of S goes to a var or a function of G
/// that has the same name. Gives the own keys of S (for [`exit`]); undefined for a context with no sandbox.
///
/// The walk over the keys of S is skipped when nothing that it reads changed. A walk that ran no code of the
/// program (S is not a proxy and no getter of S ran) leaves its snapshot in the record. After such a walk a
/// second walk would change nothing. It still changes nothing later while the count of the changes is the same
/// (no forwarder made or removed), S has the same own keys in the same order, and each forwarder is still in place
/// on G, except for the last case (a var of G gets the value of S): a key of S keeps its kind of property on G, as
/// a forwarder is checked, a non-configurable property stays non-configurable, and a key of S that G does not have
/// (G not extensible) stays so. So then only that last case runs ([`sync_linked`]), as the walk would run it.
pub(super) fn enter<'s>(cx: &mut Cx<'s>, context: VmContext<'s>) -> JsResult<Local<'s>> {
    let Some(s) = context.part(cx, Part::Sandbox).as_object() else {
        return Ok(Local::undefined());
    };
    let g = context.global(cx)?;
    let keys = cx.own_property_keys(s)?;
    if context.is_as_seen(cx, Part::Seen)
        && let Some(seen) = context.part(cx, Part::Keys).as_array()
        && is_same_list(cx, keys, seen)
    {
        let linked = context.part(cx, Part::Linked);
        if is_in_place(cx, context, g)? && sync_linked(cx, [g, s], linked)? {
            return Ok(keys.into());
        }
    }
    walk_sandbox(cx, context, [g, s], keys)?;
    Ok(keys.into())
}

fn walk_sandbox<'s>(
    cx: &mut Cx<'s>,
    context: VmContext<'s>,
    [g, s]: [Local<'s, JsObject>; 2],
    keys: Local<'s, JsArray>,
) -> JsResult<()> {
    let forwards = context.part(cx, Part::Forwards);
    if cx.collection_size(forwards, ObjectClass::Map)? > 0 {
        let present = set_of(cx, keys)?;
        let mut at = cx.collection_cursor(forwards, ObjectClass::Map)?;
        while let Some((key, forwarder)) = cx.collection_next(&mut at) {
            cx.poll_interrupt()?;
            if !cx.collection_has(present, ObjectClass::Set, key)? {
                let key = cx.to_property_key(key)?;
                unforward(cx, context, g, key, forwarder)?;
            }
        }
    }
    let linked = cx.new_array();
    let is_plain = context.part(cx, Part::IsProxy).as_bool() == Some(false);
    let mut is_clean = is_plain;
    // The new forwarders. They are made before code of the program can run: a getter of S, or a trap of a proxy.
    let list = cx.new_array();
    for i in 0..cx.array_length(keys).unwrap_or(0) {
        cx.poll_interrupt()?;
        if !is_plain {
            forward(cx, context, g, list)?;
        }
        let key = key_at(cx, keys, i)?;
        let Some(own) = cx.get_own_property(s, key)? else {
            continue;
        };
        let d = cx.get_own_property(g, key)?;
        if let Some(forwarder) = forwarder_of(cx, context, key)? {
            if is_forwarder(cx, &d, forwarder) {
                continue;
            }
            forget(cx, context, key)?;
        }
        let enumerable = own.enumerable == Some(true);
        let Some(d) = d else {
            if cx.is_extensible(g)? {
                push_forward(cx, list, s, key, None, enumerable)?;
            }
            continue;
        };
        if d.configurable == Some(true) {
            let hidden = is_base(cx, context, key)?.then_some(d);
            push_forward(cx, list, s, key, hidden, enumerable)?;
        } else if let (Some(was), Some(true)) = (d.value, d.writable) {
            forward(cx, context, g, list)?;
            is_clean &= own.is_data();
            push(cx, linked, key.value())?;
            write_linked(cx, [g, s], key, was)?;
        }
    }
    forward(cx, context, g, list)?;
    if is_clean {
        let version = context.part(cx, Part::Version);
        // (with no snapshot before it, the part of the exit is empty or as old as its own count)
        if context.part(cx, Part::Seen).is_undefined() {
            context.put(cx, Part::SeenGlobal, Local::undefined())?;
        }
        context.put(cx, Part::Seen, version)?;
        context.put(cx, Part::Keys, keys)?;
        context.put(cx, Part::Linked, linked)?;
    } else {
        context.put(cx, Part::Seen, Local::undefined())?;
    }
    Ok(())
}

// ---- the exit --------------------------------------------------------------------------------------

/// The data property `key` of `s` (own or on its prototype chain): its value, or `None` for an accessor or no
/// property. The sync never runs a getter of S.
fn data_of<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, JsObject>,
    key: Local<'s, JsKey>,
) -> JsResult<Option<Local<'s>>> {
    let (mut o, mut hops) = (s, 0);
    loop {
        if let Some(d) = cx.get_own_property(o, key)? {
            return Ok(d.value);
        }
        match cx.prototype_walk_step(o, &mut hops)?.as_object() {
            Some(above) => o = above,
            None => return Ok(None),
        }
    }
}

/// Copies the own property `key` of G (descriptor `d`) to S. A var or a function of G (writable, enumerable, not
/// configurable) is set on S, which makes a plain data property, as node's sandbox gets it; any other data
/// property, and an accessor, keeps its descriptor (node 24.22.1: a defineProperty of the context reaches the
/// sandbox as it is). A defineProperty with exactly the attributes of a var is taken as a var. A configurable data
/// property then becomes a forwarder.
fn copy_out<'s>(
    cx: &mut Cx<'s>,
    context: VmContext<'s>,
    [g, s]: [Local<'s, JsObject>; 2],
    key: Local<'s, JsKey>,
    d: PropertyDescriptor<'s>,
) -> JsResult<()> {
    let Some(v) = d.value else {
        return cx.define_own_property(s, key, d).map(drop);
    };
    let is_var =
        d.writable == Some(true) && d.enumerable == Some(true) && d.configurable == Some(false);
    if is_var || !cx.define_own_property(s, key, d)? {
        let was = data_of(cx, s, key)?;
        if !was.is_some_and(|was| cx.same_value(was, v)) {
            cx.set(s, key, v, false)?;
        }
    }
    if d.configurable == Some(true)
        && !is_base(cx, context, key)?
        && let Some(own) = cx.get_own_property(s, key)?
    {
        let list = cx.new_array();
        push_forward(cx, list, s, key, None, own.enumerable == Some(true))?;
        forward(cx, context, g, list)?;
    }
    Ok(())
}

/// A list of properties: a key, then the 3 values of [`kept_descriptor`], for each.
fn push_property<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    key: Local<'s, JsKey>,
    d: &PropertyDescriptor<'s>,
) -> JsResult<()> {
    push(cx, list, key.value())?;
    for v in kept_descriptor(d) {
        push(cx, list, v)?;
    }
    Ok(())
}

fn property_at<'s>(
    cx: &mut Cx<'s>,
    list: Local<'s, JsArray>,
    i: u64,
) -> JsResult<(Local<'s, JsKey>, PropertyDescriptor<'s>)> {
    let kept = descriptor_of(items(cx, list.into(), i + 1));
    Ok((key_at(cx, list, i)?, kept))
}

/// One key of G that is no built-in and no forwarder: a key that S has goes to S at once; the others wait in
/// `fresh`.
fn leave<'s>(
    cx: &mut Cx<'s>,
    context: VmContext<'s>,
    [g, s]: [Local<'s, JsObject>; 2],
    key: Local<'s, JsKey>,
    fresh: Local<'s, JsArray>,
) -> JsResult<()> {
    let Some(d) = cx.get_own_property(g, key)? else {
        return Ok(());
    };
    match cx.get_own_property(s, key)? {
        None => push_property(cx, fresh, key, &d),
        Some(_) => copy_out(cx, context, [g, s], key, d),
    }
}

/// The exit from a context (`before`: the own keys of S at the entry): a forwarder that the context deleted
/// deletes the key of S; one that a declaration replaced, and each new own key of G, go to S. The new keys of G go
/// to S before the names that the code wrote to S (through P) in this run: those names move behind them. That is
/// node's key order for a function name only (it defines function names on the sandbox when the script starts). node
/// puts a var name on the sandbox when the code assigns it, and never for a `var j` with no value. So `B = 2; var A
/// = 1` gives the keys B,A in node and A,B here, and `var j` gives no key in node and S.j = undefined here (a gap,
/// in the README).
///
/// The walk over the keys of G is skipped when G has the same own keys, in the same order, as at the end of the last
/// walk, the count of the changes is the same, and each forwarder is in place: then the keys of G that are neither
/// built-ins nor forwarders are the ones that walk found ([`Part::Own`]), and only they are copied. A walk keeps what
/// it found in the snapshot, if no forwarder was made or removed during it.
pub(super) fn exit<'s>(cx: &mut Cx<'s>, context: VmContext<'s>, before: Local<'s>) -> JsResult<()> {
    let Some(s) = context.part(cx, Part::Sandbox).as_object() else {
        return Ok(());
    };
    let g = context.global(cx)?;
    let of = [g, s];
    let fresh = cx.new_array();
    match own_as_seen(cx, context, g)? {
        Some(own) => {
            for i in 0..cx.array_length(own).unwrap_or(0) {
                cx.poll_interrupt()?;
                let key = key_at(cx, own, i)?;
                if forwarder_of(cx, context, key)?.is_none() {
                    leave(cx, context, of, key, fresh)?;
                }
            }
        }
        None => walk_global(cx, context, of, fresh)?,
    }
    let n = cx.array_length(fresh).unwrap_or(0);
    if n == 0 {
        return Ok(());
    }
    let moved = cx.new_array();
    if let Some(before) = before.as_array() {
        let had = set_of(cx, before)?;
        let keys = cx.own_property_keys(s)?;
        for i in 0..cx.array_length(keys).unwrap_or(0) {
            cx.poll_interrupt()?;
            let key = key_at(cx, keys, i)?;
            if cx.collection_has(had, ObjectClass::Set, key.value())? {
                continue;
            }
            if let Some(d) = cx.get_own_property(s, key)?
                && d.configurable == Some(true)
                && cx.delete(s, key)?
            {
                push_property(cx, moved, key, &d)?;
            }
        }
    }
    for i in (0..n).step_by(4) {
        cx.poll_interrupt()?;
        let (key, d) = property_at(cx, fresh, i)?;
        copy_out(cx, context, of, key, d)?;
    }
    for i in (0..cx.array_length(moved).unwrap_or(0)).step_by(4) {
        cx.poll_interrupt()?;
        let (key, d) = property_at(cx, moved, i)?;
        cx.define_own_property(s, key, d)?;
    }
    Ok(())
}

/// [`Part::Own`], if the last walk over the keys of G found what a walk would find now.
fn own_as_seen<'s>(
    cx: &mut Cx<'s>,
    context: VmContext<'s>,
    g: Local<'s, JsObject>,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let own = context.part(cx, Part::Own).as_array();
    let seen = context.part(cx, Part::GlobalKeys).as_array();
    let has_snapshot = !context.part(cx, Part::Seen).is_undefined();
    let (true, Some(own), Some(seen)) = (has_snapshot, own, seen) else {
        return Ok(None);
    };
    if !context.is_as_seen(cx, Part::SeenGlobal) {
        return Ok(None);
    }
    let keys = cx.own_property_keys(g)?;
    let is_same = is_same_list(cx, keys, seen) && is_in_place(cx, context, g)?;
    Ok(is_same.then_some(own))
}

fn walk_global<'s>(
    cx: &mut Cx<'s>,
    context: VmContext<'s>,
    [g, s]: [Local<'s, JsObject>; 2],
    fresh: Local<'s, JsArray>,
) -> JsResult<()> {
    let forwards = context.part(cx, Part::Forwards);
    let mut at = cx.collection_cursor(forwards, ObjectClass::Map)?;
    while let Some((key, forwarder)) = cx.collection_next(&mut at) {
        cx.poll_interrupt()?;
        let key = cx.to_property_key(key)?;
        let d = cx.get_own_property(g, key)?;
        if is_forwarder(cx, &d, forwarder) {
            continue;
        }
        forget(cx, context, key)?;
        match d {
            None => cx.delete(s, key).map(drop)?,
            Some(d) => copy_out(cx, context, [g, s], key, d)?,
        }
    }
    let version = context.part(cx, Part::Version);
    let keys = cx.own_property_keys(g)?;
    let own = cx.new_array();
    for i in 0..cx.array_length(keys).unwrap_or(0) {
        cx.poll_interrupt()?;
        let key = key_at(cx, keys, i)?;
        if is_base(cx, context, key)? || forwarder_of(cx, context, key)?.is_some() {
            continue;
        }
        push(cx, own, key.value())?;
        leave(cx, context, [g, s], key, fresh)?;
    }
    let is_same = version.as_number() == context.part(cx, Part::Version).as_number();
    if is_same && !context.part(cx, Part::Seen).is_undefined() {
        context.put(cx, Part::SeenGlobal, version)?;
        context.put(cx, Part::GlobalKeys, keys)?;
        context.put(cx, Part::Own, own)?;
    }
    Ok(())
}
