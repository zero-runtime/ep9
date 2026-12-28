//! The 5 remaining JS object modules of `node:fs` and `node:fs/promises` (`FileHandle`, `Dir`, `cp`,
//! `streams`, `watchFile`): host functions that load and forward to each file on first use.
//!
//! ```text
//!  fs.opendir(..) ─► [`forward`], row i ─► the record: is the function of row i there?
//!                                            no ─► run its file ([`file_of`]), keep its functions
//!                                       ─► the JS function
//!  fs.constants ─► an accessor that makes the value at the first read
//!  fs.ReadStream, fs.Dir, .. ─► a function that stands for the class until its first use (lib/fs_light.js)
//! ```
//!
//! Each JS file gets `n` and `checks` (`parts.rs`), `m` (`ops::host_object`), and `more`
//! (`parts::make_more`, built in Rust).
use ep9_vm::{Args, Cx, HostFn, JsArray, JsObject, JsResult, Local, PropertyDescriptor};

use super::super::run_lib;
use super::ops::functions;
use super::{constants, front, ops, parts};
use crate::web::slots;

// ---- the record ----------------------------------------------------------------------------------

/// The record of `front.rs`.
const FRONT: u64 = 0;
/// `m`, the host functions of the JS files (undefined: not made).
const M: u64 = 1;
/// `more`, the Rust-built compatibility object `{ fs, promises, inner }` (undefined: not made).
const MORE_COMPAT: u64 = 2;
/// `fs.constants` (undefined: not made).
const CONSTANTS: u64 = 3;
/// What each JS file gave (undefined: it did not run).
const MADE: u64 = 4;
const FILES: usize = 5;
/// The functions of [`FS`] and [`PROMISES`] (undefined: their file did not run).
const FUNCTIONS: u64 = MADE + FILES as u64;
const ROWS: usize = 11;
/// The functions that stand for the classes [`CLASSES`] (undefined: not made).
const LIGHT: u64 = FUNCTIONS + ROWS as u64;
const DISTINCT_CLASSES: usize = 3;
/// What the program wrote to the names [`CLASSES`] (undefined: nothing).
const WRITTEN: u64 = LIGHT + DISTINCT_CLASSES as u64;
const CLASS_NAMES: usize = 5;
/// The function of `lib/fs_light.js` (undefined: not made).
const MAKE: u64 = WRITTEN + CLASS_NAMES as u64;
/// Private snapshot of `FileHandle.isFileHandle` taken when `lib/fs_handle.js` loads.
const HANDLE_CHECK: u64 = MAKE + 1;
const SLOTS: usize = HANDLE_CHECK as usize + 1;

/// What a function of this file knows: the record, and a number (its row, or its class).
fn known<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<(Local<'s>, usize)> {
    let data = cx.closure_data(args.callee());
    let [record, i] = slots(cx, data, 0)?;
    Ok((record, i.as_number().unwrap_or(0.0) as usize))
}

/// A function that knows `record` and `i`.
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

// ---- the tables ----------------------------------------------------------------------------------

const HANDLE: usize = 0;
const DIR: usize = 1;
const CP: usize = 2;
const STREAMS: usize = 3;
#[cfg(test)]
const WATCH: usize = 4;

/// The JS file: the name in a stack, the text.
fn file_of(file: usize) -> (&'static str, &'static str) {
    match file {
        HANDLE => (
            "node:internal/fs/handle",
            include_str!("../lib/fs_handle.js"),
        ),
        DIR => ("node:internal/fs/dir", include_str!("../lib/fs_dir.js")),
        CP => ("node:internal/fs/cp/cp", include_str!("../lib/fs_cp.js")),
        STREAMS => (
            "node:internal/fs/streams",
            include_str!("../lib/fs_streams.js"),
        ),
        _ => (
            "node:internal/fs/watchers",
            include_str!("../lib/fs_watch.js"),
        ),
    }
}

/// The remaining JS functions of `node:fs`, `name:length`; `[i]`: file index ([`file_of`]).
const FS: &str = "\
    [1] opendir:3 opendirSync:2 [2] cp:4 cpSync:3 [3] createReadStream:2 createWriteStream:2 \
    [4] unwatchFile:2 watchFile:3";
const FS_ROWS: usize = 8;

/// The remaining JS functions of `node:fs/promises`.
const PROMISES: &str = "[0] open:3 [1] opendir:3 [2] cp:3";

struct Row {
    name: &'static str,
    length: u32,
    file: usize,
}

fn rows(table: &'static str) -> impl Iterator<Item = Row> {
    let mut file = HANDLE;
    table.split(' ').filter_map(move |word| {
        if let Some((name, length)) = word.split_once(':') {
            let length = length.parse().unwrap_or(0);
            return Some(Row { name, length, file });
        }
        file = word.trim_matches(['[', ']']).parse().unwrap_or(HANDLE);
        None
    })
}

/// The classes backed by remaining JS files.
const CLASSES: &str = "Dir ReadStream WriteStream FileReadStream FileWriteStream";

/// The class at the place `i` of [`CLASSES`]: its distinct index, its name, `length`, and its file.
fn class_of(i: usize) -> (usize, &'static str, i32, usize) {
    match i {
        0 => (0, "Dir", 3, DIR),
        1 | 3 => (1, "ReadStream", 2, STREAMS),
        _ => (2, "WriteStream", 2, STREAMS),
    }
}

// ---- the exports ---------------------------------------------------------------------------------

/// Adds the remaining JS-backed exports and lazy accessors to `node:fs`; returns this file's record.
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
    for (i, row) in rows(FS).enumerate() {
        let f = if row.file == STREAMS {
            // (programs write `new fs.createReadStream(path)`: a function of node is a constructor too)
            let data = cx.new_record(&[record, Local::int32(i as i32)]);
            let proto = cx.new_object();
            cx.new_builtin_constructor(forward, row.name, row.length, data, proto)
                .into()
        } else {
            knowing(cx, forward, row.name, row.length, record, i)
        };
        cx.create_data_property_or_throw(exports, row.name, f)?;
    }
    for (i, name) in CLASSES.split(' ').enumerate() {
        let get = knowing(cx, get_class, name, 0, record, i);
        let set = knowing(cx, set_class, name, 1, record, i);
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

/// Adds the 3 remaining JS-backed exports (`open`, `opendir`, `cp`) and `constants` to `node:fs/promises`.
pub(super) fn add_promises<'s>(
    cx: &mut Cx<'s>,
    promises: Local<'s, JsObject>,
    record: Local<'s>,
) -> JsResult<()> {
    for (j, row) in rows(PROMISES).enumerate() {
        let f = knowing(cx, forward, row.name, row.length, record, FS_ROWS + j);
        cx.create_data_property_or_throw(promises, row.name, f)?;
    }
    let get = knowing(cx, get_constants, "constants", 0, record, 0);
    accessor(cx, promises, "constants", get, None, true)
}

/// `open`: enumerable and configurable.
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

// ---- the JS files --------------------------------------------------------------------------------

/// What the file `file` gave; it runs at the first use.
fn made<'s>(cx: &mut Cx<'s>, record: Local<'s>, file: usize) -> JsResult<Local<'s>> {
    let at = MADE + file as u64;
    let [there] = slots(cx, record, at)?;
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
    let (name, text) = file_of(file);
    let f = run_lib(cx, name, text)?;
    let out = cx.call(f, Local::undefined(), &[n, checks, m, more_compat])?;
    front::put_slot(cx, record, at, out);
    if file == HANDLE {
        let cls = cx.get_v(out, "FileHandle")?;
        let check = cx.get_v(cls, "isFileHandle")?;
        front::put_slot(cx, record, HANDLE_CHECK, check);
    }
    let mut i = FUNCTIONS;
    for (table, key) in [(FS, "fs"), (PROMISES, "promises")] {
        let from = cx.get_v(out, key)?;
        for row in rows(table) {
            if row.file == file {
                let f = cx.get_v(from, row.name)?;
                front::put_slot(cx, record, i, f);
            }
            i += 1;
        }
    }
    for i in 0..DISTINCT_CLASSES as u64 {
        let [light] = slots(cx, record, LIGHT + i)?;
        if class_of(i as usize).3 == file && !light.is_undefined() {
            link(cx, light)?;
        }
    }
    Ok(out)
}

/// `m`: the bodies of `ops.rs` and the ways to the other files.
fn host_object<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    front: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let k = front::keep_table(cx, front)?;
    let m = ops::host_object(cx, k)?;
    functions! { cx, m, record,
        "handles" 0 host_handles;
        "streams" 0 host_streams;
    }
    Ok(m)
}

/// What `lib/fs_handle.js` gave, or `None` if it did not run: then there is no FileHandle.
pub(super) fn handles<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Option<Local<'s>>> {
    let [made] = slots(cx, record, MADE + HANDLE as u64)?;
    Ok((!made.is_undefined()).then_some(made))
}

/// True if `v` is an instance of `FileHandle` (fast O(1) false when `v` is not an object or
/// `lib/fs_handle.js` never loaded). Uses the private snapshot captured at load time so mutating
/// or deleting `FileHandle.isFileHandle` cannot break or spoof the brand check.
pub(super) fn is_file_handle<'s>(
    cx: &mut Cx<'s>,
    front_record: Local<'s>,
    v: Local<'s>,
) -> JsResult<bool> {
    if !v.is_object() {
        return Ok(false);
    }
    let [more_rec] = slots(cx, front_record, front::MORE)?;
    let [check] = slots(cx, more_rec, HANDLE_CHECK)?;
    if !check.is_callable() {
        return Ok(false);
    }
    Ok(cx.call(check, Local::undefined(), &[v])?.as_bool() == Some(true))
}

/// `m.handles()`: [`handles`].
fn host_handles<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    Ok(handles(cx, record)?.unwrap_or(Local::undefined()))
}

/// `m.streams()`: what `lib/fs_streams.js` gives.
fn host_streams<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    made(cx, record, STREAMS)
}

/// The function of a row with the arguments of the call.
fn forward<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (record, i) = known(cx, &args)?;
    let at = FUNCTIONS + i as u64;
    let [mut f] = slots(cx, record, at)?;
    if f.is_undefined() {
        let row = rows(FS).chain(rows(PROMISES)).nth(i);
        made(cx, record, row.map_or(HANDLE, |row| row.file))?;
        [f] = slots(cx, record, at)?;
    }
    front::call_with(cx, f, &args)
}

// ---- accessors -----------------------------------------------------------------------------------

/// Reads a name of [`CLASSES`]: what the program wrote there, or the class.
fn get_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (record, i) = known(cx, &args)?;
    let [written] = slots(cx, record, WRITTEN + i as u64)?;
    if !written.is_undefined() {
        return Ok(written);
    }
    let (class, name, length, file) = class_of(i);
    let at = LIGHT + class as u64;
    let [there] = slots(cx, record, at)?;
    if !there.is_undefined() {
        return Ok(there);
    }
    // `import 'node:fs'` reads every export: the class stays out until its first use.
    let load = knowing(cx, load_class, "", 0, record, class);
    let made = light(cx, record, name, length, load)?;
    front::put_slot(cx, record, at, made);
    let [ran] = slots(cx, record, MADE + file as u64)?;
    if !ran.is_undefined() {
        link(cx, made)?;
    }
    Ok(made)
}

/// The function of `lib/fs_light.js` that stands for the class `name`; `load()` gives the class at its
/// first use.
pub(super) fn light<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    name: &str,
    length: i32,
    load: Local<'s>,
) -> JsResult<Local<'s>> {
    let [mut make] = slots(cx, record, MAKE)?;
    if make.is_undefined() {
        let text = include_str!("../lib/fs_light.js");
        let f = run_lib(cx, "node:internal/fs/light", text)?;
        make = cx.call(f, Local::undefined(), &[])?;
        front::put_slot(cx, record, MAKE, make);
    }
    let name = cx.new_string(name)?;
    let args = [name.into(), Local::int32(length), load];
    cx.call(make, Local::undefined(), &args)
}

/// The first use of a class that `lib/fs_light.js` made.
pub(super) fn link<'s>(cx: &mut Cx<'s>, light: Local<'s>) -> JsResult<()> {
    cx.get_v(light, "prototype").map(|_| ())
}

/// The class of its file.
fn load_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (record, i) = known(cx, &args)?;
    let (_, name, _, file) = class_of(i);
    let from = made(cx, record, file)?;
    // (not what the program wrote to `fs.ReadStream`: that is a property of `from`)
    let classes = cx.get_v(from, "classes")?;
    cx.get_v(classes, name)
}

/// Writes it: `fs.createReadStream` makes the class that a program puts at `fs.ReadStream`.
fn set_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (record, i) = known(cx, &args)?;
    let value = args.get(0);
    front::put_slot(cx, record, WRITTEN + i as u64, value);
    if matches!(i, 1 | 2)
        && let Some(to) = made(cx, record, STREAMS)?.as_object()
    {
        cx.set(to, class_of(i).1, value, true)?;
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
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn the_tables_have_the_rows_that_the_record_has_room_for() {
        let all = || rows(FS).chain(rows(PROMISES));
        assert_eq!(rows(FS).count(), FS_ROWS);
        assert_eq!(all().count(), ROWS);
        assert!(all().all(|row| row.file < FILES && !row.name.is_empty() && row.length < 7));
        assert_eq!(rows(FS).last().unwrap().name, "watchFile");
        assert_eq!(rows(FS).last().unwrap().file, WATCH);
        for (i, name) in CLASSES.split(' ').enumerate() {
            assert_eq!(class_of(i).1, name.trim_start_matches("File"));
        }
    }
}
