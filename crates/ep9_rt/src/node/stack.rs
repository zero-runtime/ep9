//! V8's stack trace API as node 24.22.1 has it: the text of `error.stack`, `Error.captureStackTrace`,
//! `Error.prepareStackTrace` and `Error.stackTraceLimit`, on the frames of the VM (HH-12,
//! `Cx::set_stack_accessor`).
//!
//! ```text
//!  a new error of any kind         the VM keeps its frames (`Error.stackTraceLimit` counts now) and
//!  Error.captureStackTrace(o, f)   defines the own accessor `stack` of its realm: get, set below
//!        │
//!  first read of `stack` ─► get ─► node's order (prepareStackTraceCallback of lib/internal/errors.js):
//!        │                    1  prepareStackTrace of globalThis.Error of the realm     ┐ f(error, CallSite[]):
//!        │                    2  prepareStackTrace of %Error% of the main realm         ┘ lib/stack.js
//!        │                    3  the text here: the first line from `name` and `message` as they are
//!        │                       now, then the lines of the frames
//!        ▼
//!  the result (any value) stays; the frames go. A throw goes to the reader, and the next read asks again
//!  write ─► set ─► the value stays
//! ```
//!
//! While step 1 to 3 run, a read of the `stack` of another error gives V8's own text (`nested_head`).
//!
//! node's default function stands at `Error.prepareStackTrace` of the main realm from the start. If it is
//! still there, step 3 runs at once, with no CallSite objects.
//!
//! Realms: a host function runs in its own realm (H20 R5), so the accessor, the record ([`install`]) and
//! the CallSite objects of an error belong to the realm in which it was made. A node:vm context has its
//! own set (`vm.rs`) with no `prepareStackTrace`, as in node.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::Cell;

use ep9_bytecode::sha256::{self, Sha256};
use ep9_vm::{
    Args, Cx, ErrorKind, IntrinsicId, JsFunction, JsObject, JsResult, JsStr, JsString, Local,
    PropertyDescriptor, StackHooks,
};

use super::run_lib;

/// V8's first value of `Error.stackTraceLimit`.
const LIMIT: i32 = 10;

/// The keys of the record of a realm: the main realm's %Error%, node's default function, and what
/// `lib/stack.js` gave (made at the first use).
const MAIN: &str = "main";
const DEFAULT: &str = "default";
const SITES: &str = "sites";

std::thread_local! {
    /// A text is being made on this thread (V8's `Isolate::formatting_stack_trace`).
    static FORMATTING: Cell<bool> = const { Cell::new(false) };
}

/// Puts the API on the current realm's `%Error%`. `main`: `%Error%` of the main realm and its first
/// `prepareStackTrace` for a node:vm context, `None` for the main realm itself. No JS runs.
pub(crate) fn install<'s>(cx: &mut Cx<'s>, main: Option<Main<'s>>) -> JsResult<()> {
    let error = cx.intrinsic(IntrinsicId::Error);
    let record = cx.new_object_with_proto(Local::null());
    let main = match main {
        Some(main) => main,
        None => {
            let f =
                cx.new_builtin_closure(prepare_stack_trace, "ErrorPrepareStackTrace", 2, record);
            cx.define_property_or_throw(
                error,
                "prepareStackTrace",
                PropertyDescriptor::data(f.into(), true, false, true),
            )?;
            Main {
                error,
                default: f.into(),
            }
        }
    };
    cx.create_data_property_or_throw(record, MAIN, main.error)?;
    cx.create_data_property_or_throw(record, DEFAULT, main.default)?;
    // Each error has its own accessor, as in V8 13.6; the one of the proposal is not there.
    let proto = cx.intrinsic(IntrinsicId::ErrorPrototype);
    cx.delete(proto, "stack")?;
    // V8's pair has no names.
    let get = cx.new_builtin_closure(stack_get, "", 0, record);
    let set = cx.new_builtin_closure(stack_set, "", 1, Local::undefined());
    cx.set_stack_accessor(
        get,
        set,
        StackHooks {
            prepare: prepare_stack_trace,
            file: shown_file,
            place: ep9_frontend::trace_place,
            is_hidden: crate::module::stands_for_another,
        },
    );
    let capture = cx.new_builtin_closure(capture_stack_trace, "captureStackTrace", 2, record);
    cx.define_property_or_throw(
        error,
        "captureStackTrace",
        PropertyDescriptor::data(capture.into(), true, false, true),
    )?;
    cx.define_property_or_throw(
        error,
        "stackTraceLimit",
        PropertyDescriptor::data(Local::int32(LIMIT), true, true, true),
    )
}

/// What a node:vm context has of the main realm.
#[derive(Clone, Copy)]
pub(crate) struct Main<'s> {
    error: Local<'s, JsObject>,
    default: Local<'s>,
}

impl<'s> Main<'s> {
    /// From the main realm, where `cx` is now.
    pub(crate) fn of(cx: &mut Cx<'s>) -> JsResult<Main<'s>> {
        let error = cx.intrinsic(IntrinsicId::Error);
        // (only a hint: with another function there, the text is made with CallSite objects. A function of
        // the program is never the default, or the errors of the context would not call it.)
        let own = cx.get_own_property(error, "prepareStackTrace")?;
        let f = own.and_then(|d| d.value).unwrap_or(Local::undefined());
        let default = match cx.closure_data(f).as_object() {
            Some(record) => cx.get_own_property(record, DEFAULT)?.and_then(|d| d.value),
            None => None,
        };
        let default = default.unwrap_or(Local::undefined());
        Ok(Main { error, default })
    }
}

/// node shows an ES module as a URL.
fn shown_file(name: &str, is_module: bool) -> Option<String> {
    is_module
        .then(|| crate::module::file_url(name, cfg!(windows)))
        .flatten()
}

/// The record of the callee's realm (its closure data).
fn record<'s>(cx: &mut Cx<'s>, f: Local<'s, JsFunction>) -> JsResult<Local<'s, JsObject>> {
    match cx.closure_data(f).as_object() {
        Some(r) => Ok(r),
        None => Err(cx.throw_error(ErrorKind::Error, "ep9_rt: the stack API has no record")),
    }
}

/// `Error.captureStackTrace(obj, fn)` (V8's checks and texts). `errors/classes.rs` has it too, for node's own files:
/// a program can change the property.
pub(crate) fn capture_stack_trace<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let target = args.get(0);
    let Some(obj) = target.as_object().filter(|_| !cx.is_proxy(target)) else {
        return Err(cx.throw_type_error("invalid_argument"));
    };
    if !cx.is_extensible(obj)? {
        return Err(cx.throw_type_error("Cannot define property stack, object is not extensible"));
    }
    cx.capture_stack_trace(obj, args.get(1))?;
    Ok(Local::undefined())
}

/// The getter of `stack`.
fn stack_get<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(holder) = cx.stack_holder(this) else {
        return Ok(Local::undefined());
    };
    if let Some(v) = cx.stack_value(holder) {
        return Ok(v);
    }
    let v = if FORMATTING.get() {
        let lines = cx.stack_lines(holder);
        let head = nested_head(cx, holder)?;
        with_lines(cx, &lines, head)?
    } else {
        FORMATTING.set(true);
        let v = format(cx, args.callee(), holder);
        FORMATTING.set(false);
        v?
    };
    cx.set_stack_value(holder, v);
    Ok(v)
}

/// The setter of `stack`.
fn stack_set<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(holder) = cx.stack_holder(this) {
        cx.set_stack_value(holder, args.get(0));
    }
    Ok(Local::undefined())
}

/// The value of `stack` of `holder`, which has its frames: the steps 1 to 3 of the file comment.
fn format<'s>(
    cx: &mut Cx<'s>,
    getter: Local<'s, JsFunction>,
    holder: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let r = record(cx, getter)?;
    let default = cx.get(r, DEFAULT)?;
    let global = cx.global();
    let mut error = cx.get(global, "Error")?;
    let mut f = Local::undefined();
    if !error.is_undefined_or_null() {
        f = cx.get_v(error, "prepareStackTrace")?;
    }
    if !f.is_callable() {
        error = cx.get(r, MAIN)?;
        f = cx.get_v(error, "prepareStackTrace")?;
    }
    if f.is_same_bits(&default) || !f.is_callable() {
        // (first: a getter of `name` or `message` can read or write this `stack`, and then its frames go)
        let lines = cx.stack_lines(holder);
        let head = if is_coded(cx, holder.into()) {
            coded_head(cx, holder)?
        } else {
            error_string(cx, holder)?
        };
        return with_lines(cx, &lines, head);
    }
    let (frames, count) = cx.stack_frames(holder);
    let sites = sites(cx, r)?;
    let trace = cx.call(
        sites,
        Local::undefined(),
        &[frames.into(), Local::int32(count as i32)],
    )?;
    cx.call(f, error, &[holder.into(), trace])
}

/// The text `head` with the `lines` of the frames: one flat string (less memory than a pair), if the units
/// of both fit. A long head stays as it is: the text of an error can hold the one of another error, and so on.
fn with_lines<'s>(cx: &mut Cx<'s>, lines: &str, head: Local<'s, JsString>) -> JsResult<Local<'s>> {
    const MOST_COPIED: usize = 4096;
    if lines.is_ascii() && cx.string_len(head) <= MOST_COPIED {
        let flat = cx.flatten(head)?;
        if let JsStr::Latin1(head) = cx.json_units(flat) {
            let text = [head, lines.as_bytes()].concat();
            return Ok(cx.new_string_latin1(&text)?.into());
        }
    }
    let lines = cx.new_string(lines)?;
    Ok(cx.string_concat(head, lines)?.into())
}

/// The first line of node's own errors: `TypeError [ERR_X]: message`.
fn coded_head<'s>(cx: &mut Cx<'s>, e: Local<'s, JsObject>) -> JsResult<Local<'s, JsString>> {
    let mut text = cx.new_string("")?;
    for (key, behind) in [("name", " ["), ("code", "]: "), ("message", "")] {
        let part = cx.get(e, key)?;
        let part = cx.to_string(part)?;
        let behind = cx.new_string(behind)?;
        text = cx.string_concat(text, part)?;
        text = cx.string_concat(text, behind)?;
    }
    Ok(text)
}

/// The steps of Error.prototype.toString (sec-error.prototype.tostring).
fn error_string<'s>(cx: &mut Cx<'s>, e: Local<'s, JsObject>) -> JsResult<Local<'s, JsString>> {
    let name = error_name(cx, e)?;
    let message = error_message(cx, e)?;
    joined(cx, name, message)
}

fn error_name<'s>(cx: &mut Cx<'s>, e: Local<'s, JsObject>) -> JsResult<Local<'s, JsString>> {
    let name = cx.get(e, "name")?;
    if name.is_undefined() {
        return cx.new_string("Error");
    }
    cx.to_string(name)
}

fn error_message<'s>(cx: &mut Cx<'s>, e: Local<'s, JsObject>) -> JsResult<Local<'s, JsString>> {
    let message = cx.get(e, "message")?;
    if message.is_undefined() {
        return cx.new_string("");
    }
    cx.to_string(message)
}

fn joined<'s>(
    cx: &mut Cx<'s>,
    name: Local<'s, JsString>,
    message: Local<'s, JsString>,
) -> JsResult<Local<'s, JsString>> {
    if cx.string_len(name) == 0 {
        return Ok(message);
    }
    if cx.string_len(message) == 0 {
        return Ok(name);
    }
    let colon = cx.new_string(": ")?;
    let head = cx.string_concat(name, colon)?;
    cx.string_concat(head, message)
}

/// V8's first line for an error that is read while another text is made (`AppendErrorString`): with a
/// getter that throws `<error: ` and the text of what it threw, or `<error>`.
fn nested_head<'s>(cx: &mut Cx<'s>, e: Local<'s, JsObject>) -> JsResult<Local<'s, JsString>> {
    let head = |cx: &mut Cx<'s>, e: Local<'s, JsObject>| {
        let name = error_name(cx, e)?;
        let message = if cx.is_error(e) {
            made_message(cx, e)?
        } else {
            error_message(cx, e)?
        };
        joined(cx, name, message)
    };
    let thrown = match head(cx, e) {
        Ok(s) => return Ok(s),
        Err(t) => cx.catch_exception(t)?,
    };
    if let Some(x) = thrown.as_object() {
        match head(cx, x) {
            Ok(s) => {
                let (before, behind) = (cx.new_string("<error: ")?, cx.new_string(">")?);
                let s = cx.string_concat(before, s)?;
                return cx.string_concat(s, behind);
            }
            Err(t) => {
                cx.catch_exception(t)?;
            }
        }
    }
    cx.new_string("<error>")
}

/// V8 keeps the message that an error was made with, for [`nested_head`]. An error of ep9 does not: here it is the own
/// data property `message` as it is now. No getter runs, so errors whose getters read each other end as in V8.
fn made_message<'s>(cx: &mut Cx<'s>, e: Local<'s, JsObject>) -> JsResult<Local<'s, JsString>> {
    let own = cx.get_own_property(e, "message")?;
    match own.and_then(|d| d.value).and_then(|v| v.as_string()) {
        Some(message) => Ok(message),
        None => cx.new_string(""),
    }
}

// ---- CallSite objects ----------------------------------------------------------------------------

/// The function `(frames, count) -> CallSite[]` of `lib/stack.js` in the realm of `record`.
fn sites<'s>(cx: &mut Cx<'s>, record: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    lib_function(cx, record, SITES)
}

/// A function of `lib/stack.js`: kept in the record, or the file runs now. A host function runs in its own
/// realm, so the file runs in the record's realm.
fn lib_function<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s, JsObject>,
    key: &str,
) -> JsResult<Local<'s>> {
    let f = cx.get(record, key)?;
    if f.is_callable() {
        return Ok(f);
    }
    let make = run_lib(cx, "ep9:stack", include_str!("lib/stack.js"))?;
    let site = cx.new_builtin_closure(site_part, "", 3, Local::undefined());
    let marked = cx.new_builtin_closure(marked_error, "", 1, Local::undefined());
    let made = cx.call(make, Local::undefined(), &[site.into(), marked.into()])?;
    if let Some(made) = made.as_object() {
        for key in [SITES, "prepare"] {
            let f = cx.get(made, key)?;
            cx.create_data_property_or_throw(record, key, f)?;
        }
    }
    cx.get(record, key)
}

/// Whether `e` is one of node's own errors: its note is true ([`host_mark`]).
fn is_coded<'s>(cx: &Cx<'s>, e: Local<'s>) -> bool {
    cx.error_note(e).as_bool() == Some(true)
}

/// `isMarked(e)` of `lib/stack.js`: node's `kIsNodeError in e`.
fn marked_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(is_coded(cx, args.get(0))))
}

/// `n.mark(e)` for the JS files of node: `e` is one of node's own errors, so its text has its `code`
/// (node: the property `kIsNodeError`). Gives `e`.
pub(crate) fn host_mark<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(e) = args.get(0).as_object() {
        cx.set_error_note(e, Local::boolean(true));
    }
    Ok(args.get(0))
}

/// `part(frames, i, what)` of `lib/stack.js`: what the method number `what` of CallSite `i` gives.
fn site_part<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let number = |n: Option<u32>| n.map_or(Local::null(), |n| Local::number(f64::from(n)));
    let frame = args
        .get(0)
        .as_object()
        .zip(args.get(1).as_number())
        .and_then(|(frames, i)| cx.stack_frame(frames, i as u32));
    let (Some(f), Some(what)) = (frame, args.get(2).as_number()) else {
        return Ok(Local::undefined());
    };
    // A name that a program sees: null if there is none, but undefined for the file of eval code.
    let text = |cx: &mut Cx<'s>, s: Option<String>| match s {
        Some(s) => cx.new_string(&s).map(Into::into),
        None => Ok(Local::null()),
    };
    let file = |cx: &mut Cx<'s>, s: Option<String>| match s {
        None if f.is_eval() => Ok(Local::undefined()),
        s => text(cx, s),
    };
    // The order of `lib/stack.js`.
    match what as u32 {
        0 => Ok(number(f.line_column(cx).map(|(_, c)| c))),
        1 => Ok(number(f.start_line_column(cx).map(|(_, c)| c))),
        2 => Ok(number(f.start_line_column(cx).map(|(l, _)| l))),
        3 => match f.eval_origin(cx) {
            Some(s) => Ok(cx.new_string(&s)?.into()),
            None => Ok(Local::undefined()),
        },
        4 => {
            let name = f.file_name(cx);
            file(cx, name)
        }
        5 => Ok(f
            .function_and_this()
            .map_or(Local::undefined(), |(function, _)| function)),
        6 => text(cx, f.function_name()),
        7 => Ok(number(f.line_column(cx).map(|(l, _)| l))),
        8 => {
            let name = f.method_name(cx);
            text(cx, name)
        }
        9 => Ok(number(Some(f.position(cx).unwrap_or(0)))),
        10 => Ok(number(f.promise_index())),
        11 => {
            let name = f.script_name_or_url(cx);
            file(cx, name)
        }
        12 => {
            let hash = f.source(cx).map(|source| {
                let source = crate::module::unwrapped(&source);
                let mut sum = Sha256::new();
                sum.update(source.as_bytes());
                sha256::to_hex(&sum.finish())
            });
            Ok(cx.new_string(&hash.unwrap_or_default())?.into())
        }
        13 => Ok(f
            .function_and_this()
            .map_or(Local::undefined(), |(_, this)| this)),
        14 => text(cx, f.type_name()),
        15 => Ok(Local::boolean(f.is_async())),
        16 => Ok(Local::boolean(f.is_constructor())),
        17 => Ok(Local::boolean(f.is_eval())),
        // V8's own scripts, which no error shows.
        18 => Ok(Local::boolean(false)),
        19 => Ok(Local::boolean(f.is_promise_all())),
        20 => Ok(Local::boolean(f.is_toplevel())),
        _ => {
            let s = f.text(cx);
            Ok(cx.new_string(&s)?.into())
        }
    }
}

/// `Error.prepareStackTrace(error, trace)` of node (`ErrorPrepareStackTrace`), called by a program.
fn prepare_stack_trace<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = record(cx, args.callee())?;
    let f = lib_function(cx, r, "prepare")?;
    cx.call(f, Local::undefined(), &[args.get(0), args.get(1)])
}
