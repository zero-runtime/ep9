//! The exports of `node:fs` and `node:fs/promises` that `front.rs` does not have: host functions that
//! call the function of the same name of a JS file.
//!
//! ```text
//!  fs.rename(..) ─► [`forward`], row i ─► the record: is the function of row i there?
//!                                            no ─► run its file ([`file_of`]), keep its functions
//!                                       ─► the JS function: checks, then a body of ops.rs, dir.rs, cp.rs
//!  fs.constants ─► an accessor that makes the value at the first read
//!  fs.ReadStream, fs.Dir, .. ─► a function that stands for the class until its first use (lib/fs_light.js)
//! ```
//!
//! So a program that uses none of them pays for the function objects only. Each JS file gets
//! `n` and the checks of `lib/fs.js`, `m` ([`host_object`]) and what `lib/fs_more.js` made.
//!
//! The tables are texts, not arrays of `&str`: the loader of the system writes each pointer of a
//! table at each start of the program, also of one that does not use `node:fs`.
use ep9_vm::{Args, Cx, HostFn, JsArray, JsKey, JsObject, JsResult, Local, PropertyDescriptor};

use super::super::run_lib;
use super::ops::functions;
use super::{constants, front, ops};
use crate::web::slots;

// ---- the record ----------------------------------------------------------------------------------

/// The record of `front.rs`.
const FRONT: u64 = 0;
/// `m`, the host functions of the JS files (undefined: not made).
const M: u64 = 1;
/// `fs.constants` (undefined: not made).
const CONSTANTS: u64 = 2;
/// What each JS file gave (undefined: it did not run).
const MADE: u64 = 3;
/// The functions of [`FS`], [`PROMISES`] and [`EXTRA`] (undefined: their file did not run).
const FUNCTIONS: u64 = MADE + 6;
const ROWS: usize = 102;
/// The functions that stand for the classes [`CLASSES`] (undefined: not made).
const LIGHT: u64 = FUNCTIONS + ROWS as u64;
/// What the program wrote to the names [`CLASSES`] (undefined: nothing).
const WRITTEN: u64 = LIGHT + 6;
/// The function of `lib/fs_light.js` (undefined: not made).
const MAKE: u64 = WRITTEN + 6;
const SLOTS: usize = MAKE as usize + 1;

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

const MORE: usize = 0;
const HANDLE: usize = 1;
const DIR: usize = 2;
const CP: usize = 3;
const STREAMS: usize = 4;

/// The JS file: the name in a stack, the text.
fn file_of(file: usize) -> (&'static str, &'static str) {
    match file {
        MORE => ("node:internal/fs/more", include_str!("../lib/fs_more.js")),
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

/// The functions of `node:fs`, `name:length`; `[i]`: the file of the ones after it ([`file_of`]).
const FS: &str = "\
    [0] access:3 accessSync:2 appendFile:4 chmod:3 chmodSync:2 chown:4 chownSync:3 close:1 \
    copyFile:4 copyFileSync:3 exists:2 fchmod:3 fchmodSync:2 fchown:4 fchownSync:3 fdatasync:2 \
    fdatasyncSync:1 fstat:1 fsync:2 fsyncSync:1 ftruncate:1 ftruncateSync:1 futimes:4 \
    futimesSync:3 glob:3 globSync:2 lchmod:3 lchmodSync:2 lchown:4 lchownSync:3 link:3 linkSync:2 \
    lutimes:4 lutimesSync:3 mkdir:3 mkdtemp:3 mkdtempDisposableSync:2 mkdtempSync:2 open:4 \
    openAsBlob:1 read:6 readlink:3 readlinkSync:2 readv:4 readvSync:3 realpath:3 rename:3 \
    renameSync:2 rm:3 rmdir:3 rmdirSync:2 statfs:1 statfsSync:1 symlink:4 symlinkSync:3 truncate:3 \
    truncateSync:2 unlink:2 utimes:4 utimesSync:3 watch:3 write:6 writeFile:4 writev:4 \
    writevSync:3 _toUnixTimestamp:1 [2] opendir:3 opendirSync:2 [3] cp:4 cpSync:3 [4] \
    createReadStream:2 createWriteStream:2 [5] unwatchFile:2 watchFile:3";

/// The functions of `node:fs/promises`.
const PROMISES: &str = "\
    [0] access:1 appendFile:3 chmod:2 chown:3 copyFile:3 glob:2 lchmod:2 lchown:3 link:2 lutimes:3 \
    mkdtemp:2 mkdtempDisposable:2 readlink:2 realpath:2 rename:2 rm:2 rmdir:2 statfs:1 symlink:3 \
    truncate:1 unlink:1 utimes:3 watch:1 [1] open:3 [2] opendir:3 [3] cp:3";

/// Functions of `lib/fs_more.js` that are properties of a function: `fs.realpath.native`, and the promise
/// form of `fs.exists` for `util.promisify`.
const EXTRA: &str = "[0] realpathNative:3 existsPromise:1";

struct Row {
    name: &'static str,
    length: u32,
    file: usize,
}

fn rows(table: &'static str) -> impl Iterator<Item = Row> {
    let mut file = MORE;
    table.split(' ').filter_map(move |word| {
        if let Some((name, length)) = word.split_once(':') {
            let length = length.parse().unwrap_or(0);
            return Some(Row { name, length, file });
        }
        file = word.trim_matches(['[', ']']).parse().unwrap_or(MORE);
        None
    })
}

/// The classes: at the first two places of a stream, the class of the name `File..` too.
const CLASSES: &str = "Dir ReadStream WriteStream Utf8Stream FileReadStream FileWriteStream";

/// The class at the place `i` of [`CLASSES`]: its place there (one class can have two names), its name,
/// `length`, and its file.
fn class_of(i: usize) -> (usize, &'static str, i32, usize) {
    match i {
        0 => (0, "Dir", 3, DIR),
        1 | 4 => (1, "ReadStream", 2, STREAMS),
        2 | 5 => (2, "WriteStream", 2, STREAMS),
        _ => (3, "Utf8Stream", 0, MORE),
    }
}

/// The old names of 4 constants; `lib/fs_more.js` has them as accessors that warn.
const OLD: &str = "F_OK R_OK W_OK X_OK";

/// The callback forms with two results, with the names that `util.promisify` gives them.
const PAIRS: &str = "read:bytesRead:buffer readv:bytesRead:buffers write:bytesWritten:buffer \
    writev:bytesWritten:buffer";

// ---- the exports ---------------------------------------------------------------------------------

/// Adds the functions to the exports of `node:fs` and `node:fs/promises`; the record of this file.
/// `front`: the record of `front.rs`.
pub(super) fn add<'s>(
    cx: &mut Cx<'s>,
    exports: Local<'s, JsObject>,
    promises: Local<'s, JsObject>,
    front: Local<'s, JsArray>,
) -> JsResult<Local<'s, JsArray>> {
    let mut items = [Local::undefined(); SLOTS];
    if let Some(slot) = items.first_mut() {
        *slot = front.into();
    }
    let made = cx.new_record(&items);
    let record: Local<'s> = made.into();
    let mut i = 0;
    for row in rows(FS) {
        // (macOS only: a link has no mode elsewhere. The promise form is there and rejects.)
        let f = if cfg!(not(target_os = "macos")) && row.name.starts_with("lchmod") {
            Local::undefined()
        } else if row.file == STREAMS {
            // (programs write `new fs.createReadStream(path)`: a function of node is a constructor too)
            let data = cx.new_record(&[record, Local::int32(i as i32)]);
            let proto = cx.new_object();
            cx.new_builtin_constructor(forward, row.name, row.length, data, proto)
                .into()
        } else {
            knowing(cx, forward, row.name, row.length, record, i)
        };
        cx.create_data_property_or_throw(exports, row.name, f)?;
        i += 1;
    }
    for row in rows(PROMISES) {
        let f = knowing(cx, forward, row.name, row.length, record, i);
        cx.create_data_property_or_throw(promises, row.name, f)?;
        i += 1;
    }
    if let Some(of) = cx.get(exports, "realpath")?.as_object() {
        let f = knowing(cx, forward, "", 3, record, i);
        cx.create_data_property_or_throw(of, "native", f)?;
    }
    if let Some(of) = cx.get(exports, "exists")?.as_object() {
        let f = knowing(cx, forward, "exists", 1, record, i + 1);
        let key = registered(cx, "nodejs.util.promisify.custom")?;
        let hidden = PropertyDescriptor::data(f, false, false, false);
        cx.define_property_or_throw(of, key, hidden)?;
    }
    for (i, name) in CLASSES.split(' ').enumerate() {
        let get = knowing(cx, get_class, name, 0, record, i);
        let set = knowing(cx, set_class, name, 1, record, i);
        accessor(cx, exports, name, get, Some(set), true)?;
    }
    for (i, name) in OLD.split(' ').enumerate() {
        let get = knowing(cx, get_old, name, 0, record, i);
        accessor(cx, exports, name, get, None, false)?;
    }
    let get = knowing(cx, get_constants, "constants", 0, record, 0);
    accessor(cx, promises, "constants", get, None, true)?;
    // (node: a data property that nothing can change)
    let row = PropertyDescriptor {
        value: None,
        get: Some(get),
        set: None,
        writable: None,
        enumerable: Some(true),
        configurable: Some(false),
    };
    cx.define_property_or_throw(exports, "constants", row)?;
    promisify_names(cx, exports)?;
    Ok(made)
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

/// The key `Symbol.for(name)`.
fn registered<'s>(cx: &mut Cx<'s>, name: &str) -> JsResult<Local<'s, JsKey>> {
    let name = cx.new_string(name)?;
    Ok(cx.symbol_for(name)?.into())
}

/// What `util.promisify` looks for on a function (`lib/util.js`): the names of the results of `read`,
/// `write` and their forms for many buffers.
fn promisify_names<'s>(cx: &mut Cx<'s>, exports: Local<'s, JsObject>) -> JsResult<()> {
    let key = registered(cx, "nodejs.util.promisify.args")?;
    for pair in PAIRS.split_whitespace() {
        let mut words = pair.split(':');
        let name = words.next().unwrap_or_default();
        let names = cx.new_array();
        for (i, text) in (0..).zip(words) {
            let text = cx.new_string(text)?;
            cx.create_data_property_index_or_throw(names, i, text)?;
        }
        if let Some(f) = cx.get(exports, name)?.as_object() {
            let hidden = PropertyDescriptor::data(names.into(), false, false, false);
            cx.define_property_or_throw(f, key, hidden)?;
        }
    }
    Ok(())
}

// ---- the JS files --------------------------------------------------------------------------------

/// What the file `file` gave; it runs at the first use.
fn made<'s>(cx: &mut Cx<'s>, record: Local<'s>, file: usize) -> JsResult<Local<'s>> {
    let at = MADE + file as u64;
    let [there] = slots(cx, record, at)?;
    if !there.is_undefined() {
        return Ok(there);
    }
    let [front, mut m] = slots(cx, record, FRONT)?;
    let [n, checks] = front::shared_parts(cx, front, matches!(file, HANDLE | CP))?;
    if m.is_undefined() {
        m = host_object(cx, record, front)?.into();
        cx.set_dense_item(record, M, m);
    }
    let more = if file == MORE {
        Local::undefined()
    } else {
        made(cx, record, MORE)?
    };
    let (name, text) = file_of(file);
    let f = run_lib(cx, name, text)?;
    let out = cx.call(f, Local::undefined(), &[n, checks, m, more])?;
    cx.set_dense_item(record, at, out);
    let mut i = FUNCTIONS;
    for (table, key) in [(FS, "fs"), (PROMISES, "promises"), (EXTRA, "extra")] {
        let from = cx.get_v(out, key)?;
        for row in rows(table) {
            if row.file == file {
                let f = cx.get_v(from, row.name)?;
                cx.set_dense_item(record, i, f);
            }
            i += 1;
        }
    }
    for i in 0..4 {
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
    functions! { cx, m, front,
        "writeFile" 3 front::promise_write_file;
    }
    Ok(m)
}

/// What `lib/fs_handle.js` gave, or `None` if it did not run: then there is no FileHandle.
pub(super) fn handles<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Option<Local<'s>>> {
    let [made] = slots(cx, record, MADE + HANDLE as u64)?;
    Ok((!made.is_undefined()).then_some(made))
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
        let row = rows(FS).chain(rows(PROMISES)).chain(rows(EXTRA)).nth(i);
        made(cx, record, row.map_or(MORE, |row| row.file))?;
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
    cx.set_dense_item(record, at, made);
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
        cx.set_dense_item(record, MAKE, make);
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
    cx.set_dense_item(record, WRITTEN + i as u64, value);
    if matches!(i, 1 | 2)
        && let Some(to) = made(cx, record, STREAMS)?.as_object()
    {
        cx.set(to, class_of(i).1, value, true)?;
    }
    Ok(Local::undefined())
}

/// `fs.F_OK` and its friends.
fn get_old<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (record, i) = known(cx, &args)?;
    let from = made(cx, record, MORE)?;
    cx.get_v(from, OLD.split(' ').nth(i).unwrap_or_default())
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
        cx.set_dense_item(record, CONSTANTS, there);
    }
    Ok(there)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn the_tables_have_the_rows_that_the_record_has_room_for() {
        let all = || rows(FS).chain(rows(PROMISES)).chain(rows(EXTRA));
        assert_eq!(all().count(), ROWS);
        assert!(all().all(|row| row.file < 6 && !row.name.is_empty() && row.length < 7));
        assert_eq!(rows(FS).last().unwrap().name, "watchFile");
        assert_eq!(rows(FS).last().unwrap().file, 5);
        for (i, name) in CLASSES.split(' ').enumerate() {
            assert_eq!(class_of(i).1, name.trim_start_matches("File"));
        }
    }
}
