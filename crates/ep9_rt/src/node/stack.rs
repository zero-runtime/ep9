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
//!        │                    2  prepareStackTrace of %Error% of the main realm         ┘ [`sites`]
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
//! own set (`vm/context.rs`) with no `prepareStackTrace`, as in node.
//!
//! A CallSite object has 2 private fields: the frames of its error, which no program sees, and its place in
//! them. The class `CallSite` of a realm is made with its first CallSite.
//!
//! [`prepare_stack_trace`] is a port of node's `defaultPrepareStackTrace` (`lib/internal/errors.js`, v24.22.1).
//! MIT (THIRD-PARTY-LICENSE, "Node.js").
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::Cell;
use std::rc::Rc;

use ep9_bytecode::sha256::{self, Sha256};
use ep9_vm::{
    Args, Cx, ErrorKind, HostTable, IntrinsicId, JsArray, JsFunction, JsKey, JsObject, JsResult,
    JsStr, JsString, Local, PropAttrs, PropertyDescriptor, StackHooks, WellKnownSymbol,
};

use super::errors;
use super::source_map::cache;
use crate::keep;
use crate::state::Shared;

/// V8's first value of `Error.stackTraceLimit`.
const LIMIT: i32 = 10;

/// The keys of the record of a realm: the main realm's %Error%, node's default function, the shared private names
/// of CallSite's fields, and what is made at its first use: a CallSite of no frame, the model of the others. The
/// main realm has `Array.prototype.join` too, as it was before any program.
const MAIN: &str = "main";
const DEFAULT: &str = "default";
const FRAMES_KEY: &str = "frames";
const PLACE_KEY: &str = "place";
const SITE: &str = "site";
const JOIN: &str = "join";

/// Where the main realm keeps its record (ECMA-262 27.1.6.2): no JS code gets it, and `Main::of` finds it even
/// after a program replaces `Error.prepareStackTrace`.
const HIDDEN: IntrinsicId = IntrinsicId::AsyncFromSyncIteratorPrototype;
const HIDDEN_KEY: WellKnownSymbol = WellKnownSymbol::SPLIT;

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
            let arrays = cx.intrinsic(IntrinsicId::ArrayPrototype);
            let join = cx.get(arrays, JOIN)?;
            cx.create_data_property_or_throw(record, JOIN, join)?;
            let frames = cx.new_private_name("#frames");
            let place = cx.new_private_name("#i");
            let hidden = cx.intrinsic(HIDDEN);
            let sym = cx.well_known_symbol(HIDDEN_KEY);
            let fixed = PropertyDescriptor::data(record.into(), false, false, false);
            cx.define_property_or_throw(hidden, sym, fixed)?;
            Main {
                error,
                default: f.into(),
                frames,
                place,
            }
        }
    };
    cx.create_data_property_or_throw(record, MAIN, main.error)?;
    cx.create_data_property_or_throw(record, DEFAULT, main.default)?;
    cx.create_data_property_or_throw(record, FRAMES_KEY, main.frames.value())?;
    cx.create_data_property_or_throw(record, PLACE_KEY, main.place.value())?;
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
    frames: Local<'s, JsKey>,
    place: Local<'s, JsKey>,
}

impl<'s> Main<'s> {
    /// From the main realm, where `cx` is now.
    pub(crate) fn of(cx: &mut Cx<'s>) -> JsResult<Main<'s>> {
        let error = cx.intrinsic(IntrinsicId::Error);
        let hidden = cx.intrinsic(HIDDEN);
        let sym = cx.well_known_symbol(HIDDEN_KEY);
        let own = cx.get_own_property(hidden, sym)?.and_then(|d| d.value);
        let Some(record) = own.and_then(|v| v.as_object()) else {
            return Err(cx.throw_error(ErrorKind::Error, "ep9_rt: the stack API has no record"));
        };
        let default = cx
            .get_own_property(record, DEFAULT)?
            .and_then(|d| d.value)
            .unwrap_or(Local::undefined());
        let key = |cx: &mut Cx<'s>, name: &str| -> JsResult<Local<'s, JsKey>> {
            let v = cx.get_own_property(record, name)?.and_then(|d| d.value);
            match v.and_then(|v| cx.as_key(v)) {
                Some(k) => Ok(k),
                None => Err(cx.throw_error(ErrorKind::Error, "ep9_rt: CallSite has no field key")),
            }
        };
        let frames = key(cx, FRAMES_KEY)?;
        let place = key(cx, PLACE_KEY)?;
        Ok(Main {
            error,
            default,
            frames,
            place,
        })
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
        if let Some(shared) = with_maps() {
            return mapped_text(cx, &shared, holder);
        }
        // (first: a getter of `name` or `message` can read or write this `stack`, and then its frames go)
        let lines = cx.stack_lines(holder);
        let head = if is_coded(cx, holder.into()) {
            coded_head(cx, holder)?
        } else {
            error_string(cx, holder)?
        };
        return with_lines(cx, &lines, head);
    }
    let trace = sites(cx, r, holder)?;
    cx.call(f, error, &[holder.into(), trace.into()])
}

/// The runtime, if its source maps are on.
fn with_maps() -> Option<Rc<Shared>> {
    crate::state::current().filter(|shared| shared.source_maps.is_on())
}

/// The text of `stack` with the places in the sources (`source_map/cache.rs`).
#[cold]
fn mapped_text<'s>(
    cx: &mut Cx<'s>,
    shared: &Shared,
    holder: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    // (the record stays if a getter of `name` or `message` writes this `stack`)
    let frames = cx.stack_frames(holder);
    let head = if is_coded(cx, holder.into()) {
        coded_head(cx, holder)?
    } else {
        error_string(cx, holder)?
    };
    let k = keep::of_global(cx)?;
    let lines = cache::stack_lines(cx, k, shared, frames)?;
    with_lines(cx, &lines, head)
}

/// `ArrayPrototypeMap(trace, ..)` of node's `prepareStackTraceWithSourceMaps`: the lines of `trace`, whose CallSite
/// objects get the places in the sources.
#[cold]
fn mapped_trace<'s>(
    cx: &mut Cx<'s>,
    shared: &Shared,
    record: Local<'s, JsObject>,
    trace: Local<'s>,
    count: u64,
) -> JsResult<Local<'s, JsString>> {
    let k = keep::of_global(cx)?;
    let trace = cx.to_object(trace)?;
    let like = site_model(cx, record)?;
    let names = [0, 1].map(|i| {
        cx.field_key(like, i)
            .map_or(Local::undefined(), |k| k.value())
    });
    let data = cx.new_record(&[like.into(), names[0], names[1]]).into();
    let frame = |cx: &mut Cx<'s>, site: Local<'s>| {
        let [frames, i] = site_fields(cx, site, data)?;
        cx.stack_frame(frames.as_object()?, i.as_number()? as u32)
    };
    let mut last = cache::LastMap::new();
    let mut lines = cx.new_string("")?;
    for i in 0..count {
        cx.poll_interrupt()?;
        let site = cx.get_index(trace, i)?;
        let line = match frame(cx, site) {
            Some(f) => {
                let next = cx.get_index(trace, i + 1)?;
                let caller = frame(cx, next);
                let text = cache::frame_text(cx, k, shared, (&f, caller.as_ref()), &mut last)?;
                cx.new_string(&text)?
            }
            None => cx.to_string(site)?,
        };
        let between = cx.new_string("\n    at ")?;
        lines = cx.string_concat(lines, between)?;
        lines = cx.string_concat(lines, line)?;
    }
    Ok(lines)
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

/// The CallSite objects of the frames of `holder`: a new Array.
fn sites<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s, JsObject>,
    holder: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsArray>> {
    let (frames, count) = cx.stack_frames(holder);
    let like = site_model(cx, record)?;
    let trace = cx.new_array();
    for i in 0..count {
        cx.poll_interrupt()?;
        let place = Local::int32(i as i32);
        let site = match cx.new_object_from(like, &[frames.into(), place]) {
            Some(site) => site,
            None => new_site(cx, like, frames, place)?,
        };
        cx.put_element(trace, i.into(), site.into(), count.into())?;
    }
    Ok(trace)
}

/// [`Cx::new_object_from`] with the steps, for a model that a program changed.
#[cold]
fn new_site<'s>(
    cx: &mut Cx<'s>,
    like: Local<'s, JsObject>,
    frames: Local<'s, JsObject>,
    place: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let keys = [0, 1].map(|i| cx.field_key(like, i));
    let ([Some(of_frames), Some(of_place)], Some(proto)) =
        (keys, cx.get_prototype_of(like)?.as_object())
    else {
        return Err(cx.throw_type_error("ep9_rt: a CallSite with no fields"));
    };
    Ok(cx.new_template(proto, &[(of_frames, frames.into()), (of_place, place)]))
}

/// The model of the CallSite objects of the realm of `record`, which no program gets. A host function runs in
/// its own realm, so the class is one of that realm.
fn site_model<'s>(cx: &mut Cx<'s>, record: Local<'s, JsObject>) -> JsResult<Local<'s, JsObject>> {
    if let Some(like) = cx.get(record, SITE)?.as_object() {
        return Ok(like);
    }
    let key = |cx: &mut Cx<'s>, name: &str| -> JsResult<Local<'s, JsKey>> {
        let v = cx.get(record, name)?;
        match cx.as_key(v) {
            Some(k) => Ok(k),
            None => Err(cx.throw_type_error("ep9_rt: a CallSite with no field key")),
        }
    };
    let names = [key(cx, FRAMES_KEY)?, key(cx, PLACE_KEY)?];
    let none = Local::undefined();
    let data = cx.new_record(&[none; 3]);
    let class = cx.new_host_class(call_site, data, None)?;
    let fixed = PropertyDescriptor {
        writable: Some(false),
        ..PropertyDescriptor::default()
    };
    cx.define_property_or_throw(class, "prototype", fixed)?;
    let Some(proto) = cx.get(class, "prototype")?.as_object() else {
        return Err(cx.throw_type_error("ep9_rt: a class with no prototype"));
    };
    let like = cx.new_template(proto, &names.map(|name| (name, none)));
    let [frames, place] = names;
    for (i, v) in (0..).zip([like.into(), frames.value(), place.value()]) {
        if !cx.set_dense_item(data, i, v) {
            cx.create_data_property_index_or_throw(data, i, v)?;
        }
    }
    cx.create_data_property_or_throw(record, SITE, like)?;
    Ok(like)
}

/// The names of the methods of a CallSite: `WHAT` of [`site_part`] is the place here.
const PARTS: [&str; 22] = [
    "getColumnNumber",
    "getEnclosingColumnNumber",
    "getEnclosingLineNumber",
    "getEvalOrigin",
    "getFileName",
    "getFunction",
    "getFunctionName",
    "getLineNumber",
    "getMethodName",
    "getPosition",
    "getPromiseIndex",
    "getScriptNameOrSourceURL",
    "getScriptHash",
    "getThis",
    "getTypeName",
    "isAsync",
    "isConstructor",
    "isEval",
    "isNative",
    "isPromiseAll",
    "isToplevel",
    "toString",
];

/// The class `CallSite`. Its functions have as data [model, name of the frames, name of the place].
fn call_site(t: &mut HostTable) {
    t.function_class("CallSite", 0, no_call_site);
    macro_rules! parts {
        ($($what:literal)*) => {$(
            // (V8: a program cannot write or delete them)
            t.method(PARTS[$what], 0, site_method::<$what>).attrs(PropAttrs::NONE);
        )*};
    }
    parts!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21);
}

/// `CallSite(..)` and `new CallSite(..)` of a program: V8's `UnsupportedThrower`.
fn no_call_site<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Err(cx.throw_error(ErrorKind::Error, "Not supported"))
}

fn site_method<'s, const WHAT: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    site_part(cx, this, data, WHAT)
}

/// The two fields of a CallSite: `None` for any other value.
fn site_fields<'s>(cx: &Cx<'s>, this: Local<'s>, data: Local<'s>) -> Option<[Local<'s>; 2]> {
    let data = data.as_array()?;
    let like = cx.dense_element(data, 0)?.as_object()?;
    if let (Some(frames), Some(i)) = (cx.field_of(this, like, 0), cx.field_of(this, like, 1)) {
        return Some([frames, i]);
    }
    let key = |i| cx.as_key(cx.dense_element(data, i)?);
    let (frames, i) = (key(1)?, key(2)?);
    Some([cx.private_get(this, frames)?, cx.private_get(this, i)?])
}

/// The error of the method `name` for a receiver that is no CallSite (the texts of V8).
#[cold]
fn no_site<'s>(cx: &mut Cx<'s>, this: Local<'s>, name: &str) -> JsResult<Local<'s>> {
    // (so V8 writes it)
    let name = match name {
        "getScriptNameOrSourceURL" => "getScriptNameOrSourceUrl",
        name => name,
    };
    if this.is_object() && !cx.is_proxy(this) {
        let text = format!("CallSite method {name} expects CallSite as receiver");
        return Err(cx.throw_type_error(&text));
    }
    let shown = shown_value(cx, this)?;
    let text = format!("Method {name} called on incompatible receiver {shown}");
    Err(cx.throw_type_error(&text))
}

/// The text of a value in a message of V8 that runs no code of the program.
fn shown_value<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    if v.is_object() {
        return Ok("[object Object]".to_owned());
    }
    match v.as_symbol() {
        Some(symbol) => {
            let text = cx.descriptive_string(symbol)?;
            cx.to_rust_string(text)
        }
        None => cx.to_rust_string(v),
    }
}

/// Whether `e` is one of node's own errors: its note is true ([`host_mark`]).
fn is_coded<'s>(cx: &Cx<'s>, e: Local<'s>) -> bool {
    cx.error_note(e).as_bool() == Some(true)
}

/// Host helper `mark(e)` on `ep9:errors`: `e` is one of node's own errors, so its text has its `code`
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

/// What the method number `what` of the CallSite `this` gives.
fn site_part<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    data: Local<'s>,
    what: usize,
) -> JsResult<Local<'s>> {
    let Some([frames, i]) = site_fields(cx, this, data) else {
        return no_site(cx, this, PARTS.get(what).copied().unwrap_or_default());
    };
    let number = |n: Option<u32>| n.map_or(Local::null(), |n| Local::number(f64::from(n)));
    let frame = frames
        .as_object()
        .zip(i.as_number())
        .and_then(|(frames, i)| cx.stack_frame(frames, i as u32));
    let Some(f) = frame else {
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
    // The order of [`PARTS`].
    match what {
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

/// `Error.prepareStackTrace(error, trace)` of node (`ErrorPrepareStackTrace`), called by a program:
///
/// ```text
/// const errorString = (kIsNodeError in error) ? `${error.name} [${error.code}]: ${error.message}`
///                                             : ErrorPrototypeToString(error);
/// if (trace.length === 0) return errorString;
/// return `${errorString}\n    at ${ArrayPrototypeJoin(trace, '\n    at ')}`;
/// ```
fn prepare_stack_trace<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = record(cx, args.callee())?;
    let (error, trace) = (args.get(0), args.get(1));
    let Some(e) = error.as_object() else {
        let shown = shown_value(cx, error)?;
        return Err(cx.throw_type_error(&format!(
            "Cannot use 'in' operator to search for 'Symbol(kIsNodeError)' in {shown}"
        )));
    };
    let mark = errors::is_node_error_symbol(cx)?;
    let head = if cx.has_property(e, mark)? || is_coded(cx, error) {
        coded_head(cx, e)?
    } else {
        error_string(cx, e)?
    };
    let length = cx.get_v(trace, "length")?;
    if length.as_number() == Some(0.0) {
        return Ok(head.into());
    }
    if let Some(shared) = with_maps() {
        let count = cx.to_number(length)?.max(0.0) as u64;
        let lines = mapped_trace(cx, &shared, r, trace, count)?;
        return Ok(cx.string_concat(head, lines)?.into());
    }
    let join = cx.get(r, JOIN)?;
    let between = cx.new_string("\n    at ")?;
    let lines = cx.call(join, trace, &[between.into()])?;
    let lines = cx.to_string(lines)?;
    let head = cx.string_concat(head, between)?;
    Ok(cx.string_concat(head, lines)?.into())
}
