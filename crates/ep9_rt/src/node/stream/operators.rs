//! The operators of `Readable.prototype` (`map`, `filter`, `toArray`, `reduce` ..): a port of Node.js v24.22.1
//! `lib/internal/streams/operators.js` and the loops of `lib/stream.js` that add them (MIT: `THIRD-PARTY-LICENSE`).
//!
//! ```text
//!  map, flatMap, drop, take  ─► the checks here ─► a generator of lib/stream_operators.ts ─► Readable.from(..)
//!  filter                    ─► map with [`Item`]: a value that does not fit becomes kEmpty
//!  some, find, forEach       ─► [`First`] / [`Each`] over the same generator
//!  every                     ─► some(not fn)
//!  reduce, toArray           ─► a flow over the stream itself
//! ```

use ep9_vm::{Args, Cx, HostTable, JsArray, JsObject, JsResult, Local, PropAttrs};

use super::data::{
    StreamData, StreamItem, closure_state, invoke_name, new_abort_error, old_method, opt_read_name,
    read_key, read_name, slot, stream_old_members, throw_code_error, truthy_name,
};
use super::pipeline::{from_call, promises_finished_call};
use crate::flow::{self, Flow, FlowState, Got, Next};
use crate::node::errors::{self, Code, Text, validate};
use crate::node::{abort, event_target, get, run_lib_ts};

const FILE: &str = "node:internal/streams/operators";
const OPERATORS_TS: &str = include_str!("../lib/stream_operators.ts");

/// The 11 operators, in the order of node.
#[cold]
fn operators_table(t: &mut HostTable) {
    t.file(FILE);
    let hidden = PropAttrs {
        enumerable: false,
        ..PropAttrs::ALL
    };
    old_method(t, "drop", 1, op::<DROP>).attrs(hidden);
    old_method(t, "filter", 2, op::<FILTER>).attrs(hidden);
    old_method(t, "flatMap", 2, op::<FLAT_MAP>).attrs(hidden);
    old_method(t, "map", 2, op::<MAP>).attrs(hidden);
    old_method(t, "take", 1, op::<TAKE>).attrs(hidden);
    old_method(t, "every", 1, op::<EVERY>).attrs(hidden);
    old_method(t, "forEach", 2, op::<FOR_EACH>).attrs(hidden);
    old_method(t, "reduce", 3, op::<REDUCE>).attrs(hidden);
    old_method(t, "toArray", 1, op::<TO_ARRAY>).attrs(hidden);
    old_method(t, "some", 1, op::<SOME>).attrs(hidden);
    old_method(t, "find", 2, op::<FIND>).attrs(hidden);
}

const DROP: u8 = 0;
const FILTER: u8 = 1;
const FLAT_MAP: u8 = 2;
const MAP: u8 = 3;
const TAKE: u8 = 4;
const EVERY: u8 = 5;
const FOR_EACH: u8 = 6;
const REDUCE: u8 = 7;
const TO_ARRAY: u8 = 8;
const SOME: u8 = 9;
const FIND: u8 = 10;

#[cold]
pub(super) fn define<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    proto: Local<'s, JsObject>,
) -> JsResult<()> {
    cx.define_host_members(proto, operators_table, d.value())
}

fn op<'s, const KIND: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_undefined() {
        return Err(throw_code_error(cx, Code::IllegalConstructor, None));
    }
    let d = StreamData::of(cx, &args)?;
    run(cx, d, this, args, KIND)
}

fn run<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
    kind: u8,
) -> JsResult<Local<'s>> {
    let (first, second) = (args.get(0), args.get(1));
    let none = Local::undefined();
    let origin = (args.callee(), this);
    let small = Local::int32(i32::from(kind));
    let values = match kind {
        MAP => map(cx, d, this, first, second)?,
        FILTER => filter(cx, d, this, first, second)?,
        FLAT_MAP => {
            let values = map(cx, d, this, first, second)?;
            generator(cx, d, "flatMap", &[values])?
        }
        DROP | TAKE => {
            check_options(cx, second)?;
            let n = count_of(cx, first)?;
            let name = if kind == DROP { "drop" } else { "take" };
            generator(cx, d, name, &[this, Local::number(n), second])?
        }
        SOME | FIND => {
            let items = [d.value(), this, first, second, none, none, none, small];
            return Ok(flow::start::<First>(cx, origin, &items)?.into());
        }
        EVERY => {
            let items = [d.value(), this, first, second];
            return Ok(flow::start::<Every>(cx, origin, &items)?.into());
        }
        FOR_EACH => {
            let items = [d.value(), this, first, second, none, none];
            return Ok(flow::start::<Each>(cx, origin, &items)?.into());
        }
        TO_ARRAY => {
            let items = [d.value(), this, first, none, none, none, none];
            return Ok(flow::start::<ToArray>(cx, origin, &items)?.into());
        }
        _ => {
            let (has, no) = (Local::boolean(args.len() > 1), Local::boolean(false));
            let acc = second;
            let items = [
                d.value(),
                this,
                first,
                args.get(2),
                none,
                none,
                acc,
                has,
                no,
                none,
                none,
                none,
            ];
            return Ok(flow::start::<Reduce>(cx, origin, &items)?.into());
        }
    };
    from_call(cx, d, values, none)
}

// ---- the arguments ---------------------------------------------------------------------------------------

fn check_options<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<()> {
    if options.is_undefined_or_null() {
        return Ok(());
    }
    validate::object(cx, options, "options".into(), 0)?;
    let signal = read_name(cx, options, "signal")?;
    if !signal.is_undefined_or_null() {
        validate::abort_signal(cx, signal, "options.signal".into())?;
    }
    Ok(())
}

/// `toIntegerOrInfinity(number)`.
fn count_of<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
    let prim = cx.to_numeric(v)?;
    // (`Number(1n)` is 1)
    let n = match cx.is_bigint(prim) {
        true => cx.bigint_to_number(prim),
        false => prim.as_number().unwrap_or(f64::NAN),
    };
    if n.is_nan() {
        return Ok(0.0);
    }
    if n < 0.0 {
        return Err(errors::out_of_range(
            cx,
            &"number".into(),
            ">= 0",
            Local::number(n),
        ));
    }
    Ok(n)
}

/// `options[name]` rounded down, or `or`.
fn whole<'s>(
    cx: &mut Cx<'s>,
    options: Local<'s>,
    name: &'static str,
    or: f64,
) -> JsResult<Local<'s>> {
    let v = opt_read_name(cx, options, name)?;
    if v.is_undefined_or_null() {
        return Ok(Local::number(or));
    }
    Ok(Local::number(cx.to_number(v)?.floor()))
}

const MOST: f64 = 9_007_199_254_740_991.0;

/// node's `map`: the generator of the values of `fn`.
fn map<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    f: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    validate::function(cx, f, "fn".into())?;
    check_options(cx, options)?;
    let at_once = whole(cx, options, "concurrency", 1.0)?;
    let before = at_once.as_number().unwrap_or(1.0) - 1.0;
    let mark = whole(cx, options, "highWaterMark", before)?;
    let n = validate::integer(cx, at_once, "options.concurrency".into(), (1.0, MOST))?;
    let mark = validate::integer(cx, mark, "options.highWaterMark".into(), (0.0, MOST))?;
    let mark = Local::number(mark + n);
    generator(cx, d, "map", &[stream, f, options, at_once, mark])
}

/// node's `filter`.
fn filter<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    stream: Local<'s>,
    f: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    validate::function(cx, f, "fn".into())?;
    let f = item_fn(cx, d, f, FILTER);
    map(cx, d, stream, f, options)
}

// ---- lib/stream_operators.ts -----------------------------------------------------------------------------

/// A generator, or `fromAsyncGen`, of `lib/stream_operators.ts`.
pub(super) fn generator<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    name: &'static str,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let mut all = d.item(cx, StreamItem::Generators);
    if !all.is_object() {
        all = load(cx, d)?;
    }
    let f = read_name(cx, all, name)?;
    cx.call(f, Local::undefined(), args)
}

#[cold]
#[inline(never)]
fn load<'s>(cx: &mut Cx<'s>, d: StreamData<'s>) -> JsResult<Local<'s>> {
    let k = d.object(cx, StreamItem::Keep)?;
    let host = cx.new_object();
    let text = cx.new_string("kEmpty")?;
    let empty: Local<'s> = cx.new_symbol(text)?.into();
    d.put(cx, StreamItem::KEmpty, empty)?;
    cx.create_data_property_or_throw(host, "kEmpty", empty)?;
    for (record, name) in [
        (abort::RECORD, "AbortController"),
        (abort::RECORD, "AbortSignal"),
        (event_target::ERRORS, "AbortError"),
    ] {
        let record = get(cx, k, record)?;
        let class = read_name(cx, record, name)?;
        cx.create_data_property_or_throw(host, name, class)?;
    }
    let tick = cx.new_builtin_closure(next_tick, "nextTick", 1, d.array());
    cx.create_data_property_or_throw(host, "nextTick", tick)?;
    let factory = run_lib_ts(cx, FILE, OPERATORS_TS)?;
    let all = cx.call(factory, Local::undefined(), &[host.into()])?;
    d.put(cx, StreamItem::Generators, all)?;
    Ok(all)
}

fn next_tick<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = StreamData::of(cx, &args)?;
    super::data::next_tick(cx, d, args.get(0), &[])?;
    Ok(Local::undefined())
}

// ---- the function for each value -------------------------------------------------------------------------

/// `filterFn`, `forEachFn`, and the function that `every` gives to `some`.
fn item_fn<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, f: Local<'s>, kind: u8) -> Local<'s> {
    let record = cx.new_record(&[d.value(), f, Local::int32(i32::from(kind))]);
    cx.new_builtin_closure(call_item, "", 2, record).into()
}

fn call_item<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some((s, d)) = closure_state(cx, &args)? else {
        return Ok(Local::undefined());
    };
    let (f, kind) = (slot(cx, s, 1), slot(cx, s, 2));
    let items = [d.value(), args.get(0), args.get(1), f, kind];
    Ok(flow::start::<Item>(cx, (args.callee(), this), &items)?.into())
}

/// Items: 0 the data, 1 the value, 2 `{ signal }`, 3 the function, 4 the kind.
struct Item;

impl Flow for Item {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        if at == 0 {
            let (v, options, f) = (s.get(cx, 1), s.get(cx, 2), s.get(cx, 3));
            return Ok(flow::wait(
                cx.call(f, Local::undefined(), &[v, options])?,
                1,
            ));
        }
        let v = got.value(cx)?;
        let is_true = cx.to_boolean(v);
        let kind = s.get(cx, 4).as_int32().unwrap_or(0);
        if kind == i32::from(EVERY) {
            return Ok(flow::done(Local::boolean(!is_true)));
        }
        if kind == i32::from(FILTER) && is_true {
            return Ok(flow::done(s.get(cx, 1)));
        }
        let d = StreamData::from_local(cx, s.get(cx, 0))?;
        Ok(flow::done(d.item(cx, StreamItem::KEmpty)))
    }
}

// ---- some, find, every, forEach --------------------------------------------------------------------------

/// `some` and `find`. Items: 0 the data, 1 the stream, 2 the function, 3 the options, 4 and 5 the loop, 6 the
/// result, 7 the kind.
struct First;

impl Flow for First {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        let is_some = s.get(cx, 7).as_int32() == Some(i32::from(SOME));
        match at {
            0 => {
                let d = StreamData::from_local(cx, s.get(cx, 0))?;
                let [stream, f, options] = [1, 2, 3].map(|i| s.get(cx, i));
                let values = filter(cx, d, stream, f, options)?;
                s.iterate(cx, 4, values)?;
                s.next(cx, 4, 1)
            }
            1 => match flow::step_value(cx, got)? {
                None if is_some => Ok(flow::done(Local::boolean(false))),
                None => Ok(flow::done(Local::undefined())),
                Some(v) => {
                    s.set(cx, 6, if is_some { Local::boolean(true) } else { v });
                    s.close(cx, 4, 2)
                }
            },
            _ => {
                got.value(cx)?;
                Ok(flow::done(s.get(cx, 6)))
            }
        }
    }
}

/// Items: 0 the data, 1 the stream, 2 the function, 3 the options.
struct Every;

impl Flow for Every {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        if at != 0 {
            let v = got.value(cx)?;
            return Ok(flow::done(Local::boolean(!cx.to_boolean(v))));
        }
        let d = StreamData::from_local(cx, s.get(cx, 0))?;
        let [stream, f, options] = [1, 2, 3].map(|i| s.get(cx, i));
        validate::function(cx, f, "fn".into())?;
        let not = item_fn(cx, d, f, EVERY);
        let none = Local::undefined();
        let some = Local::int32(i32::from(SOME));
        let items = [d.value(), stream, not, options, none, none, none, some];
        Ok(flow::wait(
            flow::start::<First>(cx, (not, stream), &items)?,
            1,
        ))
    }
}

/// `forEach`. Items: 0 the data, 1 the stream, 2 the function, 3 the options, 4 and 5 the loop.
struct Each;

impl Flow for Each {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        if at == 0 {
            let d = StreamData::from_local(cx, s.get(cx, 0))?;
            let [stream, f, options] = [1, 2, 3].map(|i| s.get(cx, i));
            validate::function(cx, f, "fn".into())?;
            let f = item_fn(cx, d, f, FOR_EACH);
            let values = map(cx, d, stream, f, options)?;
            s.iterate(cx, 4, values)?;
        } else if flow::step_value(cx, got)?.is_none() {
            return Ok(flow::done(Local::undefined()));
        }
        s.next(cx, 4, 1)
    }
}

// ---- toArray, reduce -------------------------------------------------------------------------------------

fn is_aborted<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<bool> {
    let signal = opt_read_name(cx, options, "signal")?;
    match signal.is_undefined_or_null() {
        true => Ok(false),
        false => truthy_name(cx, signal, "aborted"),
    }
}

/// `new AbortError(undefined, { cause: options.signal.reason })`.
fn abort_of<'s>(cx: &mut Cx<'s>, d: StreamData<'s>, options: Local<'s>) -> JsResult<Local<'s>> {
    let signal = read_name(cx, options, "signal")?;
    let reason = read_name(cx, signal, "reason")?;
    new_abort_error(cx, d, Some(reason))
}

/// Items: 0 the data, 1 the stream, 2 the options, 3 the list, 4 and 5 the loop, 6 the error.
struct ToArray;

impl Flow for ToArray {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        let options = s.get(cx, 2);
        match at {
            0 => {
                check_options(cx, options)?;
                let list = cx.new_array();
                s.set(cx, 3, list);
                let stream = s.get(cx, 1);
                s.iterate(cx, 4, stream)?;
            }
            1 => {
                let Some(v) = flow::step_value(cx, got)? else {
                    return Ok(flow::done(s.get(cx, 3)));
                };
                if let Err(t) = add(cx, s, options, v) {
                    let e = cx.catch_exception(t)?;
                    s.set(cx, 6, e);
                    return s.close(cx, 4, 2);
                }
            }
            _ => {
                let e = s.get(cx, 6);
                return Err(cx.throw(e));
            }
        }
        s.next(cx, 4, 1)
    }
}

fn add<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, options: Local<'s>, v: Local<'s>) -> JsResult<()> {
    if is_aborted(cx, options)? {
        let d = StreamData::from_local(cx, s.get(cx, 0))?;
        let e = abort_of(cx, d, options)?;
        return Err(cx.throw(e));
    }
    let list: Option<Local<'s, JsArray>> = s.get(cx, 3).as_array();
    match list {
        Some(list) => {
            let n = cx.array_length(list).unwrap_or(0);
            cx.create_data_property_index_or_throw(list, n, v)
        }
        None => Ok(()),
    }
}

/// Items: 0 the data, 1 the stream, 2 the reducer, 3 the options, 4 and 5 the loop, 6 the value so far, 7 there is
/// one, 8 the stream had an item, 9 the AbortController, 10 its signal, 11 the error.
struct Reduce;

impl Flow for Reduce {
    fn step<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, at: u32, got: Got<'s>) -> JsResult<Next<'s>> {
        match at {
            0 => {
                let d = StreamData::from_local(cx, s.get(cx, 0))?;
                let (stream, f, options) = (s.get(cx, 1), s.get(cx, 2), s.get(cx, 3));
                validate::function(cx, f, "reducer".into())?;
                check_options(cx, options)?;
                if is_aborted(cx, options)? {
                    let e = abort_of(cx, d, options)?;
                    s.set(cx, 11, e);
                    // (the program has the error already)
                    let (error, nop) = (
                        d.item(cx, StreamItem::KeyError),
                        d.item(cx, StreamItem::NopFn),
                    );
                    invoke_name(cx, stream, "once", "this.once", &[error, nop])?;
                    let gone = invoke_name(cx, stream, "destroy", "this.destroy", &[e])?;
                    let end = promises_finished_call(cx, d, gone, Local::undefined())?;
                    return Ok(flow::wait(end, 4));
                }
                let k = d.object(cx, StreamItem::Keep)?;
                let record = get(cx, k, abort::RECORD)?;
                let class = read_name(cx, record, "AbortController")?;
                let controller: Local<'s> = cx.construct(class, &[], class)?.into();
                let signal = read_key(cx, d, controller, StreamItem::KeySignal)?;
                s.set(cx, 9, controller);
                s.set(cx, 10, signal);
                let outer = opt_read_name(cx, options, "signal")?;
                if cx.to_boolean(outer) {
                    abort::forward(cx, k, outer, controller, stream)?;
                }
                let r = s.iterate(cx, 4, stream);
                let r = r.and_then(|()| s.next(cx, 4, 1));
                or_over(cx, s, r)
            }
            1 => {
                let v = match flow::step_value(cx, got) {
                    Ok(Some(v)) => v,
                    Ok(None) => {
                        let r = reduced(cx, s);
                        return or_over(cx, s, r).and_then(|next| over(cx, s).map(|()| next));
                    }
                    Err(t) => return or_over(cx, s, Err(t)),
                };
                s.set(cx, 8, Local::boolean(true));
                match reduce_one(cx, s, v) {
                    Ok(Some(wait)) => Ok(flow::wait(wait, 2)),
                    Ok(None) => {
                        let r = s.next(cx, 4, 1);
                        or_over(cx, s, r)
                    }
                    Err(t) => {
                        let e = cx.catch_exception(t)?;
                        s.set(cx, 11, e);
                        s.close(cx, 4, 3)
                    }
                }
            }
            2 => match got {
                Got::Fulfilled(v) => {
                    s.set(cx, 6, v);
                    let r = s.next(cx, 4, 1);
                    or_over(cx, s, r)
                }
                Got::Rejected(e) => {
                    s.set(cx, 11, e);
                    s.close(cx, 4, 3)
                }
            },
            3 => {
                over(cx, s)?;
                let e = s.get(cx, 11);
                Err(cx.throw(e))
            }
            _ => {
                got.value(cx)?;
                let e = s.get(cx, 11);
                Err(cx.throw(e))
            }
        }
    }
}

/// The `finally`: `ac.abort()`.
fn over<'s>(cx: &mut Cx<'s>, s: FlowState<'s>) -> JsResult<()> {
    let controller = s.get(cx, 9);
    invoke_name(cx, controller, "abort", "ac.abort", &[])?;
    Ok(())
}

fn or_over<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, r: JsResult<Next<'s>>) -> JsResult<Next<'s>> {
    let t = match r {
        Ok(next) => return Ok(next),
        Err(t) => t,
    };
    let e = cx.catch_exception(t)?;
    over(cx, s)?;
    Err(cx.throw(e))
}

/// The end of the loop.
fn reduced<'s>(cx: &mut Cx<'s>, s: FlowState<'s>) -> JsResult<Next<'s>> {
    let [has, any] = [7, 8].map(|i| s.get(cx, i).as_bool() == Some(true));
    if !has && !any {
        let mut text = Text::new();
        text.push("Reduce of an empty stream requires an initial value");
        return Err(errors::throw(cx, Code::MissingArgs, text));
    }
    Ok(flow::done(s.get(cx, 6)))
}

/// One step of `reduce`; `Some`: wait for it.
fn reduce_one<'s>(cx: &mut Cx<'s>, s: FlowState<'s>, v: Local<'s>) -> JsResult<Option<Local<'s>>> {
    let options = s.get(cx, 3);
    if is_aborted(cx, options)? {
        let d = StreamData::from_local(cx, s.get(cx, 0))?;
        let e = new_abort_error(cx, d, None)?;
        return Err(cx.throw(e));
    }
    if s.get(cx, 7).as_bool() != Some(true) {
        s.set(cx, 6, v);
        s.set(cx, 7, Local::boolean(true));
        return Ok(None);
    }
    let (f, acc, signal) = (s.get(cx, 2), s.get(cx, 6), s.get(cx, 10));
    let given = cx.new_object();
    cx.create_data_property_or_throw(given, "signal", signal)?;
    cx.call(f, Local::undefined(), &[acc, v, given.into()])
        .map(Some)
}

// ---- Readable.prototype.compose --------------------------------------------------------------------------

stream_old_members! {
    pub(super) host_readable_compose = readable_compose;
}

/// `readable.compose(stream, options)` (readable.js:1453).
fn readable_compose<'s>(
    cx: &mut Cx<'s>,
    d: StreamData<'s>,
    this: Local<'s>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let options = args.get(1);
    check_options(cx, options)?;
    let list = cx.create_array_from_list(&[this, args.get(0)])?;
    let composed = super::compose::compose(cx, d, list)?;
    let signal = opt_read_name(cx, options, "signal")?;
    if cx.to_boolean(signal) {
        super::utils::add_abort_signal_no_validate(cx, d, signal, composed)?;
    }
    Ok(composed)
}
