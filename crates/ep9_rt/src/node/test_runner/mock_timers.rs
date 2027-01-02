//! `mock.timers`: timers and dates whose time only `tick` moves (node's
//! `lib/internal/test_runner/mock/mock_timers.js`; its queue is a port of `lib/internal/priority_queue.js`).
//!
//! ```text
//!  enable({ apis, now }) ─► globalThis, node:timers and node:timers/promises get the functions of this file
//!  setTimeout(f, 10) ─► the heap, by the time and the number
//!  tick(10) ─► now += 10, and each timer of the heap up to now runs
//!  reset() ─► the saved descriptors are back
//! ```

use ep9_vm::{
    Args, Cx, HostFn, HostKey, HostTable, IntrinsicId, JsKey, JsObject, JsResult, Local,
    ObjectClass, PropertyDescriptor, WellKnownSymbol,
};

use super::mock::{no_class, own, with_own};
use super::tree::{TIMEOUT_MAX, arg_value};
use super::{
    Data, Item, V, at, calls, data, func, invoke, length, none, object, promise, show, text_of,
};
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::node::errors::{self, Code, validate};

/// node's `SUPPORTED_APIS`.
const APIS: [&str; 6] = [
    "setTimeout",
    "setInterval",
    "setImmediate",
    "Date",
    "scheduler.wait",
    "AbortSignal.timeout",
];

/// The items of a `MockTimers`.
#[derive(Clone, Copy)]
#[repr(u8)]
enum M {
    On,
    Now,
    Next,
    /// The heap: a list with the first timer at 1, and how many it has.
    Heap,
    Size,
    /// What was there before: an object, a name and its descriptor, each time.
    Saved,
    /// The `Date` of before, and `scheduler.wait`.
    Date,
    Wait,
    Count,
}

/// The items of a timer.
#[derive(Clone, Copy)]
#[repr(u8)]
enum R {
    Id,
    RunAt,
    /// undefined: it runs once.
    Interval,
    /// Its place in the heap; undefined: it is not there.
    Place,
    Clock,
    /// The object that the program has.
    Timer,
    Count,
}

const TIMERS: &str = "MockTimers";
const TIMEOUT: &str = "Timeout";

fn table(t: &mut HostTable) {
    t.file("node:internal/test_runner/mock/mock_timers");
    t.class(TIMERS, 0, construct);
    t.method("tick", 0, tick_fn);
    t.method("enable", 0, enable);
    t.method("setTime", 0, set_time);
    t.method(HostKey::Symbol(WellKnownSymbol::DISPOSE), 0, dispose);
    t.method("reset", 0, reset_fn);
    t.method("runAll", 0, run_all);
}

fn timeout_table(t: &mut HostTable) {
    t.file("node:internal/test_runner/mock/mock_timers");
    t.class(TIMEOUT, 1, no_class);
    t.method("hasRef", 0, has_ref);
    t.method("ref", 0, itself);
    t.method("unref", 0, itself);
    t.method("refresh", 0, itself);
    t.method("close", 0, close);
    t.method(HostKey::Symbol(WellKnownSymbol::DISPOSE), 0, dispose_timer);
}

fn new_record<'s>(cx: &mut Cx<'s>) -> JsResult<Data<'s>> {
    let m = Data::new::<{ M::Count as usize }>(cx);
    for (place, n) in [(M::Now, 0), (M::Next, 1), (M::Size, 0)] {
        m.put(cx, place as u64, Local::int32(n))?;
    }
    let heap = cx.new_record(&[none()]);
    m.put(cx, M::Heap as u64, heap)?;
    Ok(m)
}

/// `new MockTimers()`.
pub(super) fn make_timers<'s>(cx: &mut Cx<'s>) -> JsResult<V<'s>> {
    let m = new_record(cx)?;
    Ok(with_own(cx, Item::MockTimers, table, m)?.into())
}

fn construct<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = super::new_base(cx, new_target)?;
    let m = new_record(cx)?;
    let id = data(cx)?.key(cx, Item::Ctx)?;
    cx.private_define(o, id, m.value());
    Ok(o.into())
}

fn number<'s>(cx: &Cx<'s>, m: Data<'s>, place: M) -> f64 {
    m.item(cx, place as u64).as_number().unwrap_or(0.0)
}

fn is_on<'s>(cx: &Cx<'s>, m: Data<'s>) -> bool {
    m.item(cx, M::On as u64).as_bool() == Some(true)
}

// ---- the heap ---------------------------------------------------------------------------------------------

/// The heap of a `MockTimers`: a list of the records of its timers, the first one at 1.
struct TimerHeap<'s> {
    m: Data<'s>,
    heap: Data<'s>,
    position: Local<'s, JsKey>,
}

/// The time and the number of a timer, by which they stand in the heap.
type Order = (f64, f64);

/// `compareTimersLists(a, b) < 0`.
fn is_before(a: Order, b: Order) -> bool {
    let by_time = a.0 - b.0;
    match by_time == 0.0 || by_time.is_nan() {
        true => a.1 < b.1,
        false => by_time < 0.0,
    }
}

impl<'s> TimerHeap<'s> {
    fn of(cx: &mut Cx<'s>, m: Data<'s>) -> JsResult<TimerHeap<'s>> {
        let Some(heap) = Data::from(m.item(cx, M::Heap as u64)) else {
            return Err(super::broken(cx));
        };
        let position = cx.key("priorityQueuePosition");
        Ok(TimerHeap { m, heap, position })
    }

    fn size(&self, cx: &Cx<'s>) -> usize {
        number(cx, self.m, M::Size) as usize
    }

    /// The record of the timer at `i`.
    fn at(&self, cx: &Cx<'s>, i: usize) -> Option<Data<'s>> {
        Data::from(self.heap.item(cx, i as u64))
    }

    fn order(&self, cx: &Cx<'s>, i: usize) -> Order {
        let n = |r: Option<Data<'s>>, place: R| {
            r.and_then(|r| r.item(cx, place as u64).as_number())
                .unwrap_or(f64::NAN)
        };
        let r = self.at(cx, i);
        (n(r, R::RunAt), n(r, R::Id))
    }

    fn put(&self, cx: &mut Cx<'s>, i: usize, r: Option<Data<'s>>) -> JsResult<()> {
        let Some(r) = r else {
            return self.heap.put(cx, i as u64, none());
        };
        let place = Local::number(i as f64);
        self.heap.put(cx, i as u64, r.value())?;
        r.put(cx, R::Place as u64, place)?;
        let timer = r.item(cx, R::Timer as u64);
        cx.put(timer, self.position, place)
    }

    /// node's `percolateUp`.
    fn up(&self, cx: &mut Cx<'s>, mut i: usize) -> JsResult<()> {
        let (item, order) = (self.at(cx, i), self.order(cx, i));
        while i > 1 && is_before(order, self.order(cx, i / 2)) {
            let above = self.at(cx, i / 2);
            self.put(cx, i, above)?;
            i /= 2;
        }
        self.put(cx, i, item)
    }

    /// node's `percolateDown`.
    fn down(&self, cx: &mut Cx<'s>, mut i: usize) -> JsResult<()> {
        let size = self.size(cx);
        let (item, order) = (self.at(cx, i), self.order(cx, i));
        while i <= size / 2 {
            let mut child = i * 2;
            let mut of_child = self.order(cx, child);
            if child < size {
                let next = self.order(cx, child + 1);
                if is_before(next, of_child) {
                    (child, of_child) = (child + 1, next);
                }
            }
            if !is_before(of_child, order) {
                break;
            }
            let below = self.at(cx, child);
            self.put(cx, i, below)?;
            i = child;
        }
        self.put(cx, i, item)
    }

    fn insert(&self, cx: &mut Cx<'s>, r: Data<'s>) -> JsResult<()> {
        let size = self.size(cx) + 1;
        self.m.put(cx, M::Size as u64, Local::number(size as f64))?;
        self.heap.put(cx, size as u64, r.value())?;
        self.up(cx, size)
    }

    fn remove(&self, cx: &mut Cx<'s>, i: usize) -> JsResult<()> {
        let size = self.size(cx);
        let last = self.at(cx, size);
        self.heap.put(cx, size as u64, none())?;
        self.m
            .put(cx, M::Size as u64, Local::number((size - 1) as f64))?;
        let Some(last) = last.filter(|_| i < size) else {
            return Ok(());
        };
        self.heap.put(cx, i as u64, last.value())?;
        match i > 1 && is_before(self.order(cx, i), self.order(cx, i / 2)) {
            true => self.up(cx, i),
            false => self.down(cx, i),
        }
    }
}

/// The record of a timer; `None` for another value.
fn timer_of<'s>(cx: &mut Cx<'s>, timer: V<'s>) -> JsResult<Option<Data<'s>>> {
    let id = data(cx)?.key(cx, Item::Clock)?;
    Ok(cx.private_get(timer, id).and_then(Data::from))
}

// ---- timers -----------------------------------------------------------------------------------------------

/// `#createTimer(isInterval, callback, delay, ...args)`. `clock`: the `MockTimers` object.
fn new_timer<'s>(
    cx: &mut Cx<'s>,
    clock: V<'s>,
    repeats: bool,
    callback: V<'s>,
    delay: V<'s>,
    args: V<'s>,
) -> JsResult<V<'s>> {
    let m = own(cx, clock, TIMERS)?;
    let mut ms = match delay.is_undefined() {
        true => f64::NAN,
        false => cx.to_number(delay)?,
    };
    let mut delay = delay;
    if ms > TIMEOUT_MAX {
        (ms, delay) = (1.0, Local::int32(1));
    }
    let id = m.item(cx, M::Next as u64);
    let next = id.as_number().unwrap_or(0.0) + 1.0;
    m.put(cx, M::Next as u64, Local::number(next))?;
    let now = number(cx, m, M::Now);
    let mut run_at = Local::number(now + ms);
    let every = Local::number(ms);
    if delay.is_string() {
        // (`now + delay` in node: one text behind the other)
        let text = format!("{}{}", show(cx, Local::number(now))?, show(cx, delay)?);
        run_at = calls::text(cx, &text)?;
        ms = cx.to_number(run_at)?;
    } else {
        ms += now;
    }
    let r = Data::new::<{ R::Count as usize }>(cx);
    r.put(cx, R::Id as u64, id)?;
    r.put(cx, R::RunAt as u64, Local::number(ms))?;
    r.put(cx, R::Clock as u64, clock)?;
    if repeats {
        r.put(cx, R::Interval as u64, every)?;
    }
    let values = [
        r.value(),
        id,
        callback,
        run_at,
        if repeats { delay } else { none() },
        args,
    ];
    let d = data(cx)?;
    if d.item(cx, Item::LikeTimer).is_undefined() {
        make_timer_class(cx, d)?;
    }
    let like = d.object(cx, Item::LikeTimer)?;
    let timer = match cx.new_object_from(like, &values) {
        Some(timer) => timer,
        None => slow_timer(cx, d, values)?,
    };
    r.put(cx, R::Timer as u64, timer)?;
    TimerHeap::of(cx, m)?.insert(cx, r)?;
    Ok(timer.into())
}

/// The own properties of a timer behind the private one.
const FIELDS: [&str; 5] = ["id", "callback", "runAt", "interval", "args"];

fn make_timer_class<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<()> {
    let class = cx.new_host_class(timeout_table, d.value(), None)?;
    d.put(cx, Item::MockTimeout, class)?;
    let proto = cx.get(class, "prototype")?;
    let Some(proto) = proto.as_object() else {
        return Err(super::broken(cx));
    };
    let mut fields = [(d.key(cx, Item::Clock)?, none()); FIELDS.len() + 1];
    for (field, name) in fields.iter_mut().skip(1).zip(FIELDS) {
        field.0 = cx.key(name);
    }
    let like = cx.new_template(proto, &fields);
    d.put(cx, Item::LikeTimer, like)
}

/// A timer when the model is no help (its prototype was changed).
#[cold]
fn slow_timer<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    [r, values @ ..]: [V<'s>; FIELDS.len() + 1],
) -> JsResult<Local<'s, JsObject>> {
    let class = d.item(cx, Item::MockTimeout);
    let proto = calls::read(cx, class, "prototype")?;
    let timer = cx.new_object_with_proto(proto);
    let private = d.key(cx, Item::Clock)?;
    cx.private_define(timer, private, r);
    for (name, v) in FIELDS.into_iter().zip(values) {
        calls::add(cx, timer, name, v)?;
    }
    Ok(timer)
}

/// `#clearTimer(timer)`.
fn clear_timer<'s>(cx: &mut Cx<'s>, clock: V<'s>, timer: V<'s>) -> JsResult<()> {
    let m = own(cx, clock, TIMERS)?;
    let Some(r) = timer_of(cx, timer)? else {
        return Ok(());
    };
    let place = r.item(cx, R::Place as u64).as_number();
    // (a timer of another clock has its place there)
    let clock_of = r.item(cx, R::Clock as u64);
    if let Some(i) = place.filter(|_| cx.is_strictly_equal(clock_of, clock)) {
        TimerHeap::of(cx, m)?.remove(cx, i as usize)?;
        for place in [R::Place, R::Interval] {
            r.put(cx, place as u64, none())?;
        }
        cx.put(timer, "priorityQueuePosition", none())?;
        cx.put(timer, "interval", none())?;
    }
    Ok(())
}

/// The arguments of a call from `from` on, as an Array.
fn rest<'s>(cx: &mut Cx<'s>, args: &Args<'s>, from: usize) -> JsResult<V<'s>> {
    let list = cx.new_array();
    for (i, v) in (0..).zip(args.rest(from).iter()) {
        cx.create_data_property_index_or_throw(list, i, v)?;
    }
    Ok(list.into())
}

fn set_timer<'s, const REPEATS: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let clock = cx.closure_data(args.callee());
    let more = rest(cx, &args, 2)?;
    new_timer(cx, clock, REPEATS, args.get(0), args.get(1), more)
}

fn set_immediate<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let clock = cx.closure_data(args.callee());
    let more = rest(cx, &args, 1)?;
    new_timer(cx, clock, false, args.get(0), Local::int32(-1), more)
}

fn clear<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let clock = cx.closure_data(args.callee());
    clear_timer(cx, clock, args.get(0))?;
    Ok(none())
}

fn has_ref<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(true))
}

fn itself<'s>(
    _cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(this)
}

fn close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(r) = timer_of(cx, this)? else {
        let text =
            "Cannot read private member #clear from an object whose class did not declare it";
        return Err(calls::type_error(cx, text));
    };
    let clock = r.item(cx, R::Clock as u64);
    clear_timer(cx, clock, this)?;
    Ok(this)
}

fn dispose_timer<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    close(cx, this, args, nt)?;
    Ok(none())
}

// ---- promises ---------------------------------------------------------------------------------------------

/// `#promisifyTimer(..)`: items 0 the clock, 1 the delay, 2 the result, 3 the options, 4 the timer, 5 the promise,
/// 6 the listener of the signal.
struct Promised;

/// `new AbortError(undefined, { cause: signal.reason })`.
fn abort_of<'s>(cx: &mut Cx<'s>, signal: V<'s>) -> JsResult<V<'s>> {
    let reason = calls::read(cx, signal, "reason")?;
    super::abort_error(cx, none(), Some(reason))
}

impl Flow for Promised {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        let (clock, options) = (s.get(cx, 0), s.get(cx, 3));
        if at == 0 {
            let p: V<'s> = promise(cx).into();
            s.set(cx, 5, p);
            let signal = match options.is_undefined_or_null() {
                true => none(),
                false => calls::read(cx, options, "signal")?,
            };
            if cx.to_boolean(signal) {
                validate::abort_signal(cx, signal, "options.signal".into())?;
                let aborted = calls::read(cx, signal, "aborted")?;
                if cx.to_boolean(aborted) {
                    let e = abort_of(cx, signal)?;
                    return Err(cx.throw(e));
                }
                let parts = cx.new_record(&[p, signal]);
                let f = func(cx, aborted_now, parts.into());
                let listener = super::call_of(cx, "node:events", "addAbortListener", &[signal, f])?;
                s.set(cx, 6, listener);
            }
            let f = func(cx, super::harness::settle, p);
            let no_args = cx.new_array().into();
            let delay = s.get(cx, 1);
            let timer = new_timer(cx, clock, false, f, delay, no_args)?;
            s.set(cx, 4, timer);
            return Ok(flow::wait(p, 1));
        }
        let listener = s.get(cx, 6);
        if listener.is_object() {
            let dispose = crate::node::inspect::sym_well_known(cx, "dispose")?;
            let f = cx.get_v(listener, dispose)?;
            calls::call(cx, f, listener, &[])?;
        }
        let timer = s.get(cx, 4);
        clear_timer(cx, clock, timer)?;
        got.value(cx)?;
        Ok(flow::done(s.get(cx, 2)))
    }
}

fn aborted_now<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = Data::of(cx, &args)?;
    let (p, signal) = (parts.item(cx, 0_u64), parts.item(cx, 1_u64));
    let e = abort_of(cx, signal)?;
    super::reject(cx, p, e)?;
    Ok(none())
}

fn promised<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    delay: V<'s>,
    result: V<'s>,
    options: V<'s>,
) -> JsResult<V<'s>> {
    let clock = cx.closure_data(args.callee());
    let items = [clock, delay, result, options, none(), none(), none()];
    Ok(flow::start::<Promised>(cx, (args.callee(), none()), &items)?.into())
}

fn promised_timeout<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    promised(cx, &args, args.get(0), args.get(1), args.get(2))
}

fn promised_immediate<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    promised(cx, &args, Local::int32(-1), args.get(0), args.get(1))
}

fn promised_wait<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    promised(cx, &args, args.get(0), none(), args.get(1))
}

// ---- AbortSignal.timeout ----------------------------------------------------------------------------------

fn signal_timeout<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let clock = cx.closure_data(args.callee());
    validate::integer(cx, args.get(0), "delay".into(), validate::UINT32)?;
    let class = super::item(cx, Item::AbortController)?;
    let controller = calls::construct(cx, class, &[])?;
    let f = func(cx, abort_controller, controller);
    let no_args = cx.new_array().into();
    new_timer(cx, clock, false, f, args.get(0), no_args)?;
    calls::read(cx, controller, "signal")
}

fn abort_controller<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let controller = cx.closure_data(args.callee());
    invoke(cx, controller, "abort", &[])
}

// ---- Date -------------------------------------------------------------------------------------------------

/// `MockDate(..)`; the closure data is the `MockTimers` object.
fn mock_date<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let m = own(cx, cx.closure_data(args.callee()), TIMERS)?;
    let class = m.item(cx, M::Date as u64);
    let now = m.item(cx, M::Now as u64);
    if new_target.is_undefined() {
        let date = calls::construct(cx, class, &[now])?;
        let proto = cx.intrinsic(IntrinsicId::DatePrototype);
        let f = cx.get(proto, "toString")?;
        return calls::call(cx, f, date, &[]);
    }
    let given: [V<'s>; 7] = std::array::from_fn(|i| args.get(i));
    match args.len() {
        0 => calls::construct(cx, class, &[now]),
        n => calls::construct(cx, class, given.get(..n.min(7)).unwrap_or(&given)),
    }
}

fn date_now<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // (its data is the record itself: a program asks for the time often)
    let m = Data::of(cx, &args)?;
    Ok(m.item(cx, M::Now as u64))
}

fn date_text<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let m = own(cx, cx.closure_data(args.callee()), TIMERS)?;
    let class = m.item(cx, M::Date as u64);
    let proto = cx.intrinsic(IntrinsicId::FunctionPrototype);
    let f = cx.get(proto, "toString")?;
    calls::call(cx, f, class, &[])
}

fn date_table(t: &mut HostTable) {
    t.method("MockDate", 7, mock_date).constructs();
}

/// `#createDate()`.
fn new_date<'s>(cx: &mut Cx<'s>, clock: V<'s>, native: V<'s>) -> JsResult<V<'s>> {
    let is_mock = calls::read(cx, native, "isMock")?;
    if cx.to_boolean(is_mock) {
        let text = "Date is already being mocked!";
        return Err(errors::throw_with(cx, Code::InvalidState, &[text]));
    }
    let holder = cx.new_object();
    cx.define_host_members(holder, date_table, clock)?;
    let f = cx.get(holder, "MockDate")?;
    let (Some(date), Some(native)) = (f.as_object(), native.as_object()) else {
        return Err(super::broken(cx));
    };
    let keys = cx.own_property_keys(native)?;
    for i in 0..length(cx, keys.into()) {
        let key = at(cx, keys.into(), i)?;
        if super::is_text(cx, key, "prototype")? {
            continue;
        }
        let key = cx.to_property_key(key)?;
        if let Some(own) = cx.get_own_property(native, key)? {
            calls::define(cx, date, key, own)?;
        }
    }
    let proto = cx.get(native, "prototype")?;
    let own = PropertyDescriptor::data(proto, true, false, false);
    calls::define(cx, date, "prototype", own)?;
    let record = super::mock::own(cx, clock, TIMERS)?.value();
    for (name, f, of) in [
        ("now", date_now as HostFn, record),
        ("toString", date_text, clock),
    ] {
        let f = calls::closure(cx, f, name, 0, of);
        cx.set(date, name, f, true)?;
    }
    let d = data(cx)?;
    if d.item(cx, Item::DateMock).is_undefined() {
        let text = cx.new_string("MockTimers")?;
        let symbol = cx.new_symbol(text)?;
        d.put(cx, Item::DateMock, symbol)?;
    }
    let symbol = d.key(cx, Item::DateMock)?;
    calls::define(
        cx,
        date,
        symbol,
        PropertyDescriptor::data(clock, false, false, false),
    )?;
    let yes = PropertyDescriptor::data(Local::boolean(true), false, true, false);
    calls::define(cx, date, "isMock", yes)?;
    Ok(f)
}

// ---- enable, reset ----------------------------------------------------------------------------------------

/// Keeps the descriptor of `o[name]`, and puts `f` there.
fn replace<'s>(cx: &mut Cx<'s>, m: Data<'s>, o: V<'s>, name: &str, f: V<'s>) -> JsResult<()> {
    let Some(target) = o.as_object() else {
        return Ok(());
    };
    let old = cx.get_own_property(target, name)?;
    let old = cx.from_property_descriptor(old)?;
    let key = calls::text(cx, name)?;
    let saved = m.item(cx, M::Saved as u64);
    let row = cx.new_record(&[o, key, old]);
    super::push(cx, saved, row.into())?;
    cx.set(target, name, f, true)?;
    Ok(())
}

fn replace_all<'s>(cx: &mut Cx<'s>, clock: V<'s>, api: &str) -> JsResult<()> {
    let m = own(cx, clock, TIMERS)?;
    let global: V<'s> = cx.global().into();
    let timers = super::module(cx, "node:timers")?;
    let (set, stop, promised): (HostFn, &str, HostFn) = match api {
        "setTimeout" => (set_timer::<false>, "clearTimeout", promised_timeout),
        "setInterval" => (set_timer::<true>, "clearInterval", promised_timeout),
        "setImmediate" => (set_immediate, "clearImmediate", promised_immediate),
        "Date" => {
            let native = calls::read(cx, global, "Date")?;
            m.put(cx, M::Date as u64, native)?;
            let date = new_date(cx, clock, native)?;
            return replace(cx, m, global, "Date", date);
        }
        "AbortSignal.timeout" => {
            let class = super::item(cx, Item::AbortSignal)?;
            let f = calls::closure(cx, signal_timeout, "timeout", 1, clock);
            replace(cx, m, class, "timeout", f)?;
            return match class.as_object() {
                Some(class) => {
                    let own = PropertyDescriptor::data(f, true, false, true);
                    calls::define(cx, class, "timeout", own)
                }
                None => Ok(()),
            };
        }
        _ => {
            let promises = super::module(cx, "node:timers/promises")?;
            let scheduler = calls::read(cx, promises, "scheduler")?;
            let old = calls::read(cx, scheduler, "wait")?;
            m.put(cx, M::Wait as u64, old)?;
            let f = calls::closure(cx, promised_wait, "", 2, clock);
            return match scheduler.as_object() {
                Some(scheduler) => cx.set(scheduler, "wait", f, true).map(drop),
                None => Ok(()),
            };
        }
    };
    let set = calls::closure(cx, set, "", 2, clock);
    let clear = calls::closure(cx, clear, "", 1, clock);
    for o in [global, timers] {
        replace(cx, m, o, api, set)?;
        replace(cx, m, o, stop, clear)?;
    }
    let promises = super::module(cx, "node:timers/promises")?;
    let f = match api {
        "setInterval" => {
            let k = super::keep(cx)?;
            let noop = calls::closure(cx, has_ref, "", 0, none());
            crate::node::timers_promises::mocked_interval(cx, k, [set, clear, noop])?
        }
        _ => calls::closure(cx, promised, "", 3, clock),
    };
    replace(cx, m, promises, api, f)
}

/// `#toggleEnableTimers(false)`.
fn put_back<'s>(cx: &mut Cx<'s>, m: Data<'s>) -> JsResult<()> {
    let saved = m.item(cx, M::Saved as u64);
    for i in 0..length(cx, saved) {
        let row = at(cx, saved, i)?;
        let (o, name, old) = (at(cx, row, 0)?, at(cx, row, 1)?, at(cx, row, 2)?);
        let Some(o) = o.as_object() else {
            continue;
        };
        let name = show(cx, name)?;
        match old.is_undefined() {
            true => drop(cx.delete(o, name.as_str())?),
            false => {
                let old = cx.to_property_descriptor(old)?;
                calls::define(cx, o, name.as_str(), old)?;
            }
        }
    }
    let wait = m.item(cx, M::Wait as u64);
    if !wait.is_undefined() {
        let promises = super::module(cx, "node:timers/promises")?;
        let scheduler = calls::read(cx, promises, "scheduler")?;
        if let Some(scheduler) = scheduler.as_object() {
            cx.set(scheduler, "wait", wait, true)?;
        }
        m.put(cx, M::Wait as u64, none())?;
    }
    m.put(cx, M::Saved as u64, none())
}

/// node's `#assertTimeArg`, with the argument order that it has.
fn check_time<'s>(cx: &mut Cx<'s>, time: V<'s>) -> JsResult<f64> {
    let is_big = cx.is_bigint(time);
    let n = match is_big {
        true => show(cx, time)?.parse().unwrap_or(0.0),
        false => cx.to_number(time)?,
    };
    if is_big && n >= 0.0 {
        let text = "Cannot mix BigInt and other types, use explicit conversions";
        return Err(calls::type_error(cx, text));
    }
    if n < 0.0 {
        let v = calls::text(cx, "positive integer")?;
        let time = show(cx, time)?;
        return Err(arg_value(cx, "time", v, &time));
    }
    Ok(n)
}

fn check_on<'s>(cx: &mut Cx<'s>, m: Data<'s>) -> JsResult<()> {
    if is_on(cx, m) {
        return Ok(());
    }
    let text = "You should enable MockTimers first by calling the .enable function";
    Err(errors::throw_with(cx, Code::InvalidState, &[text]))
}

fn enable<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let m = own(cx, this, TIMERS)?;
    let options = object(cx, &[])?;
    if let Some(given) = args.get(0).as_object() {
        crate::node::inspect::copy_data_properties(cx, options, given)?;
    }
    let options = options.into();
    if is_on(cx, m) {
        let text = "MockTimers is already enabled!";
        return Err(errors::throw_with(cx, Code::InvalidState, &[text]));
    }
    let mut now = calls::read(cx, options, "now")?;
    if now.as_number().is_some_and(f64::is_nan) {
        let why = "epoch must be a positive integer received NaN";
        return Err(arg_value(cx, "now", now, why));
    }
    if !cx.to_boolean(now) {
        now = Local::int32(0);
    }
    let apis = calls::read(cx, options, "apis")?;
    let mut names: Vec<String> = Vec::new();
    if cx.to_boolean(apis) {
        validate::array(cx, apis, "options.apis".into())?;
        let n = length(cx, apis);
        for i in 0..n {
            let api = at(cx, apis, i)?;
            validate::string(cx, api, (&*format!("options.apis[{i}]")).into())?;
        }
        for i in 0..n {
            let api = at(cx, apis, i)?;
            let name = text_of(cx, api)?.unwrap_or_default();
            if !APIS.contains(&name.as_str()) {
                let why = format!("option {name} is not supported");
                return Err(arg_value(cx, "options.apis", api, &why));
            }
            names.push(name);
        }
    } else {
        names.extend(APIS.map(str::to_owned));
    }
    let is_date = now
        .as_object()
        .is_some_and(|o| cx.object_class(o) == Some(ObjectClass::Date));
    let time = match is_date {
        true => {
            let proto = cx.intrinsic(IntrinsicId::DatePrototype);
            let f = cx.get(proto, "getTime")?;
            calls::call(cx, f, now, &[])?
        }
        false => {
            validate::number(cx, now, "initialTime".into(), None, None)?;
            check_time(cx, now)?;
            now
        }
    };
    m.put(cx, M::Now as u64, time)?;
    let saved = cx.new_record(&[]);
    m.put(cx, M::Saved as u64, saved)?;
    for name in &names {
        replace_all(cx, this, name)?;
    }
    m.put(cx, M::On as u64, Local::boolean(true))?;
    Ok(none())
}

fn tick_fn<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let m = own(cx, this, TIMERS)?;
    let time = match args.get(0).is_undefined() {
        true => Local::int32(1),
        false => args.get(0),
    };
    check_on(cx, m)?;
    let n = check_time(cx, time)?;
    tick(cx, m, n)?;
    Ok(none())
}

fn tick<'s>(cx: &mut Cx<'s>, m: Data<'s>, time: f64) -> JsResult<()> {
    let now = number(cx, m, M::Now) + time;
    m.put(cx, M::Now as u64, Local::number(now))?;
    loop {
        cx.poll_interrupt()?;
        // (a callback can reset the clock: it has another heap then)
        let Some(r) = TimerHeap::of(cx, m)?.at(cx, 1) else {
            return Ok(());
        };
        let run_at = r.item(cx, R::RunAt as u64).as_number().unwrap_or(0.0);
        // (the clock can move in a callback)
        if run_at > number(cx, m, M::Now) {
            return Ok(());
        }
        let timer = r.item(cx, R::Timer as u64);
        let f = calls::read(cx, timer, "callback")?;
        let list = calls::read(cx, timer, "args")?;
        match length(cx, list) {
            0 => drop(calls::call(cx, f, none(), &[])?),
            n => {
                let mut given = cx.args_builder();
                for i in 0..n {
                    let v = at(cx, list, i)?;
                    given.push(cx, v)?;
                }
                cx.call_built(f, none(), given)?;
            }
        }
        // (a callback can clear its own timer)
        let queue = TimerHeap::of(cx, m)?;
        if queue
            .at(cx, 1)
            .is_some_and(|first| first.value().is_same_bits(&r.value()))
        {
            queue.remove(cx, 1)?;
            r.put(cx, R::Place as u64, none())?;
            cx.put(timer, queue.position, none())?;
        }
        if let Some(ms) = r.item(cx, R::Interval as u64).as_number() {
            let next = Local::number(run_at + ms);
            r.put(cx, R::RunAt as u64, next)?;
            cx.put(timer, "runAt", next)?;
            queue.insert(cx, r)?;
        }
    }
}

fn set_time<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let m = own(cx, this, TIMERS)?;
    let time = match args.get(0).is_undefined() {
        true => Local::int32(0),
        false => args.get(0),
    };
    validate::number(cx, time, "time".into(), None, None)?;
    check_time(cx, time)?;
    check_on(cx, m)?;
    m.put(cx, M::Now as u64, time)?;
    Ok(none())
}

fn dispose<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    invoke(cx, this, "reset", &[])?;
    Ok(none())
}

fn reset_fn<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let m = own(cx, this, TIMERS)?;
    if !is_on(cx, m) {
        return Ok(none());
    }
    put_back(cx, m)?;
    m.put(cx, M::On as u64, none())?;
    m.put(cx, M::Now as u64, Local::int32(0))?;
    // (the timers keep their places, as in node: a clear of one of them later does nothing here)
    let queue = TimerHeap::of(cx, m)?;
    for i in 1..=queue.size(cx) {
        if let Some(r) = queue.at(cx, i) {
            r.put(cx, R::Place as u64, none())?;
        }
    }
    let heap = cx.new_record(&[none()]);
    m.put(cx, M::Heap as u64, heap)?;
    m.put(cx, M::Size as u64, Local::int32(0))?;
    Ok(none())
}

fn run_all<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let m = own(cx, this, TIMERS)?;
    check_on(cx, m)?;
    // (node's `peekBottom`: the last one of the heap, which is not always the latest)
    let queue = TimerHeap::of(cx, m)?;
    let size = queue.size(cx);
    if let Some(last) = queue.at(cx, size).filter(|_| size > 0) {
        let run_at = last.item(cx, R::RunAt as u64).as_number().unwrap_or(0.0);
        let time = Local::number(run_at - number(cx, m, M::Now));
        invoke(cx, this, "tick", &[time])?;
    }
    Ok(none())
}
