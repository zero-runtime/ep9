//! `structuredClone(value, { transfer })` and the global `DOMException` (map M4 W6, piece P1
//! CLONE): a serializer and a deserializer of the V8 wire format, version 15 (the version that
//! node 24 writes), for a subset of its tags, on the public `ep9_vm` API only.
//!
//! ```text
//!  structuredClone(v, opts)          (a host function; node's argument checks: webidl)
//!    transfer list ─► checks in node's order ─► Map buffer -> index
//!    write.rs   Writer: v ─► bytes (+ the blocks of the SharedArrayBuffers)
//!    each transferred ArrayBuffer ─► copy_and_detach (the same store, zero copy)
//!    write.rs   host_data: each DOMException's name, message, stack (read now, as node)
//!    read.rs    Reader: bytes ─► a new value (this realm)
//!  any refusal ─► DOMException "DataCloneError" (code 25) with node's text
//! ```
//!
//! | Tag | Value | Notes |
//! |---|---|---|
//! | `_ 0 T F` | undefined, null, true, false | |
//! | `I N` | Number | `I` for an int32 that is not -0 (a V8 Smi, no pointer compression), else `N` |
//! | `Z` | BigInt | sign bit, byte length, 64-bit digits |
//! | `" c` | String | one-byte when every unit is below 0x100, else two-byte after a `\0` pad |
//! | `^` | an object seen before | its id; ids count objects in write order |
//! | `o {` | plain object | own enumerable string keys; index keys as numbers |
//! | `A $` / `a @` | Array | dense (no hole, extensible, data elements) or sparse |
//! | `D` | Date | |
//! | `y x n z s` | Boolean, Number, BigInt, String wrapper | |
//! | `R` | RegExp | V8's escaped source and flag bits |
//! | `; :` / `' ,` | Map, Set | entries copied first, as V8 |
//! | `B ~ t u` | ArrayBuffer, resizable ArrayBuffer, transferred, SharedArrayBuffer | |
//! | `V` | TypedArray, DataView | after its buffer |
//! | `r` | Error | the 6 native kinds, message, stack, cause |
//! | `\` 1 | DOMException | ep9's form: kind 1, an index; name, message, stack after the value |
//!
//! A URL and a URLSearchParams are refused with node's text "Cannot clone object of unsupported
//! type." (node marks both as not cloneable; `web::is_uncloneable`).
//!
//! Not in the subset: the other host objects of node (MessagePort, Blob, ...), WebAssembly
//! values, shared structs. A value that needs an API outside the public embedding API is
//! listed in `README.md` (route W6-HOOKS).
//!
//! The DOMException class is embedded JS (`node/lib/domexception.js`, a port of node's, MIT).
//! `node::get(k, "ep9:domexception")` makes it at its first use.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

mod read;
mod write;

#[cfg(test)]
mod tests;

use ep9_vm::{
    Args, Cx, ErrorKind, IntrinsicId, JsObject, JsResult, Local, ObjectClass, PropertyDescriptor,
    SharedBlockRef, Throw,
};

use crate::node;

pub(crate) use read::read;
pub(crate) use write::Writer;

/// The format version this module writes (node 24 writes 15).
pub(crate) const VERSION: u32 = 15;

/// The lowest version the reader takes (13: the first with the host object tag).
pub(crate) const MIN_VERSION: u32 = 13;

/// The deepest nesting of objects either side walks; past it a RangeError, as a stack overflow.
/// `check_native_stack` stops a smaller native stack first.
pub(crate) const MAX_DEPTH: u32 = 10_000;

/// The id of the embedded DOMException module in `K.mods`.
pub(crate) const DOMEXCEPTION: &str = "ep9:domexception";

/// The host object kind of a DOMException (after the `\` tag).
pub(crate) const HOST_DOMEXCEPTION: u32 = 1;

/// The bytes of one value, and the blocks of the SharedArrayBuffers it names (the `u` tag
/// gives an index into `sabs`).
pub(crate) struct Wire {
    pub(crate) bytes: Vec<u8>,
    pub(crate) sabs: Vec<SharedBlockRef>,
}

/// V8's message for a value that cannot be cloned (`kDataCloneError`).
pub(crate) fn cannot_clone(desc: &str) -> String {
    format!("{desc} could not be cloned.")
}

/// node's message for a host object that it does not clone (`clone_unsupported_type_str`): a
/// URL and a URLSearchParams (`markTransferMode(this, false, false)`).
pub(crate) const UNSUPPORTED_TYPE: &str = "Cannot clone object of unsupported type.";

/// V8's message for a detached ArrayBuffer (`kDataCloneErrorDetachedArrayBuffer`).
pub(crate) const DETACHED: &str = "An ArrayBuffer is detached and could not be cloned.";

/// V8's message for bytes the reader refuses (`kDataCloneDeserializationError`).
pub(crate) const BAD_DATA: &str = "Unable to deserialize cloned data.";

/// V8's message for a version the reader refuses (`kDataCloneDeserializationVersionError`).
pub(crate) const BAD_VERSION: &str =
    "Unable to deserialize cloned data due to invalid or unsupported version.";

// ---- the DOMException module -------------------------------------------------------------

/// The exports of the DOMException module: `{ DOMException, isDOMException, dataOf, fill }`
/// (each checked: `K.mods` is reachable from JS).
pub(crate) fn dom_module<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    let m = node::get(cx, k, DOMEXCEPTION)?;
    match m.as_object() {
        Some(o) => Ok(o),
        None => Err(broken_keep(cx)),
    }
}

/// The function `name` of the DOMException module.
pub(crate) fn dom_fn<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    name: &str,
) -> JsResult<Local<'s>> {
    let m = dom_module(cx, k)?;
    let f = cx.get(m, name)?;
    if !cx.is_callable(f) {
        return Err(broken_keep(cx));
    }
    Ok(f)
}

/// The DOMException module exists already (no DOMException can exist before it).
pub(crate) fn dom_made<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<bool> {
    Ok(crate::keep::mods_get(cx, k, DOMEXCEPTION)?.is_some())
}

fn broken_keep(cx: &mut Cx<'_>) -> Throw {
    cx.throw_type_error("ep9_rt: the keep table entry ep9:domexception is broken")
}

/// A new DOMException with `message` and `name`.
pub(crate) fn new_dom_exception<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    message: &str,
    name: &str,
) -> JsResult<Local<'s>> {
    let ctor = dom_fn(cx, k, "DOMException")?;
    if !cx.is_constructor(ctor) {
        return Err(broken_keep(cx));
    }
    let m = cx.new_string(message)?;
    let n = cx.new_string(name)?;
    Ok(cx.construct(ctor, &[m.into(), n.into()], ctor)?.into())
}

/// Throws a DataCloneError (a DOMException, code 25) with `message`.
pub(crate) fn data_clone_error<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    message: &str,
) -> Throw {
    match new_dom_exception(cx, k, message, "DataCloneError") {
        Ok(e) => cx.throw(e),
        Err(t) => t,
    }
}

// ---- NoSideEffectsToString -----------------------------------------------------------------

/// V8's `Object::NoSideEffectsToString` of a value that cannot be cloned, for the text of the
/// DataCloneError: a function's source text (cut to 111 + `...<omitted>...` + 2 units past
/// 128), `Symbol(desc)`, `#<Ctor>` when the `toString` found by a data-only walk is
/// `Object.prototype.toString` and the data-only `constructor` has a name, else `[object Tag]`
/// (`@@toStringTag` if a data string, else the class: Array, Function or Object). A Proxy:
/// `[object Array]` for an array target, else `#<Object>` (no public API reads the target).
/// Runs no JS; an error inside gives `[object Object]` (a termination goes on).
pub(crate) fn describe<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> Result<String, Throw> {
    match describe_inner(cx, v) {
        Ok(s) => Ok(s),
        Err(t) => match cx.catch_exception(t) {
            Ok(_) => Ok("[object Object]".to_string()),
            Err(t) => Err(t),
        },
    }
}

fn describe_inner<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<String> {
    if let Some(s) = v.as_symbol() {
        let d = cx.descriptive_string(s)?;
        return cx.to_rust_string(d);
    }
    let Some(o) = v.as_object() else {
        return cx.to_rust_string(v);
    };
    if cx.is_proxy(o) {
        // V8 describes the target: a revoked Proxy's is null.
        let is_array = match cx.is_array_or_throw(o) {
            Ok(a) => a,
            Err(t) => {
                cx.catch_exception(t)?;
                return Ok("null".to_string());
            }
        };
        return Ok(if is_array {
            "[object Array]".to_string()
        } else if cx.is_callable(o) {
            "[object Function]".to_string()
        } else {
            "#<Object>".to_string()
        });
    }
    if cx.is_callable(o) {
        return function_text(cx, o);
    }
    let to_string = data_property(cx, o, "toString")?;
    let proto = cx.intrinsic(IntrinsicId::ObjectPrototype);
    let object_to_string = match cx.get_own_property(proto, "toString")? {
        Some(d) if d.is_data() => d.value.unwrap_or_else(Local::undefined),
        _ => Local::undefined(),
    };
    if to_string.is_callable() && to_string.is_same_bits(&object_to_string) {
        let ctor = data_property(cx, o, "constructor")?;
        if ctor.is_callable()
            && !cx.is_proxy(ctor)
            && let Some(f) = ctor.as_object()
            && let Some(d) = cx.get_own_property(f, "name")?
            && let Some(n) = d.value.and_then(|n| n.as_string())
            && cx.string_len(n) != 0
        {
            let n = cx.to_rust_string(n)?;
            return Ok(format!("#<{n}>"));
        }
    }
    let symbol = cx.intrinsic(IntrinsicId::Symbol);
    let tag_key = cx.get(symbol, "toStringTag")?;
    let tag = match tag_key.as_symbol() {
        Some(key) => data_property(cx, o, key)?,
        None => Local::undefined(),
    };
    let tag = match tag.as_string() {
        Some(t) => cx.to_rust_string(t)?,
        None if cx.is_array(o) => "Array".to_string(),
        None => "Object".to_string(),
    };
    Ok(format!("[object {tag}]"))
}

/// The text of a function as V8 prints it in a DataCloneError.
fn function_text<'s>(cx: &mut Cx<'s>, f: Local<'s, JsObject>) -> JsResult<String> {
    let text = match cx.function_source_text(f)? {
        Some(t) => t,
        None => {
            let name = match cx.get_own_property(f, "name")? {
                Some(d) => match d.value.and_then(|n| n.as_string()) {
                    Some(n) => cx.to_rust_string(n)?,
                    None => String::new(),
                },
                None => String::new(),
            };
            // V8 prints a bound function with no name.
            let name = if name.starts_with("bound ") {
                ""
            } else {
                name.as_str()
            };
            let t = format!("function {name}() {{ [native code] }}");
            cx.new_string(&t)?
        }
    };
    let len = cx.string_len(text);
    if len <= 128 {
        return cx.to_rust_string(text);
    }
    let head = cx.substring(text, 0, 111)?;
    let tail = cx.substring(text, len - 2, len)?;
    let head = cx.to_rust_string(head)?;
    let tail = cx.to_rust_string(tail)?;
    Ok(format!("{head}...<omitted>...{tail}"))
}

/// V8's `JSReceiver::GetDataProperty`: the value of the first own data property `key` on the
/// prototype chain of `o`; undefined at an accessor, a Proxy or the end of the chain.
fn data_property<'s>(
    cx: &mut Cx<'s>,
    o: Local<'s, JsObject>,
    key: impl ep9_vm::IntoKey<'s> + Copy,
) -> JsResult<Local<'s>> {
    let mut cur = o;
    // A chain is finite; the bound stops a walk that a bug could make endless.
    for _ in 0..MAX_DEPTH {
        if cx.is_proxy(cur) {
            return Ok(Local::undefined());
        }
        if let Some(d) = cx.get_own_property(cur, key)? {
            return Ok(match d.value {
                Some(v) if d.is_data() => v,
                _ => Local::undefined(),
            });
        }
        match cx.get_prototype_of(cur)?.as_object() {
            Some(p) => cur = p,
            None => return Ok(Local::undefined()),
        }
    }
    Ok(Local::undefined())
}

// ---- structuredClone -----------------------------------------------------------------------

/// node's error for the options and the transfer list (webidl): a TypeError with a code.
fn webidl_error(cx: &mut Cx<'_>, what: &str) -> Throw {
    let msg = format!("Failed to execute 'structuredClone': {what}");
    node::throw_code(cx, ErrorKind::TypeError, &msg, "ERR_INVALID_ARG_TYPE")
}

/// `options.transfer` as a JS array of objects (webidl `sequence<object>`), or `None`.
fn transfer_list<'s>(cx: &mut Cx<'s>, options: Local<'s>) -> JsResult<Option<Local<'s, JsObject>>> {
    if options.is_undefined_or_null() {
        return Ok(None);
    }
    let Some(opts) = options.as_object() else {
        return Err(webidl_error(
            cx,
            "Options cannot be converted to a dictionary",
        ));
    };
    let t = cx.get(opts, "transfer")?;
    if t.is_undefined() {
        return Ok(None);
    }
    const NOT_SEQUENCE: &str = "transfer in Options cannot be converted to sequence.";
    let Some(t) = t.as_object() else {
        return Err(webidl_error(cx, NOT_SEQUENCE));
    };
    let symbol = cx.intrinsic(IntrinsicId::Symbol);
    let iterator_key = cx.get(symbol, "iterator")?;
    let Some(iterator_key) = iterator_key.as_symbol() else {
        return Err(webidl_error(cx, NOT_SEQUENCE));
    };
    let method = cx.get(t, iterator_key)?;
    if !cx.is_callable(method) {
        return Err(webidl_error(cx, NOT_SEQUENCE));
    }
    let iterator = cx.call(method, t, &[])?;
    let Some(iterator) = iterator.as_object() else {
        return Err(webidl_error(cx, NOT_SEQUENCE));
    };
    let next = cx.get(iterator, "next")?;
    if !cx.is_callable(next) {
        return Err(webidl_error(cx, NOT_SEQUENCE));
    }
    let list = cx.new_array();
    let mut i: u64 = 0;
    loop {
        let r = cx.call(next, iterator, &[])?;
        let Some(r) = r.as_object() else {
            return Err(webidl_error(cx, NOT_SEQUENCE));
        };
        let done = cx.get(r, "done")?;
        if cx.to_boolean(done) {
            break;
        }
        let v = cx.get(r, "value")?;
        if !v.is_object() {
            let what = format!("transfer in Options[{i}] is not an object.");
            return Err(webidl_error(cx, &what));
        }
        cx.create_data_property_index_or_throw(list, i, v)?;
        i += 1;
    }
    Ok(Some(list.into()))
}

/// The length of a JS array that this module made.
pub(crate) fn array_len<'s>(cx: &mut Cx<'s>, a: Local<'s, JsObject>) -> JsResult<u64> {
    let n = cx.get(a, "length")?;
    Ok(n.as_number().map_or(0, |n| n as u64))
}

/// The host function `structuredClone(value, options)`.
fn structured_clone<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = node::k_of(cx, &args)?;
    if args.is_empty() {
        return Err(node::throw_code(
            cx,
            ErrorKind::TypeError,
            "The \"The value argument must be specified\" argument must be specified",
            "ERR_MISSING_ARGS",
        ));
    }
    let list = transfer_list(cx, args.get(1))?;
    clone_value(cx, k, args.get(0), list)
}

/// Serializes `value` with the transfer list `list` (a JS array of objects), detaches the
/// transferred buffers, writes the data of the DOMExceptions, and reads the bytes back: node's
/// `Message::Serialize` (with its `Finish`) and `Message::Deserialize`.
pub(crate) fn clone_value<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    value: Local<'s>,
    list: Option<Local<'s, JsObject>>,
) -> JsResult<Local<'s>> {
    let n = match list {
        Some(l) => array_len(cx, l)?,
        None => 0,
    };
    let mut w = Writer::new(cx, k);
    if let Some(l) = list {
        // node_messaging.cc Message::Serialize: the checks per entry, in order.
        let map = cx.new_collection(Local::null(), ObjectClass::Map);
        for i in 0..n {
            let e = cx.get_index(l, i)?;
            if !cx.is_array_buffer(e) {
                return Err(data_clone_error(
                    cx,
                    k,
                    "Found invalid value in transferList.",
                ));
            }
            if cx.is_detached_buffer(e) {
                return Err(data_clone_error(
                    cx,
                    k,
                    "Cannot transfer object of unsupported type.",
                ));
            }
            if cx.collection_has(map, ObjectClass::Map, e)? {
                return Err(data_clone_error(
                    cx,
                    k,
                    "Transfer list contains duplicate ArrayBuffer",
                ));
            }
            cx.collection_set(map, ObjectClass::Map, e, Local::number(i as f64))?;
        }
        w.set_transfer(map);
    }
    w.header();
    w.value(cx, value)?;
    // After a write that succeeded, each transferred buffer is detached; its store goes to
    // the new buffer (one that a getter detached gives an empty one, as node).
    let moved = match list {
        Some(l) => {
            let moved = cx.new_array();
            let proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
            for i in 0..n {
                let e = cx.get_index(l, i)?;
                let nb = if cx.is_detached_buffer(e) {
                    cx.allocate_array_buffer(proto, 0, None)?
                } else {
                    let len = cx.array_buffer_byte_length(e)?;
                    cx.array_buffer_copy_and_detach(e, proto, len, true)?
                };
                cx.create_data_property_index_or_throw(moved, i, nb)?;
            }
            Some(moved.into())
        }
        None => None,
    };
    // node's Finish: the host objects' data after the detach (a `stack` getter sees the
    // detached buffers; an error here leaves them detached, as node).
    w.host_data(cx)?;
    let wire = w.finish();
    read(cx, k, &wire.bytes, &wire.sabs, moved)
}

// ---- the lazy globals ----------------------------------------------------------------------

/// The bootstrap part: the globals `structuredClone` (enumerable, as node's) and
/// `DOMException` (not enumerable), each an accessor that becomes a data property at its first
/// read or write. Nothing is compiled until then.
pub(crate) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let g = cx.global();
    for (name, enumerable, getter) in [
        (
            "structuredClone",
            true,
            global_structured_clone as ep9_vm::HostFn,
        ),
        (
            "DOMException",
            false,
            global_dom_exception as ep9_vm::HostFn,
        ),
    ] {
        let get = cx.new_builtin_closure(getter, &format!("get {name}"), 0, k);
        let set = cx.new_builtin_closure(
            set_global,
            &format!("set {name}"),
            1,
            Local::boolean(enumerable),
        );
        cx.define_property_or_throw(
            g,
            name,
            PropertyDescriptor {
                value: None,
                get: Some(get.into()),
                set: Some(set.into()),
                writable: None,
                enumerable: Some(enumerable),
                configurable: Some(true),
            },
        )?;
    }
    Ok(())
}

/// The getter of `globalThis.structuredClone`.
fn global_structured_clone<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = node::k_of(cx, &args)?;
    let f = cx.new_builtin_closure(structured_clone, "structuredClone", 2, k);
    let g = cx.global();
    cx.define_property_or_throw(
        g,
        "structuredClone",
        PropertyDescriptor::data(f.into(), true, true, true),
    )?;
    Ok(f.into())
}

/// The getter of `globalThis.DOMException`.
fn global_dom_exception<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = node::k_of(cx, &args)?;
    let c = dom_fn(cx, k, "DOMException")?;
    let g = cx.global();
    cx.define_property_or_throw(
        g,
        "DOMException",
        PropertyDescriptor::data(c, true, false, true),
    )?;
    Ok(c)
}

/// The setter of both globals: a data property with the value; the closure data is the
/// enumerable flag.
fn set_global<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let f = args.callee();
    let enumerable = cx.closure_data(f).as_bool().unwrap_or(false);
    let n = cx.get(f, "name")?;
    let n = cx.to_rust_string(n)?;
    let name = n.split(' ').nth(1).unwrap_or_default().to_string();
    let g = cx.global();
    cx.define_property_or_throw(
        g,
        name.as_str(),
        PropertyDescriptor::data(args.get(0), true, enumerable, true),
    )?;
    Ok(Local::undefined())
}
