//! `util.debounce` and `util.throttle`: a port of node's lib/internal/util/debounce.js and throttle.js (v24.22.1, MIT:
//! `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  debounce(fn, wait)             f(..) ─► a promise; the timer starts again ─► its end: fn(the last arguments)
//!                                                                              settles all the promises
//!  throttle(fn, limit, interval)  f(..) ─► a place in the window? fn(..) at once : the queue ─► the timer, or the
//!                                          end of a call that runs, takes from it
//! ```
//!
//! The state is the record of the function ([`Ra`]); its methods have the same record as their closure data.

use ep9_vm::{
    Args, Cx, HostFn, IntrinsicId, JsArray, JsObject, JsResult, Local, PropertyDescriptor,
};

use super::super::errors::{self, Code, validate};
use super::super::event_target::data::{Data, Item};
use super::super::event_target::{self, js};
use super::super::{get, shared, timers};
use super::parse_args::push;
use crate::keep;

/// The items of the record of a function.
#[derive(Clone, Copy)]
enum Ra {
    /// The function of the program.
    Fn,
    /// The function that the program got.
    This,
    Signal,
    /// The error of the signal, once it is there.
    Error,
    /// debounce: promises. throttle: [promise, arguments], [`Ra::From`] is the first that waits.
    Pending,
    From,
    Timer,
    Unref,
    /// debounce: the wait. throttle: the interval.
    Wait,
    // debounce
    Args,
    Leading,
    RejectOnCancel,
    // throttle
    Limit,
    Concurrency,
    MaxPending,
    Drop,
    Strict,
    Active,
    /// The calls of this window, and its start; or, with `strict`, the times of the last calls.
    Count,
    Start,
    Ticks,
    TicksFrom,
    Len,
}

impl Item for Ra {
    fn at(self) -> u64 {
        self as u64
    }
}

/// node's `TIMEOUT_MAX`.
const MOST_WAIT: f64 = 2_147_483_647.0;

/// How many items a list has in front before they are cut off.
const CUT: u64 = 1024;

fn option<'s>(cx: &mut Cx<'s>, o: Local<'s>, name: &str, or: Local<'s>) -> JsResult<Local<'s>> {
    if o.is_undefined() {
        return Ok(or);
    }
    let v = js::get(cx, o, name)?;
    Ok(if v.is_undefined() { or } else { v })
}

fn num<'s>(cx: &Cx<'s>, d: Data<'s>, at: Ra) -> f64 {
    d.item(cx, at).as_number().unwrap_or(0.0)
}

fn is_on<'s>(cx: &Cx<'s>, d: Data<'s>, at: Ra) -> bool {
    d.item(cx, at).as_bool() == Some(true)
}

/// A new function of the record with the members of both.
fn function<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    call: HostFn,
    methods: &[(&'static str, HostFn)],
    getters: &[(&'static str, HostFn)],
) -> JsResult<Local<'s>> {
    let f = cx.new_builtin_closure(call, "", 0, d.value());
    for &(name, steps) in methods {
        let length = u32::from(name == "cancel");
        let m = cx.new_builtin_closure(steps, name, length, d.value());
        cx.put(f, name, m)?;
    }
    for &(name, steps) in getters {
        let g = cx.new_builtin_closure(steps, "get", 0, d.value());
        let d = PropertyDescriptor {
            get: Some(g.into()),
            enumerable: Some(false),
            ..PropertyDescriptor::default()
        };
        cx.define_property_or_throw(f, name, d)?;
    }
    let of = d.item(cx, Ra::Fn);
    for name in ["length", "name"] {
        let v = js::get(cx, of, name)?;
        let d = PropertyDescriptor {
            value: Some(v),
            configurable: Some(true),
            ..PropertyDescriptor::default()
        };
        cx.define_property_or_throw(f, name, d)?;
    }
    d.put(cx, Ra::This, f)?;
    let signal = d.item(cx, Ra::Signal);
    if !signal.is_undefined() {
        let k = keep::of_global(cx)?;
        let events = get(cx, k, "node:events")?;
        let add = js::get(cx, events, "addAbortListener")?;
        let stop = cx.new_builtin_closure(on_abort, "abort", 0, d.value());
        js::call(cx, add, events, &[signal, stop.into()])?;
    }
    Ok(f.into())
}

/// An AbortError with the text `text` (node's own if there is none) and a cause.
fn abort_error<'s>(cx: &mut Cx<'s>, text: Option<&str>, cause: Local<'s>) -> JsResult<Local<'s>> {
    let k = keep::of_global(cx)?;
    let all = get(cx, k, event_target::ERRORS)?;
    let class = js::get(cx, all, "AbortError")?;
    let text = match text {
        Some(text) => cx.new_string(text)?.into(),
        None => Local::undefined(),
    };
    let mut options = Local::undefined();
    if !cause.is_undefined() {
        let o = cx.new_object();
        cx.put(o, "cause", cause)?;
        options = o.into();
    }
    Ok(js::construct(cx, class, &[text, options])?.into())
}

/// The signal of the options, which is not aborted.
fn signal_of<'s>(cx: &mut Cx<'s>, signal: Local<'s>) -> JsResult<()> {
    if is_aborted(cx, signal)? {
        let reason = js::get(cx, signal, "reason")?;
        let e = abort_error(cx, None, reason)?;
        return Err(cx.throw(e));
    }
    Ok(())
}

fn is_aborted<'s>(cx: &mut Cx<'s>, signal: Local<'s>) -> JsResult<bool> {
    if signal.is_undefined() {
        return Ok(false);
    }
    let v = js::get(cx, signal, "aborted")?;
    Ok(cx.to_boolean(v))
}

fn rejected<'s>(cx: &mut Cx<'s>, e: Local<'s>) -> JsResult<Local<'s>> {
    let class = cx.intrinsic(IntrinsicId::Promise);
    cx.promise_reject(class, e)
}

/// A rejection of `p` is no error of the program.
fn mark_handled<'s>(cx: &mut Cx<'s>, p: Local<'s, JsObject>) {
    let noop = cx.new_builtin_closure(super::nothing, "", 1, Local::undefined());
    cx.perform_promise_then(p, Local::undefined(), noop, None);
}

fn new_promise<'s>(cx: &mut Cx<'s>) -> Local<'s, JsObject> {
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    cx.new_promise(proto)
}

fn pending<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<(Local<'s, JsArray>, u64, u64)> {
    let from = num(cx, d, Ra::From) as u64;
    if let Some(list) = d.item(cx, Ra::Pending).as_array() {
        return Ok((list, from, cx.array_length(list).unwrap_or(0)));
    }
    let list = cx.new_array();
    d.put(cx, Ra::Pending, list)?;
    Ok((list, 0, 0))
}

/// The promise of an item of the list: the item, or the first part of it.
fn promise_of<'s>(cx: &Cx<'s>, v: Local<'s>) -> Option<Local<'s, JsObject>> {
    match v.as_array() {
        Some(pair) => cx.dense_element(pair, 0)?.as_object(),
        None => v.as_object(),
    }
}

/// Takes the list, and rejects its promises with `e`.
fn reject_all<'s>(cx: &mut Cx<'s>, d: Data<'s>, e: Local<'s>) -> JsResult<()> {
    let (list, from, len) = pending(cx, d)?;
    d.put(cx, Ra::Pending, Local::undefined())?;
    d.put(cx, Ra::From, Local::int32(0))?;
    for i in from..len {
        cx.poll_interrupt()?;
        let v = cx.dense_element(list, i).unwrap_or(Local::undefined());
        if let Some(p) = promise_of(cx, v) {
            cx.reject_promise(p, e);
        }
    }
    Ok(())
}

// ---- the timer ---------------------------------------------------------------------------------------------

fn timer_call<'s>(cx: &mut Cx<'s>, name: &str, args: &[Local<'s>]) -> JsResult<Local<'s>> {
    let k = keep::of_global(cx)?;
    let all = get(cx, k, "node:timers")?;
    let f = js::get(cx, all, name)?;
    js::call(cx, f, all, args)
}

fn start_timer<'s>(cx: &mut Cx<'s>, d: Data<'s>, f: HostFn, delay: f64) -> JsResult<()> {
    let f = cx.new_builtin_closure(f, "onTimeout", 0, d.value());
    let t = timer_call(cx, "setTimeout", &[f.into(), Local::number(delay)])?;
    d.put(cx, Ra::Timer, t)?;
    if is_on(cx, d, Ra::Unref) {
        let k = keep::of_global(cx)?;
        timers::set_ref_from(cx, k, t, false)?;
    }
    Ok(())
}

/// Whether there was a timer.
fn stop_timer<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<bool> {
    let t = d.item(cx, Ra::Timer);
    if t.is_undefined() {
        return Ok(false);
    }
    d.put(cx, Ra::Timer, Local::undefined())?;
    timer_call(cx, "clearTimeout", &[t])?;
    Ok(true)
}

/// `ref()`, `unref()`
fn set_ref<'s, const ON: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    d.put(cx, Ra::Unref, Local::boolean(!ON))?;
    let t = d.item(cx, Ra::Timer);
    if !t.is_undefined() {
        let k = keep::of_global(cx)?;
        timers::set_ref_from(cx, k, t, ON)?;
    }
    Ok(d.item(cx, Ra::This))
}

// ---- cancel ------------------------------------------------------------------------------------------------

fn cancel_with<'s>(cx: &mut Cx<'s>, d: Data<'s>, e: Local<'s>) -> JsResult<()> {
    let had = stop_timer(cx, d)?;
    if d.item(cx, Ra::Limit).is_undefined() {
        // debounce
        if !had {
            return Ok(());
        }
        d.put(cx, Ra::Args, Local::undefined())?;
    } else {
        for at in [Ra::Count, Ra::Start, Ra::Ticks, Ra::TicksFrom] {
            d.put(cx, at, Local::undefined())?;
        }
    }
    reject_all(cx, d, e)
}

/// `cancel(reason)`
fn cancel<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let is_debounce = d.item(cx, Ra::Limit).is_undefined();
    if !is_debounce || !d.item(cx, Ra::Timer).is_undefined() {
        let e = abort_error(cx, None, args.get(0))?;
        cancel_with(cx, d, e)?;
    }
    Ok(Local::undefined())
}

/// The signal is aborted: its error, now and for each later call.
fn abort<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Local<'s>> {
    let mut e = d.item(cx, Ra::Error);
    if e.is_undefined() {
        let signal = d.item(cx, Ra::Signal);
        let reason = js::get(cx, signal, "reason")?;
        e = abort_error(cx, None, reason)?;
        d.put(cx, Ra::Error, e)?;
    }
    cancel_with(cx, d, e)?;
    Ok(e)
}

fn on_abort<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    abort(cx, d)?;
    Ok(Local::undefined())
}

/// The error of the signal, if it is aborted.
fn stopped<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Option<Local<'s>>> {
    let signal = d.item(cx, Ra::Signal);
    if is_aborted(cx, signal)? {
        return abort(cx, d).map(Some);
    }
    let e = d.item(cx, Ra::Error);
    Ok((!e.is_undefined()).then_some(e))
}

fn arguments<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s>> {
    let list = cx.new_array();
    for i in 0..args.len() {
        push(cx, list, args.get(i))?;
    }
    Ok(list.into())
}

fn apply<'s>(cx: &mut Cx<'s>, d: Data<'s>, list: Local<'s>) -> JsResult<Local<'s>> {
    let (f, this) = (d.item(cx, Ra::Fn), d.item(cx, Ra::This));
    let mut all = cx.args_builder();
    if let Some(list) = list.as_array() {
        for i in 0..cx.array_length(list).unwrap_or(0) {
            let v = cx.dense_element(list, i).unwrap_or(Local::undefined());
            all.push(cx, v)?;
        }
    }
    cx.call_built(f, this, all)
}

fn count_pending<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let (_, from, len) = pending(cx, d)?;
    Ok(Local::number((len - from) as f64))
}

fn last_pending<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let (list, from, len) = pending(cx, d)?;
    if from == len {
        return Ok(Local::null());
    }
    let last = cx
        .dense_element(list, len - 1)
        .unwrap_or(Local::undefined());
    Ok(promise_of(cx, last).map_or(Local::null(), Into::into))
}

// ---- debounce ----------------------------------------------------------------------------------------------

/// `debounce(fn, wait, options)`
pub(super) fn debounce<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (f, wait, options) = (args.get(0), args.get(1), args.get(2));
    validate::function(cx, f, "fn".into())?;
    validate::integer(cx, wait, "wait".into(), (0.0, MOST_WAIT))?;
    if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
    }
    let off = Local::boolean(false);
    let leading = option(cx, options, "leading", off)?;
    let reject = option(cx, options, "rejectOnCancel", off)?;
    let signal = option(cx, options, "signal", Local::undefined())?;
    validate::boolean(cx, leading, "options.leading".into())?;
    validate::boolean(cx, reject, "options.rejectOnCancel".into())?;
    validate::abort_signal(cx, signal, "options.signal".into())?;
    signal_of(cx, signal)?;
    let d = Data::make::<{ Ra::Len as usize }>(cx);
    for (at, v) in [
        (Ra::Fn, f),
        (Ra::Wait, wait),
        (Ra::Leading, leading),
        (Ra::RejectOnCancel, reject),
        (Ra::Signal, signal),
    ] {
        d.put(cx, at, v)?;
    }
    let methods: [(&str, HostFn); 4] = [
        ("cancel", cancel),
        ("flush", flush),
        ("ref", set_ref::<true>),
        ("unref", set_ref::<false>),
    ];
    let getters: [(&str, HostFn); 2] = [("pending", last_pending), ("pendingCount", count_pending)];
    function(cx, d, debounced, &methods, &getters)
}

fn debounced<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    if let Some(e) = stopped(cx, d)? {
        return rejected(cx, e);
    }
    let timer = d.item(cx, Ra::Timer);
    let now = timer.is_undefined() && is_on(cx, d, Ra::Leading);
    if timer.is_undefined() {
        let wait = num(cx, d, Ra::Wait);
        start_timer(cx, d, debounce_end, wait)?;
    } else {
        let (list, _, len) = pending(cx, d)?;
        if let Some(last) = len.checked_sub(1) {
            let last = cx.dense_element(list, last).and_then(|v| v.as_object());
            if let Some(p) = last {
                mark_handled(cx, p);
            }
            if is_on(cx, d, Ra::RejectOnCancel) {
                let text = Some("The debounced call was superseded");
                let e = abort_error(cx, text, Local::undefined())?;
                reject_all(cx, d, e)?;
            }
        }
        let refresh = js::get(cx, timer, "refresh")?;
        js::call(cx, refresh, timer, &[])?;
    }
    if let Some(e) = stopped(cx, d)? {
        return rejected(cx, e);
    }
    let promise = new_promise(cx);
    let list = arguments(cx, &args)?;
    if now {
        let calls = cx.new_array();
        push(cx, calls, promise)?;
        debounce_call(cx, d, list, calls)?;
    } else {
        let (calls, ..) = pending(cx, d)?;
        push(cx, calls, promise)?;
        d.put(cx, Ra::Args, list)?;
    }
    Ok(promise.into())
}

/// `invoke`: one call of the function settles all of `calls`.
fn debounce_call<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    list: Local<'s>,
    calls: Local<'s, JsArray>,
) -> JsResult<()> {
    let r = match stopped(cx, d)? {
        Some(e) => Err(e),
        None => match apply(cx, d, list) {
            Ok(v) => Ok(v),
            Err(t) => Err(cx.catch_exception(t)?),
        },
    };
    for i in 0..cx.array_length(calls).unwrap_or(0) {
        let Some(p) = cx.dense_element(calls, i).and_then(|v| v.as_object()) else {
            continue;
        };
        match r {
            Ok(v) => cx.resolve_pending(p, v)?,
            Err(e) => cx.reject_promise(p, e),
        }
    }
    Ok(())
}

fn debounce_pending<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<()> {
    let (calls, _, len) = pending(cx, d)?;
    let list = d.item(cx, Ra::Args);
    d.put(cx, Ra::Args, Local::undefined())?;
    d.put(cx, Ra::Pending, Local::undefined())?;
    match len {
        0 => Ok(()),
        _ => debounce_call(cx, d, list, calls),
    }
}

fn debounce_end<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    d.put(cx, Ra::Timer, Local::undefined())?;
    debounce_pending(cx, d)?;
    Ok(Local::undefined())
}

fn flush<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    if pending(cx, d)?.2 != 0 {
        stop_timer(cx, d)?;
        debounce_pending(cx, d)?;
    }
    Ok(Local::undefined())
}

// ---- throttle ----------------------------------------------------------------------------------------------

/// `throttle(fn, limit, interval, options)`
pub(super) fn throttle<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (f, limit, interval, options) = (args.get(0), args.get(1), args.get(2), args.get(3));
    let most = validate::SAFE.1;
    validate::function(cx, f, "fn".into())?;
    validate::integer(cx, limit, "limit".into(), (1.0, most))?;
    validate::integer(cx, interval, "interval".into(), (0.0, MOST_WAIT))?;
    if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
    }
    let all = Local::number(f64::INFINITY);
    let concurrency = option(cx, options, "concurrency", all)?;
    let max = option(cx, options, "maxPending", all)?;
    let queue = cx.key("queue").value();
    let overflow = option(cx, options, "overflow", queue)?;
    let signal = option(cx, options, "signal", Local::undefined())?;
    let strict = option(cx, options, "strict", Local::boolean(false))?;
    for (v, name, least) in [
        (concurrency, "options.concurrency", 1.0),
        (max, "options.maxPending", 0.0),
    ] {
        if v.as_number() != Some(f64::INFINITY) {
            validate::integer(cx, v, name.into(), (least, most))?;
        }
    }
    let drop = cx.key("drop").value();
    let ways = cx.new_record(&[queue, drop]);
    validate::one_of(cx, overflow, "options.overflow".into(), ways)?;
    validate::abort_signal(cx, signal, "options.signal".into())?;
    validate::boolean(cx, strict, "options.strict".into())?;
    signal_of(cx, signal)?;
    let drops = cx.is_strictly_equal(overflow, drop);
    let d = Data::make::<{ Ra::Len as usize }>(cx);
    for (at, v) in [
        (Ra::Fn, f),
        (Ra::Limit, limit),
        (Ra::Wait, interval),
        (Ra::Concurrency, concurrency),
        (Ra::MaxPending, max),
        (Ra::Drop, Local::boolean(drops)),
        (Ra::Strict, strict),
        (Ra::Signal, signal),
        (Ra::Active, Local::int32(0)),
    ] {
        d.put(cx, at, v)?;
    }
    let methods: [(&str, HostFn); 4] = [
        ("cancel", cancel),
        ("hasImmediateCapacity", has_immediate),
        ("ref", set_ref::<true>),
        ("unref", set_ref::<false>),
    ];
    let getters: [(&str, HostFn); 3] = [
        ("pending", last_pending),
        ("pendingCount", count_pending),
        ("activeCount", active),
    ];
    function(cx, d, throttled, &methods, &getters)
}

fn active<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    Ok(d.item(cx, Ra::Active))
}

/// The time of the loop, in milliseconds.
fn loop_now(cx: &mut Cx<'_>) -> JsResult<f64> {
    Ok(shared(cx)?.lp.now() as f64)
}

/// The times of the last calls that count, without those that are older than the interval.
fn ticks<'s>(cx: &mut Cx<'s>, d: Data<'s>, now: f64) -> JsResult<(Local<'s, JsArray>, u64, u64)> {
    let list = match d.item(cx, Ra::Ticks).as_array() {
        Some(list) => list,
        None => {
            let list = cx.new_array();
            d.put(cx, Ra::Ticks, list)?;
            d.put(cx, Ra::TicksFrom, Local::int32(0))?;
            list
        }
    };
    let (len, interval) = (cx.array_length(list).unwrap_or(0), num(cx, d, Ra::Wait));
    let mut from = num(cx, d, Ra::TicksFrom) as u64;
    while from < len && now - tick(cx, list, from) >= interval {
        from += 1;
    }
    Ok((list, from, len))
}

fn tick<'s>(cx: &Cx<'s>, list: Local<'s, JsArray>, i: u64) -> f64 {
    cx.dense_element(list, i)
        .and_then(|v| v.as_number())
        .unwrap_or(0.0)
}

/// Cuts the items before `from` off, when they are many. Gives the list and where its items start.
fn cut<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    (list, from, len): (Local<'s, JsArray>, u64, u64),
    (at_list, at_from): (Ra, Ra),
) -> JsResult<()> {
    if from == len || (from > CUT && from * 2 >= len) {
        let rest = cx.new_array();
        for i in from..len {
            let v = cx.dense_element(list, i).unwrap_or(Local::undefined());
            push(cx, rest, v)?;
        }
        d.put(cx, at_list, rest)?;
        return d.put(cx, at_from, Local::int32(0));
    }
    d.put(cx, at_from, Local::number(from as f64))
}

/// `hasCapacity(now)`: it starts a new window when the old one is over.
fn has_capacity<'s>(cx: &mut Cx<'s>, d: Data<'s>, now: f64) -> JsResult<bool> {
    let limit = num(cx, d, Ra::Limit);
    if is_on(cx, d, Ra::Strict) {
        let found = ticks(cx, d, now)?;
        cut(cx, d, found, (Ra::Ticks, Ra::TicksFrom))?;
        return Ok(((found.2 - found.1) as f64) < limit);
    }
    if is_window_over(cx, d, now) {
        d.put(cx, Ra::Count, Local::int32(0))?;
        d.put(cx, Ra::Start, Local::number(now))?;
    }
    Ok(num(cx, d, Ra::Count) < limit)
}

fn is_window_over<'s>(cx: &Cx<'s>, d: Data<'s>, now: f64) -> bool {
    d.item(cx, Ra::Start).is_undefined() || now - num(cx, d, Ra::Start) >= num(cx, d, Ra::Wait)
}

fn has_immediate<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let signal = d.item(cx, Ra::Signal);
    let (_, from, len) = pending(cx, d)?;
    if is_aborted(cx, signal)? || from != len || is_full(cx, d) {
        return Ok(Local::boolean(false));
    }
    let now = loop_now(cx)?;
    let limit = num(cx, d, Ra::Limit);
    let has = if is_on(cx, d, Ra::Strict) {
        let (_, from, len) = ticks(cx, d, now)?;
        ((len - from) as f64) < limit
    } else {
        is_window_over(cx, d, now) || num(cx, d, Ra::Count) < limit
    };
    Ok(Local::boolean(has))
}

fn is_full<'s>(cx: &Cx<'s>, d: Data<'s>) -> bool {
    num(cx, d, Ra::Active) >= num(cx, d, Ra::Concurrency)
}

fn reserve<'s>(cx: &mut Cx<'s>, d: Data<'s>, now: f64) -> JsResult<()> {
    if is_on(cx, d, Ra::Strict) {
        let (list, ..) = ticks(cx, d, now)?;
        return push(cx, list, Local::number(now));
    }
    let n = num(cx, d, Ra::Count) + 1.0;
    d.put(cx, Ra::Count, Local::number(n))
}

fn throttled<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    if let Some(e) = stopped(cx, d)? {
        return rejected(cx, e);
    }
    let now = loop_now(cx)?;
    let (queue, from, len) = pending(cx, d)?;
    let can = from == len && !is_full(cx, d) && has_capacity(cx, d, now)?;
    if !can && (is_on(cx, d, Ra::Drop) || (len - from) as f64 >= num(cx, d, Ra::MaxPending)) {
        let t = errors::throw_with(cx, Code::Throttled, &[]);
        let e = cx.catch_exception(t)?;
        let p = rejected(cx, e)?;
        if let Some(p) = p.as_object() {
            mark_handled(cx, p);
        }
        return Ok(p);
    }
    let promise = new_promise(cx);
    let list = arguments(cx, &args)?;
    if can {
        reserve(cx, d, now)?;
        throttle_call(cx, d, list, promise)?;
    } else {
        let pair = cx.new_record(&[promise.into(), list]);
        push(cx, queue, pair)?;
        schedule(cx, d)?;
    }
    Ok(promise.into())
}

fn throttle_call<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    list: Local<'s>,
    promise: Local<'s, JsObject>,
) -> JsResult<()> {
    let n = num(cx, d, Ra::Active) + 1.0;
    d.put(cx, Ra::Active, Local::number(n))?;
    let class = cx.intrinsic(IntrinsicId::Promise);
    let result = match apply(cx, d, list).and_then(|v| cx.promise_resolve(class, v)) {
        Ok(p) => p,
        Err(t) => {
            let e = cx.catch_exception(t)?;
            rejected(cx, e)?
        }
    };
    cx.resolve_pending(promise, result)?;
    let done = cx.new_builtin_closure(on_settled, "onSettled", 0, d.value());
    if let Some(p) = result.as_object() {
        cx.perform_promise_then(p, done, done, None);
    }
    Ok(())
}

fn on_settled<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let n = num(cx, d, Ra::Active) - 1.0;
    d.put(cx, Ra::Active, Local::number(n))?;
    drain(cx, d)?;
    Ok(Local::undefined())
}

fn throttle_end<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    d.put(cx, Ra::Timer, Local::undefined())?;
    drain(cx, d)?;
    Ok(Local::undefined())
}

/// Runs what waits, as far as the window and the limit of calls let it; then a timer, if something still waits.
fn drain<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<()> {
    loop {
        let signal = d.item(cx, Ra::Signal);
        if is_aborted(cx, signal)? {
            abort(cx, d)?;
            return Ok(());
        }
        let (list, from, len) = pending(cx, d)?;
        if from == len || is_full(cx, d) {
            return schedule(cx, d);
        }
        let now = loop_now(cx)?;
        if !has_capacity(cx, d, now)? {
            return schedule(cx, d);
        }
        let call = cx.dense_element(list, from).and_then(|v| v.as_array());
        cx.set_dense_item(list, from, Local::undefined());
        cut(cx, d, (list, from + 1, len), (Ra::Pending, Ra::From))?;
        reserve(cx, d, now)?;
        if let Some(call) = call
            && let Some(p) = cx.dense_element(call, 0).and_then(|v| v.as_object())
        {
            let list = cx.dense_element(call, 1).unwrap_or(Local::undefined());
            throttle_call(cx, d, list, p)?;
        }
    }
}

fn schedule<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<()> {
    let (_, from, len) = pending(cx, d)?;
    if !d.item(cx, Ra::Timer).is_undefined() || from == len || is_full(cx, d) {
        return Ok(());
    }
    let now = loop_now(cx)?;
    if has_capacity(cx, d, now)? {
        return drain(cx, d);
    }
    let start = if is_on(cx, d, Ra::Strict) {
        let (list, from, _) = ticks(cx, d, now)?;
        tick(cx, list, from)
    } else {
        num(cx, d, Ra::Start)
    };
    let delay = start + num(cx, d, Ra::Wait) - now;
    start_timer(cx, d, throttle_end, delay)
}
