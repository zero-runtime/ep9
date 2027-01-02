//! Shared closure data (`ChildData`), cached templates, and compact non-generic JS helpers for
//! `node:child_process`.
//!
//! All JS references live inside one GC-traced record (`Data`) so Rust holds zero JS references
//! between calls (H40 rule 4). Cold/shared helpers are `#[inline(never)]` to avoid monomorphization
//! bloat in `.text`.

use ep9_vm::{
    Cx, ErrorKind, HostFn, IntrinsicId, JsArray, JsKey, JsObject, JsResult, JsStr, Local,
    ObjectClass, PropertyDescriptor, Throw, WellKnownSymbol,
};

use super::super::errors::{self, Code};
use super::super::event_target::data::{Data, Item};
use super::super::{buffer, event_target, get, inspect};
use crate::keep;

/// Stack frame filename matching Node.js `lib/child_process.js`.
pub(super) const FILE_CP: &str = "node:child_process";
/// Stack frame filename matching Node.js `lib/internal/child_process.js`.
pub(super) const FILE_INTERNAL: &str = "node:internal/child_process";

/// Slots of the module-wide closure data record (`Data`).
#[derive(Clone, Copy)]
pub(super) enum Cp {
    Keep,
    EventEmitter,
    Exports,
    ChildProcessClass,
    ChildProcessProto,
    SpawnProtoFn,
    BufferCtor,
    BufferCaptured,
    ProcessClass,
    ProcessProto,
    ProcessSpawnFn,
    ProcessKillFn,
    ProcessRefFn,
    ProcessUnrefFn,
    ControlClass,
    SocketListSendClass,
    SocketListReceiveClass,
    ChildrenMap,
    IsWindows,
    EmittedDep0190,
    EmittedDep0129,
    ProtoFreeEpoch,
    // Private field names (hidden internal state)
    PrivProcId,
    PrivProcEntry,
    PrivControl,
    /// `kIsUsedAsStdio`: a stream that is the descriptor of a child.
    SymUsedAsStdio,
    /// `kChannelHandle`.
    SymChannelHandle,
    // Lazily cached shared callback closures
    FnFlushStdio,
    FnOnErrorNt,
    FnOnSpawnNt,
    // Timers captured at require('child_process') time (matches Node's require('timers') capture)
    FnSetTimeout,
    FnClearTimeout,
    FnSetImmediate,
    // Lazily cached object templates
    LikeChildProcess,
    LikeSpawnSyncOk,
    LikeSpawnSyncErr,
    LikeExecResult,
    LikeProcess,
    LikeStdioIgnore,
    LikeStdioPipe,
    LikeStdioFd,
    LikeStdioInherit,
    // Cached keys / symbols
    KeyOnexit,
    KeyPid,
    KeyEmit,
    KeySpawn,
    KeyKill,
    KeyExecFile,
    SymCustomPromisify,
    Len,
}

impl Item for Cp {
    #[inline(always)]
    fn at(self) -> u64 {
        self as u64
    }
}

pub(super) type ChildData<'s> = Data<'s>;

/// Non-generic `ChildData::put` to avoid per-type monomorphization in `.text`.
#[inline(never)]
pub(super) fn put_d<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    slot: Cp,
    val: Local<'s>,
) -> JsResult<()> {
    d.put(cx, slot, val)
}

/// Non-generic `ChildData::key` to keep `.text` compact.
#[inline(never)]
pub(super) fn key_d<'s>(cx: &mut Cx<'s>, d: ChildData<'s>, slot: Cp) -> JsResult<Local<'s, JsKey>> {
    d.key(cx, slot)
}

/// Non-generic `cx.call(f, this, args)` to keep `.text` compact.
#[inline(never)]
pub(super) fn call_fn<'s>(
    cx: &mut Cx<'s>,
    f: Local<'s>,
    this: Local<'s>,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    cx.call(f, this, args)
}

/// Matches a JS string against an ASCII table in a single flatten pass (non-unrolled runtime
/// slice to avoid LLVM code bloat from unrolling large static arrays).
#[inline(never)]
pub(super) fn match_ascii_table<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    names: &[&str],
) -> JsResult<Option<usize>> {
    let Some(s) = v.as_string() else {
        return Ok(None);
    };
    let len = cx.string_len(s);
    if len == 0 || len > 24 {
        return Ok(None);
    }
    let flat = cx.flatten(s)?;
    let mut buf = [0u8; 24];
    let bytes: &[u8] = match cx.json_units(flat) {
        JsStr::Latin1(b) => b,
        JsStr::Utf16(u) => {
            if let Some(dst) = buf.get_mut(..u.len()) {
                for (d, &c) in dst.iter_mut().zip(u) {
                    if c > 0x7f {
                        return Ok(None);
                    }
                    *d = c as u8;
                }
                dst
            } else {
                return Ok(None);
            }
        }
    };
    Ok(names
        .iter()
        .position(|&n| n.len() == bytes.len() && n.as_bytes() == bytes))
}

/// Concatenates string slices without `core::fmt::Arguments` overhead in `.text`.
#[inline(never)]
pub(super) fn concat_strs(parts: &[&str]) -> String {
    let total: usize = parts.iter().map(|s| s.len()).sum();
    let mut out = String::with_capacity(total);
    for &p in parts {
        out.push_str(p);
    }
    out
}

/// Writes `val` into `arr[slot]` safely even when `Cx::set_human_fast_paths(false)` is active.
#[inline(never)]
pub(super) fn set_slot<'s>(
    cx: &mut Cx<'s>,
    arr: Local<'s, JsArray>,
    slot: u64,
    val: Local<'s>,
) -> JsResult<()> {
    if cx.set_dense_item(arr, slot, val) {
        return Ok(());
    }
    cx.create_data_property_index_or_throw(arr, slot, val)
}

/// Reads `arr[slot]` from an internal record array.
#[inline(always)]
pub(super) fn get_slot<'s>(cx: &Cx<'s>, arr: Local<'s, JsArray>, slot: u64) -> Local<'s> {
    cx.dense_element(arr, slot).unwrap_or(Local::undefined())
}

/// Creates a data property on `o` with default `{ writable: true, enumerable: true, configurable: true }`.
#[inline(never)]
pub(super) fn put_prop<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    name: &str,
    val: Local<'s>,
) -> JsResult<()> {
    cx.create_data_property_or_throw(o, name, val)
}

/// Assigns `o[name] = val` in strict mode.
#[inline(never)]
pub(super) fn assign_prop<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s>,
    name: &str,
    val: Local<'s>,
) -> JsResult<()> {
    cx.put(o, name, val)
}

/// Reads `v[name]`.
#[inline(never)]
pub(super) fn get_prop<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<Local<'s>> {
    cx.get_v(v, name)
}

/// Outlined `cx.new_string(s)` returning `Local` to keep `.text` compact.
#[inline(never)]
pub(super) fn js_str<'s>(cx: &mut Cx<'s>, s: &str) -> JsResult<Local<'s>> {
    Ok(cx.new_string(s)?.into())
}

/// Outlined `cx.to_rust_string(v)` to avoid generic monomorphizations in `.text`.
#[inline(never)]
pub(super) fn to_str<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    cx.to_rust_string(v)
}

/// Outlined `cx.get_index(obj, i)` to avoid generic monomorphizations in `.text`.
#[inline(never)]
pub(super) fn get_idx<'s>(
    cx: &mut Cx<'s>,
    obj: Local<'s, JsObject>,
    i: u64,
) -> JsResult<Local<'s>> {
    cx.get_index(obj, i)
}

/// Outlined `cx.create_data_property_index_or_throw(obj, i, val)` to avoid generic bloat.
#[inline(never)]
pub(super) fn set_idx<'s>(
    cx: &mut Cx<'s>,
    obj: Local<'s, JsObject>,
    i: u64,
    val: Local<'s>,
) -> JsResult<()> {
    cx.create_data_property_index_or_throw(obj, i, val)
}

/// Reads `obj.length` as `LengthOfArrayLike` (`ToLength`, ES2024 §7.3.18).
#[inline(never)]
pub(super) fn obj_len<'s>(cx: &mut Cx<'s>, obj: Local<'s, JsObject>) -> JsResult<u64> {
    let v = cx.get(obj, "length")?;
    cx.to_length(v)
}

/// Invokes a timer function captured at `require('child_process')` time (`Cp::FnSetTimeout`,
/// `Cp::FnClearTimeout`, or `Cp::FnSetImmediate`), matching Node's `require('timers')` capture.
#[inline(never)]
pub(super) fn call_timer<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    slot: Cp,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let f = d.item(cx, slot);
    if !f.is_callable() {
        return Err(cx.throw_type_error("timer is not a function"));
    }
    call_fn(cx, f, Local::undefined(), args)
}

/// Calls `target.emit(event, ...rest)` via cached `Cp::KeyEmit`.
#[inline(never)]
pub(super) fn emit_ev<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    target: Local<'s>,
    event: &str,
    rest: &[Local<'s>],
) -> JsResult<()> {
    let ev = js_str(cx, event)?;
    let emit_key = key_d(cx, d, Cp::KeyEmit)?;
    let mut buf = [Local::undefined(); 4];
    if let Some(slice) = buf.get_mut(..rest.len() + 1)
        && let Some((first, tail)) = slice.split_first_mut()
    {
        *first = ev;
        tail.copy_from_slice(rest);
        call_method_key(cx, target, emit_key, slice)?;
        return Ok(());
    }
    Ok(())
}

/// Calls `target[method](event, cb)` (e.g. `on`, `once`, `addListener`).
#[inline(never)]
pub(super) fn on_ev<'s>(
    cx: &mut Cx<'s>,
    target: Local<'s>,
    method: &str,
    event: &str,
    cb: Local<'s>,
) -> JsResult<()> {
    let ev = js_str(cx, event)?;
    call_method(cx, target, method, &[ev, cb])?;
    Ok(())
}

/// Creates multiple data properties on `o` in order (keeps `.text` compact).
#[inline(never)]
pub(super) fn put_props<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    pairs: &[(&str, Local<'s>)],
) -> JsResult<()> {
    for &(name, val) in pairs {
        cx.create_data_property_or_throw(o, name, val)?;
    }
    Ok(())
}

/// Assigns multiple properties on `o` in strict mode in order (keeps `.text` compact).
#[inline(never)]
pub(super) fn assign_props<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s>,
    pairs: &[(&str, Local<'s>)],
) -> JsResult<()> {
    for &(name, val) in pairs {
        cx.put(o, name, val)?;
    }
    Ok(())
}

/// Copies `0..LengthOfArrayLike(src)` elements from `src` into `dst` starting at `at`,
/// throwing `RangeError` if the result exceeds `u32::MAX`, preserving holes (exact
/// `Array.prototype.slice` semantics), and polling interrupts every 256 iterations.
#[inline(never)]
pub(super) fn copy_array_items<'s>(
    cx: &mut Cx<'s>,
    dst: Local<'s, JsArray>,
    src: Local<'s, JsObject>,
    at: u64,
) -> JsResult<u64> {
    let n = obj_len(cx, src)?;
    let Some(end) = at.checked_add(n).filter(|&e| e <= u64::from(u32::MAX)) else {
        return Err(cx.throw_range_error("Invalid array length"));
    };
    let dense = src.as_array();
    for i in 0..n {
        if (i & 255) == 255 {
            cx.poll_interrupt()?;
        }
        if let Some(a) = dense
            && let Some(v) = cx.dense_element(a, i)
        {
            set_idx(cx, dst.into(), at + i, v)?;
            continue;
        }
        if cx.has_index(src, i)? {
            let v = get_idx(cx, src, i)?;
            set_idx(cx, dst.into(), at + i, v)?;
        }
    }
    cx.set(dst, "length", Local::number(end as f64), true)?;
    Ok(end)
}

/// `to = [...from]`: how many there are. `what`: the name of `from` in the error for a value that is not iterable.
pub(in crate::node) fn spread<'s>(
    cx: &mut Cx<'s>,
    to: Local<'s, JsArray>,
    from: Local<'s>,
    what: &str,
) -> JsResult<u64> {
    if let Some(list) = from.as_array() {
        return copy_array_items(cx, to, list.into(), 0);
    }
    let key = cx.well_known_symbol(WellKnownSymbol::ITERATOR);
    let method = match from.is_undefined_or_null() {
        true => from,
        false => cx.get_v(from, key)?,
    };
    if !method.is_callable() {
        return Err(cx.throw_type_error(&format!("{what} is not iterable")));
    }
    let mut steps = cx.get_iterator_from_method(from, method)?;
    let mut count = 0;
    while let Some(v) = cx.iterator_step_value(&mut steps)? {
        set_idx(cx, to.into(), count, v)?;
        count += 1;
    }
    Ok(count)
}

/// Outlined `cx.new_builtin_closure` returning `Local` to keep `.text` compact.
#[inline(never)]
pub(super) fn mk_cb<'s>(
    cx: &mut Cx<'s>,
    f: HostFn,
    name: &'static str,
    len: u32,
    data: Local<'s>,
) -> Local<'s> {
    cx.new_builtin_closure(f, name, len, data).into()
}

/// Outlined `cx.new_record` to keep `.text` compact.
#[inline(never)]
pub(super) fn mk_rec<'s>(cx: &mut Cx<'s>, items: &[Local<'s>]) -> Local<'s, JsArray> {
    cx.new_record(items)
}

/// Throws `ERR_INVALID_ARG_TYPE` (outlined, zero heap allocation).
#[cold]
#[inline(never)]
pub(super) fn throw_arg_type<'s>(
    cx: &mut Cx<'s>,
    name: &str,
    expected: &[&str],
    actual: Local<'s>,
) -> Throw {
    let name_w = name.into();
    match expected {
        [a] => errors::invalid_arg_type(cx, &name_w, &[(*a).into()], actual),
        [a, b] => errors::invalid_arg_type(cx, &name_w, &[(*a).into(), (*b).into()], actual),
        [a, b, c] => errors::invalid_arg_type(
            cx,
            &name_w,
            &[(*a).into(), (*b).into(), (*c).into()],
            actual,
        ),
        [a, b, c, d] => errors::invalid_arg_type(
            cx,
            &name_w,
            &[(*a).into(), (*b).into(), (*c).into(), (*d).into()],
            actual,
        ),
        _ => errors::invalid_arg_type(cx, &name_w, &[], actual),
    }
}

/// Throws `ERR_INVALID_ARG_VALUE` (outlined to keep `.text` compact).
#[cold]
#[inline(never)]
pub(super) fn throw_arg_val<'s>(
    cx: &mut Cx<'s>,
    name: &str,
    actual: Local<'s>,
    reason: &str,
) -> Throw {
    errors::invalid_arg_value(cx, &name.into(), actual, &reason.into())
}

/// Throws `ERR_INVALID_ARG_VALUE` for a string containing a NUL byte.
#[cold]
#[inline(never)]
pub(super) fn throw_no_nul<'s>(cx: &mut Cx<'s>, prop: &str, val: Local<'s>) -> Throw {
    throw_arg_val(cx, prop, val, "must be a string without null bytes")
}

/// Calls `target[name](...args)` dynamically.
#[inline(never)]
pub(super) fn call_method<'s>(
    cx: &mut Cx<'s>,
    target: Local<'s>,
    name: &str,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let f = cx.get_v(target, name)?;
    if !f.is_callable() {
        return Err(cx.throw_type_error(&concat_strs(&[name, " is not a function"])));
    }
    call_fn(cx, f, target, args)
}

/// Calls `target[key](...args)` dynamically.
#[inline(never)]
pub(super) fn call_method_key<'s>(
    cx: &mut Cx<'s>,
    target: Local<'s>,
    key: Local<'s, JsKey>,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    let f = cx.get_v(target, key)?;
    if !f.is_callable() {
        let name = cx.to_rust_string(key.value())?;
        return Err(cx.throw_type_error(&concat_strs(&[&name, " is not a function"])));
    }
    call_fn(cx, f, target, args)
}

/// Returns `K` from `d`.
#[inline(never)]
pub(super) fn keep_of<'s>(cx: &mut Cx<'s>, d: ChildData<'s>) -> JsResult<Local<'s, JsObject>> {
    d.object(cx, Cp::Keep)
}

/// Returns `node:process` (loaded lazily on first use).
#[inline(never)]
pub(super) fn get_process<'s>(cx: &mut Cx<'s>, d: ChildData<'s>) -> JsResult<Local<'s>> {
    let k = keep_of(cx, d)?;
    get(cx, k, "node:process")
}

/// Returns the `Buffer` class captured at `require('child_process')` time if `node:buffer` was
/// already loaded, or loads the pristine `Buffer` class from `ep9:buffer` slot 3 on first use.
#[inline(never)]
pub(super) fn get_buffer_ctor<'s>(cx: &mut Cx<'s>, d: ChildData<'s>) -> JsResult<Local<'s>> {
    if d.item(cx, Cp::BufferCaptured).as_bool() == Some(true) {
        return Ok(d.item(cx, Cp::BufferCtor));
    }
    let k = keep_of(cx, d)?;
    get(cx, k, "node:buffer")?;
    let rec = keep::mods_get(cx, k, buffer::RECORD)?.unwrap_or(Local::undefined());
    let ctor = rec
        .as_array()
        .and_then(|a| cx.dense_element(a, 3))
        .unwrap_or(Local::undefined());
    put_d(cx, d, Cp::BufferCtor, ctor)?;
    put_d(cx, d, Cp::BufferCaptured, Local::boolean(true))?;
    Ok(ctor)
}

/// Calls `process.nextTick(f, ...rest)` dynamically so pre- and post-import hooks run.
#[inline(never)]
pub(super) fn next_tick<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    f: Local<'s>,
    rest: &[Local<'s>],
) -> JsResult<()> {
    let proc = get_process(cx, d)?;
    let nt = cx.get_v(proc, "nextTick")?;
    if !nt.is_callable() {
        return Err(cx.throw_type_error("process.nextTick is not a function"));
    }
    let mut buf = [Local::undefined(); 4];
    if let Some(slice) = buf.get_mut(..rest.len() + 1)
        && let Some((first, tail)) = slice.split_first_mut()
    {
        *first = f;
        tail.copy_from_slice(rest);
        call_fn(cx, nt, proc, slice)?;
        return Ok(());
    }
    let mut b = cx.args_builder();
    b.push(cx, f)?;
    for &v in rest {
        b.push(cx, v)?;
    }
    cx.call_built(nt, proc, b)?;
    Ok(())
}

/// Returns or lazily allocates a shared callback function stored in `d[slot]`.
#[inline(never)]
pub(super) fn shared_fn<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    slot: Cp,
    name: &'static str,
    length: u32,
    f: HostFn,
) -> JsResult<Local<'s>> {
    let existing = d.item(cx, slot);
    if !existing.is_undefined() {
        return Ok(existing);
    }
    let func = cx.new_builtin_closure(f, name, length, d.value());
    put_d(cx, d, slot, func.into())?;
    Ok(func.into())
}

/// Lazily creates a plain object template cached at `d[slot]`.
#[inline(never)]
pub(super) fn ensure_template<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    slot: Cp,
    names: &[&str],
) -> JsResult<Local<'s, JsObject>> {
    if let Some(tpl) = d.like(cx, slot) {
        return Ok(tpl);
    }
    let proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let empty = cx.key("");
    let mut buf = [(empty, Local::undefined()); 8];
    let count = names.len().min(buf.len());
    if let Some(dst) = buf.get_mut(..count) {
        for (pair, &name) in dst.iter_mut().zip(names) {
            pair.0 = cx.key(name);
        }
        let tpl = cx.new_template(proto, dst);
        put_d(cx, d, slot, tpl.into())?;
        return Ok(tpl);
    }
    Ok(cx.new_object())
}

/// Creates a plain object from a cached template, with safe fallback when `human_fast_paths` is off.
#[inline(never)]
pub(super) fn object_from_template<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    slot: Cp,
    names: &[&str],
    vals: &[Local<'s>],
) -> JsResult<Local<'s, JsObject>> {
    let tpl = ensure_template(cx, d, slot, names)?;
    if let Some(o) = cx.new_object_from(tpl, vals) {
        return Ok(o);
    }
    let o = cx.new_object();
    for (&name, &val) in names.iter().zip(vals) {
        cx.create_data_property_or_throw(o, name, val)?;
    }
    Ok(o)
}

/// Lazily creates the null-prototype internal `Map` of active children (`id -> child_entry`).
#[inline(never)]
pub(super) fn ensure_children_map<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
) -> JsResult<Local<'s, JsObject>> {
    if let Some(m) = d.item(cx, Cp::ChildrenMap).as_object() {
        return Ok(m);
    }
    let m = cx.new_collection(Local::null(), ObjectClass::Map);
    put_d(cx, d, Cp::ChildrenMap, m.into())?;
    Ok(m)
}

/// Returns `true` if `isWindows` was captured as `true` at `require('child_process')` time.
#[inline(always)]
pub(super) fn is_windows<'s>(cx: &Cx<'s>, d: ChildData<'s>) -> bool {
    d.item(cx, Cp::IsWindows).as_bool() == Some(true)
}

/// Checks if a JS string equals `target` without allocating a Rust `String`.
#[inline(never)]
pub(super) fn is_str_eq<'s>(cx: &mut Cx<'s>, v: Local<'s>, target: &str) -> JsResult<bool> {
    let Some(s) = v.as_string() else {
        return Ok(false);
    };
    if cx.string_len(s) != target.len() {
        return Ok(false);
    }
    let flat = cx.flatten(s)?;
    Ok(match cx.json_units(flat) {
        JsStr::Latin1(b) => b == target.as_bytes(),
        JsStr::Utf16(u) => {
            u.len() == target.len()
                && u.iter()
                    .zip(target.as_bytes())
                    .all(|(&c, &b)| c == u16::from(b))
        }
    })
}

/// Returns `true` if the JS string `v` contains a NUL (`\0`) code unit.
#[inline(never)]
pub(super) fn str_contains_nul<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
    let Some(s) = v.as_string() else {
        return Ok(false);
    };
    let flat = cx.flatten(s)?;
    Ok(match cx.json_units(flat) {
        JsStr::Latin1(b) => b.contains(&0),
        JsStr::Utf16(u) => u.contains(&0),
    })
}

/// Builds `new Error("ep9_rt has no body for {what} yet")` with `code = 'ERR_METHOD_NOT_IMPLEMENTED'`.
#[cold]
#[inline(never)]
pub(super) fn throw_not_built(cx: &mut Cx<'_>, what: &str) -> Throw {
    let msg = concat_strs(&["ep9_rt has no body for ", what, " yet"]);
    errors::throw_code(cx, ErrorKind::Error, &msg, "ERR_METHOD_NOT_IMPLEMENTED")
}

/// Builds Node's `ErrnoException` (`new Error("${syscall} ${code}")` with `errno`, `code`, `syscall`).
#[cold]
#[inline(never)]
pub(super) fn make_errno_exception<'s>(
    cx: &mut Cx<'s>,
    code: &str,
    errno: i32,
    syscall: &str,
) -> JsResult<Local<'s, JsObject>> {
    let proto = cx.intrinsic(IntrinsicId::ErrorPrototype);
    let msg = cx.new_string(&concat_strs(&[syscall, " ", code]))?;
    let ex = cx.new_error_object(proto, Some(msg));
    let code_js = cx.new_string(code)?;
    let sys_js = cx.new_string(syscall)?;
    cx.put(ex, "errno", Local::int32(errno))?;
    cx.put(ex, "code", code_js)?;
    cx.put(ex, "syscall", sys_js)?;
    Ok(ex)
}

/// Copies own enumerable properties of `src` onto `dst` (`Object.assign(dst, src)`).
#[cold]
#[inline(never)]
pub(super) fn assign_own_enumerable<'s>(
    cx: &mut Cx<'s>,
    dst: Local<'s, JsObject>,
    src: Local<'s, JsObject>,
) -> JsResult<()> {
    let keys = cx.own_property_keys(src)?;
    let n = cx.array_length(keys).unwrap_or(0);
    for i in 0..n {
        let k = get_idx(cx, keys.into(), i)?;
        let pk = cx.to_property_key(k)?;
        if cx
            .get_own_property(src, pk)?
            .is_some_and(|d| d.enumerable == Some(true))
        {
            let v = cx.get(src, pk)?;
            cx.put(dst, pk, v)?;
        }
    }
    Ok(())
}

/// Constructs `new AbortError(undefined, { cause: reason })` via `ep9:errors`.
#[cold]
#[inline(never)]
pub(super) fn new_abort_error<'s>(
    cx: &mut Cx<'s>,
    d: ChildData<'s>,
    reason: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = keep_of(cx, d)?;
    let errs = get(cx, k, event_target::ERRORS)?;
    let ctor = cx.get_v(errs, "AbortError")?;
    let opts = cx.new_object();
    put_prop(cx, opts, "cause", reason)?;
    Ok(cx
        .construct(ctor, &[Local::undefined(), opts.into()], ctor)?
        .into())
}

/// Constructs a Node coded error without throwing (`new ERR_CHILD_PROCESS_STDIO_MAXBUFFER(name)`).
#[cold]
#[inline(never)]
pub(super) fn new_max_buffer_error<'s>(
    cx: &mut Cx<'s>,
    stream_name: &str,
) -> JsResult<Local<'s, JsObject>> {
    let msg = cx.new_string(&concat_strs(&[stream_name, " maxBuffer length exceeded"]))?;
    errors::new_error(cx, Code::ChildProcessStdioMaxbuffer, msg)
}

/// Defines a non-writable, non-enumerable, non-configurable property.
#[cold]
#[inline(never)]
pub(super) fn def_fixed<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    key: Local<'s, JsKey>,
    val: Local<'s>,
) -> JsResult<()> {
    let desc = PropertyDescriptor::data(val, false, false, false);
    cx.define_property_or_throw(o, key, desc)
}

/// Copies own enumerable data properties of `src` into a new null-prototype object.
#[inline(never)]
pub(super) fn shallow_copy_null_proto<'s>(
    cx: &mut Cx<'s>,
    src: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    let dst = cx.new_object_with_proto(Local::null());
    inspect::copy_data_properties(cx, dst, src)?;
    Ok(dst)
}

/// Builds `arr.slice(1)` as a new JS Array (for `err.spawnargs`).
#[cold]
#[inline(never)]
pub(super) fn slice_from_1<'s>(cx: &mut Cx<'s>, arr_val: Local<'s>) -> JsResult<Local<'s>> {
    let out = cx.new_array();
    let Some(arr) = arr_val.as_object() else {
        return Ok(out.into());
    };
    let n = obj_len(cx, arr)?.min(1 << 24);
    for i in 1..n {
        if (i & 255) == 255 {
            cx.poll_interrupt()?;
        }
        let v = get_idx(cx, arr, i)?;
        set_idx(cx, out.into(), i - 1, v)?;
    }
    Ok(out.into())
}

/// Joins an array of JS chunks into a JS string preserving all UTF-16 code units (including lone
/// surrogates), matching `chunks.join('')`.
#[inline(never)]
pub(super) fn join_js_strings<'s>(cx: &mut Cx<'s>, arr_val: Local<'s>) -> JsResult<Local<'s>> {
    let Some(arr) = arr_val.as_object() else {
        return js_str(cx, "");
    };
    let n = obj_len(cx, arr)?;
    if n == 0 {
        return js_str(cx, "");
    }
    let mut acc = cx.new_string("")?;
    for i in 0..n {
        if (i & 255) == 255 {
            cx.poll_interrupt()?;
        }
        let item = get_idx(cx, arr, i)?;
        if !item.is_undefined_or_null() {
            let s = cx.to_string(item)?;
            acc = cx.string_concat(acc, s)?;
        }
    }
    Ok(acc.into())
}

/// Joins an array of JS items with `sep` (matching `Array.prototype.join`: null/undefined -> `""`).
#[inline(never)]
pub(super) fn join_array<'s>(cx: &mut Cx<'s>, arr_val: Local<'s>, sep: &str) -> JsResult<String> {
    let Some(arr) = arr_val.as_object() else {
        return Ok(String::new());
    };
    let n = obj_len(cx, arr)?;
    let mut out = String::new();
    for i in 0..n {
        if (i & 255) == 255 {
            cx.poll_interrupt()?;
        }
        if i > 0 {
            out.push_str(sep);
        }
        let item = get_idx(cx, arr, i)?;
        if !item.is_undefined_or_null() {
            out.push_str(&to_str(cx, item)?);
        }
    }
    Ok(out)
}

/// Returns `true` for JS int32 (`value === (value | 0)`), throwing `TypeError` for Symbol /
/// BigInt via `ToInt32` (matching Node's `isInt32`).
#[inline(never)]
pub(super) fn is_int32<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
    let i = cx.to_int32(v)?;
    Ok(v.as_number() == Some(f64::from(i)))
}

/// Creates a JS Array from a slice of Rust strings.
#[inline(never)]
pub(super) fn strings_to_js_array<'s>(cx: &mut Cx<'s>, items: &[String]) -> JsResult<Local<'s>> {
    let arr = cx.new_array();
    for (i, s) in items.iter().enumerate() {
        let js = js_str(cx, s)?;
        set_idx(cx, arr.into(), i as u64, js)?;
    }
    Ok(arr.into())
}
