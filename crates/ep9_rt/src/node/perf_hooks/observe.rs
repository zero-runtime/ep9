//! `PerformanceObserver`, and the lists of entries: a port of node's lib/internal/perf/observe.js (v24.22.1, MIT:
//! `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  an entry ─► enqueue ─► the buffer of each observer of its type ─► Pending ─► an immediate ─► callback(list, observer)
//!         └──► keep_entry ─► the list of `performance.getEntries()`           (marks, measures, resources)
//!
//!  PerformanceObserver            #observer ─► [callback, buffer, types, mask, mode]
//!  PerformanceObserverEntryList   #list ─► its entries by their start
//! ```
//!
//! [`Watch::mask`] has the types of all observers: an entry that nobody waits for costs one test. Entries of 'gc' come from
//! the log of the heap after a turn ([`take_gcs`]).

use std::cell::Cell;

use ep9_vm::{
    Args, Cx, HostTable, JsArray, JsObject, JsResult, JsString, Local, ObjectClass,
    PropertyDescriptor, WellKnownSymbol,
};

use super::super::errors::{self, validate};
use super::super::event_target::data::Data;
use super::super::event_target::{INSPECT, event, fail, js, target};
use super::super::{event_target, shared, timers};
use super::histogram::new_illegal;
use super::{Pf, Type, entry, item_of};
use crate::{clone, keep};

const FILE: &str = "node:internal/perf/observe";

/// What Rust knows of the observers.
#[derive(Default)]
pub(super) struct Watch {
    /// The types that at least one observer waits for ([`Type::bit`]).
    mask: Cell<u32>,
    /// The immediate that calls the observers is on its way.
    queued: Cell<bool>,
    /// With an observer of 'gc': the reader id in `GcLog`.
    gc_reader: Cell<Option<u32>>,
    /// The warning of DEP0152 was there.
    warned: Cell<bool>,
    /// `setResourceTimingBufferSize`; none: 250.
    limit: Cell<Option<u32>>,
    /// The event `resourcetimingbufferfull` is on its way.
    full: Cell<bool>,
    /// The warnings of more than a million marks and measures.
    many: Cell<u32>,
}

impl Watch {
    pub(super) fn has(&self, ty: Type) -> bool {
        self.mask.get() & ty.bit() != 0
    }

    pub(super) fn hears_gc(&self) -> bool {
        self.gc_reader.get().is_some()
    }
}

/// The items of the record of an observer.
const CALLBACK: u64 = 0;
const BUFFER: u64 = 1;
const TYPES: u64 = 2;
const MASK: u64 = 3;
const MODE: u64 = 4;

/// The modes: one type for each call of `observe`, or a list.
const SINGLE: i32 = 0;
const MULTIPLE: i32 = 1;

fn observer_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("PerformanceObserver", 1, new_observer);
    t.method("observe", 0, observe).enumerable();
    t.method("disconnect", 0, disconnect).enumerable();
    t.method("takeRecords", 0, take_records).enumerable();
    t.method(INSPECT, 2, inspect_observer);
    t.text(WellKnownSymbol::TO_STRING_TAG, "PerformanceObserver");
    t.on_class();
    t.getter("supportedEntryTypes", |cx, _, args, _| {
        let d = Data::of(cx, &args)?;
        Ok(d.item(cx, Pf::Types))
    });
}

fn list_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("PerformanceObserverEntryList", 0, new_illegal);
    t.method("getEntries", 0, list_entries).enumerable();
    t.method("getEntriesByType", 1, list_by_type).enumerable();
    t.method("getEntriesByName", 1, list_by_name).enumerable();
    t.method(INSPECT, 2, inspect_list);
    t.text(
        WellKnownSymbol::TO_STRING_TAG,
        "PerformanceObserverEntryList",
    );
}

/// The 2 classes.
pub(super) fn classes<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<[Local<'s>; 2]> {
    if d.item(cx, Pf::ObserverClass).is_undefined() {
        let observer = cx.new_host_class(observer_table, d.value(), None)?;
        let list = cx.new_host_class(list_table, d.value(), None)?;
        let proto = js::get(cx, list, "prototype")?;
        d.put(cx, Pf::ObserverClass, observer)?;
        d.put(cx, Pf::ListClass, list)?;
        d.put(cx, Pf::ListProto, proto)?;
    }
    Ok([Pf::ObserverClass, Pf::ListClass].map(|at| d.item(cx, at)))
}

// ---- the entries on their way ----------------------------------------------------------------------------

fn push<'s>(cx: &mut Cx<'s>, list: Local<'s>, v: Local<'s>) -> JsResult<u64> {
    let list = cx.to_object(list)?;
    let n = cx.array_length(list).unwrap_or(0);
    if !list.as_array().is_some_and(|a| cx.set_dense_item(a, n, v)) {
        cx.create_data_property_index_or_throw(list, n, v)?;
    }
    Ok(n + 1)
}

fn put<'s>(cx: &mut Cx<'s>, record: Local<'s, JsArray>, at: u64, v: Local<'s>) -> JsResult<()> {
    if cx.set_dense_item(record, at, v) {
        return Ok(());
    }
    cx.create_data_property_index_or_throw(record, at, v)
}

fn observer_of<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    v: Local<'s>,
) -> JsResult<Option<Local<'s, JsArray>>> {
    let name = d.key(cx, Pf::Observer)?;
    Ok(cx.private_get(v, name).and_then(|r| r.as_array()))
}

fn mask_of<'s>(cx: &Cx<'s>, record: Local<'s, JsArray>) -> u32 {
    item_of(cx, record, MASK)
        .as_number()
        .map_or(0, |n| n as u32)
}

/// Gives the entry to each observer of its type.
pub(super) fn enqueue<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    entry: Local<'s, JsObject>,
    ty: Type,
) -> JsResult<()> {
    if !shared(cx)?.perf.watch.has(ty) {
        return Ok(());
    }
    let observers = d.item(cx, Pf::Observers);
    let mut cursor = cx.collection_cursor(observers, ObjectClass::Set)?;
    while let Some((observer, _)) = cx.collection_next(&mut cursor) {
        let Some(record) = observer_of(cx, d, observer)? else {
            continue;
        };
        if mask_of(cx, record) & ty.bit() != 0 {
            let buffer = item_of(cx, record, BUFFER);
            push(cx, buffer, entry.into())?;
            wait(cx, d, observer)?;
        }
    }
    Ok(())
}

/// The observer gets its entries in the CHECK phase.
fn wait<'s>(cx: &mut Cx<'s>, d: Data<'s>, observer: Local<'s>) -> JsResult<()> {
    let pending = d.item(cx, Pf::Pending);
    cx.collection_set(pending, ObjectClass::Set, observer, observer)?;
    let rt = shared(cx)?;
    if rt.perf.watch.queued.replace(true) {
        return Ok(());
    }
    later(cx, d, dispatch)
}

fn later<'s>(cx: &mut Cx<'s>, d: Data<'s>, f: ep9_vm::HostFn) -> JsResult<()> {
    let k = d.object(cx, Pf::Keep)?;
    let f = cx.new_builtin_closure(f, "", 0, d.value());
    timers::answer_later(cx, k, "Immediate", f.into(), &[])
}

/// The callbacks of the observers that wait.
fn dispatch<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    shared(cx)?.perf.watch.queued.set(false);
    let pending = d.item(cx, Pf::Pending);
    let all = members(cx, pending)?;
    cx.collection_clear(pending, ObjectClass::Set)?;
    for i in 0..cx.array_length(all).unwrap_or(0) {
        let observer = item_of(cx, all, i);
        let Some(record) = observer_of(cx, d, observer)? else {
            continue;
        };
        let entries = item_of(cx, record, BUFFER);
        let empty = cx.new_array();
        put(cx, record, BUFFER, empty.into())?;
        let entries = sorted(cx, d, entries, |_, _| Ok(true))?;
        classes(cx, d)?;
        let (proto, name) = (d.object(cx, Pf::ListProto)?, d.key(cx, Pf::List)?);
        let list = cx.new_private_object(proto, name, entries);
        let callback = item_of(cx, record, CALLBACK);
        cx.call(callback, observer, &[list.into(), observer])?;
    }
    Ok(Local::undefined())
}

/// The members of a Set.
fn members<'s>(cx: &mut Cx<'s>, set: Local<'s>) -> JsResult<Local<'s, JsArray>> {
    let out = cx.new_array();
    let mut cursor = cx.collection_cursor(set, ObjectClass::Set)?;
    while let Some((v, _)) = cx.collection_next(&mut cursor) {
        push(cx, out.into(), v)?;
    }
    Ok(out)
}

/// The entries of `list` for which `is_in` says yes, by their start.
fn sorted<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    list: Local<'s>,
    is_in: impl Fn(&mut Cx<'s>, Local<'s, JsArray>) -> JsResult<bool>,
) -> JsResult<Local<'s, JsArray>> {
    let out = cx.new_array();
    let Some(list) = list.as_array() else {
        return Ok(out);
    };
    let mut all: Vec<(f64, u64)> = Vec::new();
    let mut in_order = true;
    for i in 0..cx.array_length(list).unwrap_or(0) {
        let v = item_of(cx, list, i);
        let Some(record) = entry::record(cx, d, v)? else {
            continue;
        };
        if is_in(cx, record)? {
            let start = entry::start_of(cx, record)?;
            in_order &= all.last().is_none_or(|(last, _)| *last <= start);
            all.push((start, i));
        }
    }
    if !in_order {
        // (a program can give NaN: behind the others)
        all.sort_by(|(a, _), (b, _)| {
            a.partial_cmp(b)
                .unwrap_or_else(|| a.is_nan().cmp(&b.is_nan()))
        });
    }
    for (_, i) in all {
        let v = item_of(cx, list, i);
        push(cx, out.into(), v)?;
    }
    Ok(out)
}

// ---- class PerformanceObserver ---------------------------------------------------------------------------

/// `new PerformanceObserver(callback)`.
fn new_observer<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = nt.as_object() else {
        return Err(fail::no_new(cx, &args, "PerformanceObserver"));
    };
    let d = Data::of(cx, &args)?;
    let callback = args.get(0);
    validate::function(cx, callback, "callback".into())?;
    let proto = cx.get_prototype_from_constructor(target, ep9_vm::IntrinsicId::ObjectPrototype)?;
    let (buffer, types) = (cx.new_array(), cx.new_array());
    let none = Local::undefined();
    let record = cx.new_record(&[callback, buffer.into(), types.into(), Local::int32(0), none]);
    let name = d.key(cx, Pf::Observer)?;
    Ok(cx.new_private_object(proto, name, record).into())
}

/// The receiver of a method that reads its private fields.
fn own<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    field: &str,
) -> JsResult<(Data<'s>, Local<'s, JsArray>)> {
    let d = Data::of(cx, args)?;
    match observer_of(cx, d, this)? {
        Some(record) => Ok((d, record)),
        None => Err(fail::no_private_read(cx, this, field)),
    }
}

/// `observe({ entryTypes })` or `observe({ type, buffered })`.
fn observe<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    let options = args.get(0);
    let given = cx.new_object();
    if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
        event::assign(cx, given, options)?;
    }
    let list = cx.get(given, "entryTypes")?;
    let one = cx.get(given, "type")?;
    let buffered = cx.get(given, "buffered")?;
    if list.is_undefined() && one.is_undefined() {
        return Err(fail::missing_args(
            cx,
            &["options.entryTypes", "options.type"],
        ));
    }
    if !list.is_undefined_or_null() && !one.is_undefined_or_null() {
        let why = "options.entryTypes can not set with options.type together";
        return Err(errors::invalid_arg_value(
            cx,
            &"options.entryTypes".into(),
            list,
            &why.into(),
        ));
    }
    let (d, record) = own(cx, this, &args, "#type")?;
    let mode = match item_of(cx, record, MODE).as_int32() {
        None => {
            let mode = if one.is_undefined() { MULTIPLE } else { SINGLE };
            put(cx, record, MODE, Local::int32(mode))?;
            mode
        }
        Some(SINGLE) if !list.is_undefined() => {
            let text = "PerformanceObserver can not change to multiple observations";
            return Err(no_change(cx, d, text)?);
        }
        Some(MULTIPLE) if !one.is_undefined() => {
            let text = "PerformanceObserver can not change to single observation";
            return Err(no_change(cx, d, text)?);
        }
        Some(mode) => mode,
    };
    if mode == MULTIPLE {
        if !list.is_object() || !cx.is_array_or_throw(list)? {
            let (name, want) = ("options.entryTypes".into(), ["string[]".into()]);
            return Err(errors::invalid_arg_type(cx, &name, &want, list));
        }
        let types = cx.new_array();
        put(cx, record, TYPES, types.into())?;
        put(cx, record, MASK, Local::int32(0))?;
        let list = cx.to_object(list)?;
        let n = cx.get(list, "length")?;
        for i in 0..cx.to_length(n)? {
            let v = cx.get_index(list, i)?;
            add_type(cx, record, v)?;
        }
    } else {
        let Some(ty) = add_type(cx, record, one)? else {
            return Ok(none);
        };
        if cx.to_boolean(buffered) {
            let kept = match ty.kept() {
                Some(at) => d.item(cx, at),
                None => none,
            };
            let kept = sorted(cx, d, kept, |_, _| Ok(true))?;
            let buffer = item_of(cx, record, BUFFER);
            for i in 0..cx.array_length(kept).unwrap_or(0) {
                let v = item_of(cx, kept, i);
                push(cx, buffer, v)?;
            }
            wait(cx, d, this)?;
        }
    }
    if mask_of(cx, record) != 0 {
        let observers = d.item(cx, Pf::Observers);
        cx.collection_set(observers, ObjectClass::Set, this, this)?;
        recount(cx, d)?;
    } else {
        turn_off(cx, d, this, record)?;
    }
    Ok(none)
}

fn no_change<'s>(cx: &mut Cx<'s>, d: Data<'s>, text: &str) -> JsResult<ep9_vm::Throw> {
    let k = d.object(cx, Pf::Keep)?;
    let e = clone::new_dom_exception(cx, k, text, "InvalidModificationError")?;
    Ok(cx.throw(e))
}

/// One more type for the observer; `None`: it is no type that is known.
fn add_type<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s, JsArray>,
    v: Local<'s>,
) -> JsResult<Option<Type>> {
    if !v.is_string() {
        return Ok(None);
    }
    let name = cx.to_rust_string(v)?;
    let Some(ty) = Type::named(&name) else {
        return Ok(None);
    };
    let mask = mask_of(cx, record);
    if mask & ty.bit() == 0 {
        put(cx, record, MASK, Local::number(f64::from(mask | ty.bit())))?;
        let types = item_of(cx, record, TYPES);
        push(cx, types, v)?;
    }
    Ok(Some(ty))
}

/// After a change of an observer: the types of all of them, and the log of the collector.
fn recount<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> JsResult<()> {
    let observers = d.item(cx, Pf::Observers);
    let all = members(cx, observers)?;
    let mut mask = 0;
    for i in 0..cx.array_length(all).unwrap_or(0) {
        let v = item_of(cx, all, i);
        if let Some(record) = observer_of(cx, d, v)? {
            mask |= mask_of(cx, record);
        }
    }
    let rt = shared(cx)?;
    let watch = &rt.perf.watch;
    watch.mask.set(mask);
    match (mask & Type::Gc.bit() != 0, watch.gc_reader.get()) {
        (true, None) => watch.gc_reader.set(Some(rt.gc_log.open())),
        (false, Some(id)) => {
            rt.gc_log.close(id);
            watch.gc_reader.set(None);
        }
        _ => {}
    }
    Ok(())
}

fn turn_off<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    this: Local<'s>,
    record: Local<'s, JsArray>,
) -> JsResult<()> {
    for at in [Pf::Observers, Pf::Pending] {
        let set = d.item(cx, at);
        cx.collection_delete(set, ObjectClass::Set, this)?;
    }
    let (buffer, types) = (cx.new_array(), cx.new_array());
    put(cx, record, BUFFER, buffer.into())?;
    put(cx, record, TYPES, types.into())?;
    put(cx, record, MASK, Local::int32(0))?;
    put(cx, record, MODE, Local::undefined())?;
    recount(cx, d)
}

fn disconnect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, record) = own(cx, this, &args, "#entryTypes")?;
    turn_off(cx, d, this, record)?;
    Ok(Local::undefined())
}

fn take_records<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, record) = own(cx, this, &args, "#buffer")?;
    let list = item_of(cx, record, BUFFER);
    let empty = cx.new_array();
    put(cx, record, BUFFER, empty.into())?;
    Ok(list)
}

fn inspect_observer<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, record) = own(cx, this, &args, "#entryTypes")?;
    super::show(cx, this, &args, "PerformanceObserver", |cx| {
        let o = cx.new_object();
        for (name, at) in [("connected", Pf::Observers), ("pending", Pf::Pending)] {
            let set = d.item(cx, at);
            let is_in = cx.collection_has(set, ObjectClass::Set, this)?;
            cx.create_data_property_or_throw(o, name, Local::boolean(is_in))?;
        }
        for (name, at) in [("entryTypes", TYPES), ("buffer", BUFFER)] {
            let v = item_of(cx, record, at);
            cx.create_data_property_or_throw(o, name, v)?;
        }
        Ok(o)
    })
}

// ---- class PerformanceObserverEntryList ------------------------------------------------------------------

/// The entries of the receiver.
fn list_of<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<(Data<'s>, Local<'s>)> {
    let d = Data::of(cx, args)?;
    let name = d.key(cx, Pf::List)?;
    match cx.private_get(this, name) {
        Some(list) => Ok((d, list)),
        None => Err(fail::invalid_this(cx, "PerformanceObserverEntryList")),
    }
}

fn list_entries<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, list) = list_of(cx, this, &args)?;
    Ok(sorted(cx, d, list, |_, _| Ok(true))?.into())
}

fn list_by_type<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, list) = list_of(cx, this, &args)?;
    if args.is_empty() {
        return Err(fail::missing_args(cx, &["type"]));
    }
    let ty = cx.to_string(args.get(0))?.into();
    Ok(pick(cx, d, list, None, Some(ty))?.into())
}

fn list_by_name<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (d, list) = list_of(cx, this, &args)?;
    if args.is_empty() {
        return Err(fail::missing_args(cx, &["name"]));
    }
    let name = cx.to_string(args.get(0))?.into();
    let ty = Some(args.get(1)).filter(|ty| !ty.is_undefined_or_null());
    Ok(pick(cx, d, list, Some(name), ty)?.into())
}

/// The entries of `list` with this name and this type, by their start.
fn pick<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    list: Local<'s>,
    name: Option<Local<'s>>,
    ty: Option<Local<'s>>,
) -> JsResult<Local<'s, JsArray>> {
    sorted(cx, d, list, |cx, record| {
        let has = |cx: &mut Cx<'s>, want: Option<Local<'s>>, v: Local<'s>| match want {
            Some(want) => cx.is_strictly_equal(want, v),
            None => true,
        };
        let (own_name, own_type) = (entry::name_of(cx, record), entry::type_of(cx, record));
        Ok(has(cx, name, own_name) && has(cx, ty, own_type))
    })
}

fn inspect_list<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, list) = list_of(cx, this, &args)?;
    super::show(cx, this, &args, "PerformanceObserverEntryList", |cx| {
        cx.to_object(list)
    })
}

// ---- performance.getEntries() ----------------------------------------------------------------------------

/// node warns at more entries than these.
const MANY: u64 = 1_000_000;

/// Keeps a mark or a measure.
pub(super) fn keep_entry<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    entry: Local<'s, JsObject>,
    ty: Type,
) -> JsResult<()> {
    let Some(at) = ty.kept() else {
        return Ok(());
    };
    let list = d.item(cx, at);
    let n = push(cx, list, entry.into())?;
    if n <= MANY {
        return Ok(());
    }
    let rt = shared(cx)?;
    let warned = &rt.perf.watch.many;
    if warned.get() & ty.bit() != 0 {
        return Ok(());
    }
    warned.set(warned.get() | ty.bit());
    let (name, clear) = match ty {
        Type::Mark => ("mark", "performance.clearMarks"),
        _ => ("measure", "performance.clearMeasures"),
    };
    let mut text = errors::Text::new();
    text.push(&format!(
        "Possible perf_hooks memory leak detected. {n} {name} entries added to the global performance entry \
         buffer. Use {clear} to clear the buffer."
    ));
    let fields = [
        (
            "name",
            cx.key("MaxPerformanceEntryBufferExceededWarning").value(),
        ),
        ("entryType", cx.key(name).value()),
        ("count", Local::number(n as f64)),
    ];
    target::emit_warning(cx, text, &fields)
}

/// The entries that `performance` keeps, by name and type; `None`: each one.
pub(super) fn kept<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    name: Option<Local<'s>>,
    ty: Option<Local<'s>>,
) -> JsResult<Local<'s, JsArray>> {
    let list = match ty {
        Some(ty) => {
            let ty = cx.to_rust_string(ty)?;
            match Type::named(&ty).and_then(Type::kept) {
                Some(at) => d.item(cx, at),
                None => return Ok(cx.new_array()),
            }
        }
        None => {
            let all = cx.new_array();
            for at in [Pf::MarkList, Pf::MeasureList, Pf::ResourceList] {
                let list = d.item(cx, at);
                let Some(list) = list.as_array() else {
                    continue;
                };
                for i in 0..cx.array_length(list).unwrap_or(0) {
                    let v = item_of(cx, list, i);
                    push(cx, all.into(), v)?;
                }
            }
            all.into()
        }
    };
    pick(cx, d, list, name, None)
}

/// Drops the entries of a type with the name `name`, or all.
pub(super) fn clear<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    ty: Type,
    name: Option<Local<'s, JsString>>,
) -> JsResult<()> {
    let Some(at) = ty.kept() else {
        return Ok(());
    };
    let rest = cx.new_array();
    if let Some(name) = name
        && let Some(list) = d.item(cx, at).as_array()
    {
        for i in 0..cx.array_length(list).unwrap_or(0) {
            let v = item_of(cx, list, i);
            let Some(record) = entry::record(cx, d, v)? else {
                continue;
            };
            let own = entry::name_of(cx, record);
            if !cx.is_strictly_equal(own, name) {
                push(cx, rest.into(), v)?;
            }
        }
    }
    d.put(cx, at, rest)
}

// ---- the resources ---------------------------------------------------------------------------------------

fn limit(cx: &mut Cx<'_>) -> JsResult<u64> {
    Ok(u64::from(shared(cx)?.perf.watch.limit.get().unwrap_or(250)))
}

pub(super) fn set_limit(cx: &mut Cx<'_>, n: u32) -> JsResult<()> {
    shared(cx)?.perf.watch.limit.set(Some(n));
    Ok(())
}

fn count<'s>(cx: &mut Cx<'s>, d: Data<'s>, at: Pf) -> u64 {
    let list = d.item(cx, at).as_array();
    list.and_then(|list| cx.array_length(list)).unwrap_or(0)
}

/// Keeps a resource. Above the limit it waits for the event `resourcetimingbufferfull`, which can make room.
pub(super) fn keep_resource<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    entry: Local<'s, JsObject>,
) -> JsResult<()> {
    let rt = shared(cx)?;
    let full = &rt.perf.watch.full;
    if !full.get() && count(cx, d, Pf::ResourceList) < limit(cx)? {
        let list = d.item(cx, Pf::ResourceList);
        push(cx, list, entry.into())?;
        return Ok(());
    }
    if !full.replace(true) {
        later(cx, d, tell_full)?;
    }
    if d.item(cx, Pf::Secondary).is_undefined() {
        let list = cx.new_array();
        d.put(cx, Pf::Secondary, list)?;
    }
    let list = d.item(cx, Pf::Secondary);
    push(cx, list, entry.into())?;
    Ok(())
}

fn tell_full<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    loop {
        let before = count(cx, d, Pf::Secondary);
        if before == 0 {
            break;
        }
        let k = d.object(cx, Pf::Keep)?;
        let events = event_target::data_of(cx, k)?;
        let ty = cx.key("resourcetimingbufferfull").value();
        let event = event::new_trusted(cx, events, ty)?;
        let performance = d.item(cx, Pf::Object);
        target::dispatch_public(cx, performance, event.into(), "performance.dispatchEvent")?;
        let waiting = count(cx, d, Pf::Secondary);
        let room = limit(cx)?.saturating_sub(count(cx, d, Pf::ResourceList));
        let moved = room.min(waiting);
        let left = cx.new_array();
        for i in 0..waiting {
            let (from, to) = (d.item(cx, Pf::Secondary), d.item(cx, Pf::ResourceList));
            if let Some(from) = from.as_array() {
                let v = item_of(cx, from, i);
                let to = if i < moved { to } else { left.into() };
                push(cx, to, v)?;
            }
        }
        // (the event made no room: the rest is lost. node keeps those that got a place, and they come twice)
        let left = if before <= waiting - moved {
            cx.new_array()
        } else {
            left
        };
        d.put(cx, Pf::Secondary, left)?;
    }
    shared(cx)?.perf.watch.full.set(false);
    Ok(Local::undefined())
}

// ---- the collector ---------------------------------------------------------------------------------------

/// After a turn, with an observer of 'gc': an entry for each collection since the last time.
pub(crate) fn take_gcs<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let rt = shared(cx)?;
    let Some(reader) = rt.perf.watch.gc_reader.get() else {
        return Ok(());
    };
    let all = rt.gc_log.since(reader);
    if all.is_empty() {
        return Ok(());
    }
    let d = super::data(cx, k)?;
    for gc in all {
        let start = gc.record.start.saturating_duration_since(rt.proc.start);
        let (start, duration) = (
            start.as_secs_f64() * 1e3,
            gc.record.pause.as_secs_f64() * 1e3,
        );
        let detail = cx.new_object();
        let kind = if gc.record.minor {
            super::GC_MINOR
        } else {
            super::GC_MAJOR
        };
        let flags = if gc.forced { super::GC_FORCED } else { 0 };
        cx.create_data_property_or_throw(detail, "kind", Local::int32(kind))?;
        cx.create_data_property_or_throw(detail, "flags", Local::int32(flags))?;
        let name = cx.key("gc").value();
        native(cx, d, (name, Type::Gc), (start, duration), Some(detail))?;
    }
    Ok(())
}

/// An entry of the runtime itself. The members of its detail are on the entry too, each with the warning of DEP0152.
pub(super) fn native<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    (name, ty): (Local<'s>, Type),
    (start, duration): (f64, f64),
    detail: Option<Local<'s, JsObject>>,
) -> JsResult<()> {
    let none = Local::undefined();
    let kind = ty.name(cx, d);
    let shown = detail.map_or(none, Into::into);
    let items = [
        name,
        kind,
        Local::number(start),
        Local::number(duration),
        shown,
    ];
    let entry = entry::make(cx, d, entry::Class::Node, &items)?;
    if let Some(detail) = detail {
        let keys = cx.own_property_keys(detail)?;
        for i in 0..cx.array_length(keys).unwrap_or(0) {
            let name = cx.get_index(keys, i)?;
            let key = cx.to_property_key(name)?;
            let v = cx.get(detail, key)?;
            let record = cx.new_record(&[d.value(), v]);
            let get = cx.new_builtin_closure(old_member::<false>, "", 0, record);
            let set = cx.new_builtin_closure(old_member::<true>, "", 1, record);
            let desc = PropertyDescriptor {
                get: Some(get.into()),
                set: Some(set.into()),
                enumerable: Some(true),
                configurable: Some(true),
                ..PropertyDescriptor::default()
            };
            cx.define_property_or_throw(entry, key, desc)?;
        }
    }
    enqueue(cx, d, entry, ty)
}

/// `entry.kind` and the others: the same as in `entry.detail`.
fn old_member<'s, const SET: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(record) = cx.closure_data(args.callee()).as_array() else {
        return Ok(Local::undefined());
    };
    if !shared(cx)?.perf.watch.warned.replace(true) {
        let text =
            "Custom PerformanceEntry accessors are deprecated. Please use the detail property.";
        let (f, process) = target::process_member(cx, "emitWarning")?;
        let text = cx.new_string(text)?.into();
        let kind = cx.new_string("DeprecationWarning")?.into();
        let code = cx.new_string("DEP0152")?.into();
        fail::call(cx, f, process, &[text, kind, code], "process.emitWarning")?;
    }
    if SET {
        put(cx, record, 1, args.get(0))?;
        return Ok(Local::undefined());
    }
    Ok(item_of(cx, record, 1))
}

// ---- the operations of net, http and dns -----------------------------------------------------------------

/// node's `hasObserver(type)`.
fn hears(cx: &mut Cx<'_>, ty: Type) -> JsResult<bool> {
    Ok(shared(cx)?.perf.watch.has(ty))
}

/// `startPerf(target, key, { type, name, detail })`, when somebody waits for it.
pub(crate) fn start<'s>(
    cx: &mut Cx<'s>,
    target: Local<'s>,
    (name, ty): (&str, Type),
    detail: impl FnOnce(&mut Cx<'s>) -> JsResult<Local<'s, JsObject>>,
) -> JsResult<()> {
    if !hears(cx, ty)? {
        return Ok(());
    }
    let k = keep::of_global(cx)?;
    let d = super::data(cx, k)?;
    let detail = detail(cx)?;
    let name = cx.key(name).value();
    let now = super::now(cx)?;
    let record = cx.new_record(&[name, Local::number(now), detail.into()]);
    let key = d.key(cx, Pf::Context)?;
    if let Some(target) = target.as_object() {
        // (a connection of a socket that had one before)
        if !cx.private_set(target, key, record) {
            cx.private_define(target, key, record);
        }
    }
    Ok(())
}

/// `stopPerf(target, key, { detail })`. `more` gives the members of the detail that only the end knows.
pub(crate) fn stop<'s>(
    cx: &mut Cx<'s>,
    target: Local<'s>,
    ty: Type,
    more: impl FnOnce(&mut Cx<'s>, Local<'s, JsObject>) -> JsResult<()>,
) -> JsResult<()> {
    if !hears(cx, ty)? {
        return Ok(());
    }
    let k = keep::of_global(cx)?;
    let d = super::data(cx, k)?;
    let key = d.key(cx, Pf::Context)?;
    let Some(record) = cx.private_get(target, key).and_then(|r| r.as_array()) else {
        return Ok(());
    };
    let [name, start, first] = [0, 1, 2].map(|i| item_of(cx, record, i));
    let start = start.as_number().unwrap_or(0.0);
    let duration = super::now(cx)? - start;
    let detail = cx.new_object();
    event::assign(cx, detail, first)?;
    more(cx, detail)?;
    let (kind, shown) = (ty.name(cx, d), detail.into());
    let items = [
        name,
        kind,
        Local::number(start),
        Local::number(duration),
        shown,
    ];
    let entry = entry::make(cx, d, entry::Class::Node, &items)?;
    enqueue(cx, d, entry, ty)
}
