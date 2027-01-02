//! `TestContext` and `SuiteContext`: what a test function gets as its argument, the plan of a test, `t.assert` and
//! `t.waitFor` (node's `lib/internal/test_runner/test.js` and `assert.js`).

use std::rc::Rc;

use ep9_vm::{Args, Cx, HostFn, HostTable, JsResult, Local, ObjectClass};

use super::tree::{self, HookKind, J, Kind, Loc, Plan, TIMEOUT_MAX, Test, failure_text, why};
use super::{Data, Item, V, at, calls, data, func, item, none, object, promise, resolve, show};
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::node::errors::validate;

// ---- where a test stands ----------------------------------------------------------------------------------

/// `getCallerLocation()`: the place of the call of the host function that runs.
pub(super) fn caller<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> Option<Rc<Loc>> {
    let (frames, n) = cx.running_frames(args.callee().into(), 1);
    let frame = (n > 0).then(|| cx.stack_frame(frames, 0)).flatten()?;
    let (line, column) = frame.line_column(cx)?;
    let file = frame.script_name_or_url(cx)?;
    Some(Rc::new(Loc {
        line,
        column,
        file: path_of(file),
    }))
}

/// A `file:` URL as a path; any other text as it is.
pub(super) fn path_of(file: String) -> String {
    match file.starts_with("file://") {
        true => match file.get("file:".len()..).map(crate::module::file_url_path) {
            Some(Ok(path)) => path.display().to_string(),
            _ => file,
        },
        false => file,
    }
}

// ---- the classes --------------------------------------------------------------------------------------------

fn test_table(t: &mut HostTable) {
    t.file("node:internal/test_runner/test");
    t.class("TestContext", 1, new_context);
    t.getter("signal", signal);
    t.getter("name", name);
    t.getter("filePath", file_path);
    t.getter("fullName", full_name);
    t.getter("error", error);
    t.getter("passed", passed);
    t.getter("attempt", attempt);
    t.getter("tags", tags);
    t.getter("workerId", worker_id);
    t.method("diagnostic", 1, diagnostic);
    t.method("log", 2, log);
    t.method("plan", 1, plan);
    t.getter("assert", assert);
    t.getter("mock", mock);
    t.method("runOnly", 1, run_only);
    t.method("skip", 1, skip);
    t.method("todo", 1, todo);
    t.method("test", 3, test);
    t.method("before", 2, hook::<0>);
    t.method("after", 2, hook::<1>);
    t.method("beforeEach", 2, hook::<2>);
    t.method("afterEach", 2, hook::<3>);
    t.method("waitFor", 1, wait_for);
}

fn suite_table(t: &mut HostTable) {
    t.file("node:internal/test_runner/test");
    t.class("SuiteContext", 1, new_context);
    t.getter("signal", signal);
    t.getter("name", name);
    t.getter("filePath", file_path);
    t.getter("fullName", full_name);
    t.getter("passed", passed);
    t.getter("attempt", attempt);
    t.method("diagnostic", 1, diagnostic);
    t.method("log", 2, log);
}

pub(super) fn make<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<()> {
    let class = cx.new_host_class(test_table, d.value(), None)?;
    d.put(cx, Item::TestContext, class)?;
    let class = cx.new_host_class(suite_table, d.value(), None)?;
    d.put(cx, Item::SuiteContext, class)
}

/// `new TestContext(test)`: a program gets the class as `t.constructor`, and what it makes has no test.
fn new_context<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let o = super::new_base(cx, new_target)?;
    let id = d.key(cx, Item::Id)?;
    cx.private_define(o, id, args.get(0));
    Ok(o.into())
}

fn context_of<'s>(cx: &mut Cx<'s>, class: Item, test: Test) -> JsResult<V<'s>> {
    let class = item(cx, class)?;
    calls::construct(cx, class, &[test.value()])
}

/// `test.getCtx()`: one for each test. That of a hook is the one of the test above.
pub(super) fn of_test<'s>(cx: &mut Cx<'s>, test: Test) -> JsResult<V<'s>> {
    let test = test.get(|n| n.above).unwrap_or(test);
    let made = test.js(cx, J::Ctx)?;
    if !made.is_undefined() {
        return Ok(made);
    }
    let made = context_of(cx, Item::TestContext, test)?;
    test.set(cx, J::Ctx, made)?;
    Ok(made)
}

/// `new SuiteContext(suite)`.
pub(super) fn new_suite<'s>(cx: &mut Cx<'s>, test: Test) -> JsResult<V<'s>> {
    context_of(cx, Item::SuiteContext, test)
}

/// `this.#test`.
fn test_of<'s>(cx: &mut Cx<'s>, this: V<'s>, args: &Args<'s>) -> JsResult<Test> {
    let d = Data::of(cx, args)?;
    let id = d.key(cx, Item::Id)?;
    let test = Test::of(cx.private_get(this, id).unwrap_or(none()));
    match test.exists() {
        true => Ok(test),
        false => Err(calls::type_error(
            cx,
            "Cannot read private member #test from an object whose class did not declare it",
        )),
    }
}

// ---- the getters --------------------------------------------------------------------------------------------

macro_rules! members {
    ($($name:ident($cx:ident, $test:ident, $args:ident) $body:block)*) => {$(
        fn $name<'s>(
            $cx: &mut Cx<'s>,
            this: Local<'s>,
            $args: Args<'s>,
            _nt: Local<'s>,
        ) -> JsResult<Local<'s>> {
            let $test = test_of($cx, this, &$args)?;
            $body
        }
    )*};
}

members! {
    signal(cx, test, _args) { super::run::signal(cx, test) }
    name(cx, test, _args) { test.name(cx) }
    file_path(cx, test, _args) {
        match test.get(|n| n.entry_file.clone()) {
            Some(file) => calls::text(cx, &file),
            None => Ok(none()),
        }
    }
    full_name(cx, test, _args) {
        let text = full_name_of(cx, test)?;
        calls::text(cx, &text)
    }
    error(cx, test, _args) {
        let e = test.js(cx, J::Error)?;
        Ok(if e.is_undefined() && !test.get(|n| n.failed) { Local::null() } else { e })
    }
    passed(_cx, test, _args) { Ok(Local::boolean(test.get(|n| n.passed))) }
    attempt(_cx, test, _args) {
        Ok(Local::number(f64::from(test.get(|n| n.attempt).unwrap_or(0))))
    }
    tags(cx, test, _args) { tree::tags_list(cx, test) }
    worker_id(cx, _test, _args) {
        let Some(id) = super::config::env_text(cx, "NODE_TEST_WORKER_ID")? else {
            return Ok(none());
        };
        let id = calls::text(cx, &id)?;
        let n = cx.to_number(id)?;
        Ok(if n == 0.0 || n.is_nan() { none() } else { Local::number(n) })
    }
    diagnostic(cx, test, args) {
        tree::diagnostic(cx, test, args.get(0))?;
        Ok(none())
    }
    log(cx, test, args) {
        validate::string(cx, args.get(0), "message".into())?;
        super::events::log(cx, test, args.get(0), args.get(1))?;
        Ok(none())
    }
    plan(cx, test, args) {
        set_plan(cx, test, args.get(0), args.get(1))?;
        Ok(none())
    }
    mock(cx, test, _args) {
        let mut mock = test.js(cx, J::Mock)?;
        if mock.is_undefined() {
            mock = super::mock::new_tracker(cx)?;
            test.set(cx, J::Mock, mock)?;
        }
        Ok(mock)
    }
    run_only(cx, test, args) {
        let on = cx.to_boolean(args.get(0));
        test.edit(|n| n.run_only = on);
        Ok(none())
    }
    skip(cx, test, args) {
        test.edit(|n| n.skipped = true);
        test.set(cx, J::Message, args.get(0))?;
        Ok(none())
    }
    todo(cx, test, args) {
        test.edit(|n| n.todo = true);
        test.set(cx, J::Message, args.get(0))?;
        Ok(none())
    }
    test(cx, test, args) {
        let loc = caller(cx, &args);
        count(cx, test)?;
        let given = [args.get(0), args.get(1), args.get(2)];
        let sub = tree::create_subtest(cx, test, Kind::Test, given, None, loc)?;
        tree::start(cx, sub)
    }
}

/// `getFullName(test)`: `suite > suite > test`.
fn full_name_of(cx: &mut Cx<'_>, test: Test) -> JsResult<String> {
    let name = test.name(cx)?;
    let mut text = show(cx, name)?;
    let mut above = test.parent();
    while let Some(t) = above.filter(|t| t.parent().is_some()) {
        let name = t.name(cx)?;
        text = format!("{} > {text}", show(cx, name)?);
        above = t.parent();
    }
    Ok(text)
}

fn hook<'s, const KIND: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let test = test_of(cx, this, &args)?;
    let loc = caller(cx, &args);
    let kind = HookKind::ALL.get(KIND).copied().unwrap_or(HookKind::Before);
    tree::create_hook(cx, test, kind, args.get(0), args.get(1), loc)?;
    Ok(none())
}

// ---- the plan -----------------------------------------------------------------------------------------------

/// `ctx.plan(count, options)`.
pub(super) fn set_plan<'s>(cx: &mut Cx<'s>, test: Test, n: V<'s>, options: V<'s>) -> JsResult<()> {
    if test.get(|n| n.plan.is_some()) {
        let e = failure_text(cx, "cannot set plan more than once", why::CODE)?;
        return Err(cx.throw(e));
    }
    let expected = validate::integer(cx, n, "count".into(), validate::UINT32)?;
    let mut wait = None;
    if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
        let v = calls::read(cx, options, "wait")?;
        if let Some(on) = v.as_bool() {
            wait = on.then_some(None);
        } else if v.is_number() {
            let (min, max) = (Some(0.0), Some(TIMEOUT_MAX));
            let ms = validate::number(cx, v, "options.wait".into(), min, max)?;
            wait = Some(Some(ms));
        } else if !v.is_undefined() {
            return Err(tree::arg_type(
                cx,
                "options.wait",
                &["boolean", "number"],
                v,
            ));
        }
    }
    test.edit(|n| {
        n.plan = Some(Plan {
            expected,
            actual: 0.0,
            wait,
        });
    });
    Ok(())
}

/// `plan.count()`.
fn count(cx: &mut Cx<'_>, test: Test) -> JsResult<()> {
    let has = test.edit(|n| n.plan.as_mut().map(|p| p.actual += 1.0).is_some());
    if has && !test.js(cx, J::PlanPromise)?.is_undefined() {
        check_plan(cx, test)?;
    }
    Ok(())
}

/// `plan.check()`: undefined, or a promise for the assertions that are still to come.
pub(super) fn check_plan<'s>(cx: &mut Cx<'s>, test: Test) -> JsResult<V<'s>> {
    let Some(plan) = test.get(|n| n.plan) else {
        return Ok(none());
    };
    let waits = test.js(cx, J::PlanPromise)?;
    if plan.actual == plan.expected {
        let timer = test.js(cx, J::PlanTimer)?;
        if !timer.is_undefined() {
            let clear = item(cx, Item::ClearTimeout)?;
            calls::call(cx, clear, none(), &[timer])?;
            test.set(cx, J::PlanTimer, none())?;
        }
        test.set(cx, J::PlanPromise, none())?;
        resolve(cx, waits, none())?;
        return Ok(none());
    }
    let Some(wait) = plan.wait else {
        let (expected, actual) = (plan.expected, plan.actual);
        let text = format!("plan expected {expected} assertions but received {actual}");
        let e = failure_text(cx, &text, why::CODE)?;
        return Err(cx.throw(e));
    };
    if !waits.is_undefined() {
        return Ok(waits);
    }
    let waits = promise(cx).into();
    test.set(cx, J::PlanPromise, waits)?;
    if let Some(ms) = wait {
        let f = func(cx, plan_over, test.value());
        let set = item(cx, Item::SetTimeout)?;
        let timer = calls::call(cx, set, none(), &[f, Local::number(ms)])?;
        test.set(cx, J::PlanTimer, timer)?;
    }
    Ok(waits)
}

fn plan_over<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let test = Test::of(cx.closure_data(args.callee()));
    let Some(plan) = test.get(|n| n.plan) else {
        return Ok(none());
    };
    let ms = super::config::number_text(cx, plan.wait.flatten().unwrap_or(0.0))?;
    let (expected, actual) = (plan.expected, plan.actual);
    let text =
        format!("plan timed out after {ms}ms with {actual} assertions when expecting {expected}");
    let e = failure_text(cx, &text, why::TIMEOUT)?;
    let p = test.js(cx, J::PlanPromise)?;
    super::reject(cx, p, e)?;
    Ok(none())
}

// ---- t.assert -----------------------------------------------------------------------------------------------

/// node's `methodsToCopy`.
const ASSERTS: [&str; 17] = [
    "deepEqual",
    "deepStrictEqual",
    "doesNotMatch",
    "doesNotReject",
    "doesNotThrow",
    "equal",
    "fail",
    "ifError",
    "match",
    "notDeepEqual",
    "notDeepStrictEqual",
    "notEqual",
    "notStrictEqual",
    "partialDeepStrictEqual",
    "rejects",
    "strictEqual",
    "throws",
];

/// `getAssertionMap()`.
fn asserts<'s>(cx: &mut Cx<'s>) -> JsResult<V<'s>> {
    let d = data(cx)?;
    let made = d.item(cx, Item::Asserts);
    if !made.is_undefined() {
        return Ok(made);
    }
    let map = cx.new_collection(Local::null(), ObjectClass::Map);
    let assert = super::module(cx, "node:assert")?;
    for name in ASSERTS {
        let f = calls::read(cx, assert, name)?;
        let key = cx.key(name).value();
        cx.collection_set(map, ObjectClass::Map, key, f)?;
    }
    d.put(cx, Item::Asserts, map)?;
    Ok(map.into())
}

/// `lazyAssertObject(harness)`: the map with the two of the snapshots, which belong to the first root that asks.
fn asserts_with_snapshots<'s>(cx: &mut Cx<'s>, root: Test) -> JsResult<V<'s>> {
    let map = asserts(cx)?;
    if super::with(|s| s.asserts_done.replace(true)) {
        return Ok(map);
    }
    root.harness(|h| h.snapshots = true);
    for (name, f) in [
        ("snapshot", super::snapshot::assert_snapshot as HostFn),
        ("fileSnapshot", super::snapshot::assert_file_snapshot),
    ] {
        let key = cx.key(name).value();
        if !cx.collection_has(map, ObjectClass::Map, key)? {
            let length = if name == "snapshot" { 1 } else { 2 };
            let f = calls::closure(cx, f, name, length, root.value());
            cx.collection_set(map, ObjectClass::Map, key, f)?;
        }
    }
    Ok(map)
}

fn assert<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let test = test_of(cx, this, &args)?;
    let made = test.js(cx, J::Asserts)?;
    if !made.is_undefined() {
        return Ok(made);
    }
    // (a plan that comes later does not count what this object does)
    let counts = Local::boolean(test.get(|n| n.plan.is_some()));
    let map = asserts_with_snapshots(cx, test.root())?;
    let o = object(cx, &[])?;
    test.set(cx, J::Asserts, o)?;
    let all = entries(cx, map)?;
    for i in 0..super::length(cx, all) {
        let pair = at(cx, all, i)?;
        let (key, f) = (at(cx, pair, 0)?, at(cx, pair, 1)?);
        let parts = cx.new_record(&[test.value(), counts, f, this]);
        let wrapped = func(cx, run_assert, parts.into());
        let key = cx.to_property_key(key)?;
        cx.create_data_property_or_throw(o, key, wrapped)?;
    }
    let key = cx.key("ok").value();
    if !cx.collection_has(map, ObjectClass::Map, key)? {
        let parts = cx.new_record(&[test.value(), counts]);
        let ok = calls::closure(cx, assert_ok, "ok", 0, parts.into());
        calls::add(cx, o, "ok", ok)?;
    }
    Ok(o.into())
}

/// The entries of a Map, as a list of pairs.
pub(super) fn entries<'s>(cx: &mut Cx<'s>, map: V<'s>) -> JsResult<V<'s>> {
    let list = cx.new_record(&[]);
    let mut cursor = cx.collection_cursor(map, ObjectClass::Map)?;
    while let Some((key, v)) = cx.collection_next(&mut cursor) {
        let pair = cx.new_record(&[key, v]);
        super::push(cx, list.into(), pair.into())?;
    }
    Ok(list.into())
}

/// Counts an assertion of the record `[test, counts, ..]`.
fn count_assert<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Data<'s>> {
    let parts = Data::of(cx, args)?;
    if parts.item(cx, 1_u64).as_bool() == Some(true) {
        let test = Test::of(parts.item(cx, 0_u64));
        count(cx, test)?;
    }
    Ok(parts)
}

fn run_assert<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = count_assert(cx, &args)?;
    let (f, ctx) = (parts.item(cx, 2_u64), parts.item(cx, 3_u64));
    cx.call_args(f, ctx, args.rest(0))
}

fn assert_ok<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    count_assert(cx, &args)?;
    let assert = super::module(cx, "node:assert")?;
    crate::node::assert::ok_for(cx, assert, args.callee().into(), &args)
}

/// The getter `assert` of `node:test`: `{ register }`.
pub(super) fn module_assert<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = data(cx)?;
    let mut made = d.item(cx, Item::Assert);
    if made.is_undefined() {
        let f = calls::closure(cx, register, "register", 2, none());
        made = object(cx, &[("register", f)])?.into();
        d.put(cx, Item::Assert, made)?;
    }
    Ok(made)
}

fn register<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (name, f) = (args.get(0), args.get(1));
    validate::string(cx, name, "name".into())?;
    validate::function(cx, f, "fn".into())?;
    let map = asserts(cx)?;
    cx.collection_set(map, ObjectClass::Map, name, f)?;
    Ok(none())
}

// ---- t.waitFor ----------------------------------------------------------------------------------------------

/// The items of the record of one `waitFor`.
#[derive(Clone, Copy)]
#[repr(u8)]
enum W {
    Promise,
    Condition,
    Interval,
    /// The last error, in a list of its own: undefined can be an error too.
    Cause,
    Poller,
    Timeout,
    Done,
    Count,
}

fn wait_for<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (condition, options) = (args.get(0), args.get(1));
    validate::function(cx, condition, "condition".into())?;
    let (mut interval, mut timeout) = (none(), none());
    if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
        interval = calls::read(cx, options, "interval")?;
        timeout = calls::read(cx, options, "timeout")?;
    }
    let number = |cx: &mut Cx<'s>, v: V<'s>, name: &str, otherwise: f64| match v.is_undefined() {
        true => Ok(otherwise),
        false => validate::number(cx, v, name.into(), Some(0.0), Some(TIMEOUT_MAX)),
    };
    let interval = number(cx, interval, "options.interval", 50.0)?;
    let timeout = number(cx, timeout, "options.timeout", 1000.0)?;
    let w = Data::new::<{ W::Count as usize }>(cx);
    let p = promise(cx);
    w.put(cx, W::Promise as u64, p)?;
    w.put(cx, W::Condition as u64, condition)?;
    w.put(cx, W::Interval as u64, Local::number(interval))?;
    let f = func(cx, wait_over, w.value());
    let set = item(cx, Item::SetTimeout)?;
    let timer = calls::call(cx, set, none(), &[f, Local::number(timeout)])?;
    w.put(cx, W::Timeout as u64, timer)?;
    poll(cx, w)?;
    Ok(p.into())
}

fn poll<'s>(cx: &mut Cx<'s>, w: Data<'s>) -> JsResult<()> {
    flow::start::<Poll>(cx, (none(), none()), &[w.value()]).map(drop)
}

/// Ends the wait: true if it was not over before.
fn wait_done<'s>(cx: &mut Cx<'s>, w: Data<'s>) -> JsResult<bool> {
    if w.item(cx, W::Done as u64).as_bool() == Some(true) {
        return Ok(false);
    }
    w.put(cx, W::Done as u64, Local::boolean(true))?;
    let clear = item(cx, Item::ClearTimeout)?;
    for timer in [W::Poller, W::Timeout] {
        let timer = w.item(cx, timer as u64);
        calls::call(cx, clear, none(), &[timer])?;
    }
    Ok(true)
}

fn wait_over<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let w = Data::of(cx, &args)?;
    if !wait_done(cx, w)? {
        return Ok(none());
    }
    let t = calls::error(cx, "waitFor() timed out");
    let e = cx.catch_exception(t)?;
    let cause = w.item(cx, W::Cause as u64);
    if let (true, Some(o)) = (cause.is_object(), e.as_object()) {
        let cause = at(cx, cause, 0)?;
        calls::add(cx, o, "cause", cause)?;
    }
    let p = w.item(cx, W::Promise as u64);
    super::reject(cx, p, e)?;
    Ok(none())
}

/// `async poller()`.
struct Poll;

impl Flow for Poll {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        let Some(w) = Data::from(s.get(cx, 0)) else {
            return Err(super::broken(cx));
        };
        let e = if at == 0 {
            let f = w.item(cx, W::Condition as u64);
            let r = calls::call(cx, f, none(), &[]);
            match super::caught(cx, r)? {
                Ok(v) => return Ok(flow::wait(v, 1)),
                Err(e) => e,
            }
        } else {
            match got {
                Got::Fulfilled(v) => {
                    if wait_done(cx, w)? {
                        let p = w.item(cx, W::Promise as u64);
                        resolve(cx, p, v)?;
                    }
                    return Ok(flow::done(none()));
                }
                Got::Rejected(e) => e,
            }
        };
        if w.item(cx, W::Done as u64).as_bool() == Some(true) {
            return Ok(flow::done(none()));
        }
        let cause = cx.new_record(&[e]);
        w.put(cx, W::Cause as u64, cause)?;
        let f = func(cx, poll_again, w.value());
        let set = item(cx, Item::SetTimeout)?;
        let interval = w.item(cx, W::Interval as u64);
        let timer = calls::call(cx, set, none(), &[f, interval])?;
        w.put(cx, W::Poller as u64, timer)?;
        Ok(flow::done(none()))
    }
}

fn poll_again<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let w = Data::of(cx, &args)?;
    poll(cx, w)?;
    Ok(none())
}
