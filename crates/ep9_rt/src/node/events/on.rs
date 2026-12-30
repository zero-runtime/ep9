//! `events.on(emitter, name, options)`: an async iterator over the events `name`.
//!
//! ```text
//!  event  ─► a next() waits? its promise gets the arguments : they wait in EVENTS   (pause above HIGH)
//!  next() ─► EVENTS has one? it, at once (resume below LOW) : the error : done : a promise in WAITS
//!  'error', the abort signal, return(), an event of `close` ─► the listeners go, each promise in WAITS is done
//! ```
//!
//! The iterator is a plain object with 5 properties of its own, as node's. Its functions share one record
//! ([`At`]), so all of the state is JS values of the heap.

use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, HostKey, HostTable, HostTableFn, IntrinsicId, JsArray, JsObject,
    JsResult, Local, PropAttrs, WellKnownSymbol,
};

use super::data::{Data, Item};
use super::emitter::{call, invoke, new_this, old_closure, read, to_compare};
use super::errors;
use super::statics::{
    array_of, listen, new_promise, signal_option, state_item, state_of, unlisten, unwatch_signal,
    watch_signal,
};

/// The items of the record of an iterator. The first one is the key of `[kWatermarkData]`, for the table.
#[derive(Clone, Copy)]
#[repr(u8)]
enum At {
    Watermark,
    Data,
    Emitter,
    /// The lists of [`push`] and [`shift`], each with the index of its first item.
    Events,
    EventsFrom,
    Waits,
    WaitsFrom,
    Size,
    High,
    Low,
    Paused,
    /// `null`, or the error for the next `next()`.
    Error,
    Finished,
    /// [emitter, name, listener] for each listener.
    Listeners,
    Signal,
    /// The listener of the signal: undefined if it has none, null up to the end of [`on_body`].
    OnAbort,
}

const ITEMS: usize = At::OnAbort as usize + 1;

/// The record.
#[derive(Clone, Copy)]
struct OnState<'s>(Local<'s, JsArray>);

impl<'s> OnState<'s> {
    fn of(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<OnState<'s>> {
        state_of(cx, args).map(OnState)
    }

    fn get(self, cx: &Cx<'s>, i: At) -> Local<'s> {
        state_item(cx, self.0, i as u64)
    }

    #[inline(never)]
    fn put(self, cx: &mut Cx<'s>, i: At, v: Local<'s>) {
        let stored = cx.set_dense_item(self.0, i as u64, v);
        debug_assert!(stored, "an item of the record of an iterator");
    }

    fn data(self, cx: &mut Cx<'s>) -> JsResult<Data<'s>> {
        let data = self.get(cx, At::Data);
        Data::from(cx, data)
    }

    fn is(self, cx: &Cx<'s>, i: At) -> bool {
        self.get(cx, i).as_bool() == Some(true)
    }

    fn number(self, cx: &Cx<'s>, i: At) -> f64 {
        self.get(cx, i).as_number().unwrap_or(0.0)
    }
}

// ---- the queues ------------------------------------------------------------------------------------------------------

/// After so many taken items a list moves its rest to the front, if the rest is no longer than they are: so
/// a push and a shift take the same time for each length.
const MOST_TAKEN: u64 = 1024;

/// Appends `v` to the list `list`.
#[inline(never)]
fn push<'s>(cx: &mut Cx<'s>, state: OnState<'s>, list: At, v: Local<'s>) -> JsResult<()> {
    let Some(items) = state.get(cx, list).as_array() else {
        return Ok(());
    };
    let n = cx.array_length(items).unwrap_or(0);
    cx.create_data_property_index_or_throw(items, n, v)
}

/// Takes the first item of the list `list`; `from` is the place of its index.
#[inline(never)]
fn shift<'s>(
    cx: &mut Cx<'s>,
    state: OnState<'s>,
    list: At,
    from: At,
) -> JsResult<Option<Local<'s>>> {
    let Some(items) = state.get(cx, list).as_array() else {
        return Ok(None);
    };
    let (first, n) = (
        state.number(cx, from) as u64,
        cx.array_length(items).unwrap_or(0),
    );
    if first >= n {
        return Ok(None);
    }
    let v = cx.dense_element(items, first).unwrap_or(Local::undefined());
    cx.set_dense_item(items, first, Local::undefined());
    let first = first + 1;
    if first == n {
        let empty = cx.new_array();
        state.put(cx, list, empty.into());
        state.put(cx, from, Local::int32(0));
    } else if first >= MOST_TAKEN && first >= n - first {
        let rest = cx.new_array();
        for i in first..n {
            cx.poll_interrupt()?;
            let v = cx.dense_element(items, i).unwrap_or(Local::undefined());
            cx.create_data_property_index_or_throw(rest, i - first, v)?;
        }
        state.put(cx, list, rest.into());
        state.put(cx, from, Local::int32(0));
    } else {
        state.put(cx, from, Local::number(first as f64));
    }
    Ok(Some(v))
}

// ---- on ----------------------------------------------------------------------------------------------------------------

/// The option `options[a] ?? options[b] ?? otherwise`, a whole number of at least 1.
#[inline(never)]
fn mark<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    options: Local<'s>,
    [a, b]: [&'static str; 2],
    otherwise: f64,
) -> JsResult<Local<'s>> {
    let mut v = Local::undefined();
    for name in [a, b] {
        if v.is_undefined_or_null() && !options.is_undefined() {
            v = read(cx, options, name)?;
        }
    }
    if v.is_undefined_or_null() {
        return Ok(Local::number(otherwise));
    }
    errors::check_mark(cx, d, v, &format!("options.{a}"))?;
    Ok(v)
}

pub(super) fn on_body<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    _this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let (emitter, event, options) = (args.get(0), args.get(1), args.get(2));
    let signal = signal_option(cx, d, options)?;
    let high = ["highWaterMark", "highWatermark"];
    let high = mark(cx, d, options, high, 9_007_199_254_740_991.0)?;
    let low = mark(cx, d, options, ["lowWaterMark", "lowWatermark"], 1.0)?;

    let state = OnState(cx.new_record(&[Local::undefined(); ITEMS]));
    state.put(cx, At::Watermark, d.item(cx, Item::Watermark));
    state.put(cx, At::Data, d.value());
    state.put(cx, At::Emitter, emitter);
    for (list, from) in [(At::Events, At::EventsFrom), (At::Waits, At::WaitsFrom)] {
        let empty = cx.new_array();
        state.put(cx, list, empty.into());
        state.put(cx, from, Local::int32(0));
    }
    state.put(cx, At::Size, Local::int32(0));
    state.put(cx, At::High, high);
    state.put(cx, At::Low, low);
    state.put(cx, At::Paused, Local::boolean(false));
    state.put(cx, At::Error, Local::null());
    state.put(cx, At::Finished, Local::boolean(false));
    state.put(cx, At::Signal, signal);
    state.put(cx, At::OnAbort, Local::null());
    let listeners = cx.new_array();
    state.put(cx, At::Listeners, listeners.into());

    let above = cx.intrinsic(IntrinsicId::AsyncIteratorPrototype);
    let iterator = cx.new_object_with_proto(above);
    cx.define_host_members(iterator, iterator_members, state.0)?;
    let marks = cx.new_object();
    cx.define_host_members(marks, mark_members, state.0)?;
    let key = d.key(cx, Item::Watermark)?;
    cx.create_data_property_or_throw(iterator, key, marks)?;

    // An internal caller asks for the first argument in place of the list of them.
    let first = match options.is_undefined() {
        true => Local::undefined(),
        false => {
            let key = d.key(cx, Item::FirstParam)?;
            cx.get_v(options, key)?
        }
    };
    let handler: HostTableFn = match cx.to_boolean(first) {
        true => |t| listener(t, "eventHandler", 1, event_value),
        false => |t| listener(t, "", 0, event_list),
    };
    let handler = old_closure(cx, handler, state.0)?;
    add(cx, d, state, (emitter, event, handler))?;
    let error = d.item(cx, Item::KeyError);
    if !cx.is_strictly_equal(event, error) && read(cx, emitter, "on")?.is_callable() {
        let table: HostTableFn = |t| listener(t, "errorHandler", 1, error_event);
        let handler = old_closure(cx, table, state.0)?;
        add(cx, d, state, (emitter, error, handler))?;
    }
    close_events(cx, d, state, options, emitter)?;
    let mut watched = Local::undefined();
    if cx.to_boolean(signal) {
        let table: HostTableFn = |t| listener(t, "abortListener", 0, aborted);
        let on_abort = old_closure(cx, table, state.0)?;
        if watch_signal(cx, d, signal, on_abort)? {
            watched = on_abort;
        }
    }
    state.put(cx, At::OnAbort, watched);
    Ok(iterator.into())
}

/// The table of one listener. Each is a `function` in node, and the emitter of a program gets it.
fn listener(t: &mut HostTable, name: &'static str, length: u32, f: HostFn) {
    t.file(super::FILE);
    t.method("f", length, f).named(name).constructs();
}

/// A listener for each name of the option `close`.
fn close_events<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    state: OnState<'s>,
    options: Local<'s>,
    emitter: Local<'s>,
) -> JsResult<()> {
    if options.is_undefined() {
        return Ok(());
    }
    let events = read(cx, options, "close")?;
    if events.is_undefined_or_null() {
        return Ok(());
    }
    let n = read(cx, events, "length")?;
    if !cx.to_boolean(n) {
        return Ok(());
    }
    let table: HostTableFn = |t| listener(t, "closeHandler", 0, closed);
    let handler = old_closure(cx, table, state.0)?;
    let mut i = 0.0;
    loop {
        let n = read(cx, events, "length")?;
        let more = i < to_compare(cx, n)?;
        if !more {
            return Ok(());
        }
        // (a program can give any length: `worker.terminate()` must end this loop too)
        cx.poll_interrupt()?;
        let key = cx.to_property_key(Local::number(i))?;
        let event = cx.get_v(events, key)?;
        add(cx, d, state, (emitter, event, handler))?;
        i += 1.0;
    }
}

/// node's `addEventListener` of `listenersController`.
#[inline(never)]
fn add<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    state: OnState<'s>,
    (emitter, event, handler): (Local<'s>, Local<'s>, Local<'s>),
) -> JsResult<()> {
    listen(cx, d, emitter, (event, handler), false)?;
    let one = cx.new_record(&[emitter, event, handler]);
    push(cx, state, At::Listeners, one.into())
}

/// The members of the iterator, in node's order; `[kWatermarkData]` comes after them.
fn iterator_members(t: &mut HostTable) {
    t.file(super::FILE);
    t.method("next", 0, next).attrs(PropAttrs::ALL);
    t.method("return", 0, return_).attrs(PropAttrs::ALL);
    t.method("throw", 1, throw).attrs(PropAttrs::ALL);
    t.method(HostKey::Symbol(WellKnownSymbol::ASYNC_ITERATOR), 0, this_)
        .attrs(PropAttrs::ALL);
}

/// The members of `[kWatermarkData]`.
fn mark_members(t: &mut HostTable) {
    t.file(super::FILE);
    t.getter("size", |cx, _, args, _| mark_of(cx, args, At::Size))
        .enumerable();
    t.getter("low", |cx, _, args, _| mark_of(cx, args, At::Low))
        .enumerable();
    t.getter("high", |cx, _, args, _| mark_of(cx, args, At::High))
        .enumerable();
    t.getter("isPaused", |cx, _, args, _| mark_of(cx, args, At::Paused))
        .enumerable();
}

fn mark_of<'s>(cx: &mut Cx<'s>, args: Args<'s>, i: At) -> JsResult<Local<'s>> {
    let state = OnState::of(cx, &args)?;
    Ok(state.get(cx, i))
}

fn this_<'s>(
    _cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(this)
}

/// `Promise.resolve({ value, done })`.
#[inline(never)]
fn resolved<'s>(cx: &mut Cx<'s>, value: Local<'s>, done: bool) -> JsResult<Local<'s>> {
    let result = cx.create_iterator_result(value, done);
    let class: Local<'s, JsObject> = cx.intrinsic(IntrinsicId::Promise);
    cx.promise_resolve(class, result)
}

fn next<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = OnState::of(cx, &args)?;
    // The events that nobody took come first.
    let size = state.number(cx, At::Size);
    if size > 0.0 {
        let value = shift(cx, state, At::Events, At::EventsFrom)?.unwrap_or(Local::null());
        state.put(cx, At::Size, Local::number(size - 1.0));
        if state.is(cx, At::Paused) && size - 1.0 < state.number(cx, At::Low) {
            let emitter = state.get(cx, At::Emitter);
            let key = cx.key("resume");
            invoke(cx, emitter, key, "emitter.resume", &[])?;
            state.put(cx, At::Paused, Local::boolean(false));
        }
        return resolved(cx, value, false);
    }
    // Then the error, once: no listener is left after an 'error'.
    let error = state.get(cx, At::Error);
    if cx.to_boolean(error) {
        let class: Local<'s, JsObject> = cx.intrinsic(IntrinsicId::Promise);
        let p = cx.promise_reject(class, error)?;
        state.put(cx, At::Error, Local::null());
        return Ok(p);
    }
    if state.is(cx, At::Finished) {
        return close(cx, state);
    }
    let promise = new_promise(cx)?;
    let wait = cx.new_record(&[promise.resolve, promise.reject]);
    push(cx, state, At::Waits, wait.into())?;
    Ok(promise.promise.into())
}

fn return_<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = OnState::of(cx, &args)?;
    close(cx, state)
}

fn throw<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = OnState::of(cx, &args)?;
    let e = args.get(0);
    if !cx.to_boolean(e) || !errors::is_error(cx, e)? {
        let name = "EventEmitter.AsyncIterator";
        return Err(errors::arg_type(cx, name, &["Error"], e));
    }
    fail(cx, state, e)?;
    Ok(Local::undefined())
}

/// The first promise that waits gets `v`: `how` is 0 for resolve and 1 for reject. False if none waits.
#[inline(never)]
fn settle_first<'s>(cx: &mut Cx<'s>, state: OnState<'s>, how: u64, v: Local<'s>) -> JsResult<bool> {
    let Some(wait) = shift(cx, state, At::Waits, At::WaitsFrom)? else {
        return Ok(false);
    };
    if let Some(wait) = wait.as_array() {
        let f = state_item(cx, wait, how);
        call(cx, f, &[v])?;
    }
    Ok(true)
}

/// True if a `next()` waits.
fn waits<'s>(cx: &Cx<'s>, state: OnState<'s>) -> bool {
    let n = cx.array_length(state.get(cx, At::Waits)).unwrap_or(0);
    state.number(cx, At::WaitsFrom) < n as f64
}

/// node's `eventHandler(value)`.
#[inline(never)]
fn came<'s>(cx: &mut Cx<'s>, state: OnState<'s>, value: Local<'s>) -> JsResult<Local<'s>> {
    if waits(cx, state) {
        let result = cx.create_iterator_result(value, false);
        settle_first(cx, state, 0, result.into())?;
        return Ok(Local::undefined());
    }
    let size = state.number(cx, At::Size) + 1.0;
    state.put(cx, At::Size, Local::number(size));
    if !state.is(cx, At::Paused) && size > state.number(cx, At::High) {
        state.put(cx, At::Paused, Local::boolean(true));
        let emitter = state.get(cx, At::Emitter);
        let key = cx.key("pause");
        invoke(cx, emitter, key, "emitter.pause", &[])?;
    }
    push(cx, state, At::Events, value)?;
    Ok(Local::undefined())
}

/// Listeners with the steps of a body. node writes them as `function name() {}`: `new` runs one too, and its result is
/// the new object if the body gives none.
macro_rules! listeners {
    ($($(#[$doc:meta])* $name:ident = $body:path;)*) => {$(
        $(#[$doc])*
        fn $name<'s>(
            cx: &mut Cx<'s>,
            _this: Local<'s>,
            args: Args<'s>,
            new_target: Local<'s>,
        ) -> JsResult<Local<'s>> {
            run_listener(cx, args, new_target, $body)
        }
    )*};
}

#[inline(never)]
fn run_listener<'s>(
    cx: &mut Cx<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
    body: fn(&mut Cx<'s>, OnState<'s>, Args<'s>) -> JsResult<Local<'s>>,
) -> JsResult<Local<'s>> {
    let state = OnState::of(cx, &args)?;
    let Some(new_target) = new_target.as_object() else {
        return body(cx, state, args);
    };
    let this = new_this(cx, new_target)?;
    let r = body(cx, state, args)?;
    Ok(if r.is_object() { r } else { this })
}

listeners! {
    /// The listener of the event: its arguments are one value.
    event_list = event_list_body;
    /// The same for the first argument alone.
    event_value = event_value_body;
    error_event = error_body;
    /// The listener of the signal.
    aborted = aborted_body;
    /// The listener of the events of the option `close`.
    closed = closed_body;
}

fn event_list_body<'s>(cx: &mut Cx<'s>, state: OnState<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let list = array_of(cx, args.rest(0))?;
    came(cx, state, list)
}

fn event_value_body<'s>(
    cx: &mut Cx<'s>,
    state: OnState<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    came(cx, state, args.get(0))
}

/// node's `errorHandler(err)`.
#[inline(never)]
fn fail<'s>(cx: &mut Cx<'s>, state: OnState<'s>, e: Local<'s>) -> JsResult<()> {
    if !settle_first(cx, state, 1, e)? {
        state.put(cx, At::Error, e);
    }
    close(cx, state).map(|_| ())
}

fn error_body<'s>(cx: &mut Cx<'s>, state: OnState<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    fail(cx, state, args.get(0))?;
    Ok(Local::undefined())
}

fn aborted_body<'s>(cx: &mut Cx<'s>, state: OnState<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    let d = state.data(cx)?;
    let signal = state.get(cx, At::Signal);
    let reason = read(cx, signal, "reason")?;
    let e = errors::abort_error(cx, d, reason)?;
    fail(cx, state, e)?;
    Ok(Local::undefined())
}

fn closed_body<'s>(cx: &mut Cx<'s>, state: OnState<'s>, _args: Args<'s>) -> JsResult<Local<'s>> {
    close(cx, state)
}

/// node's `closeHandler()`: no listener is left, and each promise that waits is done.
#[inline(never)]
fn close<'s>(cx: &mut Cx<'s>, state: OnState<'s>) -> JsResult<Local<'s>> {
    let d = state.data(cx)?;
    let on_abort = state.get(cx, At::OnAbort);
    if on_abort.is_null() {
        // An emitter called a listener while `on` still ran: node reads a `const` before its line then.
        let text = "Cannot access 'abortListenerDisposable' before initialization";
        return Err(cx.throw_error(ErrorKind::ReferenceError, text));
    }
    if !on_abort.is_undefined() {
        let signal = state.get(cx, At::Signal);
        unwatch_signal(cx, signal, on_abort)?;
    }
    while let Some(list) = state.get(cx, At::Listeners).as_array() {
        // (the last one first; it is off the list before its emitter hears of it)
        let Some(one) = cx.dense_pop(list).and_then(|one| one.as_array()) else {
            break;
        };
        cx.poll_interrupt()?;
        let item = |i| state_item(cx, one, i);
        let (emitter, event, handler) = (item(0), item(1), item(2));
        unlisten(cx, d, emitter, event, handler)?;
    }
    state.put(cx, At::Finished, Local::boolean(true));
    state.put(cx, At::Paused, Local::boolean(false));
    let done = cx.create_iterator_result(Local::undefined(), true);
    while settle_first(cx, state, 0, done.into())? {
        cx.poll_interrupt()?;
    }
    let class: Local<'s, JsObject> = cx.intrinsic(IntrinsicId::Promise);
    cx.promise_resolve(class, done)
}
