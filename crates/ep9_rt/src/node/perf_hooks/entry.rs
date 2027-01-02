//! The entries of `node:perf_hooks`: a port of node's lib/internal/perf/performance_entry.js, usertiming.js and
//! resource_timing.js (v24.22.1, MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  PerformanceEntry   #entry ─► [name, type, startTime, duration, detail, .. ([`R`] of a resource)]
//!   ├ PerformanceNodeEntry          of timerify, gc, net, http, dns
//!   ├ PerformanceMark               new PerformanceMark(name, { startTime, detail })
//!   ├ PerformanceMeasure
//!   └ PerformanceResourceTiming     of markResourceTiming
//! ```

use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, HostTable, HostTableFn, JsArray, JsObject, JsResult, JsString,
    Local, ObjectClass, Throw, WellKnownSymbol,
};

use super::super::errors::validate;
use super::super::errors::{self, Code};
use super::super::event_target::data::Data;
use super::super::event_target::{INSPECT, fail, js};
use super::histogram::new_illegal;
use super::{FILE, Pf, Type, item_of, now, observe, performance};
use crate::clone;

/// The items of the record of an entry.
const NAME: u64 = 0;
const TYPE: u64 = 1;
pub(super) const START: u64 = 2;
const DURATION: u64 = 3;
const DETAIL: u64 = 4;

/// The items of a resource, behind those.
#[derive(Clone, Copy)]
#[repr(u64)]
enum R {
    Initiator = 5,
    Timing,
    Cache,
    Body,
    Status,
    Delivery,
}

/// The record of an entry; `None` for any other value.
pub(super) fn record<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    v: Local<'s>,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let name = d.key(cx, Pf::Entry)?;
    Ok(cx.private_get(v, name).and_then(|r| r.as_array()))
}

/// The items 0 .. of an entry as the observers see them.
pub(super) fn name_of<'s>(cx: &Cx<'s>, record: Local<'s, JsArray>) -> Local<'s> {
    item_of(cx, record, NAME)
}

pub(super) fn type_of<'s>(cx: &Cx<'s>, record: Local<'s, JsArray>) -> Local<'s> {
    item_of(cx, record, TYPE)
}

pub(super) fn start_of<'s>(cx: &mut Cx<'s>, record: Local<'s, JsArray>) -> JsResult<f64> {
    let timing = item_of(cx, record, R::Timing as u64);
    let start = match timing.is_undefined() {
        true => item_of(cx, record, START),
        false => js::get(cx, timing, "startTime")?,
    };
    Ok(start.as_number().unwrap_or(f64::NAN))
}

// ---- the classes -----------------------------------------------------------------------------------------

fn entry_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("PerformanceEntry", 0, new_illegal);
    t.getter("name", field::<NAME>).enumerable();
    t.getter("entryType", field::<TYPE>).enumerable();
    t.getter("startTime", field::<START>).enumerable();
    t.getter("duration", field::<DURATION>).enumerable();
    t.method(INSPECT, 2, inspect);
    t.method("toJSON", 0, to_json::<false>).enumerable();
}

fn node_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("PerformanceNodeEntry", 0, new_illegal);
    t.getter("detail", field::<DETAIL>);
    t.method("toJSON", 0, to_json::<true>);
}

fn mark_table(t: &mut HostTable) {
    t.file("node:internal/perf/usertiming");
    t.class("PerformanceMark", 1, new_mark);
    t.getter("detail", field::<DETAIL>).enumerable();
    t.method("toJSON", 0, to_json::<true>);
    t.text(WellKnownSymbol::TO_STRING_TAG, "PerformanceMark");
}

fn measure_table(t: &mut HostTable) {
    t.file("node:internal/perf/usertiming");
    t.class("PerformanceMeasure", 0, new_illegal);
    t.getter("detail", field::<DETAIL>).enumerable();
    t.method("toJSON", 0, to_json::<true>);
    t.text(WellKnownSymbol::TO_STRING_TAG, "PerformanceMeasure");
}

fn resource_table(t: &mut HostTable) {
    t.file("node:internal/perf/resource_timing");
    t.class("PerformanceResourceTiming", 0, new_illegal);
    t.getter("name", resource::<{ Of::Name as u8 }>);
    t.getter("startTime", resource::<{ Of::Start as u8 }>);
    t.getter("duration", resource::<{ Of::Duration as u8 }>);
    for &(name, get) in RESOURCE {
        t.getter(name, get).enumerable();
    }
    t.method("toJSON", 0, resource_json).enumerable();
    t.text(WellKnownSymbol::TO_STRING_TAG, "PerformanceResourceTiming");
}

/// The classes, and where the record of the module keeps them.
#[derive(Clone, Copy)]
pub(super) enum Class {
    Entry,
    Node,
    Mark,
    Measure,
    Resource,
}

impl Class {
    fn of(self) -> (Pf, Pf, HostTableFn) {
        match self {
            Class::Entry => (Pf::EntryClass, Pf::EntryProto, entry_table),
            Class::Node => (Pf::NodeClass, Pf::NodeProto, node_table),
            Class::Mark => (Pf::MarkClass, Pf::MarkProto, mark_table),
            Class::Measure => (Pf::MeasureClass, Pf::MeasureProto, measure_table),
            Class::Resource => (Pf::ResourceClass, Pf::ResourceProto, resource_table),
        }
    }

    /// The class, which is made at its first use.
    pub(super) fn class<'s>(self, cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Local<'s>> {
        let (class_at, proto_at, table) = self.of();
        let made = d.item(cx, class_at);
        if !made.is_undefined() {
            return Ok(made);
        }
        let parent = match self {
            Class::Entry => None,
            _ => Class::Entry.class(cx, d)?.as_function(),
        };
        let class = cx.new_host_class(table, d.value(), parent)?;
        let proto = js::get(cx, class, "prototype")?;
        d.put(cx, class_at, class)?;
        d.put(cx, proto_at, proto)?;
        Ok(class.into())
    }

    pub(super) fn proto<'s>(self, cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<Local<'s, JsObject>> {
        let (_, proto_at, _) = self.of();
        if let Some(made) = d.item(cx, proto_at).as_object() {
            return Ok(made);
        }
        self.class(cx, d)?;
        d.object(cx, proto_at)
    }
}

/// A new entry with the record `items`.
pub(super) fn make<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    class: Class,
    items: &[Local<'s>],
) -> JsResult<Local<'s, JsObject>> {
    let proto = class.proto(cx, d)?;
    with_proto(cx, d, proto, items)
}

fn with_proto<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    proto: Local<'s, JsObject>,
    items: &[Local<'s>],
) -> JsResult<Local<'s, JsObject>> {
    let name = d.key(cx, Pf::Entry)?;
    let record = cx.new_record(items);
    Ok(cx.new_private_object(proto, name, record))
}

fn field<'s, const AT: u64>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let found = match record(cx, d, this)? {
        Some(r) => cx.dense_element(r, AT),
        None => None,
    };
    match found {
        Some(v) => Ok(v),
        None => Err(fail::invalid_this(cx, "PerformanceEntry")),
    }
}

const SHOWN: [&str; 5] = ["name", "entryType", "startTime", "duration", "detail"];

/// `toJSON()`, with `detail` or without.
fn to_json<'s, const DETAILED: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let Some(r) = record(cx, d, this)? else {
        return Err(fail::invalid_this(cx, "PerformanceEntry"));
    };
    let o = cx.new_object();
    let count = if DETAILED { 5 } else { 4 };
    for (i, name) in (0..count).zip(SHOWN) {
        let v = item_of(cx, r, i);
        cx.create_data_property_or_throw(o, name, v)?;
    }
    Ok(o.into())
}

fn inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let class = js::get(cx, this, "constructor")?;
    let name = js::get(cx, class, "name")?;
    let name = cx.to_rust_string(name)?;
    super::show(cx, this, &args, &name, |cx| {
        let f = js::get(cx, this, "toJSON")?;
        let shown = fail::call(cx, f, this, &[], "this.toJSON")?;
        cx.to_object(shown)
    })
}

// ---- mark and measure ------------------------------------------------------------------------------------

/// The marks of the program itself, by the names of `nodeTiming`.
fn own_mark<'s>(cx: &mut Cx<'s>, name: Local<'s, JsString>) -> JsResult<Option<&'static str>> {
    const LONGEST: usize = 17;
    let n = cx.string_len(name);
    if !(7..=LONGEST).contains(&n) {
        return Ok(None);
    }
    let name = cx.to_rust_string(name)?;
    Ok(performance::OWN_MARKS.iter().copied().find(|m| *m == name))
}

/// `new PerformanceMark(name, options)`.
fn new_mark<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = nt.as_object() else {
        return Err(fail::no_new(cx, &args, "PerformanceMark"));
    };
    let d = Data::of(cx, &args)?;
    if args.is_empty() {
        return Err(fail::missing_args(cx, &["name"]));
    }
    let class = d.item(cx, Pf::MarkClass);
    let proto = match nt.is_same_bits(&class) {
        true => d.object(cx, Pf::MarkProto)?,
        false => cx.get_prototype_from_constructor(target, ep9_vm::IntrinsicId::ObjectPrototype)?,
    };
    Ok(mark_of(cx, d, proto, args.get(0), args.get(1))?.into())
}

fn mark_of<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    proto: Local<'s, JsObject>,
    name: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let name = cx.to_string(name)?;
    if own_mark(cx, name)?.is_some() {
        return Err(errors::invalid_arg_value(
            cx,
            &"name".into(),
            name.into(),
            &"is invalid".into(),
        ));
    }
    let (mut start, mut detail) = (Local::undefined(), Local::null());
    if !options.is_undefined_or_null() {
        validate::object(cx, options, "options".into(), 0)?;
        start = js::get(cx, options, "startTime")?;
    }
    if start.is_undefined_or_null() {
        start = Local::number(now(cx)?);
    }
    let time = validate::number(cx, start, "startTime".into(), None, None)?;
    if time < 0.0 {
        return Err(bad_time(cx, time));
    }
    let marks = d.item(cx, Pf::Marks);
    cx.collection_set(marks, ObjectClass::Map, name, start)?;
    if !options.is_undefined_or_null() {
        let given = js::get(cx, options, "detail")?;
        detail = detail_of(cx, d, given)?;
    }
    let ty = Type::Mark.name(cx, d);
    let items = [name.into(), ty, start, Local::int32(0), detail];
    with_proto(cx, d, proto, &items)
}

#[cold]
fn bad_time(cx: &mut Cx<'_>, time: f64) -> Throw {
    let text = cx
        .to_string(Local::number(time))
        .and_then(|s| cx.to_rust_string(s));
    match text {
        Ok(text) => errors::throw_with(cx, Code::PerformanceInvalidTimestamp, &[&text]),
        Err(t) => t,
    }
}

/// `detail != null ? structuredClone(detail) : null`
fn detail_of<'s>(cx: &mut Cx<'s>, d: Data<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    if v.is_undefined_or_null() {
        return Ok(Local::null());
    }
    if v.as_number().is_some() || v.is_string() || v.as_bool().is_some() {
        return Ok(v);
    }
    let k = d.object(cx, Pf::Keep)?;
    clone::clone_value(cx, k, v, None)
}

/// `performance.mark(name, options)`.
pub(super) fn mark<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    name: Local<'s>,
    options: Local<'s>,
) -> JsResult<Local<'s>> {
    let proto = Class::Mark.proto(cx, d)?;
    let mark = mark_of(cx, d, proto, name, options)?;
    observe::enqueue(cx, d, mark, Type::Mark)?;
    observe::keep_entry(cx, d, mark, Type::Mark)?;
    Ok(mark.into())
}

/// The time of a mark; a number is a time.
fn time_of<'s>(cx: &mut Cx<'s>, d: Data<'s>, v: Local<'s>) -> JsResult<f64> {
    if let Some(n) = v.as_number() {
        if n < 0.0 {
            return Err(bad_time(cx, n));
        }
        return Ok(n);
    }
    let name = cx.to_string(v)?;
    if let Some(own) = own_mark(cx, name)? {
        let timing = d.item(cx, Pf::NodeTiming);
        let v = js::get(cx, timing, own)?;
        return cx.to_number(v);
    }
    let marks = d.item(cx, Pf::Marks);
    match cx.collection_get(marks, ObjectClass::Map, name)? {
        Some(v) => cx.to_number(v),
        None => {
            let name = cx.to_rust_string(name)?;
            let text = format!("The \"{name}\" performance mark has not been set");
            let k = d.object(cx, Pf::Keep)?;
            let e = clone::new_dom_exception(cx, k, &text, "SyntaxError")?;
            Err(cx.throw(e))
        }
    }
}

/// The start and the end of `measure(name, options, endMark)`.
fn span<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    from: Local<'s>,
    end_mark: Local<'s>,
) -> JsResult<(f64, f64)> {
    let none = Local::undefined();
    let (mut start, mut end, mut duration) = (none, none, none);
    if from.is_object() && !from.is_callable() {
        start = js::get(cx, from, "start")?;
        end = js::get(cx, from, "end")?;
        duration = js::get(cx, from, "duration")?;
    }
    let has = [&start, &end, &duration].map(|v| !v.is_undefined());
    if has[0] || has[1] {
        let why = if !end_mark.is_undefined() {
            "endMark must not be specified"
        } else if has == [true; 3] {
            "Must not have options.start, options.end, and options.duration specified"
        } else {
            ""
        };
        if !why.is_empty() {
            return Err(errors::throw_with(
                cx,
                Code::PerformanceMeasureInvalidOptions,
                &[why],
            ));
        }
    }
    let to = if !end_mark.is_undefined() {
        time_of(cx, d, end_mark)?
    } else if has[1] {
        time_of(cx, d, end)?
    } else if has[0] && has[2] {
        time_of(cx, d, start)? + time_of(cx, d, duration)?
    } else {
        now(cx)?
    };
    let at = if from.is_string() {
        time_of(cx, d, from)?
    } else if has[0] {
        time_of(cx, d, start)?
    } else if has[1] && has[2] {
        to - time_of(cx, d, duration)?
    } else {
        0.0
    };
    Ok((at, to))
}

/// `performance.measure(name, startOrOptions, endMark)`.
pub(super) fn measure<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    name: Local<'s>,
    from: Local<'s>,
    end_mark: Local<'s>,
) -> JsResult<Local<'s>> {
    validate::string(cx, name, "name".into())?;
    let (start, end) = span(cx, d, from, end_mark)?;
    let mut detail = Local::null();
    if !from.is_undefined_or_null() {
        let given = js::get(cx, from, "detail")?;
        detail = detail_of(cx, d, given)?;
    }
    let ty = Type::Measure.name(cx, d);
    let items = [
        name,
        ty,
        Local::number(start),
        Local::number(end - start),
        detail,
    ];
    let measure = make(cx, d, Class::Measure, &items)?;
    observe::enqueue(cx, d, measure, Type::Measure)?;
    observe::keep_entry(cx, d, measure, Type::Measure)?;
    Ok(measure.into())
}

/// `clearMarks(name)`: the time of the mark goes too.
pub(super) fn forget<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    name: Option<Local<'s, JsString>>,
) -> JsResult<()> {
    let marks = d.item(cx, Pf::Marks);
    let Some(name) = name else {
        return cx.collection_clear(marks, ObjectClass::Map);
    };
    if own_mark(cx, name)?.is_some() {
        return Err(errors::invalid_arg_value(
            cx,
            &"name".into(),
            name.into(),
            &"is invalid".into(),
        ));
    }
    cx.collection_delete(marks, ObjectClass::Map, name)?;
    Ok(())
}

// ---- PerformanceResourceTiming ---------------------------------------------------------------------------

/// What a getter of a resource reads: a member of the timing, or something of its own.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Of {
    Name,
    Start,
    Duration,
    Initiator,
    Hop,
    Worker,
    RedirectStart,
    RedirectEnd,
    Fetch,
    LookupStart,
    LookupEnd,
    ConnectStart,
    ConnectEnd,
    Secure,
    Request,
    FinalHeaders,
    FirstInterim,
    Response,
    ResponseEnd,
    Transfer,
    Encoded,
    Decoded,
    Delivery,
    Status,
    Blocking,
    ContentType,
    ContentEncoding,
}

macro_rules! resource_members {
    ($($name:literal $of:ident $timing:literal,)*) => {
        /// The members of a resource in the order of `toJSON`.
        const RESOURCE: &[(&str, HostFn)] = &[$(($name, resource::<{ Of::$of as u8 }>)),*];
        /// The member of the timing (`timing.`), or of its connection (`:`), that a getter gives.
        fn source(of: u8) -> &'static str {
            $(if of == Of::$of as u8 { return $timing; })*
            ""
        }
    };
}

resource_members! {
    "initiatorType" Initiator "",
    "nextHopProtocol" Hop ":ALPNNegotiatedProtocol",
    "workerStart" Worker "finalServiceWorkerStartTime",
    "redirectStart" RedirectStart "redirectStartTime",
    "redirectEnd" RedirectEnd "redirectEndTime",
    "fetchStart" Fetch "postRedirectStartTime",
    "domainLookupStart" LookupStart ":domainLookupStartTime",
    "domainLookupEnd" LookupEnd ":domainLookupEndTime",
    "connectStart" ConnectStart ":connectionStartTime",
    "connectEnd" ConnectEnd ":connectionEndTime",
    "secureConnectionStart" Secure ":secureConnectionStartTime",
    "requestStart" Request "finalNetworkRequestStartTime",
    "finalResponseHeadersStart" FinalHeaders "finalNetworkResponseStartTime",
    "firstInterimResponseStart" FirstInterim "",
    "responseStart" Response "",
    "responseEnd" ResponseEnd "endTime",
    "transferSize" Transfer "",
    "encodedBodySize" Encoded "encodedBodySize",
    "decodedBodySize" Decoded "decodedBodySize",
    "deliveryType" Delivery "",
    "responseStatus" Status "",
    "renderBlockingStatus" Blocking "",
    "contentType" ContentType "",
    "contentEncoding" ContentEncoding "",
}

fn resource<'s, const OF: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    resource_member(cx, d, this, OF)
}

#[inline(never)]
fn resource_member<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    of: u8,
) -> JsResult<Local<'s>> {
    let found = record(cx, d, this)?;
    let Some(r) = found.filter(|r| cx.dense_element(*r, R::Timing as u64).is_some()) else {
        return Err(fail::invalid_this(cx, "PerformanceResourceTiming"));
    };
    let item = |cx: &Cx<'s>, at: R| item_of(cx, r, at as u64);
    let timing = item(cx, R::Timing);
    const FINAL: &str = "finalNetworkResponseStartTime";
    const FIRST: &str = "firstInterimNetworkResponseStartTime";
    match source(of) {
        "" => {}
        name => {
            return match name.strip_prefix(':') {
                None => js::get(cx, timing, name),
                Some(name) => {
                    let connection = js::get(cx, timing, "finalConnectionTimingInfo")?;
                    match connection.is_undefined_or_null() {
                        true => Ok(Local::undefined()),
                        false => js::get(cx, connection, name),
                    }
                }
            };
        }
    }
    let is = |want: Of| of == want as u8;
    if is(Of::Name) {
        return Ok(item_of(cx, r, NAME));
    }
    if is(Of::Initiator) {
        return Ok(item(cx, R::Initiator));
    }
    if is(Of::Status) {
        return Ok(item(cx, R::Status));
    }
    if is(Of::Delivery) {
        return Ok(item(cx, R::Delivery));
    }
    if is(Of::Start) {
        return js::get(cx, timing, "startTime");
    }
    if is(Of::Duration) {
        let end = js::get(cx, timing, "endTime")?;
        let start = js::get(cx, timing, "startTime")?;
        return Ok(Local::number(cx.to_number(end)? - cx.to_number(start)?));
    }
    if is(Of::FirstInterim) {
        let v = js::get(cx, timing, FIRST)?;
        return Ok(if v.is_undefined_or_null() {
            Local::int32(0)
        } else {
            v
        });
    }
    if is(Of::Response) {
        let v = js::get(cx, timing, FIRST)?;
        return if js::truthy(cx, v) {
            Ok(v)
        } else {
            js::get(cx, timing, FINAL)
        };
    }
    if is(Of::Blocking) {
        let v = js::get(cx, timing, "renderBlocking")?;
        let text = if v.as_bool() == Some(true) {
            "blocking"
        } else {
            "non-blocking"
        };
        return Ok(cx.key(text).value());
    }
    if is(Of::Transfer) {
        let cache = item(cx, R::Cache);
        if cache.is_string() {
            match cx.to_rust_string(cache)?.as_str() {
                "local" => return Ok(Local::int32(0)),
                "validated" => return Ok(Local::int32(300)),
                _ => {}
            }
        }
        let size = js::get(cx, timing, "encodedBodySize")?;
        return Ok(Local::number(cx.to_number(size)? + 300.0));
    }
    let name = if is(Of::ContentType) {
        "contentType"
    } else {
        "contentEncoding"
    };
    let body = item(cx, R::Body);
    let v = match body.is_undefined_or_null() {
        true => body,
        false => js::get(cx, body, name)?,
    };
    Ok(if v.is_undefined_or_null() {
        cx.key("").value()
    } else {
        v
    })
}

fn resource_json<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    resource_member(cx, d, this, Of::Initiator as u8)?;
    let o = cx.new_object();
    let first = ["name", "entryType", "startTime", "duration"];
    for name in first
        .into_iter()
        .chain(RESOURCE.iter().map(|(name, _)| *name))
    {
        let v = js::get(cx, this, name)?;
        cx.create_data_property_or_throw(o, name, v)?;
    }
    Ok(o.into())
}

/// `performance.markResourceTiming(timingInfo, requestedUrl, initiatorType, global, cacheMode, bodyInfo,
/// responseStatus, deliveryType)`.
pub(super) fn mark_resource<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let (timing, url, cache) = (args.get(0), args.get(1), args.get(4));
    let mode = if cache.is_string() {
        cx.to_rust_string(cache)?
    } else {
        "?".to_string()
    };
    if !mode.is_empty() && mode != "local" {
        let text = "cache must be an empty string or 'local'";
        let text = format!(
            "{text}\nThis is caused by either a bug in Node.js or incorrect usage of Node.js internals.\n\
             Please open an issue with this stack trace at https://github.com/nodejs/node/issues\n"
        );
        return Err(errors::throw_code(
            cx,
            ErrorKind::Error,
            &text,
            "ERR_INTERNAL_ASSERTION",
        ));
    }
    let ty = Type::Resource.name(cx, d);
    let none = Local::undefined();
    let delivery = match args.get(7) {
        v if v.is_undefined() => cx.key("").value(),
        v => v,
    };
    let (initiator, body, status) = (args.get(2), args.get(5), args.get(6));
    // (the order of `R`; a resource has no `detail`)
    let items = [
        url, ty, none, none, none, initiator, timing, cache, body, status, delivery,
    ];
    let entry = make(cx, d, Class::Resource, &items)?;
    observe::enqueue(cx, d, entry, Type::Resource)?;
    observe::keep_resource(cx, d, entry)?;
    Ok(entry.into())
}
