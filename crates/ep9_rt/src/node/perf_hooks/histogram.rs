//! The histograms of `node:perf_hooks`: a port of node's lib/internal/histogram.js and
//! lib/internal/perf/event_loop_delay.js (v24.22.1, MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  Histogram             #handle ─► a number ─► [`State`] ─► the histogram (`hdr.rs`), which a clone in another
//!   ├ RecordableHistogram                                     thread has too
//!   └ ELDHistogram        enable() ─► a probe of the loop ─► record the time between two ticks
//!  SlidingWindowHistogram #window ─► a number ─► [`State`] ─► the window
//! ```
//!
//! The number has the kind of the object in its low bits ([`Kind`]), so a method needs one lookup.

use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex, PoisonError};

use ep9_vm::{
    Args, Cx, HostTable, IntrinsicId, JsObject, JsResult, Local, ObjectClass, WeakId,
    WellKnownSymbol,
};

use super::super::errors::validate;
use super::super::errors::{self, Code, Text};
use super::super::event_target::data::Data;
use super::super::event_target::{INSPECT, event, fail, js};
use super::super::{pool, shared};
use super::hdr::{Hdr, Hist, HistScale, Shared, Window, open, open_both};
use super::stats::{self, Density, Spread};
use super::{FILE, Pf, cbor};
use crate::keep;
use crate::loop_::Task;
use crate::web::buffer_source;

// ---- the histograms of a runtime -------------------------------------------------------------------------

#[derive(Default)]
pub(super) struct Hists {
    live: RefCell<Live>,
    /// How many `ELDHistogram` objects currently hold an active loop probe.
    active_probes: Cell<usize>,
    /// `gc()` ran while active probes remained; recheck at turn end once JS frames unwind.
    gc_recheck: Cell<bool>,
    /// The answers of `qrde` that a thread made.
    densities: RefCell<std::collections::HashMap<u32, Place>>,
}

impl Hists {
    pub(super) fn has_active_probes(&self) -> bool {
        self.active_probes.get() > 0
    }

    pub(super) fn mark_gc_recheck(&self) {
        if self.active_probes.get() > 0 {
            self.gc_recheck.set(true);
        }
    }

    pub(super) fn take_gc_recheck(&self) -> bool {
        self.gc_recheck.replace(false)
    }
}

type Place = Arc<Mutex<Option<(Density, i64, usize)>>>;

#[derive(Default)]
struct Live {
    /// The entry of the number n is at n.
    list: Vec<Option<Entry>>,
    free: Vec<usize>,
    count: usize,
    /// At this count the next new entry looks for dead objects.
    sweep_at: usize,
}

struct Entry {
    weak: WeakId,
    weight: usize,
    what: What,
    /// Of `monitorEventLoopDelay`: the ms between two ticks (0: each iteration of the loop), and the probe of the loop
    /// while it measures.
    every: Cell<u64>,
    probe: Cell<Option<u32>>,
}

enum What {
    Hist(Shared),
    Window(Box<Window>),
}

/// What an object is.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Kind {
    /// A snapshot, or a clone of a histogram that is not recordable.
    Plain = 0,
    Recordable = 1,
    /// Of `monitorEventLoopDelay`: with the probes of a timer, or of each iteration.
    Delay = 2,
    Window = 3,
}

const KIND_BITS: u32 = 2;
/// The least count of objects that makes a look for dead ones.
const FIRST_SWEEP: usize = 32;

impl Live {
    fn put(&mut self, entry: Entry) -> usize {
        self.count += 1;
        let at = self.free.pop().unwrap_or(self.list.len());
        match self.list.get_mut(at) {
            Some(place) => *place = Some(entry),
            None => self.list.push(Some(entry)),
        }
        at
    }

    fn take(&mut self, at: usize) -> Option<Entry> {
        let entry = self.list.get_mut(at)?.take()?;
        self.free.push(at);
        self.count -= 1;
        Some(entry)
    }
}

/// Frees what the dead objects had, if there are many new ones.
fn sweep(cx: &mut Cx<'_>, rt: &crate::state::Shared) {
    let hists = &rt.perf.hists;
    if hists.live.borrow().count < hists.live.borrow().sweep_at.max(FIRST_SWEEP) {
        return;
    }
    sweep_dead(cx, rt);
}

/// Sweeps dead weak `ELDHistogram` probes after GC / turn end, even when `live.count < FIRST_SWEEP`.
pub(crate) fn sweep_probes(cx: &mut Cx<'_>, rt: &crate::state::Shared) {
    if rt.perf.hists.active_probes.get() == 0 {
        return;
    }
    sweep_dead(cx, rt);
}

fn sweep_dead(cx: &mut Cx<'_>, rt: &crate::state::Shared) {
    let hists = &rt.perf.hists;
    let dead: Vec<usize> = {
        let live = hists.live.borrow();
        let all = live.list.iter().enumerate();
        // (the probe of an object that nobody has measures on, as node's handle does until its end)
        all.filter_map(|(at, entry)| {
            let entry = entry.as_ref()?;
            cx.weak_value(entry.weak).is_none().then_some(at)
        })
        .collect()
    };
    for at in dead {
        let entry = hists.live.borrow_mut().take(at);
        if let Some(entry) = entry {
            if let Some(probe) = entry.probe.get() {
                rt.lp.remove_probe(probe);
                hists
                    .active_probes
                    .set(hists.active_probes.get().saturating_sub(1));
            }
            cx.drop_weak(entry.weak);
            cx.remove_external_bytes(entry.weight);
        }
    }
    let mut live = hists.live.borrow_mut();
    live.sweep_at = live.count * 2;
}

/// A new object of `proto` for `what`.
fn make<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    proto: Local<'s, JsObject>,
    what: What,
    kind: Kind,
) -> JsResult<Local<'s, JsObject>> {
    let rt = shared(cx)?;
    sweep(cx, &rt);
    let weight = match &what {
        What::Hist(h) => open(h).hdr.weight(),
        What::Window(w) => w.weight(),
    };
    let weight = if cx.add_external_bytes(weight) {
        weight
    } else {
        0
    };
    let name = d.key(
        cx,
        if kind == Kind::Window {
            Pf::Window
        } else {
            Pf::Handle
        },
    )?;
    // (the number is known before the object is there: the entry comes second)
    let at = {
        let live = rt.perf.hists.live.borrow();
        live.free.last().copied().unwrap_or(live.list.len())
    };
    let word = Local::number(((at << KIND_BITS) | kind as usize) as f64);
    let o = cx.new_private_object(proto, name, word);
    let entry = Entry {
        weak: cx.new_weak(o, 0),
        weight,
        what,
        every: Cell::new(0),
        probe: Cell::new(None),
    };
    rt.perf.hists.live.borrow_mut().put(entry);
    Ok(o)
}

/// The number and the kind of a histogram; `None` for any other value.
fn word_of<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    v: Local<'s>,
    item: Pf,
) -> JsResult<Option<(usize, u8)>> {
    let name = d.key(cx, item)?;
    let word = cx.private_get(v, name).and_then(|w| w.as_number());
    Ok(word.map(|w| (w as usize >> KIND_BITS, (w as usize & 3) as u8)))
}

fn lost(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    cx.throw_type_error("ep9_rt: a histogram with no counts")
}

/// The histogram of `v`, and its kind; `None` for any other value.
pub(crate) fn find<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    v: Local<'s>,
) -> JsResult<Option<(Shared, Kind)>> {
    let Some((at, kind)) = word_of(cx, d, v, Pf::Handle)? else {
        return Ok(None);
    };
    let kind = match kind {
        0 => Kind::Plain,
        1 => Kind::Recordable,
        _ => Kind::Delay,
    };
    let rt = shared(cx)?;
    let live = rt.perf.hists.live.borrow();
    match live.list.get(at).and_then(Option::as_ref) {
        Some(Entry {
            what: What::Hist(h),
            ..
        }) => Ok(Some((Arc::clone(h), kind))),
        _ => Err(lost(cx)),
    }
}

/// Runs `f` with the histogram of the receiver.
fn with<'s, R>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    f: impl FnOnce(&mut Hist) -> R,
) -> JsResult<R> {
    let d = Data::of(cx, args)?;
    let Some((at, _)) = word_of(cx, d, this, Pf::Handle)? else {
        return Err(fail::invalid_this(cx, "Histogram"));
    };
    let rt = shared(cx)?;
    let live = rt.perf.hists.live.borrow();
    match live.list.get(at).and_then(Option::as_ref) {
        Some(Entry {
            what: What::Hist(h),
            ..
        }) => Ok(f(&mut open(h))),
        _ => Err(lost(cx)),
    }
}

/// The receiver must be a histogram; then the checks of the arguments come.
fn own<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: &Args<'s>) -> JsResult<(Data<'s>, Shared)> {
    let d = Data::of(cx, args)?;
    match find(cx, d, this)? {
        Some((h, _)) => Ok((d, h)),
        None => Err(fail::invalid_this(cx, "Histogram")),
    }
}

/// The argument `other`, a histogram.
fn other<'s>(cx: &mut Cx<'s>, d: Data<'s>, v: Local<'s>) -> JsResult<Shared> {
    match find(cx, d, v)? {
        Some((h, _)) => Ok(h),
        None => Err(fail::arg_type(cx, "other", "Histogram", v)),
    }
}

/// `{ __proto__: null, [names]: values }`
fn plain<'s>(
    cx: &mut Cx<'s>,
    names: &[&str],
    values: &[Local<'s>],
) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object_with_proto(Local::null());
    for (name, v) in names.iter().zip(values) {
        cx.create_data_property_or_throw(o, *name, *v)?;
    }
    Ok(o)
}

fn new_map<'s>(cx: &mut Cx<'s>) -> Local<'s, JsObject> {
    let proto = cx.intrinsic(IntrinsicId::MapPrototype);
    cx.new_collection(proto, ObjectClass::Map)
}

// ---- class Histogram -------------------------------------------------------------------------------------

/// `Number.MAX_SAFE_INTEGER`.
const SAFE: f64 = 9_007_199_254_740_991.0;

/// The numbers that a getter gives, by their place in the table.
const COUNT: u8 = 0;
const MIN: u8 = 1;
const MAX: u8 = 2;
const EXCEEDS: u8 = 3;
const MEAN: u8 = 4;
const STDDEV: u8 = 5;
const SKEWNESS: u8 = 6;
const KURTOSIS: u8 = 7;
const EWMA_MEAN: u8 = 8;
const EWMA_STDDEV: u8 = 9;
const EWMA_ERRORS: u8 = 10;

fn table(t: &mut HostTable) {
    t.file(FILE);
    t.class("Histogram", 0, new_illegal);
    t.method(INSPECT, 2, inspect);
    t.getter("count", number::<COUNT>);
    t.getter("countBigInt", bigint::<COUNT>);
    t.method("ccdf", 1, ccdf);
    t.method("cdf", 1, cdf);
    t.method("countAt", 1, count_at);
    t.getter("min", number::<MIN>);
    t.getter("minBigInt", bigint::<MIN>);
    t.getter("max", number::<MAX>);
    t.getter("maxBigInt", bigint::<MAX>);
    t.getter("mean", number::<MEAN>);
    t.method("meanCI", 0, mean_ci);
    t.getter("exceeds", number::<EXCEEDS>);
    t.getter("exceedsBigInt", bigint::<EXCEEDS>);
    t.method("export", 0, export);
    t.getter("ewmaMean", number::<EWMA_MEAN>);
    t.getter("ewmaStddev", number::<EWMA_STDDEV>);
    t.getter("ewmaErrorRate", number::<EWMA_ERRORS>);
    t.method("burnRate", 1, burn_rate);
    t.method("ksTest", 1, ks_test);
    t.method("welchTest", 1, welch_test);
    t.method("mannWhitneyTest", 1, mann_whitney_test);
    t.method("cohensD", 1, cohens_d);
    t.method("cliffsD", 1, cliffs_d);
    t.getter("kurtosis", number::<KURTOSIS>);
    t.method("linearBuckets", 1, linear_buckets);
    t.method("logBuckets", 2, log_buckets);
    t.getter("skewness", number::<SKEWNESS>);
    t.getter("stddev", number::<STDDEV>);
    t.method("percentile", 1, percentile::<false>);
    t.method("percentileBigInt", 1, percentile::<true>);
    t.method("percentileCI", 1, percentile_ci);
    t.getter("percentiles", percentiles::<false>);
    t.getter("percentilesBigInt", percentiles::<true>);
    t.method("percentilesAt", 1, percentiles_at);
    t.method("qrde", 0, qrde);
    t.method("reset", 0, reset);
    t.method("toJSON", 0, to_json);
}

fn recordable_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("RecordableHistogram", 0, new_illegal);
    t.method("record", 1, record);
    t.method("recordDelta", 0, record_delta);
    t.method("recordCorrected", 2, record_corrected);
    t.method("subtract", 1, combine::<false>);
    t.method("add", 1, combine::<true>);
}

fn delay_table(t: &mut HostTable) {
    t.file("node:internal/perf/event_loop_delay");
    t.class("ELDHistogram", 0, new_illegal);
    t.method("enable", 0, enable);
    t.method("disable", 0, disable);
    t.method(WellKnownSymbol::DISPOSE, 0, |cx, this, _, _| {
        let f = js::get(cx, this, "disable")?;
        fail::call(cx, f, this, &[], "this.disable")?;
        Ok(Local::undefined())
    });
}

fn window_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("SlidingWindowHistogram", 0, new_illegal);
    t.method("record", 1, window_record);
    t.method("snapshot", 0, window_snapshot);
    t.method("reset", 0, window_reset);
}

/// The prototype object of a class, which is made at its first use.
fn proto_of<'s>(cx: &mut Cx<'s>, d: Data<'s>, kind: Kind) -> JsResult<Local<'s, JsObject>> {
    let (item, table) = match kind {
        Kind::Plain => (Pf::HistProto, table as ep9_vm::HostTableFn),
        Kind::Recordable => (Pf::RecordableProto, recordable_table as ep9_vm::HostTableFn),
        Kind::Delay => (Pf::DelayProto, delay_table as ep9_vm::HostTableFn),
        Kind::Window => (Pf::WindowProto, window_table as ep9_vm::HostTableFn),
    };
    if let Some(made) = d.item(cx, item).as_object() {
        return Ok(made);
    }
    let parent = match kind {
        Kind::Plain | Kind::Window => None,
        Kind::Recordable | Kind::Delay => {
            let above = proto_of(cx, d, Kind::Plain)?;
            js::get(cx, above, "constructor")?.as_function()
        }
    };
    let class = cx.new_host_class(table, d.value(), parent)?;
    let proto = js::get(cx, class, "prototype")?;
    d.put(cx, item, proto)?;
    d.object(cx, item)
}

/// The constructors: no program can call one.
pub(super) fn new_illegal<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if nt.is_undefined() {
        let callee = args.callee();
        let name = js::get(cx, callee, "name")?;
        let name = cx.to_rust_string(name)?;
        return Err(fail::no_new(cx, &args, &name));
    }
    Err(fail::illegal_constructor(cx))
}

/// A Histogram or a RecordableHistogram for `h` (node's `ClonedHistogram`, `ClonedRecordableHistogram`).
pub(crate) fn of_shared<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    h: Shared,
    kind: Kind,
) -> JsResult<Local<'s, JsObject>> {
    let proto = proto_of(cx, d, kind)?;
    let o = make(cx, d, proto, What::Hist(h), kind)?;
    if kind == Kind::Recordable {
        // (`histogram.constructor = RecordableHistogram`)
        let class = js::get(cx, proto, "constructor")?;
        cx.create_data_property_or_throw(o, "constructor", class)?;
    }
    Ok(o)
}

impl Hists {
    /// The program has made no histogram.
    fn is_empty(&self) -> bool {
        self.live.borrow().list.is_empty()
    }
}

/// A histogram on its way to another thread: both ends have the same counts.
#[derive(Clone)]
pub(crate) struct Sent(Shared, Kind);

/// What the writer of messages does with an object.
pub(crate) enum OnWire {
    /// It is none of ours.
    Other,
    Refused,
    Histogram(Sent),
}

/// `private`: the object has a private element. So has each histogram.
pub(crate) fn to_wire<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    o: Local<'s, JsObject>,
    private: bool,
) -> JsResult<OnWire> {
    if !private || shared(cx)?.perf.hists.is_empty() {
        return Ok(OnWire::Other);
    }
    let d = super::data(cx, k)?;
    if word_of(cx, d, o.into(), Pf::Window)?.is_some() {
        return Ok(OnWire::Refused);
    }
    Ok(match find(cx, d, o.into())? {
        // (the clone of a histogram that measures a delay has no switch)
        Some((h, Kind::Recordable)) => OnWire::Histogram(Sent(h, Kind::Recordable)),
        Some((h, _)) => OnWire::Histogram(Sent(h, Kind::Plain)),
        None => OnWire::Other,
    })
}

pub(crate) fn from_wire<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    sent: &Sent,
) -> JsResult<Local<'s>> {
    let d = super::data(cx, k)?;
    Ok(of_shared(cx, d, Arc::clone(&sent.0), sent.1)?.into())
}

fn number<'s, const WHAT: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = with(cx, this, &args, |h| {
        let e = &h.ewma;
        match WHAT {
            COUNT => h.hdr.total as f64,
            MIN => h.hdr.min() as f64,
            MAX => h.hdr.max() as f64,
            EXCEEDS => h.exceeds as f64,
            MEAN => h.hdr.mean(),
            STDDEV => h.hdr.deviation(),
            SKEWNESS => h.hdr.skewness(),
            KURTOSIS => h.hdr.kurtosis(),
            EWMA_MEAN => e.mean,
            EWMA_STDDEV => e.variance.sqrt(),
            _ => e.errors,
        }
    })?;
    Ok(Local::number(n))
}

fn bigint<'s, const WHAT: u8>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = with(cx, this, &args, |h| match WHAT {
        COUNT => i128::from(h.hdr.total),
        MIN => i128::from(h.hdr.min()),
        MAX => i128::from(h.hdr.max()),
        _ => i128::from(h.exceeds),
    })?;
    cx.bigint_from_i128(n)
}

/// `validateNumber(value, 'value')`, as the whole number that node's C++ makes of it.
fn value_arg<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<i64> {
    Ok(validate::number(cx, v, "value".into(), None, None)? as i64)
}

fn cdf<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, h) = own(cx, this, &args)?;
    let v = value_arg(cx, args.get(0))?;
    Ok(Local::number(open(&h).hdr.cdf(v)))
}

fn ccdf<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, h) = own(cx, this, &args)?;
    let v = value_arg(cx, args.get(0))?;
    Ok(Local::number(1.0 - open(&h).hdr.cdf(v)))
}

fn count_at<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, h) = own(cx, this, &args)?;
    let v = value_arg(cx, args.get(0))?;
    Ok(Local::number(open(&h).hdr.count_at(v) as f64))
}

/// A number between 0 and 1, and neither of them.
fn between<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<f64> {
    let n = validate::number(cx, v, name.into(), None, None)?;
    if n > 0.0 && n < 1.0 {
        return Ok(n);
    }
    Err(fail::out_of_range(cx, name, "> 0 && < 1", v))
}

/// `options.confidence`, 0.95 with no options.
fn confidence<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<f64> {
    if options.is_undefined() {
        return Ok(0.95);
    }
    validate::object(cx, options, "options".into(), 0)?;
    let v = js::get(cx, options, "confidence")?;
    if v.is_undefined() {
        return Ok(0.95);
    }
    between(cx, v, "options.confidence")
}

fn mean_ci<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, h) = own(cx, this, &args)?;
    let confidence = confidence(cx, args.get(0))?;
    let all = stats::mean_ci(&open(&h).hdr, confidence).map(Local::number);
    Ok(plain(cx, &["mean", "lower", "upper"], &all)?.into())
}

fn export<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let bytes = with(cx, this, &args, |h| cbor::export(h))?;
    Ok(new_bytes(cx, IntrinsicId::Uint8ArrayPrototype, &bytes, 1)?.into())
}

/// A TypedArray with a copy of `bytes`, whose elements have `size` bytes.
fn new_bytes<'s>(
    cx: &mut Cx<'s>,
    proto: IntrinsicId,
    bytes: &[u8],
    size: usize,
) -> JsResult<Local<'s, JsObject>> {
    let buffer_proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    let proto = cx.intrinsic(proto);
    let element = match size {
        1 => super::UINT8,
        _ => super::FLOAT64,
    };
    let view = cx.new_typed_array_of(buffer_proto, proto, element, (bytes.len() / size) as u64)?;
    let buffer = cx.typed_array_buffer(view)?;
    cx.write_buffer_bytes(buffer, 0, bytes)?;
    Ok(view)
}

fn burn_rate<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, h) = own(cx, this, &args)?;
    let target = between(cx, args.get(0), "sloTarget")?;
    Ok(Local::number(open(&h).ewma.errors / (1.0 - target)))
}

/// Runs `f` with this histogram and the argument `other`; `same` is the answer for one and the same.
fn compare<'s, R>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    same: R,
    f: impl FnOnce(&Hdr, &Hdr, f64) -> R,
    takes_options: bool,
) -> JsResult<R> {
    let (d, a) = own(cx, this, args)?;
    let b = other(cx, d, args.get(0))?;
    let confidence = match takes_options {
        true => confidence(cx, args.get(1))?,
        false => 0.0,
    };
    Ok(match open_both(&a, &b) {
        Some((a, b)) => f(&a.hdr, &b.hdr, confidence),
        None => same,
    })
}

fn ks_test<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = compare(cx, this, &args, 0.0, |a, b, _| stats::ks_test(a, b), false)?;
    Ok(Local::number(n))
}

fn cohens_d<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = compare(cx, this, &args, 0.0, |a, b, _| stats::cohens_d(a, b), false)?;
    Ok(Local::number(n))
}

fn cliffs_d<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = compare(cx, this, &args, 0.0, |a, b, _| stats::cliffs_d(a, b), false)?;
    Ok(Local::number(n))
}

fn welch_test<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let [t, df, p, lower, upper] =
        compare(cx, this, &args, stats::NO_WELCH, stats::welch_test, true)?.map(Local::number);
    let interval = plain(cx, &["lower", "upper"], &[lower, upper])?;
    let names = [
        "tStatistic",
        "degreesOfFreedom",
        "pValue",
        "confidenceInterval",
    ];
    Ok(plain(cx, &names, &[t, df, p, interval.into()])?.into())
}

fn mann_whitney_test<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let same = [0.0, 0.0, 1.0];
    let all = compare(
        cx,
        this,
        &args,
        same,
        |a, b, _| stats::mann_whitney(a, b),
        false,
    )?;
    let all = all.map(Local::number);
    Ok(plain(cx, &["uStatistic", "zScore", "pValue"], &all)?.into())
}

/// A Map of the counts up to each level.
fn buckets<'s>(
    cx: &mut Cx<'s>,
    h: &Shared,
    first: i64,
    next: impl Fn(i64) -> i64,
) -> JsResult<Local<'s>> {
    let map = new_map(cx);
    let h = open(h);
    let mut n = 0u32;
    h.hdr.steps(first, next, |value, count| {
        n = n.wrapping_add(1);
        if n.is_multiple_of(4096) {
            cx.poll_interrupt()?;
        }
        let (value, count) = (Local::number(value as f64), Local::number(count as f64));
        cx.collection_set(map, ObjectClass::Map, value, count)
    })?;
    Ok(map.into())
}

fn linear_buckets<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, h) = own(cx, this, &args)?;
    let step = validate::integer(cx, args.get(0), "stepSize".into(), (1.0, SAFE))? as i64;
    buckets(cx, &h, step, |level| level.saturating_add(step))
}

fn log_buckets<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, h) = own(cx, this, &args)?;
    let first = validate::integer(cx, args.get(0), "firstBucket".into(), (1.0, SAFE))? as i64;
    let base = validate::number(cx, args.get(1), "base".into(), None, None)?;
    if base <= 1.0 {
        return Err(fail::out_of_range(cx, "base", "> 1", args.get(1)));
    }
    // (node takes the whole part of the base, so it never ends for one below 2)
    buckets(cx, &h, first, |level| {
        let next = if base < 2.0 {
            level as f64 * base
        } else {
            level as f64 * base.trunc()
        };
        (next as i64).max(level.saturating_add(1))
    })
}

/// A percentile above 0, up to 100.
fn percent_arg<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<f64> {
    let n = validate::number(cx, v, name.into(), None, None)?;
    if n > 0.0 && n <= 100.0 {
        return Ok(n);
    }
    Err(fail::out_of_range(cx, name, "> 0 && <= 100", v))
}

fn whole<'s>(cx: &mut Cx<'s>, n: i64, as_bigint: bool) -> JsResult<Local<'s>> {
    match as_bigint {
        true => cx.bigint_from_i128(i128::from(n)),
        false => Ok(Local::number(n as f64)),
    }
}

fn percentile<'s, const BIG: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, h) = own(cx, this, &args)?;
    let percent = percent_arg(cx, args.get(0), "percentile")?;
    let n = open(&h).hdr.percentile(percent);
    whole(cx, n, BIG)
}

fn percentile_ci<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, h) = own(cx, this, &args)?;
    let percent = percent_arg(cx, args.get(0), "percentile")?;
    let confidence = confidence(cx, args.get(1))?;
    let all = stats::percentile_ci(&open(&h).hdr, percent, confidence);
    let all = all.map(|n| Local::number(n as f64));
    Ok(plain(cx, &["value", "lower", "upper"], &all)?.into())
}

fn percentiles<'s, const BIG: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let all = with(cx, this, &args, |h| h.hdr.percentiles())?;
    let map = new_map(cx);
    for (percent, n) in all {
        let n = whole(cx, n, BIG)?;
        cx.collection_set(map, ObjectClass::Map, Local::number(percent), n)?;
    }
    Ok(map.into())
}

fn percentiles_at<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, h) = own(cx, this, &args)?;
    let list = args.get(0);
    validate::array(cx, list, "percentiles".into())?;
    let list = cx.to_object(list)?;
    let mut percents = Vec::new();
    for i in 0..length(cx, list)? {
        let v = cx.get_index(list, i)?;
        percents.push(percent_arg(cx, v, &format!("percentiles[{i}]"))?);
    }
    percents.sort_by(f64::total_cmp);
    let values = open(&h).hdr.percentiles_at(&percents);
    let map = new_map(cx);
    for (percent, n) in percents.into_iter().zip(values) {
        let (percent, n) = (Local::number(percent), Local::number(n as f64));
        cx.collection_set(map, ObjectClass::Map, percent, n)?;
    }
    Ok(map.into())
}

fn length<'s>(cx: &mut Cx<'s>, list: Local<'s, JsObject>) -> JsResult<u64> {
    let n = cx.get(list, "length")?;
    cx.to_length(n)
}

fn reset<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    with(cx, this, &args, Hist::reset)?;
    Ok(Local::undefined())
}

/// The members that `inspect` shows; `toJSON` has the 3 of the moving averages too.
const SHOWN: [&str; 9] = [
    "min",
    "max",
    "mean",
    "exceeds",
    "stddev",
    "skewness",
    "kurtosis",
    "count",
    "percentiles",
];
const IN_JSON: [&str; 11] = [
    "count",
    "min",
    "max",
    "mean",
    "exceeds",
    "stddev",
    "skewness",
    "kurtosis",
    "ewmaMean",
    "ewmaStddev",
    "ewmaErrorRate",
];

fn members<'s>(cx: &mut Cx<'s>, this: Local<'s>, names: &[&str]) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object();
    for name in names {
        let v = js::get(cx, this, name)?;
        cx.create_data_property_or_throw(o, *name, v)?;
    }
    Ok(o)
}

fn inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let is_recordable = match word_of(cx, d, this, Pf::Handle)? {
        Some((_, kind)) => kind == Kind::Recordable as u8,
        None => false,
    };
    // (below the last level node gives the object itself, which shows the name of its class)
    let name = match is_recordable && event::below_zero(cx, args.get(0))? {
        true => "RecordableHistogram",
        false => "Histogram",
    };
    super::show(cx, this, &args, name, |cx| members(cx, this, &SHOWN))
}

fn to_json<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let json = members(cx, this, &IN_JSON)?;
    let all = with(cx, this, &args, |h| h.hdr.percentiles())?;
    let percentiles = cx.new_object();
    for (percent, n) in all {
        let key = cx.to_property_key(Local::number(percent))?;
        cx.create_data_property_or_throw(percentiles, key, Local::number(n as f64))?;
    }
    cx.create_data_property_or_throw(json, "percentiles", percentiles)?;
    Ok(json.into())
}

// ---- qrde ------------------------------------------------------------------------------------------------

const MODES: [&str; 3] = ["none", "hdr", "all"];

/// The probabilities of the options, from 0 to 1.
fn probabilities<'s>(
    cx: &mut Cx<'s>,
    options: Local<'s>,
    bins: Local<'s>,
    list: Local<'s>,
) -> JsResult<Vec<f64>> {
    if list.is_undefined() {
        let count = if bins.is_undefined_or_null() {
            100.0
        } else {
            validate::integer(cx, bins, "options.bins".into(), (1.0, 1000.0))?
        };
        return Ok((0..=count as u32).map(|i| f64::from(i) / count).collect());
    }
    const NAME: &str = "options.probabilities";
    if !bins.is_undefined() {
        let why = "\"bins\" and \"probabilities\" are mutually exclusive";
        return Err(errors::invalid_arg_value(
            cx,
            &"options".into(),
            options,
            &why.into(),
        ));
    }
    validate::array(cx, list, NAME.into())?;
    let all = cx.to_object(list)?;
    let n = length(cx, all)?;
    if n < 2 {
        let why = "must be longer than 2";
        return Err(errors::invalid_arg_value(
            cx,
            &NAME.into(),
            list,
            &why.into(),
        ));
    }
    if n > 1001 {
        let n = Local::number(n as f64);
        return Err(fail::out_of_range(
            cx,
            "options.probabilities.length",
            ">= 2 && <= 1001",
            n,
        ));
    }
    let mut out = Vec::new();
    for i in 0..n {
        let v = cx.get_index(all, i)?;
        let name = format!("{NAME}[{i}]");
        let p = validate::number(cx, v, name.as_str().into(), Some(0.0), Some(1.0))?;
        if out.last().is_some_and(|&last| p <= last) {
            let why = "must be strictly increasing";
            return Err(errors::invalid_arg_value(
                cx,
                &NAME.into(),
                list,
                &why.into(),
            ));
        }
        out.push(p);
    }
    if out.first() != Some(&0.0) || out.last() != Some(&1.0) {
        let why = "must start with 0 and end with 1";
        return Err(errors::invalid_arg_value(
            cx,
            &NAME.into(),
            list,
            &why.into(),
        ));
    }
    Ok(out)
}

/// `qrde(options)`: a promise. A thread of the pool does the work.
fn qrde<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, h) = own(cx, this, &args)?;
    let none = Local::undefined();
    let options = args.get(0);
    let [mut bins, mut list, mut mode, mut cache] = [none; 4];
    if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
        bins = js::get(cx, options, "bins")?;
        list = js::get(cx, options, "probabilities")?;
        mode = js::get(cx, options, "dequantize")?;
        cache = js::get(cx, options, "cache")?;
    }
    let probabilities = probabilities(cx, options, bins, list)?;
    let mut at = 1;
    if !mode.is_undefined() {
        let names = super::texts(cx, &MODES)?;
        validate::one_of(cx, mode, "options.dequantize".into(), names)?;
        let mode = cx.to_rust_string(mode)?;
        at = MODES.iter().position(|m| *m == mode).unwrap_or(1);
    }
    if !cache.is_undefined() {
        validate::boolean(cx, cache, "options.cache".into())?;
    }
    let spread = match at {
        0 => Spread::None,
        1 => Spread::Hdr,
        _ => Spread::All,
    };
    let places = open(&h).places(cache.as_bool() == Some(true));
    let rt = shared(cx)?;
    let k = d.object(cx, Pf::Keep)?;
    let proto = cx.intrinsic(IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let (bytes, count) = (probability_bytes(&probabilities), probabilities.len());
    let given = new_bytes(cx, IntrinsicId::Float64ArrayPrototype, &bytes, 8)?;
    debug_assert_eq!(bytes.len(), count * 8);
    let op = rt.lp.next_id();
    let finish = cx.new_builtin_closure(finish_qrde, "", 2, d.value());
    let mode = cx.key(MODES.get(at).copied().unwrap_or("hdr")).value();
    let op_number = Local::number(f64::from(op));
    let kept = cx.new_record(&[op_number, promise.into(), given.into(), mode]);
    let entry = cx.new_record(&[finish.into(), kept.into()]);
    keep::store(cx, k, op, "HISTOGRAM", entry)?;
    let place = Place::default();
    rt.perf
        .hists
        .densities
        .borrow_mut()
        .insert(op, Arc::clone(&place));
    rt.lp.begin_op(op);
    let waker = rt.lp.waker();
    pool::run(Box::new(move || {
        let density = stats::qrde(&places, &probabilities, spread);
        let done = (density, places.total, places.buckets.len());
        *place.lock().unwrap_or_else(PoisonError::into_inner) = Some(done);
        waker.post(Task::Completion { op, result: Ok(0) });
    }));
    Ok(promise.into())
}

fn probability_bytes(all: &[f64]) -> Vec<u8> {
    all.iter().flat_map(|v| v.to_ne_bytes()).collect()
}

/// The answer for the record `args.get(0)` came. With `args.get(1)` the program ends: nobody gets it.
fn finish_qrde<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    let is_end = args.get(1).as_bool() == Some(true);
    let Some(kept) = args.get(0).as_array().filter(|_| !is_end) else {
        return Ok(none);
    };
    let [op, promise, given, mode] =
        [0, 1, 2, 3].map(|i| cx.dense_element(kept, i).unwrap_or(none));
    let op = cx.to_uint32(op)?;
    let place = shared(cx)?.perf.hists.densities.borrow_mut().remove(&op);
    let done = place.and_then(|p| p.lock().unwrap_or_else(PoisonError::into_inner).take());
    let (Some((density, total, places)), Some(promise)) = (done, promise.as_object()) else {
        return Ok(none);
    };
    let mut lists = [none; 2];
    for (to, from) in lists
        .iter_mut()
        .zip([&density.quantiles, &density.densities])
    {
        let bytes = probability_bytes(from);
        *to = new_bytes(cx, IntrinsicId::Float64ArrayPrototype, &bytes, 8)?.into();
    }
    let [quantiles, densities] = lists;
    let names = [
        "probabilities",
        "quantiles",
        "densities",
        "count",
        "bucketCount",
        "corrections",
        "dequantize",
    ];
    let count = cx.bigint_from_i128(i128::from(total))?;
    let values = [
        given,
        quantiles,
        densities,
        count,
        Local::number(places as f64),
        Local::number(density.corrections as f64),
        mode,
    ];
    let answer = plain(cx, &names, &values)?;
    cx.resolve_pending(promise, answer)?;
    Ok(none)
}

// ---- class RecordableHistogram ---------------------------------------------------------------------------

/// The recordable histogram of the receiver.
fn recordable<'s>(cx: &mut Cx<'s>, d: Data<'s>, v: Local<'s>) -> JsResult<Option<Shared>> {
    let found = find(cx, d, v)?;
    Ok(found.and_then(|(h, kind)| (kind == Kind::Recordable).then_some(h)))
}

/// A value to record: a whole number from 1 on, or a BigInt that is an i64 from 1 on.
fn amount<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str, text: &str) -> JsResult<i64> {
    if cx.is_bigint(v) {
        let n = cx.bigint_to_i128(v).and_then(|n| i64::try_from(n).ok());
        return match n {
            Some(n) if n >= 1 => Ok(n),
            _ => Err(native_range(cx, text)),
        };
    }
    Ok(validate::integer(cx, v, name.into(), (1.0, SAFE))? as i64)
}

/// An `ERR_OUT_OF_RANGE` of node's C++, which has a text of its own.
fn native_range(cx: &mut Cx<'_>, what: &str) -> ep9_vm::Throw {
    let mut text = Text::new();
    text.push(what);
    text.push(" is out of range");
    errors::throw(cx, Code::OutOfRange, text)
}

/// `record(val)`.
fn record<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let Some((at, 1)) = word_of(cx, d, this, Pf::Handle)? else {
        return Err(fail::invalid_this(cx, "RecordableHistogram"));
    };
    let v = args.get(0);
    let n = match v.as_int32() {
        Some(n) if n >= 1 => i64::from(n),
        _ => amount(cx, v, "val", "value")?,
    };
    let rt = shared(cx)?;
    let live = rt.perf.hists.live.borrow();
    if let Some(Some(Entry {
        what: What::Hist(h),
        ..
    })) = live.list.get(at)
    {
        open(h).record(n);
    }
    Ok(Local::undefined())
}

fn record_delta<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let Some(h) = recordable(cx, d, this)? else {
        return Err(fail::invalid_this(cx, "RecordableHistogram"));
    };
    open(&h).record_delta();
    Ok(Local::undefined())
}

fn record_corrected<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let Some(h) = recordable(cx, d, this)? else {
        return Err(fail::invalid_this(cx, "RecordableHistogram"));
    };
    let (v, step) = (args.get(0), args.get(1));
    if cx.is_bigint(v) && !cx.is_bigint(step) {
        return Err(fail::arg_type(cx, "expectedInterval", "bigint", step));
    }
    if !cx.is_bigint(v) {
        validate::integer(cx, v, "val".into(), (1.0, SAFE))?;
        validate::integer(cx, step, "expectedInterval".into(), (1.0, SAFE))?;
    }
    let n = amount(cx, v, "val", "value")?;
    let step = amount(cx, step, "expectedInterval", "expected_interval")?;
    open(&h).record_corrected(n, step);
    Ok(Local::undefined())
}

/// `add(other)` and `subtract(other)`.
fn combine<'s, const ADD: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let Some(a) = recordable(cx, d, this)? else {
        return Err(fail::invalid_this(cx, "RecordableHistogram"));
    };
    let v = args.get(0);
    if v.is_undefined_or_null() {
        js::get(cx, v, "Symbol(kRecordable)")?;
    }
    let Some(b) = recordable(cx, d, v)? else {
        return Err(fail::arg_type(cx, "other", "RecordableHistogram", v));
    };
    match (open_both(&a, &b), ADD) {
        (Some((mut a, b)), true) => a.add(&b),
        (Some((mut a, b)), false) => a.subtract(&b),
        (None, true) => open(&a).double(),
        (None, false) => open(&a).subtract_self(),
    }
    Ok(Local::undefined())
}

// ---- class SlidingWindowHistogram ------------------------------------------------------------------------

fn with_window<'s, R>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    f: impl FnOnce(&mut Window) -> R,
) -> JsResult<R> {
    let d = Data::of(cx, args)?;
    let Some((at, _)) = word_of(cx, d, this, Pf::Window)? else {
        return Err(fail::invalid_this(cx, "SlidingWindowHistogram"));
    };
    let rt = shared(cx)?;
    let mut live = rt.perf.hists.live.borrow_mut();
    match live.list.get_mut(at).and_then(Option::as_mut) {
        Some(Entry {
            what: What::Window(w),
            ..
        }) => Ok(f(w)),
        _ => Err(lost(cx)),
    }
}

fn window_record<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    with_window(cx, this, &args, |_| ())?;
    let n = amount(cx, args.get(0), "val", "value")?;
    with_window(cx, this, &args, |w| w.record(n))?;
    Ok(Local::undefined())
}

fn window_snapshot<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(h) = with_window(cx, this, &args, |w| w.snapshot())? else {
        return Err(lost(cx));
    };
    let d = Data::of(cx, &args)?;
    Ok(of_shared(cx, d, h.shared(), Kind::Plain)?.into())
}

fn window_reset<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    with_window(cx, this, &args, Window::reset)?;
    Ok(Local::undefined())
}

// ---- the functions that make them ------------------------------------------------------------------------

/// `{ lowest, highest }` of the options: a whole number, or a BigInt that is an i64.
fn limit<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str, or: f64) -> JsResult<i64> {
    if v.is_undefined() {
        return Ok(or as i64);
    }
    if cx.is_bigint(v) {
        let n = cx.bigint_to_i128(v).and_then(|n| i64::try_from(n).ok());
        return match n {
            Some(n) if n >= 1 => Ok(n),
            _ => Err(fail::out_of_range(
                cx,
                name,
                ">= 1n && <= 9223372036854775807n",
                v,
            )),
        };
    }
    Ok(validate::integer(cx, v, name.into(), (1.0, SAFE))? as i64)
}

/// `validateHistogramOptions`, with the defaults.
fn sizes<'s>(
    cx: &mut Cx<'s>,
    lowest: Local<'s>,
    highest: Local<'s>,
    figures: Local<'s>,
) -> JsResult<HistScale> {
    let low = limit(cx, lowest, "options.lowest", 1.0)?;
    let high = limit(cx, highest, "options.highest", SAFE)?;
    let least = 2 * i128::from(low);
    if i128::from(high) < least {
        let v = if highest.is_undefined() {
            Local::number(SAFE)
        } else {
            highest
        };
        let range = format!(">= 2 * options.lowest ({least}n)");
        return Err(fail::out_of_range(cx, "options.highest", &range, v));
    }
    let figures = match figures.is_undefined() {
        true => 3.0,
        false => validate::integer(cx, figures, "options.figures".into(), (1.0, 5.0))?,
    };
    Ok(HistScale {
        lowest: low,
        highest: high,
        figures: figures as u32,
        half_life: 0.0,
        threshold: 0,
    })
}

/// `options.name`, a number from 0 on; 0 with none.
fn not_below_zero<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<f64> {
    if v.is_undefined() {
        return Ok(0.0);
    }
    let n = validate::number(cx, v, name.into(), None, None)?;
    if n < 0.0 {
        return Err(fail::out_of_range(cx, name, ">= 0", v));
    }
    Ok(n)
}

fn bad_options(cx: &mut Cx<'_>, what: &str) -> ep9_vm::Throw {
    let mut text = Text::new();
    text.push(what);
    errors::throw(cx, Code::InvalidArgValue, text)
}

/// `createHistogram(options)`.
pub(super) fn create<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let options = args.get(0);
    let mut read = [Local::undefined(); 5];
    if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
        let names = ["lowest", "highest", "figures", "halfLife", "threshold"];
        for (to, name) in read.iter_mut().zip(names) {
            *to = js::get(cx, options, name)?;
        }
    }
    let [lowest, highest, figures, half_life, threshold] = read;
    let mut o = sizes(cx, lowest, highest, figures)?;
    o.half_life = not_below_zero(cx, half_life, "options.halfLife")?;
    o.threshold = not_below_zero(cx, threshold, "options.threshold")? as i64;
    let Some(h) = Hist::new(o) else {
        return Err(bad_options(cx, "Invalid histogram options"));
    };
    Ok(of_shared(cx, d, h.shared(), Kind::Recordable)?.into())
}

/// node's `kMaxChunkDuration`, in ms.
const MOST_TIME: f64 = 18_446_744_073_709.0;

/// `createSlidingWindowHistogram(options)`.
pub(super) fn create_window<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let options = args.get(0);
    validate::object(cx, options, "options".into(), 0)?;
    let mut read = [Local::undefined(); 6];
    let names = [
        "chunks",
        "chunkDuration",
        "recordsPerChunk",
        "lowest",
        "highest",
        "figures",
    ];
    for (to, name) in read.iter_mut().zip(names) {
        *to = js::get(cx, options, name)?;
    }
    let [chunks, time, records, lowest, highest, figures] = read;
    let chunks = validate::integer(cx, chunks, "options.chunks".into(), (1.0, 1024.0))?;
    let o = sizes(cx, lowest, highest, figures)?;
    let by_time = !time.is_undefined();
    if by_time != records.is_undefined() {
        let why = "must specify exactly one of \"chunkDuration\" or \"recordsPerChunk\"";
        return Err(errors::invalid_arg_value(
            cx,
            &"options".into(),
            options,
            &why.into(),
        ));
    }
    let rotate_at = if by_time {
        let name = "options.chunkDuration";
        validate::integer(cx, time, name.into(), (1.0, MOST_TIME))? as u64 * 1_000_000
    } else {
        validate::integer(cx, records, "options.recordsPerChunk".into(), (1.0, SAFE))? as u64
    };
    let Some(w) = Window::new(o, chunks as usize, by_time, rotate_at) else {
        return Err(bad_options(cx, "Invalid histogram options"));
    };
    let proto = proto_of(cx, d, Kind::Window)?;
    Ok(make(cx, d, proto, What::Window(Box::new(w)), Kind::Window)?.into())
}

/// `importHistogram(data)`.
pub(super) fn import<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let data = args.get(0);
    let view = match cx.typed_array_element(data) {
        Some(super::UINT8) => buffer_source(cx, data)?,
        _ => None,
    };
    let Some((buffer, from, len)) = view else {
        return Err(fail::arg_type(cx, "data", "Uint8Array", data));
    };
    let mut bytes = Vec::new();
    cx.read_buffer_bytes(buffer, from, len, &mut bytes)?;
    let Some(h) = cbor::import(&bytes) else {
        return Err(bad_options(cx, "Invalid histogram export data"));
    };
    Ok(of_shared(cx, d, h.shared(), Kind::Recordable)?.into())
}

// ---- monitorEventLoopDelay -------------------------------------------------------------------------------

/// `monitorEventLoopDelay({ resolution, samplePerIteration })`.
pub(super) fn monitor<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let options = args.get(0);
    let (mut each, mut resolution) = (false, 10.0);
    if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
        let v = js::get(cx, options, "samplePerIteration")?;
        let n = js::get(cx, options, "resolution")?;
        if !v.is_undefined() {
            validate::boolean(cx, v, "options.samplePerIteration".into())?;
            each = v.as_bool() == Some(true);
        }
        if !n.is_undefined() {
            resolution = validate::integer(cx, n, "options.resolution".into(), (1.0, SAFE))?;
        }
    }
    let h = Hist::new(HistScale {
        lowest: if each { 1 } else { 1000 },
        highest: i64::MAX,
        figures: 3,
        half_life: 0.0,
        threshold: 0,
    });
    let Some(h) = h else {
        return Err(bad_options(cx, "Invalid histogram options"));
    };
    let proto = proto_of(cx, d, Kind::Delay)?;
    let o = make(cx, d, proto, What::Hist(h.shared()), Kind::Delay)?;
    if let Some((at, _)) = word_of(cx, d, o.into(), Pf::Handle)?
        && let Some(Some(entry)) = shared(cx)?.perf.hists.live.borrow().list.get(at)
    {
        entry.every.set(if each { 0 } else { resolution as u64 });
    }
    Ok(o.into())
}

/// Starts or stops the probe of the receiver. Gives whether that changed it.
fn switch<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: &Args<'s>, on: bool) -> JsResult<Local<'s>> {
    let d = Data::of(cx, args)?;
    let Some((at, 2)) = word_of(cx, d, this, Pf::Handle)? else {
        return Err(fail::invalid_this(cx, "ELDHistogram"));
    };
    let rt = shared(cx)?;
    let live = rt.perf.hists.live.borrow();
    let Some(Some(entry)) = live.list.get(at) else {
        return Err(lost(cx));
    };
    let Entry {
        what: What::Hist(h),
        every,
        probe,
        ..
    } = entry
    else {
        return Err(lost(cx));
    };
    match probe.get() {
        Some(id) if !on => {
            rt.lp.remove_probe(id);
            probe.set(None);
            let active = &rt.perf.hists.active_probes;
            active.set(active.get().saturating_sub(1));
        }
        None if on => {
            let h = Arc::clone(h);
            let id = match every.get() {
                0 => rt
                    .lp
                    .add_probe(None, Box::new(move |ns| open(&h).record(ns.max(1) as i64))),
                every => rt
                    .lp
                    .add_probe(Some(every), Box::new(move |_| open(&h).record_delta())),
            };
            probe.set(Some(id));
            let active = &rt.perf.hists.active_probes;
            active.set(active.get() + 1);
        }
        _ => return Ok(Local::boolean(false)),
    }
    Ok(Local::boolean(true))
}

fn enable<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    switch(cx, this, &args, true)
}

fn disable<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    switch(cx, this, &args, false)
}
