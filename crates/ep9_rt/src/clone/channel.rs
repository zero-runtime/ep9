//! The form of a value on the channel of `child_process.fork` with `serialization: 'advanced'`: a port of node's
//! src/node_ipc_serdes.cc (v24.22.1, MIT: `THIRD-PARTY-LICENSE`, "Node.js") on the writer and the reader of this module.
//! The bytes are those of V8, so ep9 and node can talk to each other.
//!
//! ```text
//!  4 bytes: how many follow (the big end first)   FF 0F   the value
//!  a view          \ 0 type length bytes          (so a Buffer comes as a Buffer)
//!  a MessagePort   \ 1 the value { ...object }
//! ```

use ep9_vm::{Cx, ErrorKind, IntrinsicId, JsObject, JsResult, Local};

use super::read::{Reader, typed_array_proto};
use super::write::{ELEMENT_SIZES, Writer};
use crate::node::{self, buffer, throw_code};
use crate::web;

/// The type of a DataView, and that of a Buffer.
const DATA_VIEW: u32 = 9;
const BUFFER: u32 = 10;
/// The type of each element type (a Table 71 row): `arrayBufferViewTypeToIndex` of lib/v8.js.
const TYPES: [u32; 12] = [0, 1, 2, 3, 4, 5, 6, 11, 12, 13, 7, 8];

/// The bytes of `v` with their length before them.
pub(crate) fn write<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    v: Local<'s>,
) -> JsResult<Vec<u8>> {
    let mut w = Writer::for_channel(k);
    w.header();
    w.value(cx, v)?;
    let mut bytes = w.finish().bytes;
    let count = (bytes.len() as u64 - 4) as u32;
    if let Some(head) = bytes.first_chunk_mut::<4>() {
        *head = count.to_be_bytes();
    }
    Ok(bytes)
}

/// Where the first message of `bytes` is, and where the next begins; `None`: it is not whole yet.
pub(crate) fn next(bytes: &[u8]) -> Option<(std::ops::Range<usize>, usize)> {
    let count = u32::from_be_bytes(*bytes.first_chunk::<4>()?) as usize;
    let end = count.checked_add(4)?;
    (bytes.len() >= end).then_some((4..end, end))
}

/// The value of one message.
pub(crate) fn read<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    bytes: &[u8],
) -> JsResult<Local<'s>> {
    Reader::for_channel(k, bytes).whole(cx)
}

fn bad_state(cx: &mut Cx<'_>, text: &str) -> ep9_vm::Throw {
    throw_code(cx, ErrorKind::Error, text, "ERR_INVALID_STATE")
}

impl<'s> Writer<'s> {
    /// `IPCSerializerDelegate::WriteHostObject` for a view.
    pub(super) fn channel_view(
        &mut self,
        cx: &mut Cx<'s>,
        k: Local<'s, JsObject>,
        o: Local<'s, JsObject>,
        element: Option<u8>,
    ) -> JsResult<()> {
        let module = node::get(cx, k, "node:buffer")?;
        let class = cx.get_v(module, "Buffer")?;
        let own = cx.get(o, "constructor")?;
        let kind = if cx.is_strictly_equal(own, class) {
            BUFFER
        } else {
            let of = |e: u8| TYPES.get(usize::from(e)).copied();
            element.and_then(of).unwrap_or(DATA_VIEW)
        };
        let mut bytes = Vec::new();
        if let Some((store, from, len)) = web::buffer_source(cx, o.into())? {
            cx.read_buffer_bytes(store, from, len, &mut bytes)?;
        }
        self.host(0);
        self.number_of(u64::from(kind));
        self.number_of(bytes.len() as u64);
        self.raw(&bytes);
        Ok(())
    }

    /// The same for another object that is no value of V8: a copy of its own properties.
    pub(super) fn channel_other(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
    ) -> JsResult<()> {
        self.host(1);
        let copy = cx.new_object();
        let keys = cx.own_property_keys(o)?;
        for i in 0..cx.array_length(keys).unwrap_or(0) {
            let key = cx.get_index(keys, i)?;
            if !key.is_string() {
                continue;
            }
            let key = cx.to_property_key(key)?;
            let is_listed = cx.get_own_property(o, key)?.and_then(|p| p.enumerable);
            if is_listed == Some(true) {
                let v = cx.get(o, key)?;
                cx.create_data_property_or_throw(copy, key, v)?;
            }
        }
        self.value(cx, copy.into())
    }
}

impl<'s> Reader<'s, '_> {
    /// `IPCDeserializerDelegate::ReadHostObject`.
    pub(super) fn channel_host(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        match self.varint(cx)? {
            0 => {}
            1 => {
                let v = self.object(cx)?;
                return match v.is_object() {
                    true => Ok(v),
                    false => Err(bad_state(cx, "Host object must be an object")),
                };
            }
            _ => return Err(bad_state(cx, "Invalid host object tag")),
        }
        let (kind, len) = (self.varint(cx)?, self.varint(cx)?);
        let bytes = self.raw(cx, len as usize)?;
        if kind == BUFFER {
            return buffer::new_buffer(cx, self.k, bytes);
        }
        let proto = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
        let store = cx.new_array_buffer_with(proto, bytes)?;
        if kind == DATA_VIEW {
            let proto = cx.intrinsic(IntrinsicId::DataViewPrototype);
            return Ok(cx
                .new_data_view(proto, store, 0, Some(u64::from(len)))?
                .into());
        }
        let Some(row) = TYPES.iter().position(|t| *t == kind) else {
            return Err(bad_state(cx, "Invalid host object type index"));
        };
        let size = ELEMENT_SIZES.get(row).copied().unwrap_or(1);
        let proto = cx.intrinsic(typed_array_proto(row));
        let count = u64::from(len) / size;
        Ok(cx
            .new_typed_array(proto, row as u8, store, 0, Some(count))?
            .into())
    }
}
