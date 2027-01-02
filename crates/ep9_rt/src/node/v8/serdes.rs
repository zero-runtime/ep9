//! `v8.Serializer`, `v8.Deserializer` and what is made of them: a port of node's src/node_serdes.cc and of the classes
//! of lib/v8.js (v24.22.1, MIT: `THIRD-PARTY-LICENSE`, "Node.js") on the writer and the reader of `crate::clone`.
//!
//! ```text
//!  ser.writeValue(v) ─► Writer::for_v8 ── a view, a MessagePort ─► Writer::pause ─► ser._writeHostObject(o)
//!        ▲                     │                                                         │ writeUint32 ..
//!        └── the record of ser: bytes, ids ◄───────────────── Writer::resume ◄───────────┘
//! ```
//!
//! | What | Where it is between two calls |
//! |---|---|
//! | the bytes | an ArrayBuffer with room, which no program sees |
//! | the ids of the objects | a Map (a serializer), an Array (a deserializer) |
//!
//! `v8.serialize(v)` with the class as node has it needs no object and no record: the writer puts the views in.

use ep9_vm::{
    Args, Cx, ErrorKind, HostTable, IntrinsicId, JsArray, JsObject, JsResult, Local, ObjectClass,
    Throw,
};

use super::super::buffer::{self, ViewBytes};
use super::super::event_target::data::{Data, Item};
use super::super::event_target::js;
use super::super::{get, inspect, throw_code};
use crate::clone::{self, Writer};

/// The items of the record of the 4 classes.
#[derive(Clone, Copy)]
pub(super) enum Sd {
    K,
    /// The private name of a serializer: its value is its record.
    OutName,
    InName,
    Serializer,
    Deserializer,
    DefaultSerializer,
    DefaultDeserializer,
    Len,
}

impl Item for Sd {
    #[inline(always)]
    fn at(self) -> u64 {
        self as u64
    }
}

// ---- the record of a serializer ----------------------------------------------------------------------------

const BYTES: u64 = 0;
const LEN: u64 = 1;
const OUT_IDS: u64 = 2;
const OUT_NEXT: u64 = 3;
const TRANSFER: u64 = 4;
const VIEWS: u64 = 5;
const OUT_LEN: usize = 6;

/// What a serializer keeps between two values.
#[derive(Clone, Copy)]
pub(crate) struct SerState<'s> {
    pub(crate) ids: Option<Local<'s, JsObject>>,
    pub(crate) next_id: u32,
    /// How many bytes it has.
    pub(crate) len: usize,
    pub(crate) transfer: Option<Local<'s, JsObject>>,
}

/// The serializer that a [`Writer`] works for.
#[derive(Clone, Copy)]
pub(crate) struct SerHost<'s> {
    data: Data<'s>,
    /// undefined: `v8.serialize`, which has no object.
    this: Local<'s>,
    state: Option<Local<'s, JsArray>>,
    /// `_setTreatArrayBufferViewsAsHostObjects(true)`.
    pub(crate) views: bool,
    /// `_writeHostObject` is the one of `DefaultSerializer`.
    native: bool,
}

fn place<'s>(cx: &Cx<'s>, state: Local<'s, JsArray>, at: u64) -> Local<'s> {
    cx.dense_element(state, at).unwrap_or(Local::undefined())
}

fn put<'s>(
    cx: &mut Cx<'s>,
    state: Local<'s, JsArray>,
    at: u64,
    v: impl Into<Local<'s>>,
) -> JsResult<()> {
    let v = v.into();
    match cx.set_dense_item(state, at, v) {
        true => Ok(()),
        false => cx.create_data_property_index_or_throw(state, at, v),
    }
}

fn count_at(cx: &Cx<'_>, state: Local<'_, JsArray>, at: u64) -> u64 {
    place_number(cx, state, at) as u64
}

fn place_number(cx: &Cx<'_>, state: Local<'_, JsArray>, at: u64) -> f64 {
    let v = cx.dense_element(state, at);
    v.and_then(|v| v.as_number()).unwrap_or(0.0)
}

fn kept<'s>(cx: &Cx<'s>, state: Local<'s, JsArray>) -> SerState<'s> {
    SerState {
        ids: place(cx, state, OUT_IDS).as_object(),
        next_id: count_at(cx, state, OUT_NEXT) as u32,
        len: count_at(cx, state, LEN) as usize,
        transfer: place(cx, state, TRANSFER).as_object(),
    }
}

/// Puts `bytes` behind those of the serializer.
fn append<'s>(cx: &mut Cx<'s>, state: Local<'s, JsArray>, bytes: &[u8]) -> JsResult<()> {
    if bytes.is_empty() {
        return Ok(());
    }
    let len = count_at(cx, state, LEN);
    let end = len + bytes.len() as u64;
    let old = place(cx, state, BYTES).as_object();
    let room = match old {
        Some(b) => cx.array_buffer_byte_length(b)?,
        None => 0,
    };
    let buffer = match old {
        Some(b) if end <= room => b,
        _ => {
            let proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
            let new = cx.allocate_array_buffer(proto, (end * 2).max(64), None)?;
            if let Some(old) = old {
                let mut all = Vec::with_capacity(len as usize);
                cx.read_buffer_bytes(old, 0, len, &mut all)?;
                cx.write_buffer_bytes(new, 0, &all)?;
            }
            put(cx, state, BYTES, new)?;
            new
        }
    };
    cx.write_buffer_bytes(buffer, len, bytes)?;
    put(cx, state, LEN, Local::number(end as f64))
}

/// A number as V8's `WriteVarint`.
fn varint(mut n: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let b = (n & 0x7F) as u8;
        n >>= 7;
        if n == 0 {
            out.push(b);
            return out;
        }
        out.push(b | 0x80);
    }
}

fn coded(cx: &mut Cx<'_>, text: &str) -> Throw {
    throw_code(cx, ErrorKind::TypeError, text, "ERR_INVALID_ARG_TYPE")
}

/// The type of a view in the bytes of `DefaultSerializer` (`arrayBufferViewTypeToIndex`).
fn index_of(element: Option<u8>) -> u32 {
    match element {
        None => 9,
        Some(e @ 0..=6) => u32::from(e),
        Some(7) => 11,
        Some(8) => 12,
        Some(9) => 13,
        Some(10) => 7,
        Some(_) => 8,
    }
}

const BUFFER: u32 = 10;

/// The element of such a type; `None` for a DataView and a Buffer. An `Err` is a type that node does not know.
fn element_of(index: u32) -> Result<Option<u8>, ()> {
    Ok(Some(match index {
        0..=6 => index as u8,
        7 => 10,
        8 => 11,
        11 => 7,
        12 => 8,
        13 => 9,
        9 | BUFFER => return Ok(None),
        _ => return Err(()),
    }))
}

const PROTOS: [IntrinsicId; 12] = [
    IntrinsicId::Int8ArrayPrototype,
    IntrinsicId::Uint8ArrayPrototype,
    IntrinsicId::Uint8ClampedArrayPrototype,
    IntrinsicId::Int16ArrayPrototype,
    IntrinsicId::Uint16ArrayPrototype,
    IntrinsicId::Int32ArrayPrototype,
    IntrinsicId::Uint32ArrayPrototype,
    IntrinsicId::BigInt64ArrayPrototype,
    IntrinsicId::BigUint64ArrayPrototype,
    IntrinsicId::Float16ArrayPrototype,
    IntrinsicId::Float32ArrayPrototype,
    IntrinsicId::Float64ArrayPrototype,
];
const SIZES: [u64; 12] = [1, 1, 1, 2, 2, 4, 4, 8, 8, 2, 4, 8];

impl<'s> SerHost<'s> {
    /// `ThrowDataCloneError`.
    pub(crate) fn clone_error(self, cx: &mut Cx<'s>, text: &str) -> Throw {
        let error = (|| {
            let text = cx.new_string(text)?;
            let f = match self.this.is_undefined() {
                true => cx.intrinsic(IntrinsicId::Error).into(),
                false => js::get(cx, self.this, "_getDataCloneError")?,
            };
            js::call(cx, f, self.this, &[text.into()])
        })();
        match error {
            Ok(e) => cx.throw(e),
            Err(t) => t,
        }
    }

    /// `GetSharedArrayBufferId`; `None`: the serializer has no such method.
    pub(crate) fn shared_id(
        self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
    ) -> JsResult<Option<u32>> {
        if self.this.is_undefined() {
            return Ok(None);
        }
        let f = js::get(cx, self.this, "_getSharedArrayBufferId")?;
        if !f.is_callable() {
            return Ok(None);
        }
        let id = js::call(cx, f, self.this, &[o.into()])?;
        Ok(Some(cx.to_uint32(id)?))
    }

    /// `WriteHostObject`. `element`: that of a typed array.
    pub(crate) fn host_object(
        self,
        cx: &mut Cx<'s>,
        w: &mut Writer<'s>,
        o: Local<'s, JsObject>,
        element: Option<u8>,
    ) -> JsResult<()> {
        w.host_tag();
        if self.native {
            let (index, bytes) = default_form(cx, self, o.into(), element)?;
            w.varint(u64::from(index));
            w.varint(bytes.room() as u64);
            return bytes.read_into(cx, w.bytes());
        }
        let Some(state) = self.state else {
            return Ok(());
        };
        let (bytes, now) = w.pause(cx)?;
        self.keep(cx, state, &bytes, now)?;
        let f = js::get(cx, self.this, "_writeHostObject")?;
        if !f.is_callable() {
            let text = clone::describe(cx, o.into())?;
            return Err(self.clone_error(cx, &clone::cannot_clone(&text)));
        }
        js::call(cx, f, self.this, &[o.into()])?;
        w.resume(kept(cx, state));
        Ok(())
    }

    /// What the writer has goes into the record.
    fn keep(
        self,
        cx: &mut Cx<'s>,
        state: Local<'s, JsArray>,
        bytes: &[u8],
        now: SerState<'s>,
    ) -> JsResult<()> {
        append(cx, state, bytes)?;
        let ids = now.ids.map_or(Local::undefined(), Local::from);
        put(cx, state, OUT_IDS, ids)?;
        put(cx, state, OUT_NEXT, Local::number(f64::from(now.next_id)))
    }
}

/// The type and the bytes of a view, as `DefaultSerializer` writes them.
fn default_form<'s>(
    cx: &mut Cx<'s>,
    out: SerHost<'s>,
    o: Local<'s>,
    element: Option<u8>,
) -> JsResult<(u32, ViewBytes<'s>)> {
    let k = out.data.object(cx, Sd::K)?;
    let module = get(cx, k, "node:buffer")?;
    let (class, buffer) = (
        js::get(cx, o, "constructor")?,
        js::get(cx, module, "Buffer")?,
    );
    let index = match js::same(cx, class, buffer) {
        true => BUFFER,
        false if element.is_none() && !cx.is_data_view(o) => {
            let text = inspect::inspect(cx, o, 2)?;
            let text = cx.new_string(&format!("Unserializable host object: {text}"))?;
            let class = match out.this.is_undefined() {
                true => cx.intrinsic(IntrinsicId::Error).into(),
                false => js::get(cx, out.this, "_getDataCloneError")?,
            };
            let e = js::construct(cx, class, &[text.into()])?;
            return Err(cx.throw(e));
        }
        false => index_of(element),
    };
    if let Some(obj) = o.as_object() {
        if cx.is_data_view(obj) {
            let buf = cx.data_view_buffer(obj)?;
            if cx.is_detached_buffer(buf) || cx.data_view_byte_length(obj)?.is_none() {
                return Err(cx.throw_type_error(
                    "Cannot perform get DataView.prototype.byteLength on a detached ArrayBuffer",
                ));
            }
        } else if element.is_some() {
            let buf = cx.typed_array_buffer(obj)?;
            if cx.is_detached_buffer(buf) {
                return Err(
                    cx.throw_type_error("Cannot perform Construct on a detached ArrayBuffer")
                );
            }
        }
    }
    Ok((index, ViewBytes::of(cx, o)?))
}

/// The record of the serializer `this`.
fn out_of<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<(Data<'s>, Local<'s, JsArray>)> {
    record_of(cx, this, args, Sd::OutName)
}

fn record_of<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
    name: Sd,
) -> JsResult<(Data<'s>, Local<'s, JsArray>)> {
    let data = Data::of(cx, args)?;
    let name = data.key(cx, name)?;
    match cx.private_get(this, name).and_then(|r| r.as_array()) {
        Some(r) => Ok((data, r)),
        None => Err(cx.throw_type_error("Illegal invocation")),
    }
}

/// The new object of a class of the program or of this file, with its record.
fn instance<'s>(
    cx: &mut Cx<'s>,
    args: &Args<'s>,
    nt: Local<'s>,
    (class, name): (&str, Sd),
    record: &[Local<'s>],
) -> JsResult<Local<'s, JsObject>> {
    let Some(nt) = nt.as_object() else {
        let text = format!("Class constructor {class} cannot be invoked without 'new'");
        let code = "ERR_CONSTRUCT_CALL_REQUIRED";
        return Err(throw_code(cx, ErrorKind::TypeError, &text, code));
    };
    let data = Data::of(cx, args)?;
    let proto = cx.get_prototype_from_constructor(nt, IntrinsicId::ObjectPrototype)?;
    let name = data.key(cx, name)?;
    let record = cx.new_record(record);
    Ok(cx.new_private_object(proto, name, record))
}

fn new_serializer<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let empty = [Local::undefined(); OUT_LEN];
    Ok(instance(cx, &args, nt, ("Serializer", Sd::OutName), &empty)?.into())
}

fn serializer_table(t: &mut HostTable) {
    t.file(super::FILE);
    t.function_class("Serializer", 0, new_serializer);
    t.method("writeHeader", 0, write_header).enumerable();
    t.method("writeValue", 0, write_value).enumerable();
    t.method("releaseBuffer", 0, release_buffer).enumerable();
    t.method("transferArrayBuffer", 0, out_transfer)
        .enumerable();
    t.method("writeUint32", 0, write_uint32).enumerable();
    t.method("writeUint64", 0, write_uint64).enumerable();
    t.method("writeDouble", 0, write_double).enumerable();
    t.method("writeRawBytes", 0, write_raw_bytes).enumerable();
    t.method("_setTreatArrayBufferViewsAsHostObjects", 0, set_views)
        .enumerable();
}

fn write_header<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = out_of(cx, this, &args)?;
    append(cx, state, &[0xFF, clone::VERSION as u8])?;
    Ok(Local::undefined())
}

fn write_value<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (data, state) = out_of(cx, this, &args)?;
    let f = js::get(cx, this, "_writeHostObject")?;
    let out = SerHost {
        data,
        this,
        state: Some(state),
        views: place(cx, state, VIEWS).as_bool() == Some(true),
        native: f
            .as_function()
            .is_some_and(|f| cx.runs_host(f, write_host_object)),
    };
    let k = data.object(cx, Sd::K)?;
    let mut w = Writer::for_v8(k, out);
    w.resume(kept(cx, state));
    let ended = w.value(cx, args.get(0));
    // (V8 has the bytes before an error too)
    let (bytes, now) = w.pause(cx)?;
    out.keep(cx, state, &bytes, now)?;
    ended?;
    Ok(Local::boolean(true))
}

fn release_buffer<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (data, state) = out_of(cx, this, &args)?;
    let len = count_at(cx, state, LEN);
    let mut bytes = Vec::new();
    if let Some(b) = place(cx, state, BYTES).as_object() {
        cx.read_buffer_bytes(b, 0, len, &mut bytes)?;
    }
    put(cx, state, BYTES, Local::undefined())?;
    put(cx, state, LEN, Local::int32(0))?;
    let k = data.object(cx, Sd::K)?;
    buffer::new_buffer(cx, k, &bytes)
}

fn out_transfer<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = out_of(cx, this, &args)?;
    let id = cx.to_uint32(args.get(0))?;
    if !cx.is_array_buffer(args.get(1)) {
        return Err(coded(cx, "arrayBuffer must be an ArrayBuffer"));
    }
    let map = match place(cx, state, TRANSFER).as_object() {
        Some(map) => map,
        None => {
            let map = cx.new_collection(Local::null(), ObjectClass::Map);
            put(cx, state, TRANSFER, map)?;
            map
        }
    };
    cx.collection_set(
        map,
        ObjectClass::Map,
        args.get(1),
        Local::number(f64::from(id)),
    )?;
    Ok(Local::undefined())
}

fn write_uint32<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = out_of(cx, this, &args)?;
    let n = cx.to_uint32(args.get(0))?;
    append(cx, state, &varint(u64::from(n)))?;
    Ok(Local::undefined())
}

fn write_uint64<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = out_of(cx, this, &args)?;
    let (hi, lo) = (cx.to_uint32(args.get(0))?, cx.to_uint32(args.get(1))?);
    append(cx, state, &varint(u64::from(hi) << 32 | u64::from(lo)))?;
    Ok(Local::undefined())
}

fn write_double<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = out_of(cx, this, &args)?;
    let n = cx.to_number(args.get(0))?;
    append(cx, state, &n.to_le_bytes())?;
    Ok(Local::undefined())
}

fn write_raw_bytes<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = out_of(cx, this, &args)?;
    if !super::super::process::is_view(cx, args.get(0)) {
        return Err(coded(cx, "source must be a TypedArray or a DataView"));
    }
    let bytes = ViewBytes::of(cx, args.get(0))?.read(cx)?;
    append(cx, state, &bytes)?;
    Ok(Local::undefined())
}

fn set_views<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = out_of(cx, this, &args)?;
    let on = cx.to_boolean(args.get(0));
    put(cx, state, VIEWS, Local::boolean(on))?;
    Ok(Local::undefined())
}

fn default_serializer_table(t: &mut HostTable) {
    t.file(super::FILE);
    t.class("DefaultSerializer", 0, new_default_serializer);
    t.method("_writeHostObject", 1, write_host_object);
}

fn new_default_serializer<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if nt.is_undefined() {
        return Err(super::super::event_target::fail::no_new(
            cx,
            &args,
            "DefaultSerializer",
        ));
    }
    let o = cx.construct_super(args.callee(), &[], nt)?;
    let f = js::get(cx, o, "_setTreatArrayBufferViewsAsHostObjects")?;
    js::call(cx, f, o.into(), &[Local::boolean(true)])?;
    Ok(o.into())
}

/// `_writeHostObject(abView)` of a program that calls it.
fn write_host_object<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (data, state) = out_of(cx, this, &args)?;
    let out = SerHost {
        data,
        this,
        state: Some(state),
        views: true,
        native: true,
    };
    let v = args.get(0);
    let element = v.as_object().and_then(|o| cx.typed_array_element(o));
    let (index, bytes) = default_form(cx, out, v, element)?;
    let mut all = varint(u64::from(index));
    all.extend(varint(bytes.room() as u64));
    bytes.read_into(cx, &mut all)?;
    append(cx, state, &all)?;
    Ok(Local::undefined())
}

/// `v8.serialize(value)`.
pub(super) fn serialize<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = super::serdes_of(cx, &args)?;
    let k = data.object(cx, Sd::K)?;
    let class = data.object(cx, Sd::DefaultSerializer)?;
    let proto = cx.get(class, "prototype")?;
    let f = js::get(cx, proto, "_writeHostObject")?;
    if !f
        .as_function()
        .is_some_and(|f| cx.runs_host(f, write_host_object))
    {
        // (a program changed the class)
        let ser = Local::from(js::construct(cx, class.into(), &[])?);
        let f = js::get(cx, ser, "writeHeader")?;
        js::call(cx, f, ser, &[])?;
        let f = js::get(cx, ser, "writeValue")?;
        js::call(cx, f, ser, &[args.get(0)])?;
        let f = js::get(cx, ser, "releaseBuffer")?;
        return js::call(cx, f, ser, &[]);
    }
    let out = SerHost {
        data,
        this: Local::undefined(),
        state: None,
        views: true,
        native: true,
    };
    let mut w = Writer::for_v8(k, out);
    w.header();
    w.value(cx, args.get(0))?;
    let wire = w.finish();
    buffer::new_buffer(cx, k, &wire.bytes)
}

// ---- the record of a deserializer --------------------------------------------------------------------------

const VIEW: u64 = 0;
const POS: u64 = 1;
const VERSION: u64 = 2;
const IN_IDS: u64 = 3;
const IN_NEXT: u64 = 4;
const MOVED: u64 = 5;
const IN_LEN: usize = 6;

/// What a deserializer keeps between two values.
pub(crate) struct DeState<'s> {
    pub(crate) pos: usize,
    pub(crate) ids: Option<Local<'s, JsArray>>,
    pub(crate) next_id: u32,
    pub(crate) moved: Option<Local<'s, JsObject>>,
}

/// The deserializer that a reader works for.
#[derive(Clone, Copy)]
pub(crate) struct DeHost<'s> {
    /// undefined: `v8.deserialize`, which has no object.
    this: Local<'s>,
    state: Local<'s, JsArray>,
    pub(crate) version: u32,
    /// `_readHostObject` is the one of `DefaultDeserializer`.
    pub(crate) native: bool,
}

impl<'s> DeHost<'s> {
    pub(crate) fn load(self, cx: &mut Cx<'s>) -> JsResult<DeState<'s>> {
        let s = self.state;
        Ok(DeState {
            pos: count_at(cx, s, POS) as usize,
            ids: place(cx, s, IN_IDS).as_array(),
            next_id: count_at(cx, s, IN_NEXT) as u32,
            moved: place(cx, s, MOVED).as_object(),
        })
    }

    pub(crate) fn store(
        self,
        cx: &mut Cx<'s>,
        pos: usize,
        ids: Option<Local<'s, JsArray>>,
        next_id: u32,
    ) -> JsResult<()> {
        let s = self.state;
        put(cx, s, POS, Local::number(pos as f64))?;
        let ids = ids.map_or(Local::undefined(), Local::from);
        put(cx, s, IN_IDS, ids)?;
        put(cx, s, IN_NEXT, Local::number(f64::from(next_id)))
    }

    /// `ReadHostObject`; `None`: the deserializer has no such method.
    pub(crate) fn read_host_object(self, cx: &mut Cx<'s>) -> JsResult<Option<Local<'s>>> {
        let f = js::get(cx, self.this, "_readHostObject")?;
        if !f.is_callable() {
            return Ok(None);
        }
        let o = js::call(cx, f, self.this, &[])?;
        match o.is_object() {
            true => Ok(Some(o)),
            false => Err(cx.throw_type_error("readHostObject must return an object")),
        }
    }

    /// The view that `DefaultSerializer` wrote: on the bytes of the program where the place fits its elements, else
    /// on a copy.
    pub(crate) fn default_view(
        self,
        cx: &mut Cx<'s>,
        k: Local<'s, JsObject>,
        index: u32,
        len: u64,
        at: u64,
    ) -> JsResult<Local<'s>> {
        let Ok(element) = element_of(index) else {
            let text = "Cannot read properties of undefined (reading 'BYTES_PER_ELEMENT')";
            return Err(cx.throw_type_error(text));
        };
        let source = place(cx, self.state, VIEW);
        let part = ViewBytes::of(cx, source)?.part(at, at + len);
        if index == BUFFER {
            return buffer::view_of(cx, k, part);
        }
        let size = element.and_then(|e| SIZES.get(usize::from(e)).copied());
        let size = size.unwrap_or(1);
        let (mut buffer, mut offset, _) = part.place();
        if offset % size != 0 {
            let proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
            let bytes = part.read(cx)?;
            buffer = cx.new_array_buffer_with(proto, &bytes)?;
            offset = 0;
        }
        let Some(e) = element else {
            let proto = cx.intrinsic(IntrinsicId::DataViewPrototype);
            return Ok(cx.new_data_view(proto, buffer, offset, Some(len))?.into());
        };
        let proto = PROTOS.get(usize::from(e)).copied();
        let proto = cx.intrinsic(proto.unwrap_or(IntrinsicId::Uint8ArrayPrototype));
        if !len.is_multiple_of(size) {
            let text = format!("Invalid typed array length: {}", len as f64 / size as f64);
            return Err(cx.throw_range_error(&text));
        }
        Ok(cx
            .new_typed_array(proto, e, buffer, offset, Some(len / size))?
            .into())
    }
}

fn deserializer_table(t: &mut HostTable) {
    t.file(super::FILE);
    t.function_class("Deserializer", 1, new_deserializer);
    t.method("readHeader", 0, read_header).enumerable();
    t.method("readValue", 0, read_value).enumerable();
    t.method("getWireFormatVersion", 0, version).enumerable();
    t.method("transferArrayBuffer", 0, in_transfer).enumerable();
    t.method("readUint32", 0, read_uint32).enumerable();
    t.method("readUint64", 0, read_uint64).enumerable();
    t.method("readDouble", 0, read_double).enumerable();
    t.method("_readRawBytes", 0, skip_raw_bytes).enumerable();
    t.method("readRawBytes", 1, read_raw_bytes)
        .enumerable()
        .constructs();
}

fn empty_in<'s>(view: Local<'s>) -> [Local<'s>; IN_LEN] {
    std::array::from_fn(|i| match i as u64 == VIEW {
        true => view,
        false => Local::undefined(),
    })
}

fn new_deserializer<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let view = args.get(0);
    if nt.is_object() && !super::super::process::is_view(cx, view) {
        return Err(coded(cx, "buffer must be a TypedArray or a DataView"));
    }
    let o = instance(cx, &args, nt, ("Deserializer", Sd::InName), &empty_in(view))?;
    cx.set(o, "buffer", view, true)?;
    Ok(o.into())
}

fn in_of<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<(Data<'s>, Local<'s, JsArray>)> {
    record_of(cx, this, args, Sd::InName)
}

/// The first bytes that are not read yet: a number has at most 10.
fn head<'s>(cx: &mut Cx<'s>, state: Local<'s, JsArray>) -> JsResult<Vec<u8>> {
    let pos = count_at(cx, state, POS);
    let view = place(cx, state, VIEW);
    ViewBytes::of(cx, view)?.part(pos, pos + 10).read(cx)
}

fn advance<'s>(cx: &mut Cx<'s>, state: Local<'s, JsArray>, n: u64) -> JsResult<()> {
    let pos = count_at(cx, state, POS) + n;
    put(cx, state, POS, Local::number(pos as f64))
}

fn header_of<'s>(cx: &mut Cx<'s>, state: Local<'s, JsArray>) -> JsResult<()> {
    let bytes = head(cx, state)?;
    let Some((version, n)) = clone::v8_header(&bytes) else {
        return Err(cx.throw_error(ErrorKind::Error, clone::BAD_VERSION));
    };
    put(cx, state, VERSION, Local::number(f64::from(version)))?;
    advance(cx, state, n as u64)
}

fn read_header<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = in_of(cx, this, &args)?;
    header_of(cx, state)?;
    Ok(Local::boolean(true))
}

/// The next value of the deserializer with the record `state`.
fn value_of<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    this: Local<'s>,
    state: Local<'s, JsArray>,
    native: bool,
) -> JsResult<Local<'s>> {
    let view = place(cx, state, VIEW);
    let bytes = ViewBytes::of(cx, view)?.read(cx)?;
    let version = count_at(cx, state, VERSION) as u32;
    let v8 = DeHost {
        this,
        state,
        version,
        native,
    };
    clone::read_v8(cx, k, &bytes, v8)
}

fn read_value<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (data, state) = in_of(cx, this, &args)?;
    let k = data.object(cx, Sd::K)?;
    let f = js::get(cx, this, "_readHostObject")?;
    let native = f
        .as_function()
        .is_some_and(|f| cx.runs_host(f, read_host_object));
    value_of(cx, k, this, state, native)
}

fn version<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = in_of(cx, this, &args)?;
    Ok(Local::number(place_number(cx, state, VERSION)))
}

fn in_transfer<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = in_of(cx, this, &args)?;
    let id = cx.to_uint32(args.get(0))?;
    let b = args.get(1);
    if !cx.is_array_buffer(b) && !cx.is_shared_array_buffer(b) {
        let text = "arrayBuffer must be an ArrayBuffer or SharedArrayBuffer";
        return Err(coded(cx, text));
    }
    let list = match place(cx, state, MOVED).as_object() {
        Some(list) => list,
        None => {
            let list = cx.new_array();
            put(cx, state, MOVED, list)?;
            list.into()
        }
    };
    cx.create_data_property_index_or_throw(list, u64::from(id), b)?;
    Ok(Local::undefined())
}

fn failed(cx: &mut Cx<'_>, name: &str) -> Throw {
    cx.throw_error(ErrorKind::Error, &format!("{name}() failed"))
}

fn read_uint32<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = in_of(cx, this, &args)?;
    let bytes = head(cx, state)?;
    let Some((v, n)) = clone::read_varint(&bytes) else {
        return Err(failed(cx, "ReadUint32"));
    };
    advance(cx, state, n as u64)?;
    Ok(Local::number(f64::from(v)))
}

fn read_uint64<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = in_of(cx, this, &args)?;
    let bytes = head(cx, state)?;
    let Some(last) = bytes.iter().position(|b| b & 0x80 == 0) else {
        return Err(failed(cx, "ReadUint64"));
    };
    let mut v: u64 = 0;
    for (i, b) in (0u32..).zip(bytes.iter().take(last + 1)) {
        v |= u64::from(b & 0x7F).checked_shl(i * 7).unwrap_or(0);
    }
    advance(cx, state, last as u64 + 1)?;
    let list = cx.new_array();
    for (i, half) in [(0, v >> 32), (1, v & 0xFFFF_FFFF)] {
        cx.create_data_property_index_or_throw(list, i, Local::number(half as f64))?;
    }
    Ok(list.into())
}

fn read_double<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = in_of(cx, this, &args)?;
    let bytes = head(cx, state)?;
    let Some(bytes) = bytes.first_chunk::<8>() else {
        return Err(failed(cx, "ReadDouble"));
    };
    advance(cx, state, 8)?;
    Ok(Local::number(f64::from_le_bytes(*bytes)))
}

/// `_readRawBytes(length)`: the place of the bytes, and the reader goes behind them.
fn skip<'s>(cx: &mut Cx<'s>, state: Local<'s, JsArray>, n: Local<'s>) -> JsResult<u64> {
    let n = cx.to_integer_or_infinity(n)?;
    let at = count_at(cx, state, POS);
    let view = place(cx, state, VIEW);
    let all = ViewBytes::of(cx, view)?.room() as u64;
    if n < 0.0 || n > all.saturating_sub(at) as f64 {
        return Err(failed(cx, "ReadRawBytes"));
    }
    advance(cx, state, n as u64)?;
    Ok(at)
}

fn skip_raw_bytes<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, state) = in_of(cx, this, &args)?;
    let at = skip(cx, state, args.get(0))?;
    Ok(Local::number(at as f64))
}

/// `readRawBytes(length)`: a Buffer on the bytes of the program.
fn read_raw_bytes<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let this = js::receiver(cx, this, nt)?;
    let (data, state) = in_of(cx, this, &args)?;
    let at = skip(cx, state, args.get(0))?;
    let end = count_at(cx, state, POS);
    let k = data.object(cx, Sd::K)?;
    let view = place(cx, state, VIEW);
    let part = ViewBytes::of(cx, view)?.part(at, end);
    let b = buffer::view_of(cx, k, part)?;
    Ok(js::made(this, nt, b))
}

fn default_deserializer_table(t: &mut HostTable) {
    t.file(super::FILE);
    t.class("DefaultDeserializer", 0, new_default_deserializer);
    t.method("_readHostObject", 0, read_host_object);
}

fn new_default_deserializer<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if nt.is_undefined() {
        return Err(super::super::event_target::fail::no_new(
            cx,
            &args,
            "DefaultDeserializer",
        ));
    }
    Ok(cx
        .construct_super(args.callee(), &[args.get(0)], nt)?
        .into())
}

/// `_readHostObject()` of a program that calls it.
fn read_host_object<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (data, state) = in_of(cx, this, &args)?;
    let k = data.object(cx, Sd::K)?;
    let mut numbers = [0u32; 2];
    for n in &mut numbers {
        let bytes = head(cx, state)?;
        let Some((v, len)) = clone::read_varint(&bytes) else {
            return Err(failed(cx, "ReadUint32"));
        };
        advance(cx, state, len as u64)?;
        *n = v;
    }
    let [index, len] = numbers;
    let at = skip(cx, state, Local::number(f64::from(len)))?;
    let v8 = DeHost {
        this,
        state,
        version: 0,
        native: true,
    };
    v8.default_view(cx, k, index, u64::from(len), at)
}

/// `v8.deserialize(buffer)`.
pub(super) fn deserialize<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = super::serdes_of(cx, &args)?;
    let k = data.object(cx, Sd::K)?;
    let class = data.object(cx, Sd::DefaultDeserializer)?;
    let proto = cx.get(class, "prototype")?;
    let f = js::get(cx, proto, "_readHostObject")?;
    let view = args.get(0);
    if !f
        .as_function()
        .is_some_and(|f| cx.runs_host(f, read_host_object))
    {
        let der = Local::from(js::construct(cx, class.into(), &[view])?);
        let f = js::get(cx, der, "readHeader")?;
        js::call(cx, f, der, &[])?;
        let f = js::get(cx, der, "readValue")?;
        return js::call(cx, f, der, &[]);
    }
    if !super::super::process::is_view(cx, view) {
        return Err(coded(cx, "buffer must be a TypedArray or a DataView"));
    }
    let state = cx.new_record(&empty_in(view));
    header_of(cx, state)?;
    value_of(cx, k, Local::undefined(), state, true)
}

/// Makes the 4 classes.
pub(super) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Data<'s>> {
    let data = Data::make::<{ Sd::Len as usize }>(cx);
    data.put(cx, Sd::K, k)?;
    for (at, name) in [(Sd::OutName, "#serializer"), (Sd::InName, "#deserializer")] {
        let name = cx.new_private_name(name);
        data.put(cx, at, name.value())?;
    }
    let ser = cx.new_host_class(serializer_table, data.value(), None)?;
    let proto = js::get(cx, ser, "prototype")?;
    let proto = cx.to_object(proto)?;
    let error = cx.intrinsic(IntrinsicId::Error);
    cx.set(proto, "_getDataCloneError", error, true)?;
    let der = cx.new_host_class(deserializer_table, data.value(), None)?;
    data.put(cx, Sd::Serializer, ser)?;
    data.put(cx, Sd::Deserializer, der)?;
    let class = cx.new_host_class(default_serializer_table, data.value(), Some(ser))?;
    data.put(cx, Sd::DefaultSerializer, class)?;
    let class = cx.new_host_class(default_deserializer_table, data.value(), Some(der))?;
    data.put(cx, Sd::DefaultDeserializer, class)?;
    Ok(data)
}
