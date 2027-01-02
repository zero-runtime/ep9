//! `node:test` and `node:test/reporters` (a port of Node.js v24.22.1 `lib/test.js`, `lib/test/reporters.js` and
//! `lib/internal/test_runner/`, MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  test(name, options, fn) ─► harness.rs  the test that runs now, or the root ─► tree.rs create ─► start
//!                                                                                                   │
//!  run.rs    flows (crate::flow): before hooks ─► fn ─► its subtests ─► its plan ─► after hooks ─► post_run
//!                                                                                                   │
//!  events.rs TestsStream: `test:start`, `test:pass`, .. ◄───────────────────────────── in the order of the tests
//!                │
//!                └─► report.rs (spec, tap, dot, junit, lcov; the 4 async generators are lib/test_reporters.ts)
//!
//!  run({ files }) / ep9 run --test ─► runner.rs: one child process for each file; its events come back as the
//!                                     bytes of the V8 format (wire.rs)
//! ```
//!
//! | What | Where it stands |
//! |---|---|
//! | the numbers, flags and lists of a test | Rust: [`tree::Node`] in [`State`], by the number of the test |
//! | its name, function, error, promises | one record for each test ([`tree::J`]) in a list that the collector sees |
//! | the test that runs now | a store of the async context ([`Item::Store`]): each callback that a test makes has it |
//! | `t.signal` | made at its first read: most tests never look at it |
//!
//! Not built: coverage (a run that asks for it gives node's warning), `--watch`.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod config;
mod context;
mod events;
mod glob;
mod harness;
mod mock;
mod mock_module;
mod mock_timers;
mod report;
mod run;
mod runner;
mod snapshot;
mod tree;
mod wire;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use ep9_vm::{
    Args, Cx, GlobalId, HostFn, HostTable, IntrinsicId, JsObject, JsResult, Local, PropAttrs,
    PropertyDescriptor, Throw,
};

pub(super) use super::crypto::calls;
pub(super) use super::crypto::data::Data;
use super::{event_target, get, run_lib_ts, shared};
use crate::state;
pub use config::TestOptions;
pub(crate) use runner::main;

/// The names of `import "node:test"`, in node's order.
pub(super) const NAMES: &[&str] = &[
    "expectFailure",
    "skip",
    "todo",
    "only",
    "after",
    "afterEach",
    "before",
    "beforeEach",
    "describe",
    "getTestContext",
    "it",
    "run",
    "suite",
    "test",
    "mock",
    "snapshot",
    "assert",
];

pub(super) const REPORTERS: &[&str] = &["dot", "junit", "spec", "tap", "lcov"];

const LIB_TS: &str = include_str!("../lib/test_reporters.ts");

/// What Rust knows of the tests of a runtime (`Shared::tests`).
#[derive(Default)]
pub(crate) struct State {
    /// The record of the module ([`Item`]).
    record: Cell<Option<GlobalId>>,
    nodes: RefCell<Vec<tree::Node>>,
    roots: RefCell<Vec<tree::Root>>,
    /// The root that a `test()` outside of each test belongs to.
    global_root: Cell<Option<tree::Test>>,
    /// The command line.
    pub(crate) options: TestOptions,
    /// A global setup ran (`--test-global-setup`).
    setup_ran: Cell<bool>,
    /// "Test tags" told that it is experimental; the same for the mocks of modules.
    tags_told: Cell<bool>,
    modules_told: Cell<bool>,
    mocks: RefCell<mock_module::Mocks>,
    /// The bytes of each child process that no message has yet, by the number of its test.
    inputs: RefCell<BTreeMap<u32, wire::Input>>,
    /// `t.assert` has its two functions for snapshots.
    asserts_done: Cell<bool>,
}

impl State {
    pub(crate) fn new(options: TestOptions) -> State {
        State {
            options,
            ..State::default()
        }
    }
}

/// The items of the record of the module.
#[derive(Clone, Copy)]
#[repr(u8)]
pub(super) enum Item {
    Keep,
    /// The list of the records of the tests ([`tree::J`]).
    Tests,
    /// The private name of the number of a test in its contexts and in its stream.
    Id,
    /// The `AsyncLocalStorage` whose value is the number of the test that runs.
    Store,
    SetTimeout,
    ClearTimeout,
    SetInterval,
    ClearInterval,
    SetImmediate,
    AbortController,
    AbortSignal,
    /// The symbol `kResistStopPropagation`.
    Resist,
    Process,
    TestContext,
    SuiteContext,
    Stream,
    /// `tracingChannel('node.test')`.
    Channel,
    Exec,
    /// The frozen list of a test with no tags.
    NoTags,
    /// The Map of the names of `t.assert`.
    Asserts,
    Assert,
    /// The functions of `lib/test_reporters.ts`.
    Lib,
    /// `{ reporter, destination }` of each reporter of this process.
    Reporters,
    SnapshotPath,
    Serializers,
    /// The Map of the files of snapshots.
    Snapshots,
    MockClass,
    MockFunction,
    MockProperty,
    MockModule,
    MockTimers,
    MockTimeout,
    /// The model of a mocked timer (`Cx::new_template`).
    LikeTimer,
    /// The `mock` of `node:test`.
    Mock,
    /// The Map of the mocks of modules that `require` looks into, by URL and path.
    MockConfigs,
    /// The private name of the record of an object of a class of the mocks.
    Ctx,
    Clock,
    /// The symbol that a mocked `Date` keeps its clock under.
    DateMock,
    MockExports,
    Spec,
    Lcov,
    Count,
}

impl From<Item> for u64 {
    fn from(item: Item) -> u64 {
        item as u64
    }
}

// ---- small steps -----------------------------------------------------------------------------------

pub(super) type V<'s> = Local<'s>;

pub(super) fn none<'s>() -> V<'s> {
    Local::undefined()
}

/// The record of the module. It is there before each function of this folder runs.
pub(super) fn data<'s>(cx: &mut Cx<'s>) -> JsResult<Data<'s>> {
    let record = state::with_current(|s| s.tests.record.get()).flatten();
    match record.and_then(|g| cx.global_value(g)).and_then(Data::from) {
        Some(d) => Ok(d),
        None => Err(calls::type_error(cx, "ep9_rt: node:test has no record")),
    }
}

pub(super) fn item<'s>(cx: &mut Cx<'s>, item: Item) -> JsResult<V<'s>> {
    Ok(data(cx)?.item(cx, item))
}

/// `f` with the state of the tests. It calls no JS.
pub(super) fn with<R: Default>(f: impl FnOnce(&State) -> R) -> R {
    state::with_current(|s| f(&s.tests)).unwrap_or_default()
}

/// `{ __proto__: null, ...fields }`.
pub(super) fn object<'s>(
    cx: &mut Cx<'s>,
    fields: &[(&str, V<'s>)],
) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object_with_proto(Local::null());
    for (name, v) in fields {
        calls::add(cx, o, name, *v)?;
    }
    Ok(o)
}

/// `o.name(...args)`.
pub(super) fn invoke<'s>(cx: &mut Cx<'s>, o: V<'s>, name: &str, args: &[V<'s>]) -> JsResult<V<'s>> {
    let f = calls::read(cx, o, name)?;
    calls::call_as(cx, f, o, name, args)
}

/// A function of this folder, whose closure data is `data`.
pub(super) fn func<'s>(cx: &mut Cx<'s>, f: HostFn, data: V<'s>) -> V<'s> {
    calls::closure(cx, f, "", 0, data)
}

/// A value for a template text: `${v}`.
pub(super) fn show<'s>(cx: &mut Cx<'s>, v: V<'s>) -> JsResult<String> {
    cx.to_rust_string(v)
}

/// A string, or `None`.
pub(super) fn text_of<'s>(cx: &mut Cx<'s>, v: V<'s>) -> JsResult<Option<String>> {
    match v.as_string() {
        Some(s) => cx.to_rust_string(s).map(Some),
        None => Ok(None),
    }
}

/// `list.push(v)` on a list that no program has.
pub(super) fn push<'s>(cx: &mut Cx<'s>, list: V<'s>, v: V<'s>) -> JsResult<()> {
    let Some(list) = list.as_array() else {
        return Err(calls::type_error(cx, "ep9_rt: node:test has no list"));
    };
    let n = cx.array_length(list).unwrap_or(0);
    cx.create_data_property_index_or_throw(list, n, v)
}

pub(super) fn length(cx: &Cx<'_>, list: V<'_>) -> u64 {
    cx.array_length(list).unwrap_or(0)
}

pub(super) fn at<'s>(cx: &mut Cx<'s>, list: V<'s>, i: u64) -> JsResult<V<'s>> {
    match list.as_object() {
        Some(o) => match cx.dense_element(o, i) {
            Some(v) => Ok(v),
            None => cx.get_index(o, i),
        },
        None => Ok(none()),
    }
}

/// What `f` throws, caught. A termination goes on.
pub(super) fn caught<'s, T>(cx: &mut Cx<'s>, r: JsResult<T>) -> JsResult<Result<T, V<'s>>> {
    match r {
        Ok(v) => Ok(Ok(v)),
        Err(t) => Ok(Err(cx.catch_exception(t)?)),
    }
}

pub(super) fn is_text<'s>(cx: &mut Cx<'s>, v: V<'s>, text: &str) -> JsResult<bool> {
    Ok(text_of(cx, v)?.is_some_and(|t| t == text))
}

pub(super) fn promise<'s>(cx: &mut Cx<'s>) -> Local<'s, JsObject> {
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    cx.new_promise(proto)
}

/// Settles a promise of this folder once. undefined: there is none.
pub(super) fn resolve<'s>(cx: &mut Cx<'s>, p: V<'s>, v: V<'s>) -> JsResult<()> {
    match p.as_object().filter(|_| cx.is_promise(p)) {
        Some(p) => cx.resolve_pending(p, v),
        None => Ok(()),
    }
}

pub(super) fn reject<'s>(cx: &mut Cx<'s>, p: V<'s>, e: V<'s>) -> JsResult<()> {
    if let Some(o) = p.as_object().filter(|_| cx.is_promise(p))
        && cx.promise_state(o)? == ep9_vm::PromiseState::Pending
    {
        cx.reject_promise(o, e);
    }
    Ok(())
}

/// `Promise.resolve(v).then(done, failed)`, and nobody waits for that.
pub(super) fn when<'s>(cx: &mut Cx<'s>, v: V<'s>, done: V<'s>, failed: V<'s>) -> JsResult<()> {
    let class = cx.intrinsic(IntrinsicId::Promise);
    if let Some(p) = cx.promise_resolve(class, v)?.as_object() {
        cx.perform_promise_then(p, done, failed, None);
    }
    Ok(())
}

/// The new object of a class of this folder that extends nothing.
pub(super) fn new_base<'s>(cx: &mut Cx<'s>, new_target: V<'s>) -> JsResult<Local<'s, JsObject>> {
    match new_target.as_object() {
        Some(class) => cx.ordinary_create_from_constructor(class, IntrinsicId::ObjectPrototype),
        None => Err(broken(cx)),
    }
}

/// `{ ...to, ...from }` into `to`.
pub(super) fn spread<'s>(cx: &mut Cx<'s>, to: Local<'s, JsObject>, from: V<'s>) -> JsResult<()> {
    match from.as_object() {
        Some(from) => super::inspect::copy_data_properties(cx, to, from),
        None => Ok(()),
    }
}

/// `new AbortError(undefined, { cause })`, and so on: a class of `ep9:errors`.
pub(super) fn abort_error<'s>(
    cx: &mut Cx<'s>,
    message: V<'s>,
    cause: Option<V<'s>>,
) -> JsResult<V<'s>> {
    let k = keep(cx)?;
    let errors = get(cx, k, event_target::ERRORS)?;
    let class = calls::read(cx, errors, "AbortError")?;
    match cause {
        Some(cause) => {
            let options = object(cx, &[("cause", cause)])?;
            calls::construct(cx, class, &[message, options.into()])
        }
        None => calls::construct(cx, class, &[message]),
    }
}

pub(super) fn keep<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    data(cx)?.object(cx, Item::Keep)
}

/// A built-in module of node, as `require` gives it.
pub(super) fn module<'s>(cx: &mut Cx<'s>, name: &str) -> JsResult<V<'s>> {
    let k = keep(cx)?;
    get(cx, k, name)
}

/// `require(module).name(...args)`.
pub(super) fn call_of<'s>(
    cx: &mut Cx<'s>,
    of: &str,
    name: &str,
    args: &[V<'s>],
) -> JsResult<V<'s>> {
    let m = module(cx, of)?;
    invoke(cx, m, name, args)
}

pub(super) fn experimental_warning(cx: &mut Cx<'_>, what: &str) -> JsResult<()> {
    let text = format!("{what} is an experimental feature and might change at any time");
    emit_warning(cx, &text, "ExperimentalWarning")
}

pub(super) fn warning(cx: &mut Cx<'_>, text: &str) -> JsResult<()> {
    emit_warning(cx, text, "Warning")
}

/// `process.emitWarning(text, kind)`.
fn emit_warning(cx: &mut Cx<'_>, text: &str, kind: &str) -> JsResult<()> {
    let process = item(cx, Item::Process)?;
    let (text, kind) = (calls::text(cx, text)?, calls::text(cx, kind)?);
    invoke(cx, process, "emitWarning", &[text, kind])?;
    Ok(())
}

/// `process.exitCode = 1`.
pub(super) fn fail_process(cx: &mut Cx<'_>) -> JsResult<()> {
    let process = item(cx, Item::Process)?;
    if let Some(process) = process.as_object() {
        cx.set(process, "exitCode", Local::int32(1), true)?;
    }
    Ok(())
}

pub(super) fn cwd(cx: &mut Cx<'_>) -> JsResult<String> {
    Ok(shared(cx)?.proc.cwd.now().display().to_string())
}

/// A line of `NODE_DEBUG=test_runner`: ep9 has none.
pub(super) fn broken(cx: &mut Cx<'_>) -> Throw {
    calls::type_error(cx, "ep9_rt: node:test has a broken record")
}

// ---- the modules -----------------------------------------------------------------------------------

/// Makes the record at the first use of `node:test`, `node:test/reporters` or of a part of them.
fn set_up<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Data<'s>> {
    if let Some(g) = state::with_current(|s| s.tests.record.get()).flatten()
        && let Some(d) = cx.global_value(g).and_then(Data::from)
    {
        return Ok(d);
    }
    let hooks = get(cx, k, "node:async_hooks")?;
    let timers = get(cx, k, "node:timers")?;
    let process = get(cx, k, "node:process")?;
    let channels = get(cx, k, "node:diagnostics_channel")?;
    let abort = get(cx, k, super::abort::RECORD)?;
    let target = get(cx, k, event_target::EVENT_TARGET)?;
    let d = Data::new::<{ Item::Count as usize }>(cx);
    d.put(cx, Item::Keep, k)?;
    let list = cx.new_record(&[]);
    d.put(cx, Item::Tests, list)?;
    let id = cx.new_private_name("#test");
    d.put(cx, Item::Id, id.value())?;
    let id = cx.new_private_name("#ctx");
    d.put(cx, Item::Ctx, id.value())?;
    let id = cx.new_private_name("#clock");
    d.put(cx, Item::Clock, id.value())?;
    let storage = calls::read(cx, hooks, "AsyncLocalStorage")?;
    let store = calls::construct(cx, storage, &[])?;
    d.put(cx, Item::Store, store)?;
    for (item, name) in [
        (Item::SetTimeout, "setTimeout"),
        (Item::ClearTimeout, "clearTimeout"),
        (Item::SetInterval, "setInterval"),
        (Item::ClearInterval, "clearInterval"),
        (Item::SetImmediate, "setImmediate"),
    ] {
        let f = calls::read(cx, timers, name)?;
        d.put(cx, item, f)?;
    }
    for (item, name) in [
        (Item::AbortController, "AbortController"),
        (Item::AbortSignal, "AbortSignal"),
    ] {
        let class = calls::read(cx, abort, name)?;
        d.put(cx, item, class)?;
    }
    let resist = calls::read(cx, target, "kResistStopPropagation")?;
    d.put(cx, Item::Resist, resist)?;
    d.put(cx, Item::Process, process)?;
    let name = calls::text(cx, "node.test")?;
    let channel = invoke(cx, channels, "tracingChannel", &[name])?;
    d.put(cx, Item::Channel, channel)?;
    let proto = cx.intrinsic(IntrinsicId::RegExpPrototype);
    let exec = cx.get(proto, "exec")?;
    d.put(cx, Item::Exec, exec)?;
    let no_tags = cx.new_array();
    super::process::freeze_one(cx, no_tags.into())?;
    d.put(cx, Item::NoTags, no_tags)?;
    let root = cx.new_global(d.value());
    state::with_current(|s| s.tests.record.set(Some(root)));
    context::make(cx, d)?;
    events::make(cx, d)?;
    Ok(d)
}

/// `node:test`.
pub(super) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let d = set_up(cx, k)?;
    harness::exports(cx, d)
}

/// The getters `mock`, `snapshot` and `assert` of `node:test`.
pub(super) fn lazy_members<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<()> {
    let getters: [(&str, HostFn); 3] = [
        ("mock", mock::module_mock),
        ("snapshot", snapshot::module_snapshot),
        ("assert", context::module_assert),
    ];
    for (name, f) in getters {
        getter(cx, o, name, f, none())?;
    }
    Ok(())
}

fn getter<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    name: &str,
    f: HostFn,
    data: V<'s>,
) -> JsResult<()> {
    let get = calls::closure(cx, f, "get", 0, data);
    calls::define(
        cx,
        o,
        name,
        PropertyDescriptor {
            value: None,
            get: Some(get),
            set: None,
            writable: None,
            enumerable: Some(true),
            configurable: Some(true),
        },
    )
}

/// `node:test/reporters`.
pub(super) fn make_reporters<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    set_up(cx, k)?;
    let o = cx.new_object();
    getter(cx, o, "dot", reporter_dot, none())?;
    getter(cx, o, "junit", reporter_junit, none())?;
    cx.define_host_members(o, spec_table, none())?;
    getter(cx, o, "tap", reporter_tap, none())?;
    cx.define_host_members(o, lcov_table, none())?;
    Ok(o.into())
}

/// The two that node makes as functions which a program can call with or without `new`.
const FIXED: PropAttrs = PropAttrs {
    writable: false,
    enumerable: true,
    configurable: true,
};

fn spec_table(t: &mut HostTable) {
    t.file("node:test/reporters");
    t.method("spec", 0, reporter_spec).attrs(FIXED).constructs();
}

fn lcov_table(t: &mut HostTable) {
    t.file("node:test/reporters");
    t.method("lcov", 0, reporter_lcov).attrs(FIXED).constructs();
}

/// A function of `lib/test_reporters.ts`, by its name.
pub(super) fn lib<'s>(cx: &mut Cx<'s>, name: &str) -> JsResult<V<'s>> {
    let d = data(cx)?;
    let mut lib = d.item(cx, Item::Lib);
    if lib.is_undefined() {
        let make = run_lib_ts(cx, "node:internal/test_runner/reporters", LIB_TS)?;
        let host = report::host(cx)?;
        lib = calls::call(cx, make, none(), &[host])?;
        d.put(cx, Item::Lib, lib)?;
    }
    calls::read(cx, lib, name)
}

macro_rules! reporters {
    ($($name:ident => $make:expr;)*) => {$(
        fn $name<'s>(
            cx: &mut Cx<'s>,
            _this: Local<'s>,
            args: Args<'s>,
            _nt: Local<'s>,
        ) -> JsResult<Local<'s>> {
            let make: fn(&mut Cx<'s>, V<'s>) -> JsResult<V<'s>> = $make;
            make(cx, args.get(0))
        }
    )*};
}

reporters! {
    reporter_dot => |cx, _| lib(cx, "dot");
    reporter_junit => |cx, _| lib(cx, "junit");
    reporter_tap => |cx, _| lib(cx, "tap");
    reporter_spec => |cx, _| report::new_spec(cx);
    reporter_lcov => |cx, options| report::new_lcov(cx, options);
}
