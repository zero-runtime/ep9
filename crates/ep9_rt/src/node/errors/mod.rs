//! The errors that node makes in its JS part: the one table of codes, messages, checks and classes for
//! `ep9_rt`. A port of the parts of node's
//! `lib/internal/errors.js`, `lib/internal/validators.js` and `lib/internal/error_serdes.js` (v24.22.1) that
//! the runtime uses. MIT (THIRD-PARTY-LICENSE, "Node.js").
//!
//! ```text
//!  codes.rs      enum Code: name, class and message of each code
//!  messages.rs   the messages that a function makes: "The "path" argument must be of type string. Received .."
//!  validate.rs   validateString, validateInteger, .. for Rust and for `ep9:errors` / `ep9:uv`
//!  classes.rs    the internal record `ep9:errors`: `new codes.ERR_X(..)`, AbortError, ..
//!  serdes.rs     an uncaught error on its way out of a worker
//!  system.rs     the errors of system calls (the record `ep9:uv`) on the numbers and texts of ../uv.rs
//!  host.rs       those with an address and a port, for node:net and node:dns
//!
//!  coded error e ──► P(code) { get constructor, toString, get [kIsNodeError] } ──► TypeError.prototype
//!    own keys: stack, message, code   the message is a text of the table
//!              stack, code, message   a function makes the message
//! ```
//!
//! | Rule | Why |
//! |---|---|
//! | `P(code)` is made with the first error of the code, once for each realm, and stays in a list at a place that no program reaches | node has one class for each code; Rust keeps no JS value between two calls |
//! | An error of a binding of node has no `P`: [`throw_code`] | C++ makes it: a plain error with a `code` |
//! | No function of this folder has a line in `error.stack` | node's `hideStackFrames` |
//! | A throw of the program (a getter, a trap, `inspect`) goes out in place of the error | node reads the value in the same place |
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unreachable
)]

mod classes;
mod codes;
pub(crate) mod host;
mod messages;
mod serdes;
mod system;
pub(crate) mod validate;

use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, HostKey, HostTable, IntrinsicId, JsArray, JsObject, JsResult,
    JsString, JsSymbol, Local, PropertyDescriptor, Throw, WellKnownSymbol,
};

pub(crate) use classes::make;
pub(crate) use codes::Code;
pub(crate) use messages::{Text, Word};
pub(crate) use serdes::make_serdes;
#[cfg(not(windows))]
pub(crate) use system::throw_credential_error;
pub(crate) use system::{
    errno_prototype, make_system, throw_errno_exception, throw_not_built, throw_system_error,
    throw_system_error_of, throw_unknown_signal, throw_uv_exception, uv_exception_on,
};

/// Throws an error of `kind` with `message` and a `code` property: the form of an error that a binding of
/// node makes. The property is defined. Not as in node, whose C++ assigns it: a setter for `code` that a
/// program puts on a prototype of errors runs there, and not here.
pub(crate) fn throw_code(cx: &mut Cx<'_>, kind: ErrorKind, message: &str, code: &str) -> Throw {
    let t = cx.throw_error(kind, message);
    let e = match cx.catch_exception(t) {
        Ok(e) => e,
        // A termination: it cannot be caught; it goes on.
        Err(t) => return t,
    };
    if let Some(o) = e.as_object()
        && let Ok(c) = cx.new_string(code)
    {
        let _ = cx.create_data_property_or_throw(o, "code", c);
    }
    cx.throw(e)
}

/// Throws an error that node makes in its JS part: the code is in the head of the stack and in `toString`,
/// `TypeError [ERR_X]: message`. (An error of a node binding has the plain head: [`throw_code`].)
pub(crate) fn coded_error(
    cx: &mut Cx<'_>,
    kind: ErrorKind,
    message: &str,
    code: &'static str,
) -> Throw {
    let mut text = Text::new();
    text.push(message);
    match Code::of(code, kind) {
        Some(code) => throw(cx, code, text),
        // (a test holds that each code of the sources has a row)
        None => throw_code(cx, kind, message, code),
    }
}

/// Throws the error of `code` with the message `text`.
pub(crate) fn throw(cx: &mut Cx<'_>, code: Code, text: Text) -> Throw {
    let e = text
        .finish(cx)
        .and_then(|message| new_error(cx, code, message));
    thrown(cx, e)
}

fn thrown<'s>(cx: &mut Cx<'s>, e: JsResult<Local<'s, JsObject>>) -> Throw {
    match e {
        Ok(e) => cx.throw(e),
        Err(t) => t,
    }
}

/// Throws the error of `code` with the message of the table: each `%s` is the next one of `words`.
pub(crate) fn throw_with(cx: &mut Cx<'_>, code: Code, words: &[&str]) -> Throw {
    let mut text = Text::new();
    fill(&mut text, code, words);
    throw(cx, code, text)
}

fn fill(text: &mut Text, code: Code, words: &[&str]) {
    let mut words = words.iter();
    for (i, part) in code.text().split("%s").enumerate() {
        if i > 0 {
            text.push(words.next().copied().unwrap_or("%s"));
        }
        text.push(part);
    }
}

/// Throws node's `ERR_INVALID_THIS`: a method of `class` has another receiver.
pub(crate) fn invalid_this(cx: &mut Cx<'_>, class: &str) -> Throw {
    throw_with(cx, Code::InvalidThis, &[class])
}

/// Throws `ERR_INVALID_ARG_TYPE`: `name` must be one of `expected`, and is `v`.
pub(crate) fn invalid_arg_type<'s>(
    cx: &mut Cx<'s>,
    name: &Word<'_>,
    expected: &[Word<'_>],
    v: Local<'s>,
) -> Throw {
    let e = messages::invalid_arg_type(cx, name, expected, v)
        .and_then(|message| new_error(cx, Code::InvalidArgType, message));
    thrown(cx, e)
}

/// Throws `ERR_INVALID_ARG_VALUE`: `name` is `v`, and `reason` says why that is wrong.
pub(crate) fn invalid_arg_value<'s>(
    cx: &mut Cx<'s>,
    name: &Word<'_>,
    v: Local<'s>,
    reason: &Word<'_>,
) -> Throw {
    let e = messages::invalid_arg_value(cx, name, v, reason)
        .and_then(|message| new_error(cx, Code::InvalidArgValue, message));
    thrown(cx, e)
}

/// Throws `ERR_INVALID_ARG_VALUE` as a `RangeError` (`ERR_INVALID_ARG_VALUE.RangeError`).
pub(crate) fn invalid_arg_value_range<'s>(
    cx: &mut Cx<'s>,
    name: &Word<'_>,
    v: Local<'s>,
    reason: &Word<'_>,
) -> Throw {
    let e = messages::invalid_arg_value(cx, name, v, reason)
        .and_then(|message| new_error(cx, Code::InvalidArgValueRange, message));
    thrown(cx, e)
}

/// Throws `ERR_OUT_OF_RANGE`: `name` must be `range`, and is `v`.
pub(crate) fn out_of_range<'s>(
    cx: &mut Cx<'s>,
    name: &Word<'_>,
    range: &str,
    v: Local<'s>,
) -> Throw {
    let e = messages::out_of_range(cx, name, &range.into(), v, false)
        .and_then(|message| new_error(cx, Code::OutOfRange, message));
    thrown(cx, e)
}

/// Throws `ERR_MISSING_ARGS`: the arguments `names` must be specified.
pub(crate) fn missing_args(cx: &mut Cx<'_>, names: &[&str]) -> Throw {
    let groups: Vec<Vec<Word<'_>>> = names.iter().map(|&n| vec![n.into()]).collect();
    let e = messages::missing_args(cx, &groups)
        .and_then(|message| new_error(cx, Code::MissingArgs, message));
    thrown(cx, e)
}

/// Throws `ERR_MISSING_ARGS`: one of the arguments `names` must be specified.
pub(crate) fn missing_any(cx: &mut Cx<'_>, names: &[&str]) -> Throw {
    let group: Vec<Word<'_>> = names.iter().map(|&n| n.into()).collect();
    let e = messages::missing_args(cx, &[group])
        .and_then(|message| new_error(cx, Code::MissingArgs, message));
    thrown(cx, e)
}

/// Throws `ERR_INVALID_RETURN_VALUE`: expected `input` to be returned from `"name"`, got `v`.
pub(crate) fn invalid_return_value<'s>(
    cx: &mut Cx<'s>,
    input: &str,
    name: &str,
    v: Local<'s>,
) -> Throw {
    let mut text = Text::new();
    text.push_all([
        "Expected ",
        input,
        " to be returned from the \"",
        name,
        "\" function but got ",
    ]);
    match messages::push_type(cx, &mut text, v) {
        Ok(()) => {
            text.push(".");
            throw(cx, Code::InvalidReturnValue, text)
        }
        Err(t) => t,
    }
}

/// Throws `ERR_INVALID_RETURN_PROPERTY_VALUE`: expected `input` to be returned for `"prop"` from
/// the `"name"` hook, got `v`.
#[cold]
#[inline(never)]
pub(crate) fn invalid_return_property_value<'s>(
    cx: &mut Cx<'s>,
    input: &str,
    name: &str,
    prop: &str,
    v: Local<'s>,
) -> Throw {
    let mut text = Text::new();
    text.push_all([
        "Expected ",
        input,
        " to be returned for the \"",
        prop,
        "\" from the \"",
        name,
        "\" hook but got ",
    ]);
    match messages::push_type(cx, &mut text, v) {
        Ok(()) => {
            text.push(".");
            throw(cx, Code::InvalidReturnPropertyValue, text)
        }
        Err(t) => t,
    }
}

/// `ERR_INVALID_ARG_TYPE` for the argument `name` that must be a `want`: a type, a class, or words that
/// stand as they are after "of type".
pub(crate) fn arg_type_error<'s>(cx: &mut Cx<'s>, name: &str, want: &str, v: Local<'s>) -> Throw {
    let of = match want.starts_with(|c: char| c.is_ascii_uppercase()) {
        true => "an instance of ",
        false => "of type ",
    };
    let mut text = Text::new();
    text.push_all(["The \"", name, "\" argument must be ", of, want]);
    text.push(". Received ");
    match messages::push_type(cx, &mut text, v) {
        Ok(()) => throw(cx, Code::InvalidArgType, text),
        Err(t) => t,
    }
}

/// node's text of the type of a value that an argument check refused (`determineSpecificType`), for a
/// message that a binding of node makes.
pub(crate) fn received<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> String {
    let mut text = Text::new();
    let text = messages::push_type(cx, &mut text, v)
        .and_then(|()| text.finish(cx))
        .and_then(|text| cx.to_rust_string(text));
    match text {
        Ok(text) => text,
        Err(t) => {
            // (a throw of the program stays in the binding)
            let _ = cx.catch_exception(t);
            "an object".to_owned()
        }
    }
}

/// The string argument `name` (node's check: a string, else `ERR_INVALID_ARG_TYPE`).
pub(crate) fn string_arg<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<String> {
    match v.as_string() {
        Some(s) => cx.to_rust_string(s),
        None => Err(arg_type_error(cx, name, "string", v)),
    }
}

/// The class of `code` on `ep9:errors` / `ep9:uv`: `new codes.ERR_X(..)`.
#[inline(never)]
fn code_class(t: &mut HostTable, code: Code, length: u32, f: HostFn) {
    t.method(code.name(), length, f)
        .named("NodeError")
        .constructs();
}

/// Defines the host functions of `table` on `o`. None of them has a line in a stack trace.
fn define_functions<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    table: &[(&str, u32, HostFn)],
) -> JsResult<()> {
    for (name, length, f) in table {
        let f = cx.new_builtin_closure(*f, name, *length, Local::undefined());
        define(cx, o, name, f.into())?;
    }
    Ok(())
}

/// CreateDataPropertyOrThrow, and below Get: one copy of the code for this folder, where no path is hot.
#[inline(never)]
fn define<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>, key: &str, v: Local<'s>) -> JsResult<()> {
    cx.create_data_property_or_throw(o, key, v)
}

#[inline(never)]
fn read<'s>(cx: &mut Cx<'s>, v: Local<'s>, key: &str) -> JsResult<Local<'s>> {
    cx.get_v(v, key)
}

// ---- the error object -------------------------------------------------------------------------------

/// The error of `code` with `message`. No JS runs. All functions that run have their line in the stack.
pub(crate) fn new_error<'s>(
    cx: &mut Cx<'s>,
    code: Code,
    message: Local<'s, JsString>,
) -> JsResult<Local<'s, JsObject>> {
    let (proto, name) = prototype(cx, code)?;
    // (a constructor of the runtime can run: it has its line)
    if code.text().is_empty() {
        let e = cx.new_thrown_error(proto, None);
        set_code(cx, e, name)?;
        set_message(cx, e, message)?;
        return Ok(e);
    }
    let e = cx.new_thrown_error(proto, Some(message));
    set_code(cx, e, name)?;
    Ok(e)
}

/// `new ERR_TEST_FAILURE(error, failureType)` of `node:test`; `message` is the text of `error`.
pub(crate) fn test_failure<'s>(
    cx: &mut Cx<'s>,
    message: Local<'s, JsString>,
    why: Local<'s>,
    error: Local<'s>,
) -> JsResult<Local<'s>> {
    let e = new_error(cx, Code::TestFailure, message)?;
    define(cx, e, "failureType", why)?;
    define(cx, e, "cause", error)?;
    Ok(e.into())
}

/// The own `code`, and the mark for the head of the stack: `TypeError [ERR_X]: message`.
fn set_code<'s>(cx: &mut Cx<'s>, e: Local<'s, JsObject>, code: Local<'s>) -> JsResult<()> {
    define(cx, e, "code", code)?;
    cx.set_error_note(e, Local::boolean(true));
    Ok(())
}

fn set_message<'s>(
    cx: &mut Cx<'s>,
    e: Local<'s, JsObject>,
    message: impl Into<Local<'s>>,
) -> JsResult<()> {
    let hidden = PropertyDescriptor::data(message.into(), true, false, true);
    cx.define_property_or_throw(e, "message", hidden)
}

// ---- the prototypes ---------------------------------------------------------------------------------

/// The place of the list of a realm: an object that each realm has and that no JS code gets (ECMA-262
/// 27.1.6.2), as for `K` of `keep.rs`, which has another symbol.
const HIDDEN: IntrinsicId = IntrinsicId::AsyncFromSyncIteratorPrototype;
const HIDDEN_KEY: WellKnownSymbol = WellKnownSymbol::SPECIES;

/// The items of the list behind the prototypes of the codes.
#[derive(Clone, Copy)]
enum Item {
    /// The symbol `kIsNodeError`.
    IsNodeError = 0,
    /// node's class `SystemError` and its subclasses of 2 codes (`system.rs`).
    System,
    SystemError,
    TtyInitFailed,
    SocketBufferSize,
    /// The prototype of an `ErrnoException`.
    Errno,
    /// The prototype of a `NodeAggregateError` (`host.rs`).
    Aggregate,
}

const ITEMS: usize = Code::COUNT + Item::Aggregate as usize + 1;

impl Item {
    fn index(self) -> u64 {
        (Code::COUNT + self as usize) as u64
    }
}

/// The list of the current realm: the record of [`new_prototype`] or undefined for each code, then the
/// [`Item`]s.
fn list<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsArray>> {
    let hidden = cx.intrinsic(HIDDEN);
    let key = cx.well_known_symbol(HIDDEN_KEY);
    // (the own property: a program can put this symbol on `Object.prototype` before the first error)
    let own = cx.get_own_property(hidden, key)?.and_then(|d| d.value);
    if let Some(list) = own.and_then(|list| list.as_array()) {
        return Ok(list);
    }
    let list = cx.new_record(&[Local::undefined(); ITEMS]);
    let name = cx.new_string("kIsNodeError")?;
    let symbol = cx.new_symbol(name)?;
    put(cx, list, Item::IsNodeError.index(), symbol.into())?;
    let fixed = PropertyDescriptor::data(list.into(), false, false, false);
    cx.define_property_or_throw(hidden, key, fixed)?;
    Ok(list)
}

fn put<'s>(cx: &mut Cx<'s>, list: Local<'s, JsArray>, i: u64, v: Local<'s>) -> JsResult<()> {
    if cx.set_dense_item(list, i, v) {
        return Ok(());
    }
    cx.create_data_property_index_or_throw(list, i, v)
}

/// An [`Item`] that is an object: made at the first use.
fn kept_item<'s>(
    cx: &mut Cx<'s>,
    item: Item,
    make: impl FnOnce(&mut Cx<'s>) -> JsResult<Local<'s, JsObject>>,
) -> JsResult<Local<'s, JsObject>> {
    let list = list(cx)?;
    let at = cx.dense_element(list, item.index());
    if let Some(o) = at.and_then(|o| o.as_object()) {
        return Ok(o);
    }
    let o = make(cx)?;
    put(cx, list, item.index(), o.into())?;
    Ok(o)
}

/// The symbol `kIsNodeError` of the current realm.
pub(super) fn is_node_error_symbol<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsSymbol>> {
    let list = list(cx)?;
    let symbol = cx.dense_element(list, Item::IsNodeError.index());
    match symbol.and_then(|symbol| symbol.as_symbol()) {
        Some(symbol) => Ok(symbol),
        None => Err(cx.throw_type_error("ep9_rt: the list of the errors has no symbol")),
    }
}

/// `P(code)`, the prototype object of the errors of `code`, and the string of the code.
fn prototype<'s>(cx: &mut Cx<'s>, code: Code) -> JsResult<(Local<'s, JsObject>, Local<'s>)> {
    let list = list(cx)?;
    let i = code as u64;
    let (p, record) = match cx.dense_element(list, i).and_then(|r| r.as_array()) {
        Some(record) => (cx.dense_element(record, 3), record),
        None => {
            let record = new_prototype(cx, code.kind(), code.name())?;
            put(cx, list, i, record.into())?;
            (cx.dense_element(record, 3), record)
        }
    };
    let name = cx.dense_element(record, 0);
    match (p.and_then(|p| p.as_object()), name) {
        (Some(p), Some(name)) => Ok((p, name)),
        _ => Err(cx.throw_type_error("ep9_rt: a code with no prototype")),
    }
}

/// The record of the code `name` of the class `kind`: the string of the code, the class above, the symbol
/// `kIsNodeError`, and a new prototype object for its errors.
fn new_prototype<'s>(cx: &mut Cx<'s>, kind: ErrorKind, name: &str) -> JsResult<Local<'s, JsArray>> {
    let symbol = is_node_error_symbol(cx)?;
    let (above, class) = intrinsics(kind);
    let (above, class) = (cx.intrinsic(above), cx.intrinsic(class));
    let proto = cx.new_object_with_proto(above);
    let name = cx.key(name).value();
    let data = cx.new_record(&[name, class.into(), symbol.into(), proto.into()]);
    cx.define_host_members(proto, coded_members, data)?;
    Ok(data)
}

/// The prototype and the class of the errors of `kind`.
#[inline(never)]
fn intrinsics(kind: ErrorKind) -> (IntrinsicId, IntrinsicId) {
    use IntrinsicId as Id;
    match kind {
        ErrorKind::Error => (Id::ErrorPrototype, Id::Error),
        ErrorKind::TypeError => (Id::TypeErrorPrototype, Id::TypeError),
        ErrorKind::RangeError => (Id::RangeErrorPrototype, Id::RangeError),
        ErrorKind::ReferenceError => (Id::ReferenceErrorPrototype, Id::ReferenceError),
        ErrorKind::SyntaxError => (Id::SyntaxErrorPrototype, Id::SyntaxError),
        ErrorKind::EvalError => (Id::EvalErrorPrototype, Id::EvalError),
        ErrorKind::UriError => (Id::UriErrorPrototype, Id::UriError),
    }
}

/// The class `NodeError` of a code. The items of `data`: those of [`new_prototype`].
fn coded_members(t: &mut HostTable) {
    t.file("node:internal/errors");
    t.getter("constructor", class_above);
    t.getter(HostKey::Item(2), is_node_error)
        .named("get [kIsNodeError]");
    t.method("toString", 0, coded_text);
}

/// Item `i` of the record of the function that runs.
fn data_item<'s>(cx: &Cx<'s>, args: &Args<'s>, i: u64) -> Local<'s> {
    let data = cx.closure_data(args.callee()).as_array();
    let item = data.and_then(|data| cx.dense_element(data, i));
    item.unwrap_or(Local::undefined())
}

fn class_above<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(data_item(cx, &args, 1))
}

fn is_node_error<'s>(
    _cx: &mut Cx<'s>,
    _this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(Local::boolean(true))
}

/// `toString() { return `${this.name} [${code}]: ${this.message}`; }`
fn coded_text<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let code = data_item(cx, &args, 0);
    let mut text = Text::new();
    let name = read(cx, this, "name")?;
    text.push_value(cx, name)?;
    text.push(" [");
    text.push_value(cx, code)?;
    text.push("]: ");
    let message = read(cx, this, "message")?;
    text.push_value(cx, message)?;
    Ok(text.finish(cx)?.into())
}
