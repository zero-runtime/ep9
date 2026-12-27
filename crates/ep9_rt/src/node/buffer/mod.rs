//! `node:buffer` and the global `Buffer` (M4 exit 3: what tsc and prettier call): the functions
//! that do the work, for `lib/buffer.js` (a port of node's `lib/buffer.js`, MIT).
//!
//! ```text
//!  first read of globalThis.Buffer, require("node:buffer"), or a file read with no encoding
//!    get("node:buffer") ─► make: lib/buffer.js (n) ─► { Buffer, exports }
//!                          K.mods["ep9:buffer"]  = the record (an Array: the slots below)
//!                          K.mods["node:buffer"] = the exports
//!
//!  Buffer.from, .byteLength, .concat         ┐  a front (Rust): the usual arguments ─► done here
//!  buf.toString, .write, .copy, .subarray    ┘  anything else ─► the function of lib/buffer.js,
//!                                               with node's checks, steps and errors; it calls
//!  n.slice, n.write, n.copy, n.fill, n.compare, n.indexOf, n.byteLength (here)
//! ```
//!
//! | Rule | |
//! |---|---|
//! | Memory | A place from the script is a number that is cut to the bytes that the view has now ([`ViewBytes`], read after the last step that can run JS), and `Cx::read_buffer_bytes`, `Cx::write_buffer_bytes` and `Cx::copy_buffer_bytes` check the range again against the buffer. A detached or out-of-bounds view has 0 bytes. The bytes of a SharedArrayBuffer are copied before they are used |
//! | The pool | As in node, a small Buffer is a part of one ArrayBuffer of `Buffer.poolSize` bytes: the places are node's, so `buf.byteOffset` and `buf.buffer.byteLength` are too. Nobody can transfer it away (`Cx::make_undetachable`): it holds the bytes of other Buffers |
//! | Limits | A text above the longest string is node's `ERR_STRING_TOO_LONG`, before a byte is read where the length is known from the count of bytes |
//!
//! Not here (no program of the gate calls them): the `read*`/`write*` functions for numbers,
//! `swap16/32/64`, `copyBytesFrom`, `SlowBuffer`, `transcode`, `isUtf8`, `isAscii`, `Blob`, `File`.

mod codec;
mod search;

use ep9_vm::{
    Args, Cx, ErrorKind, HostFn, IntrinsicId, JsObject, JsResult, JsStr, Local, PropertyDescriptor,
    Throw,
};

pub(crate) use self::codec::Enc;
use self::codec::Text;
use self::search::Finder;
use super::{get, k_of, object_of, run_lib, throw_code, util};
use crate::keep;
use crate::web::{buffer_source, slots};

/// The `K.mods` key of the record. Not a module id.
pub(crate) const RECORD: &str = "ep9:buffer";

/// The longest string of ep9 and of node (`buffer.constants.MAX_STRING_LENGTH`), in units.
pub(crate) const MAX_STRING: usize = 0x1FFF_FFE8;
/// `buffer.constants.MAX_LENGTH` of node 24 on a 64-bit system.
const MAX_LENGTH: f64 = 9_007_199_254_740_991.0;

/// The Table 71 row of Uint8 (`ep9_vm` abi/typed.rs).
pub(crate) const UINT8: u8 = 1;

/// The slots of the record. `n.fronts` of `lib/buffer.js` fills it.
const PROTO: u64 = 0;
const POOL: u64 = 1;
const POOL_AT: u64 = 2;
/// `Buffer`, then the key `poolSize`.
const CTOR: u64 = 3;
/// The first of the functions of `lib/buffer.js` behind the fronts, in the order of [`FRONTS`].
const SLOW: u64 = 5;

/// The fronts: name, `length`, function.
const FRONTS: [(&str, u32, HostFn); 7] = [
    ("from", 3, front_from),
    ("byteLength", 2, front_byte_length),
    ("concat", 2, front_concat),
    ("toString", 3, front_to_string),
    ("write", 4, front_write),
    ("copy", 4, front_copy),
    ("subarray", 2, front_subarray),
];

/// The fronts that also run with `new`: node's are ordinary functions, and programs say
/// `new Buffer.from(..)`. Each gives an object, so `new` gives the same one.
const WITH_NEW: [(&str, u32, HostFn); 2] = [("from", 3, front_from), ("concat", 2, front_concat)];

/// The other functions with the record as their data: parts of node's file that use the pool.
const PARTS: [(&str, u32, HostFn); 2] = [
    ("fromString", 2, host_from_string),
    ("allocate", 1, host_allocate),
];

/// Makes the module: the exports of `node:buffer`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let table: [(&str, u32, HostFn); 11] = [
        ("errors", 0, super::event_target::host_errors),
        ("isInsideNodeModules", 0, super::more::host_in_node_modules),
        ("process", 0, super::event_target::host_process),
        ("fronts", 0, host_fronts),
        ("byteLength", 2, host_byte_length),
        ("slice", 4, host_slice),
        ("write", 5, host_write),
        ("copy", 5, host_copy),
        ("compare", 6, host_compare),
        ("fill", 5, host_fill),
        ("indexOf", 6, host_index_of),
    ];
    let n = object_of(cx, &table, k.into())?;
    let types = util::types_object(cx)?;
    cx.create_data_property_or_throw(n, "types", types)?;
    let inspect = cx.new_builtin_closure(super::util_inspect, "inspect", 2, Local::undefined());
    cx.create_data_property_or_throw(n, "inspect", inspect)?;
    for (name, v) in [
        ("kMaxLength", MAX_LENGTH),
        ("kStringMaxLength", MAX_STRING as f64),
    ] {
        cx.create_data_property_or_throw(n, name, Local::number(v))?;
    }
    let f = run_lib(cx, "node:buffer", include_str!("../lib/buffer.js"))?;
    cx.call(f, Local::undefined(), &[n.into()])
}

/// `n.fronts(Buffer, prototype, slow)`: keeps the record, with `slow` (the functions of
/// `lib/buffer.js` by the names of [`FRONTS`]), and gives an object of the fronts and of
/// [`PARTS`].
fn host_fronts<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let k = k_of(cx, &args)?;
    let mut items = [Local::undefined(); SLOW as usize + FRONTS.len()];
    let key = cx.key("poolSize");
    for (slot, v) in items.iter_mut().zip([
        args.get(1),
        Local::undefined(),
        Local::int32(0),
        args.get(0),
        key.into(),
    ]) {
        *slot = v;
    }
    let slow = args.get(2);
    for (slot, (name, _, _)) in items.iter_mut().skip(SLOW as usize).zip(FRONTS) {
        *slot = cx.get_v(slow, name)?;
    }
    let record = cx.new_record(&items);
    keep::mods_set(cx, k, RECORD, record.into())?;
    let out = object_of(cx, &FRONTS, record.into())?;
    for (name, length, f) in WITH_NEW {
        let proto = cx.new_object();
        let f = cx.new_builtin_constructor(f, name, length, record, proto);
        cx.create_data_property_or_throw(out, name, f)?;
    }
    for (name, length, f) in PARTS {
        let f = cx.new_builtin_closure(f, name, length, record);
        cx.create_data_property_or_throw(out, name, f)?;
    }
    Ok(out.into())
}

// ---- the global ----------------------------------------------------------------------------------

/// The slots of the data of the 2 accessor functions of `globalThis.Buffer`: the value, true if
/// there is one, and `K`.
const VALUE: u64 = 0;
const MADE: u64 = 1;
const KEEP: u64 = 2;

/// Defines `globalThis.Buffer`: as in node an accessor (not enumerable, configurable) on a value
/// that a write changes. The module is made at the first read.
pub(crate) fn install<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<()> {
    let data = cx.new_record(&[Local::undefined(), Local::boolean(false), k.into()]);
    let get_fn = cx.new_builtin_closure(global_get, "get", 0, data);
    let set_fn = cx.new_builtin_closure(global_set, "set", 1, data);
    let g = cx.global();
    cx.define_property_or_throw(
        g,
        "Buffer",
        PropertyDescriptor {
            value: None,
            get: Some(get_fn.into()),
            set: Some(set_fn.into()),
            writable: None,
            enumerable: Some(false),
            configurable: Some(true),
        },
    )
}

fn global_get<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    let [value, made] = slots(cx, data, VALUE)?;
    if made.as_bool() == Some(true) {
        return Ok(value);
    }
    let [k] = slots(cx, data, KEEP)?;
    let Some(k) = k.as_object() else {
        return Ok(Local::undefined());
    };
    let exports = get(cx, k, "node:buffer")?;
    let value = cx.get_v(exports, "Buffer")?;
    cx.set_dense_item(data, VALUE, value);
    cx.set_dense_item(data, MADE, Local::boolean(true));
    Ok(value)
}

fn global_set<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let data = cx.closure_data(args.callee());
    cx.set_dense_item(data, VALUE, args.get(0));
    cx.set_dense_item(data, MADE, Local::boolean(true));
    Ok(Local::undefined())
}

// ---- views ---------------------------------------------------------------------------------------

/// The bytes that a view has now.
#[derive(Clone, Copy)]
struct ViewBytes<'s> {
    buffer: Local<'s, JsObject>,
    offset: u64,
    len: u64,
}

impl<'s> ViewBytes<'s> {
    /// The bytes of `v`, an ArrayBufferView (node's C++ check: any other value is its
    /// `ERR_INVALID_ARG_TYPE`). Runs no JS.
    fn of(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<ViewBytes<'s>> {
        if super::process::is_view(cx, v)
            && let Some((buffer, offset, len)) = buffer_source(cx, v)?
        {
            return Ok(ViewBytes {
                buffer,
                offset,
                len,
            });
        }
        Err(throw_code(
            cx,
            ErrorKind::TypeError,
            "argument must be a buffer",
            "ERR_INVALID_ARG_TYPE",
        ))
    }

    /// The bytes of `v` if it is a Uint8Array (a Buffer), or `None`. Runs no JS.
    fn of_uint8(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<ViewBytes<'s>>> {
        if cx.typed_array_element(v) != Some(UINT8) {
            return Ok(None);
        }
        let buffer = cx.typed_array_buffer(v)?;
        // (a view that is out of bounds is at 0, as its byteOffset says)
        let (offset, len) = match cx.typed_array_length(v)? {
            Some(len) => (cx.typed_array_byte_offset(v)?, len),
            None => (0, 0),
        };
        Ok(Some(ViewBytes {
            buffer,
            offset,
            len,
        }))
    }

    /// The part `from..to`, cut to the bytes that are there.
    fn part(self, from: u64, to: u64) -> ViewBytes<'s> {
        let from = from.min(self.len);
        let to = to.clamp(from, self.len);
        ViewBytes {
            buffer: self.buffer,
            offset: self.offset + from,
            len: to - from,
        }
    }

    /// A copy of the bytes.
    fn read(self, cx: &mut Cx<'s>) -> JsResult<Vec<u8>> {
        let mut out: Vec<u8> = Vec::with_capacity(usize::try_from(self.len).unwrap_or(0));
        cx.read_buffer_bytes(self.buffer, self.offset, self.len, &mut out)?;
        Ok(out)
    }

    /// Writes `bytes`, which are at most the bytes of the span, to its start.
    fn write(self, cx: &mut Cx<'s>, bytes: &[u8]) -> JsResult<()> {
        cx.write_buffer_bytes(self.buffer, self.offset, bytes)
    }

    /// The room as a count of bytes in memory.
    fn room(self) -> usize {
        usize::try_from(self.len).unwrap_or(usize::MAX)
    }
}

/// A place or a length from `lib/buffer.js`: a number below 0 or NaN is 0; a fraction is cut off.
fn place(v: Local<'_>) -> u64 {
    // (the cast of a float saturates, and NaN gives 0)
    v.as_number().unwrap_or(0.0) as u64
}

/// The encoding id that `lib/buffer.js` passes.
fn enc_of(v: Local<'_>) -> Enc {
    v.as_int32().and_then(Enc::of_id).unwrap_or(Enc::Utf8)
}

/// The flat text of a string: `f` reads it with no GC point between.
fn with_text<'s, R>(
    cx: &mut Cx<'s>,
    s: Local<'s, ep9_vm::JsString>,
    f: impl FnOnce(JsStr<'_>) -> R,
) -> JsResult<R> {
    let flat = cx.flatten(s)?;
    Ok(f(cx.json_units(flat)))
}

/// node's error of its C++ for a value that is no string.
fn not_a_string(cx: &mut Cx<'_>) -> Throw {
    throw_code(
        cx,
        ErrorKind::TypeError,
        "argument must be a string",
        "ERR_INVALID_ARG_TYPE",
    )
}

// ---- new buffers ---------------------------------------------------------------------------------

/// A new view of the class of `Buffer` on `len` bytes of `buffer`.
fn view<'s>(
    cx: &mut Cx<'s>,
    proto: Local<'s>,
    buffer: Local<'s, JsObject>,
    offset: u64,
    len: u64,
) -> JsResult<Local<'s>> {
    let proto = if proto.is_object() {
        proto
    } else {
        // (user code wrote the record: `K` is open to it)
        cx.intrinsic(IntrinsicId::Uint8ArrayPrototype).into()
    };
    Ok(cx
        .new_typed_array(proto, UINT8, buffer, offset, Some(len))?
        .into())
}

/// A new Buffer of the bytes `bytes`, with its own ArrayBuffer of `room` bytes (not fewer).
fn own<'s>(cx: &mut Cx<'s>, proto: Local<'s>, bytes: &[u8], room: u64) -> JsResult<Local<'s>> {
    let array = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    let len = bytes.len() as u64;
    let buffer = cx.allocate_array_buffer(array, room.max(len), None)?;
    cx.write_buffer_bytes(buffer, 0, bytes)?;
    view(cx, proto, buffer, 0, len)
}

/// `Buffer.prototype`; makes `node:buffer` at the first use.
fn prototype<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    let record = match keep::mods_get(cx, k, RECORD)? {
        Some(r) => r,
        None => {
            get(cx, k, "node:buffer")?;
            keep::mods_get(cx, k, RECORD)?.unwrap_or(Local::undefined())
        }
    };
    let [proto] = slots(cx, record, PROTO)?;
    Ok(proto)
}

/// A Buffer with `bytes`: a file with no size, a digest.
pub(crate) fn new_buffer<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    bytes: &[u8],
) -> JsResult<Local<'s>> {
    let proto = prototype(cx, k)?;
    own(cx, proto, bytes, bytes.len() as u64)
}

/// A Buffer with its own ArrayBuffer of `len` bytes that `fill` writes: the result of
/// `fs.readFileSync`, with no copy. `fill` gives the count of its bytes, the length of the Buffer.
pub(crate) fn filled_buffer<'s, E>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    len: u64,
    fill: impl FnOnce(&mut [u8]) -> Result<usize, E>,
) -> JsResult<Result<Local<'s>, E>> {
    let proto = prototype(cx, k)?;
    let array = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    let buffer = cx.allocate_array_buffer(array, len, None)?;
    match cx.fill_buffer_bytes(buffer, 0, len, fill)? {
        Ok(n) => view(cx, proto, buffer, 0, len.min(n as u64)).map(Ok),
        Err(e) => Ok(Err(e)),
    }
}

/// The pool: a place of `need` bytes in it (node's `allocPool`, `poolOffset` and `createPool`).
/// `need` is less than half of `size`, the pool size of now.
fn pool_place<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    size: u64,
    need: u64,
) -> JsResult<(Local<'s, JsObject>, u64)> {
    let [pool, at] = slots(cx, record, POOL)?;
    let at = place(at);
    if let Some(pool) = pool.as_object().filter(|p| cx.is_array_buffer(*p)) {
        let have = cx.array_buffer_byte_length(pool)?;
        if need <= have.saturating_sub(at) {
            return Ok((pool, at));
        }
    }
    let array = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    let pool = cx.allocate_array_buffer(array, size, None)?;
    cx.make_undetachable(pool)?;
    cx.set_dense_item(record, POOL, pool);
    cx.set_dense_item(record, POOL_AT, Local::int32(0));
    Ok((pool, 0))
}

/// Takes `used` bytes from the place `at` on; the next place is a multiple of 8 (`alignPool`).
fn pool_take<'s>(cx: &mut Cx<'s>, record: Local<'s>, at: u64, used: u64) {
    let next = (at + used).next_multiple_of(8);
    cx.set_dense_item(record, POOL_AT, Local::number(next as f64));
}

/// `Buffer.poolSize` of now, as the size of a pool (a whole number; the script can write it).
fn pool_size<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<u64> {
    let [ctor, key] = slots(cx, record, CTOR)?;
    let v = match (ctor.as_object(), cx.as_key(key)) {
        (Some(ctor), Some(key)) => cx.get(ctor, key)?,
        _ => Local::undefined(),
    };
    // (`>>> 1` in node: a pool of 4 GiB or more is not one)
    Ok(place(v).min(u64::from(u32::MAX)))
}

/// node's `fromStringFast` and `createFromString`: the bytes of a text, in the pool if they are
/// few.
fn from_string<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    s: Local<'s, ep9_vm::JsString>,
    enc: Enc,
) -> JsResult<Local<'s>> {
    let units = cx.string_len(s) as u64;
    let [proto] = slots(cx, record, PROTO)?;
    if units == 0 {
        return own(cx, proto, &[], 0);
    }
    let size = pool_size(cx, record)?;
    let half = size / 2;
    // The room that node asks for: at most 4 bytes per unit, else the true count.
    let need = if units * 4 < half {
        units * 4
    } else if units < half {
        with_text(cx, s, |t| codec::byte_len(t, enc))? as u64
    } else {
        half
    };
    // (the room is an upper limit for base64 and hex)
    let (bytes, room) = with_text(cx, s, |t| {
        let room = codec::byte_len(t, enc);
        (codec::encode(t, enc, room), room as u64)
    })?;
    if need >= half {
        return own(cx, proto, &bytes, room);
    }
    let (pool, at) = pool_place(cx, record, size, need)?;
    cx.write_buffer_bytes(pool, at, &bytes)?;
    let len = bytes.len() as u64;
    let b = view(cx, proto, pool, at, len)?;
    pool_take(cx, record, at, len);
    Ok(b)
}

/// node's `allocate(size)`: `size` bytes with no fixed content.
fn allocate<'s>(cx: &mut Cx<'s>, record: Local<'s>, len: u64) -> JsResult<Local<'s>> {
    let [proto] = slots(cx, record, PROTO)?;
    let size = pool_size(cx, record)?;
    if len > 0 && len < size / 2 {
        let (pool, at) = pool_place(cx, record, size, len)?;
        let b = view(cx, proto, pool, at, len)?;
        pool_take(cx, record, at, len);
        return Ok(b);
    }
    let array = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    let buffer = cx.allocate_array_buffer(array, len, None)?;
    view(cx, proto, buffer, 0, len)
}

/// `fromString(string, enc)` of `lib/buffer.js`.
fn host_from_string<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = args.get(0).as_string() else {
        return Err(not_a_string(cx));
    };
    let record = cx.closure_data(args.callee());
    from_string(cx, record, s, enc_of(args.get(1)))
}

/// `allocate(size)` of `lib/buffer.js`, which checked the number.
fn host_allocate<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    allocate(cx, record, place(args.get(0)))
}

// ---- texts ---------------------------------------------------------------------------------------

/// node's `ERR_STRING_TOO_LONG`.
pub(crate) fn too_long(cx: &mut Cx<'_>) -> Throw {
    throw_code(cx, ErrorKind::Error, &too_long_text(), TOO_LONG)
}

/// The code of [`too_long`].
pub(crate) const TOO_LONG: &str = "ERR_STRING_TOO_LONG";

/// The message of [`too_long`].
pub(crate) fn too_long_text() -> String {
    format!("Cannot create a string longer than 0x{MAX_STRING:x} characters")
}

/// The text of the bytes of `span` in `enc`.
fn text_of<'s>(cx: &mut Cx<'s>, span: ViewBytes<'s>, enc: Enc) -> JsResult<Local<'s>> {
    let known = codec::text_len(span.room(), enc);
    if known.is_some_and(|n| n.is_none_or(|n| n > MAX_STRING)) {
        return Err(too_long(cx));
    }
    let bytes = span.read(cx)?;
    bytes_text(cx, bytes, enc)
}

/// The text of `bytes` in `enc`, as `buf.toString(enc)` gives it.
pub(crate) fn bytes_text<'s>(cx: &mut Cx<'s>, bytes: Vec<u8>, enc: Enc) -> JsResult<Local<'s>> {
    let text = codec::decode(bytes, enc);
    if text.len() > MAX_STRING {
        return Err(too_long(cx));
    }
    Ok(match text {
        Text::Latin1(b) => cx.new_string_latin1(&b)?.into(),
        Text::Utf16(u) => cx.new_string_utf16(&u)?.into(),
    })
}

/// The UTF-8 bytes of a string.
pub(crate) fn utf8_bytes<'s>(cx: &mut Cx<'s>, s: Local<'s, ep9_vm::JsString>) -> JsResult<Vec<u8>> {
    with_text(cx, s, |t| codec::encode(t, Enc::Utf8, usize::MAX))
}

/// The encoding argument of a front: `None` if `lib/buffer.js` must look at it. undefined is utf8.
fn front_enc<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Enc>> {
    if v.is_undefined() {
        return Ok(Some(Enc::Utf8));
    }
    name_enc(cx, v)
}

/// The encoding with the name `v`: `None` for any other value.
pub(crate) fn name_enc<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<Option<Enc>> {
    match v.as_string() {
        // (longer than each name: also no flatten of a long text)
        Some(s) if cx.string_len(s) <= 9 => with_text(cx, s, Enc::of_name),
        _ => Ok(None),
    }
}

// ---- the functions of `n` ------------------------------------------------------------------------

/// `n.byteLength(string, enc)`.
fn host_byte_length<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(s) = args.get(0).as_string() else {
        return Err(not_a_string(cx));
    };
    let enc = enc_of(args.get(1));
    let n = with_text(cx, s, |t| codec::byte_len(t, enc))?;
    Ok(Local::number(n as f64))
}

/// `n.slice(view, enc, start, end)`: the text of the bytes `start..end`.
fn host_slice<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let span = ViewBytes::of(cx, args.get(0))?;
    let part = span.part(place(args.get(2)), place(args.get(3)));
    text_of(cx, part, enc_of(args.get(1)))
}

/// `n.write(view, string, enc, offset, length)`: the count of bytes written.
fn host_write<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let span = ViewBytes::of(cx, args.get(0))?;
    let Some(s) = args.get(1).as_string() else {
        return Err(not_a_string(cx));
    };
    let from = place(args.get(3));
    let part = span.part(from, from.saturating_add(place(args.get(4))));
    write_text(cx, part, s, enc_of(args.get(2)))
}

/// Writes the text `s` to the start of `part`: the count of bytes.
fn write_text<'s>(
    cx: &mut Cx<'s>,
    part: ViewBytes<'s>,
    s: Local<'s, ep9_vm::JsString>,
    enc: Enc,
) -> JsResult<Local<'s>> {
    let bytes = with_text(cx, s, |t| codec::encode(t, enc, part.room()))?;
    part.write(cx, &bytes)?;
    Ok(Local::number(bytes.len() as f64))
}

/// `n.copy(source, target, targetStart, sourceStart, count)`: as if through a temporary copy.
fn host_copy<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let source = ViewBytes::of(cx, args.get(0))?;
    let target = ViewBytes::of(cx, args.get(1))?;
    let from = place(args.get(3));
    let source = source.part(from, from.saturating_add(place(args.get(4))));
    let target = target.part(place(args.get(2)), u64::MAX);
    let n = copy_span(cx, source, target)?;
    Ok(Local::number(n as f64))
}

/// Copies the bytes of `source` that fit to the start of `target`.
fn copy_span<'s>(cx: &mut Cx<'s>, source: ViewBytes<'s>, target: ViewBytes<'s>) -> JsResult<u64> {
    let n = source.len.min(target.len);
    if n > 0 {
        cx.copy_buffer_bytes(
            target.buffer,
            target.offset,
            source.buffer,
            source.offset,
            n,
        )?;
    }
    Ok(n)
}

/// The bytes that one step of a compare or a search copies.
const RUN: u64 = 1 << 14;

/// `n.compare(a, aStart, aEnd, b, bStart, bEnd)`: -1, 0 or 1 (memcmp, then the lengths).
fn host_compare<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let a = ViewBytes::of(cx, args.get(0))?.part(place(args.get(1)), place(args.get(2)));
    let b = ViewBytes::of(cx, args.get(3))?.part(place(args.get(4)), place(args.get(5)));
    let both = a.len.min(b.len);
    let (mut x, mut y): (Vec<u8>, Vec<u8>) = (Vec::new(), Vec::new());
    let mut at = 0;
    let mut order = std::cmp::Ordering::Equal;
    while at < both && order.is_eq() {
        let n = RUN.min(both - at);
        x.clear();
        y.clear();
        cx.read_buffer_bytes(a.buffer, a.offset + at, n, &mut x)?;
        cx.read_buffer_bytes(b.buffer, b.offset + at, n, &mut y)?;
        order = x.cmp(&y);
        at += n;
    }
    Ok(Local::int32(order.then(a.len.cmp(&b.len)) as i32))
}

/// `n.fill(view, value, offset, end, enc)`: node's `Fill`. `value` is a byte (a number of 0 to
/// 255), a string or a view, whose bytes are written again and again. -1 if it has no bytes, -2 if
/// the range is not in the view, else 0.
fn host_fill<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (start, end) = (place(args.get(2)), place(args.get(3)));
    let value = args.get(1);
    let span = ViewBytes::of(cx, args.get(0))?;
    if start > end || end > span.len {
        return Ok(Local::int32(-2));
    }
    let part = span.part(start, end);
    let unit = if let Some(s) = value.as_string() {
        let enc = enc_of(args.get(4));
        // node cuts a char of utf8 and utf16le at the end of the range; the longest has 4 bytes.
        let more = if matches!(enc, Enc::Utf8 | Enc::Utf16le) {
            4
        } else {
            0
        };
        let room = part.room().saturating_add(more);
        let mut unit = with_text(cx, s, |t| codec::encode(t, enc, room))?;
        unit.truncate(part.room());
        unit
    } else if value.as_number().is_some() {
        [place(value) as u8].to_vec()
    } else {
        let v = ViewBytes::of(cx, value)?;
        v.part(0, part.len).read(cx)?
    };
    if unit.is_empty() {
        return Ok(Local::int32(if part.len == 0 { 0 } else { -1 }));
    }
    // One run of whole units, then copies of it.
    let times = (RUN as usize).div_ceil(unit.len());
    let run = unit.repeat(times.min(part.room().div_ceil(unit.len())));
    let mut at = 0;
    while at < part.len {
        let left = usize::try_from(part.len - at).unwrap_or(usize::MAX);
        let bytes = run.get(..left).unwrap_or(&run);
        cx.write_buffer_bytes(part.buffer, part.offset + at, bytes)?;
        at += bytes.len() as u64;
    }
    Ok(Local::int32(0))
}

/// The place where a search starts (node's `IndexOfOffset`), or `None`: no match.
fn search_start(len: i64, offset: i64, needle: i64, forward: bool) -> Option<i64> {
    if offset < 0 {
        if offset + len >= 0 {
            Some(len + offset)
        } else if forward || needle == 0 {
            Some(0)
        } else {
            None
        }
    } else if offset + needle <= len {
        Some(offset)
    } else if needle == 0 {
        Some(len)
    } else if forward {
        None
    } else {
        Some(len - 1)
    }
}

/// `n.indexOf(view, value, byteOffset, enc, forward, end)`: the place of the bytes of `value` (a
/// string in `enc`, a view, or a number: its low byte) in the first `end` bytes, or -1. With
/// `enc` utf16le the search goes in steps of 2 bytes, as node's.
fn host_index_of<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let value = args.get(1);
    let enc = enc_of(args.get(3));
    let forward = cx.to_boolean(args.get(4));
    // (an int32 in a float: `lib/buffer.js` cut it)
    let offset = args.get(2).as_number().unwrap_or(0.0) as i64;
    let number = value.as_number();
    let needle: Vec<u8> = if let Some(n) = number {
        [(n as i64) as u8].to_vec()
    } else if let Some(s) = value.as_string() {
        with_text(cx, s, |t| codec::encode(t, enc, usize::MAX))?
    } else {
        ViewBytes::of(cx, value)?.read(cx)?
    };
    let whole = ViewBytes::of(cx, args.get(0))?;
    let hay = whole.part(0, place(args.get(5)));
    let none = Ok(Local::int32(-1));
    let (len, size) = (hay.len as i64, needle.len() as i64);
    // (a place from the end counts from the end of the view, not from `end`)
    let Some(start) = search_start(whole.len as i64, offset, size, forward) else {
        return none;
    };
    if size == 0 {
        return Ok(Local::number(start.min(len) as f64));
    }
    if len == 0 || size > len || (forward && start + size > len) {
        return none;
    }
    let at = if enc == Enc::Utf16le && number.is_none() {
        if len < 2 || size < 2 {
            return none;
        }
        let units = |b: &[u8]| {
            let (pairs, _) = b.as_chunks::<2>();
            pairs
                .iter()
                .map(|p| u16::from_le_bytes(*p))
                .collect::<Vec<u16>>()
        };
        let needle = units(&needle);
        let hay = hay.part(0, hay.len / 2 * 2);
        find(cx, hay, &needle, start as u64 / 2, forward, 2, units)?.map(|i| i * 2)
    } else {
        find(cx, hay, &needle, start as u64, forward, 1, |b| b.to_vec())?
    };
    match at {
        Some(at) => Ok(Local::number(at as f64)),
        None => none,
    }
}

/// The first match of `needle` at or behind the item `start` of `hay` (`forward`), else the last
/// one at or before it. An item has `size` bytes; `items` reads them.
fn find<'s, T: Copy + PartialEq>(
    cx: &mut Cx<'s>,
    hay: ViewBytes<'s>,
    needle: &[T],
    start: u64,
    forward: bool,
    size: u64,
    items: impl Fn(&[u8]) -> Vec<T>,
) -> JsResult<Option<u64>> {
    let (len, n) = (hay.len / size, needle.len() as u64);
    if n > len {
        return Ok(None);
    }
    let mut bytes: Vec<u8> = Vec::new();
    // Short runs first: most matches are near.
    let mut run = 256;
    if forward {
        let mut finder = Finder::new(needle);
        let mut at = start;
        while at < len {
            let part = hay.part(at * size, (at + run) * size);
            bytes.clear();
            cx.read_buffer_bytes(part.buffer, part.offset, part.len, &mut bytes)?;
            if let Some(end) = finder.feed(&items(&bytes)) {
                return Ok(Some(at + end as u64 - n));
            }
            at += run;
            run = (run * 4).min(RUN);
        }
        return Ok(None);
    }
    // Backward: the reversed needle in the reversed bytes before the end of the last place.
    let mut back = needle.to_vec();
    back.reverse();
    let mut finder = Finder::new(&back);
    let mut end = (start.min(len - n) + n).min(len);
    while end > 0 {
        let from = end.saturating_sub(run);
        let part = hay.part(from * size, end * size);
        bytes.clear();
        cx.read_buffer_bytes(part.buffer, part.offset, part.len, &mut bytes)?;
        let mut part = items(&bytes);
        part.reverse();
        if let Some(read) = finder.feed(&part) {
            return Ok(Some(end - read as u64));
        }
        end = from;
        run = (run * 4).min(RUN);
    }
    Ok(None)
}

// ---- the fronts ----------------------------------------------------------------------------------

/// Calls the function of `lib/buffer.js` behind the front `i` with the same receiver and
/// arguments.
fn slow<'s>(cx: &mut Cx<'s>, this: Local<'s>, args: &Args<'s>, i: u64) -> JsResult<Local<'s>> {
    let record = cx.closure_data(args.callee());
    let [f] = slots(cx, record, SLOW + i)?;
    let mut list = cx.args_builder();
    for v in args.iter() {
        list.push(cx, v)?;
    }
    cx.call_built(f, this, list)
}

/// `Buffer.from(string, encoding)`.
fn front_from<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(s) = args.get(0).as_string()
        && let Some(enc) = front_enc(cx, args.get(1))?
    {
        let record = cx.closure_data(args.callee());
        return from_string(cx, record, s, enc);
    }
    slow(cx, this, &args, 0)
}

/// `Buffer.byteLength(string, encoding)`.
fn front_byte_length<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(s) = args.get(0).as_string()
        && let Some(enc) = front_enc(cx, args.get(1))?
    {
        let n = with_text(cx, s, |t| codec::byte_len(t, enc))?;
        return Ok(Local::number(n as f64));
    }
    slow(cx, this, &args, 1)
}

/// `Buffer.concat(list)` and `Buffer.concat(list, length)` for an Array of Uint8Arrays with no
/// hole: no step of node runs code there.
fn front_concat<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let list = args.get(0);
    let limit = args.get(1);
    let count = cx.array_length(list).unwrap_or(0);
    let usual = limit.is_undefined() || limit.as_int32().is_some_and(|n| n >= 0);
    if count == 0 || !usual {
        return slow(cx, this, &args, 2);
    }
    let mut run = [Local::undefined(); 16];
    let (mut at, mut sum) = (0, 0u64);
    while at < count {
        let n = cx.dense_items(list, at, &mut run);
        if n == 0 {
            return slow(cx, this, &args, 2);
        }
        for v in run.iter().take(n) {
            match ViewBytes::of_uint8(cx, *v)? {
                // (node's `set` throws for a view that is detached or out of bounds)
                Some(span) if cx.typed_array_length(*v)?.is_some() => sum += span.len,
                _ => return slow(cx, this, &args, 2),
            }
        }
        at += n as u64;
    }
    let total = limit.as_int32().map_or(sum, |n| n as u64);
    let record = cx.closure_data(args.callee());
    let out = allocate(cx, record, total)?;
    let whole = ViewBytes::of(cx, out)?;
    let (mut at, mut to) = (0, 0);
    while at < count && to < total {
        let n = cx.dense_items(list, at, &mut run);
        if n == 0 {
            break;
        }
        for v in run.iter().take(n) {
            if let Some(span) = ViewBytes::of_uint8(cx, *v)? {
                to += copy_span(cx, span, whole.part(to, total))?;
            }
        }
        at += n as u64;
    }
    // The bytes behind the last one are 0, also in the pool.
    if to < total {
        let zeros = [0u8; 1024];
        while to < total {
            let part = whole.part(to, to + zeros.len() as u64);
            part.write(cx, zeros.get(..part.room()).unwrap_or(&zeros))?;
            to += part.len.max(1);
        }
    }
    Ok(out)
}

/// `buf.toString(encoding, start, end)` with whole numbers.
fn front_to_string<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(span) = ViewBytes::of_uint8(cx, this)?
        && let Some((start, end)) = whole_range(args.get(1), args.get(2))
        && let Some(enc) = front_enc(cx, args.get(0))?
    {
        return text_of(cx, span.part(start, end), enc);
    }
    slow(cx, this, &args, 3)
}

/// The range of 2 arguments that are undefined or an int32: below 0 is 0; undefined is the start
/// and the end.
fn whole_range(start: Local<'_>, end: Local<'_>) -> Option<(u64, u64)> {
    let one = |v: Local<'_>, none: u64| match v.as_int32() {
        Some(n) => Some(u64::try_from(n).unwrap_or(0)),
        None => v.is_undefined().then_some(none),
    };
    Some((one(start, 0)?, one(end, u64::MAX)?))
}

/// `buf.write(string)`, `(string, encoding)`, `(string, offset)`, `(string, offset, encoding)`,
/// `(string, offset, length)` and `(string, offset, length, encoding)` with a place in the buffer.
fn front_write<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    if let Some(part) = front_write_part(cx, this, &args)?
        && let Some(s) = args.get(0).as_string()
        && let Some(enc) = front_enc(cx, write_enc(&args))?
    {
        return write_text(cx, part, s, enc);
    }
    slow(cx, this, &args, 4)
}

/// The encoding argument of a `write` call.
fn write_enc<'s>(args: &Args<'s>) -> Local<'s> {
    let (a, b, c) = (args.get(1), args.get(2), args.get(3));
    if a.is_string() {
        // (a length behind it: `lib/buffer.js` takes the call, see `front_write_part`)
        a
    } else if b.is_string() {
        b
    } else {
        c
    }
}

/// The bytes that a `write` call can write to, or `None` for a call that needs node's checks.
fn front_write_part<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<Option<ViewBytes<'s>>> {
    let Some(span) = ViewBytes::of_uint8(cx, this)? else {
        return Ok(None);
    };
    let (offset, length) = (args.get(1), args.get(2));
    if offset.is_undefined() {
        // node: `buf.write(string)`; it does not look at the other arguments.
        return Ok(args
            .get(2)
            .is_undefined()
            .then_some(span)
            .filter(|_| args.get(3).is_undefined()));
    }
    if offset.is_string() {
        return Ok(length.is_undefined().then_some(span));
    }
    let Some(from) = offset.as_int32().and_then(|n| u64::try_from(n).ok()) else {
        return Ok(None);
    };
    if from > span.len {
        return Ok(None);
    }
    if length.is_undefined() || length.is_string() {
        return Ok(Some(span.part(from, u64::MAX)));
    }
    match length.as_int32().and_then(|n| u64::try_from(n).ok()) {
        Some(n) if n <= span.len => Ok(Some(span.part(from, from + n))),
        _ => Ok(None),
    }
}

/// `buf.copy(target, targetStart, sourceStart, sourceEnd)` between Uint8Arrays, with places that
/// are undefined or an int32 from 0 on.
fn front_copy<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let one = |v: Local<'_>, none: u64| match v.as_int32() {
        Some(n) => u64::try_from(n).ok(),
        None => v.is_undefined().then_some(none),
    };
    if let Some(source) = ViewBytes::of_uint8(cx, this)?
        && let Some(target) = ViewBytes::of_uint8(cx, args.get(0))?
        && let Some(to) = one(args.get(1), 0)
        && let Some(from) = one(args.get(2), 0)
        && let Some(end) = one(args.get(3), u64::MAX)
        && from <= source.len
    {
        let n = copy_span(cx, source.part(from, end), target.part(to, u64::MAX))?;
        return Ok(Local::number(n as f64));
    }
    slow(cx, this, &args, 5)
}

/// `buf.subarray(start, end)` with whole numbers.
fn front_subarray<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    // node's adjustOffset: below 0 counts from the end.
    let one = |v: Local<'_>, len: u64, none: u64| match v.as_int32() {
        Some(n) if n < 0 => Some(len.saturating_sub(u64::from(n.unsigned_abs()))),
        Some(n) => Some(u64::from(n.unsigned_abs())),
        None => v.is_undefined().then_some(none),
    };
    if let Some(span) = ViewBytes::of_uint8(cx, this)?
        && !cx.is_detached_buffer(span.buffer)
        && let Some(start) = one(args.get(0), span.len, 0)
        && let Some(end) = one(args.get(1), span.len, span.len)
    {
        let part = span.part(start, end);
        let record = cx.closure_data(args.callee());
        let [proto] = slots(cx, record, PROTO)?;
        return view(cx, proto, part.buffer, part.offset, part.len);
    }
    slow(cx, this, &args, 6)
}
