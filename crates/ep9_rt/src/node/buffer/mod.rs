//! `node:buffer` and the global `Buffer` (M4 exit 3: what tsc and prettier call), all in Rust: a port of
//! node's `lib/buffer.js` (MIT, THIRD-PARTY-LICENSE "Node.js") on the engine's TypedArrays.
//!
//! ```text
//!  first read of globalThis.Buffer, require("node:buffer"), or a file read with no encoding
//!    get("node:buffer") ─► class::make ─► { Buffer, exports }
//!                          K.mods["ep9:buffer"]  = the record (an Array: the slots below), the closure
//!                                                  data of each function
//!                          K.mods["node:buffer"] = the exports
//!
//!  class.rs    Buffer, FastBuffer, the static members, the exports
//!  exports.rs  transcode, isUtf8, isAscii, SlowBuffer, Buffer.copyBytesFrom
//!  methods.rs  Buffer.prototype: the texts, the parts, the searches, swap16 to swap64
//!  numbers.rs  the methods that read or write one number, from readUInt8 to writeDoubleBE
//!  binding.rs  the methods for one encoding, from asciiSlice to utf8Write
//!  check.rs    node's argument checks and errors, the functions of the old kind
//!  codec.rs    the 7 encodings          search.rs   the search of indexOf      (plain Rust)
//!  here        the global, the bytes of a view, new buffers and the pool, texts
//! ```
//!
//! | Rule | |
//! |---|---|
//! | Memory | A place from the script is a number that is cut to the bytes that the view has now ([`ViewBytes`], read after the last step that can run JS), and `Cx::read_buffer_bytes`, `Cx::write_buffer_bytes` and `Cx::copy_buffer_bytes` check the range again against the buffer. A detached or out-of-bounds view has 0 bytes. The bytes of a SharedArrayBuffer are copied before they are used |
//! | The pool | As in node, a small Buffer is a part of one ArrayBuffer of `Buffer.poolSize` bytes: the places are node's, so `buf.byteOffset` and `buf.buffer.byteLength` are too. Nobody can transfer it away (`Cx::make_undetachable`): it holds the bytes of other Buffers |
//! | Members of a view that a program has replaced | node's JS reads `length`, `byteLength`, `byteOffset` and `buffer` of a view in some places. There `Cx::have_plain_view_members` says if the values of the view itself will do; else the function takes the reads, in node's order |
//! | Limits | A text above the longest string is node's `ERR_STRING_TOO_LONG`, before a byte is read where the length is known from the count of bytes |
//!
//! Not here: `Blob`, `File` and `resolveObjectURL` (the runtime has no Blob).

mod binding;
pub(in crate::node) mod check;
mod class;
mod codec;
mod exports;
mod methods;
mod numbers;
mod search;

use ep9_vm::{
    Args, Cx, ErrorKind, HostForm, HostTable, IntrinsicId, JsObject, JsResult, JsStr, Local,
    PropertyDescriptor, Throw,
};

pub(in crate::node) use self::class::alloc_as_ours;
pub(crate) use self::codec::Enc;
use self::codec::Text;
use super::{get, throw_code};
use crate::keep;
use crate::web::{buffer_source, slots};

/// The `K.mods` key of the record. Not a module id.
pub(crate) const RECORD: &str = "ep9:buffer";

/// The longest string of ep9 and of node (`buffer.constants.MAX_STRING_LENGTH`), in units.
pub(crate) const MAX_STRING: usize = 0x1FFF_FFE8;
/// `buffer.constants.MAX_LENGTH` of node 24 on a 64-bit system.
const MAX_LENGTH: f64 = 9_007_199_254_740_991.0;

/// The bytes of the first pool: `Buffer.poolSize` before any program.
const FIRST_POOL: u64 = 65_536;

/// The Table 71 row of Uint8 (`ep9_vm` abi/typed.rs).
pub(crate) const UINT8: u8 = 1;

/// The slots of the record. It is an Array that only this module writes.
/// The static method `alloc`.
const ALLOC_FN: u64 = 0;
const POOL: u64 = 1;
const POOL_AT: u64 = 2;
/// `Buffer`, then the key `poolSize`.
const CTOR: u64 = 3;
/// `K`, for the warning of `Buffer()`.
const KEEPER: u64 = 5;
/// The class `FastBuffer`.
const FAST: u64 = 6;
/// The value of `INSPECT_MAX_BYTES`.
const SHOWN: u64 = 7;
/// True after the warning of `Buffer()`, before that the count of the calls that looked for it.
const WARNED: u64 = 8;
/// `set` and `fill` of `%TypedArray%.prototype`.
const SET: u64 = 9;
const FILL: u64 = 10;
/// The keys `length` and `subarray`.
const LENGTH: u64 = 12;
const SUBARRAY: u64 = 13;
/// `constants` of the exports.
const CONSTANTS: u64 = 14;
/// The key `valueOf`, `Object.prototype.valueOf` and the getter `length` of `%TypedArray%.prototype`.
const VALUE_OF: u64 = 15;
const SAME_VALUE: u64 = 16;
const COUNT: u64 = 17;
/// The keys `prototype` and `Symbol.hasInstance`, the function of the second one (of `Function.prototype`), and
/// `Buffer.prototype` of the start.
const PROTOTYPE: u64 = 18;
const INSTANCE_KEY: u64 = 19;
const HAS_INSTANCE: u64 = 20;
const PROTO: u64 = 21;
/// The method `subarray` of `Buffer.prototype`.
const SUBARRAY_FN: u64 = 11;
/// The static method `allocUnsafeSlow` and its key.
const SLOW_FN: u64 = 22;
const SLOW: u64 = 23;
/// The keys `buffer` and `byteOffset`.
const MEMORY: u64 = 24;
const OFFSET: u64 = 25;
/// The function `SlowBuffer`, what the exports show for it, and true after its warning.
const SLOW_BUFFER: u64 = 26;
const SLOW_SHOWN: u64 = 27;
const SLOW_WARNED: u64 = 28;
/// The symbol `kIsEncodingSymbol` of node.
const ENCODING_KEY: u64 = 29;
/// `atob` and `btoa`.
const ATOB: u64 = 30;
const BTOA: u64 = 31;
const SLOTS: usize = 32;

/// Makes the module: the exports of `node:buffer`.
pub(crate) fn make<'s>(cx: &mut Cx<'s>, k: Local<'s, JsObject>) -> JsResult<Local<'s>> {
    class::make(cx, k)
}

/// True if `f` is this module's native `Buffer.isEncoding` host function.
pub(in crate::node) fn is_native_is_encoding<'s>(cx: &Cx<'s>, f: Local<'s>) -> bool {
    cx.runs_host(f, class::is_encoding_fn)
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
    let pair = cx.new_object();
    cx.define_host_members(pair, global_table, data)?;
    let get_fn = cx.get_own_property(pair, "get")?.and_then(|d| d.get);
    let set_fn = cx.get(pair, "set")?;
    let g = cx.global();
    cx.define_property_or_throw(
        g,
        "Buffer",
        PropertyDescriptor {
            value: None,
            get: get_fn,
            set: Some(set_fn),
            writable: None,
            enumerable: Some(false),
            configurable: Some(true),
        },
    )
}

/// The 2 functions of the accessor: a getter `get` (each `Buffer.from` of a program reads it) and a method.
fn global_table(t: &mut HostTable) {
    t.getter("get", global_get)
        .named("get")
        .short_getter::<Made>();
    t.method("set", 1, global_set);
}

/// The global `Buffer` that is made, with no host frame.
struct Made;

impl HostForm for Made {
    #[inline]
    fn answer<'s>(
        cx: &mut Cx<'s>,
        _this: Local<'s>,
        data: Local<'s>,
        _b: Local<'s>,
    ) -> Option<Local<'s>> {
        let data = data.as_object()?;
        if cx.dense_element(data, MADE)?.as_bool() != Some(true) {
            return None;
        }
        cx.dense_element(data, VALUE)
    }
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
    // (not the member of the exports: a program can have replaced it)
    get(cx, k, "node:buffer")?;
    let record = keep::mods_get(cx, k, RECORD)?.unwrap_or(Local::undefined());
    let [value] = slots(cx, record, CTOR)?;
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
pub(in crate::node) struct ViewBytes<'s> {
    buffer: Local<'s, JsObject>,
    offset: u64,
    len: u64,
}

impl<'s> ViewBytes<'s> {
    /// The bytes of `v`, an ArrayBufferView (node's C++ check: any other value is its
    /// `ERR_INVALID_ARG_TYPE`). Runs no JS.
    pub(in crate::node) fn of(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<ViewBytes<'s>> {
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
    pub(in crate::node) fn of_uint8(
        cx: &mut Cx<'s>,
        v: Local<'s>,
    ) -> JsResult<Option<ViewBytes<'s>>> {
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

    /// [`ViewBytes::of_uint8`] with no call, for the short ways. `None` also for a view that is out of bounds.
    #[inline(always)]
    fn quick(cx: &mut Cx<'s>, v: Local<'s>) -> Option<ViewBytes<'s>> {
        if cx.typed_array_element(v) != Some(UINT8) {
            return None;
        }
        // (a TypedArray: no error)
        Some(ViewBytes {
            len: cx.typed_array_length(v).ok()??,
            offset: cx.typed_array_byte_offset(v).ok()?,
            buffer: cx.typed_array_buffer(v).ok()?,
        })
    }

    /// The part `from..to`, cut to the bytes that are there.
    pub(in crate::node) fn part(self, from: u64, to: u64) -> ViewBytes<'s> {
        let from = from.min(self.len);
        let to = to.clamp(from, self.len);
        ViewBytes {
            buffer: self.buffer,
            offset: self.offset + from,
            len: to - from,
        }
    }

    /// A copy of the bytes.
    pub(in crate::node) fn read(self, cx: &mut Cx<'s>) -> JsResult<Vec<u8>> {
        let mut out: Vec<u8> = Vec::with_capacity(usize::try_from(self.len).unwrap_or(0));
        cx.read_buffer_bytes(self.buffer, self.offset, self.len, &mut out)?;
        Ok(out)
    }

    /// Copies the first bytes to `out`, which is not longer than the span.
    pub(in crate::node) fn copy_to(self, cx: &mut Cx<'s>, out: &mut [u8]) -> JsResult<()> {
        let part = self.part(0, out.len() as u64);
        if cx.is_shared_array_buffer(part.buffer) {
            let bytes = part.read(cx)?;
            out.iter_mut().zip(bytes).for_each(|(to, b)| *to = b);
            return Ok(());
        }
        cx.fill_buffer_bytes(part.buffer, part.offset, part.len, |bytes| {
            out.iter_mut().zip(bytes).for_each(|(to, b)| *to = *b);
        })
    }

    /// node's `ERR_STRING_TOO_LONG` if the text of the bytes in `enc` is longer than a string can be, where
    /// the count of the bytes says so.
    pub(in crate::node) fn check_text(self, cx: &mut Cx<'s>, enc: Enc) -> JsResult<()> {
        let known = codec::text_len(self.room(), enc);
        if known.is_some_and(|n| n.is_none_or(|n| n > MAX_STRING)) {
            return Err(too_long(cx));
        }
        Ok(())
    }

    /// Writes `bytes`, which are at most the bytes of the span, to its start.
    pub(in crate::node) fn write(self, cx: &mut Cx<'s>, bytes: &[u8]) -> JsResult<()> {
        cx.write_buffer_bytes(self.buffer, self.offset, bytes)
    }

    /// The room as a count of bytes in memory.
    pub(in crate::node) fn room(self) -> usize {
        usize::try_from(self.len).unwrap_or(usize::MAX)
    }
}

/// A place or a length from the script: a number below 0 or NaN is 0; a fraction is cut off.
fn place(v: Local<'_>) -> u64 {
    // (the cast of a float saturates, and NaN gives 0)
    v.as_number().unwrap_or(0.0) as u64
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

/// The function `Buffer.alloc` of this file, when `node:buffer` is made.
pub(in crate::node) fn alloc_function<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<Local<'s>> {
    let record = keep::mods_get(cx, k, RECORD)?.unwrap_or(Local::undefined());
    let [f] = slots(cx, record, ALLOC_FN)?;
    Ok(f)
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

/// A Buffer on `len` bytes of the ArrayBuffer `buffer` from `offset`.
#[cfg(feature = "napi")]
pub(crate) fn buffer_view<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
    buffer: Local<'s, JsObject>,
    offset: u64,
    len: u64,
) -> JsResult<Local<'s>> {
    let proto = prototype(cx, k)?;
    view(cx, proto, buffer, offset, len)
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

/// The pool: a place of `need` bytes in it, and the bytes from there to its end (node's `allocPool`,
/// `poolOffset` and `createPool`). There are fewer than `need` only when `Buffer.poolSize` gives a new pool less
/// than it said before.
fn pool_place<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    need: u64,
) -> JsResult<(Local<'s, JsObject>, u64, u64)> {
    let [pool, at] = slots(cx, record, POOL)?;
    let at = place(at);
    let mut size = FIRST_POOL;
    if let Some(pool) = pool.as_object().filter(|p| cx.is_array_buffer(*p)) {
        let room = cx.array_buffer_byte_length(pool)?.saturating_sub(at);
        if need <= room {
            return Ok((pool, at, room));
        }
        // (node makes the first pool before any program)
        let v = pool_size(cx, record)?;
        let n = numbers::numeric(cx, v)?;
        if n <= -1.0 || n > MAX_LENGTH {
            let message = format!("Invalid typed array length: {}", check::digits(cx, n)?);
            return Err(cx.throw_range_error(&message));
        }
        size = n as u64;
    }
    let array = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    let pool = cx.allocate_array_buffer(array, size, None)?;
    cx.make_undetachable(pool)?;
    cx.set_dense_item(record, POOL, pool);
    cx.set_dense_item(record, POOL_AT, Local::int32(0));
    Ok((pool, 0, size))
}

/// Takes `used` bytes from the place `at` on; the next place is a multiple of 8 (`alignPool`).
fn pool_take<'s>(cx: &mut Cx<'s>, record: Local<'s>, at: u64, used: u64) {
    let next = (at + used).next_multiple_of(8);
    cx.set_dense_item(record, POOL_AT, Local::number(next as f64));
}

/// A new Buffer of `len` bytes in the pool.
fn pool_view<'s>(cx: &mut Cx<'s>, record: Local<'s>, len: u64) -> JsResult<Local<'s>> {
    let [proto] = slots(cx, record, PROTO)?;
    let (pool, at, _) = pool_place(cx, record, len)?;
    let b = view(cx, proto, pool, at, len)?;
    pool_take(cx, record, at, len);
    Ok(b)
}

/// `Buffer.poolSize`: the script can write it, and a getter runs for each read.
fn pool_size<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<Local<'s>> {
    let [ctor, key] = slots(cx, record, CTOR)?;
    match (ctor.as_object(), cx.as_key(key)) {
        (Some(ctor), Some(key)) => cx.get(ctor, key),
        _ => Ok(Local::undefined()),
    }
}

/// `Buffer.poolSize >>> 1`: a Buffer with fewer bytes is a part of the pool.
fn pool_half<'s>(cx: &mut Cx<'s>, record: Local<'s>) -> JsResult<u64> {
    let v = pool_size(cx, record)?;
    if let Some(n) = v.as_int32().and_then(|n| u64::try_from(n).ok()) {
        return Ok(n / 2);
    }
    let n = numbers::numeric(cx, v)?;
    Ok(u64::from(cx.to_uint32(Local::number(n))? >> 1))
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
    let half = pool_half(cx, record)?;
    // The room that node asks for: at most 4 bytes per unit, else the true count.
    let need = if units * 4 < half {
        units * 4
    } else if units < half {
        with_text(cx, s, |t| codec::byte_len(t, enc))? as u64
    } else {
        half
    };
    let is_plain = !enc.is_checked() || cx.have_plain_view_members([proto]);
    if need >= half {
        if let Some(b) = from_other_memory(cx, record, s, enc, is_plain)? {
            return Ok(b);
        }
        // (the room is an upper limit for base64 and hex)
        let (bytes, room) = with_text(cx, s, |t| {
            let room = codec::byte_len(t, enc);
            (codec::encode(t, enc, room), room as u64)
        })?;
        return own(cx, proto, &bytes, room);
    }
    let (mut pool, mut at, mut room) = pool_place(cx, record, need)?;
    if !is_plain {
        // `utf8Write(allocBuffer, string, poolOffset, length)`
        let all = view(cx, proto, pool, 0, at + room)?;
        let list = [at, need].map(|n| Local::number(n as f64));
        binding::checked(cx, all, list)?;
        // (a getter of the program can have taken the place)
        (pool, at, room) = pool_place(cx, record, need)?;
    }
    if need > room && enc.is_checked() {
        return Err(check::out_of_bounds(cx, Some("length")));
    }
    let room = usize::try_from(need.min(room)).unwrap_or(usize::MAX);
    let bytes = with_text(cx, s, |t| codec::encode(t, enc, room))?;
    cx.write_buffer_bytes(pool, at, &bytes)?;
    let len = bytes.len() as u64;
    let b = view(cx, proto, pool, at, len)?;
    pool_take(cx, record, at, len);
    Ok(b)
}

/// node's `createFromString` when a program can see its steps: it has replaced `Buffer.allocUnsafeSlow`, which
/// node calls for the memory of a long text, or `byteLength` of the views (`is_plain` is false). `None`: it has
/// not, and nothing is done.
fn from_other_memory<'s>(
    cx: &mut Cx<'s>,
    record: Local<'s>,
    s: Local<'s, ep9_vm::JsString>,
    enc: Enc,
    is_plain: bool,
) -> JsResult<Option<Local<'s>>> {
    let [class] = slots(cx, record, CTOR)?;
    let [ours, key] = slots(cx, record, SLOW_FN)?;
    let (Some(class), Some(key)) = (class.as_object(), cx.as_key(key)) else {
        return Ok(None);
    };
    if is_plain && cx.own_is_as(class, key, ours, false) {
        return Ok(None);
    }
    let room = with_text(cx, s, |t| codec::byte_len(t, enc))? as u64;
    let f = cx.get(class, key)?;
    if !cx.is_callable(f) {
        return Err(cx.throw_type_error("Buffer.allocUnsafeSlow is not a function"));
    }
    let b = cx.call(f, class, &[Local::number(room as f64)])?;
    if enc.is_checked() {
        binding::checked(cx, b, [Local::int32(0), Local::number(room as f64)])?;
    }
    let part = ViewBytes::of(cx, b)?.part(0, room);
    let bytes = with_text(cx, s, |t| codec::encode(t, enc, part.room()))?;
    part.write(cx, &bytes)?;
    if bytes.len() as u64 == room {
        return Ok(Some(b));
    }
    let buffer = cx.get_v(b, "buffer")?;
    let list = [buffer, Local::int32(0), Local::number(bytes.len() as f64)];
    class::new_fast(cx, class::Lib { record }, &list).map(Some)
}

/// node's `allocate(size)`: `size` bytes with no fixed content.
fn allocate<'s>(cx: &mut Cx<'s>, record: Local<'s>, len: u64) -> JsResult<Local<'s>> {
    if len > 0 && len < pool_half(cx, record)? {
        return pool_view(cx, record, len);
    }
    let [proto] = slots(cx, record, PROTO)?;
    let array = cx.intrinsic(IntrinsicId::ArrayBufferPrototype);
    let buffer = cx.allocate_array_buffer(array, len, None)?;
    view(cx, proto, buffer, 0, len)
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
    span.check_text(cx, enc)?;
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

/// The bytes of a string in `enc`: those of `Buffer.from(s, enc)`, with no call of it.
pub(crate) fn text_bytes<'s>(
    cx: &mut Cx<'s>,
    s: Local<'s, ep9_vm::JsString>,
    enc: Enc,
) -> JsResult<Vec<u8>> {
    with_text(cx, s, |t| codec::encode(t, enc, codec::byte_len(t, enc)))
}

/// The UTF-8 bytes of a string.
pub(crate) fn utf8_bytes<'s>(cx: &mut Cx<'s>, s: Local<'s, ep9_vm::JsString>) -> JsResult<Vec<u8>> {
    with_text(cx, s, |t| codec::encode(t, Enc::Utf8, usize::MAX))
}

/// The encoding argument of a call: `None` if node's steps must look at it. undefined is utf8.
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

/// True if `Buffer.prototype.toString` has not been replaced (or `node:buffer` was not loaded yet).
pub(in crate::node) fn to_string_untouched<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<bool> {
    let Some(rec) = keep::mods_get(cx, k, RECORD)? else {
        return Ok(true);
    };
    let [proto] = slots(cx, rec, PROTO)?;
    let Some(proto) = proto.as_object() else {
        return Ok(false);
    };
    let key = cx.key("toString");
    let Some(d) = cx.get_own_property(proto, key)? else {
        return Ok(false);
    };
    Ok(d.get.is_none()
        && d.value
            .is_some_and(|v| cx.runs_host(v, methods::to_string_fn)))
}

/// True if `Buffer.from` has not been replaced (or `node:buffer` was not loaded yet).
pub(in crate::node) fn from_untouched<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, JsObject>,
) -> JsResult<bool> {
    let Some(rec) = keep::mods_get(cx, k, RECORD)? else {
        return Ok(true);
    };
    let [ctor] = slots(cx, rec, CTOR)?;
    let Some(ctor) = ctor.as_object() else {
        return Ok(false);
    };
    let key = cx.key("from");
    let Some(d) = cx.get_own_property(ctor, key)? else {
        return Ok(false);
    };
    Ok(d.get.is_none() && d.value.is_some_and(|v| class::from_is_ours(cx, v)))
}

/// Copies the bytes of `source` that fit to the start of `target`, as if through a temporary copy.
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
