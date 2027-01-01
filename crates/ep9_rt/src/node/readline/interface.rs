// Copyright Joyent, Inc. and other Node contributors. MIT, as at the head of `../readline.rs`.
// Ported for ep9 from Node.js lib/internal/readline/interface.js (v24.22.1).

//! `InterfaceConstructor` and the class `Interface` below the two public ones: the constructor, the lines of an
//! input, `prompt`, `pause`, `resume`, `close`, `write` and the async iterator.

use ep9_vm::{
    Args, Cx, HostFn, HostTable, IntrinsicId, JsResult, JsStr, Local, PropAttrs,
    PropertyDescriptor, WellKnownSymbol,
};

use super::super::buffer::find_byte_fwd;
use super::super::errors::{self, Code, validate};
use super::{
    FILE, It, M, OwnState, R, call_k, dispose_of, edit, emit, fld, history, invoke, invoke_it,
    is_dumb, is_set, is_true, keys, now, on_abort, plus, read, set_fld, symbol_methods, write,
};

/// node's default for `escapeCodeTimeout`: the one of GNU readline.
pub(super) const ESCAPE_CODE_TIMEOUT: i32 = 500;
/// The least `crlfDelay`.
const LEAST_CRLF_DELAY: f64 = 100.0;

fn base_table(t: &mut HostTable) {
    t.file(FILE);
    t.function_class("InterfaceConstructor", 4, construct_base);
}

fn class_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("Interface", 0, construct);
    t.getter("columns", columns);
    t.method("setPrompt", 1, set_prompt);
    t.method("getPrompt", 0, get_prompt);
    t.method("setupHistoryManager", 1, setup_history_manager);
    t.method("prompt", 1, prompt);
    t.method("close", 0, close);
    t.method("pause", 0, pause);
    t.method("resume", 0, resume);
    t.method("write", 2, write_method);
    t.method("clearLine", 0, edit::clear_line_method);
    t.method("getCursorPos", 0, edit::get_cursor_pos);
}

fn class_symbols(t: &mut HostTable) {
    t.file(FILE);
    t.method(WellKnownSymbol::ASYNC_ITERATOR, 0, async_iterator);
    t.method(WellKnownSymbol::DISPOSE, 0, dispose)
        .attrs(PropAttrs::ALL)
        .constructs();
}

/// Makes `InterfaceConstructor` and the class above the public ones.
pub(super) fn make_classes<'s>(cx: &mut Cx<'s>, r: R<'s>) -> JsResult<()> {
    let emitter = r.item(cx, It::Emitter).as_function();
    let base = cx.new_host_class(base_table, r.value(), emitter)?;
    r.put(cx, It::Base, base)?;
    let class = cx.new_host_class(class_table, r.value(), Some(base))?;
    r.put(cx, It::InterfaceClass, class)?;
    let proto = cx.get(class, "prototype")?;
    r.put(cx, It::InterfaceProto, proto)?;
    if let Some(proto) = proto.as_object() {
        cx.define_host_members(proto, symbol_methods, r.value())?;
        cx.define_host_members(proto, class_symbols, r.value())?;
    }
    // Each Interface has 4 accessors as its own properties; the functions are shared.
    let get: [(It, HostFn); 4] = [
        (It::GetHistory, get_history),
        (It::GetIndex, get_index),
        (It::GetSize, get_size),
        (It::GetFlushing, get_flushing),
    ];
    for (at, f) in get {
        let f = cx.new_builtin_closure(f, "get", 0, r.value());
        r.put(cx, at, f)?;
    }
    let set: [(It, HostFn); 2] = [(It::SetHistory, set_history), (It::SetIndex, set_index)];
    for (at, f) in set {
        let f = cx.new_builtin_closure(f, "set", 1, r.value());
        r.put(cx, at, f)?;
    }
    Ok(())
}

// ---- the constructors --------------------------------------------------------------------------------------------

/// `InterfaceConstructor(input, output, completer, terminal)`, also as `super(..)` of a class.
fn construct_base<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let all = std::array::from_fn(|i| args.get(i));
    match nt.as_object() {
        Some(nt) => Ok(new_interface(cx, r, nt.into(), all)?),
        None => {
            init(cx, r, this, all)?;
            Ok(Local::undefined())
        }
    }
}

/// `new Interface(..)` of the class with no name of its own for a program.
fn construct<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    if !nt.is_object() {
        return Err(no_new(cx));
    }
    new_interface(cx, r, nt, std::array::from_fn(|i| args.get(i)))
}

/// The error of a class that is called.
pub(super) fn no_new(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    cx.throw_type_error("Class constructor Interface cannot be invoked without 'new'")
}

/// A new object below `nt.prototype`, with the steps of `InterfaceConstructor`: what the chain of `super(..)` does.
pub(super) fn new_interface<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    nt: Local<'s>,
    args: [Local<'s>; 4],
) -> JsResult<Local<'s>> {
    let Some(nt) = nt.as_object() else {
        return Err(no_new(cx));
    };
    let this = cx.ordinary_create_from_constructor(nt, IntrinsicId::ObjectPrototype)?;
    init(cx, r, this.into(), args)?;
    Ok(this.into())
}

/// The options that an object gives besides the 4 arguments.
struct MoreOptions<'s> {
    crlf_delay: Local<'s>,
    prompt: Local<'s>,
    signal: Local<'s>,
}

/// The steps of `InterfaceConstructor`.
pub(super) fn init<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    args: [Local<'s>; 4],
) -> JsResult<()> {
    let [mut input, mut output, mut completer, mut terminal] = args;
    let none = Local::undefined();
    set_fld(cx, r, this, It::KSawReturnAt, Local::int32(0))?;
    set_fld(cx, r, this, It::NCompletionEnabled, Local::boolean(true))?;
    set_fld(cx, r, this, It::KSawKeyPress, Local::boolean(false))?;
    set_fld(cx, r, this, It::KPreviousKey, Local::null())?;
    let timeout = Local::int32(ESCAPE_CODE_TIMEOUT);
    set_fld(cx, r, this, It::NEscapeTimeout, timeout)?;
    set_fld(cx, r, this, It::NTabSize, Local::int32(8))?;
    let emitter = r.item(cx, It::Emitter);
    cx.call(emitter, this, &[])?;

    let mut options = MoreOptions {
        crlf_delay: none,
        prompt: none,
        signal: none,
    };
    let given = match input.is_undefined_or_null() {
        true => none,
        false => fld(cx, r, input, It::NInput)?,
    };
    let mut history = None;
    if cx.to_boolean(given) {
        output = fld(cx, r, input, It::NOutput)?;
        completer = fld(cx, r, input, It::NCompleter)?;
        terminal = fld(cx, r, input, It::NTerminal)?;
        options.signal = fld(cx, r, input, It::NSignal)?;
        let size = fld(cx, r, input, It::NHistorySize)?;
        let list = fld(cx, r, input, It::NHistory)?;
        let no_duplicates = fld(cx, r, input, It::NNoDuplicates)?;
        history = Some([size, list, no_duplicates]);
        own_options(cx, r, this, input, &mut options)?;
        options.crlf_delay = fld(cx, r, input, It::NCrlfDelay)?;
        input = fld(cx, r, input, It::NInput)?;
    }
    history::setup(cx, r, this, history, input)?;

    if !completer.is_undefined() && !completer.is_callable() {
        let reason = "is invalid".into();
        return Err(errors::invalid_arg_value(
            cx,
            &"completer".into(),
            completer,
            &reason,
        ));
    }
    let has_output = !output.is_undefined_or_null();
    if terminal.is_undefined() && has_output {
        terminal = Local::boolean(is_true(cx, output, "isTTY")?);
    }
    let mut on = cx.to_boolean(terminal);

    let empty = cx.new_string("")?.into();
    set_fld(cx, r, this, It::NLine, empty)?;
    set_fld(cx, r, this, It::KIsMultiline, Local::boolean(false))?;
    set_fld(cx, r, this, It::KSubstringSearch, Local::null())?;
    set_fld(cx, r, this, It::NOutput, output)?;
    set_fld(cx, r, this, It::NInput, input)?;
    let undo = cx.new_array();
    set_fld(cx, r, this, It::KUndoStack, undo)?;
    let redo = cx.new_array();
    set_fld(cx, r, this, It::KRedoStack, redo)?;
    set_fld(cx, r, this, It::KPreviousCursorCols, Local::int32(-1))?;
    let ring = cx.new_array();
    set_fld(cx, r, this, It::KKillRing, ring)?;
    set_fld(cx, r, this, It::KKillRingCursor, Local::int32(0))?;
    let mut delay = LEAST_CRLF_DELAY;
    if cx.to_boolean(options.crlf_delay) {
        let given = cx.to_number(options.crlf_delay)?;
        delay = if given.is_nan() {
            given
        } else {
            delay.max(given)
        };
    }
    set_fld(cx, r, this, It::NCrlfDelay, Local::number(delay))?;
    set_fld(cx, r, this, It::NCompleter, completer)?;
    let prompt = match options.prompt.is_undefined() {
        true => cx.new_string("> ")?.into(),
        false => options.prompt,
    };
    invoke_it(cx, r, this, It::NSetPrompt, &[prompt])?;
    set_fld(cx, r, this, It::NTerminal, Local::boolean(on))?;
    set_fld(cx, r, this, It::KLineObjectStream, none)?;

    // node has one closure for each listener; they share one state here.
    let state = r.state(cx, &[this, input, output, none, none, none, none]);
    let on_error = listener(cx, state, on_error, "onerror", 1);
    state.put(cx, ON_ERROR, on_error);
    add(cx, r, input, It::NError, on_error)?;
    on = is_set(cx, r, this, It::NTerminal)?;
    if on {
        keys::watch(cx, r, input, this)?;
        let on_key = listener(cx, state, on_keypress, "onkeypress", 2);
        state.put(cx, ON_DATA, on_key);
        add(cx, r, input, It::NEventKeypress, on_key)?;
        let on_end = listener(cx, state, on_terminal_end, "ontermend", 0);
        state.put(cx, ON_END, on_end);
        add(cx, r, input, It::NEnd, on_end)?;
        call_k(cx, r, this, M::SetRawMode, &[Local::boolean(true)])?;
        set_fld(cx, r, this, It::NTerminal, Local::boolean(true))?;
        set_fld(cx, r, this, It::NCursor, Local::int32(0))?;
        if has_output {
            let on_resize = listener(cx, state, on_resize, "onresize", 0);
            state.put(cx, ON_RESIZE, on_resize);
            add(cx, r, output, It::NResize, on_resize)?;
        }
    } else {
        let on_data = listener(cx, state, on_data, "ondata", 1);
        state.put(cx, ON_DATA, on_data);
        add(cx, r, input, It::NData, on_data)?;
        let on_end = listener(cx, state, on_end, "onend", 0);
        state.put(cx, ON_END, on_end);
        add(cx, r, input, It::NEnd, on_end)?;
    }
    let on_close = match on {
        true => listener(
            cx,
            state,
            on_self_close::<true>,
            "onSelfCloseWithTerminal",
            0,
        ),
        false => listener(
            cx,
            state,
            on_self_close::<false>,
            "onSelfCloseWithoutTerminal",
            0,
        ),
    };
    let close = r.item(cx, It::NClose);
    invoke_it(cx, r, this, It::NOnce, &[close, on_close])?;
    if !on {
        let decoder = r.item(cx, It::Decoder);
        let utf8 = r.item(cx, It::Utf8);
        let decoder = cx.construct(decoder, &[utf8], decoder)?;
        set_fld(cx, r, this, It::KDecoder, decoder)?;
    }

    let signal = options.signal;
    if cx.to_boolean(signal) {
        let close_it = r.closure(cx, on_aborted, "onAborted", 0, &[this]);
        if is_true(cx, signal, "aborted")? {
            let process = r.item(cx, It::Process);
            invoke(cx, process, "nextTick", &[close_it])?;
        } else {
            let disposable = on_abort(cx, r, signal, close_it)?;
            let dispose = dispose_of(cx, disposable)?;
            invoke_it(cx, r, this, It::NOnce, &[close, dispose])?;
        }
    }
    edit::set_line(cx, r, this, empty)?;
    invoke_it(cx, r, input, It::NResume, &[])?;
    Ok(())
}

/// `tabSize`, `prompt`, `escapeCodeTimeout` and the check of `signal`.
fn own_options<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    from: Local<'s>,
    options: &mut MoreOptions<'s>,
) -> JsResult<()> {
    let tab = fld(cx, r, from, It::NTabSize)?;
    if !tab.is_undefined() {
        let limits = (1.0, validate::UINT32.1);
        validate::integer(cx, tab, "tabSize".into(), limits)?;
        set_fld(cx, r, this, It::NTabSize, tab)?;
    }
    options.prompt = fld(cx, r, from, It::NPrompt)?;
    let timeout = fld(cx, r, from, It::NEscapeTimeout)?;
    if !timeout.is_undefined() {
        if !timeout.as_number().is_some_and(f64::is_finite) {
            let name = "input.escapeCodeTimeout".into();
            let shown = Local::int32(ESCAPE_CODE_TIMEOUT);
            return Err(errors::invalid_arg_value(
                cx,
                &name,
                shown,
                &"is invalid".into(),
            ));
        }
        set_fld(cx, r, this, It::NEscapeTimeout, timeout)?;
    }
    if cx.to_boolean(options.signal) {
        validate::abort_signal(cx, options.signal, "options.signal".into())?;
    }
    Ok(())
}

/// The places in the state of the listeners.
const THIS: usize = 1;
const INPUT: usize = 2;
const OUTPUT: usize = 3;
const ON_ERROR: usize = 4;
const ON_DATA: usize = 5;
const ON_END: usize = 6;
const ON_RESIZE: usize = 7;

fn listener<'s>(
    cx: &mut Cx<'s>,
    state: OwnState<'s>,
    f: HostFn,
    name: &'static str,
    length: u32,
) -> Local<'s> {
    cx.new_builtin_closure(f, name, length, state.0).into()
}

/// `to.on(event, f)`.
fn add<'s>(cx: &mut Cx<'s>, r: R<'s>, to: Local<'s>, event: It, f: Local<'s>) -> JsResult<()> {
    let event = r.item(cx, event);
    invoke_it(cx, r, to, It::NOn, &[event, f]).map(drop)
}

/// The Interface of a listener.
fn owner<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<(R<'s>, OwnState<'s>, Local<'s>)> {
    let (r, state) = R::bound(cx, args)?;
    Ok((r, state, state.item(cx, THIS)))
}

fn on_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (r, _, this) = owner(cx, &args)?;
    emit(cx, r, this, It::NError, &[args.get(0)])?;
    Ok(Local::undefined())
}

fn on_data<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (r, _, this) = owner(cx, &args)?;
    call_k(cx, r, this, M::NormalWrite, &[args.get(0)])?;
    Ok(Local::undefined())
}

/// The last line, if `field` has one, then the end.
fn last_line<'s>(cx: &mut Cx<'s>, args: &Args<'s>, field: It) -> JsResult<Local<'s>> {
    let (r, _, this) = owner(cx, args)?;
    let rest = fld(cx, r, this, field)?;
    if rest.as_string().is_some_and(|s| cx.string_len(s) > 0) {
        emit(cx, r, this, It::NEventLine, &[rest])?;
    }
    invoke_it(cx, r, this, It::NClose, &[])?;
    Ok(Local::undefined())
}

fn on_end<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    last_line(cx, &args, It::KLineBuffer)
}

fn on_terminal_end<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    last_line(cx, &args, It::NLine)
}

fn on_keypress<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (r, _, this) = owner(cx, &args)?;
    let key = args.get(1);
    call_k(cx, r, this, M::TtyWrite, &[args.get(0), key])?;
    if !key.is_undefined_or_null() {
        let sequence = read(cx, key, "sequence")?;
        if cx.to_boolean(sequence) {
            // Half of a pair: the line is written again, so the terminal shows the character.
            let units = super::units(cx, sequence)?;
            let first = char::decode_utf16(units).next();
            if matches!(first, Some(Err(_))) {
                call_k(cx, r, this, M::RefreshLine, &[])?;
            }
        }
    }
    Ok(Local::undefined())
}

fn on_resize<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (r, _, this) = owner(cx, &args)?;
    call_k(cx, r, this, M::RefreshLine, &[])?;
    Ok(Local::undefined())
}

/// Takes the listeners away. With a terminal `ON_DATA` is the one of 'keypress'.
fn on_self_close<'s, const TERMINAL: bool>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = R::bound(cx, &args)?;
    let (input, output) = (state.item(cx, INPUT), state.item(cx, OUTPUT));
    let on_data = state.item(cx, ON_DATA);
    let data = if TERMINAL { "keypress" } else { "data" };
    let resize = state.item(cx, ON_RESIZE);
    for (stream, event, f) in [
        (input, data, on_data),
        (input, "error", state.item(cx, ON_ERROR)),
        (input, "end", state.item(cx, ON_END)),
        (output, "resize", resize),
    ] {
        if !f.is_undefined() {
            let event = cx.key(event).value();
            invoke(cx, stream, "removeListener", &[event, f])?;
        }
    }
    Ok(Local::undefined())
}

fn on_aborted<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (r, _, this) = owner(cx, &args)?;
    invoke_it(cx, r, this, It::NClose, &[])
}

// ---- the history: accessors of each Interface --------------------------------------------------------------------

/// Defines the 4 accessors on `this`.
pub(super) fn define_accessors<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>) -> JsResult<()> {
    let Some(o) = this.as_object() else {
        return Err(cx.throw_type_error("Object.defineProperties called on non-object"));
    };
    for (name, get, set) in [
        ("history", It::GetHistory, Some(It::SetHistory)),
        ("historyIndex", It::GetIndex, Some(It::SetIndex)),
        ("historySize", It::GetSize, None),
        ("isFlushing", It::GetFlushing, None),
    ] {
        let accessor = PropertyDescriptor {
            value: None,
            get: Some(r.item(cx, get)),
            set: Some(set.map_or(Local::undefined(), |set| r.item(cx, set))),
            writable: None,
            enumerable: Some(true),
            configurable: Some(true),
        };
        cx.define_property_or_throw(o, name, accessor)?;
    }
    Ok(())
}

macro_rules! of_manager {
    ($($get:ident $name:literal;)*) => {$(
        fn $get<'s>(
            cx: &mut Cx<'s>,
            this: Local<'s>,
            args: Args<'s>,
            _nt: Local<'s>,
        ) -> JsResult<Local<'s>> {
            let r = R::of(cx, &args)?;
            let manager = fld(cx, r, this, It::NHistoryManager)?;
            read(cx, manager, $name)
        }
    )*};
}

of_manager! {
    get_history "history";
    get_index "index";
    get_size "size";
    get_flushing "isFlushing";
}

fn set_history<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let manager = fld(cx, r, this, It::NHistoryManager)?;
    set_fld(cx, r, manager, It::NHistory, args.get(0))?;
    Ok(args.get(0))
}

fn set_index<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let manager = fld(cx, r, this, It::NHistoryManager)?;
    write(cx, manager, "index", args.get(0))?;
    Ok(args.get(0))
}

pub(super) fn setup_history_manager<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    history::setup_from(cx, r, this, args.get(0))?;
    Ok(Local::undefined())
}

// ---- the public members ------------------------------------------------------------------------------------------

/// `this.output?.columns`, or Infinity.
fn columns<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    let output = fld(cx, r, this, It::NOutput)?;
    if !output.is_undefined_or_null() {
        let n = read(cx, output, "columns")?;
        if cx.to_boolean(n) {
            return read(cx, output, "columns");
        }
    }
    Ok(Local::number(f64::INFINITY))
}

fn set_prompt<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    set_fld(cx, r, this, It::KPrompt, args.get(0))?;
    Ok(Local::undefined())
}

fn get_prompt<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    fld(cx, r, this, It::KPrompt)
}

/// `rl.prompt(preserveCursor)`.
fn prompt<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    if is_set(cx, r, this, It::NPaused)? {
        invoke_it(cx, r, this, It::NResume, &[])?;
    }
    if is_set(cx, r, this, It::NTerminal)? && !is_dumb(cx, r)? {
        if !cx.to_boolean(args.get(0)) {
            set_fld(cx, r, this, It::NCursor, Local::int32(0))?;
        }
        call_k(cx, r, this, M::RefreshLine, &[])?;
    } else {
        let text = fld(cx, r, this, It::KPrompt)?;
        call_k(cx, r, this, M::WriteToOutput, &[text])?;
    }
    Ok(Local::undefined())
}

/// `ERR_USE_AFTER_CLOSE` for a closed Interface.
fn check_open<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>) -> JsResult<()> {
    if is_set(cx, r, this, It::NClosed)? {
        return Err(errors::throw_with(cx, Code::UseAfterClose, &["readline"]));
    }
    Ok(())
}

fn close<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    if is_set(cx, r, this, It::NClosed)? {
        return Ok(Local::undefined());
    }
    invoke_it(cx, r, this, It::NPause, &[])?;
    if is_set(cx, r, this, It::NTerminal)? {
        call_k(cx, r, this, M::SetRawMode, &[Local::boolean(false)])?;
    }
    set_fld(cx, r, this, It::NClosed, Local::boolean(true))?;
    emit(cx, r, this, It::NClose, &[])?;
    Ok(Local::undefined())
}

fn pause<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    check_open(cx, r, this)?;
    if is_set(cx, r, this, It::NPaused)? {
        return Ok(Local::undefined());
    }
    let input = fld(cx, r, this, It::NInput)?;
    invoke_it(cx, r, input, It::NPause, &[])?;
    set_fld(cx, r, this, It::NPaused, Local::boolean(true))?;
    emit(cx, r, this, It::NPause, &[])?;
    Ok(this)
}

fn resume<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    check_open(cx, r, this)?;
    if !is_set(cx, r, this, It::NPaused)? {
        return Ok(Local::undefined());
    }
    let input = fld(cx, r, this, It::NInput)?;
    invoke_it(cx, r, input, It::NResume, &[])?;
    set_fld(cx, r, this, It::NPaused, Local::boolean(false))?;
    emit(cx, r, this, It::NResume, &[])?;
    Ok(this)
}

/// `rl.write(data, key)`.
fn write_method<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    check_open(cx, r, this)?;
    if is_set(cx, r, this, It::NPaused)? {
        invoke_it(cx, r, this, It::NResume, &[])?;
    }
    if is_set(cx, r, this, It::NTerminal)? {
        call_k(cx, r, this, M::TtyWrite, &[args.get(0), args.get(1)])?;
    } else {
        call_k(cx, r, this, M::NormalWrite, &[args.get(0)])?;
    }
    Ok(Local::undefined())
}

/// `rl[Symbol.asyncIterator]()`: the events 'line' as an async iterator, one for each Interface.
fn async_iterator<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    if fld(cx, r, this, It::KLineObjectStream)?.is_undefined() {
        let options = cx.new_object();
        let close = r.item(cx, It::NClose);
        let list = cx.create_array_from_list(&[close])?;
        cx.create_data_property_or_throw(options, "close", list)?;
        cx.create_data_property_or_throw(options, "highWaterMark", Local::int32(1024))?;
        let emitter = r.item(cx, It::Emitter);
        let first = super::super::events::first_param_key(cx, emitter)?;
        cx.create_data_property_or_throw(options, first, Local::boolean(true))?;
        let event = r.item(cx, It::NEventLine);
        let lines = invoke_it(cx, r, emitter, It::NOn, &[this, event, options.into()])?;
        set_fld(cx, r, this, It::KLineObjectStream, lines)?;
    }
    fld(cx, r, this, It::KLineObjectStream)
}

fn dispose<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let r = R::of(cx, &args)?;
    invoke_it(cx, r, this, It::NClose, &[])?;
    Ok(Local::undefined())
}

// ---- the methods with a symbol -----------------------------------------------------------------------------------

pub(super) fn set_raw_mode<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    [mode, _]: [Local<'s>; 2],
) -> JsResult<Local<'s>> {
    let input = fld(cx, r, this, It::NInput)?;
    let was = read(cx, input, "isRaw")?;
    if read(cx, input, "setRawMode")?.is_callable() {
        invoke(cx, input, "setRawMode", &[mode])?;
    }
    Ok(was)
}

/// `this[kQuestion](query, cb)`.
pub(super) fn question<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    [query, cb]: [Local<'s>; 2],
) -> JsResult<Local<'s>> {
    check_open(cx, r, this)?;
    let waits = fld(cx, r, this, It::KQuestionCallback)?;
    if !cx.to_boolean(waits) {
        let old = fld(cx, r, this, It::KPrompt)?;
        set_fld(cx, r, this, It::KOldPrompt, old)?;
        invoke_it(cx, r, this, It::NSetPrompt, &[query])?;
        set_fld(cx, r, this, It::KQuestionCallback, cb)?;
    }
    invoke_it(cx, r, this, It::NPrompt, &[])?;
    Ok(Local::undefined())
}

/// Takes the callback of the question; the prompt is the old one again.
fn end_question<'s>(cx: &mut Cx<'s>, r: R<'s>, this: Local<'s>) -> JsResult<()> {
    set_fld(cx, r, this, It::KQuestionCallback, Local::null())?;
    let old = fld(cx, r, this, It::KOldPrompt)?;
    invoke_it(cx, r, this, It::NSetPrompt, &[old]).map(drop)
}

pub(super) fn question_cancel<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: [Local<'s>; 2],
) -> JsResult<Local<'s>> {
    let waits = fld(cx, r, this, It::KQuestionCallback)?;
    if cx.to_boolean(waits) {
        end_question(cx, r, this)?;
        invoke(cx, this, "clearLine", &[])?;
    }
    Ok(Local::undefined())
}

pub(super) fn on_line<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    [line, _]: [Local<'s>; 2],
) -> JsResult<Local<'s>> {
    let cb = fld(cx, r, this, It::KQuestionCallback)?;
    if cx.to_boolean(cb) {
        end_question(cx, r, this)?;
        cx.call(cb, Local::undefined(), &[line])?;
    } else {
        emit(cx, r, this, It::NEventLine, &[line])?;
    }
    Ok(Local::undefined())
}

pub(super) fn write_to_output<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    [text, _]: [Local<'s>; 2],
) -> JsResult<Local<'s>> {
    validate::string(cx, text, "stringToWrite".into())?;
    let output = fld(cx, r, this, It::NOutput)?;
    if !output.is_undefined_or_null() {
        let f = fld(cx, r, output, It::NWrite)?;
        if !f.is_callable() {
            return Err(cx.throw_type_error("this.output.write is not a function"));
        }
        cx.call(f, output, &[text])?;
    }
    Ok(Local::undefined())
}

pub(super) fn add_history<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    _args: [Local<'s>; 2],
) -> JsResult<Local<'s>> {
    let manager = fld(cx, r, this, It::NHistoryManager)?;
    let many = fld(cx, r, this, It::KIsMultiline)?;
    let failed = fld(cx, r, this, It::KLastCommandErrored)?;
    invoke(cx, manager, "addHistory", &[many, failed])
}

// ---- the lines of an input that is no terminal --------------------------------------------------------------------

/// The ends of the lines in a text: `\r?\n`, `\r` with no `\n` behind it, U+2028 and U+2029. Each is (start, end).
struct Ends(Vec<(u32, u32)>);

impl Ends {
    fn of(text: JsStr<'_>) -> Ends {
        let mut ends = Vec::new();
        match text {
            JsStr::Latin1(bytes) if find_byte_fwd(bytes, b'\r').is_none() => {
                let mut at = 0;
                while let Some(i) = bytes.get(at..).and_then(|rest| find_byte_fwd(rest, b'\n')) {
                    ends.push(((at + i) as u32, (at + i + 1) as u32));
                    at += i + 1;
                }
            }
            JsStr::Latin1(bytes) => all_ends(bytes.iter().map(|&b| u16::from(b)), &mut ends),
            JsStr::Utf16(units) => all_ends(units.iter().copied(), &mut ends),
        }
        Ends(ends)
    }
}

/// Appends the ends of the lines in `units`.
pub(super) fn all_ends(units: impl Iterator<Item = u16>, ends: &mut Vec<(u32, u32)>) {
    let mut after_return = false;
    for (i, unit) in (0u32..).zip(units) {
        match (unit, ends.last_mut()) {
            (0x0a, Some(last)) if after_return => last.1 = i + 1,
            (0x0a | 0x0d | 0x2028 | 0x2029, _) => ends.push((i, i + 1)),
            _ => {}
        }
        after_return = unit == 0x0d;
    }
}

/// `this[kNormalWrite](b)`: the lines of the text so far go out; what is behind the last end waits.
pub(super) fn normal_write<'s>(
    cx: &mut Cx<'s>,
    r: R<'s>,
    this: Local<'s>,
    [b, _]: [Local<'s>; 2],
) -> JsResult<Local<'s>> {
    let none = Local::undefined();
    if b.is_undefined() {
        return Ok(none);
    }
    let decoder = fld(cx, r, this, It::KDecoder)?;
    let f = fld(cx, r, decoder, It::NWrite)?;
    if !f.is_callable() {
        return Err(cx.throw_type_error("this[kDecoder].write is not a function"));
    }
    let mut string = cx.call(f, decoder, &[b])?;
    let saw = fld(cx, r, this, It::KSawReturnAt)?;
    if cx.to_boolean(saw) {
        let (saw, delay) = (cx.to_number(saw)?, fld(cx, r, this, It::NCrlfDelay)?);
        if now() - saw <= cx.to_number(delay)? {
            let s = cx.to_string(string)?;
            let flat = cx.flatten(s)?;
            let first = match cx.json_units(flat) {
                JsStr::Latin1(b) => b.first().copied().map(u16::from),
                JsStr::Utf16(u) => u.first().copied(),
            };
            if first == Some(0x0a) {
                let n = cx.string_len(s);
                string = cx.substring(s, 1, n)?.into();
            }
            set_fld(cx, r, this, It::KSawReturnAt, Local::int32(0))?;
        }
    }
    if !cx.to_boolean(string) {
        return Ok(none);
    }
    let s = cx.to_string(string)?;
    let flat = cx.flatten(s)?;
    let ends = Ends::of(cx.json_units(flat)).0;
    let n = cx.string_len(s);
    let rest = fld(cx, r, this, It::KLineBuffer)?;
    let has_rest = cx.to_boolean(rest);
    let (Some(&(first_end, _)), Some(&(_, last))) = (ends.first(), ends.last()) else {
        // No end of a line this time.
        let more = match has_rest {
            true => plus(cx, rest, s.into())?,
            false => s,
        };
        set_fld(cx, r, this, It::KLineBuffer, more)?;
        return Ok(none);
    };
    let by_return = last as usize == n
        && match cx.json_units(flat) {
            JsStr::Latin1(b) => b.last() == Some(&b'\r'),
            JsStr::Utf16(u) => u.last() == Some(&0x0d),
        };
    let saw = if by_return { now() } else { 0.0 };
    set_fld(cx, r, this, It::KSawReturnAt, Local::number(saw))?;
    let mut line = cx.substring(s, 0, first_end as usize)?;
    if has_rest {
        line = plus(cx, rest, line.into())?;
    }
    let behind = cx.substring(s, last as usize, n)?;
    set_fld(cx, r, this, It::KLineBuffer, behind)?;
    call_k(cx, r, this, M::OnLine, &[line.into()])?;
    for (from, to) in ends.iter().zip(ends.iter().skip(1)) {
        cx.poll_interrupt()?;
        let line = cx.substring(s, from.1 as usize, to.0 as usize)?;
        call_k(cx, r, this, M::OnLine, &[line.into()])?;
    }
    Ok(none)
}
