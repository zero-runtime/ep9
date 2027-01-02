//! `timerify(fn, { histogram })`: a port of node's lib/internal/perf/timerify.js (v24.22.1, MIT: `THIRD-PARTY-LICENSE`,
//! "Node.js").

use ep9_vm::{Args, Cx, JsResult, Local, PropertyDescriptor};

use super::super::errors::validate;
use super::super::event_target::data::Data;
use super::super::event_target::{fail, js};
use super::{Type, entry, histogram, item_of, now, observe};

/// The items of the record of a timed function.
const FN: u64 = 0;
const HISTOGRAM: u64 = 1;
const DATA: u64 = 2;

pub(super) fn timerify<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let (f, options) = (args.get(0), args.get(1));
    validate::function(cx, f, "fn".into())?;
    let mut to = Local::undefined();
    if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
        to = js::get(cx, options, "histogram")?;
        if !to.is_undefined() {
            let is_histogram = histogram::find(cx, d, to)?.is_some();
            if !is_histogram || !js::get(cx, to, "record")?.is_callable() {
                return Err(fail::arg_type(
                    cx,
                    "options.histogram",
                    "RecordableHistogram",
                    to,
                ));
            }
        }
    }
    let record = cx.new_record(&[f, to, d.value()]);
    let timed = cx.new_host_function(call, record);
    let length = js::get(cx, f, "length")?;
    let name = js::get(cx, f, "name")?;
    let name = cx.to_string(name)?;
    let before = cx.new_string("timerified ")?;
    let name = cx.string_concat(before, name)?;
    for (key, v) in [("length", length), ("name", name.into())] {
        let fixed = PropertyDescriptor::data(v, false, true, false);
        cx.define_property_or_throw(timed, key, fixed)?;
    }
    Ok(timed.into())
}

/// The timed function: `fn(...args)`, and an entry with the time it took.
fn call<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let Some(record) = record.as_array() else {
        return Ok(Local::undefined());
    };
    let f = item_of(cx, record, FN);
    let start = now(cx)?;
    let result = match nt.is_undefined() {
        true => cx.call_args(f, this, args.rest(0))?,
        false => cx.construct_args(f, args.rest(0), f)?.into(),
    };
    let given = cx.new_array();
    for i in 0..args.len() {
        cx.create_data_property_index_or_throw(given, i as u64, args.get(i))?;
    }
    if nt.is_undefined() && !result.is_undefined_or_null() {
        let finally = js::get(cx, result, "finally")?;
        if finally.is_callable() {
            let kept = cx.new_record(&[record.into(), Local::number(start), given.into()]);
            let end = cx.new_builtin_closure(at_end, "bound processComplete", 0, kept);
            return js::call(cx, finally, result, &[end.into()]);
        }
    }
    complete(cx, record.into(), start, given.into())?;
    Ok(result)
}

fn at_end<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(kept) = cx.closure_data(args.callee()).as_array() {
        let [record, start, given] = [0, 1, 2].map(|i| item_of(cx, kept, i));
        complete(cx, record, start.as_number().unwrap_or(0.0), given)?;
    }
    Ok(Local::undefined())
}

/// node's `processComplete`.
fn complete<'s>(cx: &mut Cx<'s>, record: Local<'s>, start: f64, given: Local<'s>) -> JsResult<()> {
    let (Some(record), Some(given)) = (record.as_array(), given.as_array()) else {
        return Ok(());
    };
    let Some(d) = Data::from(item_of(cx, record, DATA)) else {
        return Ok(());
    };
    let f = item_of(cx, record, FN);
    let name = js::get(cx, f, "name")?;
    let duration = now(cx)? - start;
    let to = item_of(cx, record, HISTOGRAM);
    if !to.is_undefined() {
        let ns = Local::number((duration * 1e6).ceil());
        let steps = js::get(cx, to, "record")?;
        fail::call(cx, steps, to, &[ns], "histogram.record")?;
    }
    let ty = Type::Function.name(cx, d);
    let items = [
        name,
        ty,
        Local::number(start),
        Local::number(duration),
        given.into(),
    ];
    let entry = entry::make(cx, d, entry::Class::Node, &items)?;
    for i in 0..cx.array_length(given).unwrap_or(0) {
        let v = item_of(cx, given, i);
        cx.create_data_property_index_or_throw(entry, i, v)?;
    }
    observe::enqueue(cx, d, entry, Type::Function)
}
