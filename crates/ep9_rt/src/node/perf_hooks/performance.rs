//! `performance`, its class and `nodeTiming`: a port of node's lib/internal/perf/performance.js and nodetiming.js
//! (v24.22.1, MIT: `THIRD-PARTY-LICENSE`, "Node.js"). `web/performance.rs` has the global and the short form of `now()`.
//!
//! ```text
//!  Performance (an EventTarget)    #performance ─► true     mark, measure, getEntries .., toJSON
//!  PerformanceNodeTiming           own accessors ─► [`Marks`] and the loop
//! ```

use std::cell::Cell;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use ep9_vm::{
    Args, Cx, ErrorKind, HostTable, JsObject, JsResult, JsString, Local, PropAttrs,
    PropertyDescriptor, WellKnownSymbol,
};

use super::super::event_target::data::Data;
use super::super::event_target::{self, INSPECT, fail, js, target};
use super::super::{errors, shared};
use super::{Pf, Type, entry, now, observe};

const FILE: &str = "node:internal/perf/performance";

// ---- the times of the runtime ----------------------------------------------------------------------------

/// The steps of a start that `nodeTiming` shows.
#[derive(Clone, Copy)]
#[repr(u8)]
pub(crate) enum Mark {
    NodeStart,
    V8Start,
    Environment,
    BootstrapComplete,
    LoopExit,
}

/// The times of a runtime.
#[derive(Default)]
pub(crate) struct Marks {
    at: [Cell<Option<Instant>>; 5],
}

impl Marks {
    pub(crate) fn set(&self, mark: Mark) {
        self.set_at(mark, Instant::now());
    }

    pub(crate) fn set_at(&self, mark: Mark, time: Instant) {
        if let Some(at) = self.at.get(mark as usize) {
            at.set(Some(time));
        }
    }
}

/// The ms from the start of the program to `at`; -1: it was not.
fn since(rt: &crate::state::Shared, at: Option<Instant>) -> f64 {
    at.map_or(-1.0, |at| {
        at.saturating_duration_since(rt.proc.start).as_secs_f64() * 1e3
    })
}

/// The time of the start of the program in ms since 1970. Each thread gives the same one.
fn origin(rt: &crate::state::Shared) -> f64 {
    rt.workers.time_origin(|| {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let at = now.saturating_sub(rt.proc.start.elapsed());
        (at.as_secs_f64() * 1e6).round() / 1e3
    })
}

// ---- class Performance -----------------------------------------------------------------------------------

const PLAIN: PropAttrs = PropAttrs {
    writable: true,
    enumerable: false,
    configurable: true,
};

fn table(t: &mut HostTable) {
    t.file(FILE);
    t.class("Performance", 0, super::histogram::new_illegal);
    t.method(INSPECT, 2, inspect);
    t.method("clearMarks", 0, clear::<{ Type::Mark as u8 }>)
        .enumerable();
    t.method("clearMeasures", 0, clear::<{ Type::Measure as u8 }>)
        .enumerable();
    t.method("clearResourceTimings", 0, clear::<{ Type::Resource as u8 }>)
        .enumerable();
    t.method("getEntries", 0, entries).enumerable();
    t.method("getEntriesByName", 1, entries_by_name)
        .enumerable();
    t.method("getEntriesByType", 1, entries_by_type)
        .enumerable();
    t.method("mark", 1, mark).enumerable();
    t.method("measure", 1, measure).enumerable();
}

/// The members behind `now`, which `web/performance.rs` has.
fn rest(t: &mut HostTable) {
    t.file(FILE);
    t.method("setResourceTimingBufferSize", 1, set_buffer_size)
        .enumerable();
    t.getter("timeOrigin", |cx, this, args, _| {
        own(cx, this, &args)?;
        let rt = shared(cx)?;
        Ok(Local::number(origin(&rt)))
    })
    .enumerable();
    t.method("toJSON", 0, to_json).enumerable();
    t.method("eventLoopUtilization", 2, super::event_loop_utilization);
    t.item("nodeTiming", Pf::NodeTiming as u32).attrs(PLAIN);
    t.method("markResourceTiming", 7, entry::mark_resource);
    t.method("timerify", 1, super::timerify::timerify);
    t.text(WellKnownSymbol::TO_STRING_TAG, "Performance");
    t.accessor(
        "onresourcetimingbufferfull",
        handler::<false>,
        handler::<true>,
    )
    .enumerable();
}

/// The class and its one object.
pub(super) fn make<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<()> {
    let timing = node_timing(cx, d)?;
    d.put(cx, Pf::NodeTiming, timing)?;
    let k = d.object(cx, Pf::Keep)?;
    let events = event_target::data_of(cx, k)?;
    let parent = events.item(cx, event_target::Ev::EventTarget).as_function();
    let class = cx.new_host_class(table, d.value(), parent)?;
    let proto = js::get(cx, class, "prototype")?;
    d.put(cx, Pf::PerformanceClass, class)?;
    let Some(proto) = proto.as_object() else {
        return Ok(());
    };
    let brand = d.key(cx, Pf::Brand)?;
    let performance = cx.new_private_object(proto, brand, Local::boolean(true));
    target::init(cx, events, performance.into())?;
    crate::web::define_now(cx, proto, performance)?;
    cx.define_host_members(proto, rest, d.value())?;
    d.put(cx, Pf::Object, performance)
}

/// The receiver of a method must be a Performance.
fn own<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: &Args<'s>) -> JsResult<Data<'s>> {
    let d = Data::of(cx, args)?;
    let brand = d.key(cx, Pf::Brand)?;
    match cx.private_get(this, brand) {
        Some(_) => Ok(d),
        None => Err(fail::invalid_this(cx, "Performance")),
    }
}

fn given<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Local<'s, JsString>>> {
    match v.is_undefined() {
        true => Ok(None),
        false => cx.to_string(v).map(Some),
    }
}

/// `clearMarks(name)`, `clearMeasures(name)`, `clearResourceTimings(name)`.
fn clear<'s, const TYPE: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = own(cx, this, &args)?;
    let name = given(cx, args.get(0))?;
    let ty = Type::at(TYPE);
    if matches!(ty, Type::Mark) {
        entry::forget(cx, d, name)?;
    }
    observe::clear(cx, d, ty, name)?;
    Ok(Local::undefined())
}

fn entries<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = own(cx, this, &args)?;
    Ok(observe::kept(cx, d, None, None)?.into())
}

fn entries_by_name<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = own(cx, this, &args)?;
    if args.is_empty() {
        return Err(fail::missing_args(cx, &["name"]));
    }
    let name = cx.to_string(args.get(0))?;
    let ty = given(cx, args.get(1))?.map(Into::into);
    Ok(observe::kept(cx, d, Some(name.into()), ty)?.into())
}

fn entries_by_type<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = own(cx, this, &args)?;
    if args.is_empty() {
        return Err(fail::missing_args(cx, &["type"]));
    }
    let ty = cx.to_string(args.get(0))?;
    Ok(observe::kept(cx, d, None, Some(ty.into()))?.into())
}

fn mark<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = own(cx, this, &args)?;
    if args.is_empty() {
        return Err(fail::missing_args(cx, &["name"]));
    }
    entry::mark(cx, d, args.get(0), args.get(1))
}

fn measure<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = own(cx, this, &args)?;
    if args.is_empty() {
        return Err(fail::missing_args(cx, &["name"]));
    }
    entry::measure(cx, d, args.get(0), args.get(1), args.get(2))
}

/// `setResourceTimingBufferSize(maxSize)`: Web IDL's `unsigned long`.
fn set_buffer_size<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    own(cx, this, &args)?;
    if args.is_empty() {
        return Err(fail::missing_args(cx, &["maxSize"]));
    }
    let size = args.get(0);
    let kind = if size.is_symbol() {
        "Symbol"
    } else if cx.is_bigint(size) {
        "BigInt"
    } else {
        let n = cx.to_uint32(size)?;
        observe::set_limit(cx, n)?;
        return Ok(Local::undefined());
    };
    let text = format!("maxSize is a {kind} and cannot be converted to a number.");
    Err(errors::throw_code(
        cx,
        ErrorKind::TypeError,
        &text,
        "ERR_INVALID_ARG_TYPE",
    ))
}

fn inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    super::show(cx, this, &args, "Performance", |cx| {
        members(cx, this, &["nodeTiming", "timeOrigin"])
    })
}

fn members<'s>(cx: &mut Cx<'s>, this: Local<'s>, names: &[&str]) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object();
    for name in names {
        let v = js::get(cx, this, name)?;
        cx.create_data_property_or_throw(o, *name, v)?;
    }
    Ok(o)
}

fn to_json<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = own(cx, this, &args)?;
    let node = js::get(cx, this, "nodeTiming")?;
    let origin = js::get(cx, this, "timeOrigin")?;
    let f = js::get(cx, this, "eventLoopUtilization")?;
    let used = fail::call(cx, f, this, &[], "this.eventLoopUtilization")?;
    let names = ["nodeTiming", "timeOrigin", "eventLoopUtilization"];
    Ok(d.new_like(cx, Pf::JsonLike, &names, &[node, origin, used])?
        .into())
}

/// `onresourcetimingbufferfull`.
fn handler<'s, const SET: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let k = d.object(cx, Pf::Keep)?;
    let events = event_target::data_of(cx, k)?;
    let event = cx.key("resourcetimingbufferfull").value();
    if SET {
        target::set_handler(cx, events, this, event, args.get(0))?;
        return Ok(Local::undefined());
    }
    target::get_handler(cx, events, this, event)
}

// ---- nodeTiming ------------------------------------------------------------------------------------------

/// The marks that `performance.measure` takes by name, and no `performance.mark`.
pub(super) const OWN_MARKS: [&str; 6] = [
    "nodeStart",
    "v8Start",
    "environment",
    "loopStart",
    "loopExit",
    "bootstrapComplete",
];

const DURATION: u8 = 0;
const NODE_START: u8 = 1;
const V8_START: u8 = 2;
const ENVIRONMENT: u8 = 3;
const LOOP_START: u8 = 4;
const LOOP_EXIT: u8 = 5;
const BOOTSTRAP: u8 = 6;
const IDLE: u8 = 7;

fn timing<'s, const WHAT: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if WHAT == DURATION {
        return Ok(Local::number(now(cx)?));
    }
    let rt = shared(cx)?;
    let mark = |mark: Mark| {
        let at = rt.perf.marks.at.get(mark as usize).and_then(Cell::get);
        since(&rt, at)
    };
    Ok(Local::number(match WHAT {
        NODE_START => mark(Mark::NodeStart),
        V8_START => mark(Mark::V8Start),
        ENVIRONMENT => mark(Mark::Environment),
        LOOP_START => since(&rt, rt.lp.started()),
        LOOP_EXIT => mark(Mark::LoopExit),
        BOOTSTRAP => mark(Mark::BootstrapComplete),
        _ => rt.lp.idle_ms(),
    }))
}

fn metrics<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let values = shared(cx)?.lp.counts().map(|n| Local::number(n as f64));
    let names = ["loopCount", "events", "eventsWaiting"];
    Ok(d.new_like(cx, Pf::CountsLike, &names, &values)?.into())
}

fn timing_table(t: &mut HostTable) {
    t.file("node:internal/perf/nodetiming");
    t.class("PerformanceNodeTiming", 0, super::histogram::new_illegal);
    t.method(INSPECT, 2, |cx, this, args, _| {
        super::show(cx, this, &args, "PerformanceNodeTiming", |cx| {
            let f = js::get(cx, this, "toJSON")?;
            let shown = fail::call(cx, f, this, &[], "this.toJSON")?;
            cx.to_object(shown)
        })
    });
    t.method("toJSON", 0, |cx, this, _, _| {
        let o = cx.new_object();
        let node = cx.key("node").value();
        cx.create_data_property_or_throw(o, "name", node)?;
        cx.create_data_property_or_throw(o, "entryType", node)?;
        let names = [
            "startTime",
            "duration",
            "nodeStart",
            "v8Start",
            "bootstrapComplete",
            "environment",
            "loopStart",
            "loopExit",
            "idleTime",
        ];
        for name in names {
            let v = js::get(cx, this, name)?;
            cx.create_data_property_or_throw(o, name, v)?;
        }
        Ok(o.into())
    });
}

fn own_table(t: &mut HostTable) {
    t.getter("duration", timing::<DURATION>).enumerable();
    t.getter("nodeStart", timing::<NODE_START>).enumerable();
    t.getter("v8Start", timing::<V8_START>).enumerable();
    t.getter("environment", timing::<ENVIRONMENT>).enumerable();
    t.getter("loopStart", timing::<LOOP_START>).enumerable();
    t.getter("loopExit", timing::<LOOP_EXIT>).enumerable();
    t.getter("bootstrapComplete", timing::<BOOTSTRAP>)
        .enumerable();
    t.getter("idleTime", timing::<IDLE>).enumerable();
    t.getter("uvMetricsInfo", metrics).enumerable();
}

/// `performance.nodeTiming`.
fn node_timing<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Local<'s, JsObject>> {
    let class = cx.new_host_class(timing_table, d.value(), None)?;
    let proto = js::get(cx, class, "prototype")?;
    let proto = cx.to_object(proto)?;
    let above = entry::Class::Entry.proto(cx, d)?;
    cx.set_prototype_of(proto, above)?;
    let o = cx.new_object_with_proto(proto);
    let node = cx.key("node").value();
    for (name, v) in [
        ("name", node),
        ("entryType", node),
        ("startTime", Local::int32(0)),
    ] {
        let fixed = PropertyDescriptor::data(v, false, true, true);
        cx.define_property_or_throw(o, name, fixed)?;
    }
    cx.define_host_members(o, own_table, d.value())?;
    Ok(o)
}
