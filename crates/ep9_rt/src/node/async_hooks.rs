//! `node:async_hooks`: node v24.22.1's `lib/async_hooks.js`, `lib/internal/async_hooks.js` and
//! `lib/internal/async_local_storage/` in Rust (MIT, THIRD-PARTY-LICENSE "Node.js").
//!
//! ```text
//!  the context   one value of the isolate (`Cx::async_context`): undefined, or a frame. A frame is a Map
//!                { AsyncLocalStorage => its store } that no code changes, but `disable()`. `run` and `enterWith` make
//!                a new one. The engine takes it with each promise job, `scope.rs` with each other callback
//!  scope.rs      what a callback of the runtime takes with it, and the ids of the code that runs
//!  storage.rs    AsyncLocalStorage, RunScope                 getStore has a form with no host frame
//!  resource.rs   AsyncResource
//!  hooks.rs      createHook, and the calls of the hooks
//!  emitter.rs    EventEmitterAsyncResource of node:events
//! ```
//!
//! All JS values are in one record ([`Item`]): the closure data of each function here, and a root of the isolate, from
//! the first load of the module on.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod emitter;
pub(super) mod hooks;
mod resource;
pub(crate) mod scope;
pub(super) mod storage;

use ep9_vm::{
    Args, Cx, HostDataForm, HostTable, IntrinsicId, JsObject, JsResult, Local, PropertyDescriptor,
    Throw,
};

use super::buffer::check::{host_of, old_kind};
use super::crypto::calls;
use super::crypto::data::Data;
use super::shared;
use crate::state;

pub(crate) use emitter::emitter_class;
pub(crate) use hooks::run_destroyed;

const FILE: &str = "node:async_hooks";
const FILE_EVENTS: &str = "node:events";
const STORAGE_FILE: &str = "node:internal/async_local_storage/async_context_frame";

pub(super) const EXPORTS: &[&str] = &[
    "AsyncLocalStorage",
    "createHook",
    "executionAsyncId",
    "triggerAsyncId",
    "executionAsyncResource",
    "asyncWrapProviders",
    "AsyncResource",
];

/// The items of the record of the module.
#[derive(Clone, Copy)]
enum Item {
    /// `K`.
    Keep,
    /// The hooks that are on (`active_hooks.array`), and the list that takes its place after the hooks that run now
    /// (`tmp_array`; undefined: no hook came or went).
    Hooks,
    NextHooks,
    /// The resources of the open scopes, and the one below all of them.
    Resources,
    TopResource,
    /// The registry that tells which resources the collector freed.
    Registry,
    Storage,
    Resource,
    AsyncHook,
    RunScope,
    Providers,
    FrameProto,
    /// A resource of the class itself: its shape is the one of each new one.
    ResourceModel,
    /// Private names.
    DefaultValue,
    StorageName,
    ScopeStorage,
    ScopePrevious,
    ScopeDisposed,
    /// Symbols.
    ContextFrame,
    AsyncId,
    TriggerId,
    Destroyed,
    Init,
    Before,
    After,
    Destroy,
    PromiseResolve,
    NoPromiseHook,
    /// Keys.
    KeyGetStore,
    KeyEnterWith,
    KeyRun,
    KeyRunInAsyncScope,
    KeyDestroyed,
    KeyDispose,
    /// `Reflect.apply` and `Function.prototype.bind` as they were before any program.
    Apply,
    Bind,
    /// The function behind `AsyncLocalStorage.snapshot()`.
    CallFirst,
    /// The classes and the private names of `emitter.rs`: undefined before their first use.
    Emitter,
    EmitterResource,
    EmitterOwn,
    EmitterOf,
    /// true once the warning DEP0172 was given.
    Warned,
}

const ITEMS: usize = Item::Warned as usize + 1;

impl From<Item> for u64 {
    fn from(item: Item) -> u64 {
        item as u64
    }
}

/// node's `asyncWrap.Providers`: the kinds of the resources that its C++ makes, by their numbers.
const PROVIDERS: [&str; 68] = [
    "NONE",
    "DIRHANDLE",
    "DNSCHANNEL",
    "ELDHISTOGRAM",
    "FILEHANDLE",
    "FILEHANDLECLOSEREQ",
    "BLOBREADER",
    "FSEVENTWRAP",
    "FSREQCALLBACK",
    "FSREQPROMISE",
    "GETADDRINFOREQWRAP",
    "GETNAMEINFOREQWRAP",
    "HEAPSNAPSHOT",
    "HTTP2SESSION",
    "HTTP2STREAM",
    "HTTP2PING",
    "HTTP2SETTINGS",
    "HTTPINCOMINGMESSAGE",
    "HTTPCLIENTREQUEST",
    "LOCKS",
    "JSSTREAM",
    "JSUDPWRAP",
    "MESSAGEPORT",
    "PIPECONNECTWRAP",
    "PIPESERVERWRAP",
    "PIPEWRAP",
    "PROCESSWRAP",
    "PROMISE",
    "QUERYWRAP",
    "QUIC_ENDPOINT",
    "QUIC_LOGSTREAM",
    "QUIC_SESSION",
    "QUIC_STREAM",
    "QUIC_UDP",
    "SHUTDOWNWRAP",
    "SIGNALWRAP",
    "STATWATCHER",
    "STREAMPIPE",
    "TCPCONNECTWRAP",
    "TCPSERVERWRAP",
    "TCPWRAP",
    "TTYWRAP",
    "UDPSENDWRAP",
    "UDPWRAP",
    "SIGINTWATCHDOG",
    "WORKER",
    "WORKERCPUPROFILE",
    "WORKERCPUUSAGE",
    "WORKERHEAPPROFILE",
    "WORKERHEAPSNAPSHOT",
    "WORKERHEAPSTATISTICS",
    "WRITEWRAP",
    "ZLIB",
    "CHECKPRIMEREQUEST",
    "PBKDF2REQUEST",
    "KEYPAIRGENREQUEST",
    "KEYGENREQUEST",
    "KEYEXPORTREQUEST",
    "ARGON2REQUEST",
    "CIPHERREQUEST",
    "DERIVEBITSREQUEST",
    "HASHREQUEST",
    "RANDOMBYTESREQUEST",
    "RANDOMPRIMEREQUEST",
    "SCRYPTREQUEST",
    "SIGNREQUEST",
    "TLSWRAP",
    "VERIFYREQUEST",
];

// ---- the exports ---------------------------------------------------------------------------------

old_kind! {
    create_hook_fn => hooks::create_hook;
    execution_id_fn => execution_id;
    trigger_id_fn => trigger_id;
    resource_fn => execution_resource;
}

fn exports_table(t: &mut HostTable) {
    t.file(FILE);
    t.getter("AsyncLocalStorage", storage_class).enumerable();
    t.method("createHook", 1, create_hook_fn)
        .enumerable()
        .constructs();
    t.method("executionAsyncId", 0, execution_id_fn)
        .enumerable()
        .constructs()
        .short_with_data::<ExecutionId>(0);
    t.method("triggerAsyncId", 0, trigger_id_fn)
        .enumerable()
        .constructs();
    t.method("executionAsyncResource", 0, resource_fn)
        .enumerable()
        .constructs();
    t.item("asyncWrapProviders", Item::Providers as u32)
        .enumerable();
    t.item("AsyncResource", Item::Resource as u32).enumerable();
}

/// Makes the module.
pub(super) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let d = Data::new::<ITEMS>(cx);
    d.put(cx, Item::Keep, k)?;
    for item in [Item::Hooks, Item::Resources] {
        let list = cx.new_record(&[]);
        d.put(cx, item, list)?;
    }
    let top = cx.new_object();
    d.put(cx, Item::TopResource, top)?;
    for (item, name) in [
        (Item::DefaultValue, "#defaultValue"),
        (Item::StorageName, "#name"),
        (Item::ScopeStorage, "#storage"),
        (Item::ScopePrevious, "#previousStore"),
        (Item::ScopeDisposed, "#disposed"),
    ] {
        let name = cx.new_private_name(name);
        d.put(cx, item, name.value())?;
    }
    for (item, name) in [
        (Item::ContextFrame, "context_frame"),
        (Item::AsyncId, "async_id_symbol"),
        (Item::TriggerId, "trigger_async_id_symbol"),
        (Item::Destroyed, "destroyed"),
        (Item::Init, "init"),
        (Item::Before, "before"),
        (Item::After, "after"),
        (Item::Destroy, "destroy"),
        (Item::PromiseResolve, "promiseResolve"),
        (Item::NoPromiseHook, "kNoPromiseHook"),
    ] {
        let name = cx.new_string(name)?;
        let symbol = cx.new_symbol(name)?;
        d.put(cx, item, symbol)?;
    }
    for (item, name) in [
        (Item::KeyGetStore, "getStore"),
        (Item::KeyEnterWith, "enterWith"),
        (Item::KeyRun, "run"),
        (Item::KeyRunInAsyncScope, "runInAsyncScope"),
        (Item::KeyDestroyed, "destroyed"),
        (Item::KeyDispose, "dispose"),
    ] {
        let key = cx.key(name);
        d.put(cx, item, key.value())?;
    }
    for (item, on, name, length) in [
        (Item::Apply, IntrinsicId::Reflect, "apply", 3),
        (Item::Bind, IntrinsicId::FunctionPrototype, "bind", 1),
    ] {
        if let Some(f) = host_of(on, name) {
            let f = calls::closure(cx, f, name, length, Local::undefined());
            d.put(cx, item, f)?;
        }
    }
    storage::make(cx, d)?;
    resource::make(cx, d)?;
    hooks::make(cx, d)?;
    let providers = cx.new_object_with_proto(Local::null());
    for (i, name) in (0..).zip(PROVIDERS) {
        let fixed = PropertyDescriptor::data(Local::int32(i), false, true, false);
        cx.define_property_or_throw(providers, name, fixed)?;
    }
    cx.prevent_extensions(providers)?;
    d.put(cx, Item::Providers, providers)?;
    let exports = cx.new_object();
    cx.define_host_members(exports, exports_table, d.value())?;
    let record = cx.new_global(d.value());
    shared(cx)?.hooks.set_record(record);
    Ok(exports.into())
}

fn storage_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    Ok(d.item(cx, Item::Storage))
}

fn execution_id<'s>(cx: &mut Cx<'s>, _this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    Ok(Local::number(shared(cx)?.hooks.now().id))
}

struct ExecutionId;

impl HostDataForm for ExecutionId {
    #[inline(always)]
    fn answer<'s>(
        _cx: &mut Cx<'s>,
        _data: Local<'s>,
        _this: Local<'s>,
        _a: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        state::with_current(|rt| Local::number(rt.hooks.now().id))
    }
}

fn trigger_id<'s>(cx: &mut Cx<'s>, _this: Local<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    Ok(Local::number(shared(cx)?.hooks.now().trigger))
}

fn execution_resource<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (d, rt) = (Data::of(cx, &args)?, shared(cx)?);
    scope::resource(cx, &rt, d)
}

/// `queueMicrotask(f)`: a job of the engine, which takes the context with it. It has ids only if somebody can read them,
/// as in node.
#[inline]
pub(crate) fn queue_microtask<'s>(cx: &mut Cx<'s>, f: Local<'s>) -> JsResult<()> {
    if scope::may_be_on() {
        return queue_watched(cx, f);
    }
    cx.enqueue_job(f, Local::undefined())
}

#[inline(never)]
fn queue_watched<'s>(cx: &mut Cx<'s>, f: Local<'s>) -> JsResult<()> {
    let rt = shared(cx)?;
    let watched = rt.hooks.record(cx).is_some_and(|d| {
        let hooks = d.item(cx, Item::Hooks).as_array();
        !cx.async_context().is_undefined() || hooks.and_then(|a| cx.array_length(a)) != Some(0)
    });
    if !watched {
        cx.enqueue_job(f, Local::undefined())?;
        return Ok(());
    }
    let kept = resource::of_microtask(cx, &rt, f)?;
    let job = calls::closure(cx, resource::run_microtask, "", 0, kept);
    match job.as_function() {
        Some(job) => cx.enqueue_job(job, Local::undefined()).map(|_| ()),
        None => Ok(()),
    }
}

// ---- what the parts share ------------------------------------------------------------------------

/// The prototype for a new object of the class `class`, or the TypeError of a call with no `new`.
fn proto_for<'s>(
    cx: &mut Cx<'s>,
    new_target: Local<'s>,
    class: &str,
) -> JsResult<Local<'s, JsObject>> {
    let Some(target) = new_target.as_object() else {
        let text = format!("Class constructor {class} cannot be invoked without 'new'");
        return Err(calls::type_error(cx, &text));
    };
    cx.get_prototype_from_constructor(target, IntrinsicId::ObjectPrototype)
}

/// The TypeError of `o.#name` for an object with no such field.
#[cold]
fn no_private(cx: &mut Cx<'_>, name: &str, verb: &str) -> Throw {
    let text = format!(
        "Cannot {verb} private member {name} from an object whose class did not declare it"
    );
    calls::type_error(cx, &text)
}

/// The TypeError of `ReflectApply(f, ..)` for a value that is no function.
#[cold]
fn not_callable<'s>(cx: &mut Cx<'s>, d: Data<'s>, f: Local<'s>) -> JsResult<Local<'s>> {
    let apply = d.item(cx, Item::Apply);
    let none = cx.new_array();
    calls::call(cx, apply, Local::undefined(), &[f, f, none.into()])
}
