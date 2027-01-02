//! The `Worker` class, resource limit helpers, and `environmentData` of `node:worker_threads`
//! (plan STD-RUST, lane sr-workers): a port of node v24.22.1 `lib/internal/worker.js` (MIT:
//! `THIRD-PARTY-LICENSE`, "Node.js") in Rust using `ep9_vm::HostTable` and `crate::flow`.
//!
//! ```text
//!  Worker extends EventEmitter (HostTable class)
//!    constructor(filename, options):
//!      super() -> option checks in node's order -> open handle -> new MessageChannel()
//!      -> port listeners + setupPortReferencing -> start thread (clone start record)
//!      -> process.nextTick(() => process.emit('worker', this))
//!    deliver_event / deliver_exit (called by worker.rs from the loop):
//!      dispatch worker[kOnMessage] / worker[kOnExit], catching throws into process.nextTick
//!    [Symbol.asyncDispose]: crate::flow awaiting this.terminate()
//! ```
//!
//! Every member that node calls by its public name (`this.emit`, `this.on`, `this.once`, `this.ref`,
//! `this.unref`, `this.removeAllListeners`, `this.terminate`, `publicPort.on/postMessage/unref/close`,
//! `process.nextTick/emit/emitWarning`, `path.isAbsolute/resolve`, `url.fileURLToPath`) is read at
//! that step so a program that replaces it sees its replacement called.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{
    Args, Cx, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, ObjectClass, Throw,
    WellKnownSymbol,
};

use super::super::async_hooks::scope::{self, Held};
use super::super::errors::{self, Code, Text, Word, validate};
use super::super::event_target::data::{Data, Item};
use super::super::event_target::{fail, js};
use super::super::worker_threads as ports;
use super::super::{diagnostics_channel, get, perf_hooks, shared, v8};
use super::stdio::{self, Ps};
use super::threads::{self, Question};
use super::{Event, Failed, News, Pair, StartConfig, StartKind, exec_argv};
use crate::clone;
use crate::flow::{self, Flow, FlowState, Got, Next};

/// The file that a stack trace names, matching node.
const FILE: &str = "node:internal/worker";

/// Items of the Worker class record ([`Data`]).
#[derive(Clone, Copy)]
enum Wk {
    K,
    Io,
    WorkerClass,
    ShareEnv,
    EmptyObj,
    EnvData,
    Live,
    // symbols matching node's lib/internal/worker.js
    Handle,
    PublicPort,
    Dispose,
    OnExit,
    OnMessage,
    IsOnline,
    /// The key of the record of the streams of a worker ([`Ps`]).
    ParentSideStdio,
    /// The number of the last question.
    LastQuestion,
    // functions and templates (created lazily on first use)
    EluFn,
    LikeLimits,
    LikeHandle,
    LikeStartRecord,
    LikeZeroElu,
    Len,
}

impl Item for Wk {
    #[inline(always)]
    fn at(self) -> u64 {
        self as u64
    }
}

const fn item(i: Wk) -> ep9_vm::HostKey {
    ep9_vm::HostKey::Item(i as u32)
}

fn worker_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("Worker", 1, new_worker_class);
    t.method("postMessage", 0, post_message);
    t.method("terminate", 1, terminate);
    t.method("ref", 0, worker_ref);
    t.method("unref", 0, worker_unref);
    t.getter("threadId", get_thread_id);
    t.getter("threadName", get_thread_name);
    t.getter("stdin", get_stdin);
    t.getter("stdout", get_output::<1>);
    t.getter("stderr", get_output::<2>);
    t.getter("resourceLimits", get_resource_limits);
    t.method("getHeapSnapshot", 1, get_heap_snapshot);
    t.method("getHeapStatistics", 0, get_heap_statistics);
    t.method("cpuUsage", 1, cpu_usage);
    t.method("startCpuProfile", 0, start_cpu_profile);
    t.method("startHeapProfile", 0, start_heap_profile);
    t.method(item(Wk::OnExit), 4, on_exit).named("[kOnExit]");
    t.method(item(Wk::OnMessage), 2, on_message)
        .named("[kOnMessage]");
    t.method(item(Wk::Dispose), 0, dispose).named("[kDispose]");
    t.method(WellKnownSymbol::ASYNC_DISPOSE, 0, async_dispose);
}

#[inline(never)]
fn put_symbol<'s>(cx: &mut Cx<'s>, wk: Data<'s>, slot: Wk, name: &str) -> JsResult<()> {
    let s = cx.key(name).value();
    let sym = cx.new_symbol(s)?;
    wk.put(cx, slot, sym)
}

/// Makes `K.mods["ep9:worker"]`. Templates, Maps, and helpers are created lazily on first use so
/// `require('node:worker_threads')` stays fast.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let io = get(cx, k, ports::RECORD)?;
    let emitter = get(cx, k, "node:events")?;

    let wk = Data::make::<{ Wk::Len as usize }>(cx);
    wk.put(cx, Wk::K, k)?;
    wk.put(cx, Wk::Io, io)?;

    let share_text = cx.new_string("nodejs.worker_threads.SHARE_ENV")?;
    let share_env = cx.symbol_for(share_text)?;
    wk.put(cx, Wk::ShareEnv, share_env)?;

    put_symbol(cx, wk, Wk::Handle, "kHandle")?;
    put_symbol(cx, wk, Wk::PublicPort, "kPublicPort")?;
    put_symbol(cx, wk, Wk::Dispose, "kDispose")?;
    put_symbol(cx, wk, Wk::OnExit, "kOnExit")?;
    put_symbol(cx, wk, Wk::OnMessage, "kOnMessage")?;
    put_symbol(cx, wk, Wk::IsOnline, "kIsOnline")?;
    put_symbol(cx, wk, Wk::ParentSideStdio, "kParentSideStdio")?;
    wk.put(cx, Wk::LastQuestion, Local::int32(0))?;

    let parent = emitter.as_function();
    let worker_class = cx.new_host_class(worker_table, wk.value(), parent)?;
    wk.put(cx, Wk::WorkerClass, worker_class)?;

    let record = cx.new_object_with_proto(Local::null());
    cx.create_data_property_or_throw(record, "Worker", worker_class)?;
    Ok(record.into())
}

#[inline(never)]
fn call_method<'s>(
    cx: &mut Cx<'s>,
    target: Local<'s>,
    name: &str,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let f = js::get(cx, target, name)?;
    js::call(cx, f, target, args)
}

fn ensure_env_data<'s>(cx: &mut Cx<'s>, wk: Data<'s>) -> JsResult<Local<'s, JsObject>> {
    if let Some(m) = wk.item(cx, Wk::EnvData).as_object() {
        return Ok(m);
    }
    let map_proto = cx.intrinsic(IntrinsicId::MapPrototype);
    let m = cx.new_collection(map_proto, ObjectClass::Map);
    wk.put(cx, Wk::EnvData, m)?;
    Ok(m)
}

fn ensure_live<'s>(cx: &mut Cx<'s>, wk: Data<'s>) -> JsResult<Local<'s, JsObject>> {
    if let Some(m) = wk.item(cx, Wk::Live).as_object() {
        return Ok(m);
    }
    let m = cx.new_collection(Local::null(), ObjectClass::Map);
    wk.put(cx, Wk::Live, m)?;
    Ok(m)
}

fn ensure_empty_obj<'s>(cx: &mut Cx<'s>, wk: Data<'s>) -> JsResult<Local<'s>> {
    let v = wk.item(cx, Wk::EmptyObj);
    if !v.is_undefined() {
        return Ok(v);
    }
    let empty = cx.new_object_with_proto(Local::null());
    cx.set_own_integrity(empty, true)?;
    wk.put(cx, Wk::EmptyObj, empty)?;
    Ok(empty.into())
}

fn ensure_like_limits<'s>(cx: &mut Cx<'s>, wk: Data<'s>) -> JsResult<Local<'s, JsObject>> {
    if let Some(like) = wk.like(cx, Wk::LikeLimits) {
        return Ok(like);
    }
    let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let neg_one = Local::number(-1.0);
    let fields = [
        (cx.key("maxYoungGenerationSizeMb"), neg_one),
        (cx.key("maxOldGenerationSizeMb"), neg_one),
        (cx.key("codeRangeSizeMb"), neg_one),
        (cx.key("stackSizeMb"), neg_one),
    ];
    let like = cx.new_template(obj_proto, &fields);
    wk.put(cx, Wk::LikeLimits, like)?;
    Ok(like)
}

fn elu_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("eventLoopUtilization", 2, event_loop_utilization)
        .constructs();
}

/// What node's handle of a worker has beside the members of `Worker`: `async_hooks` shows it.
fn handle_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("ref", 0, handle_ref::<true>);
    t.method("unref", 0, handle_ref::<false>);
    t.method("hasRef", 0, handle_has_ref);
}

fn handle_ref<'s, const ON: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let id = handle_id(cx, this)?;
    super::set_worker_ref(cx, id, ON)?;
    Ok(Local::undefined())
}

/// undefined once the worker has ended.
fn handle_has_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let id = handle_id(cx, this)?;
    let rt = shared(cx)?;
    let refed = id.and_then(|id| super::has_ref(&rt, id));
    Ok(refed.map_or(Local::undefined(), Local::boolean))
}

fn ensure_worker_templates<'s>(cx: &mut Cx<'s>, wk: Data<'s>) -> JsResult<()> {
    if !wk.item(cx, Wk::EluFn).is_undefined() {
        return Ok(());
    }
    let obj_proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let zero = Local::int32(0);
    let handle_fields = [
        (cx.key("id"), zero),
        (cx.key("threadId"), zero),
        (cx.key("threadName"), Local::undefined()),
        (cx.key("limits"), Local::undefined()),
    ];
    let handle_proto = cx.new_object_with_proto(obj_proto);
    cx.define_host_members(handle_proto, handle_table, wk.value())?;
    let like_handle = cx.new_template(handle_proto, &handle_fields);
    wk.put(cx, Wk::LikeHandle, like_handle)?;

    let start_fields = [
        (cx.key("publicPort"), Local::undefined()),
        (cx.key("workerData"), Local::undefined()),
        (cx.key("environmentData"), Local::undefined()),
    ];
    let like_start = cx.new_template(obj_proto, &start_fields);
    wk.put(cx, Wk::LikeStartRecord, like_start)?;

    let zero_elu_fields = [
        (cx.key("idle"), zero),
        (cx.key("active"), zero),
        (cx.key("utilization"), zero),
    ];
    let like_zero_elu = cx.new_template(obj_proto, &zero_elu_fields);
    wk.put(cx, Wk::LikeZeroElu, like_zero_elu)?;

    let holder = cx.new_object_with_proto(Local::null());
    cx.define_host_members(holder, elu_table, wk.value())?;
    let elu_fn = js::get(cx, holder, "eventLoopUtilization")?;
    wk.put(cx, Wk::EluFn, elu_fn)?;
    Ok(())
}

#[cold]
fn broken(cx: &mut Cx<'_>) -> Throw {
    cx.throw_type_error("ep9_rt: the keep table entry ep9:worker is broken")
}

/// Extracts `Data` from `K.mods["ep9:worker"]` (making it on first use).
pub(crate) fn data_of<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Data<'s>> {
    let record = get(cx, k, super::RECORD)?;
    let Some(obj) = record.as_object() else {
        return Err(broken(cx));
    };
    let class = cx.get(obj, "Worker")?;
    let data = class
        .as_function()
        .filter(|f| cx.runs_host(*f, new_worker_class))
        .and_then(|f| Data::from(cx.closure_data(f)));
    match data {
        Some(wk) => Ok(wk),
        None => Err(broken(cx)),
    }
}

/// Exposes `(Worker, SHARE_ENV)` to `node:worker_threads`.
pub(crate) fn exports_of<'s>(cx: &mut Cx<'s>, wk: Data<'s>) -> (Local<'s>, Local<'s>) {
    (wk.item(cx, Wk::WorkerClass), wk.item(cx, Wk::ShareEnv))
}

/// Copies a worker's inherited `environmentData` Map into this thread's `environmentData`.
pub(crate) fn assign_environment_data<'s>(
    cx: &mut Cx<'s>,
    wk: Data<'s>,
    data: Local<'s>,
) -> JsResult<()> {
    if data.is_undefined() {
        return Ok(());
    }
    let env_data = ensure_env_data(cx, wk)?;
    if let Some(src) = data.as_object()
        && cx.object_class(src) == Some(ObjectClass::Map)
    {
        let mut cursor = cx.collection_cursor(src, ObjectClass::Map)?;
        while let Some((key, val)) = cx.collection_next(&mut cursor) {
            if val.is_undefined() {
                cx.collection_delete(env_data, ObjectClass::Map, key)?;
            } else {
                cx.collection_set(env_data, ObjectClass::Map, key, val)?;
            }
        }
        return Ok(());
    }
    let cb = cx.new_builtin_closure(assign_env_cb, "", 2, wk.value());
    call_method(cx, data, "forEach", &[cb.into()])?;
    Ok(())
}

fn assign_env_cb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wk = Data::of(cx, &args)?;
    set_environment_data_on(cx, wk, args.get(1), args.get(0))?;
    Ok(Local::undefined())
}

/// `{ maxYoungGenerationSizeMb, maxOldGenerationSizeMb, codeRangeSizeMb, stackSizeMb }`.
#[inline(never)]
fn make_limits_obj<'s>(
    cx: &mut Cx<'s>,
    wk: Data<'s>,
    vals: &[Local<'s>; 4],
) -> JsResult<Local<'s, JsObject>> {
    let like = ensure_like_limits(cx, wk)?;
    if let Some(o) = cx.new_object_from(like, vals) {
        return Ok(o);
    }
    let o = cx.new_object();
    cx.create_data_property_or_throw(o, "maxYoungGenerationSizeMb", vals[0])?;
    cx.create_data_property_or_throw(o, "maxOldGenerationSizeMb", vals[1])?;
    cx.create_data_property_or_throw(o, "codeRangeSizeMb", vals[2])?;
    cx.create_data_property_or_throw(o, "stackSizeMb", vals[3])?;
    Ok(o)
}

/// `{ maxYoungGenerationSizeMb, maxOldGenerationSizeMb, codeRangeSizeMb, stackSizeMb }`.
pub(crate) fn make_resource_limits<'s>(
    cx: &mut Cx<'s>,
    wk: Data<'s>,
    limits: [f64; 4],
) -> JsResult<Local<'s, JsObject>> {
    let vals = [
        Local::number(limits[0]),
        Local::number(limits[1]),
        Local::number(limits[2]),
        Local::number(limits[3]),
    ];
    make_limits_obj(cx, wk, &vals)
}

/// `setEnvironmentData(key, value)` backing store.
pub(crate) fn set_environment_data_on<'s>(
    cx: &mut Cx<'s>,
    wk: Data<'s>,
    key: Local<'s>,
    val: Local<'s>,
) -> JsResult<()> {
    if val.is_undefined() {
        if let Some(env_data) = wk.item(cx, Wk::EnvData).as_object() {
            cx.collection_delete(env_data, ObjectClass::Map, key)?;
        }
    } else {
        let env_data = ensure_env_data(cx, wk)?;
        cx.collection_set(env_data, ObjectClass::Map, key, val)?;
    }
    Ok(())
}

/// `getEnvironmentData(key)` backing store.
pub(crate) fn get_environment_data_on<'s>(
    cx: &mut Cx<'s>,
    wk: Data<'s>,
    key: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(env_data) = wk.item(cx, Wk::EnvData).as_object() else {
        return Ok(Local::undefined());
    };
    Ok(cx
        .collection_get(env_data, ObjectClass::Map, key)?
        .unwrap_or_else(Local::undefined))
}

// ---- delivery from the event loop -------------------------------------------------------------------

/// Delivers one non-exit event for the worker with loop handle `id`.
pub(super) fn deliver_event<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: u32,
    news: &News,
) -> JsResult<()> {
    let wk = data_of(cx, k)?;
    let live = wk.object(cx, Wk::Live)?;
    let key = Local::number(f64::from(id));
    let Some(worker) = cx.collection_get(live, ObjectClass::Map, key)? else {
        return Ok(());
    };
    if let Event::Text { fd, chunks } = &news.0
        && let Some(ps) = streams_of(cx, wk, worker)?
        && stdio::arrived_directly(cx, ps, *fd, chunks)?
    {
        return Ok(());
    }
    let (name, data) = super::told(cx, k, news)?;
    dispatch(cx, wk, worker, name, data)
}

/// The record of the streams of `worker`; `None` if the program has put something else there.
fn streams_of<'s>(cx: &mut Cx<'s>, wk: Data<'s>, worker: Local<'s>) -> JsResult<Option<Data<'s>>> {
    let key = wk.key(cx, Wk::ParentSideStdio)?;
    Ok(Data::from(js::get_key(cx, worker, key)?))
}

/// Delivers the exit of the worker with loop handle `id`, with any unseen events first.
pub(super) fn deliver_exit<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    id: u32,
    code: i32,
    news: &[News],
    failed: Option<&Failed>,
) -> JsResult<()> {
    let wk = data_of(cx, k)?;
    let live = wk.object(cx, Wk::Live)?;
    let key = Local::number(f64::from(id));
    let Some(worker) = cx.collection_get(live, ObjectClass::Map, key)? else {
        return Ok(());
    };
    cx.collection_delete(live, ObjectClass::Map, key)?;
    let list = cx.new_array();
    let mut at = 0u64;
    for one in news {
        let (name, data) = super::told(cx, k, one)?;
        cx.create_data_property_index_or_throw(list, at, name)?;
        cx.create_data_property_index_or_throw(list, at + 1, data)?;
        at += 2;
    }
    let (custom_err, reason) = match failed {
        Some(Failed::Init(text)) => ("ERR_WORKER_INIT_FAILED", text.as_str()),
        Some(Failed::Memory) => ("ERR_WORKER_OUT_OF_MEMORY", "JS heap out of memory"),
        None => ("", ""),
    };
    let (custom_err, reason) = match custom_err {
        "" => (Local::undefined(), Local::undefined()),
        code => (cx.new_string(code)?.into(), cx.new_string(reason)?.into()),
    };
    let on_exit_key = wk.key(cx, Wk::OnExit)?;
    let f = js::get_key(cx, worker, on_exit_key)?;
    js::call(
        cx,
        f,
        worker,
        &[Local::int32(code), list.into(), custom_err, reason],
    )?;
    Ok(())
}

/// Calls `worker[kOnMessage](type, data)`; any throw goes to `process.nextTick(() => { throw err; })`.
fn dispatch<'s>(
    cx: &mut Cx<'s>,
    wk: Data<'s>,
    worker: Local<'s>,
    ty: Local<'s>,
    data: Local<'s>,
) -> JsResult<()> {
    let key = wk.key(cx, Wk::OnMessage)?;
    let r = js::get_key(cx, worker, key).and_then(|f| js::call(cx, f, worker, &[ty, data]));
    if let Err(t) = r {
        let err = cx.catch_exception(t)?;
        let k = wk.object(cx, Wk::K)?;
        let process = get(cx, k, "node:process")?;
        let next_tick = js::get(cx, process, "nextTick")?;
        let rethrow = cx.new_builtin_closure(super::host_throw, "", 0, err);
        js::call(cx, next_tick, process, &[rethrow.into()])?;
    }
    Ok(())
}

// ---- helpers for Worker constructor -----------------------------------------------------------------

/// `isURL(self)` of node's `lib/internal/url.js` (worker.js:90-92).
fn is_url<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
    if v.is_undefined_or_null() {
        return Ok(false);
    }
    let href = cx.get_v(v, "href")?;
    if !cx.to_boolean(href) {
        return Ok(false);
    }
    let protocol = cx.get_v(v, "protocol")?;
    if !cx.to_boolean(protocol) {
        return Ok(false);
    }
    if !cx.get_v(v, "auth")?.is_undefined() {
        return Ok(false);
    }
    Ok(cx.get_v(v, "path")?.is_undefined())
}

/// True if `s` starts with `./`, `../`, `.\`, or `..\` (plain scanner, equivalent to `/^\.\.?[\\/]/`).
fn is_relative_worker_path(s: &str) -> bool {
    matches!(
        s.as_bytes(),
        [b'.', b'/' | b'\\', ..] | [b'.', b'.', b'/' | b'\\', ..]
    )
}

/// Enumerable own string key-value pairs of `env` (matching Node's `Object.entries(env)`:
/// snapshot all own enumerable string entries first so an earlier value's `ToString` cannot mutate
/// later entries before they are read).
fn pairs_of<'s>(cx: &mut Cx<'s>, env: Local<'s>) -> JsResult<Vec<Pair>> {
    let obj = cx.to_object(env)?;
    let keys = cx.own_property_keys(obj)?;
    let len = clone::array_len(cx, keys.into())?;
    let snap = cx.new_array();
    let mut snap_len = 0u64;
    for i in 0..len {
        cx.poll_interrupt()?;
        let key = cx.get_index(keys, i)?;
        let Some(key_str) = key.as_string() else {
            continue;
        };
        let prop_key = cx.to_property_key(key)?;
        let Some(desc) = cx.get_own_property(obj, prop_key)? else {
            continue;
        };
        if desc.enumerable != Some(true) {
            continue;
        }
        let val = cx.get(obj, prop_key)?;
        cx.create_data_property_index_or_throw(snap, snap_len, key_str)?;
        cx.create_data_property_index_or_throw(snap, snap_len + 1, val)?;
        snap_len += 2;
    }
    let mut pairs: Vec<Pair> = Vec::with_capacity((snap_len / 2) as usize);
    let mut i = 0u64;
    while i < snap_len {
        cx.poll_interrupt()?;
        let k = cx.get_index(snap, i)?;
        let v = cx.get_index(snap, i + 1)?;
        let k_text = cx.to_rust_string(k)?;
        let v_text = cx.to_rust_string(v)?;
        pairs.push((k_text, v_text));
        i += 2;
    }
    Ok(pairs)
}

/// `[String(list[0]), String(list[1]), ...]` (like `String(v)`: converts Symbols via
/// `SymbolDescriptiveString` instead of throwing `ToString(Symbol)`). Re-reads `length` on each
/// step so shrinking a proxied array does not read deleted indices.
fn texts_of<'s>(cx: &mut Cx<'s>, list: Local<'s>) -> JsResult<Vec<String>> {
    let obj = cx.to_object(list)?;
    let mut out: Vec<String> = Vec::new();
    let mut i = 0u64;
    loop {
        cx.poll_interrupt()?;
        let len_v = cx.get(obj, "length")?;
        let len = cx.to_length(len_v)?;
        if i >= len {
            break;
        }
        let v = cx.get_index(obj, i)?;
        if let Some(sym) = v.as_symbol() {
            let desc = cx.symbol_description(sym);
            let mut text = String::from("Symbol(");
            if let Some(s) = desc.as_string() {
                text.push_str(&cx.to_rust_string(s)?);
            }
            text.push(')');
            out.push(text);
        } else {
            let s = cx.to_string(v)?;
            out.push(cx.to_rust_string(s)?);
        }
        i += 1;
    }
    Ok(out)
}

/// `parseResourceLimits(obj)` (worker.js:380-393).
fn parse_resource_limits<'s>(cx: &mut Cx<'s>, obj: Local<'s>) -> JsResult<[f64; 4]> {
    let mut ret = [-1.0; 4];
    let Some(o) = obj.as_object().filter(|_| !obj.is_callable()) else {
        return Ok(ret);
    };
    if cx.get(o, "maxOldGenerationSizeMb")?.is_number() {
        let v = cx.get(o, "maxOldGenerationSizeMb")?;
        let n = cx.to_number(v)?;
        ret[1] = if n.is_nan() { f64::NAN } else { n.max(2.0) };
    }
    if cx.get(o, "maxYoungGenerationSizeMb")?.is_number() {
        let v = cx.get(o, "maxYoungGenerationSizeMb")?;
        ret[0] = cx.to_number(v)?;
    }
    if cx.get(o, "codeRangeSizeMb")?.is_number() {
        let v = cx.get(o, "codeRangeSizeMb")?;
        ret[2] = cx.to_number(v)?;
    }
    if cx.get(o, "stackSizeMb")?.is_number() {
        let v = cx.get(o, "stackSizeMb")?;
        ret[3] = cx.to_number(v)?;
    }
    Ok(ret)
}

#[cold]
fn worker_path_error(cx: &mut Cx<'_>, filename: &str) -> Throw {
    let mut text = Text::new();
    text.push(
        "The worker script or module filename must be an absolute path or a \
         relative path starting with './' or '../'.",
    );
    if filename.starts_with("file://") {
        text.push(" Wrap file:// URLs with `new URL`.");
    }
    if filename.starts_with("data:text/javascript") {
        text.push(" Wrap data: URLs with `new URL`.");
    }
    text.push(" Received \"");
    text.push(filename);
    text.push("\"");
    errors::throw(cx, Code::WorkerPath, text)
}

// ---- Worker constructor and methods -----------------------------------------------------------------

/// `new Worker(filename, options = kEmptyObject)` (node lib/internal/worker.js).
fn new_worker_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    if new_target.is_undefined() {
        return Err(fail::no_new(cx, &args, "Worker"));
    }
    let wk = Data::of(cx, &args)?;
    let k = wk.object(cx, Wk::K)?;
    let this_obj = cx.construct_super(args.callee(), &[], new_target)?;
    let this: Local<'s> = this_obj.into();

    let filename = args.get(0);
    let options = match args.get(1) {
        v if v.is_undefined() => ensure_empty_obj(cx, wk)?,
        v => v,
    };

    let v = cx.get_v(options, "execArgv")?;
    if cx.to_boolean(v) {
        let v = cx.get_v(options, "execArgv")?;
        validate::array(cx, v, "options.execArgv".into())?;
    }

    let v = cx.get_v(options, "argv")?;
    let argv: Vec<String> = if cx.to_boolean(v) {
        let v = cx.get_v(options, "argv")?;
        validate::array(cx, v, "options.argv".into())?;
        let v = cx.get_v(options, "argv")?;
        texts_of(cx, v)?
    } else {
        Default::default()
    };

    let v = cx.get_v(options, "eval")?;
    let (kind, entry) = if cx.to_boolean(v) {
        if !filename.is_string() {
            let eval_val = cx.get_v(options, "eval")?;
            return Err(errors::invalid_arg_value(
                cx,
                &Word::from("options.eval"),
                eval_val,
                &Word::from("must be false when 'filename' is not a string"),
            ));
        }
        (StartKind::Classic, cx.to_rust_string(filename)?)
    } else if is_url(cx, filename)? && {
        let proto = cx.get_v(filename, "protocol")?;
        proto.is_string() && cx.to_rust_string(proto)? == "data:"
    } {
        let s = cx.to_string(filename)?;
        (StartKind::DataUrl, cx.to_rust_string(s)?)
    } else {
        let path_mod = get(cx, k, "node:path")?;
        let resolved = if is_url(cx, filename)? {
            let url_mod = get(cx, k, "node:url")?;
            let f = js::get(cx, url_mod, "fileURLToPath")?;
            let p = js::call(cx, f, url_mod, &[filename])?;
            cx.to_rust_string(p)?
        } else if !filename.is_string() {
            return Err(errors::invalid_arg_type(
                cx,
                &Word::from("filename"),
                &[Word::from("string"), Word::from("URL")],
                filename,
            ));
        } else {
            let is_abs_fn = js::get(cx, path_mod, "isAbsolute")?;
            let is_abs_v = js::call(cx, is_abs_fn, path_mod, &[filename])?;
            let is_abs = cx.to_boolean(is_abs_v);
            let raw = cx.to_rust_string(filename)?;
            if is_abs || is_relative_worker_path(&raw) {
                let res_fn = js::get(cx, path_mod, "resolve")?;
                let p = js::call(cx, res_fn, path_mod, &[filename])?;
                cx.to_rust_string(p)?
            } else {
                return Err(worker_path_error(cx, &raw));
            }
        };
        (StartKind::File, resolved)
    };

    let process = get(cx, k, "node:process")?;
    let share_env = wk.item(cx, Wk::ShareEnv);
    let mut is_share_env = false;
    let mut has_env = false;
    let env_is_obj = {
        let v = cx.get_v(options, "env")?;
        v.is_null() || (v.is_object() && !v.is_callable())
    };
    let env: Vec<Pair> = if env_is_obj && !cx.get_v(options, "env")?.is_null() {
        has_env = true;
        let env_val = cx.get_v(options, "env")?;
        pairs_of(cx, env_val)?
    } else if cx.get_v(options, "env")?.is_undefined_or_null() {
        let proc_env = js::get(cx, process, "env")?;
        pairs_of(cx, proc_env)?
    } else {
        let env_val = cx.get_v(options, "env")?;
        if env_val.is_same_bits(&share_env) {
            is_share_env = true;
            let proc_env = js::get(cx, process, "env")?;
            pairs_of(cx, proc_env)?
        } else {
            let bad = cx.get_v(options, "env")?;
            return Err(errors::invalid_arg_type(
                cx,
                &Word::from("options.env"),
                &[
                    Word::from("object"),
                    Word::from("undefined"),
                    Word::from("null"),
                    Word::from("worker_threads.SHARE_ENV"),
                ],
                bad,
            ));
        }
    };

    let v = cx.get_v(options, "name")?;
    let name = if cx.to_boolean(v) {
        let v = cx.get_v(options, "name")?;
        validate::string(cx, v, "options.name".into())?;
        let raw = cx.get_v(options, "name")?;
        if raw.is_undefined_or_null() {
            return Err(cx.throw_type_error("String.prototype.trim called on null or undefined"));
        }
        let s = match raw.as_string() {
            Some(s) => s,
            None => cx.to_string(raw)?,
        };
        let trimmed = cx.string_trim(s, true, true);
        cx.to_rust_string(trimmed)?
    } else {
        "WorkerThread".to_owned()
    };

    let given = cx.get_v(options, "execArgv")?;
    let has_exec_argv = cx.to_boolean(given);
    let exec_argv_src = match has_exec_argv {
        true => given,
        false => js::get(cx, process, "execArgv")?,
    };
    let exec_argv = texts_of(cx, exec_argv_src)?;
    let parent_openssl_ca = shared(cx)?.node.on("--use-openssl-ca");
    let env_system_ca = env
        .iter()
        .any(|(name, value)| name == "NODE_USE_SYSTEM_CA" && value == "1");
    let node_options = env
        .iter()
        .find(|(name, _)| name == "NODE_OPTIONS")
        .map(|(_, text)| text.as_str());
    let exec_argv = match exec_argv::validate(
        &exec_argv,
        node_options,
        has_exec_argv,
        has_env,
        env_system_ca,
        parent_openssl_ca,
    ) {
        Ok(taken) => taken,
        Err((what, bad)) => {
            refuse(cx, what, bad)?;
            let empty: Vec<String> = Vec::new();
            empty
        }
    };
    let limits_opt = cx.get_v(options, "resourceLimits")?;
    let mut limits = parse_resource_limits(cx, limits_opt)?;

    let track = cx.get_v(options, "trackUnmanagedFds")?;
    let track_fds = track.is_undefined_or_null() || cx.to_boolean(track);

    // Open the worker handle before the MessageChannel so POLL serves 'online' before a message.
    ensure_worker_templates(cx, wk)?;
    let (handle_id, thread_id, default_stack) = super::open_worker(cx)?;
    if limits[3] <= 0.0 || limits[3].is_nan() {
        limits[3] = default_stack;
    }

    let handle_obj = make_handle_obj(cx, wk, handle_id, thread_id, &name, limits)?;
    scope::hold(cx, Held::Handle(handle_id), "WORKER", handle_obj)?;
    let mut own = [false; 3];
    for (name, own) in ["stdin", "stdout", "stderr"].into_iter().zip(&mut own) {
        let v = cx.get_v(options, name)?;
        *own = cx.to_boolean(v);
    }
    let has_stdin = own.first().copied().unwrap_or(false);
    let streams = stdio::open_parent(cx, k, handle_id, own)?;
    let streams_key = wk.key(cx, Wk::ParentSideStdio)?;
    cx.put(this, streams_key, streams.value())?;
    let handle_key = wk.key(cx, Wk::Handle)?;
    cx.put(this, handle_key, handle_obj)?;

    let io = wk.item(cx, Wk::Io);
    let channel_ctor = js::get(cx, io, "MessageChannel")?;
    let channel = js::construct(cx, channel_ctor, &[])?;
    let port_to_parent = js::get(cx, channel, "port1")?;
    let port_to_worker = js::get(cx, channel, "port2")?;

    let started = (|| -> JsResult<()> {
        let port_key = wk.key(cx, Wk::PublicPort)?;
        cx.put(this, port_key, port_to_parent)?;

        let msg_cb = cx.new_builtin_closure(forward_msg, "", 1, this);
        let msg_key = cx.key("message").value();
        call_method(cx, port_to_parent, "on", &[msg_key, msg_cb.into()])?;

        let err_cb = cx.new_builtin_closure(forward_msg_err, "", 1, this);
        let err_key = cx.key("messageerror").value();
        call_method(cx, port_to_parent, "on", &[err_key, err_cb.into()])?;

        call_method(
            cx,
            io,
            "setupPortReferencing",
            &[port_to_parent, this, msg_key],
        )?;

        let online_key = wk.key(cx, Wk::IsOnline)?;
        cx.put(this, online_key, Local::boolean(false))?;

        let elu_fn = wk.item(cx, Wk::EluFn).as_function();
        let bound_elu: Local<'s> = match elu_fn {
            Some(f) => match cx.bind_plain_this(f, this) {
                Some(b) => b.into(),
                None => {
                    let b = cx.new_bound_function(f, this, args.rest(args.len()))?;
                    cx.set_function_length(b, 2.0)?;
                    let fn_name = cx.key("eventLoopUtilization").value();
                    cx.set_function_name(b, fn_name, Some("bound"))?;
                    b.into()
                }
            },
            None => return Err(broken(cx)),
        };
        let perf = cx.new_object();
        cx.create_data_property_or_throw(perf, "eventLoopUtilization", bound_elu)?;
        cx.put(this, "performance", perf)?;

        let live = ensure_live(cx, wk)?;
        cx.collection_set(
            live,
            ObjectClass::Map,
            Local::number(f64::from(handle_id)),
            this,
        )?;

        let transfer_list = cx.new_array();
        cx.create_data_property_index_or_throw(transfer_list, 0, port_to_worker)?;
        let given = cx.get_v(options, "transferList")?;
        if cx.to_boolean(given) {
            let given_obj = cx.to_object(given)?;
            let mut i = 0u64;
            loop {
                cx.poll_interrupt()?;
                let given_len_v = cx.get(given_obj, "length")?;
                let given_len = cx.to_length(given_len_v)?;
                if i >= given_len {
                    break;
                }
                let elem = cx.get_index(given_obj, i)?;
                cx.create_data_property_index_or_throw(transfer_list, i + 1, elem)?;
                i += 1;
            }
        }

        let worker_data = cx.get_v(options, "workerData")?;
        let env_data: Local<'s> = ensure_env_data(cx, wk)?.into();
        let record_vals = [port_to_worker, worker_data, env_data];
        let record = match wk
            .like(cx, Wk::LikeStartRecord)
            .and_then(|like| cx.new_object_from(like, &record_vals))
        {
            Some(o) => o,
            None => {
                let o = cx.new_object();
                cx.create_data_property_or_throw(o, "publicPort", port_to_worker)?;
                cx.create_data_property_or_throw(o, "workerData", worker_data)?;
                cx.create_data_property_or_throw(o, "environmentData", env_data)?;
                o
            }
        };

        let cfg = StartConfig {
            kind,
            entry,
            name,
            argv,
            exec_argv,
            has_exec_argv,
            has_env,
            env,
            share_env: is_share_env,
            track_fds,
            limits,
            has_stdin,
        };
        if let Some(failed) = super::start_worker(
            cx,
            k,
            handle_id,
            cfg,
            port_to_parent,
            record.into(),
            transfer_list.into(),
        )? {
            let msg = [failed.as_str()];
            return Err(errors::throw_with(cx, Code::WorkerInitFailed, &msg));
        }
        Ok(())
    })();

    if let Err(t) = started {
        let _ = super::abort_worker(cx, handle_id);
        let err = cx.catch_exception(t)?;
        scope::let_go(cx, Held::Handle(handle_id));
        let live = ensure_live(cx, wk)?;
        cx.collection_delete(live, ObjectClass::Map, Local::number(f64::from(handle_id)))?;
        let handle_key = wk.key(cx, Wk::Handle)?;
        let port_key = wk.key(cx, Wk::PublicPort)?;
        cx.put(this, handle_key, Local::null())?;
        cx.put(this, port_key, Local::null())?;
        call_method(cx, port_to_parent, "close", &[])?;
        call_method(cx, port_to_worker, "close", &[])?;
        return Err(cx.throw(err));
    }

    let emit_data = cx.new_record(&[process, this]);
    let emit_cb = cx.new_builtin_closure(emit_process_worker, "", 0, emit_data);
    call_method(cx, process, "nextTick", &[emit_cb.into()])?;
    diagnostics_channel::tell(cx, "worker_threads", |cx| {
        let o = cx.new_object();
        cx.create_data_property_or_throw(o, "worker", this)?;
        Ok(o.into())
    })?;
    Ok(this)
}

fn make_handle_obj<'s>(
    cx: &mut Cx<'s>,
    wk: Data<'s>,
    id: u32,
    thread_id: u32,
    name: &str,
    limits: [f64; 4],
) -> JsResult<Local<'s, JsObject>> {
    let name_s = cx.new_string(name)?;
    let limits_arr = super::numbers(cx, &limits)?;
    let vals = [
        Local::number(f64::from(id)),
        Local::number(f64::from(thread_id)),
        name_s.into(),
        limits_arr,
    ];
    if let Some(like) = wk.like(cx, Wk::LikeHandle)
        && let Some(o) = cx.new_object_from(like, &vals)
    {
        return Ok(o);
    }
    let o = cx.new_object();
    cx.create_data_property_or_throw(o, "id", vals[0])?;
    cx.create_data_property_or_throw(o, "threadId", vals[1])?;
    cx.create_data_property_or_throw(o, "threadName", vals[2])?;
    cx.create_data_property_or_throw(o, "limits", vals[3])?;
    Ok(o)
}

#[inline(never)]
fn forward_event<'s>(cx: &mut Cx<'s>, args: &Args<'s>, name: &str) -> JsResult<Local<'s>> {
    let worker = cx.closure_data(args.callee());
    let ev = cx.key(name).value();
    call_method(cx, worker, "emit", &[ev, args.get(0)])?;
    Ok(Local::undefined())
}

fn forward_msg<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    forward_event(cx, &args, "message")
}

fn forward_msg_err<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    forward_event(cx, &args, "messageerror")
}

fn emit_process_worker<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(pair) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    let process = cx.dense_element(pair, 0).unwrap_or_else(Local::undefined);
    let worker = cx.dense_element(pair, 1).unwrap_or_else(Local::undefined);
    let key = cx.key("worker").value();
    call_method(cx, process, "emit", &[key, worker])
}

/// `[kOnExit](code, events, customErr, customErrReason)` (worker.js:249-259).
fn on_exit<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wk = Data::of(cx, &args)?;
    let k = wk.object(cx, Wk::K)?;
    let port_key = wk.key(cx, Wk::PublicPort)?;
    let public_port = js::get_key(cx, this, port_key)?;
    super::drain_port(cx, k, public_port)?;

    let events = cx.to_object(args.get(1))?;
    let len_v = cx.get(events, "length")?;
    let len = cx.to_length(len_v)?;
    let mut i = 0u64;
    while i < len {
        cx.poll_interrupt()?;
        let ty = cx.get_index(events, i)?;
        let data = cx.get_index(events, i + 1)?;
        dispatch(cx, wk, this, ty, data)?;
        i += 2;
    }

    let msg_key = cx.key("message").value();
    call_method(cx, this, "removeAllListeners", &[msg_key])?;
    let errs_key = cx.key("messageerrors").value();
    call_method(cx, this, "removeAllListeners", &[errs_key])?;
    call_method(cx, public_port, "unref", &[])?;

    let dispose_key = wk.key(cx, Wk::Dispose)?;
    let dispose_fn = js::get_key(cx, this, dispose_key)?;
    js::call(cx, dispose_fn, this, &[])?;

    let custom_err = args.get(2);
    if !custom_err.is_undefined() {
        let name = cx.to_rust_string(custom_err)?;
        let code = match name.as_str() {
            "ERR_WORKER_OUT_OF_MEMORY" => Code::WorkerOutOfMemory,
            _ => Code::WorkerInitFailed,
        };
        let reason = cx.to_rust_string(args.get(3))?;
        let t = errors::throw_with(cx, code, &[&reason]);
        let err_obj = cx.catch_exception(t)?;
        let err_key = cx.key("error").value();
        call_method(cx, this, "emit", &[err_key, err_obj])?;
    }

    let exit_key = cx.key("exit").value();
    call_method(cx, this, "emit", &[exit_key, args.get(0)])?;
    call_method(cx, this, "removeAllListeners", &[])?;
    Ok(Local::undefined())
}

/// `[kOnMessage](type, data)` (worker.js:261-271).
fn on_message<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wk = Data::of(cx, &args)?;
    let ty = args.get(0);
    let ty_str = match ty.as_string() {
        Some(s) => cx.to_rust_string(s)?,
        None => String::new(),
    };
    match ty_str.as_str() {
        "online" => {
            let key = wk.key(cx, Wk::IsOnline)?;
            cx.put(this, key, Local::boolean(true))?;
            let online = cx.key("online").value();
            call_method(cx, this, "emit", &[online])
        }
        "error" => {
            let k = wk.object(cx, Wk::K)?;
            let serdes = get(cx, k, super::ERRORS)?;
            let err = call_method(cx, serdes, "deserializeError", &[args.get(1)])?;
            let key = cx.key("error").value();
            call_method(cx, this, "emit", &[key, err])
        }
        "stdio" => {
            let k = wk.object(cx, Wk::K)?;
            if let (Some(ps), Some(list)) = (streams_of(cx, wk, this)?, args.get(1).as_array()) {
                stdio::arrived(cx, k, ps, list)?;
            }
            Ok(Local::undefined())
        }
        "more" => {
            let k = wk.object(cx, Wk::K)?;
            if let Some(ps) = streams_of(cx, wk, this)? {
                stdio::stdin_more(cx, k, ps)?;
            }
            Ok(Local::undefined())
        }
        "answer" => {
            if let (Some(ps), Some(parts)) = (streams_of(cx, wk, this)?, args.get(1).as_array()) {
                answered(cx, ps, parts)?;
            }
            Ok(Local::undefined())
        }
        _ => {
            let t = errors::throw_with(cx, Code::WorkerUnserializableError, &[]);
            let err = cx.catch_exception(t)?;
            let key = cx.key("error").value();
            call_method(cx, this, "emit", &[key, err])
        }
    }
}

/// `[kDispose]()` (worker.js:273-276).
fn dispose<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wk = Data::of(cx, &args)?;
    let handle_key = wk.key(cx, Wk::Handle)?;
    let port_key = wk.key(cx, Wk::PublicPort)?;
    cx.put(this, handle_key, Local::null())?;
    cx.put(this, port_key, Local::null())?;
    if let Some(ps) = streams_of(cx, wk, this)? {
        stdio::close_parent(cx, ps)?;
        reject_questions(cx, ps)?;
    }
    Ok(Local::undefined())
}

/// `postMessage(...args)` (worker.js:278-282).
fn post_message<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wk = Data::of(cx, &args)?;
    let port_key = wk.key(cx, Wk::PublicPort)?;
    let port = js::get_key(cx, this, port_key)?;
    if port.is_null() {
        return Ok(Local::undefined());
    }
    let f = js::get(cx, port, "postMessage")?;
    js::pass_on(cx, f, port, args)?;
    Ok(Local::undefined())
}

/// `terminate(callback)` (worker.js:284-308).
fn terminate<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wk = Data::of(cx, &args)?;
    call_method(cx, this, "ref", &[])?;

    let callback = args.get(0);
    let handle_key = wk.key(cx, Wk::Handle)?;
    if callback.is_callable() {
        let k = wk.object(cx, Wk::K)?;
        let process = get(cx, k, "node:process")?;
        let msg = cx.new_string(
            "Passing a callback to worker.terminate() is deprecated. \
             It returns a Promise instead.",
        )?;
        let kind = cx.new_string("DeprecationWarning")?;
        let code = cx.new_string("DEP0132")?;
        call_method(
            cx,
            process,
            "emitWarning",
            &[msg.into(), kind.into(), code.into()],
        )?;

        if js::get_key(cx, this, handle_key)?.is_null() {
            return resolved_undefined(cx);
        }
        let exit_key = cx.key("exit").value();
        let cb = cx.new_builtin_closure(terminate_callback_adapter, "", 1, callback);
        call_method(cx, this, "once", &[exit_key, cb.into()])?;
    }

    let handle = js::get_key(cx, this, handle_key)?;
    if handle.is_null() {
        return resolved_undefined(cx);
    }
    let id = handle_id(cx, handle)?;
    super::stop_worker(cx, id)?;

    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let (resolve, reject) = cx.create_resolving_functions(promise);
    let exit_key = cx.key("exit").value();
    if let Err(t) = call_method(cx, this, "once", &[exit_key, resolve.into()]) {
        let e = cx.catch_exception(t)?;
        let _ = cx.call(reject, Local::undefined(), &[e]);
    }
    Ok(promise.into())
}

fn resolved_undefined<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let p = cx.new_promise(proto);
    cx.resolve_pending(p, Local::undefined())?;
    Ok(p.into())
}

fn terminate_callback_adapter<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let cb = cx.closure_data(args.callee());
    js::call(cx, cb, Local::undefined(), &[Local::null(), args.get(0)])
}

/// `async [Symbol.asyncDispose]() { await this.terminate(); }`.
struct AsyncDisposeFlow;

impl Flow for AsyncDisposeFlow {
    fn step<'s>(
        cx: &mut Cx<'s>,
        state: FlowState<'s>,
        at: u32,
        got: Got<'s>,
    ) -> JsResult<Next<'s>> {
        match at {
            0 => {
                let this = state.this(cx);
                let term = js::get(cx, this, "terminate")?;
                let p = js::call(cx, term, this, &[])?;
                Ok(flow::wait(p, 1))
            }
            _ => {
                got.value(cx)?;
                Ok(flow::done(Local::undefined()))
            }
        }
    }
}

fn async_dispose<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(flow::start::<AsyncDisposeFlow>(cx, (args.callee(), this), &[])?.into())
}

fn handle_id<'s>(cx: &mut Cx<'s>, handle: Local<'s>) -> JsResult<Option<u32>> {
    let v = cx.get_v(handle, "id")?;
    Ok(v.as_number().map(|n| n as u32))
}

#[inline(never)]
fn set_ref_both<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    refed: bool,
) -> JsResult<Local<'s>> {
    let wk = Data::of(cx, args)?;
    let handle_key = wk.key(cx, Wk::Handle)?;
    let handle = js::get_key(cx, this, handle_key)?;
    if handle.is_null() {
        return Ok(Local::undefined());
    }
    let id = handle_id(cx, handle)?;
    super::set_worker_ref(cx, id, refed)?;
    let port_key = wk.key(cx, Wk::PublicPort)?;
    let port = js::get_key(cx, this, port_key)?;
    call_method(cx, port, if refed { "ref" } else { "unref" }, &[])?;
    Ok(Local::undefined())
}

fn worker_ref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_ref_both(cx, this, &args, true)
}

fn worker_unref<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    set_ref_both(cx, this, &args, false)
}

fn get_thread_id<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wk = Data::of(cx, &args)?;
    let key = wk.key(cx, Wk::Handle)?;
    let handle = js::get_key(cx, this, key)?;
    if handle.is_null() {
        return Ok(Local::int32(-1));
    }
    cx.get_v(handle, "threadId")
}

fn get_thread_name<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wk = Data::of(cx, &args)?;
    let key = wk.key(cx, Wk::Handle)?;
    let handle = js::get_key(cx, this, key)?;
    if handle.is_null() {
        return Ok(Local::null());
    }
    cx.get_v(handle, "threadName")
}

fn get_stdin<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wk = Data::of(cx, &args)?;
    let ps = streams_of(cx, wk, this)?;
    Ok(ps.map_or(Local::undefined(), |ps| ps.item(cx, Ps::Stdin)))
}

/// The getters of `stdout` (1) and `stderr` (2).
fn get_output<'s, const FD: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wk = Data::of(cx, &args)?;
    let k = wk.object(cx, Wk::K)?;
    match streams_of(cx, wk, this)? {
        Some(ps) => stdio::output(cx, k, ps, FD),
        None => Ok(Local::undefined()),
    }
}

fn get_resource_limits<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wk = Data::of(cx, &args)?;
    let key = wk.key(cx, Wk::Handle)?;
    let handle = js::get_key(cx, this, key)?;
    if handle.is_null() {
        return Ok(cx.new_object().into());
    }
    let limits_v = cx.get_v(handle, "limits")?;
    let arr = cx.to_object(limits_v)?;
    let mut vals = [Local::undefined(); 4];
    for (i, slot) in (0u64..).zip(&mut vals) {
        *slot = cx.get_index(arr, i)?;
    }
    Ok(make_limits_obj(cx, wk, &vals)?.into())
}

// ---- questions to the worker ------------------------------------------------------------------------------

/// The handle of a worker that runs.
fn running<'s>(cx: &mut Cx<'s>, wk: Data<'s>, this: Local<'s>) -> JsResult<Option<u32>> {
    let key = wk.key(cx, Wk::Handle)?;
    let handle = js::get_key(cx, this, key)?;
    match handle.is_undefined_or_null() {
        true => Ok(None),
        false => handle_id(cx, handle),
    }
}

/// A promise that is rejected with ERR_WORKER_NOT_RUNNING.
fn not_running<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
    let p = flow::promise_of(cx, |cx| {
        Err(errors::throw_with(cx, Code::WorkerNotRunning, &[]))
    })?;
    Ok(p.into())
}

/// Asks the worker; the promise gets what `read` makes of the answer and `extra`.
fn ask<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    question: Question,
    extra: Local<'s>,
) -> JsResult<Local<'s>> {
    let wk = Data::of(cx, args)?;
    let (Some(id), Some(ps)) = (running(cx, wk, this)?, streams_of(cx, wk, this)?) else {
        return not_running(cx);
    };
    let number = wk.item(cx, Wk::LastQuestion).as_int32().unwrap_or(0) + 1;
    wk.put(cx, Wk::LastQuestion, Local::int32(number))?;
    if !threads::ask(&*shared(cx)?, id, number as u32, question) {
        return not_running(cx);
    }
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let waits = match ps.item(cx, Ps::Questions).as_object() {
        Some(waits) => waits,
        None => {
            let waits = cx.new_collection(Local::null(), ObjectClass::Map);
            ps.put(cx, Ps::Questions, waits)?;
            waits
        }
    };
    let kind = Local::boolean(question == Question::Cpu);
    let parts = cx.new_record(&[promise.into(), kind, extra]);
    cx.collection_set(waits, ObjectClass::Map, Local::int32(number), parts)?;
    Ok(promise.into())
}

/// Rejects all pending `getHeapStatistics()` / `cpuUsage()` promises on worker exit/dispose.
fn reject_questions<'s>(cx: &mut Cx<'s>, ps: Data<'s>) -> JsResult<()> {
    let Some(waits) = ps.item(cx, Ps::Questions).as_object() else {
        return Ok(());
    };
    ps.put(cx, Ps::Questions, Local::undefined())?;
    let mut cursor = cx.collection_cursor(waits, ObjectClass::Map)?;
    while let Some((_, asked)) = cx.collection_next(&mut cursor) {
        if let Some(asked) = asked.as_array()
            && let Some(promise) = cx.dense_element(asked, 0).and_then(|v| v.as_object())
        {
            let t = errors::throw_with(cx, Code::WorkerNotRunning, &[]);
            let e = cx.catch_exception(t)?;
            cx.reject_promise(promise, e);
        }
    }
    cx.collection_clear(waits, ObjectClass::Map)?;
    Ok(())
}

/// `[number, numbers]`, the answer to a question.
fn answered<'s>(cx: &mut Cx<'s>, ps: Data<'s>, parts: Local<'s, JsArray>) -> JsResult<()> {
    let at = |cx: &Cx<'s>, of: Local<'s, JsArray>, i| {
        cx.dense_element(of, i).unwrap_or(Local::undefined())
    };
    let (number, list) = (at(cx, parts, 0), at(cx, parts, 1));
    let Some(waits) = ps.item(cx, Ps::Questions).as_object() else {
        return Ok(());
    };
    let Some(asked) = cx
        .collection_get(waits, ObjectClass::Map, number)?
        .and_then(|v| v.as_array())
    else {
        return Ok(());
    };
    cx.collection_delete(waits, ObjectClass::Map, number)?;
    let mut numbers: Vec<f64> = Vec::new();
    if let Some(list) = list.as_array() {
        while let Some(v) = cx.dense_element(list, numbers.len() as u64) {
            numbers.push(v.as_number().unwrap_or(0.0));
        }
    }
    let Some(promise) = at(cx, asked, 0).as_object() else {
        return Ok(());
    };
    let (is_cpu, extra) = (at(cx, asked, 1), at(cx, asked, 2));
    let value = match (js::truthy(cx, is_cpu), numbers.as_slice()) {
        (true, [user, system]) => cpu_times(cx, [*user, *system], extra),
        (true, [errno, ..]) => {
            let errno = *errno as i32;
            Err(errors::throw_uv_exception(
                cx,
                errno,
                "uv_getrusage_thread",
                None,
                None,
            ))
        }
        _ => v8::heap_object(cx, &numbers),
    };
    match value {
        Ok(v) => cx.resolve_pending(promise, v),
        Err(t) => {
            let e = cx.catch_exception(t)?;
            cx.reject_promise(promise, e);
            Ok(())
        }
    }
}

/// `{ user, system }`, less the numbers of `before`.
fn cpu_times<'s>(cx: &mut Cx<'s>, now: [f64; 2], before: Local<'s>) -> JsResult<Local<'s>> {
    let o = cx.new_object();
    for (name, n) in ["user", "system"].into_iter().zip(now) {
        let old = match js::truthy(cx, before) {
            true => {
                let v = js::get(cx, before, name)?;
                cx.to_number(v)?
            }
            false => 0.0,
        };
        cx.create_data_property_or_throw(o, name, Local::number(n - old))?;
    }
    Ok(o.into())
}

fn get_heap_statistics<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    ask(cx, this, &args, Question::Heap, Local::undefined())
}

/// `cpuUsage(prev)`.
fn cpu_usage<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let prev = args.get(0);
    if js::truthy(cx, prev) {
        validate::object(cx, prev, "prev".into(), 0)?;
        for (name, full) in [("user", "prev.user"), ("system", "prev.system")] {
            let v = js::get(cx, prev, name)?;
            validate::number(cx, v, full.into(), Some(0.0), Some(MAX_SAFE))?;
        }
    }
    ask(cx, this, &args, Question::Cpu, prev)
}

/// `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE: f64 = 9_007_199_254_740_991.0;

/// `getHeapSnapshot(options)`: a stream of the snapshot that `v8.getHeapSnapshot` gives.
fn get_heap_snapshot<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wk = Data::of(cx, &args)?;
    let k = wk.object(cx, Wk::K)?;
    v8::snapshot_options(cx, args.get(0))?;
    if running(cx, wk, this)?.is_none() {
        return not_running(cx);
    }
    Ok(flow::promise_of(cx, |cx| v8::snapshot_stream(cx, k))?.into())
}

/// `startCpuProfile()`: a handle with `stop()`.
fn start_cpu_profile<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wk = Data::of(cx, &args)?;
    if running(cx, wk, this)?.is_none() {
        return not_running(cx);
    }
    let k = wk.object(cx, Wk::K)?;
    Ok(flow::promise_of(cx, |cx| v8::worker_profile(cx, k, false))?.into())
}

/// `startHeapProfile()`: one at a time for a worker.
fn start_heap_profile<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let wk = Data::of(cx, &args)?;
    let Some(ps) = streams_of(cx, wk, this)? else {
        return not_running(cx);
    };
    if running(cx, wk, this)?.is_none() {
        return not_running(cx);
    }
    let k = wk.object(cx, Wk::K)?;
    let old = ps.item(cx, Ps::HeapProfile);
    let p = flow::promise_of(cx, |cx| {
        if v8::profile_runs(cx, k, old)? {
            return Err(errors::throw_with(cx, Code::HeapProfileStarted, &[]));
        }
        let handle = v8::worker_profile(cx, k, true)?;
        ps.put(cx, Ps::HeapProfile, handle)?;
        Ok(handle)
    })?;
    Ok(p.into())
}

/// Throws ERR_WORKER_INVALID_EXEC_ARGV for the options `bad`.
fn refuse(cx: &mut Cx<'_>, what: &str, bad: Vec<String>) -> JsResult<()> {
    match bad.is_empty() {
        true => Ok(()),
        false => {
            let bad = bad.join(", ");
            Err(errors::throw_with(
                cx,
                Code::WorkerInvalidExecArgv,
                &[what, &bad],
            ))
        }
    }
}

/// `worker.performance.eventLoopUtilization(util1, util2)` (worker.js:404-410).
fn event_loop_utilization<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, nt)?;
    let wk = Data::of(cx, &args)?;
    let online_key = wk.key(cx, Wk::IsOnline)?;
    let online_val = js::get_key(cx, this, online_key)?;
    let online = cx.to_boolean(online_val);
    let handle_key = wk.key(cx, Wk::Handle)?;
    let handle = if online {
        js::get_key(cx, this, handle_key)?
    } else {
        Local::null()
    };
    let values = if !online || !cx.to_boolean(handle) {
        [Local::int32(0); 3]
    } else {
        let id = handle_id(cx, handle)?;
        let (start, idle) = super::worker_idle(cx, id)?;
        perf_hooks::utilization(cx, start, idle, args.get(0), args.get(1))?
    };
    let r = wk.new_like(cx, Wk::LikeZeroElu, &perf_hooks::UTILIZATION, &values)?;
    Ok(js::made(this, nt, r.into()))
}
