//! The record `ep9:errors`: what `n.errors()` gives to the JS files that still run, in the form of node's
//! `require('internal/errors')` and `require('internal/validators')`.
//!
//! ```text
//!  new codes.ERR_INVALID_ARG_TYPE('listener', 'function', v)    the 7 codes with a message made in Rust
//!  const E = makeNodeErrorWithCode(TypeError, 'ERR_X', (a) => `text ${a}`); new E(a)
//!        E is a host class; its record: [code, name, the function of the message, P]
//!  invalidArgType(name, expected, v)    the same error as `new codes.ERR_INVALID_ARG_TYPE(..)`
//! ```

use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, HostTable, IntrinsicId, JsObject, JsResult, JsString, Local,
    PropertyDescriptor,
};

use super::super::{inspect, stack};
use super::messages::{self, Text, Word};
use super::{Code, data_item, define, intrinsics, prototype, set_code, set_message, validate};

/// Makes the record.
pub(crate) fn make<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let record = cx.new_object();
    let codes = cx.new_object();
    cx.define_host_members(codes, code_classes, Local::undefined())?;
    let error = cx.intrinsic(IntrinsicId::Error);
    let error: Local<'s> = error.into();
    let abort = cx.new_host_class(abort_error, Local::undefined(), error.downcast())?;
    let empty = cx.new_object_with_proto(Local::null());
    cx.prevent_extensions(empty)?;
    let enumerable = cx.new_object_with_proto(Local::null());
    let fixed = PropertyDescriptor::data(Local::boolean(true), false, true, false);
    cx.define_property_or_throw(enumerable, "enumerable", fixed)?;
    cx.prevent_extensions(enumerable)?;
    let values: [(&str, Local<'s>); 5] = [
        ("codes", codes.into()),
        ("AbortError", abort.into()),
        ("kEmptyObject", empty.into()),
        ("kEnumerableProperty", enumerable.into()),
        (
            "kValidateObjectAllowObjects",
            Local::int32(validate::ALLOW_OBJECTS),
        ),
    ];
    for (name, v) in values {
        define(cx, record, name, v)?;
    }
    let table: [(&str, u32, HostFn); 6] = [
        ("captureStackTrace", 2, stack::capture_stack_trace),
        ("codedTypeError", 2, coded_type_error),
        ("determineSpecificType", 1, specific_type),
        ("inspectShallow", 1, inspect_shallow),
        ("makeNodeErrorWithCode", 3, make_class),
        ("mark", 1, stack::host_mark),
    ];
    super::define_functions(cx, record, &table)?;
    super::define_functions(cx, record, &MAKERS)?;
    validate::define(cx, record)?;
    Ok(record)
}

/// The functions that give an error of a code, not thrown.
const MAKERS: [(&str, u32, HostFn); 4] = [
    ("invalidArgType", 3, invalid_arg_type),
    ("invalidArgValue", 4, invalid_arg_value),
    ("outOfRange", 4, out_of_range),
    ("codeError", 4, code_error),
];

/// An object with the functions `invalidArgType`, `invalidArgValue`, `outOfRange` and `codeError` alone.
pub(crate) fn makers<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let o = cx.new_object();
    super::define_functions(cx, o, &MAKERS)?;
    Ok(o)
}

// ---- codes.ERR_X ------------------------------------------------------------------------------------

/// The object `codes`.
fn code_classes(t: &mut HostTable) {
    t.file("node:internal/errors");
    let classes: [(Code, HostFn); 7] = [
        (
            Code::EventRecursion,
            new_known::<{ Code::EventRecursion as u8 }>,
        ),
        (
            Code::InvalidArgType,
            new_known::<{ Code::InvalidArgType as u8 }>,
        ),
        (
            Code::InvalidArgValue,
            new_known::<{ Code::InvalidArgValue as u8 }>,
        ),
        (Code::InvalidThis, new_known::<{ Code::InvalidThis as u8 }>),
        (Code::MissingArgs, new_known::<{ Code::MissingArgs as u8 }>),
        (Code::OutOfRange, new_known::<{ Code::OutOfRange as u8 }>),
        (
            Code::UnhandledError,
            new_known::<{ Code::UnhandledError as u8 }>,
        ),
    ];
    for (code, f) in classes {
        super::code_class(t, code, 0, f);
    }
}

fn new_known<'s, const CODE: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    known_error(cx, CODE, &args, nt)
}

fn known_error<'s>(
    cx: &mut Cx<'s>,
    code: u8,
    args: &Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(code) = Code::at(code.into()).filter(|_| nt.is_object()) else {
        return Err(no_new(cx));
    };
    let message = message_of(cx, code, args)?;
    Ok(class_error(cx, code, message)?.into())
}

fn no_new(cx: &mut Cx<'_>) -> ep9_vm::Throw {
    cx.throw_type_error("Class constructor NodeError cannot be invoked without 'new'")
}

/// The message of a code of [`code_classes`] for the arguments of its class.
fn message_of<'s>(cx: &mut Cx<'s>, code: Code, args: &Args<'s>) -> JsResult<Local<'s, JsString>> {
    match code {
        Code::InvalidArgType => arg_type_message(cx, args),
        Code::InvalidArgValue => arg_value_message(cx, args),
        Code::OutOfRange => range_message(cx, args),
        Code::MissingArgs => {
            let mut names: Vec<Vec<Word<'static>>> = Vec::new();
            for name in args.iter() {
                names.push(words(cx, name)?);
            }
            messages::missing_args(cx, &names)
        }
        Code::UnhandledError => {
            // (node: the caller inspects the value)
            let v = args.get(0);
            let mut text = Text::new();
            text.push("Unhandled error. (");
            match messages::inspect_default(cx, v) {
                Ok(shown) => text.push(&shown),
                Err(t) => {
                    cx.catch_exception(t)?;
                    text.push_value(cx, v)?;
                }
            }
            text.push(")");
            text.finish(cx)
        }
        _ => {
            let word = Word::of(cx, args.get(0))?;
            let mut text = Text::new();
            let (before, behind) = code.text().split_once("%s").unwrap_or((code.text(), ""));
            text.push(before);
            word.push_to(&mut text);
            text.push(behind);
            text.finish(cx)
        }
    }
}

/// The items of an array as texts, or the one value.
fn words<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Vec<Word<'static>>> {
    let Some(list) = v.as_array() else {
        return Ok(vec![Word::of(cx, v)?]);
    };
    let mut words: Vec<Word<'static>> = Vec::new();
    for i in 0..cx.array_length(list).unwrap_or(0) {
        let v = cx.get_index(list, i)?;
        words.push(Word::of(cx, v)?);
    }
    Ok(words)
}

/// (name, expected, actual)
fn arg_type_message<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsString>> {
    let name = Word::of(cx, args.get(0))?;
    let expected = words(cx, args.get(1))?;
    messages::invalid_arg_type(cx, &name, &expected, args.get(2))
}

/// (name, value, reason = 'is invalid')
fn arg_value_message<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsString>> {
    let name = Word::of(cx, args.get(0))?;
    let reason = match args.get(2) {
        v if v.is_undefined() => "is invalid".into(),
        v => Word::of(cx, v)?,
    };
    messages::invalid_arg_value(cx, &name, args.get(1), &reason)
}

/// (name, range, value, replaceDefaultBoolean = false)
fn range_message<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<Local<'s, JsString>> {
    let name = Word::of(cx, args.get(0))?;
    let range = Word::of(cx, args.get(1))?;
    let whole = cx.to_boolean(args.get(3));
    messages::out_of_range(cx, &name, &range, args.get(2), whole)
}

/// The error of `code` that its class makes: the class has no line in the stack.
pub(super) fn class_error<'s>(
    cx: &mut Cx<'s>,
    code: Code,
    message: Local<'s, JsString>,
) -> JsResult<Local<'s, JsObject>> {
    let (proto, name) = prototype(cx, code)?;
    let is_text = !code.text().is_empty();
    let e = cx.new_error_object(proto, is_text.then_some(message));
    set_code(cx, e, name)?;
    if !is_text {
        set_message(cx, e, message)?;
    }
    Ok(e)
}

// ---- makeNodeErrorWithCode ---------------------------------------------------------------------------

/// The class that [`make_class`] gives.
fn node_error(t: &mut HostTable) {
    t.file("node:internal/errors");
    t.class("NodeError", 0, new_made);
}

/// `makeNodeErrorWithCode(Base, key, getMessage)`.
fn make_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (kind, key) = (kind_of(cx, args.get(0)), args.get(1));
    let name = cx.to_rust_string(key)?;
    let (code, proto) = known(cx, kind, &name)?;
    let data = cx.new_record(&[code, key, args.get(2), proto]);
    Ok(cx.new_host_class(node_error, data, None)?.into())
}

/// The number of the code `name` and undefined, or undefined and a new prototype for a name with no row.
fn known<'s>(cx: &mut Cx<'s>, kind: ErrorKind, name: &str) -> JsResult<(Local<'s>, Local<'s>)> {
    if let Some(code) = Code::of(name, kind) {
        return Ok((Local::int32(code as i32), Local::undefined()));
    }
    let record = super::new_prototype(cx, kind, name)?;
    let proto = cx.get_index(record, 3)?;
    Ok((Local::undefined(), proto))
}

/// `new E(..args)`: as node's class, which makes the message of a text before the error and calls the
/// function of a message with the error as `this`.
fn new_made<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(no_new(cx));
    }
    let code = data_item(cx, &args, 0).as_int32();
    let code = code.and_then(|i| Code::at(i as u32));
    let (key, make) = (data_item(cx, &args, 1), data_item(cx, &args, 2));
    let proto = match code {
        Some(code) => prototype(cx, code)?.0,
        None => match data_item(cx, &args, 3).as_object() {
            Some(proto) => proto,
            None => return Err(cx.throw_type_error("ep9_rt: an error class with no prototype")),
        },
    };
    if code.is_some_and(|code| !code.text().is_empty()) {
        let message = message_by(cx, make, Local::undefined(), &args)?;
        let message = match message.is_undefined() {
            true => None,
            false => Some(cx.to_string(message)?),
        };
        let e = cx.new_error_object(proto, message);
        set_code(cx, e, key)?;
        return Ok(e.into());
    }
    let e = cx.new_error_object(proto, None);
    set_code(cx, e, key)?;
    let message = message_by(cx, make, e.into(), &args)?;
    set_message(cx, e, message)?;
    Ok(e.into())
}

/// `make.call(this, ..args)`.
fn message_by<'s>(
    cx: &mut Cx<'s>,
    make: Local<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<Local<'s>> {
    let mut list = cx.args_builder();
    for v in args.iter() {
        list.push(cx, v)?;
    }
    cx.call_built(make, this, list)
}

/// Which error class of the realm `class` is.
fn kind_of<'s>(cx: &Cx<'s>, class: Local<'s>) -> ErrorKind {
    let is = |kind: &ErrorKind| cx.intrinsic(intrinsics(*kind).1).is_same_bits(&class);
    ErrorKind::ALL
        .into_iter()
        .find(is)
        .unwrap_or(ErrorKind::Error)
}

// ---- errors that are not thrown -----------------------------------------------------------------------

fn invalid_arg_type<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let message = arg_type_message(cx, &args)?;
    Ok(class_error(cx, Code::InvalidArgType, message)?.into())
}

/// (name, value, reason, Base = TypeError)
fn invalid_arg_value<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let message = arg_value_message(cx, &args)?;
    let code = match kind_of(cx, args.get(3)) {
        ErrorKind::RangeError => Code::InvalidArgValueRange,
        _ => Code::InvalidArgValue,
    };
    Ok(class_error(cx, code, message)?.into())
}

fn out_of_range<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let message = range_message(cx, &args)?;
    Ok(class_error(cx, Code::OutOfRange, message)?.into())
}

/// `codeError(Base, code, message, before)`: the error of `code`. `before(e)` runs where node calls the
/// function of a message: behind `code` and before `message`.
fn code_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let kind = kind_of(cx, args.get(0));
    let name = cx.to_rust_string(args.get(1))?;
    let (message, before) = (args.get(2), args.get(3));
    let proto = match Code::of(&name, kind) {
        Some(code) => prototype(cx, code)?.0,
        None => {
            let (_, proto) = known(cx, kind, &name)?;
            cx.to_object(proto)?
        }
    };
    let e = cx.new_error_object(proto, None);
    set_code(cx, e, args.get(1))?;
    if !before.is_undefined() {
        cx.call(before, Local::undefined(), &[e.into()])?;
    }
    set_message(cx, e, message)?;
    Ok(e.into())
}

/// `lib/internal/webidl.js` codedTypeError(message, code): a plain TypeError with an own `code`.
fn coded_type_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let message = cx.to_string(args.get(0))?;
    let proto = cx.intrinsic(IntrinsicId::TypeErrorPrototype);
    let e = cx.new_error_object(proto, Some(message));
    define(cx, e, "code", args.get(1))?;
    Ok(e.into())
}

// ---- texts ---------------------------------------------------------------------------------------------

/// `determineSpecificType(value)`.
fn specific_type<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut text = Text::new();
    messages::push_type(cx, &mut text, args.get(0))?;
    Ok(text.finish(cx)?.into())
}

/// `inspect(value, { depth: -1 })`.
fn inspect_shallow<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let text = inspect::inspect(cx, args.get(0), -1)?;
    Ok(cx.new_string(&text)?.into())
}

// ---- AbortError -----------------------------------------------------------------------------------------

/// `class AbortError extends Error`.
fn abort_error(t: &mut HostTable) {
    t.file("node:internal/errors");
    t.class("AbortError", 0, new_abort_error);
}

/// `constructor(message = 'The operation was aborted', options = undefined)`.
fn new_abort_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if !nt.is_object() {
        return Err(
            cx.throw_type_error("Class constructor AbortError cannot be invoked without 'new'")
        );
    }
    let options = args.get(1);
    if !options.is_undefined() && cx.type_of(options) != "object" {
        let (name, class) = ("options".into(), "Object".into());
        return Err(super::invalid_arg_type(cx, &name, &[class], options));
    }
    let message = match args.get(0) {
        v if v.is_undefined() => cx.new_string("The operation was aborted")?.into(),
        v => v,
    };
    let e = cx.construct_super(args.callee(), &[message, options], nt)?;
    for (key, text) in [("code", "ABORT_ERR"), ("name", "AbortError")] {
        let text = cx.new_string(text)?;
        cx.put(e, key, text)?;
    }
    Ok(e.into())
}
