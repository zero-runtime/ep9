//! The errors of the event classes, of AbortSignal and of the ports: those with a code are from `errors/`, the
//! others are the TypeErrors that the engine throws for a step of node's JS.

use ep9_vm::{Args, Cx, ErrorKind, JsResult, Local, Throw};

use super::super::errors::{self, Code, Text};
use super::js;

/// `ERR_INVALID_THIS`: the receiver is no `class`.
#[cold]
pub(crate) fn invalid_this(cx: &mut Cx<'_>, class: &str) -> Throw {
    errors::invalid_this(cx, class)
}

/// `ERR_MISSING_ARGS` for the arguments `names`, one or two.
#[cold]
pub(crate) fn missing_args(cx: &mut Cx<'_>, names: &[&str]) -> Throw {
    let mut text = Text::new();
    text.push("The \"");
    text.push(&names.join("\" and \""));
    text.push(match names.len() {
        1 => "\" argument must be specified",
        _ => "\" arguments must be specified",
    });
    errors::throw(cx, Code::MissingArgs, text)
}

/// `ERR_INVALID_ARG_TYPE`: the argument `name` is no `want`, but `v`.
#[cold]
pub(crate) fn arg_type<'s>(cx: &mut Cx<'s>, name: &str, want: &str, v: Local<'s>) -> Throw {
    errors::invalid_arg_type(cx, &name.into(), &[want.into()], v)
}

/// `ERR_OUT_OF_RANGE`: `name` must be `range`, and is `v`.
#[cold]
pub(crate) fn out_of_range<'s>(cx: &mut Cx<'s>, name: &str, range: &str, v: Local<'s>) -> Throw {
    errors::out_of_range(cx, &name.into(), range, v)
}

/// `ERR_EVENT_RECURSION` for an event of the type `ty`, which a getter of a subclass can give.
#[cold]
pub(crate) fn recursion<'s>(cx: &mut Cx<'s>, ty: Local<'s>) -> Throw {
    let mut text = Text::new();
    text.push("The event \"");
    if let Err(t) = text.push_value(cx, ty) {
        return t;
    }
    text.push("\" is already being dispatched");
    errors::throw(cx, Code::EventRecursion, text)
}

/// `ERR_ILLEGAL_CONSTRUCTOR`.
#[cold]
pub(crate) fn illegal_constructor(cx: &mut Cx<'_>) -> Throw {
    errors::throw_with(cx, Code::IllegalConstructor, &[])
}

/// `f.call(this, ...args)` for the member `f` that node's code calls as `name`, a member that a program can replace.
#[inline]
pub(crate) fn call<'s>(
    cx: &mut Cx<'s>,
    f: Local<'s>,
    this: Local<'s>,
    args: &[Local<'s>],
    name: &str,
) -> JsResult<Local<'s>> {
    if !f.is_callable() {
        return Err(cx.throw_type_error(&format!("{name} is not a function")));
    }
    js::call(cx, f, this, args)
}

/// The TypeError of `Reflect.apply` for a value that is no function (`messages.rs` of ep9_builtins).
#[cold]
pub(crate) fn not_applicable<'s>(cx: &mut Cx<'s>, f: Local<'s>) -> Throw {
    let ty = cx.type_of(f);
    let article = if ty == "object" { "an" } else { "a" };
    let shown = cx.shown(f);
    cx.throw_type_error(&format!(
        "Function.prototype.apply was called on {shown}, which is {article} {ty} and not a function"
    ))
}

/// The TypeError of a class constructor that is called with no `new`. No frame of the class is in its stack, as
/// in V8.
#[cold]
pub(crate) fn no_new<'s>(cx: &mut Cx<'s>, args: &Args<'s>, name: &str) -> Throw {
    let text = format!("Class constructor {name} cannot be invoked without 'new'");
    let t = cx.throw_type_error(&text);
    without_frame(cx, args, t)
}

/// The error `t` with no frame of the host function that runs: V8 has none for a function of its C++ API.
#[cold]
pub(crate) fn without_frame<'s>(cx: &mut Cx<'s>, args: &Args<'s>, t: Throw) -> Throw {
    match cx.catch_exception(t) {
        Ok(e) => {
            if let Some(o) = e.as_object()
                && let Err(t) = cx.capture_stack_trace(o, args.callee().into())
            {
                return t;
            }
            cx.throw(e)
        }
        Err(t) => t,
    }
}

/// The TypeError of PrivateGet (`v.#name`) for a value that has no such field.
#[cold]
pub(crate) fn no_private_read(cx: &mut Cx<'_>, v: Local<'_>, name: &str) -> Throw {
    let text = if v.is_undefined_or_null() {
        let v = if v.is_null() { "null" } else { "undefined" };
        format!("Cannot read properties of {v} (reading '{name}')")
    } else {
        format!("Cannot read private member {name} from an object whose class did not declare it")
    };
    cx.throw_type_error(&text)
}

/// The TypeError of PrivateSet (`o.#name = v`) for an object that has no such field.
#[cold]
pub(crate) fn no_private_write(cx: &mut Cx<'_>, name: &str) -> Throw {
    cx.throw_type_error(&format!(
        "Cannot write private member {name} to an object whose class did not declare it"
    ))
}

/// A plain error whose `code` is `ERR_INVALID_ARG_TYPE` (`codedTypeError` of node's lib/internal/webidl.js).
#[cold]
pub(crate) fn webidl(cx: &mut Cx<'_>, text: &str) -> Throw {
    errors::throw_code(cx, ErrorKind::TypeError, text, "ERR_INVALID_ARG_TYPE")
}
