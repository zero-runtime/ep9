//! `node:perf_hooks`: a port of node's lib/perf_hooks.js and lib/internal/perf/ (v24.22.1, MIT: `THIRD-PARTY-LICENSE`,
//! "Node.js").
//!
//! | File | What |
//! |---|---|
//! | `performance.rs` | the class `Performance`, its object, `nodeTiming` |
//! | `entry.rs` | `PerformanceEntry`, marks, measures, resources |
//! | `observe.rs` | `PerformanceObserver`, the lists of entries |
//! | `timerify.rs` | `timerify` |
//! | `histogram.rs` | the classes of histograms, `monitorEventLoopDelay` |
//! | `hdr.rs`, `stats.rs`, `special.rs`, `cbor.rs` | the counts, the statistics, the bytes of `export()` |
//!
//! All functions have one record as closure data ([`Pf`]). It is made with the object of the global, at the first use of
//! `performance` or of this module.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod cbor;
mod entry;
mod hdr;
mod histogram;
mod observe;
mod performance;
mod special;
mod stats;
mod timerify;

use ep9_vm::{
    Args, Cx, HostFn, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, ObjectClass,
    PropertyDescriptor,
};

use super::event_target::data::{Data, Item};
use super::event_target::{self, LazyGlobal, event, js, lazy_names};
use super::{get, shared};

pub(crate) use histogram::{OnWire, Sent as Histogram, from_wire, sweep_probes, to_wire};
pub(crate) use observe::{start, stop, take_gcs};
pub(crate) use performance::{Mark, Marks};

const FILE: &str = "node:internal/perf/performance_entry";
/// The `K.mods` key of the object with the record (not a module id).
pub(super) const RECORD: &str = "ep9:perf_hooks";

/// The element types of `Cx::new_typed_array_of`.
const UINT8: u8 = 1;
const FLOAT64: u8 = 11;

/// What a runtime has for this module.
#[derive(Default)]
pub(crate) struct State {
    hists: histogram::Hists,
    watch: observe::Watch,
    pub(crate) marks: Marks,
}

impl State {
    /// An observer of 'gc' wants the log of the heap after each turn.
    pub(crate) fn hears_gc(&self) -> bool {
        self.watch.hears_gc()
    }

    /// At least one `ELDHistogram` holds an active loop probe.
    pub(crate) fn has_active_probes(&self) -> bool {
        self.hists.has_active_probes()
    }

    /// Schedules an end-of-turn GC probe recheck when `gc()` ran with active probes still live.
    pub(crate) fn mark_gc_probe_recheck(&self) {
        self.hists.mark_gc_recheck();
    }

    /// Consumes the pending end-of-turn GC probe recheck flag.
    pub(crate) fn take_gc_probe_recheck(&self) -> bool {
        self.hists.take_gc_recheck()
    }
}

/// The items of the record.
#[derive(Clone, Copy)]
enum Pf {
    Keep,
    // private names: a histogram, a window of them, an entry, an observer, a list of entries, `performance`, and
    // what an operation of net, http or dns keeps until its end
    Handle,
    Window,
    Entry,
    Observer,
    List,
    Brand,
    Context,
    // the classes and their prototypes
    EntryClass,
    EntryProto,
    NodeClass,
    NodeProto,
    MarkClass,
    MarkProto,
    MeasureClass,
    MeasureProto,
    ResourceClass,
    ResourceProto,
    ObserverClass,
    ListClass,
    ListProto,
    PerformanceClass,
    HistProto,
    RecordableProto,
    DelayProto,
    WindowProto,
    /// `performance`, and its `nodeTiming`.
    Object,
    NodeTiming,
    /// `supportedEntryTypes`.
    Types,
    /// The time of each mark: a Map.
    Marks,
    /// The entries of `getEntries()`, and the resources above the limit.
    MarkList,
    MeasureList,
    ResourceList,
    Secondary,
    /// The observers that are on, and those whose callback comes: 2 Sets.
    Observers,
    Pending,
    /// The models of the objects of `eventLoopUtilization()`, `uvMetricsInfo` and `performance.toJSON()`.
    LoopLike,
    CountsLike,
    JsonLike,
    Len,
}

impl Item for Pf {
    fn at(self) -> u64 {
        self as u64
    }
}

/// The types of entries, in the order of `supportedEntryTypes`.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Type {
    Dns,
    Function,
    Gc,
    Http,
    Http2,
    Mark,
    Measure,
    Net,
    Quic,
    Resource,
}

const TYPES: [(&str, Type); 10] = [
    ("dns", Type::Dns),
    ("function", Type::Function),
    ("gc", Type::Gc),
    ("http", Type::Http),
    ("http2", Type::Http2),
    ("mark", Type::Mark),
    ("measure", Type::Measure),
    ("net", Type::Net),
    ("quic", Type::Quic),
    ("resource", Type::Resource),
];

impl Type {
    fn bit(self) -> u32 {
        1 << self as u8
    }

    fn at(i: u8) -> Type {
        TYPES.get(usize::from(i)).map_or(Type::Mark, |(_, ty)| *ty)
    }

    fn named(name: &str) -> Option<Type> {
        TYPES.iter().find(|(n, _)| *n == name).map(|(_, ty)| *ty)
    }

    /// Its name as a JS string.
    fn name<'s>(self, cx: &mut Cx<'s>, d: Data<'s>) -> Local<'s> {
        match d.item(cx, Pf::Types).as_array() {
            Some(types) => item_of(cx, types, self as u64),
            None => Local::undefined(),
        }
    }

    /// The list that keeps its entries for `getEntries()`.
    fn kept(self) -> Option<Pf> {
        match self {
            Type::Mark => Some(Pf::MarkList),
            Type::Measure => Some(Pf::MeasureList),
            Type::Resource => Some(Pf::ResourceList),
            _ => None,
        }
    }
}

// ---- the record ------------------------------------------------------------------------------------------

fn holder(t: &mut HostTable) {
    t.item("performance", Pf::Object as u32);
    t.getter("data", |cx, _, args, _| Ok(cx.closure_data(args.callee())));
    t.getter("Performance", class::<{ Pf::PerformanceClass as u32 }>);
    t.getter("PerformanceEntry", class::<{ Pf::EntryClass as u32 }>);
    t.getter("PerformanceMark", class::<{ Pf::MarkClass as u32 }>);
    t.getter("PerformanceMeasure", class::<{ Pf::MeasureClass as u32 }>);
    t.getter("PerformanceObserver", class::<{ Pf::ObserverClass as u32 }>);
    t.getter(
        "PerformanceObserverEntryList",
        class::<{ Pf::ListClass as u32 }>,
    );
    t.getter(
        "PerformanceResourceTiming",
        class::<{ Pf::ResourceClass as u32 }>,
    );
}

/// A class of the record, which is made at its first use.
fn class<'s, const AT: u32>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let is = |at: Pf| AT == at as u32;
    let of = if is(Pf::PerformanceClass) {
        return Ok(d.item(cx, Pf::PerformanceClass));
    } else if is(Pf::ObserverClass) {
        return Ok(observe::classes(cx, d)?[0]);
    } else if is(Pf::ListClass) {
        return Ok(observe::classes(cx, d)?[1]);
    } else if is(Pf::MarkClass) {
        entry::Class::Mark
    } else if is(Pf::MeasureClass) {
        entry::Class::Measure
    } else if is(Pf::ResourceClass) {
        entry::Class::Resource
    } else {
        entry::Class::Entry
    };
    of.class(cx, d)
}

/// Makes the record, and the object that shows it to `K.mods`.
pub(super) fn make_record<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let d = Data::make::<{ Pf::Len as usize }>(cx);
    d.put(cx, Pf::Keep, k)?;
    let names = [
        (Pf::Handle, "#handle"),
        (Pf::Window, "#window"),
        (Pf::Entry, "#entry"),
        (Pf::Observer, "#observer"),
        (Pf::List, "#list"),
        (Pf::Brand, "#performance"),
        (Pf::Context, "#context"),
    ];
    for (at, name) in names {
        let name = cx.new_private_name(name);
        d.put(cx, at, name.value())?;
    }
    let types = texts(cx, &TYPES.map(|(name, _)| name))?;
    if !cx.set_own_integrity(types, true)? {
        cx.set_elements_integrity(types, true);
    }
    d.put(cx, Pf::Types, types)?;
    for (at, proto, class) in [
        (Pf::Marks, IntrinsicId::MapPrototype, ObjectClass::Map),
        (Pf::Observers, IntrinsicId::SetPrototype, ObjectClass::Set),
        (Pf::Pending, IntrinsicId::SetPrototype, ObjectClass::Set),
    ] {
        let proto = cx.intrinsic(proto);
        let made = cx.new_collection(proto, class);
        d.put(cx, at, made)?;
    }
    for at in [Pf::MarkList, Pf::MeasureList, Pf::ResourceList] {
        let list = cx.new_array();
        d.put(cx, at, list)?;
    }
    performance::make(cx, d)?;
    let o = cx.new_object();
    cx.define_host_members(o, holder, d.value())?;
    Ok(o.into())
}

/// The record of this module in the realm of `k`.
fn data<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Data<'s>> {
    let holder = get(cx, k, RECORD)?;
    let data = js::get(cx, holder, "data")?;
    match Data::from(data) {
        Some(d) => Ok(d),
        None => Err(cx.throw_type_error("ep9_rt: the record of node:perf_hooks is broken")),
    }
}

/// The object `performance` of the realm of `k`.
pub(crate) fn object<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let d = data(cx, k)?;
    Ok(d.item(cx, Pf::Object))
}

/// Item `i` of a record or a list.
fn item_of<'s>(cx: &Cx<'s>, list: Local<'s, JsArray>, i: u64) -> Local<'s> {
    cx.dense_element(list, i).unwrap_or(Local::undefined())
}

fn texts<'s>(cx: &mut Cx<'s>, all: &[&str]) -> JsResult<Local<'s, JsArray>> {
    let out = cx.new_array();
    for (i, text) in (0..).zip(all) {
        let text = cx.key(text).value();
        cx.create_data_property_index_or_throw(out, i, text)?;
    }
    Ok(out)
}

/// `performance.now()`.
fn now(cx: &mut Cx<'_>) -> JsResult<f64> {
    Ok(shared(cx)?.proc.start.elapsed().as_secs_f64() * 1000.0)
}

/// `${name} ${inspect(shown, options with one level less)}`; below the last level `[name]`.
fn show<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    name: &str,
    shown: impl FnOnce(&mut Cx<'s>) -> JsResult<Local<'s, JsObject>>,
) -> JsResult<Local<'s>> {
    let options = args.get(1);
    if event::below_zero(cx, args.get(0))? {
        // (node gives the object back. Its state is in own properties there, so its short form is a name)
        let (name, kind) = (
            cx.new_string(&format!("[{name}]"))?,
            cx.new_string("special")?,
        );
        let stylize = js::get(cx, options, "stylize")?;
        return match stylize.is_callable() {
            true => cx.call(stylize, options, &[name.into(), kind.into()]),
            false => Ok(this),
        };
    }
    let depth = event::less_depth(cx, options, true)?;
    let options = event::with_depth(cx, options, depth)?;
    let shown = shown(cx)?;
    let name = cx.new_string(name)?;
    event::named_text(cx, name.into(), shown, options)
}

// ---- the module ------------------------------------------------------------------------------------------

const GC_MAJOR: i32 = 4;
const GC_MINOR: i32 = 1;
const GC_FORCED: i32 = 4;

/// `constants`.
const CONSTANTS: [(&str, i32); 12] = [
    ("NODE_PERFORMANCE_GC_MAJOR", GC_MAJOR),
    ("NODE_PERFORMANCE_GC_MINOR", GC_MINOR),
    ("NODE_PERFORMANCE_GC_MINOR_MARK_SWEEP", 2),
    ("NODE_PERFORMANCE_GC_INCREMENTAL", 8),
    ("NODE_PERFORMANCE_GC_WEAKCB", 16),
    ("NODE_PERFORMANCE_GC_FLAGS_NO", 0),
    ("NODE_PERFORMANCE_GC_FLAGS_CONSTRUCT_RETAINED", 2),
    ("NODE_PERFORMANCE_GC_FLAGS_FORCED", GC_FORCED),
    (
        "NODE_PERFORMANCE_GC_FLAGS_SYNCHRONOUS_PHANTOM_PROCESSING",
        8,
    ),
    ("NODE_PERFORMANCE_GC_FLAGS_ALL_AVAILABLE_GARBAGE", 16),
    ("NODE_PERFORMANCE_GC_FLAGS_ALL_EXTERNAL_MEMORY", 32),
    ("NODE_PERFORMANCE_GC_FLAGS_SCHEDULE_IDLE", 64),
];

/// The names of the exports.
pub(crate) const NAMES: [&str; 15] = [
    "Performance",
    "PerformanceEntry",
    "PerformanceMark",
    "PerformanceMeasure",
    "PerformanceObserver",
    "PerformanceObserverEntryList",
    "PerformanceResourceTiming",
    "monitorEventLoopDelay",
    "eventLoopUtilization",
    "timerify",
    "createHistogram",
    "createSlidingWindowHistogram",
    "importHistogram",
    "performance",
    "constants",
];

const CLASSES: [&str; 7] = [
    "Performance",
    "PerformanceEntry",
    "PerformanceMark",
    "PerformanceMeasure",
    "PerformanceObserver",
    "PerformanceObserverEntryList",
    "PerformanceResourceTiming",
];

/// The functions; those with no body here are the members of `performance`.
const FUNCTIONS: [(&str, Option<(HostFn, u32)>); 6] = [
    ("monitorEventLoopDelay", Some((histogram::monitor, 0))),
    ("eventLoopUtilization", None),
    ("timerify", None),
    ("createHistogram", Some((histogram::create, 0))),
    (
        "createSlidingWindowHistogram",
        Some((histogram::create_window, 1)),
    ),
    ("importHistogram", Some((histogram::import, 1))),
];

/// Makes the exports of `node:perf_hooks`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let holder = get(cx, k, RECORD)?;
    let d = data(cx, k)?;
    let performance = d.item(cx, Pf::Object);
    let o = cx.new_object();
    for name in CLASSES {
        let class = js::get(cx, holder, name)?;
        cx.create_data_property_or_throw(o, name, class)?;
    }
    for (name, steps) in FUNCTIONS {
        let f = match steps {
            Some((f, length)) => cx.new_builtin_closure(f, name, length, d.value()).into(),
            None => js::get(cx, performance, name)?,
        };
        cx.create_data_property_or_throw(o, name, f)?;
    }
    cx.create_data_property_or_throw(o, "performance", performance)?;
    let constants = cx.new_object();
    for (name, n) in CONSTANTS {
        let fixed = PropertyDescriptor::data(Local::int32(n), false, true, false);
        cx.define_property_or_throw(constants, name, fixed)?;
    }
    let fixed = PropertyDescriptor::data(constants.into(), false, true, false);
    cx.define_property_or_throw(o, "constants", fixed)?;
    Ok(o.into())
}

// ---- the globals -----------------------------------------------------------------------------------------

/// The 7 classes as lazy globals.
pub(crate) const GLOBALS: [LazyGlobal; 7] = [
    (lazy_names!("PerformanceEntry"), global::<1>),
    (lazy_names!("PerformanceMark"), global::<2>),
    (lazy_names!("PerformanceMeasure"), global::<3>),
    (lazy_names!("PerformanceObserver"), global::<4>),
    (lazy_names!("PerformanceObserverEntryList"), global::<5>),
    (lazy_names!("PerformanceResourceTiming"), global::<6>),
    (lazy_names!("Performance"), global::<0>),
];

fn global<'s, const AT: usize>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = CLASSES.get(AT).copied().unwrap_or_default();
    event_target::global_value(cx, &args, name, RECORD)
}

// ---- eventLoopUtilization --------------------------------------------------------------------------------

/// `performance.eventLoopUtilization(util1, util2)` (node's
/// lib/internal/perf/event_loop_utilization.js): `{ idle, active, utilization }` of the loop in ms.
pub(crate) fn event_loop_utilization<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let rt = shared(cx)?;
    let start = match rt.lp.started() {
        Some(t) => t.saturating_duration_since(rt.proc.start).as_secs_f64() * 1000.0,
        None => 0.0,
    };
    let idle = rt.lp.idle_ms();
    let values = utilization(cx, start, idle, args.get(0), args.get(1))?;
    Ok(d.new_like(cx, Pf::LoopLike, &UTILIZATION, &values)?.into())
}

/// The members of `eventLoopUtilization()`.
pub(super) const UTILIZATION: [&str; 3] = ["idle", "active", "utilization"];

/// The values of [`UTILIZATION`], node's `internalEventLoopUtilization`: `start` and `idle` in ms, `start` from the time origin on.
pub(super) fn utilization<'s>(
    cx: &mut Cx<'s>,
    start: f64,
    idle: f64,
    util1: Local<'s>,
    util2: Local<'s>,
) -> JsResult<[Local<'s>; 3]> {
    let read = |cx: &mut Cx<'s>, u: Local<'s>| -> JsResult<(f64, f64)> {
        let (idle, active) = (cx.get_v(u, "idle")?, cx.get_v(u, "active")?);
        Ok((cx.to_number(idle)?, cx.to_number(active)?))
    };
    let (idle, active, part) = if start <= 0.0 {
        (0.0, 0.0, 0.0)
    } else {
        let (idle, active) = if cx.to_boolean(util2) {
            let ((i1, a1), (i2, a2)) = (read(cx, util1)?, read(cx, util2)?);
            (i1 - i2, a1 - a2)
        } else {
            let now = shared(cx)?.proc.start.elapsed().as_secs_f64() * 1000.0;
            let active = (now - start - idle).max(0.0);
            if cx.to_boolean(util1) {
                let (i1, a1) = read(cx, util1)?;
                (idle - i1, active - a1)
            } else {
                (idle, active)
            }
        };
        (idle, active, active / (idle + active))
    };
    Ok([idle, active, part].map(Local::number))
}
