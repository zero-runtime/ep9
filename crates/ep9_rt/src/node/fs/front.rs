//! The exports of `node:fs` and `node:fs/promises`: host functions, made with no JS file.
//!
//! ```text
//!  require("node:fs") ─► make: the record (an Array: the slots below), the exports
//!  the usual call of a sync function: a path that is a string, no option but the usual ones ─► here
//!  any other call ─► the function of lib/fs.js, with node's checks, steps and errors
//!  a callback form, a promise ─► lib/fs_async.js     fs.Stats, fs.Dirent, a stat ─► lib/fs_stats.js
//!  each other function ─► more.rs
//! ```
//!
//! Each JS file runs at its first use: a program that reads and writes files with the usual calls runs
//! none of them (before, `lib/fs.js` was 28% of the instructions of such a program).
//!
//! | A call is a usual one if | why that is safe |
//! |---|---|
//! | the path is a string with no NUL | node checks nothing else, and no step runs code of the script |
//! | the options are undefined, or a plain object whose own properties are data and that inherits none of the names that node reads ([`plain`]) | so no read of an option runs code or is seen |
//! | each value is one of the usual ones | the others need node's checks, or a step that is not here |
use ep9_vm::{Args, Cx, HostFn, JsArray, JsObject, JsResult, Local, PropertyDescriptor};

use super::super::buffer::{self, Enc};
use super::super::{process, run_lib};
use super::ops::functions;
use super::{FsPath, NameForm, files, more};
use crate::web::slots;

/// The slots of the record, the data of each function here.
const K: u64 = 0;
/// The parts of `lib/fs_stats.js`: `statsOf`, `direntsOf`, `Stats`, `Dirent` (undefined: not made). A class
/// that the program read before its file ran is the function of `lib/fs_light.js` that stands for it.
const STATS: u64 = 1;
/// The functions of [`JS`], in its order (undefined: their file did not run yet).
const FUNCTIONS: u64 = STATS + STATS_KEYS.len() as u64;
/// `n` and the checks of `lib/fs.js`, for `lib/fs_async.js`.
const SHARED: u64 = FUNCTIONS + (SYNC + CALLBACKS + PROMISES) as u64;
/// The record of `more.rs`.
const MORE: u64 = SHARED + 2;
/// What `lib/fs_stats.js` gave (undefined: it did not run).
const STATS_MADE: u64 = MORE + 1;
const SLOTS: usize = STATS_MADE as usize + 1;

const STATS_KEYS: [&str; 4] = ["statsOf", "direntsOf", "Stats", "Dirent"];

/// The functions of the JS files: the sync ones of `lib/fs.js` first, then the callback forms and the
/// promises of `lib/fs_async.js`.
const JS: &str = "\
appendFileSync existsSync fstatSync lstatSync mkdirSync openSync readdirSync readFileSync \
readSync realpathNative realpathSync rmSync statSync unlinkSync writeFileSync writeSync \
lstat readdir readFile stat \
lstat mkdir readdir readFile stat writeFile";
const SYNC: usize = 16;
const CALLBACKS: usize = 4;
const PROMISES: usize = 6;

/// The place in [`JS`] of the function `name`, from `from` on.
const fn place(from: usize, name: &str) -> usize {
    let name = name.as_bytes();
    let mut rest = JS.as_bytes();
    let mut i = 0;
    loop {
        // (the first word of `rest`: is it `name`?)
        let mut len = 0;
        let mut same = true;
        while let Some((_, tail)) = rest.split_at_checked(len) {
            let [byte, ..] = tail else { break };
            if *byte == b' ' {
                break;
            }
            if len >= name.len() || *byte != byte_at(name, len) {
                same = false;
            }
            len += 1;
        }
        if same && len == name.len() && i >= from {
            return i;
        }
        // (a name that is not there ends the build here)
        rest = rest.split_at(len + 1).1;
        i += 1;
    }
}
const fn byte_at(bytes: &[u8], at: usize) -> u8 {
    match bytes.split_at(at).1 {
        [byte, ..] => *byte,
        [] => 0,
    }
}
const fn sync(name: &str) -> usize {
    place(0, name)
}
const fn callback(name: &str) -> usize {
    place(SYNC, name)
}
const fn promise(name: &str) -> usize {
    place(SYNC + CALLBACKS, name)
}

/// Makes the exports of `node:fs` and of `node:fs/promises`.
pub(super) fn make<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<(Local<'s, JsObject>, Local<'s, JsObject>)> {
    let mut items = [Local::undefined(); SLOTS];
    if let Some(slot) = items.first_mut() {
        *slot = k.into();
    }
    let record = cx.new_record(&items);
    let exports = cx.new_object();
    functions! { cx, exports, record,
        "appendFileSync" 3 write_file_sync::<true>;
        "closeSync" 1 super::host_close;
        "existsSync" 1 exists_sync;
        "fstatSync" 1 forward::<{ sync("fstatSync") }>;
        "lstat" 1 forward::<{ callback("lstat") }>;
        "lstatSync" 1 stat_sync::<true>;
        "mkdirSync" 2 mkdir_sync;
        "openSync" 3 forward::<{ sync("openSync") }>;
        "readdir" 3 forward::<{ callback("readdir") }>;
        "readdirSync" 2 readdir_sync;
        "readFile" 3 forward::<{ callback("readFile") }>;
        "readFileSync" 2 read_file_sync;
        "readSync" 5 forward::<{ sync("readSync") }>;
        "realpathSync" 2 realpath_sync;
        "rmSync" 2 forward::<{ sync("rmSync") }>;
        "stat" 1 forward::<{ callback("stat") }>;
        "statSync" 1 stat_sync::<false>;
        "unlinkSync" 1 unlink_sync;
        "writeFileSync" 3 write_file_sync::<false>;
        "writeSync" 5 write_sync;
    }
    let native = cx.new_builtin_closure(forward::<{ sync("realpathNative") }>, "", 2, record);
    if let Some(realpath) = cx.get(exports, "realpathSync")?.as_object() {
        cx.create_data_property_or_throw(realpath, "native", native)?;
    }
    class(
        cx,
        exports,
        record,
        "Dirent",
        get_class::<3>,
        set_class::<3>,
    )?;
    class(cx, exports, record, "Stats", get_class::<2>, set_class::<2>)?;
    let promises = cx.new_object();
    functions! { cx, promises, record,
        "lstat" 1 forward::<{ promise("lstat") }>;
        "mkdir" 2 forward::<{ promise("mkdir") }>;
        "readdir" 2 forward::<{ promise("readdir") }>;
        "readFile" 2 promise_read_file;
        "stat" 1 forward::<{ promise("stat") }>;
        "writeFile" 3 promise_write_file;
    }
    cx.create_data_property_or_throw(exports, "promises", promises)?;
    let more = more::add(cx, exports, promises, record)?;
    cx.set_dense_item(record, MORE, more);
    Ok((exports, promises))
}

/// Defines the class `name` of `lib/fs_stats.js` on the exports: an accessor (node: a data property),
/// so that a program that asks for no `Stats` does not run that file.
fn class<'s>(
    cx: &mut Cx<'s>,
    exports: Local<'s, JsObject>,
    record: Local<'s, JsArray>,
    name: &str,
    get: HostFn,
    set: HostFn,
) -> JsResult<()> {
    let get = cx.new_builtin_closure(get, name, 0, record);
    let set = cx.new_builtin_closure(set, name, 1, record);
    cx.define_property_or_throw(
        exports,
        name,
        PropertyDescriptor {
            value: None,
            get: Some(get.into()),
            set: Some(set.into()),
            writable: None,
            enumerable: Some(true),
            configurable: Some(true),
        },
    )
}

fn get_class<'s, const I: usize>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let at = STATS + I as u64;
    let [class] = slots(cx, record, at)?;
    if !class.is_undefined() {
        return Ok(class);
    }
    // `import 'node:fs'` reads every export: the class stays out until its first use.
    let [more] = slots(cx, record, MORE)?;
    let load = cx.new_builtin_closure(load_class::<I>, "", 0, record);
    let (name, length) = if I == 2 { ("Stats", 14) } else { ("Dirent", 3) };
    let light = more::light(cx, more, name, length, load.into())?;
    cx.set_dense_item(record, at, light);
    Ok(light)
}

/// The class of the file.
fn load_class<'s, const I: usize>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let made = run_stats(cx, record)?;
    cx.get_v(made, STATS_KEYS.get(I).copied().unwrap_or_default())
}

/// A write to `fs.Stats` or `fs.Dirent`: a data property of the receiver from now on.
fn set_class<'s, const I: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let (Some(o), Some(name)) = (this.as_object(), STATS_KEYS.get(I)) {
        let data = PropertyDescriptor::data(args.get(0), true, true, true);
        cx.define_property_or_throw(o, *name, data)?;
    }
    Ok(Local::undefined())
}

// ---- the JS files --------------------------------------------------------------------------------

/// The part `i` of [`STATS_KEYS`] that is no class; runs `lib/fs_stats.js` at the first use.
fn stats_part<'s>(cx: &mut Cx<'s>, record: Local<'s>, i: usize) -> JsResult<Local<'s>> {
    let at = STATS + i as u64;
    let [part] = slots(cx, record, at)?;
    if !part.is_undefined() {
        return Ok(part);
    }
    run_stats(cx, record)?;
    let [part] = slots(cx, record, at)?;
    Ok(part)
}

/// What `lib/fs_stats.js` gave; it runs at the first use.
fn run_stats<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s>> {
    let [made] = slots(cx, record, STATS_MADE)?;
    if !made.is_undefined() {
        return Ok(made);
    }
    let text = include_str!("../lib/fs_stats.js");
    let f = run_lib(cx, "node:internal/fs/utils", text)?;
    let made = cx.call(f, Local::undefined(), &[Local::boolean(cfg!(windows))])?;
    cx.set_dense_item(record, STATS_MADE, made);
    for (i, key) in (STATS..).zip(STATS_KEYS) {
        let [light] = slots(cx, record, i)?;
        if light.is_undefined() {
            let v = cx.get_v(made, key)?;
            cx.set_dense_item(record, i, v);
        } else {
            more::link(cx, light)?;
        }
    }
    Ok(made)
}

/// `n.statsOf(numbers)` and `n.direntsOf(list, path)`: a call of the part `I` of [`STATS_KEYS`].
fn host_stats<'s, const I: usize>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let f = stats_part(cx, record, I)?;
    cx.call(f, Local::undefined(), &[args.get(0), args.get(1)])
}

/// The function `i` of [`JS`]; runs its file at the first use.
fn js_function<'s>(cx: &mut Cx<'s>, record: Local<'s>, i: usize) -> JsResult<Local<'s>> {
    let at = FUNCTIONS + i as u64;
    let [f] = slots(cx, record, at)?;
    if !f.is_undefined() {
        return Ok(f);
    }
    if i < SYNC {
        run_sync(cx, record)?;
    } else {
        run_async(cx, record)?;
    }
    let [f] = slots(cx, record, at)?;
    Ok(f)
}

/// Runs `lib/fs.js`.
fn run_sync<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<()> {
    let [k] = slots(cx, record, K)?;
    let n = super::host_object(cx, k)?;
    functions! { cx, n, record,
        "statsOf" 1 host_stats::<0>;
        "direntsOf" 2 host_stats::<1>;
    }
    let f = run_lib(cx, "node:fs", include_str!("../lib/fs.js"))?;
    let made = cx.call(f, Local::undefined(), &[n.into()])?;
    for (i, name) in (FUNCTIONS..).zip(JS.split(' ').take(SYNC)) {
        let v = cx.get_v(made, name)?;
        cx.set_dense_item(record, i, v);
    }
    let checks = cx.get_v(made, "checks")?;
    cx.set_dense_item(record, SHARED, n);
    cx.set_dense_item(record, SHARED + 1, checks);
    Ok(())
}

/// Runs `lib/fs_async.js`, after `lib/fs.js`.
fn run_async<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<()> {
    js_function(cx, record, 0)?;
    let [n, checks] = slots(cx, record, SHARED)?;
    let f = run_lib(
        cx,
        "node:internal/fs/promises",
        include_str!("../lib/fs_async.js"),
    )?;
    let made = cx.call(f, Local::undefined(), &[n, checks])?;
    let promises = cx.get_v(made, "promises")?;
    let first = FUNCTIONS + SYNC as u64;
    for (i, name) in (0..).zip(JS.split(' ').skip(SYNC)) {
        let from = if i < CALLBACKS { made } else { promises };
        let v = cx.get_v(from, name)?;
        cx.set_dense_item(record, first + i as u64, v);
    }
    Ok(())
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

/// `n` and the checks of `lib/fs.js`, after `lib/fs_async.js` too with `promises`.
pub(super) fn shared_parts<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    promises: bool,
) -> JsResult<[Local<'s>; 2]> {
    js_function(cx, record, if promises { SYNC } else { 0 })?;
    slots(cx, record, SHARED)
}

/// `promises.readFile`: a FileHandle can be there only if `lib/fs_handle.js` ran, and then its function
/// looks for one.
fn promise_read_file<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    with_handles(cx, &args, "readFile", promise("readFile"))
}

/// `promises.writeFile` (see [`promise_read_file`]).
pub(super) fn promise_write_file<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    with_handles(cx, &args, "writeFile", promise("writeFile"))
}

fn with_handles<'s>(cx: &mut Cx<'s>, args: &Args<'s>, name: &str, i: usize) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let [more] = slots(cx, record, MORE)?;
    match more::handles(cx, more)? {
        Some(handles) => {
            let f = cx.get_v(handles, name)?;
            call_with(cx, f, args)
        }
        None => call_js(cx, args, i),
    }
}

// ---- the usual arguments -------------------------------------------------------------------------

/// The path argument, if it is a string that node takes as it is.
fn usual_path<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<FsPath>> {
    if !v.is_string() {
        return Ok(None);
    }
    let given = cx.to_rust_string(v)?;
    if given.contains('\0') {
        return Ok(None);
    }
    FsPath::of(cx, given.into()).map(Some)
}

/// The values of the options `keys` of a plain object, or `None` if a read of one can run code of the
/// script: the object is no plain one, has an accessor, or inherits one of the keys.
fn plain<'s, const N: usize>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    keys: [&str; N],
) -> Option<[Local<'s>; N]> {
    let o = v.as_object()?;
    let keys = keys.map(|key| cx.key(key));
    let mut fields = [(*keys.first()?, Local::undefined()); 8];
    let n = cx.own_data_fields(o, &mut fields)?;
    let mut out = [Local::undefined(); N];
    for (slot, key) in out.iter_mut().zip(keys) {
        match fields.iter().take(n).find(|(k, _)| k.is_same_bits(&key)) {
            Some((_, v)) => *slot = *v,
            None if cx.reads_undefined(o, key) => {}
            None => return None,
        }
    }
    Some(out)
}

/// True for the text `text`.
fn is_text<'s>(cx: &mut Cx<'s>, v: Local<'s>, text: &str) -> JsResult<bool> {
    match v.as_string() {
        Some(s) if cx.string_len(s) == text.len() => Ok(cx.to_rust_string(s)? == text),
        _ => Ok(false),
    }
}

/// True for the two names that node looks for before it asks `Buffer`.
fn is_utf8<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<bool> {
    Ok(is_text(cx, v, "utf8")? || is_text(cx, v, "utf-8")?)
}

/// An option that is not set, or is false.
fn off(v: Local<'_>) -> bool {
    v.is_undefined_or_null() || v.as_bool() == Some(false)
}

/// The encoding in the options of `readFileSync`: `Some(None)` for none, `None` for options that are
/// not the usual ones.
fn read_options<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Option<Enc>>> {
    let encoding = if v.is_undefined_or_null() || v.is_string() {
        v
    } else if let Some([encoding, signal, buffer, flag]) =
        plain(cx, v, ["encoding", "signal", "buffer", "flag"])
        && signal.is_undefined()
        && buffer.is_undefined()
        && (flag.is_undefined_or_null() || is_text(cx, flag, "r")?)
    {
        encoding
    } else {
        return Ok(None);
    };
    if encoding.is_undefined_or_null() {
        return Ok(Some(None));
    }
    Ok(buffer::name_enc(cx, encoding)?.map(Some))
}

// ---- the functions -------------------------------------------------------------------------------

/// `fs.readFileSync(path, options)`.
fn read_file_sync<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(enc) = read_options(cx, args.get(1))?
        && let Some(path) = usual_path(cx, args.get(0))?
    {
        let record = cx.closure_data(args.callee());
        let [k] = slots(cx, record, K)?;
        match (enc, k.as_object()) {
            (Some(enc), _) => {
                let file = super::open_whole(cx, &path, 0)?;
                return super::whole_text(cx, &file, enc);
            }
            (None, Some(k)) => {
                let file = super::open_whole(cx, &path, 0)?;
                return super::whole_buffer(cx, k, &file);
            }
            (None, None) => {}
        }
    }
    forward::<{ sync("readFileSync") }>(cx, this, args, nt)
}

/// `fs.existsSync(path)`.
fn exists_sync<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    match usual_path(cx, args.get(0))? {
        Some(path) => Ok(Local::boolean(std::fs::metadata(path.at).is_ok())),
        None => forward::<{ sync("existsSync") }>(cx, this, args, nt),
    }
}

/// `fs.statSync(path, options)`, and `fs.lstatSync` with `LINK`.
fn stat_sync<'s, const LINK: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let options = args.get(1);
    let no_throw = if options.is_undefined() {
        Some(false)
    } else {
        plain(cx, options, ["bigint", "throwIfNoEntry"])
            .filter(|[bigint, _]| off(*bigint))
            .map(|[_, throws]| throws.as_bool() == Some(false))
    };
    if let Some(no_throw) = no_throw
        && let Some(path) = usual_path(cx, args.get(0))?
    {
        let Some(numbers) = super::stat_numbers(cx, &path, LINK, no_throw, false)? else {
            return Ok(Local::undefined());
        };
        let record = cx.closure_data(args.callee());
        let stats_of = stats_part(cx, record, 0)?;
        return cx.call(stats_of, Local::undefined(), &[numbers]);
    }
    if LINK {
        forward::<{ sync("lstatSync") }>(cx, this, args, nt)
    } else {
        forward::<{ sync("statSync") }>(cx, this, args, nt)
    }
}

/// `fs.readdirSync(path, options)`: the names, or the Dirents.
fn readdir_sync<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let options = args.get(1);
    let kinds = if options.is_undefined_or_null() || is_utf8(cx, options)? {
        Some(false)
    } else if let Some([encoding, signal, recursive, kinds]) = plain(
        cx,
        options,
        ["encoding", "signal", "recursive", "withFileTypes"],
    ) && (encoding.is_undefined_or_null() || is_utf8(cx, encoding)?)
        && signal.is_undefined()
        && off(recursive)
    {
        Some(cx.to_boolean(kinds))
    } else {
        None
    };
    if let Some(kinds) = kinds
        && let Some(path) = usual_path(cx, args.get(0))?
    {
        let list = super::readdir_list(cx, Local::undefined(), &path, kinds, NameForm::Text)?;
        if !kinds {
            return Ok(list);
        }
        let record = cx.closure_data(args.callee());
        let dirents_of = stats_part(cx, record, 1)?;
        return cx.call(dirents_of, Local::undefined(), &[list, args.get(0)]);
    }
    forward::<{ sync("readdirSync") }>(cx, this, args, nt)
}

/// `fs.mkdirSync(path, options)` with the mode 0o777.
fn mkdir_sync<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let options = args.get(1);
    let recursive = if options.is_undefined_or_null() {
        Some(false)
    } else {
        plain(cx, options, ["recursive", "mode"])
            .filter(|[recursive, mode]| {
                mode.is_undefined() && (recursive.is_undefined() || recursive.is_bool())
            })
            .map(|[recursive, _]| recursive.as_bool() == Some(true))
    };
    if let Some(recursive) = recursive
        && let Some(path) = usual_path(cx, args.get(0))?
    {
        return super::mkdir_at(cx, &path, 0o777, recursive);
    }
    forward::<{ sync("mkdirSync") }>(cx, this, args, nt)
}

/// `fs.unlinkSync(path)`.
fn unlink_sync<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    match usual_path(cx, args.get(0))? {
        Some(path) => super::unlink_at(cx, &path),
        None => forward::<{ sync("unlinkSync") }>(cx, this, args, nt),
    }
}

/// `fs.realpathSync(path)`. The system gives the path in one step; if it cannot ([`FsPath::real`]),
/// node's walk in `lib/fs.js` finds it, or the part that is not there.
fn realpath_sync<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if args.get(1).is_undefined_or_null()
        && let Some(path) = usual_path(cx, args.get(0))?
        && let Ok(Some(real)) = path.real()
    {
        return Ok(cx.new_string(&real.to_string_lossy())?.into());
    }
    forward::<{ sync("realpathSync") }>(cx, this, args, nt)
}

/// The mode of a new file if the options of a write are the usual ones, and if node's binding writes a
/// text (an encoding is there; it is the default).
fn write_options<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    flag: &str,
    text: bool,
) -> JsResult<Option<(u32, bool)>> {
    if v.is_undefined_or_null() || is_utf8(cx, v)? {
        return Ok(Some((0o666, true)));
    }
    if let Some([encoding, signal, flush, flags, mode]) =
        plain(cx, v, ["encoding", "signal", "flush", "flag", "mode"])
        && signal.is_undefined()
        && off(flush)
        && (flags.is_undefined_or_null() || is_text(cx, flags, flag)?)
    {
        let named = is_utf8(cx, encoding)?;
        if named || encoding.is_undefined_or_null() {
            let mode = match mode.as_int32() {
                Some(n) => u32::try_from(n).ok(),
                None => mode.is_undefined_or_null().then_some(0o666),
            };
            return Ok(mode.map(|mode| (mode, named && text)));
        }
    }
    Ok(None)
}

/// `fs.writeFileSync(path, data, options)`, and `fs.appendFileSync` with `APPEND`.
fn write_file_sync<'s, const APPEND: bool>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = args.get(1);
    let f = &files::FLAGS;
    let (flag, flags) = if APPEND {
        ("a", f.append | f.creat | f.wronly)
    } else {
        ("w", f.trunc | f.creat | f.wronly)
    };
    if (data.is_string() || process::is_view(cx, data))
        && let Some((mode, by_binding)) = write_options(cx, args.get(2), flag, data.is_string())?
        && let Some(path) = usual_path(cx, args.get(0))?
    {
        let bytes = match data.as_string() {
            Some(s) => buffer::utf8_bytes(cx, s)?,
            None => process::chunk_bytes(cx, data)?,
        };
        let binding = data.is_string() && by_binding;
        super::write_path(cx, &path, &bytes, flags, mode, binding)?;
        return Ok(Local::undefined());
    }
    if APPEND {
        forward::<{ sync("appendFileSync") }>(cx, this, args, nt)
    } else {
        forward::<{ sync("writeFileSync") }>(cx, this, args, nt)
    }
}

/// `fs.writeSync(fd, text)` and `fs.writeSync(fd, view)`: all of it, at the place of the file.
fn write_sync<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = args.get(1);
    let bytes = match data.as_string() {
        _ if args.len() != 2 => None,
        Some(s) => Some(buffer::utf8_bytes(cx, s)?),
        None if process::is_view(cx, data) => Some(process::chunk_bytes(cx, data)?),
        None => None,
    };
    match bytes {
        Some(bytes) => super::write_bytes(cx, args.get(0), &bytes, None),
        None => forward::<{ sync("writeSync") }>(cx, this, args, nt),
    }
}
