//! The deserializer: bytes of the V8 wire format (versions 13 to 15) to a new value in the
//! current realm. The steps follow V8's `ValueDeserializer` (`src/objects/value-serializer.cc`,
//! BSD-3-Clause: THIRD-PARTY-LICENSE, "V8"): the ids (given when an object starts, the error and
//! the host object are named after their parts), the checks of each tag, a view after a buffer.
//!
//! Bad bytes (cut short, an unknown tag, a count that does not match, an id never given, a key
//! that is there twice) give the Error "Unable to deserialize cloned data."; a missing or newer
//! version gives V8's version error. Nothing here panics on any input.

use ep9_vm::{
    Cx, ErrorKind, IntrinsicId, JsArray, JsKey, JsObject, JsResult, JsString, Local, ObjectClass,
    SharedBlockRef, Throw,
};

use crate::node::crypto::native::{self, SharedKey};
use crate::node::v8::serdes;

use super::write::{DATA_VIEW_TAG, ELEMENT_SIZES, VIEW_TAGS};
use super::{
    BAD_DATA, BAD_VERSION, HOST_DOMEXCEPTION, HOST_KEY, HOST_NET, HOST_PORT, HOST_SHARED,
    MAX_DEPTH, MIN_VERSION, VERSION, Wire,
};
use crate::node::net::{self, ClonedNet};
use crate::node::perf_hooks::{self, Histogram};

/// Reads one value from the bytes of `wire` (with the header), whose `u` tags name its blocks;
/// `moved`: a JS array of the transferred ArrayBuffers that the `t` tag names; `ports`: one of the
/// new ports of the transferred ends.
pub(crate) fn read<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    wire: &Wire,
    moved: Option<Local<'s, JsObject>>,
    ports: Option<Local<'s, JsObject>>,
) -> JsResult<Local<'s>> {
    read_with(cx, k, wire, moved, ports, false)
}

/// Like [`read`], for a `MessagePort` moved into a `vm.Context` (`moveMessagePortToContext`):
/// refuses host objects other than `MessagePort` with `ERR_MESSAGE_TARGET_CONTEXT_UNAVAILABLE`.
pub(crate) fn read_in_context<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    wire: &Wire,
    moved: Option<Local<'s, JsObject>>,
    ports: Option<Local<'s, JsObject>>,
) -> JsResult<Local<'s>> {
    read_with(cx, k, wire, moved, ports, true)
}

fn read_with<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    wire: &Wire,
    moved: Option<Local<'s, JsObject>>,
    ports: Option<Local<'s, JsObject>>,
    in_context: bool,
) -> JsResult<Local<'s>> {
    let mut r = Reader::new(k, &wire.bytes);
    (r.sabs, r.keys, r.shared, r.nets) = (&wire.sabs, &wire.keys, &wire.shared, &wire.nets);
    (r.moved, r.ports, r.in_context) = (moved, ports, in_context);
    r.whole(cx)
}

/// The header of the bytes of a `v8.Deserializer`: the version and where the values
/// begin. `None`: a version that V8 does not know, or one that is too old for it (as no header is).
pub(crate) fn v8_header(bytes: &[u8]) -> Option<(u32, usize)> {
    if bytes.first() != Some(&0xFF) {
        return None;
    }
    let (version, n) = read_varint(bytes.get(1..)?)?;
    (MIN_VERSION..=VERSION)
        .contains(&version)
        .then_some((version, n + 1))
}

/// V8's `ReadVarint<uint32_t>`: the number and how many bytes it has.
pub(crate) fn read_varint(bytes: &[u8]) -> Option<(u32, usize)> {
    let mut value = 0;
    for (i, b) in (0u32..).zip(bytes) {
        if i < 5 {
            value |= u32::from(b & 0x7F) << (i * 7);
        }
        if b & 0x80 == 0 || i == 5 {
            return Some((value, i as usize + 1));
        }
    }
    None
}

/// The next value of a `v8.Deserializer`.
pub(crate) fn read_v8<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    bytes: &[u8],
    v8: serdes::DeHost<'s>,
) -> JsResult<Local<'s>> {
    let mut r = Reader::new(k, bytes);
    (r.version, r.v8) = (v8.version, Some(v8));
    r.resume(cx)?;
    let v = r.object(cx)?;
    r.pause(cx)?;
    Ok(v)
}

/// One deserialization. Lives on the native stack.
pub(crate) struct Reader<'s, 'b> {
    pub(super) k: Local<'s, JsObject>,
    data: &'b [u8],
    pos: usize,
    version: u32,
    /// A JS array: id -> object. Made at the first object.
    ids: Option<Local<'s, JsArray>>,
    next_id: u32,
    sabs: &'b [SharedBlockRef],
    keys: &'b [SharedKey],
    shared: &'b [Histogram],
    nets: &'b [ClonedNet],
    moved: Option<Local<'s, JsObject>>,
    ports: Option<Local<'s, JsObject>>,
    depth: u32,
    /// A JS array of the DOMExceptions made (at the first one), and their count.
    hosts: Option<Local<'s, JsObject>>,
    host_count: u64,
    /// Deserializing into a `vm.Context` via `moveMessagePortToContext`.
    in_context: bool,
    /// The value came from another process (`channel.rs`).
    channel: bool,
    /// The reader is that of a `v8.Deserializer`.
    v8: Option<serdes::DeHost<'s>>,
}

impl<'s, 'b> Reader<'s, 'b> {
    fn new(k: Local<'s, JsObject>, data: &'b [u8]) -> Self {
        Reader {
            k,
            data,
            pos: 0,
            version: 0,
            ids: None,
            next_id: 0,
            sabs: &[],
            keys: &[],
            shared: &[],
            nets: &[],
            moved: None,
            ports: None,
            depth: 0,
            hosts: None,
            host_count: 0,
            in_context: false,
            channel: false,
            v8: None,
        }
    }

    /// The reader of a message of another process.
    pub(super) fn for_channel(k: Local<'s, JsObject>, data: &'b [u8]) -> Self {
        let mut r = Reader::new(k, data);
        r.channel = true;
        r
    }

    /// The header and the one value of the bytes.
    pub(super) fn whole(mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        self.header(cx)?;
        let v = self.object(cx)?;
        if self.host_count > 0 {
            self.host_data(cx)?;
        }
        Ok(v)
    }

    fn bad(&mut self, cx: &mut Cx<'s>) -> Throw {
        cx.throw_error(ErrorKind::Error, BAD_DATA)
    }

    /// Takes what a deserializer keeps: the place, the ids and the buffers of `transferArrayBuffer`.
    fn resume(&mut self, cx: &mut Cx<'s>) -> JsResult<()> {
        if let Some(v8) = self.v8 {
            let kept = v8.load(cx)?;
            self.pos = kept.pos;
            self.ids = kept.ids;
            self.next_id = kept.next_id;
            self.moved = kept.moved;
        }
        Ok(())
    }

    fn pause(&mut self, cx: &mut Cx<'s>) -> JsResult<()> {
        match self.v8 {
            Some(v8) => v8.store(cx, self.pos, self.ids, self.next_id),
            None => Ok(()),
        }
    }

    /// The type, the length and the place of the bytes of a view that `DefaultSerializer` wrote.
    fn default_view(&mut self, cx: &mut Cx<'s>) -> JsResult<(u32, u64, u64)> {
        let kind = self.varint(cx)?;
        let len = self.varint(cx)?;
        let at = self.pos as u64;
        self.raw(cx, len as usize)?;
        Ok((kind, u64::from(len), at))
    }

    // ---- bytes -----------------------------------------------------------------------------

    fn byte(&mut self, cx: &mut Cx<'s>) -> JsResult<u8> {
        match self.data.get(self.pos) {
            Some(&b) => {
                self.pos += 1;
                Ok(b)
            }
            None => Err(self.bad(cx)),
        }
    }

    /// `ReadVarint<uint32_t>`: base-128, least significant first; bits past 32 are dropped
    /// (V8 stops after 5 bytes plus one).
    pub(super) fn varint(&mut self, cx: &mut Cx<'s>) -> JsResult<u32> {
        match self.varint_opt() {
            Some(v) => Ok(v),
            None => Err(self.bad(cx)),
        }
    }

    fn varint_opt(&mut self) -> Option<u32> {
        let mut value: u32 = 0;
        let mut shift = 0u32;
        loop {
            let b = *self.data.get(self.pos)?;
            self.pos += 1;
            if shift < 32 {
                value |= u32::from(b & 0x7F) << shift;
                shift += 7;
            } else {
                return Some(value);
            }
            if b & 0x80 == 0 {
                return Some(value);
            }
        }
    }

    fn zigzag(&mut self, cx: &mut Cx<'s>) -> JsResult<i32> {
        let u = self.varint(cx)?;
        Ok(((u >> 1) as i32) ^ -((u & 1) as i32))
    }

    pub(super) fn raw(&mut self, cx: &mut Cx<'s>, len: usize) -> JsResult<&'b [u8]> {
        let end = self.pos.checked_add(len);
        match end.and_then(|e| self.data.get(self.pos..e)) {
            Some(s) => {
                self.pos += len;
                Ok(s)
            }
            None => Err(self.bad(cx)),
        }
    }

    fn double(&mut self, cx: &mut Cx<'s>) -> JsResult<f64> {
        let b = self.raw(cx, 8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(f64::from_le_bytes(a))
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    /// `ReadTag`: the next tag, past `\0` pads.
    fn tag(&mut self, cx: &mut Cx<'s>) -> JsResult<u8> {
        loop {
            let t = self.byte(cx)?;
            if t != 0 {
                return Ok(t);
            }
        }
    }

    /// `PeekTag`: the next tag past pads, not taken.
    fn peek(&self) -> Option<u8> {
        self.data
            .get(self.pos..)
            .and_then(|rest| rest.iter().copied().find(|&b| b != 0))
    }

    /// `ReadHeader`: `FF` and the version; a version off 13..=15 is an error.
    fn header(&mut self, cx: &mut Cx<'s>) -> JsResult<()> {
        if self.data.first() == Some(&0xFF) {
            self.pos = 1;
            if let Some(v) = self.varint_opt() {
                self.version = v;
                if (MIN_VERSION..=VERSION).contains(&v) {
                    return Ok(());
                }
            }
        }
        Err(cx.throw_error(ErrorKind::Error, BAD_VERSION))
    }

    // ---- ids ---------------------------------------------------------------------------------

    fn new_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        id
    }

    fn add(&mut self, cx: &mut Cx<'s>, id: u32, o: Local<'s>) -> JsResult<()> {
        let ids = *self.ids.get_or_insert_with(|| cx.new_array());
        // (an id that comes later than a bigger one was a hole)
        cx.put_element(ids, u64::from(id), o, 4)
    }

    // ---- values ------------------------------------------------------------------------------

    /// `ReadObject`: a value, then a view on it when it is a buffer and `V` follows.
    pub(super) fn object(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        cx.check_native_stack()?;
        if self.depth >= MAX_DEPTH {
            return Err(cx.throw_range_error("Maximum call stack size exceeded"));
        }
        cx.poll_interrupt()?;
        self.depth += 1;
        let r = self.object_inner(cx);
        self.depth -= 1;
        let v = r?;
        if let Some(b) = v.as_object()
            && (cx.is_array_buffer(b) || cx.is_shared_array_buffer(b))
            && self.peek() == Some(b'V')
        {
            self.tag(cx)?;
            return self.view(cx, b);
        }
        Ok(v)
    }

    fn object_inner(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        let t = self.tag(cx)?;
        Ok(match t {
            // kVerifyObjectCount: the count is not used.
            b'?' => {
                self.varint(cx)?;
                return self.object(cx);
            }
            b'_' => Local::undefined(),
            b'0' => Local::null(),
            b'T' => Local::boolean(true),
            b'F' => Local::boolean(false),
            b'I' => Local::number(f64::from(self.zigzag(cx)?)),
            b'U' => Local::number(f64::from(self.varint(cx)?)),
            b'N' => Local::number(self.double(cx)?),
            b'Z' => self.bigint(cx)?,
            b'S' => {
                let len = self.varint(cx)? as usize;
                let text = String::from_utf8_lossy(self.raw(cx, len)?).into_owned();
                cx.new_string(&text)?.into()
            }
            b'"' => self.one_byte(cx)?.into(),
            b'c' => self.two_byte(cx)?.into(),
            b'^' => {
                let id = self.varint(cx)?;
                let Some(ids) = self.ids else {
                    return Err(self.bad(cx));
                };
                match cx.dense_element(ids, u64::from(id)) {
                    Some(o) => o,
                    None => return Err(self.bad(cx)),
                }
            }
            b'o' => self.js_object(cx)?,
            b'a' => self.sparse_array(cx)?,
            b'A' => self.dense_array(cx)?,
            b'D' => self.date(cx)?,
            b'y' | b'x' | b'n' | b'z' | b's' => self.wrapper(cx, t)?,
            b'R' => self.regexp(cx)?,
            b';' => self.collection(cx, ObjectClass::Map)?,
            b'\'' => self.collection(cx, ObjectClass::Set)?,
            b'B' => self.array_buffer(cx, false)?,
            b'~' => self.array_buffer(cx, true)?,
            b't' => self.transferred(cx)?,
            b'u' => self.shared(cx)?,
            b'r' => self.error(cx)?,
            b'\\' => self.host(cx)?,
            _ => return Err(self.bad(cx)),
        })
    }

    fn one_byte(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsString>> {
        let len = self.varint(cx)? as usize;
        let bytes = self.raw(cx, len)?;
        cx.new_string_latin1(bytes)
    }

    fn two_byte(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsString>> {
        let len = self.varint(cx)? as usize;
        if !len.is_multiple_of(2) {
            return Err(self.bad(cx));
        }
        let units: Vec<u16> = self
            .raw(cx, len)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect::<Vec<u16>>();
        cx.new_string_utf16(&units)
    }

    /// `ReadString`: a value that must be a string.
    fn string(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsString>> {
        let v = self.object(cx)?;
        match v.as_string() {
            Some(s) => Ok(s),
            None => Err(self.bad(cx)),
        }
    }

    /// `ReadBigInt`: the bitfield (sign | byte length << 1), then the digits. As V8's
    /// `BigInt::FromSerializedDigits`: the sign with no digit byte is an error (there is no
    /// -0n); the sign with digit bytes that are all 0 gives 0n.
    fn bigint(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        let bitfield = self.varint(cx)?;
        let negative = bitfield & 1 == 1;
        let len = ((bitfield >> 1) & ((1 << 30) - 1)) as usize;
        let bytes = self.raw(cx, len)?;
        if negative && len == 0 {
            return Err(self.bad(cx));
        }
        let mut digits: Vec<u64> = bytes
            .chunks(8)
            .map(|c| {
                let mut a = [0u8; 8];
                for (d, s) in a.iter_mut().zip(c) {
                    *d = *s;
                }
                u64::from_le_bytes(a)
            })
            .collect::<Vec<u64>>();
        while digits.last() == Some(&0) {
            digits.pop();
        }
        if digits.is_empty() {
            return cx.bigint_from_i128(0);
        }
        if let [d] = digits.as_slice() {
            let m = i128::from(*d);
            return cx.bigint_from_i128(if negative { -m } else { m });
        }
        if !negative {
            let s = cx.new_string(&hex_of(&digits))?;
            return cx.to_bigint(s);
        }
        // -m: the two's complement of m in one more digit, read as a signed integer of that
        // width (StringToBigInt takes no sign before 0x).
        digits.push(0);
        let mut carry = true;
        for d in digits.iter_mut() {
            let (v, c) = (!*d).overflowing_add(u64::from(carry));
            *d = v;
            carry = c;
        }
        let bits = digits.len() as u64 * 64;
        let s = cx.new_string(&hex_of(&digits))?;
        let x = cx.to_bigint(s)?;
        cx.bigint_as_int_n(bits, x)
    }

    /// `ReadJSObject`.
    fn js_object(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        let id = self.new_id();
        let o = cx.new_object();
        self.add(cx, id, o.into())?;
        let n = self.properties(cx, o, b'{')?;
        let expected = self.varint(cx)?;
        if n != expected {
            return Err(self.bad(cx));
        }
        Ok(o.into())
    }

    /// `ReadJSObjectProperties`: key, value pairs up to `end`. A key is a string or a Number; a
    /// key that is an own property already is an error.
    fn properties(&mut self, cx: &mut Cx<'s>, o: Local<'s, JsObject>, end: u8) -> JsResult<u32> {
        let mut n: u32 = 0;
        loop {
            match self.peek() {
                None => return Err(self.bad(cx)),
                Some(t) if t == end => {
                    self.tag(cx)?;
                    return Ok(n);
                }
                Some(_) => {}
            }
            let key = match self.name(cx) {
                Some(key) => key,
                None => self.other_key(cx)?,
            };
            let value = self.object(cx)?;
            self.add_property(cx, o, key, value)?;
            n = n.wrapping_add(1);
        }
    }

    // The next 3 are functions of their own: what they keep is not on the native stack while the value of
    // a property is read, so a deep value needs little stack for each level.

    /// Adds the new property `key`.
    #[inline(never)]
    fn add_property(
        &mut self,
        cx: &mut Cx<'s>,
        o: Local<'s, JsObject>,
        key: Local<'s, JsKey>,
        value: Local<'s>,
    ) -> JsResult<()> {
        // (true: the key is new, and the property is there now)
        if cx.json_member(o, key, value)
            || !cx.has_own_property(o, key)? && cx.create_data_property(o, key, value)?
        {
            return Ok(());
        }
        Err(self.bad(cx))
    }

    #[inline(never)]
    fn other_key(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s, JsKey>> {
        let key = self.object(cx)?;
        if !key.is_string() && !key.is_number() {
            return Err(self.bad(cx));
        }
        cx.to_property_key(key)
    }

    /// A key that is a short ASCII name: straight from its bytes, with no string. `None`: nothing is
    /// read (a digit in front: it can be an array index).
    #[inline(never)]
    fn name(&mut self, cx: &mut Cx<'s>) -> Option<Local<'s, JsKey>> {
        let [b'"', len @ 1..=127, rest @ ..] = self.data.get(self.pos..)? else {
            return None;
        };
        let bytes = rest.get(..usize::from(*len))?;
        if !bytes.is_ascii() || bytes.first()?.is_ascii_digit() {
            return None;
        }
        let text = core::str::from_utf8(bytes).ok()?;
        self.pos += 2 + bytes.len();
        Some(cx.key(text))
    }

    /// `ReadSparseJSArray`.
    fn sparse_array(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        let length = self.varint(cx)?;
        let id = self.new_id();
        let a = cx.new_array_of_length(length);
        self.add(cx, id, a.into())?;
        let n = self.properties(cx, a.into(), b'@')?;
        let expected_n = self.varint(cx)?;
        let expected_length = self.varint(cx)?;
        if n != expected_n || length != expected_length {
            return Err(self.bad(cx));
        }
        Ok(a.into())
    }

    /// `ReadDenseJSArray`: `length` elements (`-` a hole), then the other properties.
    fn dense_array(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        let length = self.varint(cx)?;
        // As V8: no array longer than the bytes left.
        if length as usize > self.remaining() {
            return Err(self.bad(cx));
        }
        let id = self.new_id();
        let a = cx.new_array_of_length(length);
        self.add(cx, id, a.into())?;
        for i in 0..length {
            if self.peek() == Some(b'-') {
                self.tag(cx)?;
                continue;
            }
            let e = self.object(cx)?;
            cx.put_element(a, u64::from(i), e, u64::from(length))?;
        }
        let n = self.properties(cx, a.into(), b'$')?;
        let expected_n = self.varint(cx)?;
        let expected_length = self.varint(cx)?;
        if n != expected_n || length != expected_length {
            return Err(self.bad(cx));
        }
        Ok(a.into())
    }

    /// `ReadJSDate`: the time value, TimeClip'd.
    fn date(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        let t = self.double(cx)?;
        let id = self.new_id();
        let t = if t.is_finite() && t.abs() <= 8.64e15 {
            t.trunc() + 0.0
        } else {
            f64::NAN
        };
        let proto = cx.intrinsic(IntrinsicId::DatePrototype);
        let d = cx.new_object_with_slots(proto, ObjectClass::Date, 1);
        cx.set_slot(d, ObjectClass::Date, 0, Local::number(t))?;
        self.add(cx, id, d.into())?;
        Ok(d.into())
    }

    /// `ReadJSPrimitiveWrapper`.
    fn wrapper(&mut self, cx: &mut Cx<'s>, t: u8) -> JsResult<Local<'s>> {
        let id = self.new_id();
        let (proto, v) = match t {
            b'y' => (IntrinsicId::BooleanPrototype, Local::boolean(true)),
            b'x' => (IntrinsicId::BooleanPrototype, Local::boolean(false)),
            b'n' => (
                IntrinsicId::NumberPrototype,
                Local::number(self.double(cx)?),
            ),
            b'z' => (IntrinsicId::BigIntPrototype, self.bigint(cx)?),
            _ => (IntrinsicId::StringPrototype, self.string(cx)?.into()),
        };
        let proto = cx.intrinsic(proto);
        let w = cx.new_wrapper(proto, v)?;
        self.add(cx, id, w.into())?;
        Ok(w.into())
    }

    /// `ReadJSRegExp`: the source and the flag bits (only the 8 that V8 takes without its
    /// experimental engine: no `l`); a source that does not compile throws its SyntaxError.
    fn regexp(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        let id = self.new_id();
        let source = self.string(cx)?;
        let bits = self.varint(cx)?;
        if bits & !0x1BF != 0 {
            return Err(self.bad(cx));
        }
        let mut flags = String::new();
        for (bit, c) in [
            (128, 'd'),
            (1, 'g'),
            (2, 'i'),
            (4, 'm'),
            (32, 's'),
            (16, 'u'),
            (256, 'v'),
            (8, 'y'),
        ] {
            if bits & bit != 0 {
                flags.push(c);
            }
        }
        let flags = cx.new_string(&flags)?;
        let proto = cx.intrinsic(IntrinsicId::RegExpPrototype);
        let r = cx.regexp_create(proto, source, flags)?;
        self.add(cx, id, r.into())?;
        Ok(r.into())
    }

    /// `ReadJSMap` and `ReadJSSet`: entries up to the end tag (a key -0 becomes +0, as
    /// `Map.prototype.set`), then the count of values.
    fn collection(&mut self, cx: &mut Cx<'s>, class: ObjectClass) -> JsResult<Local<'s>> {
        let map = class == ObjectClass::Map;
        let id = self.new_id();
        let proto = cx.intrinsic(if map {
            IntrinsicId::MapPrototype
        } else {
            IntrinsicId::SetPrototype
        });
        let c = cx.new_collection(proto, class);
        self.add(cx, id, c.into())?;
        let end = if map { b':' } else { b',' };
        let mut n: u32 = 0;
        loop {
            match self.peek() {
                None => return Err(self.bad(cx)),
                Some(t) if t == end => {
                    self.tag(cx)?;
                    break;
                }
                Some(_) => {}
            }
            let mut key = self.object(cx)?;
            if key.as_number() == Some(0.0) {
                key = Local::number(0.0);
            }
            let value = if map { self.object(cx)? } else { key };
            cx.collection_set(c, class, key, value)?;
            n = n.wrapping_add(if map { 2 } else { 1 });
        }
        let expected = self.varint(cx)?;
        if n != expected {
            return Err(self.bad(cx));
        }
        Ok(c.into())
    }

    /// `ReadJSArrayBuffer` (not shared): the byte length (and the maximum), then the bytes.
    fn array_buffer(&mut self, cx: &mut Cx<'s>, resizable: bool) -> JsResult<Local<'s>> {
        let id = self.new_id();
        let len = self.varint(cx)?;
        let max = if resizable {
            let m = self.varint(cx)?;
            if len > m {
                return Err(self.bad(cx));
            }
            Some(u64::from(m))
        } else {
            None
        };
        let bytes = self.raw(cx, len as usize)?;
        let b = super::buffer_with(cx, bytes, max)?;
        self.add(cx, id, b.into())?;
        Ok(b.into())
    }

    /// The entry of the JS array `list` at the index that comes next in the bytes.
    fn listed(
        &mut self,
        cx: &mut Cx<'s>,
        list: Option<Local<'s, JsObject>>,
    ) -> JsResult<Local<'s>> {
        let i = self.varint(cx)?;
        let Some(list) = list else {
            return Err(self.bad(cx));
        };
        if u64::from(i) >= super::array_len(cx, list)? {
            return Err(self.bad(cx));
        }
        cx.get_index(list, u64::from(i))
    }

    /// `ReadTransferredJSArrayBuffer`: the buffer at an index of the transfer list.
    fn transferred(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        let id = self.new_id();
        let b = self.listed(cx, self.moved)?;
        if !cx.is_array_buffer(b) {
            return Err(self.bad(cx));
        }
        self.add(cx, id, b)?;
        Ok(b)
    }

    /// The `u` tag: a new SharedArrayBuffer of this isolate on a block of the message.
    fn shared(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        let id = self.new_id();
        if self.v8.is_some() {
            let b = self.listed(cx, self.moved)?;
            if !cx.is_shared_array_buffer(b) {
                return Err(self.bad(cx));
            }
            self.add(cx, id, b)?;
            return Ok(b);
        }
        let i = self.varint(cx)?;
        let Some(block) = self.sabs.get(i as usize) else {
            return Err(self.bad(cx));
        };
        let proto = cx.intrinsic(IntrinsicId::SharedArrayBufferPrototype);
        let b = cx.new_shared_array_buffer_on_block(proto, block)?;
        self.add(cx, id, b.into())?;
        Ok(b.into())
    }

    /// `ReadJSArrayBufferView` on `buffer`: the view tag, offset, length and (from version 14)
    /// the flags, each checked as V8 does.
    fn view(&mut self, cx: &mut Cx<'s>, buffer: Local<'s, JsObject>) -> JsResult<Local<'s>> {
        let buffer_len = cx.array_buffer_byte_length(buffer)?;
        let tag = self.varint(cx)? as u8;
        let offset = u64::from(self.varint(cx)?);
        let length = u64::from(self.varint(cx)?);
        if offset > buffer_len || length > buffer_len - offset {
            return Err(self.bad(cx));
        }
        let flags = if self.version >= 14 {
            self.varint(cx)?
        } else {
            0
        };
        let id = self.new_id();
        let tracking = flags & 1 == 1;
        let on_rab = flags & 2 == 2;
        let shared = cx.is_shared_array_buffer(buffer);
        let resizable = cx.array_buffer_max_byte_length(buffer)?.is_some();
        // V8's ValidateJSArrayBufferViewFlags.
        if (tracking || on_rab) && (!resizable || (on_rab && shared)) {
            return Err(self.bad(cx));
        }
        if resizable && !shared && !on_rab {
            return Err(self.bad(cx));
        }
        let v = if tag == DATA_VIEW_TAG {
            let proto = cx.intrinsic(IntrinsicId::DataViewPrototype);
            cx.new_data_view(proto, buffer, offset, (!tracking).then_some(length))?
        } else {
            let Some(row) = VIEW_TAGS.iter().position(|&t| t == tag) else {
                return Err(self.bad(cx));
            };
            let size = ELEMENT_SIZES.get(row).copied().unwrap_or(1);
            if offset % size != 0 || length % size != 0 {
                return Err(self.bad(cx));
            }
            let proto = cx.intrinsic(typed_array_proto(row));
            let n = (!tracking).then_some(length / size);
            cx.new_typed_array(proto, row as u8, buffer, offset, n)?
        };
        self.add(cx, id, v.into())?;
        Ok(v.into())
    }

    /// `ReadJSError`, in V8's fixed order: the kind (else Error), `m` the message, `s` the
    /// stack, then the error is made (and gets its id, so the cause can name it), `c` the
    /// cause, `.` the end. The error: the kind's prototype, an own message, the stack (the
    /// string read or undefined) and the cause, both {w, !e, c}.
    fn error(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        let id = self.new_id();
        let mut tag = self.varint(cx)? as u8;
        let kind = match tag {
            b'E' => Some(IntrinsicId::EvalErrorPrototype),
            b'R' => Some(IntrinsicId::RangeErrorPrototype),
            b'F' => Some(IntrinsicId::ReferenceErrorPrototype),
            b'S' => Some(IntrinsicId::SyntaxErrorPrototype),
            b'T' => Some(IntrinsicId::TypeErrorPrototype),
            b'U' => Some(IntrinsicId::UriErrorPrototype),
            _ => None,
        };
        if kind.is_some() {
            tag = self.varint(cx)? as u8;
        }
        let mut message: Option<Local<'s, JsString>> = None;
        if tag == b'm' {
            message = Some(self.string(cx)?);
            tag = self.varint(cx)? as u8;
        }
        let mut stack = Local::undefined();
        if tag == b's' {
            stack = self.string(cx)?.into();
            tag = self.varint(cx)? as u8;
        }
        let proto = cx.intrinsic(kind.unwrap_or(IntrinsicId::ErrorPrototype));
        let e = cx.new_error_object(proto, message);
        let attrs = |v| ep9_vm::PropertyDescriptor::data(v, true, false, true);
        cx.set_stack_value(e, stack);
        self.add(cx, id, e.into())?;
        if tag == b'c' {
            let c = self.object(cx)?;
            cx.define_property_or_throw(e, "cause", attrs(c))?;
            tag = self.varint(cx)? as u8;
        }
        if tag != b'.' {
            return Err(self.bad(cx));
        }
        Ok(e.into())
    }

    /// `ReadHostObject`: ep9's kinds; 1 is a DOMException with its index in the host list (the
    /// next one). As node's `messaging_deserialize_create_object`: a `new DOMException()` now
    /// (it gets its id); its data comes after the value (`host_data`). 2 is a transferred port with its
    /// index.
    fn host(&mut self, cx: &mut Cx<'s>) -> JsResult<Local<'s>> {
        let id = self.new_id();
        if self.channel {
            let o = self.channel_host(cx)?;
            self.add(cx, id, o)?;
            return Ok(o);
        }
        if let Some(v8) = self.v8 {
            let o = if v8.native {
                let (kind, len, at) = self.default_view(cx)?;
                v8.default_view(cx, self.k, kind, len, at)?
            } else {
                self.pause(cx)?;
                let o = v8.read_host_object(cx)?;
                self.resume(cx)?;
                match o {
                    Some(o) => o,
                    None => return Err(self.bad(cx)),
                }
            };
            self.add(cx, id, o)?;
            return Ok(o);
        }
        let kind = self.varint(cx)?;
        if kind == HOST_PORT {
            let port = self.listed(cx, self.ports)?;
            self.add(cx, id, port)?;
            return Ok(port);
        }
        if self.in_context && matches!(kind, HOST_KEY | HOST_SHARED | HOST_NET | HOST_DOMEXCEPTION)
        {
            return Err(crate::node::throw_code(
                cx,
                ErrorKind::Error,
                "A message object could not be deserialized successfully in the target vm.Context",
                "ERR_MESSAGE_TARGET_CONTEXT_UNAVAILABLE",
            ));
        }
        if kind == HOST_KEY {
            let index = self.varint(cx)?;
            let Some(key) = self.keys.get(index as usize) else {
                return Err(self.bad(cx));
            };
            let key = native::open_key(cx, self.k, key)?;
            self.add(cx, id, key)?;
            return Ok(key);
        }
        if kind == HOST_SHARED {
            let at = self.varint(cx)?;
            let Some(h) = self.shared.get(at as usize) else {
                return Err(self.bad(cx));
            };
            let o = perf_hooks::from_wire(cx, self.k, h)?;
            self.add(cx, id, o)?;
            return Ok(o);
        }
        if kind == HOST_NET {
            let at = self.varint(cx)?;
            let Some(item) = self.nets.get(at as usize) else {
                return Err(self.bad(cx));
            };
            let o = net::from_wire(cx, self.k, item)?;
            self.add(cx, id, o)?;
            return Ok(o);
        }
        if kind != HOST_DOMEXCEPTION {
            return Err(self.bad(cx));
        }
        let index = self.varint(cx)?;
        if u64::from(index) != self.host_count {
            return Err(self.bad(cx));
        }
        let e = super::domexception::create_empty(cx, self.k)?;
        let hosts = match self.hosts {
            Some(h) => h,
            None => {
                let h = cx.new_array();
                self.hosts = Some(h.into());
                h.into()
            }
        };
        cx.create_data_property_index_or_throw(hosts, self.host_count, e)?;
        self.host_count += 1;
        self.add(cx, id, e.into())?;
        Ok(e.into())
    }

    /// node's `FinalizeTransferRead` for each DOMException, after the value: its name, message
    /// and stack (any value; a stack can name a DOMException not met before: the list grows),
    /// then `domexception::fill_instance` (node's `[messaging_deserialize_symbol]`).
    #[cold]
    #[inline(never)]
    fn host_data(&mut self, cx: &mut Cx<'s>) -> JsResult<()> {
        let mut i: u64 = 0;
        while i < self.host_count {
            let Some(hosts) = self.hosts else {
                break;
            };
            let e = cx.get_index(hosts, i)?;
            let name = self.string(cx)?;
            let message = self.string(cx)?;
            let stack = self.object(cx)?;
            let Some(e_obj) = e.as_object() else {
                return Err(self.bad(cx));
            };
            super::domexception::fill_instance(cx, self.k, e_obj, name, message, stack)?;
            i += 1;
        }
        Ok(())
    }
}

/// The hex text `0x...` of the digits (least significant first).
fn hex_of(digits: &[u64]) -> String {
    let mut s = String::from("0x");
    for d in digits.iter().rev() {
        s.push_str(&format!("{d:016x}"));
    }
    s
}

/// The prototype of the TypedArray kind of a Table 71 row.
pub(super) fn typed_array_proto(row: usize) -> IntrinsicId {
    match row {
        0 => IntrinsicId::Int8ArrayPrototype,
        1 => IntrinsicId::Uint8ArrayPrototype,
        2 => IntrinsicId::Uint8ClampedArrayPrototype,
        3 => IntrinsicId::Int16ArrayPrototype,
        4 => IntrinsicId::Uint16ArrayPrototype,
        5 => IntrinsicId::Int32ArrayPrototype,
        6 => IntrinsicId::Uint32ArrayPrototype,
        7 => IntrinsicId::BigInt64ArrayPrototype,
        8 => IntrinsicId::BigUint64ArrayPrototype,
        9 => IntrinsicId::Float16ArrayPrototype,
        10 => IntrinsicId::Float32ArrayPrototype,
        _ => IntrinsicId::Float64ArrayPrototype,
    }
}
