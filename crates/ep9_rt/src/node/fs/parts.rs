//! What the 5 remaining JS object files of `node:fs` (`fs_handle.js`, `fs_dir.js`, `fs_cp.js`,
//! `fs_streams.js`, `fs_watch.js`) get from Rust: `n`, `checks`, and `more` (`{ fs, promises, inner }`).
//! All are made lazily when the first of these files runs, and shrink as `sr-fs-objects` moves them.
use ep9_vm::{Args, Cx, JsArray, JsObject, JsResult, Local};

use super::super::{event_target, get, process};
use super::checks::{self, Options};
use super::ops::functions;
use super::promises::{
    self, OP_CHMOD, OP_COPY_FILE, OP_FCHMOD, OP_FCHOWN, OP_FDATASYNC, OP_FSYNC, OP_FTRUNCATE,
    OP_FUTIMES, OP_READLINK, OP_UNLINK, OP_UTIMES,
};
use super::{front, promises_iter, stats, system_error};
use crate::web::slots;

/// Makes `n` and `checks` for the 5 remaining JS files.
pub(super) fn make<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s, JsArray>,
) -> JsResult<[Local<'s, JsObject>; 2]> {
    let empty = cx.new_object_with_proto(Local::null());
    cx.prevent_extensions(empty)?;
    front::put_slot(cx, record.into(), front::EMPTY, empty);
    let (n, checks) = (cx.new_object(), cx.new_object());
    let k = checks::keep(cx, record.into())?;
    functions! { cx, n, k,
        "process" 0 event_target::host_process;
        "open" 5 super::host_open;
        "close" 1 super::host_close;
        "fstat" 2 super::host_fstat;
        "stat" 4 super::host_stat;
        "read" 7 super::host_read;
        "write" 7 super::host_write;
        "mkdir" 4 super::host_mkdir;
        "unlink" 1 super::host_unlink;
        "isWindows" 0 is_windows;
    }
    functions! { cx, n, record,
        "statsOf" 1 stats_of;
        "direntsOf" 2 dirents_of;
    }
    // `n.whole` for `fs_handle.js`
    let whole = cx.new_object();
    functions! { cx, whole, record,
        "isCustomIterable" 1 promises_iter::whole_is_custom_iterable;
        "refuseUserBuffer" 1 promises_iter::whole_refuse_user_buffer;
        "readFileHandle" 2 promises_iter::whole_read_file_handle;
        "writeFileHandle" 4 promises_iter::whole_write_file_handle;
    }
    cx.create_data_property_or_throw(n, "whole", whole)?;
    // `n.promises` (private original promise functions for `fs_handle.js` and `fs_cp.js`)
    let n_promises = cx.new_object();
    functions! { cx, n_promises, record,
        "lstat" 1 promises::stat_promise::<true>;
        "mkdir" 2 promises::mkdir_promise;
        "stat" 1 promises::stat_promise::<false>;
        "readFile" 2 promises::read_file_promise;
        "writeFile" 3 promises::write_file_promise;
    }
    cx.create_data_property_or_throw(n, "promises", n_promises)?;

    functions! { cx, checks, record,
        "copyObject" 1 copy_object;
        "errors" 0 errors;
        "getOptions" 2 get_options;
        "getValidatedPath" 2 get_validated_path;
        "isArrayBufferView" 1 is_view;
        "isText" 1 is_text;
        "lazyBuffer" 0 lazy_buffer;
        "lazyPath" 0 lazy_path;
        "parseFileMode" 3 parse_file_mode;
        "stringToFlags" 2 string_to_flags;
        "systemError" 3 new_system_error;
        "validateBoolean" 2 validate_boolean;
        "validateInt32" 4 validate_int32;
        "validateStringAfterArrayBufferView" 2 validate_string_after_view;
        "validateUint32" 2 validate_uint32;
    }
    cx.create_data_property_or_throw(checks, "kEmptyObject", empty)?;
    Ok([n, checks])
}

/// Makes `more` (`{ fs, promises, inner }`) in Rust for the 5 remaining JS files.
pub(super) fn make_more<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let out = cx.new_object();
    let sync = cx.new_object();
    functions! { cx, sync, record,
        "copyFileSync" 3 promises::simple_sync::<OP_COPY_FILE>;
        "chmodSync" 2 promises::simple_sync::<OP_CHMOD>;
        "utimesSync" 3 promises::simple_sync::<OP_UTIMES>;
        "symlinkSync" 3 promises::symlink_sync;
    }
    let prom = cx.new_object();
    functions! { cx, prom, record,
        "chmod" 2 promises::simple_promise::<OP_CHMOD>;
        "copyFile" 3 promises::simple_promise::<OP_COPY_FILE>;
        "readlink" 2 promises::simple_promise::<OP_READLINK>;
        "symlink" 3 promises::symlink_promise;
        "unlink" 1 promises::simple_promise::<OP_UNLINK>;
        "utimes" 3 promises::simple_promise::<OP_UTIMES>;
    }
    let plans = cx.new_object();
    functions! { cx, plans, record,
        "fchmod" 3 promises::host_plan_fd::<OP_FCHMOD>;
        "fchown" 4 promises::host_plan_fd::<OP_FCHOWN>;
        "fdatasync" 2 promises::host_plan_fd::<OP_FDATASYNC>;
        "fsync" 2 promises::host_plan_fd::<OP_FSYNC>;
        "ftruncate" 3 promises::host_plan_fd::<OP_FTRUNCATE>;
        "futimes" 4 promises::host_plan_fd::<OP_FUTIMES>;
    }
    let inner = cx.new_object();
    functions! { cx, inner, record,
        "abortError" 1 host_abort_error;
        "getValidatedFd" 1 host_get_validated_fd;
        "makeCallback" 1 host_make_callback;
        "op" 2 promises_iter::host_js_op;
        "opPromise" 1 promises_iter::host_js_op_promise;
        "readRange" 4 host_read_range;
        "takeBuffers" 1 host_take_buffers;
        "validateBuffer" 1 host_validate_buffer;
        "validateBufferArray" 1 host_validate_buffer_array;
        "validateObjectOrNull" 1 host_validate_object_or_null;
        "writeRange" 4 host_write_range;
        "writeText" 3 host_write_text;
    }
    cx.create_data_property_or_throw(inner, "plans", plans)?;
    cx.create_data_property_or_throw(out, "fs", sync)?;
    cx.create_data_property_or_throw(out, "promises", prom)?;
    cx.create_data_property_or_throw(out, "inner", inner)?;
    Ok(out)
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
            let o = cx.new_object();
            if let Some(default) = default.as_object() {
                cx.assign_own(o, default)?;
            }
            cx.create_data_property_or_throw(o, "encoding", v)?;
            o
        } else {
            match v.as_object() {
                Some(o) => o,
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
    copy_object(cx, _record, args) { checks::copy_object(cx, args.get(0)).map(Into::into) }
}

host! {
    is_view(cx, _record, args) { Ok(Local::boolean(process::is_view(cx, args.get(0)))) }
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
    validate_string_after_view(cx, record, args) {
        let name = name_at(cx, &args, 1, "buffer")?;
        checks::string_or_view(cx, record, args.get(0), &name)?;
        Ok(Local::undefined())
    }
}

host! {
    new_system_error(cx, record, args) {
        let class = front::system_error_class(cx, record)?;
        system_error::make(cx, class, [args.get(0), args.get(1), args.get(2)])
    }
}

// ---- `more.inner` helpers ------------------------------------------------------------------------

host! {
    host_abort_error(cx, record, args) {
        checks::abort_error(cx, record, args.get(0))
    }
}

host! {
    host_get_validated_fd(cx, record, args) {
        checks::validated_fd(cx, record, args.get(0)).map(Local::int32)
    }
}

host! {
    host_make_callback(cx, record, args) {
        let cb = args.get(0);
        checks::function(cx, record, cb, "cb")?;
        Ok(cx.new_builtin_closure(invoke_cb_no_this, "", 0, cb).into())
    }
}

fn invoke_cb_no_this<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let cb = cx.closure_data(args.callee());
    front::call_with(cx, cb, &args)
}

host! {
    host_read_range(cx, record, args) {
        let (off, len, at) = checks::read_range(
            cx,
            record,
            args.get(0),
            args.get(1),
            args.get(2),
            args.get(3),
        )?;
        let pos_v = match at {
            Some(p) if p > checks::MAX_SAFE as u64 => cx.bigint_from_i128(i128::from(p))?,
            Some(p) => Local::number(p as f64),
            None => Local::int32(-1),
        };
        Ok(cx
            .new_record(&[Local::number(off as f64), Local::number(len as f64), pos_v])
            .into())
    }
}

host! {
    host_take_buffers(cx, record, args) {
        let (list, size) = checks::take_buffers(cx, record, args.get(0))?;
        let obj = cx.new_object();
        cx.create_data_property_or_throw(obj, "list", list)?;
        cx.create_data_property_or_throw(obj, "size", Local::number(size))?;
        Ok(obj.into())
    }
}

host! {
    host_validate_buffer(cx, record, args) {
        checks::validate_buffer(cx, record, args.get(0))?;
        Ok(Local::undefined())
    }
}

host! {
    host_validate_buffer_array(cx, record, args) {
        checks::validate_buffer_array(cx, record, args.get(0))?;
        Ok(Local::undefined())
    }
}

host! {
    host_validate_object_or_null(cx, record, args) {
        checks::validate_object_or_null(cx, record, args.get(0))?;
        Ok(Local::undefined())
    }
}

host! {
    host_write_range(cx, record, args) {
        let (off, len, at) = checks::write_range(
            cx,
            record,
            args.get(0),
            args.get(1),
            args.get(2),
            args.get(3),
        )?;
        let pos_v = match at {
            Some(p) if p > checks::MAX_SAFE as u64 => cx.bigint_from_i128(i128::from(p))?,
            Some(p) => Local::number(p as f64),
            None => Local::null(),
        };
        Ok(cx
            .new_record(&[Local::number(off as f64), Local::number(len as f64), pos_v])
            .into())
    }
}

host! {
    host_write_text(cx, record, args) {
        let (bytes, at) = checks::write_text(cx, record, args.get(0), args.get(1), args.get(2))?;
        let pos_v = match at {
            Some(p) if p > checks::MAX_SAFE as u64 => cx.bigint_from_i128(i128::from(p))?,
            Some(p) => Local::number(p as f64),
            None => Local::null(),
        };
        Ok(cx.new_record(&[bytes, pos_v]).into())
    }
}

/// True if `e` is a stack-overflow error (`last_calls` defers stack overflow to an empty stack).
pub(super) fn is_no_room<'s>(cx: &mut Cx<'s>, e: Local<'s>) -> JsResult<bool> {
    if e.is_undefined_or_null() {
        return Ok(false);
    }
    let message = cx.get_v(e, "message")?;
    checks::is_text(cx, message, "Maximum call stack size exceeded")
}
