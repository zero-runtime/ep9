//! What the JS files of `node:fs` that stay for now (`lib/fs_async.js`, `fs_more.js`, `fs_handle.js`, `fs_dir.js`,
//! `fs_cp.js`, `fs_streams.js`, `fs_watch.js`) get from Rust: `n`, the calls of the system, and `checks`, the checks
//! of the arguments. Both are made when the first of these files runs. Each function goes away with its last user.
use ep9_vm::{Args, Cx, JsArray, JsObject, JsResult, Local};

use super::super::buffer::UINT8;
use super::super::{event_target, get, process, shared};
use super::checks::{self, Names, Options};
use super::ops::functions;
use super::{files, front, int, path_of, stats, system_error};
use crate::web::slots;

/// The form of a name in the result of `n.readdir`: a Buffer if its bytes are no UTF-8.
pub(super) const EXACT: i32 = 2;

/// Makes `n` and `checks`. A stack does not show their functions.
pub(super) fn make<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s, JsArray>,
) -> JsResult<[Local<'s, JsObject>; 2]> {
    let empty = cx.new_object_with_proto(Local::null());
    cx.prevent_extensions(empty)?;
    cx.set_dense_item(record, front::EMPTY, empty);
    let (n, checks) = (cx.new_object(), cx.new_object());
    let k = checks::keep(cx, record.into())?;
    functions! { cx, n, k,
        "process" 0 event_target::host_process;
        "later" 1 super::host_later;
        "open" 5 super::host_open;
        "close" 1 super::host_close;
        "fstat" 2 super::host_fstat;
        "fileSize" 1 super::host_file_size;
        "newBuffer" 1 super::host_new_buffer;
        "beginPieces" 1 super::host_begin_pieces;
        "nextPiece" 4 super::host_next_piece;
        "endPieces" 2 super::host_end_pieces;
        "dropPieces" 1 super::host_drop_pieces;
        "stat" 4 super::host_stat;
        "read" 7 super::host_read;
        "write" 7 super::host_write;
        "sync" 3 super::host_sync;
        "readdir" 3 super::host_readdir;
        "mkdir" 4 super::host_mkdir;
        "realpath" 3 super::host_realpath;
        "rm" 4 super::host_rm;
        "unlink" 1 super::host_unlink;
        "isWindows" 0 is_windows;
    }
    functions! { cx, n, record,
        "statsOf" 1 stats_of;
        "direntsOf" 2 dirents_of;
    }
    functions! { cx, checks, record,
        "atCall" 1 at_call;
        "below" 2 below;
        "copyObject" 1 copy_object;
        "errors" 0 errors;
        "getOptions" 2 get_options;
        "getValidatedPath" 2 get_validated_path;
        "isArrayBufferView" 1 is_view;
        "isDirectoryError" 1 is_directory_error;
        "isFd" 1 is_fd;
        "isFolder" 3 is_folder;
        "isText" 1 is_text;
        "lazyBuffer" 0 lazy_buffer;
        "lazyPath" 0 lazy_path;
        "nameIn" 2 name_in;
        "noRoom" 1 no_room;
        "parseFileMode" 3 parse_file_mode;
        "promiseOf" 1 promise_of;
        "readdirRecursive" 2 readdir_recursive;
        "readEntries" 3 read_entries;
        "realpathArgument" 1 realpath_argument;
        "realpathSync" 2 front::realpath_sync;
        "stringToFlags" 2 string_to_flags;
        "systemError" 3 new_system_error;
        "validateBoolean" 2 validate_boolean;
        "validateInt32" 4 validate_int32;
        "validatePosition" 3 validate_position;
        "validateStringAfterArrayBufferView" 2 validate_string_after_view;
        "validateUint32" 2 validate_uint32;
    }
    let [exports] = slots(cx, record, front::EXPORTS)?;
    for (to, name, v) in [
        (checks, "fs", exports),
        (n, "O_WRONLY", Local::int32(files::FLAGS.wronly)),
        (checks, "kExact", Local::int32(EXACT)),
        (checks, "kEmptyObject", empty.into()),
    ] {
        cx.create_data_property_or_throw(to, name, v)?;
    }
    Ok([n, checks])
}

/// The declaration of a host function whose data is the record of `front.rs`.
macro_rules! host {
    ($(#[$doc:meta])* $name:ident($cx:ident, $record:ident, $args:ident) $body:block) => {
        $(#[$doc])*
        fn $name<'s>(
            $cx: &mut Cx<'s>,
            _this: Local<'s>,
            $args: Args<'s>,
            _nt: Local<'s>,
        ) -> JsResult<Local<'s>> {
            let $record = $cx.closure_data($args.callee());
            $body
        }
    };
}

fn is_windows<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(cfg!(windows)))
}

// ---- the objects ---------------------------------------------------------------------------------

host! {
    /// `n.statsOf(numbers)`: the `Stats` of what `n.stat` gave.
    stats_of(cx, record, args) {
        let items: [Local<'s>; 18] = slots(cx, args.get(0), 0)?;
        let record = front::stats_record(cx, record)?;
        stats::of_items(cx, record, items)
    }
}

host! {
    /// `n.direntsOf(list, path)`: the Dirents of the names and kinds (in turn) of the folder `path`.
    dirents_of(cx, record, args) {
        let (list, path) = (args.get(0), args.get(1));
        let record = front::dirent_record(cx, record)?;
        let len = cx.array_length(list).unwrap_or(0) / 2;
        let mut out = cx.late_array(len);
        for i in 0..len {
            let [name, kind] = slots(cx, list, 2 * i)?;
            let entry = stats::entry(cx, record, name, kind, path)?;
            cx.put_late(&mut out, i, entry)?;
        }
        Ok(cx.end_late_array(out, len).into())
    }
}

// ---- other modules -------------------------------------------------------------------------------

host! {
    errors(cx, record, _args) {
        let k = checks::keep(cx, record)?;
        get(cx, k, event_target::ERRORS)
    }
}

host! {
    lazy_buffer(cx, record, _args) { checks::buffer_class(cx, record) }
}

host! {
    lazy_path(cx, record, _args) {
        let k = checks::keep(cx, record)?;
        get(cx, k, "node:path")
    }
}

// ---- the checks ----------------------------------------------------------------------------------

/// The text of the argument `i`, a name for an error; `default` if it is not there.
fn name_at<'s>(cx: &mut Cx<'s>, args: &Args<'s>, i: usize, default: &str) -> JsResult<String> {
    match args.get(i) {
        v if v.is_undefined() => Ok(default.to_owned()),
        v => cx.to_rust_string(v),
    }
}

host! {
    /// `getOptions(options, defaultOptions = kEmptyObject)`
    get_options(cx, record, args) {
        let v = args.get(0);
        let default = match args.get(1) {
            v if v.is_undefined() => slots::<1>(cx, record, front::EMPTY)?[0],
            v => v,
        };
        if v.is_undefined_or_null() || v.is_callable() {
            return Ok(default);
        }
        let o = if v.is_string() {
            // `{ ...defaultOptions, encoding: options }`
            let o = cx.new_object();
            if let Some(default) = default.as_object() {
                cx.assign_own(o, default)?;
            }
            cx.create_data_property_or_throw(o, "encoding", v)?;
            o
        } else {
            match v.as_object() {
                Some(o) => o,
                // (it throws)
                None => return checks::options(cx, record, v, Options::Empty).map(|_| v),
            }
        };
        checks::verify(cx, record, &Options::Given(o))?;
        Ok(o.into())
    }
}

host! {
    get_validated_path(cx, record, args) {
        let v = args.get(0);
        let name = name_at(cx, &args, 1, "path")?;
        let path = checks::given_path(cx, record, v, &name)?.name(cx)?;
        if v.is_string() {
            return Ok(v);
        }
        exact(cx, record, &path)
    }
}

/// A name or a path as text, or as a Buffer if it is no UTF-8.
pub(super) fn exact<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    name: &std::ffi::OsStr,
) -> JsResult<Local<'s>> {
    match name.to_str() {
        Some(text) => Ok(cx.new_string(text)?.into()),
        None => checks::new_buffer(cx, record, name.as_encoded_bytes()),
    }
}

host! {
    realpath_argument(cx, record, args) {
        let path = checks::realpath_argument(cx, record, args.get(0))?;
        exact(cx, record, &path)
    }
}

host! {
    copy_object(cx, _record, args) { checks::copy_object(cx, args.get(0)).map(Into::into) }
}

host! {
    is_view(cx, _record, args) { Ok(Local::boolean(process::is_view(cx, args.get(0)))) }
}

host! {
    is_fd(cx, _record, args) { Ok(Local::boolean(checks::as_fd(cx, args.get(0))?.is_some())) }
}

host! {
    /// True if the caller wants the names of the system as text.
    is_text(cx, _record, args) {
        let v = args.get(0);
        let is = !cx.to_boolean(v) || checks::is_text(cx, v, "utf8")? || checks::is_text(cx, v, "utf-8")?;
        Ok(Local::boolean(is))
    }
}

host! {
    /// `parseFileMode(value, name, def)`
    parse_file_mode(cx, record, args) {
        let name = name_at(cx, &args, 1, "mode")?;
        let default = args.get(2).as_number().map(|n| n as u32);
        let mode = checks::mode(cx, record, args.get(0), &name, default)?;
        Ok(Local::number(f64::from(mode)))
    }
}

host! {
    string_to_flags(cx, record, args) {
        checks::flags(cx, record, args.get(0)).map(Local::int32)
    }
}

host! {
    validate_boolean(cx, record, args) {
        if args.get(0).as_bool().is_none() {
            let name = name_at(cx, &args, 1, "")?;
            checks::boolean(cx, record, args.get(0), &name)?;
        }
        Ok(Local::undefined())
    }
}

host! {
    /// `validateInt32(value, name, min, max)`
    validate_int32(cx, record, args) {
        let limit = |i: usize, default: i64| args.get(i).as_number().map_or(default, |n| n as i64);
        let (min, max) = (limit(2, checks::MIN_INT32), limit(3, checks::MAX_INT32));
        let name = name_at(cx, &args, 1, "")?;
        checks::integer(cx, record, args.get(0), &name, min, max)?;
        Ok(Local::undefined())
    }
}

host! {
    validate_uint32(cx, record, args) {
        let name = name_at(cx, &args, 1, "")?;
        checks::integer(cx, record, args.get(0), &name, 0, checks::MAX_UINT32)?;
        Ok(Local::undefined())
    }
}

host! {
    validate_position(cx, record, args) {
        let name = name_at(cx, &args, 1, "position")?;
        let length = args.get(2).as_number().unwrap_or(0.0) as i64;
        checks::position(cx, record, args.get(0), &name, length)?;
        Ok(Local::undefined())
    }
}

host! {
    validate_string_after_view(cx, record, args) {
        let name = name_at(cx, &args, 1, "buffer")?;
        checks::string_or_view(cx, record, args.get(0), &name)?;
        Ok(Local::undefined())
    }
}

// ---- folders -------------------------------------------------------------------------------------

/// The name or path `v`: a text, or a Buffer.
fn given<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<std::ffi::OsString> {
    path_of(cx, v).map(|path| path.given)
}

host! {
    /// `nameIn(name, encoding)`: a name of `n.readdir` in the encoding of the caller.
    name_in(cx, record, args) {
        let (name, names) = (args.get(0), Names::of(cx, args.get(1))?);
        if names == Names::Text && name.is_string() {
            return Ok(name);
        }
        let name = given(cx, name)?;
        names.value(cx, record, &name)
    }
}

host! {
    /// `below(parent, name)`: the path of `name` in the folder `parent`.
    below(cx, record, args) {
        let parent = given(cx, args.get(0))?;
        let name = given(cx, args.get(1))?;
        let path = super::below(&parent, &name);
        exact(cx, record, &path)
    }
}

host! {
    /// `isFolder(kind, path, links)`: is a row of `n.readdir` a folder to walk? A link to one is with `links`.
    is_folder(cx, _record, args) {
        let links = args.get(2).as_bool() == Some(true);
        let is = match int(args.get(0)) {
            super::KIND_FOLDER => true,
            super::KIND_LINK if links => path_of(cx, args.get(1))?.is_folder(),
            _ => false,
        };
        Ok(Local::boolean(is))
    }
}

/// The options `{ encoding, withFileTypes }` of the 2 functions below.
fn folder_options<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<(Names, bool)> {
    let encoding = cx.get_v(v, "encoding")?;
    let types = cx.get_v(v, "withFileTypes")?;
    Ok((Names::of(cx, encoding)?, cx.to_boolean(types)))
}

host! {
    /// `readEntries(path, options, given)`: the names in `path`, or the Dirents.
    read_entries(cx, record, args) {
        let (names, types) = folder_options(cx, args.get(1))?;
        let path = path_of(cx, args.get(0))?;
        // (a path that the caller gave as a Buffer stays one in a Dirent)
        let is_bytes = cx.typed_array_element(args.get(2)) == Some(UINT8);
        let parent = args.get(if is_bytes { 2 } else { 0 });
        front::entries(cx, record, &path, names, types.then_some(parent))
    }
}

host! {
    readdir_recursive(cx, record, args) {
        let (names, types) = folder_options(cx, args.get(1))?;
        let path = path_of(cx, args.get(0))?;
        front::walk(cx, record, path, names, types)
    }
}

// ---- errors and turns ----------------------------------------------------------------------------

host! {
    new_system_error(cx, record, args) {
        let class = front::system_error_class(cx, record)?;
        system_error::make(cx, class, [args.get(0), args.get(1), args.get(2)])
    }
}

host! {
    is_directory_error(cx, record, args) {
        let class = front::system_error_class(cx, record)?;
        system_error::is_directory(cx, class, args.get(0))
    }
}

host! {
    /// The end of the program has no room on the stack for this call: it is made later, on an empty one
    /// (`last_calls` in `work.rs`).
    no_room(cx, _record, args) {
        if args.get(0).is_undefined_or_null() {
            return Ok(Local::boolean(false));
        }
        let message = cx.get_v(args.get(0), "message")?;
        let is = checks::is_text(cx, message, "Maximum call stack size exceeded")?;
        Ok(Local::boolean(is))
    }
}

host! {
    /// `atCall(work)`: `work` of an async call, whose turn comes later. On Windows a relative path belongs to the
    /// current directory of the call (node makes it absolute there), on unix to the one of the turn (the system's).
    at_call(cx, _record, args) {
        let work = args.get(0);
        if !cfg!(windows) {
            return Ok(work);
        }
        let folder = folder_now(cx)?;
        let data = cx.new_record(&[work, Local::number(folder as f64)]);
        Ok(cx.new_builtin_closure(in_folder, "", 2, data).into())
    }
}

/// The number of the current directory.
fn folder_now(cx: &mut Cx<'_>) -> JsResult<usize> {
    let rt = shared(cx)?;
    Ok(rt.files.works.folder(rt.proc.cwd.now()))
}

/// `work(step, id)` of [`at_call`]: the runtime sees the directory of the call meanwhile.
fn in_folder<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [work, folder] = slots(cx, data, 0)?;
    let list = [args.get(0), args.get(1)];
    let folder = folder.as_number().unwrap_or(0.0) as usize;
    if folder_now(cx)? == folder {
        return cx.call(work, Local::undefined(), &list);
    }
    let rt = shared(cx)?;
    rt.proc.cwd.fix(rt.files.works.folder_at(folder));
    let r = cx.call(work, Local::undefined(), &list);
    rt.proc.cwd.fix(None);
    r
}

host! {
    /// `promiseOf(op)`: the function `op(work, done)` of `lib/fs_async.js` or `lib/fs_more.js` as one that gives a
    /// promise.
    promise_of(cx, _record, args) {
        let then = cx.intrinsic(ep9_vm::IntrinsicId::PromisePrototype);
        let then = cx.get(then, "then")?;
        let handle = cx.new_builtin_closure(handle_error, "handleErrorFromBinding", 1, Local::undefined());
        let data = cx.new_record(&[args.get(0), then, handle.into()]);
        Ok(cx.new_builtin_closure(op_promise, "", 1, data).into())
    }
}

/// `op(work, settle)`: a promise of the result of `work`.
fn op_promise<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [op, then, handle] = slots(cx, data, 0)?;
    let proto = cx.intrinsic(ep9_vm::IntrinsicId::PromisePrototype);
    let promise = cx.new_promise(proto);
    let settle = cx.new_builtin_closure(settle, "", 2, promise);
    cx.call(op, Local::undefined(), &[args.get(0), settle.into()])?;
    cx.call(then, promise, &[Local::undefined(), handle])
}

/// `(err, result) => err === null ? resolve(result) : reject(err)`, called once.
fn settle<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (err, result) = (args.get(0), args.get(1));
    if let Some(promise) = cx.closure_data(args.callee()).as_object() {
        if !err.is_null() {
            cx.reject_promise(promise, err);
        } else if result.is_object() {
            // (it can have a `then`)
            let (resolve, _) = cx.create_resolving_functions(promise);
            cx.call(resolve, Local::undefined(), &[result])?;
        } else {
            cx.fulfill_promise(promise, result);
        }
    }
    Ok(Local::undefined())
}

/// node's `handleErrorFromBinding` (`lib/internal/fs/promises.js`): the stack of the error is taken where the
/// promise is waited for: `at async f`.
fn handle_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let e = args.get(0);
    match e.as_object() {
        Some(o) if !cx.is_proxy(o) => cx.capture_stack_trace(o, args.callee().into())?,
        _ => return Err(cx.throw_type_error("invalid_argument")),
    }
    Err(cx.throw(e))
}
