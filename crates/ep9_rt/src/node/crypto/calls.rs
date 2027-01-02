//! The calls into the engine that the cold parts of `node:crypto` and of `net_names.rs` make often, as one
//! copy each. The release build puts a copy of a small function of `Cx` into each place that calls it: 100 to
//! 300 bytes for an error, a text or a read by name.

use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, IntoKey, JsArray, JsKey, JsObject, JsResult, Local,
    PropertyDescriptor, Throw,
};

/// A TypeError.
#[cold]
#[inline(never)]
pub(in crate::node) fn type_error(cx: &mut Cx<'_>, text: &str) -> Throw {
    cx.throw_type_error(text)
}

/// An Error.
#[cold]
#[inline(never)]
pub(in crate::node) fn error(cx: &mut Cx<'_>, text: &str) -> Throw {
    cx.throw_error(ErrorKind::Error, text)
}

/// A new string.
#[inline(never)]
pub(in crate::node) fn text<'s>(cx: &mut Cx<'s>, text: &str) -> JsResult<Local<'s>> {
    Ok(cx.new_string(text)?.into())
}

/// An Array of strings.
#[inline(never)]
pub(in crate::node) fn texts<'s>(
    cx: &mut Cx<'s>,
    texts: &mut dyn Iterator<Item = &str>,
) -> JsResult<Local<'s, JsArray>> {
    let list = cx.new_array();
    for (i, one) in (0..).zip(texts) {
        let one = text(cx, one)?;
        cx.create_data_property_index_or_throw(list, i, one)?;
    }
    Ok(list)
}

/// GetV(v, name).
#[inline(never)]
pub(in crate::node) fn read<'s>(cx: &mut Cx<'s>, v: Local<'s>, name: &str) -> JsResult<Local<'s>> {
    let key = cx.key(name);
    read_key(cx, v, key)
}

#[inline(never)]
pub(in crate::node) fn read_key<'s>(
    cx: &mut Cx<'s>,
    v: Local<'s>,
    key: Local<'s, JsKey>,
) -> JsResult<Local<'s>> {
    cx.get_v(v, key)
}

/// CreateDataPropertyOrThrow(o, name, v).
#[inline(never)]
pub(in crate::node) fn add<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    name: &str,
    v: Local<'s>,
) -> JsResult<()> {
    cx.create_data_property_or_throw(o, name, v)
}

/// Set(o, name, v, true).
#[inline(never)]
pub(in crate::node) fn set<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    name: &str,
    v: Local<'s>,
) -> JsResult<()> {
    let key = cx.key(name);
    cx.put(o, key, v)
}

/// DefinePropertyOrThrow(o, key, own).
pub(in crate::node) fn define<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    key: impl IntoKey<'s>,
    own: PropertyDescriptor<'s>,
) -> JsResult<()> {
    let key = key.into_key(cx);
    define_key(cx, o, key, own)
}

#[inline(never)]
fn define_key<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    key: Local<'s, JsKey>,
    own: PropertyDescriptor<'s>,
) -> JsResult<()> {
    cx.define_property_or_throw(o, key, own)
}

/// Call(f, this, args).
#[inline(never)]
pub(in crate::node) fn call<'s>(
    cx: &mut Cx<'s>,
    f: Local<'s>,
    this: Local<'s>,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    cx.call(f, this, args)
}

/// `expression(...args)`, where `f` is the value of `expression`: the TypeError for a value that is no function
/// names the expression, as V8's does.
#[inline(never)]
pub(in crate::node) fn call_as<'s>(
    cx: &mut Cx<'s>,
    f: Local<'s>,
    this: Local<'s>,
    expression: &str,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    if !f.is_callable() {
        return Err(type_error(cx, &format!("{expression} is not a function")));
    }
    call(cx, f, this, args)
}

/// `new class(...args)`.
#[inline(never)]
pub(in crate::node) fn construct<'s>(
    cx: &mut Cx<'s>,
    class: Local<'s>,
    args: &[Local<'s>],
) -> JsResult<Local<'s>> {
    Ok(cx.construct(class, args, class)?.into())
}

/// A builtin function with closure data.
#[inline(never)]
pub(in crate::node) fn closure<'s>(
    cx: &mut Cx<'s>,
    f: HostFn,
    name: &str,
    length: u32,
    data: Local<'s>,
) -> Local<'s> {
    cx.new_builtin_closure(f, name, length, data).into()
}

/// The name of the host function that runs, as its table gives it.
#[inline(never)]
pub(in crate::node) fn own_name<'s>(cx: &mut Cx<'s>, args: &Args<'s>) -> JsResult<String> {
    match cx.initial_name(args.callee()) {
        Some(name) => cx.to_rust_string(name),
        None => Ok(String::new()),
    }
}
