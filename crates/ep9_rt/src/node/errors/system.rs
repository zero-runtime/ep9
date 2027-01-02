//! The errors of system calls in the form of node's `lib/internal/errors.js` (v24.22.1): the
//! internal record `ep9:uv` and Rust helpers. MIT (THIRD-PARTY-LICENSE, "Node.js").
//!
//! ```text
//!  new ErrnoException(errno, syscall, original)    "kill ESRCH"
//!        P { get constructor } ──► Error.prototype
//!  new UVException({ errno, syscall, path, dest }) "ENOENT: no such file or directory, chdir 'a' -> 'b'"
//!        a plain Error: C++ makes it in node (the JS class of this name has no use here)
//!  new ERR_SYSTEM_ERROR(context(errno, syscall))   "A system error occurred: uv_x returned EIO (i/o error)"
//!        NodeError.prototype ──► SystemError.prototype { toString, [inspect.custom] } ──► Error.prototype
//! ```

use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, HostKey, HostTable, HostTableFn, IntrinsicId, JsObject, JsResult,
    JsString, Local, PropertyDescriptor, Throw,
};

use super::super::{get, inspect, util, uv};
use super::{
    Code, Item, Text, class_above, data_item, define, kept_item, read, set_message, validate,
};
use crate::keep;

/// Makes the record `ep9:uv`.
pub(crate) fn make_system<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let record = cx.new_object();
    let table: [(&str, u32, HostFn); 3] = [
        ("context", 2, context),
        ("credentialError", 2, credential_error),
        ("notBuilt", 1, not_built),
    ];
    super::define_functions(cx, record, &table)?;
    super::define_functions(cx, record, &validate::OF_SYSTEM)?;
    cx.define_host_members(record, classes, Local::undefined())?;
    Ok(record)
}

/// The classes of the record.
fn classes(t: &mut HostTable) {
    t.file("node:internal/errors");
    t.method("ErrnoException", 3, errno_exception).constructs();
    t.method("UVException", 1, uv_exception).constructs();
    for (code, f) in [
        (
            Code::InvalidFd,
            new_with_value::<{ Code::InvalidFd as u8 }> as HostFn,
        ),
        (
            Code::UnknownSignal,
            new_with_value::<{ Code::UnknownSignal as u8 }>,
        ),
        (Code::SystemError, new_system::<{ Code::SystemError as u8 }>),
        (
            Code::TtyInitFailed,
            new_system::<{ Code::TtyInitFailed as u8 }>,
        ),
    ] {
        super::code_class(t, code, 1, f);
    }
}

/// Throws `ERR_UNKNOWN_SIGNAL` for `sig` (formatted with `util.format`, as node does).
pub(crate) fn throw_unknown_signal<'s>(cx: &mut Cx<'s>, sig: Local<'s>) -> Throw {
    let e = make_with_value(cx, Code::UnknownSignal, sig);
    super::thrown(cx, e)
}

/// Throws `new ErrnoException(errno, syscall)`.
pub(crate) fn throw_errno_exception(cx: &mut Cx<'_>, errno: i32, syscall: &str) -> Throw {
    let e = cx
        .new_string(syscall)
        .and_then(|s| make_errno_exception(cx, Local::int32(errno), s.into(), Local::undefined()));
    super::thrown(cx, e)
}

/// Throws `new UVException({ errno, syscall, path, dest })`.
pub(crate) fn throw_uv_exception(
    cx: &mut Cx<'_>,
    errno: i32,
    syscall: &str,
    path: Option<&str>,
    dest: Option<&str>,
) -> Throw {
    let e = make_uv_exception_rust(cx, errno, syscall, path, dest);
    super::thrown(cx, e)
}

/// `new UVException({ errno, syscall, path, message })` of node's JS part, whose `code` stands behind `syscall`.
/// `message`: `None` for the text of libuv.
pub(crate) fn uv_exception_on<'s>(
    cx: &mut Cx<'s>,
    errno: i32,
    message: Option<&str>,
    syscall: &str,
    path: Option<&str>,
) -> JsResult<Local<'s, JsObject>> {
    let (code, own) = uv::code_and_text(errno);
    let mut text = format!("{code}: {}, {syscall}", message.unwrap_or(&own));
    if let Some(path) = path {
        text = format!("{text} '{path}'");
    }
    let message = cx.new_string(&text)?;
    let proto = cx.intrinsic(IntrinsicId::ErrorPrototype);
    let e = cx.new_error_object(proto, Some(message));
    cx.put(e, "errno", Local::int32(errno))?;
    let rest = [
        ("syscall", Some(syscall)),
        ("code", Some(&code)),
        ("path", path),
    ];
    for (key, v) in rest {
        if let Some(v) = v {
            let v = cx.new_string(v)?;
            cx.put(e, key, v)?;
        }
    }
    Ok(e)
}

/// Throws `uv.credentialError(errno, syscall)`.
#[cfg(not(windows))]
pub(crate) fn throw_credential_error(cx: &mut Cx<'_>, errno: i32, syscall: &str) -> Throw {
    let e = cx
        .new_string(syscall)
        .and_then(|s| make_credential_error(cx, errno, s.into()));
    super::thrown(cx, e)
}

/// Throws `uv.notBuilt(name)`.
pub(crate) fn throw_not_built(cx: &mut Cx<'_>, name: &str) -> Throw {
    let text = format!("ep9_rt does not have {name} yet");
    super::throw_code(cx, ErrorKind::Error, &text, "ERR_METHOD_NOT_IMPLEMENTED")
}

/// Throws `new ERR_SYSTEM_ERROR(context(errno, syscall))`.
pub(crate) fn throw_system_error(cx: &mut Cx<'_>, errno: i32, syscall: &str) -> Throw {
    throw_system_error_of(cx, Code::SystemError, errno, syscall)
}

/// The same with the class of `code`, one of those that [`system_error_of`] has.
pub(crate) fn throw_system_error_of(
    cx: &mut Cx<'_>,
    code: Code,
    errno: i32,
    syscall: &str,
) -> Throw {
    let e = cx
        .new_string(syscall)
        .and_then(|s| make_context(cx, Local::int32(errno), s.into()))
        .and_then(|ctx| system_error_of(cx, code as u8, ctx.into()));
    match e {
        Ok(e) => cx.throw(e),
        Err(t) => t,
    }
}

/// The error of `code` whose text has one `%s`, as `util.format` shows the argument.
fn new_with_value<'s, const CODE: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(code) = Code::at(CODE.into()) else {
        return Ok(Local::undefined());
    };
    Ok(make_with_value(cx, code, args.get(0))?.into())
}

fn make_with_value<'s>(
    cx: &mut Cx<'s>,
    code: Code,
    arg: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let text = cx.new_string(code.text())?;
    let format: Local<'s> = cx
        .new_builtin_closure(util::util_format, "format", 0, Local::undefined())
        .into();
    let message = cx.call(format, Local::undefined(), &[text.into(), arg])?;
    let message = cx.to_string(message)?;
    super::classes::class_error(cx, code, message)
}

// ---- errors with an errno ----------------------------------------------------------------------------------

/// A prototype with node's `get constructor`, which gives `Error`, alone.
fn errno_members(t: &mut HostTable) {
    t.file("node:internal/errors");
    t.getter("constructor", class_above);
}

/// (errno, syscall, original)
fn errno_exception<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(make_errno_exception(cx, args.get(0), args.get(1), args.get(2))?.into())
}

fn make_errno_exception<'s>(
    cx: &mut Cx<'s>,
    errno: Local<'s>,
    syscall: Local<'s>,
    original: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let (code, _) = uv::code_and_text(uv::int(errno));
    let mut text = Text::new();
    text.push_value(cx, syscall)?;
    text.push(" ");
    text.push(&code);
    if cx.to_boolean(original) {
        text.push(" ");
        text.push_value(cx, original)?;
    }
    let proto = errno_prototype(cx)?;
    let message = text.finish(cx)?;
    errno_error(cx, proto, message, errno, &code, syscall)
}

/// `P { get constructor } ─► Error.prototype`: the prototype of the errors with an errno.
pub(super) fn errno_prototype<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    kept_item(cx, Item::Errno, |cx| {
        let above = cx.intrinsic(IntrinsicId::ErrorPrototype);
        let proto = cx.new_object_with_proto(above);
        let class = cx.intrinsic(IntrinsicId::Error);
        let data = cx.new_record(&[Local::undefined(), class.into()]);
        cx.define_host_members(proto, errno_members, data)?;
        Ok(proto)
    })
}

fn make_uv_exception_rust<'s>(
    cx: &mut Cx<'s>,
    errno: i32,
    syscall: &str,
    path: Option<&str>,
    dest: Option<&str>,
) -> JsResult<Local<'s, JsObject>> {
    let (code, own) = uv::code_and_text(errno);
    let mut text = Text::new();
    text.push(&code);
    text.push(": ");
    text.push(&own);
    text.push(", ");
    text.push(syscall);
    if let Some(p) = path {
        text.push(" '");
        text.push(p);
        text.push("'");
    }
    if let Some(d) = dest {
        text.push(" -> '");
        text.push(d);
        text.push("'");
    }
    let message = text.finish(cx)?;
    let proto = cx.intrinsic(IntrinsicId::ErrorPrototype);
    let syscall_js = cx.new_string(syscall)?;
    let e = errno_error(
        cx,
        proto,
        message,
        Local::int32(errno),
        &code,
        syscall_js.into(),
    )?;
    if let Some(p) = path {
        let v = cx.new_string(p)?;
        cx.put(e, "path", v)?;
    }
    if let Some(d) = dest {
        let v = cx.new_string(d)?;
        cx.put(e, "dest", v)?;
    }
    Ok(e)
}

/// ({ errno, message, syscall, path, dest })
fn uv_exception<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let from = args.get(0);
    let errno = read(cx, from, "errno")?;
    let (code, own) = uv::code_and_text(uv::int(errno));
    let message = read(cx, from, "message")?;
    let syscall = read(cx, from, "syscall")?;
    let (path, dest) = (read(cx, from, "path")?, read(cx, from, "dest")?);
    let mut text = Text::new();
    text.push(&code);
    text.push(": ");
    match cx.to_boolean(message) {
        true => text.push_value(cx, message)?,
        false => text.push(&own),
    }
    text.push(", ");
    text.push_value(cx, syscall)?;
    for (before, v) in [(" '", path), (" -> '", dest)] {
        if !v.is_undefined() {
            text.push(before);
            text.push_value(cx, v)?;
            text.push("'");
        }
    }
    let message = text.finish(cx)?;
    let proto = cx.intrinsic(IntrinsicId::ErrorPrototype);
    let e = errno_error(cx, proto, message, errno, &code, syscall)?;
    for (key, v) in [("path", path), ("dest", dest)] {
        if !v.is_undefined() {
            cx.put(e, key, v)?;
        }
    }
    Ok(e.into())
}

/// The new error `message` with the own keys `errno`, `code` and `syscall`.
fn errno_error<'s>(
    cx: &mut Cx<'s>,
    proto: Local<'s, JsObject>,
    message: Local<'s, JsString>,
    errno: Local<'s>,
    code: &str,
    syscall: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let e = cx.new_error_object(proto, Some(message));
    let code = cx.new_string(code)?.into();
    for (key, v) in [("errno", errno), ("code", code), ("syscall", syscall)] {
        cx.put(e, key, v)?;
    }
    Ok(e)
}

/// (errno, syscall): the error of node's C++ (`ErrnoException`) for a call about users and groups: the number
/// and the text of the system.
fn credential_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(make_credential_error(cx, uv::int(args.get(0)), args.get(1))?.into())
}

fn make_credential_error<'s>(
    cx: &mut Cx<'s>,
    errno: i32,
    syscall: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let (code, _) = uv::code_and_text(errno);
    let message = cx.new_string(&format!("{code}, {}", uv::text_of_system(errno)))?;
    let proto = cx.intrinsic(IntrinsicId::ErrorPrototype);
    let errno = Local::number(-f64::from(errno));
    errno_error(cx, proto, message, errno, &code, syscall)
}

/// The error of a function of node that ep9 does not have: it names the function.
fn not_built<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = cx.to_rust_string(args.get(0))?;
    let text = format!("ep9_rt does not have {name} yet");
    let t = super::throw_code(cx, ErrorKind::Error, &text, "ERR_METHOD_NOT_IMPLEMENTED");
    cx.catch_exception(t)
}

// ---- SystemError ---------------------------------------------------------------------------------------------

/// (errno, syscall): the object that a [`new_system`] error shows as `info`.
fn context<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    Ok(make_context(cx, args.get(0), args.get(1))?.into())
}

fn make_context<'s>(
    cx: &mut Cx<'s>,
    errno: Local<'s>,
    syscall: Local<'s>,
) -> JsResult<Local<'s, JsObject>> {
    let (code, text) = uv::code_and_text(uv::int(errno));
    let (code, text) = (cx.new_string(&code)?, cx.new_string(&text)?);
    let o = cx.new_object();
    let values = [
        ("errno", errno),
        ("code", code.into()),
        ("message", text.into()),
        ("syscall", syscall),
    ];
    for (key, v) in values {
        define(cx, o, key, v)?;
    }
    Ok(o)
}

/// node's `class SystemError extends Error`.
fn system_class(t: &mut HostTable) {
    t.file("node:internal/errors");
    t.class("SystemError", 2, construct_system);
    t.method("toString", 0, system_text);
    t.method(
        HostKey::For("nodejs.util.inspect.custom"),
        2,
        system_inspect,
    );
}

/// `class NodeError extends SystemError`: one for each code, whose number is the data.
fn node_error_class(t: &mut HostTable) {
    t.file("node:internal/errors");
    t.class("NodeError", 1, construct_node_error);
}

/// `constructor(key, context)`: a program finds the class above `e.constructor`.
fn construct_system<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(class) = nt.as_object() else {
        return Err(
            cx.throw_type_error("Class constructor SystemError cannot be invoked without 'new'")
        );
    };
    let key = args.get(0);
    let code = match key.as_string() {
        Some(name) => Code::of(&cx.to_rust_string(name)?, ErrorKind::Error),
        None => None,
    };
    let prefix = code.map_or("undefined", Code::text);
    system_error(cx, class, prefix, key, args.get(1))
}

/// `constructor(context) { super(key, context); }`: `new e.constructor(..)`.
fn construct_node_error<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(class) = nt.as_object() else {
        return Err(
            cx.throw_type_error("Class constructor NodeError cannot be invoked without 'new'")
        );
    };
    let code = cx.closure_data(args.callee()).as_int32();
    let Some(code) = code.and_then(|i| Code::at(i as u32)) else {
        return Err(cx.throw_type_error("ep9_rt: a class with no code"));
    };
    let key = cx.key(code.name()).value();
    system_error(cx, class, code.text(), key, args.get(0))
}

/// The class `table` that extends `above`.
fn class_of<'s>(
    cx: &mut Cx<'s>,
    table: HostTableFn,
    data: Local<'s>,
    above: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    let above: Local<'s> = above.into();
    let class: Local<'s> = cx.new_host_class(table, data, above.downcast())?.into();
    cx.to_object(class)
}

/// `new E(context)`: the error of `code` for a call of the system that failed. Its `errno` and `syscall` are
/// those of the context, which `info` shows.
fn new_system<'s, const CODE: u8>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    system_error_of(cx, CODE, args.get(0))
}

fn system_error_of<'s>(cx: &mut Cx<'s>, code: u8, context: Local<'s>) -> JsResult<Local<'s>> {
    let Some(code) = Code::at(code.into()) else {
        return Ok(Local::undefined());
    };
    let item = match code {
        Code::TtyInitFailed => Item::TtyInitFailed,
        Code::SocketBufferSize => Item::SocketBufferSize,
        _ => Item::SystemError,
    };
    let above = kept_item(cx, Item::System, |cx| {
        let error = cx.intrinsic(IntrinsicId::Error);
        class_of(cx, system_class, Local::undefined(), error)
    })?;
    let class = kept_item(cx, item, |cx| {
        class_of(cx, node_error_class, Local::int32(code as i32), above)
    })?;
    let key = cx.key(code.name()).value();
    system_error(cx, class, code.text(), key, context)
}

/// The error of the new.target `class` with the code `key`, whose message starts with `prefix`.
fn system_error<'s>(
    cx: &mut Cx<'s>,
    class: Local<'s, JsObject>,
    prefix: &str,
    key: Local<'s>,
    context: Local<'s>,
) -> JsResult<Local<'s>> {
    // (`super()` comes first: the stack is that of now, whatever a getter of the context does)
    let proto = cx.get_prototype_from_constructor(class, IntrinsicId::ErrorPrototype)?;
    let e = cx.new_error_object(proto, None);
    let mut text = Text::new();
    text.push(prefix);
    for (before, key) in [(": ", "syscall"), (" returned ", "code"), (" (", "message")] {
        text.push(before);
        let v = read(cx, context, key)?;
        text.push_value(cx, v)?;
    }
    text.push(")");
    // (a context of a program can have getters: each read of node is one here)
    for (before, key) in [(" ", "path"), (" => ", "dest")] {
        if !read(cx, context, key)?.is_undefined() {
            text.push(before);
            let v = read(cx, context, key)?;
            text.push_value(cx, v)?;
        }
    }
    let message = text.finish(cx)?;
    // (`this.code = key`: a setter of a program above runs, as in node)
    cx.put(e, "code", key)?;
    cx.set_error_note(e, Local::boolean(true));
    let name = cx.new_string("SystemError")?;
    let hidden = PropertyDescriptor::data(name.into(), true, false, true);
    cx.define_property_or_throw(e, "name", hidden)?;
    set_message(cx, e, message)?;
    let info = PropertyDescriptor::data(context, false, true, true);
    cx.define_property_or_throw(e, "info", info)?;
    for (key, is_path) in [
        ("errno", false),
        ("syscall", false),
        ("path", true),
        ("dest", true),
    ] {
        if is_path && read(cx, context, key)?.is_undefined() {
            continue;
        }
        let name = cx.new_string(key)?;
        let data = cx.new_record(&[context, name.into(), Local::boolean(is_path)]);
        let get = cx.new_builtin_closure(get_field, "get", 0, data);
        let set = cx.new_builtin_closure(set_field, "set", 1, data);
        let pair = PropertyDescriptor {
            get: Some(get.into()),
            set: Some(set.into()),
            enumerable: Some(true),
            configurable: Some(true),
            ..PropertyDescriptor::default()
        };
        cx.define_property_or_throw(e, key, pair)?;
    }
    let symbol = super::is_node_error_symbol(cx)?;
    let fixed = PropertyDescriptor::data(Local::boolean(true), false, false, true);
    cx.define_property_or_throw(e, symbol, fixed)?;
    Ok(e.into())
}

/// The accessor of a key of the context that the error shows. The items of its record: the context, the key,
/// and true for a path, which node keeps as the bytes of its text.
fn get_field<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (context, key) = (data_item(cx, &args, 0), data_item(cx, &args, 1));
    let key = cx.to_property_key(key)?;
    let v = cx.get_v(context, key)?;
    if data_item(cx, &args, 2).as_bool() != Some(true) {
        return Ok(v);
    }
    // `context.path != null ? context.path.toString() : context.path`
    let again = cx.get_v(context, key)?;
    match v.is_undefined_or_null() {
        true => Ok(again),
        false => own_text(cx, again, "context.path"),
    }
}

/// `v.toString()`: a call of the method, not ToString. `what` is the name of `v` in the text of node.
fn own_text<'s>(cx: &mut Cx<'s>, v: Local<'s>, what: &str) -> JsResult<Local<'s>> {
    let f = cx.get_v(v, "toString")?;
    if !f.is_callable() {
        return Err(cx.throw_type_error(&format!("{what}.toString is not a function")));
    }
    cx.call(f, v, &[])
}

fn set_field<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut v = args.get(0);
    if data_item(cx, &args, 2).as_bool() == Some(true) {
        // `value ? lazyBuffer().from(value.toString()) : undefined`
        v = match cx.to_boolean(v) {
            true => {
                // (the function first, then the text, whose `toString` can replace it)
                let k = keep::of_global(cx)?;
                let module = get(cx, k, "node:buffer")?;
                let buffer = cx.get_v(module, "Buffer")?;
                let from = cx.get_v(buffer, "from")?;
                let text = own_text(cx, v, "value")?;
                cx.call(from, buffer, &[text])?
            }
            false => Local::undefined(),
        };
    }
    let (context, key) = (data_item(cx, &args, 0), data_item(cx, &args, 1));
    let key = cx.to_property_key(key)?;
    cx.put(context, key, v)?;
    Ok(Local::undefined())
}

/// `toString() { return `${this.name} [${this.code}]: ${this.message}`; }`
fn system_text<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut text = Text::new();
    for (key, behind) in [("name", " ["), ("code", "]: "), ("message", "")] {
        let v = read(cx, this, key)?;
        text.push_value(cx, v)?;
        text.push(behind);
    }
    Ok(text.finish(cx)?.into())
}

/// `[inspect.custom](recurseTimes, ctx)`: the values of the accessors show.
fn system_inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let options = cx.new_object();
    if let Some(from) = args.get(1).as_object() {
        inspect::copy_data_properties(cx, options, from)?;
    }
    for (key, on) in [("getters", true), ("customInspect", false)] {
        define(cx, options, key, Local::boolean(on))?;
    }
    let f: Local<'s> = cx
        .new_builtin_closure(util::util_inspect, "inspect", 2, Local::undefined())
        .into();
    cx.call(f, Local::undefined(), &[this, options.into()])
}
