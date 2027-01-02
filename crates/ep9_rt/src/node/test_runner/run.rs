//! The steps of a test that wait: its hooks, its function, its subtests, its plan (node's `Test.run`, `Suite.run`,
//! `runHook`, `stopTest`). Each is a flow (`crate::flow`), with its waits where node has an `await`.

use ep9_vm::{Args, Cx, JsResult, Local};

use super::config;
use super::tree::{
    self, HookKind, J, Kind, Test, cancel, fail, failure, failure_text, failure_type, hooks_of,
    is_failure, pass, post_run, should_abort, why,
};
use super::{
    Data, Item, V, calls, caught, context, func, invoke, item, none, object, promise, push, reject,
    resolve,
};
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::node::async_hooks::{self, scope, storage};

type Step<'s> = JsResult<Next<'s>>;

fn begin<'s, F: Flow>(cx: &mut Cx<'s>, items: &[V<'s>]) -> JsResult<V<'s>> {
    Ok(flow::start::<F>(cx, (none(), none()), items)?.into())
}

// ---- the async scope ----------------------------------------------------------------------------------

/// The scope of a new test: the context of now with the test as the one that runs, and new async ids.
pub(super) fn new_scope<'s>(cx: &mut Cx<'s>, d: Data<'s>, test: Test) -> JsResult<V<'s>> {
    let store = d.item(cx, Item::Store);
    let frame = storage::frame_with(cx, store, test.value())?;
    let prior = cx.swap_async_context(frame);
    let kept = scope::keep(cx, "Test", none());
    cx.swap_async_context(prior);
    kept
}

/// Runs `f` in the scope of `test`. What it throws comes back as the `Err` inside.
pub(super) fn in_scope<'s>(
    cx: &mut Cx<'s>,
    test: Test,
    f: impl FnOnce(&mut Cx<'s>) -> JsResult<V<'s>>,
) -> JsResult<Result<V<'s>, V<'s>>> {
    let kept = test.js(cx, J::Kept)?;
    scope::run(cx, kept, |cx| {
        let r = f(cx);
        caught(cx, r)
    })
}

/// The test that runs now (node's `testResources.get(executionAsyncId())`). A number below 0: a reporter runs.
pub(super) fn current(cx: &mut Cx<'_>) -> JsResult<Option<Test>> {
    let store = item(cx, Item::Store)?;
    let v = storage::value_of(cx, store);
    Ok(match v.as_number() {
        Some(n) if n >= 0.0 => Some(Test::of(v)),
        Some(_) => Some(Test::default()),
        None => None,
    })
}

// ---- the end of the time ----------------------------------------------------------------------------

/// Per-invocation stop state in [`RunTest`] and [`RunSuite`] flow items.
const STOP: u32 = 3;
const STOP_TIMER: u32 = 4;

/// `stopTest(timeout, signal)`: a promise that the end of the time rejects and an abort settles.
/// Kept per invocation in `s` (`STOP` / `STOP_TIMER`) so concurrent hooks do not clobber each other,
/// and registered on `test` (`J::Stop`) so [`abort`] settles every active invocation.
fn stop_promise<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, test: Test) -> JsResult<V<'s>> {
    let p: V<'s> = promise(cx).into();
    s.set(cx, STOP, p);
    let (aborted, timeout) = test.get(|n| (n.aborted, n.timeout));
    if aborted {
        stop_settle(cx, p, timeout)?;
        return Ok(p);
    }
    if let Some(ms) = timeout {
        let state = cx.new_record(&[p, Local::number(ms)]);
        let f = func(cx, on_timeout, state.into());
        let set = item(cx, Item::SetTimeout)?;
        let timer = calls::call(cx, set, none(), &[f, Local::number(ms)])?;
        invoke(cx, timer, "unref", &[])?;
        s.set(cx, STOP_TIMER, timer);
    }
    if test.get(|n| n.aborted) {
        stop_settle(cx, p, timeout)?;
    } else {
        add_stop(cx, test, p)?;
    }
    Ok(p)
}

fn on_timeout<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(state) = Data::from(cx.closure_data(args.callee())) else {
        return Err(super::broken(cx));
    };
    let p = state.item(cx, 0_u64);
    let ms = state.item(cx, 1_u64).as_number();
    stop_settle(cx, p, ms)?;
    Ok(none())
}

/// Settles one stop promise of [`stop_promise`].
fn stop_settle<'s>(cx: &mut Cx<'s>, p: V<'s>, timeout: Option<f64>) -> JsResult<()> {
    let Some(o) = p.as_object().filter(|_| cx.is_promise(p)) else {
        return Ok(());
    };
    if cx.promise_state(o)? != ep9_vm::PromiseState::Pending {
        return Ok(());
    }
    match timeout {
        Some(ms) => {
            let ms = config::number_text(cx, ms)?;
            let e = failure_text(cx, &format!("test timed out after {ms}ms"), why::TIMEOUT)?;
            if cx.promise_state(o)? == ep9_vm::PromiseState::Pending {
                let noop = cx.intrinsic(ep9_vm::IntrinsicId::FunctionPrototype);
                cx.perform_promise_then(o, none(), noop, None);
                cx.reject_promise(o, e);
            }
            Ok(())
        }
        None => cx.resolve_pending(o, none()),
    }
}

/// Registers `p` on `test` (`J::Stop`: undefined, one promise, or a list for concurrent hooks).
fn add_stop<'s>(cx: &mut Cx<'s>, test: Test, p: V<'s>) -> JsResult<()> {
    let cur = test.js(cx, J::Stop)?;
    if cur.is_undefined() {
        return test.set(cx, J::Stop, p);
    }
    if cx.is_promise(cur) {
        let list = cx.new_record(&[cur, p]);
        return test.set(cx, J::Stop, list);
    }
    if let Some(list) = cur.as_array() {
        for i in 0..super::length(cx, cur) {
            if super::at(cx, cur, i)?.is_undefined() {
                cx.set_index(list, i, p, true)?;
                return Ok(());
            }
        }
        return push(cx, cur, p);
    }
    test.set(cx, J::Stop, p)
}

/// Unregisters `p` from `test` (`J::Stop`).
fn remove_stop<'s>(cx: &mut Cx<'s>, test: Test, p: V<'s>) -> JsResult<()> {
    let cur = test.js(cx, J::Stop)?;
    if cur.is_same_bits(&p) {
        return test.set(cx, J::Stop, none());
    }
    if let Some(list) = cur.as_array() {
        let mut any = false;
        for i in 0..super::length(cx, cur) {
            let one = super::at(cx, cur, i)?;
            if one.is_same_bits(&p) {
                cx.set_index(list, i, none(), true)?;
            } else if !one.is_undefined() {
                any = true;
            }
        }
        if !any {
            test.set(cx, J::Stop, none())?;
        }
    }
    Ok(())
}

/// Settles every active stop promise registered on `test`.
fn stop_all(cx: &mut Cx<'_>, test: Test) -> JsResult<()> {
    let cur = test.js(cx, J::Stop)?;
    if cur.is_undefined() {
        return Ok(());
    }
    test.set(cx, J::Stop, none())?;
    let timeout = test.get(|n| n.timeout);
    if cx.is_promise(cur) {
        return stop_settle(cx, cur, timeout);
    }
    if cur.as_array().is_some() {
        for i in 0..super::length(cx, cur) {
            let one = super::at(cx, cur, i)?;
            if !one.is_undefined() {
                stop_settle(cx, one, timeout)?;
            }
        }
    }
    Ok(())
}

/// The `[Symbol.dispose]` of the per-invocation stop promise.
fn stop_over<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, test: Test) -> JsResult<()> {
    let timer = s.get(cx, STOP_TIMER);
    if timer.is_object() {
        s.set(cx, STOP_TIMER, none());
        let clear = item(cx, Item::ClearTimeout)?;
        calls::call(cx, clear, none(), &[timer])?;
    }
    let p = s.get(cx, STOP);
    if p.is_object() {
        s.set(cx, STOP, none());
        remove_stop(cx, test, p)?;
    }
    Ok(())
}

/// `this.abortController.abort()`. A test whose `signal` nobody read has no controller yet.
pub(super) fn abort(cx: &mut Cx<'_>, test: Test) -> JsResult<()> {
    if test.edit(|n| std::mem::replace(&mut n.aborted, true)) {
        return Ok(());
    }
    stop_all(cx, test)?;
    let controller = test.js(cx, J::Controller)?;
    if controller.is_object() {
        invoke(cx, controller, "abort", &[])?;
    }
    Ok(())
}

/// `this.signal`, made at its first read.
pub(super) fn signal<'s>(cx: &mut Cx<'s>, test: Test) -> JsResult<V<'s>> {
    let mut controller = test.js(cx, J::Controller)?;
    if controller.is_undefined() {
        let class = item(cx, Item::AbortController)?;
        controller = calls::construct(cx, class, &[])?;
        test.set(cx, J::Controller, controller)?;
        if test.get(|n| n.aborted) {
            invoke(cx, controller, "abort", &[])?;
        }
    }
    calls::read(cx, controller, "signal")
}

/// `SafePromiseRace([a, b])`.
fn race<'s>(cx: &mut Cx<'s>, all: [V<'s>; 2]) -> JsResult<V<'s>> {
    let p = promise(cx);
    let done = func(cx, settle::<true>, p.into());
    let failed = func(cx, settle::<false>, p.into());
    for one in all {
        super::when(cx, one, done, failed)?;
    }
    Ok(p.into())
}

fn settle<'s, const OK: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let p = cx.closure_data(args.callee());
    match OK {
        true => resolve(cx, p, none())?,
        false => reject(cx, p, args.get(0))?,
    }
    Ok(none())
}

// ---- the hooks ----------------------------------------------------------------------------------------

/// `async runHook(hook, args)`: items 0 the test, 1 the kind, 2 the context, 3 the next one.
struct RunHooks;

impl Flow for RunHooks {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> Step<'s> {
        let test = Test::of(s.get(cx, 0));
        let kind = s.get(cx, 1).as_int32().unwrap_or(0);
        let kind = HookKind::ALL
            .get(kind as usize)
            .copied()
            .unwrap_or(HookKind::Before);
        let next = s.get(cx, 3).as_int32().unwrap_or(0);
        let hook = |i: i32| {
            test.get(|n| {
                n.hooks
                    .get(kind as usize)
                    .and_then(|all| all.get(i as usize).copied())
            })
        };
        let mut error = None;
        if at == 1 {
            error = match got {
                Got::Rejected(e) => Some(e),
                Got::Fulfilled(_) => {
                    let ran = hook(next - 1).unwrap_or_default();
                    match ran.get(|n| n.failed) {
                        true => Some(ran.js(cx, J::Error)?),
                        false => None,
                    }
                }
            };
        }
        if error.is_none() {
            let Some(hook) = hook(next) else {
                return Ok(flow::done(none()));
            };
            s.set(cx, 3, Local::int32(next + 1));
            let ctx = s.get(cx, 2);
            let ran = run(cx, hook, ctx);
            match caught(cx, ran)? {
                Ok(ran) => return Ok(flow::wait(ran, 1)),
                Err(e) => error = Some(e),
            }
        }
        let mut cause = error.unwrap_or(none());
        let text = format!("failed running {} hook", kind.name());
        let e = failure_text(cx, &text, why::HOOK)?;
        if is_failure(cx, cause)? {
            cause = calls::read(cx, cause, "cause")?;
        }
        cx.put(e, "cause", cause)?;
        Err(cx.throw(e))
    }
}

fn run_hooks<'s>(cx: &mut Cx<'s>, test: Test, kind: HookKind, ctx: V<'s>) -> JsResult<V<'s>> {
    let items = [
        test.value(),
        Local::int32(kind as i32),
        ctx,
        Local::int32(0),
    ];
    begin::<RunHooks>(cx, &items)
}

/// A `before` hook of a test that runs already: it runs now.
pub(super) fn hook_at_once<'s>(cx: &mut Cx<'s>, test: Test, hook: Test) -> JsResult<()> {
    let ctx = run_context(cx, test)?;
    let ran = run(cx, hook, ctx)?;
    let pair = cx.new_record(&[test.value(), hook.value()]);
    let f = func(cx, hook_ran, pair.into());
    if let Some(ran) = ran.as_object() {
        cx.perform_promise_then(ran, f, none(), None);
    }
    Ok(())
}

fn hook_ran<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let pair = cx.closure_data(args.callee());
    let test = Test::of(super::at(cx, pair, 0)?);
    let hook = Test::of(super::at(cx, pair, 1)?);
    if hook.get(|n| n.failed) {
        let e = hook.js(cx, J::Error)?;
        fail(cx, test, e)?;
    }
    Ok(none())
}

/// `this.getRunArgs().ctx`.
fn run_context<'s>(cx: &mut Cx<'s>, test: Test) -> JsResult<V<'s>> {
    match test.get(|n| (n.kind, n.hook)) {
        (Kind::Suite, _) => context::new_suite(cx, test),
        (_, Some(_)) => test.js(cx, J::HookCtx),
        _ => context::of_test(cx, test),
    }
}

// ---- the run of a test ------------------------------------------------------------------------------

/// `test.run(args)`; `ctx`: the context that a hook gets.
pub(super) fn run<'s>(cx: &mut Cx<'s>, test: Test, ctx: V<'s>) -> JsResult<V<'s>> {
    let (kind, hook, filtered) = test.get(|n| (n.kind, n.hook, n.filtered));
    if let Some(hook) = hook {
        let once = matches!(hook, HookKind::Before | HookKind::After);
        if once {
            let ran = test.js(cx, J::Ran)?;
            if !ran.is_undefined() {
                return Ok(ran);
            }
        }
        let signal = test.js(cx, J::OuterSignal)?;
        let is_over = match signal.is_object() {
            true => {
                let v = calls::read(cx, signal, "aborted")?;
                cx.to_boolean(v)
            }
            false => false,
        };
        if test.get(|n| n.failed) && !is_over {
            abort(cx, test)?;
            test.set(cx, J::Controller, none())?;
            test.set(cx, J::Error, none())?;
            test.edit(|n| (n.passed, n.failed, n.aborted) = (false, false, false));
        }
        test.set(cx, J::HookCtx, ctx)?;
        if once {
            // (the hook can ask for itself while it runs)
            let p = promise(cx);
            test.set(cx, J::Ran, p)?;
            let ran = begin::<RunTest>(cx, &[test.value(), none(), none(), none(), none()])?;
            resolve(cx, p.into(), ran)?;
            test.set(cx, J::Ran, ran)?;
            return Ok(ran);
        }
        return begin::<RunTest>(cx, &[test.value(), none(), none(), none(), none()]);
    }
    match (filtered, kind) {
        (true, _) => begin::<FilteredRun>(cx, &[test.value()]),
        (_, Kind::Suite) => begin::<RunSuite>(cx, &[test.value(), none(), none(), none(), none()]),
        _ => begin::<RunTest>(cx, &[test.value(), none(), none(), none(), none()]),
    }
}

/// `async filteredRun()`.
struct FilteredRun;

impl Flow for FilteredRun {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> Step<'s> {
        let test = Test::of(s.get(cx, 0));
        if at == 0 && test.get(|n| n.kind == Kind::Suite) {
            return Ok(flow::wait(test.js(cx, J::Build)?, 1));
        }
        got.value(cx)?;
        pass(cx, test)?;
        test.edit(|n| {
            n.subtests.clear();
            n.no_report = true;
        });
        let f = func(cx, filtered_done, test.value());
        async_hooks::queue_microtask(cx, f)?;
        Ok(flow::done(none()))
    }
}

fn filtered_done<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let test = Test::of(cx.closure_data(args.callee()));
    post_run(cx, test, none())?;
    Ok(none())
}

/// Items of [`RunTest`]: 0 the test, 1 the promise of its `afterEach` hooks, 2 whether it was skipped before it ran,
/// 3 its stop promise, 4 its stop timer.
const AFTER_EACH: u32 = 1;
const WAS_SKIPPED: u32 = 2;

/// The steps of [`RunTest`].
mod step {
    pub(super) const BEGIN: u32 = 0;
    pub(super) const BEFORE_EACH: u32 = 1;
    pub(super) const CALL: u32 = 2;
    pub(super) const CALLED: u32 = 3;
    pub(super) const SUBTESTS: u32 = 4;
    pub(super) const PLAN: u32 = 5;
    pub(super) const AFTER: u32 = 6;
    pub(super) const END: u32 = 7;
    /// Behind a failure: errors of the hooks do not count any more.
    pub(super) const FAILED_AFTER: u32 = 8;
    pub(super) const FAILED_END: u32 = 9;
    pub(super) const EXIT: u32 = 10;
}

/// `async run()` of `class Test`.
struct RunTest;

impl Flow for RunTest {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> Step<'s> {
        let test = Test::of(s.get(cx, 0));
        match at {
            step::BEGIN => {
                if !begin_run(cx, s, test)? {
                    return Ok(flow::done(none()));
                }
            }
            step::EXIT => {
                let process = item(cx, Item::Process)?;
                invoke(cx, process, "exit", &[])?;
                return Ok(flow::done(none()));
            }
            step::FAILED_AFTER => return after_hooks(cx, test, step::FAILED_END),
            step::FAILED_END => return finish(cx, s, test),
            _ => {}
        }
        // (the body of node's `try`)
        let r = match got {
            Got::Rejected(e) => Err(cx.throw(e)),
            Got::Fulfilled(_) => body(cx, s, test, at),
        };
        match caught(cx, r)? {
            Ok(next) => Ok(next),
            Err(e) => {
                publish_error(cx, test, e)?;
                let mut e = e;
                let is_ours = is_failure(cx, e)?;
                if !is_ours {
                    e = failure(cx, e, why::CODE)?;
                }
                if is_ours && failure_type(cx, e)?.as_deref() == Some(why::TIMEOUT) {
                    cancel(cx, test, e)?;
                } else {
                    fail(cx, test, e)?;
                }
                let p = after_each(cx, s, test)?;
                Ok(flow::wait(p, step::FAILED_AFTER))
            }
        }
    }
}

/// The part before the `try`. False: the test is over.
fn begin_run<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, test: Test) -> JsResult<bool> {
    if let Some(parent) = test.parent() {
        parent.edit(|p| p.active += 1);
        tree::inherit_hooks(test);
    }
    let time = tree::now();
    test.edit(|n| n.start.get_or_insert(time) != &0);
    if test.get(|n| n.hook.is_none()) {
        make_channel_context(cx, test)?;
    }
    if should_abort(cx, test)? {
        post_run(cx, test, none())?;
        return Ok(false);
    }
    let (plan, expected) = test.get(|n| (n.plan.is_some(), n.expected_plan));
    if let Some(n) = expected.filter(|n| !plan && *n != 0.0) {
        context::set_plan(cx, test, Local::number(n), none())?;
    }
    let skipped = test.get(|n| n.skipped);
    s.set(cx, WAS_SKIPPED, Local::boolean(skipped));
    Ok(true)
}

/// From the step `at` of the `try` on.
fn body<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, test: Test, at: u32) -> Step<'s> {
    let parent = test.parent();
    let hooks = |kind| parent.filter(|p| hooks_of(*p, kind) > 0);
    if at == step::BEGIN
        && let Some(parent) = hooks(HookKind::Before)
    {
        // (it runs at once most times: this waits for its end)
        let ctx = run_context(cx, parent)?;
        return Ok(flow::wait(
            run_hooks(cx, parent, HookKind::Before, ctx)?,
            step::BEFORE_EACH,
        ));
    }
    if at <= step::BEFORE_EACH
        && let Some(parent) = hooks(HookKind::BeforeEach)
        && !test.get(|n| n.skipped)
    {
        let ctx = run_context(cx, test)?;
        return Ok(flow::wait(
            run_hooks(cx, parent, HookKind::BeforeEach, ctx)?,
            step::CALL,
        ));
    }
    if at <= step::CALL {
        let stop = stop_promise(cx, s, test)?;
        let called = call_test(cx, test)?;
        return Ok(flow::wait(race(cx, [called, stop])?, step::CALLED));
    }
    let stop = s.get(cx, STOP);
    if at == step::CALLED {
        should_abort(cx, test)?;
        let done = test.js(cx, J::Done)?;
        if !done.is_undefined() {
            return Ok(flow::wait(race(cx, [done, stop])?, step::SUBTESTS));
        }
    }
    if at <= step::SUBTESTS && test.get(|n| n.plan.is_some()) {
        let plan = context::check_plan(cx, test)?;
        if !plan.is_undefined() {
            return Ok(flow::wait(race(cx, [plan, stop])?, step::PLAN));
        }
    }
    if at <= step::PLAN {
        pass(cx, test)?;
        let p = after_each(cx, s, test)?;
        return Ok(flow::wait(p, step::AFTER));
    }
    if at == step::AFTER {
        return after_hooks(cx, test, step::END);
    }
    finish(cx, s, test)
}

/// The function of the test: what it gives, as a value to wait for.
fn call_test<'s>(cx: &mut Cx<'s>, test: Test) -> JsResult<V<'s>> {
    let f = test.js(cx, J::Fn)?;
    let ctx = run_context(cx, test)?;
    let length = calls::read(cx, f, "length")?;
    let takes_callback = length.as_number() == Some(2.0);
    let mut waits = none();
    let mut callback = none();
    if takes_callback {
        // Node's old form: the function ends by a call of its second argument.
        waits = promise(cx).into();
        let state = cx.new_record(&[waits, Local::int32(0)]);
        callback = func(cx, test_callback, state.into());
    }
    let given = [ctx, callback];
    let args = if takes_callback {
        &given[..]
    } else {
        &given[..1]
    };
    let ran = match channel_runs(cx, test)? {
        Some(start) => {
            let list = cx.new_record(args);
            let parts = cx.new_record(&[test.value(), f, ctx, list.into()]);
            in_scope(cx, test, |cx| run_in_channel(cx, test, start, parts.into()))?
        }
        None => in_scope(cx, test, |cx| calls::call(cx, f, ctx, args))?,
    };
    let given = match ran {
        Ok(v) => v,
        Err(e) => return Err(cx.throw(e)),
    };
    if !takes_callback {
        return Ok(given);
    }
    if cx.is_promise(given) {
        let text = "passed a callback but also returned a Promise";
        let e = failure_text(cx, text, why::BOTH)?;
        fail(cx, test, e)?;
        return Ok(given);
    }
    Ok(waits)
}

/// The callback of `createDeferredCallback`.
fn test_callback<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = cx.closure_data(args.callee());
    let Some(state) = Data::from(state) else {
        return Err(super::broken(cx));
    };
    let n = state.item(cx, 1_u64).as_int32().unwrap_or(0) + 1;
    state.put(cx, 1_u64, Local::int32(n))?;
    if n == 2 {
        let e = failure_text(cx, "callback invoked multiple times", why::CALLBACK)?;
        return Err(cx.throw(e));
    }
    if n > 2 {
        return Ok(none());
    }
    let p = state.item(cx, 0_u64);
    let e = args.get(0);
    match cx.to_boolean(e) {
        true => reject(cx, p, e)?,
        false => resolve(cx, p, none())?,
    }
    Ok(none())
}

/// `afterEach()` of node's `run`: the hooks run once, and the second call gives the same promise.
fn after_each<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, test: Test) -> JsResult<V<'s>> {
    let ran = s.get(cx, AFTER_EACH);
    if !ran.is_undefined() {
        return Ok(ran);
    }
    let was_skipped = s.get(cx, WAS_SKIPPED).as_bool() == Some(true);
    let parent = test
        .parent()
        .filter(|p| !was_skipped && hooks_of(*p, HookKind::AfterEach) > 0);
    let ran = match parent {
        Some(parent) => {
            let ctx = run_context(cx, test)?;
            run_hooks(cx, parent, HookKind::AfterEach, ctx)?
        }
        None => Local::null(),
    };
    s.set(cx, AFTER_EACH, ran);
    Ok(ran)
}

fn after_hooks<'s>(cx: &mut Cx<'s>, test: Test, next: u32) -> Step<'s> {
    if hooks_of(test, HookKind::After) == 0 {
        return Ok(flow::wait(none(), next));
    }
    let ctx = run_context(cx, test)?;
    Ok(flow::wait(run_hooks(cx, test, HookKind::After, ctx)?, next))
}

/// node's `finally`, and what comes behind it.
fn finish<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, test: Test) -> Step<'s> {
    stop_over(cx, s, test)?;
    if test.parent().is_some() {
        abort(cx, test)?;
    }
    publish_end(cx, test)?;
    if !test.is_root() {
        post_run(cx, test, none())?;
        return Ok(flow::done(none()));
    }
    let config = test.config().unwrap_or_default();
    if !config.force_exit {
        return Ok(flow::done(none()));
    }
    // All is done: the program ends now, with what still holds the loop. The reporters write their last text first.
    let waits = super::harness::close_reporters(cx)?;
    super::harness::tear_down(cx, test)?;
    Ok(flow::wait(waits, step::EXIT))
}

// ---- the run of a suite ------------------------------------------------------------------------------

/// `async createBuild()`: the function of a suite runs when the suite is made.
struct BuildSuite;

impl Flow for BuildSuite {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> Step<'s> {
        let test = Test::of(s.get(cx, 0));
        let r = match at {
            0 => call_suite(cx, test),
            _ => got.value(cx),
        };
        match caught(cx, r)? {
            Ok(v) if at == 0 => return Ok(flow::wait(v, 1)),
            Ok(_) => {}
            Err(e) => {
                publish_error(cx, test, e)?;
                let e = failure(cx, e, why::CODE)?;
                fail(cx, test, e)?;
            }
        }
        test.edit(|n| n.built = true);
        Ok(flow::done(none()))
    }
}

pub(super) fn build_suite(cx: &mut Cx<'_>, test: Test) -> JsResult<()> {
    make_channel_context(cx, test)?;
    let built = begin::<BuildSuite>(cx, &[test.value()])?;
    test.set(cx, J::Build, built)?;
    let noop = cx.intrinsic(ep9_vm::IntrinsicId::FunctionPrototype);
    test.set(cx, J::Fn, noop)
}

fn call_suite<'s>(cx: &mut Cx<'s>, test: Test) -> JsResult<V<'s>> {
    let ctx = context::new_suite(cx, test)?;
    let f = test.js(cx, J::Fn)?;
    let ran = match channel_runs(cx, test)? {
        Some(start) => {
            let list = cx.new_record(&[ctx]);
            let parts = cx.new_record(&[test.value(), f, ctx, list.into()]);
            in_scope(cx, test, |cx| run_in_channel(cx, test, start, parts.into()))?
        }
        None => in_scope(cx, test, |cx| calls::call(cx, f, ctx, &[ctx]))?,
    };
    ran.map_err(|e| cx.throw(e))
}

/// `async run()` of `class Suite`: items 0 the suite, 1 the context of its hooks, 2 the promise of its `after` hooks,
/// 3 its stop promise, 4 its stop timer.
struct RunSuite;

impl RunSuite {
    fn after<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, test: Test) -> JsResult<V<'s>> {
        let ran = s.get(cx, 2);
        if !ran.is_undefined() {
            return Ok(ran);
        }
        let ctx = s.get(cx, 1);
        let ran = run_hooks(cx, test, HookKind::After, ctx)?;
        s.set(cx, 2, ran);
        Ok(ran)
    }

    fn body<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, test: Test, at: u32) -> Step<'s> {
        let parent = test.parent().unwrap_or_default();
        if at == 0 {
            parent.edit(|p| p.active += 1);
            return Ok(flow::wait(test.js(cx, J::Build)?, 1));
        }
        if at == 1 {
            let time = tree::now();
            test.edit(|n| n.start = Some(time));
            if should_abort(cx, test)? {
                test.edit(|n| n.subtests.clear());
                // (node's `finally` runs too; `postRun` comes first)
                post_run(cx, test, none())?;
                publish_end(cx, test)?;
                return Ok(flow::done(none()));
            }
            if hooks_of(parent, HookKind::Before) > 0 {
                let ctx = run_context(cx, parent)?;
                return Ok(flow::wait(run_hooks(cx, parent, HookKind::Before, ctx)?, 2));
            }
        }
        if at <= 2 {
            let ctx = s.get(cx, 1);
            return Ok(flow::wait(run_hooks(cx, test, HookKind::Before, ctx)?, 3));
        }
        if at == 3 {
            let stop = stop_promise(cx, s, test)?;
            let all = start_all(cx, test)?;
            return Ok(flow::wait(race(cx, [all, stop])?, 4));
        }
        if at == 4 {
            return Ok(flow::wait(RunSuite::after(cx, s, test)?, 5));
        }
        pass(cx, test)?;
        RunSuite::end(cx, s, test)
    }

    fn end<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, test: Test) -> Step<'s> {
        stop_over(cx, s, test)?;
        publish_end(cx, test)?;
        post_run(cx, test, none())?;
        Ok(flow::done(none()))
    }
}

impl Flow for RunSuite {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> Step<'s> {
        let test = Test::of(s.get(cx, 0));
        if at == 0 {
            tree::inherit_hooks(test);
            let ctx = context::new_suite(cx, test)?;
            s.set(cx, 1, ctx);
        }
        // Behind a failure: 6 the `after` hooks ran, with item 1 the error now.
        if at == 6 {
            let mut e = s.get(cx, 1);
            if !is_failure(cx, e)? {
                e = failure(cx, e, why::CODE)?;
            }
            fail(cx, test, e)?;
            return RunSuite::end(cx, s, test);
        }
        let r = match got {
            Got::Rejected(e) => Err(cx.throw(e)),
            Got::Fulfilled(_) => RunSuite::body(cx, s, test, at),
        };
        match caught(cx, r)? {
            Ok(next) => Ok(next),
            Err(e) => {
                let p = RunSuite::after(cx, s, test)?;
                s.set(cx, 1, e);
                Ok(flow::wait(p, 6))
            }
        }
    }
}

/// `SafePromiseAll(subtests, (subtests) => subtests.start())`.
fn start_all<'s>(cx: &mut Cx<'s>, test: Test) -> JsResult<V<'s>> {
    let n = test.get(|n| {
        if n.skipped || n.failed {
            0
        } else {
            n.subtests.len()
        }
    });
    let all = cx.new_record(&[]);
    for i in 0..n {
        if let Some(sub) = test.get(|n| n.subtests.get(i).copied()) {
            let p = tree::start(cx, sub)?;
            push(cx, all.into(), p)?;
        }
    }
    wait_all(cx, all.into())
}

/// A promise for the end of all promises of a list, or for its first error.
pub(super) fn wait_all<'s>(cx: &mut Cx<'s>, list: V<'s>) -> JsResult<V<'s>> {
    let n = super::length(cx, list);
    let p = promise(cx);
    if n == 0 {
        resolve(cx, p.into(), none())?;
        return Ok(p.into());
    }
    let state = cx.new_record(&[p.into(), Local::number(n as f64)]);
    let done = func(cx, one_done, state.into());
    let failed = func(cx, settle::<false>, p.into());
    for i in 0..n {
        let one = super::at(cx, list, i)?;
        super::when(cx, one, done, failed)?;
    }
    Ok(p.into())
}

fn one_done<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(state) = Data::from(cx.closure_data(args.callee())) else {
        return Err(super::broken(cx));
    };
    let left = state.item(cx, 1_u64).as_number().unwrap_or(1.0) - 1.0;
    state.put(cx, 1_u64, Local::number(left))?;
    if left <= 0.0 {
        let p = state.item(cx, 0_u64);
        resolve(cx, p, none())?;
    }
    Ok(none())
}

// ---- the tests that wait for a place ----------------------------------------------------------------

/// `async processPendingSubtests()`: items 0 the parent, 1 the test that runs.
struct Pending;

impl Flow for Pending {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> Step<'s> {
        let parent = Test::of(s.get(cx, 0));
        if at == 1 {
            got.value(cx)?;
            let test = Test::of(s.get(cx, 1));
            let p = test.js(cx, J::Pending)?;
            resolve(cx, p, none())?;
        }
        let Some(test) = tree::next_pending(cx, parent)? else {
            return Ok(flow::done(none()));
        };
        s.set(cx, 1, test.value());
        Ok(flow::wait(run(cx, test, none())?, 1))
    }
}

pub(super) fn process_pending<'s>(cx: &mut Cx<'s>, parent: Test) -> JsResult<V<'s>> {
    let is_idle = parent.get(|p| p.pending.is_empty() || p.concurrency <= f64::from(p.active));
    if is_idle {
        return Ok(none());
    }
    begin::<Pending>(cx, &[parent.value(), none()])
}

// ---- node:diagnostics_channel ------------------------------------------------------------------------

/// The `start`, `end` or `error` channel of `node.test`, if somebody listens.
fn channel<'s>(cx: &mut Cx<'s>, test: Test, name: &str) -> JsResult<Option<V<'s>>> {
    let any = crate::state::with_current(crate::node::diagnostics_channel::any).unwrap_or(false);
    if !any || test.js(cx, J::Channel)?.is_undefined() {
        return Ok(None);
    }
    let all = item(cx, Item::Channel)?;
    let one = calls::read(cx, all, name)?;
    let has = calls::read(cx, one, "hasSubscribers")?;
    Ok(cx.to_boolean(has).then_some(one))
}

fn channel_runs<'s>(cx: &mut Cx<'s>, test: Test) -> JsResult<Option<V<'s>>> {
    channel(cx, test, "start")
}

/// What the channels get: one object for all events of a run.
fn make_channel_context(cx: &mut Cx<'_>, test: Test) -> JsResult<()> {
    let any = crate::state::with_current(crate::node::diagnostics_channel::any).unwrap_or(false);
    if !any || !test.js(cx, J::Channel)?.is_undefined() {
        return Ok(());
    }
    let (nesting, kind, file) = test.get(|n| (n.nesting, n.kind, n.entry_file.clone()));
    let name = test.name(cx)?;
    let file = match file {
        Some(file) => calls::text(cx, &file)?,
        None => none(),
    };
    let kind = calls::text(cx, kind.text())?;
    let o = object(
        cx,
        &[
            ("name", name),
            ("nesting", Local::number(f64::from(nesting))),
            ("file", file),
            ("type", kind),
        ],
    )?;
    test.set(cx, J::Channel, o)
}

/// `testChannel.start.runStores(context, () => fn(...args))`. What the stores set is there for the two other events
/// too: they run bound to this moment.
fn run_in_channel<'s>(cx: &mut Cx<'s>, test: Test, start: V<'s>, parts: V<'s>) -> JsResult<V<'s>> {
    let context = test.js(cx, J::Channel)?;
    let f = func(cx, channel_body, parts);
    invoke(cx, start, "runStores", &[context, f])
}

fn channel_body<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = cx.closure_data(args.callee());
    let test = Test::of(super::at(cx, parts, 0)?);
    for (item, f) in [
        (J::PublishEnd, send_end as ep9_vm::HostFn),
        (J::PublishError, send_error),
    ] {
        let f = func(cx, f, test.value());
        let f = scope::bind(cx, "bound-anonymous-fn", f)?;
        test.set(cx, item, f)?;
    }
    let (f, ctx) = (super::at(cx, parts, 1)?, super::at(cx, parts, 2)?);
    let list = super::at(cx, parts, 3)?;
    let given = [super::at(cx, list, 0)?, super::at(cx, list, 1)?];
    let n = super::length(cx, list) as usize;
    calls::call(cx, f, ctx, given.get(..n).unwrap_or_default())
}

fn send_end<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let test = Test::of(cx.closure_data(args.callee()));
    if let Some(end) = channel(cx, test, "end")? {
        let context = test.js(cx, J::Channel)?;
        invoke(cx, end, "publish", &[context])?;
    }
    Ok(none())
}

fn send_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let test = Test::of(cx.closure_data(args.callee()));
    if let Some(error) = channel(cx, test, "error")? {
        let o = object(cx, &[])?;
        let context = test.js(cx, J::Channel)?;
        super::spread(cx, o, context)?;
        calls::add(cx, o, "error", args.get(0))?;
        invoke(cx, error, "publish", &[o.into()])?;
    }
    Ok(none())
}

fn publish_end(cx: &mut Cx<'_>, test: Test) -> JsResult<()> {
    if channel(cx, test, "end")?.is_none() {
        return Ok(());
    }
    let mut f = test.js(cx, J::PublishEnd)?;
    if f.is_undefined() {
        f = func(cx, send_end, test.value());
    }
    test.set(cx, J::PublishEnd, none())?;
    calls::call(cx, f, none(), &[])?;
    Ok(())
}

fn publish_error<'s>(cx: &mut Cx<'s>, test: Test, e: V<'s>) -> JsResult<()> {
    if channel(cx, test, "error")?.is_none() {
        return Ok(());
    }
    let mut f = test.js(cx, J::PublishError)?;
    if f.is_undefined() {
        f = func(cx, send_error, test.value());
    }
    calls::call(cx, f, none(), &[e])?;
    Ok(())
}
