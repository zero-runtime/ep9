//! The exports of `node:fs` and `node:fs/promises`: the sync functions, in Rust; the callback forms and the promises
//! of `lib/fs_async.js`.
//!
//! ```text
//!  require("node:fs") ─► make: the record (an Array: the slots below), the classes (stats.rs), the exports
//!  a sync function    ─► node's steps (checks.rs), then one call of the system
//!      readFileSync, writeFileSync: the steps `fs.openSync`, `fs.readSync`, `fs.writeSync`, `fs.closeSync` in one go
//!      if the exports still have these functions, and one by one if a program put its own there ([`Steps`])
//!  a callback form, a promise ─► lib/fs_async.js, at its first use ([`shared_parts`]: what it gets from Rust)
//!  each other function        ─► more.rs
//! ```
//!
//! The functions take the steps of node's `lib/fs.js` (v24.22.1). Each option is read as often as node reads it, and
//! in its order: a Proxy or a getter of the program sees no difference.
//!
//! Copyright Joyent, Inc. and other Node contributors (the header of node's `lib/fs.js`; MIT:
//! `THIRD-PARTY-LICENSE`).
use std::ffi::OsString;

use ep9_builtins::typed_array;
use ep9_vm::{Args, BuiltinId, Cx, HostTable, IntrinsicId, JsKey, JsObject, JsResult, Local};

use super::super::buffer::{self, Enc, UINT8};
use super::super::{get, process, run_lib, shared};
use super::checks::{self, Name, Names, Options};
use super::error::{throw_uv, throw_uv_of_js, uv_of};
use super::{FsPath, Numbers, files, more, parts, realpath, stats, system_error};
use crate::web::slots;

// ---- the record ----------------------------------------------------------------------------------

// The slots of the record, the data of each function here.
/// The keep table.
pub(super) const K: u64 = 0;
/// The exports of `node:fs`.
pub(super) const EXPORTS: u64 = 1;
/// The functions of the exports that [`Steps`] looks for: the keys, then the functions.
const OWN: u64 = 2;
const OWN_NAMES: [&str; 5] = [
    "openSync",
    "readSync",
    "closeSync",
    "writeSync",
    "writeFileSync",
];
const OPEN_SYNC: u64 = 0;
/// The first one of the 2 that a read calls after the open, and that a write calls.
const AFTER_READ: u64 = 1;
const AFTER_WRITE: u64 = 2;
const WRITE_FILE_SYNC: u64 = 4;
/// The records of `stats.rs`.
const STATS: u64 = OWN + 2 * OWN_NAMES.len() as u64;
const DIRENT: u64 = STATS + 1;
/// The class of `system_error.rs` (undefined: not made).
const SYSTEM_ERROR: u64 = DIRENT + 1;
/// True: `fs.existsSync` warned.
const WARNED: u64 = SYSTEM_ERROR + 1;
/// `kEmptyObject` of the JS files (undefined: `parts.rs` made nothing).
pub(super) const EMPTY: u64 = WARNED + 1;
/// The keys of [`checks::NAMES`] (undefined: not made).
pub(super) const KEYS: u64 = EMPTY + 1;
/// `n` and `checks` of `parts.rs`.
const SHARED: u64 = KEYS + checks::NAMES.len() as u64;
/// The functions of [`JS`], in its order (undefined: their file did not run yet).
const FUNCTIONS: u64 = SHARED + 2;
/// The record of `more.rs`.
const MORE: u64 = FUNCTIONS + (CALLBACKS + PROMISES) as u64;
/// What [`is_usual`] knows: `Cx::prototype_changes`, then a prototype, then `Uint8Array.prototype`.
const VIEWS: u64 = MORE + 1;
/// What `checks::is_free` knows of `Object.prototype`.
pub(super) const FREE: u64 = VIEWS + 3;
/// What `checks::given_path` knows of the prototypes of a text.
pub(super) const TEXTS: u64 = FREE + 1;
const SLOTS: usize = TEXTS as usize + 1;

/// The functions of `lib/fs_async.js`: the callback forms, then the promises.
const JS: [&str; CALLBACKS + PROMISES] = [
    "lstat",
    "readdir",
    "readFile",
    "stat",
    "lstat",
    "mkdir",
    "readdir",
    "readFile",
    "stat",
    "writeFile",
];
const CALLBACKS: usize = 4;
const PROMISES: usize = 6;
/// The places of 2 promises in [`JS`].
const READ_FILE: usize = 7;
const WRITE_FILE: usize = 9;

fn exports(t: &mut HostTable) {
    t.file("node:fs");
    let mut f = |name, length, f| {
        t.method(name, length, f).enumerable();
    };
    f("appendFileSync", 3, append_file_sync);
    f("closeSync", 1, super::host_close);
    f("existsSync", 1, exists_sync);
    f("fstatSync", 1, fstat_sync);
    f("lstat", 1, forward::<0>);
    f("lstatSync", 1, stat_sync::<true>);
    f("mkdirSync", 2, mkdir_sync);
    f("openSync", 3, open_sync);
    f("readdir", 3, forward::<1>);
    f("readdirSync", 2, readdir_sync);
    f("readFile", 3, forward::<2>);
    f("readFileSync", 2, read_file_sync);
    f("readSync", 5, read_sync);
    f("realpathSync", 2, realpath_sync);
    f("rmSync", 2, rm_sync);
    f("stat", 1, forward::<3>);
    f("statSync", 1, stat_sync::<false>);
    f("unlinkSync", 1, unlink_sync);
    f("writeFileSync", 3, write_file_sync);
    f("writeSync", 5, write_sync);
}

/// `fs.realpathSync.native`.
fn native(t: &mut HostTable) {
    t.file("node:fs");
    // (node: `realpathSync.native = (path, options) => ..`, a function with no name)
    let native = t.method("native", 2, realpath_native);
    native.enumerable().named("");
}

fn promises(t: &mut HostTable) {
    t.file("node:internal/fs/promises");
    let mut f = |name, length, f| {
        t.method(name, length, f).enumerable();
    };
    f("lstat", 1, forward::<4>);
    f("mkdir", 2, forward::<5>);
    f("readdir", 2, forward::<6>);
    f("readFile", 2, promise_read_file);
    f("stat", 1, forward::<8>);
    f("writeFile", 3, promise_write_file);
}

/// Makes the exports of `node:fs` and of `node:fs/promises`.
pub(super) fn make<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<(Local<'s, JsObject>, Local<'s, JsObject>)> {
    let record = cx.new_record(&[Local::undefined(); SLOTS]);
    let out = cx.new_object();
    cx.set_dense_item(record, K, k);
    cx.set_dense_item(record, EXPORTS, out);
    cx.define_host_members(out, exports, record)?;
    for (at, name) in (OWN..).zip(OWN_NAMES) {
        let key = cx.key(name);
        let f = cx.get(out, key)?;
        cx.set_dense_item(record, at, key.value());
        cx.set_dense_item(record, at + OWN_NAMES.len() as u64, f);
    }
    if let Some(realpath) = cx.get(out, "realpathSync")?.as_object() {
        cx.define_host_members(realpath, native, record)?;
    }
    let dirent = stats::make_dirent(cx)?;
    let [class] = slots(cx, dirent, stats::DIRENT)?;
    cx.create_data_property_or_throw(out, "Dirent", class)?;
    let stat = stats::make(cx)?;
    let [class] = slots(cx, stat, stats::STATS)?;
    cx.create_data_property_or_throw(out, "Stats", class)?;
    cx.set_dense_item(record, STATS, stat);
    cx.set_dense_item(record, DIRENT, dirent);
    let later = cx.new_object();
    cx.define_host_members(later, promises, record)?;
    cx.create_data_property_or_throw(out, "promises", later)?;
    let more = more::add(cx, out, later, record)?;
    cx.set_dense_item(record, MORE, more);
    Ok((out, later))
}

/// The record of the stats in the record of this file.
pub(super) fn stats_record<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s>> {
    let [stats] = slots(cx, record, STATS)?;
    Ok(stats)
}

/// The record of the folder entries.
pub(super) fn dirent_record<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s>> {
    let [dirent] = slots(cx, record, DIRENT)?;
    Ok(dirent)
}

/// The class `SystemError`, made at its first use.
pub(super) fn system_error_class<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s>> {
    let [mut class] = slots(cx, record, SYSTEM_ERROR)?;
    if class.is_undefined() {
        class = system_error::class(cx)?.into();
        put_item(cx, record, SYSTEM_ERROR, class);
    }
    Ok(class)
}

fn put_item<'s>(cx: &mut Cx<'s>, record: Local<'s>, at: u64, v: Local<'s>) {
    if let Some(record) = record.as_array() {
        cx.set_dense_item(record, at, v);
    }
}

// ---- the JS files --------------------------------------------------------------------------------

/// `n` and `checks` of `parts.rs`, for the JS files; after `lib/fs_async.js` too with `promises`.
pub(super) fn shared_parts<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    promises: bool,
) -> JsResult<[Local<'s>; 2]> {
    if promises {
        js_function(cx, record, 0)?;
    }
    let there: [Local<'s>; 2] = slots(cx, record, SHARED)?;
    if !there[0].is_undefined() {
        return Ok(there);
    }
    let Some(list) = record.as_array() else {
        return Err(cx.throw_type_error("ep9_rt: node:fs lost its record"));
    };
    let [n, checks] = parts::make(cx, list)?;
    cx.set_dense_item(list, SHARED, n);
    cx.set_dense_item(list, SHARED + 1, checks);
    Ok([n.into(), checks.into()])
}

/// The function `i` of [`JS`]; runs `lib/fs_async.js` at the first use.
fn js_function<'s>(cx: &mut Cx<'s>, record: Local<'s>, i: usize) -> JsResult<Local<'s>> {
    let at = FUNCTIONS + i as u64;
    let [f] = slots(cx, record, at)?;
    if !f.is_undefined() {
        return Ok(f);
    }
    let [n, checks] = shared_parts(cx, record, false)?;
    let f = run_lib(
        cx,
        "node:internal/fs/promises",
        include_str!("../lib/fs_async.js"),
    )?;
    let made = cx.call(f, Local::undefined(), &[n, checks])?;
    let promises = cx.get_v(made, "promises")?;
    for (i, name) in JS.into_iter().enumerate() {
        let from = if i < CALLBACKS { made } else { promises };
        let v = cx.get_v(from, name)?;
        put_item(cx, record, FUNCTIONS + i as u64, v);
    }
    let [f] = slots(cx, record, at)?;
    Ok(f)
}

/// The function `I` of [`JS`] with the arguments of the call.
fn forward<'s, const I: usize>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    call_js(cx, &args, I)
}

fn call_js<'s>(cx: &mut Cx<'s>, args: &Args<'s>, i: usize) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let f = js_function(cx, record, i)?;
    call_with(cx, f, args)
}

/// Calls `f` with the arguments `args`.
pub(super) fn call_with<'s>(cx: &mut Cx<'s>, f: Local<'s>, args: &Args<'s>) -> JsResult<Local<'s>> {
    let mut list = cx.args_builder();
    for v in args.iter() {
        list.push(cx, v)?;
    }
    cx.call_built(f, Local::undefined(), list)
}

/// The keep table of the record.
pub(super) fn keep_table<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s>> {
    let [k] = slots(cx, record, K)?;
    Ok(k)
}

/// `promises.readFile`: a FileHandle can be there only if `lib/fs_handle.js` ran, and then its function
/// looks for one.
fn promise_read_file<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    with_handles(cx, &args, READ_FILE)
}

/// `promises.writeFile` (see [`promise_read_file`]).
pub(super) fn promise_write_file<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    with_handles(cx, &args, WRITE_FILE)
}

fn with_handles<'s>(cx: &mut Cx<'s>, args: &Args<'s>, i: usize) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let [more] = slots(cx, record, MORE)?;
    match (more::handles(cx, more)?, JS.get(i)) {
        (Some(handles), Some(name)) => {
            let f = cx.get_v(handles, *name)?;
            call_with(cx, f, args)
        }
        _ => call_js(cx, args, i),
    }
}

// ---- the functions of the exports, one by one -----------------------------------------------------

/// The exports, for the steps that node makes with the functions there: a program can put its own function in the
/// place of `fs.openSync`, and `fs.readFileSync` calls it.
#[derive(Clone, Copy)]
struct Steps<'s> {
    record: Local<'s>,
    fs: Local<'s, JsObject>,
}

impl<'s> Steps<'s> {
    fn of(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Steps<'s>> {
        let [fs] = slots(cx, record, EXPORTS)?;
        match fs.as_object() {
            Some(fs) => Ok(Steps { record, fs }),
            None => Err(cx.throw_type_error("ep9_rt: node:fs lost its exports")),
        }
    }

    /// True if the exports still have the `N` functions of this file from the place `first` of [`OWN_NAMES`] on, each as
    /// a value: a read of a getter would run it.
    fn are_own<const N: usize>(&self, cx: &mut Cx<'s>, first: u64) -> bool {
        let (mut keys, mut own) = ([Local::undefined(); N], [Local::undefined(); N]);
        cx.dense_items(self.record, OWN + first, &mut keys);
        let at = OWN + OWN_NAMES.len() as u64;
        cx.dense_items(self.record, at + first, &mut own);
        keys.into_iter().zip(own).all(|(key, f)| {
            let key = cx.as_key(key);
            key.is_some_and(|key| cx.own_is_as(self.fs, key, f, false))
        })
    }

    /// `fs.openSync`, and then the option `name`, an argument of its call: a getter of the option can put another
    /// function there. `None` for the function: nobody read it yet, and the option runs no code.
    fn open_with(
        &self,
        cx: &mut Cx<'s>,
        options: &Options<'s>,
        name: Name,
    ) -> JsResult<(Option<Local<'s>>, Option<Local<'s>>)> {
        let open = match options {
            Options::Given(_) => Some(cx.get(self.fs, "openSync")?),
            _ => None,
        };
        Ok((open, options.read(cx, self.record, name)?))
    }

    /// True if `open` of [`Steps::open_with`] is the function of this file.
    fn is_own_open(&self, cx: &mut Cx<'s>, open: Option<Local<'s>>) -> bool {
        let Some(open) = open else {
            return self.are_own::<1>(cx, OPEN_SYNC);
        };
        let mut own = [Local::undefined()];
        let at = OWN + OWN_NAMES.len() as u64 + OPEN_SYNC;
        cx.dense_items(self.record, at, &mut own);
        open.is_same_bits(&own[0])
    }

    /// `fs.openSync(path, flag, mode)`, with the function of [`Steps::open_with`].
    fn open(
        &self,
        cx: &mut Cx<'s>,
        open: Option<Local<'s>>,
        args: &[Local<'s>],
    ) -> JsResult<Local<'s>> {
        match open {
            Some(open) => self.call_it(cx, open, "openSync", args),
            None => self.call(cx, "openSync", args),
        }
    }

    /// `fs[name](...args)`
    fn call(&self, cx: &mut Cx<'s>, name: &str, args: &[Local<'s>]) -> JsResult<Local<'s>> {
        let f = cx.get(self.fs, name)?;
        self.call_it(cx, f, name, args)
    }

    /// (see [`Steps::call`]) `f`: what `fs[name]` was.
    fn call_it(
        &self,
        cx: &mut Cx<'s>,
        f: Local<'s>,
        name: &str,
        args: &[Local<'s>],
    ) -> JsResult<Local<'s>> {
        if !f.is_callable() {
            // (node's text: the check of the options of `rmSync` is in another file)
            let of = if name == "lstatSync" {
                "lazyLoadFs(...)"
            } else {
                "fs"
            };
            return Err(cx.throw_type_error(&format!("{of}.{name} is not a function")));
        }
        cx.call(f, self.fs, args)
    }

    /// `work` on the open file `fd`, then `fs.closeSync(fd)`: there is no way out of `work` that leaves the file open
    /// (node has some). `given`: the caller gave the number of its own file, and keeps it.
    fn closing<T>(
        &self,
        cx: &mut Cx<'s>,
        fd: Local<'s>,
        given: bool,
        work: impl FnOnce(&mut Cx<'s>) -> JsResult<T>,
    ) -> JsResult<T> {
        let r = work(cx);
        if given {
            return r;
        }
        let error = match r {
            Ok(v) => {
                self.call(cx, "closeSync", &[fd])?;
                return Ok(v);
            }
            Err(t) => cx.catch_exception(t)?,
        };
        self.call(cx, "closeSync", &[fd])?;
        Err(cx.throw(error))
    }
}

/// A number of a program's own `fs.readSync` or `fs.writeSync`.
fn count<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<f64> {
    cx.to_number(v)
}

/// The path argument `v` as a program sees it in a Dirent: a string or a Uint8Array as it is, a URL as its text.
fn shown<'s>(cx: &mut Cx<'s>, v: Local<'s>, path: &FsPath) -> JsResult<Local<'s>> {
    if v.is_string() || cx.typed_array_element(v) == Some(UINT8) {
        return Ok(v);
    }
    Ok(cx.new_string(&path.given().to_string_lossy())?.into())
}

// ---- open files ----------------------------------------------------------------------------------

/// `fs.openSync(path, flags, mode)`.
fn open_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let path = checks::path(cx, record, args.get(0))?;
    let flags = checks::flags(cx, record, args.get(1))?;
    let mode = checks::mode(cx, record, args.get(2), "mode", Some(0o666))?;
    super::open_at(cx, &path, flags, mode)
}

/// `view.byteLength`, as a number.
fn byte_length<'s>(cx: &mut Cx<'s>, record: Local<'s>, view: Local<'s>) -> JsResult<f64> {
    let v = read_length(cx, record, view)?;
    cx.to_number(v)
}

/// `view.byteLength`.
fn read_length<'s>(cx: &mut Cx<'s>, record: Local<'s>, view: Local<'s>) -> JsResult<Local<'s>> {
    match usual_length(cx, record, view)? {
        Some(n) => Ok(Local::number(n as f64)),
        None => checks::get_name(cx, record, view, Name::ByteLength),
    }
}

/// The getter `byteLength` of `%TypedArray%.prototype`.
const GETTER: BuiltinId = {
    let [_, _, _, _, _, getter, ..] = typed_array::DEFS else {
        panic!("the list is shorter");
    };
    assert!(matches!(getter.name.as_bytes(), b"byteLength"));
    typed_array::MODULE.id(5)
};

/// `view.byteLength` of a Buffer or another typed array, if [`is_usual`]. `None`: the caller reads it as often as node.
fn usual_length<'s>(cx: &mut Cx<'s>, record: Local<'s>, view: Local<'s>) -> JsResult<Option<u64>> {
    if !is_usual(cx, record, view)? {
        return Ok(None);
    }
    Ok(crate::web::buffer_source(cx, view)?.map(|(_, _, n)| n))
}

/// True for a typed array if a read of its `byteLength` finds the getter of the engine: it runs no code of the
/// program, and nobody can count it.
///
/// The answer for `Uint8Array.prototype` and for one more prototype (that of `Buffer`) is kept until any prototype is
/// changed. The view itself can have a `byteLength` too.
#[inline]
fn is_usual<'s>(cx: &mut Cx<'s>, record: Local<'s>, view: Local<'s>) -> JsResult<bool> {
    let o = view.as_object();
    let Some(o) = o.filter(|_| cx.typed_array_element(view).is_some()) else {
        return Ok(false);
    };
    let above = cx.get_prototype_of(o)?;
    let mut items = [Local::undefined(); 3];
    cx.dense_items(record, VIEWS, &mut items);
    let is_now = |now: u32| Local::number(now.into()).is_same_bits(&items[0]);
    let is_fresh = cx.prototype_changes().is_some_and(is_now);
    if is_fresh && is_one_of(above, items) && cx.has_no_names(o) {
        return Ok(true);
    }
    let key = checks::key(cx, record, Name::ByteLength);
    Ok(finds_getter(cx, record, above, key, (items, is_fresh))? && !cx.has_own_property(o, key)?)
}

fn is_one_of<'s>(proto: Local<'s>, [_, one, plain]: [Local<'s>; 3]) -> bool {
    proto.is_same_bits(&one) || proto.is_same_bits(&plain)
}

/// (see [`is_usual`]) True if a read of `key` from `above` on finds [`GETTER`]. `items`: those of the record, and
/// whether they are still true.
#[inline(never)]
fn finds_getter<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    above: Local<'s>,
    key: Local<'s, JsKey>,
    (items, is_fresh): ([Local<'s>; 3], bool),
) -> JsResult<bool> {
    let (mut at, mut hops) = (above, 0);
    let known = if is_fresh {
        items
    } else {
        [Local::undefined(); 3]
    };
    let [_, mut one, mut plain] = known;
    loop {
        let Some(o) = at.as_object().filter(|o| !cx.is_proxy(*o)) else {
            return Ok(false);
        };
        if cx.is_intrinsic(at, IntrinsicId::Uint8ArrayPrototype) {
            plain = at;
        }
        if is_one_of(at, known) {
            break;
        }
        // (`Cx::own_is` is no answer: it also says yes for a data property with this function as its value)
        if cx.has_own_property(o, key)? {
            let own = cx.get_own_property(o, key)?.and_then(|own| own.get);
            if own.is_some_and(|own| cx.is_builtin(own, GETTER)) {
                break;
            }
            return Ok(false);
        }
        at = cx.prototype_walk_step(o, &mut hops)?;
    }
    // (the first one stays: classes of the program that take turns do not push each other out)
    if one.is_undefined() && !above.is_same_bits(&plain) {
        one = above;
    }
    let now = cx.prototype_changes();
    let now = now.map_or(Local::undefined(), |now| Local::number(now.into()));
    for (at, (old, new)) in (VIEWS..).zip(items.into_iter().zip([now, one, plain])) {
        if !new.is_same_bits(&old) {
            put_item(cx, record, at, new);
        }
    }
    Ok(true)
}

/// `a - b`, `a` a number.
fn minus<'s>(cx: &mut Cx<'s>, a: f64, b: Local<'s>) -> JsResult<Local<'s>> {
    let b = cx.to_numeric(b)?;
    match b.as_number() {
        Some(b) => Ok(Local::number(a - b)),
        None => Err(cx.throw_type_error(stats::MIXED)),
    }
}

/// `{ offset = 0, length = view.byteLength - offset, position = null } = options ?? {}`.
fn place_options<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    view: Local<'s>,
    options: Local<'s>,
) -> JsResult<[Local<'s>; 3]> {
    let read = |cx: &mut Cx<'s>, name| match options.as_object() {
        Some(o) => cx.get(o, name),
        None => Ok(Local::undefined()),
    };
    let mut offset = read(cx, "offset")?;
    if offset.is_undefined() {
        offset = Local::int32(0);
    }
    let mut length = read(cx, "length")?;
    if length.is_undefined() {
        let all = byte_length(cx, record, view)?;
        length = minus(cx, all, offset)?;
    }
    let mut position = read(cx, "position")?;
    if position.is_undefined() {
        position = Local::null();
    }
    Ok([offset, length, position])
}

/// `typeof v === 'object'`.
fn is_object(v: Local<'_>) -> bool {
    v.is_null() || v.is_object() && !v.is_callable()
}

/// `fs.readSync(fd, buffer, offsetOrOptions, length, position)`.
fn read_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let view = args.get(1);
    if !process::is_view(cx, view) {
        let expected = ["Buffer", "TypedArray", "DataView"];
        return Err(checks::invalid_arg_type(
            cx, record, "buffer", &expected, view,
        ));
    }
    let [mut offset, mut length, mut position] = [args.get(2), args.get(3), args.get(4)];
    if args.len() <= 3 || is_object(offset) {
        let options = offset;
        if !options.is_undefined_or_null() {
            checks::object(cx, record, options, "options")?;
        }
        [offset, length, position] = place_options(cx, record, view, options)?;
    }
    let offset = if offset.is_undefined() {
        0
    } else {
        checks::integer(cx, record, offset, "offset", 0, checks::MAX_SAFE)?
    };
    // `length |= 0`
    let length = cx.to_numeric(length)?;
    if cx.is_bigint(length) {
        return Err(cx.throw_type_error(stats::MIXED));
    }
    let length = i64::from(cx.to_int32(length)?);
    let at = if position.is_undefined_or_null() {
        None
    } else {
        checks::position(cx, record, position, "position", length)?
    };
    if length == 0 {
        return Ok(Local::int32(0));
    }
    let all = byte_length(cx, record, view)?;
    if all == 0.0 {
        let reason = "is empty and cannot be written";
        return Err(checks::invalid_arg_value(
            cx, record, "buffer", view, reason,
        ));
    }
    let all = byte_length(cx, record, view)?;
    let shown = Local::number(length as f64);
    if length < 0 {
        return Err(checks::out_of_range(cx, record, "length", ">= 0", shown));
    }
    if (offset + length) as f64 > all {
        let range = format!("<= {}", all - offset as f64);
        return Err(checks::out_of_range(cx, record, "length", &range, shown));
    }
    super::read_at(
        cx,
        args.get(0),
        view,
        offset.unsigned_abs(),
        length.unsigned_abs(),
        at,
    )
}

/// `fs.writeSync(fd, buffer, offsetOrOptions, length, position)` and `fs.writeSync(fd, string, position, encoding)`.
fn write_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (fd, data) = (args.get(0), args.get(1));
    let [mut offset, mut length, mut position] = [args.get(2), args.get(3), args.get(4)];
    if !process::is_view(cx, data) {
        checks::string_or_view(cx, record, data, "buffer")?;
        let Some(text) = data.as_string() else {
            return Ok(Local::undefined());
        };
        let len = cx.string_len(text);
        let bytes = match checks::text_encoding(cx, record, length, len)? {
            Enc::Utf8 => buffer::utf8_bytes(cx, text)?,
            _ => {
                let from = from_of_buffer(cx, record)?;
                let bytes = bytes_from(cx, from, data, length)?;
                process::chunk_bytes(cx, bytes)?
            }
        };
        return super::write_bytes(cx, fd, &bytes, super::safe_position(offset));
    }
    if offset.is_undefined() && length.is_undefined() {
        // The usual call: all of it.
        let is_usual = is_usual(cx, record, data)?;
        if let Some((buffer, start, all)) = crate::web::buffer_source(cx, data)?
            && is_usual
            && all <= checks::MAX_INT32.unsigned_abs()
        {
            let rt = shared(cx)?;
            let mut bytes = rt.files.room();
            cx.read_buffer_bytes(buffer, start, all, &mut bytes)?;
            let written = super::write_bytes(cx, fd, &bytes, super::safe_position(position));
            rt.files.keep_room(bytes);
            return written;
        }
    }
    if is_object(offset) {
        [offset, length, position] = place_options(cx, record, data, offset)?;
    }
    let from = if offset.is_undefined_or_null() {
        0
    } else {
        checks::integer(cx, record, offset, "offset", 0, checks::MAX_SAFE)?
    };
    let from_shown = Local::number(from as f64);
    if !length.is_number() {
        let all = byte_length(cx, record, data)?;
        length = minus(cx, all, from_shown)?;
    }
    let all = byte_length(cx, record, data)?;
    let rest = all - from as f64;
    if from as f64 > all {
        let range = format!("<= {all}");
        return Err(checks::out_of_range(
            cx, record, "offset", &range, from_shown,
        ));
    }
    let n = length.as_number().unwrap_or(f64::NAN);
    if n > rest {
        let range = format!("<= {rest}");
        return Err(checks::out_of_range(cx, record, "length", &range, length));
    }
    if n < 0.0 {
        return Err(checks::out_of_range(cx, record, "length", ">= 0", length));
    }
    let count = checks::integer(cx, record, length, "length", 0, checks::MAX_INT32)?;
    super::write_at(
        cx,
        fd,
        data,
        from.unsigned_abs(),
        count.unsigned_abs(),
        super::safe_position(position),
    )
}

/// `Buffer`, and its `from`.
fn from_of_buffer<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<[Local<'s>; 2]> {
    let class = checks::buffer_class(cx, record)?;
    Ok([class, cx.get_v(class, "from")?])
}

/// `Buffer.from(text, encoding)`, with [`from_of_buffer`].
fn bytes_from<'s>(
    cx: &mut Cx<'s>,
    [class, from]: [Local<'s>; 2],
    text: Local<'s>,
    encoding: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.call(from, class, &[text, encoding])
}

// ---- whole files ---------------------------------------------------------------------------------

/// `fs.readFileSync(path, options)`.
fn read_file_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let what = args.get(0);
    if let Some(made) = read_usual(cx, record, what, args.get(1))? {
        return Ok(made);
    }
    let options = checks::options(cx, record, args.get(1), Options::Default)?;
    for _ in 0..2 {
        if !options.get(cx, record, Name::Buffer)?.is_undefined() {
            let msg = "ep9_rt has no option `buffer` of readFile yet";
            return Err(cx.throw_error(ep9_vm::ErrorKind::Error, msg));
        }
    }
    let mut encoding = options.get(cx, record, Name::Encoding)?;
    let mut is_utf8 = checks::is_text(cx, encoding, "utf8")?;
    if !is_utf8 {
        encoding = options.get(cx, record, Name::Encoding)?;
        is_utf8 = checks::is_text(cx, encoding, "utf-8")?;
    }
    let fd = checks::as_fd(cx, what)?;
    if is_utf8 {
        let file = match fd {
            // (a number below 0 is a file that is not there)
            Some(fd) => {
                read_flags(cx, record, &options)?;
                super::whole_of(cx, fd, "read")?
            }
            None => {
                let given = checks::given_path(cx, record, what, "path")?;
                let flags = read_flags(cx, record, &options)?;
                let path = given.at_call(cx)?;
                super::open_whole(cx, &path, flags)?
            }
        };
        return super::whole_text(cx, &file);
    }
    let steps = Steps::of(cx, record)?;
    // A text of another encoding needs no Buffer. (A getter of the program can change its mind below.)
    let wants_text = cx.to_boolean(encoding);
    let mut made = Local::undefined();
    let mut bytes = None;
    let (open, flag) = match fd {
        Some(_) => (None, None),
        None => steps.open_with(cx, &options, Name::Flag)?,
    };
    // The file as a whole if the steps after the open are ours, else its number.
    let file = match fd {
        Some(fd) if steps.are_own::<2>(cx, AFTER_READ) => {
            let fd = super::fd_of(cx, Local::int32(fd))?;
            Ok(super::whole_of(cx, fd, "fstat")?)
        }
        Some(_) => Err(what),
        None if steps.is_own_open(cx, open) => {
            // (the checks of the path run code of the program, so the other steps are looked at behind them)
            let path = checks::path(cx, record, what)?;
            let flags = flags_of(cx, record, flag, 0)?;
            if steps.are_own::<2>(cx, AFTER_READ) {
                Ok(super::open_whole(cx, &path, flags)?)
            } else {
                Err(super::open_at(cx, &path, flags, 0o666)?)
            }
        }
        None => {
            let flag = flag.unwrap_or_else(|| cx.key("r").value());
            Err(steps.open(cx, open, &[what, flag, Local::int32(0o666)])?)
        }
    };
    match file {
        Ok(file) if wants_text => bytes = Some(super::whole_bytes(cx, &file)?),
        Ok(file) => {
            let k = checks::keep(cx, record)?;
            made = super::whole_buffer(cx, k, &file)?;
        }
        Err(number) => made = steps.read(cx, number, fd.is_some())?,
    }
    let mut encoding = options.get(cx, record, Name::Encoding)?;
    if cx.to_boolean(encoding) {
        encoding = options.get(cx, record, Name::Encoding)?;
    } else {
        encoding = Local::undefined();
    }
    if let Some(bytes) = bytes {
        if let Some(enc) = buffer::name_enc(cx, encoding)? {
            return buffer::bytes_text(cx, bytes, enc);
        }
        made = checks::new_buffer(cx, record, &bytes)?;
    }
    if encoding.is_undefined() {
        return Ok(made);
    }
    let f = cx.get_v(made, "toString")?;
    cx.call(f, made, &[encoding])
}

/// [`read_file_sync`] of a path that is a string with no options or the name of an encoding; `None`: nothing
/// happened. (`signal` and `buffer` of `Object.prototype` are not looked for.)
fn read_usual<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    what: Local<'s>,
    options: Local<'s>,
) -> JsResult<Option<Local<'s>>> {
    if !what.is_string() {
        return Ok(None);
    }
    let mut enc = None;
    if !options.is_undefined_or_null() {
        enc = buffer::name_enc(cx, options)?;
        if enc.is_none() {
            return Ok(None);
        }
    } else if !checks::is_unset(cx, record, Name::Encoding) {
        return Ok(None);
    }
    let is_utf8 = enc == Some(Enc::Utf8)
        && (checks::is_text(cx, options, "utf8")? || checks::is_text(cx, options, "utf-8")?);
    if !is_utf8 && !Steps::of(cx, record)?.are_own::<3>(cx, OPEN_SYNC) {
        return Ok(None);
    }
    let path = checks::path(cx, record, what)?;
    let file = super::open_whole(cx, &path, 0)?;
    let made = match enc {
        Some(_) if is_utf8 => super::whole_text(cx, &file)?,
        Some(enc) => {
            let bytes = super::whole_bytes(cx, &file)?;
            buffer::bytes_text(cx, bytes, enc)?
        }
        None => {
            let k = checks::keep(cx, record)?;
            super::whole_buffer(cx, k, &file)?
        }
    };
    Ok(Some(made))
}

/// The number of the option `flag`; `default`: that of the default object.
fn flags_of<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    flag: Option<Local<'s>>,
    default: i32,
) -> JsResult<i32> {
    match flag {
        Some(flag) => checks::flags(cx, record, flag),
        None => Ok(default),
    }
}

/// The number of the option `flag` of a read.
fn read_flags<'s>(cx: &mut Cx<'s>, record: Local<'s>, options: &Options<'s>) -> JsResult<i32> {
    let flag = options.read(cx, record, Name::Flag)?;
    flags_of(cx, record, flag, 0)
}

impl<'s> Steps<'s> {
    /// The Buffer of the whole open file `fd`, with a call of `fs.readSync` for each step, and of `fs.closeSync`.
    /// `given`: see [`Steps::closing`].
    fn read(&self, cx: &mut Cx<'s>, fd: Local<'s>, given: bool) -> JsResult<Local<'s>> {
        /// The bytes of one read of a file that has no size.
        const PIECE: u32 = 8192;
        let k = checks::keep(cx, self.record)?;
        let step = |cx: &mut Cx<'s>, view, at: f64, room: f64| -> JsResult<(Local<'s>, f64)> {
            let list = [fd, view, Local::number(at), Local::number(room)];
            let n = self.call(cx, "readSync", &list)?;
            Ok((n, count(cx, n)?))
        };
        // (after an error here no open file has this number, so there is none to close)
        let number = super::fd_of(cx, fd)?;
        let size = super::whole_of(cx, number, "fstat")?.size();
        let mut bytes: Vec<u8> = Vec::new();
        let sized = self.closing(cx, fd, given, |cx| {
            super::check_size(cx, size, false)?;
            if size != 0 {
                let (view, size) = (super::empty_buffer(cx, k, size)?, size as f64);
                let mut pos = 0.0;
                loop {
                    let (n, read) = step(cx, view, pos, size - pos)?;
                    pos += read;
                    if n.as_number() == Some(0.0) || pos.is_nan() || pos >= size {
                        return Ok(Some((view, pos, size)));
                    }
                }
            }
            loop {
                let view = super::empty_buffer(cx, k, PIECE.into())?;
                let (_, n) = step(cx, view, 0.0, PIECE.into())?;
                if n == 0.0 || n.is_nan() {
                    return Ok(None);
                }
                let piece = process::chunk_bytes(cx, view)?;
                bytes.extend_from_slice(piece.get(..n as usize).unwrap_or(&piece));
            }
        })?;
        match sized {
            Some((view, pos, size)) if pos < size => {
                let f = cx.get_v(view, "slice")?;
                cx.call(f, view, &[Local::int32(0), Local::number(pos)])
            }
            Some((view, _, _)) => Ok(view),
            None => buffer::new_buffer(cx, k, &bytes),
        }
    }

    /// The bytes of `view` if the steps of a write after the open are ours and none of them runs code of the program or
    /// throws. `None`: the caller takes them one by one ([`Steps::write_all`]).
    ///
    /// The open cuts the file. So the caller asks behind all checks of its arguments, and opens the file next.
    fn whole(&self, cx: &mut Cx<'s>, view: Local<'s>, flush: bool) -> JsResult<Option<Vec<u8>>> {
        // (a view with a `byteLength` of the program: node asks it at each step)
        if flush || !self.are_own::<2>(cx, AFTER_WRITE) || !is_usual(cx, self.record, view)? {
            return Ok(None);
        }
        let bytes = process::chunk_bytes(cx, view)?;
        // (`fs.writeSync` refuses more, after the open)
        Ok(Some(bytes).filter(|bytes| bytes.len() as u64 <= checks::MAX_INT32.unsigned_abs()))
    }

    /// Writes `data`, a view, to the open file `fd`, with a call of `fs.writeSync` for each step, and of `fs.fsyncSync`.
    fn write_all(
        &self,
        cx: &mut Cx<'s>,
        fd: Local<'s>,
        data: Local<'s>,
        flush: bool,
    ) -> JsResult<()> {
        let mut left = read_length(cx, self.record, data)?;
        let (mut offset, mut length) = (0.0, cx.to_number(left)?);
        while length > 0.0 {
            let list = [fd, data, Local::number(offset), left];
            let n = self.call(cx, "writeSync", &list)?;
            let n = count(cx, n)?;
            offset += n;
            length -= n;
            left = Local::number(length);
        }
        if flush {
            self.call(cx, "fsyncSync", &[fd])?;
        }
        Ok(())
    }
}

/// `fs.writeFileSync(path, data, options)`.
fn write_file_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let options = checks::options(cx, record, args.get(2), Options::Default)?;
    write_file(cx, record, args.get(0), args.get(1), &options, false)
}

/// `fs.appendFileSync(path, data, options)`: `fs.writeFileSync` with a copy of the options.
fn append_file_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (what, data, given) = (args.get(0), args.get(1), args.get(2));
    let steps = Steps::of(cx, record)?;
    // (a path that is an object has a say in the flag: `isFd(path)`)
    if what.is_string()
        && let Some(o) = given.as_object()
        && steps.are_own::<1>(cx, WRITE_FILE_SYNC)
        && let Some(options) = checks::copied(cx, record, o)?
    {
        checks::verify(cx, record, &options)?;
        return write_file(cx, record, what, data, &options, true);
    }
    let options = checks::options(cx, record, given, Options::Default)?;
    let source = match options {
        Options::Given(o) => o,
        options => {
            if (what.is_string() || what.is_number())
                && checks::is_free(cx, record)?
                && steps.are_own::<1>(cx, WRITE_FILE_SYNC)
            {
                return write_file(cx, record, what, data, &options, true);
            }
            let source = cx.new_object();
            let encoding = match options {
                Options::Named(encoding) => encoding,
                _ => cx.key("utf8").value(),
            };
            let flag = cx.key("a").value();
            let mode = Local::int32(0o666);
            for (key, v) in [("encoding", encoding), ("mode", mode), ("flag", flag)] {
                cx.create_data_property_or_throw(source, key, v)?;
            }
            source
        }
    };
    let copy = checks::copy_object(cx, source.into())?;
    let flag = checks::get_name(cx, record, copy.into(), Name::Flag)?;
    if !cx.to_boolean(flag) || checks::as_fd(cx, what)?.is_some() {
        let flag = cx.key("a");
        cx.put(copy, "flag", flag.value())?;
    }
    if steps.are_own::<1>(cx, WRITE_FILE_SYNC) {
        let options = checks::options(cx, record, copy.into(), Options::Default)?;
        return write_file(cx, record, what, data, &options, false);
    }
    steps.call(cx, "writeFileSync", &[what, data, copy.into()])?;
    Ok(Local::undefined())
}

/// The bits of the flag `w`, and of `a` with `append`.
fn write_flags(append: bool) -> i32 {
    let f = &files::FLAGS;
    f.creat | f.wronly | if append { f.append } else { f.trunc }
}

/// The steps of `fs.writeFileSync`; `append`: the default options are those of `fs.appendFileSync`, and `options` is
/// not a copy yet that has its flag.
///
/// ```text
///  options, data ─► bytes (Buffer.from) ─► the number, or path, flag, mode ─► the open ─► the writes ─► the close
///  └────────── each step can run code of the program or throw ──────────┘     └── of a file that the open cut ──┘
/// ```
///
/// So nothing is known about the data and the steps behind the open before the last check of the path: a getter of a
/// file URL can write to the data, or put its own function on `fs`.
fn write_file<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    what: Local<'s>,
    data: Local<'s>,
    options: &Options<'s>,
    append: bool,
) -> JsResult<Local<'s>> {
    let flush = if append {
        Some(options.get(cx, record, Name::Flush)?)
    } else {
        options.read(cx, record, Name::Flush)?
    };
    let flush = match flush {
        Some(v) if !v.is_undefined_or_null() => checks::boolean(cx, record, v, "options.flush")?,
        _ => false,
    };
    // (`None`: the one of the default object)
    let mut flag = options.read(cx, record, Name::Flag)?;
    let default_flags = write_flags(append);
    if flag.is_some_and(|flag| !cx.to_boolean(flag)) {
        flag = None;
    }
    if let Some(text) = data.as_string() {
        let mut is_utf8 = true;
        for name in ["utf8", "utf-8"] {
            is_utf8 = match options.read(cx, record, Name::Encoding)? {
                Some(encoding) => checks::is_text(cx, encoding, name)?,
                None => true,
            };
            if is_utf8 {
                break;
            }
        }
        if is_utf8 {
            // (node writes it with one call of its binding)
            let fd = checks::as_fd(cx, what)?;
            let given = match fd {
                Some(_) => None,
                None => Some(checks::given_path(cx, record, what, "path")?),
            };
            let flags = flags_of(cx, record, flag, default_flags)?;
            let mode = options.read(cx, record, Name::Mode)?;
            let mode = write_mode(cx, record, mode)?;
            let bytes = buffer::utf8_bytes(cx, text)?;
            match given {
                Some(given) => {
                    let path = given.at_call(cx)?;
                    super::write_path(cx, &path, &bytes, flags, mode)?;
                }
                None => write_fd(cx, fd.unwrap_or(-1), &bytes, true)?,
            }
            return Ok(Local::undefined());
        }
    }
    let mut view = data;
    if !process::is_view(cx, data) {
        checks::string_or_view(cx, record, data, "data")?;
        let from = from_of_buffer(cx, record)?;
        let encoding = options.read(cx, record, Name::Encoding)?;
        let encoding = encoding.filter(|encoding| cx.to_boolean(*encoding));
        let encoding = encoding.unwrap_or_else(|| cx.key("utf8").value());
        view = bytes_from(cx, from, data, encoding)?;
    }
    let number = checks::as_fd(cx, what)?;
    let steps = Steps::of(cx, record)?;
    if let Some(number) = number {
        match steps.whole(cx, view, flush)? {
            Some(bytes) if bytes.is_empty() => {}
            Some(bytes) => {
                let number = super::fd_of(cx, Local::int32(number))?;
                write_fd(cx, number, &bytes, false)?;
            }
            None => steps.write_all(cx, what, view, flush)?,
        }
        return Ok(Local::undefined());
    }
    let (open, mode) = steps.open_with(cx, options, Name::Mode)?;
    let fd = if steps.is_own_open(cx, open) {
        let path = checks::path(cx, record, what)?;
        let flags = flags_of(cx, record, flag, default_flags)?;
        let mode = write_mode(cx, record, mode)?;
        // From here on up to the open nothing runs code of the program.
        if let Some(bytes) = steps.whole(cx, view, flush)? {
            let mut file =
                files::open(&path.at, flags, mode).map_err(|e| path.fail(cx, &e, "open"))?;
            let written = super::write_all(&mut file, &bytes);
            written.map_err(|e| throw_uv_of_js(cx, uv_of(&e), "write"))?;
            return Ok(Local::undefined());
        }
        super::open_at(cx, &path, flags, mode)?
    } else {
        let flag = flag.unwrap_or_else(|| cx.key(if append { "a" } else { "w" }).value());
        let mode = mode.unwrap_or(Local::int32(0o666));
        steps.open(cx, open, &[what, flag, mode])?
    };
    steps.closing(cx, fd, false, |cx| steps.write_all(cx, fd, view, flush))?;
    Ok(Local::undefined())
}

/// The number of the option `mode` of a write; `None`: that of the default object.
fn write_mode<'s>(cx: &mut Cx<'s>, record: Local<'s>, mode: Option<Local<'s>>) -> JsResult<u32> {
    match mode {
        Some(mode) => checks::mode(cx, record, mode, "mode", Some(0o666)),
        None => Ok(0o666),
    }
}

/// Writes all `bytes` to the open file `fd`. `binding`: node writes with one call of its binding; else its JS part
/// writes. (Only the order of the properties of an error is another one.)
fn write_fd(cx: &mut Cx<'_>, fd: i32, bytes: &[u8], binding: bool) -> JsResult<()> {
    let rt = super::shared(cx)?;
    let mut rest = bytes;
    while !rest.is_empty() {
        match rt.files.write(&rt.out, fd, rest, None) {
            Ok(n) => rest = rest.get(n..).unwrap_or_default(),
            Err(e) if binding => return Err(throw_uv(cx, uv_of(&e), "write", None)),
            Err(e) => return Err(throw_uv_of_js(cx, uv_of(&e), "write")),
        }
    }
    Ok(())
}

// ---- paths ---------------------------------------------------------------------------------------

/// `fs.existsSync(path)`.
fn exists_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    match checks::path(cx, record, args.get(0)) {
        Ok(path) => Ok(Local::boolean(std::fs::metadata(path.at).is_ok())),
        Err(t) => {
            let e = cx.catch_exception(t)?;
            warn_of_type(cx, record, e)?;
            Ok(Local::boolean(false))
        }
    }
}

/// The warning DEP0187 after the error `e` of a wrong type, once.
fn warn_of_type<'s>(cx: &mut Cx<'s>, record: Local<'s>, e: Local<'s>) -> JsResult<()> {
    let [warned] = slots(cx, record, WARNED)?;
    if !warned.is_undefined() || e.is_undefined_or_null() {
        return Ok(());
    }
    let code = cx.get_v(e, "code")?;
    if !checks::is_text(cx, code, "ERR_INVALID_ARG_TYPE")? {
        return Ok(());
    }
    let k = checks::keep(cx, record)?;
    let process = get(cx, k, "node:process")?;
    let mut list = [Local::undefined(); 3];
    let texts = [
        "Passing invalid argument types to fs.existsSync is deprecated",
        "DeprecationWarning",
        "DEP0187",
    ];
    for (to, text) in list.iter_mut().zip(texts) {
        *to = cx.new_string(text)?.into();
    }
    let f = cx.get_v(process, "emitWarning")?;
    cx.call(f, process, &list)?;
    put_item(cx, record, WARNED, Local::boolean(true));
    Ok(())
}

/// `fs.statSync(path, options)`, and `fs.lstatSync` with `LINK`.
fn stat_sync<'s, const LINK: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let given = checks::given_path(cx, record, args.get(0), "path")?;
    let options = args.get(1);
    let (mut bigint, mut no_throw) = (false, false);
    if !options.is_undefined() {
        // (node's binding asks for the values true and false)
        let v = checks::get_name(cx, record, options, Name::BigInt)?;
        bigint = v.as_bool() == Some(true);
        let v = checks::get_name(cx, record, options, Name::ThrowIfNoEntry)?;
        no_throw = v.as_bool() == Some(false);
    }
    let path = given.at_call(cx)?;
    match super::stat_numbers(cx, &path, LINK, no_throw)? {
        Some(numbers) => stats_of(cx, record, &numbers, bigint),
        None => Ok(Local::undefined()),
    }
}

fn stats_of<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    numbers: &Numbers,
    bigint: bool,
) -> JsResult<Local<'s>> {
    let stats = stats_record(cx, record)?;
    stats::of_numbers(cx, stats, numbers, bigint)
}

/// `fs.fstatSync(fd, options)`.
fn fstat_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let options = args.get(1);
    let mut bigint = false;
    if !options.is_undefined() {
        let v = checks::get_name(cx, record, options, Name::BigInt)?;
        bigint = v.as_bool() == Some(true);
    }
    let numbers = super::fstat_numbers(cx, args.get(0))?;
    stats_of(cx, record, &numbers, bigint)
}

/// `fs.mkdirSync(path, options)`.
fn mkdir_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let options = args.get(1);
    let (mut mode, mut recursive) = (0o777, false);
    if options.is_number() || options.is_string() {
        mode = checks::mode(cx, record, options, "mode", None)?;
    } else if cx.to_boolean(options) {
        let read = |cx: &mut Cx<'s>, name| checks::get_name(cx, record, options, name);
        if !read(cx, Name::Recursive)?.is_undefined() {
            let v = read(cx, Name::Recursive)?;
            recursive = checks::boolean(cx, record, v, "options.recursive")?;
        }
        if !read(cx, Name::Mode)?.is_undefined() {
            let v = read(cx, Name::Mode)?;
            mode = checks::mode(cx, record, v, "options.mode", None)?;
        }
    }
    let path = checks::path(cx, record, args.get(0))?;
    super::mkdir_at(cx, &path, mode, recursive)
}

/// `fs.unlinkSync(path)`.
fn unlink_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let path = checks::path(cx, record, args.get(0))?;
    super::unlink_at(cx, &path)
}

/// `fs.rmSync(path, options)`.
fn rm_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let (what, options) = (args.get(0), args.get(1));
    let (mut recursive, mut retry_delay, mut max_retries) = (false, 100, 0);
    let mut force = Local::boolean(false);
    if !options.is_undefined() {
        let options = checks::object(cx, record, options, "options")?;
        // `{ ...defaultRmOptions, ...options }`
        let all = cx.new_object();
        for (key, v) in [
            ("recursive", Local::boolean(false)),
            ("force", force),
            ("retryDelay", Local::int32(100)),
            ("maxRetries", Local::int32(0)),
        ] {
            cx.create_data_property_or_throw(all, key, v)?;
        }
        spread(cx, all, options)?;
        let v = cx.get(all, "recursive")?;
        recursive = checks::boolean(cx, record, v, "options.recursive")?;
        let v = cx.get(all, "retryDelay")?;
        let most = checks::MAX_INT32;
        retry_delay = checks::integer(cx, record, v, "options.retryDelay", 0, most)?;
        let v = cx.get(all, "maxRetries")?;
        let most = checks::MAX_UINT32;
        max_retries = checks::integer(cx, record, v, "options.maxRetries", 0, most)?;
        force = cx.get(all, "force")?;
    }
    let force = checks::boolean(cx, record, force, "options.force")?;
    if !force || !recursive {
        // `lstatSync(path, { throwIfNoEntry: !force })?.isDirectory()`
        let steps = Steps::of(cx, record)?;
        let how = cx.new_object();
        cx.create_data_property_or_throw(how, "throwIfNoEntry", Local::boolean(!force))?;
        let stats = steps.call(cx, "lstatSync", &[what, how.into()])?;
        let mut is = false;
        if !stats.is_undefined_or_null() {
            let f = cx.get_v(stats, "isDirectory")?;
            if !f.is_callable() {
                let msg = "lazyLoadFs(...).lstatSync(...)?.isDirectory is not a function";
                return Err(cx.throw_type_error(msg));
            }
            let v = cx.call(f, stats, &[])?;
            is = cx.to_boolean(v);
        }
        if is && !recursive {
            let class = system_error_class(cx, record)?;
            let e = system_error::is_directory(cx, class, what);
            return Err(system_error::throw(cx, e));
        }
    }
    let path = checks::path(cx, record, what)?;
    // What a program's own `fs.lstatSync` or `isDirectory` said decides only about the error above: `rm_at` looks at
    // the path itself, as node's binding does.
    let delay = retry_delay.unsigned_abs();
    super::rm_at(cx, &path, recursive, max_retries, delay)?;
    Ok(Local::undefined())
}

/// `{ ...to, ...from }`: CopyDataProperties (§7.3.26).
fn spread<'s>(cx: &mut Cx<'s>, to: Local<'s, JsObject>, from: Local<'s, JsObject>) -> JsResult<()> {
    if cx.assign_own(to, from)? {
        return Ok(());
    }
    let keys = cx.own_property_keys(from)?;
    for i in 0..cx.array_length(keys).unwrap_or(0) {
        let key = cx.get_index(keys, i)?;
        let key = cx.to_property_key(key)?;
        let own = cx.get_own_property(from, key)?;
        if own.is_some_and(|d| d.enumerable == Some(true)) {
            let v = cx.get(from, key)?;
            cx.create_data_property_or_throw(to, key, v)?;
        }
    }
    Ok(())
}

// ---- folders -------------------------------------------------------------------------------------

/// `fs.readdirSync(path, options)`.
fn readdir_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let given = args.get(0);
    let options = checks::options(cx, record, args.get(1), Options::Empty)?;
    let at = checks::given_path(cx, record, given, "path")?;
    if matches!(options, Options::Empty) {
        let path = at.at_call(cx)?;
        return entries(cx, record, &path, Names::Text, None);
    }
    if !options
        .get(cx, record, Name::Recursive)?
        .is_undefined_or_null()
    {
        let v = options.get(cx, record, Name::Recursive)?;
        checks::boolean(cx, record, v, "options.recursive")?;
    }
    let recursive = options.get(cx, record, Name::Recursive)?;
    if cx.to_boolean(recursive) {
        let types = options.get(cx, record, Name::WithFileTypes)?;
        let types = cx.to_boolean(types);
        let encoding = options.get(cx, record, Name::Encoding)?;
        let names = Names::of(cx, encoding)?;
        let path = at.at_call(cx)?;
        return walk(cx, record, path, names, types);
    }
    let encoding = options.get(cx, record, Name::Encoding)?;
    let names = Names::of(cx, encoding)?;
    let types = options.get(cx, record, Name::WithFileTypes)?;
    let types = cx.to_boolean(types);
    let path = at.at_call(cx)?;
    let list = super::read_entries(cx, &path, types)?;
    // (node asks again after the call of the system)
    let again = options.get(cx, record, Name::WithFileTypes)?;
    let mut parent = None;
    if types && cx.to_boolean(again) {
        parent = Some(shown(cx, given, &path)?);
    }
    show_entries(cx, record, &list, names, parent)
}

/// The names in the folder `path`; the Dirents, with `parent`, the path that they show.
pub(super) fn entries<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    path: &FsPath,
    names: Names,
    parent: Option<Local<'s>>,
) -> JsResult<Local<'s>> {
    let list = super::read_entries(cx, path, parent.is_some())?;
    show_entries(cx, record, &list, names, parent)
}

/// (see [`entries`])
fn show_entries<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    list: &[super::Entry],
    names: Names,
    parent: Option<Local<'s>>,
) -> JsResult<Local<'s>> {
    let dirent = dirent_record(cx, record)?;
    let len = list.len() as u64;
    let mut out = cx.late_array(len);
    for (i, (name, kind)) in (0..).zip(list) {
        let mut v = names.value(cx, record, name)?;
        if let Some(parent) = parent {
            v = stats::entry(cx, dirent, v, Local::int32(*kind), parent)?;
        }
        cx.put_late(&mut out, i, v)?;
    }
    Ok(cx.end_late_array(out, len).into())
}

/// node's `readdirSyncRecursive`: the names in the folder `base` and in the folders below it, one folder after the
/// other; the Dirents with `types`.
pub(super) fn walk<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    base: FsPath,
    names: Names,
    types: bool,
) -> JsResult<Local<'s>> {
    /// A folder to read: its path, and its name in the result ("": it is the first one).
    type Folder = (OsString, OsString);
    let dirent = dirent_record(cx, record)?;
    let out = cx.new_array();
    let mut count = 0;
    let mut queue: std::collections::VecDeque<Folder> =
        [(base.given().to_os_string(), OsString::new())].into();
    while let Some((parent, shown)) = queue.pop_front() {
        let path = FsPath::of(cx, parent.clone())?;
        let list = super::read_entries(cx, &path, true)?;
        let parent_value = if types {
            parts::exact(cx, record, &parent)?
        } else {
            Local::undefined()
        };
        for (name, kind) in list {
            let full = super::below(&parent, &name);
            let place = if shown.is_empty() {
                name.clone()
            } else {
                super::below(&shown, &name)
            };
            let v = if types {
                let name = names.value(cx, record, &name)?;
                stats::entry(cx, dirent, name, Local::int32(kind), parent_value)?
            } else {
                names.value(cx, record, &place)?
            };
            cx.create_data_property_index_or_throw(out, count, v)?;
            count += 1;
            let is_folder = match kind {
                super::KIND_FOLDER => true,
                // (https://github.com/nodejs/node/issues/52663)
                super::KIND_LINK => FsPath::of(cx, full.clone())?.is_folder(),
                _ => false,
            };
            if is_folder {
                queue.push_back((full, place));
            }
        }
    }
    Ok(out.into())
}

// ---- realpath ------------------------------------------------------------------------------------

/// `fs.realpathSync(path, options)`.
pub(super) fn realpath_sync<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let options = checks::options(cx, record, args.get(1), Options::Empty)?;
    let given = checks::realpath_argument(cx, record, args.get(0))?;
    let path = FsPath::of(cx, if given.is_empty() { ".".into() } else { given })?;
    let real = match (path.real(), path.given().to_str()) {
        (Ok(Some(real)), _) => real.into_os_string(),
        // The system wrote a name in another way. After an error the walk finds the part that is not there, or the
        // pipe, which has no path of its own.
        (_, Some(text)) => {
            let full = realpath::resolve(cx, &[text.to_owned()])?;
            realpath::walk(cx, full)?.into()
        }
        (Err(e), None) => return Err(path.fail(cx, &e, "realpath")),
        // (macOS and Windows have no name that is no text)
        (Ok(None), None) => path.given().to_os_string(),
    };
    // node's `encodeRealpathResult`
    let encoding = options.get(cx, record, Name::Encoding)?;
    let mut names = Names::Text;
    if cx.to_boolean(encoding) {
        let encoding = options.get(cx, record, Name::Encoding)?;
        if !checks::is_text(cx, encoding, "utf8")? {
            let mut encoding = options.get(cx, record, Name::Encoding)?;
            if !checks::is_text(cx, encoding, "buffer")? {
                encoding = options.get(cx, record, Name::Encoding)?;
            }
            names = Names::of(cx, encoding)?;
        }
    }
    names.value(cx, record, &real)
}

/// `fs.realpathSync.native(path, options)`: libuv's `uv_fs_realpath`.
fn realpath_native<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let options = checks::options(cx, record, args.get(1), Options::Empty)?;
    let given = checks::given_path(cx, record, args.get(0), "path")?;
    let encoding = options.get(cx, record, Name::Encoding)?;
    let names = Names::of(cx, encoding)?;
    let path = given.at_call(cx)?;
    match std::fs::canonicalize(&path.at) {
        Ok(real) => names.value(cx, record, crate::module::plain(real).as_os_str()),
        Err(e) => Err(path.fail(cx, &e, "realpath")),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use crate::{Entry, EntryKind, RuntimeOptions, Stdio};

    /// The heap has no room for the bytes of the file, and functions of the program on `fs` make the read go step by
    /// step: it closes the file that it opened, and leaves the one of the caller open.
    #[test]
    fn a_read_with_no_room_closes_its_file() {
        const CODE: &str = "
            const [fs, os, path] = ['fs', 'os', 'path'].map((name) => process.getBuiltinModule(name));
            const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ep9-fs-room-'));
            const file = path.join(dir, 'a');
            fs.writeFileSync(file, '');
            fs.truncateSync(file, 2 ** 27);
            const { closeSync, openSync } = fs, open = new Set();
            fs.openSync = (...args) => { const fd = openSync(...args); open.add(fd); return fd; };
            fs.closeSync = (fd) => { closeSync(fd); open.delete(fd); };
            const read = (what) => {
              try { fs.readFileSync(what); } catch (e) { console.log(e.message, open.size); }
            };
            read(file);
            read(file);
            const fd = fs.openSync(file);
            read(fd);
            console.log(fs.fstatSync(fd).size === 2 ** 27);
            fs.closeSync(fd);
            fs.rmSync(dir, { recursive: true });";
        let out = Arc::<Mutex<Vec<u8>>>::default();
        let mut options = RuntimeOptions {
            entry: Entry::Eval {
                code: CODE.into(),
                kind: EntryKind::Script,
            },
            stdio: Stdio::Capture(Arc::clone(&out)),
            ..RuntimeOptions::default()
        };
        options.heap.max_heap_bytes = 1 << 26;
        let status = crate::run(options);
        let out = out
            .lock()
            .map(|out| String::from_utf8_lossy(&out).into_owned());
        let failed = "Array buffer allocation failed";
        let want = format!("{failed} 0\n{failed} 0\n{failed} 1\ntrue\n");
        assert_eq!((status, out.unwrap_or_default()), (0, want));
    }
}
