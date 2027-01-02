//! `structuredClone(value, { transfer })` and the global `DOMException` (map M4 W6, piece P1
//! CLONE): a serializer and a deserializer of the V8 wire format, version 15 (the version that
//! node 24 writes), for a subset of its tags, on the public `ep9_vm` API only.
//!
//! ```text
//!  structuredClone(v, opts)          (a host function; node's argument checks: webidl)
//!    serialize:                                   (also `postMessage`: node/worker_threads.rs)
//!    transfer list ─► checks in node's order ─► Map buffer -> index, Map port -> index
//!    write.rs   Writer: v ─► bytes (+ the blocks of the SharedArrayBuffers)
//!    each transferred ArrayBuffer ─► copy_and_detach (the same store, zero copy); for a message its
//!                                    bytes (`port::Store`)
//!    each transferred port ─► its end leaves it (`crate::port`), and the port closes
//!    write.rs   host_data: each DOMException's name, message, stack (read now, as node)
//!    read.rs    Reader: bytes ─► a new value (this realm), with a new port for each end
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
//! | `\` 2 | MessagePort of the transfer list | ep9's form: kind 2, its index in the list of ports |
//! | `\` 3 | KeyObject, CryptoKey, X509Certificate | ep9's form: kind 3, its index in `Wire::keys` |
//!
//! A URL and a URLSearchParams are refused with node's text "Cannot clone object of unsupported
//! type." (node marks both as not cloneable; `web::is_uncloneable`), and so is a MessageEvent, a
//! closed port and what `markAsUncloneable` of node:worker_threads marked
//! (`node/worker_threads.rs` `Brands`).
//!
//! Not in the subset: the other host objects of node (Blob, FileHandle, ...), WebAssembly
//! values, shared structs. A value that needs an API outside the public embedding API is
//! listed in `README.md` (route W6-HOOKS).
//!
//! `channel.rs` is the same format with node's rules for a channel between two processes.
//!
//! The DOMException class is Rust (`domexception.rs`, a port of node's
//! `lib/internal/per_context/domexception.js`, MIT). `node::get(k, "ep9:domexception")` makes it
//! at its first use.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

pub(crate) mod channel;
pub(crate) mod domexception;
mod read;
mod write;

#[cfg(test)]
mod tests;

use ep9_vm::{
    Args, Cx, ErrorKind, IntrinsicId, JsObject, JsResult, Local, ObjectClass, PropertyDescriptor,
    SharedBlockRef, Throw,
};

use crate::node::crypto::native::SharedKey;
use crate::node::net::ClonedNet;
use crate::node::perf_hooks::Histogram;
use crate::node::worker_threads::Brands;
use crate::node::{self, lazy_names, worker_threads};
use crate::port::{Cargo, Store};

pub(crate) use read::{read, read_in_context, read_v8, read_varint, v8_header};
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

/// The host object kind of a transferred MessagePort.
pub(crate) const HOST_PORT: u32 = 2;

/// The host object kind of a KeyObject, a CryptoKey or an X509Certificate.
pub(crate) const HOST_KEY: u32 = 3;

/// The host object kind of an object that each thread shares with its clones: a histogram.
pub(crate) const HOST_SHARED: u32 = 4;

/// The host object kind of `net.BlockList` and `net.SocketAddress`.
pub(crate) const HOST_NET: u32 = 5;

/// The bytes of one value, and the blocks of the SharedArrayBuffers it names (the `u` tag
/// gives an index into `sabs`).
#[derive(Default)]
pub(crate) struct Wire {
    pub(crate) bytes: Vec<u8>,
    pub(crate) sabs: Vec<SharedBlockRef>,
    /// The keys and certificates that the value names: both sides share each one.
    pub(crate) keys: Vec<SharedKey>,
    /// What the objects of the kind [`HOST_SHARED`] share with their clones.
    pub(crate) shared: Vec<Histogram>,
    /// Serialized `net.BlockList` and `net.SocketAddress` values (`HOST_NET`).
    pub(crate) nets: Vec<ClonedNet>,
    /// The value names a DOMException.
    pub(crate) hosts: bool,
}

/// A serialized value with what its transfer list moved.
pub(crate) struct Parcel<'s> {
    pub(crate) wire: Wire,
    /// What leaves with the value. Its `stores` are empty for `structuredClone`, which has `moved`.
    pub(crate) cargo: Cargo,
    /// `structuredClone`: a JS array of new ArrayBuffers, each with the store of a transferred one.
    moved: Option<Local<'s, JsObject>>,
}

/// V8's message for a value that cannot be cloned (`kDataCloneError`).
pub(crate) fn cannot_clone(desc: &str) -> String {
    format!("{desc} could not be cloned.")
}

/// node's message for a host object that it does not clone (`clone_unsupported_type_str`): a
/// URL and a URLSearchParams (`markTransferMode(this, false, false)`).
pub(crate) const UNSUPPORTED_TYPE: &str = "Cannot clone object of unsupported type.";

/// node's message for a port that is not in the transfer list (`clone_transfer_needed_str`).
pub(crate) const TRANSFER_NEEDED: &str =
    "Object that needs transfer was found in message but not listed in transferList";

/// node's message for an entry that nobody can transfer (`clone_untransferable_str`).
const NOT_TRANSFERABLE: &str = "Found invalid value in transferList.";

/// V8's message for a detached ArrayBuffer (`kDataCloneErrorDetachedArrayBuffer`).
pub(crate) const DETACHED: &str = "An ArrayBuffer is detached and could not be cloned.";

/// V8's message for bytes the reader refuses (`kDataCloneDeserializationError`).
pub(crate) const BAD_DATA: &str = "Unable to deserialize cloned data.";

/// V8's message for a version the reader refuses (`kDataCloneDeserializationVersionError`).
pub(crate) const BAD_VERSION: &str =
    "Unable to deserialize cloned data due to invalid or unsupported version.";

// ---- the DOMException module -------------------------------------------------------------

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
    domexception::make_instance(cx, k, message, name)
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
        None => match cx.typed_array_element(o) {
            Some(element) if !changes_length(cx, o)? => {
                crate::node::inspect::typed_name(element).to_string()
            }
            _ => "Object".to_string(),
        },
    };
    Ok(format!("[object {tag}]"))
}

/// A typed array with no fixed length, or on a resizable ArrayBuffer: V8 has no class name for its kinds of elements.
fn changes_length<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> JsResult<bool> {
    let buffer = cx.typed_array_buffer(o)?;
    Ok(cx.typed_array_fixed_length(o)?.is_none()
        || (!cx.is_shared_array_buffer(buffer)
            && cx.array_buffer_max_byte_length(buffer)?.is_some()))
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
    if let Some(n) = cx.array_length(a) {
        return Ok(n);
    }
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
        return Err(node::coded_error(
            cx,
            ErrorKind::TypeError,
            "The \"The value argument must be specified\" argument must be specified",
            "ERR_MISSING_ARGS",
        ));
    }
    let list = transfer_list(cx, args.get(1))?;
    clone_value(cx, k, args.get(0), list)
}

/// `structuredClone`: node's `Message::Serialize` (with its `Finish`) and `Message::Deserialize`.
pub(crate) fn clone_value<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    value: Local<'s>,
    list: Option<Local<'s, JsObject>>,
) -> JsResult<Local<'s>> {
    let parcel = serialize(cx, k, value, list, None)?;
    let ports = worker_threads::open_ports(cx, k, parcel.cargo.ends)?;
    let wire = parcel.wire;
    let r = read(cx, k, &wire, parcel.moved, ports);
    if r.is_err()
        && let Some(ports) = ports
    {
        worker_threads::close_ports(cx, k, ports)?;
    }
    r
}

/// The ports of a transfer list.
struct Ports<'s> {
    /// Map: port -> its index.
    map: Local<'s, JsObject>,
    /// Their handles.
    ids: Vec<u32>,
}

/// node's `Message::Serialize`: checks the transfer list `list` (a JS array), writes `value`, moves
/// what the list names, and writes the data of the DOMExceptions. `source`: the port that sends the
/// message, `None` for `structuredClone`: its value stays in this isolate, so a transferred ArrayBuffer
/// keeps its store. For a message the bytes are copied out: the port that reads them can be on another
/// thread.
pub(crate) fn serialize<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    value: Local<'s>,
    list: Option<Local<'s, JsObject>>,
    source: Option<Local<'s>>,
) -> JsResult<Parcel<'s>> {
    let mut w = Writer::new(k);
    let n = match list {
        Some(l) => array_len(cx, l)?,
        None => 0,
    };
    let mut ports: Option<Ports<'s>> = None;
    let mut buffers: u64 = 0;
    let mut buffer_list: Option<Local<'s, JsObject>> = None;
    if let Some(l) = list
        && n > 0
    {
        let refuse = |cx: &mut Cx<'s>, text: &str| Err(data_clone_error(cx, k, text));
        let mut brands: Option<Brands<'s>> = None;
        let map = cx.new_collection(Local::null(), ObjectClass::Map);
        for i in 0..n {
            let e = cx.get_index(l, i)?;
            let Some(o) = e.as_object() else {
                return refuse(cx, NOT_TRANSFERABLE);
            };
            if cx.is_array_buffer(e) {
                // (undetachable: also one with the mark of markAsUntransferable)
                if cx.is_detached_buffer(e) || cx.is_undetachable(e) {
                    return refuse(cx, "Cannot transfer object of unsupported type.");
                }
                if cx.collection_has(map, ObjectClass::Map, e)? {
                    return refuse(cx, "Transfer list contains duplicate ArrayBuffer");
                }
                cx.collection_set(map, ObjectClass::Map, e, Local::number(buffers as f64))?;
                let bl = *buffer_list.get_or_insert_with(|| cx.new_array().into());
                cx.create_data_property_index_or_throw(bl, buffers, e)?;
                buffers += 1;
                continue;
            }
            let brands = *brands.insert(Brands::read(cx, k, brands)?);
            if brands.is_untransferable(cx, o)? {
                return refuse(cx, "Cannot transfer object of unsupported type.");
            }
            if source.is_some_and(|s| s.is_same_bits(&e)) {
                return refuse(cx, "Transfer list contains source port");
            }
            let Some(id) = brands.port(cx, o) else {
                return refuse(cx, NOT_TRANSFERABLE);
            };
            if !worker_threads::is_open(cx, id)? {
                return refuse(cx, "MessagePort in transfer list is already detached");
            }
            let p = ports.get_or_insert_with(|| {
                let ids: Vec<u32> = Vec::new();
                let map = cx.new_collection(Local::null(), ObjectClass::Map);
                Ports { map, ids }
            });
            if cx.collection_has(p.map, ObjectClass::Map, e)? {
                return refuse(cx, "Transfer list contains duplicate MessagePort");
            }
            let index = Local::number(p.ids.len() as f64);
            cx.collection_set(p.map, ObjectClass::Map, e, index)?;
            p.ids.push(id);
        }
        w.set_transfer(map, ports.as_ref().map(|p| p.map));
    }
    w.header();
    w.value(cx, value)?;
    // After a write that succeeded, each validated transferred buffer is detached from the
    // internal snapshot (a getter mutating the caller's transferList cannot substitute another
    // buffer such as Buffer.pool).
    let mut cargo = Cargo::default();
    let moved = match buffer_list {
        Some(bl) if buffers > 0 && source.is_some() => {
            for i in 0..buffers {
                let e = cx.get_index(bl, i)?;
                cargo.stores.push(take_store(cx, e)?);
            }
            None
        }
        Some(bl) if buffers > 0 => {
            let moved = cx.new_array();
            let proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
            for i in 0..buffers {
                let e = cx.get_index(bl, i)?;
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
        _ => None,
    };
    // node's Finish: first the ports, then the data of the host objects (a `stack` getter sees the
    // detached buffers; an error here leaves them detached, as node).
    for id in ports.map(|p| p.ids).unwrap_or_default() {
        match worker_threads::take_end(cx, id)? {
            Some(end) => cargo.ends.push(end),
            // A getter of the value moved the port away (node's process ends here).
            None => {
                let text = "MessagePort in transfer list is already detached";
                return Err(data_clone_error(cx, k, text));
            }
        }
    }
    if w.has_hosts() {
        w.host_data(cx)?;
    }
    Ok(Parcel {
        wire: w.finish(),
        cargo,
        moved,
    })
}

/// The error of an ArrayBuffer that gets no memory.
const NO_MEMORY: &str = "Array buffer allocation failed";

/// The bytes of the ArrayBuffer `b`, which is detached then. No bytes for one that is detached.
fn take_store<'s>(cx: &mut Cx<'s>, b: Local<'s>) -> JsResult<Store> {
    let mut bytes: Vec<u8> = Vec::new();
    if cx.is_detached_buffer(b) {
        return Ok(Store { bytes, max: None });
    }
    let len = cx.array_buffer_byte_length(b)?;
    let max = cx.array_buffer_max_byte_length(b)?;
    let room = usize::try_from(len).unwrap_or(usize::MAX);
    if bytes.try_reserve_exact(room).is_err() {
        return Err(cx.throw_range_error(NO_MEMORY));
    }
    cx.read_buffer_bytes(b, 0, len, &mut bytes)?;
    cx.detach_array_buffer(b, Local::undefined())?;
    Ok(Store { bytes, max })
}

/// A new ArrayBuffer with the bytes `bytes`, resizable up to `max`.
fn buffer_with<'s>(
    cx: &mut Cx<'s>,
    bytes: &[u8],
    max: Option<u64>,
) -> JsResult<Local<'s, JsObject>> {
    let proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    if max.is_none() {
        return cx.new_array_buffer_with(proto, bytes);
    }
    let b = cx.allocate_array_buffer(proto, bytes.len() as u64, max)?;
    cx.write_buffer_bytes(b, 0, bytes)?;
    Ok(b)
}

/// A JS array of a new ArrayBuffer for each of `stores`; `None` if there is none.
pub(crate) fn open_stores<'s>(
    cx: &mut Cx<'s>,
    stores: Vec<Store>,
) -> JsResult<Option<Local<'s, JsObject>>> {
    if stores.is_empty() {
        return Ok(None);
    }
    let list = cx.new_array();
    for (i, store) in (0u64..).zip(stores) {
        let b = buffer_with(cx, &store.bytes, store.max)?;
        cx.create_data_property_index_or_throw(list, i, b)?;
    }
    Ok(Some(list.into()))
}

// ---- the lazy globals ----------------------------------------------------------------------

/// The bootstrap part: the globals `structuredClone` (enumerable, as node's) and
/// `DOMException` (not enumerable), each an accessor that becomes a data property at its first
/// read or write. Nothing is compiled until then.
pub(crate) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let g = cx.global();
    for ([name, get, set], enumerable, getter) in [
        (
            lazy_names!("structuredClone"),
            true,
            global_structured_clone as ep9_vm::HostFn,
        ),
        (
            lazy_names!("DOMException"),
            false,
            global_dom_exception as ep9_vm::HostFn,
        ),
    ] {
        let get = cx.new_builtin_closure(getter, get, 0, k);
        let set = cx.new_builtin_closure(set_global, set, 1, Local::boolean(enumerable));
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
    node::settle(
        cx,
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
    let c = domexception::ctor(cx, k)?;
    node::settle(
        cx,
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
    node::settle(
        cx,
        name.as_str(),
        PropertyDescriptor::data(args.get(0), true, enumerable, true),
    )?;
    Ok(Local::undefined())
}
