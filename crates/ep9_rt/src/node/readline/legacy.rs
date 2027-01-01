// Copyright Joyent, Inc. and other Node contributors. MIT, as at the head of `../readline.rs`.
// Ported for ep9 from Node.js lib/readline.js (v24.22.1).

//! `Interface` and `createInterface` of `node:readline`: `question` and the completer have callbacks, and the
//! methods and the state have names with `_`.

use ep9_vm::{
    Args, Cx, HostFn, HostKey, HostTable, IntrinsicId, JsKey, JsObject, JsResult, Local,
    PropertyDescriptor,
};

use super::super::buffer::check::old_kind;
use super::super::errors::validate;
use super::{
    It, LEGACY, M, NAMES_AT, R, SYMBOLS_AT, abort_error, call_k, dispose_of, edit, emit_name, fld,
    interface, invoke, is_dumb, is_true, length_of, now, on_abort, plus, read, set_fld, write,
};

fn table(t: &mut HostTable) {
    t.file("node:readline");
    t.function_class("Interface", 4, construct);
    t.method("question", 3, question).enumerable().constructs();
}

/// The member of `question` for `util.promisify`.
fn promised(t: &mut HostTable) {
    t.file("node:readline");
    let custom = HostKey::For("nodejs.util.promisify.custom");
    t.method(custom, 2, question_promise)
        .named("question")
        .enumerable()
        .constructs();
}

fn own_tab_complete(t: &mut HostTable) {
    t.file("node:readline");
    t.method("_tabComplete", 1, tab_complete)
        .named("")
        .enumerable()
        .constructs();
}

/// The state that has a name too.
const STATE: [(&str, It); 8] = [
    ("_decoder", It::KDecoder),
    ("_line_buffer", It::KLineBuffer),
    ("_oldPrompt", It::KOldPrompt),
    ("_previousKey", It::KPreviousKey),
    ("_prompt", It::KPrompt),
    ("_questionCallback", It::KQuestionCallback),
    ("_sawKeyPress", It::KSawKeyPress),
    ("_sawReturnAt", It::KSawReturnAt),
];

/// The functions that get and set `STATE[I]`.
fn state_get<'s, const I: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    match STATE.get(I) {
        Some(&(_, field)) => fld(cx, r, this, field),
        None => Ok(Local::undefined()),
    }
}

fn state_set<'s, const I: usize>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    if let Some(&(_, field)) = STATE.get(I) {
        set_fld(cx, r, this, field, args.get(0))?;
    }
    Ok(Local::undefined())
}

macro_rules! state_functions {
    ($($i:literal)*) => { [$((state_get::<$i> as HostFn, state_set::<$i> as HostFn)),*] };
}

/// `get [kX]() { return this._x; }`: item 1 of the state is the name.
fn get_by_name<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = R::bound(cx, &args)?;
    let key = state.item(cx, 1);
    match cx.as_key(key) {
        Some(key) => cx.read_prop(this, key),
        None => Ok(Local::undefined()),
    }
}

/// `Object.defineProperty(o, key, { get, set })`.
fn define_accessor<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    key: Local<'s, JsKey>,
    get: Local<'s>,
    set: Option<Local<'s>>,
) -> JsResult<()> {
    let accessor = PropertyDescriptor {
        value: None,
        get: Some(get),
        set,
        writable: None,
        enumerable: None,
        configurable: None,
    };
    cx.define_property_or_throw(o, key, accessor)
}

pub(super) fn make_class<'s>(cx: &mut Cx<'s>, r: R<'s>) -> JsResult<()> {
    let parent = r.item(cx, It::InterfaceClass).as_function();
    let class = cx.new_host_class(table, r.value(), parent)?;
    r.put(cx, It::Legacy, class)?;
    let Some(proto) = cx.get(class, "prototype")?.as_object() else {
        return Ok(());
    };
    r.put(cx, It::LegacyProto, proto)?;
    if let Some(question) = cx.get(proto, "question")?.as_object() {
        cx.define_host_members(question, promised, r.value())?;
    }
    for i in 0..LEGACY {
        let name = r.at(cx, NAMES_AT + i);
        let key = r.key_at(cx, SYMBOLS_AT + i)?;
        let get = r.closure(cx, get_by_name, "get", 0, &[name]);
        define_accessor(cx, proto, key, get, None)?;
    }
    let functions = state_functions!(0 1 2 3 4 5 6 7);
    for ((name, _), (get, set)) in STATE.into_iter().zip(functions) {
        let key = cx.key(name);
        let get = cx.new_builtin_closure(get, "get", 0, r.value()).into();
        let set = cx.new_builtin_closure(set, "set", 1, r.value()).into();
        define_accessor(cx, proto, key, get, Some(set))?;
    }
    // The methods with a name are those with a symbol of the class above, but for `_tabComplete`.
    let above = r.item(cx, It::InterfaceProto);
    for i in 0..LEGACY {
        if i == M::MoveCursor as usize {
            let f = read(cx, above, "getCursorPos")?;
            write(cx, proto.into(), "_getCursorPos", f)?;
        }
        if i == M::TabComplete as usize {
            cx.define_host_members(proto, own_tab_complete, r.value())?;
            continue;
        }
        let key = r.key_at(cx, SYMBOLS_AT + i)?;
        let f = cx.read_prop(above, key)?;
        let name = r.key_at(cx, NAMES_AT + i)?;
        cx.write_prop(proto.into(), name, f)?;
    }
    Ok(())
}

// ---- the constructor -----------------------------------------------------------------------------------------------

old_kind! {
    create_interface_fn => create_interface;
}

/// `createInterface(input, output, completer, terminal)`.
fn create_interface<'s>(cx: &mut Cx<'s>, _this: Local<'s>, args: Args<'s>) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let class = r.item(cx, It::Legacy);
    new_interface(cx, r, class, std::array::from_fn(|i| args.get(i)))
}

/// `Interface(..)`: with `new`, without it, and on an object of a subclass in the old form.
fn construct<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let all = std::array::from_fn(|i| args.get(i));
    if nt.is_object() {
        return new_interface(cx, r, nt, all);
    }
    let class = r.item(cx, It::Legacy);
    if !cx.instance_of(this, class)? {
        return new_interface(cx, r, class, all);
    }
    init(cx, r, this, all)?;
    Ok(Local::undefined())
}

fn new_interface<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    nt: Local<'s>,
    args: [Local<'s>; 4],
) -> JsResult<Local<'s>> {
    let Some(nt) = nt.as_object() else {
        return Err(interface::no_new(cx));
    };
    let this = cx.ordinary_create_from_constructor(nt, IntrinsicId::ObjectPrototype)?;
    init(cx, r, this.into(), args)?;
    Ok(this.into())
}

fn init<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>, mut args: [Local<'s>; 4]) -> JsResult<()> {
    let [input, _, completer, _] = args;
    let given = match input.is_undefined_or_null() {
        true => Local::undefined(),
        false => read(cx, input, "input")?,
    };
    let mut own = Local::undefined();
    if cx.to_boolean(given) {
        own = read(cx, input, "completer")?;
    }
    if own.is_callable() && length_of(cx, own)? != 2.0 {
        // (as in node the object of the program changes)
        let f = r.closure(cx, complete_with, "", 2, &[own]);
        write(cx, input, "completer", f)?;
    } else if completer.is_callable() && length_of(cx, completer)? != 2.0 {
        args[2] = r.closure(cx, complete_with, "completer", 2, &[completer]);
    }
    interface::init(cx, r, this, args)?;
    if is_true(cx, this, "terminal")? && is_dumb(cx, r)? {
        let f = r.closure(cx, tty_write_dumb, "bound _ttyWriteDumb", 2, &[this]);
        write(cx, this, "_ttyWrite", f)?;
    }
    Ok(())
}

/// `(v, cb) => cb(null, completer(v))`.
fn complete_with<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = R::bound(cx, &args)?;
    let completer = state.item(cx, 1);
    let cb = args.get(1);
    let value = cx.call(completer, Local::undefined(), &[args.get(0)])?;
    if !cb.is_callable() {
        return Err(cx.throw_type_error("cb is not a function"));
    }
    cx.call(cb, Local::undefined(), &[Local::null(), value])
}

/// `rl._tabComplete(lastKeypressWasTab)`: the completer has a callback.
fn tab_complete<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    invoke(cx, this, "pause", &[])?;
    let text = edit::text_to_complete(cx, r, this)?;
    let cb = r.closure(cx, completed, "", 2, &[this, args.get(0)]);
    invoke(cx, this, "completer", &[text, cb])?;
    Ok(Local::undefined())
}

fn completed<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (r, state) = R::bound(cx, &args)?;
    let (this, was_tab) = (state.item(cx, 1), state.item(cx, 2));
    invoke(cx, this, "resume", &[])?;
    if cx.to_boolean(args.get(0)) {
        edit::completion_error(cx, r, this, args.get(0))?;
    } else {
        call_k(cx, r, this, M::TabCompleter, &[was_tab, args.get(1)])?;
    }
    Ok(Local::undefined())
}

// ---- question ------------------------------------------------------------------------------------------------------

/// The options of a question, if there are any, and their `signal`.
fn signal_of<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<Local<'s>> {
    match options.is_object() && !options.is_callable() {
        true => read(cx, options, "signal"),
        false => Ok(Local::undefined()),
    }
}

/// `rl.question(query, options, cb)`.
fn question<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let done = Local::undefined();
    let options = args.get(1);
    let mut cb = match options.is_callable() {
        true => options,
        false => args.get(2),
    };
    let signal = signal_of(cx, options)?;
    if cx.to_boolean(signal) {
        validate::abort_signal(cx, signal, "options.signal".into())?;
        if is_true(cx, signal, "aborted")? {
            return Ok(done);
        }
        let cancel = r.closure(cx, on_question_abort, "onAbort", 0, &[this]);
        let disposable = on_abort(cx, r, signal, cancel)?;
        cb = match cb.is_callable() {
            true => r.closure(cx, answered, "cb", 1, &[disposable, cb]),
            false => dispose_of(cx, disposable)?,
        };
    }
    if cb.is_callable() {
        call_k(cx, r, this, M::Question, &[args.get(0), cb])?;
    }
    Ok(done)
}

fn on_question_abort<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (r, state) = R::bound(cx, &args)?;
    let this = state.item(cx, 1);
    call_k(cx, r, this, M::QuestionCancel, &[])?;
    Ok(Local::undefined())
}

/// The answer is here: the signal is not of interest any more, then the callback.
pub(super) fn answered<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = R::bound(cx, &args)?;
    let disposable = state.item(cx, 1);
    let dispose = dispose_of(cx, disposable)?;
    cx.call(dispose, disposable, &[])?;
    let cb = state.item(cx, 2);
    cx.call(cb, Local::undefined(), &[args.get(0)])
}

/// `question[util.promisify.custom](query, options)`.
fn question_promise<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let class = cx.intrinsic(IntrinsicId::Promise);
    let promise = cx.new_promise_capability(class)?;
    let (resolve, reject) = (promise.resolve, promise.reject);
    let signal = signal_of(cx, args.get(1))?;
    let none = Local::undefined();
    if !signal.is_undefined_or_null() && is_true(cx, signal, "aborted")? {
        let e = abort_error(cx, r, None, Some(signal))?;
        cx.call(reject, none, &[e])?;
        return Ok(promise.promise.into());
    }
    let options: Local<'s> = match args.get(1).is_object() && !args.get(1).is_callable() {
        true => args.get(1),
        false => cx.new_object_with_proto(Local::null()).into(),
    };
    if let Err(t) = ask(
        cx,
        r,
        this,
        [args.get(0), options, signal],
        [resolve, reject],
    ) {
        let e = cx.catch_exception(t)?;
        cx.call(reject, none, &[e])?;
    }
    Ok(promise.promise.into())
}

fn ask<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    [query, options, signal]: [Local<'s>; 3],
    [resolve, reject]: [Local<'s>; 2],
) -> JsResult<()> {
    let mut cb = resolve;
    if cx.to_boolean(signal) {
        let stop = r.closure(cx, on_promise_abort, "onAbort", 0, &[reject, signal]);
        let disposable = on_abort(cx, r, signal, stop)?;
        cb = r.closure(cx, answered, "cb", 1, &[disposable, resolve]);
    }
    invoke(cx, this, "question", &[query, options, cb]).map(drop)
}

fn on_promise_abort<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (r, state) = R::bound(cx, &args)?;
    let (reject, signal) = (state.item(cx, 1), state.item(cx, 2));
    let e = abort_error(cx, r, None, Some(signal))?;
    cx.call(reject, Local::undefined(), &[e])?;
    Ok(Local::undefined())
}

// ---- a terminal that knows nothing ----------------------------------------------------------------------------------

/// `_ttyWriteDumb`, for `TERM=dumb`: the text goes out as it comes, with no edit of the line.
fn tty_write_dumb<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let done = Local::undefined();
    let (r, state) = R::bound(cx, &args)?;
    let this = state.item(cx, 1);
    let (s, key) = (args.get(0), args.get(1));
    let mut name = String::new();
    let mut ctrl = false;
    if cx.to_boolean(key) {
        let given = read(cx, key, "name")?;
        if given.is_string() {
            name = cx.to_rust_string(given)?;
        }
        ctrl = is_true(cx, key, "ctrl")?;
    }
    if name == "escape" {
        return Ok(done);
    }
    let zero = Local::int32(0);
    let saw = fld(cx, r, this, It::KSawReturnAt)?;
    if cx.to_boolean(saw) && name != "enter" {
        set_fld(cx, r, this, It::KSawReturnAt, zero)?;
    }
    match name.as_str() {
        "c" if ctrl => {
            let event = cx.key("SIGINT").value();
            let n = invoke(cx, this, "listenerCount", &[event])?;
            if cx.to_number(n)? > 0.0 {
                emit_name(cx, this, "SIGINT")?;
            } else {
                invoke(cx, this, "close", &[])?;
            }
        }
        "d" if ctrl => {
            invoke(cx, this, "close", &[])?;
        }
        "return" => {
            set_fld(cx, r, this, It::KSawReturnAt, Local::number(now()))?;
            invoke(cx, this, "_line", &[])?;
        }
        "enter" => {
            let saw = cx.to_number(saw)?;
            let delay = fld(cx, r, this, It::NCrlfDelay)?;
            if saw == 0.0 || now() - saw > cx.to_number(delay)? {
                invoke(cx, this, "_line", &[])?;
            }
            set_fld(cx, r, this, It::KSawReturnAt, zero)?;
        }
        _ => {
            if s.is_string() && cx.to_boolean(s) {
                let line = fld(cx, r, this, It::NLine)?;
                let line = plus(cx, line, s)?;
                set_fld(cx, r, this, It::NLine, line)?;
                let cursor = fld(cx, r, this, It::NCursor)?;
                let to = cx.to_number(cursor)? + length_of(cx, s)?;
                set_fld(cx, r, this, It::NCursor, Local::number(to))?;
                invoke(cx, this, "_writeToOutput", &[s])?;
            }
        }
    }
    Ok(done)
}
