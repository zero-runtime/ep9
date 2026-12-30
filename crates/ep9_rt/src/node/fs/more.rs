//! Wiring of `Dir`, `FileHandle`, `cp`, `watchFile`/`unwatchFile` (all Rust) and the one remaining
//! JS file (`lib/fs_streams.js`: `ReadStream`/`WriteStream`, pending `sr-tty-files`) onto `node:fs`
//! and `node:fs/promises`.
//!
//! ```text
//!  fs.Dir, opendir, opendirSync     ─► dir.rs (HostTable)
//!  fs.cp, fs.cpSync, promises.cp    ─► cp.rs  (HostTable + crate::flow F2 for async filter)
//!  fs.watchFile, fs.unwatchFile     ─► watch.rs (HostTable + StatWatcher)
//!  fs.promises.open, FileHandle     ─► handle.rs (HostTable + lazy lib/fs_lines.ts)
//!  fs.ReadStream / WriteStream      ─► pure-Rust lazy Proxy (cx.proxy_create) ─► lib/fs_streams.js
//!  fs.constants / promises.constants ─► lazy getter ─► constants.rs
//! ```

use ep9_vm::{
    Args, Cx, HostFn, IntrinsicId, JsArray, JsObject, JsResult, Local, PropertyDescriptor,
};

use super::super::run_lib;
use super::ops::functions;
use super::{constants, cp, dir, front, handle, ops, parts, watch};
use crate::web::slots;

// ---- the record ----------------------------------------------------------------------------------

/// The record of `front.rs`.
pub(super) const FRONT: u64 = 0;
/// `m`, the host functions of `lib/fs_streams.js` (undefined: not made).
const M: u64 = 1;
/// `more`, the compat object `{ inner }` for `lib/fs_streams.js` (undefined: not made).
const MORE_COMPAT: u64 = 2;
/// `fs.constants` (undefined: not made).
const CONSTANTS: u64 = 3;
/// Result of `lib/fs_streams.js` (undefined: not loaded yet).
const STREAMS_MADE: u64 = 4;
/// Cached `createReadStream` and `createWriteStream` functions from `lib/fs_streams.js`.
const STREAMS_FNS: u64 = 5;
/// Pure-Rust lazy Proxy stand-ins for `ReadStream` (0) and `WriteStream` (1).
const STREAMS_LIGHT: u64 = 7;
/// User overrides written via `fs.ReadStream = ...` / `WriteStream` / `FileReadStream` / `FileWriteStream`.
const STREAMS_WRITTEN: u64 = 9;
/// Cached `[traps_proto, state_private_key]` for pure-Rust lazy class proxies.
const LIGHT_TRAPS: u64 = 13;
/// `dir::DirData` record.
pub(super) const DIR_DATA: u64 = 14;
/// `handle::HandleData` record (lazily initialized on first `promises.open`).
pub(super) const HANDLE_DATA: u64 = 15;
/// `watch::WatchData` record (lazily initialized on first `watchFile`).
pub(super) const WATCH_DATA: u64 = 16;
/// `cp` stats-prototype guard record.
pub(super) const CP_DATA: u64 = 17;
const SLOTS: usize = 18;

/// Stream class names still backed by `lib/fs_streams.js` until `sr-tty-files`.
const STREAM_CLASSES: [&str; 4] = [
    "ReadStream",
    "WriteStream",
    "FileReadStream",
    "FileWriteStream",
];

/// Returns `(distinct_index, real_class_name)` for `STREAM_CLASSES[i]`.
const fn stream_class_of(i: usize) -> (usize, &'static str) {
    match i {
        0 | 2 => (0, "ReadStream"),
        _ => (1, "WriteStream"),
    }
}

/// Returns the `front.rs` record stored in `more_rec`.
pub(super) fn front_of<'s>(cx: &mut Cx<'s>, more_rec: Local<'s>) -> JsResult<Local<'s>> {
    let [front] = slots(cx, more_rec, FRONT)?;
    Ok(front)
}

/// Returns `more_rec` stored in `front_record[front::MORE]`.
pub(super) fn more_of<'s>(cx: &mut Cx<'s>, front_record: Local<'s>) -> JsResult<Local<'s>> {
    let [more_rec] = slots(cx, front_record, front::MORE)?;
    Ok(more_rec)
}

fn known<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<(Local<'s>, usize)> {
    let data = cx.closure_data(args.callee());
    let [record, i] = slots(cx, data, 0)?;
    Ok((record, i.as_number().unwrap_or(0.0) as usize))
}

fn knowing<'s>(
    cx: &mut Cx<'s>,
    f: HostFn,
    name: &str,
    length: u32,
    record: Local<'s>,
    i: usize,
) -> Local<'s> {
    let data = cx.new_record(&[record, Local::int32(i as i32)]);
    cx.new_builtin_closure(f, name, length, data).into()
}

// ---- the exports ---------------------------------------------------------------------------------

/// Adds Rust `Dir`, `opendir*`, `cp*`, `watchFile`/`unwatchFile`, lazy stream accessors, and
/// `constants` to `node:fs`; returns this file's record.
#[inline(never)]
pub(super) fn add<'s>(
    cx: &mut Cx<'s>,
    exports: Local<'s, JsObject>,
    front: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsArray>> {
    let mut items = [Local::undefined(); SLOTS];
    if let Some(slot) = items.first_mut() {
        *slot = front.into();
    }
    let made = cx.new_record(&items);
    let record: Local<'s> = made.into();

    // Pure-Rust HostTable exports:
    dir::add_fs(cx, exports, record)?;
    cp::add_fs(cx, exports, record)?;
    watch::add_fs(cx, exports, record)?;

    // Remaining JS-backed `lib/fs_streams.js` functions (constructible, matching Node):
    for (i, name) in ["createReadStream", "createWriteStream"].iter().enumerate() {
        let data = cx.new_record(&[record, Local::int32(i as i32)]);
        let proto = cx.new_object();
        let f = cx.new_builtin_constructor(forward_stream, name, 2, data, proto);
        cx.create_data_property_or_throw(exports, *name, f)?;
    }
    for (i, name) in STREAM_CLASSES.iter().enumerate() {
        let get = knowing(cx, get_stream_class, name, 0, record, i);
        let set = knowing(cx, set_stream_class, name, 1, record, i);
        accessor(cx, exports, name, get, Some(set), true)?;
    }

    let get = knowing(cx, get_constants, "constants", 0, record, 0);
    let row = PropertyDescriptor {
        value: None,
        get: Some(get),
        set: None,
        writable: None,
        enumerable: Some(true),
        configurable: Some(false),
    };
    cx.define_property_or_throw(exports, "constants", row)?;
    Ok(made)
}

/// Adds Rust `open`, `opendir`, `cp` and lazy `constants` to `node:fs/promises`.
#[inline(never)]
pub(super) fn add_promises<'s>(
    cx: &mut Cx<'s>,
    promises: Local<'s, JsObject>,
    record: Local<'s>,
) -> JsResult<()> {
    handle::add_promises(cx, promises, record)?;
    dir::add_promises(cx, promises, record)?;
    cp::add_promises(cx, promises, record)?;
    let get = knowing(cx, get_constants, "constants", 0, record, 0);
    accessor(cx, promises, "constants", get, None, true)
}

fn accessor<'s>(
    cx: &mut Cx<'s>,
    to: Local<'s, JsObject>,
    name: &str,
    get: Local<'s>,
    set: Option<Local<'s>>,
    open: bool,
) -> JsResult<()> {
    let row = PropertyDescriptor {
        value: None,
        get: Some(get),
        set,
        writable: None,
        enumerable: Some(open),
        configurable: Some(open),
    };
    cx.define_property_or_throw(to, name, row)
}

/// True if `v` is an instance of `FileHandle` (fast O(1) private brand check).
pub(super) fn is_file_handle<'s>(
    cx: &mut Cx<'s>,
    front_record: Local<'s>,
    v: Local<'s>,
) -> JsResult<bool> {
    handle::is_file_handle(cx, front_record, v)
}

// ---- `lib/fs_streams.js` lazy loader & pure-Rust lazy Proxy (replaces `lib/fs_light.js`) --------

/// Loads and caches `lib/fs_streams.js` on first use.
#[inline(never)]
pub(super) fn streams<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s>> {
    let [there] = slots(cx, record, STREAMS_MADE)?;
    if !there.is_undefined() {
        return Ok(there);
    }
    let [front, mut m, mut more_compat] = slots(cx, record, FRONT)?;
    let [n, checks] = front::shared_parts(cx, front)?;
    if m.is_undefined() {
        m = host_object(cx, record, front)?.into();
        front::put_slot(cx, record, M, m);
    }
    if more_compat.is_undefined() {
        more_compat = parts::make_more(cx, front)?.into();
        front::put_slot(cx, record, MORE_COMPAT, more_compat);
    }
    let f = run_lib(
        cx,
        "node:internal/fs/streams",
        include_str!("../lib/fs_streams.js"),
    )?;
    let out = cx.call(f, Local::undefined(), &[n, checks, m, more_compat])?;
    front::put_slot(cx, record, STREAMS_MADE, out);
    let fs_obj = cx.get_v(out, "fs")?;
    for (i, name) in ["createReadStream", "createWriteStream"].iter().enumerate() {
        let fn_v = cx.get_v(fs_obj, *name)?;
        front::put_slot(cx, record, STREAMS_FNS + i as u64, fn_v);
    }
    for i in 0..2u64 {
        let [light] = slots(cx, record, STREAMS_LIGHT + i)?;
        if !light.is_undefined() {
            let _ = cx.get_v(light, "prototype")?;
        }
    }
    Ok(out)
}

fn host_object<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    front: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let k = front::keep_table(cx, front)?;
    let m = ops::host_object(cx, k)?;
    functions! { cx, m, record,
        "handles" 0 host_handles;
    }
    Ok(m)
}

fn host_handles<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    Ok(handle::compat_object(cx, record)?.unwrap_or(Local::undefined()))
}

fn forward_stream<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (record, i) = known(cx, &args)?;
    let at = STREAMS_FNS + i as u64;
    let [mut f] = slots(cx, record, at)?;
    if f.is_undefined() {
        streams(cx, record)?;
        [f] = slots(cx, record, at)?;
    }
    front::call_with(cx, f, &args)
}

// ---- pure-Rust lazy class Proxy for `ReadStream` / `WriteStream` ---------------------------------

// Lazy proxy state slots: `[record (0), class_idx (1), class_fn, handler, light_proxy, real_class]`
const LP_FN: u64 = 2;
const LP_HANDLER: u64 = 3;
const LP_PROXY: u64 = 4;
const LP_REAL: u64 = 5;

const TRAP_NAMES: [&str; 13] = [
    "apply",
    "construct",
    "defineProperty",
    "deleteProperty",
    "get",
    "getOwnPropertyDescriptor",
    "getPrototypeOf",
    "has",
    "isExtensible",
    "ownKeys",
    "preventExtensions",
    "set",
    "setPrototypeOf",
];

fn ensure_light_traps<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<[Local<'s>; 2]> {
    let [existing] = slots(cx, record, LIGHT_TRAPS)?;
    if !existing.is_undefined() {
        return slots(cx, existing, 0);
    }
    let state_key = cx.new_private_name("#lightState");
    let traps = cx.new_object_with_proto(Local::null());
    let reflect = cx.intrinsic(IntrinsicId::Reflect);
    for name in TRAP_NAMES {
        let reflect_fn = cx.get(reflect, name)?;
        let data = cx.new_record(&[state_key.value(), reflect_fn]);
        let trap_fn = cx.new_builtin_closure(light_trap, name, 0, data);
        cx.create_data_property_or_throw(traps, name, trap_fn)?;
    }
    let pair = cx.new_record(&[traps.into(), state_key.value()]);
    front::put_slot(cx, record, LIGHT_TRAPS, pair);
    Ok([traps.into(), state_key.value()])
}

#[inline(never)]
fn light_use<'s>(cx: &mut Cx<'s>, state: Local<'s>) -> JsResult<Local<'s>> {
    let [record, idx_v, class_fn, handler_v, light_proxy, real] = slots(cx, state, 0)?;
    if !real.is_undefined() {
        return Ok(real);
    }
    let (_, name) = stream_class_of(idx_v.as_int32().unwrap_or(0) as usize);
    let from = streams(cx, record)?;
    let classes = cx.get_v(from, "classes")?;
    let made = cx.get_v(classes, name)?;
    // Re-check in case loading `streams` linked this proxy recursively.
    let [already] = slots(cx, state, LP_REAL)?;
    if !already.is_undefined() {
        return Ok(already);
    }
    front::put_slot(cx, state, LP_REAL, made);
    if let Some(h_obj) = handler_v.as_object() {
        cx.set_prototype_of(h_obj, Local::null())?;
    }
    let made_proto = cx.get_v(made, "prototype")?;
    if let Some(fn_obj) = class_fn.as_object() {
        cx.set(fn_obj, "prototype", made_proto, true)?;
        if let Some(made_obj) = made.as_object() {
            let ctor_proto = cx.get_prototype_of(made_obj)?;
            cx.set_prototype_of(fn_obj, ctor_proto)?;
        }
    }
    if let Some(proto_obj) = made_proto.as_object() {
        cx.set(proto_obj, "constructor", light_proxy, true)?;
    }
    Ok(made)
}

fn light_trap<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [key_v, reflect_fn] = slots(cx, data, 0)?;
    if let Some(key) = cx.as_key(key_v)
        && let Some(state) = cx.private_get(this, key)
    {
        light_use(cx, state)?;
    }
    front::call_with(cx, reflect_fn, &args)
}

#[inline(never)]
fn light_call<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let state = cx.closure_data(args.callee());
    let made = light_use(cx, state)?;
    let mut list = cx.args_builder();
    for v in args.iter() {
        list.push(cx, v)?;
    }
    if nt.is_undefined() {
        cx.call_built(made, this, list)
    } else {
        cx.construct_built(made, list, nt).map(Into::into)
    }
}

#[inline(never)]
fn make_light_proxy<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    distinct_idx: usize,
    name: &str,
) -> JsResult<Local<'s>> {
    let [traps_v, key_v] = ensure_light_traps(cx, record)?;
    let state = cx.new_record(&[
        record,
        Local::int32(distinct_idx as i32),
        Local::undefined(),
        Local::undefined(),
        Local::undefined(),
        Local::undefined(),
    ]);
    let class_fn = cx.new_host_function(light_call, state);
    let name_s = cx.new_string(name)?;
    cx.set_function_name(class_fn, name_s, None)?;
    cx.define_property_or_throw(
        class_fn,
        "length",
        PropertyDescriptor::data(Local::int32(2), false, false, true),
    )?;
    let Some(traps_obj) = traps_v.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: light proxy missing traps"));
    };
    let Some(state_key) = cx.as_key(key_v) else {
        return Err(cx.throw_type_error("ep9_rt: light proxy missing key"));
    };
    let handler = cx.new_private_object(traps_obj, state_key, state);
    let proxy = cx.proxy_create(class_fn, handler)?;
    front::put_slot(cx, state.into(), LP_FN, class_fn);
    front::put_slot(cx, state.into(), LP_HANDLER, handler);
    front::put_slot(cx, state.into(), LP_PROXY, proxy);
    Ok(proxy.into())
}

fn get_stream_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (record, i) = known(cx, &args)?;
    let [written] = slots(cx, record, STREAMS_WRITTEN + i as u64)?;
    if !written.is_undefined() {
        return Ok(written);
    }
    let (distinct, name) = stream_class_of(i);
    let at = STREAMS_LIGHT + distinct as u64;
    let [there] = slots(cx, record, at)?;
    if !there.is_undefined() {
        return Ok(there);
    }
    let made = make_light_proxy(cx, record, distinct, name)?;
    front::put_slot(cx, record, at, made);
    let [ran] = slots(cx, record, STREAMS_MADE)?;
    if !ran.is_undefined() {
        let _ = cx.get_v(made, "prototype")?;
    }
    Ok(made)
}

fn set_stream_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (record, i) = known(cx, &args)?;
    let value = args.get(0);
    front::put_slot(cx, record, STREAMS_WRITTEN + i as u64, value);
    if matches!(i, 0 | 1)
        && let Some(to) = streams(cx, record)?.as_object()
    {
        cx.set(to, stream_class_of(i).1, value, true)?;
    }
    Ok(Local::undefined())
}

fn get_constants<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (record, _) = known(cx, &args)?;
    let [mut there] = slots(cx, record, CONSTANTS)?;
    if there.is_undefined() {
        there = constants::make(cx)?;
        front::put_slot(cx, record, CONSTANTS, there);
    }
    Ok(there)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]
    use std::sync::{Arc, Mutex, PoisonError};

    use super::*;
    use crate::options::{Entry, EntryKind, RuntimeOptions, Stdio};
    use crate::runtime::Runtime;

    #[test]
    fn stream_class_mapping_is_consistent() {
        for (i, name) in STREAM_CLASSES.iter().enumerate() {
            assert_eq!(stream_class_of(i).1, name.trim_start_matches("File"));
        }
    }

    fn host_set_fast_paths<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        args: Args<'s>,
        _nt: Local<'s>,
    ) -> JsResult<Local<'s>> {
        let on = cx.to_boolean(args.get(0));
        cx.set_human_fast_paths(on);
        Ok(Local::undefined())
    }

    fn run_fs_with_fast_paths(code: &str, fast: bool) -> (String, u8) {
        let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let opts = RuntimeOptions {
            entry: Entry::Eval {
                code: code.to_owned(),
                kind: EntryKind::Auto,
            },
            stdio: Stdio::Capture(Arc::clone(&buf)),
            ..RuntimeOptions::default()
        };
        let mut rt = Runtime::new(opts).expect("runtime");
        let defined = rt.isolate().with_cx(|cx| {
            let g = cx.global();
            let f = cx.new_builtin_closure(
                host_set_fast_paths,
                "__setFastPaths",
                1,
                Local::undefined(),
            );
            cx.put(g, "__setFastPaths", f)?;
            cx.put(g, "__fastFlag", Local::boolean(fast))?;
            Ok(())
        });
        assert!(defined.is_ok());
        let status = rt.run_main();
        let reset = rt.isolate().with_cx(|cx| {
            cx.set_human_fast_paths(true);
            Ok(())
        });
        assert!(reset.is_ok());
        let out = String::from_utf8_lossy(&buf.lock().unwrap_or_else(PoisonError::into_inner))
            .into_owned();
        (out, status)
    }

    #[test]
    fn fs_objects_match_with_human_fast_paths_off() {
        let code = r#"
'use strict';
// Pre-load sibling modules whose own init/pool paths use unchecked fast paths before toggling.
require('node:events');
require('node:buffer');
require('node:stream');
require('node:string_decoder');
const os = require('node:os');
const path = require('node:path');
globalThis.__setFastPaths(globalThis.__fastFlag);

const fs = require('node:fs');
const fsp = fs.promises;
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-hfp-'));
(async () => {
  try {
    const src = path.join(root, 'src');
    fs.mkdirSync(path.join(src, 'sub'), { recursive: true });
    fs.writeFileSync(path.join(src, 'a.txt'), 'l1\r\nl2\nl3');
    fs.writeFileSync(path.join(src, 'sub', 'b.txt'), 'B');

    // Dir sync + async iterator
    const d = fs.opendirSync(src, { recursive: true, bufferSize: 1 });
    const syncNames = [];
    for (let e; (e = d.readSync()) !== null; ) syncNames.push(e.name);
    d.closeSync();
    const ad = await fsp.opendir(src, { bufferSize: 1 });
    const asyncNames = [];
    for await (const e of ad) asyncNames.push(e.name);

    // FileHandle open + write + read + stat + readLines + close
    const f = path.join(root, 'fh.txt');
    const fh = await fsp.open(f, 'w+');
    await fh.write('alpha\r\nbeta\ngamma');
    const st = await fh.stat();
    const buf = Buffer.alloc(5);
    const rr = await fh.read(buf, 0, 5, 0);
    await fh.close();
    const fh2 = await fsp.open(f, 'r');
    const lines = [];
    for await (const line of fh2.readLines({ highWaterMark: 4 })) lines.push(line);

    // cpSync + promises.cp with async filter
    const dst1 = path.join(root, 'dst1');
    fs.cpSync(src, dst1, { recursive: true });
    const dst2 = path.join(root, 'dst2');
    await fsp.cp(src, dst2, {
      recursive: true,
      async filter(s) {
        await Promise.resolve();
        return !s.endsWith('b.txt');
      },
    });

    // watchFile + unwatchFile
    const sw = fs.watchFile(f, { interval: 25, persistent: false }, () => {});
    const swName = sw.constructor.name;
    fs.unwatchFile(f);

    console.log(JSON.stringify({
      syncNames: syncNames.sort(),
      asyncNames: asyncNames.sort(),
      size: st.size,
      read: rr.bytesRead + ':' + buf.toString('utf8'),
      lines,
      cp1: fs.existsSync(path.join(dst1, 'sub', 'b.txt')),
      cp2: fs.existsSync(path.join(dst2, 'sub', 'b.txt')),
      cp2a: fs.existsSync(path.join(dst2, 'a.txt')),
      swName,
    }));
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
})();
"#;
        let (on_out, on_status) = run_fs_with_fast_paths(code, true);
        let (off_out, off_status) = run_fs_with_fast_paths(code, false);
        assert_eq!(on_status, 0, "fast-paths on failed:\n{on_out}");
        assert_eq!(off_status, 0, "fast-paths off failed:\n{off_out}");
        assert_eq!(on_out, off_out);
        assert!(on_out.contains("\"lines\":[\"alpha\",\"beta\",\"gamma\"]"));
        assert!(on_out.contains("\"swName\":\"StatWatcher\""));
    }

    #[cfg(unix)]
    #[test]
    fn self_disabling_cp_filter_still_blocks_symlink_self_copy() {
        let code = r#"
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
(async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-cp-self-'));
  try {
    const src = path.join(root, 'src');
    fs.mkdirSync(src);
    fs.writeFileSync(path.join(src, 'x.txt'), '1');
    const link = path.join(root, 'link');
    fs.symlinkSync(src, link);
    let syncCode = 'ok';
    try {
      fs.cpSync(src, path.join(link, 'missing', 'dest'), {
        recursive: true,
        filter() { this.filter = undefined; return true; },
      });
    } catch (e) { syncCode = e.code; }
    let asyncCode = 'ok';
    try {
      await fs.promises.cp(src, path.join(link, 'missing2', 'dest'), {
        recursive: true,
        async filter() { this.filter = undefined; return true; },
      });
    } catch (e) { asyncCode = e.code; }
    console.log(syncCode, asyncCode, fs.existsSync(path.join(src, 'missing')), fs.existsSync(path.join(src, 'missing2')));
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
})();
"#;
        let (out, status) = run_fs_with_fast_paths(code, true);
        assert_eq!(status, 0, "failed:\n{out}");
        assert_eq!(out.trim(), "ERR_FS_CP_EINVAL ERR_FS_CP_EINVAL false false");
    }
}
