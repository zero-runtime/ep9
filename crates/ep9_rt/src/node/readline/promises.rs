// Copyright Joyent, Inc. and other Node contributors. MIT, as at the head of `../readline.rs`.
// Ported for ep9 from Node.js lib/readline/promises.js and lib/internal/readline/promises.js (v24.22.1).

//! `node:readline/promises`: `Interface` whose `question` gives a promise, and the class `Readline`, which collects
//! control sequences and writes them at once.

use ep9_vm::{Args, Cx, HostTable, IntrinsicId, JsKey, JsResult, Local};

use super::super::buffer::check::old_kind;
use super::super::errors::{self, validate};
use super::super::get;
use super::callbacks::{CLEAR_LINE, CLEAR_SCREEN_DOWN, CLEAR_TO_LINE_BEGINNING, CLEAR_TO_LINE_END};
use super::{
    It, M, R, abort_error, call_k, interface, invoke, legacy, on_abort, plus, read, set_fld,
};

fn interface_table(t: &mut HostTable) {
    t.file("node:readline/promises");
    t.class("Interface", 0, construct);
    t.method("question", 1, question);
}

fn readline_table(t: &mut HostTable) {
    t.file("node:internal/readline/promises");
    t.class("Readline", 1, construct_readline);
    t.method("cursorTo", 1, cursor_to);
    t.method("moveCursor", 2, move_cursor);
    t.method("clearLine", 1, clear_line);
    t.method("clearScreenDown", 0, clear_screen_down);
    t.method("commit", 0, commit);
    t.method("rollback", 0, rollback);
}

pub(super) fn make_classes<'s>(cx: &mut Cx<'s>, r: R<'s>) -> JsResult<()> {
    let parent = r.item(cx, It::InterfaceClass).as_function();
    let class = cx.new_host_class(interface_table, r.value(), parent)?;
    r.put(cx, It::PromisesInterface, class)?;
    let class = cx.new_host_class(readline_table, r.value(), None)?;
    r.put(cx, It::ReadlineClass, class)
}

/// The members of `node:readline/promises`.
pub(super) fn exports(t: &mut HostTable) {
    t.file("node:readline/promises");
    t.item("Interface", It::PromisesInterface as u32)
        .enumerable();
    t.item("Readline", It::ReadlineClass as u32).enumerable();
    t.method("createInterface", 4, create_interface_fn)
        .enumerable()
        .constructs();
}

// ---- Interface -----------------------------------------------------------------------------------------------------

old_kind! {
    create_interface_fn => create_interface;
}

fn create_interface<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let class = r.item(cx, It::PromisesInterface);
    interface::new_interface(cx, r, class, std::array::from_fn(|i| args.get(i)))
}

fn construct<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    interface::new_interface(cx, r, nt, std::array::from_fn(|i| args.get(i)))
}

/// `rl.question(query, options = {})`.
fn question<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let class = cx.intrinsic(IntrinsicId::Promise);
    let promise = cx.new_promise_capability(class)?;
    let (resolve, reject) = (promise.resolve, promise.reject);
    if let Err(t) = ask(cx, r, this, [args.get(0), args.get(1)], [resolve, reject]) {
        let e = cx.catch_exception(t)?;
        cx.call(reject, Local::undefined(), &[e])?;
    }
    Ok(promise.promise.into())
}

fn ask<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    [query, options]: [Local<'s>; 2],
    [resolve, reject]: [Local<'s>; 2],
) -> JsResult<()> {
    let mut cb = resolve;
    let signal = match options.is_undefined_or_null() {
        true => Local::undefined(),
        false => read(cx, options, "signal")?,
    };
    if cx.to_boolean(signal) {
        validate::abort_signal(cx, signal, "options.signal".into())?;
        if super::is_true(cx, signal, "aborted")? {
            let e = abort_error(cx, r, None, Some(signal))?;
            cx.call(reject, Local::undefined(), &[e])?;
            return Ok(());
        }
        let stop = r.closure(cx, on_aborted, "onAbort", 0, &[this, reject, signal]);
        let disposable = on_abort(cx, r, signal, stop)?;
        cb = r.closure(cx, legacy::answered, "cb", 1, &[disposable, resolve]);
    }
    set_fld(cx, r, this, It::KQuestionReject, reject)?;
    call_k(cx, r, this, M::Question, &[query, cb]).map(drop)
}

fn on_aborted<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (r, state) = R::bound(cx, &args)?;
    let this = state.item(cx, 1);
    call_k(cx, r, this, M::QuestionCancel, &[])?;
    let (reject, signal) = (state.item(cx, 2), state.item(cx, 3));
    let e = abort_error(cx, r, None, Some(signal))?;
    cx.call(reject, Local::undefined(), &[e])?;
    Ok(Local::undefined())
}

// ---- Readline ------------------------------------------------------------------------------------------------------

/// `new Readline(stream, options)`.
fn construct_readline<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let Some(nt) = nt.as_object() else {
        let text = "Class constructor Readline cannot be invoked without 'new'";
        return Err(cx.throw_type_error(text));
    };
    let this = cx.ordinary_create_from_constructor(nt, IntrinsicId::ObjectPrototype)?;
    let (stream, options) = (args.get(0), args.get(1));
    let k = r.keep(cx)?;
    let streams = get(cx, k, "node:stream")?;
    let writable = invoke(cx, streams, "isWritable", &[stream])?;
    if !cx.to_boolean(writable) {
        return Err(errors::invalid_arg_type(
            cx,
            &"stream".into(),
            &["Writable".into()],
            stream,
        ));
    }
    let mut at_once = Local::boolean(false);
    if !options.is_undefined_or_null() {
        let given = read(cx, options, "autoCommit")?;
        if !given.is_undefined_or_null() {
            validate::boolean(cx, given, "options.autoCommit".into())?;
            at_once = given;
        }
    }
    let empty = cx.new_string("")?.into();
    for (name, v) in [
        (It::PAutoCommit, at_once),
        (It::PStream, stream),
        (It::PTodo, empty),
    ] {
        let name = r.key(cx, name)?;
        cx.private_define(this, name, v);
    }
    Ok(this.into())
}

fn own<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, name: It) -> JsResult<Local<'s>> {
    let key: Local<'s, JsKey> = r.key(cx, name)?;
    let shown = match name {
        It::PStream => "#stream",
        It::PTodo => "#todo",
        _ => "#autoCommit",
    };
    cx.private_get(this, key).ok_or_else(|| {
        cx.throw_type_error(&format!(
            "Cannot read private member {shown} from an object whose class did not declare it"
        ))
    })
}

fn set_todo<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, todo: Local<'s>) -> JsResult<()> {
    let key = r.key(cx, It::PTodo)?;
    cx.private_set(this, key, todo);
    Ok(())
}

/// Writes `data` in the next tick, or keeps it for `commit()`.
fn add<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, data: &str) -> JsResult<Local<'s>> {
    let at_once = own(cx, r, this, It::PAutoCommit)?;
    let data = cx.new_string(data)?.into();
    if cx.to_boolean(at_once) {
        let stream = own(cx, r, this, It::PStream)?;
        let f = r.closure(cx, write_now, "", 0, &[stream, data]);
        let process = r.item(cx, It::Process);
        invoke(cx, process, "nextTick", &[f])?;
    } else {
        let todo = own(cx, r, this, It::PTodo)?;
        let todo = plus(cx, todo, data)?;
        set_todo(cx, r, this, todo.into())?;
    }
    Ok(this)
}

fn write_now<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = R::bound(cx, &args)?;
    let (stream, data) = (state.item(cx, 1), state.item(cx, 2));
    invoke(cx, stream, "write", &[data])
}

/// `validateInteger(v, name)`.
fn integer<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<f64> {
    validate::integer(cx, v, name.into(), validate::SAFE)?;
    cx.to_number(v)
}

fn cursor_to<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let x = integer(cx, args.get(0), "x")? + 1.0;
    let data = match args.get(1).is_undefined_or_null() {
        true => format!("\x1b[{x}G"),
        false => {
            let y = integer(cx, args.get(1), "y")? + 1.0;
            format!("\x1b[{y};{x}H")
        }
    };
    add(cx, r, this, &data)
}

fn move_cursor<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    if !cx.to_boolean(args.get(0)) && !cx.to_boolean(args.get(1)) {
        return Ok(this);
    }
    let dx = integer(cx, args.get(0), "dx")?;
    let dy = integer(cx, args.get(1), "dy")?;
    let mut data = String::new();
    for (n, [back, on]) in [(dx, ['D', 'C']), (dy, ['A', 'B'])] {
        if n != 0.0 {
            let end = if n < 0.0 { back } else { on };
            data.push_str(&format!("\x1b[{}{end}", n.abs()));
        }
    }
    add(cx, r, this, &data)
}

fn clear_line<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    validate::integer(cx, args.get(0), "dir".into(), (-1.0, 1.0))?;
    let dir = cx.to_number(args.get(0))?;
    let data = if dir < 0.0 {
        CLEAR_TO_LINE_BEGINNING
    } else if dir > 0.0 {
        CLEAR_TO_LINE_END
    } else {
        CLEAR_LINE
    };
    add(cx, r, this, data)
}

fn clear_screen_down<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    add(cx, r, this, CLEAR_SCREEN_DOWN)
}

/// Writes all that waits; the promise ends with the write.
fn commit<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let class = cx.intrinsic(IntrinsicId::Promise);
    let promise = cx.new_promise_capability(class)?;
    if let Err(t) = write_all(cx, r, this, promise.resolve) {
        let e = cx.catch_exception(t)?;
        cx.call(promise.reject, Local::undefined(), &[e])?;
    }
    Ok(promise.promise.into())
}

fn write_all<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, resolve: Local<'s>) -> JsResult<()> {
    let stream = own(cx, r, this, It::PStream)?;
    let todo = own(cx, r, this, It::PTodo)?;
    invoke(cx, stream, "write", &[todo, resolve])?;
    let empty = cx.new_string("")?.into();
    set_todo(cx, r, this, empty)
}

fn rollback<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let key = r.key(cx, It::PTodo)?;
    let empty = cx.new_string("")?;
    if !cx.private_set(this, key, empty) {
        return Err(cx.throw_type_error(
            "Cannot write private member #todo to an object whose class did not declare it",
        ));
    }
    Ok(this)
}
