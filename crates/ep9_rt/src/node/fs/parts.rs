//! Minimal compatibility helpers for the one remaining JS file of `node:fs` (`lib/fs_streams.js`,
//! pending `sr-tty-files`), plus shared `exact` and `is_no_room` helpers used by Rust `node/fs/`.

use ep9_vm::{Args, Cx, JsArray, JsObject, JsResult, Local};

use super::super::{event_target, get};
use super::checks::{self, Options};
use super::front;
use super::ops::functions;
use super::stats;
use crate::web::slots;

/// Makes `n` and `checks` for `lib/fs_streams.js`.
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
        "isWindows" 0 is_windows;
    }
    functions! { cx, n, record,
        "statsOf" 1 stats_of;
    }
    functions! { cx, checks, record,
        "copyObject" 1 copy_object;
        "errors" 0 errors;
        "getOptions" 2 get_options;
        "getValidatedPath" 2 get_validated_path;
        "lazyBuffer" 0 lazy_buffer;
        "validateBoolean" 2 validate_boolean;
    }
    cx.create_data_property_or_throw(checks, "kEmptyObject", empty)?;
    Ok([n, checks])
}

/// Makes `more` (`{ inner: { getValidatedFd } }`) for `lib/fs_streams.js`.
pub(super) fn make_more<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s, JsObject>> {
    let out = cx.new_object();
    let inner = cx.new_object();
    functions! { cx, inner, record,
        "getValidatedFd" 1 host_get_validated_fd;
    }
    cx.create_data_property_or_throw(out, "inner", inner)?;
    Ok(out)
}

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

host! {
    stats_of(cx, record, args) {
        let items: [Local<'s>; 18] = slots(cx, args.get(0), 0)?;
        let record = front::stats_record(cx, record)?;
        stats::of_items(cx, record, items)
    }
}

host! {
    errors(cx, record, _args) {
        let k = checks::keep(cx, record)?;
        get(cx, k, event_target::ERRORS)
    }
}

host! {
    lazy_buffer(cx, record, _args) { checks::buffer_class(cx, record) }
}

fn name_at<'s>(cx: &mut Cx<'s>, args: &Args<'s>, i: usize, default: &str) -> JsResult<String> {
    match args.get(i) {
        v if v.is_undefined() => Ok(default.to_owned()),
        v => cx.to_rust_string(v),
    }
}

host! {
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
    validate_boolean(cx, record, args) {
        if args.get(0).as_bool().is_none() {
            let name = name_at(cx, &args, 1, "")?;
            checks::boolean(cx, record, args.get(0), &name)?;
        }
        Ok(Local::undefined())
    }
}

host! {
    host_get_validated_fd(cx, record, args) {
        checks::validated_fd(cx, record, args.get(0)).map(Local::int32)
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
