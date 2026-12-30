//! node's class `SystemError` (`lib/internal/errors.js`): an error with the facts of a call of the system in `info`.
//! `errno`, `syscall` and `path` read and write them.
//!
//! Copyright Joyent, Inc. and other Node contributors (the header of node's `lib/internal/errors.js`; MIT:
//! `THIRD-PARTY-LICENSE`).
use ep9_vm::{
    Args, Cx, HostTable, IntrinsicId, JsFunction, JsObject, JsResult, Local, PropertyDescriptor,
    Throw,
};

use crate::web::slots;

fn table(t: &mut HostTable) {
    t.file("node:internal/errors");
    t.class("SystemError", 3, construct);
    t.method("toString", 0, to_string);
}

/// The class; `None`: a program took the constructor `Error` away.
pub(super) fn class<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsFunction>> {
    let error = cx.intrinsic(IntrinsicId::Error).value().as_function();
    cx.new_host_class(table, Local::undefined(), error)
}

/// `new SystemError(key, prefix, context)`.
pub(super) fn make<'s>(
    cx: &mut Cx<'s>,
    class: Local<'s>,
    args: [Local<'s>; 3],
) -> JsResult<Local<'s>> {
    cx.construct(class, &args, class).map(Into::into)
}

/// The error of `rm` on the folder `path`, which needs `recursive`.
pub(super) fn is_directory<'s>(
    cx: &mut Cx<'s>,
    class: Local<'s>,
    path: Local<'s>,
) -> JsResult<Local<'s>> {
    let context = cx.new_object();
    for (key, text) in [("code", "EISDIR"), ("message", "is a directory")] {
        let text = cx.new_string(text)?;
        cx.create_data_property_or_throw(context, key, text)?;
    }
    cx.create_data_property_or_throw(context, "path", path)?;
    let syscall = cx.new_string("rm")?;
    cx.create_data_property_or_throw(context, "syscall", syscall)?;
    cx.create_data_property_or_throw(context, "errno", Local::int32(21))?;
    let key = cx.new_string("ERR_FS_EISDIR")?;
    let prefix = cx.new_string("Path is a directory")?;
    make(cx, class, [key.into(), prefix.into(), context.into()])
}

fn construct<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if nt.is_undefined() {
        let msg = "Class constructor SystemError cannot be invoked without 'new'";
        return Err(cx.throw_type_error(msg));
    }
    let o = cx.construct_super(args.callee(), &[], nt)?;
    let context = args.get(2);
    // `${prefix}: ${context.syscall} returned ${context.code} (${context.message}) ${context.path}`
    let mut message = cx.to_rust_string(args.get(1))?;
    let parts = [
        (": ", "syscall"),
        (" returned ", "code"),
        (" (", "message"),
        (") ", "path"),
    ];
    for (before, name) in parts {
        let v = cx.get_v(context, name)?;
        message.push_str(before);
        message.push_str(&cx.to_rust_string(v)?);
    }
    // (its text has the code, as each error of node)
    cx.set_error_note(o, Local::boolean(true));
    cx.put(o, "code", args.get(0))?;
    let name = cx.new_string("SystemError")?;
    let message = cx.new_string(&message)?;
    let hidden = |v| PropertyDescriptor::data(v, true, false, true);
    cx.define_property_or_throw(o, "name", hidden(name.into()))?;
    cx.define_property_or_throw(o, "message", hidden(message.into()))?;
    let info = PropertyDescriptor::data(context, false, true, true);
    cx.define_property_or_throw(o, "info", info)?;
    for name in ["errno", "syscall", "path"] {
        shared(cx, o, context, name)?;
    }
    Ok(o.into())
}

/// The accessor `name` of `o`: the fact with that name.
fn shared<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    context: Local<'s>,
    name: &str,
) -> JsResult<()> {
    let text = cx.new_string(name)?;
    let data = cx.new_record(&[context, text.into()]);
    let get = cx.new_builtin_closure(get, "get", 0, data);
    let set = cx.new_builtin_closure(set, "set", 1, data);
    let row = PropertyDescriptor {
        value: None,
        get: Some(get.into()),
        set: Some(set.into()),
        writable: None,
        enumerable: Some(true),
        configurable: Some(true),
    };
    cx.define_property_or_throw(o, name, row)
}

fn get<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [context, name] = slots(cx, data, 0)?;
    let key = cx.to_property_key(name)?;
    let v = cx.get_v(context, key)?;
    // (a path is a text, also one that the program gave as a Buffer)
    if v.is_undefined_or_null() || !super::checks::is_text(cx, name, "path")? {
        return Ok(v);
    }
    let f = cx.get_v(v, "toString")?;
    cx.call(f, v, &[])
}

fn set<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [context, name] = slots(cx, data, 0)?;
    let key = cx.to_property_key(name)?;
    cx.put(context, key, args.get(0))?;
    Ok(Local::undefined())
}

fn to_string<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut parts = [String::new(), String::new(), String::new()];
    for (part, name) in parts.iter_mut().zip(["name", "code", "message"]) {
        let v = cx.get_v(this, name)?;
        *part = cx.to_rust_string(v)?;
    }
    let [name, code, message] = parts;
    let text = cx.new_string(&format!("{name} [{code}]: {message}"))?;
    Ok(text.into())
}

/// Throws what `made` gives.
pub(super) fn throw<'s>(cx: &mut Cx<'s>, made: JsResult<Local<'s>>) -> Throw {
    match made {
        Ok(e) => cx.throw(e),
        Err(t) => t,
    }
}
