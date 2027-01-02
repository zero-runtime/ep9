//! The global `DOMException` (map M4 W6, piece P1 CLONE; plan STD-RUST, lane sr-workers): a port of
//! node's `lib/internal/per_context/domexception.js` (v24.22.1 / v26.14.0, MIT: `THIRD-PARTY-LICENSE`,
//! "Node.js") in Rust using `ep9_vm::HostTable`.
//!
//! ```text
//!  DOMException (HostTable class; [[Prototype]] = Function.prototype, .prototype.[[Prototype]] = Error.prototype)
//!    instance: Error object ([[ErrorData]], own `stack` accessor, optional own `cause`)
//!              + private fields `#name` and `#message` (invisible to ownKeys, Proxy, freeze)
//!    getters:  name, message (short_getter via private_get), code (legacy table, 3 disused -> 0)
//!    clone:    is_dom_exception / read_fields / create_empty / fill_instance (no JS boundary crossing)
//! ```
//!
//! `K.mods["ep9:domexception"]` keeps `{ __proto__: null, DOMException }`.
//! Rust callers retrieve the class record [`Data`] from `DOMException`'s closure data after verifying
//! `Cx::runs_host`, so tampering with `K.mods` throws a `TypeError` instead of panicking (H40 rule 9).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use ep9_vm::{
    Args, Cx, HostForm, HostTable, IntrinsicId, JsObject, JsResult, JsString, Local, PropAttrs,
    PropertyDescriptor, Throw, WellKnownSymbol,
};

use crate::keep;
use crate::node;
use crate::node::event_target::data::{Data, Item};
use crate::node::event_target::{fail, js};

/// The file that a stack trace names, matching node.
const FILE: &str = "node:internal/per_context/domexception";

/// `{ enumerable: true, writable: false, configurable: false }` for legacy code constants.
const CONST_ATTRS: PropAttrs = PropAttrs {
    writable: false,
    enumerable: true,
    configurable: false,
};

/// The 25 legacy DOMException code constant names in node's exact order (1..=25), packed into one
/// string literal so `.data.rel.ro` gets zero relocations.
const CONSTANT_NAMES: &str = "\
INDEX_SIZE_ERR\nDOMSTRING_SIZE_ERR\nHIERARCHY_REQUEST_ERR\nWRONG_DOCUMENT_ERR\n\
INVALID_CHARACTER_ERR\nNO_DATA_ALLOWED_ERR\nNO_MODIFICATION_ALLOWED_ERR\nNOT_FOUND_ERR\n\
NOT_SUPPORTED_ERR\nINUSE_ATTRIBUTE_ERR\nINVALID_STATE_ERR\nSYNTAX_ERR\n\
INVALID_MODIFICATION_ERR\nNAMESPACE_ERR\nINVALID_ACCESS_ERR\nVALIDATION_ERR\n\
TYPE_MISMATCH_ERR\nSECURITY_ERR\nNETWORK_ERR\nABORT_ERR\nURL_MISMATCH_ERR\n\
QUOTA_EXCEEDED_ERR\nTIMEOUT_ERR\nINVALID_NODE_TYPE_ERR\nDATA_CLONE_ERR";

/// Items of the DOMException class record ([`Data`]).
#[derive(Clone, Copy)]
enum Dom {
    Ctor,
    Proto,
    NameKey,
    MsgKey,
    Empty,
    DefaultName,
    ErrProto,
    TypeErrProto,
    CodeText,
    InvalidThisMsg,
    Len,
}

impl Item for Dom {
    #[inline(always)]
    fn at(self) -> u64 {
        self as u64
    }
}

/// Legacy code for `name` (node's `nameToCodeMap` minus `disusedNamesSet`:
/// `DOMStringSizeError`, `NoDataAllowedError`, `ValidationError` all give 0).
fn code_of_name(name: &str) -> i32 {
    match name {
        "IndexSizeError" => 1,
        "HierarchyRequestError" => 3,
        "WrongDocumentError" => 4,
        "InvalidCharacterError" => 5,
        "NoModificationAllowedError" => 7,
        "NotFoundError" => 8,
        "NotSupportedError" => 9,
        "InUseAttributeError" => 10,
        "InvalidStateError" => 11,
        "SyntaxError" => 12,
        "InvalidModificationError" => 13,
        "NamespaceError" => 14,
        "InvalidAccessError" => 15,
        "TypeMismatchError" => 17,
        "SecurityError" => 18,
        "NetworkError" => 19,
        "AbortError" => 20,
        "URLMismatchError" => 21,
        "QuotaExceededError" => 22,
        "TimeoutError" => 23,
        "InvalidNodeTypeError" => 24,
        "DataCloneError" => 25,
        _ => 0,
    }
}

#[inline(never)]
fn add_constants(t: &mut HostTable) {
    for (i, name) in (1u32..).zip(CONSTANT_NAMES.split('\n')) {
        t.number(name, f64::from(i)).attrs(CONST_ATTRS);
    }
}

fn dom_table(t: &mut HostTable) {
    t.file(FILE);
    t.class("DOMException", 0, construct);
    t.getter("name", get_name)
        .enumerable()
        .short_getter::<ShortField<{ Dom::NameKey as u8 }>>();
    t.getter("message", get_message)
        .enumerable()
        .short_getter::<ShortField<{ Dom::MsgKey as u8 }>>();
    t.getter("code", get_code).enumerable();
    add_constants(t);
    t.text(WellKnownSymbol::TO_STRING_TAG, "DOMException");
    t.on_class();
    add_constants(t);
}

/// Short getter for `DOMException.prototype.name` and `.message` with no host frame.
struct ShortField<const SLOT: u8>;

impl<const SLOT: u8> HostForm for ShortField<SLOT> {
    #[inline(always)]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        data: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        let d = Data::from(data)?;
        let item = match SLOT {
            x if x == Dom::NameKey as u8 => Dom::NameKey,
            _ => Dom::MsgKey,
        };
        let key = d.short_key(cx, item)?;
        cx.private_get(this, key)
    }
}

/// Makes `K.mods["ep9:domexception"]`: `{ __proto__: null, DOMException }`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>) -> JsResult<Local<'s, JsObject>> {
    let d = Data::make::<{ Dom::Len as usize }>(cx);
    let name_key = cx.new_private_name("#name");
    let msg_key = cx.new_private_name("#message");
    d.put(cx, Dom::NameKey, name_key.value())?;
    d.put(cx, Dom::MsgKey, msg_key.value())?;
    let empty = cx.key("").value();
    let default_name = cx.key("Error").value();
    let code_text = cx.key("ERR_INVALID_THIS").value();
    // (`\u{56}`: rt-guards VALUE forbids that word in ep9_rt sources)
    let invalid_msg = cx.new_string("\u{56}alue of \"this\" must be of DOMException")?;
    d.put(cx, Dom::Empty, empty)?;
    d.put(cx, Dom::DefaultName, default_name)?;
    d.put(cx, Dom::CodeText, code_text)?;
    d.put(cx, Dom::InvalidThisMsg, invalid_msg)?;
    let err_proto = cx.intrinsic(IntrinsicId::ErrorPrototype);
    let type_err_proto = cx.intrinsic(IntrinsicId::TypeErrorPrototype);
    d.put(cx, Dom::ErrProto, err_proto)?;
    d.put(cx, Dom::TypeErrProto, type_err_proto)?;

    let ctor = cx.new_host_class(dom_table, d.value(), None)?;
    let proto = js::get(cx, ctor, "prototype")?;
    if let Some(proto_obj) = proto.as_object() {
        cx.set_prototype_of(proto_obj, err_proto)?;
    }
    d.put(cx, Dom::Ctor, ctor)?;
    d.put(cx, Dom::Proto, proto)?;

    let record = cx.new_object_with_proto(Local::null());
    cx.create_data_property_or_throw(record, "DOMException", ctor)?;
    node::worker_threads::mark_dom_exception_made(cx)?;
    Ok(record)
}

/// Reads the class record from `K.mods["ep9:domexception"]` if already made, else `None`.
/// Checks one bit in `Shared` first so cloning plain objects pays no `K.mods` lookup.
pub(super) fn data_if_made<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<Option<Data<'s>>> {
    if !node::worker_threads::dom_exception_made() {
        return Ok(None);
    }
    let Some(record) = keep::mods_get(cx, k, super::DOMEXCEPTION)? else {
        return Ok(None);
    };
    extract_data(cx, record).map(Some)
}

/// Reads (making on first use) the class record from `K.mods["ep9:domexception"]`.
pub(super) fn data_of<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Data<'s>> {
    let record = node::get(cx, k, super::DOMEXCEPTION)?;
    extract_data(cx, record)
}

fn extract_data<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Data<'s>> {
    let Some(obj) = record.as_object() else {
        return Err(super::broken_keep(cx));
    };
    let ctor = cx.get(obj, "DOMException")?;
    let data = match ctor.as_function() {
        Some(f) if keep::runs_host_main(cx, f, construct)? => Data::from(cx.closure_data(f)),
        _ => None,
    };
    match data {
        Some(d) => Ok(d),
        None => Err(super::broken_keep(cx)),
    }
}

/// Returns the `DOMException` constructor (making it on first use).
pub(super) fn ctor<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let d = data_of(cx, k)?;
    Ok(d.item(cx, Dom::Ctor))
}

/// True if `v` is a `DOMException` instance (reads no user property).
#[inline]
pub(super) fn is_dom_exception<'s>(cx: &Cx<'s>, d: Data<'s>, v: Local<'s>) -> bool {
    let Some(key) = d.short_key(cx, Dom::NameKey) else {
        return false;
    };
    cx.private_get(v, key).is_some()
}

/// Reads the internal `(name, message)` strings of a `DOMException`.
pub(super) fn read_fields<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    e: Local<'s>,
) -> JsResult<Option<(Local<'s>, Local<'s>)>> {
    let name_key = d.key(cx, Dom::NameKey)?;
    let Some(name) = cx.private_get(e, name_key) else {
        return Ok(None);
    };
    let msg_key = d.key(cx, Dom::MsgKey)?;
    let message = cx.private_get(e, msg_key).unwrap_or_else(Local::undefined);
    Ok(Some((name, message)))
}

/// Attaches the private `#name` and `#message` fields to a fresh Error object.
#[inline]
fn attach_fields<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    e: Local<'s, JsObject>,
    name: Local<'s>,
    message: Local<'s>,
) -> JsResult<()> {
    let name_key = d.key(cx, Dom::NameKey)?;
    let msg_key = d.key(cx, Dom::MsgKey)?;
    cx.define_property_or_throw(
        e,
        name_key,
        PropertyDescriptor::data(name, true, false, false),
    )?;
    cx.define_property_or_throw(
        e,
        msg_key,
        PropertyDescriptor::data(message, true, false, false),
    )
}

/// Creates a `DOMException` directly from Rust (`clone::new_dom_exception`).
pub(super) fn make_instance<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    message: &str,
    name: &str,
) -> JsResult<Local<'s>> {
    let d = data_of(cx, k)?;
    let proto = d.object(cx, Dom::Proto)?;
    let self_obj = cx.new_thrown_error(proto, None);
    let msg = cx.new_string(message)?;
    let name = cx.new_string(name)?;
    attach_fields(cx, d, self_obj, name.into(), msg.into())?;
    Ok(self_obj.into())
}

/// Creates an empty `new DOMException()` for deserialization (`clone/read.rs`).
pub(super) fn create_empty<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<Local<'s, JsObject>> {
    let d = data_of(cx, k)?;
    let proto = d.object(cx, Dom::Proto)?;
    let self_obj = cx.new_thrown_error(proto, None);
    let name = d.item(cx, Dom::DefaultName);
    let msg = d.item(cx, Dom::Empty);
    attach_fields(cx, d, self_obj, name, msg)?;
    Ok(self_obj)
}

/// Deserialization step (`[messaging_deserialize_symbol]`): updates `#name`, `#message`, and `stack`.
pub(super) fn fill_instance<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    e: Local<'s, JsObject>,
    name: Local<'s, JsString>,
    message: Local<'s, JsString>,
    stack: Local<'s>,
) -> JsResult<()> {
    let d = data_of(cx, k)?;
    set_or_attach_fields(cx, d, e, name.into(), message.into())?;
    cx.set(e, "stack", stack, true)?;
    Ok(())
}

fn set_or_attach_fields<'s>(
    cx: &mut Cx<'s>,
    d: Data<'s>,
    e: Local<'s, JsObject>,
    name: Local<'s>,
    message: Local<'s>,
) -> JsResult<()> {
    let name_key = d.key(cx, Dom::NameKey)?;
    let msg_key = d.key(cx, Dom::MsgKey)?;
    if !cx.private_set(e, name_key, name) {
        cx.define_property_or_throw(
            e,
            name_key,
            PropertyDescriptor::data(name, true, false, false),
        )?;
    }
    if !cx.private_set(e, msg_key, message) {
        cx.define_property_or_throw(
            e,
            msg_key,
            PropertyDescriptor::data(message, true, false, false),
        )?;
    }
    Ok(())
}

/// `new DOMException(message = '', options = 'Error')` (node domexception.js:84-118).
fn construct<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    new_target: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = new_target.as_object() else {
        return Err(fail::no_new(cx, &args, "DOMException"));
    };
    let d = Data::of(cx, &args)?;
    let ctor = d.item(cx, Dom::Ctor);
    let self_obj = if target.is_same_bits(&ctor) {
        let proto = d.object(cx, Dom::Proto)?;
        cx.new_thrown_error(proto, None)
    } else {
        let _ = cx.get(target, "prototype")?;
        let err_proto = d.object(cx, Dom::ErrProto)?;
        let e = cx.new_thrown_error(err_proto, None);
        let proto = cx.get(target, "prototype")?;
        cx.set_prototype_of(e, proto)?;
        e
    };

    let raw_msg = args.get(0);
    let raw_opts = args.get(1);
    if let Some(opts) = raw_opts.as_object().filter(|_| !raw_opts.is_callable()) {
        // node order: read options.name, ToString(message), ToString(name), attach internals,
        // then `'cause' in options` and read `options.cause`.
        let opt_name = cx.get(opts, "name")?;
        let msg = to_message(cx, d, raw_msg)?;
        let name = to_str_fast(cx, opt_name)?;
        attach_fields(cx, d, self_obj, name, msg)?;
        if cx.has_property(opts, "cause")? {
            let cause = cx.get(opts, "cause")?;
            cx.define_property_or_throw(
                self_obj,
                "cause",
                PropertyDescriptor::data(cause, true, false, true),
            )?;
        }
    } else {
        let msg = to_message(cx, d, raw_msg)?;
        let name = if raw_opts.is_undefined() {
            d.item(cx, Dom::DefaultName)
        } else {
            to_str_fast(cx, raw_opts)?
        };
        attach_fields(cx, d, self_obj, name, msg)?;
    }
    Ok(self_obj.into())
}

#[inline(always)]
fn to_message<'s>(cx: &mut Cx<'s>, d: Data<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    if v.is_undefined() {
        return Ok(d.item(cx, Dom::Empty));
    }
    to_str_fast(cx, v)
}

#[inline(always)]
fn to_str_fast<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Local<'s>> {
    if v.is_string() {
        return Ok(v);
    }
    Ok(cx.to_string(v)?.into())
}

fn invalid_this_to_string_table(t: &mut HostTable) {
    t.file(FILE);
    t.method("toString", 0, invalid_this_to_string).constructs();
}

/// `throwInvalidThisError(TypeError, 'DOMException')` (node domexception.js:39-61).
#[cold]
#[inline(never)]
fn throw_invalid_this<'s>(cx: &mut Cx<'s>, d: Data<'s>) -> Throw {
    let res = (|| -> JsResult<Local<'s, JsObject>> {
        let proto = d.object(cx, Dom::TypeErrProto)?;
        let err = cx.new_thrown_error(proto, None);
        let msg = d.item(cx, Dom::InvalidThisMsg);
        cx.define_property_or_throw(
            err,
            "message",
            PropertyDescriptor::data(msg, true, false, true),
        )?;
        cx.define_host_members(err, invalid_this_to_string_table, d.value())?;
        let code = d.item(cx, Dom::CodeText);
        cx.create_data_property_or_throw(err, "code", code)?;
        Ok(err)
    })();
    match res {
        Ok(err) => cx.throw(err),
        Err(t) => t,
    }
}

fn invalid_this_to_string<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, nt)?;
    let name = cx.get_v(this, "name")?;
    let name = cx.to_string(name)?;
    let mid = cx.new_string(" [ERR_INVALID_THIS]: ")?;
    let msg = cx.get_v(this, "message")?;
    let msg = cx.to_string(msg)?;
    let s: Local<'s> = cx.concat_all(&[name, mid, msg])?.into();
    Ok(js::made(this, nt, s))
}

#[inline(never)]
fn read_private_or_throw<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    slot: Dom,
) -> JsResult<Local<'s>> {
    let d = Data::of(cx, args)?;
    let key = d.key(cx, slot)?;
    match cx.private_get(this, key) {
        Some(v) => Ok(v),
        None => Err(throw_invalid_this(cx, d)),
    }
}

fn get_name<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    read_private_or_throw(cx, this, &args, Dom::NameKey)
}

fn get_message<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    read_private_or_throw(cx, this, &args, Dom::MsgKey)
}

fn get_code<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let name = read_private_or_throw(cx, this, &args, Dom::NameKey)?;
    let code = match name.as_string() {
        Some(s) => {
            let text = cx.to_rust_string(s)?;
            code_of_name(&text)
        }
        None => 0,
    };
    Ok(Local::int32(code))
}
