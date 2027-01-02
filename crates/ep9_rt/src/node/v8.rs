//! `node:v8`: a port of node's lib/v8.js, lib/internal/heap_utils.js and lib/internal/v8/startup_snapshot.js (v24.22.1,
//! MIT: `THIRD-PARTY-LICENSE`, "Node.js"). The engine is not V8, so a name has one of 3 kinds of answers.
//!
//! | Name | Answer |
//! |---|---|
//! | `serialize`, `deserialize`, the 4 classes of `serdes.rs`, `promiseHooks` | node's: the bytes are V8's, version 15 |
//! | `getHeapStatistics`, `getHeapSpaceStatistics`, `GCProfiler`, `isStringOneByteRepresentation` | the numbers of this heap. `used_heap_size` is an upper bound: the bytes that the last collection left and what was handed out since. A number that the heap does not count is 0 |
//! | `getHeapSnapshot`, `writeHeapSnapshot`, `startCpuProfile` and the profiles of a worker | a file of the right form, with the sizes of the heap or the time of the run, and with no objects or functions in it |
//! | `setFlagsFromString` | the flags are kept: `cachedDataVersionTag()` changes with them, and a context of `node:vm` has `gc` after `--expose-gc`. They change nothing else |
//! | `setHeapSnapshotNearHeapLimit` | such a file when the heap of a worker with `resourceLimits` is nearly full; the main thread has no such limit |
//! | `getHeapCodeStatistics`, `getCppHeapStatistics`, `takeCoverage`, `stopCoverage` | the form with zeros, or nothing |
//! | `queryObjects` | its checks, then `ERR_METHOD_NOT_IMPLEMENTED` |
//! | `startupSnapshot` | as in a node that builds no snapshot |

mod promise_hooks;
pub(crate) mod serdes;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use ep9_heap::GcRecord;
use ep9_vm::{Args, Cx, HostTable, JsObject, JsResult, JsStr, Local, WellKnownSymbol};

pub(super) use self::promise_hooks::run as tell_hooks;
use self::serdes::Sd;
use super::errors::{self, Code, validate};
use super::event_target::data::{Data, Item};
use super::event_target::{fail, js};
use super::{get, shared};
use crate::flow;
use crate::state::Shared;

const FILE: &str = "node:v8";

/// The items of the record of the module.
#[derive(Clone, Copy)]
enum V8 {
    K,
    /// The record of `serdes.rs`.
    Serdes,
    PromiseHooks,
    Snapshot,
    GcProfiler,
    /// `SyncCPUProfileHandle` and the two handles of a worker, made at the first use.
    SyncHandle,
    CpuHandle,
    HeapHandle,
    SnapshotStream,
    /// The private name of a handle.
    Handle,
    /// The models of the objects of `getHeapStatistics` and `getHeapSpaceStatistics`.
    HeapLike,
    SpaceLike,
    Len,
}

impl Item for V8 {
    #[inline(always)]
    fn at(self) -> u64 {
        self as u64
    }
}

fn serdes_of<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Data<'s>> {
    let data = Data::of(cx, args)?;
    let record = data.object(cx, V8::Serdes)?;
    Ok(Data::from(record.into()).unwrap_or(data))
}

// ---- the numbers of the heap --------------------------------------------------------------------------------

const HEAP: [&str; 14] = [
    "total_heap_size",
    "total_heap_size_executable",
    "total_physical_size",
    "total_available_size",
    "used_heap_size",
    "heap_size_limit",
    "malloced_memory",
    "peak_malloced_memory",
    "does_zap_garbage",
    "number_of_native_contexts",
    "number_of_detached_contexts",
    "total_global_handles_size",
    "used_global_handles_size",
    "external_memory",
];

/// The values of [`HEAP`].
pub(super) fn heap_numbers(cx: &mut Cx<'_>) -> [f64; 14] {
    let s = cx.heap_sizes();
    let free = s.limit.saturating_sub(s.used);
    let [all, used, limit, free, external] =
        [s.committed, s.used, s.limit, free, s.external].map(|n| n as f64);
    let (none, contexts) = (0.0, 1.0);
    [
        all, none, all, free, used, limit, none, none, none, contexts, none, none, none, external,
    ]
}

/// The object of `getHeapStatistics()`. `does_zap_garbage` of a worker is a boolean in node.
pub(super) fn heap_object<'s>(cx: &mut Cx<'s>, n: &[f64]) -> JsResult<Local<'s>> {
    let o = cx.new_object();
    for (name, v) in HEAP.iter().zip(n) {
        let v = match *name {
            "does_zap_garbage" => Local::boolean(*v != 0.0),
            _ => Local::number(*v),
        };
        cx.create_data_property_or_throw(o, *name, v)?;
    }
    Ok(o.into())
}

fn heap_statistics<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let values = heap_numbers(cx).map(Local::number);
    let o = d.new_like(cx, V8::HeapLike, &HEAP, &values)?;
    Ok(js::made(this, nt, o.into()))
}

/// The spaces of V8. This heap has two kinds of memory: pages of small cells (`old_space`) and large objects.
const SPACES: [&str; 13] = [
    "read_only_space",
    "new_space",
    "old_space",
    "code_space",
    "shared_space",
    "trusted_space",
    "shared_trusted_space",
    "new_large_object_space",
    "large_object_space",
    "code_large_object_space",
    "shared_large_object_space",
    "shared_trusted_large_object_space",
    "trusted_large_object_space",
];

/// The members of a space.
const SPACE: [&str; 5] = [
    "space_name",
    "space_size",
    "space_used_size",
    "space_available_size",
    "physical_space_size",
];

/// The size and the used bytes of each space.
fn spaces(committed: f64, large: f64, used: f64) -> [[f64; 2]; 13] {
    SPACES.map(|name| match name {
        "old_space" => [committed - large, (used - large).max(0.0)],
        "large_object_space" => [large, large.min(used)],
        _ => [0.0, 0.0],
    })
}

fn heap_space_statistics<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, &args)?;
    let s = cx.heap_sizes();
    let all = spaces(s.committed as f64, s.large as f64, s.used as f64);
    let mut list = [Local::undefined(); SPACES.len()];
    for (to, (name, [size, used])) in list.iter_mut().zip(SPACES.iter().zip(all)) {
        let name = cx.key(name).value();
        let [size, used, free] = [size, used, size - used].map(Local::number);
        let values = [name, size, used, free, size];
        *to = d.new_like(cx, V8::SpaceLike, &SPACE, &values)?.into();
    }
    let list = cx.create_array_from_list(&list)?;
    Ok(js::made(this, nt, list.into()))
}

fn heap_code_statistics<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let o = cx.new_object();
    for name in [
        "code_and_metadata_size",
        "bytecode_and_metadata_size",
        "external_script_source_size",
        "cpu_profiler_metadata_size",
    ] {
        cx.create_data_property_or_throw(o, name, Local::int32(0))?;
    }
    Ok(js::made(this, nt, o.into()))
}

/// `getCppHeapStatistics(type)`: no heap of C++ objects is here.
fn cpp_heap_statistics<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let kind = match args.get(0).is_undefined() {
        true => cx.new_string("detailed")?.into(),
        false => args.get(0),
    };
    let allowed = [cx.key("brief").value(), cx.key("detailed").value()];
    let allowed = cx.new_record(&allowed);
    validate::one_of(cx, kind, "type".into(), allowed)?;
    let o = cx.new_object_with_proto(Local::null());
    for name in [
        "committed_size_bytes",
        "resident_size_bytes",
        "used_size_bytes",
    ] {
        cx.create_data_property_or_throw(o, name, Local::int32(0))?;
    }
    for name in ["space_statistics", "type_names"] {
        let list = cx.new_array();
        cx.create_data_property_or_throw(o, name, list)?;
    }
    cx.create_data_property_or_throw(o, "detail_level", kind)?;
    Ok(js::made(this, nt, o.into()))
}

// ---- flags ------------------------------------------------------------------------------------------------------

/// The flags of `setFlagsFromString`: as in V8, those of the whole program.
static FLAGS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// `v8.setFlagsFromString('--name')` ran, for a flag with no value.
pub(super) fn has_flag(name: &str) -> bool {
    let flags = FLAGS.lock().unwrap_or_else(PoisonError::into_inner);
    flags.contains(name)
}

fn set_flags<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    validate::string(cx, args.get(0), "flags".into())?;
    let text = cx.to_rust_string(args.get(0))?;
    let mut flags = FLAGS.lock().unwrap_or_else(PoisonError::into_inner);
    for flag in text.split_ascii_whitespace() {
        let flag = flag.trim_start_matches('-').replace('_', "-");
        let off = flag.strip_prefix("no-").or_else(|| flag.strip_prefix("no"));
        let was = off.is_some_and(|name| flags.remove(name));
        if !was {
            let name = flag.split('=').next().unwrap_or(&flag).to_owned();
            flags.retain(|f| f.split('=').next() != Some(&name));
            flags.insert(flag);
        }
    }
    drop(flags);
    Ok(js::made(this, nt, Local::undefined()))
}

/// `cachedDataVersionTag()`: the version of ep9 and the flags in one number.
fn version_tag<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let flags = FLAGS.lock().unwrap_or_else(PoisonError::into_inner);
    let parts = [env!("CARGO_PKG_VERSION")];
    let text = parts.into_iter().chain(flags.iter().map(String::as_str));
    // FNV-1a
    let mut hash: u32 = 0x811C_9DC5;
    for b in text.flat_map(|t| t.bytes().chain([0])) {
        hash = (hash ^ u32::from(b)).wrapping_mul(0x0100_0193);
    }
    Ok(Local::number(f64::from(hash)))
}

fn is_one_byte<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    validate::string(cx, args.get(0), "content".into())?;
    let s = cx.to_string(args.get(0))?;
    let flat = cx.flatten(s)?;
    let one = matches!(cx.string_units(flat), JsStr::Latin1(_));
    Ok(js::made(this, nt, Local::boolean(one)))
}

thread_local! {
    /// How many snapshots `setHeapSnapshotNearHeapLimit` still asks for, and whether it ran.
    static NEAR_LIMIT: Cell<u32> = const { Cell::new(0) };
    static NEAR_LIMIT_SET: Cell<bool> = const { Cell::new(false) };
    /// How many snapshots this thread wrote.
    static WRITTEN: Cell<u32> = const { Cell::new(0) };
}

/// `--heapsnapshot-near-heap-limit` of this thread; 0: none.
pub(super) fn set_near_limit(n: u32) {
    NEAR_LIMIT.set(n);
    NEAR_LIMIT_SET.set(n > 0);
}

/// The heap is nearly full: writes a snapshot if the program asked for one. False: no snapshot is left. It runs in the
/// middle of an allocation, so it reads nothing of the heap.
pub(super) fn near_limit(committed: usize) -> bool {
    let left = NEAR_LIMIT.get();
    if left == 0 {
        return false;
    }
    NEAR_LIMIT.set(left - 1);
    let thread = crate::state::current().map_or(0, |rt| rt.workers.thread_id());
    let name = snapshot_name(&utc_date(), thread);
    let text = snapshot_text(committed, 0, 0);
    if std::fs::write(&name, text).is_ok() {
        eprintln!("Wrote snapshot to {name}");
    }
    true
}

/// The name of a snapshot file, as node makes it.
fn snapshot_name(date: &str, thread: u32) -> String {
    let n = WRITTEN.get() + 1;
    WRITTEN.set(n);
    let pid = std::process::id();
    format!("Heap.{date}.{pid}.{thread}.{n:03}.heapsnapshot")
}

/// `20270101.235959` of now.
fn utc_date() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let secs = now.map_or(0, |d| d.as_secs());
    let (days, s) = (secs / 86_400, secs % 86_400);
    // (the days since 1 March of the year 0, in cycles of 400 years)
    let z = days + 719_468;
    let (era, day) = (z / 146_097, z % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let of_year = day - (365 * year + year / 4 - year / 100);
    let m = (5 * of_year + 2) / 153;
    let d = of_year - (153 * m + 2) / 5 + 1;
    let month = if m < 10 { m + 3 } else { m - 9 };
    let year = year + era * 400 + u64::from(month <= 2);
    format!(
        "{year}{month:02}{d:02}.{:02}{:02}{:02}",
        s / 3600,
        s / 60 % 60,
        s % 60
    )
}

fn near_heap_limit<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let positive = (1.0, validate::UINT32.1);
    let n = validate::integer(cx, args.get(0), "limit".into(), positive)?;
    if !NEAR_LIMIT_SET.replace(true) {
        NEAR_LIMIT.set(n as u32);
    }
    Ok(js::made(this, nt, Local::undefined()))
}

fn no_coverage<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::undefined())
}

/// `queryObjects(ctor, { format })`: the heap has no list of its objects for a program.
fn query_objects<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    validate::function(cx, args.get(0), "constructor".into())?;
    let options = args.get(1);
    if !options.is_undefined() {
        validate::object(cx, options, "options".into(), 0)?;
        let format = js::get(cx, options, "format")?;
        if !format.is_undefined() {
            let allowed = [cx.key("count").value(), cx.key("summary").value()];
            if !allowed.iter().any(|a| cx.is_strictly_equal(format, *a)) {
                let (name, reason) = ("options.format".into(), "is invalid".into());
                return Err(errors::invalid_arg_value(cx, &name, format, &reason));
            }
        }
    }
    Err(errors::throw_with(
        cx,
        Code::MethodNotImplemented,
        &["v8.queryObjects()"],
    ))
}

// ---- snapshots ----------------------------------------------------------------------------------------------------

/// The checks of `getHeapSnapshotOptions`.
pub(super) fn snapshot_options<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<()> {
    if v.is_undefined() {
        return Ok(());
    }
    validate::object(cx, v, "options".into(), 0)?;
    for name in ["exposeInternals", "exposeNumericValues"] {
        let on = js::get(cx, v, name)?;
        if !on.is_undefined() {
            let name = format!("options.{name}");
            validate::boolean(cx, on, name.as_str().into())?;
        }
    }
    Ok(())
}

/// The snapshot of now.
fn snapshot(cx: &mut Cx<'_>) -> String {
    let s = cx.heap_sizes();
    let large = s.large.min(s.used);
    snapshot_text(s.used - large, large, s.external)
}

/// A file of the form of V8 (`.heapsnapshot`) with one node for each space of the heap and its size.
fn snapshot_text(small: usize, large: usize, external: usize) -> String {
    const META: &str = r#"{"node_fields":["type","name","id","self_size","edge_count","detachedness"],"node_types":[["hidden","array","string","object","code","closure","regexp","number","native","synthetic","concatenated string","sliced string","symbol","bigint","object shape"],"string","number","number","number","number","number"],"edge_fields":["type","name_or_index","to_node"],"edge_types":[["context","element","property","internal","hidden","shortcut","weak"],"string_or_number","node"],"trace_function_info_fields":["function_id","name","script_name","script_id","line","column"],"trace_node_fields":["id","function_info_index","count","size","children"],"sample_fields":["timestamp_us","last_assigned_id"],"location_fields":["object_index","script_id","line","column"]}"#;
    // (the number of the type in `node_types`, and of an internal edge in `edge_types`)
    const SYNTHETIC: u32 = 9;
    const INTERNAL: u32 = 3;
    const FIELDS: usize = 6;
    let parts = [
        ("(objects)", small),
        ("(large objects)", large),
        ("(external memory)", external),
    ];
    let mut nodes = format!("{SYNTHETIC},1,1,0,{},0", parts.len());
    let (mut edges, mut strings) = (Vec::new(), String::from("\"<dummy>\",\"(GC roots)\""));
    for (i, (name, size)) in parts.iter().enumerate() {
        let at = i + 2;
        nodes.push_str(&format!(",\n{SYNTHETIC},{at},{},{size},0,0", at * 2 - 1));
        edges.push(format!("{INTERNAL},{at},{}", (i + 1) * FIELDS));
        strings.push_str(&format!(",\"{name}\""));
    }
    format!(
        "{{\"snapshot\":{{\"meta\":{META},\"node_count\":{},\"edge_count\":{},\"trace_function_count\":0,\"extra_native_bytes\":0}},\n\"nodes\":[{nodes}],\n\"edges\":[{}],\n\"trace_function_infos\":[],\n\"trace_tree\":[],\n\"samples\":[],\n\"locations\":[],\n\"strings\":[{strings}]}}\n",
        parts.len() + 1,
        parts.len(),
        edges.join(",\n")
    )
}

fn stream_table(t: &mut HostTable) {
    t.file("node:internal/heap_utils");
    t.class("HeapSnapshotStream", 1, new_stream);
    t.method("_read", 0, no_coverage);
}

fn new_stream<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if nt.is_undefined() {
        return Err(fail::no_new(cx, &args, "HeapSnapshotStream"));
    }
    Ok(cx.construct_super(args.callee(), &[], nt)?.into())
}

/// The record of `node:v8`, from `K`.
fn data_of<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Data<'s>> {
    let record = get(cx, k, RECORD)?;
    match Data::from(record) {
        Some(data) => Ok(data),
        None => Err(cx.throw_type_error("ep9_rt: the keep table entry ep9:v8 is broken")),
    }
}

/// A Readable with the text of a snapshot.
pub(super) fn snapshot_stream<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let data = data_of(cx, k)?;
    if data.item(cx, V8::SnapshotStream).is_undefined() {
        let stream = get(cx, k, "node:stream")?;
        let readable = js::get(cx, stream, "Readable")?.as_function();
        let class = cx.new_host_class(stream_table, data.value(), readable)?;
        data.put(cx, V8::SnapshotStream, class)?;
    }
    let class = data.object(cx, V8::SnapshotStream)?;
    let stream = Local::from(js::construct(cx, class.into(), &[])?);
    let text = snapshot(cx);
    let text = super::buffer::new_buffer(cx, k, text.as_bytes())?;
    let push = js::get(cx, stream, "push")?;
    js::call(cx, push, stream, &[text])?;
    js::call(cx, push, stream, &[Local::null()])?;
    Ok(stream)
}

fn get_heap_snapshot<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    snapshot_options(cx, args.get(0))?;
    let data = Data::of(cx, &args)?;
    let k = data.object(cx, V8::K)?;
    let stream = snapshot_stream(cx, k)?;
    Ok(js::made(this, nt, stream))
}

/// `writeHeapSnapshot(filename, options)`: the name of the file.
fn write_heap_snapshot<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let k = data.object(cx, V8::K)?;
    let mut name = args.get(0);
    if name.is_undefined() {
        snapshot_options(cx, args.get(1))?;
        let date = {
            let class = cx.intrinsic(ep9_vm::IntrinsicId::Date);
            let date = Local::from(js::construct(cx, class.into(), &[])?);
            let mut parts = [0u32; 6];
            for (part, getter) in parts.iter_mut().zip([
                "getFullYear",
                "getMonth",
                "getDate",
                "getHours",
                "getMinutes",
                "getSeconds",
            ]) {
                let f = js::get(cx, date, getter)?;
                let v = js::call(cx, f, date, &[])?;
                *part = v.as_number().unwrap_or(0.0) as u32;
            }
            let [y, mo, d, h, mi, s] = parts;
            format!("{y}{:02}{d:02}.{h:02}{mi:02}{s:02}", mo + 1)
        };
        let thread = shared(cx)?.workers.thread_id();
        name = cx.new_string(&snapshot_name(&date, thread))?.into();
    }
    let fs = get(cx, k, "node:fs")?;
    let text = snapshot(cx);
    if !args.get(0).is_undefined() {
        // (the path first, then the options, as node checks them)
        let access = js::get(cx, fs, "existsSync")?;
        if !name.is_string() && !js::get(cx, name, "buffer")?.is_object() {
            let href = js::get(cx, name, "href")?;
            if !href.is_string() {
                let want = ["string".into(), "Buffer".into(), "URL".into()];
                return Err(errors::invalid_arg_type(cx, &"path".into(), &want, name));
            }
        }
        js::call(cx, access, fs, &[name])?;
        snapshot_options(cx, args.get(1))?;
    }
    let text = cx.new_string(&text)?;
    let write = js::get(cx, fs, "writeFileSync")?;
    js::call(cx, write, fs, &[name, text.into()])?;
    Ok(js::made(this, nt, name))
}

// ---- profiles -------------------------------------------------------------------------------------------------

/// The microseconds of the clock of a profile.
fn micros(rt: &Shared) -> u64 {
    u64::try_from(rt.proc.start.elapsed().as_micros()).unwrap_or(u64::MAX)
}

const ROOT: &str = r#""callFrame":{"functionName":"(root)","scriptId":"0","url":"","lineNumber":-1,"columnNumber":-1}"#;

/// A `.cpuprofile` from `start` on: one sample, the whole time in "(program)".
fn cpu_profile(start: u64, end: u64) -> String {
    let program = ROOT.replace("(root)", "(program)");
    format!(
        r#"{{"nodes":[{{"id":1,{ROOT},"hitCount":0,"children":[2]}},{{"id":2,{program},"hitCount":1}}],"startTime":{start},"endTime":{end},"samples":[2],"timeDeltas":[{}]}}"#,
        end.saturating_sub(start)
    )
}

/// A `.heapprofile` with no samples.
fn heap_profile() -> String {
    format!(r#"{{"samples":[],"head":{{"selfSize":0,"id":1,{ROOT},"children":[]}}}}"#)
}

fn sync_handle_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("SyncCPUProfileHandle", 1, no_handle);
    t.method("stop", 0, stop_sync);
    t.method(WellKnownSymbol::DISPOSE, 0, dispose_sync);
}

fn cpu_handle_table(t: &mut HostTable) {
    t.file("node:internal/worker");
    t.class("CPUProfileHandle", 2, no_handle);
    t.method("stop", 0, stop_later::<false>);
    t.method(WellKnownSymbol::ASYNC_DISPOSE, 0, dispose_later::<false>);
}

fn heap_handle_table(t: &mut HostTable) {
    t.file("node:internal/worker");
    t.class("HeapProfileHandle", 1, no_handle);
    t.method("stop", 0, stop_later::<true>);
    t.method(WellKnownSymbol::ASYNC_DISPOSE, 0, dispose_later::<true>);
}

fn no_handle<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(fail::illegal_constructor(cx))
}

/// The places of the record of a handle: the start, and what `stop()` gave.
const START: u64 = 0;
const STOPPED: u64 = 1;

fn new_handle<'s>(
    cx: &mut Cx<'s>,
    data: Data<'s>,
    (at, table): (V8, ep9_vm::HostTableFn),
) -> JsResult<Local<'s>> {
    if data.item(cx, at).is_undefined() {
        let class = cx.new_host_class(table, data.value(), None)?;
        let proto = cx.get(class, "prototype")?;
        data.put(cx, at, proto)?;
    }
    let proto = data.object(cx, at)?;
    let start = micros(&*shared(cx)?);
    let record = cx.new_record(&[Local::number(start as f64), Local::undefined()]);
    let name = data.key(cx, V8::Handle)?;
    Ok(cx.new_private_object(proto, name, record).into())
}

fn handle_of<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<Local<'s, ep9_vm::JsArray>> {
    let data = Data::of(cx, args)?;
    let name = data.key(cx, V8::Handle)?;
    match cx.private_get(this, name).and_then(|r| r.as_array()) {
        Some(r) => Ok(r),
        None => Err(fail::no_private_read(cx, this, "#stopped")),
    }
}

fn start_cpu_profile<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = Data::of(cx, &args)?;
    let h = new_handle(cx, data, (V8::SyncHandle, sync_handle_table))?;
    Ok(js::made(this, nt, h))
}

fn stop_handle<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s, ep9_vm::JsArray>,
    heap: bool,
) -> JsResult<Local<'s>> {
    let start = cx.dense_element(record, START).and_then(|v| v.as_number());
    let end = micros(&*shared(cx)?);
    let text = match heap {
        true => heap_profile(),
        false => cpu_profile(start.unwrap_or(0.0) as u64, end),
    };
    Ok(cx.new_string(&text)?.into())
}

fn stop_sync<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = handle_of(cx, this, &args)?;
    let stopped = cx.dense_element(record, STOPPED);
    if stopped.is_some_and(|v| !v.is_undefined()) {
        return Ok(Local::undefined());
    }
    cx.set_index(record, STOPPED, Local::boolean(true), true)?;
    stop_handle(cx, record, false)
}

fn dispose_sync<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    stop_sync(cx, this, args, nt)?;
    Ok(Local::undefined())
}

/// `handle.stop()` of a worker: a promise of the text, the same one each time.
fn stop_later<'s, const HEAP: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = handle_of(cx, this, &args)?;
    if let Some(p) = cx.dense_element(record, STOPPED).filter(|p| p.is_object()) {
        return Ok(p);
    }
    let p = flow::promise_of(cx, |cx| stop_handle(cx, record, HEAP))?;
    cx.set_index(record, STOPPED, p, true)?;
    Ok(p.into())
}

fn dispose_later<'s, const HEAP: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    stop_later::<HEAP>(cx, this, args, nt)?;
    Ok(flow::promise_of(cx, |_| Ok(Local::undefined()))?.into())
}

/// The handle that `worker.startCpuProfile()` or `worker.startHeapProfile()` gives.
pub(super) fn worker_profile<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    heap: bool,
) -> JsResult<Local<'s>> {
    let data = data_of(cx, k)?;
    let of: (V8, ep9_vm::HostTableFn) = match heap {
        true => (V8::HeapHandle, heap_handle_table),
        false => (V8::CpuHandle, cpu_handle_table),
    };
    new_handle(cx, data, of)
}

/// The profile of the handle `v` has not stopped.
pub(super) fn profile_runs<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    v: Local<'s>,
) -> JsResult<bool> {
    let data = data_of(cx, k)?;
    let name = data.key(cx, V8::Handle)?;
    let Some(record) = cx.private_get(v, name).and_then(|r| r.as_array()) else {
        return Ok(false);
    };
    let stopped = cx.dense_element(record, STOPPED);
    Ok(stopped.is_none_or(|v| v.is_undefined()))
}

// ---- the collections -----------------------------------------------------------------------------------------

/// The collections that a `GCProfiler` or a `PerformanceObserver` of 'gc' hears of.
#[derive(Default)]
pub(crate) struct GcLog {
    next_reader: Cell<u32>,
    /// Active readers: reader id -> next sequence number not yet consumed by that reader.
    readers: RefCell<BTreeMap<u32, u64>>,
    /// How many records have left `list`.
    gone: Cell<u64>,
    list: RefCell<Vec<Gc>>,
}

/// One collection, and whether the program asked for it (`gc()`).
#[derive(Clone, Copy)]
pub(crate) struct Gc {
    pub(crate) record: GcRecord,
    pub(crate) forced: bool,
}

impl GcLog {
    /// One more listener. Gives its reader id, starting at the next record.
    pub(crate) fn open(&self) -> u32 {
        if self.readers.borrow().is_empty() {
            ep9_heap::set_gc_log(true);
        }
        self.pull(false);
        let at = self.gone.get() + self.list.borrow().len() as u64;
        let mut readers = self.readers.borrow_mut();
        let mut id = self.next_reader.get().wrapping_add(1);
        while readers.contains_key(&id) {
            id = id.wrapping_add(1);
        }
        self.next_reader.set(id);
        readers.insert(id, at);
        id
    }

    pub(crate) fn close(&self, id: u32) {
        let empty = {
            let mut readers = self.readers.borrow_mut();
            readers.remove(&id);
            readers.is_empty()
        };
        if empty {
            ep9_heap::set_gc_log(false);
            let n = self.list.take().len() as u64;
            self.gone.set(self.gone.get() + n);
        } else {
            self.trim();
        }
    }

    /// Takes the new records of the heap. The global `gc()` does it before and after its work.
    pub(crate) fn pull(&self, forced: bool) {
        if !self.readers.borrow().is_empty() {
            let new = ep9_heap::take_gc_log().into_iter();
            let mut list = self.list.borrow_mut();
            list.extend(new.map(|record| Gc { record, forced }));
        }
    }

    /// The unread records for reader `id`, advancing its cursor and draining consumed entries.
    pub(crate) fn since(&self, id: u32) -> Vec<Gc> {
        self.pull(false);
        let Some(from) = self.readers.borrow().get(&id).copied() else {
            return Vec::new();
        };
        let (new, next) = {
            let list = self.list.borrow();
            let skip = usize::try_from(from.saturating_sub(self.gone.get())).unwrap_or(usize::MAX);
            let new = list.get(skip..).unwrap_or_default().to_vec();
            (new, self.gone.get() + list.len() as u64)
        };
        if let Some(cursor) = self.readers.borrow_mut().get_mut(&id) {
            *cursor = next;
        }
        self.trim();
        new
    }

    /// Drops entries already consumed by every active reader and advances `gone`.
    fn trim(&self) {
        let Some(min_cursor) = self.readers.borrow().values().copied().min() else {
            return;
        };
        let drop_n =
            usize::try_from(min_cursor.saturating_sub(self.gone.get())).unwrap_or(usize::MAX);
        if drop_n == 0 {
            return;
        }
        let mut list = self.list.borrow_mut();
        let drop_n = drop_n.min(list.len());
        list.drain(..drop_n);
        self.gone.set(self.gone.get() + drop_n as u64);
        if list.capacity() > 4096 && list.len() < list.capacity() / 4 {
            let target = list.len().max(64);
            list.shrink_to(target);
        }
    }
}

fn profiler_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("GCProfiler", 0, new_profiler);
    t.method("start", 0, start_profiler);
    t.method("stop", 0, stop_profiler);
    t.method(WellKnownSymbol::DISPOSE, 0, dispose_profiler);
}

/// The places of the record of a `GCProfiler`: the number of its first record (undefined: it does not run), and the
/// time of its start.
const FROM: u64 = 0;
const SINCE: u64 = 1;

fn new_profiler<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(nt) = nt.as_object() else {
        return Err(fail::no_new(cx, &args, "GCProfiler"));
    };
    let data = Data::of(cx, &args)?;
    let proto = cx.get_prototype_from_constructor(nt, ep9_vm::IntrinsicId::ObjectPrototype)?;
    let record = cx.new_record(&[Local::undefined(), Local::undefined()]);
    let name = data.key(cx, V8::Handle)?;
    Ok(cx.new_private_object(proto, name, record).into())
}

fn now_ms() -> f64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0.0, |d| d.as_millis() as f64)
}

fn start_profiler<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = handle_of(cx, this, &args)?;
    if cx
        .dense_element(record, FROM)
        .is_none_or(|v| v.is_undefined())
    {
        let from = shared(cx)?.gc_log.open();
        cx.set_index(record, FROM, Local::number(from as f64), true)?;
        cx.set_index(record, SINCE, Local::number(now_ms()), true)?;
    }
    Ok(Local::undefined())
}

fn stop_profiler<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = handle_of(cx, this, &args)?;
    let Some(reader) = cx.dense_element(record, FROM).and_then(|v| v.as_number()) else {
        return Ok(Local::undefined());
    };
    let since = cx
        .dense_element(record, SINCE)
        .unwrap_or(Local::undefined());
    cx.set_index(record, FROM, Local::undefined(), true)?;
    let rt = shared(cx)?;
    let reader = reader as u32;
    let list = rt.gc_log.since(reader);
    rt.gc_log.close(reader);
    let statistics = cx.new_array();
    for (i, Gc { record: r, .. }) in (0u64..).zip(list) {
        let o = cx.new_object();
        let kind = cx.new_string(if r.minor {
            "Scavenge"
        } else {
            "MarkSweepCompact"
        })?;
        cx.create_data_property_or_throw(o, "gcType", kind)?;
        let before = heap_at(cx, r.committed, r.used_before)?;
        cx.create_data_property_or_throw(o, "beforeGC", before)?;
        let cost = Local::number(r.pause.as_micros() as f64);
        cx.create_data_property_or_throw(o, "cost", cost)?;
        let after = heap_at(cx, r.committed, r.used_after)?;
        cx.create_data_property_or_throw(o, "afterGC", after)?;
        cx.create_data_property_index_or_throw(statistics, i, o)?;
    }
    let out = cx.new_object();
    cx.create_data_property_or_throw(out, "version", Local::int32(1))?;
    cx.create_data_property_or_throw(out, "startTime", since)?;
    cx.create_data_property_or_throw(out, "statistics", statistics)?;
    cx.create_data_property_or_throw(out, "endTime", Local::number(now_ms()))?;
    Ok(out.into())
}

/// `beforeGC` and `afterGC`.
fn heap_at<'s>(cx: &mut Cx<'s>, committed: u64, used: u64) -> JsResult<Local<'s, JsObject>> {
    let s = cx.heap_sizes();
    let (all, used) = (committed as f64, used as f64);
    let heap = cx.new_object();
    for (name, v) in [
        ("totalHeapSize", all),
        ("totalHeapSizeExecutable", 0.0),
        ("totalPhysicalSize", all),
        ("totalAvailableSize", (s.limit as f64 - used).max(0.0)),
        ("totalGlobalHandlesSize", 0.0),
        ("usedGlobalHandlesSize", 0.0),
        ("usedHeapSize", used),
        ("heapSizeLimit", s.limit as f64),
        ("mallocedMemory", 0.0),
        ("externalMemory", s.external as f64),
        ("peakMallocedMemory", 0.0),
    ] {
        cx.create_data_property_or_throw(heap, name, Local::number(v))?;
    }
    let list = cx.new_array();
    let all = spaces(all, (s.large as f64).min(all), used);
    for (i, (name, [size, used])) in (0u64..).zip(SPACES.iter().zip(all)) {
        let o = cx.new_object();
        let name = cx.new_string(name)?;
        cx.create_data_property_or_throw(o, "spaceName", name)?;
        for (key, v) in [
            ("spaceSize", size),
            ("spaceUsedSize", used),
            ("spaceAvailableSize", (size - used).max(0.0)),
            ("physicalSpaceSize", size),
        ] {
            cx.create_data_property_or_throw(o, key, Local::number(v))?;
        }
        cx.create_data_property_index_or_throw(list, i, o)?;
    }
    let out = cx.new_object();
    cx.create_data_property_or_throw(out, "heapStatistics", heap)?;
    cx.create_data_property_or_throw(out, "heapSpaceStatistics", list)?;
    Ok(out)
}

fn dispose_profiler<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    stop_profiler(cx, this, args, nt)?;
    Ok(Local::undefined())
}

// ---- the startup snapshot --------------------------------------------------------------------------------------

fn snapshot_table(t: &mut HostTable) {
    t.file("node:internal/v8/startup_snapshot");
    for name in [
        "addDeserializeCallback",
        "addSerializeCallback",
        "setDeserializeMainFunction",
    ] {
        t.method(name, 2, not_building).enumerable().constructs();
    }
    t.method("isBuildingSnapshot", 0, is_building).enumerable();
}

fn not_building<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(errors::throw_with(cx, Code::NotBuildingSnapshot, &[]))
}

fn is_building<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // (node gives the number of its flag)
    Ok(Local::int32(0))
}

// ---- the module ----------------------------------------------------------------------------------------------------

/// The record of the module in the keep table.
pub(super) const RECORD: &str = "ep9:v8";

fn exports_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("cachedDataVersionTag", 0, version_tag)
        .enumerable();
    t.method("getHeapSnapshot", 1, get_heap_snapshot)
        .enumerable()
        .constructs();
    t.method("getHeapStatistics", 0, heap_statistics)
        .enumerable()
        .constructs();
    t.method("getHeapSpaceStatistics", 0, heap_space_statistics)
        .enumerable()
        .constructs();
    t.method("getHeapCodeStatistics", 0, heap_code_statistics)
        .enumerable()
        .constructs();
    t.method("getCppHeapStatistics", 0, cpp_heap_statistics)
        .enumerable()
        .constructs();
    t.method("setFlagsFromString", 1, set_flags)
        .enumerable()
        .constructs();
}

/// The functions behind the classes, which have the record of the module too.
fn more_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("deserialize", 1, serdes::deserialize)
        .enumerable()
        .constructs();
    t.method("takeCoverage", 0, no_coverage).enumerable();
    t.method("stopCoverage", 0, no_coverage).enumerable();
    t.method("serialize", 1, serdes::serialize)
        .enumerable()
        .constructs();
    t.method("writeHeapSnapshot", 2, write_heap_snapshot)
        .enumerable()
        .constructs();
    t.item("promiseHooks", V8::PromiseHooks as u32).enumerable();
    t.method("queryObjects", 1, query_objects)
        .enumerable()
        .constructs();
    t.item("startupSnapshot", V8::Snapshot as u32).enumerable();
    t.method("setHeapSnapshotNearHeapLimit", 1, near_heap_limit)
        .enumerable()
        .constructs();
    t.item("GCProfiler", V8::GcProfiler as u32).enumerable();
    t.method("isStringOneByteRepresentation", 1, is_one_byte)
        .enumerable()
        .constructs();
    t.method("startCpuProfile", 0, start_cpu_profile)
        .enumerable()
        .constructs();
}

/// Makes the record of the module.
pub(super) fn make_record<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let data = Data::make::<{ V8::Len as usize }>(cx);
    data.put(cx, V8::K, k)?;
    let name = cx.new_private_name("#handle");
    data.put(cx, V8::Handle, name.value())?;
    let serdes = serdes::make(cx, k)?;
    data.put(cx, V8::Serdes, serdes.value())?;
    let hooks = promise_hooks::make(cx)?;
    data.put(cx, V8::PromiseHooks, hooks)?;
    let snapshot = cx.new_object();
    cx.define_host_members(snapshot, snapshot_table, Local::undefined())?;
    data.put(cx, V8::Snapshot, snapshot)?;
    let profiler = cx.new_host_class(profiler_table, data.value(), None)?;
    data.put(cx, V8::GcProfiler, profiler)?;
    Ok(data.value())
}

/// Makes the exports of `node:v8`.
pub(super) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let data = data_of(cx, k)?;
    let serdes = data.object(cx, V8::Serdes)?;
    let o = cx.new_object();
    cx.define_host_members(o, exports_table, data.value())?;
    if let Some(serdes) = Data::from(serdes.into()) {
        for (name, at) in [
            ("Serializer", Sd::Serializer),
            ("Deserializer", Sd::Deserializer),
            ("DefaultSerializer", Sd::DefaultSerializer),
            ("DefaultDeserializer", Sd::DefaultDeserializer),
        ] {
            let class = serdes.object(cx, at)?;
            cx.create_data_property_or_throw(o, name, class)?;
        }
    }
    cx.define_host_members(o, more_table, data.value())?;
    Ok(o.into())
}

/// The names of `import { .. } from 'node:v8'`.
pub(super) const NAMES: &[&str] = &[
    "DefaultDeserializer",
    "DefaultSerializer",
    "Deserializer",
    "GCProfiler",
    "Serializer",
    "cachedDataVersionTag",
    "deserialize",
    "getCppHeapStatistics",
    "getHeapCodeStatistics",
    "getHeapSnapshot",
    "getHeapSpaceStatistics",
    "getHeapStatistics",
    "isStringOneByteRepresentation",
    "promiseHooks",
    "queryObjects",
    "serialize",
    "setFlagsFromString",
    "setHeapSnapshotNearHeapLimit",
    "startCpuProfile",
    "startupSnapshot",
    "stopCoverage",
    "takeCoverage",
    "writeHeapSnapshot",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snapshot_has_the_sizes() {
        let text = snapshot_text(10, 20, 30);
        assert!(text.contains("\"node_count\":4,\"edge_count\":3"), "{text}");
        for part in [
            "9,2,3,10,0,0",
            "9,3,5,20,0,0",
            "9,4,7,30,0,0",
            "3,2,6",
            "3,4,18",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
    }

    #[test]
    fn the_date_has_its_form() {
        let date = utc_date();
        assert_eq!(date.len(), 15, "{date}");
        assert!(
            date.as_str() > "20260101.000000" && date.contains('.'),
            "{date}"
        );
    }

    #[test]
    fn gc_log_drains_consumed_entries() {
        let log = GcLog::default();
        let r1 = log.open();
        let r2 = log.open();
        let rec = || Gc {
            record: GcRecord {
                minor: true,
                start: std::time::Instant::now(),
                pause: std::time::Duration::from_micros(10),
                young_bytes: 0,
                marked_bytes: 0,
                used_before: 0,
                used_after: 0,
                committed: 0,
            },
            forced: true,
        };
        {
            let mut list = log.list.borrow_mut();
            for _ in 0..50 {
                list.push(rec());
            }
        }
        // r1 consumes all 50, but r2 hasn't read them yet, so list retains them.
        assert_eq!(log.since(r1).len(), 50);
        assert_eq!(log.list.borrow().len(), 50);
        assert_eq!(log.gone.get(), 0);
        // Once r2 consumes them too, all 50 are drained and `gone` advances.
        assert_eq!(log.since(r2).len(), 50);
        assert!(log.list.borrow().is_empty());
        assert_eq!(log.gone.get(), 50);
        // Closing r2 and pushing more entries lets r1 drain immediately.
        log.close(r2);
        {
            let mut list = log.list.borrow_mut();
            for _ in 0..10 {
                list.push(rec());
            }
        }
        assert_eq!(log.since(r1).len(), 10);
        assert!(log.list.borrow().is_empty());
        assert_eq!(log.gone.get(), 60);
        log.close(r1);
    }
}
