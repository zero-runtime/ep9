//! `AsyncResource`: an object of a program that is a source of callbacks (a pool, a queue).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{Args, Cx, HostTable, JsResult, Local, PropertyDescriptor, Rest};

use super::hooks::{self, Event};
use super::scope::{self, Ids};
use super::{Data, FILE, Item, calls, not_callable, proto_for};
use crate::node::errors::{self, Code, validate};
use crate::node::{get, shared};
use crate::state::Shared;

/// The largest safe integer.
const SAFE: f64 = 9_007_199_254_740_991.0;

fn class(t: &mut HostTable) {
    t.file(FILE);
    t.class("AsyncResource", 1, new_resource);
    t.method("runInAsyncScope", 2, run_in_async_scope);
    t.method("emitDestroy", 0, emit_destroy);
    t.method("asyncId", 0, async_id);
    t.method("triggerAsyncId", 0, trigger_async_id);
    t.method("bind", 2, bind);
    t.on_class();
    t.method("bind", 3, bind_static);
}

/// The fields of the first object of the class, in node's order.
const FIELDS: [Item; 3] = [Item::ContextFrame, Item::AsyncId, Item::TriggerId];

pub(super) fn make<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<()> {
    let class = cx.new_host_class(class, d.value(), None)?;
    d.put(cx, Item::Resource, class)?;
    let proto = cx.get(class, "prototype")?;
    let Some(proto) = proto.as_object() else {
        return Ok(());
    };
    let [a, b, c] = FIELDS;
    let none = Local::undefined();
    let fields = [
        (d.key(cx, a)?, none),
        (d.key(cx, b)?, none),
        (d.key(cx, c)?, none),
    ];
    let model = cx.new_template(proto, &fields);
    d.put(cx, Item::ResourceModel, model)
}

/// `this[field]`: field `at` of [`FIELDS`].
fn field<'s>(cx: &mut Cx<'s>, d: Data<'s>, this: Local<'s>, at: usize) -> JsResult<Local<'s>> {
    let model = d.object(cx, Item::ResourceModel)?;
    if let Some(v) = cx.field_of(this, model, at) {
        return Ok(v);
    }
    let item = FIELDS.get(at).copied().unwrap_or(Item::AsyncId);
    let key = d.key(cx, item)?;
    cx.read_prop(this, key)
}

fn new_resource<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let proto = proto_for(cx, new_target, "AsyncResource")?;
    let (kind, options) = (args.get(0), args.get(1));
    validate::string(cx, kind, "type".into())?;
    let rt = shared(cx)?;
    let mut by_hand = false;
    let mut trigger = options;
    if options.is_undefined() {
        trigger = Local::number(rt.hooks.now().id);
    } else if options.as_number().is_none() {
        trigger = calls::read(cx, options, "triggerAsyncId")?;
        trigger = match trigger.is_undefined() {
            true => Local::number(rt.hooks.now().id),
            false => calls::read(cx, options, "triggerAsyncId")?,
        };
        let given = calls::read(cx, options, "requireManualDestroy")?;
        by_hand = cx.to_boolean(given);
    }
    let whole = |n: &f64| *n >= -1.0 && *n <= SAFE && n.trunc() == *n;
    let Some(maker) = trigger.as_number().filter(whole) else {
        let mut text = errors::Text::new();
        text.push("Invalid triggerAsyncId value: ");
        text.push_value(cx, trigger)?;
        return Err(errors::throw(cx, Code::InvalidAsyncId, text));
    };
    let ids = Ids {
        id: rt.hooks.next_id(),
        trigger: maker,
    };
    let values = [cx.async_context(), Local::number(ids.id), trigger];
    let model = d.object(cx, Item::ResourceModel)?;
    let class: Local<'s> = args.callee().into();
    let made = match new_target.is_same_bits(&class) {
        true => cx.new_object_from(model, &values),
        false => cx.new_object_below(proto, model, &values),
    };
    let Some(o) = made else {
        return Err(calls::type_error(cx, "ep9_rt: async_hooks has no model"));
    };
    if rt.hooks.counts.has(Event::Init) {
        let kind = cx.to_rust_string(kind)?;
        if kind.is_empty() {
            return Err(errors::throw_with(cx, Code::AsyncType, &[""]));
        }
        hooks::init(cx, &rt, ids, &kind, o.into(), false)?;
    }
    if !by_hand && rt.hooks.counts.has(Event::Destroy) {
        let told = cx.new_object();
        let key = d.key(cx, Item::KeyDestroyed)?;
        cx.create_data_property_or_throw(told, key, Local::boolean(false))?;
        let key = d.key(cx, Item::Destroyed)?;
        cx.write_prop(o.into(), key, told.into())?;
        hooks::watch(cx, d, o, ids.id, told.into())?;
    }
    Ok(o.into())
}

fn run_in_async_scope<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    run(cx, d, this, args.get(0), args.get(1), args.rest(2))
}

/// `this.runInAsyncScope(f, of, ...rest)`.
pub(super) fn run<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    f: Local<'s>,
    of: Local<'s>,
    rest: Rest<'s>,
) -> JsResult<Local<'s>> {
    let rt = shared(cx)?;
    let [id, trigger] = [field(cx, d, this, 1)?, field(cx, d, this, 2)?];
    let ids = Ids {
        id: id.as_number().unwrap_or(0.0),
        trigger: trigger.as_number().unwrap_or(0.0),
    };
    let depth = rt.hooks.depth();
    scope::push(cx, &rt, ids, this)?;
    let frame = field(cx, d, this, 0)?;
    let prior = cx.swap_async_context(match frame.is_object() {
        true => frame,
        false => Local::undefined(),
    });
    let out = match f.is_callable() {
        true => cx.call_args(f, of, rest),
        false => not_callable(cx, d, f),
    };
    cx.swap_async_context(prior);
    // (`hasAsyncIdStack()`: an error that a listener took has closed the scopes)
    let open = rt.hooks.depth() > depth;
    match out {
        Ok(v) => {
            if open {
                scope::pop(cx, &rt)?;
            }
            Ok(v)
        }
        Err(t) => {
            let at = cx.thrown_at();
            let e = cx.catch_exception(t)?;
            if open {
                scope::pop(cx, &rt)?;
            }
            Err(cx.throw_again(e, at))
        }
    }
}

/// What the job of `queueMicrotask(f)` keeps: `[id, trigger, f, resource]`. Only a hook sees the resource: an
/// `AsyncResource` with the property `callback`.
pub(super) fn of_microtask<'s>(cx: &mut Cx<'s>, rt: &Shared, f: Local<'s>) -> JsResult<Local<'s>> {
    let mut resource = Local::undefined();
    let mut ids = Ids {
        id: 0.0,
        trigger: rt.hooks.now().id,
    };
    if let Some(d) = rt
        .hooks
        .record(cx)
        .filter(|_| rt.hooks.counts.has(Event::Init))
    {
        let (kind, options) = (calls::text(cx, "Microtask")?, cx.new_object());
        calls::add(cx, options, "requireManualDestroy", Local::boolean(true))?;
        let class = d.item(cx, Item::Resource);
        resource = calls::construct(cx, class, &[kind, options.into()])?;
        ids.id = field(cx, d, resource, 1)?.as_number().unwrap_or(0.0);
        if let Some(o) = resource.as_object() {
            calls::add(cx, o, "callback", f)?;
        }
    } else {
        ids.id = rt.hooks.next_id();
    }
    let (id, trigger) = (Local::number(ids.id), Local::number(ids.trigger));
    Ok(cx.new_record(&[id, trigger, f, resource]).into())
}

/// The job: the engine has set the context.
pub(super) fn run_microtask<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let (kept, rt) = (Data::of(cx, &args)?, shared(cx)?);
    let [id, trigger, f, resource] = [0_u64, 1, 2, 3].map(|i| kept.item(cx, i));
    let ids = Ids {
        id: id.as_number().unwrap_or(0.0),
        trigger: trigger.as_number().unwrap_or(0.0),
    };
    let own = cx.async_context();
    scope::push(cx, &rt, ids, resource)?;
    let out = calls::call(cx, f, Local::undefined(), &[]);
    // (as `runInAsyncScope`: a listener for the error of `f` does not see what `f` did to the context)
    cx.swap_async_context(own);
    let thrown = match out {
        Ok(_) => None,
        // (node too shows the place of the error here, not that of the throw)
        Err(t) => Some(cx.catch_exception(t)?),
    };
    hooks::destroy(cx, &rt, ids.id);
    scope::pop(cx, &rt)?;
    match thrown {
        None => Ok(Local::undefined()),
        Some(e) => Err(cx.throw(e)),
    }
}

fn emit_destroy<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let key = d.key(cx, Item::Destroyed)?;
    let told = cx.read_prop(this, key)?;
    if !told.is_undefined() {
        let key = d.key(cx, Item::KeyDestroyed)?;
        cx.write_prop(told, key, Local::boolean(true))?;
    }
    let id = field(cx, d, this, 1)?.as_number().unwrap_or(0.0);
    let rt = shared(cx)?;
    hooks::destroy(cx, &rt, id);
    Ok(this)
}

fn async_id<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    field(cx, d, this, 1)
}

fn trigger_async_id<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    field(cx, d, this, 2)
}

// ---- bind ----------------------------------------------------------------------------------------

/// The items of the record of a function that `bind` made: the record of the module, the resource, the function, and what
/// its property `asyncResource` gives.
mod bound {
    pub(super) const D: u64 = 0;
    pub(super) const RESOURCE: u64 = 1;
    pub(super) const F: u64 = 2;
    pub(super) const SHOWN: u64 = 3;
}

fn bind<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, f, of) = (Data::of(cx, &args)?, args.get(0), args.get(1));
    validate::function(cx, f, "fn".into())?;
    let parts = cx.new_record(&[d.value(), this, f, this]);
    let made = if of.is_undefined() {
        let made = cx.new_host_function(call_bound, parts);
        let name = cx.new_string("bound")?;
        cx.set_function_name(made, name, None)?;
        made.into()
    } else {
        let key = d.key(cx, Item::KeyRunInAsyncScope)?;
        let run = cx.read_prop(this, key)?;
        let bind = d.item(cx, Item::Bind);
        calls::call(cx, bind, run, &[this, f, of])?
    };
    let Some(made) = made.as_object() else {
        return Ok(made);
    };
    let length = calls::read(cx, f, "length")?;
    let fixed = PropertyDescriptor::data(length, false, false, true);
    calls::define(cx, made, "length", fixed)?;
    let get = calls::closure(cx, shown, "", 0, parts.into());
    let set = calls::closure(cx, show, "", 1, parts.into());
    let pair = PropertyDescriptor {
        get: Some(get),
        set: Some(set),
        enumerable: Some(true),
        configurable: Some(true),
        ..PropertyDescriptor::default()
    };
    calls::define(cx, made, "asyncResource", pair)?;
    Ok(made.into())
}

/// `AsyncResource.bind(fn, type, thisArg)`.
fn bind_static<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, f) = (Data::of(cx, &args)?, args.get(0));
    let mut kind = args.get(1);
    if !cx.to_boolean(kind) {
        kind = calls::read(cx, f, "name")?;
    }
    if !cx.to_boolean(kind) {
        kind = calls::text(cx, "bound-anonymous-fn")?;
    }
    let class = d.item(cx, Item::Resource);
    let resource = calls::construct(cx, class, &[kind])?;
    let bind = calls::read(cx, resource, "bind")?;
    calls::call(cx, bind, resource, &[f, args.get(2)])
}

/// The function of `resource.bind(fn)`: `resource.runInAsyncScope(fn, this, ...args)`.
fn call_bound<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = Data::of(cx, &args)?;
    let [d, resource, f] = [bound::D, bound::RESOURCE, bound::F].map(|i| parts.item(cx, i));
    let Some(d) = Data::from(d) else {
        return Ok(Local::undefined());
    };
    let mut of = this;
    if let Some(target) = new_target.as_object() {
        // (`new bound()`: a new object is the `this`, and the result if the function gives no object)
        let object = ep9_vm::IntrinsicId::ObjectPrototype;
        of = cx.ordinary_create_from_constructor(target, object)?.into();
    }
    let key = d.key(cx, Item::KeyRunInAsyncScope)?;
    let method = cx.read_prop(resource, key)?;
    let out = if cx.runs_host(method, run_in_async_scope) {
        run(cx, d, resource, f, of, args.rest(0))?
    } else {
        if !method.is_callable() {
            return not_callable(cx, d, method);
        }
        let mut list = cx.args_builder();
        list.push(cx, f)?;
        list.push(cx, of)?;
        for v in args.iter() {
            list.push(cx, v)?;
        }
        cx.call_built(method, resource, list)?
    };
    Ok(match new_target.is_undefined() || out.is_object() {
        true => out,
        false => of,
    })
}

/// The getter and the setter of `asyncResource`, which are deprecated.
fn shown<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = Data::of(cx, &args)?;
    warn(cx, parts)?;
    Ok(parts.item(cx, bound::SHOWN))
}

fn show<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = Data::of(cx, &args)?;
    warn(cx, parts)?;
    parts.put(cx, bound::SHOWN, args.get(0))?;
    Ok(Local::undefined())
}

/// The warning DEP0172, once (`deprecate(..)` of `lib/internal/util.js`).
fn warn<'s>(cx: &mut Cx<'s>, parts: Data<'s>) -> JsResult<()> {
    let Some(d) = Data::from(parts.item(cx, bound::D)) else {
        return Ok(());
    };
    let Some(k) = d.item(cx, Item::Keep).as_object() else {
        return Ok(());
    };
    if !d.item(cx, Item::Warned).is_undefined() {
        return Ok(());
    }
    let process: Local<'s> = get(cx, k, "node:process")?;
    let quiet = calls::read(cx, process, "noDeprecation")?;
    if cx.to_boolean(quiet) {
        return Ok(());
    }
    d.put(cx, Item::Warned, Local::boolean(true))?;
    let emit = calls::read(cx, process, "emitWarning")?;
    let words = [
        "The asyncResource property on bound functions is deprecated",
        "DeprecationWarning",
        "DEP0172",
    ];
    let [a, b, c] = words.map(|text| calls::text(cx, text));
    calls::call_as(cx, emit, process, "process.emitWarning", &[a?, b?, c?])?;
    Ok(())
}
